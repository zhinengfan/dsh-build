import assert from 'node:assert/strict';
import test from 'node:test';
import { createRequire } from 'node:module';
import { resolve } from 'node:path';
import { Context } from '@deepseek-ai/cordis';
import { createUserMessage } from '@deepseek-ai/dsh-llm';
import { buildSessionHeader, SessionId } from '@deepseek-ai/dsh-session';
import type { SessionSearchOptions, SessionSearchQuery, SessionSearchStreamFrame } from '@deepseek-ai/dsh-session-search';
import { hasShellRecord } from '../src/runtime/shell-exit.js';
import { setUiLocale } from '../src/i18n.js';
import { resolveResumeScopes, searchSessionIds } from '../src/runtime/resume-scope.js';
import { ResumeSearch, type SearchSnapshot } from '../src/runtime/resume-search.js';

setUiLocale('zh');
type SearchStream = (request: SessionSearchQuery, options: SessionSearchOptions) => AsyncIterable<SessionSearchStreamFrame>;
const ids = ['one', 'two', 'three'].map(id => SessionId(id));
const done = { type: 'done', complete: true, hasMore: false } as const;
const batch = (...names: string[]): SessionSearchStreamFrame => ({
  type: 'matches',
  items: names.map(name => ({
    sessionId: SessionId(name), createdAt: 1,
    match: { field: 'prompt', seq: null, time: 2, snippet: 'snippet-' + name, highlights: [] },
  })),
});

function search(stream: SearchStream, opts: {
  enabled?: boolean;
  fields?: string[];
  limit?: number;
  scope?: SessionId[];
  exclude?: SessionId[];
  incomplete?: boolean;
  controller?: AbortController;
} = {}) {
  const ctx = {
    get(name: string) {
      assert.equal(name, 'sessionSearch');
      return {
        capabilities: () => ({
          enabled: opts.enabled ?? true, indexedFields: opts.fields ?? ['prompt'], maxLimit: opts.limit ?? 2,
        }),
        stream,
      };
    },
  } as unknown as Context;
  const frames: SearchSnapshot[] = [];
  const read = new ResumeSearch(ctx, {
    query: 'private needle', includeSessionIds: opts.scope ?? ids, excludeSessionIds: opts.exclude ?? [],
  }, !!opts.incomplete, (opts.controller ?? new AbortController()).signal, frame => frames.push(frame));
  return { read, frames, last: () => frames.at(-1)! };
}

test('先限定候选，等待用户续查，排除原集合和已见会话，整表按首次到达顺序去重', async () => {
  const scope = searchSessionIds(ids.map(sessionId => ({ sessionId })), ['one', 'two', 'three', 'foreign', 'two']);
  const calls: SessionSearchQuery[] = [];
  const continuations: (boolean | undefined)[] = [];
  const { read, frames, last } = search(async function* (request, options) {
    calls.push(request);
    continuations.push(options.continuation);
    if (!options.continuation) {
      yield batch('two', 'foreign');
      yield batch('two', 'one');
      yield { ...done, hasMore: true };
    } else {
      yield batch('one', 'three');
      yield done;
    }
  }, { scope, exclude: [SessionId('muted')] });
  await read.read();
  assert.equal(calls.length, 1);
  assert.equal(last().hasMore, true);
  assert.equal(last().complete, true);
  await Promise.all([read.read('more'), read.read('more')]);
  await read.read('more');
  assert.deepEqual(calls, [['muted'], ['muted', 'two', 'one']].map(excludeSessionIds => ({
    query: 'private needle', limit: 2, includeSessionIds: ids, excludeSessionIds,
  })));
  assert.deepEqual(continuations, [undefined, true]);
  assert.deepEqual(frames.map(frame => frame.items.map(item => item.sessionId)), [
    [], ['two'], ['two', 'one'], ['two', 'one'], ['two', 'one', 'three'], ['two', 'one', 'three'],
  ]);
  assert.equal(last().building, undefined);
  assert.equal(last().items[2]?.snippet, 'snippet-three');
});

test('空范围不扩大查询，未齐范围不冒充完整，关闭、空字段、非法上限不发全文请求', async () => {
  let calls = 0;
  async function* empty() { calls++; yield done; }
  for (const incomplete of [false, true]) {
    const { read, last } = search(empty, { scope: [], incomplete });
    await read.read();
    assert.deepEqual(last(), { items: [], complete: true, hasMore: false, ...(incomplete ? { scopeIncomplete: true } : {}) });
  }
  for (const opts of [{ enabled: false }, { fields: [] }, { limit: 0 }, { limit: 1.5 }]) {
    const { read, last } = search(empty, opts);
    await read.read();
    assert.match(last().error!, /不可用.*标题.*ID/);
  }
  assert.equal(calls, 0);
  const { read, last } = search(empty);
  await read.read();
  assert.deepEqual(last(), { items: [], complete: true, hasMore: false });
});

test('缺口、失败、覆盖未知保留已有命中，均不后台复查', async () => {
  for (const [state, explanation] of [['settled', /未收录/], ['failed', /失败/], [undefined, /覆盖未知/]] as const) {
    let calls = 0;
    const { read, last } = search(async function* () {
      calls++;
      yield batch('two');
      yield { ...done, complete: false, ...(state ? { progress: { state } } : {}) };
    });
    await read.read();
    await read.read('retry');
    assert.equal(calls, 1);
    assert.match(last().error!, explanation);
    assert.equal(last().items[0]?.sessionId, 'two');
    assert.equal(last().retryAfterMs, undefined);
  }
});

test('复查仅限建立中，沿用本批起始排除集，退避次数有限且不伪造计数', async () => {
  const requests: SessionSearchQuery[] = [];
  const { read, last } = search(async function* (query, opts) {
    requests.push(query);
    assert.equal(opts.continuation, requests.length > 1 ? true : undefined);
    yield batch('two');
    yield { ...done, complete: false, hasMore: true, progress: {
      state: 'indexing', ...(requests.length > 1 ? { counts: { indexed: 2, total: 4 } } : {}),
    } };
  }, { exclude: [SessionId('one')] });
  await read.read();
  assert.equal(last().complete, false);
  assert.equal(last().hasMore, true);
  assert.equal(last().counts, undefined);
  for (const expected of [400, 1_000, 2_500]) {
    assert.equal(last().retryAfterMs, expected);
    await read.read('retry');
    assert.deepEqual(last().counts, { indexed: 2, total: 4 });
  }
  assert.equal(last().retryAfterMs, undefined);
  await read.read('retry');
  assert.equal(requests.length, 4);
  for (const query of requests) assert.deepEqual(query.excludeSessionIds, ['one']);
});

test('多页已有结果不自动复查，续查无进展就停，保留已到结果和真实覆盖', async () => {
  let calls = 0;
  const { read, last } = search(async function* () {
    calls++;
    yield batch(calls === 1 ? 'one' : 'two');
    yield { ...done, hasMore: true, complete: false, progress: { state: 'indexing' } };
  });
  await read.read();
  await read.read('more');
  assert.equal(last().retryAfterMs, undefined);
  await read.read('retry');
  assert.equal(calls, 2);
  await read.read('more');
  assert.equal(last().stalled, true);
  assert.equal(last().hasMore, true);
  assert.equal(last().complete, false);
  assert.deepEqual(last().items.map(item => item.sessionId), ['one', 'two']);
  await read.read('more');
  assert.equal(calls, 3);
});

test('部分结果后异常或缺失 done 保留结果并隐藏提供方的查询和原错误', async () => {
  for (const throws of [false, true]) {
    const { read, frames, last } = search(async function* () {
      yield batch('one');
      if (throws) throw new Error('private needle / sensitive data');
    });
    await read.read();
    assert.match(last().error!, throws ? /失败/ : /中断/);
    assert.equal(last().items.length, 1);
    assert.doesNotMatch(JSON.stringify(frames), /private needle|sensitive/);
  }
});

test('取消后迟到帧零回推', async () => {
  const controller = new AbortController();
  const { read, frames } = search(async function* () {
    yield batch('one');
    controller.abort();
    yield batch('two');
    yield done;
  }, { controller });
  await read.read();
  assert.deepEqual(frames.map(frame => frame.items.length), [0, 1]);
});

test('UTF-16 多段含 emoji，任何一段越界、重叠、乱序或拆开代理对都退回原文', async () => {
  const snippet = '甲🚀乙🔭丙';
  const good = [{ start: 1, end: 3 }, { start: 4, end: 6 }];
  for (const highlights of [
    good, [{ start: 1, end: 2 }], [{ start: 2, end: 3 }], [{ start: -1, end: 1 }],
    [...good, { start: 6, end: 8 }], [...good, { start: 5, end: 7 }], [...good].reverse(),
    [{ start: 1, end: 1 }], [{ start: 1.5, end: 3 }],
  ]) {
    const { read, last } = search(async function* () {
      yield { type: 'matches', items: [{
        sessionId: SessionId('one'), createdAt: 0,
        match: { field: 'response', time: 123, seq: null, snippet, highlights },
      }] };
      yield done;
    });
    await read.read();
    assert.deepEqual(last().items, [{
      sessionId: 'one', field: 'response', time: 123,
      ...(highlights === good ? { segments: [
        { text: '甲' }, { text: '🚀', highlight: true }, { text: '乙' }, { text: '🔭', highlight: true }, { text: '丙' },
      ] } : { snippet }),
    }]);
  }
});

test('单条片段不是字符串时跳过高亮，保留该行和同批后续命中', async () => {
  const { read, last } = search(async function* () {
    yield { type: 'matches', items: ids.map((sessionId, i) => ({
      sessionId, createdAt: 1, match: {
        field: 'prompt', seq: null, time: 2, snippet: [null, 8041, 'ok'][i] as string,
        highlights: [{ start: 0, end: 2 }],
      },
    })) };
    yield done;
  });
  await read.read();
  assert.equal(last().complete, true);
  assert.deepEqual(last().items.map(item => item.sessionId), ids);
  assert.equal(last().items[0]?.snippet, undefined);
  assert.equal(last().items[1]?.snippet, '8041');
  assert.equal(last().items[1]?.segments, undefined);
  assert.deepEqual(last().items[2]?.segments, [{ text: 'ok', highlight: true }]);
});

test('逐条返回 4096 个 ID 时首条立即发布，所有整表快照复制总量不超过 3N', async () => {
  const scope = Array.from({ length: 4096 }, (_, i) => SessionId(String(i)));
  const { read, frames, last } = search(async function* () {
    for (const id of scope) yield batch(id);
    yield done;
  }, { scope, limit: scope.length });
  await read.read();
  assert.equal(frames[1]?.items.length, 1);
  assert.deepEqual(last().items.map(item => item.sessionId), scope);
  assert.ok(frames.reduce((n, frame) => n + frame.items.length, 0) <= 3 * scope.length);
});

const host = createRequire(resolve('../../scripts/host/package.json'));
const provider = host('@deepseek-ai/dsh-session-search-sqlite').default;

async function sqliteFirstPage(ctx: Context, query: string, includeSessionIds: SessionId[]) {
  const frames: SearchSnapshot[] = [];
  const read = new ResumeSearch(ctx, { query, includeSessionIds }, false, AbortSignal.timeout(10_000), frame => frames.push(frame));
  await read.read();
  const last = () => frames.at(-1)!;
  // A query waits for one SQLite indexing slice. Advance only scheduled rechecks.
  for (let attempt = 0; attempt < 3 && last().retryAfterMs; attempt++) await read.read('retry');
  assert.equal(last().error, undefined);
  assert.equal(last().complete, true);
  if (last().items.length) assert.equal(frames.find(frame => frame.items.length)?.building, true);
  return { read, last };
}

async function sqliteSearch(ctx: Context, query: string, includeSessionIds: SessionId[]) {
  return (await sqliteFirstPage(ctx, query, includeSessionIds)).last().items;
}

test('真实 SQLite 索引只在配置包含工具结果时默认命中 8041，手动 Shell 不参与补搜', async t => {
  const sessionId = SessionId('example');
  const header = buildSessionHeader(sessionId);
  const record = { header, revision: '1' };
  const manual = {
    ...createUserMessage({ source: { kind: 'dsh-build' }, content: [{ type: 'text', text: 'shell-only linked-title' }] }),
    meta: { 'dsh-build/shell': {
      version: 1, executionId: 'exec', submissionId: 'submission', state: 'success',
      cwd: '/work', command: 'echo shell-only linked-title', exitCode: 0, stdout: 'shell-only linked-title',
    } },
  };
  const events = [
    { type: 'agent/inbox/spliced', data: { target: 'next-step', start: 0, inserted: [manual] } },
    { type: 'user/message', data: manual },
    { type: 'user/message', data: createUserMessage({
      source: { kind: 'user' }, content: [{ type: 'text', text: 'ordinary input 🚀迁移脚本 与 timeout 版本1778462 路径 /foo/nested/module.ts' }],
    }) },
    { type: 'tool/result', data: { message: { content: [{ type: 'text', text: 'result 8041' }] } } },
    { type: 'session/title', data: { title: 'linked-title' } },
  ].map((event, seq) => ({ ...event, seq, time: seq + 1 }));
  assert.equal(hasShellRecord(events), true);
  const mount = async (config: { indexToolResults?: boolean; defaultFields?: readonly string[] }) => {
    const ctx = new Context();
    t.after(() => ctx.fiber.dispose());
    ctx.provide('sessionPersistence', {
      drainFlushed() {},
      list: async () => [record],
      stat: async () => record,
      open: async () => ({ inheritedEventCount: 0, read: async () => ({ events }), close() {} }),
    });
    ctx.provide('sessionQuery', { searchSessions(): never { throw new Error('legacy search'); } });
    await ctx.plugin(provider, { indexPath: ':memory:', warmup: false, queryWaitMs: 5_000, ...config });
    return ctx;
  };
  for (const [config, defaultHits, explicitHits] of [
    [{}, 0, 0],
    [{ indexToolResults: true }, 0, 1],
    [{ indexToolResults: true, defaultFields: ['title', 'prompt', 'tool-result'] }, 1, 1],
  ] as const) {
    const ctx = await mount(config);
    const query = (word: string) => sqliteSearch(ctx, word, [sessionId]);
    assert.equal(ctx.sessionSearch.capabilities().indexedFields.includes('tool-result'), explicitHits === 1);
    assert.equal((await query('ordinary'))[0]?.field, 'prompt');
    assert.equal((await query('shell-only')).length, 0);
    assert.equal((await query('linked-title'))[0]?.field, 'title');
    const tool = await query('8041');
    assert.equal(tool.length, defaultHits);
    if (defaultHits) {
      assert.equal(tool[0]?.field, 'tool-result');
      assert.equal(tool[0]?.seq, 3);
      assert.deepEqual(tool[0]?.segments?.filter(s => s.highlight), [{ text: '8041', highlight: true }]);
    }
    for (const word of ['移脚', '7784', 'o/nested/mo', '🚀迁移脚本 timeout']) {
      const hostResult = await ctx.sessionSearch.search({ query: word, includeSessionIds: [sessionId] });
      const match = hostResult.items[0]!.match;
      const hit = (await query(word))[0]!;
      assert.equal(hit.field, 'prompt');
      assert.equal(hit.time, match.time);
      assert.equal(hit.seq, match.seq);
      assert.equal(hit.segments?.map(segment => segment.text).join(''), match.snippet);
      assert.deepEqual(hit.segments?.filter(s => s.highlight).map(s => s.text),
        match.highlights.map(h => match.snippet.slice(h.start, h.end)));
      if (word.includes('🚀')) assert.equal(match.highlights.length, 2);
    }
    const result = await ctx.sessionSearch.search({ query: '8041', fields: ['tool-result'] });
    assert.equal(result.items.length, explicitHits);
  }
  const titles = await mount({ defaultFields: ['title'] });
  assert.deepEqual(await sqliteSearch(titles, 'ordinary', [sessionId]), []);
  assert.equal((await sqliteSearch(titles, 'linked-title', [sessionId]))[0]?.field, 'title');
});


test('真实 SQLite 的全局前 100 被 101 条范围外强命中占满，项目内唯一弱命中仍在首批', async t => {
  const ctx = new Context();
  t.after(() => ctx.fiber.dispose());
  const local = SessionId('inside');
  const records = [local, ...Array.from({ length: 101 }, (_, i) => SessionId('outside-' + i))]
    .map(id => ({ header: { ...buildSessionHeader(id), cwd: id === local ? '/w/main' : '/w/other' }, revision: '1' }));
  const rows = records.map(({ header }) => ({ sessionId: header.id, cwd: header.cwd }));
  const { locations } = await resolveResumeScopes({
    currentCwd: '/w/main', rows,
    resolver: { resolveMany: async paths => new Map(paths.map(dir => [dir, {
      repoStatus: 'repo' as const, dirStatus: 'dir' as const, commonDir: dir + '/.git', worktreeRoot: dir, dir,
    }])) },
  });
  const scope = searchSessionIds(rows, rows.filter((_, i) => locations[i]?.inCurrentProject).map(row => row.sessionId));
  assert.deepEqual(scope, [local]);
  ctx.provide('sessionPersistence', {
    drainFlushed() {},
    list: async () => records,
    stat: async (id: SessionId) => records.find(r => r.header.id === id),
    open: async (id: SessionId) => ({
      inheritedEventCount: 0,
      read: async () => ({ events: [{
        seq: 0, time: 1,
        ...(id === local
          ? { type: 'user/message', data: createUserMessage({
            source: { kind: 'user' }, content: [{ type: 'text', text: 'some less relevant prescopeneedlepost evidence' }],
          }) }
          : { type: 'session/title', data: { title: 'scopeneedle' } }),
      }] }),
      close() {},
    }),
  });
  await ctx.plugin(provider, {
    indexPath: ':memory:', warmup: false, queryWaitMs: 5_000, buildSessions: 128, buildSliceMs: 5_000, backgroundPauseMs: 0,
  });
  const all = rows.map(row => row.sessionId);
  const { read, last } = await sqliteFirstPage(ctx, 'scopeneedle', all);
  const first = last().items;
  assert.equal(last().hasMore, true);
  assert.equal(first.length, 100);
  assert.ok(first.every(item => item.sessionId !== local && item.field === 'title'));
  await read.read('more');
  assert.equal(last().complete, true);
  assert.equal(last().hasMore, false);
  assert.deepEqual(last().items.slice(0, 100), first);
  assert.equal(last().items.length, 102);
  assert.deepEqual(new Set(last().items.map(item => item.sessionId)), new Set(all));
  const hits = await sqliteSearch(ctx, 'scopeneedle', scope);
  assert.deepEqual(hits.map(hit => [hit.sessionId, hit.field]), [[local, 'prompt']]);
});
