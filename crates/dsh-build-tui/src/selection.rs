//! Shared, stateless selection-row visuals.
//!
//! Every surface that lets the user move a cursor with Up/Down draws the same
//! three things: a non-color marker in a fixed gutter, display-column-aligned
//! fields with blank separation (never punctuation separators), and a focus
//! fill that covers the whole row/block instead of only the text. This module
//! owns those mechanics so a new picker does not reinvent them; it deliberately
//! knows nothing about keys, permissions, scrolling or the DSH protocol.
//!
//! Callers keep their own marker glyph and foreground hierarchy. `selected`
//! patches the selected fill and resolves every foreground through the
//! measured selected-role map (a fixed band must not inherit the terminal
//! default foreground), then extends the fill with blanks.

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// Width of the leading marker cell (`▸ ` / `› ` / two blanks).
pub(crate) const MARKER_GUTTER: usize = 2;

/// Blank separation between stable columns (replaces `·` separators).
pub(crate) const COLUMN_GAP: usize = 2;

/// Display width in terminal columns (CJK/emoji aware, never byte length).
pub(crate) fn display_width(text: &str) -> usize {
    UnicodeWidthStr::width(text)
}

/// Truncate to `max` display columns, keeping grapheme clusters whole and
/// marking a real cut with `…` inside the budget.
pub(crate) fn truncate(text: &str, max: usize) -> String {
    if max == 0 {
        return String::new();
    }
    if display_width(text) <= max {
        return text.to_string();
    }
    let budget = max.saturating_sub(1);
    let mut used = 0usize;
    let mut out = String::new();
    for cluster in text.graphemes(true) {
        let width = UnicodeWidthStr::width(cluster);
        if used + width > budget {
            break;
        }
        used += width;
        out.push_str(cluster);
    }
    // Do not leave a dangling blank before the ellipsis (the cut may land on
    // a word gap); the ellipsis itself always fits the reserved column.
    while out.ends_with(' ') {
        out.pop();
    }
    out.push('…');
    out
}

/// Keep both the family and the distinguishing suffix of a long identifier.
pub(crate) fn shorten_middle(text: &str, width: usize) -> String {
    if width < 3 || display_width(text) <= width {
        return truncate(text, width);
    }
    let mut remaining = (width - 1) / 2;
    let mut end = text.len();
    for (offset, cluster) in text.grapheme_indices(true).rev() {
        let Some(next) = remaining.checked_sub(display_width(cluster)) else {
            break;
        };
        remaining = next;
        end = offset;
    }
    let tail = &text[end..];
    let mut head = truncate(text, width - display_width(tail));
    head.push_str(tail);
    head
}

/// Fit `text` exactly into `width` display columns: truncate when too wide,
/// pad with blanks when too narrow.
pub(crate) fn pad_cell(text: &str, width: usize) -> String {
    let fitted = truncate(text, width);
    let used = display_width(&fitted);
    let mut out = fitted;
    if used < width {
        out.push_str(&" ".repeat(width - used));
    }
    out
}

/// Non-color marker cell occupying [`MARKER_GUTTER`] columns.
pub(crate) fn marker(selected: bool, glyph: &str) -> String {
    if selected {
        let fitted = truncate(glyph, MARKER_GUTTER.saturating_sub(1));
        let used = display_width(&fitted);
        format!("{fitted}{}", " ".repeat(MARKER_GUTTER.saturating_sub(used)))
    } else {
        " ".repeat(MARKER_GUTTER)
    }
}

/// Keep the gutter in normal video even when its row uses inverse video.
pub(crate) fn focus_marker(active: bool) -> Span<'static> {
    use crate::theme;
    Span::styled(
        marker(active, theme::single_cell(|g| &g.selection_bar)),
        theme::focus().remove_modifier(Modifier::REVERSED),
    )
}

/// A page row reserves the gutter for focus or a pending selection. Its
/// highlight starts at the first data column, including in reverse video.
pub(crate) fn page_row(
    mut cells: Vec<Span<'static>>,
    width: usize,
    focused: bool,
    pending: bool,
) -> Line<'static> {
    use crate::theme;
    let gutter = if pending {
        Span::styled(
            marker(true, theme::single_cell(|g| &g.timeline_notice)),
            theme::panel_caption(),
        )
    } else {
        focus_marker(focused)
    };
    let style = theme::selected_button_style();
    if focused {
        for cell in &mut cells {
            cell.style = style;
        }
    }
    cells.insert(0, gutter);
    let line = Line::from(cells);
    if focused {
        fill(line, width, style)
    } else {
        line
    }
}

pub(crate) fn right_cell(text: &str, width: usize) -> String {
    let text = shorten_middle(text, width);
    format!(
        "{}{text}",
        " ".repeat(width.saturating_sub(display_width(&text)))
    )
}

pub(crate) fn field_line(
    label: &str,
    indent: usize,
    value: &str,
    style: Style,
    width: usize,
) -> Line<'static> {
    let indent = indent.min(width);
    Line::from(vec![
        Span::styled(pad_cell(label, indent), crate::theme::panel_caption()),
        Span::styled(shorten_middle(value, width - indent), style),
    ])
}

/// Fit ordered column widths into `available` display columns.
///
/// Earlier columns are protected first: each gets up to `desired` as long as
/// its `min` fits, then the remaining width is handed out in column order.
/// Callers put the flexible field last and read its width from the last slot;
/// on very narrow screens the tail shrinks to zero instead of pushing the
/// identifying first column off-screen.
pub(crate) fn fit_columns(
    desired: &[usize],
    mins: &[usize],
    available: usize,
    gap: usize,
) -> Vec<usize> {
    let count = desired.len();
    if count == 0 {
        return Vec::new();
    }
    let gaps = gap.saturating_mul(count.saturating_sub(1));
    let mut remaining = available.saturating_sub(gaps);
    let mut widths = vec![0usize; count];
    for index in 0..count {
        let wanted = mins.get(index).copied().unwrap_or(1).min(desired[index]);
        let take = wanted.min(remaining);
        widths[index] = take;
        remaining -= take;
    }
    for index in 0..count {
        if remaining == 0 {
            break;
        }
        let extra = desired[index].saturating_sub(widths[index]).min(remaining);
        widths[index] += extra;
        remaining -= extra;
    }
    widths
}

/// Lay out stable leading columns plus one flexible trailing column.
///
/// `desired`/`mins` describe the fixed leading cells (name, provider, ...).
/// The flexible cell (description, detail) gets whatever remains after the
/// gaps, or `usize::MAX` when the caller has no width (tests/natural size).
/// Fixed cells never grow past their desired width, so the trailing cell is
/// the one that absorbs wide screens and disappears first on narrow ones.
pub(crate) fn fixed_and_flex(
    width: Option<usize>,
    desired: &[usize],
    mins: &[usize],
    gap: usize,
    has_flex: bool,
    flex_min: usize,
) -> (Vec<usize>, usize) {
    match width {
        None => (desired.to_vec(), usize::MAX),
        Some(total) => {
            let fixed_gaps = gap.saturating_mul(desired.len().saturating_sub(1));
            let reserve = if has_flex { gap + flex_min } else { 0 };
            let widths = fit_columns(desired, mins, total.saturating_sub(reserve), gap);
            let used = widths.iter().sum::<usize>() + fixed_gaps;
            let flex = total
                .saturating_sub(used)
                .saturating_sub(if has_flex { gap } else { 0 });
            (widths, flex)
        }
    }
}

/// Pad a line out to `width` with `fill` blanks (no-op when already wider).
/// Used for whole-row focus bands and alternating row stripes.
pub(crate) fn fill(mut line: Line<'static>, width: usize, fill: Style) -> Line<'static> {
    if width == 0 || width == usize::MAX {
        return line;
    }
    let used = line.width();
    if used < width {
        line.spans
            .push(Span::styled(" ".repeat(width - used), fill));
    }
    line
}

/// Paint the shared selection fill across the whole row and pad it to `width`.
///
/// The background is patched and every foreground is resolved through the
/// selected-role map; spans keep their hierarchy
/// and modifiers so status glyphs, hit highlights and secondary copy stay
/// distinguishable inside the focused row. `usize::MAX` is the unbounded
/// test/natural-width case: the fill still applies to the text, but no
/// synthetic trailing blanks are appended.
pub(crate) fn selected(line: Line<'static>, width: usize) -> Line<'static> {
    selected_at(crate::theme::color_support(), line, width)
}

/// Pure depth form of [`selected`] (tests pin 16-color/Mono readability).
pub(crate) fn selected_at(
    level: crate::theme::ColorSupport,
    mut line: Line<'static>,
    width: usize,
) -> Line<'static> {
    let style = crate::theme::selection_row_style_at(level);
    let primary = crate::theme::selection_primary_fg_at(level);
    line = line.patch_style(style);
    line.style = line.style.fg(primary).remove_modifier(Modifier::DIM);
    // A fixed blue band must never inherit the user's terminal default
    // foreground: every span is resolved through the measured selected-role
    // map (primary, secondary, or a readable semantic variant). DIM is dropped
    // because it would darken copy back into the band.
    let secondary = crate::theme::selection_secondary_fg_at(level);
    for span in &mut line.spans {
        // DIM marks muted copy (theme::muted()); keep that hierarchy on the
        // band instead of promoting it to body text.
        let mapped = if span.style.add_modifier.contains(Modifier::DIM) {
            secondary
        } else {
            crate::theme::selection_fg_at(level, span.style.fg)
        };
        span.style = span.style.fg(mapped).remove_modifier(Modifier::DIM);
    }
    fill(line, width, style)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn middle_truncation_keeps_clusters_and_both_ends() {
        let value = "路👩‍💻model-2026-e\u{301}甲";
        for width in 0..=display_width(value) {
            let cut = shorten_middle(value, width);
            assert!(display_width(&cut) <= width, "{cut}");
            assert!(!cut.ends_with('\u{200d}'));
            if width >= 9 {
                assert!(
                    cut.starts_with("路👩‍💻") && cut.ends_with("e\u{301}甲"),
                    "{cut}"
                );
            }
        }
    }

    #[test]
    fn truncate_keeps_graphemes_whole_and_marks_the_cut() {
        for cluster in ["👩‍💻", "🇨🇳", "👍🏽", "e\u{301}"] {
            let width = display_width(cluster);
            let input = format!("{cluster}{cluster}{cluster}");
            let fitted = truncate(&input, width * 2);
            assert!(display_width(&fitted) <= width * 2);
            assert!(display_width(&fitted) >= width);
            assert!(fitted.ends_with('…'));
            assert!(fitted.starts_with(cluster));
            assert_eq!(truncate(cluster, width), cluster);
            assert_eq!(
                truncate(cluster, width - 1),
                if width > 1 { "…" } else { "" }
            );
        }
        assert_eq!(truncate("abc", 0), "");
        assert_eq!(truncate("abc", 3), "abc");
    }

    #[test]
    fn pad_cell_uses_display_columns_not_bytes() {
        assert_eq!(pad_cell("中文", 6), "中文  ");
        assert_eq!(display_width(&pad_cell("中文", 3)), 3);
        assert_eq!(pad_cell("abcdef", 4), "abc…");
    }

    #[test]
    fn marker_keeps_a_stable_gutter() {
        assert_eq!(marker(true, "▸"), "▸ ");
        assert_eq!(marker(false, "▸"), "  ");
        assert_eq!(display_width(&marker(true, "▸")), MARKER_GUTTER);
    }

    #[test]
    fn columns_protect_the_first_field_and_shrink_the_tail() {
        assert_eq!(fit_columns(&[10, 8], &[4, 2], 30, 2), vec![10, 8]);
        assert_eq!(fit_columns(&[10, 8], &[4, 2], 20, 2), vec![10, 8]);
        assert_eq!(fit_columns(&[10, 8], &[4, 2], 12, 2), vec![8, 2]);
        assert_eq!(fit_columns(&[10, 8], &[4, 2], 5, 2), vec![3, 0]);
    }

    #[test]
    fn fixed_and_flex_keeps_stable_columns_and_shrinks_the_tail() {
        // Natural width leaves the flexible field unbounded.
        let (fixed, flex) = fixed_and_flex(None, &[8, 12], &[4, 4], 2, true, 4);
        assert_eq!(fixed, vec![8, 12]);
        assert_eq!(flex, usize::MAX);

        // 40 columns: fixed fields keep their content width, description gets
        // the remainder (40 - 8 - 12 - 2*2 = 16).
        let (fixed, flex) = fixed_and_flex(Some(40), &[8, 12], &[4, 4], 2, true, 4);
        assert_eq!(fixed, vec![8, 12]);
        assert_eq!(flex, 16);

        // Narrow: the identifying column survives, the provider shrinks, and
        // the flexible field disappears rather than pushing the name away.
        let (fixed, flex) = fixed_and_flex(Some(16), &[8, 12], &[4, 4], 2, true, 4);
        assert!(fixed[0] >= 4);
        assert!(fixed.iter().sum::<usize>() + 4 <= 16);
        assert_eq!(flex, 4);
    }

    #[test]
    fn selected_fills_the_whole_row_and_resolves_foregrounds() {
        let base = Style::default().fg(ratatui::style::Color::Yellow);
        let line = Line::from(vec![Span::styled("▸ item", base)]);
        let painted = selected(line, 10);
        assert_eq!(painted.width(), 10);
        assert_eq!(painted.style.bg, Some(crate::theme::selection_row_bg()));
        // The glyph keeps its semantic hue through the measured selected
        // variant; the line's default foreground is pinned too.
        assert_eq!(
            painted.spans[0].style.fg,
            Some(crate::theme::selection_fg_at(
                crate::theme::color_support(),
                Some(ratatui::style::Color::Yellow)
            ))
        );
        assert_eq!(painted.style.fg, Some(crate::theme::selection_primary_fg()));
        assert_eq!(
            painted.spans[1].style.bg,
            Some(crate::theme::selection_row_bg())
        );
        assert!(painted.spans[1].content.chars().all(|ch| ch == ' '));

        // Unbounded width is the natural-width/testing case: the focus fill is
        // still applied to the text, but no synthetic trailing blanks appear.
        let line = Line::from("x");
        let painted = selected(line, usize::MAX);
        assert_eq!(painted.to_string(), "x");
        assert_eq!(painted.style.bg, Some(crate::theme::selection_row_bg()));

        // Muted foregrounds resolve to secondary; semantic accents keep their
        // meaning through readable selected variants.
        let muted = Line::from(vec![
            Span::styled(
                "dim",
                Style::default()
                    .fg(ratatui::style::Color::DarkGray)
                    .add_modifier(Modifier::DIM),
            ),
            Span::styled("ok", Style::default().fg(ratatui::style::Color::Green)),
        ]);
        let painted = selected(muted, 6);
        assert_eq!(
            painted.spans[0].style.fg,
            Some(crate::theme::selection_secondary_fg())
        );
        assert!(!painted.spans[0].style.add_modifier.contains(Modifier::DIM));
        assert_eq!(
            painted.spans[1].style.fg,
            Some(crate::theme::selection_fg_at(
                crate::theme::color_support(),
                Some(ratatui::style::Color::Green)
            ))
        );
    }

    /// ANSI 7 is not a palette role: its RGB belongs to the terminal, and a
    /// stray `Color::Gray` span (queue buttons, task status, raw body) used to
    /// stay unremapped on the blue/16-color fill. It must resolve to the
    /// depth-safe selected secondary like every other muted role, and the
    /// controlled RGB depths must still clear 4.5:1 on the fill.
    #[test]
    fn selected_at_removes_line_level_dim() {
        let level = crate::theme::ColorSupport::detect();
        let line = Line::from("line").style(Style::default().add_modifier(Modifier::DIM));
        let painted = selected_at(level, line, 8);
        assert!(
            !painted.style.add_modifier.contains(Modifier::DIM),
            "line-level DIM must not darken the selected band"
        );
    }

    #[test]
    fn ansi_gray_copy_resolves_on_the_selected_fill_at_every_depth() {
        use crate::theme::{ColorSupport, selection_row_bg_at, selection_secondary_fg_at};
        use ratatui::style::Color;

        fn indexed_rgb(index: u8) -> (u8, u8, u8) {
            if index >= 232 {
                let v = 8 + (index - 232) * 10;
                (v, v, v)
            } else if index >= 16 {
                let i = index - 16;
                let steps = [0u8, 95, 135, 175, 215, 255];
                (
                    steps[(i / 36) as usize],
                    steps[((i / 6) % 6) as usize],
                    steps[(i % 6) as usize],
                )
            } else {
                panic!("unexpected ANSI-16 index {index}");
            }
        }
        fn rgb(color: Color) -> (u8, u8, u8) {
            match color {
                Color::Rgb(r, g, b) => (r, g, b),
                Color::Indexed(n) => indexed_rgb(n),
                other => panic!("expected RGB/indexed, got {other:?}"),
            }
        }
        fn linear(channel: u8) -> f64 {
            let c = channel as f64 / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        }
        fn luminance((r, g, b): (u8, u8, u8)) -> f64 {
            0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
        }
        fn contrast(a: Color, b: Color) -> f64 {
            let (a, b) = (luminance(rgb(a)), luminance(rgb(b)));
            let (hi, lo) = if a >= b { (a, b) } else { (b, a) };
            (hi + 0.05) / (lo + 0.05)
        }

        for level in [
            ColorSupport::TrueColor,
            ColorSupport::Ansi256,
            ColorSupport::Ansi16,
            ColorSupport::Mono,
        ] {
            let line = Line::from(vec![
                Span::styled(
                    "queued",
                    Style::default().fg(Color::Gray).add_modifier(Modifier::DIM),
                ),
                Span::styled("[cancel]", Style::default().fg(Color::Gray)),
            ]);
            let painted = selected_at(level, line, 20);
            let secondary = selection_secondary_fg_at(level);
            for span in &painted.spans {
                if span.style.fg.is_some() {
                    assert_eq!(span.style.fg, Some(secondary), "{level:?}");
                    assert!(
                        !span.style.add_modifier.contains(Modifier::DIM),
                        "{level:?}: selected gray copy must not stay dimmed"
                    );
                }
            }
            if matches!(level, ColorSupport::TrueColor | ColorSupport::Ansi256) {
                let ratio = contrast(secondary, selection_row_bg_at(level));
                assert!(
                    ratio >= 4.5,
                    "{level:?}: selected gray copy is {ratio:.2}:1 (< 4.5)"
                );
            }
        }
    }

    #[test]
    fn selected_at_resolves_muted_foregrounds_at_every_depth() {
        use crate::theme::{ColorSupport, selection_row_bg_at, selection_secondary_fg_at};
        for level in [
            ColorSupport::TrueColor,
            ColorSupport::Ansi256,
            ColorSupport::Ansi16,
            ColorSupport::Mono,
        ] {
            let line = Line::from(vec![
                Span::styled(
                    "dim",
                    Style::default()
                        .fg(ratatui::style::Color::DarkGray)
                        .add_modifier(Modifier::DIM),
                ),
                Span::styled("ok", Style::default().fg(ratatui::style::Color::Cyan)),
            ]);
            let painted = selected_at(level, line, 8);
            let secondary = selection_secondary_fg_at(level);
            assert_eq!(painted.style.bg, Some(selection_row_bg_at(level)));
            assert_eq!(painted.spans[0].style.fg, Some(secondary), "{level:?}");
            assert!(!painted.spans[0].style.add_modifier.contains(Modifier::DIM));
            if level != ColorSupport::Mono {
                assert_ne!(secondary, selection_row_bg_at(level), "{level:?}");
            }
            assert_eq!(
                painted.spans[1].style.fg,
                Some(crate::theme::selection_fg_at(
                    level,
                    Some(ratatui::style::Color::Cyan)
                )),
                "{level:?}: semantic accents keep a readable selected variant"
            );
            assert_eq!(painted.width(), 8);
        }
    }
}
