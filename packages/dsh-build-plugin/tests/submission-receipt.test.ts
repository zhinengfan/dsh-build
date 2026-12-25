import { test } from 'node:test';
import assert from 'node:assert/strict';
import { Context } from '@deepseek-ai/cordis';
import type { Logger } from '@deepseek-ai/cordis';
import { testSession } from './helpers/session.js';
import type { Agent } from '@deepseek-ai/dsh-agent';
import type { RuntimeState } from '../src/runtime/state.js';
import type { PresentationEvent, TuiAction } from '../src/types.js';
import { handleAction } from '../src/index.js';
import { SubmitLane } from '../src/runtime/submit-lane.js';
import { SubmissionQueueProjection } from '../src/runtime/submission-queue.js';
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
    submitLane: new SubmitLane(), queueProjection: new SubmissionQueueProjection(),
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
    await h.state.submitLane.whenIdle();
    assert.equal(h.calls.length, 1);
    assert.equal(h.receipts().length, 1);
    assert.equal(h.receipts()[0]?.submissionId, 'text-before');
    assert.equal(h.receipts()[0]?.acceptance, 'not-accepted');
    assert.match(String(h.receipts()[0]?.reason), /non-JSON/);
    assert.equal(h.errors.length, 1);
    assert.deepEqual(h.state.submitLane.snapshot(), []);
  } finally { await h.ctx.fiber.dispose(); }
});

test('U2: post-append steer failure remains accepted even with an empty Inbox', async () => {
  const h = await harness('after');
  try {
    submitTextViaLane(h.state, h.agent, h.logger, 'direction', 'steer', 'text-after');
    await h.state.submitLane.whenIdle();
    assert.equal(h.calls.length, 1);
    assert.equal(h.calls[0]?.kind, 'steer');
    assert.equal(h.receipts().length, 1);
    assert.equal(h.receipts()[0]?.acceptance, 'accepted');
    assert.match(String(h.receipts()[0]?.reason), /post-append/);
    assert.ok(h.state.queueProjection.textOf((h.calls[0]?.message as { id: string }).id), 'accepted metadata retained');
  } finally { await h.ctx.fiber.dispose(); }
});

test('U2: unavailable acceptance seam is explicitly unknown, never guessed successful', async () => {
  const h = await harness('unknown');
  try {
    submitTextViaLane(h.state, h.agent, h.logger, 'draft', 'queue', 'text-unknown');
    await h.state.submitLane.whenIdle();
    assert.equal(h.calls.length, 1);
    assert.equal(h.receipts()[0]?.acceptance, 'unknown');
    assert.equal(h.receipts()[0]?.restore, true);
  } finally { await h.ctx.fiber.dispose(); }
});

test('U2: successful FIFO text submissions each receive their own accepted receipt', async () => {
  const h = await harness('success');
  try {
    submitTextViaLane(h.state, h.agent, h.logger, 'first', 'queue', 'text-1');
    submitTextViaLane(h.state, h.agent, h.logger, 'second', 'queue', 'text-2');
    await h.state.submitLane.whenIdle();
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
    const id = h.state.submitLane.snapshot()[0]!.id;
    assert.equal(h.state.submitLane.cancel(id), true);
    await h.state.submitLane.whenIdle();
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
    await h.state.submitLane.whenIdle();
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
    await h.state.submitLane.whenIdle();
    assert.equal(h.calls.length, 0);
    assert.deepEqual(h.receipts(), []);
  } finally { await h.ctx.fiber.dispose(); }
});

test('U2: lock-race submit retains its submission identity', async () => {
  const h = await harness('success');
  try {
    h.state.inputStopped = true;
    handleAction(h.ctx, {} as never, h.state, h.logger, {
      type: 'submit', text: 'residual', submissionId: 'text-lock',
    } as TuiAction);
    assert.equal(h.receipts()[0]?.submissionId, 'text-lock');
    assert.equal(h.receipts()[0]?.acceptance, 'not-accepted');
    assert.equal(h.calls.length, 0);
  } finally { await h.ctx.fiber.dispose(); }
});


test('U2: queue-edit handoff failures without a composer ID remain visible', async () => {
  const h = await harness('after');
  try {
    submitTextViaLane(h.state, h.agent, h.logger, 'edited queued text', 'queue');
    await h.state.submitLane.whenIdle();
    const result = h.events.find((event) => event.kind === 'command_result');
    assert.ok(result);
    assert.equal((result.payload as Record<string, unknown>).outcome, 'warning');
    assert.match(String((result.payload as Record<string, unknown>).text), /post-append/);
    assert.equal(h.calls.length, 1);
  } finally { await h.ctx.fiber.dispose(); }
});
