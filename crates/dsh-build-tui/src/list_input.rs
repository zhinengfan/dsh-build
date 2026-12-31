//! 选择面板共用的单行查询编辑与基础列表输入状态。
//!
//! 职责刻意收窄（change `tui-interaction-unification` 阶段①）：
//!
//! - [`QueryEditor`]：一行用户查询 + 字素光标。登录、模型与设置面板都通过它
//!   提供同一套单行编辑 —— 中间插入、退格（删光标前）、Delete（删光标后）、
//!   左右/首尾移动，以及剔除控制字符（含换行）的安全粘贴。渲染、匹配语法、
//!   行身份与文案归各面板自己，本模块只拥有文本与光标这一份状态。
//! - [`ListCursor`]：过滤列表的选中行下标，加上浏览态的 `gg`/`G` 待确认
//!   状态。上下移动在两端**停住**（不环回）；`gg` 跳首、`G` 跳尾；查询变化
//!   后按真实行身份恢复选中（[`keep_identity`]），行已不可见才回到首项。
//! - [`ListViewport`]：可见窗口与选中拆开 —— 滚轮只移动窗口、不动选中；
//!   选中被滚出屏幕时第一次 Enter 只把它显露回来（[`ListViewport::reveal`]）。
//! - [`ClickTracker`]：同一落点在双击窗口内的第二次单击才是执行，单击只选中。
//!
//! 面板仍负责按键语义（例如登录用 `/`·`i` 显式进入查询、模型直接打字即
//! 筛），这里只提供它们共用的状态迁移，不引入第二套面板/渲染框架。

use std::ops::Range;
use std::time::{Duration, Instant};

use unicode_width::UnicodeWidthStr;
use xai_ratatui_textarea::{EditBuffer, EditCommand, EditOutcome, WordStyle};

/// 查询行的输入光标字形（resume 搜索行同款实心方块）。
pub const QUERY_CURSOR: &str = "▌";

/// 双击窗口（与 resume/rewind 选择器的既有手感一致：500 ms）。
pub const DOUBLE_CLICK_WINDOW: Duration = Duration::from_millis(500);

/// 同一落点的双击判定（单击只选中、双击才执行）。
///
/// `Id` 是面板自己的命中 id（行下标、目标 id…）：只有**同一落点**的第二次
/// 单击才算双击；点到别处会重新起算，因此不会把两次无关点击连成一次执行。
/// 双击后状态清空，连续三击不会连发两次执行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClickTracker<Id> {
    last: Option<(Id, Instant)>,
}

impl<Id> Default for ClickTracker<Id> {
    fn default() -> Self {
        Self::new()
    }
}

impl<Id> ClickTracker<Id> {
    pub const fn new() -> Self {
        Self { last: None }
    }

    /// 记录一次单击；返回 `true` = 与上一次同一落点且落在双击窗口内。
    pub fn click(&mut self, id: Id) -> bool
    where
        Id: PartialEq,
    {
        let double = self
            .last
            .as_ref()
            .is_some_and(|(last, at)| *last == id && at.elapsed() <= DOUBLE_CLICK_WINDOW);
        self.last = if double {
            None
        } else {
            Some((id, Instant::now()))
        };
        double
    }

    /// 忘掉上一次单击（点到不可执行处、面板状态切换时调用）。
    pub fn clear(&mut self) {
        self.last = None;
    }
}

/// 过滤列表的可见窗口，与选中（[`ListCursor`]）刻意分开。
///
/// `anchor` 是窗口首个条目下标，`following` 表示窗口跟随选中（新选中/跳首尾/
/// 过滤重排后回到跟随）；`rows` 是上一帧实际画出的窗口（条目空间），供
/// 「选中是否在屏上」判断。滚轮把窗口和选中拆开后，选中可以停在屏幕外 ——
/// 第一次 Enter 只把窗口滚回来（[`Self::reveal`]），再次 Enter 才执行。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ListViewport {
    anchor: usize,
    following: bool,
    rows: Option<(usize, usize)>,
}

impl Default for ListViewport {
    fn default() -> Self {
        Self::new()
    }
}

impl ListViewport {
    pub const fn new() -> Self {
        Self {
            anchor: 0,
            following: true,
            rows: None,
        }
    }

    /// 窗口首条目下标。
    pub fn anchor(&self) -> usize {
        self.anchor
    }

    /// 窗口是否跟随选中。
    pub fn following(&self) -> bool {
        self.following
    }

    /// 上一帧画出的窗口（条目空间；尚未渲染过 → None）。
    pub fn rows(&self) -> Option<(usize, usize)> {
        self.rows
    }

    /// 滚轮：只移动窗口锚点（夹取，不环回）、不动选中、停止跟随。
    pub fn wheel(&mut self, delta: isize, len: usize) {
        if len == 0 || delta == 0 {
            return;
        }
        self.anchor = (self.anchor as isize + delta).clamp(0, len as isize - 1) as usize;
        self.following = false;
    }

    /// 选中是否在屏幕上（跟随中恒真 —— 下一次渲染会以最小滚动补齐）。
    pub fn selection_visible(&self, cursor: usize) -> bool {
        self.following
            || self
                .rows
                .is_some_and(|(start, end)| cursor >= start && cursor < end)
    }

    /// 显露选中：窗口重新跟随（滚轮拆开后第一次 Enter/双击的落点）。
    pub fn reveal(&mut self) {
        self.following = true;
    }

    /// 窗口锚点的可变借出：渲染层用既有的窗口结算规则
    /// （`render::frame::settle_picker_window`）更新它，规则只此一份。
    pub(crate) fn anchor_mut(&mut self) -> &mut usize {
        &mut self.anchor
    }

    /// 任何显式选中移动/跳首尾/过滤重排之后恢复跟随。
    pub fn follow(&mut self) {
        self.following = true;
    }

    /// 渲染后记录这一帧实际画出的条目窗口。
    pub fn track(&mut self, rows: Range<usize>) {
        self.rows = Some((rows.start, rows.end));
    }

    /// 窗口暂时失效（面板关闭、列表无可用窗口）。
    pub fn forget_rows(&mut self) {
        self.rows = None;
    }

    /// 纯阅读窗口（详情视图）：不跟随任何选中，位置只由滚轮/翻页移动。
    /// 与 `reveal/follow` 相反，`selection_visible` 对这类窗口无意义。
    pub fn unfollow(&mut self) {
        self.following = false;
    }

    /// 直接定位窗口首条目（详情视图的 Home/End）；夹取到末条，不跟随选中。
    pub fn scroll_to(&mut self, anchor: usize, len: usize) {
        if len == 0 {
            return;
        }
        self.anchor = anchor.min(len - 1);
        self.following = false;
    }

    /// 上一帧窗口的物理高度（翻页步长；尚未渲染过 → None）。
    pub fn page_height(&self) -> Option<usize> {
        self.rows.map(|(start, end)| end.saturating_sub(start))
    }
}

/// Single-line editor for picker filters and short answers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QueryEditor(EditBuffer);

impl QueryEditor {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_text(text: impl Into<String>) -> Self {
        Self(EditBuffer::from_text(text))
    }

    pub fn text(&self) -> &str {
        self.0.text()
    }

    pub fn is_empty(&self) -> bool {
        self.text().is_empty()
    }

    pub fn cursor(&self) -> usize {
        self.split_at_cursor().0.chars().count()
    }

    pub fn set_text(&mut self, text: impl Into<String>) {
        *self = Self::from_text(text);
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn insert_char(&mut self, ch: char) -> bool {
        !ch.is_control() && self.edit(EditCommand::Insert(ch))
    }

    pub fn insert_paste(&mut self, text: &str) -> bool {
        let text: String = text.chars().filter(|ch| !ch.is_control()).collect();
        matches!(
            self.0.insert_str(&text),
            EditOutcome::TextOnly(_) | EditOutcome::TextAndCursor(_)
        )
    }

    pub fn backspace(&mut self) -> bool {
        self.edit(EditCommand::DeleteGraphemeBackward)
    }

    pub fn delete(&mut self) -> bool {
        self.edit(EditCommand::DeleteGraphemeForward)
    }

    pub fn delete_word(&mut self) -> bool {
        self.edit(EditCommand::DeleteWordBackward(
            WordStyle::WhitespaceDelimited,
        ))
    }

    pub fn move_left(&mut self) {
        self.edit(EditCommand::MoveGraphemeLeft);
    }

    pub fn move_right(&mut self) {
        self.edit(EditCommand::MoveGraphemeRight);
    }

    pub fn home(&mut self) {
        let _ = self.0.set_cursor_byte(0);
    }

    pub fn end(&mut self) {
        let _ = self.0.set_cursor_byte(self.text().len());
    }

    pub fn display(&self) -> String {
        let (before, after) = self.split_at_cursor();
        format!("{before}{QUERY_CURSOR}{after}")
    }

    pub fn split_at_cursor(&self) -> (&str, &str) {
        self.text().split_at(self.0.cursor_byte())
    }

    pub(crate) fn viewport(&self, width: usize) -> (&str, &str) {
        let range = self.0.single_line_viewport(width).visible_byte_range;
        let cursor = self.0.cursor_byte();
        (
            &self.text()[range.start..cursor],
            &self.text()[cursor..range.end],
        )
    }

    pub(crate) fn fitted_display(&self, width: usize) -> String {
        if width == 0 {
            return String::new();
        }
        let (before, after) = self.viewport(width.saturating_sub(QUERY_CURSOR.width()));
        format!("{before}{QUERY_CURSOR}{after}")
    }

    fn edit(&mut self, command: EditCommand) -> bool {
        matches!(
            self.0.apply(command),
            EditOutcome::TextOnly(_) | EditOutcome::TextAndCursor(_)
        )
    }
}

/// `gg`/`G` 的目标端。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListEdge {
    First,
    Last,
}

/// 在 `0..len` 的行集合里移动 `delta` 步：**到两端停住**（绝不环回），
/// 每步跳过 `selectable` 返回 `false` 的不可选行。`index` 越界时先夹到末
/// 项；空列表或全不可选时原样返回（夹取后的）`index`。
///
/// `delta` 的每个单位最多跨一个可选行，因此 `move_by(9, 5)` 仍停在末项。
/// 这是所有普通 ↑/↓ 列表（picker、菜单、队列、Tasks）唯一的移动规则：
/// 面板只提供“哪些行可选”，行身份、过滤、视口与渲染仍归各自面板。
pub fn step_selection(
    index: usize,
    delta: isize,
    len: usize,
    selectable: impl Fn(usize) -> bool,
) -> usize {
    if len == 0 {
        return 0;
    }
    let last = len - 1;
    let mut pos = index.min(last);
    if delta == 0 {
        return pos;
    }
    let direction = delta.signum();
    // 每步最多前进一个可选行；从任意位置走到另一端最多 `len` 步，因此把
    // 公开 API 的大 `delta`（含 `isize::MAX`）封顶为 `len`，不会近似死循环。
    for _ in 0..delta.unsigned_abs().min(len) {
        let mut candidate = pos as isize + direction;
        loop {
            // 到端就停住：不绕回另一端。
            if candidate < 0 || candidate > last as isize {
                return pos;
            }
            let next = candidate as usize;
            if selectable(next) {
                pos = next;
                break;
            }
            candidate += direction;
        }
    }
    pos
}

/// 跳到首/尾最近的**可选**行；空列表或全不可选时留在 `index`（夹取后）。
/// 与 [`step_selection`] 同一条“可选行”规则，`gg`/`G` 也绝不绕过组头/
/// 不可选行。
pub fn edge_selection(
    index: usize,
    edge: ListEdge,
    len: usize,
    selectable: impl Fn(usize) -> bool,
) -> usize {
    if len == 0 {
        return 0;
    }
    let fallback = index.min(len - 1);
    match edge {
        ListEdge::First => (0..len).find(|&row| selectable(row)).unwrap_or(fallback),
        ListEdge::Last => (0..len)
            .rev()
            .find(|&row| selectable(row))
            .unwrap_or(fallback),
    }
}

/// 过滤列表的选中行状态：下标 + 浏览态 `g` 的待确认标记。
///
/// `pending_g` 只属于**浏览**（不抢查询文字）：登录只在列表态收 `g`，模型
/// 只在没有文本输入的 effort 子阶段收；查询输入态由 [`QueryEditor`] 持有
/// 字符，`g` 就是查询文本。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ListCursor {
    cursor: usize,
    pending_g: bool,
}

impl ListCursor {
    pub const fn new() -> Self {
        Self {
            cursor: 0,
            pending_g: false,
        }
    }

    /// 选中行下标（可见列表空间）。
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// `g` 是否已按下一次、正在等第二个 `g`。
    pub fn pending_g(&self) -> bool {
        self.pending_g
    }

    /// 放到指定下标（越界夹到末项；空列表回到 0）。清掉待确认 `g`。
    pub fn place(&mut self, index: usize, len: usize) {
        self.cursor = index.min(len.saturating_sub(1));
        self.pending_g = false;
    }

    /// 上下移动 `delta` 行，**到两端停住**（不环回）。清掉待确认 `g`。
    pub fn move_by(&mut self, delta: isize, len: usize) {
        self.step_filtered(delta, len, |_| true);
    }

    /// 上下移动 `delta` 行：到两端停住、跳过不可选行；返回是否真的移动。
    /// 清掉待确认 `g`。
    pub fn step_filtered(
        &mut self,
        delta: isize,
        len: usize,
        selectable: impl Fn(usize) -> bool,
    ) -> bool {
        self.pending_g = false;
        let next = step_selection(self.cursor, delta, len, selectable);
        let moved = next != self.cursor;
        self.cursor = next;
        moved
    }

    /// 跳到首/尾（到端停住）。清掉待确认 `g`。
    pub fn jump_to(&mut self, edge: ListEdge, len: usize) {
        self.jump_filtered(edge, len, |_| true);
    }

    /// 跳到首/尾最近的**可选**行；返回是否真的移动。清掉待确认 `g`。
    pub fn jump_filtered(
        &mut self,
        edge: ListEdge,
        len: usize,
        selectable: impl Fn(usize) -> bool,
    ) -> bool {
        self.pending_g = false;
        let next = edge_selection(self.cursor, edge, len, selectable);
        let moved = next != self.cursor;
        self.cursor = next;
        moved
    }

    /// 处理一次浏览态 `g`：第一次只武装，第二次跳首并返回 `true`。
    pub fn press_g(&mut self, len: usize) -> bool {
        if self.pending_g {
            self.jump_to(ListEdge::First, len);
            true
        } else {
            self.pending_g = true;
            false
        }
    }

    /// 其他键到达时取消待确认 `g`（不会向后泄漏手势）。
    pub fn cancel_pending(&mut self) {
        self.pending_g = false;
    }
}

/// 键位提示的宽度优先回退：依次尝试候选（从最完整到最精炼），返回第一个
/// 显示宽度不超过 `width` 的；都放不下时返回最后一个（调用方保证它只含真实
/// 可用的核心键）。`width == None`（无宽上下文的测试/宽布局）取最完整候选。
///
/// 这样提示**不承诺**极小窗显示全部操作：尾部空间先给真实键位，而不是让
/// 一行提示折成多行后按物理行被截掉前半段（用户会只看到尾部的 `Cmd+,`）。
pub fn fit_hint_line(candidates: &[String], width: Option<usize>) -> String {
    let Some(width) = width else {
        return candidates.first().cloned().unwrap_or_default();
    };
    candidates
        .iter()
        .find(|candidate| UnicodeWidthStr::width(candidate.as_str()) <= width)
        .or_else(|| candidates.last())
        .cloned()
        .unwrap_or_default()
}

/// 过滤或后台补充后按**真实行身份**恢复选中：原行仍可见则返回它现在的
/// 下标，否则回到首项。调用方传入可见行身份序列与改动前选中的身份。
pub fn keep_identity<Id: PartialEq>(visible: &[Id], previous: Option<&Id>) -> usize {
    previous
        .and_then(|id| visible.iter().position(|candidate| candidate == id))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editor_edits_middle_characters_and_unicode_without_splitting() {
        let mut query = QueryEditor::from_text("a猫c");
        query.home();
        query.move_right();
        assert!(query.insert_char('b'));
        assert_eq!(query.text(), "ab猫c");
        assert_eq!(query.cursor(), 2);
        assert!(query.backspace(), "delete the char before the cursor");
        assert_eq!(query.text(), "a猫c");
        assert!(query.delete(), "delete the char at the cursor");
        assert_eq!(query.text(), "ac");
        assert_eq!(query.cursor(), 1);
        // 光标在中间时渲染把字形放在真实位置。
        assert_eq!(query.display(), "a▌c");
        query.end();
        assert_eq!(query.display(), "ac▌");
        // 文末/行首停住，不越界。
        query.move_right();
        query.move_right();
        assert_eq!(query.cursor(), 2);
        query.home();
        query.move_left();
        assert_eq!(query.cursor(), 0);
    }

    #[test]
    fn editor_paste_drops_control_characters_and_stays_on_one_line() {
        let mut query = QueryEditor::new();
        assert!(query.insert_paste("ac\nme\t1\r\n"));
        assert_eq!(query.text(), "acme1");
        assert_eq!(query.cursor(), 5);
        assert!(!query.insert_paste("\n\r\t"), "controls only = no change");
        // 粘贴落在光标处，而不是永远追加。
        query.home();
        query.insert_paste("X");
        assert_eq!(query.text(), "Xacme1");
        assert_eq!(query.display(), "X▌acme1");
    }

    #[test]
    fn list_cursor_stops_at_both_ends_and_gg_g_jump_to_edges() {
        let mut cursor = ListCursor::new();
        cursor.move_by(-1, 5);
        assert_eq!(cursor.cursor(), 0, "up at the top stays put");
        cursor.move_by(9, 5);
        assert_eq!(cursor.cursor(), 4, "down stops at the last row");
        assert!(!cursor.press_g(5), "first g only arms");
        assert!(cursor.pending_g());
        assert!(cursor.press_g(5), "second g jumps to the first row");
        assert_eq!(cursor.cursor(), 0);
        assert!(!cursor.pending_g());
        cursor.jump_to(ListEdge::Last, 5);
        assert_eq!(cursor.cursor(), 4);
        // 其他按键取消防御：g 之后按上下是移动，而不是跳首。
        cursor.jump_to(ListEdge::First, 5);
        assert!(!cursor.press_g(5));
        cursor.move_by(1, 5);
        assert_eq!(cursor.cursor(), 1);
        assert!(!cursor.pending_g(), "movement clears the armed g");
    }

    #[test]
    fn identity_keeps_the_same_row_and_falls_back_to_the_first() {
        let visible = ["a", "b", "c"];
        assert_eq!(keep_identity(&visible, Some(&"b")), 1);
        assert_eq!(keep_identity(&visible, Some(&"zzz")), 0);
        assert_eq!(keep_identity(&visible, None), 0);
    }

    #[test]
    fn filtered_steps_stop_at_ends_and_skip_unselectable_rows() {
        // rows: 0 selectable, 1 header, 2 header, 3 selectable, 4 selectable.
        let selectable = |row: usize| matches!(row, 0 | 3 | 4);
        let mut cursor = ListCursor::new();
        assert!(cursor.step_filtered(1, 5, selectable));
        assert_eq!(cursor.cursor(), 3, "down skips the group headers");
        assert!(cursor.step_filtered(1, 5, selectable));
        assert_eq!(cursor.cursor(), 4);
        assert!(
            !cursor.step_filtered(1, 5, selectable),
            "down at the last selectable row stays put"
        );
        assert_eq!(cursor.cursor(), 4);
        assert!(cursor.step_filtered(-1, 5, selectable));
        assert_eq!(cursor.cursor(), 3, "up moves immediately after the edge");
        assert!(cursor.step_filtered(-1, 5, selectable));
        assert_eq!(cursor.cursor(), 0, "up skips the group headers");
        assert!(
            !cursor.step_filtered(-1, 5, selectable),
            "up at the first selectable row stays put"
        );
        // A cursor parked on an unselectable row (e.g. a displayed current
        // value) still moves to the nearest selectable row in that direction.
        cursor.place(2, 5);
        assert!(cursor.step_filtered(1, 5, selectable));
        assert_eq!(cursor.cursor(), 3);
        cursor.place(2, 5);
        assert!(cursor.step_filtered(-1, 5, selectable));
        assert_eq!(cursor.cursor(), 0);
    }

    #[test]
    fn filtered_steps_handle_empty_and_all_unselectable_lists() {
        let mut cursor = ListCursor::new();
        assert!(!cursor.step_filtered(1, 0, |_| true));
        assert_eq!(cursor.cursor(), 0, "empty list never moves");
        assert!(!cursor.step_filtered(-1, 5, |_| false));
        assert_eq!(cursor.cursor(), 0, "all unselectable stays in place");
        cursor.place(3, 5);
        assert!(!cursor.step_filtered(1, 5, |_| false));
        assert_eq!(cursor.cursor(), 3, "all unselectable keeps the parked row");
        // `gg`/`G` obey the same selectable rule and never wrap.
        assert!(cursor.jump_filtered(ListEdge::First, 5, |row| row == 2));
        assert_eq!(cursor.cursor(), 2);
        assert!(cursor.jump_filtered(ListEdge::Last, 5, |row| row == 1));
        assert_eq!(cursor.cursor(), 1);
        assert!(
            !cursor.jump_filtered(ListEdge::First, 5, |_| false),
            "all unselectable keeps the parked row"
        );
        assert_eq!(cursor.cursor(), 1);
        // An armed `g` is cleared by a filtered step too.
        cursor.press_g(5);
        cursor.step_filtered(1, 5, |_| true);
        assert!(!cursor.pending_g());
    }

    #[test]
    fn filtered_steps_bound_large_deltas_without_scanning_them_one_by_one() {
        // The loop is capped by `len`; `isize::MAX` must still terminate at the
        // last selectable row (not iterate once per unit).
        assert_eq!(step_selection(0, isize::MAX, 5, |_| true), 4);
        assert_eq!(step_selection(4, isize::MIN, 5, |_| true), 0);
        assert_eq!(
            step_selection(0, isize::MAX, 5, |row| row == 3),
            3,
            "large deltas skip unselectable rows and stop at the edge"
        );
        let mut cursor = ListCursor::new();
        assert!(cursor.step_filtered(isize::MAX, 5, |_| true));
        assert_eq!(cursor.cursor(), 4);
        assert!(cursor.step_filtered(isize::MIN, 5, |_| true));
        assert_eq!(cursor.cursor(), 0);
    }

    #[test]
    fn viewport_wheel_scrolls_without_moving_the_selection() {
        let mut viewport = ListViewport::new();
        assert!(viewport.following());
        viewport.wheel(2, 6);
        assert_eq!(viewport.anchor(), 2);
        assert!(!viewport.following(), "wheel stops the window following");
        viewport.wheel(-9, 6);
        assert_eq!(viewport.anchor(), 0, "clamps at the top");
        viewport.wheel(99, 6);
        assert_eq!(viewport.anchor(), 5, "clamps at the last entry");
        // 空列表/零位移不改任何状态。
        viewport.wheel(1, 0);
        assert_eq!(viewport.anchor(), 5);
        // 上一帧窗口之外的选中不算可见；跟随态恒可见。
        let mut viewport = ListViewport::new();
        viewport.track(3..6);
        viewport.wheel(3, 10);
        assert!(!viewport.selection_visible(0));
        assert!(viewport.selection_visible(3));
        viewport.reveal();
        assert!(viewport.selection_visible(0));
        viewport.forget_rows();
        assert_eq!(viewport.rows(), None);
    }

    #[test]
    fn click_tracker_requires_the_same_target_twice() {
        let mut clicks: ClickTracker<usize> = ClickTracker::new();
        assert!(!clicks.click(1), "first click only selects");
        assert!(clicks.click(1), "same target within the window executes");
        assert!(!clicks.click(1), "a third click starts a new pair");
        assert!(
            !clicks.click(2),
            "a different target is a fresh single click"
        );
        clicks.clear();
        assert!(!clicks.click(2));
    }

    #[test]
    fn hint_fitting_prefers_the_most_complete_variant_that_fits() {
        let candidates = vec![
            "↑/↓ 移动 · Space 切换 · Enter 展开 · / 过滤 · s 保存 · Esc 关闭".to_string(),
            "↑/↓ · Space · Enter · / · s · Esc · gg/G · v".to_string(),
            "↑↓ Space Enter / s Esc".to_string(),
        ];
        assert_eq!(fit_hint_line(&candidates, None), candidates[0]);
        assert_eq!(fit_hint_line(&candidates, Some(100)), candidates[0]);
        // 放不下的长版按宽度退到下一档，而不是折行后被物理行截断。
        assert_eq!(fit_hint_line(&candidates, Some(46)), candidates[1]);
        assert_eq!(fit_hint_line(&candidates, Some(30)), candidates[2]);
        // 连最简版都放不下：仍给最简真实键位（不承诺全部显示）。
        assert_eq!(fit_hint_line(&candidates, Some(1)), candidates[2]);
        assert!(fit_hint_line(&[], Some(10)).is_empty());
    }

    #[test]
    fn placement_clamps_and_clears_pending_state() {
        let mut cursor = ListCursor::new();
        cursor.place(9, 3);
        assert_eq!(cursor.cursor(), 2);
        cursor.place(1, 0);
        assert_eq!(cursor.cursor(), 0, "empty list never points past zero");
        cursor.press_g(3);
        cursor.place(1, 3);
        assert!(!cursor.pending_g());
    }
}
