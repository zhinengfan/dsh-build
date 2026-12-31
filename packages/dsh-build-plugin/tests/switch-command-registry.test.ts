/**
 * （缝隙 1 的）：宿主形状的进程级命令注册表下的切换。
 *
 * 背景（l18-s1-s4-verification）：宿主 `dsh-commands` registry 是
 * **进程级单例**，同名命令至多一份 live 注册，重复注册抛错（NamedEntries
 * duplicateError）。 +（e800c08）的保活让源会话的 CommandBridge
 * 注册切走后继续存活，冷目标 `enterChat` 再 install 时抛
 * `command "exit" is already registered` → 每次进程内切换整场回滚 ——
 * 而当时全部单测 916/916 全绿，因为所有假宿主的 `ctx.get('commands')`
 * 恒 undefined，命令桥从未被安装过。修复在 f881670（unbind 拆注册、
 * enterChat 每次 bind 重装、幂等）。
 *
 * 本文件把 探针 / 收编为正式测试：假宿主带**按宿主真实规则
 * 拒绝重名注册**的 commands registry，断言冷目标切换提交成功。钉子
 * 在未修版（unbind 不拆注册）下必须变红。
 *
 * 驱动形态：switch-observe.test.ts 同族假宿主缝 + commands registry。
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { Context, Logger } from '@deepseek-ai/cordis';
import type { AgentHandle } from '@deepseek-ai/dsh-agent';

import { composeRuntimeCallbacks, switchIntoSession } from '../src/index.js';
import { enterChat } from '../src/lifecycle.js';
import { disposeChatBindings, disposeChatWindowForSwitch, unbindChatWindow } from '../src/runtime/live-entry.js';
import type { RuntimeState } from '../src/index.js';
import { liveTableOf } from '../src/runtime/state.js';
import type { LiveSessionEntry } from '../src/runtime/state.js';
import { sessionWatermark } from '../src/runtime/state.js';
import { setUiLocale, t } from '../src/i18n.js';
import { AgentTransitionCoordinator } from '../src/runtime/agent-transition.js';
import type { NativeBinding, PresentationEvent, PluginConfig } from '../src/types.js';
import { testAgentModel, adoptLegacyWindow, bindTestWindow, windowOf } from './helpers/window.js';

setUiLocale('zh');

const flush = (): Promise<void> => new Promise((resolve) => setTimeout(resolve, 25));

interface Tracked<T> {
  settled: boolean;
  value: T | null;
  error: unknown;
}

/** Track whether a bridge promise settled, without importing a timer. */
function tracked<T>(promise: Promise<T>): Tracked<T> {
  const state: Tracked<T> = { settled: false, value: null, error: null };
  void promise.then(
    (value) => { state.settled = true; state.value = value; },
    (error) => { state.settled = true; state.error = error; },
  );
  return state;
}

interface FakeSession {
  id: string;
  header: { cwd: string; id: string };
  seq: number;
  events: Array<{ seq: number; type: string; data?: unknown }>;
  snapshotEvents(): Array<{ seq: number; type: string; data?: unknown }>;
  append(event: { type: string }): void;
}

interface FakeAgent {
  model: AgentHandle['agent']['model'];
  id: string;
  status: string;
  session: FakeSession;
  ctx: { get(name: string): unknown; on(name: string, listener: AgentListener): () => boolean };
  /** Agent-scoped bridge listeners (`approval/request`, `user-questions/request`). */
  listeners: Map<string, Set<AgentListener>>;
  followup(message: unknown): void;
  inject(): void;
  steer(message: unknown): void;
  cancel(cause?: unknown, opts?: unknown): void;
  whenIdle(): Promise<void>;
}

type AgentListener = (req: unknown, next: () => Promise<unknown>) => Promise<unknown>;

interface Harness {
  ctx: Context;
  config: PluginConfig;
  state: RuntimeState;
  logger: Logger;
  pushed: PresentationEvent[];
  errors: string[];
  resumeCalls: string[];
  disposedHandles: string[];
  cancelCounts: Map<string, number>;
  agents: Map<string, FakeAgent>;
  handleOf(agent: FakeAgent): AgentHandle;
  commandNames(): string[];
  armRegisterThrow(name: string, cause?: unknown): void;
  armDisposeThrow(name: string): void;
  armDisposeThrowOnRegisterFailure(name: string): void;
  armRefreshThrow(): void;
  armWatchDisposeThrowOnRefresh(): void;
  busCount(name: string): number;
  fire(name: string, ...args: unknown[]): void;
  requestApproval(agent: FakeAgent, req: { callId?: string; toolName: string }): Promise<unknown>;
  requestQuestion(agent: FakeAgent, req: { questions?: Array<{ id: string; question: string }> }): Promise<unknown>;
}

/**
 * `duplicateRefusing: true` 即宿主 `dsh-commands` 的真实规则：同名命令
 * 至多一份 live 注册，重复注册抛 NamedEntries duplicateError（错误文案
 * 按终端诊断输出构造）。
 */
function makeHarness(opts: { duplicateRefusing: boolean }): Harness {
  const bus = new Map<string, Set<(...args: unknown[]) => void>>();
  const pushed: PresentationEvent[] = [];
  const errors: string[] = [];
  const resumeCalls: string[] = [];
  const disposedHandles: string[] = [];
  const cancelCounts = new Map<string, number>();
  const agents = new Map<string, FakeAgent>();
  const commandNamesRegistered = new Set<string>();
  let armedRegisterThrow: string | null = null;
  let armedRegisterCause: unknown;
  let armedDisposeThrow: string | null = null;
  let armedDisposeThrowOnRegisterFailure: string | null = null;
  let refreshThrowOnce = false;
  let watchDisposeThrowOnRefresh = false;
  let watchDisposeThrowOnce = false;

  const commandsRegistry = {
    register: (cmd: { name: string }): (() => void) => {
      if (armedRegisterThrow !== null && armedRegisterThrow === cmd.name) {
        armedRegisterThrow = null;
        const error = new Error(`injected mid-install failure at ${cmd.name}`);
        if (armedRegisterCause !== undefined) (error as Error & { cause?: unknown }).cause = armedRegisterCause;
        armedRegisterCause = undefined;
        if (armedDisposeThrowOnRegisterFailure !== null) {
          armedDisposeThrow = armedDisposeThrowOnRegisterFailure;
          armedDisposeThrowOnRegisterFailure = null;
        }
        throw error;
      }
      if (opts.duplicateRefusing && commandNamesRegistered.has(cmd.name)) {
        throw new Error(
          `command "${cmd.name}" is already registered (for a per-agent variant, mount a command-injected plugin under that agent's \`agent.ctx\`)`,
        );
      }
      commandNamesRegistered.add(cmd.name);
      return () => {
        if (armedDisposeThrow === cmd.name) {
          armedDisposeThrow = null;
          throw new Error(`undo boom on ${cmd.name}`);
        }
        commandNamesRegistered.delete(cmd.name);
      };
    },
    list: (_agent?: unknown): Array<{ name: string; description: string }> => {
      if (refreshThrowOnce) {
        refreshThrowOnce = false;
        if (watchDisposeThrowOnRefresh) {
          watchDisposeThrowOnRefresh = false;
          watchDisposeThrowOnce = true;
        }
        throw new Error('list boom');
      }
      return [...commandNamesRegistered].map((name) => ({ name, description: '' }));
    },
  };

  const makeAgent = (agentId: string, sessionId: string): FakeAgent => {
    const session: FakeSession = {
      id: sessionId,
      header: { cwd: '/tmp/workspace', id: sessionId },
      seq: 1,
      events: [{ seq: 0, type: 'user/message' }],
      snapshotEvents: () => session.events,
      append: (event) => {
        session.events.push({ seq: session.seq, type: event.type });
        session.seq += 1;
      },
    };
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
      if (name === 'commands') return commandsRegistry;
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
        if (name === 'commands/change' && watchDisposeThrowOnce) {
          watchDisposeThrowOnce = false;
          throw new Error('watch undo boom');
        }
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
    fileReferenceQuery: null,
    transitionCoordinator: new AgentTransitionCoordinator(),
    deliveredWindow: null,
    durableTurnLoadWatermark: 0,
  } as unknown as RuntimeState;
  adoptLegacyWindow(state);

  const fire = (name: string, ...args: unknown[]): void => {
    for (const listener of [...(bus.get(name) ?? [])]) listener(...args);
  };
  const fireApproval = (
    agent: FakeAgent,
    req: { callId?: string; toolName: string },
  ): Promise<unknown> => {
    const listener = [...(agent.listeners.get('approval/request') ?? [])].at(-1);
    assert.ok(listener, `approval answerer installed on ${agent.id}`);
    return listener({ ...req, agent }, () => Promise.resolve('unavailable'));
  };
  const fireQuestion = (
    agent: FakeAgent,
    req: { questions?: Array<{ id: string; question: string }> },
  ): Promise<unknown> => {
    const listener = [...(agent.listeners.get('user-questions/request') ?? [])].at(-1);
    assert.ok(listener, `question bridge installed on ${agent.id}`);
    return listener({ ...req, agent }, () => Promise.reject(new Error('question bridge must own the request')));
  };

  return {
    ctx,
    config: { batchDelayMs: 1 } as unknown as PluginConfig,
    state,
    logger: {
      info: () => {},
      warn: () => {},
      error: (msg: string) => errors.push(String(msg)),
      debug: () => {},
    } as unknown as Logger,
    pushed,
    errors,
    resumeCalls,
    disposedHandles,
    cancelCounts,
    agents,
    handleOf,
    commandNames: () => [...commandNamesRegistered],
    armRegisterThrow: (name: string, cause?: unknown) => {
      armedRegisterThrow = name;
      armedRegisterCause = cause;
    },
    armDisposeThrow: (name: string) => { armedDisposeThrow = name; },
    armDisposeThrowOnRegisterFailure: (name: string) => { armedDisposeThrowOnRegisterFailure = name; },
    armRefreshThrow: () => { refreshThrowOnce = true; },
    armWatchDisposeThrowOnRefresh: () => { watchDisposeThrowOnRefresh = true; },
    busCount: (name: string) => bus.get(name)?.size ?? 0,
    fire,
    requestApproval: fireApproval,
    requestQuestion: fireQuestion,
  };
}

async function bindInitial(h: Harness): Promise<void> {
  h.state.callbacks = composeRuntimeCallbacks(h.ctx, h.config, h.state, h.logger);
  const ok = await enterChat(h.ctx, h.config, h.state, h.logger, h.handleOf(h.agents.get('session-a')!), true);
  assert.equal(ok, true, 'initial chat entry must succeed');
  await flush();
}


test('P1a 宿主形状命令注册表（重名即抛）下冷目标切换提交成功，注册随 bind 重装恰一份', async () => {
  const h = makeHarness({ duplicateRefusing: true });
  await bindInitial(h);
  assert.ok(h.commandNames().includes('exit'), '首绑时命令已注册');
  assert.equal(h.commandNames().filter((name) => name === 'exit').length, 1, '注册表里 exit 恰一份');

  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await flush();

  // 提交（不回滚）：当前会话已是冷目标，走了一次 agents.resume。
  assert.equal(h.state.session?.id, 'session-b', '冷目标切换必须提交（e800c08 回归在此变红：整场回滚弹回源会话）');
  assert.ok(h.resumeCalls.includes('session-b'), '冷目标恰走一次 agents.resume');
  assert.equal(
    h.errors.some((msg) => msg.includes('rolled back') || msg.includes('already registered')),
    false,
    `诊断里不得出现重名注册回滚（实际：${JSON.stringify(h.errors)}）`,
  );
  assert.ok(
    h.pushed.some(
      (e) =>
        e.kind === 'command_result' &&
        // enterChat 的 recomputeSettings 会按 settings 现算 locale（测试假
        // 宿主无 language 配置 → 英文文案），断言双语兼容（已知坑）。
        /已切换到会话 session-b|Switched to session session-b/.test(
          (e.payload as { text?: string }).text ?? '',
        ),
    ),
    '成功 toast 已推给用户',
  );
  // 注册随 bind 重装的不变量：新窗口的注册恰一份 live（unbind 拆 + 重装，
  // 不重不漏 —— 进程级单例下同名命令永远至多一份）。
  assert.equal(h.commandNames().filter((name) => name === 'exit').length, 1, '切换后 exit 恰一份 live 注册');
  assert.ok(h.commandNames().length > 0, '注册随新 bind 重装（不是空的）');
});


test('P1b 对照组：容忍重名的 registry 下同一切换提交（证明重名规则是唯一判别因子）', async () => {
  const h = makeHarness({ duplicateRefusing: false });
  await bindInitial(h);
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await flush();
  assert.equal(h.state.session?.id, 'session-b', '切换提交');
  assert.ok(h.resumeCalls.includes('session-b'), '冷目标走了 agents.resume');
});


test('a refused or superseded first bind unwinds only the entry it created', async () => {
  for (const reason of ['degraded', 'superseded']) {
    const h = makeHarness({ duplicateRefusing: true });
    h.state.callbacks = composeRuntimeCallbacks(h.ctx, h.config, h.state, h.logger);
    if (reason === 'degraded') h.state.native = null;
    const handle = h.handleOf(h.agents.get('session-a')!);
    const binding = enterChat(h.ctx, h.config, h.state, h.logger, handle, false);
    const entry = windowOf(h.state)!;
    assert.ok(entry.disposeSnapshotTimer);
    if (reason === 'superseded') h.state.activeSessionId = 'session-b';
    assert.equal(await binding, false);
    assert.equal(liveTableOf(h.state).has('session-a'), false);
    assert.equal(h.state.activeSessionId, reason === 'superseded' ? 'session-b' : null);
    assert.equal(entry.disposeSnapshotTimer, null);
    assert.equal(entry.disposeApproval, null);
    assert.equal(entry.disposeQuestions, null);
    assert.equal(entry.disposeListener, null);
    assert.deepEqual(h.commandNames(), []);
  }
});

test('view cleanup exceptions are returned after removing either kind of window', async () => {
  for (const dispose of [disposeChatBindings, disposeChatWindowForSwitch]) {
    const h = makeHarness({ duplicateRefusing: true });
    await bindInitial(h);
    h.state.resumeFrameRead = new AbortController();
    h.state.resumeFrameRead.abort = () => { throw new Error('abort failed'); };
    const failures = dispose(h.state);
    assert.ok(failures.some(message => message.includes('resumeFrameRead.abort: abort failed')));
    assert.equal(h.state.activeSessionId, null);
    assert.equal(liveTableOf(h.state).size, 0);
  }
});

test('a releasing session stays unavailable after leaving the live table, including during source flush', async () => {
  for (const phase of ['registered', 'unregistered', 'during flush']) {
    const h = makeHarness({ duplicateRefusing: true });
    await bindInitial(h);
    const target = h.handleOf(h.agents.get('session-b')!);
    const release = () => { h.state.releases = new Map([[target, Promise.resolve()]]); };
    if (phase === 'registered') h.state.sessions!.get = () => target.agent.session;
    if (phase === 'during flush') h.state.sessions!.flush = async () => { release(); return true; };
    else release();
    assert.equal(await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b'), undefined);
    assert.deepEqual(h.resumeCalls, []);
    assert.equal(h.state.activeSessionId, 'session-a');
    assert.equal(h.state.inputStopped, false);
    assert.ok(h.pushed.some(e => e.kind === 'command_result'
      && (e.payload as { text?: string }).text === t('resume.releasing', { id: 'session-b' })), phase);
  }
});

for (const stopSource of [false, true]) test('a stop during source flush prevents live rebind, including rollback: ' + stopSource, async () => {
  const h = makeHarness({ duplicateRefusing: true });
  await bindInitial(h);
  const target = windowOf(h.state)!;
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  const source = windowOf(h.state)!;
  assert.equal(source.sessionId, 'session-b');
  h.pushed.length = 0;
  h.state.sessions!.flush = async () => {
    h.state.releases = new Map([[target.handle, Promise.resolve()]]);
    if (stopSource) h.state.releases.set(source.handle, Promise.resolve());
    return true;
  };
  const result = await switchIntoSession(h.ctx, h.config, h.state, h.logger, target.sessionId);
  assert.equal(result, undefined);
  assert.equal(target.disposeCommands, null);
  assert.equal(h.resumeCalls.includes(target.sessionId), false);
  assert.equal(h.state.activeSessionId, stopSource ? null : source.sessionId);
  assert.equal(h.state.disposed, false);
  assert.equal(h.state.inputStopped, false);
  assert.equal(h.pushed.some(e => e.kind === 'session_reset' && e.sessionId === target.sessionId), false);
  if (!stopSource) assert.ok(h.pushed.some(e => e.kind === 'command_result'
    && (e.payload as { text?: string }).text === t('resume.releasing', { id: target.sessionId })));
});

test('P1a-重绑腿：切回活会话重绑后注册仍是恰一份 live（注册随每次 bind 重装）', async () => {
  const h = makeHarness({ duplicateRefusing: true });
  await bindInitial(h);
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await flush();
  assert.equal(h.state.session?.id, 'session-b');
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-a');
  await flush();
  assert.equal(h.state.session?.id, 'session-a', '切回活会话提交');
  assert.equal(h.resumeCalls.filter((id) => id === 'session-a').length, 0, '活会话切回零 resume（合同 6a）');
  assert.equal(
    h.errors.some((msg) => msg.includes('rolled back') || msg.includes('already registered')),
    false,
    `重绑路径零重名回滚（实际：${JSON.stringify(h.errors)}）`,
  );
  assert.equal(h.commandNames().filter((name) => name === 'exit').length, 1, '重绑后 exit 恰一份 live 注册');
});

//
// 现实缺口（direction）：switchIntoSession 对**表内活
// 目标**的 enterChat 失败只清理冷目标；目标在失败前已装好的 observation 面
// （visibility/queue/adapters/catalog/commands/shell-context）留在进程级单例
// 上，rollback 的 source enterChat 撞重名注册 → fatal。本用例用宿主同规则的
// 严格 registry 钉住：失败必须回滚到 source，目标 observation 恰卸一次，目标
// 的 listener/stream/审批/提问/水位全部存活，source 注册恰一份。

test('活目标 enterChat 失败：回滚 source、目标 observation 恰卸一次、生存面与水位保留', async () => {
  const h = makeHarness({ duplicateRefusing: true });
  await bindInitial(h);
  // A→B：B 成为当前窗口，A 仍是表内活会话。
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await flush();
  assert.equal(h.state.session?.id, 'session-b');
  const sourceHandle = h.state.handle;
  assert.ok(sourceHandle, 'source handle present');
  const agentA = h.agents.get('session-a')!;
  const agentB = h.agents.get('session-b')!;

  // 后台 A 的存活事实：挂起审批 + 提问、durable 水位、折叠事件。
  const approval = tracked(h.requestApproval(agentA, { callId: 'c-live-target', toolName: 'bash' }));
  const question = tracked(h.requestQuestion(agentA, { questions: [{ id: 'q-live-target', question: 'continue?' }] }));
  const entryA = liveTableOf(h.state).get('session-a')!;
  assert.equal(entryA.approvalAnswerer?.pendingKeys().length, 1);
  assert.equal(entryA.questionBridge?.pendingCount(), 1);
  agentA.session.append({ type: 'assistant/message' });
  h.fire('session/event', agentA.session, agentA.session.events.at(-1));
  await flush();
  const watermarkBefore = sessionWatermark(h.state, 'session-a');
  assert.ok(watermarkBefore >= 0, 'background watermark booked');

  // 记录目标 observation 面的 disposer 调用次数；survival 面必须在失败回滚
  // 后仍保留，因此它们的 disposer 不得被调用。
  const calls = new Map<string, number>();
  const wrap = (name: string, fn: (() => unknown) | null | undefined): (() => unknown) => {
    calls.set(name, calls.get(name) ?? 0);
    return () => {
      calls.set(name, (calls.get(name) ?? 0) + 1);
      return fn?.();
    };
  };
  const observationFaces = [
    'disposeVisibilityWatch',
    'disposeQueueWatch',
    'disposeAdaptersWatch',
    'disposePermissionCatalogWatch',
    'disposeCommands',
  ] as const;
  const survivalFaces = [
    'disposeListener',
    'disposeStreamWatch',
    'disposeApproval',
    'disposeQuestions',
    'disposeSnapshotTimer',
  ] as const;

  const goodPush = h.state.native!.pushEvents.bind(h.state.native);
  let failed = false;
  const native: NativeBinding = {
    startTui: () => {},
    pushEvents: (batch) => {
      const targetReset = batch.some(
        (event) =>
          event.kind === 'session_reset' &&
          (event.payload as { sessionId?: unknown } | undefined)?.sessionId === 'session-a',
      );
      if (!failed && targetReset) {
        failed = true;
        for (const name of observationFaces) {
          entryA[name] = wrap(name, entryA[name]) as never;
        }
        for (const name of survivalFaces) {
          entryA[name] = wrap(name, entryA[name]) as never;
        }
        throw new Error('controlled live-target bind failure');
      }
      goodPush(batch);
    },
    dispose: () => {},
  };
  h.state.native = native;

  // 真实 switch 路径：B→A（A 已是表内活目标），target rebind 的 reset 推送失败。
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-a');
  await flush();

  // 回滚到 source B，source 句柄/身份存活，未被 cancel/dispose。
  assert.equal(String(h.state.session?.id), 'session-b', `rollback returns to source (actual ${String(h.state.session?.id)})`);
  assert.equal(h.state.handle, sourceHandle, 'source handle survives');
  assert.equal(h.state.disposed, false, `rollback is not fatal teardown (errors=${JSON.stringify(h.errors)})`);
  assert.deepEqual(h.disposedHandles, [], 'no handle disposed on rollback');
  assert.equal(h.cancelCounts.get(agentB.id) ?? 0, 0, 'source agent not cancelled');
  assert.ok(
    h.pushed.some((event) => event.kind === 'command_result'
      && /已回到原会话|returned to the original session/.test(
        (event.payload as { text?: string }).text ?? '',
      )),
    'rollback is visible to the user',
  );
  assert.equal(
    h.errors.some((msg) => msg.includes('already registered')),
    false,
    `rollback must not hit duplicate command registration: ${JSON.stringify(h.errors)}`,
  );

  // 目标 observation 面恰释放一次；survival 面零释放。
  for (const name of observationFaces) {
    assert.equal(calls.get(name) ?? 0, 1, `${name} released exactly once (actual ${calls.get(name) ?? 0})`);
  }
  for (const name of survivalFaces) {
    assert.equal(calls.get(name) ?? 0, 0, `${name} must survive the failed target bind`);
  }
  assert.equal(liveTableOf(h.state).get('session-a'), entryA, 'target owner identity is preserved');
  assert.ok(entryA.disposeListener !== null, 'target session listener survives');
  assert.ok(entryA.disposeStreamWatch !== null, 'target stream watch survives');
  assert.equal(entryA.approvalAnswerer?.pendingKeys().length, 1, 'target approval survives');
  assert.equal(entryA.questionBridge?.pendingCount(), 1, 'target question survives');
  assert.equal(sessionWatermark(h.state, 'session-a'), watermarkBefore, 'target watermark is not cleared');

  // 目标 listener 仍为后台入账：新事件推进水位，且不投屏到 source 窗口。
  const pushedBefore = h.pushed.length;
  agentA.session.append({ type: 'assistant/message' });
  h.fire('session/event', agentA.session, agentA.session.events.at(-1));
  await flush();
  assert.ok(
    sessionWatermark(h.state, 'session-a') > watermarkBefore,
    'target listener still books its own durable events',
  );
  assert.equal(h.pushed.length, pushedBefore, 'background target does not project into source window');
  assert.equal(approval.settled, false, 'target approval promise is not settled by the failed bind/rollback');
  assert.equal(question.settled, false, 'target question promise is not settled by the failed bind/rollback');

  // 回滚可用：恢复投递后再次切到 A，提交且 source 注册恰一份。
  h.state.native = {
    startTui: () => {},
    pushEvents: goodPush,
    dispose: () => {},
  } as NativeBinding;
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-a');
  await flush();
  assert.equal(String(h.state.session?.id), 'session-a', 'rollback remains usable: second switch commits');
  assert.equal(
    h.commandNames().filter((name) => name === 'exit').length,
    1,
    `exactly one live exit registration after recovery (actual ${JSON.stringify(h.commandNames())})`,
  );
  assert.ok(h.commandNames().length > 0, 'command registry repopulated on the successful bind');
  assert.equal(
    h.errors.some((msg) => msg.includes('already registered')),
    false,
    `recovery path has no duplicate registration: ${JSON.stringify(h.errors)}`,
  );
});

test('活目标 target 相位后失败：cleanupTarget 只卸观察面，rollback source 仍可用', async () => {
  const h = makeHarness({ duplicateRefusing: true });
  await bindInitial(h);
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await flush();
  const sourceHandle = h.state.handle;
  const agentA = h.agents.get('session-a')!;
  const entryA = liveTableOf(h.state).get('session-a')!;
  const approval = tracked(h.requestApproval(agentA, { callId: 'c-post-target', toolName: 'bash' }));

  const calls = new Map<string, number>();
  const wrap = (name: string, fn: (() => unknown) | null | undefined): (() => unknown) => {
    calls.set(name, calls.get(name) ?? 0);
    return () => {
      calls.set(name, (calls.get(name) ?? 0) + 1);
      return fn?.();
    };
  };
  const observationFaces = [
    'disposeVisibilityWatch',
    'disposeQueueWatch',
    'disposeAdaptersWatch',
    'disposePermissionCatalogWatch',
    'disposeCommands',
  ] as const;
  const survivalFaces = [
    'disposeListener',
    'disposeStreamWatch',
    'disposeApproval',
    'disposeQuestions',
    'disposeSnapshotTimer',
  ] as const;

  const goodPush = h.state.native!.pushEvents.bind(h.state.native);
  let failed = false;
  h.state.native = {
    startTui: () => {},
    pushEvents: (batch) => {
      // Target rebind completed and restoreInput is releasing its lock: fail
      // AFTER the target is fully bound, so coordinator cleanupTarget (not the
      // rebindTarget catch) must unload the target observation.
      if (!failed && batch.some((event) => event.kind === 'input_unlock')) {
        failed = true;
        assert.equal(String(h.state.session?.id), 'session-a', 'target is fully bound before the post-target failure');
        for (const name of observationFaces) entryA[name] = wrap(name, entryA[name]) as never;
        for (const name of survivalFaces) entryA[name] = wrap(name, entryA[name]) as never;
        throw new Error('controlled post-target failure');
      }
      goodPush(batch);
    },
    dispose: () => {},
  } as NativeBinding;

  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-a');
  await flush();
  assert.equal(String(h.state.session?.id), 'session-b', 'post-target failure rolls back to source');
  assert.equal(h.state.handle, sourceHandle, 'source handle survives');
  assert.equal(h.state.disposed, false, `post-target failure is not fatal: ${JSON.stringify(h.errors)}`);
  assert.equal(h.errors.some((msg) => msg.includes('already registered')), false, 'no duplicate registration');
  for (const name of observationFaces) assert.equal(calls.get(name) ?? 0, 1, `${name} released once via cleanupTarget`);
  for (const name of survivalFaces) assert.equal(calls.get(name) ?? 0, 0, `${name} survives cleanupTarget`);
  assert.equal(liveTableOf(h.state).get('session-a'), entryA, 'target owner identity preserved');
  assert.equal(entryA.approvalAnswerer?.pendingKeys().length, 1, 'target approval survives cleanupTarget');
  assert.equal(approval.settled, false, 'target approval promise remains pending');
  assert.equal(entryA.workSurfaces, null, 'target observation work surfaces were released');

  h.state.native = { startTui: () => {}, pushEvents: goodPush, dispose: () => {} } as NativeBinding;
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-a');
  await flush();
  assert.equal(String(h.state.session?.id), 'session-a', 'post-target failure rollback remains usable');
  assert.equal(h.commandNames().filter((name) => name === 'exit').length, 1, 'exactly one registration after recovery');
});

test('B2: source observation cleanup failure rolls back before target bind and keeps source usable', async () => {
  const h = makeHarness({ duplicateRefusing: true });
  await bindInitial(h);
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await flush();
  const sourceHandle = h.state.handle;
  const entryB = liveTableOf(h.state).get('session-b')!;
  const realVisibility = entryB.disposeVisibilityWatch;
  entryB.disposeVisibilityWatch = () => {
    realVisibility?.();
    throw new Error('source visibility boom');
  };
  const aResetsBefore = h.pushed.filter((event) => event.kind === 'session_reset'
    && (event.payload as { sessionId?: string }).sessionId === 'session-a').length;

  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-a');
  await flush();

  assert.equal(String(h.state.session?.id), 'session-b', 'source-preserving rollback keeps the source window');
  assert.equal(h.state.handle, sourceHandle, 'source handle remains the active window');
  assert.equal(h.state.disposed, false, `source cleanup failure must not fatal this path: ${JSON.stringify(h.errors)}`);
  assert.equal(h.errors.some((msg) => msg.includes('already registered')), false, 'no target bind/duplicate attempted');
  assert.ok(
    h.errors.some((msg) => msg.includes('source cleanup failed during switch')
      && msg.includes('disposeVisibilityWatch')
      && msg.includes('source visibility boom')),
    `source cleanup failure is surfaced separately: ${JSON.stringify(h.errors)}`,
  );
  assert.ok(
    h.errors.some((msg) => msg.includes('source observation cleanup failed')
      && msg.includes('source visibility boom')),
    'the transition error retains the source cleanup cause',
  );
  assert.equal(
    h.pushed.filter((event) => event.kind === 'session_reset'
      && (event.payload as { sessionId?: string }).sessionId === 'session-a').length,
    aResetsBefore,
    'target A was never bound',
  );
  assert.ok(entryB.disposeVisibilityWatch !== null, 'source observation was re-installed by rollback');
  assert.ok(entryB.disposeCommands !== null, 'source command registrations were re-installed');
  assert.ok(entryB.disposeListener !== null, 'source survival listener untouched');
  assert.equal(h.commandNames().filter((name) => name === 'exit').length, 1, 'exactly one source registration');

  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-a');
  await flush();
  assert.equal(String(h.state.session?.id), 'session-a', 'source-preserving rollback remains usable');
});

test('B2: unremovable source command cleanup fails honestly without attempting the target bind', async () => {
  const h = makeHarness({ duplicateRefusing: true });
  await bindInitial(h);
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await flush();
  const entryB = liveTableOf(h.state).get('session-b')!;
  entryB.disposeCommands = () => {
    throw new Error('source command unregister boom');
  };
  const aResetsBefore = h.pushed.filter((event) => event.kind === 'session_reset'
    && (event.payload as { sessionId?: string }).sessionId === 'session-a').length;

  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-a');
  await h.state.teardownRun;
  assert.equal(h.state.disposed, true, 'unremovable source registrations fail closed');
  assert.equal(
    h.pushed.filter((event) => event.kind === 'session_reset'
      && (event.payload as { sessionId?: string }).sessionId === 'session-a').length,
    aResetsBefore,
    'target A was never bound',
  );
  assert.ok(
    h.errors.some((msg) => msg.includes('source cleanup failed during switch')
      && msg.includes('disposeCommands')
      && msg.includes('source command unregister boom')),
    `source cleanup diagnostic present: ${JSON.stringify(h.errors)}`,
  );
  assert.ok(h.errors.some((msg) => msg.includes('already registered')), 'real host limitation is reported');
  assert.ok(
    h.errors.some((msg) => msg.includes('in-process switch fatal')
      && msg.includes('source observation cleanup failed')
      && msg.includes('source command unregister boom')),
    `fatal log keeps the source cleanup cause primary: ${JSON.stringify(h.errors)}`,
  );
});

test('R2: actual switch log retains host stack/cause and names cleanup when undo fails (fatal honest)', async () => {
  const h = makeHarness({ duplicateRefusing: true });
  await bindInitial(h);
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await flush();
  h.armRegisterThrow('expand', new Error('host inner cause'));
  h.armDisposeThrowOnRegisterFailure('minimal');

  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-a');
  await h.state.teardownRun;
  assert.equal(h.state.disposed, true, 'unremoved minimal makes the existing fatal path honest');
  const logs = h.errors.join('\n');
  assert.match(logs, /injected mid-install failure at expand/, 'original host failure is primary');
  assert.match(logs, /at Object\.register \(/, 'host stack context retained');
  assert.match(logs, /host inner cause/, 'existing host cause retained');
  assert.match(logs, /command install rollback cleanup failed/, 'cleanup cause reaches the actual log');
  assert.match(logs, /command "minimal"/, 'failing cleanup command named');
  assert.match(logs, /undo boom on minimal/, 'undo failure message reaches the actual log');
  assert.match(logs, /already registered/, 'real duplicate limitation still reported');
});

test('R2: actual non-fatal rollback log names watch cleanup failure', async () => {
  const h = makeHarness({ duplicateRefusing: true });
  await bindInitial(h);
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await flush();
  const aResetsBefore = h.pushed.filter((event) => event.kind === 'session_reset'
    && (event.payload as { sessionId?: string }).sessionId === 'session-a').length;
  h.armRefreshThrow();
  h.armWatchDisposeThrowOnRefresh();

  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-a');
  await flush();
  assert.equal(String(h.state.session?.id), 'session-b', 'non-fatal install rollback returns to source');
  assert.equal(h.state.disposed, false);
  assert.equal(h.errors.some((msg) => msg.includes('already registered')), false);
  const logs = h.errors.join('\n');
  assert.match(logs, /list boom/, 'host refresh failure remains primary');
  assert.match(logs, /command install rollback cleanup failed/, 'cleanup cause reaches the actual log');
  assert.match(logs, /commands\/change watch/, 'failing cleanup face named');
  assert.match(logs, /watch undo boom/, 'watch undo failure reaches the actual log');
  assert.equal(
    h.pushed.filter((event) => event.kind === 'session_reset'
      && (event.payload as { sessionId?: string }).sessionId === 'session-a').length,
    aResetsBefore,
    'target replay was not attempted when install refresh failed',
  );

  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-a');
  await flush();
  assert.equal(String(h.state.session?.id), 'session-a', 'rollback remains usable');
});

test('B1: mid-group register throw during live-target bind rolls back without leaking minimal', async () => {
  const h = makeHarness({ duplicateRefusing: true });
  await bindInitial(h);
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await flush();
  const sourceHandle = h.state.handle;
  const aResetsBefore = h.pushed.filter((event) => event.kind === 'session_reset'
    && (event.payload as { sessionId?: string }).sessionId === 'session-a').length;
  h.armRegisterThrow('expand'); // multi-arg group: minimal, expand, display

  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-a');
  await flush();
  assert.equal(String(h.state.session?.id), 'session-b', 'mid-install failure rolls back to source');
  assert.equal(h.state.handle, sourceHandle, 'source handle remains');
  assert.equal(h.state.disposed, false, `mid-install failure must not fatal: ${JSON.stringify(h.errors)}`);
  assert.equal(h.errors.some((msg) => msg.includes('already registered')), false, 'no leaked "minimal" registration');
  assert.equal(h.commandNames().filter((name) => name === 'exit').length, 1, 'exactly one source registration');
  assert.equal(h.commandNames().filter((name) => name === 'minimal').length, 1, 'minimal only from source');
  assert.equal(
    h.pushed.filter((event) => event.kind === 'session_reset'
      && (event.payload as { sessionId?: string }).sessionId === 'session-a').length,
    aResetsBefore,
    'target bind failed before its replay completed',
  );

  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-a');
  await flush();
  assert.equal(String(h.state.session?.id), 'session-a', 'rollback remains usable');
  assert.equal(h.commandNames().filter((name) => name === 'minimal').length, 1, 'exactly one registration after recovery');
});

test('R1: cold-target surface cleanup throw still disposes the handle and clears its watermark', async () => {
  const h = makeHarness({ duplicateRefusing: true });
  await bindInitial(h);
  let entryB: LiveSessionEntry | undefined;
  const goodPush = h.state.native!.pushEvents.bind(h.state.native);
  let failed = false;
  h.state.native = {
    startTui: () => {},
    pushEvents: (batch) => {
      if (!failed && batch.some((event) => event.kind === 'session_reset'
        && (event.payload as { sessionId?: unknown } | undefined)?.sessionId === 'session-b')) {
        failed = true;
        entryB = liveTableOf(h.state).get('session-b')!;
        const realVisibility = windowOf(h.state)?.disposeVisibilityWatch;
        bindTestWindow(h.state, { disposeVisibilityWatch: () => {
          realVisibility?.();
          throw new Error('cold visibility boom');
        } });
        throw new Error('controlled cold target bind failure');
      }
      goodPush(batch);
    },
    dispose: () => {},
  } as NativeBinding;

  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await flush();
  assert.equal(String(h.state.session?.id), 'session-a', 'cold target failure rolls back to source');
  assert.equal(h.state.disposed, false, `cold cleanup must not fatal: ${JSON.stringify(h.errors)}`);
  assert.ok(h.disposedHandles.includes('session-b'), 'cold target handle disposal was still attempted and succeeded');
  assert.equal(sessionWatermark(h.state, 'session-b'), -1, 'watermark cleared after successful handle disposal');
  assert.equal(liveTableOf(h.state).has('session-b'), false, 'cold target entry removed');
  assert.ok(
    h.errors.some((msg) => msg.includes('cold target surface cleanup failed during switch')
      && msg.includes('disposeVisibilityWatch')
      && msg.includes('cold visibility boom')),
    `cold surface cleanup reported separately: ${JSON.stringify(h.errors)}`,
  );
  assert.ok(
    h.errors.some((msg) => msg.includes('controlled cold target bind failure')),
    'original cold bind error remains visible',
  );
  assert.equal(h.commandNames().filter((name) => name === 'exit').length, 1, 'source registration intact');

  h.state.native = { startTui: () => {}, pushEvents: goodPush, dispose: () => {} } as NativeBinding;
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await flush();
  assert.equal(String(h.state.session?.id), 'session-b', 'cold rollback remains usable');
});

test('R1: cold-target handle disposal failure preserves the original bind error and leaves accounting unclaimed', async () => {
  const h = makeHarness({ duplicateRefusing: true });
  await bindInitial(h);
  const goodPush = h.state.native!.pushEvents.bind(h.state.native);
  let failed = false;
  h.state.native = {
    startTui: () => {},
    pushEvents: (batch) => {
      if (!failed && batch.some((event) => event.kind === 'session_reset'
        && (event.payload as { sessionId?: unknown } | undefined)?.sessionId === 'session-b')) {
        failed = true;
        // The cold target handle disposal fails after its surface was cleaned.
        h.state.handle!.dispose = async () => { throw new Error('cold handle boom'); };
        throw new Error('controlled cold target bind failure');
      }
      goodPush(batch);
    },
    dispose: () => {},
  } as NativeBinding;

  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await flush();
  assert.equal(String(h.state.session?.id), 'session-a', 'source rollback after cold handle failure');
  assert.equal(h.state.disposed, false, `cold handle cleanup failure is logged, not fatal: ${JSON.stringify(h.errors)}`);
  assert.equal(h.disposedHandles.includes('session-b'), false, 'failed handle disposal was attempted but not recorded as success');
  assert.equal(sessionWatermark(h.state, 'session-b'), -1, 'a rejected batch never publishes the replay watermark');
  assert.ok(
    h.errors.some((msg) => msg.includes('cold target cleanup failed during switch')
      && msg.includes('cold handle boom')),
    `handle cleanup failure reported separately: ${JSON.stringify(h.errors)}`,
  );
  assert.ok(
    h.errors.some((msg) => msg.includes('controlled cold target bind failure')),
    'original bind failure remains visible',
  );
});

test('R1: destroy list continues after a throwing disposer and removes the window entry', async () => {
  const h = makeHarness({ duplicateRefusing: true });
  await bindInitial(h);
  const entryA = liveTableOf(h.state).get('session-a')!;
  const calls = new Map<string, number>();
  const spy = (name: string, fn: (() => unknown) | null | undefined): (() => unknown) => {
    return () => {
      calls.set(name, (calls.get(name) ?? 0) + 1);
      return fn?.();
    };
  };
  const realVisibility = windowOf(h.state)?.disposeVisibilityWatch;
  bindTestWindow(h.state, { disposeVisibilityWatch: () => {
    calls.set('disposeVisibilityWatch', (calls.get('disposeVisibilityWatch') ?? 0) + 1);
    realVisibility?.();
    throw new Error('destroy visibility boom');
  } });
  for (const name of [
    'disposeQueueWatch',
    'disposeAdaptersWatch',
    'disposePermissionCatalogWatch',
    'disposeCommands',
    'disposeSnapshotTimer',
  ] as const) {
    const entry = windowOf(h.state)!;
    entry[name] = spy(name, entry[name]) as never;
  }

  const failures = disposeChatBindings(h.state);
  assert.ok(failures.some((failure) => failure.includes('disposeVisibilityWatch')
    && failure.includes('destroy visibility boom')), `cleanup failure surfaced: ${JSON.stringify(failures)}`);
  for (const name of [
    'disposeQueueWatch',
    'disposeAdaptersWatch',
    'disposePermissionCatalogWatch',
    'disposeCommands',
    'disposeSnapshotTimer',
  ] as const) {
    assert.equal(calls.get(name), 1, `${name} attempted after the throwing face`);
  }
  assert.equal(liveTableOf(h.state).has('session-a'), false, 'entry dropped after destructive cleanup');
  assert.equal(h.state.session, null, 'destroy helper releases the window selection (entry is gone)');
  assert.equal(entryA.disposeListener, null, 'entry fields cleared by drop');
});

test('F2: 一个 observation disposer 抛错不阻断其余清理，保留原 transition 错误', async () => {
  const h = makeHarness({ duplicateRefusing: true });
  await bindInitial(h);
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await flush();
  const sourceHandle = h.state.handle;
  const agentA = h.agents.get('session-a')!;
  const entryA = liveTableOf(h.state).get('session-a')!;
  const approval = tracked(h.requestApproval(agentA, { callId: 'c-throw-cleanup', toolName: 'bash' }));

  const calls = new Map<string, number>();
  const wrap = (name: string, fn: (() => unknown) | null | undefined): (() => unknown) => {
    calls.set(name, calls.get(name) ?? 0);
    return () => {
      calls.set(name, (calls.get(name) ?? 0) + 1);
      return fn?.();
    };
  };
  const observationFaces = [
    'disposeQueueWatch',
    'disposeAdaptersWatch',
    'disposePermissionCatalogWatch',
    'disposeCommands',
  ] as const;
  const survivalFaces = [
    'disposeListener',
    'disposeStreamWatch',
    'disposeApproval',
    'disposeQuestions',
    'disposeSnapshotTimer',
  ] as const;

  const goodPush = h.state.native!.pushEvents.bind(h.state.native);
  let failed = false;
  h.state.native = {
    startTui: () => {},
    pushEvents: (batch) => {
      if (!failed && batch.some((event) => event.kind === 'session_reset'
        && (event.payload as { sessionId?: unknown } | undefined)?.sessionId === 'session-a')) {
        failed = true;
        for (const name of observationFaces) entryA[name] = wrap(name, entryA[name]) as never;
        for (const name of survivalFaces) entryA[name] = wrap(name, entryA[name]) as never;
        const realVisibility = entryA.disposeVisibilityWatch;
        entryA.disposeVisibilityWatch = () => {
          calls.set('disposeVisibilityWatch', (calls.get('disposeVisibilityWatch') ?? 0) + 1);
          // The host unsubscribe itself succeeds, then reports a cleanup error:
          // the remaining faces must still be attempted.
          realVisibility?.();
          throw new Error('visibility disposer boom');
        };
        throw new Error('controlled live-target bind failure');
      }
      goodPush(batch);
    },
    dispose: () => {},
  } as NativeBinding;

  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-a');
  await flush();
  assert.equal(String(h.state.session?.id), 'session-b', 'rollback still returns to source');
  assert.equal(h.state.handle, sourceHandle, 'source handle survives');
  assert.equal(h.state.disposed, false, `throwing cleanup must not erase the rollback: ${JSON.stringify(h.errors)}`);
  assert.equal(h.errors.some((msg) => msg.includes('already registered')), false, 'remaining command cleanup ran');
  assert.ok(
    h.errors.some((msg) => msg.includes('live target cleanup failed during switch')
      && msg.includes('disposeVisibilityWatch')
      && msg.includes('visibility disposer boom')),
    `cleanup failure is reported separately: ${JSON.stringify(h.errors)}`,
  );
  assert.ok(
    h.errors.some((msg) => msg.includes('controlled live-target bind failure')),
    `original transition error remains visible: ${JSON.stringify(h.errors)}`,
  );
  for (const name of observationFaces) assert.equal(calls.get(name) ?? 0, 1, `${name} attempted exactly once`);
  assert.equal(calls.get('disposeVisibilityWatch'), 1, 'throwing disposer attempted exactly once');
  for (const name of survivalFaces) assert.equal(calls.get(name) ?? 0, 0, `${name} survives`);
  assert.equal(liveTableOf(h.state).get('session-a'), entryA, 'target owner identity preserved');
  assert.equal(entryA.approvalAnswerer?.pendingKeys().length, 1, 'target approval survives');
  assert.equal(approval.settled, false, 'target approval promise remains pending');
  assert.equal(h.commandNames().filter((name) => name === 'exit').length, 1, 'exactly one live registration after rollback');

  h.state.native = { startTui: () => {}, pushEvents: goodPush, dispose: () => {} } as NativeBinding;
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-a');
  await flush();
  assert.equal(String(h.state.session?.id), 'session-a', 'rollback remains usable after a throwing disposer');
});

test('F2: 无法移除的 command registration 走诚实 fatal，并保留原错误与清理诊断', async () => {
  const h = makeHarness({ duplicateRefusing: true });
  await bindInitial(h);
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await flush();
  const entryA = liveTableOf(h.state).get('session-a')!;
  const goodPush = h.state.native!.pushEvents.bind(h.state.native);
  let failed = false;
  h.state.native = {
    startTui: () => {},
    pushEvents: (batch) => {
      if (!failed && batch.some((event) => event.kind === 'session_reset'
        && (event.payload as { sessionId?: unknown } | undefined)?.sessionId === 'session-a')) {
        failed = true;
        // The host cleanup cannot remove the registrations: throw before the
        // real disposer so the target names remain live.
        entryA.disposeCommands = () => {
          throw new Error('command unregister boom');
        };
        throw new Error('controlled live-target bind failure');
      }
      goodPush(batch);
    },
    dispose: () => {},
  } as NativeBinding;

  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-a');
  await h.state.teardownRun;
  assert.equal(h.state.disposed, true, 'unremoveable registrations must fail closed, not fake a rollback');
  assert.ok(
    h.errors.some((msg) => msg.includes('live target cleanup failed during switch')
      && msg.includes('disposeCommands')
      && msg.includes('command unregister boom')),
    `cleanup failure reported separately: ${JSON.stringify(h.errors)}`,
  );
  assert.ok(
    h.errors.some((msg) => msg.includes('already registered')),
    'the real duplicate-registration limitation is reported',
  );
  assert.ok(
    h.errors.some((msg) => msg.includes('in-process switch fatal')
      && msg.includes('controlled live-target bind failure')),
    `original transition error stays primary in the fatal diagnostics: ${JSON.stringify(h.errors)}`,
  );
});

test('F2: 抛错的 observation disposer 只尝试一次，重复 unbind 不重试', async () => {
  const h = makeHarness({ duplicateRefusing: true });
  await bindInitial(h);
  const entry = liveTableOf(h.state).get('session-a')!;
  const listener = entry.disposeListener;
  const stream = entry.disposeStreamWatch;
  const realVisibility = entry.disposeVisibilityWatch;
  let visibilityCalls = 0;
  entry.disposeVisibilityWatch = () => {
    visibilityCalls += 1;
    realVisibility?.();
    throw new Error('visibility once boom');
  };

  const first = unbindChatWindow(h.state, entry);
  const second = unbindChatWindow(h.state, entry);
  assert.equal(first.length, 1, 'the throwing face is reported once');
  assert.match(first[0]!, /disposeVisibilityWatch.*visibility once boom/);
  assert.deepEqual(second, [], 'a second unbind has no owned observation slots to retry');
  assert.equal(visibilityCalls, 1, 'the throwing disposer is not invoked twice');
  assert.equal(entry.disposeVisibilityWatch, null, 'the slot was taken before invocation');
  assert.equal(entry.disposeListener, listener, 'survival listener untouched');
  assert.equal(entry.disposeStreamWatch, stream, 'survival stream watch untouched');
});

test('unbind 的观察面清理幂等：重复调用不重复释放，不清 survival 面', async () => {
  const h = makeHarness({ duplicateRefusing: true });
  await bindInitial(h);
  const entry = liveTableOf(h.state).get('session-a')!;
  const calls = new Map<string, number>();
  for (const name of ['disposeVisibilityWatch', 'disposeQueueWatch', 'disposeAdaptersWatch', 'disposePermissionCatalogWatch', 'disposeCommands'] as const) {
    const original = entry[name];
    entry[name] = (() => {
      calls.set(name, (calls.get(name) ?? 0) + 1);
      return original?.();
    }) as never;
  }
  const listener = entry.disposeListener;
  const stream = entry.disposeStreamWatch;
  unbindChatWindow(h.state, entry);
  assert.doesNotThrow(() => unbindChatWindow(h.state, entry));
  for (const name of calls.keys()) assert.equal(calls.get(name), 1, `${name} called once`);
  assert.equal(entry.disposeListener, listener, 'survival listener untouched');
  assert.equal(entry.disposeStreamWatch, stream, 'survival stream watch untouched');
});
