/**
 * The single-owner session catalog: physical-stat read proof for locally
 * proved rows (zero full-corpus host scans, zero whole-corpus-digest
 * sensitivity), safe incremental flush (a partial pass never wipes another
 * project's entries), one-shot v1/v2 cleanup, and the conservative host
 * fallback for unprovable rows.
 */
import assert from 'node:assert/strict';
import { access, mkdir, mkdtemp, readFile, rm, stat, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import type { Context } from '@deepseek-ai/cordis';
import { SessionId, buildSessionHeader } from '@deepseek-ai/dsh-session';
import { SessionCatalog } from '../src/runtime/session-catalog.js';
import { fileRevision } from '../src/runtime/resume-log-index.js';
import { readPickerLog } from '../src/runtime/resume-summary.js';
import type { PersistedSessionRecord } from '../src/session-picker.js';

const DIGEST_A = 'a'.repeat(64);
const DIGEST_B = 'b'.repeat(64);

function record(id: string, path: string, revision: string): PersistedSessionRecord {
  return { header: { id }, location: { kind: 'jsonl', path }, revision };
}

/** A read handle whose `read` runs `onRead` first (drive mid-read mutations). */
function handleFor(id: string, onRead?: () => Promise<void>) {
  return {
    id: SessionId(id),
    header: buildSessionHeader(SessionId(id)),
    inheritedEventCount: 0,
    read: async () => {
      await onRead?.();
      return { eventState: 'detached', events: [] };
    },
    close: async () => {},
  };
}

function ctxFor(persistence: unknown): Context {
  return { get: (name: string) => (name === 'sessionPersistence' ? persistence : undefined) } as unknown as Context;
}

test('a historical row stays cacheable while an unrelated v4 append moves the corpus digest', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'dsh-build-catalog-historical-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const logPath = join(dir, 'session.v3.jsonl');
  await writeFile(logPath, '{}\n');
  const physical = fileRevision(await stat(logPath, { bigint: true }));
  const enumerated = record('session-h', logPath, `${physical}:${DIGEST_A}`);
  let stats = 0;
  // The host reports the SAME physical revision but a NEW whole-corpus digest:
  // an unrelated v4 session appended anywhere in the corpus.
  const persistence = {
    stat: async () => { stats += 1; return record('session-h', logPath, `${physical}:${DIGEST_B}`); },
    open: async () => handleFor('session-h'),
  };
  const catalog = new SessionCatalog({
    cacheFile: join(dir, 'resume-summary-v3.json'),
    logIndex: { keyFor: () => 'historical-closure-key', childClosureOf: () => [] },
    persistence,
  });
  const summary = { blank: false, activitySeq: 3, hasShell: false, title: 'historical' };
  const result = await catalog.read('session-h', enumerated, async proof => {
    assert.ok(proof !== undefined, 'a locally proved row reads with the physical proof');
    assert.equal(proof.revision, physical);
    const log = await readPickerLog(ctxFor(persistence), 'session-h', enumerated, undefined, proof);
    return { ...summary, revision: log.revision };
  });
  assert.deepEqual(result, summary);
  assert.equal(stats, 0, 'a locally proved row never calls persistence.stat');
  await catalog.flush();
  assert.match(await readFile(join(dir, 'resume-summary-v3.json'), 'utf8'), /historical-closure-key/);
});

test('a physical rewrite across the read window leaves the read unbound', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'dsh-build-catalog-rewrite-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const logPath = join(dir, 'session.v3.jsonl');
  await writeFile(logPath, '{}\n');
  const physical = fileRevision(await stat(logPath, { bigint: true }));
  const enumerated = record('session-h', logPath, `${physical}:${DIGEST_A}`);
  const persistence = {
    stat: async () => { throw new Error('must not scan'); },
    open: async () => handleFor('session-h', async () => { await writeFile(logPath, '{}\n{}\n'); }),
  };
  const catalog = new SessionCatalog({
    cacheFile: join(dir, 'resume-summary-v3.json'),
    logIndex: { keyFor: () => 'historical-closure-key', childClosureOf: () => [] },
    persistence,
  });
  const summary = { blank: false, activitySeq: 3, hasShell: false, title: 'read' };
  const result = await catalog.read('session-h', enumerated, async proof => {
    const log = await readPickerLog(ctxFor(persistence), 'session-h', enumerated, undefined, proof);
    assert.equal(log.revision, undefined, 'the rewrite across the window leaves the read unbound');
    return { ...summary, revision: log.revision };
  });
  assert.deepEqual(result, summary, 'the frame still serves what the read returned');
  await catalog.flush();
  // Nothing was proved: the flush is a no-op and no cache file is written.
  const written = JSON.parse(await readFile(join(dir, 'resume-summary-v3.json'), 'utf8').catch(() => '[]'));
  assert.deepEqual(written, [], 'the unbound read never poisons the cache');
});

test('a format refusal on a proved row caches without the corpus digest and re-raises identically', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'dsh-build-catalog-refusal-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const logPath = join(dir, 'session.v3.jsonl');
  await writeFile(logPath, '{}\n');
  const physical = fileRevision(await stat(logPath, { bigint: true }));
  const enumerated = record('session-h', logPath, `${physical}:${DIGEST_A}`);
  let stats = 0;
  const persistence = { stat: async () => { stats += 1; return enumerated; }, open: async () => handleFor('session-h') };
  const catalog = new SessionCatalog({
    cacheFile: join(dir, 'resume-summary-v3.json'),
    logIndex: { keyFor: () => 'historical-closure-key', childClosureOf: () => [] },
    persistence,
  });
  const refusal = () => Object.assign(new Error('unsupported format'), {
    name: 'SessionFormatUnsupportedError',
    location: { kind: 'jsonl', path: logPath },
  });
  await assert.rejects(catalog.read('session-h', enumerated, async () => { throw refusal(); }), /unsupported format/);
  assert.equal(stats, 0, 'the refusal proof is one O(1) stat, never a host scan');
  await catalog.flush();
  const unreadable = JSON.parse(await readFile(join(dir, 'resume-summary-v3-unreadable.json'), 'utf8'));
  assert.equal(unreadable.length, 1);
  assert.equal(unreadable[0][0], 'historical-closure-key');
  // The next open enumerates a SHIFTED corpus digest: the same local key
  // serves the identical refusal without re-reading.
  const shifted = record('session-h', logPath, `${physical}:${DIGEST_B}`);
  let computes = 0;
  await assert.rejects(catalog.read('session-h', shifted, async () => {
    computes += 1;
    throw new Error('should not be reached');
  }), error => {
    assert.equal((error as Error).name, 'SessionFormatUnsupportedError');
    assert.equal((error as Error).message, 'unsupported format');
    return true;
  });
  assert.equal(computes, 0, 'the negative cache re-raises the identical refusal');
});

test('a partial flush preserves other projects and a full flush prunes deleted rows', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'dsh-build-catalog-flush-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const cacheFile = join(dir, 'resume-summary-v3.json');
  const otherKey = JSON.stringify(['session-other', '/fixture/other', '1:2:3:4:5']);
  const otherSummary = { blank: false, activitySeq: 9, hasShell: false, title: 'other project' };
  await writeFile(cacheFile, JSON.stringify([[otherKey, otherSummary]]));
  const catalog = new SessionCatalog({
    cacheFile,
    logIndex: { keyFor: row => (row.header?.id === 'session-a' ? 'a-key' : undefined), childClosureOf: () => [] },
  });
  const enumerated = record('session-a', '/fixture/a', '1:2:3:4:5');
  const summary = { blank: false, activitySeq: 2, hasShell: false, title: 'this project' };
  await catalog.read('session-a', enumerated, async () => ({ ...summary, revision: '1:2:3:4:5' }));
  // Frame-1 style partial flush: the untouched other-project entry survives.
  await catalog.flush();
  let entries: unknown[][] = JSON.parse(await readFile(cacheFile, 'utf8'));
  assert.deepEqual(entries.map(entry => entry[0]).sort(), ['a-key', otherKey].sort());
  // A complete full-corpus pass prunes rows no live enumeration names.
  await catalog.flush({ pruneToKeys: new Set(['a-key']) });
  entries = JSON.parse(await readFile(cacheFile, 'utf8'));
  assert.deepEqual(entries.map(entry => entry[0]), ['a-key']);
  // Nothing new and nothing pruned: a no-op leaves the file untouched.
  const before = await readFile(cacheFile, 'utf8');
  await catalog.flush();
  assert.equal(await readFile(cacheFile, 'utf8'), before);
});

async function seedRetiredCaches(dir: string) {
  const legacyFiles = [1, 2].flatMap(version => [`resume-summary-v${version}.json`, `resume-summary-v${version}-unreadable.json`]);
  for (const name of legacyFiles) {
    await writeFile(join(dir, name), JSON.stringify([['a-key', { title: 'stale', blank: true, inputClear: true, hasShell: false, activitySeq: 1 }]]));
  }
  return legacyFiles;
}

test('v3 ignores and retires both older cache versions', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'dsh-build-catalog-v1-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const cacheFile = join(dir, 'resume-summary-v3.json');
  const legacyFiles = await seedRetiredCaches(dir);
  const catalog = new SessionCatalog({
    cacheFile,
    logIndex: { keyFor: () => 'a-key', childClosureOf: () => [] },
  });
  const enumerated = record('session-a', '/fixture/a', '1:2:3:4:5');
  const row = await catalog.read('session-a', enumerated, async () => ({
    blank: false, activitySeq: 1, hasShell: false, title: 'row', revision: '1:2:3:4:5',
  }));
  assert.equal(row.blank, false);
  assert.equal(row.title, 'row');
  await catalog.flush();
  await access(cacheFile);
  for (const legacy of legacyFiles) {
    await assert.rejects(access(join(dir, legacy)), 'legacy summary is retired');
  }
});

test('an unprovable row defers to the host stat and is never blindly reused', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'dsh-build-catalog-unprovable-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const cacheFile = join(dir, 'resume-summary-v3.json');
  const enumerated = record('session-a', '/fixture/a', '1:2:3:4:5:6');
  const summary = { blank: false, activitySeq: 4, hasShell: false, title: 'cached' };
  let resolved: PersistedSessionRecord | undefined = enumerated;
  let stats = 0;
  const persistence = { stat: async () => { stats += 1; return resolved; } };
  const seed = new SessionCatalog({ cacheFile, persistence });
  await seed.read('session-a', enumerated, async proof => {
    assert.equal(proof, undefined, 'an unprovable row never receives the physical proof');
    return { ...summary, revision: enumerated.revision };
  });
  await seed.flush();
  // A repeat open with the SAME host verdict reuses without reading.
  const warm = new SessionCatalog({ cacheFile, persistence });
  assert.deepEqual(await warm.read('session-a', enumerated, async () => {
    throw new Error('must hit the cache');
  }), summary);
  assert.ok(stats > 0, 'the host stat verifies the reuse');
  // A generation the host no longer resolves under this id is never reused.
  stats = 0;
  resolved = { ...enumerated, revision: '9:9:9:9:9:9' };
  await warm.read('session-a', enumerated, async () => ({ ...summary, title: 're-read' }));
  // The replaced verdict is not published under the old enumeration key.
  const fresh = new SessionCatalog({ cacheFile, persistence });
  resolved = enumerated;
  const reread = await fresh.read('session-a', enumerated, async () => ({ ...summary, title: 'again' }));
  assert.deepEqual(reread, summary);
});

test('an unprovable row reuse survives a class-shaped host backend (bound stat)', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'dsh-build-catalog-bound-stat-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const cacheFile = join(dir, 'resume-summary-v3.json');
  const enumerated = record('session-a', '/fixture/a', '1:2:3:4:5:6');
  const summary = { blank: false, activitySeq: 4, hasShell: false, title: 'cached' };
  // A class-shaped backend whose `stat` reads instance state: a detached
  // method call loses `this`, rejects here, and silently kills the reuse path.
  class HostBackendStub {
    readonly seen: string[] = [];
    private readonly resolved: PersistedSessionRecord | undefined;
    constructor(resolved: PersistedSessionRecord | undefined) {
      this.resolved = resolved;
    }
    async stat(id: string): Promise<PersistedSessionRecord | undefined> {
      await this.ensureRootEncoding();
      this.seen.push(id);
      return this.resolved;
    }
    private async ensureRootEncoding(): Promise<void> {
      await Promise.resolve(this.seen.length);
    }
  }
  const seed = new SessionCatalog({ cacheFile, persistence: new HostBackendStub(enumerated) });
  await seed.read('session-a', enumerated, async () => ({ ...summary, revision: enumerated.revision }));
  await seed.flush();
  const warmBackend = new HostBackendStub(enumerated);
  const warm = new SessionCatalog({ cacheFile, persistence: warmBackend });
  assert.deepEqual(await warm.read('session-a', enumerated, async () => {
    throw new Error('must hit the cache');
  }), summary);
  assert.deepEqual(warmBackend.seen, ['session-a'], 'the host stat ran as a bound method');
});

test('a newer generation published mid-read leaves the read unbound', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'dsh-build-catalog-swap-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const logPath = join(dir, 'session.v3.jsonl');
  await writeFile(logPath, '{}\n');
  const physical = fileRevision(await stat(logPath, { bigint: true }));
  const dirRevision = fileRevision(await stat(dir, { bigint: true }));
  const enumerated = record('session-h', logPath, `${physical}:${DIGEST_A}`);
  const persistence = {
    stat: async () => { throw new Error('must not scan'); },
    open: async () => handleFor('session-h', async () => {
      // A v4 generation for the SAME id is published mid-read: the host read
      // re-resolves the id to the highest generation, so the bytes served are
      // the v4's while the enumeration still names v3.
      await writeFile(join(dir, 'session.v4.jsonl'), '{}\n');
    }),
  };
  const catalog = new SessionCatalog({
    cacheFile: join(dir, 'resume-summary-v3.json'),
    logIndex: {
      keyFor: () => 'historical-closure-key',
      childClosureOf: () => [],
      sessionDirFor: () => ({ path: dir, revision: dirRevision }),
    },
    persistence,
  });
  const summary = { blank: false, activitySeq: 3, hasShell: false, title: 'swapped' };
  const result = await catalog.read('session-h', enumerated, async proof => {
    assert.ok(proof !== undefined, 'the proved row reads with the physical proof');
    assert.deepEqual(proof.dir, { path: dir, revision: dirRevision },
      'the proof carries the enumerated session directory');
    const log = await readPickerLog(ctxFor(persistence), 'session-h', enumerated, undefined, proof);
    assert.equal(log.revision, undefined,
      'the directory revision moved across the read: the read is unbound');
    return { ...summary, revision: log.revision };
  });
  assert.deepEqual(result, summary, 'the frame still serves what the read returned');
  await catalog.flush();
  // The v4 bytes are never cached under the v3 key.
  const written = JSON.parse(await readFile(join(dir, 'resume-summary-v3.json'), 'utf8').catch(() => '[]'));
  assert.deepEqual(written, [], 'the swapped read never poisons the cache');
});

test('a failed v3 write stays dirty and the next flush retries it', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'dsh-build-catalog-write-fail-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  // A regular file blocks the cache directory: the atomic write fails.
  await writeFile(join(dir, 'cache'), 'blocker');
  const cacheFile = join(dir, 'cache', 'resume-summary-v3.json');
  const catalog = new SessionCatalog({
    cacheFile,
    logIndex: { keyFor: () => 'a-key', childClosureOf: () => [] },
  });
  const enumerated = record('session-a', '/fixture/a', '1:2:3:4:5');
  await catalog.read('session-a', enumerated, async () => ({
    blank: false, activitySeq: 1, hasShell: false, title: 'row', revision: '1:2:3:4:5',
  }));
  await catalog.flush();
  await assert.rejects(access(cacheFile), 'the failed write left no cache file');
  // Unblocking the directory: the pending entry is written by the retry.
  await rm(join(dir, 'cache'));
  await mkdir(join(dir, 'cache'));
  await catalog.flush();
  const entries = JSON.parse(await readFile(cacheFile, 'utf8')) as unknown[][];
  assert.deepEqual(entries.map(entry => entry[0]), ['a-key']);
});

test('a warm v3 cache retires the legacy v1/v2 files on load without a write', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'dsh-build-catalog-warm-v1-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const cacheFile = join(dir, 'resume-summary-v3.json');
  const key = JSON.stringify(['session-a', '/fixture/a', '1:2:3:4:5:6']);
  const summary = { blank: false, activitySeq: 1, hasShell: false, title: 'warm' };
  await writeFile(cacheFile, JSON.stringify([[key, summary]]));
  const v3Before = await readFile(cacheFile, 'utf8');
  const legacyFiles = await seedRetiredCaches(dir);
  const enumerated = record('session-a', '/fixture/a', '1:2:3:4:5:6');
  const persistence = { stat: async () => enumerated };
  const catalog = new SessionCatalog({ cacheFile, persistence });
  // Nothing is computed and nothing is flushed: the warm v3 file alone must
  // retire the legacy v1/v2 files beside it.
  assert.deepEqual(await catalog.read('session-a', enumerated, async () => {
    throw new Error('must hit the cache');
  }), summary);
  for (const legacy of legacyFiles) {
    await assert.rejects(access(join(dir, legacy)), 'legacy summary is retired');
  }
  assert.equal(await readFile(cacheFile, 'utf8'), v3Before, 'the warm v3 file is not rewritten');
});

test('unknown verdicts do not survive a cache round trip and do not shadow a successful retry', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'dsh-build-catalog-unknown-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const cacheFile = join(dir, 'resume-summary-v3.json');
  const options = { cacheFile, logIndex: { keyFor: () => 'key', childClosureOf: () => [] } };
  const catalog = new SessionCatalog(options);
  const row = record('session-a', '/fixture/a', '1:2:3:4:5');
  const summary = { activitySeq: 2, hasShell: false, revision: row.revision };
  const missing = await catalog.read('session-a', row, async () => summary);
  assert.equal(missing.blank, undefined);
  const missingInbox = await catalog.read('session-a', row, async () => ({ ...summary, blank: true }));
  assert.equal(missingInbox.blank, true);
  assert.equal(missingInbox.inputClear, undefined);
  await catalog.flush();
  await assert.rejects(access(cacheFile));
  const fresh = await catalog.read('session-a', row, async () => ({ ...summary, blank: true, inputClear: true }));
  assert.equal(fresh.blank, true);
  assert.equal(fresh.inputClear, true);
  await catalog.flush();
  const warm = await new SessionCatalog(options).read('session-a', row, async () => assert.fail('warm read'));
  assert.deepEqual(warm, fresh);
});

test('a failed listing is attempted once even when the physical inventory is available', async t => {
  const root = await mkdtemp(join(tmpdir(), 'dsh-build-catalog-degraded-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  const catalog = new SessionCatalog({ cacheFile: join(root, 'resume-summary-v3.json') });
  let attempts = 0;
  const snapshot = await catalog.openSnapshot({
    config: { root }, list: async () => { attempts++; throw new Error('offline'); },
  });
  assert.equal(attempts, 1);
  assert.equal(snapshot.records, undefined);
});

test('an appended file or a newer sibling generation prevents a stale write open', async t => {
  const root = await mkdtemp(join(tmpdir(), 'dsh-build-catalog-stale-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  const path = join(root, 'session.v3.jsonl');
  await writeFile(path, 'old');
  const revision = fileRevision(await stat(path, { bigint: true }));
  const dir = { path: root, revision: fileRevision(await stat(root, { bigint: true })) };
  const row = record('session-a', path, revision);
  const catalog = new SessionCatalog({ cacheFile: join(root, 'unused.json') });
  const snapshot = {
    records: [row], persistence: { stat: async () => assert.fail('no host scan') },
    logIndex: { keyFor: () => 'key', childClosureOf: () => [], sessionDirFor: () => dir },
  };
  assert.equal(await catalog.stillCurrent('session-a', row, snapshot), true);
  await writeFile(join(root, 'session.v4.jsonl'), 'newer');
  assert.equal(await catalog.stillCurrent('session-a', row, snapshot), false);
  dir.revision = fileRevision(await stat(root, { bigint: true }));
  await writeFile(path, 'different bytes');
  assert.equal(await catalog.stillCurrent('session-a', row, snapshot), false);
});
