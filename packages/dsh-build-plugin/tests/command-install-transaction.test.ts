/**
 * transactional command installation.
 *
 * `CommandBridge.install` registers up to 37 commands (full option set). If
 * the host `commands.register` throws at ANY position, every resource already
 * acquired by THIS attempt must be owned and released immediately — including
 * positions inside multi-argument evaluation groups — while unrelated/foreign
 * registrations remain. The original host failure stays primary; rollback
 * cleanup diagnostics ride as its `cause` (non-Error/frozen host throws are
 * wrapped honestly, never mutated in place).
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { Agent } from '@deepseek-ai/dsh-agent';

import { CommandBridge } from '../src/commands.js';
import type { CommandBridgeOptions, CommandRuntimeLike } from '../src/commands.js';
import type { PresentationEvent } from '../src/types.js';

interface Registry {
  names: Set<string>;
  order: string[];
  registerCalls: number;
  disposeCalls: Map<string, number>;
  register(definition: { name: string }): () => void;
  list(agent?: unknown): Array<{ name: string; description: string }>;
}

function makeRegistry(options: {
  throwOn?: number;
  throwValue?: unknown;
  throwCause?: unknown;
  throwDisposeFor?: string;
  duplicateRefusing?: boolean;
  throwList?: boolean;
}): Registry {
  const names = new Set<string>();
  const order: string[] = [];
  const disposeCalls = new Map<string, number>();
  let registerCalls = 0;
  return {
    names,
    order,
    get registerCalls() { return registerCalls; },
    disposeCalls,
    register(definition: { name: string }): () => void {
      registerCalls += 1;
      if (options.throwOn !== undefined && registerCalls === options.throwOn) {
        const thrown = options.throwValue ?? new Error(`boom on ${definition.name}`);
        if (options.throwCause !== undefined && thrown instanceof Error) {
          (thrown as Error & { cause?: unknown }).cause = options.throwCause;
        }
        throw thrown;
      }
      if (options.duplicateRefusing === true && names.has(definition.name)) {
        throw new Error(`command "${definition.name}" is already registered`);
      }
      names.add(definition.name);
      order.push(definition.name);
      return () => {
        disposeCalls.set(definition.name, (disposeCalls.get(definition.name) ?? 0) + 1);
        if (options.throwDisposeFor === definition.name) {
          throw new Error(`dispose boom on ${definition.name}`);
        }
        names.delete(definition.name);
      };
    },
    list(): Array<{ name: string; description: string }> {
      if (options.throwList === true) throw new Error('list boom');
      return [...names].map((name) => ({ name, description: '' }));
    },
  };
}

function event(kind: string): PresentationEvent {
  return { seq: 0xffffffff, kind, payload: {}, control: true };
}

/** Every optional trigger is wired so the install reaches all 37 positions. */
function fullOptions(): CommandBridgeOptions {
  return {
    displayPickerEvent: () => event('display_picker'),
    statusPickerEvent: () => event('status_picker'),
    usageEvent: () => event('usage'),
    screenModeEvent: () => event('screen_mode'),
    transcriptEvent: () => event('transcript_request'),
    doctorEvent: () => event('doctor'),
    expandEvent: () => event('expand'),
    rewindPickerEvent: () => event('rewind_picker'),
    forkNow: () => 'started',
    jumpPickerEvent: () => event('jump_picker'),
    timelineToggleEvent: () => event('timeline_toggle'),
    modelPickerEvent: () => event('model_picker'),
    modelDirectSwitch: async () => ({ status: 'applied', text: '' } as never),
    effortCommand: async () => ({ status: 'applied', text: '' } as never),
    thinkingCommand: async () => ({ status: 'applied', text: '' } as never),
    permissionPickerEvent: () => event('permission_picker'),
    todoEvent: () => event('todo_open'),
    queueEvent: () => event('submission_queue_open'),
    tasksEvent: () => event('tasks_pane_open'),
    copyEvent: () => event('copy_request'),
    copyTurn: () => {},
    canSteer: true,
    openWorkspace: async () => {},
    resumeGuardHint: () => null,
    resumePickerEvent: async () => event('resume_picker'),
    newSession: () => {},
    settingsPickerEvent: () => event('settings_picker'),
    loginListingEvent: () => event('login_attempt'),
    loginBegin: () => 'started',
    logoutListingEvent: () => event('login_attempt'),
    logoutRun: async () => {},
    skillCatalogWarn: () => {},
  };
}

function makeCtx(
  registry: Registry,
  hooks: { onChange?: () => () => boolean } = {},
) {
  return {
    commands: registry as unknown as CommandRuntimeLike,
    on: hooks.onChange ?? (() => () => false),
  };
}

const agent = { id: 'agent-f1' } as Agent;
const bridge = (): CommandBridge => new CommandBridge(() => {}, () => {}, fullOptions());

test('F1: full-option positional sweep — a throw at every registration leaks nothing', () => {
  const probe = makeRegistry({});
  const probeBridge = bridge();
  const disposeProbe = probeBridge.install(makeCtx(probe), agent);
  const order = [...probe.order];
  disposeProbe();
  assert.equal(order.length, 37, `full option set must reach 37 registrations (actual ${order.length})`);

  for (let position = 1; position <= order.length; position += 1) {
    const registry = makeRegistry({ throwOn: position });
    registry.names.add('foreign-command');
    const candidate = bridge();
    assert.throws(
      () => candidate.install(makeCtx(registry), agent),
      /boom on/,
      `position ${position} (${order[position - 1]}) must throw`,
    );
    assert.deepEqual(
      [...registry.names].sort(),
      ['foreign-command'],
      `position ${position} (${order[position - 1]}) leaked ${JSON.stringify([...registry.names])}`,
    );
    for (const name of order.slice(0, position - 1)) {
      assert.equal(registry.disposeCalls.get(name), 1, `position ${position}: ${name} disposed exactly once`);
    }
  }
});

test('F1: a foreign name collision fails without releasing the foreign registration', () => {
  const registry = makeRegistry({ duplicateRefusing: true });
  registry.names.add('exit');
  const candidate = bridge();
  assert.throws(() => candidate.install(makeCtx(registry), agent), /already registered/);
  assert.deepEqual([...registry.names], ['exit'], 'foreign registration preserved and no attempt-owned name leaked');
});

test('a /workspace name collision preserves the host command and rolls back this bridge', () => {
  const registry = makeRegistry({ duplicateRefusing: true });
  registry.names.add('workspace');
  assert.throws(() => bridge().install(makeCtx(registry), agent), /already registered/);
  assert.deepEqual([...registry.names], ['workspace']);
});

test('F1: successful install/dispose releases every registration exactly once', () => {
  const registry = makeRegistry({});
  registry.names.add('foreign-command');
  const dispose = bridge().install(makeCtx(registry), agent);
  assert.equal(registry.order.length, 37);
  assert.equal(registry.order.filter(name => name === 'workspace').length, 1);
  assert.equal(registry.names.size, 38);
  dispose();
  assert.deepEqual([...registry.names], ['foreign-command'], 'dispose releases only this bridge registrations');
  for (const name of registry.order) {
    assert.equal(registry.disposeCalls.get(name), 1, `${name} disposed once`);
  }
  // Idempotent: a second dispose attempts nothing again.
  assert.doesNotThrow(() => dispose());
  for (const name of registry.order) {
    assert.equal(registry.disposeCalls.get(name), 1, `${name} not disposed twice`);
  }
});

test('F1: successful disposer attempts every undo, reports a throwing one once, and is idempotent', () => {
  const registry = makeRegistry({ throwDisposeFor: 'minimal' });
  const dispose = bridge().install(makeCtx(registry), agent);
  let thrown: unknown;
  assert.throws(() => dispose(), (error: unknown) => { thrown = error; return true; });
  assert.ok(thrown instanceof Error);
  assert.match(thrown.message, /command bridge cleanup failed/i);
  assert.match(thrown.message, /command "minimal"/);
  for (const name of registry.order) {
    assert.equal(registry.disposeCalls.get(name), 1, `${name} undo attempted exactly once`);
  }
  // The throwing undo could not remove minimal; the rest were removed.
  assert.deepEqual([...registry.names], ['minimal']);
  assert.doesNotThrow(() => dispose());
  for (const name of registry.order) {
    assert.equal(registry.disposeCalls.get(name), 1, `${name} not retried on second dispose`);
  }
});

test('F1: overlay/thinking, change-watch and skill resources are released on dispose', () => {
  const registry = makeRegistry({});
  const pushed: PresentationEvent[] = [];
  let watchDisposed = 0;
  let skillWatchDisposed = 0;
  const ctx = {
    commands: registry as unknown as CommandRuntimeLike,
    skills: {},
    on: (name: string) => {
      if (name === 'skills/change') {
        return () => { skillWatchDisposed += 1; return true; };
      }
      return () => { watchDisposed += 1; return true; };
    },
  };
  const candidate = new CommandBridge((event) => pushed.push(event), () => {}, fullOptions());
  const dispose = candidate.install(ctx as never, agent);
  const commandsEvent = pushed.filter((event) => event.kind === 'commands').at(-1);
  assert.ok(commandsEvent);
  const commands = (commandsEvent.payload as { commands?: Array<{ name: string; submitBare?: boolean }> }).commands ?? [];
  assert.equal(commands.find((command) => command.name === 'thinking')?.submitBare, true,
    'thinking overlay is written');
  dispose();
  assert.equal(watchDisposed, 1, 'commands/change watch released once');
  assert.equal(skillWatchDisposed, 1, 'skill catalog change watch released once');
  const overlay = (candidate as unknown as { metadataOverlay: Map<string, unknown> }).metadataOverlay;
  assert.equal(overlay.size, 0, 'all written overlays cleared (including thinking)');
});

test('F1: late change-watch failure rolls back this attempt', () => {
  const registry = makeRegistry({});
  registry.names.add('foreign-command');
  const candidate = bridge();
  assert.throws(
    () => candidate.install(makeCtx(registry, { onChange: () => { throw new Error('watch boom'); } }), agent),
    /watch boom/,
  );
  assert.deepEqual([...registry.names], ['foreign-command']);
  for (const name of registry.order) {
    assert.equal(registry.disposeCalls.get(name), 1, `${name} rolled back once`);
  }
});

test('F1: late refresh failure rolls back this attempt', () => {
  const registry = makeRegistry({ throwList: true });
  registry.names.add('foreign-command');
  const candidate = bridge();
  assert.throws(() => candidate.install(makeCtx(registry), agent), /list boom/);
  assert.deepEqual([...registry.names], ['foreign-command']);
  for (const name of registry.order) {
    assert.equal(registry.disposeCalls.get(name), 1, `${name} rolled back once`);
  }
});

test('F1: throwing rollback disposer keeps the original error primary with cleanup cause', () => {
  const registry = makeRegistry({ throwOn: 2, throwDisposeFor: 'exit' });
  registry.names.add('foreign-command');
  const candidate = bridge();
  let thrown: unknown;
  assert.throws(() => candidate.install(makeCtx(registry), agent), (error: unknown) => {
    thrown = error;
    return error instanceof Error && /boom on quit/.test(error.message);
  });
  assert.ok(thrown instanceof Error);
  assert.match(thrown.message, /boom on quit/, 'original install failure remains primary');
  const cause = (thrown as Error & { cause?: unknown }).cause;
  assert.ok(cause instanceof Error, 'cleanup diagnostics are attached as cause');
  assert.match(cause.message, /rollback cleanup failed/i);
  assert.match(cause.message, /exit/, 'failing registration named');
  assert.ok(registry.names.has('foreign-command'), 'foreign registration preserved');
  assert.ok(registry.names.has('exit'), 'unremovable own registration remains visible, not silently claimed');
  assert.equal(registry.names.has('quit'), false, 'the registration that threw was never installed');
});

test('F1: existing host cause is preserved beside cleanup; primary Error identity/stack stay intact', () => {
  const hostCause = new Error('host inner cause');
  const registry = makeRegistry({
    throwOn: 2,
    throwCause: hostCause,
    throwDisposeFor: 'exit',
  });
  const candidate = bridge();
  let thrown: unknown;
  assert.throws(() => candidate.install(makeCtx(registry), agent), (error: unknown) => {
    thrown = error;
    return true;
  });
  assert.ok(thrown instanceof Error);
  assert.equal(thrown.constructor, Error, 'host Error is not replaced by AggregateError');
  assert.equal(thrown.message, 'boom on quit');
  assert.equal((thrown as Error & { cause?: unknown }).cause, hostCause, 'existing cause preserved exactly');
  assert.match(thrown.stack ?? '', /boom on quit/, 'host stack retained');
  const cleanup = (thrown as unknown as Record<symbol, unknown>)[Symbol.for('dsh-build.cleanup-cause')] as Error;
  assert.ok(cleanup instanceof Error, 'cleanup is attached separately');
  assert.match(cleanup.message, /rollback cleanup failed/i);
  assert.match(cleanup.message, /exit/);
});

test('F1: frozen host Error is wrapped without losing its value/stack context', () => {
  const frozenHost = Object.freeze(new Error('frozen host boom'));
  const registry = makeRegistry({ throwOn: 2, throwValue: frozenHost, throwDisposeFor: 'exit' });
  const candidate = bridge();
  let thrown: unknown;
  assert.throws(() => candidate.install(makeCtx(registry), agent), (error: unknown) => {
    thrown = error;
    return true;
  });
  assert.ok(thrown instanceof AggregateError);
  assert.equal(thrown.message, 'frozen host boom');
  assert.equal((thrown as AggregateError).errors[0], frozenHost, 'frozen host object retained in errors[0]');
  const cleanup = (thrown as AggregateError).errors[1];
  assert.ok(cleanup instanceof Error);
  assert.match(cleanup.message, /rollback cleanup failed/i);
  assert.match(frozenHost.stack ?? '', /frozen host boom/, 'host stack context still available');
});

test('F1: non-Error host throw is wrapped honestly with cleanup cause', () => {
  const registry = makeRegistry({ throwOn: 2, throwValue: 'string boom', throwDisposeFor: 'exit' });
  registry.names.add('foreign-command');
  const candidate = bridge();
  let thrown: unknown;
  assert.throws(() => candidate.install(makeCtx(registry), agent), (error: unknown) => {
    thrown = error;
    return true;
  });
  assert.ok(thrown instanceof Error, 'non-Error host throw is surfaced as an Error');
  assert.equal(thrown.message, 'string boom', 'original value remains the primary message');
  const cause = (thrown as Error & { cause?: unknown }).cause;
  assert.ok(cause instanceof Error, 'cleanup diagnostics are attached as cause');
  assert.match(cause.message, /exit/);
  assert.ok(registry.names.has('foreign-command'), 'foreign registration preserved');
  assert.ok(registry.names.has('exit'), 'unremovable own registration remains visible');
});
