//! Reader search highlight painting.
//!
//! Search state itself lives with the reader (`fullscreen/reader.rs`): one
//! literal query, occurrences as `(block, logical line, byte range)` and a
//! current index. This module only turns those byte ranges back into styled
//! spans, crossing styled Markdown spans without changing any source bytes.

use ratatui::style::Modifier;
use ratatui::text::{Line, Span};

pub(super) struct Highlight {
    pub start: usize,
    pub end: usize,
    pub index: usize,
    pub current: bool,
}

/// Highlight byte ranges that cross span boundaries (styled Markdown/code).
/// Ranges are byte offsets in the rendered physical row's concatenated text.
pub(super) fn highlight_line(line: Line<'static>, ranges: &[Highlight]) -> Line<'static> {
    if ranges.is_empty() {
        return line;
    }
    let Line {
        spans,
        style,
        alignment,
    } = line;
    let mut out: Vec<Span<'static>> = Vec::new();
    let mut span_start = 0usize;
    for span in spans {
        let text = span.content.into_owned();
        let span_end = span_start + text.len();
        let mut local = 0usize;
        for Highlight {
            start,
            end,
            current,
            ..
        } in ranges
        {
            let start = (*start).max(span_start);
            let end = (*end).min(span_end);
            if start >= end {
                continue;
            }
            let start = start - span_start;
            let end = end - span_start;
            if start > local {
                out.push(Span::styled(text[local..start].to_string(), span.style));
            }
            out.push(Span::styled(
                text[start..end].to_string(),
                if *current {
                    let current = span
                        .style
                        .add_modifier(Modifier::BOLD | Modifier::UNDERLINED);
                    if style
                        .patch(span.style)
                        .add_modifier
                        .contains(Modifier::REVERSED)
                    {
                        current.remove_modifier(Modifier::REVERSED)
                    } else {
                        current.add_modifier(Modifier::REVERSED)
                    }
                } else {
                    span.style
                        .remove_modifier(Modifier::BOLD)
                        .add_modifier(Modifier::UNDERLINED)
                },
            ));
            local = end;
        }
        if local < text.len() {
            out.push(Span::styled(text[local..].to_string(), span.style));
        } else if local == 0 {
            out.push(Span::styled(text, span.style));
        }
        span_start = span_end;
    }
    let mut highlighted = Line::from(out);
    highlighted.style = style;
    highlighted.alignment = alignment;
    highlighted
}
