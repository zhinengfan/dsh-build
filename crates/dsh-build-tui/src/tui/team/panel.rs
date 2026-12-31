use crate::{
    render::sheet::{SheetFrameLayout, SheetFrameSpec, paint_sheet_frame},
    selection, theme,
};
use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};
use serde::Deserialize;

use crate::tui::sheet_controller::{ListSheetAction, ListSheetController};
use crate::work_surfaces::{JobSnapshot, SubagentSnapshot};

use super::*;

mod jobs;
mod members;
mod mode;
use jobs::JobReader;
use mode::{ModeDialog, ModeSnapshot};

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TeamState {
    capacity: Option<Capacity>,
    enabled: bool,
    available: bool,
    saving: bool,
    mode: Option<ModeSnapshot>,
    failure: Option<String>,
    tasks: Vec<SharedTask>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Capacity {
    running: usize,
    limit: usize,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SharedTask {
    id: String,
    subject: String,
    description: String,
    status: String,
    ready: bool,
    blocked_by: Vec<String>,
    owner_id: Option<String>,
    owner_name: Option<String>,
    write_scope_warnings: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Board {
    #[serde(flatten)]
    pub(super) work: WorkSurfaceSnapshot,
    counts: Option<members::Counts>,
    /// Absent = the host published no Team capability at all (older log, or a
    /// legal jobs-only host). Defaulting to `available: false` keeps the single
    /// workbench — its Commands tab still hosts background jobs — instead of
    /// dropping the panel and resurrecting the retired Tasks pane.
    #[serde(default)]
    team: TeamState,
}

#[derive(Debug, Clone, Copy)]
enum Row<'a> {
    Group(&'static str, usize),
    Member(&'a SubagentSnapshot),
    Task(&'a SharedTask),
    Job(&'a JobSnapshot),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Members,
    Tasks,
    Jobs,
}

#[derive(Clone, Copy)]
enum ModeChange {
    Enable,
    Disable,
}

impl ModeChange {
    fn label(self) -> &'static str {
        crate::i18n::tr(match self {
            Self::Enable => crate::i18n::k::SHEET_TEAM_ENABLE,
            Self::Disable => crate::i18n::k::SHEET_TEAM_DISABLE,
        })
    }
}

enum Enter<'a> {
    Member(&'a str),
    Detail,
    Enable,
}

enum Target<'a> {
    Member(&'a str),
    Job(&'a str),
}

enum Assignee<'a> {
    Member(&'a str),
    Root,
}

type Shortcut = (&'static str, &'static str);

struct Commands<'a> {
    enter: Option<Enter<'a>>,
    mode: Option<ModeChange>,
    interrupt: Option<Target<'a>>,
    assignee: Option<Assignee<'a>>,
}

#[derive(Debug)]
pub(crate) struct TeamPanel {
    pub(super) board: Arc<Board>,
    pub(super) open: bool,
    tab: Tab,
    selection: usize,
    selection_stale: bool,
    /// Stable identity of the currently selected row, or of the vanished row
    /// that the user must explicitly reselect after an invalidation.
    selected_id: Option<String>,
    pub(crate) viewport: crate::list_input::ListViewport,
    hide_history: bool,
    detail: bool,
    /// Identity the open detail belongs to; prevents a snapshot from silently
    /// binding the detail view to another row.
    detail_id: Option<String>,
    reader: Option<JobReader>,
    job_error: Option<(String, String)>,
    /// Wrapped-detail scroll position and the last rendered metrics used to
    /// clamp it (actual body height and wrapped line count).
    detail_scroll: usize,
    detail_max_scroll: usize,
    detail_page: usize,
    mode_dialog: Option<ModeDialog>,
    footer: Rect,
    body: Rect,
    breadcrumb: Rect,
    pub(super) member_path: Vec<(String, String)>,
    pub(super) leave_requested: bool,
    breadcrumb_hits: Vec<(Rect, String)>,
    pub(super) notice: Option<String>,
}

impl TeamPanel {
    fn new(board: Arc<Board>) -> Self {
        let mut panel = Self {
            board,
            open: false,
            tab: Tab::Members,
            selection: 0,
            selection_stale: false,
            selected_id: None,
            viewport: Default::default(),
            hide_history: false,
            detail: false,
            detail_id: None,
            reader: None,
            job_error: None,
            detail_scroll: 0,
            detail_max_scroll: 0,
            detail_page: 0,
            mode_dialog: None,
            footer: Rect::default(),
            body: Rect::default(),
            breadcrumb: Rect::default(),
            member_path: Vec::new(),
            leave_requested: false,
            breadcrumb_hits: Vec::new(),
            notice: None,
        };
        panel.move_selection(0);
        panel
    }

    pub(crate) fn apply_snapshot(model: &mut TimelineModel, payload: &serde_json::Value) {
        let Ok(board) = serde_json::from_value::<Board>(payload.clone()) else {
            return;
        };
        if model
            .session_id()
            .is_some_and(|id| id != board.work.session_id)
            || model
                .generation
                .is_some_and(|generation| generation != board.work.generation)
            || model
                .team_panel
                .as_ref()
                .is_some_and(|panel| panel.board.work.revision >= board.work.revision)
        {
            return;
        }
        Self::sync(model, Arc::new(board));
        if std::mem::take(&mut model.team_open_requested)
            && let Some(panel) = &mut model.team_panel
        {
            panel.open();
        }
    }

    pub(crate) fn root_key(
        model: &mut TimelineModel,
        key: &KeyEvent,
        shared: &SharedState,
    ) -> bool {
        let Some(panel) = model.team_panel.as_mut().filter(|panel| panel.open) else {
            return false;
        };
        match panel.key(key) {
            Navigation::Stay => {}
            Navigation::Root => panel.outside_close(),
            Navigation::Send(action) => shared.sink.lock().unwrap().push(action),
        }
        if !panel.open {
            model.command_hint = None;
        }
        model.dirty = true;
        true
    }

    pub(super) fn sync(model: &mut TimelineModel, board: Arc<Board>) {
        match &mut model.team_panel {
            Some(panel) => {
                let tracked = panel
                    .selected_id
                    .clone()
                    .or_else(|| panel.current_row_identity());
                if panel.tab == Tab::Members
                    && panel.hide_history
                    && board.work.subagents.iter().any(|member| {
                        Some(member.id.as_str()) == tracked.as_deref()
                            && residency_key(member.residency.as_deref()) == "exited"
                    })
                {
                    panel.hide_history = false;
                }
                panel.board = board;
                panel.sync_mode();
                let rows = panel.rows();
                let was_stale = panel.selection_stale;
                let (next, stale, selected_id) = if was_stale {
                    // Once the tracked object disappeared it stays invalid across
                    // empty/removal/replacement snapshots — even when the same id
                    // or another item later occupies the index — until the user
                    // explicitly moves or clicks to reselect.
                    (first_selectable(&rows, panel.selection), true, tracked)
                } else if let Some(id) = tracked {
                    if let Some(position) = rows
                        .iter()
                        .position(|row| !matches!(row, Row::Group(..)) && row.identity() == id)
                    {
                        (position, false, Some(id))
                    } else {
                        // The selected object vanished (including a transition to
                        // an empty list). Keep a valid cursor for windowing, but
                        // require an explicit reselect before any action binds to
                        // another row.
                        (first_selectable(&rows, panel.selection), true, Some(id))
                    }
                } else if rows.is_empty() {
                    (0, false, None)
                } else {
                    let position = first_selectable(&rows, panel.selection);
                    let id = rows
                        .get(position)
                        .filter(|row| !matches!(row, Row::Group(..)))
                        .map(|row| row.identity().to_string());
                    (position, false, id)
                };
                let is_group = matches!(rows.get(next), Some(Row::Group(..)));
                let detail_invalid = stale
                    || (panel.detail
                        && (panel.detail_id.as_deref() != selected_id.as_deref()
                            || !matches!(rows.get(next), Some(Row::Task(_) | Row::Job(_)))));
                drop(rows);
                panel.selection = next;
                panel.selection_stale = stale;
                panel.selected_id = selected_id;
                if detail_invalid {
                    panel.close_detail();
                }
                if !stale && is_group {
                    panel.move_selection(0);
                }
            }
            None => model.team_panel = Some(Self::new(board)),
        }
        model.dirty = true;
    }

    fn current_row_identity(&self) -> Option<String> {
        self.rows()
            .get(self.selection)
            .filter(|row| !matches!(row, Row::Group(..)))
            .map(|row| row.identity().to_string())
    }

    fn close_detail(&mut self) {
        let was_open = self.detail;
        self.detail = false;
        self.detail_id = None;
        self.reader = None;
        self.detail_scroll = 0;
        self.detail_max_scroll = 0;
        self.detail_page = 0;
        if was_open {
            self.job_error = None;
            // Returning from a detail always follows the selected row at the
            // current painted size, rather than trusting a stale viewport
            // range from before a resize/reorder.
            self.viewport.follow();
        }
    }

    pub(crate) fn detail_scroll(&self) -> usize {
        self.detail_scroll
    }

    #[cfg(test)]
    pub(crate) fn detail_max_scroll(&self) -> usize {
        self.detail_max_scroll
    }

    pub(crate) fn set_detail_metrics(&mut self, max_scroll: usize, page: usize) {
        self.detail_max_scroll = max_scroll;
        self.detail_page = page.max(1);
        self.detail_scroll = self.detail_scroll.min(max_scroll);
    }

    fn scroll_detail_to(&mut self, offset: usize) {
        self.detail_scroll = offset.min(self.detail_max_scroll);
    }

    fn scroll_detail_by(&mut self, delta: isize) {
        self.detail_scroll = self
            .detail_scroll
            .saturating_add_signed(delta)
            .min(self.detail_max_scroll);
    }

    pub(crate) fn reset_detail_scroll(&mut self) {
        self.detail_scroll = 0;
    }

    fn rows(&self) -> Vec<Row<'_>> {
        match self.tab {
            Tab::Members => {
                let members = &self.board.work.subagents;
                let mut rows = Vec::new();
                for group in ["resident", "unknown", "exited", "readonly"] {
                    let grouped: Vec<_> = members
                        .iter()
                        .filter(|m| m.member_group() == group)
                        .collect();
                    if grouped.is_empty() {
                        continue;
                    }
                    rows.push(Row::Group(group, grouped.len()));
                    if group != "exited" || !self.hide_history {
                        rows.extend(grouped.into_iter().map(Row::Member));
                    }
                }
                rows
            }
            Tab::Tasks => self.board.team.tasks.iter().map(Row::Task).collect(),
            Tab::Jobs => self.board.work.jobs.iter().map(Row::Job).collect(),
        }
    }

    pub(crate) fn render_members(
        &self,
        frame: &mut crate::terminal::Frame<'_>,
        area: Rect,
        viewport: &mut crate::list_input::ListViewport,
    ) -> Option<SheetFrameLayout> {
        if self.tab != Tab::Members {
            return None;
        }
        let rows = self.rows();
        let total = self.board.member_count();
        const WIDE_CONTENT: usize = 72;
        let compact = usize::from(area.width.saturating_sub(4)) < WIDE_CONTENT || area.height <= 9;
        let summary = self.member_summary(if compact {
            usize::from(area.width.saturating_sub(2))
        } else {
            WIDE_CONTENT
        });
        let blocked = self
            .board
            .team
            .capacity
            .as_ref()
            .is_some_and(|c| c.running >= c.limit);
        let guidance = if blocked {
            Some(label(
                "Wait for a slot or raise the limit",
                "等待名额释放或调高上限",
            ))
        } else {
            None
        };
        let no_residents = self.board.team.capacity.is_some()
            && !self.board.work.subagents.is_empty()
            && self
                .board
                .work
                .subagents
                .iter()
                .all(|m| residency_key(m.residency.as_deref()) == "exited");

        let mut spec = SheetFrameSpec {
            title: if compact {
                String::new()
            } else {
                tr(k::SHEET_TEAM_TITLE).into()
            },
            tabs: if compact {
                Vec::new()
            } else {
                self.tab_capsules()
            },
            footer: (!compact).then(String::new),
            preferred_width: if compact {
                usize::from(area.width)
            } else {
                WIDE_CONTENT
            },
            preferred_rows: if compact {
                usize::from(area.height)
            } else {
                rows.len().max(1)
                    + summary.len()
                    + 2
                    + usize::from(no_residents)
                    + usize::from(blocked)
            },
            row_count: rows.len(),
            ..Default::default()
        };
        let mut layout = SheetFrameLayout::compute(area, &spec);
        if layout.panel.is_empty() {
            return Some(layout);
        }
        if let Some(rect) = layout.footer {
            spec.footer = Some(self.hint_text().map_or_else(
                || self.member_footer(usize::from(rect.width)),
                str::to_owned,
            ));
        }
        paint_sheet_frame(frame, &layout, &spec);
        if compact {
            self.compact_frame(frame, &mut layout, &rows, guidance);
        } else {
            if !self.can_open_help() {
                layout.footer = None;
            }
            let body = &mut layout.body;
            let width = usize::from(body.width);
            let mut head = |line: Line<'static>| {
                frame.render_widget(line, Rect::new(body.x, body.y, body.width, 1));
                body.y += 1;
                body.height -= 1;
            };
            head(self.capacity_line(width, false));
            if let Some(text) = guidance {
                head(Line::styled(text, theme::warning()));
            }
            if no_residents {
                head(Line::styled(
                    label(
                        " Resident 0 · No resident members",
                        " 驻留中 0 · 暂无驻留成员",
                    ),
                    theme::tool_object_style(),
                ));
            }
            let badge = Line::styled(format!(" {} ", member_total(total)), theme::muted());
            let w = badge.width() as u16;
            frame.render_widget(
                badge,
                Rect::new(layout.panel.right() - 1 - w, layout.header.y, w, 1),
            );
        }
        for line in summary {
            let body = &mut layout.body;
            if body.height <= 1 {
                break;
            }
            frame.render_widget(line, Rect::new(body.x, body.y, body.width, 1));
            body.y += 1;
            body.height -= 1;
        }
        layout.set_row_count(rows.len());
        let width = usize::from(layout.body.width);
        if rows.is_empty() {
            let message = self.empty_message();
            let lines = if selection::display_width(message) > width {
                message.replace(" · ", "\n")
            } else {
                message.to_owned()
            };
            frame.render_widget(
                ratatui::widgets::Paragraph::new(lines)
                    .style(theme::muted())
                    .wrap(ratatui::widgets::Wrap { trim: true }),
                layout.body,
            );
            viewport.track(0..0);
        } else {
            let heights = vec![1usize; rows.len()];
            let body_rows = usize::from(layout.body.height).max(1);
            if viewport.following() && rows.len() > body_rows {
                if self.selection < body_rows {
                    *viewport.anchor_mut() = 0;
                } else if self.selection > 0
                    && matches!(rows.get(self.selection - 1), Some(Row::Group(..)))
                    && viewport.anchor() >= self.selection
                {
                    *viewport.anchor_mut() = self.selection - 1;
                }
            }
            let target = if viewport.following() {
                self.selection.min(rows.len() - 1)
            } else {
                viewport.anchor().min(rows.len() - 1)
            };
            let (window, _) = crate::render::frame::settle_picker_window(
                &heights,
                viewport.anchor_mut(),
                target,
                usize::from(layout.body.height),
            );
            viewport.track(window.clone());
            let sticky_group =
                window.start > 0 && matches!(rows.get(window.start), Some(Row::Member(_)));
            let lines = rows
                .iter()
                .enumerate()
                .skip(window.start)
                .take(window.end.saturating_sub(window.start))
                .map(|(index, row)| match row {
                    Row::Group(group, count) => self.group_line(group, *count, width),
                    Row::Member(member) => {
                        let inline_group =
                            (sticky_group && index == window.start).then(|| member.member_group());
                        member.line(
                            width,
                            compact,
                            !self.selection_stale && index == self.selection,
                            inline_group,
                        )
                    }
                    _ => unreachable!(),
                })
                .collect::<Vec<_>>();
            frame.render_widget(ratatui::widgets::Paragraph::new(lines), layout.body);
            crate::render::sheet::paint_scroll_thumb(frame, layout.scrollbar, window, rows.len());
        }
        if let Some(style) = theme::team_panel_fallback() {
            let buffer = frame.buffer_mut();
            buffer.set_style(layout.panel, style);
            if let Some(&active) = layout.tabs.first() {
                buffer.set_style(active, Style::default().add_modifier(Modifier::REVERSED));
            }
        }
        Some(layout)
    }

    fn compact_frame(
        &self,
        frame: &mut crate::terminal::Frame<'_>,
        layout: &mut SheetFrameLayout,
        rows: &[Row<'_>],
        guidance: Option<&str>,
    ) {
        let panel = layout.panel;
        if panel.width < 4 || panel.height < 4 {
            return;
        }
        let inner = Rect::new(panel.x + 1, panel.y + 1, panel.width - 2, panel.height - 2);
        let room = usize::from(inner.width);
        let header_x = inner.x;
        let header_y = panel.y;
        let visible = rows.iter().filter(|r| matches!(r, Row::Member(_))).count();
        let current = rows
            .iter()
            .take(self.selection.saturating_add(1))
            .filter(|r| matches!(r, Row::Member(_)))
            .count();
        let total = self.board.work.subagents.len();
        let ordinal = if visible == 0 {
            format!("{total}")
        } else {
            format!("{current}/{visible}")
        };
        let page = match self.tab {
            Tab::Members if total != self.board.member_count() => label("Records", "记录"),
            Tab::Members => label("Members", "成员"),
            Tab::Tasks => label("Shared tasks", "共享任务"),
            Tab::Jobs => label("Commands", "后台命令"),
        };
        let mut titles = Vec::new();
        if visible > 0 && visible != total {
            titles.push(format!(" Team · {page} {ordinal} · {total}"));
        }
        titles.push(format!(" Team · {page} {ordinal}"));
        titles.push(format!(" · {page} {ordinal}"));
        titles.push(format!(" {page} {ordinal}"));
        titles.push(format!(" {ordinal}"));
        titles.push(ordinal.clone());
        let (badges, badge_style) = self.compact_capacity();
        let can_help = self.can_open_help();
        let controls_w: usize = if can_help { 5 } else { 3 }; // "Tab ?" / "Tab"
        let mut chosen_title = titles.last().cloned().unwrap_or_default();
        let mut chosen_badge = badges.last().cloned().unwrap_or_default();
        let mut chosen_gap = 0usize;
        'fit: for badge in &badges {
            for gap in [1usize, 0] {
                for title in &titles {
                    let needed = selection::display_width(title)
                        + gap
                        + controls_w
                        + gap
                        + selection::display_width(badge);
                    if needed <= room {
                        chosen_title = title.clone();
                        chosen_badge = badge.clone();
                        chosen_gap = gap;
                        break 'fit;
                    }
                }
            }
        }
        let badge_w = selection::display_width(&chosen_badge).min(room);
        let controls_x = (header_x + room as u16)
            .saturating_sub(badge_w as u16)
            .saturating_sub(chosen_gap as u16)
            .saturating_sub(controls_w as u16);
        let title_budget = usize::from(
            controls_x
                .saturating_sub(header_x)
                .saturating_sub(chosen_gap as u16),
        );
        let title = selection::truncate(&chosen_title, title_budget.max(1));
        let tab = Rect::new(controls_x, header_y, 3, 1);
        let help = Rect::new(controls_x + 3, header_y, 2, 1);
        layout.header = Rect::new(header_x, header_y, room as u16, 1);
        layout.tabs = vec![Rect::default(), tab];
        layout.footer = can_help.then_some(help);

        let guidance = guidance.map(|text| {
            if selection::display_width(text) > room {
                label("Wait for a free slot", "等待名额释放")
            } else {
                text
            }
        });
        let notices: Vec<&str> = [guidance, self.hint_text()].into_iter().flatten().collect();
        let footer_h = u16::from(inner.height >= 2 && room > 0);
        let max_notices = inner.height.saturating_sub(1 + footer_h).max(0) as usize;
        let notices = notices.into_iter().take(max_notices).collect::<Vec<_>>();
        let notice_h = notices.len() as u16;
        let body_h = inner
            .height
            .saturating_sub(footer_h + notice_h)
            .max(1)
            .min(inner.height.saturating_sub(footer_h + notice_h).max(1));
        layout.body = Rect::new(inner.x, inner.y, inner.width, body_h);

        let buffer = frame.buffer_mut();
        // The shared rounded frame keeps its corners and bottom border; the
        // compact header lives in the top border row like the existing Team
        // compact frame, and the action hint row sits inside the border.
        buffer.set_string(header_x, header_y, " ".repeat(room), theme::panel_surface());
        buffer.set_string(header_x, header_y, &title, theme::panel_heading());
        if controls_x < header_x + room as u16 {
            buffer.set_string(tab.x, header_y, "Tab", theme::tool_object_style());
            if can_help {
                buffer.set_string(help.x, header_y, " ?", theme::focus());
            }
        }
        if badge_w > 0 {
            let badge_x = header_x + room as u16 - badge_w as u16;
            buffer.set_string(badge_x, header_y, &chosen_badge, badge_style);
        }
        let footer_y = inner.y + inner.height - footer_h;
        for (index, text) in notices.iter().enumerate() {
            frame.render_widget(
                Line::styled(selection::truncate(text, room), theme::warning()),
                Rect::new(header_x, inner.y + body_h + index as u16, inner.width, 1),
            );
        }
        if footer_h > 0 {
            let text = self.compact_footer(room);
            frame.render_widget(
                Line::styled(text, theme::tool_object_style()),
                Rect::new(header_x, footer_y, inner.width, 1),
            );
        }
    }

    fn compact_capacity(&self) -> (Vec<String>, Style) {
        let Some(&Capacity { running, limit }) = self.board.team.capacity.as_ref() else {
            return (
                vec![
                    label("quota unknown", "可派未知").to_string(),
                    label("unknown", "未知").to_string(),
                    "?".to_string(),
                ],
                theme::tool_object_style(),
            );
        };
        let free = limit.saturating_sub(running);
        if running > limit {
            let over = running - limit;
            let full = format!(
                "{} · {running}/{limit}",
                match crate::i18n::locale() {
                    crate::i18n::Locale::Zh => format!("超额{over}"),
                    _ => format!("Over {over}"),
                }
            );
            let short = match crate::i18n::locale() {
                crate::i18n::Locale::Zh => format!("超额{over}"),
                _ => format!("Over {over}"),
            };
            (
                vec![full, format!("{running}/{limit}"), short],
                theme::anomaly_text_style(),
            )
        } else if free == 0 {
            (
                vec![
                    format!("{} · {running}/{limit}", label("Full", "已满")),
                    format!("{running}/{limit}"),
                    label("Full", "已满").to_string(),
                ],
                theme::warning(),
            )
        } else {
            (
                vec![
                    format!("{}{free} · {running}/{limit}", label("free ", "可派")),
                    format!("{running}/{limit}"),
                    format!("{}{free}", label("free ", "可派")),
                ],
                theme::info(),
            )
        }
    }

    fn compact_footer(&self, width: usize) -> String {
        let sep = " · ";
        let commands = self.commands();
        let mut chosen = Vec::new();
        if let Some(enter) = commands.enter {
            let action = match enter {
                Enter::Member(id) if self.board.interactive(id).is_some() => label("Chat", "对话"),
                Enter::Member(_) => tr(k::SHEET_TEAM_ENTER),
                Enter::Detail => tr(k::SHEET_TEAM_DETAIL),
                Enter::Enable => tr(k::SHEET_TEAM_ENABLE),
            };
            chosen.push(format!("Enter {action}"));
        }
        chosen.push(tr(k::SHEET_CLOSE_HINT).to_string());
        let mut extras = Vec::new();
        if self.can_retry_default() {
            extras.push(label("r Retry default", "r 重试默认").to_string());
        }
        if matches!(commands.interrupt, Some(Target::Member(_))) {
            extras.push(label("Ctrl+X Stop", "Ctrl+X 打断").to_string());
        }
        if let Some(mode) = commands.mode {
            extras.push(match mode {
                ModeChange::Enable => label("m Enable", "m 开启").to_string(),
                ModeChange::Disable => label("m Off", "m 关闭").to_string(),
            });
        }
        if self.tab == Tab::Members && self.has_history() {
            extras.push(if self.hide_history {
                label("h Show", "h 展开").to_string()
            } else {
                label("h Hide", "h 收起").to_string()
            });
        }
        if matches!(commands.interrupt, Some(Target::Job(_))) {
            extras.push(format!("Ctrl+X {}", tr(k::SHEET_TEAM_STOP)));
        }
        if self.tab == Tab::Members {
            extras.push(format!("Ctrl+T {}", tr(k::SHEET_TEAM_HIDE)));
        }
        for extra in extras {
            let base = chosen.join(sep);
            let candidate = if base.is_empty() {
                extra.clone()
            } else {
                format!("{base}{sep}{extra}")
            };
            if selection::display_width(&candidate) <= width {
                chosen.push(extra);
            }
        }
        let text = chosen.join(sep);
        if selection::display_width(&text) <= width {
            text
        } else {
            selection::truncate(&text, width)
        }
    }

    fn capacity_line(&self, width: usize, compact: bool) -> Line<'static> {
        let Some(&Capacity { running, limit }) = self.board.team.capacity.as_ref() else {
            return Line::styled(
                if compact {
                    label(" [unknown] ", " [名额未确认] ")
                } else {
                    label(
                        "  Slots unknown · No capacity data, not inferred from members",
                        "  名额未确认 · 未返回名额数据，不从名单推算",
                    )
                },
                theme::tool_object_style(),
            );
        };
        let free = limit.saturating_sub(running);
        let (status, style) = if running > limit {
            let over = running - limit;
            (
                if crate::i18n::locale() == crate::i18n::Locale::Zh {
                    format!("超额 {over} 位")
                } else {
                    format!("Over by {over}")
                },
                theme::anomaly_text_style(),
            )
        } else if free == 0 {
            (label("Full", "已满").into(), theme::warning())
        } else if compact {
            (format!("{} {free}", label("free", "余")), theme::info())
        } else {
            (
                match crate::i18n::locale() {
                    crate::i18n::Locale::Zh => format!("还能派 {free} 位"),
                    _ => format!("Can dispatch {free} more"),
                },
                theme::info(),
            )
        };
        if compact {
            return Line::styled(format!("[{status} · {running}/{limit}]"), style);
        }
        let mut left = vec![Span::raw("  ")];
        if limit > 12 || running > 16 {
            let filled = if limit == 0 {
                10
            } else {
                ((running.min(limit) as u128 * 10 + limit as u128 / 2) / limit as u128) as usize
            };
            left.push(Span::styled(
                format!("{}{}  ", "█".repeat(filled), "░".repeat(10 - filled)),
                style,
            ));
        } else {
            left.push(Span::styled(
                format!("{}{}", "●".repeat(running.min(limit)), "○".repeat(free)),
                if running > limit {
                    theme::warning()
                } else {
                    style
                },
            ));
            if running > limit {
                left.push(Span::styled(
                    format!("│{}", "●".repeat(running - limit)),
                    style,
                ));
            }
            left.push(Span::raw("  "));
        }
        left.push(Span::styled(status, style.add_modifier(Modifier::BOLD)));
        if free == 0 {
            left.push(Span::styled(
                label(" · Cannot dispatch", " · 暂不能再派"),
                style,
            ));
        }
        columns(
            left,
            vec![Span::styled(
                if running > limit {
                    match crate::i18n::locale() {
                        crate::i18n::Locale::Zh => format!("已占 {running} / 上限 {limit}  "),
                        _ => format!("{running} used / {limit} limit  "),
                    }
                } else {
                    format!("{running} / {limit}  ")
                },
                theme::primary_text(),
            )],
            width,
        )
        .style(theme::team_capacity_surface(style))
    }

    fn group_line(&self, group: &str, count: usize, width: usize) -> Line<'static> {
        let (symbol, hint, style) = match group {
            "resident" => ("●", "", theme::panel_heading()),
            "readonly" => ("·", "", theme::tool_object_style()),
            "exited" if self.hide_history => {
                ("▸", label("h Show", "h 展开"), theme::tool_object_style())
            }
            "exited" => ("▾", label("h Hide", "h 收起"), theme::tool_object_style()),
            _ => ("?", "", theme::muted()),
        };
        let name = format!(" {symbol} {} ({count})", residency_label(group));
        let hint = if !hint.is_empty()
            && selection::display_width(&name) + selection::display_width(hint) + 3 <= width
        {
            hint
        } else if group == "exited" {
            "h"
        } else {
            ""
        };
        columns(
            vec![Span::styled(name, style.add_modifier(Modifier::BOLD))],
            if hint.is_empty() {
                Vec::new()
            } else {
                vec![Span::styled(format!("{hint} "), style)]
            },
            width,
        )
        .style(theme::team_group_surface(style))
    }

    pub(crate) fn compact_sheet_title(&self) -> String {
        let page = match self.tab {
            Tab::Members => label("Members", "成员"),
            Tab::Tasks => label("Shared tasks", "共享任务"),
            Tab::Jobs => label("Commands", "后台命令"),
        };
        format!(" Team · {page} ")
    }

    pub(crate) fn compact_sheet_footer(&self) -> String {
        let enter = match self.commands().enter {
            Some(Enter::Member(_)) => Some(format!("Enter {}", tr(k::SHEET_TEAM_ENTER))),
            Some(Enter::Detail) => Some(format!("Enter {}", tr(k::SHEET_TEAM_DETAIL))),
            Some(Enter::Enable) => Some(format!("Enter {}", tr(k::SHEET_TEAM_ENABLE))),
            None => None,
        };
        let mut parts = vec!["Tab".to_string(), tr(k::SHEET_HELP).to_string()];
        if let Some(enter) = enter {
            parts.push(enter);
        }
        parts.push(tr(k::SHEET_CLOSE_HINT).to_string());
        parts.join(" · ")
    }

    pub(crate) fn tab_capsules(&self) -> Vec<(String, bool)> {
        [
            (Tab::Members, label("Members", "成员")),
            (Tab::Tasks, label("Shared tasks", "共享任务")),
            (Tab::Jobs, label("Commands", "后台命令")),
        ]
        .into_iter()
        .map(|(tab, text)| (text.into(), tab == self.tab))
        .collect()
    }

    pub(crate) fn can_open_help(&self) -> bool {
        self.mode_dialog.is_none() && !self.board.team.saving
    }

    pub(crate) fn outside_close(&mut self) {
        if self.can_open_help() {
            self.close();
        }
    }

    fn close(&mut self) {
        self.job_error = None;
        self.open = false;
        if self.tab == Tab::Jobs {
            self.close_detail();
        } else {
            self.reset_detail_scroll();
        }
    }

    pub(crate) fn select_tab(&mut self, index: usize) {
        if self.mode_dialog.is_some() {
            return;
        }
        let Some(&tab) = [Tab::Members, Tab::Tasks, Tab::Jobs].get(index) else {
            return;
        };
        if self.tab == tab {
            return;
        }
        self.job_error = None;
        self.close_detail();
        self.tab = tab;
        self.selection = 0;
        self.selection_stale = false;
        self.selected_id = None;
        self.move_selection(0);
        self.viewport = Default::default();
    }

    fn move_tab(&mut self, reverse: bool) {
        let index = match self.tab {
            Tab::Members => 0,
            Tab::Tasks => 1,
            Tab::Jobs => 2,
        };
        self.select_tab((index + if reverse { 2 } else { 1 }) % 3);
    }

    pub(crate) fn background_counts(&self) -> (usize, usize, usize) {
        let (members, external) = self
            .board
            .work
            .subagents
            .iter()
            .filter(|member| member_is_running(member))
            .fold((0, 0), |(members, external), member| {
                if member.mode == "external" {
                    (members, external + 1)
                } else {
                    (members + 1, external)
                }
            });
        let commands = self
            .board
            .work
            .jobs
            .iter()
            .filter(|job| job.active_for(&self.board.work.session_id))
            .count();
        (members, commands, external)
    }

    pub(super) fn stamp(&self, mut action: TuiAction) -> TuiAction {
        action.session_id = Some(self.board.work.session_id.clone());
        action.generation = i64::try_from(self.board.work.generation).ok();
        action
    }

    /// Detail actions resolve by the stable detail identity in the current
    /// snapshot, independent of the hidden list selection/viewport. List
    /// actions keep using the list cursor.
    fn detail_row(&self) -> Option<Row<'_>> {
        if self.selection_stale || !self.detail {
            return None;
        }
        let id = self.detail_id.as_deref()?;
        self.rows()
            .into_iter()
            .find(|row| matches!(row, Row::Task(_) | Row::Job(_)) && row.identity() == id)
    }

    fn active_row(&self) -> Option<Row<'_>> {
        if self.detail {
            return self.detail_row();
        }
        if self.selection_stale {
            return None;
        }
        self.rows().get(self.selection).copied()
    }

    fn commands(&self) -> Commands<'_> {
        let mode = self.mode_change();
        let row = self.active_row();
        let mut commands = Commands {
            enter: None,
            mode,
            interrupt: None,
            assignee: None,
        };
        if !self.selection_stale {
            match row {
                Some(Row::Member(member)) if member.can_open() => {
                    commands.enter = Some(Enter::Member(&member.id));
                    if member.can_stop && member.mode == "continuable" {
                        commands.interrupt = Some(Target::Member(&member.id));
                    }
                }
                Some(Row::Task(task)) => {
                    commands.enter = Some(Enter::Detail);
                    if let Some(owner) = task.owner_id.as_deref() {
                        if owner == self.board.work.session_id && self.is_member() {
                            commands.assignee = Some(Assignee::Root);
                        } else if self
                            .board
                            .work
                            .subagents
                            .iter()
                            .any(|m| m.id == owner && m.can_open())
                        {
                            commands.assignee = Some(Assignee::Member(owner));
                        }
                    }
                }
                Some(Row::Job(job)) => {
                    commands.enter = Some(Enter::Detail);
                    if job.active_for(&self.board.work.session_id)
                        && job.status == "running"
                        && job.stop_requested_at.is_none()
                    {
                        commands.interrupt = Some(Target::Job(&job.id));
                    }
                }
                None if matches!(mode, Some(ModeChange::Enable)) => {
                    commands.enter = Some(Enter::Enable)
                }
                _ => {}
            }
        }
        commands
    }

    fn member_footer(&self, width: usize) -> String {
        let mut keys = Vec::new();
        let commands = self.commands();
        if self.can_retry_default() {
            keys.push(label("r Retry default", "r 重试默认"));
        }
        if matches!(commands.interrupt, Some(Target::Member(_))) {
            keys.push(label("Ctrl+X Stop", "Ctrl+X 打断"));
        }
        if self.has_history() {
            keys.push(if self.hide_history {
                label("h Show", "h 展开")
            } else {
                label("h Hide", "h 收起")
            });
        }
        if let Some(mode) = commands.mode {
            keys.push(match mode {
                ModeChange::Enable => label("m On", "m 启用"),
                ModeChange::Disable => label("m Off", "m 关闭 Team"),
            });
        }
        match commands.enter {
            Some(Enter::Member(id)) if self.board.interactive(id).is_some() => {
                keys.push(label("Enter Chat", "Enter 对话"))
            }
            Some(Enter::Member(_)) => keys.push(match crate::i18n::locale() {
                crate::i18n::Locale::Zh => "Enter 查看记录",
                crate::i18n::Locale::En => "Enter View record",
            }),
            Some(Enter::Detail) => keys.push(match crate::i18n::locale() {
                crate::i18n::Locale::Zh => "Enter 详情",
                crate::i18n::Locale::En => "Enter Details",
            }),
            Some(Enter::Enable) => keys.push(match crate::i18n::locale() {
                crate::i18n::Locale::Zh => "Enter 开启 Team",
                crate::i18n::Locale::En => "Enter Enable Team",
            }),
            None => {}
        }
        if matches!(commands.interrupt, Some(Target::Job(_))) {
            keys.push(match crate::i18n::locale() {
                crate::i18n::Locale::Zh => "Ctrl+X 终止作业",
                crate::i18n::Locale::En => "Ctrl+X Stop job",
            });
        }
        keys.push(match crate::i18n::locale() {
            crate::i18n::Locale::Zh => "Ctrl+T 收起",
            crate::i18n::Locale::En => "Ctrl+T Hide",
        });
        keys.push(label("Esc Close", "Esc 关闭"));
        let actions: Vec<String> = keys.into_iter().map(str::to_owned).collect();
        let prefix = self
            .board
            .team
            .capacity
            .is_some()
            .then_some(label("Main excluded", "主会话不占名额"));
        fit_action_footer(prefix, &actions, width)
    }

    pub(crate) fn list_sheet_headers(&self) -> crate::render::sheet::ListSheetColumnRow {
        match self.tab {
            Tab::Tasks => crate::render::sheet::ListSheetColumnRow {
                leading: vec![label("ID", "ID").to_string()],
                body: label("Task", "任务").to_string(),
                status: label("Status", "状态").to_string(),
            },
            Tab::Jobs | Tab::Members => crate::render::sheet::ListSheetColumnRow::default(),
        }
    }

    pub(crate) fn list_sheet_footer(&self, width: usize, compact: bool) -> String {
        if let Some(hint) = self.hint_text() {
            return hint.to_string();
        }
        if compact {
            let enter = match self.commands().enter {
                Some(Enter::Member(_)) => Some(format!("Enter {}", tr(k::SHEET_TEAM_ENTER))),
                Some(Enter::Detail) => Some(format!("Enter {}", tr(k::SHEET_TEAM_DETAIL))),
                Some(Enter::Enable) => Some(format!("Enter {}", tr(k::SHEET_TEAM_ENABLE))),
                None => None,
            };
            let mut parts = vec!["Tab".to_string(), tr(k::SHEET_HELP).to_string()];
            if let Some(enter) = enter {
                parts.push(enter);
            }
            parts.push(tr(k::SHEET_CLOSE_HINT).to_string());
            return fit_action_footer(None, &parts, width);
        }
        let (_, footer) = self.shortcuts(u16::MAX);
        let actions: Vec<String> = footer
            .into_iter()
            .map(|(key, action)| format!("{key} {action}"))
            .collect();
        fit_action_footer(None, &actions, width)
    }

    fn has_history(&self) -> bool {
        self.board
            .work
            .subagents
            .iter()
            .any(|m| residency_key(m.residency.as_deref()) == "exited")
    }

    pub(crate) fn shortcuts(&self, width: u16) -> (Vec<Shortcut>, Vec<Shortcut>) {
        use crate::i18n::{k, tr};
        if self.mode_dialog.is_some() {
            return (Vec::new(), vec![("Esc", tr(k::SHEET_BACK))]);
        }
        let fit = |text: &'static str, short: &'static str| {
            if self.tab == Tab::Members && selection::display_width(text) > usize::from(width) {
                short
            } else {
                text
            }
        };
        let commands = self.commands();
        if self.detail && !self.selection_stale {
            // Detail help is about the detail body, not list selection. Both
            // Enter and Esc return in one press; scroll keys stay on the body.
            let mut help = vec![
                ("Enter", tr(k::SHEET_BACK)),
                ("Esc", tr(k::SHEET_BACK)),
                ("↑/↓", tr(k::SHEET_TEAM_DETAIL_SCROLL)),
                ("PgUp/PgDn", tr(k::SHEET_TEAM_DETAIL_SCROLL_PAGE)),
                ("Home/End", tr(k::SHEET_TEAM_DETAIL_SCROLL_ENDS)),
                (label("Wheel", "滚轮"), tr(k::SHEET_TEAM_DETAIL_SCROLL)),
            ];
            if self.reader.as_ref().is_some_and(JobReader::can_copy) {
                help.push(("y", label("Copy output", "复制输出")));
            }
            if matches!(commands.interrupt, Some(Target::Job(_))) {
                help.push(("Ctrl+X", label("Request stop", "请求中断")));
            } else if matches!(commands.interrupt, Some(Target::Member(_))) {
                help.push((
                    "Ctrl+X",
                    fit(tr(k::SHEET_TEAM_INTERRUPT), label("Interrupt", "打断")),
                ));
            }
            if commands.assignee.is_some() {
                help.push(("Ctrl+O", tr(k::SHEET_TEAM_OWNER)));
            }
            help.push(("Ctrl+T", tr(k::SHEET_TEAM_HIDE)));
            return (help, Vec::new());
        }
        let mut footer = Vec::new();
        if self.tab == Tab::Members && self.has_history() {
            footer.push((
                "h",
                if self.hide_history {
                    fit(label("show history", "展开历史"), label("Show", "展开"))
                } else {
                    fit(label("hide history", "收起历史"), label("Hide", "收起"))
                },
            ));
        }
        if self.can_retry_default() {
            footer.push((
                "r",
                label("Retry new root default only", "仅重试新根默认值"),
            ));
        }
        if let Some(mode) = commands.mode {
            footer.push((
                "m",
                fit(
                    mode.label(),
                    match mode {
                        ModeChange::Enable => label("Enable", "开启"),
                        ModeChange::Disable => label("Off", "关闭"),
                    },
                ),
            ));
        }
        match commands.enter {
            Some(Enter::Member(id)) if self.board.interactive(id).is_some() => {
                footer.push(("Enter", label("Chat", "对话")))
            }
            Some(Enter::Member(_)) => {
                footer.push(("Enter", fit(tr(k::SHEET_TEAM_ENTER), label("View", "查看"))))
            }
            Some(Enter::Detail) => footer.push(("Enter", tr(k::SHEET_TEAM_DETAIL))),
            _ => {}
        }
        if matches!(commands.interrupt, Some(Target::Job(_))) {
            footer.push(("Ctrl+X", label("Stop by ID", "按 ID 中断")));
        }
        footer.push(("Ctrl+T", tr(k::SHEET_TEAM_HIDE)));

        let mut help = footer.clone();
        if matches!(commands.enter, Some(Enter::Enable)) {
            help.push((
                "Enter",
                fit(tr(k::SHEET_TEAM_ENABLE), label("Enable", "开启")),
            ));
        }
        if matches!(commands.interrupt, Some(Target::Member(_))) {
            help.push((
                "Ctrl+X",
                fit(tr(k::SHEET_TEAM_INTERRUPT), label("Interrupt", "打断")),
            ));
        }
        if commands.assignee.is_some() {
            help.push(("Ctrl+O", tr(k::SHEET_TEAM_OWNER)));
        }
        if !self.rows().is_empty() {
            help.extend([
                (
                    "↑/↓",
                    fit(tr(k::SHEET_SELECT_ITEM), label("Select", "选择")),
                ),
                (
                    "PgUp/PgDn",
                    fit(tr(k::SHEET_SCROLL_PAGE), label("Page", "翻页")),
                ),
            ]);
        }
        help.push((
            "Esc",
            if self.detail {
                tr(k::SHEET_BACK)
            } else {
                fit(tr(k::SHEET_CLOSE), label("Close", "关闭"))
            },
        ));
        (help, footer)
    }

    fn open_member(&self, child: &str) -> TuiAction {
        self.stamp(TuiAction::subagent_transcript_open(child))
    }

    fn reveal_selection(&mut self) -> bool {
        if self.viewport.selection_visible(self.selection) {
            return false;
        }
        self.viewport.follow();
        true
    }

    fn activate(&mut self) -> Navigation {
        if self.selection_stale {
            return Navigation::Stay;
        }
        if self.detail {
            // Enter is the detail's second return key (with Esc): close it in
            // one press and reveal the selected row, never spending the first
            // press merely on revealing the hidden list viewport.
            self.close_detail();
            return Navigation::Stay;
        }
        if self.reveal_selection() {
            return Navigation::Stay;
        }
        match self.commands().enter {
            Some(Enter::Member(id)) => Navigation::Send(self.open_member(id)),
            Some(Enter::Detail) => {
                let Some(id) = self.current_row_identity() else {
                    return Navigation::Stay;
                };
                self.detail = true;
                self.detail_id = Some(id);
                self.reader = self.open_job_reader();
                Navigation::Stay
            }
            Some(Enter::Enable) => self.preview_mode(ModeChange::Enable),
            None => Navigation::Stay,
        }
    }

    pub(super) fn key(&mut self, key: &KeyEvent) -> Navigation {
        if self.mode_dialog.is_some() {
            return self.mode_key(key);
        }
        if self.detail && !self.selection_stale {
            let page = self.detail_page.max(1) as isize;
            match key.code {
                KeyCode::Char('y') if key.modifiers.is_empty() && self.reader.is_some() => {
                    return self.copy_job_output();
                }
                KeyCode::Up => {
                    self.scroll_detail_by(-1);
                    return Navigation::Stay;
                }
                KeyCode::Down => {
                    self.scroll_detail_by(1);
                    return Navigation::Stay;
                }
                KeyCode::PageUp => {
                    self.scroll_detail_by(-page);
                    return Navigation::Stay;
                }
                KeyCode::PageDown => {
                    self.scroll_detail_by(page);
                    return Navigation::Stay;
                }
                KeyCode::Home => {
                    self.scroll_detail_to(0);
                    return Navigation::Stay;
                }
                KeyCode::End => {
                    self.scroll_detail_to(self.detail_max_scroll);
                    return Navigation::Stay;
                }
                _ => {}
            }
        }
        if self.tab == Tab::Members && key.code == KeyCode::Char('h') && key.modifiers.is_empty() {
            self.toggle_history();
            return Navigation::Stay;
        }
        if crate::shortcuts::is_team_shortcut(key) {
            self.close();
            return Navigation::Stay;
        }
        if key.modifiers == KeyModifiers::CONTROL {
            match key.code {
                KeyCode::Char('o') => match self.commands().assignee {
                    Some(Assignee::Root) => return Navigation::Root,
                    Some(Assignee::Member(owner)) => {
                        return Navigation::Send(self.open_member(owner));
                    }
                    None => {}
                },
                KeyCode::Char('x') if key.kind == KeyEventKind::Press => {
                    if !self.detail && self.reveal_selection() {
                        return Navigation::Stay;
                    }
                    if let Some(target) = self.commands().interrupt {
                        let action = match target {
                            Target::Job(id) => {
                                let action = TuiAction::job_kill(id);
                                self.job_error = None;
                                action
                            }
                            Target::Member(id) => TuiAction::subagent_interrupt(id),
                        };
                        return Navigation::Send(self.stamp(action));
                    }
                }
                _ => {}
            }
            return Navigation::Stay;
        }
        let action = ListSheetController::handle_key(key, false);
        if let ListSheetAction::SwitchTab(direction) = action
            && matches!(key.modifiers, KeyModifiers::NONE | KeyModifiers::SHIFT)
        {
            self.move_tab(direction < 0);
            return Navigation::Stay;
        }
        if !key.modifiers.is_empty()
            || (key.kind != KeyEventKind::Press
                && matches!(
                    action,
                    ListSheetAction::Text('m' | 'r') | ListSheetAction::Confirm
                ))
        {
            return Navigation::Stay;
        }
        match action {
            ListSheetAction::Back if self.detail => self.close_detail(),
            ListSheetAction::Back => self.close(),
            ListSheetAction::Text('m') => {
                if let Some(change) = self.commands().mode {
                    return self.preview_mode(change);
                }
            }
            ListSheetAction::Text('r') if self.can_retry_default() => {
                return self.submit_mode("retry-default");
            }
            ListSheetAction::Page(direction) => {
                self.move_selection(direction * self.body.height.max(1) as isize);
            }
            ListSheetAction::Move(direction) => self.move_selection(direction),
            ListSheetAction::Home => {
                self.explicit_select(0, false);
            }
            ListSheetAction::End => {
                let end = self.rows().len().saturating_sub(1);
                self.explicit_select(end, false);
            }
            ListSheetAction::Confirm => return self.activate(),
            _ => {}
        }
        Navigation::Stay
    }

    fn toggle_history(&mut self) {
        if !self
            .rows()
            .iter()
            .any(|r| matches!(r, Row::Group("exited", _)))
        {
            return;
        }
        let was_stale = self.selection_stale;
        let id = self
            .selected_id
            .clone()
            .filter(|_| !was_stale)
            .or_else(|| self.current_row_identity());
        self.hide_history = !self.hide_history;
        self.close_detail();
        self.viewport.follow();
        let rows = self.rows();
        let preferred = self.selection;
        if was_stale {
            // Folding already-invalid history is not an explicit reselect of a
            // replacement row: keep the invalidation until the user chooses.
            let fallback = first_selectable(&rows, preferred);
            drop(rows);
            self.selection = fallback;
            return;
        }
        let mut next_id = None;
        let next = if let Some(id) = id {
            if let Some(position) = rows
                .iter()
                .position(|row| !matches!(row, Row::Group(..)) && row.identity() == id)
            {
                next_id = Some(id);
                position
            } else {
                // The selected exited member is folded away; visible fallback
                // is explicit and becomes the new tracked object (Echo in the
                // fixture). It is never an implicit rebind during a snapshot.
                let fallback = first_selectable(&rows, preferred);
                next_id = rows
                    .get(fallback)
                    .filter(|row| !matches!(row, Row::Group(..)))
                    .map(|row| row.identity().to_string());
                fallback
            }
        } else {
            let fallback = first_selectable(&rows, preferred);
            next_id = rows
                .get(fallback)
                .filter(|row| !matches!(row, Row::Group(..)))
                .map(|row| row.identity().to_string());
            fallback
        };
        drop(rows);
        self.selection = next;
        self.selected_id = next_id;
        self.selection_stale = false;
    }

    /// Explicitly select a real row. This is the single place where keyboard
    /// movement/Home/End clear invalidation: a list containing no selectable
    /// row (empty, or only group headers) has nothing to reselect, so it must
    /// leave `selection_stale` and the vanished identity untouched.
    fn explicit_select(&mut self, target: usize, prefer_before: bool) -> bool {
        let rows = self.rows();
        if !rows.iter().any(|row| !matches!(row, Row::Group(..))) {
            return false;
        }
        let target = target.min(rows.len().saturating_sub(1));
        let before = || {
            rows.iter()
                .take(target)
                .rposition(|row| !matches!(row, Row::Group(..)))
        };
        let after = || {
            rows.iter()
                .enumerate()
                .skip(target)
                .find(|(_, row)| !matches!(row, Row::Group(..)))
                .map(|(index, _)| index)
        };
        let next = if prefer_before && matches!(rows.get(target), Some(Row::Group(..))) {
            before().or_else(after)
        } else {
            after().or_else(before)
        }
        .unwrap_or_else(|| first_selectable(&rows, target));
        let next_id = rows
            .get(next)
            .filter(|row| !matches!(row, Row::Group(..)))
            .map(|row| row.identity().to_string());
        drop(rows);
        if self.selected_id != next_id || self.selection_stale {
            self.job_error = None;
        }
        self.selection = next;
        self.selected_id = next_id;
        self.selection_stale = false;
        self.close_detail();
        self.viewport.follow();
        true
    }

    fn move_selection(&mut self, by: isize) {
        let rows = self.rows();
        let target = self
            .selection
            .saturating_add_signed(by)
            .min(rows.len().saturating_sub(1));
        drop(rows);
        self.explicit_select(target, by < 0);
    }

    pub(crate) fn declare_body(
        &self,
        ctx: &mut crate::tui::ui_runtime::UiDeclaration<'_>,
        rects: &[Rect],
    ) {
        use crate::tui::ui_runtime::{UiIntent, UiLeaf};

        if self.mode_dialog.is_some() || self.body.is_empty() {
            return;
        }
        UiLeaf::default()
            .scrolling()
            .declare(ctx, "team-scroll", self.body);
        for (offset, (row, &area)) in self
            .rows()
            .iter()
            .skip(self.viewport.anchor())
            .zip(rects)
            .enumerate()
        {
            let leaf = UiLeaf::click(UiIntent::TeamRow(row.identity().to_owned())).scrolling();
            let leaf = if self.viewport.anchor() + offset == self.selection {
                leaf
            } else {
                leaf.hover(area)
            };
            leaf.declare(ctx, format!("team:{offset}"), area);
        }
    }

    pub(crate) fn declare_breadcrumb(&self, ctx: &mut crate::tui::ui_runtime::UiDeclaration<'_>) {
        use crate::tui::ui_runtime::{UiIntent, UiLeaf};

        for (index, (area, id)) in self.breadcrumb_hits.iter().enumerate() {
            UiLeaf::click(UiIntent::TeamMember(id.clone())).declare(
                ctx,
                format!("team-member:{index}"),
                *area,
            );
        }
    }

    pub(super) fn select_member(&self, id: &str) -> Option<Navigation> {
        self.breadcrumb_hits
            .iter()
            .any(|(_, member)| member == id)
            .then(|| {
                if id == self.board.work.session_id {
                    Navigation::Root
                } else {
                    Navigation::Send(self.open_member(id))
                }
            })
    }

    pub(super) fn click_row(&mut self, id: &str) -> Navigation {
        if self.mode_dialog.is_some() {
            return Navigation::Stay;
        }
        let Some(index) = self.rows().iter().position(|row| row.identity() == id) else {
            return Navigation::Stay;
        };
        if let Some(Row::Group(group, _)) = self.rows().get(index) {
            if *group == "exited" {
                self.toggle_history();
            }
            return Navigation::Stay;
        }
        if self.selection == index && !self.selection_stale {
            return self.activate();
        }
        // First click on a stale/other row explicitly reselects it; only a
        // subsequent click on the selected row activates, so a stale detail can
        // never act on the replacement row by one click.
        self.job_error = None;
        self.selection = index;
        self.selection_stale = false;
        self.selected_id = Some(id.to_string());
        self.viewport.follow();
        self.close_detail();
        Navigation::Stay
    }

    pub(super) fn scroll_rows(&mut self, delta: isize) {
        if self.mode_dialog.is_some() || (self.detail && !self.selection_stale) {
            self.scroll_detail_by(delta);
            return;
        }
        let max = self
            .rows()
            .len()
            .saturating_sub(usize::from(self.body.height));
        self.viewport.wheel(delta, max + 1);
    }

    pub(crate) fn open(&mut self) {
        self.open = true;
    }

    pub(crate) fn input_position(&self) -> impl PartialEq + use<> {
        (
            self.open,
            self.tab,
            self.selection,
            self.viewport,
            self.detail,
            self.mode_dialog,
        )
    }

    pub(crate) fn is_open(&self) -> bool {
        self.open
    }

    pub(crate) fn footer_label(&self) -> Option<&'static str> {
        (self.board.team.available && self.board.team.enabled).then_some("Team")
    }

    pub(crate) fn set_footer_hit(&mut self, rect: Rect) {
        self.footer = rect;
    }

    pub(crate) fn is_member(&self) -> bool {
        !self.member_path.is_empty()
    }

    pub(crate) fn request_leave(&mut self) {
        self.leave_requested = true;
    }

    pub(crate) fn render_breadcrumb(&mut self, frame: &mut crate::terminal::Frame<'_>, area: Rect) {
        self.breadcrumb = area;
        self.breadcrumb_hits.clear();
        let Some((id, name)) = self.member_path.last() else {
            return;
        };
        let member = self.board.interactive(id);
        let activity = member.map_or(tr(k::ACTIVITY_UNKNOWN), |row| {
            member_activity_label(row).unwrap_or_else(|| residency_label("exited"))
        });
        let width = usize::from(area.width);
        let stop = if member.is_some_and(|row| row.can_stop) {
            " · /stop"
        } else {
            ""
        };
        let mut prefix = label("Esc Back · ", "Esc 返回 · ");
        let mut suffix = format!(" · {activity}{stop}");
        if width >= 72
            && let Some(row) = member
        {
            prefix = label("← Esc back to main │ Member: ", "← Esc 返回主会话 │ 成员：");
            suffix = format!(" · {activity} · {}{stop}", row.source_label(true));
        }
        if selection::display_width(prefix) + selection::display_width(&suffix) + 8 > width {
            prefix = "Esc · ";
            suffix = format!(" · {activity}{stop}");
        }
        let room = width
            .saturating_sub(selection::display_width(prefix) + selection::display_width(&suffix));
        let text = format!("{prefix}{}{suffix}", selection::truncate(name, room));
        frame.render_widget(Paragraph::new(text), area);
    }

    pub(crate) fn content_rows(&self) -> usize {
        self.board
            .work
            .subagents
            .len()
            .max(self.board.work.jobs.len())
            .max(self.board.team.tasks.len())
            .max(1)
            + 2
    }

    pub(crate) fn is_detail(&self) -> bool {
        self.detail && !self.selection_stale
    }

    pub(crate) fn selection(&self) -> usize {
        self.selection
    }

    pub(crate) fn sync_viewport(&mut self, body: Rect, viewport: crate::list_input::ListViewport) {
        self.body = body;
        self.viewport = viewport;
    }

    pub(crate) fn empty_message(&self) -> &'static str {
        match self.tab {
            Tab::Members if !self.board.team.available => label(
                "Team is unavailable in this environment",
                "当前环境不支持 Team",
            ),
            Tab::Members if !self.board.team.enabled => {
                if matches!(self.commands().enter, Some(Enter::Enable)) {
                    label(
                        "Team is off · Enter or m to enable",
                        "Team 未开启 · Enter 或 m 开启",
                    )
                } else {
                    label("Team is off", "Team 未开启")
                }
            }
            Tab::Members => label("No team members", "暂无成员"),
            Tab::Tasks => label("No shared tasks", "暂无共享任务"),
            Tab::Jobs => label("No background commands", "暂无后台命令"),
        }
    }

    pub(crate) fn detail_text(&self, width: u16) -> Option<String> {
        match self.detail_row()? {
            Row::Task(task) => Some(task.details()),
            Row::Job(job) => Some(self.job_details(job, width)),
            _ => None,
        }
    }

    pub(crate) fn hint_text(&self) -> Option<&str> {
        if self.selection_stale {
            return Some(label(
                "Selected item is no longer listed · pick",
                "所选条目已不在列表 · 重新选择",
            ));
        }
        self.notice
            .as_deref()
            .or_else(|| self.mode_hint())
            .or(self.board.team.failure.as_deref())
    }

    pub(crate) fn list_sheet_rows(&self) -> Vec<crate::render::sheet::ListSheetRow> {
        self.rows()
            .into_iter()
            .enumerate()
            .map(|(index, row)| {
                let selected = !self.selection_stale && index == self.selection;
                match row {
                    Row::Group(..) | Row::Member(_) => unreachable!(),
                    Row::Task(task) => crate::render::sheet::ListSheetRow {
                        label: format!("{}  {}", task.id, task.subject),
                        detail: Some(task.state_label().to_string()),
                        badge: None,
                        selected,
                        current: task.status == "in_progress",
                        indent: 0,
                    },
                    Row::Job(_) => unreachable!(),
                }
            })
            .collect()
    }

    pub(crate) fn list_sheet_columns(&self) -> Vec<crate::render::sheet::ListSheetColumnRow> {
        self.rows()
            .into_iter()
            .filter_map(|row| match row {
                Row::Task(task) => Some(crate::render::sheet::ListSheetColumnRow {
                    leading: vec![task.id.clone()],
                    body: task.subject.clone(),
                    status: task.state_label().to_string(),
                }),
                Row::Job(_) | Row::Group(..) | Row::Member(_) => None,
            })
            .collect()
    }
}

/// Fit complete action labels into `width` display columns. Actions are never
/// cut in half: when something must be dropped, a `?` help token points at the
/// full shortcut list instead. A prefix always keeps at least one space.
fn fit_action_footer(prefix: Option<&str>, actions: &[String], width: usize) -> String {
    let fits = |text: &str| selection::display_width(text) <= width;
    let help_full = tr(k::SHEET_HELP);
    let help_short = "?";
    let seps = [" · ", "  ", " "];
    for sep in seps {
        let body = actions.join(sep);
        if let Some(prefix) = prefix {
            for gap in ["    ", "  ", " "] {
                let text = format!("{prefix}{gap}{body}");
                if fits(&text) {
                    return text;
                }
            }
        } else if fits(&body) {
            return body;
        }
    }
    for keep in (0..actions.len()).rev() {
        for sep in seps {
            let body = if keep == 0 {
                String::new()
            } else {
                actions[..keep].join(sep)
            };
            for help in [help_full, help_short] {
                let tail = if body.is_empty() {
                    help.to_string()
                } else {
                    format!("{body}{sep}{help}")
                };
                if let Some(prefix) = prefix {
                    for gap in ["    ", "  ", " "] {
                        let text = format!("{prefix}{gap}{tail}");
                        if fits(&text) {
                            return text;
                        }
                    }
                } else if fits(&tail) {
                    return tail;
                }
            }
        }
    }
    if prefix.is_some() {
        let without = fit_action_footer(None, actions, width);
        if !without.is_empty() {
            return without;
        }
    }
    if fits(help_short) {
        help_short.to_string()
    } else {
        selection::truncate(help_short, width)
    }
}

fn member_total(total: usize) -> String {
    match crate::i18n::locale() {
        crate::i18n::Locale::Zh => format!("共 {total} 名成员"),
        _ if total == 1 => "1 member".into(),
        _ => format!("{total} members"),
    }
}

fn columns(left: Vec<Span<'static>>, right: Vec<Span<'static>>, width: usize) -> Line<'static> {
    let right = Line::from(right);
    let available = width.saturating_sub(right.width());
    let mut line = crate::tui::truncate_line(Line::from(left), available.saturating_sub(1));
    line.spans.push(Span::raw(
        " ".repeat(available.saturating_sub(line.width())),
    ));
    line.spans.extend(right.spans);
    line
}

struct MemberStatus {
    icon: &'static str,
    accent: Style,
    activity: Option<&'static str>,
}

impl SubagentSnapshot {
    fn member_group(&self) -> &'static str {
        if self.mode == "external" || (self.mode == "one-shot" && self.residency.is_none()) {
            "readonly"
        } else {
            residency_key(self.residency.as_deref())
        }
    }

    fn status(&self, compact: bool, selected: bool) -> MemberStatus {
        let muted = theme::tool_object_style();
        let group = self.member_group();
        let (icon, accent) = match group {
            "resident" => match self.turn.as_deref() {
                Some("output") | Some("running") => ("●", theme::team_success(selected)),
                Some("idle") => ("○", theme::info()),
                _ => ("?", muted),
            },
            "exited" => ("×", muted),
            "readonly" => ("·", muted),
            _ => ("?", muted),
        };
        MemberStatus {
            icon,
            accent,
            activity: if self.reason.is_some()
                || (compact && group == "readonly" && self.activity == "inactive")
            {
                None
            } else {
                member_activity_label(self)
            },
        }
    }

    fn line(
        &self,
        width: usize,
        compact: bool,
        selected: bool,
        inline_group: Option<&'static str>,
    ) -> Line<'static> {
        let MemberStatus {
            icon,
            accent,
            activity,
        } = self.status(compact, selected);
        let muted = theme::tool_object_style();
        let resident = residency_key(self.residency.as_deref()) == "resident";
        let name = self
            .label
            .as_deref()
            .filter(|name| !name.trim().is_empty())
            .unwrap_or(&self.id);
        let marker = if selected {
            "▎"
        } else if compact {
            icon
        } else {
            " "
        };
        let mut left = vec![Span::styled(
            format!(" {marker} "),
            if selected { theme::focus() } else { accent },
        )];
        if !compact {
            left.push(Span::styled(format!("{icon} "), accent));
        }
        if let Some(group) = inline_group {
            left.push(Span::styled(
                format!("{} · ", residency_label(group)),
                theme::muted(),
            ));
        }
        let mut right = if let Some(reason) = &self.reason {
            vec![Span::styled(selection::truncate(reason, width / 2), muted)]
        } else if let Some(text) = activity {
            let text = selection::truncate(text, width / 2);
            vec![Span::styled(text, accent)]
        } else {
            Vec::new()
        };
        let prefix = left.iter().map(Span::width).sum::<usize>();
        let space = width.saturating_sub(prefix + 1);
        const MIN_NAME: usize = 4;
        let mut used = right.iter().map(Span::width).sum::<usize>();
        if used + MIN_NAME > space {
            if let Some(first) = right.first_mut() {
                let trimmed = selection::truncate(&first.content, space.saturating_sub(MIN_NAME));
                first.content = trimmed.into();
                used = first.width();
            }
            if used + MIN_NAME > space {
                right.clear();
                used = 0;
            }
        }
        if self.can_open() {
            let source = self.source_label(compact);
            let raw = if right.is_empty() {
                source
            } else {
                format!(" · {source}")
            };
            let suffix = selection::truncate(&raw, space.saturating_sub(used + MIN_NAME));
            used += selection::display_width(&suffix);
            right.push(Span::styled(suffix, muted));
        }
        let budget = space.saturating_sub(used);
        let name = if selection::display_width(name) > budget {
            selection::truncate(name, budget)
        } else {
            name.to_owned()
        };
        left.push(Span::styled(
            name,
            if resident || selected {
                theme::primary_text().add_modifier(Modifier::BOLD)
            } else {
                muted
            },
        ));
        let line = columns(left, right, width);
        if selected {
            selection::selected(line, width)
        } else if resident {
            line.style(theme::team_resident_surface())
        } else {
            line
        }
    }

    fn can_open(&self) -> bool {
        matches!(self.kind.as_str(), "child" | "external")
    }
}

impl Row<'_> {
    fn identity(&self) -> &str {
        match self {
            Self::Group(group, _) => group,
            Self::Member(child) => &child.id,
            Self::Task(task) => &task.id,
            Self::Job(job) => job.row_key.as_deref().unwrap_or(&job.id),
        }
    }
}

pub(crate) fn residency_key(residency: Option<&str>) -> &'static str {
    match residency {
        Some("resident") => "resident",
        Some("exited") => "exited",
        _ => "unknown",
    }
}

pub(crate) fn residency_label(group: &str) -> &'static str {
    match group {
        "resident" => tr(k::MEMBER_GROUP_RESIDENT),
        "exited" => tr(k::MEMBER_GROUP_EXITED),
        "readonly" => label("Read-only delegations", "只读委派"),
        _ => tr(k::MEMBER_GROUP_UNKNOWN),
    }
}

pub(crate) fn activity_label(activity: &str) -> &'static str {
    match activity {
        "running" => tr(k::ACTIVITY_RUNNING),
        "inactive" => tr(k::ACTIVITY_NO_ACTIVITY),
        "idle" => tr(k::ACTIVITY_IDLE_REPORTED),
        _ => tr(k::ACTIVITY_UNKNOWN),
    }
}

pub(crate) fn transcript_activity_label(activity: &str) -> &'static str {
    activity_label(activity)
}

fn member_is_running(member: &SubagentSnapshot) -> bool {
    if member.kind != "child" || member.reason.is_some() {
        return false;
    }
    match residency_key(member.residency.as_deref()) {
        "resident" => matches!(member.turn.as_deref(), Some("output" | "running")),
        "exited" => false,
        _ => member.activity == "running",
    }
}

pub(crate) fn member_activity_label(member: &SubagentSnapshot) -> Option<&'static str> {
    match residency_key(member.residency.as_deref()) {
        "exited" => None,
        "resident" => Some(match member.turn.as_deref() {
            Some("output") => tr(k::ACTIVITY_STREAMING),
            Some("running") => tr(k::ACTIVITY_RUNNING),
            Some("idle") => tr(k::ACTIVITY_IDLE_REPORTED),
            _ => tr(k::ACTIVITY_UNKNOWN),
        }),
        _ => Some(activity_label(&member.activity)),
    }
}

pub(crate) fn member_mode_label(mode: &str) -> &'static str {
    match mode {
        "continuable" => tr(k::MEMBER_MODE_CONTINUABLE),
        "external" => tr(k::MEMBER_MODE_EXTERNAL),
        "one-shot" => tr(k::MEMBER_MODE_ONE_SHOT),
        _ => tr(k::MEMBER_MODE_UNKNOWN),
    }
}

fn first_selectable(rows: &[Row<'_>], preferred: usize) -> usize {
    let target = preferred.min(rows.len().saturating_sub(1));
    rows.iter()
        .enumerate()
        .skip(target)
        .find(|(_, row)| !matches!(row, Row::Group(..)))
        .map(|(index, _)| index)
        .or_else(|| {
            rows.iter()
                .enumerate()
                .take(target)
                .rev()
                .find(|(_, row)| !matches!(row, Row::Group(..)))
                .map(|(index, _)| index)
        })
        .unwrap_or(0)
}

impl SharedTask {
    fn state_label(&self) -> &str {
        if self.status == "pending" && !self.ready && !self.blocked_by.is_empty() {
            label("Blocked", "受阻")
        } else {
            match self.status.as_str() {
                "pending" => label("Pending", "待做"),
                "in_progress" => label("In progress", "进行中"),
                "completed" => label("Completed", "已完成"),
                status => status,
            }
        }
    }

    fn details(&self) -> String {
        let mut lines = vec![
            format!("{}: {}", label("ID", "任务 ID"), self.id),
            format!("{}: {}", label("Task", "任务"), self.subject),
            format!("{}: {}", label("Status", "状态"), self.state_label()),
        ];
        if !self.description.trim().is_empty() {
            lines.push(self.description.clone());
        }
        if let Some(owner) = self.owner_name.as_ref().or(self.owner_id.as_ref()) {
            lines.push(format!("{} {owner}", label("Owner", "负责人")));
        }
        if !self.blocked_by.is_empty() {
            lines.push(format!(
                "{} {}",
                label("Waiting on", "依赖"),
                self.blocked_by.join(", ")
            ));
        }
        lines.extend(self.write_scope_warnings.iter().cloned());
        lines.join("\n")
    }
}

pub(super) fn label(en: &'static str, zh: &'static str) -> &'static str {
    match crate::i18n::locale() {
        crate::i18n::Locale::Zh => zh,
        _ => en,
    }
}

pub(super) enum Navigation {
    Stay,
    Root,
    Send(TuiAction),
}

pub(super) fn member_path(board: &Board, id: &str) -> Vec<(String, String)> {
    let mut path = Vec::new();
    let mut next = id;
    while let Some(child) = board.work.subagents.iter().find(|child| child.id == next) {
        if path.iter().any(|(id, _)| id == next) {
            break;
        }
        path.push((
            child.id.clone(),
            child.label.clone().unwrap_or_else(|| child.id.clone()),
        ));
        let Some(parent) = &child.parent_id else {
            break;
        };
        next = parent;
    }
    path.push((
        board.work.session_id.clone(),
        label("Main session", "主会话").into(),
    ));
    path.reverse();
    path
}
