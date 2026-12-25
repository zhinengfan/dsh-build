import assert from 'node:assert/strict';
import { mkdir, mkdtemp, readFile, rm, stat, symlink, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import type { Dirent } from 'node:fs';
import {
  ResumeCorpusCache,
  ResumeLogIndexView,
  decodeSegment,
  fileRevision,
  parseGenerationName,
  scanResumeLogIndex,
  type ScanFs,
} from '../src/runtime/resume-log-index.js';

/** Create one session directory with the given generation file names. */
async function session(root: string, project: string, id: string, files: readonly string[]): Promise<string> {
  const dir = join(root, project, id);
  await mkdir(dir, { recursive: true });
  for (const name of files) await writeFile(join(dir, name), 'good');
  return dir;
}

async function corpus(): Promise<{ root: string; cleanup: () => Promise<void> }> {
  const root = await mkdtemp(join(tmpdir(), 'dsh-resume-index-'));
  return { root, cleanup: () => rm(root, { recursive: true, force: true }) };
}


interface FakeEntry { name: string; directory: boolean }
interface FakeStore {
  dirs: Map<string, FakeEntry[]>;
  /** Directories whose `readdir` rejects. */
  unreadable: Set<string>;
  /** Directories whose revision moves between two stats. */
  unstable: Set<string>;
  stats: Map<string, number>;
}

function newFakeStore(): FakeStore {
  return { dirs: new Map(), unreadable: new Set(), unstable: new Set(), stats: new Map() };
}

function addEntries(store: FakeStore, dir: string, entries: readonly FakeEntry[]): void {
  const list = store.dirs.get(dir) ?? [];
  for (const entry of entries) {
    if (!list.some((known) => known.name === entry.name && known.directory === entry.directory)) {
      list.push(entry);
    }
  }
  store.dirs.set(dir, list);
}

function fakeFs(store: FakeStore): ScanFs {
  const identity = (path: string): bigint => {
    const known = store.stats.get(path);
    if (known !== undefined) {
      if (store.unstable.has(path)) {
        const bumped = known + 1;
        store.stats.set(path, bumped);
        return BigInt(bumped);
      }
      return BigInt(known);
    }
    const next = store.stats.size + 1;
    store.stats.set(path, next);
    return BigInt(next);
  };
  return {
    readdir: async (path: string) => {
      if (store.unreadable.has(path)) throw new Error(`unreadable ${path}`);
      const entries = store.dirs.get(path);
      if (entries === undefined) throw new Error(`ENOENT ${path}`);
      return entries.map((entry) => ({
        name: entry.name,
        isDirectory: () => entry.directory,
        isFile: () => !entry.directory,
      })) as unknown as Dirent[];
    },
    stat: async (path: string) => ({
      dev: 1n, ino: identity(path), size: 1n, mtimeNs: 1n, ctimeNs: 1n,
    }),
  };
}

function fakeSession(store: FakeStore, root: string, project: string, id: string, files: readonly string[]): void {
  const projectDir = `${root}/${project}`;
  const sessionDir = `${projectDir}/${id}`;
  addEntries(store, root, [{ name: project, directory: true }]);
  addEntries(store, projectDir, [{ name: id, directory: true }]);
  addEntries(store, sessionDir, files.map((name) => ({ name, directory: false })));
}


test('canonical generation names follow the host grammar', () => {
  assert.equal(parseGenerationName('session.jsonl.zstd', 'zstd'), 0);
  assert.equal(parseGenerationName('session.v4.jsonl.zstd', 'zstd'), 4);
  assert.equal(parseGenerationName('session.v12.jsonl.zstd', 'zstd'), 12);
  for (const rejected of [
    'session.v0.jsonl.zstd',
    'session.v04.jsonl.zstd',
    'session.V4.jsonl.zstd',
    'session.v4.jsonl',
    'session.jsonl',
    'session.v4.jsonl.tmp',
  ]) {
    assert.equal(parseGenerationName(rejected, 'zstd'), undefined, rejected);
  }
  assert.equal(parseGenerationName('session.jsonl', 'none'), 0);
  assert.equal(parseGenerationName('session.v3.jsonl', 'none'), 3);
  assert.equal(parseGenerationName('session.v3.jsonl.zstd', 'none'), undefined);
});

test('session directory names decode back to the identity; malformed escapes are rejected', () => {
  assert.equal(decodeSegment('session-1'), 'session-1');
  assert.equal(decodeSegment('a~002Fb'), 'a/b');
  assert.equal(decodeSegment('~002E~002E'), '..');
  assert.equal(decodeSegment('a~00ZZ'), undefined);
  assert.equal(decodeSegment(''), undefined);
});


test('a healthy corpus proves exactly one generation per id and picks the highest version', async (t) => {
  const { root, cleanup } = await corpus();
  t.after(cleanup);
  await session(root, '--proj--', 'older', ['session.v3.jsonl.zstd']);
  const dir = await session(root, '--proj--', 'newer', ['session.v3.jsonl.zstd', 'session.v4.jsonl.zstd']);
  const view = await ResumeLogIndexView.open(root, 'zstd');
  const older = view.verdictOf('older');
  assert.equal(older.kind, 'historical', 'a v3 generation is historical');
  const newer = view.verdictOf('newer');
  assert.equal(newer.kind, 'current');
  assert.equal(newer.path, join(dir, 'session.v4.jsonl.zstd'), 'the highest canonical version is selected');
});

test('the other physical encoding, a legacy flat artifact and an unreadable directory are unprovable', async (t) => {
  const { root, cleanup } = await corpus();
  t.after(cleanup);
  await session(root, '--proj--', 'mixed', ['session.v4.jsonl.zstd', 'session.v4.jsonl']);
  await session(root, '--proj--', 'legacy', ['session.v4.jsonl.zstd']);
  // A retired flat-file artifact beside the session directories.
  await writeFile(join(root, '--proj--', 'legacy.jsonl.zstd'), '');
  const view = await ResumeLogIndexView.open(root, 'zstd');
  assert.deepEqual(view.verdictOf('mixed'), { kind: 'unprovable', reason: 'encoding' });
  assert.deepEqual(view.verdictOf('legacy'), { kind: 'unprovable', reason: 'legacy-layout' });
  assert.deepEqual(view.verdictOf('unknown'), { kind: 'unprovable', reason: 'absent' });
});

test('a duplicate id in two project directories stays unprovable instead of reusing a summary', async (t) => {
  const { root, cleanup } = await corpus();
  t.after(cleanup);
  await session(root, '--a--', 'dup', ['session.v4.jsonl.zstd']);
  await session(root, '--b--', 'dup', ['session.v4.jsonl.zstd']);
  const view = await ResumeLogIndexView.open(root, 'zstd');
  assert.deepEqual(view.verdictOf('dup'), { kind: 'unprovable', reason: 'duplicate' });
  assert.equal(view.keyFor({
    header: { id: 'dup' },
    location: { kind: 'jsonl', path: join(root, '--a--', 'dup', 'session.v4.jsonl.zstd') },
    revision: '1:2:3:4:5',
  }), undefined);
});

test('an unlistable root proves nothing, so every row falls back to the host', async () => {
  const view = await ResumeLogIndexView.open('/definitely/not/a/session/root', 'zstd');
  assert.deepEqual(view.verdictOf('anything'), { kind: 'unprovable', reason: 'absent' });
  assert.equal(view.keyFor({
    header: { id: 'anything' },
    location: { kind: 'jsonl', path: '/tmp/x' },
    revision: '1',
  }), undefined);
});

test('a current row keys on its own file revision; a stale enumeration revision does not match', async (t) => {
  const { root, cleanup } = await corpus();
  t.after(cleanup);
  const dir = await session(root, '--proj--', 'live', ['session.v4.jsonl.zstd']);
  const view = await ResumeLogIndexView.open(root, 'zstd');
  const path = join(dir, 'session.v4.jsonl.zstd');
  const verdict = view.verdictOf('live');
  assert.equal(verdict.kind, 'current');
  const record = { header: { id: 'live' }, location: { kind: 'jsonl', path }, revision: verdict.kind === 'current' ? verdict.revision : '' };
  assert.ok(view.keyFor(record), 'the current revision proves the row');
  assert.equal(view.keyFor({ ...record, revision: 'stale:revision' }), undefined);
  assert.equal(view.keyFor({ ...record, location: { kind: 'jsonl', path: '/tmp/elsewhere' } }), undefined);
  assert.equal(view.keyFor({ header: { id: 'live' }, location: { kind: 'memory' }, revision: verdict.kind === 'current' ? verdict.revision : '' }), undefined);
});

test('an unreadable generation file is unprovable', async (t) => {
  const { root, cleanup } = await corpus();
  t.after(cleanup);
  // A canonical generation that cannot be stat'ed: a dangling symlink.
  const dir = join(root, '--a--', 'broken');
  await mkdir(dir, { recursive: true });
  await symlink(join(root, 'missing-target'), join(dir, 'session.v4.jsonl.zstd'));
  const view = await ResumeLogIndexView.open(root, 'zstd');
  assert.deepEqual(view.verdictOf('broken'), { kind: 'unprovable', reason: 'unreadable' });
});


test('a rewritten generation re-enumerates and re-lists on the next open', async (t) => {
  const { root, cleanup } = await corpus();
  t.after(cleanup);
  const dir = await session(root, '--a--', 'one', ['session.v4.jsonl.zstd']);
  await session(root, '--a--', 'two', ['session.v4.jsonl.zstd']);
  ResumeCorpusCache.reset();
  let listCalls = 0;
  const list = async () => {
    listCalls += 1;
    const data = await scanResumeLogIndex(root, 'zstd');
    return [...data.verdicts].flatMap(([id, verdict]) => verdict.kind === 'unprovable' ? [] : [{
      header: { id },
      location: { kind: 'jsonl', path: verdict.path },
      revision: verdict.revision,
    }]);
  };
  const first = await ResumeCorpusCache.open(root, 'zstd', list);
  assert.equal(first.reused, false);
  assert.equal(listCalls, 1);

  // Nothing moved: the proven inventory authorizes the SAME records.
  const second = await ResumeCorpusCache.open(root, 'zstd', list);
  assert.equal(second.reused, true);
  assert.equal(listCalls, 1, 'a proven-unchanged corpus never re-lists');
  assert.deepEqual(second.records, first.records);

  // One generation rewritten: the inventory moved, so the host is re-listed
  // and the row is proved under its new revision.
  await writeFile(join(dir, 'session.v4.jsonl.zstd'), 'rewritten');
  const third = await ResumeCorpusCache.open(root, 'zstd', list);
  assert.equal(third.reused, false, 'a moved corpus re-enumerates and re-lists');
  assert.equal(listCalls, 2);
  assert.equal(third.index.verdictOf('one').kind, 'current', 'the rewritten row is proved under its new revision');
  const refreshed = third.records.find((record) => record.header?.id === 'one');
  assert.ok(refreshed?.revision, 'the re-listed row carries the new revision');
  assert.notEqual(refreshed.revision, first.records.find((record) => record.header?.id === 'one')?.revision);
  assert.equal(refreshed.location?.path, join(dir, 'session.v4.jsonl.zstd'));

  // A NEW session directory changes membership: the snapshot is rebuilt.
  await session(root, '--a--', 'three', ['session.v4.jsonl.zstd']);
  const fourth = await ResumeCorpusCache.open(root, 'zstd', list);
  assert.equal(fourth.reused, false);
  assert.equal(listCalls, 3, 'a membership change re-lists');
  assert.ok(fourth.records.some((record) => record.header?.id === 'three'));
  ResumeCorpusCache.reset();
});

test('a repaired bad header reappears in the re-enumerated listing', async (t) => {
  const { root, cleanup } = await corpus();
  t.after(cleanup);
  const dir = join(root, '--a--', 'repair');
  await mkdir(dir, { recursive: true });
  const path = join(dir, 'session.v4.jsonl.zstd');
  await writeFile(path, '');
  ResumeCorpusCache.reset();
  let listCalls = 0;
  // A real host listing skips a file whose header cannot be read. Simulate the
  // header by the file's content: empty means damaged.
  const list = async () => {
    listCalls += 1;
    const data = await scanResumeLogIndex(root, 'zstd');
    const out = [];
    for (const [id, verdict] of data.verdicts) {
      if (verdict.kind === 'unprovable') continue;
      const content = await readFile(verdict.path, 'utf8').catch(() => '');
      if (content.length === 0) continue;
      out.push({ header: { id }, location: { kind: 'jsonl', path: verdict.path }, revision: verdict.revision });
    }
    return out;
  };
  const first = await ResumeCorpusCache.open(root, 'zstd', list);
  assert.equal(first.records.length, 0, 'the damaged row is absent from the host listing');
  assert.ok(first.index.verdictOf('repair').kind === 'current', 'the physical scan still sees the file');

  await writeFile(path, 'repaired header');
  const second = await ResumeCorpusCache.open(root, 'zstd', list);
  assert.equal(listCalls, 2);
  assert.deepEqual(second.records.map((record) => record.header?.id), ['repair'], 'the repaired row reappears');
});


/** One synthetic host listing row built from a scan. */
function listingRow(
  view: ResumeLogIndexView,
  id: string,
  lineage: { origin?: string; parentSession?: string } = {},
): { header: { id: string; origin?: string; parentSession?: string }; location: { kind: string; path: string }; revision: string } {
  const verdict = view.verdictOf(id);
  assert.notEqual(verdict.kind, 'unprovable', `${id} must be provable`);
  const provable = verdict as Exclude<typeof verdict, { kind: 'unprovable' }>;
  return {
    header: { id, ...lineage },
    location: { kind: 'jsonl', path: provable.path },
    revision: provable.kind === 'historical' ? `${provable.revision}:${'a'.repeat(64)}` : provable.revision,
  };
}

/** Build a listing for a whole corpus, applying the given subagent lineage. */
function listingFor(
  view: ResumeLogIndexView,
  ids: readonly string[],
  lineage: Record<string, { origin?: string; parentSession?: string }> = {},
): ReturnType<typeof listingRow>[] {
  return ids.map((id) => listingRow(view, id, lineage[id]));
}

/** Scan + attach a host listing (the production fast path). */
async function attachedCorpus(
  root: string,
  lineage: Record<string, { origin?: string; parentSession?: string }> = {},
): Promise<{ data: Awaited<ReturnType<typeof scanResumeLogIndex>>; view: ResumeLogIndexView; ids: string[] }> {
  const data = await scanResumeLogIndex(root, 'zstd');
  const ids = [...data.verdicts].filter(([, verdict]) => verdict.kind !== 'unprovable').map(([id]) => id);
  const view = ResumeLogIndexView.adopt(data, root, 'zstd').attachRecords(listingFor(view0(root, data), ids, lineage));
  return { data, view, ids };
}

/** An unattached view over an already-scanned corpus (for `listingRow`). */
function view0(root: string, data: Awaited<ReturnType<typeof scanResumeLogIndex>>): ResumeLogIndexView {
  return ResumeLogIndexView.adopt(data, root, 'zstd');
}

test('a historical row keys on its own revision, the historical digest and its direct-child closure', async (t) => {
  const { root, cleanup } = await corpus();
  t.after(cleanup);
  await session(root, '--a--', 'parent', ['session.v3.jsonl.zstd']);
  await session(root, '--a--', 'child', ['session.v4.jsonl.zstd']);
  const { data, view } = await attachedCorpus(root, { child: { origin: 'subagent', parentSession: 'parent' } });
  const parentVerdict = view.verdictOf('parent');
  const childVerdict = view.verdictOf('child');
  assert.equal(parentVerdict.kind, 'historical');
  assert.equal(childVerdict.kind, 'current');
  if (parentVerdict.kind !== 'historical' || childVerdict.kind !== 'current') return;
  const record = listingRow(view, 'parent');
  const key = view.keyFor(record);
  assert.ok(key, 'a provable historical row gets a local key');
  const parsed = JSON.parse(key) as [string, string, string, string, unknown];
  assert.equal(parsed[0], 'parent');
  assert.equal(parsed[1], parentVerdict.path);
  assert.equal(parsed[2], parentVerdict.revision, 'the own physical revision is in the key');
  assert.equal(parsed[3], data.historicalDigest, 'the historical subset digest is in the key');
  assert.deepEqual(parsed[4], [['child', childVerdict.path, childVerdict.revision]]);

  // No attached host listing means no provable child closure.
  const bare = await ResumeLogIndexView.open(root, 'zstd');
  assert.equal(bare.keyFor(record), undefined);

  // The enumeration row's own physical revision must match the scan.
  assert.equal(view.keyFor({ ...record, revision: `1:2:3:4:5:${'a'.repeat(64)}` }), undefined);
  assert.equal(view.keyFor({ ...record, location: { kind: 'jsonl', path: '/elsewhere' } }), undefined);
  assert.equal(view.keyFor({ ...record, location: { kind: 'memory', path: parentVerdict.path } }), undefined);
});

test('a sibling historical rewrite moves the historical digest and every historical key', async (t) => {
  const { root, cleanup } = await corpus();
  t.after(cleanup);
  await session(root, '--a--', 'one', ['session.v3.jsonl.zstd']);
  const sibling = await session(root, '--a--', 'two', ['session.v3.jsonl.zstd']);
  const first = await attachedCorpus(root);
  const keyOne = first.view.keyFor(listingRow(first.view, 'one'));

  await writeFile(join(sibling, 'session.v3.jsonl.zstd'), 'rewritten sibling historical log');
  const second = await attachedCorpus(root);
  assert.notEqual(second.data.historicalDigest, first.data.historicalDigest, 'a sibling rewrite moves the digest');
  assert.notEqual(second.view.keyFor(listingRow(second.view, 'one')), keyOne, 'the sibling rewrite invalidates the key');
});

test('a superseded historical file rewrite also forces a rescan', async (t) => {
  const { root, cleanup } = await corpus();
  t.after(cleanup);
  const dir = await session(root, '--a--', 'upgraded', ['session.v3.jsonl.zstd', 'session.v4.jsonl.zstd']);
  const superseded = join(dir, 'session.v3.jsonl.zstd');
  ResumeCorpusCache.reset();
  let listCalls = 0;
  const list = async () => {
    listCalls += 1;
    const data = await scanResumeLogIndex(root, 'zstd');
    return [...data.verdicts].flatMap(([id, verdict]) => verdict.kind === 'unprovable' ? [] : [{
      header: { id },
      location: { kind: 'jsonl', path: verdict.path },
      revision: verdict.revision,
    }]);
  };
  await ResumeCorpusCache.open(root, 'zstd', list);
  assert.equal(listCalls, 1);
  await ResumeCorpusCache.open(root, 'zstd', list);
  assert.equal(listCalls, 1, 'the superseded v3 is part of the inventory');

  await writeFile(superseded, 'rewritten superseded generation');
  const moved = await ResumeCorpusCache.open(root, 'zstd', list);
  assert.equal(moved.reused, false, 'a superseded historical rewrite forces a rescan');
  assert.equal(listCalls, 2);
  ResumeCorpusCache.reset();
});

test('an unrelated v4 append keeps every historical key while moving the v4 key', async (t) => {
  const { root, cleanup } = await corpus();
  t.after(cleanup);
  await session(root, '--a--', 'history', ['session.v3.jsonl.zstd']);
  const live = await session(root, '--a--', 'live', ['session.v4.jsonl.zstd']);
  const first = await attachedCorpus(root);
  const historicalKey = first.view.keyFor(listingRow(first.view, 'history'));
  const liveKey = first.view.keyFor(listingRow(first.view, 'live'));

  await writeFile(join(live, 'session.v4.jsonl.zstd'), 'unrelated v4 append');
  const second = await attachedCorpus(root);
  assert.equal(second.data.historicalDigest, first.data.historicalDigest, 'a v4 append leaves the historical digest alone');
  assert.equal(second.view.keyFor(listingRow(second.view, 'history')), historicalKey, 'the unrelated v4 append keeps the historical key');
  assert.notEqual(second.view.keyFor(listingRow(second.view, 'live')), liveKey, 'the changed v4 row gets a new key');
});

test('a direct child upgraded to v4 invalidates only its parent; an unrelated historical row stays cached', async (t) => {
  const { root, cleanup } = await corpus();
  t.after(cleanup);
  await session(root, '--a--', 'parent', ['session.v3.jsonl.zstd']);
  await session(root, '--a--', 'other', ['session.v3.jsonl.zstd']);
  const child = await session(root, '--a--', 'child', ['session.v3.jsonl.zstd']);
  const lineage = { child: { origin: 'subagent', parentSession: 'parent' } };
  const first = await attachedCorpus(root, lineage);
  const parentKey = first.view.keyFor(listingRow(first.view, 'parent'));
  const otherKey = first.view.keyFor(listingRow(first.view, 'other'));

  // The host migration writes a v4 generation and keeps the v3 source bytes.
  await writeFile(join(child, 'session.v4.jsonl.zstd'), 'upgraded child generation');
  const upgraded = await attachedCorpus(root, lineage);
  assert.equal(upgraded.view.verdictOf('child').kind, 'current');
  assert.equal(upgraded.data.historicalDigest, first.data.historicalDigest, 'the superseded v3 child file keeps the digest stable');
  assert.notEqual(upgraded.view.keyFor(listingRow(upgraded.view, 'parent')), parentKey, 'the parent closure now names the v4 child');
  assert.equal(upgraded.view.keyFor(listingRow(upgraded.view, 'other')), otherKey, 'an unrelated historical row stays cached');

  // A later append to that v4 child moves only the parent's key.
  await writeFile(join(child, 'session.v4.jsonl.zstd'), 'upgraded child generation, appended');
  const appended = await attachedCorpus(root, lineage);
  assert.equal(appended.data.historicalDigest, first.data.historicalDigest);
  assert.notEqual(appended.view.keyFor(listingRow(appended.view, 'parent')), upgraded.view.keyFor(listingRow(upgraded.view, 'parent')));
  assert.equal(appended.view.keyFor(listingRow(appended.view, 'other')), otherKey);
});

test('a newly created v4 child invalidates only the historical parent it points at', async (t) => {
  const { root, cleanup } = await corpus();
  t.after(cleanup);
  await session(root, '--a--', 'parent', ['session.v3.jsonl.zstd']);
  await session(root, '--a--', 'other', ['session.v3.jsonl.zstd']);
  const first = await attachedCorpus(root);
  const parentKey = first.view.keyFor(listingRow(first.view, 'parent'));
  const otherKey = first.view.keyFor(listingRow(first.view, 'other'));

  await session(root, '--a--', 'new-child', ['session.v4.jsonl.zstd']);
  const lineage = { 'new-child': { origin: 'subagent', parentSession: 'parent' } };
  const second = await attachedCorpus(root, lineage);
  assert.equal(second.data.historicalDigest, first.data.historicalDigest, 'a new v4 child adds no historical file');
  assert.notEqual(second.view.keyFor(listingRow(second.view, 'parent')), parentKey);
  assert.equal(second.view.keyFor(listingRow(second.view, 'other')), otherKey, 'the unrelated parent stays cached');
});

test('an unprovable direct child defers the historical parent to the host', async () => {
  const store = newFakeStore();
  fakeSession(store, '/fake', 'p', 'parent', ['session.v3.jsonl.zstd']);
  fakeSession(store, '/fake', 'p', 'child', ['session.v4.jsonl.zstd', 'session.v4.jsonl']);
  const data = await scanResumeLogIndex('/fake', 'zstd', fakeFs(store));
  const parent = data.verdicts.get('parent');
  assert.equal(parent?.kind, 'historical');
  if (parent?.kind !== 'historical') return;
  const records = [
    { header: { id: 'parent' }, location: { kind: 'jsonl', path: parent.path }, revision: `${parent.revision}:${'a'.repeat(64)}` },
    { header: { id: 'child', origin: 'subagent', parentSession: 'parent' }, location: { kind: 'jsonl', path: '/fake/p/child/session.v4.jsonl.zstd' }, revision: '1:2:3:4:5' },
  ];
  assert.equal(data.verdicts.get('child')?.kind, 'unprovable');
  const view = ResumeLogIndexView.adopt(data, '/fake', 'zstd').attachRecords(records);
  assert.equal(view.keyFor(records[0]!), undefined);
});

test('the host composite token still binds a checkpoint for a historical row', async (t) => {
  const { root, cleanup } = await corpus();
  t.after(cleanup);
  const dir = await session(root, '--a--', 'history', ['session.v3.jsonl.zstd']);
  const path = join(dir, 'session.v3.jsonl.zstd');
  const base = fileRevision(await stat(path, { bigint: true }));
  ResumeCorpusCache.reset();
  const compositeA = `${base}:${'a'.repeat(64)}`;
  await ResumeCorpusCache.open(root, 'zstd', async () => [
    { header: { id: 'history' }, location: { kind: 'jsonl', path }, revision: compositeA },
  ]);
  const keyA = ResumeCorpusCache.provenKeyFor('history');
  assert.deepEqual(keyA === undefined ? undefined : JSON.parse(keyA), ['history', path, compositeA]);

  ResumeCorpusCache.reset();
  const compositeB = `${base}:${'b'.repeat(64)}`;
  await ResumeCorpusCache.open(root, 'zstd', async () => [
    { header: { id: 'history' }, location: { kind: 'jsonl', path }, revision: compositeB },
  ]);
  const keyB = ResumeCorpusCache.provenKeyFor('history');
  assert.deepEqual(keyB === undefined ? undefined : JSON.parse(keyB), ['history', path, compositeB]);
  assert.notEqual(keyA, keyB);
  ResumeCorpusCache.reset();
});


test('a case-insensitive id alias is unprovable in both spellings', async () => {
  const store = newFakeStore();
  fakeSession(store, '/fake', 'alpha', 'abc', ['session.v4.jsonl.zstd']);
  fakeSession(store, '/fake', 'beta', 'ABC', ['session.v4.jsonl.zstd']);
  const data = await scanResumeLogIndex('/fake', 'zstd', fakeFs(store));
  assert.deepEqual(data.verdicts.get('abc'), { kind: 'unprovable', reason: 'duplicate' });
  assert.deepEqual(data.verdicts.get('ABC'), { kind: 'unprovable', reason: 'duplicate' });
});

test('a damaged duplicate, mixed encodings and the retired flat layout stay unprovable', async () => {
  const store = newFakeStore();
  fakeSession(store, '/fake', 'one', 'dup', ['session.v4.jsonl.zstd']);
  fakeSession(store, '/fake', 'two', 'dup', ['session.v4.jsonl.zstd']);
  fakeSession(store, '/fake', 'three', 'mixed', ['session.v4.jsonl.zstd', 'session.v4.jsonl']);
  fakeSession(store, '/fake', 'four', 'legacy', ['session.v4.jsonl.zstd']);
  addEntries(store, '/fake/four', [{ name: 'legacy.jsonl.zstd', directory: false }]);
  const data = await scanResumeLogIndex('/fake', 'zstd', fakeFs(store));
  assert.deepEqual(data.verdicts.get('dup'), { kind: 'unprovable', reason: 'duplicate' });
  assert.deepEqual(data.verdicts.get('mixed'), { kind: 'unprovable', reason: 'encoding' });
  assert.deepEqual(data.verdicts.get('legacy'), { kind: 'unprovable', reason: 'legacy-layout' });
});

test('an unreadable project disables the cross-project uniqueness proof', async () => {
  const store = newFakeStore();
  fakeSession(store, '/fake', 'one', 'live', ['session.v4.jsonl.zstd']);
  addEntries(store, '/fake', [{ name: 'hidden', directory: true }]);
  store.unreadable.add('/fake/hidden');
  const data = await scanResumeLogIndex('/fake', 'zstd', fakeFs(store));
  assert.equal(data.complete, false);
  assert.deepEqual(data.verdicts.get('live'), { kind: 'unprovable', reason: 'unreadable' });
});

test('an unstable directory makes the scan incomplete', async () => {
  const store = newFakeStore();
  fakeSession(store, '/fake', 'one', 'live', ['session.v4.jsonl.zstd']);
  addEntries(store, '/fake', [{ name: 'moving', directory: true }]);
  addEntries(store, '/fake/moving', [{ name: 'late', directory: true }]);
  addEntries(store, '/fake/moving/late', [{ name: 'session.v4.jsonl.zstd', directory: false }]);
  store.unstable.add('/fake/moving');
  const data = await scanResumeLogIndex('/fake', 'zstd', fakeFs(store));
  assert.equal(data.complete, false);
  assert.deepEqual(data.verdicts.get('live'), { kind: 'unprovable', reason: 'unreadable' });
});


test('a selected generation whose stat fails blocks snapshot publication until repaired', async (t) => {
  const { root, cleanup } = await corpus();
  t.after(cleanup);
  await session(root, '--proj--', 'parent', ['session.v3.jsonl.zstd']);
  const childDir = join(root, '--proj--', 'child');
  await mkdir(childDir, { recursive: true });
  // The child's v4 file cannot be stat'ed (dangling symlink): its header is
  // unreadable too, so the host enumerates only the parent this round.
  const childFile = join(childDir, 'session.v4.jsonl.zstd');
  await symlink(join(root, 'missing-target'), childFile);
  ResumeCorpusCache.reset();

  // The host's enumeration for this round: the parent row only.
  const parentPath = join(root, '--proj--', 'parent', 'session.v3.jsonl.zstd');
  const parentRow = {
    header: { id: 'parent' },
    location: { kind: 'jsonl', path: parentPath },
    revision: `${fileRevision(await stat(parentPath, { bigint: true }))}:${'a'.repeat(64)}`,
  };
  let listCalls = 0;
  const list = async () => {
    listCalls += 1;
    return [parentRow];
  };

  const first = await ResumeCorpusCache.open(root, 'zstd', list);
  assert.equal(first.reused, false);
  assert.equal(first.index.snapshot().complete, false, 'the failed stat marks the round incomplete');
  assert.deepEqual(first.index.verdictOf('child'), { kind: 'unprovable', reason: 'unreadable' });
  assert.equal(first.index.keyFor(parentRow), undefined, 'an incomplete scan issues no reusable key');

  // Repair the child's file content, keeping the directory membership identical.
  await rm(childFile);
  await writeFile(childFile, 'repaired child');
  const second = await ResumeCorpusCache.open(root, 'zstd', list);
  assert.equal(second.reused, false, 'the incomplete scan was never stored — this open re-enumerates');
  assert.equal(listCalls, 2, 'the repaired round re-lists instead of retaining the partial rows');
  assert.equal(second.index.snapshot().complete, true);
  assert.equal(second.index.verdictOf('child').kind, 'current', 'the repaired child is proven again');
  assert.equal(second.index.verdictOf('parent').kind, 'historical');

  // Re-enumeration restores the fast path once the corpus proves stable.
  const third = await ResumeCorpusCache.open(root, 'zstd', list);
  assert.equal(third.reused, true, 'the proven snapshot is reused on the stable corpus');
  assert.equal(listCalls, 2);
  ResumeCorpusCache.reset();
});

test('an unreadable case-alias sibling denies the readable row a reusable key', async () => {
  const store = newFakeStore();
  fakeSession(store, '/fake', 'alpha', 'session-x', ['session.v4.jsonl.zstd']);
  fakeSession(store, '/fake', 'beta', 'SESSION-X', ['session.v4.jsonl.zstd']);
  store.unreadable.add('/fake/beta/SESSION-X');
  const data = await scanResumeLogIndex('/fake', 'zstd', fakeFs(store));
  assert.equal(data.complete, false, 'the unreadable alias directory marks the round incomplete');
  // The damaged alias still joins the folded comparison, so the readable
  // same-name sibling loses its reusable key (the 's counterexample:
  // only selected ids used to participate, and the sibling kept a key).
  assert.deepEqual(data.verdicts.get('SESSION-X'), { kind: 'unprovable', reason: 'duplicate' });
  assert.deepEqual(data.verdicts.get('session-x'), { kind: 'unprovable', reason: 'duplicate' });
  const view = ResumeLogIndexView.adopt(data, '/fake', 'zstd');
  assert.equal(view.keyFor({
    header: { id: 'session-x' },
    location: { kind: 'jsonl', path: '/fake/alpha/session-x/session.v4.jsonl.zstd' },
    revision: '1:2:3:4:5',
  }), undefined);
});
