//! `DocDialog` standard template for scrollable text views & confirm dialogs.

use ratatui::layout::Rect;
use ratatui::text::Line;
use ratatui::widgets::Paragraph;
use unicode_width::UnicodeWidthStr;

use super::frame::{
    SheetFrameLayout, SheetFrameSpec, SheetSearchSpec, paint_scroll_thumb, paint_sheet_frame,
};

#[derive(Debug, Clone)]
pub(crate) struct DocButton {
    pub(crate) label: String,
    pub(crate) selected: bool,
}

pub(crate) trait DocDialogSource {
    fn title(&self) -> String;
    fn search(&self) -> Option<SheetSearchSpec> {
        None
    }
    fn lines(&self, width: usize) -> Vec<Line<'static>>;
    fn scroll(&self) -> usize;
    fn buttons(&self) -> Vec<DocButton> {
        Vec::new()
    }
    fn footer(&self) -> Option<String> {
        None
    }
}

pub(crate) struct DocDialog;

impl DocDialog {
    pub(crate) fn render(
        frame: &mut crate::terminal::Frame<'_>,
        area: Rect,
        source: &impl DocDialogSource,
    ) -> (SheetFrameLayout, Vec<Rect>) {
        Self::render_for_mode(
            frame,
            area,
            source,
            crate::fullscreen::ScreenMode::Fullscreen,
        )
    }

    pub(crate) fn render_for_mode(
        frame: &mut crate::terminal::Frame<'_>,
        area: Rect,
        source: &impl DocDialogSource,
        mode: crate::fullscreen::ScreenMode,
    ) -> (SheetFrameLayout, Vec<Rect>) {
        let probe_w = area.width.saturating_sub(8).clamp(24, 72) as usize;
        let probe_lines = source.lines(probe_w);
        let buttons = source.buttons();
        let btn_rows = usize::from(!buttons.is_empty());
        let preferred_width = probe_lines
            .iter()
            .map(|l| UnicodeWidthStr::width(l.to_string().as_str()))
            .max()
            .unwrap_or(36)
            .clamp(32, 80);

        let spec = SheetFrameSpec {
            title: source.title(),
            scope_badge: None,
            tabs: Vec::new(),
            search: source.search(),
            footer: source.footer(),
            preferred_width,
            preferred_rows: probe_lines.len() + btn_rows,
            max_height_limit: None,
            row_count: probe_lines.len(),
        };
        let mut layout = SheetFrameLayout::for_mode(area, &spec, mode);
        paint_sheet_frame(frame, &layout, &spec);

        let mut button_rects = Vec::new();
        if layout.body.is_empty() {
            return (layout, button_rects);
        }

        let body_w = layout.body.width as usize;
        let text_h = (layout.body.height as usize).saturating_sub(btn_rows);
        let lines = source.lines(body_w);
        let total = lines.len();
        let max_scroll = lines.len().saturating_sub(text_h);
        let scroll = source.scroll().min(max_scroll);
        layout.set_row_count(total);

        if text_h > 0 {
            let visible: Vec<Line<'static>> = lines.into_iter().skip(scroll).take(text_h).collect();
            frame.render_widget(
                Paragraph::new(visible),
                Rect::new(
                    layout.body.x,
                    layout.body.y,
                    layout.body.width,
                    text_h as u16,
                ),
            );
            let scrollbar = layout.scrollbar.map(|mut rect| {
                rect.height = text_h as u16;
                rect
            });
            paint_scroll_thumb(
                frame,
                scrollbar,
                scroll..(scroll + text_h).min(total),
                total,
            );
        }

        if !buttons.is_empty() && layout.body.height as usize > text_h {
            let btn_y = layout.body.y + text_h as u16;
            let mut bx = layout.body.x;
            for btn in &buttons {
                let text = if btn.selected {
                    format!("▎{} ", btn.label)
                } else {
                    format!(" {} ", btn.label)
                };
                let bw = (UnicodeWidthStr::width(text.as_str()) as u16)
                    .min(layout.body.right().saturating_sub(bx));
                if bw == 0 {
                    button_rects.push(Rect::default());
                    continue;
                }
                let rect = Rect::new(bx, btn_y, bw, 1);
                let style = if btn.selected {
                    crate::theme::selected_button_style()
                } else {
                    crate::theme::secondary_text()
                };
                frame.buffer_mut().set_string(rect.x, rect.y, text, style);
                button_rects.push(rect);
                bx = bx.saturating_add(bw + 2);
            }
        }

        (layout, button_rects)
    }

    pub(crate) fn summary_layout(base: Rect) -> SheetFrameLayout {
        let mut panel = base;
        let mut body = base;
        if base.width >= 66 && base.height >= 12 {
            panel = base.inner(ratatui::layout::Margin::new(2, 1));
            body = panel.inner(ratatui::layout::Margin::new(1, 1));
        }
        SheetFrameLayout {
            backdrop: base,
            panel,
            body,
            ..Default::default()
        }
    }

    pub(crate) fn paint_summary(
        frame: &mut crate::terminal::Frame<'_>,
        layout: &SheetFrameLayout,
        lines: Vec<Line<'static>>,
    ) {
        use ratatui::widgets::{Block, Clear};
        frame.render_widget(Clear, layout.backdrop);
        if layout.panel != layout.body {
            frame.render_widget(
                Block::bordered()
                    .border_type(ratatui::widgets::BorderType::Rounded)
                    .border_style(crate::theme::chevron()),
                layout.panel,
            );
        }
        frame.render_widget(
            Paragraph::new(lines).style(crate::theme::panel_surface()),
            layout.body,
        );
    }

    pub(crate) fn reader_layout(base: Rect) -> SheetFrameLayout {
        let preferred_width = ((base.width as usize * 9) / 10).clamp(54, 134);
        let preferred_rows = base.height.saturating_sub(14).max(5) as usize;
        let spec = SheetFrameSpec {
            preferred_width,
            preferred_rows,
            max_height_limit: None,
            ..SheetFrameSpec::default()
        };
        SheetFrameLayout::compute(base, &spec)
    }

    pub(crate) fn paint_reader(
        frame: &mut crate::terminal::Frame<'_>,
        layout: &SheetFrameLayout,
        lines: Vec<Line<'static>>,
    ) {
        paint_sheet_frame(frame, layout, &SheetFrameSpec::default());
        if !layout.body.is_empty() {
            frame.render_widget(Paragraph::new(lines), layout.body);
        }
    }
}
