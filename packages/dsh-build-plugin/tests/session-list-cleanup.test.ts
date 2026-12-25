/**
 * 会话列表元数据近似清理的定向测试。
 *
 * 合同：`docs/Reference/sessions.md` §5 清理条与待定
 *
 * 覆盖三条最容易被实现写坏的边界：
 * 1. **失败不删**：列表同步不完整（`persistence.list()` 抛错/读面缺席）、
 *    pin 或 archive 读面不可用时绝不触发清理；清理自身读失败也不写。
 * 2. **时间边界**：未置顶 ≥30 天、置顶 ≥90 天才删（`>=` 发生在边界当刻）；
 *    「余量一天」保留。
 * 3. **在场/归档/从未打开**：完整同步里仍出现的 id 无论多旧都不删；归档不参与；
 *    只有 `lastSeenSeq` 的条目没有时间证据，近似口径下永不删除。
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

import { SESSION_FORMAT_VERSION, SessionId } from '@deepseek-ai/dsh-session';
import type { Context } from '@deepseek-ai/cordis';
import type { SessionHeader } from '@deepseek-ai/dsh-session';
import {
  SESSION_LIST_PINNED_RETENTION_MS,
  SESSION_LIST_UNPINNED_RETENTION_MS,
  planSessionListPrune,
} from '../src/config/user-settings.js';
import type { SessionListPruneOptions, SessionListState } from '../src/config/user-settings.js';
import { gatherPickerSnapshot } from '../src/session-picker.js';
import { buildResumePickerControlEvent } from '../src/runtime/session-startup.js';
import { SessionCatalog } from '../src/runtime/session-catalog.js';
import type { RuntimeState } from '../src/runtime/state.js';
import { adoptLegacyWindow, bindTestWindow, windowOf } from './helpers/window.js';

/** Isolated catalog cache: tests never touch the real user cache path. */
const catalogTempDir = mkdtempSync(join(tmpdir(), 'dsh-build-catalog-'));
let catalogSeq = 0;
process.once('exit', () => rmSync(catalogTempDir, { recursive: true, force: true }));
const isolatedCatalog = (): SessionCatalog => new SessionCatalog({
  cacheFile: join(catalogTempDir, `resume-summary-v3-${catalogSeq++}.json`),
});

const DAY_MS = 24 * 60 * 60 * 1000;
/** Fixed clock: the policy is pure, so no test needs the wall clock. */
const NOW = Date.UTC(2026, 9, 31, 12, 0, 0);

const header = (
  id: string,
  createdAt: number,
  options: { parentSession?: string; origin?: 'subagent' } = {},
): SessionHeader => ({
  version: SESSION_FORMAT_VERSION,
  id: SessionId(id),
  createdAt,
  isSeeded: false,
  parentSession: options.parentSession === undefined ? undefined : SessionId(options.parentSession),
  origin: options.origin,
});

function plan(entries: SessionListState, overrides: Partial<SessionListPruneOptions> = {}): string[] {
  return planSessionListPrune(entries, {
    presentSessionIds: new Set<string>(),
    pinnedSessionIds: new Set<string>(),
    now: NOW,
    ...overrides,
  });
}

test('近似清理：30/90 天边界按 >= 删除；在场、归档、从未打开与窗口内的条目全部保留', () => {
  const entries: SessionListState = {
    'stale-unpinned': { lastOpenedAt: NOW - 31 * DAY_MS },
    'fresh-unpinned': { lastOpenedAt: NOW - 29 * DAY_MS },
    // exactly 30 days: 合同写「连续缺席 ≥30 天」，边界当刻即可删。
    'boundary-unpinned': { lastOpenedAt: NOW - 30 * DAY_MS },
    'stale-but-present': { lastOpenedAt: NOW - 400 * DAY_MS },
    'stale-pinned': { lastOpenedAt: NOW - 90 * DAY_MS },
    'fresh-pinned': { lastOpenedAt: NOW - 89 * DAY_MS },
    'stale-archived': { lastOpenedAt: NOW - 400 * DAY_MS },
    // cursor-only entry (first-listed baseline): no time evidence at all.
    'never-opened': { lastSeenSeq: 3 },
    // A present-but-reserved precise anchor delays the approximate delete.
    'recent-missing-anchor': { lastOpenedAt: NOW - 200 * DAY_MS, missingSince: NOW - 2 * DAY_MS },
  };
  assert.deepEqual(
    plan(entries, {
      presentSessionIds: new Set(['stale-but-present']),
      pinnedSessionIds: new Set(['stale-pinned', 'fresh-pinned']),
      archivedSessionIds: new Set(['stale-archived']),
    }),
    ['stale-unpinned', 'boundary-unpinned', 'stale-pinned'],
    '只有「完整同步缺席 + 最新时间证据早于窗口 + 非归档」的条目进入删除计划',
  );
  assert.equal(SESSION_LIST_UNPINNED_RETENTION_MS, 30 * DAY_MS);
  assert.equal(SESSION_LIST_PINNED_RETENTION_MS, 90 * DAY_MS);
});

test('近似清理：仅有 lastSeenSeq 的「从未打开」条目永不删除（无时间证据 = 证据不足）', () => {
  const entries: SessionListState = {
    'cursor-only': { lastSeenSeq: 0 },
    'cursor-only-old-baseline': { lastSeenSeq: 999 },
    // A time evidence is what makes an entry eligible; the cursor alone is not.
    'opened-once': { lastOpenedAt: NOW - 400 * DAY_MS, lastSeenSeq: 999 },
  };
  assert.deepEqual(
    plan(entries, { pinnedSessionIds: new Set(['cursor-only-old-baseline']) }),
    ['opened-once'],
    '没有 lastOpenedAt/missingSince 的条目即使置顶且游标很旧也保留；有打开时间的才进入近似窗口',
  );
});

test('近似清理：空输入/空在场集/非法时钟都不会误伤，且不修改入参', () => {
  const entries: SessionListState = { stale: { lastOpenedAt: NOW - 100 * DAY_MS } };
  assert.deepEqual(plan({}), []);
  // 空在场集在**完整**同步里是合法输入（真空库）；完整性门在调用方，不在这里。
  assert.deepEqual(plan(entries), ['stale']);
  assert.deepEqual(plan(entries, { now: Number.NaN }), []);
  assert.deepEqual(plan(entries, { now: -1 }), []);
  assert.deepEqual(entries, { stale: { lastOpenedAt: NOW - 100 * DAY_MS } }, '纯函数不改入参');
});

test('gatherPickerSnapshot：persistence.list 抛错 → complete=false（该同步绝不能当「消失」用）', async () => {
  const gathered = await gatherPickerSnapshot({
    listPersisted: async () => {
      throw new Error('persistence unavailable');
    },
    listLive: () => [{ header: header('live', 1), summarize: () => ({ blank: true }) }],
  });
  assert.equal(gathered.complete, false);
  assert.deepEqual([...gathered.sessionIds], ['live'], '只会看到 live 行，缺失的持久化行不在场集里');
  assert.deepEqual(gathered.sessions.map((row) => row.sessionId), ['live']);
});

test('gatherPickerSnapshot：成功同步 → complete=true；一次性子代理只进在场 id 集、不进候选', async () => {
  const gathered = await gatherPickerSnapshot({
    listPersisted: async () => [
      { header: header('parent', 100), revision: 'r1' },
      { header: header('child', 90, { parentSession: 'parent' }), revision: 'r2' },
      { header: header('subagent', 95, { parentSession: 'parent', origin: 'subagent' }), revision: 'r3' },
    ],
    listLive: () => [],
  });
  assert.equal(gathered.complete, true);
  assert.deepEqual(
    [...gathered.sessionIds].sort(),
    ['child', 'parent', 'subagent'],
    '在场 id 集是原始头部集合：子代理的元数据也不能被当缺席删掉',
  );
  assert.deepEqual(
    gathered.sessions.map((row) => row.sessionId).sort(),
    ['child', 'parent'],
    '候选仍排除一次性子代理（N §2 / 验收 7）',
  );
});

test('gatherPickerSnapshot：列表里有无法解包的记录 → complete=false（无法证明该会话缺席）', async () => {
  const gathered = await gatherPickerSnapshot({
    listPersisted: async () => [
      { header: header('kept', 100), revision: 'r1' },
      { revision: 'broken' } as never,
    ],
    listLive: () => [],
  });
  assert.equal(gathered.complete, false);
  assert.deepEqual([...gathered.sessionIds], ['kept'], '可解包的行仍照常呈现');
});

interface PruneCall {
  options: SessionListPruneOptions;
}

/** Minimal /resume frame harness: only the seams `buildResumePickerFrame` reads. */
function frameHarness(options: {
  persisted: () => Promise<readonly { header: SessionHeader; revision: string }[]>;
  live?: () => readonly { header: SessionHeader; snapshotEvents(): readonly never[] }[];
  pinned?: string[];
  archived?: string[];
  withPrune?: boolean;
  pruneResult?: Promise<readonly string[]>;
}): { ctx: Context; state: RuntimeState; calls: PruneCall[] } {
  const ctx = {
    get: (service: string) => {
      if (service === 'sessions') return { list: options.live ?? (() => []) };
      if (service === 'sessionPersistence') return { list: options.persisted };
      if (service === 'workspaceRegistry') {
        const registry: Record<string, unknown> = {};
        if (options.pinned !== undefined) registry.pinnedSessionIds = options.pinned;
        if (options.archived !== undefined) registry.archivedSessionIds = options.archived;
        return registry;
      }
      return undefined;
    },
  } as unknown as Context;
  const calls: PruneCall[] = [];
  const configStore: Record<string, unknown> = { readSessionList: () => ({}) };
  if (options.withPrune !== false) {
    configStore.pruneSessionList = (pruneOptions: SessionListPruneOptions) => {
      calls.push({ options: pruneOptions });
      return options.pruneResult ?? Promise.resolve([]);
    };
  }
  const state = {
    resumePickerRevision: 0,
    resumePickerFrameRevision: 0,
    resumePickerWatch: null,
    sessionCatalog: isolatedCatalog(),
    session: { id: 'session-current', header: { id: 'session-current' } },
    configStore,
  } as unknown as RuntimeState;
  adoptLegacyWindow(state);
  return { ctx, state, calls };
}

const settle = async (): Promise<void> => {
  await new Promise<void>((resolve) => setImmediate(resolve));
};

test('完整同步后触发清理：在场 id = 列表原始集合（含子代理），pin/归档集透传', async () => {
  const harness = frameHarness({
    persisted: async () => [
      { header: header('kept', 100), revision: 'r1' },
      { header: header('pinned', 90), revision: 'r2' },
      { header: header('archived', 80), revision: 'r3' },
      { header: header('sub', 70, { origin: 'subagent' }), revision: 'r4' },
    ],
    pinned: ['pinned'],
    archived: ['archived'],
  });
  await buildResumePickerControlEvent(harness.ctx, harness.state);
  await settle();
  assert.equal(harness.calls.length, 1, '一次打开只排一次清理');
  const { options } = harness.calls[0]!;
  assert.deepEqual([...options.presentSessionIds].sort(), ['archived', 'kept', 'pinned', 'sub']);
  assert.deepEqual([...options.pinnedSessionIds], ['pinned']);
  assert.deepEqual([...(options.archivedSessionIds ?? [])], ['archived']);
});

test('列表读取失败时绝不触发清理（失败不删：部分/失败同步不得当成缺席证据）', async () => {
  const harness = frameHarness({
    persisted: async () => {
      throw new Error('io');
    },
    live: () => [{ header: header('live', 1), snapshotEvents: () => [] }],
    pinned: [],
  });
  const event = await buildResumePickerControlEvent(harness.ctx, harness.state);
  await settle();
  assert.equal(event.kind, 'resume_picker', '面板本身照常打开（fail-open）');
  assert.deepEqual(harness.calls, [], '不完整同步不触发清理');
});

test('宿主 pin 读面不可用时绝不触发清理（90 天窗口无从判定，不能按 30 天误删）', async () => {
  const harness = frameHarness({
    persisted: async () => [{ header: header('kept', 100), revision: 'r1' }],
    archived: [],
    // pinned 缺席 = pin 读面不可用（archive 可用也不能补出 90 天窗口）
  });
  await buildResumePickerControlEvent(harness.ctx, harness.state);
  await settle();
  assert.deepEqual(harness.calls, []);
});

test('宿主归档读面不可用时绝不触发清理（无法核对缺席条目是否归档；删除不可逆）', async () => {
  const harness = frameHarness({
    persisted: async () => [{ header: header('kept', 100), revision: 'r1' }],
    pinned: [],
    // archived 缺席 = 归档读面不可用；即使归档行仍被 list() 列出，也不把
    // 这条实现事实当作删除前提（保守处理：本轮不清理）。
  });
  const event = await buildResumePickerControlEvent(harness.ctx, harness.state);
  await settle();
  assert.equal(event.kind, 'resume_picker', '面板照常打开');
  assert.deepEqual(harness.calls, [], '归档读面不可用时不进入清理');
});

test('清理抛错/拒绝不影响面板帧；配置层缺方法时静默跳过', async () => {
  const failing = frameHarness({
    persisted: async () => [{ header: header('kept', 100), revision: 'r1' }],
    pinned: [],
    archived: [],
    pruneResult: Promise.reject(new Error('settings write failed')),
  });
  const event = await buildResumePickerControlEvent(failing.ctx, failing.state);
  await settle();
  assert.equal(event.kind, 'resume_picker');
  assert.equal(failing.calls.length, 1, '调用过但拒绝被吞掉（fail-open）');

  const legacy = frameHarness({
    persisted: async () => [{ header: header('kept', 100), revision: 'r1' }],
    pinned: [],
    archived: [],
    withPrune: false,
  });
  const legacyEvent = await buildResumePickerControlEvent(legacy.ctx, legacy.state);
  assert.equal(legacyEvent.kind, 'resume_picker', '旧配置面没有 pruneSessionList 时不崩');
});
