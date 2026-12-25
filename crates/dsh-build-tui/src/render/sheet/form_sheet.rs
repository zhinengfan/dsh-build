//! `FormSheet` standard template for scoped settings & display/status forms.

use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use unicode_width::UnicodeWidthStr;

use super::frame::{
    SheetFrameLayout, SheetFrameSpec, SheetSearchSpec, paint_scroll_thumb, paint_sheet_frame,
};
use crate::i18n::{k, tr};
use crate::list_input::ListViewport;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FormFieldKind {
    Toggle(bool),
    Enum(String),
    Action(String),
    Heading,
    ReadOnly(String),
}

#[derive(Debug, Clone)]
pub(crate) struct FormRow {
    pub(crate) label: String,
    pub(crate) kind: FormFieldKind,
    /// Lightweight override marker `•` (replaces legacy `*` dirty flag).
    pub(crate) overridden: bool,
    pub(crate) locked: Option<String>,
    pub(crate) selected: bool,
}

pub(crate) trait FormSheetSource {
    fn title(&self) -> String;
    fn scope_badge(&self) -> Option<String> {
        None
    }
    fn tabs(&self) -> Vec<(String, bool)> {
        Vec::new()
    }
    fn search(&self) -> Option<SheetSearchSpec> {
        None
    }
    fn rows(&self) -> Vec<FormRow>;
    fn cursor(&self) -> usize;
    fn preferred_rows(&self) -> usize {
        0
    }
    fn pinned_rows(&self) -> usize {
        0
    }
    fn explanations(&self) -> Vec<&str> {
        Vec::new()
    }
    fn preferred_width(&self) -> Option<usize> {
        None
    }
    fn explanation(&self) -> Option<String> {
        None
    }
    fn footer(&self) -> Option<String> {
        None
    }
}

pub(crate) struct FormSheet;

#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct FormControl {
    pub(crate) row: usize,
    pub(crate) arrows: [Rect; 2],
    pub(crate) toggle: Rect,
}

impl FormSheet {
    pub(crate) fn render(
        frame: &mut crate::terminal::Frame<'_>,
        area: Rect,
        source: &impl FormSheetSource,
        viewport: &mut ListViewport,
    ) -> (SheetFrameLayout, Vec<FormControl>) {
        let rows = source.rows();
        let preferred_width = source.preferred_width().unwrap_or_else(|| {
            rows.iter()
                .map(|r| {
                    let val_w = match &r.kind {
                        FormFieldKind::Toggle(_) => 3,
                        FormFieldKind::Heading => 0,
                        FormFieldKind::Enum(v)
                        | FormFieldKind::Action(v)
                        | FormFieldKind::ReadOnly(v) => UnicodeWidthStr::width(v.as_str()) + 4,
                    };
                    4 + UnicodeWidthStr::width(r.label.as_str()) + val_w + 4
                })
                .max()
                .unwrap_or(40)
                .max(40)
        });

        let mut spec = SheetFrameSpec {
            title: source.title(),
            scope_badge: source.scope_badge(),
            tabs: source.tabs(),
            search: source.search(),
            footer: source.footer(),
            preferred_width,
            preferred_rows: rows.len().max(source.preferred_rows()),
            max_height_limit: Some(24),
            row_count: rows.len(),
        };
        let mut layout = SheetFrameLayout::compute(area, &spec);
        let exp_rows = if area.height >= 13 && !layout.body.is_empty() {
            let width = usize::from(layout.body.width);
            source
                .explanations()
                .into_iter()
                .filter(|text| !text.trim().is_empty())
                .map(|text| {
                    1 + crate::tui::wrap_line(&Line::from(text.to_owned()), width)
                        .len()
                        .min(2)
                })
                .max()
                .unwrap_or(0)
        } else {
            0
        };
        if exp_rows > 0 {
            spec.preferred_rows += exp_rows;
            layout = SheetFrameLayout::compute(area, &spec);
        }
        let preview = layout.reserve_body_tail(exp_rows as u16, rows.len());
        paint_sheet_frame(frame, &layout, &spec);

        let body_h = usize::from(layout.body.height);
        let body_w = layout.body.width as usize;
        let mut controls = Vec::new();
        layout.row_rects.clear();
        viewport.track(0..0);

        if !rows.is_empty() && body_h > 0 {
            let cursor = source.cursor().min(rows.len().saturating_sub(1));
            let pinned = source.pinned_rows().min(body_h).min(rows.len());
            let heights = vec![1usize; rows.len() - pinned];
            let mut anchor = viewport.anchor().saturating_sub(pinned);
            let target = if viewport.following() {
                cursor.saturating_sub(pinned)
            } else {
                anchor
            };
            let (window, _) = crate::render::frame::settle_picker_window(
                &heights,
                &mut anchor,
                target,
                body_h - pinned,
            );
            let visible_rows = pinned + window.start..pinned + window.end;
            *viewport.anchor_mut() = pinned + anchor;
            viewport.track(visible_rows.clone());

            let glyph = crate::theme::glyph(|g| &g.selection_bar);
            let mut rendered = Vec::with_capacity(pinned + window.len());
            for (offset, index) in (0..pinned).chain(visible_rows).enumerate() {
                let row = &rows[index];
                let rect = Rect::new(
                    layout.body.x,
                    layout.body.y + offset as u16,
                    layout.body.width,
                    1,
                );
                layout.row_rects.push(rect);
                let mut control = FormControl {
                    row: index,
                    ..FormControl::default()
                };
                if row.kind == FormFieldKind::Heading {
                    rendered.push(Line::styled(row.label.clone(), crate::theme::muted()));
                    controls.push(control);
                    continue;
                }
                let marker = crate::selection::marker(row.selected, glyph);
                let override_w = if row.overridden { 2 } else { 0 };
                let value_w = (body_w / 2).max(1);
                let value_text = if let Some(lock) = &row.locked {
                    crate::selection::truncate(lock, value_w)
                } else {
                    match &row.kind {
                        FormFieldKind::Toggle(true) => {
                            let on = format!("[✓] {}", tr(k::CFG_VALUE_ON));
                            if UnicodeWidthStr::width(on.as_str()) <= value_w {
                                on
                            } else {
                                "[✓]".to_string()
                            }
                        }
                        FormFieldKind::Toggle(false) => {
                            let off = format!("[ ] {}", tr(k::CFG_VALUE_OFF));
                            if UnicodeWidthStr::width(off.as_str()) <= value_w {
                                off
                            } else {
                                "[ ]".to_string()
                            }
                        }
                        FormFieldKind::Enum(v) if value_w >= 5 => {
                            format!("◂ {} ▸", crate::selection::truncate(v, value_w - 4))
                        }
                        FormFieldKind::Enum(v) | FormFieldKind::ReadOnly(v) => {
                            crate::selection::truncate(v, value_w)
                        }
                        FormFieldKind::Action(v) if v.is_empty() => "›".into(),
                        FormFieldKind::Action(v) => format!(
                            "{} ›",
                            crate::selection::truncate(v, value_w.saturating_sub(2))
                        ),
                        FormFieldKind::Heading => unreachable!(),
                    }
                };
                let value_style = if row.locked.is_some() {
                    crate::theme::muted()
                } else if matches!(row.kind, FormFieldKind::Toggle(true)) {
                    crate::theme::primary_text().add_modifier(Modifier::BOLD)
                } else if matches!(row.kind, FormFieldKind::Toggle(false)) {
                    crate::theme::muted()
                } else if row.selected && matches!(row.kind, FormFieldKind::Action(_)) {
                    crate::theme::focus()
                } else {
                    crate::theme::secondary_text()
                };
                let value_len = UnicodeWidthStr::width(value_text.as_str());
                let label_w = body_w.saturating_sub(2 + override_w + value_len + 2);
                let label_text = crate::selection::truncate(&row.label, label_w);
                let label_used = UnicodeWidthStr::width(label_text.as_str());
                let pad = label_w.saturating_sub(label_used);
                if row.locked.is_none() && value_len + 4 <= body_w {
                    let value_x = rect.right() - value_len as u16;
                    if value_text.starts_with('◂') && matches!(row.kind, FormFieldKind::Enum(_)) {
                        control.arrows = [
                            Rect::new(value_x, rect.y, 1, 1),
                            Rect::new(rect.right() - 1, rect.y, 1, 1),
                        ];
                    } else if matches!(row.kind, FormFieldKind::Toggle(_)) {
                        control.toggle = Rect::new(value_x, rect.y, value_len as u16, 1);
                    }
                }
                controls.push(control);
                let mut spans = vec![
                    Span::styled(marker, crate::theme::focus()),
                    Span::styled(label_text, crate::theme::primary_text()),
                ];
                if row.overridden {
                    spans.push(Span::styled(" •", crate::theme::focus()));
                }
                if pad > 0 {
                    spans.push(Span::raw(" ".repeat(pad)));
                }
                spans.push(Span::raw("  "));
                spans.push(Span::styled(value_text, value_style));
                let line = crate::tui::truncate_line(Line::from(spans), body_w);
                rendered.push(if row.selected {
                    crate::selection::selected(line, body_w)
                } else {
                    line
                });
            }
            frame.render_widget(
                Paragraph::new(rendered),
                Rect::new(
                    layout.body.x,
                    layout.body.y,
                    layout.body.width,
                    body_h as u16,
                ),
            );
            let track = layout.scrollbar.map(|mut rect| {
                rect.y += pinned as u16;
                rect.height = (body_h - pinned) as u16;
                rect
            });
            layout.scrollbar = track;
            paint_scroll_thumb(frame, track, window, rows.len() - pinned);
        }

        if let Some(exp) = source.explanation().filter(|text| !text.trim().is_empty())
            && preview.height >= 2
        {
            let mut lines =
                crate::tui::wrap_line(&Line::styled(exp, crate::theme::muted()), body_w);
            let limit = usize::from(preview.height - 1);
            if lines.len() > limit {
                lines.truncate(limit);
                let last = &mut lines[limit - 1];
                let (prefix, _) =
                    crate::tui::truncate_prefix(&last.to_string(), body_w.saturating_sub(1));
                *last = Line::styled(format!("{}…", prefix.trim_end()), crate::theme::muted());
            }
            let div_y = preview.bottom() - lines.len() as u16 - 1;
            frame.buffer_mut().set_string(
                preview.x,
                div_y,
                "─".repeat(body_w),
                crate::theme::panel_border(),
            );
            frame.render_widget(
                Paragraph::new(lines),
                Rect::new(
                    preview.x,
                    div_y + 1,
                    preview.width,
                    preview.bottom() - div_y - 1,
                ),
            );
        }

        (layout, controls)
    }
}
