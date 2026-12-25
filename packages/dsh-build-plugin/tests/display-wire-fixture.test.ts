/**
 * cross-language wire fixture.
 *
 * The fixture is generated once from the REAL `PresentationProjector` and is
 * consumed by the Rust JSON test. This test re-projects the same events and
 * asserts the fixture is byte-for-byte the producer's current output, so the
 * Rust side cannot drift from a hand-written DTO shape.
 *
 * The locale is pinned before the dynamic import so classification labels are
 * deterministic regardless of the host environment.
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

process.env.LANG = 'en_US.UTF-8';
process.env.LC_ALL = '';

const { PresentationProjector } = await import('../src/projection.js');

interface Fixture {
  events: unknown[];
  projected: unknown[];
}

const fixture = JSON.parse(
  readFileSync(
    fileURLToPath(new URL('../../tests/fixtures/s2-display-hints.json', import.meta.url)),
    'utf8',
  ),
) as Fixture;

test('S2: checked-in wire fixture equals the real projector output', () => {
  const projector = new PresentationProjector();
  const actual = fixture.events.map((event) => projector.project(event as never));
  assert.deepEqual(actual, fixture.projected);
});
