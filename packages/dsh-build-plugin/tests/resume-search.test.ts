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
import { searchSessionIds } from '../src/runtime/resume-scope.js';
import { streamResumeSearch, type SearchSnapshot } from '../src/runtime/resume-search.js';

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

async function search(stream: SearchStream, opts: {
  enabled?: boolean;
  scope?: SessionId[];
  incomplete?: boolean;
  controller?: AbortController;
} = {}) {
  const ctx = {
    get(name: string) {
      assert.equal(name, 'sessionSearch');
      return {
        capabilities: () => ({ enabled: opts.enabled ?? true, indexedFields: ['prompt'], maxLimit: 2 }),
        stream,
      };
    },
    sessionQuery: { searchSessions(): never { throw new Error('unexpected old search'); } },
  } as unknown as Context;
  const frames: SearchSnapshot[] = [];
  await streamResumeSearch(ctx, 'private needle', opts.scope ?? ids, !!opts.incomplete,
    (opts.controller ?? new AbortController()).signal, frame => frames.push(frame));
  return frames;
}

test('交集先于排名和 limit，按 ID 合并各批，续查排除已见会话且不覆盖配置字段', async () => {
  const scope = searchSessionIds(ids.map(sessionId => ({ sessionId })), ['one', 'two', 'three', 'foreign', 'two']);
  const calls: SessionSearchQuery[] = [];
  const continuations: (boolean | undefined)[] = [];
  const frames = await search(async function* (request, options) {
    calls.push(request);
    continuations.push(options.continuation);
    if (!options.continuation) {
      yield batch('one', 'foreign');
      yield batch('one', 'two');
      yield { ...done, hasMore: true };
    } else {
      yield batch('three');
      yield done;
    }
  }, { scope });
  assert.deepEqual(calls, [[], ['one', 'two']].map(excludeSessionIds => ({
    query: 'private needle', limit: 2, includeSessionIds: ids, excludeSessionIds,
  })));
  assert.deepEqual(continuations, [undefined, true]);
  assert.deepEqual(frames.map(frame => frame.items.map(item => item.sessionId)), [
    [], ['one'], ['one', 'two'], ids, ids,
  ]);
  assert.equal(frames[3]?.building, true);
  assert.equal(frames[4]?.building, undefined);
  assert.equal(frames[4]?.items[2]?.snippet, 'snippet-three');
});

test('空范围不扩大查询，关闭服务、索引缺口、失败、索引中和确实无命中分别呈现', async () => {
  let calls = 0;
  async function* empty() { calls++; yield done; }
  assert.deepEqual(await search(empty, { scope: [] }), [{ items: [] }]);
  assert.match((await search(empty, { scope: [], incomplete: true }))[0]!.error!, /范围/);
  assert.match((await search(empty, { enabled: false })).at(-1)!.error!, /不可用/);
  assert.equal(calls, 0);
  assert.deepEqual((await search(empty)).at(-1), { items: [] });
  for (const [state, explanation] of [['settled', /未收录/], ['failed', /失败/], ['indexing', /索引/]] as const) {
    const frames = await search(async function* () {
      yield batch('two');
      yield { ...done, complete: false, progress: { state } };
    });
    assert.match(frames.at(-1)!.error!, explanation);
    assert.equal(frames.at(-1)?.items[0]?.sessionId, 'two');
  }
});

test('部分结果后异常或缺失 done 保留结果并隐藏提供方的查询和原错误', async () => {
  for (const throws of [false, true]) {
    const frames = await search(async function* () {
      yield batch('one');
      if (throws) throw new Error('private needle / sensitive data');
    });
    assert.match(frames.at(-1)!.error!, /失败/);
    assert.equal(frames.at(-1)?.items.length, 1);
    assert.doesNotMatch(JSON.stringify(frames), /private needle|sensitive/);
  }
});

test('续查无进展时明确告知仍有匹配，取消后迟到帧零回推', async () => {
  const noProgress = await search(async function* () { yield { ...done, hasMore: true }; });
  assert.match(noProgress.at(-1)!.error!, /未显示/);
  const controller = new AbortController();
  const frames = await search(async function* () {
    yield batch('one');
    controller.abort();
    yield batch('two');
    yield done;
  }, { controller });
  assert.deepEqual(frames.map(frame => frame.items.length), [0, 1]);
});

test('真实 SQLite 索引只在配置包含工具结果时默认命中 8041，手动 Shell 不参与补搜', async t => {
  const host = createRequire(resolve('../../scripts/host/package.json'));
  const provider = host('@deepseek-ai/dsh-session-search-sqlite').default;
  const sessionId = SessionId('example');
  const header = buildSessionHeader(sessionId);
  const record = { header, revision: '1' };
  const manual = {
    ...createUserMessage({ source: { kind: 'dsh-build' }, content: [{ type: 'text', text: 'shell-only' }] }),
    meta: { 'dsh-build/shell': {
      version: 1, executionId: 'exec', submissionId: 'submission', state: 'success',
      cwd: '/work', command: 'echo shell-only', exitCode: 0, stdout: 'shell-only',
    } },
  };
  const events = [
    { type: 'agent/inbox/spliced', data: { target: 'next-step', start: 0, inserted: [manual] } },
    { type: 'user/message', data: manual },
    { type: 'user/message', data: createUserMessage({
      source: { kind: 'user' }, content: [{ type: 'text', text: 'ordinary input' }],
    }) },
    { type: 'tool/result', data: { message: { content: [{ type: 'text', text: 'result 8041' }] } } },
  ].map((event, seq) => ({ ...event, seq, time: seq + 1 }));
  assert.equal(hasShellRecord(events), true);
  for (const [config, defaultHits, explicitHits] of [
    [{}, 0, 0],
    [{ indexToolResults: true }, 0, 1],
    [{ indexToolResults: true, defaultFields: ['prompt', 'tool-result'] }, 1, 1],
  ] as const) {
    const ctx = new Context();
    t.after(() => ctx.fiber.dispose());
    ctx.provide('sessionPersistence', {
      drainFlushed() {},
      list: async () => [record],
      stat: async () => record,
      open: async () => ({ inheritedEventCount: 0, read: async () => ({ events }), close() {} }),
    });
    ctx.provide('sessionQuery', { searchSessions(): never { throw new Error('legacy search'); } });
    await ctx.plugin(provider, { indexPath: ':memory:', warmup: false, ...config });
    const count = async (query: string) => {
      const frames: SearchSnapshot[] = [];
      await streamResumeSearch(ctx, query, [sessionId], false, AbortSignal.timeout(5_000), frame => frames.push(frame));
      const last = frames.at(-1)!;
      assert.equal(last.error, undefined);
      assert.equal(last.building, undefined);
      return last.items.length;
    };
    assert.equal(await count('ordinary'), 1);
    assert.equal(await count('shell-only'), 0);
    assert.equal(await count('8041'), defaultHits);
    const result = await ctx.sessionSearch.search({ query: '8041', fields: ['tool-result'] });
    assert.equal(result.items.length, explicitHits);
  }
});
