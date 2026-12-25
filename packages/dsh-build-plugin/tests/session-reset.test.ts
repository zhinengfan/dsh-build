/**
 * session_reset: in-process session rebind (fork/rewind) ordering.
 *
 * Contract:
 * - `sessionResetEvent(sessionId, generation)` builds a control event at
 *   `RESYNC_CONTROL_SEQ` with `control: true` and payload
 *   `{ sessionId, generation? }`.
 * - `enterChat` with `tuiAlreadyStarted=true` pushes `[sessionResetEvent,
 *   ...initialEvents, chatStartEvent]` in ONE `pushEvents` call so Rust's
 *   ingress drains the reset control BEFORE the child's initial events.
 * - The direct-start path (no picker) does NOT emit a session_reset (fresh
 *   model via `startTui`).
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';

import { sessionResetEvent } from '../src/index.js';
import { RESYNC_CONTROL_SEQ } from '../src/types.js';


test('sessionResetEvent is a control event at RESYNC_CONTROL_SEQ', () => {
  const ev = sessionResetEvent('child-session', 2);
  assert.equal(ev.seq, RESYNC_CONTROL_SEQ, 'seq must be RESYNC_CONTROL_SEQ');
  assert.equal(ev.kind, 'session_reset', 'kind must be session_reset');
  assert.equal(ev.control, true, 'must be a control event');
  assert.deepEqual(ev.payload, { sessionId: 'child-session', generation: 2 });
});

test('sessionResetEvent omits generation when undefined', () => {
  const ev = sessionResetEvent('child-session');
  assert.deepEqual(ev.payload, { sessionId: 'child-session' });
  assert.equal('generation' in (ev.payload as Record<string, unknown>), false);
});

test('sessionResetEvent carries only presentation identity (PRD §16.2)', () => {
  const ev = sessionResetEvent('session-abc', 42);
  const keys = Object.keys(ev.payload as Record<string, unknown>);
  assert.ok(keys.includes('sessionId'), 'must carry sessionId');
  assert.ok(keys.includes('generation'), 'must carry generation');
  // No Context, no service objects — only primitives.
  for (const key of keys) {
    const value = (ev.payload as Record<string, unknown>)[key];
    assert.ok(
      typeof value === 'string' || typeof value === 'number',
      `payload.${key} must be a primitive (PRD §16.2)`,
    );
  }
});
