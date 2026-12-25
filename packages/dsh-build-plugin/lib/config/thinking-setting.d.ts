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
import type { UserSettingsScopeLike } from './scopes.js';
/** 单次 `/thinking` 写入的结果（文案由 actions 层本地化）。 */
export type ThinkingWriteOutcome = {
    kind: 'confirmed';
    refreshFailed: boolean;
} | {
    kind: 'dropped';
} | {
    kind: 'unconfirmed';
} | {
    kind: 'busy';
} | {
    kind: 'timed-out';
} | {
    kind: 'read-failed';
} | {
    kind: 'disposed';
} | {
    kind: 'stale';
} | {
    kind: 'write-error';
    /**
     * `not-written` = host conflicted before applying (SETTINGS_CONFLICT),
     * `unknown` = other failure; readback equality is never used to claim
     * this attempt wrote or to advance revision.
     */
    attribution: 'not-written' | 'unknown';
    conflict: boolean;
};
export declare class ThinkingSetting {
    private readonly user;
    private readonly logger;
    private readonly timeoutMs;
    private committed;
    private revision;
    private pending;
    private lastResolved;
    private nextToken;
    private disposed;
    private onChange;
    constructor(user: UserSettingsScopeLike, logger: Logger, timeoutMs?: number);
    /** Called by the composition root with a closure that projects the current window. */
    setOnChange(onChange: () => void): void;
    get current(): ThinkingDefault;
    get currentRevision(): number;
    get hasPendingWrite(): boolean;
    /** True until the host write promise actually settles (not a timeout). */
    get writeUnsettled(): boolean;
    /**
     * Read + project the effective Thinking default. While a write is pending,
     * return the last committed value without reading the unverified user lane.
     */
    project(): ThinkingDefault;
    /**
     * Start one `/thinking` write. A settled-but-unconfirmed pending write is
     * superseded by the new token; an unsettled host write (including one that
     * already timed out) refuses the new command.
     */
    request(desiredCollapsed: boolean): Promise<ThinkingWriteOutcome>;
    /**
     * Event-driven recovery for a settled-but-unconfirmed write. Called by the
     * lifecycle on every own-entry `settings/document-updated`; it never pushes
     * the Thinking field itself, only commits/rejects the pending write and
     * notifies the current-window projector.
     */
    reconcile(): void;
    /** Clear pending on plugin teardown; never touches the user file. */
    dispose(): void;
    private finalize;
    /** The one authoritative outcome for a token that is no longer pending. */
    private resolvedOutcome;
    private commit;
    private reject;
    /** Projection errors are surfaced as refreshFailed, never thrown to callers. */
    private notifyChange;
    private clearPending;
}
