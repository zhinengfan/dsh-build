/**
 * 覆盖：
 * - 真会话归档成功 → 调官方 seam + 立即重推列表（行态与归档集不得漂移）；
 * 当前会话不可归档（用户改定：当前行回到列表，但不是归档目标）；
 * - 服务缺失/未初始化 → 降级：不隐藏、不报错、不提供动作；
 * - 归档集读取失败 → fail-open（绝不因为一次读失败把行藏掉）；
 * - 宿主拒绝 → 在面板里作答，绝不吞掉；活跃拒绝按活动类别呈现，但分类是
 *   双条件核对（收紧）：`WorkspaceActiveSessionError`
 *   类名（实例 name/构造器名双载体，复用 hostErrorName）**且** activity 列表
 *   非空 —— 缺一即走通用失败，恰好带 activity 形状的其它错误不误报。
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { Context, Logger } from '@deepseek-ai/cordis';
import type { AgentHandle } from '@deepseek-ai/dsh-agent';

import { archivedSessionIdsOf, handleAction } from '../src/index.js';
import type { RuntimeState } from '../src/index.js';
import { setUiLocale } from '../src/i18n.js';
import { AgentTransitionCoordinator } from '../src/runtime/agent-transition.js';
import type { ExitDrafts, NativeBinding, PluginConfig, PresentationEvent, TuiAction } from '../src/types.js';
import { ensureLiveEntry } from '../src/runtime/live-entry.js';
import { adoptLegacyWindow, bindTestWindow, windowOf } from './helpers/window.js';

import { pickerObservation, pickerProjections, waitForResumePicker } from './helpers/resume-picker.js';
import { buildResumePickerControlEvent, liveResumeSnapshot } from '../src/runtime/resume-picker-runtime.js';

setUiLocale('zh');

function loggerStub(): Logger {
  return { info: () => {}, warn: () => {}, error: () => {}, debug: () => {} } as unknown as Logger;
}

interface Options {
  /** Detached log of the archive target (default: a real conversation). */
  blank?: boolean;
  targetEvents?: Array<{ type: string }> | 'unreadable';
  /** The workspace registry surface, or undefined when not composed. */
  registry?: unknown;
  /** Live session id + its in-process log (the guard reads it in-process). */
  liveSessionId?: string;
  liveEvents?: Array<{ type: string }>;
}

function makeHarness(options: Options = {}) {
  const pushed: PresentationEvent[] = [];
  const archiveCalls: string[] = [];
  const targetEvents: Array<{ type: string }> | 'unreadable' =
    options.targetEvents ?? [{ type: 'turn/start' }];
  const liveSessionId = options.liveSessionId ?? 'session-live';
  const liveEvents = options.liveEvents ?? [{ type: 'user/message' }];
  const registry =
    options.registry === undefined
      ? {
          archiveSession: async (id: unknown) => {
            archiveCalls.push(String(id));
          },
          archivedSessionIds: [],
        }
      : options.registry;
  const native: NativeBinding = {
    startTui: () => {},
    pushEvents: (batch) => pushed.push(...batch),
    dispose: () => {},
  };
  const ctx = {
    get: (name: string): unknown => {
      if (name === 'workspaceRegistry') return registry;
      if (name === 'sessionProjections') return pickerProjections;
      if (name === 'sessionQuery') {
        return {
          observeSession: async (id: string) => {
            if (targetEvents === 'unreadable') throw new Error('torn log');
            return pickerObservation(targetEvents.map((event) => ({ ...event, sessionId: id })), options.blank ?? false);
          },
        };
      }
      if (name === 'sessionPersistence') {
        return {
          list: async () => [
            { header: { id: 'session-target', createdAt: 100, cwd: '/tmp/workspace' } },
          ],
        };
      }
      return undefined;
    },
    on: () => () => false,
  } as unknown as Context;
  const state = {
    disposed: false,
    inputStopped: false,
    resyncRequested: false,
    sessions: { flush: async () => {}, get: () => undefined, list: () => [] },
    session: {
      id: liveSessionId,
      header: { cwd: '/tmp/workspace', id: liveSessionId },
      seq: liveEvents.length,
      snapshotEvents: () => liveEvents,
      append: () => {},
    },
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
    lastScreenMode: null,
    thinkingCollapsed: true,
    recomputeConfigs: null,
    restartBusy: false,
    inputLockRequestId: null,
    tuiReady: true,
    modelSelectionRef: { current: undefined, assembled: undefined },
    modelCatalogRevision: 0,
    permissionCatalogRevision: 0,
    disposePermissionCatalogWatch: null,
    disposeAdaptersWatch: null,
    lastSeq: 1,
    snapshotBuilder: null,
    disposeSnapshotTimer: null,
    workSurfaces: null,
    fileReferenceQuery: null,
    transitionCoordinator: new AgentTransitionCoordinator(),
  } as unknown as RuntimeState;
  adoptLegacyWindow(state);
  return {
    ctx,
    config: { batchDelayMs: 1 } as unknown as PluginConfig,
    state,
    logger: loggerStub(),
    pushed,
    archiveCalls,
  };
}

const archive = async (harness: ReturnType<typeof makeHarness>, sessionId = 'session-target', values?: ExitDrafts) => {
  await buildResumePickerControlEvent(harness.ctx, harness.state);
  const { snapshotId, revision } = liveResumeSnapshot(harness.state)!;
  const since = harness.pushed.length;
  handleAction(harness.ctx, harness.config, harness.state, harness.logger, {
    type: 'resume-archive', sessionId, snapshotId, revision, values,
  });
  return (await waitForResumePicker(harness.pushed, since))?.payload as
    { notice?: string; sessions?: unknown[] } | undefined;
};

test('草稿（无回合）被拒：不进 registry，面板内给出中性反馈', async () => {
  const harness = makeHarness({ blank: true, targetEvents: [{ type: 'permission/preset' }, { type: 'command/run' }] });
  const payload = await archive(harness);
  assert.deepEqual(harness.archiveCalls, [], '未开始回合的草稿不得进归档集（草稿守卫）');
  assert.match(payload?.notice ?? '', /不能归档/);
  assert.ok(Array.isArray(payload?.sessions), '被拒后仍重推列表（行态不变）');
});

test('真会话归档成功：调官方 seam + 立即重推列表（带 notice）', async () => {
  const harness = makeHarness();
  const payload = await archive(harness);
  assert.deepEqual(harness.archiveCalls, ['session-target']);
  assert.match(payload?.notice ?? '', /已归档会话 session-target/);
});

test('只保护归档目标和它的侧聊、成员、表单及未绑定输入', async () => {
  const id = 'session-target';
  for (const drafts of [
    { draftSessions: [id] },
    { draftSessions: ['side'], draftRoots: [id] },
    { draftSessions: ['team-member'], draftRoots: [id] },
    { formSessions: [id] },
  ]) {
    const h = makeHarness();
    const payload = await archive(h, id, drafts);
    assert.deepEqual(h.archiveCalls, []);
    assert.match(payload?.notice ?? '', /请先回到原会话/);
  }
  const other = makeHarness();
  await archive(other, id, { draftSessions: ['unrelated'], formSessions: ['other'] });
  assert.deepEqual(other.archiveCalls, [id]);
});

test('后台实例有工作或读不到状态时，归档不会先停止活动再调用宿主', async () => {
  const id = 'session-target';
  for (const reason of ['running', 'pending', 'unknown', 'claim', 'queue', 'request', 'unreadable']) {
    const h = makeHarness();
    const canceled: string[] = [];
    const message = { id: 'one', content: [] };
    const session = { id, seq: 0, snapshotEvents() {
      if (reason === 'unreadable') throw new Error('session closed');
      return reason === 'claim' ? [
        { type: 'agent/inbox/spliced', data: { target: 'next-turn', start: 0, inserted: [message] } },
        { type: 'agent/inbox/spliced', data: { target: 'next-turn', start: 0, inserted: [], removedCount: 1 } },
      ] : [];
    } };
    const entry = ensureLiveEntry(h.state, { agent: {
      id, session, status: reason === 'running' ? 'running' : 'idle',
      inbox: { nextTurn: reason === 'queue' ? [message] : [], nextStep: [] },
      cancel: () => canceled.push(id),
    } } as unknown as AgentHandle);
    if (reason === 'request') entry.approvalAnswerer = { pendingKeys: () => ['ask'] } as typeof entry.approvalAnswerer;
    if (reason === 'pending') entry.submissions.begin('preparing', 1);
    if (reason === 'unknown') entry.submissions.begin('held', 1).finish!({ acceptance: 'unknown' });
    const payload = await archive(h, id);
    assert.deepEqual(h.archiveCalls, [], reason);
    assert.deepEqual(canceled, []);
    assert.match(payload?.notice ?? '', /请先回到原会话/, reason);
  }
});

test('读不到日志 → 拒绝归档（草稿守卫不接受不确定）', async () => {
  const harness = makeHarness({ targetEvents: 'unreadable' });
  const payload = await archive(harness);
  assert.deepEqual(harness.archiveCalls, []);
  assert.match(payload?.notice ?? '', /无法读取会话 session-target/);
});

test('registry 未组合 → 降级：不报错、不隐藏、不提供动作', async () => {
  const harness = makeHarness({ registry: null });
  const payload = await archive(harness);
  assert.deepEqual(harness.archiveCalls, []);
  assert.match(payload?.notice ?? '', /归档不可用/);
  assert.equal(harness.state.disposed, false);
});

test('registry.archiveSession 抛错 → 拒绝并回显原因，不崩溃', async () => {
  const harness = makeHarness({
    registry: {
      archiveSession: async () => {
        throw new Error('storage offline');
      },
      archivedSessionIds: [],
    },
  });
  const payload = await archive(harness);
  assert.match(payload?.notice ?? '', /归档失败：storage offline/);
});

test('类名匹配但缺 activity 列表 → 通用失败路径（活跃分类双条件的另一半，C2 修复轮收紧）', async () => {
  // 无参 archiveSession 在活跃时抛 WorkspaceActiveSessionError 且什么都不写
  // （安装包 index.d.ts:200-213）；「未写入任何状态」的保证只属于这个宿主
  // 错误类 **且** 携带 activity 列表 —— 只匹配类名、没有可列类别时，走通用
  // 失败（带原始原因），不冒用活跃错误的保证。
  const harness = makeHarness({
    registry: {
      archiveSession: async () => {
        throw Object.assign(new Error('session has running work'), {
          name: 'WorkspaceActiveSessionError',
        });
      },
      archivedSessionIds: [],
    },
  });
  const payload = await archive(harness);
  assert.match(payload?.notice ?? '', /归档失败：session has running work/);
  assert.doesNotMatch(payload?.notice ?? '', /仍在运行/);
  assert.ok(Array.isArray(payload?.sessions), '被宿主拒绝后仍重推列表（行态不变）');
});

test('活跃拒绝带 activity 列表 → 面板按活动类别呈现（turn/job/subagent/schedule），不做 stopActivity', async () => {
  // 宿主合同：WorkspaceActiveSessionError 携带 activity（listener 序）；
  // B 簇裁决——面板列出类别即可，绝不代停。
  const harness = makeHarness({
    registry: {
      archiveSession: async () => {
        const error = new Error('session has running work');
        Object.assign(error, {
          name: 'WorkspaceActiveSessionError',
          activity: [
            { kind: 'turn' },
            { kind: 'job', items: [{ id: 'job-1', label: '跑测试' }] },
            { kind: 'subagent' },
            { kind: 'schedule' },
          ],
        });
        throw error;
      },
      archivedSessionIds: [],
    },
  });
  const payload = await archive(harness);
  assert.match(payload?.notice ?? '', /仍在运行/);
  assert.match(payload?.notice ?? '', /turn\/job\/subagent\/schedule/, '活动类别按序列出');
  assert.match(payload?.notice ?? '', /未写入任何状态/, '归档未发生');
  assert.ok(Array.isArray(payload?.sessions), '行态不变');
});

test('活跃拒绝的类载体（子类未设实例 name）+ activity → 仍按活动类别呈现', async () => {
  // hostErrorName 的双载体判别：实例 name 继承 'Error' 时由构造器名兜底 ——
  // 官方错误类的 class-carrier 形态也要被认出（正例的另一半载体）。
  const harness = makeHarness({
    registry: {
      archiveSession: async () => {
        class WorkspaceActiveSessionError extends Error {}
        const error = new WorkspaceActiveSessionError('session has running work');
        (error as { activity?: unknown }).activity = [{ kind: 'turn' }, { kind: 'job' }];
        throw error;
      },
      archivedSessionIds: [],
    },
  });
  const payload = await archive(harness);
  assert.match(payload?.notice ?? '', /仍在运行/);
  assert.match(payload?.notice ?? '', /turn\/job/);
  assert.match(payload?.notice ?? '', /未写入任何状态/, '归档未发生');
});

test('非活跃错误恰带 activity 形状 → 通用失败路径（不误报「未写入任何状态」）', async () => {
  // 反例：activity 形状不构成分类依据 —— 「未写入」保证只属于
  // WorkspaceActiveSessionError，其它错误带同样的字段也走通用失败并回显
  // 原始原因。
  const harness = makeHarness({
    registry: {
      archiveSession: async () => {
        throw Object.assign(new Error('quota exceeded'), { activity: [{ kind: 'turn' }] });
      },
      archivedSessionIds: [],
    },
  });
  const payload = await archive(harness);
  assert.match(payload?.notice ?? '', /归档失败：quota exceeded/);
  assert.doesNotMatch(payload?.notice ?? '', /仍在运行/);
  assert.ok(Array.isArray(payload?.sessions), '行态不变');
});

test('类名匹配但 activity 列表为空 → 通用失败路径（活跃分类要求 activity 非空）', async () => {
  const harness = makeHarness({
    registry: {
      archiveSession: async () => {
        throw Object.assign(new Error('session has running work'), {
          name: 'WorkspaceActiveSessionError',
          activity: [],
        });
      },
      archivedSessionIds: [],
    },
  });
  const payload = await archive(harness);
  assert.match(payload?.notice ?? '', /归档失败：session has running work/);
  assert.doesNotMatch(payload?.notice ?? '', /仍在运行/);
});

test('当前会话不是归档目标：显式拒绝、零宿主写（2026-11-05 用户改定）', async () => {
  // 当前会话现在有一行（用户要求），但「有一行」不等于「可归档」：归档正在看的
  // 会话会让当前绑定指向被隐藏的条目。拒绝发生在草稿守卫读日志之前。
  const harness = makeHarness({
    liveSessionId: 'session-target',
    liveEvents: [{ type: 'assistant/message' }],
  });
  const payload = await archive(harness);
  assert.deepEqual(harness.archiveCalls, []);
  assert.match(payload?.notice ?? '', /当前会话不能归档/);
});

test('缺少 sessionId 的 resume-archive 被忽略（零动作）', async () => {
  const harness = makeHarness();
  handleAction(harness.ctx, harness.config, harness.state, harness.logger, {
    type: 'resume-archive',
  } as TuiAction);
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.deepEqual(harness.archiveCalls, []);
  assert.equal(harness.pushed.length, 0);
});

// 归档集读取（fail-open 契约）

test('archivedSessionIdsOf：正常集合被展开；未初始化/缺失/畸形 → undefined（不隐藏任何行）', () => {
  const ctxOf = (registry: unknown): Context => ({ get: () => registry }) as unknown as Context;
  assert.deepEqual([...archivedSessionIdsOf(ctxOf({ archivedSessionIds: ['a', 'b'] }))!], ['a', 'b']);
  assert.equal(archivedSessionIdsOf(ctxOf({ archivedSessionIds: ['a', 42, '', null] }))?.size, 1);
  assert.equal(archivedSessionIdsOf(ctxOf({})), undefined, '没有该字段 → 归档面关闭');
  assert.equal(archivedSessionIdsOf(ctxOf(undefined)), undefined, '服务未组合');
  assert.equal(
    archivedSessionIdsOf(
      ctxOf({
        get archivedSessionIds(): string[] {
          throw new Error('registry not initialized');
        },
      }),
    ),
    undefined,
    'getter 抛错（未初始化）→ 降级而不是崩溃',
  );
});
