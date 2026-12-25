import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { Context, Logger } from '@deepseek-ai/cordis';
import { handleAction } from '../src/index.js';
import { EventBatcher } from '../src/batcher.js';
import { SubmitLane } from '../src/runtime/submit-lane.js';
import type { RuntimeState } from '../src/runtime/state.js';
import type { PluginConfig } from '../src/types.js';
import { adoptLegacyWindow, bindTestWindow, windowOf } from './helpers/window.js';

// Full action dispatcher → lifecycle → visible diagnostic, with cancellation
// held open to prove ready/ingress terminate before any asynchronous teardown.
test('fatal stops ready and pending pushes before teardown, then visibly exits with failure', { timeout: 5000 }, async (t) => {
  const errors: string[] = [];
  const order: string[] = [];
  const visible: string[] = [];
  let pushes = 0;
  let exitCode: number | undefined;
  let listenerClosed = false;
  let releaseIdle!: () => void;
  let finishExit!: () => void;
  const idle = new Promise<void>((resolve) => { releaseIdle = resolve; });
  const exited = new Promise<void>((resolve) => { finishExit = resolve; });
  t.mock.method(process.stderr, 'write', (line: string) => {
    order.push('visible'); visible.push(String(line)); return true;
  });
  const logger = { info() {}, warn() {}, debug() {}, error(line: string) { errors.push(line); } } as unknown as Logger;
  const batcher = new EventBatcher(() => { pushes++; }, 1, logger);
  const state = {
    disposed: false, inputStopped: false, tuiReady: true, batcher, sessions: null,
    native: { dispose() { order.push('terminal-returned'); } },
    handle: { agent: { cancel() { order.push('cancel'); }, whenIdle: () => idle } },
    submitLane: new SubmitLane(),
    disposeListener() { listenerClosed = true; },
  } as unknown as RuntimeState;
  adoptLegacyWindow(state);
  const ctx = { get: (key: string) => key === 'appExit' ? (code: number) => {
    exitCode = code; finishExit();
  } : undefined } as unknown as Context;
  const config = {} as PluginConfig;
  const fatal = { type: 'fatal' as const, text: 'injected draw failure', values: { stage: 'run_tui', kind: 'BrokenPipe' } };
  try {
    batcher.push({ seq: 0, kind: 'user_message', payload: { content: 'pending' } });
    handleAction(ctx, config, state, logger, fatal);
    assert.equal(state.tuiReady, false);
    assert.equal(state.inputStopped, true);
    assert.equal(state.native, null);
    assert.equal(listenerClosed, true);
    assert.equal(exitCode, undefined, 'agent cleanup is still held open');
    assert.ok(order.indexOf('terminal-returned') < order.indexOf('visible'));
    assert.match(visible.join(''), /fatal \(run_tui\/BrokenPipe\): injected draw failure/);
    batcher.flush();
    batcher.close();
    await new Promise((resolve) => setTimeout(resolve, 15));
    assert.equal(pushes, 0, 'no flush or retry after fatal');
    handleAction(ctx, config, state, logger, fatal);
    assert.equal(visible.length, 1, 'late callbacks cannot revive the UI or repeat fatal');
    releaseIdle();
    await exited;
    assert.equal(exitCode, 1);
    assert.match(errors.join(''), /injected draw failure/);
  } finally {
    releaseIdle();
    batcher.stop();
  }
});
