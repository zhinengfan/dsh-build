//! Presentation DTOs crossing the JS ↔ Rust binding boundary (binding contract,
//! `docs/architecture.md#语言边界`).
//!
//! Red-line compliance: Rust only ever receives presentation-domain DTOs — it
//! never models Cordis Context / DSH services (AGENTS.md). These are
//! stable, lossless-JSON payloads mirroring DSH `SessionEvent` *projections*,
//! not the DSH domain models themselves.
//!
//! ## Payload shapes (agreed wire contract; authoritative for the plugin builder)
//!
//! The binding contract fixes `PresentationEvent = { seq, kind, payload,
//! control?, surfaceOp?, time?, sourceEventSeqs? }` (added the envelope
//! `surfaceOp`/`time`/`sourceEventSeqs` fields; the wire keys are camelCase —
//! see the struct's `#[serde(rename_all)]`) but not the payload shape. The Rust
//! side is defensive and accepts any of:
//!
//! | kind | payload accepted |
//! |---|---|
//! | `user_message` | `{ "content": string }` or `"string"` (raw text) |
//! | `assistant_chunk` | `{ "text": string, "thinking"?: string }` or `"string"` (full projection, replace semantics) |
//! | `assistant_message` | `{ "content": string, "thinking"?: string }` or `"string"` (final text; settles the frontier) |
//! | `tool_call` | `{ "name": string, "callId"?: string, "arguments"?: string, "view": object, "turn"?: number, "step"?: number }` — `arguments` is the model-produced raw JSON string verbatim (complete detail source) |
//! | `tool_result` | `{ "name": string, "callId"?: string, "view": object, "error"?: true, "isError"?: boolean, "reason"?: string, "rawContent"?: ContentBlock, "rawMeta"?: object, "errorName"?: string, "errorCode"?: string, "arguments"?: string }` — host-facts: `reason` is the raw user-facing deny reason, present only when the host sent one (never an empty string): `isError`/`rawContent`/`rawMeta` preserve the durable result facts beside the presenter view, and each field is absent when the host sent none (never a fabricated exit code, duration or success) |
//! | `job_registered` / `job_settled` | the host `JobRegisteredData`/`JobSettledData` verbatim (`{ jobId, owner, kind, label, startedAt, toolCall?: { callId, rootCallId } }` plus terminal fields) — durable job identity; the fold joins by exact ids, never by text |
//! | `step` | free-form object plus `boundary: "start"|"end"` (identity boundary) |
//! | `turn` | free-form object (status projection); a `turn/end` may also carry `turnUsage` — the official `@deepseek-ai/dsh-token-meter/client` `TurnTokenUsage` aggregate over that turn's durable events (absent when the lifecycle cannot prove one) |
//! | `approval_request` | free-form object (e.g. `{ "requestId": string }`) |
//! | `approval_decided` | free-form object (e.g. `{ "id": string, "outcome": string }`; settles a pending approval) |
//! | `session_meta` | free-form object (e.g. `{ "sessionId": string, "agentId": string }`) |
//! | `unknown` | anything — rendered generically, never silently dropped |
//!
//! Unknown event kinds are legal (DSH forbids exhaustive `assertNever`); they are
//! classified `unknown` for display but still durable-queued by seq.
//!
//! Surface events additionally carry `surfaceOp` (the DSH envelope field
//! verbatim): `"append"` or `{ "op": "replace", "startSeq": n, "endSeq": n }`
//! (compaction; DSH 0.1.5 renamed the keys from `start`/`end` — the shadow
//! range itself rides `sourceEventSeqs`, so only `op` is read here).
//! `surfaceOp: replace` must render as a marker +
//! appended new version — never clear/reprint the committed scrollback.

use napi_derive::napi;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

pub(crate) mod control;
mod selection;
pub use selection::{CopyStatus, SelectionReceipt};

/// JSON payload type crossing the binding. Lossless JSON (DSH session event
/// requirement); napi maps it via the `serde-json` feature.
pub type JsonValue = serde_json::Value;

pub const ORCA_HOOKS_ACTIVE: &str = "orcaHooksActive";

/// Presentation event kind constants (stable strings, binding contract).
pub mod kind {
    pub const USER_MESSAGE: &str = "user_message";
    pub const ASSISTANT_CHUNK: &str = "assistant_chunk";
    pub const ASSISTANT_MESSAGE: &str = "assistant_message";
    pub const TOOL_CALL: &str = "tool_call";
    pub const TOOL_RESULT: &str = "tool_result";
    pub const STEP: &str = "step";
    pub const TURN: &str = "turn";
    pub const APPROVAL_REQUEST: &str = "approval_request";
    pub const APPROVAL_DECIDED: &str = "approval_decided";
    pub const SHELL_PROMPT: &str = "shell_prompt";
    pub const SESSION_META: &str = "session_meta";
    pub const UNKNOWN: &str = "unknown";
    /// Compaction lifecycle (official `@deepseek-ai/dsh-compaction` events).
    /// `compaction/start` holds the lock; `compaction/summary` carries the
    /// log-only shadow metadata; `compaction/end` releases the lock (with an
    /// optional error); `compaction/prune` records the shadow price right
    /// after the surface replace.
    pub const COMPACTION_START: &str = "compaction_start";
    pub const COMPACTION_SUMMARY: &str = "compaction_summary";
    pub const COMPACTION_END: &str = "compaction_end";
    pub const COMPACTION_PRUNE: &str = "compaction_prune";
    /// meta envelope events the fold must distinguish. The payload is
    /// the verbatim event `data` (the event TYPE rides the kind, not the
    /// payload — the TS fold forwards `data` verbatim and never injects
    /// envelope fields):
    /// - `request_header` — data `{ reason, header: { config } }`; only
    ///   `reason: "change"` produces a dim meta row (initial/resume do not).
    /// - `request_context` — data `{ provider, model, contextWindow? }`
    ///   (routing/capacity change; dim meta row).
    /// - `session_end_seed` — empty data; resolves a still-pending compaction
    ///   start as orphaned (official "unmatched open bracket belongs to an
    ///   ended lifecycle" semantics).
    pub const REQUEST_HEADER: &str = "request_header";
    pub const REQUEST_CONTEXT: &str = "request_context";
    pub const SESSION_END_SEED: &str = "session_end_seed";
    /// host-facts: `image/offload` — the budget-driven image-offload
    /// projection (declared-merged into SessionEventMap by the host's
    /// compaction-image-offload, 0.2.0-rc.1). Payload is the verbatim event
    /// data `{ targets: [{ seq, imageIndexes }] }` plus the derived
    /// `resolved?: [{ seq, names }]` attachment-name annotation; the fold
    /// renders it as dim marker row(s) naming each target. Read-only
    /// presentation fact.
    pub const IMAGE_OFFLOAD: &str = "image_offload";
    /// host-facts (MAJOR-1 fix): the read-only placeholder update
    /// for a user message whose images were offloaded after it was already
    /// projected (the live path). Control-only: payload `{ seq, content }` —
    /// `seq` identifies the target `user_message` event, `content` is the
    /// re-projected marked text. The fold updates that User node in place;
    /// Minimal's committed scrollback is immutable by design and consumes it
    /// silently (the `image_offload` marker row already names the attachment
    /// there).
    pub const USER_MESSAGE_UPDATE: &str = "user_message_update";
    /// Control-only kind (Phase 2): the resolved effective display config.
    /// Payload `{ version: 2, preset: 'default|verbose|debug|custom',
    /// items: { id: bool }, minimal: { showTool, showThinking, showTurn,
    /// showStep }, thinking: { default: 'auto|expanded|collapsed', revision: number } }`.
    /// `minimal` 映射进 `VisibilityConfig`；`showTurn` 仍随载荷保留（旧快照
    /// 兼容），但 Minimal 不再打印 TurnHead，故 Rust 不再把它映射成无
    /// 消费方的字段；`turnBoundary` 只经 `items` 控制 Fullscreen 的真实
    /// `TurnComplete`。`thinking.default` 是用户级 `/thinking on|off` 的呈现
    /// 镜像（`auto` = 无持久用户值），`thinking.revision` 只在一次成功的
    /// `/thinking` 后前进；同值/无关快照不得清除手动折叠。不是 visibility 开关。
    pub const DISPLAY_CONFIG: &str = "display_config";
    /// Control-only kind (Phase 2): the resolved effective status-line
    /// item selection. Payload `{ version: 2, items: { id: bool } }`.
    pub const STATUS_CONFIG: &str = "status_config";
    /// Control-only kind (Phase 2): open the `/display` picker modal.
    /// Payload `{ catalog: { groups: [ { id, label, items: [ { id, label,
    /// locked } ] } ] }, current: { preset, items: { id: bool } },
    /// scopes: ['session','project','user'] }`.
    pub const DISPLAY_PICKER: &str = "display_picker";
    /// Control-only kind (Phase 2): open the `/statusline` picker modal.
    /// Payload `{ catalog: { groups: [...] }, current: { items: { id: bool } },
    /// scopes: [...] }`.
    pub const STATUS_PICKER: &str = "status_picker";
    /// Control-only kind: open the read-only `/usage` panel. Payload `{}` —
    /// the panel reads the live `status_snapshot` values (single source of
    /// truth); TS never sends a second statistics snapshot.
    pub const USAGE: &str = "usage";
    /// Open the rewind picker for `/rewind`, `/undo`, or idle Esc Esc.
    /// The payload is `{ sourceSessionId: string, projectionRevision: number,
    /// turns: [{ turn: number, boundary: number, label: string }] }`.
    /// Each row represents a turn with a valid `turn/end` in the Session Log,
    /// including aborted and failed turns. An active turn has no row.
    /// The boundary is the inclusive source sequence of that `turn/end`.
    /// Rust returns the selected boundary via `rewind-apply` for TypeScript
    /// to validate against the current session. The separate Timeline `f`
    /// shortcut uses `pply` and requires a successful turn.
    pub const REWIND_PICKER: &str = "rewind_picker";
    /// Control-only kind: open the `/jump` turn-navigation
    /// overlay. Payload `{ target?: number }` — the pre-highlighted turn from
    /// `/jump <N>` (absent = input state). The turn LIST is folded Rust-side
    /// from its own projection (`jump_turn_rows`); confirming is a local
    /// viewport/selection jump — no action leaves the TUI.
    pub const JUMP_PICKER: &str = "jump_picker";
    /// The plugin sends pins first, followed by the ordered session tree.
    /// Keep the current query and selection across revisions. Search results
    /// belong to a single revision. A missing draft flag means unknown.
    pub const RESUME_PICKER: &str = "resume_picker";
    /// Control-only kind (`/resume` 全文搜索): one query's search results.
    /// Payload `{ query, revision, items: [{ sessionId, snippet }], building?,
    /// error? }` — `items` only ANNOTATES rows the picker already holds
    /// (unknown ids are dropped: the row list stays the single authority on
    /// which sessions exist), `building: true` means the search is in flight
    /// (the FIRST search opens/builds the index, so it can take seconds → the
    /// picker renders a loading line instead of looking frozen), and `error`
    /// is a neutral one-liner already localized by TS (the local title/id
    /// filter keeps working; the host sends `items: []` in that case). A frame
    /// whose `query` or `revision` differs from the picker's current pair is
    /// STALE and is ignored completely (the host drops stale ones too — belt
    /// and braces).
    pub const RESUME_SEARCH_RESULTS: &str = "resume_search_results";
    /// Control-only kind (`/login` `/logout`): the login modal overlay's
    /// FULL-SNAPSHOT frame. One event carries the whole attempt; every state
    /// change re-pushes a complete frame and Rust only drops frames whose
    /// `revision` is `<=` the currently held one (never merges increments).
    /// Payload `{ revision: number,
    /// phase: 'listing'|'prompting'|'waiting_browser'|'completing'|'closed',
    /// title?, list?: { rows: [{ id, label, detail?, kind:
    /// 'flow'|'reference'|'account', status?: 'signed-in'|'signed-out'|
    /// 'configured'|'not-configured'|'configured-not-enabled'|'unknown' }],
    /// filter, focusIds?: string[], emptyHint? },
    /// prompt?: { kind: 'text'|'secret'|'select', message, placeholder?,
    /// options?: [{ id, label, description? }] },
    /// browser?: { message, url?, code?, expiresAt? },
    /// completing?: { message },
    /// settled?: { outcome: 'authorized'|'cancelled'|'failed', message,
    /// tone: 'success'|'neutral'|'error' } }`. Phase
    /// invariants: `list` is present only while `phase === 'listing'`,
    /// `prompt` only while `'prompting'`, and so on — Rust dispatches
    /// rendering on `phase` alone. Snapshots NEVER carry the secret
    /// plaintext or any suffix of it; the secret travels exactly once, from
    /// Rust to TS, inside the `login-answer` action's `value`. A frame
    /// whose `phase === 'closed'` (or that carries a `settled` section)
    /// closes the overlay; the result line itself arrives as a separate
    /// `command_result`.
    pub const LOGIN_ATTEMPT: &str = "login_attempt";
    /// `/settings` snapshot with ordered localized fields, per-scope values,
    /// and a revision. Refreshes preserve drafts and selection by field id.
    pub const CONFIG_SAVE_RESULT: &str = "config_save_result";
    pub const SETTINGS_PICKER: &str = "settings_picker";
    /// Host completed or rejected resume admission; releases the input latch.
    pub const RESUME_COMPLETE: &str = "resume_complete";
    /// Unit 5B: an optimistic Fullscreen viewport painted from a verified
    /// on-disk checkpoint, while the real `agents.resume()` + full history
    /// hydration runs in the background. Payload `{ sessionId, generation,
    /// fromSeq, throughSeq, events }`. Control-only: it never touches the
    /// durable seq chain and never advances `lastSeenSeq`. A later
    /// `session_reset` for the same window replaces it wholesale with the real
    /// replay, so the preview is a transient paint, never a second message
    /// authority. A frame set that fails any field/window check is dropped
    /// whole; {@link SESSION_PREVIEW_CLEAR} is the only rollback signal.
    pub const SESSION_PREVIEW: &str = "session_preview";
    /// Unit 5B: the addressed rollback of one optimistic viewport preview.
    /// Payload `{ sessionId, generation }`, no frames. Control-only and
    /// addressed: it clears the mounted preview only when both fields match.
    pub const SESSION_PREVIEW_CLEAR: &str = "session_preview_clear";
    /// Control-only kind (freeze-input:
    /// 「Rust 收到 blocking control，所有新 prompt/image/model-apply/Shell/
    /// branch action fail closed」— the blocking control this const completes).
    /// Payload `{ requestId: string, reason: 'fork' | 'switch' }`. While held,
    /// the Rust composer stays EDITABLE but submit-class Enter keeps the draft
    /// (no clear, no action) and re-arms the localized "switching" hint.
    /// Release contract: only the matching `input_unlock`, or a natural
    /// self-heal control (`session_reset` / `chat_start` / `resume_complete`
    /// — see the TimelineModel lock field for why those are deadlock-free).
    pub const INPUT_LOCK: &str = "input_lock";
    /// Control-only kind: releases the input lock.
    /// Payload `{ requestId: string }`. Request-ID discipline: a host lock
    /// (opened with a requestId) is released ONLY by the id that opened it;
    /// an unowned LOCAL latch (Rust armed it at a fork/rewind action emit
    /// before any host lock arrived) is released by any unlock — the host is
    /// telling us no transition will happen (admission rejection path).
    pub const INPUT_UNLOCK: &str = "input_unlock";
    /// Control-only kind: builder for an editable composer draft. Two
    /// producers share it:
    /// the lock-handshake residual race queues `{ text }`;
    /// a failed `agent/pre-step` Session Log read queues the
    ///   claimed user batch as `{ text, chips?, recovery: true, sessionId }`.
    /// The recovery variant carries the exact chips (display order/media
    /// type/name/base64) and the source session; it is applied only when that
    /// session is current, never overwrites a newer draft, and is not
    /// discarded while it waits. The legacy variant keeps the image-rejection
    /// "newer input wins, old copy discarded" semantics.
    pub const DRAFT_RESTORE: &str = "draft_restore";
    /// Submission-ID-paired text handoff receipt. Acceptance is accepted,
    /// not-accepted, or unknown; no receipt ever triggers automatic resending.
    pub const SUBMISSION_RECEIPT: &str = "submission-receipt";
    /// Control-only kind (Phase 2): current status-line values from the
    /// runtime snapshot lane. Payload `{ revision: number, asOfSeq: number,
    /// values: { workdir?, gitBranch?, .. } }` —— 缺失字段 = 数据不可用，
    /// 状态行直接隐藏该项；旧 revision 不覆盖新。
    pub const STATUS_SNAPSHOT: &str = "status_snapshot";
    /// Control-only kind (never a durable log entry): the JS side finished
    /// the startup picker selection and the chat phase begins. The initial
    /// session events ride the SAME pushEvents batch right after it (ingress
    /// drains control first, then the durable events — one loop iteration).
    pub const CHAT_START: &str = "chat_start";
    /// Control-only kind (never a durable log entry): the active session
    /// binding was rebound in-process (fork/rewind transition). Rust clears
    /// ALL session-derived state (presentation nodes, live viewport, tools,
    /// approval/question cards, shell handshake, pending commits, pickers,
    /// status snapshot, applied-seq watermark) but PRESERVES process/UI
    /// preferences (screen mode, display/statusline config, visibility, command
    /// registry, multiline, image limits). Input history is rebuilt by replay.
    /// The new session's initial events arrive in the SAME pushEvents batch
    /// after this control (ingress drains control first, then the durable
    /// events).
    ///
    /// Payload: `{ sessionId: string, generation?: number, sessionSwitch?: true,
    /// draftPrefill?: string }` — presentation identity only.
    pub const SESSION_RESET: &str = "session_reset";
    /// Control-only kind (never a durable log entry): an Ask-User-Question is
    /// pending (the `ctx.userQuestions` provider bridge). Payload:
    /// `{ requestId, questions: [{ id, question, detail?, header?,
    /// multiSelect?, options?: [{ label, description? }] }] }`; the answer
    /// returns via the `question-answer` action.
    pub const QUESTION: &str = "question";
    pub const PLAN_REVIEW_SETTLED: &str = "plan_review_settled";
    /// Durable retry projection: `llm/retry` — the DSH runtime
    /// scheduled a provider retry; the TUI only projects the state.
    pub const LLM_RETRY: &str = "llm_retry";
    pub const LLM_RETRY_STARTED: &str = "llm_retry_started";
    /// Control-only kind (never a durable log entry): the current
    /// `ctx.commands` registry view. Payload:
    /// `{ version, commands: [{ name, description, input?: { hint } }] }`.
    pub const COMMANDS: &str = "commands";
    /// Control-only kind: the current-Agent user-invocable skill
    /// catalog. Payload `{ version, skills: [{ name, description }] }` —
    /// presentation rows only. Skill invocation/loading stays in the host's
    /// native `ctx.skills` + `agent/pre-step` path; Rust never registers or
    /// submits skills as commands.
    pub const SKILLS: &str = "skills";
    /// Control-only kind: an unknown-command hint (`command-submit` parsed as
    /// a command but the registry did not resolve it). Payload `{ text }`.
    pub const COMMAND_RESULT: &str = "command_result";
    /// non-durable queue snapshot/open request.
    pub const SUBMISSION_QUEUE: &str = "submission_queue";
    pub const SUBMISSION_QUEUE_OPEN: &str = "submission_queue_open";
    /// Control-only kind: open the single `/team` workbench. Payload `{}`. The
    /// TS side registers `/team` into the official `ctx.commands` registry
    /// and pushes this control event from its handler; Rust opens the
    /// Team panel in both screen modes. The retired Tasks dock no longer has
    /// an open event of its own (stage 3).
    pub const TASKS_PANE_OPEN: &str = "tasks_pane_open";
    /// （Grok queue_edit.rs:276-314 锚点）：TS 已解析出待编
    /// 辑队列条目的全文，请求 Rust 回装 composer 进入编辑态。控制事件（永不
    /// 入 Session Log fold）；payload `{ id, text }`。
    pub const QUEUE_EDIT_LOAD: &str = "queue_edit_load";
    /// TS answered one `queue-edit-sync` attempt with the
    /// authoritative outcome. Control-only; payload `{ id, status }` where
    /// `status` is `gone` when the row can no longer be written. Rust marks the
    /// edit's last write as failed and shows an honest warning instead of
    /// claiming success.
    pub const QUEUE_EDIT_SYNC_RESULT: &str = "queue_edit_sync_result";
    /// the full text of a large queued message is
    /// fetched only when the user opens the viewer. Control-only; payload
    /// `{ id, text }`; never enters the durable fold.
    pub const QUEUE_VIEW_LOAD: &str = "queue_view_load";
    pub const DIFF_PICKER: &str = "diff_picker";
    pub const DIFF_PREVIEW: &str = "diff_preview";
    /// cancellable `@` completion results guarded by revision.
    pub const FILE_REFERENCE_RESULTS: &str = "file_reference_results";
    /// request/result for exact-text host clipboard delivery.
    pub const COPY_REQUEST: &str = "copy_request";
    pub const TERMINAL_COPY: &str = "terminal_copy";
    pub const COMPOSER_QUOTE_RESULT: &str = "composer_quote_result";
    pub const COPY_RESULT: &str = "copy_result";
    /// Control-only renderer switch, payload `{ mode: "fullscreen" | "minimal" }`.
    /// It never changes Session Log state and applies to the current TUI session only.
    pub const SCREEN_MODE: &str = "screen_mode";
    /// Control-only kind (rework): bare `/timeline` request. The command
    /// carries no preference value and no mode: Rust owns the guard against
    /// its ACTUAL current `screen_mode` and, only in Fullscreen, flips the
    /// presentation mirror and asks the host to persist the one `showTimeline`
    /// setting. Minimal emits a transient hint and writes nothing.
    pub const TIMELINE_TOGGLE: &str = "timeline_toggle";
    /// Control-only kind (rework): settlement/readback of a
    /// `timeline-toggle` action. Payload `{ outcome: 'saved' | 'overridden' |
    /// 'failed' | 'unavailable', enabled: boolean }` — `enabled` is the host's
    /// EFFECTIVE readback after the write attempt, never a second preference.
    /// Rust mirrors it so a failed write or a higher-layer override cannot
    /// leave an optimistic rail state; `command_result` carries the visible
    /// honest text for non-saved outcomes.
    pub const TIMELINE_RESULT: &str = "timeline_result";
    pub const EXPAND: &str = "expand";
    /// `/transcript` 全量转写逃逸面（Minimal）。Payload `{}` ——
    /// Rust 从自身 presentation 投影折出全量转写（print-once 有界分块落原生
    /// scrollback，Grok `/transcript` 的 $PAGER 形态以「直接打印 + 回滚提示」
    /// 等价实现，偏差记录在案）。
    pub const TRANSCRIPT_REQUEST: &str = "transcript_request";
    pub const MCP_OPEN: &str = "mcp_open";
    pub const MCP_SNAPSHOT: &str = "mcp_snapshot";
    /// Open the host and terminal diagnostics sheet.
    pub const DOCTOR: &str = "doctor";
    /// Control-only kind carrying a Session Log-derived presentation suffix
    /// after ingress reports a seq gap or overflow.
    pub const RESYNC: &str = "resync";
    /// Control-only kind (reworked): the `/model` picker.
    /// `stage` selects the panel: `'flat'` → `{ models: [{ provider, id,
    /// name, description? }] }` (the single flat fuzzy list — every catalog
    /// entry across providers, provider kept as row metadata); `'reasoning'`
    /// → `{ provider, model, efforts: [{ id, name, description? }],
    /// defaultEffort? }` (the effort sub-stage chained from the flat list or
    /// `/effort`). `revision` guards stale confirmations; `current` is
    /// `{ provider?, model?, reasoningEffort? }` and is the composer-gate
    /// baseline.
    pub const MODEL_PICKER: &str = "model_picker";
    /// Control-only kind: the current exact-route capability for the
    /// composer gate + status. Payload `{ provider: string, model: string,
    /// reasoningEffort?: string, capability: 'supported'|'unsupported'|'unknown',
    /// revision: number }`.
    pub const MODEL_DETAIL: &str = "model_detail";
    /// Control-only kind: the `/permission` decoration picker. Payload
    /// `{ revision: number, options: [{ value: string, name: string,
    /// description?, sandbox?, approval? }], currentValue: string,
    /// defaultPreset?: string }`; a dangerous confirm emits the
    /// `permission-confirm` action (武装 token 送 TS 复验)，
    /// non-danger rows still use `command-submit` with
    /// `line: "/permission <preset>"`.
    pub const PERMISSION_PICKER: &str = "permission_picker";
    pub const AGENT_PRESET: &str = "agent_preset";
    pub const AGENT_PRESET_PICKER: &str = "agent_preset_picker";
    pub const AGENT_PRESET_DEFAULT: &str = "agent_preset_default";
    pub const AGENT_PRESET_OPEN_FAILED: &str = "agent_preset_open_failed";
    pub const AGENT_PRESET_RESULT: &str = "agent_preset_result";
    /// Control-only kind : the permission preset RING —
    /// the same payload shape as `permission_picker`, pushed WITHOUT opening
    /// the overlay. The Rust composer builds the Shift+Tab cycle ring from it
    /// (runtime `pp.names`; skip `custom`; danger presets are guarded). The
    /// cycle itself still applies via the official `command-submit
    /// /permission <preset>` channel — no second permission system.
    pub const PERMISSION_PRESETS: &str = "permission_presets";
    /// Control-only kind: an image submission was accepted by the DSH
    /// admission seam. Payload `{ submissionId: string }`.
    pub const IMAGE_SUBMIT_ACCEPTED: &str = "image-submit-accepted";
    /// Control-only kind: an image submission was rejected by the DSH
    /// admission seam. Payload `{ submissionId: string, reason: string }`.
    pub const IMAGE_SUBMIT_REJECTED: &str = "image-submit-rejected";
    /// Control-only kind: a shell submission was queued by the DSH
    /// SubmitLane. Payload `{ submissionId: string }`.
    pub const SHELL_SUBMIT_QUEUED: &str = "shell-submit-queued";
    /// Control-only kind: a shell submission was accepted (the lane task
    /// passed the idle barrier and is about to call ToolRuntime.execute).
    /// Payload `{ submissionId: string }`.
    pub const SHELL_SUBMIT_ACCEPTED: &str = "shell-submit-accepted";
    /// Control-only kind: a shell submission was rejected (denied,
    /// dropped, or pre-execution failure). Payload `{ submissionId: string,
    /// reason: string }`.
    pub const SHELL_SUBMIT_REJECTED: &str = "shell-submit-rejected";

    pub const USER_TERMINAL_SNAPSHOT: &str = "user_terminal_snapshot";
    pub const USER_TERMINAL_OUTPUT: &str = "user_terminal_output";
    pub const USER_TERMINAL_STATE: &str = "user_terminal_state";
    /// durable current Todo whole-list projection.
    pub const TODO_WRITE: &str = "todo_write";
    /// Stage 4: `/todo` opens the Todo surface (Fullscreen ModalSheet, Minimal
    /// inline pinned block). Presentation-only: the data still arrives through
    /// the durable `todo/write` projection.
    pub const TODO_OPEN: &str = "todo_open";
    /// process-live jobs/subagents snapshot. This never advances the
    /// durable Session Log watermark.
    pub const WORK_SURFACE_SNAPSHOT: &str = "work_surface_snapshot";
    /// child transcript projection, already folded by the TS presenter.
    /// The initial cut of a read-only child transcript.
    pub const SUBAGENT_TRANSCRIPT: &str = "subagent_transcript";
    /// live append to the open child transcript: the TS bridge projects
    /// newly durable child Session events (and reports the catalog activity)
    /// while the transcript stays open. Same session/generation/revision fence
    /// as the initial cut; the Rust model appends in place so the reading
    /// position is not reset.
    pub const SUBAGENT_TRANSCRIPT_UPDATE: &str = "subagent_transcript_update";
    /// visible error from a non-durable work-surface bridge operation.
    pub const WORK_SURFACE_ERROR: &str = "work_surface_error";
    /// (job-output notifications): one throttled batch of
    /// background-job output read non-consumingly via `JobRegistry.readAt`.
    /// Control-only by contract — never a durable event, never a
    /// `tool/result`, never a Session Log write (只读通知档). Payload is
    /// parsed by `work_surfaces::parse_job_output`.
    pub const JOB_OUTPUT: &str = "job_output";
    pub const JOB_DETAIL_OUTPUT: &str = "job_detail_output";
    /// durable job registration (`JobRegisteredData` verbatim). Establishes
    /// the execution relation `(owner session, exact callId) ↔ jobId`; parsed
    /// by `work_surfaces::parse_job_fact` and folded by the shared execution
    /// model. Never rendered as a generic row.
    pub const JOB_REGISTERED: &str = "job_registered";
    /// durable job settlement (`JobSettledData` verbatim: registration
    /// facts plus `finishedAt`/`status`/`cause`/`producerReported`/`detail?`).
    /// Updates the same primary execution node in place — a completed job is
    /// NOT exit 0 and never certifies command success.
    pub const JOB_SETTLED: &str = "job_settled";
}

/// TS-owned source/purpose classification of one presentation event.
///
/// The meaning is computed once in TypeScript from public structured facts
/// (`message.source.kind`/`form` or the dedicated event type). Rust never
/// derives a class from text, event-name prefixes or host vocabulary: it only
/// renders the given label/body and applies the `/display` item named here.
///
/// Additive wire field: old producers omit it (old node semantics remain), and
/// old consumers ignore the unknown key.
#[napi(object)]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DisplayHint {
    /// `/display` item id owning this node's visibility. Omitted for `node:false`.
    #[serde(default)]
    pub item: Option<String>,
    /// Source/purpose label (TS owns the wording).
    #[serde(default)]
    pub label: Option<String>,
    /// Readable body/summary. Rust falls back to readable payload text.
    #[serde(default)]
    pub body: Option<String>,
    /// Complete original data when the projection replaced/flattened it.
    #[serde(default)]
    pub raw: Option<JsonValue>,
    /// `false` = state update only (session title), no timeline node.
    #[serde(default)]
    pub node: Option<bool>,
    /// Title-state value for `node:false`.
    #[serde(default)]
    pub title: Option<String>,
}

/// One presentation event pushed from TS → Rust (`pushEvents`).
///
/// - `seq` — per-session monotonically increasing sequence (durable-gap detection).
///   The JS resync-requested control event uses the non-durable `u32::MAX`
///   sentinel; `control` is classified before seq tracking, so it never enters
///   the durable chain.
/// - `kind` — one of [`kind`] (unknown kinds are legal, never silently dropped);
/// - `payload` — lossless JSON, shapes documented above;
/// - `control` — control messages (approval decisions / cancel / user interrupt)
///   are prioritized ahead of all normal traffic and never starved.
///
/// Serde renames to the host's camelCase wire keys (`surfaceOp`,
/// `sourceEventSeqs`). The host emits camelCase JS objects, and this struct is
/// also parsed BACK from host JSON on the resync-snapshot path
/// (`serde_json::from_value::<PresentationEvent>` in `run_tui`): without the
/// rename, plain serde would ignore the camelCase envelope keys as unknown and
/// `#[serde(default)]` would silently produce `None` — exactly on the
/// overflow/seq-gap recovery path. The napi object codegen is independent of
/// serde (it derives its own camelCase js_name from the Rust ident), so the
/// `pushEvents` binding path is unaffected by this attribute.
#[napi(object)]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PresentationEvent {
    pub seq: u32,
    pub kind: String,
    pub payload: JsonValue,
    /// DSH envelope `surfaceOp` forwarded verbatim for surface kinds:
    /// `"append"` or `{ "op": "replace", "startSeq": n, "endSeq": n }`
    /// (compaction; 0.1.5 renamed the range keys from `start`/`end`).
    #[serde(default)]
    pub surface_op: Option<JsonValue>,
    #[serde(default)]
    pub control: Option<bool>,
    /// DSH envelope `time` (Unix epoch ms; timeline). `f64` — napi has no
    /// u64 value conversion and epoch-ms fits exactly in a double (the same
    /// precedent as `PickerSession.created_at`). Absent on older logs.
    #[serde(default)]
    pub time: Option<f64>,
    /// DSH envelope `sourceEventSeqs` (surface events only; compaction
    /// shadow projection). The set of source-seq node ids that a replace
    /// shadows. Absent when not present in the envelope; absent or empty →
    /// the fold must NOT guess a range ("宁缺毋错").
    #[serde(default)]
    pub source_event_seqs: Option<Vec<u32>>,
    /// DSH 0.1.5: the live assistant text projection is published as a
    /// process-local bus frame (`agent/assistant-stream`), NOT as a session-log
    /// chunk event. The plugin forwards each frame as an `assistant_chunk`
    /// projection with `transient: true`: it must NOT advance the durable seq
    /// chain and cannot create a durable gap — chunks are no longer part of the
    /// log, so `seq` is only a render-ordering hint (the plugin sends the
    /// current durable watermark). Absent/false = a durable event that owns its
    /// seq (including the durable `assistant/attempt` fold).
    #[serde(default)]
    pub transient: Option<bool>,
    /// 会话呈现地址（`sessionId`，camelCase）—— 事件所属会话
    /// 的 id。与 `chat_start` / `session_reset` payload 既有 `sessionId` 同名
    /// 同值（单一事实）；同那些 payload 字段一样只是呈现地址，
    /// 不是 Cordis Context 或 DSH 服务对象。Ingress（bridge.rs）据此分拣：
    /// 携带非当前会话址的 durable/delta 不入当前投影（丢弃 + 诊断计数）；
    /// 缺省 = 旧发射面/降级路径，按当前活动会话处理（增量字段 —— 旧 Rust
    /// 忽略未知键有先例，旧 TS 不发本键也兼容）。
    #[serde(default)]
    pub session_id: Option<String>,
    /// TS-owned source/purpose classification (see [`DisplayHint`]).
    /// Absent on old DTOs and on nodes whose existing kind carries the meaning.
    #[serde(default)]
    pub display: Option<DisplayHint>,
}

impl PresentationEvent {
    pub fn new(seq: u32, kind: impl Into<String>, payload: JsonValue) -> Self {
        Self {
            seq,
            kind: kind.into(),
            payload,
            surface_op: None,
            control: None,
            time: None,
            source_event_seqs: None,
            transient: None,
            session_id: None,
            display: None,
        }
    }

    pub fn with_control(mut self, control: bool) -> Self {
        self.control = Some(control);
        self
    }

    /// Attach the session presentation address (test/helper constructor).
    pub fn with_session_address(mut self, session_id: &str) -> Self {
        self.session_id = Some(session_id.to_string());
        self
    }

    /// DSH 0.1.5: mark a process-live assistant projection (no durable seq).
    pub fn with_transient(mut self, transient: bool) -> Self {
        self.transient = Some(transient);
        self
    }

    pub fn is_control(&self) -> bool {
        self.control.unwrap_or(false)
            || matches!(
                self.kind.as_str(),
                kind::USER_TERMINAL_SNAPSHOT
                    | kind::USER_TERMINAL_OUTPUT
                    | kind::USER_TERMINAL_STATE
            )
    }

    /// True for a process-live projection with no durable session-log seq
    /// (DSH 0.1.5 `agent/assistant-stream` frames forwarded by the plugin).
    pub fn is_transient(&self) -> bool {
        self.transient.unwrap_or(false)
    }

    /// True when this surface event is a compaction rewrite
    /// (`surfaceOp: { op: 'replace',.. }`).
    ///
    /// Deliberately keyed on `op` alone, NOT on the presence of the
    /// `startSeq`/`endSeq` range: Rust never consumes that range — the shadowed
    /// old version is marked from `sourceEventSeqs`, which rides the same
    /// envelope — so requiring the numeric keys here would validate data this
    /// side does not read, and would silently drop the marker if a future host
    /// renamed them while keeping `sourceEventSeqs`. Range validation belongs to
    /// the producer (`envelopeSurfaceOp` in the plugin drops a replace op whose
    /// 0.1.5 range keys are not both numbers).
    pub fn is_surface_replace(&self) -> bool {
        self.surface_op
            .as_ref()
            .and_then(|v| v.as_object())
            .and_then(|o| o.get("op"))
            .and_then(|op| op.as_str())
            == Some("replace")
    }
}

/// The drawer that owns an action, including actions emitted after a picker closes.
#[napi(object)]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SideWindow {
    pub parent: String,
    pub generation: i64,
    pub child: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opening: Option<String>,
}

#[napi(string_enum)]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Pane {
    #[napi(value = "main")]
    Main,
    #[napi(value = "side")]
    Side,
    #[napi(value = "member")]
    Member,
}

#[napi(object)]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ActionOrigin {
    pub session_id: String,
    pub instance: String,
    pub generation: i64,
    pub pane: Pane,
}

/// Filtered session IDs before title/content matching or viewport clipping.
#[napi(object)]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ResumeSearchScope {
    pub query_revision: u32,
    pub scope_revision: u32,
    pub source_frame_revision: u32,
    pub include_session_ids: Vec<String>,
    pub waiting_for_scope: bool,
}

pub(crate) const INITIAL_ATTEMPT: u32 = 1;

/// All composers, including menu shortcuts, share one process-local sequence.
/// Image counters and wall clock fragments can repeat across windows.
pub(crate) fn next_submission_id(kind: &str) -> String {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let seq = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("{kind}-{}-{seq}", std::process::id())
}

/// Action flowing Rust → JS (`onAction` callback). Type strings are stable:
/// `submit`, `cancel`, `quit`, `resize`, `pick`.
#[napi(object)]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TuiAction {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<ActionOrigin>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attempt: Option<u32>,
    #[serde(rename = "type")]
    pub r#type: String,
    /// `submit` — the text the user submitted from the textarea.
    pub text: Option<String>,
    /// `resize` — new terminal size.
    pub cols: Option<u32>,
    pub rows: Option<u32>,
    /// `pick` — the startup-picker selection: `sessionId` present = resume,
    /// absent = create a new session. `resume-apply` / `resume-archive` — the
    /// `/resume` overlay's target, always present and non-empty (the
    /// retired new-session row no longer reaches either action).
    /// `#[serde(rename)]` 与 napi 的 JS camelCase（生成 .d.ts 的 `sessionId`）
    /// 对齐，序列化检查与 JS 边界同名。
    #[serde(rename = "sessionId")]
    pub session_id: Option<String>,
    /// `job-kill` — the process-live DSH job id.
    #[serde(rename = "jobId")]
    pub job_id: Option<String>,
    /// `subagent-*` — the child session id from the current descendant catalog.
    #[serde(rename = "childSessionId")]
    pub child_session_id: Option<String>,
    /// `approve`/`deny` — the user answered the pending approval node; the
    /// key echoes the node's `callId` (fallback `toolName`).
    pub approval_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub view: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(rename = "requestId")]
    pub request_id: Option<String>,
    /// `question-answer` — one answer item per question (`id` + selected labels).
    pub answers: Option<Vec<QuestionAnswerItem>>,
    /// `command-submit` — the typed slash line to execute via the registry.
    pub line: Option<String>,
    /// `resync` — first missing session-log sequence to rebuild from.
    #[serde(rename = "fromSeq")]
    pub from_seq: Option<u32>,
    /// Preset id for permission and agent-preset actions.
    pub preset: Option<String>,
    /// Reserved field in the native action shape.
    pub items: Option<HashMap<String, bool>>,
    /// Action-specific scope. `config-save` identifies the configuration panel.
    /// `submit` uses `queue` or `steer` to identify the submission intent.
    pub scope: Option<String>,
    /// Inclusive source sequence of a `turn/end` for `pply` and
    /// `rewind-apply`. `Some(n)` includes the event at sequence `n`.
    /// For `pply`, `None` uses the latest `turn/end`, as `/fork` does.
    /// A rewind selection always supplies a boundary. The picker includes
    /// aborted and failed turns as well as successful ones.
    /// Only Timeline `f` restricts selection to successful turns.
    pub boundary: Option<u32>,
    /// Encoded images accompanying a composer submission.
    pub images: Option<Vec<SubmitImage>>,
    /// File candidates selected in the composer. The host verifies and reads them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<Vec<SelectedFile>>,
    /// `submit` — the image-submission handshake id echoed back from the
    /// DSH admission seam (see `IMAGE_SUBMIT_ACCEPTED` / `IMAGE_SUBMIT_REJECTED`
    /// payloads). Present only on image-submission acks; absent otherwise.
    pub submission_id: Option<String>,
    /// `shell-execute` — the `!`-stripped raw command text. Present only
    /// on `shell-execute` actions; absent on all other action types.
    pub command: Option<String>,
    /// `shell-execute` — explicit trailing `&` background request.
    pub background: Option<bool>,
    /// `model-pick-model` / `model-apply` — the provider id
    /// of the exact route: the flat-list row's provider for
    /// `model-pick-model`, or the applied route's provider for
    /// `model-apply`.
    pub provider: Option<String>,
    /// `model-pick-model` / `model-apply` — the model id the
    /// user picked in the flat list, or the exact-route model applied to the
    /// composer.
    pub model: Option<String>,
    /// `model-apply` — the reasoning effort applied to the composer for
    /// the exact route (may be `None` when the route has no reasoning effort).
    pub reasoning_effort: Option<String>,
    /// `resume-search` (`/resume` 全文搜索) — the query the user currently
    /// holds in the picker's search row (empty string = the query was just
    /// cleared, which tells the host to drop the result set). Emitted on
    /// **every** query change; the host aborts the previous call and drops
    /// stale results, so live search is safe.
    pub query: Option<String>,
    #[serde(rename = "searchScope", skip_serializing_if = "Option::is_none")]
    pub search_scope: Option<ResumeSearchScope>,
    /// `model-apply` — echoes the `model_picker` `revision` the user was
    /// looking at; the host drops the apply if the current picker revision
    /// differs. `resume-search` — echoes the `resume_picker` payload
    /// revision the picker currently holds (host drops stale revisions).
    pub revision: Option<u32>,
    /// `pply` / `rewind-apply` (外部) — 构造点
    /// 盖上的 surface generation（模型从 `session_reset` 载荷学到的最后一个
    /// generation；从未收到时为 `None`）。TS admission（`admitForkBoundary`
    /// `admitBranchIdentity`）按合同「确认 action 必须重新验证 exact
    /// active session、generation」对该章做 fail-closed 比对 —— 旧 generation
    /// 的确认 action（transition 窗口内缓冲/未来回归导致的漏清 picker）被
    /// 可见拒绝，不依赖宿主创建分支时兜底。
    #[serde(rename = "generation")]
    pub generation: Option<i64>,
    /// `pply` / `rewind-apply` — the durable Session Log sequence at
    /// which Rust constructed the branch action. This is the authoritative
    /// projection cut checked by TS admission; it is intentionally distinct
    /// from picker/settings/search revisions.
    #[serde(rename = "projectionRevision")]
    pub projection_revision: Option<u32>,
    #[serde(
        rename = "sideWindow",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub side_window: Option<SideWindow>,
    /// `config-save` — changed fields grouped by their storage scope.
    /// Each field carries its desired value, storage baseline, and draft version.
    pub values: Option<HashMap<String, JsonValue>>,
    /// `permission-confirm`— 武装
    /// 时刻确认面所知的环可见 current selection。TS 终门现读
    /// `current(session)` 与之严格比对：事件外漂移（无 `catalog-changed`
    /// → 代际不动的窗口）同样 fail-closed。`None` = 武装时环无 current
    ///（TS 一律拒绝）。
    #[serde(rename = "armedCurrent")]
    pub armed_current: Option<String>,
    /// `login-select`（`/login`）— listing 行确认所指向的行身份。行 id
    /// 由 TS 的行身份模型折出并跨帧稳定，Rust 原样回传、从不解释（
    /// §16.2：presentation 行只是回传）。
    #[serde(rename = "rowId")]
    pub row_id: Option<String>,
    /// `login-answer`（`/login`）— prompting 输入的唯一上行通道，
    /// `value` 是输入缓冲的**明文**（secret 也走这里：TS 用完即弃，绝不进
    /// 日志/事件/`command_result`）。select 相位回 option id；这是全部四
    /// 个 login 动作里唯一允许携带凭据明文的字段。
    pub value: Option<String>,
    /// `resume-close`— 本次打开寿命的 token：`resume_picker`
    /// 载荷 `snapshotId` 原样回传，TS 据此只终止**该次**打开（异 snapshot 的
    /// close 被忽略）。其它 picker 动作同样原样回传此 token 与 revision。
    #[serde(rename = "snapshotId")]
    pub snapshot_id: Option<u32>,
    #[serde(rename = "terminalId", skip_serializing_if = "Option::is_none")]
    pub terminal_id: Option<String>,
    #[serde(rename = "attachmentId", skip_serializing_if = "Option::is_none")]
    pub attachment_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<String>,
}

/// One clipboard/path image attached to a `submit` action. `data` is
/// the canonical base64 of the ENCODED image bytes (PNG/JPEG/WebP/GIF as read
/// from the clipboard or a pasted file path); `name` is present only for
/// sources that carry a filename — clipboard rasters have none.
#[napi(object)]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SubmitImage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<u32>,
    /// Declared media type (`image/png` | `image/jpeg` | `image/webp` |
    /// `image/gif`; the composer preflight admits exactly the deployment
    /// media types it can header-probe).
    pub media_type: String,
    /// Canonical base64 of the encoded image bytes.
    pub data: String,
    /// Optional display name (never interpreted as a path — DSH contract).
    pub name: Option<String>,
    /// Composer chip display number at submit time (`[Image #N]`). Recovery
    /// must not re-derive it from the message text: that text may itself
    /// contain a literal `[Image #N]`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_number: Option<u32>,
    /// Zero-based occurrence of this chip's exact placeholder in the outgoing
    /// text. Two images can never share a display number, but literal text can
    /// contain the same token, so the occurrence is the position identity.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token_ordinal: Option<u32>,
}

#[napi(object)]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SelectedFile {
    pub path: String,
    pub order: u32,
}

/// One answered question inside the `question-answer` action.
#[napi(object)]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct QuestionAnswerItem {
    pub id: String,
    pub selected: Vec<String>,
    /// Free-text answer for an option-less question (host
    /// `AskUserQuestionAnswerItem.custom`). Option-bearing questions leave it
    /// absent: their answer is the selected labels and nothing else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom: Option<String>,
}

impl TuiAction {
    /// Native UI failure, delivered only after run_tui releases the terminal.
    pub fn fatal(error: &std::io::Error) -> Self {
        let mut action = Self::submit(error.to_string());
        action.r#type = "fatal".into();
        action.values = Some(HashMap::from([
            ("stage".into(), serde_json::json!("run_tui")),
            (
                "kind".into(),
                serde_json::json!(format!("{:?}", error.kind())),
            ),
        ]));
        action
    }

    pub fn submit(text: impl Into<String>) -> Self {
        Self {
            r#type: "submit".into(),
            text: Some(text.into()),
            cols: None,
            rows: None,
            session_id: None,
            job_id: None,
            child_session_id: None,
            approval_key: None,
            request_id: None,
            answers: None,
            line: None,
            from_seq: None,
            preset: None,
            items: None,
            scope: None,
            boundary: None,
            images: None,
            files: None,
            submission_id: None,
            command: None,
            background: None,
            provider: None,
            model: None,
            reasoning_effort: None,
            query: None,
            search_scope: None,
            revision: None,
            generation: None,
            projection_revision: None,
            origin: None,
            attempt: None,
            side_window: None,
            values: None,
            armed_current: None,
            row_id: None,
            value: None,
            snapshot_id: None,
            terminal_id: None,
            attachment_id: None,
            data: None,
            view: None,
            status: None,
            reason: None,
        }
    }

    pub fn submit_with_scope(text: impl Into<String>, scope: impl Into<String>) -> Self {
        let mut action = Self::submit(text);
        action.scope = Some(scope.into());
        action
    }

    pub fn queue_cancel(submission_id: impl Into<String>) -> Self {
        let mut action = Self::cancel();
        action.r#type = "queue-cancel".into();
        action.submission_id = Some(submission_id.into());
        action
    }

    pub fn queue_steer(submission_id: impl Into<String>) -> Self {
        let mut action = Self::cancel();
        action.r#type = "queue-steer".into();
        action.submission_id = Some(submission_id.into());
        action
    }

    /// Request one wake of the stamped Agent without mutating its Inbox.
    pub fn queue_resume_unclaimed() -> Self {
        let mut action = Self::cancel();
        action.r#type = "queue-resume-unclaimed".into();
        action
    }

    /// Stage 4：clear only unclaimed rows (staged drafts + Inbox next-turn).
    pub fn queue_clear_unclaimed() -> Self {
        let mut action = Self::cancel();
        action.r#type = "queue-clear-unclaimed".into();
        action
    }

    /// `[edit]` 行级编辑 —— 请求 TS 解析该条全文并回装
    /// composer（TS 回推 `queue_edit_load` 控制事件；Grok
    /// `QueueEvent::EditSelected` 同语义，queue_pane.rs:363-364）。
    pub fn queue_edit(submission_id: impl Into<String>) -> Self {
        let mut action = Self::cancel();
        action.r#type = "queue-edit".into();
        action.submission_id = Some(submission_id.into());
        action
    }

    /// queue live edit：把 composer 当前文本写回同一条真实队列
    /// 行（staged lane 草稿原位更新 / Inbox `next-turn` 同 id `replace`）。
    /// 编辑期间每次变化发送；不新建第二队列、不改变队列位置。空文本由
    /// Rust 侧跳过，不会写进队列。`seq` 是该编辑内单调递增的写回序号，host
    /// 在 `queue_edit_sync_result` 中原样回传，供 Rust 丢弃迟到的旧结果。
    pub fn queue_edit_sync(
        submission_id: impl Into<String>,
        text: impl Into<String>,
        seq: u32,
    ) -> Self {
        let mut action = Self::cancel();
        action.r#type = "queue-edit-sync".into();
        action.submission_id = Some(submission_id.into());
        action.text = Some(text.into());
        action.revision = Some(seq);
        action
    }

    /// Final live-edit write when the user finishes with Esc/Enter. The host
    /// deduplicates identical text, then answers success/failure from the real
    /// `Inbox.replace`/lane result; only this final write is toasted. Carrying
    /// it as a scope keeps the action shape stable and makes the receipt honest
    /// (Rust never assumes the last per-keystroke write succeeded).
    pub fn queue_edit_sync_final(
        submission_id: impl Into<String>,
        text: impl Into<String>,
        seq: u32,
    ) -> Self {
        let mut action = Self::queue_edit_sync(submission_id, text, seq);
        action.scope = Some("final".into());
        action
    }

    /// `[Send now]` —— TS 侧提升该条立即派发（官方 seam
    /// 组合：remove + steer 运行中 / remove + followup 空闲）。
    pub fn queue_send_now(submission_id: impl Into<String>) -> Self {
        let mut action = Self::cancel();
        action.r#type = "queue-send-now".into();
        action.submission_id = Some(submission_id.into());
        action
    }

    /// request the full text for a large queued row that
    /// was intentionally left out of the snapshot. TS answers with
    /// `queue_view_load`; the read-only viewer stays presentation-only.
    pub fn queue_view(submission_id: impl Into<String>) -> Self {
        let mut action = Self::cancel();
        action.r#type = "queue-view".into();
        action.submission_id = Some(submission_id.into());
        action
    }

    pub fn orca_file(mode: &str, path: String, staged: Option<bool>) -> Self {
        let mut action = Self::submit_with_scope(path, mode);
        action.r#type = "orca-file".into();
        let mut values = HashMap::from([("focus".into(), true.into())]);
        if let Some(staged) = staged {
            values.insert("staged".into(), staged.into());
        }
        action.values = Some(values);
        action
    }

    fn diff_picker(scope: &str) -> Self {
        let mut action = Self::cancel();
        action.r#type = "diff-picker".into();
        action.scope = Some(scope.into());
        action
    }

    pub fn diff_picker_refresh(staged: bool, revision: u32) -> Self {
        let mut action = Self::diff_picker("refresh");
        action.revision = Some(revision);
        action.values = Some(HashMap::from([("staged".into(), staged.into())]));
        action
    }

    pub fn diff_picker_preview(request_id: String, path: String, staged: bool) -> Self {
        let mut action = Self::diff_picker("preview");
        action.text = Some(path);
        action.request_id = Some(request_id);
        action.values = Some(HashMap::from([("staged".into(), staged.into())]));
        action
    }

    pub fn diff_picker_cancel(request_id: String) -> Self {
        let mut action = Self::diff_picker("cancel");
        action.request_id = Some(request_id);
        action
    }

    pub fn diff_picker_close() -> Self {
        Self::diff_picker("close")
    }

    pub fn file_reference_query(query: impl Into<String>, revision: u32) -> Self {
        let mut action = Self::submit(query);
        action.r#type = "file-reference-query".into();
        action.revision = Some(revision);
        action
    }

    pub fn copy(text: impl Into<String>) -> Self {
        let mut action = Self::submit(text);
        action.r#type = "copy".into();
        action
    }

    /// `copy` 携带范围标签（回合 N 全文 / 选中块元数据 /
    /// 查看器可视范围）。标签在发射时按当前 locale 折好，宿主原样回显进
    /// `copy_result` 载荷，Rust 据此显示「已复制 · <范围>」。
    pub fn copy_scoped(text: impl Into<String>, scope: impl Into<String>) -> Self {
        let mut action = Self::copy(text);
        action.scope = Some(scope.into());
        action
    }

    /// `submit` with attached clipboard images: the outgoing text
    /// keeps the `[Image #N]` placeholder tokens (grok semantics — the model
    /// gets an inline anchor) while the encoded bytes travel separately for
    /// DSH admission. `submission_id` is the image-submission handshake
    /// id echoed back from the DSH admission seam; `None` when the composer
    /// has no submission ack riding this action.
    pub fn submit_with_images(
        text: impl Into<String>,
        images: Vec<SubmitImage>,
        submission_id: Option<String>,
    ) -> Self {
        Self {
            r#type: "submit".into(),
            text: Some(text.into()),
            images: Some(images),
            files: None,
            cols: None,
            rows: None,
            session_id: None,
            job_id: None,
            child_session_id: None,
            approval_key: None,
            request_id: None,
            answers: None,
            line: None,
            from_seq: None,
            preset: None,
            items: None,
            scope: None,
            boundary: None,
            submission_id,
            command: None,
            background: None,
            provider: None,
            model: None,
            reasoning_effort: None,
            query: None,
            search_scope: None,
            revision: None,
            generation: None,
            projection_revision: None,
            origin: None,
            attempt: None,
            side_window: None,
            values: None,
            armed_current: None,
            row_id: None,
            value: None,
            snapshot_id: None,
            terminal_id: None,
            attachment_id: None,
            data: None,
            view: None,
            status: None,
            reason: None,
        }
    }

    /// Ask the host for the exact catalog row's effort choices. The picker
    /// accepts the response only while the lookup is pending.
    pub fn model_pick_model(
        provider: impl Into<String>,
        model: impl Into<String>,
        revision: u32,
    ) -> Self {
        Self {
            r#type: "model-pick-model".into(),
            text: None,
            cols: None,
            rows: None,
            session_id: None,
            job_id: None,
            child_session_id: None,
            approval_key: None,
            request_id: None,
            answers: None,
            line: None,
            from_seq: None,
            preset: None,
            items: None,
            scope: None,
            boundary: None,
            images: None,
            files: None,
            submission_id: None,
            command: None,
            background: None,
            provider: Some(provider.into()),
            model: Some(model.into()),
            reasoning_effort: None,
            query: None,
            search_scope: None,
            revision: Some(revision),
            generation: None,
            projection_revision: None,
            origin: None,
            attempt: None,
            side_window: None,
            values: None,
            armed_current: None,
            row_id: None,
            value: None,
            snapshot_id: None,
            terminal_id: None,
            attachment_id: None,
            data: None,
            view: None,
            status: None,
            reason: None,
        }
    }

    /// `model-apply` — the `/model` picker confirmed the exact-route
    /// capability at `revision`; the host applies `(provider, model,
    /// reasoningEffort)` to the composer and the current status projection.
    pub fn model_apply(
        provider: impl Into<String>,
        model: impl Into<String>,
        reasoning_effort: Option<String>,
        revision: u32,
    ) -> Self {
        Self {
            r#type: "model-apply".into(),
            text: None,
            cols: None,
            rows: None,
            session_id: None,
            job_id: None,
            child_session_id: None,
            approval_key: None,
            request_id: None,
            answers: None,
            line: None,
            from_seq: None,
            preset: None,
            items: None,
            scope: None,
            boundary: None,
            images: None,
            files: None,
            submission_id: None,
            command: None,
            background: None,
            provider: Some(provider.into()),
            model: Some(model.into()),
            reasoning_effort,
            query: None,
            search_scope: None,
            revision: Some(revision),
            generation: None,
            projection_revision: None,
            origin: None,
            attempt: None,
            side_window: None,
            values: None,
            armed_current: None,
            row_id: None,
            value: None,
            snapshot_id: None,
            terminal_id: None,
            attachment_id: None,
            data: None,
            view: None,
            status: None,
            reason: None,
        }
    }

    pub fn cancel() -> Self {
        Self {
            r#type: "cancel".into(),
            text: None,
            cols: None,
            rows: None,
            session_id: None,
            job_id: None,
            child_session_id: None,
            approval_key: None,
            request_id: None,
            answers: None,
            line: None,
            from_seq: None,
            preset: None,
            items: None,
            scope: None,
            boundary: None,
            images: None,
            files: None,
            submission_id: None,
            command: None,
            background: None,
            provider: None,
            model: None,
            reasoning_effort: None,
            query: None,
            search_scope: None,
            revision: None,
            generation: None,
            projection_revision: None,
            origin: None,
            attempt: None,
            side_window: None,
            values: None,
            armed_current: None,
            row_id: None,
            value: None,
            snapshot_id: None,
            terminal_id: None,
            attachment_id: None,
            data: None,
            view: None,
            status: None,
            reason: None,
        }
    }

    pub fn quit() -> Self {
        Self {
            r#type: "quit".into(),
            text: None,
            cols: None,
            rows: None,
            session_id: None,
            job_id: None,
            child_session_id: None,
            approval_key: None,
            request_id: None,
            answers: None,
            line: None,
            from_seq: None,
            preset: None,
            items: None,
            scope: None,
            boundary: None,
            images: None,
            files: None,
            submission_id: None,
            command: None,
            background: None,
            provider: None,
            model: None,
            reasoning_effort: None,
            query: None,
            search_scope: None,
            revision: None,
            generation: None,
            projection_revision: None,
            origin: None,
            attempt: None,
            side_window: None,
            values: None,
            armed_current: None,
            row_id: None,
            value: None,
            snapshot_id: None,
            terminal_id: None,
            attachment_id: None,
            data: None,
            view: None,
            status: None,
            reason: None,
        }
    }

    pub fn resize(cols: u32, rows: u32) -> Self {
        Self {
            r#type: "resize".into(),
            text: None,
            cols: Some(cols),
            rows: Some(rows),
            session_id: None,
            job_id: None,
            child_session_id: None,
            approval_key: None,
            request_id: None,
            answers: None,
            line: None,
            from_seq: None,
            preset: None,
            items: None,
            scope: None,
            boundary: None,
            images: None,
            files: None,
            submission_id: None,
            command: None,
            background: None,
            provider: None,
            model: None,
            reasoning_effort: None,
            query: None,
            search_scope: None,
            revision: None,
            generation: None,
            projection_revision: None,
            origin: None,
            attempt: None,
            side_window: None,
            values: None,
            armed_current: None,
            row_id: None,
            value: None,
            snapshot_id: None,
            terminal_id: None,
            attachment_id: None,
            data: None,
            view: None,
            status: None,
            reason: None,
        }
    }

    /// `resume-apply` — the in-session `/resume` picker
    /// confirmed (contract in types.ts). `sessionId` present = switch
    /// into that persisted session; the host re-runs its guard, then runs the
    /// in-process resume transition. 草稿认领：「新建会话」行退役后
    /// picker 只发非空 id（`None` 保留给旧调用点，不再由 `/resume` 产生）。
    pub fn resume_apply(session_id: Option<String>) -> Self {
        Self {
            r#type: "resume-apply".into(),
            text: None,
            cols: None,
            rows: None,
            session_id,
            job_id: None,
            child_session_id: None,
            approval_key: None,
            request_id: None,
            answers: None,
            line: None,
            from_seq: None,
            preset: None,
            items: None,
            scope: None,
            boundary: None,
            images: None,
            files: None,
            submission_id: None,
            command: None,
            background: None,
            provider: None,
            model: None,
            reasoning_effort: None,
            query: None,
            search_scope: None,
            revision: None,
            generation: None,
            projection_revision: None,
            origin: None,
            attempt: None,
            side_window: None,
            values: None,
            armed_current: None,
            row_id: None,
            value: None,
            snapshot_id: None,
            terminal_id: None,
            attachment_id: None,
            data: None,
            view: None,
            status: None,
            reason: None,
        }
    }

    /// `/resume` 全文搜索：`resume-search` — 查询行每次变化（逐字符追加 /
    /// Backspace 退格 / Esc 清空）都发一次，宿主据此 abort 上一趟并回推
    /// `resume_search_results`（`items` 只注解 Rust 已持有的行）。`query` =
    /// 面板当前持有的查询（空串 = 刚清空 → 回全量行表），`revision` = 面板
    /// 当前持有的 `resume_picker` 载荷版本（宿主丢弃过期 revision）。本地
    /// 标题/id 过滤仍然即时生效，本动作只补充**正文**命中的远端一路。
    pub fn resume_search(query: impl Into<String>, revision: Option<u32>) -> Self {
        Self {
            r#type: "resume-search".into(),
            text: None,
            cols: None,
            rows: None,
            session_id: None,
            job_id: None,
            child_session_id: None,
            approval_key: None,
            request_id: None,
            answers: None,
            line: None,
            from_seq: None,
            preset: None,
            items: None,
            scope: None,
            boundary: None,
            images: None,
            files: None,
            submission_id: None,
            command: None,
            background: None,
            provider: None,
            model: None,
            reasoning_effort: None,
            query: Some(query.into()),
            search_scope: None,
            revision,
            generation: None,
            projection_revision: None,
            origin: None,
            attempt: None,
            side_window: None,
            values: None,
            armed_current: None,
            row_id: None,
            value: None,
            snapshot_id: None,
            terminal_id: None,
            attachment_id: None,
            data: None,
            view: None,
            status: None,
            reason: None,
        }
    }

    /// `/resume` 光标悬停预读（Unit 5A）：`resume-hover` — the cursor settled
    /// on `sessionId`. Emitted once per settled selection (the picker owns the
    /// 80 ms dwell; this action is the post-dwell notification). The host opens
    /// the log READ-ONLY so the following Enter finds it decoded; no write
    /// lease, no user-visible effect. `sessionId` absent = no selection.
    pub fn resume_hover(session_id: Option<String>) -> Self {
        Self {
            r#type: "resume-hover".into(),
            text: None,
            cols: None,
            rows: None,
            session_id,
            job_id: None,
            child_session_id: None,
            approval_key: None,
            request_id: None,
            answers: None,
            line: None,
            from_seq: None,
            preset: None,
            items: None,
            scope: None,
            boundary: None,
            images: None,
            files: None,
            submission_id: None,
            command: None,
            background: None,
            provider: None,
            model: None,
            reasoning_effort: None,
            query: None,
            search_scope: None,
            revision: None,
            generation: None,
            projection_revision: None,
            origin: None,
            attempt: None,
            side_window: None,
            values: None,
            armed_current: None,
            row_id: None,
            value: None,
            snapshot_id: None,
            terminal_id: None,
            attachment_id: None,
            data: None,
            view: None,
            status: None,
            reason: None,
        }
    }

    /// Ctrl+X twice requests archive. The plugin rechecks the session state
    /// and rejects drafts, unreadable sessions and the active session.
    pub fn resume_archive(session_id: impl Into<String>) -> Self {
        Self {
            r#type: "resume-archive".into(),
            text: None,
            cols: None,
            rows: None,
            session_id: Some(session_id.into()),
            job_id: None,
            child_session_id: None,
            approval_key: None,
            request_id: None,
            answers: None,
            line: None,
            from_seq: None,
            preset: None,
            items: None,
            scope: None,
            boundary: None,
            images: None,
            files: None,
            submission_id: None,
            command: None,
            background: None,
            provider: None,
            model: None,
            reasoning_effort: None,
            query: None,
            search_scope: None,
            revision: None,
            generation: None,
            projection_revision: None,
            origin: None,
            attempt: None,
            side_window: None,
            values: None,
            armed_current: None,
            row_id: None,
            value: None,
            snapshot_id: None,
            terminal_id: None,
            attachment_id: None,
            data: None,
            view: None,
            status: None,
            reason: None,
        }
    }

    /// archive-reversibility change：`resume-unarchive` — the
    /// `/resume` picker's restore action was confirmed (`r` then `y`) on an
    /// archived row. `sessionId` is required and must be non-empty; the host
    /// drops the id from the registry-global archive set and re-pushes the
    /// picker (the row returns to the default view). Per the host contract the
    /// restore does NOT bring a pin back — presented as-is, no compensation.
    pub fn resume_unarchive(session_id: impl Into<String>) -> Self {
        Self {
            r#type: "resume-unarchive".into(),
            text: None,
            cols: None,
            rows: None,
            session_id: Some(session_id.into()),
            job_id: None,
            child_session_id: None,
            approval_key: None,
            request_id: None,
            answers: None,
            line: None,
            from_seq: None,
            preset: None,
            items: None,
            scope: None,
            boundary: None,
            images: None,
            files: None,
            submission_id: None,
            command: None,
            background: None,
            provider: None,
            model: None,
            reasoning_effort: None,
            query: None,
            search_scope: None,
            revision: None,
            generation: None,
            projection_revision: None,
            origin: None,
            attempt: None,
            side_window: None,
            values: None,
            armed_current: None,
            row_id: None,
            value: None,
            snapshot_id: None,
            terminal_id: None,
            attachment_id: None,
            data: None,
            view: None,
            status: None,
            reason: None,
        }
    }

    /// `resume-close` — `/resume` 浮层被真正关闭时 emit 恰一
    /// 次。唯一语义是终止**该次**打开的寿命：TS 释放呈现 snapshot、abort 在飞
    /// 搜索、拒绝迟到回推；零 session/偏好/宿主实体修改。`snapshotId` = 本次
    /// 打开的寿命 token（载荷 `snapshotId` 原样回传），`revision` = 面板当前
    /// 持有的载荷 revision；同 snapshot 的合法旧 revision 也必须被接受（
    /// §4），异 snapshot 的 close 被 TS 忽略。产生点唯一：Browse Esc（搜索态
    /// 的分层 Esc 只清词/离焦、不发；Enter 已由 `resume-apply` 结束寿命，
    /// 不双发）。
    pub fn resume_close(snapshot_id: Option<u32>, revision: Option<u32>) -> Self {
        Self {
            r#type: "resume-close".into(),
            text: None,
            cols: None,
            rows: None,
            session_id: None,
            job_id: None,
            child_session_id: None,
            approval_key: None,
            request_id: None,
            answers: None,
            line: None,
            from_seq: None,
            preset: None,
            items: None,
            scope: None,
            boundary: None,
            images: None,
            files: None,
            submission_id: None,
            command: None,
            background: None,
            provider: None,
            model: None,
            reasoning_effort: None,
            query: None,
            search_scope: None,
            revision,
            generation: None,
            projection_revision: None,
            origin: None,
            attempt: None,
            side_window: None,
            values: None,
            armed_current: None,
            row_id: None,
            value: None,
            snapshot_id,
            terminal_id: None,
            attachment_id: None,
            data: None,
            view: None,
            status: None,
            reason: None,
        }
    }

    /// On-demand `/resume` full-corpus load (`resume-load-all`): emitted once
    /// when the picker first lands on `全部`/`已归档` while more rows exist
    /// (`remainingState: "loading"`). The host starts the deferred remaining
    /// load once per open life; a repeated request changes nothing.
    /// `snapshotId` = the open life token, `revision` = the payload revision
    /// the request was produced from (both echoed verbatim from the payload).
    pub fn resume_load_all() -> Self {
        Self {
            r#type: "resume-load-all".into(),
            text: None,
            cols: None,
            rows: None,
            session_id: None,
            job_id: None,
            child_session_id: None,
            approval_key: None,
            request_id: None,
            answers: None,
            line: None,
            from_seq: None,
            preset: None,
            items: None,
            scope: None,
            boundary: None,
            images: None,
            files: None,
            submission_id: None,
            command: None,
            background: None,
            provider: None,
            model: None,
            reasoning_effort: None,
            query: None,
            search_scope: None,
            revision: None,
            generation: None,
            projection_revision: None,
            origin: None,
            attempt: None,
            side_window: None,
            values: None,
            armed_current: None,
            row_id: None,
            value: None,
            snapshot_id: None,
            terminal_id: None,
            attachment_id: None,
            data: None,
            view: None,
            status: None,
            reason: None,
        }
    }

    pub fn resume_pin(session_id: impl Into<String>) -> Self {
        Self {
            r#type: "resume-pin".into(),
            text: None,
            cols: None,
            rows: None,
            session_id: Some(session_id.into()),
            job_id: None,
            child_session_id: None,
            approval_key: None,
            request_id: None,
            answers: None,
            line: None,
            from_seq: None,
            preset: None,
            items: None,
            scope: None,
            boundary: None,
            images: None,
            files: None,
            submission_id: None,
            command: None,
            background: None,
            provider: None,
            model: None,
            reasoning_effort: None,
            query: None,
            search_scope: None,
            revision: None,
            generation: None,
            projection_revision: None,
            origin: None,
            attempt: None,
            side_window: None,
            values: None,
            armed_current: None,
            row_id: None,
            value: None,
            snapshot_id: None,
            terminal_id: None,
            attachment_id: None,
            data: None,
            view: None,
            status: None,
            reason: None,
        }
    }

    pub fn resume_unpin(session_id: impl Into<String>) -> Self {
        Self {
            r#type: "resume-unpin".into(),
            text: None,
            cols: None,
            rows: None,
            session_id: Some(session_id.into()),
            job_id: None,
            child_session_id: None,
            approval_key: None,
            request_id: None,
            answers: None,
            line: None,
            from_seq: None,
            preset: None,
            items: None,
            scope: None,
            boundary: None,
            images: None,
            files: None,
            submission_id: None,
            command: None,
            background: None,
            provider: None,
            model: None,
            reasoning_effort: None,
            query: None,
            search_scope: None,
            revision: None,
            generation: None,
            projection_revision: None,
            origin: None,
            attempt: None,
            side_window: None,
            values: None,
            armed_current: None,
            row_id: None,
            value: None,
            snapshot_id: None,
            terminal_id: None,
            attachment_id: None,
            data: None,
            view: None,
            status: None,
            reason: None,
        }
    }

    // 四个动作的 `revision` = 模态当前持有的 `login_attempt` 载荷版本；TS
    // 对 revision 不匹配的动作整帧丢弃、不结算当前尝试。

    /// `login-select` — listing 的 Enter：用户在登录目标列表上确认了
    /// `rowId`。行身份由 TS 折出并跨帧稳定，Rust 只回传。
    pub fn login_select(row_id: impl Into<String>, revision: Option<u32>) -> Self {
        Self {
            r#type: "login-select".into(),
            text: None,
            cols: None,
            rows: None,
            session_id: None,
            job_id: None,
            child_session_id: None,
            approval_key: None,
            request_id: None,
            answers: None,
            line: None,
            from_seq: None,
            preset: None,
            items: None,
            scope: None,
            boundary: None,
            images: None,
            files: None,
            submission_id: None,
            command: None,
            background: None,
            provider: None,
            model: None,
            reasoning_effort: None,
            query: None,
            search_scope: None,
            revision,
            generation: None,
            projection_revision: None,
            origin: None,
            attempt: None,
            side_window: None,
            values: None,
            armed_current: None,
            row_id: Some(row_id.into()),
            value: None,
            snapshot_id: None,
            terminal_id: None,
            attachment_id: None,
            data: None,
            view: None,
            status: None,
            reason: None,
        }
    }

    /// `login-answer` — prompting 的 Enter：**唯一**允许携带凭据明文的通道。
    /// text/secret 回输入缓冲的明文（secret 提交后 Rust 缓冲立即清空），
    /// select 回选中 option 的 id（不是 label）。TS 用完即弃，绝不进日志/
    /// 事件/`command_result`。
    pub fn login_answer(value: impl Into<String>, revision: Option<u32>) -> Self {
        Self {
            r#type: "login-answer".into(),
            text: None,
            cols: None,
            rows: None,
            session_id: None,
            job_id: None,
            child_session_id: None,
            approval_key: None,
            request_id: None,
            answers: None,
            line: None,
            from_seq: None,
            preset: None,
            items: None,
            scope: None,
            boundary: None,
            images: None,
            files: None,
            submission_id: None,
            command: None,
            background: None,
            provider: None,
            model: None,
            reasoning_effort: None,
            query: None,
            search_scope: None,
            revision,
            generation: None,
            projection_revision: None,
            origin: None,
            attempt: None,
            side_window: None,
            values: None,
            armed_current: None,
            row_id: None,
            value: Some(value.into()),
            snapshot_id: None,
            terminal_id: None,
            attachment_id: None,
            data: None,
            view: None,
            status: None,
            reason: None,
        }
    }

    /// `login-cancel` — prompting/waiting_browser/completing 的 Esc/Ctrl+C：
    /// 用户要求放弃当前尝试（宿主把整次尝试结算 `cancelled`）。waiting_browser
    /// 相位 Esc 与 Ctrl+C 各触发恰好一次，且都不退出进程。宿主对
    /// `committing` 相拒绝中断时等结算（动作照发，呈现归宿主）。
    pub fn login_cancel(revision: Option<u32>) -> Self {
        Self {
            r#type: "login-cancel".into(),
            text: None,
            cols: None,
            rows: None,
            session_id: None,
            job_id: None,
            child_session_id: None,
            approval_key: None,
            request_id: None,
            answers: None,
            line: None,
            from_seq: None,
            preset: None,
            items: None,
            scope: None,
            boundary: None,
            images: None,
            files: None,
            submission_id: None,
            command: None,
            background: None,
            provider: None,
            model: None,
            reasoning_effort: None,
            query: None,
            search_scope: None,
            revision,
            generation: None,
            projection_revision: None,
            origin: None,
            attempt: None,
            side_window: None,
            values: None,
            armed_current: None,
            row_id: None,
            value: None,
            snapshot_id: None,
            terminal_id: None,
            attachment_id: None,
            data: None,
            view: None,
            status: None,
            reason: None,
        }
    }

    /// `login-close` — listing 的 Esc：只关闭浮层，对尝试状态**零变化**
    /// （列表阶段还没有任何尝试在飞；prompting 之后放弃走 `login-cancel`）。
    pub fn login_close(revision: Option<u32>) -> Self {
        Self {
            r#type: "login-close".into(),
            text: None,
            cols: None,
            rows: None,
            session_id: None,
            job_id: None,
            child_session_id: None,
            approval_key: None,
            request_id: None,
            answers: None,
            line: None,
            from_seq: None,
            preset: None,
            items: None,
            scope: None,
            boundary: None,
            images: None,
            files: None,
            submission_id: None,
            command: None,
            background: None,
            provider: None,
            model: None,
            reasoning_effort: None,
            query: None,
            search_scope: None,
            revision,
            generation: None,
            projection_revision: None,
            origin: None,
            attempt: None,
            side_window: None,
            values: None,
            armed_current: None,
            row_id: None,
            value: None,
            snapshot_id: None,
            terminal_id: None,
            attachment_id: None,
            data: None,
            view: None,
            status: None,
            reason: None,
        }
    }

    pub fn pick(session_id: Option<String>) -> Self {
        Self {
            r#type: "pick".into(),
            text: None,
            cols: None,
            rows: None,
            session_id,
            job_id: None,
            child_session_id: None,
            approval_key: None,
            request_id: None,
            answers: None,
            line: None,
            from_seq: None,
            preset: None,
            items: None,
            scope: None,
            boundary: None,
            images: None,
            files: None,
            submission_id: None,
            command: None,
            background: None,
            provider: None,
            model: None,
            reasoning_effort: None,
            query: None,
            search_scope: None,
            revision: None,
            generation: None,
            projection_revision: None,
            origin: None,
            attempt: None,
            side_window: None,
            values: None,
            armed_current: None,
            row_id: None,
            value: None,
            snapshot_id: None,
            terminal_id: None,
            attachment_id: None,
            data: None,
            view: None,
            status: None,
            reason: None,
        }
    }

    /// `approval-cancel` — the user cancelled the pending approval request
    /// (grok permission-prompt Ctrl+C / approval card Ctrl+C on an empty
    /// draft). The TS bridge resolves the request with DSH `'cancelled'`:
    /// the tool is denied with an approval-cancelled reason (it does not run)
    /// while the turn itself keeps going.
    pub fn approval_cancel(key: impl Into<String>) -> Self {
        Self {
            r#type: "approval-cancel".into(),
            text: None,
            cols: None,
            rows: None,
            session_id: None,
            job_id: None,
            child_session_id: None,
            approval_key: Some(key.into()),
            request_id: None,
            answers: None,
            line: None,
            from_seq: None,
            preset: None,
            items: None,
            scope: None,
            boundary: None,
            images: None,
            files: None,
            submission_id: None,
            command: None,
            background: None,
            provider: None,
            model: None,
            reasoning_effort: None,
            query: None,
            search_scope: None,
            revision: None,
            generation: None,
            projection_revision: None,
            origin: None,
            attempt: None,
            side_window: None,
            values: None,
            armed_current: None,
            row_id: None,
            value: None,
            snapshot_id: None,
            terminal_id: None,
            attachment_id: None,
            data: None,
            view: None,
            status: None,
            reason: None,
        }
    }

    pub fn approval(approve: bool, key: impl Into<String>) -> Self {
        Self {
            r#type: if approve { "approve" } else { "deny" }.into(),
            text: None,
            cols: None,
            rows: None,
            session_id: None,
            job_id: None,
            child_session_id: None,
            approval_key: Some(key.into()),
            request_id: None,
            answers: None,
            line: None,
            from_seq: None,
            preset: None,
            items: None,
            scope: None,
            boundary: None,
            images: None,
            files: None,
            submission_id: None,
            command: None,
            background: None,
            provider: None,
            model: None,
            reasoning_effort: None,
            query: None,
            search_scope: None,
            revision: None,
            generation: None,
            projection_revision: None,
            origin: None,
            attempt: None,
            side_window: None,
            values: None,
            armed_current: None,
            row_id: None,
            value: None,
            snapshot_id: None,
            terminal_id: None,
            attachment_id: None,
            data: None,
            view: None,
            status: None,
            reason: None,
        }
    }

    pub fn question_answer(
        request_id: impl Into<String>,
        answers: Vec<QuestionAnswerItem>,
    ) -> Self {
        Self {
            r#type: "question-answer".into(),
            text: None,
            cols: None,
            rows: None,
            session_id: None,
            job_id: None,
            child_session_id: None,
            approval_key: None,
            request_id: Some(request_id.into()),
            answers: Some(answers),
            line: None,
            from_seq: None,
            preset: None,
            items: None,
            scope: None,
            boundary: None,
            images: None,
            files: None,
            submission_id: None,
            command: None,
            background: None,
            provider: None,
            model: None,
            reasoning_effort: None,
            query: None,
            search_scope: None,
            revision: None,
            generation: None,
            projection_revision: None,
            origin: None,
            attempt: None,
            side_window: None,
            values: None,
            armed_current: None,
            row_id: None,
            value: None,
            snapshot_id: None,
            terminal_id: None,
            attachment_id: None,
            data: None,
            view: None,
            status: None,
            reason: None,
        }
    }

    pub(crate) fn plan_review_decision(
        request_id: &str,
        call_id: Option<&str>,
        session_id: &str,
        generation: i64,
        value: &str,
        text: Option<String>,
    ) -> Self {
        Self {
            r#type: "plan-review-decision".into(),
            text,
            session_id: Some(session_id.into()),
            approval_key: call_id.map(String::from),
            answers: None,
            generation: Some(generation),
            value: Some(value.into()),
            ..Self::question_answer(request_id, Vec::new())
        }
    }

    pub fn command_submit(line: impl Into<String>) -> Self {
        Self {
            r#type: "command-submit".into(),
            text: None,
            cols: None,
            rows: None,
            session_id: None,
            job_id: None,
            child_session_id: None,
            approval_key: None,
            request_id: None,
            answers: None,
            line: Some(line.into()),
            from_seq: None,
            preset: None,
            items: None,
            scope: None,
            boundary: None,
            images: None,
            files: None,
            submission_id: Some(next_submission_id("cmd")),
            command: None,
            background: None,
            provider: None,
            model: None,
            reasoning_effort: None,
            query: None,
            search_scope: None,
            revision: None,
            generation: None,
            projection_revision: None,
            origin: None,
            attempt: None,
            side_window: None,
            values: None,
            armed_current: None,
            row_id: None,
            value: None,
            snapshot_id: None,
            terminal_id: None,
            attachment_id: None,
            data: None,
            view: None,
            status: None,
            reason: None,
        }
    }

    /// `permission-confirm`：危险确认的第二
    /// Enter 不再直接 emit 官方命令 —— 携带武装 token（`preset` = 武装值 +
    /// `revision` = 确认面构建时的 catalog 代际 + `armed_current` = 武装
    /// 时刻的环可见 current）送 TS 复验；TS 现读 `catalog()`/`current(session)`
    /// 重验代际、危险等级、在场性与 current 未漂移后才提交官方
    /// `/permission <preset>`。复用 `preset` 与
    /// `revision`（model-apply 同字段）。
    pub fn permission_confirm(
        preset: impl Into<String>,
        revision: u32,
        armed_current: Option<String>,
    ) -> Self {
        Self {
            r#type: "permission-confirm".into(),
            text: None,
            cols: None,
            rows: None,
            session_id: None,
            job_id: None,
            child_session_id: None,
            approval_key: None,
            request_id: None,
            answers: None,
            line: None,
            from_seq: None,
            preset: Some(preset.into()),
            items: None,
            scope: None,
            boundary: None,
            images: None,
            files: None,
            submission_id: None,
            command: None,
            background: None,
            provider: None,
            model: None,
            reasoning_effort: None,
            query: None,
            search_scope: None,
            revision: Some(revision),
            generation: None,
            projection_revision: None,
            origin: None,
            attempt: None,
            side_window: None,
            values: None,
            armed_current,
            row_id: None,
            value: None,
            snapshot_id: None,
            terminal_id: None,
            attachment_id: None,
            data: None,
            view: None,
            status: None,
            reason: None,
        }
    }

    pub(crate) fn resync(from_seq: u32, window: &crate::bridge::DisplayWindow) -> Self {
        Self {
            r#type: "resync".into(),
            text: None,
            cols: None,
            rows: None,
            session_id: Some(window.session_id.clone()),
            job_id: None,
            child_session_id: None,
            approval_key: None,
            request_id: None,
            answers: None,
            line: None,
            from_seq: Some(from_seq),
            preset: None,
            items: None,
            scope: None,
            boundary: None,
            images: None,
            files: None,
            submission_id: None,
            command: None,
            background: None,
            provider: None,
            model: None,
            reasoning_effort: None,
            query: None,
            search_scope: None,
            revision: None,
            generation: Some(window.generation),
            projection_revision: None,
            origin: None,
            attempt: None,
            side_window: None,
            values: None,
            armed_current: None,
            row_id: None,
            value: None,
            snapshot_id: None,
            terminal_id: None,
            attachment_id: None,
            data: None,
            view: None,
            status: None,
            reason: None,
        }
    }

    /// `timeline-toggle` (rework) — the Fullscreen `/timeline` toggle asks
    /// the host to flip and persist the ONE `showTimeline` setting. It carries
    /// NO payload: the host derives the next value from its own effective
    /// settings snapshot, writes through the existing user settings chain,
    /// re-resolves the effective snapshot and answers with `timeline_result`.
    /// Rust never decides the persisted value and keeps no second preference.
    pub fn account_balance_refresh() -> Self {
        Self {
            r#type: "account-balance-refresh".into(),
            ..Self::cancel()
        }
    }

    pub fn timeline_toggle(desired: bool) -> Self {
        Self {
            r#type: "timeline-toggle".into(),
            text: None,
            cols: None,
            rows: None,
            session_id: None,
            job_id: None,
            child_session_id: None,
            approval_key: None,
            request_id: None,
            answers: None,
            line: None,
            from_seq: None,
            preset: None,
            items: None,
            scope: None,
            boundary: None,
            images: None,
            files: None,
            submission_id: None,
            command: None,
            background: None,
            provider: None,
            model: None,
            reasoning_effort: None,
            query: None,
            search_scope: None,
            revision: None,
            generation: None,
            projection_revision: None,
            origin: None,
            attempt: None,
            side_window: None,
            values: Some(HashMap::from([(
                "showTimeline".into(),
                serde_json::Value::Bool(desired),
            )])),
            armed_current: None,
            row_id: None,
            value: None,
            snapshot_id: None,
            terminal_id: None,
            attachment_id: None,
            data: None,
            view: None,
            status: None,
            reason: None,
        }
    }

    /// Save an addressed edit from the named configuration panel.
    pub fn config_save(scope: impl Into<String>, values: HashMap<String, JsonValue>) -> Self {
        Self {
            r#type: "config-save".into(),
            text: None,
            cols: None,
            rows: None,
            session_id: None,
            job_id: None,
            child_session_id: None,
            approval_key: None,
            request_id: None,
            answers: None,
            line: None,
            from_seq: None,
            preset: None,
            items: None,
            scope: Some(scope.into()),
            boundary: None,
            images: None,
            files: None,
            submission_id: None,
            command: None,
            background: None,
            provider: None,
            model: None,
            reasoning_effort: None,
            query: None,
            search_scope: None,
            revision: None,
            generation: None,
            projection_revision: None,
            origin: None,
            attempt: None,
            side_window: None,
            values: Some(values),
            armed_current: None,
            row_id: None,
            value: None,
            snapshot_id: None,
            terminal_id: None,
            attachment_id: None,
            data: None,
            view: None,
            status: None,
            reason: None,
        }
    }

    /// Timeline `f` selects a successful turn’s inclusive `turn/end` seq.
    /// Without a selection, TypeScript uses the last ended turn and owns
    /// both the host fork and the in-process transition.
    pub fn fork_apply(boundary: Option<u32>) -> Self {
        Self {
            r#type: "fork-apply".into(),
            text: None,
            cols: None,
            rows: None,
            session_id: None,
            job_id: None,
            child_session_id: None,
            approval_key: None,
            request_id: None,
            answers: None,
            line: None,
            from_seq: None,
            preset: None,
            items: None,
            scope: None,
            boundary,
            images: None,
            files: None,
            submission_id: None,
            command: None,
            background: None,
            provider: None,
            model: None,
            reasoning_effort: None,
            query: None,
            search_scope: None,
            revision: None,
            generation: None,
            projection_revision: None,
            origin: None,
            attempt: None,
            side_window: None,
            values: None,
            armed_current: None,
            row_id: None,
            value: None,
            snapshot_id: None,
            terminal_id: None,
            attachment_id: None,
            data: None,
            view: None,
            status: None,
            reason: None,
        }
    }

    /// `rewind-open` — the user requested the rewind picker overlay
    /// (`/rewind`, `/undo`, or idle Esc Esc). No payload fields: the TS side
    /// pushes the `rewind_picker` control event in response.
    pub fn rewind_open() -> Self {
        Self {
            r#type: "rewind-open".into(),
            text: None,
            cols: None,
            rows: None,
            session_id: None,
            job_id: None,
            child_session_id: None,
            approval_key: None,
            request_id: None,
            answers: None,
            line: None,
            from_seq: None,
            preset: None,
            items: None,
            scope: None,
            boundary: None,
            images: None,
            files: None,
            submission_id: None,
            command: None,
            background: None,
            provider: None,
            model: None,
            reasoning_effort: None,
            query: None,
            search_scope: None,
            revision: None,
            generation: None,
            projection_revision: None,
            origin: None,
            attempt: None,
            side_window: None,
            values: None,
            armed_current: None,
            row_id: None,
            value: None,
            snapshot_id: None,
            terminal_id: None,
            attachment_id: None,
            data: None,
            view: None,
            status: None,
            reason: None,
        }
    }

    /// `rewind-apply` confirms an ended turn, including an aborted or failed
    /// one. TypeScript creates and enters a child through the selected
    /// `turn/end` sequence, leaving the original session available.
    pub fn rewind_apply(boundary: u32) -> Self {
        Self {
            r#type: "rewind-apply".into(),
            text: None,
            cols: None,
            rows: None,
            session_id: None,
            job_id: None,
            child_session_id: None,
            approval_key: None,
            request_id: None,
            answers: None,
            line: None,
            from_seq: None,
            preset: None,
            items: None,
            scope: None,
            boundary: Some(boundary),
            images: None,
            files: None,
            submission_id: None,
            command: None,
            background: None,
            provider: None,
            model: None,
            reasoning_effort: None,
            query: None,
            search_scope: None,
            revision: None,
            generation: None,
            projection_revision: None,
            origin: None,
            attempt: None,
            side_window: None,
            values: None,
            armed_current: None,
            row_id: None,
            value: None,
            snapshot_id: None,
            terminal_id: None,
            attachment_id: None,
            data: None,
            view: None,
            status: None,
            reason: None,
        }
    }

    /// `shell-execute` sends a command to the session's user terminal.
    /// An empty command opens the terminal. The host owns process admission.
    pub fn shell_execute(submission_id: impl Into<String>, command: impl Into<String>) -> Self {
        Self {
            r#type: "shell-execute".into(),
            text: None,
            command: Some(command.into()),
            background: None,
            cols: None,
            rows: None,
            session_id: None,
            job_id: None,
            child_session_id: None,
            approval_key: None,
            request_id: None,
            answers: None,
            line: None,
            from_seq: None,
            preset: None,
            items: None,
            scope: None,
            boundary: None,
            images: None,
            files: None,
            submission_id: Some(submission_id.into()),
            provider: None,
            model: None,
            reasoning_effort: None,
            query: None,
            search_scope: None,
            revision: None,
            generation: None,
            projection_revision: None,
            origin: None,
            attempt: None,
            side_window: None,
            values: None,
            armed_current: None,
            row_id: None,
            value: None,
            snapshot_id: None,
            terminal_id: None,
            attachment_id: None,
            data: None,
            view: None,
            status: None,
            reason: None,
        }
    }

    pub fn shell_execute_background(
        submission_id: impl Into<String>,
        command: impl Into<String>,
    ) -> Self {
        let mut action = Self::shell_execute(submission_id, command);
        action.background = Some(true);
        action
    }

    pub(crate) fn job_follow(job_id: Option<String>, request_id: String) -> Self {
        let mut action = Self::cancel();
        action.r#type = "job-follow".into();
        action.job_id = job_id;
        action.request_id = Some(request_id);
        action
    }

    pub fn job_kill(job_id: impl Into<String>) -> Self {
        let mut action = Self::cancel();
        action.r#type = "job-kill".into();
        action.job_id = Some(job_id.into());
        action
    }

    pub fn subagent_interrupt(child_session_id: impl Into<String>) -> Self {
        let mut action = Self::cancel();
        action.r#type = "subagent-interrupt".into();
        action.child_session_id = Some(child_session_id.into());
        action
    }

    /// Local Todo intent, consumed in Rust before reaching the host sink.
    pub fn todo_view_open(title: impl Into<String>, body: impl Into<String>) -> Self {
        let mut action = Self::submit(body);
        action.r#type = "todo-view-open".into();
        action.values = Some(HashMap::from([(
            "title".into(),
            serde_json::Value::String(title.into()),
        )]));
        action
    }

    pub fn subagent_transcript_open(child_session_id: impl Into<String>) -> Self {
        let mut action = Self::cancel();
        action.r#type = "subagent-transcript-open".into();
        action.child_session_id = Some(child_session_id.into());
        action
    }

    /// Release the host-side live transcript subscription when the read-only
    /// surface closes (Esc). The transcript model itself is Rust-local.
    pub fn subagent_transcript_close(child_session_id: impl Into<String>) -> Self {
        let mut action = Self::cancel();
        action.r#type = "subagent-transcript-close".into();
        action.child_session_id = Some(child_session_id.into());
        action
    }

    pub fn is_resize(&self) -> bool {
        self.r#type == "resize"
    }
}

/// One startup-picker entry: a persisted/live session the user may resume.
#[napi(object)]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PickerSession {
    /// The DSH session id (resume key).
    pub session_id: String,
    /// Absolute cwd the session was created in (display hint), when known.
    pub cwd: Option<String>,
    /// Unix epoch ms creation time (display hint, newest first). `f64` — napi
    /// has no u64 value conversion; epoch-ms fits exactly in a double.
    pub created_at: Option<f64>,
    /// Latest folded `session/title`, when available.
    pub title: Option<String>,
    /// Immutable fork lineage identity from the header.
    pub parent_session: Option<String>,
}

/// Startup picker options: the candidate sessions (newest first) and an
/// optional header line.
#[napi(object)]
#[derive(Debug, Clone)]
pub struct PickerOptions {
    pub sessions: Vec<PickerSession>,
    pub prompt: Option<String>,
}

/// One provider/model route that contributed a billed request attempt.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TurnTokenUsageRoute {
    pub provider: String,
    pub model: String,
}

/// Official per-turn token aggregate (`@deepseek-ai/dsh-token-meter/client`
/// `TurnTokenUsage`, forwarded verbatim on a completed or ended `turn/end`
/// payload as `turnUsage`). Every required count is provider-reported and the
/// official fold only emits the value when the whole attempt lifecycle is
/// exact; optional buckets are absent unless every attempt reported them.
/// Rust never recomputes or zero-fills these numbers.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnTokenUsage {
    pub uncached_input_tokens: u64,
    pub output_tokens: u64,
    pub total_tokens: u64,
    #[serde(default)]
    pub cache_read_tokens: Option<u64>,
    #[serde(default)]
    pub cache_write_tokens: Option<u64>,
    #[serde(default)]
    pub reasoning_tokens: Option<u64>,
    #[serde(default)]
    pub routes: Option<Vec<TurnTokenUsageRoute>>,
}

/// Defensive `turn/end` payload extraction. Absent or malformed aggregates are
/// `None` (the TUI then omits the total instead of inventing one).
pub fn payload_deliverables(payload: &JsonValue) -> impl Iterator<Item = (&str, Option<&str>)> {
    payload
        .get("deliverables")
        .and_then(JsonValue::as_array)
        .into_iter()
        .flatten()
        .filter_map(|file| {
            let path = file.get("path")?.as_str()?;
            if path.trim().is_empty() {
                return None;
            }
            Some((path, file.get("description").and_then(JsonValue::as_str)))
        })
}

pub fn payload_turn_usage(payload: &JsonValue) -> Option<TurnTokenUsage> {
    let usage = payload.get("turnUsage")?;
    serde_json::from_value(usage.clone()).ok()
}

/// Per-turn decode duration (ms) and output token count derived by TS
/// from this turn's durable Session Log events via `assistantStreamFirstTokenTime`.
/// Returns `Some((decode_ms, decode_tokens))` ONLY when both are finite positive
/// numbers; never falls back to total wall-clock elapsed time.
pub fn payload_turn_decode_stats(payload: &JsonValue) -> Option<(u64, u64)> {
    let parse_pos = |key: &str| -> Option<u64> {
        let v = payload.get(key)?;
        if let Some(u) = v.as_u64() {
            return (u > 0).then_some(u);
        }
        let f = v.as_f64()?;
        if f.is_finite() && f > 0.0 {
            let rounded = f.round() as u64;
            (rounded > 0).then_some(rounded)
        } else {
            None
        }
    };
    let ms = parse_pos("turnDecodeMs")?;
    let tokens = parse_pos("turnDecodeTokens")?;
    Some((ms, tokens))
}

/// Defensive payload extraction helpers: `payload` may be a raw string or
/// `{ "content" | "text": string }`. Never panics; returns `None` when the
/// payload does not carry text (caller falls back to a generic rendering).
pub fn payload_text(payload: &JsonValue) -> Option<String> {
    match payload {
        JsonValue::String(s) => Some(s.clone()),
        JsonValue::Object(map) => {
            for key in ["content", "text"] {
                if let Some(JsonValue::String(s)) = map.get(key) {
                    return Some(s.clone());
                }
            }
            None
        }
        _ => None,
    }
}

/// Defensive string-field extraction for status display (tool name, etc.).
pub fn payload_str(payload: &JsonValue, key: &str) -> Option<String> {
    payload.get(key).and_then(|v| v.as_str()).map(String::from)
}

/// Defensive unsigned-integer extraction. Used for the durable `turn`/`step`
/// occurrence coordinates of `tool/call` and `tool/result`; absent or
/// non-integer → `None` (the occurrence then has only its fold `seq`).
pub fn payload_u64(payload: &JsonValue, key: &str) -> Option<u64> {
    payload.get(key).and_then(JsonValue::as_u64)
}

/// Defensive thinking-text extraction (`assistant_chunk` / `assistant_message`
/// payloads carry `{ text|content, thinking? }`; absent → None).
pub fn payload_thinking(payload: &JsonValue) -> Option<String> {
    payload
        .get("thinking")
        .and_then(|v| v.as_str())
        .map(String::from)
}
