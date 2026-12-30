import type { SessionEvent } from '@deepseek-ai/dsh-session';
import { ToolPresenter } from './tools.js';
import type { PresentationEvent } from './types.js';
/** Join the visible text of an LLM message content block array (text blocks only). */
export declare function textFromContentBlocks(content: unknown): string | null;
/** RC2 keeps the last finalized message for each step. A retry clears that
 * step only. Later tool calls cannot change an earlier step's answer. */
export declare function finalAssistantText(events: readonly SessionEvent[], endIndex: number): boolean | undefined;
/**
 * One presentation projector per plugin instance. Stateful (per-block
 * assemblers) — create once, use for both the initial replay fold and the live
 * firehose (events arrive in seq order, so the projection is order-correct).
 *
 * 构造时可携带会话呈现地址 —— 折叠/投影出口（`project`、
 * `projectAssistantStreamFrame`、image/offload 的延迟更新）给每个产出事件
 * 盖章（幂等；未传址 = 旧行为，事件无址走两侧缺省语义）。projector 的寿命
 * 是一次 enterChat 绑定（一个会话），构造即绑定其 `session.id`。
 */
export declare class PresentationProjector {
    private readonly sessionAddress?;
    private readonly session?;
    private readonly assemblers;
    private readOnlyHistory?;
    private readonly failedHistoryPrograms;
    constructor(sessionAddress?: string | undefined, session?: object | undefined);
    /** 出口盖章（幂等 —— 已带址不覆盖，单一事实）。 */
    private stamp;
    /**
     * Host-facts (MAJOR-1 fix): image-offload state folded from
     * `image/offload` events — target event seq → offloaded depth-first image
     * indexes. Raw `user/message` events never carry `offloaded` (that flag
     * exists only in the host's `deriveMessages()` projection), so the
     * placeholder marks are derived HERE from the offload record + the
     * original event, purely as a read-only presentation update (the log is
     * never rewritten).
     */
    private readonly offloadedImages;
    /**
     * Content-block arrays of already-projected image-bearing user messages,
     * by seq (references into the authoritative log — no copies). The offload
     * handler needs the original attachment names and the plain-text
     * projection source for its late updates; only image-bearing messages are
     * retained (they are the only possible targets).
     */
    private readonly imageUserContent;
    /**
     * The offload marks each emitted user-message projection already carried,
     * by seq. The offload handler queues a late update only when a target was
     * emitted WITHOUT the marks it now carries — which is exactly the live
     * path (single-pass); in a pre-seeded replay fold the marks were inline,
     * so no duplicate update is queued.
     */
    private readonly emittedOffloadMarks;
    /**
     * Deferred `user_message_update` control events queued by an offload that
     * landed after its target user message was already projected (live path).
     * The lifecycle drains them right after the triggering event's projection;
     * `fold()` never queues (marks are pre-seeded and applied inline).
     */
    private readonly deferredUpdates;
    /**
     * The turn:step of the open live attempt (DSH 0.1.5
     * `agent/assistant-stream`). `start` opens it, `chunk` re-projects its full
     * text, `end` closes it. Null until a `start` frame arrives.
     */
    private liveAttemptKey;
    /**
     * Pre-seed the offload state from a seq-ordered event list BEFORE folding
     * it, so user-message projections are born with their final marks (cold
     * replay: the bubble never flickers unmarked). `fold()` calls this; custom
     * fold loops (`foldTurnCopyText`) must too, or their user text loses the
     * offload marks.
     */
    seedImageOffloads(events: readonly SessionEvent[]): void;
    private mergeOffloadTargets;
    /**
     * Take the deferred user-message updates queued by `image/offload`
     * projections (live path; empty after a `fold()`). Pushed to Rust verbatim
     * — control events, so they never touch the durable seq chain.
     */
    drainDeferredUserUpdates(): PresentationEvent[];
    /**
     * Host-facts (MAJOR-1 fix): project one `image/offload` event.
     * Forwards the event (Rust renders the dim marker row) with the derived
     * `resolved` attachment-name annotation; applies the read-only state
     * update to affected user messages — an already-emitted target gets a
     * deferred `user_message_update` control carrying the re-projected marked
     * text, so live settles on the same projection a pre-seeded replay fold
     * produces inline.
     */
    private projectImageOffload;
    /**
     * Project one `agent/assistant-stream` frame (DSH 0.1.5 process-live
     * publication) into a `transient` `assistant_chunk` with the full-text
     * replace semantics the Rust delta slot expects. `start` opens (and resets)
     * the live block, `end` renders nothing (the durable settlement that precedes
     * it releases the block). `seq` is supplied by the caller — a transient
     * projection has no log seq of its own; the plugin passes the current durable
     * watermark as a render-ordering hint.
     */
    projectAssistantStreamFrame(frame: unknown, seq: number): PresentationEvent | null;
    private projectAssistantStreamFrameUnstamped;
    /**
     * Map one durable session event to its presentation event (projected).
     * When a `ToolPresenter` is supplied (chat phase), `tool/call` and
     * `tool/result` payloads are enriched with the DSH `presentCall` /
     * `presentResult` view DTO (generic fallback guaranteed).
     */
    /**
     * public 出口 —— 盖当前会话址后返回（见类注释）。投影
     * 本体在 {@link projectUnstamped}。
     */
    project(event: SessionEvent, tools?: ToolPresenter): PresentationEvent;
    /**
     * The durable events of the turn currently being folded, from its
     * `turn/start` through `turn/end`. This is an ephemeral fold input, not a
     * second message store: it exists only so the official
     * `deriveTurnTokenUsage` can prove the turn's exact provider-reported total
     * from the same Session Log events the rest of this projector consumes. It is
     * cleared on every turn boundary and never persisted or exposed.
     */
    private turnEvents;
    private readonly changeTargets;
    /**
     * Attach the official per-turn usage aggregate to a `turn/end` presentation
     * event (`payload.turnUsage`, the Rust DTO field). The base fold returns
     * `undefined` whenever the turn's attempt lifecycle is incomplete, a bucket
     * is unsafe, or the provider omitted a cache bucket that the exact total
     * needs; this method then adds nothing — the TUI omits the total instead of
     * inventing one. Replay and live both pass through here because `fold()`
     * and the live firehose call the same `project()`.
     */
    private attachTurnDetails;
    private projectUnstamped;
    private projectPayload;
    private projectToolResult;
    /** Drop per-block assemblers that settled (their chunks are committed). */
    private releaseAssemblers;
    /**
     * Project a replay fold (seq-sorted, defensive re-sort — never reorder).
     * The offload state is seeded FIRST so user-message projections are born
     * with their final placeholder marks (cold replay = the same settled shape
     * the live path reaches via the deferred updates). A fold never queues
     * deferred updates (marks apply inline); the defensive drain discards any
     * rather than letting a stray escape into a later live push.
     */
    fold(events: readonly SessionEvent[], tools?: ToolPresenter): PresentationEvent[];
}
/**
 * （修复）：`/copy <N>` 的回合正文折取 —— 只读投影。
 *
 * Rust 的 turn 折取（FullscreenModel::turn_text）按「组头之间全部非空 body」
 * 收取，而 fold-only 扩展事件（请求组装、queue splice、title-llm 等）经
 * `toPresentationEvent` 原样转发，Generic 节点 body = 原始 JSON —— 全部被扫进
 * 剪贴板（12KB 含完整 system prompt 的泄漏载荷）。回合范围因此改
 * 由 TS 按同一 Session Log 折取：边界与 Rust 锚表同源（`turn` 类事件、
 * `payload.turn`、`reason` 缺省 = start 侧锚；下一 `turn/start` 前闭），正文
 * 只取合同承诺的 user+assistant（`user_message.content` /
 * `assistant_message.content` / `assistant_chunk.text`）。user 侧只取
 * `source.kind === 'user'` 的人类消息 —— DSH 同样以 `user/message` 落日志的
 * 上下文注入载体（`agent-instructions` / `plugin` snapshot /
 * `skill-catalog`，正文即 system-reminder 帧）不算用户正文（口径）。
 * 手工 shell 载体与 thinking/tool/Generic 一概不取。一次性 projector 折放
 * attempt 记录，不触碰 live 流水线状态；Session Log 仍是唯一事实源
 * 返回 null = 无该回合或回合无正文（调用方给中性提示）。
 */
export declare function foldTurnCopyText(events: readonly SessionEvent[], turn: number): string | null;
