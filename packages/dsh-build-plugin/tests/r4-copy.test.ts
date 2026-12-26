import { test, type TestContext } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { setImmediate } from 'node:timers/promises';

import { copyTextAndReport } from '../src/lifecycle.js';
import { ClipboardLane } from '../src/runtime/clipboard.js';
import type { NativeBinding, PresentationEvent, TuiAction } from '../src/types.js';
import type { RuntimeState } from '../src/runtime/state.js';
import { copyTextForUser, handleAction } from '../src/index.js';

test('copy uses the platform command without a shell and forwards exact text', async () => {
  const calls: Array<{ command: string; args: string[]; input: string }> = [];
  const result = await copyTextForUser('原样\ntext', {
    platform: 'darwin',
    run: async (command, args, input) => {
      calls.push({ command, args, input });
      return true;
    },
  });
  assert.deepEqual(result, { kind: 'clipboard' });
  assert.deepEqual(calls, [{ command: 'pbcopy', args: [], input: '原样\ntext' }]);
});

test('Linux copy tries wl-copy first and falls back to xclip only on failure', async () => {
  const text = '原样\ntext';
  for (const succeeds of ['wl-copy', 'xclip']) {
    const calls: Array<{ command: string; args: string[]; input: string }> = [];
    const result = await copyTextForUser(text, {
      platform: 'linux',
      run: async (command, args, input) => {
        calls.push({ command, args, input });
        return command === succeeds;
      },
    });
    const expected = [{ command: 'wl-copy', args: [], input: text }];
    assert.deepEqual(result, { kind: 'clipboard' });
    assert.deepEqual(calls, succeeds === 'wl-copy' ? expected
      : [...expected, { command: 'xclip', args: ['-selection', 'clipboard'], input: text }]);
  }
});

test('copy fallback is recoverable, exact, and mode 0600', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'dsh-build-copy-test-'));
  try {
    const result = await copyTextForUser('fallback 内容', {
      platform: 'linux',
      run: async () => false,
      tempDir: dir,
    });
    assert.equal(result.kind, 'file');
    if (result.kind !== 'file') return;
    assert.equal(readFileSync(result.path, 'utf8'), 'fallback 内容');
    assert.equal(statSync(dirname(result.path)).mode & 0o777, 0o700);
    assert.equal(statSync(result.path).mode & 0o777, 0o600);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

function terminal() {
  const events: PresentationEvent[] = [];
  const native: NativeBinding = {
    startTui() {}, dispose() {}, pushEvents(batch) { events.push(...batch); },
  };
  return { events, native, connected: () => true };
}

function local(t: TestContext) {
  for (const key of ['PATH', 'SSH_CLIENT', 'SSH_CONNECTION', 'SSH_TTY', 'TMUX']) {
    const value = process.env[key];
    process.env[key] = '';
    t.after(() => { if (value !== undefined) process.env[key] = value; else delete process.env[key]; });
  }
}

test('slow local A holds manual B and a closed target never receives C', async t => {
  local(t);
  const lane = new ClipboardLane();
  const calls: string[] = [];
  let release = () => {};
  const slow = new Promise<void>(resolve => { release = resolve; });
  const options = { run: async (_: string, args: string[], text: string) => {
    calls.push(text);
    if (text === 'A') await slow;
    return true;
  } };
  const target = terminal();
  const a = lane.enqueue({ kind: 'selection', target, text: 'A', options });
  const b = lane.enqueue({ kind: 'manual', target, text: 'B', options });
  const c = lane.enqueue({ kind: 'selection', target: { ...target, connected: () => false }, text: 'C', options });
  assert.deepEqual(calls, ['A']);
  release();
  assert.deepEqual((await Promise.all([a, b, c])).map(result => result.kind), ['clipboard', 'clipboard', 'failed']);
  assert.deepEqual(calls, ['A', 'B']);
});

test('timeout fails waiting and new copies until the original writer actually exits', async t => {
  local(t);
  const lane = new ClipboardLane(15);
  let release = () => {};
  let calls = 0;
  const request = { kind: 'selection' as const, target: terminal(), text: 'a', options: {
    run: async () => {
      if (++calls === 1) await new Promise<void>(resolve => { release = resolve; });
      return true;
    },
  } };
  const a = lane.enqueue(request);
  const b = lane.enqueue(request);
  assert.equal((await a).kind, 'failed');
  assert.equal((await b).kind, 'failed');
  assert.equal((await lane.enqueue(request)).kind, 'failed');
  assert.equal(calls, 1);
  release();
  await setImmediate();
  assert.equal((await lane.enqueue(request)).kind, 'clipboard');
});

function writeId(event?: PresentationEvent) {
  assert.equal(event?.kind, 'terminal_copy');
  const payload = event?.payload;
  assert.ok(payload && typeof payload === 'object' && 'requestId' in payload && typeof payload.requestId === 'string');
  return payload.requestId;
}

test('root selection ignores side routing, waits for exact terminal receipt, then retries the frozen text', async t => {
  local(t);
  process.env.TMUX = 'test';
  const { native, events } = terminal();
  const state = { native, tuiReady: true, activeSessionId: 'A' } as RuntimeState;
  const send = (action: TuiAction) => handleAction({} as never, { batchDelayMs: 0 }, state, {} as never, action);
  const selection = { type: 'selection-copy' as const, view: 'side/member/3', text: ' 中文 é\n ',
    sideWindow: { parent: 'stale', generation: 1 } };
  send({ ...selection, requestId: '3:1:1' });
  state.activeSessionId = 'B';
  send({ ...selection, requestId: '3:2:1', text: 'B' });
  const a = writeId(events[0]);
  const ack = (requestId: string) => send({ type: 'terminal-copy-result', requestId, status: 'sent' });
  ack('wrong');
  await setImmediate();
  assert.equal(events.length, 1);
  send({ type: 'terminal-copy-result', requestId: a, status: 'failed', reason: 'disabled' });
  await setImmediate();
  const b = writeId(events.filter(e => e.kind === 'terminal_copy')[1]);
  ack(a);
  await setImmediate();
  assert.equal(events.length, 3);
  ack(b);
  await setImmediate();
  send({ ...selection, requestId: '3:1:2' });
  const retry = writeId(events.at(-1));
  assert.notEqual(retry, a);
  assert.deepEqual(events.at(-1)?.payload, { requestId: retry, text: selection.text });
  ack(retry);
  await setImmediate();
  const results = events.filter(e => e.kind === 'copy_result');
  assert.equal(results[0]?.sessionId, 'A');
  assert.deepEqual(results.map(e => e.payload), [
    { requestId: '3:1:1', view: selection.view, ok: false, status: 'failed', reason: 'disabled' },
    ...['3:2:1', '3:1:2'].map(requestId => ({ requestId, view: selection.view, ok: true, status: 'sent', destination: 'sent' })),
  ]);
});

test('missing local command falls through to terminal, oversized or empty selection never writes a file', async t => {
  local(t);
  const lane = new ClipboardLane();
  const target = terminal();
  const dir = mkdtempSync(join(tmpdir(), 'dsh-selection-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const copy = (text: string) => lane.enqueue({ kind: 'selection', target, text,
    options: { run: async () => false, tempDir: dir } });
  const result = copy('A');
  await setImmediate();
  const requestId = writeId(target.events[0]);
  lane.receive(terminal().native, { type: 'terminal-copy-result', requestId, status: 'sent' });
  lane.receive(target.native, { type: 'terminal-copy-result', requestId, status: 'failed', reason: 'disabled' });
  assert.deepEqual(await result, { kind: 'failed', reason: 'disabled' });
  assert.equal((await copy('中'.repeat(25000))).kind, 'failed');
  assert.equal((await copy('')).kind, 'failed');
  assert.equal(target.events.length, 1);
  assert.deepEqual(readdirSync(dir), []);
});

test('real asynchronous helper receives exact bytes without blocking the next input', async t => {
  local(t);
  const dir = mkdtempSync(join(tmpdir(), 'dsh-helper-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  process.env.PATH = dir;
  writeFileSync(join(dir, 'pbcopy'), '#!/bin/sh\n/bin/sleep 0.05\n/bin/cat > "$0.out"\n', { mode: 0o700 });
  const copy = copyTextForUser(' 原文\n中 é ', { platform: 'darwin', tempDir: dir });
  await setImmediate();
  assert.deepEqual(readdirSync(dir), ['pbcopy']);
  assert.equal((await copy).kind, 'clipboard');
  assert.equal(readFileSync(join(dir, 'pbcopy.out'), 'utf8'), ' 原文\n中 é ');
});

test('late SSH receipt releases only its timed-out write, never the next attempt', async t => {
  local(t);
  process.env.SSH_CONNECTION = 'isolated';
  const lane = new ClipboardLane(20);
  const target = terminal();
  const copy = () => lane.enqueue({ kind: 'selection', target, text: 'A' });
  const first = copy();
  const id = writeId(target.events[0]);
  assert.equal((await first).kind, 'failed');
  assert.equal((await copy()).kind, 'failed');
  assert.equal(target.events.length, 1);
  const ack = (requestId: string) => lane.receive(target.native, { type: 'terminal-copy-result', requestId, status: 'sent' });
  ack(id);
  await setImmediate();
  const retry = copy();
  const second = writeId(target.events[1]);
  ack(id);
  lane.receive(target.native, { type: 'terminal-copy-result', requestId: second, status: 'failed', reason: 'closed' });
  assert.deepEqual(await retry, { kind: 'failed', reason: 'closed' });
});

test('Reader, turn and selection keep FIFO order and independent feedback after a side pane closes', async t => {
  local(t);
  process.env.TMUX = 'test';
  const { native, events } = terminal();
  const root = { native, tuiReady: true, activeSessionId: 'root' } as RuntimeState;
  const side = { native: terminal().native, sideParent: root, tuiReady: true, activeSessionId: 'side' } as RuntimeState;
  copyTextAndReport(root, { type: 'copy', text: 'reader', requestId: '7', scope: 'Reader' });
  copyTextAndReport(side, { type: 'copy', text: 'side turn', scope: 'turn 2' });
  copyTextAndReport(root, { type: 'selection-copy', text: 'B', view: 'side:3', requestId: '3:1:1' });
  side.disposed = true;
  for (const [index, text] of ['reader', 'side turn', 'B'].entries()) {
    const writes = events.filter(e => e.kind === 'terminal_copy');
    assert.equal(writes.length, index + 1);
    const requestId = writeId(writes[index]);
    assert.deepEqual(writes[index]?.payload, { requestId, text });
    handleAction({} as never, { batchDelayMs: 0 }, root, {} as never, { type: 'terminal-copy-result', requestId, status: 'sent' });
    await setImmediate();
  }
  assert.deepEqual(events.filter(e => e.kind === 'copy_result').map(e => e.payload), [
    { ok: true, destination: 'sent', status: 'sent', requestId: '7', scope: 'Reader' },
    { ok: true, destination: 'sent', status: 'sent', requestId: '3:1:1', view: 'side:3' },
  ]);
});
