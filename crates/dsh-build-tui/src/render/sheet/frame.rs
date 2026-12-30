//! Single-Source-of-Truth (`SheetFrameLayout`) geometry & backdrop dimming.
//!
//! Rendering and `UiRuntime` mouse hit-testing (`PointerTarget`) consume the
//! exact same `SheetFrameLayout` so coordinates can never drift.

use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::symbols;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear as PanelClear, Paragraph};
use std::ops::Range;
use unicode_width::UnicodeWidthStr;

use crate::render::frame::composer_hpad;

#[derive(Debug, Clone, Default)]
pub(crate) struct SheetSearchSpec {
    pub(crate) query: String,
    pub(crate) placeholder: String,
    pub(crate) focused: bool,
    pub(crate) editor: Option<crate::list_input::QueryEditor>,
}

#[derive(Debug, Clone)]
pub(crate) struct SheetFrameSpec {
    pub(crate) title: String,
    pub(crate) scope_badge: Option<String>,
    pub(crate) tabs: Vec<(String, bool)>,
    pub(crate) search: Option<SheetSearchSpec>,
    pub(crate) footer: Option<String>,
    pub(crate) preferred_width: usize,
    pub(crate) preferred_rows: usize,
    pub(crate) max_height_limit: Option<u16>,
    pub(crate) row_count: usize,
}

impl Default for SheetFrameSpec {
    fn default() -> Self {
        Self {
            title: String::new(),
            scope_badge: None,
            tabs: Vec::new(),
            search: None,
            footer: None,
            preferred_width: 60,
            preferred_rows: 10,
            max_height_limit: Some(24),
            row_count: 0,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct SheetFrameLayout {
    pub(crate) inline: bool,
    pub(crate) backdrop: Rect,
    pub(crate) panel: Rect,
    pub(crate) header: Rect,
    pub(crate) summary: Rect,
    pub(crate) tabs: Vec<Rect>,
    pub(crate) search: Option<Rect>,
    pub(crate) body: Rect,
    pub(crate) scrollbar: Option<Rect>,
    pub(crate) footer: Option<Rect>,
    pub(crate) row_rects: Vec<Rect>,
}

impl SheetFrameLayout {
    /// A page keeps the header, footer and hit regions fixed across list changes.
    pub(crate) fn page(area: Rect, mode: crate::fullscreen::ScreenMode) -> Self {
        let inline = mode == crate::fullscreen::ScreenMode::Minimal;
        let w = area.width.min(80);
        let h = area.height.min(24);
        let panel = Rect::new(
            area.x + (area.width - w) / 2,
            if inline {
                area.bottom() - h
            } else {
                area.y + (area.height - h) / 2
            },
            w,
            h,
        );
        let inset = if inline { 1 } else { 2 };
        let x = panel.x + inset;
        let width = w.saturating_sub(inset * 2);
        let footer_y = panel.bottom().saturating_sub(if inline { 1 } else { 2 });
        let top = panel.y + 1;
        let body = Rect::new(
            x,
            top,
            width,
            footer_y.saturating_sub(top + u16::from(h >= 9)),
        );
        Self {
            inline,
            backdrop: area,
            panel,
            header: Rect::new(x, panel.y, width, 1),
            body,
            footer: Some(Rect::new(x, footer_y, width, 1)),
            ..Self::default()
        }
    }

    pub(crate) fn take_top(&mut self, rows: u16) -> Rect {
        let height = rows.min(self.body.height);
        let top = Rect::new(self.body.x, self.body.y, self.body.width, height);
        self.body.y += height;
        self.body.height -= height;
        top
    }

    /// Returns whether the complete right-hand label fits beside the title.
    pub(crate) fn paint_page(
        &mut self,
        frame: &mut crate::terminal::Frame<'_>,
        title: &str,
        right: &str,
        footer: &str,
        danger: bool,
    ) -> bool {
        use crate::{selection::shorten_middle, theme};
        if self.panel.is_empty() {
            return false;
        }
        self.paint_surface(frame);
        let border = if danger {
            theme::destructive_styles().0
        } else if self.inline {
            theme::panel_border()
        } else {
            theme::page_border()
        };
        let heading = if danger {
            border
        } else {
            theme::primary_text()
        }
        .add_modifier(Modifier::BOLD);
        let unicode = crate::terminal_env::TerminalEnv::current().unicode;
        let mut block = Block::default()
            .borders(if self.inline {
                Borders::TOP
            } else {
                Borders::ALL
            })
            .border_set(if unicode {
                symbols::border::PLAIN
            } else {
                ascii_border()
            })
            .border_style(border);
        let width = usize::from(self.header.width);
        let title = shorten_middle(title, width);
        self.header.width = UnicodeWidthStr::width(title.as_str()) as u16;
        let room = width.saturating_sub(usize::from(self.header.width) + 3);
        let left = if self.inline { "" } else { " " };
        block = block.title(Span::styled(format!("{left}{title} "), heading));
        if !right.is_empty() && room >= 4 {
            let caption = shorten_middle(right, room);
            block = block.title(
                Line::styled(format!(" {caption} "), theme::panel_caption()).right_aligned(),
            );
        }
        frame.render_widget(block, self.panel);
        if let Some(rect) = self.footer {
            if self.panel.height >= 9 {
                let n = self.panel.width as usize;
                let rule = if !unicode {
                    "-".repeat(n)
                } else if self.inline || n < 2 {
                    "─".repeat(n)
                } else {
                    format!("├{}┤", "─".repeat(n - 2))
                };
                let separator = if danger {
                    border
                } else {
                    theme::panel_border()
                };
                frame
                    .buffer_mut()
                    .set_string(self.panel.x, rect.y - 1, rule, separator);
            }
            frame.render_widget(Paragraph::new(footer).style(theme::panel_caption()), rect);
        }
        right.is_empty() || (room >= 4 && UnicodeWidthStr::width(right) <= room)
    }

    fn paint_surface(&self, frame: &mut crate::terminal::Frame<'_>) {
        if !self.inline {
            render_sheet_backdrop(frame, self.backdrop, self.panel);
        }
        clear_overlay_wide_head(frame, self.panel);
        frame.render_widget(PanelClear, self.panel);
        frame.render_widget(
            Block::default().style(crate::theme::panel_surface()),
            self.panel,
        );
    }

    pub(crate) fn reserve_body_tail(&mut self, requested: u16, rows: usize) -> Rect {
        let height = requested.min(self.body.height.saturating_sub(1));
        self.body.height -= height;
        self.set_row_count(rows);
        Rect::new(self.body.x, self.body.bottom(), self.body.width, height)
    }

    pub(crate) fn set_row_count(&mut self, count: usize) {
        let body = self.body;
        self.row_rects = (body.top()..body.bottom())
            .take(count)
            .map(|y| Rect::new(body.x, y, body.width, 1))
            .collect();
        self.scrollbar =
            (count > usize::from(body.height) && body.height >= 2 && self.panel.width >= 20)
                .then(|| Rect::new(self.panel.right().saturating_sub(1), body.y, 1, body.height));
    }

    pub(crate) fn compute(area: Rect, spec: &SheetFrameSpec) -> Self {
        Self::for_mode(area, spec, crate::fullscreen::ScreenMode::Fullscreen)
    }

    pub(crate) fn for_mode(
        area: Rect,
        spec: &SheetFrameSpec,
        mode: crate::fullscreen::ScreenMode,
    ) -> Self {
        let inline = mode == crate::fullscreen::ScreenMode::Minimal;
        let backdrop = area;
        if area.width < 12 || area.height < 4 {
            return Self {
                backdrop,
                ..Self::default()
            };
        }

        let compact = area.height <= 9 || area.width < 52;
        let max_w = area
            .width
            .saturating_sub(if area.width <= 48 { 0 } else { 4 })
            .max(area.width.min(32))
            .min(110);
        let min_w = 28u16.min(max_w);
        let tabs_width = spec
            .tabs
            .iter()
            .map(|(label, _)| UnicodeWidthStr::width(label.as_str()) + 5)
            .sum::<usize>();
        let preferred_width = if !compact && spec.tabs.len() > 1 {
            spec.preferred_width.max(tabs_width)
        } else {
            spec.preferred_width
        }
        .max(UnicodeWidthStr::width(spec.title.as_str()) + 2)
        .max(spec.footer.as_deref().map_or(0, UnicodeWidthStr::width));
        let panel_w = u16::try_from(preferred_width.saturating_add(6))
            .unwrap_or(u16::MAX)
            .clamp(min_w, max_w)
            .min(area.width);

        let panel_w = if inline { area.width.min(110) } else { panel_w };
        let has_tabs = !compact && spec.tabs.len() > 1 && tabs_width + 6 <= usize::from(panel_w);
        let has_compact_tabs = compact && area.height > 9 && spec.tabs.len() > 1;
        let has_search = spec.search.is_some();
        let has_footer = spec.footer.is_some();
        let vpad = u16::from(area.height >= 13 && (!inline || area.height >= 20));
        let chrome_rows = 2
            + vpad * 2
            + u16::from(has_tabs || has_compact_tabs)
            + u16::from(has_search)
            + u16::from(has_footer);

        let height_limit = spec
            .max_height_limit
            .map_or(area.height, |lim| area.height.min(lim));
        let max_panel_h = if inline {
            height_limit.saturating_sub(if area.height >= 16 { 3 } else { 0 })
        } else if area.height >= 13 {
            height_limit.saturating_sub(2)
        } else {
            height_limit
        }
        .max(4)
        .min(area.height);

        let desired_h = u16::try_from(spec.preferred_rows)
            .unwrap_or(u16::MAX)
            .saturating_add(chrome_rows);
        let panel_h = desired_h.clamp(4, max_panel_h).min(area.height);

        let x = area.x + area.width.saturating_sub(panel_w) / 2;
        let y = if inline {
            area.bottom()
                .saturating_sub(panel_h + if area.height >= 16 { 3 } else { 0 })
        } else {
            area.y + area.height.saturating_sub(panel_h) / 2
        };
        let panel = Rect::new(x, y, panel_w, panel_h);

        let badge_width = (!has_tabs)
            .then_some(spec.scope_badge.as_deref())
            .flatten()
            .map_or(0, |badge| UnicodeWidthStr::width(badge) + 3);
        let title_width = if spec.title.trim().is_empty() {
            0
        } else {
            UnicodeWidthStr::width(spec.title.trim()) + 2 + badge_width
        };
        let header = Rect::new(
            panel.x.saturating_add(1),
            panel.y,
            title_width.min(usize::from(panel.width.saturating_sub(2))) as u16,
            1,
        );

        let inner = Rect::new(
            panel.x + 1,
            panel.y + 1,
            panel.width.saturating_sub(2),
            panel.height.saturating_sub(2),
        );
        let hpad = if compact {
            1.min(inner.width.saturating_sub(2) / 2)
        } else {
            composer_hpad(panel.width)
        };
        let content_x = inner.x + hpad;
        let content_w = inner.width.saturating_sub(hpad * 2).max(1);
        let mut cursor_y = inner.y + if panel.height >= 6 { vpad } else { 0 };
        let bottom_limit = inner
            .bottom()
            .saturating_sub(if panel.height >= 6 { vpad } else { 0 });

        let mut tabs_rects = Vec::new();
        if has_tabs && cursor_y < bottom_limit {
            let mut tx = content_x;
            for (label, _) in &spec.tabs {
                let w = (UnicodeWidthStr::width(label.as_str()) as u16 + 4)
                    .min(content_x + content_w - tx);
                if w < 4 {
                    tabs_rects.push(Rect::default());
                    continue;
                }
                tabs_rects.push(Rect::new(tx, cursor_y, w, 1));
                tx = (tx + w + 1).min(content_x + content_w);
            }
            cursor_y += 1;
        } else if has_compact_tabs && cursor_y < bottom_limit {
            cursor_y += 1;
        }

        let search = if has_search && cursor_y.saturating_add(1) < bottom_limit {
            let rect = Rect::new(content_x, cursor_y, content_w, 1);
            cursor_y += 1;
            Some(rect)
        } else {
            None
        };

        let footer = if has_footer && cursor_y.saturating_add(1) < bottom_limit {
            let fy = bottom_limit.saturating_sub(1);
            Some(Rect::new(content_x, fy, content_w, 1))
        } else {
            None
        };

        let body_bottom = footer.map_or(bottom_limit, |f| f.y);
        let body_h = body_bottom.saturating_sub(cursor_y);
        let body = Rect::new(content_x, cursor_y, content_w, body_h);

        let scrollbar = (spec.row_count > body_h as usize && body_h >= 2 && panel.width >= 20)
            .then(|| Rect::new(panel.right().saturating_sub(1), body.y, 1, body.height));

        let visible_rows = (body.height as usize).min(spec.row_count);
        let row_rects = (0..visible_rows)
            .map(|i| Rect::new(body.x, body.y + i as u16, body.width, 1))
            .collect();

        Self {
            inline,
            backdrop,
            panel,
            header,
            summary: Rect::default(),
            tabs: tabs_rects,
            search,
            body,
            scrollbar,
            footer,
            row_rects,
        }
    }
}

fn ascii_border() -> symbols::border::Set<'static> {
    symbols::border::Set {
        top_left: "+",
        top_right: "+",
        bottom_left: "+",
        bottom_right: "+",
        vertical_left: "|",
        vertical_right: "|",
        horizontal_top: "-",
        horizontal_bottom: "-",
    }
}

/// The panel must stay legible even when the terminal ignores DIM.
pub(crate) fn render_sheet_backdrop(
    frame: &mut crate::terminal::Frame<'_>,
    backdrop: Rect,
    panel: Rect,
) {
    crate::theme::apply_backdrop_dim(frame.buffer_mut(), backdrop, panel);
}

/// Paint the shared modal panel, border, header (with optional compact scope badge),
/// tabs, borderless `/ search` bar, and footer.
pub(crate) fn paint_sheet_frame(
    frame: &mut crate::terminal::Frame<'_>,
    layout: &SheetFrameLayout,
    spec: &SheetFrameSpec,
) {
    if layout.panel.is_empty() {
        return;
    }
    layout.paint_surface(frame);
    let border = if crate::terminal_env::TerminalEnv::current().unicode {
        symbols::border::ROUNDED
    } else {
        ascii_border()
    };
    let mut block = Block::default()
        .borders(if layout.inline {
            Borders::TOP
        } else {
            Borders::ALL
        })
        .border_set(border)
        .border_style(crate::theme::panel_border());

    if !spec.title.trim().is_empty() {
        let badge = spec
            .scope_badge
            .as_deref()
            .filter(|_| layout.tabs.is_empty());
        let badge_width = badge.map_or(0, |badge| UnicodeWidthStr::width(badge) + 3);
        let title_width = usize::from(layout.header.width).saturating_sub(badge_width + 2);
        let title = crate::selection::truncate(spec.title.trim(), title_width);
        let mut title_spans = vec![Span::styled(
            format!(" {title} "),
            crate::theme::panel_heading(),
        )];
        if let Some(badge) = badge {
            title_spans.push(Span::styled(format!("[{badge}] "), crate::theme::focus()));
        }
        block = block.title(Line::from(title_spans));
    }
    frame.render_widget(block, layout.panel);

    // Tabs + right-aligned `Tab` hint (or compact `‹ Active ›` at 44x12)
    if !layout.tabs.is_empty() {
        for ((label, active), rect) in spec.tabs.iter().zip(&layout.tabs) {
            if rect.is_empty() {
                continue;
            }
            let style = if *active {
                crate::theme::active_tab_style()
            } else {
                crate::theme::panel_caption()
            };
            let text = if *active {
                format!(" [{label}] ")
            } else {
                format!("  {label}  ")
            };
            let clipped = crate::selection::truncate(&text, rect.width as usize);
            frame
                .buffer_mut()
                .set_string(rect.x, rect.y, clipped, style);
        }
        if let Some(last) = layout.tabs.iter().rev().find(|r| !r.is_empty()) {
            let content_right = layout.body.right();
            let hint = crate::i18n::tr(crate::i18n::k::SHEET_TAB_SWITCH);
            let width = UnicodeWidthStr::width(hint) as u16;
            if last.right().saturating_add(width) < content_right {
                frame.buffer_mut().set_string(
                    content_right - width,
                    last.y,
                    hint,
                    crate::theme::muted(),
                );
            }
        }
    } else if layout.backdrop.height > 9 && layout.backdrop.width < 52 && spec.tabs.len() > 1 {
        if let Some((active_label, _)) = spec.tabs.iter().find(|(_, active)| *active) {
            let y = layout
                .search
                .map_or(layout.body.y, |s| s.y)
                .saturating_sub(1 + layout.summary.height);
            if y > layout.panel.y && layout.body.width >= 8 {
                let clipped = crate::selection::truncate(
                    active_label,
                    usize::from(layout.body.width).saturating_sub(6),
                );
                let pill = format!("  {clipped}  ");
                let pill_w = UnicodeWidthStr::width(pill.as_str()) as u16;
                let cx = layout.body.x + layout.body.width.saturating_sub(pill_w) / 2;
                frame
                    .buffer_mut()
                    .set_string(layout.body.x, y, "‹", crate::theme::muted());
                frame
                    .buffer_mut()
                    .set_string(cx, y, pill, crate::theme::active_tab_style());
                frame.buffer_mut().set_string(
                    layout.body.right().saturating_sub(1),
                    y,
                    "›",
                    crate::theme::muted(),
                );
            }
        }
    }

    // Borderless inline `/ search`
    if let (Some(search_spec), Some(rect)) = (&spec.search, layout.search) {
        let prefix = if search_spec.focused {
            crate::i18n::tw!(crate::i18n::k::RESUME_SEARCH, "q" => "")
        } else {
            "/ ".to_string()
        };
        let prefix_w = UnicodeWidthStr::width(prefix.as_str());
        let prefix_style = if search_spec.focused {
            crate::theme::focus().add_modifier(Modifier::BOLD)
        } else {
            crate::theme::muted()
        };
        let fitted;
        let (text, text_style) = if let Some(editor) = &search_spec.editor {
            fitted = editor.fitted_display(usize::from(rect.width).saturating_sub(prefix_w));
            (fitted.as_str(), crate::theme::primary_text())
        } else if search_spec.query.is_empty() {
            (search_spec.placeholder.as_str(), crate::theme::muted())
        } else {
            (search_spec.query.as_str(), crate::theme::primary_text())
        };
        let mut line = Line::from(vec![
            Span::styled(prefix, prefix_style),
            Span::styled(text.to_string(), text_style),
        ]);
        if line.width() > rect.width as usize {
            line = crate::tui::truncate_line(line, rect.width as usize);
        }
        frame.render_widget(Paragraph::new(line), rect);
    }

    // Footer
    if let (Some(footer), Some(rect)) = (&spec.footer, layout.footer) {
        let clipped = crate::selection::truncate(footer, rect.width as usize);
        frame
            .buffer_mut()
            .set_string(rect.x, rect.y, clipped, crate::theme::muted());
    }
}

pub(crate) fn paint_scroll_thumb(
    frame: &mut crate::terminal::Frame<'_>,
    track: Option<Rect>,
    window: Range<usize>,
    total: usize,
) {
    let Some(track) = track.filter(|track| track.height >= 2 && window.len() < total) else {
        return;
    };
    let height = usize::from(track.height);
    let thumb = (height * window.len() / total).max(1);
    let offset = (height - thumb) * window.start / (total - window.len());
    for y in track.y + offset as u16..track.y + (offset + thumb) as u16 {
        frame
            .buffer_mut()
            .set_string(track.x, y, "▏", crate::theme::muted());
    }
}

pub(crate) fn clear_overlay_wide_head(frame: &mut crate::terminal::Frame<'_>, rect: Rect) {
    // 左缘可能正好切在一个宽字符（CJK/emoji）中间：head 在矩形外一列、续格在
    // 矩形内。只 Clear 矩形会留下 head，终端无法拆开两列字形，实测会让左边框
    // 整列消失、底层文字从面板左缘透出（PTY 帧证据）。先把跨界的 head 清成
    // 空格，再铺不透明底；矩形外其余内容不受影响。
    if rect.width > 0 && rect.x > frame.area().x {
        let buf = frame.buffer_mut();
        for y in rect.top()..rect.bottom() {
            let head = (rect.x - 1, y);
            if buf[head].symbol().width() > 1 {
                buf[head].set_symbol(" ");
            }
        }
    }
}
