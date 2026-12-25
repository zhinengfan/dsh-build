/**
 * 尝试管道（6/7/14 的 TS 切片）：
 *
 * - notify → `waiting_browser` 帧；prompt → `prompting` 帧且 `login-answer`
 *   resolve 后 flow 继续（authorized 结算 → `closed` 帧 + 一行 command_result）；
 * - `Esc` 语义（prompting）：`login-cancel` → 拒答 `AuthorizationDeclinedError`
 *   （断言 flow 收到的就是这个类）→ 结算 `cancelled` 且文案中性、无错误色；
 * - stale `revision` 的动作整帧丢弃且不结算当前尝试（合同 §2.1）；
 * - in-flight 重入：残留尝试 `cancel(key)` → 等一次 `authorization/settled`
 *   → 再 `begin`，且同一 key 不出现两次结算呈现；
 * - settled 迟迟不到：只报一行 warning，不做等待循环（不 resolve 的假 seam）。
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { Context, Logger } from '@deepseek-ai/cordis';
import { AuthorizationDeclinedError } from '@deepseek-ai/dsh-authorization';

import { handleAction } from '../src/index.js';
import type { RuntimeState } from '../src/index.js';
import { CommandBridge } from '../src/commands.js';
import type { CommandBridgeOptions, CommandRuntimeLike } from '../src/commands.js';
import { setUiLocale, t } from '../src/i18n.js';
import { buildLoginListingEvent, buildLoginRows, buildLoginUnavailableEvent, loginRowId, loginRowFromRowId, loginRowFlowKey } from '../src/login.js';
import { LoginBridge } from '../src/login-bridge.js';
import type { LoginBeginAuthorizationSeam, LoginBeginRequest, LoginInteraction } from '../src/login-bridge.js';
import type { LoginSurfaceContext } from '../src/login.js';
import { SubmitLane } from '../src/runtime/submit-lane.js';
import { SubmissionQueueProjection } from '../src/runtime/submission-queue.js';
import { AgentTransitionCoordinator } from '../src/runtime/agent-transition.js';
import { RESYNC_CONTROL_SEQ } from '../src/types.js';
import type { NativeBinding, PluginConfig, PresentationEvent, TuiAction } from '../src/types.js';
import { adoptLegacyWindow, bindTestWindow, windowOf } from './helpers/window.js';

// 本套件断言 zh 基线文案 —— 显式钉住 locale。
setUiLocale('zh');

const FLOW_KEY = 'llm-pi-ai/zhipu';
const ROW_ID = loginRowId({ provider: 'zhipu', source: 'llm-pi-ai', refOrKey: 'zhipu', method: 'oauth' });

function recordingLogger(): Logger & { lines: string[] } {
  const lines: string[] = [];
  const push = (message: string) => lines.push(message);
  return { lines, info: push, warn: push, error: push, debug: push } as never;
}

/** 轮询到条件成立（微任务/定时器时序鲁棒），超时抛错。 */
async function waitFor(condition: () => boolean, ms = 1000): Promise<void> {
  const start = Date.now();
  while (!condition()) {
    if (Date.now() - start > ms) throw new Error('waitFor: condition not met in time');
    await new Promise((resolve) => setTimeout(resolve, 5));
  }
}

const sleep = (ms: number): Promise<void> => new Promise((resolve) => setTimeout(resolve, ms));


type Listener = (...args: unknown[]) => void;

interface FakeWorld {
  /** 测试注入：本次尝试的 flow 体（拿到 interaction 与 key）。 */
  run: ((interaction: LoginInteraction, key: string) => Promise<void>) | null;
  /** record store（写/删会触发 `credentials/record-updated`，同宿主）。 */
  writeRecord(key: string): void;
  eraseRecord(key: string): void;
  fire(event: string, ...args: unknown[]): void;
  listeners: Map<string, Listener[]>;
  auth: LoginBeginAuthorizationSeam & {
    beginCalls: LoginBeginRequest[];
    cancelCalls: string[];
    inFlight: Set<string>;
  };
}

function makeAuth(worldRef: { world: FakeWorld | null }): FakeWorld['auth'] {
  const auth = {
    beginCalls: [] as LoginBeginRequest[],
    cancelCalls: [] as string[],
    inFlight: new Set<string>(),
    async begin(request: LoginBeginRequest) {
      auth.beginCalls.push(request);
      auth.inFlight.add(request.key);
      const world = worldRef.world!;
      let status: 'authorized' | 'cancelled' = 'authorized';
      try {
        if (world.run !== null) await world.run(request.interaction, request.key);
      } catch (error) {
        if (error instanceof AuthorizationDeclinedError) {
          // decline 由宿主折成 cancelled（人说不要不是故障）。
          status = 'cancelled';
        } else {
          auth.inFlight.delete(request.key);
          world.fire('authorization/settled', request.key, 'failed');
          throw error;
        }
      }
      auth.inFlight.delete(request.key);
      world.fire('authorization/settled', request.key, status);
      return { status };
    },
    cancel(key: string) {
      auth.cancelCalls.push(key);
    },
    list() {
      return [
        { key: FLOW_KEY, label: 'zhipu', methods: [{ id: 'oauth', label: 'Browser sign-in' }] },
        { key: 'deepseek-account-platform/default', label: 'DeepSeek', methods: [{ id: 'browser', label: 'browser' }] },
      ].map((entry) => ({ ...entry, inFlight: auth.inFlight.has(entry.key) }));
    },
  };
  return auth;
}

function makeSurfaceContext(world: FakeWorld): LoginSurfaceContext {
  return {
    authorization: { list: () => world.auth.list() },
    credentials: {
      describeRecord: async () => ({ configured: false }),
      describe: async () => ({ configured: false, source: 'file', writable: true }),
    },
    settings: { describe: () => [{ ns: 'llm-pi-ai', value: { providers: {} } }] },
  };
}

interface Harness {
  ctx: Context;
  config: PluginConfig;
  state: RuntimeState;
  logger: Logger & { lines: string[] };
  pushed: PresentationEvent[];
  world: FakeWorld;
  bridge(): CommandBridge;
}

function makeHarness(): Harness {
  const listeners = new Map<string, Listener[]>();
  const records = new Map<string, boolean>();
  const worldRef: { world: FakeWorld | null } = { world: null };
  const world: FakeWorld = {
    run: null,
    listeners,
    fire(event: string, ...args: unknown[]): void {
      for (const listener of listeners.get(event) ?? []) listener(...args);
    },
    writeRecord(key: string): void {
      records.set(key, true);
      world.fire('credentials/record-updated', key);
    },
    eraseRecord(key: string): void {
      records.delete(key);
      world.fire('credentials/record-updated', key);
    },
    auth: undefined as never,
  };
  world.auth = makeAuth(worldRef);
  worldRef.world = world;
  const credentials = {
    describeRecord: async (key: string) => ({ configured: records.get(key) === true }),
  };

  const logger = recordingLogger();
  const pushed: PresentationEvent[] = [];
  const native: NativeBinding = {
    startTui: () => {},
    pushEvents: (batch) => pushed.push(...batch),
    dispose: () => {},
  };
  const registry = new Map<string, { name: string; handler: () => unknown }>();
  const runtime: CommandRuntimeLike = {
    list: () => [...registry.values()] as never,
    register: (def) => {
      registry.set(def.name, def as never);
      return () => registry.delete(def.name);
    },
    async execute(_agent, line) {
      const def = registry.get(line.trim().split(' ')[0]!.slice(1));
      if (def === undefined) return undefined;
      const result = await def.handler();
      return { commandId: 'cmd', result } as never;
    },
  };
  const ctx = {
    get: (name: string): unknown =>
      name === 'commands' ? runtime : name === 'authorization' ? world.auth : name === 'credentials' ? credentials : undefined,
    on: (name: string, listener: Listener) => {
      const list = listeners.get(name) ?? [];
      list.push(listener);
      listeners.set(name, list);
      return () => true;
    },
  } as unknown as Context;

  const agent = {
    id: 'agent-1',
    status: 'idle',
    session: {
      id: 'session-1',
      header: { cwd: '/w', id: 'session-1' },
      seq: 1,
      snapshotEvents: () => [{ type: 'permission/preset' }],
      append: () => {},
    },
    followup: () => {},
    cancel: () => {},
    whenIdle: async () => {},
    dispose: async () => {},
  };
  const bridgeRef: { current: CommandBridge | null } = { current: null };
  // 与生产 lifecycle.loginBegin 同款接线（交接 + 现场构造 + revision 续起）。
  const loginBegin = (rowId: string): 'started' | 'unsupported' => {
    const bridgeHost = bridgeRef.current;
    if (bridgeHost === null) return 'unsupported';
    const row = loginRowFromRowId(rowId);
    if (row === null || row.kind === 'reference') return 'unsupported';
    const key = loginRowFlowKey(row);
    const predecessor = bridgeHost.loginBridge;
    if (predecessor !== null) {
      if (predecessor.attemptKey === key) predecessor.dispose();
      else if (!predecessor.settled) predecessor.mute();
    }
    const bridge = new LoginBridge(
      {
        pushControl: (event) => {
          bridgeHost.advanceLoginRevision(event);
          pushed.push(event);
        },
        pushResult: (text, outcome) =>
          pushed.push({
            seq: RESYNC_CONTROL_SEQ,
            kind: 'command_result',
            payload: { text, ...(outcome === undefined ? {} : { outcome }) },
            control: true,
          }),
        resolveRow: (id) => loginRowFromRowId(id) ?? undefined,
        authorization: world.auth,
        credentials,
        logger,
        onSettled: (listener) => {
          ctx.on('authorization/settled', listener as Listener);
          return () => true;
        },
        onRecordUpdated: (listener) => {
          ctx.on('credentials/record-updated', listener as Listener);
          return () => true;
        },
        settledWaitMs: 30,
      },
      bridgeHost.loginRevision,
    );
    bridgeHost.loginBridge = bridge;
    return bridge.begin(row);
  };
  const options: CommandBridgeOptions = {
    displayPickerEvent: () => ({ seq: RESYNC_CONTROL_SEQ, kind: 'display_picker', payload: {}, control: true }),
    statusPickerEvent: () => ({ seq: RESYNC_CONTROL_SEQ, kind: 'status_picker', payload: {}, control: true }),
    screenModeEvent: () => ({ seq: RESYNC_CONTROL_SEQ, kind: 'screen_mode', payload: {}, control: true }),
    expandEvent: () => ({ seq: RESYNC_CONTROL_SEQ, kind: 'expand', payload: {}, control: true }),
    rewindPickerEvent: () => ({ seq: RESYNC_CONTROL_SEQ, kind: 'rewind_picker', payload: {}, control: true }),
    modelPickerEvent: () => ({ seq: RESYNC_CONTROL_SEQ, kind: 'model_picker', payload: {}, control: true }),
    permissionPickerEvent: () => ({ seq: RESYNC_CONTROL_SEQ, kind: 'permission_picker', payload: {}, control: true }),
    loginBegin,
    loginListingEvent: async () => {
      const rows = await buildLoginRows(makeSurfaceContext(world));
      if (rows === null) return buildLoginUnavailableEvent();
      return buildLoginListingEvent(rows, (bridgeRef.current?.loginRevision ?? 0) + 1, '');
    },
  };
  const bridge = new CommandBridge((event) => pushed.push(event), () => {}, options);
  bridgeRef.current = bridge;
  const state = {
    disposed: false,
    inputStopped: false,
    resyncRequested: false,
    sessions: null,
    session: agent.session,
    handle: { agent },
    native,
    batcher: null,
    disposeListener: null,
    disposeVisibilityWatch: null,
    toolPresenter: null,
    approvalAnswerer: null,
    disposeApproval: null,
    questionBridge: null,
    disposeQuestions: null,
    commandBridge: bridge,
    disposeCommands: null,
    disposeQueueWatch: null,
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
    thinkingCollapsed: true,
    recomputeConfigs: null,
    restartBusy: false,
    inputLockRequestId: null,
    tuiReady: true,
    modelSelectionRef: { current: { provider: 'p', model: 'm' }, assembled: undefined },
    modelCatalogRevision: 0,
    permissionCatalogRevision: 0,
    disposePermissionCatalogWatch: null,
    disposeAdaptersWatch: null,
    lastSeq: 0,
    snapshotBuilder: null,
    disposeSnapshotTimer: null,
    workSurfaces: null,
    submitLane: new SubmitLane(),
    queueProjection: new SubmissionQueueProjection(),
    fileReferenceQuery: null,
    transitionCoordinator: new AgentTransitionCoordinator(),
  } as unknown as RuntimeState;
  adoptLegacyWindow(state);
  bridge.install({ commands: runtime, on: () => () => false }, agent as never);
  return {
    ctx,
    config: { batchDelayMs: 1 } as unknown as PluginConfig,
    state,
    logger,
    pushed,
    world,
    bridge: () => bridgeRef.current!,
  };
}

const flush = (): Promise<void> => new Promise((resolve) => setTimeout(resolve, 0));

function act(h: Harness, action: TuiAction): void {
  handleAction(h.ctx, h.config, h.state, h.logger, action);
}

const attempts = (h: Harness): Array<Record<string, unknown> & { phase?: string }> =>
  h.pushed.filter((e) => e.kind === 'login_attempt').map((e) => e.payload as never);
const results = (h: Harness): Array<{ text: string; outcome?: string }> =>
  h.pushed.filter((e) => e.kind === 'command_result').map((e) => e.payload as never);
const currentRevision = (h: Harness): number => h.bridge().loginRevision;
type SettledSection = { outcome: string; message: string; tone: string };
const settledOf = (h: Harness): SettledSection =>
  attempts(h).find((p) => p.phase === 'closed')!.settled as SettledSection;

/** 开列表并选中 zhipu 行（到达尝试入口）。 */
async function selectZhipu(h: Harness): Promise<void> {
  act(h, { type: 'command-submit', line: '/login' });
  await flush();
  assert.equal(h.pushed.filter((e) => e.kind === 'login_attempt').length, 1, '前置：listing 已推');
  act(h, { type: 'login-select', revision: currentRevision(h), rowId: ROW_ID });
  await waitFor(() => h.world.auth.beginCalls.length >= 1);
}


test('notify 折成 waiting_browser 帧（message/url/code 全量快照，revision 自增）', async () => {
  const h = makeHarness();
  h.world.run = async (interaction) => {
    interaction.notify({ message: 'Continue in your browser', url: 'https://example.com/auth', code: 'ABCD-1234' });
  };
  await selectZhipu(h);
  await waitFor(() => attempts(h).some((p) => p.phase === 'waiting_browser'));
  const frame = attempts(h).find((p) => p.phase === 'waiting_browser')!;
  assert.equal(frame.revision, 2, 'listing(rev 1) 之后第一帧 rev 2');
  assert.deepEqual(frame.browser, { message: 'Continue in your browser', url: 'https://example.com/auth', code: 'ABCD-1234' });
  assert.equal(frame.prompt, undefined, 'phase 段互斥：非 prompting 无 prompt 段');
  await waitFor(() => attempts(h).some((p) => p.phase === 'closed'));
  const settled = attempts(h).find((p) => p.phase === 'closed')!.settled as { outcome: string; message: string; tone: string };
  assert.equal(settled.outcome, 'authorized');
  assert.equal(settled.tone, 'success');
  assert.equal(settled.message, t('login.settled.authorized'), '成功只说「该凭据已写入」');
  const line = results(h).at(-1)!;
  assert.equal(line.text, t('login.settled.authorized'));
  assert.equal(line.outcome, 'success');
});

test('prompt 折成 prompting 帧；login-answer resolve 后 flow 继续（值恰好送达一次）', async () => {
  const h = makeHarness();
  const received: string[] = [];
  h.world.run = async (interaction) => {
    received.push(await interaction.prompt({ kind: 'text', message: 'Paste the redirect URL' }));
  };
  await selectZhipu(h);
  await waitFor(() => attempts(h).some((p) => p.phase === 'prompting'));
  const frame = attempts(h).find((p) => p.phase === 'prompting')!;
  assert.deepEqual(frame.prompt, { kind: 'text', message: 'Paste the redirect URL' }, 'prompt 段全量快照');
  assert.equal(frame.browser, undefined, 'phase 段互斥');
  assert.equal(h.world.auth.beginCalls[0]!.method, 'oauth', 'AuthorizationRequest.method 取行 method');
  assert.equal(h.world.auth.beginCalls[0]!.key, FLOW_KEY, 'AuthorizationRequest.key 取行身份');
  const revision = currentRevision(h);
  act(h, { type: 'login-answer', revision, value: 'http://localhost:53692/callback?code=x' });
  await waitFor(() => attempts(h).some((p) => p.phase === 'closed'));
  assert.deepEqual(received, ['http://localhost:53692/callback?code=x'], '值恰好 resolve 进 flow 一次');
  assert.equal(settledOf(h).outcome, 'authorized');
});

test('Esc 语义（prompting）：login-cancel 拒答 AuthorizationDeclinedError → 结算 cancelled、文案中性无错误色', async () => {
  const h = makeHarness();
  let flowSaw: unknown = null;
  h.world.run = async (interaction) => {
    try {
      await interaction.prompt({ kind: 'secret', message: 'Enter zhipu API key' });
      flowSaw = 'resolved';
    } catch (error) {
      flowSaw = error;
      throw error; // 真实 flow 不吞 decline —— 宿主据此折成 cancelled
    }
  };
  await selectZhipu(h);
  await waitFor(() => attempts(h).some((p) => p.phase === 'prompting'));
  act(h, { type: 'login-cancel', revision: currentRevision(h) });
  await waitFor(() => attempts(h).some((p) => p.phase === 'closed'));
  assert.ok(flowSaw instanceof AuthorizationDeclinedError, 'flow 收到的拒绝恰是 AuthorizationDeclinedError');
  const settled = attempts(h).find((p) => p.phase === 'closed')!.settled as { outcome: string; message: string; tone: string };
  assert.equal(settled.outcome, 'cancelled');
  assert.equal(settled.tone, 'neutral', '无错误色');
  assert.equal(settled.message, t('login.cancelled.plain'), '中性「已取消」，无错误词');
  const line = results(h).at(-1)!;
  assert.equal(line.outcome, undefined, 'command_result 中性（无 ✗ 前缀）');
});

test('stale revision 的动作整帧丢弃且不结算当前尝试', async () => {
  const h = makeHarness();
  const received: string[] = [];
  h.world.run = async (interaction) => {
    received.push(await interaction.prompt({ kind: 'secret', message: 'Enter zhipu API key' }));
  };
  await selectZhipu(h);
  await waitFor(() => attempts(h).some((p) => p.phase === 'prompting'));
  const revision = currentRevision(h);
  // 三个动作都带过期 revision：整帧丢弃 —— prompt 仍挂着、零结算、零新帧。
  act(h, { type: 'login-answer', revision: revision - 1, value: 'sk-stale-answer' });
  act(h, { type: 'login-cancel', revision: revision - 1 });
  act(h, { type: 'login-select', revision: revision - 1, rowId: ROW_ID });
  await flush();
  assert.equal(attempts(h).length, 2, '只有 listing + prompting 两帧：过期动作零新帧');
  assert.equal(received.length, 0, 'prompt 未被 resolve');
  assert.equal(attempts(h).filter((p) => p.phase === 'closed').length, 0, '不结算当前尝试');
  assert.equal(h.world.auth.beginCalls.length, 1, '过期 login-select 不再触发 begin');
  assert.equal(h.world.auth.cancelCalls.length, 0, '过期 login-cancel 不触达 seam');
  // 正确 revision 的动作照常生效（判据只拒过期的）。
  act(h, { type: 'login-answer', revision, value: 'sk-fresh-answer' });
  await waitFor(() => attempts(h).some((p) => p.phase === 'closed'));
  assert.deepEqual(received, ['sk-fresh-answer']);
});


test('in-flight 重入：cancel → 等 settled → 再 begin，同一 key 不出现两次结算呈现', async () => {
  const h = makeHarness();
  let releaseFirst!: () => void;
  const firstGate = new Promise<void>((resolve) => {
    releaseFirst = resolve;
  });
  h.world.run = (interaction, key) => {
    if (h.world.auth.beginCalls.length === 1) return firstGate; // 残留尝试挂起
    return interaction.prompt({ kind: 'text', message: 'Paste the redirect URL' }).then(() => undefined);
  };
  // 第一次进入：listing(rev 1) → select(rev 1) → 尝试在飞（零帧：notify/prompt 都没有）。
  await selectZhipu(h);
  assert.equal(h.world.auth.beginCalls.length, 1);
  // 第二次进入：重开 listing（rev 2）→ select 同一行 → 重入路径。
  act(h, { type: 'command-submit', line: '/login' });
  await flush();
  act(h, { type: 'login-select', revision: currentRevision(h), rowId: ROW_ID });
  await waitFor(() => h.world.auth.cancelCalls.includes(FLOW_KEY));
  releaseFirst(); // 残留尝试结算 → settled → quiesce 放行
  await waitFor(() => h.world.auth.beginCalls.length === 2);
  await waitFor(() => attempts(h).some((p) => p.phase === 'prompting'));
  act(h, { type: 'login-answer', revision: currentRevision(h), value: 'http://localhost:53692/cb' });
  await waitFor(() => attempts(h).some((p) => p.phase === 'closed'));
  await flush();
  // 断言：恰好一次取消、两次 begin、且同一 key 只有一次结算呈现。
  assert.equal(h.world.auth.cancelCalls.length, 1);
  assert.equal(h.world.auth.beginCalls.length, 2);
  const closed = attempts(h).filter((p) => p.phase === 'closed');
  assert.equal(closed.length, 1, '同一 key 不出现两次结算（残留尝试静默，只有新尝试的 closed 帧）');
  const settledLines = results(h).filter((r) => r.text === t('login.settled.authorized'));
  assert.equal(settledLines.length, 1, 'command_result 同样只有一行');
});

test('settled 迟迟不到：只报一行 warning，不做等待循环（不 resolve 的假 seam）', async () => {
  const h = makeHarness();
  h.world.run = () => new Promise<void>(() => {}); // 永不结算
  await selectZhipu(h);
  act(h, { type: 'command-submit', line: '/login' });
  await flush();
  act(h, { type: 'login-select', revision: currentRevision(h), rowId: ROW_ID });
  await waitFor(() => h.world.auth.beginCalls.length === 2);
  await sleep(80); // 给假循环留时间（若实现成循环，这里会长出更多 warning/begin）
  const warnings = h.logger.lines.filter((line) => line.includes('did not settle'));
  assert.equal(warnings.length, 1, '恰好一行 warning');
  assert.equal(h.world.auth.cancelCalls.length, 1, 'cancel 恰好一次');
  assert.equal(h.world.auth.beginCalls.length, 2, '没有反复 begin');
});


test('login-close 零状态变化：不触 seam、不结算、在飞尝试不受影响', async () => {
  const h = makeHarness();
  let release!: () => void;
  const gate = new Promise<void>((resolve) => {
    release = resolve;
  });
  h.world.run = () => gate;
  await selectZhipu(h);
  const framesBefore = h.pushed.length;
  const revisionBefore = currentRevision(h);
  act(h, { type: 'login-close', revision: revisionBefore });
  await flush();
  assert.equal(h.pushed.length, framesBefore, '零新帧');
  assert.equal(currentRevision(h), revisionBefore, 'revision 不动');
  assert.equal(h.world.auth.cancelCalls.length, 0, '在飞尝试不受影响');
  release();
  await waitFor(() => attempts(h).some((p) => p.phase === 'closed'));
});

test('W20 6 prompt.signal withdraws only the losing question: zero cancel/action, attempt survives to authorized', async () => {
  const h = makeHarness();
  const question = new AbortController();
  let release!: () => void;
  const winningArm = new Promise<void>((resolve) => { release = resolve; });
  let withdrawal: unknown;
  let answered = false;
  h.world.run = async (interaction, key) => {
    try {
      await interaction.prompt({ kind: 'text', message: 'Losing redirect arm', signal: question.signal });
      answered = true;
    } catch (error) {
      withdrawal = error;
    }
    // A withdrawn question loses a flow-local race. The other arm is still
    // alive; this is neither user decline nor whole-attempt cancellation.
    await winningArm;
    h.world.writeRecord(key);
  };
  await selectZhipu(h);
  await waitFor(() => attempts(h).some((frame) => frame.phase === 'prompting'));
  const framesBefore = h.pushed.length;
  const revisionBefore = currentRevision(h);
  const resultsBefore = results(h).length;
  question.abort();
  await waitFor(() => withdrawal !== undefined);
  assert.ok(withdrawal instanceof Error);
  assert.ok(!(withdrawal instanceof AuthorizationDeclinedError), 'real signal withdrawal is not user Esc');
  assert.equal(h.pushed.length, framesBefore, 'withdrawal produces no action/control/result');
  assert.equal(currentRevision(h), revisionBefore);
  assert.deepEqual(h.world.auth.cancelCalls, [], 'no seam cancel action');
  assert.equal(h.world.auth.beginCalls[0]!.signal!.aborted, false, 'whole attempt signal remains alive');
  assert.equal(h.bridge().loginBridge!.settled, false);
  assert.equal(results(h).length, resultsBefore, 'no attempt result added to the /login opening result');
  assert.equal(answered, false);

  release();
  await waitFor(() => attempts(h).some((frame) => frame.phase === 'closed'));
  assert.equal(settledOf(h).outcome, 'authorized', 'normal later terminal is still adopted');
  assert.equal(attempts(h).filter((frame) => frame.phase === 'closed').length, 1);
  assert.equal(results(h).length, resultsBefore + 1);
  assert.deepEqual(h.world.auth.cancelCalls, []);
});
