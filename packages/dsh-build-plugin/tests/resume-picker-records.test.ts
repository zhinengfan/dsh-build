/**
 * the background all-projects load must not erase the proven records.
 *
 * When the second (background) frame reuses the corpus listing it has no fresh
 * enumeration. The frame must inherit the previous record map so a later dwell
 * still finds the exact physical record; the old code replaced it with an empty
 * Map and every subsequent hover failed the record check.
 */
import assert from 'node:assert/strict';
import { test } from 'node:test';

import { recordsForFrame } from '../src/runtime/resume-picker-runtime.js';
import type { PersistedSessionRecord } from '../src/session-picker.js';

function record(id: string): PersistedSessionRecord {
  return { header: { id }, location: { kind: 'jsonl', path: `/fixture/${id}` }, revision: '1' };
}

test('a prepared background rebuild inherits the previous record map', () => {
  const previous = new Map([['a', record('a')], ['b', record('b')]]);
  const inherited = recordsForFrame({ records: previous }, undefined);
  assert.equal(inherited.size, 2, 'records survive the background completion');
  assert.equal(inherited.get('a')?.revision, '1');
});

test('a fresh enumeration replaces/increments the inherited records', () => {
  const previous = new Map([['a', record('a')]]);
  const newer = { ...record('a'), revision: '2' } as PersistedSessionRecord;
  const merged = recordsForFrame({ records: previous }, [newer, record('c')]);
  assert.equal(merged.get('a')?.revision, '2', 'the freshly enumerated revision wins');
  assert.equal(merged.has('c'), true);
  assert.equal(merged.size, 2);
});

test('with no prepared records a fresh enumeration is authoritative', () => {
  const merged = recordsForFrame(undefined, [record('x')]);
  assert.deepEqual([...merged.keys()], ['x']);
});
