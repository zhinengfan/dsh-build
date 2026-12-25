/**
 * `/resume` 会话列表载荷的 TS 侧：血缘森林、置顶段与排序。
 *
 * 合同：`/resume` 面板重设计（用户批准）。总次序：置顶段（宿主
 * pin 序，不重排）→ 其余全部行组成的一棵树（DFS 先序；兄弟按**子树内最新
 * 消息活动时间** `lastActivityTime` 降序 → 无消息回退 `createdAt` → id 兜底）。
 * 草稿与普通会话同一时间规则；归档行不单独成段（归档是 Rust 的本地视图
 * 滤镜）。`lastOpenedAt` 只供初始光标，绝不参与排序。载荷序 = 展示序；Rust
 * 在面板打开期间保持行序（后台活动不重排）。
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { mkdir, mkdtemp, realpath, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

import { SESSION_FORMAT_VERSION, SessionId } from '@deepseek-ai/dsh-session';
import type { Context } from '@deepseek-ai/cordis';
import type { SessionHeader } from '@deepseek-ai/dsh-session';
import {
  assembleSessionListRows,
  assembleSessionListRowsWithOrder,
  freezeSessionListOrder,
  foldPickerLog,
} from '../src/session-picker.js';
import { gatherRows, pickerObservation, pickerProjections } from './helpers/resume-picker.js';
import { buildResumePickerControlEvent } from '../src/runtime/session-startup.js';
import { SessionCatalog } from '../src/runtime/session-catalog.js';
import { sanitizedGitEnv } from '../src/runtime/repo-identity.js';
import type { RuntimeState } from '../src/runtime/state.js';
import type { PickerSession } from '../src/types.js';
import { adoptLegacyWindow, bindTestWindow, windowOf } from './helpers/window.js';

/** Isolated catalog cache: tests never touch the real user cache path. */
const catalogTempDir = mkdtempSync(join(tmpdir(), 'dsh-build-catalog-'));
let catalogSeq = 0;
process.once('exit', () => rmSync(catalogTempDir, { recursive: true, force: true }));
const isolatedCatalog = (): SessionCatalog => new SessionCatalog({
  cacheFile: join(catalogTempDir, `resume-summary-v3-${catalogSeq++}.json`),
});

const header = (
  id: string,
  createdAt: number,
  options: { cwd?: string; parentSession?: string; origin?: 'subagent' } = {},
): SessionHeader => ({
  version: SESSION_FORMAT_VERSION,
  id: SessionId(id),
  createdAt,
  isSeeded: false,
  cwd: options.cwd,
  parentSession: options.parentSession === undefined ? undefined : SessionId(options.parentSession),
  origin: options.origin,
});

const row = (sessionId: string, extra: Partial<PickerSession> = {}): PickerSession => ({
  sessionId,
  ...extra,
});

/**
 * 既有合同的结构不变量：任何时刻不出现「有缩进但上面没有父行」——
 * depth > 0 的行必须带 treeParentId，且该父行在载荷里先于它出现、深度恰减一。
 */
function assertNoDanglingIndent(rows: readonly PickerSession[]): void {
  const seen = new Map<string, number>();
  rows.forEach((r, index) => {
    if ((r.depth ?? 0) === 0) {
      assert.equal(r.treeParentId, undefined, `${r.sessionId}: 根行不带 treeParentId`);
    } else {
      const parentId = r.treeParentId;
      assert.equal(typeof parentId, 'string', `${r.sessionId}: 缩进行必须带 treeParentId`);
      const parentDepth = seen.get(parentId!);
      assert.notEqual(parentDepth, undefined, `${r.sessionId}: 父行 ${parentId} 必须先出现`);
      assert.equal(parentDepth, (r.depth ?? 0) - 1, `${r.sessionId}: 父行深度恰减一`);
    }
    seen.set(r.sessionId, r.depth ?? 0);
    assert.equal(index >= 0, true);
  });
}

test('血缘森林：DFS 先序展平，载荷序 = 展示序，depth/childCount/treeParentId 齐备', () => {
  const rows = assembleSessionListRows([
    row('root-b', { createdAt: 400 }),
    row('grand-a1a', { createdAt: 500, parentSession: 'child-a1' }),
    row('child-a2', { createdAt: 1000, parentSession: 'root-a' }),
    row('root-a', { createdAt: 3000 }),
    row('child-a1', { createdAt: 2000, parentSession: 'root-a' }),
  ]);
  assert.deepEqual(
    rows.map((r) => r.sessionId),
    ['root-a', 'child-a1', 'grand-a1a', 'child-a2', 'root-b'],
    '父行先于子行（先序），兄弟按 createdAt 降序',
  );
  const byId = new Map(rows.map((r) => [r.sessionId, r]));
  assert.equal(byId.get('root-a')?.depth, 0);
  assert.equal(byId.get('root-a')?.childCount, 2, '直接子行数（非全部后代）');
  assert.equal(byId.get('root-a')?.treeParentId, undefined, '树根省略呈现父 id');
  assert.equal(byId.get('child-a1')?.depth, 1);
  assert.equal(byId.get('child-a1')?.childCount, 1);
  assert.equal(byId.get('child-a1')?.treeParentId, 'root-a');
  assert.equal(byId.get('grand-a1a')?.depth, 2, '逻辑深度不封顶（封顶是 Rust 呈现面）');
  assert.equal(byId.get('grand-a1a')?.treeParentId, 'child-a1');
  assert.equal(byId.get('child-a2')?.childCount, 0);
  assertNoDanglingIndent(rows);
});

test('孤儿降级：父缺失/父在置顶段 → 该节点当根，血缘尾巴保留；归档/草稿父仍是树父（滤镜是 Rust 本地事）', () => {
  const rows = assembleSessionListRows(
    [
      row('child-of-gone', { createdAt: 400, parentSession: 'gone-parent', parentTitle: '丢失的父' }),
      row('arc-parent', { createdAt: 3000, archived: true }),
      row('child-of-arc', { createdAt: 2000, parentSession: 'arc-parent' }),
      row('pin-parent', { createdAt: 1500, pinned: true, parentSession: 'grand-of-pin' }),
      row('child-of-pin', { createdAt: 1400, parentSession: 'pin-parent' }),
      row('draft-parent', { createdAt: 1300, draft: true }),
      row('child-of-draft', { createdAt: 1200, parentSession: 'draft-parent' }),
    ],
    { pinnedSessionIdOrder: ['pin-parent'] },
  );
  const byId = new Map(rows.map((r) => [r.sessionId, r]));
  for (const id of ['child-of-gone', 'child-of-pin']) {
    const orphan = byId.get(id);
    assert.equal(orphan?.depth, 0, `${id}: 父行不在同一森林 → 当根`);
    assert.equal(orphan?.treeParentId, undefined, `${id}: 降根后不带呈现父 id`);
  }
  // 归档父行与草稿父行都在同一棵树里：它们与子行同样参与排序/编排，归档只是
  // Rust 的本地视图滤镜（父被滤镜藏起时由 Rust 把子行降根并保留父信息）。
  assert.equal(byId.get('child-of-arc')?.depth, 1, '归档父仍是树父（同一森林）');
  assert.equal(byId.get('child-of-arc')?.treeParentId, 'arc-parent');
  assert.equal(byId.get('child-of-draft')?.depth, 1, '草稿父仍是树父（同一森林）');
  assert.equal(byId.get('child-of-draft')?.treeParentId, 'draft-parent');
  assert.equal(
    byId.get('child-of-gone')?.parentSession,
    'gone-parent',
    '降根保留原谱系（行尾 ⎇ parent <id> 尾巴的数据仍在）',
  );
  assert.equal(byId.get('child-of-gone')?.parentTitle, '丢失的父');
  assertNoDanglingIndent(rows);
});

test('环防御：parentSession 成环的行当根展示，不悬挂、不丢行、不死循环', () => {
  const rows = assembleSessionListRows([
    row('c-a', { createdAt: 200, parentSession: 'c-b' }),
    row('c-b', { createdAt: 100, parentSession: 'c-a' }),
  ]);
  assert.deepEqual(
    rows.map((r) => r.sessionId),
    ['c-a', 'c-b'],
    '成环节点降根，行一个不少',
  );
  assert.equal(rows[0]?.depth, 0);
  assert.equal(rows[1]?.depth, 1);
  assert.equal(rows[1]?.treeParentId, 'c-a');
  assertNoDanglingIndent(rows);
});

test('置顶段：段内序 = 宿主 pin getter 原序（不重排），置顶行保留血缘尾巴数据', () => {
  // 宿主数组序 = 最近 pin 在前：pin-new 是最近置顶（即便它 createdAt 更老）。
  const rows = assembleSessionListRows(
    [
      row('pin-old', { createdAt: 5000, pinned: true }),
      row('pin-new', { createdAt: 100, pinned: true, parentSession: 'gone-root' }),
      row('plain', { createdAt: 3000 }),
    ],
    { pinnedSessionIdOrder: ['pin-new', 'pin-old'] },
  );
  assert.deepEqual(
    rows.map((r) => r.sessionId),
    ['pin-new', 'pin-old', 'plain'],
    '置顶段按宿主序（最近 pin 在前），不按 createdAt/recency 重排',
  );
  const byId = new Map(rows.map((r) => [r.sessionId, r]));
  assert.equal(byId.get('pin-new')?.pinned, true);
  assert.equal(byId.get('pin-new')?.depth, 0);
  assert.equal(byId.get('pin-new')?.treeParentId, undefined, '置顶段平铺：depth 0、无呈现父 id');
  assert.equal(
    byId.get('pin-new')?.parentSession,
    'gone-root',
    'depth>0 者行尾 ⎇ parent <id> 的数据保留在行上',
  );
  assertNoDanglingIndent(rows);
});

test('旧置顶草稿在置顶段保留标记', () => {
  const rows = assembleSessionListRows(
    [
      row('d-pin', { draft: true, pinned: true, lastActivityTime: 200, createdAt: 900 }),
      row('plain', { lastActivityTime: 500, createdAt: 100 }),
    ],
    { pinnedSessionIdOrder: ['d-pin'] },
  );
  assert.deepEqual(
    rows.map((r) => r.sessionId),
    ['d-pin', 'plain'],
  );
  assert.equal(rows[0]?.draft, true);
  assert.equal(rows[0]?.pinned, true);
});

test('子树消息活动降序 —— 祖先单调反例（父自身消息更旧，但子树里有新消息）', () => {
  const rows = assembleSessionListRows(
    [
      row('root-b', { createdAt: 999, lastActivityTime: 500 }),
      row('root-a', { createdAt: 1000, lastActivityTime: 300 }),
      row('child-a', { createdAt: 500, parentSession: 'root-a', lastActivityTime: 900 }),
    ],
    { lastOpenedAt: { 'root-a': 300, 'child-a': 900, 'root-b': 500 } },
  );
  assert.deepEqual(
    rows.map((r) => r.sessionId),
    ['root-a', 'child-a', 'root-b'],
    'A 子树最新消息 900 > B 的 500：A 整棵在前（按自身 300 比较会把父行沉到有新消息的子行之下）',
  );
  const byId = new Map(rows.map((r) => [r.sessionId, r]));
  assert.equal(byId.get('root-a')?.subtreeLastOpenedAt, 900, '父行带打开子树 max（只供初始光标）');
  assert.equal(byId.get('root-a')?.lastOpenedAt, 300, '行带自身打开时间');
  assert.equal(byId.get('child-a')?.subtreeLastOpenedAt, 900);
});

test('消息活动②③：无消息回退 createdAt；同值 id 字符串兜底；lastOpenedAt 不参与排序', () => {
  const rows = assembleSessionListRows([
    row('n1', { createdAt: 1000 }),
    row('n2', { createdAt: 2000 }),
    row('e-b', { createdAt: 1500 }),
    row('e-a', { createdAt: 1500 }),
    row('opened-500', { createdAt: 1, lastOpenedAt: 500 }),
    row('fresh-900', { createdAt: 900 }),
  ]);
  assert.deepEqual(
    rows.map((r) => r.sessionId),
    ['n2', 'e-a', 'e-b', 'n1', 'fresh-900', 'opened-500'],
    'key = lastActivityTime ?? createdAt：2000 → 1500(e-a) → 1500(e-b) → 1000 → 900 → 1；仅打开过的 opened-500 不因 lastOpenedAt 上浮（切换不重排）',
  );
});

test('总次序：置顶段（宿主 pin 序）→ 其余同一森林按消息活动；归档行不再单独成段', () => {
  const rows = assembleSessionListRows(
    [
      row('real-early', { createdAt: 100 }),
      row('arc-real', { createdAt: 300, archived: true }),
      row('d-early', { draft: true, createdAt: 50 }),
      row('pin-1', { pinned: true, createdAt: 900 }),
      row('real-late', { createdAt: 500 }),
      row('arc-draft', { draft: true, archived: true, lastEventTime: 60 }),
      row('d-late', { draft: true, lastEventTime: 700 }),
    ],
    { pinnedSessionIdOrder: ['pin-1'] },
  );
  assert.deepEqual(
    rows.map((r) => r.sessionId),
    ['pin-1', 'real-late', 'arc-real', 'real-early', 'd-early', 'arc-draft', 'd-late'],
    '手动置顶最前；其余按消息活动/createdAt 降序（归档行与草稿在同一时间轴上，未归档不是前置段）',
  );
  const byId = new Map(rows.map((r) => [r.sessionId, r]));
  // 分类标记齐备：Rust 的归档视图/未读/草稿滤镜只按标记稳定过滤（不重排）。
  assert.equal(byId.get('d-late')?.draft, true);
  assert.equal(byId.get('d-late')?.archived, undefined);
  assert.equal(byId.get('pin-1')?.pinned, true);
  assert.equal(byId.get('arc-draft')?.archived, true);
  assert.equal(byId.get('arc-draft')?.draft, true);
  assert.equal(byId.get('arc-draft')?.pinned, undefined, '归档行规范化为无 pin');
  assert.equal(byId.get('pin-1')?.depth, 0);
  assert.equal(byId.get('pin-1')?.childCount, 0);
  assertNoDanglingIndent(rows);
});

test('草稿与普通会话同一时间规则：消息活动优先，lastEventTime（任意日志事件）不参与排序', () => {
  const rows = assembleSessionListRows([
    row('d-old', { draft: true, createdAt: 100, lastEventTime: 9000 }),
    row('r-new', { createdAt: 300 }),
    row('d-late', { draft: true, lastActivityTime: 500, createdAt: 1 }),
  ]);
  assert.deepEqual(
    rows.map((r) => r.sessionId),
    ['d-late', 'r-new', 'd-old'],
    'd-late 的消息活动 500 最前；d-old 的 lastEventTime 9000 不得冒充消息活动把草稿顶上来',
  );
});

test('消息活动只认合格活动事件（与未读同一谓词），且按最高 seq 取而不是 max(time)', async () => {
  const sessions = await gatherRows({
    listLive: () => [
      {
        header: header('s1', 1000),
        summarize: () => foldPickerLog([
          // 最早的 eligible 事件 time 最大：按 max(time) 会误选它。
          { seq: 0, type: 'user/message', time: 1200 },
          { seq: 1, type: 'session/title', time: 900, data: { title: '标题' } },
          { seq: 2, type: 'assistant/message', time: 200 },
          { seq: 3, type: 'tool/call', time: 800 },
          { seq: 4, type: 'assistant/attempt', time: 700 },
          { seq: 5, type: 'command/run', time: 950 },
          { seq: 6, type: 'system/message', time: 300 },
          { seq: 7, type: 'user/message', time: 400, data: { source: { kind: 'plugin' } } },
          // 最高 seq 的 eligible 事件：tool/result 也是宿主 surface message。
          { seq: 8, type: 'tool/result', time: 250 },
        ], { blank: false }),
      },
    ],
  });
  assert.equal(
    sessions[0]?.lastActivityTime,
    250,
    '合格活动 = human user / assistant / tool/result，按最高 seq 取该事件 time',
  );
  assert.equal(
    sessions[0]?.lastEventTime,
    1200,
    'lastEventTime 仍是整卷最大（claim 键，不用于展示排序）',
  );
  assert.equal(sessions[0]?.title, '标题');
});

test('picker lineage uses direct, recorded sources and keeps historical header authority', async () => {
  const options = {
    listPersisted: async () => [
      header('parent', 20),
      { ...header('native-fork', 30), isSeeded: true },
      { ...header('external-fork', 40), isSeeded: true },
      { ...header('historic', 50, { parentSession: 'parent' }), isSeeded: true },
      header('subagent', 60, { parentSession: 'parent', origin: 'subagent' }),
    ],
    foldPersisted: async (id: string) => foldPickerLog([
      { seq: 0, type: 'session/title', time: 1, data: { title: id === 'parent' ? 'Same title' : 'Sibling' } },
    ]),
  };
  const startup = await gatherRows(options);
  assert.equal(startup.find((row) => row.sessionId === 'native-fork')?.parentSession, undefined);
  const rows = await gatherRows({
    ...options,
    forkSources: new Map([
      ['native-fork', 'parent'], ['historic', 'external-fork'], ['subagent', 'parent'],
      ['external-fork', 'external-fork'],
    ]),
  });
  const byId = new Map(rows.map((row) => [row.sessionId, row]));
  assert.equal(byId.get('native-fork')?.parentSession, 'parent');
  assert.equal(byId.get('native-fork')?.parentTitle, 'Same title');
  assert.equal(byId.get('historic')?.parentSession, 'parent');
  assert.equal(byId.get('external-fork')?.parentSession, undefined);
  assert.equal(byId.has('subagent'), false);
});

test('fork 的活动只看自有尾部，草稿取宿主整卷结论', async () => {
  const events = [
    { seq: 0, type: 'assistant/message', time: 100 },
    { seq: 1, type: 'user/message', time: 200 },
    { seq: 2, type: 'user/message', time: 300 },
  ];
  const [inherited] = await gatherRows({
    listLive: () => [
      {
        header: header('fork-child', 5000),
        summarize: () => foldPickerLog(events, { inheritedEventCount: 2, blank: false }),
      },
    ],
  });
  assert.equal(
    inherited?.lastActivityTime,
    300,
    '只取自有尾部（seq >= inheritedEventCount）的活动',
  );
  assert.equal(inherited?.draft, false, '继承回合让子会话不再是草稿');

  const [fullyInherited] = await gatherRows({
    listLive: () => [
      {
        header: header('fork-child-2', 5000),
        summarize: () => foldPickerLog(events, { inheritedEventCount: 3, blank: false }),
      },
    ],
  });
  assert.equal(
    fullyInherited?.lastActivityTime,
    undefined,
    '还没有自己的活动 → 省略（排序回退 createdAt）',
  );
  assert.equal(fullyInherited?.lastEventTime, 300, 'claim 键仍是整卷最大');
});

test('打开元数据附加：lastOpenedAt/subtreeLastOpenedAt 落到平推行与树行；未知省略', () => {
  const rows = assembleSessionListRows(
    [
      row('pin', { pinned: true, createdAt: 100 }),
      row('root', { createdAt: 200, parentSession: undefined }),
      row('leaf', { createdAt: 300, parentSession: 'root' }),
      row('never', { createdAt: 400 }),
    ],
    {
      pinnedSessionIdOrder: ['pin'],
      lastOpenedAt: { pin: 10, root: 20, leaf: 30 },
    },
  );
  const byId = new Map(rows.map((r) => [r.sessionId, r]));
  assert.equal(byId.get('pin')?.lastOpenedAt, 10, '平推行也带自身打开时间（r 键与初始光标用）');
  assert.equal(byId.get('pin')?.subtreeLastOpenedAt, 10, '平推行的子树值 = 自身值');
  assert.equal(byId.get('root')?.lastOpenedAt, 20);
  assert.equal(byId.get('root')?.subtreeLastOpenedAt, 30, '子树 max 含后代');
  assert.equal(byId.get('leaf')?.lastOpenedAt, 30);
  assert.equal(byId.get('never')?.lastOpenedAt, undefined, '从未打开 → 字段省略（不伪造 0）');
  assert.equal(byId.get('never')?.subtreeLastOpenedAt, undefined);
});

test('置顶段去重：宿主 pin 序含重复 id 时按首现为准，不产出重复行（L16 F1）', () => {
  // 宿主合同下 pin 集无重复；这是敌意/未来宿主的防御缺口。
  const rows = assembleSessionListRows(
    [
      row('x', { createdAt: 100, pinned: true }),
      row('y', { createdAt: 200, pinned: true }),
      row('plain', { createdAt: 300 }),
    ],
    { pinnedSessionIdOrder: ['x', 'x', 'y'] },
  );
  assert.deepEqual(
    rows.map((r) => r.sessionId),
    ['x', 'y', 'plain'],
    '重复 pin id 只产出首现行；段内序仍是宿主序去重后的原样',
  );
  const ids = rows.map((r) => r.sessionId);
  assert.equal(new Set(ids).size, ids.length, '载荷 id 不重复');
});

test('负数 lastOpenedAt 按未打开处理：行不带该字段、按 createdAt 参与排序（openedAtOf 的 >= 0 守卫，L16 GAP-1）', () => {
  // neg 的 createdAt 更大：守卫在场时按未打开的 createdAt 降序仍居首；守卫
  // 一旦被删（负值参与排序），-5 会把它沉到 plain 之下且行上带上负字段。
  const rows = assembleSessionListRows(
    [row('neg', { createdAt: 900 }), row('plain', { createdAt: 100 })],
    { lastOpenedAt: { neg: -5 } },
  );
  assert.deepEqual(
    rows.map((r) => r.sessionId),
    ['neg', 'plain'],
    '负数打开时间 = 无值：neg 按 createdAt 900 参与排序，仍居首',
  );
  const byId = new Map(rows.map((r) => [r.sessionId, r]));
  assert.equal(byId.get('neg')?.lastOpenedAt, undefined, '负值被丢弃，行不带 lastOpenedAt');
  assert.equal(byId.get('neg')?.subtreeLastOpenedAt, undefined, '负值不进子树 max');
});

test('一次性子代理不入候选集（不入树）：header origin=subagent 在候选生成前排除', async () => {
  const sessions = await gatherRows({
    listPersisted: async () => [
      { header: header('session-parent', 1000) },
      { header: header('session-child', 900, { parentSession: 'session-parent' }) },
      { header: header('session-subagent', 950, { parentSession: 'session-parent', origin: 'subagent' }) },
    ],
    listLive: () => [],
  });
  assert.deepEqual(
    sessions.map((s) => s.sessionId),
    ['session-parent', 'session-child'],
    'origin=subagent 的行整行不进候选（验收 7），子会话树只认 fork 血缘',
  );
});

test('载荷集成：buildResumePickerControlEvent 下发三段序 + 树字段（顺序在组装点算一次）', async () => {
  const ctx = {
    get: (service: string) => {
      if (service === 'sessionQuery') return {
        getListMetadata: () => ({ blank: true }),
        observeSession: async () => pickerObservation([], false),
      };
      if (service === 'sessionProjections') return pickerProjections;
      if (service === 'sessions') {
        return {
          list: () => [{ header: header('session-draft', 50), snapshotEvents: () => [] }],
        };
      }
      if (service === 'sessionPersistence') {
        return {
          list: async () => [
            { header: header('session-parent', 1000), revision: 'r1' },
            { header: header('session-child', 900, { parentSession: 'session-parent' }), revision: 'r2' },
            { header: header('session-pin', 800), revision: 'r3' },
          ],
        };
      }
      if (service === 'workspaceRegistry') {
        return { pinnedSessionIds: ['session-pin'], archivedSessionIds: [] };
      }
      return undefined;
    },
  } as unknown as Context;
  const state = {
    resumePickerRevision: 0,
    resumePickerFrameRevision: 0,
    resumePickerWatch: null,
    sessionCatalog: isolatedCatalog(),
    session: { id: 'session-current', header: { id: 'session-current', cwd: '/repo/worktree-a' } },
    configStore: {
      readSessionList: () => ({ 'session-child': { lastOpenedAt: 777 } }),
    },
  } as unknown as RuntimeState;
  adoptLegacyWindow(state);

  const event = await buildResumePickerControlEvent(ctx, state);
  assert.equal(event.kind, 'resume_picker');
  const payload = event.payload as unknown as {
    sessions: PickerSession[];
    revision: number;
    prompt: string;
    tzOffsetMinutes: number;
  };
  assert.deepEqual(
    payload.sessions.map((r) => r.sessionId),
    ['session-pin', 'session-parent', 'session-child', 'session-draft'],
    '置顶段 → 同一森林按消息活动/createdAt：父 1000 → 子 900 → 草稿 50（草稿不再前置）',
  );
  const byId = new Map(payload.sessions.map((r) => [r.sessionId, r]));
  assert.equal(byId.get('session-draft')?.draft, true);
  assert.equal(byId.get('session-pin')?.pinned, true);
  assert.equal(byId.get('session-parent')?.depth, 0);
  assert.equal(byId.get('session-parent')?.childCount, 1);
  assert.equal(byId.get('session-parent')?.subtreeLastOpenedAt, 777, '父行聚合子树最近打开');
  assert.equal(byId.get('session-child')?.depth, 1);
  assert.equal(byId.get('session-child')?.treeParentId, 'session-parent');
  assert.equal(byId.get('session-child')?.lastOpenedAt, 777, 'S1 readSessionList 的偏好落到行上');
  assert.equal(byId.get('session-child')?.lastActivityTime, undefined, '无消息事件 → 不伪造消息活动');
  assert.equal(typeof payload.revision, 'number');
  assert.equal(typeof payload.tzOffsetMinutes, 'number');
  assert.equal(typeof payload.prompt, 'string');
  // 位置归属：当前 cwd 路径不存在 → 两档都不可用并给原因；行（无 cwd）只进
  // 「全部」，绝不伪造归属。
  const scoped = payload as unknown as {
    projectScopeAvailable: boolean;
    projectScopeReason?: string;
    worktreeScopeAvailable: boolean;
    worktreeScopeReason?: string;
  };
  assert.equal(scoped.projectScopeAvailable, false);
  assert.equal(scoped.projectScopeReason, 'current-cwd-missing');
  assert.equal(scoped.worktreeScopeAvailable, false);
  assert.equal(scoped.worktreeScopeReason, 'current-cwd-missing');
  assert.ok(
    payload.sessions.every(
      (row) => row.inCurrentProject === undefined && row.inCurrentWorktree === undefined,
    ),
    '无法判定的行不归入当前项目/工作树（缺省 = 未知，不是 false）',
  );
  assert.ok(
    payload.sessions.every(
      (row) => row.worktreePath === undefined && row.gitBranch === undefined,
    ),
    '没有 cwd 的行不伪造 Git 详情',
  );
  assertNoDanglingIndent(payload.sessions);
});

test('同输入两次组装逐字相等（打开期内的顺序确定性 —— id 稳定回定位的前提）', () => {
  const input = [
    row('root', { createdAt: 100 }),
    row('leaf', { createdAt: 50, parentSession: 'root' }),
    row('pin', { pinned: true, createdAt: 200 }),
  ];
  const options = { pinnedSessionIdOrder: ['pin'], lastOpenedAt: { leaf: 42 } };
  assert.deepEqual(assembleSessionListRows(input, options), assembleSessionListRows(input, options));
  assert.equal(input[0]?.depth, undefined, '入参行不被就地改写');
});

test('载荷集成：位置与详情字段走真实 Git（当前项目/工作树、worktree、分支、状态）', async () => {
  const repo = await mkdtemp(join(tmpdir(), 'dsh-resume-payload-'));
  const runGit = (args: readonly string[]): string =>
    execFileSync('git', ['-c', 'user.name=t', '-c', 'user.email=t@t', ...args], {
      cwd: repo,
      env: sanitizedGitEnv(process.env),
    }).toString();
  try {
    runGit(['init']);
    writeFileSync(join(repo, 'a.txt'), 'hello\n');
    runGit(['add', '-A']);
    runGit(['commit', '-m', 'init']);
    await mkdir(join(repo, 'sub'), { recursive: true });

    const ctx = {
      get: (service: string) => {
        if (service === 'sessions') return { list: () => [] };
        if (service === 'sessionPersistence') {
          return {
            list: async () => [
              { header: header('session-sub', 100, { cwd: join(repo, 'sub') }), revision: 'r1' },
              { header: header('session-gone', 90, { cwd: join(repo, 'gone') }), revision: 'r2' },
            ],
          };
        }
        return undefined;
      },
    } as unknown as Context;
    const state = {
      resumePickerRevision: 0,
      resumePickerFrameRevision: 0,
      resumePickerWatch: null,
      sessionCatalog: isolatedCatalog(),
      session: { id: 'session-current', header: { id: 'session-current', cwd: repo } },
      configStore: null,
    } as unknown as RuntimeState;
    adoptLegacyWindow(state);
    const event = await buildResumePickerControlEvent(ctx, state);
    const payload = event.payload as unknown as {
      sessions: PickerSession[];
      projectScopeAvailable: boolean;
      projectScopeReason?: string;
      worktreeScopeAvailable: boolean;
      worktreeScopeReason?: string;
    };
    assert.equal(payload.projectScopeAvailable, true);
    assert.equal(payload.projectScopeReason, undefined);
    assert.equal(payload.worktreeScopeAvailable, true, '当前 cwd 是 Git 工作树');
    assert.equal(payload.worktreeScopeReason, undefined);
    const byId = new Map(payload.sessions.map((session) => [session.sessionId, session]));
    const sub = byId.get('session-sub');
    assert.equal(sub?.inCurrentProject, true, '同一 clone 的子目录属于当前项目');
    assert.equal(sub?.inCurrentWorktree, true, '子目录属于当前工作树');
    assert.equal(sub?.worktreePath, await realpath(repo), '详情报该行自己的 worktree 根');
    assert.equal(sub?.gitBranch, runGit(['symbolic-ref', '--short', 'HEAD']).trim());
    assert.equal(sub?.gitStatus, 'ok');
    const gone = byId.get('session-gone');
    assert.equal(gone?.inCurrentProject, undefined, '已删除路径：无法判定');
    assert.equal(gone?.inCurrentWorktree, undefined);
    assert.equal(gone?.worktreePath, undefined);
    assert.equal(gone?.gitBranch, undefined);
    assert.equal(gone?.gitStatus, 'unknown', '已删除路径：判别位如实是未知');
  } finally {
    await rm(repo, { recursive: true, force: true });
  }
});

//
// 一次打开 = 一份冻结兄弟序：打开时按当时的消息活动算一次；其后每次重推只按
// 当前宿主 pin 集重建置顶段、按冻结序重建普通森林。于是后台活动不重排、取消
// 置顶回到打开时的位置，且置顶父行时未置顶子行升根、兄弟仍连续（树不是从旧
// 扁平序里过滤出来的）。

const ids = (rows: readonly PickerSession[]): string[] => rows.map((row) => row.sessionId);

/** 一条带消息活动的候选行（活动时间 = 排序键；`createdAt` 同步给回退用）。 */
const liveRow = (
  sessionId: string,
  at: number,
  extra: Partial<PickerSession> = {},
): PickerSession => ({ sessionId, createdAt: at, lastActivityTime: at, ...extra });

test('打开时按消息活动冻结兄弟序；同一冻结序下活动变化不再重排', () => {
  const openRows = [liveRow('a', 100), liveRow('b', 300), liveRow('c', 200)];
  const order = freezeSessionListOrder(openRows);
  assert.deepEqual(ids(assembleSessionListRows(openRows, { order })), ['b', 'c', 'a']);

  // 打开后 a 收到新消息（活动变最新）：行序必须保持打开序，只有行内容更新。
  const later = [liveRow('a', 900), liveRow('b', 300), liveRow('c', 200)];
  assert.deepEqual(
    ids(assembleSessionListRows(later, { order })),
    ['b', 'c', 'a'],
    '普通后台活动不重排',
  );
  // 对照：重新打开（不带冻结序）会按最新活动重排 —— 那正是「重开才重算」。
  assert.deepEqual(ids(assembleSessionListRows(later)), ['a', 'b', 'c']);
});

test('取消置顶回到打开时的普通树位置，不按取消时的活动取 fresh 邻域', () => {
  const openRows = [liveRow('a', 400), liveRow('b', 300), liveRow('c', 200), liveRow('d', 100)];
  const order = freezeSessionListOrder(openRows);
  assert.deepEqual(ids(assembleSessionListRows(openRows, { order })), ['a', 'b', 'c', 'd']);

  // 用户置顶 c（宿主 pin 序 [c]）：c 浮顶，其余保持打开序。
  const pinnedFrame = openRows.map((row) =>
    row.sessionId === 'c' ? { ...row, pinned: true } : row,
  );
  assert.deepEqual(
    ids(assembleSessionListRows(pinnedFrame, { order, pinnedSessionIdOrder: ['c'] })),
    ['c', 'a', 'b', 'd'],
  );

  // 期间 b、d 都产生了更新的活动，然后用户取消 c 的置顶。
  const afterUnpin = [liveRow('a', 400), liveRow('b', 800), liveRow('c', 200), liveRow('d', 900)];
  assert.deepEqual(
    ids(assembleSessionListRows(afterUnpin, { order, pinnedSessionIdOrder: [] })),
    ['a', 'b', 'c', 'd'],
    'c 回到打开时的位置（不是按取消时的活动找 fresh 邻域）',
  );
  // 对照：fresh 序会把 c 按新活动丢到最后 —— 冻结序必须不这么做。
  assert.notDeepEqual(ids(assembleSessionListRows(afterUnpin)), ['a', 'b', 'c', 'd']);
});

test('首次打开时已经置顶的行也具备普通位置：取消后回到打开的树位', () => {
  const openRows = [
    liveRow('root', 100),
    liveRow('kid', 90, { parentSession: 'root' }),
    liveRow('pinned-kid', 80, { parentSession: 'root', pinned: true }),
    liveRow('tail', 70),
  ];
  const order = freezeSessionListOrder(openRows);
  const opened = assembleSessionListRows(openRows, { order, pinnedSessionIdOrder: ['pinned-kid'] });
  assert.deepEqual(ids(opened), ['pinned-kid', 'root', 'kid', 'tail'], '置顶段在前、平铺');
  assert.equal(opened[0]?.depth, 0, '置顶行平铺（不参与树）');

  // 取消置顶：回到 root 的兄弟组里的原位（kid 之后、tail 之前）。
  const unpinned = openRows.map((row) => (row.sessionId === 'pinned-kid' ? { ...row } : row));
  delete unpinned[2]?.pinned;
  const after = assembleSessionListRows(unpinned, { order, pinnedSessionIdOrder: [] });
  assert.deepEqual(ids(after), ['root', 'kid', 'pinned-kid', 'tail'], '回到打开时的树位');
  const byId = new Map(after.map((row) => [row.sessionId, row]));
  assert.equal(byId.get('pinned-kid')?.depth, 1);
  assert.equal(byId.get('pinned-kid')?.treeParentId, 'root');
  assertNoDanglingIndent(after);
});

test('置顶父行重建连续森林：Q,R 连续、C 因父置顶升根；取消后复原 Q,P,C,R', () => {
  // Q 的子 P、R；P 的子 C。打开时活动序让 P 在 R 之前、C 紧跟 P。
  const openRows = [
    liveRow('q', 100),
    liveRow('p', 90, { parentSession: 'q' }),
    liveRow('c', 80, { parentSession: 'p' }),
    liveRow('r', 70, { parentSession: 'q' }),
  ];
  const order = freezeSessionListOrder(openRows);
  assert.deepEqual(ids(assembleSessionListRows(openRows, { order })), ['q', 'p', 'c', 'r']);

  // P 置顶：普通森林重建 —— 不能只是把扁平 DFS 序里的 P 过滤掉（那会留下
  // 「Q,R 被 P 的子树隔开」或让 R 悬在 C 下）。
  const pinnedFrame = openRows.map((row) =>
    row.sessionId === 'p' ? { ...row, pinned: true } : row,
  );
  const pinned = assembleSessionListRows(pinnedFrame, { order, pinnedSessionIdOrder: ['p'] });
  assert.deepEqual(ids(pinned), ['p', 'q', 'r', 'c'], 'Q,R 连续；C 因父置顶升根');
  const pinnedById = new Map(pinned.map((row) => [row.sessionId, row]));
  assert.equal(pinnedById.get('q')?.childCount, 1, '子行数按实际呈现重算');
  assert.equal(pinnedById.get('r')?.treeParentId, 'q');
  assert.equal(pinnedById.get('c')?.depth, 0, '父行被搬进置顶段 → 子行降根');
  assert.equal(pinnedById.get('c')?.treeParentId, undefined);
  assert.equal(pinnedById.get('c')?.parentSession, 'p', '血缘原文保留（⎇ 尾巴）');
  assertNoDanglingIndent(pinned);

  // 取消置顶：复原打开的树，depth/parent/childCount 一并复原。
  const unpinned = openRows.map((row) => ({ ...row }));
  const restored = assembleSessionListRows(unpinned, { order, pinnedSessionIdOrder: [] });
  assert.deepEqual(ids(restored), ['q', 'p', 'c', 'r'], '取消后复原 Q,P,C,R');
  const restoredById = new Map(restored.map((row) => [row.sessionId, row]));
  assert.equal(restoredById.get('q')?.childCount, 2);
  assert.equal(restoredById.get('c')?.treeParentId, 'p');
  assertNoDanglingIndent(restored);
});

test('多置顶：宿主 pin 序变化只重建置顶段；取消其中一个回到打开位置', () => {
  const openRows = [liveRow('a', 400), liveRow('b', 300), liveRow('p1', 200), liveRow('p2', 100)];
  const order = freezeSessionListOrder(openRows);
  const pinBoth = openRows.map((row) =>
    row.sessionId === 'p1' || row.sessionId === 'p2' ? { ...row, pinned: true } : row,
  );
  assert.deepEqual(
    ids(assembleSessionListRows(pinBoth, { order, pinnedSessionIdOrder: ['p1', 'p2'] })),
    ['p1', 'p2', 'a', 'b'],
  );
  // 宿主 pin 序变化（另一窗口重排 / 新 pin 插到最前）：只有置顶段内序变化。
  assert.deepEqual(
    ids(assembleSessionListRows(pinBoth, { order, pinnedSessionIdOrder: ['p2', 'p1'] })),
    ['p2', 'p1', 'a', 'b'],
  );
  // 取消 p1 的置顶：它回到打开时的普通位置（b 之后）。
  const onlyP2 = openRows.map((row) =>
    row.sessionId === 'p2' ? { ...row, pinned: true } : { ...row },
  );
  assert.deepEqual(
    ids(assembleSessionListRows(onlyP2, { order, pinnedSessionIdOrder: ['p2'] })),
    ['p2', 'a', 'b', 'p1'],
    '取消置顶的行回到打开位置，其余行不动',
  );
});

test('新会话加入父节点的兄弟组末尾；临时缺失的行保留原位置', () => {
  const openRows = [
    liveRow('q', 100),
    liveRow('p', 90, { parentSession: 'q' }),
    liveRow('r', 70, { parentSession: 'q' }),
  ];
  const order = freezeSessionListOrder(openRows);
  // 打开后出现一个活动很新的子会话：接在父节点兄弟组末尾，不挤到前面。
  const withNew = [...openRows, liveRow('n', 9_000, { parentSession: 'q' })];
  assert.deepEqual(
    ids(assembleSessionListRows(withNew, { order })),
    ['q', 'p', 'r', 'n'],
    '新成员追加到兄弟组末尾（不打乱已有相对序）',
  );
  // 临时读不到 p（例如一次不完整的同步）：r 的位置不能被顶上，p 回来后复原。
  const missingP = [openRows[0]!, openRows[2]!];
  assert.deepEqual(ids(assembleSessionListRows(missingP, { order })), ['q', 'r']);
  assert.deepEqual(
    ids(assembleSessionListRows([...openRows], { order })),
    ['q', 'p', 'r'],
    '临时缺失不改变他人的冻结位置',
  );
});

test('打开后新增的会话一次性取得兄弟位置：多次重推、gather 顺序变化都不移动先前的行', () => {
  const openRows = [
    liveRow('q', 100),
    liveRow('p', 90, { parentSession: 'q' }),
    liveRow('r', 70, { parentSession: 'q' }),
  ];
  // 每次重推都带上一次**被接受**的模型（生产路径：`snapshot.listOrder`）。
  let order = freezeSessionListOrder(openRows);
  const repush = (gathered: PickerSession[]): string[] => {
    const frame = assembleSessionListRowsWithOrder(gathered, { order });
    order = frame.order;
    return ids(frame.rows);
  };

  // n1 到达：接在 q 的兄弟组末尾。
  assert.deepEqual(repush([...openRows, liveRow('n1', 500, { parentSession: 'q' })]), [
    'q',
    'p',
    'r',
    'n1',
  ]);
  // n2 到达且 createdAt 更新 —— gather 序里 n2 排在 n1 **之前**（草稿/置顶也同理）。
  // 先到的 n1 已占位，n2 只能接在它后面（不重算 n1 的位置）。
  assert.deepEqual(
    repush([
      liveRow('n2', 900, { parentSession: 'q' }),
      ...openRows,
      liveRow('n1', 500, { parentSession: 'q' }),
    ]),
    ['q', 'p', 'r', 'n1', 'n2'],
    '后到的新行不得挤开已在列表里的新行',
  );
  // n1 临时缺失：它的位置空着，n2 不被顶上；回来后复原。
  assert.deepEqual(
    repush([
      liveRow('n2', 900, { parentSession: 'q' }),
      ...openRows,
    ]),
    ['q', 'p', 'r', 'n2'],
    '临时缺失不把后面的新行顶上来',
  );
  assert.deepEqual(
    repush([
      liveRow('n3', 950, { parentSession: 'q' }),
      ...openRows,
      liveRow('n2', 900, { parentSession: 'q' }),
      liveRow('n1', 500, { parentSession: 'q' }),
    ]),
    ['q', 'p', 'r', 'n1', 'n2', 'n3'],
    '恢复 + 再添一个新行：先前的行各自原位、新行接末尾',
  );
  // 行内容变化（标题/活动）不影响位置。
  assert.deepEqual(
    repush([
      liveRow('n3', 999, { parentSession: 'q', title: '改了标题' }),
      liveRow('n2', 900, { parentSession: 'q', draft: true }),
      liveRow('n1', 100, { parentSession: 'q' }),
      ...openRows,
    ]),
    ['q', 'p', 'r', 'n1', 'n2', 'n3'],
    '分类/活动变化不重排已就位的新行',
  );
});

test('冻结序同输入两次逐字相等（幂等，可安全用于每次重推）', () => {
  const rows = [liveRow('a', 100), liveRow('b', 100), liveRow('c', 50, { parentSession: 'a' })];
  const order = freezeSessionListOrder(rows);
  assert.deepEqual([...order.path.entries()], [...freezeSessionListOrder(rows).path.entries()]);
  assert.deepEqual(assembleSessionListRows(rows, { order }), assembleSessionListRows(rows, { order }));
  assert.deepEqual(
    ids(assembleSessionListRows(rows, { order })),
    ['a', 'c', 'b'],
    '同活动值以 id 兜底；子行紧随父行',
  );
});
