//! non-durable submission-queue projection and panel.
//!
//! The rows come from the host's merge of the official DSH Inbox and the
//! process-local admission lane. This module owns presentation/navigation
//! only. The host owns the originals, their revisions and the capabilities
//! for each row. Long messages are fetched only when opened.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEventKind};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use serde_json::{Value, json};
use unicode_width::UnicodeWidthStr;

use crate::dto::TuiAction;
use crate::i18n::{k, tr, tw};
use crate::list_input::step_selection;
use crate::tui::ui_runtime::{UiDeclaration, UiIntent, UiLeaf};

/// One per-row action the current snapshot allows. Rendering, mouse hit
/// testing and keyboard dispatch all consume the same enum, so a button and
/// its key can never disagree about what they do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueAction {
    View,
    Edit,
    SendNow,
    Cancel,
}

/// A compact menu is the narrow/touch affordance: the same actions as the
/// wide row buttons, but reachable by clicking the message row.
#[derive(Debug, Clone, PartialEq, Eq)]
struct QueueActionMenu {
    id: String,
    selected: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum QueueHover {
    Row(String),
    Action(String, Option<u32>, QueueAction),
    Menu(usize),
}

/// One painted body row. `action_spans` are relative display columns; binding
/// the block to an absolute rect turns them into hit rectangles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaintedRow {
    line_index: usize,
    item_id: Option<String>,
    menu_index: Option<usize>,
    action_spans: Vec<(QueueAction, usize, usize)>,
    rect: Option<Rect>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SubmissionQueueItem {
    pub id: String,
    pub revision: Option<u32>,
    pub kind: String,
    pub state: String,
    /// Local admission, one of the two Inbox targets, a claim, or an uncertain promotion.
    pub phase: String,
    pub summary: String,
    pub cancellable: bool,
    pub steerable: bool,
    pub text: Option<String>,
    pub editable: bool,
    pub viewable: bool,
}

impl SubmissionQueueItem {
    /// Pending for the next step. A wake may consume it, but bulk clear must preserve it.
    pub fn host_stepped(&self) -> bool {
        self.phase == "host-stepped"
    }

    /// A claim can return before the host opens the step.
    pub fn host_claimed(&self) -> bool {
        self.phase == "host-claimed"
    }

    /// A durable Inbox `next-turn` row eligible for bulk clear.
    pub fn host_unclaimed(&self) -> bool {
        self.phase == "host-queued" && !self.producer()
    }

    fn producer(&self) -> bool {
        matches!(self.kind.as_str(), "context" | "reply")
    }

    fn pending(&self) -> bool {
        !self.producer() && !self.host_claimed() && self.phase != "dispatch-unknown"
    }

    fn clearable(&self) -> bool {
        self.pending()
            && self.cancellable
            && matches!(self.phase.as_str(), "staged" | "host-queued")
    }

    fn stamp(&self, mut action: TuiAction) -> TuiAction {
        action.snapshot_id = self.revision;
        action
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Activity {
    #[default]
    Unspecified,
    Idle,
    Running,
    Stopping,
    Stopped,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Wake {
    #[default]
    None,
    Pending,
    Requested,
    Unknown,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum QueuePanel {
    #[default]
    Closed,
    /// Auto-opened or blurred. Close when the last active row leaves.
    Auto,
    /// An explicitly opened panel can keep receipts without keeping focus.
    Visible,
    Focused,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SubmissionQueue {
    items: Vec<SubmissionQueueItem>,
    panel: QueuePanel,
    selected: usize,
    hover: Option<QueueHover>,
    menu: Option<QueueActionMenu>,
    /// A slow submission can reach the Inbox after turn/end. Keep this reason
    /// until the next turn, even when there is nothing to show yet.
    pause: Option<QueuePause>,
    activity: Activity,
    wake: Wake,
    clear_scope: Option<Vec<(String, Option<u32>)>>,
    painted: Vec<PaintedRow>,
    view_request: Option<(String, String)>,
}

/// Localized stop or failure reason, without provider diagnostics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuePause {
    pub reason: String,
}

/// Mouse result: `consumed` means the queue owned the event (selection/hover/
/// click); `action` is the exact action the snapshot still allowed at click
/// time. A stale painted button never acts on a row that has changed.
#[derive(Debug, Clone, Default)]
pub struct QueueMouse {
    /// The queue owns the event (inside its painted geometry).
    pub consumed: bool,
    /// Presentation changed (hover entered/left) even if the event should
    /// still reach the composer/Timeline underneath.
    pub dirty: bool,
    pub action: Option<TuiAction>,
}

impl SubmissionQueue {
    pub fn apply_payload(&mut self, payload: &Value, open: bool) {
        let selected_id = self
            .items
            .get(self.selected)
            .filter(|item| !item.host_claimed())
            .map(|item| item.id.clone());
        let old_menu = self.menu.as_ref().and_then(|menu| {
            self.items
                .iter()
                .find(|row| row.id == menu.id)
                .map(|row| (row.revision, Self::action_in_order(row)))
        });
        if let Some(activity) = payload.get("activity").and_then(Value::as_str) {
            self.activity = match activity {
                "idle" => Activity::Idle,
                "running" => Activity::Running,
                "stopping" => Activity::Stopping,
                "stopped" => Activity::Stopped,
                _ => Activity::Unspecified,
            };
            if self.activity == Activity::Running {
                self.pause = None;
            }
            self.wake = match payload.get("wake").and_then(Value::as_str) {
                Some("pending") => Wake::Pending,
                Some("requested") => Wake::Requested,
                Some("unknown") => Wake::Unknown,
                _ => Wake::None,
            };
        }
        self.items = payload
            .get("items")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(parse_item)
            .collect();
        self.selected = selected_id
            .and_then(|id| self.items.iter().position(|item| item.id == id))
            .unwrap_or_else(|| self.selected.min(self.items.len().saturating_sub(1)));
        if self
            .clear_scope
            .as_ref()
            .is_some_and(|old| *old != self.withdrawals())
        {
            self.clear_scope = None;
        }
        if self.items.is_empty() {
            self.wake = Wake::None;
            self.close();
            return;
        }
        if open {
            self.open();
        } else if self.active_len() == 0 {
            match self.panel {
                QueuePanel::Auto => self.close(),
                QueuePanel::Focused => {
                    self.panel = QueuePanel::Visible;
                    self.menu = None;
                }
                QueuePanel::Closed | QueuePanel::Visible => {}
            }
        }
        // A vanished row invalidates its hover/menu target immediately; acting
        // on the painted rect afterwards must not fall through to another row.
        if let Some(id) = self.hovered_id().map(str::to_string)
            && !self.items.iter().any(|item| item.id == id)
        {
            self.hover = None;
        }
        if let Some(menu) = &self.menu {
            let current = self
                .items
                .iter()
                .find(|row| row.id == menu.id)
                .map(|row| (row.revision, Self::action_in_order(row)));
            if current != old_menu {
                self.close_menu();
            }
        }
    }

    /// （队列可见性三反馈之面板自动弹出）：0→N 边沿触发自动 open。
    /// visible-only：不抢焦点、不夺键（键盘所有权由 `queue_has_keyboard` 在
    /// 分发时判定）。`before` = 本次快照前的条目数；显式 open（`/queue`）
    /// 不受影响。初始快照即非空只在真实入队时发生（快照仅随队列变更推送），
    /// 边沿条件天然排除静止启动面。
    /// Rows that are real queue work (locally staged / host rows). Claim
    /// receipts are excluded: a normal message's claim must not pop the queue
    /// panel, and a receipt-only snapshot is not "the queue became non-empty".
    pub fn active_len(&self) -> usize {
        self.items
            .iter()
            .filter(|item| !item.host_claimed() && !item.producer())
            .count()
    }

    pub fn auto_open_edge(&mut self, before_active: usize) {
        if before_active == 0 && !self.is_open() && self.active_len() > 0 {
            self.panel = QueuePanel::Auto;
        }
    }

    pub fn is_open(&self) -> bool {
        self.panel != QueuePanel::Closed
    }

    pub fn has_keyboard(&self) -> bool {
        self.panel == QueuePanel::Focused
    }

    pub fn open(&mut self) {
        self.clear_scope = None;
        self.panel = if self.active_len() > 0 {
            QueuePanel::Focused
        } else {
            QueuePanel::Visible
        };
        self.menu = None;
        self.selected = self.selected.min(self.items.len().saturating_sub(1));
    }

    /// Return the keyboard to the composer and restore auto-close on drain.
    pub fn make_visible_only(&mut self) {
        self.clear_scope = None;
        if self.is_open() {
            self.panel = QueuePanel::Auto;
        }
        self.menu = None;
    }

    pub fn close(&mut self) {
        self.clear_scope = None;
        self.panel = QueuePanel::Closed;
        self.menu = None;
        self.hover = None;
    }

    pub fn menu_open(&self) -> bool {
        self.menu.is_some()
    }

    pub fn close_menu(&mut self) {
        self.menu = None;
    }

    /// 快照条目（只读投影；队列段与乐观气泡的数据源）。
    pub fn items(&self) -> &[SubmissionQueueItem] {
        &self.items
    }

    pub fn set_pause(&mut self, reason: String) {
        self.pause = Some(QueuePause { reason });
    }

    pub fn clear_pause(&mut self) {
        self.pause = None;
        // Durable turn/start may arrive after the driver has already
        // published the current running projection and its wake receipt.
        if self.activity != Activity::Running {
            self.wake = Wake::None;
        }
        self.activity = Activity::Running;
    }

    pub fn pause(&self) -> Option<&QueuePause> {
        self.pause
            .as_ref()
            .filter(|_| self.items.iter().any(SubmissionQueueItem::pending))
    }

    pub fn can_clear(&self) -> bool {
        self.items.iter().any(SubmissionQueueItem::clearable)
    }

    fn withdrawals(&self) -> Vec<(String, Option<u32>)> {
        self.items
            .iter()
            .filter(|row| row.clearable())
            .map(|row| (row.id.clone(), row.revision))
            .collect()
    }

    pub fn can_resume(&self) -> bool {
        // An ordinary first attachment is still preparing its own followup.
        // Before it reaches the Inbox, only a stop or failure needs a wake.
        self.wake == Wake::None
            && self.items.iter().any(|item| {
                item.pending()
                    && (self.pause.is_some()
                        || matches!(self.activity, Activity::Stopping | Activity::Stopped)
                        || (self.activity == Activity::Idle && item.phase != "staged"))
            })
    }

    fn confirm_clear(&mut self) -> Option<TuiAction> {
        let rows = self.withdrawals();
        if rows.is_empty() {
            self.clear_scope = None;
            return None;
        }
        if self.clear_scope.as_ref() != Some(&rows) {
            self.clear_scope = Some(rows);
            return None;
        }
        self.clear_scope = None;
        let mut action = TuiAction::queue_clear_unclaimed();
        let values: Vec<_> = rows
            .into_iter()
            .map(|(id, revision)| json!({"id": id, "revision": revision}))
            .collect();
        action.values = Some([("rows".to_string(), json!(values))].into());
        Some(action)
    }

    pub fn unclaimed_host_count(&self) -> usize {
        self.items
            .iter()
            .filter(|item| item.host_unclaimed())
            .count()
    }

    /// Local staged rows that have not reached the host yet.
    pub fn staged_count(&self) -> usize {
        self.items
            .iter()
            .filter(|item| item.phase == "staged")
            .count()
    }

    /// Show one current headline. A claim describes only that message. New
    /// user input, the draft and the remaining queue never inherit its fate.
    fn headline(&self) -> Option<&'static str> {
        match self.wake {
            Wake::Requested => return Some(tr(k::QUEUE_REQUESTED)),
            Wake::Pending => return Some(tr(k::QUEUE_WAITING_TO_WAKE)),
            Wake::Unknown => return Some(tr(k::QUEUE_WAKE_UNKNOWN)),
            Wake::None => {}
        }
        if self.activity == Activity::Stopping {
            return Some(tr(k::QUEUE_STOPPING));
        }
        if self.can_resume() {
            if self.items.iter().any(|item| item.kind == "context") {
                return Some(tr(k::QUEUE_CONTEXT_ORDER));
            }
            return Some(tr(k::QUEUE_WAITING));
        }
        if self
            .items
            .iter()
            .any(|item| item.phase == "dispatch-unknown")
        {
            return Some(tr(k::QUEUE_UNKNOWN));
        }
        if self.active_len() == 0 && self.items.iter().any(|item| item.host_claimed()) {
            return Some(tr(k::QUEUE_STATE_CLAIMED));
        }
        None
    }

    fn title_line(&self, width: usize) -> Line<'static> {
        let mut labels = Vec::new();
        if let Some(scope) = &self.clear_scope {
            labels.push(tw!(k::QUEUE_CLEAR_CONFIRM, "n" => scope.len()));
        } else {
            let headline = self.headline();
            let context = self.items.iter().any(|item| item.kind == "context");
            if self.activity == Activity::Stopped && self.wake == Wake::None {
                labels.push(tr(k::TOOL_STATUS_STOPPED).to_owned());
            }
            if let Some(label) = headline {
                // Keep both keyboard actions on a narrow, stopped queue. The row
                // itself still identifies the host context.
                let compact = label == tr(k::QUEUE_CONTEXT_ORDER)
                    && self.activity == Activity::Stopped
                    && self.has_keyboard()
                    && Self::compact_at(width);
                labels.push(
                    if compact {
                        tr(k::QUEUE_IN_ORDER)
                    } else {
                        label
                    }
                    .to_owned(),
                );
            }
            if context && headline != Some(tr(k::QUEUE_CONTEXT_ORDER)) {
                labels.push(tr(k::QUEUE_IN_ORDER).to_owned());
            }
            if self.can_resume() {
                labels.push(
                    tr(if self.has_keyboard() {
                        k::QUEUE_RESUME
                    } else {
                        k::QUEUE_FOCUS
                    })
                    .to_owned(),
                );
            }
            if self.has_keyboard() && self.can_clear() && !self.menu_open() {
                let clear = tr(k::QUEUE_CLEAR);
                if labels.join(" ").width() + clear.width() + 1 <= width || labels.is_empty() {
                    labels.push(clear.to_owned());
                }
            }
        }

        // Narrow panels keep complete actions and the delivery state before
        // spending space on the redundant heading, reason and count.
        let mut text = tr(k::QUEUE_TITLE).to_owned();
        if !labels.is_empty() {
            let actions = labels.join(" · ");
            let long = format!("{text} · {actions}");
            let compact = labels.join(" ");
            text = if long.width() <= width || width < 24 {
                long
            } else if text.width() + 1 + compact.width() <= width {
                format!("{text} {compact}")
            } else if actions.width() <= width {
                actions
            } else {
                compact
            };
        }
        let mut extra = |label: &str| {
            if text.width() + 3 + label.width() <= width {
                text.push_str(" · ");
                text.push_str(label);
            }
        };
        if self.clear_scope.is_none() {
            if let Some(pause) = self.pause()
                && !matches!(self.activity, Activity::Stopping | Activity::Stopped)
                && self.wake == Wake::None
            {
                extra(&pause.reason);
            }
            let count = self.held_count();
            if count > 0 {
                extra(&tw!(k::QUEUE_UNSENT, "n" => count));
            }
        }
        let color = if self.clear_scope.is_some() || self.can_resume() || self.wake == Wake::Unknown
        {
            crate::theme::palette().warning
        } else {
            crate::theme::palette().accent_info
        };
        Line::from(Span::styled(
            truncate_by_width(&text, width),
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        ))
    }

    /// 行级编辑可达性 —— 生产快照用 `editable` 能力位；
    /// 旧夹具没有该字段时沿用 prompt 行的历史语义（测试兼容，不是第二判定）。
    pub fn editable(item: &SubmissionQueueItem) -> bool {
        item.editable
    }

    fn selected_editable(&self) -> Option<&SubmissionQueueItem> {
        let item = self.items.get(self.selected)?;
        Self::editable(item).then_some(item)
    }

    /// 当前选中行能否转成底座 steer（仅运行中的 next-turn 行；空闲状态不
    /// 把“立即发送”伪装成 followup）。
    fn selected_steerable(&self) -> Option<&SubmissionQueueItem> {
        self.items.get(self.selected).filter(|item| item.steerable)
    }

    fn selected_viewable(&self) -> Option<&SubmissionQueueItem> {
        self.items.get(self.selected).filter(|item| item.viewable)
    }

    /// Selected row id (tests and mouse revalidation).
    pub fn selected_id(&self) -> Option<&str> {
        self.items.get(self.selected).map(|item| item.id.as_str())
    }

    pub fn selected_index(&self) -> usize {
        self.selected
    }

    fn action_allowed(item: &SubmissionQueueItem, action: QueueAction) -> bool {
        match action {
            QueueAction::View => item.viewable,
            QueueAction::Edit => item.editable,
            QueueAction::SendNow => item.steerable,
            QueueAction::Cancel => item.cancellable,
        }
    }

    fn action_in_order(item: &SubmissionQueueItem) -> Vec<QueueAction> {
        let mut actions = Vec::new();
        if item.viewable {
            actions.push(QueueAction::View);
        }
        if item.editable {
            actions.push(QueueAction::Edit);
        }
        if item.steerable {
            actions.push(QueueAction::SendNow);
        }
        if item.cancellable {
            actions.push(QueueAction::Cancel);
        }
        actions
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// （queue-count-align-grok）：「队列 N」chip 只数仍在
    /// 等待派发的 held 行。已交付的前台 shell（`state == "running"`）仍作为
    /// 队列行呈现（面板/派发/自动弹出行为不变），但不进计数——对齐 Grok 的
    /// `visible_held_queue_len`（"excludes running and the send-now echo"，
    /// `G/app/agent_view/queue.rs:174-190` 过滤 `current_prompt_id` 与
    /// send-now 回显后计数）。`preparing`（已交付非 shell 消息）仍是用户
    /// 视角的在途提交，计入。
    pub fn held_count(&self) -> usize {
        self.items
            .iter()
            .filter(|i| i.pending() && i.state != "running")
            .count()
    }

    pub fn summary(&self) -> Option<String> {
        let parts: Vec<_> = ["staged", "host-stepped", "host-queued", "dispatch-unknown"]
            .into_iter()
            .filter_map(|phase| {
                let count = self
                    .items
                    .iter()
                    .filter(|item| !item.producer() && item.phase == phase)
                    .count();
                (count > 0).then(|| format!("{} {count}", Self::row_state_label(phase)))
            })
            .collect();
        (!parts.is_empty()).then(|| tw!(k::QUEUE_SUMMARY, "parts" => parts.join(" / ")))
    }

    /// Consume a pending full-text view request. The TimelineModel opens the
    /// shared detached Viewer; the queue row is only the discoverable entry.
    pub fn take_view_request(&mut self) -> Option<(String, String)> {
        self.view_request.take()
    }

    fn request_view(&mut self, body: String) {
        self.view_request = Some((tr(k::QUEUE_VIEW_TITLE).to_string(), body));
    }

    /// Local text opens immediately; a row whose large text was omitted from
    /// the snapshot asks the host once through `queue-view`.
    fn view_action(&mut self, item: &SubmissionQueueItem) -> Option<TuiAction> {
        if !item.viewable {
            return None;
        }
        match item.text.clone() {
            Some(text) => {
                self.request_view(text);
                None
            }
            None => Some(item.stamp(TuiAction::queue_view(item.id.clone()))),
        }
    }

    pub fn handle_key(&mut self, key: &KeyEvent) -> Option<TuiAction> {
        if self.items.is_empty() {
            self.close();
            return None;
        }
        if !self.has_keyboard() {
            return None;
        }
        if key.kind != crossterm::event::KeyEventKind::Press
            && !matches!(key.code, KeyCode::Up | KeyCode::Down)
        {
            return None;
        }
        if key.code == KeyCode::Char('x') && key.modifiers == KeyModifiers::CONTROL {
            self.close_menu();
            return self.confirm_clear();
        }
        if !matches!(key.code, KeyCode::Up | KeyCode::Down) {
            self.clear_scope = None;
        }
        if self.menu.is_some() {
            match (key.code, key.modifiers) {
                (KeyCode::Esc | KeyCode::Tab, KeyModifiers::NONE) => {
                    self.close_menu();
                    self.make_visible_only();
                    return None;
                }
                (KeyCode::Up, KeyModifiers::NONE) => {
                    self.move_menu_selection(-1);
                    return None;
                }
                (KeyCode::Down, KeyModifiers::NONE) => {
                    self.move_menu_selection(1);
                    return None;
                }
                (KeyCode::Enter, KeyModifiers::NONE) => {
                    let action = self.menu_action();
                    self.close_menu();
                    return action;
                }
                _ => {
                    // Other direct keys keep working from the menu: close it
                    // and fall through to the row's ordinary action handling.
                    self.close_menu();
                }
            }
        }
        match (key.code, key.modifiers) {
            (KeyCode::Esc | KeyCode::Tab, KeyModifiers::NONE) => self.make_visible_only(),
            (KeyCode::Char('r'), KeyModifiers::NONE) if self.can_resume() => {
                self.wake = Wake::Pending;
                return Some(TuiAction::queue_resume_unclaimed());
            }
            (KeyCode::Up, KeyModifiers::NONE) => {
                self.selected = step_selection(self.selected, -1, self.items.len(), |_| true);
            }
            (KeyCode::Down, KeyModifiers::NONE) => {
                self.selected = step_selection(self.selected, 1, self.items.len(), |_| true);
            }
            (
                KeyCode::Char('x' | 'd') | KeyCode::Delete | KeyCode::Backspace,
                KeyModifiers::NONE,
            ) => {
                let item = self.items.get(self.selected)?;
                if item.cancellable {
                    return Some(item.stamp(TuiAction::queue_cancel(item.id.clone())));
                }
            }
            (KeyCode::Char('s'), KeyModifiers::NONE) => {
                let item = self.items.get(self.selected)?;
                if item.steerable {
                    return Some(item.stamp(TuiAction::queue_steer(item.id.clone())));
                }
            }
            // 队列焦点普通 Enter = `[Send now]`（仅对
            // 底座当前可 steer 的行），`e` 才进入编辑。Ctrl+Enter 保留为同一
            // Send now 的显式 chord；不可 steer 的行普通 Enter 是 no-op。
            (KeyCode::Char('e'), KeyModifiers::NONE) => {
                let item = self.selected_editable()?;
                return Some(item.stamp(TuiAction::queue_edit(item.id.clone())));
            }
            (KeyCode::Enter, KeyModifiers::NONE | KeyModifiers::CONTROL) => {
                let item = self.selected_steerable()?;
                return Some(item.stamp(TuiAction::queue_send_now(item.id.clone())));
            }
            // `v` opens the read-only full text. It does not enter edit and is
            // advertised only when the selected row really has a full text.
            (KeyCode::Char('v'), KeyModifiers::NONE) => {
                if let Some(item) = self.selected_viewable().cloned() {
                    return self.view_action(&item);
                }
            }
            _ => {}
        }
        None
    }

    /// Move the open action menu's highlight; stops at the first/last action
    /// the current snapshot still allows. The row list is not touched.
    fn move_menu_selection(&mut self, delta: isize) {
        let Some(id) = self.menu.as_ref().map(|menu| menu.id.clone()) else {
            return;
        };
        let count = self
            .items
            .iter()
            .find(|item| item.id == id)
            .map(|item| Self::action_in_order(item).len())
            .unwrap_or(0);
        if let Some(menu) = &mut self.menu {
            menu.selected = step_selection(menu.selected, delta, count, |_| true);
        }
    }

    fn menu_action(&mut self) -> Option<TuiAction> {
        let menu = self.menu.clone()?;
        let item = self.items.iter().find(|item| item.id == menu.id).cloned()?;
        let action = *Self::action_in_order(&item).get(menu.selected)?;
        self.action_for(&item, action)
    }

    fn action_for(&mut self, item: &SubmissionQueueItem, action: QueueAction) -> Option<TuiAction> {
        if !Self::action_allowed(item, action) {
            return None;
        }
        match action {
            QueueAction::View => self.view_action(item),
            QueueAction::Edit => Some(item.stamp(TuiAction::queue_edit(item.id.clone()))),
            QueueAction::SendNow => Some(item.stamp(TuiAction::queue_send_now(item.id.clone()))),
            QueueAction::Cancel => Some(item.stamp(TuiAction::queue_cancel(item.id.clone()))),
        }
    }

    fn hovered_id(&self) -> Option<&str> {
        match self.hover.as_ref()? {
            QueueHover::Row(id) | QueueHover::Action(id, _, _) => Some(id.as_str()),
            QueueHover::Menu(_) => None,
        }
    }

    fn hovered_action(&self, item_id: &str, action: QueueAction) -> bool {
        matches!(self.hover, Some(QueueHover::Action(ref id, _, ref a)) if id == item_id && *a == action)
    }

    fn row_is_hovered(&self, item_id: &str) -> bool {
        self.hovered_id() == Some(item_id)
    }

    pub fn render_lines(&self) -> Vec<Line<'static>> {
        self.render_lines_with(usize::MAX)
    }

    /// The dock reserves one line for queue actions when space allows.
    pub fn dock_lines(&mut self, height: usize, width: usize) -> Vec<Line<'static>> {
        self.painted.clear();
        if !self.is_open() || self.items.is_empty() {
            return Vec::new();
        }
        let height = height.max(1);
        if let Some(menu) = self.menu.clone() {
            let mut lines = Vec::new();
            self.paint_menu(&mut lines, menu, height, width);
            return lines;
        }
        let strip = (self.clear_scope.is_some()
            || (height > 1
                && (self.headline().is_some()
                    || (self.has_keyboard() && self.can_clear())
                    || self.items.iter().any(|item| item.kind == "context"))))
        .then(|| self.title_line(width));
        let mut lines: Vec<_> = strip.into_iter().collect();
        self.paint_rows(&mut lines, height, width);
        lines
    }

    fn paint_rows(&mut self, lines: &mut Vec<Line<'static>>, height: usize, width: usize) {
        let budget = height.saturating_sub(lines.len());
        let start = (self.selected + 1).saturating_sub(budget);
        let end = start.saturating_add(budget).min(self.items.len());
        for index in start..end {
            let (line, spans) = self.row_line(index, width, true);
            self.painted.push(PaintedRow {
                line_index: lines.len(),
                item_id: Some(self.items[index].id.clone()),
                menu_index: None,
                action_spans: spans,
                rect: None,
            });
            lines.push(line);
        }
    }

    pub fn overlay_lines(&mut self, width: usize) -> Vec<Line<'static>> {
        self.overlay_window(width, usize::MAX)
    }

    /// The Minimal sheet must scroll with the selection just like the dock.
    pub(crate) fn overlay_window(&mut self, width: usize, height: usize) -> Vec<Line<'static>> {
        self.painted.clear();
        if height == 0 {
            return Vec::new();
        }
        let mut lines = Vec::new();
        if height > 1 || self.clear_scope.is_some() {
            lines.push(self.title_line(width));
        }
        let content_height = height - usize::from(height > 2);
        if self.items.is_empty() {
            lines.push(Line::from(Span::styled(
                tr(k::QUEUE_EMPTY),
                crate::theme::muted(),
            )));
        } else if let Some(menu) = self.menu.clone() {
            self.paint_menu(&mut lines, menu, content_height, width);
        } else {
            self.paint_rows(&mut lines, content_height, width);
        }
        if lines.len() < height {
            lines.push(self.footer_line());
        }
        lines
    }

    /// Both modes get their hint from the same selected row, including
    /// read-only entries. Confirmation explains the scope instead.
    pub(crate) fn focused_hint(&self, minimal: bool, compact: bool) -> String {
        if self.menu_open() {
            return tr(k::QUEUE_FOOTER_MENU).to_owned();
        }
        if self.clear_scope.is_some() {
            return tr(k::QUEUE_CLEAR_EXCLUDES).to_owned();
        }
        let mut parts = Vec::new();
        if let Some(item) = self.items.get(self.selected) {
            for action in Self::action_in_order(item) {
                parts.push(tr(match action {
                    QueueAction::View if item.phase == "dispatch-unknown" => k::KEYS_QUEUE_CHECK,
                    QueueAction::View => k::KEYS_QUEUE_VIEW,
                    QueueAction::Edit => k::KEYS_QUEUE_EDIT,
                    QueueAction::SendNow => k::KEYS_QUEUE_STEER,
                    QueueAction::Cancel => k::KEYS_QUEUE_CANCEL,
                }));
            }
        }
        if compact && !parts.is_empty() {
            parts.push(tr(k::KEYS_QUEUE_MENU));
        }
        parts.push(tr(if minimal {
            k::QUEUE_FOOTER
        } else {
            k::KEYS_QUEUE_FOCUSED
        }));
        parts.join(" · ")
    }

    fn footer_line(&self) -> Line<'static> {
        let text = if self.has_keyboard() {
            self.focused_hint(true, false)
        } else if self.items.is_empty() {
            return Line::default();
        } else if self.active_len() == 0 {
            tr(k::QUEUE_FOOTER_RECEIPT).to_owned()
        } else {
            tr(k::QUEUE_FOOTER_PASSIVE).to_owned()
        };
        Line::from(Span::styled(text, crate::theme::muted()))
    }

    fn menu_action_line(
        action: QueueAction,
        selected: bool,
        hovered: bool,
        width: usize,
    ) -> Line<'static> {
        let marker = crate::selection::marker(selected, crate::theme::glyph(|g| &g.selection_bar));
        let label = match action {
            QueueAction::View => tr(k::QUEUE_MENU_VIEW),
            QueueAction::Edit => tr(k::QUEUE_MENU_EDIT),
            QueueAction::SendNow => tr(k::QUEUE_MENU_SEND),
            QueueAction::Cancel => tr(k::QUEUE_MENU_CANCEL),
        };
        let muted = crate::theme::palette().gray;
        let mut line = Line::from(vec![
            Span::styled(
                marker,
                Style::default().fg(if selected {
                    crate::theme::palette().text_primary
                } else {
                    muted
                }),
            ),
            Span::styled(
                label.to_string(),
                Style::default().fg(if selected {
                    crate::theme::palette().text_primary
                } else {
                    muted
                }),
            ),
        ]);
        if selected {
            line = crate::selection::selected(line, width);
        } else if hovered {
            for span in &mut line.spans {
                span.style = span.style.add_modifier(Modifier::UNDERLINED);
            }
            line = crate::selection::fill(line, width, crate::theme::hover_style());
        }
        line
    }

    /// Dock and overlay share the same scroll window and mouse targets.
    fn paint_menu(
        &mut self,
        lines: &mut Vec<Line<'static>>,
        menu: QueueActionMenu,
        height: usize,
        width: usize,
    ) {
        let Some(row) = self.items.iter().position(|item| item.id == menu.id) else {
            return;
        };
        if height.saturating_sub(lines.len()) > 1 {
            let (line, spans) = self.row_line(row, width, false);
            self.painted.push(PaintedRow {
                line_index: lines.len(),
                item_id: Some(menu.id),
                menu_index: None,
                action_spans: spans,
                rect: None,
            });
            lines.push(line);
        }
        let actions = Self::action_in_order(&self.items[row]);
        let budget = height.saturating_sub(lines.len());
        let start = (menu.selected + 1).saturating_sub(budget);
        for (index, action) in actions.iter().enumerate().skip(start).take(budget) {
            self.painted.push(PaintedRow {
                line_index: lines.len(),
                item_id: None,
                menu_index: Some(index),
                action_spans: vec![(*action, 0, width)],
                rect: None,
            });
            let hovered = matches!(self.hover, Some(QueueHover::Menu(i)) if i == index);
            lines.push(Self::menu_action_line(
                *action,
                index == menu.selected,
                hovered,
                width,
            ));
        }
    }

    fn row_state_label(phase: &str) -> &'static str {
        match phase {
            "dispatch-unknown" => tr(k::QUEUE_UNKNOWN),
            "host-claimed" => tr(k::QUEUE_STATE_CLAIMED),
            "host-stepped" => tr(k::QUEUE_STATE_STEERED),
            "staged" => tr(k::QUEUE_STATE_STAGED),
            _ => tr(k::QUEUE_STATE_QUEUED),
        }
    }

    fn row_line(
        &self,
        index: usize,
        width: usize,
        show_buttons: bool,
    ) -> (Line<'static>, Vec<(QueueAction, usize, usize)>) {
        let item = &self.items[index];
        let focused = self.has_keyboard();
        let selected = focused && index == self.selected;
        let hovered = self.row_is_hovered(&item.id);
        let menu_here = self.menu.as_ref().is_some_and(|menu| menu.id == item.id);
        let marker = if self.clear_scope.is_some() && item.clearable() {
            "×"
        } else if selected {
            crate::theme::glyph(|g| &g.selection_bar)
        } else {
            " "
        };
        // the row names its real authority/claim state, not just a
        // generic "queued": local staged (not yet handed off), host-queued
        // (unclaimed), host-stepped (attached to the step: a steer).
        let state = Self::row_state_label(&item.phase);
        // Queue vs steer must be readable on the row itself, not only inferred
        // from which hint bar is showing.
        let kind = match item.kind.as_str() {
            "context" => tr(k::QUEUE_KIND_CONTEXT),
            "reply" => tr(k::QUEUE_KIND_REPLY),
            "steer" => tr(k::QUEUE_KIND_STEER),
            "image" => tr(k::QUEUE_KIND_IMAGE),
            "shell" => tr(k::QUEUE_KIND_SHELL),
            _ => tr(k::QUEUE_KIND_QUEUE),
        };
        let show_actions =
            show_buttons && self.clear_scope.is_none() && !menu_here && (selected || hovered);
        let mut button_chain: Vec<(QueueAction, &'static str)> = Vec::new();
        if show_actions {
            if item.steerable {
                button_chain.push((QueueAction::SendNow, tr(k::QUEUE_BTN_SEND_NOW)));
            }
            if item.editable {
                button_chain.push((QueueAction::Edit, tr(k::QUEUE_BTN_EDIT)));
            }
            if item.cancellable {
                button_chain.push((QueueAction::Cancel, tr(k::QUEUE_BTN_CANCEL)));
            }
        }
        // Pad by DISPLAY columns, not chars: CJK labels are two columns wide.
        let kind_pad = " ".repeat(6usize.saturating_sub(UnicodeWidthStr::width(kind)));
        let mut prefix = match (Self::compact_at(width), item.kind.as_str()) {
            (true, "prompt") => format!("{marker} {state} "),
            (true, _) => format!("{marker} {kind} {state} "),
            _ => format!("{marker} {kind}{kind_pad}  {state} "),
        };
        let mut prefix_width = UnicodeWidthStr::width(prefix.as_str());
        let unbounded = width == usize::MAX;
        if !unbounded && prefix_width > width {
            prefix = truncate_by_width(&prefix, width);
            prefix_width = UnicodeWidthStr::width(prefix.as_str());
        }
        let mut action_spans = Vec::new();
        let (summary, pad, buttons_rendered) = if unbounded {
            let buttons = if button_chain.is_empty() {
                String::new()
            } else {
                format!(
                    "  {}",
                    button_chain
                        .iter()
                        .map(|(_, label)| *label)
                        .collect::<Vec<_>>()
                        .join(" ")
                )
            };
            let buttons_start = prefix_width + UnicodeWidthStr::width(item.summary.as_str());
            let mut cursor = buttons_start + usize::from(!buttons.is_empty()) * 2;
            for (i, (action, label)) in button_chain.iter().enumerate() {
                if i > 0 {
                    cursor += 1;
                }
                let label_width = UnicodeWidthStr::width(*label);
                action_spans.push((*action, cursor, label_width));
                cursor += label_width;
            }
            (item.summary.clone(), 0, buttons)
        } else {
            let button_width = |chain: &[(QueueAction, &'static str)]| {
                chain
                    .iter()
                    .map(|(_, button)| UnicodeWidthStr::width(*button))
                    .sum::<usize>()
                    + chain.len().saturating_sub(1)
            };
            let protect_send_now = button_chain
                .iter()
                .any(|(action, _)| *action == QueueAction::SendNow);
            // Never spend the last columns of the message on a button.
            // An image needs room for its attachment marker and the start of its caption.
            let preview = item
                .summary
                .width()
                .min(if item.kind == "image" { 12 } else { 3 });
            while !button_chain.is_empty()
                && prefix_width + preview + button_width(&button_chain) > width
            {
                if protect_send_now {
                    button_chain.pop();
                } else {
                    button_chain.remove(0);
                }
            }
            let buttons = button_chain
                .iter()
                .map(|(_, label)| *label)
                .collect::<Vec<_>>()
                .join(" ");
            let buttons_width = UnicodeWidthStr::width(buttons.as_str());
            let summary_budget = width
                .saturating_sub(prefix_width)
                .saturating_sub(buttons_width);
            let summary = truncate_by_width(&item.summary, summary_budget);
            let summary_width = UnicodeWidthStr::width(summary.as_str());
            let pad = summary_budget.saturating_sub(summary_width);
            let mut cursor = prefix_width + summary_width + pad;
            for (i, (action, label)) in button_chain.iter().enumerate() {
                if i > 0 {
                    cursor += 1;
                }
                let label_width = UnicodeWidthStr::width(*label);
                action_spans.push((*action, cursor, label_width));
                cursor += label_width;
            }
            (summary, pad, buttons)
        };
        let mut spans = vec![
            Span::styled(
                prefix,
                Style::default().fg(if selected {
                    crate::theme::palette().accent_info
                } else if hovered {
                    crate::theme::palette().text_primary
                } else {
                    crate::theme::palette().gray
                }),
            ),
            // Selected main copy takes the controlled primary role on the
            // blue fill. 16/Mono keep the terminal default (their Gray would
            // be darker than the DarkGray band); the action buttons below
            // resolve through the readable muted role plus the selected-row
            // remap.
            if selected {
                Span::styled(
                    summary,
                    Style::default().fg(crate::theme::selection_primary_fg()),
                )
            } else {
                Span::raw(summary)
            },
            Span::raw(" ".repeat(pad)),
        ];
        if !buttons_rendered.is_empty() {
            if unbounded {
                spans.push(Span::raw("  "));
            }
            let mut cursor = action_spans
                .first()
                .map(|(_, start, _)| *start)
                .unwrap_or(0);
            for (i, (action, label)) in button_chain.iter().enumerate() {
                if i > 0 {
                    spans.push(Span::raw(" "));
                    cursor += 1;
                }
                let style = if self.hovered_action(&item.id, *action) {
                    Style::default().fg(crate::theme::palette().accent_system)
                } else {
                    // Main's readable muted role; `selection::selected` later
                    // remaps it on the blue fill (16/Mono keeps terminal Gray).
                    crate::theme::muted()
                };
                let width = UnicodeWidthStr::width(*label);
                debug_assert_eq!(
                    cursor,
                    *action_spans
                        .iter()
                        .find(|(a, _, _)| a == action)
                        .map(|(_, s, _)| s)
                        .unwrap_or(&cursor)
                );
                spans.push(Span::styled(*label, style));
                cursor += width;
            }
        }
        let mut line = Line::from(spans);
        if selected {
            line = crate::selection::selected(line, width);
        } else if hovered {
            for span in &mut line.spans {
                span.style = span.style.add_modifier(Modifier::UNDERLINED);
            }
            line = crate::selection::fill(line, width, crate::theme::hover_style());
        }
        (line, action_spans)
    }

    /// All rows for natural sheet sizing, before clipping to the viewport.
    pub fn render_lines_with(&self, width: usize) -> Vec<Line<'static>> {
        let mut lines = vec![self.title_line(width)];
        if self.items.is_empty() {
            lines.push(Line::from(Span::styled(
                tr(k::QUEUE_EMPTY),
                crate::theme::muted(),
            )));
        } else if let Some(menu) = &self.menu {
            if let Some(index) = self.items.iter().position(|item| item.id == menu.id) {
                lines.push(self.row_line(index, width, false).0);
                let actions = Self::action_in_order(&self.items[index]);
                for (action_index, action) in actions.iter().enumerate() {
                    let hovered = matches!(
                        self.hover,
                        Some(QueueHover::Menu(i)) if i == action_index
                    );
                    lines.push(Self::menu_action_line(
                        *action,
                        action_index == menu.selected,
                        hovered,
                        width,
                    ));
                }
            }
        } else {
            for index in 0..self.items.len() {
                lines.push(self.row_line(index, width, true).0);
            }
        }
        lines.push(self.footer_line());
        lines
    }

    /// Bind the most recent dock/overlay paint to absolute screen geometry.
    /// Rendering and hit testing share these rectangles; a frame that did not
    /// paint the queue clears them so stale rows cannot be clicked.
    pub fn bind_dock(&mut self, rect: Rect) {
        self.bind_rect(rect);
    }

    pub fn bind_overlay(&mut self, rect: Rect) {
        self.bind_rect(rect);
    }

    fn bind_rect(&mut self, rect: Rect) {
        for row in &mut self.painted {
            let y = rect.y.saturating_add(row.line_index as u16);
            row.rect = (row.line_index < rect.height as usize)
                .then_some(Rect::new(rect.x, y, rect.width, 1));
        }
    }

    pub(crate) fn declare_rows(&self, ctx: &mut UiDeclaration<'_>) {
        for (offset, row) in self.painted.iter().enumerate() {
            let Some(area) = row.rect else { continue };
            if let Some(index) = row.menu_index {
                UiLeaf::click(UiIntent::Queue(QueueHover::Menu(index)))
                    .with_motion()
                    .declare(ctx, format!("queue-menu:{offset}"), area);
            } else if let Some(id) = &row.item_id {
                UiLeaf::click(UiIntent::Queue(QueueHover::Row(id.clone())))
                    .with_motion()
                    .declare(ctx, format!("queue-row:{offset}"), area);
                let revision = self
                    .items
                    .iter()
                    .find(|item| &item.id == id)
                    .and_then(|item| item.revision);
                for &(action, start, width) in &row.action_spans {
                    let action_area = Rect::new(area.x + start as u16, area.y, width as u16, 1)
                        .intersection(area);
                    UiLeaf::click(UiIntent::Queue(QueueHover::Action(
                        id.clone(),
                        revision,
                        action,
                    )))
                    .with_motion()
                    .declare(
                        ctx,
                        format!("queue-action:{offset}:{action:?}"),
                        action_area,
                    );
                }
            }
        }
    }

    pub(crate) fn clear_hover(&mut self) -> bool {
        self.hover.take().is_some()
    }

    fn focus_row(&mut self, id: &str) {
        if let Some(index) = self.items.iter().position(|item| item.id == id) {
            self.open();
            self.selected = index;
        }
    }

    /// Width threshold for the compact menu: row text plus the full button
    /// chain cannot fit comfortably, so a click on the message opens the menu.
    pub fn compact_at(width: usize) -> bool {
        width < 48
    }

    fn open_menu(&mut self, id: &str) {
        if self
            .items
            .iter()
            .any(|item| item.id == id && !Self::action_in_order(item).is_empty())
        {
            self.menu = Some(QueueActionMenu {
                id: id.to_string(),
                selected: 0,
            });
        }
    }

    /// Mouse routing for the queue dock/overlay. Hover only changes the hover
    /// state; it never moves selection or grabs focus. A click re-validates
    /// the painted action against the CURRENT snapshot before emitting it.
    pub(crate) fn handle_pointer(
        &mut self,
        kind: MouseEventKind,
        target: Option<QueueHover>,
    ) -> QueueMouse {
        if !self.is_open() || self.items.is_empty() {
            return QueueMouse::default();
        }
        match kind {
            MouseEventKind::Moved => {
                let hit = target;
                if hit == self.hover {
                    return QueueMouse::default();
                }
                let inside = hit.is_some();
                self.hover = hit;
                QueueMouse {
                    consumed: inside,
                    dirty: true,
                    action: None,
                }
            }
            MouseEventKind::Down(MouseButton::Left) => {
                self.clear_scope = None;
                let Some(hit) = target else {
                    self.hover = None;
                    return QueueMouse::default();
                };
                match hit {
                    QueueHover::Menu(index) => {
                        let stale = || QueueMouse {
                            consumed: true,
                            dirty: true,
                            action: None,
                        };
                        let Some(menu) = self.menu.clone() else {
                            return stale();
                        };
                        let Some(item) = self.items.iter().find(|item| item.id == menu.id) else {
                            self.menu = None;
                            return stale();
                        };
                        let actions = Self::action_in_order(item);
                        let Some(action) = actions.get(index).copied() else {
                            return stale();
                        };
                        let item = item.clone();
                        self.menu = Some(QueueActionMenu {
                            id: menu.id,
                            selected: index,
                        });
                        self.hover = Some(QueueHover::Menu(index));
                        let emitted = self.action_for(&item, action);
                        self.close_menu();
                        QueueMouse {
                            consumed: true,
                            dirty: true,
                            action: emitted,
                        }
                    }
                    QueueHover::Action(id, revision, action) => {
                        let Some(item) = self
                            .items
                            .iter()
                            .find(|item| item.id == id && item.revision == revision)
                            .cloned()
                        else {
                            self.hover = None;
                            return QueueMouse {
                                consumed: true,
                                dirty: true,
                                action: None,
                            };
                        };
                        if !Self::action_allowed(&item, action) {
                            self.hover = None;
                            return QueueMouse {
                                consumed: true,
                                dirty: true,
                                action: None,
                            };
                        }
                        self.focus_row(&id);
                        self.hover = Some(QueueHover::Action(id.clone(), revision, action));
                        let emitted = self.action_for(&item, action);
                        QueueMouse {
                            consumed: true,
                            dirty: true,
                            action: emitted,
                        }
                    }
                    QueueHover::Row(id) => {
                        if !self.items.iter().any(|item| item.id == id) {
                            self.hover = None;
                            return QueueMouse {
                                consumed: true,
                                dirty: true,
                                action: None,
                            };
                        }
                        // A second click/tap on the already-focused row opens
                        // the compact menu even on a wide terminal. Terminal
                        // mouse events cannot identify touch, so this is the
                        // explicit wide touch/pointer path; the first click
                        // only focuses/selects and never opens a menu.
                        let was_selected =
                            self.has_keyboard() && self.selected_id() == Some(id.as_str());
                        self.focus_row(&id);
                        self.hover = Some(QueueHover::Row(id.clone()));
                        let compact = self
                            .painted
                            .iter()
                            .find(|row| row.item_id.as_deref() == Some(id.as_str()))
                            .and_then(|row| row.rect.map(|rect| rect.width as usize))
                            .is_some_and(Self::compact_at);
                        if self.has_keyboard() && (compact || was_selected) {
                            self.open_menu(&id);
                        }
                        QueueMouse {
                            consumed: true,
                            dirty: true,
                            action: None,
                        }
                    }
                }
            }
            _ => QueueMouse::default(),
        }
    }

    #[cfg(test)]
    fn handle_mouse(&mut self, mouse: &crossterm::event::MouseEvent) -> QueueMouse {
        use crate::tui::ui_runtime::{UiRuntime, UiSurface};
        use ratatui::buffer::Buffer;

        let area = self
            .painted
            .iter()
            .filter_map(|row| row.rect)
            .reduce(Rect::union)
            .unwrap_or_default();
        let mut runtime = UiRuntime::default();
        runtime.workspace(
            &mut Buffer::empty(area),
            area,
            None,
            UiSurface::Workspace,
            |ctx| self.declare_rows(ctx),
        );
        let target = match runtime.mouse(*mouse) {
            Some(UiIntent::Queue(target)) => Some(target),
            _ => None,
        };
        self.handle_pointer(mouse.kind, target)
    }

    /// Test/inspection helper: absolute rectangle of a painted row action.
    pub fn action_rect(&self, item_id: &str, action: QueueAction) -> Option<Rect> {
        for row in &self.painted {
            let rect = row.rect?;
            if row.item_id.as_deref() != Some(item_id) {
                continue;
            }
            for (painted_action, start, width) in &row.action_spans {
                if *painted_action == action {
                    return Some(Rect::new(
                        rect.x.saturating_add(*start as u16),
                        rect.y,
                        *width as u16,
                        1,
                    ));
                }
            }
        }
        None
    }

    /// Test/inspection helper: absolute rectangle of a painted message row.
    pub fn row_rect(&self, item_id: &str) -> Option<Rect> {
        self.painted
            .iter()
            .find(|row| row.item_id.as_deref() == Some(item_id))
            .and_then(|row| row.rect)
    }

    /// Test hook: mark a row hovered exactly like a pointer move would.
    pub fn hover_row(&mut self, item_id: &str) {
        self.hover = Some(QueueHover::Row(item_id.to_string()));
    }
}

/// 按显示宽度截断（CJK 等宽字符安全；截断补 `…`）。
fn truncate_by_width(text: &str, budget: usize) -> String {
    // Queue summaries can contain emoji/combining clusters; reuse the shared
    // grapheme-safe truncation instead of splitting scalars.
    crate::selection::truncate(text, budget)
}

fn parse_item(value: &Value) -> Option<SubmissionQueueItem> {
    let object = value.as_object()?;
    let kind = object
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or("prompt")
        .to_string();
    let text = object
        .get("text")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .map(str::to_string);
    let phase = object
        .get("phase")
        .and_then(Value::as_str)
        .unwrap_or(if kind == "steer" {
            "host-stepped"
        } else {
            "host-queued"
        });
    let ordinary = !matches!(kind.as_str(), "context" | "reply")
        && matches!(phase, "staged" | "host-queued" | "host-stepped");
    let flag = |name: &str| object.get(name).and_then(Value::as_bool);
    Some(SubmissionQueueItem {
        id: object.get("id")?.as_str()?.to_string(),
        revision: object
            .get("revision")
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok()),
        state: object
            .get("state")
            .and_then(Value::as_str)
            .unwrap_or("queued")
            .to_string(),
        phase: phase.to_string(),
        summary: object
            .get("summary")
            .and_then(Value::as_str)
            .unwrap_or_else(|| tr(k::QUEUE_PENDING_FALLBACK))
            .to_string(),
        cancellable: ordinary && flag("cancellable").unwrap_or(false),
        steerable: ordinary && phase == "host-queued" && flag("steerable").unwrap_or(false),
        editable: ordinary
            && kind == "prompt"
            && phase != "host-stepped"
            && flag("editable").unwrap_or(true),
        viewable: (ordinary || phase == "dispatch-unknown")
            && flag("viewable").unwrap_or(text.is_some()),
        text: if ordinary { text } else { None },
        kind,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::MouseEvent;
    use crossterm::event::{KeyEvent, MouseButton, MouseEventKind};
    use serde_json::json;

    fn apply(queue: &mut SubmissionQueue, items: Value, open: bool) {
        queue.apply_payload(&json!({ "items": items }), open);
    }

    fn mouse(kind: MouseEventKind, column: u16, row: u16) -> MouseEvent {
        MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        }
    }

    fn dock(queue: &mut SubmissionQueue, width: u16) -> Rect {
        let lines = queue.dock_lines(4, width as usize);
        let rect = Rect::new(0, 10, width, lines.len() as u16);
        queue.bind_dock(rect);
        rect
    }

    #[test]
    fn held_count_excludes_running_rows_only() {
        // （queue-count-align-grok）：对齐 Grok
        // `visible_held_queue_len`（G/app/agent_view/queue.rs:174-190，
        // "excludes running and the send-now echo"）——运行中前台 shell
        // 仍是队列行（len 含它、面板行为不变），但不进「队列 N」计数；
        // queued 与 preparing 都是在途提交，计入。
        let mut queue = SubmissionQueue::default();
        apply(
            &mut queue,
            json!([
                {"id":"a","kind":"prompt","state":"queued","summary":"你好","cancellable":true,"steerable":true},
                {"id":"b","kind":"shell","state":"running","summary":"pnpm test","cancellable":false,"steerable":false},
                {"id":"c","kind":"prompt","state":"preparing","summary":"图片","cancellable":false,"steerable":false}
            ]),
            true,
        );
        assert_eq!(queue.len(), 3);
        assert_eq!(queue.held_count(), 2);

        apply(
            &mut queue,
            json!([
                {"id":"b","kind":"shell","state":"running","summary":"pnpm test","cancellable":false,"steerable":false}
            ]),
            true,
        );
        assert_eq!(queue.len(), 1);
        assert_eq!(queue.held_count(), 0);

        apply(
            &mut queue,
            json!([
                {"id":"d","kind":"prompt","state":"queued","summary":"x","cancellable":true,"steerable":false}
            ]),
            true,
        );
        assert_eq!(queue.held_count(), 1);
    }

    #[test]
    fn snapshot_panel_cancel_and_steer_only_advertised_rows() {
        let mut queue = SubmissionQueue::default();
        apply(
            &mut queue,
            json!([
                {"id":"a","kind":"prompt","state":"queued","summary":"你好","cancellable":true,"steerable":true},
                {"id":"b","kind":"shell","state":"running","summary":"pnpm test","cancellable":false,"steerable":false}
            ]),
            true,
        );
        assert_eq!(queue.len(), 2);
        assert_eq!(
            queue
                .handle_key(&KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE))
                .unwrap()
                .submission_id
                .as_deref(),
            Some("a")
        );
        assert_eq!(
            queue
                .handle_key(&KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE))
                .unwrap()
                .submission_id
                .as_deref(),
            Some("a")
        );
        queue.handle_key(&KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert!(
            queue
                .handle_key(&KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE))
                .is_none()
        );
        assert!(
            queue
                .render_lines()
                .iter()
                .any(|line| line.to_string().contains("pnpm test"))
        );
    }

    #[test]
    fn summary_counts_positions_not_the_admission_workers_state() {
        let mut queue = SubmissionQueue::default();
        apply(
            &mut queue,
            json!([
                {"id":"image","kind":"image","state":"preparing","phase":"staged"},
                {"id":"text","state":"queued","phase":"staged"},
                {"id":"steer","phase":"host-stepped"},
                {"id":"turn","phase":"host-queued"},
                {"id":"context","kind":"context","phase":"host-queued"},
                {"id":"answer","kind":"reply","phase":"host-stepped"},
                {"id":"taken","phase":"host-claimed"},
            ]),
            false,
        );
        let parts = format!(
            "{} 2 / {} 1 / {} 1",
            tr(k::QUEUE_STATE_STAGED),
            tr(k::QUEUE_STATE_STEERED),
            tr(k::QUEUE_STATE_QUEUED)
        );
        assert_eq!(
            queue.summary(),
            Some(tw!(k::QUEUE_SUMMARY, "parts" => parts))
        );
    }

    #[test]
    fn summary_closes_honestly_on_empty_snapshot() {
        let mut queue = SubmissionQueue::default();
        apply(&mut queue, json!([]), false);
        assert!(queue.summary().is_none());
        queue.open();
        assert!(queue.is_open());
        queue.handle_key(&KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(!queue.is_open());
    }

    #[test]
    fn tab_returns_keyboard_to_composer_and_keeps_the_pane_visible() {
        let mut queue = SubmissionQueue::default();
        apply(
            &mut queue,
            json!([
                {"id":"p1","kind":"prompt","state":"queued","summary":"排队","cancellable":true,"steerable":false}
            ]),
            true,
        );
        assert!(queue.has_keyboard());
        queue.handle_key(&KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert!(queue.is_open(), "Tab keeps the dock visible");
        assert!(!queue.has_keyboard(), "Tab returns input ownership");
    }

    #[test]
    fn bounded_queue_row_fills_the_selected_width_and_keeps_actions() {
        let mut queue = SubmissionQueue::default();
        apply(
            &mut queue,
            json!([
                {"id":"a","kind":"prompt","state":"queued","summary":"你好","cancellable":true,"steerable":true},
                {"id":"b","kind":"shell","state":"running","summary":"pnpm test","cancellable":false,"steerable":false}
            ]),
            true,
        );
        let lines = queue.render_lines_with(40);
        let selected = &lines[1];
        assert_eq!(selected.width(), 40, "焦点行铺满面板宽度");
        assert_eq!(
            selected.style.bg,
            Some(crate::theme::selection_row_bg()),
            "选中队列行使用共享焦点底"
        );
        assert!(selected.to_string().contains(tr(k::QUEUE_BTN_SEND_NOW)));
        assert!(!lines[2].to_string().contains(tr(k::QUEUE_BTN_EDIT)));
    }

    /// regression: the queue's selected row used ANSI 7 for its action
    /// buttons; that bypassed the palette and stayed unremapped on the blue
    /// fill. The buttons now resolve through the readable muted role and the
    /// selection remap; the summary keeps the terminal default foreground
    /// (still the brightest readable copy on 16-color/Mono bands).
    #[test]
    fn selected_queue_row_uses_controlled_copy_and_remapped_buttons() {
        let mut queue = SubmissionQueue::default();
        queue.apply_payload(
            &json!({"items": [{
                "id": "a", "kind": "prompt", "state": "queued",
                "summary": "hello", "cancellable": true, "steerable": true
            }]}),
            true,
        );
        let lines = queue.render_lines_with(60);
        let selected = lines
            .iter()
            .find(|line| line.style.bg == Some(crate::theme::selection_row_bg()))
            .expect("a selected queue row");
        let text = selected.to_string();
        assert!(text.contains("hello"), "{text}");
        assert!(text.contains(tr(k::QUEUE_BTN_SEND_NOW)), "{text}");
        assert!(text.contains(tr(k::QUEUE_BTN_CANCEL)), "{text}");

        let summary = selected
            .spans
            .iter()
            .find(|span| span.content.contains("hello"))
            .expect("summary span");
        assert_eq!(
            summary.style.fg,
            Some(crate::theme::selection_primary_fg()),
            "selected summary uses the pinned readable primary role"
        );
        let button = selected
            .spans
            .iter()
            .find(|span| span.content.contains(tr(k::QUEUE_BTN_CANCEL)))
            .expect("cancel button");
        assert_eq!(
            button.style.fg,
            Some(crate::theme::selection_secondary_fg()),
            "action buttons resolve on the selected fill"
        );
        for span in &selected.spans {
            if let Some(fg) = span.style.fg {
                assert!(
                    crate::theme::is_selection_foreground(fg),
                    "selected row foreground stays readable: {span:?}"
                );
            }
        }
    }

    #[test]
    fn summary_truncation_never_splits_a_grapheme_cluster() {
        for cluster in ["👩‍💻", "🇨🇳", "👍🏽", "e\u{301}"] {
            let text = cluster.repeat(6);
            let fitted = truncate_by_width(&text, 4);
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

    struct LocaleGuard(crate::i18n::Locale);

    impl Drop for LocaleGuard {
        fn drop(&mut self) {
            crate::i18n::set_locale(self.0);
        }
    }

    fn one_selected_prompt() -> SubmissionQueue {
        let mut queue = SubmissionQueue::default();
        apply(
            &mut queue,
            json!([
                {
                    "id": "a",
                    "kind": "prompt",
                    "state": "queued",
                    "summary": "a very long queued summary that never fits",
                    "cancellable": true,
                    "steerable": true
                }
            ]),
            true,
        );
        queue
    }

    fn three_rows() -> SubmissionQueue {
        let mut queue = SubmissionQueue::default();
        apply(
            &mut queue,
            json!([
                {"id":"a","kind":"prompt","state":"queued","summary":"a","cancellable":true,"steerable":false},
                {"id":"b","kind":"prompt","state":"queued","summary":"b","cancellable":true,"steerable":false},
                {"id":"c","kind":"prompt","state":"queued","summary":"c","cancellable":true,"steerable":false}
            ]),
            true,
        );
        queue
    }

    #[test]
    fn queue_rows_stop_at_both_ends_and_reverse_moves_immediately() {
        let mut queue = three_rows();
        assert_eq!(queue.selected_id(), Some("a"));
        queue.handle_key(&KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        assert_eq!(
            queue.selected_id(),
            Some("a"),
            "Up on the first row stays put"
        );
        queue.handle_key(&KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        queue.handle_key(&KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(queue.selected_id(), Some("c"));
        queue.handle_key(&KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(
            queue.selected_id(),
            Some("c"),
            "Down on the last row stays put"
        );
        queue.handle_key(&KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        assert_eq!(
            queue.selected_id(),
            Some("b"),
            "the reverse direction moves immediately"
        );
    }

    #[test]
    fn queue_action_menu_stops_at_both_ends() {
        let mut queue = one_selected_prompt();
        // A row that offers all four actions (view/edit/send-now/cancel).
        apply(
            &mut queue,
            json!([
                {
                    "id": "a",
                    "kind": "prompt",
                    "state": "queued",
                    "summary": "a",
                    "text": "a",
                    "cancellable": true,
                    "steerable": true,
                    "editable": true,
                    "viewable": true
                }
            ]),
            true,
        );
        queue.open_menu("a");
        assert_eq!(queue.menu.as_ref().unwrap().selected, 0);
        queue.handle_key(&KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        assert_eq!(
            queue.menu.as_ref().unwrap().selected,
            0,
            "Up on the first action stays put"
        );
        queue.handle_key(&KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        queue.handle_key(&KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        queue.handle_key(&KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(
            queue.menu.as_ref().unwrap().selected,
            3,
            "the last action is reachable"
        );
        queue.handle_key(&KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(
            queue.menu.as_ref().unwrap().selected,
            3,
            "Down on the last action stays put"
        );
        queue.handle_key(&KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        assert_eq!(queue.menu.as_ref().unwrap().selected, 2);
    }

    #[test]
    fn queue_hover_never_moves_the_selection_or_takes_the_keyboard() {
        let mut queue = three_rows();
        dock(&mut queue, 80);
        queue.make_visible_only();
        assert!(!queue.has_keyboard(), "the pane starts visible-only");
        let moved = mouse(MouseEventKind::Moved, 2, queue.row_rect("b").unwrap().y);
        let result = queue.handle_mouse(&moved);
        assert!(result.consumed, "hover inside the dock is consumed");
        assert_eq!(
            queue.selected_id(),
            Some("a"),
            "hover never moves the keyboard selection"
        );
        assert!(
            !queue.has_keyboard(),
            "hover never takes keyboard ownership"
        );
        assert_eq!(queue.hover, Some(QueueHover::Row("b".to_string())));
    }

    #[test]
    fn queue_selection_clamps_when_the_snapshot_shrinks() {
        let mut queue = three_rows();
        queue.handle_key(&KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        queue.handle_key(&KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(queue.selected_id(), Some("c"));
        apply(
            &mut queue,
            json!([
                {"id":"a","kind":"prompt","state":"queued","summary":"a","cancellable":true,"steerable":false}
            ]),
            true,
        );
        assert_eq!(
            queue.selected_id(),
            Some("a"),
            "a vanished tail row cannot leave the cursor out of range"
        );
        // Empty snapshots close the pane and never panic on arrows.
        apply(&mut queue, json!([]), true);
        queue.handle_key(&KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(queue.selected_id(), None);
    }

    /// For a steerable row, buttons are all-or-nothing PREFIXES of
    /// `[Send now][edit][cancel]` in priority order, the row never exceeds the
    /// real panel width, and the actual translated state width drives the budget.
    /// A row without Send now keeps
    /// the historical edit/cancel head-drop order.
    #[test]
    fn bounded_rows_drop_whole_buttons_and_never_exceed_the_real_width() {
        let original = crate::i18n::locale();
        let _guard = LocaleGuard(original);
        for (locale, widths) in [
            (crate::i18n::Locale::En, [24usize, 30, 40, 60]),
            (crate::i18n::Locale::Zh, [24, 30, 40, 60]),
        ] {
            crate::i18n::set_locale(locale);
            for width in widths {
                let mut queue = one_selected_prompt();
                let lines = queue.dock_lines(1, width);
                let line = &lines[0];
                let text = line.to_string();
                assert!(
                    line.width() <= width,
                    "{locale:?} width {width}: row overflows: {text:?} ({})",
                    line.width()
                );
                let send_btn = tr(k::QUEUE_BTN_SEND_NOW);
                let edit_btn = tr(k::QUEUE_BTN_EDIT);
                let cancel_btn = tr(k::QUEUE_BTN_CANCEL);
                let has_send = text.contains(send_btn);
                let has_edit = text.contains(edit_btn);
                let has_cancel = text.contains(cancel_btn);
                assert!(!has_edit || has_send, "{text:?}");
                assert!(!has_cancel || (has_send && has_edit), "{text:?}");
                let mut rest = text.as_str();
                while let Some(open) = rest.find('[') {
                    let tail = &rest[open..];
                    let Some(complete) = [send_btn, edit_btn, cancel_btn]
                        .into_iter()
                        .find(|button| tail.starts_with(button))
                    else {
                        panic!("split button fragment in {text:?}");
                    };
                    rest = &tail[complete.len()..];
                }
                assert!(!text.contains("never fits"), "{text:?}");
            }
        }
        crate::i18n::set_locale(crate::i18n::Locale::Zh);
        let mut queue = one_selected_prompt();
        let zh = queue.dock_lines(1, 40)[0].to_string();
        assert!(zh.contains(tr(k::QUEUE_BTN_SEND_NOW)), "{zh:?}");
        assert!(
            zh.contains(tr(k::QUEUE_BTN_EDIT)) && !zh.contains(tr(k::QUEUE_BTN_CANCEL)),
            "{zh:?}"
        );
        crate::i18n::set_locale(crate::i18n::Locale::En);
        let mut queue = one_selected_prompt();
        let en = queue.dock_lines(1, 40)[0].to_string();
        assert!(en.contains(tr(k::QUEUE_BTN_SEND_NOW)), "{en:?}");
        assert!(en.contains(tr(k::QUEUE_BTN_EDIT)), "{en:?}");
        assert!(!en.contains(tr(k::QUEUE_BTN_CANCEL)), "{en:?}");
        assert_eq!(UnicodeWidthStr::width(en.as_str()), 40, "{en:?}");

        let mut queue = one_selected_prompt();
        let narrow = queue.dock_lines(1, 30)[0].to_string();
        assert!(narrow.contains(tr(k::QUEUE_BTN_SEND_NOW)), "{narrow:?}");
        assert!(
            !narrow.contains(tr(k::QUEUE_BTN_EDIT)) && !narrow.contains(tr(k::QUEUE_BTN_CANCEL))
        );
        let mut queue = one_selected_prompt();
        let too_narrow = queue.dock_lines(1, 24)[0].to_string();
        assert!(
            !too_narrow.contains(tr(k::QUEUE_BTN_SEND_NOW)),
            "24 columns cannot fit Send now; the compact menu remains the honest path: {too_narrow:?}"
        );

        let mut queue = SubmissionQueue::default();
        apply(
            &mut queue,
            json!([{
                "id":"n","kind":"prompt","state":"queued",
                "summary":"a very long queued summary that never fits",
                "cancellable":true,"steerable":false,
                "editable":true,"viewable":true,
                "text":"a very long queued summary that never fits"
            }]),
            true,
        );
        let non_steerable = queue.dock_lines(1, 30)[0].to_string();
        assert!(
            !non_steerable.contains(tr(k::QUEUE_BTN_SEND_NOW)),
            "{non_steerable:?}"
        );
        assert!(
            !non_steerable.contains(tr(k::QUEUE_BTN_EDIT)),
            "{non_steerable:?}"
        );
        assert!(
            non_steerable.contains(tr(k::QUEUE_BTN_CANCEL)),
            "{non_steerable:?}"
        );
    }

    #[test]
    fn ctrl_enter_only_steers_a_running_steerable_row() {
        let mut queue = SubmissionQueue::default();
        apply(
            &mut queue,
            json!([
                {"id":"q","kind":"prompt","state":"queued","summary":"排队","cancellable":true,"steerable":false},
                {"id":"s","kind":"prompt","state":"queued","summary":"可转","cancellable":true,"steerable":true}
            ]),
            true,
        );
        assert!(
            queue
                .handle_key(&KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL))
                .is_none(),
            "idle/non-steerable rows are not sent as followups from the queue pane"
        );
        queue.handle_key(&KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(
            queue
                .handle_key(&KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL))
                .unwrap()
                .submission_id
                .as_deref(),
            Some("s")
        );
    }

    #[test]
    fn full_text_view_is_available_without_entering_edit() {
        let long = "长消息".repeat(80);
        let mut queue = SubmissionQueue::default();
        apply(
            &mut queue,
            json!([
                {
                    "id":"p1","kind":"prompt","state":"queued","summary":"长消息…",
                    "cancellable":true,"steerable":false,"editable":true,
                    "viewable":true,"text": long
                }
            ]),
            true,
        );
        assert!(
            queue
                .handle_key(&KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE))
                .is_none(),
            "viewing is local and does not emit a queue mutation"
        );
        let (title, body) = queue.take_view_request().expect("view requested");
        assert_eq!(title, tr(k::QUEUE_VIEW_TITLE));
        assert_eq!(body, long, "full text is not the bounded row summary");
        assert!(queue.take_view_request().is_none());
    }

    #[test]
    fn lazy_full_text_returns_a_host_fetch_action() {
        let mut queue = SubmissionQueue::default();
        apply(
            &mut queue,
            json!([{
                "id":"big","kind":"prompt","state":"queued","summary":"大消息…",
                "cancellable":true,"steerable":false,"editable":true,"viewable":true
            }]),
            true,
        );
        let action = queue
            .handle_key(&KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE))
            .expect("queue-view action");
        assert_eq!(action.r#type, "queue-view");
        assert_eq!(action.submission_id.as_deref(), Some("big"));
        assert!(
            queue.take_view_request().is_none(),
            "no local summary is shown as if it were the full text"
        );
    }

    #[test]
    fn hover_only_highlights_and_never_moves_selection_or_focus() {
        let mut queue = SubmissionQueue::default();
        apply(
            &mut queue,
            json!([
                {"id":"p1","kind":"prompt","state":"queued","summary":"第一行","cancellable":true,"steerable":true,"editable":true,"viewable":true,"text":"第一行"},
                {"id":"p2","kind":"prompt","state":"queued","summary":"第二行","cancellable":true,"steerable":true,"editable":true,"viewable":true,"text":"第二行"}
            ]),
            false,
        );
        queue.auto_open_edge(0);
        assert!(!queue.has_keyboard(), "auto-open is visible-only");
        dock(&mut queue, 80);
        let row = queue.row_rect("p2").expect("row painted");
        let result = queue.handle_mouse(&mouse(MouseEventKind::Moved, 4, row.y));
        assert!(result.consumed, "hover is redrawn");
        assert!(result.action.is_none());
        assert_eq!(
            queue.selected_id(),
            Some("p1"),
            "hover does not move selection"
        );
        assert!(!queue.has_keyboard(), "hover never takes focus");
        let lines = queue.render_lines_with(80);
        let text = lines
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("第二行"), "{text}");
        assert!(
            lines.iter().any(|line| line.to_string().contains("第二行")
                && line.to_string().contains(tr(k::QUEUE_BTN_EDIT))),
            "hover reveals that row's action buttons without a focus fill"
        );
    }

    #[test]
    fn click_row_focuses_and_wide_click_does_not_open_the_compact_menu() {
        let mut queue = SubmissionQueue::default();
        apply(
            &mut queue,
            json!([
                {"id":"p1","kind":"prompt","state":"queued","summary":"第一行","cancellable":true,"steerable":true,"editable":true,"viewable":true,"text":"第一行"}
            ]),
            false,
        );
        queue.auto_open_edge(0);
        dock(&mut queue, 80);
        let row = queue.row_rect("p1").expect("row painted");
        let result = queue.handle_mouse(&mouse(MouseEventKind::Down(MouseButton::Left), 4, row.y));
        assert!(result.consumed);
        assert!(queue.has_keyboard(), "click takes keyboard ownership");
        assert_eq!(queue.selected_id(), Some("p1"));
        assert!(!queue.menu_open(), "wide screens keep the Grok row buttons");
    }

    #[test]
    fn clicking_a_row_action_hits_that_message_and_that_action() {
        let mut queue = SubmissionQueue::default();
        apply(
            &mut queue,
            json!([
                {"id":"p1","kind":"prompt","state":"queued","summary":"第一行","cancellable":true,"steerable":true,"editable":true,"viewable":true,"text":"第一行"},
                {"id":"p2","kind":"prompt","state":"queued","summary":"第二行","cancellable":true,"steerable":true,"editable":true,"viewable":true,"text":"第二行"}
            ]),
            true,
        );
        queue.handle_key(&KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        dock(&mut queue, 80);
        let edit = queue
            .action_rect("p2", QueueAction::Edit)
            .expect("edit button");
        let click = mouse(MouseEventKind::Down(MouseButton::Left), edit.x + 1, edit.y);
        let result = queue.handle_mouse(&click);
        assert_eq!(
            result
                .action
                .as_ref()
                .and_then(|a| a.submission_id.as_deref()),
            Some("p2")
        );
        assert_eq!(
            result.action.as_ref().map(|a| a.r#type.as_str()),
            Some("queue-edit")
        );
        assert_eq!(
            queue.selected_id(),
            Some("p2"),
            "acting focuses the hit row"
        );
    }

    #[test]
    fn send_now_and_cancel_buttons_hit_their_own_actions() {
        let mut queue = SubmissionQueue::default();
        apply(
            &mut queue,
            json!([
                {"id":"p1","kind":"prompt","state":"queued","summary":"第一行","cancellable":true,"steerable":true,"editable":true,"viewable":true,"text":"第一行"}
            ]),
            true,
        );
        dock(&mut queue, 80);
        for (action, expected) in [
            (QueueAction::SendNow, "queue-send-now"),
            (QueueAction::Cancel, "queue-cancel"),
        ] {
            let rect = queue.action_rect("p1", action).expect("action button");
            let result = queue.handle_mouse(&mouse(
                MouseEventKind::Down(MouseButton::Left),
                rect.x + 1,
                rect.y,
            ));
            let emitted = result.action.expect("action emitted");
            assert_eq!(emitted.r#type, expected);
            assert_eq!(emitted.submission_id.as_deref(), Some("p1"));
        }
    }

    #[test]
    fn read_only_rows_offer_no_empty_menu_or_unavailable_focus_key() {
        let mut queue = SubmissionQueue::default();
        apply(
            &mut queue,
            json!([
                {"id":"context","kind":"context","phase":"host-queued"},
                {"id":"reply","kind":"reply","phase":"host-queued"},
                {"id":"taken","phase":"host-claimed"},
                {"id":"live","text":"B","viewable":true}
            ]),
            true,
        );
        dock(&mut queue, 40);
        for id in ["context", "reply", "taken"] {
            let row = queue.row_rect(id).unwrap();
            queue.handle_mouse(&mouse(MouseEventKind::Down(MouseButton::Left), 2, row.y));
            assert!(!queue.menu_open(), "{id}");
        }
        apply(
            &mut queue,
            json!([{"id":"taken","phase":"host-claimed"}]),
            false,
        );
        let hint = queue.overlay_lines(40).last().unwrap().to_string();
        assert!(!hint.contains("Tab") && hint.contains("Ctrl+G"), "{hint}");
    }

    #[test]
    fn last_menu_action_stays_visible_and_clickable_when_height_is_limited() {
        for overlay in [false, true] {
            let mut queue = SubmissionQueue::default();
            apply(
                &mut queue,
                json!([
                    {"id":"b","revision":9,"summary":"B","text":"B","cancellable":true,"steerable":true,"editable":true,"viewable":true}
                ]),
                true,
            );
            queue.open_menu("b");
            for _ in 0..3 {
                queue.handle_key(&KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
            }
            let lines = if overlay {
                queue.overlay_window(40, 4)
            } else {
                queue.dock_lines(2, 40)
            };
            let y = lines
                .iter()
                .position(|line| line.to_string().contains(tr(k::QUEUE_MENU_CANCEL)))
                .unwrap();
            assert!(!queue.focused_hint(overlay, true).contains("Esc/Tab"));
            let rect = Rect::new(0, 0, 40, lines.len() as u16);
            if overlay {
                queue.bind_overlay(rect);
            } else {
                queue.bind_dock(rect);
            }
            let action = queue
                .handle_mouse(&mouse(MouseEventKind::Down(MouseButton::Left), 2, y as u16))
                .action
                .unwrap();
            assert_eq!(action.r#type, "queue-cancel");
            assert_eq!(action.snapshot_id, Some(9));
        }
    }

    #[test]
    fn menu_escape_returns_the_keyboard_in_one_press() {
        let mut queue = SubmissionQueue::default();
        apply(
            &mut queue,
            json!([
                {"id":"p1","kind":"prompt","state":"queued","summary":"窄屏","cancellable":true,"steerable":true,"editable":true,"viewable":true,"text":"窄屏"}
            ]),
            true,
        );
        dock(&mut queue, 40);
        let row = queue.row_rect("p1").expect("row painted");
        queue.handle_mouse(&mouse(MouseEventKind::Down(MouseButton::Left), 2, row.y));
        assert!(queue.menu_open());
        queue.handle_key(&KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(!queue.menu_open());
        assert!(
            !queue.has_keyboard(),
            "Esc returns input instead of closing menu only"
        );
        assert!(queue.is_open(), "the queue stays visible");
    }

    #[test]
    fn second_click_on_the_selected_wide_row_opens_the_menu() {
        let mut queue = SubmissionQueue::default();
        apply(
            &mut queue,
            json!([
                {"id":"p1","kind":"prompt","state":"queued","summary":"宽屏","cancellable":true,"steerable":true,"editable":true,"viewable":true,"text":"宽屏"}
            ]),
            false,
        );
        queue.auto_open_edge(0);
        dock(&mut queue, 80);
        let row = queue.row_rect("p1").expect("row painted");
        let click = mouse(MouseEventKind::Down(MouseButton::Left), 4, row.y);
        queue.handle_mouse(&click);
        assert!(queue.has_keyboard());
        assert!(!queue.menu_open(), "first click only focuses/selects");
        queue.handle_mouse(&click);
        assert!(
            queue.menu_open(),
            "second click/tap exposes the compact menu on wide screens"
        );
    }

    #[test]
    fn minimal_footer_names_only_the_selected_rows_capabilities() {
        let mut queue = SubmissionQueue::default();
        apply(
            &mut queue,
            json!([
                {"id":"s","kind":"steer","state":"queued","summary":"转向消息","cancellable":true,"steerable":false,"editable":false,"viewable":true,"text":"转向消息"}
            ]),
            true,
        );
        let footer = queue.overlay_lines(80).last().expect("footer").to_string();
        for expected in ["v 全文", "x 撤回", "Esc 返回"] {
            assert!(footer.contains(expected), "{footer:?}");
        }
        for unexpected in ["e 编辑", "Ctrl+Enter"] {
            assert!(
                !footer.contains(unexpected),
                "false {unexpected:?} in {footer:?}"
            );
        }
    }

    #[test]
    fn stale_painted_button_never_acts_on_a_replaced_snapshot() {
        let mut queue = SubmissionQueue::default();
        apply(
            &mut queue,
            json!([
                {"id":"p1","kind":"prompt","state":"queued","summary":"旧行","cancellable":true,"steerable":true,"editable":true,"viewable":true,"text":"旧行"}
            ]),
            true,
        );
        dock(&mut queue, 80);
        let edit = queue
            .action_rect("p1", QueueAction::Edit)
            .expect("edit button");
        // The host replaces the row before the click lands on the old rect.
        apply(
            &mut queue,
            json!([
                {"id":"p2","kind":"prompt","state":"queued","summary":"新行","cancellable":true,"steerable":true,"editable":true,"viewable":true,"text":"新行"}
            ]),
            false,
        );
        let result = queue.handle_mouse(&mouse(
            MouseEventKind::Down(MouseButton::Left),
            edit.x + 1,
            edit.y,
        ));
        assert!(result.consumed, "the click remains inside the queue");
        assert!(
            result.action.is_none(),
            "a vanished identity must not be misfired"
        );
    }

    #[test]
    fn narrow_click_opens_a_compact_menu_that_keyboard_can_complete() {
        let mut queue = SubmissionQueue::default();
        apply(
            &mut queue,
            json!([
                {
                    "id":"p1","kind":"prompt","state":"queued","summary":"窄屏消息",
                    "cancellable":true,"steerable":true,"editable":true,
                    "viewable":true,"text":"窄屏消息全文"
                }
            ]),
            true,
        );
        dock(&mut queue, 40);
        let row = queue.row_rect("p1").expect("row painted");
        queue.handle_mouse(&mouse(MouseEventKind::Down(MouseButton::Left), 2, row.y));
        assert!(queue.menu_open(), "narrow click opens the actions menu");
        // First entry is View; Down selects Edit, Enter emits queue-edit.
        queue.handle_key(&KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(
            queue
                .handle_key(&KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
                .unwrap()
                .submission_id
                .as_deref(),
            Some("p1")
        );
        assert!(!queue.menu_open(), "menu closes after the action");
    }

    #[test]
    fn queue_rows_label_queue_and_steer_differently() {
        let mut queue = SubmissionQueue::default();
        apply(
            &mut queue,
            json!([
                {"id":"q","kind":"prompt","state":"queued","summary":"排队消息","cancellable":true,"steerable":true},
                {"id":"s","kind":"steer","state":"queued","summary":"转向消息","cancellable":true,"steerable":false}
            ]),
            true,
        );
        let lines = queue.render_lines_with(80);
        let text = lines
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains(tr(k::QUEUE_KIND_QUEUE)), "{text}");
        assert!(text.contains(tr(k::QUEUE_KIND_STEER)), "{text}");
    }
}
