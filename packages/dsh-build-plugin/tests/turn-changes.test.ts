import { PresentationProjector } from '../src/projection.js';
import test from 'node:test';
import assert from 'node:assert/strict';
import { Context } from '@deepseek-ai/cordis';
import type { SessionEvent } from '@deepseek-ai/dsh-session';
import type { WorkspaceChanges, WorkspaceFileDiff } from '@deepseek-ai/dsh-workspace-changes';
import { testSession } from './helpers/session.js';
import { changePreview, installTurnChanges, turnChanges } from '../src/runtime/turn-changes.js';

test('only an expanded file reads the original comparison, without changing official totals', async t => {
  const ctx = new Context();
  t.after(() => ctx.fiber.dispose());
  const session = await testSession(ctx, 'changes');
  const files = ['.env', 'a:b', 'a\\b', 'file\u202e.txt', 'bin'].map(path => ({
    path, display: path, added: 2, deleted: 0, ...(path === 'bin' ? { binary: true as const } : {}),
  }));
  const reads: { index: number; signal: AbortSignal; finish: (diff: WorkspaceFileDiff) => void }[] = [];
  const service: WorkspaceChanges = {
    summary: () => ({ turn: 1, cwd: '/repo', files, total: 99, added: 200, deleted: 60 }),
    diff: (_, __, index, signal) => new Promise(finish => reads.push({ index, signal, finish })),
  };
  ctx.provide('workspaceChanges', service);
  installTurnChanges(ctx);
  const marker = session.append('workspace/changes', { turn: 1 });
  const original = turnChanges(session, [marker], 1, []);
  ctx.emit('session/event', session, marker);
  const changes = turnChanges(session, [marker], 1, [{ path: '/repo/a:b' }]);
  assert.ok(changes);
  assert.equal(changes.token, original?.token);
  assert.deepEqual([changes.total, changes.added, changes.deleted], [99, 200, 60]);
  assert.deepEqual(changes.files.map(f => f.display), ['.env', 'a:b', 'a\\b', 'file�.txt', 'bin']);
  assert.equal(changes.files[1]?.presented, true);
  assert.equal(changes.files[0]?.previewable, false);
  assert.equal(changes.files[4]?.previewable, false);
  assert.equal(reads.length, 0);
  const results: string[][] = [];
  const request = (requestId: string, index: number, scope: 'open' | 'cancel' = 'open') =>
    changePreview(session, {
      type: 'change-preview', requestId, scope,
      values: { token: changes.token, seq: marker.seq, turn: 1, index },
    }, lines => results.push(lines));
  const first = request('a', 1);
  await request('a', 1, 'cancel');
  const second = request('b', 1);
  assert.deepEqual(reads.map(r => r.index), [1, 1]);
  assert.equal(reads[0]?.signal.aborted, true);
  const diff: WorkspaceFileDiff = {
    kind: 'text', path: 'a:b', display: 'a:b', coarse: false, before: true, after: true,
    hunks: [{ oldStart: 3, newStart: 4, oldLines: 1, newLines: 2, lines: [' a', '+b\u009b\u202e'] }],
  };
  reads[1]?.finish(diff);
  await second;
  reads[0]?.finish(diff);
  await first;
  assert.deepEqual(results, [['M  @@ -3,1 +4,2 @@', ' a', '+b��']]);
  const secret = request('secret', 1);
  reads[2]?.finish({ ...diff, hunks: [{ oldStart: 1, oldLines: 0, newStart: 1, newLines: 1, lines: ['+SECRET_TOKEN=private'] }] });
  await secret;
  assert.deepEqual(results.pop(), []);
  const other = await testSession(ctx, 'other');
  const otherMarker = other.append('workspace/changes', { turn: 1 });
  await changePreview(other, {
    type: 'change-preview', scope: 'open', requestId: 'stale',
    values: { token: changes.token, seq: otherMarker.seq, turn: 1, index: 1 },
  }, lines => results.push(lines));
  assert.equal(reads.length, 3);
  const last = request('c', 1);
  ctx.emit('session/disposed', session);
  assert.equal(turnChanges(session, [marker], 1, []), undefined);
  assert.equal(reads[3]?.signal.aborted, true);
  reads[3]?.finish(diff);
  await last;
  assert.equal(results.length, 1);
});

test('a late workspace record stays with the aborted turn across the next start and replay', async t => {
  const ctx = new Context();
  t.after(() => ctx.fiber.dispose());
  const session = await testSession(ctx, 'late');
  ctx.provide('workspaceChanges', {
    summary: (_, seq) => ({ turn: seq === late.seq ? 1 : 2, cwd: '/repo', files: [], total: 1, added: 1, deleted: 0 }),
    diff: async () => assert.fail('no preview requested'),
  });
  installTurnChanges(ctx);
  const first = session.append('turn/start', { turn: 1 });
  const end = session.append('turn/end', { turn: 1, reason: { kind: 'aborted', reason: { kind: 'user' } } });
  const second = session.append('turn/start', { turn: 2 });
  const early = session.append('workspace/changes', { turn: 2 });
  const late = session.append('workspace/changes', { turn: 1 });
  const done = session.append('turn/end', { turn: 2, reason: { kind: 'completed' } });
  const events = [first, end, second, early, late, done];
  const live = new PresentationProjector(session.id, session);
  const frames = events.map(event => live.project(event));
  assert.deepEqual(frames, new PresentationProjector(session.id, session).fold(events));
  assert.deepEqual(frames.filter(frame => frame.payload && typeof frame.payload === 'object'
    && 'changes' in frame.payload).map(frame => frame.seq), [late.seq, done.seq]);
  assert.equal(frames[4]?.display, undefined);
  const duplicate = live.project(late);
  assert.deepEqual(duplicate.payload, { turn: 1 });
  assert.partialDeepStrictEqual(frames[4]?.payload, { targetSeq: end.seq, changes: { turn: 1, seq: late.seq } });
  assert.partialDeepStrictEqual(frames[5]?.payload, { changes: { turn: 2, seq: early.seq } });
});

test('live and replay keep intervening text and fold only the same turn’s latest deliveries', () => {
  const files = [{ path: '/a', description: 'final' }, { path: '/b' }];
  const events = [
    ['turn/start', { turn: 1 }],
    ['deliverables/presented', { turn: 1, files: [{ path: '/a', description: 'draft' }] }],
    ['assistant/message', { content: 'between' }],
    ['deliverables/presented', { turn: 1, files }],
    ['turn/end', { turn: 1, reason: { kind: 'completed' } }],
    ['turn/start', { turn: 2 }],
    ['deliverables/presented', { turn: 2, files: [{ path: '/a' }] }],
    ['turn/end', { turn: 2, reason: { kind: 'completed' } }],
  ].map(([type, data], seq) => ({ type, data, seq, time: seq })) as unknown as SessionEvent[];
  const live = new PresentationProjector('present');
  const frames = events.map(event => live.project(event));
  assert.deepEqual(frames, new PresentationProjector('present').fold(events));
  assert.partialDeepStrictEqual(frames[2], { seq: 2, kind: 'assistant_message', payload: { content: 'between' } });
  const deliveries = frames.flatMap(({ seq, payload }) =>
    payload && typeof payload === 'object' && 'deliverables' in payload ? [[seq, payload.deliverables]] : []);
  assert.deepEqual(deliveries, [[4, files], [7, [{ path: '/a' }]]]);
});

test('Delivered reuses only its own turn capture through a symlink and missing parents', async t => {
  const { mkdtemp, symlink, rm } = await import('node:fs/promises');
  const { tmpdir } = await import('node:os');
  const cwd = await mkdtemp(tmpdir() + '/delivery-');
  t.after(() => rm(cwd, { recursive: true }));
  await symlink(cwd, cwd + '/alias');
  const ctx = new Context();
  t.after(() => ctx.fiber.dispose());
  const session = await testSession(ctx, 'deliveries');
  const path = 'deleted/file';
  const file = { path, display: path, added: 8, deleted: 0 };
  const turns = new Map<number, number>();
  ctx.provide('workspaceChanges', {
    summary: (_, seq) => ({ turn: turns.get(seq)!, cwd, total: 3, added: 8, deleted: 0,
      files: [{ ...file, path: 'bin', binary: true }, file, { ...file, path: 'large', oversized: true }] }),
    diff: async (_, seq, index) => ({
      kind: 'text', path, display: path, coarse: false, before: false, after: true,
      hunks: [{ oldStart: 0, newStart: 1, oldLines: 0, newLines: 8, lines: Array(8).fill('+' + turns.get(seq) + '/' + index) }],
    }),
  });
  installTurnChanges(ctx);
  for (const turn of [1, 2]) turns.set(session.append('workspace/changes', { turn }).seq, turn);
  const replies: string[][] = [];
  const request = (turn: number, path: string) => changePreview(session, {
    type: 'change-preview', scope: 'open', requestId: 'delivery', values: { turn, path },
  }, lines => replies.push(lines), async () => ['git']);
  await request(2, path);
  await request(1, cwd + '/alias/' + path);
  await request(3, path);
  await request(1, 'other');
  await request(1, 'bin');
  await request(1, 'large');
  assert.deepEqual(replies, [2, 1].map(turn => ['A  @@ -0,0 +1,8 @@', ...Array(8).fill('+' + turn + '/1')])
    .concat([['git'], ['git'], [], []]));
});

test('Delivered previews the latest capture of the same file in one turn', async t => {
  const ctx = new Context();
  t.after(() => ctx.fiber.dispose());
  const session = await testSession(ctx, 'recaptures');
  const path = 'a.txt';
  let latest: number;
  let unrelated: number;
  ctx.provide('workspaceChanges', {
    summary: (_, seq) => {
      const name = seq === unrelated ? 'b.txt' : path;
      return { turn: 1, cwd: process.cwd(), total: 1, added: 1, deleted: 0,
        files: [{ path: name, display: name, added: 1, deleted: 0 }] };
    },
    diff: async (_: string, seq: number) => ({
      kind: 'text', path, display: path, coarse: false, before: false, after: true,
      hunks: [{ oldStart: 0, newStart: 1, oldLines: 0, newLines: 1, lines: [seq === latest ? '+new' : '+old'] }],
    }),
  });
  installTurnChanges(ctx);
  session.append('workspace/changes', { turn: 1 });
  latest = session.append('workspace/changes', { turn: 1 }).seq;
  unrelated = session.append('workspace/changes', { turn: 1 }).seq;
  const replies: string[][] = [];
  await changePreview(session, {
    type: 'change-preview', scope: 'open', requestId: 'delivery', values: { turn: 1, path },
  }, lines => replies.push(lines));
  assert.deepEqual(replies, [['A  @@ -0,0 +1,1 @@', '+new']]);
});
