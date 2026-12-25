import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { Context, Logger } from '@deepseek-ai/cordis';

import { requestFileReferences } from '../src/index.js';
import type { RuntimeState } from '../src/index.js';
import type { PresentationEvent } from '../src/types.js';
import { adoptLegacyWindow, bindTestWindow } from './helpers/window.js';

const logger = { info() {}, warn() {}, error() {}, debug() {} } as unknown as Logger;

function state(pushed: PresentationEvent[]): RuntimeState {
  const runtime = {
    handle: { agent: {} },
    native: { pushEvents: (events: PresentationEvent[]) => pushed.push(...events) },
    tuiReady: true,
    fileReferenceQuery: null,
  } as unknown as RuntimeState;
  adoptLegacyWindow(runtime);
  return runtime;
}

test('new @ query aborts the previous request and stale completion is not pushed', async () => {
  const pushed: PresentationEvent[] = [];
  const pending: Array<{ query: string; signal: AbortSignal; resolve: (value: Array<{ path: string; kind: 'file' }>) => void }> = [];
  const ctx = {
    get: (key: string) => key === 'fileReferences' ? {
      list: (_agent: unknown, query: string, signal: AbortSignal) => new Promise((resolve) => {
        pending.push({ query, signal, resolve });
      }),
    } : undefined,
  } as unknown as Context;
  const runtime = state(pushed);

  requestFileReferences(ctx, runtime, logger, 'src/a', 1);
  requestFileReferences(ctx, runtime, logger, 'src/b', 2);
  assert.equal(pending[0]?.signal.aborted, true);
  pending[0]?.resolve([{ path: 'src/a.ts', kind: 'file' }]);
  pending[1]?.resolve([{ path: 'src/b.ts', kind: 'file' }]);
  await new Promise<void>(resolve => setImmediate(resolve));
  assert.equal(pushed.length, 1);
  assert.equal((pushed[0]?.payload as { revision?: number }).revision, 2);
});

test('missing official provider degrades visibly without scanning files', () => {
  const pushed: PresentationEvent[] = [];
  requestFileReferences({ get: () => undefined } as unknown as Context, state(pushed), logger, 'src', 7);
  assert.deepEqual(pushed[0]?.payload, {
    revision: 7,
    query: 'src',
    candidates: [],
    unavailable: true,
  });
});

test('shared host references label only direct subagent children of the receiving session', async () => {
  const pushed: PresentationEvent[] = [];
  const runtime = state(pushed);
  const entry = bindTestWindow(runtime, { sessionId: 'team-member' });
  const mentions = ['other', 'child', 'grandchild'].map(sessionId => ({
    sessionId, label: sessionId, mention: `@[${sessionId}](dsh-session:${sessionId})`,
  }));
  const ctx = { get: (key: string) => {
    if (key === 'fileReferences') return { list: async () => [{ path: 'notes.txt', kind: 'file' }] };
    if (key === 'sessionReferenceResolver') return {
      remoteExportCandidates: async (agent: unknown) => {
        assert.equal(agent, entry?.handle.agent);
        return mentions;
      },
    };
    if (key === 'sessionQuery') return { listSessions: async () => [
      { header: { id: 'other' } },
      { header: { id: 'child', origin: 'subagent', parentSession: 'team-member' } },
      { header: { id: 'grandchild', origin: 'subagent', parentSession: 'child' } },
    ] };
    return undefined;
  } } as unknown as Context;
  requestFileReferences(ctx, runtime, logger, '', 1, 'team-member');
  await new Promise<void>(resolve => setImmediate(resolve));
  const [other, child, grandchild] = mentions;
  assert.deepEqual((pushed[0]?.payload as { candidates: unknown[] }).candidates, [
    { path: 'notes.txt', kind: 'file' },
    { kind: 'subagent', label: 'child', mention: child?.mention },
    { kind: 'session', label: 'other', mention: other?.mention },
    { kind: 'session', label: 'grandchild', mention: grandchild?.mention },
  ]);
  requestFileReferences(ctx, runtime, logger, '', 2, 'foreign');
  await new Promise<void>(resolve => setImmediate(resolve));
  assert.equal(pushed.length, 1);
});
