use super::{FileDiffLine, PatchRow, title::single_line};
use crate::{
    i18n::{k, tr},
    theme,
    tui::wrap_line,
};
use ratatui::{
    style::Style,
    text::{Line, Span},
};

fn action_style(action: &str) -> Style {
    match action {
        k::PATCH_ADD => theme::patch_applied(),
        k::PATCH_DELETE => theme::diff_del_style(),
        _ => theme::info(),
    }
}

fn stats(counts: Option<(usize, usize)>) -> Line<'static> {
    let mut line = Line::default();
    if let Some((a, d)) = counts {
        if a > 0 {
            line.push_span(Span::styled(format!("+{a}"), theme::patch_applied()));
        }
        if d > 0 {
            if a > 0 {
                line.push_span(" ");
            }
            line.push_span(Span::styled(format!("-{d}"), theme::diff_del_style()));
        }
    }
    line
}

fn heading(rows: &[PatchRow], failed: bool) -> (String, Style, Line<'static>) {
    let mut done = 0;
    let mut measured = 0;
    let (mut added, mut deleted) = (0, 0);
    for row in rows {
        if let PatchRow::File {
            status: k::PATCH_DONE,
            counts,
            ..
        } = row
        {
            done += 1;
            if let Some((a, d)) = counts {
                added += a;
                deleted += d;
                measured += 1;
            }
        }
    }
    let mut right = stats(Some((added, deleted)));
    if measured < done && !right.spans.is_empty() {
        right.spans.insert(
            0,
            Span::styled(format!("{} ", tr(k::PATCH_KNOWN)), theme::secondary_text()),
        );
    }
    let (label, accent) = if failed {
        let mut label = format!("✕ {}", tr(k::PATCH_FAILED));
        if let Some(PatchRow::Status(status) | PatchRow::File { status, .. }) = rows.first()
            && *status != k::PATCH_FAILED
        {
            label.push_str(&format!(" · {}", tr(status)));
        }
        if done > 0 {
            label.push_str(&format!(" · {} {done}", tr(k::PATCH_COMPLETED)));
        }
        (label, theme::diff_del_style())
    } else if let Some(PatchRow::Status(key @ (k::PATCH_SUCCESS | k::PATCH_UNCHANGED))) =
        rows.first()
    {
        (format!("✓ {}", tr(key)), theme::patch_applied())
    } else if done > 0 {
        (
            format!("✓ {} · {done}", tr(k::PATCH_DONE)),
            theme::patch_applied(),
        )
    } else {
        (tr(k::PATCH_UNKNOWN).to_owned(), theme::warning())
    };
    (label, accent, right)
}

fn aligned(left: Line<'static>, right: Line<'static>, width: usize) -> Vec<Line<'static>> {
    let mut lines = if left.width() <= width {
        vec![left]
    } else {
        wrap_line(&left, width)
    };
    if right.width() > width {
        lines.extend(wrap_line(&right, width));
    } else if right.width() > 0 {
        if lines
            .last()
            .is_none_or(|l| l.width() + 1 + right.width() > width)
        {
            lines.push(Line::default());
        }
        let last = lines.last_mut().unwrap();
        last.push_span(" ".repeat(width - last.width() - right.width()));
        last.spans.extend(right.spans);
    }
    lines
}

impl PatchRow {
    pub(crate) fn diff_lines(&self) -> impl Iterator<Item = (Line<'static>, bool)> {
        let diff = match self {
            Self::File { diff, .. } => diff.as_slice(),
            _ => &[],
        };
        diff.iter().map(|line| {
            (
                match line {
                    FileDiffLine::Added(text) => {
                        Line::styled(format!("+ {text}"), theme::patch_applied())
                    }
                    FileDiffLine::Removed(text) => {
                        Line::styled(format!("- {text}"), theme::diff_del_style())
                    }
                    FileDiffLine::HunkHeader(text) => Line::styled(text.clone(), theme::info()),
                },
                !matches!(line, FileDiffLine::HunkHeader(_)),
            )
        })
    }
}

pub(crate) struct PatchCard {
    pub(crate) read: crate::fullscreen::read::ReadRows,
    pub(crate) lines: Vec<Line<'static>>,
    files: Vec<(std::ops::Range<usize>, usize)>,
}

impl PatchCard {
    pub(crate) fn hit(&self, line: usize, col: usize) -> Option<usize> {
        let width = self.lines.get(line)?.width();
        if !(1..width.saturating_sub(1)).contains(&col) {
            return None;
        }
        self.files
            .iter()
            .find(|(range, _)| range.contains(&line))
            .map(|(_, index)| *index)
    }

    pub(crate) fn file_start(&self, index: usize) -> Option<usize> {
        self.files
            .iter()
            .find(|(_, i)| *i == index)
            .map(|(range, _)| range.start)
    }
}

pub(crate) fn patch_card(
    rows: &[PatchRow],
    width: usize,
    open: Option<usize>,
    collapsed: bool,
    failed: bool,
    reason: Option<&str>,
    raw_files: Option<&super::FileChangeFacts>,
) -> PatchCard {
    let mut files = Vec::new();
    let mut read = crate::fullscreen::read::ReadRows::default();
    let (label, accent, totals) = heading(rows, failed);
    let has_files = raw_files.is_none() && rows.iter().any(|r| matches!(r, PatchRow::File { .. }));
    let glyph = if !has_files {
        ""
    } else if collapsed {
        "▸ "
    } else {
        "▾ "
    };
    let inset = if failed {
        crate::fullscreen::anomaly_inset()
    } else {
        0
    };
    let available = width.saturating_sub(inset).max(1);
    let mut title = format!("{glyph}{} · {label}", tr(k::TOOL_ACTION_PATCH));
    if unicode_width::UnicodeWidthStr::width(title.as_str()) > available {
        title = format!("{glyph}{}", label.replace(" · ", " "));
    }
    let left = Line::from(Span::styled(title, accent.bold()));
    let mut lines = if left.width() > available {
        wrap_line(&left, available)
    } else if left.width() + totals.width() < available {
        aligned(left, totals, available)
    } else {
        vec![left]
    };
    if failed {
        let (accent, surface) = theme::failed_operation_styles();
        crate::fullscreen::paint_anomaly_rows(&mut lines, width, accent, surface, true);
    }
    let note = rows.iter().find_map(|r| {
        if let PatchRow::Note(text) = r {
            Some(text.as_str())
        } else {
            None
        }
    });
    if failed && let Some(text) = note.or(reason) {
        let text = super::fit(&single_line(text), width.saturating_mul(2));
        let wrapped = wrap_line(&Line::styled(text.clone(), theme::warning()), width.max(1));
        read.record(lines.len(), &text, &wrapped, None);
        lines.extend(wrapped);
    }
    if let Some(facts) = raw_files {
        for row in super::file_change_detail_rows(facts, width.saturating_sub(2).max(1), 2, true) {
            if let Some(slice) = row.read {
                read.put(lines.len(), slice);
            }
            lines.push(row.line);
        }
    }
    if collapsed || width < 6 || !has_files {
        return PatchCard { files, lines, read };
    }
    let inner = width - 4;
    let edge = if accent == theme::patch_applied() {
        theme::success()
    } else {
        accent
    };
    let border = |a, b| Line::styled(format!("{a}{}{b}", "─".repeat(width - 2)), edge);
    lines.push(border('╭', '╮'));
    let push = |lines: &mut Vec<Line<'static>>, mut line: Line<'static>, surface: Style| {
        let pad = inner.saturating_sub(line.width());
        for span in &mut line.spans {
            span.style = surface.patch(span.style);
        }
        line.spans.insert(0, Span::styled("│ ", edge));
        line.push_span(Span::styled(" ".repeat(pad), surface));
        line.push_span(Span::styled(" │", edge));
        lines.push(line);
    };
    let action_width = rows
        .iter()
        .filter_map(|row| match row {
            PatchRow::File { action, .. } => {
                Some(unicode_width::UnicodeWidthStr::width(tr(action)))
            }
            _ => None,
        })
        .max()
        .unwrap_or(0);
    for (index, row) in rows.iter().enumerate() {
        match row {
            PatchRow::Status(_) => {}
            PatchRow::Note(text) if note == Some(text.as_str()) => {}
            PatchRow::Note(text) => {
                let text = single_line(text);
                let wrapped = wrap_line(
                    &Line::from(Span::styled(text.clone(), theme::warning())),
                    inner,
                );
                read.record(lines.len(), &text, &wrapped, None);
                for line in wrapped {
                    read.prefix(lines.len(), "│ ".len());
                    push(&mut lines, line, theme::panel_surface());
                }
            }
            PatchRow::File {
                action,
                status,
                path,
                counts,
                diff,
            } => {
                let badge = action_style(action);
                let pad = action_width - unicode_width::UnicodeWidthStr::width(tr(action));
                let prefix = Span::styled(
                    format!(
                        "{} {}{} ",
                        if diff.is_empty() {
                            " "
                        } else if open == Some(index) {
                            "▾"
                        } else {
                            "▸"
                        },
                        tr(action),
                        " ".repeat(pad)
                    ),
                    theme::patch_badge(badge),
                );
                let path_width = inner.saturating_sub(prefix.width() + 1).max(1);
                let path = single_line(path);
                let paths = wrap_line(
                    &Line::from(Span::styled(path.clone(), theme::primary_text())),
                    path_width,
                );
                let label = prefix.content.len() + 1;
                for (i, mut row) in
                    crate::fullscreen::read::Row::wrapped(&path, &paths, None).enumerate()
                {
                    row.shift("│ ".len() + if i == 0 { label } else { 0 });
                    read.put(lines.len() + i, row);
                }
                let mut paths = paths.into_iter();
                let mut left = Line::from(prefix);
                left.push_span(" ");
                if let Some(first) = paths.next() {
                    left.spans.extend(first.spans);
                }
                let mut right = stats(*counts);
                if failed
                    && matches!(
                        *status,
                        k::PATCH_DONE | k::PATCH_FAILED | k::PATCH_SKIPPED | k::PATCH_UNKNOWN
                    )
                {
                    let label = match *status {
                        k::PATCH_DONE => k::PATCH_COMPLETED,
                        k::PATCH_FAILED => k::PATCH_NOT_COMPLETED,
                        other => other,
                    };
                    right.spans.insert(
                        0,
                        Span::styled(format!("{} ", tr(label)), theme::secondary_text()),
                    );
                }
                let start = lines.len();
                let surface = if *status == k::PATCH_FAILED {
                    theme::failed_operation_styles().1
                } else if open == Some(index) {
                    theme::panel_surface()
                } else {
                    Style::default().bg(theme::ratcn_theme().background)
                };
                for next in paths {
                    push(&mut lines, left, surface);
                    left = next;
                }
                for line in aligned(left, right, inner) {
                    push(&mut lines, line, surface);
                }
                if !diff.is_empty() {
                    files.push((start..lines.len(), index));
                }
                if open == Some(index) {
                    for (line, spaced) in row.diff_lines() {
                        let wrapped = wrap_line(&line, inner.saturating_sub(2).max(1));
                        for (i, mut slice) in
                            crate::fullscreen::read::Row::wrapped(&line.to_string(), &wrapped, None)
                                .enumerate()
                        {
                            if spaced {
                                slice.spaced_diff(i == 0);
                            }
                            read.put(lines.len() + i, slice);
                        }
                        for part in wrapped {
                            read.prefix(lines.len(), "│   ".len());
                            let mut indented = Line::from("  ");
                            indented.spans.extend(
                                part.spans
                                    .into_iter()
                                    .map(|span| span.patch_style(line.style)),
                            );
                            push(&mut lines, indented, theme::panel_surface());
                        }
                    }
                }
            }
        }
    }
    lines.push(border('╰', '╯'));
    PatchCard { lines, files, read }
}
