import { execFileSync } from 'node:child_process';
import assert from 'node:assert/strict';
import { copyFileSync, mkdtempSync, mkdirSync, readFileSync, realpathSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { test, type TestContext } from 'node:test';
import { pathToFileURL } from 'node:url';
import { loadWorkspaceSettings, readWorkspaceSection, readWorkspaceSettings, updateWorkspaceSection, workspaceSettingsPath } from '../src/config/workspace.js';
import { resolveDisplayEffective } from '../src/config/display-catalog.js';
import { helperEnv } from '../src/runtime/helper-env.js';
import { expectedArtifactName, findNativeArtifact, resolveNativeTarget } from '../src/native.js';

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

for (const [platform, arch, glibcVersionRuntime, target] of [
  ['darwin', 'arm64', undefined, 'darwin-arm64'],
  ['darwin', 'x64', undefined, 'darwin-x64'],
  ['linux', 'x64', '2.36', 'linux-x64-gnu'],
  ['linux', 'arm64', '2.100', 'linux-arm64-gnu'],
  ['linux', 'x64', '3.0', 'linux-x64-gnu'],
] as const) {
  test(`native filename for ${target}${glibcVersionRuntime ? ` on glibc ${glibcVersionRuntime}` : ''}`, () => {
    const selected = resolveNativeTarget({ platform, arch, glibcVersionRuntime });
    assert.equal(selected, target);
    assert.equal(expectedArtifactName(selected), `dsh_build_tui.${target}.node`);
  });
}

test('native selection rejects unsupported Node platforms, architectures and unverified glibc', () => {
  for (const [platform, arch] of [['win32', 'x64'], ['darwin', 'x64-gnu'], ['linux', 'riscv64'], ['linux', 'arm64-gnu']] as const) {
    assert.throws(() => resolveNativeTarget({ platform, arch, glibcVersionRuntime: '2.36' }), { code: 'E_NATIVE_UNSUPPORTED' });
  }
  for (const glibcVersionRuntime of [undefined, null, 2.36, '', '2', '2.36junk', 'v2.36', '1.99', '2.9', '2.35', '2.9007199254740992']) {
    assert.throws(() => resolveNativeTarget({ platform: 'linux', arch: 'x64', glibcVersionRuntime }),
      { code: 'E_NATIVE_LIBC', message: /linux-x64-gnu.*2\.36/ });
  }
});

test('native selection skips diagnostic reports on macOS', t => {
  const report = t.mock.method(process.report, 'getReport', () => ({}));
  t.mock.property(process, 'platform', 'darwin');
  assert.equal(expectedArtifactName(), `dsh_build_tui.darwin-${process.arch}.node`);
  assert.equal(report.mock.callCount(), 0);
});

test('native selection rejects compiler-only and unavailable Linux reports', t => {
  const report = t.mock.method(process.report, 'getReport', () => ({ header: { glibcVersionCompiler: '2.36' } }));
  t.mock.property(process, 'platform', 'linux');
  assert.throws(() => expectedArtifactName(), { code: 'E_NATIVE_LIBC' });
  report.mock.mockImplementation(() => { throw new Error('private report failure'); });
  assert.throws(() => expectedArtifactName(), { code: 'E_NATIVE_LIBC', message: /Cannot verify/ });
  assert.equal(report.mock.callCount(), 2);
});

test('native discovery accepts only the exact regular file in a real directory', t => {
  const dir = mkdtempSync(join(tmpdir(), 'native-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const other = join(dir, 'dsh_build_tui.other.node');
  const file = join(dir, expectedArtifactName());
  writeFileSync(other, '');
  assert.throws(() => findNativeArtifact(dir), { code: 'E_NATIVE_MISSING' });
  symlinkSync(other, file);
  assert.throws(() => findNativeArtifact(dir), { code: 'E_NATIVE_UNSAFE' });
  rmSync(file);
  mkdirSync(file);
  assert.throws(() => findNativeArtifact(dir), { code: 'E_NATIVE_UNSAFE' });
  rmSync(file, { recursive: true });
  writeFileSync(file, '');
  assert.equal(findNativeArtifact(dir), file);
  symlinkSync(dir, join(dir, 'linked'));
  assert.throws(() => findNativeArtifact(join(dir, 'linked')), { code: 'E_NATIVE_UNSAFE' });
});

const linuxBinding = 'native/dsh_build_tui.linux-x64-gnu.node';

async function nativePackage(t: TestContext, files = [linuxBinding]) {
  const root = mkdtempSync(join(tmpdir(), 'native-package-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const entry = join(root, '.test-dist', 'src', 'native.js');
  mkdirSync(dirname(entry), { recursive: true });
  copyFileSync(new URL('../src/native.js', import.meta.url), entry);
  writeFileSync(join(root, 'package.json'), JSON.stringify({
    name: '@dsh-build/tui', type: 'module', version: '1.2.3', exports: { './package.json': './package.json' }, files,
  }));
  const file = join(root, '.test-dist', linuxBinding);
  mkdirSync(dirname(file));
  writeFileSync(file, 'invalid binary');
  t.mock.property(process, 'platform', 'linux');
  t.mock.property(process, 'arch', 'x64');
  const report = t.mock.method(process.report, 'getReport', () => ({ header: { glibcVersionRuntime: '2.36' } }));
  const native: typeof import('../src/native.js') = await import(pathToFileURL(entry).href);
  return { file, report, load: () => native.loadNativeBinding({ info() {} }), NativeLoadError: native.NativeLoadError };
}

test('native loader rejects an unshipped platform and architecture pair even if the file exists', async t => {
  const { load } = await nativePackage(t, [
    'native/dsh_build_tui.darwin-x64.node', 'native/dsh_build_tui.linux-arm64-gnu.node', 'native/*.node',
  ]);
  assert.throws(load, { code: 'E_NATIVE_NOT_SHIPPED', message: /linux-x64-gnu/ });
});

test('native loader hides the absolute path and loader details on a dynamic load failure', async t => {
  const { load, NativeLoadError } = await nativePackage(t);
  assert.throws(load, error => {
    assert.ok(error instanceof NativeLoadError);
    assert.equal(error.code, 'E_NATIVE_DLOPEN');
    assert.match(error.message, /E_NATIVE_DLOPEN.*linux-x64-gnu.*Reinstall @dsh-build\/tui@1\.2\.3/);
    assert.doesNotMatch(error.message, /native-package-|dlopen\(|[\r\n]/);
    return true;
  });
});

for (const fn of ['startTui', 'pushEvents', 'dispose']) {
  test(`native loader identifies a missing ${fn} function`, async t => {
    const { load } = await nativePackage(t);
    t.mock.method(process, 'dlopen', (mod: NodeModule) => {
      mod.exports = { startTui() {}, pushEvents() {}, dispose() {}, [fn]: undefined };
    });
    assert.throws(load, { code: 'E_NATIVE_EXPORTS', message: new RegExp(`Missing functions: ${fn}\\.`) });
  });
}

test('native loader reads one Linux report and loads only the shipped file by absolute path', async t => {
  const { file, load, report } = await nativePackage(t);
  const binding = { bridgeProtocolVersion: () => 1, startTui: t.mock.fn(), pushEvents() {}, dispose() {} };
  const dlopen = t.mock.method(process, 'dlopen', (mod: NodeModule) => { mod.exports = binding; });
  const native = load();
  native.startTui({ initialEvents: [], onAction() {} });
  assert.equal(binding.startTui.mock.callCount(), 1);
  assert.equal(Reflect.get(binding.startTui.mock.calls[0]!.arguments[0], 'protocolVersion'), 1);
  assert.equal(report.mock.callCount(), 1);
  assert.equal(dlopen.mock.callCount(), 1);
  assert.equal(dlopen.mock.calls[0]?.arguments[1], realpathSync(file));
});

test('Linux clipboard helpers receive display variables without credentials', () => {
  const display = { DISPLAY: ':0', WAYLAND_DISPLAY: 'wayland-0', XDG_RUNTIME_DIR: '/run/user/1000' };
  assert.deepEqual(helperEnv({ ...display, MODEL_API_KEY: 'fixture', ORCA_TOKEN: 'fixture' }), display);
});
