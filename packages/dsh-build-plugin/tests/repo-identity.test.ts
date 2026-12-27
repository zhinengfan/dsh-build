/**
 * `/resume` 位置数据面的 Git 身份解析：仓库身份（common dir / worktree 根）与
 * 会话详情事实（分支 / detached HEAD / 工作区状态）。
 *
 * 合同（面板重设计 / 位置细化）：
 * - 身份：一次 `rev-parse --show-toplevel --git-common-dir` 同时拿 worktree 根
 *   与 common dir（同 clone 的 worktree common dir 相同；不同 clone 不合并）；
 * - 详情：一次 `git status --porcelain=v2 --branch` 同时拿分支、detached 标记与
 *   工作区状态；这一步失败只丢详情，**不影响**已经拿到的身份；
 * - 非 Git / 已删除 / git 不可用 / 超时一律如实分类，绝不把未知冒充成属于/不属于；
 * - 按 cwd 去重、缓存（TTL）、8 路并发、soft deadline，避免阻塞打开面板。
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { mkdir, mkdtemp, realpath, rm, symlink } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, resolve as resolvePath } from 'node:path';

import {
  REPO_IDENTITY_TTL_MS,
  RepoIdentityResolver,
  sanitizedGitEnv,
  type RepoExec,
  type RepoExecResult,
} from '../src/runtime/repo-identity.js';

const tempDir = async (): Promise<string> => mkdtemp(join(tmpdir(), 'dsh-resume-repo-'));

interface FakeCall {
  cwd: string;
  args: readonly string[];
  env: NodeJS.ProcessEnv;
}

/** Fake git：按子命令路由；记录每次 spawn。 */
function fakeGit(handlers: {
  roots: (cwd: string) => RepoExecResult | Promise<RepoExecResult>;
  head?: (cwd: string) => RepoExecResult | Promise<RepoExecResult>;
}): { exec: RepoExec; calls: FakeCall[] } {
  const calls: FakeCall[] = [];
  const exec: RepoExec = async (file, args, options) => {
    assert.equal(file, 'git');
    calls.push({ cwd: options.cwd, args, env: options.env });
    if (args[0] === 'rev-parse') return handlers.roots(options.cwd);
    if (args[0] === 'symbolic-ref') {
      assert.ok(handlers.head !== undefined, '详情命令只在身份成立后发出');
      return handlers.head(options.cwd);
    }
    throw new Error(`unexpected git subcommand: ${String(args[0])}`);
  };
  return { exec, calls };
}

/** 一个干净的、在 main 分支上的身份命令输出。 */
function rootsOutput(cwd: string, commonDir = `${cwd}/.git`): RepoExecResult {
  return { code: 0, stdout: `${cwd}\n${commonDir}\n`, stderr: '' };
}

/** `git symbolic-ref --short -q HEAD` 的输出：分支名 / detached（退出码 1）。 */
function headOutput(branch?: string): RepoExecResult {
  return branch === undefined
    ? { code: 1, stdout: '', stderr: '' }
    : { code: 0, stdout: `${branch}\n`, stderr: '' };
}

test('sanitizedGitEnv：剔除会劫持按 cwd 解析的变量，保留 PATH/HOME', () => {
  const env = sanitizedGitEnv({
    PATH: '/usr/bin',
    HOME: '/home/u',
    GIT_DIR: '/evil/.git',
    GIT_WORK_TREE: '/evil',
    GIT_COMMON_DIR: '/evil/.git',
    GIT_CEILING_DIRECTORIES: '/',
    GIT_PREFIX: 'sub/',
    GIT_INDEX_FILE: '/evil/index',
  });
  assert.equal(env.PATH, '/usr/bin');
  assert.equal(env.HOME, '/home/u');
  for (const key of [
    'GIT_DIR',
    'GIT_WORK_TREE',
    'GIT_COMMON_DIR',
    'GIT_CEILING_DIRECTORIES',
    'GIT_PREFIX',
    'GIT_INDEX_FILE',
  ]) {
    assert.equal(env[key], undefined, `${key} must be stripped`);
  }
});

test('normalizeGitConfigEnv：半套 GIT_CONFIG_* 整套剔除，完整的一套原样保留', () => {
  // 真实故障形态：启动器只导出了 COUNT 与 VALUE_n，KEY_n 丢了 —— git 每次
  // 调用都 `missing config key GIT_CONFIG_KEY_0`，仓库身份全部 unknown。
  const half = sanitizedGitEnv({
    PATH: '/usr/bin',
    GIT_CONFIG_COUNT: '2',
    GIT_CONFIG_VALUE_0: 'a',
    GIT_CONFIG_VALUE_1: 'b',
  });
  assert.equal(half.GIT_CONFIG_COUNT, undefined);
  assert.equal(half.GIT_CONFIG_VALUE_0, undefined);
  assert.equal(half.GIT_CONFIG_VALUE_1, undefined);
  assert.equal(half.PATH, '/usr/bin');
  // COUNT 不是数字 / 为负：同样不是可用机制。
  assert.equal(
    sanitizedGitEnv({ GIT_CONFIG_COUNT: 'nope', GIT_CONFIG_KEY_0: 'a.b', GIT_CONFIG_VALUE_0: 'v' })
      .GIT_CONFIG_COUNT,
    undefined,
  );
  assert.equal(
    sanitizedGitEnv({ GIT_CONFIG_COUNT: '-1', GIT_CONFIG_KEY_0: 'a.b', GIT_CONFIG_VALUE_0: 'v' })
      .GIT_CONFIG_COUNT,
    undefined,
  );
  // 完整、有效的一套是合法机制：一个字都不动（含空 value）。
  const full = sanitizedGitEnv({
    PATH: '/usr/bin',
    GIT_CONFIG_COUNT: '2',
    GIT_CONFIG_KEY_0: 'core.pager',
    GIT_CONFIG_VALUE_0: 'cat',
    GIT_CONFIG_KEY_1: 'user.name',
    GIT_CONFIG_VALUE_1: '',
  });
  assert.equal(full.GIT_CONFIG_COUNT, '2');
  assert.equal(full.GIT_CONFIG_KEY_0, 'core.pager');
  assert.equal(full.GIT_CONFIG_VALUE_0, 'cat');
  assert.equal(full.GIT_CONFIG_KEY_1, 'user.name');
  assert.equal(full.GIT_CONFIG_VALUE_1, '');
  // COUNT=0（无配对）本身合法，不算半套。
  assert.equal(sanitizedGitEnv({ GIT_CONFIG_COUNT: '0' }).GIT_CONFIG_COUNT, '0');
  // 没有 COUNT 时 KEY/VALUE 被 git 忽略，不属于本机制，保持原样。
  assert.equal(sanitizedGitEnv({ GIT_CONFIG_KEY_0: 'a.b' }).GIT_CONFIG_KEY_0, 'a.b');
});

test('身份：一次 rev-parse 同时拿 worktree 根与 common dir；详情取该 cwd 自己的事实', async () => {
  const dir = await tempDir();
  try {
    const canonical = await realpath(dir);
    const { exec, calls } = fakeGit({
      roots: () => ({ code: 0, stdout: `${dir}\n../../.git\n`, stderr: '' }),
      head: () => headOutput('main'),
    });
    const identity = await new RepoIdentityResolver({ exec }).resolve(dir);
    assert.equal(identity.dirStatus, 'dir');
    assert.equal(identity.repoStatus, 'repo');
    assert.deepEqual(
      calls.map((call) => call.args[0]),
      ['rev-parse', 'symbolic-ref'],
      '身份命令 → 详情命令',
    );
    assert.equal(identity.commonDir, resolvePath(dir, '../../.git'), '相对 common dir 按 cwd 解析');
    assert.equal(identity.worktreeRoot, canonical, 'worktree 根 canonical 化');
    assert.equal(identity.gitBranch, 'main');
    assert.equal(identity.gitHeadDetached, undefined);
    assert.equal(calls[0]?.cwd, dir);
    assert.deepEqual(calls[1]?.args, ['symbolic-ref', '--short', '-q', 'HEAD']);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test('分支读取：正常分支 / detached HEAD / 读不到只丢详情、身份不受影响', async () => {
  const dir = await tempDir();
  try {
    const detached = await new RepoIdentityResolver({
      exec: fakeGit({ roots: () => rootsOutput(dir), head: () => headOutput(undefined) }).exec,
    }).resolve(dir);
    assert.equal(detached.repoStatus, 'repo');
    assert.equal(detached.gitBranch, undefined, 'detached HEAD 没有分支名');
    assert.equal(detached.gitHeadDetached, true);

    const failed = await new RepoIdentityResolver({
      exec: fakeGit({
        roots: () => rootsOutput(dir),
        head: () => ({ code: 2, stdout: '', stderr: 'boom' }),
      }).exec,
    }).resolve(dir);
    assert.equal(failed.repoStatus, 'repo');
    assert.equal(failed.gitBranch, undefined, '非 1 的失败不冒充 detached');
    assert.equal(failed.gitHeadDetached, undefined);

    const empty = await new RepoIdentityResolver({
      exec: fakeGit({
        roots: () => rootsOutput(dir),
        head: () => ({ code: 0, stdout: '  \n', stderr: '' }),
      }).exec,
    }).resolve(dir);
    assert.equal(empty.repoStatus, 'repo');
    assert.equal(empty.gitBranch, undefined, '空输出不猜分支');

    const spawning = await new RepoIdentityResolver({
      exec: fakeGit({
        roots: () => rootsOutput(dir),
        head: () => {
          throw new Error('spawn git ENOENT');
        },
      }).exec,
    }).resolve(dir);
    assert.equal(spawning.repoStatus, 'repo');
    assert.equal(spawning.gitBranch, undefined);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test('repo：从半套 GIT_CONFIG_* 环境启动时，git 子进程收到的是修好的环境', async () => {
  const dir = await tempDir();
  const saved = {
    count: process.env.GIT_CONFIG_COUNT,
    key0: process.env.GIT_CONFIG_KEY_0,
    value0: process.env.GIT_CONFIG_VALUE_0,
    value1: process.env.GIT_CONFIG_VALUE_1,
  };
  process.env.GIT_CONFIG_COUNT = '2';
  delete process.env.GIT_CONFIG_KEY_0;
  process.env.GIT_CONFIG_VALUE_0 = 'a';
  process.env.GIT_CONFIG_VALUE_1 = 'b';
  try {
    const { exec, calls } = fakeGit({ roots: () => rootsOutput(dir, `${dir}/.git`) });
    const identity = await new RepoIdentityResolver({ exec }).resolve(dir);
    assert.equal(identity.repoStatus, 'repo', '半套环境不应把仓库身份打成 unknown');
    for (const call of calls) {
      assert.equal(call.env.GIT_CONFIG_COUNT, undefined, '半套 COUNT 不得进入 git 子进程');
      assert.equal(call.env.GIT_CONFIG_VALUE_0, undefined);
      assert.equal(call.env.GIT_CONFIG_VALUE_1, undefined);
      assert.equal(call.env.PATH, process.env.PATH, '其余环境原样保留');
    }
  } finally {
    for (const [name, value] of [
      ['GIT_CONFIG_COUNT', saved.count],
      ['GIT_CONFIG_KEY_0', saved.key0],
      ['GIT_CONFIG_VALUE_0', saved.value0],
      ['GIT_CONFIG_VALUE_1', saved.value1],
    ] as const) {
      if (value === undefined) delete process.env[name];
      else process.env[name] = value;
    }
    await rm(dir, { recursive: true, force: true });
  }
});

test('同仓库多 worktree：common dir 相同则项目身份相同；不同 clone 不合并', async () => {
  const a = await tempDir();
  const b = await tempDir();
  const sharedCommon = resolvePath(a, '..', 'shared.git');
  const { exec } = fakeGit({
    roots: (cwd) => ({ code: 0, stdout: `${cwd}\n${sharedCommon}\n`, stderr: '' }),
  });
  const resolver = new RepoIdentityResolver({ exec });
  const [ia, ib] = await Promise.all([resolver.resolve(a), resolver.resolve(b)]);
  assert.equal(ia.commonDir, ib.commonDir, '两个 worktree 的仓库身份相同');
  assert.notEqual(ia.worktreeRoot, ib.worktreeRoot, 'worktree 根各不相同');

  const otherCommon = resolvePath(a, '..', 'other.git');
  const { exec: execOther } = fakeGit({
    roots: (cwd) => ({
      code: 0,
      stdout: `${cwd}\n${cwd === b ? otherCommon : sharedCommon}\n`,
      stderr: '',
    }),
  });
  const resolverOther = new RepoIdentityResolver({ exec: execOther });
  const [ia2, ib2] = await Promise.all([resolverOther.resolve(a), resolverOther.resolve(b)]);
  assert.notEqual(ia2.commonDir, ib2.commonDir, '不同 clone 不按 remote 合并');
  await rm(a, { recursive: true, force: true });
  await rm(b, { recursive: true, force: true });
});

test('失败分类：非 Git / 目录已删除 / git 不可用 / 相对路径 / 其它错误', async t => {
  t.mock.property(process, 'env', { ...process.env, LC_ALL: 'zh_CN.UTF-8', LANGUAGE: 'zh_CN' });
  const dir = await tempDir();
  try {
    const { exec, calls } = fakeGit({
      roots: () => ({
        code: 128,
        stdout: '',
        stderr: 'fatal: not a git repository (or any of the parent directories): .git',
      }),
    });
    assert.equal((await new RepoIdentityResolver({ exec }).resolve(dir)).repoStatus, 'not-git');
    assert.equal(calls[0]?.env.LC_ALL, 'C');
    assert.equal(calls[0]?.env.LANGUAGE, undefined);
    assert.equal(process.env.LC_ALL, 'zh_CN.UTF-8');
    assert.deepEqual(
      calls.map((call) => call.args[0]),
      ['rev-parse'],
      '非 Git 目录不再浪费第二次 spawn',
    );

    const missing = new RepoIdentityResolver({
      exec: fakeGit({ roots: () => ({ code: 0, stdout: '', stderr: '' }) }).exec,
    });
    const missingIdentity = await missing.resolve(join(dir, 'does-not-exist'));
    assert.equal(missingIdentity.dirStatus, 'missing');
    assert.equal(missingIdentity.repoStatus, 'missing');

    const gitMissing = new RepoIdentityResolver({
      exec: (async () => {
        const error = new Error('spawn git ENOENT') as Error & { code?: string };
        error.code = 'ENOENT';
        throw error;
      }) as RepoExec,
    });
    assert.equal((await gitMissing.resolve(dir)).repoStatus, 'git-unavailable');

    const relative = await new RepoIdentityResolver({
      exec: fakeGit({ roots: () => ({ code: 0, stdout: '', stderr: '' }) }).exec,
    }).resolve('relative/dir');
    assert.equal(relative.repoStatus, 'unknown', '相对 cwd 直接判 unknown');

    const weird = new RepoIdentityResolver({
      exec: fakeGit({ roots: () => ({ code: 1, stdout: '', stderr: 'boom' }) }).exec,
    });
    assert.equal((await weird.resolve(dir)).repoStatus, 'unknown');
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test('Git discovery accepts only complete mount point diagnostics in directories without a Git marker', async t => {
  const dir = await tempDir();
  t.after(() => rm(dir, { recursive: true, force: true }));
  const root = 'fatal: not a git repository (or any parent up to mount point /)';
  const mounted = 'fatal: not a git repository (or any parent up to mount point /mnt/资料 (work))';
  const note = 'Stopping at filesystem boundary (GIT_DISCOVERY_ACROSS_FILESYSTEM not set).';
  const status = async (stderr: string, code: number | null = 128, stdout = '') => {
    const { exec } = fakeGit({ roots: () => ({ code, stdout, stderr }) });
    return (await new RepoIdentityResolver({ exec }).resolve(dir)).repoStatus;
  };
  assert.equal(await status(`${root}\n${note}\n`), 'not-git');
  assert.equal(await status(mounted), 'not-git');
  assert.equal(await status(`${mounted}\r\n${note}\r\n`), 'not-git');
  assert.equal(await status('fatal: not a git repository (or any parent up to mount point )'), 'unknown');
  assert.equal(await status(`${root}\nPermission denied`), 'unknown');
  assert.equal(await status(`${root}\n${note}\nfatal: bad config`), 'unknown');
  assert.equal(await status('fatal: not a git repository: /broken'), 'unknown');
  assert.equal(await status(root, 1), 'unknown');
  assert.equal(await status(root, null), 'unknown');
  assert.equal(await status(root, 128, 'unexpected'), 'unknown');
  await mkdir(join(dir, '.git'));
  assert.equal(await status(root), 'unknown');
});

test('a damaged .git marker is unknown even when Git reports the usual non-repository error', async t => {
  const dir = await tempDir();
  t.after(() => rm(dir, { recursive: true }));
  const nested = join(dir, 'child');
  await mkdir(nested);
  const { exec } = fakeGit({ roots: () => ({
    code: 128, stdout: '', stderr: 'fatal: not a git repository (or any of the parent directories): .git',
  }) });
  const status = async () => (await new RepoIdentityResolver({ exec }).resolve(nested)).repoStatus;
  assert.equal(await status(), 'not-git');
  await mkdir(join(dir, '.git'));
  assert.equal(await status(), 'unknown');
  await rm(join(dir, '.git'), { recursive: true });
  await symlink('missing', join(nested, '.git'));
  assert.equal(await status(), 'unknown');
});

test('缓存与并发去重：TTL 内同 cwd 只探测一次，并发请求共享一次探测', async () => {
  const dir = await tempDir();
  try {
    let now = 0;
    const { exec, calls } = fakeGit({ roots: () => rootsOutput(dir, `${dir}/.git`) });
    const resolver = new RepoIdentityResolver({ exec, now: () => now, ttlMs: REPO_IDENTITY_TTL_MS });
    const [first, second] = await Promise.all([resolver.resolve(dir), resolver.resolve(dir)]);
    assert.equal(first.commonDir, second.commonDir);
    assert.equal(calls.length, 2, '并发共享一次探测（身份 + 详情各一次 spawn）');
    await resolver.resolve(dir);
    assert.equal(calls.length, 2, 'TTL 内复用缓存');
    now = REPO_IDENTITY_TTL_MS + 1;
    await resolver.resolve(dir);
    assert.equal(calls.length, 4, 'TTL 过期后重新探测');
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test('resolveMany：按 cwd 去重 + soft deadline 把未完成项标 unknown', async () => {
  const a = await tempDir();
  const b = await tempDir();
  try {
    const { exec, calls } = fakeGit({ roots: (cwd) => rootsOutput(cwd, `${cwd}/.git`) });
    const resolver = new RepoIdentityResolver({ exec, concurrency: 2 });
    const map = await resolver.resolveMany([a, a, b, ' '], 1_000);
    assert.equal(
      calls.filter((call) => call.args[0] === 'rev-parse').length,
      2,
      '重复 cwd 只探测一次，空串忽略',
    );
    assert.equal(map.get(a)?.repoStatus, 'repo');
    assert.equal(map.get(b)?.repoStatus, 'repo');

    const hanging = new RepoIdentityResolver({
      exec: (() => new Promise<RepoExecResult>(() => {})) as RepoExec,
    });
    const started = Date.now();
    const timed = await hanging.resolveMany([a, b], 20);
    assert.ok(Date.now() - started < 1_000, 'deadline 不阻塞');
    assert.equal(timed.get(a)?.repoStatus, 'unknown');
    assert.equal(timed.get(b)?.repoStatus, 'unknown');
  } finally {
    await rm(a, { recursive: true, force: true });
    await rm(b, { recursive: true, force: true });
  }
});

test('真实 git：未提交分支 / 正常分支 / detached HEAD / 同 clone 的 worktree', async () => {
  const root = await tempDir();
  const repo = join(root, 'worktree-a');
  const sibling = join(root, 'worktree-b');
  // 测试自己的 git 调用也用同一份净化环境：本机可能从半套 GIT_CONFIG_* 启动。
  const runGit = (cwd: string, args: readonly string[]): string =>
    execFileSync('git', ['-c', 'user.name=t', '-c', 'user.email=t@t', ...args], {
      cwd,
      env: sanitizedGitEnv(process.env),
    }).toString();
  try {
    await mkdir(repo, { recursive: true });
    runGit(repo, ['init']);
    // 还没有第一个 commit：仓库身份与分支都已存在（HEAD 指向分支，只是没有 commit）。
    const unborn = await new RepoIdentityResolver().resolve(repo);
    assert.equal(unborn.repoStatus, 'repo');
    assert.equal(unborn.worktreeRoot, await realpath(repo));
    assert.equal(unborn.gitBranch, runGit(repo, ['symbolic-ref', '--short', 'HEAD']).trim());
    assert.equal(unborn.gitHeadDetached, undefined);

    writeFileSync(join(repo, 'a.txt'), 'hello\n');
    runGit(repo, ['add', '-A']);
    runGit(repo, ['commit', '-m', 'init']);

    const onBranch = await new RepoIdentityResolver().resolve(repo);
    assert.equal(onBranch.gitBranch, runGit(repo, ['symbolic-ref', '--short', 'HEAD']).trim());
    assert.equal(onBranch.gitHeadDetached, undefined);

    runGit(repo, ['worktree', 'add', '-b', 'sibling-branch', sibling]);
    const main = await new RepoIdentityResolver().resolve(repo);
    const side = await new RepoIdentityResolver().resolve(sibling);
    assert.equal(side.repoStatus, 'repo');
    assert.equal(side.commonDir, main.commonDir, '同一 clone 的 worktree 共享 common dir');
    assert.notEqual(side.worktreeRoot, main.worktreeRoot, '各自的 worktree 根不同');
    assert.equal(side.gitBranch, 'sibling-branch', '详情报该 worktree 自己的分支');

    runGit(repo, ['checkout', '--detach']);
    const detached = await new RepoIdentityResolver().resolve(repo);
    assert.equal(detached.gitBranch, undefined, 'detached HEAD 没有分支名');
    assert.equal(detached.gitHeadDetached, true);
    assert.equal(detached.worktreeRoot, await realpath(repo), 'detached 不影响 worktree 身份');

    const outside = await tempDir();
    try {
      assert.equal((await new RepoIdentityResolver().resolve(outside)).repoStatus, 'not-git');
    } finally {
      await rm(outside, { recursive: true, force: true });
    }
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});
