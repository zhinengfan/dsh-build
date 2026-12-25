/**
 * the resolved display/status config must precede the durable replay in
 * BOTH bind paths, so every Minimal commit is created under the final items.
 * This pins the pure batch builder used by the rebind and direct-start paths.
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';

import { prependInitialConfig } from '../src/lifecycle.js';
import { displayPresetItems, resolveDisplayEffective } from '../src/config/display-catalog.js';
import { resolveStatusEffective } from '../src/config/status-catalog.js';
import type { RuntimeState } from '../src/runtime/state.js';
import type { PresentationEvent } from '../src/types.js';
import { adoptLegacyWindow, bindTestWindow, windowOf } from './helpers/window.js';

function durable(seq: number): PresentationEvent {
  return { seq, kind: 'user_message', payload: { content: `m${seq}` } };
}

function fakeState(): RuntimeState {
  return {
    displayEffective: { preset: 'default', items: displayPresetItems('default') },
    statusEffective: resolveStatusEffective([]),
    thinkingDefault: 'auto',
  } as unknown as RuntimeState;
}

test('S2: direct-start batch is [display_config, status_config, ...durable]', () => {
  const initial = [durable(0), durable(1)];
  const batch = prependInitialConfig(fakeState(), initial, 'session-1');
  assert.deepEqual(
    batch.map((event) => event.kind),
    ['display_config', 'status_config', 'user_message', 'user_message'],
  );
  assert.equal(batch[0]!.control, true);
  assert.equal(batch[1]!.control, true);
  assert.equal(batch[0]!.sessionId, 'session-1');
  assert.equal(batch[1]!.sessionId, 'session-1');
  const display = batch[0]!.payload as { preset?: string; items?: Record<string, boolean>; minimal?: { showTool?: boolean } };
  assert.equal(display.preset, 'default');
  assert.equal(display.items?.contextInjection, false, 'S2 default context is zero-row');
  assert.equal(display.items?.requestRoute, false);
  assert.equal(display.items?.unknownFallback, false);
  assert.equal(display.items?.messageClock, false);
  assert.equal(display.minimal?.showTool, true, 'legacy Minimal mapping still present and unchanged');
});

test('S2: rebind batch keeps config before durable and chat_start', () => {
  const reset: PresentationEvent = { seq: 0xffffffff, kind: 'session_reset', payload: {}, control: true };
  const chatStart: PresentationEvent = { seq: 0xffffffff, kind: 'chat_start', payload: {}, control: true };
  const batch = [reset, ...prependInitialConfig(fakeState(), [durable(3)], 'session-2'), chatStart];
  assert.deepEqual(
    batch.map((event) => event.kind),
    ['session_reset', 'display_config', 'status_config', 'user_message', 'chat_start'],
  );
  const firstDurable = batch.findIndex((event) => event.control !== true);
  assert.ok(batch.findIndex((event) => event.kind === 'display_config') < firstDurable, 'config precedes replay');
  assert.ok(batch.findIndex((event) => event.kind === 'status_config') < firstDurable);
  assert.ok(batch.findIndex((event) => event.kind === 'chat_start') > firstDurable, 'chat_start stays after replay');
});

test('S2: no resolved config means no invented config event', () => {
  const state = { displayEffective: null, statusEffective: null, thinkingDefault: 'auto' } as unknown as RuntimeState;
  assert.deepEqual(prependInitialConfig(state, [durable(0)], 's'), [durable(0)]);
});

test('S2: initial payload carries the real effective project/custom values, not defaults', () => {
  // Layered resolution as lifecycle.ts performs it: base/default < project
  // custom snapshot < session override. Locked ids are forced true.
  const displayEffective = resolveDisplayEffective([
    { preset: 'default' },
    { preset: 'custom', items: { contextInjection: true, requestRoute: true, unknownFallback: true, user: false } },
    { items: { contextInjection: false, messageClock: true } },
  ]);
  const statusEffective = resolveStatusEffective([
    { items: { workdir: true, turns: true, context: false } },
    { items: { turns: false, tokPerSec: true } },
  ]);
  const state = {
    displayEffective,
    statusEffective,
    thinkingDefault: 'expanded',
  } as unknown as RuntimeState;
  const batch = prependInitialConfig(state, [durable(0)], 'session-x');
  const display = batch[0]!.payload as {
    preset?: string;
    items?: Record<string, boolean>;
    minimal?: { showTool?: boolean };
    thinking?: { default?: string; revision?: number };
  };
  assert.equal(display.preset, 'custom');
  assert.equal(display.items?.contextInjection, false, 'session override wins');
  assert.equal(display.items?.requestRoute, true, 'custom layer survives');
  assert.equal(display.items?.unknownFallback, true);
  assert.equal(display.items?.messageClock, true);
  assert.equal(display.items?.user, true, 'locked item forced on');
  assert.equal(display.minimal?.showTool, true);
  assert.equal(display.thinking?.default, 'expanded');
  assert.equal(display.thinking?.revision, 0);
  const status = batch[1]!.payload as { items?: Record<string, boolean> };
  assert.equal(status.items?.turns, false, 'last status layer wins');
  assert.equal(status.items?.tokPerSec, true);
  assert.equal(status.items?.context, false);
  assert.equal(batch[2]!.kind, 'user_message', 'durable replay still after config');
});
