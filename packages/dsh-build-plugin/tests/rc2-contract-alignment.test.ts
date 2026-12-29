/**
 * rc.2 contract alignment (source ledger repin; the file name keeps
 * that historical label — see the inbound links in the archived rc.2 repin note).
 * The host baseline advances with repins (0.2.0-rc.1 as of); these
 * tests pin the two SessionEvent surface changes that landed between the
 * then-ledger pin rc.7 and 0.1.1-rc.2 and were **still true at 0.1.5-rc.1**
 * (re-verified):
 *   1. `assistant/message` gains the optional `interrupted?: true` marker
 *      (dsh-session types: a turn cancelled mid-stream finalizes its delivered
 *      prefix as this event with the marker). The fold must forward the field
 *      verbatim — the payload is the contract boundary, never a whitelist.
 *   2. rc.2 adds four `team/*` known event types upstream (KNOWN_SESSION_EVENT_TYPES)
 *      without dsh-build KIND_MAP entries. Red line 3: unknown-to-dsh-build
 *      types keep their original type as the presentation kind — generic
 *      presentation, never silently dropped.
 *
 * This file pins the fold shapes in unit space.
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';

import { toPresentationEvent, foldSessionEvents } from '../src/event-fold.js';
import { buildResyncEvent } from '../src/index.js';
import type { JsonValue } from '../src/types.js';

/** Minimal lossless-JSON SessionEvent fixture (envelope + data). */
interface FixtureEvent {
  type: string;
  seq: number;
  time: number;
  data: JsonValue;
  surfaceOp?: unknown;
}

function sessionEvent(e: FixtureEvent): never {
  return e as never;
}

test('rc.2 assistant/message carries interrupted?: true and the fold forwards it verbatim', () => {
  const event = sessionEvent({
    type: 'assistant/message',
    seq: 12,
    time: 12,
    data: {
      turn: 1,
      step: 1,
      message: {
        id: 'm1',
        role: 'assistant',
        content: [{ type: 'text', text: 'cancelled-mid-stream prefix' }],
        source: { kind: 'model', provider: 'deepseek', model: 'test-model' },
      },
      interrupted: true,
    },
  });
  const presented = toPresentationEvent(event);
  assert.equal(presented.kind, 'assistant_message');
  const payload = presented.payload as { interrupted?: unknown };
  assert.equal(
    payload.interrupted,
    true,
    'the rc.2 interrupted marker must survive the fold (additive field, not stripped)',
  );
});

test('rc.2 team/* known types stay generic presentation (never dropped, PRD §11)', () => {
  for (const type of ['team/member', 'team/message/delivered', 'team/message/queued', 'team/task']) {
    const event = sessionEvent({ type, seq: 20, time: 20, data: { probe: type } });
    const presented = toPresentationEvent(event);
    assert.equal(
      presented.kind,
      type,
      `${type} has no dsh-build KIND_MAP entry; the fold must keep the original type`,
    );
  }
});

test('rc.2 shapes fold in-order next to the established surface kinds', () => {
  const events: FixtureEvent[] = [
    { type: 'turn/end', seq: 10, time: 10, data: { turn: 1, reason: { kind: 'aborted' } } },
    {
      type: 'assistant/message',
      seq: 11,
      time: 11,
      data: {
        turn: 1,
        step: 1,
        message: {
          id: 'm1',
          role: 'assistant',
          content: [{ type: 'text', text: 'prefix' }],
          source: { kind: 'model', provider: 'deepseek', model: 'test-model' },
        },
        interrupted: true,
      },
    },
    { type: 'team/member', seq: 12, time: 12, data: { probe: 'member' } },
  ];
  const folded = foldSessionEvents(events.map(sessionEvent));
  assert.deepEqual(
    folded.map((e) => [e.seq, e.kind]),
    [
      [10, 'turn'],
      [11, 'assistant_message'],
      [12, 'team/member'],
    ],
    'rc.2 additions fold in seq order beside the known kinds',
  );
});

test('0.1.2-rc.1 resync product path reads the official snapshotEvents() surface', () => {
  let snapshotReads = 0;
  const resync = buildResyncEvent({
    seq: 1,
    snapshotEvents: () => {
      snapshotReads += 1;
      return [sessionEvent({
        type: 'turn/end',
        seq: 0,
        time: 123,
        data: { turn: 1, reason: { kind: 'completed' } },
      })];
    },
  }, null, { window: { sessionId: 's', instance: 'opened', generation: 0 }, fromSeq: 0, origin: 'rust-request' });

  assert.equal(snapshotReads, 1, 'resync uses the official immutable snapshot accessor');
  const payload = resync.payload as { lastSeq: number; events: Array<{ seq: number; kind: string }> };
  assert.equal(Reflect.get(payload, 'instance'), 'opened');
  assert.equal(payload.lastSeq, 0);
  assert.deepEqual(payload.events.map(({ seq, kind }) => [seq, kind]), [[0, 'turn']]);
});
