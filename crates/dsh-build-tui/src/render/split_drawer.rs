//! Reusable bottom split-drawer container (`SplitDrawer`).
//!
//! In Fullscreen mode (when the terminal is tall/wide enough), it docks at the
//! bottom ~42% of the viewport and leaves the top ~58% (`host_area`) for the
//! main conversation timeline. In Minimal mode or compact terminals it falls
//! back to a framed full-area overlay so the chrome, title bar and `[×]`
//! close control remain consistent.

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};
use unicode_width::UnicodeWidthStr;

use crate::terminal::Frame;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SplitDrawerGeometry {
    pub outer: Rect,
    pub inner: Rect,
    pub close_hit: Option<Rect>,
    pub host_area: Option<Rect>,
}

/// Compute the split-drawer geometry for `area`.
///
/// When `split_possible` is true and `area` is at least 30×14, the drawer
/// occupies the bottom ~42% (clamped to `[8, height - 6]`) and `host_area`
/// holds the remaining top region. Otherwise `host_area` is `None` and the
/// drawer fills `area` with its rounded frame.
pub(crate) fn split_drawer_geometry(
    area: Rect,
    split_possible: bool,
    close_label: &str,
) -> SplitDrawerGeometry {
    if area.is_empty() {
        return SplitDrawerGeometry {
            outer: Rect::default(),
            inner: Rect::default(),
            close_hit: None,
            host_area: None,
        };
    }
    let (outer, host_area) = if split_possible && area.height >= 14 && area.width >= 30 {
        let drawer_h = ((u32::from(area.height) * 42) / 100)
            .max(8)
            .min(u32::from(area.height.saturating_sub(6))) as u16;
        let host_h = area.height.saturating_sub(drawer_h);
        (
            Rect::new(area.x, area.y + host_h, area.width, drawer_h),
            Some(Rect::new(area.x, area.y, area.width, host_h)),
        )
    } else {
        (area, None)
    };
    let inner = if outer.width >= 4 && outer.height >= 3 {
        Rect::new(
            outer.x.saturating_add(1),
            outer.y.saturating_add(1),
            outer.width.saturating_sub(2),
            outer.height.saturating_sub(2),
        )
    } else {
        outer
    };
    let close_text = format!("[{close_label}]");
    let close_w = UnicodeWidthStr::width(close_text.as_str()) as u16;
    let close_hit = (outer.width >= close_w + 6 && outer.height >= 2).then(|| {
        Rect::new(
            outer.right().saturating_sub(close_w + 2),
            outer.y,
            close_w,
            1,
        )
    });
    SplitDrawerGeometry {
        outer,
        inner,
        close_hit,
        host_area,
    }
}

/// Paint the rounded frame, title, status pill, bottom hint, and clickable `[×]`
/// close button for a `SplitDrawer`.
pub(crate) fn render_split_drawer_chrome(
    frame: &mut Frame<'_>,
    geom: &SplitDrawerGeometry,
    title: &str,
    status: Option<(&str, Style)>,
    bottom_hint: Option<&str>,
    close_label: &str,
    focused: bool,
) {
    let outer = geom.outer;
    if outer.is_empty() {
        return;
    }
    let p = crate::theme::palette();
    let border_style = if focused {
        Style::default().fg(p.accent_focus)
    } else {
        crate::theme::panel_border()
    };
    let bg_style = crate::theme::panel_surface();

    frame.render_widget(Clear, outer);
    frame.buffer_mut().set_style(outer, bg_style);

    if outer.width < 4 || outer.height < 3 {
        return;
    }

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(border_style)
        .style(bg_style);
    frame.render_widget(block, outer);

    // Top border: left title + status, right `[× close]`.
    let close_reserve = geom.close_hit.map_or(0, |rect| rect.width + 2);
    let left_budget = outer.width.saturating_sub(4).saturating_sub(close_reserve) as usize;
    if left_budget > 0 {
        let mut spans = vec![
            Span::raw(" "),
            Span::styled(
                title,
                Style::default()
                    .fg(p.text_primary)
                    .add_modifier(Modifier::BOLD),
            ),
        ];
        let mut used = 1 + UnicodeWidthStr::width(title);
        if let Some((badge, style)) = status {
            let badge_w = 3 + UnicodeWidthStr::width(badge);
            if used + badge_w + 1 <= left_budget {
                spans.push(Span::styled(" · ", crate::theme::muted()));
                spans.push(Span::styled(badge, style));
                used += badge_w;
            }
        }
        if used < left_budget {
            spans.push(Span::raw(" "));
        }
        let title_line = Line::from(spans);
        frame.render_widget(
            Paragraph::new(title_line),
            Rect::new(outer.x + 1, outer.y, left_budget as u16 + 1, 1),
        );
    }

    if let Some(close_rect) = geom.close_hit {
        let close_text = format!("[{close_label}]");
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                close_text,
                bg_style.fg(p.text_secondary).add_modifier(Modifier::BOLD),
            ))),
            close_rect,
        );
    }

    if let Some(hint) = bottom_hint
        && !hint.is_empty()
        && outer.height >= 3
        && outer.width >= 8
    {
        let max_w = outer.width.saturating_sub(4) as usize;
        let (clipped, _) = crate::tui::truncate_prefix(hint, max_w);
        if !clipped.is_empty() {
            let label = format!(" {clipped} ");
            let w = UnicodeWidthStr::width(label.as_str()) as u16;
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(label, crate::theme::muted()))),
                Rect::new(outer.x + 1, outer.bottom().saturating_sub(1), w, 1),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fullscreen_geometry_splits_top_host_and_bottom_drawer() {
        let geom = split_drawer_geometry(Rect::new(0, 0, 100, 30), true, "× 收起");
        let host = geom.host_area.expect("fullscreen tall terminal splits");
        assert_eq!(host.y, 0);
        assert_eq!(host.bottom(), geom.outer.y);
        assert_eq!(geom.outer.bottom(), 30);
        assert!(geom.outer.height >= 8);
        assert_eq!(geom.inner.x, geom.outer.x + 1);
        assert_eq!(geom.inner.y, geom.outer.y + 1);
        assert!(geom.close_hit.is_some());
    }

    #[test]
    fn minimal_or_short_geometry_uses_framed_full_area_without_host_split() {
        let minimal = split_drawer_geometry(Rect::new(0, 0, 100, 30), false, "× Hide");
        assert_eq!(minimal.host_area, None);
        assert_eq!(minimal.outer, Rect::new(0, 0, 100, 30));

        let short = split_drawer_geometry(Rect::new(0, 0, 80, 10), true, "× Hide");
        assert_eq!(short.host_area, None);
        assert_eq!(short.outer, Rect::new(0, 0, 80, 10));
    }
}
