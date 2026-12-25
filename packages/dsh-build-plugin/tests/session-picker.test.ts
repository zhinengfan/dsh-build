import { test } from 'node:test';
import assert from 'node:assert/strict';

import { SESSION_FORMAT_VERSION, SessionId } from '@deepseek-ai/dsh-session';
import type { SessionHeader } from '@deepseek-ai/dsh-session';
import {
  claimCandidates,
  assembleSessionListRows,
  foldPickerLog,
  persistedHeaderOf,
} from '../src/session-picker.js';
import { gatherRows, pickerObservation, pickerProjections } from './helpers/resume-picker.js';
import { shellSearchFactsOf } from '../src/runtime/resume-search.js';
import { gatherClaimCandidates } from '../src/runtime/session-startup.js';
import type { Context } from '@deepseek-ai/cordis';
import type { RuntimeState } from '../src/runtime/state.js';

// Annotated return type keeps `version` at the literal `SESSION_FORMAT_VERSION`
// the current host declares (`readonly version: typeof SESSION_FORMAT_VERSION`);
// a widened `number` no longer satisfies `SessionHeader` (true since dsh
// 0.1.5-rc.1; the host pin advances with repins).
const header = (id: string, createdAt: number, cwd?: string, parentSession?: string): SessionHeader => ({
  version: SESSION_FORMAT_VERSION,
  id: SessionId(id),
  createdAt,
  isSeeded: false,
  cwd,
  parentSession: parentSession === undefined ? undefined : SessionId(parentSession),
});

test('picker 合并 persistence 和 live store，先去重，显示顺序由活动时间决定', async () => {
  const sessions = await gatherRows({
    listPersisted: async () => [
      header('s-old', 1000, '/a'),
      header('s-shared', 1500, '/b'),
      header('s-new', 3000),
    ],
    listLive: () => [
      { header: header('s-live', 2500, '/c'), summarize: () => ({ blank: true }) },
      { header: header('s-shared', 1500, '/b'), summarize: () => ({ blank: true }) },
    ],
  });
  const ordered = assembleSessionListRows(sessions);
  assert.deepEqual(ordered.map(row => row.sessionId), ['s-new', 's-live', 's-shared', 's-old']);
  assert.equal(ordered[1]?.draft, true);
  assert.equal(ordered[0]?.draft, undefined);
  assert.equal(ordered[2]?.draft, true);
  assert.equal(ordered[2]?.cwd, '/b');
  assert.equal(ordered[0]?.createdAt, 3000);
});

test('persistence 不可用时降级为 live（不崩溃）', async () => {
  const sessions = await gatherRows({
    listPersisted: async () => {
      throw new Error('backend unavailable');
    },
    listLive: () => [{ header: header('s-live', 500), summarize: () => ({ blank: true }) }],
  });
  assert.deepEqual(sessions.map((s) => s.sessionId), ['s-live']);
});

test('空候选返回空列表', async () => {
  const sessions = await gatherRows({});
  assert.deepEqual(sessions, []);
});

test('持久 session title 从 Session Log 折叠，读失败的行回退到 id', async () => {
  const sessions = await gatherRows({
    listPersisted: async () => [
      header('child', 2, '/repo', 'parent'),
      header('broken', 1),
    ],
    foldPersisted: async (id) => {
      if (id === 'broken') throw new Error('torn session');
      return foldPickerLog([
        { type: 'session/title', data: { title: '旧标题' } },
        { type: 'session/title', data: { title: '队列收尾' } },
      ]);
    },
  });
  assert.equal(sessions[0]?.title, '队列收尾');
  assert.equal(sessions[0]?.parentSession, 'parent');
  assert.equal(sessions[1]?.title, undefined, 'broken session falls back to id');
});

// 候选行的 fork 来源链补题 —— 父会话本身也是候选时，
// 已折标题回填 `parentTitle`（纯呈现复用，零额外读面）；父不在候选/未折得
// 时不回填（Rust 行回退显示 parent id）。
test('parentTitle 从候选标题回填（J5-09b lineage 行）', async () => {
  const sessions = await gatherRows({
    listPersisted: async () => [
      header('child', 2, '/repo', 'parent'),
      header('parent', 1, '/repo'),
      header('orphan', 3, '/repo', 'ghost-parent'),
    ],
    foldPersisted: async id => foldPickerLog([{ type: 'session/title', data: { title: `${id}-标题` } }]),
  });
  const child = sessions.find((s) => s.sessionId === 'child');
  assert.equal(child?.parentTitle, 'parent-标题', 'parent candidate title backfilled');
  const orphan = sessions.find((s) => s.sessionId === 'orphan');
  assert.equal(
    orphan?.parentTitle,
    undefined,
    'parent outside the candidates keeps the bare id fallback',
  );
  const parent = sessions.find((s) => s.sessionId === 'parent');
  assert.equal(parent?.parentSession, undefined, 'root rows carry no lineage');
});

// 缺陷背景（真机）：list 解析为 `{header, revision, sizeBytes}`，
// 而候选过滤按扁平 header 读 `.id`/`.cwd`/`.createdAt` → 每条持久化会话的 id 都是
// undefined → 全部被静默丢弃，/resume 只剩 live store 里那一条（用户看到的现象：
// 选择器只列出「当前会话自己」，Enter 后得到「已在此会话」，看着像坏了）。

test('persistedHeaderOf 解包快照记录与扁平 header 两种形状', () => {
  const raw = header('session-wrapped', 1000, '/w');
  assert.equal(persistedHeaderOf({ header: raw, revision: 'r', sizeBytes: 12 })?.id, 'session-wrapped');
  assert.equal(persistedHeaderOf(raw)?.id, 'session-wrapped', '扁平形状照旧可用');
  assert.equal(persistedHeaderOf({}), undefined, '既无 header 也无 id → undefined');
  assert.equal(persistedHeaderOf(undefined as never), undefined);
});

test('gatherRows 解包快照记录：持久化候选不再被静默丢弃', async () => {
  const sessions = await gatherRows({
    listPersisted: async () => [
      { header: header('session-a', 1000, '/w'), revision: 'r1', sizeBytes: 10 },
      { header: header('session-b', 2000, '/w'), revision: 'r2', sizeBytes: 20 },
    ],
    listLive: () => [],
  });
  const ordered = assembleSessionListRows(sessions);
  assert.deepEqual(
    ordered.map((s) => s.sessionId),
    ['session-b', 'session-a'],
    '两条持久化会话都在且按新到旧排序（此前会全部丢失）',
  );
  assert.equal(ordered[0]!.createdAt, 2000, 'createdAt 来自被解包的 header');
});

test('没有宿主结论时，即使日志为空或含回合和消息也不推断草稿', () => {
  for (const type of ['permission/preset', 'sandbox/mode', 'approval/policy', 'command/run',
    'command/done', 'turn/start', 'turn/end', 'session/title', 'assistant/attempt', 'user/message',
    'assistant/message', 'tool/call', 'tool/result', 'system/message']) {
    assert.equal(foldPickerLog([{ type }]).blank, undefined, type);
  }
  assert.equal(foldPickerLog([]).blank, undefined);
});

test('shouldRead：认领路径跳过其它 cwd 行的日志读取（零浪费 + 绝不误判草稿）', async () => {
  const reads: string[] = [];
  const sessions = await gatherRows({
    listPersisted: async () => [
      header('mine', 100, '/repo'),
      header('other-project', 200, '/elsewhere'),
    ],
    foldPersisted: async (id) => {
      reads.push(id);
      return { blank: true };
    },
    shouldRead: (row) => row.cwd === '/repo',
  });
  assert.deepEqual(reads, ['mine'], '只读本 cwd 的行');
  const byId = new Map(sessions.map((s) => [s.sessionId, s]));
  assert.equal(byId.get('mine')?.draft, true);
  assert.equal(byId.get('other-project')?.draft, undefined, '未读的行绝不被判成草稿');
  assert.deepEqual(
    claimCandidates(sessions, '/repo').map((s) => s.sessionId),
    ['mine'],
  );
});

test('未读取过的行绝不被当成草稿（判定只在读到日志后成立）', async () => {
  const sessions = await gatherRows({
    listPersisted: async () => [header('unread', 100, '/w'), header('unread-2', 200, '/w')],
    foldPersisted: async (id) => {
      if (id === 'unread-2') throw new Error('torn log');
      return { blank: true };
    },
  });
  const byId = new Map(sessions.map((s) => [s.sessionId, s]));
  assert.equal(byId.get('unread')?.draft, true, '宿主报告空白 → 草稿');
  assert.equal(byId.get('unread-2')?.draft, undefined, '读失败 → 不判定（既不是草稿也不是内容会话）');
  assert.deepEqual(
    claimCandidates(sessions, '/w').map((s) => s.sessionId),
    ['unread'],
    '读失败的行不进认领候选',
  );
});

test('同一份摘要传递标题和宿主草稿状态，不发送第二份内容判据', async () => {
  const sessions = await gatherRows({
    listPersisted: async () => [
      { header: header('session-empty', 2000, '/w'), revision: 'r1', sizeBytes: 10 },
      { header: header('session-real', 1000, '/w'), revision: 'r2', sizeBytes: 20 },
    ],
    foldPersisted: async id => foldPickerLog(
      id === 'session-real'
        ? [{ type: 'session/title', data: { title: '真实会话' } }, { type: 'turn/start' }]
        : [{ type: 'permission/preset' }, { type: 'command/run' }],
      { blank: id === 'session-empty' },
    ),
  });
  const byId = new Map(sessions.map((s) => [s.sessionId, s]));
  assert.deepEqual(Object.keys(byId.get('session-empty')!).sort(), ['createdAt', 'cwd', 'draft', 'parentSession', 'sessionId']);
  assert.equal(byId.get('session-real')?.title, '真实会话', '同一趟仍折出标题');
  assert.equal(byId.get('session-empty')?.draft, true);
  assert.equal(byId.get('session-real')?.draft, false);
});

test('同一份日志的活动时间和标题不改变宿主草稿结论', () => {
  assert.deepEqual(foldPickerLog([]), {}, '无宿主结论不做判定');
  assert.deepEqual(foldPickerLog([], { blank: true }), { blank: true });
  const fold = foldPickerLog([
    { seq: 0, type: 'permission/preset', time: 100 },
    { seq: 1, type: 'session/title', data: { title: ' 会话标题 ' }, time: 200 },
    { seq: 2, type: 'user/message', time: 300 },
    { seq: 3, type: 'session/title', data: { title: '新标题' }, time: 250 },
  ], { blank: true });
  assert.equal(fold.title, '新标题', '标题仍取最后一条 session/title');
  assert.equal(fold.blank, true);
  assert.equal(fold.lastEventTime, 300, 'recency = max(event.time)');
  assert.equal(
    fold.lastActivityTime,
    300,
    '活动 = 最高 seq 的合格事件 time（permission/title 不算）',
  );
  assert.deepEqual(
    foldPickerLog([{ type: 'permission/preset' }] as never),
    {},
    '无时间戳时不伪造 recency（回退 createdAt 由比较器负责）',
  );
  assert.deepEqual(
    foldPickerLog([{ seq: 0, type: 'command/run', time: 900 }] as never),
    { lastEventTime: 900 },
    '内部日志只更新 claim 键，不产生活动',
  );
});

test('带标题的 live 行仍采用宿主草稿结论', async () => {
  const sessions = await gatherRows({
    listLive: () => [
      {
        header: header('live-titled', 5000, '/w'),
        summarize: () => foldPickerLog([{ type: 'session/title', data: { title: '旧标题' } }], { blank: true }),
      },
      {
        header: header('live-real', 4000, '/w'),
        summarize: () => foldPickerLog([
          { type: 'session/title', data: { title: '真实' } },
          { type: 'turn/start' },
        ], { blank: false }),
      },
    ],
  });
  const byId = new Map(sessions.map((s) => [s.sessionId, s]));
  assert.equal(byId.get('live-titled')?.title, '旧标题');
  assert.equal(byId.get('live-titled')?.draft, true, '带标题的 live 行也要判出草稿');
  assert.equal(byId.get('live-real')?.draft, false);
  assert.deepEqual(
    sessions.map((s) => s.sessionId),
    ['live-titled', 'live-real'],
    '草稿排最前',
  );
});

test('列表展示不因草稿或设置时间挤掉较新的会话', () => {
  const draftOld = { sessionId: 'd-old', draft: true, lastEventTime: 100, createdAt: 100 };
  const draftNew = { sessionId: 'd-new', draft: true, lastEventTime: 900, createdAt: 100 };
  const realOld = { sessionId: 'r-old', draft: false, createdAt: 1000 };
  const realNew = { sessionId: 'r-new', draft: false, createdAt: 2000 };
  assert.deepEqual(
    assembleSessionListRows([realOld, draftOld, realNew, draftNew]).map((r) => r.sessionId),
    ['r-new', 'r-old', 'd-new', 'd-old'],
  );
  assert.deepEqual(
    assembleSessionListRows([realOld, realNew]).map((r) => r.sessionId),
    ['r-new', 'r-old'],
    '真会话段 = 今天的 createdAt 降序（行为不变）',
  );
});

test('已置顶的旧草稿与普通置顶会话都按宿主顺序排列', () => {
  const rows = [
    { sessionId: 'r1', draft: false, createdAt: 100 },
    { sessionId: 'p1', draft: false, createdAt: 100, pinned: true },
    { sessionId: 'd1', draft: true, lastEventTime: 300, createdAt: 100 },
    { sessionId: 'p2', draft: true, lastEventTime: 500, createdAt: 100, pinned: true },
    { sessionId: 'r2', draft: false, createdAt: 900 },
  ];
  const ordered = assembleSessionListRows(rows, { pinnedSessionIdOrder: ['p2', 'p1'] });
  assert.deepEqual(ordered.map(row => row.sessionId), ['p2', 'p1', 'r2', 'd1', 'r1']);
  assert.equal(ordered[0]?.pinned, true);
  assert.equal(ordered[0]?.draft, true);
});

test('gatherRows：pinned 行在载荷里分段在前（载荷序 = 展示序）', async () => {
  const sessions = await gatherRows({
    listPersisted: async () => [header('s-old', 1000, '/w'), header('s-new', 3000, '/w')],
    foldPersisted: async () => ({ blank: false }),
    pinnedSessionIds: ['s-old'],
  });
  assert.deepEqual(
    assembleSessionListRows(sessions).map((s) => s.sessionId),
    ['s-old', 's-new'],
    'pinned 行浮顶：TS 载荷组装是唯一排序点',
  );
  assert.equal(sessions[0]?.pinned, true);
});

test('pinned 草稿仍可认领且认领序按 LRU（展示分段不影响 claim 比较器）', async () => {
  const sessions = await gatherRows({
    listPersisted: async () => [header('draft-late', 100, '/w'), header('draft-early', 200, '/w')],
    foldPersisted: async () => ({ blank: true }),
    pinnedSessionIds: ['draft-late'],
  });
  assert.deepEqual(
    claimCandidates(sessions, '/w').map((s) => s.sessionId),
    ['draft-late', 'draft-early'],
    '认领序 = compareClaimOrder（LRU），pinned 不参与',
  );
});

test('gatherRows：归档集透传为 archived 标记（去重后仍保留）', async () => {
  const sessions = await gatherRows({
    listPersisted: async () => [header('a', 100, '/w'), header('b', 200, '/w')],
    foldPersisted: async () => ({ blank: false }),
    archivedSessionIds: ['b', 'not-a-candidate'],
  });
  const byId = new Map(sessions.map((s) => [s.sessionId, s]));
  assert.equal(byId.get('b')?.archived, true, '归档行仍下发（默认展示由 Rust 过滤器关闭）');
  assert.equal(byId.get('a')?.archived, undefined, '未归档行不带标记');
});

test('归档的草稿不进认领候选（归档行绝不能被启动复用）', async () => {
  const sessions = await gatherRows({
    listPersisted: async () => [header('draft-archived', 100, '/w')],
    foldPersisted: async () => ({ blank: true }),
    archivedSessionIds: ['draft-archived'],
  });
  assert.equal(sessions[0]?.draft, true, '判据照旧');
  assert.equal(sessions[0]?.archived, true);
  assert.deepEqual(claimCandidates(sessions, '/w'), [], '被归档的草稿不再可认领');
});

test('Shell 搜索只接受已结束的载体，不影响草稿结论', () => {
  const shell = {
    id: 'shell-1',
    role: 'user',
    content: [{ type: 'text', text: '<manual-shell-result>echo hi</manual-shell-result>' }],
    source: { kind: 'dsh-build' },
    meta: {
      'dsh-build/shell': {
        version: 1,
        executionId: 'shell-exec-1',
        submissionId: 'sub-1',
        command: 'echo hi',
        cwd: '/tmp/workspace',
        state: 'success',
      },
    },
  };
  assert.equal(shellSearchFactsOf([
    { type: 'agent/inbox/spliced', data: { target: 'next-step', start: 0, inserted: [shell] } },
  ]).length, 1, 'settled shell result remains searchable');
  assert.equal(shellSearchFactsOf([
    { type: 'agent/inbox/spliced', data: { target: 'next-turn', start: 0, inserted: [{ id: 'p1', role: 'user', source: { kind: 'user' } }] } },
  ]).length, 0, 'ordinary prompt is not a shell result');
  assert.equal(shellSearchFactsOf([
    { type: 'agent/inbox/spliced', data: { target: 'next-step', start: 0, inserted: [{ ...shell, id: 'shell-running', meta: { 'dsh-build/shell': { ...shell.meta['dsh-build/shell'], state: 'running' } } }] } },
  ]).length, 0, 'running shell has no search result');
  assert.equal(shellSearchFactsOf([
    { type: 'agent/inbox/spliced', data: { target: 'next-step', start: 0, inserted: [{ ...shell, meta: {} }] } },
  ]).length, 0, 'malformed metadata is not a shell result');
});

test('仅含 Shell 的会话可显式恢复，自动接手排除它', async () => {
  const shell = {
    id: 'shell-fold-1',
    role: 'user',
    content: [{ type: 'text', text: '<manual-shell-result>echo fold</manual-shell-result>' }],
    source: { kind: 'dsh-build' },
    meta: {
      'dsh-build/shell': {
        version: 1,
        executionId: 'shell-exec-fold-1',
        submissionId: 'sub-fold-1',
        command: 'echo fold',
        cwd: '/tmp/workspace',
        state: 'success',
      },
    },
  };
  const events = [
    { seq: 0, type: 'permission/preset' },
    { seq: 1, type: 'agent/inbox/spliced', data: { target: 'next-step', start: 0, inserted: [shell] } },
  ];
  const list = async () => [header('shell-only', 100, '/w')];
  const rows = await gatherRows({
    listPersisted: list,
    foldPersisted: async () => foldPickerLog(events, { blank: true }),
  });
  assert.equal(rows[0]?.draft, true);
  const services: Record<string, unknown> = {
    sessionPersistence: { list },
    workspaceRegistry: { archivedSessionIds: [] },
    sessionQuery: { observeSession: async () => pickerObservation(events, true) },
    sessionProjections: pickerProjections,
  };
  const ctx = { get: (key: string) => services[key] } as unknown as Context;
  assert.deepEqual(await gatherClaimCandidates(ctx, {} as RuntimeState, '/w'), []);
});

test('side children stay out of live and persisted resume rows, while ordinary forks remain', async () => {
  const side = { ...header('side', 3, '/project', 'main'), origin: 'side' as const };
  const fork = { ...header('fork', 2, '/project', 'main'), isSeeded: true };
  const rows = await gatherRows({
    listPersisted: async () => [side, fork],
    listLive: () => [{ header: side, summarize: () => ({ blank: true }) }],
  });
  assert.deepEqual(rows.map(row => row.sessionId), ['fork']);
});
