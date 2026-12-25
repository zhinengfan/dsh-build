/**
 * native skill catalog + host submit authority.
 *
 * Covers the public `ctx.skills` adapter (preset-scoped resolution, cwd
 * `ensure`, user-invocable filtering, identity invalidation, stale results,
 * failure retention) and the command bridge's current-state resolution order:
 * registered command first, then current user-invocable skill, otherwise
 * unknown.
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';

import type { Agent } from '@deepseek-ai/dsh-agent';
import { CommandBridge } from '../src/commands.js';
import type { CommandRuntimeLike } from '../src/commands.js';
import {
  SkillCatalogBridge,
  type AgentPresetsLike,
  type SkillRegistryLike,
  type SkillSeamContext,
  type WorkingDirectoryLike,
} from '../src/skills.js';
import type { PresentationEvent } from '../src/types.js';

const agent = { id: 'agent-1', ctx: { id: 'agent-ctx' } } as unknown as Agent;

function eventSkills(events: readonly PresentationEvent[]): Array<{ name: string; description: string }> {
  const last = [...events].reverse().find((event) => event.kind === 'skills');
  const payload = last?.payload as { skills?: Array<{ name: string; description: string }> } | undefined;
  return payload?.skills ?? [];
}

function deferred<T>(): { promise: Promise<T>; resolve: (value: T) => void; reject: (reason: unknown) => void } {
  let resolve!: (value: T) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

const settle = async (): Promise<void> => {
  await Promise.resolve();
  await new Promise((resolve) => setTimeout(resolve, 5));
  await Promise.resolve();
};

function makeRegistry(list: SkillRegistryLike['list'], get?: SkillRegistryLike['get']): SkillRegistryLike {
  return { list, get: get ?? (async () => undefined) };
}

test('catalog uses the preset-scoped registry, ensure cwd, only user-invocable rows', async () => {
  const events: PresentationEvent[] = [];
  const warnings: string[] = [];
  const scopedCalls: Array<Record<string, unknown>> = [];
  const hostCalls: Array<Record<string, unknown>> = [];
  let preset = 'preset-a';
  const scoped = makeRegistry(async (options) => {
    scopedCalls.push(options as unknown as Record<string, unknown>);
    return [
      { name: 'review', description: 'Review changes', invocation: { userInvocable: true } },
      { name: 'model-only', description: 'Hidden from humans', invocation: { userInvocable: false } },
    ];
  });
  const host = makeRegistry(async (options) => {
    hostCalls.push(options as unknown as Record<string, unknown>);
    return [{ name: 'host-only', description: 'wrong registry', invocation: { userInvocable: true } }];
  });
  const presets: AgentPresetsLike = {
    serviceFor: (candidate, name) => {
      assert.equal(candidate, agent, 'preset lookup uses the exact agent');
      assert.equal(name, 'skills');
      return scoped;
    },
    composedPreset: () => preset,
  };
  let cwd = '/work/a';
  const workingDirectory: WorkingDirectoryLike = {
    ensure: async (candidate) => {
      assert.equal(candidate, agent);
      return cwd;
    },
  };
  const bridge = new SkillCatalogBridge((event) => events.push(event), (message) => warnings.push(message));
  const dispose = bridge.install(
    { skills: host, agentPresets: presets, workingDirectory, on: () => () => false },
    agent,
  );
  await settle();

  assert.equal(hostCalls.length, 0, 'ctx.get(skills) is not used when the preset answers');
  assert.equal(scopedCalls.length, 1);
  assert.equal(scopedCalls[0]?.cwd, '/work/a');
  assert.equal(scopedCalls[0]?.scope, agent);
  assert.deepEqual(eventSkills(events), [
    { name: 'review', description: 'Review changes' },
  ]);
  assert.deepEqual(warnings, []);
  dispose();
});

test('skills/change refetches and pushes a new catalog version', async () => {
  let listener: (() => void) | null = null;
  let currentCall = 0;
  const registry2 = makeRegistry(async () => {
    currentCall += 1;
    return [{ name: currentCall === 1 ? 'alpha' : 'beta', description: 'row', invocation: { userInvocable: true } }];
  });
  const events2: PresentationEvent[] = [];
  const bridge2 = new SkillCatalogBridge((event) => events2.push(event));
  const dispose2 = bridge2.install(
    {
      skills: registry2,
      workingDirectory: { ensure: async () => '/work' },
      on: (_name, cb) => {
        listener = cb;
        return () => false;
      },
    },
    agent,
  );
  await settle();
  assert.deepEqual(eventSkills(events2).map((s) => s.name), ['alpha']);
  assert.ok(listener !== null);
  const emit: () => void = listener!;
  emit();
  await settle();
  assert.deepEqual(eventSkills(events2).map((s) => s.name), ['beta']);
  const versions = events2
    .filter((event) => event.kind === 'skills')
    .map((event) => (event.payload as { version: number }).version);
  assert.ok(versions.length >= 3, JSON.stringify(versions));
  assert.ok(versions[versions.length - 1]! > versions[0]!);
  dispose2();
});

test('identity invalidation clears immediately and drops a late old-cwd result', async () => {
  const events: PresentationEvent[] = [];
  const pending = deferred<Awaited<ReturnType<SkillRegistryLike['list']>>>();
  let calls = 0;
  let cwd = '/work/a';
  const registry = makeRegistry(async () => {
    calls += 1;
    if (calls === 1) return pending.promise;
    return [{ name: 'beta', description: 'new cwd', invocation: { userInvocable: true } }];
  });
  const bridge = new SkillCatalogBridge((event) => events.push(event));
  const dispose = bridge.install(
    { skills: registry, workingDirectory: { ensure: async () => cwd }, on: () => () => false },
    agent,
  );
  await settle();
  cwd = '/work/b';
  bridge.invalidateIdentity();
  // The visible rows are cleared synchronously, before the new fetch settles.
  assert.deepEqual(eventSkills(events), []);
  pending.resolve([{ name: 'alpha', description: 'old cwd', invocation: { userInvocable: true } }]);
  await settle();
  assert.deepEqual(eventSkills(events).map((s) => s.name), ['beta']);
  assert.equal(calls, 2);
  dispose();
});

test('cwd failure never lists and never presents a fallback catalog', async () => {
  const events: PresentationEvent[] = [];
  const warnings: string[] = [];
  let lists = 0;
  const registry = makeRegistry(async () => {
    lists += 1;
    return [{ name: 'alpha', description: 'row', invocation: { userInvocable: true } }];
  });
  const bridge = new SkillCatalogBridge(
    (event) => events.push(event),
    (message) => warnings.push(message),
  );
  const dispose = bridge.install(
    {
      skills: registry,
      workingDirectory: { ensure: async () => Promise.reject(new Error('cwd gone')) },
      on: () => () => false,
    },
    agent,
  );
  await settle();
  assert.equal(lists, 0);
  assert.deepEqual(eventSkills(events), []);
  assert.equal(warnings.length, 1);
  assert.match(warnings[0]!, /cwd unavailable/);
  dispose();
});

test('same-identity refresh failure keeps last-good; new identity failure does not', async () => {
  const events: PresentationEvent[] = [];
  let fail = false;
  let cwd = '/work/a';
  const registry = makeRegistry(async () => {
    if (fail) throw new Error('list failed');
    return [{ name: 'alpha', description: 'row', invocation: { userInvocable: true } }];
  });
  const bridge = new SkillCatalogBridge((event) => events.push(event), () => {});
  const dispose = bridge.install(
    { skills: registry, workingDirectory: { ensure: async () => cwd }, on: () => () => false },
    agent,
  );
  await settle();
  assert.deepEqual(eventSkills(events).map((s) => s.name), ['alpha']);

  // Same identity: keep the last good rows on a transient list failure.
  fail = true;
  cwd = '/work/a';
  bridge.refresh();
  await settle();
  assert.deepEqual(eventSkills(events).map((s) => s.name), ['alpha']);

  // New identity: rows must be cleared before the failing fetch, never kept.
  cwd = '/work/b';
  bridge.invalidateIdentity();
  await settle();
  assert.deepEqual(eventSkills(events), []);
  dispose();
});

test('install resets a previous agent identity and dispose rejects late results', async () => {
  const events: PresentationEvent[] = [];
  const first = deferred<Awaited<ReturnType<SkillRegistryLike['list']>>>();
  let calls = 0;
  const registry = makeRegistry(async () => {
    calls += 1;
    if (calls === 1) return first.promise;
    return [{ name: 'beta', description: 'second agent', invocation: { userInvocable: true } }];
  });
  const bridge = new SkillCatalogBridge((event) => events.push(event));
  const dispose = bridge.install(
    { skills: registry, workingDirectory: { ensure: async () => '/work/a' }, on: () => () => false },
    agent,
  );
  await settle();
  dispose();
  first.resolve([{ name: 'alpha', description: 'first agent', invocation: { userInvocable: true } }]);
  await settle();
  assert.deepEqual(eventSkills(events), [], 'late result from the disposed agent is dropped');
});

test('command bridge resolves current commands before skills; else current skill; else unknown', async () => {
  const registered = new Map<string, { name: string; description: string; handler: () => { kind: 'success'; text?: string } }>();
  const commands: CommandRuntimeLike = {
    list: () => [...registered.values()],
    register: (definition) => {
      registered.set(definition.name, definition as never);
      return () => registered.delete(definition.name);
    },
    execute: async (_agent, line) => {
      const name = line.trim().split(/\s+/)[0]!.slice(1);
      const definition = registered.get(name);
      return definition === undefined ? undefined : { commandId: name, result: await definition.handler() };
    },
  };
  registered.set('demo', { name: 'demo', description: 'registered', handler: () => ({ kind: 'success' }) });
  const skillGets: string[] = [];
  const registry = makeRegistry(
    async () => [],
    async (name) => {
      skillGets.push(name);
      return name === 'skill-only'
        ? { name, description: 'native skill', invocation: { userInvocable: true } }
        : { name, description: 'hidden', invocation: { userInvocable: false } };
    },
  );
  const presets: AgentPresetsLike = {
    serviceFor: () => registry,
    composedPreset: () => 'preset-a',
  };
  const pushed: PresentationEvent[] = [];
  const bridge = new CommandBridge((event) => pushed.push(event), () => {});
  const dispose = bridge.install(
    {
      commands,
      agentPresets: presets,
      workingDirectory: { ensure: async () => '/work' },
      on: () => () => false,
    },
    agent,
  );
  await settle();

  // A current registered command wins even if the (stale) catalog would also
  // resolve the same name as a skill.
  assert.deepEqual(await bridge.execute({ commands }, agent, '/demo'), {
    kind: 'executed',
    outcome: 'success',
  });
  assert.deepEqual(skillGets, [], 'registered command short-circuits the skill lookup');

  assert.deepEqual(await bridge.execute({ commands }, agent, '/skill-only'), {
    kind: 'skill',
    name: 'skill-only',
  });
  assert.deepEqual(await bridge.execute({ commands }, agent, '/not-invocable'), { kind: 'unknown' });
  assert.deepEqual(await bridge.execute({ commands }, agent, '/absent'), { kind: 'unknown' });
  dispose();
});

test('cwd failure during submit resolution is unknown, never a message', async () => {
  const registered = new Map<string, { name: string; description: string }>();
  const commands: CommandRuntimeLike = {
    list: () => [...registered.values()],
    register: () => () => false,
    execute: async () => undefined,
  };
  let gets = 0;
  const registry = makeRegistry(
    async () => [],
    async (name) => {
      gets += 1;
      return { name, description: 'native', invocation: { userInvocable: true } };
    },
  );
  const bridge = new CommandBridge(() => {}, () => {});
  const dispose = bridge.install(
    {
      commands,
      agentPresets: { serviceFor: () => registry, composedPreset: () => 'p' },
      workingDirectory: {
        ensure: async () => Promise.reject(new Error('cwd gone')),
      },
      on: () => () => false,
    },
    agent,
  );
  const outcome = await bridge.execute({ commands }, agent, '/some-skill');
  assert.equal(outcome.kind, 'skill-unavailable');
  assert.match((outcome as { reason: string }).reason, /cwd gone/);
  assert.equal(gets, 0, 'get is never called without a resolved cwd');
  dispose();
});

test('a throwing skills.get is unavailable, not a false not-found', async () => {
  const commands: CommandRuntimeLike = {
    list: () => [],
    register: () => () => false,
    execute: async () => undefined,
  };
  const registry = makeRegistry(
    async () => [],
    async () => {
      throw new Error('skill body unreadable');
    },
  );
  const bridge = new CommandBridge(() => {}, () => {});
  const dispose = bridge.install(
    {
      commands,
      agentPresets: { serviceFor: () => registry, composedPreset: () => 'p' },
      workingDirectory: { ensure: async () => '/work' },
      on: () => () => false,
    },
    agent,
  );
  const outcome = await bridge.execute({ commands }, agent, '/some-skill');
  assert.equal(outcome.kind, 'skill-unavailable');
  assert.match((outcome as { reason: string }).reason, /unreadable/);
  dispose();
});
