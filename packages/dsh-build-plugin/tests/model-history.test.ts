import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
import { resolve } from 'node:path';
import { test, type TestContext } from 'node:test';
import { Context } from '@deepseek-ai/cordis';
import type { Agent } from '@deepseek-ai/dsh-agent';
import { createUserMessage, ToolCallId } from '@deepseek-ai/dsh-llm';
import { buildSessionHeader, SessionId, type SessionEvent } from '@deepseek-ai/dsh-session';
import Tools from '@deepseek-ai/dsh-tools';
import { setUiLocale } from '../src/i18n.js';
import { MODEL_HISTORY_TOOLS } from '../src/model-history.js';
import { PresentationProjector } from '../src/projection.js';
import { readDoctorReport } from '../src/runtime/doctor.js';
import { ToolPresenter } from '../src/tools.js';

setUiLocale('zh');
const host = createRequire(resolve('../../scripts/host/package.json'));
const bundle = '@deepseek-ai/dsh-experimental-session-search';
const prior = 'session-a1b2c3d4-older';

interface Result {
  name: string;
  callId: string;
  error?: boolean;
  errorCode?: string;
  rawContent?: unknown;
  view: {
    title: string;
    content: [{ type: 'text'; text: string }];
    sessionHistory?: { preview?: string[]; notice?: string };
  };
}

// Run the locked host's tools, workspace checks and SQLite service. Only
// storage, the caller's step boundary and prompt mounting are fixtures.
async function fixture(t: TestContext, options: {
  preset?: string; enabled?: boolean; noCwd?: boolean; noIndex?: boolean; maxLimit?: number;
} = {}) {
  const ctx = new Context();
  t.after(() => ctx.fiber.dispose());
  const enabled = options.enabled ?? true;
  const preset = options.preset ?? 'minimal';
  ctx.provide('pluginManager', { listBundles: () => [{ name: bundle, installed: true, enabled }] });
  ctx.provide('agentPresets', { presetForSession: () => preset });
  ctx.provide('systemPrompt', { tools() {}, getSectionOrder: () => 1, section: () => () => {} });
  ctx.provide('agents', { turnBoundaryOf: () => ({ lastStepStartSeq: 2 }) });
  const records = ['self', prior, 'foreign'].map(id => {
    const header = buildSessionHeader(SessionId(id), {
      cwd: id === 'foreign' ? '/one/' : id === 'self' && options.noCwd ? undefined : '/one',
      ...(id === prior && { parentSession: SessionId('foreign') }),
    });
    const events = ['first', 'second', 'third'].map((word, seq) => ({
      seq, time: seq + 1, type: 'user/message', surfaceOp: 'append',
      ...(id === prior && seq > 0 && { sourceEventSeqs: [seq - 1] }),
      ...(id === prior && seq === 2 && { surfaceOp: { op: 'replace', startSeq: 1, endSeq: 1 } }),
      data: createUserMessage({
        source: { kind: 'user' }, content: [{ type: 'text', text: `${id} ${word} apple` }],
      }),
    }));
    return { id, header, events, revision: '1', inheritedEventCount: 0, snapshotEvents: () => events };
  });
  const find = (id: string) => records.find(record => record.id === id);
  ctx.provide('sessions', { get: find, list: () => records });
  ctx.provide('sessionProjections', { register: async () => ({}) });
  ctx.provide('sessionPersistence', {
    drainFlushed() {}, list: async () => records, stat: async (id: string) => find(id),
    open: async (id: string) => ({
      inheritedEventCount: 0, read: async () => ({ events: find(id)!.events }), close() {},
    }),
  });
  await ctx.plugin(host('@deepseek-ai/dsh-session-query-sqlite').default, { path: ':memory:', openAt: 'never' });
  if (!options.noIndex) {
    await ctx.plugin(host('@deepseek-ai/dsh-session-search-sqlite').default, {
      indexPath: ':memory:', warmup: false, buildSessions: 10, queryWaitMs: 5000, defaultLimit: 1, maxLimit: options.maxLimit ?? 10,
    });
  }
  await ctx.plugin(Tools);
  const ptc = preset === 'ptc'
    ? new (host('@deepseek-ai/dsh-tool-registry-ptc').PtcToolRegistry)(ctx, { name: 'run_code' })
    : undefined;
  if (ptc) ctx.tools.setRoot(ptc);
  else host('@deepseek-ai/dsh-tool-registry-native').apply(ctx, preset === 'chat' ? { allow: ['web_fetch', 'web_search'] } : {});
  if (enabled) await ctx.plugin(host('@deepseek-ai/dsh-tool-session-query'), { maxSearchResults: 3 });

  const log: SessionEvent[] = [];
  const agent = { ctx, session: {
    ...records[0],
    append(type: string, data: unknown, opts: object) {
      const event = { type, data, seq: log.length, time: 1, ...opts } as SessionEvent;
      log.push(event);
      return event;
    },
  } } as unknown as Agent;
  const doctor = async () => {
    const report = await readDoctorReport({ ctx, agent, locale: 'zh', orca: { env: {}, home: '' } });
    const rows = report.items.filter(row => row.label.startsWith('模型历史'));
    assert.deepEqual(rows.map(row => row.label), ['组合', '预设', '注册工具', '索引'].map(key => '模型历史 · ' + key));
    return rows.map(row => row.detail);
  };
  const invoke = async (name: string, args: object) => {
    const offset = log.length;
    await ctx.tools.execute({
      agent, signal: AbortSignal.timeout(5000), log: { turn: 1, step: 1 },
      calls: [{ type: 'tool-call', name, arguments: JSON.stringify(args), id: ToolCallId('call-' + offset) }],
    });
    const events = log.slice(offset);
    const result = new PresentationProjector().fold(events, new ToolPresenter(ctx.tools, agent)).at(-1)!;
    assert.equal(result.kind, 'tool_result');
    const payload = result.payload as unknown as Result;
    assert.equal(payload.name, name);
    assert.equal(payload.callId, 'call-' + offset);
    if (payload.error) {
      const child = new PresentationProjector().fold(events).at(-1)!;
      assert.deepEqual(child.payload, payload);
    } else {
      assert.deepEqual(payload.view.content, payload.rawContent);
    }
    return payload;
  };
  return { ctx, agent, doctor, invoke, ptc, log };
}

test('/doctor separates selection, preset, actual registrations and index without issuing queries', async t => {
  for (const [enabled, preset, count] of [
    [false, 'standard', 0], [true, 'chat', 0], [true, 'minimal', 5], [true, 'ptc', 5],
  ] as const) {
    const { ctx, agent, doctor, log, ptc } = await fixture(t, { enabled, preset });
    const searchCalls = (['search', 'searchSession', 'stream'] as const).map(name => t.mock.method(ctx.sessionSearch, name));
    const queries = (['filterSessions', 'readTitleSnapshots', 'traceSession', 'traceEvent', 'readEvent',
      'searchSessions', 'searchEvents'] as const).map(name => t.mock.method(ctx.sessionQuery, name));
    const [selection, profile, tools, index] = await doctor();
    assert.match(selection!, enabled ? /已显式选用/ : /未选用.*默认关闭/);
    assert.ok(selection!.includes(bundle));
    assert.ok(profile!.startsWith(preset));
    assert.match(profile!, /chat.*minimal.*PTC.*header.cwd/);
    assert.ok(tools!.includes(count + '/5'));
    assert.match(index!, /已启用.*零查询.*sessionQuery 已挂载.*上限 10.*prompt/);
    assert.equal(Boolean(ctx.tools.getRegistration('session_search', agent)), enabled);
    if (ptc) {
      assert.deepEqual(ctx.tools.getAll(agent).map(tool => tool.name), ['run_code']);
      const scope = host('@deepseek-ai/dsh-scope').createScope(ctx, agent);
      scope.ctx.get('tools').restrict({ deny: ['session_event_read'] });
      scope.ctx.get('tools').register({ ...ctx.tools.getRegistration('session_trace'), description: 'replacement' });
      const scoped = (await doctor())[2]!;
      assert.match(scoped, /PTC 程序内 4\/5.*session_trace（作用域内另行提供）/);
      for (const name of MODEL_HISTORY_TOOLS) {
        assert.equal(scoped.includes(name), ptc.bindings(agent).some((entry: { name: string }) => entry.name === name));
      }
    }
    for (const method of [...searchCalls, ...queries]) assert.equal(method.mock.callCount(), 0);
    assert.equal(log.length, 0);
  }
});

test('session_search excludes self, uses literal cwd and the smaller limit, no follow-up on a miss or invalid filter', async t => {
  const { ctx, invoke } = await fixture(t);
  const search = t.mock.method(ctx.sessionSearch, 'search');
  const reads = t.mock.method(ctx.sessionQuery, 'readEvent');
  const events = t.mock.method(ctx.sessionSearch, 'searchSession');
  const result = await invoke('session_search', { query: 'apple' });
  assert.match(result.view.title, /命中 1 条/);
  assert.match(result.view.sessionHistory!.preview!.join(' '), /\d{4}-\d\d-\d\d · a1b2c3d4 · untitled.*1970-.*prompt.*apple/);
  assert.doesNotMatch(result.view.content[0].text, /self|foreign/);
  assert.deepEqual(search.mock.calls[0]!.arguments[0], {
    query: 'apple', scope: { kind: 'workspace', paths: ['/one'] }, excludeSessionIds: ['self'], limit: 3,
  });
  const miss = await invoke('session_search', { query: 'nothinghere' });
  assert.match(miss.view.title, /未命中/);
  assert.deepEqual(miss.view.sessionHistory?.preview, []);
  const invalid = await invoke('session_search', { query: 'apple', session_ids: [] });
  assert.equal(invalid.error, true);
  assert.equal(invalid.view.content[0].text, '未能完成检索');
  assert.doesNotMatch(JSON.stringify(invalid), /SESSION_QUERY_INVALID_FILTER|session_ids must|rawContent/);
  assert.equal(search.mock.callCount(), 2);
  assert.equal(events.mock.callCount(), 0);
  assert.equal(reads.mock.callCount(), 0);
});

test('session_event_search stops before the current step and scopes the index to one authorized session', async t => {
  const { ctx, invoke } = await fixture(t, { maxLimit: 2 });
  const search = t.mock.method(ctx.sessionSearch, 'searchSession');
  const own = await invoke('session_event_search', { query: 'apple', seq_to: 99 });
  assert.match(own.view.title, /命中 2 条.*当前步骤之前/);
  assert.equal(own.view.sessionHistory?.preview?.length, 2);
  assert.doesNotMatch(own.view.content[0].text, /third/);
  assert.deepEqual(search.mock.calls[0]!.arguments[0], { query: 'apple', sessionId: 'self', seq: { to: 1 }, limit: 2 });
  const other = await invoke('session_event_search', { session_id: prior, query: 'apple' });
  assert.match(other.view.content[0].text, /third/);
  assert.match(other.view.sessionHistory!.notice!, /上限.*缩小/);
  assert.equal(search.mock.callCount(), 2);
});

test('lineage and references stay within host output, only an explicit read projects one event JSON plus neighbor summaries', async t => {
  const { ctx, invoke } = await fixture(t, { noIndex: true });
  const reads = t.mock.method(ctx.sessionQuery, 'readEvent');
  const lineage = await invoke('session_trace', { session_id: prior });
  assert.match(lineage.view.content[0].text, /outside workspace boundary/);
  assert.doesNotMatch(lineage.view.content[0].text, /foreign/);
  const trace = await invoke('session_event_trace', { session_id: prior, seq: 1 });
  assert.match(trace.view.content[0].text, /Target: seq 1.*shadowed.*\nReplaced by: 2\nReplacement chain: 2/);
  assert.match(trace.view.content[0].text, /cited directly as sources: 0\nDirect derived events: 2/);
  assert.doesNotMatch(trace.view.content[0].text, /apple/);
  assert.equal(reads.mock.callCount(), 0);
  const read = await invoke('session_event_read', { session_id: prior, seq: 1, before: 1, after: 1 });
  assert.match(read.view.title, /一条记录.*摘要/);
  assert.equal(read.view.content[0].text.match(/"seq":/g)?.length, 1);
  assert.match(read.view.content[0].text, /"seq": 1,[\s\S]*Before:\n- seq 0[\s\S]*After:\n- seq 2/);
  assert.equal(reads.mock.callCount(), 1);
});

test('missing and out-of-scope targets have identical errors, no cwd permits only self, missing index still permits reads', async t => {
  for (const noCwd of [false, true]) {
    const { doctor, invoke } = await fixture(t, { noCwd, noIndex: true });
    const rows = await doctor();
    assert.match(rows[3]!, /不可用.*sessionQuery 已挂载/);
    if (noCwd) assert.match(rows[1]!, /仅可查本会话/);
    const failed = await invoke('session_search', { query: 'apple' });
    assert.equal(failed.view.content[0].text, noCwd ? '目标会话不可用' : '未能完成检索');
    const own = await invoke('session_event_read', { seq: 0 });
    assert.match(own.view.content[0].text, /self first apple/);
    assert.doesNotMatch(own.view.title, /摘要/);
    for (const target of noCwd ? [prior] : ['foreign', 'nonexistent']) {
      for (const [name, args] of [
        ['session_event_search', { query: 'apple' }], ['session_trace', {}],
        ['session_event_trace', { seq: 0 }], ['session_event_read', { seq: 0 }],
      ] as const) {
        const result = await invoke(name, { session_id: target, ...args });
        assert.equal(result.error, true);
        assert.equal(result.view.content[0].text, '目标会话不可用');
        assert.doesNotMatch(JSON.stringify(result), /outside|not found|UNAUTHORIZED|rawContent|errorCode/);
      }
    }
  }
});

test('partial results retain authorized hits and cap notice, partial zero does not claim absence or trigger more reads', async t => {
  const { ctx, invoke } = await fixture(t);
  const hit = {
    sessionId: SessionId(prior), createdAt: 1, title: '预算',
    match: { seq: null, field: 'title', time: 2, snippet: '保留原摘录', highlights: [] },
  } as const;
  const search = t.mock.method(ctx.sessionSearch, 'search', async () => ({
    items: [hit, { ...hit, sessionId: SessionId('foreign'), title: '越界数据' }], complete: false, hasMore: true,
  }));
  const reads = t.mock.method(ctx.sessionQuery, 'readEvent');
  const stream = t.mock.method(ctx.sessionSearch, 'stream');
  const partial = await invoke('session_search', { query: '预算' });
  assert.match(partial.view.title, /命中 1 条/);
  assert.match(partial.view.sessionHistory!.preview!.join(' '), /预算.*保留原摘录/);
  assert.match(partial.view.sessionHistory!.notice!, /索引未齐.*上限.*缩小/);
  assert.doesNotMatch(JSON.stringify(partial), /越界数据|cursor|\/resume/);
  search.mock.mockImplementation(async () => ({ items: [], complete: false, hasMore: false }));
  const zero = await invoke('session_search', { query: 'unknown' });
  assert.match(zero.view.title, /暂未命中/);
  assert.match(zero.view.sessionHistory!.notice!, /索引未齐/);
  assert.doesNotMatch(JSON.stringify(zero), /以前没聊过|当前范围未命中/);
  assert.equal(search.mock.callCount(), 2);
  assert.equal(stream.mock.callCount(), 0);
  assert.equal(reads.mock.callCount(), 0);
});

// The PTC registry augments the host's event map only when installed.
function event(seq: number, type: string, data: object): SessionEvent {
  return { seq, type, time: 200 + seq, data } as SessionEvent;
}

test('PTC subcalls use scoped presenters and independent identities, including replay without a start', () => {
  const agent = { session: { id: 'self' } } as unknown as Agent;
  const presenter = new ToolPresenter({
    get: () => undefined,
    getRegistration(name, scope) {
      assert.equal(scope, agent);
      return { presentCall: () => ({ card: 'generic', title: 'bound ' + name }) };
    },
  }, agent);
  const projector = new PresentationProjector();
  const nested = {
    name: 'session_search', arguments: { query: 'abc' }, rootCallId: 'root', parentCallId: 'root', subCallId: 'root:ptc:1',
  };
  const settlement = event(3, 'tool/ptc-dispatch', {
    ...nested, isError: false, content: [{ type: 'text', text: 'No prior session matches found.' }],
  });
  const rows = projector.fold([
    event(1, 'tool/call', { name: 'run_code', callId: 'root', arguments: '{}' }),
    event(2, 'tool/ptc-dispatch-start', nested),
    settlement,
  ], presenter);
  assert.deepEqual(rows.map(e => e.kind), ['tool_call', 'tool_call', 'tool_result']);
  assert.match(JSON.stringify(rows[1]!.payload), /bound session_search/);
  const result = rows[2]!.payload as unknown as Result;
  assert.equal(result.callId, nested.subCallId);
  assert.match(result.view.title, /当前范围未命中/);
  assert.equal(presenter.nameForCall('root'), 'run_code');
  assert.equal(presenter.nameForCall(nested.subCallId), 'tool');
  assert.deepEqual(new PresentationProjector().project(settlement), rows[2]);
  const other = event(4, 'tool/ptc-dispatch', { ...nested, name: 'custom' });
  assert.equal(projector.project(other, presenter).kind, 'tool/ptc-dispatch');
});

test('PTC redacts both the binding failure and its matching wrapper, preserving unrelated exceptions and calls', () => {
  const reason = 'session target is outside the caller workspace';
  const wrapped = 'Error: code run failed (exception): ToolCallError: ' + reason + '\n    at bindingFailure (private)';
  const outer = (callId: string, text: string, code: unknown) => event(3, 'tool/result', {
    message: { toolCallId: callId, isError: true, content: [{ type: 'text', text }] },
    error: { name: 'CodeRunFailedError', code, reason: 'private cause' },
    meta: { output: 'private capture' },
  });
  for (const presenter of [undefined, new ToolPresenter(undefined, undefined)]) {
    const projector = new PresentationProjector();
    const rows = projector.fold([
      event(1, 'tool/call', { name: 'run_code', callId: 'root', arguments: '{}' }),
      event(2, 'tool/ptc-dispatch', {
        name: 'session_event_read', subCallId: 'root:ptc:1', rootCallId: 'root', parentCallId: 'root',
        isError: true, arguments: { seq: 0 }, content: [{ type: 'text', text: 'Error: ' + reason }],
        meta: { original: reason }, error: { name: 'HarnessError', code: 'SESSION_QUERY_TOOL_UNAUTHORIZED', reason },
      }),
      outer('root', wrapped, 'CODE_RUN_FAILED'),
    ], presenter);
    for (const row of rows.slice(1)) {
      assert.match(JSON.stringify(row), /目标会话不可用/);
      assert.doesNotMatch(JSON.stringify(row), /outside|UNAUTHORIZED|private|rawMeta|errorCode/);
    }
    for (const code of ['TOOL_ABORTED', 'UNKNOWN_FAILURE', undefined, 42, {}, 'CODE_RUN_FAILED']) {
      const text = code === 'CODE_RUN_FAILED' ? 'Error: code run failed (exception): IOError: private' : wrapped;
      const unknown = projector.project(outer('root', text, code), presenter);
      assert.match(JSON.stringify(unknown), /未能完成检索/);
      assert.doesNotMatch(JSON.stringify(unknown), /private|rawContent|rawMeta|errorCode|errorName|reason/);
    }
    assert.match(JSON.stringify(projector.project(outer('unrelated', wrapped, 'CODE_RUN_FAILED'), presenter)), /bindingFailure/);
    const caught = projector.project(event(4, 'tool/result', {
      message: { toolCallId: 'root', isError: false, content: [{ type: 'text', text: 'caught, valid output' }] },
    }), presenter);
    assert.match(JSON.stringify(caught), /caught, valid output/);
  }
});

test('malformed dispatches never publish a raw frame or lose the outer failure', () => {
  for (const tools of [undefined, new ToolPresenter(undefined, undefined)]) {
    for (const subCallId of [undefined, '', '   ', 4, 'nested']) {
      for (const isError of [false, true, undefined]) {
        const data = {
          name: 'session_search', subCallId, rootCallId: 'root', isError,
          arguments: { query: 'private' }, content: [{ type: 'text', text: 'private' }],
          error: { code: 'SESSION_QUERY_SESSION_NOT_FOUND', reason: 'private' }, meta: { path: 'private' },
        };
        const projector = new PresentationProjector();
        const rows = projector.fold([
          event(1, 'tool/call', { name: 'run_code', callId: 'root', arguments: '{}' }),
          event(2, 'tool/ptc-dispatch', data),
          event(3, 'tool/result', { message: { toolCallId: 'root', content: data.content, isError: true } }),
        ], tools);
        assert.deepEqual(rows.map(r => [r.seq, r.kind]), [[1, 'tool_call'], [2, 'tool_result'], [3, 'tool_result']]);
        for (const row of rows.slice(1)) {
          assert.doesNotMatch(JSON.stringify(row), /private|rawContent|rawMeta|errorCode|errorName|reason|rootCallId/);
          assert.equal((row.payload as unknown as Result).error, true);
        }
        if (subCallId !== 'nested') {
          const start = projector.project(event(4, 'tool/ptc-dispatch-start', data), tools);
          assert.doesNotMatch(JSON.stringify(start), /private|rootCallId/);
        }
      }
    }
  }
});

test('an explicit error overrides success even on replacement and never calls the generic presenter', () => {
  let calls = 0;
  const tools = new ToolPresenter({ get: () => ({ presentResult() { calls++; return { title: 'private' }; } }) },
    { session: { id: 'self' } } as unknown as Agent);
  const p = new PresentationProjector();
  p.project(event(1, 'tool/call', { name: 'session_trace', callId: 'q', arguments: '{}' }), tools);
  const failure = (code: string) => p.project({
    ...event(3, 'tool/result', {
      message: { toolCallId: 'q', isError: false, content: [{ type: 'text', text: 'private' }] },
      error: { code, reason: 'private' }, meta: { path: 'private' },
    }), surfaceOp: { op: 'replace', startSeq: 2, endSeq: 2 },
  } as SessionEvent, tools);
  const missing = failure('SESSION_QUERY_SESSION_NOT_FOUND');
  assert.deepEqual(missing, failure('SESSION_QUERY_TOOL_UNAUTHORIZED'));
  assert.equal(calls, 0);
  assert.deepEqual(missing.surfaceOp, { op: 'replace', startSeq: 2, endSeq: 2 });
  assert.deepEqual(missing.payload, {
    name: 'session_trace', callId: 'q', error: true, isError: true,
    view: { card: 'generic', title: 'session_trace', content: [{ type: 'text', text: '目标会话不可用' }] },
  });
});

test('unknown failures from all history tools suppress raw fields with and without a presenter', () => {
  for (const tools of [undefined, new ToolPresenter(undefined, undefined)]) {
    for (const name of MODEL_HISTORY_TOOLS) {
      for (const code of ['SQLITE_CANTOPEN', undefined]) {
        const rows = new PresentationProjector().fold([
          event(1, 'tool/call', { name, callId: 'read', arguments: '{}' }),
          event(2, 'tool/result', {
            message: { toolCallId: 'read', isError: true, content: [
              { type: 'text', text: 'Error: session search index is unavailable: private/index.sqlite' },
            ] },
            meta: { path: 'private' }, error: { name: 'FileError', code, reason: 'private cause' },
          }),
        ], tools);
        const failure = rows[1]!.payload as unknown as Result;
        assert.equal(failure.error, true);
        assert.equal(failure.view.content[0].text, '未能完成检索');
        assert.doesNotMatch(JSON.stringify(failure), /private|SQLITE|rawContent|rawMeta|reason|errorCode|errorName/);
      }
    }
  }
});

test('an unmapped error code cannot bypass a recognized history access refusal', () => {
  for (const tools of [undefined, new ToolPresenter(undefined, undefined)]) {
    const projector = new PresentationProjector();
    const rows = projector.fold([
      event(1, 'tool/call', { name: 'session_event_read', callId: 'read', arguments: '{}' }),
      event(2, 'tool/result', {
        message: { toolCallId: 'read', isError: true,
          content: [{ type: 'text', text: 'Error: session target is outside the caller workspace' }] },
        error: { name: 'ToolError', code: 'WRAPPED_ERROR' },
      }),
    ], tools);
    assert.match(JSON.stringify(rows.at(-1)), /目标会话不可用/);
    assert.doesNotMatch(JSON.stringify(rows.at(-1)), /outside|WRAPPED_ERROR/);
  }
});

test('a detached error can identify the history service by code alone, never by matching unrelated text', () => {
  const message = { toolCallId: 'unknown', isError: true, content: [{ type: 'text', text: 'Error: session was not found' }] };
  for (const tools of [undefined, new ToolPresenter(undefined, undefined)]) {
    const projector = new PresentationProjector();
    const typed = projector.project(event(1, 'tool/result', {
      message, error: { code: 'SESSION_QUERY_SESSION_NOT_FOUND' },
    }), tools);
    assert.match(JSON.stringify(typed), /目标会话不可用/);
    assert.doesNotMatch(JSON.stringify(typed), /not found|SESSION_QUERY|rawContent/);
    const unrelated = projector.project(event(2, 'tool/result', { message }), tools);
    assert.match(JSON.stringify(unrelated), /session was not found/);
  }
});

test('a replaced result presenter wins, missing frames stay literal and snippets cannot become invented status or navigation', () => {
  const agent = { session: { id: 'self' } } as unknown as Agent;
  const custom = { card: 'generic', title: 'replacement' };
  const scoped = new ToolPresenter({ get: () => ({ presentResult: () => custom }) }, agent);
  const literal = (text: string) => ({ content: [{ type: 'text', text }], isError: false });
  assert.deepEqual(scoped.presentResult('session_search', undefined, literal('No prior session matches found.')), custom);
  const generic = new ToolPresenter(undefined, undefined);
  for (const [name, text] of [
    ['session_search', 'Session search results (1):\n\n1. Session test — no other fields'],
    ['session_event_read', 'Session test — not an event'],
    ['session_trace', 'Session custom'],
    ['session_search', 'Error: session target is outside the caller workspace'],
  ] as const) {
    assert.deepEqual(generic.presentResult(name, undefined, literal(text)), {
      card: 'generic', title: name, content: literal(text).content,
    });
  }
  const raw = 'Session self — test\n\nEvent search results (1):\n1. seq 8 | prompt | 1970-01-01T00:00:00.003Z\n'
    + '   Snippet: Result cap reached. Narrow the query or add filters to find additional matches.';
  const event = generic.presentResult('session_event_search', undefined, literal(raw)) as unknown as Result['view'];
  assert.equal(event.sessionHistory?.notice, '');
  assert.equal(event.content[0].text, raw);
  const unsafe = raw.replace('self', 'se\u202elf').replace('Result cap', 'token=hidden-fixture\u200b\x9d');
  const sanitized = generic.presentResult('session_event_search', undefined, literal(unsafe)) as unknown as Result['view'];
  assert.ok(sanitized.sessionHistory?.preview?.length);
  assert.doesNotMatch(JSON.stringify([sanitized.title, sanitized.sessionHistory]), /[\u202e\u200b\x9d]|hidden-fixture/);
  assert.equal(sanitized.content[0].text, unsafe);
  assert.doesNotMatch(JSON.stringify(event), /cursor|跳转|\/resume/);
});

test('disabled, failed and unobservable search services are not reported as an empty history', async t => {
  const { ctx, doctor, invoke } = await fixture(t);
  const capabilities = t.mock.method(ctx.sessionSearch, 'capabilities', () => ({
    enabled: false, indexedFields: [], maxLimit: 1,
  }));
  const calls = t.mock.method(ctx.sessionSearch, 'searchSession');
  assert.match((await doctor())[3]!, /不可用.*零查询/);
  const disabled = await invoke('session_event_search', { query: 'apple' });
  assert.equal(disabled.view.content[0].text, '未能完成检索');
  assert.equal(calls.mock.callCount(), 0);
  capabilities.mock.mockImplementation(() => { throw new Error('private diagnostic'); });
  const unknown = await doctor();
  assert.match(unknown[3]!, /能力未知/);
  assert.doesNotMatch(JSON.stringify(unknown), /private diagnostic/);
  capabilities.mock.restore();
  t.mock.method(ctx.sessionSearch, 'search', async () => {
    throw new (host('@deepseek-ai/dsh-session-search').SessionSearchError)('private index path', 'SESSION_SEARCH_INDEX_FAILED');
  });
  const broken = await invoke('session_search', { query: 'apple' });
  assert.equal(broken.view.content[0].text, '未能完成检索');
  assert.doesNotMatch(JSON.stringify(broken), /private index path|rawContent|errorCode/);
  calls.mock.mockImplementation(async () => ({
    sessionId: SessionId(prior), cwd: '/one/', items: [], hasMore: false, complete: true,
  }));
  const stale = await invoke('session_event_search', { session_id: prior, query: 'apple' });
  assert.equal(stale.view.content[0].text, '目标会话不可用');
});
