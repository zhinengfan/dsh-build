/**
 * the warm switch-back prefix digest covers every fold/display field in
 * full Unicode.
 *
 * The retired hash mixed only the low 8 bits of each UTF-16 unit, so distinct
 * CJK characters collided, and the canonical form omitted `time` and
 * `display`, so an earlier frame's envelope change never moved the digest.
 * Both counterexamples are pinned here, plus the projection-version bump that
 * makes every digest written by an older build unmatched.
 */
import assert from 'node:assert/strict';
import { test } from 'node:test';
import type { PresentationEvent } from '../src/types.js';
import { HISTORY_PROJECTION_VERSION, prefixDigest } from '../src/history-prefix.js';

function frame(seq: number, overrides: Partial<PresentationEvent> = {}): PresentationEvent {
  return { seq, kind: 'user_message', payload: { content: 'a' }, ...overrides };
}

test('distinct CJK characters past the low 8 bits produce different digests', () => {
  const yi = prefixDigest([frame(1, { payload: { content: '一' } })], 1);
  const tong = prefixDigest([frame(1, { payload: { content: '伀' } })], 1);
  // U+4E00 and U+4F00 share the low byte 0x00 — the old FNV feed collided.
  assert.equal('一'.charCodeAt(0) & 0xff, '伀'.charCodeAt(0) & 0xff);
  assert.notEqual(yi, tong, 'full-UTF-8 hashing must separate the two characters');
});

test('changing an earlier frame time moves the digest', () => {
  const before = prefixDigest([
    frame(1, { payload: { content: 'a' }, time: 1_000 }),
    frame(2, { payload: { content: 'b' } }),
  ], 2);
  const after = prefixDigest([
    frame(1, { payload: { content: 'a' }, time: 2_000 }),
    frame(2, { payload: { content: 'b' } }),
  ], 2);
  assert.notEqual(before, after, 'an earlier frame time is part of the proof');
});

test('changing an earlier frame display hint moves the digest', () => {
  const before = prefixDigest([frame(1, { payload: { content: 'a' }, display: { label: 'human' } })], 1);
  const after = prefixDigest([frame(1, { payload: { content: 'a' }, display: { label: 'notice' } })], 1);
  assert.notEqual(before, after, 'the display hint shapes the fold and must be proven');
});

test('payload content, tool fields and attachments are all inside the digest', () => {
  const base = [frame(1, { payload: { content: 'look' } })];
  assert.notEqual(
    prefixDigest(base, 1),
    prefixDigest([frame(1, { payload: { content: 'look', raw: { attachments: ['pic.png'] } } })], 1),
    'attachment metadata changes the rendered row',
  );
  assert.notEqual(
    prefixDigest([frame(1, { kind: 'tool_call', payload: { name: 'shell', arguments: 'ls' } })], 1),
    prefixDigest([frame(1, { kind: 'tool_call', payload: { name: 'shell', arguments: 'ls -la' } })], 1),
    'tool arguments are part of the proof',
  );
  assert.notEqual(
    prefixDigest([frame(1, { kind: 'tool_result', payload: { callId: 'c', result: 'ok' } })], 1),
    prefixDigest([frame(1, { kind: 'tool_result', payload: { callId: 'c', result: 'fail' } })], 1),
    'tool results are part of the proof',
  );
});

test('the digest is stable, order-sensitive, and version-gated', () => {
  const events = [frame(1, { payload: { content: 'a' } }), frame(2, { payload: { content: 'b' } })];
  assert.equal(prefixDigest(events, 2), prefixDigest(events, 2), 'same replay, same digest');
  assert.notEqual(
    prefixDigest(events, 2),
    prefixDigest([events[1]!, events[0]!], 2),
    'frame order is part of the canonical form',
  );
  assert.equal(HISTORY_PROJECTION_VERSION, 5, 'the turn payload change must invalidate old proofs');
  assert.notEqual(
    prefixDigest(events, 2, 4),
    prefixDigest(events, 2, HISTORY_PROJECTION_VERSION),
    'a digest computed under the old projection version can never match the new one',
  );
});
