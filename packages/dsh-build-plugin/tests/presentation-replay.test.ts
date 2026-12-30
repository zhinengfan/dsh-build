/**
 * acceptance tests (presentation-model note): the projection must produce
 * IDENTICAL nodes whether it folds the complete `session.events` snapshot or
 * applies the same events incrementally from the live firehose
 * (identity / order / content). Also covers thinking projection and the
 * `surfaceOp` envelope forwarding (input).
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';

import { loadRawAddon } from './helpers/native.js';
import { PresentationProjector, foldTurnCopyText } from '../src/projection.js';
import { toPresentationEvent } from '../src/event-fold.js';
import type { JsonValue, PresentationEvent } from '../src/types.js';

/** Minimal lossless-JSON SessionEvent fixture (envelope + data). */
interface FixtureEvent {
  type: string;
  seq: number;
  time: number;
  data: JsonValue;
  surfaceOp?: unknown;
  sourceEventSeqs?: unknown;
}

function sessionEvent(e: FixtureEvent): never {
  return e as never;
}

/** The canonical Phase 1 replay fixture: a full turn incl. thinking + tools. */
function replayFixture(): FixtureEvent[] {
  return [
    { type: 'permission/preset', seq: 1, time: 1, data: { policy: 'default' } },
    { type: 'sandbox/mode', seq: 2, time: 2, data: { mode: 'standard' } },
    {
      type: 'user/message',
      seq: 3,
      time: 3,
      data: {
        id: 'u1',
        role: 'user',
        content: [{ type: 'text', text: '分析一下这个仓库' }],
        source: { kind: 'user' },
      },
      surfaceOp: 'append',
    },
    { type: 'turn/start', seq: 4, time: 4, data: { turn: 1 } },
    {
      type: 'tool/call',
      seq: 5,
      time: 5,
      data: {
        turn: 1,
        step: 1,
        callId: 'c1',
        name: 'bash',
        arguments: '{"command":"ls"}',
      },
    },
    {
      type: 'tool/result',
      seq: 6,
      time: 6,
      data: {
        turn: 1,
        step: 1,
        message: {
          id: 'm1',
          role: 'tool',
          content: [{ type: 'text', text: 'src  crates  docs' }],
          source: { kind: 'tool' },
        },
      },
      surfaceOp: 'append',
    },
    {
      type: 'assistant/message',
      seq: 7,
      time: 7,
      data: {
        turn: 1,
        step: 1,
        message: {
          id: 'a1',
          role: 'assistant',
          content: [
            { type: 'reasoning', text: '先看目录结构，再读关键文件' },
            { type: 'text', text: '这个仓库是 Rust + TS 项目。' },
          ],
          source: { kind: 'model' },
        },
        // DSH 0.1.5: a settled attempt embeds its compact stream record list.
        // The fold reads the authoritative `message.content` (already rendered
        // above) and never needs to expand this — it is here so the fixture
        // matches the real v2 event shape.
        stream: [
          { type: 'reasoning-chunks', time0: 5, index: 0, dt: [1], texts: ['先看目录结构', '，再读关键文件'] },
          { type: 'text-chunks', time0: 7, index: 1, dt: [], texts: ['这个仓库是 Rust + TS 项目。'] },
        ],
      },
      surfaceOp: 'append',
    },
    {
      type: 'turn/end',
      seq: 8,
      time: 8,
      data: { turn: 1, reason: { kind: 'completed' } },
    },
  ];
}

test('progress guidance projects only real assistant text in step order, with no generated percentages', () => {
  for (const showProgress of [false, true]) {
    const events: FixtureEvent[] = [];
    const append = (type: string, data: JsonValue, surfaceOp?: 'append') => {
      const seq = events.length;
      events.push({ type, data, seq, time: seq, surfaceOp });
    };
    append('turn/start', { turn: 1 });
    for (const step of [1, 2, 3]) {
      append('step/start', { turn: 1, step });
      const callId = 'check-' + step;
      const content: JsonValue[] = [];
      if (showProgress || step === 3) content.push({ type: 'text', text: step === 3 ? 'Results' : 'Phase ' + step });
      if (step < 3) content.push({ type: 'tool-call', id: callId, name: 'bash', arguments: '{}' });
      append('assistant/message', { turn: 1, step, message: { id: 'm-' + step, role: 'assistant', content,
        source: { provider: 'fixture', model: 'fixture' } } }, 'append');
      if (step < 3) {
        append('tool/call', { turn: 1, step, callId, name: 'bash', arguments: '{}' });
        append('tool/result', { turn: 1, step, message: {
          id: 'result-' + step, role: 'tool', toolCallId: callId, content: [{ type: 'text', text: 'ok' }],
        } }, 'append');
      }
      append('step/end', { turn: 1, step });
    }
    append('turn/end', { turn: 1, reason: { kind: 'completed' } });
    const replay = new PresentationProjector().fold(events.map(sessionEvent));
    const projector = new PresentationProjector();
    const live = events.map(e => projector.project(sessionEvent(e)));
    assert.deepEqual(live, replay);
    const sequence = live.flatMap(({ kind, payload }) => {
      const fields = payload as { content?: string; callId?: string };
      if (kind === 'assistant_message' && fields.content) return [fields.content];
      return kind === 'tool_call' ? [fields.callId] : [];
    });
    assert.deepEqual(sequence, showProgress
      ? ['Phase 1', 'check-1', 'Phase 2', 'check-2', 'Results']
      : ['check-1', 'check-2', 'Results']);
    assert.ok(!JSON.stringify(replay).includes('%'));
  }
});

test('fold 与增量 apply 产生相同节点（identity/order/content）', () => {
  const events = replayFixture();

  // Replay path: one fold over the immutable snapshot.
  const foldProjector = new PresentationProjector();
  const folded = foldProjector.fold(events.map(sessionEvent));

  // Live path: a fresh projector applies the same events incrementally.
  const liveProjector = new PresentationProjector();
  const incremental = events.map((e) => liveProjector.project(sessionEvent(e)));

  assert.equal(folded.length, incremental.length, 'same node count');
  for (let i = 0; i < folded.length; i += 1) {
    const a = folded[i]!;
    const b = incremental[i]!;
    assert.equal(a.seq, b.seq, `node ${i} seq`);
    assert.equal(a.kind, b.kind, `node ${i} kind`);
    assert.deepEqual(a.payload, b.payload, `node ${i} payload (seq ${a.seq})`);
    assert.deepEqual(a.surfaceOp, b.surfaceOp, `node ${i} surfaceOp`);
  }

  // Content spot checks: the settled message carries both the thinking and the
  // final text (DSH 0.1.5 no longer logs a chunk run for a successful attempt —
  // the compact record list rides `message.stream`, while the projection reads
  // the authoritative `message.content`).
  const settle = incremental.find((e) => e.kind === 'assistant_message');
  assert.deepEqual(settle?.payload, {
    turn: 1, step: 1,
    content: '这个仓库是 Rust + TS 项目。',
    thinking: '先看目录结构，再读关键文件',
  });
  assert.equal(
    incremental.some((e) => e.kind === 'assistant_chunk'),
    false,
    'a successful turn produces no chunk node in the replay fold',
  );
});

test('surfaceOp 信封转发（append 与 replace）', () => {
  const append = toPresentationEvent(
    sessionEvent({
      type: 'user/message',
      seq: 1,
      time: 1,
      data: { content: 'hi', role: 'user', id: 'x' },
      surfaceOp: 'append',
    }),
  );
  assert.equal(append.surfaceOp, 'append');

  const replace = toPresentationEvent(
    sessionEvent({
      type: 'assistant/message',
      seq: 2,
      time: 2,
      data: { content: 'v2' },
      // DSH 0.1.5 renamed the replace keys `start`/`end` → `startSeq`/`endSeq`.
      surfaceOp: { op: 'replace', startSeq: 1, endSeq: 4 },
    }),
  );
  assert.deepEqual(replace.surfaceOp, { op: 'replace', startSeq: 1, endSeq: 4 });

  // Non-surface kinds or malformed envelopes never fabricate a surfaceOp.
  const nonSurface = toPresentationEvent(
    sessionEvent({ type: 'turn/start', seq: 3, time: 3, data: { turn: 1 } }),
  );
  assert.equal(nonSurface.surfaceOp, undefined);

  const malformed = toPresentationEvent(
    sessionEvent({
      type: 'tool/result',
      seq: 4,
      time: 4,
      data: { callId: 'c1' },
      surfaceOp: { op: 'weird' },
    }),
  );
  assert.equal(malformed.surfaceOp, undefined);
});

test('step start/end 保留 boundary，避免同 turn 多 step 覆盖 presentation identity', () => {
  const start = toPresentationEvent(
    sessionEvent({ type: 'step/start', seq: 1, time: 1, data: { turn: 7, step: 2 } }),
  );
  const end = toPresentationEvent(
    sessionEvent({ type: 'step/end', seq: 2, time: 2, data: { turn: 7, step: 2 } }),
  );
  assert.deepEqual(start.payload, { turn: 7, step: 2, boundary: 'start' });
  assert.deepEqual(end.payload, { turn: 7, step: 2, boundary: 'end' });
});

test('未知事件保留原始类型且不丢 payload', () => {
  const unknown = toPresentationEvent(
    sessionEvent({
      type: 'memory/recall',
      seq: 1,
      time: 1,
      data: { memories: 3 },
    }),
  );
  assert.equal(unknown.kind, 'memory/recall');
  assert.deepEqual(unknown.payload, { memories: 3 });
});

test('DSH retry lifecycle events map to the DEC-09 runtime projections', () => {
  const retry = toPresentationEvent(
    sessionEvent({ type: 'llm/retry', seq: 1, time: 1, data: { failure: 'rate limit' } }),
  );
  const started = toPresentationEvent(
    sessionEvent({ type: 'llm/retry-started', seq: 2, time: 2, data: {} }),
  );
  assert.equal(retry.kind, 'llm_retry');
  assert.equal(started.kind, 'llm_retry_started');
});

test('command/run 与 command/done 是 log-only meta，映射为 session_meta', () => {
  const run = toPresentationEvent(
    sessionEvent({ type: 'command/run', seq: 1, time: 1, data: { commandId: 'c1', name: 'exit' } }),
  );
  const done = toPresentationEvent(
    sessionEvent({ type: 'command/done', seq: 2, time: 2, data: { commandId: 'c1', result: { kind: 'success' } } }),
  );
  assert.equal(run.kind, 'session_meta', 'command/run is a meta audit event, not an unknownFallback row');
  assert.equal(done.kind, 'session_meta', 'command/done is a meta audit event, not an unknownFallback row');
});

test('投影器可跨 turn 复用且释放已 settle 的 assembler', () => {
  const projector = new PresentationProjector();
  const events = replayFixture();
  const first = events.map((e) => projector.project(sessionEvent(e)));
  // Second turn with the same projector: assembler map must not leak content.
  const second = projector.project(
    sessionEvent({
      type: 'assistant/attempt',
      seq: 16,
      time: 16,
      data: {
        turn: 2,
        step: 1,
        stream: [{ type: 'chunk', time: 16, chunk: { type: 'text-delta', index: 0, text: '新 turn' } }],
      },
    }),
  );
  assert.equal(first[first.length - 1]!.kind, 'turn');
  assert.equal(
    (second.payload as { text?: string }).text,
    '新 turn',
    'fresh per-turn assembly',
  );
});

test('DSH 0.1.5：assistant/attempt 折回完整文本投影（失败/重试/取消的 attempt 不丢内容）', () => {
  const projector = new PresentationProjector();
  const projected = projector.project(
    sessionEvent({
      type: 'assistant/attempt',
      seq: 9,
      time: 9,
      data: {
        turn: 1,
        step: 1,
        stream: [
          { type: 'chunk', time: 9, chunk: { type: 'block-start', index: 0, blockType: 'reasoning' } },
          { type: 'chunk', time: 9, chunk: { type: 'reasoning-delta', index: 0, text: '先看目录结构' } },
          { type: 'chunk', time: 9, chunk: { type: 'reasoning-delta', index: 0, text: '，再读关键文件' } },
          { type: 'chunk', time: 9, chunk: { type: 'block-start', index: 1, blockType: 'text' } },
          { type: 'chunk', time: 9, chunk: { type: 'text-delta', index: 1, text: '这个仓库是 ' } },
          { type: 'chunk', time: 9, chunk: { type: 'text-delta', index: 1, text: 'Rust + TS 项目。' } },
        ],
      },
    }),
  );
  assert.equal(projected.kind, 'assistant_attempt', 'a settled attempt must survive delta coalescing');
  assert.equal(projected.seq, 9, 'the durable attempt keeps its log seq (not transient)');
  assert.equal(projected.transient, undefined, 'a durable attempt is never transient');
  assert.deepEqual(projected.payload, {
    turn: 1, step: 1,
    text: '这个仓库是 Rust + TS 项目。',
    thinking: '先看目录结构，再读关键文件',
  });

  // The compact record form (what the host actually writes) expands identically.
  const compact = projector.project(
    sessionEvent({
      type: 'assistant/attempt',
      seq: 10,
      time: 10,
      data: {
        turn: 1,
        step: 2,
        stream: [
          { type: 'text-chunks', time0: 10, index: 0, dt: [1], texts: ['第一段', '第二段'] },
        ],
      },
    }),
  );
  assert.deepEqual(compact.payload, { turn: 1, step: 2, text: '第一段第二段' });

  // Keep identity, without forwarding an unverifiable provider stream.
  const broken = projector.project(
    sessionEvent({
      type: 'assistant/attempt',
      seq: 11,
      time: 11,
      data: { turn: 1, step: 3, stream: [{ type: 'nope' }] },
    }),
  );
  assert.equal(broken.kind, 'assistant_attempt');
  assert.deepEqual(broken.payload, { turn: 1, step: 3 }, 'malformed stream is not exported');
});

test('DSH 0.1.5：agent/assistant-stream 实时帧投影为 transient 全量文本', () => {
  const projector = new PresentationProjector();
  // A chunk before any `start` frame has no live block to update.
  assert.equal(
    projector.projectAssistantStreamFrame({ type: 'chunk', chunk: { type: 'text-delta', index: 0, text: 'x' } }, 4),
    null,
  );
  // `start` opens the block (nothing to render itself); it also resets any
  // previous attempt's assembly.
  assert.equal(
    projector.projectAssistantStreamFrame({ type: 'start', turn: 1, step: 1, attemptId: 'a1', revision: 1 }, 4),
    null,
  );
  const first = projector.projectAssistantStreamFrame(
    { type: 'chunk', chunk: { type: 'text-delta', index: 0, text: '你好' } },
    4,
  );
  assert.equal(first?.kind, 'assistant_chunk');
  assert.equal(first?.transient, true, 'live frames carry no durable seq');
  assert.equal(first?.seq, 4, 'seq is the caller-supplied durable watermark');
  assert.deepEqual(first?.payload, { text: '你好' });
  // Every frame is the CURRENT FULL projection (replace semantics, crate §2).
  const second = projector.projectAssistantStreamFrame(
    { type: 'chunk', chunk: { type: 'text-delta', index: 0, text: '，世界' } },
    4,
  );
  assert.deepEqual(second?.payload, { text: '你好，世界' });
  // Reasoning rides the same projection as `thinking`.
  const third = projector.projectAssistantStreamFrame(
    { type: 'chunk', chunk: { type: 'reasoning-delta', index: 1, text: '在想' } },
    4,
  );
  assert.deepEqual(third?.payload, { text: '你好，世界', thinking: '在想' });
  // `end` renders nothing — the durable settlement already released the block.
  assert.equal(projector.projectAssistantStreamFrame({ type: 'end', attemptId: 'a1', revision: 1 }, 4), null);
});

test('DSH 0.1.5：durable assistant/attempt 覆盖实时帧投影，不叠加文本（live == replay）', () => {
  const projector = new PresentationProjector();
  projector.projectAssistantStreamFrame({ type: 'start', turn: 1, step: 1, attemptId: 'a1', revision: 1 }, 4);
  const live = projector.projectAssistantStreamFrame(
    { type: 'chunk', chunk: { type: 'text-delta', index: 0, text: 'Hello world' } },
    4,
  );
  assert.deepEqual(live?.payload, { text: 'Hello world' });

  // The host settles a failed/cancelled attempt as `assistant/attempt` carrying
  // that attempt's COMPLETE stream — the very same `live.stream` a successful
  // `assistant/message` embeds (dsh-agent-loop). The live frames above already
  // fed those deltas into the `${turn}:${step}` block, so the durable record
  // must assemble FRESH: appending to the live partial would print the whole
  // attempt twice, and replay (fresh projector) would disagree with live.
  const attempt: FixtureEvent = {
    type: 'assistant/attempt',
    seq: 5,
    time: 5,
    data: {
      turn: 1,
      step: 1,
      stream: [{ type: 'text-chunks', time0: 5, index: 0, dt: [], texts: ['Hello world'] }],
    },
  };
  const durable = projector.project(sessionEvent(attempt));
  assert.deepEqual(durable.payload, { turn: 1, step: 1, text: 'Hello world' });
  assert.deepEqual(
    new PresentationProjector().project(sessionEvent(attempt)).payload,
    durable.payload,
    'replay of the same log equals the live projection',
  );

  // `end` closes the live attempt: a later bare `chunk` (no new `start`) must
  // not resurrect the settled block — an abandoned live projection would
  // otherwise show text the log cannot reproduce.
  assert.equal(
    projector.projectAssistantStreamFrame({ type: 'end', attemptId: 'a1', revision: 1 }, 5),
    null,
  );
  assert.equal(
    projector.projectAssistantStreamFrame({ type: 'chunk', chunk: { type: 'text-delta', index: 0, text: 'late' } }, 5),
    null,
    'a chunk after end has no live block',
  );

  // Two settled attempts on the same turn:step (retry / stream error) must not
  // concatenate either: each record is that attempt's own complete stream.
  const retried = (seq: number, text: string): FixtureEvent => ({
    type: 'assistant/attempt',
    seq,
    time: seq,
    data: { turn: 2, step: 1, stream: [{ type: 'text-chunks', time0: seq, index: 0, dt: [], texts: [text] }] },
  });
  assert.deepEqual(projector.project(sessionEvent(retried(6, 'first'))).payload, { turn: 2, step: 1, text: 'first' });
  assert.deepEqual(projector.project(sessionEvent(retried(7, 'second'))).payload, { turn: 2, step: 1, text: 'second' });

  const live2 = new PresentationProjector();
  live2.projectAssistantStreamFrame({ type: 'start', turn: 3, step: 1, attemptId: 'a3', revision: 1 }, 8);
  assert.deepEqual(
    live2.projectAssistantStreamFrame({ type: 'chunk', chunk: { type: 'text-delta', index: 0, text: 'unverifiable' } }, 8)
      ?.payload,
    { text: 'unverifiable' },
  );
  const malformed = live2.project(
    sessionEvent({
      type: 'assistant/attempt',
      seq: 9,
      time: 9,
      data: { turn: 3, step: 1, stream: [{ type: 'nope' }] },
    }),
  );
  assert.deepEqual(malformed.payload, { turn: 3, step: 1 }, 'no stale live text or raw stream');
});

test('R5 §4：assistant_message 投影保留官方 usage/interrupted 字段供 Rust fold 渲染', () => {
  const projector = new PresentationProjector();
  const projected = projector.project(
    sessionEvent({
      type: 'assistant/message',
      seq: 30,
      time: 1_700_000_000_000,
      data: {
        turn: 1,
        step: 1,
        message: { role: 'assistant', content: [{ type: 'text', text: '回答正文' }] },
        usage: { inputTokens: 2651, outputTokens: 609, cacheReadTokens: 7808, reasoningTokens: 362 },
        interrupted: true,
      },
    }),
  );
  assert.equal(projected.kind, 'assistant_message');
  const payload = projected.payload as { content?: string; usage?: unknown; interrupted?: unknown };
  assert.equal(payload.content, '回答正文', '正文照常投影');
  assert.deepEqual(
    payload.usage,
    { inputTokens: 2651, outputTokens: 609, cacheReadTokens: 7808, reasoningTokens: 362 },
    'usage 原样转发（Rust 元数据行的数据源）',
  );
  assert.equal(payload.interrupted, true, 'interrupted 原样转发');
  // 无 usage 的消息不携带该键（诚实降级，Rust 不渲染该行）。
  const plain = projector.project(
    sessionEvent({
      type: 'assistant/message',
      seq: 31,
      time: 31,
      data: { turn: 1, step: 2, message: { role: 'assistant', content: [{ type: 'text', text: 'x' }] } },
    }),
  );
  const plainPayload = plain.payload as Record<string, unknown>;
  assert.equal('usage' in plainPayload, false);
  assert.equal('interrupted' in plainPayload, false);
});

test('R6 §2：todo/write 整表快照走产品 fold，官方 payload 原样转发', () => {
  const todos = [
    { content: '探测 rc.1 seam', status: 'completed' },
    { content: '实施 Tasks Pane', status: 'in_progress' },
    { content: '收口 PTY', status: 'pending' },
  ];
  const data = { todos: JSON.parse(JSON.stringify(todos)) as typeof todos };
  // 单事件映射（live 路径）与完整 fold（replay/resync 路径）必须同构，
  // kind 改写为 todo_write 而 payload 的官方字段不得被改写或丢失。
  const single = toPresentationEvent(
    sessionEvent({ type: 'todo/write', seq: 9, time: 1000, data }),
  );
  assert.equal(single.kind, 'todo_write');
  assert.deepEqual(single.payload, { todos });

  const foldProjector = new PresentationProjector();
  const folded = foldProjector.fold([
    sessionEvent({ type: 'turn/start', seq: 8, time: 999, data: { turn: 1 } }),
    sessionEvent({ type: 'todo/write', seq: 9, time: 1000, data }),
  ]);
  assert.equal(folded.length, 2, 'todo/write 不新增节点也不吞节点');
  assert.equal(folded[1]!.kind, 'todo_write');
  assert.deepEqual(
    folded[1]!.payload,
    { todos },
    '整表 payload 原样（status 官方枚举逐项保留）',
  );
});

test('R6 §5：child transcript 事件走同一产品 fold，官方字段完整且 unknown/plugin 继续 generic', () => {
  const childLog = [
    sessionEvent({
      type: 'tool/call',
      seq: 2,
      time: 2,
      data: { turn: 1, step: 1, callId: 'cc1', name: 'bash', arguments: '{"command":"ls"}' },
    }),
    sessionEvent({
      type: 'tool/result',
      seq: 3,
      time: 3,
      data: {
        turn: 1,
        step: 1,
        message: {
          id: 'cm1',
          role: 'tool',
          content: [{ type: 'text', text: 'src  crates' }],
          source: { kind: 'tool' },
        },
      },
      surfaceOp: 'append',
    }),
    sessionEvent({ type: 'plugin/custom', seq: 4, time: 4, data: { intact: true } }),
  ];
  const folded = new PresentationProjector().fold(childLog);
  assert.equal(folded.length, 3, 'child log 每条事件都投影，不丢');
  assert.equal(folded[0]!.kind, 'tool_call');
  assert.deepEqual(
    folded[0]!.payload,
    { turn: 1, step: 1, callId: 'cc1', name: 'bash', arguments: '{"command":"ls"}' },
    '官方 tool/call 字段原样（transcript 不猜 tool card）',
  );
  assert.equal(folded[1]!.kind, 'tool_result');
  assert.deepEqual(folded[1]!.surfaceOp, 'append', 'surfaceOp 信封照常转发');
  assert.equal(folded[2]!.kind, 'plugin/custom', 'unknown/plugin 保留原始类型');
  assert.deepEqual(folded[2]!.payload, { intact: true });
});


test('foldTurnCopyText：只取回合内 user+assistant 正文，技术节点与工具/思考不参与', async () => {
  const { foldTurnCopyText } = await import('../src/projection.js');
  const events = [
    // 回合 1 前：会话级技术事件（不应出现在任何回合折取里）。
    sessionEvent({ type: 'agent/inbox/spliced', seq: 1, time: 1, data: { inserted: [], removedCount: 1, start: 0, target: 'next-turn' } }),
    sessionEvent({ type: 'turn/start', seq: 2, time: 2, data: { turn: 1 } }),
    // 回合 1 内：请求组装 / title-llm 技术载荷（泄漏源，body=原始 JSON）。
    sessionEvent({ type: 'agent/request-assembled', seq: 3, time: 3, data: { message: { role: 'system', content: [{ type: 'text', text: 'You are an AI agent powered by DeepSeek Harness.' }] }, step: 1, turn: 1 } }),
    // DSH 上下文注入载体：同为 user/message 但 source.kind ≠ user —— 不是用户正文。
    sessionEvent({ type: 'user/message', seq: 4, time: 4, data: { id: 'c1', role: 'user', content: [{ type: 'text', text: '<system-reminder>The following workspace instructions may be relevant.</system-reminder>' }], source: { kind: 'agent-instructions', form: 'instructions' } } }),
    sessionEvent({ type: 'user/message', seq: 5, time: 5, data: { id: 'c2', role: 'user', content: [{ type: 'text', text: 'Current runtime context. This snapshot supersedes earlier runtime-context snapshots.' }], source: { kind: 'runtime-context', form: 'snapshot', sections: [{ name: 'runtime', text: 'Current runtime context. This snapshot supersedes earlier runtime-context snapshots.' }] } } }),
    sessionEvent({ type: 'user/message', seq: 6, time: 6, data: { id: 'c3', role: 'user', content: [{ type: 'text', text: '<system-reminder>A skill is a reusable set of task-specific instructions.</system-reminder>' }], source: { kind: 'skill-catalog', form: 'catalog' } } }),
    sessionEvent({ type: 'user/message', seq: 7, time: 7, data: { id: 'u1', role: 'user', content: [{ type: 'text', text: '回答一个字：好' }], source: { kind: 'user' } } }),
    sessionEvent({ type: 'session/title-llm-request', seq: 8, time: 8, data: { maxTokens: 64, messageSeqs: [7], system: 'Create a concise title' } }),
    sessionEvent({ type: 'tool/call', seq: 9, time: 9, data: { turn: 1, step: 1, callId: 'c1', name: 'bash', arguments: '{"command":"ls"}' } }),
    sessionEvent({
      type: 'assistant/message',
      seq: 10,
      time: 10,
      data: { turn: 1, step: 1, message: { id: 'a1', role: 'assistant', content: [{ type: 'reasoning', text: '内部思考' }, { type: 'text', text: '好' }], source: { kind: 'model' } } },
    }),
    sessionEvent({ type: 'turn/end', seq: 11, time: 11, data: { turn: 1, reason: 'completed' } }),
    sessionEvent({ type: 'turn/start', seq: 12, time: 12, data: { turn: 2 } }),
    sessionEvent({ type: 'user/message', seq: 13, time: 13, data: { id: 'u2', role: 'user', content: [{ type: 'text', text: '第二个问题' }], source: { kind: 'user' } } }),
    sessionEvent({
      type: 'assistant/message',
      seq: 14,
      time: 14,
      data: { turn: 2, step: 1, message: { id: 'a2', role: 'assistant', content: [{ type: 'text', text: '第二个回答' }], source: { kind: 'model' } } },
    }),
  ] as never[];
  const turn1 = foldTurnCopyText(events, 1);
  assert.ok(turn1 !== null);
  assert.equal(turn1, '回答一个字：好\n\n好');
  // 泄漏断言：内部令牌一概不出现（口径，含上下文注入载体）。
  for (const token of ['You are an AI agent', 'system-reminder', 'inserted', 'removedCount', 'maxTokens', 'Current runtime context', 'skill is a reusable', '内部思考', '{"command"']) {
    assert.ok(!turn1.includes(token), `回合正文不得含 ${token}`);
  }
  // 回合边界：回合 2 只含自己的正文（不泄漏回合 1）。
  assert.equal(foldTurnCopyText(events, 2), '第二个问题\n\n第二个回答');
  // 缺回合 → null（调用方给中性提示）。
  assert.equal(foldTurnCopyText(events, 3), null);
  assert.equal(foldTurnCopyText([], 1), null);
});

test('foldTurnCopyText：仅保留未被替换的末次尝试', async () => {
  const { foldTurnCopyText } = await import('../src/projection.js');
  const events = [
    sessionEvent({ type: 'turn/start', seq: 1, time: 1, data: { turn: 1 } }),
    sessionEvent({ type: 'user/message', seq: 2, time: 2, data: { id: 'u1', role: 'user', content: [{ type: 'text', text: '写首诗' }], source: { kind: 'user' } } }),
    // DSH 0.1.5：未落 assistant/message 的 attempt（取消/重试）折回全文投影。
    sessionEvent({
      type: 'assistant/attempt',
      seq: 3,
      time: 3,
      data: {
        turn: 1,
        step: 1,
        stream: [{ type: 'text-chunks', time0: 3, index: 0, dt: [], texts: ['未完成的草稿'] }],
      },
    }),
  ] as never[];
  assert.equal(foldTurnCopyText(events, 1), '写首诗\n\n未完成的草稿');
});

/** Silence unused-type lint: the PresentationEvent import is used by doc. */
export type { PresentationEvent };


test('projection: a settled inbox shell and its delivered user/message both map to the same Shell DTO identity', () => {
  const shell = {
    id: 'shell-msg-1',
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
  const inbox = sessionEvent({
    type: 'agent/inbox/spliced', seq: 1, time: 1,
    data: { target: 'next-step', start: 0, inserted: [shell] },
  });
  const delivered = sessionEvent({
    type: 'user/message', seq: 2, time: 2, data: shell, surfaceOp: 'append',
  } as never);

  const folded = new PresentationProjector().fold([inbox, delivered]);
  assert.equal(folded.length, 2);
  assert.equal(folded[0]!.kind, 'dsh-build/shell');
  assert.equal(folded[1]!.kind, 'dsh-build/shell');
  const first = folded[0]!.payload as { executionId?: unknown; seq?: unknown };
  const second = folded[1]!.payload as { executionId?: unknown; seq?: unknown };
  assert.equal(first.executionId, 'shell-exec-1');
  assert.equal(second.executionId, 'shell-exec-1');
  assert.equal(first.seq, 1);
  assert.equal(second.seq, 2);
  assert.equal(folded[0]!.seq, 1, 'inbox insert keeps its event seq (Rust latest-wins advances it later)');
  assert.equal(folded[1]!.seq, 2, 'delivered user/message keeps the later event seq');

  // A non-shell inbox splice must not leak Generic JSON into the timeline.
  const bookkeeping = sessionEvent({
    type: 'agent/inbox/spliced', seq: 3, time: 3,
    data: { target: 'next-turn', start: 0, removedCount: 1, inserted: [] },
  });
  assert.equal(new PresentationProjector().fold([bookkeeping])[0]!.kind, 'session_meta');
});

test('RC2 turn end facts survive TS live replay, N-API, serde and a Rust warm history restore', () => {
  const native = loadRawAddon();
  const answer = replayFixture().find(e => e.type === 'assistant/message')!;
  const start: FixtureEvent = { type: 'turn/start', seq: 1, time: 1, data: { turn: 1 } };
  const step = { type: 'step/start', seq: 2, time: 2, data: { turn: 1, step: 1 } };
  const final = { ...answer, seq: 3, time: 3 };
  const laterTool = { type: 'tool/result', surfaceOp: 'append', seq: 4, time: 4,
    data: { turn: 1, step: 1, message: { role: 'tool', content: [{ type: 'text', text: 'tool result' }] } } };
  const empty = { ...final, data: { turn: 1, step: 1,
    message: { role: 'assistant', content: [{ type: 'text', text: '   ' }, { type: 'reasoning', text: 'thought' }] } } };
  const retry = { type: 'llm/retry', seq: 4, time: 4, data: { turn: 1, step: 1 } };
  const check = (kind: string, inputs: FixtureEvent[], hasText: boolean | null, unavailable: string | null) => {
    const reason = { kind, detail: { code: 7 } };
    const end = { type: 'turn/end', seq: 9, time: 9, data: { turn: 1, reason } };
    const events = [...inputs, end].map(sessionEvent);
    const replay = new PresentationProjector('source').fold(events);
    const projector = new PresentationProjector('source');
    const live = events.map(event => projector.project(event));
    assert.deepEqual(replay, live);
    assert.deepEqual((live.at(-1)!.payload as Record<string, unknown>).reason, reason);
    const expected = [{ turn: 1, boundary: 9, reason: kind, hasFinalAssistantText: hasText, unavailable }];
    assert.deepEqual(native.testTurnEnds(live, false), expected);
    assert.deepEqual(native.testTurnEnds(replay, true), expected);
  };
  for (const kind of ['completed', 'aborted', 'max-tokens', 'error', 'interrupted', 'blocked', 'extension']) {
    check(kind, [start, step, final, laterTool], true, kind === 'interrupted' ? 'interrupted' : null);
  }
  check('aborted', [start, step, { ...final, data: { ...final.data as object, interrupted: true } }], true, null);
  check('completed', [start, step, empty], false, 'no-assistant-text');
  check('completed', [start, step, final, retry], false, 'no-assistant-text');
  const started = { ...retry, type: 'llm/retry-started' };
  const replacement = { ...empty, seq: 4, surfaceOp: { op: 'replace', startSeq: 3, endSeq: 3 } };
  for (const cleared of [started, replacement]) {
    check('completed', [start, step, final, cleared], false, 'no-assistant-text');
    check('completed', [start, step, final, cleared, { ...final, seq: 5 }], true, null);
    check('completed', [start, step, final, { ...cleared, data: { ...cleared.data, step: 2 } }], true, null);
  }
  check('completed', [start, step, final, { ...retry, data: { turn: 1, step: 2 } }], true, null);
  check('error', [start, step, { ...final, type: 'assistant/attempt' }], false, 'no-assistant-text');
  check('error', [step, final], null, 'incomplete-projection');
  assert.deepEqual(native.testTurnEnds(new PresentationProjector().fold([start, step, final].map(sessionEvent)), true), []);
});

test('重试前后编号、截断上限与最终回答只属于各自的尝试', () => {
  const events: FixtureEvent[] = [];
  function add(type: string, data: JsonValue) {
    events.push({ type, data, seq: events.length, time: events.length });
  }
  function settle(type: string, text: string, finish: Record<string, JsonValue>) {
    add(type, {
      turn: 1, step: 2,
      ...(type === 'assistant/message' ? { message: { content: [{ type: 'text', text }] } } : {}),
      stream: [
        { type: 'text-chunks', time0: 1, index: 0, dt: [], texts: [text] },
        { type: 'chunk', time: 2, chunk: { type: 'finish', ...finish } },
      ],
    });
  }
  const sample = 'private-example';
  const failure = { code: 'RATE_LIMIT', message: `Authorization: Bearer ${sample}`, traceId: 'trace-1' };
  const retry = { turn: 1, step: 2, retryId: 'chain', retry: 1 };
  add('turn/start', { turn: 1 });
  add('step/start', { turn: 1, step: 2 });
  settle('assistant/attempt', 'draft', { reason: { kind: 'error', failure }, requestId: 'wrong' });
  add('llm/retry', { ...retry, failure });
  add('llm/retry-started', retry);
  settle('assistant/attempt', 'retry A', { reason: { kind: 'max-tokens', maxTokens: 321 }, requestId: 'r-2' });
  settle('assistant/attempt', 'retry B', { reason: { kind: 'max-tokens' }, traceId: 't-3' });
  settle('assistant/message', 'final', { reason: { kind: 'max-tokens' }, requestId: 'r-4' });
  add('step/end', { turn: 1, step: 2 });
  add('turn/end', { turn: 1, reason: { kind: 'max-tokens' } });
  const source = events.map(sessionEvent);
  const replay = new PresentationProjector().fold(source);
  const live = new PresentationProjector();
  assert.deepEqual(replay, source.map(e => live.project(e)));
  assert.ok(!JSON.stringify(replay).includes(sample));
  assert.doesNotMatch(JSON.stringify(replay), /wrong/);
  assert.partialDeepStrictEqual(replay[2]!.payload, { finish: { traceId: 'trace-1', code: 'RATE_LIMIT' } });
  assert.partialDeepStrictEqual(replay[3]!.payload, { attemptSeq: 2, failure: { traceId: 'trace-1' } });
  assert.partialDeepStrictEqual(replay[4]!.payload, { attemptSeq: 2 });
  assert.partialDeepStrictEqual(replay[5]!.payload, { finish: { requestId: 'r-2', maxTokens: 321 } });
  assert.deepEqual((replay[6]!.payload as Record<string, JsonValue>).finish, { kind: 'max-tokens', traceId: 't-3' });
  assert.deepEqual((replay.at(-1)!.payload as Record<string, JsonValue>).reason,
    { kind: 'max-tokens', finish: { kind: 'max-tokens', requestId: 'r-4' } });
  assert.equal(foldTurnCopyText(source, 1), 'final');
});

test('重试后无新结算、跨步或不同失败不能借用旧的编号', () => {
  const projector = new PresentationProjector();
  const project = (seq: number, type: string, data: JsonValue) => projector.project(sessionEvent({ type, seq, time: seq, data }));
  const position = { turn: 1, step: 1 };
  const fail = () => project(1, 'assistant/attempt', {
    ...position, stream: [{ type: 'chunk', time: 1, chunk: { type: 'finish', reason: {
      kind: 'error', failure: { code: 'X', message: 'bad', requestId: 'req-one' },
    } } }],
  });
  const end = (code: string) => project(5, 'turn/end', {
    turn: 1, reason: { kind: 'error', error: { code, traceId: 'trace-only', message: 'bad' } },
  });
  fail();
  assert.partialDeepStrictEqual(end('X').payload, { reason: { error: { traceId: 'trace-only', requestId: 'req-one' } } });
  fail();
  assert.doesNotMatch(JSON.stringify(end('Y')), /req-one/);
  fail();
  const different = project(5, 'turn/end', {
    turn: 1, reason: { kind: 'error', error: { code: 'X', requestId: 'req-two' } },
  });
  assert.deepEqual(different.payload, { turn: 1, reason: { kind: 'error', error: { code: 'X', requestId: 'req-two' } } });
  fail();
  project(2, 'llm/retry-started', position);
  assert.doesNotMatch(JSON.stringify(end('X')), /req-one/);
  fail();
  project(3, 'step/start', { turn: 1, step: 2 });
  assert.doesNotMatch(JSON.stringify(end('X')), /req-one/);
});

test('流事件按 attemptId 和 revision 隔离，放弃时清除临时流', () => {
  const projector = new PresentationProjector();
  const push = (attemptId: string, revision: number, type: string) => projector.projectAssistantStreamFrame({
    attemptId, revision, type, turn: 1, step: 1, outcome: { kind: 'abandoned' },
    chunk: { type: 'text-delta', index: 0, text: attemptId },
  }, 2);
  push('A', 1, 'start');
  push('A', 2, 'chunk');
  push('B', 3, 'start');
  assert.equal(push('A', 4, 'end'), null);
  assert.equal(push('A', 5, 'chunk'), null);
  assert.deepEqual(push('B', 6, 'chunk')?.payload, { text: 'B' });
  assert.equal(push('B', 6, 'chunk'), null);
  assert.deepEqual(push('B', 7, 'end')?.payload, { abandoned: true });
  assert.equal(push('B', 8, 'chunk'), null);
});

test('自动和手动压缩只保留一个摘要，近期引用前置、后置均取外层框架', () => {
  for (const before of [false, true]) {
    const quote = '\n\n<recent-messages>\n  recent\n\nend\n</recent-messages>';
    const content = [
      { type: 'text', text: 'preamble' + (before ? quote : '') + '\n\n<compacted-summary>' },
      { type: 'text', text: 'summary\n\n<recent-messages>\nnot the frame\n</recent-messages>' },
      { type: 'text', text: '</compacted-summary>' + (before ? '' : quote) },
    ];
    const source = { kind: 'compact-checkpoint', compactionId: 'c1' };
    const checkpoint = new PresentationProjector().project(sessionEvent({
      type: 'user/message', seq: 10, time: 10, data: { content, source },
      surfaceOp: { op: 'replace', startSeq: 1, endSeq: 6 }, sourceEventSeqs: [8, 9, 1, 6],
    }));
    assert.deepEqual(checkpoint.display, { node: false });
    assert.deepEqual(checkpoint.payload, { source, recent: '  recent\n\nend' });
    assert.deepEqual(checkpoint.sourceEventSeqs, [8, 9, 1, 6]);
  }
});
