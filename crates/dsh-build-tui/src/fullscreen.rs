//! Phase 2 Fullscreen timeline domain.
//!
//! The Session Log remains authoritative. This module keeps a lightweight,
//! derived node index plus viewport-local rendered rows; it never writes back
//! to the log and never participates in Minimal's committed frontier.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::dto::{
    DisplayHint, PresentationEvent, TurnTokenUsage, kind, payload_str, payload_text,
    payload_thinking, payload_turn_decode_stats, payload_turn_usage, payload_u64,
};
use crate::i18n::{k, tr, tw};
use crate::status::ThinkingDefault;
use crate::tui::{
    ShellBlock, ToolDisplay, ToolFacts, ToolTarget, markdown_with_width, presented_document,
    split_line_breaks, theme, tool_view_is_aggregatable, wrap_markdown_line,
};
use crate::work_surfaces::{TodoItem, TodoModel, is_turn_start, parse_todo};

pub(crate) mod read;
mod reader;
pub use reader::BlockViewer;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReaderPanel {
    Fixed,
    Fit,
    ParkedCard,
}

const CACHE_PAGES: usize = 3;
/// Left focus gutter on every timeline row (one display column). The selected
/// row paints the Grok `selection_bar` glyph there, so Timeline focus stays
/// legible without hue or a 24-bit fill (20261101T071556). The
/// gutter lives in the body, never in the independent turn/scroll rail.
const SELECTION_GUTTER: u16 = 1;
const INLINE_PREVIEW_ROWS: usize = 12;
const GROUP_SELECTION_MASK: u64 = 1 << 63;
const DEFAULT_GROUP_COUNT_WIDTH: usize = 3;
// A batch and its first same-operation subgroup can start at the same call.
const SUBGROUP_MASK: u64 = 1 << 62;

/// the two-column turn rail needs at least this terminal width. The same
/// constants feed the viewport eligibility check and the honest `/timeline`
/// blocker report, so a stated reason cannot drift from the renderer.
pub const TIMELINE_RAIL_MIN_WIDTH: u16 = 60;
/// a rail with fewer real turn anchors cannot represent navigation.
pub const TIMELINE_RAIL_MIN_TURNS: usize = 2;
/// two chevrons plus at least one tick need this much timeline height.
pub const TIMELINE_RAIL_MIN_HEIGHT: u16 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScreenMode {
    #[default]
    Fullscreen,
    Minimal,
}

#[derive(Clone, Copy)]
pub(crate) enum ApprovalWait {
    Silent,
    Label,
}

/// 一张审批卡背后配对的工具调用事实。`preview` 是既有的折叠
/// 预览（标题 + presenter 摘要）；`arguments` 是同 callId 工具调用节点的
/// 完整原始参数（verbatim JSON），供 Ctrl+F 展开。两者都取自同一个已入折
/// 节点，未配对时整体为 None（卡片诚实降级、不伪造参数）。
#[derive(Debug, Clone, Default)]
pub(crate) struct ApprovalCallDetail {
    pub(crate) node_id: u64,
    pub(crate) patch_targets: Vec<String>,
    pub(crate) preview: Vec<String>,
    pub(crate) arguments: Option<String>,
}

impl ScreenMode {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "fullscreen" => Some(Self::Fullscreen),
            "minimal" => Some(Self::Minimal),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FullscreenFocus {
    Timeline,
    #[default]
    Composer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FullscreenNodeKind {
    User,
    /// Read-only system/developer message; never an assistant answer.
    Message,
    /// Workspace announcement, independent of compaction visibility.
    Meta,
    Assistant,
    Thinking,
    Tool,
    Error,
    Turn,
    Step,
    Marker,
    Generic,
    /// turn/end(completed) 的回合完成标记（「● 回合完成 · Xs」
    /// dim 持久行，Grok `Worked for Xs` 锚点）。不进 copy/选区：body 恒空、
    /// 选区游走与点击目标都跳过本类节点。
    TurnComplete,

    /// Manual shell execution block (dedicated node, NOT a tool card).
    /// Displays command, cwd, state, and terminal output.
    Shell,

    /// the ONE primary node of a real background job that has no
    /// witnessed tool/shell execution (missing or failed durable registration).
    /// It carries the real jobId/label/kind/owner and an explicitly UNKNOWN
    /// relation; a later exact relation merges it into the execution node.
    /// Process-live/durable-derived presentation only: never a second message
    /// authority, never a fabricated independent-execution claim.
    JobOutput,
}

impl FullscreenNodeKind {
    /// 选区/点击/跟随游走是否可达该类节点。完成标记是纯呈现
    /// 边界行，永远不成为选区目标（不改变焦点/follow/选择语义）。
    pub fn selectable(self) -> bool {
        // Structural rows carry identity only. The completion marker was
        // always non-interactive, and a `Step` boundary is sourced from
        // `{turn, step}` with no body, presenter view or raw payload: letting
        // it own selection advertises an expand/Enter action that can only
        // open an empty Viewer. Keep it a visible anchor (Verbose still lists
        // it), never a modal target. Turn/Step links used for jump/fork/copy
        // stay in `nodes`, unaffected by selection.
        !matches!(
            self,
            FullscreenNodeKind::TurnComplete | FullscreenNodeKind::Step
        )
    }
}

/// how a job execution was joined to its primary presentation node.
///
/// - `Call` — the exact durable `toolCall.callId` matched a tool node.
/// - `Shell` — a manual-shell execution fact carried the same real `jobId`.
/// - `Task` — no call/shell relation is durable (or the registration has no
///   `toolCall`); the job still owns one primary task node keyed by its real
///   `jobId`. This is an UNKNOWN association, never proof that the execution
///   is independent from a call that simply was not witnessed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobAssociation {
    Call,
    Shell,
    Task,
}

/// observer-ring output retained for ONE real job, as delivered by the
/// throttled non-consuming `readAt` cursor. Chunks keep the host's verbatim
/// `JobChunk` shapes with their absolute `at` byte coordinates; the
/// completeness flags are the read's honest boundaries. Coordinates are data,
/// never an ordering heuristic.
#[derive(Debug, Clone, Default)]
pub(crate) struct ObservedJob {
    pub job_id: String,
    pub chunks: Vec<crate::work_surfaces::JobChunkDto>,
    pub channels: Vec<String>,
    pub lossy: bool,
    pub truncated_head: bool,
    pub spill_paths: Vec<String>,
}

impl ObservedJob {
    /// retained **facts**, not just bytes. A lossy/truncated/spilled read
    /// can legitimately expose zero retained chunks; its completeness limits
    /// still need a visible/inspectable section.
    pub(crate) fn has_retained_facts(&self) -> bool {
        !self.chunks.is_empty() || self.lossy || self.truncated_head || !self.spill_paths.is_empty()
    }
}

/// every retained observer source of one execution. Never inlined beside a
/// canonical result — the Viewer renders each job as a labeled section whose
/// overlap with the canonical read is explicitly unknown.
#[derive(Debug, Clone, Default)]
pub(crate) struct ObservedOutput {
    pub jobs: Vec<ObservedJob>,
}

impl ObservedOutput {
    fn job_mut(&mut self, job_id: &str) -> &mut ObservedJob {
        if let Some(index) = self.jobs.iter().position(|job| job.job_id == job_id) {
            return &mut self.jobs[index];
        }
        let index = self.jobs.len();
        self.jobs.push(ObservedJob {
            job_id: job_id.to_string(),
            ..ObservedJob::default()
        });
        &mut self.jobs[index]
    }
}

/// one rendered line of a retained-source section. `copy` is the verbatim
/// producer text (no UI gutter, never a banner); `display` is what the Viewer
/// shows, including the one-per-run `[channel] ` gutter.
#[derive(Debug, Clone)]
pub struct ObservedLine {
    pub display: String,
    /// `None` = UI-only row (gap omission line): rendered, never copied.
    pub copy: Option<String>,
    /// Real source delimiter after this logical line (`\n`, `\r\n`), or
    /// `None` when the producer text did not end the line. Owned by the
    /// Viewer copy row, so soft wrap never invents a newline.
    pub delimiter: Option<String>,
}

/// one labeled retained-source section (one real job). `header`/`banners`
/// are UI chrome: rendered, never copied.
#[derive(Debug, Clone)]
pub struct ExecutionSection {
    pub header: String,
    /// Locale-independent identity for reader selection preservation across a
    /// language switch (the header itself is localized UI chrome).
    pub(crate) key: String,
    pub lines: Vec<ObservedLine>,
    pub banners: Vec<String>,
    pub(crate) trimmed: bool,
    pub(crate) lossy: bool,
    pub(crate) spill_paths: Vec<String>,
}

impl ExecutionSection {
    /// Browser/reader chrome recomputed at paint time so an open reader follows
    /// a language switch; source bytes, paths and banners' data remain intact.
    pub(crate) fn localized_header(&self) -> String {
        if self.key.is_empty() {
            self.header.clone()
        } else {
            tw!(k::FS_OBSERVED_SECTION, "job" => self.key.as_str())
        }
    }

    pub(crate) fn localized_banners(&self) -> Vec<String> {
        let mut banners = Vec::new();
        if self.trimmed {
            banners.push(tr(k::JOB_OUTPUT_TRIMMED).to_string());
        }
        if self.lossy {
            banners.push(tr(k::JOB_OUTPUT_LOSSY).to_string());
        }
        if !self.spill_paths.is_empty() {
            banners.push(format!(
                "{} · {}",
                tr(k::JOB_OUTPUT_SPILLED),
                self.spill_paths.join(", ")
            ));
        }
        banners
    }
}

/// one real execution's presentation facts. A tool call/result pair and
/// its job(s) share ONE node; observer output is retained beside the canonical
/// durable result (never concatenated into the same stdout), and the linked
/// job ids keep different exact call identities distinguishable.
///
/// Identity is the LOG OCCURRENCE (`call_seq`/`result_seq` inside one session
/// generation); `call_id`/`turn`/`step` are matching predicates only, because
/// a provider may reuse `callId` or fall back to a per-attempt `call-${index}`.
/// The aggregate status/detail/time fields are DERIVED caches recomputed from
/// the durable `job_facts` on every refresh, never event-arm mutations.
#[derive(Debug, Clone)]
pub(crate) struct ExecutionTrack {
    pub association: JobAssociation,
    /// Presentation label from the durable fact / live batch; the task node
    /// title keeps it when no durable label exists yet.
    pub label: Option<String>,
    pub call_id: Option<String>,
    /// Ownership lineage only — never used as the exact child identity.
    pub root_call_id: Option<String>,
    pub turn: Option<u64>,
    pub step: Option<u64>,
    /// Fold seq of the `tool/call` occurrence (identity when present).
    pub call_seq: Option<u32>,
    /// Fold seq of the `tool/result` occurrence (identity when present).
    pub result_seq: Option<u32>,
    pub approval_stopped: bool,
    pub terminal_result_card: bool,
    pub job_ids: Vec<String>,
    pub owners: Vec<String>,
    /// The original owning session differs from the current session (copied
    /// fork/inherited history): retained as historical facts, never given
    /// local job controls.
    pub inherited: bool,
    /// The node's authoritative base body: the tool result body (when
    /// settled) or the manual-shell block body. `None` = standalone task node
    /// with no base (its body is the observed output + status).
    pub base_body: Option<String>,
    /// True when the base body is the canonical durable result (tool result or
    /// manual-shell terminal record); observer preview is then superseded.
    pub canonical_ready: bool,
    /// whole-block copy source when no canonical body exists. It is a
    /// derived copy cache of the same raw observer facts, never a second
    /// message truth; `None` means use the node body (canonical primary).
    pub primary_copy: Option<String>,
    /// Time of the canonical result event (epoch ms). Used only for the
    /// `finishedAt > canonical_at` STATUS predicate (a job outlived the call) —
    /// never as an output-coverage boundary.
    pub canonical_at: Option<f64>,
    pub observed: ObservedOutput,
    /// Derived aggregate (refresh recomputes it from the linked jobs' facts):
    /// `failed`/`killed` wins over `running` wins over `completed`, so a failed
    /// member can never be hidden by a later completed one.
    pub status: Option<String>,
    pub detail: Option<String>,
    pub started_at: Option<f64>,
    pub finished_at: Option<f64>,
}

/// Copied history retains the original owner. The raw id alone cannot
/// address an execution once multiple sessions' logs share a timeline.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct JobKey {
    owner: Option<String>,
    id: String,
}

/// one linked job's effective presentation facts (durable fact wins, an
/// observer-carried settlement covers a job whose durable registration failed).
/// Derived per refresh; never a second authoritative job store.
#[derive(Debug, Clone)]
pub(crate) struct JobSnapshot {
    pub job_id: String,
    pub label: Option<String>,
    pub status: Option<String>,
    /// True only when the status came from a durable/observer terminal fact.
    /// A live snapshot's `running`/`stopping` is not terminal even though it
    /// populates `status` for rendering.
    pub terminal: bool,
    pub detail: Option<String>,
    pub started_at: Option<f64>,
    pub finished_at: Option<f64>,
    pub settled_seq: Option<u32>,
}

/// one process-live job state accepted from the public work-surface
/// snapshot. Derived presentation only — replaced wholesale by the next
/// accepted snapshot, never persisted and never a second job authority.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LiveJobState {
    pub status: String,
    pub description: Option<String>,
    pub label: Option<String>,
    pub started_at: Option<f64>,
}

impl JobSnapshot {
    pub(crate) fn is_terminal(&self) -> bool {
        self.terminal
    }

    pub(crate) fn is_completed(&self) -> bool {
        self.status.as_deref() == Some("completed")
    }

    pub(crate) fn is_failed(&self) -> bool {
        matches!(self.status.as_deref(), Some("killed" | "failed"))
    }

    pub(crate) fn is_running(&self) -> bool {
        matches!(self.status.as_deref(), Some("running" | "stopping"))
    }
}

impl ExecutionTrack {
    fn new(association: JobAssociation) -> Self {
        Self {
            association,
            label: None,
            call_id: None,
            root_call_id: None,
            turn: None,
            step: None,
            call_seq: None,
            result_seq: None,
            approval_stopped: false,
            terminal_result_card: false,
            job_ids: Vec::new(),
            owners: Vec::new(),
            inherited: false,
            base_body: None,
            canonical_ready: false,
            primary_copy: None,
            canonical_at: None,
            observed: ObservedOutput::default(),
            status: None,
            detail: None,
            started_at: None,
            finished_at: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct FullscreenNode {
    change: Option<changes::ChangeRow>,
    pub id: u64,
    pub seq: u32,
    pub kind: FullscreenNodeKind,
    pub title: Arc<str>,
    pub body: String,
    pub collapsed: bool,
    pub foldable: bool,
    pub settled: bool,
    pub failed: bool,
    /// Official turn outcome of the `turn/end` that produced this node (Error
    /// only; `Neutral` elsewhere). The viewport's title glyph/tone, the body
    /// tone and Minimal replay all read this ONE classified fact — never the
    /// localized failure text.
    pub(crate) outcome: TurnOutcome,
    pub aggregatable: bool,
    pub call_id: Option<String>,
    pub(crate) settled_tool_name: Option<String>,
    /// DSH envelope `time` (Unix epoch ms). `f64` — napi has no u64 value
    /// conversion and epoch-ms fits exactly in a double (same precedent as
    /// `PickerSession.created_at` in dto.rs). Absent on older logs.
    pub time: Option<f64>,
    /// shadowed by a `surfaceOp: replace` event (`source_event_seqs`).
    /// The node data is NEVER deleted (single source of truth);
    /// the viewport renders it as ONE dim placeholder line while the body
    /// remains available to the Viewer with a "已压缩 · 原文保留" badge.
    pub shadowed: bool,
    /// advisory compaction metadata (summary/route annotation) rendered
    /// on the summary node's meta line. Keyed by the summary event's
    /// `compactionId`; the fold keeps a single pending slot (advisory: a new
    /// summary supersedes an older one before the replace settles).
    pub compaction_meta: Option<String>,
    pub(crate) summary: SummaryDocument,
    price: CompactionPrice,
    /// Minimal can print several immutable notices from a mutable marker node.
    pub(crate) minimal_marker_rows: Option<Vec<(u32, String)>>,
    /// per-step Assistant metadata line (usage tokens, durable step
    /// elapsed, interrupted flag) rendered as ONE dim row under the body.
    /// Preformatted at fold time from the official `assistant/message` payload
    /// (`usage?` / `interrupted?`); `None` renders no row (honest
    /// degradation). Deliberately NOT part of `body` — copy semantics stay
    /// exact-text (no metadata in `y` / `/copy` output).
    pub usage_meta: Option<String>,
    /// TurnComplete 标记的用量明细展开态。数据本体
    /// 在 `usage_meta`（回合聚合），展开/收起只切换呈现；选区/点击/跟随游走
    /// 仍不可达该节点（合同不变），由 `e`/`Enter` 对「紧随选区的完成标
    /// 记」定向切换。
    pub usage_expanded: bool,
    /// 回合导航：Turn 头节点是否为 turn/end 侧的闭合头。回合信封在
    /// start 与 end 各折一个头节点；组头呈现（「回合 N」）只归 start 侧，
    /// end 侧节点仍是 fork 边界锚但恒隐藏（完成标记 TurnComplete 已
    /// 承担回合终点的可见呈现）。
    pub turn_closed: bool,
    /// host-facts: the failed tool card's raw user-facing reason
    /// (`tool_result` payload `reason`; deny paths only, A-evidence fact 1).
    /// Rendered as ONE dim red row under the card header; `None` renders no
    /// row (no fabricated empty line). Presentation-only — deliberately NOT
    /// part of `body`, so copy semantics stay exact-text.
    pub failure_reason: Option<String>,
    /// typed interrupted fact set when `finalize_turn` settles a tool that
    /// never received its result. Drives the explicit “未完成” status without
    /// reverse-parsing localized title text; the title stays action+object.
    pub unfinished: bool,
    /// the real tool-call → tool-result envelope time window (epoch ms).
    /// `toolTiming` renders a compact duration only when both sides exist.
    /// Missing sides stay `None` — never a fabricated duration.
    pub(crate) tool_started_at: Option<f64>,
    pub(crate) tool_finished_at: Option<f64>,
    /// host-facts (MAJOR-2 fix): the promoted-to-background job id,
    /// populated from the durable job relation (a call whose canonical result
    /// settled while its exact linked job was still running), never from a
    /// text marker or a raw tool argument. A presenter that starts an explicit
    /// background job presents a generic action envelope (no terminal action
    /// card), so only a retained terminal action card yields this genuine
    /// foreground-promotion hint. Rendered as ONE dim cyan hint row naming the
    /// Tasks anchor; `None` renders none.
    pub promoted_job: Option<String>,
    /// execution identity + job relation + retained raw facts. Present on
    /// tool nodes (callId exact identity), manual-shell nodes (jobId link) and
    /// standalone job task nodes (real jobId). `None` = the node is not an
    /// execution carrier.
    pub(crate) execution: Option<Box<ExecutionTrack>>,
    /// derived chrome rows under the card header (status/hint). Render-only:
    /// never part of the body and never copied.
    pub(crate) execution_rows: Vec<String>,
    /// Status rows precede the variable output hints in execution_rows.
    execution_status_rows: usize,
    patch_rows: Vec<crate::render::tool::PatchRow>,
    patch_open: Option<usize>,
    pub(crate) output_hints_only: bool,
    /// derived retained-source sections for the Viewer. One per real job,
    /// with verbatim copy text and UI-only headers/banners.
    pub(crate) execution_sections: Vec<ExecutionSection>,
    /// the model-produced raw `arguments` JSON string verbatim (complete
    /// detail source; never reconstructed from a presenter title).
    pub(crate) raw_arguments: Option<String>,
    /// the durable result content blocks verbatim (`message.content`).
    pub(crate) raw_result: Option<serde_json::Value>,
    /// the tool-private presentation meta (`tool/result` event `meta`).
    pub(crate) result_meta: Option<serde_json::Value>,
    /// `message.isError` (or the event-level error presence when absent).
    pub(crate) result_is_error: Option<bool>,
    /// Evidenced working directory active when this node was folded (from event
    /// payload or runtime-context `working-directory:current`).
    pub(crate) working_dir: Option<String>,
    /// event-level failure identity (`{ name, code }`), verbatim strings.
    pub(crate) error_name: Option<String>,
    pub(crate) error_code: Option<String>,
    /// the durable producer `source` of a user message, verbatim. Kept as
    /// a public data fact (kind/form/name/nested fields) without Rust
    /// classifying it into host vocabulary; owns visibility/classification.
    pub(crate) user_source: Option<serde_json::Value>,
    user_text_only: bool,
    /// `/display` item id owning this node's visibility (TS-classified
    /// hint). `None` = legacy/no-hint node — the kind fallback in
    /// [`FullscreenNode::is_visible`] stays in effect.
    pub(crate) display_item: Option<String>,
    // Legacy route markers have no display hint. Setting one would change visibility.
    route_marker: bool,
    pub(crate) agent_completed: bool,
    pub(crate) routine_context: bool,
    pub(crate) timeline_companion: bool,
    /// Preserve the original duration across preset changes and replay.
    pub(crate) turn_elapsed_ms: Option<u64>,
    /// Official per-turn token aggregate for a completed turn (TurnComplete
    /// only). `None` = the turn lifecycle could not prove a total; the renderer
    /// omits the total and per-bucket detail rather than inventing zeros.
    pub turn_usage: Option<TurnTokenUsage>,
    /// Real per-turn decode duration (ms) & output tokens from
    /// `assistantStreamFirstTokenTime` + `usage.outputTokens` (`None` if absent).
    pub turn_decode_ms: Option<u64>,
    pub turn_decode_tokens: Option<u64>,
    /// Step pairing metadata (`step/start` -> `step/end`).
    pub step_turn: Option<u64>,
    pub step_number: Option<u64>,
    pub step_end_seq: Option<u32>,
    pub step_closed: bool,
    view: Option<serde_json::Value>,
    body_lines: usize,
    body_cells: usize,
    fold_touched: bool,
    group_epoch: u64,
    pub(crate) turn_scope: u64,
    version: u64,
    read_revision: u64,
}

impl FullscreenNode {
    fn selection_message(&self) -> Option<u32> {
        (self.settled
            && match self.kind {
                FullscreenNodeKind::User => self.user_text_only,
                FullscreenNodeKind::Assistant => true,
                _ => false,
            })
        .then_some(self.seq)
    }

    fn completion_elapsed(&self, standard: bool) -> Option<String> {
        self.turn_elapsed_ms.map(|ms| match ms {
            1..=49 if standard => "<0.1 s".to_owned(),
            1..=49 => "<0.1s".to_owned(),
            0..=59_999 if standard => format!("{:.1} s", ms as f64 / 1000.0),
            _ => crate::tui::format_duration_turn(ms),
        })
    }

    /// exact invocation identity of this execution node, when known.
    pub fn execution_call_id(&self) -> Option<&str> {
        self.execution
            .as_deref()
            .and_then(|track| track.call_id.as_deref())
    }

    /// ship lineage of the invocation (never the exact child id).
    pub fn execution_root_call_id(&self) -> Option<&str> {
        self.execution
            .as_deref()
            .and_then(|track| track.root_call_id.as_deref())
    }

    /// real job ids joined to this execution (registration order).
    pub fn linked_job_ids(&self) -> &[String] {
        self.execution
            .as_deref()
            .map_or(&[], |track| track.job_ids.as_slice())
    }

    /// original owning session ids seen for this execution.
    pub fn job_owners(&self) -> &[String] {
        self.execution
            .as_deref()
            .map_or(&[], |track| track.owners.as_slice())
    }

    /// inherited (copied-history) ship — historical facts only, no
    /// local job controls.
    pub fn inherited_history(&self) -> bool {
        self.execution
            .as_deref()
            .is_some_and(|track| track.inherited)
    }

    /// durable job status (`completed`/`killed`/`failed`/future raw).
    pub fn job_status(&self) -> Option<&str> {
        self.execution
            .as_deref()
            .and_then(|track| track.status.as_deref())
    }

    pub fn job_detail(&self) -> Option<&str> {
        self.execution
            .as_deref()
            .and_then(|track| track.detail.as_deref())
    }

    pub fn job_association(&self) -> Option<JobAssociation> {
        self.execution.as_deref().map(|track| track.association)
    }

    /// the retained observer sources as labeled Viewer sections (one per
    /// real job). Empty when the execution has no retained bytes.
    pub fn execution_sections(&self) -> &[ExecutionSection] {
        &self.execution_sections
    }

    /// derived chrome rows (status/hint) rendered under the card header.
    pub fn execution_rows(&self) -> &[String] {
        &self.execution_rows
    }

    fn reset_patch_preview(&mut self, expanded: bool) {
        if !self.patch_rows.is_empty() {
            self.patch_open = None;
            self.foldable = self
                .patch_rows
                .iter()
                .any(|row| matches!(row, crate::render::tool::PatchRow::File { .. }));
            if !self.fold_touched {
                self.collapsed = !expanded;
            }
        }
    }

    fn patch_failed(&self) -> bool {
        (self.failed && !self.unfinished)
            || matches!(
                self.patch_rows.first(),
                Some(crate::render::tool::PatchRow::Status(k::PATCH_STOPPED))
            )
    }

    fn has_patch_context(&self) -> bool {
        self.failed
            || self.unfinished
            || self
                .view
                .as_ref()
                .is_some_and(|v| v["patchResult"] == true || v.get("patchPlan").is_some())
            || self
                .result_meta
                .as_ref()
                .is_some_and(|m| m["stopped"] == true)
    }

    pub(crate) fn plain_execution_rows(&self) -> std::borrow::Cow<'_, [String]> {
        if self.patch_rows.is_empty() {
            return std::borrow::Cow::Borrowed(&self.execution_rows);
        }
        let mut rows = self.execution_rows.clone();
        rows.extend(
            self.patch_rows
                .iter()
                .map(crate::render::tool::PatchRow::plain),
        );
        std::borrow::Cow::Owned(rows)
    }

    /// the presenter view currently attached to this node (result view
    /// after settle). Rendering-only DTO; the raw facts stay on the node.
    pub(crate) fn presenter_view(&self) -> Option<&serde_json::Value> {
        self.view.as_ref()
    }

    /// retained observer chunks with their absolute stream coordinates.
    pub fn observed_chunks(&self) -> Vec<&crate::work_surfaces::JobChunkDto> {
        self.execution
            .as_deref()
            .map(|track| {
                track
                    .observed
                    .jobs
                    .iter()
                    .flat_map(|job| job.chunks.iter())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// the complete model-produced call arguments (raw JSON string).
    pub fn raw_arguments(&self) -> Option<&str> {
        self.raw_arguments.as_deref()
    }

    /// the complete durable result content blocks.
    pub fn raw_result(&self) -> Option<&serde_json::Value> {
        self.raw_result.as_ref()
    }

    pub fn result_meta(&self) -> Option<&serde_json::Value> {
        self.result_meta.as_ref()
    }

    pub fn result_is_error(&self) -> Option<bool> {
        self.result_is_error
    }

    /// the durable event-level failure identity (`{ name, code }`),
    /// verbatim. Retained for the detail surface (owns the final field
    /// grammar); absent fields stay absent — never fabricated.
    pub fn result_error_identity(&self) -> Option<(&str, &str)> {
        match (self.error_name.as_deref(), self.error_code.as_deref()) {
            (Some(name), Some(code)) => Some((name, code)),
            _ => None,
        }
    }

    /// the present half of a partial real error identity. `None` when the
    /// host did not send that field; never paired with a fabricated value.
    pub fn result_error_name(&self) -> Option<&str> {
        self.error_name.as_deref()
    }

    pub fn result_error_code(&self) -> Option<&str> {
        self.error_code.as_deref()
    }

    /// the durable producer `source` of this user message, verbatim
    /// (`kind`, `form`, producer names, nested fields). `None` when the host
    /// sent none. No Rust-side host-vocabulary classification.
    pub fn user_source(&self) -> Option<&serde_json::Value> {
        self.user_source.as_ref()
    }
}

/// Bounded renderer handoff used only when the owner switches from the
/// authoritative Fullscreen history to Minimal mid-turn. Settled history is
/// deliberately excluded: Minimal starts at the current committed frontier
/// instead of eagerly rebuilding the whole Session Log into native scrollback.
#[derive(Debug, Clone, Default)]
pub(crate) struct MinimalLiveSnapshot {
    pub assistant: Option<String>,
    pub thinking: Option<String>,
    pub tools: Vec<MinimalLiveTool>,
}

#[derive(Debug, Clone)]
pub(crate) struct MinimalLiveTool {
    pub name: String,
    pub call_id: String,
    pub view: Option<serde_json::Value>,
}

/// Minimal 切入回放的一个稳定块 —— 从 presentation
/// 节点折出的 settled 投影（Grok「scrollback 即历史」不变式：切入 Minimal
/// 时，切换点之前的已定型历史照走 commit pass 原子 print-once 落原生
/// scrollback）。只是折行中间形态，`PendingCommit` 转换与可见性门控归
/// `tui.rs`（`replay_settled_history`）—— 与 Minimal live 路径同一渲染管。
///
/// 只承载 presentation 节点上已有的数据：流中 live 内容（unsettled 节点）与
/// 被 `surfaceOp: replace` 遮蔽的旧版本节点不在此列（不重放、
/// 不 purge，live tail 仍由 `minimal_live_snapshot` 承担）。
#[derive(Debug, Clone)]
pub(crate) enum MinimalReplayBlock {
    User {
        text: String,
    },
    Thinking {
        markdown: String,
    },
    Assistant {
        content: String,
    },
    Tool {
        name: String,
        ok: bool,
        /// typed interrupted state carried into Minimal replay/transcript.
        unfinished: bool,
        view: Option<serde_json::Value>,
        /// host-facts: the failed card's raw user-facing reason.
        reason: Option<String>,
        /// host-facts (MAJOR-2 fix): the promoted-to-background job
        /// id (renders the moved-to-background hint row).
        promoted_job: Option<String>,
        /// the real call→result envelope window, retained from the shared
        /// node so replay/transcript can consume the `toolTiming` facet.
        started_at: Option<f64>,
        finished_at: Option<f64>,
        /// the shared node id, so the replay commit/transcript can resolve
        /// the same retained facts (rows/args/error identity/late output) the
        /// live path sees instead of copying a partial snapshot.
        node_id: Option<u64>,
    },
    Marker {
        text: String,
    },
    Step {
        number: u64,
    },
    Shell {
        id: String,
        title: String,
        body: Option<String>,
    },
    Generic {
        title: String,
        body: Option<String>,
    },
    Error {
        missing_image: bool,
        text: String,
        /// Official outcome was a failure (error/max-tokens) rather than a
        /// cancellation/block/unknown endpoint; drives the red tone in Minimal
        /// replay. The text already carries its own outcome glyph.
        failed: bool,
    },
    /// one TS-classified context/route/diagnostic/content/unknown row.
    /// `item` is the `/display` gate; Minimal applies it at block creation only.
    Info {
        label: String,
        body: Option<String>,
        item: String,
        /// legacy no-hint role text stays inline in Verbose (old behavior).
        body_visible: bool,
    },
}

impl FullscreenNode {
    fn timeline_item(&self) -> Option<&str> {
        if self.route_marker {
            Some("requestRoute")
        } else {
            self.display_item.as_deref()
        }
    }

    fn is_visible(&self, items: &HashMap<String, bool>) -> bool {
        // a TS-classified hint owns visibility. An item absent from the
        // map resolves false — there is no silent ON. Locked ids are forced
        // true by TS resolution; Rust keeps no second preset table.
        if let Some(item) = &self.display_item {
            return items.get(item).copied().unwrap_or(false);
        }
        let enabled = |id: &str, default: bool| items.get(id).copied().unwrap_or(default);
        match self.kind {
            FullscreenNodeKind::User => enabled("user", true),
            // legacy/no-hint role/meta rows are ambient context; the new
            // producer path attaches an explicit context hint instead.
            FullscreenNodeKind::Message | FullscreenNodeKind::Meta => {
                enabled("contextInjection", true)
            }
            FullscreenNodeKind::Assistant => enabled("assistant", true),
            FullscreenNodeKind::Thinking => enabled("thinking", true),
            FullscreenNodeKind::Tool => enabled("tools", true),
            FullscreenNodeKind::Error => true,
            // the visible「回合 N」group header is retired. Start/end
            // Turn nodes stay in `nodes` ONLY as the single turn anchor
            // (jump/fork/copy), never as projected rows. The completion marker
            // remains the visible turn-boundary composition.
            FullscreenNodeKind::Turn => false,
            FullscreenNodeKind::Step => enabled("stepBoundary", false),
            FullscreenNodeKind::Marker => enabled("compaction", true),
            FullscreenNodeKind::Generic => enabled("unknownFallback", true),
            // the completion marker is the turn-boundary composition.
            FullscreenNodeKind::TurnComplete => enabled("turnBoundary", true),
            // a manual Shell is a human action (locked `user` item).
            FullscreenNodeKind::Shell => enabled("user", true),
            // a standalone job task is an execution surface (`tools`).
            FullscreenNodeKind::JobOutput => enabled("tools", true),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TreeBranch {
    Nested,
    Middle,
    Last,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FileChangeGroupSummary {
    pub(crate) files: usize,
    pub(crate) counts: Option<(usize, usize)>,
    pub(crate) has_conflict: bool,
    pub(crate) partial_missing: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct ProjectedNode {
    selection_id: u64,
    /// Id of the first member node. For ordinary nodes this is the node
    /// itself; for a merged summary-group header it is the first member id.
    first_id: u64,
    /// Full member id list, present only for summary-group headers. Keeping
    /// it `Option` avoids a per-node `Vec` allocation on the idle frame path.
    member_ids: Option<Vec<u64>>,
    kind: FullscreenNodeKind,
    /// Shared with the source node; `Arc::clone` is an atomic bump, not a
    /// heap allocation, so an idle frame never clones every title string.
    title: Arc<str>,
    collapsed: bool,
    foldable: bool,
    settled: bool,
    failed: bool,
    /// Official turn outcome for Error nodes; `Neutral` for all other kinds.
    outcome: TurnOutcome,
    /// shadowed by a `surfaceOp: replace` event (the source node's
    /// `seq` is in `source_event_seqs`). Rendered as ONE dim placeholder
    /// line in the viewport; the body is preserved for the Viewer.
    shadowed: bool,
    version: u64,
    stopped: bool,
    group_header: bool,
    group_branch: Option<TreeBranch>,
    /// formatted turn elapsed for `turnTiming` (TurnComplete only).
    turn_elapsed: Option<String>,
    /// Monotonic turn-scope identifier shared with the source node.
    turn_scope: u64,
    /// True when this settled Assistant node is the final reply of its turn.
    is_final_assistant: bool,
    /// One visual separator, shared by rendering, measurement and pointer offsets.
    gap_before: bool,
    card_pad: bool,
    /// Group header metadata (Default routine-run or Detailed operation group).
    group_count: usize,
    batch_columns: Option<(usize, usize)>,
    group_verb: Option<String>,
    group_target: Option<String>,
    group_target_paths: Option<Vec<String>>,
    group_result: Option<String>,
    group_compact_result: Option<String>,
    group_result_warning: bool,
    /// Default group counts in first-appearance order.
    group_type_counts: Option<Vec<projection::ActionSegment>>,
}

impl ProjectedNode {
    fn primary_id(&self) -> u64 {
        self.selection_id
    }

    fn is_batch_member(&self) -> bool {
        self.batch_columns.is_some() || self.group_branch.is_some()
    }

    fn branch_width(&self) -> usize {
        match self.group_branch {
            None => 0,
            Some(TreeBranch::Nested) => 8,
            Some(_) => 4,
        }
    }

    fn fold_key(&self) -> u64 {
        self.first_id | (self.selection_id & SUBGROUP_MASK)
    }

    fn first_id(&self) -> u64 {
        self.first_id
    }

    fn contains(&self, id: u64) -> bool {
        self.selection_id == id
            || (self.group_header
                && self.collapsed
                && self
                    .member_ids
                    .as_deref()
                    .is_some_and(|ids| ids.contains(&id)))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScrollbarState {
    pub top: usize,
    pub viewport: usize,
    pub total: usize,
}

impl ScrollbarState {
    /// 滑块高度（渲染与命中映射共用同一公式 —— Grok scrollbar.rs 的「click
    /// is the exact inverse of the rendering」纪律）。至少 1 行。
    pub fn thumb_height(&self, track: usize) -> usize {
        if track == 0 || self.total == 0 {
            return 0;
        }
        (self.viewport * track / self.total).clamp(1, track)
    }

    /// 滑块顶部行（`tui::render_fullscreen_scrollbar` 渲染用）。
    pub fn thumb_top(&self, track: usize) -> usize {
        let thumb = self.thumb_height(track);
        if track <= thumb {
            return 0;
        }
        let max_top = self.total.saturating_sub(self.viewport).max(1);
        self.top.min(max_top) * (track - thumb) / max_top
    }

    /// 滚动条点击 → 滚动偏移（Grok
    /// `scrollbar_click_to_offset`，render/scrollbar.rs:150-182 同语义）：
    /// 首行 = 顶、末行 = 底、其余 = 滑块中心对齐点击行的比例映射。返回
    /// 绝对 scroll_top。
    pub fn click_offset(&self, cell_index: usize, track: usize) -> usize {
        if track == 0 {
            return 0;
        }
        let max_top = self.total.saturating_sub(self.viewport);
        if cell_index == 0 {
            return 0;
        }
        if cell_index >= track.saturating_sub(1) {
            return max_top;
        }
        let thumb = self.thumb_height(track);
        let travel = track.saturating_sub(thumb).max(1);
        // 点击行作为滑块中心的逆映射（整数域，与渲染公式互逆）。
        let centered = cell_index as isize - thumb as isize / 2;
        let thumb_start = centered.max(0) as usize;
        (thumb_start * max_top / travel).min(max_top)
    }
}

/// Deterministic per-frame work budget (the "long-term residency" cost
/// contract from the note, measured as real work instead of wall clock).
/// `viewport()` resets these counters at frame start; a bounded idle frame
/// must keep every counter at zero (or within the cache-window bound for
/// `measured`), independent of history size.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WorkBudget {
    /// Source nodes iterated to (re)build the projected index within this
    /// frame. Zero on an idle frame: the projection is cached and only
    /// rebuilt when an event structurally changes it.
    pub projected_scanned: usize,
    /// Per-entry row estimates recomputed (from cache miss or an invalidation)
    /// within this frame. Zero on an idle frame with a warm cache.
    pub estimate_computed: usize,
    /// Entries materialized (Markdown/wrap render executed) within this frame.
    /// Bounded by the cache window, never by history size.
    pub measured: usize,
    /// Body characters cloned by `projected_body` within this frame.
    pub body_bytes: usize,
}

impl WorkBudget {
    fn reset(&mut self) {
        *self = Self::default();
    }
}

#[derive(Debug, Clone)]
pub struct FullscreenViewport {
    pub rows: Vec<Line<'static>>,
    pub row_node_ids: Vec<Option<u64>>,
    pub scrollbar: ScrollbarState,
    pub materialized_nodes: usize,
    pub materialized_body_bytes: usize,
    /// body width after reserving the rail gutter (2 cols) or the
    /// scrollbar gutter (1 col). Renderer and viewport share this value.
    pub content_width: u16,
    /// per-frame turn rail geometry; `None` when disabled/ineligible.
    pub rail: Option<TimelineRail>,
}

/// Fullscreen two-column turn rail (pinned Grok `views/timeline.rs`).
/// The rail occupies the scrollbar gutter on the right; `x` is relative to the
/// timeline's left edge. Renderer and mouse hit-testing consume this one
/// geometry, so they cannot drift.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimelineRail {
    pub x: u16,
    pub height: u16,
    pub ticks: Vec<u64>,
    pub ticks_y: u16,
    pub up_y: u16,
    pub down_y: u16,
    pub active: Option<u64>,
    pub up_target: Option<u64>,
    pub down_target: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimelineRailHit {
    Tick(u64),
    Up,
    Down,
}

/// rework: one concrete reason the configured turn rail cannot be painted
/// in the current frame. `actual` values come from the last real Fullscreen
/// timeline rect and the real turn-anchor table; this type never carries a
/// guessed geometry or a host-mirrored preference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimelineRailBlocker {
    Width { actual: u16, required: u16 },
    Turns { actual: usize, required: usize },
    Height { actual: u16, required: u16 },
}

impl TimelineRail {
    /// Whole two-column rail is the hit target (Grok `TimelineRail::hit`).
    /// `col`/`row` are relative to the timeline rect.
    pub fn hit(&self, col: u16, row: u16) -> Option<TimelineRailHit> {
        if col < self.x || col >= self.x.saturating_add(2) || row >= self.height {
            return None;
        }
        if row == self.up_y {
            return Some(TimelineRailHit::Up);
        }
        if row == self.down_y {
            return Some(TimelineRailHit::Down);
        }
        if row >= self.ticks_y {
            let idx = (row - self.ticks_y) as usize;
            if let Some(turn) = self.ticks.get(idx) {
                return Some(TimelineRailHit::Tick(*turn));
            }
        }
        None
    }

    pub(crate) fn contains(&self, col: u16, row: u16) -> bool {
        col >= self.x && col < self.x.saturating_add(2) && row < self.height
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StableAnchor {
    pub node_id: u64,
    /// Rendered row inside the anchored node.
    pub row_offset: usize,
    /// Row where that node-local row must remain inside the viewport.
    pub viewport_offset: usize,
}

/// A transient reading location, independent of replay-local node IDs.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ReadingPosition {
    seq: u32,
    ordinal: usize,
    kind: FullscreenNodeKind,
    time: Option<f64>,
    fingerprint: u64,
    row: usize,
    viewport_row: usize,
}

/// Defensive `error` flag extraction for `tool/result` payloads.
///
/// DSH types the field as `error?: { name; code }` — an object, not a boolean
/// (verified at `dsh-v0.1.0-rc.7` and re-verified unchanged at `dsh-v0.1.5-rc.1`;
/// Reference/08 §5.2 was written against rc.7). The plugin's presenter
/// path normalizes it to `error: true`, but the verbatim fold path (no
/// presenter) and older fixtures may carry either shape. Rule: absent/null →
/// success; boolean → its value; any other non-null shape (object, string) →
/// failed. This is the single authority for `failed` on both renderers.
/// `isError` is the durable failure identity the TS fold forwards beside
/// the legacy `error` boolean. An isError-only result (no event-level error
/// object) MUST still be a failure.
fn payload_error_flag(payload: &serde_json::Value) -> bool {
    if payload.get("isError").and_then(serde_json::Value::as_bool) == Some(true) {
        return true;
    }
    match payload.get("error") {
        None | Some(serde_json::Value::Null) => false,
        Some(serde_json::Value::Bool(value)) => *value,
        Some(_) => true,
    }
}

/// Human label for a `tool/result` error field, when one can be extracted.
/// DSH's `{ name, code }` object renders as `name (code)`; a plain string
/// passes through. Used only to expose the first error line on a failed tool.
fn payload_error_label(payload: &serde_json::Value) -> Option<String> {
    match payload.get("error") {
        Some(serde_json::Value::String(text)) if !text.trim().is_empty() => Some(text.clone()),
        Some(serde_json::Value::Object(map)) => {
            let name = map.get("name").and_then(|v| v.as_str());
            let code = map.get("code").and_then(|v| v.as_str());
            match (name, code) {
                (Some(name), Some(code)) => Some(format!("{name} ({code})")),
                (Some(name), None) => Some(name.to_string()),
                (None, Some(code)) => Some(code.to_string()),
                _ => None,
            }
        }
        _ => None,
    }
}

/// One `image/offload` target (host-facts, real 0.2.0 data shape):
/// `seq` points at the offloaded `user/message`/`tool/result` event;
/// `imageIndexes` are the message's depth-first, strictly increasing image
/// indexes (counting already-offloaded blocks too); `names` are the
/// attachment names the TS projector resolved from the original target
/// content (payload `resolved` annotation; empty when it did not resolve).
/// `pub` to match the `pub` `PresentationMutation` variant that carries it.
#[derive(Debug, Clone)]
pub struct ImageOffloadTarget {
    pub seq: u64,
    pub image_indexes: Vec<u64>,
    pub names: Vec<String>,
}

impl ImageOffloadTarget {
    /// One localized marker-row segment naming the target.
    pub(crate) fn label(&self) -> String {
        let list = self
            .image_indexes
            .iter()
            .map(|n| n.to_string())
            .collect::<Vec<_>>()
            .join(",");
        let label = tw!(
            k::FS_IMAGE_OFFLOAD_TARGET,
            "seq" => self.seq,
            "list" => list
        );
        if self.names.is_empty() {
            label
        } else {
            // host-facts (MAJOR-1 fix): the attachment names are
            // the only durable identity the offloaded placeholder has —
            // surface them on the marker row too (Minimal's committed
            // scrollback cannot take the in-place bubble update).
            format!("{} · {}", label, self.names.join(","))
        }
    }
}

/// One semantic mutation produced by the shared presentation fold. Minimal
/// consumes this value for its print-once/live renderer state; Fullscreen
/// renders the canonical nodes updated by the same fold.
#[derive(Debug, Clone)]
pub enum PresentationMutation {
    RoleMessage {
        role: String,
        text: String,
    },
    WorkspaceChanges {
        title: String,
    },
    User {
        text: Option<String>,
        /// Durable producer `source`, verbatim; `None` when absent.
        source: Option<serde_json::Value>,
    },
    AssistantChunk {
        text: Option<String>,
        thinking: Option<String>,
    },
    AssistantAttempt {
        title: Option<String>,
    },
    AssistantMessage {
        text: Option<String>,
        thinking: Option<String>,
    },
    ToolCall {
        name: String,
        call_id: String,
        /// durable occurrence coordinates forwarded by the TS fold.
        turn: Option<u64>,
        step: Option<u64>,
        view: Option<serde_json::Value>,
        /// the model-produced raw `arguments` JSON string verbatim.
        arguments: Option<String>,
    },
    ToolResult {
        name: String,
        call_id: String,
        turn: Option<u64>,
        step: Option<u64>,
        view: Option<serde_json::Value>,
        failed: bool,
        /// host-facts: the raw user-facing deny reason (payload `reason`),
        /// present only when the host sent one.
        reason: Option<String>,
        /// complete durable result facts beside the presenter view — the
        /// raw content blocks, the tool-private presentation meta, the
        /// boolean failure identity, the event-level error name/code and the
        /// paired call's raw arguments (when this result is folded before or
        /// without the call). Absent fields stay absent.
        is_error: Option<bool>,
        raw_content: Option<serde_json::Value>,
        raw_meta: Option<serde_json::Value>,
        error_name: Option<String>,
        error_code: Option<String>,
        arguments: Option<String>,
    },
    Step {
        step: Option<u64>,
        boundary: Option<String>,
    },
    Turn {
        turn: Option<u64>,
        reason: Option<serde_json::Value>,
        /// Official `deriveTurnTokenUsage` aggregate forwarded by the TS fold
        /// on `turn/end`; absent when the turn lifecycle cannot prove one.
        usage: Option<TurnTokenUsage>,
        /// Real per-turn decode `(ms, output_tokens)` from `turn/end`.
        decode_stats: Option<(u64, u64)>,
    },
    ApprovalRequest,
    ApprovalDecided {
        outcome: String,
    },
    Retry {
        failure: Option<String>,
        /// attempt counter and bound from the host's retry event, when the
        /// payload carries them. Never synthesized.
        attempt: Option<u32>,
        max_attempts: Option<u32>,
    },
    RetryStarted,
    SessionMeta,
    /// one TS-classified source/purpose information node. Rust renders the
    /// given label/body and gates the row by `item`; no host vocabulary is
    /// interpreted here.
    Info {
        item: String,
        label: String,
        body: String,
    },
    /// `session/title` updates the existing session-title state; it adds
    /// NO timeline node and does not duplicate the title as a chat row.
    Title {
        title: String,
    },
    /// durable whole-list Todo projection. It is folded into this shared
    /// model but does not create a Timeline node.
    TodoWrite {
        todos: Vec<TodoItem>,
    },
    /// `compaction/start` — pending marker "压缩中…" keyed by
    /// `compactionId`. The fold pushes a Marker node; Minimal prints the
    /// marker ONCE when it crosses the frontier.
    CompactionStart {
        id: String,
    },
    /// `compaction/summary` — stash the latest summary metadata keyed by
    /// `compactionId` (advisory single pending slot: a new summary supersedes
    /// an older one before the replace settles). Rendered onto the
    /// immediately following surface-replace node's meta line.
    CompactionSummary {
        id: String,
        text: Option<String>,
        tokens: Option<u64>,
        /// Advisory annotation rendered on the summary node's meta line:
        /// `provider/model · shadowed <N> tok`.
        annotation: Option<String>,
    },
    /// `compaction/end` — settle the pending compaction.
    /// `error: Some(..)` → "压缩失败：<error>"; `error: None` → "上下文已压缩".
    /// Orphaned (no pending start, or `session/end-seed` arrives) → "压缩中断（未完成）".
    CompactionEnd {
        id: String,
        error: Option<String>,
    },
    /// `compaction/prune` — marker row "已修剪 · 约 -N tok"; the
    /// following surface-replace folds normally.
    CompactionPrune {
        tokens: Option<u64>,
    },
    /// host-facts: `image/offload` — the budget-driven offload record the
    /// host appends when a request exceeded the route image budget. Read-only
    /// presentation fact: dim marker row(s) naming each target; never
    /// interpreted as compaction or retry state.
    ImageOffload {
        targets: Vec<ImageOffloadTarget>,
    },
    /// `request/header` with `data.reason == 'change'` → dim meta row
    /// "模型/配置变更 → <provider/model>". `initial`/`resume` create NO node.
    RequestHeaderChange {
        provider: String,
        model: String,
    },
    /// `request/context` → dim meta row "路由 → <provider/model> · ctx
    /// <contextWindow>". `initial`/`resume` create NO node. Absent segments
    /// are hidden (hide rather than show "· ctx 0").
    RequestContext {
        provider: String,
        model: String,
        context_window: Option<u64>,
    },
    /// `session/end-seed` — any still-pending compaction start becomes
    /// "压缩中断（未完成）". Live pending stays pending (the fold is a pure
    /// function of the event sequence; no side-effects on the live state).
    SessionEndSeed,
    Generic {
        title: String,
        body: String,
    },
}

#[derive(Debug, Clone)]
pub struct AppliedPresentation {
    pub surface_replaced: bool,
    pub mutation: PresentationMutation,
    /// `source_event_seqs` from the `surfaceOp: replace` envelope. The
    /// fold uses these to mark existing nodes as `shadowed`. Absent/empty
    /// means "do NOT guess a range" (宁缺毋错).
    pub source_event_seqs: Option<Vec<u32>>,
    /// Tool node ids that this `turn/end` fold settled into the typed
    /// interrupted state (`finalize_turn`). This is a per-event presentation
    /// fact for print-once consumers (Minimal commits each one once); every
    /// other event carries an empty list. It is not durable state or a second
    /// message source.
    pub finalized_tool_ids: Vec<u64>,
}

impl AppliedPresentation {
    /// build the mutation from a TS display hint, or `None` when the hint
    /// carries no node semantics (fall back to the existing kind mapping).
    fn from_hint(event: &PresentationEvent, hint: &DisplayHint) -> Option<PresentationMutation> {
        if hint.node == Some(false) {
            return Some(
                match hint
                    .title
                    .as_deref()
                    .filter(|title| !title.trim().is_empty())
                {
                    Some(title) => PresentationMutation::Title {
                        title: title.to_string(),
                    },
                    None => PresentationMutation::SessionMeta,
                },
            );
        }
        let item = hint.item.as_deref()?;
        let label = hint
            .label
            .as_deref()
            .filter(|label| !label.trim().is_empty())
            .unwrap_or(event.kind.as_str())
            .to_string();
        let body = hint
            .body
            .clone()
            .or_else(|| readable_payload_text(&event.payload))
            .unwrap_or_default();
        Some(PresentationMutation::Info {
            item: item.to_string(),
            label,
            body,
        })
    }

    fn from_event(event: &PresentationEvent) -> Self {
        let mutation = if let Some(hint) = &event.display
            && let Some(mutation) = Self::from_hint(event, hint)
        {
            mutation
        } else {
            match event.kind.as_str() {
                "system_message" | "developer_message" => PresentationMutation::RoleMessage {
                    role: tr(if event.kind == "system_message" {
                        k::FS_SYSTEM_MESSAGE
                    } else {
                        k::FS_DEVELOPER_MESSAGE
                    })
                    .into(),
                    text: payload_text(&event.payload).unwrap_or_default(),
                },
                "workspace_changes" => PresentationMutation::WorkspaceChanges {
                    title: event
                        .payload
                        .get("turn")
                        .and_then(|v| v.as_u64())
                        .map(|turn| tw!(k::FS_WORKSPACE_CHANGES_TURN, "n" => turn))
                        .unwrap_or_else(|| tr(k::FS_WORKSPACE_CHANGES).into()),
                },
                kind::USER_MESSAGE => PresentationMutation::User {
                    text: payload_text(&event.payload),
                    source: event
                        .payload
                        .get("source")
                        .filter(|source| source.is_object() || source.is_array())
                        .cloned(),
                },
                // Whitespace-only assistant content is not a visible reply (a
                // tool-only step still emits `content: "\n"`, reasoning models
                // may send `thinking: " "`). Letting it through creates an
                // Assistant node whose empty body renders the defensive bare
                // `◆` row, or an empty Thinking row. Real text/thinking keeps
                // its exact bytes; the step's usage remains in the turn
                // aggregate. The Session Log is untouched.
                kind::ASSISTANT_CHUNK if event.payload["abandoned"] == true => {
                    PresentationMutation::AssistantAttempt { title: None }
                }
                kind::ASSISTANT_ATTEMPT => {
                    let key = match event.payload["finish"]["kind"].as_str() {
                        Some("max-tokens") => k::FS_ATTEMPT_LIMIT,
                        Some("error") => k::FS_ATTEMPT_FAILURE,
                        _ => k::FS_ATTEMPT,
                    };
                    PresentationMutation::AssistantAttempt {
                        title: Some(tw!(key, "seq" => event.seq)),
                    }
                }
                kind::ASSISTANT_CHUNK => PresentationMutation::AssistantChunk {
                    text: payload_text(&event.payload).filter(|text| !text.trim().is_empty()),
                    thinking: payload_thinking(&event.payload)
                        .filter(|thinking| !thinking.trim().is_empty()),
                },
                kind::ASSISTANT_MESSAGE => PresentationMutation::AssistantMessage {
                    text: payload_text(&event.payload).filter(|text| !text.trim().is_empty()),
                    thinking: payload_thinking(&event.payload)
                        .filter(|thinking| !thinking.trim().is_empty()),
                },
                kind::TOOL_CALL => PresentationMutation::ToolCall {
                    name: payload_str(&event.payload, "name").unwrap_or_else(|| "tool".into()),
                    call_id: payload_str(&event.payload, "callId").unwrap_or_default(),
                    turn: payload_u64(&event.payload, "turn"),
                    step: payload_u64(&event.payload, "step"),
                    view: event.payload.get("view").cloned(),
                    // the complete raw argument string, forwarded verbatim by
                    // the TS fold. Kept out of the presenter view on purpose.
                    arguments: payload_str(&event.payload, "arguments"),
                },
                kind::TOOL_RESULT => PresentationMutation::ToolResult {
                    name: payload_str(&event.payload, "name").unwrap_or_else(|| "tool".into()),
                    call_id: payload_str(&event.payload, "callId").unwrap_or_default(),
                    turn: payload_u64(&event.payload, "turn"),
                    step: payload_u64(&event.payload, "step"),
                    view: event.payload.get("view").cloned().map(|mut view| {
                        crate::work_surfaces::output::clean_presenter(&mut view);
                        view
                    }),
                    // DSH `tool/result` carries `error?: { name, code }` (an
                    // object; unchanged rc.7 → 0.1.5-rc.1, Reference/08 §5.2); the presenter path normalizes it
                    // to `error: true`. Any non-null/absent-error shape must be
                    // read as failed — a boolean false stays a success. Misreading
                    // the object as success previously let failed tools into the
                    // read/search summary group.
                    failed: payload_error_flag(&event.payload),
                    // host-facts: the raw user-facing deny reason, present
                    // only when the projection forwarded one (deny paths; the
                    // synthetic failure shapes never carry it).
                    reason: payload_str(&event.payload, "reason")
                        .map(|s| crate::work_surfaces::output::plain(&s)),
                    // complete durable result facts (raw content/meta,
                    // boolean isError, event-level error name/code, paired raw
                    // arguments). Absent fields stay absent.
                    is_error: event
                        .payload
                        .get("isError")
                        .and_then(|value| value.as_bool()),
                    raw_content: event.payload.get("rawContent").cloned(),
                    raw_meta: event.payload.get("rawMeta").cloned(),
                    error_name: payload_str(&event.payload, "errorName"),
                    error_code: payload_str(&event.payload, "errorCode"),
                    arguments: payload_str(&event.payload, "arguments"),
                },
                kind::STEP => PresentationMutation::Step {
                    step: event.payload.get("step").and_then(|value| value.as_u64()),
                    boundary: payload_str(&event.payload, "boundary"),
                },
                kind::TURN => PresentationMutation::Turn {
                    turn: event.payload.get("turn").and_then(|value| value.as_u64()),
                    reason: event.payload.get("reason").cloned(),
                    usage: payload_turn_usage(&event.payload),
                    decode_stats: payload_turn_decode_stats(&event.payload),
                },
                kind::APPROVAL_REQUEST => PresentationMutation::ApprovalRequest,
                kind::APPROVAL_DECIDED => PresentationMutation::ApprovalDecided {
                    outcome: payload_str(&event.payload, "outcome")
                        .unwrap_or_else(|| "decided".into()),
                },
                kind::LLM_RETRY => PresentationMutation::Retry {
                    failure: payload_str(&event.payload, "failure").or_else(|| {
                        event
                            .payload
                            .get("failure")
                            .and_then(|failure| failure.get("message"))
                            .and_then(|message| message.as_str())
                            .map(String::from)
                    }),
                    attempt: event
                        .payload
                        .get("retry")
                        .and_then(|value| value.as_u64())
                        .and_then(|value| u32::try_from(value).ok()),
                    max_attempts: event
                        .payload
                        .get("maxRetries")
                        .and_then(|value| value.as_u64())
                        .and_then(|value| u32::try_from(value).ok()),
                },
                kind::LLM_RETRY_STARTED => PresentationMutation::RetryStarted,
                kind::COMPACTION_START => PresentationMutation::CompactionStart {
                    id: payload_str(&event.payload, "compactionId").unwrap_or_default(),
                },
                kind::COMPACTION_SUMMARY => {
                    // Advisory single pending slot: render the provider/model and
                    // shadowed token count as a compact annotation string. The
                    // annotation is rendered onto the immediately following
                    // surface-replace marker's meta line (official shadow-price
                    // protocol: the replacement pairs with the metering event
                    // directly before it).
                    let provider = payload_str(&event.payload, "provider");
                    let model = payload_str(&event.payload, "model");
                    let shadowed = event
                        .payload
                        .get("shadowedTokenCount")
                        .and_then(|v| v.as_u64());
                    let mut annotation = tr(k::FS_COMPACTION_SUMMARY).to_string();
                    if provider.is_some() || model.is_some() {
                        annotation.push_str(" · ");
                        match (&provider, &model) {
                            (Some(p), Some(m)) => annotation.push_str(&format!("{p}/{m}")),
                            (Some(p), None) => annotation.push_str(p),
                            (None, Some(m)) => annotation.push_str(m),
                            (None, None) => {}
                        }
                    }
                    if let Some(n) = shadowed {
                        annotation.push_str(&tw!(
                            k::FS_SHADOW_TOKENS,
                            "n" => crate::tui::format_tokens_short(n)
                        ));
                    }
                    let annotation = (provider.is_some() || model.is_some() || shadowed.is_some())
                        .then_some(annotation);
                    let text: String = event
                        .payload
                        .get("summary")
                        .and_then(serde_json::Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter(|block| block["type"] == "text")
                        .filter_map(|block| block["text"].as_str())
                        .collect();
                    PresentationMutation::CompactionSummary {
                        tokens: shadowed,
                        text: (!text.trim().is_empty()).then_some(text),
                        id: payload_str(&event.payload, "compactionId").unwrap_or_default(),
                        annotation,
                    }
                }
                kind::COMPACTION_END => PresentationMutation::CompactionEnd {
                    id: payload_str(&event.payload, "compactionId").unwrap_or_default(),
                    error: payload_str(&event.payload, "error"),
                },
                kind::COMPACTION_PRUNE => PresentationMutation::CompactionPrune {
                    // Official `compaction/prune` data: `{ shadowedRange,
                    // shadowedSeqs, shadowedTokenCount }` — no `compactionId`, no
                    // `tokens` field. The price pairs with the immediately
                    // following surface replace.
                    tokens: event
                        .payload
                        .get("shadowedTokenCount")
                        .and_then(|v| v.as_u64()),
                },
                kind::IMAGE_OFFLOAD => PresentationMutation::ImageOffload {
                    // Official `image/offload` data: `{ targets: [{ seq,
                    // imageIndexes }] }` (host-facts evidence). Defensive
                    // extraction: unknown/absent members degrade to a target with
                    // an empty index list, never a dropped event. The derived
                    // `resolved: [{ seq, names }]` annotation (attachment names
                    // the TS projector read from the original target content)
                    // merges by seq — a target without a resolved entry keeps an
                    // empty name list.
                    targets: {
                        let resolved: HashMap<u64, Vec<String>> = event
                            .payload
                            .get("resolved")
                            .and_then(|v| v.as_array())
                            .map(|entries| {
                                entries
                                    .iter()
                                    .filter_map(|entry| {
                                        let seq = entry.get("seq").and_then(|v| v.as_u64())?;
                                        let names = entry
                                            .get("names")
                                            .and_then(|v| v.as_array())?
                                            .iter()
                                            .filter_map(|n| n.as_str().map(str::to_string))
                                            .collect();
                                        Some((seq, names))
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        event
                            .payload
                            .get("targets")
                            .and_then(|v| v.as_array())
                            .map(|targets| {
                                targets
                                    .iter()
                                    .map(|target| {
                                        let seq =
                                            target.get("seq").and_then(|v| v.as_u64()).unwrap_or(0);
                                        ImageOffloadTarget {
                                            seq,
                                            image_indexes: target
                                                .get("imageIndexes")
                                                .and_then(|v| v.as_array())
                                                .map(|indexes| {
                                                    indexes
                                                        .iter()
                                                        .filter_map(|n| n.as_u64())
                                                        .collect()
                                                })
                                                .unwrap_or_default(),
                                            names: resolved.get(&seq).cloned().unwrap_or_default(),
                                        }
                                    })
                                    .collect()
                            })
                            .unwrap_or_default()
                    },
                },
                kind::REQUEST_HEADER => {
                    // only `reason: "change"` renders the dim meta row
                    // ("模型/配置变更 → provider/model"); `initial`/`resume` feed
                    // the Status durable fallback only and create no node. The
                    // official data nests the route under `header.config`.
                    let reason = event.payload.get("reason").and_then(|v| v.as_str());
                    let config = event
                        .payload
                        .get("header")
                        .and_then(|header| header.get("config"));
                    let provider = config
                        .and_then(|config| config.get("provider"))
                        .and_then(|v| v.as_str());
                    let model = config
                        .and_then(|config| config.get("model"))
                        .and_then(|v| v.as_str());
                    if reason == Some("change")
                        && let (Some(provider), Some(model)) = (provider, model)
                    {
                        PresentationMutation::RequestHeaderChange {
                            provider: provider.to_string(),
                            model: model.to_string(),
                        }
                    } else {
                        PresentationMutation::SessionMeta
                    }
                }
                kind::REQUEST_CONTEXT => PresentationMutation::RequestContext {
                    // Official `request/context` data is flat:
                    // `{ provider, model, contextWindow? }`.
                    provider: payload_str(&event.payload, "provider").unwrap_or_default(),
                    model: payload_str(&event.payload, "model").unwrap_or_default(),
                    context_window: event.payload.get("contextWindow").and_then(|v| v.as_u64()),
                },
                kind::SESSION_END_SEED => PresentationMutation::SessionEndSeed,
                kind::SESSION_META | kind::SHELL_PROMPT => {
                    // Meta envelope events without fold behavior (todo/write,
                    // approval/policy, command/*, permission/*, sandbox/*): no
                    // node, no agent-status change.
                    PresentationMutation::SessionMeta
                }
                kind::TODO_WRITE => match parse_todo(&event.payload) {
                    Some(todos) => PresentationMutation::TodoWrite { todos },
                    None => PresentationMutation::Generic {
                        title: event.kind.clone(),
                        body: serde_json::to_string_pretty(&event.payload)
                            .unwrap_or_else(|_| "<unserializable>".into()),
                    },
                },
                _ => PresentationMutation::Generic {
                    title: event.kind.clone(),
                    body: readable_payload_text(&event.payload).unwrap_or_else(|| {
                        serde_json::to_string_pretty(&event.payload)
                            .unwrap_or_else(|_| "<unserializable>".into())
                    }),
                },
            }
        };
        Self {
            surface_replaced: event.is_surface_replace(),
            mutation,
            source_event_seqs: event.source_event_seqs.clone(),
            finalized_tool_ids: Vec::new(),
        }
    }
}

/// Presentation-only fallback; leave the original extension payload intact.
fn readable_payload_text(payload: &serde_json::Value) -> Option<String> {
    payload
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            ["text", "message", "summary"].into_iter().find_map(|key| {
                payload
                    .get(key)
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
            })
        })
        .map(String::from)
}

/// The same role heading accompanies Minimal live commits and history replay.
/// The one Session Log-derived presentation model shared by both renderers.
///
/// `nodes` is the complete logical history. Minimal consumes the semantic
/// mutation returned by [`PresentationModel::apply`] to maintain only its
/// print-once frontier/live viewport; Fullscreen owns the navigation/layout
/// fields below. There is deliberately no second Fullscreen event fold.
pub struct PresentationModel {
    nodes: Vec<FullscreenNode>,
    /// Cached projected index (visible node order, tool runs merged into
    /// summary-group headers). Rebuilt only when an event structurally changes
    /// the projection; the idle frame never re-projects the full history.
    entries: Vec<ProjectedNode>,
    /// Entry indices of the projected user prompts in ascending order. The
    /// sticky header needs the last prompt scrolled past and its successor —
    /// never a full-history scan on the frame path. Rebuilt with the
    /// projection (structural change) and appended at the tail.
    user_prompt_entries: Vec<usize>,
    /// Any selectable id (entry primary id, and member ids of a collapsed
    /// group header) → entry index. O(1) selection/anchor resolution on the
    /// frame path instead of a per-frame linear scan.
    entry_index: HashMap<u64, usize>,
    /// Source node id → index in `nodes` (append-only, so the map never
    /// shifts). Kills the per-projected-node `nodes.iter().find(...)` scan.
    node_index: HashMap<u64, usize>,
    /// `callId` → node indices carrying that exact id. Tool call/result
    /// pairing starts from this candidate set instead of scanning the whole
    /// history for every event (the exact-occurrence rule still decides
    /// uniqueness and coordinates). Rebuilt when a node is removed/merged.
    call_candidates: HashMap<String, Vec<usize>>,
    /// Node ids of Tool nodes still waiting for a result or a turn boundary.
    /// `finalize_turn` scans only this set, never the whole history.
    unsettled_tools: Vec<u64>,
    /// Source event `seq` → node indices carrying that seq. A `surfaceOp:
    /// replace` shadow pass marks exactly the named seqs, so it must not scan
    /// every node (a single-seq replacement per tool result made that scan
    /// quadratic over a long replay). Rebuilt when a node is removed.
    seq_nodes: HashMap<u32, Vec<usize>>,
    /// Image offload controls can overtake their queued user message.
    pending_user_updates: HashMap<u32, String>,
    /// True while a dedicated history batch is being folded. Projected entries
    /// and the render cache cannot be observed mid-batch, so their per-event
    /// maintenance is deferred to one rebuild at batch end (the plan's
    /// "defer projection/layout rebuild until batch end").
    history_fold_active: bool,
    /// true once a transient/non-durable frame (assistant/thinking
    /// chunk, live-only update) touched the node model. Such a prefix must
    /// never be stashed in `PureHistory` until an authoritative durable rebuild
    /// (full replay / delta restore / session reset) replaces the model.
    history_transient_touched: bool,
    /// Parallel per-entry estimated row counts (cache-aware; exact once an
    /// entry is materialized). Maintained incrementally.
    est_rows: Vec<usize>,
    /// Fenwick tree over `est_rows` (1-based): O(log N) prefix sums / total
    /// on the frame path instead of O(N) sums. Append/splice mutations only
    /// keep `est_rows`/`est_total` in sync and mark `tree_dirty`; the tree is
    /// rebuilt once at the start of the next frame (O(N), per event — never
    /// per idle frame), because Fenwick point-adds are only valid on a
    /// fixed-size tree.
    est_bit: Vec<usize>,
    est_total: usize,
    tree_dirty: bool,
    /// Deterministic per-frame work instrumentation (see [`WorkBudget`]).
    work: WorkBudget,
    next_id: u64,
    current_turn: u64,
    turn_scope_counter: u64,
    turn_scope_turn: Option<u64>,
    last_turn_end: Option<TurnEndBoundary>,
    in_explicit_turn: bool,
    turn_scope_closed: bool,
    assistant_id: Option<u64>,
    thinking_id: Option<u64>,
    selected_id: Option<u64>,
    debug_detail_selection: Option<u64>,
    focus: FullscreenFocus,
    follow: bool,
    scroll_top: usize,
    anchor: Option<StableAnchor>,
    pub(crate) pending_reading: Option<ReadingPosition>,
    pub(crate) reading_selection: bool,
    viewer: Option<BlockViewer>,
    viewer_cache_rebuilds: usize,
    /// current standing plan. This is the sole Todo fold for replay, live,
    /// resume, fork and resync; the Session Log event itself remains durable
    /// elsewhere.
    todo: TodoModel,
    /// effective `showTimeline` setting mirrored from the one TS
    /// `display_config` snapshot. Not persisted here.
    show_timeline: bool,
    /// 用户级 thinking 默认展开态（`display_config.thinking.default`）。不是
    /// 第二份持久设置：仅镜像 TS 的用户层有效值。
    thinking_default: ThinkingDefault,
    display_preset: Option<String>,
    display_items: HashMap<String, bool>,
    cache: HashMap<(u64, u64, u16, bool, bool), read::CachedLines>, // last bool = completion hover variant
    cached_ids: HashSet<u64>,
    last_width: u16,
    last_height: u16,
    last_total_rows: usize,
    last_row_ids: Vec<Option<u64>>,
    /// Rows painted by the sticky prompt strip. They carry the prompt's node
    /// id for click/double-click, but scroll/anchor gestures must land on real
    /// content below the strip (the strip replicates an off-screen block).
    last_row_sticky: Vec<bool>,
    last_row_node_offsets: Vec<Option<usize>>,
    last_row_titles: Vec<bool>,
    /// completion hover: per painted row, the completion marker's
    /// total-usage hit band (`node_id`, start column, end column, exclusive)
    /// in the same coordinate space as mouse columns. The marker row itself is
    /// not selectable, so this is the only mouse target for its usage text.
    last_row_completion_usage: Vec<Option<(u64, usize, usize)>>,
    /// The completion marker whose usage text is currently hovered; render
    /// appends its bucket detail in place until the pointer leaves.
    completion_hover: Option<u64>,
    timeline_rect: Option<Rect>,
    /// The reader modal rect actually painted this frame. Mouse routing uses
    /// it in both Fullscreen and Minimal; no second geometry calculation.
    reader_modal: Option<crate::render::sheet::SheetFrameLayout>,
    manual_scroll_pending: bool,
    tool_group_epoch: u64,
    pub(crate) orca: bool,
    pub(crate) change_actions: Vec<crate::dto::TuiAction>,
    pending_group_hooks: HashSet<(String, String)>,
    expanded_tool_groups: HashSet<u64>,
    materialized_body_bytes: usize,
    last_row_texts: Vec<String>,
    read_layout: crate::tui::selection::Layout,
    read_revision: u64,
    /// scrollbar thumb is being dragged (Down on the track arms,
    /// Left-up anywhere disarms). While armed, Drag events on the grab zone
    /// keep mapping to scroll offsets.
    scrollbar_drag: bool,
    /// Shell execution identity (executionId) → node id.
    /// Tracks the latest Shell node for each execution, enabling upsert on
    /// lifecycle seq updates (latest-wins) without creating duplicate nodes.
    shell_nodes: HashMap<String, u64>,
    /// Actual ids of non-waking plugin notices persisted by the Shell
    /// lifecycle. The following official user_message is folded into the
    /// existing Shell node instead of being misattributed as a human bubble.
    shell_notice_message_ids: HashSet<String>,
    /// Access belongs to this window, never to a cached history prefix.
    pub(crate) fork_allowed: bool,
    /// Turn scope → durable closing facts, including the rows emitted by the end itself.
    turn_ends: HashMap<u64, TurnEnd>,
    /// 回合导航：全部回合的组头锚（turn/start 侧，事件序）。轮跳
    /// （⇧H/⇧L）、/jump、rail tick、当前回合指示共用这一份锚表；会话重置随
    /// `PresentationModel::new()` 归零。
    turn_starts: Vec<TurnAnchor>,
    /// 回合号 → 结束态（turn/end 折出；同号重写后者覆盖，与 fork.ts
    /// 的日志序去重同口径）。
    turn_outcomes: HashMap<u64, TurnOutcome>,
    /// latest per-frame rail geometry (renderer + mouse share it).
    last_rail: Option<TimelineRail>,
    /// hovered rail part; cleared when the rail is rebuilt without it.
    last_rail_hover: Option<TimelineRailHit>,
    /// hover preview text for a tick, derived from the same turn label as
    /// `/jump` rows. Never a second turn/message store.
    hover_preview: Option<(u64, String)>,
    /// pending compaction state (advisory single pending slot).
    /// `pending_compaction_start` carries the `compaction/start` identity plus
    /// the node id of its "压缩中…" marker so the lifecycle can SETTLE that
    /// node in place (replace → "上下文已压缩", end-error → "压缩失败：…",
    /// end-seed / log-tail → "压缩中断（未完成）") instead of stacking a second
    /// marker row. Cleared on `compaction/end`.
    pending_compaction_start: Option<PendingCompactionStart>,
    /// Standalone metering (prune or summary without start) belongs only
    /// to the immediately following replacement or orphan marker.
    pending_compaction_summary: Option<PendingCompactionSummary>,
    /// a replay batch ended while the replayed
    /// log tail was still withheld (ingress overflow / seq gap → host
    /// snapshot pending). The batch tail is then NOT the log tail, so the
    /// tail-orphan resolution stays parked here and fires exactly once after
    /// the covering snapshot suffix completes the prefix — or never, if the
    /// tail never becomes authoritative. Live sessions never set this.
    replay_tail_orphan_owed: bool,
    /// `step/start` envelope time of the current step (durable). The
    /// Assistant metadata row renders the durable difference to the assistant
    /// event's time as the step's elapsed time. Absent → no elapsed segment.
    step_start_time: Option<f64>,
    /// host timezone offset for timestamp rendering — JS
    /// `getTimezoneOffset()` semantics (minutes BEHIND UTC; UTC+8 → -480).
    /// Carried once on the `chat_start` control payload; `0` (absent) renders
    /// UTC. Pure render input: the fold itself stays a pure function of the
    /// event sequence.
    tz_offset_minutes: i64,
    /// retry 投影（只投影，不实现重试）。Fullscreen
    /// 把 `llm/retry` 的 headline 投到状态行「⏳ 重试中 · headline」黄；下一次
    /// attempt（`llm/retry-started`）或 turn 边界清除。Minimal 的同源投影走
    /// TimelineModel 自己的 `RetryState`。
    retrying: Option<String>,
    /// 当前 turn 的 `turn/start` 信封时间（epoch ms）。completed
    /// 的 `turn/end` 折出耗时并落「● 回合完成 · …」dim 标记节点；缺任一侧
    /// 不显示数值。
    turn_start_time: Option<f64>,
    /// current presentation session identity (`chat_start`/`session_reset`
    /// payload). Used only to distinguish inherited (copied-history) job
    /// ownership: an original owner different from this id is historical, and
    /// copied history never transfers parent job controls.
    session_id: Option<String>,
    /// Evidenced working directory for the active session (from runtime-context
    /// `working-directory:current` or event payload `cwd`).
    session_cwd: Option<String>,
    /// Durable job facts by original owner and jobId (`job/registered` + `job/settled`).
    /// This index is derived from the Session Log only; it is never a second
    /// authoritative message store.
    job_facts: HashMap<JobKey, crate::work_surfaces::JobFact>,
    /// the execution node folded by the CURRENT presentation event. Used
    /// only by the caller that just applied the event (Minimal binds its
    /// printed commit to this occurrence); never a durable index and never a
    /// cross-event relationship guess.
    last_folded_execution: Option<u64>,
    /// Original owner and jobId → one primary presentation node (tool node when the
    /// exact occurrence matched, manual-shell node when the shell record
    /// carried the jobId, otherwise the honest unknown-relation task node).
    /// Joins are recomputed from `job_facts` intervals; there is no
    /// callId-keyed index and no hidden batch buffer.
    job_nodes: HashMap<JobKey, u64>,
    /// terminal facts carried by a settlement `job_output` batch for a job
    /// whose durable registration append failed. Presentation fact only, used
    /// when no durable `job/settled` exists; a durable fact supersedes it.
    observed_settlements: HashMap<JobKey, crate::work_surfaces::JobSettledDto>,
    /// Accepted process-live state by original owner and jobId (`running` /
    /// `stopping` only). Replaced wholesale from each accepted
    /// `work_surface_snapshot`.
    live_job_states: HashMap<JobKey, LiveJobState>,
    // NOTE: `job_facts`, `job_nodes`, `observed_settlements` and
    // `live_job_states` are
    // DERIVED presentation indexes rebuilt from the durable Session Log fold.
    // They are never persisted and never a second authoritative message or
    // execution store; a session reset/new model rebuilds them.
}

/// Official turn cache-hit percentage. Requires both optional cache buckets
/// (the aggregate only carries them when every attempt reported them), so the
/// prompt total — uncached + cache read + cache write — is exact. Never
/// invented from a partial bucket; a non-exact 100% is clamped to 99 (same
/// honesty rule as the statusline/config percentages).
fn turn_usage_cache_hit_pct(usage: &TurnTokenUsage) -> Option<u32> {
    let cache_read = usage.cache_read_tokens?;
    let cache_write = usage.cache_write_tokens?;
    let prompt = usage
        .uncached_input_tokens
        .checked_add(cache_read)?
        .checked_add(cache_write)?;
    if prompt == 0 {
        return None;
    }
    let mut pct = ((cache_read as u128 * 100 + prompt as u128 / 2) / prompt as u128) as u32;
    if pct == 100 && cache_read as u128 != prompt as u128 {
        pct = 99;
    }
    Some(pct)
}

fn turn_cache_details(usage: &TurnTokenUsage, format: fn(u64) -> String) -> [String; 2] {
    let bucket = |value: Option<u64>| {
        value
            .map(format)
            .unwrap_or_else(|| tr(k::USAGE_NO_DATA).to_owned())
    };
    [
        tw!(k::HOVER_USAGE_CACHE_READ, "n" => bucket(usage.cache_read_tokens)),
        tw!(k::HOVER_USAGE_CACHE_WRITE, "n" => bucket(usage.cache_write_tokens)),
    ]
}

/// The short detail appended to the completion row while the pointer rests on
/// its total-usage segment: cache hit rate (only when exact), uncached input,
/// cache read/write and output, plus reasoning when reported. Missing cache
/// buckets are labelled separately. Moving away restores the plain row.
fn turn_usage_hover_detail(usage: &TurnTokenUsage) -> Option<String> {
    let mut segments = Vec::new();
    if let Some(pct) = turn_usage_cache_hit_pct(usage) {
        segments.push(tw!(k::HOVER_USAGE_CACHE, "pct" => pct));
    }
    segments.push(tw!(
        k::HOVER_USAGE_UNCACHED_INPUT,
        "n" => crate::tui::format_tokens_total(usage.uncached_input_tokens)
    ));
    segments.extend(turn_cache_details(usage, crate::tui::format_tokens_total));
    segments.push(tw!(
        k::HOVER_USAGE_OUTPUT,
        "n" => crate::tui::format_tokens_total(usage.output_tokens)
    ));
    if let Some(reasoning) = usage.reasoning_tokens {
        segments.push(tw!(
            k::HOVER_USAGE_REASONING,
            "n" => crate::tui::format_tokens_total(reasoning)
        ));
    }
    (!segments.is_empty()).then(|| segments.join(" · "))
}

/// Full per-turn detail opened by `e` on the completion marker: the official
/// total, every available bucket, a reportable cache-hit rate, the durable
/// elapsed, local end time and contributing routes.
fn turn_usage_expanded_detail(
    usage: &TurnTokenUsage,
    elapsed: Option<&str>,
    ended_clock: Option<&str>,
) -> String {
    let mut segments = vec![tw!(
        k::FS_TURN_TOTAL,
        "n" => crate::tui::format_tokens_total(usage.total_tokens)
    )];
    if let Some(detail) = turn_usage_hover_detail(usage) {
        segments.extend(detail.split(" · ").map(str::to_string));
    }
    if let Some(elapsed) = elapsed {
        segments.push(tw!(k::FS_ELAPSED, "d" => elapsed));
    }
    if let Some(ended) = ended_clock {
        segments.push(tw!(k::FS_TURN_ENDED, "t" => ended));
    }
    if let Some(routes) = usage.routes.as_ref().filter(|routes| !routes.is_empty()) {
        let routes = routes
            .iter()
            .map(|route| format!("{}/{}", route.provider, route.model))
            .collect::<Vec<_>>()
            .join(", ");
        segments.push(tw!(k::FS_TURN_ROUTE, "routes" => routes));
    }
    segments.join(" · ")
}

/// The turn-aggregate detail line used by the existing Error-block Viewer:
/// 「↑ 输入 · ↓ 输出 · 缓存读 … · 缓存写 … · 推理 … · 耗时 …」.
/// Built from the same `turnUsage` facts the completed marker uses.
fn turn_usage_detail(usage: &TurnTokenUsage, elapsed_ms: Option<u64>) -> Option<String> {
    let mut segments = vec![
        format!(
            "↑ {}",
            crate::tui::format_tokens_short(usage.uncached_input_tokens)
        ),
        format!("↓ {}", crate::tui::format_tokens_short(usage.output_tokens)),
    ];
    segments.extend(turn_cache_details(usage, crate::tui::format_tokens_short));
    if let Some(reasoning) = usage.reasoning_tokens {
        segments.push(tw!(
            k::HOVER_USAGE_REASONING,
            "n" => crate::tui::format_tokens_short(reasoning)
        ));
    }
    if let Some(ms) = elapsed_ms {
        segments.push(tw!(
            k::FS_ELAPSED,
            "d" => crate::tui::format_duration_turn(ms)
        ));
    }
    (!segments.is_empty()).then(|| segments.join(" · "))
}

#[derive(Debug, Clone)]
pub(crate) enum SummaryDocument {
    Other,
    Unavailable,
    Missing,
    Text(String),
}

/// identity of the still-open `compaction/start` (advisory single slot).
#[derive(Debug, Clone)]
struct PendingCompactionStart {
    annotation: Option<String>,
    document: SummaryDocument,
    id: String,
    /// Node id of the pending "压缩中…" marker; settled in place.
    node_id: u64,
}

/// 回合导航：一个回合的跳转锚 —— turn/start 折出的组头
/// 节点。`node_id` 单调递增，`turn_starts` 因此按事件序天然有序，可二分。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TurnAnchor {
    pub number: u64,
    pub node_id: u64,
}

/// The most recently closed turn's exact scope and raw log boundary, plus the
/// sole unfinished call identity seen during that turn's finalize traversal.
/// Used only to qualify pairing exceptions around that boundary; never a
/// second log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TurnEndBoundary {
    pub(crate) scope: u64,
    pub(crate) seq: u32,
    pub(crate) turn: Option<u64>,
    pub(crate) unfinished_call: Option<u64>,
}

/// The enclosing view owns the source instance and projection revision.
/// Only durable facts may move with a cached history prefix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnEnd {
    pub turn: u64,
    pub boundary: u32,
    pub reason: String,
    pub has_final_assistant_text: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BranchUnavailable {
    Interrupted,
    NoAssistantText,
    IncompleteProjection,
}

impl TurnEnd {
    /// Eligibility of the content only. Host access is checked at action time.
    pub fn timeline_branch(&self) -> Result<u32, BranchUnavailable> {
        match (self.reason.as_str(), self.has_final_assistant_text) {
            ("interrupted", _) => Err(BranchUnavailable::Interrupted),
            (_, None) => Err(BranchUnavailable::IncompleteProjection),
            (_, Some(false)) => Err(BranchUnavailable::NoAssistantText),
            (_, Some(true)) => Ok(self.boundary),
        }
    }
}

/// 回合结束态（rail tick 着色 + /jump 行前缀）。官方 TurnEndReason 词
/// 表（`failure_block` 同源）：completed → 成功；error/max-tokens → 失败；
/// aborted/interrupted → 取消；blocked 与未来新增 kind → 中性（
/// 未知态保持可见，不冒充成功）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnOutcome {
    Success,
    Failed,
    Cancelled,
    Neutral,
}

/// Official `TurnEndReason` vocabulary → typed outcome. ONE classifier for the
/// rail/jump colour and Minimal's error-block tone; never infer a failure from
/// localized text.
pub(crate) fn turn_outcome(reason: &serde_json::Value) -> TurnOutcome {
    match reason.get("kind").and_then(|kind| kind.as_str()) {
        Some("completed") => TurnOutcome::Success,
        Some("error" | "max-tokens") => TurnOutcome::Failed,
        Some("aborted" | "interrupted") => TurnOutcome::Cancelled,
        _ => TurnOutcome::Neutral,
    }
}

/// Title-row glyph for one official outcome. The body text keeps its own
/// official glyph (Minimal's single-line form); this icon labels the Fullscreen
/// status row itself. Cancellation/block/unknown never borrow the failure ⚠.
fn outcome_glyph(outcome: TurnOutcome) -> &'static str {
    match outcome {
        TurnOutcome::Success => "●",
        TurnOutcome::Failed => crate::status_symbols::glyph(crate::status_symbols::FAILED),
        TurnOutcome::Cancelled => crate::status_symbols::glyph(crate::status_symbols::CANCELLED),
        TurnOutcome::Neutral => crate::status_symbols::glyph(crate::status_symbols::PAUSED),
    }
}

/// Title/body tone for one official outcome: only a real failure is red;
/// cancellation, blocked and unknown endpoints stay on the warning tone,
/// matching Minimal's `PendingCommit::Error` split.
fn outcome_color(outcome: TurnOutcome) -> Color {
    match outcome {
        TurnOutcome::Failed => crate::theme::palette().accent_error,
        TurnOutcome::Success => crate::theme::palette().gray,
        TurnOutcome::Cancelled | TurnOutcome::Neutral => crate::theme::palette().warning,
    }
}

/// how a compaction lifecycle settled its pending marker.
#[derive(Debug, Clone)]
pub(crate) enum CompactionOutcome {
    /// `compaction/end` without error.
    Succeeded,
    /// `compaction/end` with an error string.
    Failed(String),
    /// Unmatched start at end-seed / log tail.
    Orphaned,
}

#[derive(Debug, Clone, Copy, Default)]
enum CompactionPrice {
    #[default]
    Unknown,
    Summary(u64),
    Prune(Option<u64>),
}

fn compaction_secondary() -> Style {
    if crate::theme::active_theme() == crate::theme::ThemeId::Terminal {
        Style::default()
    } else {
        Style::default().fg(crate::theme::palette().tool_object)
    }
}

impl CompactionPrice {
    fn label(self) -> String {
        match self {
            Self::Summary(n) | Self::Prune(Some(n)) => {
                tw!(k::FS_SHADOW_TOKENS, "n" => crate::tui::format_tokens_short(n))
            }
            _ => String::new(),
        }
    }

    fn tokens(self) -> Option<u64> {
        match self {
            Self::Summary(n) => Some(n),
            Self::Prune(Some(n)) => Some(n),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
struct PendingCompactionSummary {
    id: String,
    time: Option<f64>,
    annotation: Option<String>,
    price: CompactionPrice,
}

impl Default for PresentationModel {
    fn default() -> Self {
        Self::new()
    }
}

/// The IMMUTABLE, Session-Log-derived part of a presentation model.
///
/// This is the Unit 4 cache unit. It deliberately excludes everything that
/// belongs to the live interaction: composer/draft text, pending
/// approvals/questions, shell/pty handles, browser/viewer/selection/focus/
/// scroll and every per-frame render artefact. Those bind fresh from the live
/// session on a warm switch-back.
///
/// It DOES include everything the fold derives from durable events: the
/// presentation nodes themselves (titles, bodies, typed execution facts), the
/// conversation identity the nodes are owned by, turn anchors/outcomes, the
/// job relation indexes, the todo fold, the streaming-step clock inputs and
/// the advisory compaction slots.
///
/// Process-live facts (`live_job_states`, `observed_settlements`) are
/// deliberately absent: they are replaced wholesale by work-surface snapshots
/// and must always rebind from the live handle.
#[derive(Debug)]
pub struct PureHistory {
    pub(crate) nodes: Vec<FullscreenNode>,
    pub(crate) next_id: u64,
    pub(crate) current_turn: u64,
    pub(crate) turn_scope_counter: u64,
    pub(crate) turn_scope_turn: Option<u64>,
    pub(crate) last_turn_end: Option<TurnEndBoundary>,
    pub(crate) in_explicit_turn: bool,
    pub(crate) turn_scope_closed: bool,
    pub(crate) assistant_id: Option<u64>,
    pub(crate) thinking_id: Option<u64>,
    pub(crate) todo: TodoModel,
    pub(crate) tool_group_epoch: u64,
    pub(crate) pending_group_hooks: HashSet<(String, String)>,
    pub(crate) shell_nodes: HashMap<String, u64>,
    pub(crate) shell_notice_message_ids: HashSet<String>,
    pub(crate) turn_ends: HashMap<u64, TurnEnd>,
    pub(crate) turn_starts: Vec<TurnAnchor>,
    pub(crate) turn_outcomes: HashMap<u64, TurnOutcome>,
    pub(crate) pending_compaction_start: Option<PendingCompactionStart>,
    pub(crate) pending_compaction_summary: Option<PendingCompactionSummary>,
    pub(crate) replay_tail_orphan_owed: bool,
    pub(crate) step_start_time: Option<f64>,
    pub(crate) retrying: Option<String>,
    pub(crate) turn_start_time: Option<f64>,
    pub(crate) session_id: Option<String>,
    pub(crate) session_cwd: Option<String>,
    pub(crate) job_facts: HashMap<JobKey, crate::work_surfaces::JobFact>,
    pub(crate) job_nodes: HashMap<JobKey, u64>,
    /// the durable-derived ↑ prompt history of this session. Restored on
    /// a warm switch-back so the composer's history navigation works without a
    /// full replay.
    pub(crate) prompt_history: Vec<String>,
    /// the timeline's current turn/step counters (durable-derived).
    pub(crate) timeline_turn: u64,
    pub(crate) timeline_step: u64,
}

impl PureHistory {
    /// Accounted retained bytes (strings, raw tool payloads, presenter views,
    /// execution base bodies and per-node fixed overhead). Used by the
    /// byte-capped cache; it is a conservative estimate, not an allocator fact.
    /// raw tool JSON can dwarf the displayed body, so every retained
    /// field is counted or the LRU would under-count a one-line card holding
    /// megabytes.
    pub fn byte_size(&self) -> usize {
        const NODE_OVERHEAD: usize = 512;
        const SMALL_STRING_OVERHEAD: usize = 24;
        fn json_bytes(value: &serde_json::Value) -> usize {
            serde_json::to_vec(value).map_or(0, |bytes| bytes.len())
        }
        fn opt_json(value: Option<&serde_json::Value>) -> usize {
            value.map_or(0, json_bytes)
        }
        fn vec_strings(values: &[String]) -> usize {
            values
                .iter()
                .map(|value| value.len() + SMALL_STRING_OVERHEAD)
                .sum()
        }
        let mut total = NODE_OVERHEAD * self.nodes.len();
        for node in &self.nodes {
            total += node.title.len();
            total += node.body.len();
            if let Some(reason) = &node.failure_reason {
                total += reason.len();
            }
            for row in &node.execution_rows {
                total += row.len() + SMALL_STRING_OVERHEAD;
            }
            for row in &node.patch_rows {
                total += std::mem::size_of_val(row);
                use crate::render::tool::{FileDiffLine, PatchRow};
                total += match row {
                    PatchRow::Status(_) => 0,
                    PatchRow::Note(text) => text.len(),
                    PatchRow::File { path, diff, .. } => {
                        path.len()
                            + diff
                                .iter()
                                .map(|line| {
                                    let (FileDiffLine::Added(text)
                                    | FileDiffLine::Removed(text)
                                    | FileDiffLine::HunkHeader(text)) = line;
                                    std::mem::size_of_val(line) + text.len()
                                })
                                .sum::<usize>()
                    }
                };
            }
            for section in &node.execution_sections {
                for line in &section.lines {
                    total += line.display.len() + line.copy.as_deref().map_or(0, str::len);
                    total += line.delimiter.as_deref().map_or(0, str::len);
                }
            }
            total += node.usage_meta.as_deref().map_or(0, str::len);
            total += node.compaction_meta.as_deref().map_or(0, str::len);
            total += node.display_item.as_deref().map_or(0, str::len);
            total += node.settled_tool_name.as_deref().map_or(0, str::len);
            total += node.promoted_job.as_deref().map_or(0, str::len);
            total += node.error_name.as_deref().map_or(0, str::len);
            total += node.error_code.as_deref().map_or(0, str::len);
            total += node.call_id.as_deref().map_or(0, str::len);
            if let SummaryDocument::Text(text) = &node.summary {
                total += text.len();
            }
            total += node.user_source.as_ref().map_or(0, json_bytes);
            total += node.view.as_ref().map_or(0, json_bytes);
            total += node.raw_arguments.as_deref().map_or(0, str::len);
            total += opt_json(node.raw_result.as_ref());
            total += opt_json(node.result_meta.as_ref());
            total += node.working_dir.as_deref().map_or(0, str::len);
            for (_, text) in node.minimal_marker_rows.iter().flatten() {
                total += text.len();
            }
            if let Some(track) = node.execution.as_deref() {
                total += track.label.as_deref().map_or(0, str::len);
                total += track.call_id.as_deref().map_or(0, str::len);
                total += track.root_call_id.as_deref().map_or(0, str::len);
                total += track.base_body.as_deref().map_or(0, str::len);
                total += track.primary_copy.as_deref().map_or(0, str::len);
                total += track.status.as_deref().map_or(0, str::len);
                total += track.detail.as_deref().map_or(0, str::len);
                total += vec_strings(&track.job_ids);
                total += vec_strings(&track.owners);
                // Retained collection capacities (not just live lengths).
                total += track.job_ids.capacity() * std::mem::size_of::<String>();
                total += track.owners.capacity() * std::mem::size_of::<String>();
                for job in &track.observed.jobs {
                    total += job.job_id.len();
                    total += vec_strings(&job.channels);
                    total += vec_strings(&job.spill_paths);
                    total += job.chunks.capacity()
                        * std::mem::size_of::<crate::work_surfaces::JobChunkDto>();
                    for chunk in &job.chunks {
                        total += chunk.text.len();
                        total += chunk.channel.as_deref().map_or(0, str::len);
                    }
                }
                total += track.observed.jobs.capacity() * std::mem::size_of::<ObservedJob>();
            }
        }
        total += self.session_id.as_deref().map_or(0, str::len);
        total += self.session_cwd.as_deref().map_or(0, str::len);
        total += self.retrying.as_deref().map_or(0, str::len);
        // retained CONTAINER capacity, not just live lengths — a vec or
        // map that grew past its live size keeps the larger allocation.
        total += self.turn_starts.capacity() * std::mem::size_of::<TurnAnchor>();
        total += self.turn_outcomes.capacity()
            * (std::mem::size_of::<u64>() + std::mem::size_of::<TurnOutcome>());
        total += self.turn_ends.capacity() * std::mem::size_of::<(u64, TurnEnd)>();
        total += self
            .turn_ends
            .values()
            .map(|end| end.reason.capacity())
            .sum::<usize>();
        total += self
            .shell_nodes
            .iter()
            .map(|(key, _)| key.len() + SMALL_STRING_OVERHEAD)
            .sum::<usize>();
        total += self.shell_nodes.capacity()
            * (std::mem::size_of::<String>() + std::mem::size_of::<u64>());
        total += self
            .shell_notice_message_ids
            .iter()
            .map(|key| key.len() + SMALL_STRING_OVERHEAD)
            .sum::<usize>();
        total += self.shell_notice_message_ids.capacity() * std::mem::size_of::<String>();
        let key_bytes = |key: &JobKey| {
            key.id.len()
                + SMALL_STRING_OVERHEAD
                + key
                    .owner
                    .as_ref()
                    .map_or(0, |owner| owner.len() + SMALL_STRING_OVERHEAD)
        };
        for (key, fact) in &self.job_facts {
            total += key_bytes(key);
            total += fact.label.len();
            total += fact.kind.len();
            total += fact.job_id.len();
            total += fact.owner.as_deref().map_or(0, str::len);
            total += fact.status.as_deref().map_or(0, str::len);
            total += fact.cause.as_deref().map_or(0, str::len);
            total += fact.detail.as_deref().map_or(0, str::len);
            total += fact.call_id.as_deref().map_or(0, str::len);
            total += fact.root_call_id.as_deref().map_or(0, str::len);
        }
        total += self.job_facts.capacity()
            * (std::mem::size_of::<JobKey>()
                + std::mem::size_of::<crate::work_surfaces::JobFact>());
        total += self.job_nodes.keys().map(key_bytes).sum::<usize>();
        total += self.job_nodes.capacity()
            * (std::mem::size_of::<JobKey>() + std::mem::size_of::<u64>());
        // the todo fold carries the WHOLE item list — todo/write replaces
        // it with an arbitrary-length array without producing display nodes, so
        // its content strings and the retained vector capacity must count or a
        // megabyte-sized todo sails past the budget unnoticed.
        for item in self.todo.items() {
            total += item.content.len() + item.status.len() + 2 * SMALL_STRING_OVERHEAD;
        }
        total += self.todo.items_capacity() * std::mem::size_of::<TodoItem>();
        // the durable-derived ↑ prompt history travels with the prefix.
        total += vec_strings(&self.prompt_history);
        total += self.prompt_history.capacity() * std::mem::size_of::<String>();
        // conservative bounds for the remaining advisory slots.
        if let Some(pending) = &self.pending_compaction_start {
            total += pending.id.len() + SMALL_STRING_OVERHEAD;
            total += pending.annotation.as_deref().map_or(0, str::len);
            if let SummaryDocument::Text(text) = &pending.document {
                total += text.len();
            }
        }
        if let Some(pending) = &self.pending_compaction_summary {
            total += pending.id.len() + SMALL_STRING_OVERHEAD;
            total += pending.annotation.as_deref().map_or(0, str::len);
        }
        total
    }

    /// How many presentation nodes this prefix holds (diagnostics).
    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }
}

pub(crate) fn is_timeline_write_tool(name: &str) -> bool {
    matches!(name, "timeline_tree" | "timeline_tasks")
}

pub(crate) fn is_timeline_plan_tool(name: &str) -> bool {
    is_timeline_write_tool(name) || matches!(name, "timeline_read" | "timeline_pull")
}

mod activity;
mod changes;
mod fold;
mod input;
mod projection;
mod search;
mod state;
mod sticky;
mod text;
#[cfg(test)]
mod gesture {
    use crate as dsh_build_tui;
    include!("../tests/support/reading.rs");
}
#[cfg(test)]
mod timeline_layout_tests;
mod viewport;

impl PresentationModel {}

/// projection shared by Minimal scrollback and Fullscreen Timeline.
/// It only describes the DSH-owned outcome and recovery affordance; the TUI
/// does not invent retry, rollback, or rate-limit policy.
///
/// the block is split into an outcome glyph + a specific head (the row
/// title in Fullscreen) and a detail (the provider message / recovery hint).
/// Minimal prints `glyph head · detail` as one wrapped row; Fullscreen prints
/// the head as the row title and the detail below it, so exactly one glyph
/// exists per failed turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FailureBlock {
    pub code: Option<String>,
    pub glyph: &'static str,
    pub head: String,
    pub detail: String,
}

impl FailureBlock {
    /// One-line form (Minimal scrollback / replay).
    pub fn line(&self) -> String {
        if self.detail.is_empty() || missing_image(self.code.as_deref()) {
            format!("{} {}", self.glyph, self.head)
        } else {
            format!("{} {} · {}", self.glyph, self.head, self.detail)
        }
    }

    /// Fullscreen row title: the official glyph + the specific cause.
    pub fn title(&self) -> String {
        format!("{} {}", self.glyph, self.head)
    }
}

pub(crate) fn missing_image(code: Option<&str>) -> bool {
    code == Some("ATTACHMENT_NOT_FOUND")
}

pub(crate) fn recovery_hint_style() -> Style {
    if crate::theme::active_theme() == crate::theme::ThemeId::Terminal {
        crate::theme::primary_text()
    } else {
        Style::default().fg(crate::theme::palette().thinking)
    }
}

pub(crate) fn missing_image_rows(
    width: usize,
    mode: ScreenMode,
    show_details: bool,
) -> Vec<Line<'static>> {
    let available = width.saturating_sub(4).max(1);
    let hint = tr(k::FS_IMAGE_MISSING_HINT);
    let cause = tr(k::FS_IMAGE_MISSING_CAUSE);
    let (action, short) = match mode {
        ScreenMode::Fullscreen => (k::FS_IMAGE_MISSING_ACTION, k::FS_IMAGE_MISSING_SHORT),
        ScreenMode::Minimal => (
            k::FS_IMAGE_MISSING_MINIMAL_ACTION,
            k::FS_IMAGE_MISSING_MINIMAL_SHORT,
        ),
    };
    let action = tr(action);
    let (cause, action) = if action.width() > available {
        (tr(short), tr(k::FS_IMAGE_MISSING_NEW))
    } else {
        (cause, action)
    };
    let mut rows = crate::tui::wrap_line(
        &Line::styled(
            cause,
            Style::default().fg(crate::theme::palette().accent_error),
        ),
        available,
    );
    let mut actions = Line::styled(action, crate::theme::primary_text());
    if show_details {
        if action.width() + 3 + hint.width() <= available {
            actions.spans.push(Span::raw(" · "));
        } else {
            actions.spans.push(Span::raw("\n"));
        }
        actions.spans.push(Span::styled(
            hint,
            recovery_hint_style().add_modifier(Modifier::UNDERLINED),
        ));
    }
    rows.extend(crate::tui::wrap_line(&actions, available));
    for (index, row) in rows.iter_mut().enumerate() {
        row.spans.insert(
            0,
            if index == 0 {
                Span::styled("  └ ", crate::theme::chevron())
            } else {
                Span::raw("    ")
            },
        );
    }
    rows
}

/// IDs belong to a single request. The provider can report either one alone.
fn model_diagnostics(facts: &serde_json::Value) -> String {
    let mut rows = Vec::new();
    if let Some(code) = facts["code"].as_str().filter(|s| !s.is_empty()) {
        rows.push(code.to_owned());
    }
    if let Some(status) = facts["status"].as_u64() {
        rows.push(format!("HTTP {status}"));
    }
    if facts["kind"] == "max-tokens"
        && let Some(cap) = facts["maxTokens"].as_u64().filter(|n| *n > 0)
    {
        rows.push(tw!(k::FS_LOWERED_LIMIT, "n" => cap));
    }
    for key in ["requestId", "traceId"] {
        if let Some(id) = facts[key].as_str().filter(|s| !s.is_empty()) {
            rows.push(format!("{key}  {id}"));
        }
    }
    rows.join("\n")
}

pub(crate) fn failure_block(reason: &serde_json::Value) -> Option<FailureBlock> {
    // A missing `kind` must NOT be mistaken for a successful completion (red
    // line 3: unknown outcomes stay visible). Fall back to a generic outcome.
    let kind = reason
        .get("kind")
        .and_then(|value| value.as_str())
        .unwrap_or("unknown");
    let glyph = outcome_glyph(turn_outcome(reason));
    let recover = tr(k::FS_TURN_ERROR_RECOVER).to_string();
    match kind {
        // RC.2 seals a fork seed's open turn without a failure or a completed result.
        "completed" | "forked" => None,
        "error" => {
            // host-facts: IMAGE_OFFLOAD_REQUIRED is a turn-level terminal
            // failure (`reason.error` carries `code` + `offloadImages` — how
            // many MORE oldest occurrences must be offloaded). The provider
            // message stays as the detail after the human phrase; the count
            // feeds the actionable sentence. Same error block, no new card
            // type.
            let error = reason
                .get("error")
                .or_else(|| reason.get("failure"))
                .and_then(|failure| failure.as_object());
            let code = error
                .and_then(|failure| failure.get("code"))
                .and_then(|value| value.as_str());
            if code == Some("IMAGE_OFFLOAD_REQUIRED") {
                let message = error
                    .and_then(|failure| failure.get("message"))
                    .and_then(|message| message.as_str())
                    .unwrap_or_else(|| tr(k::COMMON_UNKNOWN_ERROR));
                let offload_images = error
                    .and_then(|failure| failure.get("offloadImages"))
                    .and_then(|value| value.as_u64())
                    .unwrap_or(0);
                return Some(FailureBlock {
                    code: code.map(str::to_owned),
                    glyph,
                    head: tw!(
                        k::FS_TURN_ERROR_IMAGE_OFFLOAD_HEAD,
                        "n" => offload_images
                    ),
                    detail: tw!(
                        k::FS_TURN_ERROR_IMAGE_OFFLOAD_DETAIL,
                        "msg" => message
                    ),
                });
            }
            let message = error
                // DSH TurnEndReason owns the failure under `error`
                // (unchanged rc.7 → 0.1.5-rc.1).
                // Keep `failure` as a read-only compatibility fallback for
                // older replay fixtures; never let it outrank the authority.
                .and_then(|failure| failure.get("message"))
                .and_then(|message| message.as_str())
                .unwrap_or_else(|| tr(k::COMMON_UNKNOWN_ERROR));
            if missing_image(code) {
                return Some(FailureBlock {
                    code: code.map(str::to_owned),
                    glyph: "⚠",
                    head: tr(k::FS_IMAGE_MISSING_HEAD).to_owned(),
                    detail: format!(
                        "{}\n\n{}\n\n{}",
                        tw!(k::FS_IMAGE_MISSING_RAW, "msg" => message),
                        tr(k::FS_IMAGE_MISSING_WHY),
                        tr(k::FS_IMAGE_MISSING_STEPS)
                    ),
                });
            }
            Some(FailureBlock {
                code: code.map(str::to_owned),
                glyph,
                head: tr(k::FS_TURN_ERROR_MODEL_HEAD).to_string(),
                detail: if matches!(code, Some("MISSING_CREDENTIAL" | "INVALID_CREDENTIAL")) {
                    tr(k::FS_CREDENTIAL_HINT).to_owned()
                } else {
                    tw!(k::FS_TURN_ERROR_MODEL_DETAIL, "msg" => message)
                },
            })
        }
        "aborted" => Some(FailureBlock {
            code: None,
            glyph,
            head: tr(k::FS_TURN_ERROR_ABORTED_HEAD).to_string(),
            detail: recover,
        }),
        "max-tokens" => Some(FailureBlock {
            code: None,
            glyph,
            head: tr(k::FS_TURN_ERROR_MAX_TOKENS_HEAD).to_string(),
            detail: tr(k::FS_LIMIT_HINT).to_string(),
        }),
        "interrupted" => Some(FailureBlock {
            code: None,
            glyph,
            head: tr(k::FS_TURN_ERROR_INTERRUPTED_HEAD).to_string(),
            detail: recover,
        }),
        "blocked" => Some(FailureBlock {
            code: None,
            glyph,
            head: tr(k::FS_TURN_ERROR_BLOCKED_HEAD).to_string(),
            detail: recover,
        }),
        // TurnEndReason is merge-extensible. A future non-success kind must
        // remain visible instead of being mistaken for completion.
        other => Some(FailureBlock {
            code: None,
            glyph,
            head: tw!(k::FS_TURN_ERROR_OTHER_HEAD, "kind" => other),
            detail: recover,
        }),
    }
}

/// double-click word-selection window (grok MULTI_CLICK_TIMEOUT).
pub(crate) const WORD_SELECT_WINDOW: Duration = Duration::from_millis(400);

pub(crate) fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn group_selection_id(first_member_id: u64) -> u64 {
    debug_assert_eq!(first_member_id & GROUP_SELECTION_MASK, 0);
    first_member_id | GROUP_SELECTION_MASK
}

fn source_id_for_selection(selection_id: u64) -> u64 {
    selection_id & !(GROUP_SELECTION_MASK | SUBGROUP_MASK)
}

fn has_nonempty_string(view: &serde_json::Value, key: &str) -> bool {
    view.get(key)
        .and_then(|value| value.as_str())
        .is_some_and(|value| !value.trim().is_empty())
}

/// Fold real call-side context into the settled result view when the result
/// view does not carry its own. The presenter is the only source of tool
/// semantics: besides `description`/requested `cwd` (rendered rows),
/// a generic result envelope is the presenter's document-only fallback and may
/// carry no action identity at all. In that case the call view's own
/// `card`/`kind`/`title` remain the presenter's richer action vocabulary, so
/// the card keeps `Run <command>` (instead of degrading to `Call`) and keeps
/// the call title for a genuinely presenter-less result. Result-owned fields
/// always win; no value is synthesized and absent fields stay absent.
fn merge_call_context(
    call_view: Option<serde_json::Value>,
    result_view: Option<serde_json::Value>,
    fallback_name: &str,
) -> Option<serde_json::Value> {
    let Some(mut merged) = result_view else {
        if fallback_name == "apply_patch" {
            return Some(
                serde_json::json!({"card":"generic","title":"apply_patch","patchResult":true,
                "patchPlan":call_view.as_ref().and_then(|v|v.get("patchPlan"))}),
            );
        }
        // No result view: keep the call view so a pending-call description
        // survives a view-less result event instead of being wiped.
        return call_view;
    };
    if fallback_name == "apply_patch"
        && call_view
            .as_ref()
            .is_some_and(|v| v.get("patchPlan").is_some())
        && let Some(object) = merged.as_object_mut()
    {
        object.insert("patchPlan".into(), call_view.as_ref()?["patchPlan"].clone());
    }
    let generic_result = merged
        .get("card")
        .and_then(|value| value.as_str())
        .is_none_or(|card| card == "generic");
    if generic_result {
        let result_title = has_nonempty_string(&merged, "title").then(|| {
            merged
                .get("title")
                .and_then(|value| value.as_str())
                .unwrap_or_default()
                .trim()
                .to_string()
        });
        let placeholder_title = result_title
            .as_deref()
            .is_none_or(|title| title == fallback_name.trim());
        // A real call card (terminal/read/...) is the presenter's action
        // identity. `card: "generic"` on the result is only the envelope
        // marker, so it never outranks that identity.
        let call_card = call_view
            .as_ref()
            .and_then(|view| view.get("card"))
            .and_then(|value| value.as_str())
            .filter(|card| *card != "generic");
        if result_title.is_none() {
            // The document-only envelope has no presenter title. Restore the
            // call-side action identity wholesale.
            for key in ["card", "title"] {
                let present = has_nonempty_string(&merged, key);
                if key == "card" && call_card.is_none() {
                    continue;
                }
                if (key == "card" || !present)
                    && let Some(value) = call_view.as_ref().and_then(|view| view.get(key)).cloned()
                    && let Some(object) = merged.as_object_mut()
                {
                    object.insert(key.to_string(), value);
                }
            }
        } else if placeholder_title {
            // The bridge's fallback title is only the tool name. The envelope
            // then carries no action identity of its own, so a real call card
            // replaces the generic envelope marker too. The call-side title is
            // already the presenter's complete action phrase, so it replaces
            // the placeholder as the WHOLE title (no action prefix is
            // synthesized on top of it); a name-only call title leaves the
            // result's honest placeholder untouched.
            if let Some(card) = call_card
                && let Some(object) = merged.as_object_mut()
            {
                object.insert(
                    "card".to_string(),
                    serde_json::Value::String(card.to_string()),
                );
            }
            if let Some(title) = call_view
                .as_ref()
                .and_then(|view| view.get("title"))
                .and_then(|value| value.as_str())
                .map(str::trim)
                .filter(|title| !title.is_empty() && *title != fallback_name.trim())
                .map(str::to_string)
                && let Some(object) = merged.as_object_mut()
            {
                object.insert("title".to_string(), serde_json::Value::String(title));
            }
        }
    }
    for key in ["kind", "description", "cwd"] {
        let present = merged
            .get(key)
            .and_then(|value| value.as_str())
            .is_some_and(|value| !value.trim().is_empty());
        if !present
            && let Some(value) = call_view.as_ref().and_then(|view| view.get(key)).cloned()
            && let Some(object) = merged.as_object_mut()
        {
            object.insert(key.to_string(), value);
        }
    }
    Some(merged)
}

fn tool_body(view: Option<&serde_json::Value>, fallback: &serde_json::Value) -> String {
    let Some(view) = view else {
        return serde_json::to_string_pretty(fallback).unwrap_or_else(|_| "<tool>".into());
    };
    // the generic presenter card's document is the visible text blocks,
    // never the pretty-printed DTO envelope. This is the same extractor the
    // generic renderer uses; a block array with no text is honest absence.
    if view
        .get("card")
        .and_then(|value| value.as_str())
        .unwrap_or("generic")
        == "generic"
    {
        return presented_document(view).unwrap_or_default();
    }
    for key in ["output", "content", "text", "summary"] {
        if let Some(value) = view.get(key).and_then(|value| value.as_str()) {
            return value.to_string();
        }
    }
    if let Some(diffs) = view.get("diffs").and_then(|value| value.as_array()) {
        return diffs
            .iter()
            .map(|diff| {
                let path = diff
                    .get("path")
                    .and_then(|value| value.as_str())
                    .unwrap_or("?");
                format!(
                    "{path}\n{}",
                    serde_json::to_string_pretty(diff).unwrap_or_default()
                )
            })
            .collect::<Vec<_>>()
            .join("\n\n");
    }
    if view.get("card").and_then(|value| value.as_str()) == Some("terminal") {
        return String::new();
    }
    serde_json::to_string_pretty(view).unwrap_or_else(|_| "<tool view>".into())
}

/// Build the body text for a Shell fullscreen node from a ShellBlock.
/// Shows command, cwd, state, and terminal output fields (stdout/stderr/
/// exit code/signal/timed_out/aborted/error).
fn shell_node_body(block: &ShellBlock) -> String {
    let mut lines: Vec<String> = Vec::new();

    // State line: only product-generated statuses are localized; an unknown
    // future host state stays verbatim rather than being guessed.
    let state_label = match block.state.as_str() {
        "queued" => format!(
            "{} {}",
            crate::status_symbols::glyph(crate::status_symbols::QUEUED),
            tr(k::SHELL_STATUS_QUEUED)
        ),
        "running" => format!(
            "{} {}",
            crate::status_symbols::running(),
            tr(k::TOOL_STATUS_RUNNING)
        ),
        // A background/promoted receipt's `success` acknowledges the launch or
        // handoff; it is not evidence that the job completed.
        "success" if block.background == Some(true) => format!(
            "{} {}",
            crate::status_symbols::glyph(crate::status_symbols::COMPLETED),
            tr(k::FS_SHELL_STARTED)
        ),
        "success" => format!(
            "{} {}",
            crate::status_symbols::glyph(crate::status_symbols::COMPLETED),
            tr(k::TOOL_STATUS_COMPLETED)
        ),
        "error" => format!(
            "{} {}",
            crate::status_symbols::glyph(crate::status_symbols::FAILED),
            tr(k::TOOL_STATUS_FAILED)
        ),
        "denied" => format!(
            "{} {}",
            crate::status_symbols::glyph(crate::status_symbols::WARNING),
            tr(k::SHELL_STATUS_DENIED)
        ),
        "cancelled" => format!(
            "{} {}",
            crate::status_symbols::glyph(crate::status_symbols::CANCELLED),
            tr(k::TOOL_STATUS_CANCELLED)
        ),
        "dropped" => format!(
            "{} {}",
            crate::status_symbols::glyph(crate::status_symbols::CANCELLED),
            tr(k::SHELL_STATUS_DROPPED)
        ),
        other => other.to_string(),
    };
    lines.push(state_label);

    // Product-owned field labels are localized; the values (paths, codes,
    // streams, stdout/stderr bodies, raw provider error text) stay verbatim.
    lines.push(format!("  {}: {}", tr(k::TOOL_DETAIL_CWD), block.cwd));

    if let Some(code) = block.exit_code {
        lines.push(format!("  {}: {code}", tr(k::TOOL_DETAIL_EXIT)));
    }
    if let Some(signal) = &block.signal {
        lines.push(format!("  {}: {signal}", tr(k::TOOL_DETAIL_SIGNAL)));
    }
    if block.timed_out.as_ref() == Some(&true) {
        lines.push(format!("  {}", tr(k::SHELL_TIMED_OUT)));
    }
    if block.aborted.as_ref() == Some(&true) {
        lines.push(format!("  {}", tr(k::SHELL_ABORTED)));
    }
    if let Some(job) = &block.job_id {
        lines.push(format!("  {}", tw!(k::TOOLS_PROMOTED_HINT, "job" => job)));
    }

    if let Some(stdout) = &block.stdout {
        if !stdout.is_empty() {
            lines.push(format!("  stdout:\n{stdout}"));
        }
    }

    if let Some(stderr) = &block.stderr {
        if !stderr.is_empty() {
            lines.push(format!("  stderr:\n{stderr}"));
        }
    }

    if let Some(err) = &block.error_message {
        let label = crate::i18n::translate_host_error(err);
        lines.push(format!("  {}: {label}", tr(k::TOOL_DETAIL_ERROR)));
    }

    lines.join("\n")
}

/// The first readable line of a presenter result document. A Markdown console
/// fence is decoration, not the failure reason: unwrap exactly one leading
/// fence only when its closing fence exists, and use the first content line.
/// A plain first line that merely starts with backticks is literal text and
/// stays the reason; no arbitrary tool text is normalized.
fn first_readable_line(text: &str) -> Option<String> {
    let mut lines = text.lines();
    let first = loop {
        match lines.next() {
            Some(line) if line.trim().is_empty() => continue,
            Some(line) => break line,
            None => return None,
        }
    };
    if first.trim_start().starts_with("```") {
        let rest: Vec<&str> = lines.collect();
        if let Some(closing) = rest
            .iter()
            .position(|line| line.trim_start().starts_with("```"))
        {
            return rest[..closing]
                .iter()
                .find(|line| !line.trim().is_empty())
                .map(|line| line.trim().to_string());
        }
        // No closing fence: the leading backticks are literal first-line text.
    }
    Some(first.trim().to_string())
}

fn tool_failure_summary(
    view: Option<&serde_json::Value>,
    fallback: &serde_json::Value,
) -> Option<String> {
    if let Some(view) = view {
        if let Some(text) = view
            .get("content")
            .and_then(|value| value.as_array())
            .and_then(|content| {
                content.iter().find_map(|block| {
                    block
                        .get("text")
                        .and_then(|value| value.as_str())
                        .filter(|text| !text.trim().is_empty())
                })
            })
        {
            return first_readable_line(text);
        }
        for key in ["error", "output", "text", "summary"] {
            if let Some(text) = view
                .get(key)
                .and_then(|value| value.as_str())
                .filter(|text| !text.trim().is_empty())
            {
                return first_readable_line(text);
            }
        }
    }
    fallback
        .get("error")
        .and_then(|v| v.as_str())
        .filter(|text| !text.trim().is_empty())
        .and_then(first_readable_line)
        .or_else(|| payload_error_label(fallback).and_then(|text| first_readable_line(&text)))
}

/// build the Assistant per-step metadata line from the official
/// `assistant/message` payload — `usage?: TokenUsage { inputTokens,
/// outputTokens, cacheReadTokens?, cacheWriteTokens?, reasoningTokens? }`,
/// `interrupted?: true` — plus the durable step elapsed (`step/start` →
/// assistant envelope time). Token/duration formats follow the Grok lineage
/// (`format_tokens_short` / `format_duration_short`). Returns `None` when
/// neither usage nor interrupted is present: no fabricated metadata row.
fn assistant_usage_meta(
    payload: &serde_json::Value,
    step_start_time: Option<f64>,
    event_time: Option<f64>,
) -> Option<String> {
    let usage = payload.get("usage").filter(|usage| usage.is_object());
    let interrupted = payload
        .get("interrupted")
        .is_some_and(|value| value.as_bool() == Some(true));
    if usage.is_none() && !interrupted {
        return None;
    }
    let mut segments: Vec<String> = Vec::new();
    if let Some(usage) = usage {
        for (key, label) in [
            ("inputTokens", "↑"),
            ("outputTokens", "↓"),
            ("cacheReadTokens", tr(k::USAGE_CACHE_READ)),
            ("cacheWriteTokens", tr(k::USAGE_CACHE_WRITE)),
            ("reasoningTokens", tr(k::USAGE_REASONING)),
        ] {
            if let Some(n) = usage.get(key).and_then(|value| value.as_u64()) {
                segments.push(format!("{label} {}", crate::tui::format_tokens_short(n)));
            }
        }
    }
    if let (Some(start), Some(end)) = (step_start_time, event_time)
        && end >= start
    {
        segments.push(tw!(
            k::FS_ELAPSED,
            "d" => crate::tui::format_duration_short((end - start) as u64)
        ));
    }
    if interrupted {
        segments.push(tr(k::USAGE_INTERRUPTED).into());
    }
    (!segments.is_empty()).then(|| segments.join(" · "))
}

/// reserved width for the right-aligned trailing timestamp (1 gap cell +
/// the widest compact format `MM-DD HH:MM` = 11 cells).
const TIMESTAMP_RESERVE: usize = 12;

/// Format real per-turn output speed from `turn_decode_ms` &
/// `turn_decode_tokens`. Returns `None` when either is absent or zero — never
/// fabricates a rate or treats total turn wall-clock time as generation time.
pub(crate) fn format_turn_speed(decode_stats: Option<(u64, u64)>) -> Option<String> {
    let (ms, tokens) = decode_stats?;
    if ms == 0 || tokens == 0 {
        return None;
    }
    let tok_per_sec = (tokens as f64) * 1000.0 / (ms as f64);
    let formatted = if tok_per_sec < 0.05 {
        "<0.1".to_string()
    } else if tok_per_sec >= 100.0 {
        format!("{tok_per_sec:.0}")
    } else {
        format!("{tok_per_sec:.1}")
    };
    Some(tw!(k::TL_TURN_SPEED, "v" => formatted))
}

fn format_tokens_commas(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (idx, ch) in digits.chars().enumerate() {
        if idx > 0 && (digits.len() - idx) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

struct CompletionLayout {
    timing_row: Option<String>,
    last_row: String,
    usage_span: Option<(usize, usize)>,
}

/// Shared layout for the Fullscreen `TurnComplete` footer so rendering
/// and pointer hover hit-testing use the exact same text and display-column
/// offsets.
#[allow(clippy::too_many_arguments)]
fn turn_completion_layout(
    title: &str,
    show_turn_timing: bool,
    turn_elapsed: Option<&str>,
    turn_decode_stats: Option<(u64, u64)>,
    show_turn_usage_footer: bool,
    turn_usage: Option<&TurnTokenUsage>,
    usage_expanded: bool,
    width: usize,
    separate_usage: bool,
) -> CompletionLayout {
    let speed = show_turn_timing
        .then(|| format_turn_speed(turn_decode_stats))
        .flatten();
    let elapsed_seg = show_turn_timing
        .then(|| turn_elapsed.map(|d| tw!(k::FS_ELAPSED, "d" => d)))
        .flatten();
    let mut segs = Vec::new();
    if let Some(e) = elapsed_seg {
        segs.push(e);
    }
    if let Some(s) = speed {
        segs.push(s);
    }
    let mut timing_row = None;
    let mut usage_span = None;
    if show_turn_usage_footer && turn_usage.is_none() {
        if segs.is_empty() {
            segs.push(format!("● {title}"));
        }
        segs.push(tr(k::TL_TURN_USAGE_UNAVAILABLE).to_owned());
    }
    if show_turn_usage_footer && let Some(usage) = turn_usage {
        if separate_usage && !segs.is_empty() {
            timing_row = Some(segs.join("    "));
            segs.clear();
        }
        let chevron = if usage_expanded { "▾" } else { "▸" };
        let usage_seg = format!(
            "{chevron} {}",
            tw!(
                k::TL_TURN_USAGE_TOGGLE,
                "n" => format_tokens_commas(usage.total_tokens)
            )
        );
        let start = if segs.is_empty() {
            0
        } else {
            UnicodeWidthStr::width(segs.join("    ").as_str()) + 4
        };
        let end = start + UnicodeWidthStr::width(usage_seg.as_str());
        segs.push(usage_seg);
        if start < width {
            let clamped_end = end.min(width);
            if clamped_end > start {
                usage_span = Some((start, clamped_end));
            }
        }
    }
    let base_line = if segs.is_empty() {
        format!("● {title}")
    } else {
        segs.join("    ")
    };
    CompletionLayout {
        timing_row,
        last_row: base_line,
        usage_span,
    }
}

// Cap prose at 94 cells, with two cells for the rail and inset.
fn prompt_content_width(width: usize, reserve: usize, standard: bool) -> usize {
    let available = width.saturating_sub(2 + reserve).max(1);
    if standard {
        available.min(94)
    } else {
        available
    }
}

/// Wrap on word boundaries and split oversized words only between graphemes.
fn render_user_block(
    read: &mut read::ReadRows,
    body: &str,
    width: usize,
    reserve: usize,
    max_lines: Option<usize>,
    standard: bool,
    card_pad: bool,
) -> Vec<Line<'static>> {
    let (bar_style, text_style, fill_style) = crate::theme::user_block_styles(standard);
    let bar = standard
        .then(crate::theme::timeline_rail)
        .flatten()
        .unwrap_or_else(|| crate::theme::single_cell(|g| &g.question_accent));
    let mut wrapped = Vec::new();
    let content_width = prompt_content_width(width, reserve, standard);
    // Only pair single backticks within a line. Fenced, escaped and
    // unfinished source stays literal, including the original delimiters.
    let rich = standard && !body.contains("``") && !body.contains("\\`");
    let code_style = text_style.patch(crate::theme::prompt_code_style());
    let mut base = 0;
    for raw_line in body.lines() {
        let first = wrapped.len();
        let mut current = Line::default();
        let mut used = 0;
        let mut visible = String::new();
        let plain = !rich || !raw_line.contains('`');
        let mut append = |part: &str, style: Style| {
            if !plain {
                visible.push_str(part);
            }
            for word in part.split_word_bounds() {
                if word == " " && used == content_width {
                    wrapped.push(std::mem::take(&mut current));
                    used = 0;
                    continue;
                }
                let word_width = UnicodeWidthStr::width(word);
                if used > 0 && used + word_width > content_width && word_width <= content_width {
                    wrapped.push(std::mem::take(&mut current));
                    used = 0;
                }
                for cluster in word.graphemes(true) {
                    let cw = UnicodeWidthStr::width(cluster);
                    if used > 0 && used + cw > content_width {
                        wrapped.push(std::mem::take(&mut current));
                        used = 0;
                    }
                    if let Some(last) = current.spans.last_mut().filter(|span| span.style == style)
                    {
                        last.content.to_mut().push_str(cluster);
                    } else {
                        current.spans.push(Span::styled(cluster.to_owned(), style));
                    }
                    used += cw;
                }
            }
        };
        let mut remaining = raw_line;
        if rich {
            while let Some((plain, tail)) = remaining.split_once('`')
                && let Some((code, after)) = tail.split_once('`')
            {
                append(plain, text_style);
                append(code, code_style);
                remaining = after;
            }
        }
        append(remaining, text_style);
        wrapped.push(current);
        let logical = if plain { raw_line } else { &visible };
        read.record(
            first + usize::from(card_pad),
            logical,
            &wrapped[first..],
            plain.then_some(base),
        );
        base += raw_line.len()
            + if body[base + raw_line.len()..].starts_with("\r\n") {
                2
            } else {
                1
            };
    }
    if wrapped.is_empty() {
        wrapped.push(Line::default());
    }
    if let Some(limit) = max_lines
        && wrapped.len() > limit
    {
        wrapped.truncate(limit);
        read.truncate(limit + usize::from(card_pad));
        if let Some(last) = wrapped.last_mut() {
            let max_last = content_width.saturating_sub(2).max(1);
            *last = crate::tui::truncate_line(std::mem::take(last), max_last);
            if !last.to_string().ends_with('…') {
                last.spans.push(Span::styled(" …", text_style));
            }
            read.clip_tail(limit + usize::from(card_pad) - 1, last);
        }
    }
    let mut rows = Vec::with_capacity(wrapped.len() + 2);
    let padding = if standard {
        Line::from(vec![
            Span::styled(bar.to_string(), bar_style),
            Span::styled(" ".repeat(width.saturating_sub(1)), fill_style),
        ])
    } else {
        crate::tui::vpad_line()
    };
    if card_pad {
        rows.push(padding.clone());
    }
    for (idx, line_text) in wrapped.into_iter().enumerate() {
        let row_target = if idx == 0 && reserve > 0 {
            width.saturating_sub(reserve)
        } else {
            width
        };
        let text_w = line_text.width();
        let used = 2 + text_w;
        let pad = row_target.saturating_sub(used);
        let mut spans = vec![
            Span::styled(bar.to_string(), bar_style),
            Span::styled(" ", fill_style),
        ];
        read.prefix(idx + usize::from(card_pad), bar.len() + 1);
        spans.extend(line_text.spans);
        if pad > 0 {
            spans.push(Span::styled(" ".repeat(pad), fill_style));
        }
        rows.push(Line::from(spans));
    }
    if card_pad {
        rows.push(padding);
    }
    rows
}

/// The collapsed operation keeps the first readable cause. Expanding restores
/// the complete tool card, including its command and diagnostic details.
fn failed_operation_rows(
    read: &mut read::ReadRows,
    name: &str,
    reason: &str,
    width: usize,
) -> Vec<Line<'static>> {
    let (accent, surface) = crate::theme::failed_operation_styles();
    let mut rows = vec![Line::from(vec![
        Span::styled("▸ ", accent),
        Span::styled(
            format!(
                "{} · {}",
                crate::render::tool::fit(
                    &crate::render::tool::single_line(name),
                    width.saturating_sub(7 + tr(k::TOOL_STATUS_FAILED).width())
                ),
                tr(k::TOOL_STATUS_FAILED)
            ),
            accent.add_modifier(Modifier::BOLD),
        ),
    ])];
    let wrapped = crate::tui::wrap_line(
        &Line::styled(reason.to_owned(), crate::theme::primary_text()),
        width.saturating_sub(4).max(1),
    );
    read.record(1, reason, &wrapped, None);
    for mut line in wrapped {
        line.spans.insert(0, Span::raw("  "));
        rows.push(line);
    }
    paint_anomaly_rows(&mut rows, width, accent, surface, false);
    for (i, row) in rows.iter().enumerate().skip(1) {
        read.prefix(i, row.spans.iter().take(3).map(|s| s.content.len()).sum());
    }
    rows
}

pub(crate) fn anomaly_inset() -> usize {
    if crate::theme::color_support() == crate::theme::ColorSupport::Mono {
        UnicodeWidthStr::width(tr(k::TL_ANOMALY_TAG)) + 1
    } else {
        2
    }
}

pub(crate) fn paint_anomaly_rows(
    rows: &mut [Line<'static>],
    width: usize,
    accent: Style,
    surface: Style,
    mono_tag: bool,
) -> usize {
    let mut title_prefix = 0;
    let bar =
        crate::theme::timeline_rail().unwrap_or_else(|| crate::theme::glyph(|g| &g.selection_bar));
    for (idx, row) in rows.iter_mut().enumerate() {
        if mono_tag && idx == 0 && crate::theme::color_support() == crate::theme::ColorSupport::Mono
        {
            title_prefix = tr(k::TL_ANOMALY_TAG).len() + 1;
            row.spans.insert(
                0,
                Span::styled(format!("{} ", tr(k::TL_ANOMALY_TAG)), accent),
            );
        } else {
            if idx == 0 {
                title_prefix = bar.len() + 1;
            }
            row.spans.insert(0, Span::raw(" "));
            row.spans.insert(0, Span::styled(bar, accent));
        }
        *row = crate::tui::truncate_line(std::mem::take(row), width);
        if surface.bg.is_some() {
            *row = crate::selection::fill(std::mem::take(row), width, Style::default())
                .patch_style(surface);
        }
    }
    title_prefix
}

/// Debug mode detail rows for an individual Tool node when selected or
/// expanded: real trace chain (`链路`), `call_id` (`标识`), `raw_arguments`
/// (`参数`), and return body (`返回`, skipped when the card is already a diff
/// so diffs are never double-labeled). Short single-line returns sit inline;
/// long or multiline returns wrap onto new lines. Never fabricates missing
/// fields.
#[allow(clippy::too_many_arguments)]
fn render_debug_tool_detail(
    read: &mut read::ReadRows,
    offset: usize,
    width: usize,
    call_id: Option<&str>,
    debug_trace: Option<&str>,
    raw_arguments: Option<&str>,
    raw_result: Option<&serde_json::Value>,
    body: &str,
    view: Option<&serde_json::Value>,
    file_changes: Option<&crate::render::tool::FileChangeFacts>,
    render_file_changes: bool,
) -> Vec<Line<'static>> {
    let mut rows = Vec::new();
    let label_style = crate::theme::tool_result_style();
    let value_style = crate::theme::tool_object_style();
    let content_width = width.saturating_sub(2).max(1);

    if let Some(trace) = debug_trace.filter(|s| !s.trim().is_empty()) {
        let label = tr(k::TL_DEBUG_TRACE);
        rows.push(crate::tui::truncate_line(
            Line::from(vec![
                Span::raw("  "),
                Span::styled(format!("{label}  "), label_style),
                Span::styled(trace.to_string(), value_style),
            ]),
            width,
        ));
    }
    if let Some(cid) = call_id.filter(|s| !s.trim().is_empty()) {
        let label = tr(k::TL_DEBUG_ID);
        rows.push(crate::tui::truncate_line(
            Line::from(vec![
                Span::raw("  "),
                Span::styled(format!("{label}  "), label_style),
                Span::styled(cid.to_string(), value_style),
            ]),
            width,
        ));
    }
    let detail =
        |rows: &mut Vec<Line<'static>>, read: &mut read::ReadRows, label: &str, text: &str| {
            if !text.contains('\n') && label.width() + 2 + text.width() <= content_width {
                let start = 4 + label.len();
                read.put(
                    offset + rows.len(),
                    read::Row::content(start..start + text.len()),
                );
                rows.push(Line::from(vec![
                    Span::raw("  "),
                    Span::styled(format!("{label}  "), label_style),
                    Span::styled(text.to_owned(), value_style),
                ]));
                return;
            }
            rows.push(Line::from(vec![
                Span::raw("  "),
                Span::styled(label.to_owned(), label_style),
            ]));
            let limit = rows.len() + INLINE_PREVIEW_ROWS;
            for line in text.lines() {
                let wrapped = wrap_plain(line, width.saturating_sub(4).max(1), value_style);
                read.record(offset + rows.len(), line, &wrapped, None);
                for mut row in wrapped {
                    read.prefix(offset + rows.len(), 4);
                    row.spans.insert(0, Span::raw("    "));
                    rows.push(row);
                }
            }
            if rows.len() > limit {
                let hidden = rows.len() - limit;
                rows.truncate(limit);
                rows.extend(fold_hint_lines(
                    &tw!(k::FOLD_HINT_MORE, "n" => hidden),
                    width,
                    label_style,
                ));
                read.omit(offset + limit..offset + rows.len());
            }
        };
    if let Some(args) = raw_arguments.filter(|s| !s.trim().is_empty()) {
        detail(&mut rows, read, tr(k::TL_DEBUG_ARGS), args);
    }
    if render_file_changes && let Some(facts) = file_changes {
        for row in crate::render::tool::file_change_detail_rows(facts, content_width, 2, true) {
            if let Some(slice) = row.read {
                read.put(offset + rows.len(), slice);
            }
            rows.push(row.line);
        }
    }
    if let Some(text) = crate::render::tool::tool_return_text(view, raw_result, body) {
        detail(&mut rows, read, tr(k::TL_DEBUG_RETURN), &text);
    }
    rows
}

#[allow(clippy::too_many_arguments)]
fn render_node(
    read: &mut read::ReadRows,
    node: &ProjectedNode,
    timeline_item: Option<&str>,
    body: &str,
    view: Option<&serde_json::Value>,
    time: Option<f64>,
    usage_meta: Option<&str>,
    now_ms: i64,
    tz_offset_minutes: i64,
    // render gates bound to the /display items (false on legacy/no config).
    show_clock: bool,
    show_turn_timing: bool,
    width: usize,
    usage_inline: bool,
    show_turn_usage_footer: bool,
    usage_expanded: bool,
    // completion info: official turn aggregate + temporary hover.
    turn_usage: Option<&TurnTokenUsage>,
    hover_usage: bool,
    // host-facts: the failed tool card's raw user-facing reason (sourced
    // from the underlying node, like usage_meta).
    reason: Option<&str>,
    // host-facts (MAJOR-2 fix): the promoted-to-background job id
    // (sourced from the underlying node, like usage_meta).
    promoted_job: Option<&str>,
    // derived chrome rows (per-member job outcome + retained-output hint).
    execution_rows: &[String],
    patch_card: Option<crate::render::tool::PatchCard>,
    // the real call/result envelope window and the display facet.
    raw_arguments: Option<&str>,
    result_meta: Option<&serde_json::Value>,
    raw_result: Option<&serde_json::Value>,
    result_is_error: Option<bool>,
    working_dir: Option<&str>,
    settled_tool_name: Option<&str>,
    error_name: Option<&str>,
    error_code: Option<&str>,
    tool_started_at: Option<f64>,
    tool_finished_at: Option<f64>,
    show_tool_timing: bool,
    // typed interrupted fact from the underlying node.
    unfinished: bool,
    turn_decode_stats: Option<(u64, u64)>,
    standard: bool,
    is_detailed: bool,
    is_debug: bool,
    show_debug_detail: bool,
    debug_trace: Option<&str>,
    call_id: Option<&str>,
    tool_result_summary: Option<(&str, bool, bool)>,
) -> Vec<Line<'static>> {
    let inner_width = width.saturating_sub(node.branch_width()).max(1);
    let mut rows = render_node_inner(
        read,
        node,
        timeline_item,
        body,
        view,
        time,
        usage_meta,
        now_ms,
        tz_offset_minutes,
        show_clock,
        show_turn_timing,
        inner_width,
        usage_inline,
        show_turn_usage_footer,
        usage_expanded,
        turn_usage,
        hover_usage,
        reason,
        promoted_job,
        execution_rows,
        patch_card,
        raw_arguments,
        result_meta,
        raw_result,
        result_is_error,
        working_dir,
        settled_tool_name,
        error_name,
        error_code,
        tool_started_at,
        tool_finished_at,
        show_tool_timing,
        unfinished,
        turn_decode_stats,
        standard,
        is_detailed,
        is_debug,
        show_debug_detail,
        debug_trace,
        call_id,
        tool_result_summary,
    );
    if node.gap_before {
        rows.insert(0, Line::from(""));
    }
    let Some(branch) = node.group_branch else {
        return rows;
    };
    let first_prefix = match branch {
        _ if node.batch_columns.is_some() => Span::styled("  │ ", crate::theme::chevron()),
        TreeBranch::Nested => Span::styled("  │   │ ", crate::theme::chevron()),
        TreeBranch::Middle => Span::styled("  ├ ", crate::theme::chevron()),
        TreeBranch::Last => Span::styled("  └ ", crate::theme::chevron()),
    };
    let cont_prefix = match branch {
        TreeBranch::Nested => Span::styled("  │   │ ", crate::theme::chevron()),
        TreeBranch::Middle => Span::styled("  │ ", crate::theme::chevron()),
        TreeBranch::Last => Span::raw("    "),
    };
    rows.into_iter()
        .enumerate()
        .map(|(idx, line)| {
            let prefix = if idx == 0 {
                first_prefix.clone()
            } else {
                cont_prefix.clone()
            };
            let mut spans = Vec::with_capacity(line.spans.len() + 1);
            spans.push(prefix);
            spans.extend(line.spans);
            Line::from(spans)
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn render_node_inner(
    read: &mut read::ReadRows,
    node: &ProjectedNode,
    timeline_item: Option<&str>,
    body: &str,
    view: Option<&serde_json::Value>,
    time: Option<f64>,
    usage_meta: Option<&str>,
    now_ms: i64,
    tz_offset_minutes: i64,
    // render gates bound to the /display items (false on legacy/no config).
    show_clock: bool,
    show_turn_timing: bool,
    width: usize,
    usage_inline: bool,
    show_turn_usage_footer: bool,
    usage_expanded: bool,
    // completion info: official turn aggregate + temporary hover.
    turn_usage: Option<&TurnTokenUsage>,
    hover_usage: bool,
    // host-facts: the failed tool card's raw user-facing reason (sourced
    // from the underlying node, like usage_meta).
    reason: Option<&str>,
    // host-facts (MAJOR-2 fix): the promoted-to-background job id
    // (sourced from the underlying node, like usage_meta).
    promoted_job: Option<&str>,
    // derived chrome rows (per-member job outcome + retained-output hint).
    execution_rows: &[String],
    patch_card: Option<crate::render::tool::PatchCard>,
    // the real call/result envelope window and the display facet.
    raw_arguments: Option<&str>,
    result_meta: Option<&serde_json::Value>,
    raw_result: Option<&serde_json::Value>,
    result_is_error: Option<bool>,
    working_dir: Option<&str>,
    settled_tool_name: Option<&str>,
    error_name: Option<&str>,
    error_code: Option<&str>,
    tool_started_at: Option<f64>,
    tool_finished_at: Option<f64>,
    show_tool_timing: bool,
    // typed interrupted fact from the underlying node.
    unfinished: bool,
    turn_decode_stats: Option<(u64, u64)>,
    standard: bool,
    is_detailed: bool,
    is_debug: bool,
    show_debug_detail: bool,
    debug_trace: Option<&str>,
    call_id: Option<&str>,
    tool_result_summary: Option<(&str, bool, bool)>,
) -> Vec<Line<'static>> {
    // Group header: Default routine-run fold (`▸ N 次操作 · K 个文件 · +A · −D`)
    // or Detailed adjacent same-operation group (`▸ <verb> × <count>  <target>  <result>`).
    if node.kind == FullscreenNodeKind::Tool && node.group_header && !node.shadowed {
        let chevron = if node.collapsed { "▸ " } else { "▾ " };
        if let Some(verb) = node.group_verb.as_deref() {
            let verb_col = format!("{verb} × {}", node.group_count);
            let result_style = if node.group_result_warning {
                crate::theme::timeline_warning()
            } else {
                crate::theme::tool_result_style()
            };
            return vec![
                crate::render::tool::aligned_tool_row_structured(
                    Some(Span::styled(chevron, crate::theme::chevron())),
                    &verb_col,
                    node.group_target.as_deref().unwrap_or(""),
                    node.group_target_paths.as_deref(),
                    node.group_result.as_deref(),
                    node.group_compact_result.as_deref(),
                    None,
                    result_style,
                    node.group_result_warning,
                    node.batch_columns,
                    width,
                )
                .line,
            ];
        }
        return vec![activity::header(node, width, &Default::default())];
    }

    // individual tool row. Anomaly rows carry a prominent left
    // bar (and `[异常]` badge in Mono); Detailed single rows share the
    // 3-column alignment with group headers; Debug reveals real trace/id/args/
    // return when selected or expanded.
    if node.kind == FullscreenNodeKind::Tool && !node.shadowed && !node.group_header {
        let card_kind = view
            .and_then(|view| view.get("card"))
            .and_then(|value| value.as_str());
        let display = if node.collapsed {
            ToolDisplay::Collapsed
        } else if card_kind == Some("search") {
            ToolDisplay::Expanded
        } else {
            ToolDisplay::Preview
        };
        let fallback_name = settled_tool_name.unwrap_or(&node.title);
        if let Some(mut card) = patch_card {
            read.patch(&mut card);
            if show_debug_detail {
                if card_kind == Some("terminal")
                    && let Some(output) = view.and_then(|v| v["output"].as_str())
                {
                    for line in output.lines() {
                        let wrapped = wrap_plain(line, width, crate::theme::tool_object_style());
                        read.record(card.lines.len(), line, &wrapped, None);
                        card.lines.extend(wrapped);
                    }
                }
                card.lines.extend(render_debug_tool_detail(
                    read,
                    card.lines.len(),
                    width,
                    call_id,
                    debug_trace,
                    raw_arguments,
                    raw_result,
                    body,
                    view,
                    None,
                    false,
                ));
            }
            return card.lines;
        }
        let facts = ToolFacts {
            view,
            fallback_name,
            presenter_title: node.title.as_ref(),
            body,
            settled: node.settled,
            failed: node.failed,
            unfinished,
            reason,
            promoted_job,
            execution_rows,
            raw_arguments,
            result_meta,
            raw_result,
            result_is_error,
            working_dir,
            error_name,
            error_code,
            started_at: tool_started_at,
            finished_at: tool_finished_at,
            show_timing: show_tool_timing,
        };
        let prefix = if node.batch_columns.is_some()
            || ((is_detailed || is_debug)
                && node.settled
                && !node.failed
                && !unfinished
                && node.group_branch.is_none())
        {
            Span::styled(
                if node.collapsed { "▸ " } else { "▾ " },
                crate::theme::chevron(),
            )
        } else {
            crate::render::tool::fullscreen_tool_prefix_span(
                node.settled,
                node.collapsed,
                node.failed,
            )
        };
        if standard
            && !is_detailed
            && !is_debug
            && !node.stopped
            && node.failed
            && !unfinished
            && node.collapsed
            && promoted_job.is_none()
            && execution_rows.is_empty()
            && let Some(reason) = reason.filter(|s| !s.trim().is_empty())
        {
            return failed_operation_rows(read, fallback_name, reason, width);
        }
        let anomaly = node.stopped
            || node.failed
            || unfinished
            || crate::render::tool::tool_http_failure_code(view).is_some();
        let card_width = if anomaly {
            // The monochrome badge replaces the two-cell rail. Reserve
            // its actual width before fitting the title and failure status.
            width.saturating_sub(anomaly_inset()).max(1)
        } else {
            width
        };
        let derived_status = if node.stopped {
            Some(crate::render::tool::stopped_status(view))
        } else {
            crate::render::tool::derive_status(&facts)
        };
        let mut card = crate::render::tool::tool_card_with_status(
            &facts,
            card_width,
            display,
            ToolTarget::Fullscreen,
            Some(prefix.clone()),
            derived_status.as_ref(),
        );
        if standard
            && node.failed
            && card.body_kind == crate::render::tool::CardBodyKind::GenericDocument
            && let (Some(reason), Some(document)) = (
                reason,
                view.and_then(crate::render::tool::presented_document),
            )
            && document.trim() == reason.trim()
        {
            card.clear_body();
        }
        if is_debug && !node.collapsed {
            match card.body_kind {
                crate::render::tool::CardBodyKind::RawFallback => {
                    if crate::render::tool::tool_return_text(view, raw_result, body).is_some() {
                        card.clear_body();
                    }
                }
                crate::render::tool::CardBodyKind::GenericDocument => {
                    if let Some(doc) = view.and_then(crate::render::tool::presented_document) {
                        let trimmed = doc.trim();
                        if !trimmed.is_empty()
                            && (crate::render::tool::raw_result_covers_preview_text(
                                raw_result, trimmed,
                            ) || (card_kind != Some("diff")
                                && crate::render::tool::raw_result_debug_text(raw_result)
                                    .is_none()
                                && body.trim() == trimmed))
                        {
                            card.clear_body();
                        }
                    }
                }
                _ => {}
            }
        }
        let card_rendered_file_changes =
            card.body_kind == crate::render::tool::CardBodyKind::FileChanges;
        *read = std::mem::take(&mut card.read);
        let mut rows = card.into_lines();
        if (is_detailed || is_debug)
            && !anomaly
            && ((node.settled && derived_status.is_none())
                || (!node.settled && node.is_batch_member() && standard))
            && !rows.is_empty()
        {
            let title = crate::render::tool::derive_title_with_facts(
                view,
                node.title.as_ref(),
                fallback_name,
                raw_arguments,
                result_meta,
                raw_result,
                node.settled,
                node.failed,
                result_is_error,
                working_dir,
            );
            let verb = projection::domain_label(fallback_name)
                .or(title.action.as_deref())
                .unwrap_or_else(|| tr(k::TOOL_ACTION_CALL));
            let timing = (show_tool_timing
                && tool_finished_at
                    .zip(tool_started_at)
                    .is_some_and(|(end, start)| end - start >= 50.0))
            .then(|| crate::render::tool::duration_text(tool_started_at, tool_finished_at))
            .flatten();
            let (res_text, res_style, priority_result) = match tool_result_summary {
                Some((summary, abnormal, warning)) => (
                    Some(summary),
                    if abnormal {
                        crate::theme::anomaly_text_style()
                    } else if warning {
                        crate::theme::timeline_warning()
                    } else {
                        crate::theme::tool_result_style()
                    },
                    abnormal || warning,
                ),
                None => (None, crate::theme::tool_result_style(), false),
            };
            let file_changes = crate::render::tool::extract_file_change_facts(
                view,
                fallback_name,
                raw_arguments,
                result_meta,
                raw_result,
                node.settled,
                node.failed,
                result_is_error,
                working_dir,
            );
            let target_paths = file_changes
                .as_ref()
                .map(crate::render::tool::FileChangeFacts::display_paths)
                .filter(|paths| !paths.is_empty());
            let compact_result = if file_changes
                .as_ref()
                .is_some_and(crate::render::tool::FileChangeFacts::has_conflict)
            {
                Some(tr(k::TL_FILE_CONFLICT).to_string())
            } else {
                file_changes
                    .as_ref()
                    .and_then(crate::render::tool::FileChangeFacts::total_counts)
                    .filter(|(add, del)| *add > 0 || *del > 0)
                    .map(|(add, del)| format!("+{add} −{del}"))
            };
            let rendered = crate::render::tool::aligned_tool_row_structured(
                Some(prefix),
                verb,
                &title.object,
                target_paths.as_deref(),
                res_text,
                compact_result.as_deref(),
                timing.as_deref(),
                res_style,
                priority_result,
                node.batch_columns,
                card_width,
            );
            read.replace_title(rendered.object.filter(|_| title.command));
            rows[0] = rendered.line;
        } else if !anomaly
            && node.settled
            && derived_status.is_none()
            && !rows.is_empty()
            && let Some((summary, abnormal, warning)) = tool_result_summary
            && (abnormal || warning)
        {
            let suffix_style = if abnormal {
                crate::theme::anomaly_text_style()
            } else {
                crate::theme::timeline_warning()
            };
            rows[0]
                .spans
                .push(Span::styled(" · ", crate::theme::tool_result_style()));
            rows[0]
                .spans
                .push(Span::styled(summary.to_string(), suffix_style));
            rows[0] = crate::tui::truncate_line(std::mem::take(&mut rows[0]), card_width);
        }
        if anomaly {
            let (accent, surface) = if node.stopped {
                (crate::theme::timeline_warning(), Style::default())
            } else {
                crate::theme::failed_operation_styles()
            };
            if standard
                && node.failed
                && let Some(title) = rows.first_mut()
                && let Some(color) = accent.fg
            {
                // Keep the status glyph's own semantic error color.
                for span in title.spans.iter_mut().skip(1) {
                    span.style = span.style.fg(color);
                }
            }
            let title_prefix = paint_anomaly_rows(&mut rows, width, accent, surface, true);
            read.prefix(0, title_prefix);
            for (index, line) in rows.iter().enumerate().skip(1) {
                read.prefix(
                    index,
                    line.spans.iter().take(2).map(|s| s.content.len()).sum(),
                );
            }
        }
        if is_debug && (!node.collapsed || show_debug_detail) {
            let file_changes = crate::render::tool::extract_file_change_facts(
                view,
                fallback_name,
                raw_arguments,
                result_meta,
                raw_result,
                node.settled,
                node.failed,
                result_is_error,
                working_dir,
            );

            rows.extend(render_debug_tool_detail(
                read,
                rows.len(),
                card_width,
                call_id,
                debug_trace,
                raw_arguments,
                raw_result,
                body,
                view,
                file_changes.as_ref(),
                !card_rendered_file_changes,
            ));
        }
        return rows;
    }

    if node.shadowed {
        let label = match node.kind {
            FullscreenNodeKind::User | FullscreenNodeKind::Assistant => body
                .lines()
                .next()
                .filter(|line| !line.trim().is_empty())
                .unwrap_or(node.title.as_ref()),
            _ => node.title.as_ref(),
        };
        return vec![Line::styled(
            crate::selection::truncate(&format!("· {label}"), width),
            compaction_secondary(),
        )];
    }
    // Assistant hierarchy: intermediate prose sits at col 0 (no green bar,
    // no `✦`); the turn's final reply carries a faint `✦ ` prefix with 2-col
    // hanging indent (separated from preceding activity). Markdown and code
    // highlighting are preserved via `render_body`.
    if node.kind == FullscreenNodeKind::Assistant {
        if body.trim().is_empty() {
            // Defensive only: keep a selectable single row instead of a gap.
            return wrap_plain(
                "◆",
                width,
                Style::default().fg(crate::theme::palette().text_primary),
            );
        }
        let timestamp = show_clock
            .then(|| crate::tui::format_ts_compact(time, now_ms, tz_offset_minutes))
            .flatten();
        let reserve = timestamp.as_ref().map(|_| TIMESTAMP_RESERVE).unwrap_or(0);
        let star_indent = if node.is_final_assistant { 2 } else { 0 };
        let body_width = width.saturating_sub(reserve + star_indent).max(1);
        let mut content_rows = render_body(
            read,
            FullscreenNodeKind::Assistant,
            body,
            body_width,
            node.failed,
            node.outcome,
            0,
        );
        if node.is_final_assistant {
            // Emphasize a plain lead-in without rewriting markdown or the source.
            if standard
                && let Some(first) = content_rows.first_mut()
                && let Some(span) = first.spans.first_mut()
                && let Some(end) = span.content.find([':', '：', '，'])
            {
                let (label, rest) = span.content.split_at(end);
                let blocked = label.ends_with("受阻") || label.ends_with(" blocked");
                if !label.is_empty()
                    && label.chars().all(|c| c.is_alphanumeric() || c == ' ')
                    && (blocked || rest.starts_with(": ") && rest.len() > 2)
                {
                    let split = if blocked { end } else { end + 1 };
                    let tail = Span::styled(span.content[split..].to_owned(), span.style);
                    span.content = span.content[..split].to_owned().into();
                    if blocked {
                        span.style = span.style.patch(crate::theme::timeline_warning());
                    }
                    span.style = span.style.add_modifier(Modifier::BOLD);
                    first.spans.insert(1, tail);
                }
            }
            let star = crate::theme::glyph(|g| &g.final_star);
            let star_style = crate::theme::final_star_style();
            for (idx, line) in content_rows.iter_mut().enumerate() {
                let prefix = if idx == 0 {
                    Span::styled(format!("{star} "), star_style)
                } else {
                    Span::raw("  ")
                };
                read.prefix(idx, prefix.content.len());
                line.spans.insert(0, prefix);
            }
        }
        if let (Some(ts), Some(first)) = (&timestamp, content_rows.first_mut()) {
            let used: usize = first
                .spans
                .iter()
                .map(|span| UnicodeWidthStr::width(span.content.as_ref()))
                .sum();
            let pad = width
                .saturating_sub(used + UnicodeWidthStr::width(ts.as_str()))
                .saturating_sub(1);
            let dim = crate::theme::muted();
            first.spans.push(Span::raw(" ".repeat(pad)));
            first.spans.push(Span::styled(format!(" {ts}"), dim));
        }
        let mut rows = content_rows;
        if usage_inline && let Some(meta) = usage_meta {
            let dim = crate::theme::muted();
            rows.extend(
                wrap_plain(meta, width.saturating_sub(2).max(1), dim)
                    .into_iter()
                    .map(|line| {
                        Line::from(
                            std::iter::once(Span::raw("  "))
                                .chain(line.spans)
                                .collect::<Vec<_>>(),
                        )
                    }),
            );
        }
        return rows;
    }

    // Fullscreen user message: theme accent left bar + surface background fill,
    // retaining the manual three-line fold, padding and optional trailing
    // timestamp when `messageClock` is enabled.
    if node.kind == FullscreenNodeKind::User {
        let width = width.max(1);
        let timestamp = show_clock
            .then(|| crate::tui::format_ts_compact(time, now_ms, tz_offset_minutes))
            .flatten();
        let reserve = if timestamp.is_some() {
            TIMESTAMP_RESERVE
        } else {
            0
        };
        let mut rows = render_user_block(
            read,
            body,
            width,
            reserve,
            node.collapsed
                .then_some(crate::fullscreen::USER_PROMPT_COLLAPSED_MAX_LINES),
            standard,
            node.card_pad,
        );
        if let (Some(ts), Some(first)) = (&timestamp, rows.get_mut(usize::from(node.card_pad))) {
            let fill = first.spans[1].style;
            let dim = fill.patch(crate::theme::muted());
            let used: usize = first
                .spans
                .iter()
                .map(|span| UnicodeWidthStr::width(span.content.as_ref()))
                .sum();
            let pad = width
                .saturating_sub(used + UnicodeWidthStr::width(ts.as_str()))
                .saturating_sub(1);
            first.spans.push(Span::styled(" ".repeat(pad), fill));
            first.spans.push(Span::styled(format!(" {ts}"), dim));
        }
        return rows;
    }
    if node.kind == FullscreenNodeKind::Meta {
        let lines = wrap_plain(&node.title, width, crate::theme::muted());
        read.record(0, &node.title, &lines, None);
        return lines;
    }
    // TurnComplete footer:
    // - Default (`!show_turn_usage_footer`): strictly ONE line with elapsed
    //   time and real output speed ONLY — no token usage and no clock.
    // - Detailed / Debug / Custom with `turnUsage`: elapsed + real speed +
    //   inspectable token usage (`▸ <N> Tokens · 本轮用量`, expandable via `e`
    //   or hover), sharing `turn_completion_layout` with viewport hit-testing.
    if node.kind == FullscreenNodeKind::TurnComplete {
        let dim = crate::theme::muted();
        let ended_clock = crate::tui::format_clock_local(time, tz_offset_minutes);
        let CompletionLayout {
            timing_row,
            last_row: base_line,
            ..
        } = turn_completion_layout(
            node.title.as_ref(),
            show_turn_timing,
            node.turn_elapsed.as_deref(),
            turn_decode_stats,
            show_turn_usage_footer,
            turn_usage,
            usage_expanded,
            width,
            is_detailed || is_debug,
        );
        let hover_detail = (show_turn_usage_footer && hover_usage)
            .then(|| turn_usage.and_then(turn_usage_hover_detail))
            .flatten();
        let line = if let Some(detail) = hover_detail {
            let base_w = UnicodeWidthStr::width(base_line.as_str());
            if base_w.saturating_add(3) >= width {
                detail
            } else {
                format!("{base_line} · {detail}")
            }
        } else {
            base_line
        };
        let mut rows = Vec::new();
        let mut push_row = |text: String, timing: bool| {
            let mut spans = Vec::new();
            if standard && timing {
                for segment in text.split("    ") {
                    if !spans.is_empty() {
                        spans.push(Span::raw("    "));
                    }
                    if let Some((name, value)) = segment.split_once(' ') {
                        spans.push(Span::styled(
                            format!("{name} "),
                            crate::theme::tool_result_style(),
                        ));
                        spans.push(Span::styled(
                            value.to_owned(),
                            crate::theme::primary_text().add_modifier(Modifier::BOLD),
                        ));
                    } else {
                        spans.push(Span::styled(segment.to_owned(), dim));
                    }
                }
            } else {
                spans.push(Span::styled(text, dim));
            }
            rows.push(crate::tui::truncate_line(Line::from(spans), width));
        };
        if let Some(timing) = timing_row {
            push_row(timing, true);
        }
        push_row(
            line,
            (!show_turn_usage_footer || turn_usage.is_none())
                && show_turn_timing
                && (node.turn_elapsed.is_some() || turn_decode_stats.is_some()),
        );
        if usage_expanded && let Some(usage) = turn_usage {
            let detail = turn_usage_expanded_detail(
                usage,
                show_turn_timing
                    .then_some(node.turn_elapsed.as_deref())
                    .flatten(),
                show_turn_timing.then_some(ended_clock.as_deref()).flatten(),
            );
            rows.extend(fold_hint_lines(&detail, width, dim));
        }
        return rows;
    }
    if node.kind == FullscreenNodeKind::Step {
        let rule_style = crate::theme::step_rule_style();
        let label = format!("── {} ", node.title);
        let label_w = UnicodeWidthStr::width(label.as_str());
        let mut spans = vec![Span::styled(label, rule_style)];
        if width > label_w {
            spans.push(Span::styled(
                "─".repeat(width - label_w),
                crate::theme::panel_border(),
            ));
        }
        return vec![crate::tui::truncate_line(Line::from(spans), width)];
    }
    if node.kind == FullscreenNodeKind::Thinking {
        let glyph = if node.collapsed { "▸" } else { "▾" };
        let mut rows = vec![crate::tui::truncate_line(
            Line::from(vec![
                Span::styled(format!("{glyph} "), crate::theme::muted()),
                Span::styled(
                    node.title.to_string(),
                    Style::default().fg(crate::theme::palette().thinking),
                ),
            ]),
            width,
        )];
        if !node.collapsed && !body.is_empty() {
            let mut body_map = read::ReadRows::default();
            let mut skip = 0;
            let mut body_rows = render_body(
                &mut body_map,
                node.kind,
                body,
                width,
                node.failed,
                node.outcome,
                2,
            );
            if node.foldable && body_rows.len() > INLINE_PREVIEW_ROWS {
                let hidden = body_rows.len() - INLINE_PREVIEW_ROWS;
                let hint = crate::theme::muted();
                if !node.settled {
                    skip = hidden;
                    body_rows = body_rows.split_off(hidden);
                    body_rows.splice(
                        0..0,
                        fold_hint_lines(&tw!(k::FOLD_HINT_OLDER, "n" => hidden), width, hint),
                    );
                } else {
                    body_map.truncate(INLINE_PREVIEW_ROWS);
                    body_rows.truncate(INLINE_PREVIEW_ROWS);
                    body_rows.extend(fold_hint_lines(
                        &tw!(k::FOLD_HINT_MORE, "n" => hidden),
                        width,
                        hint,
                    ));
                }
            }
            rows.push(Line::from(""));
            read.append_body(rows.len(), body_map, skip, body_rows.len());
            rows.extend(body_rows);
        }
        return rows;
    }
    let mut icon_tint = None;
    let icon = match node.kind {
        FullscreenNodeKind::User => "▌",
        FullscreenNodeKind::Message => "◆",
        FullscreenNodeKind::Meta => "",
        FullscreenNodeKind::Assistant => "◆",
        FullscreenNodeKind::Thinking => unreachable!(),
        FullscreenNodeKind::Tool => {
            if node.collapsed {
                "•"
            } else {
                "▾"
            }
        }
        // the failure block's own title already starts with the
        // official outcome glyph; prefixing another one would duplicate it.
        FullscreenNodeKind::Error => "",
        FullscreenNodeKind::Turn => "─",
        FullscreenNodeKind::Step => unreachable!(),
        FullscreenNodeKind::Marker | FullscreenNodeKind::Generic => {
            use crate::theme::{glyph, palette};
            match timeline_item {
                Some("user") => {
                    icon_tint = Some(palette().timeline_notice);
                    glyph(|g| &g.timeline_notice)
                }
                Some("contextInjection") => glyph(|g| &g.timeline_context),
                Some("requestRoute") => glyph(|g| &g.timeline_route),
                Some("sessionLifecycle") => glyph(|g| &g.timeline_lifecycle),
                Some("deliverables" | "compaction") => glyph(|g| &g.timeline_anchor),
                None if node.kind == FullscreenNodeKind::Marker => glyph(|g| &g.timeline_anchor),
                _ => {
                    icon_tint = Some(palette().timeline_unknown);
                    glyph(|g| &g.timeline_unknown)
                }
            }
        }
        // Shell block icon (dedicated node, NOT a tool card).
        FullscreenNodeKind::Shell => "$",
        // job-output batch row follows the fold-glyph language (▸/▾).
        FullscreenNodeKind::JobOutput => {
            if node.collapsed {
                "▸"
            } else {
                "▾"
            }
        }
        // handled by the dim early-return above (unreachable).
        FullscreenNodeKind::TurnComplete => "●",
    };
    let color = match node.kind {
        FullscreenNodeKind::User => crate::theme::palette().accent_system,
        FullscreenNodeKind::Message => crate::theme::palette().accent_info,
        FullscreenNodeKind::Meta => crate::theme::palette().gray,
        FullscreenNodeKind::Assistant => crate::theme::palette().accent_info,
        FullscreenNodeKind::Thinking => unreachable!(),
        // the collapsed tool row uses the terminal theme's
        // `accent_tool` (Reset with structural weight) — the presenter title
        // never falls back to a bare tool name when the presenter supplied
        // one (title priority above); failed keeps the error accent.
        FullscreenNodeKind::Tool if node.failed => crate::theme::palette().accent_error,
        FullscreenNodeKind::Tool if node.collapsed => crate::theme::palette().dot_silent,
        FullscreenNodeKind::Tool => crate::theme::palette().tool_action,
        FullscreenNodeKind::Error => outcome_color(node.outcome),
        FullscreenNodeKind::Turn
        | FullscreenNodeKind::Step
        | FullscreenNodeKind::Marker
        | FullscreenNodeKind::Generic => crate::theme::palette().gray,
        // Shell block color (cyan for running, green for success, red for error).
        FullscreenNodeKind::Shell => {
            // For now, use Cyan; the state-based coloring is in the body.
            crate::theme::palette().accent_info
        }
        // job-output summary rows carry the process-live accent (cyan,
        // like the Shell block); terminal rows early-return dim above.
        FullscreenNodeKind::JobOutput => crate::theme::palette().accent_info,
        // dim early-return above (unreachable).
        FullscreenNodeKind::TurnComplete => crate::theme::palette().gray,
    };
    // compact trailing timestamp on the title row, right-aligned
    // (Grok lineage; the wrap budget reserves the timestamp width so it can
    // never collide with the title). Contract kinds only: turn boundary,
    // User, Assistant, Shell. No envelope time → no timestamp (honest
    // degradation). The timestamp is render-only — copy text is node.body.
    let timestamp = if show_clock {
        match node.kind {
            FullscreenNodeKind::User
            | FullscreenNodeKind::Assistant
            | FullscreenNodeKind::Shell
            | FullscreenNodeKind::Turn => {
                crate::tui::format_ts_compact(time, now_ms, tz_offset_minutes)
            }
            _ => None,
        }
    } else {
        None
    };
    let title_budget = timestamp
        .as_ref()
        .map(|ts| {
            width
                .saturating_sub(UnicodeWidthStr::width(ts.as_str()) + 1)
                .max(1)
        })
        .unwrap_or(width);
    // 回合导航：回合组头行（「回合 N」）用可读灰阶呈现 —— 与完成标记
    // 同一语言，不抢正文视觉权重；不再叠 DIM（终端 DIM 不可测量且会把
    // 辅助文字压到标准以下）。
    let emphasis = if matches!(
        node.kind,
        FullscreenNodeKind::Turn | FullscreenNodeKind::Generic | FullscreenNodeKind::Marker
    ) {
        Modifier::empty()
    } else {
        Modifier::BOLD
    };
    let title_text = if icon.is_empty() {
        node.title.to_string()
    } else {
        format!("{icon} {}", node.title)
    };
    let missing_image = node.kind == FullscreenNodeKind::Error && missing_image(error_code);
    let badge = "[ERROR] ";
    let show_badge = node.kind == FullscreenNodeKind::Error
        && node.failed
        && (!missing_image || title_text.width() + badge.len() <= title_budget)
        && crate::theme::color_support() == crate::theme::ColorSupport::Mono;
    let style = Style::default().fg(color).add_modifier(emphasis);
    let mut rows = if show_badge {
        wrap_plain(&format!("{badge}{title_text}"), title_budget, style)
    } else {
        wrap_plain(&title_text, title_budget, style)
    };
    // Count the badge in wrapping, but exclude its bytes from selection and copy.
    let mut prefixes = Vec::new();
    if show_badge {
        let mut remaining = badge.len();
        for row in &mut rows {
            let text = row.spans[0].content.to_mut();
            let count = remaining.min(text.len());
            prefixes.push(text.drain(..count).collect::<String>());
            remaining -= count;
            if remaining == 0 {
                break;
            }
        }
    }
    read.record(0, &title_text, &rows, None);
    for (i, prefix) in prefixes.into_iter().enumerate() {
        read.prefix(i, prefix.len());
        rows[i]
            .spans
            .insert(0, Span::styled(prefix, crate::theme::error_badge_style()));
    }
    // Failure titles already contain the glyph. The badge may span entire
    // rows before the first glyph byte, and its separator can wrap too.
    let marker = if show_badge {
        outcome_glyph(node.outcome)
    } else {
        icon
    };
    if !marker.is_empty()
        && title_text
            .strip_prefix(marker)
            .is_some_and(|tail| tail.starts_with(' '))
    {
        read.skip_prefix(marker.len() + 1);
    }
    if let Some(tint) = icon_tint {
        let spans = &mut rows[0].spans;
        spans[0].content.to_mut().drain(..icon.len());
        spans.insert(0, Span::styled(icon, Style::default().fg(tint)));
    }
    if let (Some(ts), Some(first)) = (&timestamp, rows.first_mut()) {
        let dim = crate::theme::muted();
        let used: usize = first
            .spans
            .iter()
            .map(|span| UnicodeWidthStr::width(span.content.as_ref()))
            .sum();
        let pad = width
            .saturating_sub(used + UnicodeWidthStr::width(ts.as_str()))
            .saturating_sub(1);
        first.spans.push(Span::raw(" ".repeat(pad)));
        first.spans.push(Span::styled(format!(" {ts}"), dim));
    }
    // Keep the interruption visible without repeating the recovery prompt.
    // Its full detail remains available in the error reader.
    if standard
        && !is_detailed
        && !is_debug
        && node.kind == FullscreenNodeKind::Error
        && node.outcome == TurnOutcome::Cancelled
    {
        return rows;
    }
    // the same derived execution rows used by Tool cards are rendered for
    // Shell/JobOutput too (including while collapsed). They are chrome: never
    // part of the body or copy. This is where a manual background launch's
    // retained-output hint and real running/terminal status stay visible.
    if matches!(
        node.kind,
        FullscreenNodeKind::Shell | FullscreenNodeKind::JobOutput
    ) && !execution_rows.is_empty()
    {
        let dim = crate::theme::muted();
        for row in execution_rows {
            rows.extend(
                wrap_plain(row, width.saturating_sub(2).max(1), dim)
                    .into_iter()
                    .map(|line| {
                        Line::from(
                            std::iter::once(Span::raw("  "))
                                .chain(line.spans)
                                .collect::<Vec<_>>(),
                        )
                    }),
            );
        }
    }
    let body_start = rows.len();
    if missing_image {
        rows.extend(missing_image_rows(width, ScreenMode::Fullscreen, true));
    } else if !node.collapsed && !body.is_empty() {
        let mut body_map = read::ReadRows::default();
        let mut skip = 0;
        let mut body_rows = render_body(
            &mut body_map,
            node.kind,
            body,
            width,
            node.failed,
            node.outcome,
            if node.kind == FullscreenNodeKind::Error {
                4
            } else {
                2
            },
        );
        if node.kind != FullscreenNodeKind::Tool
            && node.foldable
            && body_rows.len() > INLINE_PREVIEW_ROWS
        {
            let hidden = body_rows.len() - INLINE_PREVIEW_ROWS;
            let hint = crate::theme::muted();
            if node.kind == FullscreenNodeKind::Thinking && !node.settled {
                skip = hidden;
                body_rows = body_rows.split_off(hidden);
                body_rows.splice(
                    0..0,
                    fold_hint_lines(&tw!(k::FOLD_HINT_OLDER, "n" => hidden), width, hint),
                );
            } else {
                body_map.truncate(INLINE_PREVIEW_ROWS);
                body_rows.truncate(INLINE_PREVIEW_ROWS);
                body_rows.extend(fold_hint_lines(
                    &tw!(k::FOLD_HINT_MORE, "n" => hidden),
                    width,
                    hint,
                ));
            }
        }
        // thinking 头行后强制 1 空行（Grok maybe_prepend_header）。
        if node.kind == FullscreenNodeKind::Thinking {
            rows.push(Line::from(""));
        }
        read.append_body(rows.len(), body_map, skip, body_rows.len());
        rows.extend(body_rows);
    }
    if node.kind == FullscreenNodeKind::Error && !missing_image {
        let detail_hint = tr(k::FS_ERROR_DETAIL_HINT);
        if rows.len() > body_start
            && let Some(last) = rows.last_mut()
            && last.width() + 3 + detail_hint.width() <= width
        {
            last.spans.push(Span::styled(
                format!(" · {detail_hint}"),
                crate::theme::muted(),
            ));
        } else {
            let start = rows.len();
            let prefix = if start == body_start { "  └ " } else { "  " };
            rows.extend(wrap_plain(
                &format!("{prefix}{detail_hint}"),
                width,
                crate::theme::muted(),
            ));
            read.omit(start..rows.len());
        }
    }
    // per-step usage/timing metadata as ONE dim row under the body
    // (Grok renders no per-reply token row; the contract §4 pins this line —
    // token/duration formats follow Grok's lineage). Not part of `body`:
    // copy semantics stay exact-text.
    // 默认折叠——仅 `turnUsage` display 项 on 时占
    // 历史行；数据保留在节点（Viewer 恒可读）并聚合进完成标记（可展开）。
    if let Some(meta) = usage_meta.filter(|_| !node.collapsed && usage_inline) {
        let dim = crate::theme::muted();
        rows.extend(
            wrap_plain(meta, width.saturating_sub(2).max(1), dim)
                .into_iter()
                .map(|line| {
                    Line::from(
                        std::iter::once(Span::raw("  "))
                            .chain(line.spans)
                            .collect::<Vec<_>>(),
                    )
                }),
        );
    }
    rows
}

/// Render semantic content with the same Markdown pipeline as Minimal for
/// Assistant/Thinking. Tool and generic presenter output remains preformatted
/// text; styling/wrapping is still CJK-safe.
fn render_body(
    read: &mut read::ReadRows,
    kind: FullscreenNodeKind,
    body: &str,
    width: usize,
    failed: bool,
    outcome: TurnOutcome,
    indent: usize,
) -> Vec<Line<'static>> {
    let content_width = width.saturating_sub(indent).max(1);
    if matches!(
        kind,
        FullscreenNodeKind::Assistant | FullscreenNodeKind::Thinking | FullscreenNodeKind::Message
    ) {
        let markdown = if kind == FullscreenNodeKind::Assistant {
            body.trim_matches(['\r', '\n'])
        } else {
            body
        };
        let offset = body.len() - body.trim_start_matches(['\r', '\n']).len();
        let offset = if kind == FullscreenNodeKind::Assistant {
            offset
        } else {
            0
        };
        let starts = reader::source_line_starts(markdown);
        let mut previous = None;
        let (renderer, table_fences) = markdown_with_width(markdown, theme(), content_width);
        let view = renderer.view();
        let code = reader::code_lines(renderer.source(), view.line_source_map, &table_fences);
        let mut out = Vec::new();
        for ((line, code), &source_line) in view.lines.iter().zip(code).zip(view.line_source_map) {
            for mut line in split_line_breaks(vec![line.clone()]) {
                let logical = line.to_string();
                if kind == FullscreenNodeKind::Thinking {
                    line.spans = line
                        .spans
                        .into_iter()
                        .map(crate::tui::widgets::thinking_span)
                        .collect();
                }
                let rows = wrap_markdown_line(
                    &line,
                    if code { content_width } else { width.max(1) },
                    code,
                );
                let source = read::original_offset(markdown, &starts, source_line, &logical);
                read.record(out.len(), &logical, &rows, source.map(|b| offset + b));
                read.original_break(out.len(), read::original_gap(markdown, previous, source));
                previous = source.map(|start| start + logical.len());
                out.extend(rows);
            }
        }
        return out;
    }
    // Error rows are toned by the official outcome (failed red, everything
    // else warning yellow); other bodies keep their existing failed/gray split.
    let fg = if kind == FullscreenNodeKind::Error {
        outcome_color(outcome)
    } else if failed {
        crate::theme::palette().accent_error
    } else {
        crate::theme::palette().text_secondary
    };
    let style = Style::default().fg(fg);
    let mut out = Vec::new();
    for line in body.lines() {
        let rows = wrap_plain(line, content_width, style);
        read.record(out.len(), line, &rows, None);
        for mut row in rows {
            let prefix = if kind == FullscreenNodeKind::Error && out.is_empty() {
                Span::styled("  └ ", crate::theme::chevron())
            } else {
                Span::raw("  ")
            };
            read.prefix(out.len(), prefix.content.len());
            row.spans.insert(0, prefix);
            out.push(row);
        }
    }
    out
}

/// Grok `user.rs` `COLLAPSED_MAX_LINES`: a long user prompt is shown as at most
/// three content rows, the last one carrying a ` …` tail.
pub(crate) const USER_PROMPT_COLLAPSED_MAX_LINES: usize = 3;

/// Grok `is_foldable` (`scrollback/blocks/user.rs`, 2bdd1d6a): estimate the
/// prompt's visual line count with a conservative 60-column content width and
/// call it foldable above three lines. The estimate is width-independent by
/// design (Grok uses the same constant); the actual collapsed measurement at
/// the real width only ever shortens the collapsed block.
pub(crate) fn user_prompt_is_foldable(text: &str) -> bool {
    const MIN_CONTENT_WIDTH: usize = 60;
    let mut visual_lines = 0usize;
    for line in text.lines() {
        let width = UnicodeWidthStr::width(line);
        visual_lines += if width == 0 {
            1
        } else {
            width.div_ceil(MIN_CONTENT_WIDTH)
        };
        if visual_lines > USER_PROMPT_COLLAPSED_MAX_LINES {
            return true;
        }
    }
    false
}

pub(crate) fn body_metrics(body: &str) -> (usize, usize) {
    if body.is_empty() {
        return (0, 0);
    }
    // ONE pass: count lines and cells together (the old two-pass version
    // scanned every body twice). ASCII lines use `len()` instead of the
    // unicode-width walk; non-ASCII keeps the exact display width.
    let mut lines = 0usize;
    let mut cells = 0usize;
    for line in body.lines() {
        lines += 1;
        cells += if line.is_ascii() {
            line.len()
        } else {
            UnicodeWidthStr::width(line)
        };
    }
    (lines, cells)
}

fn metric_rows(lines: usize, cells: usize, width: usize) -> usize {
    if lines == 0 {
        0
    } else {
        lines + cells.saturating_sub(lines).div_ceil(width.max(1))
    }
}

/// row estimate for one dim meta annotation
/// (compaction summary / prune price / Assistant usage-timing). Mirrors the
/// render path exactly: `render_node` wraps these rows at `width - 2` (the
/// two-space indent is excluded from the wrap) via one `wrap_plain` call per
/// source line, so the estimate is the same ceil-of-cells math. Meta
/// annotations are single lines in practice; the per-line sum keeps the
/// helper honest if that ever changes.
fn dim_meta_row_estimate(meta: &str, width: usize) -> usize {
    dim_meta_row_estimate_at(meta, width.saturating_sub(2))
}

/// The tool-card chrome estimate uses the card's ACTUAL subordinate column
/// (title text column + 2) instead of the fixed two-column baseline. One
/// shared helper so the estimate and `wrap_plain` in the tool renderer agree.
pub(super) fn dim_meta_row_estimate_at(meta: &str, wrap_width: usize) -> usize {
    let wrap_width = wrap_width.max(1);
    meta.lines()
        .map(|line| UnicodeWidthStr::width(line).div_ceil(wrap_width).max(1))
        .sum::<usize>()
        .max(1)
}

/// Wrap an inline fold hint to the same `content_width = width - 2` used by
/// `render_body` and indent it by two spaces, so every produced line stays
/// within the viewport width instead of relying on a downstream `Paragraph`
/// wrap that would silently split one cache row into two screen rows.
fn fold_hint_lines(text: &str, width: usize, style: Style) -> Vec<Line<'static>> {
    let content_width = width.saturating_sub(2).max(1);
    wrap_plain(text, content_width, style)
        .into_iter()
        .map(|line| {
            Line::from(
                std::iter::once(Span::raw("  "))
                    .chain(line.spans)
                    .collect::<Vec<_>>(),
            )
        })
        .collect()
}

pub(crate) fn wrap_plain(text: &str, width: usize, style: Style) -> Vec<Line<'static>> {
    if width == 0 {
        return vec![Line::from(Span::styled(text.to_string(), style))];
    }
    let mut rows = Vec::new();
    let mut current = String::new();
    let mut current_width = 0usize;
    for cluster in text.graphemes(true) {
        let char_width = UnicodeWidthStr::width(cluster);
        if current_width > 0 && current_width + char_width > width {
            rows.push(Line::from(Span::styled(
                std::mem::take(&mut current),
                style,
            )));
            current_width = 0;
        }
        current.push_str(cluster);
        current_width += char_width;
    }
    rows.push(Line::from(Span::styled(current, style)));
    rows
}

#[cfg(test)]
mod plain_wrap_tests {
    use super::*;

    #[test]
    fn raw_wrap_keeps_extended_clusters_whole() {
        for cluster in ["👩‍💻", "🇨🇳", "👍🏽", "e\u{301}"] {
            let width = UnicodeWidthStr::width(cluster);
            let style = Style::default().fg(Color::Cyan);
            let rows = wrap_plain(&cluster.repeat(3), width, style);
            assert_eq!(
                rows.iter().map(Line::to_string).collect::<Vec<_>>(),
                vec![cluster; 3]
            );
            assert!(rows.iter().all(|row| row.spans[0].style == style));
        }
    }
}

#[test]
fn markdown_code_body_wraps_only_visible_code_columns() {
    for (body, expected) in [
        (
            "  ```txt\n    ab中e\u{301}\n  ```",
            vec!["  ab", "中e\u{301}"],
        ),
        (
            "~~~\n      ab中e\u{301}",
            vec!["    ", "  ab", "中e\u{301}"],
        ),
        ("      ab中e\u{301}", vec!["  ab", "中e\u{301}"]),
        ("  plain", vec!["plai", "n"]),
    ] {
        let rows = render_body(
            &mut read::ReadRows::default(),
            FullscreenNodeKind::Assistant,
            body,
            4,
            false,
            TurnOutcome::Neutral,
            0,
        );
        assert_eq!(
            rows.iter().map(Line::to_string).collect::<Vec<_>>(),
            expected,
            "{body}"
        );
    }
}
