/**
 * （切片 5）：投递回执、已读水位与未读/运行徽标 —— TS 侧。
 *
 * 合同：
 * - N（docs/Reference/sessions.md）§3「徽标」全条
 *   （● 未读判据 = 用户可见事件白名单的每会话单调 seq、父行聚合后代、归档行
 *   不参与未读与置顶、已读水位 = 最后一个被成功写入 DTO 批次的用户可见事件
 *   的 seq）、§5 lastSeenSeq 写口；
 *   §6.1（sink 静默返回不能当回执）/ §6.2（receipt 冻结形状、推进判据、
 *   首次 baseline、-1 哨兵）、§2 徽标列、§7 不变量（状态信号不冒充成功）。
 *
 * 计算全在 TS；Rust 渲染面由 crates/dsh-build-tui/tests/session_list_badges.rs
 * 钉住（含 waiting 形状预留的缺失渲染）。
 */
import { pickerObservation, pickerProjections } from './helpers/resume-picker.js';
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import type { Context, Logger } from '@deepseek-ai/cordis';
import { SESSION_FORMAT_VERSION, SessionId } from '@deepseek-ai/dsh-session';
import type { SessionHeader } from '@deepseek-ai/dsh-session';
import { EventBatcher } from '../src/batcher.js';
import { applySessionListBadges, buildResumePickerControlEvent, liveSessionsStatusOf, recordSessionSeen } from '../src/runtime/session-startup.js';
import { SessionCatalog } from '../src/runtime/session-catalog.js';
import type { RuntimeState } from '../src/runtime/state.js';
import { isEligibleActivityEvent, maxActivitySeqOf } from '../src/types.js';
import type { PickerSession, PresentationEvent, SurfaceDeliveryReceipt } from '../src/types.js';
import { adoptLegacyWindow, bindTestWindow, windowOf } from './helpers/window.js';

/** Isolated catalog cache: tests never touch the real user cache path. */
const catalogTempDir = mkdtempSync(join(tmpdir(), 'dsh-build-catalog-'));
let catalogSeq = 0;
process.once('exit', () => rmSync(catalogTempDir, { recursive: true, force: true }));
const isolatedCatalog = (): SessionCatalog => new SessionCatalog({
  cacheFile: join(catalogTempDir, `resume-summary-v3-${catalogSeq++}.json`),
});

const silentLogger = {
  info: () => {}, debug: () => {}, error: () => {}, warn: () => {},
} as unknown as Logger;

/**
 * 轮询等待条件成立（上限 ~2s）。**不要**用固定 `setTimeout` 睡一下再断言：
 * 全量套件下 node 的定时器会被其它测试文件的负载推迟，固定睡眠会产生
 * 假红（本用例就曾在单文件跑绿、全量跑红）。
 */
async function waitFor(condition: () => boolean, ms = 2000): Promise<void> {
  const deadline = Date.now() + ms;
  while (!condition() && Date.now() < deadline) {
    await new Promise((resolve) => setTimeout(resolve, 5));
  }
}

const event = (seq: number, type: string, data?: unknown): { seq: number; type: string; data?: unknown; time?: number } => ({
  seq, type, ...(data === undefined ? {} : { data }),
});


test('activitySeq 白名单：assistant/message、tool/result、人类 user/message 算活动；其余一概不算', () => {
  assert.equal(isEligibleActivityEvent(event(0, 'assistant/message')), true);
  assert.equal(isEligibleActivityEvent(event(1, 'tool/result')), true);
  assert.equal(isEligibleActivityEvent(event(2, 'user/message', { text: 'hi', source: { kind: 'user' } })), true);
  // 不算：非展示事件、system/message、plugin 注入载体、user-question-reply。
  assert.equal(isEligibleActivityEvent(event(3, 'turn/start')), false);
  assert.equal(isEligibleActivityEvent(event(4, 'step/end')), false);
  assert.equal(isEligibleActivityEvent(event(5, 'assistant/attempt')), false);
  assert.equal(isEligibleActivityEvent(event(6, 'tool/call')), false);
  assert.equal(isEligibleActivityEvent(event(7, 'system/message')), false);
  assert.equal(isEligibleActivityEvent(event(8, 'user/message', { source: { kind: 'plugin' } })), false);
  assert.equal(isEligibleActivityEvent(event(9, 'user/message', { source: { kind: 'user-question-reply' } })), false);
  // source 整体缺省的旧日志按普通用户消息保守纳入（foldTurnCopyText 同口径）。
  assert.equal(isEligibleActivityEvent(event(10, 'user/message', { text: 'legacy' })), true);
});

test('maxActivitySeqOf 取合格活动最大 seq；坏 seq 不计；空集 undefined（与 -1 哨兵是两套坐标）', () => {
  const volume = [
    event(0, 'turn/start'),
    event(1, 'user/message', { source: { kind: 'user' } }),
    event(2, 'system/message'),
    event(3, 'assistant/message'),
    event(4, 'tool/result'),
    event(5, 'turn/end'),
  ];
  assert.equal(maxActivitySeqOf(volume), 4, '合格活动最大 seq，边界/系统事件不抬水位');
  assert.equal(maxActivitySeqOf([event(6, 'system/message')]), undefined, '全不合格 → undefined');
  assert.equal(maxActivitySeqOf([]), undefined);
  assert.equal(
    maxActivitySeqOf([event(Number.NaN, 'assistant/message'), event(-1, 'tool/result'), event(1.5, 'tool/result'), event(7, 'tool/result')]),
    7,
    'NaN/负数/非整数 seq 不计（R3 §6.2 坏 seq 不计）',
  );
  assert.equal(maxActivitySeqOf([event(0, 'user/message', { source: { kind: 'user' } })]), 0, 'seq 0 是合法值，不得当缺失');
});


const badgeRow = (sessionId: string, extra: Partial<PickerSession> = {}): PickerSession => ({
  sessionId,
  ...extra,
});

test('unread = activitySeq > lastSeenSeq：相等/更旧不亮；缺游标与读失败都不亮（fail-open）', () => {
  const rows = [badgeRow('newer'), badgeRow('equal'), badgeRow('older'), badgeRow('no-cursor'), badgeRow('no-activity')];
  const out = applySessionListBadges(rows, {
    activitySeq: new Map([
      ['newer', 5], ['equal', 3], ['older', 1], ['no-cursor', 9],
    ]),
    lastSeenSeq: { newer: 3, equal: 3, older: 4 },
  });
  const byId = new Map(out.map((r) => [r.sessionId, r]));
  assert.equal(byId.get('newer')?.unread, true);
  assert.equal(byId.get('equal')?.unread, undefined, 'activitySeq === lastSeenSeq 不亮');
  assert.equal(byId.get('older')?.unread, undefined);
  assert.equal(byId.get('no-cursor')?.unread, undefined, '缺游标初次视为已读（R3 §2）');
  assert.equal(byId.get('no-activity')?.unread, undefined, '读失败（无 activitySeq 条目）不猜');
  assert.notEqual(rows[0], out[0], '入参行不被原地改写（out 是新对象）');
});

test('归档行不参与未读：行标记与宿主归档集双路都不亮、不收聚合', () => {
  const rows = [
    badgeRow('arc-flag', { archived: true, parentSession: undefined }),
    badgeRow('arc-set', { parentSession: undefined }),
    badgeRow('kid', { parentSession: 'arc-set' }),
  ];
  const out = applySessionListBadges(rows, {
    activitySeq: new Map([['arc-flag', 5], ['arc-set', 1], ['kid', 9]]),
    lastSeenSeq: { 'arc-flag': 0, 'arc-set': 0, kid: 0 },
    archivedIds: new Set(['arc-set']),
  });
  const byId = new Map(out.map((r) => [r.sessionId, r]));
  assert.equal(byId.get('arc-flag')?.unread, undefined, 'archived 行标记 → 不亮');
  assert.equal(byId.get('arc-set')?.unread, undefined, '宿主归档集 → 不亮');
  assert.equal(byId.get('kid')?.unread, true);
  assert.equal(byId.get('arc-set')?.unreadDescendantCount, undefined, '归档行不收聚合计数');
});

test('未读聚合到祖先（含多层折叠）：链上每个候选集内祖先行 +1（计数 = 未读后代会话数）', () => {
  const rows = [
    badgeRow('root', { createdAt: 3 }),
    badgeRow('mid', { createdAt: 2, parentSession: 'root' }),
    badgeRow('leaf-a', { createdAt: 1, parentSession: 'mid' }),
    badgeRow('leaf-b', { createdAt: 1, parentSession: 'mid' }),
    badgeRow('calm', { createdAt: 1 }),
  ];
  const out = applySessionListBadges(rows, {
    activitySeq: new Map([['leaf-a', 9], ['leaf-b', 9], ['calm', 9]]),
    lastSeenSeq: { root: 8, mid: 8, 'leaf-a': 0, 'leaf-b': 0, calm: 9 },
  });
  const byId = new Map(out.map((r) => [r.sessionId, r]));
  assert.equal(byId.get('leaf-a')?.unread, true);
  assert.equal(byId.get('leaf-b')?.unread, true);
  assert.equal(byId.get('mid')?.unread, undefined, 'mid 自身无合格活动记录 → 不亮');
  assert.equal(byId.get('mid')?.unreadDescendantCount, 2, '直接父行收 2（两个未读后代，不是事件数）');
  assert.equal(byId.get('root')?.unreadDescendantCount, 2, '多层折叠：祖父行同样一眼可见');
  assert.equal(byId.get('calm')?.unreadDescendantCount, undefined);
});

test('聚合沿 parentSession 原谱系，与呈现段无关：置顶段/草稿块的父行同样收计数；祖先缺席截断', () => {
  const rows = [
    badgeRow('pin-parent', { pinned: true, createdAt: 9 }),
    badgeRow('pin-kid', { parentSession: 'pin-parent', createdAt: 2 }),
    badgeRow('orphan-kid', { parentSession: 'missing', createdAt: 1 }),
    badgeRow('plain-root', { createdAt: 5 }),
  ];
  const out = applySessionListBadges(rows, {
    activitySeq: new Map([['pin-kid', 4], ['orphan-kid', 4]]),
    lastSeenSeq: { 'pin-parent': 0, 'plain-root': 0, 'pin-kid': 0, 'orphan-kid': 0 },
  });
  const byId = new Map(out.map((r) => [r.sessionId, r]));
  assert.equal(byId.get('pin-kid')?.unread, true);
  assert.equal(byId.get('pin-parent')?.unreadDescendantCount, 1, '被提升进置顶段的父行仍按血缘收计数');
  assert.equal(byId.get('orphan-kid')?.unread, true, '父缺席的孤儿自身照常点亮');
  assert.equal(
    byId.get('plain-root')?.unreadDescendantCount,
    undefined,
    '祖先缺席截断游走（缺席行的 parentSession 不可知，不越级瞎算）',
  );
});

test('血缘成环不挂死：环上行当根、不产生计数', () => {
  const rows = [
    badgeRow('a', { parentSession: 'b' }),
    badgeRow('b', { parentSession: 'a' }),
    badgeRow('c', { parentSession: 'c', unread: true }),
  ];
  const out = applySessionListBadges(rows, {
    activitySeq: new Map([['a', 3], ['c', 3]]),
    lastSeenSeq: { a: 0, b: 0, c: 0 },
  });
  const byId = new Map(out.map((r) => [r.sessionId, r]));
  assert.equal(byId.get('a')?.unread, true);
  assert.equal(byId.get('c')?.unreadDescendantCount, undefined, '自指环不产出计数');
});


test('batcher 窗口携带合格活动 seq 标签；投递失败时标签随批次一并重排队', async () => {
  const seen: { batch: PresentationEvent[]; activity: readonly number[] }[] = [];
  const mk = (seq: number, kind: string): PresentationEvent => ({ seq, kind, payload: null });
  let failedOnce = false;
  const batcher = new EventBatcher((batch, activity) => {
    if (!failedOnce && batch.length === 3) {
      failedOnce = true;
      throw new Error('transport down');
    }
    seen.push({ batch, activity });
  }, 5, silentLogger);
  batcher.push(mk(1, 'user_message'), 1);
  batcher.push(mk(2, 'system_message')); // 不合格：无标签
  batcher.push(mk(3, 'tool_result'), 3);
  await waitFor(() => seen.length === 1);
  assert.equal(seen.length, 1, '第一批投递失败后重试投递成功');
  assert.deepEqual(seen[0]!.activity, [1, 3], '窗口只带合格活动的 seq（顺序无关，取 max）');
  assert.equal(seen[0]!.batch.length, 3, '整批重投（durable 事件不丢）');
  batcher.push(mk(4, 'assistant_message'), 4);
  await waitFor(() => seen.length === 2);
  assert.deepEqual(seen[1]!.activity, [4]);
});

function seenHarness(options: { archived?: string[] } = {}) {
  const seenWrites: [string, number][] = [];
  const state = {
    disposed: false,
    configStore: {
      writeSessionSeen: async (id: string, seq: number) => {
        seenWrites.push([id, seq]);
        return true;
      },
    },
    transitionCoordinator: { generation: 7 },
  } as unknown as RuntimeState;
  adoptLegacyWindow(state);
  const ctx = {
    get: (service: string) => {
      if (service === 'workspaceRegistry') {
        return { archivedSessionIds: options.archived ?? [], pinnedSessionIds: [] };
      }
      return undefined;
    },
  } as unknown as Context;
  return { state, ctx, seenWrites };
}

test('水位只在成功投递后前进：delivered+max 写、skipped/无合格活动/过期代际一律不写', async () => {
  const h = seenHarness();
  const receipt = (
    status: 'delivered' | 'skipped',
    extra: { maxActivitySeq?: number; generation?: number } = {},
  ): SurfaceDeliveryReceipt =>
    ({ sessionId: 's1', generation: 7, mode: 'live', ...extra, status }) as SurfaceDeliveryReceipt;
  recordSessionSeen(h.ctx, h.state, silentLogger, receipt('delivered', { maxActivitySeq: 12 }));
  await new Promise((resolve) => setImmediate(resolve));
  assert.deepEqual(h.seenWrites, [['s1', 12]], 'delivered → 按该批合格活动最大 seq 推进');

  recordSessionSeen(h.ctx, h.state, silentLogger, receipt('skipped'));
  recordSessionSeen(h.ctx, h.state, silentLogger, { status: 'delivered', sessionId: 's1', generation: 7, mode: 'live' });
  recordSessionSeen(h.ctx, h.state, silentLogger, { status: 'delivered', sessionId: 's1', generation: 6, mode: 'live', maxActivitySeq: 13 });
  await new Promise((resolve) => setImmediate(resolve));
  assert.deepEqual(h.seenWrites, [['s1', 12]], 'skipped（native 缺失）/ 无合格活动 / 过期代际 → 水位不动');
});

test('归档会话不推进水位（N §3：归档行不参与未读）；写失败 fail-open 不抛', async () => {
  const h = seenHarness({ archived: ['s-arc'] });
  recordSessionSeen(h.ctx, h.state, silentLogger, {
    status: 'delivered', sessionId: 's-arc', generation: 7, mode: 'live', maxActivitySeq: 5,
  });
  recordSessionSeen(h.ctx, h.state, silentLogger, {
    status: 'delivered', sessionId: 's-live', generation: 7, mode: 'replay', maxActivitySeq: 0,
  });
  await new Promise((resolve) => setImmediate(resolve));
  assert.deepEqual(h.seenWrites, [['s-live', 0]], '归档会话不写；seq 0 是合法水位');
});


const header = (
  id: string,
  createdAt: number,
  options: { parentSession?: string } = {},
): SessionHeader => ({
  version: SESSION_FORMAT_VERSION,
  id: SessionId(id),
  createdAt,
  isSeeded: false,
  cwd: '/w',
  parentSession: options.parentSession === undefined ? undefined : SessionId(options.parentSession),
});

interface BadgeHarnessOptions {
  liveSessions?: { id: string; createdAt: number; events: unknown[] }[];
  persisted?: { id: string; createdAt: number; parentSession?: string }[];
  readEvents?: Record<string, unknown[]>;
  readFailures?: string[];
  /** 当前会话 id（`state.session.id`）：候选集与状态的「自己在哪」判据。 */
  currentSessionId?: string;
  archived?: string[];
  pinned?: string[];
  prefs?: Record<string, { lastOpenedAt?: number; lastSeenSeq?: number }>;
  activity?: (sessionId: string) => unknown[] | Promise<unknown[]>;
  /** 活会话表 + 按会话待确认表种子（pendingConfirmationsOf 读源）。 */
  pending?: {
    sessionId: string;
    approvals?: string[];
    questions?: string[];
    /** 反例钉：自拼信号（Agent.status）不许进入 running 计算。 */
    agentStatus?: string;
  }[];
  /** 反例钉：jobs 枚举不许进入 running 计算。 */
  jobs?: { status?: string }[];
}

function badgeIntegrationHarness(options: BadgeHarnessOptions = {}) {
  const seenWrites: [string, number][] = [];
  const activityQueries: string[] = [];
  const ctx = {
    get: (service: string) => {
      if (service === 'sessions') {
        return {
          list: () =>
            (options.liveSessions ?? []).map((live) => ({
              header: header(live.id, live.createdAt),
              snapshotEvents: () => live.events,
            })),
        };
      }
      if (service === 'sessionPersistence') {
        return {
          list: async () =>
            (options.persisted ?? []).map((row) => ({
              header: header(row.id, row.createdAt, { parentSession: row.parentSession }),
              revision: 'r',
            })),
        };
      }
      if (service === 'sessionProjections') return pickerProjections;
      if (service === 'sessionQuery') {
        return {
          observeSession: async (id: string) => {
            if (options.readFailures?.includes(id)) throw new Error('torn log');
            return pickerObservation(options.readEvents?.[id] ?? [], id === 'draft-row');
          },
        };
      }
      if (service === 'workspaceRegistry') {
        return { archivedSessionIds: options.archived ?? [], pinnedSessionIds: options.pinned ?? [] };
      }
      if (service === 'jobs' && options.jobs !== undefined) {
        return { list: () => options.jobs };
      }
      return undefined;
    },
    waterfall: options.activity === undefined
      ? undefined
      : (name: string, request: { sessionId: string }, next: () => Promise<unknown[]>) => {
          assert.equal(name, 'workspace/session-activity', '官方家族事件名（R2 B1：kind 不是事件名）');
          activityQueries.push(request.sessionId);
          return Promise.resolve(options.activity!(request.sessionId));
        },
  } as unknown as Context;
  const state = {
    resumePickerRevision: 0,
    resumePickerFrameRevision: 0,
    resumePickerWatch: null,
    sessionCatalog: isolatedCatalog(),
    session:
      options.currentSessionId === undefined
        ? undefined
        : { id: options.currentSessionId },
    configStore: {
      readSessionList: () => options.prefs,
      writeSessionSeenBatch: async (initial: ReadonlyMap<string, number>) => {
        seenWrites.push(...initial);
        return true;
      },
    },
    // 按会话待确认表的 活会话表种子（pendingConfirmationsOf 的
    // 唯一读源；桥账挂在条目上，不建第二份状态）。
    ...(options.pending === undefined
      ? {}
      : {
          liveSessions: new Map(
            options.pending.map((p) => [
              p.sessionId,
              bindTestWindow({} as RuntimeState, {
                sessionId: p.sessionId,
                ...(p.agentStatus === undefined
                  ? {}
                  : { handle: { agent: { status: p.agentStatus } } }),
                ...(p.approvals === undefined
                  ? {}
                  : { approvalAnswerer: { pendingKeys: () => p.approvals } }),
                ...(p.questions === undefined
                  ? {}
                  : { questionBridge: { pendingRequestIds: () => p.questions } }),
              }),
            ]),
          ),
        }),
  } as unknown as RuntimeState;
  adoptLegacyWindow(state);
  return { ctx, state, seenWrites, activityQueries };
}

const payloadRowsOf = (event_: { payload: unknown }): PickerSession[] =>
  (event_.payload as { sessions: PickerSession[] }).sessions;

test('当前会话就是列表里的一行：running 挂在那一行，自身不点未读（2026-11-05 用户改定）', async () => {
  // 用户纠正：页头单独一行「当前：…▶」太难找。当前会话现在直接出现在
  // 原列表（位置/层级/搜索/滚动与别的行同权），运行状态由该行自己的 `running`
  // 承载 —— 载荷不再有 currentRunning / breadcrumb 旁路。
  const h = badgeIntegrationHarness({
    persisted: [
      { id: 'current', createdAt: 300 },
      { id: 'other', createdAt: 200 },
    ],
    readEvents: {
      current: [event(0, 'user/message', { source: { kind: 'user' } })],
      other: [event(0, 'user/message', { source: { kind: 'user' } })],
    },
    // 当前会话的活动 seq 0 > 游标 -1：若不抑制，当前行会被点亮成「未看的新活动」。
    prefs: { current: { lastSeenSeq: -1 } },
    currentSessionId: 'current',
    activity: (sessionId) =>
      sessionId === 'current'
        ? [{ kind: 'turn', items: [{ id: 't1' }] }]
        : [],
  });
  const payload = (await buildResumePickerControlEvent(h.ctx, h.state)).payload as unknown as {
    sessions: PickerSession[];
    currentRunning?: boolean;
    breadcrumb?: unknown;
  };
  const current = payload.sessions.find((row) => row.sessionId === 'current');
  assert.ok(current !== undefined, '当前会话必须是列表里的一行（不再被候选剔除）');
  assert.equal(current?.running, true, '运行状态挂在该行自己的 running 上');
  assert.equal(current?.unread, undefined, '当前行自身不点未读（你正在看它）');
  assert.deepEqual(
    [...h.activityQueries].sort(),
    ['current', 'other'],
    '运行状态用同一份宿主动态家族取数（零新增状态源）',
  );
  assert.equal(payload.currentRunning, undefined, '页头运行徽标旁路已移除');
  assert.equal(payload.breadcrumb, undefined, '页头血缘行已移除（树/行内已表达）');

  // 无活动 → 该行不伪造 running（字段缺省，不写 false）。
  const idle = badgeIntegrationHarness({
    persisted: [{ id: 'current', createdAt: 300 }, { id: 'other', createdAt: 200 }],
    readEvents: {
      current: [event(0, 'user/message', { source: { kind: 'user' } })],
      other: [event(0, 'user/message', { source: { kind: 'user' } })],
    },
    currentSessionId: 'current',
    activity: () => [],
  });
  const idlePayload = (await buildResumePickerControlEvent(idle.ctx, idle.state))
    .payload as unknown as { sessions: PickerSession[] };
  assert.equal(
    idlePayload.sessions.find((row) => row.sessionId === 'current')?.running,
    undefined,
    '空闲当前行不写 running',
  );
});

test('载荷集成：unread/聚合徽标进 payload；折叠后代的未读在祖先行一眼可见', async () => {
  const h = badgeIntegrationHarness({
    persisted: [
      { id: 'root', createdAt: 100 },
      { id: 'mid', createdAt: 90, parentSession: 'root' },
      { id: 'leaf', createdAt: 80, parentSession: 'mid' },
    ],
    readEvents: {
      root: [event(0, 'user/message', { source: { kind: 'user' } })],
      mid: [event(1, 'tool/result')],
      leaf: [event(2, 'assistant/message')],
    },
    prefs: { root: { lastSeenSeq: 0 }, mid: { lastSeenSeq: 1 }, leaf: { lastSeenSeq: 1 } },
  });
  const rows = payloadRowsOf(await buildResumePickerControlEvent(h.ctx, h.state));
  const byId = new Map(rows.map((r) => [r.sessionId, r]));
  assert.equal(byId.get('leaf')?.unread, true, 'leaf: activity 2 > 游标 1');
  assert.equal(byId.get('mid')?.unread, undefined, 'mid 游标已到 1（自身 tool/result seq 1 已看）');
  assert.equal(byId.get('mid')?.unreadDescendantCount, 1);
  assert.equal(byId.get('root')?.unreadDescendantCount, 1, '多层折叠聚合到根');
  assert.ok(rows.every((row) => row.waiting === undefined), '无待确认挂起 → waiting 缺席（不伪造计算）');
});

test('首次游标：第一次列入的会话落 baseline = 当时 activitySeq（无合格活动 = -1）；读失败与归档行不落', async () => {
  const h = badgeIntegrationHarness({
    persisted: [
      { id: 'fresh', createdAt: 100 },
      { id: 'empty', createdAt: 90 },
      { id: 'torn', createdAt: 80 },
      { id: 'arc', createdAt: 70 },
    ],
    readEvents: {
      fresh: [event(5, 'assistant/message')],
      empty: [event(0, 'turn/start'), event(1, 'turn/end')],
    },
    readFailures: ['torn'],
    archived: ['arc'],
  });
  await buildResumePickerControlEvent(h.ctx, h.state);
  await new Promise((resolve) => setImmediate(resolve));
  assert.deepEqual(
    h.seenWrites.sort((a, b) => a[0].localeCompare(b[0])),
    [
      ['empty', -1],
      ['fresh', 5],
    ],
    'baseline：fresh=5、无合格活动完整读卷=-1（哨兵）；torn 读失败不建立猜测水位；归档行不参与未读',
  );
});

test('已读会话不再重复落 baseline；水位由投递链推进（本载荷只读不写已游标行）', async () => {
  const h = badgeIntegrationHarness({
    persisted: [{ id: 'seen', createdAt: 100 }],
    readEvents: { seen: [event(3, 'assistant/message')] },
    prefs: { seen: { lastSeenSeq: 2 } },
  });
  await buildResumePickerControlEvent(h.ctx, h.state);
  await new Promise((resolve) => setImmediate(resolve));
  assert.deepEqual(h.seenWrites, [], '已有游标的行不重写（游标由投递链推进，不由列表面写）');
  const rows = payloadRowsOf(await buildResumePickerControlEvent(h.ctx, h.state));
  assert.equal(rows[0]?.unread, true, 'activity 3 > 游标 2 → 未读点亮');
});

test('运行徽标来自宿主 activity 家族：合并结果非空 = running:true；查询失败/seam 缺失 → 字段缺席（不伪造 false）', async () => {
  const h = badgeIntegrationHarness({
    persisted: [
      { id: 'turning', createdAt: 100 },
      { id: 'idle', createdAt: 90 },
      { id: 'broken', createdAt: 80 },
      { id: 'draft-row', createdAt: 70 },
    ],
    readEvents: {
      turning: [event(1, 'assistant/message')],
      idle: [event(1, 'assistant/message')],
      broken: [event(1, 'assistant/message')],
    },
    activity: (sessionId) => {
      if (sessionId === 'turning') return [{ kind: 'turn' }];
      if (sessionId === 'draft-row') return [{ kind: 'job' }];
      if (sessionId === 'broken') throw new Error('registry not initialized');
      return [];
    },
  });
  const rows = payloadRowsOf(await buildResumePickerControlEvent(h.ctx, h.state));
  await new Promise((resolve) => setImmediate(resolve));
  const byId = new Map(rows.map((r) => [r.sessionId, r]));
  assert.equal(byId.get('turning')?.running, true);
  assert.equal(byId.get('idle')?.running, undefined, '空结果 ≠ false：字段缺席（fail-open 不伪造）');
  assert.equal(byId.get('broken')?.running, undefined, '查询抛错 → 缺席');
  assert.equal(byId.get('draft-row')?.draft, true);
  assert.equal(byId.get('draft-row')?.running, true, '草稿也能有独立后台活动');

  const noSeam = badgeIntegrationHarness({
    persisted: [{ id: 'x', createdAt: 1 }],
  });
  const bareRows = payloadRowsOf(await buildResumePickerControlEvent(noSeam.ctx, noSeam.state));
  assert.ok(bareRows.every((row) => row.running === undefined), 'seam 缺失 → 全部缺席（绝不填 false 冒充已计算）');
});

test('批 5 S5b waiting 徽标：S4 按会话待确认表非空 = waiting:true；无挂起/无表缺席', async () => {
  const h = badgeIntegrationHarness({
    persisted: [
      { id: 'pending-both', createdAt: 100 },
      { id: 'pending-q', createdAt: 90 },
      { id: 'calm', createdAt: 80 },
    ],
    readEvents: {
      'pending-both': [event(1, 'assistant/message')],
      'pending-q': [event(1, 'assistant/message')],
      calm: [event(1, 'assistant/message')],
    },
    // 活会话表 + 桥账：挂起审批/提问非空的会话 = waiting。
    pending: [
      { sessionId: 'pending-both', approvals: ['k1'], questions: ['req-1'] },
      { sessionId: 'pending-q', questions: ['req-2'] },
    ],
  });
  const rows = payloadRowsOf(await buildResumePickerControlEvent(h.ctx, h.state));
  const byId = new Map(rows.map((r) => [r.sessionId, r]));
  assert.equal(byId.get('pending-both')?.waiting, true, '挂起审批+提问 → waiting');
  assert.equal(byId.get('pending-q')?.waiting, true, '仅挂起提问 → waiting');
  assert.equal(byId.get('calm')?.waiting, undefined, '无挂起 → 缺席（不伪造 false）');
  assert.equal(byId.get('pending-both')?.running, undefined, 'waiting 与 running 互不伪造（waterfall 全空）');

  // 活会话表无登记（旧夹具/降级组合）→ waiting 全缺席，不抛错。
  const bare = badgeIntegrationHarness({
    persisted: [{ id: 'p', createdAt: 1 }],
    readEvents: { p: [event(1, 'assistant/message')] },
  });
  const bareRows = payloadRowsOf(await buildResumePickerControlEvent(bare.ctx, bare.state));
  assert.ok(bareRows.every((row) => row.waiting === undefined), '无 G2 表 → waiting 缺席');
});

test('C7 反例钉：running 只认宿主 activity 瀑布 —— Agent.status 与 jobs 枚举都不进入计算', async () => {
  const h = badgeIntegrationHarness({
    persisted: [
      { id: 'self-spun', createdAt: 100 },
      { id: 'waterfall', createdAt: 90 },
    ],
    readEvents: {
      'self-spun': [event(1, 'assistant/message')],
      waterfall: [event(1, 'assistant/message')],
    },
    // 自拼信号全在喊「在跑」： 表内句柄 status=running + jobs 枚举运行中。
    pending: [{ sessionId: 'self-spun', agentStatus: 'running', approvals: ['k1'] }],
    jobs: [{ status: 'running' }, { status: 'running' }],
    // 宿主第一方瀑布说了算：self-spun 空 → 不在跑；waterfall 非空 → 在跑。
    activity: (sessionId) => (sessionId === 'waterfall' ? [{ kind: 'turn' }] : []),
  });
  const rows = payloadRowsOf(await buildResumePickerControlEvent(h.ctx, h.state));
  const byId = new Map(rows.map((r) => [r.sessionId, r]));
  assert.equal(byId.get('self-spun')?.running, undefined, 'Agent.status/jobs 不进入计算（C7 裁决）');
  assert.equal(byId.get('waterfall')?.running, true, '瀑布非空 = 在跑');
  assert.equal(byId.get('self-spun')?.waiting, true, 'waiting 判据独立（S4 待确认表）');
});

test('批 5 S5b AC2b 同值：状态行提示（liveSessionsStatusOf）与列表载荷行同值 —— 一个计算、两个消费者', async () => {
  const h = badgeIntegrationHarness({
    persisted: [
      { id: 'both', createdAt: 100 },
      { id: 'runonly', createdAt: 95 },
      { id: 'calm', createdAt: 90 },
    ],
    readEvents: {
      both: [event(1, 'assistant/message')],
      runonly: [event(1, 'assistant/message')],
      calm: [event(1, 'assistant/message')],
    },
    pending: [{ sessionId: 'both', approvals: ['k1'] }],
    activity: (sessionId) => (sessionId === 'both' || sessionId === 'runonly' ? [{ kind: 'turn' }] : []),
  });
  const rows = payloadRowsOf(await buildResumePickerControlEvent(h.ctx, h.state));
  const hint = await liveSessionsStatusOf(h.ctx, h.state, rows.map((r) => r.sessionId));
  const hintById = new Map(hint.map((s) => [s.sessionId, s]));
  assert.equal(hintById.get('both')?.running, true);
  assert.equal(hintById.get('both')?.waiting, true);
  assert.equal(hintById.get('runonly')?.running, true);
  assert.equal(hintById.get('runonly')?.waiting, undefined, '只跑不待：waiting 缺席');
  assert.equal(hintById.get('calm')?.running, undefined);
  assert.equal(hintById.get('calm')?.waiting, undefined);
  // 逐行同值断言：两个消费出口对同一输入永远给出同一布尔（分叉即红）。
  for (const row of rows) {
    assert.equal(hintById.get(row.sessionId)?.running === true, row.running === true, `running 同值 (${row.sessionId})`);
    assert.equal(hintById.get(row.sessionId)?.waiting === true, row.waiting === true, `waiting 同值 (${row.sessionId})`);
  }
});

test('live 会话的未读与 baseline 同样成立（listLive 搭车折叠，零额外 IO）', async () => {
  const h = badgeIntegrationHarness({
    liveSessions: [
      { id: 'live-a', createdAt: 100, events: [event(7, 'assistant/message')] },
      { id: 'live-b', createdAt: 90, events: [] },
    ],
    prefs: { 'live-a': { lastSeenSeq: 7 } },
  });
  const rows = payloadRowsOf(await buildResumePickerControlEvent(h.ctx, h.state));
  const byId = new Map(rows.map((r) => [r.sessionId, r]));
  assert.equal(byId.get('live-a')?.unread, undefined, '游标已到 7 → 不亮');
  await new Promise((resolve) => setImmediate(resolve));
  assert.deepEqual(
    h.seenWrites.sort((a, b) => a[0].localeCompare(b[0])),
    [['live-b', -1]],
    'live 空卷同样落 -1 baseline',
  );
});
