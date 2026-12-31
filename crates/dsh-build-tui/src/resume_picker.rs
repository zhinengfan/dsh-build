//! `/resume`、`/sessions` 和 Ctrl+R 共用的会话选择器。
//!
//! TS 按宿主置顶序和分支活动时间生成一棵有序森林。本次打开期间冻结兄弟序，
//! 刷新按 id 保持选中和视口。Rust 在这份顺序上做筛选、搜索和折叠。
//! 默认隐藏其他草稿，Ctrl+D 可查看同一范围内的全部草稿。未知状态仍可见。
//! 首次高亮当前会话，缺席时选首条可见行。Enter 在当前行只关闭面板。
//!
//! 筛选先于本地标题和远端匹配。搜索平铺，清空后恢复树。父行被筛掉时，
//! 子行升到根层，仍可查看血缘。只有筛选后仍有子行的节点可以折叠。
//! Ctrl+T 切换置顶，Ctrl+X 两次确认归档，归档视图中 Ctrl+R 取消归档。
//! 插件在写入前复核目标和列表版本。

mod search;

pub use search::SearchHit;
use search::{SearchProgress, snippet_line};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::Rect;
#[cfg(test)]
use ratatui::style::Color;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use serde_json::Value;
use unicode_width::UnicodeWidthStr;

use crate::dto::{ResumeSearchScope, TuiAction, payload_str};
use crate::i18n::{k, tr, tw};
use crate::list_input::{ListEdge, QUERY_CURSOR, QueryEditor, edge_selection, step_selection};
use crate::tui::sheet_controller::{
    DocDialogAction, DocDialogController, ListSheetAction, ListSheetController,
};
use crate::tui::workspace::SessionLocation;

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WorkspaceOrigin {
    snapshot_id: u32,
    revision: u32,
    scope_revision: u32,
    request_id: String,
}

/// 一行候选会话，对应 TypeScript 的 `PickerSession`。
#[derive(Debug, Clone, PartialEq)]
pub struct ResumeSessionRow {
    pub session_id: String,
    pub cwd: Option<String>,
    /// Unix epoch ms 创建时间（详情视图显示；排序回退键在 TS）。
    pub created_at: Option<f64>,
    pub title: Option<String>,
    pub parent_session: Option<String>,
    /// 父会话标题（父会话本身也是候选时由 TS 从已折标题回填）；缺省回退父 id。
    pub parent_title: Option<String>,
    /// 宿主的 blank。读取失败时保留未知状态，禁止置顶和归档。
    pub draft: Option<bool>,
    /// 归档会话（宿主 `workspaceRegistry` 账目；缺省 false）。归档只是
    /// 本地视图滤镜的输入 —— 行仍参与同一棵树与同一时间轴。
    pub archived: bool,
    /// 置顶会话（宿主 registry-global pin 集；缺省 false）。置顶段浮顶由
    /// TS 在载荷组装处完成，Rust 不二次排序。
    pub pinned: bool,
    /// 位置滤镜（当前项目）：该行 cwd 落在当前 Git common dir 的任一 worktree
    /// 内（非 Git 时回退当前目录相等）。TS 计算。`None` = 无法判定（无 cwd /
    /// 目录已删除 / git 不可用）—— 只进「全部」，Rust 不伪造归属。
    pub in_current_project: Option<bool>,
    /// 位置滤镜（当前工作树）：该行 cwd 在同一个 worktree root（含子目录）
    /// 内（TS 计算）。`None` = 无法判定，只进「全部」。
    pub in_current_worktree: Option<bool>,
    /// 该行所属工作树的 root（TS 从会话 cwd 解析；非 Git / 未知时缺省）——
    /// 只用于 `v` 详情，不参与筛选。
    pub worktree_path: Option<String>,
    /// 该行的 Git 分支名（`detached` 时缺省）。
    pub git_branch: Option<String>,
    /// Git 归属判定（`gitStatus` 判别位）：非 Git / detached / 未知时借它把
    /// 「没有分支」如实说清楚，而不是一律空白。
    pub git_state: Option<GitState>,
    /// 面板重设计：**最近消息活动时间**（宿主只按 message 事件折出）。行的
    /// 时间列与排序键都是它；缺省 = 该会话没有消息（草稿/未读卷），不冒充。
    pub last_activity_time: Option<f64>,
    /// 可选会话摘要只在空查询下显示。查询片段来自 `resume_search_results`。
    pub snippet: Option<String>,
    /// 用户层 `lastOpenedAt` 偏好（TS 只在切换**提交**时写；缺省 None）。
    /// `r`（跳到最近）读它；**不参与排序**。
    pub last_opened_at: Option<f64>,
    /// 呈现树逻辑深度（根/置顶为 0；载荷序 = DFS 先序）。缺失/非法 → 0。
    pub depth: u32,
    /// 呈现父行 id（过滤/提升后的关系；根/孤儿/置顶行省略）。
    pub tree_parent_id: Option<String>,
    /// 未读（`!`）—— TS 判据 `activitySeq > lastSeenSeq`；归档行恒缺省。
    pub unread: bool,
    /// 沿谱系聚合到该行上的未读**后代**会话数（折叠子树的新活动必须
    /// 一眼可见）。> 0 渲染 `!n`。
    pub unread_descendant_count: u32,
    /// 运行（`◆`）—— 宿主 `workspace/session-activity` 家族合并结果非空。
    pub running: bool,
    /// 待处理（`?`）涵盖本会话和侧聊的请求、队列、待核对的交付与待领取的 Shell 结果。
    pub waiting: bool,
}

impl ResumeSessionRow {
    fn direct_parent(&self) -> Option<&str> {
        self.parent_session
            .as_deref()
            .or(self.tree_parent_id.as_deref())
            .filter(|id| !id.is_empty() && *id != self.session_id)
    }
}

/// 位置滤镜（三档；默认「当前项目」；不可用的档位在面板里不出现，并用一行
/// 说明原因）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ResumeLocation {
    /// 当前项目：当前 Git common-dir 下**所有** worktree 的会话（非 Git 时
    /// 回退「当前目录」—— 两者对用户的含义一致：这个仓库/这个目录下的活）。
    #[default]
    CurrentProject,
    /// 当前工作树：同一个 worktree root 及其子目录（cwd 落在子目录里也算）。
    CurrentWorktree,
    /// 全部会话（不按位置过滤）。
    All,
}

/// 位置、归档和单选条件可组合；Ctrl+D 切换草稿视图。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ResumeCondition {
    #[default]
    All,
    Unread,
    Draft,
}

/// 位置档位不可用的原因（载荷 `projectScopeReason` / `worktreeScopeReason`；
/// 文案由 Rust 出，两个维度共用一套原因）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScopeReason {
    /// 当前会话没有记录 cwd，或该目录已不存在。
    CurrentCwdMissing,
    /// 当前 cwd 不是 Git 仓库。
    CurrentNotGit,
    /// 无法执行 git（未安装/不可用）。
    GitUnavailable,
    /// 其它无法判定（超时/权限/畸形输出）。
    Unknown,
}

impl ScopeReason {
    fn from_payload(value: Option<&str>) -> Option<Self> {
        match value {
            Some("current-cwd-missing") => Some(ScopeReason::CurrentCwdMissing),
            Some("current-not-git") => Some(ScopeReason::CurrentNotGit),
            Some("git-unavailable") => Some(ScopeReason::GitUnavailable),
            Some("unknown") => Some(ScopeReason::Unknown),
            _ => None,
        }
    }

    fn label(self) -> &'static str {
        match self {
            ScopeReason::CurrentCwdMissing => tr(k::RESUME_SCOPE_REASON_CWD_MISSING),
            ScopeReason::CurrentNotGit => tr(k::RESUME_SCOPE_REASON_NOT_GIT),
            ScopeReason::GitUnavailable => tr(k::RESUME_SCOPE_REASON_GIT_UNAVAILABLE),
            ScopeReason::Unknown => tr(k::RESUME_SCOPE_REASON_UNKNOWN),
        }
    }
}

/// 一行会话的 Git 归属判定（载荷 `gitStatus`）。只认下面这几个判别位；其它
/// 值一律按「未知」处理 —— 详情里宁可写「未知」，也不把宿主串原样冒充解释。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitState {
    /// 正常 Git 工作树（分支名在 `gitBranch`）。
    Ok,
    /// cwd 不在任何 Git 仓库内。
    NotGit,
    /// 在 Git 仓库里但 HEAD 不在分支上。
    Detached,
    /// 无法判定（git 不可用 / 超时 / 畸形输出）。
    Unknown,
}

impl GitState {
    fn from_payload(value: Option<&str>) -> Option<Self> {
        match value {
            Some("ok") => Some(GitState::Ok),
            Some("not-git") => Some(GitState::NotGit),
            Some("detached") => Some(GitState::Detached),
            Some("unknown") => Some(GitState::Unknown),
            _ => None,
        }
    }
}

/// 归档状态与工作区范围分别决定候选是否可见。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ResumeArchiveView {
    #[default]
    Unarchived,
    Archived,
}

/// 搜索进程与覆盖提示。是否还有下一批单独记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResumeSearchStatus {
    /// 检索/建索引中（首次搜索要建索引，可能数秒）。
    Building,
    /// 宿主的一句中性说明（已本地化；本地标题/id 过滤仍然生效）。
    Error(String),
}

/// 渲染行的鼠标命中 id（渲染层逐行写入 `resume_picker_hit`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResumeHitRow {
    /// 不可点击行（版本 / prompt / 滤镜 / notice / 状态 / 空状态 / footer）。
    None,
    /// 搜索输入行（单击聚焦搜索，之后的按键进查询）。
    Search,
    /// 候选行（**可见行**索引，与 `cursor` 同域）。
    Row(usize),
    /// Separate from session rows: one click requests another batch.
    More,
}

/// List row hit data from the same frame that painted the picker.
#[derive(Debug, Clone, PartialEq)]
pub struct ResumePickerHit {
    pub inner: Rect,
    pub rows: Vec<ResumeHitRow>,
}

pub(crate) struct ResumePanelRender {
    pub tracked: Vec<(ResumeHitRow, Line<'static>)>,
    /// 首条候选行之前的逻辑行数（页头）。
    pub header_lines: usize,
    /// 底栏的逻辑行数。
    pub footer_lines: usize,
}

/// 一行在当前滤镜 × 搜索 × 折叠态下的呈现位（渲染、光标与可见性共用的
/// 单一事实源；`ResumePicker::tree_slots` 按载荷序逐行计算）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SlotState {
    /// 行本身被滤镜/搜索排除（它的子行会因此降根，而不是跟着消失）。
    FilteredOut,
    /// 行通过滤镜，但祖先被折叠 → 随祖先隐藏（可折叠树语义）。
    HiddenByCollapse,
    /// 行渲染（`depth` = 有效呈现深度）。
    Shown,
}

/// 一行的呈现位。
#[derive(Debug, Clone)]
struct TreeSlot {
    state: SlotState,
    /// 通过筛选的行的有效深度，折叠隐藏时仍用于行宽计算。
    depth: usize,
    /// 可见父行（载荷索引）；`None` = 根。每个 `Shown` 行只存一跳，祖先
    /// 链由 `parents` 逐级回溯 —— 深链不再为每一行复制一条完整路径（原
    /// `chain.clone()` 在深层树上是 O(depth²) 的空间与复制成本）。
    parent: Option<usize>,
    has_children: bool,
    arrival: Option<usize>,
}

/// 一行在载荷里的**结构形状**：置顶标记 / 呈现深度 / 呈现父行。重推前后任一
/// 项变化就说明这行被搬动过（置顶浮顶、取消置顶回树、父行搬走导致子行升根）。
/// 视口锚点用避开这些行 —— 跟着被搬的行走会把窗口连同它钉在屏幕首行。
#[derive(Debug, Clone, PartialEq, Eq)]
struct RowShape {
    pinned: bool,
    depth: u32,
    tree_parent_id: Option<String>,
}

impl RowShape {
    fn of(row: &ResumeSessionRow) -> Self {
        Self {
            pinned: row.pinned,
            depth: row.depth,
            tree_parent_id: row.tree_parent_id.clone(),
        }
    }
}

/// 双击判定窗口：两次左键落在同一候选行且间隔不超过它，才当作「执行」。
/// 单击永远只选中 —— 鼠标不替用户做切换决定。量级与 rewind picker 的
/// `DOUBLE_CLICK_WINDOW`（500ms）一致，同一套鼠标手感。
const DOUBLE_CLICK_WINDOW: Duration = Duration::from_millis(500);

/// Unit 5A: how long the cursor must rest on one row before its read-only
/// pre-warm is announced. Short enough that a browsing pause covers the host's
/// cold decode, long enough that holding ↓ does not read every row it passes.
const HOVER_DWELL: Duration = Duration::from_millis(80);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RemainingSessions {
    Loading,
    Failed,
}

fn remaining_sessions(payload: &Value) -> Option<RemainingSessions> {
    match payload.get("remainingState").and_then(Value::as_str) {
        Some("loading") => Some(RemainingSessions::Loading),
        Some("failed") => Some(RemainingSessions::Failed),
        _ => None,
    }
}

#[derive(Debug, Clone, Default)]
enum SearchSelection {
    #[default]
    Automatic,
    Chosen(String),
    NeedsChoice,
}

impl SearchSelection {
    fn accepts(&self, id: &str) -> bool {
        match self {
            Self::Automatic => true,
            Self::Chosen(chosen) => chosen == id,
            Self::NeedsChoice => false,
        }
    }
}

/// `/resume` 浮层状态机。
///
/// 面板打开时优先处理键盘输入。目录提供候选行，全文结果只标注范围内的已知会话。
#[derive(Debug, Clone, Default)]
pub struct ResumePicker {
    remaining: Option<RemainingSessions>,
    /// On-demand lazy load: `resume-load-all` was already emitted for this
    /// open life while the remaining rows were loading. Reset on a `failed`
    /// frame and when the remaining load completes (`remaining` becomes
    /// `None`), so a retry or re-entry can request again; a new life starts
    /// from a fresh picker (`false`).
    remaining_requested: bool,
    waiting_selection: Option<String>,
    search_selection: SearchSelection,
    search_anchor: Option<String>,
    search_incomplete: bool,
    project_incomplete: bool,
    worktree_incomplete: bool,
    progress: SearchProgress,
    more_focused: bool,
    query_revision: u32,
    scope_revision: u32,
    result_frame_revision: u32,
    search_from_frame: u32,
    settled_search_frame: Option<u32>,
    /// 光标（可见行索引）。
    pub cursor: usize,
    /// 候选区窗口锚点（可见行索引）：首条绘制在候选区顶部的行。渲染层只在
    /// 光标会越出可见顶部/底部时移动它 —— 光标在窗口内上下移动时窗口不动；
    /// 换行/缩放/滤镜/重推只夹取锚点，不重建窗口位置。
    pub(crate) viewport_anchor: usize,
    /// 窗口是否跟随选中：键盘导航/筛选/查询为 true（选中永远可见）；滚轮
    /// 把它置 false —— 滚轮只滚视口、不改选中，选中因此可以停在屏外。此时
    /// 第一次 Enter 只把窗口滚回选中行（显露），再次 Enter 才执行。
    pub(crate) view_following: bool,
    /// 上一帧实际绘制的**可见行**窗口（下标区间，含首不含尾）：Enter 判断
    /// 选中是否在屏上用它。只在渲染层写入；未渲染时按「跟随中」处理。
    pub(crate) viewport_rows: Option<(usize, usize)>,
    /// 这次打开里上一次左键单击的候选行与时刻（双击判定的唯一状态）。
    last_click: Option<(String, Instant)>,
    /// 浏览态 `g` 已按一次、正在等第二个 `g`（`gg` 跳首）。查询输入态里 `g`
    /// 是文字，不进入本状态。
    /// Esc 关闭标记：true 表示本次按键后 picker 应被移除。
    pub closed: bool,
    pub notice: Option<String>,
    last_unversioned_notice: Option<(String, bool)>,
    /// 会话目录。空查询时按载荷序展示，正文命中按返回顺序追加。
    pub sessions: Vec<ResumeSessionRow>,
    /// 宿主时区偏移（JS `getTimezoneOffset()` 语义：UTC 之后的分钟数；
    /// UTC+8 → -480）。载荷缺省/畸形 → 0（UTC 回退）。行时间必须渲染宿主
    /// 墙上时间，不能直接渲染 UTC。
    pub tz_offset_minutes: i64,
    /// 位置滤镜（默认「当前项目」；不可用的档位按载荷可用性收敛）。
    pub location: ResumeLocation,
    /// 归档视图（默认未归档）。
    pub archive_view: ResumeArchiveView,
    /// 条件（默认「全部」；`未读`/`草稿` 单选）。
    pub condition: ResumeCondition,
    /// 归档二次确认态（`x` 进入）：待归档的会话 id。`None` = 未确认。
    pub archive_confirm: Option<String>,
    /// 载荷 `revision`（**动作/搜索**令牌：打开与用户动作重推时单调推进；
    /// 搜索请求与动作原样回传）。后台刷新不推进它 —— 否则运行中的键操作会被
    /// 自己的刷新判成 stale。缺失/畸形 → None。
    pub revision: Option<u32>,
    /// 载荷 `frameRevision`（**帧新鲜度**令牌：每次推送单调推进，后台刷新也
    /// 推进）。`apply_payload` 用它丢弃迟到的旧帧；缺省回退 `revision`（旧
    /// 生成端/测试载荷）。与 `revision` 分开，是为了让「后台刷新」既不打断
    /// 用户动作令牌，又仍能拒绝乱序到达的旧帧。
    pub frame_revision: Option<u32>,
    /// 载荷 `snapshotId`（本次打开寿命的 token；重推不变）。
    pub snapshot_id: Option<u32>,
    /// 搜索查询（模态本地；空 = 未搜索 = 全量行表）。共用 [`QueryEditor`]
    /// 持有文本与**字符**光标：中间插入、退格/Delete、左右/Home/End 与
    /// 单行安全粘贴都走同一份状态，渲染与匹配读的也是这一份。
    pub query: QueryEditor,
    /// 当前查询的命中、来源、位置与首次到达顺序。
    pub remote_hits: HashMap<String, SearchHit>,
    /// 当前远端结果集所属查询（None = 无有效结果集）。
    pub remote_query: Option<String>,
    /// 最近一帧结果的状态位（building / error；None = 不占行）。
    pub search_status: Option<ResumeSearchStatus>,
    /// 折叠集（模态本地；默认**空 = 全部展开**）。`←` 把光标行 id 加入、
    /// `→` 移除；同一次打开内重推按 id 保留（已消失的 id 剪掉），重开回空。
    pub collapsed: HashSet<String>,
    /// 载荷 `currentSessionId`（当前会话的 id）：给该行画 `▶`、把它排除出
    /// 「零键回车」的初始光标与 `r` 的「跳到最近」、给降根子行点名归属。
    pub current_session_id: Option<String>,
    /// 载荷 `projectScopeAvailable`：能否判定「当前项目」（Git common-dir 的
    /// 全部 worktree；非 Git 回退当前目录）。false → 该档位不出现。
    pub project_scope_available: bool,
    /// 载荷 `worktreeScopeAvailable`：能否判定「当前工作树」（worktree root
    /// 含子目录）。false → 该档位不出现。
    pub worktree_scope_available: bool,
    /// 载荷 `projectScopeReason`：项目档不可用的原因（文案由 Rust 出）。
    pub project_scope_reason: Option<ScopeReason>,
    /// 载荷 `worktreeScopeReason`：工作树档不可用的原因。
    pub worktree_scope_reason: Option<ScopeReason>,
    /// 详情视图目标（session id）；`None` = 列表视图。`v` 打开、Esc 返回。
    pub details: Option<String>,
    workspace_request: Option<String>,
    location_detail: Option<SessionLocation>,
    pub(crate) detail_scroll: usize,
    pub(crate) detail_last: usize,
    pub(crate) detail_page: usize,
    /// Unit 5A：本次打开的悬停预读状态。帧循环每帧调用 [`Self::poll_hover`]：
    /// 光标停在某行满 `HOVER_DWELL` 后取走一次该行 id（宿主只读打开日志），
    /// 光标移动/关闭时取到 `None`（取消宿主侧在飞预读）。
    hovered: Option<String>,
    hover_since: Option<Instant>,
    hover_emitted: Option<String>,
}

impl ResumePicker {
    /// 从 TS 的 `resume_picker` 控制事件 payload 解析。畸形载荷尽量降级：
    /// `sessions` 缺失/非数组按空处理；仅当载荷完全非对象时返回 `None`
    /// （不开浮层，不崩溃 —— 守卫失败时 TS 只发中性 hint，不会到这）。
    /// 初始光标按 光标合同首句选取（`select_initial_cursor`）。
    pub fn from_payload(payload: &Value) -> Option<Self> {
        let obj = payload.as_object()?;
        let mut picker = Self {
            remaining: remaining_sessions(payload),
            remaining_requested: false,
            waiting_selection: None,
            search_selection: SearchSelection::Automatic,
            search_anchor: None,
            search_incomplete: payload["searchIncomplete"] == true,
            project_incomplete: payload["projectScopeIncomplete"] == true,
            worktree_incomplete: payload["worktreeScopeIncomplete"] == true,
            progress: SearchProgress::default(),
            more_focused: false,
            query_revision: 0,
            scope_revision: 0,
            result_frame_revision: 0,
            search_from_frame: 0,
            settled_search_frame: None,
            cursor: 0,
            viewport_anchor: 0,
            view_following: true,
            viewport_rows: None,
            last_click: None,
            closed: false,
            notice: payload_str(payload, "notice").filter(|text| !text.is_empty()),
            last_unversioned_notice: None,
            sessions: parse_sessions(obj),
            tz_offset_minutes: parse_tz_offset(obj),
            location: ResumeLocation::CurrentProject,
            archive_view: ResumeArchiveView::Unarchived,
            condition: ResumeCondition::All,
            archive_confirm: None,
            revision: parse_revision(obj),
            frame_revision: parse_revision_of(obj, "frameRevision").or_else(|| parse_revision(obj)),
            snapshot_id: parse_revision_of(obj, "snapshotId"),
            query: QueryEditor::new(),
            remote_hits: HashMap::new(),
            remote_query: None,
            search_status: None,
            collapsed: HashSet::new(),
            current_session_id: obj
                .get("currentSessionId")
                .and_then(|v| v.as_str())
                .filter(|id| !id.is_empty())
                .map(String::from),
            project_scope_available: obj
                .get("projectScopeAvailable")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            worktree_scope_available: obj
                .get("worktreeScopeAvailable")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            project_scope_reason: ScopeReason::from_payload(
                obj.get("projectScopeReason").and_then(|v| v.as_str()),
            ),
            worktree_scope_reason: ScopeReason::from_payload(
                obj.get("worktreeScopeReason").and_then(|v| v.as_str()),
            ),
            details: None,
            workspace_request: None,
            location_detail: None,
            detail_scroll: 0,
            detail_last: 0,
            detail_page: 0,
            hovered: None,
            hover_since: None,
            hover_emitted: None,
        };
        picker.settle_location();
        picker.select_initial_cursor();
        Some(picker)
    }

    /// 载荷重推（面板已打开时）：替换行表 / revision / notice / 时区，
    /// **保留当前的查询、滤镜、搜索聚焦态与光标**（光标按新的可见行数夹取）。
    /// 片段：动作/搜索令牌推进时远端结果集作废（它们属于旧 revision）；同一
    /// revision 的后台刷新保留它（只按仍存在的 id 裁剪）。`notice` 只在载荷
    /// 显式携带 notice 时更新 —— 后台刷新不会让刚出现的动作反馈瞬间消失。
    ///
    /// TS 冻结会话目录的树序。Rust 保留本地命中顺序并稳定追加正文命中，
    /// 按会话 ID 找回光标和视口锚点。
    ///
    /// Accepted frames return whether the retained query needs a new search.
    pub fn apply_payload(&mut self, payload: &Value) -> Option<bool> {
        let Some(obj) = payload.as_object() else {
            return None;
        };
        if let Some(snapshot_id) = self.snapshot_id {
            if payload_snapshot_id(payload) != Some(snapshot_id) {
                return None;
            }
        }
        let incoming_revision = parse_revision(obj);
        let incoming_frame = parse_revision_of(obj, "frameRevision").or(incoming_revision);
        if self
            .frame_revision
            .is_some_and(|current| incoming_frame.is_none_or(|incoming| incoming <= current))
        {
            return None;
        }
        if self
            .revision
            .is_some_and(|current| incoming_revision.is_none_or(|incoming| incoming < current))
        {
            return None;
        }
        let revision_advanced = incoming_revision
            .is_some_and(|incoming| self.revision.is_some_and(|current| incoming > current));
        // 用户动作（归档、恢复、置顶）后的重推**按 session id 回定位光标**，
        // 找不到才走既有 clamp：跨帧要带过去的是「选中的是谁」而不是「第几行」。
        // 目标行真的消失（被归档、被别的窗口删掉）时，从旧可见序的光标两侧
        // 由近及远找第一条仍存在的行 —— 不把光标甩到无关的首/尾行。
        let selected_id = self.selected_session_id();
        let previous_visible: Vec<String> = self
            .visible_rows()
            .map(|row| row.session_id.clone())
            .collect();
        let previous_cursor = self.cursor;
        // 视口锚点按 id 带走；上一帧的行也要留着 —— 重推后要按 id 找回窗口位置，
        // 同时认出哪些行被**搬动**过（见 `keep_view`），不能只记下标。
        let previous_anchor = self.viewport_anchor;
        let anchor_id = self.anchor_session_id();
        // TS 保持目录的树序，刷新目录时保留本次查询的命中顺序。
        let searching = !self.query.text().trim().is_empty();
        let previous_scope = searching.then(|| self.search_ids());
        self.remember_search_target();
        let previous_rows = std::mem::replace(&mut self.sessions, parse_sessions(obj));
        if obj.contains_key("notice") {
            self.notice = payload_str(payload, "notice").filter(|text| !text.is_empty());
        }
        let remaining = remaining_sessions(payload);
        let loaded = self.remaining.is_some() && remaining.is_none();
        let was_incomplete = self.scope_incomplete();
        self.search_incomplete = payload["searchIncomplete"] == true;
        self.project_incomplete = payload["projectScopeIncomplete"] == true;
        self.worktree_incomplete = payload["worktreeScopeIncomplete"] == true;
        let remaining_changed = self.location == ResumeLocation::All && self.remaining != remaining;
        self.remaining = remaining;
        // A completed or failed remaining state releases the one-shot request:
        // completion needs no repeat, a failure may be retried on re-entry.
        if remaining.is_none() || remaining == Some(RemainingSessions::Failed) {
            self.remaining_requested = false;
        }
        self.tz_offset_minutes = parse_tz_offset(obj);
        self.revision = incoming_revision;
        self.frame_revision = incoming_frame;
        // Same-life refreshes retain the token; Timeline opens a new local state
        // for a newer life instead of applying it as a refresh.
        let previous_snapshot = self.snapshot_id;
        self.snapshot_id = parse_revision_of(obj, "snapshotId");
        if previous_snapshot != self.snapshot_id {
            self.remaining_requested = false;
        }
        self.current_session_id = obj
            .get("currentSessionId")
            .and_then(|v| v.as_str())
            .filter(|id| !id.is_empty())
            .map(String::from);
        self.project_scope_available = obj
            .get("projectScopeAvailable")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        self.worktree_scope_available = obj
            .get("worktreeScopeAvailable")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        self.project_scope_reason =
            ScopeReason::from_payload(obj.get("projectScopeReason").and_then(|v| v.as_str()));
        self.worktree_scope_reason =
            ScopeReason::from_payload(obj.get("worktreeScopeReason").and_then(|v| v.as_str()));
        let alive: HashSet<&str> = self
            .sessions
            .iter()
            .map(|row| row.session_id.as_str())
            .collect();
        self.collapsed.retain(|id| alive.contains(id.as_str()));
        if self
            .details
            .as_deref()
            .is_some_and(|id| !self.visible_rows().any(|row| row.session_id == id))
        {
            self.details = None;
        }
        if payload_str(payload, "notice").is_some()
            || self.archive_confirm.as_deref().is_some_and(|id| {
                !self.visible_rows().any(|row| {
                    row.session_id == id
                        && row.draft == Some(false)
                        && !row.archived
                        && !self.is_current_row(row)
                })
            })
        {
            self.archive_confirm = None;
        }
        if revision_advanced {
            // 动作/搜索令牌变了：旧远端结果属于旧 revision，作废；同一
            // revision 的后台刷新保留它们（片段仍按 id 注解现有行）。
            self.clear_remote();
        } else {
            let alive: HashSet<&str> = self
                .sessions
                .iter()
                .map(|row| row.session_id.as_str())
                .collect();
            self.remote_hits.retain(|id, _| alive.contains(id.as_str()));
        }
        self.clamp_cursor();
        let selected_id =
            selected_id.or_else(|| loaded.then(|| self.waiting_selection.take()).flatten());
        let repeat_search = previous_scope.is_some_and(|ids| {
            revision_advanced
                || loaded
                || remaining_changed
                || was_incomplete != self.scope_incomplete()
                || ids != self.search_ids()
        });
        if repeat_search {
            if self.search_anchor.is_none() {
                self.search_anchor = anchor_id.clone();
            }
            self.scope_revision += 1;
            self.start_search();
        }
        if self.restore_search_choice().is_none()
            && let Some(id) = selected_id
        {
            self.restore_selection(&id, &previous_visible, previous_cursor);
        }
        self.keep_view(
            &previous_rows,
            &previous_visible,
            anchor_id.as_deref(),
            previous_anchor,
        );
        Some(repeat_search)
    }

    pub(crate) fn take_host_notice(&mut self, payload: &Value) -> Option<(String, bool)> {
        payload.get("notice")?;
        let notice = self.notice.take().map(|text| {
            let success = payload.get("noticeOutcome").and_then(Value::as_str) == Some("success");
            (text, success)
        });
        if self.frame_revision.is_none() {
            // A frame without an id cannot distinguish repeated deliveries of the same notice.
            if notice == self.last_unversioned_notice {
                return None;
            }
            self.last_unversioned_notice.clone_from(&notice);
        }
        notice
    }

    /// 位置维度可用档位（顺序 = 面板展示序 = `p`/`c` 循环序）：当前项目（载荷
    /// 能判定时）→ 当前工作树（载荷能判定时）→ 全部（恒可用）。不可用档位
    /// 不出现，由页头一行说明原因 —— 不给点了没反应的入口。
    fn location_options(&self) -> Vec<ResumeLocation> {
        let mut options = Vec::new();
        if self.project_scope_available {
            options.push(ResumeLocation::CurrentProject);
        }
        if self.worktree_scope_available {
            options.push(ResumeLocation::CurrentWorktree);
        }
        options.push(ResumeLocation::All);
        options
    }

    /// 当前选中的位置回落到可用档位（默认优先「当前项目」，再「当前工作树」，
    /// 最后「全部」）。
    fn settle_location(&mut self) {
        let options = self.location_options();
        if !options.contains(&self.location) {
            self.location = *options.first().unwrap_or(&ResumeLocation::All);
        }
    }

    /// Each response replaces the hits for exactly one request, in stream order.
    pub fn apply_search_results(&mut self, payload: &Value) -> bool {
        let Some(obj) = payload.as_object() else {
            return false;
        };
        let Some(query) = obj.get("query").and_then(|v| v.as_str()) else {
            return false;
        };
        if query.trim() != self.query.text().trim() {
            return false;
        }
        let Some(frame) = parse_revision_of(obj, "resultFrameRevision") else {
            return false;
        };
        let token = |key: &str| obj.get(key).and_then(Value::as_u64);
        if parse_revision(obj) != self.revision
            || parse_revision_of(obj, "snapshotId") != self.snapshot_id
            || token("queryRevision") != Some(u64::from(self.query_revision))
            || token("scopeRevision") != Some(u64::from(self.scope_revision))
            || token("sourceFrameRevision") != Some(u64::from(self.search_from_frame))
        {
            return false;
        }
        if payload["followUpExpired"] == true {
            if frame == 0
                || frame != self.result_frame_revision
                || self.search_status != Some(ResumeSearchStatus::Building)
            {
                return false;
            }
            self.more_focused = false;
            self.search_status = Some(ResumeSearchStatus::Error(
                tr(k::RESUME_SEARCH_EXPIRED).into(),
            ));
            return true;
        }
        if frame <= self.result_frame_revision {
            return false;
        }
        self.result_frame_revision = frame;
        let selected = self.selected_session_id();
        self.remember_search_target();
        // A body-only anchor can disappear between batches of a repeated query.
        let anchor_id = self
            .search_anchor
            .take()
            .or_else(|| self.anchor_session_id());
        self.remote_hits.clear();
        self.remote_query = Some(self.query.text().to_string());
        if let Some(items) = obj.get("items").and_then(|v| v.as_array()) {
            let allowed: HashSet<String> = self.search_ids().into_iter().collect();
            for item in items {
                let Some(id) = item["sessionId"].as_str() else {
                    continue;
                };
                if !allowed.contains(id) || self.remote_hits.contains_key(id) {
                    continue;
                }
                let hit = SearchHit::from_item(item, self.remote_hits.len());
                self.remote_hits.insert(id.to_owned(), hit);
            }
        }
        self.progress = SearchProgress::from_payload(payload);
        if payload["building"] != true && !self.more_available() {
            self.more_focused = false;
        }
        self.search_status = if obj
            .get("building")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
        {
            Some(ResumeSearchStatus::Building)
        } else {
            obj.get("error")
                .and_then(|v| v.as_str())
                .filter(|text| !text.is_empty())
                .map(|text| ResumeSearchStatus::Error(text.to_string()))
                .or_else(|| {
                    (self.search_flat() && !self.progress.complete && !self.pending_scope())
                        .then(|| ResumeSearchStatus::Error(tr(k::RESUME_UNKNOWN_COVERAGE).into()))
                })
        };
        self.clamp_cursor();
        self.settled_search_frame =
            (self.search_status.is_none() && !self.pending_scope() && !self.progress.has_more)
                .then_some(self.search_from_frame);
        let kept = self
            .restore_search_choice()
            .unwrap_or_else(|| selected.is_some_and(|id| self.restore_cursor_by_id(&id)));
        if !kept {
            self.cursor = 0;
            self.viewport_anchor = 0;
        }
        if let Some(id) = anchor_id {
            let index = self.visible_rows().position(|row| row.session_id == id);
            if let Some(index) = index {
                self.viewport_anchor = index;
            } else if self.settled_search_frame.is_none() {
                self.search_anchor = Some(id);
            }
        }
        true
    }

    fn anchor_session_id(&self) -> Option<String> {
        self.visible_rows()
            .nth(self.viewport_anchor)
            .map(|row| row.session_id.clone())
    }

    fn search_ids(&self) -> Vec<String> {
        self.sessions
            .iter()
            .filter(|row| self.filters_pass(row))
            .map(|row| row.session_id.clone())
            .collect()
    }

    fn scope_incomplete(&self) -> bool {
        self.search_incomplete
            || match self.location {
                ResumeLocation::CurrentProject => {
                    self.project_incomplete || !self.project_scope_available
                }
                ResumeLocation::CurrentWorktree => {
                    self.worktree_incomplete || !self.worktree_scope_available
                }
                ResumeLocation::All => self.remaining.is_some(),
            }
    }

    fn pending_scope(&self) -> bool {
        self.progress.scope_incomplete || self.scope_incomplete()
    }

    fn start_search(&mut self) {
        self.more_focused = false;
        self.progress = SearchProgress::default();
        self.search_from_frame = self.frame_revision.unwrap_or_default();
        self.result_frame_revision = 0;
        self.settled_search_frame = None;
        self.search_status =
            (!self.query.text().trim().is_empty()).then_some(ResumeSearchStatus::Building);
    }

    pub fn search_request(&self) -> TuiAction {
        let mut action = self.with_tokens(TuiAction::resume_search(
            self.query.text().to_string(),
            self.revision,
        ));
        action.search_scope = Some(ResumeSearchScope {
            query_revision: self.query_revision,
            scope_revision: self.scope_revision,
            source_frame_revision: self.search_from_frame,
            include_session_ids: self.search_ids(),
            waiting_for_scope: self.location == ResumeLocation::All && self.remaining.is_some(),
            scope_incomplete: self.scope_incomplete(),
            follow_up: None,
            result_frame_revision: None,
        });
        action
    }

    fn with_tokens(&self, mut action: TuiAction) -> TuiAction {
        action.snapshot_id = self.snapshot_id;
        action.revision = self.revision;
        action
    }

    /// The deferred full-corpus load request for this open's tokens (the
    /// frame-loop outbox builds it when a control-open already sits on `全部`).
    pub(crate) fn remaining_request(&self) -> TuiAction {
        self.with_tokens(TuiAction::resume_load_all())
    }

    /// On-demand lazy `全部`/`已归档`: emit `resume-load-all` once per attempt
    /// while the remaining rows are loading (or a failed load may be retried),
    /// and only while the picker sits on the unfiltered location. Staying on
    /// `当前项目`/`当前工作树` (or typing a search there) never forces the load.
    /// A `failed` frame or completion releases the one-shot, so re-entering an
    /// unfiltered location retries a failed load; a new `failed` frame during a
    /// retry releases it again.
    pub(crate) fn maybe_request_remaining(&mut self) -> Option<TuiAction> {
        if self.wants_remaining_load() {
            self.remaining_requested = true;
            return Some(self.remaining_request());
        }
        None
    }

    /// Whether this picker would request the deferred full-corpus load right
    /// now: the remaining rows are loading or a failed load may be retried, and
    /// the picker sits on the unfiltered location. Pure check — only
    /// [`Self::maybe_request_remaining`] consumes the one-shot flag, so a
    /// control-open can park the frame-loop request without burning it.
    pub(crate) fn wants_remaining_load(&self) -> bool {
        matches!(
            self.remaining,
            Some(RemainingSessions::Loading) | Some(RemainingSessions::Failed)
        ) && !self.remaining_requested
            && self.location == ResumeLocation::All
    }


    /// 行是否通过**位置 / 归档 / 条件**三组滤镜（可任意组合）。搜索是叠加在
    /// 这层之上的另一层（见 `tree_slots`）：滤镜是列表级事实，搜索只在滤镜
    /// 结果里找。
    fn filters_pass(&self, row: &ResumeSessionRow) -> bool {
        self.scope_contains(row)
            && match self.condition {
                ResumeCondition::All => true,
                // 折叠子树里的未读活动也使父行命中。
                ResumeCondition::Unread => row.unread || row.unread_descendant_count > 0,
                ResumeCondition::Draft => row.draft == Some(true),
            }
    }

    fn scope_contains(&self, row: &ResumeSessionRow) -> bool {
        let location_ok = match self.location {
            // 归属由 TS 判定；未知（缺字段/无法判定）不算通过 —— 不伪造归属。
            ResumeLocation::CurrentProject => row.in_current_project == Some(true),
            ResumeLocation::CurrentWorktree => row.in_current_worktree == Some(true),
            ResumeLocation::All => self.remaining.is_none(),
        };
        let archive_ok = match self.archive_view {
            ResumeArchiveView::Unarchived => !row.archived,
            ResumeArchiveView::Archived => row.archived,
        };
        let draft_ok = self.condition == ResumeCondition::Draft
            || row.draft != Some(true)
            || self.is_current_row(row);
        location_ok && archive_ok && draft_ok
    }

    /// 任一滤镜变化后的统一收尾：清二次确认态，然后按**用户主动变更**的规则
    /// 处理选择—— 原选中会话仍然可见就留在它上面；否则选结果第一条并
    /// 从头显示（换档后停在半屏处读起来像列表坏了）。「就近一行」是行被被动
    /// 隐藏时的规则（归档、丢失），不适用于用户自己换的档位。
    fn refilter(&mut self, change: impl FnOnce(&mut Self)) {
        let selected = self.selected_session_id();
        self.archive_confirm = None;
        self.last_click = None;
        if self.search_flat() && self.search_anchor.is_none() {
            self.search_anchor = self.anchor_session_id();
        }
        change(self);
        self.scope_revision += 1;
        self.clear_remote();
        self.start_search();
        self.clamp_cursor();
        let kept = if let Some(id) = selected {
            let kept = self.restore_cursor_by_id(&id);
            if !kept
                && !(self.location == ResumeLocation::All && self.remaining.is_some())
                && !self
                    .sessions
                    .iter()
                    .any(|row| row.session_id == id && self.filters_pass(row))
            {
                self.search_selection = SearchSelection::Automatic;
            }
            kept
        } else {
            self.restore_search_choice().unwrap_or(false)
        };
        if !kept {
            self.cursor = 0;
            self.viewport_anchor = 0;
        }
        self.view_following = true;
    }

    /// 该行是不是当前会话（`▶`、回车/归档本地拒绝、初始光标都读它）。
    fn is_current_row(&self, row: &ResumeSessionRow) -> bool {
        self.current_session_id.as_deref() == Some(row.session_id.as_str())
    }

    /// 光标是否停在当前会话行（Enter 的「只关闭」判据、`x` 的本地拒绝判据）。
    fn cursor_on_current_row(&self) -> bool {
        self.selected_row()
            .is_some_and(|row| self.is_current_row(row))
    }

    /// 打开那一刻（`from_payload`）的初始光标（用户批准改定，
    /// 审查后收紧）：只认**当前会话**行（载荷 `currentSessionId`，包含它就是
    /// 草稿的情形）；它被筛选隐掉或不在载荷里时**严格落第一条可见行** —— 不
    /// 额外优先别的草稿行，选取只改光标、不动行序。重推走 `apply_payload` 的
    /// 按 session id 回定位，不再回到本函数。
    fn select_initial_cursor(&mut self) {
        let initial = self
            .visible_rows()
            .position(|row| self.is_current_row(row))
            .unwrap_or(0);
        self.cursor = initial;
        self.viewport_anchor = 0;
        self.view_following = true;
    }

    /// 远端结果集是否包含该行（当前查询的结果才算数）。官方全文搜索是
    /// 词元/短语语义，命中行的片段未必字面包含查询串（词形、去重音），所以
    /// 「结果集里有这个 id」必须独立成为一条可见判据，不能只看片段文本。
    fn row_hit(&self, row: &ResumeSessionRow) -> Option<&SearchHit> {
        let hit = self.remote_hits.get(&row.session_id)?;
        (self.remote_query.as_deref()?.trim() == self.query.text().trim()).then_some(hit)
    }

    fn local_match(row: &ResumeSessionRow, query: &str) -> bool {
        query.is_empty()
            || row
                .title
                .as_deref()
                .is_some_and(|title| title.to_lowercase().contains(query))
            || row.session_id.to_lowercase().contains(query)
    }

    /// 搜索非空 → 整体退回平铺：不缩进、不折叠、不隐藏任何匹配行；清空查询
    /// 恢复树态与折叠集。
    fn search_flat(&self) -> bool {
        !self.query.text().trim().is_empty()
    }

    /// 按载荷序逐行算呈现位（渲染、光标与可见性共用的单一事实源）。
    ///
    /// 三类状态：①行被滤镜/搜索排除 = `FilteredOut`（**它的子行不跟着消失**，
    /// 而是降根显示并保留父信息 —— 用户要求「筛选导致父行缺失时子行不悬空」）；
    /// ②行通过但祖先被折叠 = `HiddenByCollapse`（可折叠树的正常语义，不额外
    /// 显示）；③`Shown`，有效深度 = 可见祖先数 + 1。没有合法**先行**父行
    /// （父缺失 / 父后置 / 孤儿）的行防御性按根渲染，绝不悬空缩进。置顶段行
    /// 平铺；搜索非空时全部平铺。
    fn tree_slots(&self) -> Vec<TreeSlot> {
        let mut slots: Vec<TreeSlot> = Vec::with_capacity(self.sessions.len());
        let mut index_of: HashMap<&str, usize> = HashMap::with_capacity(self.sessions.len());
        let query = self.query.text().trim().to_lowercase();
        let flat = !query.is_empty();
        for (i, row) in self.sessions.iter().enumerate() {
            let in_scope = self.filters_pass(row);
            let local = in_scope && Self::local_match(row, &query);
            let arrival = if in_scope && !local {
                self.row_hit(row).map(|hit| hit.order)
            } else {
                None
            };
            let passes = local || arrival.is_some();
            let parent = row
                .tree_parent_id
                .as_deref()
                .filter(|_| passes && !flat && !row.pinned && row.depth > 0)
                .and_then(|id| index_of.get(id).copied())
                .filter(|&p| slots[p].state != SlotState::FilteredOut);
            let mut slot = TreeSlot {
                state: if passes {
                    SlotState::Shown
                } else {
                    SlotState::FilteredOut
                },
                depth: 0,
                parent,
                has_children: false,
                arrival,
            };
            if let Some(p) = parent {
                slots[p].has_children = true;
                slot.depth = slots[p].depth + 1;
                if slots[p].state == SlotState::HiddenByCollapse
                    || self.collapsed.contains(&self.sessions[p].session_id)
                {
                    slot.state = SlotState::HiddenByCollapse;
                }
            }
            slots.push(slot);
            index_of.insert(row.session_id.as_str(), i);
        }
        slots
    }

    pub fn row_snippet<'a>(&'a self, row: &'a ResumeSessionRow) -> Option<&'a str> {
        if self.search_flat() {
            self.row_hit(row).map(|hit| hit.snippet.as_str())
        } else {
            row.snippet.as_deref()
        }
    }

    /// 该行是否真的渲染一条片段行（空白片段不占行 —— 渲染与光标几何共用
    /// 这一判据，否则视口会凭空漂移一行）。远端命中即使没有片段文本也仍然算
    /// 命中（见 `row_hit`），只是不占行。
    fn row_shows_snippet(&self, row: &ResumeSessionRow) -> bool {
        self.row_snippet(row)
            .is_some_and(|snippet| !snippet.trim().is_empty())
    }

    // Local title and ID hits are already on screen. Append body-only hits
    // in the order in which the provider first returned them.
    fn visible_order(slots: &[TreeSlot]) -> Vec<usize> {
        let mut order = Vec::new();
        let mut appended = Vec::new();
        for (idx, slot) in slots.iter().enumerate() {
            if slot.state != SlotState::Shown {
                continue;
            }
            if let Some(rank) = slot.arrival {
                if appended.len() <= rank {
                    appended.resize(rank + 1, None);
                }
                appended[rank] = Some(idx);
            } else {
                order.push(idx);
            }
        }
        order.extend(appended.into_iter().flatten());
        order
    }

    pub fn visible_rows(&self) -> impl Iterator<Item = &ResumeSessionRow> {
        Self::visible_order(&self.tree_slots())
            .into_iter()
            .map(|idx| &self.sessions[idx])
    }

    /// 可见行数（滤镜后的行表；`row_count()` 与渲染共用的单一事实源）。
    pub fn row_count(&self) -> usize {
        self.tree_slots()
            .iter()
            .filter(|slot| slot.state == SlotState::Shown)
            .count()
    }

    /// 光标行对应的选择（滤镜后第 `cursor` 行）。空可见列表 → `None`。
    pub fn selected_session_id(&self) -> Option<String> {
        self.selected_row().map(|row| row.session_id.clone())
    }

    /// 光标行的完整行（底栏按它写 `r` 的实际含义等上下文提示）。
    fn selected_row(&self) -> Option<&ResumeSessionRow> {
        if self.more_focused {
            return None;
        }
        self.visible_rows()
            .nth(self.cursor)
            .filter(|row| self.search_selection.accepts(&row.session_id))
    }

    fn remember_search_target(&mut self) {
        if self.search_flat()
            && matches!(self.search_selection, SearchSelection::Automatic)
            && let Some(id) = self.selected_session_id()
        {
            self.search_selection = SearchSelection::Chosen(id);
        }
    }

    fn choose_row(&mut self, index: usize) {
        self.more_focused = false;
        self.search_anchor = None;
        self.cursor = index;
        if self.search_flat() {
            let chosen = self
                .visible_rows()
                .nth(index)
                .map(|row| row.session_id.clone());
            if let Some(id) = chosen {
                self.search_selection = SearchSelection::Chosen(id);
            }
        }
    }

    // Both session updates and search replies reconcile the same user choice.
    // Only settled results can retire it. Building frames can hide body matches.
    fn restore_search_choice(&mut self) -> Option<bool> {
        let id = match &self.search_selection {
            SearchSelection::Automatic => return None,
            SearchSelection::NeedsChoice => return Some(false),
            SearchSelection::Chosen(id) => id,
        };
        let index = self.visible_rows().position(|row| &row.session_id == id);
        if let Some(index) = index {
            self.cursor = index;
        } else {
            self.archive_confirm = None;
            self.last_click = None;
            let retired = self
                .settled_search_frame
                .is_some_and(|frame| frame >= self.search_from_frame)
                || !self
                    .sessions
                    .iter()
                    .any(|row| &row.session_id == id && self.filters_pass(row));
            if retired && !self.pending_scope() {
                self.search_selection = SearchSelection::NeedsChoice;
            }
        }
        Some(index.is_some())
    }

    /// 滤镜切换/查询变化后把光标夹回可见行；空可见列表保持 0（不 panic）。
    fn clamp_cursor(&mut self) {
        let rows = self.row_count();
        self.cursor = if rows == 0 {
            0
        } else {
            self.cursor.min(rows - 1)
        };
    }

    /// Unit 5A：光标悬停的唯一节拍点。光标停在同一行满 [`HOVER_DWELL`] 后
    /// 返回该行 id 恰好一次；光标移动/行表变化先复位计时并返回
    /// `Some(None)`（= 取消宿主侧在飞的预读）。`None` = 本帧无需通知。
    ///
    /// 节拍放在帧循环而不是按键处理里：初始光标、重推回定位与鼠标点击都只
    /// 改 `cursor`，「停住」这个事实因此只有一个判定处。
    pub(crate) fn poll_hover(&mut self, now: Instant) -> Option<Option<String>> {
        if !self.can_switch_scope() {
            return self.clear_hover();
        }
        let selected = self.selected_session_id();
        if selected != self.hovered {
            let was_tracking = self.hovered.is_some();
            self.hovered.clone_from(&selected);
            self.hover_since = Some(now);
            self.hover_emitted = None;
            return was_tracking.then_some(None);
        }
        let Some(id) = selected else {
            return None;
        };
        if self.hover_emitted.as_deref() == Some(id.as_str()) {
            return None;
        }
        if self
            .hover_since
            .is_some_and(|since| now.saturating_duration_since(since) >= HOVER_DWELL)
        {
            self.hover_emitted = Some(id.clone());
            return Some(Some(id));
        }
        None
    }

    /// 复位悬停追踪，并让宿主取消在飞预读（关闭/离开列表）。
    fn clear_hover(&mut self) -> Option<Option<String>> {
        let tracking = self.hovered.take().is_some();
        self.hover_since = None;
        self.hover_emitted = None;
        tracking.then_some(None)
    }

    /// 重推后按 session id 把光标放回原选中的行；找不到（该行被滤镜藏掉、
    /// 折叠隐藏、或已不在载荷里）就保留 `clamp_cursor()` 的结果并返回 false。
    /// 只在**可见行**里找——把光标拽到一行看不见的 id 上等于让后续按键失去
    /// 可见落点。
    fn restore_cursor_by_id(&mut self, id: &str) -> bool {
        let index = self.visible_rows().position(|row| row.session_id == id);
        if let Some(index) = index {
            self.cursor = index;
        }
        index.is_some()
    }

    /// 重推后的窗口位置：锚点按 session id 保持，但**避开
    /// 被搬动的行**。用户报的现象正是反例：Ctrl+T 取消置顶时目标行回到树里，
    /// 若锚点恰是它，窗口就跟着它把「选中项」摆成可见列表第一条 —— 看起来像
    /// 页面莫名滚动。优先级：
    /// 1. 面板本来就在顶部（anchor 0）→ 仍在顶部：新出现的置顶行必须看得见；
    /// 2. 上一窗口里自顶向下第一条**仍在且结构没变**的行 → 锚在它上面（保留
    ///    未移动的附近可见会话）；
    /// 3. 原锚点 id 仍在（即便被搬动）→ 锚在它上面；
    /// 4. 最后才按原下标夹取。
    /// 选中项的可见性不在这里管：渲染侧 `settle_picker_window` 会以最小滚动补齐。
    fn keep_view(
        &mut self,
        previous_rows: &[ResumeSessionRow],
        previous_visible: &[String],
        previous_anchor_id: Option<&str>,
        previous_anchor: usize,
    ) {
        let visible: Vec<String> = self
            .visible_rows()
            .map(|row| row.session_id.clone())
            .collect();
        if visible.is_empty() {
            return;
        }
        // 行集与行序都没变（轻量刷新、纯内容更新）：窗口原样，零成本零漂移。
        if previous_visible == visible {
            return;
        }
        let index_of: HashMap<&str, usize> = visible
            .iter()
            .enumerate()
            .map(|(at, id)| (id.as_str(), at))
            .collect();
        // 面板本来就在顶部：仍在顶部，让新出现的置顶行看得见。
        if previous_anchor == 0 {
            self.viewport_anchor = 0;
            return;
        }
        let before: HashMap<&str, RowShape> = previous_rows
            .iter()
            .map(|row| (row.session_id.as_str(), RowShape::of(row)))
            .collect();
        let after: HashMap<&str, RowShape> = self
            .sessions
            .iter()
            .map(|row| (row.session_id.as_str(), RowShape::of(row)))
            .collect();
        for id in previous_visible.iter().skip(previous_anchor) {
            let Some(&at) = index_of.get(id.as_str()) else {
                continue;
            };
            if before.get(id.as_str()) == after.get(id.as_str()) {
                self.viewport_anchor = at;
                return;
            }
        }
        if let Some(id) = previous_anchor_id
            && let Some(&at) = index_of.get(id)
        {
            self.viewport_anchor = at;
            return;
        }
        self.viewport_anchor = previous_anchor.min(visible.len() - 1);
    }

    /// 重推后的选择恢复：目标仍在 → 按 id 回定位；**目标行真的消失**（被
    /// 归档、缩进变化或被别的窗口删掉）→ 从旧可见序里光标两侧由近及远找
    /// 第一条仍可见的行（先看下一行，与列表阅读方向一致），全部不在才回落到
    /// 数值 clamp。这样「操作后可见」不依赖行号，也不会把光标甩到无关行。
    fn restore_selection(&mut self, id: &str, previous_visible: &[String], previous_cursor: usize) {
        let found = self.visible_rows().position(|row| row.session_id == id);
        if let Some(index) = found {
            self.cursor = index;
            return;
        }
        let fallback = {
            let visible: HashSet<&str> = self
                .visible_rows()
                .map(|row| row.session_id.as_str())
                .collect();
            if visible.is_empty() {
                None
            } else {
                let anchor = previous_cursor.min(previous_visible.len().saturating_sub(1));
                let mut found = None;
                'search: for distance in 1..=previous_visible.len() {
                    for candidate in [anchor.checked_add(distance), anchor.checked_sub(distance)]
                        .into_iter()
                        .flatten()
                    {
                        let Some(candidate_id) = previous_visible.get(candidate) else {
                            continue;
                        };
                        if visible.contains(candidate_id.as_str()) {
                            found = self
                                .visible_rows()
                                .position(|row| &row.session_id == candidate_id);
                            break 'search;
                        }
                    }
                }
                found
            }
        };
        if let Some(index) = fallback {
            self.cursor = index;
        }
    }

    fn set_cursor_collapsed(&mut self, collapsed: bool) {
        let slots = self.tree_slots();
        let Some((row, _)) = self
            .sessions
            .iter()
            .zip(&slots)
            .filter(|(_, slot)| slot.state == SlotState::Shown)
            .nth(self.cursor)
            .filter(|(_, slot)| slot.has_children)
        else {
            return;
        };
        if collapsed {
            self.collapsed.insert(row.session_id.clone());
        } else {
            self.collapsed.remove(&row.session_id);
        }
    }


    /// Transfer the exact key window that arrived before the picker control.
    /// Applying the normal search editor one event at a time preserves
    /// Backspace and modifier-bearing editing semantics; the caller emits at
    /// most one search action after the control batch is applied.
    ///
    /// 这段窗口只交付**查询编辑**：`Enter` 在此期间（用户交叠按下的那次
    /// 回车）只把键盘交回列表，绝不在面板刚出现时执行某一行；上下键同理不
    /// 抢列表导航（结果集合此刻才刚就位）。
    pub fn ingest_buffered_keys(&mut self, keys: &[KeyEvent]) -> bool {
        if keys.is_empty() {
            return false;
        }
        let before = self.query.text().to_string();
        for key in keys {
            match key.code {
                KeyCode::Char(_)
                | KeyCode::Backspace
                | KeyCode::Delete
                | KeyCode::Left
                | KeyCode::Right
                | KeyCode::Home
                | KeyCode::End
                    if !has_command_modifier(key) =>
                {
                    let _ = self.handle_key(key);
                }
                _ => {}
            }
        }
        self.query.text() != before
    }

    /// 查询变化 = 上一份远端结果集作废（片段/状态行都是为旧查询折的）。
    fn clear_remote(&mut self) {
        self.remote_hits.clear();
        self.remote_query = None;
        self.settled_search_frame = None;
        self.search_status = None;
    }

    /// 改查询的**唯一入口**。先按**修改前的可见列表**捕获真实选中 session
    /// id，再改动查询文本 —— 顺序反了会取到「旧下标在新过滤结果里对应的另一
    /// 行」：例 a/b/c 高亮 b，输入后 a 被滤掉，`cursor` 仍是 1，但那已是 c。
    /// 返回 `None` = 查询没有实际变化（光标已在端点的退格/Delete 等）。
    fn edit_query(&mut self, edit: impl FnOnce(&mut QueryEditor) -> bool) -> Option<TuiAction> {
        let selected_id = self.selected_session_id();
        if !edit(&mut self.query) {
            return None;
        }
        self.after_query_edit(selected_id)
    }

    /// 查询已经改完（键入/退格/Delete/粘贴/清空）后的统一收尾，并 emit
    /// `resume-search`。每次变化都发 —— 宿主 abort 上一趟并丢弃过期结果，所以
    /// 逐字符实时搜索是安全的；先清远端结果，本地过滤立刻生效（结果到达前不
    /// 显示别的查询的片段）。
    ///
    /// 用户主动改查询：原选中**仍可见**就按它捕获的 session id 跟随到
    /// 新位置；不可见才选结果第一条并从头显示。查询变化同时让窗口重新跟随选中。
    fn after_query_edit(&mut self, selected_id: Option<String>) -> Option<TuiAction> {
        self.search_selection = SearchSelection::Automatic;
        self.waiting_selection = None;
        self.last_click = None;
        self.query_revision += 1;
        self.search_anchor = None;
        self.clear_remote();
        self.start_search();
        self.clamp_cursor();
        let kept = selected_id
            .as_deref()
            .is_some_and(|id| self.restore_cursor_by_id(id));
        if !kept {
            self.cursor = 0;
            self.viewport_anchor = 0;
        }
        self.view_following = true;
        Some(self.search_request())
    }

    /// 清空查询（Esc 的「有词」一层）：清空后回到全量行表，原选中仍在则保留。
    fn clear_query(&mut self) -> Option<TuiAction> {
        if self.query.is_empty() {
            return None;
        }
        self.edit_query(|query| {
            query.clear();
            true
        })
    }


    /// 浏览态跳首/尾（`gg` / `G`）：只动选中，窗口由渲染侧最小滚动跟上。
    fn jump_to(&mut self, edge: ListEdge) {
        let rows = self.row_count();
        if rows == 0 {
            return;
        }
        self.choose_row(edge_selection(self.cursor, edge, rows, |_| true));
        self.view_following = true;
    }

    fn focus_more(&mut self) {
        self.remember_search_target();
        self.more_focused = true;
        self.last_click = None;
    }

    fn selection_visible(&self) -> bool {
        if self.view_following {
            return true;
        }
        self.viewport_rows
            .is_some_and(|(start, end)| self.cursor >= start && self.cursor < end)
    }

    /// Enter / 双击的**唯一执行点**。规则（用户批准）：
    /// - 空可见列表零动作；
    /// - 选中不在屏幕上（滚轮把窗口滚走）→ 第一次只把窗口滚回选中行（显露），
    ///   不执行；再次 Enter 才执行；
    /// - 当前会话行 → 只关闭面板（emit `resume-close`），不发 `resume-apply`
    ///   去重载同一会话；
    /// - 其余行 → `resume-apply` 切换并关闭。
    fn execute_selected(&mut self) -> Option<TuiAction> {
        if self.more_focused {
            return self.load_more();
        }
        if self.row_count() == 0 {
            return None;
        }
        if !self.selection_visible() {
            self.view_following = true;
            return None;
        }
        if self.cursor_on_current_row() {
            self.closed = true;
            return Some(TuiAction::resume_close(self.snapshot_id, self.revision));
        }
        let Some(id) = self.selected_session_id() else {
            return None;
        };
        let action = self.with_tokens(TuiAction::resume_apply(Some(id)));
        self.closed = true;
        Some(action)
    }


    fn active_scope(&self) -> usize {
        if self.archive_view == ResumeArchiveView::Archived {
            return 3;
        }
        match self.location {
            ResumeLocation::CurrentProject => 0,
            ResumeLocation::CurrentWorktree => 1,
            ResumeLocation::All => 2,
        }
    }

    pub(crate) fn scope_capsules(&self) -> Vec<(String, bool)> {
        [
            k::RESUME_LOCATION_PROJECT,
            k::RESUME_LOCATION_WORKTREE,
            k::RESUME_LOCATION_ALL,
            k::RESUME_ARCHIVE_ARCHIVED,
        ]
        .into_iter()
        .enumerate()
        .map(|(index, key)| (tr(key).to_owned(), self.active_scope() == index))
        .collect()
    }

    fn cycle_scope(&mut self, backwards: bool) -> Option<TuiAction> {
        self.select_scope((self.active_scope() + if backwards { 3 } else { 1 }) % 4)
    }

    pub(crate) fn select_scope(&mut self, index: usize) -> Option<TuiAction> {
        if !self.can_switch_scope() || index == self.active_scope() || index > 3 {
            return None;
        }
        if index >= 2 && self.remaining.is_some() && self.waiting_selection.is_none() {
            self.waiting_selection = self.selected_session_id();
        }
        self.refilter(|picker| {
            picker.archive_view = if index == 3 {
                ResumeArchiveView::Archived
            } else {
                ResumeArchiveView::Unarchived
            };
            picker.location = [
                ResumeLocation::CurrentProject,
                ResumeLocation::CurrentWorktree,
                ResumeLocation::All,
                ResumeLocation::All,
            ][index];
        });
        if index < 2
            && let Some(id) = self.waiting_selection.take()
        {
            self.restore_cursor_by_id(&id);
        }
        // Landing on `全部`/`已归档` with rows still loading starts the
        // deferred full-corpus load — exactly once per open life.
        self.maybe_request_remaining()
            .or_else(|| (!self.query.text().trim().is_empty()).then(|| self.search_request()))
    }

    pub(crate) fn can_open_help(&self) -> bool {
        self.archive_confirm.is_none() && (self.details.is_some() || self.query.is_empty())
    }

    pub(crate) fn can_switch_scope(&self) -> bool {
        self.archive_confirm.is_none() && self.details.is_none()
    }

    pub(crate) fn outside_close(&mut self) -> Option<TuiAction> {
        if self.archive_confirm.is_some() {
            return None;
        }
        self.closed = true;
        Some(TuiAction::resume_close(self.snapshot_id, self.revision))
    }

    pub fn handle_key(&mut self, key: &KeyEvent) -> Option<TuiAction> {
        let control = key.modifiers == KeyModifiers::CONTROL;
        let action = ListSheetController::handle_key(key, false);
        if self.archive_confirm.is_some() {
            if DocDialogController::handle_key(key, false) == DocDialogAction::Back {
                self.archive_confirm = None;
            } else if control
                && key.kind == KeyEventKind::Press
                && key.code == KeyCode::Char('x')
                && let Some(id) = self.archive_confirm.take()
            {
                return Some(self.with_tokens(TuiAction::resume_archive(id)));
            }
            return None;
        }
        if control && key.code == KeyCode::Char('y') {
            return self
                .details
                .clone()
                .or_else(|| self.selected_session_id())
                .map(|id| TuiAction::copy_scoped(id, "Session ID"));
        }
        if self.details.is_some() {
            let action = DocDialogController::handle_key(key, false);
            if action == DocDialogAction::Back || (control && key.code == KeyCode::Char('o')) {
                self.details = None;
                self.workspace_request = None;
                self.location_detail = None;
            } else if key.code == KeyCode::Char('w')
                && key.modifiers.is_empty()
                && key.kind == KeyEventKind::Press
            {
                return self.workspace_action("open");
            } else if action == DocDialogAction::Home {
                self.detail_scroll = 0;
            } else if action == DocDialogAction::End {
                self.detail_scroll = self.detail_last;
            } else if let Some(delta) = action.scroll_delta(self.detail_page) {
                self.detail_scroll = self
                    .detail_scroll
                    .saturating_add_signed(delta)
                    .min(self.detail_last);
            }
            return None;
        }
        if key.code == KeyCode::F(5) && self.search_flat() && key.kind == KeyEventKind::Press {
            self.remember_search_target();
            self.search_anchor = self.anchor_session_id();
            self.query_revision += 1;
            self.start_search();
            self.last_click = None;
            return Some(self.search_request());
        }
        if control {
            match key.code {
                KeyCode::Char('n') if key.kind == KeyEventKind::Press => return self.load_more(),
                KeyCode::Char('t') => return self.handle_toggle_pin(),
                KeyCode::Char('o') => {
                    self.details = self.selected_session_id();
                    self.detail_scroll = 0;
                    self.location_detail = None;
                    self.workspace_request =
                        Some(crate::dto::next_submission_id("workspace-detail"));
                    return self.workspace_action("describe");
                }
                KeyCode::Char('u' | 'd') => {
                    let condition = if key.code == KeyCode::Char('u') {
                        ResumeCondition::Unread
                    } else {
                        ResumeCondition::Draft
                    };
                    self.refilter(|picker| {
                        picker.condition = if picker.condition == condition {
                            ResumeCondition::All
                        } else {
                            condition
                        }
                    });
                    return (!self.query.text().trim().is_empty()).then(|| self.search_request());
                }
                KeyCode::Char('r') if self.archive_view == ResumeArchiveView::Archived => {
                    let row = self.selected_row().filter(|row| row.archived)?;
                    return Some(
                        self.with_tokens(TuiAction::resume_unarchive(row.session_id.clone())),
                    );
                }
                KeyCode::Char('x') if key.kind == KeyEventKind::Press => {
                    if self.cursor_on_current_row() {
                        self.notice = Some(tr(k::RESUME_ARCHIVE_CURRENT).to_owned());
                    } else if let Some(row) = self.selected_row() {
                        if row.draft.is_none() {
                            self.notice = Some(tr(k::RESUME_STATE_UNKNOWN).to_owned());
                        } else if row.draft == Some(true) {
                            self.notice = Some(tr(k::RESUME_ARCHIVE_DRAFT).to_owned());
                        } else if row.archived {
                            self.notice = Some(tr(k::RESUME_ARCHIVE_ALREADY).to_owned());
                        } else {
                            self.archive_confirm = Some(row.session_id.clone());
                        }
                    }
                }
                KeyCode::Home => self.jump_to(ListEdge::First),
                KeyCode::End if self.more_available() => self.focus_more(),
                KeyCode::End => self.jump_to(ListEdge::Last),
                _ => {}
            }
            return None;
        }
        if has_command_modifier(key) {
            return None;
        }
        match action {
            ListSheetAction::SwitchTab(direction) => {
                if let Some(action) = self.cycle_scope(direction < 0) {
                    return Some(action);
                }
            }
            ListSheetAction::Confirm => return self.execute_selected(),
            ListSheetAction::Back if self.query.is_empty() => return self.outside_close(),
            ListSheetAction::Back => return self.clear_query(),
            ListSheetAction::Move(direction) => {
                let rows = self.row_count();
                if self.more_focused {
                    if direction < 0 {
                        self.more_focused = false;
                        self.jump_to(ListEdge::Last);
                    }
                    return None;
                }
                if direction > 0
                    && self.more_available()
                    && self.selected_row().is_some()
                    && self.cursor + 1 == rows
                {
                    self.focus_more();
                    return None;
                }
                if rows > 0 {
                    let index = if self.selected_row().is_some() {
                        step_selection(self.cursor, direction, rows, |_| true)
                    } else if direction > 0 {
                        0
                    } else {
                        rows - 1
                    };
                    self.choose_row(index);
                }
                self.view_following = true;
            }
            ListSheetAction::Page(direction) => {
                let page = self
                    .viewport_rows
                    .map_or(1, |(start, end)| (end - start).max(1));
                let index = self.cursor.saturating_add_signed(direction * page as isize);
                self.choose_row(index.min(self.row_count().saturating_sub(1)));
                self.view_following = true;
            }
            ListSheetAction::Step(-1) if self.query.is_empty() => self.set_cursor_collapsed(true),
            ListSheetAction::Step(1) if self.query.is_empty() => self.set_cursor_collapsed(false),
            ListSheetAction::Step(-1) => {
                self.query.move_left();
            }
            ListSheetAction::Step(1) => {
                self.query.move_right();
            }
            ListSheetAction::Home => {
                self.query.home();
            }
            ListSheetAction::End => {
                self.query.end();
            }
            ListSheetAction::Backspace => return self.edit_query(|query| query.backspace()),
            ListSheetAction::Delete => return self.edit_query(|query| query.delete()),
            ListSheetAction::Text(c) => {
                return self.edit_query(|query| query.insert_char(c));
            }
            _ => {}
        }
        None
    }

    fn handle_toggle_pin(&mut self) -> Option<TuiAction> {
        let target = self
            .selected_row()
            .map(|row| (row.draft, row.archived, row.pinned, row.session_id.clone()));
        match target {
            None => {
                self.notice = Some(tr(k::RESUME_PIN_EMPTY).to_string());
                None
            }
            Some((_, true, _, _)) => {
                self.notice = Some(tr(k::RESUME_PIN_ARCHIVED).to_string());
                None
            }
            Some((None, _, _, _)) => {
                self.notice = Some(tr(k::RESUME_STATE_UNKNOWN).to_string());
                None
            }
            Some((Some(true), false, true, id)) => {
                Some(self.with_tokens(TuiAction::resume_unpin(id)))
            }
            Some((Some(true), false, false, _)) => {
                self.notice = Some(tr(k::RESUME_PIN_DRAFT).to_string());
                None
            }
            Some((Some(false), false, _, id)) => {
                let mut action = TuiAction::resume_apply(Some(id));
                action.r#type = "resume-toggle-pin".into();
                Some(self.with_tokens(action))
            }
        }
    }

    /// 粘贴进入常驻查询行（bracketed paste / Ctrl+V 探针统一入口）：聚焦搜索
    /// 行并把整个粘贴串插在光标处（[`QueryEditor::insert_paste`] 剔除控制
    /// 字符，多行粘贴保持单行）。返回这次变化对应的 `resume-search`（零变化
    /// → `None`）；调用方据此 emit 或排一次性待办。
    pub fn handle_paste(&mut self, text: &str) -> Option<TuiAction> {
        if !self.can_switch_scope() {
            return None;
        }
        // 与键入同一条顺序：先按**修改前**的可见列表捕获选中 id，再插入粘贴串。
        let selected_id = self.selected_session_id();
        if !self.query.insert_paste(text) {
            return None;
        }
        self.after_query_edit(selected_id)
    }


    /// 命中行单击 —— 搜索行聚焦搜索；候选行**只选中**；同一行在双击窗口
    /// 内的第二次单击才是「执行」（等价 Enter：当前会话只关闭、其余切换）。
    /// 确认态 / 不可点击行零消费（不借一次点击确认任何东西）。
    pub(crate) fn click_session(&mut self, id: &str) -> Option<TuiAction> {
        let index = self.visible_rows().position(|row| row.session_id == id)?;
        self.handle_click(Some(ResumeHitRow::Row(index)))
    }

    pub fn handle_click(&mut self, row: Option<ResumeHitRow>) -> Option<TuiAction> {
        if !self.can_switch_scope() {
            return None;
        }
        match row? {
            ResumeHitRow::None => None,
            ResumeHitRow::More => self.load_more(),
            ResumeHitRow::Search => {
                self.more_focused = false;
                self.last_click = None;
                self.query.end();
                None
            }
            ResumeHitRow::Row(index) => {
                let id = self.visible_rows().nth(index)?.session_id.clone();
                let now = Instant::now();
                let double = self.last_click.as_ref().is_some_and(|(last, at)| {
                    *last == id && now.saturating_duration_since(*at) <= DOUBLE_CLICK_WINDOW
                });
                self.last_click = if double { None } else { Some((id, now)) };
                self.choose_row(index);
                if double {
                    self.execute_selected()
                } else {
                    None
                }
            }
        }
    }

    /// 滚轮**只滚视口，不改选中**（用户批准）：窗口锚点移动，
    /// 选中行原样留在原处；选中因此可以停在屏外，第一次 Enter 只把它显露
    /// 出来。滚轮夹取，不环回（连续手势在边界处突然跳回另一端不合理）。
    pub fn handle_wheel(&mut self, delta: isize) {
        if self.details.is_some() {
            self.detail_scroll = self
                .detail_scroll
                .saturating_add_signed(delta)
                .min(self.detail_last);
            return;
        }
        if !self.can_switch_scope() {
            return;
        }
        let rows = self.row_count();
        if rows == 0 || delta == 0 {
            return;
        }
        let last = rows as isize - 1;
        self.search_anchor = None;
        self.viewport_anchor = (self.viewport_anchor as isize + delta).clamp(0, last) as usize;
        self.view_following = false;
    }


    /// 光标行在 `render_lines()` 输出里的索引（渲染层用它做长列表视口裁剪）。
    /// 页头（滤镜栏 / 搜索 / 状态）+ 光标之前的可见行（可能带片段行）。
    pub fn cursor_line(&self) -> usize {
        self.cursor_line_at(None)
    }

    /// 同上，按给定内宽（`None` = 不裁剪的宽布局；测试与极小窗回退用）。
    pub fn cursor_line_at(&self, width: Option<usize>) -> usize {
        self.cursor_line_at_with(width, false)
    }

    /// 同上，`compact` = 面板内区高度放不下完整页头/底栏时的降级排版（阈值
    /// 见 `ResumePanelDensity::for_inner_height`）：页头只留滤镜栏 + 搜索 +
    /// 状态槽（scope 说明保留）。`compact` 只由终端尺寸决定，因此面板打开期间
    /// 同一尺寸下不会因筛选/结果/刷新而变。
    pub(crate) fn cursor_line_at_with(&self, _width: Option<usize>, compact: bool) -> usize {
        let header = self.header_with(compact).len();
        self.cursor_line_after_header(header)
    }

    /// 首条候选行之前的渲染行数（宽布局断言用）：宽窗滤镜横排一行、窄窗
    /// 每组分行的行数会因内宽不同。
    #[cfg(test)]
    pub(crate) fn header_line_count_at(&self, _width: Option<usize>) -> usize {
        self.header_with(false).len()
    }

    /// 底栏行数（宽布局断言用）。
    #[cfg(test)]
    pub(crate) fn footer_line_count(&self) -> usize {
        self.footer().len()
    }

    /// 渲染为浮层面板内容行（测试可直接断言；
    /// `tui::render_resume_picker_overlay` 负责不透明底、居中与边框标题）。
    pub fn render_lines(&self) -> Vec<Line<'static>> {
        self.render_lines_at(None)
    }

    /// 宽布局（不裁剪标题、滤镜横排）—— 测试断言用。
    pub fn render_lines_at(&self, width: Option<usize>) -> Vec<Line<'static>> {
        self.render_panel_at(width, false)
            .tracked
            .into_iter()
            .map(|(_, line)| line)
            .collect()
    }

    /// 渲染行 + 每行的鼠标命中 id（渲染层折行后据此重建 hit 几何）。
    pub fn render_tracked_lines(&self) -> Vec<(ResumeHitRow, Line<'static>)> {
        self.render_panel_at(None, false).tracked
    }

    pub(crate) fn render_panel_with(&self, width: usize, compact: bool) -> ResumePanelRender {
        self.render_panel_at(Some(width), compact)
    }

    fn render_panel_at(&self, width: Option<usize>, compact: bool) -> ResumePanelRender {
        let header = self.header_with(compact);
        let header_lines = header.len();
        let mut out: Vec<(ResumeHitRow, Line<'static>)> = header;
        if let Some(lines) = self.open_details_lines() {
            out.extend(lines.into_iter().map(|line| (ResumeHitRow::None, line)));
        } else if self.row_count() == 0 {
            let text = self.empty_state_text();
            out.push((
                ResumeHitRow::None,
                Line::from(Span::styled(format!("  {text}"), secondary_style())),
            ));
        } else {
            // 树序与搜索命中顺序均和 `visible_rows()` 共用。
            let slots = self.tree_slots();
            let order = Self::visible_order(&slots);
            let depths: Vec<usize> = order.iter().map(|&i| slots[i].depth).collect();
            // One shared visible-order lookup: every tree prefix resolves its
            // ancestors in O(1) instead of scanning `order` per segment (the
            // old per-row `order.iter().position(...)` made a deep visible
            // list quadratic in the number of rows).
            let visible_pos: HashMap<usize, usize> =
                order.iter().enumerate().map(|(pos, i)| (*i, pos)).collect();
            let flat = self.search_flat();
            let parents = self.scoped_lineage_rows();
            let layout = SessionRowLayout::for_rows(
                width,
                self.tz_offset_minutes,
                self.sessions
                    .iter()
                    .zip(&slots)
                    .filter(|(_, slot)| slot.state != SlotState::FilteredOut)
                    .map(|(session, slot)| {
                        let gutter = slot.has_children
                            || (slot.depth == 0 && session.direct_parent().is_some());
                        (session, slot.depth, gutter, self.is_current_row(session))
                    }),
            );
            for (pos, &idx) in order.iter().enumerate() {
                let session = &self.sessions[idx];
                let here = !self.more_focused
                    && self.cursor == pos
                    && self.search_selection.accepts(&session.session_id);
                // 折叠标记（`+` 折叠 / `-` 展开 / 空白）：有子行的父行自曝
                // 「这里有东西」。不用 `▎`/`▾`：`▎` 已是本模态的光标标记。
                let fold = if flat {
                    FoldMark::None
                } else if slots[idx].has_children {
                    if self.collapsed.contains(&session.session_id) {
                        FoldMark::Collapsed
                    } else {
                        FoldMark::Expanded
                    }
                } else {
                    FoldMark::None
                };
                let indent = if depths[pos] == 0 {
                    String::new()
                } else {
                    let ancestors = ancestor_chain(&slots, idx);
                    tree_prefix(depths[pos], &ancestors, &visible_pos, &depths, pos)
                };
                let tail = if depths[pos] == 0 {
                    self.lineage_tail(session, &parents)
                } else {
                    None
                };
                out.push((
                    ResumeHitRow::Row(pos),
                    session_row_line_at(
                        crate::theme::color_support(),
                        session,
                        here,
                        layout,
                        self.is_current_row(session),
                        self.tz_offset_minutes,
                        fold,
                        &indent,
                        tail.as_ref()
                            .map(|(label, short)| (label.as_str(), short.as_str())),
                    ),
                ));
                // 命中片段紧贴行下（dim 缩进一行；空白片段不占行）。
                if self.row_shows_snippet(session) {
                    if let Some(snippet) = self.row_snippet(session) {
                        out.push((
                            ResumeHitRow::Row(pos),
                            snippet_line(
                                snippet,
                                self.row_hit(session),
                                width,
                                self.tz_offset_minutes,
                            ),
                        ));
                    }
                }
            }
        }
        let footer = self.footer();
        let footer_lines = footer.len();
        out.extend(footer);
        ResumePanelRender {
            tracked: out,
            header_lines,
            footer_lines,
        }
    }

    /// 光标行 = 页头行数 + 光标之前的可见行（每行可能多带一条命中片段行）。
    fn cursor_line_after_header(&self, header_lines: usize) -> usize {
        header_lines
            + self
                .visible_rows()
                .take(self.cursor)
                .map(|row| 1 + usize::from(self.row_shows_snippet(row)))
                .sum::<usize>()
    }

    /// 是否启用了任何用户滤镜（归档默认档不算）。
    fn filters_active(&self) -> bool {
        self.location != ResumeLocation::All
            || self.archive_view != ResumeArchiveView::Unarchived
            || self.condition != ResumeCondition::All
    }

    /// 空可见列表的说明文案（搜索 → 组合滤镜 → 默认空态）。
    fn empty_state_text(&self) -> String {
        if self.location == ResumeLocation::All {
            match self.remaining {
                Some(RemainingSessions::Loading) => return tr(k::RESUME_LOADING).to_owned(),
                Some(RemainingSessions::Failed) => return tr(k::RESUME_REOPEN).to_owned(),
                None => {}
            }
        }
        if !self.query.text().trim().is_empty() {
            return if self.progress.complete
                && !self.progress.has_more
                && !self.pending_scope()
                && self.search_status.is_none()
            {
                tr(k::RESUME_EMPTY_SEARCH).to_owned()
            } else {
                String::new()
            };
        }
        if self.filters_active() {
            return tr(k::RESUME_EMPTY_FILTERED).to_string();
        }
        if self.sessions.iter().any(|row| row.archived) {
            return tr(k::RESUME_EMPTY_ARCHIVED_HINT).to_string();
        }
        tr(k::RESUME_EMPTY).to_string()
    }

    /// 页头：滤镜栏（宽窗三组横排、窄窗每组一行）→ scope 不可用原因 →
    /// 搜索行 → 搜索状态行。详情视图只留一行标题。
    ///
    /// 页头是**钉住**的（不随列表滚动）；维度定义、归属判定这类实现说明不进
    /// 页头（用户），档位不可用原因则保留 —— 它说明为什么
    /// 少了一个选项，不是诊断噪声。
    /// 普通布局在没有搜索提示时也保留一行。
    fn header_with(&self, compact: bool) -> Vec<(ResumeHitRow, Line<'static>)> {
        if self.details.is_some() {
            return vec![(
                ResumeHitRow::None,
                Line::styled(
                    tr(k::RESUME_DETAILS_TITLE),
                    crate::theme::system().add_modifier(Modifier::BOLD),
                ),
            )];
        }
        let mut out = Vec::new();
        // 档位不可用的原因：它解释「为什么少了这个选项」，不是内部诊断，
        // compact 下也保留。
        for note in self.scope_unavailable_notes(usize::MAX) {
            out.push((ResumeHitRow::None, note));
        }
        // 搜索独立一行（列表导航与搜索输入是两层，键位指导集中在底栏）。
        out.push((ResumeHitRow::Search, self.search_line()));
        let notes = self.search_notes(usize::MAX);
        if !compact && notes.is_empty() {
            out.push((ResumeHitRow::None, Line::default()));
        }
        out.extend(notes.into_iter().map(|line| (ResumeHitRow::None, line)));
        out
    }

    /// 位置维度不可用的说明行（只有档位真的不可用时才出现）。
    pub(crate) fn scope_unavailable_notes(&self, width: usize) -> Vec<Line<'static>> {
        let mut notes: Vec<Line<'static>> = Vec::new();
        if !self.project_scope_available
            && let Some(reason) = self.project_scope_reason
        {
            notes.push(picker_note(
                tw!(k::RESUME_PROJECT_SCOPE_UNAVAILABLE, "reason" => reason.label()),
                width,
            ));
        }
        if !self.worktree_scope_available
            && let Some(reason) = self.worktree_scope_reason
        {
            notes.push(picker_note(
                tw!(k::RESUME_WORKTREE_SCOPE_UNAVAILABLE, "reason" => reason.label()),
                width,
            ));
        }
        notes
    }

    pub(crate) fn delete_target(&self) -> Option<(String, String, u32, u32)> {
        let id = self.details.as_ref()?;
        let row = self.sessions.iter().find(|row| row.session_id == *id)?;
        Some((
            id.clone(),
            row_title(row).to_owned(),
            self.snapshot_id?,
            self.revision?,
        ))
    }

    fn workspace_action(&self, scope: &str) -> Option<TuiAction> {
        Some(TuiAction {
            r#type: "resume-workspace".into(),
            scope: Some(scope.into()),
            request_id: Some(self.workspace_request.clone()?),
            snapshot_id: Some(self.snapshot_id?),
            revision: Some(self.revision?),
            session_id: Some(self.details.clone()?),
            values: Some(HashMap::from([(
                "scopeRevision".to_owned(),
                self.scope_revision.into(),
            )])),
            ..TuiAction::cancel()
        })
    }

    pub(crate) fn owns_workspace_request(&self, origin: &WorkspaceOrigin, session: &str) -> bool {
        self.details.as_deref() == Some(session)
            && self.snapshot_id == Some(origin.snapshot_id)
            && self.revision == Some(origin.revision)
            && self.scope_revision == origin.scope_revision
            && self.workspace_request.as_deref() == Some(&origin.request_id)
    }

    pub(crate) fn apply_workspace(&mut self, payload: &Value) {
        if let Ok(origin) = serde_json::from_value::<WorkspaceOrigin>(payload.clone())
            && let Ok(location) =
                serde_json::from_value::<SessionLocation>(payload["session"].clone())
            && self.owns_workspace_request(&origin, &location.session_id)
        {
            self.location_detail = Some(location);
        }
    }

    pub(crate) fn open_details_lines(&self) -> Option<Vec<Line<'static>>> {
        let id = self.details.as_deref()?;
        Some(
            self.sessions
                .iter()
                .find(|row| row.session_id == id)
                .map(|row| self.details_lines(row))
                .unwrap_or_default(),
        )
    }

    fn details_lines(&self, row: &ResumeSessionRow) -> Vec<Line<'static>> {
        let palette = crate::theme::palette();
        self.detail_entries(row)
            .into_iter()
            .map(|(label, value)| {
                Line::from(vec![
                    Span::styled(
                        format!("{label}  "),
                        Style::default()
                            .fg(palette.gray_bright)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(value, Style::default().fg(palette.text_primary)),
                ])
            })
            .collect()
    }

    /// 详情条目（渲染与 `y` 复制的同一份事实源）。
    fn detail_entries(&self, row: &ResumeSessionRow) -> Vec<(&'static str, String)> {
        let none = tr(k::RESUME_DETAIL_NONE).to_string();
        let time = |value: Option<f64>| -> String {
            value
                .map(|at| crate::tui::format_ts(at, self.tz_offset_minutes))
                .filter(|text| !text.is_empty())
                .unwrap_or_else(|| none.clone())
        };
        let parents = self.scoped_lineage_rows();
        let parent = Self::lineage_label(row, &parents, true).unwrap_or_else(|| none.clone());
        let mut flags: Vec<String> = Vec::new();
        if self.is_current_row(row) {
            flags.push(tr(k::RESUME_FLAG_CURRENT).to_string());
        }
        if row.running {
            flags.push(tr(k::RESUME_FLAG_RUNNING).to_string());
        }
        if row.waiting {
            flags.push(tr(k::RESUME_FLAG_WAITING).to_string());
        }
        if row.unread || row.unread_descendant_count > 0 {
            flags.push(tr(k::RESUME_FLAG_UNREAD).to_string());
        }
        if let Some(label) = draft_label(row) {
            flags.push(tr(label).to_string());
        }
        if row.archived {
            flags.push(tr(k::RESUME_FLAG_ARCHIVED).to_string());
        }
        if row.pinned {
            flags.push(tr(k::RESUME_FLAG_PINNED).to_string());
        }
        if flags.is_empty() {
            flags.push(tr(k::RESUME_DETAIL_NONE).to_string());
        }
        // 工作树 / Git 分支：非 Git、detached HEAD、无法判定三种情况各自如实
        // 说明（字段缺失 ≠ 没有意义，不许留白让人瞎猜）。
        let not_git = tr(k::RESUME_GIT_NOT_GIT).to_string();
        let unknown = tr(k::RESUME_GIT_UNKNOWN).to_string();
        let worktree = match (row.worktree_path.as_deref(), row.git_state) {
            (Some(path), _) => path.to_string(),
            (None, Some(GitState::NotGit)) => not_git.clone(),
            (None, _) => unknown.clone(),
        };
        let branch = match (row.git_branch.as_deref(), row.git_state) {
            (Some(branch), _) if !branch.trim().is_empty() => branch.to_string(),
            (_, Some(GitState::NotGit)) => not_git,
            (_, Some(GitState::Detached)) => tr(k::RESUME_GIT_DETACHED).to_string(),
            _ => unknown,
        };
        let location = self
            .location_detail
            .as_ref()
            .filter(|s| s.session_id == row.session_id);
        let unknown = || tr(k::PAGE_UNKNOWN).to_owned();
        vec![
            (
                tr(k::RESUME_DETAIL_TITLE),
                row.title.clone().unwrap_or_else(|| none.clone()),
            ),
            (tr(k::RESUME_DETAIL_ID), row.session_id.clone()),
            (
                tr(k::WS_OWNER),
                location.map(SessionLocation::owner).unwrap_or_else(unknown),
            ),
            (
                tr(k::WS_MAIN),
                location
                    .and_then(|s| s.main_directory.clone())
                    .unwrap_or_else(unknown),
            ),
            (
                tr(k::WS_START),
                location
                    .and_then(|s| s.start_directory.clone())
                    .or_else(|| row.cwd.clone())
                    .unwrap_or_else(unknown),
            ),
            (
                tr(k::WS_WORKING),
                location
                    .and_then(|s| s.working_directory.clone())
                    .unwrap_or_else(unknown),
            ),
            (tr(k::RESUME_DETAIL_WORKTREE), worktree),
            (tr(k::RESUME_DETAIL_BRANCH), branch),
            (tr(k::RESUME_DETAIL_CREATED), time(row.created_at)),
            (tr(k::RESUME_DETAIL_MESSAGE), time(row.last_activity_time)),
            (tr(k::RESUME_DETAIL_PARENT), parent),
            (tr(k::RESUME_DETAIL_FLAGS), flags.join("  ")),
        ]
    }

    fn footer(&self) -> Vec<(ResumeHitRow, Line<'static>)> {
        let mut footer = Vec::new();
        if let Some(line) = self.more_line() {
            footer.push((ResumeHitRow::More, line));
        }
        if self.archive_confirm.is_some() {
            footer.push((
                ResumeHitRow::None,
                Line::styled(tr(k::RESUME_ARCHIVE_CONFIRM), crate::theme::warning()),
            ));
        }
        // The last row is painted by the shared ModalSheet.
        footer.push((ResumeHitRow::None, Line::default()));
        footer
    }

    fn search_line(&self) -> Line<'static> {
        let palette = crate::theme::palette();
        let mut spans = vec![Span::styled(
            tw!(k::RESUME_SEARCH, "q" => ""),
            crate::theme::secondary_text(),
        )];
        let (before, after) = self.query.split_at_cursor();
        let style = Style::default().fg(palette.accent_info);
        spans.push(Span::styled(before.to_owned(), style));
        spans.push(Span::styled(
            QUERY_CURSOR.to_string(),
            Style::default().fg(palette.accent_system),
        ));
        spans.push(if self.query.is_empty() {
            Span::styled(tr(k::RESUME_SEARCH_PLACEHOLDER), crate::theme::muted())
        } else {
            Span::styled(after.to_owned(), style)
        });
        Line::from(spans)
    }

    fn scoped_lineage_rows(&self) -> HashMap<&str, &ResumeSessionRow> {
        self.sessions
            .iter()
            .filter(|row| !row.archived && self.scope_contains(row))
            .map(|row| (row.session_id.as_str(), row))
            .collect()
    }

    fn lineage_label(
        row: &ResumeSessionRow,
        parents: &HashMap<&str, &ResumeSessionRow>,
        details: bool,
    ) -> Option<String> {
        let parent = row.direct_parent()?;
        let short_id = short_lineage_id(parent);
        let Some(known) = parents.get(parent) else {
            // A durable reference on this child does not grant access to the parent's metadata.
            return Some(short_id);
        };
        let title = known.title.as_deref().or(row.parent_title.as_deref());
        let id = if details { parent } else { short_id.as_str() };
        Some(match title.filter(|title| !title.trim().is_empty()) {
            Some(title) => format!("{title} ({id})"),
            None => short_id,
        })
    }

    fn lineage_tail(
        &self,
        row: &ResumeSessionRow,
        parents: &HashMap<&str, &ResumeSessionRow>,
    ) -> Option<(String, String)> {
        let label = Self::lineage_label(row, parents, false)?;
        let short = short_lineage_id(row.direct_parent()?);
        Some((
            tw!(k::RESUME_PARENT_ID, "id" => label),
            tw!(k::RESUME_PARENT_ID, "id" => short),
        ))
    }
}

fn short_lineage_id(parent: &str) -> String {
    parent
        .strip_prefix("session-")
        .unwrap_or(parent)
        .chars()
        .take(8)
        .collect()
}

/// 面板辅助文字（页头说明 / 图例 / 键位指导 / 片段 / 状态行）的统一色：中等
/// 亮度的辅助色。旧实现用 `DarkGray + DIM`，在深色底上几乎读不出来
/// （用户：「这些字和背景颜色太像看不清」）。
fn secondary_style() -> Style {
    crate::theme::muted()
}

fn picker_note(text: String, width: usize) -> Line<'static> {
    let text = if text.width() + 2 <= width {
        format!("  {text}")
    } else {
        truncate_to_width(&text, width)
    };
    crate::render::primitives::muted_line(text)
}

/// 可见序里 `pos` 行之后是否还有同层可见兄弟（DFS 先序里先遇到更浅
/// 层 = 已回到祖先 → 没有）。被折叠隐藏的后代不参与判定 —— 连接符按**可
/// 见序**画。
fn has_later_visible_sibling(depths: &[usize], pos: usize) -> bool {
    let depth = depths[pos];
    depths[pos + 1..]
        .iter()
        .find(|&&x| x <= depth)
        .is_some_and(|&x| x == depth)
}

/// 树行前缀 —— 祖先续段（有后续兄弟的祖先画 `│ `，否则空格 ` `）
/// + 自身连接符（末子 `└─ `，其余 `├─ `）；每段 3 列树线。**视觉缩进封顶
/// 3 层**：depth > 3 按 3 层缩进（保留**根侧**的祖先段 —— 截断行与其
/// depth-3 祖先的连接符对齐）并在行首标 `L<depth>`（逻辑层级不丢）。
const TREE_BRANCH_WIDTH: usize = 3;
const MAX_TREE_INDENT_DEPTH: usize = 3;

fn tree_depth_marker(depth: usize) -> Option<String> {
    (depth > MAX_TREE_INDENT_DEPTH).then(|| format!("L{depth} "))
}

/// Build the tree prefix for one visible row.
///
/// `ancestors` is the row's ancestor chain with the ROOT FIRST (the caller
/// walks the single stored parent hop, so a deep tree costs O(depth) here and
/// stores only one index per row). `visible_pos` resolves each ancestor's
/// position in the visible order; a missing ancestor (page-filtered by a
/// non-contract payload) leaves a blank segment rather than dangling indent.
fn tree_prefix(
    depth: usize,
    ancestors: &[usize],
    visible_pos: &HashMap<usize, usize>,
    depths: &[usize],
    pos: usize,
) -> String {
    let visual = depth.min(MAX_TREE_INDENT_DEPTH);
    let mut prefix = tree_depth_marker(depth).unwrap_or_default();
    for level in 0..visual.saturating_sub(1) {
        let more = ancestors
            .get(level + 1)
            .and_then(|ancestor| visible_pos.get(ancestor).copied())
            .is_some_and(|ancestor_pos| has_later_visible_sibling(depths, ancestor_pos));
        prefix.push_str(if more { "│  " } else { "   " });
    }
    prefix.push_str(if has_later_visible_sibling(depths, pos) {
        "├─ "
    } else {
        "└─ "
    });
    prefix
}

/// The root-first ancestor chain of one slot (single-hop parents + backtrack).
fn ancestor_chain(slots: &[TreeSlot], index: usize) -> Vec<usize> {
    let mut chain = Vec::new();
    let mut cursor = slots[index].parent;
    while let Some(parent) = cursor {
        chain.push(parent);
        cursor = slots[parent].parent;
    }
    chain.reverse();
    chain
}

fn row_style_at(level: crate::theme::ColorSupport, here: bool) -> Style {
    let palette = crate::theme::Palette::at(level);
    if here {
        Style::default()
            .fg(crate::theme::selection_primary_fg_at(level))
            .bg(crate::theme::selection_row_bg_at(level))
    } else {
        Style::default().fg(palette.text_primary)
    }
}

/// 折叠标记列：默认**展开**（`-`），`←` 折叠后成 `+`。字形用 ASCII 而非
/// `▎`/`▾`：`▎` 是本模态的光标标记，同符复用会让折叠标记冒充光标。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FoldMark {
    /// 无子行（叶行）或平铺行：只留占位空格。
    None,
    /// 有子行且折叠：子树被隐藏，`→` 可展开。
    Collapsed,
    /// 有子行且已展开：子行就在下面，`←` 可折叠。
    Expanded,
}

impl FoldMark {
    /// 固定两列（标记 + 空格）—— 有无标记的行标题列因此对齐。
    fn glyph(self) -> &'static str {
        match self {
            FoldMark::None => "  ",
            FoldMark::Collapsed => "+ ",
            FoldMark::Expanded => "- ",
        }
    }
}

/// 行内时间列宽（`MM-DD HH:MM` = 11 列）。
const TIME_COL_W: usize = 11;

/// 紧凑墙上时间：`MM-DD HH:MM`（宿主时区）。确定性输出（不依赖「今天」），
/// 让行宽与时列对齐稳定；完整年份在详情视图里看。
fn short_ts(epoch_ms: f64, tz_offset_minutes: i64) -> Option<String> {
    let full = crate::tui::format_ts(epoch_ms, tz_offset_minutes);
    if full.is_empty() {
        return None;
    }
    full.get(full.len().checked_sub(TIME_COL_W)?..)
        .map(str::to_owned)
}

/// span 序列的显示宽度（CJK 双列）。
fn spans_width(spans: &[Span<'_>]) -> usize {
    spans
        .iter()
        .map(|span| UnicodeWidthStr::width(span.content.as_ref()))
        .sum()
}

/// 按显示宽度裁剪文本（超宽补 `…`）。
fn truncate_to_width(text: &str, max: usize) -> String {
    // Keep extended grapheme clusters whole: a title may contain a family ZWJ
    // sequence, flag or combining mark, and cutting scalar-by-scalar would
    // leave a lone modifier/ZWJ that the terminal renders as a strange glyph.
    crate::selection::truncate(text, max)
}

const MIN_TITLE_WIDTH: usize = 8;
const CURSOR_WIDTH: usize = 2;
const FOLD_WIDTH: usize = 2;
const TIME_GAP: usize = 2;

#[derive(Clone, Copy)]
struct SessionRowLayout {
    width: Option<usize>,
    left_width: Option<usize>,
    gutter: bool,
    current: bool,
    activity: bool,
    unread: usize,
    time: bool,
}

impl SessionRowLayout {
    fn for_rows<'a>(
        width: Option<usize>,
        tz_offset_minutes: i64,
        rows: impl Iterator<Item = (&'a ResumeSessionRow, usize, bool, bool)>,
    ) -> Self {
        let mut layout = Self {
            width,
            left_width: None,
            gutter: false,
            current: false,
            activity: false,
            unread: 0,
            time: false,
        };
        let mut title_area = 0;
        let mut identity_area = 0;
        for (row, depth, gutter, current) in rows {
            layout.gutter |= gutter;
            layout.current |= current;
            layout.activity |= row.running || row.waiting;
            layout.unread = layout.unread.max(unread_label(row).width());
            layout.time |= row_time(row, tz_offset_minutes).is_some();
            let indent = depth.min(MAX_TREE_INDENT_DEPTH) * TREE_BRANCH_WIDTH
                + tree_depth_marker(depth).map_or(0, |marker| marker.width());
            let identity = identity_label(row).width();
            title_area = title_area
                .max(indent + identity + row_title(row).width().clamp(1, MIN_TITLE_WIDTH));
            identity_area = identity_area.max(identity + 1);
        }

        if let Some(width) = width {
            let prefix = CURSOR_WIDTH + usize::from(layout.gutter) * FOLD_WIDTH;
            let status = layout.status_width();
            let with_time = TIME_COL_W + if status > 0 { TIME_GAP } else { 0 };
            // Admit time only when every filtered candidate can show its
            // tree, identity and a recognizable title. Folding keeps the
            // same candidate set and effective depths.
            layout.time &= width >= prefix + title_area + status + with_time + 2;
            if !layout.time && width < prefix + identity_area + status + 1 {
                layout.unread = usize::from(layout.unread > 0);
            }
            let mut right = layout.status_width() + if layout.time { with_time } else { 0 };
            // Only reachable below the modal's minimum interactive width.
            if width <= right + 1 {
                layout.current = false;
                layout.activity = false;
                layout.unread = 0;
                layout.time = false;
                right = 0;
            }
            let gap = if right == 0 {
                0
            } else if width >= right + prefix + title_area + 2 {
                2
            } else {
                1
            };
            layout.left_width = Some(width - right - gap);
        }
        layout
    }

    fn status_width(self) -> usize {
        let count =
            usize::from(self.current) + usize::from(self.activity) + usize::from(self.unread > 0);
        usize::from(self.current)
            + usize::from(self.activity)
            + self.unread
            + count.saturating_sub(1)
    }
}

fn unread_label(row: &ResumeSessionRow) -> String {
    if row.archived {
        String::new()
    } else if row.unread_descendant_count > 0 {
        format!("!{}", row.unread_descendant_count)
    } else if row.unread {
        "!".to_owned()
    } else {
        String::new()
    }
}

fn draft_label(row: &ResumeSessionRow) -> Option<&'static str> {
    match row.draft {
        Some(true) => Some(k::RESUME_FLAG_DRAFT),
        Some(false) => None,
        None => Some(k::RESUME_STATE_UNKNOWN),
    }
}

fn identity_label(row: &ResumeSessionRow) -> String {
    let mut identity = String::new();
    if row.pinned {
        identity.push_str(" *");
    }
    if let Some(label) = draft_label(row) {
        identity.push_str(&format!(" [{}]", tr(label)));
    }
    if row.archived {
        identity.push_str(&format!(" [{}]", tr(k::RESUME_FLAG_ARCHIVED)));
    }
    identity
}

fn row_title(session: &ResumeSessionRow) -> &str {
    session
        .title
        .as_deref()
        .filter(|title| session.draft != Some(true) || *title != session.session_id)
        .unwrap_or_else(|| {
            if session.draft == Some(true) {
                tr(k::RESUME_UNNAMED_DRAFT)
            } else {
                &session.session_id
            }
        })
}

fn row_time(session: &ResumeSessionRow, tz_offset_minutes: i64) -> Option<String> {
    session
        .last_activity_time
        .or(session.created_at)
        .and_then(|at| short_ts(at, tz_offset_minutes))
}

#[allow(clippy::too_many_arguments)]
fn session_row_line_at(
    level: crate::theme::ColorSupport,
    session: &ResumeSessionRow,
    here: bool,
    layout: SessionRowLayout,
    current: bool,
    tz_offset_minutes: i64,
    fold: FoldMark,
    indent: &str,
    lineage_tail: Option<(&str, &str)>,
) -> Line<'static> {
    let palette = crate::theme::Palette::at(level);
    let base = row_style_at(level, here);
    // Secondary copy (time, tree lines, lineage, archived identity) must stay
    // readable on both the normal surface and the selected band. On a selected
    // row the shared seam resolves to the depth-safe secondary; unselected rows
    // use the readable muted role instead of DarkGray-on-dark.
    let secondary = if here {
        base.fg(crate::theme::selection_secondary_fg_at(level))
    } else {
        base.add_modifier(Modifier::DIM)
    };
    let identity = if session.archived {
        secondary
    } else {
        base.fg(palette.accent_model)
    };

    let mut available = layout.left_width.unwrap_or(usize::MAX);
    let cursor_width = available.min(CURSOR_WIDTH);
    available -= cursor_width;
    let cursor = match (here, cursor_width) {
        (true, 2) => "▎ ",
        (true, 1) => "▎",
        (false, 2) => "  ",
        (false, 1) => " ",
        _ => "",
    };
    // The focus gutter must stay legible when the row uses inverse video.
    let marker = base
        .fg(palette.accent_info)
        .remove_modifier(Modifier::REVERSED);
    let mut spans = vec![Span::styled(cursor, marker)];
    if layout.gutter && available > FOLD_WIDTH {
        let detached = indent.is_empty() && lineage_tail.is_some();
        let gutter = match (fold, detached) {
            (FoldMark::Expanded, true) => "-↳",
            (FoldMark::Collapsed, true) => "+↳",
            (FoldMark::None, true) => "↳ ",
            _ => fold.glyph(),
        };
        spans.push(Span::styled(gutter, secondary));
        available -= FOLD_WIDTH;
    }

    let badge = fit_identity(identity_label(session), available.saturating_sub(1));
    available -= badge.width();
    let title = row_title(session);
    let title_reserve = title.width().clamp(1, MIN_TITLE_WIDTH);
    let indent = if indent.width() + title_reserve <= available {
        indent
    } else if available >= TREE_BRANCH_WIDTH + title_reserve {
        ["└─ ", "├─ "]
            .into_iter()
            .find(|branch| indent.ends_with(branch))
            .unwrap_or_default()
    } else {
        ""
    };
    if !indent.is_empty() {
        spans.push(Span::styled(indent.to_owned(), secondary));
        available -= indent.width();
    }

    let tail = lineage_tail.and_then(|(full, short)| {
        if available > full.width() + title.width().max(MIN_TITLE_WIDTH) {
            Some(full)
        } else if available > short.width() + MIN_TITLE_WIDTH {
            Some(short)
        } else {
            None
        }
    });
    let title_width = available - tail.map_or(0, |tail| tail.width() + 1);
    let title_style = if session.draft == Some(true) {
        identity
    } else {
        base
    };
    spans.push(Span::styled(
        truncate_to_width(title, title_width),
        title_style,
    ));
    if let Some(rest) = badge.strip_prefix(" *") {
        spans.push(Span::styled(" ", base));
        spans.push(Span::styled(
            "*",
            base.add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
        ));
        if !rest.is_empty() {
            spans.push(Span::styled(rest.to_owned(), identity));
        }
    } else if !badge.is_empty() {
        spans.push(Span::styled(badge, identity));
    }
    if let Some(tail) = tail {
        spans.push(Span::styled(" ", base));
        spans.push(Span::styled(tail.to_owned(), secondary));
    }

    let accent = |color| {
        if here {
            crate::theme::selection_fg_at(level, Some(color))
        } else {
            color
        }
    };
    let mut right: Vec<Span<'static>> = Vec::new();
    let mut status_slot = |label: &str, reserved: usize, style: Style| {
        if reserved > 0 {
            if !right.is_empty() {
                right.push(Span::styled(" ", base));
            }
            right.push(Span::styled(format!("{label:>reserved$}"), style));
        }
    };
    let activity = if session.waiting {
        (
            crate::status_symbols::glyph(crate::status_symbols::WAITING),
            palette.warning,
        )
    } else if session.running {
        ("◆", palette.accent_model)
    } else {
        ("", palette.accent_model)
    };
    status_slot(
        if current { "●" } else { "" },
        usize::from(layout.current),
        base.fg(accent(palette.accent_success))
            .add_modifier(Modifier::BOLD),
    );
    status_slot(
        activity.0,
        usize::from(layout.activity),
        base.fg(accent(activity.1)),
    );
    let unread = unread_label(session);
    status_slot(
        if layout.unread == 1 && !unread.is_empty() {
            "!"
        } else {
            &unread
        },
        layout.unread,
        base.fg(accent(palette.accent_user))
            .add_modifier(Modifier::BOLD),
    );
    if layout.time {
        if !right.is_empty() {
            right.push(Span::styled("  ", base));
        }
        let time = row_time(session, tz_offset_minutes).unwrap_or_default();
        right.push(Span::styled(format!("{time:>TIME_COL_W$}"), secondary));
    }

    let gap = layout
        .width
        .map_or(usize::from(!right.is_empty()) * 2, |width| {
            width.saturating_sub(spans_width(&spans) + spans_width(&right))
        });
    if gap > 0 {
        spans.push(Span::styled(" ".repeat(gap), base));
    }
    spans.extend(right);
    let line = Line::from(spans);
    if here {
        crate::selection::selected_at(level, line, layout.width.unwrap_or(usize::MAX))
    } else {
        line
    }
}

fn fit_identity(badge: String, width: usize) -> String {
    if badge.width() <= width {
        return badge;
    }
    // Keep brackets and a visible cut when the whole label cannot fit.
    if let Some((_, label)) = badge.split_once('[') {
        if width >= 4 {
            let text = label.trim_end_matches(']');
            return format!(" [{}]", truncate_to_width(text, width - 3));
        }
        if width == 3 {
            return "[…]".to_owned();
        }
    }
    truncate_to_width(&badge, width)
}

/// 列表命令键 —— 搜索启用后这些键仍是列表语义（查询里要打这些字符就先按
/// `/` 回到搜索输入行）。`/` 与 `i` 在列表有专门语义；`c` 是维度选项切换；
/// `g`/`G` 是浏览态首/尾跳（搜索输入态里它们仍是普通文字）。

/// 带命令/控制修饰的按键不进本面板的编辑语义（一律吞掉）；SHIFT 放行 ——
/// 大写字母/下划线在多数终端带 SHIFT 送达，把它当「非编辑键」会让查询打不出
/// 大写（PTY 探针的 token 就是全大写）。
fn has_command_modifier(key: &KeyEvent) -> bool {
    key.modifiers
        .intersects(KeyModifiers::CONTROL | KeyModifiers::SUPER | KeyModifiers::ALT)
}

fn parse_sessions(obj: &serde_json::Map<String, Value>) -> Vec<ResumeSessionRow> {
    let mut sessions = Vec::new();
    let Some(raw) = obj.get("sessions").and_then(|v| v.as_array()) else {
        return sessions;
    };
    for item in raw {
        let Some(item) = item.as_object() else {
            continue;
        };
        let Some(session_id) = item.get("sessionId").and_then(|v| v.as_str()) else {
            continue;
        };
        if session_id.is_empty() {
            continue;
        }
        sessions.push(ResumeSessionRow {
            session_id: session_id.to_string(),
            cwd: item.get("cwd").and_then(|v| v.as_str()).map(String::from),
            created_at: item
                .get("createdAt")
                .and_then(|v| v.as_f64())
                .filter(|v| v.is_finite()),
            title: item.get("title").and_then(|v| v.as_str()).map(String::from),
            parent_session: item
                .get("parentSession")
                .and_then(|v| v.as_str())
                .map(String::from),
            parent_title: item
                .get("parentTitle")
                .and_then(|v| v.as_str())
                .map(String::from),
            draft: item.get("draft").and_then(|v| v.as_bool()),
            archived: item
                .get("archived")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            pinned: item
                .get("pinned")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            // 位置归属（TS 计算；缺省 = 无法判定，消费端只让它进「全部」）。
            in_current_project: item.get("inCurrentProject").and_then(|v| v.as_bool()),
            in_current_worktree: item.get("inCurrentWorktree").and_then(|v| v.as_bool()),
            // 详情面（不参与筛选）：该行所属工作树 root 与 Git 分支；Git 归属
            // 判别位让「非 Git / detached / 未知」各有话说。
            worktree_path: item
                .get("worktreePath")
                .and_then(|v| v.as_str())
                .filter(|path| !path.trim().is_empty())
                .map(String::from),
            git_branch: item
                .get("gitBranch")
                .and_then(|v| v.as_str())
                .map(String::from),
            git_state: GitState::from_payload(item.get("gitStatus").and_then(|v| v.as_str())),
            // 面板重设计：最近**消息活动**时间（宿主 `session-picker` 只按 message
            // 事件折出，wire 字段名 `lastActivityTime` —— 与 TS `PickerSession`
            // 同源；`lastMessageAt` 是早期草稿名，TS 从不发送，读它会让时间列
            // 永远空白并退到 createdAt）。缺失/非有限/负数 → None。
            last_activity_time: item
                .get("lastActivityTime")
                .and_then(|v| v.as_f64())
                .filter(|v| v.is_finite() && *v >= 0.0),
            snippet: item
                .get("snippet")
                .and_then(|v| v.as_str())
                .filter(|text| !text.is_empty())
                .map(String::from),
            last_opened_at: item
                .get("lastOpenedAt")
                .and_then(|v| v.as_f64())
                .filter(|v| v.is_finite()),
            depth: item
                .get("depth")
                .and_then(|v| v.as_u64())
                .and_then(|v| u32::try_from(v).ok())
                .unwrap_or(0),
            tree_parent_id: item
                .get("treeParentId")
                .and_then(|v| v.as_str())
                .filter(|id| !id.is_empty())
                .map(String::from),
            // 徽标列：全部可选、缺失即无徽标（fail-open）；计数
            // 非法/负值按 0（不造 `●n`）。
            unread: item
                .get("unread")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            unread_descendant_count: item
                .get("unreadDescendantCount")
                .and_then(|v| v.as_u64())
                .and_then(|v| u32::try_from(v).ok())
                .unwrap_or(0),
            running: item
                .get("running")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            waiting: item
                .get("waiting")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
        });
    }
    sessions
}

/// 载荷 `revision`（单调计数）→ `u32`；缺失/畸形/超界 → None。
fn parse_revision(obj: &serde_json::Map<String, Value>) -> Option<u32> {
    obj.get("revision")
        .and_then(|v| v.as_u64())
        .and_then(|v| u32::try_from(v).ok())
}

/// 载荷里任一 token 字段（`revision` / `snapshotId`）的通用读法 ——
/// 缺失/畸形/超 u32 界 → None（fail-open，缺省回退）。
fn parse_revision_of(obj: &serde_json::Map<String, Value>, key: &str) -> Option<u32> {
    obj.get(key)
        .and_then(|v| v.as_u64())
        .and_then(|v| u32::try_from(v).ok())
        .filter(|v| *v > 0)
}

/// 帧级 `snapshotId` 读法 —— Timeline 的墓碑臂（已结束寿命的迟到帧整帧
/// 丢弃）在开帧前据此核对。公开给 timeline 使用，解析口径与本模块的
/// 结构体字段同源。
pub fn payload_snapshot_id(payload: &Value) -> Option<u32> {
    parse_revision_of(payload.as_object()?, "snapshotId")
}

/// 宿主时区偏移（缺省/畸形 → 0 = UTC 回退）。
fn parse_tz_offset(obj: &serde_json::Map<String, Value>) -> i64 {
    obj.get("tzOffsetMinutes")
        .and_then(|v| v.as_i64())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn ctrl(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
    }

    fn push_search(picker: &mut ResumePicker, payload: &Value) -> bool {
        let mut frame = payload.clone();
        if frame["building"] != true && frame["error"].is_null() && frame["complete"].is_null() {
            frame["complete"] = json!(true);
            frame["hasMore"] = json!(false);
        }
        frame["snapshotId"] = json!(picker.snapshot_id);
        frame["queryRevision"] = json!(picker.query_revision);
        frame["scopeRevision"] = json!(picker.scope_revision);
        if frame.get("sourceFrameRevision").is_none() {
            frame["sourceFrameRevision"] = json!(picker.search_from_frame);
        }
        frame["resultFrameRevision"] = json!(picker.result_frame_revision + 1);
        picker.apply_search_results(&frame)
    }

    fn open(mut payload: serde_json::Value) -> ResumePicker {
        if let Some(rows) = payload["sessions"].as_array_mut() {
            for row in rows.iter_mut().filter_map(Value::as_object_mut) {
                row.entry("draft").or_insert(json!(false));
            }
        }
        ResumePicker::from_payload(&payload).expect("payload opens the picker")
    }

    fn text_of(picker: &ResumePicker) -> String {
        picker
            .render_lines()
            .iter()
            .map(|line| line.to_string())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn ids(picker: &ResumePicker) -> Vec<String> {
        picker
            .visible_rows()
            .map(|row| row.session_id.clone())
            .collect()
    }

    fn line_with<'a>(text: &'a str, needle: &str) -> &'a str {
        text.lines()
            .find(|line| line.contains(needle))
            .unwrap_or_else(|| panic!("no line contains {needle}: {text}"))
    }


    #[test]
    fn payload_roundtrip_enter_switches_and_esc_closes() {
        let mut picker = open(json!({
            "sessions": [
                {"sessionId": "s1", "title": "修复 flaky 测试", "cwd": "/tmp/x",
                 "createdAt": 1757000000000f64, "parentSession": "p0",
                 "parentTitle": "父会话"},
                {"sessionId": "s2"}
            ],
            "prompt": "选择要恢复的会话（Enter 切换；Esc 取消）"
        }));
        assert_eq!(picker.row_count(), 2);
        assert!(
            !text_of(&picker).contains("选择要恢复的会话"),
            "载荷 prompt 不再渲染（去掉重复标题）"
        );
        assert_eq!(
            picker.handle_key(&key(KeyCode::Enter)).unwrap(),
            TuiAction::resume_apply(Some("s1".into()))
        );
        assert!(picker.closed);

        let mut second = open(json!({"sessions": [{"sessionId": "s1"}, {"sessionId": "s2"}]}));
        second.handle_key(&key(KeyCode::Down));
        assert_eq!(
            second.handle_key(&key(KeyCode::Enter)).unwrap(),
            TuiAction::resume_apply(Some("s2".into()))
        );
        let mut close = open(json!({"sessions": [{"sessionId": "s1"}]}));
        assert_eq!(
            close.handle_key(&key(KeyCode::Esc)).unwrap(),
            TuiAction::resume_close(None, None)
        );
        assert!(close.closed);
    }

    #[test]
    fn hover_dwell_emits_once_per_settled_row_and_cancels_on_move() {
        let mut picker = open(json!({"sessions": [{"sessionId": "s1"}, {"sessionId": "s2"}]}));
        let t0 = Instant::now();
        assert_eq!(
            picker.poll_hover(t0),
            None,
            "first frame only starts the dwell"
        );
        assert_eq!(
            picker.poll_hover(t0 + Duration::from_millis(79)),
            None,
            "below the dwell nothing is announced"
        );
        assert_eq!(
            picker.poll_hover(t0 + HOVER_DWELL),
            Some(Some("s1".into())),
            "exactly one announcement once the row settled"
        );
        assert_eq!(
            picker.poll_hover(t0 + HOVER_DWELL),
            None,
            "emitted once, not per frame"
        );

        picker.handle_key(&key(KeyCode::Down));
        let t1 = t0 + HOVER_DWELL;
        assert_eq!(
            picker.poll_hover(t1),
            Some(None),
            "a cursor move cancels the host's in-flight read"
        );
        assert_eq!(picker.poll_hover(t1 + HOVER_DWELL), Some(Some("s2".into())));

        // An opaque modal (details) owns the keyboard: no pre-warm there.
        picker.handle_key(&key(KeyCode::Char('v')));
        assert_eq!(picker.poll_hover(t1 + HOVER_DWELL), Some(None));
    }

    #[test]
    fn control_y_copies_exact_selected_id_and_keeps_search() {
        let mut picker = open(json!({"sessions": [
            {"sessionId": "full-session-id-one", "title": "first result"},
            {"sessionId": "full-session-id-two", "title": "second result"}
        ]}));

        for c in "result".chars() {
            picker.handle_key(&key(KeyCode::Char(c)));
        }
        picker.handle_key(&key(KeyCode::Down));
        let before = picker.selected_session_id();
        let copy = picker.handle_key(&KeyEvent::new(KeyCode::Char('y'), KeyModifiers::CONTROL));
        assert_eq!(
            copy,
            Some(TuiAction::copy_scoped(
                before.clone().unwrap(),
                "Session ID"
            ))
        );
        assert_eq!(picker.selected_session_id(), before);
        assert_eq!(picker.query.text(), "result");
        assert!(!picker.closed);
    }

    #[test]
    fn snapshot_id_is_parsed_and_refreshed_by_repush() {
        let mut picker = open(json!({
            "sessions": [{"sessionId": "s1"}],
            "snapshotId": 5,
            "revision": 7
        }));
        assert_eq!(picker.snapshot_id, Some(5));
        assert_eq!(
            picker.apply_payload(&json!({
                "sessions": [{"sessionId": "s1"}],
                "snapshotId": 5,
                "revision": 8
            })),
            Some(false)
        );
        assert_eq!(picker.snapshot_id, Some(5));
        assert_eq!(picker.revision, Some(8));
        let bare = open(json!({"sessions": [{"sessionId": "s1"}]}));
        assert_eq!(bare.snapshot_id, None);
        let bad = open(json!({"sessions": [], "snapshotId": "soon"}));
        assert_eq!(bad.snapshot_id, None);
        assert_eq!(payload_snapshot_id(&json!({"snapshotId": 9})), Some(9));
        assert_eq!(payload_snapshot_id(&json!({})), None);
    }

    #[test]
    fn malformed_payloads_degrade_and_empty_list_renders_new_session_hint() {
        let picker = open(json!({
            "sessions": [{"sessionId": "s1"}, {"sessionId": null}, "junk"],
        }));
        assert_eq!(picker.row_count(), 1);
        assert!(ResumePicker::from_payload(&json!("nope")).is_none());
        let mut empty = open(json!({}));
        assert_eq!(empty.row_count(), 0);
        assert!(empty.handle_key(&key(KeyCode::Enter)).is_none());
        assert!(empty.handle_key(&key(KeyCode::Down)).is_none());
        assert_eq!(empty.cursor, 0);
        assert!(!empty.closed);
        assert!(text_of(&empty).contains("/new"));
    }

    #[test]
    fn revision_overflow_degrades_to_none() {
        let overflow = open(json!({
            "sessions": [{"sessionId": "s1"}],
            "revision": 8589934592u64
        }));
        assert_eq!(overflow.revision, None);
        let in_range = open(json!({
            "sessions": [{"sessionId": "s1"}],
            "revision": 5
        }));
        assert_eq!(in_range.revision, Some(5));
    }


    #[test]
    fn row_time_is_message_activity_and_details_show_the_full_timestamp() {
        // 1789049054270 = 2026-09-10T14:04:14Z；UTC+8 → 22:04。
        let mut picker = open(json!({
            "sessions": [
                {"sessionId": "s1", "title": "有消息", "lastActivityTime": 1789049054270f64,
                 "createdAt": 1700000000000f64},
                {"sessionId": "s2", "title": "草稿会话", "draft": true, "createdAt": 1700000000000f64}
            ],
            "tzOffsetMinutes": -480
        }));
        let text = text_of(&picker);
        assert!(text.contains("09-10 22:04"), "消息活动时间列: {text}");
        assert!(!text.contains("草稿会话"));
        picker.handle_key(&ctrl('d'));
        let drafts = text_of(&picker);
        let draft_line = line_with(&drafts, "草稿会话");
        assert!(
            draft_line.contains("11-15 06:13"),
            "无合格活动时时间列与排序键同源，回退 createdAt: {draft_line}"
        );
        picker.handle_key(&ctrl('d'));
        // 详情视图显示完整时间（含年份），并列出两个时间。
        picker.handle_key(&KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL));
        let details = text_of(&picker);
        assert!(details.contains("会话详情"), "{details}");
        assert!(
            details.contains("2026-09-10 22:04"),
            "完整消息时间: {details}"
        );
        assert!(details.contains("2023-11-15 06:13"), "创建时间: {details}");
    }

    #[test]
    fn mixed_session_status_slots_keep_the_same_columns_and_drop_time_together() {
        let picker = ResumePicker::from_payload(&serde_json::json!({
            "currentSessionId": "c",
            "sessions": [
                {"sessionId":"a","title":"Current","createdAt":1760000000000_i64,"running":true,"unreadDescendantCount":12},
                {"sessionId":"b","title":"Waiting","createdAt":1760000000000_i64,"waiting":true,"unread":true},
                {"sessionId":"c","title":"Draft","createdAt":1760000000000_i64,"draft":true},
            ],
        })).unwrap();
        let rows = |width| {
            picker
                .render_panel_with(width, false)
                .tracked
                .into_iter()
                .filter_map(|(hit, line)| {
                    matches!(hit, ResumeHitRow::Row(_)).then_some(line.to_string())
                })
                .collect::<Vec<_>>()
        };
        let wide = rows(72);
        let column = |line: &str, text: &str| line.split_once(text).unwrap().0.width();
        assert_eq!(column(&wide[0], "Current"), column(&wide[1], "Waiting"));
        assert_eq!(column(&wide[0], "Current"), column(&wide[2], "Draft"));
        assert_eq!(
            column(&wide[0], "◆"),
            column(
                &wide[1],
                crate::status_symbols::glyph(crate::status_symbols::WAITING)
            )
        );
        for line in &wide {
            assert!(line.contains("10-09"), "{line}");
        }
        let narrow = rows(25);
        assert!(narrow.iter().all(|line| !line.contains("10-09")));
    }

    #[test]
    fn resume_tree_titles_align_and_time_yields_to_identity() {
        let mut picker = open(json!({
            "currentSessionId": "child",
            "sessions": [
                {"sessionId":"parent","title":"Parent","childCount":1,
                 "lastActivityTime":1760000000000_i64,"running":true,"unreadDescendantCount":12},
                {"sessionId":"child","title":"Child","depth":1,"treeParentId":"parent",
                 "draft":true,"lastActivityTime":1760000000000_i64,"unread":true},
                {"sessionId":"plain","title":"Ordinary","lastActivityTime":1760000000000_i64}
            ]
        }));
        let rows = |picker: &ResumePicker, width| {
            picker
                .render_panel_with(width, false)
                .tracked
                .into_iter()
                .filter_map(|(hit, line)| {
                    matches!(hit, ResumeHitRow::Row(_)).then_some(line.to_string())
                })
                .collect::<Vec<_>>()
        };
        let draft = format!("[{}]", tr(k::RESUME_FLAG_DRAFT));
        for width in [33, 34, 47, 48, 72] {
            let lines = rows(&picker, width);
            let title_column = |line: &str, title: &str| line.split_once(title).unwrap().0.width();
            assert_eq!(title_column(&lines[0], "Parent"), 4, "{lines:?}");
            assert_eq!(title_column(&lines[2], "Ordinary"), 4, "{lines:?}");
            assert_eq!(title_column(&lines[1], "Child"), 7, "{lines:?}");
            assert!(lines[1].contains(&format!("└─ Child {draft}")), "{lines:?}");
            let time_visible = width >= 47;
            assert!(
                lines
                    .iter()
                    .all(|line| line.contains("10-09") == time_visible),
                "{lines:?}"
            );
        }
        picker.handle_key(&key(KeyCode::Up));
        picker.set_cursor_collapsed(true);
        let collapsed = rows(&picker, 40);
        assert_eq!(collapsed.len(), 2, "{collapsed:?}");
        assert!(collapsed[0].starts_with("▎ + Parent"), "{collapsed:?}");
        assert!(collapsed.iter().all(|row| !row.contains("10-09")));
    }

    #[test]
    fn clipped_draft_title_keeps_whole_graphemes_and_its_identity() {
        let picker = open(json!({
            "currentSessionId": "draft",
            "sessions": [{
                "sessionId": "draft",
                "title": "漢e\u{301}👩‍💻語門長題",
                "draft": true, "running": true, "unread": true,
                "lastActivityTime": 1760000000000_i64
            }]
        }));
        let row = picker
            .render_panel_with(26, true)
            .tracked
            .into_iter()
            .find_map(|(hit, line)| matches!(hit, ResumeHitRow::Row(_)).then_some(line.to_string()))
            .unwrap();
        let draft = tr(k::RESUME_FLAG_DRAFT);
        assert!(row.starts_with("▎ 漢e\u{301}👩‍💻"), "{row}");
        assert!(row.contains(&format!("… [{draft}]")), "{row}");
        assert!(row.ends_with("● ◆ !"), "{row}");
        assert_eq!(row.width(), 26, "{row}");
    }

    #[test]
    fn row_time_reads_the_last_activity_time_wire_field() {
        // TS `PickerSession` 只发 `lastActivityTime`（宿主按
        // message 事件折出）。早期草稿里的 `lastMessageAt` 不是契约 —— 读它会让
        // 时间列永远空白、静默退到 createdAt，把「什么时候说过话」读成「什么时候
        // 建的会话」。这条用例同时钉住两个方向。
        let picker = open(json!({
            "sessions": [
                {"sessionId": "live", "title": "有消息",
                 "lastActivityTime": 1789049054270f64,
                 "createdAt": 1700000000000f64},
                {"sessionId": "legacy", "title": "旧键行",
                 "lastMessageAt": 1789049054270f64,
                 "createdAt": 1700000000000f64}
            ],
            "tzOffsetMinutes": -480
        }));
        let text = text_of(&picker);
        let live = line_with(&text, "有消息");
        assert!(
            live.contains("09-10 22:04"),
            "lastActivityTime 必须进时间列: {live}"
        );
        let legacy = line_with(&text, "旧键行");
        assert!(
            !legacy.contains("09-10 22:04"),
            "lastMessageAt 不是合同字段，不得冒充活动时间: {legacy}"
        );
        assert!(
            legacy.contains("11-15 06:13"),
            "没有合同活动时间时回退 createdAt: {legacy}"
        );
        // 详情视图同源：最近消息 = lastActivityTime；创建 = createdAt。
        let details = picker.details_lines(&picker.sessions[0]);
        let details_text = details
            .iter()
            .map(|line| line.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(details_text.contains("2026-09-10 22:04"), "{details_text}");
        assert!(details_text.contains("2023-11-15 06:13"), "{details_text}");
    }

    #[test]
    fn footer_reserves_chrome_space_and_adds_archive_confirmation() {
        let mut picker = open(json!({"sessions":[{"sessionId":"s1"}]}));
        assert_eq!(picker.footer_line_count(), 1);
        picker.handle_key(&ctrl('x'));
        assert_eq!(picker.footer_line_count(), 2);
        assert!(text_of(&picker).contains("再按 Ctrl+X 归档"));
        assert!(!text_of(&picker).contains("再按 y"));
        picker.handle_key(&key(KeyCode::Esc));
        assert_eq!(picker.footer_line_count(), 1);
    }

    #[test]
    fn query_caret_tracks_left_and_right_without_switching_rows() {
        let mut picker = open(json!({"sessions":[{"sessionId":"apple"},{"sessionId":"apricot"}]}));
        picker.handle_key(&key(KeyCode::Char('a')));
        picker.handle_key(&key(KeyCode::Char('p')));
        picker.handle_key(&key(KeyCode::Down));
        let row = picker.selected_session_id();
        picker.handle_key(&key(KeyCode::Left));
        assert!(text_of(&picker).contains("a▌p"));
        picker.handle_key(&key(KeyCode::Right));
        assert!(text_of(&picker).contains("ap▌"));
        assert_eq!(picker.selected_session_id(), row);
    }

    #[test]
    fn status_glyphs_stack_with_the_legend_meaning() {
        crate::status_symbols::set_frame_for_tests(0);
        let picker = open(json!({
            "sessions": [
                {"sessionId": "cur", "title": "当前会话", "running": true, "unread": true},
                {"sessionId": "run", "title": "运行会话", "running": true, "waiting": true},
                {"sessionId": "idle", "title": "空闲会话"}
            ],
            "currentSessionId": "cur"
        }));
        let text = text_of(&picker);
        let current = line_with(&text, "当前会话");
        assert!(current.ends_with("当前会话  ● ◆ !"), "{current}");
        let waiting = line_with(&text, "运行会话");
        assert!(
            waiting.trim_end().ends_with('?') && !waiting.contains('◆') && !waiting.contains('!'),
            "{waiting}"
        );
        let idle = line_with(&text, "空闲会话");
        assert!(idle.trim_end().ends_with("空闲会话"), "{idle}");
    }

    #[test]
    fn resume_columns_align_and_reserve_the_full_unread_count() {
        let picker = open(json!({
            "sessions": [
                {"sessionId":"current", "title":"当前🧪", "running":true, "unread":true,
                 "createdAt":1700000000000.0},
                {"sessionId":"waiting", "title":"确认🧪", "running":true, "waiting":true,
                 "unreadDescendantCount":4294967295u32, "createdAt":1700000000000.0, "pinned":true},
                {"sessionId":"undated", "title":"空白🧪", "parentSession":"waiting"}
            ],
            "currentSessionId":"current"
        }));
        let wide = picker
            .render_lines_at(Some(72))
            .iter()
            .map(|line| line.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        let active = line_with(&wide, "当前🧪");
        let waiting = line_with(&wide, "确认🧪");
        let undated = line_with(&wide, "空白🧪");
        let column = |row: &str, text: &str| row[..row.find(text).unwrap()].width();
        assert_eq!(column(active, "11-"), column(waiting, "11-"));
        assert_eq!(active.width(), 72);
        assert_eq!(column(active, "11-") + TIME_COL_W, 72);
        assert_eq!(waiting.width(), 72);
        assert!(waiting.contains("确认🧪 *"));
        assert_eq!(column(active, "当前🧪"), column(waiting, "确认🧪"));
        assert_eq!(column(active, "当前🧪"), column(undated, "空白🧪"));
        assert!(waiting.contains("!4294967295") && !waiting.contains('◆'));
        assert!(undated.contains("↳") && !undated.contains("11-"));
        let narrow = picker.render_panel_with(26, true);
        let narrow_rows = narrow
            .tracked
            .iter()
            .map(|(_, row)| row.to_string())
            .collect::<Vec<_>>();
        let waiting = narrow_rows
            .iter()
            .find(|row| row.contains("!4294967295"))
            .unwrap();
        assert!(
            waiting.ends_with("? !4294967295") && !waiting.contains("11-") && waiting.width() <= 26,
            "{waiting}"
        );
    }


    #[test]
    fn deep_resume_row_keeps_its_title_and_status_in_one_narrow_line() {
        let picker = open(json!({
            "sessions": [
                {"sessionId":"root", "childCount":1},
                {"sessionId":"child", "depth":1, "treeParentId":"root", "childCount":1},
                {"sessionId":"grandchild", "depth":2, "treeParentId":"child", "childCount":1},
                {"sessionId":"great", "depth":3, "treeParentId":"grandchild", "childCount":1},
                {"sessionId":"deep", "title":"Deep", "depth":4, "treeParentId":"great",
                 "waiting":true, "unreadDescendantCount":4294967295u32}
            ],
            "currentSessionId":"deep"
        }));
        let rendered = picker.render_lines_at(Some(26));
        let text = rendered
            .iter()
            .map(Line::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        let row = line_with(&text, "Deep");
        assert_eq!(row.width(), 26, "{row}");
        assert!(row.ends_with("● ? !4294967295"), "{row}");
    }

    #[test]
    fn detached_fork_keeps_its_marker_when_it_also_has_children() {
        let picker = open(json!({
            "sessions": [
                {"sessionId":"fork", "title":"Fork", "parentSession":"missing-parent", "childCount":1},
                {"sessionId":"leaf", "depth":1, "treeParentId":"fork"}
            ]
        }));
        let text = text_of(&picker);
        let row = line_with(&text, "Fork");
        assert!(row.contains('-') && row.contains('↳'), "{row}");
    }

    #[test]
    fn tree_is_expanded_by_default_and_collapses_with_left() {
        let mut picker = open(json!({
            "sessions": [
                {"sessionId": "root", "title": "父会话", "childCount": 1},
                {"sessionId": "kid", "title": "子会话", "depth": 1, "treeParentId": "root"},
                {"sessionId": "other", "title": "无关会话"}
            ]
        }));
        assert_eq!(picker.row_count(), 3, "默认展开");
        assert_eq!(ids(&picker), vec!["root", "kid", "other"]);
        let expanded = text_of(&picker);
        assert!(expanded.contains("- "), "展开父行标记: {expanded}");
        let kid_row = line_with(&expanded, "子会话");
        assert!(kid_row.contains("└─ 子会话"), "子行按树线缩进: {kid_row}");

        picker.handle_key(&key(KeyCode::Left));
        assert_eq!(picker.row_count(), 2, "折叠隐藏子树");
        assert_eq!(ids(&picker), vec!["root", "other"]);
        let collapsed = text_of(&picker);
        assert!(collapsed.contains("+ "), "折叠标记: {collapsed}");
        let col = |row: &str, needle: &str| row[..row.find(needle).unwrap()].width();
        assert_eq!(
            col(line_with(&expanded, "父会话"), "父会话"),
            col(line_with(&collapsed, "父会话"), "父会话"),
            "折叠子树时父行标题不得横向跳动"
        );
        assert_eq!(
            col(line_with(&expanded, "无关会话"), "无关会话"),
            col(line_with(&collapsed, "无关会话"), "无关会话"),
            "折叠子树时兄弟行标题不得横向跳动"
        );

        picker.handle_key(&key(KeyCode::Right));
        assert_eq!(picker.row_count(), 3, "展开恢复");
        assert_eq!(picker.selected_session_id().as_deref(), Some("root"));

        // 折叠态在同一次打开的重推里保留；重开回默认展开。
        picker.handle_key(&key(KeyCode::Left));
        assert!(picker.collapsed.contains("root"));
        assert_eq!(
            picker.apply_payload(&json!({
                "sessions": [
                    {"sessionId": "root", "title": "父会话", "childCount": 1},
                    {"sessionId": "kid", "title": "子会话", "depth": 1, "treeParentId": "root"}
                ],
                "revision": 9
            })),
            Some(false)
        );
        assert!(picker.collapsed.contains("root"), "重推保留折叠态");
        let reopened = open(json!({
            "sessions": [
                {"sessionId": "root", "title": "父会话", "childCount": 1},
                {"sessionId": "kid", "title": "子会话", "depth": 1, "treeParentId": "root"}
            ]
        }));
        assert!(reopened.collapsed.is_empty(), "重开回默认展开");
    }

    #[test]
    fn filtered_out_parent_demotes_the_child_with_parent_info() {
        let mut picker = open(json!({
            "sessions": [
                {"sessionId": "root", "title": "草稿父会话", "draft": true, "childCount": 1},
                {"sessionId": "kid", "title": "子会话", "depth": 1, "treeParentId": "root",
                 "parentSession": "root", "parentTitle": "草稿父会话"}
            ]
        }));
        assert_eq!(ids(&picker), vec!["kid"]);
        let text = text_of(&picker);
        assert!(!text.contains("草稿父会话"));
        assert!(text.contains("⎇ 父会话 root"), "{text}");
        // 只看草稿 → 父行（草稿）留下，子行被条件排除。
        picker.handle_key(&KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL));
        assert_eq!(ids(&picker), vec!["root"]);
        // 反向：未读条件把父行筛掉、子行（未读）保留 —— 子行降根不悬空。
        let mut picker = open(json!({
            "sessions": [
                {"sessionId": "root", "title": "父会话", "childCount": 1},
                {"sessionId": "kid", "title": "子会话", "depth": 1, "treeParentId": "root",
                 "parentSession": "root", "parentTitle": "父会话", "unread": true}
            ]
        }));
        picker.handle_key(&KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert_eq!(ids(&picker), vec!["kid"], "父行被条件筛掉，子行保留");
        let text = text_of(&picker);
        // 行按血缘尾巴定位（聚焦条件的提示行里也有「子会话」字样）。
        let kid = line_with(&text, "⎇ 父会话 父会话 (root)");
        assert!(!kid.contains("└─ "), "父行缺失时子行不悬空缩进: {kid}");
        assert!(
            kid.contains("⎇ 父会话 父会话 (root)"),
            "保留父子信息: {kid}"
        );
    }

    #[test]
    fn lineage_tail_prefers_parent_title_and_falls_back_to_parent_id() {
        let titled = open(json!({
            "sessions": [{"sessionId": "s1", "title": "子会话", "parentSession": "p0"},
                         {"sessionId": "p0", "title": "父标题"}]
        }));
        let tail = titled.lineage_tail(&titled.sessions[0], &titled.scoped_lineage_rows());
        assert_eq!(
            tail,
            Some(("⎇ 父会话 父标题 (p0)".into(), "⎇ 父会话 p0".into()))
        );
        let bare = open(json!({"sessions": [{"sessionId": "s1", "parentSession": "p0"}]}));
        assert_eq!(
            bare.lineage_tail(&bare.sessions[0], &bare.scoped_lineage_rows())
                .map(|(full, _)| full),
            Some("⎇ 父会话 p0".into())
        );
        let root = open(json!({"sessions": [{"sessionId": "s1"}]}));
        assert!(
            root.lineage_tail(&root.sessions[0], &root.scoped_lineage_rows())
                .is_none()
        );
    }

    #[test]
    fn detached_lineage_reserves_its_short_id_with_long_wide_titles() {
        let picker = open(json!({
            "sessions": [
                {"sessionId": "child", "title": "分支标题很长也要保留房间 👩‍💻", "parentSession": "source-id-long", "pinned": true},
                {"sessionId": "source-id-long", "title": "这是一个非常长的父标题带有宽字符 🧪"}
            ]
        }));
        let render = picker.render_panel_with(54, false);
        let line = &render
            .tracked
            .iter()
            .find(|(hit, _)| *hit == ResumeHitRow::Row(0))
            .unwrap()
            .1;
        let text = line.to_string();
        assert!(
            text.contains('↳') && text.contains("父会话 source-i"),
            "{text}"
        );
        assert!(
            text.contains("分支") && !text.contains("很长的父标题"),
            "{text}"
        );
        assert_eq!(line.width(), 54);
    }

    #[test]
    fn separated_forks_keep_lineage_labels_and_exact_id_actions() {
        let child = "session-cccccccc-0000-0000-0000-000000000000";
        let parent = "session-aaaaaaaa-0000-0000-0000-000000000000";
        let mut picker = open(json!({
            "sessions":[
                {"sessionId":child, "title":"同名", "pinned":true, "parentSession":parent,
                 "inCurrentProject":true},
                {"sessionId":"draft", "title":"中间草稿", "draft":true, "inCurrentProject":true},
                {"sessionId":"unrelated", "title":"同名", "inCurrentProject":true},
                {"sessionId":parent, "title":"同名", "inCurrentProject":true},
                {"sessionId":"grandchild", "title":"孙", "parentSession":child,
                 "inCurrentProject":true},
                {"sessionId":"foreign", "title":"外部父标题", "inCurrentProject":false},
                {"sessionId":"orphan", "title":"无可见父", "parentSession":"foreign",
                 "parentTitle":"外部父标题", "inCurrentProject":true}
            ],
            "projectScopeAvailable":true
        }));
        let text = text_of(&picker);
        assert!(line_with(&text, "(aaaaaaaa)").contains("↳"));
        assert!(!text.contains("外部父标题"), "{text}");
        assert!(line_with(&text, "无可见父").contains("foreign"));

        assert!(picker.restore_cursor_by_id(parent));
        let text = text_of(&picker);
        assert!(line_with(&text, "(aaaaaaaa)").contains('↳'));
        assert!(!text.contains('•'), "{text}");

        assert!(picker.restore_cursor_by_id(child));
        picker.handle_paste("同名");
        assert_eq!(ids(&picker), [child, "unrelated", parent]);
        assert_eq!(picker.selected_session_id().as_deref(), Some(child));
        let text = text_of(&picker);
        assert!(line_with(&text, "(aaaaaaaa)").contains("↳"));
        assert!(!text.contains('•'), "{text}");

        let pin = picker.handle_key(&ctrl('t')).expect("pin fork");
        assert_eq!(pin.r#type, "resume-toggle-pin");
        assert_eq!(pin.session_id.as_deref(), Some(child));
        assert!(picker.handle_key(&ctrl('x')).is_none());
        let archive = picker.handle_key(&ctrl('x')).expect("archive fork");
        assert_eq!(archive.r#type, "resume-archive");
        assert_eq!(archive.session_id.as_deref(), Some(child));
        let restore = picker
            .handle_key(&key(KeyCode::Enter))
            .expect("resume fork");
        assert_eq!(restore.r#type, "resume-apply");
        assert_eq!(restore.session_id.as_deref(), Some(child));
    }


    #[test]
    fn location_archive_and_conditions_compose_with_search() {
        let payload = json!({
            "sessions": [
                {"sessionId": "a", "title": "甲 这里有", "cwd": "/work/a", "unread": true,
                 "inCurrentProject": true, "inCurrentWorktree": true, "lastActivityTime": 3000.0},
                {"sessionId": "b", "title": "乙 草稿", "cwd": "/work/b", "draft": true,
                 "inCurrentProject": true, "inCurrentWorktree": false, "lastActivityTime": 2000.0},
                {"sessionId": "c", "title": "丙 已归档", "cwd": "/work/a", "archived": true,
                 "inCurrentProject": false, "inCurrentWorktree": false, "lastActivityTime": 1000.0}
            ],
            "projectScopeAvailable": true,
            "worktreeScopeAvailable": true
        });
        let mut picker = open(payload);
        assert_eq!(
            picker.location,
            ResumeLocation::CurrentProject,
            "默认当前项目"
        );
        assert_eq!(ids(&picker), vec!["a"], "当前项目 + 未归档");
        picker.handle_key(&key(KeyCode::Tab));
        assert_eq!(picker.location, ResumeLocation::CurrentWorktree);
        assert_eq!(ids(&picker), vec!["a"], "位置=当前工作树");
        picker.handle_key(&key(KeyCode::Tab));
        assert_eq!(picker.location, ResumeLocation::All);
        assert_eq!(ids(&picker), vec!["a"], "位置=全部仍隐藏非当前草稿");
        picker.handle_key(&KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert_eq!(picker.condition, ResumeCondition::Unread);
        assert_eq!(ids(&picker), vec!["a"], "条件=未读");
        picker.handle_key(&KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        picker.handle_key(&KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL));
        assert_eq!(picker.condition, ResumeCondition::Draft);
        assert_eq!(ids(&picker), vec!["b"], "条件=草稿");
        picker.handle_key(&KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL));
        picker.handle_key(&key(KeyCode::Tab));
        assert_eq!(picker.archive_view, ResumeArchiveView::Archived);
        assert_eq!(ids(&picker), vec!["c"], "归档=已归档");
        // 搜索叠加在三组滤镜之上。

        for c in "丙".chars() {
            picker.handle_key(&key(KeyCode::Char(c)));
        }
        assert_eq!(ids(&picker), vec!["c"], "搜索叠加滤镜");
        assert_eq!(picker.selected_session_id().as_deref(), Some("c"));
    }

    #[test]
    fn missing_scope_flags_start_in_all_without_guessing_membership() {
        let mut picker = open(json!({"sessions":[{"sessionId":"x"},{"sessionId":"y"}]}));
        assert_eq!(ids(&picker), ["x", "y"]);
        picker.handle_key(&key(KeyCode::BackTab));
        assert!(ids(&picker).is_empty());
        assert_eq!(picker.active_scope(), 1);
        picker.handle_key(&key(KeyCode::Tab));
        assert_eq!(ids(&picker), ["x", "y"]);
    }

    #[test]
    fn filters_keep_the_cursor_on_its_row_when_it_survives() {
        let mut picker = open(json!({
            "sessions": [
                {"sessionId": "a", "title": "甲", "unread": true},
                {"sessionId": "b", "title": "乙"},
                {"sessionId": "c", "title": "丙", "unread": true}
            ]
        }));
        picker.handle_key(&key(KeyCode::Down));
        picker.handle_key(&key(KeyCode::Down));
        assert_eq!(picker.selected_session_id().as_deref(), Some("c"));
        picker.handle_key(&KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert_eq!(
            picker.selected_session_id().as_deref(),
            Some("c"),
            "按 id 回定位"
        );
        assert_eq!(picker.cursor, 1);
        picker.handle_key(&KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert_eq!(picker.selected_session_id().as_deref(), Some("c"));
    }

    #[test]
    fn search_flattens_the_tree_and_clearing_restores_it() {
        let mut picker = open(json!({
            "sessions": [
                {"sessionId": "root", "title": "父会话", "childCount": 1},
                {"sessionId": "kid", "title": "子会话", "depth": 1, "treeParentId": "root",
                 "parentSession": "root", "parentTitle": "父会话"}
            ]
        }));

        picker.handle_key(&key(KeyCode::Char('子')));
        assert_eq!(ids(&picker), vec!["kid"], "搜索平铺只留匹配行");
        let text = text_of(&picker);
        assert!(!text.contains("└─ "), "平铺不缩进: {text}");
        assert!(
            text.contains("⎇ 父会话 父会话 (root)"),
            "平铺行保留父信息: {text}"
        );
        picker.handle_key(&key(KeyCode::Esc));
        assert_eq!(picker.row_count(), 2, "清空查询恢复树");
    }


    #[test]
    fn archive_view_restores_in_one_step_with_tokens() {
        let mut picker = open(
            json!({"snapshotId":7,"revision":2,"sessions":[{"sessionId":"live"},{"sessionId":"gone","archived":true}]}),
        );
        assert_eq!(ids(&picker), ["live"]);
        assert!(picker.handle_key(&ctrl('r')).is_none());
        picker.handle_key(&key(KeyCode::Tab));
        assert_eq!(ids(&picker), ["gone"]);
        let action = picker.handle_key(&ctrl('r')).unwrap();
        assert_eq!(action.r#type, "resume-unarchive");
        assert_eq!(action.session_id.as_deref(), Some("gone"));
        assert_eq!(action.snapshot_id, Some(7));
        assert_eq!(action.revision, Some(2));
        assert!(!picker.closed);
    }

    #[test]
    fn archive_is_two_step_and_refuses_drafts_and_the_current_row() {
        let mut picker = open(json!({
            "sessions": [
                {"sessionId": "plain", "title": "普通"},
                {"sessionId": "drafty", "title": "草稿", "draft": true}
            ],
            "revision": 3
        }));
        assert!(
            picker
                .handle_key(&KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL))
                .is_none()
        );
        assert_eq!(picker.archive_confirm.as_deref(), Some("plain"));
        assert!(text_of(&picker).contains("再按 Ctrl+X 归档"));
        let action = picker
            .handle_key(&ctrl('x'))
            .expect("second Ctrl+X confirms archive");
        assert_eq!(action.r#type, "resume-archive");
        assert_eq!(action.session_id.as_deref(), Some("plain"));
        assert_eq!(action.revision, Some(3));
        assert_eq!(picker.archive_confirm, None);
        assert!(!picker.closed);

        // 草稿行：本地拒绝 + 明确说明，零 wire action。
        picker.handle_key(&ctrl('d'));
        assert_eq!(picker.selected_session_id().as_deref(), Some("drafty"));
        assert!(
            picker
                .handle_key(&KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL))
                .is_none()
        );
        assert!(picker.archive_confirm.is_none());
        assert!(picker.notice.as_deref().unwrap_or("").contains("不能归档"));

        // 当前行：同样本地拒绝。
        let mut current = open(json!({
            "sessions": [{"sessionId": "cur", "title": "当前"}, {"sessionId": "other"}],
            "currentSessionId": "cur"
        }));
        current.handle_key(&key(KeyCode::Up));
        assert_eq!(current.selected_session_id().as_deref(), Some("cur"));
        assert!(
            current
                .handle_key(&KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL))
                .is_none()
        );
        assert!(current.archive_confirm.is_none());
        assert!(current.notice.as_deref().unwrap_or("").contains("不能归档"));
    }

    #[test]
    fn archive_confirmation_owns_filter_search_and_outside_clicks_until_escape() {
        let mut picker =
            open(json!({"sessions":[{"sessionId":"live"},{"sessionId":"gone","archived":true}]}));
        picker.handle_key(&ctrl('x'));
        for k in [key(KeyCode::Tab), ctrl('r'), key(KeyCode::Char('a'))] {
            assert!(picker.handle_key(&k).is_none());
        }
        assert!(picker.handle_paste("ignored").is_none());
        assert!(picker.outside_close().is_none());
        assert_eq!(picker.archive_confirm.as_deref(), Some("live"));
        assert!(picker.query.is_empty());
        picker.handle_key(&key(KeyCode::Esc));
        picker.handle_key(&key(KeyCode::Tab));
        assert_eq!(picker.archive_view, ResumeArchiveView::Archived);
        assert!(!picker.closed);
    }

    #[test]
    fn ctrl_t_unpins_an_existing_draft_pin() {
        let mut picker = open(json!({
            "sessions": [
                {"sessionId": "old", "draft": true, "pinned": true},
                {"sessionId": "plain", "draft": false}
            ],
            "snapshotId": 7,
            "revision": 11
        }));
        assert_eq!(picker.selected_session_id().as_deref(), Some("plain"));
        picker.handle_key(&ctrl('d'));
        assert_eq!(picker.selected_session_id().as_deref(), Some("old"));
        let action = picker.handle_key(&ctrl('t')).expect("Ctrl+T unpins");
        assert_eq!(action.r#type, "resume-unpin");
        assert_eq!(action.session_id.as_deref(), Some("old"));
        assert_eq!(action.snapshot_id, Some(7));
        assert_eq!(action.revision, Some(11));
    }

    #[test]
    fn ctrl_t_emits_toggle_pin_and_refuses_locally() {
        let mut picker = open(json!({
            "sessions": [
                {"sessionId": "plain", "title": "普通"},
                {"sessionId": "drafty", "title": "草稿", "draft": true},
                {"sessionId": "gone", "archived": true}
            ],
            "revision": 11
        }));
        let action = picker.handle_key(&ctrl('t')).expect("Ctrl+T emits");
        assert_eq!(action.r#type, "resume-toggle-pin");
        assert_eq!(action.session_id.as_deref(), Some("plain"));
        assert_eq!(action.revision, Some(11));
        let encoded = serde_json::to_value(&action).unwrap();
        assert_eq!(encoded["type"], "resume-toggle-pin");

        picker.handle_key(&ctrl('d'));
        assert_eq!(picker.selected_session_id().as_deref(), Some("drafty"));
        assert!(picker.handle_key(&ctrl('t')).is_none(), "草稿行零动作");
        assert!(
            picker
                .notice
                .as_deref()
                .unwrap_or("")
                .contains("草稿会话不能置顶")
        );

        picker.handle_key(&ctrl('d'));
        picker.handle_key(&key(KeyCode::Tab));
        assert_eq!(picker.selected_session_id().as_deref(), Some("gone"));
        assert!(picker.handle_key(&ctrl('t')).is_none(), "归档行零动作");
        assert!(
            picker
                .notice
                .as_deref()
                .unwrap_or("")
                .contains("已归档会话不能置顶")
        );

        // 空列表：中性提示，零动作。
        picker.handle_key(&key(KeyCode::Tab));

        for _ in 0..3 {
            picker.handle_key(&key(KeyCode::Char('z')));
        }
        assert_eq!(picker.row_count(), 0);
        assert!(picker.handle_key(&ctrl('t')).is_none());
        assert!(
            picker
                .notice
                .as_deref()
                .unwrap_or("")
                .contains("没有可置顶的会话")
        );
    }

    #[test]
    fn selection_does_not_stop_literal_search() {
        let mut picker = open(json!({"sessions":[{"sessionId":"s1"},{"sessionId":"s2"}]}));
        picker.handle_key(&key(KeyCode::Char('s')));
        picker.handle_key(&key(KeyCode::Down));
        for c in "cpaudxvrlhif".chars() {
            picker.handle_key(&key(KeyCode::Char(c)));
        }
        assert_eq!(picker.query.text(), "scpaudxvrlhif");
        assert!(!picker.closed);
    }


    #[test]
    fn current_row_has_status_glyph_and_enter_only_closes() {
        crate::status_symbols::set_frame_for_tests(0);
        let base = |running: bool| {
            let mut payload = json!({
                "sessions": [
                    {"sessionId": "cur", "title": "当前会话", "lastOpenedAt": 900.0},
                    {"sessionId": "other", "title": "别的会话", "lastOpenedAt": 100.0}
                ],
                "currentSessionId": "cur",
                "snapshotId": 5,
                "revision": 7
            });
            if running {
                payload["sessions"][0]["running"] = json!(true);
            }
            open(payload)
        };
        let mut picker = base(true);
        let text = text_of(&picker);
        let current = line_with(&text, "当前会话");
        assert!(current.contains('●'), "当前行 `●`: {current}");
        assert!(current.contains('◆'), "运行菱形: {current}");
        assert!(!text.contains("[当前]"), "方括号徽标已退役: {text}");
        let other = line_with(&text, "别的会话");
        assert!(!other.contains('●'), "`●` 只挂当前行: {other}");

        // 用户批准：初始高亮就是当前会话行。
        assert_eq!(
            picker.selected_session_id().as_deref(),
            Some("cur"),
            "初始光标落当前会话"
        );
        // Enter 当前会话只关闭面板、绝不发 `resume-apply`（不重载同一会话）。
        let action = picker
            .handle_key(&key(KeyCode::Enter))
            .expect("Enter on the current row emits a close");
        assert_eq!(action.r#type, "resume-close");
        assert_eq!(action.snapshot_id, Some(5));
        assert_eq!(action.revision, Some(7));
        assert!(picker.closed);

        let idle = text_of(&base(false));
        assert!(
            !line_with(&idle, "当前会话").contains('◆'),
            "未运行不伪造 ◆"
        );
    }

    #[test]
    fn only_the_current_draft_survives_the_default_filter_and_keeps_focus() {
        let mut picker = open(json!({
            "currentSessionId": "here",
            "sessions": [
                {"sessionId":"early","draft":true,"pinned":true,"unread":true},
                {"sessionId":"normal","pinned":true},
                {"sessionId":"here","draft":true},
                {"sessionId":"old","title":"Old shell","draft":true},
                {"sessionId":"child","depth":1,"treeParentId":"old","parentSession":"old"}
            ]
        }));
        assert_eq!(ids(&picker), ["normal", "here", "child"]);
        assert_eq!(picker.selected_session_id().as_deref(), Some("here"));
        assert!(!text_of(&picker).contains("Old shell"));
        picker.handle_key(&ctrl('d'));
        assert_eq!(ids(&picker), ["early", "here", "old"]);
        assert_eq!(picker.selected_session_id().as_deref(), Some("here"));
        picker.handle_key(&ctrl('d'));
        assert_eq!(picker.selected_session_id().as_deref(), Some("here"));
        assert_eq!(
            picker.handle_key(&key(KeyCode::Enter)).unwrap().r#type,
            "resume-close"
        );
    }

    #[test]
    fn neither_title_nor_remote_hit_can_reveal_a_hidden_draft_until_ctrl_d() {
        let mut picker = open(json!({
            "snapshotId": 7, "revision": 4,
            "sessions": [
                {"sessionId":"old","title":"needle","draft":true},
                {"sessionId":"remote","draft":true},
                {"sessionId":"outside","draft":true,"archived":true}
            ]
        }));
        for c in "needle".chars() {
            picker.handle_key(&key(KeyCode::Char(c)));
        }
        assert!(push_search(
            &mut picker,
            &json!({
                "query":"needle", "snapshotId":7, "revision":4,
                "items":[{"sessionId":"remote","snippet":"needle"}]
            })
        ));
        assert!(ids(&picker).is_empty());
        assert!(picker.handle_key(&key(KeyCode::Enter)).is_none());
        let action = picker.handle_key(&ctrl('d')).unwrap();
        assert_eq!(
            action.search_scope.unwrap().include_session_ids,
            ["old", "remote"]
        );
        assert_eq!(ids(&picker), ["old"]);
        assert!(push_search(
            &mut picker,
            &json!({
                "query":"needle", "revision":4, "items":[{"sessionId":"remote"}]
            })
        ));
        assert_eq!(ids(&picker), ["old", "remote"]);
        let action = picker.handle_key(&key(KeyCode::Enter)).unwrap();
        assert_eq!(action.r#type, "resume-apply");
        assert_eq!(action.session_id.as_deref(), Some("old"));
        assert_eq!(action.snapshot_id, Some(7));
        assert_eq!(action.revision, Some(4));
    }

    #[test]
    fn unknown_verdict_is_visible_but_cannot_be_pinned_or_archived() {
        let mut picker = ResumePicker::from_payload(&json!({
            "sessions": [{"sessionId":"unknown","title":"待核对"}]
        }))
        .unwrap();
        assert_eq!(ids(&picker), ["unknown"]);
        assert!(line_with(&text_of(&picker), "待核对").contains("状态未知"));
        assert!(picker.handle_key(&ctrl('t')).is_none());
        assert!(picker.handle_key(&ctrl('x')).is_none());
        assert!(picker.archive_confirm.is_none());
        picker.handle_key(&ctrl('d'));
        assert!(ids(&picker).is_empty());
    }

    #[test]
    fn a_newly_hidden_row_releases_confirmation_and_focus() {
        let mut picker = open(json!({
            "revision":1, "frameRevision":1,
            "sessions":[{"sessionId":"first"},{"sessionId":"second"}]
        }));
        picker.handle_key(&ctrl('x'));
        assert_eq!(picker.archive_confirm.as_deref(), Some("first"));
        picker
            .apply_payload(&json!({
                "revision":1, "frameRevision":2,
                "sessions":[{"sessionId":"first","draft":true},{"sessionId":"second","draft":false}]
            }))
            .unwrap();
        assert_eq!(picker.selected_session_id().as_deref(), Some("second"));
        assert!(picker.archive_confirm.is_none());
        assert!(picker.handle_key(&ctrl('x')).is_none());
        assert_eq!(picker.archive_confirm.as_deref(), Some("second"));
    }

    #[test]
    fn archived_draft_is_restorable_only_in_the_explicit_draft_filter() {
        let mut picker = open(json!({
            "sessions":[{"sessionId":"plain"},{"sessionId":"old","archived":true,"draft":true}]
        }));
        picker.handle_key(&key(KeyCode::Tab));
        assert!(ids(&picker).is_empty());
        picker.handle_key(&ctrl('d'));
        assert_eq!(ids(&picker), ["old"]);
        let action = picker.handle_key(&ctrl('r')).unwrap();
        assert_eq!(action.r#type, "resume-unarchive");
        assert_eq!(action.session_id.as_deref(), Some("old"));
    }

    #[test]
    fn initial_cursor_only_prefers_the_current_session_else_the_first_visible_row() {
        // 当前会话在可见行里 → 初始高亮它（不论它排在哪）。
        let picker = open(json!({
            "sessions": [
                {"sessionId": "root-a", "childCount": 1},
                {"sessionId": "child-a", "depth": 1, "treeParentId": "root-a"},
                {"sessionId": "cur", "depth": 0}
            ],
            "currentSessionId": "cur"
        }));
        assert_eq!(
            picker.selected_session_id().as_deref(),
            Some("cur"),
            "当前会话优先"
        );
        // 没有当前会话 → 严格第一条可见行，**不**额外优先别的草稿。
        let picker = open(json!({
            "sessions": [
                {"sessionId": "older"},
                {"sessionId": "draft-1", "draft": true},
                {"sessionId": "draft-2", "draft": true}
            ]
        }));
        assert_eq!(
            picker.selected_session_id().as_deref(),
            Some("older"),
            "无当前会话时落第一条可见行（不挑草稿）"
        );
        // 当前会话被筛选隐掉 → 严格选结果第一条（不改变行序）。
        let picker = open(json!({
            "sessions": [
                {"sessionId": "plain"},
                {"sessionId": "cur", "archived": true}
            ],
            "currentSessionId": "cur"
        }));
        assert_eq!(picker.selected_session_id().as_deref(), Some("plain"));
        assert_eq!(ids(&picker), vec!["plain"]);
    }

    #[test]
    fn payload_order_is_the_display_order_and_background_refresh_keeps_it() {
        let mut picker = open(json!({
            "sessions": [
                {"sessionId": "pin-1", "title": "顶一", "pinned": true},
                {"sessionId": "mid", "title": "中"},
                {"sessionId": "plain", "title": "普通"}
            ]
        }));
        assert_eq!(ids(&picker), vec!["pin-1", "mid", "plain"]);
        // 后台刷新（同一动作 revision、更高的 frameRevision）：TS 已按打开快照
        // 保持相对序，Rust 原样采用并按 id 回定位光标 —— 不冻结、不重排，
        // 排序的唯一职责在 TS（`assembleSessionListRows` + 快照序合并）。
        picker.handle_key(&key(KeyCode::Down));
        assert_eq!(picker.selected_session_id().as_deref(), Some("mid"));
        assert_eq!(
            picker.apply_payload(&json!({
                "sessions": [
                    {"sessionId": "pin-1", "title": "顶一（新标题）", "pinned": true},
                    {"sessionId": "mid", "title": "中"},
                    {"sessionId": "plain", "title": "普通"},
                    {"sessionId": "new", "title": "新会话"}
                ],
                "revision": 1,
                "frameRevision": 2
            })),
            Some(false)
        );
        assert_eq!(
            ids(&picker),
            vec!["pin-1", "mid", "plain", "new"],
            "载荷序 = 展示序（后台刷新由 TS 保持打开快照序，新行在尾部）"
        );
        assert_eq!(
            picker.selected_session_id().as_deref(),
            Some("mid"),
            "后台刷新按 session id 保持选中"
        );
        let text = text_of(&picker);
        assert!(text.contains("顶一（新标题）"), "后台刷新更新标题: {text}");
    }

    #[test]
    fn pin_store_change_adopts_fresh_payload_order() {
        let mut picker = open(json!({
            "sessions": [
                {"sessionId": "a", "title": "甲"},
                {"sessionId": "b", "title": "乙"},
                {"sessionId": "c", "title": "丙"}
            ],
            "revision": 1,
            "frameRevision": 1
        }));
        assert_eq!(ids(&picker), vec!["a", "b", "c"]);
        // TS 发现宿主 pin 集变化后采用新序（C 最新置顶在前）；Rust 原样采用。
        picker.apply_payload(&json!({
            "sessions": [
                {"sessionId": "c", "title": "丙", "pinned": true},
                {"sessionId": "a", "title": "甲"},
                {"sessionId": "b", "title": "乙"}
            ],
            "revision": 1,
            "frameRevision": 2
        }));
        assert_eq!(ids(&picker), vec!["c", "a", "b"], "置顶立即浮顶");
        assert_eq!(picker.selected_session_id().as_deref(), Some("a"));
        let text = text_of(&picker);
        let row = line_with(&text, "丙");
        assert!(row.contains("丙 *"), "{row}");
    }

    #[test]
    fn background_refresh_keeps_search_results_until_the_action_revision_moves() {
        let mut picker = open(json!({
            "sessions": [
                {"sessionId": "s1", "title": "会话一"},
                {"sessionId": "s2", "title": "会话二"}
            ],
            "revision": 1,
            "frameRevision": 1
        }));

        picker.handle_key(&key(KeyCode::Char('a')));
        picker.handle_key(&key(KeyCode::Char('b')));
        assert_eq!(picker.query.text(), "ab");
        assert!(push_search(
            &mut picker,
            &json!({
                "query": "ab",
                "revision": 1,
                "items": [{"sessionId": "s1", "snippet": "命中片段"}]
            })
        ));
        assert!(picker.remote_hits.contains_key("s1"));
        // 后台刷新（动作 revision 不变、帧 revision 推进）：远端结果属于同一
        // 查询/令牌，保留而不是清空；也不需要重发搜索。
        assert_eq!(
            picker.apply_payload(&json!({
                "sessions": [
                    {"sessionId": "s1", "title": "会话一（新）"},
                    {"sessionId": "s2", "title": "会话二"}
                ],
                "revision": 1,
                "frameRevision": 2
            })),
            Some(false)
        );
        assert!(
            picker.remote_hits.contains_key("s1"),
            "后台刷新保留搜索命中"
        );
        assert_eq!(
            picker
                .sessions
                .iter()
                .find(|row| row.session_id == "s1")
                .and_then(|row| picker.row_snippet(row)),
            Some("命中片段")
        );
        // 用户动作重推推进 revision：旧结果作废，并要求按新 revision 重发搜索。
        assert_eq!(
            picker.apply_payload(&json!({
                "sessions": [
                    {"sessionId": "s1", "title": "会话一（新）"},
                    {"sessionId": "s2", "title": "会话二"}
                ],
                "revision": 2,
                "frameRevision": 3,
                "notice": "已置顶 s1"
            })),
            Some(true)
        );
        assert!(
            picker.remote_hits.is_empty(),
            "动作重推作废旧搜索令牌的结果"
        );
    }

    #[test]
    fn background_refresh_keeps_the_action_notice_until_it_is_replaced() {
        let mut picker = open(json!({
            "sessions": [{"sessionId": "s1", "title": "会话一"}],
            "revision": 1,
            "frameRevision": 1,
            "notice": "已置顶 s1"
        }));
        assert_eq!(picker.notice.as_deref(), Some("已置顶 s1"));
        // 后台刷新（无 notice 键）：动作反馈不能被 0.5s 后的活动刷新吞掉。
        picker.apply_payload(&json!({
            "sessions": [{"sessionId": "s1", "title": "会话一"}],
            "revision": 1,
            "frameRevision": 2
        }));
        assert_eq!(
            picker.notice.as_deref(),
            Some("已置顶 s1"),
            "后台刷新保留动作反馈"
        );
        // 载荷显式带（空）notice 才是清除路径。
        picker.apply_payload(&json!({
            "sessions": [{"sessionId": "s1", "title": "会话一"}],
            "revision": 1,
            "frameRevision": 3,
            "notice": ""
        }));
        assert_eq!(picker.notice, None, "显式 notice 键替换/清空反馈");
    }

    #[test]
    fn vanished_selection_falls_back_to_the_nearest_old_neighbour() {
        let mut picker = open(json!({
            "sessions": [
                {"sessionId": "a", "title": "甲"},
                {"sessionId": "b", "title": "乙"},
                {"sessionId": "c", "title": "丙"},
                {"sessionId": "d", "title": "丁"}
            ],
            "revision": 1,
            "frameRevision": 1
        }));
        picker.handle_key(&key(KeyCode::Down));
        picker.handle_key(&key(KeyCode::Down));
        assert_eq!(picker.selected_session_id().as_deref(), Some("c"));
        // c 消失：优先选旧序里的下一行 d（阅读方向），而不是行号 clamp 到的 d?
        picker.apply_payload(&json!({
            "sessions": [
                {"sessionId": "a", "title": "甲"},
                {"sessionId": "b", "title": "乙"},
                {"sessionId": "d", "title": "丁"}
            ],
            "revision": 1,
            "frameRevision": 2
        }));
        assert_eq!(picker.selected_session_id().as_deref(), Some("d"));
        // 末尾行消失：回落到前一行 b。
        picker.handle_key(&key(KeyCode::Down));
        assert_eq!(picker.selected_session_id().as_deref(), Some("d"));
        picker.apply_payload(&json!({
            "sessions": [
                {"sessionId": "a", "title": "甲"},
                {"sessionId": "b", "title": "乙"}
            ],
            "revision": 1,
            "frameRevision": 3
        }));
        assert_eq!(picker.selected_session_id().as_deref(), Some("b"));
    }

    #[test]
    fn arrow_keys_clamp_at_both_ends() {
        let mut picker = open(json!({
            "sessions": [{"sessionId": "s0"}, {"sessionId": "s1"}, {"sessionId": "s2"}]
        }));
        assert!(picker.handle_key(&key(KeyCode::Up)).is_none());
        assert_eq!(picker.cursor, 0);
        picker.handle_key(&key(KeyCode::Down));
        picker.handle_key(&key(KeyCode::Down));
        assert_eq!(picker.cursor, 2);
        picker.handle_key(&key(KeyCode::Down));
        assert_eq!(picker.cursor, 2, "末行不环回");
        picker.handle_key(&key(KeyCode::Up));
        assert_eq!(picker.cursor, 1);
    }


    #[test]
    fn workspace_details_require_the_live_row_scope_and_open_request() {
        let mut picker = open(json!({
            "sessions": [{"sessionId": "target", "cwd": "/header"}],
            "snapshotId": 4, "revision": 7
        }));
        let request = picker.handle_key(&ctrl('o')).unwrap();
        assert_eq!(request.r#type, "resume-workspace");
        assert_eq!(request.scope.as_deref(), Some("describe"));
        let reply = json!({
            "requestId": request.request_id, "snapshotId": 4, "revision": 7, "scopeRevision": 0,
            "session": {
                "sessionId": "target", "binding": "bound", "workspaceId": "ws-42",
                "workspaceName": "Shop", "mainDirectory": "/main",
                "startDirectory": "/header", "workingDirectory": "/current"
            }
        });
        for key in ["snapshotId", "revision", "scopeRevision", "requestId"] {
            let mut stale = reply.clone();
            stale[key] = json!(88);
            picker.apply_workspace(&stale);
            assert!(picker.location_detail.is_none());
        }
        let mut wrong = reply.clone();
        wrong["session"]["sessionId"] = json!("other");
        picker.apply_workspace(&wrong);
        assert!(picker.location_detail.is_none());
        picker.apply_workspace(&reply);
        let text = text_of(&picker);
        for value in ["ws-42", "Shop", "/main", "/header", "/current"] {
            assert!(text.contains(value), "{text}");
        }
        let action = picker.handle_key(&key(KeyCode::Char('w'))).unwrap();
        assert_eq!(action.scope.as_deref(), Some("open"));
        assert_eq!(action.request_id, request.request_id);
        assert_eq!(action.session_id.as_deref(), Some("target"));
        picker.handle_key(&key(KeyCode::Esc));
        picker.handle_key(&ctrl('o'));
        picker.apply_workspace(&reply);
        assert!(picker.location_detail.is_none());
    }

    #[test]
    fn details_view_shows_full_fields_and_copies_them() {
        let mut picker = open(json!({
            "sessions": [{
                "sessionId": "s1",
                "title": "一个很长很长的完整标题",
                "cwd": "/work/very/deep/path",
                "createdAt": 1700000000000f64,
                "lastActivityTime": 1789049054270f64,
                "parentSession": "p0",
                "parentTitle": "父会话"
            }, {"sessionId": "p0", "title": "父会话"}],
            "tzOffsetMinutes": -480,
            "revision": 4
        }));
        assert!(
            picker
                .handle_key(&KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL))
                .is_none()
        );
        assert_eq!(picker.details.as_deref(), Some("s1"));
        let text = text_of(&picker);
        for needle in [
            "会话详情",
            "一个很长很长的完整标题",
            "/work/very/deep/path",
            "s1",
            "2023-11-15 06:13",
            "2026-09-10 22:04",
            "父会话 (p0)",
        ] {
            assert!(text.contains(needle), "details must show {needle}: {text}");
        }
        // 详情里看不到光标行：Ctrl+T 不得对隐藏行发起置顶。
        assert!(picker.handle_key(&ctrl('t')).is_none());
        assert!(picker.details.is_some());
        let action = picker.handle_key(&ctrl('y')).expect("Ctrl+Y copies the ID");
        assert_eq!(action.r#type, "copy");
        assert_eq!(action.scope.as_deref(), Some("Session ID"));
        assert_eq!(action.text.as_deref(), Some("s1"));
        // Esc 返回列表（面板不关）。
        assert!(picker.handle_key(&key(KeyCode::Esc)).is_none());
        assert!(picker.details.is_none() && !picker.closed);
        assert!(
            picker.handle_key(&key(KeyCode::Esc)).is_some(),
            "再次 Esc 关闭面板"
        );
    }


    #[test]
    fn location_cycles_project_worktree_and_all_by_payload_flags() {
        let mut picker = open(json!({
            "sessions": [
                {"sessionId": "a", "cwd": "/w/a", "inCurrentProject": true,
                 "inCurrentWorktree": true, "lastActivityTime": 300.0},
                {"sessionId": "b", "cwd": "/w/a/sub", "inCurrentProject": true,
                 "inCurrentWorktree": true, "lastActivityTime": 200.0},
                {"sessionId": "c", "cwd": "/w/other", "inCurrentProject": true,
                 "inCurrentWorktree": false, "lastActivityTime": 100.0},
                {"sessionId": "d", "cwd": "/elsewhere", "inCurrentProject": false,
                 "inCurrentWorktree": false, "lastActivityTime": 50.0}
            ],
            "projectScopeAvailable": true,
            "worktreeScopeAvailable": true
        }));
        assert_eq!(picker.location, ResumeLocation::CurrentProject);
        assert_eq!(
            ids(&picker),
            vec!["a", "b", "c"],
            "当前项目 = 本仓库全部工作树"
        );
        picker.handle_key(&key(KeyCode::Tab));
        assert_eq!(picker.location, ResumeLocation::CurrentWorktree);
        assert_eq!(
            ids(&picker),
            vec!["a", "b"],
            "当前工作树 = 同一 worktree root 含子目录"
        );
        picker.handle_key(&key(KeyCode::Tab));
        assert_eq!(picker.location, ResumeLocation::All);
        assert_eq!(ids(&picker), vec!["a", "b", "c", "d"]);
        picker.handle_key(&key(KeyCode::Tab));
        assert_eq!(picker.archive_view, ResumeArchiveView::Archived);
        picker.handle_key(&key(KeyCode::Tab));
        assert_eq!(
            picker.location,
            ResumeLocation::CurrentProject,
            "循环回当前项目"
        );
        let text = picker
            .scope_capsules()
            .iter()
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        assert!(
            text.contains("当前项目") && text.contains("当前工作树"),
            "可用的档位都可见: {text}"
        );
    }

    #[test]
    fn unavailable_worktree_keeps_its_capsule_and_explanation() {
        let mut picker = open(
            json!({"projectScopeAvailable":true,"worktreeScopeAvailable":false,"worktreeScopeReason":"current-not-git",
            "sessions":[{"sessionId":"local","inCurrentProject":true}]}),
        );
        picker.handle_key(&key(KeyCode::Tab));
        assert_eq!(picker.active_scope(), 1);
        assert!(ids(&picker).is_empty());
        assert!(text_of(&picker).contains("工作树筛选不可用：当前目录不是 Git 仓库"));
        picker.handle_key(&key(KeyCode::Tab));
        assert_eq!(ids(&picker), ["local"]);
    }

    #[test]
    fn location_scope_hides_unknown_rows_without_an_internal_count() {
        let mut picker = open(json!({
            "sessions": [
                {"sessionId": "a", "inCurrentProject": true, "inCurrentWorktree": true},
                {"sessionId": "b"}
            ],
            "projectScopeAvailable": true,
            "worktreeScopeAvailable": true
        }));
        assert_eq!(ids(&picker), vec!["a"], "未知归属的行不伪造归属");
        let text = text_of(&picker);
        assert!(
            !text.contains("无法判定") && !text.contains("未计入当前"),
            "页头不常驻归属判定说明: {text}"
        );
        picker.handle_key(&key(KeyCode::Tab));
        assert_eq!(picker.location, ResumeLocation::CurrentWorktree);
        assert_eq!(ids(&picker), vec!["a"]);
        assert!(
            !text_of(&picker).contains("无法判定"),
            "{}",
            text_of(&picker)
        );
    }

    #[test]
    fn empty_location_scope_uses_the_neutral_filtered_text() {
        // 空列表的原因不唯一（归属未知的行不进当前档、归档行被默认视图藏起），
        // 所以不替单个位置档猜原因：沿用既有的「没有匹配当前筛选的会话」。
        let mut picker = open(json!({
            "sessions": [{"sessionId": "a"}],
            "projectScopeAvailable": true,
            "worktreeScopeAvailable": true
        }));
        assert_eq!(picker.row_count(), 0);
        let text = text_of(&picker);
        assert!(
            text.contains("没有匹配当前筛选的会话"),
            "位置档空态用中性筛选说明: {text}"
        );
        assert!(
            !text.contains("位置选「全部」"),
            "空态不再给位置特定的推测指引: {text}"
        );
        picker.handle_key(&key(KeyCode::Tab));
        assert_eq!(picker.location, ResumeLocation::CurrentWorktree);
        assert!(
            text_of(&picker).contains("没有匹配当前筛选的会话"),
            "{}",
            text_of(&picker)
        );
    }

    #[test]
    fn rejects_old_panel_query_scope_and_duplicate_search_frames() {
        let mut picker = open(json!({
            "snapshotId": 7, "revision": 9, "frameRevision": 12,
            "projectScopeAvailable": true,
            "sessions":[{"sessionId":"local","inCurrentProject":true}, {"sessionId":"other"}]
        }));
        let first = picker.handle_paste("needle").unwrap().search_scope.unwrap();
        assert_eq!(first.include_session_ids, ["local"]);
        picker.handle_key(&key(KeyCode::Char('x')));
        picker.handle_key(&key(KeyCode::Backspace));
        let all = picker.select_scope(2).unwrap().search_scope.unwrap();
        assert_eq!(all.include_session_ids, ["local", "other"]);
        let current = picker.select_scope(0).unwrap().search_scope.unwrap();
        assert_eq!(current.include_session_ids, ["local"]);
        let mut result = json!({
            "snapshotId":7, "revision":9, "query":"needle",
            "queryRevision":current.query_revision, "scopeRevision":current.scope_revision,
            "sourceFrameRevision":current.source_frame_revision, "resultFrameRevision":2,
            "items":[{"sessionId":"local"},{"sessionId":"other"}]
        });
        for (key, value) in [
            ("snapshotId", 6),
            ("revision", 8),
            ("queryRevision", first.query_revision),
            ("scopeRevision", all.scope_revision),
            ("sourceFrameRevision", 11),
        ] {
            let mut stale = result.clone();
            stale[key] = json!(value);
            assert!(!picker.apply_search_results(&stale));
            assert!(ids(&picker).is_empty());
        }
        assert!(picker.apply_search_results(&result));
        result["items"] = json!([]);
        assert!(!picker.apply_search_results(&result));
        result["resultFrameRevision"] = json!(1);
        assert!(!picker.apply_search_results(&result));
        assert_eq!(ids(&picker), ["local"]);
    }

    #[test]
    fn empty_query_reply_keeps_the_selected_session_and_viewport() {
        for clear in [KeyCode::Esc, KeyCode::Backspace] {
            let (mut picker, reply) = clear_search_on_second_row(clear);
            assert!(picker.apply_search_results(&reply));
            assert_eq!(picker.cursor, 1);
            assert_eq!(picker.selected_session_id().as_deref(), Some("b"));
            assert_eq!(picker.viewport_anchor, 1);
            assert_eq!(picker.anchor_session_id().as_deref(), Some("b"));
        }
    }

    #[test]
    fn empty_query_reply_respects_a_catalog_change_while_in_flight() {
        for (sessions, selected, row) in [
            (json!([{"sessionId":"a"}, {"sessionId":"c"}]), Some("c"), 1),
            (json!([{"sessionId":"b", "archived":true}]), None, 0),
        ] {
            let (mut picker, reply) = clear_search_on_second_row(KeyCode::Esc);
            let update = json!({
                "snapshotId": 7, "revision": 9, "frameRevision": 13, "sessions": sessions
            });
            assert_eq!(picker.apply_payload(&update), Some(false));
            assert_eq!(picker.selected_session_id().as_deref(), selected);
            assert!(picker.apply_search_results(&reply));
            assert_eq!(picker.cursor, row);
            assert_eq!(picker.selected_session_id().as_deref(), selected);
            assert_eq!(picker.viewport_anchor, row);
            assert_eq!(picker.anchor_session_id().as_deref(), selected);
        }
    }

    fn clear_search_on_second_row(clear: KeyCode) -> (ResumePicker, Value) {
        let mut picker = open(json!({
            "snapshotId": 7, "revision": 9, "frameRevision": 12,
            "sessions": [
                {"sessionId":"a", "title":"x"}, {"sessionId":"b", "title":"x"}, {"sessionId":"c"}
            ]
        }));
        picker.handle_key(&key(KeyCode::Down));
        picker.handle_wheel(1);
        picker.handle_key(&key(KeyCode::Char('x')));
        assert!(push_search(
            &mut picker,
            &json!({"query":"x", "revision":9, "items":[]})
        ));
        let request = picker.handle_key(&key(clear)).unwrap();
        assert_eq!(request.r#type, "resume-search");
        assert_eq!(request.query.as_deref(), Some(""));
        assert_eq!(picker.selected_session_id().as_deref(), Some("b"));
        assert_eq!(picker.viewport_anchor, 1);
        // The empty-query reply echoes the emitted tokens and has no coverage fields.
        let scope = request.search_scope.unwrap();
        let reply = json!({
            "query": request.query, "revision": request.revision, "snapshotId": request.snapshot_id,
            "queryRevision": scope.query_revision, "scopeRevision": scope.scope_revision,
            "sourceFrameRevision": scope.source_frame_revision, "resultFrameRevision": 1, "items": []
        });
        (picker, reply)
    }

    #[test]
    fn body_hit_selection_and_scroll_survive_scope_change_and_partial_batches() {
        let mut frame = json!({"revision":1, "frameRevision":1, "projectScopeAvailable":true,
        "sessions":[
            {"sessionId":"a","inCurrentProject":true},
            {"sessionId":"b","inCurrentProject":true},
            {"sessionId":"c","inCurrentProject":true},
            {"sessionId":"outside"}
        ]});
        let mut picker = open(frame.clone());
        picker.handle_paste("needle");
        let hits = json!({"revision":1, "query":"needle", "items":[
            {"sessionId":"a"},{"sessionId":"b"},{"sessionId":"c"}
        ]});
        assert!(push_search(&mut picker, &hits));
        picker.choose_row(2);
        picker.viewport_anchor = 1;
        picker.select_scope(2);
        for partial in [json!([]), json!([{"sessionId":"a"}])] {
            let mut reply = hits.clone();
            reply["building"] = json!(true);
            reply["items"] = partial;
            assert!(push_search(&mut picker, &reply));
            assert!(picker.selected_session_id().is_none());
        }
        assert!(push_search(&mut picker, &hits));
        assert_eq!(picker.selected_session_id().as_deref(), Some("c"));
        assert_eq!(picker.viewport_anchor, 1);
        frame["frameRevision"] = json!(2);
        frame["searchIncomplete"] = json!(true);
        assert_eq!(picker.apply_payload(&frame), Some(true));
        assert!(push_search(
            &mut picker,
            &json!({
                "revision":1, "query":"needle", "error":"incomplete", "items":[]
            })
        ));
        assert!(picker.empty_state_text().is_empty());
        frame["frameRevision"] = json!(3);
        frame["searchIncomplete"] = json!(false);
        assert_eq!(picker.apply_payload(&frame), Some(true));
        assert!(push_search(&mut picker, &hits));
        assert_eq!(picker.selected_session_id().as_deref(), Some("c"));
        assert_eq!(picker.viewport_anchor, 1);
    }

    #[test]
    fn rebuilding_the_same_body_search_keeps_its_target_or_waits_for_a_new_choice() {
        for target_survives in [true, false] {
            let mut frame = json!({"revision":1, "frameRevision":1, "remainingState":"loading",
            "projectScopeAvailable":true, "sessions":[
                {"sessionId":"a","inCurrentProject":true},
                {"sessionId":"b","inCurrentProject":true}
            ]});
            let mut picker = open(frame.clone());
            picker.handle_paste("needle");
            let mut hits = json!({"revision":1,"query":"needle","items":[{"sessionId":"a"},{"sessionId":"b"}]});
            assert!(push_search(&mut picker, &hits));
            picker.handle_key(&key(KeyCode::Down));
            assert_eq!(picker.selected_session_id().as_deref(), Some("b"));
            frame["frameRevision"] = json!(2);
            frame.as_object_mut().unwrap().remove("remainingState");
            assert_eq!(picker.apply_payload(&frame), Some(true));
            assert!(push_search(
                &mut picker,
                &json!({"revision":1,"query":"needle","building":true,"items":[]})
            ));
            if !target_survives {
                hits["items"] = json!([{"sessionId":"a"}]);
            }
            assert!(push_search(&mut picker, &hits));
            if target_survives {
                let apply = picker.handle_key(&key(KeyCode::Enter)).unwrap();
                assert_eq!(apply.session_id.as_deref(), Some("b"));
            } else {
                assert!(picker.handle_key(&key(KeyCode::Enter)).is_none());
                assert!(!picker.closed);
                picker.handle_key(&key(KeyCode::Down));
                let apply = picker.handle_key(&key(KeyCode::Enter)).unwrap();
                assert_eq!(apply.session_id.as_deref(), Some("a"));
            }
        }
    }

    #[test]
    fn input_during_a_repeated_search_owns_the_next_enter() {
        let loading = json!({"revision":1,"frameRevision":1,"remainingState":"loading",
        "projectScopeAvailable":true,"sessions":[
            {"sessionId":"a","inCurrentProject":true},{"sessionId":"b","inCurrentProject":true},
            {"sessionId":"c","title":"needle one","inCurrentProject":true},
            {"sessionId":"d","title":"needle two","inCurrentProject":true},
            {"sessionId":"e","title":"different","inCurrentProject":true}
        ]});
        let hits =
            json!({"query":"needle","revision":1,"items":[{"sessionId":"a"},{"sessionId":"b"}]});
        let building = json!({"query":"needle","revision":1,"building":true,"items":[]});
        let mut complete = loading.clone();
        complete["frameRevision"] = json!(2);
        complete.as_object_mut().unwrap().remove("remainingState");
        let enter = |p: &mut ResumePicker| {
            p.handle_key(&key(KeyCode::Enter))
                .and_then(|a| a.session_id)
        };
        for mouse in [false, true] {
            let mut picker = open(loading.clone());
            picker.handle_paste("needle");
            assert!(push_search(&mut picker, &hits));
            picker.handle_key(&KeyEvent::new(KeyCode::Home, KeyModifiers::CONTROL));
            assert_eq!(picker.apply_payload(&complete), Some(true));
            if mouse {
                assert!(picker.click_session("b").is_none());
            } else {
                picker.handle_key(&KeyEvent::new(KeyCode::End, KeyModifiers::CONTROL));
            }
            assert_eq!(picker.selected_session_id().as_deref(), Some("b"));
            assert!(push_search(&mut picker, &building));
            assert!(picker.handle_key(&key(KeyCode::Enter)).is_none());
            assert!(!picker.closed);

            // The two title matches remain on screen while body results are absent.
            let mut changed = picker.clone();
            if mouse {
                assert!(changed.click_session("d").is_none());
            } else {
                changed.handle_key(&key(KeyCode::Down));
                changed.handle_key(&key(KeyCode::Down));
            }
            assert_eq!(changed.selected_session_id().as_deref(), Some("d"));
            assert!(push_search(&mut changed, &hits));
            assert_eq!(enter(&mut changed).as_deref(), Some("d"));

            let mut edited = picker.clone();
            edited.handle_key(&key(KeyCode::Esc));
            edited.handle_paste("different");
            assert!(!push_search(&mut edited, &hits));
            assert_eq!(enter(&mut edited).as_deref(), Some("e"));

            let mut missing = picker.clone();
            assert!(push_search(
                &mut missing,
                &json!({"query":"needle","revision":1,"items":[{"sessionId":"a"}]})
            ));
            assert!(missing.handle_key(&key(KeyCode::Enter)).is_none());
            assert!(!missing.closed);

            assert!(push_search(&mut picker, &hits));
            assert_eq!(enter(&mut picker).as_deref(), Some("b"));
        }
    }

    #[test]
    fn a_settled_search_losing_a_chosen_title_waits_for_an_explicit_reselection() {
        let frame = |revision, title| {
            json!({"revision":1, "frameRevision":revision, "sessions":[
                {"sessionId":"a","title":"needle alpha"}, {"sessionId":"b","title":title}
            ]})
        };
        let hits = json!({"query":"needle","revision":1,"sourceFrameRevision":1,
            "items":[{"sessionId":"a"}]});
        for mouse in [false, true] {
            let mut picker = open(frame(1, "needle beta"));
            picker.handle_paste("needle");
            assert!(push_search(&mut picker, &hits));
            if mouse {
                picker.click_session("b");
            } else {
                picker.handle_key(&key(KeyCode::Down));
            }
            assert_eq!(picker.selected_session_id().as_deref(), Some("b"));
            for (revision, title) in [(2, "renamed"), (3, "renamed again"), (4, "needle beta")] {
                assert_eq!(picker.apply_payload(&frame(revision, title)), Some(false));
                assert!(push_search(&mut picker, &hits));
                assert_eq!(picker.selected_session_id(), None);
                assert!(picker.handle_key(&key(KeyCode::Enter)).is_none());
                assert!(!picker.closed);
            }
            if mouse {
                assert!(picker.click_session("a").is_none());
            } else {
                picker.handle_key(&key(KeyCode::Down));
            }
            assert!(push_search(&mut picker, &hits));
            let action = picker.handle_key(&key(KeyCode::Enter)).unwrap();
            assert_eq!(action.session_id.as_deref(), Some("a"));
        }
    }

    #[test]
    fn an_earlier_search_finishing_after_catalog_growth_cannot_retire_a_later_choice() {
        let mut frame = json!({"revision":1,"frameRevision":1,"remainingState":"loading",
        "projectScopeAvailable":true,"sessions":[
            {"sessionId":"a","inCurrentProject":true},
            {"sessionId":"b","title":"needle","inCurrentProject":true}
        ]});
        let mut picker = open(frame.clone());
        picker.handle_paste("needle");
        picker.click_session("b");
        frame["frameRevision"] = json!(2);
        frame.as_object_mut().unwrap().remove("remainingState");
        frame["sessions"][1]["title"] = json!("renamed");
        assert_eq!(picker.apply_payload(&frame), Some(true));

        let building = json!({"query":"needle","revision":1,"building":true,"items":[]});
        let results = |source, id| {
            json!({"query":"needle","revision":1,"sourceFrameRevision":source,
            "items":[{"sessionId":id}]})
        };
        for reply in [&building, &results(1, "a"), &building] {
            assert_eq!(push_search(&mut picker, reply), reply == &building);
            assert!(picker.handle_key(&key(KeyCode::Enter)).is_none());
            assert!(!picker.closed);
        }
        assert!(push_search(&mut picker, &results(2, "b")));
        assert!(!push_search(&mut picker, &results(1, "a")));
        let action = picker.handle_key(&key(KeyCode::Enter)).unwrap();
        assert_eq!(action.session_id.as_deref(), Some("b"));
    }

    #[test]
    fn pending_global_tabs_never_offer_partial_rows_and_return_to_the_selected_project_row() {
        let mut payload = json!({
            "projectScopeAvailable": true, "worktreeScopeAvailable": true,
            "remainingState": "loading", "revision": 1, "frameRevision": 1,
            "sessions": [
                {"sessionId":"a", "inCurrentProject":true, "inCurrentWorktree":true},
                {"sessionId":"b", "inCurrentProject":true}
            ]
        });
        let mut picker = open(payload.clone());
        picker.handle_key(&key(KeyCode::Down));
        assert_eq!(picker.selected_session_id().as_deref(), Some("b"));
        assert!(!text_of(&picker).contains(tr(k::RESUME_LOADING)));
        picker.select_scope(3);
        assert_eq!(picker.row_count(), 0);
        assert!(text_of(&picker).contains(tr(k::RESUME_LOADING)));
        picker.handle_key(&key(KeyCode::Enter));
        assert!(!picker.closed);
        picker.select_scope(0);
        assert_eq!(picker.selected_session_id().as_deref(), Some("b"));
        picker.select_scope(2);
        payload["frameRevision"] = json!(2);
        payload["remainingState"] = json!("failed");
        assert_eq!(picker.apply_payload(&payload), Some(false));
        assert!(text_of(&picker).contains(tr(k::RESUME_REOPEN)));
        picker.select_scope(0);
        assert!(!text_of(&picker).contains(tr(k::RESUME_REOPEN)));
        picker.select_scope(2);
        payload["frameRevision"] = json!(3);
        payload.as_object_mut().unwrap().remove("remainingState");
        payload["sessions"]
            .as_array_mut()
            .unwrap()
            .push(json!({"sessionId":"external"}));
        assert_eq!(picker.apply_payload(&payload), Some(false));
        assert_eq!(picker.row_count(), 3);
        assert_eq!(picker.selected_session_id().as_deref(), Some("b"));
    }

    #[test]
    fn remaining_load_is_requested_once_per_open_life_and_only_from_all() {
        let payload = json!({
            "projectScopeAvailable": true, "worktreeScopeAvailable": true,
            "remainingState": "loading", "snapshotId": 7, "revision": 3,
            "sessions": [{"sessionId":"a","inCurrentProject":true,"inCurrentWorktree":true}]
        });
        let mut picker = open(payload);
        // 打开落在当前项目：绝不请求剩余加载。
        assert_eq!(picker.location, ResumeLocation::CurrentProject);
        assert!(picker.handle_key(&key(KeyCode::Tab)).is_none());
        assert_eq!(picker.location, ResumeLocation::CurrentWorktree);
        // Tab 到全部：恰好一次 resume-load-all，携带打开寿命 token。
        let action = picker
            .handle_key(&key(KeyCode::Tab))
            .expect("全部 触发剩余加载");
        assert_eq!(action.r#type, "resume-load-all");
        assert_eq!(action.snapshot_id, Some(7));
        assert_eq!(action.revision, Some(3));
        // 已归档 同样落在全部：一次性，不再重复。
        assert!(picker.handle_key(&key(KeyCode::Tab)).is_none());
        // 回到当前项目再进全部：加载期间不重复请求。
        assert!(picker.select_scope(0).is_none());
        assert_eq!(picker.location, ResumeLocation::CurrentProject);
        assert!(picker.select_scope(2).is_none());
        assert_eq!(picker.location, ResumeLocation::All);
        // 完成帧释放一次性标记：剩余加载完成后不再请求。
        let done = json!({
            "projectScopeAvailable": true, "worktreeScopeAvailable": true,
            "snapshotId": 7, "revision": 4, "frameRevision": 4,
            "sessions": [{"sessionId":"a","inCurrentProject":true,"inCurrentWorktree":true},
                         {"sessionId":"external"}]
        });
        assert_eq!(picker.apply_payload(&done), Some(false));
        assert!(picker.select_scope(3).is_none(), "完成后再进已归档不请求");
    }

    #[test]
    fn a_failed_remaining_load_is_retried_on_reentry() {
        let payload = json!({
            "projectScopeAvailable": true, "worktreeScopeAvailable": true,
            "remainingState": "loading", "snapshotId": 9, "revision": 1,
            "sessions": [{"sessionId":"a","inCurrentProject":true,"inCurrentWorktree":true}]
        });
        let mut picker = open(payload);
        // 全部：第一次请求。
        assert!(picker.select_scope(2).is_some());
        // 失败帧：释放一次性标记，失败态可见。
        let failed = json!({
            "projectScopeAvailable": true, "worktreeScopeAvailable": true,
            "remainingState": "failed", "snapshotId": 9, "revision": 2, "frameRevision": 2,
            "sessions": [{"sessionId":"a","inCurrentProject":true,"inCurrentWorktree":true}]
        });
        assert_eq!(picker.apply_payload(&failed), Some(false));
        // 重新进入全部：失败可重试，再发一次 resume-load-all。
        assert!(picker.select_scope(0).is_none());
        let retry = picker.select_scope(2).expect("失败后重进全部可重试");
        assert_eq!(retry.r#type, "resume-load-all");
        assert_eq!(retry.revision, Some(2));
        // 同一 attempt 内不重复请求。
        assert!(picker.select_scope(0).is_none());
        assert!(
            picker.select_scope(2).is_none(),
            "同一 attempt 内不重复请求"
        );
        // 完成帧释放一次性标记：完成后再进全部不请求。
        let done = json!({
            "projectScopeAvailable": true, "worktreeScopeAvailable": true,
            "snapshotId": 9, "revision": 3, "frameRevision": 3,
            "sessions": [{"sessionId":"a","inCurrentProject":true,"inCurrentWorktree":true},
                         {"sessionId":"external"}]
        });
        assert_eq!(picker.apply_payload(&done), Some(false));
        assert!(picker.select_scope(0).is_none());
        assert!(picker.select_scope(2).is_none(), "完成后再进全部不请求");
    }

    #[test]
    fn empty_project_stays_empty_when_global_history_finishes() {
        let mut payload = json!({"sessions": [], "projectScopeAvailable":true,
            "remainingState":"loading", "revision":1, "frameRevision":1});
        let mut picker = open(payload.clone());
        let before = text_of(&picker);
        assert!(!before.contains(tr(k::RESUME_LOADING)));
        payload["sessions"] = json!([{"sessionId":"external"}]);
        payload["frameRevision"] = json!(2);
        payload.as_object_mut().unwrap().remove("remainingState");
        assert_eq!(picker.apply_payload(&payload), Some(false));
        assert_eq!(text_of(&picker), before);
        picker.select_scope(2);
        assert_eq!(picker.selected_session_id().as_deref(), Some("external"));
    }

    #[test]
    fn missing_scopes_are_explained_and_start_in_all() {
        let picker = open(json!({
            "sessions": [{"sessionId": "a"}],
            "projectScopeAvailable": false,
            "worktreeScopeAvailable": false,
            "projectScopeReason": "current-cwd-missing",
            "worktreeScopeReason": "current-cwd-missing"
        }));
        assert_eq!(picker.location, ResumeLocation::All, "只留全部");
        let text = text_of(&picker);
        assert!(
            text.contains("项目筛选不可用：当前会话未记录工作目录"),
            "{text}"
        );
        assert!(text.contains("工作树筛选不可用"), "{text}");
        assert_eq!(picker.active_scope(), 2);
        assert_eq!(picker.scope_capsules().len(), 4);
    }

    #[test]
    fn condition_is_single_select_so_unread_plus_draft_is_impossible() {
        let mut picker = open(json!({
            "sessions": [
                {"sessionId": "d", "title": "草稿会话", "draft": true},
                {"sessionId": "u", "title": "未读会话", "unread": true}
            ]
        }));
        assert_eq!(picker.condition, ResumeCondition::All);
        assert_eq!(ids(&picker), vec!["u"], "默认隐藏非当前草稿");
        picker.handle_key(&KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL));
        assert_eq!(ids(&picker), vec!["d"]);
        picker.handle_key(&KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert_eq!(picker.condition, ResumeCondition::Unread, "单选：换成未读");
        assert_eq!(ids(&picker), vec!["u"], "不会出现「未读 + 草稿」的死路组合");
        picker.handle_key(&KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert_eq!(picker.condition, ResumeCondition::All, "再按一次回全部");
    }

    #[test]
    fn empty_states_explain_filter_combinations_instead_of_looking_empty() {
        // 组合滤镜没有结果 → 中性说明（不是「列表为空」）。
        let mut picker = open(json!({
            "sessions": [{"sessionId": "a", "title": "普通会话"}]
        }));
        picker.handle_key(&KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert_eq!(picker.row_count(), 0);
        assert!(text_of(&picker).contains("没有匹配当前筛选的会话"));

        // 只剩归档行：默认未归档视图指向归档维度。
        let picker = open(json!({
            "sessions": [{"sessionId": "x", "archived": true}]
        }));
        let text = text_of(&picker);
        assert!(text.contains("查看已归档"), "{text}");
        assert!(
            text.contains("没有可恢复的会话"),
            "保留既有探针子串: {text}"
        );
    }


    #[test]
    fn four_scope_labels_are_distinct_and_exactly_one_is_selected() {
        let mut picker = open(json!({"projectScopeAvailable":true,"worktreeScopeAvailable":true}));
        for expected in [0, 1, 2, 3, 0] {
            let scopes = picker.scope_capsules();
            assert_eq!(
                scopes
                    .iter()
                    .map(|(label, _)| label.as_str())
                    .collect::<Vec<_>>(),
                ["当前项目", "当前工作树", "全部", "已归档"]
            );
            assert_eq!(
                scopes
                    .iter()
                    .enumerate()
                    .filter_map(|(i, (_, on))| on.then_some(i))
                    .collect::<Vec<_>>(),
                [expected]
            );
            picker.handle_key(&key(KeyCode::Tab));
        }
    }

    #[test]
    fn title_truncation_never_splits_a_grapheme_cluster() {
        for cluster in ["👩‍💻", "🇨🇳", "👍🏽", "e\u{301}"] {
            let text = cluster.repeat(6);
            let fitted = truncate_to_width(&text, 4);
            assert!(UnicodeWidthStr::width(fitted.as_str()) <= 4, "{fitted:?}");
            assert!(fitted.ends_with('…'));
            let body = fitted.strip_suffix('…').expect("ellipsis");
            assert!(!body.is_empty());
            assert_eq!(
                body,
                cluster.repeat(body.chars().count() / cluster.chars().count()),
                "only whole clusters survive: {fitted:?}"
            );
        }
    }

    #[test]
    fn long_titles_truncate_and_every_row_paints_the_full_width() {
        let picker = open(json!({
            "sessions": [
                {"sessionId": "s1", "title": "很长的标题".repeat(20), "lastActivityTime": 1789049054270f64},
                {"sessionId": "s2", "title": "短标题"}
            ],
            "tzOffsetMinutes": -480
        }));
        let lines = picker.render_lines_at(Some(48));
        let long_line = lines
            .iter()
            .find(|line| line.to_string().contains("很长的标题"))
            .expect("row line");
        assert!(
            UnicodeWidthStr::width(long_line.to_string().as_str()) == 48,
            "行按内宽裁剪并铺满: {long_line}"
        );
        let long_text = long_line.to_string();
        assert!(long_text.contains('…'), "长标题裁剪: {long_text}");
        // 选中行整行背景；普通奇数行微弱交替底色。
        assert!(
            long_line
                .spans
                .iter()
                .any(|span| span.style.bg == Some(crate::theme::selection_row_bg())),
            "选中行整行底纹"
        );
        let second = lines
            .iter()
            .find(|line| line.to_string().contains("短标题"))
            .expect("second row");
        assert!(
            second
                .spans
                .iter()
                .all(|span| span.style.bg.is_none() || span.style.bg == Some(Color::Reset)),
            "普通行坐在终端画布上，不铺固定交替底色"
        );
        // 整行铺满：最后一段 span 覆盖到内宽。
        assert_eq!(
            UnicodeWidthStr::width(long_text.as_str()),
            48,
            "整行背景铺满内宽"
        );
    }

    #[test]
    fn cursor_line_tracks_the_header_and_visible_rows() {
        let mut picker = open(json!({
            "sessions": [{"sessionId": "s0"}, {"sessionId": "s1"}, {"sessionId": "s2"}]
        }));
        let header = picker.header_line_count_at(None);
        assert_eq!(picker.cursor_line(), header);
        picker.handle_key(&key(KeyCode::Down));
        assert_eq!(picker.cursor_line(), header + 1);
        // 窄窗滤镜换行：页头变高，光标行随之顺延。
        let narrow_header = picker.header_line_count_at(Some(30));
        assert_eq!(
            narrow_header, header,
            "scope capsules do not add header rows"
        );
        assert_eq!(picker.cursor_line_at(Some(30)), narrow_header + 1);
    }


    #[test]
    fn selected_capsules_match_keyboard_navigation_at_each_index() {
        let payload = json!({"projectScopeAvailable":true,"worktreeScopeAvailable":true,
            "sessions":[{"sessionId":"p","inCurrentProject":true},{"sessionId":"w","inCurrentProject":true,"inCurrentWorktree":true},{"sessionId":"a","archived":true}]});
        for index in 0..4 {
            let mut clicked = open(payload.clone());
            clicked.select_scope(index);
            let mut keyboard = open(payload.clone());
            for _ in 0..index {
                keyboard.handle_key(&key(KeyCode::Tab));
            }
            assert_eq!(ids(&clicked), ids(&keyboard));
            assert_eq!(clicked.scope_capsules(), keyboard.scope_capsules());
        }
    }

    #[test]
    fn selecting_unknown_scope_leaves_the_current_scope_unchanged() {
        let mut picker = open(json!({"projectScopeAvailable":true}));
        picker.select_scope(4);
        assert_eq!(picker.active_scope(), 0);
    }

    #[test]
    fn narrow_status_row_exists_only_while_searching() {
        let mut picker = open(json!({}));
        let wide = picker.render_panel_with(100, false).header_lines;
        assert_eq!(picker.render_panel_with(40, true).header_lines + 1, wide);
        picker.search_status = Some(ResumeSearchStatus::Building);
        assert_eq!(picker.render_panel_with(40, true).header_lines, wide);
        assert_eq!(picker.render_panel_with(100, false).header_lines, wide);
    }

    #[test]
    fn footer_space_tracks_confirmation_even_in_a_compact_window() {
        let mut picker = open(json!({"sessions":[{"sessionId":"a"}]}));
        for compact in [false, true] {
            assert_eq!(picker.render_panel_with(40, compact).footer_lines, 1);
            picker.handle_key(&ctrl('x'));
            assert_eq!(picker.render_panel_with(40, compact).footer_lines, 2);
            picker.handle_key(&key(KeyCode::Esc));
        }
    }

    #[test]
    fn clicking_current_scope_keeps_selection_and_scroll_position() {
        let mut picker = open(json!({"sessions":[{"sessionId":"a"},{"sessionId":"b"}]}));
        picker.cursor = 1;
        picker.viewport_anchor = 1;
        picker.select_scope(2);
        assert_eq!(picker.selected_session_id().as_deref(), Some("b"));
        assert_eq!(picker.viewport_anchor, 1);
    }

    #[test]
    fn scope_switch_keeps_query_and_its_caret() {
        let mut picker = open(
            json!({"sessions":[{"sessionId":"beta"},{"sessionId":"beta-old","archived":true}]}),
        );
        picker.handle_key(&key(KeyCode::Char('b')));
        picker.handle_key(&key(KeyCode::Char('e')));
        picker.handle_key(&key(KeyCode::Left));
        picker.select_scope(3);
        assert!(text_of(&picker).contains("b▌e"));
        assert_eq!(ids(&picker), ["beta-old"]);
    }

    #[test]
    fn scope_switch_is_blocked_by_details_and_archive_confirmation() {
        let mut picker =
            open(json!({"sessions":[{"sessionId":"a"},{"sessionId":"b","archived":true}]}));
        picker.handle_key(&ctrl('o'));
        picker.select_scope(3);
        assert_eq!(picker.active_scope(), 2);
        picker.handle_key(&key(KeyCode::Esc));
        picker.handle_key(&ctrl('x'));
        picker.select_scope(3);
        assert_eq!(picker.active_scope(), 2);
        assert_eq!(picker.archive_confirm.as_deref(), Some("a"));
    }

    fn rows_of(ids: &[&str], pinned: &[&str]) -> serde_json::Value {
        serde_json::Value::Array(
            ids.iter()
                .map(|id| {
                    json!({
                        "sessionId": id,
                        "title": format!("会话 {id}"),
                        "pinned": pinned.contains(id),
                    })
                })
                .collect(),
        )
    }

    #[test]
    fn unpin_keeps_the_selection_and_never_parks_it_at_the_top_row() {
        // 打开时 a 已置顶，其余在树段；光标在 c，窗口顶端在 a。
        let mut picker = open(json!({
            "sessions": rows_of(&["a", "b", "c", "d", "e", "f"], &["a"]).as_array().cloned()
                .map(|rows| rows.into_iter().map(|mut row| {
                    let id = row["sessionId"].as_str().unwrap_or_default().to_string();
                    if id == "a" { row["pinned"] = json!(true); }
                    row
                }).collect::<Vec<_>>())
                .map(serde_json::Value::Array)
                .expect("array"),
        }));
        picker.cursor = 2;
        picker.viewport_anchor = 0;

        // Ctrl+T 置顶 c：c 浮顶，选中跟着它到第一行（这是置顶的本意）。
        let pinned_frame = json!({
            "sessions": rows_of(&["c", "a", "b", "d", "e", "f"], &["c"]),
            "revision": 2,
            "frameRevision": 2,
        });
        picker.apply_payload(&pinned_frame);
        assert_eq!(picker.selected_session_id().as_deref(), Some("c"));
        assert_eq!(picker.cursor, 0, "置顶后选中项就在置顶段第一行");

        // 再次 Ctrl+T 取消置顶：c 回到打开时的普通树位置（这里队尾更靠后），
        // 选中身份仍是 c，但窗口不能被它拽到首行 —— 用户看到的是「页面莫名
        // 滚动、选中项成了可见列表第一条」。
        let unpinned_frame = json!({
            "sessions": rows_of(&["a", "b", "d", "e", "f", "c"], &[]),
            "revision": 3,
            "frameRevision": 3,
        });
        picker.apply_payload(&unpinned_frame);
        assert_eq!(
            picker.selected_session_id().as_deref(),
            Some("c"),
            "pin/unpin 全程选中同一条会话"
        );
        assert_eq!(picker.cursor, 5);
        assert_eq!(
            picker.viewport_anchor, 0,
            "锚点落在未移动的 a 上，而不是跟着被搬走的 c"
        );
        assert_ne!(
            picker
                .visible_rows()
                .next()
                .map(|row| row.session_id.as_str()),
            Some("c"),
            "取消置顶后选中项不是可见列表第一条"
        );
    }

    #[test]
    fn repush_keeps_the_window_on_unmoved_rows_and_does_not_jump_to_the_top() {
        // 8 行，窗口已下滚（锚点 3 = d），光标在 f。
        let mut picker = open(json!({
            "sessions": rows_of(&["a", "b", "c", "d", "e", "f", "g", "h"], &[]),
        }));
        picker.cursor = 5;
        picker.viewport_anchor = 3;

        // 其他窗口置顶 b（在窗口之上）：b 移到段首，窗口锚点仍停在 d 上。
        let other_pin = json!({
            "sessions": rows_of(&["b", "a", "c", "d", "e", "f", "g", "h"], &["b"]),
            "revision": 2,
            "frameRevision": 2,
        });
        picker.apply_payload(&other_pin);
        assert_eq!(
            picker.selected_session_id().as_deref(),
            Some("f"),
            "选中身份不变（不按行号）"
        );
        assert_eq!(picker.viewport_anchor, 3, "窗口不因别处置顶跳回顶部");
        assert_eq!(
            picker
                .visible_rows()
                .nth(picker.viewport_anchor)
                .map(|row| row.session_id.as_str()),
            Some("d"),
            "窗口顶端仍是那条未移动的会话"
        );

        // 面板本来就在顶部时，新出现的置顶行必须看得见（不为了「保持首行」滚走）。
        let mut at_top = open(json!({"sessions": rows_of(&["a", "b", "c", "d"], &[])}));
        at_top.cursor = 0;
        at_top.viewport_anchor = 0;
        let new_pin = json!({
            "sessions": rows_of(&["d", "a", "b", "c"], &["d"]),
            "revision": 2,
            "frameRevision": 2,
        });
        at_top.apply_payload(&new_pin);
        assert_eq!(at_top.viewport_anchor, 0);
        assert_eq!(
            at_top
                .visible_rows()
                .next()
                .map(|row| row.session_id.as_str()),
            Some("d"),
            "顶部时新置顶行可见"
        );
    }

    #[test]
    fn filter_change_keeps_a_visible_selection_and_otherwise_starts_from_the_top() {
        // 六行都在当前项目、都也在当前工作树；光标在 e，窗口顶端在 d。
        let sessions: Vec<serde_json::Value> = ["a", "b", "c", "d", "e", "f"]
            .iter()
            .map(|id| {
                json!({
                    "sessionId": id,
                    "title": format!("会话 {id}"),
                    "inCurrentProject": true,
                    "inCurrentWorktree": id != &"e" && id != &"f",
                })
            })
            .collect();
        let mut picker = open(json!({
            "sessions": sessions,
            "projectScopeAvailable": true,
            "worktreeScopeAvailable": true,
        }));
        picker.cursor = 4;
        picker.viewport_anchor = 3;
        assert_eq!(picker.selected_session_id().as_deref(), Some("e"));

        // 用户把位置档换成「当前工作树」：e 被筛掉 → 选结果第一条并从头显示。
        picker.handle_key(&key(KeyCode::Tab));
        assert_eq!(picker.location, ResumeLocation::CurrentWorktree);
        assert_eq!(picker.cursor, 0, "选中项不可见 → 选第一条");
        assert_eq!(picker.viewport_anchor, 0, "从头显示");
        assert_eq!(picker.selected_session_id().as_deref(), Some("a"));

        // 再换回「全部」：光标行 a 仍可见 → 留在它上面，窗口位置保持。
        picker.handle_key(&key(KeyCode::Tab));
        assert_eq!(picker.location, ResumeLocation::All);
        assert_eq!(
            picker.selected_session_id().as_deref(),
            Some("a"),
            "原选中会话仍可见 → 保留"
        );
    }

    #[test]
    fn same_query_remote_results_keep_the_selected_id_and_the_visible_rows() {
        // 三行按载荷序：x（本地不匹配）、a、b 都命中 needle（标题含它）。
        let mut picker = open(json!({
            "sessions": [
                {"sessionId": "x", "title": "无关"},
                {"sessionId": "a", "title": "needle a"},
                {"sessionId": "b", "title": "needle b"},
            ]
        }));
        picker.query.set_text("needle");
        picker.clamp_cursor();
        picker.cursor = 1; // b（本地命中里的第二条）
        picker.viewport_anchor = 0; // 窗口顶端 = a
        assert_eq!(picker.selected_session_id().as_deref(), Some("b"));

        // 同一查询的远端结果到达：x 追加在已有本地命中之后。
        let results = json!({
            "query": "needle",
            "revision": picker.revision,
            "items": [
                {"sessionId": "x", "snippet": "needle in x"},
            ],
        });
        assert!(push_search(&mut picker, &results));
        assert_eq!(
            picker.selected_session_id().as_deref(),
            Some("b"),
            "异步补充结果不改选中 ID"
        );
        assert_eq!(ids(&picker), ["a", "b", "x"]);
        assert_eq!(picker.cursor, 1);
        assert_eq!(
            picker
                .visible_rows()
                .nth(picker.viewport_anchor)
                .map(|row| row.session_id.as_str()),
            Some("a"),
            "窗口顶端仍停在那条未移动的会话上（可见内容尽量不动）"
        );
    }

    #[test]
    fn single_click_only_selects_and_a_double_click_executes() {
        let mut picker = open(json!({
            "sessions": [{"sessionId": "a", "title": "甲"}, {"sessionId": "b", "title": "乙"}]
        }));
        // 单击：只选中，不发动作。
        assert!(
            picker.handle_click(Some(ResumeHitRow::Row(1))).is_none(),
            "单击只选中"
        );
        assert_eq!(picker.selected_session_id().as_deref(), Some("b"));
        assert!(!picker.closed);
        // 点到另一行：不是双击，仍然只选中。
        assert!(picker.handle_click(Some(ResumeHitRow::Row(0))).is_none());
        assert_eq!(picker.selected_session_id().as_deref(), Some("a"));
        assert!(!picker.closed);
        // 同一行紧接着再点一次 → 双击执行（等价 Enter）。
        let action = picker
            .handle_click(Some(ResumeHitRow::Row(0)))
            .expect("double click switches");
        assert_eq!(action.r#type, "resume-apply");
        assert_eq!(action.session_id.as_deref(), Some("a"));
        assert!(picker.closed);
    }

    #[test]
    fn control_home_and_end_move_selection_while_bare_g_is_query() {
        let mut picker =
            open(json!({"sessions":[{"sessionId":"g1"},{"sessionId":"g2"},{"sessionId":"g3"}]}));
        picker.handle_key(&KeyEvent::new(KeyCode::End, KeyModifiers::CONTROL));
        assert_eq!(picker.selected_session_id().as_deref(), Some("g3"));
        picker.handle_key(&key(KeyCode::Char('g')));
        assert_eq!(picker.query.text(), "g");
        assert_eq!(picker.selected_session_id().as_deref(), Some("g3"));
        picker.handle_key(&KeyEvent::new(KeyCode::Home, KeyModifiers::CONTROL));
        assert_eq!(picker.selected_session_id().as_deref(), Some("g1"));
        assert_eq!(picker.query.text(), "g");
    }

    #[test]
    fn losing_the_selected_row_falls_back_to_the_neighbour_in_the_old_visible_order() {
        let mut picker = open(json!({
            "sessions": rows_of(&["a", "b", "c", "d", "e"], &[]),
        }));
        picker.cursor = 2; // c
        picker.viewport_anchor = 1;
        // c 在别处被归档：它从本视图消失，光标应落到旧可见序里相邻的 d。
        let without_c = json!({
            "sessions": rows_of(&["a", "b", "d", "e"], &[]),
            "revision": 2,
            "frameRevision": 2,
        });
        picker.apply_payload(&without_c);
        assert_eq!(
            picker.selected_session_id().as_deref(),
            Some("d"),
            "不把光标甩到无关的首行"
        );
    }

    #[test]
    fn pin_marker_is_distinct_from_a_literal_title_star_at_each_color_depth() {
        use crate::theme::ColorSupport;
        let picker = open(json!({"sessions": [
            {"sessionId": "pin", "title": "Review Sync", "pinned": true, "lastActivityTime": 1760000000000_i64},
            {"sessionId": "plain", "title": "Review Sync *", "lastActivityTime": 1760000000000_i64}
        ]}));
        let layout = SessionRowLayout::for_rows(
            Some(50),
            picker.tz_offset_minutes,
            picker.sessions.iter().map(|row| (row, 0, false, false)),
        );
        let star_style = |line: &Line<'_>| {
            line.spans
                .iter()
                .find(|span| span.content.contains('*'))
                .unwrap()
                .style
        };
        for level in [
            ColorSupport::TrueColor,
            ColorSupport::Ansi256,
            ColorSupport::Ansi16,
            ColorSupport::Mono,
        ] {
            for selected in [true, false] {
                let render = |row| {
                    session_row_line_at(
                        level,
                        row,
                        selected,
                        layout,
                        false,
                        picker.tz_offset_minutes,
                        FoldMark::None,
                        "",
                        None,
                    )
                };
                let pinned = render(&picker.sessions[0]);
                let literal = render(&picker.sessions[1]);
                assert_eq!(pinned.to_string(), literal.to_string());
                let emphasis = Modifier::BOLD | Modifier::UNDERLINED;
                assert!(star_style(&pinned).add_modifier.contains(emphasis));
                assert!(!star_style(&literal).add_modifier.intersects(emphasis));
            }
        }
    }

    #[test]
    fn selected_session_row_secondary_copy_is_readable_at_every_depth() {
        crate::status_symbols::set_frame_for_tests(0);
        use crate::theme::{ColorSupport, Palette, selection_row_bg_at, selection_secondary_fg_at};
        let picker = ResumePicker::from_payload(&serde_json::json!({
            "sessions": [{
                "sessionId": "s1",
                "title": "会话标题",
                "parentTitle": "父会话",
                "depth": 1,
                "childCount": 1,
                "treeParentId": "p",
                "lastActivityTime": 1789049054270f64,
                "running": true,
                "waiting": false,
                "unread": true,
                "unreadDescendantCount": 2,
                "pinned": true
            }],
            "tzOffsetMinutes": -480
        }))
        .expect("resume payload opens");
        let session = picker.sessions.first().expect("session row");
        let layout = SessionRowLayout::for_rows(
            Some(100),
            picker.tz_offset_minutes,
            std::iter::once((session, 2, true, true)),
        );
        for level in [
            ColorSupport::TrueColor,
            ColorSupport::Ansi256,
            ColorSupport::Ansi16,
            ColorSupport::Mono,
        ] {
            let selected = session_row_line_at(
                level,
                session,
                true,
                layout,
                true,
                picker.tz_offset_minutes,
                FoldMark::Expanded,
                "│  ├─ ",
                Some(("← 父会话", "← 父")),
            );
            let plain = session_row_line_at(
                level,
                session,
                false,
                layout,
                true,
                picker.tz_offset_minutes,
                FoldMark::Expanded,
                "│  ├─ ",
                Some(("← 父会话", "← 父")),
            );
            let selected_text = selected.to_string();
            let selected_content = selected_text
                .trim_end()
                .strip_prefix("▎ ")
                .expect("cursor marker");
            let plain_text = plain.to_string();
            let plain_content = plain_text
                .trim_end()
                .strip_prefix("  ")
                .expect("cursor gutter");
            assert_eq!(
                selected_content, plain_content,
                "{level:?}: selection changes styles, not hierarchy/data"
            );
            let bg = selection_row_bg_at(level);
            let secondary = selection_secondary_fg_at(level);
            let palette = Palette::at(level);
            let marker_fg = match level {
                ColorSupport::Ansi16 => Color::DarkGray,
                ColorSupport::Mono => Color::Reset,
                _ => palette.accent_info,
            };
            assert_eq!(selected.spans[0].style.fg, Some(marker_fg));
            assert_eq!(
                selected.style.add_modifier.contains(Modifier::REVERSED),
                matches!(level, ColorSupport::Ansi16 | ColorSupport::Mono)
            );
            assert_eq!(selected.width(), 100, "{level:?}: focused row fills width");
            assert_eq!(selected.style.bg, Some(bg), "{level:?}: focus band");
            assert!(
                selected.spans.iter().all(|span| span.style.bg == Some(bg)),
                "{level:?}: every span sits on one band"
            );
            // Time, fold/tree lines and the lineage tail all use the selected
            // secondary role; none may equal the band color (16/Mono trap).
            let secondary_spans = selected
                .spans
                .iter()
                .filter(|span| span.style.fg == Some(secondary))
                .count();
            assert!(secondary_spans >= 4, "{level:?}: {selected:?}");
            assert!(
                level == ColorSupport::Mono
                    || selected
                        .spans
                        .iter()
                        .filter_map(|span| span.style.fg)
                        .all(|fg| fg != bg),
                "{level:?}: no foreground collapses into the band"
            );
            // Status colors and non-color symbols survive.
            for (needle, color) in [
                (
                    "●",
                    crate::theme::selection_fg_at(level, Some(palette.accent_success)),
                ),
                (
                    "◆",
                    crate::theme::selection_fg_at(level, Some(palette.accent_model)),
                ),
                (
                    "!2",
                    crate::theme::selection_fg_at(level, Some(palette.accent_user)),
                ),
                ("*", crate::theme::selection_primary_fg_at(level)),
            ] {
                assert!(selected_text.contains(needle), "{level:?}: {needle:?}");
                assert!(
                    selected
                        .spans
                        .iter()
                        .any(|span| span.content.contains(needle) && span.style.fg == Some(color)),
                    "{level:?}: status color for {needle:?}"
                );
            }
            for needle in ["▎ ", "│", "├─", "会话标题", "← 父会话"] {
                assert!(selected_text.contains(needle), "{level:?}: {needle:?}");
            }
        }
    }

    #[test]
    fn selected_session_row_band_covers_narrow_and_wide_widths() {
        use crate::theme::{ColorSupport, selection_row_bg_at, selection_secondary_fg_at};
        let picker = ResumePicker::from_payload(&serde_json::json!({
            "sessions": [{
                "sessionId": "s1",
                "title": "会话标题",
                "parentTitle": "父会话",
                "depth": 1,
                "childCount": 1,
                "treeParentId": "p",
                "lastActivityTime": 1789049054270f64
            }],
            "tzOffsetMinutes": -480
        }))
        .expect("resume payload opens");
        let session = picker.sessions.first().expect("session row");
        for level in [
            ColorSupport::TrueColor,
            ColorSupport::Ansi256,
            ColorSupport::Ansi16,
            ColorSupport::Mono,
        ] {
            let bg = selection_row_bg_at(level);
            let secondary = selection_secondary_fg_at(level);
            for width in [24usize, 40, 72] {
                let layout = SessionRowLayout::for_rows(
                    Some(width),
                    picker.tz_offset_minutes,
                    std::iter::once((session, 1, true, false)),
                );
                let line = session_row_line_at(
                    level,
                    session,
                    true,
                    layout,
                    false,
                    picker.tz_offset_minutes,
                    FoldMark::Collapsed,
                    "│  ",
                    Some(("← 父", "← 父")),
                );
                assert_eq!(line.width(), width, "{level:?}/{width}: band range");
                assert_eq!(line.style.bg, Some(bg));
                assert!(line.to_string().starts_with("▎ "));
                assert!(
                    line.spans.iter().all(|span| span.style.bg == Some(bg)),
                    "{level:?}/{width}: full range carries the band"
                );
                assert!(
                    level == ColorSupport::Mono
                        || line
                            .spans
                            .iter()
                            .filter_map(|span| span.style.fg)
                            .all(|fg| fg != bg),
                    "{level:?}/{width}: no unreadable pair"
                );
                assert!(
                    line.spans
                        .iter()
                        .filter(|span| span.style.fg == Some(secondary))
                        .count()
                        >= 2,
                    "{level:?}/{width}: tree/time remain secondary copy"
                );
            }
        }
    }
}
