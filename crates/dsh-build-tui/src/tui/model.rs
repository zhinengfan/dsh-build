//! 从 `tui.rs` 移出的子模块（作为 `tui` 的子模块，可直接访问父模块私有项）。

use super::submission_recovery::SubmissionRecovery;
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ResultHelpSource {
    Sheet(super::modal_sheet::ModalLayer),
    Shortcuts,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ResultOrigin {
    Sheet(super::modal_sheet::ModalLayer),
    Workspace,
    Reader(u64),
}

#[derive(Debug)]
pub(super) struct ResultReceipt {
    pub(super) receipt: (crate::blocks::CommandHint, Instant),
    pub(super) origin: Option<ResultOrigin>,
    pub(super) visible: bool,
    pub(super) clipped: bool,
    pub(super) copy: bool,
    pub(super) painted: bool,
    pub(super) source_labelled: bool,
}

impl ResultReceipt {
    pub(super) fn requires_visibility(&self) -> bool {
        self.copy
            || matches!(
                self.receipt.0.outcome,
                HintOutcome::Warning | HintOutcome::Error
            )
    }
}

#[derive(Debug)]
pub(crate) enum ResultDetail {
    Help {
        owner: ResultHelpSource,
        receipt: (crate::blocks::CommandHint, Instant),
    },
    Reading {
        opening: u64,
        previous: Option<Box<crate::fullscreen::BlockViewer>>,
    },
}

/// A clipboard result belongs to the session identity that requested it.
#[derive(Debug)]
pub struct PendingPasteProbe {
    pub receiver: std::sync::mpsc::Receiver<PasteProbeOutcome>,
    pub(crate) target: PasteProbeTarget,
    instance: Option<String>,
    draft_instance: u64,
    draft_revision: Option<u64>,
    picker: Option<super::modal_sheet::ModalLayer>,
    pub(crate) session_id: Option<String>,
    pub(crate) generation: Option<u64>,
}

#[derive(Debug)]
pub(crate) enum PasteProbeTarget {
    ComposerOrPicker,
    ReplaceImage(Arc<()>),
    ViewerSearch,
    FreeformQuestion(Arc<()>),
}

/// Published by the TUI thread at the end of every drain/apply round: the
/// visible model identity and fold watermark, for diagnostics, acceptance
/// probes and the real-napi switch-back tests/benchmarks. NEVER part of the
/// binding contract.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TuiSnapshot {
    pub session_id: Option<String>,
    pub generation: Option<u32>,
    pub applied_seq: Option<u32>,
    pub nodes: u32,
    /// Stable observable content of the folded nodes (seq/kind/title/body/
    /// shadow/tool link), so a probe can compare full visible properties and
    /// not just a node count.
    pub content: Option<String>,
    /// Microseconds spent restoring the warm prefix + folding its delta suffix
    /// in the last applied EXISTING window (diagnostic measurement).
    pub history_restore_us: Option<u64>,
    /// Microseconds spent on the last full history-batch fold.
    pub history_fold_us: Option<u64>,
}

/// Shared state between the napi entry points (JS thread) and the TUI thread.
#[derive(Debug)]
pub struct SharedState {
    /// JS → Rust ingress (pushEvents pushes; TUI thread drains). `Arc` so
    /// background feeders (e.g. the slash_menu example's tokio task) can clone it.
    pub ingress: Arc<Mutex<Ingress>>,
    /// Rust → JS actions (TUI thread pushes; forwarder delivers).
    pub sink: Arc<Mutex<ActionSink>>,
    /// Set by `dispose()` (or Ctrl+C idle quit) to stop the TUI loop.
    pub quit_requested: AtomicBool,
    /// The UI worker has returned; ingress must reject further pushes.
    pub ui_stopped: AtomicBool,
    /// the clipboard backend (production `OsClipboardSource`; tests
    /// inject a fixture so no test touches the real user clipboard).
    pub clipboard: ClipboardSourceHandle,
    /// the receiver of the in-flight Ctrl+V clipboard probe. Each
    /// keypress spawns a detached probe thread and swaps this receiver; the
    /// loop drains the newest outcome between frames.
    pub paste_probe_rx: Mutex<Option<PendingPasteProbe>>,
    /// Sealed, host-declared-complete history batches are queued inside the
    /// ingress mutex (see `Ingress::drain_work`) so they are delivered together
    /// with the reset that opened their window.
    /// Unit 4: byte-capped LRU of pure folded session history, shared between
    /// the TUI thread (stash on switch-away, restore on switch-back) and the
    /// JS thread (the warm switch-back checkpoint query). Holds ONLY log-derived
    /// state; draft/approval/question/shell/overlay state never enters it.
    pub history_cache: std::sync::Arc<Mutex<crate::tui::history_cache::HistoryCache>>,
    /// The last applied TUI round's identity/watermark (diagnostic surface).
    pub tui_snapshot: Mutex<TuiSnapshot>,
    /// diagnostics explicitly requested full node-text sampling. The
    /// product loop maintains only the cheap identity/count fields; the joined
    /// body is materialized when this is set (or when the round actually
    /// changed) so debug overhead never occupies the product path.
    pub content_request: AtomicBool,
    /// The session whose folded history is currently IN the chat model, with
    /// the bind generation, boundary anchor and the host prefix proof (digest +
    /// projection version) of its last durable event. Process-scoped (not
    /// loop-local) so the stash survives the TUI's `quit_requested`-bounded
    /// rounds: a same-session generation bump (fork/rewind) must invalidate the
    /// cached prefix, never reuse it.
    pub history_tracking: std::sync::Arc<Mutex<Option<HistoryTracking>>>,
}

/// The identity/proof of the prefix currently folded into the model. Only a
/// complete proof (boundary anchor + host digest) may be stashed.
#[derive(Debug, Clone)]
pub struct HistoryTracking {
    pub session: String,
    pub generation: u64,
    pub applied_seq: u32,
    pub anchor: crate::tui::history_cache::PrefixAnchor,
    pub digest: String,
    pub projection_version: u32,
}

/// Only `false` proves the action never entered the callback queue. A local
/// enqueue is not a business receipt. A disconnection stops the drain.
pub trait ActionForwarder: Send + Sync {
    fn forward(&self, action: TuiAction) -> bool;
    fn disconnected(&self) -> bool {
        false
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommittedKind {
    User,
    Assistant,
    Thinking,
    Tool,
    Marker,
    Step,
    Generic,
    Error,
    /// Manual shell execution block.
    Shell,
    /// 空会话品牌屏（一次性 print-once 提交块）。
    Brand,
}

/// A print-once block committed to native scrollback. Lines are pre-wrapped at
/// the commit width (print-once semantics: committed content does not reflow on
/// resize — only the live region reflows, matching Grok minimal).
#[derive(Debug)]
pub struct CommittedBlock {
    pub kind: CommittedKind,
    pub lines: Vec<Line<'static>>,
}

/// Pending print-once commit content, in arrival order. Only `ack_commits`
/// drains it — a terminal write failure leaves it pending for the next frame
/// (write-failure must not advance the committed cursor).
pub enum PendingCommit {
    User(String),
    Assistant {
        content: String,
    },
    Thinking {
        lines: Vec<Line<'static>>,
        /// `/thinking off` prints the non-hidden title (with line
        /// count) instead of the body; scrollback stays read-only.
        collapsed: bool,
    },
    Tool {
        name: String,
        ok: bool,
        /// typed interrupted state (replay blocks carry it; the live path
        /// reads the node).
        unfinished: bool,
        /// The DSH `ToolResultView` DTO (generic fallback guaranteed).
        view: Option<serde_json::Value>,
        /// host-facts: the failed card's raw user-facing reason (payload
        /// `reason`); None renders no row.
        reason: Option<String>,
        /// the promoted-to-background job id from the durable job relation
        /// (a linked job whose settlement outlived the call result); None
        /// renders no hint row.
        promoted_job: Option<String>,
        /// the presentation node this commit printed (stable id). The
        /// explicit `/expand` reprint resolves it LIVE so late retained output
        /// and derived rows are included; `None` (replay) falls back to the
        /// snapshot `view`.
        node_id: Option<u64>,
        /// real envelope window carried by replay blocks; the live path
        /// resolves it from `node_id` first and falls back to these.
        started_at: Option<f64>,
        finished_at: Option<f64>,
    },
    ExpandedTool {
        name: String,
        view: serde_json::Value,
        /// host-facts: reason carried into the `/expand` full reprint so
        /// the expanded card matches the truncated one.
        reason: Option<String>,
        /// the durable-relation promoted job id rides the expanded
        /// reprint the same way.
        promoted_job: Option<String>,
        /// live-derived chrome rows + retained-source sections at expand
        /// time (empty when the node is gone → snapshot reprint only).
        rows: Vec<String>,
        sections: Vec<crate::fullscreen::ExecutionSection>,
        /// the live node is gone (reset/other session): the append is the
        /// honest stored snapshot, never claimed to be the latest source.
        snapshot_only: bool,
        /// The real call -> result envelope window (the same retained facts
        /// the collapsed card/Viewer consume). Missing sides stay `None`; the
        /// renderer never fabricates a duration.
        started_at: Option<f64>,
        finished_at: Option<f64>,
        /// The live node's typed terminal state, carried into the full-text
        /// reprint so failed/interrupted cards keep their real status instead
        /// of inferring one from localized `reason` text.
        failed: bool,
        unfinished: bool,
        error_name: Option<String>,
        error_code: Option<String>,
    },
    Marker(String),
    Step(u64),
    Generic {
        title: String,
        body: Option<String>,
        /// The structure-known display item, or None for chrome that must stay
        /// reachable regardless of `/display` (never inferred from text).
        item: Option<String>,
    },
    /// one TS-classified information row waiting for print-once commit.
    /// Unlike `Generic`, it keeps the `/display` item id so the row is
    /// re-evaluated against the CURRENT config immediately before printing
    /// (a preset switch while it is still pending must not leak it).
    Info {
        label: String,
        body: Option<String>,
        item: String,
        /// legacy no-hint role messages keep their original body inline in
        /// Verbose (previous behavior). TS-classified Info rows stay collapsed.
        body_visible: bool,
    },
    /// Manual shell execution block (dedicated node, NOT a tool card).
    /// Displays command, cwd, state, and terminal output (final-only,
    /// no simulated streaming). Identity is by executionId; upsert semantics
    /// ensure only one pending commit per execution (latest state wins).
    Shell {
        execution_id: String,
        command: String,
        cwd: String,
        state: String,
        stdout: Option<String>,
        stderr: Option<String>,
        exit_code: Option<i32>,
        signal: Option<String>,
        timed_out: Option<bool>,
        aborted: Option<bool>,
        sandbox: Option<serde_json::Value>,
        error_message: Option<String>,
        error_code: Option<String>,
        /// host-facts: background job id (explicit background receipt or
        /// promoted foreground result) — renders the moved-to-background hint.
        job_id: Option<String>,
    },
    /// Turn-end outcome block: projected from runtime/session
    /// `turn/end` reasons — the TUI never owns retry/backoff/rollback.
    /// `failed` is the official outcome classification (`error`/`max-tokens`)
    /// and drives the red tone; cancellation/block/unknown endpoints stay
    /// warning-toned so they are not mislabelled as failures.
    Error {
        missing_image: bool,
        text: String,
        failed: bool,
    },
    /// 空会话品牌屏（print-once，insert_before 语义 ——
    /// 落原生 scrollback 后随内容自然上移，永不重印、无残留）。Minimal 提交
    /// 路径消费；Fullscreen 走 `brand_cwd` 的空时间线 hero 渲染。
    Brand {
        cwd: Option<String>,
    },
}

impl PendingCommit {
    /// The `/display` item that owns this pending row, when configurable.
    /// Locked/always-visible rows (`user`, `assistant`, `compaction`) and
    /// non-configurable chrome return None. This is the single mapping used by
    /// the pending re-screen and the print-time defense; it never derives a
    /// class from title/body text.
    pub fn display_item(&self) -> Option<&str> {
        match self {
            PendingCommit::Thinking { .. } => Some("thinking"),
            PendingCommit::Tool { .. } | PendingCommit::ExpandedTool { .. } => Some("tools"),
            PendingCommit::Step(_) => Some("stepBoundary"),
            PendingCommit::Generic { item, .. } => item.as_deref(),
            PendingCommit::Info { item, .. } => Some(item.as_str()),
            // Locked or non-configurable rows: user/assistant/compaction/error/
            // brand/shell are never removed by a display-config change.
            PendingCommit::User(_)
            | PendingCommit::Assistant { .. }
            | PendingCommit::Marker(_)
            | PendingCommit::Shell { .. }
            | PendingCommit::Error { .. }
            | PendingCommit::Brand { .. } => None,
        }
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) enum PrintKey {
    Event(u32, PrintPart),
    Shell(String),
    Brand,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum PrintPart {
    User,
    Thinking,
    Assistant,
    Tool,
    Step,
    Info,
    Error,
    Marker(usize),
}

pub struct PendingRow {
    pub commit: PendingCommit,
    pub(crate) key: Option<PrintKey>,
}

/// An unknown-extension row retained while its `unknownFallback` item is off.
/// `pos` is the pending-insert position captured at retention time; `None`
/// means the row's original position crossed the committed frontier, so it can
/// only be appended prospectively (never reinserted into native history).
pub struct HiddenUnknown {
    pub(crate) row: PendingRow,
    pub(crate) pos: Option<usize>,
}

/// The latest Tool block Minimal committed in truncated form — the `/expand`
/// full-reprint recipe (scrollback is immutable; this is a reprint recipe,
/// not a second fact model). host-facts carries the render-only fields
/// (the failed card's raw deny reason and the promoted job id) so the
/// expanded card matches the truncated one.
#[derive(Clone)]
pub(crate) struct ExpandableTool {
    pub(crate) name: String,
    pub(crate) view: serde_json::Value,
    pub(crate) reason: Option<String>,
    pub(crate) promoted_job: Option<String>,
    /// the printed execution's presentation node id. `/expand` resolves it
    /// against the shared latest projection. `None` is the cold-replay case
    /// (no live node id), where the stored snapshot is the explicit fallback;
    /// a session reset clears this whole record instead of reprinting it.
    pub(crate) node_id: Option<u64>,
    /// this commit was truncated at print time (the old `/expand` case).
    pub(crate) truncated: bool,
    /// the session/generation the printed node belongs to. A same-id node
    /// from a later session is a DIFFERENT occurrence and is never targeted.
    pub(crate) session_id: Option<String>,
    pub(crate) generation: Option<u64>,
}

/// A branch-source row waiting for its child replay to finish.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PendingBranchNotice {
    /// Session announced by the same `chat_start` that requested the row.
    pub session_id: String,
    /// Last inherited-history seq the host replayed for this bind.
    pub through_seq: u32,
    pub source_id: String,
    pub source_title: Option<String>,
}

/// Live elapsed time and the durable timestamp used for the completed turn.
#[derive(Default)]
pub(super) struct TurnClock {
    /// Monotonic anchor for the running timer and whale animation.
    pub(super) started_at: Option<Instant>,
    /// Completed waits on a blocking card this turn.
    pub(super) wait_total: std::time::Duration,
    /// Active blocking-card wait. The displayed timer freezes at this point.
    pub(super) wait_started_at: Option<Instant>,
    /// Epoch milliseconds from the durable turn-start envelope.
    pub(super) event_started_at: Option<f64>,
}

/// The current host retry wait as projected in the status line.
#[derive(Default)]
pub(super) struct RetryState {
    pub(super) failure: Option<String>,
    pub(super) started_at: Option<Instant>,
    pub(super) attempt: Option<u32>,
    pub(super) max_attempts: Option<u32>,
}

pub struct TimelineModel {
    pub(crate) sheet: super::modal_sheet::SheetState,
    pub(super) config_saves: crate::instant_save::ConfigPreviews,
    pub(crate) team_panel: Option<super::team::TeamPanel>,
    pub(crate) team_open_requested: bool,
    /// The only Session Log-derived presentation model. Fullscreen renders its
    /// complete node index; Minimal consumes its semantic mutations and keeps
    /// only renderer state (committed cursor/pending/live viewport).
    pub(crate) presentation: PresentationModel,
    pub screen_mode: ScreenMode,
    /// effective `showTimeline` from the one TS display_config snapshot.
    /// Renderer preference only; the authoritative persisted value lives in
    /// the existing TS settings path.
    pub(crate) show_timeline: bool,
    /// user-level thinking default (`/thinking on|off`) mirrored
    /// from the one TS `display_config` snapshot. Not persisted here; applies
    /// to current and future Thinking nodes and to the Minimal live/print path.
    pub(crate) thinking_default: ThinkingDefault,
    /// Monotonic revision of the last `/thinking` command seen in
    /// `display_config.thinking.revision`. Only a newer revision (or a real
    /// default change) may clear manual fold pins; same-value snapshots from
    /// unrelated settings saves must leave them alone.
    pub(crate) thinking_revision: u64,
    /// rework: one pending `timeline-toggle` request produced only by a
    /// Fullscreen toggle against the ACTUAL current mode. The frame loop
    /// drains it exactly once; a session reset drops any unconsumed request
    /// (it belongs to the old projection). The host derives the next value
    /// from its own effective settings snapshot — this flag carries no value.
    pub(crate) pending_timeline_toggle: bool,
    pub(crate) settings_request_id: u64,
    pub(crate) timeline_request_id: Option<String>,
    /// rework: a host-confirmed Fullscreen enable whose rail is still
    /// blocked by the real renderer geometry. While armed, `notice_line`
    /// reports the current concrete blockers (width/turns/height) in the
    /// bottom bar; it is never a second preference or a success claim.
    pub(crate) timeline_rail_notice_armed: bool,
    pub(crate) fullscreen_alt_active: bool,
    pub(crate) mouse_capture_active: bool,
    /// Print-once blocks emitted to native scrollback (count only — the blocks
    /// themselves are not retained; the terminal owns the history).
    pub(crate) committed_count: u64,
    /// Pending commits (arrival order), drained by `ack_commits` only after
    /// every `insert_before` write succeeded.
    pub pending: Vec<PendingRow>,
    /// Latest Tool block that Minimal actually committed in truncated form.
    /// `/expand` and Ctrl+E append its full presenter rendering; scrollback is
    /// immutable, so this is a reprint recipe rather than a second fact model.
    pub(crate) last_expandable: Option<ExpandableTool>,
    /// Presentation-only print-once ledger: Tool node ids whose *interrupted*
    /// primary Minimal card was queued/committed (turn/end, or the replay of
    /// that typed fact). A late result can still join such a node; the shared
    /// model must update, but Minimal must not manufacture a second primary
    /// card. Normal result cards are never registered. This is not a message
    /// source; the session projection reset clears it with the rest.
    pub(crate) minimal_unfinished_card_ids: HashSet<u64>,
    /// Width used to prepare the print-once batch; ack must use the same
    /// physical-row budget when remembering its expandable tool.
    pub(crate) pending_render_width: std::cell::Cell<usize>,
    /// Index in `pending` at which a running tool or approval/question barrier
    /// begins. The settled prefix may still print; everything after it stays
    /// pending until the runtime interaction is resolved.
    pub(crate) frontier_barrier: Option<usize>,
    pub(crate) live: LiveAssistant,
    pub(crate) live_thinking: LiveThinking,
    pub(crate) tools: Vec<LiveTool>,
    /// Complete running-tool identity set; `tools` is only a bounded display
    /// list and may evict older live rows.
    pub(crate) running_tool_ids: HashSet<String>,
    pub(crate) anonymous_running_tools: usize,
    pub(crate) approvals: std::collections::VecDeque<PendingApproval>,
    pub(crate) approval_focus: usize,
    pub(crate) questions: Vec<PendingQuestion>,
    pub(crate) parked_plan_reviews: std::collections::VecDeque<super::plan_review::SavedFeedback>,
    pub(super) retry: RetryState,
    pub(super) turn_clock: TurnClock,
    /// 取消中提示。busy 取消手势置位，随 turn/end（或
    /// session 重置）复原——grace 窗口内状态行显示「取消中…」。
    pub(crate) cancelling: bool,
    /// 流式阶段面（两模式通用 —— Minimal 的 live/live_thinking
    /// 只在 minimal 渲染路径推进，Fullscreen 的 需要自己的 O(1)
    /// phase 信号；由共享 mutation 直接驱动）。
    pub(crate) streaming_thinking: bool,
    pub(crate) streaming_assistant: bool,
    /// The `ctx.commands` registry view; the completion menu.
    pub(crate) commands: Vec<CommandDesc>,
    pub(crate) unavailable_commands: Vec<String>,
    /// user-invocable native skills for the current Agent + cwd. This is
    /// completion data only; submit authority stays in the host.
    pub(crate) skills: Vec<SkillDesc>,
    pub(crate) menu: Option<CommandMenu>,
    pub(crate) command_menu_focused: bool,
    /// Byte range of the slash token currently being completed. Kept on the
    /// model (rather than `CommandMenu`) so existing registry DTO/test
    /// literals remain wire-compatible. The range is always on a UTF-8
    /// boundary and is replaced atomically, preserving prompt text/chips
    /// outside it.
    pub(crate) command_token_range: Option<(usize, usize)>,
    /// True when the menu belongs to a slash token inside an ordinary prompt.
    /// Inline Enter accepts the token only; it never submits the whole line.
    pub(crate) command_menu_inline: bool,
    /// slash-command MRU (most recent execution first, cap 20) — a
    /// tertiary sort key for the completion menu (grok SlashMru).
    pub(crate) command_mru: Vec<String>,
    /// Transient hint (e.g. unknown command); cleared on the next keystroke.
    /// carries the outcome face so `command_hint_line` can split
    /// ✓/⚠/✗/中性 — the outcome rides the TS `command_result`
    /// `outcome` field when present, else the emitting path classifies it.
    pub(crate) command_hint: Option<CommandHint>,
    pub(crate) status: AgentStatus,
    pub(crate) last_tool: Option<String>,
    pub unknown_count: u64,
    pub hidden_unknown: Vec<HiddenUnknown>,
    /// Number of oldest hidden generic nodes folded into the release summary
    /// marker (bounded retention; nothing is silently dropped).
    pub(crate) hidden_unknown_folded: usize,
    pub(crate) visibility: VisibilityConfig,
    /// Phase 2 配置域：`/display` / `/statusline` 就地浮层选择器（打开时键盘
    /// 优先路由到它，渲染为 frame 内浮层、关闭后 frame diff 自动恢复）。
    pub(crate) picker: Option<ConfigPicker>,
    /// `/rewind` 选择器列出 TS 从日志中读到的已结束回合。
    /// 每行对应一条有效的 `turn/end`，包括中止和出错的回合。
    /// Enter 进入确认，y 或 Enter 通过 `rewind-apply` 发回该行的截点。
    pub(crate) rewind_picker: Option<RewindPicker>,
    /// rewind picker 的鼠标命中几何（渲染层每帧重建；关闭即清除）。
    pub(crate) rewind_picker_hit: Option<crate::rewind_picker::RewindPickerHit>,
    /// `/resume` 会话选择浮层（阻塞弹层环同层；候选行 TS 折出，
    /// Enter emit `resume-apply`，由宿主的进程内切换执行——原 的「退出重启」已被进程内切换取代）。
    pub(crate) resume_picker: Option<ResumePicker>,
    /// resume picker 的鼠标命中几何（渲染层每帧重建；关闭即清除）。
    pub(crate) resume_picker_hit: Option<ResumePickerHit>,
    /// 载荷重推（`resume_picker`）保留了非空查询 → 用新 revision 重发一次
    /// `resume-search`。`apply()` 没有 action 出口，待办在这里落一次、由帧
    /// 循环顶部 `take_pending_resume_search` 消费。
    pub(crate) pending_resume_search: bool,
    /// On-demand `/resume` full-corpus load parked by a control-open that
    /// already sits on `全部` with rows still loading: the control handler has
    /// no action outlet, so it parks the request here and the frame loop emits
    /// one `resume-load-all` (same pattern as `pending_resume_search`).
    pub(crate) pending_resume_load_all: bool,
    /// 已结束 `/resume` 打开寿命的 snapshotId 墓碑（本进程已
    /// 结束寿命的最大 token；短期标量、非偏好）。RESUME_PICKER 臂据此把已
    /// 结束寿命的迟到帧整帧丢弃 —— 不能只依赖 TS 收到 close 的时序（TS 侧
    /// 的 destroy 登记对在飞异步构建同样有窗口）。`reset_session_projection`
    /// 刻意**不清**本字段：切会话（apply/reset）结束的旧寿命，其迟到帧同样
    /// 不得在新会话里重开面板；token 每帧单调递增，新寿命的 snapshotId 恒
    /// 大于墓碑、照常开层。
    pub(crate) resume_snapshot_tombstone: Option<u32>,
    /// `/login`：登录模态浮层（阻塞弹层环同层；`login_attempt` 全量
    /// 快照驱动 listing/prompting/waiting_browser/completing 相位，revision
    /// 过期帧整帧丢弃；掩码 secret 输入缓冲是模态本地状态，绝不进
    /// composer）。
    pub(crate) login: Option<crate::login_picker::LoginModal>,
    /// `/login`：登录浮层的鼠标命中几何（渲染层每帧重建；关闭即清除）。
    pub(crate) login_picker_hit: Option<crate::login_picker::LoginPickerHit>,
    /// `/settings` view and draft. Host snapshots supply the saved values.
    pub(crate) settings_picker: Option<SettingsPicker>,
    pub(crate) settings_page: crate::settings_picker::SettingsPage,
    pub(crate) default_agent_preset: crate::settings_picker::DefaultPreset,
    pub(crate) default_preset_identity: Option<(String, serde_json::Value)>,
    /// settings picker 的鼠标命中几何（渲染层每帧重建；关闭即清除）。
    pub(crate) settings_picker_hit: Option<SettingsPickerHit>,
    /// 回合导航：`/jump` 跳转浮层（同层就地浮层；行面 Rust 投影折出，
    /// Enter 本地跳转回合组头，无 TuiAction 外发）。
    pub(crate) jump_picker: Option<JumpPicker>,
    /// reader state captured when `/jump` opened, restored on Esc.
    pub(crate) jump_restore: Option<(
        Option<u64>,
        Option<crate::fullscreen::StableAnchor>,
        bool,
        usize,
    )>,
    /// Status 条目预览（picker 打开期间的导航即所见；关闭即还原 effective）。
    pub(crate) preview_status_items: Option<HashMap<String, bool>>,
    /// 快捷键速查模态（Ctrl+X / Ctrl+. 打开，Esc/再按关闭）。
    pub(crate) shortcuts: ShortcutsModel,
    pub(crate) shortcuts_open: bool,
    /// effective display preset（`display_config` 回推； Fullscreen 消费）。
    pub(crate) display_preset: Option<String>,
    pub(crate) theme: crate::theme::ThemeId,
    pub(crate) rendered_theme: crate::theme::ThemeId,
    /// effective display items 快照（Fullscreen 消费；Minimal 仅用
    /// `minimal` 映射）。
    pub(crate) display_items: HashMap<String, bool>,
    /// effective status-line 条目选择（`status_config` 回推；默认合同 §6）。
    pub(crate) status_items: HashMap<String, bool>,
    /// current status snapshot lane（revision 单调，旧不覆盖新）。
    pub(crate) status_snapshot: Option<StatusSnapshot>,
    pub(super) result: Option<ResultReceipt>,
    pub(crate) resume_loading: Option<(CommandHint, Instant)>,
    pub(super) pending_results: std::collections::VecDeque<ResultReceipt>,
    pub(crate) result_detail: Option<ResultDetail>,
    /// `/usage` 只读面板（打开时接管键盘；Esc 关闭）。
    pub(crate) usage_modal: Option<crate::usage_view::UsageModal>,
    /// 最近一次鼠标移动的终端坐标：快照/布局刷新时据此核对悬停是否仍命中。
    pub(crate) status_last_mouse: Option<(u16, u16)>,
    pub(crate) current_turn: u64,
    pub(crate) current_step: u64,
    /// Highest durable presentation seq actually applied to this model, PER
    /// SESSION ACCOUNT. Keyed by the applied event's session
    /// address — falling back to the projection identity (`session_id`,
    /// learned from `session_reset`/`chat_start`), then to the bootstrap key
    /// before any identity is known (same account semantics as the ingress
    /// watermark map, bridge.rs `account_of`). Ingress may have accepted more
    /// events than the model has seen when a bounded queue overflows; resync
    /// therefore replays from this watermark. `applied_seq()` reads the
    /// CURRENT identity's account only, so a mis-addressed booking can never
    /// move the visible watermark across sessions.
    pub(crate) last_applied_seq: HashMap<Option<String>, u32>,
    /// grok global quit (Ctrl+Q double-press 1000ms): the first press arms
    /// and shows "再按一次退出", the second press within the window quits.
    /// Any other key or the timeout disarms.
    pub(crate) quit_confirm_armed: Option<Instant>,
    pub(crate) rewind_esc_armed: Option<Instant>,
    pub(crate) is_side_pane: bool,
    /// grok blocking-card Esc ladder: the keyboard is parked back in the
    /// Timeline/scrollback while the card stays pending on screen; Tab hands
    /// the keyboard back to the card.
    pub(crate) approval_parked: bool,
    /// grok Ctrl+M multiline input mode: off (default) = Enter sends /
    /// Shift+Enter newline; on = Enter newline / Shift+Enter sends.
    pub(crate) multiline: bool,
    /// Recent delivered human messages from the current Session Log, newest last.
    /// Rebuilt on full replay, with consecutive duplicates collapsed.
    pub(crate) prompt_history: Vec<String>,
    pub(super) shell_history_ids: HashSet<String>,
    /// active ↑ history-browse position (index into `prompt_history`),
    /// the recalled text filling the composer while it is set. Cleared with
    /// the history it indexes.
    pub(crate) history_browse: Option<usize>,
    /// `!` shell input mode — active while the draft starts with `!`.
    /// Derived on every composer keystroke (`update_command_menu`); cleared
    /// with the draft (Ctrl+C / Esc-clear) so the indicator never outlives
    /// the input that armed it.
    pub(crate) shell_mode: bool,
    /// the local shell completion menu (PATH command names / cwd paths).
    /// Mutually exclusive with the slash `menu` (draft prefix decides).
    pub(crate) shell_menu: Option<ShellMenu>,
    pub(crate) side_chat: super::side_chat::SideDrawer,
    pub(crate) user_terminal: super::user_terminal::UserTerminalSurface,
    /// Height of the Minimal viewport on the primary screen while the user terminal owns the alternate screen.
    pub(crate) user_terminal_primary_height: Option<u16>,
    /// the DSH session cwd (`chat_start` control payload, presentation
    /// string only). Base for local path completion; absent →
    /// the process cwd (same process under the in-process binding).
    pub(crate) session_cwd: Option<String>,
    /// 会话标题（`chat_start.title`，TS 折自 Session
    /// Log 的 `session/title`；仅呈现，缺省回退 sessionId）。
    pub(crate) session_title: Option<String>,
    /// The doctor page stays suspended while its selected MCP server is open.
    pub(crate) doctor: Option<super::diagnostics::DoctorPage>,
    pub(crate) mcp: Option<super::diagnostics::McpPage>,
    pub(crate) doctor_attention: Vec<(String, String)>,
    pub(crate) doctor_host: Vec<(String, String)>,
    /// `PATH` snapshot for command-name completion (process env at
    /// construction; tests inject a fixture instead of touching the env).
    pub(crate) path_env: Option<String>,
    /// image chips alive in the composer draft, in insertion order.
    /// Each holds the ENCODED bytes (canonical base64) destined for the
    /// `submit` action; a chip whose textarea element is gone (edit/clear)
    /// is dropped by `sync_image_chips` — never submitted.
    pub(crate) image_chips: Vec<ImageChip>,
    pub(crate) reading_overlays: Vec<Rect>,
    pub(crate) reading_status: Option<Rect>,
    pub(crate) draft_instance: u64,
    pub(crate) history_epoch: u64,
    pub(crate) caret_revision: u64,
    pub(crate) reference_chips: Vec<super::composer_references::ComposerReference>,
    /// runtime image admission limits (`chat_start` `imageLimits`
    /// DTO; no preflight when absent).
    pub(crate) image_limits: ImageLimits,
    /// monotonic `[Image #N]` counter (never recycled within one
    /// prompt lifetime; reset when the composer empties on submit/clear).
    pub(crate) image_counter: usize,
    /// transient composer notice for paste outcomes (probe failure,
    /// quota/rejection, degraded clipboard) — visible, never silent
    /// auto-expires after `PASTE_NOTICE_TTL`.
    pub(crate) paste_notice: Option<(String, Instant)>,
    /// short-lived, non-persistent feedback for mode/availability guards
    /// (never a message or a saved-state claim). Same hint row as paste notices.
    pub(crate) transient_notice: Option<(String, Instant)>,
    /// 最近一帧 composer 文本区（render_composer_block 写
    /// 入）——鼠标事件按它判定「点在 composer 内」并换算 textarea 坐标。渲染
    /// 期写入、事件期只读，用 Cell 免去跨 render 闭包的可变借用。
    pub(crate) composer_ta_rect: std::cell::Cell<Option<Rect>>,
    /// 最近一帧 composer 整块（含边框与框内呼吸留白）。Minimal 的队列
    /// 浮层与 transcript 需要停在**上边框**，不能按 textarea 顶部倒推，
    /// 否则会把框内留白/边框算进去。
    pub(crate) composer_block_rect: std::cell::Cell<Option<Rect>>,
    /// 鲸尾动画 PNG 由作者使用 AI 工具生成导出，随仓库以 Apache-2.0 提供。
    /// 终端能力在
    /// 构造时按 `TerminalEnv` 固定；图像发送/placement 状态与动画兜底时钟
    /// 属纯呈现，不随会话投影重置。
    pub(crate) whale: crate::whale::WhaleTail,
    /// Latest terminal geometry, shared by modal rendering and input routing.
    pub(crate) terminal_area: Option<Rect>,
    /// Minimal 上一帧是否占用了整屏 inline viewport（选择模态或 `Ctrl+X` 速查，
    /// 见 `full_area_overlay_open`）。关闭后下一帧先经 diff 擦除浮层、再收回
    /// live 高度。
    pub(crate) minimal_modal_active: bool,
    /// 待发通知（mutation 落模型时置位、事件循环排水时
    /// 经转义序列出口写出并清空）——事件驱动，无周期重绘。
    pub(crate) notify_pending: Vec<crate::notify::NotifyEvent>,
    /// 当前 exact-route 图片能力（`model_detail` 控制事件；composer gate
    /// 数据源）。缺失/未知 → 'unknown'（fail-closed）。
    pub(crate) model_capability: String,
    /// `/model` picker overlay（打开时键盘优先路由到它）。
    pub(crate) model_picker: Option<ModelPicker>,
    pub(crate) pending_model_apply: Option<TuiAction>,
    /// model picker 的鼠标命中几何（渲染层每帧重建；关闭即清除）。
    pub(crate) model_picker_hit: Option<crate::model_picker::ModelPickerHit>,
    /// `/permission` picker overlay。
    pub(crate) permission_picker: Option<PermissionPicker>,
    pub(crate) agent_preset: Option<crate::preset_picker::AgentPresetBadge>,
    pub(crate) closed_diff_revision: Option<u32>,
    pub(crate) diff_picker: Option<crate::diff_picker::DiffPickerSheet>,
    pub(crate) terminal_env: crate::terminal_env::TerminalEnv,
    pub(crate) preset_picker: Option<crate::preset_picker::PresetPicker>,
    pub(crate) preset_picker_hit: Vec<(usize, Rect)>,
    /// Shift+Tab 权限模式循环环（`permission_presets`
    /// 控制事件数据面；环内跳 custom，危险预设走既有双 Enter 确认面）。
    pub(crate) permission_ring: Option<PermissionRing>,
    /// 空会话品牌 hero（`chat_start` + 空会话置位；cwd
    /// 数据源）。Fullscreen 空时间线渲染 hero；Minimal 以 print-once 提交块
    /// 落 scrollback（insert_before 语义，自然上移不留残留）。
    pub(crate) brand_cwd: Option<String>,
    /// non-durable DSH Inbox/local-admission projection and panel.
    pub(crate) submission_queue: SubmissionQueue,
    /// （Grok PromptMode:EditingQueued 同构）：队列行级编辑
    /// 态 —— composer 正在编辑某条队列条目（id + 原文）。Enter 保存为
    /// `queue-edit-sync` 逐键写回；Enter/Esc 结束并保留修改；会话重置/
    /// 条目消失即退出。
    pub(crate) queue_editing: Option<QueueEditState>,
    /// Identity + sequence of the last finished live edit. The host's write
    /// receipt may arrive after Esc/Enter already restored the composer;
    /// keeping the final sequence lets Rust accept that one result and ignore
    /// late `gone` controls from older keystrokes.
    pub(crate) queue_edit_receipt: Option<QueueEditReceipt>,
    /// Process-wide monotonic write sequence for queue edits. Starting each
    /// edit above the previous one prevents a late result from an earlier edit
    /// of the same row from colliding with a fresh edit's sequence.
    pub(crate) queue_edit_seq: u32,
    /// 缺陷修复：队列编辑回装前的 composer 精确快照（无条件捕获 ——
    /// 空草稿也是状态：「还原为空」）。编辑取消或退出时恢复这份快照。
    pub(crate) queue_edit_restore: Option<DraftStash>,
    /// TS `queue_edit_load` 控制事件落地的待回装编辑（帧循环顶部
    /// 消费，textarea 只在 run loop 可达）。Bounded newest-last: if the latest
    /// target is no longer editable, the last still-valid user intent wins.
    pub(crate) pending_queue_edit_load: Vec<(String, String)>,
    /// 编辑中条目已从队列消失（快照不含该 id）→ 帧循环顶部退出
    /// 编辑并还原 stash（Grok cancel_editing_queued_for_lost_row 同语义）。
    pub(crate) pending_queue_edit_exit: bool,
    /// cursor-aware official file-reference completion projection.
    pub(crate) file_references: FileReferenceMenu,
    /// `/copy` control requests are converted to an exact-text action
    /// after the control batch is applied.：扩展为范围
    /// 请求 —— 最近 Assistant 回复（无参）或第 N 回合全文（`/copy <N>`）。
    pub(crate) copy_request: Option<CopyRequest>,
    /// fork 来源链（immutable header id + 父会话标题，
    /// TS 经 chat_start 载荷推送）。仅呈现：Fullscreen 页头的 dim lineage 段。
    pub(crate) parent_session: Option<String>,
    pub(crate) parent_title: Option<String>,
    /// a branch creation asked for the one-time来源行. It is
    /// appended only once the child's inherited-history replay has reached
    /// the seq the host announced in `chat_start.replayThroughSeq`, so
    /// split replays and resync snapshots still place it after the history.
    /// The session id binds it to the child: a switch/reset drops it, and a
    /// reopened session carries no flag at all.
    pub(crate) pending_branch_notice: Option<PendingBranchNotice>,
    /// 提交/草稿恢复域：pending text/image/shell 副本、rejected 草稿队列、
    /// per-session 草稿 stash与 sessionSwitch 换装，连同它们的
    /// revision/epoch 上下文。九个领域字段只由 [`SubmissionRecovery`] 模块及
    /// 其私有子模块修改；`TimelineModel` 只声明这一个状态字段，其它模块通过
    /// 模块的小准入/回执/消费方法协作。
    pub(crate) recovery: SubmissionRecovery,
    pub(crate) resume_pending: bool,
    pub(crate) resume_target: Option<crate::bridge::DisplayWindow>,
    /// Unit 5B: the window whose optimistic viewport is on screen, while the
    /// real resume + full hydration run behind it. `Some` means "the visible
    /// timeline is a checkpoint preview": the durable watermark is NOT
    /// advanced, Minimal is never printed from it, and the first real
    /// `session_reset` for this window (or a rollback/close) replaces it
    /// wholesale. Nothing here is a second message authority — the preview
    /// rows are the already-projected tail of the same log and the Session Log
    /// stays the sole source.
    pub(crate) preview_window: Option<crate::bridge::DisplayWindow>,
    /// Unit 5B: true only while folding preview frames. The presentation rows
    /// are built exactly as the real replay would build them, but no durable
    /// bookkeeping moves — the applied-seq watermark and the composer's ↑
    /// history belong to the real hydration, which runs right behind the
    /// preview. A preview must never leave a state the replay then duplicates.
    pub(crate) preview_fold: bool,
    pub(crate) reading_positions: crate::tui::history_cache::ReadingPositions,
    pub(crate) brand_replay_through: Option<u32>,
    /// input-ship lock, the Rust half of the
    /// freeze contract (`docs/architecture.md#会话交接与恢复`
    /// §freeze-input: 「Rust 收到 blocking
    /// control，所有新 prompt/image/model-apply/Shell/branch action fail
    /// closed」). While `Some` and alive, the composer stays EDITABLE (typing,
    /// paste, Esc, history) but submit-class Enter keeps the draft (no clear,
    /// no action) and re-arms the localized switching hint.
    ///
    /// Release contract / anti-deadlock (requirement): a HOST lock
    /// (`request_id: Some`) is released only by the matching `input_unlock`
    /// control — never by a foreign id. A LOCAL latch (`request_id: None`,
    /// armed at a fork/rewind action emit to close the action round-trip
    /// window) self-heals at its short deadline. Additionally every natural
    /// "the surface state this lock was protecting has been replaced wholesale"
    /// control — `session_reset`, `chat_start`, `resume_complete` — clears ANY
    /// lock unconditionally: those only ever arrive from the transition's own
    /// rebind batch (settle: the lock's purpose is fulfilled) or a fresh
    /// process/boot (an in-process napi host crash kills the whole process, so
    /// a live lock can never survive into a rebooted TUI). Together with
    /// `unlock` + deadline there is no path where a lock outlives every
    /// possible release control.
    pub(crate) input_lock: Option<InputLockState>,
    /// pending input ship after
    /// Enter on a registry command whose DTO declares `takesOverInput`
    /// (extensibility — no Rust-side command-name subset). The command
    /// handler is about to open a modal or start a transition; keys typed in
    /// the window before the owning surface opens are BUFFERED here instead
    /// of landing in the composer (the deterministic swallow the ruled
    /// cannot count CLEAN). Resolved by the first of:
    /// - `resume_picker` opens → buffer flushes into the picker search;
    /// - `input_lock` arrives (transition started) → held, flushes into the
    ///   composer at unlock (survives the session switch);
    /// - any other modal-opening control → flush verbatim into the composer
    ///   (text waits behind the modal — zero loss);
    /// - deadline (host dead or rejected with no control) → composer.
    pub(crate) pending_input_ownership: Option<PendingInputOwnership>,
    /// Outbox for the pending-ownership → resume-picker-search flush (same
    /// pattern as `pending_resume_search`): the control handler cannot push
    /// actions, so it parks the text here; the frame loop drains it into the
    /// picker and emits one `resume-search`.
    pub(crate) pending_picker_query: Option<String>,
    /// （取代 的 ghost 采纳步骤）：`/fork
    /// <指令>` 成功进入子会话后要直接落到输入框的文本。session_reset 的
    /// `draftPrefill` 载荷携带它（文本 = `/fork <text>` 指令，或 TS i18n
    /// 「继续自 回合 N」）。帧循环把它写进 composer 成为真实、可编辑、未发送
    /// 的草稿：不显示灰色待接受建议，不自动发送，草稿非空时不覆盖。
    pub(crate) pending_draft_prefill: Option<String>,
    /// Shell lifecycle blocks in the timeline, keyed by executionId.
    /// Each block tracks the latest state and seq for latest-wins display.
    pub shell_blocks: std::collections::HashMap<String, ShellBlock>,
    /// executionIds that have already been committed to scrollback
    /// (terminal state pushed to pending and acked). Prevents duplicate
    /// commits from repeated/older-seq terminal events.
    ///
    /// Bounded (cap 256) + ordered (VecDeque): once a terminal shell has
    /// been committed, the live block is removed from `shell_blocks`, so
    /// this is the only record that the execution existed. The cap is a
    /// safety bound — a single shell execution can't be re-committed more
    /// than once, so the set only grows until it hits the cap. We evict the
    /// oldest entry on overflow (still a valid "I've seen this" record, just
    /// not for the oldest entries; those are so old that any re-sent
    /// terminal event is already covered by the durable watermark).
    ///
    /// `HashSet` semantics are preserved via a companion lookup set, so
    /// `contains` is O(1).
    pub shell_committed: std::collections::VecDeque<String>,
    pub shell_committed_lookup: std::collections::HashSet<String>,
    /// messageId values from shell lifecycle events that carry
    /// `noticeDelivery`. Used for user_message suppression: when a
    /// `user_message` event's payload id matches one of these, the User
    /// bubble is NOT created (but the seq/watermark still advances).
    pub shell_notice_message_ids: std::collections::HashSet<String>,
    /// the open `compaction/start` id (Minimal view). The Minimal renderer
    /// prints no pending row; the slot only gates the orphan marker at
    /// `session/end-seed` (a seed without an open compaction prints nothing).
    /// Cleared by the MATCHED `compaction/end` (success or failure) — a
    /// mismatched/orphan end neither prints nor clears (the id-blind
    /// clearing/blaming was dropped).
    pub(crate) minimal_compaction_pending: Option<String>,
    /// Native write acknowledgements, kept by session for this process.
    pub(crate) minimal_printed:
        std::collections::HashMap<Option<String>, std::collections::HashSet<PrintKey>>,
    /// A durable event's output positions while its fold runs.
    pub(crate) minimal_emission: Option<(u32, usize)>,
    /// `/transcript` 全量转写请求（Minimal 逃逸面）。控制事件置位，
    /// `render_normal_frame` 消费（写路径在帧管线内，print-once 有界分块）。
    pub(crate) transcript_pending: bool,
    /// 启动模式只应用一次（进程首个 chat_start 携带
    /// `startupScreenMode` 时）。会话内 fork/rewind/resume 重入不重放 ——
    /// 启动模式是进程级偏好，不是会话切换指令（Rust 侧模式本就跨重绑保留）。
    pub(crate) startup_mode_applied: bool,
    /// process-live work surfaces. These values never enter the durable
    /// presentation fold or the Minimal committed frontier.
    pub(crate) work_surface_fence: WorkSurfaceFence,
    pub(crate) work_surface_error: Option<WorkSurfaceError>,
    pub(crate) transcript: Option<ChildTranscript>,
    pub(crate) transcript_open: bool,
    pub(crate) session_id: Option<String>,
    pub(crate) instance: Option<String>,
    pub(crate) generation: Option<u64>,
    pub dirty: bool,
}

pub(crate) struct ChildTranscript {
    pub(crate) opener: Option<super::composer_references::DraftKey>,
    pub(crate) opening: u64,
    pub(crate) child_session_id: String,
    pub(crate) label: Option<String>,
    pub(crate) activity: String,
    pub(crate) mode: String,
    /// 子会话 model 标签（从子事件 request 元数据推导；无数
    /// 据省略）。
    pub(crate) model_label: Option<String>,
    pub(crate) revision: u64,
    pub(crate) model: PresentationModel,
}

/// state of the input-ship lock (see the
/// `input_lock` field doc on [`TimelineModel`] for the full contract).
#[derive(Debug, Clone)]
pub struct InputLockState {
    /// `Some` = host lock opened by an `input_lock` control; released only by
    /// the matching `input_unlock`. `None` = local latch armed at a fork/
    /// rewind action emit; released by any unlock/natural control/deadline.
    pub request_id: Option<String>,
    /// `Some` = self-heal deadline (local latches only — host locks never
    /// expire; they are closed by explicit or natural controls).
    pub deadline: Option<Instant>,
}

/// The pending handoff is either still waiting for its owning surface, or has
/// been resolved back to the composer. Keeping this distinction separate from
/// the deadline prevents a resolved buffer from being adopted by a later
/// picker before the frame-top composer replay runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PendingInputState {
    AwaitingOwner,
    ReturnToComposer,
}

/// buffered keys after Enter on a `takesOverInput`
/// command (see the `pending_input_ownership` field doc).
#[derive(Debug, Clone)]
pub struct PendingInputOwnership {
    /// Session/generation captured when the command was submitted. A picker
    /// from a different surface identity cannot adopt this buffer.
    pub session_id: Option<String>,
    pub generation: Option<u64>,
    /// Exact key sequence typed since the command Enter. Keeping
    /// Backspace/Enter/arrows and modifier-bearing edits here prevents them
    /// from being silently lost while the owner is opening.
    pub keys: Vec<KeyEvent>,
    /// Self-heal deadline: if no owning control arrives in time, the buffer
    /// returns verbatim to the composer. Only meaningful while unresolved.
    pub deadline: Instant,
    /// The `input_lock` arrived: hold the buffer until the lock releases, so
    /// the text lands in the composer of whichever session the transition
    /// settles into (after the session-switch draft swap consumed).
    pub flush_on_unlock: bool,
    /// Lifecycle disposition. `ReturnToComposer` is sticky until the frame
    /// top consumes the exact key sequence; a later picker cannot adopt it.
    pub state: PendingInputState,
}

/// one image attached to the composer draft as an atomic
/// `[Image #N]` chip. `element_id` ties the metadata to the live textarea
/// element; the encoded bytes stay in memory until submit (grok keeps the
/// same shape — dsh-build hands them to DSH admission at submit time instead
/// of staging files itself).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageChip {
    pub(crate) order: Option<u32>,
    pub element_id: ElementId,
    pub display_number: usize,
    /// Zero-based occurrence of this chip's placeholder in the submitted
    /// text, when the producer supplied one. Recovery uses it to bind the
    /// real anchor even when the text contains a literal `[Image #N]`.
    pub token_ordinal: Option<usize>,
    pub media_type: String,
    /// Canonical base64 of the encoded image bytes (TuiAction `data`).
    pub data_b64: Arc<str>,
    pub(crate) preview: Option<Arc<super::submission_recovery::PreviewFile>>,
    pub name: Option<String>,
}

/// 队列行级编辑态（Grok `PromptMode:EditingQueued`
/// 同构的最小投影：行 id + 原文快照；保存/取消的落点判定只依赖这两项）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueEditState {
    /// The queue row being edited (TS `submissionId` namespace).
    pub id: String,
    /// Row text when editing started. The final write is marked
    /// `final-changed` only when the user's net text differs from it, so an
    /// untouched edit gets a host receipt but no false "updated" toast.
    pub original: String,
    /// Last text already written back to the real queue row. The frame loop
    /// emits one `queue-edit-sync` per change; this prevents a duplicate
    /// durable splice for an unchanged composer.
    pub last_synced: String,
    /// Monotonic sequence of this edit's writes. The host echoes it in
    /// `queue_edit_sync_result`; a late result from an older keystroke must not
    /// overwrite a newer success or error.
    pub last_seq: u32,
    /// Consecutive frame-top checks that the row was present but not editable.
    /// A staged handoff briefly publishes `preparing` before the same row is
    /// re-inserted as an editable Inbox `next-turn`; one frame of grace avoids
    /// cancelling that edit while still exiting on a persistent claim.
    pub unavailable_frames: u8,
}

/// Identity + sequence of the last finished live edit, retained until its final
/// host receipt arrives (the composer is already restored by then). Only a real
/// write error is worth a notice; a consumed row (`taken`/`gone`) is the normal
/// send the user already saw, so the receipt only fences late results.
#[derive(Debug, Clone)]
pub struct QueueEditReceipt {
    pub id: String,
    pub seq: u32,
}

/// What a live-tail entry is (the renderer styles per kind).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveTailKind {
    WorkSurface,
    Thinking,
    Assistant,
    Tool,
    Retrying,
    Approval,
    Question,
    /// ②: queued prompt optimistic echo (user bubble, dim).
    QueuedSubmit,
}

/// One picker row: create a fresh session, or resume a persisted one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickerItem {
    New,
    Session {
        session_id: String,
        cwd: Option<String>,
        created_at: Option<u64>,
        title: Option<String>,
        parent_session: Option<String>,
    },
}

/// TUI phase: the startup picker, or the chat timeline.
pub enum TuiMode {
    Picker(PickerModel),
    Chat(TimelineModel),
}
impl SharedState {
    pub fn new() -> Self {
        Self {
            ingress: Arc::new(Mutex::new(Ingress::new())),
            sink: Arc::new(Mutex::new(ActionSink::new())),
            quit_requested: AtomicBool::new(false),
            ui_stopped: AtomicBool::new(false),
            clipboard: ClipboardSourceHandle(Arc::new(crate::clipboard::OsClipboardSource)),
            paste_probe_rx: Mutex::new(None),
            history_cache: Arc::new(Mutex::new(
                crate::tui::history_cache::HistoryCache::with_defaults(),
            )),
            tui_snapshot: Mutex::new(TuiSnapshot::default()),
            content_request: AtomicBool::new(false),
            history_tracking: Arc::new(Mutex::new(None)),
        }
    }

    /// swap the clipboard backend (tests inject a fixture source).
    pub fn set_clipboard_source(&mut self, source: Arc<dyn crate::clipboard::ClipboardSource>) {
        self.clipboard = ClipboardSourceHandle(source);
    }
}

impl SharedState {
    pub(crate) fn start_paste_probe(&self, model: &TimelineModel, target: PasteProbeTarget) {
        let receiver = crate::clipboard::spawn_probe(self.clipboard.0.clone());
        *self.paste_probe_rx.lock().unwrap() = Some(PendingPasteProbe {
            receiver,
            target,
            instance: model.instance.clone(),
            draft_instance: model.draft_instance,
            draft_revision: model.recovery.edit_revision(),
            picker: model.keyboard_sheet(),
            session_id: model.session_id.clone(),
            generation: model.generation,
        });
    }
}

impl PendingPasteProbe {
    pub fn apply(
        &self,
        textarea: &mut TextArea,
        model: &mut TimelineModel,
        outcome: PasteProbeOutcome,
    ) {
        if self.session_id != model.session_id
            || self.generation != model.generation
            || self.instance != model.instance
            || self.draft_instance != model.draft_instance
        {
            return;
        }
        match &self.target {
            PasteProbeTarget::ViewerSearch => {
                if !model.card_keyboard()
                    && let PasteProbeOutcome::Text(text) = outcome
                {
                    super::paste::handle_routed_paste(
                        super::ui_runtime::UiSurface::Reader,
                        &text,
                        textarea,
                        model,
                    );
                }
            }
            PasteProbeTarget::FreeformQuestion(target) => {
                if let PasteProbeOutcome::Text(text) = outcome
                    && let Some(question) = model.active_freeform_question()
                    && question
                        .paste_target
                        .as_ref()
                        .is_some_and(|current| Arc::ptr_eq(current, target))
                {
                    question.paste_freeform(&text);
                    model.dirty = true;
                }
            }
            PasteProbeTarget::ReplaceImage(request) => {
                if self.draft_revision == model.recovery.edit_revision()
                    && model.keyboard_sheet().is_none()
                    && !model.card_keyboard()
                    && composer_owns_text_input(model)
                {
                    model.replace_input_probe(request, outcome);
                }
            }
            PasteProbeTarget::ComposerOrPicker => {
                if model.input_actions_open() {
                    return;
                }
                if self.picker != model.keyboard_sheet() {
                    return;
                }
                if self.picker.is_none() && self.draft_revision != model.recovery.edit_revision() {
                    model.set_paste_notice(tr(k::PASTE_DRAFT_CHANGED));
                    return;
                }
                if !model.card_keyboard() || model.selection_modal_open() {
                    apply_paste_probe(textarea, model, outcome);
                }
            }
        }
    }
}

impl Default for SharedState {
    fn default() -> Self {
        Self::new()
    }
}
/// `copy_request` 控制事件的复制范围 —— 无参 =
/// 最近 Assistant 回复；`Turn(n)` = 第 n 回合全文（`/copy <N>`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyRequest {
    LatestAssistant,
    Turn(u64),
}

/// A complete editable draft. The manual stash, queue edit and submission
/// each own their snapshot independently.
#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct DraftStash {
    pub text: String,
    pub(crate) references: super::composer_references::SavedReferences,
    pub chips: Vec<(std::ops::Range<usize>, ImageChip)>,
    pub(crate) paste_ranges: Vec<std::ops::Range<usize>>,
    pub(crate) selection: Option<std::ops::Range<usize>>,
    pub cursor: usize,
}

impl std::fmt::Debug for ClipboardSourceHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ClipboardSource(handle)")
    }
}

pub(crate) const MAX_HIDDEN_UNKNOWN: usize = 512;

/// Frame pacing while streaming (≈30 fps).
pub(crate) const FRAME_INTERVAL: Duration = Duration::from_millis(33);

/// Input poll budget per loop iteration.
pub(crate) const POLL_INTERVAL: Duration = Duration::from_millis(16);

/// grok global quit: Ctrl+Q double-press confirmation window.
pub(crate) const QUIT_CONFIRM_WINDOW: Duration = Duration::from_millis(1000);

/// Local latch self-heal deadline (closes the action→host→control round-trip
/// window after a fork/rewind emit). Never overrides a held host lock.
pub(crate) const LOCAL_INPUT_LATCH_WINDOW: Duration = Duration::from_millis(400);

/// Pending-ownership backstop: with no control at all (host dead / command
/// rejected) buffered keys return to the composer; while an input lock is
/// held the deadline is voided (zero-loss is deadline-independent).
pub(crate) const PENDING_OWNERSHIP_BACKSTOP: Duration = Duration::from_millis(5000);

/// Prompt-history retention cap (↑ history browse source; newest last).
pub(crate) const PROMPT_HISTORY_CAP: usize = 50;

/// paste-chip thresholds (grok values @ d71f6e0): a paste at/above the
/// line threshold (or larger than the byte threshold) folds into one atomic
/// `[Pasted: …]` element; smaller pastes insert inline.
pub(crate) const PASTE_CHIP_MIN_LINES: usize = 4;

pub(crate) const PASTE_CHIP_BYTES: usize = 10_000;

/// `/transcript` print-once 的分块行数（每块一次 insert_before，
/// 上限化单块缓冲；Grok `insert_committed` 的 per-block 形态对齐）。
pub(crate) const TRANSCRIPT_CHUNK_LINES: usize = 1024;

/// A paste/composer notice (quota, rejection, probe failure) lives for this
/// long on the hint row, then disappears lazily.
pub(crate) const PASTE_NOTICE_TTL: Duration = Duration::from_secs(4);

pub(crate) const KIND_PASTE: ElementKind = ElementKind(1);
pub(crate) const KIND_IMAGE: ElementKind = ElementKind(3);

impl TimelineModel {
    pub(crate) fn orca_hooks_active(&self) -> bool {
        self.status_snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.values.get(crate::dto::ORCA_HOOKS_ACTIVE))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
    }

    pub fn terminal_env(&self) -> crate::terminal_env::TerminalEnv {
        self.terminal_env
    }

    pub fn set_terminal_env(&mut self, env: crate::terminal_env::TerminalEnv) {
        self.terminal_env = env;
        self.presentation.orca = env.orca;
    }
}
