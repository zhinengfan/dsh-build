import { test } from 'node:test';
import assert from 'node:assert/strict';
import { Context } from '@deepseek-ai/cordis';
import type { Logger } from '@deepseek-ai/cordis';
import { t as translate } from '../src/i18n.js';
import { testSession } from './helpers/session.js';
import type { Agent } from '@deepseek-ai/dsh-agent';
import { liveTableOf, type RuntimeState } from '../src/runtime/state.js';
import type { PresentationEvent, TuiAction } from '../src/types.js';
import { composeRuntimeCallbacks, handleAction } from '../src/index.js';
import { handleResyncAction, handleTerminalAction } from '../src/actions/surfaces.js';
import { pushCommandResult } from '../src/lifecycle.js';
import { claimSubmission, deliveryEvidence, flushSubmissionReceipts, observeSubmissionAcceptance, reconcileSubmissions, SubmissionLedger } from '../src/runtime/submission-receipt.js';
import { dropLiveEntry, ensureLiveEntry } from '../src/runtime/live-entry.js';
import { acceptsNativeAction, matchesRequest } from '../src/runtime/window-control.js';
import { deliveryAllowed, deliveryToken } from '../src/runtime/session-transition.js';
import { AgentTransitionCoordinator } from '../src/runtime/agent-transition.js';
import { submitTextViaLane } from '../src/runtime/queue-actions.js';
import { adoptLegacyWindow, bindTestWindow, windowOf } from './helpers/window.js';

async function harness(mode: 'before' | 'after' | 'unknown' | 'success') {
  const ctx = new Context();
  const session = await testSession(ctx, `u2-${mode}`);
  const events: PresentationEvent[] = [];
  const errors: string[] = [];
  const calls: Array<{ kind: string; message: unknown }> = [];
  const handoff = (kind: string, message: unknown) => {
    calls.push({ kind, message });
    if (mode === 'unknown') throw new Error('unobservable handoff');
    if (mode === 'before') {
      // Exercise the installed Session.append's real pre-commit validation.
      session.append('agent/inbox/spliced', {
        target: kind === 'steer' ? 'next-step' : 'next-turn', start: 0,
        inserted: [{ ...(message as object), invalid: BigInt(1) }],
      } as never);
      assert.fail('non-JSON append must reject');
    }
    session.append('agent/inbox/spliced', {
      target: kind === 'steer' ? 'next-step' : 'next-turn', start: 0,
      inserted: [message],
    } as never);
    // No pending Inbox entry is exposed: the post-commit receipt must remain
    // decisive after claim/removal, unlike an absence-only Inbox check.
    if (mode === 'after') throw new Error('injected post-append failure');
  };
  const agent = {
    ctx: mode === 'unknown' ? undefined : ctx, session, status: 'running',
    inbox: { nextTurn: [], nextStep: [] },
    followup: (message: unknown) => handoff('queue', message),
    steer: (message: unknown) => handoff('steer', message),
  } as unknown as Agent;
  const state = {
    disposed: false, inputStopped: false, session, handle: { agent }, tuiReady: true,
    native: { pushEvents: (batch: PresentationEvent[]) => events.push(...batch) },
    transitionCoordinator: new AgentTransitionCoordinator(),
  } as unknown as RuntimeState;
  adoptLegacyWindow(state);
  const logger = { error: (line: string) => errors.push(line), warn: () => {}, info: () => {}, debug: () => {} } as unknown as Logger;
  return { ctx, state, agent, logger, calls, errors, events,
    receipts: () => events.filter((event) => event.kind === 'submission-receipt').map((event) => event.payload as Record<string, unknown>) };
}

test('U2: pre-append refusal reports the exact submission, without resending', async () => {
  const h = await harness('before');
  try {
    submitTextViaLane(h.state, h.agent, h.logger, ' original ', 'queue', 'text-before');
    await windowOf(h.state)!.submitLane.whenIdle();
    assert.equal(h.calls.length, 1);
    assert.equal(h.receipts().length, 1);
    assert.equal(h.receipts()[0]?.submissionId, 'text-before');
    assert.equal(h.receipts()[0]?.acceptance, 'not-accepted');
    assert.match(String(h.receipts()[0]?.reason), /non-JSON/);
    assert.equal(h.errors.length, 1);
    assert.deepEqual(windowOf(h.state)!.submitLane.snapshot(), []);
  } finally { await h.ctx.fiber.dispose(); }
});

test('U2: post-append steer failure remains accepted even with an empty Inbox', async () => {
  const h = await harness('after');
  try {
    submitTextViaLane(h.state, h.agent, h.logger, 'direction', 'steer', 'text-after');
    await windowOf(h.state)!.submitLane.whenIdle();
    assert.equal(h.calls.length, 1);
    assert.equal(h.calls[0]?.kind, 'steer');
    assert.equal(h.receipts().length, 1);
    assert.equal(h.receipts()[0]?.acceptance, 'accepted');
    assert.match(String(h.receipts()[0]?.reason), /post-append/);
    assert.ok(windowOf(h.state)!.queueProjection.textOf((h.calls[0]?.message as { id: string }).id), 'accepted metadata retained');
  } finally { await h.ctx.fiber.dispose(); }
});

test('U2: unavailable acceptance seam is explicitly unknown, never guessed successful', async () => {
  const h = await harness('unknown');
  try {
    submitTextViaLane(h.state, h.agent, h.logger, 'draft', 'queue', 'text-unknown');
    await windowOf(h.state)!.submitLane.whenIdle();
    assert.equal(h.calls.length, 1);
    assert.equal(h.receipts()[0]?.acceptance, 'unknown');
    assert.equal(h.receipts()[0]?.restore, false);
    assert.equal(h.receipts()[0]?.messageId, (h.calls[0]?.message as { id: string }).id);
  } finally { await h.ctx.fiber.dispose(); }
});

test('U2: successful FIFO text submissions each receive their own accepted receipt', async () => {
  const h = await harness('success');
  try {
    submitTextViaLane(h.state, h.agent, h.logger, 'first', 'queue', 'text-1');
    submitTextViaLane(h.state, h.agent, h.logger, 'second', 'queue', 'text-2');
    await windowOf(h.state)!.submitLane.whenIdle();
    assert.deepEqual(h.receipts().map((receipt) => [receipt.submissionId, receipt.acceptance]), [
      ['text-1', 'accepted'], ['text-2', 'accepted'],
    ]);
    assert.equal(h.calls.length, 2);
    assert.equal(h.errors.length, 0);
  } finally { await h.ctx.fiber.dispose(); }
});

test('U2: explicit queue cancellation discards the draft copy without restoring or dispatching', async () => {
  const h = await harness('success');
  try {
    submitTextViaLane(h.state, h.agent, h.logger, 'cancel me', 'queue', 'text-cancel');
    const id = windowOf(h.state)!.submitLane.snapshot()[0]!.id;
    assert.equal(windowOf(h.state)!.submitLane.cancel(id), true);
    await windowOf(h.state)!.submitLane.whenIdle();
    assert.equal(h.calls.length, 0);
    assert.equal(h.receipts()[0]?.acceptance, 'not-accepted');
    assert.equal(h.receipts()[0]?.restore, false);
  } finally { await h.ctx.fiber.dispose(); }
});

test('U2: queued input frozen before delivery gets a source-surface rejection', async () => {
  const h = await harness('success');
  try {
    submitTextViaLane(h.state, h.agent, h.logger, 'held', 'queue', 'text-drop');
    h.state.inputStopped = true;
    await windowOf(h.state)!.submitLane.whenIdle();
    assert.equal(h.calls.length, 0);
    assert.equal(h.receipts()[0]?.acceptance, 'not-accepted');
    assert.equal(h.receipts()[0]?.restore, true);
  } finally { await h.ctx.fiber.dispose(); }
});

test('U2: stale source submissions never project receipts into the next bound agent', async () => {
  const h = await harness('success');
  try {
    submitTextViaLane(h.state, h.agent, h.logger, 'old', 'queue', 'text-old');
    bindTestWindow(h.state, { handle: { agent: {} } as never });
    await windowOf(h.state)!.submitLane.whenIdle();
    assert.equal(h.calls.length, 0);
    assert.deepEqual(h.receipts(), []);
  } finally { await h.ctx.fiber.dispose(); }
});

test('U2: lock-race submit retains its submission identity', async () => {
  const h = await harness('success');
  try {
    h.state.inputStopped = true;
    handleAction(h.ctx, {} as never, h.state, h.logger, {
      type: 'submit', text: 'residual', attempt: 1, submissionId: 'text-lock',
    } as TuiAction);
    assert.equal(h.receipts()[0]?.submissionId, 'text-lock');
    assert.equal(h.receipts()[0]?.acceptance, 'not-accepted');
    assert.equal(h.calls.length, 0);
  } finally { await h.ctx.fiber.dispose(); }
});


test('a local queue edit cannot stand in for a composer operation', async t => {
  const h = await harness('success');
  t.after(() => h.ctx.fiber.dispose());
  submitTextViaLane(h.state, h.agent, h.logger, 'updated queue row', 'queue');
  await windowOf(h.state)!.submitLane.whenIdle();
  assert.equal(h.calls.length, 1);
  assert.deepEqual(h.receipts(), []);
});

test('U2: queue-edit handoff failures without a composer ID remain visible', async () => {
  const h = await harness('after');
  try {
    submitTextViaLane(h.state, h.agent, h.logger, 'edited queued text', 'queue');
    await windowOf(h.state)!.submitLane.whenIdle();
    const result = h.events.find((event) => event.kind === 'command_result');
    assert.ok(result);
    assert.equal((result.payload as Record<string, unknown>).outcome, 'warning');
    assert.match(String((result.payload as Record<string, unknown>).text), /post-append/);
    assert.equal(h.calls.length, 1);
  } finally { await h.ctx.fiber.dispose(); }
});

function nativeHarness(h: Awaited<ReturnType<typeof harness>>) {
  const entry = windowOf(h.state)!;
  const { sessionId, instance } = entry;
  const origin = { sessionId, instance, generation: 0, pane: 'main' as const };
  h.state.deliveredWindow = origin;
  const { onAction } = composeRuntimeCallbacks(h.ctx, { batchDelayMs: 1 }, h.state, h.logger);
  const action = { type: 'submit' as const, text: 'prompt', submissionId: 'op', attempt: 1, origin };
  return { entry, origin, onAction, action };
}

test('one outstanding attempt per ID, a monotonic settled watermark and independent IDs', () => {
  const ledger = new SubmissionLedger();
  for (const invalid of [0, -1, 0.1, NaN, Number.MAX_SAFE_INTEGER + 1]) {
    assert.equal(ledger.begin('a', invalid).finish, undefined);
  }
  assert.equal(ledger.begin('', 1).finish, undefined);
  const first = ledger.begin('a', 1).finish!;
  assert.equal(ledger.begin('a', 1).finish, undefined);
  assert.equal(ledger.begin('a', 2).reason, 'pending');
  assert.equal(ledger.begin('b', 1).finish!(), true);
  assert.equal(first(), true);
  for (const invalid of [0, -1, 0.5, NaN, Number.MAX_SAFE_INTEGER + 1]) {
    assert.equal(ledger.hasSettled('a', invalid), false);
  }
  const next = ledger.begin('a', 3).finish!;
  assert.equal(first(), false);
  assert.equal(ledger.begin('a', 3).finish, undefined);
  assert.equal(next(), true);
  for (const prior of [1, 2, 3]) assert.equal(ledger.begin('a', prior).finish, undefined);
  assert.equal(ledger.canBegin('a', 4), true);
});

test('retired native IDs stay retired while pending, ambiguous and cross-pane receipts survive compaction', () => {
  const ledger = new SubmissionLedger();
  const id = (i: number) => `text-${process.pid}-${i}`;
  const finish = ledger.begin(id(1), 1).finish!;
  ledger.begin(id(2), 1).finish!({ acceptance: 'unknown' });
  ledger.begin(id(3), 1).finish!({ acceptance: 'accepted' });
  ledger.requireCheck(id(3));
  const refused = ledger.begin(id(4), 1).finish!;
  assert.ok(ledger.bindSide(id(4), 1, 'original'));
  refused({ acceptance: 'not-accepted' });
  for (let i = 5; i <= 2048; i++) ledger.begin(id(i), 1).finish!({ acceptance: 'accepted' });
  assert.equal(ledger.lookup(id(5)), undefined);
  assert.equal(ledger.begin(id(5), 1).finish, undefined);
  assert.equal(ledger.begin(id(5), 2).reason, 'retired');
  assert.equal(ledger.begin(id(1), 2).finish, undefined);
  assert.ok(finish());
  assert.deepEqual(ledger.unresolved(), { pending: [], unknown: [id(2) + '/1', id(3) + '/1'] });
  assert.equal(ledger.begin(id(2), 2).finish, undefined);
  assert.equal(ledger.begin(id(3), 2).finish, undefined);
  assert.ok(ledger.begin(id(4), 2).finish);
  assert.equal(ledger.bindSide(id(4), 2, 'replacement'), false);
  const opaque = new SubmissionLedger();
  for (let i = 0; i < 512; i++) opaque.begin('opaque-' + i, 1).finish!();
  assert.equal(opaque.begin('overflow', 1).reason, 'full');
  assert.equal(opaque.begin('opaque-0', 1).finish, undefined);
});

test('a main rejection can be retried after compaction but unknown delivery cannot', () => {
  const ledger = new SubmissionLedger();
  const id = (n: number) => `img-${process.pid}-${n}`;
  ledger.begin(id(1), 1).finish!({ acceptance: 'not-accepted' });
  ledger.begin(id(2), 1).finish!({ acceptance: 'unknown' });
  for (let n = 3; n <= 1024; n++) ledger.begin(id(n), 1).finish!({ acceptance: 'accepted' });
  assert.equal(ledger.begin(id(1), 1).finish, undefined);
  assert.equal(ledger.begin(id(2), 2).finish, undefined);
  assert.ok(ledger.begin(id(1), 2).finish!({ acceptance: 'accepted' }));
});

test('an opaque arrival cannot retire an unseen older native submission', () => {
  const ledger = new SubmissionLedger();
  const later = `text-${process.pid}-100`;
  ledger.begin(later, 1).finish!({ acceptance: 'accepted' });
  for (let i = 0; i < 511; i++) ledger.begin('opaque-' + i, 1).finish!();
  assert.equal(ledger.begin('overflow', 1).reason, 'full');
  assert.equal(ledger.canBegin(`text-${process.pid}-99`, 1), true);
  assert.equal(ledger.begin(later, 1).finish, undefined);
});

test('a full ledger and a retired retry refuse undispatched work without locking the composer', async t => {
  const h = await harness('success');
  t.after(() => h.ctx.fiber.dispose());
  const { entry, action, onAction } = nativeHarness(h);
  const ledger = entry.submissions;
  const first = 'text-' + process.pid + '-1';
  ledger.begin(first, 1).finish!({ acceptance: 'accepted' });
  for (let i = 0; i < 511; i++) ledger.begin('pinned-' + i, 1).finish!({ acceptance: 'unknown' });
  ledger.begin(`text-${process.pid}-2`, 1).finish!({ acceptance: 'unknown' });
  assert.equal(ledger.lookup(first), undefined);
  for (const [submissionId, attempt] of [[first, 2], ['next', 1]] as const) {
    onAction({ ...action, submissionId, attempt });
    assert.equal(h.events.at(-1)?.kind, 'submission-status');
    assert.partialDeepStrictEqual(h.events.at(-1)?.payload, {
      submissionId, attempt, acceptance: 'not-accepted',
      reason: translate(submissionId === first ? 'submit.retired' : 'submit.full'),
    });
  }
  assert.equal(h.calls.length, 0);
  assert.equal(ledger.unresolved().unknown.length, 512);
});

test('an overtaking copy never evicts a later native ID or retires the waiting command', () => {
  const ledger = new SubmissionLedger();
  const id = (n: number) => 'cmd-' + process.pid + '-' + n;
  ledger.begin(id(12), 1).finish!({ acceptance: 'accepted' });
  const older = ledger.begin(id(10), 1).finish!;
  for (let i = 0; i < 510; i++) ledger.begin('opaque-' + i, 1).finish!();
  assert.equal(ledger.begin(id(11), 1).reason, 'full');
  assert.equal(ledger.lookup(id(12))?.settled, 1);
  older({ acceptance: 'accepted' });
  assert.ok(ledger.begin(id(11), 1).finish);
  assert.equal(ledger.lookup(id(10)), undefined);
  assert.equal(ledger.lookup(id(12))?.settled, 1);
});

test('a failed replacement drops the half-disposed live entry', async t => {
  const h = await harness('success');
  t.after(() => h.ctx.fiber.dispose());
  const { entry } = nativeHarness(h);
  entry.disposeQueueWatch = () => { throw new Error('cleanup refused'); };
  const handle = { ...entry.handle, agent: { ...h.agent } as Agent };
  assert.throws(() => ensureLiveEntry(h.state, handle), /cleanup refused/);
  assert.equal(h.state.activeSessionId, null);
  assert.equal(liveTableOf(h.state).has(entry.sessionId), false);
  assert.notEqual(ensureLiveEntry(h.state, handle), entry);
});

test('a hidden window bounds unacknowledged terminal events and publishes each exactly once', async t => {
  const h = await harness('success');
  t.after(() => h.ctx.fiber.dispose());
  const { entry, action } = nativeHarness(h);
  const submit = (i: number, attempt = 1) => {
    const submissionId = `cmd-${process.pid}-${i}`;
    const receipt = claimSubmission(h.state, { ...action, submissionId, attempt });
    receipt?.({ seq: 0, control: true, kind: 'submission-receipt', payload: { submissionId, acceptance: 'accepted' } });
    return !!receipt;
  };
  entry.rebindActive = true;
  for (let i = 1; i <= 512; i++) assert.equal(submit(i), true);
  assert.equal(submit(1, 2), false);
  assert.equal(submit(513), false);
  assert.equal(entry.submissions.deferred.size, 512);
  assert.equal(h.events.length, 0);
  entry.rebindActive = false;
  reconcileSubmissions(h.state, entry);
  reconcileSubmissions(h.state, entry);
  assert.equal(h.receipts().length, 512);
  assert.equal(entry.submissions.deferred.size, 0);
  assert.equal(submit(514), true);
  assert.equal(submit(1), false);
  assert.equal(h.receipts().length, 513);
});

test('native writes require the published view and an attempt, duplicate callbacks never re-enter the host', async t => {
  const h = await harness('success');
  t.after(() => h.ctx.fiber.dispose());
  const { onAction, action, origin } = nativeHarness(h);
  onAction({ type: 'submit', text: action.text, submissionId: action.submissionId, origin });
  onAction({ type: 'submit', text: action.text, submissionId: action.submissionId, attempt: 1 });
  onAction({ ...action, origin: { ...origin, generation: 1 } });
  onAction({ ...action, origin: { ...origin, pane: 'side' } });
  onAction({ ...action, origin: { ...origin, sessionId: 'foreign' } });
  onAction({ ...action, origin: { ...origin, instance: 'expired' } });
  assert.equal(windowOf(h.state)!.submitLane.snapshot().length, 0);
  const member = { type: 'member-submit' as const, sessionId: origin.sessionId, generation: origin.generation,
    submissionId: 'member', attempt: 1, childSessionId: 'child', text: 'input', origin: { ...origin, pane: 'member' as const } };
  assert.equal(acceptsNativeAction(h.state, member), true);
  assert.equal(acceptsNativeAction(h.state, { ...member, origin }), false);
  assert.equal(acceptsNativeAction(h.state, { ...member, childSessionId: '' }), false);
  assert.equal(acceptsNativeAction(h.state, { ...member, generation: 1 }), false);
  onAction(action);
  onAction(action);
  onAction({ ...action, attempt: 2 });
  await windowOf(h.state)!.submitLane.whenIdle();
  assert.equal(h.calls.length, 1);
  assert.partialDeepStrictEqual(h.events.find(e => e.kind === 'submission-status')?.payload, {
    submissionId: 'op', instance: origin.instance, attempt: 2, acceptance: 'pending', pendingAttempt: 1,
  });
  onAction(action);
  onAction({ ...action, attempt: 2 });
  await windowOf(h.state)!.submitLane.whenIdle();
  assert.equal(h.calls.length, 2);
  assert.deepEqual(h.receipts().map(r => [r.instance, r.attempt, r.acceptance]), [
    [origin.instance, 1, 'accepted'], [origin.instance, 2, 'accepted'],
  ]);
});

test('lost member receipts reconcile against the original child, never a same-ID message on the parent', async t => {
  const h = await harness('success');
  t.after(() => h.ctx.fiber.dispose());
  const { entry, origin, action, onAction } = nativeHarness(h);
  const member = { ...action, origin: { ...origin, pane: 'member' as const } };
  const receipt = claimSubmission(h.state, member)!;
  const native = h.state.native!;
  const push = native.pushEvents;
  native.pushEvents = () => { throw new Error('lost before ingress'); };
  assert.throws(() => receipt({ kind: 'member_receipt', seq: 0xffffffff, payload: {
    submissionId: action.submissionId, childSessionId: 'member', messageId: 'same', accepted: true,
  }, control: true }), /lost before ingress/);
  native.pushEvents = push;
  Object.assign(h.agent, { inbox: { nextStep: [], nextTurn: [{ id: 'same' }] } });
  reconcileSubmissions(h.state, entry);
  onAction({ type: 'submission-check', origin, submissionId: action.submissionId, attempt: 1 });
  const checks = h.events.filter(event => event.kind === 'submission-status');
  assert.equal(checks.length, 2);
  for (const event of checks) {
    assert.deepEqual(event.payload, {
      submissionId: action.submissionId, attempt: 1, instance: entry.instance,
      acceptance: 'accepted', messageId: 'same', recipient: 'member',
    });
  }
  assert.equal(h.calls.length, 0);
});

test('same session ID, new handle: neither disposal nor a late outcome can reach the replacement', async t => {
  const h = await harness('success');
  t.after(() => h.ctx.fiber.dispose());
  const { entry, origin, action, onAction } = nativeHarness(h);
  assert.equal(ensureLiveEntry(h.state, entry.handle), entry);
  const token = deliveryToken(h.state);
  assert.equal(deliveryAllowed(h.state, token), true);
  const oldReceipt = claimSubmission(h.state, action)!;
  const replacement = ensureLiveEntry(h.state, { ...entry.handle, agent: { ...h.agent } as Agent });
  assert.equal(replacement.sessionId, entry.sessionId);
  assert.notEqual(replacement.instance, entry.instance);
  h.state.activeSessionId = replacement.sessionId;
  h.state.deliveredWindow = { ...origin, instance: replacement.instance };
  dropLiveEntry(h.state, entry);
  assert.equal(windowOf(h.state), replacement);
  assert.equal(deliveryAllowed(h.state, token), false);
  assert.equal(claimSubmission(h.state, action), undefined);
  onAction(action);
  const current = { ...action, origin: { ...origin, instance: replacement.instance } };
  onAction(current);
  oldReceipt({ kind: 'submission-receipt', control: true, seq: 0, payload: { submissionId: action.submissionId, acceptance: 'not-accepted' } });
  assert.deepEqual(h.receipts(), []);
  assert.equal(replacement.submissions.canBegin(action.submissionId, 2), false);
  await windowOf(h.state)!.submitLane.whenIdle();
  assert.equal(h.calls.length, 1);
  assert.deepEqual(h.receipts().map(r => [r.instance, r.attempt, r.acceptance]), [[replacement.instance, 1, 'accepted']]);
});

test('a main draft sent to another entry settles on the main composer with the recipient message ID', async t => {
  const main = await harness('success');
  const side = await harness('after');
  t.after(() => main.ctx.fiber.dispose());
  t.after(() => side.ctx.fiber.dispose());
  const { action, entry } = nativeHarness(main);
  const receipt = claimSubmission(main.state, action);
  assert.ok(receipt);
  submitTextViaLane(side.state, side.agent, side.logger, action.text, 'queue', action.submissionId,
    { state: main.state, agent: main.agent, current: () => true }, undefined, receipt);
  await windowOf(side.state)!.submitLane.whenIdle();
  assert.equal(main.calls.length, 0);
  assert.equal(side.calls.length, 1);
  assert.deepEqual(side.receipts(), []);
  assert.notEqual(entry.sessionId, side.agent.session.id);
  assert.deepEqual(main.receipts().map(r => [r.instance, r.recipient, r.acceptance, r.messageId]),
    [[entry.instance, side.agent.session.id, 'accepted', (side.calls[0]!.message as { id: string }).id]]);
  assert.equal(claimSubmission(main.state, action), undefined);
});

test('host handoff may switch views: settle on the source and deliver once when that instance returns', async t => {
  const h = await harness('success');
  t.after(() => h.ctx.fiber.dispose());
  const { entry, origin, action, onAction } = nativeHarness(h);
  const host = h.agent.followup;
  Object.assign(h.agent, {
    followup(message: Parameters<Agent['followup']>[0]) {
      host(message);
      h.state.activeSessionId = null;
      h.state.deliveredWindow = { sessionId: 'other', generation: 1, instance: 'B' };
    },
  });
  onAction(action);
  await windowOf(h.state)!.submitLane.whenIdle();
  assert.equal(h.calls.length, 1);
  assert.deepEqual(h.receipts(), []);
  assert.equal(entry.submissions.deferred.size, 1);
  assert.equal(entry.submissions.canBegin(action.submissionId, 1), false);
  h.state.activeSessionId = entry.sessionId;
  flushSubmissionReceipts(h.state, entry);
  assert.deepEqual(h.receipts(), []);
  h.state.deliveredWindow = { ...origin, generation: 2 };
  flushSubmissionReceipts(h.state, entry);
  flushSubmissionReceipts(h.state, entry);
  assert.deepEqual(h.receipts().map(r => [r.instance, r.recipient, r.acceptance, r.messageId]),
    [[entry.instance, entry.sessionId, 'accepted', (h.calls[0]!.message as { id: string }).id]]);
});

for (const status of ['queue-full', 'timeout', 'disconnected']) {
  test('transport failure after handoff never repeats a business write or ambiguous receipt: ' + status, async t => {
    const h = await harness('success');
    t.after(() => h.ctx.fiber.dispose());
    const { entry, onAction, action } = nativeHarness(h);
    let attempts = 0;
    h.state.native!.pushEvents = batch => {
      if (batch.some(event => event.kind === 'submission-receipt')) {
        attempts++;
        throw new Error(status);
      }
    };
    onAction(action);
    await windowOf(h.state)!.submitLane.whenIdle();
    onAction(action);
    await windowOf(h.state)!.submitLane.whenIdle();
    flushSubmissionReceipts(h.state, entry);
    assert.equal(h.calls.length, 1);
    assert.equal(attempts, 1);
    assert.equal(entry.submissions.canBegin(action.submissionId, 1), false);
    assert.deepEqual(entry.submissions.unresolved().unknown, ['op/1']);
    h.state.native!.pushEvents = batch => { h.events.push(...batch); };
    const resync = { ...action.origin, type: 'resync' as const, fromSeq: 0, origin: action.origin };
    handleResyncAction(h.state, resync);
    assert.deepEqual(h.events.map(event => event.kind).slice(-3), ['resync', 'submission_queue', 'submission-status']);
    assert.partialDeepStrictEqual(h.events.at(-1)?.payload, {
      acceptance: 'accepted', evidence: 'queued', instance: entry.instance, messageId: (h.calls[0]!.message as { id: string }).id,
    });
    assert.deepEqual(entry.submissions.unresolved().unknown, []);
    handleResyncAction(h.state, resync);
    assert.equal(h.events.filter(event => event.kind === 'submission-status').length, 1);
    assert.equal(h.calls.length, 1);
  });
}

test('request matching requires the exact entry, request kind, nonce, revision and optional tool call', async t => {
  const h = await harness('success');
  t.after(() => h.ctx.fiber.dispose());
  const { origin } = nativeHarness(h);
  const request = { ...origin, kind: 'approval' as const, requestId: 'n', revision: 2, callId: 'call' };
  const answer = { type: 'approve' as const, approvalKey: 'call', origin, requestId: 'n', revision: 2 };
  assert.equal(matchesRequest(request, answer), true);
  assert.equal(matchesRequest(request, { ...answer, origin: { ...origin, generation: 2 } }), true);
  assert.equal(matchesRequest(request, { ...answer, origin: { ...origin, instance: 'new' } }), false);
  assert.equal(matchesRequest(request, { ...answer, approvalKey: 'other' }), false);
  assert.equal(matchesRequest(request, { ...answer, revision: 1 }), false);
  assert.equal(matchesRequest(request, { ...answer, requestId: 'past' }), false);
  assert.equal(matchesRequest({ ...request, kind: 'plan-review' }, answer), false);
  const review = { ...request, kind: 'plan-review' as const };
  const decision = { ...answer, type: 'plan-review-decision' as const, value: 'approve' as const,
    sessionId: origin.sessionId, generation: origin.generation };
  assert.equal(matchesRequest(review, decision), true);
  assert.equal(matchesRequest(review, { ...decision, sessionId: 'other' }), false);
  assert.equal(matchesRequest(review, { ...decision, requestId: 'other' }), false);
  const question = { ...origin, kind: 'question' as const, requestId: 'q', revision: 0 };
  assert.equal(matchesRequest(question, { type: 'question-answer', origin, requestId: 'q', revision: 0, answers: [] }), true);
  assert.equal(matchesRequest(question, { type: 'question-answer', origin, requestId: 'q', answers: [] } as unknown as TuiAction), false);
});

test('terminal refusals require the source claim and settle each attempt only once', async t => {
  const h = await harness('success');
  t.after(() => h.ctx.fiber.dispose());
  const { entry, origin } = nativeHarness(h);
  const action = { type: 'shell-execute' as const, command: 'pwd', sessionId: entry.sessionId,
    origin, submissionId: 'terminal', attempt: 1 };
  const send = (input: TuiAction, agent: Agent | null) =>
    handleTerminalAction(h.ctx, h.state, h.logger, input, agent);
  send(action, null);
  send(action, null);
  send({ ...action, sessionId: 'foreign', attempt: 2 }, h.agent);
  send({ ...action, origin: { ...origin, instance: 'old' }, attempt: 3 }, null);
  h.state.activeSessionId = null;
  send({ ...action, attempt: 3 }, null);
  assert.equal(entry.submissions.canBegin(action.submissionId, 2), false);
  assert.equal(entry.submissions.canBegin(action.submissionId, 3), true);
  const refusals = h.events.filter(e => e.kind === 'shell-submit-rejected');
  assert.deepEqual(refusals.map(({ sessionId, payload }) => {
    assert.ok(payload && typeof payload === 'object' && !Array.isArray(payload));
    assert.ok(payload.reason);
    return [sessionId, payload.instance, payload.submissionId, payload.attempt];
  }), [1, 2].map(attempt => [entry.sessionId, entry.instance, 'terminal', attempt]));
});

test('command results wait for the selected entry to match the published window', async t => {
  const h = await harness('success');
  t.after(() => h.ctx.fiber.dispose());
  const { entry, origin } = nativeHarness(h);
  h.state.deliveredWindow = { ...origin, instance: 'old' };
  pushCommandResult(h.state, 'stale');
  h.state.deliveredWindow = origin;
  h.state.activeSessionId = 'other';
  pushCommandResult(h.state, 'elsewhere');
  h.state.activeSessionId = null;
  pushCommandResult(h.state, 'detached');
  assert.equal(h.events.length, 0);
  h.state.activeSessionId = entry.sessionId;
  pushCommandResult(h.state, 'visible', 'success', true);
  assert.deepEqual(h.events.map(e => [e.sessionId, e.kind, e.payload]),
    [[entry.sessionId, 'command_result', { text: 'visible', outcome: 'success', toast: true }]]);
});

test('a refused attempt joins the current tail with a new message ID', async t => {
  const h = await harness('before');
  t.after(() => h.ctx.fiber.dispose());
  const { onAction, action } = nativeHarness(h);
  onAction(action);
  await windowOf(h.state)!.submitLane.whenIdle();
  assert.equal(h.receipts()[0]?.acceptance, 'not-accepted');
  onAction({ ...action, text: 'queued later', submissionId: 'another' });
  onAction({ ...action, text: 'edited', attempt: 2, scope: 'queue' });
  await windowOf(h.state)!.submitLane.whenIdle();
  const calls = h.calls.map(c => c.message as { id: string; content: Array<{ text: string }> });
  assert.deepEqual(calls.map(c => c.content[0]?.text), ['prompt', 'queued later', 'edited']);
  assert.notEqual(calls[0]?.id, calls[2]?.id);
  assert.deepEqual(h.receipts().map(e => [e.submissionId, e.attempt]), [['op', 1], ['another', 1], ['op', 2]]);
});

for (const evidence of ['queued', 'withdrawn', 'user'] as const) {
  test('an unknown handoff checks the original ID without re-entering delivery: ' + evidence, async t => {
    const h = await harness('unknown');
    t.after(() => h.ctx.fiber.dispose());
    const { onAction, action, entry } = nativeHarness(h);
    const check = { ...action, type: 'submission-check' as const };
    onAction(action);
    await windowOf(h.state)!.submitLane.whenIdle();
    const message = h.calls[0]!.message as { id: string };
    assert.equal(h.receipts()[0]?.messageId, message.id);
    assert.equal(h.receipts()[0]?.acceptance, 'unknown');
    assert.equal(entry.submissions.canBegin('op', 2), false);
    onAction({ ...action, attempt: 2 });
    onAction({ ...check, attempt: 0 });
    h.agent.session.append('agent/inbox/spliced', { target: 'next-turn', start: 0,
      inserted: [{ ...message, id: 'unrelated' }] } as never);
    onAction(check);
    const latest = () => h.events.filter(e => e.kind === 'submission-status').at(-1)?.payload;
    assert.partialDeepStrictEqual(latest(), { acceptance: 'unknown', messageId: message.id, attempt: 1 });
    if (evidence === 'user') {
      h.agent.session.append('user/message', message as never, { surfaceOp: 'append' });
    } else {
      h.agent.session.append('agent/inbox/spliced', { target: 'next-turn', start: 1, inserted: [message] } as never);
      if (evidence === 'withdrawn') h.agent.session.append('agent/inbox/spliced', {
        target: 'next-turn', start: 1, removedCount: 1, inserted: [], outcome: 'canceled',
      });
    }
    onAction(check);
    assert.partialDeepStrictEqual(latest(), { acceptance: 'accepted', evidence, messageId: message.id, attempt: 1 });
    await windowOf(h.state)!.submitLane.whenIdle();
    assert.equal(h.calls.length, 1);
  });
}

test('cancel preparation names the source entry and attempt, never the surrounding queued drafts', async t => {
  const h = await harness('success');
  t.after(() => h.ctx.fiber.dispose());
  const { action, origin, onAction } = nativeHarness(h);
  const cancel = { type: 'submission-cancel' as const, origin, submissionId: action.submissionId, attempt: 1 };
  onAction({ ...action, submissionId: 'A', text: 'first' });
  onAction(action);
  onAction({ ...action, submissionId: 'C', text: 'last' });
  onAction({ ...cancel, origin: { ...origin, instance: 'other' } });
  onAction({ ...cancel, attempt: 2 });
  assert.equal(windowOf(h.state)!.submitLane.snapshot().length, 3);
  onAction(cancel);
  assert.equal(windowOf(h.state)!.submitLane.snapshot().length, 2);
  await windowOf(h.state)!.submitLane.whenIdle();
  assert.deepEqual(h.receipts().map(r => [r.submissionId, r.acceptance]), [
    ['A', 'accepted'], ['op', 'not-accepted'], ['C', 'accepted'],
  ]);
  onAction({ ...action, attempt: 2 });
  onAction(cancel);
  await windowOf(h.state)!.submitLane.whenIdle();
  assert.equal(h.receipts().at(-1)?.acceptance, 'accepted');
  assert.equal(h.calls.length, 3);
});

test('cross-window unknown looks only in the original child instance and settles on its parent', async t => {
  const main = await harness('success');
  const side = await harness('unknown');
  t.after(() => main.ctx.fiber.dispose());
  t.after(() => side.ctx.fiber.dispose());
  const { entry, action } = nativeHarness(main);
  const receipt = claimSubmission(main.state, action)!;
  const child = windowOf(side.state)!;
  const id = action.submissionId;
  const opening = 'first-opening';
  assert.ok(entry.submissions.bindSide(id, action.attempt, opening, child));
  assert.equal(entry.submissions.bindSide(id, action.attempt, 'another', child), false);
  assert.equal(entry.submissions.bindSide(id, action.attempt, opening, { ...child, instance: 'other' }), false);
  let visible = { ...child, instance: 'replacement' };
  main.state.sideChats = { recipient: (parent: Agent, wanted: string) => {
    assert.equal(parent, main.agent);
    assert.equal(wanted, opening);
    return visible;
  } } as RuntimeState['sideChats'];
  submitTextViaLane(side.state, side.agent, side.logger, action.text, 'queue', id,
    { state: main.state, agent: main.agent, current: () => true }, undefined, receipt);
  await windowOf(side.state)!.submitLane.whenIdle();
  const original = side.calls[0]!.message as { id: string };
  assert.partialDeepStrictEqual(main.receipts()[0], {
    instance: entry.instance, attempt: 1, recipient: child.sessionId,
    acceptance: 'unknown', messageId: original.id,
  });
  // Even an exact message ID in the wrong entry is not delivery evidence.
  main.agent.session.append('user/message', original as never, { surfaceOp: 'append' });
  side.agent.session.append('user/message', original as never, { surfaceOp: 'append' });
  reconcileSubmissions(main.state, entry);
  assert.partialDeepStrictEqual(main.events.at(-1)?.payload, { acceptance: 'unknown', recipient: child.sessionId });
  assert.deepEqual(entry.submissions.unresolved().unknown, [id + '/1']);
  visible = child;
  reconcileSubmissions(main.state, entry);
  assert.deepEqual(entry.submissions.unresolved().unknown, []);
  assert.partialDeepStrictEqual(main.events.at(-1)?.payload, {
    instance: entry.instance, acceptance: 'accepted', evidence: 'user', recipient: child.sessionId, messageId: original.id,
  });
  assert.equal(main.calls.length, 0);
  assert.equal(side.calls.length, 1);
  assert.deepEqual(side.receipts(), []);
});

test('a missing cursor cannot turn a status check into a fresh or duplicate write', async t => {
  const h = await harness('success');
  t.after(() => h.ctx.fiber.dispose());
  const { entry, action, onAction } = nativeHarness(h);
  onAction({ ...action, type: 'submission-check' });
  assert.partialDeepStrictEqual(h.events.at(-1)?.payload, { acceptance: 'unknown', submissionId: 'op' });
  onAction(action);
  onAction({ ...action, attempt: 2 });
  await windowOf(h.state)!.submitLane.whenIdle();
  assert.equal(h.calls.length, 0);
  assert.deepEqual(entry.submissions.unresolved().unknown, ['op/1']);
});

test('a missed progress update cannot interrupt the operation or lose its final outcome', async t => {
  const h = await harness('success');
  t.after(() => h.ctx.fiber.dispose());
  const { entry, action } = nativeHarness(h);
  const emit = claimSubmission(h.state, action)!;
  const actual = h.state.native!.pushEvents;
  h.state.native!.pushEvents = () => { throw new Error('disconnected'); };
  const shell = { kind: 'dsh-build/shell', seq: 0, payload: { submissionId: 'op' }, control: true };
  emit(shell, 'progress');
  h.state.native!.pushEvents = actual;
  emit(shell);
  reconcileSubmissions(h.state, entry);
  assert.equal(h.events.filter(e => e.kind === 'dsh-build/shell').length, 1);
  assert.deepEqual(entry.submissions.unresolved(), { pending: [], unknown: [] });
});

test('no correlation after reconnect leaves the write unknown even if an unrelated record appeared', async t => {
  const h = await harness('success');
  t.after(() => h.ctx.fiber.dispose());
  const { entry, action, onAction } = nativeHarness(h);
  entry.submissions.begin(action.submissionId, 1).finish!({ acceptance: 'unknown' });
  const unlinked = { id: 'unlinked', content: 'prompt' };
  entry.session.append('user/message', unlinked as never, { surfaceOp: 'append' });
  for (let turn = 0; turn < 2; turn++) {
    reconcileSubmissions(h.state, entry);
    assert.partialDeepStrictEqual(h.events.at(-1)?.payload, { acceptance: 'unknown', submissionId: action.submissionId });
    onAction({ ...action, attempt: 2 });
  }
  await windowOf(h.state)!.submitLane.whenIdle();
  assert.deepEqual(entry.submissions.unresolved().unknown, ['op/1']);
  assert.equal(h.calls.length, 0);
});

test('a claim can return before the step, and only the matching user record links a turn end', () => {
  const log: unknown[] = [];
  const agent = {
    session: { snapshotEvents: () => log },
    inbox: { nextStep: [], nextTurn: [] },
  } as unknown as Agent;
  const add = (type: string, data: unknown) => log.push({ seq: log.length, type, data });
  const splice = (inserted: unknown[], removedCount = 0) => {
    add('agent/inbox/spliced', { target: 'next-turn', start: 0, removedCount, inserted });
  };
  add('turn/start', { turn: 1 });
  add('step/start', { step: 1 });
  add('user/message', { id: 'wrong' });
  assert.equal(deliveryEvidence(agent, 'B'), undefined);
  splice([{ id: 'B' }]);
  assert.equal(deliveryEvidence(agent, 'B'), 'queued');
  splice([], 1);
  assert.equal(deliveryEvidence(agent, 'B'), 'claimed');
  splice([{ id: 'B' }]);
  add('turn/end', { turn: 1 });
  assert.equal(deliveryEvidence(agent, 'B'), 'queued');
  add('turn/start', { turn: 2 });
  splice([], 1);
  add('step/start', { step: 2 });
  assert.equal(deliveryEvidence(agent, 'B'), 'claimed');
  add('user/message', { id: 'B' });
  add('turn/end', { turn: 1 });
  assert.equal(deliveryEvidence(agent, 'B'), 'user');
  add('turn/end', { turn: 2 });
  assert.equal(deliveryEvidence(agent, 'B'), 'ended');
});

test('step starts, a foreign session and a different message never settle the probe', async t => {
  const h = await harness('success');
  t.after(() => h.ctx.fiber.dispose());
  const ctx = new Context();
  t.after(() => ctx.fiber.dispose());
  const agent = { ...h.agent, ctx } as Agent;
  const probe = observeSubmissionAcceptance(agent, 'B');
  t.after(() => probe.dispose());
  h.agent.session.append('agent/inbox/spliced', { target: 'next-turn', start: 0, inserted: [{ id: 'other' }] } as never);
  ctx.emit('session/event', {} as never, { type: 'user/message', data: { id: 'B' } } as never);
  ctx.emit('session/event', h.agent.session, { type: 'step/start', data: { step: 1 } } as never);
  ctx.emit('agent/inbox/claimed', { agent: {}, message: { id: 'B' } } as never);
  assert.equal(probe.acceptance(true), 'unknown');
  ctx.emit('agent/inbox/claimed', { agent, message: { id: 'B' } } as never);
  assert.equal(probe.acceptance(), 'accepted');
  assert.equal(probe.claimed, true);
  ctx.emit('agent/inbox/inserted', { agent, message: { id: 'B' } } as never);
  assert.equal(probe.claimed, false);
});

test('a thrown send can be verified by its exact durable splice even after an immediate claim', () => {
  const splice = (seq: number, inserted: unknown[]) => ({
    seq, type: 'agent/inbox/spliced',
    data: { target: 'next-turn', start: 0, removedCount: inserted.length ? 0 : 1, inserted },
  });
  const log = [splice(0, [{ id: 'B' }]), splice(1, [])];
  const agent = {
    session: { get seq() { return log.length; }, snapshotEvents: () => log },
    inbox: { nextStep: [], nextTurn: [] },
  } as unknown as Agent;
  const probe = observeSubmissionAcceptance(agent, 'B');
  try {
    assert.equal(probe.acceptance(true), 'unknown', 'do not credit an earlier handoff');
    log.push(splice(2, [{ id: 'B' }]), splice(3, []));
    assert.equal(probe.acceptance(true), 'accepted');
  } finally {
    probe.dispose();
  }
});
