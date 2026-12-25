/**
 * （`keepInbox:true`）：裸 Esc / Ctrl+C 取消模型回合时
 * 保留队列（Grok 语义：只取消当前回合，队首继续；单条删除由队列面板 `x`
 * 负责）。本套件钉住 TS 侧的「队首继续」闭合：
 *
 * 1. cancel 携带 `{ keepInbox: true }` —— 宿主不再静默清空用户排好的队列；
 * 2. 回合 settle（idle）后，滞留的队首经官方 seam 组合
 *    （全部摘下 → followup(head) 唤醒 driver → 余量按原序 inbox.append）重新
 *    派发 —— 宿主 cancel 保留 Inbox 但不会自行 re-kick（wakeRequested 仅
 *    maintenance/abort-wake 路径置位），队首继续由插件驱动；
 * 3. 派发有界：队列空 → 零动作；agent 已不在绑定面（切换/过渡）→ 零动作；
 *    followup 是尾追加 —— 全摘重装保证 [B,C] 不倒序成 [C,B]。
 * 4. ：settle 臂的每个出口都有
 *    稳定 diag 令牌 —— 队列空（队首已被取消回合领用/本就为空）= info 显式
 *    解释，其余守卫出口 = debug；全部零突变。时间轴据此可区分「合法
 *    零动作」与「守卫哑火」。
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';

import { setUiLocale } from '../src/i18n.js';
setUiLocale('zh');

import type { Context, Logger } from '@deepseek-ai/cordis';
import type { AgentHandle } from '@deepseek-ai/dsh-agent';

import { handleAction } from '../src/index.js';
import type { RuntimeState } from '../src/index.js';
import { SubmitLane } from '../src/runtime/submit-lane.js';
import { SubmissionQueueProjection } from '../src/runtime/submission-queue.js';
import { AgentTransitionCoordinator } from '../src/runtime/agent-transition.js';
import type { NativeBinding, TuiAction } from '../src/types.js';
import { adoptLegacyWindow, bindTestWindow, windowOf } from './helpers/window.js';

interface InboxStub {
  nextTurn: Array<Record<string, unknown>>;
  nextStep: Array<Record<string, unknown>>;
  removed: string[];
  appended: Array<[string, unknown]>;
  remove(id: string): boolean;
  append(target: string, message: unknown): void;
}

interface FakeAgent {
  id: string;
  status: string;
  inbox: InboxStub;
  cancelled: number;
  followups: unknown[];
  idleResolvers: Array<() => void>;
  cancel(_cause: unknown, _opts?: unknown): void;
  followup(message: unknown): void;
  whenIdle(): Promise<void>;
}

/** Capturing logger: diag-contract assertions read these arrays. */
function makeRecordingLogger(): Logger & { infoLines: string[]; debugLines: string[]; errorLines: string[] } {
  const infoLines: string[] = [];
  const debugLines: string[] = [];
  const errorLines: string[] = [];
  return {
    infoLines,
    debugLines,
    errorLines,
    info: (message: string) => infoLines.push(message),
    warn: () => {},
    debug: (message: string) => debugLines.push(message),
    error: (message: string) => errorLines.push(message),
  } as unknown as Logger & { infoLines: string[]; debugLines: string[]; errorLines: string[] };
}

function makeFakeAgent(inboxNextTurn: Array<Record<string, unknown>>): FakeAgent {
  const agent: FakeAgent = {
    id: 'agent-1',
    status: 'running',
    inbox: {
      nextTurn: inboxNextTurn,
      nextStep: [],
      removed: [],
      appended: [],
      remove(id: string) {
        this.removed.push(id);
        this.nextTurn = this.nextTurn.filter((message) => message['id'] !== id);
        return true;
      },
      append(target: string, message: unknown) {
        this.appended.push([target, message]);
        (this.nextTurn as unknown[]).push(message as Record<string, unknown>);
      },
    },
    cancelled: 0,
    followups: [],
    idleResolvers: [],
    cancel(_cause: unknown, _opts?: unknown) {
      this.cancelled += 1;
    },
    followup(message: unknown) {
      this.followups.push(message);
    },
    whenIdle() {
      return new Promise<void>((resolve) => {
        this.idleResolvers.push(resolve);
      });
    },
  };
  return agent;
}

function makeHarness(
  agent: FakeAgent,
  logger: Logger = makeRecordingLogger(),
): { state: RuntimeState; ctx: Context; config: Parameters<typeof handleAction>[1]; logger: Logger } {
  const state = {
    disposed: false,
    inputStopped: false,
    resyncRequested: false,
    sessions: {},
    session: { id: 'session-1', header: { id: 'session-1' }, seq: 3, snapshotEvents: () => [] },
    handle: { agent } as unknown as AgentHandle,
    native: {
      pushEvents: () => {},
    } as unknown as NativeBinding,
    tuiReady: true,
    lastSeq: 0,
    submitLane: new SubmitLane(),
    queueProjection: new SubmissionQueueProjection(),
    transitionCoordinator: new AgentTransitionCoordinator(),
    restartBusy: false,
    inputLockRequestId: null,
    deliveredWindow: null,
    durableTurnLoadWatermark: 0,
  } as unknown as RuntimeState;
  adoptLegacyWindow(state);
  const ctx = { get: () => undefined, on: () => () => false } as unknown as Context;
  const config = {} as Parameters<typeof handleAction>[1];
  return { state, ctx, config, logger };
}

function cancelAction(): TuiAction {
  return { type: 'cancel' } as TuiAction;
}

test('keepInbox：cancel 携带 keepInbox:true；settle 后队首经 followup 重派、余量按原序回装', async () => {
  const b = { id: 'msg-b', content: [] };
  const c = { id: 'msg-c', content: [] };
  const agent = makeFakeAgent([b, c]);
  const { state, ctx, config, logger } = makeHarness(agent);

  handleAction(ctx, config, state, logger, cancelAction());
  assert.equal(agent.cancelled, 1, 'agent.cancel ran once');
  // 派发被 whenIdle 门控：settle 前零动作。
  assert.equal(agent.followups.length, 0, 'no dispatch before whenIdle settles');
  assert.deepEqual(agent.inbox.removed, [], 'nothing removed before settle');

  // 回合 settle：keepInbox 续队在这里发生。
  agent.status = 'idle';
  for (const resolve of agent.idleResolvers.splice(0)) resolve();
  await new Promise((resolve) => setImmediate(resolve));

  assert.deepEqual(agent.inbox.removed, ['msg-b', 'msg-c'], 'both pending entries were lifted');
  assert.equal(agent.followups.length, 1, 'head re-dispatched via followup');
  assert.equal(agent.followups[0], b, 'the HEAD (B) continues first');
  assert.deepEqual(
    agent.inbox.appended.map(([target, message]) => [target, message]),
    [['next-turn', c]],
    'the remainder re-attaches in order (no [B,C] → [C,B] inversion)',
  );
  // diag contract：派发出口在 info 落稳定令牌，时间轴可 grep。
  assert.ok(
    (logger as ReturnType<typeof makeRecordingLogger>).infoLines.some((line) =>
      line.includes('cancel: queue head re-dispatched (keepInbox continuation)'),
    ),
    'the dispatch exit logs its stable info token',
  );
});

test('keepInbox：队列为空 → settle 后零动作（Esc 取消空队列不派发任何东西）', async () => {
  const agent = makeFakeAgent([]);
  const { state, ctx, config, logger } = makeHarness(agent);

  handleAction(ctx, config, state, logger, cancelAction());
  agent.status = 'idle';
  for (const resolve of agent.idleResolvers.splice(0)) resolve();
  await new Promise((resolve) => setImmediate(resolve));

  assert.equal(agent.followups.length, 0, 'nothing dispatched');
  assert.deepEqual(agent.inbox.removed, []);
});

test('keepInbox：settle 时 agent 已不在绑定面（会话切换）→ 零动作（条目属旧会话）', async () => {
  const b = { id: 'msg-b', content: [] };
  const agent = makeFakeAgent([b]);
  const { state, ctx, config, logger } = makeHarness(agent);

  handleAction(ctx, config, state, logger, cancelAction());
  // 模拟切换后旧 handle 被换掉。
  bindTestWindow(state, { handle: { agent: { id: 'agent-2' } } as unknown as AgentHandle });
  agent.status = 'idle';
  for (const resolve of agent.idleResolvers.splice(0)) resolve();
  await new Promise((resolve) => setImmediate(resolve));

  assert.equal(agent.followups.length, 0, 'no dispatch after an identity change');
  assert.deepEqual(agent.inbox.removed, []);
});

test('keepInbox：settle 时仍在过渡/冻结（transition 窗口）→ 零动作（quiesce 的 cancel 不派发）', async () => {
  const b = { id: 'msg-b', content: [] };
  const agent = makeFakeAgent([b]);
  const logger = makeRecordingLogger();
  const { state, ctx, config } = makeHarness(agent, logger);

  handleAction(ctx, config, state, logger, cancelAction());
  // 过渡窗口先到：freeze 在 settle 之前置位。
  state.inputStopped = true;
  agent.status = 'idle';
  for (const resolve of agent.idleResolvers.splice(0)) resolve();
  await new Promise((resolve) => setImmediate(resolve));

  assert.equal(agent.followups.length, 0, 'the transition quiesce path never dispatches');
  assert.deepEqual(agent.inbox.removed, []);
});

// settle 臂零动作必须有痕

test('D-F1：settle 时队列已空（队首被取消回合领用）→ info 显式解释 + 零突变', async () => {
  // GE-D 场景重演：宿主自然续队已把队首领用进被取消的回合，settle 时
  // nextTurn 为空 —— keepInbox 的合法零动作，但 diag 必须留下可判因的痕迹。
  const agent = makeFakeAgent([]);
  const logger = makeRecordingLogger();
  const { state, ctx, config } = makeHarness(agent, logger);

  handleAction(ctx, config, state, logger, cancelAction());
  agent.status = 'idle';
  for (const resolve of agent.idleResolvers.splice(0)) resolve();
  await new Promise((resolve) => setImmediate(resolve));

  assert.equal(agent.followups.length, 0, 'nothing dispatched — the queue is empty');
  assert.deepEqual(agent.inbox.removed, [], 'zero inbox mutations');
  assert.ok(
    logger.infoLines.some((line) => line.includes('queue empty at settle')),
    'the empty-queue exit logs its explicit info token (distinguishes legal zero-action from a wedged guard)',
  );
});

test('D-F1：守卫矩阵每个出口都落稳定 diag 令牌且零突变', async () => {
  const exits: Array<{
    name: string;
    token: string;
    arm: (state: RuntimeState, agent: FakeAgent) => void;
  }> = [
    {
      name: 'disposed',
      token: 'skipped (disposed or input frozen)',
      arm: (state) => {
        state.disposed = true;
      },
    },
    {
      name: 'inputStopped',
      token: 'skipped (disposed or input frozen)',
      arm: (state) => {
        state.inputStopped = true;
      },
    },
    {
      name: 'transition inProgress',
      token: 'skipped (session transition owns the settle)',
      arm: (state) => {
        (state.transitionCoordinator as unknown as { running: boolean }).running = true;
      },
    },
    {
      name: 'restartBusy',
      token: 'skipped (session transition owns the settle)',
      arm: (state) => {
        state.restartBusy = true;
      },
    },
    {
      name: 'identity drift',
      token: 'skipped (session switched',
      arm: (state) => {
        bindTestWindow(state, { handle: { agent: { id: 'agent-2' } } as unknown as AgentHandle });
      },
    },
    {
      name: 'not idle',
      token: 'skipped (new work started — natural queue continuation)',
      arm: (_state, agent) => {
        // status 保持 'running'：新工作已启动，自然续队。
      },
    },
  ];

  for (const exit of exits) {
    const b = { id: `msg-${exit.name}`, content: [] };
    const agent = makeFakeAgent([b]);
    const logger = makeRecordingLogger();
    const { state, ctx, config } = makeHarness(agent, logger);

    handleAction(ctx, config, state, logger, cancelAction());
    exit.arm(state, agent);
    if (exit.name !== 'not idle') agent.status = 'idle';
    for (const resolve of agent.idleResolvers.splice(0)) resolve();
    await new Promise((resolve) => setImmediate(resolve));

    assert.equal(agent.followups.length, 0, `[${exit.name}] zero dispatch`);
    assert.deepEqual(agent.inbox.removed, [], `[${exit.name}] zero inbox mutations`);
    const allLines = [...logger.debugLines, ...logger.infoLines];
    assert.ok(
      allLines.some((line) => line.includes('cancel continuation:') && line.includes(exit.token)),
      `[${exit.name}] the exit logs its stable diag token`,
    );
  }
});
