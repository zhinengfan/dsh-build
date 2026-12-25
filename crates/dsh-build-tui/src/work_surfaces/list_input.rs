//! Search and filter state for list rows.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

use crate::i18n::{k, tr, tw};
use crate::list_input::QueryEditor;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListInputMode {
    /// `/`：全部行保持可见，命中行高亮并可 `n`/`N` 跳（Grok `MatchMode::Search`）。
    Search,
    /// `f`：不命中的行被隐藏（Grok `MatchMode::Filter`）。
    Filter,
}

impl ListInputMode {
    fn match_mode(self) -> ListMatchMode {
        match self {
            ListInputMode::Search => ListMatchMode::Search,
            ListInputMode::Filter => ListMatchMode::Filter,
        }
    }

    /// 输入条左对齐标签（Grok `InputBarMode::prompt()`，`state/mod.rs:177-186`：
    /// `Search => "/"`、`Filter => "f>"`）。
    fn label_key(self) -> &'static str {
        match self {
            ListInputMode::Search => k::LIST_SEARCH_LABEL,
            ListInputMode::Filter => k::LIST_FILTER_LABEL,
        }
    }
}

/// Grok `MatchMode`（`views/list_pane/state/mod.rs:25-32`）：Filter 隐藏不命中
/// 项、Search 保留全部行。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListMatchMode {
    Filter,
    Search,
}

/// Grok `ListMatcher`（`views/list_pane/state/mod.rs:34-117`）：查询、模式、物理行集的命中下标与 `n`/`N` 游标。
///
/// **查询语法**：Grok 用 `QueryKind::Regex`；dsh 用与 `login_picker`/
/// `settings_picker` 相同的**大小写不敏感子串**（`login_picker.rs:349-358` 的
/// `to_lowercase().contains()`）——本 crate 无 regex 依赖，且不得为一条键新增
/// 依赖（`Cargo.lock` 冻结）。四键行为（Search 全可见+高亮+`n`/`N`、Filter 隐
/// 藏、`y` 复制）逐条照抄，仅查询语法收窄，属**受约束的差异**而非部分复刻。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListMatcher {
    mode: ListMatchMode,
    /// 命中行的物理下标（升序）—— 调用方给出的物理行集里的位置。
    match_indices: Vec<usize>,
    /// `n`/`N` 的命中游标（Grok `ListMatcher::current_match`）。
    current_match: Option<usize>,
}

impl ListMatcher {
    fn new(mode: ListMatchMode) -> Self {
        Self {
            mode,
            match_indices: Vec::new(),
            current_match: None,
        }
    }

    pub fn mode(&self) -> ListMatchMode {
        self.mode
    }

    /// 命中数（`n`/`N` 的跳转域大小，测试判据）。
    pub fn match_count(&self) -> usize {
        self.match_indices.len()
    }

    /// 命中行的物理下标（升序）—— `f` 过滤态可见集的唯一来源（Grok
    /// `prepare_layout` 的 `vis_map = m.match_indices.clone()`，
    /// `state/methods.rs:605-614`）。
    pub fn match_indices(&self) -> &[usize] {
        &self.match_indices
    }

    /// Grok `ListMatcher::rebuild_matches`（`state/mod.rs:80-97`）：按显示序重
    /// 建命中下标；查询为空或无命中即空集（调用方负责空查询 → 无匹配器）。
    fn rebuild(&mut self, query: &str, texts: &[String]) {
        let query = query.trim().to_lowercase();
        self.match_indices = if query.is_empty() {
            Vec::new()
        } else {
            texts
                .iter()
                .enumerate()
                .filter(|(_, text)| text.to_lowercase().contains(&query))
                .map(|(index, _)| index)
                .collect()
        };
        self.current_match = self
            .current_match
            .filter(|cursor| *cursor < self.match_indices.len());
    }
}

/// 列表搜索和过滤的输入条状态。
/// 调用方提供已按面板规则过滤的物理行集。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListInputState {
    /// 输入条开着时的模式（Grok `ListPaneState::input_mode`）。
    mode: Option<ListInputMode>,
    /// 输入条的编辑缓冲（Grok `input_textarea.text()`）。同模式重入保留
    /// （Grok `open_input` 的 `reopen_same`，`methods.rs:1745-1760`）。
    query: QueryEditor,
    /// 已接受的匹配器（Grok `ListPaneState::matcher`）。
    matcher: Option<ListMatcher>,
    /// Grok `ListPaneState::show_highlights`（`state/mod.rs:321-322`，默认 true）：
    /// Filter 态 Enter 采纳后关掉（可见行全命中，高亮无信息），Search 态保留。
    show_highlights: bool,
}

impl Default for ListInputState {
    fn default() -> Self {
        Self {
            mode: None,
            query: QueryEditor::new(),
            matcher: None,
            show_highlights: true,
        }
    }
}

/// 条内按键的结果。调用方负责按条目身份重新定位选中行。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ListInputEdit {
    /// 键被条吃掉、缓冲未变（光标移动 / 未映射键）—— 无事可做。
    Consumed,
    /// 查询变了 → 调用方同帧 [`ListInputState::refresh`] 重建命中集并按自己的
    /// 锚定规则重定位选中行（Grok `apply_input_buffer`，`methods.rs:1970-2014`）。
    BufferChanged,
    /// Enter 采纳：条已关、匹配器保留（空查询＝取消，匹配器清掉）—— 可见集
    /// 可能因此变化（空查询放开 Filter），调用方同样按自己的选择锚定规则落点。
    Accepted,
    /// Esc / 空串 Backspace / 空串 Ctrl+W 取消：条关、缓冲清、匹配器清 —— 可见
    /// 集可能因此放开（Filter → 全集），调用方同样按选择锚定规则落点。
    Cancelled,
}

impl ListInputState {
    pub fn input_mode(&self) -> Option<ListInputMode> {
        self.mode
    }

    /// 输入条编辑缓冲（Grok `input_textarea.text()`）。
    pub fn query(&self) -> &str {
        self.query.text()
    }

    /// 已接受/活动匹配器（`n`/`N` 可跳性、状态行文案的判据）。
    pub fn matcher(&self) -> Option<&ListMatcher> {
        self.matcher.as_ref()
    }

    /// 命中高亮是否在场（Grok `show_highlights`；Filter 采纳后关闭）。
    pub fn show_highlights(&self) -> bool {
        self.show_highlights
    }

    pub(super) fn bar_open(&self) -> bool {
        self.mode.is_some()
    }

    /// Grok `open_input`（`methods.rs:1745-1760`）：同模式重入保留缓冲与已接受
    /// 查询（`reopen_same`），换模式起新词并清匹配器。`texts` 为空 ⇒ 不开条
    /// （Grok `todo_pane.rs:342`）。
    pub(super) fn open(&mut self, mode: ListInputMode, texts: &[String]) -> bool {
        if texts.is_empty() {
            return false;
        }
        let reopen_same = self
            .matcher
            .as_ref()
            .is_some_and(|matcher| matcher.mode == mode.match_mode());
        if !reopen_same {
            self.query.clear();
            self.matcher = None;
        }
        self.show_highlights = true;
        self.mode = Some(mode);
        true
    }

    /// 输入条开着时的按键（Grok `handle_key_event` 的 Search/Filter 臂，
    /// `methods.rs:1500-1540`）：Enter 采纳、Esc 取消、Ctrl+C 先清词（空则关
    /// 条）、空串上 Backspace/Ctrl+W 关条（nvim 同款）；其余键进编辑缓冲。
    /// **不重建匹配器** —— 缓冲变化由调用方同帧 [`Self::refresh`]（选中重定位
    /// 是分面规则，Grok 也把它放在 `apply_input_buffer` 的调用点模式分支里）。
    pub(super) fn handle_input_key(&mut self, key: &KeyEvent) -> ListInputEdit {
        match (key.code, key.modifiers) {
            (KeyCode::Enter, modifiers) if modifiers.is_empty() => {
                self.accept();
                ListInputEdit::Accepted
            }
            (KeyCode::Esc, modifiers) if modifiers.is_empty() => {
                self.cancel();
                ListInputEdit::Cancelled
            }
            (KeyCode::Char('c'), KeyModifiers::CONTROL) => {
                if self.query.is_empty() {
                    self.cancel();
                    ListInputEdit::Cancelled
                } else {
                    self.query.clear();
                    ListInputEdit::BufferChanged
                }
            }
            (KeyCode::Backspace, modifiers) if modifiers.is_empty() && self.query.is_empty() => {
                self.cancel();
                ListInputEdit::Cancelled
            }
            (KeyCode::Char('w'), KeyModifiers::CONTROL) if self.query.is_empty() => {
                self.cancel();
                ListInputEdit::Cancelled
            }
            (KeyCode::Char('w'), KeyModifiers::CONTROL) => {
                self.query.delete_word();
                ListInputEdit::BufferChanged
            }
            (KeyCode::Char(c), modifiers)
                if modifiers.is_empty() || modifiers == KeyModifiers::SHIFT =>
            {
                self.query.insert_char(c);
                ListInputEdit::BufferChanged
            }
            (KeyCode::Backspace, modifiers) if modifiers.is_empty() => {
                self.query.backspace();
                ListInputEdit::BufferChanged
            }
            (KeyCode::Delete, modifiers) if modifiers.is_empty() => {
                self.query.delete();
                ListInputEdit::BufferChanged
            }
            (KeyCode::Left, modifiers) if modifiers.is_empty() => {
                self.query.move_left();
                ListInputEdit::Consumed
            }
            (KeyCode::Right, modifiers) if modifiers.is_empty() => {
                self.query.move_right();
                ListInputEdit::Consumed
            }
            (KeyCode::Home, modifiers) if modifiers.is_empty() => {
                self.query.home();
                ListInputEdit::Consumed
            }
            (KeyCode::End, modifiers) if modifiers.is_empty() => {
                self.query.end();
                ListInputEdit::Consumed
            }
            // Grok：条开着时其余键一律被它吃掉（Search/Filter 臂末尾恒
            // `return true`）。
            _ => ListInputEdit::Consumed,
        }
    }

    /// Grok `accept_input`（`methods.rs:1765-1786`）：Enter 采纳 —— 保留匹配
    /// 器、关条；空查询等于取消（清匹配器）。Filter 态关掉高亮（可见行全命
    /// 中，高亮无信息），Search 态保留。
    fn accept(&mut self) {
        self.show_highlights = !matches!(self.mode, Some(ListInputMode::Filter));
        if self.query.is_empty() || self.matcher.is_none() {
            self.matcher = None;
            self.show_highlights = true;
        }
        self.mode = None;
    }

    /// Grok `cancel_input`（`methods.rs:1789-1794`）：Esc 取消 —— 清缓冲、清匹
    /// 配器、关条、恢复高亮。
    fn cancel(&mut self) {
        self.mode = None;
        self.query.clear();
        self.matcher = None;
        self.show_highlights = true;
    }

    /// 按当前缓冲/已接受查询重建命中集（Grok `rebuild_matches`）：条开着时查
    /// 询以编辑缓冲为准（Grok `apply_input_buffer` 一律读
    /// `input_textarea.text()`）；条关着时沿用已接受查询。空查询 ⇒ 无匹配器。
    pub(super) fn refresh(&mut self, texts: &[String]) {
        let Some(mode) = self
            .mode
            .map(ListInputMode::match_mode)
            .or_else(|| self.matcher.as_ref().map(ListMatcher::mode))
        else {
            return;
        };
        let query = self.query.text();
        if query.trim().is_empty() {
            self.matcher = None;
            return;
        }
        let mut matcher = ListMatcher::new(mode);
        matcher.rebuild(query, texts);
        self.matcher = Some(matcher);
    }

    /// 清掉已接受的匹配器；返回是否真的清了（Esc 阶梯的判据）。
    pub(super) fn clear_matcher(&mut self) -> bool {
        let had = self.matcher.is_some();
        self.matcher = None;
        self.show_highlights = true;
        had
    }

    /// 命中高亮的查询（小写）—— `show_highlights` 在场且查询非空才有；行渲染
    /// 据此把命中区段反显（Grok `render.rs:356-390` 的 post-pass 2），查询的
    /// trim/小写折叠与 `rebuild` 同一口径。
    pub(super) fn highlight_query(&self) -> Option<String> {
        if !self.show_highlights {
            return None;
        }
        self.matcher
            .as_ref()
            .map(|_| self.query.text().trim().to_lowercase())
            .filter(|query| !query.is_empty())
    }

    /// Filter 返回命中行的物理下标。Search 返回所有行下标。
    pub fn visible_indices(&self, base_len: usize) -> Vec<usize> {
        match self.matcher.as_ref() {
            Some(matcher) if matcher.mode == ListMatchMode::Filter => matcher
                .match_indices
                .iter()
                .copied()
                .filter(|index| *index < base_len)
                .collect(),
            _ => (0..base_len).collect(),
        }
    }

    /// 可见序 → 物理序（Grok `to_physical`）：Filter 态经命中集映射，Search 态
    /// 恒等。
    pub(super) fn physical_of_visible(&self, visible: usize) -> Option<usize> {
        match self.matcher.as_ref() {
            Some(matcher) if matcher.mode == ListMatchMode::Filter => {
                matcher.match_indices.get(visible).copied()
            }
            _ => Some(visible),
        }
    }

    /// 物理序 → 可见序（Grok `vis_map` 的逆映射；Filter 态即命中序）。
    pub(super) fn visible_of_physical(&self, physical: usize) -> Option<usize> {
        match self.matcher.as_ref() {
            Some(matcher) if matcher.mode == ListMatchMode::Filter => matcher
                .match_indices
                .iter()
                .position(|index| *index == physical),
            _ => Some(physical),
        }
    }

    /// `n`/`N`：在命中项之间跳（严格后/前，到尾/头回绕）—— Grok `next_match`/
    /// `prev_match`（`methods.rs:515-540`）配 `next_index_after`/
    /// `prev_index_before` 的包绕语义（`state/mod.rs:104-116`；Grok 自测
    /// `state_tests.rs:1156-1205` 钉 [0,2,4] 上 0→2→4→0 与 4→2→0→4）。返回新
    /// 的**可见序**；无匹配器 / 空命中集 ⇒ None（零动作）。
    pub(super) fn jump(&mut self, forward: bool, visible: usize) -> Option<usize> {
        let matcher = self.matcher.as_ref()?;
        let indices = &matcher.match_indices;
        if indices.is_empty() {
            return None;
        }
        let current = self.physical_of_visible(visible)?;
        let target = if forward {
            indices
                .iter()
                .find(|index| **index > current)
                .copied()
                .or_else(|| indices.first().copied())
        } else {
            indices
                .iter()
                .rev()
                .find(|index| **index < current)
                .copied()
                .or_else(|| indices.last().copied())
        }?;
        let visible = self.visible_of_physical(target)?;
        if let Some(matcher) = self.matcher.as_mut() {
            matcher.current_match = matcher
                .match_indices
                .iter()
                .position(|index| *index == target);
        }
        Some(visible)
    }

    /// Grok `apply_input_buffer` 的搜索态增量跳（`methods.rs:1989-2012`）：选中
    /// 行已是命中就不动；否则跳到最近的后继命中，到尾回绕到首个。返回目标**物
    /// 理序**（Search 态可见序 == 物理序）。
    pub(super) fn nearest_match(&mut self, physical: usize) -> Option<usize> {
        let matcher = self.matcher.as_ref()?;
        if matcher.match_indices.is_empty() {
            return None;
        }
        if matcher.match_indices.binary_search(&physical).is_ok() {
            return None;
        }
        let position = matcher
            .match_indices
            .partition_point(|index| *index < physical);
        let target = matcher
            .match_indices
            .get(position)
            .copied()
            .or_else(|| matcher.match_indices.first().copied())?;
        if let Some(matcher) = self.matcher.as_mut() {
            matcher.current_match = matcher
                .match_indices
                .iter()
                .position(|index| *index == target);
        }
        Some(target)
    }

    /// 输入条 / 已接受匹配器状态行（Grok `render_bottom_bar`，
    /// `list_pane/render.rs:499-556`）：条开着 = 左对齐 `搜索: <词>`；已接受
    /// = 右对齐 dim `[搜索: <词>]`。dock 面把这一行放在条目行**之下**（Grok
    /// 同：输入条是 pane 的底行），故条目区预算是「总预算 −1 + 1 行底条」。
    pub fn bar_line(&self, max_width: usize) -> Option<Line<'static>> {
        if let Some(mode) = self.mode {
            let label = tr(mode.label_key());
            let query = self
                .query
                .fitted_display(max_width.saturating_sub(label.width()));
            let text = format!("{label}{query}");
            return Some(Line::from(Span::styled(
                truncate_text(&text, max_width),
                Style::default().fg(crate::theme::palette().accent_info),
            )));
        }
        let matcher = self.matcher.as_ref()?;
        // 状态词照 Grok `render.rs:543-550` 的 `"search"`/`"filter"`，按 locale 折。
        let mode_word = tr(match matcher.mode {
            ListMatchMode::Search => k::LIST_MODE_SEARCH,
            ListMatchMode::Filter => k::LIST_MODE_FILTER,
        });
        let status = tw!(
            k::LIST_MATCH_STATUS,
            "mode" => mode_word,
            "query" => self.query.text()
        );
        let text = truncate_text(&status, max_width);
        // Grok 右对齐；dock 行宽固定，按剩余列左填充。
        let pad = max_width.saturating_sub(UnicodeWidthStr::width(text.as_str()));
        Some(Line::from(vec![
            Span::raw(" ".repeat(pad)),
            Span::styled(text, crate::theme::muted()),
        ]))
    }
}

/// 按**显示列**（grapheme cluster 宽度， 原语）截断到 `max_width` 列，
/// 只取首行；真的丢了内容时追加 `…`，且省略号自带 1 列预算 —— 结果宽度恒
/// ≤ `max_width`，省略号不会被末端裁掉（旧实现按 `chars().count()` 计量，
/// 汉字算 1 列、省略号还可能排在预算之外）。
pub(super) fn truncate_text(text: &str, max_width: usize) -> String {
    if max_width == 0 {
        return String::new();
    }
    let first_line = text.lines().next().unwrap_or(text);
    let (kept, truncated) = crate::tui::widgets::truncate_prefix(first_line, max_width);
    if !truncated {
        return kept;
    }
    // 省略号占 1 列：给省略号留位后重新取正文（短正文因此可能少 1 列，但截断
    // 标志一定可见）。
    let (body, _) = crate::tui::widgets::truncate_prefix(first_line, max_width - 1);
    format!("{body}…")
}
