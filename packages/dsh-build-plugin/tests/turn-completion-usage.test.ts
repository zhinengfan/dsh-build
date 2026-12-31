/**
 * Per-turn completion usage (approved completion info).
 *
 * The projection feeds `turn/end` with the official
 * `deriveTurnTokenUsage` aggregate over that turn's durable Session Log
 * events. These tests pin the official boundaries we rely on:
 * - exact provider buckets, including retries that add a second attempt;
 * - no aggregate when the attempt lifecycle is incomplete or contradictory;
 * - optional cache buckets stay absent (never invented as 0);
 * - the same projector produces the same result for replay and live;
 * - each turn owns its own aggregate (no cross-turn carry).
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';

import { PresentationProjector } from '../src/projection.js';
import type { JsonValue, PresentationEvent } from '../src/types.js';

interface FixtureEvent {
  type: string;
  seq: number;
  time: number;
  data: JsonValue;
}

function sessionEvent(e: FixtureEvent): never {
  return e as never;
}

interface UsageFixture {
  inputTokens: number;
  outputTokens: number;
  totalTokens?: number;
  cacheReadTokens?: number;
  cacheWriteTokens?: number;
  reasoningTokens?: number;
}

function usage(
  inputTokens: number,
  outputTokens: number,
  extra: Omit<UsageFixture, 'inputTokens' | 'outputTokens'> = {},
): UsageFixture {
  return { inputTokens, outputTokens, ...extra };
}

function message(
  turn: number,
  step: number,
  sample: UsageFixture,
  text = 'ok',
): FixtureEvent {
  return {
    type: 'assistant/message',
    seq: 0,
    time: 0,
    data: {
      turn,
      step,
      message: {
        role: 'assistant',
        content: [{ type: 'text', text }],
        source: { provider: 'demo', model: 'demo-3.0-flash' },
      },
      usage: sample as unknown as JsonValue,
    },
  };
}

/** Assign fresh seq/time after a logical turn has been assembled. */
function numbered(events: FixtureEvent[], startSeq: number, startTime: number): FixtureEvent[] {
  return events.map((event, index) => ({
    ...event,
    seq: startSeq + index,
    time: startTime + index,
  }));
}

/** One exact completed turn: start → step → attempt → step end → turn end. */
function completedTurn(
  turn: number,
  startSeq: number,
  sample: UsageFixture,
  options: { stepStart?: boolean } = {},
): FixtureEvent[] {
  const stepStart = options.stepStart ?? true;
  return numbered(
    [
      { type: 'turn/start', seq: 0, time: 0, data: { turn } },
      ...(stepStart ? [{ type: 'step/start', seq: 0, time: 0, data: { turn, step: 1 } }] : []),
      message(turn, 1, sample),
      { type: 'step/end', seq: 0, time: 0, data: { turn, step: 1 } },
      {
        type: 'turn/end',
        seq: 0,
        time: 0,
        data: { turn, reason: { kind: 'completed' } },
      },
    ],
    startSeq,
    startSeq * 1_000,
  );
}

function turnEnd(events: PresentationEvent[]): PresentationEvent {
  const end = events.find(
    (event) => event.kind === 'turn' && (event.payload as { reason?: unknown }).reason !== undefined,
  );
  assert.ok(end, 'turn/end projection exists');
  return end;
}

function turnUsage(end: PresentationEvent): Record<string, JsonValue> | undefined {
  const value = (end.payload as { turnUsage?: unknown }).turnUsage;
  return value === undefined ? undefined : (value as Record<string, JsonValue>);
}

test('completed turn carries the exact official total and cache buckets', () => {
  const projector = new PresentationProjector();
  const events = completedTurn(
    1,
    1,
    usage(1_000, 200, {
      totalTokens: 1_500,
      cacheReadTokens: 300,
      cacheWriteTokens: 0,
      reasoningTokens: 50,
    }),
  );
  const end = turnEnd(events.map((event) => projector.project(sessionEvent(event))));
  assert.deepEqual(turnUsage(end), {
    uncachedInputTokens: 1_000,
    outputTokens: 200,
    totalTokens: 1_500,
    cacheReadTokens: 300,
    cacheWriteTokens: 0,
    reasoningTokens: 50,
    routes: [{ provider: 'demo', model: 'demo-3.0-flash' }],
  });
});

test('replay fold and live projection attach the same turn usage', () => {
  const events = completedTurn(
    1,
    1,
    usage(400, 100, { totalTokens: 900, cacheReadTokens: 300, cacheWriteTokens: 100 }),
  );
  const replay = new PresentationProjector().fold(events as never);
  const liveProjector = new PresentationProjector();
  const live = events.map((event) => liveProjector.project(sessionEvent(event)));
  assert.deepEqual(turnUsage(turnEnd(live)), turnUsage(turnEnd(replay)));
  assert.deepEqual(turnUsage(turnEnd(replay)), {
    uncachedInputTokens: 400,
    outputTokens: 100,
    totalTokens: 900,
    cacheReadTokens: 300,
    cacheWriteTokens: 100,
    routes: [{ provider: 'demo', model: 'demo-3.0-flash' }],
  });
});

test('retry attempts add to the same turn aggregate', () => {
  const events = numbered(
    [
      { type: 'turn/start', seq: 0, time: 0, data: { turn: 1 } },
      { type: 'step/start', seq: 0, time: 0, data: { turn: 1, step: 1 } },
      // A retried failed attempt settles as `assistant/attempt` (the durable
      // lossless stream), not as a model message; its usage chunk is the
      // official sample for that attempt.
      {
        type: 'assistant/attempt',
        seq: 0,
        time: 0,
        data: {
          turn: 1,
          step: 1,
          stream: [
            {
              type: 'chunk',
              chunk: {
                type: 'usage',
                usage: usage(100, 10, {
                  totalTokens: 150,
                  cacheReadTokens: 40,
                  cacheWriteTokens: 0,
                }) as unknown as JsonValue,
              },
            },
          ],
        },
      },
      { type: 'llm/retry', seq: 0, time: 0, data: { turn: 1, step: 1, failure: 'rate limit' } },
      { type: 'llm/retry-started', seq: 0, time: 0, data: { turn: 1, step: 1 } },
      message(1, 1, usage(200, 20, { totalTokens: 300, cacheReadTokens: 80, cacheWriteTokens: 0 })),
      { type: 'step/end', seq: 0, time: 0, data: { turn: 1, step: 1 } },
      {
        type: 'turn/end',
        seq: 0,
        time: 0,
        data: { turn: 1, reason: { kind: 'completed' } },
      },
    ],
    1,
    1_000,
  );
  const folded = new PresentationProjector().fold(events as never);
  assert.deepEqual(turnUsage(turnEnd(folded)), {
    uncachedInputTokens: 300,
    outputTokens: 30,
    totalTokens: 450,
    cacheReadTokens: 120,
    cacheWriteTokens: 0,
  });
});

test('provider without optional cache buckets still yields an exact total without inventing buckets', () => {
  const events = completedTurn(1, 1, usage(500, 50, { totalTokens: 550 }));
  const end = turnEnd(new PresentationProjector().fold(events as never));
  assert.deepEqual(turnUsage(end), {
    uncachedInputTokens: 500,
    outputTokens: 50,
    totalTokens: 550,
    routes: [{ provider: 'demo', model: 'demo-3.0-flash' }],
  });
  assert.equal(
    Object.hasOwn(turnUsage(end)!, 'cacheReadTokens'),
    false,
    'an omitted provider bucket is absent, not zero',
  );
  assert.equal(Object.hasOwn(turnUsage(end)!, 'cacheWriteTokens'), false);
});

test('incomplete or contradictory attempt lifecycles add no usage', () => {
  // No step/start: the attempt cannot be proven from the turn events.
  const missingStep = completedTurn(1, 1, usage(500, 50, { totalTokens: 550 }), {
    stepStart: false,
  });
  assert.equal(
    turnUsage(turnEnd(new PresentationProjector().fold(missingStep as never))),
    undefined,
  );

  // Contradictory exact total (cache buckets exceed provider total).
  const contradictory = completedTurn(
    1,
    1,
    usage(500, 50, { totalTokens: 550, cacheReadTokens: 100, cacheWriteTokens: 100 }),
  );
  assert.equal(
    turnUsage(turnEnd(new PresentationProjector().fold(contradictory as never))),
    undefined,
  );

  // A snapshot that begins mid-turn has no turn/start in this fold window.
  const midTurn = numbered(
    [
      { type: 'step/start', seq: 0, time: 0, data: { turn: 1, step: 1 } },
      message(1, 1, usage(500, 50, { totalTokens: 550 })),
      { type: 'step/end', seq: 0, time: 0, data: { turn: 1, step: 1 } },
      {
        type: 'turn/end',
        seq: 0,
        time: 0,
        data: { turn: 1, reason: { kind: 'completed' } },
      },
    ],
    10,
    10_000,
  );
  assert.equal(turnUsage(turnEnd(new PresentationProjector().fold(midTurn as never))), undefined);
});

test('each turn owns its aggregate and a later turn cannot inherit or overwrite it', () => {
  const first = completedTurn(
    1,
    1,
    usage(100, 10, { totalTokens: 150, cacheReadTokens: 40, cacheWriteTokens: 0 }),
  );
  const second = completedTurn(
    2,
    first.length + 1,
    usage(200, 20, { totalTokens: 300, cacheReadTokens: 80, cacheWriteTokens: 0 }),
  );
  const folded = new PresentationProjector().fold([...first, ...second] as never);
  const ends = folded.filter(
    (event) =>
      event.kind === 'turn' && (event.payload as { reason?: unknown }).reason !== undefined,
  );
  assert.equal(ends.length, 2);
  assert.equal(turnUsage(ends[0]!)?.totalTokens, 150);
  assert.equal(turnUsage(ends[1]!)?.totalTokens, 300);
  assert.equal(turnUsage(ends[0]!)?.uncachedInputTokens, 100);
  assert.equal(turnUsage(ends[1]!)?.uncachedInputTokens, 200);
});

test('malformed settlement shapes never crash projection or invent usage', () => {
  const events = numbered(
    [
      { type: 'turn/start', seq: 0, time: 0, data: { turn: 1 } },
      { type: 'step/start', seq: 0, time: 0, data: { turn: 1, step: 1 } },
      // No `message` object: the official fold cannot derive a route and the
      // projector must degrade to "no aggregate", not throw.
      {
        type: 'assistant/message',
        seq: 0,
        time: 0,
        data: {
          turn: 1,
          step: 1,
          usage: { inputTokens: 10, outputTokens: 2, totalTokens: 12 },
        },
      },
      { type: 'step/end', seq: 0, time: 0, data: { turn: 1, step: 1 } },
      {
        type: 'turn/end',
        seq: 0,
        time: 0,
        data: { turn: 1, reason: { kind: 'completed' } },
      },
    ],
    1,
    1_000,
  );
  const folded = new PresentationProjector().fold(events as never);
  assert.equal(turnUsage(turnEnd(folded)), undefined);
});

/** Per-turn decode stats (official dsh-session-stats / assistantStreamFirstTokenTime contract). */
function turnDecode(end: PresentationEvent): { ms?: unknown; tokens?: unknown } {
  const payload = end.payload as { turnDecodeMs?: unknown; turnDecodeTokens?: unknown };
  return { ms: payload.turnDecodeMs, tokens: payload.turnDecodeTokens };
}

test('completed turn derives decodeMs and decodeTokens from assistant stream first-token time', () => {
  const events: FixtureEvent[] = [
    { type: 'turn/start', seq: 1, time: 1_000, data: { turn: 1 } },
    { type: 'step/start', seq: 2, time: 1_100, data: { turn: 1, step: 1 } },
    {
      type: 'assistant/message',
      seq: 3,
      time: 3_500,
      data: {
        turn: 1,
        step: 1,
        message: {
          role: 'assistant',
          content: [{ type: 'text', text: 'done' }],
          source: { provider: 'demo', model: 'demo-3.0-flash' },
        },
        stream: [
          { type: 'chunk', time: 1_500, chunk: { type: 'text-delta', text: 'done' } },
        ],
        usage: usage(100, 120, { totalTokens: 220 }) as unknown as JsonValue,
      },
    },
    { type: 'step/end', seq: 4, time: 3_600, data: { turn: 1, step: 1 } },
    { type: 'turn/end', seq: 5, time: 5_000, data: { turn: 1, reason: { kind: 'completed' } } },
  ];
  const replay = new PresentationProjector().fold(events as never);
  const liveProjector = new PresentationProjector();
  const live = events.map((event) => liveProjector.project(sessionEvent(event)));
  // Decode time is event.time (3500) - firstTokenTime (1500) = 2000ms (NOT wall clock 4000ms).
  assert.deepEqual(turnDecode(turnEnd(replay)), { ms: 2_000, tokens: 120 });
  assert.deepEqual(turnDecode(turnEnd(live)), { ms: 2_000, tokens: 120 });
});

test('multi-step turn aggregates decodeMs and decodeTokens across steps and omits when unprovable', () => {
  const multiStep: FixtureEvent[] = [
    { type: 'turn/start', seq: 1, time: 1_000, data: { turn: 1 } },
    { type: 'step/start', seq: 2, time: 1_100, data: { turn: 1, step: 1 } },
    {
      type: 'assistant/message',
      seq: 3,
      time: 2_100,
      data: {
        turn: 1,
        step: 1,
        message: { role: 'assistant', content: [{ type: 'text', text: 'step1' }] },
        stream: [{ type: 'chunk', time: 1_600, chunk: { type: 'text-delta', text: 'step1' } }],
        usage: usage(100, 50, { totalTokens: 150 }) as unknown as JsonValue,
      },
    },
    { type: 'step/end', seq: 4, time: 2_200, data: { turn: 1, step: 1 } },
    { type: 'step/start', seq: 5, time: 3_000, data: { turn: 1, step: 2 } },
    {
      type: 'assistant/attempt',
      seq: 6,
      time: 3_400,
      data: {
        turn: 1,
        step: 2,
        stream: [{ type: 'chunk', time: 3_200, chunk: { type: 'text-delta', text: 'a' } }],
      },
    },
    {
      type: 'assistant/message',
      seq: 7,
      time: 4_700,
      data: {
        turn: 1,
        step: 2,
        message: { role: 'assistant', content: [{ type: 'text', text: 'final' }] },
        usage: usage(200, 150, { totalTokens: 350 }) as unknown as JsonValue,
      },
    },
    { type: 'step/end', seq: 8, time: 4_800, data: { turn: 1, step: 2 } },
    { type: 'turn/end', seq: 9, time: 6_000, data: { turn: 1, reason: { kind: 'completed' } } },
  ];
  const end = turnEnd(new PresentationProjector().fold(multiStep as never));
  // step 1: 2100 - 1600 = 500ms, 50 tok; step 2: 4700 - 3200 = 1500ms, 150 tok.
  assert.deepEqual(turnDecode(end), { ms: 2_000, tokens: 200 });

  // Missing stream/firstTokenTime must omit decode stats rather than falling back to total elapsed.
  const noStream = completedTurn(2, 20, usage(100, 80, { totalTokens: 180 }));
  const noStreamEnd = turnEnd(new PresentationProjector().fold(noStream as never));
  assert.deepEqual(turnDecode(noStreamEnd), { ms: undefined, tokens: undefined });
});

test('duplicate assistant/message in one step does not double-count in live or replay', () => {
  const events: FixtureEvent[] = [
    { type: 'turn/start', seq: 1, time: 1_000, data: { turn: 1 } },
    { type: 'step/start', seq: 2, time: 1_100, data: { turn: 1, step: 1 } },
    {
      type: 'assistant/message',
      seq: 3,
      time: 2_600,
      data: {
        turn: 1,
        step: 1,
        message: { role: 'assistant', content: [{ type: 'text', text: 'first' }] },
        stream: [{ type: 'chunk', time: 1_600, chunk: { type: 'text-delta', text: 'first' } }],
        usage: usage(100, 100, { totalTokens: 200 }) as unknown as JsonValue,
      },
    },
    {
      type: 'assistant/message',
      seq: 4,
      time: 3_600,
      data: {
        turn: 1,
        step: 1,
        message: { role: 'assistant', content: [{ type: 'text', text: 'duplicate' }] },
        stream: [{ type: 'chunk', time: 2_600, chunk: { type: 'text-delta', text: 'duplicate' } }],
        usage: usage(100, 100, { totalTokens: 200 }) as unknown as JsonValue,
      },
    },
    { type: 'step/end', seq: 5, time: 3_700, data: { turn: 1, step: 1 } },
    { type: 'turn/end', seq: 6, time: 4_000, data: { turn: 1, reason: { kind: 'completed' } } },
  ];
  const replay = new PresentationProjector().fold(events as never);
  const liveProjector = new PresentationProjector();
  const live = events.map((event) => liveProjector.project(sessionEvent(event)));
  assert.deepEqual(turnDecode(turnEnd(replay)), { ms: 1_000, tokens: 100 });
  assert.deepEqual(turnDecode(turnEnd(live)), { ms: 1_000, tokens: 100 });
});

test('contradictory turn numbers omit decode stats in both live and replay', () => {
  const mismatchEnd: FixtureEvent[] = [
    { type: 'turn/start', seq: 1, time: 1_000, data: { turn: 1 } },
    { type: 'step/start', seq: 2, time: 1_100, data: { turn: 1, step: 1 } },
    {
      type: 'assistant/message',
      seq: 3,
      time: 2_500,
      data: {
        turn: 1,
        step: 1,
        message: { role: 'assistant', content: [{ type: 'text', text: 'ok' }] },
        stream: [{ type: 'chunk', time: 1_500, chunk: { type: 'text-delta', text: 'ok' } }],
        usage: usage(100, 80, { totalTokens: 180 }) as unknown as JsonValue,
      },
    },
    { type: 'step/end', seq: 4, time: 2_600, data: { turn: 1, step: 1 } },
    { type: 'turn/end', seq: 5, time: 3_000, data: { turn: 2, reason: { kind: 'completed' } } },
  ];
  const replayEnd = turnEnd(new PresentationProjector().fold(mismatchEnd as never));
  const liveEndProjector = new PresentationProjector();
  const liveEnd = turnEnd(mismatchEnd.map((event) => liveEndProjector.project(sessionEvent(event))));
  assert.deepEqual(turnDecode(replayEnd), { ms: undefined, tokens: undefined });
  assert.deepEqual(turnDecode(liveEnd), { ms: undefined, tokens: undefined });

  const foreignStep: FixtureEvent[] = [
    { type: 'turn/start', seq: 10, time: 1_000, data: { turn: 3 } },
    { type: 'step/start', seq: 11, time: 1_100, data: { turn: 2, step: 1 } },
    {
      type: 'assistant/message',
      seq: 12,
      time: 2_500,
      data: {
        turn: 2,
        step: 1,
        message: { role: 'assistant', content: [{ type: 'text', text: 'stale' }] },
        stream: [{ type: 'chunk', time: 1_500, chunk: { type: 'text-delta', text: 'stale' } }],
        usage: usage(100, 80, { totalTokens: 180 }) as unknown as JsonValue,
      },
    },
    { type: 'step/end', seq: 13, time: 2_600, data: { turn: 2, step: 1 } },
    { type: 'turn/end', seq: 14, time: 3_000, data: { turn: 3, reason: { kind: 'completed' } } },
  ];
  const replayForeign = turnEnd(new PresentationProjector().fold(foreignStep as never));
  const liveForeignProjector = new PresentationProjector();
  const liveForeign = turnEnd(
    foreignStep.map((event) => liveForeignProjector.project(sessionEvent(event))),
  );
  assert.deepEqual(turnDecode(replayForeign), { ms: undefined, tokens: undefined });
  assert.deepEqual(turnDecode(liveForeign), { ms: undefined, tokens: undefined });
});

test('truncation retries without a retry event contribute equal samples once each, on live and replay', () => {
  const sample = usage(12, 3, { totalTokens: 15, cacheReadTokens: 0, cacheWriteTokens: 0 });
  const events = completedTurn(1, 0, sample);
  const retry: FixtureEvent = {
    type: 'assistant/attempt', time: 1, seq: 2, data: {
      turn: 1, step: 1, stream: [
        { type: 'chunk', time: 1, chunk: { type: 'usage', usage: sample as unknown as JsonValue } },
        { type: 'chunk', time: 2, chunk: { type: 'finish', reason: { kind: 'max-tokens' } } },
      ],
    },
  };
  events.splice(2, 0, retry, retry);
  const log = numbered(events, 0, 100);
  const live = new PresentationProjector();
  const projected = log.map(e => live.project(e as never));
  assert.deepEqual(projected, new PresentationProjector().fold(log as never));
  assert.deepEqual(turnUsage(turnEnd(projected)), {
    uncachedInputTokens: 36, outputTokens: 9, totalTokens: 45, cacheReadTokens: 0, cacheWriteTokens: 0,
  });
  const later = completedTurn(2, log.length, usage(500, 20));
  assert.equal(turnUsage(turnEnd(later.map(e => live.project(e as never)))), undefined);
});
