/**
 * 真实产品组合门（pinned host 0.3.0-rc.4）：
 * - 产品 profile 的 bundle 列表仍是 `dsh-base` + `@dsh-build/plugin`；
 * - 本仓库 bundle 的 cordis.patch.yml 必须插入官方 `sessionStats` 投影；
 * - 宿主 loader 的 profile 装载 / patch 合成 / 运行时解析必须把
 *   `@deepseek-ai/dsh-session-stats` 解析到安装自带的同版本包，且该模块
 *   声明的 `inject` 与 `apply` 与投影 registry 契约一致。
 *
 * 这条测试刻意走 host 的 `dsh-app-boot` 真实代码路径，而不是按源码推断：
 * 组合缺口（dsh-base 有 token-meter、没有 session-stats）只有在真实装载器
 * 里才能被抓住。宿主安装由项目锁文件供应，与 `pnpm link:host` /
 * 探针共用同一规则；没有宿主安装时测试失败而不是静默跳过。
 */
import { test } from 'node:test';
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
import { parse } from 'yaml';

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

interface BootModule {
  loadProfileDirectory(binName: string, dir: string, installAnchor: string): BootProfile;
  composeEntries(layers: readonly unknown[][]): Array<{ id?: string; name?: string }>;
  createRuntimeResolution(options: {
    installAnchor: string;
    profile: BootProfile;
    home: string;
  }): Promise<{ entries: RuntimeEntry[] }>;
}

test('product composition: base + bundle resolves official sessionStats from the pinned host', async () => {
  const { resolveHostInstall } = await import(pathToFileURL(resolve('../../scripts/lib/host-install.mjs')).href) as {
    resolveHostInstall(): string;
  };
  const hostRoot = resolveHostInstall();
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

  // 本仓库 bundle patch 必须插入 session-stats（dsh-base 不提供）。
  const document = parse(readFileSync(resolve('cordis.patch.yml'), 'utf8')) as unknown;
  const rows: Array<Record<string, unknown>> = [];
  const flatten = (value: unknown): void => {
    if (!Array.isArray(value)) return;
    for (const item of value) {
      if (item === null || typeof item !== 'object') continue;
      const record = item as Record<string, unknown>;
      rows.push(record);
      flatten(record['insert']);
    }
  };
  flatten(document);
  const changes = '@deepseek-ai/dsh-workspace-changes';
  assert.deepEqual(rows.filter(row => row['name'] === changes), [{ id: 'workspace-changes', name: changes }]);
  const statsRows = rows.filter((row) => row['name'] === '@deepseek-ai/dsh-session-stats');
  assert.equal(statsRows.length, 1, 'exactly one session-stats row');
  assert.equal(statsRows[0]!['id'], 'session-stats');

  // 用宿主自己的 profile loader + 运行时解析验证：真实组合里 sessionStats
  // 由安装自带的同版本包提供，bundle 没有跳过的层。
  const boot = await importHost<BootModule>(
    hostRoot,
    '@deepseek-ai/dsh-app-boot',
  );
  const profileDir = mkdtempSync(join(tmpdir(), 'dsh-build-composition-'));
  const pluginRoot = resolve('.');
  mkdirSync(join(profileDir, 'node_modules', '@dsh-build'), { recursive: true });
  symlinkSync(pluginRoot, join(profileDir, 'node_modules', '@dsh-build', 'plugin'), 'dir');
  writeFileSync(
    join(profileDir, 'package.json'),
    JSON.stringify({
      name: 'dsh-profile-composition-test',
      private: true,
      dsh: { profile: { bundles: ['@deepseek-ai/dsh-base', '@dsh-build/plugin'] } },
    }),
  );

  try {
    const profile = boot.loadProfileDirectory('dsh', profileDir, join(hostRoot, 'package.json'));
    assert.deepEqual(profile.skippedBundles, [], 'both product bundles load');
    assert.deepEqual(
      profile.layers.map((layer) => layer.packageName),
      ['@deepseek-ai/dsh-base', '@dsh-build/plugin'],
    );

    const tree = boot.composeEntries(profile.layers.map((layer) => layer.patches));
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

test('host peer check rejects a same-version second instance without repairing it', (t) => {
  const artifacts = resolve('../../.artifacts');
  mkdirSync(artifacts, { recursive: true });
  const profile = mkdtempSync(join(artifacts, 'check-host-peer-'));
  t.after(() => rmSync(profile, { recursive: true, force: true }));
  cpSync('package.json', join(profile, 'package.json'));
  const link = (mode: '--check-profile' | '--profile', root = profile) =>
    spawnSync(process.execPath, ['scripts/link-host-packages.mjs', mode, root], { encoding: 'utf8' });
  const check = (mode: '--check-profile' | '--profile', root = profile) => {
    const result = link(mode, root);
    assert.equal(result.status, 0, result.stderr);
  };
  check('--check-profile', resolve('.'));
  check('--profile');
  check('--check-profile');

  const peer = join(profile, 'node_modules/@deepseek-ai/dsh-session');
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
