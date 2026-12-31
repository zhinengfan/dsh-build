/**
 * 会话统计 / 上下文数据接入（approved change `session-usage-data`）的合成
 * 事件：官方 sessionStats / tokenUsage / contextBreakdown 投影值 →
 * status_snapshot values 的字段语义、缺值与真实零值的区分，以及缓存
 * provenance 的增量、重放、重写/截断、缺口与切会话口径。
 *
 * 数值总量由官方投影提供（测试里用合成 cut 表达宿主结果），本文件只验证
 * 插件如何解释这些值，不重建底座统计。缓存 provenance 的输入是真实
 * `session/event` 形态：entering/replay 用一次性种子，之后只吃 live 事件；
 * 测试因此复用**同一个 session 对象**并显式喂增量，而不是每次新建对象。
 */
import { projectionRead } from './helpers/projections.js';
import { test } from 'node:test';
import { createRequire } from 'node:module';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import assert from 'node:assert/strict';

import { RuntimeSnapshotBuilder } from '../src/runtime/snapshot.js';
import type {
  ProjectionsLike,
  SessionEventLike,
  SessionLike,
  StatusSnapshotPayload,
} from '../src/runtime/snapshot.js';
import {
  EMPTY_USAGE_CACHE_COVERAGE,
  EMPTY_USAGE_CACHE_PROVENANCE,
  UsageCacheProvenanceTracker,
  foldUsageCacheProvenance,
  usageCacheCoverageOf,
} from '../src/runtime/usage-provenance.js';
import type { PresentationEvent } from '../src/types.js';

/** 一条 durable 事件（seq 用于增量连续性门；旧合成事件可省略）。 */
function event(type: string, data: unknown, seq?: number, time = 1): SessionEventLike {
  return { type, time, ...(seq === undefined ? {} : { seq }), data } as SessionEventLike;
}

/** 一个 provider 显式上报缓存字段的 assistant/message 样本。 */
function assistantMessage(
  turn: number,
  step: number,
  usage: Record<string, unknown>,
  seq?: number,
): SessionEventLike {
  return event('assistant/message', { turn, step, stream: [], usage }, seq);
}

/** 一个把 usage 放在 stream 末尾 chunk 的 assistant/attempt 样本。 */
function assistantAttempt(
  turn: number,
  step: number,
  usage: Record<string, unknown>,
  seq?: number,
): SessionEventLike {
  return event('assistant/attempt', {
    turn,
    step,
    stream: [{ type: 'chunk', chunk: { type: 'usage', usage } }],
  }, seq);
}

function makeSession(events: readonly SessionEventLike[], id = 'session-usage'): SessionLike {
  return {
    seq: events.length,
    header: { id, cwd: '/work' },
    snapshotEvents: () => events,
  };
}

/**
 * 用一个 projection cut + 预先种子的 builder 观察 values。`seedEvents`
 * 模拟 enterChat 已持有的重放数组；`null` 表示从未 seed（未知）。
 */
function makeUsageBuilder(
  values: Record<string, unknown>,
  session: SessionLike,
  seedEvents: readonly SessionEventLike[] | null = session.snapshotEvents(),
): { builder: RuntimeSnapshotBuilder; pushed: PresentationEvent[] } {
  const projections: ProjectionsLike = { getProjections: () => projectionRead(values, session.seq - 1) };
  const pushed: PresentationEvent[] = [];
  const builder = new RuntimeSnapshotBuilder(
    {
      session: () => session,
      currentSelection: () => ({ provider: 'demo', model: 'demo-3.0-flash' }),
      permission: () => null,
      sessionName: () => null,
      projections,
      jobs: null,
      git: { get: async () => null },
      canPush: () => true,
      locale: () => 'zh',
    },
    (pushedEvent) => pushed.push(pushedEvent),
  );
  if (seedEvents !== null) builder.seedUsageCacheProvenance(session, seedEvents);
  return { builder, pushed };
}

function valuesOf(pushed: PresentationEvent[]): StatusSnapshotPayload['values'] {
  return (pushed.at(-1)!.payload as unknown as StatusSnapshotPayload).values;
}

/** 一次 refresh 后的 values（种子来自该 session 的当前日志）。 */
async function snapshotViews(
  values: Record<string, unknown>,
  session: SessionLike,
): Promise<StatusSnapshotPayload['values']> {
  const { builder, pushed } = makeUsageBuilder(values, session);
  await builder.refresh();
  assert.equal(pushed.length, 1);
  return valuesOf(pushed);
}

const FULL_USAGE = {
  uncachedInputTokens: 100,
  outputTokens: 1000,
  cacheReadTokens: 800,
  cacheWriteTokens: 100,
};

test('sessionStats：累计 llm/tool 墙钟、平均 TTFT 与底座 decode 速度', async () => {
  const values = await snapshotViews(
    {
      sessionStats: {
        turns: 4,
        steps: 11,
        llmMs: 1200.4,
        toolMs: 300,
        ttftMs: 900,
        ttftSteps: 3,
        decodeMs: 4000,
        decodeTokens: 200,
      },
    },
    makeSession([]),
  );
  assert.equal(values.turns, 4);
  assert.equal(values.steps, 11);
  assert.equal(values.llmTimeMs, 1200, 'ms 四舍五入为整数');
  assert.equal(values.toolTimeMs, 300);
  assert.equal(values.avgTTFT, 300, 'ttftMs / ttftSteps = 900 / 3');
  assert.equal(values.tokPerSec, 50, 'decodeTokens / decodeMs = 200 / 4s');
});

test('sessionStats：平均 / 速度的分母为零或缺失时隐藏，不假报 0', async () => {
  const values = await snapshotViews(
    {
      sessionStats: {
        turns: 1,
        steps: 2,
        llmMs: 0,
        toolMs: 0,
        ttftMs: 0,
        ttftSteps: 0,
        decodeMs: 0,
        decodeTokens: 120,
      },
    },
    makeSession([]),
  );
  assert.equal(values.llmTimeMs, 0, '累计墙钟的真实 0 照常上报');
  assert.equal(values.toolTimeMs, 0);
  assert.equal('avgTTFT' in values, false, '没有携带首 token 的 step → 缺省');
  assert.equal('tokPerSec' in values, false, '没有 decode 时长 → 缺省');
  assert.equal('turns' in values, true);
});

test('cacheHitPct：输入侧分母（未缓存 + 读 + 写），不含 output', async () => {
  const session = makeSession([
    assistantMessage(1, 1, { inputTokens: 100, outputTokens: 1000, cacheReadTokens: 800, cacheWriteTokens: 100 }, 0),
  ]);
  const values = await snapshotViews({ tokenUsage: FULL_USAGE }, session);
  assert.equal(values.inputTokens, 100);
  assert.equal(values.outputTokens, 1000);
  assert.equal(values.cacheReadTokens, 800);
  assert.equal(values.cacheWriteTokens, 100);
  assert.equal(values.cacheHitPct, 80, '800 / (100 + 800 + 100)；output 不参与分母');
});

test('cacheHitPct：接近 100% 的整数显示为 99，只有精确满额才显示 100', async () => {
  const nearFull = makeSession([
    assistantMessage(1, 1, { inputTokens: 1, outputTokens: 10, cacheReadTokens: 999, cacheWriteTokens: 0 }, 0),
  ]);
  const near = await snapshotViews(
    { tokenUsage: { uncachedInputTokens: 1, outputTokens: 10, cacheReadTokens: 999, cacheWriteTokens: 0 } },
    nearFull,
  );
  assert.equal(near.cacheHitPct, 99, '99.9% 不能读成精确 100%');

  const exact = makeSession([
    assistantMessage(1, 1, { inputTokens: 0, outputTokens: 10, cacheReadTokens: 1000, cacheWriteTokens: 0 }, 0),
  ]);
  const full = await snapshotViews(
    { tokenUsage: { uncachedInputTokens: 0, outputTokens: 10, cacheReadTokens: 1000, cacheWriteTokens: 0 } },
    exact,
  );
  assert.equal(full.cacheHitPct, 100, '输入全部命中缓存才是精确 100%');
});

test('contextPct：接近 100% 的整数显示为 99；超过窗口保留溢出值', async () => {
  const near = await snapshotViews(
    { contextPressure: { projectedTokens: 999_000, contextWindow: 1_000_000 } },
    makeSession([]),
  );
  assert.equal(near.contextPct, 99, '99.9% 不能读成精确 100%');

  const over = await snapshotViews(
    { contextPressure: { projectedTokens: 1_010_000, contextWindow: 1_000_000 } },
    makeSession([]),
  );
  assert.equal(over.contextPct, 101, '溢出保留真实读数，不压成 100');
});

test('provider 显式上报零缓存字段：照常上报真实 0，比例按输入分母计算', async () => {
  const session = makeSession([
    assistantMessage(1, 1, { inputTokens: 100, outputTokens: 50, cacheReadTokens: 0, cacheWriteTokens: 0 }, 0),
  ]);
  const values = await snapshotViews(
    { tokenUsage: { uncachedInputTokens: 100, outputTokens: 50, cacheReadTokens: 0, cacheWriteTokens: 0 } },
    session,
  );
  assert.equal(values.cacheReadTokens, 0, '显式 0 是已证实读数');
  assert.equal(values.cacheWriteTokens, 0);
  assert.equal(values.cacheHitPct, 0, '0 / 100 是真实的 0%');
});

test('provider 未上报缓存字段：官方 wire 的 0 不能被当成真实零值', async () => {
  const session = makeSession([assistantMessage(1, 1, { inputTokens: 100, outputTokens: 50 }, 0)]);
  // 官方投影对缺省字段的 wire 结果就是 0——正是不能直接采信的场景。
  const values = await snapshotViews(
    { tokenUsage: { uncachedInputTokens: 100, outputTokens: 50, cacheReadTokens: 0, cacheWriteTokens: 0 } },
    session,
  );
  assert.equal(values.inputTokens, 100, '必需的输入桶仍可上报');
  assert.equal(values.outputTokens, 50);
  assert.equal('cacheReadTokens' in values, false, '未上报 → 未知，不发 0');
  assert.equal('cacheWriteTokens' in values, false);
  assert.equal('cacheHitPct' in values, false, '分母含未知桶 → 比例未知');
});

test('逐字段缺失：只缺 write 时 read 仍可独立上报，write 与比例缺省', async () => {
  const session = makeSession([
    assistantMessage(1, 1, { inputTokens: 100, outputTokens: 50, cacheReadTokens: 20 }, 0),
  ]);
  const values = await snapshotViews(
    { tokenUsage: { uncachedInputTokens: 100, outputTokens: 50, cacheReadTokens: 20, cacheWriteTokens: 0 } },
    session,
  );
  assert.equal(values.cacheReadTokens, 20);
  assert.equal('cacheWriteTokens' in values, false);
  assert.equal('cacheHitPct' in values, false);
});

test('同一 session 对象增量：后续样本缺字段只关闭对应字段', async () => {
  const first = assistantMessage(
    1,
    1,
    { inputTokens: 10, outputTokens: 5, cacheReadTokens: 4, cacheWriteTokens: 2 },
    0,
  );
  const session = makeSession([first]);
  const tokenUsage = { uncachedInputTokens: 10, outputTokens: 5, cacheReadTokens: 4, cacheWriteTokens: 2 };
  const { builder, pushed } = makeUsageBuilder({ tokenUsage }, session);
  await builder.refresh();
  assert.equal(valuesOf(pushed).cacheReadTokens, 4);
  assert.equal(valuesOf(pushed).cacheWriteTokens, 2);

  // 同一 session 对象追加一个缺 write 的样本（seq 连续，走 live 增量）；
  // projection totals 同步模拟官方 fold 的累计结果。
  tokenUsage.uncachedInputTokens = 30;
  tokenUsage.outputTokens = 10;
  tokenUsage.cacheReadTokens = 10;
  tokenUsage.cacheWriteTokens = 2;
  await builder.onEvent(assistantMessage(2, 1, { inputTokens: 20, outputTokens: 5, cacheReadTokens: 6 }, 1));
  const afterReadOnly = valuesOf(pushed);
  assert.equal(afterReadOnly.cacheReadTokens, 10, 'read 仍由两个已上报样本累计');
  assert.equal('cacheWriteTokens' in afterReadOnly, false, '新样本缺 write → 累计 write 未知');
  assert.equal('cacheHitPct' in afterReadOnly, false, '比例依赖未知 write');

  // 再追加一个缺 read 的样本 → read 也未知（官方总桶仍含被强制成 0缺省）。
  tokenUsage.uncachedInputTokens = 60;
  tokenUsage.outputTokens = 15;
  await builder.onEvent(assistantMessage(3, 1, { inputTokens: 30, outputTokens: 5 }, 2));
  const afterBoth = valuesOf(pushed);
  assert.equal('cacheReadTokens' in afterBoth, false);
  assert.equal('cacheWriteTokens' in afterBoth, false);
});

test('同一步内的替换：最终样本上报缓存字段时，被替换的中间样本不污染 provenance', async () => {
  const session = makeSession([
    assistantAttempt(1, 1, { inputTokens: 10, outputTokens: 2 }, 0),
    assistantMessage(1, 1, { inputTokens: 10, outputTokens: 5, cacheReadTokens: 4, cacheWriteTokens: 0 }, 1),
  ]);
  const values = await snapshotViews(
    { tokenUsage: { uncachedInputTokens: 10, outputTokens: 5, cacheReadTokens: 4, cacheWriteTokens: 0 } },
    session,
  );
  assert.equal(values.cacheReadTokens, 4, '前一样本被后一样本替换');
  assert.equal(values.cacheWriteTokens, 0);
  assert.equal(values.cacheHitPct, 29, '4 / (10 + 4 + 0) ≈ 29%');
});

test('同一步内反向替换：最终样本缺缓存字段时，累计值回到未知', async () => {
  const session = makeSession([
    assistantAttempt(1, 1, { inputTokens: 10, outputTokens: 2, cacheReadTokens: 4, cacheWriteTokens: 1 }, 0),
    assistantMessage(1, 1, { inputTokens: 10, outputTokens: 5 }, 1),
  ]);
  const values = await snapshotViews(
    { tokenUsage: { uncachedInputTokens: 10, outputTokens: 5, cacheReadTokens: 0, cacheWriteTokens: 0 } },
    session,
  );
  assert.equal('cacheReadTokens' in values, false);
  assert.equal('cacheWriteTokens' in values, false);
});

test('omit 与显式 0 在官方桶值相同（都是 0）时：最后结算样本决定是否可信', async () => {
  // 前一样本缺缓存字段、后一样本显式 0：官方四桶完全相同，但最终结算
  // 明确报告了 0 —— provenance 采用最终样本，累计值可信。
  const explicitZero = makeSession([
    assistantAttempt(1, 1, { inputTokens: 10, outputTokens: 5 }, 0),
    assistantMessage(1, 1, { inputTokens: 10, outputTokens: 5, cacheReadTokens: 0, cacheWriteTokens: 0 }, 1),
  ]);
  const known = await snapshotViews(
    { tokenUsage: { uncachedInputTokens: 10, outputTokens: 5, cacheReadTokens: 0, cacheWriteTokens: 0 } },
    explicitZero,
  );
  assert.equal(known.cacheReadTokens, 0);
  assert.equal(known.cacheWriteTokens, 0);
  assert.equal(known.cacheHitPct, 0);

  // 反向：前一样本显式 0、后一样本缺缓存字段。最终结算没有报告缓存，
  // 不能把先前的 0 当成最终累计。
  const omitted = makeSession([
    assistantAttempt(1, 1, { inputTokens: 10, outputTokens: 5, cacheReadTokens: 0, cacheWriteTokens: 0 }, 0),
    assistantMessage(1, 1, { inputTokens: 10, outputTokens: 5 }, 1),
  ]);
  const unknown = await snapshotViews(
    { tokenUsage: { uncachedInputTokens: 10, outputTokens: 5, cacheReadTokens: 0, cacheWriteTokens: 0 } },
    omitted,
  );
  assert.equal('cacheReadTokens' in unknown, false);
  assert.equal('cacheWriteTokens' in unknown, false);
});

test('重试：llm/retry-started 关闭替换槽，两次尝试都计入 provenance', async () => {
  const bothReported = makeSession([
    assistantAttempt(1, 1, { inputTokens: 10, outputTokens: 2, cacheReadTokens: 3, cacheWriteTokens: 1 }, 0),
    event('llm/retry-started', { turn: 1, step: 1 }, 1),
    assistantMessage(1, 1, { inputTokens: 20, outputTokens: 6, cacheReadTokens: 5, cacheWriteTokens: 2 }, 2),
  ]);
  const known = await snapshotViews(
    { tokenUsage: { uncachedInputTokens: 30, outputTokens: 8, cacheReadTokens: 8, cacheWriteTokens: 3 } },
    bothReported,
  );
  assert.equal(known.cacheReadTokens, 8);
  assert.equal(known.cacheWriteTokens, 3);

  const oneOmitted = makeSession([
    assistantAttempt(1, 1, { inputTokens: 10, outputTokens: 2 }, 0),
    event('llm/retry-started', { turn: 1, step: 1 }, 1),
    assistantMessage(1, 1, { inputTokens: 20, outputTokens: 6, cacheReadTokens: 5, cacheWriteTokens: 2 }, 2),
  ]);
  const unknown = await snapshotViews(
    { tokenUsage: { uncachedInputTokens: 30, outputTokens: 8, cacheReadTokens: 5, cacheWriteTokens: 2 } },
    oneOmitted,
  );
  assert.equal('cacheReadTokens' in unknown, false, '被计费的第一尝试未上报 → 累计未知');
  assert.equal('cacheWriteTokens' in unknown, false);
});

test('重放重写 / 截断：同一 session 对象重新 seed 会丢弃旧 provenance', async () => {
  const reported = assistantMessage(
    1,
    1,
    { inputTokens: 1, outputTokens: 1, cacheReadTokens: 2, cacheWriteTokens: 3 },
    0,
  );
  const omitted = assistantMessage(1, 1, { inputTokens: 1, outputTokens: 1 }, 0);
  const session = makeSession([reported]);
  const { builder, pushed } = makeUsageBuilder(
    { tokenUsage: { uncachedInputTokens: 1, outputTokens: 1, cacheReadTokens: 2, cacheWriteTokens: 3 } },
    session,
  );
  await builder.refresh();
  assert.equal(valuesOf(pushed).cacheReadTokens, 2);

  // 同长度重写：事件 seq 相同但内容被替换（resume/repair 的形态）。
  builder.seedUsageCacheProvenance(session, [omitted]);
  await builder.refresh();
  assert.equal('cacheReadTokens' in valuesOf(pushed), false, '同长重写不能沿用旧 provenance');

  // 截断到空日志：不再声称知道任何缓存字段。
  builder.seedUsageCacheProvenance(session, []);
  await builder.refresh();
  assert.equal('cacheHitPct' in valuesOf(pushed), false);
});

test('切会话：seed 新 session 对象后只反映新会话；重新 seed 旧会话恢复', async () => {
  const reported = [assistantMessage(
    1,
    1,
    { inputTokens: 1, outputTokens: 1, cacheReadTokens: 2, cacheWriteTokens: 3 },
    0,
  )];
  const omitted = [assistantMessage(1, 1, { inputTokens: 1, outputTokens: 1 }, 0)];
  const sessionA = makeSession(reported, 'a');
  const sessionB = makeSession(omitted, 'b');
  const { builder, pushed } = makeUsageBuilder(
    { tokenUsage: { uncachedInputTokens: 1, outputTokens: 1, cacheReadTokens: 2, cacheWriteTokens: 3 } },
    sessionA,
  );
  await builder.refresh();
  assert.equal(valuesOf(pushed).cacheReadTokens, 2);

  builder.seedUsageCacheProvenance(sessionB, omitted);
  await builder.refresh();
  assert.equal('cacheReadTokens' in valuesOf(pushed), false, '新会话缺字段 → 未知');

  builder.seedUsageCacheProvenance(sessionA, reported);
  await builder.refresh();
  assert.equal(valuesOf(pushed).cacheReadTokens, 2, '旧会话重新 seed → 恢复已证实读数');
});

test('序号缺口：无法对账时标记未知；随后整卷 reseed 恢复', async () => {
  const session = makeSession([
    assistantMessage(1, 1, { inputTokens: 1, outputTokens: 1, cacheReadTokens: 2, cacheWriteTokens: 3 }, 0),
  ]);
  const { builder, pushed } = makeUsageBuilder(
    { tokenUsage: { uncachedInputTokens: 1, outputTokens: 1, cacheReadTokens: 2, cacheWriteTokens: 3 } },
    session,
  );
  await builder.refresh();
  assert.equal(valuesOf(pushed).cacheReadTokens, 2);

  // 期望 seq 1，直接收到 seq 2：中间事件不可证明，不能继续声称已知。
  await builder.onEvent(assistantMessage(2, 1, { inputTokens: 5, outputTokens: 1, cacheReadTokens: 5, cacheWriteTokens: 1 }, 2));
  assert.equal('cacheReadTokens' in valuesOf(pushed), false, '缺口 → 未知');
  assert.equal('cacheWriteTokens' in valuesOf(pushed), false);

  // 整卷重放（resync）用真实日志补齐后可重新证实。
  const fullLog = [
    assistantMessage(1, 1, { inputTokens: 1, outputTokens: 1, cacheReadTokens: 2, cacheWriteTokens: 3 }, 0),
    assistantMessage(1, 2, { inputTokens: 3, outputTokens: 1 }, 1),
    assistantMessage(2, 1, { inputTokens: 5, outputTokens: 1, cacheReadTokens: 5, cacheWriteTokens: 1 }, 2),
  ];
  builder.seedUsageCacheProvenance(session, fullLog);
  await builder.refresh();
  assert.equal('cacheReadTokens' in valuesOf(pushed), false, '中间样本仍缺 read → 累计未知');
  assert.equal('cacheWriteTokens' in valuesOf(pushed), false);
});

test('重复投递：已折过的 seq 不再重复计入 provenance', async () => {
  const session = makeSession([
    assistantMessage(1, 1, { inputTokens: 1, outputTokens: 1, cacheReadTokens: 2, cacheWriteTokens: 3 }, 0),
  ]);
  const { builder, pushed } = makeUsageBuilder(
    { tokenUsage: { uncachedInputTokens: 1, outputTokens: 1, cacheReadTokens: 2, cacheWriteTokens: 3 } },
    session,
  );
  await builder.refresh();
  await builder.onEvent(assistantMessage(1, 1, { inputTokens: 1, outputTokens: 1, cacheReadTokens: 2, cacheWriteTokens: 3 }, 0));
  assert.equal(valuesOf(pushed).cacheReadTokens, 2);
  assert.equal(valuesOf(pushed).cacheWriteTokens, 3);
});

test('未 seed：不凭 projection 的 0 声称缓存已知', async () => {
  const session = makeSession([]);
  const { builder, pushed } = makeUsageBuilder(
    { tokenUsage: { uncachedInputTokens: 100, outputTokens: 50, cacheReadTokens: 0, cacheWriteTokens: 0 } },
    session,
    null,
  );
  await builder.refresh();
  const values = valuesOf(pushed);
  assert.equal(values.inputTokens, 100);
  assert.equal('cacheReadTokens' in values, false);
  assert.equal('cacheWriteTokens' in values, false);
  assert.equal('cacheHitPct' in values, false);
});

test('malformed / 无关事件：provenance 安全忽略，不把坏样本当作已上报', async () => {
  let state = foldUsageCacheProvenance(EMPTY_USAGE_CACHE_PROVENANCE, event('turn/start', { turn: 1 }));
  assert.equal(state, EMPTY_USAGE_CACHE_PROVENANCE, '无关事件返回同一引用');
  state = foldUsageCacheProvenance(state, event('assistant/message', null));
  assert.deepEqual(usageCacheCoverageOf(state), EMPTY_USAGE_CACHE_COVERAGE);
  state = foldUsageCacheProvenance(
    state,
    event('assistant/message', { turn: 'bad', step: 1, usage: { inputTokens: 1, outputTokens: 1, cacheReadTokens: 1 } }),
  );
  assert.deepEqual(usageCacheCoverageOf(state), EMPTY_USAGE_CACHE_COVERAGE, '坏 turn 不计入');
});

test('header 使用宿主缓存，窗口不向路由或日志借分母', async () => {
  let reads = 0;
  const session: SessionLike = {
    seq: 3,
    header: { id: 'cached-fold', cwd: '/work' },
    snapshotEvents: () => {
      reads += 1;
      return [];
    },
    requestHeader: () => ({
      config: { provider: 'cached-provider', model: 'cached-model', reasoningEffort: 'high' },
    }),
  };
  const pushed: PresentationEvent[] = [];
  const builder = new RuntimeSnapshotBuilder(
    {
      session: () => session,
      currentSelection: () => null,
      permission: () => null,
      sessionName: () => null,
      projections: {
        getProjections: () => projectionRead({ contextPressure: { projectedTokens: 100_000 } }, 2),
      },
      jobs: null,
      git: { get: async () => null },
      canPush: () => true,
      locale: () => 'zh',
    },
    (event) => pushed.push(event),
  );
  builder.seedUsageCacheProvenance(session, []);
  await builder.refresh();
  const values = valuesOf(pushed);
  assert.equal(values.provider, 'cached-provider');
  assert.equal(values.model, 'cached-model');
  assert.equal(values.reasoningEffort, 'high');
  assert.equal(values.contextUsed, 100_000);
  assert.equal(values.contextMax, undefined);
  assert.equal(values.contextPct, undefined);
  assert.equal(reads, 0, '生产缓存折可用时 1s refresh 不得回退全量日志');
});

test('contextPressure 无窗口时不回退扫描旧日志', async () => {
  let reads = 0;
  const session: SessionLike = {
    seq: 2,
    header: { id: 'cached-no-window', cwd: '/work' },
    snapshotEvents: () => {
      reads += 1;
      return [{
        type: 'request/context',
        time: 1,
        seq: 0,
        data: { provider: 'p', model: 'm', contextWindow: 1_000_000 },
      }];
    },
  };
  const pushed: PresentationEvent[] = [];
  const builder = new RuntimeSnapshotBuilder(
    {
      session: () => session,
      currentSelection: () => ({ provider: 'p', model: 'm' }),
      permission: () => null,
      sessionName: () => null,
      projections: {
        getProjections: () => projectionRead({ contextPressure: { projectedTokens: 100_000 } }, 1),
      },
      jobs: null,
      git: { get: async () => null },
      canPush: () => true,
      locale: () => 'zh',
    },
    (event) => pushed.push(event),
  );
  builder.seedUsageCacheProvenance(session, []);
  await builder.refresh();
  const values = valuesOf(pushed);
  assert.equal('contextPct' in values, false, 'contextPressure 未提供窗口');
  assert.equal(reads, 0, '不得用旧日志补一个投影没有的值');
});

test('refresh 不再读取 session.snapshotEvents：provenance 由 seed/live 维护', async () => {
  const events = [
    assistantMessage(1, 1, { inputTokens: 1, outputTokens: 1, cacheReadTokens: 2, cacheWriteTokens: 3 }, 0),
  ];
  let reads = 0;
  const session: SessionLike = {
    seq: events.length,
    header: { id: 'no-refresh-scan', cwd: '/work' },
    snapshotEvents: () => {
      reads += 1;
      return events;
    },
  };
  const { builder } = makeUsageBuilder(
    { tokenUsage: { uncachedInputTokens: 1, outputTokens: 1, cacheReadTokens: 2, cacheWriteTokens: 3 } },
    session,
    events, // 重放种子来自 enterChat 已持有的数组
  );
  reads = 0; // seed 不走 session.snapshotEvents（调用方传入）
  await builder.refresh();
  await builder.refresh();
  await builder.refresh();
  assert.equal(reads, 0, '1s refresh 不得复制/扫描会话日志');
});

test('tracker：seed 后增量是 O(1) 计数，coverage 不再数组扫描', () => {
  const tracker = new UsageCacheProvenanceTracker();
  const session = makeSession([]);
  tracker.seed(session, [
    assistantMessage(1, 1, { inputTokens: 1, outputTokens: 1, cacheReadTokens: 2, cacheWriteTokens: 3 }, 0),
  ]);
  assert.equal(tracker.coverage().cacheRead, true);
  tracker.applyEvent(session, assistantMessage(2, 1, { inputTokens: 1, outputTokens: 1 }, 1));
  assert.deepEqual(tracker.coverage(), {
    sampled: true,
    cacheRead: false,
    cacheWrite: false,
  });
});

test('contextBreakdown：显式零组成照常上报，缺失键不伪造', async () => {
  const breakdown = await snapshotViews(
    { contextBreakdown: { systemTokens: 0, toolsTokens: 12, messageTokens: 30 } },
    makeSession([]),
  );
  assert.equal(breakdown.contextSystemTokens, 0);
  assert.equal(breakdown.contextToolsTokens, 12);
  assert.equal(breakdown.contextMessageTokens, 30);

  const absent = await snapshotViews({}, makeSession([]));
  assert.equal('contextSystemTokens' in absent, false);
  assert.equal('contextToolsTokens' in absent, false);
  assert.equal('contextMessageTokens' in absent, false);
});

test('首步结束前只报 0 轮 0 步，速度只取有效解码样本', async () => {
  const cut = (steps: number, decodeMs: number, decodeTokens: number) => snapshotViews({
    sessionStats: { turns: steps ? 1 : 0, steps, decodeTokens, decodeMs },
    tokenUsage: { uncachedInputTokens: 22, outputTokens: 100_000 },
  }, makeSession([]));
  const early = await cut(0, 10, 5);
  assert.deepEqual([early.turns, early.steps, early.tokPerSec], [0, 0, undefined]);
  assert.equal(early.outputTokens, 100_000);
  for (const [ms, tokens] of [[0, 12], [-3, 5], [5, -3], [NaN, 42], [10, 2.5]] as const) {
    assert.equal((await cut(1, ms, tokens)).tokPerSec, undefined);
  }
  const read = await cut(2, 2500, 107);
  assert.equal(read.tokPerSec, 42.8);
  assert.equal(read.outputTokens, 100_000);
  assert.equal(read.inputTokens, 22);
  assert.equal(read.cacheHitPct, undefined);
});

test('同数值 finish 关闭替换槽，下一次尝试和截断前的样本都计入', async () => {
  const missing = { inputTokens: 100, outputTokens: 4, cacheWriteTokens: 0 };
  const exact = { ...missing, cacheReadTokens: 0 };
  for (const kind of ['max-tokens', 'error', 'aborted']) {
    const events = [
      assistantAttempt(1, 1, missing, 0),
      event('assistant/attempt', {
        turn: 1, step: 1, stream: [
          { type: 'chunk', time: 1, chunk: { type: 'usage', usage: missing } },
          { type: 'chunk', time: 2, chunk: { type: 'finish', reason: { kind } } },
        ],
      }, 1),
      event('compaction/start', { compactionId: 'c' }, 2),
      event('compaction/end', { compactionId: 'c' }, 3),
      assistantMessage(1, 1, exact, 4),
    ];
    const counted = events.reduce(foldUsageCacheProvenance, EMPTY_USAGE_CACHE_PROVENANCE);
    assert.equal(counted.samples, 2);
    assert.equal(counted.missingCacheRead, 1);
    const session = makeSession(events);
    const { builder, pushed } = makeUsageBuilder({
      tokenUsage: { uncachedInputTokens: 200, outputTokens: 8, cacheReadTokens: 0, cacheWriteTokens: 0 },
    }, session, events.slice(0, 1));
    for (const item of events.slice(1)) await builder.onEvent(item);
    const live = valuesOf(pushed);
    assert.equal(live.inputTokens, 200);
    assert.equal(live.cacheReadTokens, undefined);
    assert.equal(live.cacheWriteTokens, 0);
    assert.equal(live.cacheHitPct, undefined);
    builder.seedUsageCacheProvenance(session, events);
    await builder.refresh();
    assert.deepEqual(valuesOf(pushed), live);
  }
});

test('带 finish 但无 usage 按宿主保留现有样本，残页和缺口不能证明完整缓存', () => {
  const known = { inputTokens: 42, outputTokens: 1, cacheReadTokens: 0, cacheWriteTokens: 2 };
  const open = foldUsageCacheProvenance(EMPTY_USAGE_CACHE_PROVENANCE, assistantAttempt(2, 3, known));
  assert.equal(foldUsageCacheProvenance(open, event('assistant/attempt', {
    turn: 2, step: 3, stream: [{ type: 'chunk', chunk: { type: 'finish', reason: { kind: 'error' } } }],
  })), open);
  const tracker = new UsageCacheProvenanceTracker();
  const first = assistantMessage(1, 1, known, 0);
  const last = assistantMessage(2, 1, known, 2);
  const session = makeSession([]);
  for (const slice of [[last], [first, last]]) {
    tracker.seed(session, slice);
    assert.deepEqual(tracker.coverage(), EMPTY_USAGE_CACHE_COVERAGE);
  }
  tracker.seed(session, [first, event('compaction/end', {}, 1), last]);
  assert.deepEqual(tracker.coverage(), { sampled: true, cacheRead: true, cacheWrite: true });
});

test('占用量与容量各自可缺，缓存的非法值不会变成真实零', async () => {
  const usage = { inputTokens: 2, outputTokens: 1, cacheReadTokens: 0.5, cacheWriteTokens: 0 };
  const values = await snapshotViews({
    contextPressure: { contextWindow: 8192, pressureTokens: 1024 },
    tokenUsage: { uncachedInputTokens: 2, outputTokens: -1, cacheReadTokens: 0, cacheWriteTokens: 0 },
  }, makeSession([assistantMessage(1, 1, usage, 0)]));
  assert.deepEqual([values.contextUsed, values.contextMax, values.contextPct], [undefined, 8192, undefined]);
  assert.deepEqual([values.inputTokens, values.outputTokens, values.cacheReadTokens, values.cacheWriteTokens],
    [2, undefined, undefined, 0]);
});

test('固定宿主 sessionStats 只在结束步骤计数，失败、取消和截断均不漏记', async () => {
  const host = createRequire(resolve('../../scripts/host/package.json'));
  const { apply } = await import(pathToFileURL(host.resolve('@deepseek-ai/dsh-session-stats')).href);
  type Unit = {
    init(): unknown;
    apply(state: unknown, event: SessionEventLike): unknown;
    wire: { view(state: unknown): Record<string, number> };
  };
  let unit: Unit | undefined;
  await apply({ sessionProjections: { register(definition: Unit) { unit = definition; } } });
  assert.ok(unit);
  const stats: Unit = unit;
  let state = stats.init();
  const events: SessionEventLike[] = [];
  const emit = (type: string, data: unknown, time: number) => {
    const item = event(type, data, events.length, time);
    events.push(item);
    state = stats.apply(state, item);
  };
  const view = () => snapshotViews({ sessionStats: stats.wire.view(state) }, makeSession(events));
  for (const [index, kind] of ['max-tokens', 'error', 'aborted'].entries()) {
    const position = { turn: index + 1, step: 1 };
    const time = 1000 + index * 5000;
    emit('turn/start', { turn: position.turn }, time);
    emit('step/start', position, time);
    if (index === 0) {
      emit('assistant/message', {
        ...position, usage: { inputTokens: 100, outputTokens: 107 },
        stream: [{ type: 'text-chunks', index: 0, time0: time + 300, dt: [], texts: ['first'] }],
      }, time + 2800);
      const early = await view();
      assert.deepEqual([early.turns, early.steps, early.tokPerSec], [0, 0, undefined]);
    } else {
      emit('assistant/attempt', { ...position, stream: [] }, time + 2800);
    }
    emit('step/end', position, time + 2801);
    emit('turn/end', { turn: position.turn, reason: { kind } }, time + 2802);
    const values = await view();
    assert.deepEqual([values.turns, values.steps, values.tokPerSec, values.avgTTFT, values.llmTimeMs],
      [index + 1, index + 1, 42.8, 300, 2800]);
    assert.equal(values.outputTokens, undefined);
  }
});
