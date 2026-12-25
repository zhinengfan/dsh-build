/** 活会话表惰性取表（组合根与测试夹具未列 `liveSessions` 时现建；同
 * `projectionFor` 的 house 先例 —— 生产路径全部经 bind/teardown 走这里）。 */
export function liveTableOf(state) {
    return state.liveSessions ?? (state.liveSessions = new Map());
}
/**
 * 当前窗口的活会话表条目（**同步** active-window 查找）。`activeSessionId`
 * 只是选择器；所有 per-session 资源仍只存在于返回的条目里。异步回调不得在
 * await 之后调用本函数来恢复身份 —— 它们必须在 await 前捕获条目本身。
 */
export function currentLiveEntryOf(state) {
    const id = state.activeSessionId;
    if (typeof id !== 'string' || id.length === 0)
        return null;
    return liveTableOf(state).get(id) ?? null;
}
/** Synchronous active-window convenience reads (read-only; no mirror state). */
export function activeSessionOf(state) {
    return currentLiveEntryOf(state)?.session ?? null;
}
export function activeHandleOf(state) {
    return currentLiveEntryOf(state)?.handle ?? null;
}
export function activeModelSelectionOf(state) {
    return activeHandleOf(state)?.agent.model.current();
}
export function sameModelSelection(a, b) {
    return a?.provider === b?.provider && a?.model === b?.model && a?.reasoningEffort === b?.reasoningEffort;
}
/**
 * Install the read-only current-window view on a RuntimeState object. Each
 * property is a getter over `currentLiveEntryOf`; there is no writable mirror.
 * Idempotent (tests may install it after constructing a fixture).
 */
export function installWindowReadViews(state) {
    const define = (name, get) => {
        Object.defineProperty(state, name, { configurable: true, enumerable: true, get });
    };
    define('session', () => activeSessionOf(state));
    define('handle', () => activeHandleOf(state));
    define('configStore', () => currentLiveEntryOf(state)?.configStore ?? null);
    define('commandBridge', () => currentLiveEntryOf(state)?.commandBridge ?? null);
    define('approvalAnswerer', () => currentLiveEntryOf(state)?.approvalAnswerer ?? null);
    define('questionBridge', () => currentLiveEntryOf(state)?.questionBridge ?? null);
    define('snapshotBuilder', () => currentLiveEntryOf(state)?.snapshotBuilder ?? null);
    define('workSurfaces', () => currentLiveEntryOf(state)?.workSurfaces ?? null);
    define('disposeListener', () => currentLiveEntryOf(state)?.disposeListener ?? null);
    define('disposeVisibilityWatch', () => currentLiveEntryOf(state)?.disposeVisibilityWatch ?? null);
    define('disposeCommands', () => currentLiveEntryOf(state)?.disposeCommands ?? null);
    define('disposeSnapshotTimer', () => currentLiveEntryOf(state)?.disposeSnapshotTimer ?? null);
    define('recomputeConfigs', () => currentLiveEntryOf(state)?.recomputeConfigs ?? null);
    define('batcher', () => currentLiveEntryOf(state)?.batcher ?? null);
    define('lastSeq', () => {
        const id = state.activeSessionId;
        return id === null ? -1 : state.sessionWatermarks?.get(id) ?? -1;
    });
}
/**
 * 按会话投递水位记账。原全局单值 `lastSeq` 的按会话取代；
 * `lastSeq` 字段保留为「当前会话」镜像，仅供不可触碰消费方（actions.ts
 * resync 重折算、burst 探针），由调用点与本表锁步更新 —— 记账权威在这三个
 * helper 背后的表里。读写是 `RuntimeState` 选择器/表的纯访问，因此与
 * `liveTableOf` 同住本模块。
 */
/** 读指定会话的投递水位；无账（未入账/旧夹具）按 -1 折 —— 与旧单字段初始
 * 值同语义（首个 durable seq = 0 ⇒ expected = 0）。 */
export function sessionWatermark(state, sessionId) {
    return state.sessionWatermarks?.get(sessionId) ?? -1;
}
/** 推进指定会话的水位（max 语义与旧单字段一致；惰性建账，会话间互不干扰
 * —— A 会话的账目永不参与 B 会话的 duplicate 判定）。 */
export function advanceSessionWatermark(state, sessionId, seq) {
    const table = state.sessionWatermarks ?? (state.sessionWatermarks = new Map());
    table.set(sessionId, Math.max(table.get(sessionId) ?? -1, seq));
}
/** 按会话清账（幂等）。清账点 = 切换 dispose 路径（disposeSourceHandle 清
 * 源会话、cleanupTarget 清失败目标）—— 账目不跨绑定残留。 */
export function clearSessionWatermark(state, sessionId) {
    state.sessionWatermarks?.delete(sessionId);
}
/** 当前会话的 cwd（唯一权威：`SessionHeader.cwd`，不是进程启动目录）。 */
export function currentSessionCwdOf(state) {
    const cwd = activeSessionOf(state)?.header?.cwd;
    return typeof cwd === 'string' && cwd.trim().length > 0 ? cwd.trim() : undefined;
}
/** 当前绑定会话的呈现地址（无绑定/空 id → undefined = 不盖章，
 * 两侧缺省语义按当前活动会话处理）。 */
export function currentSessionIdOf(state) {
    const id = state.activeSessionId;
    if (typeof id === 'string' && id.length > 0)
        return id;
    return undefined;
}
/**
 * 按会话待确认表 —— 每个活会话的未决审批 key 与未决提问
 * requestId 的**计算视图**，读源是各条目桥自己的 pending 账（waterfall
 * promise 的归属登记；不落第二份状态、无锁步维护）。N 合同 3/4 的「零永久
 * 搁置可枚举」核查面 + 切片内状态行提示段（`waiting` 半字段）的唯一
 * 数据源： 按「该会话是否有挂起审批/提问」消费本视图，不得另建账本。
 * 进程重启 = 全新内存态（桥与表都为空；N 合同 4 尾半：提问随请求消失、
 * 不做持久化恢复）。 */
export function pendingConfirmationsOf(state) {
    const out = [];
    for (const entry of liveTableOf(state).values()) {
        const approvals = entry.approvalAnswerer?.pendingKeys() ?? [];
        const questions = entry.questionBridge?.pendingRequestIds() ?? [];
        if (approvals.length === 0 && questions.length === 0)
            continue;
        out.push({ sessionId: entry.sessionId, approvals, questions });
    }
    return out;
}
//# sourceMappingURL=state.js.map