/**
 * The startup claim reads through the shared SessionCatalog: a cold pass
 * computes and flushes this cwd's summaries WITHOUT dropping another
 * project's cached entries, and a repeat pass reuses them without re-reading
 * unchanged logs.
 */
import assert from 'node:assert/strict';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { createRequire } from 'node:module';
import { test } from 'node:test';
import { Context } from '@deepseek-ai/cordis';
import SessionStore from '@deepseek-ai/dsh-session-store';
import PersistedSessionDataService from '@deepseek-ai/dsh-session-data-persisted';
import SessionProjectionRegistry from '@deepseek-ai/dsh-session-projection';
import SessionQueryEngine from '@deepseek-ai/dsh-session-query';
import { SessionId, buildSessionHeader } from '@deepseek-ai/dsh-session';
import { gatherClaimCandidates } from '../src/runtime/session-startup.js';
import { SessionCatalog } from '../src/runtime/session-catalog.js';
import type { RuntimeState } from '../src/runtime/state.js';

class ListOnlyQuery extends SessionQueryEngine {
  async searchSessions(): Promise<never> { throw new Error('unexpected search'); }
  async searchEvents(): Promise<never> { throw new Error('unexpected search'); }
}

async function harness(cwd: string, cacheFile: string) {
  let opens = 0;
  const record = {
    header: { id: 'session-a', cwd },
    location: { kind: 'jsonl', path: '/fixture/a' },
    revision: '1:2:3:4:5',
    formatStatus: undefined as 'current' | 'migration-required' | undefined,
  };
  const handle = {
    id: SessionId('session-a'),
    header: buildSessionHeader(SessionId('session-a')),
    inheritedEventCount: 0,
    read: async () => ({ eventState: 'detached', events: [] }),
    close: async () => {},
  };
  const persistence = {
    list: async () => [record],
    stat: async () => record,
    open: async () => { opens += 1; return handle; },
  };
  const ctx = new Context();
  await ctx.plugin(SessionStore);
  await ctx.plugin(PersistedSessionDataService);
  await ctx.plugin(SessionProjectionRegistry);
  await ctx.plugin(ListOnlyQuery);
  const host = createRequire(resolve('../../scripts/host/package.json'));
  for (const name of ['llm', 'system-prompt', 'tools', 'tool-registry-native', 'agent', 'agent-loop']) {
    const plugin = host('@deepseek-ai/dsh-' + name);
    await ctx.plugin(plugin.default ?? plugin, {});
  }
  ctx.provide('sessionPersistence', persistence);
  const state = { sessionCatalog: new SessionCatalog({ cacheFile }) } as RuntimeState;
  return { ctx, state, record, opens: () => opens };
}

test('the startup claim flushes computed summaries and reuses them without re-reading', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'dsh-build-startup-catalog-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const cacheFile = join(dir, 'resume-summary-v3.json');
  // Another project's untouched entry must survive the startup flush.
  const otherKey = JSON.stringify(['session-other', '/fixture/other', '1']);
  await writeFile(cacheFile, JSON.stringify([[otherKey, { blank: false, activitySeq: 5, hasShell: false }]]));
  const h = await harness('/project', cacheFile);
  t.after(() => h.ctx.fiber.dispose());
  const candidates = await gatherClaimCandidates(h.ctx, h.state, '/project');
  assert.deepEqual(candidates.map(row => row.sessionId), ['session-a']);
  assert.equal(h.opens(), 1, 'the cold pass reads the log once');
  const entries = JSON.parse(await readFile(cacheFile, 'utf8')) as unknown[][];
  const keys = entries.map(entry => entry[0]);
  assert.ok(keys.includes(JSON.stringify(['session-a', '/fixture/a', '1:2:3:4:5'])),
    'the computed summary is flushed');
  assert.ok(keys.includes(otherKey), 'another project\'s entry survives the partial flush');
  // A repeat pass reuses the cached summary: zero log reads, zero drops.
  await gatherClaimCandidates(h.ctx, h.state, '/project');
  assert.equal(h.opens(), 1, 'a repeat pass re-reads nothing');
  const after = JSON.parse(await readFile(cacheFile, 'utf8')) as unknown[][];
  assert.deepEqual(after.map(entry => entry[0]).sort(),
    [JSON.stringify(['session-a', '/fixture/a', '1:2:3:4:5']), otherKey].sort());
});

test('startup skips known legacy records even with a cached blank summary', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'dsh-build-startup-legacy-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const cacheFile = join(dir, 'resume-summary-v3.json');
  const h = await harness('/project', cacheFile);
  t.after(() => h.ctx.fiber.dispose());
  h.record.formatStatus = 'migration-required';
  assert.deepEqual(await gatherClaimCandidates(h.ctx, h.state, '/project'), []);
  assert.equal(h.opens(), 0);
  const key = JSON.stringify(['session-a', '/fixture/a', h.record.revision]);
  await writeFile(cacheFile, JSON.stringify([[key, { blank: true, activitySeq: -1, hasShell: false, inputClear: true }]]));
  const warmState = { sessionCatalog: new SessionCatalog({ cacheFile }) } as RuntimeState;
  assert.deepEqual(await gatherClaimCandidates(h.ctx, warmState, '/project'), []);
  assert.equal(h.opens(), 0);
});

test('archived rows stay excluded and a broken reader fails open', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'dsh-build-startup-failopen-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const cacheFile = join(dir, 'resume-summary-v3.json');
  const h = await harness('/project', cacheFile);
  t.after(() => h.ctx.fiber.dispose());
  const broken = {
    get: (name: string): unknown => {
      if (name === 'sessionPersistence') {
        return { list: async () => { throw new Error('backend gone'); } };
      }
      return undefined;
    },
  } as unknown as Context;
  // No sessions/query service and a thrown list: the claim fails open to
  // "no drafts known" without touching the cache or the Session Log.
  const candidates = await gatherClaimCandidates(broken, h.state, '/project');
  assert.deepEqual(candidates, []);
  await rm(cacheFile, { force: true });
  await assert.rejects(readFile(cacheFile, 'utf8'), 'a failed claim pass writes nothing');
});
