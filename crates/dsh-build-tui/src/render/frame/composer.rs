//! Composer and whale-tail painting, including terminal cell restoration.

use super::*;
use crate::status_hover::{StatusSlot, VisibleStatusField};

/// Render the composer chrome (目标规格 + 主界面切片) into
/// `block_area`: rounded border, horizontal padding, the `❯ ` prefix,
/// placeholder, and the bottom-border info row. The compact baseline is
/// border + edit row + border (3 rows); multiline drafts grow the edit area.
/// The top border row carries the running activity/timer label and the one-row
/// whale-tail anchor, so running state never takes an extra row and never
/// touches the edit rows. The textarea is inset by padding + prefix on every
/// row.
///
/// Returns the inner textarea rect for the caller's cursor positioning.
pub fn render_composer_block(
    frame: &mut crate::terminal::Frame<'_>,
    model: &mut TimelineModel,
    textarea: &TextArea,
    textarea_state: &mut TextAreaState,
    block_area: Rect,
    focused: bool,
) -> Rect {
    let composer =
        paint_composer_block(frame, model, textarea, textarea_state, block_area, focused);
    declare_workspace(
        frame,
        model,
        frame.area(),
        composer.status_fields.iter().copied(),
        composer.parked_pill_rect,
    );
    composer.textarea
}

pub(super) struct PaintedComposer {
    pub(super) textarea: Rect,
    pub(super) bare_separator: Option<Rect>,
    pub(super) status_fields: Vec<VisibleStatusField>,
    pub(super) parked_pill_rect: Option<Rect>,
}

pub(super) fn paint_composer_block(
    frame: &mut crate::terminal::Frame<'_>,
    model: &mut TimelineModel,
    textarea: &TextArea,
    textarea_state: &mut TextAreaState,
    block_area: Rect,
    focused: bool,
) -> PaintedComposer {
    let base_area = frame.area();
    let block_area = block_area.intersection(base_area);
    model.composer_block_rect.set(Some(block_area));
    let p = crate::theme::palette();
    let blocked =
        model.waiting_for_user() || model.status == crate::tui::AgentStatus::WaitingApproval;
    let visible_run = model.turn_status_visible();
    let (border_style, prompt_style) = crate::theme::composer_chrome(focused);
    // 阶段 1：去左右与下边框，仅保留顶部 1 根水平细分割线。
    if block_area.width > 0 && block_area.height > 0 {
        frame.buffer_mut().set_string(
            block_area.x,
            block_area.y,
            "─".repeat(block_area.width as usize),
            border_style,
        );
    }
    let single_line_44x7 = block_area.height == 2;
    let inner = Rect {
        x: block_area.x,
        y: block_area.y.saturating_add(1),
        width: block_area.width,
        height: block_area
            .height
            .saturating_sub(if single_line_44x7 { 1 } else { 2 }),
    };
    if inner.width < 3 || inner.height == 0 {
        // Degenerate composer: no typeable surface — stale mouse targeting
        // must not survive.
        model.composer_ta_rect.set(None);
        model.composer_block_rect.set(None);
        return PaintedComposer {
            textarea: inner,
            bare_separator: None,
            status_fields: Vec::new(),
            parked_pill_rect: None,
        };
    }
    let hpad = composer_hpad(block_area.width).min(inner.width.saturating_sub(3) / 2);
    // Same vertical seam as `composer_rows_bounded`: the natural block is
    let edit_y = inner.y;
    let edit_h = inner.height;
    let mut inline_badge_w = 0u16;
    let mut inline_parked_rect = None;
    if single_line_44x7 {
        if model.approval_parked && !model.question_focused() {
            let badge = tw!(k::PARKED_APPROVAL_PILL_SHORT, "n" => model.approvals.len());
            let bw = UnicodeWidthStr::width(badge.as_str()) as u16;
            if inner.width > hpad * 2 + COMPOSER_PROMPT_COLS + bw + 2 {
                let bx = inner.x.saturating_add(hpad);
                frame.buffer_mut().set_string(
                    bx,
                    edit_y,
                    badge,
                    Style::default().fg(p.warning).add_modifier(Modifier::BOLD),
                );
                inline_parked_rect = Some(Rect::new(bx, edit_y, bw, 1));
                inline_badge_w = bw + 1;
            }
        } else if visible_run {
            let spinner = crate::theme::glyph(|g| &g.spinner);
            let badge = match model.turn_elapsed_display() {
                Some(elapsed) => format!("{spinner}{}s", elapsed.as_secs()),
                None => spinner.to_string(),
            };
            let bw = UnicodeWidthStr::width(badge.as_str()) as u16;
            if inner.width > hpad * 2 + COMPOSER_PROMPT_COLS + bw + 2 {
                let bx = inner.x.saturating_add(hpad);
                frame.buffer_mut().set_string(
                    bx,
                    edit_y,
                    &badge,
                    Style::default().fg(p.accent_focus),
                );
                inline_badge_w = bw + 1;
            }
        }
    }
    let text_x = inner
        .x
        .saturating_add(hpad)
        .saturating_add(inline_badge_w)
        .saturating_add(COMPOSER_PROMPT_COLS);
    let text_w = inner
        .width
        .saturating_sub(hpad * 2)
        .saturating_sub(inline_badge_w)
        .saturating_sub(COMPOSER_PROMPT_COLS)
        .max(1);
    // `❯ ` prefix on the first edit row.
    frame
        .buffer_mut()
        // 窄字符集降级 ❯→>（theme 单表；占位列宽不变）。
        .set_string(
            inner.x.saturating_add(hpad).saturating_add(inline_badge_w),
            edit_y,
            format!("{} ", crate::theme::glyph(|g| &g.prompt_arrow)),
            prompt_style,
        );
    let ta = Rect {
        x: text_x,
        y: edit_y,
        width: text_w,
        height: edit_h,
    };
    // The draft itself (inset by padding + prefix on every row).
    // `StatefulWidgetRef` is implemented for `&TextArea`, so the receiver must
    // be a `&&TextArea`.
    StatefulWidgetRef::render_ref(&textarea, ta, frame.buffer_mut(), textarea_state);
    // slash 补全 ghost —— 菜单选中行命令名去掉已输入前
    // 缀的灰色余段，渲染在光标处（Grok inline ghost 渲染同形；Tab 采纳 =
    // 既有菜单补全，ghost 只是可见把手）。
    if let Some(ghost) = model.slash_ghost(textarea.text())
        && textarea.cursor() == textarea.text().len()
        && let Some((cx, cy)) = textarea.cursor_pos_with_state(ta, *textarea_state)
    {
        let budget = (ta.x + ta.width).saturating_sub(cx) as usize;
        let (text, _) = truncate_prefix(&ghost, budget.max(1));
        if !text.is_empty() {
            frame
                .buffer_mut()
                .set_string(cx, cy, text, crate::theme::muted());
        }
    }
    // Placeholder while the draft is empty（§3d：dsh 中文文案，灰阶同档）。
    if textarea.text().is_empty() {
        let placeholder = if model.released_notice().is_some() {
            tr(k::COMPOSER_RELEASED)
        } else if model.card_keyboard() {
            tr(k::CARD_ACTIVE)
        } else if model.blocking_parked()
            && (model.has_pending_approval() || !model.questions.is_empty())
        {
            tr(k::CARD_PARKED)
        } else if model.queue_editing().is_none() && model.has_draft_stash() {
            tr(k::COMPOSER_STASH_PLACEHOLDER)
        } else if model.agent_busy() && !model.foreground_shell_running() {
            let hint = chrome::fitted_hint(
                ta.width,
                k::COMPOSER_BUSY_PLACEHOLDER,
                k::COMPOSER_BUSY_PLACEHOLDER_SHORT,
            );
            if UnicodeWidthStr::width(hint) <= usize::from(ta.width) {
                hint
            } else {
                tr(k::COMPOSER_PLACEHOLDER)
            }
        } else {
            tr(k::COMPOSER_PLACEHOLDER)
        };
        let (text, _) = truncate_prefix(placeholder, ta.width as usize);
        if !text.is_empty() {
            frame
                .buffer_mut()
                .set_string(ta.x, ta.y, text, crate::theme::muted());
        }
    }

    // 鲸尾与运行文字是一个整体：先确定文字行真的会画出来，再用同一个决定放
    // 图/画字符。状态配置关掉、进入弹层、宽度不够或标签放不下时两者一起消
    // 失；图像只压在上边框行，绝不进入编辑行，所以不会遮住输入文字或光标。
    // Plan / Team 徽章固定嵌在顶部分隔线右侧，运行态与空闲态位置一致。
    let frame_index = model.whale.frame_index_with_pause(
        visible_run,
        blocked || model.presentation().retrying().is_some(),
        model.turn_started_at(),
    );
    let overlay = composer_overlay_blocks_graphics(model, block_area, base_area);
    let label = composer_pair_line_width(model, block_area.width, block_area.height, overlay)
        .and_then(|line_w| {
            model
                .composer_run_line(line_w as usize, border_style)
                .map(|line| (line_w, line))
        });

    let plan_label = model.plan_status_label();
    let team_label = model
        .team_panel
        .as_ref()
        .and_then(|panel| panel.footer_label());
    let mut team_rect = Rect::default();
    let mut top_mode_painted = false;
    if block_area.height >= 3 {
        let mut mode_spans: Vec<Span<'static>> = Vec::new();
        let mut badges_w = 0usize;
        let mut team_rel_x = 0usize;
        if let Some(plan) = plan_label {
            let w = UnicodeWidthStr::width(plan);
            mode_spans.push(Span::styled(plan, Style::default().fg(p.accent_info)));
            badges_w += w;
        }
        if let Some(team) = team_label {
            if !mode_spans.is_empty() {
                mode_spans.push(Span::styled(" · ", crate::theme::muted()));
                badges_w += 3;
            }
            team_rel_x = 1 + badges_w;
            badges_w += UnicodeWidthStr::width(team);
            mode_spans.push(Span::styled(team, Style::default().fg(p.prompt_arrow)));
        }
        if badges_w > 0 && usize::from(block_area.width) >= badges_w + 4 {
            let block_w = (badges_w + 2) as u16;
            let mode_x = block_area.x + block_area.width - 1 - block_w;
            let mut spans = Vec::with_capacity(mode_spans.len() + 2);
            spans.push(Span::raw(" "));
            spans.extend(mode_spans);
            spans.push(Span::raw(" "));
            let mode_line = Line::from(spans);
            frame
                .buffer_mut()
                .set_line(mode_x, block_area.y, &mode_line, block_w);
            if let Some(team) = team_label {
                team_rect = Rect::new(
                    mode_x + team_rel_x as u16,
                    block_area.y,
                    UnicodeWidthStr::width(team) as u16,
                    1,
                );
            }
            top_mode_painted = true;
        }
    }

    // The label and whale share the separator, including the separate image layer.
    let bare_separator = (label.is_none() && !top_mode_painted).then_some(Rect::new(
        block_area.x,
        block_area.y,
        block_area.width,
        1,
    ));
    let tail_cols = if label.is_some() {
        model.whale.cols()
    } else {
        0
    };
    // Both channels share this one visibility decision: no label line means no
    // image/cells either (the turn timer alone is not a running-status label).
    if let (Some(index), Some(_)) = (frame_index, label.as_ref()) {
        if model.whale.graphics() {
            let x = block_area.x + 1;
            let y = block_area.y;
            model.whale.place_at(x, y, index);
            // Keep the real border in the buffer for restoration. The image
            // sync writes these cells together with the placement, so a
            // border focus change cannot erase Orca's image markers.
            for col in x..x + tail_cols {
                frame.buffer_mut()[(col, y)].set_diff_option(ratatui::buffer::CellDiffOption::Skip);
            }
        } else {
            let mono = crate::theme::color_support() == crate::theme::ColorSupport::Mono;
            let rows = model.whale.cells_for(index, mono);
            let style = if blocked {
                Style::default().fg(p.warning)
            } else if mono {
                crate::theme::focus()
            } else {
                Style::default().fg(p.accent_whale)
            };
            for (offset, row) in rows.iter().enumerate() {
                frame.buffer_mut().set_string(
                    block_area.x.saturating_add(1),
                    block_area.y.saturating_add(offset as u16),
                    *row,
                    style,
                );
            }
        }
    }
    if let Some((line_w, line)) = label {
        let label_x = block_area
            .x
            .saturating_add(1)
            .saturating_add(tail_cols.saturating_add(1));
        frame
            .buffer_mut()
            .set_line(label_x, block_area.y, &line, line_w);
    }

    // 阶段 1：无边框底部信息尾行
    // 左下角：挂起审批胶囊（Plan / Team 已固定到顶部分隔线右侧）
    // 右下角：低干扰常驻状态（[权限] · [非默认 Preset] · 模型 · Effort · ctx）
    let pad = hpad.min(block_area.width / 4) as usize;
    let row_w = (block_area.width as usize).saturating_sub(pad * 2);
    let bottom_y = block_area.y + block_area.height.saturating_sub(1);
    let mut left_spans: Vec<Span<'static>> = Vec::new();
    let mut left_w = 0usize;
    let mut parked_pill_rect = inline_parked_rect;
    if block_area.height >= 3 && row_w > 0 && model.approval_parked && !model.question_focused() {
        let full = tw!(k::PARKED_APPROVAL_PILL, "n" => model.approvals.len());
        let short = tw!(k::PARKED_APPROVAL_PILL_SHORT, "n" => model.approvals.len());
        let pill = if base_area.height > 8 && UnicodeWidthStr::width(full.as_str()) <= row_w {
            full
        } else {
            short
        };
        let w = UnicodeWidthStr::width(pill.as_str());
        if w <= row_w {
            let px = block_area.x + pad as u16;
            parked_pill_rect = Some(Rect::new(px, bottom_y, w as u16, 1));
            left_spans.push(Span::styled(
                pill,
                Style::default().fg(p.warning).add_modifier(Modifier::BOLD),
            ));
            left_w += w;
        }
        if !left_spans.is_empty() {
            let left_line = Line::from(left_spans);
            frame.buffer_mut().set_line(
                block_area.x + pad as u16,
                bottom_y,
                &left_line,
                left_w as u16,
            );
        }
    }
    if let Some(panel) = &mut model.team_panel {
        panel.set_footer_hit(team_rect);
    }
    let right_budget = if left_w > 0 {
        row_w.saturating_sub(left_w + 2)
    } else {
        row_w
    };
    let (info, mut status_fields) = model.composer_info_layout(right_budget);
    if !info.is_empty() && block_area.height >= 3 {
        let line = Line::from(info);
        let text_w = line.width();
        let x = block_area.x + pad as u16 + row_w.saturating_sub(text_w) as u16;
        frame
            .buffer_mut()
            .set_line(x, bottom_y, &line, text_w as u16);
        for field in &mut status_fields {
            field.rect.x += x;
            field.rect.y = bottom_y;
        }
    }
    // publish this frame's textarea rect for the mouse
    // router (render writes, the event loop reads).
    model.composer_ta_rect.set(Some(ta));
    PaintedComposer {
        textarea: ta,
        bare_separator,
        status_fields,
        parked_pill_rect,
    }
}

pub(super) fn declare_workspace(
    frame: &mut crate::terminal::Frame<'_>,
    model: &mut TimelineModel,
    area: Rect,
    status_fields: impl Iterator<Item = VisibleStatusField> + Clone,
    parked_pill_rect: Option<Rect>,
) -> Option<VisibleStatusField> {
    use crate::tui::ui_runtime::{UiIntent, UiLeaf, UiSurface};

    if model.card_hidden() {
        model
            .sheet
            .runtime
            .hidden(frame.buffer_mut(), area, UiSurface::Card);
        return None;
    }
    let composer = model.composer_ta_rect().filter(|_| {
        !model.modal_overlay_open()
            && !model.card_keyboard()
            && model.presentation().viewer().is_none()
    });
    let queue = model
        .queue_mouse_enabled()
        .then_some(&model.submission_queue);
    let blocked = model.quit_blocked();
    let preset_open = !blocked && !model.input_lock_alive();
    let status_enabled = model.screen_mode() == ScreenMode::Fullscreen && !blocked;
    let surface = if model.card_keyboard() {
        UiSurface::Card
    } else {
        UiSurface::Workspace
    };
    let approval = model
        .approvals
        .get(model.approval_focus)
        .filter(|_| surface == UiSurface::Card && !model.question_focused());
    let team = model.team_panel.as_ref().filter(|team| !team.is_open());
    model
        .sheet
        .runtime
        .workspace(frame.buffer_mut(), area, composer, surface, |ctx| {
            if let Some(queue) = queue {
                queue.declare_rows(ctx);
            }
            if let Some(team) = team {
                team.declare_breadcrumb(ctx);
            }
            if let Some(card) = approval {
                for (i, (rect, key)) in card.buttons.iter().enumerate() {
                    UiLeaf::click(UiIntent::Approval(card.binding.request_id.clone(), *key))
                        .declare(ctx, format!("approval-{i}"), *rect);
                }
            }
            if let Some(rect) = parked_pill_rect {
                UiLeaf::click(UiIntent::RestoreParkedCard).declare(ctx, "parked-approval", rect);
            }
            for field in status_fields.clone() {
                let preset_click = preset_open
                    && field.slot == StatusSlot::ComposerFooter
                    && field.item == "agentPreset";
                let leaf = if preset_click {
                    UiLeaf::click(UiIntent::OpenPreset)
                } else {
                    UiLeaf::default()
                };
                let leaf = if status_enabled {
                    leaf.on_motion(UiIntent::StatusHover(field))
                } else {
                    leaf
                };
                if status_enabled || preset_click {
                    let slot = match field.slot {
                        StatusSlot::Statusline => "statusline",
                        StatusSlot::ComposerFooter => "composer-footer",
                    };
                    leaf.declare(ctx, format!("{slot}:{}", field.item), field.rect);
                }
            }
        });
    model.refresh_workspace_hover()
}

/// Re-emit the cells that the previous whale image occupied before `sync`
/// removes or moves it. Kitty images are an out-of-band layer: deleting the
/// image (or its placement) leaves the text cell grid untouched, and terminals
/// that attach an image marker to each covered cell (Orca's xterm image addon)
/// draw a checkerboard placeholder for markers whose image data is gone. The
/// kitty image cells are the composer's top border, so this writes the same
/// border cells the diff engine already has; no visual change, only a
/// terminal-side marker cleanup.
pub(super) fn previous_image_cells(
    model: &TimelineModel,
    buffer: &ratatui::buffer::Buffer,
) -> Vec<(u16, u16, Cell)> {
    let Some((x, y, cols)) = model.whale.cells_to_repaint() else {
        return Vec::new();
    };
    region_cells(buffer, x, y, cols)
}

/// Cells to write back for a `cols`-wide, [`TAIL_ROWS`]-tall region at
/// `(x, y)`, in terminal-write order.
///
/// A wide glyph occupies its leading cell plus continuation cells whose
/// content is a reset space placeholder. Replaying a continuation cell as an
/// ordinary space would make the terminal advance one column past the glyph
/// and overwrite the next character (the terminal diff never sends them, which
/// is why `diff_large` skips `symbol().width() - 1` cells). This walks the
/// region by display width: when the region starts inside a wide glyph the
/// walk backs up to its leading cell, and only leading cells are returned.
/// Writing the leading glyph re-creates both halves, which also replaces the
/// continuation cell (and its image marker) with a fresh one.
pub(super) fn region_cells(
    buffer: &ratatui::buffer::Buffer,
    x: u16,
    y: u16,
    cols: u16,
) -> Vec<(u16, u16, Cell)> {
    let area = buffer.area;
    let right = x.saturating_add(cols).min(area.right());
    // The anchor is an absolute screen coordinate from an older frame; after
    // a resize it can sit outside the current frame buffer (Minimal's viewport
    // is a bottom-anchored window), and cells there cannot be read back from
    // this buffer. Only rewrite the overlap.
    let top = y.max(area.top());
    let bottom = y.saturating_add(TAIL_ROWS).min(area.bottom());
    if x >= right || top >= bottom {
        return Vec::new();
    }
    (top..bottom)
        .flat_map(|row| {
            let mut col = x.max(area.left()).min(area.right());
            // Back up to the leading cell of the wide glyph covering `col`.
            while col > area.left() {
                let previous = col - 1;
                let width = buffer[(previous, row)].symbol().width() as u16;
                if width > 1 && previous.saturating_add(width) > col {
                    col = previous;
                } else {
                    break;
                }
            }
            let mut cells = Vec::new();
            while col < right {
                let cell = buffer[(col, row)].clone();
                let width = (cell.symbol().width() as u16).max(1);
                cells.push((col, row, cell));
                col = col.saturating_add(width);
            }
            cells
        })
        .collect()
}

/// Write the snapshot back through the backend so the terminal cell grid (and
/// any image marker attached to it) is authoritative again, then restore the
/// app caret: cell writes move the hardware cursor.
pub(super) fn repaint_cells<B: Backend<Error = io::Error>>(
    backend: &mut B,
    cells: &[(u16, u16, Cell)],
    cursor: Option<Position>,
) -> io::Result<()> {
    if cells.is_empty() {
        return Ok(());
    }
    backend.draw(cells.iter().map(|(x, y, cell)| (*x, *y, cell)))?;
    if let Some(cursor) = cursor {
        backend.set_cursor_position(cursor)?;
    }
    Ok(())
}

/// Clear the divider stroke under the image with the finished frame's
/// backgrounds. The buffer still holds the divider for footprint restoration.
fn cut_border_under_whale<B: Backend<Error = io::Error>>(
    backend: &mut B,
    anchor_cells: &[(u16, u16, Cell)],
    cursor: Option<Position>,
) -> io::Result<()> {
    let blanks: Vec<_> = anchor_cells
        .iter()
        .map(|(x, y, cell)| {
            let mut blank = Cell::default();
            blank.bg = cell.bg;
            (*x, *y, blank)
        })
        .collect();
    repaint_cells(backend, &blanks, cursor)
}

/// Flush the kitty image layer and fall back to honest character cells when the
/// backend reports an observable write/flush failure. A successful PTY write is
/// still not proof that any viewer rendered the image, so this never treats
/// silence (`q=2`) as success or as a per-viewer verdict. We intentionally do
/// not send a kitty ack/DA1 probe: crossterm has no APC event surface, so the
/// reply would be parsed as Alt+`_`/characters and pollute typing/IME/mouse
/// input; with the shared PTY broadcast one viewer's answer cannot attribute
/// another viewer's failure anyway.
pub(super) fn sync_whale_with_fallback<B: Backend<Error = io::Error> + std::io::Write>(
    model: &mut TimelineModel,
    backend: &mut B,
    cursor: Option<Position>,
    anchor_cells: &[(u16, u16, Cell)],
) {
    // Cut the border only on a frame that will (re)place the image, so the
    // placement re-marks the blanked cells; a steady frame leaves both alone.
    let cut = if model.whale.placement_pending() {
        cut_border_under_whale(backend, anchor_cells, cursor)
    } else {
        Ok(())
    };
    if cut.is_ok() && model.whale.sync(backend, cursor).is_ok() {
        return;
    }
    // The failed sync may already have delivered this frame's placement (the
    // error can come from a later write or flush), and `fallback_to_cells`
    // clears the anchor, so nothing would repaint those cells afterwards.
    // Repaint them now, before the data delete below, so a partial write can
    // never leave an orphan marker behind.
    let _ = repaint_cells(backend, anchor_cells, cursor);
    // Best-effort cleanup of whatever image bytes/placements may have reached
    // the terminal; if this also fails, the exit backstop still owns cleanup.
    let _ = model.whale.teardown(backend);
    model.whale.fallback_to_cells();
}

pub(super) fn render_completion_menu(
    frame: &mut crate::terminal::Frame<'_>,
    model: &TimelineModel,
    rect: Rect,
    max_rows: usize,
) {
    frame.render_widget(
        Paragraph::new(model.completion_menu_lines(rect.width as usize, max_rows)),
        rect,
    );
}

#[cfg(test)]
mod image_cell_repaint_tests {
    use super::*;
    use ratatui::buffer::Buffer;

    #[test]
    fn region_cells_never_emit_wide_glyph_continuation_cells() {
        let mut buffer = Buffer::empty(Rect::new(0, 0, 20, 3));
        buffer.set_string(0, 1, "中文字符", Style::default());
        assert_eq!(
            UnicodeWidthStr::width(buffer[(0, 1)].symbol()),
            2,
            "precondition: 中 is a wide glyph at x=0"
        );
        assert_eq!(
            buffer[(1, 1)].symbol(),
            " ",
            "precondition: its continuation cell is the reset space placeholder"
        );

        let inside = region_cells(&buffer, 0, 1, 2);
        assert_eq!(
            inside
                .iter()
                .map(|(x, _, cell)| (*x, cell.symbol().to_string()))
                .collect::<Vec<_>>(),
            vec![(0, "中".to_string())],
            "a wide glyph is written once; its continuation is not replayed"
        );

        let straddling = region_cells(&buffer, 1, 1, 2);
        assert_eq!(
            straddling
                .iter()
                .map(|(x, _, cell)| (*x, cell.symbol().to_string()))
                .collect::<Vec<_>>(),
            vec![(0, "中".to_string()), (2, "文".to_string())],
            "a region starting inside a wide glyph expands to its leading cell \
             and skips the continuation"
        );
        let mut covered_until = 0u16;
        for (x, _, cell) in &straddling {
            assert!(
                *x >= covered_until,
                "a written cell never lands inside the previous wide glyph"
            );
            covered_until = x.saturating_add(UnicodeWidthStr::width(cell.symbol()) as u16);
        }
    }

    #[test]
    fn region_cells_clamp_to_the_current_frame_buffer() {
        let buffer = Buffer::empty(Rect::new(0, 10, 20, 4));
        assert!(
            region_cells(&buffer, 1, 2, 2).is_empty(),
            "an old anchor above the current viewport cannot be repainted from \
             this buffer"
        );
        assert!(!region_cells(&buffer, 1, 11, 2).is_empty());
    }
}
