/**
 * 给展示事件盖上会话呈现地址。幂等 —— 已带址的事件原样返回
 * （`session_reset`/`chat_start` 构建器的 envelope 址与 payload.sessionId 是
 * 同一事实，不得被二次盖章改写）；无址会话（`undefined`）不盖章（兼容窗口：
 * 两侧缺省语义按当前活动会话处理）。
 */
export function withSessionAddress(event, sessionId) {
    if (sessionId === undefined || event.sessionId !== undefined)
        return event;
    return { ...event, sessionId };
}
/**
 * Non-durable sentinel for the JS→Rust resync-requested control event.
 * The Rust DTO exposes `seq` as u32 (napi-supported), so the sentinel must be
 * representable in u32; `u32::MAX` can never collide with a realistic DSH
 * session-log seq and is ignored by the Rust control tier before seq tracking.
 */
export const RESYNC_CONTROL_SEQ = 0xffffffff;
/**
 * 未读「用户可见」判据（活动定义，逐字落口径）：
 * `assistant/message`、`tool/result`，或 **`source.kind === 'user'`** 的
 * `user/message`（人的提示）。排除：非展示事件（边界标记/尝试/错误）、
 * `system/message`、plugin 注入的 `user/message` 载体（source.kind ≠ 'user'，
 * 含 `user-question-reply`）。source 整体缺省的旧日志按普通用户消息保守纳入
 * （与 foldTurnCopyText 的 口径一致）。
 */
export function isEligibleActivityEvent(event) {
    if (event.type !== 'assistant/message' && event.type !== 'tool/result' && event.type !== 'user/message') {
        return false;
    }
    if (event.type === 'user/message') {
        const source = event.data?.source;
        const kind = source?.kind;
        if (kind !== undefined && kind !== 'user')
            return false;
    }
    return true;
}
/**
 * 合格活动事件的最大 seq（`activitySeq`）。只认非负安全整数的 seq（坏 seq
 * 不计）；没有合格活动 → `undefined`（调用方以 -1 表示「完整读卷且
 * 无合格活动」的 baseline 哨兵，两套坐标不得混用）。
 */
export function maxActivitySeqOf(events) {
    let max;
    for (const event of events) {
        if (!isEligibleActivityEvent(event))
            continue;
        const seq = event.seq;
        if (typeof seq !== 'number' || !Number.isSafeInteger(seq) || seq < 0)
            continue;
        if (max === undefined || seq > max)
            max = seq;
    }
    return max;
}
/**
 * The cohesive history transport, or null when the loaded native predates it.
 * Capability presence is decided here once; callers never re-check individual
 * optional methods.
 */
export function historyBatchTransport(native) {
    const { beginHistoryBatch, pushHistoryChunk, sealHistoryBatch, cancelHistoryBatch, historyPrefix, invalidateHistoryPrefix, } = native;
    if (typeof beginHistoryBatch !== 'function'
        || typeof pushHistoryChunk !== 'function'
        || typeof sealHistoryBatch !== 'function'
        || typeof cancelHistoryBatch !== 'function'
        || typeof historyPrefix !== 'function'
        || typeof invalidateHistoryPrefix !== 'function') {
        return null;
    }
    return {
        begin: (window, endSeq, deltaFrom, prefixDigest, projectionVersion, targetDigest) => beginHistoryBatch(window, endSeq, deltaFrom, prefixDigest, projectionVersion, targetDigest),
        pushChunk: (window, events) => pushHistoryChunk(window, events),
        seal: (window) => sealHistoryBatch(window),
        cancel: () => cancelHistoryBatch(),
        prefix: (window, latestSeq) => historyPrefix(window, latestSeq),
        invalidate: (window) => { invalidateHistoryPrefix(window); },
    };
}
// ---------------------------------------------------------------------------
// manual-shell lifecycle records (versioned, JSON-safe, immutable).
//
// Manual shell persists ONLY one atomic official `user/message` carrier per
// settled execution, with the structured facts in its
// `meta['dsh-build/shell']` record. `ShellLifecycleEvent` is
// the projection DTO the plugin derives from that carrier for the Rust TUI's
// Shell-block presenter, and `meta['dsh-build/shell']` carries the same shape.
// The superseded carriers — the plugin-custom `dsh-build/shell` event, then the
// official `tool/call` + `tool/result` pair with a `shell-<uuid>`
// callId — are NOT read (no backwards compatibility,
// old data included). They are deliberately plain data: no AbortSignal, no
// private API.
// ---------------------------------------------------------------------------
export const SIDE_CLOSED_RECORD = 'plugin:dsh-build/side-closed';
export const SHELL_EXIT_RECORD = 'plugin:dsh-build/pending-shell';
/** Version of the shell lifecycle event schema (bump when the shape changes). */
export const SHELL_EVENT_VERSION = 1;
//# sourceMappingURL=types.js.map