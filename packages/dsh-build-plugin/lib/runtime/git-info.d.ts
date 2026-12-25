/** 一次 git 信息快照；任一命令失败时整体为 null（不可用）。 */
export interface GitInfoSnapshot {
    /** `rev-parse --abbrev-ref HEAD` 输出（去空白）。 */
    gitBranch: string;
    /** `rev-parse --show-toplevel` 输出（工作区根绝对路径）。 */
    worktree: string;
    /** `status --porcelain` 非空 = 工作区有变更。 */
    gitDirty: boolean;
}
/** `execFile` 的 duck-typed 面（测试可注入 mock）。 */
export interface GitExec {
    (file: string, args: readonly string[], options: {
        cwd: string;
        timeout: number;
    }): Promise<{
        stdout: string;
        stderr: string;
    }>;
}
/** 缓存新鲜度下限（>=5 秒）。 */
export declare const GIT_CACHE_TTL_MS = 5000;
/** 单次 git 命令超时（视为失败 → null）。 */
export declare const GIT_EXEC_TIMEOUT_MS = 5000;
/**
 * 按 cwd 键控的 git 信息缓存。同一 cwd 在 TTL 内复用快照；cwd 变化自动失效
 * 并重新执行；并发请求共享同一次 fetch。失败静默返回 null。
 */
export declare class GitInfoCache {
    private readonly exec;
    private cacheKey;
    private cached;
    private cachedAt;
    private pending;
    constructor(exec?: GitExec);
    /**
     * 读取指定 cwd 的 git 信息。不可用（非 git 目录 / 任一命令失败 / cwd 缺失）
     * 返回 null —— 调用方直接隐藏 git 项，绝不阻塞或抛错。
     */
    get(cwd: string | undefined): Promise<GitInfoSnapshot | null>;
    /** 强制丢弃当前缓存（下一次 get 重新执行 git）。 */
    invalidate(): void;
    private fetch;
}
