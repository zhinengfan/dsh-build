import type { Context, Logger } from '@deepseek-ai/cordis';
import type { AgentHandle } from '@deepseek-ai/dsh-agent';
import { type ForkTurnPayload } from '../fork.js';
import { type ExitDrafts, type PluginConfig } from '../types.js';
import { type LiveSessionEntry, type OpenCommittedReceipt, type RuntimeState } from './state.js';
import type { ReceiptSink } from './submission-receipt.js';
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
    scope?: 'timeline';
    values?: ExitDrafts;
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
 * 新建、列表确认和直达 ID 共用这条切换路径。先检查能否保留原输入，
 * 再冻结输入、校验目标并刷盘。切走只解除观察绑定，后台实例继续工作。
 * 目标若已在表内就重绑，冷目标交给宿主打开。窗口控制事件和重放交付后
 * 才提交代次。失败时恢复原实例，或回到原来的只读列表。
 */
export declare function switchIntoSession(ctx: Context, config: PluginConfig, state: RuntimeState, logger: Logger, targetSessionId: string | undefined, createNew?: () => Promise<AgentHandle>, local?: ExitDrafts, intent?: {
    entry: 'resume';
    requestId: string;
} | {
    entry: 'fork' | 'rewind';
    current: () => boolean;
    branchSource: {
        id: string;
        title?: string;
    };
    draftPrefill?: string;
}): Promise<OpenCommittedReceipt | undefined>;
/** A presentation token never owns the outcome of a host submission. */
export declare function deliveryToken(state: RuntimeState): {
    generation: number;
    identity: null;
    entry: null;
    window: import("../types.js").BoundWindow | null;
    ownerWindow: import("../types.js").BoundWindow | null | undefined;
} | {
    entry: LiveSessionEntry;
    generation: number;
    identity: import("./agent-transition.js").DeliveryIdentity;
    window: import("../types.js").BoundWindow | null;
    ownerWindow: import("../types.js").BoundWindow | null | undefined;
};
export declare function deliveryAllowed(state: RuntimeState, token: ReturnType<typeof deliveryToken>): boolean;
/** Pair a frozen submit with the pending draft held by its source composer.
 * A switch never authorizes sending it again to the winning session. */
export declare function retainInputDuringSwitch(state: RuntimeState, input: {
    kind: 'text';
    text: string;
    submissionId?: string;
} | {
    kind: 'image';
    text: string;
    submissionId?: string;
}, receipt?: ReceiptSink): void;
