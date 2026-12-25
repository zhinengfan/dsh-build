/**
 * 审批归属 + 提问归属（busy-session-switch-supersede
 *
 * 合同钉位：
 * - 审批归属：切走后源回合冒出的审批保持 pending（零 'cancelled' resolve、
 *   零清空、表项可枚举）；切回（durable 重放天然重建审批卡）后 y/n 应答走
 *   原 resolver（waterfall promise 被 decide 兑现）。审批卡片**不重推**
 *   （发明重推通道 = 与 durable 重放重复，规格 §1 禁止）。
 * - 提问归属：切走不清空、绝不用空答案 Resolve；切回时以**同一 requestId**
 *   重推 `question` 控制事件（载荷与首推同形状）供 Rust 重建卡片；应答走
 *   原 resolver（不新建提问、不重发模型请求）。
 * - 进程重启语义：纯内存态 —— 待答表随进程消失、旧 requestId 应答打空、
 *   零持久化写入面。
 * - timed 语义回归：宿主计时继续走（signal abort → 原始 reason 透传），
 *   切走不清空 timed 表项、已 abort 的表项不重推。
 * - 路由 fail-closed：异会话 answer 按当前投影会话的桥执行 —— 打空、零
 *   settle、零副作用（同 key/requestId 撞号也不串账）。
 * - 回滚场景：切换失败回滚到 source 后，source 的审批/提问归属不受影响
 *   （表项原样、切回重推正常）；teardown 全量 clear 语义不回归（已钉，
 *   本文件守卫臂回归补当前会话 live 接线钉）。
 *
 * 时序合同（规格 §3）：本片阶段守卫仍拦「当前会话 pendingApprovals/
 * pendingQuestions > 0」时切换 —— 场景只能是「切走后源回合继续跑、跑
 * 到一半冒出审批/提问」；后台会话的挂起**不拦**切回（切回正是应答路径）。
 *
 * 驱动形态： switch-observe.test.ts 同族假宿主缝 + agent 级 waterfall
 * 监听直调（approval-question.test.ts 同款 listener 形状）。
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { Context } from '@deepseek-ai/cordis';
import type { Logger } from '@deepseek-ai/cordis';
import type { AgentHandle } from '@deepseek-ai/dsh-agent';
import { UserQuestionError, type AskUserQuestionRequest } from '@deepseek-ai/dsh-user-questions';
import { ToolCallId } from '@deepseek-ai/dsh-llm';

import { composeRuntimeCallbacks, handleAction, switchIntoSession } from '../src/index.js';
import { enterChat } from '../src/lifecycle.js';
import { unbindChatWindow } from '../src/runtime/live-entry.js';
import { teardown } from '../src/runtime/teardown.js';
import type { RuntimeState } from '../src/index.js';
import { liveTableOf, pendingConfirmationsOf } from '../src/runtime/state.js';
import { resumeGuardHint } from '../src/runtime/session-startup.js';
import { QuestionBridge } from '../src/questions.js';
import { setUiLocale } from '../src/i18n.js';
import { SubmitLane } from '../src/runtime/submit-lane.js';
import { SubmissionQueueProjection } from '../src/runtime/submission-queue.js';
import { AgentTransitionCoordinator } from '../src/runtime/agent-transition.js';
import type { NativeBinding, PresentationEvent, PluginConfig, TuiAction } from '../src/types.js';
import { testAgentModel, adoptLegacyWindow, bindTestWindow, windowOf } from './helpers/window.js';

setUiLocale('zh');

const flush = (): Promise<void> => new Promise((resolve) => setTimeout(resolve, 25));

interface FakeSession {
  id: string;
  header: { cwd: string; id: string };
  seq: number;
  events: Array<{ seq: number; type: string; data?: unknown }>;
  snapshotEvents(): Array<{ seq: number; type: string; data?: unknown }>;
  append(event: { type: string; data?: unknown }): void;
}

type AgentListener = (req: unknown, next: () => Promise<unknown>) => Promise<unknown>;

interface FakeAgent {
  model: AgentHandle['agent']['model'];
  id: string;
  status: string;
  session: FakeSession;
  ctx: { get(name: string): unknown; on(name: string, listener: AgentListener): () => boolean };
  /** agent 级桥监听表（ctx.on 登记；测试经 waterfall 缝直调）。 */
  listeners: Map<string, Set<AgentListener>>;
  followup(message: unknown): void;
  inject(): void;
  steer(message: unknown): void;
  cancel(cause?: unknown, opts?: unknown): void;
  whenIdle(): Promise<void>;
}

interface Harness {
  ctx: Context;
  config: PluginConfig;
  state: RuntimeState;
  logger: Logger;
  pushed: PresentationEvent[];
  resumeCalls: string[];
  disposedHandles: string[];
  cancelCounts: Map<string, number>;
  agents: Map<string, FakeAgent>;
  makeAgent(agentId: string, sessionId: string): FakeAgent;
  handleOf(agent: FakeAgent): AgentHandle;
  fire(name: string, ...args: unknown[]): void;
  /** 宿主 waterfall 直调缝：按 agent 取该通道的注册监听并以宿主形状调用。 */
  requestApproval(
    agent: FakeAgent,
    req: { callId?: string; toolName: string; signal?: AbortSignal },
  ): Promise<'allowed-once' | 'rejected' | 'cancelled' | 'unavailable'>;
  requestQuestion(
    agent: FakeAgent,
    req: {
      questions: AskUserQuestionRequest['questions'];
      signal?: AbortSignal;
      wait?: { callId: never; timed: boolean };
    },
  ): Promise<{ answers: Array<{ id: string; selected: string[] }> }>;
  questionEvents(): Array<PresentationEvent>;
}

function makeHarness(): Harness {
  const bus = new Map<string, Set<(...args: unknown[]) => void>>();
  const pushed: PresentationEvent[] = [];
  const resumeCalls: string[] = [];
  const disposedHandles: string[] = [];
  const cancelCounts = new Map<string, number>();
  const agents = new Map<string, FakeAgent>();

  const makeAgent = (agentId: string, sessionId: string): FakeAgent => {
    const session: FakeSession = {
      id: sessionId,
      header: { cwd: '/tmp/workspace', id: sessionId },
      seq: 1,
      events: [{ seq: 0, type: 'user/message' }],
      snapshotEvents: () => session.events,
      append: (event) => {
        session.events.push({ seq: session.seq, type: event.type, data: event.data });
        session.seq += 1;
      },
    };
    // agent 级监听表：桥的 install（agent.ctx.on）在这里登记，测试经
    // requestApproval/requestQuestion 以宿主 waterfall 形状直调。
    const agentListeners = new Map<string, Set<AgentListener>>();
    const agent: FakeAgent = {
      model: testAgentModel(),
      id: agentId,
      status: 'idle',
      session,
      listeners: agentListeners,
      ctx: {
        get: () => undefined,
        on: (name: string, listener: AgentListener): (() => boolean) => {
          const set = agentListeners.get(name) ?? new Set<AgentListener>();
          set.add(listener);
          agentListeners.set(name, set);
          return () => {
            set.delete(listener);
            return set.size === 0;
          };
        },
      },
      followup: () => {},
      inject: () => {},
      steer: () => {},
      cancel: () => {
        cancelCounts.set(agentId, (cancelCounts.get(agentId) ?? 0) + 1);
      },
      whenIdle: async () => {},
    };
    agents.set(sessionId, agent);
    return agent;
  };

  const handleOf = (agent: FakeAgent): AgentHandle =>
    ({
      agent,
      dispose: async () => {
        disposedHandles.push(String(agent.session.id));
      },
    }) as unknown as AgentHandle;

  makeAgent('agent-a', 'session-a');
  makeAgent('agent-b', 'session-b');

  const ctx = {
    get: (name: string): unknown => {
      if (name === 'agents') {
        return {
          resume: async (opts: { resumeSessionId: string }) => {
            const id = String(opts.resumeSessionId);
            resumeCalls.push(id);
            return handleOf(agents.get(id) ?? makeAgent(`agent-${id}`, id));
          },
          create: async () => {
            const n = resumeCalls.length + 100;
            return handleOf(makeAgent(`agent-created-${n}`, `session-created-${n}`));
          },
        };
      }
      if (name === 'sessionPersistence') {
        return {
          list: async () => [
            { header: { id: 'session-a', createdAt: 1, cwd: '/tmp/workspace' } },
            { header: { id: 'session-b', createdAt: 1, cwd: '/tmp/workspace' } },
          ],
        };
      }
      return undefined;
    },
    on: (name: string, listener: (...args: unknown[]) => void): (() => boolean) => {
      const set = bus.get(name) ?? new Set<(...args: unknown[]) => void>();
      set.add(listener);
      bus.set(name, set);
      return () => {
        set.delete(listener);
        return set.size === 0;
      };
    },
    settings: {
      register: () => ({ get: () => ({}), watch: () => () => {}, update: async () => {} }),
    },
  } as unknown as Context;

  const native: NativeBinding = {
    startTui: () => {},
    pushEvents: (batch) => pushed.push(...batch),
    dispose: () => {},
  };

  const sessions = {
    flush: async (_session: FakeSession) => {},
    get: () => undefined,
    list: () => [],
  };

  const state = {
    disposed: false,
    inputStopped: false,
    resyncRequested: false,
    sessions,
    session: null,
    handle: null,
    native,
    batcher: null,
    disposeListener: null,
    disposeVisibilityWatch: null,
    toolPresenter: null,
    approvalAnswerer: null,
    disposeApproval: null,
    questionBridge: null,
    disposeQuestions: null,
    commandBridge: null,
    disposeCommands: null,
    disposeQueueWatch: null,
    configStore: null,
    displayEffective: null,
    statusEffective: null,
    languageEffective: null,
    startupModeEffective: null,
    sessionStartupEffective: null,
    jobOutputThrottleEffective: null,
    settingsScope: 'session',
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
    lastSeq: -1,
    snapshotBuilder: null,
    disposeSnapshotTimer: null,
    workSurfaces: null,
    submitLane: new SubmitLane(),
    queueProjection: new SubmissionQueueProjection(),
    fileReferenceQuery: null,
    transitionCoordinator: new AgentTransitionCoordinator(),
    deliveredWindow: null,
    durableTurnLoadWatermark: 0,
  } as unknown as RuntimeState;
  adoptLegacyWindow(state);

  const fireApproval = (agent: FakeAgent, req: { callId?: string; toolName: string; signal?: AbortSignal }) => {
    const listener = [...(agent.listeners.get('approval/request') ?? [])].at(-1);
    assert.ok(listener, `approval answerer installed on ${agent.id}`);
    return listener(req, () => Promise.resolve('unavailable')) as Promise<
      'allowed-once' | 'rejected' | 'cancelled' | 'unavailable'
    >;
  };
  const fireQuestion = (
    agent: FakeAgent,
    req: {
      questions: AskUserQuestionRequest['questions'];
      signal?: AbortSignal;
      wait?: { callId: never; timed: boolean };
    },
  ) => {
    const listener = [...(agent.listeners.get('user-questions/request') ?? [])].at(-1);
    assert.ok(listener, `question bridge installed on ${agent.id}`);
    return listener(req, () =>
      Promise.reject(new Error('question bridge must own the request')),
    ) as Promise<{ answers: Array<{ id: string; selected: string[] }> }>;
  };

  return {
    ctx,
    config: { batchDelayMs: 1 } as unknown as PluginConfig,
    state,
    logger: { info: () => {}, warn: () => {}, error: () => {}, debug: () => {} } as unknown as Logger,
    pushed,
    resumeCalls,
    disposedHandles,
    cancelCounts,
    agents,
    makeAgent,
    handleOf,
    fire: (name: string, ...args: unknown[]): void => {
      for (const listener of [...(bus.get(name) ?? [])]) listener(...args);
    },
    requestApproval: fireApproval,
    requestQuestion: fireQuestion,
    questionEvents: () => pushed.filter((event) => event.kind === 'question'),
  };
}

/** Bind session-a as the starting window (same shape as the picker first entry). */
async function bindInitial(h: Harness): Promise<void> {
  h.state.callbacks = composeRuntimeCallbacks(h.ctx, h.config, h.state, h.logger);
  const ok = await enterChat(h.ctx, h.config, h.state, h.logger, h.handleOf(h.agents.get('session-a')!), true);
  assert.equal(ok, true, 'initial chat entry must succeed');
  await flush();
}

interface Tracked<T> {
  settled: boolean;
  value: T | null;
  error: unknown;
  promise: Promise<T>;
}

/** 追踪 settle 状态的 promise 包装（零 resolve / 诚实拒绝断言的探针）。 */
function tracked<T>(promise: Promise<T>): Tracked<T> {
  const t: Tracked<T> = { settled: false, value: null, error: null, promise };
  void promise.then(
    (value) => {
      t.settled = true;
      t.value = value;
    },
    (error) => {
      t.settled = true;
      t.error = error;
    },
  );
  return t;
}

// unbind 合同：挂起在场时切走零 clear 零 resolve（放开守卫后的行为预钉）

test('unbind 合同：挂起在场时切走零 clear 零 resolve（AC2 审批/提问两半的直接行为钉）', async () => {
  const h = makeHarness();
  await bindInitial(h);
  const agentA = h.agents.get('session-a')!;
  // A 当前窗口、挂起在场（放开守卫后「挂着切走」的真实形态）。
  const approval = tracked(h.requestApproval(agentA, { callId: 'c-x', toolName: 'bash' }));
  const question = tracked(h.requestQuestion(agentA, { questions: [{ id: 'q1', question: '继续吗？' }] }));
  await flush();
  assert.equal(approval.settled, false);
  assert.equal(question.settled, false);
  const entryA = liveTableOf(h.state).get('session-a')!;
  unbindChatWindow(h.state, entryA); // 切走 = 卸观察面；存活面（桥）零触碰
  await flush();
  assert.equal(approval.settled, false, '切走零 cancelled resolve（审批）');
  assert.equal(question.settled, false, '切走零空答案 resolve（提问）');
  assert.deepEqual(entryA.approvalAnswerer!.pendingKeys(), ['c-x'], '审批表项原样');
  assert.equal(entryA.questionBridge!.pendingCount(), 1, '提问表项原样');
});


test('AC2 审批半：切走后冒审批保持 pending（零 cancelled、可枚举），切回应答走原 resolver', async () => {
  const h = makeHarness();
  await bindInitial(h);
  const agentA = h.agents.get('session-a')!;
  // 时序合同：切换时源会话无 pending（守卫放行），切走后源回合冒审批。
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await flush();
  assert.equal((h.state.handle!.agent as unknown as FakeAgent).id, 'agent-b', '观察窗口已换到 B');

  // 宿主在后台会话冒出审批：durable 事实入日志 + runtime waterfall 挂起。
  agentA.session.append({
    type: 'approval/asked',
    data: { callId: 'c-bg-1', toolName: 'bash', reason: 'runs' },
  });
  const request = tracked(h.requestApproval(agentA, { callId: 'c-bg-1', toolName: 'bash' }));
  await flush();

  // 零 'cancelled' resolve：waterfall promise 原样挂着。
  assert.equal(request.settled, false, '后台审批绝不被静默应答');
  // 表项可枚举 + 按会话归属（待确认表读面）。
  const entryA = liveTableOf(h.state).get('session-a')!;
  assert.deepEqual(entryA.approvalAnswerer!.pendingKeys(), ['c-bg-1'], '零永久搁置（表项可枚举）');
  assert.deepEqual(pendingConfirmationsOf(h.state), [
    { sessionId: 'session-a', approvals: ['c-bg-1'], questions: [] },
  ]);
  // 后台会话的呈现不投屏（寻址与窗口门），且审批桥零重推通道。
  assert.equal(h.pushed.filter((event) => event.kind === 'approval_request').length, 0);

  // 切回：整卷重放天然重建审批卡（durable approval/asked 折 approval_request）。
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-a');
  await flush();
  const replay = h.pushed.filter((event) => event.kind === 'approval_request');
  assert.equal(replay.length, 1, '重放卷重建审批卡（durable，无重推通道）');

  // y/n 应答按当前投影会话的桥执行 —— 原 resolver 被兑现（模型侧收到应答）。
  handleAction(h.ctx, h.config, h.state, h.logger, { type: 'approve', approvalKey: 'c-bg-1' });
  await flush();
  assert.equal(request.settled, true, '原 waterfall promise 被 decide 兑现');
  assert.equal(request.value, 'allowed-once');
  assert.deepEqual(entryA.approvalAnswerer!.pendingKeys(), [], '应答后表项摘除');
  assert.deepEqual(pendingConfirmationsOf(h.state), [], '按会话待确认表同步清空');
});


test('AC2 提问半：切走零空答案 resolve 零 clear，切回同 requestId 重推，应答走原 resolver', async () => {
  const h = makeHarness();
  await bindInitial(h);
  const agentA = h.agents.get('session-a')!;
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await flush();

  const request = tracked(
    h.requestQuestion(agentA, {
      questions: [{ id: 'q1', question: '继续吗？', options: [{ label: '继续' }, { label: '取消' }] }],
    }),
  );
  await flush();

  // 零空答案 Resolve（legacy abort 语义不得被切走路径复活）+ 零 clear。
  assert.equal(request.settled, false, '后台提问绝不被空答案 Resolve');
  const bridgeA = liveTableOf(h.state).get('session-a')!.questionBridge!;
  assert.equal(bridgeA.pendingCount(), 1, '表项在账（零 clear）');
  const requestIds = bridgeA.pendingRequestIds();
  assert.equal(requestIds.length, 1);
  const requestId = requestIds[0]!;
  // 窗口门：后台首推不投屏。
  assert.equal(h.questionEvents().length, 0, '后台提问首推被窗口门挡住（不串台）');
  // 后台会话挂起不拦切回（守卫只看当前会话；切回正是应答路径）。
  assert.equal(resumeGuardHint(h.ctx, h.state), null, '后台挂起不拦切换');

  // 切回：以同一 requestId 重推 question 控制事件（载荷与首推同形状）。
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-a');
  await flush();
  const repushed = h.questionEvents();
  assert.equal(repushed.length, 1, '恰一次重推（首推被门挡、重放卷无 question）');
  assert.equal(
    (repushed[0]!.payload as { requestId?: string }).requestId,
    requestId,
    '同一 requestId（不新建提问）',
  );
  assert.deepEqual(
    (repushed[0]!.payload as { questions: unknown[] }).questions,
    [{ id: 'q1', question: '继续吗？', options: [{ label: '继续' }, { label: '取消' }] }],
    '载荷与首推同形状',
  );
  assert.equal(repushed[0]!.sessionId, 'session-a', '重推盖本会话呈现地址（S1 寻址）');
  assert.equal(repushed[0]!.control, true);
  // 重推不结算任何东西：promise 仍挂着、表项原样（不重发模型请求）。
  assert.equal(request.settled, false, '重推零 settle');
  assert.equal(bridgeA.pendingCount(), 1);

  // 应答走原 resolver：原 promise 身份被兑现（同一 waterfall 请求）。
  assert.equal(bridgeA.answer(requestId, [{ id: 'q1', selected: ['继续'] }]), true);
  assert.deepEqual(await request.promise, { answers: [{ id: 'q1', selected: ['继续'] }] });
  assert.equal(bridgeA.pendingCount(), 0, '应答后表项摘除');

  // 再切走切回：已 settle 的表项不重推（Rust 侧不残留死卡）。
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await flush();
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-a');
  await flush();
  assert.equal(h.questionEvents().length, 1, '已应答的提问不再重推');
});


test('进程重启语义：纯内存态 —— 新 state 待答表为空、旧 requestId 应答打空、零持久化面', async () => {
  // 进程内：桥产生挂起提问。
  const oldBridge = new QuestionBridge(() => {});
  const oldContext = new Context();
  oldBridge.install({ ctx: oldContext });
  const oldRequest = oldContext.waterfall(
    'user-questions/request',
    { questions: [{ id: 'q1', question: '继续吗？' }] },
    () => Promise.reject(new Error('question bridge must own the request')),
  );
  assert.equal(oldBridge.pendingCount(), 1);
  const oldRequestId = oldBridge.pendingRequestIds()[0]!;
  void oldRequest;

  // 「重启」：全新 RuntimeState（活会话表/桥全空）—— 提问随请求消失。
  const h = makeHarness();
  assert.deepEqual(
    pendingConfirmationsOf(h.state),
    [],
    '新进程按会话待确认表为空（不做持久化恢复）',
  );
  // 旧 requestId 应答打空（fail-closed 返回 false，零副作用）。
  const freshBridge = new QuestionBridge(() => {});
  assert.equal(freshBridge.pendingRequestIds().length, 0);
  assert.equal(freshBridge.answer(oldRequestId, [{ id: 'q1', selected: ['继续'] }]), false,
    '旧进程的 requestId 在新进程打空');
  // 零持久化写入面：桥的全部出流是 pushControl 回调（构造参数唯一外联），
  // configStore/settings 等写缝不在其签名内 —— 结构保证，此处行为复核
  // （旧桥即使 answer 也不触任何存储面）。
  let sinkCalls = 0;
  const countingBridge = new QuestionBridge(() => {
    sinkCalls += 1;
  });
  const countingContext = new Context();
  countingBridge.install({ ctx: countingContext });
  void countingContext.waterfall(
    'user-questions/request',
    { questions: [{ id: 'q2', question: '另一问' }] },
    () => Promise.reject(new Error('question bridge must own the request')),
  );
  assert.equal(sinkCalls, 1, '请求路径唯一出流是控制事件推送');
  assert.equal(countingBridge.answer(countingBridge.pendingRequestIds()[0]!, []), true);
  assert.equal(sinkCalls, 1, '应答路径零额外出流（无任何存储写调用）');
});


test('timed 语义回归：切走不清空 timed 表项，宿主到点 abort 原因透传，死表项不重推', async () => {
  const h = makeHarness();
  await bindInitial(h);
  const agentA = h.agents.get('session-a')!;
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await flush();

  const controller = new AbortController();
  const request = tracked(
    h.requestQuestion(agentA, {
      questions: [{ id: 'q1', question: '继续吗？' }],
      signal: controller.signal,
      wait: { callId: 'tc-1' as never, timed: true },
    }),
  );
  await flush();
  const bridgeA = liveTableOf(h.state).get('session-a')!.questionBridge!;
  assert.equal(bridgeA.pendingCount(), 1, '切走不清空 timed 表项（宿主计时继续走）');

  // 后台期间宿主计时到点：signal abort → 原始 reason 逐字透传（本片不拦不藏）。
  const reason = new UserQuestionError('ask timed out', 'ASK_TIMED_OUT');
  controller.abort(reason);
  await assert.rejects(request.promise, (error) => error === reason, '原始 reason 对象透传');
  assert.equal(bridgeA.pendingCount(), 0, 'abort 后表项摘除');

  // 切回：已 abort 的 timed 表项不重推（不复活死卡）。
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-a');
  await flush();
  assert.equal(h.questionEvents().length, 0, '死表项不重推');
});

// 路由失败时拒绝继续（fail-closed）。

test('路由 fail-closed：异会话 answer 打空零副作用；同 key 撞号只结算当前投影会话', async () => {
  const h = makeHarness();
  await bindInitial(h);
  const agentA = h.agents.get('session-a')!;
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await flush();
  const agentB = h.agents.get('session-b')!;

  // 后台 A：审批（key=c-shared）+ 提问。
  const approvalA = tracked(h.requestApproval(agentA, { callId: 'c-shared', toolName: 'bash' }));
  const questionA = tracked(h.requestQuestion(agentA, { questions: [{ id: 'q1', question: 'A 的问题' }] }));
  await flush();
  // 当前窗口 B：同 callId 的审批（requestId 进程唯一，A/B 的提问不可能撞号）。
  const approvalB = tracked(h.requestApproval(agentB, { callId: 'c-shared', toolName: 'bash' }));
  await flush();

  // stale UI 提交（异会话 answer）：approve 只命中当前投影会话 B 的表项。
  handleAction(h.ctx, h.config, h.state, h.logger, { type: 'approve', approvalKey: 'c-shared' });
  await flush();
  assert.equal(approvalB.settled, true, '当前会话的审批被正常结算');
  assert.equal(approvalB.value, 'allowed-once');
  assert.equal(approvalA.settled, false, '后台 A 的同 key 审批零 settle（归属不串账）');
  assert.equal(
    liveTableOf(h.state).get('session-a')!.approvalAnswerer!.pendingKeys().length,
    1,
    'A 的表项原样',
  );

  // 异会话 question-answer：A 的 requestId 在当前桥（B）打空 → false、零副作用。
  const requestIdA = liveTableOf(h.state).get('session-a')!.questionBridge!.pendingRequestIds()[0]!;
  handleAction(h.ctx, h.config, h.state, h.logger, {
    type: 'question-answer',
    requestId: requestIdA,
    answers: [{ id: 'q1', selected: ['继续'] }],
  });
  await flush();
  assert.equal(questionA.settled, false, '异会话 answer 不 settle 任何后台表项');
  assert.equal(
    liveTableOf(h.state).get('session-a')!.questionBridge!.pendingCount(),
    1,
    'A 的提问表项零副作用',
  );
});


test('回滚场景：切换失败回滚后 source 的审批/提问归属不受影响，再次切回重推正常', async () => {
  const h = makeHarness();
  await bindInitial(h);
  const agentA = h.agents.get('session-a')!;
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await flush();
  // 后台 A 冒审批 + 提问（切走后源回合跑到一半）。
  const approval = tracked(h.requestApproval(agentA, { callId: 'c-bg-1', toolName: 'bash' }));
  const question = tracked(h.requestQuestion(agentA, { questions: [{ id: 'q1', question: '继续吗？' }] }));
  await flush();
  const requestId = liveTableOf(h.state).get('session-a')!.questionBridge!.pendingRequestIds()[0]!;
  const entryBefore = liveTableOf(h.state).get('session-a');

  // 切 B→A 的目标重放失败（只拦 agent-a 的 session_reset）→ rollback 重绑 B。
  const goodPush = h.state.native!.pushEvents.bind(h.state.native);
  h.state.native = {
    startTui: () => {},
    pushEvents: (batch) => {
      if (
        batch.some(
          (event) =>
            event.kind === 'session_reset' &&
            (event.payload as { sessionId?: string }).sessionId === 'session-a',
        )
      ) {
        throw new Error('target delivery failed');
      }
      goodPush(batch);
    },
    dispose: () => {},
  } as NativeBinding;
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-a');
  await flush();
  const results = h.pushed
    .filter((event) => event.kind === 'command_result')
    .map((event) => (event.payload as { text?: string }).text ?? '');
  assert.ok(
    results.some((text) => /已回到原会话|returned to the original session/.test(text)),
    '切换已回滚',
  );
  assert.equal((h.state.handle!.agent as unknown as FakeAgent).id, 'agent-b', '回滚后仍在 B');

  // source（后台 A）的归属不受影响：表项原样、零 resolve、桥身份不变。
  assert.equal(approval.settled, false, '回滚不结算后台审批');
  assert.equal(question.settled, false, '回滚不结算后台提问');
  const entryAfter = liveTableOf(h.state).get('session-a');
  assert.equal(entryAfter, entryBefore, '活会话表条目身份不变（cleanupTarget no-op）');
  assert.deepEqual(entryAfter!.approvalAnswerer!.pendingKeys(), ['c-bg-1']);
  assert.deepEqual(entryAfter!.questionBridge!.pendingRequestIds(), [requestId]);

  // 恢复正常投递后再切：重推正常、原 resolver 可应答。
  h.state.native = {
    startTui: () => {},
    pushEvents: goodPush,
    dispose: () => {},
  } as NativeBinding;
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-a');
  await flush();
  assert.equal((h.state.handle!.agent as unknown as FakeAgent).id, 'agent-a', '切回 A');
  const repushed = h.questionEvents();
  assert.equal(repushed.length, 1, '回滚不影响重建契约：提问重推恰一次');
  assert.equal((repushed[0]!.payload as { requestId?: string }).requestId, requestId, '同一 requestId');
  handleAction(h.ctx, h.config, h.state, h.logger, { type: 'approve', approvalKey: 'c-bg-1' });
  await flush();
  assert.equal(approval.settled, true, '审批原 resolver 仍可兑现');
  assert.equal(approval.value, 'allowed-once');
});


test('守卫回归（S5b）：当前会话挂起审批/提问 → 守卫放行、切换照常，后台挂起归属与 teardown 结算语义不回归', async () => {
  const h = makeHarness();
  await bindInitial(h);
  const agentA = h.agents.get('session-a')!;

  // 审批挂起：不拦（忙态臂退役）——守卫 null、切换放行。
  const approval = tracked(h.requestApproval(agentA, { callId: 'c-1', toolName: 'bash' }));
  await flush();
  assert.equal(resumeGuardHint(h.ctx, h.state), null, 'pendingApprovals 不再拒绝（AC5）');
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await flush();
  assert.equal((h.state.handle!.agent as unknown as FakeAgent).id, 'agent-b', '挂起审批在场 → 切换放行（已在 B）');
  assert.equal(approval.settled, false, '切走零结算 —— 审批保持 pending（AC2 归属）');

  // 切回 A（重放重建审批卡）→ 原 resolver 兑现应答（归属合同：后台
  // 挂起在重新成为当前窗口时应答；异窗口 answer fail-closed 打空）。
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-a');
  await flush();
  assert.equal((h.state.handle!.agent as unknown as FakeAgent).id, 'agent-a', '挂起在场 → 切回照常');
  handleAction(h.ctx, h.config, h.state, h.logger, { type: 'approve', approvalKey: 'c-1' });
  await flush();
  assert.equal(approval.settled, true);
  assert.equal(approval.value, 'allowed-once');

  // 提问挂起：同样不拦；切走（B）再切回 A 触发 的重推（首推在 A 窗口、
  // 切走后挂起、切回重建卡片），应答链路照常。
  const question = tracked(h.requestQuestion(agentA, { questions: [{ id: 'q1', question: '继续吗？' }] }));
  await flush();
  assert.equal(resumeGuardHint(h.ctx, h.state), null, 'pendingQuestions 不再拒绝（AC5）');
  const bridgeAForId = liveTableOf(h.state).get('session-a')!.questionBridge!;
  const pendingRequestId = bridgeAForId.pendingRequestIds()[0]!;
  assert.ok(pendingRequestId !== undefined, '提问在待答表挂起');
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await flush();
  assert.equal(h.questionEvents().length, 1, '首推恰一次（切走零重推零结算）');
  const questionEventsWhileOnB = h.questionEvents().length;
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-a');
  await flush();
  assert.equal((h.state.handle!.agent as unknown as FakeAgent).id, 'agent-a', '切回 A');
  const repushed = h.questionEvents().slice(questionEventsWhileOnB);
  assert.equal(repushed.length, 1, '挂起提问切回重推恰一次（S4 契约不变）');
  assert.equal(
    (repushed[0]!.payload as { requestId?: string }).requestId,
    pendingRequestId,
    '同一 requestId（不新建提问）',
  );
  const bridgeA = liveTableOf(h.state).get('session-a')!.questionBridge!;
  assert.equal(bridgeA.answer(bridgeA.pendingRequestIds()[0]!, [{ id: 'q1', selected: ['继续'] }]), true);
  assert.deepEqual(await question.promise, { answers: [{ id: 'q1', selected: ['继续'] }] });
  const questionEventsAfterAnswer = h.questionEvents().length;
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await flush();
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-a');
  await flush();
  assert.equal(h.questionEvents().length, questionEventsAfterAnswer, '已应答提问不重推');

  // teardown 全量 clear 语义不回归（与「切走不结算」两条通路分钉）：A 切到
  // B 后在后台冒审批，统一 teardown —— cancelled 是进程退出的合法结算面。
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await flush();
  const approvalBg = tracked(h.requestApproval(agentA, { callId: 'c-2', toolName: 'bash' }));
  await flush();
  assert.equal(approvalBg.settled, false, '后台挂起（teardown 前零结算）');
  await teardown(h.state, { kind: 'disposed' }, h.logger);
  await flush();
  assert.equal(approvalBg.settled, true, 'teardown 全量 clear（合法结算面）');
  assert.equal(approvalBg.value, 'cancelled', 'teardown resolve cancelled（既有语义）');
});


test('重推幂等：repushPending 重复调用重发同一 requestId 原事件，登记零副作用', async () => {
  const pushed: PresentationEvent[] = [];
  const bridge = new QuestionBridge((event) => pushed.push(event));
  const context = new Context();
  bridge.install({ ctx: context });
  void context.waterfall(
    'user-questions/request',
    { questions: [{ id: 'q1', question: '继续吗？' }] },
    () => Promise.reject(new Error('question bridge must own the request')),
  );
  assert.equal(pushed.length, 1, '首推一次');
  assert.equal(bridge.repushPending(), 1);
  assert.equal(bridge.repushPending(), 1);
  assert.equal(pushed.length, 3, '首推 + 两次重推');
  const ids = new Set(
    pushed.map((event) => (event.payload as { requestId?: string }).requestId),
  );
  assert.equal(ids.size, 1, '全程同一 requestId');
  assert.deepEqual(
    (pushed[1]!.payload as { questions: unknown[] }).questions,
    (pushed[0]!.payload as { questions: unknown[] }).questions,
    '重推载荷与首推逐字段相同',
  );
  assert.equal(bridge.pendingCount(), 1, '重推零登记副作用（不新建、不结算）');
});


test('动作形状：approve/question-answer 走 handleAction 分段不被 unknown-action 吞掉', async () => {
  const h = makeHarness();
  await bindInitial(h);
  // 未知 key 的 approve：decide=false 落日志，不崩、不误吞为 unknown action。
  assert.doesNotThrow(() => {
    handleAction(h.ctx, h.config, h.state, h.logger, {
      type: 'approve',
      approvalKey: 'no-such-key',
    } as TuiAction);
  });
  assert.doesNotThrow(() => {
    handleAction(h.ctx, h.config, h.state, h.logger, {
      type: 'question-answer',
      requestId: 'q-no-such',
      answers: [],
    } as TuiAction);
  });
});

test('plan review switches back to its original request and rejects decisions from old windows', async () => {
  const h = makeHarness();
  await bindInitial(h);
  const agentA = h.agents.get('session-a')!;
  const callId = ToolCallId('exit-plan-fixture');
  const questions: AskUserQuestionRequest['questions'] = [{
    id: 'review',
    question: 'Approve?',
    detail: '# Plan\n\n**Details**',
    options: [{ label: 'Plan more' }, { label: 'Ship it' }],
    intent: { kind: 'plan-review', approve: 'Ship it', callId },
  }];
  const request = tracked(h.requestQuestion(agentA, { questions }));
  const first = h.questionEvents().at(-1)!;
  assert.deepEqual((first.payload as { questions: unknown }).questions, questions);
  const { requestId } = first.payload as { requestId: string };
  const originalWindow = h.state.deliveredWindow!;
  const approve = (window: typeof originalWindow, key = callId): void => {
    handleAction(h.ctx, h.config, h.state, h.logger, {
      ...window, type: 'plan-review-decision', value: 'approve', requestId, approvalKey: key,
    });
  };
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  assert.equal(h.state.deliveredWindow?.sessionId, 'session-b');
  approve(originalWindow);
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-a');
  const returnedWindow = h.state.deliveredWindow!;
  assert.notEqual(returnedWindow.generation, originalWindow.generation);
  assert.deepEqual(h.questionEvents().at(-1), first, 'same request and Markdown on return');

  approve(originalWindow);
  approve(returnedWindow, ToolCallId('different-call'));
  await flush();
  assert.equal(request.settled, false);
  handleAction(h.ctx, h.config, h.state, h.logger, {
    ...returnedWindow, type: 'plan-review-decision', value: 'continue', requestId,
    approvalKey: callId, text: 'Keep the original\nAdd a validation step.',
  });
  assert.deepEqual(await request.promise, {
    answers: [{ id: 'review', selected: ['Plan more'], custom: 'Keep the original\nAdd a validation step.' }],
  });
  approve(returnedWindow);
  assert.equal(h.pushed.filter(event => event.kind === 'plan_review_settled').length, 1);

  const closed = tracked(h.requestQuestion(agentA, { questions }));
  const closeId = (h.questionEvents().at(-1)!.payload as { requestId: string }).requestId;
  handleAction(h.ctx, h.config, h.state, h.logger, {
    ...returnedWindow, type: 'plan-review-decision', value: 'close', requestId: closeId, approvalKey: callId,
  });
  await assert.rejects(closed.promise, error =>
    error instanceof UserQuestionError && error.code === 'ASK_CANCELLED',
  );
  assert.equal(h.cancelCounts.get(agentA.id), undefined);

  const approved = tracked(h.requestQuestion(agentA, { questions }));
  const approvedId = (h.questionEvents().at(-1)!.payload as { requestId: string }).requestId;
  handleAction(h.ctx, h.config, h.state, h.logger, {
    ...returnedWindow, type: 'plan-review-decision', value: 'approve', requestId: approvedId, approvalKey: callId,
  });
  assert.deepEqual(await approved.promise, { answers: [{ id: 'review', selected: ['Ship it'] }] });
});
