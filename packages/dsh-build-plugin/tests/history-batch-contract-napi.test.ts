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

import { BRIDGE_PROTOCOL_VERSION, connectNative } from '../src/native.js';
import { loadAddon, loadRawAddon } from './helpers/native.js';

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
    payload: { sessionId, instance: `instance-${sessionId}`, generation },
  } as PresentationEvent;
}

function chatStart(sessionId: string, generation: number): PresentationEvent {
  return {
    seq: 4_294_967_295,
    kind: 'chat_start',
    control: true,
    sessionId,
    payload: { sessionId, instance: `instance-${sessionId}`, generation, cwd: '/tmp/history-batch-contract' },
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

test('version is mandatory before startup; a rejected frame cannot consume a number or mutate ingress', () => {
  const raw = loadRawAddon();
  const initialEvents = [chatStart('a', 1)];
  const options = { initialEvents, onAction() {}, protocolVersion: BRIDGE_PROTOCOL_VERSION };
  const target = { sessionId: 'a', generation: 1, instance: 'instance-a' };
  const frame = { target, frameNo: 1, protocolVersion: BRIDGE_PROTOCOL_VERSION };
  assert.equal(raw.bridgeProtocolVersion(), BRIDGE_PROTOCOL_VERSION);
  assert.throws(() => connectNative({ ...raw, bridgeProtocolVersion: undefined }, 'fixture'), { code: 'E_NATIVE_PROTOCOL' });
  assert.throws(() => connectNative({ ...raw, bridgeProtocolVersion: () => 2 }, 'fixture'), { code: 'E_NATIVE_PROTOCOL' });
  assert.throws(() => Reflect.apply(raw.startTui, raw, [{ initialEvents, onAction() {} }]), /protocol mismatch/);
  assert.throws(() => raw.startTui({ ...options, protocolVersion: 2 }), /protocol mismatch/);
  assert.throws(() => raw.startTui({ ...options, initialEvents: [{ ...initialEvents[0]!,
    payload: { sessionId: 'a', generation: 1 } }] }), /target missing/);
  assert.equal(raw.debugStats!().tuiAlive, false);
  raw.startTui(options);
  try {
    const seen = () => raw.debugStats!().eventsSeen;
    const before = seen();
    const control: PresentationEvent = { seq: 4_294_967_295, kind: 'commands', payload: {}, control: true, sessionId: 'a' };
    assert.throws(() => raw.pushEvents([control], { ...frame, protocolVersion: 2 }), /protocol mismatch/);
    assert.throws(() => raw.pushEvents([control], { ...frame, frameNo: 2 }), /out of order/);
    for (const wrong of [{ sessionId: 'b' }, { instance: 'old' }, { generation: 0 }]) {
      assert.throws(() => raw.pushEvents([control], { ...frame, target: { ...target, ...wrong } }), /target mismatch/);
      assert.throws(() => raw.pushEvents([{ ...control, kind: 'resync', payload: { ...target, ...wrong } }], frame),
        /resync target mismatch/);
    }
    assert.throws(() => raw.pushEvents([control, { ...control, sessionId: 'b' }], frame), /event target mismatch/);
    assert.throws(() => raw.pushEvents([reset('a', 0)], frame), /stale bind/);
    assert.throws(() => raw.pushEvents([reset('b', 2), chatStart('c', 2)], frame), /stale bind/);
    assert.equal(seen(), before);
    raw.pushEvents([control], frame);
    assert.equal(seen(), before + 1);
    assert.throws(() => raw.pushEvents([control], frame), /out of order/);
    const next = { ...target, instance: 'reopened', generation: 2 };
    raw.pushEvents([{ ...reset('a', 2), payload: next }], { ...frame, target: next, frameNo: 2 });
    assert.throws(() => raw.pushEvents([control], { ...frame, frameNo: 3 }), /target mismatch/);
    raw.pushEvents([control], { ...frame, target: next, frameNo: 3 });
    assert.equal(raw.beginHistoryBatch!(next, 0), 'begun');
    assert.equal(raw.pushHistoryChunk!(next, [reset('a', 1)]), 'foreign-frame', 'control cannot bypass frame checking');
    assert.equal(raw.pushHistoryChunk!(next, [{ ...control, kind: 'resync', control: false }]), 'foreign-frame');
    assert.equal(raw.cancelHistoryBatch!(), true);
  } finally {
    raw.dispose();
  }
});
