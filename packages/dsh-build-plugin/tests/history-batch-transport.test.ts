/**
 * The dedicated history-batch transport, driven through the production
 * `deliverReplayBatch` with a fake native binding.
 *
 * The contract under test is the ordering and the fallbacks, not the native
 * calls themselves (those are pinned by `crates/dsh-build-tui` tests):
 *   control tier first (reset -> config -> chat_start), then the durable replay
 *   through begin/chunks/seal; ANY refused call retries the full replay through
 *   the SAME transport (never a single oversized ring push) and a second
 *   failure throws so no window/watermark is published; a warm checkpoint must
 *   match the full prefix digest and sends only `seq > appliedSeq`.
 */
import assert from 'node:assert/strict';
import { test } from 'node:test';

const { deliverReplayBatch } = await import('../src/lifecycle.js');
const { HISTORY_PROJECTION_VERSION, prefixDigest } = await import('../src/history-prefix.js');

const logger = { info: () => {}, warn: () => {}, error: () => {}, debug: () => {} } as never;

function frame(seq: number, kind = 'user_message', time?: number) {
  return {
    seq,
    kind,
    payload: { content: `m${seq}` },
    sessionId: 's1',
    ...(time === undefined ? {} : { time }),
  };
}

function stateWith(native: Record<string, unknown>) {
  return { native } as never;
}

function recorder(overrides: Record<string, unknown> = {}) {
  const calls: Array<[string, unknown]> = [];
  const native: Record<string, unknown> = {
    pushEvents: (events: unknown) => { calls.push(['pushEvents', events]); },
    beginHistoryBatch: (window: unknown, endSeq: unknown, deltaFrom: unknown, digest: unknown, version: unknown) => {
      calls.push(['begin', [window, endSeq, deltaFrom, digest, version]]);
      return 'begun';
    },
    pushHistoryChunk: (window: unknown, events: unknown) => { calls.push(['chunk', [window, events]]); return 'chunk-accepted'; },
    sealHistoryBatch: (window: unknown) => { calls.push(['seal', window]); return 'sealed'; },
    cancelHistoryBatch: () => { calls.push(['cancel', undefined]); return true; },
    historyPrefix: () => null,
    invalidateHistoryPrefix: (window: unknown) => { calls.push(['invalidate', window]); return true; },
    ...overrides,
  };
  return { calls, native };
}

const window = { sessionId: 's1', generation: 3 };
const controls = [
  { seq: 4_294_967_295, kind: 'session_reset', control: true, payload: { sessionId: 's1' } },
  { seq: 4_294_967_295, kind: 'chat_start', control: true, payload: { sessionId: 's1' } },
];

/** The proof the Rust cache would return for a prefix that folded to `appliedSeq`. */
function hitAt(replay: Array<{ seq: number; kind: string; time?: number }>, appliedSeq: number) {
  const boundary = replay.find((event) => event.seq === appliedSeq)!;
  return {
    appliedSeq,
    anchorSeq: boundary.seq,
    anchorKind: boundary.kind,
    ...(boundary.time === undefined ? {} : { anchorTime: boundary.time }),
    digest: prefixDigest(replay as never, appliedSeq),
    projectionVersion: HISTORY_PROJECTION_VERSION,
  };
}

function chunkSeqs(calls: Array<[string, unknown]>): number[] {
  return calls
    .filter(([name]) => name === 'chunk')
    .flatMap(([, payload]) => (payload as [unknown, Array<{ seq: number }>])[1].map((event) => event.seq));
}

test('a large replay goes control tier first, then begin -> chunks -> seal', () => {
  const { calls, native } = recorder();
  const replay = Array.from({ length: 2_600 }, (_, index) => frame(index + 1));
  const transport = deliverReplayBatch(stateWith(native), window, controls as never, replay as never, logger);
  assert.equal(transport, 'history-batch');
  const firstPush = calls.find(([name]) => name === 'pushEvents');
  assert.deepEqual(firstPush, ['pushEvents', controls], 'controls precede the batch');
  const begin = calls.find(([name]) => name === 'begin')?.[1] as unknown[];
  assert.deepEqual(begin.slice(0, 3), [window, 2_600, undefined], 'the declared end is the last frame seq');
  assert.equal(typeof begin[3], 'string', 'the full-prefix digest travels with the begin');
  assert.equal(begin[4], HISTORY_PROJECTION_VERSION);
  const chunkSizes = calls.filter(([name]) => name === 'chunk').map(([, payload]) => (payload as [unknown, unknown[]])[1].length);
  assert.deepEqual(chunkSizes, [512, 512, 512, 512, 512, 40], 'chunks are bounded at 512 frames');
  assert.deepEqual(chunkSeqs(calls), replay.map((event) => event.seq), 'every frame is delivered exactly once and in order');
  assert.deepEqual(calls.at(-1), ['seal', window]);
});

test('a small replay keeps the single pushEvents call', () => {
  const { calls, native } = recorder();
  const replay = Array.from({ length: 100 }, (_, index) => frame(index + 1));
  assert.equal(deliverReplayBatch(stateWith(native), window, controls as never, replay as never, logger), 'direct');
  assert.equal(calls.length, 1);
  assert.deepEqual(calls[0], ['pushEvents', [...controls, ...replay]]);
});

test('an oversized replay without the history transport is refused, never ring-jammed', () => {
  const { calls, native } = recorder();
  delete (native as Record<string, unknown>).pushHistoryChunk;
  const replay = Array.from({ length: 2_600 }, (_, index) => frame(index + 1));
  assert.throws(
    () => deliverReplayBatch(stateWith(native), window, controls as never, replay as never, logger),
    /exceeds the live-ring transport/,
  );
  assert.equal(calls.length, 0, 'no oversized pushEvents into the bounded ring');
});

test('a refused begin retries the full replay through the batch transport', () => {
  let begins = 0;
  const { calls, native } = recorder({
    beginHistoryBatch: (window: unknown, endSeq: unknown, deltaFrom: unknown, digest: unknown, version: unknown) => {
      calls.push(['begin', [window, endSeq, deltaFrom, digest, version]]);
      begins += 1;
      return begins === 1 ? 'cancelled' : 'begun';
    },
  });
  const replay = Array.from({ length: 2_600 }, (_, index) => frame(index + 1));
  assert.equal(deliverReplayBatch(stateWith(native), window, controls as never, replay as never, logger), 'history-batch');
  assert.equal(calls.filter(([name]) => name === 'begin').length, 2, 'one clean full-replay retry');
  assert.deepEqual(chunkSeqs(calls), replay.map((event) => event.seq), 'the retry carries the complete replay');
  assert.equal(calls.some(([name]) => name === 'seal'), true);
  // Only controls travel through pushEvents; the replay never busts the ring.
  const pushes = calls.filter(([name]) => name === 'pushEvents').map(([, payload]) => payload);
  assert.ok(pushes.every((payload) => (payload as unknown[]).length === controls.length));
});

test('a refused chunk cancels the batch and retries the full replay', () => {
  let chunks = 0;
  const { calls, native } = recorder({
    pushHistoryChunk: (window: unknown, events: unknown) => {
      calls.push(['chunk', [window, events]]);
      chunks += 1;
      return chunks === 2 ? 'stale' : 'chunk-accepted';
    },
  });
  const replay = Array.from({ length: 2_600 }, (_, index) => frame(index + 1));
  assert.equal(deliverReplayBatch(stateWith(native), window, controls as never, replay as never, logger), 'history-batch');
  assert.ok(calls.some(([name]) => name === 'cancel'), 'the partial batch is cancelled');
  const lastCancel = calls.map(([name]) => name).lastIndexOf('cancel');
  assert.deepEqual(chunkSeqs(calls.slice(lastCancel + 1)), replay.map((event) => event.seq), 'the retry is the complete replay');
  assert.equal(calls.some(([name]) => name === 'seal'), true);
});

test('a refused seal is never treated as success and retries the full replay', () => {
  let seals = 0;
  const { calls, native } = recorder({
    historyPrefix: () => null,
    sealHistoryBatch: (window: unknown) => {
      calls.push(['seal', window]);
      seals += 1;
      return seals === 1 ? 'needs-replay' : 'sealed';
    },
  });
  const replay = Array.from({ length: 2_600 }, (_, index) => frame(index + 1));
  assert.equal(deliverReplayBatch(stateWith(native), window, controls as never, replay as never, logger), 'history-batch');
  assert.equal(seals, 2, 'the refused seal forced a full-replay retry');
  assert.deepEqual(chunkSeqs(calls), [...replay, ...replay].map((event) => event.seq), 'replay sent again in full');
});

test('a second refusal throws so the caller cannot publish the window', () => {
  const { native } = recorder({
    sealHistoryBatch: () => 'superseded',
  });
  const replay = Array.from({ length: 2_600 }, (_, index) => frame(index + 1));
  assert.throws(
    () => deliverReplayBatch(stateWith(native), window, controls as never, replay as never, logger),
    /history replay delivery failed/,
  );
});

test('a verified warm checkpoint sends only the delta suffix and declares it', () => {
  const replay = Array.from({ length: 2_600 }, (_, index) => frame(index + 1));
  const { calls, native } = recorder({
    historyPrefix: () => hitAt(replay, 2_500),
  });
  assert.equal(deliverReplayBatch(stateWith(native), window, controls as never, replay as never, logger), 'history-batch-delta');
  const delivered = chunkSeqs(calls);
  assert.equal(delivered.length, 100, 'only seq > appliedSeq travels');
  assert.equal(delivered[0], 2_501);
  assert.equal(delivered.at(-1), 2_600);
  const begin = calls.find(([name]) => name === 'begin')?.[1] as unknown[];
  assert.deepEqual(begin.slice(0, 3), [window, 2_600, 2_500], 'the begin declares the delta base so Rust claims the prefix');
});

test('a checkpoint whose prefix digest changed is invalidated and replays in full', () => {
  const replay = Array.from({ length: 2_600 }, (_, index) => frame(index + 1));
  const { calls, native } = recorder({
    historyPrefix: () => ({ ...hitAt(replay, 2_500), digest: '0000000000000000' }),
  });
  assert.equal(deliverReplayBatch(stateWith(native), window, controls as never, replay as never, logger), 'history-batch');
  assert.ok(calls.some(([name]) => name === 'invalidate'), 'the stale prefix is dropped');
  assert.equal(chunkSeqs(calls).length, 2_600, 'the full prefix is re-delivered');
});

test('a checkpoint whose projection version changed is invalidated', () => {
  const replay = Array.from({ length: 2_600 }, (_, index) => frame(index + 1));
  const { calls, native } = recorder({
    historyPrefix: () => ({ ...hitAt(replay, 2_500), projectionVersion: HISTORY_PROJECTION_VERSION + 1 }),
  });
  assert.equal(deliverReplayBatch(stateWith(native), window, controls as never, replay as never, logger), 'history-batch');
  assert.ok(calls.some(([name]) => name === 'invalidate'));
});

test('a suffix that rewrites an earlier row disables the delta even with a matching digest', () => {
  const replay = Array.from({ length: 2_600 }, (_, index) => frame(index + 1));
  // a legal append (`image/offload`) retroactively changes an earlier
  // user row. A delta would restore the stale prefix, so it must not be used.
  const appended = [
    ...replay,
    { seq: 2_601, kind: 'image_offload', payload: { targetSeq: 1 } },
  ];
  const { calls, native } = recorder({
    historyPrefix: () => hitAt(replay, 2_500),
  });
  assert.equal(
    deliverReplayBatch(stateWith(native), window, controls as never, appended as never, logger),
    'history-batch',
  );
  assert.ok(calls.some(([name]) => name === 'invalidate'));
  assert.equal(chunkSeqs(calls).length, appended.length, 'full replay contains the rewritten earlier row');
});

test('a checkpoint whose boundary event changed is invalidated and replays in full', () => {
  const replay = Array.from({ length: 2_600 }, (_, index) => frame(index + 1));
  const { calls, native } = recorder({
    historyPrefix: () => ({ ...hitAt(replay, 2_500), anchorKind: 'turn' }),
  });
  assert.equal(deliverReplayBatch(stateWith(native), window, controls as never, replay as never, logger), 'history-batch');
  assert.ok(calls.some(([name]) => name === 'invalidate'), 'the stale prefix is dropped');
  assert.equal(chunkSeqs(calls).length, 2_600);
});

test('a begin that refuses an unproven delta base falls back to a full batch', () => {
  const { calls, native } = recorder({
    historyPrefix: () => hitAt(Array.from({ length: 2_600 }, (_, index) => frame(index + 1)), 2_500),
    beginHistoryBatch: (window: unknown, endSeq: unknown, deltaFrom: unknown, digest: unknown, version: unknown) => {
      calls.push(['begin', [window, endSeq, deltaFrom, digest, version]]);
      return deltaFrom === undefined ? 'begun' : 'stale';
    },
  });
  const replay = Array.from({ length: 2_600 }, (_, index) => frame(index + 1));
  assert.equal(deliverReplayBatch(stateWith(native), window, controls as never, replay as never, logger), 'history-batch');
  assert.equal(chunkSeqs(calls).length, 2_600, 'the full replay is delivered, never a suffix');
});

test('a checkpoint whose boundary event is gone is invalidated and replays in full', () => {
  const replay = Array.from({ length: 2_600 }, (_, index) => frame(index + 1));
  const { calls, native } = recorder({
    historyPrefix: () => ({ ...hitAt(replay, 2_500), anchorSeq: 99_999 }),
  });
  assert.equal(deliverReplayBatch(stateWith(native), window, controls as never, replay as never, logger), 'history-batch');
  assert.ok(calls.some(([name]) => name === 'invalidate'), 'the stale prefix is dropped');
});

test('a checkpoint whose boundary time changed is invalidated and replays in full', () => {
  const replay = Array.from({ length: 2_600 }, (_, index) => frame(index + 1, undefined, 1_000));
  const { calls, native } = recorder({
    historyPrefix: () => ({ ...hitAt(replay, 2_500), anchorTime: 9_999 }),
  });
  assert.equal(deliverReplayBatch(stateWith(native), window, controls as never, replay as never, logger), 'history-batch');
  assert.ok(calls.some(([name]) => name === 'invalidate'), 'a different event at the same seq is a miss');
});
