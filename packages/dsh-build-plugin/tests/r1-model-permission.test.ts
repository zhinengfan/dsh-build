import { CommandDefinitionId } from '@deepseek-ai/dsh-commands';
/**
 * acceptance fixtures (Model、Permission 与能力诚实性) — `handleAction` +
 * `CommandBridge` wiring, not the picker UI.
 *
 * - model-apply: same persistent ModelSelectionRef updated; saveSelection
 *   only for explicit profile scope. A stale revision cannot change either selection.
 * model picker chain (flat list): model-pick-model chains the reasoning
 *   stage for reasoning routes, applies directly otherwise.
 * - /permission decoration: bare `/permission` pushes permission_picker; a
 *   param'd `/permission <preset>` falls through to the official handler.
 * - image handshake: a text-only route rejects the image submit BEFORE
 *   admission (draft preserved, image-submit-rejected pushed, no followup).
 * same-lane ordering (Note 同一 FIFO): model-apply and image submit
 *   share the session's submit lane, so the two directions cannot cross — a slow
 *   apply lets the later image submit read the NEW route; a slow admission
 *   lets the later apply switch route only AFTER the image completed.
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { Context, Logger } from '@deepseek-ai/cordis';
import type { AgentHandle } from '@deepseek-ai/dsh-agent';

import { CommandBridge } from '../src/commands.js';
import { AgentTransitionCoordinator } from '../src/runtime/agent-transition.js';
import {
  bootstrapSeedSelection,
  buildPermissionPickerEvent,
  buildPermissionPresetsEvent,
  computeCurrentPermission,
  handleAction,
} from '../src/index.js';
import type { RuntimeState } from '../src/index.js';
import { setUiLocale, t } from '../src/i18n.js';

// This suite asserts Chinese UI text independently of the process locale.
setUiLocale('zh');
import type { PresentationEvent, TuiAction } from '../src/types.js';
import type { AdmittedImageRefLike, AttachmentStoreLike } from '../src/attachments.js';
import { adoptLegacyWindow, bindTestWindow, windowOf, activeModelSelectionOf, ModelFixture } from './helpers/window.js';
import { modelRequest } from './helpers/model-picker.js';

function loggerStub(): Logger {
  return { info: () => {}, warn: () => {}, error: () => {}, debug: () => {} } as unknown as Logger;
}

/** Capture control events pushed to native. */
function makeNative(): { pushed: PresentationEvent[]; native: { pushEvents(e: PresentationEvent[]): void } } {
  const pushed: PresentationEvent[] = [];
  const native = {
    pushEvents: (events: PresentationEvent[]) => {
      for (const e of events) pushed.push(e);
    },
  };
  return { pushed, native };
}

/** Minimal RuntimeState with a persistent ref + native mock + submit lane. */
function makeState(opts: { ref: ModelFixture; revision?: number }): {
  state: RuntimeState;
  pushed: PresentationEvent[];
  native: ReturnType<typeof makeNative>['native'];
} {
  const { pushed, native } = makeNative();
  const state: RuntimeState = {
    disposed: false,
    activeSessionId: null,
    inputStopped: false,
    resyncRequested: false,
    sessions: null,
    session: null,
    handle: { agent: { followup: () => {}, id: 'agent-1' } } as unknown as AgentHandle,
    native: native as unknown as RuntimeState['native'],
    batcher: null,
    disposeListener: null,
    disposeVisibilityWatch: null,
    approvalAnswerer: null,
    questionBridge: null,
    commandBridge: null,
    disposeCommands: null,
    configStore: null,
    displayEffective: null,
    statusEffective: null,
      languageEffective: null,
      startupModeEffective: null,
      sessionStartupEffective: null,
      jobOutputThrottleEffective: null,
      settingsScope: 'user',
      settingsRevision: 0,
      resumePickerRevision: 0,
      resumePickerFrameRevision: 0,
      resumePickerWatch: null,
      resumeSearch: null,
      lastScreenMode: null,
    thinkingDefault: 'auto',
    thinkingRevision: 0,
    thinkingSetting: null,
    recomputeConfigs: null,
    restartBusy: false,
    inputLockRequestId: null,
    tuiReady: true,
    modelCatalogRevision: opts.revision ?? 0,
    permissionCatalogRevision: 0,
    lastSeq: -1,
    snapshotBuilder: null,
    disposeSnapshotTimer: null,
    transitionCoordinator: new AgentTransitionCoordinator(),
    deliveredWindow: null,
    workSurfaces: null,
  };
  adoptLegacyWindow(state);
  bindTestWindow(state, { modelSelection: opts.ref });
  return { state, pushed, native };
}

const REV = 5;
const IMAGE_MODEL = { provider: 'r0-controlled', model: 'r0-model-a' };
const TEXT_MODEL = { provider: 'r0-controlled', model: 'r0-model-b' };
const IMAGE_REF = {
  attachmentId: 'sha256:r1lane',
  mediaType: 'image/png',
  bytes: 1,
  width: 1,
  height: 1,
} as AdmittedImageRefLike;

/**
 * A promise the test releases by calling `resolve(value)`; the `settled`
 * flag is observable synchronously for assertions about in-flight state.
 * Failures are not exercised (the apply path only handles success —
 * failures are surfaced via `command_result` and the lane keeps moving on).
 */
function deferred<T>(): Promise<T> & { settled: boolean; resolve: (value: T) => void } {
  let resolver!: (value: T) => void;
  const p = new Promise<T>((resolve) => {
    resolver = resolve;
  });
  const ret = p as Promise<T> & { settled: boolean; resolve: (value: T) => void };
  ret.settled = false;
  ret.resolve = (value: T) => {
    ret.settled = true;
    resolver(value);
  };
  return ret;
}

function llmCtx(overrides: Record<string, unknown>): Context {
  if (overrides.llm) overrides = { ...overrides, llm: {
    listProviders: () => [{ id: 'r0-controlled' }],
    listModels: async () => [{ id: 'r0-model-a' }, { id: 'r0-model-b' }],
    resolveModelInfo: async () => ({ reasoning: { efforts: [{ id: 'high', name: 'High' }] } }),
    ...overrides.llm,
  } };
  return { get: (key: string): unknown => overrides[key] } as unknown as Context;
}

test('model-apply：成功切换写同一 ref + 推 model_detail/command_result', async () => {
  const saved: unknown[] = [];
  const { state, pushed } = makeState({
    ref: { current: { provider: 'deepseek-official', model: 'deepseek-v4-flash' }, assembled: undefined },
    revision: REV,
  });
  const ctx = llmCtx({
    llm: {
      resolveCallConfig: async (c: { provider: string; model: string }) => ({
        provider: c.provider,
        model: c.model,
        reasoningEffort: 'high',
      }),
    },
    agentDefaultModel: { saveSelection: (s: unknown) => saved.push(s) },
  });

  handleAction(ctx, {} as never, state, loggerStub(), {
    type: 'model-apply',
    provider: 'r0-controlled',
    model: 'r0-model-a',
    reasoningEffort: 'high',
    ...await modelRequest(ctx, state),
  });
  await new Promise((r) => setTimeout(r, 10));

  assert.equal(activeModelSelectionOf(state)?.provider, 'r0-controlled');
  assert.equal(activeModelSelectionOf(state)?.model, 'r0-model-a');
  assert.equal(activeModelSelectionOf(state)?.reasoningEffort, 'high');
  assert.equal(saved.length, 0, 'session scope does not write the profile');
  assert.ok(pushed.some((e) => e.kind === 'model_detail'), 'model_detail pushed');
  assert.ok(pushed.some((e) => e.kind === 'command_result' && (e.payload as { text: string }).text.includes('已切换')), 'confirmation pushed');
});

test('model-apply：旧 revision 拒绝，ref 与 Agent 不变', async () => {
  const { state, pushed } = makeState({
    ref: { current: { provider: 'deepseek-official', model: 'deepseek-v4-flash' }, assembled: undefined },
    revision: REV,
  });
  const ctx = llmCtx({
    llm: { resolveCallConfig: async () => { throw new Error('should not run'); } },
  });

  handleAction(ctx, {} as never, state, loggerStub(), {
    type: 'model-apply',
    provider: 'r0-controlled',
    model: 'r0-model-a',
    ...await modelRequest(ctx, state),
    revision: state.modelCatalogRevision - 1,
  });
  await new Promise((r) => setTimeout(r, 10));

  assert.equal(activeModelSelectionOf(state)?.model, 'deepseek-v4-flash', 'stale apply does not change the ref');
  assert.ok(pushed.some((e) => e.kind === 'model_picker' && (e.payload as { text: string }).text.includes('已过期')), 'stale revision rejected');
});

test('model-apply：同一 AgentHandle 跨切换持久（不替换 Agent，后续 submit 仍走原 agent）', async () => {
  const followups: unknown[] = [];
  const agentStub = { followup: (m: unknown) => followups.push(m), id: 'agent-1' };
  const { state } = makeState({
    ref: { current: { provider: 'deepseek-official', model: 'deepseek-v4-flash' }, assembled: undefined },
    revision: REV,
  });
  bindTestWindow(state, { handle: { agent: agentStub } as unknown as AgentHandle });
  const handleBefore = state.handle;
  const ctx = llmCtx({
    llm: {
      resolveCallConfig: async (c: { provider: string; model: string }) => ({
        provider: c.provider,
        model: c.model,
        reasoningEffort: 'high',
      }),
    },
  });

  handleAction(ctx, {} as never, state, loggerStub(), {
    type: 'model-apply',
    provider: 'r0-controlled',
    model: 'r0-model-a',
    reasoningEffort: 'high',
    ...await modelRequest(ctx, state),
  });
  await new Promise((r) => setTimeout(r, 10));

  assert.equal(state.handle!, handleBefore, 'model-apply 不得替换现有 handle');
  assert.equal(state.handle!.agent, agentStub, 'model-apply 不得替换现有 agent');

  // 切换后的文本提交仍经原 agent 的 followup（lane 的 live() 按 agent 身份校验）。
  handleAction(ctx, {} as never, state, loggerStub(), { type: 'submit', text: '切换后第一条' });
  await new Promise((r) => setTimeout(r, 10));
  assert.equal(followups.length, 1, '后续 submit 仍路由到原 agent');
});

test('model-pick-model：reasoning 模型链入 effort 阶段（C3 扁平列表链入）', async () => {
  const { state, pushed } = makeState({
    ref: { current: IMAGE_MODEL, assembled: undefined },
    revision: 2,
  });
  const ctx = llmCtx({
    llm: {
      resolveModelInfo: async () => ({
        reasoning: { efforts: [{ id: 'low', name: 'Low' }], defaultEffort: 'low' },
      }),
    },
  });

  handleAction(ctx, {} as never, state, loggerStub(), { type: 'model-pick-model', provider: 'r0-controlled', model: 'r0-model-a', ...await modelRequest(ctx, state) });
  await new Promise((r) => setTimeout(r, 10));
  const reasoningEv = pushed.filter((e) => e.kind === 'model_picker').pop();
  assert.equal((reasoningEv?.payload as { stage: string }).stage, 'reasoning', 'flat Enter（reasoning 模型）→ effort 子阶段载荷');
  assert.equal(((reasoningEv?.payload as { efforts: { id: string }[] }).efforts)[0]?.id, 'low');
  assert.equal((reasoningEv?.payload as { provider: string }).provider, 'r0-controlled');
  assert.equal((reasoningEv?.payload as { model: string }).model, 'r0-model-a');
});

test('model-pick-model：非 reasoning 模型直接应用（不推 effort 阶段）', async () => {
  const { state, pushed } = makeState({
    ref: { current: IMAGE_MODEL, assembled: undefined },
    revision: 3,
  });
  const ctx = llmCtx({
    llm: {
      resolveModelInfo: async () => ({ reasoning: { efforts: [] } }),
      resolveCallConfig: async (c: { provider: string; model: string }) => ({
        provider: c.provider,
        model: c.model,
      }),
    },
  });

  const request = await modelRequest(ctx, state);
  handleAction(ctx, {} as never, state, loggerStub(), { type: 'model-pick-model', provider: 'r0-controlled', model: 'r0-model-b', ...request });
  await new Promise((r) => setTimeout(r, 10));
  assert.ok(pushed.some((e) => e.kind === 'model_picker' && (e.payload as { stage: string }).stage === 'resolved'));
  assert.equal(activeModelSelectionOf(state)?.model, IMAGE_MODEL.model, 'waits for the picker to accept the result');
  handleAction(ctx, {} as never, state, loggerStub(), { type: 'model-apply', provider: 'r0-controlled', model: 'r0-model-b', ...request });
  await new Promise((r) => setTimeout(r, 10));
  assert.equal(activeModelSelectionOf(state)?.model, 'r0-model-b');
});

test('image handshake：text-only route 在 admission 前拒绝，保留草稿且无 followup', async () => {
  const followups: unknown[] = [];
  const { state, pushed } = makeState({
    ref: { current: { provider: 'deepseek-official', model: 'deepseek-v4-flash' }, assembled: undefined },
    revision: 0,
  });
  bindTestWindow(state, { handle: { agent: { followup: (m: unknown) => followups.push(m), id: 'agent-1' } } as unknown as AgentHandle });
  const ctx = llmCtx({
    llm: {
      resolveModelInfo: async () => ({ inputModalities: ['text'] }), // text-only → unsupported
    },
    attachments: {
      saveImages: async () => [{ attachmentId: 'x', mediaType: 'image/png', bytes: 1, width: 1, height: 1 }],
    } as unknown as AttachmentStoreLike,
  });

  handleAction(ctx, {} as never, state, loggerStub(), {
    type: 'submit',
    text: '[Image #1] 看图',
    images: [{ mediaType: 'image/png', data: 'aGk=' }],
    attempt: 1, submissionId: 'sub-1',
  });
  await new Promise((r) => setTimeout(r, 15));

  assert.deepEqual(followups, [], 'no followup for a rejected image submit');
  assert.ok(
    pushed.some((e) => e.kind === 'image-submit-rejected' && (e.payload as { submissionId: string }).submissionId === 'sub-1'),
    'image-submit-rejected with the same submissionId',
  );
});

test('missing storage retains the draft until explicit text-only delivery on a new attempt', async () => {
  const followups: unknown[] = [];
  const { state, pushed } = makeState({ ref: { current: IMAGE_MODEL, assembled: undefined }, revision: 0 });
  bindTestWindow(state, { handle: { agent: { followup: (m: unknown) => followups.push(m), id: 'agent-1' } } as unknown as AgentHandle });
  const ctx = llmCtx({});
  const action = {
    type: 'submit' as const, text: '带图文字[Image #1]',
    images: [{ mediaType: 'image/png', data: 'aGk=', displayNumber: 1, tokenOrdinal: 0 }],
    attempt: 1, submissionId: 'img-with-text',
  };
  handleAction(ctx, {} as never, state, loggerStub(), action);
  await windowOf(state)!.submitLane.whenIdle();
  assert.equal(followups.length, 0);
  const rejected = pushed.filter(e => e.kind === 'image-submit-rejected');
  assert.equal(rejected.length, 1);
  assert.deepEqual(rejected[0]!.payload, {
    instance: windowOf(state)!.instance, attempt: 1, submissionId: action.submissionId,
    recipient: windowOf(state)!.sessionId, reason: t('image.no_store'), notice: false, canSendText: true,
  });
  assert.equal(pushed.some(e => e.kind === 'image-submit-accepted'), false);
  assert.ok(pushed.some(e => e.kind === 'command_result' && /整份草稿已保留/.test((e.payload as { text: string }).text)));
  for (let i = 0; i < 2; i++) {
    handleAction(ctx, {} as never, state, loggerStub(), { ...action, attempt: 2, scope: 'text-only' });
  }
  await windowOf(state)!.submitLane.whenIdle();
  assert.equal(followups.length, 1);
  const message = followups[0] as { id: string; content: unknown[] };
  assert.deepEqual(message.content, [{ type: 'text', text: '带图文字' }]);
  const accepted = pushed.filter(e => e.kind === 'image-submit-accepted');
  assert.equal(accepted.length, 1);
  assert.deepEqual(accepted[0]!.payload, {
    instance: windowOf(state)!.instance, attempt: 2, submissionId: action.submissionId,
    recipient: windowOf(state)!.sessionId, submitted: true, retainedImages: true, messageId: message.id,
  });
  assert.ok(pushed.some(e => e.kind === 'command_result' && /图片仍在原记录/.test((e.payload as { text: string }).text)));
});

for (const kind of ['skill', 'not-a-command']) {
  test(`Only text preserves ordinary ${kind} input without a second command lookup`, async () => {
    const followups: unknown[] = [];
    const { state, pushed } = makeState({ ref: { current: IMAGE_MODEL, assembled: undefined } });
    const entry = bindTestWindow(state, {
      handle: { agent: { followup: (m: unknown) => followups.push(m), id: 'agent-1' } },
      commandBridge: { execute: async () => ({ kind }) },
    })!;
    Object.assign(entry.handle.agent, { session: entry.session });
    const ctx = llmCtx({ commands: {} });
    const action = {
      type: 'command-submit' as const, line: '/task text[Image #1]',
      images: [{ mediaType: 'image/png', data: 'aGk=', displayNumber: 1, tokenOrdinal: 0 }],
      attempt: 1, submissionId: 'cmd-' + kind, sessionId: entry.sessionId,
    };
    handleAction(ctx, {} as never, state, loggerStub(), action);
    await new Promise(resolve => setImmediate(resolve));
    await entry.submitLane.whenIdle();
    assert.equal(entry.submissions.lookup(action.submissionId)?.result?.canSendText, true);
    assert.equal(followups.length, 0);
    entry.commandBridge = null;
    for (let i = 0; i < 2; i++) {
      handleAction(ctx, {} as never, state, loggerStub(), { ...action, attempt: 2, scope: 'text-only' });
    }
    await entry.submitLane.whenIdle();
    assert.equal(followups.length, 1);
    assert.partialDeepStrictEqual(followups[0], { content: [{ type: 'text', text: '/task text' }] });
    const accepted = pushed.filter(event => event.kind === 'image-submit-accepted');
    assert.equal(accepted.length, 1);
    assert.partialDeepStrictEqual(accepted[0]!.payload, { attempt: 2, retainedImages: true });
  });
}

test('missing attachment storage restores the whole side question without sending its text', async () => {
  const parent = makeState({ ref: { current: IMAGE_MODEL, assembled: undefined } });
  const { state, pushed } = makeState({ ref: { current: IMAGE_MODEL, assembled: undefined } });
  state.sideParent = parent.state;
  state.languageEffective = 'en';
  const followups: unknown[] = [];
  bindTestWindow(state, { handle: { agent: { followup: (m: unknown) => followups.push(m), id: 'agent-1' } } as unknown as AgentHandle });
  const ctx = llmCtx({ llm: { resolveModelInfo: async () => ({ inputModalities: ['text', 'image'] }) } });
  handleAction(ctx, {} as never, state, loggerStub(), {
    type: 'submit', text: 'Describe this [Image #1]', images: [{ mediaType: 'image/png', data: 'aGk=' }],
    attempt: 1, submissionId: 'side-image',
  });
  await windowOf(state)!.submitLane.whenIdle();
  assert.deepEqual(followups, []);
  assert.deepEqual(pushed.find(event => event.kind === 'image-submit-rejected')?.payload,
    { instance: windowOf(state)!.instance, attempt: 1, submissionId: 'side-image',
      recipient: windowOf(state)!.sessionId, reason: t('image.no_store', {}, 'en'), canSendText: true, notice: false });
});

test('image-only without a store: the whole draft stays recoverable', async () => {
  const followups: unknown[] = [];
  const { state, pushed } = makeState({
    ref: { current: IMAGE_MODEL, assembled: undefined },
    revision: 0,
  });
  bindTestWindow(state, { handle: { agent: { followup: (m: unknown) => followups.push(m), id: 'agent-1' } } as unknown as AgentHandle });
  const ctx = llmCtx({
    llm: {
      resolveModelInfo: async () => ({ inputModalities: ['text', 'image'] }),
    },
  });

  handleAction(ctx, {} as never, state, loggerStub(), {
    type: 'submit',
    // The real composer sends the chip anchor, not an empty string.
    text: '[Image #1] ',
    images: [{ mediaType: 'image/png', data: 'aGk=', displayNumber: 1, tokenOrdinal: 0 }],
    attempt: 1, submissionId: 'img-degraded-only',
  });
  await new Promise((r) => setTimeout(r, 20));

  assert.deepEqual(followups, [], 'an image-only degraded draft sends nothing');
  const rejected = pushed.filter((e) => e.kind === 'image-submit-rejected');
  assert.equal(rejected.length, 1);
  const payload = rejected[0]!.payload as {
    submissionId: string;
    restore?: boolean;
    restoreText?: boolean;
    notice?: boolean;
  };
  assert.equal(payload.submissionId, 'img-degraded-only');
  assert.equal((payload as { canSendText?: boolean }).canSendText, false);
  assert.equal(payload.restore, undefined, 'the unsent chips keep the default restore path');
  assert.equal(payload.restoreText, undefined, 'image-only restores the draft text too');
  assert.equal(payload.notice, false, 'no duplicate internal-English Rust notice');
  assert.equal(
    pushed.some((e) => e.kind === 'image-submit-accepted'),
    false,
    'nothing was accepted',
  );
  const results = pushed.filter((e) => e.kind === 'command_result');
  assert.ok(results.some((e) => /图片未发送/.test((e.payload as { text: string }).text)));
  assert.ok(results.some((e) => /整份草稿已保留/.test((e.payload as { text: string }).text)));
});

test('/permission 裸调用推 permission_picker；带参走官方 handler', async () => {
  const pushed: PresentationEvent[] = [];
  let officialRan = false;
  const bridge = new CommandBridge((e) => pushed.push(e), () => {}, {
    displayPickerEvent: () => ({ seq: 0, kind: 'display_picker', payload: {}, control: true }),
    statusPickerEvent: () => ({ seq: 0, kind: 'status_picker', payload: {}, control: true }),
    screenModeEvent: () => ({ seq: 0, kind: 'screen_mode', payload: { mode: 'minimal' }, control: true }),
    expandEvent: () => ({ seq: 0, kind: 'expand', payload: {}, control: true }),
    rewindPickerEvent: () => ({ seq: 0, kind: 'rewind_picker', payload: {}, control: true }),
    modelPickerEvent: () => ({ seq: 0, kind: 'model_picker', payload: {}, control: true }),
    permissionPickerEvent: () => ({ seq: 0, kind: 'permission_picker', payload: { options: [], currentValue: 'custom' }, control: true }),
  });
  const registry = new Map<string, { definitionId?: ReturnType<typeof CommandDefinitionId>; name: string; description: string; handler: () => { kind: 'success' | 'error'; text?: string } | Promise<{ kind: 'success' | 'error'; text?: string }> }>();
  const agent = { id: 'agent-1' } as never;
  const runtime = {
    list: (a: unknown) => {
      assert.equal(a, agent);
      return [...registry.values()];
    },
    register: (def: { name: string; description: string; handler: () => { kind: 'success' | 'error'; text?: string } }) => {
      registry.set(def.name, def);
      return () => registry.delete(def.name);
    },
    execute: async (_a: unknown, line: string) => {
      officialRan = true;
      const name = line.trim().split(' ')[0]!.slice(1);
      const def = registry.get(name);
      return def ? { commandId: `cmd-${name}`, result: await def.handler() } : undefined;
    },
  } as never;
  registry.set('permission', {
    name: 'permission', definitionId: CommandDefinitionId('@deepseek-ai/dsh-permission-presets'),
    description: '切换权限',
    handler: () => ({ kind: 'success', text: 'ok' }),
  });
  bridge.install({ commands: runtime, on: () => () => false }, agent);

  // 裸 /permission → decoration。
  const bare = await bridge.execute({ commands: runtime }, agent, '/permission');
  assert.equal(bare.kind, 'executed');
  assert.ok(pushed.some((e) => e.kind === 'permission_picker'), 'bare /permission pushes permission_picker');
  assert.ok(!officialRan, 'official handler NOT run for the bare decoration');

  // 带参 /permission workspace-write → 走官方 handler。
  pushed.length = 0;
  await bridge.execute({ commands: runtime }, agent, '/permission workspace-write');
  assert.ok(officialRan, 'paramd /permission goes to the official handler');
  assert.ok(!pushed.some((e) => e.kind === 'permission_picker'), 'no picker for a param/d line');
});

test('R1 submitBare overlay 标注 registry 视图快照；执行仍只装饰裸 /permission', async () => {
  const pushed: PresentationEvent[] = [];
  let officialRan = false;
  const bridge = new CommandBridge((e) => pushed.push(e), () => {}, {
    displayPickerEvent: () => ({ seq: 0, kind: 'display_picker', payload: {}, control: true }),
    statusPickerEvent: () => ({ seq: 0, kind: 'status_picker', payload: {}, control: true }),
    screenModeEvent: () => ({ seq: 0, kind: 'screen_mode', payload: { mode: 'minimal' }, control: true }),
    expandEvent: () => ({ seq: 0, kind: 'expand', payload: {}, control: true }),
    rewindPickerEvent: () => ({ seq: 0, kind: 'rewind_picker', payload: {}, control: true }),
    modelPickerEvent: () => ({ seq: 0, kind: 'model_picker', payload: {}, control: true }),
    permissionPickerEvent: () => ({ seq: 0, kind: 'permission_picker', payload: { options: [], currentValue: 'custom' }, control: true }),
  });
  const registry = new Map<string, { definitionId?: ReturnType<typeof CommandDefinitionId>; name: string; description: string; handler: () => { kind: 'success' | 'error'; text?: string } | Promise<{ kind: 'success' | 'error'; text?: string }> }>();
  const agent = { id: 'agent-1' } as never;
  const runtime = {
    list: (a: unknown) => {
      assert.equal(a, agent);
      return [...registry.values()];
    },
    register: (def: { name: string; description: string; handler: () => { kind: 'success' | 'error'; text?: string } }) => {
      registry.set(def.name, def);
      return () => registry.delete(def.name);
    },
    execute: async (_a: unknown, line: string) => {
      officialRan = true;
      const name = line.trim().split(' ')[0]!.slice(1);
      const def = registry.get(name);
      return def ? { commandId: `cmd-${name}`, result: await def.handler() } : undefined;
    },
  } as never;

  // The official permission command (registered by DSH permission-presets)
  // carries an input hint; the overlay annotates the LIVE view only.
  registry.set('permission', {
    name: 'permission', definitionId: CommandDefinitionId('@deepseek-ai/dsh-permission-presets'),
    description: '权限',
    handler: () => ({ kind: 'success' as const, text: 'ok' }),
  });
  // A non-permission hinted command (e.g. status) — NOT submitBare-annotated.
  registry.set('status', {
    name: 'status',
    description: '状态行',
    handler: () => ({ kind: 'success' as const, text: 'ok' }),
  });

  bridge.install({ commands: runtime, on: () => () => false }, agent);

  // The registry view snapshot carries submitBare: true on the permission
  // descriptor only (the overlay is keyed by agent.id + '\u0000' + name).
  const snapshot = pushed.find((e) => e.kind === 'commands')!;
  assert.ok(snapshot !== undefined, 'commands control pushed on install');
  const commands = (snapshot.payload as { commands: unknown[] }).commands;
  const permDto = commands.find((c) => (c as { name: string }).name === 'permission');
  const modelDto = commands.find((c) => (c as { name: string }).name === 'model');
  const statusDto = commands.find((c) => (c as { name: string }).name === 'status');
  assert.equal((permDto as { submitBare?: boolean }).submitBare, true, 'permission annotated with submitBare');
  // model 也带 submitBare（带输入提示后裸 token Enter 即时提交开扁平列表）。
  assert.equal((modelDto as { submitBare?: boolean }).submitBare, true, 'model annotated with submitBare (C3)');
  assert.equal((statusDto as { submitBare?: boolean }).submitBare, undefined, 'status NOT submitBare-annotated');

  // Execution still only decorates the bare /permission — the overlay is
  // presentation-only; the execute path is unchanged.
  pushed.length = 0;
  const bare = await bridge.execute({ commands: runtime }, agent, '/permission');
  assert.equal(bare.kind, 'executed');
  assert.ok(pushed.some((e) => e.kind === 'permission_picker'), 'bare /permission pushes permission_picker');
  assert.ok(!officialRan, 'official handler NOT run for the bare decoration');

  // Paramd /permission still goes to the official handler (no picker).
  pushed.length = 0;
  await bridge.execute({ commands: runtime }, agent, '/permission workspace-write');
  assert.ok(officialRan, 'paramd /permission goes to the official handler');
  assert.ok(!pushed.some((e) => e.kind === 'permission_picker'), 'no picker for a paramd line');
});

// model-apply 与 image submit 共用同一会话的提交队列，两个方向的顺序
// 都不能交叉：
//   a) slow apply 在前 → 后到的 image submit 必须等 apply settle 后才
//      进入 admission，读到的 current selection 是新 route；
//   b) slow admission 在前 → 后到的 apply 必须等 admission 完成（图片
//      按旧 route 提交）后才切 route。
// 两方向都用 deferred promise 控制时序，不用 sleep。

test('lane 方向 a：slow model-apply 先到，image submit 后到 —— capability/admission 读新 route', async () => {
  const saved: unknown[] = [];
  const ref = {
    current: { provider: 'r0-controlled', model: 'r0-model-b' },
    assembled: undefined,
  } as ModelFixture;
  const { state, pushed } = makeState({ ref, revision: REV });
  const followups: unknown[] = [];
  const agentStub = { followup: (m: unknown) => followups.push(m), id: 'agent-1' };
  bindTestWindow(state, { handle: { agent: agentStub } as unknown as AgentHandle });
  const resolved = deferred<{ provider: string; model: string; reasoningEffort?: string }>();
  const ctx = llmCtx({
    llm: {
      resolveCallConfig: (): Promise<{ provider: string; model: string; reasoningEffort?: string }> => resolved,
      resolveModelInfo: async (_p: string, _m: string): Promise<{ inputModalities?: readonly string[] }> => ({
        inputModalities: ['text', 'image'],
      }),
    // rewind picker 事件（payload 与 fork_picker 同形）。
    rewindPickerEvent: () => ({
      seq: 0xffffffff,
      kind: 'rewind_picker' as const,
      payload: { sourceSessionId: 'session-1', turns: [] },
      control: true,
    }),
    },
    agentDefaultModel: { saveSelection: (s: unknown) => saved.push(s) },
    attachments: {
      saveImages: async (_inputs: unknown[]) =>
        [
          {
            attachmentId: 'sha256:lane-a',
            mediaType: 'image/png',
            bytes: 1,
            width: 1,
            height: 1,
          },
        ] as readonly AdmittedImageRefLike[],
    },
  });

  // 先入队 model-apply：resolveCallConfig 尚未 settle，apply task 仍在 lane。
  handleAction(ctx, {} as never, state, loggerStub(), {
    type: 'model-apply',
    provider: 'r0-controlled',
    model: 'r0-model-a',
    ...await modelRequest(ctx, state),
  });
  // 让 enqueue 微任务跑完：apply task 已在 lane，resolveCallConfig 已 await。
  await Promise.resolve();
  await Promise.resolve();
  // ref 尚未更新（apply in-flight）：此时若 image submit 立即读 capability，
  // 它看到的是旧 route —— 这正是本测试要证明的顺序。
  assert.equal(activeModelSelectionOf(state)?.model, 'r0-model-b', 'ref not yet switched while apply is in flight');

  // 后到的 image submit 入队：lane 串行，apply 未 settle 前 image submit 等待。
  handleAction(ctx, {} as never, state, loggerStub(), {
    type: 'submit',
    submissionId: 'image-resolved', attempt: 1,
    text: '看图',
    images: [{ mediaType: 'image/png', data: 'aGk=' }],
  });
  // image submit 还在 lane 中等待 —— 它的 capability 读取还没发生。
  assert.equal(followups.length, 0, 'image followup not yet fired (lane still holding for apply)');

  // Release apply：ref 切到新 route，image submit 才进入 capability/admission。
  resolved.resolve({ provider: 'r0-controlled', model: 'r0-model-a', reasoningEffort: 'high' });
  assert.equal(resolved.settled, true, 'deferred settled synchronously after release');
  await new Promise((r) => setTimeout(r, 30));

  assert.equal(activeModelSelectionOf(state)?.model, 'r0-model-a', 'ref switched after apply settles');
  assert.equal(saved.length, 0, 'admission ordering does not depend on a profile write');
  assert.ok(
    pushed.some(
      (e) => e.kind === 'command_result' && (e.payload as { text: string }).text.includes('已切换'),
    ),
    'confirmation pushed',
  );
  // 图片按新 route 提交：followup 收到 image block + text。
  assert.ok(followups.length >= 1, 'image followup fired after apply settled');
  const msg = followups[0] as { content?: unknown[] };
  assert.ok(Array.isArray(msg.content), 'followup content is an array');
  assert.ok(
    (msg.content ?? []).some((b) => (b as { type?: string }).type === 'image'),
    'image block present',
  );
});

test('lane 方向 b：slow image admission 先到，model-apply 后到 —— 图片按旧 route 完成后才切', async () => {
  const saved: unknown[] = [];
  const ref = {
    current: { provider: 'r0-controlled', model: 'r0-model-a' },
    assembled: undefined,
  } as ModelFixture;
  const { state, pushed } = makeState({ ref, revision: REV });
  const followups: unknown[] = [];
  const agentStub = { followup: (m: unknown) => followups.push(m), id: 'agent-1' };
  bindTestWindow(state, { handle: { agent: agentStub } as unknown as AgentHandle });
  const resolveAdmit = deferred<readonly AdmittedImageRefLike[]>();
  const ctx = llmCtx({
    // resolveCallConfig 立即返回 —— model-apply task 的 resolveCallConfig
    // 不再阻塞，但 lane 必须等 image admission 完成才允许 apply task 运行。
    llm: {
      resolveCallConfig: async (c: { provider: string; model: string }) => ({
        provider: c.provider,
        model: c.model,
        reasoningEffort: 'high',
      }),
      resolveModelInfo: async (_p: string, _m: string): Promise<{ inputModalities?: readonly string[] }> => ({
        inputModalities: ['text', 'image'],
      }),
    },
    agentDefaultModel: { saveSelection: (s: unknown) => saved.push(s) },
    attachments: {
      saveImages: (): Promise<readonly AdmittedImageRefLike[]> => resolveAdmit,
    },
  });

  // 先 image submit：capability + admission 尚未 settle（deferred）。
  handleAction(ctx, {} as never, state, loggerStub(), {
    type: 'submit',
    submissionId: 'image-model', attempt: 1,
    text: '看图',
    images: [{ mediaType: 'image/png', data: 'aGk=' }],
  });
  await Promise.resolve();
  await Promise.resolve();
  // admission 尚未 settle —— followup 尚未 fire（lane 仍持有 image submit）。
  assert.equal(followups.length, 0, 'followup not yet fired while admission is in flight');

  // 后到的 model-apply 入队：lane 必须等 image admission 完成才允许 apply
  // task 运行 —— ref 在 image followup fire 之前仍应是旧 route。
  handleAction(ctx, {} as never, state, loggerStub(), {
    type: 'model-apply',
    provider: 'r0-controlled',
    model: 'r0-model-b',
    ...await modelRequest(ctx, state),
  });
  await Promise.resolve();
  await Promise.resolve();
  // apply task 已 enqueue 但仍在 lane 中等待；ref 仍是旧 route。
  assert.equal(activeModelSelectionOf(state)?.model, 'r0-model-a', 'ref still old route while image admission is in flight');

  // Release admission：image followup 先 fire（按旧 route），然后 lane 让
  // apply task 运行，ref 才切到新 route。
  resolveAdmit.resolve([
    {
      attachmentId: 'sha256:lane-b',
      mediaType: 'image/png',
      bytes: 1,
      width: 1,
      height: 1,
    },
  ]);
  await new Promise((r) => setTimeout(r, 30));

  assert.ok(followups.length >= 1, 'image followup fired (with old route)');
  const msg = followups[0] as { content?: unknown[] };
  assert.ok(Array.isArray(msg.content), 'followup content is an array');
  assert.ok(
    (msg.content ?? []).some((b) => (b as { type?: string }).type === 'image'),
    'image block present',
  );
  assert.equal(activeModelSelectionOf(state)?.model, 'r0-model-b', 'ref switched AFTER image followup fired');
  assert.ok(
    pushed.some(
      (e) => e.kind === 'command_result' && (e.payload as { text: string }).text.includes('已切换'),
    ),
    'confirmation pushed',
  );
});

test('lane identity guard：等待期间替换 handle agent 或 ref，旧 apply 被 drop 且不写新身份', async () => {
  const saved: unknown[] = [];
  const refOld = {
    current: { provider: 'r0-controlled', model: 'r0-model-old' },
    assembled: undefined,
  } as ModelFixture;
  const refNew = {
    current: { provider: 'r0-controlled', model: 'r0-model-new' },
    assembled: undefined,
  } as ModelFixture;
  const { state, pushed } = makeState({ ref: refOld, revision: REV });
  const agentOld = { followup: () => {}, id: 'agent-old' };
  const agentNew = { followup: () => {}, id: 'agent-new' };
  bindTestWindow(state, { handle: { agent: agentOld } as unknown as AgentHandle });
  const blockTask = deferred<void>();
  const applyConfig = deferred<{ provider: string; model: string; reasoningEffort?: string }>();
  const ctx = llmCtx({
    llm: {
      resolveCallConfig: (): Promise<{ provider: string; model: string; reasoningEffort?: string }> =>
        applyConfig,
    },
    agentDefaultModel: { saveSelection: (s: unknown) => saved.push(s) },
  });

  // 先入队一个 blocking task（模拟 slow image admission），占住 lane 槽位。
  windowOf(state)!.submitLane.enqueue(
    (): boolean => true,
    (): Promise<void> => blockTask as unknown as Promise<void>,
    (): void => {},
  );

  // 入队 apply：apply task 排在 blocking task 之后，仍在 lane 中等待。
  handleAction(ctx, {} as never, state, loggerStub(), {
    type: 'model-apply',
    provider: 'r0-controlled',
    model: 'r0-model-a',
    ...await modelRequest(ctx, state),
  });
  await Promise.resolve();
  await Promise.resolve();
  // 此刻 apply 已 enqueue，expectedAgent = agentOld，expectedRef = refOld。
  // 现在替换 state.handle?.agent 和 activeModelSelectionOf(state)!（模拟 rebind）。
  bindTestWindow(state, { handle: { agent: agentNew } as unknown as AgentHandle });
  bindTestWindow(state, { modelSelection: refNew });
  // Release blocking task：lane 释放槽位给 apply，但 live() 检查当前
  // agent/ref identity 已不匹配，apply 应被 drop（task 根本不启动，
  // resolveCallConfig 不被调用、ref 不更新、不推已切换）。
  blockTask.resolve();
  await new Promise((r) => setTimeout(r, 30));

  // 旧 apply 被 drop：resolveCallConfig 不被调用、ref 不被更新、
  // 已切换 command_result 不被推。
  assert.equal(saved.length, 0, 'saveSelection NOT called (apply dropped)');
  assert.equal(refNew.current?.model, 'r0-model-new', 'new ref untouched');
  assert.equal(refOld.current?.model, 'r0-model-old', 'old ref untouched');
  assert.ok(
    !pushed.some(
      (e) => e.kind === 'command_result' && (e.payload as { text: string }).text.includes('已切换'),
    ),
    'no 已切换 pushed (apply dropped)',
  );
});

// The permission projection handle needs the Session itself, including its identity.
function sessionStub(): NonNullable<RuntimeState['session']> {
  return {
    id: 'session-r1perm',
    header: { id: 'session-r1perm', cwd: '/work' },
    snapshotEvents: () => [],
  } as unknown as NonNullable<RuntimeState['session']>;
}

/** 形状（0.2.0-rc.1 进程级 catalog）的 permissionPresets stub（current
 * 断言收到 Session 本体）。`optionOf` 保留：derived `custom` 追加行仍走它。 */
function permissionPresetsStub(session: NonNullable<RuntimeState['session']>, preset = 'workspace-write'): Record<string, unknown> {
  return {
    catalog: () => ({
      options: [
        { value: 'workspace-write', name: 'workspace-write' },
        { value: 'read-only', name: 'read-only' },
      ],
      defaultOptions: [],
      defaultPreset: 'workspace-write',
    }),
    optionOf: (n: string) => ({ value: n, name: n }),
    resolve: (n: string) => ({ sandbox: `${n}-sandbox`, approval: 'on-request' }),
    current: (s: unknown) => {
      assert.equal(s, session, 'current(session) 必须收到 Session 本体，而非事件数组');
      assert.equal(typeof (s as { snapshotEvents?: unknown }).snapshotEvents, 'function', 'Session 读面：snapshotEvents 在场');
      return preset;
    },
  };
}

test('M-05：computeCurrentPermission 传 Session 本体给 current，折叠出 preset+sandbox', () => {
  const { state } = makeState({
    ref: { current: IMAGE_MODEL, assembled: undefined },
    revision: REV,
  });
  const session = sessionStub();
  bindTestWindow(state, { session: session });
  const ctx = llmCtx({ permissionPresets: permissionPresetsStub(session) });

  assert.deepEqual(
    computeCurrentPermission(ctx, state),
    // 官方 optionOf 名一并透传。
    { preset: 'workspace-write', sandbox: 'workspace-write-sandbox', name: 'workspace-write' },
    'preset 来自 current(session)，sandbox 来自 resolve(preset)，name 来自 optionOf',
  );
});

test('M-05：current 抛错（投影未注册等）→ null，不崩；服务/会话缺失 → null', () => {
  const { state } = makeState({
    ref: { current: IMAGE_MODEL, assembled: undefined },
    revision: REV,
  });
  bindTestWindow(state, { session: sessionStub() });
  const throwing = permissionPresetsStub(state.session!);
  throwing.current = () => {
    throw new Error('permission: permissions session projection is not registered');
  };
  assert.equal(computeCurrentPermission(llmCtx({ permissionPresets: throwing }), state), null, 'throw → null');

  assert.equal(computeCurrentPermission(llmCtx({}), state), null, '服务缺失 → null');

  const { state: noSession } = makeState({
    ref: { current: IMAGE_MODEL, assembled: undefined },
    revision: REV,
  });
  assert.equal(
    computeCurrentPermission(llmCtx({ permissionPresets: permissionPresetsStub(sessionStub()) }), noSession),
    null,
    'session 为 null → null',
  );
});

test('M-05：/permission picker currentValue 来自 current(session)；custom 追加不可选 option', () => {
  const { state } = makeState({
    ref: { current: IMAGE_MODEL, assembled: undefined },
    revision: REV,
  });
  const session = sessionStub();
  bindTestWindow(state, { session: session });
  const picked = buildPermissionPickerEvent(llmCtx({ permissionPresets: permissionPresetsStub(session) }), state);
  assert.equal(picked.kind, 'permission_picker');
  const payload = picked.payload as { options: { value: string; selectable?: boolean }[]; currentValue: string };
  assert.equal(payload.currentValue, 'workspace-write', 'currentValue 来自 current(session)');
  assert.equal(payload.options.length, 2, '非 custom 不追加 custom option');
  assert.ok(payload.options.every((o) => o.selectable === undefined), '表内 option 均可选');

  const custom = buildPermissionPickerEvent(
    llmCtx({ permissionPresets: permissionPresetsStub(session, 'custom') }),
    state,
  );
  const customPayload = custom.payload as { options: { value: string; selectable?: boolean }[]; currentValue: string };
  assert.equal(customPayload.currentValue, 'custom');
  assert.equal(customPayload.options.length, 3, 'derived custom 追加一个 option');
  assert.equal(customPayload.options[2]?.value, 'custom');
  assert.equal(customPayload.options[2]?.selectable, false, 'custom 仅展示，不是切换目标');
});

test('M-05：permissionPresets 服务缺失 → command_result 说明，不崩', () => {
  const { state } = makeState({
    ref: { current: IMAGE_MODEL, assembled: undefined },
    revision: REV,
  });
  bindTestWindow(state, { session: sessionStub() });
  const ev = buildPermissionPickerEvent(llmCtx({}), state);
  assert.equal(ev.kind, 'command_result');
  assert.ok(
    ((ev.payload as { text: string }).text ?? '').includes('当前组合不提供权限控制'),
    '服务缺失文案',
  );
});

// 纠偏⑤（golden 发现⑤）: fresh-boot seed carries the
// persisted default reasoningEffort so the composer info line shows
// `model (effort)` from the first frame instead of degrading.

test('bootstrapSeedSelection：持久默认 effort 随种子走（不新增 seam）', () => {
  const defaultModel = {
    currentSelection: () => ({ provider: 'deepseek-official', model: 'deepseek-v4-flash', reasoningEffort: 'high' }),
  };
  const seeded = bootstrapSeedSelection(defaultModel, {});
  assert.deepEqual(seeded, {
    provider: 'deepseek-official',
    model: 'deepseek-v4-flash',
    reasoningEffort: 'high',
  });
  // A changed route drops the saved effort.
  const overridden = bootstrapSeedSelection(defaultModel, { provider: 'p', model: 'm' });
  assert.deepEqual(overridden, { provider: 'p', model: 'm' });
});

test('bootstrapSeedSelection：无持久 effort / 服务缺失 → 优雅省略段', () => {
  const seeded = bootstrapSeedSelection(
    { currentSelection: () => ({ provider: 'deepseek-official', model: 'deepseek-v4-flash' }) },
    {},
  );
  assert.deepEqual(seeded, { provider: 'deepseek-official', model: 'deepseek-v4-flash' });
  assert.equal('reasoningEffort' in seeded, false, '空 effort 不伪造');
  const fallback = bootstrapSeedSelection(undefined, {});
  assert.deepEqual(fallback, { provider: 'deepseek-official', model: 'deepseek-v4-flash' });
  // 空 effort 字符串与缺失同义（Rust 端对空值同样省略段）。
  const blank = bootstrapSeedSelection(
    { currentSelection: () => ({ provider: 'p', model: 'm', reasoningEffort: '' }) },
    {},
  );
  assert.equal('reasoningEffort' in blank, false, '空串 effort 视为缺失');
});


test('B2-D：buildPermissionPresetsEvent 产出与 picker 同形、不开浮层的环数据面', () => {
  const { state } = makeState({
    ref: { current: IMAGE_MODEL, assembled: undefined },
    revision: REV,
  });
  const session = sessionStub();
  bindTestWindow(state, { session: session });
  const ev = buildPermissionPresetsEvent(
    llmCtx({ permissionPresets: permissionPresetsStub(session) }),
    state,
  );
  assert.ok(ev !== null, '服务在场 → 事件非空');
  assert.equal(ev!.kind, 'permission_presets', 'kind = 环数据面（非 picker）');
  const payload = ev!.payload as { options: { value: string }[]; currentValue: string };
  assert.equal(payload.currentValue, 'workspace-write', 'payload 与 picker 同形');
  assert.equal(payload.options.length, 2);
  // 可直接以 picker 载荷消费：Rust PermissionRing::from_payload 同形解析。
});

test('B2-D：permissionPresets 服务缺失 → null（启动数据面静默，不打扰）', () => {
  const { state } = makeState({
    ref: { current: IMAGE_MODEL, assembled: undefined },
    revision: REV,
  });
  bindTestWindow(state, { session: sessionStub() });
  assert.equal(
    buildPermissionPresetsEvent(llmCtx({}), state),
    null,
    '区别于 picker 的显式 command_result 说明 —— 环不可用静默跳过',
  );
});
