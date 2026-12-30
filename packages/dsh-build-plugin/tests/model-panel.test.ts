import { test } from 'node:test';
import assert from 'node:assert/strict';
import { setImmediate } from 'node:timers/promises';
import type { Context, Logger } from '@deepseek-ai/cordis';
import type { ModelSelection } from '@deepseek-ai/dsh-agent';
import { LlmError, ReasoningEffortId } from '@deepseek-ai/dsh-llm';
import { handleModelPickerAction, runEffortCommand, runModelDirectSwitch } from '../src/actions/model.js';
import { buildModelPickerFlatEvent, buildSettingsPickerControlEvent, pushModelDetail } from '../src/pickers.js';
import { AgentTransitionCoordinator } from '../src/runtime/agent-transition.js';
import { withCommandSubmission } from '../src/runtime/command-attachments.js';
import { watchModelCatalog } from '../src/runtime/model-panel.js';
import { acceptsNativeAction } from '../src/runtime/window-control.js';
import { SubmitLane } from '../src/runtime/submit-lane.js';
import type { RuntimeState } from '../src/runtime/state.js';
import type { PresentationEvent, TuiAction } from '../src/types.js';
import { t } from '../src/i18n.js';
import { bindTestWindow, clearTestWindow } from './helpers/window.js';

type Frame = {
  stage: string; revision: number; snapshotId: number; projection: boolean; requestId?: string;
  current?: ModelSelection; saved?: ModelSelection; sessionOnly?: boolean; imageOnly?: boolean;
  models: { provider: string; id: string; capability: string; efforts: { id: string }[]; issue?: string }[];
  failures: { provider: string; issue: string }[]; text?: string;
  drafts?: string[]; queued?: string[]; capability?: string;
};
const logger = { error() {}, warn() {}, info() {}, debug() {} } as unknown as Logger;
const original = { provider: 'alpha', model: 'plain-name' };
const target = { provider: 'beta', model: 'vision-in-name-only' };
const rows = (provider: string) => [provider === 'alpha' ? original.model : target.model]
  .map(id => ({ provider, id, name: id }));
const supported = { inputModalities: ['image', 'text'], reasoning: { efforts: [{ id: 'light+1', name: 'Fast' }] } };
const textOnly = { inputModalities: ['text'] };

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>(done => { resolve = done; });
  return { promise, resolve };
}

function fixture(extra: Record<string, unknown> = {}, services: Record<string, unknown> = {}) {
  const pushed: PresentationEvent[] = [];
  const state = {
    modelCatalogRevision: 0, transitionCoordinator: new AgentTransitionCoordinator(), submitLane: new SubmitLane(),
    tuiReady: true, native: { pushEvents: (events: PresentationEvent[]) => pushed.push(...events) },
    settingsScope: 'user', settingsRevision: 4, languageEffective: 'zh', disposed: false, inputStopped: false,
  } as unknown as RuntimeState;
  const entry = bindTestWindow(state, { sessionId: 'main', modelSelection: { current: original } })!;
  state.deliveredWindow = { sessionId: entry.sessionId, instance: entry.instance, generation: 1 };
  const inbox = { nextStep: [] as unknown[], nextTurn: [] as unknown[] };
  const agent = entry.handle.agent;
  Object.assign(agent, { inbox });
  const reads: string[] = [];
  const listeners = new Map<string, (p?: string) => void>();
  let saved: ModelSelection = target;
  let saves = 0;
  const llm = {
    listProviders: () => [{ id: 'alpha' }, { id: 'beta' }],
    listModels: async (p: string) => { reads.push(p); return rows(p); },
    resolveModelInfo: async (p: string) => p === 'alpha' ? supported : textOnly,
    resolveCallConfig: async (selection: ModelSelection) => selection,
    ...extra,
  };
  const registry: Record<string, unknown> = {
    llm, agentDefaultModel: {
      currentSelection: () => saved,
      saveSelection: async (selection: ModelSelection) => { saved = selection; saves++; },
    },
    ...services,
  };
  const ctx = {
    get: (name: string) => registry[name],
    on(name: string, listener: (p?: string) => void) {
      listeners.set(name, listener);
      return () => listeners.delete(name);
    },
  } as unknown as Context;
  const dispose = watchModelCatalog(ctx, state);
  const notify = (p?: string) => listeners.get(p ? 'llm/models-updated' : 'llm/adapters-updated')?.(p);
  const frames = (kind = 'model_picker') => pushed.filter(event => event.kind === kind).map(event => event.payload as unknown as Frame);
  const send = (action: TuiAction) => handleModelPickerAction(ctx, state, logger, action);
  const open = async () => {
    const event = await buildModelPickerFlatEvent(ctx, state);
    assert.ok(event && event.kind === 'model_picker');
    return event.payload as unknown as Frame;
  };
  const apply = (frame: Frame, options: Partial<Extract<TuiAction, { type: 'model-apply' }>> = {}) =>
    send({ type: 'model-apply', requestId: 'confirmed', revision: frame.revision,
      snapshotId: frame.snapshotId, ...target, ...options });
  return {
    state, agent, ctx, entry, llm, inbox, pushed, reads, open, notify, listeners, frames, apply, send, dispose,
    setSaved: (selection: ModelSelection) => { saved = selection; }, saves: () => saves,
  };
}

test('open catalog refreshes only the notified provider, keeps the newest complete frame and rereads both selections', async () => {
  const gate = deferred<typeof supported>();
  let blocked = false;
  let signal: AbortSignal | undefined;
  let latest = false;
  const h = fixture({
    resolveModelInfo: async (provider: string, _id: string, read: AbortSignal) => {
      if (provider === 'beta' && blocked) { signal = read; return gate.promise; }
      if (provider === 'beta' && latest) return { ...supported, reasoning: { efforts: [{ id: 'off', name: 'Disabled' }] } };
      return provider === 'alpha' ? supported : textOnly;
    },
  });
  const initial = await h.open();
  assert.deepEqual(initial.models.map(m => [m.capability, m.efforts.map(e => e.id)]), [
    ['supported', ['light+1']], ['unsupported', []],
  ], 'neither name nor the absence of effort controls invents a capability');
  assert.deepEqual(initial.current, original);
  assert.deepEqual(initial.saved, target);
  blocked = true;
  h.notify('beta');
  await setImmediate();
  assert.equal(signal?.aborted, false);
  blocked = false;
  latest = true;
  h.agent.model.select(target);
  h.setSaved(original);
  h.notify('beta');
  await setImmediate();
  assert.equal(signal?.aborted, true);
  const [frame] = h.frames();
  assert.ok(frame && frame.projection && frame.revision > initial.revision);
  assert.equal(frame.snapshotId, initial.snapshotId);
  assert.equal(frame.models[1]?.capability, 'supported');
  assert.deepEqual(frame.models[1]?.efforts.map(e => e.id), ['off']);
  assert.deepEqual(frame.current, target);
  assert.deepEqual(frame.saved, original);
  gate.resolve(supported);
  await setImmediate();
  assert.equal(h.frames().length, 1);
  assert.deepEqual(h.reads, ['alpha', 'beta', 'beta', 'beta']);
  h.notify();
  await setImmediate();
  assert.deepEqual(h.reads.slice(-2), ['alpha', 'beta']);
  assert.equal(h.frames().length, 2);
  assert.equal(h.dispose(), true);
  assert.equal(h.listeners.size, 0);
  assert.equal(h.dispose(), false);
});

test('overlapping changes to different providers retain the other in-flight read, even during first open', async () => {
  const old = deferred<ReturnType<typeof rows>>();
  const slow = deferred<ReturnType<typeof rows>>();
  let alpha = 0;
  let beta = 0;
  const h = fixture({ listModels: async (p: string) => {
    if (p === 'alpha') return ++alpha === 1 ? old.promise : slow.promise;
    return ++beta === 1 ? rows(p) : [{ provider: p, id: 'new-b', name: 'B' }];
  } });
  const first = buildModelPickerFlatEvent(h.ctx, h.state);
  await setImmediate();
  h.notify('alpha');
  h.notify('beta');
  await setImmediate();
  assert.equal(h.frames().length, 0);
  slow.resolve([{ provider: 'alpha', id: 'new-a', name: 'A' }]);
  await setImmediate();
  assert.deepEqual(h.frames()[0]?.models.map(m => m.id), ['new-a', 'new-b']);
  assert.equal(h.frames()[0]?.projection, false, 'the first complete result opens the surface');
  assert.equal(await Promise.race([first, setImmediate('pending')]), undefined,
    'the obsolete /model command settles even if a provider ignores cancellation');
  old.resolve(rows('alpha'));
  await setImmediate();
  assert.equal(alpha, 2);
  assert.equal(beta, 2);
  assert.equal(h.frames().length, 1);
});

test('close, replacement and a same-id rebind discard late reads and prevent a pending selection', async () => {
  for (const cause of ['close', 'reopen', 'rebind', 'refresh']) {
    const gate = deferred<ModelSelection>();
    let signal: AbortSignal | undefined;
    const h = fixture({ resolveCallConfig: async (_selection: ModelSelection, read: AbortSignal) => {
      signal = read;
      return gate.promise;
    } });
    const first = await h.open();
    h.apply(first, { scope: 'profile' });
    await setImmediate();
    assert.equal(signal?.aborted, false);
    if (cause === 'close') h.send({ type: 'model-close', snapshotId: first.snapshotId });
    if (cause === 'reopen') {
      const next = await h.open();
      assert.notEqual(next.snapshotId, first.snapshotId);
      h.send({ type: 'model-close', snapshotId: first.snapshotId });
      h.notify('beta');
    }
    if (cause === 'rebind') {
      clearTestWindow(h.state);
      bindTestWindow(h.state, { sessionId: 'main', modelSelection: { current: original } });
    }
    if (cause === 'refresh') h.notify('beta');
    if (cause !== 'rebind') assert.equal(signal?.aborted, true);
    gate.resolve(target);
    await h.state.submitLane.whenIdle();
    await setImmediate();
    assert.deepEqual(h.agent.model.current(), original);
    assert.equal(h.saves(), 0);
    assert.deepEqual(h.frames().map(f => f.stage), ['refresh', 'reopen'].includes(cause) ? ['flat'] : []);
    if (cause === 'close') {
      h.notify();
      await setImmediate();
      assert.equal(h.frames().length, 0);
    }
  }
});

test('cancelled model checks release the submit lane even if an adapter ignores the signal', async () => {
  for (const blocked of ['listing', 'metadata', 'call']) {
    let waiting = false;
    let armed = false;
    const gate = deferred<void>();
    const pause = async (stage: string) => {
      if (armed && stage === blocked) {
        waiting = true;
        await gate.promise;
      }
    };
    const h = fixture({
      listModels: async (provider: string) => { await pause('listing'); return rows(provider); },
      resolveModelInfo: async () => { await pause('metadata'); return supported; },
      resolveCallConfig: async (s: ModelSelection) => { await pause('call'); return s; },
    });
    const frame = await h.open();
    armed = true;
    h.apply(frame, { scope: 'profile' });
    await setImmediate();
    assert.equal(waiting, true, blocked);
    h.send({ type: 'model-close', snapshotId: frame.snapshotId });
    let resumed = false;
    h.state.submitLane.enqueue(() => true, async () => { resumed = true; }, () => assert.fail(blocked));
    await setImmediate();
    assert.equal(resumed, true, blocked);
    gate.resolve();
    await setImmediate();
    assert.deepEqual(h.agent.model.current(), original);
    assert.equal(h.saves(), 0);
    assert.deepEqual(h.frames(), []);
  }
});

test('catalog invalidation cancels the pending effort lookup and refuses an obsolete action revision', async () => {
  let blocked = false;
  const gate = deferred<typeof supported>();
  const h = fixture({ resolveModelInfo: async (provider: string) => provider === 'beta' && blocked ? gate.promise : textOnly });
  const first = await h.open();
  blocked = true;
  h.send({ type: 'model-pick-model', requestId: 'request', ...target, revision: first.revision, snapshotId: first.snapshotId });
  await setImmediate();
  blocked = false;
  h.notify('beta');
  await setImmediate();
  gate.resolve(supported);
  await setImmediate();
  assert.deepEqual(h.frames().map(f => f.stage), ['flat']);
  h.apply(first);
  assert.equal(h.frames().at(-1)?.stage, 'failed');
  assert.equal(h.frames().at(-1)?.text, t('model.expired'));
  assert.deepEqual(h.agent.model.current(), original);
});

test('advertised route and exact call configuration must both be valid, and failures never expose credentials', async () => {
  const secret = 'sensitive-provider-output';
  for (const [code, message] of [
    ['MISSING_CREDENTIAL', t('model.unauthorized')], ['HTTP_403', t('model.unauthorized')],
    ['UNKNOWN_MODEL', t('model.removed', { model: target.model })],
    ['UNSUPPORTED_REASONING_EFFORT', t('model.effort_removed')],
    ['INVALID_CATALOG', t('model.capability_unavailable')],
  ] as const) {
    const h = fixture({ resolveCallConfig: async () => { throw Object.assign(new Error(secret), { code }); } });
    h.apply(await h.open(), { scope: 'profile' });
    await h.state.submitLane.whenIdle();
    assert.equal(h.frames()[0]?.text, message);
    assert.equal(JSON.stringify(h.pushed).includes(secret), false);
    assert.deepEqual(h.agent.model.current(), original);
    assert.equal(h.saves(), 0);
  }
  const h = fixture();
  const first = await h.open();
  h.llm.listModels = async () => [];
  h.apply(first, { scope: 'profile' });
  await h.state.submitLane.whenIdle();
  assert.equal(h.frames()[0]?.text, t('model.removed', { model: target.model }));
  assert.deepEqual(h.agent.model.current(), original);
  assert.equal(h.saves(), 0);
});

test('missing, unauthorized and temporarily unavailable providers are distinct from unsupported effort', async () => {
  const h = fixture({ listModels: async (p: string) => {
    if (p === 'alpha') throw { status: 401, message: 'hidden' };
    throw new Error('private route');
  } });
  const first = await h.open();
  assert.deepEqual(first.failures, [
    { provider: 'alpha', issue: 'unauthorized' }, { provider: 'beta', issue: 'unavailable' },
  ]);
  assert.doesNotMatch(JSON.stringify(first), /hidden|private route/);
  assert.deepEqual(await runEffortCommand(h.ctx, h.state, logger, 'auto'),
    { status: 'rejected', text: t('model.unauthorized'), outcome: 'error' });
  const removed = fixture({ listProviders: () => [{ id: 'beta' }], listModels: async () => rows('alpha') });
  const switched = await runModelDirectSwitch(removed.ctx, removed.state, logger, original.model, undefined);
  assert.equal(switched.status, 'rejected');
  assert.equal(switched.text, t('model.removed', { model: original.model }));
  const stale = fixture();
  stale.agent.model.select({ ...original, reasoningEffort: ReasoningEffortId('obsolete') });
  const attempt = await runModelDirectSwitch(stale.ctx, stale.state, logger, original.model, undefined);
  assert.equal(attempt.status, 'rejected');
  assert.match(attempt.text, /obsolete.*light\+1/);
  assert.equal(stale.agent.model.current()?.reasoningEffort, 'obsolete');
  assert.equal((await runEffortCommand(stale.ctx, stale.state, logger, 'auto')).status, 'applied');
  await stale.state.submitLane.whenIdle();
  assert.deepEqual(stale.agent.model.current(), original);
});

test('a provider-defined failure code can carry an authorization failure in the host facts', async () => {
  const h = fixture({ resolveCallConfig: async () => {
    throw LlmError.fromFailure({ message: 'private detail', code: 'PROVIDER_ACCESS_DENIED', status: 403 });
  } });
  h.apply(await h.open());
  await h.state.submitLane.whenIdle();
  assert.equal(h.frames()[0]?.text, t('model.unauthorized'));
  assert.doesNotMatch(JSON.stringify(h.pushed), /private detail/);
  assert.deepEqual(h.agent.model.current(), original);
});

test('close between a completed refresh and its delivery discards the queued frame', async () => {
  let close: (() => void) | undefined;
  const h = fixture({}, { agentDefaultModel: { currentSelection: () => {
    if (close) queueMicrotask(close);
    return target;
  } } });
  const { snapshotId } = await h.open();
  close = () => h.send({ type: 'model-close', snapshotId });
  h.notify('beta');
  await setImmediate();
  assert.deepEqual(h.frames(), []);
});

test('only explicit profile scope saves, with effective and on-disk evidence required including inherited values', async () => {
  for (const evidence of ['missing', 'ambiguous', 'mismatch', 'partial', 'inherited', 'override', 'stale-current']) {
    let saved: ModelSelection = original;
    const row = { entry: { options: { id: 'agent-default-model' } }, inherited: target,
      override: evidence === 'inherited' ? {} : evidence === 'partial' ? { provider: target.provider }
        : evidence === 'mismatch' ? original : target };
    const h = fixture({}, { configEditor: { configuration: () => evidence === 'missing' ? [] : evidence === 'ambiguous' ? [row, row] : [row] },
      agentDefaultModel: {
        saveSelection: async (s: ModelSelection) => { if (evidence !== 'stale-current') saved = s; },
        currentSelection: () => saved,
      },
    });
    h.apply(await h.open(), { scope: 'profile' });
    await h.state.submitLane.whenIdle();
    await setImmediate();
    assert.deepEqual(h.agent.model.current(), target);
    const confirmed = ['inherited', 'override'].includes(evidence);
    const route = target.provider + '/' + target.model;
    assert.equal(h.frames('command_result')[0]?.text, t(confirmed ? 'model.switched' : 'model.not_saved', { route }), evidence);
  }
  const h = fixture();
  const frame = await h.open();
  h.apply(frame);
  await h.state.submitLane.whenIdle();
  assert.equal(h.saves(), 0);
  assert.deepEqual(h.frames().map(f => f.stage), ['applied']);
  assert.deepEqual(h.agent.model.current(), target);
});

test('inbox, staged images and native draft labels block text-only or unknown routes without submitting or saving', async () => {
  for (const capability of ['unsupported', 'unknown']) {
    const h = fixture({ resolveModelInfo: async () => capability === 'unsupported' ? textOnly : {} });
    const view = await h.open();
    const image = { type: 'image', data: 'MUST-NOT-CROSS' };
    const text = { type: 'text', text: 'DRAFT-MUST-STAY' };
    h.inbox.nextStep.push({ id: 'steered', content: [text, image] });
    h.inbox.nextTurn.push({ id: 'first', content: [image] }, { id: 'ignored', source: { kind: 'host' }, content: [image] },
      { id: 'text', content: [text] });
    const before = structuredClone(h.inbox);
    h.apply(view, { scope: 'profile', values: { imageDrafts: ['[Image #1]', 'unsent-2 [Image #2]'] } });
    h.state.submitLane.enqueue(() => true, async () => {}, () => assert.fail(), undefined, { id: 'preparing', hasImages: true });
    await h.state.submitLane.whenIdle();
    const [warning] = h.frames();
    assert.equal(warning?.stage, 'image');
    assert.equal(warning.requestId, 'confirmed');
    assert.equal(warning.capability, capability);
    assert.deepEqual(warning.queued, ['steered', 'first', 'preparing']);
    assert.deepEqual(warning.drafts, ['[Image #1]', 'unsent-2 [Image #2]']);
    assert.deepEqual(h.inbox, before);
    assert.doesNotMatch(JSON.stringify(h.pushed), /MUST/);
    assert.deepEqual(h.agent.model.current(), original);
    assert.equal(h.saves(), 0);
  }
});

test('direct switches carry only their own live draft context, and explicit image alternatives are allowed', async () => {
  const h = fixture();
  await withCommandSubmission(h.entry.session, 'cmd', () =>
    runModelDirectSwitch(h.ctx, h.state, logger, target.model, undefined), { imageDrafts: ['[Image #3]'] });
  await h.state.submitLane.whenIdle();
  assert.equal(h.frames()[0]?.stage, 'image');
  assert.deepEqual(h.frames()[0]?.drafts, ['[Image #3]']);
  assert.deepEqual(h.agent.model.current(), original);
  const fresh = await withCommandSubmission(h.entry.session, 'another', h.open, { imageOnly: true });
  assert.equal(fresh.imageOnly, true);
  const image = fixture({ resolveModelInfo: async () => supported });
  image.apply(await image.open(), { values: { imageDrafts: ['[Image #1]'] } });
  await image.state.submitLane.whenIdle();
  assert.deepEqual(image.agent.model.current(), target);
  assert.equal(image.frames()[0]?.stage, 'applied');
});

test('a later capability probe wins even if the provider, model and effort are unchanged', async () => {
  const first = deferred<typeof supported>();
  let slow = true;
  const h = fixture({ resolveModelInfo: async () => slow ? first.promise : textOnly });
  const stale = pushModelDetail(h.ctx, h.state, original.provider, original.model);
  slow = false;
  h.notify('alpha');
  await setImmediate();
  first.resolve(supported);
  await stale;
  assert.deepEqual(h.frames('model_detail').map(f => f.capability), ['unknown', 'unsupported']);
});

test('side views are session-only and settings opens the same main model picker', async () => {
  const h = fixture();
  const settings = buildSettingsPickerControlEvent(h.state);
  const payload = settings.payload as { fields: { id: string; kind: string }[] };
  assert.equal(payload.fields.filter(f => f.id === 'model' && f.kind === 'action').length, 1);
  h.state.sideParent = fixture().state;
  const frame = await h.open();
  assert.equal(frame.sessionOnly, true);
  assert.equal(frame.saved, undefined);
  h.apply(frame, { scope: 'profile' });
  await h.state.submitLane.whenIdle();
  assert.equal(h.saves(), 0);
  assert.equal(h.frames().at(-1)?.text, t('side.main_action'));
  assert.deepEqual(h.agent.model.current(), original);
});

test('an exact resolver cannot restore image support for a delisted current model', async () => {
  for (const open of [true, false]) {
    let removed = false;
    let loads = 0;
    const h = fixture({ listModels: async (provider: string) => {
      if (provider === 'alpha') {
        ++loads;
        if (removed) return [];
      }
      return rows(provider);
    } });
    if (open) await h.open();
    removed = true;
    h.notify(original.provider);
    await setImmediate();
    assert.equal(loads, open ? 2 : 1, 'composer and open panel share the affected listing');
    assert.ok(h.frames('model_detail').every(event => event.capability === 'unknown'));
    assert.equal(h.frames('model_detail').at(-1)?.capability, 'unknown');
    if (open) assert.deepEqual(h.frames().at(-1)?.models.map(row => row.id), [target.model]);
    removed = false;
    h.notify(original.provider);
    await setImmediate();
    assert.equal(h.frames('model_detail').at(-1)?.capability, 'supported');
  }
});

test('default-only settings changes use the existing directory, update the panel and stop at disposal', async () => {
  const h = fixture();
  const first = await h.open();
  const notify = h.listeners.get('settings/document-updated')!;
  h.setSaved(original);
  notify('unrelated');
  notify('agent-default-model');
  await setImmediate();
  assert.deepEqual(h.reads, ['alpha', 'beta']);
  assert.equal(h.frames().length, 1);
  assert.deepEqual(h.frames()[0]?.saved, original);
  assert.equal(h.frames()[0]?.snapshotId, first.snapshotId);
  h.dispose();
  notify('agent-default-model');
  await setImmediate();
  assert.equal(h.frames().length, 1);
});

test('the native bridge rejects incomplete model requests and late callbacks after close', async () => {
  const h = fixture();
  const { revision, snapshotId } = await h.open();
  const origin = { ...h.state.deliveredWindow!, pane: 'main' as const };
  const apply = { type: 'model-apply' as const, requestId: 'p12', snapshotId, revision, origin, ...target };
  assert.equal(acceptsNativeAction(h.state, apply), true);
  assert.equal(acceptsNativeAction(h.state, { ...apply, requestId: '' }), false);
  assert.equal(acceptsNativeAction(h.state, { ...apply, snapshotId: 0 }), false);
  assert.equal(acceptsNativeAction(h.state, { ...apply, snapshotId: 1.5 }), false);
  h.send({ type: 'model-close', snapshotId });
  h.send(apply);
  await h.state.submitLane.whenIdle();
  assert.deepEqual(h.agent.model.current(), original);
  assert.equal(h.frames()[0]?.stage, 'failed');
});
