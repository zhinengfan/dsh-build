//! non-durable submission-queue projection and panel.
//!
//! The rows come from the host's merge of the official DSH Inbox and the
//! process-local admission lane. This module owns presentation/navigation
//! only; it never persists or executes queue work. Full text and capability
//! bits arrive in the same snapshot, so the pane never becomes a second
//! message authority.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEventKind};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use serde_json::Value;
use unicode_width::UnicodeWidthStr;

use crate::dto::TuiAction;
use crate::i18n::{k, tr, tr_count, tw};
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
    Action(String, QueueAction),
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
    pub kind: String,
    pub state: String,
    /// Authority phase from the snapshot (stage 4 ): `staged`,
    /// `host-queued`, `host-stepped` (Inbox `next-step`: attached to the
    /// current step) or `host-claimed` (a real `agent/inbox/claimed` receipt
    /// for an identity the host already took out of the Inbox). Absent on older
    /// snapshots (derived from the row shape instead).
    pub phase: String,
    pub summary: String,
    pub cancellable: bool,
    pub steerable: bool,
    pub text: Option<String>,
    pub editable: bool,
    pub viewable: bool,
}

impl SubmissionQueueItem {
    /// Already attached to the current step (`next-step`): a bulk resume/clear
    /// must never touch it, and the row says so.
    pub fn host_stepped(&self) -> bool {
        self.phase == "host-stepped"
    }

    /// The host's public claim notification just arrived for this identity: a
    /// short, non-actionable receipt of a real delivery.
    pub fn host_claimed(&self) -> bool {
        self.phase == "host-claimed"
    }

    /// A durable Inbox `next-turn` row the host has not claimed yet: the only
    /// host-side rows a paused-queue resume may re-dispatch.
    pub fn host_unclaimed(&self) -> bool {
        self.phase == "host-queued"
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SubmissionQueue {
    items: Vec<SubmissionQueueItem>,
    open: bool,
    selected: usize,
    /// the pane was auto-opened by the 0→N edge and never touched
    /// by the user — the auto-close rule may reclaim it. Any key routed to the
    /// pane clears the flag (Tasks auto-open pattern, work_surfaces).
    auto_opened: bool,
    hover: Option<QueueHover>,
    menu: Option<QueueActionMenu>,
    /// the queue stopped because the turn ended with a model/network
    /// failure and unclaimed rows remain. The host does not wake an idle Inbox
    /// by itself, so the panel names the pause and offers the two safe actions.
    /// Cleared by a new turn, an empty queue, the resume/clear actions, or a
    /// session reset — never by presentation alone.
    pause: Option<QueuePause>,
    painted: Vec<PaintedRow>,
    view_request: Option<(String, String)>,
}

/// Why the queue is paused after a failed turn. Presentation only: the
/// action containers read the same reason the row strip shows.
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
        self.items = payload
            .get("items")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(parse_item)
            .collect();
        self.selected = self.selected.min(self.items.len().saturating_sub(1));
        self.open |= open;
        // 显式打开（`/queue`）是用户动作：清掉 0→N 自动弹出留下的 visible-only
        // 标记，让 `has_keyboard` 成立（修复：自动弹出后 `/queue`
        // 曾只打印「已打开」而无键盘所有权）。普通快照（open=false）不清。
        if open && !self.items.is_empty() {
            self.auto_opened = false;
        }
        // A vanished row invalidates its hover/menu target immediately; acting
        // on the painted rect afterwards must not fall through to another row.
        if let Some(id) = self.hovered_id().map(str::to_string)
            && !self.items.iter().any(|item| item.id == id)
        {
            self.hover = None;
        }
        if let Some(menu) = &self.menu
            && !self.items.iter().any(|item| item.id == menu.id)
        {
            self.menu = None;
        }
        // An empty queue cannot be paused: the pause strip has no
        // subject and the two actions have no rows to act on.
        if self.items.is_empty() {
            self.pause = None;
        }
        // A pane the 0→N edge opened only ever accompanied real work. Once the
        // last real row is gone (delivered/handed off) it closes again, so a
        // claim receipt never leaves an auto-opened overlay on screen. A pane
        // the user opened explicitly keeps showing the receipt.
        if self.auto_opened && self.active_len() == 0 {
            self.close();
        }
        // 队列清空 → 面板一律收起（R-fix， #4a-4：排空后
        // 空壳面板与「↑↓ 选择 · e 编辑」提示条残留——面板的选中/编辑/直发
        // 键位全部失去作用对象，空队列即无键盘可言；旧逻辑只收 auto-opened
        // 面板，用户开过/触碰过的面板排空后留下死壳 + 过期提示）。
        if self.items.is_empty() && self.open {
            self.close();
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
            .filter(|item| !item.host_claimed())
            .count()
    }

    pub fn auto_open_edge(&mut self, before_active: usize) {
        if before_active == 0 && self.active_len() > 0 && !self.open {
            self.open = true;
            self.auto_opened = true;
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// 纠偏①（golden 发现①）: keyboard ship follows the
    /// Tasks auto-open pattern (work_surfaces) — a pane that was opened
    /// by the 0→N edge and never touched by the user is VISIBLE-ONLY: it must
    /// not route keys away from the composer (`queue_has_keyboard` dispatch
    /// arm reads this). Ownership arrives via an explicit user open (`/queue`,
    /// which clears `auto_opened`) or any key already routed here. Stage 4
    /// retired the Ctrl+; / Ctrl+4 / Ctrl+' entry chords.
    /// R-fix (#4a-4)：空队列永不持有键盘 —— 选中/编辑/
    /// 直发键位失去作用对象，提示条不得再广告（排空残留的另一道保险）。
    pub fn has_keyboard(&self) -> bool {
        self.open && !self.auto_opened && !self.items.is_empty()
    }

    pub fn open(&mut self) {
        self.open = true;
        self.auto_opened = false;
        self.menu = None;
        self.selected = self.selected.min(self.items.len().saturating_sub(1));
    }

    /// 队列编辑回装期间把已开面板降为 visible-only
    /// （键盘归还 composer；Grok enter_queue_edit 的 set_active_pane(Prompt)
    /// 同义）。auto_opened=true 同时恢复「未触碰即可自动收起」资格。
    pub fn make_visible_only(&mut self) {
        if self.open {
            self.auto_opened = true;
        }
        self.menu = None;
    }

    pub fn close(&mut self) {
        self.open = false;
        self.auto_opened = false;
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

    /// mark the queue as paused after a failed turn. The reason is a short
    /// localized status, never a raw provider string.
    pub fn set_pause(&mut self, reason: String) {
        if self.items.is_empty() {
            self.pause = None;
            return;
        }
        self.pause = Some(QueuePause { reason });
    }

    pub fn clear_pause(&mut self) {
        self.pause = None;
    }

    pub fn pause(&self) -> Option<&QueuePause> {
        self.pause.as_ref()
    }

    /// Rows still unclaimed on the host: the only rows a paused-queue resume
    /// may re-dispatch (the notice counts exactly these).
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

    /// pause strip: reason + the two keyboard-reachable actions. Rendered
    /// above the rows in dock/overlay/render_lines so both screen modes show
    /// the same honest state.
    fn pause_line(&self, width: usize) -> Line<'static> {
        let Some(pause) = self.pause.as_ref() else {
            return Line::default();
        };
        let unclaimed = self.unclaimed_host_count();
        let keys = if self.has_keyboard() {
            tr(k::QUEUE_PAUSE_KEYS).to_string()
        } else {
            tr(k::QUEUE_PAUSE_KEYS_PASSIVE).to_string()
        };
        let text = format!(
            "{} {}",
            crate::status_symbols::glyph(crate::status_symbols::WARNING),
            tw!(k::QUEUE_PAUSED, "reason" => pause.reason.clone(), "n" => unclaimed, "keys" => keys)
        );
        let text = if width == usize::MAX {
            text
        } else {
            truncate_by_width(&text, width)
        };
        Line::from(Span::styled(
            text,
            Style::default().fg(crate::theme::palette().warning),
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

    /// Capability bits for the focused hint bar: only keys that really work
    /// for the selected row are advertised.
    pub fn selected_capabilities(&self) -> (bool, bool, bool, bool) {
        let Some(item) = self.items.get(self.selected) else {
            return (false, false, false, false);
        };
        (
            item.editable,
            item.steerable,
            item.cancellable,
            item.viewable,
        )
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
        self.items.iter().filter(|i| i.state != "running").count()
    }

    pub fn summary(&self) -> Option<String> {
        (self.active_len() > 0).then(|| {
            let preparing = self
                .items
                .iter()
                .filter(|item| item.state == "preparing")
                .count();
            let queued = self
                .items
                .iter()
                .filter(|item| item.state == "queued")
                .count();
            let running = self
                .items
                .iter()
                .filter(|item| item.state == "running")
                .count();
            let mut parts = Vec::new();
            if preparing > 0 {
                parts.push(tw!(k::QUEUE_PREPARING, "n" => preparing));
            }
            if queued > 0 {
                parts.push(tw!(k::QUEUE_QUEUED, "n" => queued));
            }
            if running > 0 {
                parts.push(tw!(k::QUEUE_RUNNING, "n" => running));
            }
            tw!(k::QUEUE_SUMMARY, "parts" => parts.join(" / "))
        })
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
            None => Some(TuiAction::queue_view(item.id.clone())),
        }
    }

    pub fn handle_key(&mut self, key: &KeyEvent) -> Option<TuiAction> {
        // Any key reaching the pane is a user action: it is no longer a
        // system-opened-and-never-touched pane (auto-close no longer applies).
        self.auto_opened = false;
        if self.menu.is_some() {
            match (key.code, key.modifiers) {
                // Esc/Tab both return the keyboard in one press; the queue
                // stays visible as a visible-only dock/overlay. This matches
                // the approved "Esc/Tab 返回输入框" contract instead of the
                // old menu-only close that needed a second Esc.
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
            (KeyCode::Esc, KeyModifiers::NONE) => {
                if self.items.is_empty() {
                    self.close();
                } else {
                    self.make_visible_only();
                }
            }
            // Esc/Tab both hand the keyboard back to the composer. Tab keeps
            // the pane visible (Grok dock affordance); Esc hides it.
            (KeyCode::Tab, KeyModifiers::NONE) => self.make_visible_only(),
            // the two paused-queue actions. `r` re-dispatches only rows the
            // host has not claimed; Ctrl+X clears only unclaimed rows. Both are
            // advertised on the pause strip above the rows.
            (KeyCode::Char('r'), KeyModifiers::NONE) if self.pause.is_some() => {
                return Some(TuiAction::queue_resume_unclaimed());
            }
            (KeyCode::Char('x'), KeyModifiers::CONTROL) if self.pause.is_some() => {
                return Some(TuiAction::queue_clear_unclaimed());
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
                    return Some(TuiAction::queue_cancel(item.id.clone()));
                }
            }
            (KeyCode::Char('s'), KeyModifiers::NONE) => {
                let item = self.items.get(self.selected)?;
                if item.steerable {
                    return Some(TuiAction::queue_steer(item.id.clone()));
                }
            }
            // 队列焦点普通 Enter = `[Send now]`（仅对
            // 底座当前可 steer 的行），`e` 才进入编辑。Ctrl+Enter 保留为同一
            // Send now 的显式 chord；不可 steer 的行普通 Enter 是 no-op。
            (KeyCode::Char('e'), KeyModifiers::NONE) => {
                let item = self.selected_editable()?;
                return Some(TuiAction::queue_edit(item.id.clone()));
            }
            (KeyCode::Enter, KeyModifiers::NONE | KeyModifiers::CONTROL) => {
                let item = self.selected_steerable()?;
                return Some(TuiAction::queue_send_now(item.id.clone()));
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
            QueueAction::Edit => Some(TuiAction::queue_edit(item.id.clone())),
            QueueAction::SendNow => Some(TuiAction::queue_send_now(item.id.clone())),
            QueueAction::Cancel => Some(TuiAction::queue_cancel(item.id.clone())),
        }
    }

    fn hovered_id(&self) -> Option<&str> {
        match self.hover.as_ref()? {
            QueueHover::Row(id) | QueueHover::Action(id, _) => Some(id.as_str()),
            QueueHover::Menu(_) => None,
        }
    }

    fn hovered_action(&self, item_id: &str, action: QueueAction) -> bool {
        matches!(self.hover, Some(QueueHover::Action(ref id, ref a)) if id == item_id && *a == action)
    }

    fn row_is_hovered(&self, item_id: &str) -> bool {
        self.hovered_id() == Some(item_id)
    }

    pub fn render_lines(&self) -> Vec<Line<'static>> {
        self.render_lines_with(usize::MAX)
    }

    /// （Grok queue_pane.rs:624-629 dock 行同构）：docked 行渲染 —— 仅条
    /// 目行（无标题/无键位提示行，Grok dock 面板无独立头行），窗口跟随选中行
    /// 滚动；宽度感知（右对齐按钮链沿用 `render_lines_with` 同一路径）。
    pub fn dock_lines(&mut self, height: usize, width: usize) -> Vec<Line<'static>> {
        self.painted.clear();
        if !self.open || self.items.is_empty() {
            return Vec::new();
        }
        // the pause strip owns one row of the budget; the row window
        // follows the selection in what is left (never a hidden pause).
        let strip = self.pause.as_ref().map(|_| self.pause_line(width));
        let height = height
            .max(1)
            .saturating_sub(usize::from(strip.is_some()))
            .max(usize::from(strip.is_some()));
        let height = height.max(1);
        if let Some(menu) = self.menu.clone() {
            let mut lines = Vec::new();
            if let Some(index) = self.items.iter().position(|item| item.id == menu.id) {
                let (line, spans) = self.row_line(index, width, false);
                self.painted.push(PaintedRow {
                    line_index: 0,
                    item_id: Some(menu.id.clone()),
                    menu_index: None,
                    action_spans: spans,
                    rect: None,
                });
                lines.push(line);
            }
            for line in self.menu_lines(menu, self.painted.len(), width) {
                lines.push(line);
            }
            lines.truncate(height);
            return lines;
        }
        let len = self.items.len();
        self.selected = self.selected.min(len - 1);
        let budget = height.saturating_sub(usize::from(strip.is_some())).max(1);
        let start = if len <= budget {
            0
        } else {
            (self.selected + 1).saturating_sub(budget)
        };
        let end = (start + budget).min(len);
        let mut lines = Vec::new();
        if let Some(strip) = strip {
            lines.push(strip);
        }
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
        lines
    }

    /// Minimal overlay body (title + rows + footer) with recorded hit boxes.
    pub fn overlay_lines(&mut self, width: usize) -> Vec<Line<'static>> {
        self.painted.clear();
        let mut lines = vec![Line::from(vec![
            Span::styled(
                tr(k::QUEUE_TITLE),
                Style::default()
                    .fg(crate::theme::palette().accent_info)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                crate::i18n::format_tr(
                    tr_count(k::QUEUE_COUNT_ONE, k::QUEUE_COUNT_OTHER, self.items.len()),
                    &[("n", self.items.len().to_string())],
                ),
                crate::theme::muted(),
            ),
        ])];
        // the Minimal overlay carries the same pause strip as the dock.
        if self.pause.is_some() {
            lines.push(self.pause_line(width));
        }
        if self.items.is_empty() {
            lines.push(Line::from(Span::styled(
                tr(k::QUEUE_EMPTY),
                crate::theme::muted(),
            )));
        } else if let Some(menu) = self.menu.clone() {
            if let Some(index) = self.items.iter().position(|item| item.id == menu.id) {
                let (line, spans) = self.row_line(index, width, false);
                self.painted.push(PaintedRow {
                    line_index: lines.len(),
                    item_id: Some(menu.id.clone()),
                    menu_index: None,
                    action_spans: spans,
                    rect: None,
                });
                lines.push(line);
            }
            for line in self.menu_lines(menu, lines.len(), width) {
                lines.push(line);
            }
        } else {
            for index in 0..self.items.len() {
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
        lines.push(self.footer_line());
        lines
    }

    /// Minimal has no bottom bar: the overlay footer is its only key
    /// disclosure, so it must name exactly the selected row's capabilities
    /// (same contract as the Fullscreen dynamic hint). The menu has its own
    /// stable footer because its rows already enumerate the actions.
    fn footer_line(&self) -> Line<'static> {
        let text = if self.menu_open() {
            tr(k::QUEUE_FOOTER_MENU).to_string()
        } else if !self.has_keyboard() {
            tr(k::QUEUE_FOOTER_PASSIVE).to_string()
        } else {
            let (editable, steerable, cancellable, viewable) = self.selected_capabilities();
            let mut parts = vec![tr(k::QUEUE_FOOTER).to_string()];
            if viewable {
                parts.push(tr(k::KEYS_QUEUE_VIEW).to_string());
            }
            if editable {
                parts.push(tr(k::KEYS_QUEUE_EDIT).to_string());
            }
            if steerable {
                parts.push(tr(k::KEYS_QUEUE_STEER).to_string());
            }
            if cancellable {
                parts.push(tr(k::KEYS_QUEUE_CANCEL).to_string());
            }
            parts.join(" · ")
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

    fn menu_lines(
        &mut self,
        menu: QueueActionMenu,
        first_line: usize,
        width: usize,
    ) -> Vec<Line<'static>> {
        let Some(item) = self.items.iter().find(|item| item.id == menu.id).cloned() else {
            return Vec::new();
        };
        let actions = Self::action_in_order(&item);
        let mut lines = Vec::new();
        for (index, action) in actions.iter().enumerate() {
            self.painted.push(PaintedRow {
                line_index: first_line + lines.len(),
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
        lines
    }

    fn row_state_label(item: &SubmissionQueueItem) -> &'static str {
        match (item.phase.as_str(), item.state.as_str()) {
            ("staged", "queued") => tr(k::QUEUE_STATE_STAGED),
            ("staged", "preparing") => tr(k::QUEUE_STATE_PREPARING),
            ("staged", _) => tr(k::QUEUE_STATE_STAGED_RUNNING),
            ("host-stepped" | "host-claimed", _) if item.kind == "steer" => {
                tr(k::QUEUE_STATE_STEERED)
            }
            ("host-claimed", _) => tr(k::QUEUE_STATE_CLAIMED),
            ("host-stepped", _) => tr(k::QUEUE_STATE_STAGED_RUNNING),
            (_, "preparing") => tr(k::QUEUE_STATE_PREPARING),
            (_, "running") => tr(k::QUEUE_STATE_RUNNING),
            _ => tr(k::QUEUE_STATE_QUEUED),
        }
    }

    /// 单条目行（`render_lines_with` 与 dock 共用；宽度感知右对齐按钮链）。
    /// Returns the row's action display spans (start column, width).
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
        let marker = if selected {
            crate::theme::glyph(|g| &g.selection_bar)
        } else {
            " "
        };
        // the row names its real authority/claim state, not just a
        // generic "queued": local staged (not yet handed off), host-queued
        // (unclaimed), host-stepped (attached to the step: a steer).
        let state = Self::row_state_label(item);
        // Queue vs steer must be readable on the row itself, not only inferred
        // from which hint bar is showing.
        let kind = match item.kind.as_str() {
            "steer" => tr(k::QUEUE_KIND_STEER),
            "image" => tr(k::QUEUE_KIND_IMAGE),
            "shell" => tr(k::QUEUE_KIND_SHELL),
            _ => tr(k::QUEUE_KIND_QUEUE),
        };
        let show_actions = show_buttons && !menu_here && (selected || hovered);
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
        let mut prefix = format!("{marker} {kind}{kind_pad}  {state} ");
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
            while !button_chain.is_empty() && prefix_width + button_width(&button_chain) > width {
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

    /// 宽度感知渲染 —— `width` 为可用内容列数（浮层渲染
    /// 传面板内宽；测试用 `render_lines()` 不截断）。选中行右对齐渲染 Grok 行
    /// 级动作按钮（queue_pane.rs:959-1053 锚点）：`[cancel]` 最右（可取消
    /// 行）、`[edit]` 紧贴其左（可编辑行）、`[Send now]` 最左（steerable =
    /// TS 投影「agent 运行中且在 next-turn」——Grok `is_turn_running` 同义），
    /// 三键 flush 无缝（Grok 防泄漏同款）；放不下的按钮从 send now 侧起整键
    /// 落选（Grok fits() 同语义）。
    pub fn render_lines_with(&self, width: usize) -> Vec<Line<'static>> {
        let mut lines = vec![Line::from(vec![
            Span::styled(
                tr(k::QUEUE_TITLE),
                Style::default()
                    .fg(crate::theme::palette().accent_info)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                crate::i18n::format_tr(
                    tr_count(k::QUEUE_COUNT_ONE, k::QUEUE_COUNT_OTHER, self.items.len()),
                    &[("n", self.items.len().to_string())],
                ),
                crate::theme::muted(),
            ),
        ])];
        // the pause strip sits under the title in every renderer, so
        // dock, overlay and full-line surfaces tell the same story.
        if self.pause.is_some() {
            lines.push(self.pause_line(width));
        }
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
                for &(action, start, width) in &row.action_spans {
                    let action_area = Rect::new(area.x + start as u16, area.y, width as u16, 1)
                        .intersection(area);
                    UiLeaf::click(UiIntent::Queue(QueueHover::Action(id.clone(), action)))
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
            self.open = true;
            self.auto_opened = false;
            self.selected = index;
        }
    }

    /// Width threshold for the compact menu: row text plus the full button
    /// chain cannot fit comfortably, so a click on the message opens the menu.
    pub fn compact_at(width: usize) -> bool {
        width < 48
    }

    fn open_menu(&mut self, id: &str) {
        if self.items.iter().any(|item| item.id == id) {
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
        if !self.open || self.items.is_empty() {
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
                    QueueHover::Action(id, action) => {
                        let Some(item) = self.items.iter().find(|item| item.id == id).cloned()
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
                        self.hover = Some(QueueHover::Action(id.clone(), action));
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
                        if compact || was_selected {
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
    Some(SubmissionQueueItem {
        id: object.get("id")?.as_str()?.to_string(),
        kind: kind.clone(),
        state: object
            .get("state")
            .and_then(Value::as_str)
            .unwrap_or("queued")
            .to_string(),
        phase: object
            .get("phase")
            .and_then(Value::as_str)
            .filter(|phase| {
                matches!(
                    *phase,
                    "staged" | "host-queued" | "host-stepped" | "host-claimed"
                )
            })
            .map(str::to_string)
            // Older snapshots carry no phase: a steer row is a next-step row,
            // everything else is an unclaimed host row.
            .unwrap_or_else(|| {
                if kind == "steer" {
                    "host-stepped".to_string()
                } else {
                    "host-queued".to_string()
                }
            }),
        summary: object
            .get("summary")
            .and_then(Value::as_str)
            .unwrap_or_else(|| tr(k::QUEUE_PENDING_FALLBACK))
            .to_string(),
        cancellable: object
            .get("cancellable")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        steerable: object
            .get("steerable")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        editable: object
            .get("editable")
            .and_then(Value::as_bool)
            .unwrap_or(kind == "prompt"),
        viewable: object
            .get("viewable")
            .and_then(Value::as_bool)
            .unwrap_or(text.is_some()),
        text,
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
        let rect = dock(&mut queue, 80);
        queue.make_visible_only();
        assert!(!queue.has_keyboard(), "the pane starts visible-only");
        let moved = mouse(MouseEventKind::Moved, 2, rect.y + 1);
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
        for expected in ["v 全文", "x 撤回", "Esc 关闭"] {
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
