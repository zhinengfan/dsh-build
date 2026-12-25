/**
 * acceptance（搜索数据面）:
 * `/resume` 全文搜索的合并/过滤纯函数与 handler 语义。
 *
 * 覆盖：
 * - 本地过滤：大小写不敏感子串，title / id / snippet 任一命中；空 query 原样；
 * - 远端命中**只注解已有行**（未知 id 丢弃 —— 行表是唯一权威清单），并集去重；
 * - `visibleResumeRows`：合并和过滤保留原行顺序；
 * - `toResumeSearchItems`：官方命中 → `{ sessionId, snippet }`，畸形条目跳过；
 * - handler：立刻回 `building` 帧；成功回 items；失败/不可用回 error 且本地
 *   过滤兜底；revision 过期或 query 已换 → 旧结果丢弃；空 query 不发搜索。
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { Context, Logger } from '@deepseek-ai/cordis';

import {
  compileShellLiteralQuery,
  filterResumeRows,
  isCurrentResumeSearch,
  mergeResumeHits,
  mergeShellSearchHits,
  shellSearchFactsOf,
  toResumeSearchItems,
  visibleResumeRows,
} from '../src/runtime/resume-search.js';
import { handleAction } from '../src/index.js';
import type { RuntimeState } from '../src/index.js';
import { runResumeSearch } from '../src/runtime/session-startup.js';
import { setUiLocale } from '../src/i18n.js';
import { SubmitLane } from '../src/runtime/submit-lane.js';
import { SubmissionQueueProjection } from '../src/runtime/submission-queue.js';
import { AgentTransitionCoordinator } from '../src/runtime/agent-transition.js';
import type { NativeBinding, PluginConfig, PresentationEvent, TuiAction } from '../src/types.js';
import { adoptLegacyWindow, bindTestWindow, windowOf } from './helpers/window.js';

setUiLocale('zh');

const rows = [
  { sessionId: 'draft-1', title: '修复 flaky 测试', draft: true },
  { sessionId: 'real-1', title: 'Session Query 设计' },
  { sessionId: 'real-2' },
];

test('filterResumeRows：大小写不敏感子串，title/id/snippet 任一命中', () => {
  assert.deepEqual(filterResumeRows(rows, 'FLAKY').map((r) => r.sessionId), ['draft-1']);
  assert.deepEqual(filterResumeRows(rows, 'session query').map((r) => r.sessionId), ['real-1']);
  assert.deepEqual(filterResumeRows(rows, 'REAL-2').map((r) => r.sessionId), ['real-2']);
  assert.deepEqual(
    filterResumeRows([{ sessionId: 'x', snippet: '压缩后的摘要' }], '摘要').map((r) => r.sessionId),
    ['x'],
  );
  assert.deepEqual(filterResumeRows(rows, '   ').map((r) => r.sessionId), rows.map((r) => r.sessionId));
  assert.deepEqual(filterResumeRows(rows, 'nothing-here'), []);
  assert.notEqual(filterResumeRows(rows, ''), rows, '返回新数组，不泄漏内部引用');
});

test('mergeResumeHits：只注解已有行，未知 id 丢弃，入参不被修改', () => {
  const merged = mergeResumeHits(rows, [
    { sessionId: 'real-1', snippet: '…命中片段…' },
    { sessionId: 'ghost', snippet: '索引里的孤儿' },
  ]);
  assert.equal(merged.length, rows.length, '未知 id 不新增行');
  assert.equal((merged.find((r) => r.sessionId === 'real-1') as { snippet?: string }).snippet, '…命中片段…');
  assert.equal('snippet' in merged[0]!, false, '未命中的行保持原样');
  assert.equal('snippet' in rows[1]!, false, '原对象不被修改');
  assert.notEqual(merged[1], rows[1], '被注解的行是新对象');
});

test('visibleResumeRows：合并 + 过滤，且顺序不被搜索改写（草稿仍最前）', () => {
  const hits = [{ sessionId: 'real-2', snippet: '内容里命中的一段' }];
  assert.deepEqual(
    visibleResumeRows(rows, '命中的一段', hits).map((r) => r.sessionId),
    ['real-2'],
    '内容命中但标题不命中的行由远端结果带入可见集',
  );
  assert.deepEqual(
    visibleResumeRows(rows, '', hits).map((r) => r.sessionId),
    ['draft-1', 'real-1', 'real-2'],
    '空 query = 全量（顺序不变）',
  );
  assert.deepEqual(
    visibleResumeRows(rows, 'session', []).map((r) => r.sessionId),
    ['real-1'],
    '远端无结果时本地标题过滤仍然生效',
  );
});

test('isCurrentResumeSearch：query 与 revision 双条件', () => {
  const pending = { query: 'flaky', revision: 3 };
  assert.equal(isCurrentResumeSearch(pending, { query: 'flaky', revision: 3 }), true);
  assert.equal(isCurrentResumeSearch(pending, { query: 'flaky', revision: 2 }), false);
  assert.equal(isCurrentResumeSearch(pending, { query: 'other', revision: 3 }), false);
  assert.equal(isCurrentResumeSearch(null, { query: 'flaky', revision: 3 }), false);
});

test('toResumeSearchItems：官方命中 → {sessionId, snippet}，畸形条目跳过', () => {
  const hits = [
    { header: { id: 'private-side', origin: 'side' }, bestMatch: { snippet: 'side only' } },
    { header: { id: 'a' }, bestMatch: { snippet: '片段 A' } },
    { header: { id: 'b' }, bestMatch: {} },
    { header: {}, bestMatch: { snippet: 'x' } },
    { header: { id: 'c' } },
    null,
    'junk',
  ];
  assert.deepEqual(toResumeSearchItems(hits), [
    { sessionId: 'a', snippet: '片段 A' },
    { sessionId: 'b', snippet: '' },
    { sessionId: 'c', snippet: '' },
  ]);
});

test('shell facts: only settled inbox carriers, deduped by executionId/messageId, kept per execution', () => {
  const carrier = (executionId: string, text: string) => ({
    id: `msg-${executionId}`,
    role: 'user',
    content: [{ type: 'text', text }],
    source: { kind: 'dsh-build' },
    meta: {
      'dsh-build/shell': {
        version: 1,
        executionId,
        submissionId: `sub-${executionId}`,
        command: `echo ${text}`,
        cwd: '/tmp/workspace',
        state: 'success',
      },
    },
  });
  const events = [
    { type: 'agent/inbox/spliced', data: { inserted: [carrier('exec-a', 'alpha')] } },
    { type: 'agent/inbox/spliced', data: { inserted: [carrier('exec-a', 'alpha')] } },
    { type: 'agent/inbox/spliced', data: { inserted: [carrier('exec-b', 'beta')] } },
    { type: 'agent/inbox/spliced', data: { inserted: [{ ...carrier('exec-running', 'live'), meta: { 'dsh-build/shell': { ...carrier('exec-running', 'live').meta['dsh-build/shell'], state: 'running' } } }] } },
  ];
  const facts = shellSearchFactsOf(events as never);
  assert.deepEqual(facts.map((fact) => fact.executionId), ['exec-a', 'exec-b']);
  assert.equal(facts[0]?.text, 'alpha', 'each fact keeps only its own carrier text');
});

test('shell literal query mirrors the official filter: trim/whitespace/case/escape', () => {
  assert.equal(compileShellLiteralQuery('  ALPHA   beta ')?.test('alpha\nbeta'), true);
  assert.equal(compileShellLiteralQuery('a.b')?.test('a.b'), true);
  assert.equal(compileShellLiteralQuery('a.b')?.test('axb'), false, 'regex metacharacters are literal');
  assert.equal(compileShellLiteralQuery('   '), null);
});

test('mergeShellSearchHits: official wins, dedupes delivered sessions, no cross-execution phrase', () => {
  const official = [{ sessionId: 'delivered', snippet: 'official hit' }];
  const facts = new Map([
    ['delivered', [{ executionId: 'e1', messageId: 'm1', text: 'same delivered token' }]],
    ['shell-only', [
      { executionId: 'e2', messageId: 'm2', text: 'alpha' },
      { executionId: 'e3', messageId: 'm3', text: 'beta' },
    ]],
  ]);
  const merged = mergeShellSearchHits(official, facts, 'alpha');
  assert.deepEqual(merged[0], official[0], 'official item unchanged');
  assert.deepEqual(merged.map((item) => item.sessionId), ['delivered', 'shell-only']);
  assert.match(merged[1]?.snippet ?? '', /alpha/);
  assert.deepEqual(
    mergeShellSearchHits(official, facts, 'alpha beta').map((item) => item.sessionId),
    ['delivered'],
    'phrase must not be assembled across two executions',
  );
  assert.deepEqual(
    mergeShellSearchHits(official, facts, 'same delivered token').map((item) => item.sessionId),
    ['delivered'],
    'a delivered session is not added a second time',
  );
  assert.deepEqual(mergeShellSearchHits(official, undefined, 'alpha'), official);
});


function loggerStub(): Logger {
  return { info: () => {}, warn: () => {}, error: () => {}, debug: () => {} } as unknown as Logger;
}

interface SearchHarness {
  ctx: Context;
  state: RuntimeState;
  pushed: PresentationEvent[];
  searches: string[];
}

function makeHarness(
  search:
    | ((
        query: string,
        signal?: AbortSignal,
        cursor?: string,
      ) => Promise<{ items: readonly unknown[]; nextCursor?: string }>)
    | undefined,
): SearchHarness {
  const pushed: PresentationEvent[] = [];
  const searches: string[] = [];
  const native: NativeBinding = {
    startTui: () => {},
    pushEvents: (batch) => pushed.push(...batch),
    dispose: () => {},
  };
  const ctx = {
    get: (name: string): unknown => {
      if (name !== 'sessionQuery') return undefined;
      if (search === undefined) return {};
      return {
        searchSessions: async (
          request: { query: string; cursor?: string },
          exec?: { signal?: AbortSignal },
        ) => {
          searches.push(request.query);
          return search(request.query, exec?.signal, request.cursor);
        },
      };
    },
    on: () => () => false,
  } as unknown as Context;
  const state = {
    disposed: false,
    inputStopped: false,
    resyncRequested: false,
    sessions: null,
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
    settingsScope: 'user',
    settingsRevision: 0,
    resumePickerRevision: 5,
    resumePickerFrameRevision: 0,
    resumePickerWatch: null,
    resumeSearch: null,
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
    lastSeq: 0,
    snapshotBuilder: null,
    disposeSnapshotTimer: null,
    workSurfaces: null,
    submitLane: new SubmitLane(),
    queueProjection: new SubmissionQueueProjection(),
    fileReferenceQuery: null,
    transitionCoordinator: new AgentTransitionCoordinator(),
  } as unknown as RuntimeState;
  adoptLegacyWindow(state);
  return { ctx, state, pushed, searches };
}

const config = { batchDelayMs: 1 } as unknown as PluginConfig;
const tick = (): Promise<void> => new Promise((resolve) => setTimeout(resolve, 0));

test('resume-search：立刻回 building 帧，成功后回 items 并清 building', async () => {
  const harness = makeHarness(async () => ({
    items: [{ header: { id: 'real-1' }, bestMatch: { snippet: '片段' } }],
  }));
  handleAction(harness.ctx, config, harness.state, loggerStub(), {
    type: 'resume-search',
    query: 'flaky',
    revision: 5,
  } as TuiAction);
  const first = harness.pushed[0]!.payload as { building?: boolean; query: string; items?: unknown[] };
  assert.equal(first.building, true, '先给 loading（首次搜索要建索引）');
  assert.equal(first.query, 'flaky');
  assert.deepEqual(first.items ?? [], []);
  await tick();
  const last = harness.pushed.at(-1)!.payload as { items: unknown[]; building?: boolean };
  assert.deepEqual(last.items, [{ sessionId: 'real-1', snippet: '片段' }]);
  assert.notEqual(last.building, true, '结果帧不再是 building');
  assert.deepEqual(harness.searches, ['flaky']);
});

test('resume-search：revision 过期 → 零搜索、零回推（面板已换）', async () => {
  const harness = makeHarness(async () => ({ items: [] }));
  handleAction(harness.ctx, config, harness.state, loggerStub(), {
    type: 'resume-search',
    query: 'flaky',
    revision: 4,
  } as TuiAction);
  await tick();
  assert.deepEqual(harness.searches, []);
  assert.equal(harness.pushed.length, 0);
});

test('resume-search：空 query 不发搜索，回一帧清空结果', async () => {
  const harness = makeHarness(async () => ({ items: [] }));
  handleAction(harness.ctx, config, harness.state, loggerStub(), {
    type: 'resume-search',
    query: '   ',
    revision: 5,
  } as TuiAction);
  await tick();
  assert.deepEqual(harness.searches, []);
  const payload = harness.pushed.at(-1)!.payload as { items: unknown[]; building?: boolean };
  assert.deepEqual(payload.items, []);
  assert.notEqual(payload.building, true);
});

test('resume-search：搜索失败 → error 帧（本地标题过滤兜底，列表不消失）', async () => {
  const harness = makeHarness(async () => {
    throw new Error('SESSION_QUERY_SEARCH_DISABLED');
  });
  handleAction(harness.ctx, config, harness.state, loggerStub(), {
    type: 'resume-search',
    query: 'flaky',
    revision: 5,
  } as TuiAction);
  await tick();
  const payload = harness.pushed.at(-1)!.payload as { error?: string; items: unknown[] };
  assert.deepEqual(payload.items, []);
  assert.match(payload.error ?? '', /只按标题匹配/);
});

test('resume-search：自动翻页把 nextCursor 翻完（结果始终是一帧）', async () => {
  const pages: Array<string | undefined> = [];
  const harness = makeHarness(async (_query, _signal, cursor) => {
    pages.push(cursor);
    if (cursor === undefined) {
      return { items: [{ header: { id: 'a' }, bestMatch: { snippet: 'p1' } }], nextCursor: 'c1' };
    }
    return { items: [{ header: { id: 'b' }, bestMatch: { snippet: 'p2' } }] };
  });
  handleAction(harness.ctx, config, harness.state, loggerStub(), {
    type: 'resume-search',
    query: 'flaky',
    revision: 5,
  } as TuiAction);
  await tick();
  await tick();
  const frames = harness.pushed
    .map((event) => event.payload as { items?: Array<{ sessionId: string }> })
    .filter((payload) => (payload.items?.length ?? 0) > 0);
  assert.equal(frames.length, 1, '翻页结果合并成一帧（不再有中间帧）');
  assert.deepEqual(frames[0]!.items?.map((item) => item.sessionId), ['a', 'b']);
  assert.deepEqual(pages, [undefined, 'c1'], '第二页带上游标');
  assert.equal(harness.searches.length, 2);
});

test('resume-search：官方成功后合流 Shell 事实；官方失败不被本地命中掩盖', async () => {
  const facts = new Map([
    ['shell-only', [{ executionId: 'e1', messageId: 'm1', text: 'shell body token' }]],
  ]);
  const ok = makeHarness(async () => ({ items: [] }));
  ok.state.resumeSearch = { query: 'token', revision: 5, controller: new AbortController() } as never;
  await runResumeSearch(ok.ctx, ok.state, loggerStub(), 'token', 5, new AbortController().signal, facts);
  const okPayload = ok.pushed.at(-1)!.payload as { items: Array<{ sessionId: string; snippet: string }>; error?: string };
  assert.equal(okPayload.error, undefined);
  assert.deepEqual(okPayload.items.map((item) => item.sessionId), ['shell-only']);

  const failed = makeHarness(async () => {
    throw new Error('SESSION_QUERY_SEARCH_DISABLED');
  });
  failed.state.resumeSearch = { query: 'token', revision: 5, controller: new AbortController() } as never;
  await runResumeSearch(failed.ctx, failed.state, loggerStub(), 'token', 5, new AbortController().signal, facts);
  const failedPayload = failed.pushed.at(-1)!.payload as { items: unknown[]; error?: string };
  assert.deepEqual(failedPayload.items, [], 'local Shell hits must not mask an official failure');
  assert.match(failedPayload.error ?? '', /只按标题匹配/);
});

test('resume-search：组合里没有搜索服务 → 明确降级而非静默', async () => {
  const harness = makeHarness(undefined);
  handleAction(harness.ctx, config, harness.state, loggerStub(), {
    type: 'resume-search',
    query: 'flaky',
    revision: 5,
  } as TuiAction);
  await tick();
  const payload = harness.pushed.at(-1)!.payload as { error?: string };
  assert.match(payload.error ?? '', /不可用/);
});

test('resume-search：新查询 abort 旧查询，旧结果被丢弃（stale drop）', async () => {
  let resolveFirst: ((value: { items: readonly unknown[] }) => void) | undefined;
  const harness = makeHarness((query, signal) => {
    if (query === 'first') {
      return new Promise((resolve) => {
        resolveFirst = resolve;
        signal?.addEventListener('abort', () => resolve({ items: [{ header: { id: 'stale' } }] }));
      });
    }
    return Promise.resolve({ items: [{ header: { id: 'second' }, bestMatch: { snippet: 'v2' } }] });
  });
  const action = (query: string): TuiAction =>
    ({ type: 'resume-search', query, revision: 5 }) as TuiAction;
  handleAction(harness.ctx, config, harness.state, loggerStub(), action('first'));
  handleAction(harness.ctx, config, harness.state, loggerStub(), action('second'));
  resolveFirst?.({ items: [{ header: { id: 'stale' } }] });
  await tick();
  await tick();
  const results = harness.pushed
    .map((event) => event.payload as { query: string; items: Array<{ sessionId: string }> })
    .filter((payload) => payload.items.length > 0);
  assert.deepEqual(results.map((payload) => payload.query), ['second'], '旧查询的结果永远不回推');
  assert.deepEqual(results[0]!.items, [{ sessionId: 'second', snippet: 'v2' }]);
});

test('a superseded search cannot publish a final for the same query and revision', async () => {
  let finishFirst!: () => void;
  const gate = new Promise<void>(resolve => { finishFirst = resolve; });
  let calls = 0;
  const harness = makeHarness(async () => {
    if (++calls === 1) {
      await gate;
      return { items: [{ header: { id: 'superseded' } }] };
    }
    return { items: [{ header: { id: 'latest' } }] };
  });
  const action = { type: 'resume-search', query: 'needle', revision: 5 } satisfies TuiAction;
  handleAction(harness.ctx, config, harness.state, loggerStub(), action);
  handleAction(harness.ctx, config, harness.state, loggerStub(), action);
  await tick();
  finishFirst();
  await tick();
  const replies = harness.pushed.map(event => event.payload as { building?: boolean; items: { sessionId: string }[] });
  assert.deepEqual(replies.map(reply => reply.building || reply.items.map(item => item.sessionId)), [true, true, ['latest']]);
});
