/**
 * `/resume` 新动作面与失效请求统一守卫。
 *
 * - `resume-toggle-pin`：目标态只由**现读**宿主 `pinnedSessionIds` getter 决定
 *   （绝不使用 DTO 里的旧 `pinned` 布尔）；await 官方方法后**再读一次
 *   getter** 重推列表；失败零宿主改动、面板保持可用、不谎报已置顶；
 * - `resume-close`：只终止该次打开的寿命 —— 释放呈现 snapshot、abort 在飞
 *   搜索、拒绝迟到回推；零 session/偏好/宿主实体修改；异寿命 close 忽略；
 * - 归档对：`d` 只进 Rust 本地确认，`y`（= 本动作）才调官方 archive；
 *   draft/archive/current 无效；**不补 unpin**（归档对 pin 的删除是宿主同一
 *   次持久写）；`resume-unarchive` 唯一语义是恢复已归档 id，**不回
 *   pin**；
 * - 失效统一守卫四类判据：异寿命 snapshotId / 已销毁寿命的迟到请求（两者
 *   静默拒绝，绝不重开面板）、过期 revision / 未知 id / 行分类不符（fail-open
 *   —— 可见提示 + 重显面板，不改宿主）；
 * - `revision` optional 迁移（处理端半边）：`resume-search` 缺失/过期的
 *   revision 一律丢弃，不再默认成当前值。
 *
 * 宿主替身是有状态的 registry（同 archive-reversibility.test.ts 的
 * 约定）：归档在同一次写里丢 pin、pin 对归档 id 抛 WorkspaceArchivedSessionPin
 * 错误、unarchive 不回填 pin —— 成功断言因此验证视图往返而非固定应答。
 */
import { pickerObservation, pickerProjections } from './helpers/resume-picker.js';
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import type { Context, Logger } from '@deepseek-ai/cordis';
import type { SessionSearchOptions, SessionSearchQuery } from '@deepseek-ai/dsh-session-search';

import { handleAction } from '../src/index.js';
import type { RuntimeState } from '../src/index.js';
import { setUiLocale, t } from '../src/i18n.js';
import {
  buildResumePickerControlEvent,
  buildResumePickerRefreshEvent,
  buildResumePickerLightEvent,
  liveResumeSnapshot,
  noteResumePickerActivity,
  pushControlNew,
  releaseResumeSnapshot,
  requestResumePickerLoadAll,
} from '../src/runtime/session-startup.js';
import { AgentTransitionCoordinator } from '../src/runtime/agent-transition.js';
import { RepoIdentityResolver, type CwdIdentity } from '../src/runtime/repo-identity.js';
import { SessionCatalog } from '../src/runtime/session-catalog.js';
import { runResumeSearch } from '../src/runtime/resume-picker-runtime.js';
import type { NativeBinding, PluginConfig, PresentationEvent, TuiAction } from '../src/types.js';
import { adoptLegacyWindow, bindTestWindow, windowOf } from './helpers/window.js';

setUiLocale('zh');

/** Isolated catalog cache: tests never touch the real user cache path. */
const catalogTempDir = mkdtempSync(join(tmpdir(), 'dsh-build-catalog-'));
let catalogSeq = 0;
process.once('exit', () => rmSync(catalogTempDir, { recursive: true, force: true }));
const isolatedCatalog = (): SessionCatalog => new SessionCatalog({
  cacheFile: join(catalogTempDir, `resume-summary-v3-${catalogSeq++}.json`),
});

function loggerStub(): Logger {
  return { info: () => {}, warn: () => {}, error: () => {}, debug: () => {} } as unknown as Logger;
}

interface PickerPayload {
  frameRevision?: number;
  revision?: number;
  snapshotId?: number;
  notice?: string;
  sessions?: Array<Record<string, unknown>>;
  currentSessionId?: string;
  remainingState?: string;
  searchIncomplete?: boolean;
  projectScopeIncomplete?: boolean;
  worktreeScopeIncomplete?: boolean;
}

interface Harness {
  ctx: Context;
  config: PluginConfig;
  state: RuntimeState;
  logger: Logger;
  pushed: PresentationEvent[];
  calls: string[];
  pinnedIds: string[];
  archivedIds: string[];
  sessionLogs: Record<string, unknown[]>;
  searchSignals: Array<AbortSignal | undefined>;
  /** Number of `sessionPersistence.list()` calls (light refresh must not add). */
  listCalls: number;
}

/**
 * 竞速夹具：让指定的 `sessionPersistence.list` 调用挂起，直到测试
 * 显式放行 —— 用于把 close 卡进「动作往返重推的异步构建」窗口里（构建开始
 * 于 close 之前、完成于 close 之后）。默认只挂第 2 次调用；其它调用直通，
 * 可以在旧构建挂起时重新打开或重推。`entered` = 已挂起；`release()` = 放行。
 */
function deferredListGate(blockCalls: readonly number[] = [2]): {
  entered: Promise<void>;
  release: () => void;
  gate: () => () => Promise<void>;
} {
  let enter!: () => void;
  let release!: () => void;
  const entered = new Promise<void>((resolve) => {
    enter = resolve;
  });
  const done = new Promise<void>((resolve) => {
    release = resolve;
  });
  let calls = 0;
  return {
    entered,
    release,
    gate(): () => Promise<void> {
      calls += 1;
      if (!blockCalls.includes(calls)) return async () => {};
      return async () => {
        enter();
        await done;
      };
    },
  };
}

function makeHarness(options: {
  /** Seed the registry-global pin set (default: empty). */
  pinnedIds?: string[];
  /** Seed the registry-global archive set (default: ['session-archived']). */
  archivedIds?: string[];
  /** 覆盖持久化 header 表（面包屑血缘夹具）。 */
  persistedHeaders?: Array<Record<string, unknown>>;
  /** 覆盖离线读卷表（面包屑标题夹具；`session/title` 事件折标题）。 */
  sessionLogs?: Record<string, unknown[]>;
  /** 挂起 `persistence.list`（从第 2 次调用起）的竞速夹具。 */
  deferredList?: ReturnType<typeof deferredListGate>;
} = {}): Harness {
  const pushed: PresentationEvent[] = [];
  const calls: string[] = [];
  const searchSignals: Array<AbortSignal | undefined> = [];
  let listCalls = 0;
  const pinnedIds: string[] = [...(options.pinnedIds ?? [])];
  const archivedIds: string[] = [...(options.archivedIds ?? ['session-archived'])];
  const registry = {
    // 官方 archive 的宿主镜像：归档与丢 pin 是**同一次**写。
    archiveSession: async (id: unknown) => {
      calls.push(`archive:${String(id)}`);
      if (!archivedIds.includes(String(id))) archivedIds.push(String(id));
      const at = pinnedIds.indexOf(String(id));
      if (at >= 0) pinnedIds.splice(at, 1);
    },
    unarchiveSession: async (id: unknown) => {
      calls.push(`unarchive:${String(id)}`);
      const at = archivedIds.indexOf(String(id));
      if (at >= 0) archivedIds.splice(at, 1);
      // unarchive 只移除归档标记，不回填 pin（什么都不做即镜像）。
    },
    pinSession: async (id: unknown) => {
      if (archivedIds.includes(String(id))) {
        throw Object.assign(new Error('archived'), { name: 'WorkspaceArchivedSessionPinError' });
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
  };
  const native: NativeBinding = {
    startTui: () => {},
    pushEvents: (batch) => pushed.push(...batch),
    dispose: () => {},
  };
  const sessionLogs: Record<string, unknown[]> = options.sessionLogs ?? {
    'session-draft': [],
    'session-real': [{ type: 'user/message', data: {} }],
    'session-archived': [{ type: 'user/message', data: {} }],
  };
  const sessionQuery = {
    getListMetadata: () => ({ blank: false }),
    async observeSession(id: string) { return pickerObservation((await this.readSession(id)).events, id === 'session-draft'); },
    readSession: async (id: string) => ({ events: sessionLogs[String(id)] ?? [{ type: 'user/message' }] }),
    searchSessions(): never { throw new Error('metadata service cannot search'); },
  };
  const sessionSearch = {
    capabilities: () => ({ enabled: true, indexedFields: ['prompt'], maxLimit: 20 }),
    async *stream(_request: unknown, { signal }: { signal: AbortSignal }) {
      searchSignals.push(signal);
      await new Promise<void>(resolve => signal.addEventListener('abort', () => resolve()));
      yield { type: 'done', hasMore: false, complete: true };
    },
  };
  const ctx = {
    get: (name: string): unknown => {
      if (name === 'workspaceRegistry') return registry;
      if (name === 'sessionPersistence') {
        return {
          list: async () => {
            listCalls += 1;
            const pass = options.deferredList?.gate() ?? (async () => {});
            await pass();
            return (
              options.persistedHeaders ?? [
                { header: { id: 'session-real', createdAt: 300, cwd: '/tmp/w' } },
                { header: { id: 'session-draft', createdAt: 200, cwd: '/tmp/w' } },
                { header: { id: 'session-archived', createdAt: 100, cwd: '/tmp/w' } },
              ]
            );
          },
        };
      }
      if (name === 'sessionProjections') return pickerProjections;
      if (name === 'sessionQuery') return sessionQuery;
      if (name === 'sessionSearch') return sessionSearch;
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
    fileReferenceQuery: null,
    transitionCoordinator: new AgentTransitionCoordinator(),
    // 打开寿命登记的 token 基座。
    resumePickerRevision: 0,
    resumePickerFrameRevision: 0,
    resumePickerWatch: null,
    resumeSearch: null,
    // 隔离的会话目录缓存：测试绝不碰真实用户缓存路径。
    sessionCatalog: isolatedCatalog(),
  } as unknown as RuntimeState;
  adoptLegacyWindow(state);
  return {
    ctx,
    config: { batchDelayMs: 1 } as unknown as PluginConfig,
    state,
    logger: loggerStub(),
    pushed,
    calls,
    pinnedIds,
    archivedIds,
    sessionLogs,
    searchSignals,
    get listCalls() {
      return listCalls;
    },
  };
}

const settle = async (): Promise<void> => {
  await new Promise((resolve) => setTimeout(resolve, 5));
  await new Promise((resolve) => setTimeout(resolve, 5));
};

/** Simulate the /resume command entry: build + push one fresh-open frame. */
const openPicker = async (harness: Harness): Promise<PickerPayload> => {
  const event = await buildResumePickerControlEvent(harness.ctx, harness.state);
  pushControlNew(harness.state, event);
  return event.payload as unknown as PickerPayload;
};

function searchAction(frame: PickerPayload, queryRevision = 1, scopeRevision = 0): Extract<TuiAction, { type: 'resume-search' }> {
  return {
    type: 'resume-search', query: 'flaky', revision: frame.revision!, snapshotId: frame.snapshotId!,
    searchScope: {
      queryRevision, scopeRevision, sourceFrameRevision: frame.frameRevision!, waitingForScope: false,
      includeSessionIds: frame.sessions!.map(row => String(row.sessionId)),
    },
  };
}

const pickerCount = (harness: Harness): number =>
  harness.pushed.filter((e) => e.kind === 'resume_picker').length;

/** Run one action to settlement and return the LAST re-pushed picker payload. */
const act = async (harness: Harness, action: TuiAction): Promise<PickerPayload | undefined> => {
  handleAction(harness.ctx, harness.config, harness.state, harness.logger, action);
  await settle();
  return harness.pushed.filter((e) => e.kind === 'resume_picker').at(-1)?.payload as
    | PickerPayload
    | undefined;
};

const rowOf = (payload: PickerPayload | undefined, id: string): Record<string, unknown> | undefined =>
  payload?.sessions?.find((row) => row.sessionId === id);


test('打开帧携带 snapshotId=revision；动作往返重推保持 snapshotId、递增 revision', async () => {
  const harness = makeHarness();
  const first = await openPicker(harness);
  assert.equal(typeof first.snapshotId, 'number', '第一帧下发 snapshotId（R3 §1 必填）');
  assert.equal(first.snapshotId, first.revision, 'snapshotId = 本次打开第一帧的 revision');
  // 一次带 token 的动作往返（失败也重推）：同寿命重推 snapshotId 不变。
  const after = await act(harness, {
    type: 'resume-toggle-pin',
    sessionId: 'session-real',
    snapshotId: first.snapshotId,
    revision: first.revision,
  });
  assert.match(after?.notice ?? '', /已置顶/);
  assert.equal(after?.snapshotId, first.snapshotId, '重推不变（同一打开寿命）');
  assert.equal(after?.revision, (first.revision ?? 0) + 1, '重推递增 revision');
  assert.deepEqual(harness.calls, ['pin:session-real']);
});


test('置顶和归档写入前复核同一宿主，跳过已成草稿或状态未知的旧行', async () => {
  for (const type of ['resume-toggle-pin', 'resume-pin', 'resume-unpin', 'resume-archive'] as const) {
    for (const blank of [true, undefined]) {
      const h = makeHarness();
      const first = await openPicker(h);
      assert.equal(rowOf(first, 'session-real')?.draft, false);
      Object.assign(h.ctx.get('sessionQuery')!, { observeSession: async () => pickerObservation([], blank) });
      const result = await act(h, { type, sessionId: 'session-real', snapshotId: first.snapshotId, revision: first.revision });
      assert.deepEqual(h.calls, []);
      assert.ok(result?.notice);
      assert.equal(rowOf(result, 'session-real')?.draft, blank);
      if (blank === undefined) assert.match(result.notice, /无法读取/);
    }
  }
});

test('旧置顶草稿可取消置顶，重复操作不会重新置顶', async () => {
  const id = 'session-draft';
  const harness = makeHarness({ pinnedIds: [id] });
  const first = await openPicker(harness);
  const unpinned = await act(harness, {
    type: 'resume-unpin', sessionId: id, snapshotId: first.snapshotId, revision: first.revision,
  });
  assert.deepEqual(harness.pinnedIds, []);
  assert.deepEqual(harness.calls, ['unpin:session-draft']);
  assert.equal(rowOf(first, id)?.pinned, true);
  assert.equal(rowOf(unpinned, id)?.draft, true);
  assert.equal(rowOf(unpinned, id)?.pinned, undefined);
  for (const type of ['resume-unpin', 'resume-toggle-pin', 'resume-pin'] as const) {
    const frame = await openPicker(harness);
    await act(harness, { type, sessionId: id, snapshotId: frame.snapshotId, revision: frame.revision });
  }
  assert.deepEqual(harness.pinnedIds, []);
  assert.deepEqual(harness.calls, ['unpin:session-draft']);
});

test('取消置顶以读取完成后的宿主状态为准', async () => {
  const id = 'session-draft';
  const harness = makeHarness({ pinnedIds: [id] });
  const frame = await openPicker(harness);
  const query = harness.ctx.get('sessionQuery')!;
  const observe = query.observeSession.bind(query);
  let observed = false;
  query.observeSession = async (...args) => {
    const result = await observe(...args);
    if (args[0] === id) {
      observed = true;
      harness.pinnedIds.splice(0);
    }
    return result;
  };
  const result = await act(harness, {
    type: 'resume-unpin', sessionId: id, snapshotId: frame.snapshotId, revision: frame.revision,
  });
  assert.equal(observed, true);
  assert.equal(rowOf(result, id)?.pinned, undefined);
  assert.deepEqual(harness.calls, []);
});

test('toggle-pin 目标态由现读 getter 决定：DTO/投影与 getter 不一致时按 getter 走（pin→unpin）', async () => {
  const harness = makeHarness();
  const frame = await openPicker(harness);
  // 打开之后、动作之前，另一个 surface（如 web）把该会话 pin 了 —— 面板行的
  // 旧投影仍是未置顶；getter 现读才是唯一判据。
  harness.pinnedIds.unshift('session-real');
  const payload = await act(harness, {
    type: 'resume-toggle-pin',
    sessionId: 'session-real',
    snapshotId: frame.snapshotId,
    revision: frame.revision,
  });
  assert.deepEqual(harness.calls, ['unpin:session-real'], 'getter 说已置顶 → 执行 unpin');
  assert.match(payload?.notice ?? '', /已取消置顶/, '如实呈现实际发生的方向');
});

test('toggle-pin 反向同样按 getter 走：投影带 pin 而 getter 无 → 执行 pin（不谎报已置顶）', async () => {
  const harness = makeHarness({ pinnedIds: ['session-real'] });
  const frame = await openPicker(harness);
  // 打开之后 pin 被另一 surface 撤销 —— 行投影仍是置顶，getter 已无。
  harness.pinnedIds.splice(harness.pinnedIds.indexOf('session-real'), 1);
  const payload = await act(harness, {
    type: 'resume-toggle-pin',
    sessionId: 'session-real',
    snapshotId: frame.snapshotId,
    revision: frame.revision,
  });
  assert.deepEqual(harness.calls, ['pin:session-real']);
  assert.match(payload?.notice ?? '', /已置顶/);
  assert.equal(rowOf(payload, 'session-real')?.pinned, true, 'await 后再读 getter 重推：载荷反映新态');
});

test('toggle-pin 宿主拒绝：零宿主改动、面板保持可用、不谎报成功', async () => {
  const harness = makeHarness({ archivedIds: [] });
  const frame = await openPicker(harness);
  const before = harness.pinnedIds.length;
  // pinSession 被替换成必炸替身（持久层故障），unpin 保持官方语义。
  const ctx = harness.ctx as unknown as { get: (name: string) => unknown };
  const registry = ctx.get('workspaceRegistry') as { pinSession: () => Promise<void> };
  registry.pinSession = async () => {
    throw new Error('storage offline');
  };
  const payload = await act(harness, {
    type: 'resume-toggle-pin',
    sessionId: 'session-real',
    snapshotId: frame.snapshotId,
    revision: frame.revision,
  });
  assert.match(payload?.notice ?? '', /置顶失败：storage offline/);
  assert.equal(harness.pinnedIds.length, before, '失败后宿主 pin 集不变');
  assert.ok(payload?.sessions, '被拒后仍重推列表（面板保持可用）');
});

test('toggle-pin 对已归档行被宿主拒绝（竞态兜底）：分类呈现，不静默', async () => {
  // 行在快照里可切换，但动作到达前另一 surface 把它归档了 —— TS 守卫（对最后
  // 一帧分类）放行，宿主 pinSession 以 WorkspaceArchivedSessionPinError 拒绝：
  // 按既有分类路径呈现（报告 保留的竞态兜底），不静默。
  const harness = makeHarness({ archivedIds: [] });
  const frame = await openPicker(harness);
  harness.archivedIds.push('session-real');
  const payload = await act(harness, {
    type: 'resume-toggle-pin',
    sessionId: 'session-real',
    snapshotId: frame.snapshotId,
    revision: frame.revision,
  });
  assert.deepEqual(harness.calls, [], '宿主拒绝了 pin（归档与置顶互斥），零成功写');
  assert.match(payload?.notice ?? '', /已归档，置顶被拒绝/);
});

test('an open picker refuses a mutation missing its snapshot ID even with the current revision', async () => {
  const harness = makeHarness();
  const frame = await openPicker(harness);
  await act(harness, { type: 'resume-toggle-pin', sessionId: 'session-real', revision: frame.revision });
  assert.deepEqual(harness.calls, []);
  assert.equal(pickerCount(harness), 1);
  const payload = await act(harness, { type: 'resume-toggle-pin', sessionId: 'session-real', snapshotId: frame.snapshotId });
  assert.deepEqual(harness.calls, ['pin:session-real']);
  assert.match(payload?.notice ?? '', /已置顶/);
});

test('resume-close 释放寿命：迟到的动作与回推不得重开面板', async () => {
  const harness = makeHarness();
  const frame = await openPicker(harness);
  const before = pickerCount(harness);
  handleAction(harness.ctx, harness.config, harness.state, harness.logger, {
    type: 'resume-close',
    snapshotId: frame.snapshotId,
    revision: frame.revision,
  });
  await settle();
  // 寿命已销毁：同 snapshotId 的迟到 toggle-pin 被静默拒绝。
  handleAction(harness.ctx, harness.config, harness.state, harness.logger, {
    type: 'resume-toggle-pin',
    sessionId: 'session-real',
    snapshotId: frame.snapshotId,
    revision: frame.revision,
  });
  await settle();
  assert.deepEqual(harness.calls, [], '迟到的 mutation 零宿主调用');
  assert.equal(pickerCount(harness), before, '迟到的请求不重开面板');
});

test('resume-close abort 在飞搜索：结果与 building 之后不再有帧', async () => {
  const harness = makeHarness();
  const frame = await openPicker(harness);
  handleAction(harness.ctx, harness.config, harness.state, harness.logger, searchAction(frame));
  await settle();
  assert.equal(harness.searchSignals.length, 1, '搜索已发出');
  const signal = harness.searchSignals[0];
  assert.equal(signal?.aborted, false, 'close 之前搜索在飞');
  handleAction(harness.ctx, harness.config, harness.state, harness.logger, {
    type: 'resume-close',
    snapshotId: frame.snapshotId,
    revision: frame.revision,
  });
  assert.equal(signal?.aborted, true, 'close abort 在飞搜索');
  assert.equal(harness.state.resumeSearch, null, 'close 清搜索回执槽');
  await settle();
  const results = harness.pushed.filter((e) => e.kind === 'resume_search_results');
  assert.equal(results.length, 1, '只有 building 帧；abort 后的结果帧永不回推');
  assert.equal((results[0]?.payload as { building?: boolean }).building, true);
});

test('resume-close 在宿主调用已发出后到达：官方方法完成自己的提交，但不重开旧模态', async () => {
  const harness = makeHarness();
  const frame = await openPicker(harness);
  const before = pickerCount(harness);
  const registry = harness.ctx.get('workspaceRegistry') as {
    archiveSession: (id: unknown) => Promise<void>;
  };
  const archive = registry.archiveSession;
  let entered!: () => void;
  let release!: () => void;
  const began = new Promise<void>((resolve) => { entered = resolve; });
  const done = new Promise<void>((resolve) => { release = resolve; });
  registry.archiveSession = async (id) => {
    entered();
    await done;
    await archive(id);
  };
  // archive 动作已受理（宿主调用在飞），close 在其结算前到达。
  handleAction(harness.ctx, harness.config, harness.state, harness.logger, {
    type: 'resume-archive',
    sessionId: 'session-real',
    snapshotId: frame.snapshotId,
    revision: frame.revision,
  });
  await began; // 精确等到官方调用发出；不能把前置异步读卷冒充这个边界。
  handleAction(harness.ctx, harness.config, harness.state, harness.logger, {
    type: 'resume-close',
    snapshotId: frame.snapshotId,
    revision: frame.revision,
  });
  release();
  await settle();
  assert.deepEqual(harness.calls, ['archive:session-real'], '官方方法完成自己的提交（宿主是唯一事实源）');
  assert.equal(pickerCount(harness), before, '但结果只更新事实源，不重开旧模态');
});

test('resume-close 异寿命 snapshotId 被忽略：当前寿命不受影响', async () => {
  const harness = makeHarness();
  const frame = await openPicker(harness);
  handleAction(harness.ctx, harness.config, harness.state, harness.logger, {
    type: 'resume-close',
    snapshotId: (frame.snapshotId ?? 0) + 999,
    revision: frame.revision,
  });
  await settle();
  // 当前寿命仍活着：带正确 token 的动作照常工作。
  const payload = await act(harness, {
    type: 'resume-toggle-pin',
    sessionId: 'session-real',
    snapshotId: frame.snapshotId,
    revision: frame.revision,
  });
  assert.deepEqual(harness.calls, ['pin:session-real'], '异寿命 close 不销毁当前寿命');
  assert.match(payload?.notice ?? '', /已置顶/);
});

test('resume-apply 结束寿命：之后迟到的动作被拒（提交/拒绝都释放）', async () => {
  const harness = makeHarness();
  const frame = await openPicker(harness);
  const before = pickerCount(harness);
  // 缺 id 的畸形 apply（既有拒绝路径 + resume_complete），寿命同样被释放。
  handleAction(harness.ctx, harness.config, harness.state, harness.logger, {
    type: 'resume-apply', requestId: 'resume-1',
  } as TuiAction);
  await settle();
  assert.ok(
    harness.pushed.some((e) => e.kind === 'resume_complete'),
    'resume_complete 仍要回（Rust 闩锁）',
  );
  handleAction(harness.ctx, harness.config, harness.state, harness.logger, {
    type: 'resume-toggle-pin',
    sessionId: 'session-real',
    snapshotId: frame.snapshotId,
    revision: frame.revision,
  });
  await settle();
  assert.deepEqual(harness.calls, []);
  assert.equal(pickerCount(harness), before, 'apply 后迟到的动作不重开面板');
});


test('当前会话是列表里的一行：带当前地址、保层级、不再发 breadcrumb（2026-11-05 用户改定）', async () => {
  const harness = makeHarness({
    persistedHeaders: [
      { header: { id: 'session-root', createdAt: 100, cwd: '/tmp/w' } },
      {
        header: {
          id: 'session-child',
          createdAt: 200,
          cwd: '/tmp/w',
          parentSession: 'session-root',
        },
      },
    ],
    sessionLogs: {
      // 有内容 = 真会话（零内容会落进草稿块，草稿块是平铺的）。
      'session-root': [
        { type: 'session/title', data: { title: '根会话' } },
        { type: 'user/message', data: {} },
      ],
      'session-child': [
        { type: 'session/title', data: { title: '子会话' } },
        { type: 'user/message', data: {} },
      ],
    },
  });
  bindTestWindow(harness.state, { session: { id: 'session-child' } as RuntimeState['session'] });
  bindTestWindow(harness.state, {
    configStore: {
      readSessionList: () => ({ 'session-child': { lastOpenedAt: 500 } }),
    } as unknown as RuntimeState['configStore'],
  });
  const payload = (await buildResumePickerControlEvent(harness.ctx, harness.state))
    .payload as unknown as PickerPayload;
  assert.equal(payload.currentSessionId, 'session-child', '当前会话呈现地址（必填字段）');
  assert.equal(payload.snapshotId, payload.revision, '首次帧 revision 就是 snapshotId');
  assert.ok((payload.snapshotId ?? 0) > 0, 'snapshotId 是正 token');
  const child = payload.sessions?.find((row) => row.sessionId === 'session-child');
  assert.ok(child !== undefined, '当前会话就在候选行里（不是页头旁注）');
  assert.equal(child?.depth, 1, '当前行保留它的树层级（子会话排在根之下）');
  assert.equal(child?.treeParentId, 'session-root', '血缘父子关系原样交付浏览器');
  assert.equal(payload.sessions?.[0]?.sessionId, 'session-root', 'DFS 先序：根在前');
  assert.equal((payload as { breadcrumb?: unknown }).breadcrumb, undefined, '页头血缘行已移除');
});

test('无绑定会话：currentSessionId 不发（Rust fail-open 不猜）', async () => {
  const harness = makeHarness();
  const payload = (await buildResumePickerControlEvent(harness.ctx, harness.state))
    .payload as unknown as Record<string, unknown>;
  assert.equal(payload.currentSessionId, undefined);
});

test('close 与在飞构建竞速：迟到回推整帧丢弃，且不留下幽灵活寿命（R3 §4）', async () => {
  const gate = deferredListGate();
  const harness = makeHarness({ deferredList: gate });
  const frame = await openPicker(harness); // 首开（list() 第 1 次调用：直通）。
  const before = pickerCount(harness);
  // 动作往返重推（list() 第 2 次调用：挂起在构建中段）。
  handleAction(harness.ctx, harness.config, harness.state, harness.logger, {
    type: 'resume-toggle-pin',
    sessionId: 'session-real', snapshotId: frame.snapshotId, revision: frame.revision,
  });
  await gate.entered;
  // 构建在飞时 close 到达：寿命就此终止。
  handleAction(harness.ctx, harness.config, harness.state, harness.logger, {
    type: 'resume-close',
    snapshotId: liveResumeSnapshot(harness.state)?.snapshotId,
    revision: liveResumeSnapshot(harness.state)?.revision,
  });
  assert.equal(liveResumeSnapshot(harness.state), undefined, 'close 释放寿命');
  gate.release();
  await settle();
  assert.equal(pickerCount(harness), before, '迟到的回推一帧都不多发');
  assert.equal(
    liveResumeSnapshot(harness.state),
    undefined,
    '构建内部把销毁误读成「新打开」的寿命登记被撤销（无幽灵活寿命）',
  );
  // 面板仍可用：新开 /resume 照常建立寿命。
  await openPicker(harness);
  assert.notEqual(liveResumeSnapshot(harness.state), undefined, '新开照常');
});

test('关闭后重新打开：旧构建不覆盖或销毁新寿命', async () => {
  const gate = deferredListGate();
  const harness = makeHarness({ deferredList: gate });
  const first = await openPicker(harness);
  handleAction(harness.ctx, harness.config, harness.state, harness.logger, {
    type: 'resume-toggle-pin', sessionId: 'session-real',
    snapshotId: first.snapshotId, revision: first.revision,
  });
  await gate.entered;
  handleAction(harness.ctx, harness.config, harness.state, harness.logger, {
    type: 'resume-close', snapshotId: first.snapshotId, revision: first.revision,
  });
  const reopened = await openPicker(harness);
  const newLife = liveResumeSnapshot(harness.state);
  const before = pickerCount(harness);
  gate.release();
  await settle();
  assert.equal(pickerCount(harness), before, '旧构建不推迟到帧');
  assert.equal(liveResumeSnapshot(harness.state), newLife, '新寿命保持同一身份');
  assert.equal(newLife?.snapshotId, reopened.snapshotId);
  assert.ok((reopened.snapshotId ?? 0) > (first.snapshotId ?? 0));
});

test('并发重推先完成一帧再 close：所有在飞构建都观察到寿命销毁', async () => {
  const gate = deferredListGate();
  const harness = makeHarness({ deferredList: gate });
  const first = await openPicker(harness);
  const life = liveResumeSnapshot(harness.state);
  handleAction(harness.ctx, harness.config, harness.state, harness.logger, {
    type: 'resume-toggle-pin', sessionId: 'session-real',
    snapshotId: first.snapshotId, revision: first.revision,
  });
  await gate.entered;
  const refreshed = await act(harness, {
    type: 'resume-toggle-pin', sessionId: 'session-real',
    snapshotId: first.snapshotId, revision: first.revision,
  });
  assert.equal(liveResumeSnapshot(harness.state), life, '重推沿用同一寿命对象');
  assert.equal(refreshed?.snapshotId, first.snapshotId);
  assert.ok((refreshed?.revision ?? 0) > (first.revision ?? 0));
  const before = pickerCount(harness);
  // Rust 可能尚未消费新帧，同寿命旧 revision 仍必须允许关闭。
  handleAction(harness.ctx, harness.config, harness.state, harness.logger, {
    type: 'resume-close', snapshotId: first.snapshotId, revision: first.revision,
  });
  gate.release();
  await settle();
  assert.equal(pickerCount(harness), before);
  assert.equal(liveResumeSnapshot(harness.state), undefined);
});

test('旧宿主结算跨 close/reopen：允许官方提交，但不推到新寿命', async () => {
  const harness = makeHarness();
  const first = await openPicker(harness);
  const registry = harness.ctx.get('workspaceRegistry') as {
    pinSession: (id: unknown) => Promise<void>;
  };
  const pin = registry.pinSession;
  let entered!: () => void;
  let release!: () => void;
  const began = new Promise<void>((resolve) => { entered = resolve; });
  const done = new Promise<void>((resolve) => { release = resolve; });
  registry.pinSession = async (id) => {
    entered();
    await done;
    await pin(id);
  };
  handleAction(harness.ctx, harness.config, harness.state, harness.logger, {
    type: 'resume-toggle-pin', sessionId: 'session-real',
    snapshotId: first.snapshotId, revision: first.revision,
  });
  await began;
  handleAction(harness.ctx, harness.config, harness.state, harness.logger, {
    type: 'resume-close', snapshotId: first.snapshotId, revision: first.revision,
  });
  await openPicker(harness);
  const newLife = liveResumeSnapshot(harness.state);
  const revision = newLife?.revision;
  const before = pickerCount(harness);
  release();
  await settle();
  assert.deepEqual(harness.calls, ['pin:session-real'], '已经发出的官方调用可提交');
  assert.equal(pickerCount(harness), before, '旧动作不向新寿命推帧');
  assert.equal(liveResumeSnapshot(harness.state), newLife);
  assert.equal(newLife?.revision, revision, '也不推进新寿命的 revision');
});

test('archive 读卷在飞时 close/reopen：尚未发出的宿主写不执行', async () => {
  const harness = makeHarness();
  const first = await openPicker(harness);
  const query = harness.ctx.get('sessionQuery');
  assert.ok(query);
  const read = query.readSession;
  let entered!: () => void;
  let release!: () => void;
  const began = new Promise<void>((resolve) => { entered = resolve; });
  const done = new Promise<void>((resolve) => { release = resolve; });
  let block = true;
  query.readSession = async (id) => {
    if (id === 'session-real' && block) {
      block = false;
      entered();
      await done;
    }
    return read(id);
  };
  handleAction(harness.ctx, harness.config, harness.state, harness.logger, {
    type: 'resume-archive', sessionId: 'session-real',
    snapshotId: first.snapshotId, revision: first.revision,
  });
  await began;
  handleAction(harness.ctx, harness.config, harness.state, harness.logger, {
    type: 'resume-close', snapshotId: first.snapshotId, revision: first.revision,
  });
  await openPicker(harness);
  const before = pickerCount(harness);
  release();
  await settle();
  assert.deepEqual(harness.calls, [], '官方写尚未发出时，销毁寿命取消读侧等待');
  assert.equal(pickerCount(harness), before);
});


test('resume-archive（两次 Ctrl+X）：恰一次官方 archive；目标此前的 pin 随同一次宿主写消失，TS 不补 unpin', async () => {
  const harness = makeHarness({ pinnedIds: ['session-real'], archivedIds: [] });
  const frame = await openPicker(harness);
  const payload = await act(harness, {
    type: 'resume-archive',
    sessionId: 'session-real',
    snapshotId: frame.snapshotId,
    revision: frame.revision,
  });
  assert.deepEqual(harness.calls, ['archive:session-real'], '恰一次官方 archive（y 的唯一语义）');
  assert.deepEqual(harness.pinnedIds, [], '宿主同一次持久写丢 pin（R2 A2）');
  assert.ok(!harness.calls.some((c) => c.startsWith('unpin:')), 'TS 绝不补一次 unpin');
  assert.equal(rowOf(payload, 'session-real')?.archived, true, '重推后行进入归档分类');
  assert.equal(rowOf(payload, 'session-real')?.pinned, undefined, '行不再带置顶标记');
  assert.match(payload?.notice ?? '', /已归档/);
});

test('resume-archive 对草稿行无效：与内容守卫同一句话，零宿主调用', async () => {
  const harness = makeHarness({ archivedIds: [] });
  const frame = await openPicker(harness);
  const before = pickerCount(harness);
  const payload = await act(harness, {
    type: 'resume-archive',
    sessionId: 'session-draft',
    snapshotId: frame.snapshotId,
    revision: frame.revision,
  });
  assert.deepEqual(harness.calls, [], '草稿永不进归档集');
  assert.equal(pickerCount(harness), before + 1, 'fail-open：重显面板');
  assert.match(payload?.notice ?? '', /不能归档/);
});

test('resume-unarchive 唯一语义是恢复已归档 id：不回 pin', async () => {
  const harness = makeHarness({ pinnedIds: [] });
  const frame = await openPicker(harness);
  const payload = await act(harness, {
    type: 'resume-unarchive',
    sessionId: 'session-archived',
    snapshotId: frame.snapshotId,
    revision: frame.revision,
  });
  assert.deepEqual(harness.calls, ['unarchive:session-archived']);
  assert.deepEqual(harness.pinnedIds, [], 'unarchive 不回填 pin（R2 A3）——要置顶须重新 Ctrl+T');
  assert.equal(rowOf(payload, 'session-archived')?.archived, undefined, '行回到默认视图');
  assert.match(payload?.notice ?? '', /已恢复/);
});

test('resume-unarchive 对未归档行无效：fail-open，零宿主调用', async () => {
  const harness = makeHarness();
  const frame = await openPicker(harness);
  const payload = await act(harness, {
    type: 'resume-unarchive',
    sessionId: 'session-real',
    snapshotId: frame.snapshotId,
    revision: frame.revision,
  });
  assert.deepEqual(harness.calls, []);
  assert.equal(payload?.notice, t('resume.stale_refused'));
});


test('守卫①：异寿命 snapshotId —— 静默拒绝（零宿主调用、不重开面板）', async () => {
  const harness = makeHarness();
  const frame = await openPicker(harness);
  const before = pickerCount(harness);
  handleAction(harness.ctx, harness.config, harness.state, harness.logger, {
    type: 'resume-toggle-pin',
    sessionId: 'session-real',
    snapshotId: (frame.snapshotId ?? 0) + 100,
    revision: frame.revision,
  });
  await settle();
  assert.deepEqual(harness.calls, []);
  assert.equal(pickerCount(harness), before, '异寿命请求不重开面板、不给提示帧');
});

test('守卫②：过期 revision（寿命有效，面板已重推）—— fail-open：提示 + 重显面板，不改宿主', async () => {
  const harness = makeHarness();
  const frame = await openPicker(harness);
  const before = pickerCount(harness);
  const payload = await act(harness, {
    type: 'resume-toggle-pin',
    sessionId: 'session-real',
    snapshotId: frame.snapshotId,
    revision: (frame.revision ?? 1) - 1,
  });
  assert.deepEqual(harness.calls, [], '失效请求不改宿主');
  assert.equal(pickerCount(harness), before + 1, '重显可用面板');
  assert.equal(payload?.notice, t('resume.stale_refused'));
});

test('守卫③：未知 id（不在当前快照）—— fail-open，不改宿主', async () => {
  const harness = makeHarness();
  const frame = await openPicker(harness);
  const payload = await act(harness, {
    type: 'resume-archive',
    sessionId: 'session-ghost',
    snapshotId: frame.snapshotId,
    revision: frame.revision,
  });
  assert.deepEqual(harness.calls, []);
  assert.equal(payload?.notice, t('resume.stale_refused'));
  assert.ok(payload?.sessions, '重显可用面板');
});

test('当前会话行不是归档目标：显式拒绝、零宿主调用（2026-11-05 用户改定）', async () => {
  // 当前行回到列表后（Rust 本地已拒），迟到/旧二进制的 archive 请求仍须被
  // 同一判据挡住 —— 归档正在看的会话会让当前绑定指向被隐藏的条目。
  const harness = makeHarness();
  bindTestWindow(harness.state, { session: { id: 'session-real' } as RuntimeState['session'] });
  const frame = await openPicker(harness);
  const payload = await act(harness, {
    type: 'resume-archive',
    sessionId: 'session-real',
    snapshotId: frame.snapshotId,
    revision: frame.revision,
  });
  assert.deepEqual(harness.calls, [], '当前会话不产生归档写');
  assert.equal(payload?.notice, t('resume.archive_refused_current'));
});

test('守卫④：行分类不符 —— pin 家族对已归档行按既有分类句呈现；零宿主调用', async () => {
  const harness = makeHarness();
  const frame = await openPicker(harness);
  const payload = await act(harness, {
    type: 'resume-pin',
    sessionId: 'session-archived',
    snapshotId: frame.snapshotId,
    revision: frame.revision,
  });
  assert.deepEqual(harness.calls, []);
  assert.match(payload?.notice ?? '', /已归档，置顶被拒绝/);
});

test('守卫④：行分类不符 —— toggle-pin 对已判草稿的行 fail-open；零宿主调用', async () => {
  const harness = makeHarness();
  const frame = await openPicker(harness);
  const payload = await act(harness, {
    type: 'resume-toggle-pin',
    sessionId: 'session-draft',
    snapshotId: frame.snapshotId,
    revision: frame.revision,
  });
  assert.deepEqual(harness.calls, [], '草稿行不产生置顶写（Rust 本地已拒，此处兜竞态）');
  assert.equal(payload?.notice, t('resume.stale_refused'));
});

test('a mutation cannot open or write through a picker that never existed', async () => {
  const harness = makeHarness();
  await act(harness, { type: 'resume-pin', sessionId: 'session-real' });
  await act(harness, { type: 'resume-pin', sessionId: 'session-real', snapshotId: 1 });
  assert.deepEqual(harness.calls, []);
  assert.equal(pickerCount(harness), 0);
});

// revision optional 迁移（处理端半边）：resume-search 缺/过期 token 一律丢 ─

test('resume-search 缺失 revision：丢弃（不再默认成当前值），零搜索零回推', async () => {
  const harness = makeHarness();
  await openPicker(harness);
  handleAction(harness.ctx, harness.config, harness.state, harness.logger, {
    type: 'resume-search',
    query: 'flaky',
  } as TuiAction);
  await settle();
  assert.deepEqual(harness.searchSignals, [], '无 token 的请求不产生搜索');
  assert.equal(harness.pushed.filter((e) => e.kind === 'resume_search_results').length, 0);
});

test('resume-search 过期 revision：照旧丢弃（既有合同）', async () => {
  const harness = makeHarness();
  const frame = await openPicker(harness);
  handleAction(harness.ctx, harness.config, harness.state, harness.logger, {
    ...searchAction(frame),
    revision: (frame.revision ?? 1) - 1,
  });
  await settle();
  assert.deepEqual(harness.searchSignals, []);
});


test('close 之后新的 /resume 命令建立新寿命（新 snapshotId），动作恢复正常', async () => {
  const harness = makeHarness();
  const first = await openPicker(harness);
  handleAction(harness.ctx, harness.config, harness.state, harness.logger, {
    type: 'resume-close',
    snapshotId: first.snapshotId,
    revision: first.revision,
  });
  const second = await openPicker(harness);
  assert.notEqual(second.snapshotId, first.snapshotId, '新打开 = 新寿命');
  const payload = await act(harness, {
    type: 'resume-toggle-pin',
    sessionId: 'session-real',
    snapshotId: second.snapshotId,
    revision: second.revision,
  });
  assert.deepEqual(harness.calls, ['pin:session-real']);
  assert.match(payload?.notice ?? '', /已置顶/);
});

//
// 普通后台活动只更新行内容/徽标，行序保持打开快照；宿主 pin/归档变化立即
// 采用新序（置顶浮顶、取消置顶回正常序）。动作/搜索 revision 不被后台刷新
// 推进，避免用户连续操作被自己的刷新判成 stale。

function orderedIds(payload: PickerPayload | undefined): string[] {
  return (payload?.sessions ?? []).map((row) => String(row.sessionId));
}

const activityLogs = (): Record<string, unknown[]> => ({
  s1: [{ type: 'user/message', seq: 1, time: 3_000, data: { source: { kind: 'user' } } }],
  s2: [{ type: 'user/message', seq: 1, time: 2_000, data: { source: { kind: 'user' } } }],
  s3: [{ type: 'user/message', seq: 1, time: 1_000, data: { source: { kind: 'user' } } }],
});

function refreshHarness(
  deferredList?: ReturnType<typeof deferredListGate>,
): Harness {
  return makeHarness({
    archivedIds: [],
    persistedHeaders: [
      { header: { id: 's1', createdAt: 100, cwd: '/tmp/w' } },
      { header: { id: 's2', createdAt: 200, cwd: '/tmp/w' } },
      { header: { id: 's3', createdAt: 300, cwd: '/tmp/w' } },
    ],
    sessionLogs: activityLogs(),
    ...(deferredList === undefined ? {} : { deferredList }),
  });
}

test('a session attached during cache validation supplies the current content', async () => {
  const harness = makeHarness();
  const record = { header: { id: 'cached' }, location: { kind: 'jsonl', path: '/fixture/log' }, revision: '1' };
  // Seed the harness's OWN isolated catalog (never the real user cache).
  const catalog = (harness.state as { sessionCatalog: SessionCatalog }).sessionCatalog;
  await catalog.read('cached', record, async () => ({ blank: true, inputClear: true, hasShell: false, activitySeq: -1, revision: '1' }));
  await catalog.flush();
  let attached = false;
  const get = harness.ctx.get.bind(harness.ctx);
  const services: Record<string, unknown> = {
    sessions: { list: () => [], get: () => attached ? { header: { id: 'cached' }, snapshotEvents: () => activityLogs().s1 } : undefined },
    sessionPersistence: { list: async () => [record], stat: async () => { attached = true; return record; } },
  };
  Object.assign(harness.ctx, { get: (name: Parameters<typeof get>[0]) => services[name] ?? get(name) });
  const opened = await buildResumePickerControlEvent(harness.ctx, harness.state);
  assert.equal(attached, true);
  const rows = (opened.payload as unknown as PickerPayload).sessions;
  assert.deepEqual(rows?.map(row => [row.sessionId, row.draft]), [['cached', false]]);
});

test('branch details of a foreign relative wait even when its log belongs to a foreground tree', async t => {
  const foreign = '/other';
  const current = '/project';
  const sibling = '/worktree';
  const branches: string[] = [];
  t.mock.method(RepoIdentityResolver.prototype, 'resolve', async (cwd: string, phase = 'details') => {
    if (phase === 'details') branches.push(cwd);
    return { dirStatus: 'dir', repoStatus: 'repo', dir: cwd, worktreeRoot: cwd,
      commonDir: cwd === foreign ? foreign : current, gitBranch: phase === 'details' ? 'main' : undefined };
  });
  const h = makeHarness({ persistedHeaders: [
    { header: { id: 'a', cwd: current } }, { header: { id: 'b', cwd: sibling } },
    { header: { id: 'c', cwd: foreign, parentSession: 'a' } },
  ] });
  t.after(() => releaseResumeSnapshot(h.state));
  bindTestWindow(h.state, { session: { id: 'a', header: { id: 'a', cwd: current } } });
  const ready = new Promise<PickerPayload>(resolve => {
    Object.assign(h.state.native!, { pushEvents: ([event]: PresentationEvent[]) => resolve(event!.payload as unknown as PickerPayload) });
  });
  const first = (await buildResumePickerControlEvent(h.ctx, h.state, undefined, h.logger)).payload as unknown as PickerPayload;
  assert.deepEqual(first.sessions?.filter(row => row.inCurrentProject).map(row => row.sessionId).sort(), ['a', 'b']);
  assert.ok(orderedIds(first).includes('c'), 'the project tree already includes its foreign child');
  assert.ok(!branches.includes(foreign));
  // 懒加载：完成帧按需产生 —— 面板首次落在无过滤位置时 Rust 发
  // `resume-load-all`，宿主据此运行延后的全语料加载。
  await requestResumePickerLoadAll(h.state, h.logger, {
    snapshotId: first.snapshotId, revision: first.revision,
  });
  const complete = await ready;
  assert.equal(complete.sessions?.find(row => row.sessionId === 'c')?.gitBranch, 'main');
});

for (const pinChanges of [false, true]) {
  test(`project rows retain activity and order while finishing the inventory (pin change: ${pinChanges})`, async t => {
    const cwd = process.cwd();
    const harness = makeHarness({
      archivedIds: [],
      persistedHeaders: [{ header: { id: 'other', cwd: '/unrelated-resume-fixture' } }],
    });
    t.after(() => releaseResumeSnapshot(harness.state));
    const logs = activityLogs();
    const sessions = Object.keys(logs).map(id => ({
      id, header: { id, cwd }, snapshotEvents: () => logs[id],
    }));
    bindTestWindow(harness.state, {
      session: sessions[2], sessionId: 's3',
      configStore: { readSessionList: () => ({ s2: { lastSeenSeq: 1 } }) },
    });
    const read = deferredListGate([1]);
    let title: string | undefined;
    const services: Record<string, unknown> = {
      sessions: { list: () => sessions, get: (id: string) => sessions.find(s => s.id === id) },
      sessionTitle: { get: (s: { id: string }) => s.id === 's2' ? { title } : undefined },
      sessionQuery: { getListMetadata: () => ({ blank: false }), async observeSession(_id: string, { signal }: { signal?: AbortSignal }) {
        if (signal) {
          await read.gate()();
        }
        return pickerObservation([{ type: 'user/message', seq: 0, time: 2_500 }], false);
      } },
    };
    const get = harness.ctx.get.bind(harness.ctx);
    Object.assign(harness.ctx, { get: (name: Parameters<typeof get>[0]) => services[name] ?? get(name) });
    const pushed = new Promise<PickerPayload>(resolve => {
      Object.assign(harness.state.native!, { pushEvents: (events: PresentationEvent[]) => {
        const frame = events.find(e => e.kind === 'resume_picker');
        if (frame) resolve(frame.payload as unknown as PickerPayload);
      } });
    });
    const first = await buildResumePickerControlEvent(harness.ctx, harness.state, undefined, harness.logger);
    assert.deepEqual(orderedIds(first.payload as unknown as PickerPayload), ['s1', 's2', 's3']);
    // 懒加载：剩余行按需加载 —— 完成帧只在宿主请求剩余行时产生。
    const firstPayload = first.payload as unknown as PickerPayload;
    const requested = requestResumePickerLoadAll(harness.state, harness.logger, {
      snapshotId: firstPayload.snapshotId, revision: firstPayload.revision,
    });
    await read.entered;
    t.after(read.release);
    title = 'New title';
    logs.s2!.push({ type: 'user/message', seq: 2, time: 9_000 });
    noteResumePickerActivity(harness.state, 's2', [2]);
    const light = (await buildResumePickerLightEvent(harness.ctx, harness.state))?.payload as unknown as PickerPayload;
    const projected = (p: PickerPayload) => {
      const row = p.sessions?.find(r => r.sessionId === 's2');
      return [row?.unread, row?.title];
    };
    assert.deepEqual(projected(light), [true, title]);
    let complete: PickerPayload;
    if (pinChanges) {
      harness.pinnedIds.push('s3');
      complete = (await buildResumePickerRefreshEvent(harness.ctx, harness.state))?.payload as unknown as PickerPayload;
      assert.deepEqual(orderedIds(complete), ['s3', 's1', 'other', 's2']);
    } else {
      read.release();
      complete = await pushed;
      await requested;
      assert.deepEqual(orderedIds(complete), ['s1', 'other', 's2', 's3']);
    }
    assert.deepEqual(projected(complete), [true, title]);
  });
}

//
// 帧 1 只读前景行；延后的全语料加载只在宿主请求（`resume-load-all`）时
// 运行。重复/异寿命/无寿命的请求无效果；加载失败以可见的 failed 收尾。

/** 前景行 + 一个树外持久行（保证帧 1 有 remaining）。 */
function lazyHarness(): { harness: Harness; sessions: Array<Record<string, unknown>> } {
  const cwd = process.cwd();
  const harness = makeHarness({
    archivedIds: [],
    persistedHeaders: [{ header: { id: 'other', cwd: '/unrelated-resume-fixture' } }],
  });
  const logs = activityLogs();
  const sessions = Object.keys(logs).map(id => ({
    id, header: { id, cwd }, snapshotEvents: () => logs[id],
  }));
  bindTestWindow(harness.state, {
    session: sessions[0], sessionId: 's1',
    configStore: { readSessionList: () => ({}) },
  });
  const services: Record<string, unknown> = { sessions: { list: () => sessions } };
  const get = harness.ctx.get.bind(harness.ctx);
  Object.assign(harness.ctx, { get: (name: Parameters<typeof get>[0]) => services[name] ?? get(name) });
  return { harness, sessions };
}

const recordFrames = (harness: Harness): PickerPayload[] => {
  const frames: PickerPayload[] = [];
  Object.assign(harness.state.native!, { pushEvents: (events: PresentationEvent[]) => {
    for (const event of events) {
      if (event.kind === 'resume_picker') frames.push(event.payload as unknown as PickerPayload);
    }
  } });
  return frames;
};

test('懒加载：帧 1 延后剩余行，请求后恰好完成一次且重复请求无效果', async t => {
  const { harness } = lazyHarness();
  t.after(() => releaseResumeSnapshot(harness.state));
  const frames = recordFrames(harness);
  const first = await buildResumePickerControlEvent(harness.ctx, harness.state, undefined, harness.logger);
  const firstPayload = first.payload as unknown as PickerPayload;
  assert.equal(firstPayload.remainingState, 'loading', '帧 1 延后剩余行');
  assert.deepEqual(orderedIds(firstPayload), ['s1', 's2', 's3'], '帧 1 只含前景行');
  await requestResumePickerLoadAll(harness.state, harness.logger, {
    snapshotId: firstPayload.snapshotId, revision: firstPayload.revision,
  });
  assert.equal(frames.length, 1, '完成帧恰好一次');
  assert.equal(frames[0]?.remainingState, undefined, '完成帧不再带 loading');
  assert.deepEqual(orderedIds(frames[0]), ['s1', 's2', 's3', 'other'], '完成帧含全部行');
  await requestResumePickerLoadAll(harness.state, harness.logger, {
    snapshotId: firstPayload.snapshotId, revision: firstPayload.revision,
  });
  assert.equal(frames.length, 1, '重复请求无效果');
});

test('懒加载：无寿命/异 snapshotId 的请求被丢弃，并发双请求只加载一次', async t => {
  const { harness } = lazyHarness();
  t.after(() => releaseResumeSnapshot(harness.state));
  const frames = recordFrames(harness);
  await requestResumePickerLoadAll(harness.state, harness.logger, { snapshotId: 1, revision: 1 });
  assert.equal(frames.length, 0, '无打开寿命的请求被丢弃');
  const first = await buildResumePickerControlEvent(harness.ctx, harness.state, undefined, harness.logger);
  const firstPayload = first.payload as unknown as PickerPayload;
  await requestResumePickerLoadAll(harness.state, harness.logger, {
    snapshotId: (firstPayload.snapshotId ?? 0) + 100, revision: firstPayload.revision,
  });
  assert.equal(frames.length, 0, '异 snapshotId 的请求被丢弃');
  await Promise.all([
    requestResumePickerLoadAll(harness.state, harness.logger, {
      snapshotId: firstPayload.snapshotId, revision: firstPayload.revision,
    }),
    requestResumePickerLoadAll(harness.state, harness.logger, {
      snapshotId: firstPayload.snapshotId, revision: firstPayload.revision,
    }),
  ]);
  assert.equal(frames.length, 1, '并发请求只产生一个完成帧');
});

test('懒加载：加载失败以可见的 failed 状态收尾并进日志', async t => {
  const { harness } = lazyHarness();
  t.after(() => releaseResumeSnapshot(harness.state));
  const frames = recordFrames(harness);
  const errors: string[] = [];
  const logger = { info: () => {}, warn: () => {}, debug: () => {},
    error: (line: string) => { errors.push(String(line)); } } as unknown as Logger;
  let failDetails = false;
  t.mock.method(RepoIdentityResolver.prototype, 'resolveMany', async (
    cwds: readonly string[],
    _deadline: number | null,
    phase: 'roots' | 'details' = 'details',
  ) => {
    if (phase === 'details' && failDetails) throw new Error('detail resolution failed');
    const map = new Map<string, CwdIdentity>();
    for (const cwd of cwds) {
      map.set(cwd, { dirStatus: 'dir', repoStatus: 'repo', dir: cwd, commonDir: cwd,
        worktreeRoot: cwd, gitBranch: 'main' });
    }
    return map;
  });
  const first = await buildResumePickerControlEvent(harness.ctx, harness.state, undefined, logger);
  const firstPayload = first.payload as unknown as PickerPayload;
  assert.equal(firstPayload.remainingState, 'loading');
  failDetails = true;
  await requestResumePickerLoadAll(harness.state, logger, {
    snapshotId: firstPayload.snapshotId, revision: firstPayload.revision,
  });
  assert.equal(frames.length, 1, '失败帧被推出');
  assert.equal(frames[0]?.remainingState, 'failed', '可见的 failed 状态');
  assert.ok(errors.some(line => line.includes('resume background load failed')), '失败进日志');
});

test('懒加载：失败后重进可重试，loading 过渡后成功收尾', async t => {
  const { harness } = lazyHarness();
  t.after(() => releaseResumeSnapshot(harness.state));
  const frames = recordFrames(harness);
  const logger = { info: () => {}, warn: () => {}, debug: () => {}, error: () => {} } as unknown as Logger;
  let failDetails = false;
  t.mock.method(RepoIdentityResolver.prototype, 'resolveMany', async (
    cwds: readonly string[],
    _deadline: number | null,
    phase: 'roots' | 'details' = 'details',
  ) => {
    if (phase === 'details' && failDetails) throw new Error('detail resolution failed');
    const map = new Map<string, CwdIdentity>();
    for (const cwd of cwds) {
      map.set(cwd, { dirStatus: 'dir', repoStatus: 'repo', dir: cwd, commonDir: cwd,
        worktreeRoot: cwd, gitBranch: 'main' });
    }
    return map;
  });
  const first = await buildResumePickerControlEvent(harness.ctx, harness.state, undefined, logger);
  const firstPayload = first.payload as unknown as PickerPayload;
  assert.equal(firstPayload.remainingState, 'loading');
  failDetails = true;
  await requestResumePickerLoadAll(harness.state, logger, {
    snapshotId: firstPayload.snapshotId, revision: firstPayload.revision,
  });
  assert.equal(frames.length, 1, '失败帧被推出');
  assert.equal(frames[0]?.remainingState, 'failed', '可见的 failed 状态');
  // 重进重试：延后的加载仍然挂在寿命上，failed -> loading 过渡后再试。
  failDetails = false;
  await requestResumePickerLoadAll(harness.state, logger, {
    snapshotId: firstPayload.snapshotId, revision: firstPayload.revision,
  });
  assert.equal(frames.length, 3, '重试先过渡 loading 再推完成帧');
  assert.equal(frames[1]?.remainingState, 'loading', '重试过渡回 loading');
  assert.equal(frames[2]?.remainingState, undefined, '完成帧不再带 loading');
  assert.deepEqual(orderedIds(frames[2]), ['s1', 's2', 's3', 'other'], '重试成功收齐全部行');
});

test('后台活动刷新保持行序、更新内容与帧令牌，但不推进动作 revision', async () => {
  const harness = refreshHarness();
  const first = await openPicker(harness);
  assert.deepEqual(orderedIds(first), ['s1', 's2', 's3'], '打开按最新消息活动排序');

  // s3 收到新活动：普通后台活动不得让行跳位。
  harness.sessionLogs['s3'] = [
    { type: 'user/message', seq: 1, time: 1_000, data: { source: { kind: 'user' } } },
    { type: 'assistant/message', seq: 2, time: 9_000, data: {} },
  ];
  const refreshed = (await buildResumePickerRefreshEvent(harness.ctx, harness.state))
    ?.payload as unknown as PickerPayload;
  assert.deepEqual(orderedIds(refreshed), ['s1', 's2', 's3'], '普通活动不令行跳位');
  const s3 = refreshed?.sessions?.find((row) => row.sessionId === 's3');
  assert.equal(s3?.lastActivityTime, 9_000, '行内容（活动时间）及时更新');
  assert.equal(refreshed?.revision, first.revision, '后台刷新不推进动作/搜索令牌');
  assert.ok(
    (refreshed as { frameRevision?: number } | undefined)?.frameRevision !== undefined,
    '后台刷新携带帧新鲜度令牌',
  );
  assert.equal(
    harness.pushed.filter((event) => event.kind === 'resume_picker').length,
    1,
    '纯构建（不推送）不产生帧',
  );
});

test('后台刷新不推进动作令牌：刷新之后按下的键不会被判成 stale', async () => {
  const harness = refreshHarness();
  const first = await openPicker(harness);
  // 后台刷新先落地（模拟活动触发的重推）。
  const refreshed = await buildResumePickerRefreshEvent(harness.ctx, harness.state);
  pushControlNew(harness.state, refreshed!);
  // 用户仍用打开时的 revision 发动作：快照 revision 未变 → admit，宿主写发生。
  const payload = await act(harness, {
    type: 'resume-toggle-pin',
    sessionId: 's2',
    snapshotId: first.snapshotId,
    revision: first.revision,
  });
  assert.deepEqual(harness.calls, ['pin:s2'], '后台刷新后动作照常落到宿主');
  assert.match(payload?.notice ?? '', /已置顶/);
  assert.equal(payload?.revision, (first.revision ?? 0) + 1, '动作重推才推进动作令牌');
});

test('动作重推期间完成的旧后台刷新被丢弃（不覆盖新 notice/行状态）', async () => {
  const gate = deferredListGate([2]);
  const harness = makeHarness({ deferredList: gate });
  const first = await openPicker(harness);
  // 第 2 次 list()（后台刷新）挂起 —— 模拟「gather 开始于动作之前」。
  const background = buildResumePickerRefreshEvent(harness.ctx, harness.state);
  await gate.entered;
  // 用户动作完成并重推（第 3 次 list() 直通），动作令牌推进。
  const action = await act(harness, {
    type: 'resume-toggle-pin',
    sessionId: 'session-real',
    snapshotId: first.snapshotId,
    revision: first.revision,
  });
  assert.match(action?.notice ?? '', /已置顶/);
  // 放行旧后台构建：它必须识别自己已过期（动作令牌已变）并丢弃。
  gate.release();
  assert.equal(await background, undefined, '旧后台刷新返回 undefined（不推送）');
  const last = harness.pushed.filter((event) => event.kind === 'resume_picker').at(-1)?.payload as
    | PickerPayload
    | undefined;
  assert.match(last?.notice ?? '', /已置顶/, '最新帧仍是动作结果，未被旧刷新覆盖');
});

test('并发动作重推逆序完成：较早开始的旧帧不得覆盖较新动作的宿主真值', async () => {
  const gate = deferredListGate([2]);
  const harness = refreshHarness(gate);
  const first = await openPicker(harness);
  const pushCount = (): number => harness.pushed.filter((event) => event.kind === 'resume_picker').length;
  assert.equal(pushCount(), 1);

  // 动作 1：置顶 s1；它的重推在全量 gather 的 list() 处挂起（旧帧）。
  handleAction(harness.ctx, harness.config, harness.state, harness.logger, {
    type: 'resume-toggle-pin',
    sessionId: 's1',
    snapshotId: first.snapshotId,
    revision: first.revision,
  } as TuiAction);
  await gate.entered;
  assert.deepEqual(harness.pinnedIds, ['s1']);

  // 动作 2（同一 revision，模拟快速双击）：取消置顶 s1；它的重推正常完成。
  const second = await act(harness, {
    type: 'resume-toggle-pin',
    sessionId: 's1',
    snapshotId: first.snapshotId,
    revision: first.revision,
  });
  assert.deepEqual(harness.pinnedIds, [], '宿主真值：已取消置顶');
  assert.match(second?.notice ?? '', /已取消置顶/);
  assert.equal(pushCount(), 2, '动作 2 的重推已落地');

  // 放行旧帧：它开始得更早，必须被丢弃，不能把画面改回「s1 置顶 + 旧 notice」。
  gate.release();
  await settle();
  assert.equal(pushCount(), 2, '旧动作帧没有追加推送');
  const last = harness.pushed.filter((event) => event.kind === 'resume_picker').at(-1)?.payload as
    | PickerPayload
    | undefined;
  assert.match(last?.notice ?? '', /已取消置顶/, '最终反馈是较新的动作');
  const s1 = last?.sessions?.find((row) => row.sessionId === 's1');
  assert.notEqual(s1?.pinned, true, '最终画面不是过期的置顶状态');
  assert.deepEqual(
    (last?.sessions ?? []).map((row) => row.sessionId),
    (second?.sessions ?? []).map((row) => row.sessionId),
    '旧帧没有改写最终行序',
  );
});

test('全量 gather 期间宿主 pin 再变化：不会被误记为已观察，下一次 tick 补齐', async () => {
  const gate = deferredListGate([2]);
  const harness = refreshHarness(gate);
  const first = await buildResumePickerControlEvent(
    harness.ctx,
    harness.state,
    undefined,
    harness.logger,
  );
  pushControlNew(harness.state, first);
  const firstPayload = first.payload as unknown as PickerPayload;
  assert.deepEqual(orderedIds(firstPayload), ['s1', 's2', 's3']);

  // 其他窗口置顶 s1 → 1s tick 触发全量 gather（list 调用 2 挂起）。
  harness.pinnedIds.unshift('s1');
  await gate.entered;
  // gather 期间另一个变化：s2 成为最近置顶（宿主真值 {s2, s1}）。
  harness.pinnedIds.unshift('s2');

  // 放行第一次 gather：它读到的是 {s1}，可以推送，但 stamp 只能记 {s1}。
  gate.release();
  await settle();
  const afterFirst = harness.pushed
    .filter((event) => event.kind === 'resume_picker')
    .at(-1)?.payload as unknown as PickerPayload;
  const pinnedAfterFirst = (afterFirst?.sessions ?? []).filter((row) => row.pinned === true);
  assert.deepEqual(
    pinnedAfterFirst.map((row) => row.sessionId),
    ['s1'],
    '第一次全量帧反映的是它 gather 起点的 store',
  );

  // 下一次 tick 必须发现 gather 期间的 {s2, s1} 仍未观察，并补齐。
  await new Promise((resolve) => setTimeout(resolve, 1400));
  const last = harness.pushed
    .filter((event) => event.kind === 'resume_picker')
    .at(-1)?.payload as unknown as PickerPayload;
  const pinned = (last?.sessions ?? []).filter((row) => row.pinned === true);
  assert.deepEqual(
    pinned.map((row) => row.sessionId),
    ['s2', 's1'],
    'gather 期间的宿主变化在下一 tick 被补齐（pin 序按宿主）',
  );
  assert.deepEqual(orderedIds(last).slice(0, 2), ['s2', 's1'], '置顶段按最新宿主 pin 序');
  releaseResumeSnapshot(harness.state);
  assert.equal(harness.state.resumePickerWatch, null, '释放后停止 watch');
});

test('轻量刷新：live 标题与活动未读就地更新，零 Session Log 读取且序不变', async () => {
  const harness = refreshHarness();
  bindTestWindow(harness.state);
  const first = await openPicker(harness);
  const listCallsAfterOpen = harness.listCalls;
  const readCalls: string[] = [];
  const originalGet = harness.ctx.get.bind(harness.ctx);
  const originalQuery = originalGet('sessionQuery');
  assert.ok(originalQuery);
  // 覆盖宿主读面：live 会话 s2 + sessionTitle 服务；readSession 记账。
  (harness.ctx as unknown as { get: (name: string) => unknown }).get = (name: string) => {
    if (name === 'sessions') {
      return { list: () => [{ header: { id: 's2' } }] };
    }
    if (name === 'sessionTitle') {
      return { get: () => ({ title: '后台新标题' }) };
    }
    if (name === 'sessionQuery') {
      return {
        ...originalQuery,
        readSession: async (id: Parameters<typeof originalQuery.readSession>[0]) => {
          readCalls.push(id);
          return originalQuery.readSession(id);
        },
      };
    }
    return originalGet(name);
  };
  bindTestWindow(harness.state, {
    configStore: {
      readSessionList: () => ({ s2: { lastSeenSeq: 1 } }),
    },
  });
  noteResumePickerActivity(harness.state, 's2', [5]);
  const event = await buildResumePickerLightEvent(harness.ctx, harness.state);
  const payload = event?.payload as unknown as PickerPayload;
  const s2 = payload?.sessions?.find((row) => row.sessionId === 's2');
  assert.equal(s2?.title, '后台新标题', '标题来自宿主 sessionTitle（不读日志）');
  assert.equal(s2?.unread, true, '活动 seq > lastSeenSeq → 未读点亮');
  assert.deepEqual(orderedIds(payload), orderedIds(first), '轻量刷新不改变打开序');
  assert.equal(harness.listCalls, listCallsAfterOpen, '未重新 list');
  assert.deepEqual(readCalls, [], '未调用 readSession');
  assert.equal(payload?.revision, first.revision, '动作令牌不动');
});

test('动作重推在飞时 resume-search 仍按已落地 revision 发起（不被预留令牌误拒）', async () => {
  const gate = deferredListGate([2]);
  const harness = refreshHarness(gate);
  const first = await openPicker(harness);
  // 动作重推开始：构建开始就预留 revision，gather 在 list() 处挂起。
  handleAction(harness.ctx, harness.config, harness.state, harness.logger, {
    type: 'resume-toggle-pin',
    sessionId: 's2',
    snapshotId: first.snapshotId,
    revision: first.revision,
  } as TuiAction);
  await gate.entered;
  assert.equal(
    harness.state.resumePickerRevision,
    (first.revision ?? 0) + 1,
    '构建开始预留了 revision',
  );
  assert.equal(
    liveResumeSnapshot(harness.state)?.revision,
    first.revision,
    '界面最后已接收的帧仍是旧 revision',
  );
  // Rust 此刻也只持有旧 revision；搜索必须能用，而不是被预留号判 stale。
  const before = harness.searchSignals.length;
  handleAction(harness.ctx, harness.config, harness.state, harness.logger, searchAction(first));
  await settle();
  assert.equal(harness.searchSignals.length, before + 1, '搜索没有被误丢');
  const building = harness.pushed
    .filter((event) => event.kind === 'resume_search_results')
    .at(-1)?.payload as { building?: boolean } | undefined;
  assert.equal(building?.building, true, 'building 帧已回给面板');
  gate.release();
  await settle();
  releaseResumeSnapshot(harness.state);
});

test('动作重推构建异常失败后，搜索仍用已落地 revision 工作（不永久失效）', async () => {
  const harness = refreshHarness();
  const first = await openPicker(harness);
  const framesBefore = harness.pushed.filter((event) => event.kind === 'resume_picker').length;
  // 让动作构建在 gather 的 live 列表处抛错：build 失败、无帧落地，但 revision
  // 已在构建开始预留。
  const originalGet = harness.ctx.get.bind(harness.ctx);
  (harness.ctx as unknown as { get: (name: string) => unknown }).get = (name: string) => {
    if (name === 'sessions') return { get: () => undefined, list: () => { throw new Error('gather boom'); } };
    return originalGet(name);
  };
  handleAction(harness.ctx, harness.config, harness.state, harness.logger, {
    type: 'resume-toggle-pin',
    sessionId: 's2',
    snapshotId: first.snapshotId,
    revision: first.revision,
  } as TuiAction);
  await new Promise((resolve) => setTimeout(resolve, 30));
  assert.equal(
    harness.state.resumePickerRevision,
    (first.revision ?? 0) + 1,
    '失败的构建仍预留了 revision',
  );
  assert.equal(
    liveResumeSnapshot(harness.state)?.revision,
    first.revision,
    '失败构建没有推进已落地帧',
  );
  assert.equal(
    harness.pushed.filter((event) => event.kind === 'resume_picker').length,
    framesBefore,
    '失败构建没有推帧',
  );
  const before = harness.searchSignals.length;
  handleAction(harness.ctx, harness.config, harness.state, harness.logger, searchAction(first));
  await settle();
  assert.equal(harness.searchSignals.length, before + 1, '失败后搜索仍能发起（不会永久失效）');
  releaseResumeSnapshot(harness.state);
});

test('面板关闭后迟到的 resume-search 被拒绝（不再无面板起搜索）', async () => {
  const harness = refreshHarness();
  const first = await openPicker(harness);
  handleAction(harness.ctx, harness.config, harness.state, harness.logger, {
    type: 'resume-close',
    snapshotId: first.snapshotId,
    revision: first.revision,
  } as TuiAction);
  await settle();
  assert.equal(liveResumeSnapshot(harness.state), undefined, '寿命已结束');
  const before = harness.searchSignals.length;
  const pushedBefore = harness.pushed.length;
  handleAction(harness.ctx, harness.config, harness.state, harness.logger, searchAction(first));
  await settle();
  assert.equal(harness.searchSignals.length, before, '关闭后没有发起搜索');
  assert.equal(harness.pushed.length, pushedBefore, '关闭后没有回推搜索帧');
});

test('宿主 pin/归档变化立即采用新序：置顶浮顶、取消置顶回打开时的位置', async () => {
  const harness = refreshHarness();
  const first = await openPicker(harness);
  assert.deepEqual(orderedIds(first), ['s1', 's2', 's3']);

  // 其他窗口置顶 s2：宿主 getter 变化 → 新序（置顶段在前，其余按活动）。
  harness.pinnedIds.unshift('s2');
  const pinned = (await buildResumePickerRefreshEvent(harness.ctx, harness.state))
    ?.payload as unknown as PickerPayload;
  assert.deepEqual(orderedIds(pinned), ['s2', 's1', 's3'], '置顶立即浮顶');
  assert.equal(pinned.revision, first.revision, '外部置顶不打断动作令牌');

  // 取消置顶：回到打开时的普通树位置（本例活动没变，与打开序相同）。
  harness.pinnedIds.length = 0;
  const unpinned = (await buildResumePickerRefreshEvent(harness.ctx, harness.state))
    ?.payload as unknown as PickerPayload;
  assert.deepEqual(orderedIds(unpinned), ['s1', 's2', 's3'], '取消置顶回到打开时的位置');
});

test('1s watch：轻量刷新按活动点亮未读（不读日志），store 变化才全量重推', async () => {
  const harness = refreshHarness();
  bindTestWindow(harness.state);
  // 带 logger 打开 → 启动打开期 watch（1s 轻量投影 + pin/归档 getter 比对）。
  const frame = await buildResumePickerControlEvent(
    harness.ctx,
    harness.state,
    undefined,
    harness.logger,
  );
  pushControlNew(harness.state, frame);
  const opened = harness.pushed.filter((event) => event.kind === 'resume_picker').length;
  assert.equal(opened, 1);
  const listCallsAfterOpen = harness.listCalls;

  // 已读游标 s2=1，新活动 seq=5 → 下一次 1s tick 的轻量刷新点亮未读。
  bindTestWindow(harness.state, {
    configStore: {
      readSessionList: () => ({ s2: { lastSeenSeq: 1 } }),
    },
  });
  noteResumePickerActivity(harness.state, 's2', [5]);
  await new Promise((resolve) => setTimeout(resolve, 1400));
  const light = harness.pushed
    .filter((event) => event.kind === 'resume_picker')
    .at(-1)?.payload as unknown as PickerPayload;
  const s2row = light?.sessions?.find((row) => row.sessionId === 's2');
  assert.equal(s2row?.unread, true, '轻量刷新点亮未读');
  assert.deepEqual(orderedIds(light), ['s1', 's2', 's3'], '轻量刷新不改变打开序');
  assert.equal(harness.listCalls, listCallsAfterOpen, '轻量刷新不重新 list/读日志');

  // 外部置顶：1s getter 轮询发现变化 → 唯一一次全量重推；只有置顶段变化。
  harness.pinnedIds.unshift('s3');
  await new Promise((resolve) => setTimeout(resolve, 1400));
  const last = harness.pushed
    .filter((event) => event.kind === 'resume_picker')
    .at(-1)?.payload as unknown as PickerPayload;
  assert.deepEqual(orderedIds(last), ['s3', 's1', 's2'], '外部置顶浮顶，其余保持打开序');
  releaseResumeSnapshot(harness.state);
  assert.equal(harness.state.resumePickerWatch, null, '关闭/释放后停止 watch');
});

//
// 一次打开 = 一份冻结兄弟序：重推只按当前宿主 pin 集重建置顶段、按冻结序重建
// 普通森林。所以 pin→unpin 往返回到打开时的位置；数据面读不到时保留最近一次
// 可信状态，绝不把「读失败」当成「都删了 / 都没置顶」。

test('pin→unpin 往返：取消置顶回到打开时的位置，不按取消时的活动重排', async () => {
  const harness = refreshHarness();
  const first = await openPicker(harness);
  assert.deepEqual(orderedIds(first), ['s1', 's2', 's3']);

  // 用户置顶 s3：宿主 pin 集写入 → 动作重推（置顶段按宿主 pin 序）。
  const pinned = await act(harness, {
    type: 'resume-toggle-pin',
    sessionId: 's3',
    snapshotId: first.snapshotId,
    revision: first.revision,
  });
  assert.deepEqual(orderedIds(pinned), ['s3', 's1', 's2'], '置顶浮顶');

  // 期间 s1、s2 都收到更新的消息活动（fresh 序会变成 s2, s1, s3）。
  harness.sessionLogs['s1'] = [
    { type: 'user/message', seq: 1, time: 3_000, data: { source: { kind: 'user' } } },
    { type: 'assistant/message', seq: 2, time: 8_000, data: {} },
  ];
  harness.sessionLogs['s2'] = [
    { type: 'user/message', seq: 1, time: 2_000, data: { source: { kind: 'user' } } },
    { type: 'assistant/message', seq: 2, time: 9_000, data: {} },
  ];

  // 取消置顶：s3 回到**打开时**的位置（队尾），不是按此刻活动重算的邻域。
  const unpinned = await act(harness, {
    type: 'resume-toggle-pin',
    sessionId: 's3',
    snapshotId: pinned?.snapshotId,
    revision: pinned?.revision,
  });
  assert.deepEqual(
    orderedIds(unpinned),
    ['s1', 's2', 's3'],
    '取消置顶复原打开序（fresh 序会是 s2, s1, s3）',
  );
  assert.equal(rowOf(unpinned, 's3')?.pinned, undefined, '置顶标记已清除');
  // 行内容仍是宿主真值（活动时间已更新）：冻结的只是位置，不是内容。
  assert.equal(rowOf(unpinned, 's2')?.lastActivityTime, 9_000);
});

test('部分/失败的持久化读取不被当成空快照：保留上一帧的行，不整表删除', async () => {
  const harness = refreshHarness();
  const first = await openPicker(harness);
  assert.deepEqual(orderedIds(first), ['s1', 's2', 's3']);
  assert.equal(liveResumeSnapshot(harness.state)?.lastCandidates.length, 3);

  // 下一次 gather 的 persistence.list() 抛错（读到一半失败/后端不可用）。
  let reads = 0;
  const failingCtx = {
    get: (name: string): unknown => {
      if (name === 'sessionPersistence') {
        return {
          list: async () => {
            reads += 1;
            throw new Error('persistence unavailable');
          },
        };
      }
      return (harness.ctx.get as (key: string) => unknown)(name);
    },
    on: () => () => false,
  } as unknown as Context;
  const degraded = (await buildResumePickerRefreshEvent(failingCtx, harness.state))
    ?.payload as unknown as PickerPayload;
  assert.equal(reads, 1, '一次打开只尝试一次宿主枚举');
  assert.deepEqual(
    orderedIds(degraded),
    ['s1', 's2', 's3'],
    '一次失败的读取证明不了任何会话消失：行与顺序都保留',
  );
  assert.equal(liveResumeSnapshot(harness.state)?.lastCandidates.length, 3, '候选缓存保留');

  // 完整同步恢复后照常收敛（这里是同一个集合，顺序仍按冻结序）。
  const recovered = (await buildResumePickerRefreshEvent(harness.ctx, harness.state))
    ?.payload as unknown as PickerPayload;
  assert.deepEqual(orderedIds(recovered), ['s1', 's2', 's3']);
});

test('pin/archive getter 不可用不把异常当空集：保留最近一次可信的置顶段与归档标记', async () => {
  const harness = makeHarness({
    pinnedIds: ['s2'],
    archivedIds: [],
    persistedHeaders: [
      { header: { id: 's1', createdAt: 100, cwd: '/tmp/w' } },
      { header: { id: 's2', createdAt: 200, cwd: '/tmp/w' } },
      { header: { id: 's3', createdAt: 300, cwd: '/tmp/w' } },
    ],
    sessionLogs: activityLogs(),
  });
  const first = await openPicker(harness);
  assert.deepEqual(orderedIds(first), ['s2', 's1', 's3'], '打开时按宿主 pin 段 + 活动序');

  // registry 未初始化/读面抛错：pin 与 archive 都读不到。
  const blindCtx = {
    get: (name: string): unknown => {
      if (name === 'workspaceRegistry') throw new Error('registry not initialized');
      return (harness.ctx.get as (key: string) => unknown)(name);
    },
    on: () => () => false,
  } as unknown as Context;
  const blind = (await buildResumePickerRefreshEvent(blindCtx, harness.state))
    ?.payload as unknown as PickerPayload;
  assert.equal(blind.searchIncomplete, true);
  assert.deepEqual(
    orderedIds(blind),
    ['s2', 's1', 's3'],
    '读不到 pin 集 ≠ pin 集为空：置顶段保持上一次可信状态',
  );
  assert.equal(rowOf(blind, 's2')?.pinned, true, '置顶标记同样保留（不谎报已取消）');
});

test('打开后新增的会话在本次寿命内取得稳定位置：后到的新行不挤开先到的', async () => {
  const headers: Array<Record<string, unknown>> = [
    { header: { id: 's1', createdAt: 100, cwd: '/tmp/w' } },
    { header: { id: 's2', createdAt: 200, cwd: '/tmp/w' } },
  ];
  const harness = makeHarness({
    archivedIds: [],
    persistedHeaders: headers,
    sessionLogs: activityLogs(),
  });
  const first = await openPicker(harness);
  assert.deepEqual(orderedIds(first), ['s1', 's2']);

  // s3 在被接受的帧里出现：接在兄弟组末尾。
  headers.push({ header: { id: 's3', createdAt: 900, cwd: '/tmp/w' } });
  const withS3 = (await buildResumePickerRefreshEvent(harness.ctx, harness.state))
    ?.payload as unknown as PickerPayload;
  assert.deepEqual(orderedIds(withS3), ['s1', 's2', 's3']);

  // s4 的 createdAt 更新（gather 序排在 s3 之前）：s3 的位置已被本次打开记住，
  // 不能被后到的新行挤开。
  headers.push({ header: { id: 's4', createdAt: 950, cwd: '/tmp/w' } });
  const withS4 = (await buildResumePickerRefreshEvent(harness.ctx, harness.state))
    ?.payload as unknown as PickerPayload;
  assert.deepEqual(
    orderedIds(withS4),
    ['s1', 's2', 's3', 's4'],
    '先到的新行保持位置，后到的接末尾（不按 gather 序重算）',
  );
  const order = liveResumeSnapshot(harness.state)?.listOrder;
  assert.deepEqual(
    ['s1', 's2', 's3', 's4'].map((id) => order?.path.get(id)),
    [[0], [1], [2], [3]],
    '寿命缓存记住每个会话的兄弟位置（视图缓存，非持久权威）',
  );
});

test('同词切筛选与清空取消上一请求，迟到的查询、范围和面板不能中断当前搜索', async () => {
  const harness = makeHarness();
  const frame = await openPicker(harness);
  const send = (action: TuiAction) => handleAction(harness.ctx, harness.config, harness.state, harness.logger, action);
  send(searchAction(frame));
  send(searchAction(frame, 1, 1));
  assert.equal(harness.searchSignals[0]?.aborted, true);
  send(searchAction(frame, 1, 0));
  send(searchAction(frame, 0, 2));
  send({ ...searchAction(frame, 2, 2), snapshotId: 99 });
  assert.equal(harness.searchSignals.length, 2);
  assert.equal(harness.searchSignals[1]?.aborted, false);
  send({ ...searchAction(frame, 2, 1), query: '' });
  assert.equal(harness.searchSignals[1]?.aborted, true);
  send(searchAction(frame, 1, 1));
  await settle();
  const results = harness.pushed.filter(e => e.kind === 'resume_search_results');
  assert.equal(results.length, 3);
  assert.deepEqual(results.at(-1)?.payload, {
    query: '', revision: frame.revision, snapshotId: frame.snapshotId, queryRevision: 2, scopeRevision: 1,
    sourceFrameRevision: frame.frameRevision, resultFrameRevision: 1, items: [],
  });
  releaseResumeSnapshot(harness.state);
});

for (const action of ['close', 'reopen', 'switch', 'exit'] as const) {
  test('an outstanding initial read cannot publish after ' + action, async () => {
    const gate = deferredListGate([1]);
    const h = refreshHarness(gate);
    const { sessionId, instance } = bindTestWindow(h.state)!;
    h.state.deliveredWindow = { sessionId, instance, generation: 1 };
    const old = buildResumePickerControlEvent(h.ctx, h.state);
    const rejected = assert.rejects(old, /superseded|abort/i);
    await gate.entered;
    const signal = h.state.resumeFrameRead!.signal;
    if (action === 'close') releaseResumeSnapshot(h.state);
    if (action === 'switch') h.state.deliveredWindow = { sessionId, instance, generation: 2 };
    if (action === 'exit') h.state.disposed = true;
    const newer = action === 'reopen' ? await buildResumePickerControlEvent(h.ctx, h.state) : undefined;
    if (action === 'close' || action === 'reopen') assert.equal(signal.aborted, true);
    gate.release();
    await rejected;
    assert.equal(h.state.resumeFrameRead, undefined);
    assert.equal(liveResumeSnapshot(h.state)?.snapshotId, (newer?.payload as PickerPayload | undefined)?.snapshotId);
    assert.deepEqual(h.pushed, []);
    releaseResumeSnapshot(h.state);
  });
}

test('a refresh reading the same session cannot commit after a display generation change', async () => {
  const gate = deferredListGate([2]);
  const h = refreshHarness(gate);
  const { sessionId, instance } = bindTestWindow(h.state)!;
  h.state.deliveredWindow = { sessionId, instance, generation: 1 };
  await openPicker(h);
  const previous = liveResumeSnapshot(h.state)!;
  const revision = previous.revision;
  const refresh = buildResumePickerRefreshEvent(h.ctx, h.state);
  await gate.entered;
  h.state.deliveredWindow = { sessionId, instance, generation: 2 };
  gate.release();
  assert.equal(await refresh, undefined);
  assert.equal(liveResumeSnapshot(h.state), undefined);
  assert.equal(previous.revision, revision);
  releaseResumeSnapshot(h.state);
});

test('a new full read aborts the previous read even before the newer list has returned', async () => {
  const gate = deferredListGate([2, 3]);
  const h = refreshHarness(gate);
  await openPicker(h);
  const first = buildResumePickerRefreshEvent(h.ctx, h.state);
  await gate.entered;
  const signal = h.state.resumeFrameRead!.signal;
  const second = buildResumePickerRefreshEvent(h.ctx, h.state);
  assert.equal(signal.aborted, true);
  assert.equal(h.state.resumeFrameRead!.signal.aborted, false);
  gate.release();
  assert.equal(await first, undefined);
  assert.ok(await second);
  assert.equal(h.state.resumeFrameRead, undefined);
  releaseResumeSnapshot(h.state);
});

function searchResults(h: Harness) {
  return h.pushed.filter(e => e.kind === 'resume_search_results').map(e => e.payload as Record<string, unknown>);
}

test('首屏未展开的目录可能属于当前项目，空范围不发全文请求也不冒充完整', async t => {
  t.mock.method(RepoIdentityResolver.prototype, 'resolve', async (cwd: string) => ({
    dirStatus: 'dir', repoStatus: 'repo', dir: cwd, worktreeRoot: cwd, commonDir: cwd,
  }));
  const h = makeHarness({ persistedHeaders: [
    { header: { id: 'local', cwd: '/here' } },
    { header: { id: 'no-dir' } },
    { header: { id: 'hidden', origin: 'side' } },
  ] });
  t.after(() => releaseResumeSnapshot(h.state));
  bindTestWindow(h.state, { session: { id: 'local', header: { id: 'local', cwd: '/here' } } });
  const event = await buildResumePickerControlEvent(h.ctx, h.state, undefined, h.logger);
  const first = event.payload as unknown as PickerPayload;
  assert.deepEqual(orderedIds(first), ['local']);
  assert.equal(first.projectScopeIncomplete, true);
  assert.equal(first.worktreeScopeIncomplete, true);
  const request = searchAction(first);
  request.searchScope.includeSessionIds = ['hidden', 'no-dir'];
  request.searchScope.scopeIncomplete = true;
  await runResumeSearch(h.ctx, h.state, request);
  assert.deepEqual(h.searchSignals, []);
  assert.equal(searchResults(h).at(-1)?.scopeIncomplete, true);
  assert.deepEqual(searchResults(h).at(-1)?.items, []);
});

test('续查绑定已经发布的查询、范围、会话池与最后一帧，换词和关闭会撤销未完成的读', async () => {
  const h = makeHarness();
  const frame = await openPicker(h);
  const initial = searchAction(frame);
  initial.searchScope.includeSessionIds = ['session-real', 'session-real', 'missing'];
  const requests: SessionSearchQuery[] = [];
  const gate = deferredListGate([2]);
  Object.assign(h.ctx.get('sessionSearch')!, {
    async *stream(request: SessionSearchQuery, options: SessionSearchOptions) {
      requests.push(request);
      h.searchSignals.push(options.signal);
      await gate.gate()();
      yield { type: 'matches', items: ['missing', 'session-real', 'session-archived'].map(sessionId => ({
        sessionId, match: { field: 'prompt', seq: 0, time: 1, snippet: 'snippet', highlights: [] },
      })) };
      yield { type: 'done', complete: true, hasMore: true };
    },
  });
  const run = (action: typeof initial) => runResumeSearch(h.ctx, h.state, action);
  const results = () => searchResults(h);
  await run(initial);
  assert.deepEqual(requests[0]?.includeSessionIds, ['session-real']);
  assert.deepEqual(results().at(-1)?.items, [
    { sessionId: 'session-real', field: 'prompt', seq: 0, time: 1, snippet: 'snippet' },
  ]);
  const more = {
    ...initial,
    searchScope: {
      ...initial.searchScope, followUp: 'more' as const, resultFrameRevision: Number(results().at(-1)?.resultFrameRevision),
    },
  };
  for (const changed of [
    { queryRevision: 2 }, { scopeRevision: 1 }, { sourceFrameRevision: 0 }, { resultFrameRevision: 1 },
    { includeSessionIds: ['session-archived'] }, { waitingForScope: true }, { followUp: 'retry' as const },
  ]) await run({ ...more, searchScope: { ...more.searchScope, ...changed } });
  await run({ ...more, query: 'other' });
  await run({ ...more, snapshotId: more.snapshotId + 1 });
  assert.equal(requests.length, 1);
  const active = run(more);
  await gate.entered;
  await run(more);
  assert.equal(requests.length, 2);
  assert.deepEqual(requests[1]?.excludeSessionIds, ['session-real']);
  assert.equal(h.searchSignals[1], h.searchSignals[0]);
  const before = results().length;
  await run({ ...searchAction(frame, 2), query: 'other' });
  assert.equal(h.searchSignals[1]?.aborted, true);
  gate.release();
  await active;
  await run(more);
  assert.equal(requests.length, 3);
  assert.ok(results().slice(before).every(result => result.queryRevision === 2));
  releaseResumeSnapshot(h.state);
  assert.equal(h.searchSignals[2]?.aborted, true);
  await run({ ...more, searchScope: { ...more.searchScope, queryRevision: 2 } });
  assert.equal(requests.length, 3);
});

test('续查遇到结果帧漂移、范围变化或读已撤销时按原请求返回过期帧', async t => {
  const h = makeHarness();
  t.after(() => releaseResumeSnapshot(h.state));
  const initial = searchAction(await openPicker(h));
  initial.searchScope.includeSessionIds = ['session-real'];
  let calls = 0;
  Object.assign(h.ctx.get('sessionSearch')!, {
    async *stream() {
      calls++;
      yield { type: 'matches', items: [
        { sessionId: 'session-real', match: { field: 'prompt', seq: 0, time: 1, snippet: 'snippet', highlights: [] } },
      ] };
      yield { type: 'done', complete: false, hasMore: true, progress: { state: 'indexing' } };
    },
  });
  await runResumeSearch(h.ctx, h.state, initial);
  const frame = Number(searchResults(h).at(-1)?.resultFrameRevision);
  for (const changed of [{ resultFrameRevision: frame - 1 }, { includeSessionIds: [] }, {}]) {
    if (!Object.keys(changed).length) h.state.resumeSearch!.controller.abort();
    for (const followUp of ['more', 'retry'] as const) {
      const searchScope = { ...initial.searchScope, followUp, resultFrameRevision: frame, ...changed };
      const before = searchResults(h).length;
      await runResumeSearch(h.ctx, h.state, { ...initial, searchScope });
      assert.equal(searchResults(h).length, before + 1);
      assert.deepEqual(searchResults(h).at(-1), {
        query: initial.query, revision: initial.revision, snapshotId: initial.snapshotId,
        queryRevision: searchScope.queryRevision, scopeRevision: searchScope.scopeRevision,
        sourceFrameRevision: searchScope.sourceFrameRevision, resultFrameRevision: searchScope.resultFrameRevision,
        followUpExpired: true,
      });
    }
  }
  assert.equal(calls, 1);
});

test('改词、补查和供应商故障不会把查询或错误详情写进日志，已有命中保留', async () => {
  const h = makeHarness();
  const frame = await openPicker(h);
  const logs: unknown[][] = [];
  const capture = (...args: unknown[]) => logs.push(args);
  Object.assign(h.logger, { error: capture, info: capture, warn: capture, debug: capture });
  const query = 'private-query-marker';
  let calls = 0;
  Object.assign(h.ctx.get('sessionSearch')!, {
    async *stream(_request: SessionSearchQuery, { continuation }: SessionSearchOptions) {
      calls++;
      if (continuation) throw new Error('secret-provider-detail ' + query);
      yield { type: 'matches', items: [{
        sessionId: 'session-real', match: { field: 'response', seq: 3, time: 1, snippet: 'ok', highlights: [] },
      }] };
      yield { type: 'done', complete: false, hasMore: false, progress: { state: 'indexing' } };
    },
  });
  const action = { ...searchAction(frame), query };
  const send = (request: typeof action) => handleAction(h.ctx, h.config, h.state, h.logger, request);
  const last = () => searchResults(h).at(-1)!;
  send(action);
  await settle();
  const retry = { ...action.searchScope, followUp: 'retry' as const, resultFrameRevision: Number(last().resultFrameRevision) };
  send({ ...action, searchScope: retry });
  await settle();
  assert.equal(calls, 2);
  assert.match(String(last().error), /失败/);
  assert.equal(last().retryAfterMs, undefined);
  assert.equal(last().resultFrameRevision, retry.resultFrameRevision + 1);
  assert.deepEqual(last().items, [{ sessionId: 'session-real', field: 'response', seq: 3, time: 1, snippet: 'ok' }]);
  send({ ...searchAction(frame, 2), query: '' });
  await settle();
  assert.doesNotMatch(JSON.stringify(logs), /private-query-marker|secret-provider-detail/);
  assert.doesNotMatch(JSON.stringify(h.pushed), /secret-provider-detail/);
  releaseResumeSnapshot(h.state);
});
