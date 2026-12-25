//! the card body projection. One implementation of terminal/read/
//! search/diff/web/generic result formatting for every surface; all rows are
//! wrapped at the card's inner width and prefixed with the shared
//! subordinate column (title text column + two display columns).

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_segmentation::UnicodeSegmentation;

use crate::fullscreen::read::Row;
use crate::i18n::{k, tr, tw};
use crate::tui::wrap_line;

use super::{ToolFacts, aux_style, body_style, object_style, presented_document};

/// One rendered body row plus its source-backed copy text. `copy` is `Some`
/// only when the visual row deliberately differs from the source bytes (the
/// narrow read/diff/search indent fallback); `None` means the rendered row is
/// the copy source.
#[derive(Debug, Clone)]
pub(crate) struct CardRow {
    pub(crate) line: Line<'static>,
    pub(crate) copy: Option<String>,
    pub(crate) read: Option<Row>,
}

/// Which body section the card actually rendered, so callers never have to
/// guess from tool names or `view.card` whether a structured body, file diff,
/// generic presenter document, or raw fallback was painted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CardBodyKind {
    None,
    Structured,
    FileChanges,
    GenericDocument,
    RawFallback,
}

/// Body rows for one card plus the actual section kind rendered. With `wrap`
/// every row is wrapped at `inner` and prefixed with `indent` display columns;
/// without it each source line stays one logical row, and the reader wraps it
/// at its own viewport width. Internal structures (line numbers, diff markers,
/// code indentation) are preserved in both modes. This is the single producer
/// of visual rows and their source-backed copy text.
pub(super) fn body_rows(
    facts: &ToolFacts<'_>,
    inner: usize,
    indent: usize,
    wrap: bool,
    preserve_indent: bool,
) -> (Vec<CardRow>, CardBodyKind) {
    let mut lines = Vec::new();
    let push_text = |out: &mut Vec<CardRow>, text: &str, style: Style| {
        for (raw, _) in super::detail::split_source_lines(text) {
            let line = Line::from(Span::styled(raw, style));
            push_wrapped(out, line, inner, indent, wrap, preserve_indent);
        }
    };
    let Some(view) = facts.view else {
        if let Some(raw) = super::title::raw_result_debug_text(facts.raw_result) {
            push_text(&mut lines, &raw, body_style());
        }
        let kind = if lines.is_empty() {
            CardBodyKind::None
        } else {
            CardBodyKind::RawFallback
        };
        return (lines, kind);
    };
    let mut kind = CardBodyKind::None;
    let card = view
        .get("card")
        .and_then(|value| value.as_str())
        .unwrap_or("generic");
    // Body ownership: the card's own structured result payload is the
    // presenter-owned body (read keeps its `NNNN │ ` gutter and internal
    // indentation, terminal its output, ...). A generic result envelope has no
    // such payload; when it is folded over a retained call header its visible
    // `content`/`text` document is the body instead. One rule for every card
    // and every surface: structured content wins, and the generic document is
    // only the empty-body fallback. This never preempts a genuine structured
    // result — the official `read` view carries both `lines` and a `content`
    // mirror, so the mirror must not replace its line-numbered projection.
    match card {
        "terminal" => {
            let settled_output = view
                .get("output")
                .and_then(|value| value.as_str())
                .filter(|output| !output.is_empty());
            let live_output = (!facts.settled && !facts.body.is_empty()).then_some(facts.body);
            if let Some(output) = settled_output.or(live_output) {
                push_text(&mut lines, output, body_style());
            }
        }
        "read" => lines.extend(read_rows(view, inner, indent, wrap)),
        "diff" => {
            if let Some(fc) = super::title::extract_file_change_facts(
                Some(view),
                facts.fallback_name,
                facts.raw_arguments,
                facts.result_meta,
                facts.raw_result,
                facts.settled,
                facts.failed,
                facts.result_is_error,
                facts.working_dir,
            ) {
                let palette = crate::theme::palette();
                let add_style = Style::default().fg(palette.accent_success);
                let del_style = Style::default().fg(palette.accent_error);
                for entry in &fc.entries {
                    if entry.conflicted {
                        let first = lines.len();
                        push_text(
                            &mut lines,
                            &format!("{}  {}", entry.display_path, tr(k::TL_FILE_CONFLICT)),
                            Style::default().fg(palette.warning),
                        );
                        restrict_rows(&mut lines[first..], 0..entry.display_path.len());
                        continue;
                    }
                    push_text(&mut lines, &entry.display_path, object_style());
                    for diff_line in &entry.diff_lines {
                        match diff_line {
                            super::title::FileDiffLine::HunkHeader(h) => {
                                push_text(&mut lines, h, aux_style());
                            }
                            super::title::FileDiffLine::Removed(raw) => {
                                push_prefixed(
                                    &mut lines,
                                    "- ".to_string(),
                                    raw,
                                    inner,
                                    indent,
                                    del_style,
                                    del_style,
                                    wrap,
                                );
                            }
                            super::title::FileDiffLine::Added(raw) => {
                                push_prefixed(
                                    &mut lines,
                                    "+ ".to_string(),
                                    raw,
                                    inner,
                                    indent,
                                    add_style,
                                    add_style,
                                    wrap,
                                );
                            }
                        }
                    }
                }
            }
        }
        "search" => {
            let shape = view
                .get("shape")
                .and_then(|value| value.as_str())
                .unwrap_or("matches");
            let total = view
                .get("total")
                .and_then(|value| value.as_u64())
                .unwrap_or(0);
            let truncated = view
                .get("truncated")
                .and_then(|value| value.as_bool())
                .unwrap_or(false);
            let suffix = if truncated { tr(k::VIEW_TRUNCATED) } else { "" };
            if shape == "paths" {
                if let Some(paths) = view.get("paths").and_then(|value| value.as_array()) {
                    for path in paths {
                        push_text(&mut lines, path.as_str().unwrap_or(""), object_style());
                    }
                }
                let total = tw!(k::VIEW_PATHS_TOTAL, "total" => total, "suffix" => suffix);
                push_chrome(&mut lines, &total, inner, indent, aux_style(), wrap);
            } else if let Some(files) = view.get("files").and_then(|value| value.as_array()) {
                for file in files {
                    let path = file
                        .get("path")
                        .and_then(|value| value.as_str())
                        .unwrap_or("?");
                    push_text(&mut lines, path, object_style());
                    if let Some(matches) = file.get("matches").and_then(|value| value.as_array()) {
                        for entry in matches {
                            let number = entry
                                .get("lineNumber")
                                .and_then(|value| value.as_u64())
                                .unwrap_or(0);
                            let text = entry
                                .get("line")
                                .and_then(|value| value.as_str())
                                .unwrap_or("");
                            push_prefixed(
                                &mut lines,
                                format!("{number:>4} │ "),
                                text,
                                inner,
                                indent,
                                aux_style(),
                                body_style(),
                                wrap,
                            );
                        }
                    }
                }
                let total = tw!(k::VIEW_MATCHES_TOTAL, "total" => total, "suffix" => suffix);
                push_chrome(&mut lines, &total, inner, indent, aux_style(), wrap);
            }
        }
        "web" => {
            let kind = view
                .get("kind")
                .and_then(|value| value.as_str())
                .unwrap_or("search");
            if kind == "search" {
                if let Some(sources) = view.get("sources").and_then(|value| value.as_array()) {
                    for source in sources {
                        let url = source
                            .get("url")
                            .and_then(|value| value.as_str())
                            .unwrap_or("");
                        let snippet = source
                            .get("snippet")
                            .and_then(|value| value.as_str())
                            .unwrap_or("");
                        push_text(
                            &mut lines,
                            url,
                            object_style().add_modifier(Modifier::UNDERLINED),
                        );
                        if !snippet.is_empty() {
                            push_text(&mut lines, snippet, body_style());
                        }
                    }
                }
            } else if let Some(url) = view.get("url").and_then(|value| value.as_str()) {
                let status = view
                    .get("statusCode")
                    .and_then(|value| value.as_u64())
                    .unwrap_or(0);
                let first = lines.len();
                push_text(&mut lines, &format!("{url} · HTTP {status}"), body_style());
                restrict_rows(&mut lines[first..], 0..url.len());
            }
        }
        _ => {}
    }
    if !lines.is_empty() {
        kind = if card == "diff" {
            CardBodyKind::FileChanges
        } else {
            CardBodyKind::Structured
        };
    }
    if lines.is_empty()
        && facts.fallback_name == "apply_patch"
        && let Some(fc) = super::title::extract_file_change_facts(
            Some(view),
            facts.fallback_name,
            facts.raw_arguments,
            facts.result_meta,
            facts.raw_result,
            facts.settled,
            facts.failed,
            facts.result_is_error,
            facts.working_dir,
        )
    {
        lines.extend(file_change_detail_rows(&fc, inner, indent, wrap));
        if !lines.is_empty() {
            kind = CardBodyKind::FileChanges;
        }
    }
    if lines.is_empty()
        && let Some(document) = presented_document(view)
    {
        push_text(&mut lines, &document, body_style());
        if !lines.is_empty() {
            kind = CardBodyKind::GenericDocument;
        }
    }
    (lines, kind)
}

/// Layered per-file diff rows (`M`/`A`/`D`, path, optional `+/−` counts,
/// `@@` hunk marker, and colored `−`/`+` lines) built from the single
/// evidenced `FileChangeFacts` model for Detailed and Debug views.
pub(crate) fn file_change_detail_rows(
    facts: &super::title::FileChangeFacts,
    inner: usize,
    indent: usize,
    wrap: bool,
) -> Vec<CardRow> {
    let mut lines = Vec::new();
    let palette = crate::theme::palette();
    let add_style = Style::default().fg(palette.accent_success);
    let del_style = Style::default().fg(palette.accent_error);
    let mod_style = Style::default().fg(palette.warning);

    let header = |lines: &mut Vec<CardRow>, line: Line<'static>| {
        let start = line.spans[0].content.len();
        let path = start..start + line.spans[1].content.len();
        let first = lines.len();
        push_wrapped(lines, line, inner, indent, wrap, false);
        restrict_rows(&mut lines[first..], path);
    };
    for entry in &facts.entries {
        if entry.conflicted {
            let header_line = Line::from(vec![
                Span::styled("?  ", mod_style),
                Span::styled(entry.display_path.clone(), object_style()),
                Span::styled(format!("  {}", tr(k::TL_FILE_CONFLICT)), mod_style),
            ]);
            header(&mut lines, header_line);
            continue;
        }
        let badge_style = match entry.kind {
            super::title::FileChangeKind::Add => add_style,
            super::title::FileChangeKind::Modify => mod_style,
            super::title::FileChangeKind::Delete => del_style,
        };
        let mut header_spans = vec![
            Span::styled(format!("{}  ", entry.kind.badge()), badge_style),
            Span::styled(entry.display_path.clone(), object_style()),
        ];
        if let (Some(a), Some(d)) = (entry.added, entry.deleted) {
            let mut parts = Vec::new();
            if a > 0 {
                parts.push(format!("+{a}"));
            }
            if d > 0 {
                parts.push(format!("−{d}"));
            }
            if !parts.is_empty() {
                header_spans.push(Span::styled(format!("  {}", parts.join(" ")), aux_style()));
            }
        }
        let header_line = Line::from(header_spans);
        header(&mut lines, header_line);

        let diff_indent = indent.saturating_add(3);
        let diff_inner = inner.saturating_sub(3).max(1);
        for diff_line in &entry.diff_lines {
            match diff_line {
                super::title::FileDiffLine::HunkHeader(h) => {
                    push_wrapped(
                        &mut lines,
                        Line::styled(h.clone(), aux_style()),
                        diff_inner,
                        diff_indent,
                        wrap,
                        false,
                    );
                }
                super::title::FileDiffLine::Removed(raw) => {
                    push_prefixed(
                        &mut lines,
                        "-".to_string(),
                        raw,
                        diff_inner,
                        diff_indent,
                        del_style,
                        del_style,
                        wrap,
                    );
                }
                super::title::FileDiffLine::Added(raw) => {
                    push_prefixed(
                        &mut lines,
                        "+".to_string(),
                        raw,
                        diff_inner,
                        diff_indent,
                        add_style,
                        add_style,
                        wrap,
                    );
                }
            }
        }
    }
    lines
}

/// Structured `read` rows plus the exact untrimmed source text of each
/// source line's first physical row. The copy text is `gutter + original
/// indentation + visible code fragment` (without the caller-owned outer
/// indent); continuation rows return `None` because their copy is derived
/// from the visible row, which carries no source indentation.
fn read_rows(view: &serde_json::Value, inner: usize, indent: usize, wrap: bool) -> Vec<CardRow> {
    let mut out = Vec::new();
    let Some(raw_lines) = view.get("lines").and_then(|value| value.as_array()) else {
        return out;
    };
    for raw in raw_lines {
        let number = raw
            .get("number")
            .and_then(|value| value.as_u64())
            .unwrap_or(0);
        let text = raw
            .get("text")
            .and_then(|value| value.as_str())
            .unwrap_or("");
        out.extend(prefixed_rows(
            format!("{number:>4} │ "),
            text,
            inner,
            indent,
            aux_style(),
            body_style(),
            wrap,
        ));
    }
    out
}

pub(super) fn push_chrome(
    lines: &mut Vec<CardRow>,
    text: &str,
    inner: usize,
    indent: usize,
    style: Style,
    wrap: bool,
) {
    let first = lines.len();
    push_wrapped(
        lines,
        Line::styled(text.to_owned(), style),
        inner,
        indent,
        wrap,
        false,
    );
    for row in &mut lines[first..] {
        row.read = None;
    }
}

fn restrict_rows(rows: &mut [CardRow], content: std::ops::Range<usize>) {
    for row in rows {
        row.read = row.read.take().and_then(|r| r.within(content.clone()));
    }
}

fn push_wrapped(
    lines: &mut Vec<CardRow>,
    line: Line<'static>,
    inner: usize,
    indent: usize,
    wrap: bool,
    preserve_indent: bool,
) {
    if !wrap {
        let bytes = indent..indent + line.to_string().len();
        lines.push(CardRow {
            line: indented_line(indent, line),
            copy: None,
            read: Some(Row::content(bytes)),
        });
        return;
    }
    let logical = line.to_string();
    let rows = if preserve_indent
        && (logical.starts_with(char::is_whitespace) || logical.ends_with(char::is_whitespace))
    {
        crate::fullscreen::wrap_plain(&logical, inner, line.spans[0].style)
    } else {
        wrap_line(&line, inner)
    };
    let mapped = Row::wrapped(&logical, &rows, None).collect::<Vec<_>>();
    for (row, mut read) in rows.into_iter().zip(mapped) {
        read.shift(indent);
        lines.push(CardRow {
            line: indented_line(indent, row),
            copy: None,
            read: Some(read),
        });
    }
}

/// Push one decorated source line with a stable prefix (line number, diff
/// marker). With wrapping the first physical row carries the prefix and
/// continuation rows align to the text column; without wrapping one logical
/// row is kept for the reader to wrap.
#[allow(clippy::too_many_arguments)]
fn push_prefixed(
    lines: &mut Vec<CardRow>,
    prefix: String,
    text: &str,
    inner: usize,
    indent: usize,
    prefix_style: Style,
    text_style: Style,
    wrap: bool,
) {
    lines.extend(prefixed_rows(
        prefix,
        text,
        inner,
        indent,
        prefix_style,
        text_style,
        wrap,
    ));
}

/// One decorated source line as paired visual/source rows. The first row
/// carries the exact untrimmed source copy (gutter + original indentation +
/// visible code fragment); continuation rows keep `None` because their copy is
/// fully represented by the visible row.
#[allow(clippy::too_many_arguments)]
fn prefixed_rows(
    prefix: String,
    text: &str,
    inner: usize,
    indent: usize,
    prefix_style: Style,
    text_style: Style,
    wrap: bool,
) -> Vec<CardRow> {
    let mut out = Vec::new();
    let keep_sign = matches!(prefix.as_str(), "+" | "-" | "+ " | "- ");
    let spaced = keep_sign && prefix.len() == 2;
    if !wrap {
        let mut read = Row::content(
            indent + if keep_sign { 0 } else { prefix.len() }..indent + prefix.len() + text.len(),
        );
        read.diff_gap = spaced;
        // Without wrapping, the source line keeps its exact indentation and
        // prefix, so the row itself is the copy source (the reader strips only
        // the outer UI indent).
        out.push(CardRow {
            line: Line::from(vec![
                Span::raw(" ".repeat(indent)),
                Span::styled(prefix, prefix_style),
                Span::styled(text.to_string(), text_style),
            ]),
            copy: None,
            read: Some(read),
        });
        return out;
    }
    use unicode_width::UnicodeWidthStr;
    let prefix_width = UnicodeWidthStr::width(prefix.as_str());
    let plain = |out: &mut Vec<CardRow>| {
        // Narrow degradation: the structured gutter cannot fit (or cannot
        // spare any column for the widest source cluster); keep the content
        // readable instead of overflowing the terminal column.
        push_wrapped(
            out,
            Line::from(Span::styled(text.to_owned(), text_style)),
            inner,
            indent,
            true,
            false,
        );
    };
    if prefix_width >= inner {
        plain(&mut out);
        return out;
    }
    let available = inner.saturating_sub(prefix_width).max(1);
    // `wrap_line` starts a fresh row empty and drops leading whitespace as a
    // bare separator. A structured source line owns its indentation, so split
    // it off, wrap the code within the remaining width, and re-attach it to
    // the first physical row.
    let code = text.trim_start_matches(|ch| ch == ' ' || ch == '\t');
    let leading = &text[..text.len() - code.len()];
    let leading_width = UnicodeWidthStr::width(leading);
    // The code column budget must fit the widest source cluster, not just an
    // ASCII column: a width-2 CJK/emoji cluster in a 1-column budget would
    // paint past the caller's content width.
    let code_reserve = code
        .graphemes(true)
        .map(UnicodeWidthStr::width)
        .max()
        .unwrap_or(1)
        .max(1);
    if available < code_reserve {
        plain(&mut out);
        return out;
    }
    // Narrow fallback: the gutter, the source indent and the widest code
    // cluster share one column budget. Trim whole leading characters only so
    // the first source cluster is never clipped; ordinary indentation is
    // untouched. The untrimmed indent remains the first row's copy source.
    let leading_budget = available.saturating_sub(code_reserve);
    let visual_leading = if leading_width > leading_budget {
        trim_leading_to_width(leading, leading_budget)
    } else {
        leading.to_string()
    };
    let visual_leading_width = UnicodeWidthStr::width(visual_leading.as_str());
    let code_width = available
        .saturating_sub(visual_leading_width)
        .max(code_reserve);
    let rows = wrap_line(
        &Line::from(Span::styled(code.to_string(), text_style)),
        code_width,
    );
    let mapped = Row::wrapped(code, &rows, None).collect::<Vec<_>>();
    for (index, (row, mut read)) in rows.into_iter().zip(mapped).enumerate() {
        let copy = (index == 0).then(|| {
            format!(
                "{prefix}{leading}{}",
                row.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect::<String>()
            )
        });
        let mut spans = Vec::with_capacity(row.spans.len() + 3);
        spans.push(Span::raw(" ".repeat(indent)));
        if index == 0 {
            spans.push(Span::styled(prefix.clone(), prefix_style));
            if !visual_leading.is_empty() {
                spans.push(Span::styled(visual_leading.clone(), text_style));
            }
        } else {
            spans.push(Span::raw(" ".repeat(prefix_width)));
        }
        read.shift(
            indent
                + if index > 0 {
                    prefix_width
                } else if keep_sign {
                    0
                } else {
                    prefix.len()
                },
        );
        read.include_prefix(
            index == 0,
            visual_leading.len() + if keep_sign { prefix.len() } else { 0 },
        );
        if spaced {
            read.spaced_diff(index == 0);
        }
        spans.extend(row.spans);
        out.push(CardRow {
            read: Some(read),
            line: Line::from(spans),
            copy,
        });
    }
    out
}

fn indented_line(indent: usize, row: Line<'static>) -> Line<'static> {
    let mut spans = Vec::with_capacity(row.spans.len() + 1);
    spans.push(Span::raw(" ".repeat(indent)));
    spans.extend(row.spans);
    Line::from(spans)
}

/// Trim a leading-whitespace run to at most `limit` display columns. Only
/// whole characters are kept, so a trimmed indent can never split a grapheme;
/// this runs only for the narrow fallback, never for ordinary indentation.
fn trim_leading_to_width(text: &str, limit: usize) -> String {
    use unicode_width::UnicodeWidthChar;
    let mut out = String::new();
    let mut width = 0usize;
    for ch in text.chars() {
        let char_width = UnicodeWidthChar::width(ch).unwrap_or(0);
        if width + char_width > limit {
            break;
        }
        out.push(ch);
        width += char_width;
    }
    out
}
