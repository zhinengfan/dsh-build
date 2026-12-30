/**
 * job-output notifications (只读通知档): subscription filtering, cursor
 * bookkeeping (no reread / no loss), throttle coalescing, settled terminal
 * facts, the zero-durable-write control shape, and dispose ownership.
 *
 * The host registry stays the sole authority; the bridge's read cursor is a
 * READ POSITION in plugin memory, and every assertion here pins that the
 * only output channel is the non-consuming `readAt` plus `job_output`
 * control events (`control: true`, sentinel seq) — no `tool/result`, no
 * Session Log write path exists on the bridge at all.
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { SessionId } from '@deepseek-ai/dsh-session';
import { ConfigStore } from '../src/config/scopes.js';
import { updateWorkspaceSection, workspaceSettingsPath } from '../src/config/workspace.js';
import { PresentationProjector } from '../src/projection.js';
import { jobKey } from '../src/runtime/task-origin.js';
import { WorkSurfaceBridge } from '../src/runtime/work-surfaces.js';
import type { JobChunk as JobChunkLike, JobOutputRead as JobOutputReadLike } from '@deepseek-ai/dsh-jobs';
import type { PresentationEvent } from '../src/types.js';

const CONTROL_SEQ = 0xffffffff;
const agent = { id: 'parent', session: { id: SessionId('parent') } } as never;

/** Controlled registry: records readAt calls and hands the test the listener. */
function fakeRegistry(options: {
  chunksByCall?: JobChunkLike[][];
  nexts?: number[];
  losses?: boolean[];
  /** Call indices (0-based) where readAt throws (unexpected read failure). */
  readAtThrows?: boolean[];
} = {}) {
  const readAtCalls: Array<{ id: string; from: number }> = [];
  const unsubscribe = { count: 0 };
  let listener: ((event: unknown) => void) | undefined;
  let callIndex = 0;
  let removed = false;
  const jobView = {
    id: 'bash-1',
    kind: 'bash',
    label: 'sleep 1 && echo done',
    owner: SessionId('parent'),
    status: 'running',
    startedAt: 1000,
    output: { total: 0, earliest: 0 },
  };
  const registry = {
    list: () => (removed ? [] : [jobView]),
    get: (id: string) => {
      if (removed || id !== 'bash-1') throw new Error('unknown or foreign job');
      return jobView;
    },
    kill: () => 'requested' as const,
    readAt: (id: string, from: number): JobOutputReadLike => {
      readAtCalls.push({ id, from });
      if (options.readAtThrows?.[callIndex]) {
        callIndex += 1;
        throw new Error('read exploded');
      }
      const chunks = options.chunksByCall?.[callIndex] ?? [];
      const next = options.nexts?.[callIndex] ?? from;
      callIndex += 1;
      return { chunks, next, lossy: options.losses?.[callIndex - 1] ?? false };
    },
    events: {
      subscribe: (_filter: unknown, registered: (event: unknown) => void) => {
        listener = registered;
        return () => {
          unsubscribe.count += 1;
        };
      },
    },
    attachController: () => () => undefined,
  };
  return {
    registry,
    readAtCalls,
    unsubscribe,
    emit: (event: { type: string; [key: string]: unknown }) =>
      listener?.(event.type === 'output' ? { owner: jobView.owner, ...event } : event),
    /** Advance the ring total (hot-switch tests re-anchor against this). */
    setTotal: (total: number) => {
      (jobView.output as { total: number }).total = total;
    },
    /** Simulate the job leaving the visible set (get/list/readAt probe miss). */
    setRemoved: (value: boolean) => {
      removed = value;
    },
    get subscribed() {
      return listener !== undefined;
    },
  };
}

function makeBridge(
  registry: unknown,
  pushed: PresentationEvent[],
  throttleMs: number | (() => number) | undefined,
): WorkSurfaceBridge {
  return new WorkSurfaceBridge({
    sessionId: 'parent',
    generation: 7,
    agent,
    jobs: registry as never,
    projector: () => new PresentationProjector(),
    push: (event) => pushed.push(event),
    live: () => true,
    ...(throttleMs === undefined
      ? {}
      : {
          jobOutputThrottleMs:
            typeof throttleMs === 'function' ? throttleMs : () => throttleMs,
        }),
  });
}

const jobOutputs = (pushed: PresentationEvent[]) =>
  pushed.filter((event) => event.kind === 'job_output');

test('C5 subscription is owner-filtered and registered anchors the cursor at 0', async () => {
  const pushed: PresentationEvent[] = [];
  const host = fakeRegistry();
  const bridge = makeBridge(host.registry, pushed, 20);
  await bridge.start();
  assert.ok(host.subscribed, 'bridge subscribed to the registry event stream');
  host.emit({ type: 'registered', job: { ...host.registry.get('bash-1'), id: 'bash-1' } });
  assert.equal(host.readAtCalls.length, 0, 'registered only anchors the cursor');
  bridge.dispose();
});

test('C5 output pulses read non-consuming deltas: no reread, no loss', async t => {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'] });
  const pushed: PresentationEvent[] = [];
  const host = fakeRegistry({
    chunksByCall: [
      [{ at: 0, text: 'line-1\n', channel: 'stdout' }],
      [{ at: 7, text: 'line-2\n', channel: 'stdout' }],
    ],
    nexts: [7, 14],
  });
  const bridge = makeBridge(host.registry, pushed, 20);
  await bridge.start();
  host.emit({ type: 'registered', job: host.registry.get('bash-1') });
  host.emit({ type: 'output', id: 'bash-1', owner: SessionId('parent'), total: 7 });
  t.mock.timers.tick(60);
  host.emit({ type: 'output', id: 'bash-1', owner: SessionId('parent'), total: 14 });
  t.mock.timers.tick(60);
  // Offsets are exactly the previous cursor → this read's next: nothing
  // re-read, nothing skipped.
  assert.deepEqual(
    host.readAtCalls.map((call) => call.from),
    [0, 7],
    'readAt offsets follow the cursor monotonically',
  );
  const batches = jobOutputs(pushed);
  assert.equal(batches.length, 2, 'one flush per quiet window');
  assert.deepEqual(batches[0]?.payload, {
    sessionId: 'parent',
    generation: 7,
    jobId: 'bash-1',
    // the ORIGINAL owning session id rides the notification verbatim so
    // the Rust execution model can mark inherited history.
    jobOwner: 'parent',
    jobKind: 'bash',
    jobLabel: 'sleep 1 && echo done',
    chunks: [{ at: 0, text: 'line-1\n', channel: 'stdout' }],
    fromTotal: 0,
    toTotal: 7,
    lossy: false,
    channels: ['stdout'],
  });
  assert.deepEqual(
    (batches[1]?.payload as { chunks: unknown[] }).chunks,
    [{ at: 7, text: 'line-2\n', channel: 'stdout' }],
    'second batch carries exactly the new delta',
  );
  bridge.dispose();
});

test('C5 gapBefore chunks pass through verbatim for the omission line', async t => {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'] });
  const pushed: PresentationEvent[] = [];
  const host = fakeRegistry({
    chunksByCall: [[{ at: 64, text: 'after the gap\n', channel: 'stderr', gapBefore: true }]],
    nexts: [79],
  });
  const bridge = makeBridge(host.registry, pushed, 20);
  await bridge.start();
  host.emit({ type: 'registered', job: host.registry.get('bash-1') });
  host.emit({ type: 'output', id: 'bash-1', total: 79 });
  t.mock.timers.tick(60);
  const batch = jobOutputs(pushed)[0];
  assert.deepEqual((batch?.payload as { chunks: Array<Record<string, unknown>> }).chunks, [
    { at: 64, text: 'after the gap\n', channel: 'stderr', gapBefore: true },
  ]);
  assert.deepEqual((batch?.payload as { channels: string[] }).channels, ['stderr']);
  bridge.dispose();
});

test('C5 throttle coalesces dense pulses into one event', async t => {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'] });
  const pushed: PresentationEvent[] = [];
  const host = fakeRegistry({
    chunksByCall: [
      [{ at: 0, text: 'a\n', channel: 'stdout' }],
      [{ at: 2, text: 'b\n', channel: 'stdout' }],
      [{ at: 4, text: 'c\n', channel: 'stdout' }],
    ],
    nexts: [2, 4, 6],
  });
  const bridge = makeBridge(host.registry, pushed, 40);
  await bridge.start();
  host.emit({ type: 'registered', job: host.registry.get('bash-1') });
  host.emit({ type: 'output', id: 'bash-1', total: 2 });
  host.emit({ type: 'output', id: 'bash-1', total: 4 });
  host.emit({ type: 'output', id: 'bash-1', total: 6 });
  assert.equal(host.readAtCalls.length, 3, 'every pulse is read immediately (cursor tracks)');
  t.mock.timers.tick(90);
  const batches = jobOutputs(pushed);
  assert.equal(batches.length, 1, 'one presentation flush per window');
  const payload = batches[0]?.payload as {
    chunks: unknown[];
    coalesced?: number;
    fromTotal: number;
    toTotal: number;
  };
  assert.equal(payload.coalesced, 3);
  assert.equal(payload.chunks.length, 3);
  assert.equal(payload.fromTotal, 0);
  assert.equal(payload.toTotal, 6);
  bridge.dispose();
});

test('C5 disabled notifications (off/absent) make zero reads and zero events', async t => {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'] });
  for (const throttle of [undefined, 0]) {
    const pushed: PresentationEvent[] = [];
    const host = fakeRegistry({
      chunksByCall: [[{ at: 0, text: 'x\n' }]],
      nexts: [2],
    });
    const bridge = makeBridge(host.registry, pushed, throttle);
    await bridge.start();
    host.emit({ type: 'registered', job: host.registry.get('bash-1') });
    host.emit({ type: 'output', id: 'bash-1', total: 2 });
    host.emit({ type: 'settled', job: { ...host.registry.get('bash-1'), status: 'completed' }, cause: 'producer', awaited: true });
    t.mock.timers.tick(50);
    assert.equal(host.readAtCalls.length, 0, 'off: no reads');
    assert.equal(jobOutputs(pushed).length, 0, 'off: no notifications');
    bridge.dispose();
  }
});

test('C5 settled flushes the tail immediately and carries terminal facts', async t => {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'] });
  const pushed: PresentationEvent[] = [];
  const host = fakeRegistry({
    chunksByCall: [
      [{ at: 0, text: 'working\n', channel: 'stdout' }],
      [{ at: 8, text: 'done\n', channel: 'stdout' }],
    ],
    nexts: [8, 13],
  });
  const bridge = makeBridge(host.registry, pushed, 60_000);
  await bridge.start();
  host.emit({ type: 'registered', job: host.registry.get('bash-1') });
  host.emit({ type: 'output', id: 'bash-1', total: 8 });
  assert.equal(jobOutputs(pushed).length, 0, 'window not elapsed: nothing flushed yet');
  host.emit({
    type: 'settled',
    job: {
      ...host.registry.get('bash-1'),
      status: 'completed',
      detail: 'exit code: 0',
      finishedAt: 2000,
      output: { total: 13, earliest: 0 },
    },
    cause: 'producer',
    awaited: false,
  });
  const batches = jobOutputs(pushed);
  assert.equal(batches.length, 1, 'settled flushes immediately despite the huge window');
  const payload = batches[0]?.payload as {
    chunks: Array<{ text: string }>;
    settled?: Record<string, unknown>;
    coalesced?: number;
  };
  assert.deepEqual(
    payload.chunks.map((chunk) => chunk.text),
    ['working\n', 'done\n'],
    'pending batch + final tail in one flush',
  );
  assert.deepEqual(payload.settled, {
    status: 'completed',
    detail: 'exit code: 0',
    cause: 'producer',
    awaited: false,
    startedAt: 1000,
    finishedAt: 2000,
  });
  assert.equal(payload.coalesced, 2, 'the initial pulse + the final tail count as two');
  // Post-settlement output is gone from the bookkeeping: no ghost cursors.
  host.emit({ type: 'output', id: 'bash-1', total: 99 });
  t.mock.timers.tick(30);
  assert.equal(jobOutputs(pushed).length, 1, 'no notifications after settlement');
  bridge.dispose();
});

test('C5 a job first seen mid-stream anchors at the attach total and notifies the first post-attach pulse', async t => {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'] });
  const pushed: PresentationEvent[] = [];
  const host = fakeRegistry({
    chunksByCall: [[{ at: 40, text: 'new\n' }]],
    nexts: [44],
  });
  // The initial owner-filtered snapshot already contains 40 bytes of history.
  // They are treated as pre-subscription history; [40, 44) is post-attach.
  host.setTotal(40);
  const bridge = makeBridge(host.registry, pushed, 20);
  await bridge.start();
  host.emit({ type: 'output', id: 'bash-1', total: 44 });
  t.mock.timers.tick(50);
  const batches = jobOutputs(pushed);
  assert.equal(batches.length, 1, 'the first pulse after attach is notified');
  assert.equal((batches[0]?.payload as { fromTotal: number }).fromTotal, 40);
  assert.deepEqual(host.readAtCalls.map((call) => call.from), [40]);
  bridge.dispose();
});

test('C5 a settlement before another pulse still flushes post-attach bytes', async t => {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'] });
  const pushed: PresentationEvent[] = [];
  const host = fakeRegistry({
    chunksByCall: [[{ at: 12, text: 'POST\n', channel: 'stdout' }]],
    nexts: [17],
  });
  host.setTotal(12);
  const bridge = makeBridge(host.registry, pushed, 20);
  await bridge.start();
  host.setTotal(17);
  host.emit({
    type: 'settled',
    job: { ...host.registry.get('bash-1'), status: 'completed', finishedAt: 2000 },
    cause: 'producer',
    awaited: false,
  });
  t.mock.timers.tick(50);
  const batches = jobOutputs(pushed);
  assert.equal(batches.length, 1, 'settlement tail read still notifies post-attach bytes');
  const payload = batches[0]?.payload as {
    fromTotal: number;
    chunks: Array<{ at: number; text: string }>;
    settled?: { status: string };
  };
  assert.equal(payload.fromTotal, 12);
  assert.equal(payload.chunks[0]?.at, 12);
  assert.equal(payload.chunks[0]?.text, 'POST\n');
  assert.equal(payload.settled?.status, 'completed');
  bridge.dispose();
});

test('C5 a straddling readAt chunk is clipped at the real byte cursor, including UTF-8', async t => {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'] });
  const pushed: PresentationEvent[] = [];
  const host = fakeRegistry({
    // at=38, text "ab你好"; a cursor at byte 41 is inside 你 (UTF-8 starts at
    // 40). The clip advances to the next code-point boundary, never emitting
    // a replacement character or replaying the prefix.
    chunksByCall: [[{ at: 38, text: 'ab你好', channel: 'stdout' }]],
    nexts: [46],
  });
  host.setTotal(41);
  const bridge = makeBridge(host.registry, pushed, 20);
  await bridge.start();
  host.emit({ type: 'output', id: 'bash-1', total: 46 });
  t.mock.timers.tick(50);
  const payload = jobOutputs(pushed)[0]?.payload as {
    fromTotal: number;
    chunks: Array<{ at: number; text: string; gapBefore?: boolean }>;
  };
  assert.equal(payload.fromTotal, 41);
  assert.equal(payload.chunks[0]?.at, 43, 'the clipped chunk starts at 好');
  assert.equal(payload.chunks[0]?.text, '好');
  assert.equal(payload.chunks[0]?.gapBefore, undefined, 'clipping is not a producer gap');
  bridge.dispose();
});


test('C5 notifications are control-only: zero durable shape, no tool/result, no log write', async t => {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'] });
  const pushed: PresentationEvent[] = [];
  const host = fakeRegistry({
    chunksByCall: [[{ at: 0, text: 'out\n', channel: 'stdout' }]],
    nexts: [4],
  });
  const bridge = makeBridge(host.registry, pushed, 20);
  await bridge.start();
  host.emit({ type: 'registered', job: host.registry.get('bash-1') });
  host.emit({ type: 'output', id: 'bash-1', total: 4 });
  t.mock.timers.tick(60);
  for (const event of jobOutputs(pushed)) {
    assert.equal(event.control, true, 'every notification is a control event');
    assert.equal(event.seq, CONTROL_SEQ, 'sentinel seq — never a durable slot');
    assert.equal(event.kind, 'job_output');
    const payload = event.payload as Record<string, unknown>;
    assert.equal('callId' in payload, false);
    assert.equal('view' in payload, false);
    // The only seam the bridge holds is `push` (presentation controls); the
    // TS manual-shell append path is structurally absent from WorkSurfaceBridge.
    assert.equal(payload.jobKind, 'bash');
  }
  assert.ok(jobOutputs(pushed).length >= 1);
  bridge.dispose();
});

test('C5 dispose ownership: late events are inert, subscription balanced', async t => {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'] });
  const pushed: PresentationEvent[] = [];
  const host = fakeRegistry({
    chunksByCall: [[{ at: 0, text: 'x\n' }]],
    nexts: [2],
  });
  const bridge = makeBridge(host.registry, pushed, 20);
  await bridge.start();
  host.emit({ type: 'registered', job: host.registry.get('bash-1') });
  bridge.dispose();
  assert.equal(host.unsubscribe.count, 1, 'registry subscription disposed');
  const countBefore = pushed.length;
  host.emit({ type: 'output', id: 'bash-1', total: 2 });
  t.mock.timers.tick(60);
  assert.equal(pushed.length, countBefore, 'dispose kills pending batches and timers: zero post-dispose pushes');
  assert.equal(host.readAtCalls.length, 0, 'no reads after dispose');
});

test('C5 fragmented chunks ride verbatim — line counting is the renderer\u2019s job', async t => {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'] });
  const pushed: PresentationEvent[] = [];
  const host = fakeRegistry({
    chunksByCall: [
      [
        { at: 0, text: 'he', channel: 'stdout' },
        { at: 2, text: 'llo\n', channel: 'stdout' },
      ],
    ],
    nexts: [7],
  });
  const bridge = makeBridge(host.registry, pushed, 20);
  await bridge.start();
  host.emit({ type: 'registered', job: host.registry.get('bash-1') });
  host.emit({ type: 'output', id: 'bash-1', total: 7 });
  t.mock.timers.tick(60);
  const payload = jobOutputs(pushed)[0]?.payload as {
    chunks: Array<{ at: number; text: string }>;
    newLines?: unknown;
  };
  // The host appends raw producer bytes (`he` + `llo\n` is ONE line): the
  // bridge forwards the chunks verbatim and invents no line count — the
  // Rust renderer stitches the logical lines and derives the summary count.
  assert.deepEqual(payload.chunks, [
    { at: 0, text: 'he', channel: 'stdout' },
    { at: 2, text: 'llo\n', channel: 'stdout' },
  ]);
  assert.equal('newLines' in payload, false, 'no per-chunk line count on the wire');
  bridge.dispose();
});

test('C5 a batch past 64KiB keeps the TAIL: whole oldest chunks drop from the head', async t => {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'] });
  const pushed: PresentationEvent[] = [];
  const K = 1024;
  const oldChunk = { at: 0, text: 'a'.repeat(50 * K), channel: 'stdout' } as const;
  const newChunk = { at: 50 * K, text: 'b'.repeat(50 * K), channel: 'stdout' } as const;
  const host = fakeRegistry({
    chunksByCall: [[oldChunk, newChunk]],
    nexts: [100 * K],
  });
  const bridge = makeBridge(host.registry, pushed, 20);
  await bridge.start();
  host.emit({ type: 'registered', job: host.registry.get('bash-1') });
  host.emit({ type: 'output', id: 'bash-1', total: 100 * K });
  t.mock.timers.tick(60);
  const payload = jobOutputs(pushed)[0]?.payload as {
    chunks: Array<{ at: number; text: string; gapBefore?: boolean }>;
    truncatedHead?: boolean;
    lossy?: boolean;
    toTotal: number;
  };
  assert.equal(payload.truncatedHead, true, 'the loss is flagged');
  assert.equal(payload.chunks.length, 1, 'only the newest whole chunk survives');
  assert.equal(payload.chunks[0]?.at, 50 * K, 'the surviving chunk keeps its real at');
  assert.equal(payload.chunks[0]?.text, newChunk.text, 'the NEWEST chunk is what survives');
  assert.equal(
    payload.chunks[0]?.gapBefore,
    true,
    'the whole-chunk head drop owns an explicit boundary gap',
  );
  assert.equal(payload.lossy, false, 'UI render cap is not ring loss');
  assert.equal(payload.toTotal, 100 * K, 'ring coordinates stay honest');
  bridge.dispose();
});

test('C5 a single chunk over 64KiB keeps its own tail with the loss marked', async t => {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'] });
  const pushed: PresentationEvent[] = [];
  const K = 1024;
  const host = fakeRegistry({
    chunksByCall: [[{ at: 0, text: 'x'.repeat(70 * K), channel: 'stdout' }]],
    nexts: [70 * K],
  });
  const bridge = makeBridge(host.registry, pushed, 20);
  await bridge.start();
  host.emit({ type: 'registered', job: host.registry.get('bash-1') });
  host.emit({ type: 'output', id: 'bash-1', total: 70 * K });
  t.mock.timers.tick(60);
  const payload = jobOutputs(pushed)[0]?.payload as {
    chunks: Array<{ at: number; text: string; gapBefore?: boolean }>;
    truncatedHead?: boolean;
  };
  assert.equal(payload.truncatedHead, true);
  assert.equal(payload.chunks.length, 1, 'one sliced chunk, not a dropped stream');
  const sliced = payload.chunks[0]!;
  assert.equal(sliced.text.length, 64 * K, 'the chunk keeps its tail within the cap');
  assert.equal(
    sliced.text,
    'x'.repeat(70 * K).slice(-64 * K),
    'the retained tail is the newest bytes',
  );
  assert.equal(sliced.at, 6 * K, '`at` advances by the dropped UTF-8 bytes');
  assert.equal(sliced.gapBefore, true, 'the slice itself carries the loss marker');
  bridge.dispose();
});

test('C5 hot-switching to off drops the pending batch, re-anchors, and never replays', async t => {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'] });
  const pushed: PresentationEvent[] = [];
  const host = fakeRegistry({
    chunksByCall: [
      [{ at: 0, text: 'before off\n', channel: 'stdout' }],
      [{ at: 10, text: 'after re-enable\n', channel: 'stdout' }],
    ],
    nexts: [5, 15],
  });
  let throttle = 200;
  const bridge = makeBridge(host.registry, pushed, () => throttle);
  await bridge.start();
  host.emit({ type: 'registered', job: host.registry.get('bash-1') });
  host.setTotal(5);
  host.emit({ type: 'output', id: 'bash-1', total: 5 });
  assert.equal(host.readAtCalls.length, 1, 'the pulse is read and batched');
  // Off lands mid-window: the pending batch and its timer die, and the
  // cursor re-anchors at the CURRENT total (the off window's bytes are
  // dropped, not queued).
  throttle = 0;
  host.setTotal(10);
  host.emit({ type: 'output', id: 'bash-1', total: 10 });
  assert.equal(host.readAtCalls.length, 1, 'off reads nothing');
  t.mock.timers.tick(320);
  assert.equal(jobOutputs(pushed).length, 0, 'the mid-flight timer never flushes');
  // Re-enable: the next delta starts from the re-anchored total — the
  // off-window bytes are NOT replayed.
  throttle = 40;
  host.setTotal(15);
  host.emit({ type: 'output', id: 'bash-1', total: 15 });
  t.mock.timers.tick(120);
  assert.deepEqual(
    host.readAtCalls.map((call) => call.from),
    [0, 10],
    'the cursor re-anchored at the off-switch total (10), not the stale 5',
  );
  const batches = jobOutputs(pushed);
  assert.equal(batches.length, 1, 'exactly the post-re-enable batch');
  assert.equal((batches[0]?.payload as { fromTotal: number }).fromTotal, 10);
  assert.deepEqual(
    (batches[0]?.payload as { chunks: Array<{ text: string }> }).chunks.map((c) => c.text),
    ['after re-enable\n'],
    'no off-window bytes replayed',
  );
  bridge.dispose();
});

test('C5 removed recycles the cursor, pending batch, and timer (no ghost notifications)', async t => {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'] });
  const pushed: PresentationEvent[] = [];
  const host = fakeRegistry({
    chunksByCall: [[{ at: 0, text: 'gone soon\n', channel: 'stdout' }]],
    nexts: [10],
  });
  const bridge = makeBridge(host.registry, pushed, 200);
  await bridge.start();
  host.emit({ type: 'registered', job: host.registry.get('bash-1') });
  host.setTotal(10);
  host.emit({ type: 'output', id: 'bash-1', total: 10 });
  assert.equal(host.readAtCalls.length, 1);
  host.emit({ type: 'removed', job: host.registry.get('bash-1') });
  t.mock.timers.tick(300);
  assert.equal(jobOutputs(pushed).length, 0, 'the pending batch never flushes after removal');
  // A late output pulse for the removed id re-anchors first-seen style —
  // no read from the recycled cursor, no resurrected batch.
  host.emit({ type: 'output', id: 'bash-1', total: 14 });
  t.mock.timers.tick(80);
  assert.equal(host.readAtCalls.length, 1, 'no reads against a removed job');
  assert.equal(jobOutputs(pushed).length, 0, 'no notifications for a removed job');
  bridge.dispose();
});

test('C5 a failed read with the job still present keeps the cursor: the next pulse retries the same delta', async t => {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'] });
  const pushed: PresentationEvent[] = [];
  const host = fakeRegistry({
    chunksByCall: [
      [], // the first read throws — chunks never produced
      [{ at: 0, text: 'line-1\nline-2\n', channel: 'stdout' }],
    ],
    nexts: [7, 14],
    readAtThrows: [true, false],
  });
  const bridge = makeBridge(host.registry, pushed, 20);
  await bridge.start();
  host.emit({ type: 'registered', job: host.registry.get('bash-1') });
  host.setTotal(7);
  host.emit({ type: 'output', id: 'bash-1', total: 7 });
  assert.equal(host.readAtCalls.length, 1, 'the pulse attempted one read');
  t.mock.timers.tick(60);
  assert.equal(jobOutputs(pushed).length, 0, 'the failed pulse flushes nothing');
  assert.equal(host.readAtCalls.length, 1, 'no timer-driven re-read of its own (a read position, not a retry policy)');
  // The job is still present (probe succeeds), so the cursor is NOT advanced
  // to the event total: the next pulse re-reads from the OLD offset — the
  // [0, 7) bytes are neither lost nor marked as a fabricated gap.
  host.setTotal(14);
  host.emit({ type: 'output', id: 'bash-1', total: 14 });
  t.mock.timers.tick(60);
  assert.deepEqual(
    host.readAtCalls.map((call) => call.from),
    [0, 0],
    'the cursor stayed at 0 through the failure; the retry covers the whole [0, 14) delta',
  );
  const batches = jobOutputs(pushed);
  assert.equal(batches.length, 1, 'the recovered delta flushes once');
  const payload = batches[0]?.payload as {
    chunks: Array<{ at: number; text: string; gapBefore?: boolean }>;
    fromTotal: number;
    toTotal: number;
    lossy: boolean;
  };
  assert.equal(payload.fromTotal, 0);
  assert.equal(payload.toTotal, 14);
  assert.equal(payload.lossy, false, 'a read error is not ring loss — nothing fabricated');
  assert.deepEqual(
    payload.chunks,
    [{ at: 0, text: 'line-1\nline-2\n', channel: 'stdout' }],
    'the full delta arrives verbatim with no fabricated gap marker',
  );
  bridge.dispose();
});

test('C5 a failed read for a job gone between commit and read clears the cursor (no ghost reads)', async t => {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'] });
  const pushed: PresentationEvent[] = [];
  const host = fakeRegistry({
    readAtThrows: [true],
  });
  const bridge = makeBridge(host.registry, pushed, 20);
  await bridge.start();
  host.emit({ type: 'registered', job: host.registry.get('bash-1') });
  // The job left the visible set between the commit and this read: the pulse
  // still arrives, but readAt AND the registry probe both find it gone.
  host.setRemoved(true);
  host.emit({ type: 'output', id: 'bash-1', total: 7 });
  assert.equal(host.readAtCalls.length, 1, 'the pulse attempted one read');
  // The cursor was dropped with the job: a late pulse for the same id
  // re-anchors first-seen style (no read at all) instead of reading from a
  // cursor into a job that no longer exists.
  host.emit({ type: 'output', id: 'bash-1', total: 14 });
  t.mock.timers.tick(60);
  assert.equal(host.readAtCalls.length, 1, 'no reads against a gone job');
  assert.equal(jobOutputs(pushed).length, 0, 'no notifications for a gone job');
  bridge.dispose();
});


test('lengthening the output interval keeps an already queued notification until the new deadline', async (t) => {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'] });
  const pushed: PresentationEvent[] = [];
  let throttle = 1000;
  const host = fakeRegistry({
    chunksByCall: [[{ at: 0, text: 'one line', channel: 'stdout' }]],
    nexts: [8],
  });
  const bridge = makeBridge(host.registry, pushed, () => throttle);
  try {
    await bridge.start();
    host.emit({ type: 'registered', job: host.registry.get('bash-1') });
    host.emit({ type: 'output', id: 'bash-1', total: 8 });
    t.mock.timers.tick(500);
    throttle = 3000;
    await bridge.refresh();
    t.mock.timers.tick(500);
    assert.equal(jobOutputs(pushed).length, 0);
    t.mock.timers.tick(2000);
    assert.equal(jobOutputs(pushed).length, 1);
    assert.equal(host.readAtCalls.length, 1);
  } finally {
    bridge.dispose();
  }
});

test('a quieter shared default delays and then drops pending notifications after a project override is removed', async (t) => {
  const cwd = mkdtempSync(join(tmpdir(), 'dsh-job-output-settings-'));
  const file = workspaceSettingsPath(cwd);
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  await updateWorkspaceSection(file, () => ({ jobOutputThrottle: '10s' }));
  const section = { jobOutputThrottle: '3s' };
  const store = new ConfigStore({
    get: () => section,
    readUserSection: () => section,
    update: async () => {},
  }, () => cwd);
  store.adoptLatest();
  section.jobOutputThrottle = '1s';
  store.observeNoiseReduction();
  store.applyScalarSettings({ jobOutputThrottle: '1s' }, 'user');
  assert.equal(store.current?.jobOutputThrottle, '1s');
  assert.equal(store.current?.sources.jobOutputThrottle, undefined);
  rmSync(file);

  t.mock.timers.enable({ apis: ['setTimeout', 'Date'] });
  const pushed: PresentationEvent[] = [];
  const host = fakeRegistry({
    chunksByCall: [
      [{ at: 0, text: 'first', channel: 'stdout' }],
      [{ at: 5, text: 'second', channel: 'stdout' }],
    ],
    nexts: [5, 11],
  });
  const delay = { '1s': 1000, '3s': 3000, '10s': 10000, off: 0 };
  const bridge = makeBridge(host.registry, pushed, () => delay[store.current?.jobOutputThrottle ?? 'off']);
  try {
    await bridge.start();
    host.emit({ type: 'registered', job: host.registry.get('bash-1') });
    host.setTotal(5);
    host.emit({ type: 'output', id: 'bash-1', total: 5 });
    t.mock.timers.tick(500);
    section.jobOutputThrottle = '3s';
    if (store.observeNoiseReduction()) await bridge.refresh(false);
    t.mock.timers.tick(500);
    assert.equal(jobOutputs(pushed).length, 0, 'the first batch does not flush at the former deadline');
    t.mock.timers.tick(2000);
    assert.equal(jobOutputs(pushed).length, 1, 'the first batch flushes at the new deadline');

    host.setTotal(11);
    host.emit({ type: 'output', id: 'bash-1', total: 11 });
    assert.equal(host.readAtCalls.length, 2, 'the second batch is already pending');
    section.jobOutputThrottle = 'off';
    if (store.observeNoiseReduction()) await bridge.refresh(false);
    section.jobOutputThrottle = '1s';
    if (store.observeNoiseReduction()) await bridge.refresh(false);
    host.setTotal(17);
    host.emit({ type: 'output', id: 'bash-1', total: 17 });
    t.mock.timers.tick(10000);
    assert.equal(store.current?.jobOutputThrottle, 'off');
    assert.equal(jobOutputs(pushed).length, 1, 'off drops the second batch and suppresses later notices');
    assert.equal(host.readAtCalls.length, 2, 'later output is not read for notices');
    assert.equal(host.registry.get('bash-1').status, 'running');
    assert.equal(host.registry.get('bash-1').output.total, 17);
  } finally {
    bridge.dispose();
  }
});

test('C5 off→on re-anchors every live job at its current total and delivers the first pulse', async t => {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'] });
  const pushed: PresentationEvent[] = [];
  let throttle = 0;
  const host = fakeRegistry({
    chunksByCall: [[{ at: 11, text: 'POST-1\n', channel: 'stdout' }]],
    nexts: [18],
  });
  const bridge = makeBridge(host.registry, pushed, () => throttle);
  await bridge.start();
  // Off at attach: the pre-enable bytes are not read and no cursor is seeded.
  host.setTotal(11);
  host.emit({ type: 'output', id: 'bash-1', total: 11 });
  assert.equal(host.readAtCalls.length, 0, 'off attach reads nothing');
  // The effective recompute commits off→on and calls refresh synchronously.
  throttle = 20;
  await bridge.refresh(false);
  host.setTotal(18);
  host.emit({ type: 'output', id: 'bash-1', total: 18 });
  t.mock.timers.tick(60);
  assert.deepEqual(host.readAtCalls.map((call) => call.from), [11], 'seeded at the enable total');
  const batches = jobOutputs(pushed);
  assert.equal(batches.length, 1, 'the first post-enable pulse is notified');
  assert.equal((batches[0]?.payload as { fromTotal: number }).fromTotal, 11);
  assert.deepEqual(
    (batches[0]?.payload as { chunks: Array<{ text: string }> }).chunks.map((chunk) => chunk.text),
    ['POST-1\n'],
    'only post-enable bytes',
  );
  bridge.dispose();
});

test('C5 off→on re-anchors an existing cursor so off-window bytes never replay', async t => {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'] });
  const pushed: PresentationEvent[] = [];
  let throttle = 20;
  const host = fakeRegistry({
    chunksByCall: [
      [{ at: 0, text: 'before off\n', channel: 'stdout' }],
      [{ at: 12, text: 'after enable\n', channel: 'stdout' }],
    ],
    nexts: [12, 24],
  });
  const bridge = makeBridge(host.registry, pushed, () => throttle);
  await bridge.start();
  host.emit({ type: 'registered', job: host.registry.get('bash-1') });
  host.setTotal(12);
  host.emit({ type: 'output', id: 'bash-1', total: 12 });
  t.mock.timers.tick(60);
  assert.deepEqual(host.readAtCalls.map((call) => call.from), [0], 'enabled cursor started at 0');
  // Off window grows the ring without a cursor reset; the existing cursor is
  // stale. Off transition drops pending and re-anchors, and the next off→on
  // boundary re-anchors ALL live jobs at the current total (12).
  throttle = 0;
  await bridge.refresh(false);
  host.setTotal(24);
  throttle = 20;
  await bridge.refresh(false);
  t.mock.timers.tick(60);
  assert.deepEqual(
    host.readAtCalls.map((call) => call.from),
    [0],
    'the boundary itself performs no read',
  );
  const batches = jobOutputs(pushed);
  assert.equal(batches.length, 1, 'no off-window batch was flushed');
  assert.equal((batches[0]?.payload as { fromTotal: number }).fromTotal, 0);
  bridge.dispose();
});

test('C5 off→on with a job created while off and no observed output event still delivers post-enable bytes', async t => {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'] });
  const pushed: PresentationEvent[] = [];
  let throttle = 0;
  const host = fakeRegistry({
    chunksByCall: [[{ at: 12, text: 'BORN-AFTER\n', channel: 'stdout' }]],
    nexts: [23],
  });
  const bridge = makeBridge(host.registry, pushed, () => throttle);
  await bridge.start();
  host.setTotal(12);
  host.emit({ type: 'registered', job: host.registry.get('bash-1') });
  // No output event while off; the boundary list is the only source of the
  // current total, so a cursor guessed from the first pulse would be wrong.
  throttle = 20;
  await bridge.refresh(false);
  host.setTotal(23);
  host.emit({ type: 'output', id: 'bash-1', total: 23 });
  t.mock.timers.tick(60);
  assert.deepEqual(host.readAtCalls.map((call) => call.from), [12]);
  const batches = jobOutputs(pushed);
  assert.equal(batches.length, 1);
  assert.equal((batches[0]?.payload as { fromTotal: number }).fromTotal, 12);
  bridge.dispose();
});

test('C5 off→on settle before the next pulse flushes the post-enable tail', async t => {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'] });
  const pushed: PresentationEvent[] = [];
  let throttle = 0;
  const host = fakeRegistry({
    chunksByCall: [[{ at: 4, text: 'POST\n', channel: 'stdout' }]],
    nexts: [8],
  });
  const bridge = makeBridge(host.registry, pushed, () => throttle);
  await bridge.start();
  host.setTotal(4);
  throttle = 20;
  await bridge.refresh(false);
  host.setTotal(8);
  const view = host.registry.get('bash-1');
  host.emit({
    type: 'settled',
    job: { ...view, status: 'completed', finishedAt: 2_000, detail: 'exit code: 0', output: { total: 8, earliest: 0 } },
    cause: 'producer',
    awaited: false,
  });
  t.mock.timers.tick(20);
  const batches = jobOutputs(pushed);
  assert.equal(batches.length, 1, 'settlement flushes the tail');
  assert.equal((batches[0]?.payload as { fromTotal: number }).fromTotal, 4);
  assert.deepEqual(
    (batches[0]?.payload as { chunks: Array<{ text: string }> }).chunks.map((chunk) => chunk.text),
    ['POST\n'],
  );
  assert.equal((batches[0]?.payload as { settled?: { status: string } }).settled?.status, 'completed');
  bridge.dispose();
});

test('C5 off→on seeds synchronously before an in-flight refresh completes', async t => {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'] });
  const pushed: PresentationEvent[] = [];
  let throttle = 0;
  const host = fakeRegistry({
    chunksByCall: [[{ at: 5, text: 'DEFERRED\n', channel: 'stdout' }]],
    nexts: [14],
  });
  let release!: () => void;
  const gate = new Promise<void>((resolve) => { release = resolve; });
  let calls = 0;
  const bridge = new WorkSurfaceBridge({
    sessionId: 'parent',
    generation: 7,
    agent,
    jobs: host.registry as never,
    subagents: {
      listDescendants: () => {
        calls += 1;
        return calls === 1 ? Promise.resolve([]) : gate;
      },
    } as never,
    projector: () => new PresentationProjector(),
    push: (event) => pushed.push(event),
    live: () => true,
    jobOutputThrottleMs: () => throttle,
  });
  await bridge.start();
  host.setTotal(5);
  const inFlight = bridge.refresh(false);
  // The second refresh is called while the first is awaiting subagents; the
  // off→on observation still runs synchronously before the in-flight guard.
  throttle = 20;
  await bridge.refresh(false);
  release();
  await inFlight;
  host.setTotal(14);
  host.emit({ type: 'output', id: 'bash-1', total: 14 });
  t.mock.timers.tick(60);
  assert.deepEqual(host.readAtCalls.map((call) => call.from), [5]);
  const batches = jobOutputs(pushed);
  assert.equal(batches.length, 1);
  assert.equal((batches[0]?.payload as { fromTotal: number }).fromTotal, 5);
  bridge.dispose();
});

test('C5 off→on after dispose is inert (no reads, events, or timers)', async t => {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'] });
  const pushed: PresentationEvent[] = [];
  let throttle = 0;
  const host = fakeRegistry({ chunksByCall: [[{ at: 0, text: 'x\n', channel: 'stdout' }]], nexts: [2] });
  const bridge = makeBridge(host.registry, pushed, () => throttle);
  await bridge.start();
  bridge.dispose();
  host.setTotal(2);
  throttle = 20;
  await bridge.refresh(false);
  t.mock.timers.tick(10);
  assert.equal(host.readAtCalls.length, 0, 'dispose wins over the boundary refresh');
  assert.equal(jobOutputs(pushed).length, 0, 'zero post-dispose notifications');
  bridge.dispose();
});

const details = (events: PresentationEvent[]) => events.filter(e => e.kind === 'job_detail_output')
  .map(e => e.payload as unknown as { requestId: string; rowKey: string; fromTotal: number; toTotal: number; earliest: number;
    chunks: JobChunkLike[]; lossy: boolean; failed?: boolean });

test('the selected owner and job must match the registry before a detail read', async () => {
  const pushed: PresentationEvent[] = [];
  const host = fakeRegistry({ chunksByCall: [[{ at: 0, text: 'private' }], [{ at: 0, text: 'shared' }]],
    nexts: [7, 6] });
  const owned = host.registry.get('bash-1');
  const shared = { ...owned, owner: undefined };
  let current: typeof owned | typeof shared = owned;
  const bridge = makeBridge({ ...host.registry, list: () => [owned, shared], get: () => current }, pushed, 0);
  await bridge.start();
  const ownKey = jobKey(owned.owner, owned.id);
  const sharedKey = jobKey(undefined, shared.id);
  bridge.follow(owned.id, 'missing');
  bridge.follow('different', 'wrong-id', ownKey);
  bridge.follow(owned.id, 'foreign', jobKey('foreign', owned.id));
  assert.deepEqual(details(pushed), []);
  bridge.follow(shared.id, 'ambiguous', sharedKey);
  assert.equal(host.readAtCalls.length, 0);
  assert.deepEqual(details(pushed)[0], { sessionId: 'parent', generation: 7, jobId: shared.id,
    rowKey: sharedKey, requestId: 'ambiguous', fromTotal: 0, toTotal: 0, failed: true });
  bridge.follow(owned.id, 'owned', ownKey);
  current = shared;
  bridge.follow(shared.id, 'shared', sharedKey);
  assert.deepEqual(details(pushed).slice(1).map(d => [d.rowKey, d.chunks[0]?.text]),
    [[ownKey, 'private'], [sharedKey, 'shared']]);
  bridge.dispose();
});

test('removing or settling an unowned job with the same ID leaves the owned reader and notice alive', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const pushed: PresentationEvent[] = [];
  const host = fakeRegistry({
    chunksByCall: [[], [{ at: 0, text: 'first' }], [{ at: 0, text: 'first' }]],
    nexts: [0, 5, 5], losses: [false, false, false],
  });
  const bridge = makeBridge(host.registry, pushed, 100);
  await bridge.start();
  bridge.follow('bash-1', 'owned', jobKey('parent', 'bash-1'));
  const shared = { ...host.registry.get('bash-1'), owner: undefined };
  host.emit({ type: 'registered', job: shared });
  host.setTotal(5);
  host.emit({ type: 'output', id: 'bash-1', total: 5 });
  host.emit({ type: 'settled', job: { ...shared, status: 'completed' } });
  host.emit({ type: 'removed', job: shared });
  t.mock.timers.tick(110);
  assert.equal(jobOutputs(pushed).length, 1);
  assert.deepEqual(details(pushed).map(row => [row.requestId, row.toTotal]), [['owned', 0], ['owned', 5]]);
  bridge.dispose();
});

test('explicit reads remain available with notifications off, resume at absolute bytes and trim UTF-8 overlap', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const pushed: PresentationEvent[] = [];
  const host = fakeRegistry({
    chunksByCall: [
      [{ at: 0, text: '甲乙' }],
      [{ at: 3, text: '乙😀', gapBefore: true }, { at: 10, text: '丙\n' }, { at: 14, text: '丙\n' }],
      [{ at: 21, text: '尾' }, { at: 24, text: '行', gapBefore: true }],
    ],
    nexts: [6, 18, 27], losses: [false, false, true],
  });
  host.setTotal(6);
  const bridge = makeBridge(host.registry, pushed, 0);
  await bridge.start();
  bridge.follow('bash-1', 'open-1', jobKey('parent', 'bash-1'));
  assert.deepEqual(details(pushed)[0], { sessionId: 'parent', generation: 7, jobId: 'bash-1',
    rowKey: jobKey('parent', 'bash-1'), requestId: 'open-1', fromTotal: 0, toTotal: 6, earliest: 0,
    chunks: [{ at: 0, text: '甲乙' }], lossy: false });
  host.setTotal(18);
  for (const total of [10, 14, 18]) host.emit({ type: 'output', id: 'bash-1', total });
  t.mock.timers.tick(100);
  assert.deepEqual(details(pushed)[1]!.chunks, [
    { at: 6, text: '😀' }, { at: 10, text: '丙\n' }, { at: 14, text: '丙\n' },
  ]);
  host.registry.get('bash-1').output.earliest = 21;
  host.setTotal(27);
  host.emit({ type: 'output', id: 'bash-1', total: 27 });
  host.emit({ type: 'settled', job: { ...host.registry.get('bash-1'), status: 'completed' },
    cause: 'producer', awaited: false });
  t.mock.timers.tick(1000);
  assert.deepEqual(host.readAtCalls.map(c => c.from), [0, 6, 18]);
  assert.deepEqual(details(pushed)[2]!.chunks, [
    { at: 21, text: '尾', gapBefore: true }, { at: 24, text: '行', gapBefore: true },
  ]);
  assert.equal(details(pushed)[2]!.lossy, true);
  assert.equal(details(pushed)[2]!.earliest, 21);
  assert.deepEqual(jobOutputs(pushed), []);
  bridge.dispose();
});

test('promotion skips the formatted tool prefix only for notices, never shares the model cursor', async t => {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'] });
  const pushed: PresentationEvent[] = [];
  const host = fakeRegistry();
  host.setRemoved(true);
  let retained = '前缀';
  const model = { cursor: 0, read() { this.cursor = Buffer.byteLength(retained); } };
  const calls: unknown[][] = [];
  const registry = {
    ...host.registry, read: () => model.read(),
    readAt: (id: string, from: number, caller: string) => {
      calls.push([id, from, caller]);
      return { chunks: [{ at: 0, text: retained }], next: Buffer.byteLength(retained), lossy: false };
    },
  };
  const bridge = makeBridge(registry, pushed, 1000);
  await bridge.start();
  host.setRemoved(false);
  const job = host.registry.get('bash-1');
  host.emit({ type: 'registered', job: { ...job, attached: true } });
  host.setTotal(6);
  bridge.follow(job.id, 'foreground', jobKey(job.owner, job.id));
  assert.equal(calls.length, 0);
  host.emit({ type: 'detached', job });
  assert.equal(calls.length, 0);
  bridge.follow(job.id, 'one', jobKey(job.owner, job.id));
  retained += '续读';
  host.setTotal(12);
  host.emit({ type: 'output', id: job.id, owner: job.owner, total: 12 });
  bridge.follow(job.id, 'two', jobKey(job.owner, job.id));
  bridge.follow(undefined, 'one'); // A stale close cannot affect a reopened detail.
  t.mock.timers.tick(1000);
  assert.deepEqual(calls.map(c => c[1]), [0, 6, 0]);
  assert.ok(calls.every(([id, , caller]) => id === job.id && caller === job.owner));
  assert.deepEqual(details(pushed).map(d => [d.requestId, d.chunks[0]?.text]), [['one', '前缀'], ['two', '前缀续读']]);
  assert.deepEqual((jobOutputs(pushed)[0]?.payload as { chunks: unknown[] }).chunks, [{ at: 6, text: '续读' }]);
  retained += '后';
  host.setTotal(15);
  host.emit({ type: 'output', id: job.id, owner: job.owner, total: 15 });
  t.mock.timers.tick(100);
  assert.deepEqual(details(pushed).at(-1)!.chunks, [{ at: 12, text: '后' }]);
  assert.equal(model.cursor, 0);
  bridge.follow(undefined, 'two');
  bridge.dispose();
});

test('a closed, removed or replaced detail never forwards the next read to a different job', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  for (const reason of ['close', 'remove', 'replaced', 'dispose']) {
    const host = fakeRegistry();
    const pushed: PresentationEvent[] = [];
    const bridge = makeBridge(host.registry, pushed, 0);
    await bridge.start();
    const job = host.registry.get('bash-1');
    bridge.follow(job.id, 'reader', jobKey(job.owner, job.id));
    host.emit({ type: 'output', id: job.id, total: 10 });
    if (reason === 'close') bridge.follow(undefined, 'reader');
    if (reason === 'remove') host.emit({ type: 'removed', job });
    if (reason === 'dispose') bridge.dispose();
    if (reason === 'replaced') host.registry.get = () => ({ ...job, startedAt: 2000 });
    t.mock.timers.tick(1000);
    assert.equal(host.readAtCalls.length, 1);
    assert.equal(details(pushed).filter(d => !d.failed).length, 1);
    if (reason === 'replaced') assert.equal(details(pushed).at(-1)?.failed, true);
    bridge.dispose();
  }
});

test('an entirely evicted UTF-8 tail still advances the display offset and reports loss', async () => {
  const host = fakeRegistry({ nexts: [123], losses: [true] });
  host.setTotal(123);
  host.registry.get('bash-1').output.earliest = 123;
  const pushed: PresentationEvent[] = [];
  const bridge = makeBridge(host.registry, pushed, undefined);
  await bridge.start();
  bridge.follow('bash-1', 'empty', jobKey('parent', 'bash-1'));
  const [read] = details(pushed);
  assert.deepEqual([read!.chunks, read!.toTotal, read!.earliest, read!.lossy], [[], 123, 123, true]);
  bridge.dispose();
});

test('a settled ring can retire a prefix on re-read without a new byte or output pulse', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const pushed: PresentationEvent[] = [];
  const host = fakeRegistry({ chunksByCall: [[{ at: 0, text: '甲乙' }], []], nexts: [6, 6] });
  const job = host.registry.get('bash-1');
  job.status = 'completed';
  host.setTotal(6);
  const bridge = makeBridge(host.registry, pushed, 0);
  await bridge.start();
  bridge.follow('bash-1', 'open', jobKey('parent', 'bash-1'));
  job.output.earliest = 3;
  await bridge.refresh();
  t.mock.timers.tick(100);
  await bridge.refresh();
  t.mock.timers.tick(100);
  assert.deepEqual(host.readAtCalls.map(c => c.from), [0, 6]);
  assert.equal(details(pushed)[1]?.earliest, 3);
  assert.deepEqual(details(pushed)[1]?.chunks, []);
  assert.deepEqual(jobOutputs(pushed), []);
  bridge.dispose();
});
