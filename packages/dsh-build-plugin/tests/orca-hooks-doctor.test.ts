import assert from 'node:assert/strict';
import fs, { chmod, stat, utimes, mkdtemp, mkdir, readFile, rm, writeFile } from 'node:fs/promises';
import { syncBuiltinESMExports } from 'node:module';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test, type TestContext } from 'node:test';
import { FiberState, type Context } from '@deepseek-ai/cordis';
import type { Agent } from '@deepseek-ai/dsh-agent';
import { readDoctorReport } from '../src/runtime/doctor.js';
import { probeOrcaHooks, readOrcaHooks, type ProbeOptions } from '../src/runtime/orca-hooks.js';

const name = '@deepseek-ai/dsh-hooks-claude-code';
const version = '0.4.0-rc.2';

async function fixture(t: TestContext) {
  const home = await mkdtemp(join(tmpdir(), 'orca probe-'));
  t.after(() => rm(home, { recursive: true, force: true }));
  const dir = join(home, 'profile');
  const installAnchor = join(home, 'package.json');
  const configPath = join(home, 'dsh-hooks.json');
  const patch = join(home, 'cordis.patch.yml');
  const profile = { name: 'demo', dir, installAnchor };
  const env = { TERM_PROGRAM: 'oRcA', ORCA_PANE_KEY: 'pane', DSH_HOME: home,
    ORCA_AGENT_HOOK_PORT: '1234', ORCA_AGENT_HOOK_TOKEN: 'secret' };
  const entry = { options: { id: 'orca-agent-hooks', name, config: { configPath } }, fiber: { state: FiberState.ACTIVE } };

  await writeFile(installAnchor, JSON.stringify({ version }));
  for (const pkg of [name, '@deepseek-ai/dsh-hook-protocol']) {
    const path = join(dir, 'node_modules', pkg);
    await mkdir(path, { recursive: true });
    await writeFile(join(path, 'package.json'), JSON.stringify({ version }));
  }
  await writeFile(patch, `- insert:
    - id: orca-agent-hooks
      name: "${name}"
      config:
        configPath: ~/dsh-hooks.json
`);
  const script = join(home, 'dsh-hook.sh');
  await writeFile(script, '#!/bin/sh\n', { mode: 0o755 });
  const command = `if [ -n "\${ORCA_PANE_KEY-}\${ORCA_AGENT_PANE-}" ] && [ -f '${script}' ] && [ -r '${script}' ] && [ -x '${script}' ]; then /bin/sh '${script}'; else { command -p cat 2>/dev/null || cat; } >/dev/null 2>&1 || :; fi`;
  await writeFile(configPath, JSON.stringify({ hooks: { Stop: [{ hooks: [{ command }] }] } }));
  const { mtimeMs, ctimeMs } = await stat(configPath);
  const options = { profile, home, env, entry, bootMs: Math.max(mtimeMs, ctimeMs) };
  return { options, patch, configPath, script };
}

function report(orca: ProbeOptions, locale = 'en', extra: Record<string, unknown> = {}) {
  const services: Record<string, unknown> = {
    ...extra, profileContext: orca.profile, loader: { store: { 'orca-agent-hooks': orca.entry } },
  };
  const ctx = { get: (key: string) => services[key] } as Context;
  const agent = { session: { snapshotEvents: () => [{ type: 'hook/result' }] } } as unknown as Agent;
  return readDoctorReport({ ctx, agent, locale, orca });
}

test('non-Orca sessions have no Orca diagnostics', async () => {
  const result = await report({ env: {}, home: '' });
  assert.deepEqual(result.attention, []);
  assert.ok(!JSON.stringify(result).includes('Orca'));
  const outside = await report({ env: { TERM_PROGRAM: 'iTerm.app', ORCA_PANE_KEY: 'stale' }, home: '' });
  assert.ok(!JSON.stringify(outside).includes('Orca'));
});

test('a failed redacted web settings read leaves the rest of the doctor report available', async () => {
  let options: unknown;
  const result = await report({ env: {}, home: '' }, 'en', {
    web: { listProviders: () => ({ search: [] }) },
    settings: { describe(input: unknown) { options = input; throw new Error('private settings'); } },
  });
  assert.deepEqual(options, { redactSecrets: true });
  assert.equal(result.items.find(row => row.label === 'Web search setting')?.tone, 'warn');
  assert.ok(result.items.some(row => row.label === 'Registered search providers'));
  assert.doesNotMatch(JSON.stringify(result), /private settings/);
});

test('doctor groups web, MCP and bundle issues with their correct actions', async () => {
  const { items } = await report({ env: {}, home: '' }, 'en', {
    web: { listProviders: () => ({ search: [] }) },
    settings: { describe: () => [{ ns: 'web', value: { searchProvider: 'missing' } }] },
    mcpManager: { list: () => [{ name: 'demo', status: { state: 'failed' } }] },
    pluginManager: { listBundles: () => [{ name: 'broken', enabled: true, installed: true, error: { code: 'E_LOAD' } }] },
  });
  assert.deepEqual(items.slice(0, 3).map(row => [row.section, row.label, row.tone, row.mcpServer]), [
    ['attention', 'Web search', 'warn', undefined],
    ['attention', 'MCP · demo', 'error', 'demo'],
    ['attention', 'broken', 'error', undefined],
  ]);
  assert.equal(items.find(row => row.section === 'host' && row.mcpServer === 'demo')?.tone, 'warn');
  assert.ok(items.every(row => row.copyCommand === undefined));
});

test('only a live matching binding with a Stop command can suppress completion', async t => {
  const { options, configPath } = await fixture(t);
  const { env, entry } = options;
  const active = async (input: ProbeOptions) => (await probeOrcaHooks(input))?.orcaHooksActive;
  assert.equal(await active(options), true);
  assert.equal(await active({ ...options, env: { ...env, ORCA_AGENT_HOOK_TOKEN: '', ORCA_AGENT_HOOK_ENDPOINT: configPath } }), true);
  for (const key of ['TERM_PROGRAM', 'ORCA_PANE_KEY', 'ORCA_AGENT_HOOK_PORT', 'ORCA_AGENT_HOOK_TOKEN']) {
    assert.equal(await active({ ...options, env: { ...env, [key]: '' } }), false, key);
  }
  assert.equal(await active({ ...options, entry: undefined }), false);
  assert.equal(await active({ ...options, entry: { ...entry, disabled: true } }), false);
  assert.equal(await active({ ...options, entry: { ...entry, fiber: { state: FiberState.FAILED } } }), false);
  const inactive = await report({ ...options, env: { ...env, ORCA_PANE_KEY: '' } });
  assert.deepEqual(inactive.items.filter(row => row.section === 'orca').map(row => row.tone), ['ok', 'ok', 'warn']);
  assert.ok(inactive.attention.some(row => row.label === 'Orca runtime and events'));
  const zh = await report(options, 'zh');
  const rows = zh.items.filter(row => row.section === 'orca');
  assert.deepEqual(rows.map(row => row.tone), ['ok', 'ok', 'ok']);
  assert.equal(rows[0]?.badge, version);
  assert.match(rows[2]?.detail ?? '', /OSC 9\/BEL/);
  assert.equal(zh.host.filter(row => row.label.startsWith('Orca')).length, 3);
  assert.match(JSON.stringify(zh), /已挂载.*有 hook 事件.*工具审批/);
  assert.doesNotMatch(JSON.stringify(zh), /secret/);
  await writeFile(configPath, '{}');
  assert.equal(await active(options), false);
  await rm(configPath);
  assert.equal(await active(options), false);
});

test('doctor reports exact repair commands and leaves broken files alone', async t => {
  const { options, patch } = await fixture(t);
  await writeFile(options.profile.installAnchor, '{"version":"1.2.3"}');
  assert.equal((await probeOrcaHooks(options))?.orcaHooksActive, false);
  await rm(join(options.profile.dir, 'node_modules'), { recursive: true });
  await writeFile(patch, '# orca-agent-hooks\n- insert: [');
  const result = await report(options);
  for (const [data, label] of [[result, 'Orca global config'], [await report(options, 'zh'), 'Orca 全局配置']] as const) {
    const rows = data.items.filter(row => row.label === label);
    assert.equal(rows.length, 2);
    for (const row of rows) {
      assert.match(row.detail, /\$DSH_HOME\/cordis\.patch\.yml.*Command.*dsh.*Arguments.*demo.*orca agent hooks on/);
    }
  }
  assert.deepEqual(result.attention.map(row => row.value), [
    'dsh plugin --profile demo add @deepseek-ai/dsh-hooks-claude-code@1.2.3 @deepseek-ai/dsh-hook-protocol@1.2.3 --save-exact',
    'orca agent hooks on',
  ]);
  assert.deepEqual(result.items.filter(row => row.section === 'attention').map(row => row.copyCommand),
    result.attention.map(row => row.value));
  assert.ok(result.items.every(row => !/[\r\n]/.test(row.summary)));
  assert.match(JSON.stringify(result.host), /Inactive.*Hook events in session/);
  assert.equal(await readFile(patch, 'utf8'), '# orca-agent-hooks\n- insert: [');
});

test('nested includes require the exact active plugin with either loader API', async t => {
  const { options } = await fixture(t);
  const { entry, home, env, profile, bootMs } = options;
  const include = { subtree: { store: { 'orca-agent-hooks': entry } } };
  for (const loader of [
    { store: { include }, entries: () => [include, entry] },
    { store: { include } },
  ]) {
    const ctx = { get: (key: string) => key === 'loader' ? loader : profile } as Context;
    const active = async () => (await readOrcaHooks(ctx, env, home, bootMs))?.orcaHooksActive;
    assert.equal(await active(), true);
    entry.options.id = 'another-plugin';
    assert.equal(await active(), false);
    entry.options.id = 'orca-agent-hooks';
    entry.fiber.state = FiberState.FAILED;
    assert.equal(await active(), false);
    entry.fiber.state = FiberState.ACTIVE;
  }
});

test('repairing missing or invalid config after boot requires restart', async t => {
  for (const broken of [undefined, '{']) {
    const { options, configPath } = await fixture(t);
    const valid = await readFile(configPath);
    if (broken) await writeFile(configPath, broken);
    else await rm(configPath);
    assert.equal((await probeOrcaHooks(options))?.orcaHooksActive, false);
    await writeFile(configPath, valid);
    const later = new Date(options.bootMs - 60_000);
    await utimes(configPath, later, later);
    assert.equal((await probeOrcaHooks(options))?.changed, true);
    assert.equal((await probeOrcaHooks(options))?.orcaHooksActive, false);
    assert.match(JSON.stringify(await report(options)), /restart DSH/);
  }
});

test('live script access and executable checks survive cached config', async t => {
  const { options, script, configPath } = await fixture(t);
  assert.equal((await probeOrcaHooks(options))?.orcaHooksActive, true);
  await chmod(script, 0o644);
  assert.equal((await probeOrcaHooks(options))?.orcaHooksActive, false);
  assert.match(JSON.stringify(await report(options)), /not readable or executable/);
  await rm(script);
  assert.equal((await probeOrcaHooks(options))?.orcaHooksActive, false);
  assert.match(JSON.stringify(await report(options)), /Missing dsh-hook.sh/);
  await writeFile(configPath, '{"Stop":[{"hooks":[{"command":"echo hello"}]}]}');
  assert.equal((await probeOrcaHooks(options))?.stop, false);
});

test('silent !!js tags, cached reads and patch invalidation', async t => {
  const { options, patch } = await fixture(t);
  const yaml = (await readFile(patch, 'utf8')).replace('      config:', '      disabled: !!js "false"\n      config:');
  await writeFile(patch, yaml);
  const warnings = t.mock.method(process, 'emitWarning');
  const reads = t.mock.method(fs, 'readFile');
  const cachedReads = () => reads.mock.calls.filter(call => call.arguments[0] !== options.entry.options.config.configPath).length;
  syncBuiltinESMExports();
  t.after(() => {
    reads.mock.restore();
    syncBuiltinESMExports();
  });
  const active = async () => (await probeOrcaHooks(options))?.orcaHooksActive;
  assert.equal(await active(), true);
  const count = cachedReads();
  assert.ok(count > 0);
  assert.equal(await active(), true);
  assert.equal(cachedReads(), count);
  const later = new Date(Date.now() + 2000);
  await utimes(patch, later, later);
  assert.equal(await active(), true);
  assert.equal(cachedReads(), count + 1);
  await writeFile(patch, yaml + '- id: orca-agent-hooks\n  disabled: true\n');
  assert.equal(await active(), false);
  await writeFile(patch, yaml.replace('!!js "false"', 'true'));
  assert.equal(await active(), false);
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(warnings.mock.callCount(), 0);
});

test('Stop accepts matching shell paths and rejects arbitrary shell commands', async t => {
  const { options, configPath, script } = await fixture(t);
  const dir = join(options.home, "Orca's hooks");
  await mkdir(dir);
  const quoted = join(dir, 'dsh-hook.sh');
  await writeFile(quoted, '', { mode: 0o755 });
  const escaped = quoted.replaceAll("'", "'\\''");
  async function stop(command: string) {
    await writeFile(configPath, JSON.stringify({ Stop: [{ hooks: [{ command }] }] }));
    return (await probeOrcaHooks(options))?.stop;
  }
  for (const command of [
    `/bin/sh "${script}"`, `'${escaped}'`,
    `if [ -x '${escaped}' ]; then sh "${quoted}"; fi`,
    `if [ -x '${script}' ]; then '${script}'; else cat >/dev/null; fi`,
  ]) assert.equal(await stop(command), true, command);
  for (const command of [
    `if [ -x '${escaped}' ]; then '${script}'; fi`,
    `echo '${script}'`, `'${script}'; :`, 'sh ./dsh-hook.sh', ':',
  ]) assert.equal(await stop(command), false, command);
});

test('same-size edits and deletion invalidate a valid boot config', async t => {
  const { options, configPath } = await fixture(t);
  const source = await readFile(configPath, 'utf8');
  const past = new Date(options.bootMs - 60_000);
  await writeFile(configPath, source + ' ');
  await utimes(configPath, past, past);
  options.bootMs = Date.now() + 60_000;
  assert.equal((await probeOrcaHooks(options))?.orcaHooksActive, true);
  await writeFile(configPath, source + '\n');
  await utimes(configPath, past, past);
  const edited = await probeOrcaHooks(options);
  assert.equal(edited?.stop, true);
  assert.equal(edited?.changed, true);
  assert.equal(edited?.orcaHooksActive, false);
  const restarted = { ...options, baselines: new Map() };
  assert.equal((await probeOrcaHooks(restarted))?.orcaHooksActive, true);
  await rm(configPath);
  assert.equal((await probeOrcaHooks(restarted))?.orcaHooksActive, false);
});

test('doctor sanitizes labels, badges, routing names and error detail in both report forms', async () => {
  const reportView = await report({ env: {}, home: '' }, 'en', {
    mcpManager: { list: () => [{ name: 'mcp\u202e\x9b', status: { state: 'failed' } }] },
    pluginManager: { listBundles: () => [{
      name: 'bundle\u200b', version: '1.0\u2066', enabled: true, installed: true, error: { code: 'token=hidden-fixture' },
    }] },
  });
  assert.ok(reportView.items.some(row => row.mcpServer?.startsWith('mcp')));
  assert.ok(reportView.attention.some(row => row.label.startsWith('bundle')));
  assert.doesNotMatch(JSON.stringify(reportView), /[\x9b\u202e\u200b\u2066]|hidden-fixture/);
});
