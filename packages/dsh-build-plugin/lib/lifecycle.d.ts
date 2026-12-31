import type { WindowDelivery } from './runtime/agent-transition.js';
import type { Context, Logger } from '@deepseek-ai/cordis';
import { type SessionEvent } from '@deepseek-ai/dsh-session';
import type { AgentHandle } from '@deepseek-ai/dsh-agent';
import type { PluginConfig, PresentationEvent, TuiAction } from './types.js';
import { ConfigStore } from './config/scopes.js';
import type { CommandOutcome } from './commands.js';
import { type LiveSessionEntry, type RuntimeState } from './runtime/state.js';
/**
 * 会话绑定订阅回调的表面所有权（模式的
 * agent+store 两元）。`watchUserSettings` / `permission-presets/catalog-changed`
 * 的回调在 enterChat 安装时捕获所有权；回调入口与一切副作用前核对 ——
 * rebind（disposeChatBindings → 新 enterChat）后迟到的宿主通知以旧
 * agent/store 身份丢弃：旧回调不得以旧 cwd 重算新 state、不得为新会话推进
 * catalog 代际或重推环。disposeChatBindings 仍先卸载订阅（主防线），此处是
 * 卸载窗口竞争余量的第二道闸。
 */
export interface ChatSurfaceOwnership {
    entry: LiveSessionEntry | null;
    store: unknown;
}
export declare function captureChatSurfaceOwnership(state: RuntimeState): ChatSurfaceOwnership;
export declare function chatSurfaceOwnershipHeld(state: RuntimeState, owned: ChatSurfaceOwnership): boolean;
/**
 * the same resolved config snapshot, built BEFORE `tuiReady` so both bind
 * paths can put it in front of the durable replay. This is not a second config
 * source: it reads the values `recomputeSettings()` already resolved, and the
 * later `pushConfigs()` push stays the idempotent refresh.
 */
export declare function prependInitialConfig(state: RuntimeState, initialEvents: readonly PresentationEvent[], sessionId: string): PresentationEvent[];
/**
 * Push a Chinese `command_result` feedback line (control tier).
 * `outcome` is an OPTIONAL payload field
 * ('success' | 'error' | 'warning') consumed by the Rust ✓/⚠/✗ hint split;
 * absent = neutral (no prefix, gray). Backward compatible both ways.
 */
export declare function pushCommandResult(state: RuntimeState, text: string, outcome?: CommandOutcome, toast?: boolean): void;
export declare function copyTextAndReport(state: RuntimeState, action: Extract<TuiAction, {
    type: 'copy' | 'selection-copy';
}>): void;
/** Restore the host's current facts after either replay path. No pending
 * callbacks, queue rows or writing actions are reconstructed from history. */
export declare function reconcileWindow(state: RuntimeState, entry: LiveSessionEntry, log: readonly SessionEvent[]): void;
export declare function enterChat(ctx: Context, config: PluginConfig, state: RuntimeState, logger: Logger, handle: AgentHandle, tuiAlreadyStarted: boolean, opts?: {
    sessionSwitch?: boolean;
    resumeRequestId?: string;
    delivery?: WindowDelivery;
    draftPrefill?: string;
    branchSource?: {
        id: string;
        title?: string;
    };
    restoreSettings?: ConfigStore;
}): Promise<boolean>;
/** The transport that successfully delivered a bind's replay. */
export type ReplayTransport = 'direct' | 'history-batch' | 'history-batch-delta';
/**
 * Delivers one bind's replay batch to the running TUI.
 *
 * Small bindings keep the single `pushEvents` call. A large replay (the 8k/16k
 * logs that exceeded the live 4,096 durable ring and forced an overflow resync)
 * goes through the dedicated `(sessionId, generation)` history-batch transport
 * instead: control tier first (reset → resolved config → chat_start), then the
 * durable replay in chunks that bypass the live ring, then one explicit seal.
 *
 * a refused begin/chunk/seal is NEVER treated as success. The delivery
 * is retried once as a clean full replay through the SAME transport; if that
 * also fails an error is thrown so the caller cannot publish a window or
 * advance the unread watermark for a replay the user never received. An
 * oversized replay is never jammed into a single bounded ring push.
 *
 * @returns the transport used, for the binding's log line and receipts.
 */
export declare function deliverReplayBatch(state: RuntimeState, window: {
    sessionId: string;
    generation: number;
}, controls: PresentationEvent[], replay: readonly PresentationEvent[], logger: Logger, delivery?: WindowDelivery): ReplayTransport;
/**
 * Replay events above this count travel through the dedicated history-batch
 * transport. Below it the single `pushEvents` call is already comfortably
 * inside the 4,096 live durable ring.
 */
/** The replay size above which delivery must use the dedicated history transport. */
export declare const HISTORY_BATCH_THRESHOLD = 2048;
/** Ordinary new/claim first screen only; explicit config resume keeps its existing policy. */
export declare function enterStartupSession(ctx: Context, config: PluginConfig, state: RuntimeState, logger: Logger, handle: AgentHandle): Promise<boolean>;
/** Async bootstrap: services → native → direct agent → fold → TUI → live. */
export declare function bootstrap(ctx: Context, config: PluginConfig, state: RuntimeState, logger: Logger): Promise<void>;
/**
 * Plugin entry. The end of apply() IS the activation point in this Cordis
 * fork (no `ready` event); the bootstrap is fire-and-forget because awaiting
 * `loader.await()` synchronously here would deadlock the Loader.
 */
