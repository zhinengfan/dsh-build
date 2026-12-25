//! Frame budgets and composer, dock, and modal geometry.

use super::*;

pub(super) const COMPOSER_PROMPT_COLS: u16 = 2;
//
// 输入框 = 圆角边框 2 行 + 顶部留白（0/1 行）+ 编辑行 + 底部留白（0/1
// 行），左右各 2 列内边距（窄屏逐档收缩），编辑行前缀 `❯ ` 继续占用 2
// 列。留白在框内，不是额外信息行：鲸尾/运行状态仍只占上边框一行，顶部
// 留白让草稿与边框之间保持呼吸感。所有宽度/高度与收缩计算只在这一组函数
// 里，Fullscreen 与 Minimal 共用。

/// 输入框左右内边距（窄屏 2 → 1 → 0 列，避免文字区被挤成 0）。
pub(crate) fn composer_hpad(area_width: u16) -> u16 {
    let inner = area_width.saturating_sub(2);
    if inner >= 12 {
        2
    } else if inner >= 6 {
        1
    } else {
        0
    }
}

/// 单个编辑行的文本列数（无左右边框，仅扣左右内边距与 `❯ ` 前缀）。
pub(crate) fn composer_text_width(area_width: u16) -> u16 {
    area_width
        .saturating_sub(composer_hpad(area_width) * 2)
        .saturating_sub(COMPOSER_PROMPT_COLS)
        .max(1)
}

/// composer 整块高度上限 = 半屏（Grok
/// `agent_view/render.rs:1091` `let max_prompt_height = area.height / 2`）。
/// 边框 2 行 + 当前档呼吸留白先从半屏预算里扣除，剩下才是编辑行上限；
/// 矮到放不下 3 行下限时仍保底 1 行，实际帧再走既有收缩阶梯（floor 3）。
pub(crate) fn composer_edit_cap(area_height: u16) -> u16 {
    (area_height / 2).saturating_sub(2).max(1)
}

fn composer_edit_rows(textarea: &TextArea, text_width: u16, area_height: u16) -> u16 {
    textarea
        .desired_height(text_width.max(1))
        .clamp(1, composer_edit_cap(area_height))
}

/// The divider and status row bracket one or more edit rows, capped at half the screen.
/// At extreme short heights (<=7 rows, e.g. 44x7), drop the bottom status row.
pub(crate) fn composer_rows_bounded(textarea: &TextArea, area_width: u16, area_height: u16) -> u16 {
    let chrome = if area_width <= 48 && area_height <= 7 {
        1
    } else {
        2
    };
    composer_edit_rows(textarea, composer_text_width(area_width), area_height)
        .saturating_add(chrome)
}

/// One-row whale footprint fits when the composer has a border row and enough
/// horizontal room for the art + label. The image never needs a padding row.
pub(crate) fn composer_tail_fits(area_width: u16, block_height: u16) -> bool {
    area_width.saturating_sub(2) >= 12 && block_height >= 2
}

/// 上边框运行标签的连续列数（`None` = 连边框内区都放不下）。与
/// `render_composer_block` 共用同一几何，测试/布局判定不会各算一套。
/// `tail_cols == 0` 表示本帧没有鲸尾，标签从左侧边框后直接开始。
pub(crate) fn composer_run_line_width(
    area_width: u16,
    block_height: u16,
    tail_cols: u16,
) -> Option<u16> {
    let inner_width = area_width.saturating_sub(2);
    if inner_width < 3 || block_height < 2 {
        return None;
    }
    let label_x = 1u16.saturating_add(if tail_cols > 0 {
        tail_cols.saturating_add(1)
    } else {
        0
    });
    let label_w = area_width.saturating_sub(1).saturating_sub(label_x);
    (label_w >= 6).then(|| label_w - 1)
}

/// Minimal composer height. A visible approval/question card is the keyboard
/// owner and decision surface; it takes priority over a growing draft, so a
/// multiline composer collapses to border + one edit row while a card is
/// pending. `compute_live_height` calls the same helper (layout/budget parity).
pub(super) fn minimal_composer_rows(
    model: &TimelineModel,
    textarea: &TextArea,
    width: u16,
    height: u16,
) -> u16 {
    let rows = composer_rows_bounded(textarea, width, height);
    if model.blocking_card_visible() {
        rows.min(3)
    } else {
        rows
    }
}

/// Minimal agent-status row visibility. The composer border carries running
/// state only as a whale+text pair; when that pair cannot be drawn (no content,
/// overlay, too narrow, label unfit) the ordinary agent row stays. The red
/// resync warning always needs the row.
pub(super) fn minimal_agent_status_rows(
    model: &TimelineModel,
    base: Rect,
    composer_rows: u16,
) -> u16 {
    if model.resync_warning_visible() {
        return 1;
    }
    // The blocking card is the keyboard owner/decision surface; an idle agent
    // row is not worth a row of its body (the card's own hint names the keys).
    if model.blocking_card_visible() {
        return 0;
    }
    let composer = Rect::new(
        base.x,
        base.y + base.height.saturating_sub(composer_rows),
        base.width,
        composer_rows,
    );
    let overlay = composer_overlay_blocks_graphics(model, composer, base);
    u16::from(composer_pair_line_width(model, composer.width, composer.height, overlay).is_none())
}

/// Width reserved on the right side of the composer's top divider for fixed
/// `Plan` / `Team` mode badges (including leading/trailing space and 1 `─` gap).
pub(super) fn composer_top_mode_reserve(model: &TimelineModel, width: u16, height: u16) -> u16 {
    if height < 3 {
        return 0;
    }
    let plan_w = model
        .plan_status_label()
        .map(UnicodeWidthStr::width)
        .unwrap_or(0);
    let team_w = model
        .team_panel
        .as_ref()
        .and_then(|panel| panel.footer_label())
        .map(UnicodeWidthStr::width)
        .unwrap_or(0);
    let badges_w = match (plan_w, team_w) {
        (0, 0) => 0,
        (p, 0) => p,
        (0, t) => t,
        (p, t) => p + 3 + t,
    };
    if badges_w > 0 && usize::from(width) >= badges_w + 4 {
        (badges_w + 2) as u16
    } else {
        0
    }
}

/// The single visibility decision shared by the whale image, the character
/// fallback and the border status text. `Some(line_width)` means the label fits
/// and both parts may be drawn; `None` means both stay hidden. Keeping this in
/// one helper prevents the old failure where the image used the turn lifecycle
/// while the label used `status_config` + width fit.
pub(super) fn composer_pair_line_width(
    model: &TimelineModel,
    width: u16,
    height: u16,
    overlay_blocks: bool,
) -> Option<u16> {
    if !model.border_run_label_content_visible()
        || overlay_blocks
        || !composer_tail_fits(width, height)
    {
        return None;
    }
    let reserve = composer_top_mode_reserve(model, width, height);
    let line_w =
        composer_run_line_width(width, height, model.whale.cols())?.saturating_sub(reserve);
    model
        .border_run_label_fits(line_w as usize)
        .then_some(line_w)
}

/// Overlays painted after the composer would be covered by a kitty image (the
/// image layer sits above text). Suppress the whale+label pair when the overlay
/// actually intersects the composer's top border row; centered pickers that do
/// not reach it keep the pair. Transcript/modal surfaces still suppress
/// unconditionally.
pub(super) fn composer_overlay_blocks_graphics(
    model: &TimelineModel,
    block_area: Rect,
    base: Rect,
) -> bool {
    if model.modal_overlay_open() || model.transcript_open() {
        return true;
    }
    if model.screen_mode != ScreenMode::Fullscreen && model.queue_open() {
        let Some((layout, _)) =
            super::overlays::minimal_queue_layout(model, base, Some(block_area))
        else {
            return false;
        };
        let top_border = Rect::new(block_area.x, block_area.y, block_area.width, 1);
        return layout.panel.intersects(top_border);
    }
    false
}

/// Queue rows between the Fullscreen timeline and composer.
pub(crate) struct DockedPanes {
    pub(super) todo: Option<Line<'static>>,
    pub(super) queue: Vec<Line<'static>>,
}

impl DockedPanes {
    fn rows(&self) -> u16 {
        u16::from(self.todo.is_some()) + self.queue.len() as u16
    }
}

/// Grok `desired_height` 的高度上限：`min(MAX, floor(view * 0.15))`，至少
/// 1 行。Stage 4: only the standalone dock cap contract test consumes it now
/// (the Todo sheet sizes itself from the shared sheet geometry).
#[cfg(test)]
pub(crate) fn pane_dock_cap(view_height: u16, max_height: u16) -> usize {
    let fraction = (u32::from(view_height) * 15 / 100) as u16;
    max_height.min(fraction).max(1) as usize
}

pub(crate) fn work_surface_dock(model: &mut TimelineModel, width: u16, height: u16) -> DockedPanes {
    let inner_w = width.max(2).saturating_sub(2) as usize;
    let mut dock = DockedPanes {
        todo: model.todo_progress_line(width as usize),
        queue: Vec::new(),
    };
    if model.queue_open() && width >= 3 && height >= 4 {
        // 队列列表至少保留 10 行高度，超过 10 条再滚动，避免少量排队消息被过早折叠；
        // 极矮终端仍由下方的 shared shrink ladder 保护输入框。
        let cap = 10;
        dock.queue = model.queue_mut().dock_lines(cap, inner_w);
    }
    dock
}

/// Post-commit live viewport height: input rows + status row + live tail
/// (thinking + assistant + tools + approval), capped to the terminal height.
/// The settled frontier commits before this is measured, so the tail holds
/// only streaming content. The tail is CONTENT-ADAPTIVE (Grok minimal's
/// `tail_height`): the viewport grows with the streaming output and may fill
/// the whole screen — once the tail would overflow the screen, the grow path
/// scrolls the committed history into the native scrollback (fork-fixed
/// `scroll_up`), so the streaming window never shrinks.
pub(crate) fn compute_live_height(
    model: &mut TimelineModel,
    textarea: &TextArea,
    width: usize,
    term_height: u16,
) -> u16 {
    // 主界面切片: mirror of render_normal_frame's geometry through
    // the single `composer_text_width` seam. 半屏上限；
    // browse 冻结解除后两侧同为内容驱动高度。
    let composer_block_rows = minimal_composer_rows(model, textarea, width as u16, term_height);
    let mut tail_rows = 1usize; // placeholder row when nothing is live
    if let Some(rows) = model.plan_review_rows(width) {
        tail_rows = rows;
    } else if model
        .approvals
        .front()
        .is_some_and(|approval| approval.expanded)
    {
        // The expanded card is windowed to the live viewport; asking for the
        // full height keeps the largest usable reading area without wrapping
        // the complete argument payload just to measure it. The renderer
        // windows the card and the key handler scrolls its cached rows.
        tail_rows = term_height.max(1) as usize;
    } else {
        let tail = model.live_tail_with_width(width, textarea.text().trim().is_empty());
        if !tail.is_empty() {
            let lines: Vec<Line<'static>> = tail
                .iter()
                .flat_map(|(_, block)| block.iter().cloned())
                .collect();
            tail_rows = wrapped_rows(&lines, width).len();
        }
    }
    let hint_rows = usize::from(composer_hint_line(model).is_some());
    // whichever completion menu is live (slash or shell) plus the shell
    // indicator row above the input.
    let menu_rows = model.completion_menu_rows(8);
    let shell_rows = usize::from(model.shell_indicator_line().is_some());
    let status_rows = model.status_bar_rows(width);
    // Mirror the renderer exactly (same geometry helper + resync/drawability
    // rules): the agent status row yields only when the border label can
    // actually be drawn.
    let base = Rect::new(0, 0, width as u16, term_height);
    let agent_status_rows = minimal_agent_status_rows(model, base, composer_block_rows);
    let total = composer_block_rows
        + u16::from(model.work_running_line(width).is_some())
        + agent_status_rows
        + tail_rows as u16
        + u16::from(model.todo_progress_line(width).is_some())
        + hint_rows as u16
        + menu_rows as u16
        + shell_rows as u16
        + status_rows as u16;
    total.min(term_height.max(1))
}

pub(super) struct FullscreenLayout {
    pub(super) member_breadcrumb: bool,
    pub(super) tier_hint_rows: u16,
    pub(super) composer_rows: u16,
    pub(super) hint_line: Option<Line<'static>>,
    pub(super) hint_rows: u16,
    pub(super) menu_rows: u16,
    pub(super) shell_rows: u16,
    pub(super) status_rows: u16,
    pub(super) work_line: Option<Line<'static>>,
    pub(super) work_rows: u16,
    pub(super) dock: DockedPanes,
    pub(super) dock_gap_rows: u16,
    pub(super) draft_empty: bool,
    pub(super) blocking_rows: u16,
    pub(super) bar_view: Vec<Line<'static>>,
    pub(super) bar_rows: u16,
    pub(super) timeline_rows: u16,
}

/// Measure and trim the stack below the timeline before painting any rows.
pub(super) fn fullscreen_layout(
    model: &mut TimelineModel,
    textarea: &TextArea,
    area: Rect,
) -> FullscreenLayout {
    let compact = area.height <= 20;
    let chrome_free = area.height <= crate::tui::CHROME_FREE_MAX_HEIGHT;
    // （原）：常驻页头已移除，7..=16 档
    // 仍在屏顶渲染一行真实原因的提示「窗口过小 · 已收紧留白，放大后
    // 恢复」——说明的是本档实际收紧了 composer 呼吸行与区块间距，不再
    // 声称有一个已被收起的页头。该行不进 shrink 阶梯（档位身份行），
    // 空间压力按既有阶梯先吃 bubble/dock/composer 富余；y≥17 无提示行。
    let member_breadcrumb = model
        .team_panel
        .as_ref()
        .is_some_and(|panel| panel.is_member());
    let extreme_short = area.width <= 48 && area.height <= 8;
    let tier_hint_rows = u16::from((chrome_free && !extreme_short) || member_breadcrumb);
    // 主界面切片: see `composer_text_width`.
    // 整块半屏上限（边框+呼吸+编辑行；取代 5/3
    // 静默档）：browse 冻结解除，高度内容驱动
    // （同 Minimal 路径）。
    // rhythm: the composer box owns its own top/bottom
    // breathing rows (normal 1+1, compact top-only, chrome-free none),
    // so the border itself separates the draft from the transcript,
    // dock and status bar. The shrink ladder below gives up the bottom
    // breath first, then the top, and only then the edit window.
    let mut composer_rows = composer_rows_bounded(textarea, area.width, area.height);
    // transient notices (quit/Esc confirmations) share the hint row.
    let hint_line = composer_hint_line(model);
    let mut hint_rows = u16::from(hint_line.is_some());
    // whichever completion menu is live (slash or shell).
    let menu_cap = if compact { 4 } else { 8 };
    let mut menu_rows = model.completion_menu_rows(menu_cap) as u16;
    // the visible `!` shell-mode indicator sits right above the input.
    let mut shell_rows = u16::from(model.shell_indicator_line().is_some());
    let mut status_rows = if extreme_short {
        0
    } else {
        model
            .status_bar_rows(area.width as usize)
            .min(if compact { 1 } else { 2 }) as u16
    };

    // 空闲期常驻 ◎ 行（仅后台任务；live 清零即还
    // 原）——Grok still-running watcher cue 的 turn_status 槽位同位。
    let work_line = model.work_running_line(area.width as usize);
    let mut work_rows = u16::from(work_line.is_some());
    // docked 面板行槽（Grok agent.rs compute 同构
    // 布局模型）——可见面板在 Timeline 之下、composer 之上占一行块，
    // 出现即压缩 Timeline 可视高度、从不遮挡；多条同开垂直堆叠；高度
    // 各自 min(上限, 内容)（Todo ≤10 行/15%，Tasks ≤8 行/15%，队列
    // ≤3 行）。
    let mut dock = work_surface_dock(model, area.width, area.height);
    // rhythm: a full blank row separates the transcript from
    // the dock stack so panels never look pasted onto the last turn.
    // Tight windows drop it before any panel content.
    let mut dock_gap_rows =
        u16::from(!chrome_free && !compact && (dock.rows() > 0 || work_rows > 0));
    let draft_empty = textarea.text().trim().is_empty();
    let mut blocking_rows = model
        .blocking_row_count(area.width as usize, draft_empty)
        // A card can never occupy more than the frame; capping keeps
        // a huge expanded argument body from overflowing the u16
        // budget arithmetic and lets the shrink ladder work on a
        // screen-sized request.
        .min(area.height as usize)
        .min(u16::MAX as usize) as u16;
    let mut queue_rows = dock.queue.len() as u16;
    let mut todo_rows = u16::from(dock.todo.is_some());
    // 切片 C（N「长文本的读处」后半）：todo 聚焦且选中行被截断
    // 时，全文溢到底部提示行（≤2 行，压过键位提示 —— N Risks）。行数
    // 与内容来自同一个 bounded `bottom_bar_lines` 决策：面板本帧未渲染
    // （todo_rows == 0：<16 列门槛或未开）或 chrome_free（无提示条槽位）
    // 时不读 selected_truncated，避免上一帧的陈旧截断标志产生幽灵溢出。
    // Stage 4: the Todo content no longer docks between the timeline
    // and the composer (`/todo` opens a ModalSheet), so the bottom bar
    // has no dock-truncation overflow to carry any more.
    let bar_view = if chrome_free
        || (model.command_hint_line().is_none() && model.transient_notice_text().is_some())
    {
        Vec::new()
    } else {
        model.bottom_bar_lines(area.width as usize, draft_empty)
    };
    let mut bar_rows = bar_view.len() as u16;
    let total = [
        tier_hint_rows,
        composer_rows,
        hint_rows,
        menu_rows,
        shell_rows,
        status_rows,
        work_rows,
        bar_rows,
        blocking_rows,
        queue_rows,
        todo_rows,
        dock_gap_rows,
    ]
    .into_iter()
    .map(u32::from)
    .sum::<u32>();
    // One shared viewport budget. Remove passive decoration before
    // shrinking the composer or the surface that owns the keyboard.
    let mut excess = total
        .saturating_add(1)
        .saturating_sub(u32::from(area.height));
    let mut shrink = |rows: &mut u16, floor: u16| {
        let removed = u32::from(rows.saturating_sub(floor)).min(excess) as u16;
        *rows -= removed;
        excess -= u32::from(removed);
    };
    shrink(&mut dock_gap_rows, 0);
    shrink(&mut todo_rows, 0);
    if todo_rows == 0 {
        dock.todo = None;
    }
    if !model.queue_has_keyboard() {
        shrink(&mut queue_rows, 0);
    }
    shrink(&mut work_rows, 0);
    shrink(&mut hint_rows, 0);
    shrink(&mut status_rows, 0);
    shrink(&mut bar_rows, 0);
    shrink(&mut shell_rows, 0);
    shrink(&mut composer_rows, if extreme_short { 2 } else { 3 });
    if menu_rows > 0 {
        shrink(&mut menu_rows, 1);
    }
    if queue_rows > 0 {
        shrink(&mut queue_rows, 1);
    }
    shrink(&mut blocking_rows, 0);
    // Regenerate shortened panes so their selected row stays visible.
    let inner_w = area.width.saturating_sub(2) as usize;
    dock.queue = if queue_rows == 0 {
        Vec::new()
    } else {
        model.queue_mut().dock_lines(queue_rows as usize, inner_w)
    };
    let reserved = tier_hint_rows
        + composer_rows
        + hint_rows
        + menu_rows
        + shell_rows
        + status_rows
        + work_rows
        + bar_rows
        + blocking_rows
        + dock.rows()
        + dock_gap_rows;
    let timeline_rows = area.height.saturating_sub(reserved).max(1);
    FullscreenLayout {
        member_breadcrumb,
        tier_hint_rows,
        composer_rows,
        hint_line,
        hint_rows,
        menu_rows,
        shell_rows,
        status_rows,
        work_line,
        work_rows,
        dock,
        dock_gap_rows,
        draft_empty,
        blocking_rows,
        bar_view,
        bar_rows,
        timeline_rows,
    }
}
