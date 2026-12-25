//! Todo items and list interaction shared by the sheet and inline progress.

mod render;

use crossterm::event::{KeyEvent, KeyModifiers};
use ratatui::text::Line;
use serde::{Deserialize, Serialize};

use crate::dto::{JsonValue, TuiAction};
use crate::i18n::{k, tr};
use crate::list_input::{ListEdge, edge_selection, step_selection};
use crate::tui::sheet_controller::{ListSheetAction, ListSheetController};

use super::list_input::{ListInputEdit, ListInputMode, ListInputState, ListMatchMode, ListMatcher};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TodoItem {
    pub content: String,
    pub status: String,
}

/// 原停靠面板的最小终端列宽。
pub const TODO_DOCK_MIN_WIDTH: u16 = 16;

/// 原停靠面板的宽度判据。
pub fn todo_dock_hidden_at(width: u16) -> bool {
    width < TODO_DOCK_MIN_WIDTH
}

/// 切片 C（N「长文本的读处」）：两行溢出预览的硬上限 —— 全文按显示列
/// 折行后最多预览 2 行；超出部分不在屏上，只在提示行末以 `… (+N 行)` 计数。
/// 两行是**有限预览**，全文读处仍是 `Enter` → 只读视图（交付的
/// `open_text_viewer`，不依赖 Timeline 节点）。
pub const TODO_OVERFLOW_PREVIEW_ROWS: usize = 2;

pub type TodoInputMode = ListInputMode;
pub type TodoMatchMode = ListMatchMode;
pub type TodoMatcher = ListMatcher;

/// `TodoModel::selected_overflow` 的产出（切片 C「溢出文本与计数提供者」的
/// 形状；拼装进底部提示行槽位归 `render::frame`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TodoOverflow {
    /// 预览行（1..=2 行）；每行显示宽度 ≤ 构造时的 `width`，末行已为计数与
    /// 最短键位尾巴让出预算。
    pub lines: Vec<Line<'static>>,
    /// 「… (+N 行)」的 N：全文折行结果超出预览行数的剩余行数；预览装得下
    /// 时为 0（无计数）。
    pub more_lines: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TodoModel {
    items: Vec<TodoItem>,
    sheet_open: bool,
    /// Grok `show_done`（todo_pane.rs:242）默认 TRUE：completed/cancelled 项
    /// 默认可见（dsh 旧默认隐藏已废）。
    show_completed: bool,
    selected: usize,
    /// §6 keyboard ownership: a visible panel does NOT own the keyboard.
    /// Focus arrives with an explicit open or selection.
    focused: bool,
    /// Grok docked ListPane 滚动锚（todo_pane.rs ListPaneState 同义）：dock 行
    /// 数不足时窗口跟随选中行滚动（不再「… +N 项」提示档退化）。
    scroll: usize,
    follow_selection: bool,
    /// Recomputed by dock rendering for the same-frame shortcut contract.
    selected_truncated: bool,
    /// Window actually painted by the last `dock_lines` call: `(start, shown)`.
    /// The ModalSheet uses it for the shared `▲/▼` overflow marks.
    last_window: (usize, usize),
    input: ListInputState,
    /// 浏览态 `gg` 的第一击（本面导航，取代已撤下的单 `g` 进行中循环跳）：
    /// 只在两次相邻的 `g` 之间存续。任何**到达本面**的其他键、输入条开合、
    /// 失焦/关闭/重开都就地清除（见 [`Self::handle_key`] 与各可见性变更方法）
    /// —— 单 `g` 不吞键、也不再有任何跳转义。被上层模态/查看器截走的按键到
    /// 不了这里，前缀会跨过那次往返存活；代价只是下一次 `g` 可能提前跳首项。
    pending_g: bool,
}

impl Default for TodoModel {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            sheet_open: false,
            show_completed: true,
            selected: 0,
            focused: false,
            scroll: 0,
            follow_selection: true,
            selected_truncated: false,
            last_window: (0, 0),
            input: ListInputState::default(),
            pending_g: false,
        }
    }
}

impl TodoModel {
    pub fn clear(&mut self) {
        self.items.clear();
        self.sheet_open = false;
        self.selected = 0;
        self.focused = false;
        self.selected_truncated = false;
        self.scroll = 0;
        self.follow_selection = true;
        self.input = ListInputState::default();
        self.pending_g = false;
    }

    pub fn apply(&mut self, items: Vec<TodoItem>) {
        // Grok `update_todos`（todo_pane.rs:257-260）：只替换数据，不动任何
        // 可见性/焦点状态 —— 永不自动弹出，manual 状态跨更新存续
        // （会话级 clear 才复位）。
        //
        // N「选择锚定（无 id）」：宿主 TodoItem 没有身份、整表 last-write-wins
        // —— 选中行在整表替换后按 [`Self::with_selected_anchor`] 的同一规则
        // 重定位（不合成 stable id、不引入 hash key）。
        self.with_selected_anchor(|model| {
            model.selected_truncated = false;
            model.items = items;
            // 泳道 14：整表替换后命中下标失效 —— Grok 在写数据后由
            // `prepare_layout` 的 `filter_dirty` 重建（`state/mod.rs:498-501` 的
            // `set_matcher` + methods.rs 的 `rebuild_matches`），dsh 在写入点同帧
            // 重建（同 `toggle_completed`）。
            model.refresh_match();
        });
    }

    pub fn items(&self) -> &[TodoItem] {
        &self.items
    }

    /// retained vector capacity of the item list (the cache byte budget
    /// counts the allocation, not just the live length).
    pub fn items_capacity(&self) -> usize {
        self.items.capacity()
    }

    pub fn has_active_items(&self) -> bool {
        self.items.iter().any(|item| item.status != "completed")
    }

    /// Whether the explicit list sheet is open.
    pub fn is_open(&self) -> bool {
        self.sheet_open
    }

    /// Stage 4: the `ModalSheet` is open (both layouts render the same sheet).
    pub fn sheet_open(&self) -> bool {
        self.sheet_open
    }

    /// §6: only the focused panel owns keys.
    pub fn is_focused(&self) -> bool {
        self.focused && self.is_open()
    }

    pub fn open_and_focus(&mut self) {
        self.sheet_open = true;
        self.focused = true;
        self.selected_truncated = false;
        self.pending_g = false;
    }

    pub fn unfocus(&mut self) {
        self.focused = false;
        self.selected_truncated = false;
        self.pending_g = false;
    }

    /// Close the list sheet, keeping the latest data.
    pub fn close(&mut self) {
        self.sheet_open = false;
        self.focused = false;
        self.selected_truncated = false;
        self.pending_g = false;
    }

    pub fn toggle_completed(&mut self) {
        // show_done 过滤集变化 → Grok `rebuild_entries`（todo_pane.rs:334-339
        // 的 `h` 臂）+ 下次 `prepare_layout` 的重建同义：命中下标建在该集上，
        // 必须同帧重建（否则 `n`/`N`/Filter 会读到过期下标）。选中行按身份跨
        // 过滤存续（Grok 按 stable id 解析选中；本面无身份，用
        // [`Self::with_selected_anchor`] 的 (content, k)）。
        self.with_selected_anchor(|model| {
            model.show_completed = !model.show_completed;
            model.refresh_match();
        });
    }

    pub fn move_selected(&mut self, delta: isize) {
        self.selected = step_selection(self.selected, delta, self.visible_items().len(), |_| true);
    }

    /// 浏览态 `gg`：跳当前可见列表首项 —— 按当前过滤后的可见行集合（与 `h`
    /// 的过滤、`f` 的命中集一致，同 `G` 的末行口径）。空集零动作。
    fn jump_first(&mut self) {
        let len = self.visible_items().len();
        if len == 0 {
            return;
        }
        self.selected = edge_selection(self.selected, ListEdge::First, len, |_| true);
    }

    /// 浏览态 `G`：聚焦态跳到末行 —— 按当前过滤后的可见行集合（与 `h` 的
    /// 过滤一致）。
    fn jump_last(&mut self) {
        let len = self.visible_items().len();
        if len == 0 {
            return;
        }
        self.selected = edge_selection(self.selected, ListEdge::Last, len, |_| true);
    }

    pub(crate) fn scroll_sheet(&mut self, delta: isize) {
        let len = self.visible_items().len();
        self.scroll = self
            .scroll
            .saturating_add_signed(delta)
            .min(len.saturating_sub(self.last_window.1.max(1)));
        self.follow_selection = false;
    }

    pub(crate) fn sheet_window(&self) -> (usize, usize) {
        self.last_window
    }

    pub(crate) fn select_visible_row(&mut self, offset: usize) {
        let (start, shown) = self.last_window;
        if offset < shown && start + offset < self.visible_items().len() {
            self.selected = start + offset;
            self.focused = true;
            self.follow_selection = true;
        }
    }

    pub fn handle_key(&mut self, key: &KeyEvent) -> Option<TuiAction> {
        if !self.is_focused() {
            return None;
        }
        let action = ListSheetController::handle_key(key, false);
        if !self.follow_selection
            && matches!(
                action,
                ListSheetAction::Confirm | ListSheetAction::Text('y')
            )
            && key.modifiers.is_empty()
        {
            let (start, shown) = self.last_window;
            if !(start..start + shown).contains(&self.selected) {
                self.follow_selection = true;
                return None;
            }
        }
        self.follow_selection = true;
        // 浏览态 `gg` 的第一击只跨越**相邻**的两次按键：这里先摘走待续标志，
        // 除下面的 `g` 臂外任何键都走原路径（单 `g` 因此不再吞键，也没有跳转
        // 义），输入条开合/失焦/关闭/重开则由各自方法就地清除。
        let pending_g = std::mem::take(&mut self.pending_g);
        // 输入条开着时键盘整个归它 —— Grok
        // `handle_key_event` 的首分支（`methods.rs:1424`「Input bar active:
        // intercept Enter/Esc, route typing to textarea」；Search/Filter 臂
        // `:1500-1540` 末尾无条件 `return true`）。锚点一律取在键生效**前**：
        // 可见集马上要重组（Esc/采纳也可能放开 Filter，
        // 见 `ListInputEdit`）。
        if self.input.bar_open() {
            let anchor = self.anchor_of_selected();
            let fallback = self.selected;
            match self.input.handle_input_key(key) {
                ListInputEdit::BufferChanged => self.after_input_change(anchor, fallback),
                ListInputEdit::Accepted | ListInputEdit::Cancelled => {
                    self.settle_selection(anchor, fallback);
                }
                ListInputEdit::Consumed => {}
            }
            return None;
        }
        match (action, key.modifiers) {
            // Tab 返回 composer（面板保持可见）；Esc 阶梯：已接受匹配器先清除
            // （Grok 普通模式 `methods.rs:1636-1646`：matcher.is_some() →
            // set_matcher(None)），无匹配器才收起面板（Grok 交回调用方隐藏）。
            (ListSheetAction::SwitchTab(1), modifiers) if modifiers.is_empty() => self.unfocus(),
            (ListSheetAction::Back, modifiers) if modifiers.is_empty() => {
                if !self.clear_matcher() {
                    self.close();
                }
            }
            (ListSheetAction::Move(delta), modifiers) if modifiers.is_empty() => {
                self.move_selected(delta);
            }
            (ListSheetAction::Page(direction), modifiers) if modifiers.is_empty() => {
                self.move_selected(direction * self.last_window.1.max(1) as isize);
            }
            (ListSheetAction::Text('h'), modifiers) if modifiers.is_empty() => {
                self.toggle_completed()
            }
            // 浏览态 `gg` 跳首项（单 `g` 的「跳下一个进行中」
            // 撤下）。第一击只记待续；第二击才动作，因此单 `g` 不改变选择。
            (ListSheetAction::Text('g'), modifiers) if modifiers.is_empty() => {
                if pending_g {
                    self.jump_first();
                } else {
                    self.pending_g = true;
                }
            }
            // crossterm 的 legacy 解析路径恒给大写字符伴 `SHIFT`（fullscreen/
            // input.rs 的 `G` 同款判据），裸 `Char('G')` 在真机不匹配。
            (ListSheetAction::Text('G'), modifiers)
                if modifiers.is_empty() || modifiers == KeyModifiers::SHIFT =>
            {
                self.jump_last()
            }
            // 泳道 14 四键（Grok ListPane 普通模式键序，`methods.rs:1540-1575`
            // 的 `/` → `f` → `n`/`N`，与 `:1632-1638` 的 `y`）
            // `/` 开搜索条、`f` 开过滤条（Grok 同位：都排在 `n`/`N` 之前）。
            (ListSheetAction::Text('/'), modifiers) if modifiers.is_empty() => {
                self.open_input(ListInputMode::Search)
            }
            (ListSheetAction::Text('f'), modifiers) if modifiers.is_empty() => {
                self.open_input(ListInputMode::Filter)
            }
            // `n`/`N` 只在已有匹配器时拦截（Grok `matcher.is_some()` 门，
            // `methods.rs:1560`）——无匹配器时不产生动作（Todo 面本就吞字符）。
            (ListSheetAction::Text('n'), modifiers)
                if modifiers.is_empty() && self.matcher().is_some() =>
            {
                self.jump_match(true)
            }
            (ListSheetAction::Text('N'), modifiers)
                if (modifiers.is_empty() || modifiers == KeyModifiers::SHIFT)
                    && self.matcher().is_some() =>
            {
                self.jump_match(false)
            }
            // `y` 复制当前选中项 —— 走仓库既有复制通道（`TuiAction::copy_scoped`
            // → TS `lifecycle.ts:500` 落系统剪贴板/临时文件 → 回推 `copy_result`
            // → Rust「已复制 · <范围>」），不新造通道。Grok `methods.rs:1632-1638`
            // 的 `copy_enabled && key!('y')` 臂：空选择/空文本零动作（Grok
            // `copy_selected` 返回 false 时同样静默，只在成功时给 toast）。
            (ListSheetAction::Text('y'), modifiers) if modifiers.is_empty() => {
                return self.copy_selected_action();
            }
            (ListSheetAction::Confirm, modifiers) if modifiers.is_empty() => {
                return self
                    .selected_text()
                    .map(|body| TuiAction::todo_view_open("Todo", body));
            }
            _ => {}
        }
        None
    }

    /// 泳道 14：`y` 的复制 action 折取（Grok `copy_selected` 的单选支路，
    /// `methods.rs:393-405`；Todo 面无 visual/范围态）。
    fn copy_selected_action(&mut self) -> Option<TuiAction> {
        let text = self.selected_text()?.to_string();
        if text.is_empty() {
            return None;
        }
        Some(TuiAction::copy_scoped(
            text,
            tr(k::TODO_COPY_SCOPE).to_string(),
        ))
    }

    /// Grok `open_input`（`methods.rs:1745-1760`）：同模式重入保留缓冲与已接受
    /// 查询（`reopen_same`），换模式起新词并清匹配器。Grok 的
    /// `clear_visual_if_active`/`exit_follow` 在 dsh 的 Todo 面无对应态
    /// （todo_pane 关掉 visual/follow，`todo_pane.rs:205-214`）。
    fn open_input(&mut self, mode: ListInputMode) {
        // Grok `todo_pane.rs:338-344`：show_done 过滤集为空时不进 ListPaneState
        // （`/`、`f` 开不出条）。
        let texts = self.match_texts();
        self.input.open(mode, &texts);
    }

    /// 物理行（`show_done` 过滤集）的可搜索文本 —— 匹配器建在这一层
    /// （Grok `todo_pane.rs:345` 把 `entries` 交给 ListPaneState）。
    fn match_texts(&self) -> Vec<String> {
        self.show_done_items()
            .iter()
            .map(|item| item.content.clone())
            .collect()
    }

    /// 同帧重建命中集（Grok `rebuild_matches`：数据源是 `show_done` 过滤集）。
    fn refresh_match(&mut self) {
        let texts = self.match_texts();
        self.input.refresh(&texts);
    }

    /// Grok `apply_input_buffer`（`methods.rs:1970-2014`）：查询每次变化即时重
    /// 建匹配器；Filter 态可见集重组 → 按锚定重定位，Search 态只在选中行不是
    /// 命中时跳到最近命中（`already_matches` 守卫，避免每敲一键就挪视口）。
    /// `anchor`/`fallback` 由调用方在键生效**前**取（见 `handle_key`）。
    fn after_input_change(&mut self, anchor: Option<(String, usize)>, fallback: usize) {
        let mode = self.input.input_mode();
        self.refresh_match();
        match mode {
            Some(ListInputMode::Filter) => {
                // 选中行按 (content, k) 在**新**命中集里重定位（N 锚定，无
                // id）；找不到回落 `fallback` 的同索引 clamp。
                self.settle_selection(anchor, fallback);
            }
            // Search 态可见序 == show_done 序（全行可见）。
            _ => self.jump_to_nearest_match(),
        }
    }

    /// 清掉已接受的匹配器；返回是否真的清了（Esc 阶梯的判据）。清匹配器会把
    /// Filter 的可见集放回全集，选中行因此必须按身份重定位（此前复用可见
    /// 索引，过滤态的第 0 行「乙」在放开的全集里变成「甲」）。
    fn clear_matcher(&mut self) -> bool {
        if self.input.matcher().is_none() {
            return false;
        }
        self.with_selected_anchor(|model| model.input.clear_matcher());
        true
    }

    /// 可见集变化前后的统一落点（N「选择锚定（无 id）」的唯一实现）：先按
    /// `(content, k)` 记下当前选中行，执行 `change`（整表替换、`h`、匹配器清除
    /// 等会改变可见集的动作），再在**新**可见集里按同一身份重定位。选中项已不
    /// 在可见集（被删/被隐藏/被改写）时回落 `fallback` 的同索引 clamp —— 接管
    /// 同位置的行，而不是跳回列表头。
    fn with_selected_anchor<R>(&mut self, change: impl FnOnce(&mut Self) -> R) -> R {
        let anchor = self.anchor_of_selected();
        let fallback = self.selected;
        let out = change(self);
        self.settle_selection(anchor, fallback);
        out
    }

    /// 按锚定落点并收紧滚动锚（窗口始终包含选中行，见 `dock_lines`）。
    fn settle_selection(&mut self, anchor: Option<(String, usize)>, fallback: usize) {
        self.relocate_selected(anchor, fallback);
        let len = self.visible_items().len();
        self.scroll = self.scroll.min(len.saturating_sub(1));
    }

    /// `n`/`N`：在命中项之间跳（严格后/前，到尾/头回绕）—— Grok `next_match`/
    /// `prev_match`（`methods.rs:515-540`）配上 `next_index_after`/
    /// `prev_index_before` 的包绕语义（`state/mod.rs:104-116`；Grok 自测
    /// `state_tests.rs:1156-1205` 钉 [0,2,4] 上 0→2→4→0 与 4→2→0→4）。
    fn jump_match(&mut self, forward: bool) {
        if let Some(visible) = self.input.jump(forward, self.selected) {
            self.selected = visible;
        }
    }

    /// Grok `apply_input_buffer` 的搜索态增量跳（`methods.rs:1989-2012`）：选中
    /// 行已是命中就不动；否则跳到最近的后继命中，到尾回绕到首个。
    fn jump_to_nearest_match(&mut self) {
        if let Some(target) = self.input.nearest_match(self.selected) {
            self.selected = target;
        }
    }

    /// N 锚定：选中项的 (内容, 同名次秩) 快照（与 `apply` 同一判据）。
    fn anchor_of_selected(&self) -> Option<(String, usize)> {
        let visible = self.visible_items();
        let content = visible.get(self.selected)?.content.clone();
        let rank = visible
            .iter()
            .take(self.selected)
            .filter(|item| item.content == content)
            .count();
        Some((content, rank))
    }

    /// N 锚定重定位：按 (content, k) 在**当前**可见集里找回选中项（同名第 k
    /// 笔接管、不足接管末笔），找不到回落 `fallback` 的同索引 clamp。
    fn relocate_selected(&mut self, anchor: Option<(String, usize)>, fallback: usize) {
        let relocated = {
            let visible = self.visible_items();
            anchor.and_then(|(content, rank)| {
                let matches: Vec<usize> = visible
                    .iter()
                    .enumerate()
                    .filter(|(_, item)| item.content == content)
                    .map(|(index, _)| index)
                    .collect();
                matches.get(rank).or_else(|| matches.last()).copied()
            })
        };
        let len = self.visible_items().len();
        self.selected = relocated.unwrap_or_else(|| fallback.min(len.saturating_sub(1)));
    }

    /// 输入条开着时的当前模式（提示段判据）。
    pub fn input_mode(&self) -> Option<ListInputMode> {
        self.input.input_mode()
    }

    /// 输入条编辑缓冲（Grok `input_textarea.text()`）。
    pub fn query(&self) -> &str {
        self.input.query()
    }

    /// 已接受/活动匹配器（`n`/`N` 可跳性、状态行文案的判据）。
    pub fn matcher(&self) -> Option<&ListMatcher> {
        self.input.matcher()
    }

    /// 命中高亮是否在场（Grok `show_highlights`；Filter 采纳后关闭）。
    pub fn show_highlights(&self) -> bool {
        self.input.show_highlights()
    }

    pub fn selected_text(&self) -> Option<&str> {
        self.visible_items()
            .get(self.selected)
            .map(|item| item.content.as_str())
    }

    pub(crate) fn input_position(&self) -> impl PartialEq + use<> {
        (
            self.sheet_open,
            self.focused,
            self.selected,
            self.scroll,
            self.follow_selection,
            self.show_completed,
            self.input_mode(),
            self.query().to_owned(),
        )
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    /// `h`（show_done）过滤后的行集 —— Grok `TodoPane::entries`
    /// （`todo_pane.rs:316-327`）：**匹配器不落在这一层**（matcher 建在它之上，
    /// 见 `visible_items`）。`/`、`f` 的「无行可开条」门与标题行的「+N 已隐
    /// 藏」都读这一层，与 `f` 的查询过滤不混（`h` ≠ `f`）。
    pub fn show_done_items(&self) -> Vec<&TodoItem> {
        // （Grok todo_pane.rs:328-338）：`show_done` 过滤 completed 与
        // cancelled 两态（未知状态兜底为待显示）。
        self.items
            .iter()
            .filter(|item| {
                self.show_completed || !matches!(item.status.as_str(), "completed" | "cancelled")
            })
            .collect()
    }

    /// 实际可渲染/可选择的可见行集 = `show_done_items()` ∩ 匹配器（Filter 态
    /// 只留命中项；Search 态全留）——Grok `ListPaneState` 的 `vis_map`
    /// （`state/mod.rs` 的 `filtered_count`/`to_physical` 对偶）；映射本体在
    /// [`ListInputState::visible_indices`]。
    pub fn visible_items(&self) -> Vec<&TodoItem> {
        let base = self.show_done_items();
        self.input
            .visible_indices(base.len())
            .into_iter()
            .filter_map(|index| base.get(index).copied())
            .collect()
    }
}

pub fn parse_todo(payload: &JsonValue) -> Option<Vec<TodoItem>> {
    serde_json::from_value(payload.get("todos")?.clone()).ok()
}
