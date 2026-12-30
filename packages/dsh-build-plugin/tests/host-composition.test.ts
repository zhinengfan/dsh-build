// Use the project-locked host loader to exercise the same base and bundle as an installed profile.
import { test } from 'node:test';
import { isTimedAskUserQuestionSchema } from '@deepseek-ai/dsh-user-questions';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createRequire } from 'node:module';
import {
  cpSync,
  mkdirSync,
  realpathSync,
  unlinkSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

/** Import one module from the host install without a build-time dependency on it. */
async function importHost<T>(hostRoot: string, relative: string): Promise<T> {
  return (await import(pathToFileURL(createRequire(join(hostRoot, 'package.json')).resolve(relative)).href)) as T;
}

interface BootProfileLayer {
  packageName: string;
  patches: unknown[];
}

interface BootProfile {
  skippedBundles: Array<{ packageName: string; reason: string }>;
  layers: BootProfileLayer[];
}

interface RuntimeEntry {
  name: string;
  version?: string;
  scope: string;
  packageDir: string;
}

interface Entry {
  id: string;
  name: string;
  disabled?: unknown;
  config?: { plugins?: Entry[]; excludedSkills?: string[]; mode?: string; warmup?: boolean } | Entry[];
}

function nestedPlugins(rows: Entry[]): Entry[] {
  return rows.flatMap(row => Array.isArray(row.config) ? nestedPlugins(row.config) : [row]);
}

function assertComposition(tree: Entry[]): void {
  for (const id of [
    'workspace', 'workspace-changes', 'session-stats', 'terminal-controller', 'session-reference',
    'file-reference-local', 'webserver', 'office-kit', 'skill-office', 'subagent-model-selection-settings',
    'session-query-sqlite', 'session-search-sqlite', 'tool-agent-team', 'user-questions', 'approval',
  ]) assert.equal(tree.filter(row => row.id === id && !row.disabled).length, 1, id);
  assert.deepEqual(tree.find(row => row.id === 'webserver')?.config, { host: '127.0.0.1', port: 0 });
  const search = tree.find(row => row.id === 'session-search-sqlite')?.config;
  assert.ok(search && !Array.isArray(search) && search.warmup === false);
  assert.ok(!nestedPlugins(tree).some(row => row.name === '@deepseek-ai/dsh-tool-session-query'));

  const shared = ['tool-ask-user', 'progress-updates', 'plan-mode', 'tool-schedule', 'present', 'tool-plugin-manager'];
  const tools = [...shared, 'tool-document', 'tool-cordis', 'tool-registry-ptc'];
  const absent = ['workflow-ptc', 'tool-workflow', 'tool-plugin-market', 'schedule'];
  for (const id of [...tools, ...absent]) assert.ok(!tree.some(row => row.id === id && !row.disabled), id);
  const expected: Record<string, string[]> = {
    'preset-standard': [...shared, 'tool-document', 'tool-cordis'],
    'preset-ptc': [...shared, 'tool-document', 'tool-registry-ptc'],
    'preset-cordis': [...shared, 'tool-cordis'],
    'preset-minimal': [],
  };
  const presets = tree.filter(row => row.name === '@deepseek-ai/dsh-agent-preset');
  assert.deepEqual(presets.map(row => row.id).sort(), Object.keys(expected).sort());
  for (const { id, config } of presets) {
    assert.ok(config && !Array.isArray(config) && config.plugins);
    const rows = nestedPlugins(config.plugins);
    assert.ok(!rows.some(row => row.name === '@deepseek-ai/dsh-tool-session-query'), id);
    for (const tool of [...tools, ...absent, 'tool-agent-team']) {
      assert.equal(rows.filter(row => row.id === tool).length, Number(expected[id]!.includes(tool)), id + '/' + tool);
    }
    if (id !== 'preset-minimal') {
      assert.ok(rows.find(row => row.id === 'tool-plugin-manager')?.disabled);
      for (const plugin of ['tool-ask-user', 'progress-updates', 'plan-mode']) {
        const active = rows.find(row => row.id === plugin);
        assert.equal(active?.name, '@deepseek-ai/dsh-' + plugin);
        assert.ok(!active?.disabled);
        if (plugin === 'tool-ask-user') {
          assert.ok(!Array.isArray(active?.config));
          assert.equal(active?.config?.mode ?? 'legacy', 'legacy');
        }
      }
    }
    if (id === 'preset-cordis') {
      const skill = rows.find(row => row.id === 'tool-skill')?.config;
      assert.ok(skill && !Array.isArray(skill));
      assert.deepEqual(skill.excludedSkills, ['official-plugins', 'personalized-pages']);
    }
  }
}

/** Run the exact installed registrations against recording sinks, without
 * starting an agent, sending a model request or altering any preset. */
async function checkInteractionPlugins(hostRoot: string): Promise<void> {
  type Plugin = { apply(ctx: object, config?: { mode: 'timed' }): void };
  type Tool = { name: string; parameters: Record<string, unknown> };
  const ask = await importHost<Plugin>(hostRoot, '@deepseek-ai/dsh-tool-ask-user');
  const registered: Tool[] = [];
  const ctx = { tools: { register: (tool: Tool) => registered.push(tool) } };
  ask.apply(ctx);
  ask.apply(ctx, { mode: 'timed' });
  assert.deepEqual(registered.map(tool => tool.name), ['ask_user_question', 'ask_user_question']);
  assert.deepEqual(registered.map(isTimedAskUserQuestionSchema), [false, true]);

  const progress = await importHost<Plugin>(hostRoot, '@deepseek-ai/dsh-progress-updates');
  const sections: { name: string; text: string }[] = [];
  progress.apply({ systemPrompt: {
    getSectionOrder: () => 1, section: (item: typeof sections[number]) => sections.push(item),
  } });
  assert.deepEqual(sections.map(row => row.name), ['behavior:progress-updates']);
  assert.ok(sections[0]!.text.trim().length);
}

interface BootModule {
  loadProfileDirectory(binName: string, dir: string, installAnchor: string): BootProfile;
  composeEntries(layers: readonly unknown[][]): Entry[];
  createRuntimeResolution(options: {
    installAnchor: string;
    profile: BootProfile;
    home: string;
  }): Promise<{ entries: RuntimeEntry[] }>;
}

async function hostInstall(): Promise<string> {
  const { resolveHostInstall } = await import(pathToFileURL(resolve('../../scripts/lib/host-install.mjs')).href) as {
    resolveHostInstall(): string;
  };
  return resolveHostInstall();
}

function createBundleProfile(profile: string): void {
  mkdirSync(join(profile, 'node_modules', '@dsh-build'), { recursive: true });
  symlinkSync(resolve('.'), join(profile, 'node_modules', '@dsh-build/tui'), 'dir');
  writeFileSync(join(profile, 'package.json'), JSON.stringify({
    name: 'dsh-profile-composition-test', private: true,
    dsh: { profile: { bundles: ['@deepseek-ai/dsh-base', '@dsh-build/tui'] } },
  }));
  for (const file of ['cordis.yml', 'cordis.patch.yml']) writeFileSync(join(profile, file), '[]\n');
}

test('product composition: base + bundle resolves official sessionStats from the pinned host', async () => {
  const hostRoot = await hostInstall();
  const hostVersion = (JSON.parse(readFileSync(join(hostRoot, 'package.json'), 'utf8')) as {
    version: string;
  }).version;
  const pluginManifest = JSON.parse(readFileSync(resolve('package.json'), 'utf8')) as {
    peerDependencies: Record<string, string>;
  };
  assert.equal(
    hostVersion,
    pluginManifest.peerDependencies['@deepseek-ai/dsh-session'],
    'host install and the bundle peer pin must agree',
  );

  const changes = '@deepseek-ai/dsh-workspace-changes';
  const boot = await importHost<BootModule>(
    hostRoot,
    '@deepseek-ai/dsh-app-boot',
  );
  const profileDir = mkdtempSync(join(tmpdir(), 'dsh-build-composition-'));
  createBundleProfile(profileDir);

  try {
    const profile = boot.loadProfileDirectory('dsh', profileDir, join(hostRoot, 'package.json'));
    assert.deepEqual(profile.skippedBundles, [], 'both product bundles load');
    assert.deepEqual(
      profile.layers.map((layer) => layer.packageName),
      ['@deepseek-ai/dsh-base', '@dsh-build/tui'],
    );

    const tree = boot.composeEntries(profile.layers.map((layer) => layer.patches));
    assertComposition(tree);
    await checkInteractionPlugins(hostRoot);
    assert.equal(
      tree.find((entry) => entry.id === 'session-stats')?.name,
      '@deepseek-ai/dsh-session-stats',
      'composed tree carries the sessionStats row',
    );
    assert.equal(
      tree.find((entry) => entry.id === 'token-meter')?.name,
      '@deepseek-ai/dsh-token-meter',
      'base still carries the token meter row',
    );

    const resolution = await boot.createRuntimeResolution({
      installAnchor: join(hostRoot, 'package.json'),
      profile,
      home: dirname(profileDir),
    });
    assert.equal(tree.filter(row => row.name === changes).length, 1);
    const recorder = resolution.entries.find(candidate => candidate.name === changes);
    assert.equal(recorder?.scope, 'installation');
    assert.equal(recorder.version, hostVersion);
    const entry = resolution.entries.find(
      (candidate) => candidate.name === '@deepseek-ai/dsh-session-stats',
    );
    assert.ok(entry !== undefined, 'host runtime resolution resolves @deepseek-ai/dsh-session-stats');
    assert.equal(entry.scope, 'installation', 'session-stats comes from the host install');
    assert.equal(entry.version, hostVersion, 'resolved package matches the pinned host version');

    // loader 会 import 的模块必须真的声明 registry 契约（name/inject/apply）。
    const stats = await importHost<{
      name: string;
      inject: string[];
      apply: unknown;
    }>(hostRoot, '@deepseek-ai/dsh-session-stats');
    assert.equal(stats.name, 'session-stats');
    assert.deepEqual(stats.inject, ['sessionProjections']);
    assert.equal(typeof stats.apply, 'function');
  } finally {
    rmSync(profileDir, { recursive: true, force: true });
  }
});

test('required credentials fail on stderr before the TUI starts without echoing or replacing the document', async t => {
  const hostRoot = await hostInstall();
  const home = mkdtempSync(join(tmpdir(), 'dsh-build-credentials-'));
  t.after(() => rmSync(home, { recursive: true, force: true }));
  createBundleProfile(join(home, 'profiles', 'boot-test'));
  const file = join(home, '.credentials.yaml');
  const document = 'version: invalid\nrefs: {sample: PRIVATE_TEST_MARKER}\n';
  writeFileSync(file, document, { mode: 0o600 });
  const run = spawnSync(process.execPath, [join(hostRoot, 'lib/bin.js'), 'boot-test'], {
    cwd: home, env: { PATH: process.env.PATH, HOME: home, DSH_HOME: home, DSH_TELEMETRY_DISABLED: '1' },
    encoding: 'utf8', timeout: 30_000,
  });
  assert.ifError(run.error);
  assert.equal(run.status, 1);
  assert.equal(run.stdout, '');
  assert.match(run.stderr, /startup failed[\s\S]+credentials \(required\)[\s\S]+\.credentials\.yaml/);
  assert.doesNotMatch(run.stderr, /PRIVATE_TEST_MARKER|\/login|requires a terminal/);
  assert.equal(readFileSync(file, 'utf8'), document);
});

test('host peer check rejects mismatched pins, out-of-tree profiles and duplicate instances', (t) => {
  const root = mkdtempSync(join(tmpdir(), 'dsh-build-peer-check-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const bundle = join(root, 'packages/dsh-build-plugin');
  const script = join(bundle, 'scripts/link-host-packages.mjs');
  const profile = join(root, '.artifacts/profile');
  mkdirSync(join(root, 'scripts/host'), { recursive: true });
  symlinkSync(resolve('../../scripts/host/node_modules'), join(root, 'scripts/host/node_modules'), 'dir');
  cpSync('../../scripts/lib/host-install.mjs', join(root, 'scripts/lib/host-install.mjs'));
  cpSync('scripts/link-host-packages.mjs', script);
  const manifest = JSON.parse(readFileSync('package.json', 'utf8'));
  assert.ok(!Object.hasOwn(manifest.engines, 'dsh'));
  mkdirSync(profile, { recursive: true });
  const write = (value: unknown) => {
    for (const dir of [bundle, profile]) writeFileSync(join(dir, 'package.json'), JSON.stringify(value));
  };
  write(manifest);
  const link = (mode: '--check-profile' | '--profile', target = profile) =>
    spawnSync(process.execPath, [script, mode, target], { encoding: 'utf8' });
  const check = (mode: '--check-profile' | '--profile', root = profile) => {
    const result = link(mode, root);
    assert.equal(result.status, 0, result.stderr);
  };
  const outside = link('--check-profile', resolve('.'));
  assert.equal(outside.status, 1);
  assert.match(outside.stderr, /must belong to this checkout/);
  check('--profile');
  check('--check-profile');

  for (const name of ['@deepseek-ai/cordis', '@deepseek-ai/schemastery', '@deepseek-ai/dsh-session-search']) {
    const mismatch = structuredClone(manifest);
    mismatch.peerDependencies[name] = '0.0.0';
    write(mismatch);
    const result = link('--check-profile');
    assert.equal(result.status, 1);
    assert.ok(result.stderr.includes(name + ': host install provides ' + manifest.peerDependencies[name]));
  }
  write(manifest);
  const peer = join(profile, 'node_modules/@deepseek-ai/dsh-file-reference-local');
  const original = realpathSync(peer);
  const duplicate = join(profile, 'duplicate');
  cpSync(original, duplicate, { recursive: true });
  unlinkSync(peer);
  symlinkSync(duplicate, peer);
  assert.equal(link('--check-profile').status, 1);
  assert.equal(realpathSync(peer), realpathSync(duplicate));
  check('--profile');
  assert.equal(realpathSync(peer), original);
  check('--check-profile');
});

test('RC.2 Team service applies startup defaults only to unselected new roots and changes the shared tool registry once', async t => {
  const host = await hostInstall();
  type ModeEvent = { type: string; data: { enabled: boolean }; seq: number };
  type Projection = { init(header: object, inherited: number): unknown; apply(state: unknown, event: ModeEvent): unknown };
  type Registry = { getAll(agent: object): { name: string }[] };
  type Team = { setEnabled(agent: object, enabled: boolean): Promise<void>; isEnabled(agent: object): boolean };
  interface Harness {
    provide(name: string, value: object): void;
    plugin(plugin: unknown, config?: object): Promise<unknown>;
    emit(name: string, session: object, event: ModeEvent): void;
    parallel(name: string, payload: object): Promise<unknown>;
    agentTeams: Team;
    fiber: { dispose(): Promise<void> };
  }
  const { Context } = await importHost<{ Context: new () => Harness }>(host, '@deepseek-ai/cordis');
  const service = await importHost<{ default: unknown }>(host, '@deepseek-ai/dsh-agent-team');
  const plugin = await importHost<unknown>(host, '@deepseek-ai/dsh-tool-agent-team');
  const { PtcToolRegistry } = await importHost<{
    PtcToolRegistry: new (ctx: Harness, options: { name: string }) => {
      include(registry: Registry): () => void;
      getAll(): { name: string }[];
      bindings(agent: object): { name: string }[];
    };
  }>(host, '@deepseek-ai/dsh-tool-registry-ptc');
  const ctx = new Context();
  t.after(() => ctx.fiber.dispose());
  const make = (id: string, origin?: 'subagent') => {
    const events: ModeEvent[] = [];
    return { session: { id, header: { id, origin }, events,
      append(type: string, data: ModeEvent['data']) {
        const event = { type, data, seq: events.length };
        events.push(event);
        ctx.emit('session/event', this, event);
      },
    } };
  };
  const root = make('fresh'), child = make('child', 'subagent');
  const off = make('selected-off'), on = make('selected-on'), old = make('legacy');
  off.session.append('team/mode', { enabled: false });
  on.session.append('team/mode', { enabled: true });
  const agents = [root, child, off, on, old];
  const registries: Registry[] = [];
  const flushes: string[] = [];
  ctx.provide('agents', { list: () => agents });
  ctx.provide('subagents', { rootOf: (agent: object) => agent === child ? root : agent });
  ctx.provide('sessionPersistence', {});
  ctx.provide('sessions', { flush: async (session: { id: string }) => { flushes.push(session.id); } });
  ctx.provide('sessionProjections', {
    register: (projection: Projection) => ({
      stateOf: (session: typeof root.session) => session.events.reduce<unknown>(
        (state, event) => projection.apply(state, event), projection.init(session.header, 0)),
    }),
  });
  ctx.provide('tools', { include: (registry: Registry) => registries.push(registry) });
  ctx.provide('systemPrompt', { getSectionOrder: () => 1, section() {} });
  await ctx.plugin(service.default, { defaultEnabled: true });
  await ctx.plugin(plugin);
  assert.equal(registries.length, 1);
  const ptc = new PtcToolRegistry(ctx, { name: 'run_code' });
  t.after(ptc.include(registries[0]!));
  const names = (agent: object) => {
    const direct = registries[0]!.getAll(agent).map(row => row.name).sort();
    assert.deepEqual(ptc.getAll().map(row => row.name), ['run_code']);
    assert.deepEqual(ptc.bindings(agent).map(row => row.name).sort(), direct);
    return direct;
  };
  const tools = ['team_task_create', 'team_task_get', 'team_task_list', 'team_task_update'];
  assert.deepEqual(names(root), []);
  for (const agent of agents) {
    await ctx.parallel('agent/created', { agent, source: agent === old ? 'resume' : 'startup' });
  }
  assert.deepEqual(flushes, ['fresh']);
  assert.deepEqual(child.session.events, []);
  assert.deepEqual(old.session.events, []);
  assert.deepEqual(names(off), []);
  assert.deepEqual(names(old), []);
  assert.deepEqual(names(on), tools);
  assert.deepEqual(names(root), tools);
  assert.deepEqual(names(child), tools);
  await assert.rejects(ctx.agentTeams.setEnabled(child, false), /root Session/);
  for (const enabled of [false, false, true]) {
    await ctx.agentTeams.setEnabled(root, enabled);
    assert.equal(ctx.agentTeams.isEnabled(root), enabled);
    assert.deepEqual(names(root), enabled ? tools : []);
    assert.deepEqual(names(child), names(root));
    assert.deepEqual(names(on), tools);
    assert.deepEqual(names(old), []);
  }
  assert.deepEqual(root.session.events.map(event => event.data.enabled), [true, false, true]);
  assert.deepEqual(flushes, ['fresh', 'fresh', 'fresh', 'fresh']);
  assert.equal(registries.length, 1);
});
