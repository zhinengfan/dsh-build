/**
 * Timeline Intelligence 测试（TS 侧 envelope 增补 + durable fallback）。
 *
 * 覆盖合同 §1 与 §5：
 * - (a) PresentationEvent envelope 增补：`time` 与 `sourceEventSeqs` verbatim
 *   转发（含 absent-field 用例：非 surface 事件不携带 sourceEventSeqs，旧日志
 *   无 time 时不设置）；
 * - (b) KIND_MAP：`compaction/start|summary|end|prune` → 专用 presentation
 *   kind（snake_case，沿用 llm_retry 风格）；unknown 插件事件（如
 *   `memory/recall`）继续原样透传为 generic，绝不丢失；
 * - (c) `request/header` + `request/context` durable fallback 逻辑：live
 *   selection / 官方投影缺失时，从日志最新事件解析 model/provider/
 *   reasoningEffort 与 contextWindow 分母；absent 时隐藏（不伪造）。
 */
import { projectionRead } from './helpers/projections.js';
import { test } from 'node:test';
import assert from 'node:assert/strict';

import {
  envelopeSourceEventSeqs,
  envelopeSurfaceOp,
  toPresentationEvent,
} from '../src/event-fold.js';
import {
  latestRequestContextWindow,
  latestRequestHeaderConfig,
  RuntimeSnapshotBuilder,
} from '../src/runtime/snapshot.js';
import type {
  ProjectionsLike,
  SessionEventLike,
  SessionLike,
  StatusSnapshotPayload,
} from '../src/runtime/snapshot.js';
import type { JsonValue, PresentationEvent } from '../src/types.js';

// (a) time / sourceEventSeqs verbatim forwarding

/** Minimal lossless-JSON SessionEvent fixture（envelope + data）。 */
interface FixtureEvent {
  type: string;
  seq: number;
  time?: number;
  data: JsonValue;
  surfaceOp?: unknown;
  sourceEventSeqs?: unknown;
}

function sessionEvent(e: FixtureEvent): never {
  return e as never;
}

test('envelope：time verbatim 转发（epoch ms）', () => {
  const event = sessionEvent({
    type: 'user/message',
    seq: 1,
    time: 1700000000000,
    data: { id: 'u1', role: 'user', content: [{ type: 'text', text: 'hi' }], source: { kind: 'user' } },
  });
  const p = toPresentationEvent(event);
  assert.equal(p.time, 1700000000000, 'time 原值透传');
});

test('envelope：sourceEventSeqs verbatim 转发（surface 事件）', () => {
  const event = sessionEvent({
    type: 'assistant/message',
    seq: 7,
    time: 7,
    data: { id: 'a1', role: 'assistant', content: [], source: { kind: 'assistant' } },
    sourceEventSeqs: [2, 3, 4, 5, 6],
  });
  const p = toPresentationEvent(event);
  assert.deepEqual(p.sourceEventSeqs, [2, 3, 4, 5, 6], 'sourceEventSeqs 原值透传');
  assert.equal(p.time, 7, 'time 同时透传');
});

test('envelope：absent-field（非 surface 事件不携带 sourceEventSeqs，无 time 不设置）', () => {
  // step/start 是 log-only 事件，无 surfaceOp/sourceEventSeqs/time。
  const event = sessionEvent({ type: 'step/start', seq: 4, data: { turn: 1, step: 1 } });
  const p = toPresentationEvent(event);
  assert.equal(p.time, undefined, '无 time 字段时不设置（旧日志兼容）');
  assert.equal(p.sourceEventSeqs, undefined, '非 surface 事件不携带 sourceEventSeqs');
  assert.equal(p.surfaceOp, undefined, '非 surface 事件无 surfaceOp');
});

test('envelope：sourceEventSeqs 空数组 / 非数字 / null 均视为 absent（防御提取）', () => {
  const empty = sessionEvent({
    type: 'assistant/message',
    seq: 1,
    data: {},
    sourceEventSeqs: [],
  });
  assert.equal(envelopeSourceEventSeqs(empty), undefined, '空数组 = 不记录来源');

  const nonNumber = sessionEvent({
    type: 'assistant/message',
    seq: 2,
    data: {},
    sourceEventSeqs: [1, 'x'],
  });
  assert.equal(envelopeSourceEventSeqs(nonNumber), undefined, '含非数字 = malformed，忽略');

  const nonFinite = sessionEvent({
    type: 'assistant/message',
    seq: 5,
    data: {},
    sourceEventSeqs: [1, Infinity],
  });
  assert.equal(envelopeSourceEventSeqs(nonFinite), undefined, '含非有限数 = malformed，忽略');

  const nullSeqs = sessionEvent({
    type: 'assistant/message',
    seq: 3,
    data: {},
    sourceEventSeqs: null,
  });
  assert.equal(envelopeSourceEventSeqs(nullSeqs), undefined, 'null = absent');

  const notArray = sessionEvent({
    type: 'assistant/message',
    seq: 4,
    data: {},
    sourceEventSeqs: 'bad',
  });
  assert.equal(envelopeSourceEventSeqs(notArray), undefined, '非数组 = absent');
});

test('envelope：time 非有限数视为 absent（防御提取）', () => {
  const nan = sessionEvent({ type: 'user/message', seq: 1, time: NaN, data: {} });
  assert.equal(toPresentationEvent(nan).time, undefined, 'NaN = absent');
  const str = sessionEvent({ type: 'user/message', seq: 2, time: 'x' as unknown as number, data: {} });
  assert.equal(toPresentationEvent(str).time, undefined, '非数字 = absent');
});

// (b) compaction kinds + unknown passthrough

test('KIND_MAP：四个 compaction kind 映射（snake_case）', () => {
  const cases: [string, string][] = [
    ['compaction/start', 'compaction_start'],
    ['compaction/summary', 'compaction_summary'],
    ['compaction/end', 'compaction_end'],
    ['compaction/prune', 'compaction_prune'],
  ];
  for (const [type, kind] of cases) {
    const p = toPresentationEvent(sessionEvent({ type, seq: 1, data: {} }));
    assert.equal(p.kind, kind, `${type} → ${kind}`);
  }
});

test('KIND_MAP：Rust fold 必须区分的三个 meta 事件映射为专用 kind（R5 §5）', () => {
  const cases: [string, string][] = [
    ['request/header', 'request_header'],
    ['request/context', 'request_context'],
    ['session/end-seed', 'session_end_seed'],
  ];
  for (const [type, kind] of cases) {
    const p = toPresentationEvent(sessionEvent({ type, seq: 1, data: {} }));
    assert.equal(p.kind, kind, `${type} → ${kind}`);
  }
  // payload 仍是 verbatim data（无注入的 envelope 字段）。
  const header = toPresentationEvent(
    sessionEvent({
      type: 'request/header',
      seq: 2,
      data: { reason: 'change', header: { config: { provider: 'p', model: 'm' } } },
    }),
  );
  assert.deepEqual(header.payload, {
    reason: 'change',
    header: { config: { provider: 'p', model: 'm' } },
  });
  // 其余 meta 词汇保持 session_meta 共享桶（command/* 已有既有断言）。
  const todo = toPresentationEvent(sessionEvent({ type: 'todo/write', seq: 3, data: {} }));
  assert.equal(todo.kind, 'todo_write', 'R6 将 todo/write 提升为专用 whole-list kind');
});

test('KIND_MAP：compaction 事件 verbatim 转发 data + envelope 字段', () => {
  const summary = toPresentationEvent(
    sessionEvent({
      type: 'compaction/summary',
      seq: 10,
      time: 1700000000010,
      data: {
        compactionId: 'c1',
        summary: 'compressed',
        shadowedTokenCount: 12300,
        provider: 'deepseek',
        model: 'deepseek-chat',
        usage: { inputTokens: 500, outputTokens: 200 },
      },
    }),
  );
  assert.equal(summary.kind, 'compaction_summary');
  assert.equal(summary.time, 1700000000010);
  assert.deepEqual(summary.payload, {
    compactionId: 'c1',
    summary: 'compressed',
    shadowedTokenCount: 12300,
    provider: 'deepseek',
    model: 'deepseek-chat',
    usage: { inputTokens: 500, outputTokens: 200 },
  });

  const endWithError = toPresentationEvent(
    sessionEvent({
      type: 'compaction/end',
      seq: 11,
      time: 1700000000011,
      data: { compactionId: 'c1', error: 'rate-limited' },
    }),
  );
  assert.equal(endWithError.kind, 'compaction_end');
  assert.deepEqual(endWithError.payload, { compactionId: 'c1', error: 'rate-limited' });
});

test('KIND_MAP：unknown 插件事件继续原样透传为 generic（PRD §11）', () => {
  const p = toPresentationEvent(
    sessionEvent({
      type: 'memory/recall',
      seq: 99,
      time: 1700000000099,
      data: { id: 'm1', query: 'recall' },
    }),
  );
  // 原事件类型保留在 kind，Rust Generic 节点可标题 `memory/recall`（非仅 unknown）。
  assert.equal(p.kind, 'memory/recall');
  assert.equal(p.time, 1700000000099);
  assert.deepEqual(p.payload, { id: 'm1', query: 'recall' });
});

test('KIND_MAP：surface replace 事件 sourceEventSeqs + envelope 字段 verbatim 转发', () => {
  const event = sessionEvent({
    type: 'user/message',
    seq: 50,
    time: 1700000000050,
    data: { id: 'u1', role: 'user', content: [], source: { kind: 'user' } },
    surfaceOp: { op: 'replace', startSeq: 10, endSeq: 20 },
    sourceEventSeqs: [10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20],
  });
  const p = toPresentationEvent(event);
  assert.deepEqual(p.surfaceOp, { op: 'replace', startSeq: 10, endSeq: 20 }, 'surfaceOp replace 透传（0.1.5 键名）');
  assert.deepEqual(p.sourceEventSeqs, [10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20]);
  assert.equal(p.time, 1700000000050);
});

test('envelopeSurfaceOp：0.1.2 的 replace 键名（start/end）不再被识别——只读 startSeq/endSeq', () => {
  // 不做向前兼容：旧键名的 replace 不再被识别。Rust 只凭 `op:'replace'`
  // 决定画 标记（`dto.rs:is_surface_replace`），而阴影范围来自
  // `sourceEventSeqs`，`startSeq`/`endSeq` 本身并不被 Rust 读取——所以旧键名若被
  // 放行，只会画出一个说不出范围的标记。读不出 0.1.5 键名就不发 surfaceOp；
  // 事件本身仍按普通节点呈现，永不丢事件。
  const oldKeys = sessionEvent({
    type: 'user/message',
    seq: 51,
    time: 1700000000051,
    data: { id: 'u2', role: 'user', content: [], source: { kind: 'user' } },
    surfaceOp: { op: 'replace', start: 10, end: 20 },
  });
  assert.equal(envelopeSurfaceOp(oldKeys), undefined, '旧键名不产生 surfaceOp');
  assert.equal(toPresentationEvent(oldKeys).surfaceOp, undefined);
  // 半个范围也不算：两个键必须同时是数字。
  const halfRange = sessionEvent({
    type: 'user/message',
    seq: 52,
    time: 1700000000052,
    data: { id: 'u3', role: 'user', content: [], source: { kind: 'user' } },
    surfaceOp: { op: 'replace', startSeq: 10 },
  });
  assert.equal(envelopeSurfaceOp(halfRange), undefined, '缺 endSeq 不产生 surfaceOp');
  // `append` 与未知形状的既有语义不变。
  assert.equal(
    envelopeSurfaceOp(
      sessionEvent({
        type: 'user/message',
        seq: 53,
        time: 1700000000053,
        data: { id: 'u4', role: 'user', content: [], source: { kind: 'user' } },
        surfaceOp: 'append',
      }),
    ),
    'append',
  );
});

// (c) request/header + request/context durable fallback

/** 最小 SessionEventLike fixture（type / time / data）。 */
interface RawEvent extends SessionEventLike {
  data?: unknown;
}

test('fallback：latestRequestHeaderConfig 取最新一份（reason initial/resume/change 均合法）', () => {
  const events: RawEvent[] = [
    // reason: initial
    {
      type: 'request/header',
      time: 1,
      data: {
        reason: 'initial',
        header: { config: { provider: 'p-old', model: 'm-old', reasoningEffort: 'low' } },
      },
    },
    // reason: change（最新）
    {
      type: 'request/header',
      time: 2,
      data: {
        reason: 'change',
        header: { config: { provider: 'p-new', model: 'm-new', reasoningEffort: 'high' } },
      },
    },
  ];
  const config = latestRequestHeaderConfig(events);
  assert.deepEqual(config, { provider: 'p-new', model: 'm-new', reasoningEffort: 'high' });
});

test('fallback：latestRequestHeaderConfig 忽略 malformed，取最近合法事件', () => {
  const events: RawEvent[] = [
    { type: 'request/header', time: 1, data: { reason: 'initial', header: { config: { provider: 'p', model: 'm' } } } },
    // malformed：header 非对象
    { type: 'request/header', time: 2, data: { reason: 'change', header: null } },
    // malformed：config 非对象
    { type: 'request/header', time: 3, data: { reason: 'change', header: { config: 'x' } } },
  ];
  const config = latestRequestHeaderConfig(events);
  assert.deepEqual(config, { provider: 'p', model: 'm' }, '取最近合法事件，malformed 忽略');
});

test('fallback：无 request/header 时返回 undefined（隐藏，不伪造）', () => {
  const events: RawEvent[] = [
    { type: 'turn/start', time: 1, data: { turn: 1 } },
    { type: 'user/message', time: 2, data: { id: 'u1' } },
  ];
  assert.equal(latestRequestHeaderConfig(events), undefined);
  assert.equal(latestRequestHeaderConfig(undefined), undefined, 'events 缺失 → undefined');
});

test('fallback：latestRequestContextWindow 取最新正数分母', () => {
  const events: RawEvent[] = [
    { type: 'request/context', time: 1, data: { provider: 'p', model: 'm', contextWindow: 100000 } },
    // malformed：contextWindow 非正数
    { type: 'request/context', time: 2, data: { provider: 'p', model: 'm', contextWindow: 0 } },
    { type: 'request/context', time: 3, data: { provider: 'p', model: 'm', contextWindow: 200000 } },
  ];
  assert.equal(latestRequestContextWindow(events), 200000, '最新合法 contextWindow');
});

test('fallback：latestRequestContextWindow 忽略 malformed（无 contextWindow / 非正数）', () => {
  const events: RawEvent[] = [
    // 无 contextWindow（仅路由信息）
    { type: 'request/context', time: 1, data: { provider: 'p', model: 'm' } },
  ];
  assert.equal(latestRequestContextWindow(events), undefined);
  assert.equal(latestRequestContextWindow(undefined), undefined);
});

/** 可变 projection 快照 mock。 */
function makeProjections(initial: Record<string, unknown>): {
  projections: ProjectionsLike;
  values: Record<string, unknown>;
} {
  const store: Record<string, unknown> = initial;
  return {
    projections: { getProjections: () => projectionRead(store) },
    values: store,
  };
}

/** 构造 fallback 测试的 builder。 */
function makeR5Builder(
  session: SessionLike,
  currentSelection: { provider: string; model: string; reasoningEffort?: string } | null,
  projectionValues: Record<string, unknown>,
): { builder: RuntimeSnapshotBuilder; pushed: PresentationEvent[] } {
  const projections = makeProjections(projectionValues);
  const pushed: PresentationEvent[] = [];
  const builder = new RuntimeSnapshotBuilder(
    {
      session: () => session,
      currentSelection: () => currentSelection,
      permission: () => null,
      sessionName: () => null,
      projections: projections.projections,
      jobs: null,
      git: null as never,
      caller: () => null,
      canPush: () => true,
      locale: () => 'zh',
    },
    (event) => pushed.push(event),
  );
  return { builder, pushed };
}

test('status_snapshot：live selection 缺失时从 request/header 解析 model/provider/reasoningEffort', async () => {
  const session: SessionLike = {
    seq: 10,
    header: { id: 's1', cwd: '/work' },
    snapshotEvents: () => [
      { type: 'request/header', time: 1, data: { reason: 'initial', header: { config: { provider: 'deepseek', model: 'deepseek-chat', reasoningEffort: 'high' } } } },
    ],
  };
  const { builder, pushed } = makeR5Builder(session, null, {});
  await builder.onEvent({ type: 'turn/start', time: Date.now() });
  const values = (pushed.at(-1)?.payload as StatusSnapshotPayload).values;
  assert.equal(values.provider, 'deepseek', 'provider 来自最新 request/header');
  assert.equal(values.model, 'deepseek-chat', 'model 来自最新 request/header');
  assert.equal(values.reasoningEffort, 'high', 'reasoningEffort 来自最新 request/header');
});

test('status_snapshot：live selection 存在时优先（不触发 fallback）', async () => {
  const session: SessionLike = {
    seq: 10,
    header: { id: 's1', cwd: '/work' },
    snapshotEvents: () => [
      { type: 'request/header', time: 1, data: { reason: 'initial', header: { config: { provider: 'old-p', model: 'old-m' } } } },
    ],
  };
  const { builder, pushed } = makeR5Builder(
    session,
    { provider: 'live-p', model: 'live-m', reasoningEffort: 'low' },
    {},
  );
  await builder.onEvent({ type: 'turn/start', time: Date.now() });
  const values = (pushed.at(-1)?.payload as StatusSnapshotPayload).values;
  assert.equal(values.provider, 'live-p', 'live selection 优先');
  assert.equal(values.model, 'live-m');
  assert.equal(values.reasoningEffort, 'low');
});

test('status_snapshot：切到无 reasoning 等级的模型后不借用上一路由 header 的 effort', async () => {
  // 回归（模型切换体验）：DeepSeek 官方模型发过消息后切回 Demo。live
  // selection 是 demo（无 effort），日志里最新 request/header 仍是上一路由
  // 的 deepseek-flash/off。修复前按字段回退，状态行显示
  // `demo-3.0-flash (off)` 直到下一次真实请求改写 header。
  const session: SessionLike = {
    seq: 10,
    header: { id: 's1', cwd: '/work' },
    snapshotEvents: () => [
      { type: 'request/header', time: 1, data: { reason: 'initial', header: { config: { provider: 'deepseek-official', model: 'deepseek-flash', reasoningEffort: 'off' } } } },
    ],
  };
  const { builder, pushed } = makeR5Builder(session, { provider: 'demo', model: 'demo-3.0-flash' }, {});
  await builder.onEvent({ type: 'turn/start', time: Date.now() });
  const values = (pushed.at(-1)?.payload as StatusSnapshotPayload).values;
  assert.equal(values.provider, 'demo', 'provider 来自 live selection');
  assert.equal(values.model, 'demo-3.0-flash', 'model 来自 live selection');
  assert.equal(values.reasoningEffort, undefined, '上一路由的 effort 不得回填');
});

test('status_snapshot：无 request/header 且无 live selection → 隐藏（不伪造）', async () => {
  const session: SessionLike = { seq: 10, header: { id: 's1', cwd: '/work' }, snapshotEvents: () => [] };
  const { builder, pushed } = makeR5Builder(session, null, {});
  await builder.onEvent({ type: 'turn/start', time: Date.now() });
  const values = (pushed.at(-1)?.payload as StatusSnapshotPayload).values;
  assert.equal(values.provider, undefined, 'provider 隐藏');
  assert.equal(values.model, undefined, 'model 隐藏');
  assert.equal(values.reasoningEffort, undefined, 'reasoningEffort 隐藏');
});

test('status_snapshot：contextPressure 分母缺失时回退到最新 request/context.contextWindow', async () => {
  const session: SessionLike = {
    seq: 10,
    header: { id: 's1', cwd: '/work' },
    snapshotEvents: () => [
      { type: 'request/context', time: 1, data: { provider: 'deepseek', model: 'deepseek-chat', contextWindow: 500000 } },
    ],
  };
  // 官方投影只提供 projectedTokens，不提供 contextWindow → 触发 fallback。
  const { builder, pushed } = makeR5Builder(session, null, {
    contextPressure: { projectedTokens: 100000 },
  });
  await builder.onEvent({ type: 'turn/start', time: Date.now() });
  const values = (pushed.at(-1)?.payload as StatusSnapshotPayload).values;
  assert.equal(values.contextMax, 500000, '分母来自最新 request/context');
  assert.equal(values.contextUsed, 100000);
  assert.equal(values.contextPct, 20, '100000 / 500000 = 20%');
});

test('status_snapshot：官方 contextWindow 存在时优先（不触发 fallback）', async () => {
  const session: SessionLike = {
    seq: 10,
    header: { id: 's1', cwd: '/work' },
    snapshotEvents: () => [
      { type: 'request/context', time: 1, data: { provider: 'deepseek', model: 'deepseek-chat', contextWindow: 500000 } },
    ],
  };
  const { builder, pushed } = makeR5Builder(session, null, {
    contextPressure: { projectedTokens: 100000, contextWindow: 1000000 },
  });
  await builder.onEvent({ type: 'turn/start', time: Date.now() });
  const values = (pushed.at(-1)?.payload as StatusSnapshotPayload).values;
  assert.equal(values.contextMax, 1000000, '官方分母优先');
  assert.equal(values.contextUsed, 100000);
  assert.equal(values.contextPct, 10);
});

test('status_snapshot：无 request/context 且无官方分母 → context 整项隐藏（不伪造）', async () => {
  const session: SessionLike = { seq: 10, header: { id: 's1', cwd: '/work' }, snapshotEvents: () => [] };
  const { builder, pushed } = makeR5Builder(session, null, {
    contextPressure: { projectedTokens: 100000 },
  });
  await builder.onEvent({ type: 'turn/start', time: Date.now() });
  const values = (pushed.at(-1)?.payload as StatusSnapshotPayload).values;
  assert.equal(values.contextMax, undefined, '无分母 → 整项隐藏');
  assert.equal(values.contextUsed, undefined);
  assert.equal(values.contextPct, undefined);
});
