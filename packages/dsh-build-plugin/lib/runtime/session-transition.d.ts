import { type LiveSessionEntry, type OpenCommittedReceipt } from './state.js';
import type { Context, Logger } from '@deepseek-ai/cordis';
import type { PluginConfig } from '../types.js';
import type { ForkTurnPayload } from '../fork.js';
import type { RuntimeState } from '../runtime/state.js';
/** 一次日志读取确定的分支截点与可选回合。 */
export interface ForkAdmission {
    /** 所选回合的 `turn/end` 序号，复制时包含该事件。 */
    boundary: number;
    /** 本次准入时已结束的回合。 */
    turns: ForkTurnPayload[];
    /** The authoritative Session Log seq represented by this admission fold. */
    projectionRevision: number;
}
/** 时间线和回退选择器确认时的会话、窗口代次与日志位置。 */
export interface ForkActionIdentity {
    sessionId?: string;
    generation?: number;
    /** Durable Session Log seq represented by the Rust branch projection. */
    projectionRevision?: number;
}
/**
 * 在冻结输入前同步校验截点。命令默认取最近的 turn/end，显式选择必须
 * 仍是当前日志中的 turn/end。没有可用截点时不启动切换。
 */
export declare function admitForkBoundary(state: RuntimeState, requestedBoundary: number | undefined, identity?: ForkActionIdentity): ForkAdmission | null;
/** 普通分支与回退共用切换流程。`/fork` 复用同一次命令处理中的准入结果。 */
export declare function transitionToFork(ctx: Context, config: PluginConfig, state: RuntimeState, logger: Logger, requestedBoundary: number | undefined, opts?: {
    directive?: string;
    identity?: ForkActionIdentity;
    admission?: ForkAdmission;
    entry?: 'fork' | 'rewind';
}): Promise<OpenCommittedReceipt | undefined>;
/**
 * The rolled-back transition outcome carries the ORIGINAL
 * host error in `outcome.error` (the reason was hidden in tmux — `switchIntoSession` dropped it behind a neutral
 * command_result while the coordinator had the full
 * `SessionFormatUnsupportedError`). Log it loudly; exported for the unit test
 * that pins the logger.error contract.
 */
export declare function logTransitionRollback(logger: Logger, outcome: {
    status: string;
    error?: unknown;
}, label: string): void;
/**
 * `/resume` 确认后的唯一执行路径，「退出重启」已被本函数的**进程内
 * 切换** 取代。切换时保留会话，只改变当前观察目标。详见
 * docs/architecture.md#会话交接与恢复。
 *
 *   1) admission（resume-apply 分支已复核 resumeGuardHint 同集守卫；此处复核
 *      target 有效性——非当前会话、live 但**不在活会话表内** fail-closed、
 *      存在于 persistence 候选）；
 *   2) coordinator `transitionObserve`（switch-observe 相位序）——
 *      freeze input → sessions.flush source（落盘后旧会话才可被 resume，
 *      不变）→ register source（unbind 观察面，句柄+绑定整组活进
 *      活会话表；**零 cancel、零 dispose、零 clear**）→ 观察重绑 target
 *      （表内活会话 = 重绑现有句柄，不调 `createOrResumeAgent`/
 *      `agents.resume`；冷目标 = 既有 strict create/resume）→ enterChat
 *      全量重放（session_reset + initialEvents + chat_start 同批；
 *      sessionSwitch 标记让 Rust 用 per-session stash 换装 composer 草稿）→
 *      commit generation → restore input；
 *   3) 失败恢复（合同 6 三句逐字保留、机制改写）：register 前失败 = 仅恢复
 *      输入；register 后失败 = rollback = **重绑活的 source 句柄** + 重放批
 *      （不再从 persistence resume 回 source）；重绑 source 自身失败 →
 *      fatal → 既有 teardown（终端恢复）。
 *
 * 观察上限不变：任一时刻至多一个会话被投影（active_view 语义）；generation
 * delivery guard 沿用 ——旧 generation 的异步交付在窗口内全部被拒。
 */
export declare function switchIntoSession(ctx: Context, config: PluginConfig, state: RuntimeState, logger: Logger, targetSessionId: string | undefined): Promise<OpenCommittedReceipt | undefined>;
/** Capture the generation + session/agent identity at admission time. */
export declare function deliveryToken(state: RuntimeState): {
    ownerWindow: import("../types.js").DisplayWindow | null | undefined;
    generation: number;
    identity: {
        sessionId: string;
        agentRef: object;
    };
    entry: LiveSessionEntry | null;
} | {
    entry: LiveSessionEntry;
    generation: number;
    identity: import("../runtime/agent-transition.js").DeliveryIdentity;
    ownerWindow: import("../types.js").DisplayWindow | null | undefined;
};
/** Final-delivery check: same generation, live state, identity unchanged.
 *
 * When neither handle nor session is bound, no transition could have
 * committed (the coordinator requires both to exist), so the guard passes
 * and the delivery proceeds under the `live()` gate alone. */
export declare function deliveryAllowed(state: RuntimeState, token: ReturnType<typeof deliveryToken>): boolean;
/**
 * fail-closed recovery for an action that reached the host
 * while `inputStopped`. The silent `return` dropped the draft AFTER Rust had
 * already cleared the composer. A plain submit has no Rust-side identity, so
 * it uses `draft_restore`; image submits have an identity and
 * must use their existing reject handshakes so Rust can restore the complete
 * pending copy with image chips.
 *
 * This is deliberately a reject, not an automatic resend. Retrying here
 * would retarget input into whichever session wins the transition and would
 * make the TUI own delivery policy. Rust keeps the pending copy and
 * restores it at the frame-top restore boundary, where newer user input is
 * never overwritten.
 */
export declare function retainInputDuringSwitch(state: RuntimeState, input: {
    kind: 'text';
    text: string;
    submissionId?: string;
} | {
    kind: 'image';
    text: string;
    submissionId?: string;
}): void;
