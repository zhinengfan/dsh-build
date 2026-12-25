/**
 * strict cross-language delivery contract, driven through the REAL
 * compiled native addon:
 *   - a foreign-session frame inside a chunk is rejected atomically;
 *   - a stale seal cannot cancel a newer window's open batch;
 *   - a `chat_start` generation change cancels the mismatched open batch.
 */
import assert from 'node:assert/strict';
import { test } from 'node:test';

import type { PresentationEvent } from '../src/types.js';

import { loadAddon } from './helpers/native.js';

function frame(seq: number, sessionId: string): PresentationEvent {
  return {
    seq,
    kind: 'user_message',
    sessionId,
    payload: { content: `${sessionId} ${seq}` },
  } as PresentationEvent;
}

function reset(sessionId: string, generation: number): PresentationEvent {
  return {
    seq: 4_294_967_295,
    kind: 'session_reset',
    control: true,
    sessionId,
    payload: { sessionId, generation },
  } as PresentationEvent;
}

function chatStart(sessionId: string, generation: number): PresentationEvent {
  return {
    seq: 4_294_967_295,
    kind: 'chat_start',
    control: true,
    sessionId,
    payload: { sessionId, generation, cwd: '/tmp/history-batch-contract' },
  } as PresentationEvent;
}

test('a foreign-session frame inside a chunk is rejected atomically', async () => {
  const native = loadAddon();
  native.startTui({ initialEvents: [], onAction: () => {} });
  try {
    const window = { sessionId: 'session-a', generation: 1 };
    native.pushEvents([reset('session-a', 1), chatStart('session-a', 1)]);
    assert.equal(native.beginHistoryBatch!(window, 2), 'begun');
    assert.equal(native.pushHistoryChunk!(window, [frame(1, 'session-a')]), 'chunk-accepted');
    // A chunk carrying a foreign frame is rejected whole (never folded into A).
    assert.equal(
      native.pushHistoryChunk!(window, [frame(2, 'session-a'), frame(3, 'session-b')]),
      'foreign-frame',
    );
    assert.equal(native.sealHistoryBatch!(window), 'sealed');
  } finally {
    native.dispose();
  }
  await Promise.resolve();
});

test('a stale seal cannot cancel a newer window batch', async () => {
  const native = loadAddon();
  native.startTui({ initialEvents: [], onAction: () => {} });
  try {
    const a = { sessionId: 'session-a', generation: 1 };
    const b = { sessionId: 'session-b', generation: 2 };
    native.pushEvents([reset('session-a', 1), chatStart('session-a', 1)]);
    assert.equal(native.beginHistoryBatch!(a, 1), 'begun');
    native.pushEvents([reset('session-b', 2), chatStart('session-b', 2)]);
    assert.equal(native.beginHistoryBatch!(b, 1), 'begun');
    assert.equal(native.pushHistoryChunk!(b, [frame(1, 'session-b')]), 'chunk-accepted');
    // The superseded A sender seals late: B's batch must stay open.
    assert.equal(native.sealHistoryBatch!(a), 'superseded');
    assert.equal(native.sealHistoryBatch!(b), 'sealed');
  } finally {
    native.dispose();
  }
  await Promise.resolve();
});

test('a chat_start generation change cancels the mismatched open batch', async () => {
  const native = loadAddon();
  native.startTui({ initialEvents: [], onAction: () => {} });
  try {
    const window = { sessionId: 'session-a', generation: 1 };
    native.pushEvents([reset('session-a', 1), chatStart('session-a', 1)]);
    assert.equal(native.beginHistoryBatch!(window, 1), 'begun');
    // Same address, new generation: the old batch belongs to a dead window.
    native.pushEvents([chatStart('session-a', 2)]);
    assert.equal(native.sealHistoryBatch!(window), 'no-batch');
  } finally {
    native.dispose();
  }
  await Promise.resolve();
});
