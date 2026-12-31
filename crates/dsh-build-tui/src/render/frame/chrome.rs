//! Notices, shortcuts, hover previews, and welcome chrome.

use super::*;
use crate::tui::HintOutcome;

const TOAST_WIDTH: u16 = 42;
const TOAST_RIGHT_INSET: u16 = 2;
const TOAST_MAX_ROWS: u16 = 7;
const PREFIX: u16 = 2;
const BORDER_COLS: u16 = 4;
const MIN_TEXT_COLS: u16 = 2;
const PADDED_MIN_WIDTH: u16 = PREFIX + BORDER_COLS + MIN_TEXT_COLS;

fn toast_width_and_inset(available: u16) -> (u16, u16) {
    let inset = TOAST_RIGHT_INSET.min(available.saturating_sub(PADDED_MIN_WIDTH));
    (TOAST_WIDTH.min(available - inset), inset)
}

fn toast_title_width(width: u16) -> u16 {
    width.saturating_sub(PREFIX + BORDER_COLS * u16::from(width >= PADDED_MIN_WIDTH))
}

fn toast_around_status(area: Rect, status: Rect, title: &str) -> Rect {
    let status = area.intersection(status);
    if status.is_empty() {
        return area;
    }
    let right = area.right() - status.right();
    let above = status.y - area.y;
    let title_width = ratcn::text_width::display_width_u16(title.trim_matches(' '));
    let short_title_fits_above = !title.contains('\n')
        && title_width <= toast_title_width(toast_width_and_inset(area.width).0);
    let title_wraps_beside = title_width > toast_title_width(toast_width_and_inset(right).0);
    if above > 0 && (right < PADDED_MIN_WIDTH || (short_title_fits_above && title_wraps_beside)) {
        Rect::new(area.x, area.y, area.width, above)
    } else {
        Rect::new(status.right(), area.y, right, area.height)
    }
}

pub(super) fn toast_around_panel(area: Rect, panel: Rect, title: Rect) -> Rect {
    let panel = area.intersection(panel);
    if panel.is_empty() {
        return area;
    }
    let above = panel.y - area.y;
    let right = area.right() - panel.right();
    if above <= TOAST_MAX_ROWS && right >= TOAST_WIDTH + TOAST_RIGHT_INSET {
        Rect::new(panel.right(), area.y, right, area.height)
    } else if above > 0 {
        Rect::new(area.x, area.y, area.width, above)
    } else if right >= PADDED_MIN_WIDTH {
        Rect::new(panel.right(), area.y, right, area.height)
    } else if panel.bottom() < area.bottom() {
        Rect::new(
            area.x,
            panel.bottom(),
            area.width,
            area.bottom() - panel.bottom(),
        )
    } else {
        let start = if title.is_empty() {
            area.x + area.width / 2
        } else {
            title.right().saturating_add(1).clamp(area.x, area.right())
        };
        Rect::new(start, area.y, area.right() - start, 1)
    }
}

pub(super) fn render_toast(
    frame: &mut crate::terminal::Frame<'_>,
    model: &mut TimelineModel,
    bounds: Rect,
) -> Rect {
    render_toast_with_separator(frame, model, bounds, Rect::default(), None)
}

pub(super) fn render_toast_with_separator(
    frame: &mut crate::terminal::Frame<'_>,
    model: &mut TimelineModel,
    bounds: Rect,
    status: Rect,
    separator: Option<Rect>,
) -> Rect {
    use ratatui::symbols::border;
    use ratatui::widgets::Padding;

    let help = model.result_help_source();
    let is_loading = model.resume_loading_visible();
    let Some((hint, _)) = model.toast() else {
        return Rect::default();
    };
    let mut bounds = toast_around_status(bounds.intersection(frame.area()), status, &hint.text);
    if bounds.is_empty() {
        return Rect::default();
    }

    // The marker and its separator take two cells. A border adds four columns
    // with padding and up to two rows, depending on the available space.
    const BORDER_ROWS: u16 = 2;
    const TOAST_BORDER: border::Set<'static> = border::Set {
        top_left: "▍",
        bottom_left: "▍",
        vertical_left: "▍",
        ..border::PLAIN
    };
    let (width, right_inset) = toast_width_and_inset(bounds.width);
    let x = bounds.right() - right_inset - width;
    let theme = crate::theme::toast_palette();
    let (marker, accent) = match hint.outcome {
        HintOutcome::Success => ("✓", theme.success),
        HintOutcome::Error => ("!", theme.error),
        HintOutcome::Warning => ("!", theme.warning),
        _ => ("i", theme.info),
    };
    let surface = Style::default().bg(theme.raised).fg(theme.foreground);
    let headline = Style::default()
        .fg(accent.text)
        .add_modifier(Modifier::BOLD);

    if width < PREFIX + MIN_TEXT_COLS {
        // A marker would leave less than one whole wide glyph for the result.
        let strip = Rect::new(x, bounds.y, width, 1);
        let lead = hint
            .compact
            .as_deref()
            .unwrap_or(&hint.text)
            .lines()
            .next()
            .unwrap_or_default();
        let text = crate::selection::truncate(lead, usize::from(width));
        if !is_loading {
            model.record_toast_clipping(text != hint.text);
        }
        crate::render::sheet::clear_overlay_wide_head(frame, strip);
        frame.render_widget(PanelClear, strip);
        frame.render_widget(Paragraph::new(text).style(surface.patch(headline)), strip);
        return strip;
    }

    let padded = width >= PADDED_MIN_WIDTH;
    let text_width = usize::from(toast_title_width(width));
    let compact = hint
        .compact
        .as_deref()
        .filter(|_| bounds.height == 1)
        .map(|text| {
            crate::selection::truncate(text.lines().next().unwrap_or_default(), text_width)
        });
    let mut rows = match &compact {
        Some(line) => vec![line.as_str()],
        None => ratcn::text_width::wrap_to_width(&hint.text, text_width),
    };
    // An adjacent bare composer separator can complete the card using only
    // an existing decoration row. Wrapped receipts keep their text budget.
    if bounds.height == 2
        && width == TOAST_WIDTH
        && rows.len() == 1
        && separator.is_some_and(|row| {
            row.contains(Position::new(x, bounds.bottom())) && row.right() >= x + width
        })
    {
        bounds.height += 1;
    }
    // In three rows a long error can retain more of its cause without the
    // two border rows. A short result can use the normal three-row card.
    let bordered = padded && (bounds.height >= 4 || (bounds.height == 3 && rows.len() == 1));
    let top_only = padded && bounds.height == 2 && rows.len() == 1;
    let border_rows = BORDER_ROWS * u16::from(bordered) + u16::from(top_only);
    let card_rows = (rows.len() + usize::from(border_rows)).min(usize::from(TOAST_MAX_ROWS));
    let top_inset = u16::from(bordered && usize::from(bounds.height) > card_rows);
    let max_rows = usize::from((bounds.height - top_inset).min(TOAST_MAX_ROWS) - border_rows);
    let clipped = rows.len() > max_rows || compact.as_ref().is_some_and(|text| text != &hint.text);
    let detail_hint = help
        .filter(|_| !is_loading && clipped && max_rows >= 3)
        .map(|owner| {
            tr(match owner {
                crate::tui::ResultHelpSource::Sheet(_) => k::RESULT_SHEET_HINT,
                crate::tui::ResultHelpSource::Shortcuts => k::RESULT_SHORTCUTS_HINT,
            })
        })
        .filter(|text| UnicodeWidthStr::width(*text) <= text_width);
    let max_rows = max_rows - usize::from(detail_hint.is_some());
    let last;
    if rows.len() > max_rows {
        last = crate::selection::truncate(&format!("{}…", rows[max_rows - 1]), text_width);
        rows.truncate(max_rows);
        rows[max_rows - 1] = &last;
    }
    rows.extend(detail_hint);
    let card = Rect::new(
        x,
        bounds.y + top_inset,
        width,
        rows.len() as u16 + border_rows,
    );
    crate::render::sheet::clear_overlay_wide_head(frame, card);
    frame.render_widget(PanelClear, card);
    let area = if padded {
        let sides = Borders::LEFT | Borders::RIGHT;
        let borders = if bordered {
            Borders::ALL
        } else if top_only {
            sides | Borders::TOP
        } else {
            sides
        };
        let block = Block::default()
            .borders(borders)
            .border_set(TOAST_BORDER)
            .border_style(Style::default().fg(accent.decoration))
            .style(surface)
            .padding(Padding::horizontal(1));
        let inner = block.inner(card);
        frame.render_widget(block, card);
        inner
    } else {
        card
    };
    // Keep the existing result and ratcn wrapping. The pinned toaster fixes
    // its own marker and border, so this view paints the approved treatment.
    let lines: Vec<_> = rows
        .into_iter()
        .enumerate()
        .map(|(index, row)| {
            let title_style = match hint.outcome {
                HintOutcome::Success => headline,
                HintOutcome::Error if index == 0 => headline,
                HintOutcome::Error => Style::default(),
                _ => Style::default().add_modifier(Modifier::BOLD),
            };
            Line::from(vec![
                Span::styled(if index == 0 { marker } else { " " }, headline),
                Span::raw(" "),
                Span::styled(row, title_style),
            ])
        })
        .collect();
    frame.render_widget(Paragraph::new(lines).style(surface), area);
    if !is_loading {
        model.record_toast_clipping(clipped);
    }
    card
}

/// Grok active-modal ownership: use the complete terminal area and return
/// without rendering a competing keyboard surface or hardware caret.
pub(super) fn render_quit_confirmation(
    frame: &mut crate::terminal::Frame<'_>,
    model: &TimelineModel,
    area: Rect,
) {
    if model.quit_arm_fresh()
        && area.height > 0
        && let Some(line) = model.notice_line()
    {
        let banner = Rect::new(area.x, area.bottom().saturating_sub(1), area.width, 1);
        frame.render_widget(PanelClear, banner);
        frame.render_widget(
            Block::default().style(crate::theme::panel_surface()),
            banner,
        );
        frame.render_widget(Paragraph::new(line), banner);
    }
}

/// 极小窗提示：整屏模态（选择模态 / 速查）在 <24×7 时没有可读布局，
/// 用不透明背衬铺满完整终端并显示 resize 提示。渲染与输入守卫共用同一
/// `terminal_area` 门槛，避免出现「已打开但什么都没画」的不可见模态。
pub(super) fn render_modal_resize_hint(frame: &mut crate::terminal::Frame<'_>, area: Rect) {
    frame.render_widget(PanelClear, area);
    frame.render_widget(Block::default().style(crate::theme::panel_surface()), area);
    frame.render_widget(
        Paragraph::new(tr(k::MODAL_RESIZE_HINT)).wrap(Wrap { trim: false }),
        area,
    );
}

pub(super) fn render_rail_hover_popup(
    frame: &mut crate::terminal::Frame<'_>,
    timeline_rect: Rect,
    rail: &TimelineRail,
    tick_idx: usize,
    preview: &str,
) -> Rect {
    if timeline_rect.width < 24 || timeline_rect.height < 5 {
        return Rect::default();
    }
    let anchor = Rect::new(
        timeline_rect.x.saturating_add(rail.x),
        timeline_rect
            .y
            .saturating_add(rail.ticks_y)
            .saturating_add(tick_idx as u16),
        1,
        1,
    );
    paint_tooltip(frame, timeline_rect, anchor, preview)
}

pub(super) fn paint_tooltip(
    frame: &mut crate::terminal::Frame<'_>,
    bounds: Rect,
    anchor: Rect,
    text: &str,
) -> Rect {
    paint_tooltip_around(
        frame,
        bounds,
        anchor,
        anchor.y..anchor.bottom(),
        Rect::default(),
        text,
    )
}

pub(super) fn paint_tooltip_around(
    frame: &mut crate::terminal::Frame<'_>,
    bounds: Rect,
    anchor: Rect,
    protected_rows: std::ops::Range<u16>,
    avoid: Rect,
    text: &str,
) -> Rect {
    let bounds = bounds.intersection(frame.area());
    if bounds.width < 10 || anchor.intersection(bounds).is_empty() {
        return Rect::default();
    }
    let trimmed = text.trim();
    if trimmed.contains('\n') {
        let p = crate::theme::palette();
        let raw_lines: Vec<&str> = trimmed.lines().collect();
        let max_line_w = raw_lines
            .iter()
            .map(|l| UnicodeWidthStr::width(*l))
            .max()
            .unwrap_or(0);
        let width = (max_line_w + 4).clamp(10, bounds.width.min(64) as usize) as u16;
        let inner_w = width.saturating_sub(4).max(1) as usize;
        let mut styled_lines: Vec<Line<'static>> = Vec::new();
        for (idx, line) in raw_lines.iter().enumerate() {
            let style = if idx == 0 {
                Style::default()
                    .fg(p.accent_info)
                    .add_modifier(Modifier::BOLD)
            } else if idx + 1 == raw_lines.len() && raw_lines.len() >= 2 {
                crate::theme::muted()
            } else {
                Style::default().fg(p.text_primary)
            };
            for wrapped in wrap_line(
                &Line::from(Span::styled((*line).to_string(), style)),
                inner_w,
            ) {
                let mut spans = vec![Span::raw(" ")];
                spans.extend(wrapped.spans);
                styled_lines.push(Line::from(spans));
            }
        }
        let height = (styled_lines.len() + 2).min(bounds.height as usize) as u16;
        let x = (anchor.x + anchor.width / 2)
            .saturating_sub(width / 2)
            .clamp(bounds.x, bounds.right() - width);
        let above = (protected_rows.start.saturating_sub(bounds.y) >= height)
            .then(|| Rect::new(x, protected_rows.start - height, width, height));
        let below = (bounds.bottom().saturating_sub(protected_rows.end) >= height)
            .then(|| Rect::new(x, protected_rows.end, width, height));
        let Some(area) = above
            .into_iter()
            .chain(below)
            .find(|area| area.intersection(avoid).is_empty())
        else {
            return Rect::default();
        };
        frame.render_widget(PanelClear, area);
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(crate::theme::muted())
            .style(crate::theme::panel_surface());
        let inner = block.inner(area);
        frame.render_widget(block, area);
        frame.render_widget(Paragraph::new(styled_lines), inner);
        return area;
    }
    let widget = ratcn::TooltipWidget::new(trimmed).themed(crate::theme::ratcn_theme());
    let width = widget.width().min(bounds.width).min(64);
    let height = widget.height(width);
    let x = (anchor.x + anchor.width / 2)
        .saturating_sub(width / 2)
        .clamp(bounds.x, bounds.right() - width);
    let above = (protected_rows.start.saturating_sub(bounds.y) >= height)
        .then(|| Rect::new(x, protected_rows.start - height, width, height));
    let below = (bounds.bottom().saturating_sub(protected_rows.end) >= height)
        .then(|| Rect::new(x, protected_rows.end, width, height));
    let Some(area) = above
        .into_iter()
        .chain(below)
        .find(|area| area.intersection(avoid).is_empty())
    else {
        return Rect::default();
    };
    frame.render_widget(PanelClear, area);
    frame.render_widget(Block::default().style(crate::theme::panel_surface()), area);
    frame.render_widget(widget, area);
    area
}

pub(super) fn render_status_hover_tooltip(
    frame: &mut crate::terminal::Frame<'_>,
    model: &TimelineModel,
    field: crate::status_hover::VisibleStatusField,
    bounds: Rect,
    protected_rows: std::ops::Range<u16>,
    toast: Rect,
) -> Rect {
    if let Some(summary) = model.status_hover_summary(field) {
        paint_tooltip_around(frame, bounds, field.rect, protected_rows, toast, &summary)
    } else {
        Rect::default()
    }
}

/// 空会话品牌屏 hero 行 —— Grok hero 形态照抄
/// （hero_box.rs:287 / welcome/mod.rs:428：居中 ASCII logo + 版本徽章 +
/// cwd 行；中文副文案允许）。轻量三行盒式 wordmark；`width` 为可用宽度
/// （Fullscreen 空时间线与 Minimal print-once 提交块共用，逐行居中）。
pub(crate) fn brand_hero_lines(width: usize, cwd: Option<&str>) -> Vec<Line<'static>> {
    let width = width.max(24);
    let p = crate::theme::palette();
    let version = crate::VERSION;
    let logo = [
        "╭──────────────────────╮",
        "│      dsh-build       │",
        "╰──────────────────────╯",
    ];
    let badge = tw!(k::BANNER_TAGLINE, "v" => version);
    let mut text_rows: Vec<(String, Style)> = logo
        .into_iter()
        .map(|row| (row.to_string(), Style::default().fg(p.accent_system)))
        .collect();
    text_rows.push((
        badge,
        Style::default()
            .fg(p.accent_model)
            .add_modifier(Modifier::BOLD),
    ));
    if let Some(cwd) = cwd {
        // cwd 行：超宽时前缀截断（保留最右侧的活动目录段）。
        let (kept, _) = truncate_prefix(cwd, width.saturating_sub(2));
        text_rows.push((kept, crate::theme::muted()));
    }
    text_rows
        .into_iter()
        .map(|(text, style)| {
            let tw = UnicodeWidthStr::width(text.as_str());
            let pad = width.saturating_sub(tw) / 2;
            Line::from(Span::styled(format!("{}{text}", " ".repeat(pad)), style))
        })
        .collect()
}

pub(super) fn fitted_hint(width: u16, full: &'static str, short: &'static str) -> &'static str {
    let text = tr(full);
    if UnicodeWidthStr::width(text) <= usize::from(width) {
        text
    } else {
        tr(short)
    }
}

pub(super) fn enter_hint(width: u16) -> Line<'static> {
    Line::styled(
        fitted_hint(width, k::ENTER_IGNORED, k::ENTER_IGNORED_SHORT),
        crate::theme::info(),
    )
}

pub(super) fn composer_hint_line(model: &TimelineModel) -> Option<Line<'static>> {
    if model.sheet.runtime.enter_quiet_hint()
        && !model.modal_overlay_open()
        && !model.quit_arm_fresh()
    {
        return Some(enter_hint(model.terminal_area.unwrap_or_default().width));
    }
    if (model.input_actions_open() || model.paste_notice_text() == Some(tr(k::PASTE_IMAGE_GATE)))
        && !model.quit_arm_fresh()
        && let Some(hint) = model.input_action_hint()
    {
        return Some(hint);
    }
    model
        .notice_line()
        .filter(|_| model.quit_arm_fresh() || model.transient_notice_text().is_some())
        .or_else(|| {
            model
                .input_action_hint()
                .filter(|_| model.has_input_operations())
        })
        .or_else(|| model.command_hint_line())
        .or_else(|| model.notice_line())
        .or_else(|| model.input_action_hint())
        .or_else(|| model.composer_context_line())
        .or_else(|| {
            (model.side_chat.can_resume(model.session_id())
                && crate::tui::composer_owns_text_input(model)
                && !model.menu_open())
            .then(|| Line::styled(tr(k::SIDE_RETURN_HINT), crate::theme::muted()))
        })
}

pub(super) fn render_status_bar(
    frame: &mut crate::terminal::Frame<'_>,
    model: &TimelineModel,
    rect: Option<Rect>,
) -> Vec<crate::status_hover::VisibleStatusField> {
    use crate::status_hover::{StatusSlot, VisibleStatusField, hover_kind_for_item};

    let Some(rect) = rect else {
        return Vec::new();
    };
    let view = model.status_bar_view(rect.width as usize);
    if let Some(line) = view.line {
        frame.render_widget(Paragraph::new(line), rect);
    }
    if model.screen_mode() != ScreenMode::Fullscreen {
        return Vec::new();
    }
    view.hits
        .into_iter()
        .map(|hit| VisibleStatusField {
            rect: Rect::new(
                rect.x + hit.range.start as u16,
                rect.y,
                hit.range.len() as u16,
                1,
            ),
            slot: StatusSlot::Statusline,
            kind: hover_kind_for_item(hit.item, hit.group),
            item: hit.item,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;
    use ratatui::{TerminalOptions, Viewport};

    #[test]
    fn tooltip_flips_only_when_the_other_side_has_room() {
        let area = Rect::new(7, 5, 44, 10);
        let mut terminal = Terminal::with_options(
            TestBackend::new(60, 16),
            TerminalOptions {
                viewport: Viewport::Fixed(area),
            },
        )
        .unwrap();
        for (protected, expected_top) in [(7..12, Some(12)), (7..13, None)] {
            terminal
                .draw(|frame| {
                    frame.render_widget(Paragraph::new("Keep this row"), Rect::new(7, 8, 44, 1));
                    paint_tooltip_around(
                        frame,
                        area,
                        Rect::new(7, 8, 4, 1),
                        protected,
                        Rect::default(),
                        "Details",
                    );
                })
                .unwrap();
            let buffer = terminal.backend().buffer();
            assert_eq!(buffer[(7, 8)].symbol(), "K");
            let top = (area.y..area.bottom()).find(|&y| buffer[(area.x, y)].symbol() == "╭");
            assert_eq!(top, expected_top);
        }
    }

    #[test]
    fn tooltip_avoids_the_painted_result_and_protected_row() {
        let area = Rect::new(0, 0, 72, 12);
        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
        let mut model = TimelineModel::new();
        model.show_toast("Saved", HintOutcome::Success);
        terminal
            .draw(|frame| {
                frame.render_widget(Paragraph::new("Keep this row"), Rect::new(50, 4, 22, 1));
                let toast = render_toast(frame, &mut model, area);
                paint_tooltip_around(frame, area, Rect::new(50, 4, 12, 1), 4..6, toast, "Details");
            })
            .unwrap();
        let lines = (0..12)
            .map(|y| {
                (0..72)
                    .map(|x| terminal.backend().buffer()[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>();
        assert!(lines[..4].iter().any(|line| line.contains("✓ Saved")));
        assert!(lines[4].contains("Keep this row"));
        assert!(lines[6..].iter().any(|line| line.contains("Details")));
    }

    #[test]
    fn truncated_toast_stays_in_an_offset_viewport() {
        let area = Rect::new(7, 5, 44, 1);
        let mut terminal = Terminal::with_options(
            TestBackend::new(60, 16),
            TerminalOptions {
                viewport: Viewport::Fixed(area),
            },
        )
        .unwrap();
        let mut model = TimelineModel::new();
        model.show_toast(
            &format!("Readback refused. {}", "Permission denied. ".repeat(16)),
            HintOutcome::Error,
        );
        terminal
            .draw(|frame| {
                render_toast(frame, &mut model, area);
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        let first: String = (area.x..area.right())
            .map(|x| buffer[(x, area.y)].symbol())
            .collect();
        assert!(
            first.contains("Readback refused") && first.contains('…'),
            "{first}"
        );
        assert_eq!(buffer[(area.x - 1, area.y)].symbol(), " ");
        assert_eq!(buffer[(area.x, area.bottom())].symbol(), " ");
    }

    #[test]
    fn narrow_save_result_keeps_the_cause_and_preserves_the_full_message() {
        for (compact, narrow) in [
            (
                "Save is unconfirmed (EACCES)",
                "Save is unconfirmed (EACCES)",
            ),
            (
                "Part saved. Unconfirmed ENAMETOOLONG",
                "Part saved. Unconfirmed ENAMETOOLONG",
            ),
            (
                "Part saved. Unconfirmed ERR_ACCESS_DENIED",
                "Part saved. Unconfirmed ERR_ACCESS_…",
            ),
            (
                "部分已保存，余项待确认 EACCES",
                "部分已保存，余项待确认 EACCES",
            ),
        ] {
            let result = crate::blocks::CommandHint::from_payload(&serde_json::json!({
                "text": "This project: save is unconfirmed (EACCES: permission denied, open settings.yaml)",
                "compact": compact,
                "outcome": "error",
            })).unwrap();
            let mut model = TimelineModel::new();
            let mut terminal = Terminal::new(TestBackend::new(80, 10)).unwrap();
            model.show_result(result);
            for (height, expected) in [(1, narrow), (8, "permission denied")] {
                terminal
                    .draw(|frame| {
                        render_toast(frame, &mut model, Rect::new(0, 0, 44, height));
                    })
                    .unwrap();
                let rendered = (0..height)
                    .map(|y| {
                        let mut row = String::new();
                        let mut x = 0;
                        while x < 44 {
                            let symbol = terminal.backend().buffer()[(x, y)].symbol();
                            row.push_str(symbol);
                            x += symbol.width().max(1) as u16;
                        }
                        row
                    })
                    .collect::<Vec<_>>();
                assert!(
                    rendered.iter().any(|line| line.contains(expected)),
                    "{rendered:?}"
                );
            }
        }
    }

    #[test]
    fn dismissed_diagnostic_stays_in_its_reader_until_viewed_or_replaced() {
        use crate::tui::ResultHelpSource::Shortcuts;

        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
        let mut model = TimelineModel::new();
        model
            .presentation_mut()
            .open_text_viewer("Parent", "document");
        let long = "Host diagnostic: /private/settings.yaml".repeat(40);
        let show_and_dismiss =
            |terminal: &mut Terminal<TestBackend>, model: &mut TimelineModel, outcome| {
                model.show_toast(&long, outcome);
                terminal_draw_toast(terminal, model);
                let shown = model.toast().unwrap().1;
                model.dismiss_toast_after(Some(shown));
                assert!(model.toast().is_none());
                shown
            };

        show_and_dismiss(&mut terminal, &mut model, HintOutcome::Error);
        model.toggle_shortcuts();
        assert!(model.result_help_available(Shortcuts));
        model.open_result_reader(Shortcuts);
        model.presentation_mut().close_viewer();
        model.restore_result_reader_parent();
        model.toggle_shortcuts();
        assert!(!model.result_help_available(Shortcuts));
        model.close_shortcuts();

        show_and_dismiss(&mut terminal, &mut model, HintOutcome::Error);
        model
            .presentation_mut()
            .open_text_viewer("Another Reader", "another document");
        model.toggle_shortcuts();
        assert!(!model.result_help_available(Shortcuts));
        model.close_shortcuts();

        show_and_dismiss(&mut terminal, &mut model, HintOutcome::Warning);
        model.show_toast("New short result", HintOutcome::Error);
        terminal_draw_toast(&mut terminal, &mut model);
        model.toggle_shortcuts();
        assert!(!model.result_help_available(Shortcuts));
    }

    #[test]
    fn expired_success_is_unavailable_even_after_dismissal_and_opening_help() {
        use crate::tui::ResultHelpSource::Shortcuts;

        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
        let mut model = TimelineModel::new();
        model.show_toast(&"Long success. ".repeat(100), HintOutcome::Success);
        terminal_draw_toast(&mut terminal, &mut model);
        let shown = model.toast().unwrap().1;
        model.dismiss_toast_after(Some(shown));
        model.toggle_shortcuts();
        assert!(model.result_help_available(Shortcuts));
        model.expire_toast(shown + std::time::Duration::from_secs(3));
        assert!(!model.result_help_available(Shortcuts));
        assert!(model.toast().is_none());
        model.close_shortcuts();
        model.toggle_shortcuts();
        assert!(!model.result_help_available(Shortcuts));
    }

    fn terminal_draw_toast(terminal: &mut Terminal<TestBackend>, model: &mut TimelineModel) {
        terminal
            .draw(|frame| {
                render_toast(frame, model, frame.area());
            })
            .unwrap();
    }

    #[test]
    fn opening_help_captures_the_visible_clipped_result_once() {
        use crate::i18n::{Locale, LocaleOverride};
        use crate::tui::ResultHelpSource;

        let _locale = LocaleOverride::new(Some(Locale::En));
        let area = Rect::new(0, 0, 120, 40);
        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
        let mut model = TimelineModel::new();
        model
            .presentation_mut()
            .open_text_viewer("PARENT-READER", "Original document");

        model.show_toast("Short result", HintOutcome::Error);
        terminal
            .draw(|frame| {
                render_toast(frame, &mut model, area);
            })
            .unwrap();
        model.toggle_shortcuts();
        assert!(!model.result_help_available(ResultHelpSource::Shortcuts));
        model.close_shortcuts();
        let shown = model.toast().unwrap().1;
        model.dismiss_toast_after(Some(shown));

        let text = format!(
            "{}\nORIGINAL-DIAGNOSTIC-TAIL",
            "Long host message. ".repeat(35)
        );
        model.show_toast(&text, HintOutcome::Error);
        terminal
            .draw(|frame| {
                render_toast(frame, &mut model, area);
            })
            .unwrap();
        model.toggle_shortcuts();
        assert!(model.result_help_available(ResultHelpSource::Shortcuts));
        model.show_toast("NEW ASYNC RESULT", HintOutcome::Error);
        let shown = model.toast().unwrap().1;
        model.dismiss_toast_after(Some(shown));
        model.open_result_reader(ResultHelpSource::Shortcuts);
        let lines = model.presentation_mut().viewer_lines(80, 30);
        let brief = lines
            .iter()
            .map(Line::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(brief.contains("ORIGINAL-DIAGNOSTIC-TAIL"), "{brief}");
        assert!(!brief.contains("NEW ASYNC RESULT"), "{brief}");
        model.presentation_mut().close_viewer();
        model.restore_result_reader_parent();
        let restored = model.presentation_mut().viewer_lines(80, 10);
        assert!(
            restored
                .iter()
                .any(|line| line.to_string().contains("PARENT-READER"))
        );
        assert!(
            model
                .toast()
                .is_some_and(|(hint, _)| hint.text == "NEW ASYNC RESULT")
        );
    }

    #[test]
    fn toast_card_is_bounded_and_uses_the_active_theme() {
        let area = Rect::new(0, 0, 140, 36);
        let left = area.right() - 2 - 42;
        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
        for preset in [
            crate::theme::ThemeId::Nord,
            crate::theme::ThemeId::Catppuccin,
        ] {
            let _theme = crate::theme::ThemeOverride::new(preset);
            let theme = crate::theme::toast_palette();
            for (wording, outcome, marker, accent, title, bottom) in [
                (
                    "Saved",
                    HintOutcome::Success,
                    "✓",
                    theme.success,
                    theme.success.text,
                    3,
                ),
                (
                    "保存失败：目录没有写入权限。\n请检查项目目录。\n/fixture/项目/设置.yaml",
                    HintOutcome::Error,
                    "!",
                    theme.error,
                    theme.error.text,
                    5,
                ),
                (
                    "只有项目范围已保存",
                    HintOutcome::Warning,
                    "!",
                    theme.warning,
                    theme.foreground,
                    3,
                ),
            ] {
                let mut model = TimelineModel::new();
                model.show_toast(wording, outcome);
                terminal
                    .draw(|frame| {
                        let buf = frame.buffer_mut();
                        for position in area.positions() {
                            buf[position].set_symbol("x");
                        }
                        buf.set_string(left - 1, 1, "字", Style::default());
                        render_toast(frame, &mut model, area);
                    })
                    .unwrap();
                let buf = terminal.backend().buffer();
                assert_eq!(buf[(left, 0)].symbol(), "x");
                assert_eq!(buf[(left - 1, 1)].symbol(), " ");
                assert_eq!(buf[(area.right() - 2, 1)].symbol(), "x");
                for y in 1..=bottom {
                    let rail = &buf[(left, y)];
                    assert_eq!(rail.symbol(), "▍");
                    assert_eq!(rail.fg, accent.decoration);
                    assert_eq!(rail.bg, theme.raised);
                }
                assert_eq!(buf[(left + 41, 1)].symbol(), "┐");
                assert_eq!(buf[(left + 41, bottom)].symbol(), "┘");
                assert_eq!(buf[(left, bottom + 1)].symbol(), "x");
                assert_eq!(buf[(left + 2, 2)].symbol(), marker);
                assert_eq!(buf[(left + 2, 2)].fg, accent.text);
                assert_eq!(buf[(left + 1, 2)].symbol(), " ");
                assert_eq!(buf[(left + 1, 2)].bg, theme.raised);
                assert_eq!(buf[(left + 4, 2)].fg, title);
                assert!(buf[(left + 4, 2)].modifier.contains(Modifier::BOLD));
                if outcome == HintOutcome::Error {
                    let body: String = (left..left + 42).map(|x| buf[(x, 4)].symbol()).collect();
                    assert!(body.contains("/fixture/"), "{body}");
                    assert!(body.contains(".yaml"), "{body}");
                    assert_eq!(buf[(left + 4, 4)].fg, theme.foreground);
                    assert!(!buf[(left + 4, 4)].modifier.contains(Modifier::BOLD));
                }
            }
        }
    }

    #[test]
    fn offset_sheet_keeps_its_model_row_under_the_toast() {
        use crate::dto::{PresentationEvent, kind};

        let area = Rect::new(7, 5, 44, 7);
        let mut terminal = Terminal::with_options(
            TestBackend::new(60, 16),
            TerminalOptions {
                viewport: Viewport::Fixed(area),
            },
        )
        .unwrap();
        let mut model = TimelineModel::new();
        model.apply(
            &PresentationEvent::new(
                u32::MAX,
                kind::MODEL_PICKER,
                serde_json::json!({
                    "stage": "flat", "revision": 1,
                    "models": [
                        {"provider": "vendor", "id": "first", "name": "First model"},
                        {"provider": "vendor", "id": "second", "name": "Second model"}
                    ]
                }),
            )
            .with_control(true),
        );
        model.show_toast(&"Permission denied. ".repeat(16), HintOutcome::Error);
        terminal
            .draw(|frame| {
                assert!(super::super::render_selection_modal(
                    frame, &mut model, area
                ));
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        let rows: String = (area.y..area.bottom())
            .flat_map(|y| (area.x..area.right()).map(move |x| buffer[(x, y)].symbol()))
            .collect();
        assert!(
            rows.contains("Permission denied.") && rows.contains("▎ First model"),
            "{rows}"
        );
        assert_eq!(buffer[(area.x - 1, area.y)].symbol(), " ");
        assert_eq!(buffer[(area.x, area.bottom())].symbol(), " ");
    }
}
