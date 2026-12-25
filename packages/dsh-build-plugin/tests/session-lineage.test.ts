import assert from 'node:assert/strict';
import { test } from 'node:test';
import type { Context } from '@deepseek-ai/cordis';
import { resolveSessionLineage } from '../src/runtime/session-startup.js';

const titleEvent = (title: string) => ({ seq: 0, type: 'session/title', data: { title } });

function ctxWith(query: unknown, live?: unknown): Context {
  return {
    get: (name: string): unknown => {
      if (name === 'sessions') return { get: () => live };
      if (name === 'sessionQuery') return query;
      return undefined;
    },
  } as unknown as Context;
}

test('an untitled parent ends the lookup without a whole-log read', async () => {
  let reads = 0;
  const query = {
    readTitle: async () => ({ title: undefined }),
    readSession: async () => { reads += 1; return { events: [] }; },
  };
  assert.deepEqual(await resolveSessionLineage(ctxWith(query), 'parent'), { parentSession: 'parent' });
  assert.equal(reads, 0, 'a successful empty title never falls back to the full log');
});

test('a corrupt parent title lookup still binds the child', async () => {
  let reads = 0;
  const query = {
    readTitle: async () => { throw new Error('corrupt parent'); },
    readSession: async () => { reads += 1; return { events: [] }; },
  };
  assert.deepEqual(await resolveSessionLineage(ctxWith(query), 'parent'), { parentSession: 'parent' });
  assert.equal(reads, 0, 'a failed lightweight read is best effort, not a full read');
});

test('a live-snapshot failure still binds the child', async () => {
  const live = { snapshotEvents: () => { throw new Error('snapshot failed'); } };
  const query = { readTitle: async () => ({ title: 'never read' }) };
  assert.deepEqual(await resolveSessionLineage(ctxWith(query, live), 'parent'), { parentSession: 'parent' });
});

test('readSession is the fallback only when the host has no readTitle', async () => {
  let reads = 0;
  const query = {
    readSession: async () => { reads += 1; return { events: [titleEvent('parent title')], inheritedEventCount: 0 }; },
  };
  assert.deepEqual(
    await resolveSessionLineage(ctxWith(query), 'parent'),
    { parentSession: 'parent', parentTitle: 'parent title' },
  );
  assert.equal(reads, 1);
});

test('a live parent title is folded without any host read', async () => {
  let reads = 0;
  const live = { snapshotEvents: () => [titleEvent('live parent')] };
  const query = {
    readTitle: async () => { reads += 1; return { title: 'remote' }; },
    readSession: async () => { reads += 1; return { events: [] }; },
  };
  assert.deepEqual(
    await resolveSessionLineage(ctxWith(query, live), 'parent'),
    { parentSession: 'parent', parentTitle: 'live parent' },
  );
  assert.equal(reads, 0);
});
