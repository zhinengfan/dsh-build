import assert from 'node:assert/strict';
import { test } from 'node:test';
import { setImmediate } from 'node:timers/promises';
import { handleAction } from '../src/index.js';
import type { RuntimeState } from '../src/runtime/state.js';
import type { PresentationEvent, TuiAction } from '../src/types.js';
import { bindTestWindow } from './helpers/window.js';

const text = ' 中e\u0301\n ';
const source = '前' + text + '后';
const fenced = 'start\n\n\n```ts\n  const 雪 = 1;\n\n    next()\n```\n\nend';
const values = { startByte: 3, endByte: 3 + Buffer.byteLength(text) };
const quote = { type: 'message-quote', sessionId: 'root', generation: 4, requestId: 'q1',
  view: 'root:4/reader:2', fromSeq: 8, text, values } satisfies TuiAction;

function fixture() {
  const events: PresentationEvent[] = [];
  const state = { deliveredWindow: { sessionId: 'root', generation: 4 }, tuiReady: true,
    native: { pushEvents(batch: PresentationEvent[]) { events.push(...batch); } },
  } as unknown as RuntimeState;
  const session = { id: 'root', snapshotEvents: () => [
    { type: 'assistant/message', seq: 13, data: { content: '前' + fenced + '后' } },
    { type: 'assistant/message', seq: 11, data: { content: 'left\r\ndone' } },
    { type: 'assistant/message', seq: 12, data: { content: 'e\u0323\u0301' } },
    { type: 'user/message', seq: 7, data: { content: [{ type: 'text', text: source }] } },
    { type: 'assistant/message', seq: 8, data: { message: { content: [
      { type: 'reasoning', text: 'private' }, { type: 'text', text: source },
    ] } } },
    { type: 'assistant/attempt', seq: 9, data: { content: source } },
    { type: 'user/message', seq: 10, data: { content: source, source: { kind: 'runtime-context' } } },
  ] };
  bindTestWindow(state, { session });
  const send = (action: TuiAction) => handleAction({} as never, { batchDelayMs: 0 }, state, {} as never, action);
  return { state, events, send };
}

test('selection quote keeps UTF-8 source whitespace and echoes the checked identity', () => {
  const { send, events } = fixture();
  for (const fromSeq of [7, 8]) {
    send({ ...quote, fromSeq });
    assert.equal(events.at(-1)?.kind, 'composer_quote_result');
    assert.deepEqual(events.at(-1)?.payload, { fromSeq, sessionId: 'root', generation: 4,
      requestId: 'q1', view: quote.view, ok: true, text, origin: 'exact' });
  }
});

test('wrong target, source or byte range always rejects without inserting or redirecting', async () => {
  const { send, events, state } = fixture();
  const invalid = [
    { ...quote, sessionId: 'stale' }, { ...quote, generation: 5 }, { ...quote, fromSeq: -1 },
    { ...quote, fromSeq: 9 }, { ...quote, fromSeq: 10 }, { ...quote, text: text.normalize() },
    { ...quote, childSessionId: 'closed' }, { ...quote, sideWindow: { parent: 'root', generation: 4, child: 'missing' } },
    ...[[-1, 3], [0, 1], [1, 3], [3, 3], [5, 2], [3, 999], [3.5, values.endByte]].map(
      ([startByte = 0, endByte = 0]) => ({ ...quote, values: { startByte, endByte } })),
  ];
  for (const action of invalid) send(action);
  state.inputStopped = true;
  send(quote);
  await setImmediate();
  assert.equal(events.length, invalid.length + 1);
  for (const event of events) {
    assert.equal(event.kind, 'composer_quote_result');
    const payload = event.payload;
    assert.ok(payload && typeof payload === 'object' && 'ok' in payload && payload.ok === false);
    assert.equal(payload.requestId, quote.requestId);
    assert.equal(payload.view, quote.view);
    assert.ok(payload.reason);
    assert.ok(!('markdown' in payload));
  }
});

test('equivalent representation keeps displayed text only in the live window', () => {
  const { send, events } = fixture();
  send({ ...quote, fromSeq: 11, text: 'done', values: { startByte: 5, endByte: 9 } });
  assert.deepEqual(events.at(-1)?.payload, { fromSeq: 11, sessionId: 'root', generation: 4,
    requestId: 'q1', view: quote.view, ok: true, text: 'done', origin: 'projected' });
  const reordered = { ...quote, text: 'e\u0301\u0323', fromSeq: 12, values: { startByte: 0, endByte: 5 } };
  send(reordered);
  assert.deepEqual(events.at(-1)?.payload, { fromSeq: 12, sessionId: 'root', generation: 4,
    requestId: 'q1', view: quote.view, ok: true, text: reordered.text, origin: 'projected' });
  send({ ...reordered, generation: 3 });
  const rejected = events.at(-1)?.payload;
  assert.ok(rejected && typeof rejected === 'object' && 'ok' in rejected && !rejected.ok);
});

test('a quote accepts only the selected source bytes including fences and blank lines', () => {
  const { send, events } = fixture();
  for (const text of [fenced, fenced.replaceAll('```', ''), fenced.replace('const 雪', 'const\n雪'), fenced.replace('\n\n\n', '\n')]) {
    send({ ...quote, fromSeq: 13, text, values: { startByte: 3, endByte: 3 + Buffer.byteLength(text) } });
    const result = events.at(-1)?.payload;
    assert.ok(result && typeof result === 'object' && 'ok' in result);
    assert.equal(result.ok, text === fenced);
    if (result.ok) assert.partialDeepStrictEqual(result, { origin: 'exact', text: fenced });
    else assert.ok(!('text' in result));
  }
});
