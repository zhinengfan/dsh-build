//! Frame entry points and terminal screen transitions.

mod chrome;
mod composer;
mod layout;
mod overlays;
mod pages;
mod pickers;
mod timeline;

use crate::fullscreen::{FullscreenFocus, ScreenMode, TimelineRail, TimelineRailHit};
use crate::i18n::{k, tr, tw};
use crate::settings_picker::{SettingsHitRow, SettingsPickerHit};
pub use crate::terminal::kitty::KITTY_SCREEN_ALT;
use crate::terminal::kitty::{kitty_pop_screen, kitty_push_screen};
use crate::terminal::{Terminal, with_synchronized_output};
use crossterm::event::{DisableMouseCapture, EnableMouseCapture};
use crossterm::execute;
use crossterm::terminal::{EnterAlternateScreen, LeaveAlternateScreen};
use ratatui::backend::Backend;
use ratatui::buffer::Cell;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, BorderType, Borders, Clear as PanelClear, Paragraph, StatefulWidgetRef, Wrap,
};
use std::io;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;
use xai_ratatui_textarea::{TextArea, TextAreaState};

use crate::tui::{
    TRANSCRIPT_CHUNK_LINES, TimelineModel, clear_wide_continuations, sync_cursor_shape,
    truncate_prefix, wrap_line,
};
use crate::whale::TAIL_ROWS;

pub(crate) use super::sheet::settle_picker_window;
pub use super::sheet::{fit_picker_lines, picker_visible_window};
pub(crate) use chrome::brand_hero_lines;
use chrome::render_modal_resize_hint;
use chrome::render_quit_confirmation;
use chrome::render_rail_hover_popup;
use chrome::render_status_hover_tooltip;
use chrome::{composer_hint_line, render_status_bar};
use composer::previous_image_cells;
use composer::region_cells;
use composer::render_completion_menu;
pub use composer::render_composer_block;
use composer::repaint_cells;
use composer::sync_whale_with_fallback;
#[cfg(test)]
pub(crate) use layout::composer_edit_cap;
pub(crate) use layout::composer_hpad;
use layout::composer_overlay_blocks_graphics;
use layout::composer_pair_line_width;
#[cfg(test)]
pub(crate) use layout::composer_rows_bounded;
use layout::compute_live_height;
use layout::minimal_agent_status_rows;
use layout::minimal_composer_rows;
#[cfg(test)]
pub(crate) use layout::pane_dock_cap;
use layout::{COMPOSER_PROMPT_COLS, FullscreenLayout, fullscreen_layout};
use overlays::render_selection_modal;
pub use overlays::render_shortcuts_overlay;
use overlays::render_submission_queue_overlay;
pub(crate) use overlays::render_work_surface_overlays;
pub use overlays::viewer_modal_size;
pub use pickers::render_config_picker_overlay;
pub use pickers::render_jump_picker_overlay;
pub use pickers::render_login_overlay;
pub(crate) use pickers::render_model_picker_overlay;
pub(crate) use pickers::render_permission_picker_overlay;
use pickers::render_preset_picker;
pub use pickers::render_resume_picker_overlay;
pub use pickers::render_rewind_picker_overlay;
pub use pickers::render_settings_picker_overlay;
pub use timeline::render_fullscreen_scrollbar;
use timeline::render_fullscreen_timeline;
use timeline::render_live_tail;
pub(crate) use timeline::truncate_nowrap_line;
use timeline::wrapped_rows;

/// One frame: synchronized output → autoresize (skipped headless) → measure
/// the post-commit live height → commit settled frontier → redraw live region
/// (Reference/04 §2 ordering). Commits and the viewport reposition/redraw are
/// wrapped in the same synchronized frame.
///
/// Write-failure contract: when an `insert_before` write fails, the
/// pending commits are NOT acked — the committed cursor stays put and the
/// frame retries them next iteration. The TUI does not exit on a write error.
///
/// `pub` for the frame-order / write-failure integration tests
/// (`tests/minimal_frame_order.rs`); the frame pipeline itself is internal.
/// 普通帧管线（autoresize → 计算 live 高度 → 提交 settled 前沿 → 重绘
/// live 区域）。从 `render_frame` 抽出：picker 打开时走 alt-screen 模态
/// 路径并跳过本管线，关闭后回到本管线。
pub(crate) fn render_normal_frame<B: Backend<Error = io::Error> + std::io::Write>(
    terminal: &mut Terminal<B>,
    model: &mut TimelineModel,
    textarea: &mut TextArea,
    textarea_state: &mut TextAreaState,
    headless: bool,
) -> io::Result<()> {
    model.sync_result_origin();
    let _theme = prepare_theme(model);
    with_synchronized_output(terminal, |term| {
        // Minimal lives on the primary screen: only the one-row character
        // whale there, so no kitty image marker can outlive a resize, a
        // scrollback reflow or the screen switch. The primary screen also gets
        // no kitty cleanup bytes (see `WhaleTail::teardown`).
        model.whale.set_alt_screen(false);
        let viewport_before = term.viewport_area();
        if !headless {
            // autoresize 触发的 `Terminal:resize` 现在
            // 把 inline viewport 钉在新几何的屏底（vendored fork fix），主屏/
            // 副屏 pane 尺寸抖动只会让 viewport 平移到新屏底，不会停在已提交
            // 行上、也不会 erase 它们。
            term.autoresize()?;
        }
        let full_area_overlay = model.full_area_overlay_open();
        if model.minimal_modal_active && !full_area_overlay {
            // Erase the transient full-area overlay through the diff engine
            // before shrinking; otherwise its top rows survive as history.
            term.draw(|_| {})?;
        }
        let width = term.last_known_area().width as usize;
        let term_height = term.last_known_area().height;

        // 1. Compute the post-commit live viewport height BEFORE committing
        //    (minimal frame order: commits + reposition + redraw in one frame).
        //    Content-adaptive (Grok minimal's `tail_height`): the streaming
        //    tail is measured from the uncommitted content and may fill the
        //    whole screen — when the tail outgrows the space below the current
        //    viewport, `set_viewport_height`'s grow-overflow path scrolls the
        //    committed rows into the native scrollback BEFORE the viewport
        //    grows (the vendored `scroll_up` is fork-fixed to a single
        //    multi-byte LF write; Grok's pager builds without
        //    `scrolling-regions`, and so do we — upstream comments call that
        //    variant an unused-by-the-pager TODO). The viewport stays pinned
        //    to the screen bottom and the streaming tail never shrinks.
        let live_height = compute_live_height(model, textarea, width, term_height);
        let viewport_h = if full_area_overlay {
            term_height.max(1)
        } else {
            live_height
        };

        // 1b. Size the live viewport BEFORE the print-once layout (
        //     "resize 必须在 print-once layout 之前完成"). insert_before
        //     places the batch using the CURRENT viewport geometry — a stale
        //     streaming-era height (the tail shrinks at settle) made the
        //     batch end up under the viewport, and the subsequent shrink +
        //     redraw covered the committed tail (the answer blocks vanished
        //     from the terminal, found via the ux_order PTY run).
        term.set_viewport_height(viewport_h)?;

        // 2. Commit the settled frontier into native scrollback (print-once).
        //    golden 取证：切入回放是一个大批次 —— 单次
        //    insert_before 的 buffer 超过「屏高 − viewport」时，vendored 实现
        //    进入多块分块循环：中间 scroll_up 直接写 stdout（绕过 backend 与
        //    帧同步）且不位移内部缓冲，随后的 diff 重绘按错位基线结算，批次
        //    尾部被视口清屏/重绘覆盖 —— 最后几个 settled 块从终端面上丢失
        //    （真实 PTY 两次复现）。处理：把可见批次按「屏内一次画得下」的行
        //    预算分片，同帧内按序多次 insert_before —— 每片都贴着 viewport 顶
        //    落地（顺序保持），每片走的都是 live 提交同款的「小批次 +
        //    单次收尾滚动」路径。写失败合同按片保持：失败片不 ack、本帧停止
        //    继续成片，下一帧从未确认处重试 —— 已 ack 的片绝不重印。
        //    （The whole visible batch used to be one insert_before transaction;
        //    a per-chunk failure now acks only the printed prefix — same
        //    visible outcome as the live path's partial commits.)
        let commits_printed = model.has_pending_commits();
        if commits_printed {
            let budget = (term_height as usize)
                .saturating_sub(viewport_h as usize)
                .saturating_sub(2)
                .max(1);
            let all_blocks = model.peek_commits(width);
            let mut base = 0usize;
            while base < all_blocks.len() {
                // 整块粒度成片：首块恒入片（哪怕自身超预算 —— 单块内部不再
                // 拆分，print-once 的重试单位仍是块）。
                let mut lines = 0usize;
                let mut end = base;
                while end < all_blocks.len() {
                    let n = all_blocks[end].lines.len();
                    if end > base && lines + n > budget {
                        break;
                    }
                    lines += n;
                    end += 1;
                    if lines >= budget {
                        break;
                    }
                }
                let chunk = &all_blocks[base..end];
                let height = chunk.iter().fold(0u16, |height, block| {
                    height.saturating_add(block.lines.len().min(u16::MAX as usize) as u16)
                });
                if height == 0 {
                    // 全空片（理论不可达）：直接 ack，避免零行 insert。
                    model.ack_commits_n(end - base);
                    base = end;
                    continue;
                }
                let result = term.insert_before(height, |buf| {
                    let mut y = 0u16;
                    for block in chunk {
                        for line in &block.lines {
                            buf.set_line(0, y, line, buf.area.width);
                            y = y.saturating_add(1);
                        }
                    }
                    // Full-buffer draw must not print wide-char continuation
                    // cells as literal spaces (CJK artifact) — normalize them.
                    clear_wide_continuations(buf);
                    if crate::theme::color_support() == crate::theme::ColorSupport::Mono {
                        crate::theme::adapt_buffer(buf, buf.area);
                    }
                });
                match result {
                    Ok(()) => model.ack_commits_n(end - base),
                    Err(_) => break,
                }
                base = end;
            }
        }

        // 2b. `/transcript` 全量转写（Minimal 逃逸面）：有界分块
        //     print-once（Grok `insert_committed` 的 per-chunk 形态；单块上限
        //     避免 900+ 回合会话的整批巨缓冲）。写失败即停：已打印块保留、
        //     剩余丢弃并提示（不重试 —— 重试会重复打印，违背 print-once；
        //     与 commit pass 的「整批重试」合同不同，属转写逃逸面的显式
        //     偏差，记录在案）。
        let transcript_requested = model.take_transcript_request();
        if transcript_requested {
            let lines = model.session_transcript_lines(width);
            if lines.is_empty() {
                model.set_transcript_empty_hint();
            } else {
                let mut failed = false;
                for chunk in lines.chunks(TRANSCRIPT_CHUNK_LINES) {
                    let height = chunk.len().min(u16::MAX as usize) as u16;
                    let result = term.insert_before(height, |buf| {
                        for (y, line) in chunk.iter().enumerate() {
                            buf.set_line(0, y as u16, line, buf.area.width);
                        }
                        clear_wide_continuations(buf);
                        if crate::theme::color_support() == crate::theme::ColorSupport::Mono {
                            crate::theme::adapt_buffer(buf, buf.area);
                        }
                    });
                    if result.is_err() {
                        failed = true;
                        break;
                    }
                }
                if failed {
                    model.set_transcript_failed_hint();
                } else {
                    model.set_transcript_done_hint();
                }
            }
        }

        // 3. Redraw the live region.
        model.whale.begin_frame();
        let mut app_cursor: Option<Position> = None;
        let completed = draw_themed(term, |frame| {
            let _locale = crate::i18n::LocaleOverride::new(
                model
                    .settings_picker()
                    .and_then(|picker| picker.preview_locale()),
            );
            let area = frame.area();
            frame
                .buffer_mut()
                .set_style(area, Style::default().bg(crate::theme::palette().bg_base));
            model.update_terminal_area(area);
            if model.selection_modal_tiny() {
                render_selection_modal(frame, model, area);
                sync_cursor_shape(false, headless);
                return;
            }
            // 太矮/太窄时速查按整屏几何没有可读区域。
            // 与选择模态同一条 门槛：显示 resize 提示而不是原地画一个
            // 不可见/只剩边框的面板；快捷键本身仍由 input.rs 的速查臂消费
            // （Esc/再按 Ctrl+X 关闭，其它键是既有逃生舱）。
            if model.shortcuts_hidden() {
                model.sheet.runtime.hidden(
                    frame.buffer_mut(),
                    area,
                    crate::tui::ui_runtime::UiSurface::Shortcuts,
                );
                render_modal_resize_hint(frame, area);
                chrome::render_toast(frame, model, area);
                render_quit_confirmation(frame, model, area);
                sync_cursor_shape(false, headless);
                return;
            }
            // 主界面切片: rounded chrome block. Height is clamped
            // against the TERMINAL height (same basis as `compute_live_height`);
            // `area.height` is this frame's inline viewport height, which is
            // itself derived from the composer — using it here capped multi-line
            // drafts to one row. A visible blocking card still takes priority.
            let composer_rows = minimal_composer_rows(model, textarea, area.width, term_height);
            // transient notices (quit/Esc confirmations) share the hint row.
            let hint_line = composer_hint_line(model);
            let hint_rows = u16::from(hint_line.is_some());
            // whichever completion menu is live (slash or shell).
            let menu_cap = 8usize;
            let menu_rows = model.completion_menu_rows(menu_cap) as u16;
            // the visible `!` shell-mode indicator sits right above the input.
            let shell_line = model.shell_indicator_line();
            let shell_rows = u16::from(shell_line.is_some());
            // Phase 2: 配置状态行（Composer 上方；空行不占位）。
            let status_rows = model.status_bar_rows(area.width as usize) as u16;
            // 运行中不再单独占一行 agent 状态：动作/本轮耗时已上 composer
            // 上边框（whale tail 同一条），这里让位；空闲、resync
            // 红色告警、或边框放不下标签时保留状态行。
            let agent_status_rows = minimal_agent_status_rows(model, area, composer_rows);
            let work_line = model.work_running_line(area.width as usize);
            let work_rows = u16::from(work_line.is_some());
            let mut tail_rows = area
                .height
                .saturating_sub(work_rows)
                .saturating_sub(composer_rows)
                .saturating_sub(agent_status_rows)
                .saturating_sub(hint_rows)
                .saturating_sub(menu_rows)
                .saturating_sub(shell_rows)
                .saturating_sub(status_rows);
            let todo = if tail_rows > 1 {
                model.todo_progress_line(area.width as usize)
            } else {
                None
            };
            let todo_rows = u16::from(todo.is_some());
            tail_rows -= todo_rows;
            let tail = Rect::new(area.x, area.y, area.width, tail_rows);
            let agent_status_y = area.y + tail_rows;
            let hint_y = agent_status_y + agent_status_rows;
            let menu_y = hint_y + hint_rows;
            let shell_y = menu_y + menu_rows + status_rows;
            let work_y = shell_y + shell_rows;
            let todo_y = work_y + work_rows;
            let input_y = todo_y + todo_rows;
            if let Some(line) = todo {
                frame.render_widget(
                    Paragraph::new(line),
                    Rect::new(area.x, todo_y, area.width, 1),
                );
            }
            if let Some(line) = work_line {
                frame.render_widget(
                    Paragraph::new(line),
                    Rect::new(area.x, work_y, area.width, 1),
                );
            }

            // Minimal has no persistent bar, so a blocking card carries the
            // live Ctrl+C segment itself; the card's own hint words it by the
            // real draft state (clear first, otherwise cancel the turn).
            let draft_empty = textarea.text().trim().is_empty();
            render_live_tail(frame, tail, model, draft_empty);
            let agent_status = if agent_status_rows > 0 {
                let (status_text, status_style) = model.status_line();
                let occupied = ratcn::text_width::display_width_u16(&status_text);
                frame.render_widget(
                    Paragraph::new(Line::from(status_text)).style(status_style),
                    Rect::new(area.x, agent_status_y, area.width, 1),
                );
                Rect::new(
                    area.x,
                    agent_status_y,
                    occupied.saturating_add(1).min(area.width),
                    1,
                )
            } else {
                Rect::default()
            };
            if let Some(hint) = hint_line {
                frame.render_widget(
                    Paragraph::new(hint),
                    Rect::new(area.x, hint_y, area.width, 1),
                );
            }
            if menu_rows > 0 {
                render_completion_menu(
                    frame,
                    model,
                    Rect::new(area.x, menu_y, area.width, menu_rows),
                    menu_cap,
                );
            }
            render_status_bar(
                frame,
                model,
                (status_rows > 0)
                    .then(|| Rect::new(area.x, menu_y + menu_rows, area.width, status_rows)),
            );
            // the visible `!` shell-mode indicator (directly above the input).
            if let Some(shell) = shell_line {
                frame.render_widget(
                    Paragraph::new(shell),
                    Rect::new(area.x, shell_y, area.width, shell_rows),
                );
            }
            // rounded composer chrome (border + `❯` + placeholder +
            // info row). Minimal's composer owns input unless a modal overlay
            // or a blocking card (approval/question) holds the keyboard.
            // The composer owns the keyboard while a card is parked; an
            // *active* card (card_keyboard) owns it, not merely a visible one.
            let composer_focused = !model.input_actions_open()
                && !model.modal_overlay_open()
                && !model.card_keyboard();
            let input = Rect::new(area.x, input_y, area.width, composer_rows);
            let composer = composer::paint_composer_block(
                frame,
                model,
                textarea,
                textarea_state,
                input,
                composer_focused,
            );

            // `cursor_pos_with_state` already returns absolute terminal
            // coordinates (`area.x/area.y` included). Adding `input.x/y`
            // again moves the cursor down/right by the whole input origin —
            // the visible text stays correct while the caret drifts away.
            // 速查面板/配置选择器浮层盖住输入行时
            // 熄灭硬件光标——不透明模态底色上闪现终端 caret 是穿透瑕疵。
            if composer_focused
                && let Some((cx, cy)) =
                    textarea.cursor_pos_with_state(composer.textarea, *textarea_state)
            {
                let pos = Position::new(cx, cy);
                frame.set_cursor_position(pos);
                app_cursor = Some(pos);
            }
            // 光标形态随 composer 焦点（bar/hide）。
            sync_cursor_shape(composer_focused, headless);
            if render_selection_modal(frame, model, area) {
                app_cursor = model.sheet.search_cursor;
                return;
            }
            // shortcuts quick-ref overlay (same diffed path as Fullscreen).
            let queue_panel = render_submission_queue_overlay(frame, model, area);
            composer::declare_workspace(
                frame,
                model,
                area,
                composer.status_fields.iter().copied(),
                composer.parked_pill_rect,
            );
            render_shortcuts_overlay(frame, model, area);
            let reader_panel = render_work_surface_overlays(frame, model, area);
            if !model.shortcuts_open() {
                // The inline viewport may only have one or two rows above
                // the hint, menus, status and input after history is committed.
                let bounds = Rect::new(area.x, area.y, area.width, hint_y - area.y);
                let bounds = chrome::toast_around_panel(
                    bounds,
                    reader_panel.or(queue_panel).unwrap_or_default(),
                    if reader_panel.is_some() {
                        Rect::default()
                    } else {
                        model.sheet.layout.header
                    },
                );
                let separator = if !full_area_overlay
                    && composer_focused
                    && !model.agent_busy()
                    && !model.blocking_card_visible()
                {
                    composer.bare_separator
                } else {
                    None
                };
                let toast = chrome::render_toast_with_separator(
                    frame,
                    model,
                    bounds,
                    agent_status,
                    separator,
                );
                overlays::fit_summary_header(frame, model, reader_panel, toast);
            }
            render_quit_confirmation(frame, model, area);
        })?;
        let repaint = previous_image_cells(model, completed.buffer);
        let anchor = model
            .whale
            .anchor_cells()
            .map(|(x, y, cols)| region_cells(completed.buffer, x, y, cols))
            .unwrap_or_default();
        drop(completed);
        repaint_cells(term.backend_mut(), &repaint, app_cursor)?;
        // Whale graphics live outside the cell diff (kitty image layer):
        // place/delete after the frame, inside the same synchronized block,
        // and restore the app caret the placement moved. print-once inserts or
        // a viewport resize scroll the screen, which also moves a kitty image
        // anchored to those cells — force one re-placement for that frame.
        if commits_printed || transcript_requested || viewport_before != term.viewport_area() {
            model.whale.force_next_placement();
        }
        sync_whale_with_fallback(model, term.backend_mut(), app_cursor, &anchor);
        model.minimal_modal_active = full_area_overlay;
        Ok(())
    })
}

fn prepare_theme(model: &mut TimelineModel) -> crate::theme::ThemeOverride {
    let theme = model
        .settings_picker()
        .and_then(|picker| picker.preview_theme())
        .unwrap_or(model.theme);
    let guard = crate::theme::ThemeOverride::new(theme);
    if model.rendered_theme != theme {
        model.rendered_theme = theme;
        // The divider inherits the frame's theme background. Refresh its
        // image footprint and re-place the marker even at the same frame index.
        model.whale.force_next_placement();
        model.presentation_mut().restyle();
        let syntect = crate::tui::widgets::theme();
        for (renderer, active) in [
            (&mut model.live.renderer, model.live.active),
            (
                &mut model.live_thinking.renderer,
                model.live_thinking.active,
            ),
        ] {
            renderer.set_style(crate::tui::widgets::md_style());
            if active {
                renderer.finish(Some(syntect));
            }
        }
    }
    guard
}

fn draw_themed<B: Backend>(
    terminal: &mut Terminal<B>,
    draw: impl FnOnce(&mut crate::terminal::Frame),
) -> Result<ratatui::CompletedFrame<'_>, B::Error> {
    terminal.draw(|frame| {
        draw(frame);
        let area = frame.area();
        crate::theme::adapt_buffer(frame.buffer_mut(), area);
    })
}

fn sync_mouse_capture(
    output: &mut impl io::Write,
    active: &mut bool,
    wanted: bool,
) -> io::Result<()> {
    if *active != wanted {
        if wanted {
            execute!(output, EnableMouseCapture)?;
        } else {
            execute!(output, DisableMouseCapture)?;
        }
        *active = wanted;
    }
    Ok(())
}

pub fn render_frame<B: Backend<Error = io::Error> + std::io::Write>(
    terminal: &mut Terminal<B>,
    model: &mut TimelineModel,
    textarea: &mut TextArea,
    textarea_state: &mut TextAreaState,
    headless: bool,
) -> io::Result<()> {
    render_frame_reading(terminal, model, textarea, textarea_state, headless, None)
}

pub(crate) fn render_frame_reading<B: Backend<Error = io::Error> + std::io::Write>(
    terminal: &mut Terminal<B>,
    model: &mut TimelineModel,
    textarea: &mut TextArea,
    textarea_state: &mut TextAreaState,
    headless: bool,
    reading: Option<&mut crate::tui::selection::ReadingRuntime>,
) -> io::Result<()> {
    // One status-animation phase per rendered frame: every running dot on
    // screen (timeline, tasks, queue, whale fallback) advances together.
    crate::status_symbols::begin_frame();
    if !crate::tui::composer_owns_text_input(model) && !crate::tui::timeline_reflow_open(model) {
        crate::tui::cancel_composer_gesture(model, textarea, *textarea_state);
    }
    model.consume_switch_draft_restore(textarea);
    // Phase 2 （重做）: 配置选择器不再走 terminal alternate
    // screen 裸渲染（旧方案整屏接管、minimal 下还要临时 push/pop 副屏，一次
    // 配置操作体感如同模式切换），改在普通渲染管线内以 frame 内浮层呈现
    // （面板使用不透明底，diff 引擎自动恢复底下的内容，
    // 打开/关闭零 scrollback 写入、viewport 高度不变，timeline 上下文在面板
    // 四周保持可见）。commit 前沿在浮层期间照常推进，resize 无需延后。
    if model.screen_mode == ScreenMode::Fullscreen
        || model.user_terminal.is_open()
        || model.side_chat.is_open()
    {
        if model.screen_mode == ScreenMode::Minimal && !model.fullscreen_alt_active {
            model.user_terminal_primary_height = Some(terminal.viewport_area().height);
        }
        return render_fullscreen_frame_reading(
            terminal,
            model,
            textarea,
            textarea_state,
            headless,
            reading,
        );
    }
    if !headless {
        let preset_clickable = model
            .agent_preset
            .as_ref()
            .is_some_and(|preset| !preset.is_default && !preset.locked);
        let picker_open = model.resume_picker_open()
            || model.sheet_to_render().is_some()
            || model.shortcuts_open()
            || preset_clickable
            || model
                .team_panel
                .as_ref()
                .is_some_and(|panel| panel.is_open());
        sync_mouse_capture(
            terminal.backend_mut(),
            &mut model.mouse_capture_active,
            picker_open,
        )?;
    }
    if model.fullscreen_alt_active {
        with_synchronized_output(terminal, |term| {
            if !headless {
                // 回 Minimal/主屏：先在副屏 pop，再切屏（主屏的 push 位保留，
                // Minimal 继续用键）。鲸尾图像按 screen 存储，切屏前删除并
                // 重置发送状态，避免把副屏图像留在主屏进出路径上。图形写
                // 失败不阻塞切屏（best-effort，恢复路径有 cleanup 兜底）。
                let _ = model.whale.teardown(term.backend_mut());
                kitty_pop_screen(KITTY_SCREEN_ALT);
                execute!(term.backend_mut(), LeaveAlternateScreen)?;
                // golden 取证发现：副屏期间
                // render_fullscreen_frame 把 inline viewport_area 撑成整屏
                // （y=0, h=screen）。回主屏后的第一普通帧
                // set_viewport_height(live) 对整屏旧值走 shrink 分支 —— 只改
                // 高度不改 y，viewport 钉在屏顶而非屏底；随后切入回放的
                // insert_before 以这条错误基线结算，批次尾部恰好落在
                // viewport 区内被 clear/重绘覆盖 —— 最后一个 settled 块从
                // 终端面上丢失（Session Log 无损，呈现层丢行）。此处回主屏
                // 即把 viewport 收回屏底单行，让随后的 grow 路径按屏底锚定
                // （与 boot 时 inline 初始锚定同一语义），回放批次完整落
                // 原生 scrollback。
                let area = term.last_known_area();
                let saved_height = model.user_terminal_primary_height.take();
                let height = saved_height.unwrap_or(1).clamp(1, area.height.max(1));
                term.set_viewport_area(Rect::new(
                    0,
                    area.height.saturating_sub(height),
                    area.width,
                    height,
                ));
                if saved_height.is_some() {
                    term.clear()?;
                }
            }
            Ok(())
        })?;
        model.fullscreen_alt_active = false;
        model.user_terminal_primary_height = None;
    }
    render_normal_frame(terminal, model, textarea, textarea_state, headless)
}

/// Fullscreen owns a terminal-sized alternate-screen viewport. Unlike
/// Minimal, it never calls `insert_before`: the complete logical timeline is
/// projected from the same model and re-rendered in place.
/// `pub` 供集成测试直呼（batch4_minimal_replay 的副屏→Minimal 重锚定回归
/// 需要先经本函数建立真实副屏期 viewport 几何）。
pub fn render_fullscreen_frame<B: Backend<Error = io::Error> + std::io::Write>(
    terminal: &mut Terminal<B>,
    model: &mut TimelineModel,
    textarea: &mut TextArea,
    textarea_state: &mut TextAreaState,
    headless: bool,
) -> io::Result<()> {
    render_fullscreen_frame_reading(terminal, model, textarea, textarea_state, headless, None)
}

pub(crate) fn render_fullscreen_frame_reading<B: Backend<Error = io::Error> + std::io::Write>(
    terminal: &mut Terminal<B>,
    model: &mut TimelineModel,
    textarea: &mut TextArea,
    textarea_state: &mut TextAreaState,
    headless: bool,
    mut reading: Option<&mut crate::tui::selection::ReadingRuntime>,
) -> io::Result<()> {
    model.sync_result_origin();
    let _theme = prepare_theme(model);
    with_synchronized_output(terminal, |term| {
        let screen_before = term.last_known_area();
        if !headless && !model.fullscreen_alt_active {
            // Still on the primary screen: this teardown only resets stale
            // bookkeeping (no kitty bytes), then the alternate screen starts.
            let _ = model.whale.teardown(term.backend_mut());
            execute!(term.backend_mut(), EnterAlternateScreen)?;
            // 副屏 kitty 栈独立：进副屏后在本 screen push（主屏的保留给
            // Minimal；teardown 按位图分别清理）。
            kitty_push_screen(KITTY_SCREEN_ALT);
        }
        model.fullscreen_alt_active = true;
        if !headless {
            sync_mouse_capture(term.backend_mut(), &mut model.mouse_capture_active, true)?;
        }
        // From here on the frame draws on the alternate screen (or, headless,
        // a logical one): the fine image channel is safe and cleanup may write.
        model.whale.set_alt_screen(true);
        model.minimal_modal_active = false;
        if !headless {
            term.autoresize()?;
        }
        let full_height = term.last_known_area().height.max(1);
        term.set_viewport_height(full_height)?;
        if model.user_terminal.is_open() || model.side_chat.is_open() {
            if !headless {
                let _ = model.whale.teardown(term.backend_mut());
            }
            sync_cursor_shape(false, headless);
            term.draw(|frame| {
                let area = frame.area();
                model.update_terminal_area(area);
                let split_possible = model.screen_mode == ScreenMode::Fullscreen;
                let geom = crate::render::split_drawer::split_drawer_geometry(
                    area,
                    split_possible,
                    tr(k::USER_TERMINAL_CLOSE_BTN),
                );
                if model.side_chat.render_decision(frame, area) {
                    crate::theme::adapt_buffer(frame.buffer_mut(), area);
                    return;
                }
                if let Some(view) = model.side_chat.render_view(geom)
                    && view.modal_open()
                {
                    let _locale = view.locale();
                    let (side, editor, editor_state) = view.render_parts();
                    let _theme = prepare_theme(side);
                    paint_chat_pane(
                        frame,
                        area,
                        area,
                        side,
                        editor,
                        editor_state,
                        headless,
                        &mut None,
                    );
                    if let Some(r) = reading.as_deref_mut() {
                        r.paint(model, textarea, frame.buffer_mut(), false);
                    }
                    crate::theme::adapt_buffer(frame.buffer_mut(), area);
                    return;
                }
                if let Some(host_rect) = geom.host_area {
                    frame.buffer_mut().set_style(
                        host_rect,
                        Style::default().bg(crate::theme::palette().bg_base),
                    );
                    render_fullscreen_timeline(frame, model, textarea, host_rect, false);
                    let toast = chrome::render_toast(frame, model, host_rect);
                    if !toast.is_empty() {
                        model.reading_overlays.push(toast);
                    }
                }
                if let Some(view) = model.side_chat.render_view(geom) {
                    let _locale = view.locale();
                    super::split_drawer::render_split_drawer_chrome(
                        frame,
                        &geom,
                        tr(k::SIDE_TITLE),
                        None,
                        Some(view.hint()),
                        tr(k::USER_TERMINAL_CLOSE_BTN),
                        true,
                    );
                    let (side, editor, editor_state) = view.render_parts();
                    let _theme = prepare_theme(side);
                    paint_chat_pane(
                        frame,
                        geom.inner,
                        area,
                        side,
                        editor,
                        editor_state,
                        headless,
                        &mut None,
                    );
                } else {
                    model.user_terminal.record_drawer_geometry(&geom);
                    model.user_terminal.render_in_drawer(frame, &geom);
                }
                if let Some(r) = reading.as_deref_mut() {
                    r.paint(
                        model,
                        textarea,
                        frame.buffer_mut(),
                        geom.host_area.is_some(),
                    );
                }
                if let Some(host_rect) = geom.host_area {
                    crate::theme::adapt_buffer(frame.buffer_mut(), host_rect);
                }
                crate::theme::adapt_buffer(frame.buffer_mut(), geom.outer);
            })?;
            return Ok(());
        }
        model.whale.begin_frame();
        let mut app_cursor: Option<Position> = None;
        let completed = draw_themed(term, |frame| {
            paint_chat_pane(
                frame,
                frame.area(),
                frame.area(),
                model,
                textarea,
                textarea_state,
                headless,
                &mut app_cursor,
            );
            if let Some(r) = reading.as_deref_mut() {
                r.paint(model, textarea, frame.buffer_mut(), true);
            }
        })?;
        let repaint = previous_image_cells(model, completed.buffer);
        let anchor = model
            .whale
            .anchor_cells()
            .map(|(x, y, cols)| region_cells(completed.buffer, x, y, cols))
            .unwrap_or_default();
        drop(completed);
        repaint_cells(term.backend_mut(), &repaint, app_cursor)?;
        if screen_before != term.last_known_area() {
            model.whale.force_next_placement();
        }
        sync_whale_with_fallback(model, term.backend_mut(), app_cursor, &anchor);
        Ok(())
    })
}

fn paint_chat_pane(
    frame: &mut crate::terminal::Frame<'_>,
    area: Rect,
    modal_area: Rect,
    model: &mut TimelineModel,
    textarea: &mut TextArea,
    textarea_state: &mut TextAreaState,
    headless: bool,
    app_cursor: &mut Option<Position>,
) {
    let _locale = crate::i18n::LocaleOverride::new(
        model
            .settings_picker()
            .and_then(|picker| picker.preview_locale()),
    );
    frame
        .buffer_mut()
        .set_style(area, Style::default().bg(crate::theme::palette().bg_base));
    model.update_terminal_area(modal_area);
    if model.selection_modal_tiny() {
        render_selection_modal(frame, model, modal_area);
        model.presentation_mut().set_timeline_rect(None);
        sync_cursor_shape(false, headless);
        return;
    }
    if model.shortcuts_hidden() {
        model.sheet.runtime.hidden(
            frame.buffer_mut(),
            area,
            crate::tui::ui_runtime::UiSurface::Shortcuts,
        );
        render_modal_resize_hint(frame, area);
        chrome::render_toast(frame, model, area);
        render_quit_confirmation(frame, model, area);
        model.presentation_mut().set_timeline_rect(None);
        sync_cursor_shape(false, headless);
        return;
    }
    if area.width < 24 || area.height < 7 {
        // 极小窗分档硬撑 —— Grok 分档形态：
        // 宽度够而高度极小时不再整屏「窗口过小」地板，保留 1 行
        // 内容提示 + 最小 composer（打字不中断）；宽度不足或高度
        // <4（连 composer 块都放不下）才落整屏地板。
        if area.width >= 24 && area.height >= 4 {
            model.presentation_mut().set_timeline_rect(None);
            let hint_y = area.y;
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    chrome::fitted_hint(area.width, k::SMALL_TIER_HINT, k::SMALL_TIER_COMPACT),
                    crate::theme::muted(),
                ))),
                Rect::new(area.x, hint_y, area.width, 1),
            );
            let composer_focused = model.fullscreen_focus() == FullscreenFocus::Composer
                && !model.modal_overlay_open()
                && !model.input_actions_open()
                && !model.card_keyboard();
            let composer = composer::paint_composer_block(
                frame,
                model,
                textarea,
                textarea_state,
                Rect::new(area.x, hint_y + 1, area.width, area.height - 1),
                composer_focused,
            );
            if composer_focused
                && let Some((cx, cy)) =
                    textarea.cursor_pos_with_state(composer.textarea, *textarea_state)
            {
                let pos = Position::new(cx, cy);
                frame.set_cursor_position(pos);
                *app_cursor = Some(pos);
            }
            composer::declare_workspace(
                frame,
                model,
                area,
                composer.status_fields.iter().copied(),
                composer.parked_pill_rect,
            );
            chrome::render_toast(frame, model, Rect::new(area.x, hint_y, area.width, 1));
            sync_cursor_shape(composer_focused, headless);
            return;
        }
        model.presentation_mut().set_timeline_rect(None);
        // 宽度 <3 时 CJK 地板文案的宽字形会落在末列（2 列终端
        // 恰好 x=1），其占位尾格越界 —— ratatui 0.29 Paragraph 的
        // `index outside of buffer` panic（空模型即可复现，宽度读数
        // 1 ok / 2 panic / ≥3 ok）。该档放不下任何成段文案，让位纯
        // ASCII 短行（1 列字形任何 ≥1 列宽度都不会越界）；≥3 列维持
        // 既有 CJK 文案与布局。
        let floor = if area.width >= 3 {
            vec![
                Line::from(Span::styled(
                    tr(k::SMALL_TITLE),
                    crate::theme::warning().add_modifier(Modifier::BOLD),
                )),
                Line::from(Span::styled(tr(k::SMALL_HINT), crate::theme::muted())),
            ]
        } else {
            vec![Line::from(Span::styled("...", crate::theme::muted()))]
        };
        frame.render_widget(Paragraph::new(floor).wrap(Wrap { trim: false }), area);
        let surface = if model.card_keyboard() {
            crate::tui::ui_runtime::UiSurface::Card
        } else {
            crate::tui::ui_runtime::UiSurface::Workspace
        };
        model
            .sheet
            .runtime
            .hidden(frame.buffer_mut(), area, surface);
        chrome::render_toast(frame, model, area);
        return;
    }

    let FullscreenLayout {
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
        mut dock,
        dock_gap_rows,
        draft_empty,
        blocking_rows,
        mut bar_view,
        bar_rows,
        mut timeline_rows,
    } = fullscreen_layout(model, textarea, area);
    let tier_hint_rows = if area != modal_area && !member_breadcrumb {
        timeline_rows += tier_hint_rows;
        0
    } else {
        tier_hint_rows
    };
    // 极小窗收起页头后，提示行占屏顶一行，timeline 相应下移。
    if member_breadcrumb && let Some(panel) = &mut model.team_panel {
        panel.render_breadcrumb(frame, Rect::new(area.x, area.y, area.width, 1));
    } else if tier_hint_rows > 0 {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                chrome::fitted_hint(area.width, k::SMALL_TIER_HINT, k::SMALL_TIER_COMPACT),
                crate::theme::muted(),
            ))),
            Rect::new(area.x, area.y, area.width, 1),
        );
    }

    let timeline_rect = Rect::new(area.x, area.y + tier_hint_rows, area.width, timeline_rows);
    let mut y = area.y + tier_hint_rows;
    render_fullscreen_timeline(frame, model, textarea, timeline_rect, blocking_rows > 0);
    y += timeline_rows + dock_gap_rows;

    // docked 面板行块（Todo → 提交队列）。
    // Grok 的 todo 挂 scrollback 上方、queue 挂下方，视觉语义同为
    // 「prompt 上方堆叠行、压缩 scrollback、从不遮挡」；dsh 统一放
    // 在 Timeline 与 composer 之间的堆叠行区（多条同开垂直堆叠）。
    // 面板无浮层底色；聚焦归属由 `›` 标记承载（未聚焦不渲染
    // 标记）。Queue 无标题行；Todo 的计数标题行（切片 A）是独立
    // 头行槽位，先于其条目行渲染。旧的 Tasks 停靠面板已退役：后台命令
    // 只出现在唯一的 `/team` 工作台（Commands 标签）。
    if let Some(line) = dock.todo.take() {
        frame.render_widget(Paragraph::new(line), Rect::new(area.x, y, area.width, 1));
        y += 1;
    }
    if !dock.queue.is_empty() {
        let rows = dock.queue.len() as u16;
        let queue_rect = Rect::new(area.x, y, area.width, rows);
        // Publish this frame's geometry for hover/click hit-testing.
        // The queue stays a docked list; the compact menu is rendered
        // in the same slot, so content and actions never overlap.
        model.queue_mut().bind_dock(queue_rect);
        frame.render_widget(Paragraph::new(std::mem::take(&mut dock.queue)), queue_rect);
        y += rows;
    }

    if model.question_focused()
        && let Some(q) = model.questions.last_mut()
    {
        q.layout.area = Rect::new(area.x, y, area.width, blocking_rows);
    }
    if let Some(card) = model.approvals.get_mut(model.approval_focus) {
        card.buttons.clear();
    }
    if blocking_rows > 0 {
        // The card paints its own header/body roles; a Paragraph
        // base color would tint every unset span (reason, hints,
        // unfocused descriptions) as a warning. Keep the base style
        // neutral so theme::muted() can inherit the terminal fg.
        let lines =
            model.bounded_blocking_lines(area.width as usize, blocking_rows as usize, draft_empty);
        if let Some(card) = model.approvals.get_mut(model.approval_focus) {
            for (button, _) in &mut card.buttons {
                button.x += area.x;
                button.y = y + lines.len().saturating_sub(1) as u16;
            }
        }
        frame.render_widget(
            Paragraph::new(lines),
            Rect::new(area.x, y, area.width, blocking_rows),
        );
        y += blocking_rows;
    }
    if hint_rows > 0 {
        if let Some(hint) = hint_line {
            frame.render_widget(Paragraph::new(hint), Rect::new(area.x, y, area.width, 1));
        }
        y += 1;
    }
    if menu_rows > 0 {
        render_completion_menu(
            frame,
            model,
            Rect::new(area.x, y, area.width, menu_rows),
            menu_rows as usize,
        );
        y += menu_rows;
    }
    // the visible `!` shell-mode indicator (directly above the input).
    if shell_rows > 0
        && let Some(shell) = model.shell_indicator_line()
    {
        frame.render_widget(Paragraph::new(shell), Rect::new(area.x, y, area.width, 1));
        y += 1;
    }

    // 空闲期常驻 ◎ 行（仅后台任务）——位于
    // 行同族槽位（Grok turn_status 槽位），busy 期让位。
    if work_rows > 0
        && let Some(line) = work_line
    {
        frame.render_widget(Paragraph::new(line), Rect::new(area.x, y, area.width, 1));
        y += work_rows;
    }
    // rounded composer chrome; focused border tint only
    // when the Composer owns the keyboard and no modal covers it.
    let composer_focused = model.fullscreen_focus() == FullscreenFocus::Composer
        && !model.modal_overlay_open()
        && !model.input_actions_open()
        && !model.card_keyboard();
    let input = Rect::new(area.x, y, area.width, composer_rows);
    let composer = composer::paint_composer_block(
        frame,
        model,
        textarea,
        textarea_state,
        input,
        composer_focused,
    );
    // 光标守卫扩到全部模态（速查面板/配置
    // 选择器/Viewer）——quickref 面板跨 2..H-3 行、覆盖 composer 输入
    // 行，模态开着时必须熄灭硬件光标，否则 caret 透过浮层底色闪现。
    if composer_focused
        && let Some((cx, cy)) = textarea.cursor_pos_with_state(composer.textarea, *textarea_state)
    {
        let pos = Position::new(cx, cy);
        frame.set_cursor_position(pos);
        *app_cursor = Some(pos);
    }
    // 光标形态随 composer 焦点（bar/hide）。
    sync_cursor_shape(composer_focused, headless);
    y += composer_rows;
    model.reading_status = (status_rows > 0).then(|| Rect::new(area.x, y, area.width, 1));
    let status_fields = render_status_bar(
        frame,
        model,
        (status_rows > 0).then(|| Rect::new(area.x, y, area.width, status_rows)),
    );
    y += status_rows;
    // Reserve only the notice or Todo rows actually drawn.
    if bar_rows > 0 {
        let rows = (bar_view.len() as u16).min(bar_rows) as usize;
        bar_view.truncate(rows);
        if !bar_view.is_empty() {
            frame.render_widget(
                Paragraph::new(bar_view),
                Rect::new(area.x, y, area.width, rows as u16),
            );
        }
    }
    if render_selection_modal(frame, model, modal_area) {
        *app_cursor = model.sheet.search_cursor;
        return;
    }
    let fields = status_fields.iter().chain(&composer.status_fields).copied();
    let hovered_field =
        composer::declare_workspace(frame, model, area, fields, composer.parked_pill_rect);
    // shortcuts quick-ref overlay (diffed through the frame —
    // raw crossterm writes would bypass the vendored diff engine and
    // leave stale pixels after close).
    render_shortcuts_overlay(frame, model, area);
    let panel = render_work_surface_overlays(frame, model, timeline_rect);
    if !model.shortcuts_open() {
        let bounds = Rect::new(area.x, area.y, area.width, timeline_rect.bottom() - area.y);
        let bounds = chrome::toast_around_panel(bounds, panel.unwrap_or_default(), Rect::default());
        let toast = chrome::render_toast(frame, model, bounds);
        overlays::fit_summary_header(frame, model, panel, toast);
        if !toast.is_empty() {
            model.reading_overlays.push(toast);
        }
        if let Some(field) = hovered_field.filter(|_| panel.is_none()) {
            let bounds = Rect::new(
                area.x,
                timeline_rect.y,
                area.width,
                area.bottom() - timeline_rect.y,
            );
            let tooltip = render_status_hover_tooltip(
                frame,
                model,
                field,
                bounds,
                field.rect.y..field.rect.bottom(),
                toast,
            );
            if !tooltip.is_empty() {
                model.reading_overlays.push(tooltip);
            }
        }
    }
    render_quit_confirmation(frame, model, area);
}
