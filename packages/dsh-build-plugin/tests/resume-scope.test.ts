/**
 * `/resume` 位置滤镜（当前项目 / 当前工作树）与会话详情数据层的合同测试。
 *
 * 合同（细化）：
 * - 当前项目：Git = 同一个 **common dir**（同一 clone 的所有 worktree 同属一个
 *   项目；不同 clone 即使 remote 相同也不合并）；非 Git = 当前目录本身。
 * - 当前工作树：行 cwd 落在**同一个 worktree 根**（根自身及其子目录）；
 *   同 clone 的兄弟 worktree 不算；非 Git 没有工作树档（不可用 + 原因）。
 * - 无法判定（无 cwd / 已删除 / 探测失败）⇒ 布尔值省略（`undefined`），只进
 *   「全部」；只有确证不属于才 `false`。
 * - 行详情（worktreePath / gitBranch / gitStatus 判别位）取该行自己的 cwd；
 *   `gitStatus` 每个会话都给值（ok / not-git / detached / unknown），路径与
 *   分支只在真的读到且是 Git 工作树时给出，绝不补默认值。
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';

import type { CwdIdentity } from '../src/runtime/repo-identity.js';
import { applyResumeLocation, projectTreeIds, resolveResumeScopes } from '../src/runtime/resume-scope.js';
import type { PickerSession } from '../src/types.js';

/** 一个 Git 仓库行身份。 */
function repoIdentity(
  dir: string,
  options: {
    commonDir?: string;
    worktreeRoot?: string;
    gitBranch?: string;
    gitHeadDetached?: true;
  } = {},
): CwdIdentity {
  return {
    dirStatus: 'dir',
    dir,
    repoStatus: 'repo',
    commonDir: options.commonDir ?? `${dir}/.git`,
    worktreeRoot: options.worktreeRoot ?? dir,
    ...(options.gitBranch === undefined ? {} : { gitBranch: options.gitBranch }),
    ...(options.gitHeadDetached === true ? { gitHeadDetached: true } : {}),
  };
}

/** 非 Git 但存在的目录。 */
function plainIdentity(dir: string): CwdIdentity {
  return { dirStatus: 'dir', dir, repoStatus: 'not-git' };
}

/** 已删除的 cwd。 */
function missingIdentity(): CwdIdentity {
  return { dirStatus: 'missing', repoStatus: 'missing' };
}

function resolverFor(identities: Record<string, CwdIdentity>) {
  const requests: string[][] = [];
  return {
    requests,
    resolver: {
      resolveMany: async (cwds: readonly string[]) => {
        requests.push([...cwds]);
        const map = new Map<string, CwdIdentity>();
        for (const raw of cwds) {
          const identity = identities[raw];
          if (identity !== undefined) map.set(raw, identity);
        }
        return map;
      },
    },
  };
}

test('Git 当前项目：同 clone 的兄弟 worktree 只进项目，不进工作树', async () => {
  const shared = '/canon/clone/.git';
  const { resolver, requests } = resolverFor({
    '/w/main': repoIdentity('/canon/main', {
      commonDir: shared,
      worktreeRoot: '/canon/main',
      gitBranch: 'main',
    }),
    '/w/main/src': repoIdentity('/canon/main/src', {
      commonDir: shared,
      worktreeRoot: '/canon/main',
      gitBranch: 'main',
    }),
    '/w/sibling': repoIdentity('/canon/sibling', {
      commonDir: shared,
      worktreeRoot: '/canon/sibling',
      gitBranch: 'sibling',
    }),
    '/w/other': repoIdentity('/canon/other', {
      commonDir: '/canon/other-clone/.git',
      worktreeRoot: '/canon/other',
      gitBranch: 'main',
    }),
    '/w/plain': plainIdentity('/canon/plain'),
    '/w/gone': missingIdentity(),
  });
  const rows: PickerSession[] = [
    { sessionId: 'same', cwd: '/w/main' },
    { sessionId: 'subdir', cwd: '/w/main/src' },
    { sessionId: 'sibling', cwd: '/w/sibling' },
    { sessionId: 'clone', cwd: '/w/other' },
    { sessionId: 'plain', cwd: '/w/plain' },
    { sessionId: 'gone', cwd: '/w/gone' },
    { sessionId: 'no-cwd' },
  ];
  const summary = await resolveResumeScopes({
    rows,
    currentCwd: '/w/main',
    resolver: resolver,
  });
  assert.equal(summary.projectScopeAvailable, true);
  assert.equal(summary.projectScopeReason, undefined);
  assert.equal(summary.worktreeScopeAvailable, true);
  assert.equal(summary.worktreeScopeReason, undefined);
  assert.equal(summary.locations[0]?.inCurrentProject, true);
  assert.equal(summary.locations[0]?.inCurrentWorktree, true);
  assert.equal(summary.locations[0]?.gitStatus, 'ok');
  assert.equal(summary.locations[4]?.gitStatus, 'not-git', '非 Git 有明确的判别位');
  assert.equal(summary.locations[5]?.gitStatus, 'unknown', '已删除路径 = 无法判定');
  assert.equal(summary.locations[1]?.inCurrentProject, true, '子目录属于同一 clone');
  assert.equal(summary.locations[1]?.inCurrentWorktree, true, '子目录属于同一 worktree 根');
  assert.equal(summary.locations[2]?.inCurrentProject, true, '兄弟 worktree 同项目');
  assert.equal(summary.locations[2]?.inCurrentWorktree, false, '兄弟 worktree 不是当前工作树');
  assert.equal(summary.locations[3]?.inCurrentProject, false, '不同 clone 不按 remote 合并');
  assert.equal(summary.locations[3]?.inCurrentWorktree, false);
  assert.equal(summary.locations[4]?.inCurrentProject, false);
  assert.equal(summary.locations[4]?.inCurrentWorktree, false);
  assert.equal(summary.locations[5]?.inCurrentProject, undefined, '已删除：无法判定 ≠ 不属于');
  assert.equal(summary.locations[5]?.inCurrentWorktree, undefined);
  assert.equal(summary.locations[6]?.inCurrentProject, undefined, '无 cwd：无法判定');
  assert.equal(summary.locations[6]?.inCurrentWorktree, undefined);
  // 一次批量解析：行 cwd 按载荷顺序 + 当前 cwd（空 cwd 的行不投入）。
  assert.deepEqual(requests, [
    ['/w/main', '/w/main/src', '/w/sibling', '/w/other', '/w/plain', '/w/gone', '/w/main'],
  ]);
});

test('行详情取该行自己的 cwd：worktree 根 / 分支 / 状态；非 Git 与已删除省略', async () => {
  const shared = '/canon/clone/.git';
  const { resolver } = resolverFor({
    '/w/parent': repoIdentity('/canon/parent', {
      commonDir: shared,
      worktreeRoot: '/canon/parent',
      gitBranch: 'main',
    }),
    '/w/parent/sub': repoIdentity('/canon/parent/sub', {
      commonDir: shared,
      worktreeRoot: '/canon/parent',
      gitBranch: 'release/1.2',
    }),
    '/w/plain': plainIdentity('/canon/plain'),
    '/w/gone': missingIdentity(),
  });
  const summary = await resolveResumeScopes({
    rows: [
      { sessionId: 'parent', cwd: '/w/parent' },
      { sessionId: 'sub', cwd: '/w/parent/sub' },
      { sessionId: 'plain', cwd: '/w/plain' },
      { sessionId: 'gone', cwd: '/w/gone' },
    ],
    currentCwd: '/w/parent',
    resolver: resolver,
  });
  assert.deepEqual(summary.locations[0], {
    inCurrentProject: true,
    inCurrentWorktree: true,
    worktreePath: '/canon/parent',
    gitBranch: 'main',
    gitStatus: 'ok',
  });
  assert.equal(summary.locations[1]?.worktreePath, '/canon/parent', '子目录的详情仍报 worktree 根');
  assert.equal(summary.locations[1]?.gitBranch, 'release/1.2', '分支取该行自己的工作树');
  assert.equal(summary.locations[2]?.worktreePath, undefined, '非 Git 没有 worktree 路径');
  assert.equal(summary.locations[2]?.gitBranch, undefined);
  assert.equal(summary.locations[2]?.gitStatus, 'not-git');
  assert.deepEqual(summary.locations[2], {
    inCurrentProject: false,
    inCurrentWorktree: false,
    gitStatus: 'not-git',
  });
  assert.deepEqual(summary.locations[3], { gitStatus: 'unknown' }, '已删除路径：详情不可判定');
});

test('repo 但分支读不到：判别位如实 unknown，worktree 路径与归属保留', async () => {
  // 真实形态：身份命令成功（仓库身份 + worktree 根已知），分支命令
  // 失败/超时/输出为空 —— 既没有分支名，也没有 detached 证据。
  const shared = '/canon/clone/.git';
  const { resolver } = resolverFor({
    '/w/main': repoIdentity('/canon/main', { commonDir: shared }),
    '/w/main/src': repoIdentity('/canon/main/src', {
      commonDir: shared,
      worktreeRoot: '/canon/main',
    }),
    '/w/sibling': repoIdentity('/canon/sibling', {
      commonDir: shared,
      worktreeRoot: '/canon/sibling',
    }),
  });
  const summary = await resolveResumeScopes({
    rows: [
      { sessionId: 'root', cwd: '/w/main' },
      { sessionId: 'sub', cwd: '/w/main/src' },
      { sessionId: 'sibling', cwd: '/w/sibling' },
    ],
    currentCwd: '/w/main',
    resolver,
  });
  assert.deepEqual(summary.locations[0], {
    inCurrentProject: true,
    inCurrentWorktree: true,
    worktreePath: '/canon/main',
    gitStatus: 'unknown',
  });
  assert.equal(summary.locations[1]?.gitStatus, 'unknown', '读不到分支 ≠ 正常');
  assert.equal(summary.locations[1]?.worktreePath, '/canon/main', 'worktree 根仍如实给出');
  assert.equal(summary.locations[2]?.gitStatus, 'unknown');
  assert.equal(summary.locations[2]?.inCurrentProject, true, '归属判定不受分支读取失败影响');
  assert.equal(summary.locations[2]?.inCurrentWorktree, false);
  assert.equal(summary.projectScopeAvailable, true);
  assert.equal(summary.worktreeScopeAvailable, true);
});

test('detached HEAD：没有分支名，判别位如实是 detached', async () => {
  const { resolver } = resolverFor({
    '/w/detached': repoIdentity('/canon/detached', {
      worktreeRoot: '/canon/detached',
      gitHeadDetached: true,
    }),
  });
  const summary = await resolveResumeScopes({
    rows: [{ sessionId: 'detached', cwd: '/w/detached' }],
    currentCwd: '/w/detached',
    resolver: resolver,
  });
  const location = summary.locations[0];
  assert.equal(location?.gitBranch, undefined, 'detached HEAD 没有分支名');
  assert.equal(location?.gitStatus, 'detached');
  assert.equal(location?.worktreePath, '/canon/detached', 'worktree 身份仍然可用');
  assert.equal(summary.projectScopeAvailable, true);
  assert.equal(summary.worktreeScopeAvailable, true);
});

test('非 Git 当前项目：项目 = 当前目录；工作树档不可用并给原因', async () => {
  const { resolver } = resolverFor({
    '/w/plain': plainIdentity('/canon/plain'),
    '/w/plain/sub': plainIdentity('/canon/plain/sub'),
    '/w/other': plainIdentity('/canon/other'),
    '/w/repo': repoIdentity('/canon/repo', { commonDir: '/canon/repo/.git' }),
  });
  const summary = await resolveResumeScopes({
    rows: [
      { sessionId: 'same', cwd: '/w/plain' },
      { sessionId: 'sub', cwd: '/w/plain/sub' },
      { sessionId: 'other', cwd: '/w/other' },
      { sessionId: 'repo', cwd: '/w/repo' },
    ],
    currentCwd: '/w/plain',
    resolver: resolver,
  });
  assert.equal(summary.projectScopeAvailable, true, '非 Git 也有「当前项目」（目录本身）');
  assert.equal(summary.projectScopeReason, undefined);
  assert.equal(summary.locations[0]?.inCurrentProject, true);
  assert.equal(summary.locations[1]?.inCurrentProject, false, '项目是当前目录本身，不是子树');
  assert.equal(summary.locations[2]?.inCurrentProject, false);
  assert.equal(summary.locations[3]?.inCurrentProject, false, '仓库目录是另一个项目');
  assert.equal(summary.worktreeScopeAvailable, false, '非 Git 没有 Git 工作树');
  assert.equal(summary.worktreeScopeReason, 'current-not-git');
  assert.ok(
    summary.locations.every((location) => location.inCurrentWorktree === undefined),
    '工作树档不可用时逐行不给结论（未知 ≠ 不属于）',
  );
});

test('当前 cwd 缺失 / git 不可用 / 身份畸形：两档都不可用，逐行不给结论', async () => {
  const rows: PickerSession[] = [{ sessionId: 'a', cwd: '/w/a' }, { sessionId: 'b' }];
  const identities = { '/w/a': repoIdentity('/canon/a') };

  const noCwd = await resolveResumeScopes({
    rows,
    currentCwd: undefined,
    resolver: resolverFor(identities).resolver,
  });
  assert.equal(noCwd.projectScopeAvailable, false);
  assert.equal(noCwd.projectScopeReason, 'current-cwd-missing');
  assert.equal(noCwd.worktreeScopeAvailable, false);
  assert.equal(noCwd.worktreeScopeReason, 'current-cwd-missing');
  assert.ok(noCwd.locations.every((location) => location.inCurrentProject === undefined));

  const gitMissing = await resolveResumeScopes({
    rows,
    currentCwd: '/w/a',
    resolver: resolverFor({
      '/w/a': { dirStatus: 'dir', dir: '/canon/a', repoStatus: 'git-unavailable' },
    }).resolver,
  });
  assert.equal(gitMissing.projectScopeAvailable, false);
  assert.equal(gitMissing.projectScopeReason, 'git-unavailable');
  assert.equal(gitMissing.worktreeScopeReason, 'git-unavailable');

  const deletedCurrent = await resolveResumeScopes({
    rows,
    currentCwd: '/w/gone',
    resolver: resolverFor({ '/w/gone': missingIdentity() }).resolver,
  });
  assert.equal(deletedCurrent.projectScopeReason, 'current-cwd-missing');

  // 防御：解析器给出 repo 却不带 common dir / worktree 根 —— 两档都要如实标未知。
  const broken = await resolveResumeScopes({
    rows,
    currentCwd: '/w/a',
    resolver: resolverFor({
      '/w/a': { dirStatus: 'dir', dir: '/canon/a', repoStatus: 'repo' },
    }).resolver,
  });
  assert.equal(broken.projectScopeAvailable, false);
  assert.equal(broken.projectScopeReason, 'unknown');
  assert.equal(broken.worktreeScopeAvailable, false);
  assert.equal(broken.worktreeScopeReason, 'unknown');
});

test('applyResumeLocation：只写有结论的字段，未知不补 false/空串', () => {
  const row: PickerSession = { sessionId: 'a', cwd: '/w/a' };
  applyResumeLocation(row, {
    inCurrentProject: true,
    inCurrentWorktree: false,
    worktreePath: '/canon/a',
    gitBranch: 'main',
    gitStatus: 'ok',
  });
  assert.equal(row.inCurrentProject, true);
  assert.equal(row.inCurrentWorktree, false);
  assert.equal(row.worktreePath, '/canon/a');
  assert.equal(row.gitBranch, 'main');
  assert.equal(row.gitStatus, 'ok');

  const unknownRow: PickerSession = { sessionId: 'b' };
  applyResumeLocation(unknownRow, { gitStatus: 'unknown' });
  assert.deepEqual(
    unknownRow,
    { sessionId: 'b', gitStatus: 'unknown' },
    '无法判定时只给判别位，不出现位置/路径/分支字段',
  );

  const detached: PickerSession = { sessionId: 'c' };
  applyResumeLocation(detached, { gitStatus: 'detached' });
  assert.equal(detached.gitStatus, 'detached');
  assert.equal(detached.gitBranch, undefined);
});

test('current project waits for whole related fork trees, including off-project siblings', () => {
  const rows = [
    { sessionId: 'grandchild', parentSession: 'outside-child', inCurrentProject: true },
    { sessionId: 'outside-child', parentSession: 'root' },
    { sessionId: 'root' }, { sessionId: 'outside-sibling', parentSession: 'root', archived: true },
    { sessionId: 'archived-local', inCurrentProject: true, archived: true },
    { sessionId: 'elsewhere', parentSession: 'unlisted' },
  ];
  assert.deepEqual([...projectTreeIds(rows)].sort(), ['grandchild', 'outside-child', 'outside-sibling', 'root']);
});

test('foreign live history waits for the project frame and a closed picker cancels it', async () => {
  const { gatherPickerSnapshot } = await import('../src/session-picker.js');
  const reads: string[] = [];
  const gather = await gatherPickerSnapshot({
    listPersisted: async () => [],
    listLive: () => ['local', 'remote'].map(id => ({
      header: { id }, summarize() { reads.push(id); return { blank: true }; },
    })),
    foreground: async () => new Set(['local']),
  });
  assert.deepEqual(gather.sessions.map(row => row.sessionId), ['local']);
  assert.deepEqual(reads, ['local']);
  assert.equal(gather.complete, false);
  const closed = AbortSignal.abort();
  await assert.rejects(gather.remaining!(closed));
  assert.deepEqual(reads, ['local']);
  const all = await gather.remaining!(new AbortController().signal);
  assert.equal(all.complete, true);
  assert.deepEqual(reads, ['local', 'remote']);
});
