import { execFileSync } from 'node:child_process';
import assert from 'node:assert/strict';
import { mkdtempSync, mkdirSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { test } from 'node:test';
import { loadWorkspaceSettings, readWorkspaceSection, readWorkspaceSettings, updateWorkspaceSection, workspaceSettingsPath } from '../src/config/workspace.js';
import { resolveDisplayEffective } from '../src/config/display-catalog.js';
import { helperEnv } from '../src/runtime/helper-env.js';
import { expectedArtifactName, findNativeArtifact } from '../src/native.js';

for (const entry of ['directory', 'file']) {
  test(`workspace rejects a linked ${entry} without changing its target`, async t => {
    const dir = mkdtempSync(join(tmpdir(), 'settings-'));
    t.after(() => rmSync(dir, { recursive: true, force: true }));
    const file = workspaceSettingsPath(join(dir, 'project'));
    const outside = join(dir, 'settings.yaml');
    mkdirSync(join(dir, 'project'));
    const yaml = 'language: zh\nsessionStartup: new\n';
    writeFileSync(outside, yaml);
    if (entry === 'directory') symlinkSync(dir, dirname(file));
    else {
      mkdirSync(dirname(file));
      symlinkSync(outside, file);
    }
    const rejectLink = async () => {
      assert.throws(() => readWorkspaceSettings(join(dir, 'project')));
      assert.throws(() => readWorkspaceSection(file));
      assert.equal(loadWorkspaceSettings(join(dir, 'project')), null);
      await assert.rejects(updateWorkspaceSection(file, () => ({ language: 'en' })));
    };
    await rejectLink();
    assert.equal(readFileSync(outside, 'utf8'), yaml);
    rmSync(entry === 'directory' ? dirname(file) : file);
    symlinkSync(join(dir, 'missing'), entry === 'directory' ? dirname(file) : file);
    await rejectLink();
  });
}

test('workspace reads missing settings and round trips a regular file', async t => {
  const dir = mkdtempSync(join(tmpdir(), 'settings-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const file = workspaceSettingsPath(dir);
  assert.equal(readWorkspaceSettings(dir), null);
  mkdirSync(dirname(file));
  assert.deepEqual(readWorkspaceSection(file), {});
  await updateWorkspaceSection(file, () => ({ language: 'zh' }));
  assert.deepEqual(readWorkspaceSettings(dir), { language: 'zh' });
  await updateWorkspaceSection(file, () => ({ sessionStartup: 'new' }));
  assert.deepEqual(readWorkspaceSection(file), { language: 'zh', sessionStartup: 'new' });
});

test('workspace rejects a FIFO without waiting for a writer', t => {
  const dir = mkdtempSync(join(tmpdir(), 'settings-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const file = workspaceSettingsPath(dir);
  mkdirSync(dirname(file));
  execFileSync('mkfifo', [file]);
  const workspace = new URL('../src/config/workspace.js', import.meta.url);
  execFileSync(process.execPath, ['--input-type=module', '-e', `
    import assert from 'node:assert/strict';
    import { readWorkspaceSection, updateWorkspaceSection } from ${JSON.stringify(workspace.href)};
    const file = process.argv[1];
    assert.throws(() => readWorkspaceSection(file), /Unsafe project settings/);
    await assert.rejects(updateWorkspaceSection(file, () => ({})), /Unsafe project settings/);
  `, file], { timeout: 5000 });
});

test('workspace enforces the 1 MiB limit on existing and serialized YAML', async t => {
  const dir = mkdtempSync(join(tmpdir(), 'settings-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const file = workspaceSettingsPath(dir);
  mkdirSync(dirname(file));
  const yaml = 'language: zh\n#'.padEnd(1024 * 1024, 'x');
  writeFileSync(file, yaml);
  assert.deepEqual(readWorkspaceSettings(dir), { language: 'zh' });
  await assert.rejects(updateWorkspaceSection(file, () => ({ value: '中'.repeat(400000) })), /1 MiB/);
  assert.equal(readFileSync(file, 'utf8'), yaml);
  writeFileSync(file, yaml + 'x');
  assert.throws(() => readWorkspaceSettings(dir), /1 MiB/);
  assert.equal(loadWorkspaceSettings(dir), null);
  await assert.rejects(updateWorkspaceSection(file, () => ({})), /1 MiB/);
  assert.equal(readFileSync(file, 'utf8'), yaml + 'x');
});

test('display settings preserve explicit false for copy on select', async t => {
  const dir = mkdtempSync(join(tmpdir(), 'display-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  assert.equal(resolveDisplayEffective([]).items.copyOnSelect, true);
  await updateWorkspaceSection(workspaceSettingsPath(dir), () => ({ display: { items: { copyOnSelect: false } } }));
  assert.equal(resolveDisplayEffective([loadWorkspaceSettings(dir)!.display!]).items.copyOnSelect, false);
});

test('helper environments omit credentials even behind trusted prefixes', () => {
  const input = { PATH: '/bin', MODEL_API_KEY: 'fixture', ORCA_TOKEN: 'fixture', SSH_SECRET: 'fixture',
    LC_PRIVATE_TOKEN: 'fixture', ORCA_WORKTREE_ID: 'demo', NODE_OPTIONS: 'fixture' };
  assert.deepEqual(helperEnv(input), { PATH: '/bin' });
  assert.deepEqual(helperEnv(input, true), { PATH: '/bin', ORCA_WORKTREE_ID: 'demo' });
});

test('native discovery rejects wrong architectures and linked bindings', t => {
  const dir = mkdtempSync(join(tmpdir(), 'native-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const other = join(dir, 'dsh_build_tui.other.node');
  writeFileSync(other, '');
  assert.equal(findNativeArtifact(dir), null);
  symlinkSync(other, join(dir, expectedArtifactName()));
  assert.equal(findNativeArtifact(dir), null);
});

test('Linux clipboard helpers receive display variables without credentials', () => {
  const display = { DISPLAY: ':0', WAYLAND_DISPLAY: 'wayland-0', XDG_RUNTIME_DIR: '/run/user/1000' };
  assert.deepEqual(helperEnv({ ...display, MODEL_API_KEY: 'fixture', ORCA_TOKEN: 'fixture' }), display);
});
