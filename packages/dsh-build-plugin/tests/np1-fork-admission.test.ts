/**
 * （clean-verify CV-..13）回归：busy 中 `/fork` 在
 * 「会话尚无已结束回合」时既不拒绝也不提交 —— 用户握着「✓ 正在创建并进入
 * 子分支…」假 toast 静默等待 3.5 分钟+，直到回合结束后补发 `/fork` 才切换。
 *
 * 根因（帧 + diag 证据钉死，非 cancel+whenIdle 挂起）：`transitionToFork`
 * 的同步拒绝（fork.no_boundary）被 `/fork` 命令层无条件结算的
 * `cmd.fork.creating` 成功文案在同一 tick 覆盖 —— 拒绝从此不可见；此时
 * **什么都没有在跑**（无 coordinator transition、无输入冻结、无排队等待），
 * diag 行 33-50 的 g2 全相位属于回合完成后的补发 `/fork`（其自身 toast 又被
 * generation guard 丢弃 = diag 行 34「command-submit dropped」）。
 *
 * 契约口径（Note「产品语义与入口」：没有 turn/end 时可见地拒绝，不以
 * source 当前任意末尾 seq 猜测边界； 错误呈现合同：失败可见不静默）：
 * 无 turn/end → **可见拒绝**（fork.no_boundary），且拒绝发生在同一次
 * 同步调用里 —— 不启动 transition、不冻结输入、不留下任何依赖后续事件唤醒
 * 的等待。本套件分三层钉住：
 *
 * 1. 宿主准入（admitForkBoundary）：无 turn/end 时同步推送可见拒绝；
 * 2. transitionToFork 拒绝路径：零 coordinator 启动、零冻结、微任务/定时器
 *    排空后零残留（不依赖无关事件唤醒）；
 * 3. 命令层两臂（registry handler + execute 拦截）：forkNow='rejected' 时
 *    结算面零反馈 —— 创建中文案决不可覆盖拒绝 toast（G-「executed 不
 *    带 outcome」同族）。
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';

// 本套件断言 zh 基线文案 —— 显式钉住 locale，不受宿主 LANG/LC_ALL 漂移影响。
import { setUiLocale, t } from '../src/i18n.js';
setUiLocale('zh');

import type { Context, Logger } from '@deepseek-ai/cordis';
import type { AgentHandle } from '@deepseek-ai/dsh-agent';

import { admitForkBoundary, transitionToFork } from '../src/index.js';
import type { RuntimeState } from '../src/index.js';
import { CommandBridge } from '../src/commands.js';
import type { CommandBridgeOptions, CommandRuntimeLike } from '../src/commands.js';
import { AgentTransitionCoordinator } from '../src/runtime/agent-transition.js';
import { SubmitLane } from '../src/runtime/submit-lane.js';
import { RESYNC_CONTROL_SEQ } from '../src/types.js';
import type { JsonValue, PluginConfig } from '../src/types.js';
import { adoptLegacyWindow, bindTestWindow, windowOf } from './helpers/window.js';

const FORK_NO_BOUNDARY = '首个回合结束后即可创建分支';
const FORK_CREATING = '正在创建并进入子分支…';

/** Session Log 事件 fixture（seq 连续；DSH `data` 形状按官方事件）。 */
function ev(seq: number, type: string, data: JsonValue) {
  return { seq, type, data };
}

/** 只读折面 fixture：公开面是 snapshotEvents()（Session.events 已移除）。 */
function sessionOf(events: ReturnType<typeof ev>[]) {
  return {
    header: { id: 'session-src' },
    id: 'session-src',
    seq: events.length,
    snapshotEvents: () => events,
  };
}

/** 全新会话首回合运行中（场景）：有 user/message + turn/start，
 * 无任何 turn/end —— 没有可用截点。 */
function busyFirstTurnSession() {
  return sessionOf([
    ev(0, 'session/created', { id: 'session-src' }),
    ev(1, 'user/message', { content: [{ type: 'text', text: '请写一篇600字的文章介绍冬天' }] }),
    ev(2, 'turn/start', { turn: 1 }),
    ev(3, 'assistant/message', { content: '（流式输出中…）' }),
    // 回合仍在运行：无 turn/end → 无可用截点（CV- 的日志形态）。
  ]);
}

/** 第 2 回合运行中（CV- 形态）：回合 1 已完成、回合 2 运行中。 */
function busySecondTurnSession() {
  return sessionOf([
    ev(0, 'user/message', { content: [{ type: 'text', text: '第一问' }] }),
    ev(1, 'turn/start', { turn: 1 }),
    ev(2, 'turn/end', { turn: 1, reason: { kind: 'completed' } }),
    ev(3, 'user/message', { content: [{ type: 'text', text: '第二问' }] }),
    ev(4, 'turn/start', { turn: 2 }),
    // turn 2 仍在进行：无 turn/end。
  ]);
}

interface CommandResultPush {
  seq: number;
  kind: string;
  payload: { text?: unknown; outcome?: unknown };
  control?: boolean;
}

interface Harness {
  state: RuntimeState;
  coordinator: AgentTransitionCoordinator<unknown, unknown>;
  commandResults: CommandResultPush[];
}

/** 最小 RuntimeState：native 面捕获 command_result 推送；coordinator 是真实
 * 生产类（generation 只能由真实 transition 推进 —— 拒绝路径必须零推进）。 */
function makeHarness(session: ReturnType<typeof sessionOf> | null): Harness {
  const commandResults: CommandResultPush[] = [];
  const coordinator = new AgentTransitionCoordinator<unknown, unknown>();
  const state = {
    disposed: false,
    inputStopped: false,
    session: session as unknown as RuntimeState['session'],
    handle: session === null ? null : ({ agent: { id: 'agent-1' } } as unknown as AgentHandle),
    sessions: session === null ? null : {},
    native: {
      pushEvents: (events: ReadonlyArray<CommandResultPush>) => {
        for (const event of events) commandResults.push(event);
      },
    },
    tuiReady: true,
    submitLane: new SubmitLane(),
    transitionCoordinator: coordinator,
    deliveredWindow: null,
    durableTurnLoadWatermark: 0,
  } as unknown as RuntimeState;
  adoptLegacyWindow(state);
  return { state, coordinator, commandResults };
}

function commandResultTexts(harness: Harness): string[] {
  return harness.commandResults
    .filter((event) => event.kind === 'command_result')
    .map((event) => event.payload?.text)
    .filter((text): text is string => typeof text === 'string');
}

function loggerStub(): Logger {
  return { info: () => {}, warn: () => {}, error: () => {}, debug: () => {} } as unknown as Logger;
}

const ctxStub = {} as Context;
const configStub = {} as PluginConfig;


test('NP-1 准入：首回合运行中（无 turn/end）同步推送 fork.no_boundary 可见拒绝', () => {
  const harness = makeHarness(busyFirstTurnSession());
  // 同一步内断言「同步性」：admitForkBoundary 返回前拒绝 toast 必须已推送，
  // 中间没有任何 await / 事件等待。
  const admission = admitForkBoundary(harness.state, undefined);
  assert.equal(admission, null, 'no turn/end → rejected');
  assert.equal(t('fork.no_boundary', undefined, 'en'), 'Cannot fork until a turn ends in this session.');
  assert.deepEqual(commandResultTexts(harness), [FORK_NO_BOUNDARY]);
  const rejection = harness.commandResults[0]!;
  assert.equal(rejection.kind, 'command_result');
  assert.equal(rejection.payload?.outcome, 'error', 'the rejection rides as an error toast');
  assert.equal(rejection.seq, RESYNC_CONTROL_SEQ);
});

test('NP-1 准入：回合 1 已完成、回合 2 运行中 → 同步准入最近的 turn/end（CV-A2-02 语义）', () => {
  const harness = makeHarness(busySecondTurnSession());
  const admission = admitForkBoundary(harness.state, undefined);
  assert.deepEqual(
    { boundary: admission?.boundary, turn: admission?.turns.at(-1)?.turn },
    { boundary: 2, turn: 1 },
    'busy /fork with an ended turn admits the last turn/end seq synchronously',
  );
  assert.deepEqual(commandResultTexts(harness), [], 'admission pushes no feedback');
});

test('NP-1 准入：显式 boundary（fork-apply/rewind）优先于折取；缺宿主面静默拒绝', () => {
  const harness = makeHarness(busySecondTurnSession());
  const admission = admitForkBoundary(harness.state, 2);
  assert.equal(admission?.boundary, 2, 'explicit picker boundary wins');

  // （外部， 合同：unknown seq 一律 fail closed）：显式 seq 不在
  // 当前权威日志折出的完成 turn/end 集合内 → 可见拒绝（不再「原样放行、靠
  // 下游数据层兜底」—— seam 的 INVALID_BOUNDARY 拒绝发生在
  // transition 深处，不可见且可能已冻结输入）。
  const stale = makeHarness(busySecondTurnSession());
  assert.equal(admitForkBoundary(stale.state, 99), null, 'an unknown seq is fail-closed rejected');
  assert.deepEqual(
    commandResultTexts(stale),
    ['fork 失败：所选回合边界已失效，请重新打开选择器再试'],
    'the stale-boundary rejection is visible',
  );
  assert.equal(stale.commandResults[0]!.payload?.outcome, 'error');

  // 日志前进后（picker 打开期间新回合完成），旧 boundary 仍是完成 turn/end
  // —— append-only 日志中它依旧在集合内，准入。
  const grown = makeHarness(sessionOf([
    ev(0, 'user/message', { content: [{ type: 'text', text: '第一问' }] }),
    ev(1, 'turn/start', { turn: 1 }),
    ev(2, 'turn/end', { turn: 1, reason: { kind: 'completed' } }),
  ]));
  assert.equal(admitForkBoundary(grown.state, 2)?.boundary, 2, 'append-only log keeps old boundaries valid');

  const detached = makeHarness(null);
  assert.equal(admitForkBoundary(detached.state, undefined), null, 'no host face → rejected');
  assert.deepEqual(commandResultTexts(detached), [], 'the degenerate no-handle arm stays silent (unchanged)');
});

// 1b. surface identity 重验证（exact active session + generation）

test('N-P1 准入：盖章 session id 必须等于 active session —— 异会话/缺章拒绝', () => {
  const harness = makeHarness(busySecondTurnSession());
  const ok = admitForkBoundary(harness.state, 2, {
    sessionId: 'session-src',
    generation: 0,
    projectionRevision: 4,
  });
  assert.equal(ok?.boundary, 2, 'exact active session + generation 0 stamp passes');

  const foreign = makeHarness(busySecondTurnSession());
  assert.equal(
    admitForkBoundary(foreign.state, 2, {
      sessionId: 'session-other',
      generation: 0,
      projectionRevision: 4,
    }),
    null,
    'a stamp from another session is rejected',
  );
  assert.deepEqual(commandResultTexts(foreign), ['fork 已拒绝：该确认来自过期会话状态，请在当前会话重试']);

  const anonymous = makeHarness(busySecondTurnSession());
  assert.equal(
    admitForkBoundary(anonymous.state, 2, {}),
    null,
    'a confirmation without any stamp is rejected (post-session_reset surfaces always stamp)',
  );
});

test('N-P1 准入：generation 盖章比对 deliveredWindow —— 缺章容忍仅限直启 generation 0 窗口', () => {
  // TS 发过 session_reset（deliveredWindow=1）：缺章/旧章/未来章都拒绝。
  const rebound = makeHarness(busySecondTurnSession());
  rebound.state.deliveredWindow = { sessionId: String(rebound.state.activeSessionId), instance: windowOf(rebound.state)!.instance, generation: 1 };
  assert.equal(admitForkBoundary(rebound.state, 2, { sessionId: 'session-src' }), null, 'missing stamp after a reset → stale');
  assert.equal(
    admitForkBoundary(rebound.state, 2, {
      sessionId: 'session-src',
      generation: 0,
      projectionRevision: 4,
    }),
    null,
    'pre-transition stamp after a reset → stale',
  );
  assert.deepEqual(commandResultTexts(rebound), ['fork 已拒绝：该确认来自过期会话状态，请在当前会话重试', 'fork 已拒绝：该确认来自过期会话状态，请在当前会话重试']);
  assert.equal(
    admitForkBoundary(rebound.state, 2, {
      sessionId: 'session-src',
      generation: 1,
      projectionRevision: 4,
    })?.boundary,
    2,
    'the current stamp passes',
  );

  // 直启窗口（从未发 session_reset，coordinator 仍在 generation 0）：无章
  // 放行（Rust 结构上无章可盖）；但 coordinator 已推进（≥1）而无章 → 拒绝。
  const directStart = makeHarness(busySecondTurnSession());
  assert.equal(
    admitForkBoundary(directStart.state, 2, {
      sessionId: 'session-src',
      projectionRevision: 4,
    })?.boundary,
    2,
    'unstamped is tolerated only in the never-reset generation-0 window',
  );
  const advanced = makeHarness(busySecondTurnSession());
  advanced.state.transitionCoordinator = { generation: 2 } as unknown as typeof advanced.state.transitionCoordinator;
  assert.equal(
    admitForkBoundary(advanced.state, 2, {
      sessionId: 'session-src',
      projectionRevision: 4,
    }),
    null,
  );

  // pre-dispose rollback 语义：coordinator 推进而未发 session_reset ——
  // Rust 的章停留在旧值，比对基准是 deliveredWindow 而非 coordinator。
  const rolledBack = makeHarness(busySecondTurnSession());
  rolledBack.state.deliveredWindow = { sessionId: String(rolledBack.state.activeSessionId), instance: windowOf(rolledBack.state)!.instance, generation: 1 };
  rolledBack.state.transitionCoordinator = { generation: 2 } as unknown as typeof rolledBack.state.transitionCoordinator;
  assert.equal(
    admitForkBoundary(rolledBack.state, 2, {
      sessionId: 'session-src',
      generation: 1,
      projectionRevision: 4,
    })?.boundary,
    2,
    'after a pre-dispose rollback the last-sent generation stays the comparison base',
  );
});

test('R3 projectionRevision 准入：缺章/越界拒绝，日志尾部推进时仍放行有效 boundary', () => {
  const behindBoundary = makeHarness(busySecondTurnSession());
  assert.equal(
    admitForkBoundary(behindBoundary.state, 2, {
      sessionId: 'session-src',
      generation: 0,
      projectionRevision: 1,
    }),
    null,
    'a projectionRevision older than the requested boundary is rejected',
  );
  assert.deepEqual(commandResultTexts(behindBoundary), ['无法分支：会话状态已变化，请重新打开再试']);

  const aheadOfLog = makeHarness(busySecondTurnSession());
  assert.equal(
    admitForkBoundary(aheadOfLog.state, 2, {
      sessionId: 'session-src',
      generation: 0,
      projectionRevision: 99,
    }),
    null,
    'a projectionRevision ahead of the durable Session Log is rejected',
  );
  assert.deepEqual(commandResultTexts(aheadOfLog), ['无法分支：会话状态已变化，请重新打开再试']);

  const missing = makeHarness(busySecondTurnSession());
  assert.equal(
    admitForkBoundary(missing.state, 2, {
      sessionId: 'session-src',
      generation: 0,
    }),
    null,
    'a legacy/malformed action without projectionRevision is fail-closed',
  );
  assert.deepEqual(commandResultTexts(missing), ['无法分支：会话状态已变化，请重新打开再试']);

  const advancedLog = makeHarness(busySecondTurnSession());
  const advanced = admitForkBoundary(advancedLog.state, 2, {
    sessionId: 'session-src',
    generation: 0,
    projectionRevision: 3,
  });
  assert.equal(advanced?.projectionRevision, 4);

  const current = makeHarness(busySecondTurnSession());
  const admission = admitForkBoundary(current.state, 2, {
    sessionId: 'session-src',
    generation: 0,
    projectionRevision: 4,
  });
  assert.equal(admission?.projectionRevision, 4);
});

test('N-P1 合并准入：transitionToFork 直接使用传入的预准入结果（forkNow 单次折日志，不再二次准入）', async () => {
  // 日志里没有任何完成 turn —— 若 transitionToFork 无视传入 admission 而
  // 二次准入，会当场拒绝（fork.no_boundary、零 transition）。传入预准入 =
  // transition 照常启动，证明折日志只发生在 forkNow 的那一次。
  const harness = makeHarness(busyFirstTurnSession());
  const { state, coordinator } = harness;
  bindTestWindow(state, {
    handle: {
      agent: { id: 'agent-1', cancel: () => {}, whenIdle: async () => {} },
      dispose: async () => {},
    } as unknown as AgentHandle,
  });
  state.sessions = { flush: async () => {} } as unknown as RuntimeState['sessions'];
  const admission = {
    boundary: 2,
    projectionRevision: 3,
    turns: [{ turn: 1, boundary: 2, label: 'x' }],
  };

  const pending = transitionToFork(ctxStub, configStub, state, loggerStub(), undefined, { admission });
  assert.equal(state.inputStopped, true, 'the transition froze input on the PASSED admission (no second fold)');
  assert.deepEqual(commandResultTexts(harness), ['正在切换到子会话…'], 'only the freeze toast — no admission rejection');
  assert.equal(coordinator.inProgress, true, 'the transition is running');

  // agents 服务缺失 → forkChild 相位失败 → pre-dispose rollback 恢复输入。
  await pending;
  assert.equal(coordinator.inProgress, false);
  assert.equal(state.inputStopped, false, 'rolled back to a usable input');
  assert.deepEqual(
    commandResultTexts(harness),
    ['正在切换到子会话…', '分支切换失败，已返回原会话'],
    'freeze + honest rollback feedback, still zero admission toasts',
  );
});

// 2. transitionToFork 拒绝路径：零 transition、零残留

test('NP-1 拒绝路径：同步可见拒绝后零 coordinator 启动、零冻结、事件排空零残留', async () => {
  const harness = makeHarness(busyFirstTurnSession());
  const { state, coordinator } = harness;

  // 同步调用（不 await）：拒绝必须发生在任何 await 之前 —— 提交动作所在的
  // 同一个 tick 就能看到错误 toast。
  const pending = transitionToFork(ctxStub, configStub, state, loggerStub(), undefined);
  assert.equal(coordinator.generation, 0, 'no transition generation bump');
  assert.equal(state.inputStopped, false, 'input is never frozen on the rejection path');
  assert.deepEqual(commandResultTexts(harness), [FORK_NO_BOUNDARY]);

  // 排空微任务与定时器（「无关事件唤醒」探测）：没有挂起的等待 ——
  // 任何后续事件都不应复活出 transition 或第二条反馈。
  await new Promise((resolve) => setImmediate(resolve));
  await new Promise((resolve) => setTimeout(resolve, 25));
  await pending;
  assert.equal(coordinator.generation, 0, 'still no transition after the event-loop drain');
  assert.equal(state.inputStopped, false, 'input still never frozen');
  assert.equal(coordinator.inProgress, false, 'no transition ever entered the coordinator');
  assert.deepEqual(commandResultTexts(harness), [FORK_NO_BOUNDARY], 'exactly one rejection toast, nothing else');
});


function fakeRuntime() {
  const registry = new Map<string, { name: string; handler: () => unknown }>();
  return {
    list() {
      return [...registry.values()];
    },
    register(def: { name: string; handler: () => unknown }) {
      registry.set(def.name, def);
      return () => registry.delete(def.name);
    },
    async execute(_a: unknown, line: string) {
      const def = registry.get(line.trim().split(' ')[0]!.slice(1));
      if (def === undefined) return undefined;
      return { commandId: 'cmd', result: await def.handler() };
    },
  } as unknown as CommandRuntimeLike;
}

function bridgeOptions(overrides?: Partial<CommandBridgeOptions>): CommandBridgeOptions {
  return {
    displayPickerEvent: () => ({ seq: 0, kind: 'display_picker', payload: {}, control: true }),
    statusPickerEvent: () => ({ seq: 0, kind: 'status_picker', payload: {}, control: true }),
    screenModeEvent: () => ({ seq: 0, kind: 'screen_mode', payload: {}, control: true }),
    expandEvent: () => ({ seq: 0, kind: 'expand', payload: {}, control: true }),
    rewindPickerEvent: () => ({ seq: RESYNC_CONTROL_SEQ, kind: 'rewind_picker', payload: {}, control: true }),
    modelPickerEvent: () => ({ seq: 0, kind: 'model_picker', payload: {}, control: true }),
    permissionPickerEvent: () => ({ seq: 0, kind: 'permission_picker', payload: {}, control: true }),
    ...overrides,
  };
}

test('NP-1 命令层 execute 拦截臂：forkNow=\'rejected\' → 零结算反馈（创建中文案不得覆盖拒绝）', async () => {
  const agent = { id: 'agent-1' } as never;
  for (const line of ['/fork', '/fork 换个思路继续'] as const) {
    const forkArgs: Array<string | undefined> = [];
    const pushed: CommandResultPush[] = [];
    const bridge = new CommandBridge(
      (event) => pushed.push(event as CommandResultPush),
      () => {},
      bridgeOptions({
        forkNow: (directive) => {
          forkArgs.push(directive);
          return 'rejected';
        },
      }),
    );
    const runtime = fakeRuntime();
    bridge.install({ commands: runtime, on: () => () => false }, agent);

    const outcome = await bridge.execute({ commands: runtime }, agent, line);
    assert.deepEqual(
      outcome,
      { kind: 'executed' },
      `${line}: no text/outcome on the settlement → the command-submit arm pushes nothing`,
    );
    assert.equal(forkArgs.length, 1, 'forkNow invoked exactly once');
    if (line === '/fork 换个思路继续') {
      assert.equal(forkArgs[0], '换个思路继续', 'the directive still rides forkNow');
    }
    assert.equal(
      pushed.filter((event) => event.kind === 'command_result').length,
      0,
      'the bridge itself pushes no feedback; the fork.no_boundary toast from the host stays visible',
    );
    assert.ok(
      !JSON.stringify(outcome).includes(FORK_CREATING),
      'the false-success creating copy must not exist anywhere on the rejection path',
    );
  }
});

test('NP-1 命令层 registry handler 臂：forkNow=\'rejected\' → 同一拒绝文案（error），无创建中假成功', async () => {
  const agent = { id: 'agent-1' } as never;
  const bridge = new CommandBridge(
    () => {},
    () => {},
    bridgeOptions({
      forkNow: () => 'rejected',
    }),
  );
  const runtime = fakeRuntime();
  bridge.install({ commands: runtime, on: () => () => false }, agent);

  // 直接走 registry handler（官方面；带 forkNow 时 execute 拦截臂
  // 先接，本臂是不可达兜底 —— 契约上仍必须诚实）。
  const direct = runtime as unknown as { execute(a: unknown, line: string): Promise<{ commandId: string; result: unknown }> };
  const result = await direct.execute(agent, '/fork');
  assert.deepEqual(result.result, { kind: 'error', text: FORK_NO_BOUNDARY });
});

test('NP-1 正面回归：forkNow=\'started\' 语义不变（创建中文案仍结算）', async () => {
  const agent = { id: 'agent-1' } as never;
  const bridge = new CommandBridge(
    () => {},
    () => {},
    bridgeOptions({
      forkNow: () => 'started',
    }),
  );
  const runtime = fakeRuntime();
  bridge.install({ commands: runtime, on: () => () => false }, agent);

  const outcome = await bridge.execute({ commands: runtime }, agent, '/fork');
  assert.deepEqual(outcome, { kind: 'executed', text: FORK_CREATING, outcome: 'success' });
});
