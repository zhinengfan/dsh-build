//! Timeline and live tail rows, rail, and scrollbar.

use super::*;

#[cfg(test)]
use ratatui::style::Color;

/// (Grok `render_truncation_ellipsis`): in NoWrap the frame clips a
/// row at the viewport edge. Replace the last visible cell with `…` so the
/// reader can tell the logical line continues off-screen. Whole graphemes are
/// kept; a wide cluster that would straddle the marker is dropped, matching the
/// frame's own cell clipping. Rows that fit are returned untouched.
pub(crate) fn truncate_nowrap_line(line: Line<'static>, width: usize) -> Line<'static> {
    if width == 0 {
        return Line::default();
    }
    let total: usize = line
        .spans
        .iter()
        .map(|span| UnicodeWidthStr::width(span.content.as_ref()))
        .sum();
    if total <= width {
        return line;
    }
    let Line {
        spans: source_spans,
        style,
        alignment,
    } = line;
    let budget = width - 1;
    let mut spans = Vec::new();
    let mut used = 0usize;
    'outer: for span in source_spans {
        let span_style = span.style;
        let mut kept = String::new();
        for grapheme in span.content.graphemes(true) {
            let grapheme_width = UnicodeWidthStr::width(grapheme);
            if used + grapheme_width > budget {
                if !kept.is_empty() {
                    spans.push(Span::styled(kept, span_style));
                }
                break 'outer;
            }
            used += grapheme_width;
            kept.push_str(grapheme);
        }
        if !kept.is_empty() {
            spans.push(Span::styled(kept, span_style));
        }
    }
    spans.push(Span::styled("…", crate::theme::muted()));
    Line {
        spans,
        style,
        alignment,
    }
}

/// Follow (solid) vs reading (hatched) scrollbar thumb. Both use the same
/// bright-black foreground; the glyph is the color-independent state cue.
pub(crate) fn scrollbar_thumb_glyph(following: bool) -> &'static str {
    if following { "█" } else { "▓" }
}

/// Fullscreen 右缘滚动条（Grok render/scrollbar.rs 形态）。终端主题
/// 下轨道透出画布、滑块用 bright black；跟随/阅读态用滑块字形（`█`/`▓`）
/// 而非颜色区分，因为底色与滑块色由终端角色决定。几何公式（thumb 高度/
/// 位置）与点击逆映射共用 `ScrollbarState` 一处事实（click = exact inverse
/// of rendering）。Minimal 无滚动条（终端原生 scrollback，Grok minimal
/// `set_scrollbars_hidden` 同语义）。
pub fn render_fullscreen_scrollbar(
    frame: &mut crate::terminal::Frame<'_>,
    rect: Rect,
    state: crate::fullscreen::ScrollbarState,
    following: bool,
) {
    if rect.height == 0 || state.total <= state.viewport {
        return;
    }
    let palette = crate::theme::palette();
    // The terminal theme has no opaque track: the canvas shows through and
    // the bright-black thumb is the only painted scrollbar mark. Follow/read
    // state keeps a non-color cue in the thumb glyph, because both states use
    // the same terminal-role colors.
    let (track_style, thumb_style) = (
        Style::default().bg(palette.scrollbar_bg),
        Style::default()
            .fg(palette.scrollbar_fg)
            .bg(palette.scrollbar_bg),
    );
    let thumb_top = state.thumb_top(rect.height as usize);
    let thumb_height = state.thumb_height(rect.height as usize);
    let lines = (0..rect.height as usize)
        .map(|row| {
            if row >= thumb_top && row < thumb_top + thumb_height {
                Line::from(Span::styled(scrollbar_thumb_glyph(following), thumb_style))
            } else {
                Line::from(Span::styled(" ", track_style))
            }
        })
        .collect::<Vec<_>>();
    frame.render_widget(Paragraph::new(lines), rect);
}

/// two-column turn rail in the right gutter (pinned Grok
/// `views/timeline.rs`). Active/hover/idle only — the turn's real outcome stays
/// in the transcript/detail, not as a color code on the rail.
pub fn render_timeline_rail(
    frame: &mut crate::terminal::Frame<'_>,
    timeline_rect: Rect,
    rail: &TimelineRail,
    hover: Option<TimelineRailHit>,
    preview: Option<&str>,
) -> Rect {
    let palette = crate::theme::palette();
    let x = timeline_rect.x.saturating_add(rail.x);
    for (idx, turn) in rail.ticks.iter().enumerate() {
        let y = timeline_rect
            .y
            .saturating_add(rail.ticks_y)
            .saturating_add(idx as u16);
        if y >= timeline_rect.bottom() {
            break;
        }
        let is_active = rail.active == Some(*turn);
        let is_hover = hover == Some(TimelineRailHit::Tick(*turn));
        let (text, style) = if is_active {
            ("━━", Style::default().fg(palette.text_primary))
        } else if is_hover {
            ("──", Style::default().fg(palette.text_primary))
        } else {
            (" ─", Style::default().fg(palette.gray_dim))
        };
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(text, style))),
            Rect::new(x, y, 2, 1),
        );
    }
    let up_enabled = rail.up_target.is_some();
    let down_enabled = rail.down_target.is_some();
    let chevron_x = x.saturating_add(1);
    for (row, glyph, enabled, hit) in [
        (rail.up_y, "▴", up_enabled, TimelineRailHit::Up),
        (rail.down_y, "▾", down_enabled, TimelineRailHit::Down),
    ] {
        let y = timeline_rect.y.saturating_add(row);
        if y >= timeline_rect.bottom() {
            continue;
        }
        let style = if !enabled {
            Style::default().fg(palette.gray_dim)
        } else if hover == Some(hit) {
            Style::default().fg(palette.text_primary)
        } else {
            crate::theme::muted()
        };
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(glyph, style))),
            Rect::new(chevron_x, y, 1, 1),
        );
    }
    let Some(TimelineRailHit::Tick(turn)) = hover else {
        return Rect::default();
    };
    let Some(preview) = preview else {
        return Rect::default();
    };
    let Some(idx) = rail.ticks.iter().position(|candidate| *candidate == turn) else {
        return Rect::default();
    };
    render_rail_hover_popup(frame, timeline_rect, rail, idx, preview)
}

/// Pre-wrapped rows of the tail lines at `width` (the same CJK-safe
/// `wrap_line` the committed blocks use). One logical line may produce
/// several rows; `width == 0` leaves lines unwrapped.
pub(crate) fn wrapped_rows(lines: &[Line<'static>], width: usize) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    for line in lines {
        out.extend(wrap_line(line, width));
    }
    out
}

/// Tail of the live viewport: thinking (collapsed/expanded), assistant text,
/// running tools and the pending approval prompt, scrolled so the newest lines
/// are visible.
///
/// The visible window is sliced from the PRE-WRAPPED rows (CJK-safe
/// `wrap_line`) and drawn as one plain paragraph — no ratatui scroll offset,
/// so wide characters never cross row boundaries in the buffer. The window
/// always follows the NEWEST rows: committed content lives in the terminal's
/// native scrollback (read with the terminal's own wheel), and the live
/// region only holds streaming content (settle-commit decision).
pub(crate) fn render_live_tail(
    frame: &mut crate::terminal::Frame<'_>,
    rect: Rect,
    model: &mut TimelineModel,
    draft_empty: bool,
) {
    if rect.height == 0 {
        return;
    }
    if model.has_pending_questions() {
        let lines =
            model.bounded_blocking_lines(rect.width as usize, rect.height as usize, draft_empty);
        frame.render_widget(Paragraph::new(lines), rect);
        return;
    }
    // an expanded approval body is read through the same bounded
    // card window as Fullscreen. The generic live tail below deliberately
    // follows its newest rows, which would make a long argument's head
    // unreachable in Minimal; the window pins the decisions and exposes the
    // head/tail range + scroll keys instead. Collapsed cards keep the normal
    // tail (the small preview is readable where it is). Bottom-align the
    // window because the live region may be taller than the card.
    let expanded_approval = model
        .approvals
        .front()
        .is_some_and(|approval| approval.expanded);
    if expanded_approval {
        let height = rect.height as usize;
        let lines = model.bounded_blocking_lines(rect.width as usize, height, draft_empty);
        let pad = height.saturating_sub(lines.len());
        let mut rows = Vec::with_capacity(height.max(lines.len()));
        rows.extend((0..pad).map(|_| Line::from("")));
        rows.extend(lines);
        frame.render_widget(Paragraph::new(rows), rect);
        return;
    }
    let tail = model.live_tail_with_width(rect.width as usize, draft_empty);
    if tail.is_empty() {
        if model.sheet_to_render().is_some() {
            return;
        }
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled("·", crate::theme::muted()))),
            rect,
        );
        return;
    }
    let width = rect.width as usize;
    let lines: Vec<Line<'static>> = tail
        .iter()
        .flat_map(|(_, block)| block.iter().cloned())
        .collect();
    let rows = wrapped_rows(&lines, width);
    let total = rows.len();
    // Bottom-following window: the newest `rect.height` rows.
    let start = total.saturating_sub(rect.height as usize);
    let mut visible: Vec<Line<'static>> = Vec::with_capacity(rect.height as usize);
    for y in 0..rect.height {
        let src = start + y as usize;
        if src < total {
            visible.push(rows[src].clone());
        }
    }
    frame.render_widget(Paragraph::new(visible), rect);
}

/// Paint from the viewport's body width and rail geometry. The viewer is
/// drawn over the timeline with its own reading geometry.
pub(super) fn render_fullscreen_timeline(
    frame: &mut crate::terminal::Frame<'_>,
    model: &mut TimelineModel,
    textarea: &TextArea,
    timeline_rect: Rect,
    card_visible: bool,
) {
    model
        .presentation_mut()
        .set_timeline_rect(Some(timeline_rect));
    let waits = model.approval_waits(card_visible);
    let timeline_active = !model.card_keyboard()
        && !model
            .presentation()
            .viewer()
            .is_some_and(|v| v.uses_work_surface());
    let error_shortcut = !model.modal_overlay_open()
        && (crate::tui::timeline_reflow_open(model)
            || crate::tui::composer_error_shortcut_available(model, textarea));
    let viewport = model.presentation_mut().live_viewport(
        timeline_rect.width,
        timeline_rect.height,
        &waits,
        timeline_active,
        error_shortcut,
    );
    let content_width = viewport.content_width;

    // The timeline always renders; the Block Viewer is a centered
    // modal OVERLAY so the surrounding context stays visible.
    // 空会话首帧渲染品牌 hero（居中 logo + 版本
    // 徽章 + cwd）——内容到达后 presentation 非空，hero 被时间线取代
    // （Minimal 以 print-once 提交块承担 insert_before 自然上移语义，
    // Fullscreen 空 viewport 无内容可上移，以「首帧即品牌」等价呈现）。
    if model.presentation.nodes().is_empty() && model.brand_cwd().is_some() {
        let hero = brand_hero_lines(
            content_width as usize,
            model.brand_cwd().map(|c| c.as_str()),
        );
        let hero: Vec<Line<'static>> = hero
            .into_iter()
            .take(timeline_rect.height as usize)
            .collect();
        let vpad = (timeline_rect.height as usize / 2).saturating_sub(hero.len() / 2);
        let mut rows: Vec<Line<'static>> = vec![Line::from(""); vpad];
        rows.extend(hero);
        frame.render_widget(
            Paragraph::new(rows),
            Rect::new(
                timeline_rect.x,
                timeline_rect.y,
                content_width,
                timeline_rect.height,
            ),
        );
    } else {
        frame.render_widget(
            Paragraph::new(viewport.rows).wrap(Wrap { trim: false }),
            Rect::new(
                timeline_rect.x,
                timeline_rect.y,
                content_width,
                timeline_rect.height,
            ),
        );
    }
    model.reading_overlays.clear();
    if let Some(rail) = &viewport.rail {
        let popup = render_timeline_rail(
            frame,
            timeline_rect,
            rail,
            model.presentation().rail_hover(),
            model.presentation().hover_preview(),
        );
        if !popup.is_empty() {
            model.reading_overlays.push(popup);
        }
    } else {
        render_fullscreen_scrollbar(
            frame,
            Rect::new(
                timeline_rect.right().saturating_sub(1),
                timeline_rect.y,
                1,
                timeline_rect.height,
            ),
            viewport.scrollbar,
            model.presentation().follow(),
        );
    }
    if model
        .presentation
        .viewer()
        .is_some_and(|reader| !reader.uses_work_surface())
        && !model.reading_plan()
    {
        let modal_layout = crate::render::sheet::DocDialog::reader_layout(timeline_rect);
        let content_w = modal_layout.body.width.max(2) as usize;
        let content_h = modal_layout.body.height.max(1) as usize;
        // The reader's layout already soft-wraps every row; the
        // Paragraph must not wrap again or selection fill/search byte
        // ranges would drift from the painted cells.
        let lines = model.reader_lines(content_w, content_h);
        crate::render::sheet::DocDialog::paint_reader(frame, &modal_layout, lines);
        model.presentation_mut().set_reader_layout(modal_layout);
    }
}

#[cfg(test)]
mod nowrap_tests {
    use super::*;

    #[test]
    fn truncate_nowrap_line_marks_only_rows_that_overflow() {
        let fits = Line::from("fits");
        assert_eq!(
            truncate_nowrap_line(fits.clone(), 4).to_string(),
            fits.to_string()
        );
        let clipped = Line::from(vec![
            Span::raw("abc"),
            Span::styled("defgh", Style::default().fg(Color::Red)),
        ]);
        let marked = truncate_nowrap_line(clipped, 5);
        assert_eq!(marked.to_string(), "abcd…");
        assert_eq!(marked.spans.last().unwrap().content.as_ref(), "…");
    }

    #[test]
    fn truncate_nowrap_line_never_splits_a_wide_cluster() {
        let line = Line::from("a界bc");
        // Two display cells (`a` plus one cell of the marker budget) fit
        // before the ellipsis; the CJK cluster would straddle and is dropped
        // whole.
        let marked = truncate_nowrap_line(line, 3);
        assert_eq!(marked.to_string(), "a…");
    }
}

#[cfg(test)]
mod scrollbar_thumb_tests {
    use super::*;

    #[test]
    fn follow_and_reading_states_have_a_non_color_cue() {
        assert_ne!(scrollbar_thumb_glyph(true), scrollbar_thumb_glyph(false));
    }
}
