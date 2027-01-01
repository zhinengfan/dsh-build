import { test, type TestContext } from 'node:test';
import assert from 'node:assert/strict';
import { setImmediate } from 'node:timers/promises';
import { Context, type Logger } from '@deepseek-ai/cordis';
import z from '@deepseek-ai/schemastery';
import LlmRuntime, { LlmAdapter, ReasoningEffortId, type GenerateOptions, type StreamChunk } from '@deepseek-ai/dsh-llm';
import AuxiliaryModel, { type AuxiliarySlot } from '@deepseek-ai/dsh-auxiliary-model';
import { Config as SlotConfig } from '@deepseek-ai/dsh-auxiliary-model/slot';
import type { AuxiliaryTaskPreference } from '@deepseek-ai/dsh-auxiliary-model/types';
import { SettingsConflictError, type SettingsNamespace, type SettingsPathOp } from '@deepseek-ai/dsh-settings';
import { handleAction } from '../src/index.js';
import { buildSettingsPickerControlEvent } from '../src/pickers.js';
import { auxiliaryForm, previewAuxiliary, type AuxiliaryDraft, type AuxiliaryView } from '../src/config/auxiliary-model.js';
import { openAuxiliaryPanel, refreshAuxiliaryPanel } from '../src/runtime/auxiliary-panel.js';
import { ModelCatalog } from '../src/runtime/model-catalog.js';
import { watchModelCatalog } from '../src/runtime/model-panel.js';
import { AgentTransitionCoordinator } from '../src/runtime/agent-transition.js';
import type { RuntimeState } from '../src/runtime/state.js';
import type { PluginConfig, PresentationEvent, TuiAction } from '../src/types.js';
import { bindTestWindow, clearTestWindow } from './helpers/window.js';

const main = { provider: 'local', model: 'main' };
const remote = { provider: 'other', model: 'mini' };
const account = { provider: 'deepseek-account', model: 'deepseek-flash' };
const official = { ...account, provider: 'deepseek-official' };
const ids = ['session-title', 'translation', 'timeline-report', 'auto-review'] as const;
const reset = { model: null, reasoningEffort: null };
const pinned = { model: remote, reasoningEffort: 'high' };
type Id = typeof ids[number];
type Snapshot = AuxiliaryView & {
  snapshotId: number; revision: number; requestId?: string;
  preview?: ReturnType<typeof previewAuxiliary>;
  result?: { status: string; reason?: string; pending?: boolean; saved?: boolean; effective?: boolean };
};

class Catalog extends LlmAdapter {
  calls: GenerateOptions[] = [];
  blocked = false;
  gate?: Promise<void>;
  levels = ['off', 'medium', 'high'];
  constructor(public ids: string[]) { super(); }
  override async listModels(provider: string) {
    if (this.blocked) throw new Error('catalog down');
    const models = this.ids.map(id => ({ provider, id, name: id }));
    await this.gate;
    return models;
  }
  override async resolveModel(provider: string, model: string) {
    return { provider, id: model, name: model, reasoning: {
      efforts: this.levels.map(name => ({ name, id: ReasoningEffortId(name) })),
      defaultEffort: ReasoningEffortId('medium'),
    } };
  }
  override async *stream(options: GenerateOptions): AsyncGenerator<StreamChunk> {
    this.calls.push(options);
    yield { type: 'finish', reason: { kind: 'stop' } };
  }
}

async function fixture(test: TestContext, candidates?: typeof main[]) {
  const ctx = new Context();
  const adapters = new Map<string, Catalog>();
  test.after(async () => {
    await ctx.fiber.dispose();
    for (const adapter of adapters.values()) assert.equal(adapter.calls.length, 0, 'unexpected request during preview');
  });
  await ctx.plugin(LlmRuntime);
  const auxiliary = await ctx.plugin(AuxiliaryModel, { reasoningEffort: 'high', ...(candidates && { candidates }) });
  for (const { provider, model } of [main, remote, official, account]) {
    const adapter = new Catalog([model]);
    adapters.set(provider, adapter);
    ctx.llm.registerAdapter([provider], adapter);
  }
  const rows = new Map<string, { ns: string; revision: number; schema: unknown; value: Record<string, unknown>;
    user: Record<string, unknown>; base: Record<string, unknown> }>();
  const add = (ns: string, schema: unknown, base: Record<string, unknown>) => {
    rows.set(ns, { ns, revision: 4, schema, value: { ...base }, base, user: {} });
  };
  add('auxiliary-model', AuxiliaryModel.Config.toJSON(), { model: 'automatic', reasoningEffort: 'high' });
  add('cot-translation', z.object({ provider: z.string() }).toJSON(), { provider: 'llm' });
  add('timeline-experimental', z.object({ reportsEnabled: z.boolean() }).toJSON(), { reportsEnabled: true });
  for (const id of ids) {
    const ns = 'auxiliary-model-' + id;
    add(ns, SlotConfig.toJSON(), {});
    ctx.auxiliaryModel.registerPreference(id, () => rows.get(ns)!.value as AuxiliaryTaskPreference);
  }
  function change(ns: string, user: Record<string, unknown>) {
    const row = rows.get(ns)!;
    row.user = user;
    row.value = { ...row.base, ...user };
    ctx.emit('settings/document-updated', ns as SettingsNamespace, ++row.revision);
  }
  const calls: { ns: string; ops: readonly SettingsPathOp[]; revision: number }[] = [];
  const settings = {
    writable: true, configure: () => () => {}, fault: undefined as (() => void | Promise<void>) | undefined,
    describe(options: unknown) {
      assert.deepEqual(options, { redactSecrets: true });
      return [...rows.values()];
    },
    async mutate(ns: string, ops: readonly SettingsPathOp[], revision: number) {
      calls.push({ ns, ops, revision });
      if (settings.fault) return settings.fault();
      const row = rows.get(ns)!;
      assert.equal(row.revision, revision);
      const next = { ...row.user };
      for (const op of ops) {
        assert.equal(op.path.length, 1);
        if (op.op === 'set') next[op.path[0]!] = op.value;
        else delete next[op.path[0]!];
      }
      change(ns, next);
    },
  };
  const permission = { preset: 'auto', current: () => permission.preset };
  ctx.provide('settings', settings as never);
  ctx.provide('profileContext', { name: 'isolated' } as never);
  ctx.provide('permissionPresets', permission as never);
  const frames: Snapshot[] = [];
  const state = {
    transitionCoordinator: new AgentTransitionCoordinator(), modelCatalogRevision: 0,
    settingsScope: 'user', settingsRevision: 1, tuiReady: true, disposed: false, inputStopped: false,
    native: { pushEvents(events: PresentationEvent[]) {
      for (const event of events) if (event.kind === 'auxiliary_picker') frames.push(event.payload as unknown as Snapshot);
    } },
  } as unknown as RuntimeState;
  const entry = bindTestWindow(state, { sessionId: 'root', modelSelection: { current: main } })!;
  state.deliveredWindow = { sessionId: entry.sessionId, instance: entry.instance, generation: 1 };
  const dispose = watchModelCatalog(ctx, state);
  test.after(() => { dispose(); });
  const frame = () => frames.at(-1)!;
  const row = (id: string) => frame().rows.find(item => item.id === id)!;
  const send = (action: TuiAction) => handleAction(ctx, {} as PluginConfig, state, {} as Logger, action);
  const open = async () => { openAuxiliaryPanel(ctx, state); await setImmediate(); };
  const preview = (rowId: string, values: AuxiliaryDraft) => {
    const { snapshotId, revision } = frame();
    send({ type: 'auxiliary-preview', snapshotId, revision, rowId, requestId: String(revision), values });
    return frame();
  };
  const confirm = (review: Snapshot = frame()) => send({
    type: 'auxiliary-apply', snapshotId: review.snapshotId, revision: review.revision, requestId: review.requestId!,
  });
  const declare = async (id: Id) => {
    let slot!: AuxiliarySlot;
    const fiber = await ctx.plugin((owner: Context) => {
      slot = AuxiliaryModel.bindSlot(owner, {
        id, label: id, defaultModel: id === 'auto-review' ? 'primary' : 'auxiliary',
        defaultEffort: id === 'session-title' || id === 'translation' ? 'lowest' : 'inherit',
      });
    });
    await ctx.fiber.await();
    await setImmediate();
    return { slot, close: async () => { await fiber.dispose(); await setImmediate(); } };
  };
  return { ctx, settings, auxiliary, state, entry, frames, frame, row, rows, calls, change, adapters, permission,
    open, send, preview, confirm, declare, dispose };
}

for (const id of ids) test(id + ' follows real RC.2 registration, policy, disabled pre-save and unset', async test => {
  const h = await fixture(test);
  await h.open();
  assert.equal(h.row(id).registered, false);
  const { slot, close } = await h.declare(id);
  const task = h.row(id);
  assert.equal(task.registered, true);
  assert.equal(task.enabled, true);
  const selected = await slot.resolve(main);
  assert.deepEqual(task.actual.route, selected.route);
  const metadata = await h.ctx.llm.resolveModelInfo(selected.route.provider, selected.route.model);
  assert.equal(task.actual.effort, selected.configure({}, metadata).reasoningEffort ?? 'medium');
  await close();
  assert.equal(h.row(id).registered, false);
  const review = h.preview(id, pinned);
  assert.ok(review.preview?.crossProvider);
  assert.deepEqual(review.preview.affected.map(item => item.id), [id]);
  assert.equal(h.calls.length, 0);
  h.confirm();
  h.confirm(review);
  await setImmediate();
  assert.equal(h.frame().result?.status, 'saved');
  assert.equal(h.row(id).registered, false);
  assert.deepEqual(h.row(id).entry.user, pinned);
  assert.deepEqual(h.calls, [{ ns: 'auxiliary-model-' + id, revision: 4, ops: [
    { op: 'set', path: ['model'], value: remote }, { op: 'set', path: ['reasoningEffort'], value: 'high' },
  ] }]);
  const again = await h.declare(id);
  const reactivated = await again.slot.resolve(main);
  assert.deepEqual(reactivated.route, remote);
  assert.equal(h.row(id).enabled, true);
  for (const adapter of h.adapters.values()) assert.equal(adapter.calls.length, 0, 'saving never dispatches');
  const call = await h.ctx.llm.prepareCall(reactivated.route, undefined, reactivated.configure);
  const events = [];
  for await (const chunk of call.stream({
    ...call.config, messages: [{ role: 'user', content: [{ type: 'text', text: id }] }],
  })) events.push(chunk);
  assert.deepEqual(events.at(-1), { type: 'finish', reason: { kind: 'stop' } });
  const actual = h.adapters.get(remote.provider)!.calls.shift()!;
  assert.equal(actual.provider, remote.provider);
  assert.equal(actual.model, remote.model);
  assert.equal(actual.reasoningEffort, 'high');
  assert.ok(h.preview(id, reset).preview);
  h.confirm();
  await setImmediate();
  assert.deepEqual(h.calls[1]?.ops, [{ op: 'unset', path: ['model'] }, { op: 'unset', path: ['reasoningEffort'] }]);
  assert.equal(h.calls[1]?.revision, 5);
  assert.deepEqual(h.row(id).entry.user, {});
  assert.deepEqual(h.row(id).actual, task.actual);
});

test('automatic follows the effective RC.2 candidate order and never falls through a blocked listing', async test => {
  const h = await fixture(test);
  await h.open();
  assert.deepEqual(h.frame().automatic, account);
  const first = h.adapters.get(account.provider)!;
  first.ids = [];
  h.ctx.emit('llm/models-updated', account.provider);
  await setImmediate();
  assert.deepEqual(h.frame().automatic, official);
  h.adapters.get(official.provider)!.ids = [];
  h.ctx.emit('llm/adapters-updated');
  await setImmediate();
  assert.equal(h.frame().automatic, 'primary');
  assert.deepEqual(h.row('shared').actual.route, main);
  first.blocked = true;
  h.ctx.emit('llm/models-updated', account.provider);
  await setImmediate();
  assert.equal(h.frame().automatic, null);
  assert.equal(h.row('shared').actual.route, undefined);
  assert.equal(h.row('shared').actual.issue, 'unavailable');
  assert.equal(h.preview('translation', { ...reset, model: 'auxiliary' }).preview, undefined);
  assert.equal(h.calls.length, 0);
  const custom = await fixture(test, [remote, account]);
  await custom.open();
  assert.deepEqual(custom.frame().automatic, remote);
});

test('registered tasks reflect translation mode, reportsEnabled and the Auto preset independently', async test => {
  const h = await fixture(test);
  for (const id of ids) await h.declare(id);
  h.permission.preset = 'ask';
  await h.open();
  h.change('cot-translation', { provider: 'bing' });
  h.change('timeline-experimental', { reportsEnabled: false });
  await setImmediate();
  for (const id of ['translation', 'timeline-report', 'auto-review']) {
    assert.equal(h.row(id).registered, true);
    assert.equal(h.row(id).enabled, false);
  }
  assert.equal(h.row('translation').mode, 'bing');
  h.change('cot-translation', { provider: 'llm' });
  h.change('timeline-experimental', { reportsEnabled: true });
  h.permission.preset = 'auto';
  await setImmediate();
  assert.ok(ids.every(id => h.row(id).enabled));
  h.change('auxiliary-model-auto-review', { model: 'auxiliary' });
  h.change('auxiliary-model-translation', { model: 'primary' });
  await setImmediate();
  const preview = h.preview('shared', pinned).preview!;
  assert.deepEqual(preview.affected.map(task => task.id), ['session-title', 'timeline-report', 'auto-review']);
  assert.deepEqual(preview.affected.map(task => task.after.effort), ['off', 'high', 'high']);
  assert.ok(preview.affected.every(task => task.after.route?.provider === remote.provider));
  assert.equal(h.calls.length, 0);
});

test('unsupported explicit effort fails, inherited effort warns with the adapter default', async test => {
  const h = await fixture(test);
  const { slot } = await h.declare('timeline-report');
  h.adapters.get(account.provider)!.levels = ['off', 'medium'];
  await h.open();
  const actual = h.row('timeline-report').actual;
  assert.equal(actual.ignoredEffort, 'high');
  assert.equal(actual.effort, 'medium');
  assert.equal(h.row('session-title').actual.effort, 'off');
  const selected = await slot.resolve(main);
  const info = await h.ctx.llm.resolveModelInfo(account.provider, account.model);
  assert.equal(selected.configure({}, info).reasoningEffort, undefined);
  assert.equal((await h.ctx.llm.resolveCallConfig(selected.route)).reasoningEffort, actual.effort);
  h.change('auxiliary-model-timeline-report', { reasoningEffort: 'high' });
  await setImmediate();
  assert.equal(h.row('timeline-report').actual.issue, 'effort');
  const explicit = await slot.resolve(main);
  assert.throws(() => explicit.configure({}, info), /does not support/);
  assert.equal(h.preview('session-title', { model: null, reasoningEffort: 'high' }).preview, undefined);
  assert.equal(h.preview('translation', { model: 'automatic', reasoningEffort: null }).preview, undefined);
  assert.equal(h.preview('shared', { model: 'primary', reasoningEffort: null }).preview, undefined);
  assert.equal(h.preview('translation', { model: { ...remote, extra: true }, reasoningEffort: null } as AuxiliaryDraft).preview, undefined);
  assert.equal(h.calls.length, 0);
});

test('a shared change cannot break a dependent explicit effort, and no automatic fallback masks a missing form', async test => {
  const h = await fixture(test);
  await h.declare('timeline-report');
  h.change('auxiliary-model-timeline-report', { reasoningEffort: 'high' });
  h.adapters.get(remote.provider)!.levels = ['off', 'medium'];
  await h.open();
  const refused = h.preview('shared', { model: remote, reasoningEffort: null });
  assert.equal(refused.preview, undefined);
  assert.match(refused.result!.reason!, /timeline-report.*high/);
  h.rows.delete('auxiliary-model');
  h.ctx.emit('settings/document-updated', 'auxiliary-model' as SettingsNamespace, 6);
  await setImmediate();
  assert.equal(h.row('shared').entry.access, 'missing');
  assert.equal(h.row('translation').actual.route, undefined);
  assert.equal(h.preview('translation', { model: 'auxiliary', reasoningEffort: null }).preview, undefined);
  assert.equal(h.preview('shared', reset).preview, undefined);
  assert.deepEqual(h.calls, []);
});

test('declaration changes recheck the provider catalog, even without a model notification', async test => {
  const h = await fixture(test);
  await h.open();
  h.adapters.get(account.provider)!.ids = [];
  const declaration = await h.declare('session-title');
  assert.deepEqual(h.row('session-title').actual.route, official);
  assert.equal(h.row('session-title').registered, true);
  h.adapters.get(official.provider)!.ids = [];
  await declaration.close();
  assert.deepEqual(h.row('session-title').actual.route, main);
  assert.equal(h.row('session-title').registered, false);
});

test('without the auxiliary service even mounted setting rows cannot accept a save or reset', async test => {
  const h = await fixture(test);
  h.change('auxiliary-model-auto-review', { model: 'primary' });
  await h.auxiliary.dispose();
  await h.open();
  assert.equal(h.row('auto-review').registered, undefined);
  assert.equal(h.row('auto-review').entry.access, 'missing');
  assert.equal(h.row('auto-review').entry.user.model, 'primary');
  assert.equal(h.preview('auto-review', reset).preview, undefined);
  assert.equal(h.preview('translation', pinned).preview, undefined);
  assert.deepEqual(h.calls, []);
});

test('task registration lookup failure differs from an unregistered plugin and disables writes', async test => {
  const h = await fixture(test);
  test.mock.method(h.ctx.auxiliaryModel, 'list', () => { throw new Error('could not read slots'); });
  await h.open();
  assert.equal(h.row('translation').registered, undefined);
  assert.equal(h.row('translation').entry.access, 'unknown');
  assert.equal(h.preview('translation', pinned).preview, undefined);
  assert.deepEqual(h.calls, []);
});

test('an out-of-date preview request can resync the reader without advancing or consuming the current confirmation', async test => {
  const h = await fixture(test);
  await h.open();
  const first = h.frame();
  const ready = h.preview('session-title', pinned);
  h.send({ type: 'auxiliary-preview', snapshotId: first.snapshotId, revision: first.revision, requestId: 'old',
    rowId: 'translation', values: { model: 'primary', reasoningEffort: null } });
  assert.equal(h.frame().revision, ready.revision);
  assert.equal(h.frame().preview, undefined);
  h.confirm(ready);
  await setImmediate();
  assert.deepEqual(h.calls.map(call => call.ns), ['auxiliary-model-session-title']);
});

test('the panel rejects superseded previews, removed models, stale reads, foreign windows and late responses', async test => {
  const h = await fixture(test);
  const settings = buildSettingsPickerControlEvent(h.state).payload as { fields: { id: string; kind: string }[] };
  assert.ok(settings.fields.some(field => field.id === 'aux-model' && field.kind === 'action'));
  await h.open();
  const old = h.preview('translation', pinned);
  h.change('auxiliary-model-translation', { model: 'primary' });
  h.confirm(old);
  await setImmediate();
  assert.equal(h.calls.length, 0);
  assert.deepEqual(h.row('translation').entry.user, { model: 'primary' });
  h.entry.handle.agent.model.select(remote);
  refreshAuxiliaryPanel(h.state, null);
  await setImmediate();
  assert.deepEqual(h.row('translation').actual.route, remote);
  const adapter = h.adapters.get(remote.provider)!;
  let release!: () => void;
  adapter.gate = new Promise(resolve => { release = resolve; });
  h.ctx.emit('llm/models-updated', remote.provider);
  await setImmediate();
  adapter.gate = undefined;
  adapter.ids = ['new-mini'];
  h.ctx.emit('llm/models-updated', remote.provider);
  await setImmediate();
  const fresh = h.frame();
  assert.equal(h.row('translation').actual.issue, 'removed');
  release();
  await setImmediate();
  assert.equal(h.frame(), fresh);
  assert.equal(h.preview('translation', pinned).preview, undefined);
  const next = h.preview('translation', { ...reset, model: 'auxiliary' });
  assert.ok(next.preview);
  h.confirm({ ...next, snapshotId: next.snapshotId + 1 });
  h.confirm({ ...next, requestId: 'unrelated' });
  await setImmediate();
  assert.equal(h.calls.length, 0);
  h.send({ type: 'auxiliary-close', snapshotId: h.frame().snapshotId });
  h.ctx.emit('llm/adapters-updated');
  h.confirm(next);
  await setImmediate();
  assert.equal(h.frame(), next);
  await h.open();
  const reopened = h.frame();
  h.confirm(next);
  clearTestWindow(h.state);
  h.ctx.emit('auxiliary-model/changed');
  await setImmediate();
  assert.equal(h.frame(), reopened);
  assert.equal(h.calls.length, 0);
  assert.equal(h.dispose(), true);
  assert.equal(h.dispose(), false);
});

test('catalog failure at confirmation is unknown and does not write', async test => {
  const h = await fixture(test);
  await h.open();
  const preview = h.preview('auto-review', pinned);
  test.mock.method(ModelCatalog.prototype, 'read', async () => { throw new Error('catalog down'); });
  h.confirm(preview);
  await setImmediate();
  assert.equal(h.frame().unavailable, true);
  assert.equal(h.frame().result?.status, 'unknown');
  assert.match(h.frame().result!.reason!, /目录|catalog/);
  assert.deepEqual(h.calls, []);
});

test('a concurrent change after a confirmed save retains the receipt but shows the latest value', async test => {
  const h = await fixture(test);
  await h.open();
  const preview = h.preview('auto-review', pinned);
  const describe = h.settings.describe;
  let reads = 0;
  test.mock.method(h.settings, 'describe', (options: unknown) => {
    if (h.calls.length && ++reads === 2) h.change('auxiliary-model-auto-review', { model: 'primary' });
    return describe(options);
  });
  h.confirm(preview);
  await setImmediate();
  assert.equal(h.calls.length, 1);
  assert.partialDeepStrictEqual(h.frame().result, { status: 'conflict', saved: true, effective: false });
  assert.equal(h.row('auto-review').entry.user.model, 'primary');
});

test('confirmation rereads a silent routing change before writing', async test => {
  const h = await fixture(test);
  await h.open();
  const preview = h.preview('auto-review', pinned);
  h.adapters.get(remote.provider)!.levels = ['medium'];
  h.confirm(preview);
  await setImmediate();
  assert.equal(h.frame().result?.status, 'conflict');
  assert.equal(h.calls.length, 0);
  assert.equal(h.preview('auto-review', pinned).preview, undefined);
  assert.equal(h.preview('auto-review', { ...pinned, reasoningEffort: 'medium' }).preview?.next.effort, 'medium');
});

test('refusal blocks save and unset until a manual reread. Missing rows stay unavailable', async test => {
  const h = await fixture(test);
  const ns = 'auxiliary-model-auto-review';
  h.change(ns, { model: 'primary' });
  await h.open();
  h.settings.fault = () => { throw Object.assign(new Error('profile policy refused'), { code: 'EPERM' }); };
  h.confirm(h.preview('auto-review', pinned));
  await setImmediate();
  assert.equal(h.frame().result?.status, 'denied');
  assert.match(h.row('auto-review').entry.reason!, /model.*EPERM.*profile policy refused/);
  assert.equal(h.preview('auto-review', reset).preview, undefined);
  h.ctx.emit('llm/adapters-updated');
  await setImmediate();
  assert.equal(h.row('auto-review').entry.access, 'denied');
  h.send({ type: 'auxiliary-refresh', snapshotId: h.frame().snapshotId });
  await setImmediate();
  assert.ok(h.preview('auto-review', reset).preview);
  h.rows.delete(ns);
  h.ctx.emit('settings/document-updated', ns as SettingsNamespace, 6);
  await setImmediate();
  assert.equal(h.row('auto-review').entry.access, 'missing');
  assert.equal(h.preview('auto-review', reset).preview, undefined);
  assert.equal(h.preview('auto-review', pinned).preview, undefined);
  assert.equal(h.calls.length, 1);
});

test('a missing entry at write time disables the cached descriptor until a fresh manual reading', async test => {
  const h = await fixture(test);
  await h.open();
  h.settings.fault = () => { throw new Error('No configurable plugin entry "auxiliary-model"'); };
  h.confirm(h.preview('shared', { reasoningEffort: 'high', model: remote }));
  await setImmediate();
  assert.equal(h.frame().result?.status, 'missing');
  assert.equal(h.row('shared').entry.access, 'missing');
  assert.equal(h.preview('shared', pinned).preview, undefined);
  assert.equal(h.calls.length, 1);
  assert.deepEqual(h.calls[0]!.ops.map(op => op.path), [['model'], ['reasoningEffort']]);
  h.send({ type: 'auxiliary-refresh', snapshotId: h.frame().snapshotId });
  await setImmediate();
  assert.ok(h.preview('shared', pinned).preview);
});

test('host conflict needs a new preview. Ambiguous errors read back but do not retry', async test => {
  const h = await fixture(test);
  const ns = 'auxiliary-model-translation';
  await h.open();
  const preview = h.preview('translation', pinned);
  h.settings.fault = () => {
    h.change(ns, { model: 'primary' });
    throw new SettingsConflictError(ns as SettingsNamespace, 4, 5);
  };
  h.confirm(preview);
  await setImmediate();
  assert.equal(h.frame().result?.status, 'conflict');
  assert.equal(h.frame().result?.reason, 'SettingsConflictError');
  assert.equal(h.row('translation').entry.user.model, 'primary');
  h.confirm(preview);
  await setImmediate();
  assert.equal(h.calls.length, 1);
  h.settings.fault = () => {
    h.change(ns, pinned);
    throw new Error('lost reply');
  };
  h.confirm(h.preview('translation', pinned));
  await setImmediate();
  assert.deepEqual(h.calls.map(item => item.revision), [4, 5]);
  assert.equal(h.frame().result?.status, 'unknown');
  assert.equal(h.frame().result?.saved, true);
  assert.equal(h.frame().result?.effective, true);
  assert.deepEqual(h.row('translation').entry.user, pinned);
});

test('route and effort identifiers reject controls and invisible formatting', () => {
  const { fields } = auxiliaryForm('session-title');
  assert.equal(fields.model(main), true);
  for (const c of ['\x1b', '\x9b', '\x9d', '\u202e', '\u200b', '\u2028', '\u2029']) {
    const id = 'x' + c + 'name';
    assert.equal(fields.model({ ...main, provider: id }), false);
    assert.equal(fields.model({ ...main, model: id }), false);
    assert.equal(fields.reasoningEffort(id), false);
  }
});
