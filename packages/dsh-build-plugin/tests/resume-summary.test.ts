/**
 * The read-binding contracts of `/resume` summary reads: what a read may
 * publish, what the durable cache may serve, and the read-only identity
 * binding of `readPickerLog` itself. The cache behavior runs through the
 * production `SessionCatalog` (the retired `ResumeSummaryCache` is gone).
 */
import assert from 'node:assert/strict';
import { mkdtemp, readFile, rm, stat, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { Context } from '@deepseek-ai/cordis';
import { SessionId, buildSessionHeader } from '@deepseek-ai/dsh-session';
import { readPickerLog } from '../src/runtime/resume-summary.js';
import { SessionCatalog } from '../src/runtime/session-catalog.js';
import { fileRevision } from '../src/runtime/resume-log-index.js';

test('independent picker opens reuse only summaries for the listed file and revision', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'dsh-build-resume-summary-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const file = join(dir, 'resume-summary-v3.json');
  const base = { header: { id: 'a' }, location: { kind: 'jsonl', path: '/fixture/a' }, revision: '1' };
  const summary = { blank: false, activitySeq: 2, hasShell: true, title: 'before' };
  const miss = async () => { throw new Error('unexpected log read'); };
  let resolved: typeof base | undefined = base;
  const open = () => new SessionCatalog({ cacheFile: file, persistence: { stat: async () => resolved } });
  const first = open();
  await first.read('a', base, async () => ({ ...summary, revision: '1' }));
  await first.flush();
  assert.deepEqual(await open().read('a', base, miss), summary);
  // The host refuses the id (damaged duplicate): the row is re-read and the
  // read is what reports the real failure.
  const conflicting = new SessionCatalog({
    cacheFile: file,
    persistence: { stat: async () => { throw new Error('duplicate ID'); } },
  });
  await assert.rejects(conflicting.read('a', base, async () => { throw new Error('unreadable log'); }), /unreadable log/);
  // The host no longer resolves the id at all: never blindly reused.
  resolved = undefined;
  await assert.rejects(open().read('a', base, miss));

  const second = open();
  const edited = { ...base, revision: '2' };
  const newer = { ...summary, title: 'after' };
  resolved = edited;
  // A stale enumeration whose read proved no revision serves this frame only.
  assert.deepEqual(await open().read('a', base, async () => newer), newer);
  await second.read('a', edited, async () => ({ ...newer, revision: '2' }));
  await second.flush();
  assert.deepEqual(await open().read('a', edited, miss), newer);
  await assert.rejects(open().read('a', base, miss));
  await assert.rejects(open().read('b', edited, miss));
  await assert.rejects(open().read('a', { ...edited, location: { kind: 'jsonl', path: '/other' } }, miss));

  // A racing read of the OLD enumeration while the host names the newer
  // generation republishes under the old key only: the newer enumeration is
  // never served the old content.
  const racing = open();
  await racing.read('a', base, async () => ({ ...summary, revision: '1' }));
  await racing.flush();
  await assert.rejects(open().read('a', base, miss), 'old-enumeration content stops being served once the host names the newer generation');

  const attached = open();
  await attached.read('b', base, async () => summary);
  await attached.flush();
  await assert.rejects(open().read('b', base, miss), 'a read without a read-proved revision never populates the durable cache');
  await writeFile(file, '{ broken cache');
  const recovered = open();
  await recovered.read('a', edited, async () => ({ ...newer, revision: '2' }));
  await recovered.flush();
  assert.deepEqual(await open().read('a', edited, miss), newer);
  assert.doesNotMatch(await readFile(file, 'utf8'), /events|executionId|messageId/);
});

test('an index that cannot prove a row defers to the host and never reuses blind', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'dsh-build-resume-index-hit-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const file = join(dir, 'resume-summary-v3.json');
  const record = { header: { id: 'a' }, location: { kind: 'jsonl', path: '/fixture/a' }, revision: '1:2:3:4:5' };
  const summary = { blank: false, activitySeq: 2, hasShell: false, title: 'cached' };
  const miss = async () => { throw new Error('unexpected log read'); };
  // The index proves nothing for this row: every key degrades to the
  // enumeration triple, and the host verdict guards every reuse.
  const unprovable = { keyFor: () => undefined, childClosureOf: () => [] };
  const open = (stat: () => Promise<typeof record | undefined>) =>
    new SessionCatalog({ cacheFile: file, persistence: { stat }, logIndex: unprovable });
  const seed = open(async () => record);
  await seed.read('a', record, async () => ({ ...summary, revision: record.revision }));
  await seed.flush();
  assert.deepEqual(await open(async () => record).read('a', record, miss), summary);
  // A damaged duplicate makes the host's own stat fail; the row must be
  // re-read (and the read is what reports the real failure), never served from
  // the stale cache.
  await assert.rejects(
    open(async () => { throw new Error('duplicate ID'); })
      .read('a', record, async () => { throw new Error('unreadable log'); }),
    /unreadable log/,
  );
  // A generation the host no longer resolves under this id must not be reused.
  await assert.rejects(
    open(async () => ({ ...record, revision: '9:9:9:9:9' })).read('a', record, miss),
    'a replaced generation cannot serve the cached summary',
  );
});

test('a read that proved no identity serves once and is never cached', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'dsh-build-resume-observed-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const file = join(dir, 'resume-summary-v3.json');
  const record = { header: { id: 'a' }, location: { kind: 'jsonl', path: '/fixture/a' }, revision: '1' };
  const summary = { blank: false, activitySeq: 2, hasShell: false, title: 'observed?' };
  let computes = 0;
  // The read proved no revision, so the result serves this frame and must not
  // be published under any key — even though the host could resolve the row.
  const compute = async () => { computes += 1; return summary; };
  const open = () => new SessionCatalog({ cacheFile: file, persistence: { stat: async () => record } });
  assert.deepEqual(await open().read('a', record, compute), summary);
  await open().flush();
  await open().read('a', record, compute);
  assert.equal(computes, 2, 'a read without a read-proved identity never populates the durable cache');
});

test('a deterministic refusal is cached only for allowed names and the current format', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'dsh-build-resume-refusal-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const file = join(dir, 'resume-summary-v3.json');
  const logPath = join(dir, 'session.v3.jsonl');
  await writeFile(logPath, '{}\n');
  const physical = fileRevision(await stat(logPath, { bigint: true }));
  const record = { header: { id: 'a' }, location: { kind: 'jsonl', path: logPath }, revision: physical };
  const key = JSON.stringify(['a', logPath, physical]);
  const proving = { keyFor: () => key, childClosureOf: () => [] };
  const persistence = { stat: async () => record };
  // The refusal must name the enumerated path — a refusal about another
  // file is never persisted under this row's key.
  const refusal = Object.assign(new Error('unsupported format'), {
    name: 'SessionFormatUnsupportedError',
    location: { kind: 'jsonl', path: logPath },
  });
  let computes = 0;
  const first = new SessionCatalog({ cacheFile: file, persistence, logIndex: proving });
  await assert.rejects(first.read('a', record, async () => {
    computes += 1;
    throw refusal;
  }), /unsupported format/);
  await first.flush();
  const second = new SessionCatalog({ cacheFile: file, persistence, logIndex: proving });
  await assert.rejects(second.read('a', record, async () => {
    computes += 1;
    throw new Error('should not be reached');
  }), /unsupported format/);
  assert.equal(computes, 1, 'the allowed refusal is served from the negative cache');

  // A different error name is never negative-cached.
  const other = { ...record, header: { id: 'b' } };
  const otherKey = JSON.stringify(['b', logPath, physical]);
  const provingOther = { keyFor: () => otherKey, childClosureOf: () => [] };
  let otherComputes = 0;
  const third = new SessionCatalog({ cacheFile: file, persistence, logIndex: provingOther });
  await assert.rejects(third.read('b', other, async () => {
    otherComputes += 1;
    throw Object.assign(new Error('transient'), { name: 'IOError' });
  }), /transient/);
  await third.flush();
  const fourth = new SessionCatalog({ cacheFile: file, persistence, logIndex: provingOther });
  await assert.rejects(fourth.read('b', other, async () => {
    otherComputes += 1;
    throw Object.assign(new Error('transient again'), { name: 'IOError' });
  }), /transient again/);
  assert.equal(otherComputes, 2, 'only the explicitly allowed name is cached');

  // A refusal written under a different format generation is expired.
  const unreadableFile = file.replace(/\.json$/, '-unreadable.json');
  await writeFile(unreadableFile, JSON.stringify([[key, {
    name: 'SessionFormatUnsupportedError', message: 'old format', formatVersion: 1,
  }]]));
  let revalidated = 0;
  const fifth = new SessionCatalog({ cacheFile: file, persistence, logIndex: proving });
  await assert.rejects(fifth.read('a', record, async () => {
    revalidated += 1;
    throw refusal;
  }), /unsupported format/);
  assert.equal(revalidated, 1, 'a migration version change invalidates the refusal');
});

test('an unbound deterministic refusal is never persisted', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'dsh-build-resume-unbound-refusal-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const file = join(dir, 'resume-summary-v3.json');
  const logPath = join(dir, 'session.v3.jsonl');
  await writeFile(logPath, '{}\n');
  const physical = fileRevision(await stat(logPath, { bigint: true }));
  const record = { header: { id: 'a' }, location: { kind: 'jsonl', path: logPath }, revision: physical };
  const proving = { keyFor: () => JSON.stringify(['a', logPath, physical]), childClosureOf: () => [] };
  const unreadableFile = file.replace(/\.json$/, '-unreadable.json');
  const persistence = { stat: async () => record };

  // Variant 1: the refusal read a DIFFERENT file (a v4 generation replacing
  // the enumerated v3). Its location cannot name the enumerated row.
  const foreign = Object.assign(new Error('unsupported format'), {
    name: 'SessionFormatUnsupportedError',
    location: { kind: 'jsonl', path: join(dir, 'session.v4.jsonl') },
  });
  const first = new SessionCatalog({ cacheFile: file, persistence, logIndex: proving });
  await assert.rejects(first.read('a', record, async () => { throw foreign; }), /unsupported format/);
  await first.flush();
  assert.deepEqual(JSON.parse(await readFile(unreadableFile, 'utf8').catch(() => '[]')), [],
    'a refusal about another file never enters the negative table');

  // Variant 2: the enumerated generation was rewritten mid-read: one O(1)
  // stat no longer proves it at the enumerated revision, so the refusal is
  // unbound and stays this-frame only.
  await writeFile(logPath, '{}\n{}\n');
  const second = new SessionCatalog({ cacheFile: file, persistence, logIndex: proving });
  await assert.rejects(second.read('a', record, async () => {
    throw Object.assign(new Error('unsupported format'), {
      name: 'SessionFormatUnsupportedError',
      location: { kind: 'jsonl', path: logPath },
    });
  }), /unsupported format/);
  await second.flush();
  assert.deepEqual(JSON.parse(await readFile(unreadableFile, 'utf8').catch(() => '[]')), [],
    'a refusal under a rewritten generation never enters the negative table');

  // The next open recomputes instead of re-raising a refusal written by a
  // different generation (the poisoning probe).
  let computes = 0;
  const fresh = new SessionCatalog({ cacheFile: file, persistence, logIndex: proving });
  assert.deepEqual(await fresh.read('a', record, async () => {
    computes += 1;
    return { blank: false, activitySeq: 2, hasShell: false, title: 'A readable' };
  }), { blank: false, activitySeq: 2, hasShell: false, title: 'A readable' });
  assert.equal(computes, 1, 'the poisoned negative table was never consulted');
});

test('a generation swap across the read window leaves the read unbound', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'dsh-build-resume-swap-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const handle = {
    id: SessionId('session-a'),
    header: buildSessionHeader(SessionId('session-a')),
    inheritedEventCount: 0,
    read: async () => ({ eventState: 'detached', events: [] }),
    close: async () => {},
  };
  const record = { header: { id: 'session-a' }, location: { kind: 'jsonl', path: '/fixture/a' }, revision: 'rev-A' };
  // Each stat call consumes the next identity in the sequence; the last one
  // repeats. This drives the before/after observation pair deterministically.
  const makeCtx = (identities: readonly { path: string; revision: string }[]): Context => {
    let calls = 0;
    const persistence = {
      stat: async () => {
        const identity = identities[Math.min(calls, identities.length - 1)]!;
        calls += 1;
        return { header: { id: 'session-a' }, revision: identity.revision, location: { kind: 'jsonl', path: identity.path } };
      },
      open: async () => handle,
    };
    return { get: (name: string) => (name === 'sessionPersistence' ? persistence : undefined) } as unknown as Context;
  };

  // Pre-stat proves rev-A; the read runs; the post-stat proves rev-B on the
  // same path — the bytes read are not the enumerated bytes, so the read is
  // unbound and serves this frame only.
  const swappedCtx = makeCtx([{ path: '/fixture/a', revision: 'rev-A' }, { path: '/fixture/a', revision: 'rev-B' }]);
  const swapped = await readPickerLog(swappedCtx, 'session-a', record);
  assert.equal(swapped.revision, undefined, 'a generation swap across the read window leaves the read unbound');
  assert.deepEqual(swapped.events, [], 'the frame still serves what the read returned');

  // A path swap across the read window is equally unbound.
  const movedCtx = makeCtx([{ path: '/fixture/a', revision: 'rev-A' }, { path: '/fixture/a-v4', revision: 'rev-A' }]);
  assert.equal((await readPickerLog(movedCtx, 'session-a', record)).revision, undefined,
    'a path swap across the read window leaves the read unbound');

  // The control: both stats prove the same identity → the revision is trusted.
  const stableCtx = makeCtx([{ path: '/fixture/a', revision: 'rev-A' }, { path: '/fixture/a', revision: 'rev-A' }]);
  assert.equal((await readPickerLog(stableCtx, 'session-a', record)).revision, 'rev-A',
    'an unchanged identity across the read window is trusted');
});

test('a missing, stale or failed metadata projection never becomes a draft and observations are released', async t => {
  for (const verdict of ['missing', 'stale', 'failed', 'throws', 'invalid', 'read-error', 'cancel', 'missing-inbox'] as const) {
    const ctx = new Context();
    t.after(() => ctx.fiber.dispose());
    const controller = new AbortController();
    let disposed = 0;
    ctx.provide('sessionQuery', {
      observeSession: async (_id: string, options: { projectionMode: string; signal: AbortSignal }) => {
        assert.equal(options.projectionMode, 'none');
        assert.equal(options.signal, controller.signal);
        return {
          data: { inheritedEventCount: 0, readEvents: async () => {
            if (verdict === 'read-error') throw new Error('offline');
            if (verdict === 'cancel') controller.abort();
            controller.signal.throwIfAborted();
            return [];
          } },
          [Symbol.dispose]() { disposed++; },
        };
      },
    });
    const selected: string[][] = [];
    ctx.provide('sessionProjections', {
      getProjections: (_data: unknown, keys: string[]) => {
        selected.push(keys);
        if (verdict === 'throws') throw new Error('projection failed');
        return {
          asOfSeq: 1,
          values: { sessionListMetadata: { blank: verdict === 'invalid' ? 'yes' : true } },
          meta: { sessionListMetadata: { seq: verdict === 'stale' ? 0 : 1, registered: verdict !== 'missing', error: verdict === 'failed' } },
        };
      },
    });
    const read = readPickerLog(ctx, 'session-a', { header: { id: 'session-a' } }, controller.signal);
    if (verdict === 'read-error' || verdict === 'cancel') await assert.rejects(read);
    else if (verdict === 'missing-inbox') {
      const log = await read;
      assert.equal(log.blank, true);
      assert.equal(log.inputClear, undefined);
      assert.deepEqual(selected, [['sessionListMetadata'], ['inbox']]);
    } else {
      assert.equal((await read).blank, undefined, verdict);
      assert.deepEqual(selected, [['sessionListMetadata']]);
    }
    assert.equal(disposed, 1, verdict);
  }
});
