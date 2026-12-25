import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { foldSessionEvents, toPresentationEvent } from '../src/event-fold.js';
import { PresentationProjector } from '../src/projection.js';
import type { JsonValue } from '../src/types.js';

function event(type: string, seq: number, data: JsonValue): never {
  return { type, seq, data, time: 1234, surfaceOp: 'append', sourceEventSeqs: [seq] } as never;
}

for (const role of ['system', 'developer']) {
  for (const mixed of [false, true]) {
    test(`A1 ${role} ${mixed ? 'mixed' : 'text'}: fold and product projector extract readable content`, () => {
      const blocks: JsonValue[] = [{ type: 'text', text: 'Readable ' }, { type: 'text', text: 'instructions' }];
      if (mixed) blocks.push(
        { type: 'image', attachment: { name: 'image-secret', url: 'not-to-render' } },
        { type: 'tool-addition', toolName: 'secret-tool' },
      );
      const data = { turn: 2, step: 1, message: { id: 'msg', role, source: { kind: 'fixture' }, content: blocks } };
      const input = event(`${role}/message`, 7, data);
      const before = JSON.stringify(input);
      const projected = new PresentationProjector().project(input);
      const base = toPresentationEvent(input);
      // adds the source/purpose display hint; kind/payload stay verbatim.
      assert.equal(projected.kind, base.kind);
      assert.deepEqual(projected.payload, base.payload);
      assert.equal(projected.display?.item, 'contextInjection');
      assert.equal(projected.seq, base.seq);
      assert.equal(projected.time, base.time);
      const payload = projected.payload as { text: string; original: JsonValue };
      assert.equal(payload.text, `Readable instructions${mixed ? '[image][tool]' : ''}`);
      assert.doesNotMatch(payload.text, /"role"|"content"|[{}]|image-secret|secret-tool|not-to-render/);
      assert.deepEqual(payload.original, data, 'lossless source data retained beside display text');
      assert.equal(JSON.stringify(input), before, 'projection never rewrites the log');
      assert.equal(projected.seq, 7);
      assert.equal(projected.time, 1234);
      assert.equal(projected.surfaceOp, 'append');
      assert.deepEqual(projected.sourceEventSeqs, [7]);
    });
  }
}

test('A1 malformed/extension blocks stay readable without JSON serialization', () => {
  const data: JsonValue = { message: { content: [null, {}, { type: 'file' }, { type: 'unknown-extension' }, { type: 'text', text: 4 }] } };
  const p = toPresentationEvent(event('system/message', 1, data));
  assert.equal((p.payload as { text: string }).text, '[content][content][file][unknown-extension][text]');
  assert.equal((toPresentationEvent(event('developer/message', 2, {})).payload as { text: string }).text, '[message]');
});

test('A2 workspace changes has a dedicated kind, preserves verified turn and original data', () => {
  const data = { turn: 9, files: ['DO-NOT-LIST'], count: 99, summary: 'DO-NOT-CLAIM' };
  const input = event('workspace/changes', 8, data);
  const p = new PresentationProjector().project(input);
  assert.equal(p.kind, 'workspace_changes');
  assert.deepEqual(p.payload, data);
  assert.equal(p.seq, 8);
});

test('A1/A2 keep event count, seq and envelope in snapshot fold and product projector', () => {
  const events = [
    event('workspace/changes', 2, { turn: 2 }),
    event('system/message', 0, { message: { content: [{ type: 'text', text: 'system' }] } }),
    event('developer/message', 1, { message: { content: [{ type: 'text', text: 'developer' }] } }),
  ];
  for (const projected of [foldSessionEvents(events), new PresentationProjector().fold(events)]) {
    assert.equal(projected.length, 3);
    assert.deepEqual(projected.map((p) => p.seq), [0, 1, 2]);
    assert.deepEqual(projected.map((p) => p.kind), ['system_message', 'developer_message', 'workspace_changes']);
    assert.deepEqual(projected.map((p) => p.time), [1234, 1234, 1234]);
    assert.deepEqual(projected.map((p) => p.sourceEventSeqs), [[0], [1], [2]]);
  }
});

test('A2 tripwire: fold is local-only and has no HTTP or changes-summary calls', () => {
  const source = readFileSync(new URL('../../src/event-fold.ts', import.meta.url), 'utf8');
  assert.doesNotMatch(source, /(?:from|import\s*\()\s*['"](?:node:)?(?:http|https|undici|axios|node-fetch)|\bfetch\s*\(|getChangesSummary\s*\(/);
});

test('A3 preserves unknown vocabulary and text/message/summary or nontext payload verbatim', () => {
  const payloads: JsonValue[] = [{ text: 'Readable text' }, { message: 'Readable message' }, { summary: 'Readable summary' }, { n: 7 }];
  for (const data of payloads) {
    const p = new PresentationProjector().project(event('extension/readable', 11, data));
    assert.equal(p.kind, 'extension/readable');
    assert.deepEqual(p.payload, data);
    assert.equal(p.seq, 11);
  }
});

// 这两条把独立验证点出的回归缝隙钉住：既有角色正文用例全是短 ASCII（CJK/
// emoji/超长内容可被悄悄删掉而不红），既有 workspace/changes 用例只用 turn 9
// （TS 层把回合号固定成 9 也不会红）。

test('GAP-1 A1 keeps CJK, emoji, combining marks and long text byte-for-byte', () => {
  const cjk = '系统提示：请只读不改。';
  const emoji = '👩‍🔬🧪';
  const combining = 'e\u0301a\u0300';
  const long = 'x'.repeat(4096);
  const data = {
    turn: 1,
    step: 0,
    message: {
      id: 'msg-unicode',
      role: 'system',
      source: { kind: 'fixture' },
      content: [
        { type: 'text', text: cjk },
        { type: 'text', text: emoji },
        { type: 'text', text: combining },
        { type: 'text', text: long },
      ],
    },
  };
  const projected = new PresentationProjector().project(event('system/message', 3, data));
  const payload = projected.payload as { text: string };
  assert.equal(payload.text, `${cjk}${emoji}${combining}${long}`, '多字节内容必须逐字保留（不得被 ASCII 化或截断）');
  assert.ok(payload.text.includes('👩‍🔬'), 'ZWJ emoji 不得被拆散');
  assert.equal(payload.text.length, cjk.length + emoji.length + combining.length + long.length);
});

test('GAP-2 A2 preserves the real turn verbatim instead of coercing it to a constant', () => {
  // 一个非 9 的合法回合：任何「把 turn 固定/夹取成某个常数」的回归都会红。
  for (const turn of [0, 4, 17, 9001, Number.MAX_SAFE_INTEGER]) {
    const data = { turn, files: ['DO-NOT-LIST'], count: 3, summary: 'DO-NOT-CLAIM' };
    const projected = new PresentationProjector().project(event('workspace/changes', 5, data));
    assert.equal(projected.kind, 'workspace_changes');
    assert.deepEqual(projected.payload, data, `turn=${turn} 必须原样保留`);
    assert.equal((projected.payload as { turn: number }).turn, turn);
  }
});
