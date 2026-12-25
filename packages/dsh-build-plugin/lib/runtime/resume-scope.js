/** 目录路径的字面归一化（去掉尾部分隔符；根保持 `/`）。 */
function normalizeDirLiteral(path) {
    const trimmed = path.replace(/[\\/]+$/, '');
    return trimmed.length === 0 ? '/' : trimmed;
}
/** 当前会话 cwd 的解析结论：项目判据、工作树根，或各自不可用的原因。 */
function currentScopeOf(currentRaw, current) {
    if (currentRaw === undefined || currentRaw.length === 0) {
        return {
            projectReason: 'current-cwd-missing',
            worktreeReason: 'current-cwd-missing',
        };
    }
    switch (current?.repoStatus) {
        case 'repo': {
            const project = current.commonDir === undefined
                ? undefined
                : { key: current.commonDir, git: true };
            const projectReason = project === undefined ? 'unknown' : undefined;
            const worktreeRoot = current.worktreeRoot;
            return {
                ...(project === undefined ? {} : { project }),
                ...(projectReason === undefined ? {} : { projectReason }),
                ...(worktreeRoot === undefined
                    ? { worktreeReason: 'unknown' }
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
function projectMembership(scope, row) {
    if (scope.project === undefined || row === undefined)
        return undefined;
    if (row.repoStatus === 'repo') {
        if (row.commonDir === undefined)
            return undefined;
        // 非 Git 项目（当前目录）不可能是某个 clone 的 common dir。
        return scope.project.git ? row.commonDir === scope.project.key : false;
    }
    if (row.repoStatus === 'not-git') {
        if (scope.project.git)
            return false;
        return row.dir !== undefined && row.dir === scope.project.key;
    }
    return undefined;
}
/**
 * 行是否属于当前工作树。只有 Git 当前会话有工作树档；排序判据是「行自己的
 * worktree 根 === 当前 worktree 根」—— 它同时覆盖 worktree 根自身与其所有
 * 子目录，并排除同 clone 的兄弟 worktree。
 */
function worktreeMembership(scope, row) {
    if (scope.worktreeRoot === undefined || row === undefined)
        return undefined;
    if (row.repoStatus === 'repo') {
        if (row.worktreeRoot === undefined)
            return undefined;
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
export function resumeGitFacts(row) {
    if (row === undefined)
        return { gitStatus: 'unknown' };
    if (row.repoStatus === 'repo') {
        const gitStatus = row.gitHeadDetached === true ? 'detached' : row.gitBranch === undefined ? 'unknown' : 'ok';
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
export async function resolveResumeScopes(options) {
    const currentRaw = options.currentCwd?.trim();
    const rowRaws = options.rows.map((row) => row.cwd?.trim() ?? '');
    const identities = await options.resolver.resolveMany([...rowRaws.filter((raw) => raw.length > 0), ...(currentRaw ? [currentRaw] : [])], options.deadlineMs, options.phase);
    const current = currentRaw !== undefined && currentRaw.length > 0 ? identities.get(currentRaw) : undefined;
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
export function applyResumeLocation(row, location) {
    if (location.inCurrentProject !== undefined)
        row.inCurrentProject = location.inCurrentProject;
    if (location.inCurrentWorktree !== undefined)
        row.inCurrentWorktree = location.inCurrentWorktree;
    if (location.worktreePath !== undefined)
        row.worktreePath = location.worktreePath;
    if (location.gitBranch !== undefined)
        row.gitBranch = location.gitBranch;
    row.gitStatus = location.gitStatus;
}
/** A project's visible rows depend on their whole fork trees for sibling order,
 * ancestry and unread counts. Disconnected trees can be folded after opening. */
export function projectTreeIds(rows) {
    const neighbors = new Map();
    const ids = new Set(rows.map(row => row.sessionId));
    for (const { sessionId, parentSession } of rows) {
        if (!parentSession || !ids.has(parentSession))
            continue;
        for (const [from, to] of [[sessionId, parentSession], [parentSession, sessionId]]) {
            const group = neighbors.get(from);
            if (group)
                group.push(to);
            else
                neighbors.set(from, [to]);
        }
    }
    const project = new Set(rows
        .filter(row => !row.archived && (row.inCurrentProject || row.inCurrentWorktree))
        .map(row => row.sessionId));
    for (const id of project) {
        for (const neighbor of neighbors.get(id) ?? [])
            project.add(neighbor);
    }
    return project;
}
//# sourceMappingURL=resume-scope.js.map