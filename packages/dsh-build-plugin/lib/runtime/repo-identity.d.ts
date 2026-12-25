/** 一个 cwd 的仓库判定状态。`unknown` = 探测失败/超时（不伪造归属）。 */
export type RepoStatus = 'repo' | 'not-git' | 'missing' | 'git-unavailable' | 'unknown';
/**
 * 会话详情用的分支/HEAD 事实（全部可选：缺字段 = 读不到，调用方不得补齐成
 * 空分支或「正常」）。
 */
export interface GitHeadFacts {
    /** 当前分支名；detached HEAD / 读不到时省略。 */
    gitBranch?: string;
    /** detached HEAD（HEAD 不在分支上）；只有确证时才为 `true`。 */
    gitHeadDetached?: true;
}
/** `cwd` 的目录 + 仓库身份 + 该 cwd 自己的分支事实。 */
export interface CwdIdentity extends GitHeadFacts {
    /** 目录探测结果。 */
    dirStatus: 'dir' | 'missing' | 'unknown';
    /** canonical（realpath）目录；目录不存在/无法判定时省略。 */
    dir?: string;
    /** 仓库判定结果。 */
    repoStatus: RepoStatus;
    /** `repoStatus === 'repo'` 时的 canonical 共享 Git 目录（同 clone 的 worktree 相同）。 */
    commonDir?: string;
    /** `repoStatus === 'repo'` 时的 canonical worktree 根（当前工作树的判据）。 */
    worktreeRoot?: string;
}
/** `execFile` 的 duck-typed 结果（测试可注入 mock；非零退出按 code 返回，不 reject）。 */
export interface RepoExecResult {
    code: number | null;
    stdout: string;
    stderr: string;
}
/** `execFile` 的 duck-typed 面（测试可注入 mock）。 */
export interface RepoExec {
    (file: string, args: readonly string[], options: {
        cwd: string;
        timeout: number;
        env: NodeJS.ProcessEnv;
    }): Promise<RepoExecResult>;
}
/** 缓存 TTL（毫秒）：仓库会移动/删除，进程内短期缓存足够且不会变旧太久。 */
export declare const REPO_IDENTITY_TTL_MS = 60000;
/** 单次 `git` 命令超时。 */
export declare const REPO_IDENTITY_TIMEOUT_MS = 1500;
/**
 * 详情命令（分支/detached 读取）的超时：它是**增强**信息，不该拖住身份与
 * 滤镜。慢仓库/慢文件系统下宁可如实缺分支，也不要让整行位置归属一起超时。
 */
export declare const REPO_DETAIL_TIMEOUT_MS = 750;
/** 并发上限（按 cwd 去重后）。 */
export declare const REPO_IDENTITY_CONCURRENCY = 8;
/** 一次面板打开的整体 soft deadline：超时行标 unknown，不阻塞首帧。 */
export declare const REPO_IDENTITY_DEADLINE_MS = 2000;
/**
 * 修掉半套 `GIT_CONFIG_*` 环境导出：`GIT_CONFIG_COUNT` 必须与 `KEY_i` /
 * `VALUE_i`（`i < COUNT`）配对，缺任一项时**每次** git 调用都会以
 * `missing config key GIT_CONFIG_KEY_0` / `fatal: unable to parse command-line
 * config` 失败 —— 表现为「仓库筛选不可用：无法判定当前仓库」这类与启动无关
 * 的谜题。完整的一套是 git 的合法机制（用户/启动器有意设置），原样保留。
 *
 * 只修当前进程的子进程环境副本，不改操作者 shell。返回是否剔除过变量。
 */
export declare function normalizeGitConfigEnv(env: NodeJS.ProcessEnv): boolean;
/**
 * 返回按 cwd 解析 Git 仓库身份用的子进程环境：剔除劫持变量、修掉半套
 * `GIT_CONFIG_*`，保留 PATH/HOME 与完整有效的 Git 配置。
 */
export declare function sanitizedGitEnv(env: NodeJS.ProcessEnv): NodeJS.ProcessEnv;
/** 目录/仓库身份解析器（进程内缓存；按 cwd 去重、并发受限）。 */
export declare class RepoIdentityResolver {
    private readonly cache;
    private readonly exec;
    private readonly ttlMs;
    private readonly timeoutMs;
    private readonly concurrency;
    private readonly now;
    constructor(options?: {
        exec?: RepoExec;
        ttlMs?: number;
        timeoutMs?: number;
        concurrency?: number;
        now?: () => number;
    });
    /** 解析一个 cwd（缓存命中 / 并发去重；永不抛错，失败降级为 unknown）。 */
    resolve(cwd: string | undefined, phase?: 'roots' | 'details'): Promise<CwdIdentity>;
    /**
     * 批量解析：去重后最多 `concurrency` 路并发；超过 soft deadline 仍未完成的
     * cwd 记为 unknown（后台探测仍会完成并进缓存，下一次打开即命中）。
     */
    resolveMany(cwds: readonly string[], deadlineMs?: number | null, phase?: 'roots' | 'details', signal?: AbortSignal): Promise<Map<string, CwdIdentity>>;
    /** 一次探测：stat/realpath →（存在时）身份命令 →（是仓库时）详情命令。 */
    private probe;
    /** 详情命令：失败/超时/空输出一律返回空对象（省略字段，绝不伪造）。 */
    private readHeadFacts;
}
