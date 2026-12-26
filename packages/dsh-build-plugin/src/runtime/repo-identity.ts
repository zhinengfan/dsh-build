/**
 * dsh-build — `/resume` 的目录 / Git 仓库身份解析（面板重设计，
 * 位置筛选细化：当前项目 / 当前工作树）。
 *
 * 「位置」滤镜需要三个可靠判据：
 * - **当前项目**：Git 按 **common dir** 判断同一次 clone —— 同一 clone 的所有
 *   worktree 同属一个项目（`--show-toplevel` 是 worktree 根，同 clone 的多个
 *   worktree 各不相同，不能拿来判项目）；**不是**按 remote 合并：不同 clone
 *   即使 remote 相同也是两个项目。非 Git 时项目 = 当前目录本身。
 * - **当前工作树**：行 cwd 落在**同一个 worktree 根**（根自身或子目录），由
 *   行自己的 `--show-toplevel` 与当前会话的 worktree 根相等判定；同 clone 的
 *   兄弟 worktree 不算。非 Git 没有工作树概念，该档不可用。
 * - **会话详情**：每行的 `worktreePath` / `gitBranch` / `gitStatus` 都取**该
 *   行自己的 cwd**，不是当前会话的；非 Git、已删除目录、detached HEAD 各有
 *   如实表示（缺失/未知的字段一律省略，绝不冒充成空分支或「正常」）。
 *
 * 每个不同 cwd 只做：`stat` →（存在且是目录时）
 * 1. `git rev-parse --show-toplevel --git-common-dir`：身份（身份失败则整行
 *    不可判定，按失败原因分类）；
 * 2. `git symbolic-ref --short -q HEAD`：分支名，或「HEAD 不在分支上」
 *    （detached HEAD）。这一步失败只丢「详情事实」，**不影响**身份判定（身份
 *    已经拿到就不能因为分支读不出而变 unknown）。
 *
 * 输出里的 common dir 可能是相对路径（主 worktree 子目录常见 `../../.git`），
 * 按 `path.resolve(cwd, raw)` 解析后 best-effort `realpath`，得到跨 worktree
 * 相同的仓库身份。
 *
 * 诚实边界：没有 cwd、目录已删除、非 Git 目录、git 不可用、超时/权限问题各自
 * 有明确状态，调用方据此告知用户「无法判定」，绝不把未知冒充成「属于/不属于」。
 *
 * 性能：按 cwd 去重 + 进程内缓存（成功与失败都缓存，TTL 60s）+ 8 路并发 +
 * 整体 soft deadline（默认 2s，超时行标 unknown）。单次 git 超时 1.5s；命令
 * 环境显式剔除 `GIT_DIR`/`GIT_WORK_TREE`/`GIT_COMMON_DIR` 等劫持变量，让 cwd
 * 成为唯一选择（从 git hook/alias 环境启动 TUI 时尤其重要）；继承来的半套
 * `GIT_CONFIG_COUNT`/`KEY_n`/`VALUE_n` 会让每次 git 调用直接失败，也在子进程
 * 环境副本里修掉（完整的一套原样保留）。
 */
import { helperEnv } from './helper-env.js';
import { execFile as nodeExecFile } from 'node:child_process';
import { lstat, realpath, stat } from 'node:fs/promises';
import { dirname, isAbsolute, join, resolve as resolvePath } from 'node:path';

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
  (
    file: string,
    args: readonly string[],
    options: { cwd: string; timeout: number; env: NodeJS.ProcessEnv },
  ): Promise<RepoExecResult>;
}

/** 缓存 TTL（毫秒）：仓库会移动/删除，进程内短期缓存足够且不会变旧太久。 */
export const REPO_IDENTITY_TTL_MS = 60_000;
/** 单次 `git` 命令超时。 */
export const REPO_IDENTITY_TIMEOUT_MS = 1_500;
/**
 * 详情命令（分支/detached 读取）的超时：它是**增强**信息，不该拖住身份与
 * 滤镜。慢仓库/慢文件系统下宁可如实缺分支，也不要让整行位置归属一起超时。
 */
export const REPO_DETAIL_TIMEOUT_MS = 750;
/** 并发上限（按 cwd 去重后）。 */
export const REPO_IDENTITY_CONCURRENCY = 8;
/** 一次面板打开的整体 soft deadline：超时行标 unknown，不阻塞首帧。 */
export const REPO_IDENTITY_DEADLINE_MS = 2_000;

/** 身份命令：一次 spawn 同时拿 worktree 根与 common dir。 */
const GIT_ROOTS_ARGS = ['rev-parse', '--show-toplevel', '--git-common-dir'] as const;
/**
 * 详情命令：`symbolic-ref` 只读 HEAD 的符号引用 —— 不扫工作树（大仓库里
 * `git status` 会很慢），退出码 1 恰好是「HEAD 不在分支上」（detached HEAD）。
 */
const GIT_HEAD_ARGS = ['symbolic-ref', '--short', '-q', 'HEAD'] as const;

/** 会劫持「按 cwd 解析」的 Git 环境变量：显式剔除。 */
const HIJACKING_GIT_ENV = [
  'GIT_DIR',
  'GIT_WORK_TREE',
  'GIT_COMMON_DIR',
  'GIT_CEILING_DIRECTORIES',
  'GIT_PREFIX',
  'GIT_INDEX_FILE',
] as const;

/** `GIT_CONFIG_COUNT` 机制的下属变量前缀（与 `GIT_CONFIG_COUNT` 成套才有效）。 */
const GIT_CONFIG_ENV_PREFIXES = ['GIT_CONFIG_KEY_', 'GIT_CONFIG_VALUE_'] as const;

/**
 * 修掉半套 `GIT_CONFIG_*` 环境导出：`GIT_CONFIG_COUNT` 必须与 `KEY_i` /
 * `VALUE_i`（`i < COUNT`）配对，缺任一项时**每次** git 调用都会以
 * `missing config key GIT_CONFIG_KEY_0` / `fatal: unable to parse command-line
 * config` 失败 —— 表现为「仓库筛选不可用：无法判定当前仓库」这类与启动无关
 * 的谜题。完整的一套是 git 的合法机制（用户/启动器有意设置），原样保留。
 *
 * 只修当前进程的子进程环境副本，不改操作者 shell。返回是否剔除过变量。
 */
export function normalizeGitConfigEnv(env: NodeJS.ProcessEnv): boolean {
  const declared = env.GIT_CONFIG_COUNT;
  if (declared === undefined) return false;
  const count = Number(declared);
  const complete =
    Number.isInteger(count) &&
    count >= 0 &&
    Array.from({ length: count }, (_, index) => {
      const key = env[`GIT_CONFIG_KEY_${index}`];
      // 空 key 不是合法配置项；空 value 是（`key=`），照旧放行。
      return typeof key === 'string' && key.length > 0 && env[`GIT_CONFIG_VALUE_${index}`] !== undefined;
    }).every(Boolean);
  if (complete) return false;
  for (const name of Object.keys(env)) {
    if (name === 'GIT_CONFIG_COUNT' || GIT_CONFIG_ENV_PREFIXES.some((prefix) => name.startsWith(prefix))) {
      delete env[name];
    }
  }
  return true;
}

/**
 * 返回按 cwd 解析 Git 仓库身份用的子进程环境：剔除劫持变量、修掉半套
 * `GIT_CONFIG_*`，保留 PATH/HOME 与完整有效的 Git 配置。
 */
export function sanitizedGitEnv(env: NodeJS.ProcessEnv): NodeJS.ProcessEnv {
  const copy = helperEnv(env);
  for (const [key, value] of Object.entries(env)) {
    if (/^GIT_CONFIG_(COUNT|(?:KEY|VALUE)_\d+)$/.test(key)) copy[key] = value;
  }
  for (const key of HIJACKING_GIT_ENV) delete copy[key];
  normalizeGitConfigEnv(copy);
  return copy;
}

/** 默认 `execFile`：非零退出 resolve 成 `code`，spawn 失败（ENOENT 等）reject。 */
function defaultRepoExec(
  file: string,
  args: readonly string[],
  options: { cwd: string; timeout: number; env: NodeJS.ProcessEnv },
): Promise<RepoExecResult> {
  return new Promise((resolvePromise, reject) => {
    nodeExecFile(
      file,
      args as string[],
      {
        cwd: options.cwd,
        timeout: options.timeout,
        env: options.env,
        maxBuffer: 1024 * 1024,
      },
      (error, stdout, stderr) => {
        if (error === null) {
          resolvePromise({ code: 0, stdout: String(stdout), stderr: String(stderr) });
          return;
        }
        const code = (error as { code?: unknown }).code;
        if (typeof code === 'number') {
          resolvePromise({ code, stdout: String(stdout), stderr: String(stderr) });
          return;
        }
        reject(error);
      },
    );
  });
}

// A broken gitdir pointer also reports "not a git repository: <path>".
function isNotGitDiagnostic(stderr: string): boolean {
  const message = stderr.trim();
  if (/^fatal: not a git repository \(or any of the parent directories\): \.git$/i.test(message)) return true;
  const [fatal = '', note, extra] = message.split(/\r?\n/, 3);
  return /^fatal: not a git repository \(or any parent up to mount point \/[^\r\n]*\)$/.test(fatal)
    && (note === undefined || note === 'Stopping at filesystem boundary (GIT_DISCOVERY_ACROSS_FILESYSTEM not set).')
    && extra === undefined;
}

// Git can ignore a damaged .git directory or dangling link and report the
// same diagnostic as a plain folder. Only definite absence permits fallback.
async function noGitMarker(dir: string): Promise<boolean> {
  for (;;) {
    try {
      await lstat(join(dir, '.git'));
      return false;
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== 'ENOENT') return false;
    }
    const parent = dirname(dir);
    if (parent === dir) return true;
    dir = parent;
  }
}

/** 目录/仓库身份解析器（进程内缓存；按 cwd 去重、并发受限）。 */
export class RepoIdentityResolver {
  private readonly cache = new Map<string, { at: number; roots: Promise<CwdIdentity>; head?: Promise<GitHeadFacts> }>();
  private readonly exec: RepoExec;
  private readonly ttlMs: number;
  private readonly timeoutMs: number;
  private readonly concurrency: number;
  private readonly now: () => number;

  constructor(options: {
    exec?: RepoExec;
    ttlMs?: number;
    timeoutMs?: number;
    concurrency?: number;
    now?: () => number;
  } = {}) {
    this.exec = options.exec ?? defaultRepoExec;
    this.ttlMs = options.ttlMs ?? REPO_IDENTITY_TTL_MS;
    this.timeoutMs = options.timeoutMs ?? REPO_IDENTITY_TIMEOUT_MS;
    this.concurrency = Math.max(1, options.concurrency ?? REPO_IDENTITY_CONCURRENCY);
    this.now = options.now ?? Date.now;
  }

  /** 解析一个 cwd（缓存命中 / 并发去重；永不抛错，失败降级为 unknown）。 */
  async resolve(cwd: string | undefined, phase: 'roots' | 'details' = 'details'): Promise<CwdIdentity> {
    const key = typeof cwd === 'string' ? cwd.trim() : '';
    if (key.length === 0) {
      return { dirStatus: 'unknown', repoStatus: 'unknown' };
    }
    let entry = this.cache.get(key);
    if (!entry || this.now() - entry.at >= this.ttlMs) {
      const roots = this.probe(key).catch((): CwdIdentity => ({ dirStatus: 'unknown', repoStatus: 'unknown' }));
      entry = { at: this.now(), roots };
      this.cache.set(key, entry);
    }
    const roots = await entry.roots;
    if (phase === 'roots' || roots.repoStatus !== 'repo') return roots;
    entry.head ??= this.readHeadFacts(key, sanitizedGitEnv(process.env));
    return { ...roots, ...await entry.head };
  }

  /**
   * 批量解析：去重后最多 `concurrency` 路并发；超过 soft deadline 仍未完成的
   * cwd 记为 unknown（后台探测仍会完成并进缓存，下一次打开即命中）。
   */
  async resolveMany(
    cwds: readonly string[],
    deadlineMs: number | null = REPO_IDENTITY_DEADLINE_MS,
    phase: 'roots' | 'details' = 'details',
    signal?: AbortSignal,
  ): Promise<Map<string, CwdIdentity>> {
    const unique = [...new Set(cwds.map((cwd) => cwd.trim()).filter((cwd) => cwd.length > 0))];
    const out = new Map<string, CwdIdentity>();
    const unknown: CwdIdentity = { dirStatus: 'unknown', repoStatus: 'unknown' };
    // 一个共享的 soft-deadline：到点后未完成的探测不再阻塞首帧（后台仍会完成
    // 并进缓存，下一次打开即命中）。
    let timer: ReturnType<typeof setTimeout> | undefined;
    const deadlinePromise = deadlineMs === null ? undefined : new Promise<null>((resolvePromise) => {
      timer = setTimeout(() => resolvePromise(null), Math.max(0, deadlineMs));
      (timer as { unref?: () => void }).unref?.();
    });
    let index = 0;
    const worker = async (): Promise<void> => {
      while (index < unique.length) {
        signal?.throwIfAborted();
        const cwd = unique[index++];
        if (cwd === undefined) break;
        const probe = this.resolve(cwd, phase);
        const value = await (deadlinePromise ? Promise.race([probe, deadlinePromise]) : probe);
        out.set(cwd, value ?? unknown);
      }
    };
    await Promise.all(
      Array.from({ length: Math.min(this.concurrency, unique.length) }, () => worker()),
    );
    if (timer !== undefined) clearTimeout(timer);
    for (const cwd of unique) {
      if (!out.has(cwd)) out.set(cwd, unknown);
    }
    return out;
  }

  /** 一次探测：stat/realpath →（存在时）身份命令 →（是仓库时）详情命令。 */
  private async probe(cwd: string): Promise<CwdIdentity> {
    if (!isAbsolute(cwd)) {
      // 畸形 header：相对路径在不同进程 cwd 下会指向不同目录，直接判 unknown。
      return { dirStatus: 'unknown', repoStatus: 'unknown' };
    }
    let dirStatus: CwdIdentity['dirStatus'] = 'dir';
    let dir: string | undefined;
    try {
      const info = await stat(cwd);
      if (!info.isDirectory()) {
        dirStatus = 'unknown';
      } else {
        dir = await realpath(cwd).catch(() => cwd);
      }
    } catch (error) {
      const code = (error as { code?: unknown }).code;
      dirStatus = code === 'ENOENT' || code === 'ENOTDIR' ? 'missing' : 'unknown';
    }
    if (dirStatus !== 'dir') {
      return { dirStatus, repoStatus: dirStatus === 'missing' ? 'missing' : 'unknown' };
    }
    const env = { ...sanitizedGitEnv(process.env), LC_ALL: 'C' };
    let result: RepoExecResult;
    try {
      result = await this.exec('git', GIT_ROOTS_ARGS, { cwd, timeout: this.timeoutMs, env });
    } catch (error) {
      const code = (error as { code?: unknown }).code;
      return {
        dirStatus,
        ...(dir === undefined ? {} : { dir }),
        repoStatus: code === 'ENOENT' ? 'git-unavailable' : 'unknown',
      };
    }
    const lines = result.stdout
      .split(/\r?\n/)
      .map((line) => line.trim())
      .filter((line) => line.length > 0);
    if (result.code !== 0 || lines.length < 2) {
      const notGit = result.code === 128 && !result.stdout.trim()
        && isNotGitDiagnostic(result.stderr)
        && dir !== undefined && await noGitMarker(dir);
      return {
        dirStatus,
        ...(dir === undefined ? {} : { dir }),
        repoStatus: notGit ? 'not-git' : 'unknown',
      };
    }
    const topLevelRaw = lines[0] as string;
    const commonDirRaw = lines[1] as string;
    const worktreeRoot = await realpath(resolvePath(cwd, topLevelRaw)).catch(() =>
      resolvePath(cwd, topLevelRaw),
    );
    const commonDir = await realpath(resolvePath(cwd, commonDirRaw)).catch(() =>
      resolvePath(cwd, commonDirRaw),
    );
    return {
      dirStatus,
      dir: dir ?? cwd,
      repoStatus: 'repo',
      commonDir,
      worktreeRoot,
    };
  }

  /** 详情命令：失败/超时/空输出一律返回空对象（省略字段，绝不伪造）。 */
  private async readHeadFacts(cwd: string, env: NodeJS.ProcessEnv): Promise<GitHeadFacts> {
    try {
      const result = await this.exec('git', GIT_HEAD_ARGS, {
        cwd,
        timeout: Math.min(this.timeoutMs, REPO_DETAIL_TIMEOUT_MS),
        env,
      });
      if (result.code === 0) {
        const branch = result.stdout.trim();
        return branch.length === 0 ? {} : { gitBranch: branch };
      }
      // `-q` 让 detached HEAD 安静地以退出码 1 表示（没有符号引用可打印）。
      return result.code === 1 ? { gitHeadDetached: true } : {};
    } catch {
      return {};
    }
  }
}
