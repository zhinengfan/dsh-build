//! 快捷键速查（Ctrl+X / Ctrl+.）：screen/context registry 派生速查表，渲染为 frame 内就地
//! 浮层（`tui::render_shortcuts_overlay`，与 config picker 的浮层路径同款）。
//! 内容与各落地 Note 的实现事实同步维护；
//! 不实现过滤/详情页（命令面板是 Phase 3 职责）。
//!
//! 键位来源（权威）：
//! [键位约定](../../../docs/Reference/keyboard.md)
//! [历史回填](../../../docs/Reference/input.md)
//! [补全尾空格/MRU](../../../docs/Reference/input.md)
//! [Viewer r](../../../docs/Reference/terminal.md)
//! [撤销提示](../../../docs/Reference/keyboard.md)
//! [折叠锚定](../../../docs/Reference/terminal.md)

use ratatui::text::{Line, Span};

use crate::i18n::{k, tr};

pub(crate) enum QuoteHints {
    Timeline {
        quote: bool,
        copy: bool,
        details: bool,
        collapsed: Option<bool>,
        fork: bool,
    },
    Reader {
        quote: bool,
        copy: bool,
        copy_all: bool,
        multiple: bool,
    },
}

pub(crate) fn quote_hint_line(width: usize, context: QuoteHints) -> Line<'static> {
    use crate::theme;
    use ratatui::style::Modifier;
    use unicode_width::UnicodeWidthStr;

    let has_fork = matches!(context, QuoteHints::Timeline { fork: true, .. });
    let (actions, nav) = match context {
        QuoteHints::Timeline {
            quote,
            copy,
            details,
            collapsed,
            fork,
        } => (
            [
                quote.then_some(("Alt+R", k::HINT_QUOTE)),
                copy.then_some(("y", k::HINT_COPY)),
                fork.then_some(("f", k::HINT_FORK)),
                details.then_some(("Enter", k::HINT_DETAILS)),
                collapsed.map(|closed| ("e", if closed { k::HINT_EXPAND } else { k::HINT_FOLD })),
            ],
            [
                Some(k::HINT_INPUT),
                Some(k::HINT_SCROLL),
                Some(k::HINT_BACK),
            ],
        ),
        QuoteHints::Reader {
            quote,
            copy,
            copy_all,
            multiple,
        } => (
            [
                quote.then_some(("Alt+R", k::HINT_QUOTE_BLOCK)),
                copy.then_some(("y", k::HINT_COPY_BLOCK)),
                copy_all.then_some(("Y", k::HINT_COPY_ALL)),
                None,
                None,
            ],
            [
                multiple.then_some(k::HINT_BLOCK),
                Some(k::HINT_SEARCH),
                Some(k::HINT_BACK),
            ],
        ),
    };
    let mut line = Line::default();
    let key_style = theme::focus().add_modifier(Modifier::BOLD);
    for compact in [false, true] {
        line.spans.clear();
        for (key, label) in actions.into_iter().flatten() {
            let label = match label {
                k::HINT_FOLD | k::HINT_EXPAND | k::HINT_DETAILS if compact && has_fork => continue,
                k::HINT_QUOTE_BLOCK if compact => k::HINT_QUOTE,
                k::HINT_COPY_BLOCK if compact => k::HINT_COPY,
                _ => label,
            };
            if !line.spans.is_empty() {
                line.push_span("   ");
            }
            line.push_span(Span::styled(key, key_style));
            line.push_span(Span::styled(
                format!(" {}", tr(label)),
                theme::primary_text(),
            ));
        }
        if line.width() <= width {
            break;
        }
    }
    if line.width() > width {
        line.spans.clear();
        for (key, _) in actions.into_iter().flatten() {
            let gap = if line.spans.is_empty() { "" } else { " " };
            if line.width() + gap.len() + key.len() > width {
                break;
            }
            line.push_span(gap);
            line.push_span(Span::styled(key, key_style));
        }
        return line;
    }

    let mut right = String::new();
    let available = width - line.width();
    for label in nav.into_iter().rev().flatten().map(tr) {
        let gap = if right.is_empty() { "" } else { "   " };
        if label.width() + gap.len() + right.width() + 3 <= available {
            right.insert_str(0, gap);
            right.insert_str(0, label);
        }
    }
    if !right.is_empty() {
        let gap = if width == usize::MAX {
            3
        } else {
            available - right.width()
        };
        let mut style = theme::muted();
        if theme::color_support() == theme::ColorSupport::Mono {
            style = style.add_modifier(Modifier::DIM);
        }
        line.push_span(" ".repeat(gap));
        line.push_span(Span::styled(right, style));
    }
    line
}

/// 分组速查表（组 = i18n 键；行 = (键位, 动作 i18n 键)）。键位名不译
/// （边界）；组名/动作在 `lines` 渲染期查表（语言切换下一帧生效）。
/// 例外：含描述性文字的键位标签（「空闲 Esc ×2」等）
/// 同样走查表（`sc.keys.*`）—— 纯键名硬编码曾让 EN 速查表混排中文。
const FIXED_SHORTCUTS: [(&str, &[(&str, &str)]); 8] = [
    (
        k::SC_GROUP_INPUT,
        &[
            ("Enter", k::SC_INPUT_SEND),
            ("Shift+Enter / Alt+Enter", k::SC_INPUT_NEWLINE),
            ("Ctrl+M", k::SC_INPUT_MULTILINE),
            ("\\ + Enter", k::SC_INPUT_CONTINUATION),
            ("Ctrl+C", k::SC_INPUT_CTRL_C),
            // Composer 域的会话选择器 chord（同一 /resume）。
            ("Ctrl+R", k::SC_INPUT_RESUME),
            ("Ctrl+Q ×2", k::SC_INPUT_QUIT),
            ("Esc", k::SC_INPUT_ESC2),
            ("↑", k::SC_INPUT_HISTORY),
            (crate::settings_picker::TOGGLE_KEYS, k::SC_INPUT_SETTINGS),
        ],
    ),
    (
        k::SC_GROUP_FOCUS,
        &[
            ("Tab", k::SC_FOCUS_TAB),
            ("↑ ↓ / PageUp PageDown", k::SC_FOCUS_SELECT),
            ("← → / e", k::SC_FOCUS_FOLD),
            ("Enter", k::SC_FOCUS_VIEW),
            ("↑ ↓", k::SC_FOCUS_READER_BLOCK),
            ("PageUp / PageDown", k::SC_FOCUS_READER_SCROLL),
            ("y / Y", k::SC_FOCUS_READER_COPY),
            ("Alt+R", k::SC_FOCUS_QUOTE),
            ("/", k::SC_FOCUS_SEARCH),
            ("n / N", k::SC_FOCUS_MATCH),
            ("Home / End", k::SC_FOCUS_BOTTOM),
            ("Ctrl+E", k::SC_FOCUS_THINKING_ALL),
        ],
    ),
    (
        k::SC_GROUP_TIMELINE,
        &[
            ("Tab / Space", k::SC_TL_TAB),
            (k::SC_KEYS_PRINTABLE, k::SC_TL_PRINTABLE),
            ("⇧H / ⇧L", k::SC_TL_SHIFT_HL),
            ("/timeline", k::SC_TL_TIMELINE),
            ("Alt+R", k::SC_MINIMAL_QUOTE),
            ("/thinking [on|off]", k::SC_TL_THINKING),
            ("f", k::SC_TL_FORK),
            ("y", k::SC_TL_COPY),
            ("c", k::SC_TL_COPY_META),
            (k::SC_KEYS_COPY_RANGE, k::SC_TL_COPY_RANGE),
            ("e / ← →", k::SC_FOCUS_FOLD),
            ("G / End", k::SC_FOCUS_BOTTOM),
            ("Esc", k::SC_TL_ESC),
            ("Esc ×2 / /rewind", k::SC_TL_ESC2),
        ],
    ),
    (
        k::SC_GROUP_WORK,
        &[
            ("Ctrl+T", k::SC_WORK_TEAM),
            ("/todo", k::SC_WORK_TODO),
            ("/team", k::SC_WORK_TASKS),
            ("/queue", k::SC_WORK_QUEUE),
            ("Ctrl+S", k::SC_WORK_STASH),
            ("Ctrl+L", k::SC_INPUT_ACTIONS),
        ],
    ),
    (
        k::SC_GROUP_CARDS,
        &[
            ("Tab / Shift+Tab", k::SC_CARDS_WALK),
            ("1-9 · ↑ ↓", k::SC_CARDS_DIRECT),
            ("← →", k::SC_CARDS_SWITCH),
            ("Ctrl+N / Ctrl+P", k::SC_CARDS_BATCH),
            ("1 / 2", k::SC_CARDS_APPROVAL),
            ("Enter", k::SC_CARDS_PREVIEW),
            ("Esc", k::SC_CARDS_ESC),
            ("Ctrl+C", k::SC_CARDS_CTRL_C),
        ],
    ),
    (
        k::SC_GROUP_COMPLETION,
        &[
            ("/", k::SC_COMP_OPEN),
            ("Tab · Enter", k::SC_COMP_ACCEPT),
            ("Esc", k::SC_COMP_CLOSE),
        ],
    ),
    (
        k::SC_GROUP_SHELL,
        &[
            ("!", k::SC_SHELL_MODE),
            ("Tab", k::SC_SHELL_TAB),
            ("Esc", k::SC_SHELL_ESC),
        ],
    ),
    (
        k::SC_GROUP_MOUSE,
        &[
            (k::SC_KEYS_MOUSE_CLICK, k::SC_MOUSE_CLICK),
            (k::SC_KEYS_MOUSE_DOUBLE_CLICK, k::SC_MOUSE_DOUBLE_CLICK),
            (k::SC_KEYS_MOUSE_TICK, k::SC_MOUSE_TICK),
        ],
    ),
];

/// A page lists only commands available for the current selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PageCommand {
    Details,
    Scope,
    ClearFilter,
    Add,
    Stage,
    MakePrimary,
    Remove,
    Preview,
    TrySave,
    NextWorkspace,
    RefreshWorkspace,
    CreateInWorkspace,
    Discard,
    Back,
}

impl PageCommand {
    pub(crate) fn matches(self, key: &crossterm::event::KeyEvent) -> bool {
        use crossterm::event::{KeyCode, KeyModifiers};
        match (self, key.code, key.modifiers) {
            (Self::Details, KeyCode::Char('o'), KeyModifiers::CONTROL)
            | (
                Self::Scope | Self::NextWorkspace,
                KeyCode::Tab | KeyCode::BackTab,
                KeyModifiers::NONE | KeyModifiers::SHIFT,
            ) => true,
            (_, KeyCode::Char(ch), KeyModifiers::NONE) => self.binding().0.chars().eq([ch]),
            _ => false,
        }
    }

    pub(crate) fn binding(self) -> (&'static str, &'static str) {
        use PageCommand::*;
        let (keys, label) = match self {
            Details => ("Ctrl+O", k::PAGE_DETAILS),
            Scope => ("Tab", k::MODEL_HELP_SCOPE),
            ClearFilter => ("Enter", k::MODEL_CLEAR),
            Add => ("a", k::WS_ADD),
            Stage => ("Enter", k::WS_STAGE),
            TrySave => ("Enter", k::WS_TRY_SAVE),
            NextWorkspace => ("Tab", k::WS_SWITCH),
            RefreshWorkspace => ("r", k::WS_REFRESH),
            CreateInWorkspace => ("n", k::WS_CREATE),
            MakePrimary => ("p", k::WS_PRIMARY),
            Remove => ("d", k::WS_REMOVE),
            Preview => ("v", k::WS_PREVIEW),
            Discard => ("", k::WS_DISCARD),
            Back => ("Esc", k::PAGE_BACK),
        };
        (keys, tr(label))
    }
}

/// Shared input facts consumed by both the key router and help registry.
pub fn enter_sends(multiline: bool, modifiers: crossterm::event::KeyModifiers) -> bool {
    if multiline {
        !modifiers.is_empty()
    } else {
        modifiers.is_empty() || modifiers.contains(crossterm::event::KeyModifiers::CONTROL)
    }
}

/// The main surface and Team workbench share the same visibility key.
pub(crate) fn is_team_shortcut(key: &crossterm::event::KeyEvent) -> bool {
    use crossterm::event::{KeyCode, KeyModifiers};
    key.code == KeyCode::Char('t') && key.modifiers == KeyModifiers::CONTROL
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HelpFocus {
    #[default]
    Composer,
    Timeline,
    Viewer,
    Blocking,
    Work,
    Completion,
    Shell,
    Selection,
    ReadOnlyWork,
}

#[derive(Debug, Clone, Copy)]
pub enum TimelineEnter {
    View,
    Fold,
    OrcaFile,
}

#[derive(Debug, Clone, Copy)]
pub struct ShortcutContext {
    pub mode: crate::fullscreen::ScreenMode,
    pub multiline: bool,
    pub focus: HelpFocus,
    pub timeline_enter: TimelineEnter,
    pub timeline_fork: bool,
    pub has_stash: bool,
    pub question_scroll: bool,
    /// the open Viewer's attached source is still live, so `F` is
    /// usable. The cheat sheet must not name a no-op key.
    /// the open Viewer is currently pinned to a live tail, where
    /// `z` (Grok `center_selected`) is a no-op by contract.
    /// a search matcher is accepted, so `n`/`N` step matches.
    pub viewer_search_active: bool,
}

impl Default for ShortcutContext {
    fn default() -> Self {
        Self {
            mode: crate::fullscreen::ScreenMode::Fullscreen,
            multiline: false,
            focus: HelpFocus::Composer,
            timeline_enter: TimelineEnter::View,
            timeline_fork: false,
            has_stash: false,
            question_scroll: false,
            viewer_search_active: false,
        }
    }
}

/// Grok-style defaults for screen mode, then active-context availability.
/// Fixed rows are binding metadata; mode-dependent rows use router facts.
pub struct ShortcutRegistry {
    context: ShortcutContext,
}

impl ShortcutRegistry {
    pub(crate) fn page(
        model: &crate::TimelineModel,
        layer: crate::tui::modal_sheet::ModalLayer,
    ) -> Vec<PageCommand> {
        use crate::tui::modal_sheet::ModalLayer;
        use PageCommand::*;
        match layer {
            ModalLayer::Model => {
                let Some(picker) = model.model_picker() else {
                    return vec![];
                };
                if picker.details.is_some() || picker.pending_pick.is_some() {
                    return vec![Back];
                }
                let mut commands = Vec::new();
                if picker.can_open_details() {
                    commands.push(Details);
                }
                if picker.scope.is_some() {
                    commands.push(Scope);
                }
                if !picker.filter.is_empty() {
                    commands.push(ClearFilter);
                }
                if commands.is_empty() {
                    commands.push(Back);
                }
                commands
            }
            ModalLayer::Workspace => model
                .sheet
                .workspace
                .as_ref()
                .map_or_else(Vec::new, |w| w.commands()),
            _ => Vec::new(),
        }
    }

    pub fn new(context: ShortcutContext) -> Self {
        Self { context }
    }
    pub fn groups(&self) -> Vec<(&'static str, Vec<(&'static str, &'static str, bool)>)> {
        use crate::fullscreen::ScreenMode;
        use HelpFocus::*;
        use crossterm::event::KeyModifiers;
        let c = self.context;
        FIXED_SHORTCUTS
            .iter()
            .map(|(group, rows)| {
                let applicable = match *group {
                    k::SC_GROUP_INPUT => matches!(c.focus, Composer | Shell | Completion),
                    k::SC_GROUP_FOCUS | k::SC_GROUP_TIMELINE => {
                        c.mode == ScreenMode::Fullscreen && c.focus == Timeline
                    }
                    k::SC_GROUP_CARDS => c.focus == Blocking,
                    k::SC_GROUP_COMPLETION => matches!(c.focus, Composer | Completion),
                    k::SC_GROUP_SHELL => matches!(c.focus, Composer | Shell),
                    k::SC_GROUP_WORK => matches!(c.focus, Composer | Timeline | Work),
                    k::SC_GROUP_MOUSE => !matches!(c.focus, Selection | Blocking),
                    _ => false,
                };
                let rows = rows
                    .iter()
                    .map(|(keys, action)| {
                        let mut action = *action;
                        let mut active = applicable;
                        let mut keys = *keys;
                        if *group == k::SC_GROUP_INPUT {
                            if keys == "Enter" {
                                action = if enter_sends(c.multiline, KeyModifiers::NONE) {
                                    k::SC_INPUT_SEND
                                } else {
                                    k::SC_INPUT_NEWLINE
                                };
                            }
                            if keys == "Shift+Enter / Alt+Enter" {
                                action = if enter_sends(c.multiline, KeyModifiers::SHIFT) {
                                    k::SC_INPUT_SEND
                                } else {
                                    k::SC_INPUT_NEWLINE
                                };
                            }
                            if keys == "Ctrl+Q ×2" {
                                active = !matches!(
                                    c.focus,
                                    Blocking | Selection | Viewer | ReadOnlyWork | Completion
                                );
                            }
                        }
                        if action == k::SC_TL_FORK {
                            active &= c.timeline_fork;
                        }
                        if action == k::SC_MINIMAL_QUOTE {
                            active = c.mode == ScreenMode::Minimal
                                && matches!(c.focus, Composer | Viewer);
                        }
                        if action == k::SC_FOCUS_QUOTE {
                            active = c.mode == ScreenMode::Fullscreen
                                && matches!(c.focus, Timeline | Viewer);
                        }
                        if *group == k::SC_GROUP_INPUT && action == k::SC_INPUT_SETTINGS {
                            active = !matches!(c.focus, Blocking | Selection);
                        }
                        if *group == k::SC_GROUP_FOCUS && keys == "Tab" {
                            active = c.mode == ScreenMode::Fullscreen
                                && matches!(c.focus, Composer | Timeline);
                        }
                        if action == k::SC_FOCUS_VIEW {
                            match c.timeline_enter {
                                TimelineEnter::OrcaFile => {
                                    keys = "Enter / o";
                                    action = k::SC_FOCUS_ORCA_FILE;
                                }
                                TimelineEnter::Fold => action = k::SC_FOCUS_FOLD,
                                TimelineEnter::View => {}
                            }
                        }
                        if *group == k::SC_GROUP_FOCUS && keys == "/" {
                            active = c.mode == ScreenMode::Fullscreen && c.focus == Viewer;
                        }
                        if *group == k::SC_GROUP_FOCUS && keys == "↑ ↓" {
                            active = c.mode == ScreenMode::Fullscreen && c.focus == Viewer;
                        }
                        if *group == k::SC_GROUP_FOCUS && keys == "PageUp / PageDown" {
                            active = c.mode == ScreenMode::Fullscreen && c.focus == Viewer;
                        }
                        if *group == k::SC_GROUP_FOCUS && keys == "y / Y" {
                            active = c.mode == ScreenMode::Fullscreen && c.focus == Viewer;
                        }
                        if *group == k::SC_GROUP_FOCUS && keys == "n / N" {
                            active = c.mode == ScreenMode::Fullscreen
                                && c.focus == Viewer
                                && c.viewer_search_active;
                        }
                        if action == k::SC_WORK_TEAM {
                            active = matches!(c.focus, Composer | Timeline | Shell);
                        }
                        if *group == k::SC_GROUP_WORK && keys == "Ctrl+S" {
                            active = matches!(c.focus, Composer | Shell) && c.has_stash;
                        }
                        if *group == k::SC_GROUP_CARDS
                            && action == k::SC_CARDS_DIRECT
                            && c.question_scroll
                        {
                            keys = "1-9 · ↑↓ · Tab";
                            action = k::SC_CARDS_SCROLL;
                        }
                        if *group == k::SC_GROUP_MOUSE && keys == k::SC_KEYS_MOUSE_TICK {
                            active = active && c.mode == ScreenMode::Fullscreen;
                        }
                        (keys, action, active)
                    })
                    .collect();
                (*group, rows)
            })
            .collect()
    }
}

/// 速查模态状态：滚动偏移 + 最近一次渲染的物理行视口（用于钳制）。
#[derive(Debug, Default)]
pub struct ShortcutsModel {
    pub scroll: usize,
    other_scroll: usize,
    pub(crate) show_other: bool,
    #[cfg(test)]
    pub(crate) panel: ratatui::layout::Rect,
    #[cfg(test)]
    pub(crate) more: ratatui::layout::Rect,
    context: ShortcutContext,
    /// 视口几何按**物理行**记录（渲染侧每次 `set_viewport` 更新）。
    /// 逻辑行的行数与屏幕上能走到的行数不是一回事：一条说明折成 3 条物理行
    /// 时，按逻辑行钳制会让它的续行永远到达不了。
    viewport_rows: usize,
    viewport_total: usize,
}

impl ShortcutsModel {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_context(&mut self, context: ShortcutContext) {
        self.context = context;
    }

    pub fn lines(&self) -> Vec<Line<'static>> {
        let mut out = Vec::new();
        let mut shown = std::collections::HashSet::new();
        for (group, rows) in ShortcutRegistry::new(self.context).groups() {
            let rows = rows
                .into_iter()
                .filter(|(keys, action, active)| {
                    *active != self.show_other && shown.insert((*keys, *action))
                })
                .collect::<Vec<_>>();
            if rows.is_empty() {
                continue;
            }
            out.push(Line::from(Span::styled(
                format!("── {} ──", tr(group)),
                crate::theme::panel_heading(),
            )));
            for (keys, action, _) in rows {
                let keys = tr(keys);
                let pad = 23usize
                    .saturating_sub(unicode_width::UnicodeWidthStr::width(keys))
                    .max(2);
                out.push(Line::from(vec![
                    Span::styled(keys, crate::theme::info()),
                    Span::raw(" ".repeat(pad)),
                    Span::raw(tr(action)),
                ]));
            }
            out.push(Line::default());
        }
        out.pop(); // No trailing separator in the scroll window.
        out
    }

    pub fn physical_lines(&self, width: usize) -> Vec<Line<'static>> {
        let lines = self.lines();
        if width > 12 {
            crate::render::frame::fit_picker_lines(lines, width)
        } else {
            lines
                .into_iter()
                .flat_map(|line| crate::tui::widgets::wrap_line(&line, width.max(1)))
                .collect()
        }
    }

    pub(crate) fn page(&self) -> isize {
        self.viewport_rows.max(1) as isize
    }

    pub(crate) fn toggle_other(&mut self) {
        self.show_other = !self.show_other;
        std::mem::swap(&mut self.scroll, &mut self.other_scroll);
    }

    pub(crate) fn reset_opening(&mut self) {
        self.scroll = 0;
        self.other_scroll = 0;
        self.show_other = false;
    }

    /// 渲染侧登记本帧视口几何（可见物理行数 + 总物理行数），并把 scroll
    /// 钳进可达范围（↑/↓ 在两次渲染之间凭这份几何钳制）。
    pub fn set_viewport(&mut self, rows: usize, total_rows: usize) {
        self.viewport_rows = rows;
        self.viewport_total = total_rows;
        self.scroll = self.scroll.min(total_rows.saturating_sub(rows));
    }

    /// ↑/↓ 滚动：每次一行**物理行**（带钳制；几何来自 `set_viewport`）。
    pub fn scroll_by(&mut self, delta: isize) {
        let max = self
            .viewport_total
            .saturating_sub(self.viewport_rows.max(1));
        self.scroll = self.scroll.saturating_add_signed(delta).clamp(0, max);
    }
}

#[test]
fn quote_hints_preserve_keys_and_suppress_selection_conflicts() {
    use crate::i18n::{Locale, LocaleOverride};
    use ratatui::style::Modifier;

    let _locale = LocaleOverride::new(Some(Locale::Zh));
    let reader = |local: bool| QuoteHints::Reader {
        quote: !local,
        copy: !local,
        copy_all: true,
        multiple: true,
    };
    let wide = quote_hint_line(130, reader(false));
    assert_eq!(wide.width(), 130);
    assert!(wide.to_string().ends_with("↑↓ 切段   / 搜索   Esc 返回"));
    for span in wide.spans {
        assert_eq!(span.style.bg, None);
        assert_eq!(
            span.style.add_modifier.contains(Modifier::BOLD),
            matches!(span.content.as_ref(), "Alt+R" | "y" | "Y")
        );
    }
    let local = quote_hint_line(44, reader(true)).to_string();
    assert!(local.starts_with("Y 复制全文"));
    assert!(!local.contains("本段"));
    for width in 0..44 {
        let line = quote_hint_line(width, reader(false));
        assert!(line.width() <= width);
        assert_eq!(line.to_string().starts_with("Alt+R"), width >= 5);
    }
}
