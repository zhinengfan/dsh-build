/**
 * archive-reversibility changeacceptance：`/resume` 暴露
 * unarchive / pin / unpin 三动作 + 载荷带 `pinned`。
 *
 * 合同要点（宿主 index.d.ts）：
 * - 恢复 = `unarchiveSession`（无内容守卫：非破坏性；宿主对未归档 id 零写入
 *   解析）；durable 无第二份归档状态 —— 客户端只调宿主 registry，唯一权威；
 * - pin/unpin = `pinSession`/`unpinSession`；对已归档会话 pin 被宿主拒绝
 *   （`WorkspaceArchivedSessionPinError`）且 UI 呈现拒绝原因（不静默）；
 * - `pinnedSessionIds` 是读同步 getter；载荷 fail-open（读面缺失不徽标）；
 * - 错误分类呈现：`WorkspaceArchivedSessionPinError`（pin 专属）、unknown
 *   （通用 `{动词}失败：{error}`）；活跃拒绝的活动类别呈现归 archive 路径
 *   （见 archive-guard.test.ts）。
 *
 * 模拟 registry 是**有状态**的宿主替身：unarchive
 * 从归档集移除、pin/unpin 增删 pin 集、getter 返回活集合，pin 对归档 id 镜像
 * 宿主拒绝 —— 成功断言因此验证视图往返（归档视图消失/默认视图回归、pinned
 * 载荷翻转），而不是一帧固定应答。宿主持久化的真实验证仍归受控腿。
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { Context, Logger } from '@deepseek-ai/cordis';

import { handleAction, pinnedSessionIdsOf } from '../src/index.js';
import type { RuntimeState } from '../src/index.js';
import { setUiLocale, t } from '../src/i18n.js';
import { SubmitLane } from '../src/runtime/submit-lane.js';
import { SubmissionQueueProjection } from '../src/runtime/submission-queue.js';
import { AgentTransitionCoordinator } from '../src/runtime/agent-transition.js';
import type { NativeBinding, PluginConfig, PresentationEvent, TuiAction } from '../src/types.js';
import { adoptLegacyWindow, bindTestWindow, windowOf } from './helpers/window.js';

import { pickerObservation, pickerProjections, waitForResumePicker } from './helpers/resume-picker.js';
import { buildResumePickerControlEvent, liveResumeSnapshot } from '../src/runtime/resume-picker-runtime.js';

setUiLocale('zh');

function loggerStub(): Logger {
  return { info: () => {}, warn: () => {}, error: () => {}, debug: () => {} } as unknown as Logger;
}

interface RegistrySpec {
  /** `null` = service not composed; methods omitted = feature surface off. */
  registry?: Record<string, unknown> | null;
  /** Seed the registry-global archive set (default: empty). */
  archivedIds?: string[];
}

function makeHarness(options: RegistrySpec = {}) {
  const pushed: PresentationEvent[] = [];
  const calls: string[] = [];
  const pinnedIds: string[] = [];
  const archivedIds: string[] = [...(options.archivedIds ?? [])];
  let registry =
    options.registry === undefined
      ? {
          // A STATEFUL stand-in for the host registry (the host is the single
          // durable authority): unarchive mutates the archive set, pin/unpin
          // mutate the pin set, the getters return the live sets, and pinning
          // an archived id mirrors the host's WorkspaceArchivedSessionPinError
          // refusal — the re-pushed payload then proves the view round-trip.
          unarchiveSession: async (id: unknown) => {
            calls.push(`unarchive:${String(id)}`);
            const at = archivedIds.indexOf(String(id));
            if (at >= 0) archivedIds.splice(at, 1);
          },
          pinSession: async (id: unknown) => {
            if (archivedIds.includes(String(id))) {
              throw Object.assign(new Error('archived'), {
                name: 'WorkspaceArchivedSessionPinError',
              });
            }
            calls.push(`pin:${String(id)}`);
            pinnedIds.unshift(String(id));
          },
          unpinSession: async (id: unknown) => {
            calls.push(`unpin:${String(id)}`);
            const at = pinnedIds.indexOf(String(id));
            if (at >= 0) pinnedIds.splice(at, 1);
          },
          get archivedSessionIds() {
            return [...archivedIds];
          },
          get pinnedSessionIds() {
            return [...pinnedIds];
          },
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
      if (name === 'sessionQuery') return { observeSession: async () => pickerObservation([], false) };
      if (name === 'sessionPersistence') {
        return {
          list: async () => [{ header: { id: 'session-target', createdAt: 100, cwd: '/tmp/w' } }],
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
    submitLane: new SubmitLane(),
    queueProjection: new SubmissionQueueProjection(),
    fileReferenceQuery: null,
    transitionCoordinator: new AgentTransitionCoordinator(),
  } as unknown as RuntimeState;
  adoptLegacyWindow(state);
  return {
    ctx, config: { batchDelayMs: 1 } as unknown as PluginConfig, state, logger: loggerStub(),
    pushed, calls, pinnedIds, archivedIds, disconnectRegistry: () => { registry = null; },
  };
}

/** Run one lifecycle action and return the LAST re-pushed picker payload. */
const act = async (
  harness: ReturnType<typeof makeHarness>,
  action: Extract<TuiAction, { type: 'resume-unarchive' | 'resume-pin' | 'resume-unpin' }>,
  afterOpen?: () => void,
): Promise<{ notice?: string; sessions?: Array<Record<string, unknown>> } | undefined> => {
  await buildResumePickerControlEvent(harness.ctx, harness.state);
  const { snapshotId, revision } = liveResumeSnapshot(harness.state)!;
  afterOpen?.();
  const since = harness.pushed.length;
  handleAction(harness.ctx, harness.config, harness.state, harness.logger, { ...action, snapshotId, revision });
  return (await waitForResumePicker(harness.pushed, since))?.payload as
    | { notice?: string; sessions?: Array<Record<string, unknown>> }
    | undefined;
};


test('恢复成功：调官方 unarchiveSession + 归档视图消失（默认视图回归）+ 面板 notice', async () => {
  // 有状态宿主替身：session-target 起始在归档集（行带 archived 标记）；恢复
  // 后归档集为空、重推载荷里该行不再带 archived —— 行真正回到默认视图（
  // 的模拟腿；durable 权威始终是宿主 registry，客户端无第二份归档状态）。
  const harness = makeHarness({ archivedIds: ['session-target'] });
  assert.deepEqual(harness.archivedIds, ['session-target'], '起始：会话在归档集');
  const payload = await act(harness, { type: 'resume-unarchive', sessionId: 'session-target' });
  assert.deepEqual(harness.calls, ['unarchive:session-target']);
  assert.match(payload?.notice ?? '', /已恢复会话 session-target/);
  assert.deepEqual(harness.archivedIds, [], '宿主归档集已移除（唯一权威）');
  assert.equal(payload?.sessions?.[0]?.sessionId, 'session-target');
  assert.equal(payload?.sessions?.[0]?.archived, undefined, '归档视图消失：行回到默认视图');
  assert.equal(payload?.sessions?.[0]?.pinned, undefined, '恢复不带回 pin（宿主合同，零补偿）');
});

test('恢复不可用：registry 未组合 → 面板内降级说明，零动作', async () => {
  const harness = makeHarness({ archivedIds: ['session-target'] });
  const payload = await act(harness, { type: 'resume-unarchive', sessionId: 'session-target' }, harness.disconnectRegistry);
  assert.deepEqual(harness.calls, []);
  assert.match(payload?.notice ?? '', /恢复不可用/);
});

test('恢复不可用：registry 缺 unarchiveSession 面（旧宿主）→ 同样降级', async () => {
  const harness = makeHarness({ registry: { archiveSession: async () => {}, archivedSessionIds: ['session-target'] } });
  const payload = await act(harness, { type: 'resume-unarchive', sessionId: 'session-target' });
  assert.match(payload?.notice ?? '', /恢复不可用/);
});

test('恢复抛错（宿主存储故障）→ 拒绝并回显原因', async () => {
  const harness = makeHarness({
    registry: {
      unarchiveSession: async () => {
        throw new Error('storage offline');
      },
      archivedSessionIds: ['session-target'],
    },
  });
  const payload = await act(harness, { type: 'resume-unarchive', sessionId: 'session-target' });
  assert.match(payload?.notice ?? '', /恢复失败：storage offline/);
});


test('pin 成功：读同步 getter 含该 id；unpin 移除（AC2 持久化断言 + pinned 载荷翻转）', async () => {
  const harness = makeHarness();
  const pinned = await act(harness, { type: 'resume-pin', sessionId: 'session-target' });
  assert.deepEqual(harness.calls, ['pin:session-target']);
  assert.match(pinned?.notice ?? '', /已置顶会话 session-target/);
  assert.deepEqual(harness.pinnedIds, ['session-target']);
  assert.deepEqual(
    [...(pinnedSessionIdsOf(harness.ctx) ?? [])],
    ['session-target'],
    'pinnedSessionIds 读同步 getter 断言',
  );
  // pinned 载荷翻转（去 → 回）：pin 后同一行带 pinned: true（最小呈现的
  // 数据面），行身份不变。
  assert.equal(pinned?.sessions?.[0]?.sessionId, 'session-target');
  assert.equal(pinned?.sessions?.[0]?.pinned, true);

  const unpinned = await act(harness, { type: 'resume-unpin', sessionId: 'session-target' });
  assert.deepEqual(harness.calls, ['pin:session-target', 'unpin:session-target']);
  assert.match(unpinned?.notice ?? '', /已取消置顶会话 session-target/);
  assert.deepEqual(harness.pinnedIds, []);
  assert.equal(pinnedSessionIdsOf(harness.ctx)?.size, 0);
  assert.equal(unpinned?.sessions?.[0]?.sessionId, 'session-target');
  assert.equal(unpinned?.sessions?.[0]?.pinned, undefined, 'unpin 后行不带徽标位（翻转回）');
});

test('pin 已归档会话 → WorkspaceArchivedSessionPinError 分类呈现（不静默）', async () => {
  // 宿主合同：置顶与归档互斥，pinSession 对归档会话抛该类。两种载体都认：
  // 实例 name 覆盖与（子类未设 name 时的）构造器名。
  for (const make of [
    () => Object.assign(new Error('archived'), { name: 'WorkspaceArchivedSessionPinError' }),
    () => {
      class WorkspaceArchivedSessionPinError extends Error {}
      return new WorkspaceArchivedSessionPinError('archived');
    },
  ]) {
    const harness = makeHarness({
      registry: {
        pinSession: async () => {
          throw make();
        },
        archivedSessionIds: [],
        pinnedSessionIds: [],
      },
    });
    const payload = await act(harness, { type: 'resume-pin', sessionId: 'session-target' });
    assert.match(payload?.notice ?? '', /已归档，置顶被拒绝/);
    assert.match(payload?.notice ?? '', /先恢复再置顶/);
  }
});

test('pin 遇 unknown 会话等其它宿主错误 → 通用失败呈现', async () => {
  const harness = makeHarness({
    registry: {
      pinSession: async () => {
        throw Object.assign(new Error('no such session'), { name: 'WorkspaceUnknownSessionError' });
      },
      archivedSessionIds: [],
      pinnedSessionIds: [],
    },
  });
  const payload = await act(harness, { type: 'resume-pin', sessionId: 'session-target' });
  assert.match(payload?.notice ?? '', /置顶失败：no such session/);
});

test('pin/unpin 不可用：registry 缺对应面 → 面板内降级说明', async () => {
  const pinless = makeHarness({ registry: { archivedSessionIds: [], pinnedSessionIds: [] } });
  const payload = await act(pinless, { type: 'resume-pin', sessionId: 'session-target' });
  assert.match(payload?.notice ?? '', /置顶不可用/);

  const unpinless = makeHarness({
    registry: {
      pinSession: async () => {},
      archivedSessionIds: [],
      pinnedSessionIds: ['session-target'],
    },
  });
  const payload2 = await act(unpinless, { type: 'resume-unpin', sessionId: 'session-target' });
  assert.match(payload2?.notice ?? '', /取消置顶不可用/);
});

test('unpin 抛错 → 拒绝并回显原因', async () => {
  const harness = makeHarness({
    registry: {
      unpinSession: async () => {
        throw new Error('storage offline');
      },
      archivedSessionIds: [],
      pinnedSessionIds: ['session-target'],
    },
  });
  const payload = await act(harness, { type: 'resume-unpin', sessionId: 'session-target' });
  assert.match(payload?.notice ?? '', /取消置顶失败：storage offline/);
});

// pinnedSessionIdsOf 的 fail-open 契约（与 archivedSessionIdsOf 同族）

test('pinnedSessionIdsOf：正常集合展开；未初始化/缺失/畸形 → undefined（不徽标任何行）', () => {
  const ctxOf = (registry: unknown): Context => ({ get: () => registry }) as unknown as Context;
  assert.deepEqual([...pinnedSessionIdsOf(ctxOf({ pinnedSessionIds: ['a', 'b'] }))!], ['a', 'b']);
  assert.equal(pinnedSessionIdsOf(ctxOf({ pinnedSessionIds: ['a', 42, '', null] }))?.size, 1);
  assert.equal(pinnedSessionIdsOf(ctxOf({})), undefined, '没有该字段 → 置顶面关闭');
  assert.equal(pinnedSessionIdsOf(ctxOf(undefined)), undefined, '服务未组合');
  assert.equal(
    pinnedSessionIdsOf(
      ctxOf({
        get pinnedSessionIds(): string[] {
          throw new Error('registry not initialized');
        },
      }),
    ),
    undefined,
    'getter 抛错（未初始化）→ 降级而不是崩溃',
  );
});


test('归档族文案（zh/en 双语）无「不可逆/不能恢复」字样', () => {
  const keys = [
    'resume.archived',
    'resume.archive_unavailable',
    'resume.state_unreadable',
    'resume.archive_refused_draft',
    'resume.archive_failed',
    'resume.archive_active',
    'resume.unarchived',
    'resume.unarchive_unavailable',
    'resume.unarchive_failed',
    'resume.pinned',
    'resume.unpinned',
    'resume.pin_unavailable',
    'resume.pin_refused_archived',
    'resume.pin_failed',
    'resume.unpin_unavailable',
    'resume.unpin_failed',
    'resume.prompt',
  ];
  const forbidden = [/不可逆/, /不能恢复/, /irreversible/i, /cannot be undone/i, /one-way/i];
  for (const locale of ['zh', 'en'] as const) {
    setUiLocale(locale);
    for (const key of keys) {
      const text = t(key);
      for (const pattern of forbidden) {
        assert.match(text, /\S/, `${locale}/${key} 非空`);
        assert.doesNotMatch(text, pattern, `${locale}/${key} 残留旧宣称: ${text}`);
      }
    }
  }
  setUiLocale('zh');
});


const flush = (): Promise<void> => new Promise(resolve => setTimeout(resolve, 30));

test('缺 sessionId 的 resume-unarchive/pin/unpin 被忽略（零动作零推送）', async () => {
  for (const type of ['resume-unarchive', 'resume-pin', 'resume-unpin'] as const) {
    const harness = makeHarness();
    handleAction(harness.ctx, harness.config, harness.state, harness.logger, { type } as TuiAction);
    await flush();
    assert.deepEqual(harness.calls, [], `${type} 无 id 不动作`);
    assert.equal(harness.pushed.length, 0, `${type} 无 id 不重推`);
    // 空串同样拒绝。
    handleAction(harness.ctx, harness.config, harness.state, harness.logger, {
      type,
      sessionId: '',
    } as TuiAction);
    await flush();
    assert.deepEqual(harness.calls, []);
    assert.equal(harness.pushed.length, 0);
  }
});
