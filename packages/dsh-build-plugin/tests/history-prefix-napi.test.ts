/**
 * Warm switch-back through the REAL native addon.
 *
 * The Rust integration test (`crates/dsh-build-tui/tests/history_cache_switchback.rs`)
 * proves fold equivalence with a stubbed loop boundary; this suite drives the
 * production `deliverReplayBatch` and the compiled napi addon through the real
 * TUI thread with production-like monotonic generations:
 *
 *   A gen 1 -> B gen 2 -> A gen 3
 *
 * It asserts that switching away stashes A, `historyPrefix(A, gen 3)` hits, the
 * switch-back carries only `seq > appliedSeq`, the result equals a cold full
 * replay, a same-session reset drops the prefix, and a truncation misses.
 *
 * adds the rewritten-row counterexample: an earlier row's text changing
 * from 「一」(U+4E00) to 「伀」(U+4F00) — identical under the retired low-8-bit
 * hash — must refuse the warm prefix and full-replay the rewritten body.
 */
import assert from 'node:assert/strict';
import { test } from 'node:test';

import type { Logger } from '@deepseek-ai/cordis';
import { deliverReplayBatch } from '../src/lifecycle.js';
import { loadAddon } from './helpers/native.js';
import type { NativeBinding, PresentationEvent } from '../src/types.js';

const logger = { info: () => {}, warn: () => {}, error: () => {}, debug: () => {} } as unknown as Logger;

function frame(seq: number, sessionId: string, kind = 'user_message'): PresentationEvent {
  return {
    seq,
    kind,
    sessionId,
    payload: { content: `${sessionId} ${kind} ${seq}` },
  } as PresentationEvent;
}

/** A realistic log: turn → user → tool call → tool result → assistant. */
function sessionLog(sessionId: string, turns: number, from = 1): PresentationEvent[] {
  const out: PresentationEvent[] = [];
  let seq = from - 1;
  for (let turn = 1; turn <= turns; turn += 1) {
    for (const kind of ['turn', 'user_message', 'tool_call', 'tool_result', 'assistant_message']) {
      seq += 1;
      out.push(frame(seq, sessionId, kind));
    }
  }
  return out;
}

function lastSeq(events: readonly PresentationEvent[]): number {
  const last = events.at(-1);
  if (last === undefined) throw new Error('empty event fixture');
  return last.seq;
}

function controls(sessionId: string, generation: number): PresentationEvent[] {
  return [
    {
      seq: 4_294_967_295,
      kind: 'session_reset',
      control: true,
      sessionId,
      payload: { sessionId, instance: `instance-${sessionId}`, generation },
    } as PresentationEvent,
    {
      seq: 4_294_967_295,
      kind: 'chat_start',
      control: true,
      sessionId,
      payload: { sessionId, instance: `instance-${sessionId}`, generation, cwd: '/tmp/history-prefix-napi' },
    } as PresentationEvent,
  ];
}

async function waitFor(condition: () => boolean, label: string, ms = 10_000): Promise<void> {
  const started = Date.now();
  while (!condition()) {
    if (Date.now() - started > ms) throw new Error(`waitFor: ${label} did not settle in ${ms} ms`);
    await new Promise((resolve) => setTimeout(resolve, 5));
  }
}

interface Recorded {
  deltaFrom: Array<number | undefined>;
  chunks: PresentationEvent[];
}

/** Forward to the real addon, recording the batch calls under test. */
function recordingNative(real: NativeBinding, recorded: Recorded): NativeBinding {
  return {
    startTui: (options) => real.startTui(options),
    pushEvents: (events: PresentationEvent[]) => real.pushEvents(events),
    beginHistoryBatch: (window, endSeq, deltaFrom, prefixDigest, projectionVersion, targetDigest) => {
      recorded.deltaFrom.push(deltaFrom);
      return real.beginHistoryBatch!(window, endSeq, deltaFrom, prefixDigest, projectionVersion, targetDigest);
    },
    pushHistoryChunk: (window, events) => {
      recorded.chunks.push(...events);
      return real.pushHistoryChunk!(window, events);
    },
    sealHistoryBatch: (window) => real.sealHistoryBatch!(window),
    cancelHistoryBatch: () => real.cancelHistoryBatch?.() ?? false,
    historyPrefix: (window, latestSeq) => real.historyPrefix!(window, latestSeq),
    invalidateHistoryPrefix: (window) => real.invalidateHistoryPrefix?.(window) ?? false,
    debugStats: () => real.debugStats!(),
    dispose: () => real.dispose(),
  };
}

/**
 * The production DIRECT path for a small replay (`deliverReplayBatch` pushes
 * controls + frames in one `pushEvents` call and never probes the LRU).
 */
function bindDirect(
  native: NativeBinding,
  sessionId: string,
  generation: number,
  events: readonly PresentationEvent[],
): void {
  native.pushEvents([...controls(sessionId, generation), ...events]);
}

/**
 * Wait until the ROUND is applied: the driver publishes the model's watermark
 * and generation after every drain, so this is an observed-Rust fact, not a
 * sleep. `applied >= seq` covers a later bind that has already advanced.
 */
async function waitApplied(
  native: NativeBinding,
  sessionId: string,
  generation: number,
  seq: number,
  label: string,
): Promise<void> {
  await waitFor(() => {
    const stats = native.debugStats!();
    return stats.tuiSessionId === sessionId
      && stats.tuiGeneration === generation
      && (stats.tuiAppliedSeq ?? 0) >= seq;
  }, label);
}

test('a real-napi switch-back A gen 1 -> B gen 2 -> A gen 3 hits and sends only the delta', async () => {
  const native = loadAddon();
  const recorded: Recorded = { deltaFrom: [], chunks: [] };
  const proxy = recordingNative(native, recorded);
  const state = { native: proxy } as never;

  const a = sessionLog('session-a', 500);
  const aEnd = lastSeq(a);
  const b = sessionLog('session-b', 420);
  const bEnd = lastSeq(b);
  assert.ok(a.length > 2_048, 'the replay must take the dedicated history-batch path');

  native.startTui({ initialEvents: [], onAction: () => {} });
  try {
    await waitFor(() => native.debugStats!().tuiAlive, 'tui thread start');

    // Cold A under production generation 1.
    assert.equal(
      deliverReplayBatch(state, { sessionId: 'session-a', generation: 1 }, controls('session-a', 1), a, logger),
      'history-batch',
      'cold A',
    );
    await waitApplied(native, 'session-a', 1, aEnd, `cold A (${aEnd})`);

    // A -> B: the global counter moves 1 -> 2 and A MUST still be stashed.
    assert.equal(
      deliverReplayBatch(state, { sessionId: 'session-b', generation: 2 }, controls('session-b', 2), b, logger),
      'history-batch',
      'switch to B',
    );
    await waitApplied(native, 'session-b', 2, bEnd, `cold B (${bEnd})`);
    assert.ok(native.debugStats!().historyEntries! >= 1, 'A is resident in the LRU after switching away');

    // The A log grows while we are on B: only these frames may travel on the
    // switch-back.
    const grew = sessionLog('session-a', 10, aEnd + 1);
    const extended = [...a, ...grew];
    const extendedEnd = lastSeq(grew);

    // 1. The read-only probe is a real HIT under the new generation 3.
    const hit = native.historyPrefix!({ sessionId: 'session-a', generation: 3 }, extendedEnd);
    assert.notEqual(hit, null, 'switching back to A must hit, not miss');
    assert.equal(hit!.appliedSeq, aEnd, 'the hit names the exact folded boundary');
    assert.equal(hit!.anchorSeq, aEnd);
    recorded.chunks = [];
    recorded.deltaFrom = [];

    // 2. The switch-back sends ONLY the delta suffix.
    const hitsBefore = native.debugStats!().historyHits!;
    assert.equal(
      deliverReplayBatch(state, { sessionId: 'session-a', generation: 3 }, controls('session-a', 3), extended, logger),
      'history-batch-delta',
      'warm switch-back A',
    );
    assert.deepEqual(recorded.deltaFrom, [aEnd], 'the delta base is declared to Rust');
    const deltaSeqs = recorded.chunks.map((event) => event.seq);
    assert.equal(deltaSeqs.length, grew.length, 'only seq > appliedSeq travels');
    assert.equal(deltaSeqs[0], aEnd + 1);
    assert.equal(deltaSeqs[deltaSeqs.length - 1], extendedEnd);
    await waitApplied(native, 'session-a', 3, extendedEnd, `warm A (${extendedEnd})`);
    assert.equal(native.debugStats!().historyHits, hitsBefore + 1, 'the Rust restore path actually ran');
    const warmNodes = native.debugStats!().tuiNodes!;
    const warmContent = native.debugStats!().tuiContent;

    // 3. The warm fold equals a full replay of the same log: re-bind A with a
    //    NEW generation through the direct path (drops the entry, folds whole).
    bindDirect(native, 'session-a', 4, extended);
    await waitFor(() => native.debugStats!().tuiGeneration === 4, 'cold A reference applied');
    assert.equal(
      native.debugStats!().tuiNodes,
      warmNodes,
      'a warm restore + delta must fold to the same node set as a full replay',
    );
    assert.equal(
      native.debugStats!().tuiContent,
      warmContent,
      'the warm restore must reproduce every node title/body/shadow/tool link',
    );
    assert.equal(native.debugStats!().tuiAppliedSeq, extendedEnd, 'the full replay lands on the same watermark');

    // 4. A same-session reset with a NEW generation drops the cached prefix.
    //    Re-stash A by switching away, then come back through the DIRECT path
    //    (production: a small replay never probes, so the entry stays).
    assert.equal(
      deliverReplayBatch(state, { sessionId: 'session-a', generation: 5 }, controls('session-a', 5), extended, logger),
      'history-batch',
      'reseed A',
    );
    await waitApplied(native, 'session-a', 5, extendedEnd, 'A reseeded');
    assert.equal(
      // B was stashed when we switched away from it, so this is a warm hit
      // with an unchanged log: a delta batch with zero frames.
      deliverReplayBatch(state, { sessionId: 'session-b', generation: 6 }, controls('session-b', 6), b, logger),
      'history-batch-delta',
      'switch to B again',
    );
    await waitApplied(native, 'session-b', 6, bEnd, 'B again');
    assert.notEqual(
      native.historyPrefix!({ sessionId: 'session-a', generation: 7 }, extendedEnd),
      null,
      'A is resident before the same-session bump',
    );
    bindDirect(native, 'session-a', 7, extended);
    await waitApplied(native, 'session-a', 7, extendedEnd, 'A direct gen 7');
    assert.notEqual(
      native.historyPrefix!({ sessionId: 'session-a', generation: 8 }, extendedEnd),
      null,
      'the direct path leaves the stale entry (never probed)',
    );
    // Same session + NEW generation (fork/rewind): drop it.
    bindDirect(native, 'session-a', 8, extended);
    await waitFor(() => native.debugStats!().tuiGeneration === 8, 'A gen 8 reset applied');
    assert.equal(
      native.historyPrefix!({ sessionId: 'session-a', generation: 9 }, extendedEnd),
      null,
      'a same-session generation bump invalidates the cached prefix',
    );

    // 5. Truncation while away: the probe refuses the stale boundary and the
    //    full replay replaces it (probe stays null afterwards).
    const truncated = extended.filter((event) => event.seq <= aEnd - 50);
    const truncatedEnd = lastSeq(truncated);
    assert.equal(
      deliverReplayBatch(state, { sessionId: 'session-a', generation: 10 }, controls('session-a', 10), truncated, logger),
      'history-batch',
    );
    await waitApplied(native, 'session-a', 10, truncatedEnd, 'A truncated replay');
    assert.equal(
      native.historyPrefix!({ sessionId: 'session-a', generation: 11 }, truncatedEnd),
      null,
      'the truncated full replay leaves no stale prefix',
    );

    // 6. A delta batch whose prefix the process can no longer prove is REFUSED
    //    synchronously, so `deliverReplayBatch` re-sends the full replay instead
    //    of folding a bare suffix as if it were the whole log.
    assert.equal(
      native.beginHistoryBatch!({ sessionId: 'session-a', generation: 12 }, truncatedEnd, 1),
      'stale',
      'an unproven delta base is refused at begin',
    );
    native.cancelHistoryBatch?.();
    assert.equal(
      deliverReplayBatch(state, { sessionId: 'session-a', generation: 12 }, controls('session-a', 12), extended, logger),
      'history-batch',
    );
    await waitApplied(native, 'session-a', 12, extendedEnd, 'A rebuilt from the full log');
  } finally {
    native.dispose();
  }
});

test('a rewritten earlier row (一 → 伀) misses the warm prefix and full-replays', async () => {
  const native = loadAddon();
  const recorded: Recorded = { deltaFrom: [], chunks: [] };
  const proxy = recordingNative(native, recorded);
  const state = { native: proxy } as never;

  // 2,050 durable frames whose first visible row is 「一」 — the exact shape the
  // probed: the rewrite keeps seq/kind/time, so only the digest can
  // catch it. (Index 1 is the first `user_message`; index 0 is a structural
  // `turn` frame that renders no row.)
  const a = sessionLog('session-a', 410);
  a[1] = { ...a[1]!, payload: { content: '一' } };
  const aEnd = lastSeq(a);
  const rewritten = a.map((event, index) => (index === 1 ? { ...event, payload: { content: '伀' } } : event));
  const b = sessionLog('session-b', 420);
  const bEnd = lastSeq(b);

  native.startTui({ initialEvents: [], onAction: () => {} });
  try {
    await waitFor(() => native.debugStats!().tuiAlive, 'tui thread start');
    assert.equal(
      deliverReplayBatch(state, { sessionId: 'session-a', generation: 1 }, controls('session-a', 1), a, logger),
      'history-batch',
      'cold A',
    );
    await waitApplied(native, 'session-a', 1, aEnd, `cold A (${aEnd})`);
    assert.equal(
      deliverReplayBatch(state, { sessionId: 'session-b', generation: 2 }, controls('session-b', 2), b, logger),
      'history-batch',
      'switch to B',
    );
    await waitApplied(native, 'session-b', 2, bEnd, `cold B (${bEnd})`);
    assert.ok(native.debugStats!().historyEntries! >= 1, 'A is stashed after switching away');

    recorded.chunks = [];
    recorded.deltaFrom = [];
    // The switch-back carries the REWRITTEN log. The stashed proof was computed
    // over 「一」; the prefix digest over 「伀」 differs, so the warm hit is
    // refused and the FULL replay travels — never a stale delta.
    assert.equal(
      deliverReplayBatch(state, { sessionId: 'session-a', generation: 3 }, controls('session-a', 3), rewritten, logger),
      'history-batch',
      'a rewritten earlier row must miss the warm prefix',
    );
    assert.deepEqual(recorded.deltaFrom, [undefined], 'no delta base is declared');
    assert.equal(recorded.chunks.length, rewritten.length, 'the full replay travels');
    assert.equal((recorded.chunks[1]!.payload as { content?: string }).content, '伀', 'the rewritten row is delivered');
    await waitApplied(native, 'session-a', 3, aEnd, 'A after the refused warm hit');
    // body sampling is diagnostic-only — the sticky request lands on the
    // next publish round, so wait for the materialized text instead of reading
    // it the instant the watermark moves.
    await waitFor(() => (native.debugStats!().tuiContent ?? '').length > 0, 'content sampling');
    const content = native.debugStats!().tuiContent ?? '';
    assert.ok(content.includes('伀'), 'the mounted screen shows the rewritten text');
    assert.ok(!content.includes('一'), 'the stale text is gone');
  } finally {
    native.dispose();
  }
});
