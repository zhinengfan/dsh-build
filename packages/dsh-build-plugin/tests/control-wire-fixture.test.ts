/**
 * Stable control payloads: cross-language wire fixture.
 *
 * The checked-in fixture is produced by the REAL `chatStartEvent` and
 * `prependInitialConfig` / `buildDisplayConfigPayload` builders. This test
 * recomputes the same fixed inputs and compares them with the file, so the
 * Rust consumer cannot drift from the producer shape. Legacy/malformed
 * payloads are deliberately NOT part of this authentic fixture; the Rust test
 * covers those separately.
 *
 * The locale/timezone is pinned before the builders run so
 * `getTimezoneOffset()` is deterministic (Etc/GMT-8 = UTC+8 → -480, the
 * existing exact-value pin from `chat-start-cwd.test.ts`).
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

process.env.LANG = 'en_US.UTF-8';
process.env.LC_ALL = '';
process.env.TZ = 'Etc/GMT-8';

const { chatStartEvent } = await import('../src/runtime/session-startup.js');
const { prependInitialConfig } = await import('../src/lifecycle.js');
const { resolveDisplayEffective } = await import('../src/config/display-catalog.js');
const { resolveStatusEffective } = await import('../src/config/status-catalog.js');
const { RESYNC_CONTROL_SEQ } = await import('../src/types.js');

interface Fixture {
  note: string;
  events: unknown[];
}

const fixture = JSON.parse(
  readFileSync(
    fileURLToPath(new URL('../../tests/fixtures/control-payloads.json', import.meta.url)),
    'utf8',
  ),
) as Fixture;

test('control payload fixture equals the real TS builder output', () => {
  const displayEffective = resolveDisplayEffective([
    {
      preset: 'custom',
      items: {
        contextInjection: true,
        requestRoute: true,
        unknownFallback: true,
        messageClock: true,
        user: false,
      },
    },
  ]);
  const statusEffective = resolveStatusEffective([
    { items: { workdir: true, turns: true, context: false } },
  ]);

  // A deterministic stand-in for RuntimeState: only the fields the batch
  // builder reads are populated (same pattern as display-config-order.test.ts).
  const state = {
    displayEffective,
    statusEffective,
    thinkingDefault: 'expanded',
    showTimelineEffective: true,
    thinkingRevision: 3,
  } as unknown as Parameters<typeof prependInitialConfig>[0];

  const actual = [
    ...prependInitialConfig(state, [], 'fixture-session'),
    chatStartEvent(
      'fixture-session',
      '/repo/dsh-build',
      { maxImageBytes: 1048576, maxImagesPerMessage: 3 },
      undefined,
      'minimal',
      'Fixture Session',
    ),
    chatStartEvent(
      'fixture-child',
      '/repo/dsh-build',
      undefined,
      { parentSession: 'fixture-parent', parentTitle: 'Parent' },
      undefined,
      'Child Session',
      { id: 'source-1', title: 'Source' },
      12,
    ),
  ];

  assert.deepEqual(actual, fixture.events);

  // Keep the exact-value timezone pin visible: a TZ/sign regression fails here
  // even if a future fixture regeneration hides it behind deepEqual.
  for (const event of actual) {
    if (event.kind !== 'chat_start') continue;
    const payload = event.payload as { tzOffsetMinutes?: number };
    assert.equal(payload.tzOffsetMinutes, -480);
    assert.equal(event.seq, RESYNC_CONTROL_SEQ);
    assert.equal(event.control, true);
  }
});

test('resume search fixture preserves the exact UTF-16 segments, coverage and continuation offered to Rust', async () => {
  const { SessionId, SessionSeq } = await import('@deepseek-ai/dsh-session');
  const { ResumeSearch } = await import('../src/runtime/resume-search.js');
  const { setUiLocale } = await import('../src/i18n.js');
  setUiLocale('zh');
  const sessionId = SessionId('s-body');
  const snippet = '实测 迁移脚本 🚀 后遇 timeout，请检查。';
  const ctx = {
    get: () => ({
      capabilities: () => ({ enabled: true, indexedFields: ['response'], maxLimit: 1 }),
      async *stream() {
        yield { type: 'matches', items: [{
          sessionId, createdAt: 1,
          match: {
            field: 'response', seq: SessionSeq(42), time: 1_700_000_000_000, snippet,
            highlights: ['迁移脚本 🚀', 'timeout'].map(text => ({
              start: snippet.indexOf(text), end: snippet.indexOf(text) + text.length,
            })),
          },
        }] };
        yield { type: 'done', hasMore: true, complete: false, progress: {
          state: 'indexing', counts: { indexed: 3, total: 8 },
        } };
      },
    }),
  } as unknown as import('@deepseek-ai/cordis').Context;
  const results: unknown[] = [];
  const search = new ResumeSearch(ctx, {
    query: '迁移脚本 🚀 timeout', includeSessionIds: [sessionId, SessionId('s-title')],
  }, false, new AbortController().signal, result => results.push(result));
  await search.read();
  const fixture = JSON.parse(readFileSync(
    fileURLToPath(new URL('../../tests/fixtures/resume-search.json', import.meta.url)), 'utf8',
  ));
  assert.deepEqual(results.at(-1), fixture);
});
