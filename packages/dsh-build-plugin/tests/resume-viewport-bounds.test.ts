/**
 * checkpoint eviction and byte accounting.
 *
 * The old eviction inverted the keep set (25 files -> delete all 25) and
 * measured UTF-16 string length, so a 34 MiB entry survived. These tests drive
 * the REAL store through an in-memory filesystem seam:
 *   - 25 small files keep the newest 24 and delete exactly one oldest;
 *   - an oversized entry is evicted, never retained;
 *   - a single checkpoint over the hard per-entry cap is not written;
 *   - a file past the read cap is treated as a miss.
 */
import assert from 'node:assert/strict';
import { join } from 'node:path';
import { test } from 'node:test';

import type { CheckpointFs } from '../src/runtime/resume-viewport.js';
import { CHECKPOINT_BYTE_CAP, ViewportCheckpointStore } from '../src/runtime/resume-viewport.js';
import type { PresentationEvent } from '../src/types.js';

const DIR = '/fake/store';

interface Entry { data: string; size: number; mtimeMs: number }

function fakeFs(seed: Record<string, Entry> = {}): { fs: CheckpointFs; files: Map<string, Entry>; writes: string[] } {
  const files = new Map(Object.entries(seed));
  const writes: string[] = [];
  let clock = 1;
  const fs: CheckpointFs = {
    mkdir: async () => {},
    readFile: async (path) => {
      const entry = files.get(path);
      if (entry === undefined) throw Object.assign(new Error('ENOENT'), { code: 'ENOENT' });
      return entry.data;
    },
    writeFileAtomic: async (path, data) => {
      writes.push(path);
      files.set(path, { data, size: Buffer.byteLength(data, 'utf8'), mtimeMs: (clock += 1) });
    },
    readdir: async () => [...files.keys()].filter((path) => path.startsWith(`${DIR}/`)).map((path) => path.slice(DIR.length + 1)),
    stat: async (path) => {
      const entry = files.get(path);
      if (entry === undefined) throw Object.assign(new Error('ENOENT'), { code: 'ENOENT' });
      return { size: entry.size, mtimeMs: entry.mtimeMs };
    },
    rm: async (path) => { files.delete(path); },
  };
  return { fs, files, writes };
}

function smallFiles(count: number): Record<string, Entry> {
  const seed: Record<string, Entry> = {};
  for (let index = 0; index < count; index += 1) {
    seed[join(DIR, `entry-${String(index).padStart(2, '0')}.json`)] = {
      data: '{}',
      size: 1_000,
      mtimeMs: index + 1,
    };
  }
  return seed;
}

test('25 small checkpoints keep the newest 24 and delete only the oldest', async () => {
  const { fs, files } = fakeFs(smallFiles(25));
  const store = await ViewportCheckpointStore.open(DIR, fs);
  const oldest = join(DIR, 'entry-00.json');
  await store.enforceBounds();
  assert.equal(files.size, 24, 'only the count bound is exceeded by one');
  assert.equal(files.has(oldest), false, 'the single oldest file is evicted');
  assert.ok(files.has(join(DIR, 'entry-01.json')), 'the next oldest is retained');
  assert.ok(files.has(join(DIR, 'entry-24.json')), 'the newest is retained');
});

test('a 34 MiB checkpoint is evicted, never retained', async () => {
  const oversized = join(DIR, 'oversized.json');
  const { fs, files } = fakeFs({
    [oversized]: { data: '', size: 34 * 1024 * 1024, mtimeMs: 1 },
  });
  const store = await ViewportCheckpointStore.open(DIR, fs);
  await store.enforceBounds();
  assert.equal(files.has(oversized), false, 'the oversized entry is not retained');
});

test('a single checkpoint over the hard cap is refused (including min-8 frames)', async () => {
  const { fs, writes } = fakeFs();
  const store = await ViewportCheckpointStore.open(DIR, fs);
  // Eight frames, each large enough that the min-frames floor would exceed the
  // hard 16 KB per-entry cap. The whole checkpoint must be skipped.
  const frames: PresentationEvent[] = Array.from({ length: 10 }, (_, index) => ({
    seq: index + 1,
    kind: 'assistant_message',
    payload: { content: 'x'.repeat(CHECKPOINT_BYTE_CAP) },
  })) as PresentationEvent[];
  await store.write('session-a', 'key', 'presenter', frames);
  assert.deepEqual(writes, [], 'nothing over the hard byte cap is written');
});

test('a file past the read cap is treated as a miss and dropped', async () => {
  const pathFor = (await import('node:crypto')).createHash('sha256').update('session-a').digest('hex').slice(0, 32);
  const path = join(DIR, `${pathFor}.json`);
  const { fs, files } = fakeFs({
    [path]: { data: '{}', size: CHECKPOINT_BYTE_CAP * 5, mtimeMs: 1 },
  });
  const store = await ViewportCheckpointStore.open(DIR, fs);
  assert.equal(await store.read('session-a', 'key', 'presenter'), undefined);
  assert.equal(files.has(path), false, 'the oversized file is dropped');
});
