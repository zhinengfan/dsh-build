/**
 * dsh-build — 用户级 Thinking 默认态的单一写入/投影协调器。
 *
 * 这个设置只属于 **user 层**（跨会话/跨重启），不是某个 session 的观察面。
 * pending 写入、token 与已提交值放在这个 process-level 对象里，而不是
 * `RuntimeState`（会话窗口镜像）上：
 *
 * - 同一时刻至多一个**未结束**的宿主写入。`settings.update` 不可取消，因此
 *   它的 promise 真正 settle 之前，新的 `/thinking` 一律返回 busy/timeout，
 *   绝不用 token 假装旧写已结束、更不允许新旧写入重叠。
 * - token 只用于迟到回调的 UI 归属（旧写 settle 后若已有新写/已 dispose，
 *   不回写旧值），不是取消保证。
 * - 写入前先读 user 层；读不到（含描述符缺失）fail closed，不写。
 * - 写入 resolve 后回读确认：desired → commit；旧值/丢弃 → reject；读不到 →
 *   保留 settled pending，不提前改 UI，等下一次 `document-updated` 或新的
 *   `/thinking` 取代；没有定时重试链。
 * - 写入 reject 后**不凭回读同值**声称本次写入成功：`SETTINGS_CONFLICT`
 *   由宿主在应用前拒绝（确定未写），其他错误可能部分/无法归因；两者都只
 *   reject + 按实际 external 值投影，不 commit、不推进 revision。
 * - 宿主 promise 超过 `timeoutMs` 仍未 settle：返回 `timeout` 给用户可见
 *   反馈，但 pending 仍保持 unsettled，新的写入继续被拒绝；late settle 的
 *   回调仍会完成最终 commit/reject（不丢状态）。
 * - `onChange`（当前窗口投影）抛错被捕获并记入 `refreshFailed`，绝不把
 *   已保存的写入变成命令 reject，也不让事件/超时回调产生未捕获异常。
 */
import type { Logger } from '@deepseek-ai/cordis';
import type { ThinkingDefault } from './schema.js';
import { readThinkingUser, resolveThinkingDefaultFromRead } from './scopes.js';
import type { UserSettingsScopeLike } from './scopes.js';

/** 单次 `/thinking` 写入的结果（文案由 actions 层本地化）。 */
export type ThinkingWriteOutcome =
  | { kind: 'confirmed'; refreshFailed: boolean }
  | { kind: 'dropped' }
  | { kind: 'unconfirmed' }
  | { kind: 'busy' }
  | { kind: 'timed-out' }
  | { kind: 'read-failed' }
  | { kind: 'disposed' }
  | { kind: 'stale' }
  | {
      kind: 'write-error';
      /**
       * `not-written` = host conflicted before applying (SETTINGS_CONFLICT),
       * `unknown` = other failure; readback equality is never used to claim
       * this attempt wrote or to advance revision.
       */
      attribution: 'not-written' | 'unknown';
      conflict: boolean;
    };

interface PendingThinkingWrite {
  token: number;
  desiredCollapsed: boolean;
  expected: ThinkingDefault;
  /** The host `settings.update` promise has settled (resolve or reject). */
  settled: boolean;
  /** The caller already received a timeout notice while the write continued. */
  timedOut: boolean;
}

const WRITE_TIMEOUT_MS = 2_000;

export class ThinkingSetting {
  private committed: ThinkingDefault = 'auto';
  private revision = 0;
  private pending: PendingThinkingWrite | null = null;
  private lastResolved: { token: number; outcome: 'committed' | 'rejected'; refreshFailed: boolean } | null = null;
  private nextToken = 1;
  private disposed = false;
  private onChange: () => void = () => {};

  constructor(
    private readonly user: UserSettingsScopeLike,
    private readonly logger: Logger,
    private readonly timeoutMs: number = WRITE_TIMEOUT_MS,
  ) {}

  /** Called by the composition root with a closure that projects the current window. */
  setOnChange(onChange: () => void): void {
    this.onChange = onChange;
  }

  get current(): ThinkingDefault {
    return this.committed;
  }

  get currentRevision(): number {
    return this.revision;
  }

  get hasPendingWrite(): boolean {
    return this.pending !== null;
  }

  /** True until the host write promise actually settles (not a timeout). */
  get writeUnsettled(): boolean {
    return this.pending !== null && !this.pending.settled;
  }

  /**
   * Read + project the effective Thinking default. While a write is pending,
   * return the last committed value without reading the unverified user lane.
   */
  project(): ThinkingDefault {
    if (this.pending !== null) return this.committed;
    const read = readThinkingUser(this.user);
    if (read.status === 'unreadable') {
      this.logger.warn('[dsh-build-tui] thinking user setting unreadable; keeping the last known default');
      return this.committed;
    }
    this.committed = resolveThinkingDefaultFromRead(read, this.committed);
    return this.committed;
  }

  /**
   * Start one `/thinking` write. A settled-but-unconfirmed pending write is
   * superseded by the new token; an unsettled host write (including one that
   * already timed out) refuses the new command.
   */
  async request(desiredCollapsed: boolean): Promise<ThinkingWriteOutcome> {
    if (this.disposed) return { kind: 'disposed' };
    const before = readThinkingUser(this.user);
    if (before.status === 'unreadable') return { kind: 'read-failed' };
    if (this.pending !== null && !this.pending.settled) {
      return this.pending.timedOut ? { kind: 'timed-out' } : { kind: 'busy' };
    }
    // A settled-but-unconfirmed write may be superseded: the host write itself
    // has already completed, so there is no overlap.
    this.clearPending();

    const token = this.nextToken;
    this.nextToken += 1;
    const expected: ThinkingDefault = desiredCollapsed ? 'collapsed' : 'expanded';
    const pending: PendingThinkingWrite = {
      token,
      desiredCollapsed,
      expected,
      settled: false,
      timedOut: false,
    };
    this.pending = pending;

    let timeoutTimer: ReturnType<typeof setTimeout> | null = null;
    const timeout = new Promise<'timeout'>((resolve) => {
      timeoutTimer = setTimeout(() => resolve('timeout'), this.timeoutMs);
      (timeoutTimer as { unref?: () => void }).unref?.();
    });
    let host: Promise<void>;
    try {
      host = Promise.resolve(this.user.update({ thinkingCollapsed: desiredCollapsed }));
    } catch (error) {
      host = Promise.reject(error);
    }
    // Handle the host outcome even if the caller already got a timeout notice:
    // the write cannot be cancelled, so its late settlement must still finish
    // the commit/reject (or be ignored as stale after dispose/supersede).
    const settled = host.then(
      () => this.finalize(token, { error: false, conflict: false }),
      (error) => {
        const conflict = (error as { code?: unknown } | null)?.code === 'SETTINGS_CONFLICT';
        this.logger.warn(
          `[dsh-build-tui] /thinking user save failed: ${error instanceof Error ? error.message : String(error)}`,
        );
        return this.finalize(token, { error: true, conflict });
      },
    );
    const winner = await Promise.race([settled, timeout]);
    if (timeoutTimer !== null) clearTimeout(timeoutTimer);
    if (winner === 'timeout') {
      const current = this.pending;
      if (current !== null && current.token === token) current.timedOut = true;
      return { kind: 'timed-out' };
    }
    return winner;
  }

  /**
   * Event-driven recovery for a settled-but-unconfirmed write. Called by the
   * lifecycle on every own-entry `settings/document-updated`; it never pushes
   * the Thinking field itself, only commits/rejects the pending write and
   * notifies the current-window projector.
   */
  reconcile(): void {
    const pending = this.pending;
    if (pending === null || !pending.settled || this.disposed) return;
    const read = readThinkingUser(this.user);
    if (read.status === 'unreadable') return;
    if (read.status === 'set' && read.collapsed === pending.desiredCollapsed) {
      this.commit(pending.token);
    } else {
      this.reject(pending.token);
    }
  }

  /** Clear pending on plugin teardown; never touches the user file. */
  dispose(): void {
    this.disposed = true;
    this.clearPending();
  }

  private finalize(
    token: number,
    options: { error: boolean; conflict: boolean },
  ): ThinkingWriteOutcome {
    const pending = this.pending;
    if (pending === null || pending.token !== token) {
      return this.resolvedOutcome(token, options);
    }
    pending.settled = true;
    if (options.error) {
      // The host conflict guard runs before applying the edit (definitive
      // not-written); other errors may be partial/unattributable. In neither
      // case does readback equality prove *this* attempt wrote, so never
      // commit/advance revision here. Reject + notify projects the actual
      // external/latest value without claiming success.
      this.reject(token);
      return {
        kind: 'write-error',
        attribution: options.conflict ? 'not-written' : 'unknown',
        conflict: options.conflict,
      };
    }
    const read = readThinkingUser(this.user);
    // `readThinkingUser` can synchronously emit `settings/document-updated`
    // (host describe/revision bookkeeping). The lifecycle listener then calls
    // `reconcile()`, which may commit/reject **inside** this read. Re-check
    // ownership after the read: the operation result belongs to whichever path
    // actually settled the token, including its projection result.
    if (this.pending === null || this.pending.token !== token) {
      return this.resolvedOutcome(token, options);
    }
    if (read.status === 'unreadable') {
      return { kind: 'unconfirmed' };
    }
    if (read.status === 'set' && read.collapsed === pending.desiredCollapsed) {
      this.commit(token);
      return this.resolvedOutcome(token, options);
    }
    this.reject(token);
    return this.resolvedOutcome(token, options);
  }

  /** The one authoritative outcome for a token that is no longer pending. */
  private resolvedOutcome(
    token: number,
    options: { error: boolean; conflict: boolean },
  ): ThinkingWriteOutcome {
    const resolved = this.lastResolved;
    if (resolved === null || resolved.token !== token) return { kind: 'stale' };
    if (resolved.outcome === 'committed') {
      return options.error
        ? {
            kind: 'write-error',
            attribution: options.conflict ? 'not-written' : 'unknown',
            conflict: options.conflict,
          }
        : { kind: 'confirmed', refreshFailed: resolved.refreshFailed };
    }
    return options.error
      ? {
          kind: 'write-error',
          attribution: options.conflict ? 'not-written' : 'unknown',
          conflict: options.conflict,
        }
      : { kind: 'dropped' };
  }

  private commit(token: number): void {
    const pending = this.pending;
    if (pending === null || pending.token !== token) return;
    this.pending = null;
    this.committed = pending.expected;
    this.revision += 1;
    const refreshFailed = !this.notifyChange();
    this.lastResolved = { token, outcome: 'committed', refreshFailed };
  }

  private reject(token: number): void {
    const pending = this.pending;
    if (pending === null || pending.token !== token) return;
    this.pending = null;
    this.lastResolved = { token, outcome: 'rejected', refreshFailed: false };
    // The projector re-reads the actual user lane (no longer pending), so a
    // host drop/failed write never leaves a stale UI mirror.
    this.notifyChange();
  }

  /** Projection errors are surfaced as refreshFailed, never thrown to callers. */
  private notifyChange(): boolean {
    try {
      this.onChange();
      return true;
    } catch (error) {
      this.logger.warn(
        `[dsh-build-tui] thinking projection failed after commit: ${error instanceof Error ? error.message : String(error)}`,
      );
      return false;
    }
  }

  private clearPending(): void {
    this.pending = null;
    this.lastResolved = null;
  }
}
