import { helperEnv } from './helper-env.js';
/**
 * dsh-build — Phase 2 runtime git 信息（异步缓存，绝不每帧执行 git）。
 *
 * `/status` 的 Workdir/Git Branch/Worktree/Git Dirty 四项来源。三个命令全部
 * 走 `execFile('git', …, { cwd })`（cwd 传给子进程）：
 *
 * - `rev-parse --abbrev-ref HEAD` → gitBranch（detached HEAD 时输出 "HEAD"）；
 * - `status --porcelain`       → gitDirty（非空输出 = 有变更/未跟踪文件）；
 * - `rev-parse --show-toplevel`→ worktree（工作区根目录绝对路径）。
 *
 * 缓存语义：
 * - 同一 cwd 内缓存 >=5 秒（TTL 内直接复用，不重复 spawn）；
 * - cwd 变化自动失效（缓存按 cwd 键控）；
 * - 同 cwd 并发请求共享同一次 fetch（pending promise 复用）；
 * - 任何失败（git 不可用、非 git 目录、超时、非零退出）整体返回 null——
 *   快照字段全部隐藏，**不刷日志**（状态行缺值消失规则）。
 */
import { execFile as nodeExecFile } from 'node:child_process';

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
  (
    file: string,
    args: readonly string[],
    options: { cwd: string; timeout: number },
  ): Promise<{ stdout: string; stderr: string }>;
}

/** 缓存新鲜度下限（>=5 秒）。 */
export const GIT_CACHE_TTL_MS = 5000;

/** 单次 git 命令超时（视为失败 → null）。 */
export const GIT_EXEC_TIMEOUT_MS = 5000;

/** 默认实现：node:child_process.execFile，utf8 输出。 */
function defaultGitExec(
  file: string,
  args: readonly string[],
  options: { cwd: string; timeout: number },
): Promise<{ stdout: string; stderr: string }> {
  return new Promise((resolve, reject) => {
    nodeExecFile(
      file,
      args as string[],
      { cwd: options.cwd, timeout: options.timeout, env: helperEnv() },
      (error, stdout, stderr) => {
        if (error !== null) reject(error);
        else resolve({ stdout: String(stdout), stderr: String(stderr) });
      },
    );
  });
}

/**
 * 按 cwd 键控的 git 信息缓存。同一 cwd 在 TTL 内复用快照；cwd 变化自动失效
 * 并重新执行；并发请求共享同一次 fetch。失败静默返回 null。
 */
export class GitInfoCache {
  private cacheKey: string | null = null;
  private cached: GitInfoSnapshot | null = null;
  private cachedAt = 0;
  private pending: { cwd: string; promise: Promise<GitInfoSnapshot | null> } | null = null;

  constructor(private readonly exec: GitExec = defaultGitExec) {}

  /**
   * 读取指定 cwd 的 git 信息。不可用（非 git 目录 / 任一命令失败 / cwd 缺失）
   * 返回 null —— 调用方直接隐藏 git 项，绝不阻塞或抛错。
   */
  get(cwd: string | undefined): Promise<GitInfoSnapshot | null> {
    if (cwd === undefined || cwd.length === 0) return Promise.resolve(null);
    const now = Date.now();
    if (this.cacheKey === cwd && this.cachedAt !== 0 && now - this.cachedAt < GIT_CACHE_TTL_MS) {
      return Promise.resolve(this.cached);
    }
    if (this.pending !== null && this.pending.cwd === cwd) return this.pending.promise;
    const promise = this.fetch(cwd).then((snapshot) => {
      this.cached = snapshot;
      this.cacheKey = cwd;
      this.cachedAt = Date.now();
      return snapshot;
    });
    this.pending = { cwd, promise };
    void promise.finally(() => {
      if (this.pending?.cwd === cwd) this.pending = null;
    });
    return promise;
  }

  /** 强制丢弃当前缓存（下一次 get 重新执行 git）。 */
  invalidate(): void {
    this.cacheKey = null;
    this.cached = null;
    this.cachedAt = 0;
  }

  private async fetch(cwd: string): Promise<GitInfoSnapshot | null> {
    try {
      const [branch, status, toplevel] = await Promise.all([
        this.exec('git', ['rev-parse', '--abbrev-ref', 'HEAD'], {
          cwd,
          timeout: GIT_EXEC_TIMEOUT_MS,
        }),
        this.exec('git', ['status', '--porcelain'], { cwd, timeout: GIT_EXEC_TIMEOUT_MS }),
        this.exec('git', ['rev-parse', '--show-toplevel'], { cwd, timeout: GIT_EXEC_TIMEOUT_MS }),
      ]);
      return {
        gitBranch: branch.stdout.trim(),
        worktree: toplevel.stdout.trim(),
        gitDirty: status.stdout.length > 0,
      };
    } catch {
      // 任何失败：快照不可用，静默（不刷日志）。
      return null;
    }
  }
}
