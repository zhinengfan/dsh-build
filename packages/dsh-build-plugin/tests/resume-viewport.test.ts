/**
 * `/resume` cold-open behavior: picker pre-warm and the Fullscreen viewport
 * checkpoint.
 *
 * Pre-warm: a settled picker row triggers ONE read-only `open(id, 'read')`;
 * it is single-flight, cancellable, silent on failure, and never takes a
 * write lease (the real `agents.resume()` owns ownership and migration).
 *
 * Checkpoint: a Fullscreen bind writes a byte-bounded tail of its settled
 * presentation frames — only under the host's durability proof — and a later
 * cold open of the SAME physical `(id, path, revision)` paints it before the
 * host read. The preview is disposable: any identity, presenter, corruption
 * or mode mismatch falls back to the ordinary cold path, a failed resume
 * clears the speculative rows and drops the entry, and Minimal never
 * receives one.
 *
 * The switch tests drive the real `switchIntoSession` path with the same fake
 * host seam as `switch-observe.test.ts`.
 */
import { test, before, after } from 'node:test';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdir, mkdtemp, readFile, rm, stat, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import type { Context, Logger } from '@deepseek-ai/cordis';
import type { AgentHandle } from '@deepseek-ai/dsh-agent';

import { composeRuntimeCallbacks, switchIntoSession } from '../src/index.js';
import { PresentationProjector } from '../src/projection.js';
import { prefixDigest } from '../src/history-prefix.js';
import { enterChat } from '../src/lifecycle.js';
import { AgentTransitionCoordinator } from '../src/runtime/agent-transition.js';
import { ResumePrewarm } from '../src/runtime/resume-prewarm.js';
import { ViewportCheckpointStore, presenterFingerprint } from '../src/runtime/resume-viewport.js';
import {
  presenterFingerprintFor,
  readViewportPreview,
  refreshViewportCheckpoint,
  resetViewportStoreForTests,
} from '../src/runtime/resume-viewport-runtime.js';
import { ResumeCorpusCache, fileRevision } from '../src/runtime/resume-log-index.js';
import type { RuntimeState } from '../src/index.js';
import type { NativeBinding, PluginConfig, PresentationEvent } from '../src/types.js';
import { adoptLegacyWindow, testAgentModel } from './helpers/window.js';

const drain = (): Promise<void> => new Promise((resolve) => setImmediate(resolve));

/** Bounded wait for a concrete completion signal (never a fixed sleep). */
async function until(check: () => boolean | Promise<boolean>, label: string): Promise<void> {
  const deadline = Date.now() + 2000;
  for (;;) {
    if (await check()) return;
    if (Date.now() > deadline) throw new Error(`timed out waiting for ${label}`);
    await drain();
  }
}

let home: string;
const previousHome = process.env.DSH_HOME;

before(async () => {
  home = await mkdtemp(join(tmpdir(), 'dsh-build-viewport-home-'));
  // `dshCachePath` resolves `$DSH_HOME` at call time; the store is lazily
  // created per process, so this must be set before the first store use.
  process.env.DSH_HOME = home;
  resetViewportStoreForTests();
});

after(async () => {
  resetViewportStoreForTests();
  if (previousHome === undefined) delete process.env.DSH_HOME;
  else process.env.DSH_HOME = previousHome;
  await rm(home, { recursive: true, force: true });
});

interface ReadCall {
  sessionId: string;
  access: string;
  aborted: boolean;
}

/** A `sessionPersistence` seam that records every open and can hold a read. */
function readOnlyPersistence(onRead?: (signal: AbortSignal | undefined) => Promise<void>): {
  ctx: Context;
  calls: ReadCall[];
} {
  const calls: ReadCall[] = [];
  const ctx = {
    get: (name: string): unknown => {
      if (name !== 'sessionPersistence') return undefined;
      return {
        stat: async (id: string) => { calls.push({ sessionId: id, access: 'stat', aborted: false }); },
        open: async (id: string, access: string, options?: { signal?: AbortSignal }) => {
          const call: ReadCall = { sessionId: id, access, aborted: false };
          calls.push(call);
          options?.signal?.addEventListener('abort', () => { call.aborted = true; }, { once: true });
          return {
            header: { version: 4, id, createdAt: 0, isSeeded: false },
            inheritedEventCount: 0,
            read: async () => {
              await onRead?.(options?.signal);
              return { events: [], eventState: undefined };
            },
            close: async () => {},
          };
        },
      };
    },
  } as unknown as Context;
  return { ctx, calls };
}

const jsonlRecord = (id: string) => ({
  header: { id },
  location: { kind: 'jsonl', path: `/fixture/${id}` },
  revision: '1',
}) as never;

test('5A: one settled hover opens the log READ-ONLY and repeats are free', async () => {
  const { ctx, calls } = readOnlyPersistence();
  const prewarm = new ResumePrewarm(ctx);
  prewarm.hover({ sessionId: 'a', record: jsonlRecord('a') });
  await until(() => calls.length === 1 && !prewarm.busy, 'the first hover read');
  assert.deepEqual(calls, [{ sessionId: 'a', access: 'read', aborted: false }]);
  assert.equal(prewarm.busy, false);

  // The same row cannot re-read: the attempt is remembered for this open.
  prewarm.hover({ sessionId: 'a', record: jsonlRecord('a') });
  await drain();
  assert.equal(calls.length, 1);
});

test('5A: hover cancellation aborts the in-flight read and a cancelled row stays retryable', async () => {
  let release: (() => void) | undefined;
  const { ctx, calls } = readOnlyPersistence(() => new Promise<void>((resolve) => { release = resolve; }));
  const prewarm = new ResumePrewarm(ctx);
  prewarm.hover({ sessionId: 'a', record: jsonlRecord('a') });
  await until(() => calls.length === 1, 'the in-flight read');
  assert.equal(calls.length, 1);
  prewarm.cancel();
  await until(() => calls[0]?.aborted === true, 'the abort signal');
  release?.();
  await until(() => !prewarm.busy, 'the cancelled read to settle');
  prewarm.hover({ sessionId: 'a', record: jsonlRecord('a') });
  await until(() => calls.length === 2, 'the retried read');
  assert.deepEqual(calls.map((call) => call.access), ['read', 'read']);
});

test('5A: a hover that supersedes an in-flight read runs the newest row next', async () => {
  let release: (() => void) | undefined;
  const { ctx, calls } = readOnlyPersistence(() => new Promise<void>((resolve) => { release = resolve; }));
  const prewarm = new ResumePrewarm(ctx);
  prewarm.hover({ sessionId: 'a', record: jsonlRecord('a') });
  await until(() => calls.length === 1, 'A to start');
  prewarm.hover({ sessionId: 'b', record: jsonlRecord('b') });
  assert.equal(calls[0]!.aborted, true, 'the superseded read is cancelled');
  release?.();
  await until(() => calls.length === 2, 'B to run');
  assert.deepEqual(calls.map((call) => call.sessionId), ['a', 'b']);
  assert.equal(calls.every((call) => call.access === 'read'), true, 'a pre-warm never takes a write lease');
});

test('5A: a failing pre-warm is silent and stays retryable (only success is remembered)', async () => {
  const { ctx, calls } = readOnlyPersistence(async () => { throw new Error('corrupt log'); });
  const prewarm = new ResumePrewarm(ctx);
  prewarm.hover({ sessionId: 'a', record: jsonlRecord('a') });
  await until(() => calls.length === 1 && !prewarm.busy, 'the failing read');
  assert.equal(calls.length, 1);
  assert.equal(prewarm.busy, false);
  prewarm.hover({ sessionId: 'a', record: jsonlRecord('a') });
  await until(() => calls.length === 2 && !prewarm.busy, 'the retried failing read');
  assert.equal(calls.length, 2, 'a failure never marks the row as pre-warmed');
});

test('an A -> B -> A cursor bounce ends on A and never launches B afterwards', async () => {
  let release: (() => void) | undefined;
  const { ctx, calls } = readOnlyPersistence(() => new Promise<void>((resolve) => { release = resolve; }));
  const prewarm = new ResumePrewarm(ctx);
  prewarm.hover({ sessionId: 'a', record: jsonlRecord('a') });
  await until(() => calls.length === 1, 'A to start');
  assert.deepEqual(calls.map((call) => call.sessionId), ['a']);
  prewarm.hover({ sessionId: 'b', record: jsonlRecord('b') });
  assert.equal(calls[0]!.aborted, true, 'B supersedes the in-flight A');
  // Back to A before B ever started.
  prewarm.hover({ sessionId: 'a', record: jsonlRecord('a') });
  release?.();
  await until(() => calls.at(-1)?.sessionId === 'a' && calls.length >= 2, 'A to restart');
  const ids = calls.map((call) => call.sessionId);
  assert.equal(ids.at(-1), 'a', 'the latest desired row A is what runs');
  assert.equal(ids.includes('b') && ids.lastIndexOf('b') > ids.lastIndexOf('a'), false, 'B never starts after A');
  assert.equal(prewarm.busy, true, 'the restarted A read is in flight');
});

function frame(seq: number, body = 'x'): PresentationEvent {
  return { seq, kind: 'user_message', payload: { content: body.repeat(64) } } as unknown as PresentationEvent;
}

const storeName = (id: string): string => `${createHash('sha256').update(id).digest('hex').slice(0, 32)}.json`;

test('history cards from an older presenter miss both caches, current cards match cold replay', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'dsh-viewport-card-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const store = await ViewportCheckpointStore.open(dir);
  const events = [
    { seq: 1, time: 1, type: 'tool/call', data: { name: 'session_trace', callId: 'q', arguments: '{}' } },
    { seq: 2, time: 2, type: 'tool/result', data: {
      message: { toolCallId: 'q', isError: false, content: [{ type: 'text', text: 'private' }] },
      error: { code: 'SESSION_QUERY_SESSION_NOT_FOUND' },
    } },
  ] as unknown as Parameters<PresentationProjector['fold']>[0];
  const cold = () => new PresentationProjector('a').fold(events);
  const frames = cold();
  assert.doesNotMatch(JSON.stringify(frames), /private/);
  assert.notEqual(prefixDigest(frames, 2, 6), prefixDigest(frames, 2));
  const previous = createHash('sha256').update('contract:2\u0000session_trace\u0000').digest('hex').slice(0, 16);
  const current = presenterFingerprint(['session_trace']);
  await store.write('a', 'key', previous, [{ ...frames[1]!, payload: { rawContent: 'private' } }]);
  assert.ok(await store.read('a', 'key', previous));
  assert.equal(await store.read('a', 'key', current), undefined);
  await store.write('a', 'key', current, frames);
  assert.deepEqual((await store.read('a', 'key', current))?.frames, cold());
});

test('5B: a checkpoint round-trips only under its exact identity and presenter', async (t) => {
  const dir = await mkdtemp(join(tmpdir(), 'dsh-build-viewport-store-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const store = await ViewportCheckpointStore.open(dir);
  const key = JSON.stringify(['a', '/p/a.jsonl.zstd', 'rev-1']);
  const presenter = presenterFingerprint(['bash', 'read']);
  await store.write('a', key, presenter, [frame(0), frame(1), frame(2)]);

  const hit = await store.read('a', key, presenter);
  assert.deepEqual(hit?.frames.map((entry) => entry.seq), [0, 1, 2]);
  assert.equal(hit?.fromSeq, 0);
  assert.equal(hit?.throughSeq, 2);

  assert.equal(await store.read('a', JSON.stringify(['a', '/p/a.jsonl.zstd', 'rev-2']), presenter), undefined);
  await assert.rejects(readFile(join(dir, storeName('a')), 'utf8'), 'a revision miss removes the dead entry');
  await store.write('a', key, presenter, [frame(0)]);
  assert.equal(await store.read('a', key, presenterFingerprint(['bash'])), undefined);
  await assert.rejects(readFile(join(dir, storeName('a')), 'utf8'), 'a presenter miss removes the entry too');
});

test('5B: a checkpoint keeps only a byte-capped tail, with a floor of eight frames', async (t) => {
  const dir = await mkdtemp(join(tmpdir(), 'dsh-build-viewport-cap-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const store = await ViewportCheckpointStore.open(dir);
  const frames = Array.from({ length: 400 }, (_, index) => frame(index));
  await store.write('a', 'k', 'p', frames);
  const hit = await store.read('a', 'k', 'p');
  assert.ok(hit !== undefined);
  assert.ok(hit.frames.length >= 8, 'never an empty or tiny checkpoint');
  assert.ok(hit.frames.length < frames.length, 'the tail is bounded, not the whole log');
  assert.equal(hit.throughSeq, 399);
  const bytes = (await stat(join(dir, storeName('a')))).size;
  assert.ok(bytes <= 24 * 1024, `one checkpoint stays near its budget (${bytes} bytes)`);
});

test('5B: control and transient frames are never stored', async (t) => {
  const dir = await mkdtemp(join(tmpdir(), 'dsh-build-viewport-durable-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const store = await ViewportCheckpointStore.open(dir);
  await store.write('a', 'k', 'p', [
    { ...frame(0), control: true } as PresentationEvent,
    { ...frame(1), transient: true } as PresentationEvent,
    frame(2),
  ]);
  assert.deepEqual((await store.read('a', 'k', 'p'))?.frames.map((entry) => entry.seq), [2]);
});

test('5B: corrupt, truncated and unknown-version checkpoints are clean misses', async (t) => {
  const dir = await mkdtemp(join(tmpdir(), 'dsh-build-viewport-corrupt-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const store = await ViewportCheckpointStore.open(dir);
  for (const raw of [
    '{ broken',
    JSON.stringify({ version: 99 }),
    JSON.stringify({ version: 1, sessionId: 'a', key: 'k', presenter: 'p', fromSeq: 0, throughSeq: 0, frames: [] }),
    // A version-1 write with otherwise-valid frames: the admission-gate
    // bump must retire it even when identity and presenter hold.
    JSON.stringify({ version: 1, sessionId: 'a', key: 'k', presenter: 'p', fromSeq: 0, throughSeq: 1, frames: [frame(0), frame(1)] }),
  ]) {
    await writeFile(join(dir, storeName('a')), raw);
    assert.equal(await store.read('a', 'k', 'p'), undefined, raw);
  }
});

test('5B: a checkpoint with a mismatched identity or window is a clean miss', async (t) => {
  const dir = await mkdtemp(join(tmpdir(), 'dsh-build-viewport-strict-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const store = await ViewportCheckpointStore.open(dir);
  const key = JSON.stringify(['a', '/p/a', 'rev']);
  const base = { version: 2, sessionId: 'a', key, presenter: 'p', fromSeq: 0, throughSeq: 1 };
  for (const raw of [
    // The stored key names another session than the outer identity.
    JSON.stringify({ ...base, sessionId: 'b', frames: [frame(0), frame(1)] }),
    // A frame outside the declared window.
    JSON.stringify({ ...base, frames: [frame(0), frame(5)] }),
    // A control frame smuggled into the stored tail.
    JSON.stringify({ ...base, frames: [frame(0), { ...frame(1), control: true }] }),
    // Missing durable payload.
    JSON.stringify({ ...base, frames: [frame(0), { seq: 1, kind: 'user_message' }] }),
  ]) {
    await writeFile(join(dir, storeName('a')), raw);
    const miss = await store.read('a', key, 'p');
    assert.equal(miss, undefined, raw);
  }
});

test('reversed, duplicated and control-vocabulary checkpoints are clean misses', async (t) => {
  const dir = await mkdtemp(join(tmpdir(), 'dsh-build-viewport-b11-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const store = await ViewportCheckpointStore.open(dir);
  const key = JSON.stringify(['a', '/p/a', 'rev']);
  const base = { version: 2, sessionId: 'a', key, presenter: 'p' };
  for (const raw of [
    // Reversed seq: min/max alone accepted the [2, 1] tail as window [1, 2].
    JSON.stringify({ ...base, fromSeq: 1, throughSeq: 2, frames: [frame(2), frame(1)] }),
    // A duplicated seq inside one declared window.
    JSON.stringify({ ...base, fromSeq: 1, throughSeq: 1, frames: [frame(1), frame(1)] }),
    // A window-control kind with the control flag explicitly FALSE.
    JSON.stringify({ ...base, fromSeq: 0, throughSeq: 1, frames: [frame(0), { seq: 1, kind: 'chat_start', payload: { sessionId: 'x' }, control: false }] }),
    // A lifecycle kind with the flag omitted entirely.
    JSON.stringify({ ...base, fromSeq: 0, throughSeq: 1, frames: [frame(0), { seq: 1, kind: 'session_reset', payload: {} }] }),
    // A content-less user_message: it paints nothing yet claims the window.
    JSON.stringify({ ...base, fromSeq: 0, throughSeq: 1, frames: [frame(0), { seq: 1, kind: 'user_message', payload: {} }] }),
    // Extension vocabulary outside the durable display list.
    JSON.stringify({ ...base, fromSeq: 0, throughSeq: 1, frames: [frame(0), { seq: 1, kind: 'some-extension', payload: {} }] }),
  ]) {
    await writeFile(join(dir, storeName('a')), raw);
    assert.equal(await store.read('a', key, 'p'), undefined, raw);
  }
  // Positive control: an increasing mixed-vocabulary tail still round-trips.
  await writeFile(join(dir, storeName('a')), JSON.stringify({
    ...base,
    fromSeq: 0,
    throughSeq: 1,
    frames: [frame(0), { seq: 1, kind: 'tool_call', payload: { name: 'bash', callId: 'c1', arguments: 'ls' } }],
  }));
  const hit = await store.read('a', key, 'p');
  assert.ok(hit !== undefined, 'an admitted display tail is served');
  assert.deepEqual(hit!.frames.map((entry) => entry.kind), ['user_message', 'tool_call']);
});

test('the writer never stores a frame the read gate would refuse', async (t) => {
  const dir = await mkdtemp(join(tmpdir(), 'dsh-build-viewport-b11-write-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const store = await ViewportCheckpointStore.open(dir);
  await store.write('a', 'k', 'p', [
    frame(0),
    { seq: 1, kind: 'chat_start', payload: { sessionId: 'x' } } as unknown as PresentationEvent,
    { seq: 2, kind: 'user_message', payload: {} } as unknown as PresentationEvent,
    frame(3),
  ]);
  const hit = await store.read('a', 'k', 'p');
  assert.ok(hit !== undefined, 'the writable remainder still round-trips');
  assert.deepEqual(hit!.frames.map((entry) => entry.seq), [0, 3]);
});

async function corpusWith(id: string): Promise<{ root: string; path: string; revision: string }> {
  const root = await mkdtemp(join(tmpdir(), 'dsh-build-viewport-corpus-'));
  const dir = join(root, '--proj--', id);
  await mkdir(dir, { recursive: true });
  const path = join(dir, 'session.v4.jsonl.zstd');
  await writeFile(path, '');
  const revision = fileRevision(await stat(path, { bigint: true }));
  const records = [{ header: { id }, location: { kind: 'jsonl', path }, revision }];
  await ResumeCorpusCache.open(root, 'zstd', async () => records);
  return { root, path, revision };
}

test('5B: a historical (v0-v3) row keys on its composite corpus revision', async (t) => {
  const root = await mkdtemp(join(tmpdir(), 'dsh-build-viewport-v3-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  const dir = join(root, '--proj--', 'historic');
  await mkdir(dir, { recursive: true });
  const path = join(dir, 'session.v3.jsonl.zstd');
  await writeFile(path, '');
  const base = fileRevision(await stat(path, { bigint: true }));
  const composite = `${base}:${'a'.repeat(64)}`;
  await ResumeCorpusCache.open(root, 'zstd', async () => [
    { header: { id: 'historic' }, location: { kind: 'jsonl', path }, revision: composite },
  ]);
  const key = ResumeCorpusCache.provenKeyFor('historic');
  assert.deepEqual(key === undefined ? undefined : JSON.parse(key), ['historic', path, composite]);

  // The same file with a plain revision is not the host's identity: refuse it.
  ResumeCorpusCache.reset();
  await ResumeCorpusCache.open(root, 'zstd', async () => [
    { header: { id: 'historic' }, location: { kind: 'jsonl', path }, revision: base },
  ]);
  assert.equal(ResumeCorpusCache.provenKeyFor('historic'), undefined);
});

test('5B: the runtime refuses to preview a row the corpus never proved', async () => {
  ResumeCorpusCache.reset();
  const ctx = { get: () => undefined } as unknown as Context;
  assert.equal(await readViewportPreview(ctx, 'unproven', undefined), undefined);
});

test('5B: a proven identity serves the tail; a moved revision is a miss', async (t) => {
  const ctx = { get: () => undefined } as unknown as Context;
  const corpus = await corpusWith('a');
  t.after(() => rm(corpus.root, { recursive: true, force: true }));
  const key = ResumeCorpusCache.provenKeyFor('a');
  assert.ok(key !== undefined, 'the corpus scan proves a current generation');

  const store = await ViewportCheckpointStore.open();
  const presenter = presenterFingerprintFor(ctx)!;
  await store.write('a', key!, presenter, [frame(0), frame(1)]);
  const preview = await readViewportPreview(ctx, 'a', key);
  assert.deepEqual(preview?.frames.map((entry) => entry.seq), [0, 1]);
  assert.equal(preview?.throughSeq, 1);

  // Rewriting the log moves the revision: the row is unprovable until the next
  // listing, so the preview is a clean miss.
  await writeFile(corpus.path, 'more bytes');
  await ResumeCorpusCache.open(corpus.root, 'zstd', async () => []);
  assert.equal(ResumeCorpusCache.provenKeyFor('a'), undefined);
  assert.equal(await readViewportPreview(ctx, 'a', undefined), undefined);
});

test('5B: the writer binds the live stat revision under the durability proof', async () => {
  resetViewportStoreForTests();
  // The corpus snapshot is stale after a write open published a migration, so
  // the writer must prefer the host's current physical observation — but only
  // after the host proved the session's buffered events reached durable
  // storage (two identical stats alone cannot prove that).
  ResumeCorpusCache.reset();
  let persistenceFlushes = 0;
  const ctx = {
    get: (name: string): unknown => (name === 'sessionPersistence'
      ? {
        stat: async () => ({ revision: 'live-rev', location: { kind: 'jsonl', path: '/live/path' } }),
        flush: async () => { persistenceFlushes += 1; },
      }
      : name === 'sessions'
        ? { flush: async () => true }
        : undefined),
  } as unknown as Context;
  await refreshViewportCheckpoint(
    ctx, 's', [frame(0), frame(1)], JSON.stringify(['s', '/live/path', 'live-rev']), { id: 's' } as never,
  );
  const store = await ViewportCheckpointStore.open();
  const key = JSON.stringify(['s', '/live/path', 'live-rev']);
  const presenter = presenterFingerprintFor(ctx)!;
  const hit = await store.read('s', key, presenter);
  assert.deepEqual(hit?.frames.map((entry) => entry.seq), [0, 1]);
  assert.ok(persistenceFlushes > 0, 'the persistence layer was flushed before the write');
});

test('closing a window during an identity read cannot repopulate its dropped preview', async () => {
  resetViewportStoreForTests();
  let current = true;
  const ctx = {
    get: (name: string) => name === 'sessions' ? { flush: async () => true } : name === 'sessionPersistence' ? {
      stat: async () => {
        current = false;
        return { revision: 'late', location: { kind: 'jsonl', path: '/late/path' } };
      },
    } : undefined,
  } as unknown as Context;
  const key = JSON.stringify(['late', '/late/path', 'late']);
  await refreshViewportCheckpoint(ctx, 'late', [frame(1)], key, { id: 'late' } as never, () => current);
  assert.equal(current, false);
  const store = await ViewportCheckpointStore.open();
  assert.equal(await store.read('late', key, presenterFingerprintFor(ctx)!), undefined);
});

test('without a durability proof, buffered-only frames are never written', async () => {
  resetViewportStoreForTests();
  ResumeCorpusCache.reset();
  // The 's probe: both observations pin the SAME disk identity (DISK-0)
  // while the snapshot's rows are still buffered. Only a participating flush
  // proves they reached the file — without it the store must stay empty.
  const key = JSON.stringify(['s', '/live/path', 'DISK-0']);
  const disk = {
    get: (name: string): unknown => (name === 'sessionPersistence'
      ? { stat: async () => ({ revision: 'DISK-0', location: { kind: 'jsonl', path: '/live/path' } }), flush: async () => {} }
      : undefined),
  } as unknown as Context;
  const noListener = {
    get: (name: string): unknown => (name === 'sessions' ? { flush: async () => false } : disk.get(name)),
  } as unknown as Context;
  const throwing = {
    get: (name: string): unknown => (name === 'sessions'
      ? { flush: async () => { throw new Error('durability refused'); } }
      : disk.get(name)),
  } as unknown as Context;
  const absent = { get: (name: string): unknown => disk.get(name) } as unknown as Context;
  const store = await ViewportCheckpointStore.open();
  const presenter = presenterFingerprintFor(disk)!;
  await refreshViewportCheckpoint(noListener, 's', [frame(0)], key, { id: 's' } as never);
  await refreshViewportCheckpoint(throwing, 's', [frame(0)], key, { id: 's' } as never);
  await refreshViewportCheckpoint(absent, 's', [frame(0)], key, { id: 's' } as never);
  assert.equal(await store.read('s', key, presenter), undefined,
    'an unproven flush never stamps buffered rows with the disk identity');
});

interface FakeSession {
  id: string;
  header: { cwd: string; id: string };
  seq: number;
  events: Array<{ seq: number; type: string; data?: unknown }>;
  snapshotEvents(): Array<{ seq: number; type: string; data?: unknown }>;
  append(event: { type: string }): void;
}

interface FakeAgent {
  model: AgentHandle['agent']['model'];
  id: string;
  status: string;
  session: FakeSession;
  ctx: { get(name: string): unknown; on(name: string, listener: unknown): () => boolean };
  followup(message: unknown): void;
  inject(): void;
  steer(message: unknown): void;
  cancel(cause?: unknown, opts?: unknown): void;
  whenIdle(): Promise<void>;
}

interface Harness {
  ctx: Context;
  config: PluginConfig;
  state: RuntimeState;
  logger: Logger;
  pushed: PresentationEvent[];
  resumeCalls: string[];
  agents: Map<string, FakeAgent>;
  handleOf(agent: FakeAgent): AgentHandle;
}

/** The same fake host seam `switch-observe.test.ts` uses for the real path. */
function makeHarness(overrides: { resumeThrows?: boolean; flushThrows?: boolean } = {}): Harness {
  const pushed: PresentationEvent[] = [];
  const resumeCalls: string[] = [];
  const agents = new Map<string, FakeAgent>();

  const makeAgent = (agentId: string, sessionId: string): FakeAgent => {
    const session: FakeSession = {
      id: sessionId,
      header: { cwd: '/tmp/workspace', id: sessionId },
      seq: 1,
      events: [{ seq: 0, type: 'user/message' }],
      snapshotEvents: () => session.events,
      append: (event) => {
        session.events.push({ seq: session.seq, type: event.type });
        session.seq += 1;
      },
    };
    const agent: FakeAgent = {
      model: testAgentModel(),
      id: agentId,
      status: 'idle',
      session,
      ctx: { get: () => undefined, on: () => () => false },
      followup: () => {},
      inject: () => {},
      steer: () => {},
      cancel: () => {},
      whenIdle: async () => {},
    };
    agents.set(sessionId, agent);
    return agent;
  };

  const handleOf = (agent: FakeAgent): AgentHandle =>
    ({ agent, dispose: async () => {} }) as unknown as AgentHandle;

  makeAgent('agent-a', 'session-a');
  makeAgent('agent-b', 'session-b');

  const ctx = {
    get: (name: string): unknown => {
      if (name === 'agents') {
        return {
          resume: async (opts: { resumeSessionId: string }) => {
            const id = String(opts.resumeSessionId);
            resumeCalls.push(id);
            if (overrides.resumeThrows === true) throw new Error('resume refused');
            return handleOf(agents.get(id) ?? makeAgent(`agent-${id}`, id));
          },
          create: async () => handleOf(makeAgent('agent-created', 'session-created')),
        };
      }
      if (name === 'sessionPersistence') {
        return {
          stat: async (id: { toString(): string }) => ({
            header: { id: String(id) },
            location: { kind: 'jsonl', path: `/fixture/${String(id)}` },
            revision: '1',
          }),
          list: async () => [
            { header: { id: 'session-a' }, location: { kind: 'jsonl', path: '/fixture/session-a' }, revision: '1' },
            { header: { id: 'session-b' }, location: { kind: 'jsonl', path: '/fixture/session-b' }, revision: '1' },
          ],
        };
      }
      return undefined;
    },
    on: () => () => false,
    settings: {
      register: () => ({ get: () => ({}), watch: () => () => {}, update: async () => {} }),
    },
  } as unknown as Context;

  const native: NativeBinding = {
    startTui: () => {},
    pushEvents: (batch) => pushed.push(...batch),
    dispose: () => {},
  };

  const state = {
    disposed: false,
    inputStopped: false,
    resyncRequested: false,
    sessions: {
      flush: async () => { if (overrides.flushThrows === true) throw new Error('flush refused'); },
      get: () => undefined,
      list: () => [],
    },
    session: null,
    handle: null,
    native,
    batcher: null,
    disposeListener: null,
    disposeVisibilityWatch: null,
    toolPresenter: null,
    approvalAnswerer: null,
    disposeApproval: null,
    questionBridge: null,
    disposeQuestions: null,
    commandBridge: null,
    disposeCommands: null,
    disposeQueueWatch: null,
    configStore: null,
    displayEffective: null,
    statusEffective: null,
    languageEffective: null,
    startupModeEffective: null,
    sessionStartupEffective: null,
    jobOutputThrottleEffective: null,
    settingsScope: 'session',
    settingsRevision: 0,
    resumePickerRevision: 0,
    resumePickerFrameRevision: 0,
    resumePickerWatch: null,
    resumeSearch: null,
    lastScreenMode: null,
    thinkingCollapsed: true,
    recomputeConfigs: null,
    restartBusy: false,
    inputLockRequestId: null,
    tuiReady: true,
    modelSelectionRef: { current: { provider: 'p', model: 'm' } },
    modelCatalogRevision: 0,
    permissionCatalogRevision: 0,
    disposePermissionCatalogWatch: null,
    disposeAdaptersWatch: null,
    lastSeq: -1,
    snapshotBuilder: null,
    disposeSnapshotTimer: null,
    workSurfaces: null,
    fileReferenceQuery: null,
    transitionCoordinator: new AgentTransitionCoordinator(),
    deliveredWindow: null,
    durableTurnLoadWatermark: 0,
  } as unknown as RuntimeState;
  adoptLegacyWindow(state);

  return {
    ctx,
    config: { batchDelayMs: 1 } as unknown as PluginConfig,
    state,
    logger: {
      info: () => {},
      warn: () => {},
      error: () => {},
      debug: () => {},
    } as unknown as Logger,
    pushed,
    resumeCalls,
    agents,
    handleOf,
  };
}

async function bindInitial(h: Harness): Promise<void> {
  h.state.callbacks = composeRuntimeCallbacks(h.ctx, h.config, h.state, h.logger);
  const ok = await enterChat(h.ctx, h.config, h.state, h.logger, h.handleOf(h.agents.get('session-a')!), true);
  assert.equal(ok, true, 'initial chat entry must succeed');
  await drain();
}

/** Write a checkpoint for `session-b` and prove its key via the corpus scan. */
async function armCheckpoint(): Promise<{ key: string; presenter: string }> {
  // The checkpoint is bound to the SAME identity the switch observes through
  // its own `stat`, not to a process-wide last-scan map.
  const key = JSON.stringify(['session-b', '/fixture/session-b', '1']);
  const ctx = { get: () => undefined } as unknown as Context;
  const presenter = presenterFingerprintFor(ctx)!;
  const store = await ViewportCheckpointStore.open();
  await store.write('session-b', key, presenter, [frame(0), frame(1)]);
  return { key, presenter };
}

const previewEvents = (pushed: readonly PresentationEvent[]): Array<{ payload: { events: PresentationEvent[] } }> =>
  pushed.filter((event) => event.kind === 'session_preview') as unknown as Array<{ payload: { events: PresentationEvent[] } }>;

test('5B: a cold target paints the verified preview BEFORE the real replay', async () => {
  ResumeCorpusCache.reset();
  resetViewportStoreForTests();
  await armCheckpoint();
  const h = makeHarness();
  await bindInitial(h);
  h.pushed.length = 0;
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await drain();
  const kinds = h.pushed.map((event) => event.kind);
  const preview = kinds.indexOf('session_preview');
  const reset = kinds.indexOf('session_reset');
  assert.ok(preview >= 0, `a verified checkpoint paints first (${kinds.join(',')})`);
  assert.ok(reset > preview, 'the real hydration reset follows the optimistic paint');
  assert.deepEqual(previewEvents(h.pushed)[0]!.payload.events.map((entry) => entry.seq), [0, 1]);
});

test('5B: Minimal never receives the speculative paint', async () => {
  ResumeCorpusCache.reset();
  resetViewportStoreForTests();
  await armCheckpoint();
  const h = makeHarness();
  h.state.startupModeEffective = 'minimal';
  await bindInitial(h);
  h.pushed.length = 0;
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await drain();
  assert.equal(h.pushed.some((event) => event.kind === 'session_preview'), false);
});

test('5B: a refused resume clears the paint and drops the checkpoint', async () => {
  ResumeCorpusCache.reset();
  resetViewportStoreForTests();
  const armed = await armCheckpoint();
  const h = makeHarness({ resumeThrows: true });
  await bindInitial(h);
  h.pushed.length = 0;
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await until(() => h.pushed.some((event) => event.kind === 'session_preview'), 'the verified preview paint');
  const store = await ViewportCheckpointStore.open();
  await until(async () => (await store.read('session-b', armed.key, armed.presenter)) === undefined, 'the refused entry to drop');
  assert.deepEqual(h.resumeCalls, ['session-b'], 'the host open was attempted');
  const painted = previewEvents(h.pushed);
  assert.ok(painted.length >= 1, `the verified paint was pushed (${painted.length})`);
  const clears = h.pushed.filter((event) => event.kind === 'session_preview_clear');
  assert.equal(clears.length, 1, 'exactly one addressed rollback is sent');
  assert.equal((clears[0]!.payload as { sessionId?: string }).sessionId, 'session-b');
  assert.equal('events' in (clears[0]!.payload as object), false, 'a clear carries no frames');
});


test('a source flush failure never paints the target preview', async () => {
  ResumeCorpusCache.reset();
  resetViewportStoreForTests();
  await armCheckpoint();
  const h = makeHarness({ flushThrows: true });
  await bindInitial(h);
  h.pushed.length = 0;
  await switchIntoSession(h.ctx, h.config, h.state, h.logger, 'session-b');
  await drain();
  assert.equal(
    h.pushed.some((event) => event.kind === 'session_preview'),
    false,
    'the preview must wait for the source flush to succeed',
  );
  assert.equal(h.state.deliveredWindow?.sessionId, 'session-a', 'the source window stays bound');
  assert.equal(h.state.inputStopped, false, 'input is released on the failed switch');
});
