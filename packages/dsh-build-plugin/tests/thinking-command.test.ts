/**
 * `/settings` no longer owns the Thinking collapse
 * row; `/thinking on|off` is a user-level setting only.
 *
 * Pins:
 * - the settings payload no longer carries `thinkingCollapsed`;
 * - `ConfigStore` reads only the raw user layer (project/session legacy values
 *   and the schema default never masquerade as a user choice);
 * - `on` = expanded, `off` = collapsed, persisted through one user write;
 * - save failure / revision conflict / host drop never report success;
 * - `/thinking` is discoverable from normal input (registry description/hint)
 *   and bare usage names the current state and both choices.
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';

import { ConfigStore, buildSettingsPickerPayload, resolveThinkingDefaultFromRead } from '../src/config/scopes.js';
import { UserSettingsLayer, watchUserSettings } from '../src/config/user-settings.js';
import {
  buildDisplayConfigPayload,
  thinkingDefaultFromUser,
} from '../src/config/schema.js';
import { resolveDisplayEffective } from '../src/config/display-catalog.js';
import { CommandBridge } from '../src/commands.js';
import type { CommandRuntimeLike, ThinkingCommandOutcome } from '../src/commands.js';
import { runThinkingCommand } from '../src/actions.js';
import { unbindChatWindow } from '../src/runtime/live-entry.js';
import { ThinkingSetting } from '../src/config/thinking-setting.js';
import { setUiLocale, t } from '../src/i18n.js';
import type { Context, Logger } from '@deepseek-ai/cordis';
import type { PresentationEvent, PluginConfig, TuiAction } from '../src/types.js';
import type { RuntimeState } from '../src/runtime/state.js';
import { SubmitLane } from '../src/runtime/submit-lane.js';
import { SubmissionQueueProjection } from '../src/runtime/submission-queue.js';
import { AgentTransitionCoordinator } from '../src/runtime/agent-transition.js';
import { adoptLegacyWindow, bindTestWindow, windowOf } from './helpers/window.js';

setUiLocale('zh');

function loggerStub(): Logger {
  return { info: () => {}, warn: () => {}, error: () => {}, debug: () => {} } as unknown as Logger;
}

function userScope(raw: Record<string, unknown> | undefined, writes: Array<Record<string, unknown>> = []) {
  return {
    get: () => ({ thinkingCollapsed: true, ...(raw ?? {}) }),
    readUserSection: () => raw,
    update: async (patch: object) => {
      writes.push(patch as Record<string, unknown>);
    },
  };
}

test('settings picker no longer carries the Thinking collapse row', () => {
  const payload = buildSettingsPickerPayload({
    values: { language: 'zh', startupMode: 'fullscreen', sessionStartup: 'claim', jobOutputThrottle: '1s' },
    scope: 'user',
    revision: 1,
  });
  assert.equal((payload.fields as Array<{ id: string }>).some((field) => field.id === 'thinkingCollapsed'), false);
  assert.deepEqual(
    payload.fields.map((field) => field.id),
    ['language', 'theme', 'startupMode', 'sessionStartup', 'jobOutputThrottle'],
  );
});

test('user-only read: absent raw user value stays auto even with legacy project/session/default values', async () => {
  const writes: Array<Record<string, unknown>> = [];
  // `get()` mirrors the resolved defaults (schema default true); the raw user
  // section is the only authority for the new control.
  const store = new ConfigStore(userScope(undefined, writes), () => '/tmp');
  assert.deepEqual(store.thinkingUserRead(), { status: 'unset' });
  assert.equal(thinkingDefaultFromUser(undefined), 'auto');

  // Legacy session memory / project file values are ignored by this control.
  store.applyScalarSettings({ showTimeline: true }, 'session');
  assert.deepEqual(store.thinkingUserRead(), { status: 'unset' });

  const legacy = new ConfigStore(userScope({ thinkingCollapsed: true }), () => '/tmp');
  assert.deepEqual(legacy.thinkingUserRead(), { status: 'set', collapsed: true });
  assert.equal(thinkingDefaultFromUser(true), 'collapsed');
  const expanded = new ConfigStore(userScope({ thinkingCollapsed: false }), () => '/tmp');
  assert.deepEqual(expanded.thinkingUserRead(), { status: 'set', collapsed: false });
  assert.equal(thinkingDefaultFromUser(false), 'expanded');
});

test('unreadable user read keeps the last known default; unset means auto', () => {
  assert.equal(resolveThinkingDefaultFromRead({ status: 'set', collapsed: true }, 'expanded'), 'collapsed');
  assert.equal(resolveThinkingDefaultFromRead({ status: 'set', collapsed: false }, 'collapsed'), 'expanded');
  assert.equal(resolveThinkingDefaultFromRead({ status: 'unset' }, 'collapsed'), 'auto');
  assert.equal(resolveThinkingDefaultFromRead({ status: 'unreadable' }, 'expanded'), 'expanded');
  assert.equal(resolveThinkingDefaultFromRead({ status: 'unreadable' }, 'auto'), 'auto');
});

test('read failure is unreadable, never silently reported as auto', () => {
  const throwing = {
    get: () => ({}),
    readUserSection: () => {
      throw new Error('describe unavailable');
    },
    update: async () => {},
  };
  const store = new ConfigStore(throwing, () => '/tmp');
  assert.deepEqual(store.thinkingUserRead(), { status: 'unreadable' });

  const noSeam = new ConfigStore({ get: () => ({}), update: async () => {} }, () => '/tmp');
  assert.deepEqual(noSeam.thinkingUserRead(), { status: 'unreadable' });
});

test('display_config carries a tri-state thinking default with an explicit revision', () => {
  const effective = resolveDisplayEffective([{ preset: 'default' }]);
  for (const value of ['auto', 'expanded', 'collapsed'] as const) {
    const payload = buildDisplayConfigPayload(effective, value);
    assert.deepEqual(payload.thinking, { default: value, revision: 0 });
    assert.equal('thinkingCollapsed' in payload.minimal, false);
  }
  const explicit = buildDisplayConfigPayload(effective, 'collapsed', false, 7);
  assert.equal(explicit.thinking.revision, 7, 'an explicit /thinking revision rides the snapshot');
});

function thinkingState(overrides: Partial<RuntimeState> = {}): RuntimeState {
  const native = { startTui: () => {}, pushEvents: () => {}, dispose: () => {} };
  const state = {
    disposed: false,
    configStore: null,
    recomputeConfigs: null,
    thinkingDefault: 'auto',
    thinkingRevision: 0,
    thinkingSetting: null,
    native,
    tuiReady: true,
    submitLane: new SubmitLane(),
    queueSubmission: new SubmissionQueueProjection(),
    transitionCoordinator: new AgentTransitionCoordinator(),
    ...overrides,
  } as unknown as RuntimeState;
  adoptLegacyWindow(state);
  return state;
}

function wireThinking(scope: {
  get(): unknown;
  readUserSection?(): Record<string, unknown> | undefined;
  update(patch: object): Promise<void>;
}, watchdogMs?: number): { setting: ThinkingSetting; state: RuntimeState } {
  const setting = new ThinkingSetting(scope, loggerStub(), watchdogMs);
  const state = thinkingState({
    thinkingSetting: setting,
    recomputeConfigs: () => {
      state.thinkingDefault = setting.project();
      state.thinkingRevision = setting.currentRevision;
    },
  });
  setting.setOnChange(() => state.recomputeConfigs?.());
  return { setting, state };
}

function rawScope(initial?: boolean): {
  raw: { value: Record<string, unknown> | undefined };
  writes: Array<Record<string, unknown>>;
  scope: {
    get(): unknown;
    readUserSection(): Record<string, unknown> | undefined;
    update(patch: object): Promise<void>;
  };
} {
  const raw: { value: Record<string, unknown> | undefined } = {
    value: initial === undefined ? undefined : { thinkingCollapsed: initial },
  };
  const writes: Array<Record<string, unknown>> = [];
  return {
    raw,
    writes,
    scope: {
      get: () => ({ thinkingCollapsed: true, ...(raw.value ?? {}) }),
      readUserSection: () => raw.value,
      update: async (patch: object) => {
        writes.push(patch as Record<string, unknown>);
        raw.value = { ...(raw.value ?? {}), ...(patch as Record<string, unknown>) };
      },
    },
  };
}

test('/thinking on/off commits through the user-level coordinator and advances revision', async () => {
  const { raw, writes, scope } = rawScope();
  const { state } = wireThinking(scope);

  const off = await runThinkingCommand(state, loggerStub(), 'off');
  assert.deepEqual(off, { status: 'applied', text: t('cmd.thinking.off') });
  assert.deepEqual(writes, [{ thinkingCollapsed: true }]);
  assert.deepEqual(raw.value, { thinkingCollapsed: true });
  assert.equal(state.thinkingDefault, 'collapsed');
  assert.equal(state.thinkingRevision, 1);

  const on = await runThinkingCommand(state, loggerStub(), 'on');
  assert.deepEqual(on, { status: 'applied', text: t('cmd.thinking.on') });
  assert.equal(state.thinkingDefault, 'expanded');
  assert.equal(state.thinkingRevision, 2);

  // Explicit same-value commands still advance the revision so Rust re-applies.
  const onAgain = await runThinkingCommand(state, loggerStub(), 'on');
  assert.deepEqual(onAgain, { status: 'applied', text: t('cmd.thinking.on') });
  assert.equal(state.thinkingRevision, 3);
});

test('/thinking fails closed when the user lane cannot be read before writing', async () => {
  let writes = 0;
  const { state } = wireThinking({
    get: () => ({}),
    readUserSection: () => {
      throw new Error('describe unavailable');
    },
    update: async () => {
      writes += 1;
    },
  });
  const outcome = await runThinkingCommand(state, loggerStub(), 'on');
  assert.equal(outcome.status, 'rejected');
  assert.equal(outcome.text, t('cmd.thinking.read_failed'));
  assert.equal(writes, 0);
});

test('/thinking returns busy while the single write is unsettled', async () => {
  let release: (() => void) | undefined;
  let raw: Record<string, unknown> | undefined;
  const { state } = wireThinking({
    get: () => ({ thinkingCollapsed: true }),
    readUserSection: () => raw,
    update: () => new Promise<void>((resolve) => {
      release = () => {
        raw = { thinkingCollapsed: true };
        resolve();
      };
    }),
  });
  const first = runThinkingCommand(state, loggerStub(), 'off');
  await new Promise((resolve) => setTimeout(resolve, 0));
  const second = await runThinkingCommand(state, loggerStub(), 'on');
  assert.equal(second.status, 'rejected');
  assert.equal(second.text, t('cmd.thinking.busy'));
  release!();
  assert.equal((await first).status, 'applied');
});

test('/thinking silent host drop is a failure with no UI change', async () => {
  const { scope } = rawScope();
  const original = scope.update;
  scope.update = async () => {
    // Host returns successfully but does not apply the patch.
    await original({});
  };
  const { state } = wireThinking(scope);
  const outcome = await runThinkingCommand(state, loggerStub(), 'off');
  assert.equal(outcome.status, 'rejected');
  assert.equal(outcome.outcome, 'error');
  assert.equal(outcome.text, t('cmd.thinking.failed'));
  assert.equal(state.thinkingDefault, 'auto');
  assert.equal(state.thinkingRevision, 0);
});

test('/thinking a write error is never promoted to success by an equal readback', async () => {
  const { raw, scope } = rawScope();
  scope.update = async (patch: object) => {
    raw.value = patch as Record<string, unknown>;
    throw new Error('host failed after partial commit');
  };
  const { state } = wireThinking(scope);
  const outcome = await runThinkingCommand(state, loggerStub(), 'off');
  assert.equal(outcome.status, 'rejected');
  assert.equal(outcome.outcome, 'warning');
  assert.equal(outcome.text, t('cmd.thinking.write_error_unattributed'));
  assert.equal(state.thinkingDefault, 'collapsed', 'the actual/external value is projected');
  assert.equal(state.thinkingRevision, 0, 'this failed attempt never advances revision');
});

test('/thinking write error without persistence reports failure and keeps the actual state', async () => {
  const { scope } = rawScope();
  scope.update = async () => {
    throw new Error('refused');
  };
  const { state } = wireThinking(scope);
  const outcome = await runThinkingCommand(state, loggerStub(), 'off');
  assert.equal(outcome.status, 'rejected');
  assert.equal(outcome.outcome, 'warning');
  assert.equal(outcome.text, t('cmd.thinking.write_error_unattributed'));
  assert.equal(state.thinkingDefault, 'auto');
  assert.equal(state.thinkingRevision, 0);
});

test('/thinking SETTINGS_CONFLICT with the value already at target reports conflict, not applied', async () => {
  const { raw, scope } = rawScope(true);
  scope.update = async () => {
    throw Object.assign(new Error('refused'), { code: 'SETTINGS_CONFLICT' });
  };
  const { state } = wireThinking(scope);
  state.recomputeConfigs?.();
  assert.equal(state.thinkingDefault, 'collapsed');
  // The failure path must not claim a refresh: projection itself can throw.
  bindTestWindow(state, { recomputeConfigs: () => {
    throw new Error('projection failed');
  } });
  const outcome = await runThinkingCommand(state, loggerStub(), 'off');
  assert.equal(outcome.status, 'rejected');
  assert.equal(outcome.outcome, 'error');
  assert.equal(outcome.text, t('cmd.thinking.conflict'));
  assert.deepEqual(raw.value, { thinkingCollapsed: true }, 'the pre-existing value is untouched');
  assert.equal(state.thinkingDefault, 'collapsed');
  assert.equal(state.thinkingRevision, 0, 'a conflicted no-op must not bump revision or reset manual folds');
});

test('/thinking conflict while an external update moved the value reports external latest, no write claim', async () => {
  const { raw, scope } = rawScope(false);
  scope.update = async () => {
    raw.value = { thinkingCollapsed: true }; // concurrent external write wins
    throw Object.assign(new Error('refused'), { code: 'SETTINGS_CONFLICT' });
  };
  const { state } = wireThinking(scope);
  state.recomputeConfigs?.();
  assert.equal(state.thinkingDefault, 'expanded');
  const outcome = await runThinkingCommand(state, loggerStub(), 'off');
  assert.equal(outcome.status, 'rejected');
  assert.equal(outcome.outcome, 'error');
  assert.equal(outcome.text, t('cmd.thinking.conflict'));
  assert.equal(state.thinkingDefault, 'collapsed', 'UI reflects the external latest value');
  assert.equal(state.thinkingRevision, 0, 'the failed command did not advance revision');
});

test('/thinking partial-write failure with an unreadable user lane stays neutral and does not claim refresh', async () => {
  let reads = 0;
  const { scope } = rawScope();
  scope.readUserSection = () => {
    reads += 1;
    if (reads === 1) return undefined;
    throw new Error('describe unavailable after write');
  };
  scope.update = async () => {
    // The host may have partially written, but the lane is now unreadable.
    throw new Error('host failed after partial commit');
  };
  const { setting, state } = wireThinking(scope);
  const outcome = await runThinkingCommand(state, loggerStub(), 'off');
  assert.equal(outcome.status, 'rejected');
  assert.equal(outcome.outcome, 'warning');
  assert.equal(outcome.text, t('cmd.thinking.write_error_unattributed'));
  assert.equal(state.thinkingDefault, 'auto', 'no unverified value is projected');
  assert.equal(state.thinkingRevision, 0);
  assert.equal(setting.currentRevision, 0);
});

test('/thinking unattributable concurrent change projects the external value without claiming success', async () => {
  const { raw, scope } = rawScope(false);
  scope.update = async () => {
    raw.value = { thinkingCollapsed: true };
    throw new Error('host failed');
  };
  const { state } = wireThinking(scope);
  state.recomputeConfigs?.();
  const outcome = await runThinkingCommand(state, loggerStub(), 'off');
  assert.equal(outcome.status, 'rejected');
  assert.equal(outcome.outcome, 'warning');
  assert.equal(outcome.text, t('cmd.thinking.write_error_unattributed'));
  assert.equal(state.thinkingDefault, 'collapsed');
  assert.equal(state.thinkingRevision, 0);
});

test('/thinking unconfirmed readback waits for a later host event and recovers without an early UI change', async () => {
  let reads = 0;
  let raw: Record<string, unknown> | undefined;
  const { setting, state } = wireThinking({
    get: () => ({ thinkingCollapsed: true }),
    readUserSection: () => {
      reads += 1;
      if (reads === 1) return undefined;
      if (reads === 2) throw new Error('describe temporarily unavailable');
      return raw;
    },
    update: async (patch: object) => {
      raw = patch as Record<string, unknown>;
    },
  });
  const outcome = await runThinkingCommand(state, loggerStub(), 'off');
  assert.equal(outcome.status, 'rejected');
  assert.equal(outcome.outcome, 'warning');
  assert.equal(outcome.text, t('cmd.thinking.unconfirmed'));
  assert.equal(state.thinkingDefault, 'auto', 'no early UI change');
  assert.equal(setting.hasPendingWrite, true);

  // A later document-updated (or a new command) recovers the settled write.
  setting.reconcile();
  assert.equal(state.thinkingDefault, 'collapsed');
  assert.equal(state.thinkingRevision, 1);
  assert.equal(setting.hasPendingWrite, false);
});

test('/thinking pending write does not lose a concurrent language update and direct recompute cannot bypass it', async () => {
  let release: (() => void) | undefined;
  let raw: Record<string, unknown> | undefined;
  let liveLanguage = 'en';
  const listeners = new Set<(...args: unknown[]) => void>();
  const ctx = {
    on: (event: string, fn: (...args: unknown[]) => void) => {
      if (event === 'settings/document-updated') listeners.add(fn);
      return () => listeners.delete(fn);
    },
  } as unknown as Context;
  const { setting, state } = wireThinking({
    get: () => ({ thinkingCollapsed: true }),
    readUserSection: () => raw,
    update: () => new Promise<void>((resolve) => {
      for (const listener of listeners) listener('dsh-build', 2);
      release = () => {
        raw = { thinkingCollapsed: true };
        resolve();
      };
    }),
  });
  const projections: Array<{ language: string; thinking: string }> = [];
  const dispose = watchUserSettings(ctx, () => {
    liveLanguage = 'zh';
    state.recomputeConfigs?.();
    projections.push({ language: liveLanguage, thinking: state.thinkingDefault });
  });
  const first = runThinkingCommand(state, loggerStub(), 'off');
  await new Promise((resolve) => setTimeout(resolve, 0));

  // Direct recompute from another action, while the thinking write is pending.
  state.recomputeConfigs?.();
  assert.equal(state.thinkingDefault, 'auto', 'unverified thinking is held at the last committed value');
  assert.ok(
    projections.some((row) => row.language === 'zh' && row.thinking === 'auto'),
    'concurrent language is projected while thinking is pending',
  );

  release!();
  assert.equal((await first).status, 'applied');
  dispose();
  assert.equal(state.thinkingDefault, 'collapsed');
  assert.equal(state.thinkingRevision, 1);
});

test('/thinking pending write survives a session rebind and commits to the new projection', async () => {
  let release: (() => void) | undefined;
  let raw: Record<string, unknown> | undefined;
  const { setting, state } = wireThinking({
    get: () => ({ thinkingCollapsed: true }),
    readUserSection: () => raw,
    update: () => new Promise<void>((resolve) => {
      release = () => {
        raw = { thinkingCollapsed: true };
        resolve();
      };
    }),
  });
  let newProjections = 0;
  const first = runThinkingCommand(state, loggerStub(), 'off');
  await new Promise((resolve) => setTimeout(resolve, 0));
  // Simulate rebind: the coordinator is user-level, not owned by the old
  // session; the new window's projector is installed and must receive the
  // committed value after the old write settles.
  bindTestWindow(state, { recomputeConfigs: () => {
    newProjections += 1;
    state.thinkingDefault = setting.project();
    state.thinkingRevision = setting.currentRevision;
  } });
  release!();
  assert.equal((await first).status, 'applied');
  assert.ok(newProjections >= 1);
  assert.equal(state.thinkingDefault, 'collapsed');
  assert.equal(state.thinkingRevision, 1);
});

test('real unbind keeps the user-level pending write owned by its token', async () => {
  let release: (() => void) | undefined;
  let raw: Record<string, unknown> | undefined;
  const { setting, state } = wireThinking({
    get: () => ({ thinkingCollapsed: true }),
    readUserSection: () => raw,
    update: () => new Promise<void>((resolve) => {
      release = () => {
        raw = { thinkingCollapsed: true };
        resolve();
      };
    }),
  });
  const first = runThinkingCommand(state, loggerStub(), 'off');
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.equal(setting.hasPendingWrite, true);
  bindTestWindow(state, { session: { id: 'session-a' } as unknown as RuntimeState['session'] });
  // Real lifecycle unbind: it clears the window mirror/configStore but must not
  // clear/re-own the user-level thinking write.
  unbindChatWindow(state, {
    sessionId: 'session-a',
    disposeQueueWatch: null,
    disposeVisibilityWatch: null,
    disposeAdaptersWatch: null,
    disposePermissionCatalogWatch: null,
    workSurfaces: null,
    fileReferenceQuery: null,
    disposeCommands: null,
  } as unknown as Parameters<typeof unbindChatWindow>[1]);
  assert.equal(setting.hasPendingWrite, true, 'unbind leaves the user-level write pending');
  assert.equal(state.configStore, null);
  release!();
  const outcome = await first;
  assert.equal(outcome.status, 'applied');
  assert.equal(setting.current, 'collapsed');
  assert.equal(setting.currentRevision, 1);
});

test('a timed-out host write stays unsettled, rejects overlap, and commits when it finally settles', async () => {
  let raw: Record<string, unknown> | undefined;
  let release: (() => void) | undefined;
  let writes = 0;
  const { setting, state } = wireThinking(
    {
      get: () => ({ thinkingCollapsed: true }),
      readUserSection: () => raw,
      update: (patch: object) => {
        writes += 1;
        if (writes === 1) {
          return new Promise<void>((resolve) => {
            release = () => {
              raw = { ...(raw ?? {}), ...(patch as Record<string, unknown>) };
              resolve();
            };
          });
        }
        raw = { ...(raw ?? {}), ...(patch as Record<string, unknown>) };
        return Promise.resolve();
      },
    },
    20,
  );
  const first = runThinkingCommand(state, loggerStub(), 'off');
  await new Promise((resolve) => setTimeout(resolve, 40));
  const timedOut = await first;
  assert.equal(timedOut.status, 'rejected');
  assert.equal(timedOut.text, t('cmd.thinking.write_pending'));
  assert.equal(setting.writeUnsettled, true);

  // The host write is still genuinely unresolved: another command must not
  // overlap it, even after the timeout notice.
  const overlapping = await runThinkingCommand(state, loggerStub(), 'on');
  assert.equal(overlapping.text, t('cmd.thinking.write_pending'));
  assert.equal(writes, 1, 'no second host write while the first is unsettled');

  release!();
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.equal(setting.writeUnsettled, false);
  assert.equal(setting.current, 'collapsed');
  assert.equal(setting.currentRevision, 1);
  assert.equal(state.thinkingDefault, 'collapsed');

  // After the old write actually settled, a new command is allowed.
  const next = await runThinkingCommand(state, loggerStub(), 'on');
  assert.equal(next.status, 'applied');
  assert.equal(setting.current, 'expanded');
  assert.equal(setting.currentRevision, 2);
});

test('/thinking saved write with a throwing projection reports refresh failure, not a command reject', async () => {
  const { scope } = rawScope();
  const { setting, state } = wireThinking(scope);
  bindTestWindow(state, { recomputeConfigs: () => {
    throw new Error('projection failed');
  } });
  setting.setOnChange(() => state.recomputeConfigs?.());
  const outcome = await runThinkingCommand(state, loggerStub(), 'off');
  assert.equal(outcome.status, 'applied');
  assert.equal(outcome.outcome, 'warning');
  assert.equal(outcome.text, t('cmd.thinking.refresh_failed'));
  assert.equal(setting.current, 'collapsed');
  assert.equal(setting.currentRevision, 1);
  // Event-driven reconcile must also contain projection errors.
  assert.doesNotThrow(() => setting.reconcile());
});

test('synchronous document-updated re-entry during finalize keeps the inner projection failure', async () => {
  let raw: Record<string, unknown> | undefined;
  let reentered = false;
  const listeners = new Set<(...args: unknown[]) => void>();
  const ctx = {
    on: (event: string, fn: (...args: unknown[]) => void) => {
      if (event === 'settings/document-updated') listeners.add(fn);
      return () => listeners.delete(fn);
    },
  } as unknown as Context;
  const setting = new ThinkingSetting(
    {
      get: () => ({ thinkingCollapsed: true }),
      readUserSection: () => {
        if (!reentered && raw?.thinkingCollapsed === true) {
          reentered = true;
          // Mirrors host describe() emitting document-updated synchronously
          // from inside the finalize readback.
          for (const listener of listeners) listener('dsh-build', 2);
        }
        return raw;
      },
      update: async (patch: object) => {
        raw = { ...(raw ?? {}), ...(patch as Record<string, unknown>) };
      },
    },
    loggerStub(),
  );
  const state = thinkingState({
    thinkingSetting: setting,
    recomputeConfigs: () => {
      throw new Error('projection failed');
    },
  });
  setting.setOnChange(() => state.recomputeConfigs?.());
  const dispose = watchUserSettings(ctx, () => {
    setting.reconcile();
    try {
      state.recomputeConfigs?.();
    } catch {
      // The lifecycle listener also catches projection failures.
    }
  });
  const outcome = await runThinkingCommand(state, loggerStub(), 'off');
  dispose();
  assert.equal(reentered, true, 'the readback re-entered reconcile synchronously');
  assert.equal(outcome.status, 'applied');
  assert.equal(outcome.outcome, 'warning');
  assert.equal(
    outcome.text,
    t('cmd.thinking.refresh_failed'),
    'the inner projection failure is not overwritten by the outer finalize',
  );
  assert.equal(setting.current, 'collapsed');
  assert.equal(setting.currentRevision, 1);
});

test('/thinking dispose on exit invalidates a late write callback', async () => {
  let release: (() => void) | undefined;
  let raw: Record<string, unknown> | undefined;
  const { setting, state } = wireThinking({
    get: () => ({ thinkingCollapsed: true }),
    readUserSection: () => raw,
    update: () => new Promise<void>((resolve) => {
      release = () => {
        raw = { thinkingCollapsed: true };
        resolve();
      };
    }),
  });
  const first = runThinkingCommand(state, loggerStub(), 'off');
  await new Promise((resolve) => setTimeout(resolve, 0));
  setting.dispose();
  release!();
  const outcome = await first;
  assert.equal(outcome.status, 'rejected');
  assert.equal(outcome.text, t('cmd.thinking.superseded'));
  assert.equal(state.thinkingDefault, 'auto');
  assert.equal(state.thinkingRevision, 0);
});

test('/thinking without an explicit preference collapses first and then toggles', async () => {
  const { scope } = rawScope();
  const { state } = wireThinking(scope);
  assert.equal((await runThinkingCommand(state, loggerStub(), undefined)).text, t('cmd.thinking.off'));
  assert.equal(state.thinkingDefault, 'collapsed');
  assert.equal((await runThinkingCommand(state, loggerStub(), undefined)).text, t('cmd.thinking.on'));
  assert.equal(state.thinkingDefault, 'expanded');
});

test('/thinking registers with a hint and routes on/off/bare/invalid through the bridge', async () => {
  const registry = new Map<string, { name: string; description: string; input?: { hint: string }; handler: () => unknown }>();
  const runtime: CommandRuntimeLike = {
    list: () => [...registry.values()] as never,
    register: (def) => {
      registry.set(def.name, def as never);
      return () => registry.delete(def.name);
    },
    async execute(_agent, line: string) {
      const name = line.trim().split(' ')[0]!.slice(1);
      const def = registry.get(name);
      if (def === undefined) return undefined;
      await def.handler();
      return { commandId: `cmd-${name}`, result: { kind: 'success' } } as never;
    },
  };
  const calls: Array<'on' | 'off' | undefined> = [];
  const pushed: PresentationEvent[] = [];
  const bridge = new CommandBridge(
    (event) => pushed.push(event),
    () => {},
    {
      displayPickerEvent: () => ({ seq: 0xffffffff, kind: 'display_picker', payload: {}, control: true }),
      statusPickerEvent: () => ({ seq: 0xffffffff, kind: 'status_picker', payload: {}, control: true }),
      screenModeEvent: () => ({ seq: 0xffffffff, kind: 'screen_mode', payload: {}, control: true }),
      expandEvent: () => ({ seq: 0xffffffff, kind: 'expand', payload: {}, control: true }),
      rewindPickerEvent: () => ({ seq: 0xffffffff, kind: 'rewind_picker', payload: {}, control: true }),
      modelPickerEvent: () => ({ seq: 0xffffffff, kind: 'model_picker', payload: {}, control: true }),
      permissionPickerEvent: () => ({ seq: 0xffffffff, kind: 'permission_picker', payload: {}, control: true }),
      thinkingCommand: async (mode): Promise<ThinkingCommandOutcome> => {
        calls.push(mode);
        return mode === undefined
          ? { status: 'rejected', text: t('cmd.thinking.usage', { state: t('cmd.thinking.state.auto') }) }
          : { status: 'applied', text: mode === 'on' ? t('cmd.thinking.on') : t('cmd.thinking.off') };
      },
    },
  );
  const agent = { id: 'agent-1' } as never;
  bridge.install({ commands: runtime, on: () => () => false }, agent);
  const def = registry.get('thinking');
  assert.ok(def, 'thinking is in the same official registry');
  assert.equal(def!.input?.hint, 'on|off', 'normal-input completion advertises the choices');
  assert.equal(def!.description, t('cmd.thinking.desc'));
  const commands = pushed.find((event) => event.kind === 'commands');
  const dto = (commands?.payload as { commands: Array<{ name: string; submitBare?: boolean }> } | undefined)
    ?.commands.find((command) => command.name === 'thinking');
  assert.equal(dto?.submitBare, true, 'bare Enter submits /thinking immediately (no argument chain)');

  assert.equal((await bridge.execute({ commands: runtime }, agent, '/thinking')).kind, 'executed');
  assert.equal((await bridge.execute({ commands: runtime }, agent, '/thinking on')).kind, 'executed');
  assert.equal((await bridge.execute({ commands: runtime }, agent, '/thinking off')).kind, 'executed');
  const invalid = await bridge.execute({ commands: runtime }, agent, '/thinking maybe');
  assert.equal(invalid.kind, 'executed');
  assert.deepEqual(calls, [undefined, 'on', 'off']);
});

test('UserSettingsLayer reads the raw user section, never the resolved value', () => {
  const ctx = {
    settings: {
      describe: () => [
        {
          ns: 'dsh-build',
          revision: 1,
          value: { thinkingCollapsed: true },
          user: { thinkingCollapsed: false, language: 'en' },
        },
      ],
    },
  } as unknown as Context;
  const layer = new UserSettingsLayer(ctx, {} as unknown as PluginConfig);
  assert.deepEqual(layer.readUserSection(), { thinkingCollapsed: false, language: 'en' });
  const store = new ConfigStore(layer, () => '/tmp');
  assert.deepEqual(store.thinkingUserRead(), { status: 'set', collapsed: false }, 'explicit user false = expanded');

  const noUser = {
    settings: {
      describe: () => [{ ns: 'dsh-build', revision: 1, value: { thinkingCollapsed: true } }],
    },
  } as unknown as Context;
  const emptyLayer = new UserSettingsLayer(noUser, {} as unknown as PluginConfig);
  assert.equal(emptyLayer.readUserSection(), undefined);
  assert.deepEqual(new ConfigStore(emptyLayer, () => '/tmp').thinkingUserRead(), { status: 'unset' });

  const missing = {
    settings: {
      describe: () => [{ ns: 'other-entry', revision: 1, value: {} }],
    },
  } as unknown as Context;
  assert.throws(() => new UserSettingsLayer(missing, {} as unknown as PluginConfig).readUserSection());
  assert.deepEqual(
    new ConfigStore(new UserSettingsLayer(missing, {} as unknown as PluginConfig), () => '/tmp').thinkingUserRead(),
    { status: 'unreadable' },
    'a missing dsh-build descriptor is unreadable, not unset',
  );

  const failing = {
    settings: {
      describe: () => {
        throw new Error('describe unavailable');
      },
    },
  } as unknown as Context;
  assert.throws(() => new UserSettingsLayer(failing, {} as unknown as PluginConfig).readUserSection());
  assert.deepEqual(
    new ConfigStore(new UserSettingsLayer(failing, {} as unknown as PluginConfig), () => '/tmp').thinkingUserRead(),
    { status: 'unreadable' },
  );
});
