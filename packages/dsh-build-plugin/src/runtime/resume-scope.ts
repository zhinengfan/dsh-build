/**
 * dsh-build — `/resume` 位置滤镜与会话详情的位置数据层（细化）。
 *
 * 三档位置：**当前项目** / **当前工作树** / **全部**（不按位置过滤）。本模块
 * 只做纯投影，Git 探测在 `repo-identity.ts`（缓存/并发/soft deadline 都在那里）：
 *
 * - **当前项目**：行 cwd 与当前会话 cwd 属于同一项目。Git 项目 = 同一个
 *   **common dir**（同一 clone 的所有 worktree 同属一个项目；不同 clone 即使
 *   remote 相同也不合并）；非 Git 项目 = 当前目录本身（canonical 相等）。
 * - **当前工作树**：行 cwd 落在**同一个 worktree 根**（根自身或子目录）。Git
 *   用「行自己的 worktree 根 === 当前 worktree 根」判定（同 clone 的兄弟
 *   worktree 因此不匹配）；非 Git 没有工作树概念 → 该档不可用并给出原因。
 * - **会话详情**：行上的 `worktreePath` / `gitBranch` / `gitStatus` 等来自
 *   **该行自己的 cwd**（不是当前会话的）。`gitStatus` 判别位每个会话都给值
 *   （ok / not-git / detached / unknown）；非 Git 没有 worktree 路径与分支，
 *   已删除路径与超时无法判定，detached HEAD 没有分支名 —— 一律如实表示，绝不
 *   补默认值。
 *
 * 诚实边界：无法判定 ≠ 不属于。`inCurrentProject` / `inCurrentWorktree` 为
 * `undefined` 时表示「不知道」，调用方只能把它放进「全部」；绝不把未知行
 * 静默归入或静默排除。
 */
import { SessionId } from '@deepseek-ai/dsh-session';
import type { PickerSession, ResumeGitStatus } from '../types.js';
import type { CwdIdentity, RepoIdentityResolver } from './repo-identity.js';

/**
 * 位置档位不可用的原因（载荷 `projectScopeReason` / `worktreeScopeReason`；
 * 文案由 Rust 出）。`current-not-git` 只用于工作树档：非 Git 目录有「当前
 * 项目」（目录本身），但没有 Git 工作树。
 */
export type ResumeScopeReason =
  | 'current-cwd-missing'
  | 'current-not-git'
  | 'git-unavailable'
  | 'unknown';

/**
 * 一行的 Git 归属判别位（载荷 `gitStatus`）：让详情区分「正常 worktree」
 * 「不在 Git」「detached HEAD」「无法判定」，而不是只靠字段缺失瞎猜。
 * 取值定义在 DTO 模块（`types.ts`），这里只转发。
 */
export type { ResumeGitStatus };

/** 一行的工作树状态与 Git 详情（布尔值缺省 = 无法判定）。 */
export interface ResumeLocation {
  /** 属于当前项目；`undefined` = 无法判定（只进「全部」）。 */
  inCurrentProject?: boolean;
  /** 属于当前工作树（同一 worktree 根及子目录）；`undefined` = 无法判定。 */
  inCurrentWorktree?: boolean;
  /** 该行 cwd 自己的 canonical worktree 根（仅 Git 仓库行）。 */
  worktreePath?: string;
  /** 该行自己的分支名（detached HEAD / 非 Git / 读不到时省略）。 */
  gitBranch?: string;
  /** Git 归属判别位：每个会话都必须如实给出一个值。 */
  gitStatus: ResumeGitStatus;
}

/** 一次 `/resume` 打开的位置结论（顶层载荷 + 逐行归属）。 */
export interface ResumeScopeSummary {
  /** 当前项目档可用。 */
  projectScopeAvailable: boolean;
  /** 当前项目档不可用原因（可用时省略）。 */
  projectScopeReason?: ResumeScopeReason;
  /** 当前工作树档可用（非 Git 恒不可用）。 */
  worktreeScopeAvailable: boolean;
  /** 当前工作树档不可用原因（可用时省略）。 */
  worktreeScopeReason?: ResumeScopeReason;
  /** 逐行归属（顺序与入参 rows 相同）。 */
  locations: ResumeLocation[];
}

/** 当前项目的判据：Git = common dir；非 Git = 目录 canonical 路径。 */
interface ProjectScope {
  key: string;
  git: boolean;
}

/** 当前 cwd 的解析结果（两档共用）。 */
interface CurrentScope {
  project?: ProjectScope;
  projectReason?: ResumeScopeReason;
  worktreeRoot?: string;
  worktreeReason?: ResumeScopeReason;
}

/** 目录路径的字面归一化（去掉尾部分隔符；根保持 `/`）。 */
function normalizeDirLiteral(path: string): string {
  const trimmed = path.replace(/[\\/]+$/, '');
  return trimmed.length === 0 ? '/' : trimmed;
}

/** 当前会话 cwd 的解析结论：项目判据、工作树根，或各自不可用的原因。 */
function currentScopeOf(
  currentRaw: string | undefined,
  current: CwdIdentity | undefined,
): CurrentScope {
  if (currentRaw === undefined || currentRaw.length === 0) {
    return {
      projectReason: 'current-cwd-missing',
      worktreeReason: 'current-cwd-missing',
    };
  }
  switch (current?.repoStatus) {
    case 'repo': {
      const project: ProjectScope | undefined =
        current.commonDir === undefined
          ? undefined
          : { key: current.commonDir, git: true };
      const projectReason: ResumeScopeReason | undefined =
        project === undefined ? 'unknown' : undefined;
      const worktreeRoot = current.worktreeRoot;
      return {
        ...(project === undefined ? {} : { project }),
        ...(projectReason === undefined ? {} : { projectReason }),
        ...(worktreeRoot === undefined
          ? { worktreeReason: 'unknown' as const }
          : { worktreeRoot }),
      };
    }
    case 'not-git':
      // 非 Git：项目 = 当前目录（canonical）；工作树档不可用。
      return {
        project: { key: current.dir ?? normalizeDirLiteral(currentRaw), git: false },
        worktreeReason: 'current-not-git',
      };
    case 'missing':
      return {
        projectReason: 'current-cwd-missing',
        worktreeReason: 'current-cwd-missing',
      };
    case 'git-unavailable':
      return { projectReason: 'git-unavailable', worktreeReason: 'git-unavailable' };
    default:
      return { projectReason: 'unknown', worktreeReason: 'unknown' };
  }
}

/**
 * 行是否属于当前项目。`undefined` = 无法判定（行无 cwd / 目录已删除 / 探测
 * 失败），调用方不得当成 `false`。
 */
function projectMembership(
  scope: CurrentScope,
  row: CwdIdentity | undefined,
): boolean | undefined {
  if (scope.project === undefined || row === undefined) return undefined;
  if (row.repoStatus === 'repo') {
    if (row.commonDir === undefined) return undefined;
    // 非 Git 项目（当前目录）不可能是某个 clone 的 common dir。
    return scope.project.git ? row.commonDir === scope.project.key : false;
  }
  if (row.repoStatus === 'not-git') {
    if (scope.project.git) return false;
    return row.dir !== undefined && row.dir === scope.project.key;
  }
  return undefined;
}

/**
 * 行是否属于当前工作树。只有 Git 当前会话有工作树档；排序判据是「行自己的
 * worktree 根 === 当前 worktree 根」—— 它同时覆盖 worktree 根自身与其所有
 * 子目录，并排除同 clone 的兄弟 worktree。
 */
function worktreeMembership(
  scope: CurrentScope,
  row: CwdIdentity | undefined,
): boolean | undefined {
  if (scope.worktreeRoot === undefined || row === undefined) return undefined;
  if (row.repoStatus === 'repo') {
    if (row.worktreeRoot === undefined) return undefined;
    return row.worktreeRoot === scope.worktreeRoot;
  }
  // 非 Git 目录不可能在某个 worktree 里；其它状态无法判定。
  return row.repoStatus === 'not-git' ? false : undefined;
}

/**
 * 行详情事实：直接取该行自己 cwd 的解析结果。判别位始终给出（无法判定就是
 * `unknown`）：Git 仓库行只有**确实读到分支**才是 `ok`，确实读到 detached 才是
 * `detached`；两者都读不到（分支命令失败/超时/畸形输出）就是 `unknown` ——
 * 「仓库身份已知但分支不可知」不等于「正常」。worktree 根独立于分支读取，
 * 只要身份成立就保留（详情仍能显示该行自己的工作树）。
 */
export function resumeGitFacts(row: CwdIdentity | undefined): ResumeLocation {
  if (row === undefined) return { gitStatus: 'unknown' };
  if (row.repoStatus === 'repo') {
    const gitStatus: ResumeGitStatus =
      row.gitHeadDetached === true ? 'detached' : row.gitBranch === undefined ? 'unknown' : 'ok';
    return {
      gitStatus,
      ...(row.worktreeRoot === undefined ? {} : { worktreePath: row.worktreeRoot }),
      ...(row.gitBranch === undefined ? {} : { gitBranch: row.gitBranch }),
    };
  }
  return { gitStatus: row.repoStatus === 'not-git' ? 'not-git' : 'unknown' };
}

/**
 * 计算一次打开的位置归属：当前会话的 cwd 与逐行 cwd 按 cwd 去重后一次批量
 * 解析（缓存/并发/deadline 在解析器里）。无法判定的行省略布尔值（缺省 = 未知，
 * 不是 `false`），它们只进「全部」，绝不伪造归属。
 */
export async function resolveResumeScopes(options: {
  rows: readonly PickerSession[];
  currentCwd: string | undefined;
  resolver: Pick<RepoIdentityResolver, 'resolveMany'>;
  deadlineMs?: number | null;
  phase?: 'roots' | 'details';
  signal?: AbortSignal;
}): Promise<ResumeScopeSummary> {
  const currentRaw = options.currentCwd?.trim();
  const rowRaws = options.rows.map((row) => row.cwd?.trim() ?? '');
  const identities = await options.resolver.resolveMany(
    [...rowRaws.filter((raw) => raw.length > 0), ...(currentRaw ? [currentRaw] : [])],
    options.deadlineMs,
    options.phase,
    options.signal,
  );
  const current =
    currentRaw !== undefined && currentRaw.length > 0 ? identities.get(currentRaw) : undefined;
  const scope = currentScopeOf(currentRaw, current);
  const locations = options.rows.map((_row, index) => {
    const raw = rowRaws[index] ?? '';
    const identity = raw.length === 0 ? undefined : identities.get(raw);
    const inCurrentProject = projectMembership(scope, identity);
    const inCurrentWorktree = worktreeMembership(scope, identity);
    return {
      ...(inCurrentProject === undefined ? {} : { inCurrentProject }),
      ...(inCurrentWorktree === undefined ? {} : { inCurrentWorktree }),
      ...resumeGitFacts(identity),
    };
  });
  const projectScopeAvailable = scope.project !== undefined;
  const worktreeScopeAvailable = scope.worktreeRoot !== undefined;
  return {
    projectScopeAvailable,
    ...(projectScopeAvailable ? {} : { projectScopeReason: scope.projectReason ?? 'unknown' }),
    worktreeScopeAvailable,
    ...(worktreeScopeAvailable ? {} : { worktreeScopeReason: scope.worktreeReason ?? 'unknown' }),
    locations,
  };
}

/**
 * 把一行的位置结论写回该行（载荷组装的唯一写点）。字段只在该次探测确实
 * 有结论时写入：可选值缺失 = 未知，绝不用 `false`/空串顶替。
 */
export function applyResumeLocation(row: PickerSession, location: ResumeLocation): void {
  if (location.inCurrentProject !== undefined) row.inCurrentProject = location.inCurrentProject;
  if (location.inCurrentWorktree !== undefined) row.inCurrentWorktree = location.inCurrentWorktree;
  if (location.worktreePath !== undefined) row.worktreePath = location.worktreePath;
  if (location.gitBranch !== undefined) row.gitBranch = location.gitBranch;
  row.gitStatus = location.gitStatus;
}

/** A project's visible rows depend on their whole fork trees for sibling order,
 * ancestry and unread counts. Disconnected trees can be folded after opening. */
export function projectTreeIds(rows: readonly PickerSession[]): Set<string> {
  const neighbors = new Map<string, string[]>();
  const ids = new Set(rows.map(row => row.sessionId));
  for (const { sessionId, parentSession } of rows) {
    if (!parentSession || !ids.has(parentSession)) continue;
    for (const [from, to] of [[sessionId, parentSession], [parentSession, sessionId]] as const) {
      const group = neighbors.get(from);
      if (group) group.push(to);
      else neighbors.set(from, [to]);
    }
  }
  const project = new Set(rows
    .filter(row => !row.archived && (row.inCurrentProject || row.inCurrentWorktree))
    .map(row => row.sessionId));
  for (const id of project) {
    for (const neighbor of neighbors.get(id) ?? []) project.add(neighbor);
  }
  return project;
}

/** Intersect the pre-query filter with the rows actually published by this picker. */
export function searchSessionIds(rows: readonly PickerSession[], requested: readonly string[]): SessionId[] {
  const allowed = new Set(requested);
  return rows.filter(row => allowed.delete(row.sessionId)).map(row => SessionId(row.sessionId));
}
