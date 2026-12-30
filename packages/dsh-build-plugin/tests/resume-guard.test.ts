import { ConfigStore } from '../src/config/scopes.js';
/**
 *
 * Covered here:
 * - `evaluateResumeGuard` arm matrix (idle incl. background jobs / empty
 *   queue / no pending approval/question / no transition) and hint priority;
 * `/resume` registers into the SAME ctx.commands registry; a
 *   failed guard surfaces the neutral hint text and pushes NO picker event;
 *   a passed guard pushes the `resume_picker` data plane;
 * - `resume-apply` re-runs the guard and refuses without a switch;
 * the resume-existing in-process switch order (flush → release
 *   source handle → resume target strict → enterChat replay with a
 *   `sessionSwitch` session_reset) — the TUI/terminal are never disposed;
 * - target admission (self / live collision / missing from persistence);
 * - post-dispose failure rolls back to the SOURCE session (strict resume +
 *   full rebind) with the rollback feedback.
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { Context, Logger } from '@deepseek-ai/cordis';
import type { AgentHandle } from '@deepseek-ai/dsh-agent';

import {
  durableTurnBlocksSwitch,
  evaluateResumeGuard,
  hasOpenDurableTurn,
  openDurableTurnStartSeq,
} from '../src/runtime/resume-guard.js';
import { CommandBridge } from '../src/commands.js';
import { enterChat } from '../src/lifecycle.js';
import { disposeChatBindings, unbindChatWindow } from '../src/runtime/live-entry.js';
import { teardown } from '../src/runtime/teardown.js';
import type { CommandRuntimeLike } from '../src/commands.js';
import { resumeGuardHint } from '../src/runtime/session-startup.js';
import { liveTableOf } from '../src/runtime/state.js';
import { composeRuntimeCallbacks, handleAction, switchIntoSession } from '../src/index.js';
import type { RuntimeState } from '../src/index.js';
import { setUiLocale } from '../src/i18n.js';
import { SubmitLane } from '../src/runtime/submit-lane.js';
import { SubmissionQueueProjection } from '../src/runtime/submission-queue.js';
import { AgentTransitionCoordinator } from '../src/runtime/agent-transition.js';
import type { NativeBinding, PresentationEvent, TuiAction } from '../src/types.js';
import { testAgentModel, adoptLegacyWindow, bindTestWindow, windowOf } from './helpers/window.js';

// 切换反馈文案经 i18n 键表（TS 侧 locale 单一事实源）；断言按中文基准。
setUiLocale('zh');


const clear = {
  agentRunning: false,
  durableTurnOpen: false,
  runningBackgroundJobs: 0,
  queueSize: 0,
  pendingApprovals: 0,
  pendingQuestions: 0,
  transitionInProgress: false,
};

test('evaluateResumeGuard（S5b）：忙态四臂置位 → 放行 null；保留两臂拒绝有因', () => {
  assert.equal(evaluateResumeGuard(clear), null);
  // 忙态臂退役 —— 回合在跑（live）/ durable 回合边界 / 后台 job /
  // 待审批 / 待提问置位一律放行（切换只换观察目标，不取消源回合）。
  assert.equal(evaluateResumeGuard({ ...clear, agentRunning: true }), null);
  assert.equal(evaluateResumeGuard({ ...clear, durableTurnOpen: true }), null);
  assert.equal(evaluateResumeGuard({ ...clear, runningBackgroundJobs: 2 }), null);
  assert.equal(evaluateResumeGuard({ ...clear, pendingApprovals: 1 }), null);
  assert.equal(evaluateResumeGuard({ ...clear, pendingQuestions: 1 }), null);
  assert.equal(
    evaluateResumeGuard({ ...clear, agentRunning: true, durableTurnOpen: true, runningBackgroundJobs: 3, pendingApprovals: 2, pendingQuestions: 1 }),
    null,
    '忙态全置位 → 仍放行',
  );
  // 切片反面：保留两臂（重入 / 队列）拒绝且提示原因。
  assert.match(evaluateResumeGuard({ ...clear, transitionInProgress: true })!, /会话切换进行中/);
  assert.match(evaluateResumeGuard({ ...clear, queueSize: 3 })!, /提交队列还有 3 条/);
  assert.match(evaluateResumeGuard({ ...clear, queueSize: 1 })!, /\/queue/);
});

test('resume guard queue receipt uses one entry for a single queued item', () => {
  setUiLocale('en');
  try {
    const one = evaluateResumeGuard({ ...clear, queueSize: 1 })!;
    assert.equal(one, 'The submission queue has 1 entry; withdraw it with /queue or wait for delivery');
    assert.ok(!one.includes('1 entries'));
    assert.equal(
      evaluateResumeGuard({ ...clear, queueSize: 2 }),
      'The submission queue has 2 entries; withdraw them with /queue or wait for delivery',
    );
  } finally {
    setUiLocale('zh');
  }
  assert.match(evaluateResumeGuard({ ...clear, queueSize: 1 })!, /提交队列还有 1 条/);
});

test('evaluateResumeGuard（S5b）：提示优先级 transition > queue；忙态置位不参与优先级也不产生文案', () => {
  const all = { ...clear, transitionInProgress: true, agentRunning: true, durableTurnOpen: true, runningBackgroundJobs: 1, queueSize: 1, pendingApprovals: 1, pendingQuestions: 1 };
  assert.match(evaluateResumeGuard(all)!, /会话切换进行中/);
  const noTransition = { ...all, transitionInProgress: false };
  assert.match(evaluateResumeGuard(noTransition)!, /提交队列/);
  assert.equal(
    evaluateResumeGuard({ ...noTransition, queueSize: 0 }),
    null,
    '保留臂全清 + 忙态全置位 → 放行（退役臂的提示语不得复活）',
  );
});

test('i18n 退役（S5b）：被删臂四键零消费点 —— t() 缺键回退键名本身，旧文案不得从任何臂复活', () => {
  // 退役双形断言：裸键名显形（键已删）+ 旧文案绝迹（任何残留消费点都会
  // 以这两种形态之一被抓）。
  const retiredInputs = [
    { ...clear, agentRunning: true },
    { ...clear, durableTurnOpen: true },
    { ...clear, runningBackgroundJobs: 9 },
    { ...clear, pendingApprovals: 4 },
    { ...clear, pendingQuestions: 4 },
  ];
  for (const input of retiredInputs) {
    assert.equal(evaluateResumeGuard(input), null, '退役臂不产出任何提示');
  }
  const hinted = [
    evaluateResumeGuard({ ...clear, transitionInProgress: true })!,
    evaluateResumeGuard({ ...clear, queueSize: 1 })!,
  ].join('\n');
  for (const bare of ['resume.guard.running', 'resume.guard.jobs', 'resume.guard.approval', 'resume.guard.question']) {
    assert.ok(!hinted.includes(bare), `退役键 ${bare} 不得以裸键名显形`);
  }
  for (const stale of ['回合运行中', '后台任务运行中', '待处理的审批', '待回答的问题', 'A turn is running', 'An approval is pending']) {
    assert.ok(!hinted.includes(stale), `退役文案「${stale}」不得复活`);
  }
});


test('hasOpenDurableTurn：反向折叠 —— 最后一条边界事件裁决开放与否', () => {
  // 空日志 / 纯噪音：无边界 → 不开放。
  assert.equal(hasOpenDurableTurn([]), false);
  assert.equal(hasOpenDurableTurn([{ type: 'user/message' }, { type: 'assistant/message' }]), false);
  // turn/start 未配平 → 开放（盘上实证形态：assistant/message +
  // step/end 在盘、turn/end 缺席）。
  assert.equal(hasOpenDurableTurn([{ type: 'turn/start' }]), true);
  assert.equal(
    hasOpenDurableTurn([
      { type: 'user/message' },
      { type: 'turn/start' },
      { type: 'step/start' },
      { type: 'assistant/message' },
      { type: 'step/end' },
    ]),
    true,
  );
  // 配平 → 不开放（正常完成与 Esc 取消都会写 turn/end）。
  assert.equal(hasOpenDurableTurn([{ type: 'turn/start' }, { type: 'turn/end' }]), false);
  // 更早的开放被更晚的关闭配平；更晚的开放覆盖更早的关闭。
  assert.equal(hasOpenDurableTurn([{ type: 'turn/start' }, { type: 'turn/end' }, { type: 'user/message' }]), false);
  assert.equal(hasOpenDurableTurn([{ type: 'turn/start' }, { type: 'turn/end' }, { type: 'turn/start' }]), true);
});


test('openDurableTurnStartSeq：开放 tail turn/start 的 seq；配平/无边界 → null；seq 不可读 → Infinity（fail-closed）', () => {
  assert.equal(openDurableTurnStartSeq([]), null);
  assert.equal(openDurableTurnStartSeq([{ type: 'turn/start', seq: 7 }, { type: 'turn/end', seq: 9 }]), null);
  assert.equal(openDurableTurnStartSeq([{ type: 'turn/start', seq: 7 }]), 7);
  // 配平优先于更早的开放；更晚的开放覆盖更早的关闭。
  assert.equal(
    openDurableTurnStartSeq([{ type: 'turn/start', seq: 1 }, { type: 'turn/end', seq: 2 }, { type: 'turn/start', seq: 5 }]),
    5,
  );
  // 缺 seq（无法证明是冷痕迹）→ Infinity：任何水位下都不豁免。
  assert.equal(openDurableTurnStartSeq([{ type: 'turn/start' }]), Number.POSITIVE_INFINITY);
  // hasOpenDurableTurn 与 seq 折面同源。
  assert.equal(hasOpenDurableTurn([{ type: 'turn/start', seq: 7 }]), true);
});

test('N-V0 冷恢复矩阵：崩溃 tail（宿主修复前）→ 阻塞；宿主 resume 补写 turn/end(interrupted) 后 → 放行', () => {
  // ① 进程在 turn/start 与 turn/end 之间被 kill -9：盘上留下未配平 tail
  //    （V- 的盘上形态 + seq）。崩溃后、reload 前读它 → 阻塞
  //    （Session Log 唯一事实源，无法证明是冷痕迹就不放行）。
  const crashTail = [
    { type: 'user/message', seq: 0 },
    { type: 'turn/start', seq: 1 },
    { type: 'step/start', seq: 2 },
    { type: 'assistant/message', seq: 3 },
    { type: 'step/end', seq: 4 },
    // turn/end 缺席 —— kill -9 的 log 形态。
  ];
  assert.equal(hasOpenDurableTurn(crashTail), true, 'crash tail is open');
  assert.equal(durableTurnBlocksSwitch(crashTail, 0), true, 'watermark 0（宿主修复缺位的 boot）→ 阻塞');
  // 崩溃会话由宿主 agent-loop resumeWith → interruptedTurnClosers 修复：
  // 合成 step/end + turn/end{kind:'interrupted'} 以延续 seq 追加。
  const repaired = [
    ...crashTail,
    { type: 'turn/end', seq: 5 },
  ];
  assert.equal(hasOpenDurableTurn(repaired), false, 'host repair closes the tail');
  assert.equal(durableTurnBlocksSwitch(repaired, 6), false, 'repaired log never blocks');
});

test('N-V0 冷恢复闭合规则：开放 tail seq < 加载水位 → 豁免；≥ 水位（本进程开启/live 关闭窗口）→ 阻塞', () => {
  // 宿主修复缺位时的兜底：boot 加载水位 = 6；tail turn/start seq=1 低水位
  // = 冷崩溃痕迹（不可能由本进程开启）→ 不锁死 /new、/resume。
  const coldArtifact = [
    { type: 'user/message', seq: 0 },
    { type: 'turn/start', seq: 1 },
    { type: 'step/end', seq: 4 },
  ];
  assert.equal(durableTurnBlocksSwitch(coldArtifact, 6), false, 'cold artifact below the load watermark is exempt');
  // 本进程开启的回合（seq ≥ 水位）照旧阻塞 —— 含 V- 的 live 关闭窗口。
  const liveTurn = [
    { type: 'user/message', seq: 0 },
    { type: 'turn/start', seq: 6 },
    { type: 'step/end', seq: 8 },
  ];
  assert.equal(durableTurnBlocksSwitch(liveTurn, 6), true, 'in-process turn at/above the watermark blocks');
  // 水位缺失（undefined → 按 0 折）与 seq 缺失（Infinity）都 fail-closed。
  assert.equal(durableTurnBlocksSwitch([{ type: 'turn/start' }], undefined as unknown as number), true);
  assert.equal(durableTurnBlocksSwitch(coldArtifact, Number.NaN), true);
});


interface FakeAgentOptions {
  agentId?: string;
  sessionId?: string;
  status?: string;
  onCancel?: () => void;
}

function makeFakeAgent(options: FakeAgentOptions = {}): Record<string, unknown> {
  const sessionId = options.sessionId ?? 'session-1';
  return {
    model: testAgentModel(),
    id: options.agentId ?? 'agent-1',
    status: options.status ?? 'idle',
    session: {
      id: sessionId,
      header: { cwd: '/tmp/workspace', id: sessionId },
      seq: 3,
      snapshotEvents: () => [],
      append: () => {},
    },
    ctx: {
      get: () => undefined,
      on: () => () => false,
    },
    followup: () => {},
    inject: () => {},
    steer: () => {},
    cancel: () => {
      options.onCancel?.();
    },
    whenIdle: async () => {},
    dispose: async () => {},
  };
}

function loggerStub(): Logger {
  return { info: () => {}, warn: () => {}, error: () => {}, debug: () => {} } as unknown as Logger;
}

interface HarnessOptions {
  agentStatus?: string;
}

interface Harness {
  state: RuntimeState;
  ctx: Context;
  config: Parameters<typeof handleAction>[1];
  logger: Logger;
  pushed: PresentationEvent[];
  fakeNative: NativeBinding;
}

function makeHarness(options: HarnessOptions = {}): Harness {
  const agent = makeFakeAgent({ status: options.agentStatus ?? 'idle' });
  const pushed: PresentationEvent[] = [];
  const fakeNative: NativeBinding = {
    startTui: () => {},
    pushEvents: (batch) => {
      pushed.push(...batch);
    },
    dispose: () => {},
  };
  const ctx = {
    get: (_name: string): unknown => undefined,
    on: (_name: string, _listener: unknown): (() => boolean) => () => false,
    settings: {
      register: (_ns: unknown, _schema: unknown, _opts: unknown): unknown => ({
        get: () => ({}),
        watch: () => () => {},
        update: async () => {},
      }),
    },
  } as unknown as Context;
  const state = {
    disposed: false,
    inputStopped: false,
    resyncRequested: false,
    sessions: { flush: async () => {}, get: () => undefined, list: () => [] },
    session: (agent as { session: unknown }).session,
    handle: { agent } as unknown as AgentHandle,
    native: fakeNative,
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
    lastSeq: 2,
    snapshotBuilder: null,
    disposeSnapshotTimer: null,
    workSurfaces: null,
    submitLane: new SubmitLane(),
    queueProjection: new SubmissionQueueProjection(),
    fileReferenceQuery: null,
    transitionCoordinator: new AgentTransitionCoordinator(),
  } as unknown as RuntimeState;
  adoptLegacyWindow(state);
  const config = { batchDelayMs: 1 } as unknown as Parameters<typeof handleAction>[1];
  return { state, ctx, config, logger: loggerStub(), pushed, fakeNative };
}


const agentForBridge = { id: 'agent-1' } as never;

function fakeRuntime(): CommandRuntimeLike & { registry: Map<string, { name: string; description: string; handler: () => { kind: 'success' | 'error'; text?: string } | Promise<{ kind: 'success' | 'error'; text?: string }> }> } {
  const registry = new Map<string, { name: string; description: string; handler: () => { kind: 'success' | 'error'; text?: string } | Promise<{ kind: 'success' | 'error'; text?: string }> }>();
  const runtime: CommandRuntimeLike = {
    list: () => [...registry.values()],
    register: (def) => {
      registry.set(def.name, def);
      return () => registry.delete(def.name);
    },
    async execute(_a, line, _images, _signal) {
      const name = line.trim().split(' ')[0]!.slice(1);
      const def = registry.get(name);
      if (def === undefined) return undefined;
      const result = await def.handler();
      return { commandId: `cmd-${name}`, result };
    },
  };
  return { ...runtime, registry };
}

test('/resume 注册进同一 registry；守卫不过 → 只给中性提示不推 picker', async () => {
  const pushed: PresentationEvent[] = [];
  const queueHint = evaluateResumeGuard({ ...clear, queueSize: 1 })!;
  let hint: string | null = queueHint;
  const bridge = new CommandBridge(
    (e) => pushed.push(e),
    () => {},
    {
      // Required picker/mode seams are inert stubs here — this test only
      // exercises the /resume arms.
      displayPickerEvent: () => ({ seq: 0xffffffff, kind: 'display_picker', payload: {}, control: true }),
      statusPickerEvent: () => ({ seq: 0xffffffff, kind: 'status_picker', payload: {}, control: true }),
      screenModeEvent: () => ({ seq: 0xffffffff, kind: 'screen_mode', payload: {}, control: true }),
      expandEvent: () => ({ seq: 0xffffffff, kind: 'expand', payload: {}, control: true }),
      rewindPickerEvent: () => ({ seq: 0xffffffff, kind: 'rewind_picker', payload: {}, control: true }),
      modelPickerEvent: () => ({ seq: 0xffffffff, kind: 'model_picker', payload: {}, control: true }),
      permissionPickerEvent: () => ({ seq: 0xffffffff, kind: 'permission_picker', payload: {}, control: true }),
      resumeGuardHint: () => hint,
      resumePickerEvent: async () => ({
        seq: 0xffffffff,
        kind: 'resume_picker',
        payload: { sessions: [{ sessionId: 's1' }], prompt: 'p' },
        control: true,
      }),
    },
  );
  const runtime = fakeRuntime();
  bridge.install({ commands: runtime, on: () => () => false }, agentForBridge);
  assert.ok(runtime.list(agentForBridge).some((c) => c.name === 'resume'), 'same registry (DEC-10)');

  const refused = await bridge.execute({ commands: runtime }, agentForBridge, '/resume');
  assert.deepEqual(refused, { kind: 'executed', text: queueHint, outcome: 'error' });
  assert.equal(pushed.filter((e) => e.kind === 'resume_picker').length, 0, 'refused guard pushes no picker');

  hint = null;
  const ok = await bridge.execute({ commands: runtime }, agentForBridge, '/resume');
  assert.equal(ok.kind, 'executed');
  const picker = pushed.find((e) => e.kind === 'resume_picker');
  assert.ok(picker, 'passed guard pushes the resume_picker data plane');
  const payload = picker!.payload as { sessions: unknown[] } & Record<string, unknown>;
  assert.deepEqual(payload.sessions, [{ sessionId: 's1' }]);
  // 面板不再有「新建会话」行 —— 载荷不得再带 `allowNewSession`
  // （新会话入口统一为 `/new`；Rust 侧移除缺省补行逻辑）。
  assert.equal('allowNewSession' in payload, false, 'no new-session row flag any more');
});

test('/sessions 是 /resume 的别名：同一注册入口、同一守卫、同一 picker 寿命', async () => {
  // 用户反馈：`/sessions` 才是直觉词。别名不复制第二套行为 ——
  // 两个 token 各自注册、共享同一个 handler（守卫 + 打开 + 反馈文案一份）。
  const pushed: PresentationEvent[] = [];
  const queueHint = evaluateResumeGuard({ ...clear, queueSize: 1 })!;
  let hint: string | null = queueHint;
  let superseded = false;
  const bridge = new CommandBridge(
    (e) => pushed.push(e),
    () => {},
    {
      displayPickerEvent: () => ({ seq: 0xffffffff, kind: 'display_picker', payload: {}, control: true }),
      statusPickerEvent: () => ({ seq: 0xffffffff, kind: 'status_picker', payload: {}, control: true }),
      screenModeEvent: () => ({ seq: 0xffffffff, kind: 'screen_mode', payload: {}, control: true }),
      expandEvent: () => ({ seq: 0xffffffff, kind: 'expand', payload: {}, control: true }),
      rewindPickerEvent: () => ({ seq: 0xffffffff, kind: 'rewind_picker', payload: {}, control: true }),
      modelPickerEvent: () => ({ seq: 0xffffffff, kind: 'model_picker', payload: {}, control: true }),
      permissionPickerEvent: () => ({ seq: 0xffffffff, kind: 'permission_picker', payload: {}, control: true }),
      resumeGuardHint: () => hint,
      resumePickerEvent: async () => {
        if (superseded) throw new DOMException('superseded', 'AbortError');
        return {
          seq: 0xffffffff,
          kind: 'resume_picker',
          payload: { sessions: [{ sessionId: 's1' }], prompt: 'p' },
          control: true,
        };
      },
    },
  );
  const runtime = fakeRuntime();
  bridge.install({ commands: runtime, on: () => () => false }, agentForBridge);
  const names = runtime.list(agentForBridge).map((c) => c.name);
  assert.ok(names.includes('resume'), '/resume 保持兼容');
  assert.ok(names.includes('sessions'), '/sessions 进同一 registry（可发现/可补全）');

  // 守卫拒绝：两条命令给同一句中性提示，都不推 picker。
  for (const token of ['/resume', '/sessions']) {
    const refused = await bridge.execute({ commands: runtime }, agentForBridge, token);
    assert.deepEqual(refused, { kind: 'executed', text: queueHint, outcome: 'error' }, `${token} 同一守卫`);
  }
  assert.equal(
    pushed.filter((e) => e.kind === 'resume_picker').length,
    0,
    '守卫拒绝时两条命令都不开面板',
  );

  // 守卫通过：同一条打开路径、同一份成功文案。
  hint = null;
  const byResume = await bridge.execute({ commands: runtime }, agentForBridge, '/resume');
  const bySessions = await bridge.execute({ commands: runtime }, agentForBridge, '/sessions');
  assert.deepEqual(bySessions, byResume, '打开反馈与 /resume 完全一致');
  superseded = true;
  const cancelled = await bridge.execute({ commands: runtime }, agentForBridge, '/resume');
  assert.deepEqual(cancelled, byResume, 'a cancelled read cannot publish an error over the current picker');
  assert.equal(
    pushed.filter((e) => e.kind === 'resume_picker').length,
    2,
    '两条命令各开一次同一个会话选择面板',
  );
});


test('resume-apply：保留臂（提交队列）拒绝 → 只推 command_result 提示，绝不重启；忙态（回合在跑）放行', () => {
  const harness = makeHarness({ agentStatus: 'idle' });
  Object.assign(harness.state.handle!.agent, { inbox: { nextStep: [], nextTurn: [{ id: 'held' }] } });
  handleAction(harness.ctx, harness.config, harness.state, harness.logger, {
    type: 'resume-apply',
    sessionId: 'session-target',
  } as TuiAction);
  const hints = harness.pushed.filter((e) => e.kind === 'command_result');
  assert.equal(hints.length, 1, 'one neutral required-action hint');
  assert.match((hints[0]!.payload as { text: string }).text, /提交队列/);
  assert.equal(harness.state.disposed, false, 'no teardown ran');
  assert.equal(harness.state.restartBusy, false);

  const steer = makeHarness({ agentStatus: 'running' });
  const active = steer.state.activeSessionId;
  Object.assign(steer.state.handle!.agent, { inbox: { nextStep: [{ id: 'steer' }], nextTurn: [] } });
  handleAction(steer.ctx, steer.config, steer.state, steer.logger, {
    type: 'resume-apply', sessionId: 'session-target',
  });
  assert.equal(steer.state.activeSessionId, active);
  assert.equal(steer.state.restartBusy, false);
  assert.deepEqual(steer.pushed.map(e => e.kind), ['command_result']);
  assert.match((steer.pushed[0]!.payload as { text: string }).text, /提交队列/);

  // 忙态臂退役 —— 回合在跑不再拒绝（放行后走切换路径；此处只钉守卫
  // 输入面：agent running → resumeGuardHint 为 null）。
  const busy = makeHarness({ agentStatus: 'running' });
  assert.equal(resumeGuardHint(busy.ctx, busy.state), null, '回合在跑 → 守卫放行');
});

test('N-V0：status=idle 但 durable 回合未关账（turn/start 无 turn/end）→ S5b 臂退役，切换放行、源回合零 cancel', async () => {
  // 历史钉（V- → switch g2）的 改写：step/end 已
  // 落盘、turn/end 缺席的窗口里 agent.status 读作 idle。当年守卫据 durable
  // 边界拒绝； 保活切换落地后「切走取消源回合」的丢工作根因已拆除
  // （切走零 cancel），该臂随 退役 —— 现在同一窗口切换放行，且源回合
  // 零 cancel（保活合同，与 /new 同守卫同批放开）。
  const harness = makeHarness({ agentStatus: 'idle' });
  let cancelled = 0;
  const source = harness.state.handle!.agent as unknown as { status: string; cancel(): void; session: { snapshotEvents(): unknown[] } };
  source.cancel = () => {
    cancelled += 1;
  };
  bindTestWindow(harness.state, { handle: { agent: source, dispose: async () => {} } as unknown as AgentHandle });
  source.session.snapshotEvents = () => [
    { type: 'user/message' },
    { type: 'turn/start' },
    { type: 'step/start' },
    { type: 'assistant/message' },
    { type: 'step/end' },
  ];
  const ctxWithAgents = {
    ...harness.ctx,
    get: (name: string): unknown => {
      if (name === 'agents') {
        return {
          create: async () => ({ agent: source, dispose: async () => {} }),
        };
      }
      if (name === 'sessionPersistence') {
        return { list: async () => [] };
      }
      return undefined;
    },
  } as unknown as Context;
  harness.state.callbacks = composeRuntimeCallbacks(ctxWithAgents, harness.config, harness.state, harness.logger);
  await switchIntoSession(ctxWithAgents, harness.config, harness.state, harness.logger, undefined);
  assert.equal(cancelled, 0, '切走零 cancel —— 保活合同（源回合跨切换存续）');
  assert.ok(harness.pushed.some((e) => e.kind === 'session_reset'), 'durable 开放边界不再拒绝 /new');
  assert.equal(harness.state.disposed, false);
  // 配平后（正常完成 / Esc 取消均会写 turn/end）同样放行 —— 退役臂两态一致。
  source.session.snapshotEvents = () => [
    { type: 'user/message' },
    { type: 'turn/start' },
    { type: 'step/start' },
    { type: 'assistant/message' },
    { type: 'step/end' },
    { type: 'turn/end' },
  ];
  await switchIntoSession(ctxWithAgents, harness.config, harness.state, harness.logger, undefined);
  assert.equal(cancelled, 0);
  assert.ok(harness.pushed.filter((e) => e.kind === 'session_reset').length >= 2, '配平态同样放行');
});

test('resume-apply 全序（批 5 S2）：flush→登记活会话表→重绑目标→enterChat 重放；源句柄零 cancel 零 dispose', async () => {
  const harness = makeHarness({});
  const calls = { cancel: 0, flush: 0, oldDispose: 0, startTui: 0 };
  const resumed: string[] = [];
  // The native TUI stays alive across an in-process switch: neither dispose
  // (terminal restore) nor a second startTui may fire.
  const native: NativeBinding = {
    startTui: () => {
      calls.startTui += 1;
    },
    pushEvents: (batch) => harness.pushed.push(...batch),
    dispose: () => {
      calls.oldDispose += 1;
    },
  };
  harness.state.native = native;
  const cancellableAgent = makeFakeAgent({
    status: 'idle',
    onCancel: () => {
      calls.cancel += 1;
    },
  });
  bindTestWindow(harness.state, { handle: { agent: cancellableAgent, dispose: async () => {} } as unknown as AgentHandle });
  const targetAgent = makeFakeAgent({ agentId: 'agent-target', sessionId: 'session-target' });
  const ctxWithAgents = {
    ...harness.ctx,
    get: (name: string): unknown => {
      if (name === 'agents') {
        return {
          resume: async (opts: { resumeSessionId: string }) => {
            resumed.push(String(opts.resumeSessionId));
            return { agent: targetAgent, dispose: async () => {} };
          },
          create: async () => {
            throw new Error('create must not run on the happy path');
          },
        };
      }
      if (name === 'sessionPersistence') {
        return {
          list: async () => [{ id: 'session-target' }, { id: 'session-source' }],
        };
      }
      return undefined;
    },
  } as unknown as Context;
  harness.state.sessions = {
    flush: async () => {
      calls.flush += 1;
    },
    get: () => undefined,
    list: () => [],
  } as unknown as RuntimeState['sessions'];

  harness.state.callbacks = composeRuntimeCallbacks(ctxWithAgents, harness.config, harness.state, harness.logger);
  await switchIntoSession(ctxWithAgents, harness.config, harness.state, harness.logger, 'session-target');

  assert.deepEqual(resumed, ['session-target'], 'target resumed via the strict createOrResumeAgent seam');
  assert.equal(calls.cancel, 0, '批 5 S2（G2/AC1）：切走零 cancel —— 源回合驱动不被触碰');
  assert.equal(calls.flush, 1, 'source session flushed before register (落盘合同不变，PRD §3.1)');
  assert.equal(calls.oldDispose, 0, 'native TUI never disposed — no terminal restore on a switch (PRD §6.1)');
  assert.equal(calls.startTui, 0, 'no second startTui — the TUI stays alive');
  assert.equal(harness.state.disposed, false);
  assert.equal(harness.state.inputStopped, false, 'input restored after rebind');
  assert.equal(harness.state.tuiReady, true);
  assert.equal((harness.state.handle!.agent as unknown as { id: string }).id, 'agent-target');
  const resets = harness.pushed.filter((e) => e.kind === 'session_reset');
  assert.equal(resets.length, 1, 'enterChat replay opens with session_reset');
  assert.equal(
    (resets[0]!.payload as { sessionSwitch?: boolean }).sessionSwitch,
    true,
    'the switch reset carries sessionSwitch so Rust swaps the per-session draft',
  );
  assert.ok(harness.pushed.some((e) => e.kind === 'chat_start'));
  const results = harness.pushed
    .filter((e) => e.kind === 'command_result')
    .map((e) => (e.payload as { text?: string }).text);
  assert.ok(
    results!.some((text) => /已切换到会话 session-target|Switched to session session-target/.test(text ?? '')),
    'visible success feedback (locale-aware: enterChat resolves the UI locale)',
  );
});

test('resume-apply admission：目标=当前会话 / live collision / 不在 persistence → fail-closed 不切换', async () => {
  setUiLocale('zh');
  const base = async (target: string, persistenceList: { id: string }[] | undefined, liveHit: boolean) => {
    const harness = makeHarness({});
    let resumed = 0;
    const ctxWithAgents = {
      ...harness.ctx,
      get: (name: string): unknown => {
        if (name === 'agents') {
          return {
            resume: async () => {
              resumed += 1;
              return { agent: makeFakeAgent({ sessionId: target }), dispose: async () => {} };
            },
          };
        }
        if (name === 'sessionPersistence' && persistenceList !== undefined) {
          return { list: async () => persistenceList };
        }
        return undefined;
      },
    } as unknown as Context;
    harness.state.sessions = {
      flush: async () => {},
      get: () => (liveHit ? ({}) : undefined),
      list: () => [],
    } as unknown as RuntimeState['sessions'];
    await switchIntoSession(ctxWithAgents, harness.config, harness.state, harness.logger, target);
    return { harness, resumed };
  };

  // 目标 = 当前会话：中性拒绝，零切换。
  const self = await base('session-1', [{ id: 'session-1' }], false);
  assert.equal(self.resumed, 0);
  // live collision：目标仍在 live store（非当前句柄）→ fail-closed。
  const live = await base('session-live', [{ id: 'session-live' }], true);
  assert.equal(live.resumed, 0);
  assert.match(
    live.harness.pushed.filter((e) => e.kind === 'command_result').map((e) => (e.payload as { text?: string }).text).join('\n'),
    /正被占用/,
  );
  // persistence 候选缺失：fail-closed（冻结前拒绝）。
  const missing = await base('session-ghost', [{ id: 'session-other' }], false);
  assert.equal(missing.resumed, 0);
  assert.match(
    missing.harness.pushed.filter((e) => e.kind === 'command_result').map((e) => (e.payload as { text?: string }).text).join('\n'),
    /不在持久化存储中/,
  );
});

test('resume 失败 → rollback 重绑**活的** source 句柄（零 persistence resume，全量 rebind）', async () => {
  setUiLocale('zh');
  const harness = makeHarness({});
  const resumed: string[] = [];
  const sourceAgent = makeFakeAgent({ agentId: 'agent-source', sessionId: 'session-source' });
  bindTestWindow(harness.state, { handle: { agent: sourceAgent, dispose: async () => {} } as unknown as AgentHandle });
  bindTestWindow(harness.state, { session: (sourceAgent as unknown as { session: { id: string } }).session as never });
  const targetAgent = makeFakeAgent({ agentId: 'agent-target', sessionId: 'session-target' });
  const sourceRebound = makeFakeAgent({ agentId: 'agent-source-2', sessionId: 'session-source' });
  const ctxWithAgents = {
    ...harness.ctx,
    get: (name: string): unknown => {
      if (name === 'agents') {
        return {
          resume: async (opts: { resumeSessionId: string }) => {
            resumed.push(String(opts.resumeSessionId));
            if (opts.resumeSessionId === 'session-target') {
              throw new Error('torn persistence');
            }
            // Rollback re-resume of the source returns a fresh handle.
            return { agent: sourceRebound, dispose: async () => {} };
          },
        };
      }
      if (name === 'sessionPersistence') {
        return { list: async () => [{ id: 'session-target' }, { id: 'session-source' }] };
      }
      return undefined;
    },
  } as unknown as Context;
  harness.state.sessions = {
    flush: async () => {},
    get: () => undefined,
    list: () => [],
  } as unknown as RuntimeState['sessions'];
  // enterChat binds state.session from the agent; pre-seed for the source.
  bindTestWindow(harness.state, { session: (sourceAgent as unknown as { session: unknown }).session as never });
  harness.state.callbacks = composeRuntimeCallbacks(ctxWithAgents, harness.config, harness.state, harness.logger);
  await switchIntoSession(ctxWithAgents, harness.config, harness.state, harness.logger, 'session-target');

  assert.deepEqual(
    resumed,
    ['session-target'],
    '批 5 S2（合同 6 机制改写）：rollback 不走 persistence resume —— source 恒活，只重绑',
  );
  assert.equal(
    harness.state.handle!.agent,
    sourceAgent,
    'rollback 重绑的是**同一个**活 source 句柄（身份不变，非 re-resume 的新句柄）',
  );
  assert.equal(harness.state.inputStopped, false, 'input restored after rollback rebind');
  assert.equal(harness.state.disposed, false, 'no fatal teardown on a recovered rollback');
  const results = harness.pushed
    .filter((e) => e.kind === 'command_result')
    .map((e) => (e.payload as { text?: string }).text);
  assert.ok(
    results!.some((text) =>
      /会话切换失败，已回到原会话|Session switch failed; returned to the original session/.test(text ?? ''),
    ),
    'rollback feedback (locale-aware)',
  );
});


test('resume admission freezes immediately and rechecks work that started during persistence lookup', async () => {
  setUiLocale('zh');
  const h = makeHarness();
  let finishList!: (headers: {id: string}[]) => void;
  const listed = new Promise<{id: string}[]>((resolve) => { finishList = resolve; });
  let cancelled = 0;
  const source = h.state.handle!.agent as unknown as {status: string; cancel(): void};
  source.cancel = () => { cancelled += 1; };
  const ctx = {...h.ctx, get: (name: string) => name === 'sessionPersistence'
    ? {list: () => listed} : undefined} as unknown as Context;
  h.state.callbacks = composeRuntimeCallbacks(ctx, h.config, h.state, h.logger);
  const switching = switchIntoSession(ctx, h.config, h.state, h.logger, 'target');
  assert.equal(h.state.inputStopped, true);
  assert.equal(h.state.restartBusy, true);
  const concurrent = switchIntoSession(ctx, h.config, h.state, h.logger, 'other');
  await concurrent;
  assert.equal(h.state.restartBusy, true, 'a refused concurrent call cannot release the first lock');
  source.status = 'running';
  finishList([{id:'target'}]);
  await switching;
  assert.equal(cancelled, 0, 'newly busy source must not be cancelled');
  assert.equal(h.state.inputStopped, false);
  assert.equal(h.state.restartBusy, false);
});

test('resume rejection acknowledges the input latch without replacing the source', async () => {
  const h = makeHarness({ agentStatus: 'running' });
  Object.assign(h.state.handle!.agent, { inbox: { nextStep: [], nextTurn: [{ id: 'held' }] } });
  handleAction(h.ctx,h.config,h.state,h.logger,{type:'resume-apply',sessionId:'target'});
  await new Promise<void>((resolve) => setImmediate(resolve));
  assert.ok(h.pushed.some(e => e.kind === 'resume_complete'));
  assert.ok(!h.pushed.some(e => e.kind === 'session_reset'));
});

test('English resume guard and queue feedback use the chosen locale', async () => {
  setUiLocale('en');
  try {
    assert.match(evaluateResumeGuard({agentRunning:true,durableTurnOpen:true,
      runningBackgroundJobs:2,queueSize:0,pendingApprovals:1,pendingQuestions:1,
      transitionInProgress:false}) ?? '', /^$/, 'busy inputs alone yield null in en too');
    const h=makeHarness();
    handleAction(h.ctx,h.config,h.state,h.logger,{type:'queue-edit',submissionId:'gone',snapshotId:1});
    const text=h.pushed.filter(e => e.kind==='command_result')
      .map(e => (e.payload as {text?:string}).text).join(' ');
    assert.match(text,/cannot be edited/);
    assert.doesNotMatch(text,/\p{Script=Han}/u);
  } finally { setUiLocale('zh'); }
});

for (const saving of ['display', 'language', 'status'] as const) {
  for (const interruption of ['switch', 'teardown'] as const) {
    test(`${saving} save completion after ${interruption} cannot mutate or acknowledge the new binding`, async () => {
      const h = makeHarness();
      let release!: () => void;
      const pending = new Promise<void>(resolve => { release = resolve; });
      const effects: string[] = [];
      bindTestWindow(h.state, {
        configStore: new ConfigStore({
          get: () => ({ language: 'en' }),
          readUserSection: () => ({}),
          update: () => pending,
          replaceDisplayPreset: () => pending,
        }, () => undefined),
        recomputeConfigs: () => { effects.push('source-recompute'); },
      });
      const address = {
        sessionId: h.state.activeSessionId!,
        generation: h.state.transitionCoordinator.generation,
        requestId: '1',
      };
      const action: TuiAction = saving === 'status'
        ? { ...address, type: 'config-save', scope: 'status', values: { user: { fields: {
            context: { base: {}, desired: false },
          } } } }
        : saving === 'language'
          ? { ...address, type: 'config-save', scope: 'settings', values: { user: { fields: {
              language: { desired: 'en', base: null },
            } } } }
          : { ...address, type: 'config-save', scope: 'display', values: { user: { fields: {
              preset: { base: {}, desired: 'default' },
            } } } };
      handleAction(h.ctx, h.config, h.state, h.logger, action);
      await new Promise<void>(resolve => setImmediate(resolve));
      if (interruption === 'switch') {
        const target = makeFakeAgent({ sessionId: 'target' });
        bindTestWindow(h.state, { handle: { agent: target } as unknown as AgentHandle });
        bindTestWindow(h.state, { session: target.session as unknown as RuntimeState['session'] });
        bindTestWindow(h.state, {
          configStore: new ConfigStore(null, () => undefined),
          recomputeConfigs: () => { effects.push('target-recompute'); },
        });
      } else {
        h.state.disposed = true;
        bindTestWindow(h.state, { configStore: null });
        bindTestWindow(h.state, { recomputeConfigs: null });
      }
      release();
      await new Promise<void>(resolve => setImmediate(resolve));
      assert.deepEqual(effects, []);
      assert.ok(!h.pushed.some(event => event.kind === 'command_result'));
    });
  }
}

test('session reset delivery failure rolls back instead of committing an invisible target', async () => {
  const h = makeHarness();
  const source = h.state.handle!.agent;
  bindTestWindow(h.state, { handle: { agent: source, dispose: async () => {} } });
  const target = makeFakeAgent({ agentId: 'target', sessionId: 'target' });
  const resumed: string[] = [];
  let targetDisposed = false;
  let failReset = true;
  h.state.native = {
    startTui() {}, dispose() {},
    pushEvents(batch) {
      if (failReset && batch.some(event => event.kind === 'session_reset')) {
        failReset = false;
        throw new Error('reset delivery failed');
      }
      h.pushed.push(...batch);
    },
  };
  const ctx = {
    ...h.ctx,
    get(name: string) {
      if (name === 'agents') return { resume: async ({ resumeSessionId }: { resumeSessionId: string }) => {
        resumed.push(resumeSessionId);
        return resumeSessionId === 'target'
          ? { agent: target, dispose: async () => { targetDisposed = true; } }
          : { agent: source, dispose: async () => {} };
      } };
      return undefined;
    },
  } as unknown as Context;
  h.state.callbacks = composeRuntimeCallbacks(ctx, h.config, h.state, h.logger);
  await switchIntoSession(ctx, h.config, h.state, h.logger, 'target');
  assert.deepEqual(resumed, ['target'], 'rollback rebinds the living source (zero persistence resume)');
  assert.equal(targetDisposed, true);
  assert.equal(h.state.handle!.agent, source);
  assert.equal(h.state.inputStopped, false);
  assert.equal(h.pushed.filter(event => event.kind === 'session_reset').length, 1);
  h.state.disposeSnapshotTimer?.();
});

test('persisted locale precedes registration and /reload alone refreshes the current command descriptions', async () => {
  setUiLocale('zh');
  const h = makeHarness();
  bindTestWindow(h.state, { handle: { agent: h.state.handle!.agent, dispose: async () => {} } });
  const runtime = fakeRuntime();
  // 0.1.7-rc.2 settings seam: the persisted language lives in the plugin's
  // volatile config reference; the change notification is the host's
  // `settings/document-updated` event (no scope watch any more).
  let language = 'en';
  let documentUpdated: ((ns: unknown, revision: number) => void) | undefined;
  const config = {
    ...h.config,
    language: { get: () => language },
  } as unknown as typeof h.config;
  const ctx = {
    ...h.ctx,
    on(name: string, listener: (ns: unknown, revision: number) => void) {
      if (name === 'settings/document-updated') documentUpdated = listener;
      return () => {};
    },
    settings: {
      describe: () => [{ ns: 'dsh-build', revision: 1, user: { language } }],
      update: async () => {},
    },
    get(name: string) {
      if (name === 'commands') return runtime;
      if (name === 'agents') return { resume: async () => ({
        agent: makeFakeAgent({ agentId: 'target', sessionId: 'target' }), dispose: async () => {},
      }) };
      return undefined;
    },
  } as unknown as Context;
  h.state.callbacks = composeRuntimeCallbacks(ctx, config, h.state, h.logger);
  await switchIntoSession(ctx, config, h.state, h.logger, 'target');
  const english = runtime.registry.get('exit')!.description;
  assert.match(english, /Quit/);
  language = 'zh';
  documentUpdated?.('dsh-build', 1);
  assert.equal(runtime.registry.get('exit')!.description, english);
  const agent = h.state.handle!.agent;
  const before = agent.session.snapshotEvents();
  const reload = await h.state.commandBridge!.execute({ commands: runtime }, agent, '/reload');
  assert.deepEqual(reload, { kind: 'executed', text: '已更新当前会话设置', outcome: 'success' });
  assert.equal(h.state.handle!.agent, agent);
  assert.deepEqual(agent.session.snapshotEvents(), before);
  assert.match(runtime.registry.get('exit')!.description, /退出/);
  assert.notEqual(runtime.registry.get('exit')!.description, english);
  h.state.disposeSnapshotTimer?.();
});


test('E1 composed callbacks route native input and model/effort commands across a chat rebind', async () => {
  const h = makeHarness();
  const commands = fakeRuntime();
  const ctx = { ...h.ctx, get: (name: string) => name === 'commands' ? commands : undefined } as unknown as Context;
  const callbacks = composeRuntimeCallbacks(ctx, h.config, h.state, h.logger);
  const routed: unknown[][] = [];
  h.state.callbacks = {
    onAction: callbacks.onAction,
    modelDirectSwitch: (name, effort) => {
      routed.push(['model', name, effort]);
      return callbacks.modelDirectSwitch(name, effort);
    },
    effortCommand: (arg) => {
      routed.push(['effort', arg]);
      return callbacks.effortCommand(arg);
    },
    thinkingCommand: (mode) => {
      routed.push(['thinking', mode]);
      return callbacks.thinkingCommand(mode);
    },
  };
  let onAction: ((action: TuiAction) => void) | undefined;
  let starts = 0;
  h.state.native = {
    startTui: (options) => { starts += 1; onAction = options.onAction; },
    pushEvents: (batch) => h.pushed.push(...batch),
    dispose() {},
  };
  h.state.tuiReady = false;
  try {
    await enterChat(ctx, h.config, h.state, h.logger, h.state.handle!, false);
    assert.equal(starts, 1);
    assert.equal(onAction, callbacks.onAction, 'native input receives the composed callback');
    onAction!({ type: 'resync', fromSeq: 0, ...h.state.deliveredWindow!, origin: { ...h.state.deliveredWindow!, pane: 'main' } });
    assert.equal(h.pushed.at(-1)?.kind, 'resync', 'native callback reaches the existing dispatcher');
    for (const line of ['/model example high', '/effort low']) {
      const result = await h.state.commandBridge!.execute({ commands }, h.state.handle!.agent, line);
      assert.equal(result.kind, 'executed');
      assert.ok('outcome' in result && result.outcome === 'error', 'the existing unavailable-service outcome survives routing');
    }
    assert.deepEqual(routed, [['model', 'example', 'high'], ['effort', 'low']]);
    disposeChatBindings(h.state);
    const target = makeFakeAgent({ agentId: 'new-agent', sessionId: 'new-session' });
    (target.session as {seq: number}).seq = 10;
    await enterChat(ctx, h.config, h.state, h.logger, { agent: target, dispose: async () => {} } as unknown as AgentHandle, true);
    assert.equal(starts, 1, 'rebind keeps the native TUI and process callback');
    onAction!({ type: 'resync', fromSeq: 0, ...h.state.deliveredWindow!, origin: { ...h.state.deliveredWindow!, pane: 'main' } });
    assert.equal(h.pushed.at(-1)?.sessionId, 'new-session', 'the retained callback reads the delivered session');
    await h.state.commandBridge!.execute({ commands }, h.state.handle!.agent, '/model second');
    assert.deepEqual(routed.at(-1), ['model', 'second', undefined]);
  } finally {
    await teardown(h.state, {kind:'disposed'}, h.logger);
  }
});

test('a failed direct start unwinds the freshly created live entry', async () => {
  const h = makeHarness();
  const ctx = { ...h.ctx, get: (name: string) => name === 'commands' ? fakeRuntime() : undefined } as unknown as Context;
  h.state.callbacks = composeRuntimeCallbacks(ctx, h.config, h.state, h.logger);
  h.state.native = {
    startTui: () => { throw new Error('start boom'); },
    pushEvents: (batch) => h.pushed.push(...batch),
    dispose() {},
  };
  h.state.tuiReady = false;
  // A session the live table does not know yet: this direct start creates its
  // entry, and a failed start must unwind it instead of leaving it behind.
  const fresh = makeFakeAgent({ agentId: 'fresh-agent', sessionId: 'fresh-session' });
  const handle = { agent: fresh, dispose: async () => {} } as unknown as AgentHandle;
  assert.equal(liveTableOf(h.state).has('fresh-session'), false, 'the fresh session is not in the live table yet');
  try {
    const started = await enterChat(ctx, h.config, h.state, h.logger, handle, false);
    assert.equal(started, false, 'the failed direct start is refused');
    assert.equal(liveTableOf(h.state).has('fresh-session'), false, 'the freshly created entry is unwound, not left behind until dispose');
  } finally {
    await teardown(h.state, { kind: 'disposed' }, h.logger);
  }
});

// 根因： 起 unbind 把命令注册当「存活面」留驻在进程级共享 commands
// registry；下一个冷目标 enterChat 再 install 时宿主 dsh-commands 抛
// `command "exit" is already registered` → rebindTarget 失败 → 整场切换回滚
// （四个 PTY 腿全红的根因）。本钉：unbind 拆注册、重绑重装、共享 registry
// 上任意次重绑后同名命令恰一份 live 注册。

test('S5b 切换修复：unbind 拆命令注册、跨会话重绑重装 —— 共享 registry 同名命令恒恰一份', async () => {
  const h = makeHarness();
  const commands = fakeRuntime();
  const ctx = { ...h.ctx, get: (name: string) => name === 'commands' ? commands : undefined } as unknown as Context;
  h.state.callbacks = composeRuntimeCallbacks(ctx, h.config, h.state, h.logger);
  h.state.tuiReady = false;
  try {
    const sourceHandle = h.state.handle!;
    await enterChat(ctx, h.config, h.state, h.logger, sourceHandle, false);
    assert.ok(commands.registry.has('exit'), 'bind #1 注册命令');
    const firstDef = commands.registry.get('exit');

    // 切走的 registerSource 相位 = unbind：注册拆除（回归前此处留驻 → 下一
    // 个 enterChat 撞 duplicate），桥对象与存活面留驻条目。
    const entry = liveTableOf(h.state).get('session-1')!;
    unbindChatWindow(h.state, entry);
    assert.equal(commands.registry.has('exit'), false, 'unbind 拆注册');
    assert.ok(entry.commandBridge !== null, '桥对象随条目留驻（切回重用）');

    // 冷目标 enterChat（回归场景：第二次安装）→ 注册成功，不再 duplicate。
    const target = makeFakeAgent({ agentId: 'agent-2', sessionId: 'session-2' });
    await enterChat(ctx, h.config, h.state, h.logger, { agent: target, dispose: async () => {} } as unknown as AgentHandle, true);
    assert.ok(commands.registry.has('exit'), 'bind #2 在共享 registry 注册成功');
    assert.notEqual(commands.registry.get('exit'), firstDef, 'live 注册是当前窗口的定义');

    // 切回 source（重绑活条目）→ 重装注册，仍恰一份。
    await enterChat(ctx, h.config, h.state, h.logger, sourceHandle, true);
    assert.ok(commands.registry.has('exit'), '切回重装注册');
    assert.equal([...commands.registry.values()].filter((c) => c.name === 'exit').length, 1, '同名命令恰一份 live 注册');
  } finally {
    await teardown(h.state, { kind: 'disposed' }, h.logger);
  }
});

test('M4 direct-start shared tail: work surfaces install, first status snapshot before the 1s timer, no session_reset', async () => {
  const h = makeHarness();
  h.state.callbacks = composeRuntimeCallbacks(h.ctx, h.config, h.state, h.logger);
  // Raw-mode console ownership has its own test. Keep this direct-start tail
  // guard from patching the test runner's stdout protocol by pre-seeding the
  // guard (installConsoleCapture is then the production no-op).
  h.state.consoleCapture = { buffered: () => 0, pendingChars: () => 0, release: () => {} };
  try {
    const entered = await enterChat(h.ctx, h.config, h.state, h.logger, h.state.handle!, false);
    assert.equal(entered, true);
    assert.notEqual(h.state.workSurfaces, null, 'the shared tail installs work surfaces on the direct path');
    // The 1s snapshot timer is not the source of the first frame: the shared
    // tail awaits git/session reads and pushes status_snapshot right away.
    await new Promise((resolve) => setTimeout(resolve, 50));
    assert.ok(
      h.pushed.some((event) => event.kind === 'status_snapshot'),
      'the shared tail pushes the first status_snapshot before the 1s timer',
    );
    assert.equal(
      h.pushed.filter((event) => event.kind === 'session_reset').length,
      0,
      'a direct start is not a rebind: no session_reset is emitted',
    );
  } finally {
    await teardown(h.state, { kind: 'disposed' }, h.logger);
  }
});
