//! 从 `tui.rs` 移出的子模块（作为 `tui` 的子模块，可直接访问父模块私有项）。

use super::*;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// CJK-safe 前缀截断：返回 display 宽度 ≤ `max_w` 的最长前缀（不劈宽字符），
/// 以及是否丢弃了内容。
/// （20261101T071556）：把整行按显示宽度截到 `max_width`，并以
/// `…` 标记截断（与工具标题同一省略策略）。保留可见前段的 span 样式；宽字符
/// 不会被劈开。整行已放得下时原样返回。
pub(crate) fn truncate_line(line: Line<'static>, max_width: usize) -> Line<'static> {
    let max_width = max_width.max(1);
    if line.width() <= max_width {
        return line;
    }
    let line_style = line.style;
    let budget = max_width.saturating_sub(1);
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut used = 0usize;
    for span in line.spans {
        if used >= budget {
            break;
        }
        let mut head = String::new();
        let mut head_w = 0usize;
        for ch in span.content.chars() {
            let width = UnicodeWidthChar::width(ch).unwrap_or(0);
            if used + head_w + width > budget {
                break;
            }
            head.push(ch);
            head_w += width;
        }
        if !head.is_empty() {
            used += head_w;
            spans.push(Span::styled(head, span.style));
        }
    }
    let tail_style = spans.last().map_or(Style::default(), |span| span.style);
    spans.push(Span::styled("…", tail_style));
    Line::from(spans).patch_style(line_style)
}

/// the stateless sliding window for completion menus —
/// keeps the selected row inside a `max_rows` viewport so a long candidate
/// list can neither be silently clipped past the selection nor move the
/// highlight off-screen (选中盲移). Returns the `(start, end)` index range.
pub(crate) fn menu_window(total: usize, selected: usize, max_rows: usize) -> (usize, usize) {
    let max_rows = max_rows.max(1);
    if total <= max_rows {
        return (0, total);
    }
    let start = selected.saturating_sub(max_rows - 1).min(total - max_rows);
    (start, start + max_rows)
}

/// split candidate text into base/hit runs — characters at
/// the matcher's display-relative indices carry `hit_style`, the rest keeps
/// `base_style`. `None` indices (empty query) render one base run.
pub(crate) fn highlight_spans<'a>(
    text: &str,
    indices: Option<&[usize]>,
    base: Style,
    hit: Style,
) -> Vec<Span<'a>> {
    let Some(indices) = indices else {
        return vec![Span::styled(text.to_string(), base)];
    };
    let hit_set: std::collections::HashSet<usize> = indices.iter().copied().collect();
    let mut spans = Vec::new();
    let mut run = String::new();
    let mut run_hit = false;
    for (i, ch) in text.chars().enumerate() {
        let this_hit = hit_set.contains(&i);
        if this_hit != run_hit && !run.is_empty() {
            spans.push(Span::styled(
                std::mem::take(&mut run),
                if run_hit { hit } else { base },
            ));
        }
        run_hit = this_hit;
        run.push(ch);
    }
    if !run.is_empty() {
        spans.push(Span::styled(run, if run_hit { hit } else { base }));
    }
    spans
}

pub(crate) fn truncate_prefix(s: &str, max_w: usize) -> (String, bool) {
    let mut kept = String::new();
    let mut w = 0usize;
    for cluster in s.graphemes(true) {
        let cw = UnicodeWidthStr::width(cluster);
        if w + cw > max_w {
            break;
        }
        w += cw;
        kept.push_str(cluster);
    }
    let truncated = kept.len() < s.len();
    (kept, truncated)
}

#[cfg(test)]
mod grapheme_tests {
    use super::*;

    #[test]
    fn wrap_and_truncate_keep_extended_clusters_whole() {
        for cluster in ["👩‍💻", "🇨🇳", "👍🏽", "e\u{301}"] {
            let width = UnicodeWidthStr::width(cluster);
            let input = format!("{cluster}{cluster}{cluster}");
            let rows = wrap_line(&Line::from(input.clone()), width);
            assert_eq!(
                rows.iter().map(Line::to_string).collect::<Vec<_>>(),
                vec![cluster; 3]
            );
            assert_eq!(truncate_prefix(&input, width), (cluster.to_string(), true));
            assert_eq!(
                truncate_prefix(cluster, width),
                (cluster.to_string(), false)
            );
            assert_eq!(truncate_prefix(cluster, width - 1), (String::new(), true));
            // Narrower than a cluster: keep an intact overwide row, never
            // manufacture a lone ZWJ/modifier/combining scalar.
            assert_eq!(
                wrap_line(&Line::from(cluster.to_string()), 1)[0].to_string(),
                cluster
            );
        }
        assert_eq!(
            truncate_prefix("\u{200b}x", 0),
            ("\u{200b}".to_string(), true)
        );
    }

    #[test]
    fn truncate_line_marks_the_cut_keeps_styles_and_never_splits_a_wide_glyph() {
        let line = Line::from(vec![
            Span::styled("/review", Style::default().fg(Color::Cyan)),
            Span::raw("  ·  "),
            Span::styled("中文描述".repeat(20), crate::theme::muted()),
        ]);
        let out = truncate_line(line.clone(), 18);
        let text = out.to_string();
        let width = UnicodeWidthStr::width(text.as_str());
        assert!(
            (17..=18).contains(&width),
            "clip never exceeds the budget and never splits a wide glyph: {text:?}"
        );
        assert!(text.ends_with('…'), "clip is marked: {text:?}");
        assert_eq!(
            out.spans[0].style.fg,
            Some(Color::Cyan),
            "visible prefix keeps its style"
        );
        // 放得下时原样返回（不做无谓重排）。
        assert_eq!(
            truncate_line(line.clone(), 500).to_string(),
            line.to_string()
        );
    }

    #[test]
    fn styled_cluster_crossing_spans_has_one_glyph_and_preserves_surrounding_styles() {
        let red = Style::default().fg(Color::Red);
        let blue = Style::default().fg(Color::Blue);
        let mut line = Line::from(vec![Span::styled("a👩", red), Span::styled("‍💻b", blue)]);
        line.style = Style::default().bg(Color::Black);
        let rows = wrap_line(&line, 2);
        assert_eq!(
            rows.iter().map(Line::to_string).collect::<Vec<_>>(),
            ["a", "👩‍💻", "b"]
        );
        assert_eq!(rows[0].spans[0].style, red);
        assert_eq!(rows[1].spans[0].style, red);
        assert_eq!(rows[2].spans[0].style, blue);
        assert!(rows.iter().all(|row| row.style == line.style));
        let mut buffer = ratatui::buffer::Buffer::empty(Rect::new(0, 0, 2, 1));
        buffer.set_line(0, 0, &rows[1], 2);
        assert_eq!(
            buffer[(0, 0)].symbol(),
            "👩‍💻",
            "renderer gets one glyph, not split spans"
        );
        assert_eq!(buffer[(1, 0)].symbol(), " ");
    }

    #[test]
    fn hard_break_after_cluster_obeys_the_same_width_budget() {
        let rows = wrap_line(&Line::from("a 👩‍💻\nb"), 2);
        assert_eq!(
            rows.iter().map(Line::to_string).collect::<Vec<_>>(),
            ["a", "👩‍💻", "b"]
        );
    }

    #[test]
    fn narrow_table_keeps_all_cells_even_when_the_grid_cannot_fit() {
        let table = "|A|B|C|D|E|F|G|H|I|J|\n|---|---|---|---|---|---|---|---|---|---|\n|a|b|c|d|e|f|g|h|i|j|\n|1|2|3|4|5|6|7|8|9|10|\n";
        let rows = split_line_breaks(render_full_markdown_with_width(table, theme(), 30));
        let text = rows
            .iter()
            .map(Line::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(rows.iter().all(|r| r.width() <= 30), "{text}");
        for (i, c) in ('A'..='J').enumerate() {
            for value in [c.to_ascii_lowercase().to_string(), (i + 1).to_string()] {
                assert_eq!(
                    text.lines()
                        .filter(|line| *line == format!("{c}: {value}"))
                        .count(),
                    1,
                    "{text}"
                );
            }
        }
        for ambiguous in [
            table.replace("a|b", r"a\|b"),
            table.replace("a|b", "`a|b`"),
            table.replace("a|b", "a"),
            table.replace("a|b", "a|b|extra"),
        ] {
            assert!(unfittable_tables_as_literal_source(&ambiguous, 30).contains(&ambiguous));
        }
    }

    #[test]
    fn narrow_table_preserves_every_record() {
        let mut table = String::from("|类别|工具|结果|\n|---|---|---|\n");
        for i in 1..=9 {
            table.push_str(&format!("|类别{i}|tool{i}|结果{i}|\n"));
        }
        let lines = render_full_markdown_with_width(&table, theme(), 41);
        let text = lines
            .iter()
            .map(Line::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        for i in 1..=9 {
            assert!(
                text.contains(&format!("工具: tool{i}\n结果: 结果{i}")),
                "{text}"
            );
        }
    }

    #[test]
    fn constrained_markdown_tables_fit_and_keep_cell_text() {
        use unicode_width::UnicodeWidthStr;

        let markdown = "| 任务 | Job ID | 状态 | 最后输出 |\n| --- | --- | --- | --- |\n| 核心兼容检查（中文） | job-f3-core-91a27 | completed · exit 0 | 37 checks passed; review complete ✅ |\n| 长时压缩 / Narrow 🧭 | job-f3-stream-50c8 | running · 37% | 18/49 batches; 3 remain 🧪 |\n| 边缘输出校验 / Edge 🧪 | job-f3-edge-6d03 | failed · exit 1 | width mismatch; follow-up needed |\n| 等待中的补充任务 / Queue ✅ | job-f3-queue-7b21 | queued · 0% | waiting for prior batch |\n";

        for width in [120, 80, 60] {
            let lines =
                split_line_breaks(render_full_markdown_with_width(markdown, theme(), width));
            let rendered = lines
                .iter()
                .map(|line| {
                    let text = line.to_string();
                    assert!(
                        UnicodeWidthStr::width(text.as_str()) <= width,
                        "table line exceeds {width} display columns: {text:?}"
                    );
                    text
                })
                .collect::<Vec<_>>()
                .join("\n");
            assert!(rendered.contains('┌') && rendered.contains('└'));

            // Reassemble physical cell wraps by column before checking values;
            // flattening the full grid would interleave adjacent columns.
            let mut rows = Vec::new();
            let mut current: Option<Vec<String>> = None;
            for line in rendered.lines() {
                if line.starts_with('┌') || line.starts_with('├') {
                    if let Some(row) = current.take() {
                        rows.push(row);
                    }
                    continue;
                }
                if line.starts_with('└') {
                    if let Some(row) = current.take() {
                        rows.push(row);
                    }
                    break;
                }
                let Some(body) = line
                    .strip_prefix('│')
                    .and_then(|line| line.strip_suffix('│'))
                else {
                    continue;
                };
                let cells = body.split('│').collect::<Vec<_>>();
                assert_eq!(
                    cells.len(),
                    4,
                    "malformed table row at width {width}: {line:?}"
                );
                let row = current.get_or_insert_with(|| vec![String::new(); 4]);
                for (target, source) in row.iter_mut().zip(cells) {
                    target.push_str(source.trim());
                }
            }
            assert_eq!(rows.len(), 5, "expected header and four rows: {rendered}");
            let compact = |text: &str| {
                text.chars()
                    .filter(|ch| !ch.is_whitespace())
                    .collect::<String>()
            };
            let expected = [
                [
                    "核心兼容检查（中文）",
                    "job-f3-core-91a27",
                    "completed·exit0",
                    "37checkspassed;reviewcomplete✅",
                ],
                [
                    "长时压缩/Narrow🧭",
                    "job-f3-stream-50c8",
                    "running·37%",
                    "18/49batches;3remain🧪",
                ],
                [
                    "边缘输出校验/Edge🧪",
                    "job-f3-edge-6d03",
                    "failed·exit1",
                    "widthmismatch;follow-upneeded",
                ],
                [
                    "等待中的补充任务/Queue✅",
                    "job-f3-queue-7b21",
                    "queued·0%",
                    "waitingforpriorbatch",
                ],
            ];
            for (row, values) in rows.iter().skip(1).zip(expected) {
                for (cell, expected) in row.iter().zip(values) {
                    assert_eq!(
                        compact(cell),
                        expected,
                        "table cell mismatch at width {width}: {rendered}"
                    );
                }
            }
        }
    }

    #[test]
    fn table_with_impossible_grid_is_shown_as_literal_source() {
        use unicode_width::UnicodeWidthStr;

        let markdown = "| A | B | C | D | E |\n|---|---|---|---|---|\n| 1 | 2 | 3 | 4 | 5 |\n";
        // Five one-column cells need 5 * (1 content + 2 padding + 1 border)
        // + 1 final border = 21 display columns, so 20 cannot hold the grid.
        let logical = split_line_breaks(render_full_markdown_with_width(markdown, theme(), 20));
        assert_eq!(
            logical.iter().map(Line::to_string).collect::<Vec<_>>(),
            vec![
                "| A | B | C | D | E |",
                "|---|---|---|---|---|",
                "| 1 | 2 | 3 | 4 | 5 |",
            ],
            "the literal fallback must preserve the table source exactly"
        );
        let physical = logical
            .iter()
            .flat_map(|line| wrap_line(line, 20))
            .collect::<Vec<_>>();
        assert!(
            physical
                .iter()
                .all(|line| UnicodeWidthStr::width(line.to_string().as_str()) <= 20),
            "fallback rows must fit the budget: {physical:?}"
        );
        let text = physical
            .iter()
            .map(Line::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            !text.contains('┌') && !text.contains('│'),
            "no grid fragments may survive the fallback: {text}"
        );

        // The grid is back as soon as the geometry can hold it.
        let rendered = split_line_breaks(render_full_markdown_with_width(markdown, theme(), 21))
            .iter()
            .map(Line::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            rendered.contains("│ A │ B │ C │ D │ E │"),
            "a fitting grid must not be degraded: {rendered}"
        );
    }

    #[test]
    fn literal_table_fallback_keeps_neighbouring_markdown() {
        let markdown = "Intro **bold**\n\n| A | B | C | D | E |\n|---|---|---|---|---|\n| 1 | 2 | 3 | 4 | 5 |\n## After | heading\n";
        let rendered = split_line_breaks(render_full_markdown_with_width(markdown, theme(), 12))
            .iter()
            .map(Line::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            rendered.contains("Intro bold"),
            "prose keeps its Markdown rendering: {rendered}"
        );
        assert!(
            rendered.contains("| A | B | C | D | E |"),
            "the impossible table stays literal: {rendered}"
        );
        assert!(
            rendered.contains("After | heading"),
            "a following heading is not swallowed into the fallback: {rendered}"
        );
    }

    #[test]
    fn adjacent_tables_degrade_without_swallowing_the_preceding_line() {
        for (markdown, prefix) in [
            (
                "text before\n| A | B | C | D | E |\n|---|---|---|---|---|\n| 1 | 2 | 3 | 4 | 5 |\n",
                "text before\n```\n| A |",
            ),
            (
                "## Heading\n| A | B | C | D | E |\n|---|---|---|---|---|\n| 1 | 2 | 3 | 4 | 5 |\n",
                "## Heading\n```\n| A |",
            ),
        ] {
            let source = unfittable_tables_as_literal_source(markdown, 20);
            assert!(
                source.starts_with(prefix),
                "the preceding line must stay outside the fence: {source}"
            );
            assert!(
                source.contains("| 1 | 2 | 3 | 4 | 5 |\n```\n"),
                "the whole table source must be fenced: {source}"
            );
        }
    }

    #[test]
    fn up_to_three_space_indentation_is_a_table_but_four_is_code() {
        let table = "| A | B | C | D | E |\n|---|---|---|---|---|\n| 1 | 2 | 3 | 4 | 5 |\n";
        for indent in 1..=3 {
            let spaces = " ".repeat(indent);
            let markdown = table
                .lines()
                .map(|line| format!("{spaces}{line}\n"))
                .collect::<String>();
            let source = unfittable_tables_as_literal_source(&markdown, 20);
            assert!(
                source.contains(&format!("```\n{spaces}| A | B | C | D | E |")),
                "{indent}-space top-level table must degrade: {source}"
            );
        }

        let code =
            "    | A | B | C | D | E |\n    |---|---|---|---|---|\n    | 1 | 2 | 3 | 4 | 5 |\n";
        assert_eq!(
            unfittable_tables_as_literal_source(code, 20),
            code,
            "four spaces start indented code, not a top-level table"
        );
    }

    #[test]
    fn a_pipe_in_prose_does_not_start_a_table_without_a_leading_pipe() {
        let markdown = "text\nA | B | C | D | E\n---|---|---|---|---\n1 | 2 | 3 | 4 | 5\n";
        assert_eq!(
            unfittable_tables_as_literal_source(markdown, 4),
            markdown,
            "only a leading-pipe header may interrupt prose"
        );
    }

    #[test]
    fn piped_setext_heading_is_not_treated_as_a_table() {
        // `a | b` over `---` is a setext heading, not a GFM table; the locked
        // renderer's verdict decides, so the fallback leaves it untouched.
        let markdown = "a | b\n---\n";
        assert_eq!(unfittable_tables_as_literal_source(markdown, 4), markdown);
    }

    #[test]
    fn a_setext_heading_before_a_table_keeps_its_heading() {
        // `Title` over `---` is a heading underline, not a pipeless table
        // delimiter; only the adjacent impossible table is fenced, never the
        // heading that precedes it.
        let markdown =
            "Title\n---\n| A | B | C | D | E |\n|---|---|---|---|---|\n| 1 | 2 | 3 | 4 | 5 |\n";
        let source = unfittable_tables_as_literal_source(markdown, 4);
        assert!(
            source.starts_with("Title\n---\n```\n| A |"),
            "the setext heading must stay outside the fence: {source}"
        );
        assert!(
            source.ends_with("| 1 | 2 | 3 | 4 | 5 |\n```\n"),
            "the impossible table must still become literal source: {source}"
        );
    }

    #[test]
    fn quoted_tables_degrade_instead_of_breaking_their_borders() {
        use unicode_width::UnicodeWidthStr;

        let markdown = "> before\n>\n> | A | B | C | D | E |\n> |---|---|---|---|---|\n> | 1 | 2 | 3 | 4 | 5 |\n";
        let logical = split_line_breaks(render_full_markdown_with_width(markdown, theme(), 20));
        let rendered = logical
            .iter()
            .map(Line::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            rendered.contains("before") && rendered.contains("> | A | B | C | D | E |"),
            "quoted prose and the literal table source must survive: {rendered}"
        );
        assert!(
            !rendered.contains('┌') && !rendered.contains("│ A │ B │"),
            "no broken grid may survive the quoted fallback: {rendered}"
        );
        for line in &logical {
            for physical in wrap_line(line, 20) {
                let text = physical.to_string();
                assert!(
                    UnicodeWidthStr::width(text.as_str()) <= 20,
                    "physical row exceeds the width: {text:?}"
                );
            }
        }

        // The grid returns as soon as the width can hold it.
        let wide = split_line_breaks(render_full_markdown_with_width(markdown, theme(), 80))
            .iter()
            .map(Line::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            wide.contains("│ A │ B │ C │ D │ E │"),
            "a fitting quoted grid must not be degraded: {wide}"
        );
    }

    #[test]
    fn list_nested_tables_degrade_instead_of_breaking_their_borders() {
        use unicode_width::UnicodeWidthStr;

        let markdown = "- item\n\n    | A | B | C | D | E |\n    |---|---|---|---|---|\n    | 1 | 2 | 3 | 4 | 5 |\n";
        let logical = split_line_breaks(render_full_markdown_with_width(markdown, theme(), 20));
        let rendered = logical
            .iter()
            .map(Line::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            rendered.contains("item") && rendered.contains("| A | B | C | D | E |"),
            "the list item and the literal table source must survive: {rendered}"
        );
        assert!(
            !rendered.contains('┌') && !rendered.contains("│ A │ B │"),
            "no broken grid may survive the list fallback: {rendered}"
        );
        for line in &logical {
            for physical in wrap_line(line, 20) {
                let text = physical.to_string();
                assert!(
                    UnicodeWidthStr::width(text.as_str()) <= 20,
                    "physical row exceeds the width: {text:?}"
                );
            }
        }

        let wide = split_line_breaks(render_full_markdown_with_width(markdown, theme(), 80))
            .iter()
            .map(Line::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            wide.contains("│ A │ B │ C │ D │ E │"),
            "a fitting list-nested grid must not be degraded: {wide}"
        );
    }

    #[test]
    fn latex_normalization_keeps_the_table_fit_geometry() {
        let markdown = "| A | B |\n|---|---|\n| \\(x\\) | 1 |\n";
        // The renderer normalizes `\(x\)` to `$x$`, so the grid is 11 columns
        // wide and fits 12; the unnormalized source would measure 13.
        assert_eq!(
            unfittable_tables_as_literal_source(markdown, 12),
            markdown,
            "the fit decision must use the renderer's normalized cell widths"
        );
        assert!(
            unfittable_tables_as_literal_source(markdown, 8).starts_with("```\n"),
            "the normalized grid still cannot fit 8 columns"
        );
    }

    #[test]
    fn latex_before_a_table_keeps_the_rewrite_on_the_table_line() {
        let markdown =
            "\\(x\\) before\n| A | B | C | D | E |\n|---|---|---|---|---|\n| 1 | 2 | 3 | 4 | 5 |\n";
        let source = unfittable_tables_as_literal_source(markdown, 20);
        assert!(
            source.starts_with("\\(x\\) before\n```\n| A |"),
            "the fence must start at the table line, not the normalized offset: {source}"
        );
    }

    #[test]
    fn a_table_inside_a_quoted_fence_is_not_rewritten() {
        let markdown = "> ```text\n> | A | B | C | D | E |\n> |---|---|---|---|---|\n> | 1 | 2 | 3 | 4 | 5 |\n> ```\n";
        assert_eq!(
            unfittable_tables_as_literal_source(markdown, 20),
            markdown,
            "literal code inside a blockquote must stay byte-identical"
        );
    }

    #[test]
    fn a_quoted_table_stops_at_a_row_that_leaves_the_quote() {
        for (markdown, expected) in [
            (
                "> | A | B |\n> |---|---|\n| 1 | 2 |\n",
                "```\n> | A | B |\n> |---|---|\n```\n| 1 | 2 |\n",
            ),
            (
                "> | A | B |\n> |---|---|\n> > | 1 | 2 |\n",
                "```\n> | A | B |\n> |---|---|\n```\n> > | 1 | 2 |\n",
            ),
        ] {
            assert_eq!(
                unfittable_tables_as_literal_source(markdown, 8),
                expected,
                "the renderer ends a quoted table when a row changes quote depth"
            );
        }
    }

    #[test]
    fn a_table_inside_a_fenced_code_block_is_not_rewritten() {
        let markdown =
            "```text\n\n| A | B | C | D | E |\n|---|---|---|---|---|\n| 1 | 2 | 3 | 4 | 5 |\n```\n";
        assert_eq!(
            unfittable_tables_as_literal_source(markdown, 20),
            markdown,
            "literal code must stay byte-identical"
        );
    }
}

/// Split embedded newlines inside spans into separate lines. The streaming
/// markdown renderer emits multi-line spans, and the Paragraph composer would
/// otherwise reflow them into one wrapped paragraph, losing the author's line
/// breaks (found via the thinking-scroll frame tests).
pub(crate) fn split_line_breaks(lines: Vec<Line<'static>>) -> Vec<Line<'static>> {
    let mut out: Vec<Line<'static>> = Vec::new();
    for line in lines {
        let line_style = line.style;
        let alignment = line.alignment;
        let mut current: Vec<Span<'static>> = Vec::new();
        for span in line.spans {
            let mut pieces = span.content.split('\n');
            let first = pieces.next().unwrap_or("");
            current.push(Span::styled(first.to_string(), span.style));
            for piece in pieces {
                let mut split = Line::from(std::mem::take(&mut current));
                split.style = line_style;
                split.alignment = alignment;
                out.push(split);
                current.push(Span::styled(piece.to_string(), span.style));
            }
        }
        let mut split = Line::from(current);
        split.style = line_style;
        split.alignment = alignment;
        out.push(split);
    }
    out
}

/// Apply the dedicated Thinking body role to one Markdown-rendered span.
///
/// Body text (and unstyled spans) resolve to `palette().thinking`; semantic
/// spans such as inline code, links and headings keep their own color.
/// Grok's terminal theme de-emphasizes reasoning with SGR DIM on the default
/// foreground, so terminal-native thinking carries the same non-color cue.
pub(crate) fn thinking_span(span: Span<'static>) -> Span<'static> {
    let p = crate::theme::palette();
    let style = match span.style.fg {
        None => span.style.fg(p.thinking),
        Some(fg) if fg == p.md_text => span.style.fg(p.thinking),
        Some(_) => span.style,
    };
    if matches!(
        crate::theme::color_support(),
        crate::theme::ColorSupport::Mono | crate::theme::ColorSupport::Ansi16
    ) {
        Span::styled(span.content, style.add_modifier(Modifier::DIM))
    } else {
        Span::styled(span.content, style)
    }
}

pub(crate) fn render_thinking_commit(
    lines: &[Line<'static>],
    width: usize,
    collapsed: bool,
) -> Vec<Line<'static>> {
    let lines = split_line_breaks(lines.to_vec());
    // `/thinking off`: print the non-hidden title (with a real line count) and
    // keep the body out. Native scrollback is read-only, so this only applies
    // to commits that have not printed yet; existing history is untouched.
    if collapsed {
        return vec![Line::from(Span::styled(
            tw!(k::THINKING_COLLAPSED, "n" => lines.len().max(1)),
            crate::theme::muted(),
        ))];
    }
    // `/thinking on` / auto: the committed thinking block is the full text.
    let mut rendered = vec![Line::from(Span::styled(
        "▾ Thinking",
        Style::default()
            .fg(crate::theme::palette().gray)
            .add_modifier(Modifier::BOLD),
    ))];
    // thinking 头行后强制 1 空行（Grok thinking.rs
    // maybe_prepend_header: header + blank）。
    rendered.push(Line::from(""));
    for line in lines {
        let mapped = Line::from(
            line.spans
                .into_iter()
                .map(thinking_span)
                .collect::<Vec<_>>(),
        );
        rendered.extend(wrap_line(&mapped, width));
    }
    if rendered.len() == 1 {
        rendered.push(Line::from(""));
    }
    rendered
}

/// Markdown render style for the TUI (目标规格 — markdown 全要素着色).
///
/// Terminal-native mapping: body and muted copy inherit the terminal default,
/// headings carry hierarchy with weight/underline, and semantic elements use
/// named ANSI colours. Heading `#`/fence markers stay hidden
/// (width-preserving, upstream convention); h1–h6 bold (h1 underlined);
/// inline code ANSI cyan bold; untagged code blocks
/// render in body color, tagged ones get syntect with polarity-safe ANSI
/// tokens and no fixed code-block band.
/// Ratatui's imported ANSI names → anstyle's ANSI names. Ratatui calls ANSI
/// 7 `Gray` and ANSI 15 `White`; anstyle calls them `White` and `BrightWhite`.
fn anstyle_named(color: Color) -> Option<anstyle::Color> {
    use anstyle::AnsiColor;
    let ansi = match color {
        Color::Black => AnsiColor::Black,
        Color::Red => AnsiColor::Red,
        Color::Green => AnsiColor::Green,
        Color::Yellow => AnsiColor::Yellow,
        Color::Blue => AnsiColor::Blue,
        Color::Magenta => AnsiColor::Magenta,
        Color::Cyan => AnsiColor::Cyan,
        Color::Gray => AnsiColor::White,
        Color::DarkGray => AnsiColor::BrightBlack,
        Color::LightRed => AnsiColor::BrightRed,
        Color::LightGreen => AnsiColor::BrightGreen,
        Color::LightYellow => AnsiColor::BrightYellow,
        Color::LightBlue => AnsiColor::BrightBlue,
        Color::LightMagenta => AnsiColor::BrightMagenta,
        Color::LightCyan => AnsiColor::BrightCyan,
        Color::White => AnsiColor::BrightWhite,
        Color::Reset | Color::Rgb(..) | Color::Indexed(_) => return None,
    };
    Some(anstyle::Color::Ansi(ansi))
}

pub(crate) fn md_style() -> MarkdownStyle {
    let p = crate::theme::palette();
    // The theme seam is terminal-native: named ANSI colors and Reset are the
    // normal case. Reset means "inherit", so it must produce no color at all
    // (anstyle has no terminal-default color).
    let color = |c: Color| -> Option<anstyle::Color> {
        match c {
            Color::Reset => None,
            Color::Rgb(r, g, b) => Some(anstyle::Color::Rgb(anstyle::RgbColor(r, g, b))),
            Color::Indexed(n) => Some(anstyle::Color::Ansi256(anstyle::Ansi256Color(n))),
            named => anstyle_named(named),
        }
    };
    let fg = |c: Color| -> anstyle::Style {
        match color(c) {
            Some(color) => anstyle::Style::new().fg_color(Some(color)),
            None => anstyle::Style::new(),
        }
    };
    let bg = |c: Color| -> anstyle::Style {
        match color(c) {
            Some(color) => anstyle::Style::new().bg_color(Some(color)),
            None => anstyle::Style::new(),
        }
    };
    let hidden_outer = |c: Color| fg(c).dimmed().hidden();
    MarkdownStyle {
        // Grok's terminal theme carries heading hierarchy with weight and
        // decoration, not color: h1 BOLD+UNDERLINED, h2–h6 BOLD.
        heading_inner: [
            fg(p.md_heading_h1).bold().underline(),
            fg(p.md_heading_h2).bold(),
            fg(p.md_heading_h3).bold(),
            fg(p.md_heading_h4).bold(),
            fg(p.md_heading_h5).bold(),
            fg(p.md_heading_h6).bold(),
        ],
        heading_outer: [
            hidden_outer(p.md_heading_h1),
            hidden_outer(p.md_heading_h2),
            hidden_outer(p.md_heading_h3),
            hidden_outer(p.md_heading_h4),
            hidden_outer(p.md_heading_h5),
            hidden_outer(p.md_heading_h6),
        ],
        strong_inner: fg(p.md_text).bold(),
        strong_outer: anstyle::Style::new().dimmed().hidden(),
        emphasis_inner: fg(p.md_text).italic(),
        emphasis_outer: anstyle::Style::new().dimmed().hidden(),
        strikethrough_inner: fg(p.md_text).strikethrough(),
        strikethrough_outer: anstyle::Style::new().dimmed().hidden(),
        inline_code_inner: fg(p.md_code).bold(),
        inline_code_outer: fg(p.md_code).dimmed().hidden(),
        blockquote_outer: fg(p.md_muted).dimmed(),
        task_checked: fg(p.md_task_checked),
        task_unchecked: fg(p.md_task_unchecked).dimmed(),
        list_item: fg(p.md_muted),
        rule: fg(p.md_muted),
        link_outer: fg(p.md_muted),
        link_text: fg(p.link_fg).underline(),
        link_url: fg(p.md_muted),
        link_title: fg(p.md_heading_h5),
        code_outer: fg(p.md_code).dimmed().hidden(),
        code_language: fg(p.md_heading_h3).hidden(),
        code_untagged: fg(p.md_text),
        code_background: bg(p.md_code_bg),
        table_outer: fg(p.md_heading_h2).hidden(),
        text: fg(p.md_text),
        math: fg(p.md_text).italic(),
    }
}

/// Render one complete Markdown snapshot through the same renderer used by
/// the live tail. This keeps paragraph and table layout stable when a turn
/// moves from streaming content into native scrollback.
pub(crate) fn render_full_markdown(text: &str, syntect: &Syntect) -> Vec<Line<'static>> {
    render_full_markdown_inner(text, syntect, None)
        .view()
        .lines
        .to_vec()
}

#[cfg(test)]
fn render_full_markdown_with_width(
    text: &str,
    syntect: &Syntect,
    width: usize,
) -> Vec<Line<'static>> {
    markdown_with_width(text, syntect, width)
        .0
        .view()
        .lines
        .to_vec()
}

/// Render a complete Markdown snapshot with tables constrained to the available
/// display width. The table renderer wraps cell contents before the outer TUI
/// line wrapper, preserving the grid and its column associations on resize.
/// Return generated fence positions so table fallbacks keep prose wrapping.
pub(crate) fn markdown_with_width(
    text: &str,
    syntect: &Syntect,
    max_table_width: usize,
) -> (StreamingMarkdownRenderer, Vec<usize>) {
    let width = max_table_width.max(1);
    let mut table_fences = Vec::new();
    let source = rewrite_tables(text, width, &mut table_fences);
    (
        render_full_markdown_inner(&source, syntect, Some(width)),
        table_fences,
    )
}

/// Degrade a structured table into vertical Key-Value cards on narrow viewports
/// (so columns never wrap into unreadable 1-char slivers).
pub(crate) fn render_kv_table_cards(
    headers: &[&str],
    rows: &[Vec<&str>],
    width: usize,
) -> Vec<Line<'static>> {
    let width = width.max(1);
    let mut out = Vec::new();
    for (idx, row) in rows.iter().enumerate() {
        if idx > 0 {
            out.push(Line::from(Span::styled(
                "─".repeat(width.min(24)),
                crate::theme::muted(),
            )));
        }
        for (col_idx, cell) in row.iter().enumerate() {
            let key = headers.get(col_idx).copied().unwrap_or("");
            let line = if key.is_empty() {
                Line::from(Span::styled(
                    (*cell).to_string(),
                    crate::theme::primary_text(),
                ))
            } else {
                Line::from(vec![
                    Span::styled(format!("{key}: "), crate::theme::muted()),
                    Span::styled((*cell).to_string(), crate::theme::primary_text()),
                ])
            };
            out.extend(wrap_line(&line, width));
        }
    }
    out
}

fn narrow_table(lines: &[&str], width: usize, impossible: bool) -> Option<String> {
    fn cells<'a>(line: &&'a str) -> Vec<&'a str> {
        let text = line.trim();
        let text = text.strip_prefix('|').unwrap_or(text);
        text.strip_suffix('|')
            .unwrap_or(text)
            .split('|')
            .map(str::trim)
            .collect()
    }
    if lines.len() < 3
        || lines
            .iter()
            .any(|line| line.contains(['\\', '`']) || line.trim_start().starts_with('>'))
    {
        return None;
    }
    let headers = cells(&lines[0]);
    let rows: Vec<_> = lines[2..].iter().map(cells).collect();
    if headers.len() < 2
        || (rows.len() == 1
            && (impossible
                || lines
                    .iter()
                    .all(|l| UnicodeWidthStr::width(l.trim()) <= width)))
        || rows.iter().any(|row| row.len() != headers.len())
    {
        return None;
    }
    Some(
        render_kv_table_cards(&headers, &rows, width)
            .iter()
            .map(Line::to_string)
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

#[cfg(test)]
fn unfittable_tables_as_literal_source(text: &str, width: usize) -> String {
    rewrite_tables(text, width, &mut Vec::new())
}

fn rewrite_tables(text: &str, width: usize, table_fences: &mut Vec<usize>) -> String {
    use xai_grok_markdown::{MarkdownBuffers, MarkdownParser, normalize_latex_delimiters};

    if !text.contains('|') {
        return text.to_string();
    }
    // The renderer normalizes LaTeX delimiters before parsing, which can
    // change cell widths; parse that same normalized text so the geometry
    // decision matches what the renderer will actually draw. Line numbers are
    // only reusable when normalization kept the line count (it joins only
    // multi-line display math), so fall back to the original source otherwise.
    let normalized = normalize_latex_delimiters(text);
    let parse_text = if normalized.lines().count() == text.lines().count() {
        normalized.as_str()
    } else {
        text
    };
    // The parser is the authority: it reports every table it would render —
    // including tables inside blockquotes and list items — and never a table
    // inside a code block.
    let tables = {
        let mut buffers = MarkdownBuffers::new();
        let parsed = MarkdownParser::new(parse_text, md_style(), &mut buffers, None)
            .max_table_width(Some(width))
            .parse();
        drop(parsed);
        buffers.table_replaces
    };
    let lines = text.split_inclusive('\n').collect::<Vec<_>>();
    let mut rewrites = Vec::new();
    for table in &tables {
        // The renderer leaves a table wider than the budget when the grid
        // cannot fit; narrow card rewrites are gated separately.
        let impossible = table
            .lines
            .iter()
            .any(|line| UnicodeWidthStr::width(line.as_str()) > width);
        if !impossible && width > 44 {
            continue;
        }
        // `range` is a byte offset into `parse_text`; its line number is the
        // same in `text` because normalization preserved the line count.
        let start = parse_text.as_bytes()[..table.range.start]
            .iter()
            .filter(|byte| **byte == b'\n')
            .count();
        let source_lines = table
            .line_source_offsets
            .iter()
            .copied()
            .max()
            .map_or(0, |last| last + 1);
        let end = start.saturating_add(source_lines).min(lines.len());
        if end > start {
            let cards = (width <= 44)
                .then(|| narrow_table(&lines[start..end], width, impossible))
                .flatten();
            if impossible || cards.is_some() {
                rewrites.push((start, end, cards));
            }
        }
    }
    if rewrites.is_empty() {
        return text.to_string();
    }
    rewrites.sort_unstable();

    let mut out = String::with_capacity(text.len() + rewrites.len() * 8);
    let mut index = 0;
    let mut output_line = 0;
    for (start, end, cards) in rewrites {
        if start < index {
            continue;
        }
        for line in &lines[index..start] {
            out.push_str(line);
        }
        // Fence the table's own source lines, container prefixes included, so
        // the renderer cannot draw a grid for them and every source character
        // (and the copy range) survives.
        let block = cards.unwrap_or_else(|| lines[start..end].concat());
        let fence = "`".repeat((longest_backtick_run(&block) + 1).max(3));
        output_line += start - index;
        table_fences.push(output_line);
        output_line += 2 + block.lines().count();
        out.push_str(&fence);
        out.push('\n');
        out.push_str(block.strip_suffix('\n').unwrap_or(&block));
        out.push('\n');
        out.push_str(&fence);
        out.push('\n');
        index = end;
    }
    for line in &lines[index..] {
        out.push_str(line);
    }
    out
}

fn longest_backtick_run(text: &str) -> usize {
    let mut longest = 0;
    let mut run = 0;
    for ch in text.chars() {
        if ch == '`' {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    longest
}

fn render_full_markdown_inner(
    text: &str,
    syntect: &Syntect,
    max_table_width: Option<usize>,
) -> StreamingMarkdownRenderer {
    let mut renderer = StreamingMarkdownRenderer::new(md_style(), true);
    renderer.set_max_table_width(max_table_width);
    renderer.push(text);
    renderer.finish(Some(syntect));
    renderer
}

/// The user-message bubble, shared by Minimal and Fullscreen.
///
/// Form: `❯ ` prefix (U+276F + space, 2 columns) in `accent_user`, body in
/// `text_primary`, every row after the first hang-indented 2 columns. Grok's
/// terminal-native user block has no band: the terminal canvas shows through
/// and BOLD distinguishes the message. `first_row_reserve` keeps `reserve`
/// columns of the first row unpainted so a caller can right-align a trailing
/// annotation (Fullscreen timestamp) without overflowing the row.
///
/// Returns bubble rows only — the surrounding vpad blank rows are the
/// caller's concern.
pub(crate) fn render_user_bubble_rows(
    text: &str,
    width: usize,
    first_row_reserve: usize,
) -> Vec<Line<'static>> {
    render_user_bubble_rows_bounded(text, width, first_row_reserve, None)
}

/// Collapsed user prompt (Grok `COLLAPSED_MAX_LINES`): the same `❯ ` bubble as
/// the expanded form, capped at `max_content_rows` physical content rows with
/// a ` …` tail on the last visible row when more content follows. Returns
/// content rows only — the Fullscreen caller owns the Grok vpad rows around it.
///
/// The cap is applied **while wrapping**, mirroring Grok's `wrap_prompt_lines`
/// (`max_lines` checked inside the per-logical-line loop): once the budget is
/// reached the remaining logical lines are never wrapped or allocated. This is
/// the only user-bubble renderer; the unbounded form above is the same path
/// with `max_content_rows = None`.
pub(crate) fn render_user_bubble_rows_limited(
    text: &str,
    width: usize,
    first_row_reserve: usize,
    max_content_rows: Option<usize>,
) -> Vec<Line<'static>> {
    render_user_bubble_rows_bounded(text, width, first_row_reserve, max_content_rows)
}

fn render_user_bubble_rows_bounded(
    text: &str,
    width: usize,
    first_row_reserve: usize,
    max_content_rows: Option<usize>,
) -> Vec<Line<'static>> {
    let width = width.max(1);
    let (prefix_style, body_style, pad_style) = crate::theme::user_bubble_surface_style()
        .unwrap_or_else(|| {
            let p = crate::theme::palette();
            let base = Style::default().add_modifier(Modifier::BOLD);
            (
                base.fg(p.accent_user),
                base.fg(p.text_primary),
                Style::default(),
            )
        });
    let prefix = format!("{} ", crate::theme::glyph(|g| &g.prompt_arrow));
    let prefix = prefix.as_str();
    const INDENT: &str = "  ";
    let content_width = width.saturating_sub(2).max(1);
    let first_content_width = content_width.saturating_sub(first_row_reserve).max(1);

    let trimmed = text.trim();
    let logical: Vec<&str> = if trimmed.is_empty() {
        vec![""]
    } else {
        trimmed.lines().collect()
    };
    let max = max_content_rows.filter(|max| *max > 0);
    let mut rows: Vec<Line<'static>> = Vec::new();
    let pad_to_first_row = width.saturating_sub(first_row_reserve).max(1);
    for (logical_idx, line_text) in logical.iter().enumerate() {
        let wrap_at = if logical_idx == 0 {
            first_content_width
        } else {
            content_width
        };
        // when a row cap is active, a line far wider
        // than the remaining budget is cut to a grapheme-safe prefix BEFORE
        // wrapping. The hidden tail is never wrapped or allocated (the same
        // bounded work Grok gets by checking `max_lines` inside its wrap loop).
        if let Some(max) = max {
            let remaining = max.saturating_sub(rows.len());
            if remaining > 0 {
                let budget = remaining.saturating_mul(wrap_at).max(1);
                let (head, cut) = grapheme_prefix(line_text, budget);
                if cut {
                    let wrapped = wrap_line(&Line::from(Span::styled(head, body_style)), wrap_at);
                    for (visual_idx, mut row) in wrapped.into_iter().enumerate() {
                        if rows.len() >= max {
                            break;
                        }
                        let is_first = logical_idx == 0 && visual_idx == 0;
                        let lead = if is_first { prefix } else { INDENT };
                        row.spans
                            .insert(0, Span::styled(lead.to_string(), prefix_style));
                        let pad_to = if is_first { pad_to_first_row } else { width };
                        rows.push(pad_row(row, pad_to, pad_style));
                    }
                    if let Some(last) = rows.pop() {
                        rows.push(truncate_row_tail(last, width));
                    }
                    return rows;
                }
            }
        }
        let wrapped = wrap_line(
            &Line::from(Span::styled((*line_text).to_string(), body_style)),
            wrap_at,
        );
        if wrapped.is_empty() {
            let is_first = logical_idx == 0;
            let lead = if is_first { prefix } else { INDENT };
            let pad_to = if is_first { pad_to_first_row } else { width };
            let row = pad_row(
                Line::from(Span::styled(lead.to_string(), prefix_style)),
                pad_to,
                pad_style,
            );
            let at_limit = max.is_some_and(|max| rows.len() + 1 >= max);
            let more = logical
                .get(logical_idx + 1..)
                .is_some_and(|rest| rest.iter().any(|line| !line.trim().is_empty()));
            if at_limit && more {
                rows.push(truncate_row_tail(row, width));
                return rows;
            }
            rows.push(row);
            if max.is_some_and(|max| rows.len() >= max) {
                return rows;
            }
            continue;
        }
        let wrapped_rows = wrapped.len();
        for (visual_idx, mut row) in wrapped.into_iter().enumerate() {
            let is_first = logical_idx == 0 && visual_idx == 0;
            let lead = if is_first { prefix } else { INDENT };
            row.spans
                .insert(0, Span::styled(lead.to_string(), prefix_style));
            let pad_to = if is_first { pad_to_first_row } else { width };
            let row = pad_row(row, pad_to, pad_style);
            let at_limit = max.is_some_and(|max| rows.len() + 1 >= max);
            // More content exists when this wrapped logical line has later
            // visual rows or any later logical line carries visible text.
            let more = visual_idx + 1 < wrapped_rows
                || logical
                    .get(logical_idx + 1..)
                    .is_some_and(|rest| rest.iter().any(|line| !line.trim().is_empty()));
            if at_limit && more {
                rows.push(truncate_row_tail(row, width));
                return rows;
            }
            rows.push(row);
            if max.is_some_and(|max| rows.len() >= max) {
                return rows;
            }
        }
    }
    rows
}

/// Longest grapheme-cluster prefix whose display width fits `max_cols`.
/// Returns `(prefix, truncated)`; iteration stops at the budget, so a huge
/// pasted line is never scanned/wrapped past the visible cap.
fn grapheme_prefix(text: &str, max_cols: usize) -> (String, bool) {
    let mut out = String::new();
    let mut used = 0usize;
    for cluster in text.graphemes(true) {
        let width = UnicodeWidthStr::width(cluster);
        if used + width > max_cols {
            return (out, true);
        }
        out.push_str(cluster);
        used += width;
    }
    (out, false)
}

/// Replace a bubble row's trailing blank fill with ` …`, keeping the row's
/// styles and never splitting a grapheme cluster or a wide glyph. The marker
/// occupies two display columns, exactly like Grok's `" …"`.
fn truncate_row_tail(mut row: Line<'static>, width: usize) -> Line<'static> {
    while row
        .spans
        .last()
        .is_some_and(|span| span.content.chars().all(|ch| ch == ' '))
    {
        row.spans.pop();
    }
    let marker_style = row.spans.last().map(|span| span.style).unwrap_or_default();
    let budget = width.saturating_sub(2).max(1);
    let mut out: Vec<Span<'static>> = Vec::new();
    let mut used = 0usize;
    'spans: for span in row.spans {
        let mut head = String::new();
        for cluster in span.content.graphemes(true) {
            let cluster_width = UnicodeWidthStr::width(cluster);
            if used + cluster_width > budget {
                if !head.is_empty() {
                    out.push(Span::styled(head, span.style));
                }
                break 'spans;
            }
            head.push_str(cluster);
            used += cluster_width;
        }
        if !head.is_empty() {
            out.push(Span::styled(head, span.style));
        }
    }
    out.push(Span::styled(" …", marker_style));
    pad_row(Line::from(out), width, Style::default())
}

/// Fill one bubble row to the full `width` with blank spaces so a trailing
/// annotation and the background fill never assume a band color.
pub(crate) fn pad_row(mut line: Line<'static>, width: usize, pad_style: Style) -> Line<'static> {
    let used: usize = line
        .spans
        .iter()
        .map(|span| UnicodeWidthStr::width(span.content.as_ref()))
        .sum();
    let pad = width.saturating_sub(used);
    if pad > 0 {
        line.spans.push(Span::styled(" ".repeat(pad), pad_style));
    }
    line
}

/// One unstyled blank row — the §3c vpad separator (Grok entry_renderer adds
/// vpad blank lines around vpad-enabled blocks, user prompt included).
pub(crate) fn vpad_line() -> Line<'static> {
    Line::from("")
}

/// Segment the concatenated text, so a source span boundary cannot bisect a
/// grapheme. A terminal glyph has one style: a cluster crossing style runs
/// inherits the style at its first byte; later clusters keep their own source
/// styles. Line-wide style/alignment remain on the returned lines.
fn styled_clusters(line: &Line<'static>) -> Vec<(String, Style)> {
    let text: String = line
        .spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect();
    let mut source = 0;
    let mut end = line.spans.first().map_or(0, |span| span.content.len());
    text.grapheme_indices(true)
        .map(|(start, cluster)| {
            while source + 1 < line.spans.len() && start >= end {
                source += 1;
                end += line.spans[source].content.len();
            }
            (cluster.to_string(), line.spans[source].style)
        })
        .collect()
}

/// Wrap by extended grapheme clusters and whole-cluster display columns.
/// Prefer word boundaries; an overlong word breaks only between clusters.
/// Trailing whitespace is trimmed and explicit newlines are hard breaks.
/// A cluster wider than the entire row stays whole on its own row.
/// `width == 0` returns the input unchanged.
pub fn wrap_line(line: &Line<'static>, width: usize) -> Vec<Line<'static>> {
    wrap_markdown_line(line, width, false)
}

pub(crate) fn wrap_markdown_line(
    line: &Line<'static>,
    width: usize,
    code: bool,
) -> Vec<Line<'static>> {
    if width == 0 || line.spans.is_empty() {
        return vec![line.clone()];
    }
    let clusters = styled_clusters(line);

    let mut out: Vec<Vec<(String, Style)>> = Vec::new();
    let mut cur: Vec<(String, Style)> = Vec::new();
    let mut cur_w = 0usize;
    let mut word: Vec<(String, Style)> = Vec::new();
    let mut word_w = 0usize;

    let flush_line = |out: &mut Vec<Vec<(String, Style)>>, cur: &mut Vec<(String, Style)>| {
        // Trim trailing whitespace (never leave a dangling space at EOL).
        while !code
            && cur
                .last()
                .is_some_and(|(c, _)| c.chars().all(char::is_whitespace))
        {
            cur.pop();
        }
        if !cur.is_empty() {
            out.push(std::mem::take(cur));
        }
    };

    for (ch, style) in clusters {
        let w = UnicodeWidthStr::width(ch.as_str());
        if ch == "\n" || ch == "\r\n" {
            // Hard break: close the pending word without overflowing the row.
            if cur_w + word_w > width && !cur.is_empty() {
                flush_line(&mut out, &mut cur);
            }
            cur.extend(std::mem::take(&mut word));
            word_w = 0;
            flush_line(&mut out, &mut cur);
            cur_w = 0;
            continue;
        }
        if code {
            if cur_w > 0 && cur_w + w > width {
                flush_line(&mut out, &mut cur);
                cur_w = 0;
            }
            cur.push((ch, style));
            cur_w += w;
            continue;
        }
        if ch.chars().all(char::is_whitespace) {
            // Word boundary: the pending word moves to the current line
            // (breaking before it when it would overflow); the separator
            // itself is kept only when the line still has room.
            if cur_w + word_w + w > width && !cur.is_empty() {
                flush_line(&mut out, &mut cur);
                cur_w = 0;
            }
            cur.extend(std::mem::take(&mut word));
            cur_w += word_w;
            word_w = 0;
            if !cur.is_empty() && cur_w + w <= width {
                cur.push((ch, style));
                cur_w += w;
            }
            continue;
        }
        if word_w + w > width && word_w > 0 {
            // The word itself exceeds the width: emit the current line, then
            // break the word cluster-by-cluster (CJK-safe — wide cells never split).
            flush_line(&mut out, &mut cur);
            cur_w = 0;
            for (wc, ws) in std::mem::take(&mut word) {
                let wc_w = UnicodeWidthStr::width(wc.as_str());
                if cur_w + wc_w > width && cur_w > 0 {
                    flush_line(&mut out, &mut cur);
                    cur_w = 0;
                }
                cur.push((wc, ws));
                cur_w += wc_w;
            }
            word_w = 0;
        }
        word.push((ch, style));
        word_w += w;
    }
    // Trailing word: keep it whole when it fits; otherwise emit the current
    // line and break the word cluster-by-cluster (wide cells never split).
    if !word.is_empty() {
        if cur_w + word_w > width && !cur.is_empty() {
            flush_line(&mut out, &mut cur);
            cur_w = 0;
        }
        let trailing = std::mem::take(&mut word);
        let trailing_w = word_w;
        if cur_w + trailing_w <= width {
            // Fits: append whole. (cur_w is deliberately not updated — the
            // line is flushed by content below; nothing reads cur_w after.)
            cur.extend(trailing);
        } else {
            for (wc, ws) in trailing {
                let wc_w = UnicodeWidthStr::width(wc.as_str());
                if cur_w + wc_w > width && cur_w > 0 {
                    flush_line(&mut out, &mut cur);
                    cur_w = 0;
                }
                cur.push((wc, ws));
                cur_w += wc_w;
            }
        }
    }
    flush_line(&mut out, &mut cur);

    if out.is_empty() {
        out.push(Vec::new());
    }
    out.into_iter()
        .map(|clusters| {
            // Merge adjacent same-style clusters back into spans.
            let mut spans: Vec<Span<'static>> = Vec::new();
            let mut cur_style: Option<Style> = None;
            let mut cur_text = String::new();
            for (ch, style) in clusters {
                if cur_style != Some(style) {
                    if !cur_text.is_empty() {
                        spans.push(Span::styled(
                            std::mem::take(&mut cur_text),
                            cur_style.unwrap_or_default(),
                        ));
                    }
                    cur_style = Some(style);
                }
                cur_text.push_str(&ch);
            }
            if !cur_text.is_empty() {
                spans.push(Span::styled(cur_text, cur_style.unwrap_or_default()));
            }
            Line {
                spans,
                style: line.style,
                alignment: line.alignment,
            }
        })
        .collect()
}

/// Normalize wide-char continuation cells in a committed buffer.
///
/// ratatui's `set_stringn` resets the cell AFTER a wide glyph to `" "` (a
/// literal space, `Cell::reset`). The live-region draw uses a buffer DIFF, so
/// those cells are skipped and never printed; but `insert_before` draws the
/// FULL buffer (`draw_lines` → `backend.draw`), and the crossterm backend
/// prints every cell — the `" "` continuation then shows as a visible space
/// after every CJK/wide glyph (and drifts the rest of the line right by one
/// column per wide char). Clearing the continuation symbols to `""` makes the
/// full draw emit zero columns for them, so wide glyphs render correctly in
/// native scrollback.
pub fn clear_wide_continuations(buf: &mut Buffer) {
    let width = buf.area.width as usize;
    for y in 0..buf.area.height {
        let mut x = 0usize;
        while x < width {
            let w = buf[((x as u16), y)].symbol().width();
            if w > 1 {
                let nx = x + 1;
                if nx < width {
                    buf[((nx as u16), y)].set_symbol("");
                }
                x = nx; // continuation cell already handled
            } else {
                x += 1;
            }
        }
    }
}

/// Format a Unix-epoch-ms timestamp as `YYYY-MM-DD HH:MM` (local).
pub(crate) fn format_ts(epoch_ms: f64, tz_offset_minutes: i64) -> String {
    // 语义：先把 UTC 瞬时按宿主偏移平移，再取 civil 时间。会话候选行
    // 的时间必须与宿主墙上时间一致（此前直接渲染 UTC，UTC+8 下差 8 小时，
    // 会把「刚刚那个会话」显示成下午）。
    let Some(shifted) = local_epoch_ms(epoch_ms, tz_offset_minutes) else {
        return String::new();
    };
    let secs = shifted.div_euclid(1000);
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let (y, m, d) = civil_from_days(days);
    let (hh, mm) = (rem / 3600, (rem % 3600) / 60);
    format!("{y:04}-{m:02}-{d:02} {hh:02}:{mm:02}")
}

/// apply the host timezone offset (JS `getTimezoneOffset` semantics —
/// minutes BEHIND UTC; UTC+8 → -480) to an epoch-ms instant. Returns the
/// shifted epoch-ms whose civil conversion renders the host's wall clock.
pub(crate) fn local_epoch_ms(epoch_ms: f64, tz_offset_minutes: i64) -> Option<i64> {
    if !epoch_ms.is_finite() {
        return None;
    }
    Some(epoch_ms as i64 - tz_offset_minutes as i64 * 60_000)
}

/// compact trailing timestamp for Timeline rows — same local day as
/// `now_ms` renders `HH:MM`, an earlier day renders `MM-DD HH:MM`. `None`
/// when the envelope time is absent/non-finite (honest degradation: the row
/// simply carries no timestamp).
pub(crate) fn format_ts_compact(
    time: Option<f64>,
    now_ms: i64,
    tz_offset_minutes: i64,
) -> Option<String> {
    let ms = local_epoch_ms(time?, tz_offset_minutes)?;
    let now_local = local_epoch_ms(now_ms as f64, tz_offset_minutes)?;
    let (days, rem) = (ms.div_euclid(86_400_000), ms.rem_euclid(86_400_000));
    let (hh, mm) = (rem / 3_600_000, (rem % 3_600_000) / 60_000);
    if days == now_local.div_euclid(86_400_000) {
        Some(format!("{hh:02}:{mm:02}"))
    } else {
        let (_, m, d) = civil_from_days(days);
        Some(format!("{m:02}-{d:02} {hh:02}:{mm:02}"))
    }
}

/// full Viewer-header timestamp `YYYY-MM-DD HH:MM:SS`.
pub(crate) fn format_ts_full(time: Option<f64>, tz_offset_minutes: i64) -> Option<String> {
    let ms = local_epoch_ms(time?, tz_offset_minutes)?;
    let secs = ms.div_euclid(1000);
    let (days, rem) = (secs.div_euclid(86400), secs.rem_euclid(86400));
    let (y, m, d) = civil_from_days(days);
    let (hh, mm, ss) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    Some(format!("{y:04}-{m:02}-{d:02} {hh:02}:{mm:02}:{ss:02}"))
}

/// compact token count (Grok `format_tokens_short` lineage, precision
/// lifted to match the contract example `约 -12.3k tok`):
/// `999` / `1.2k` / `12.3k` / `123k` / `1.2m` — one decimal below 100k and
/// below 1m, integers in between.
pub(crate) fn format_tokens_short(n: u64) -> String {
    if n < 1_000 {
        n.to_string()
    } else if n < 100_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else if n < 1_000_000 {
        format!("{}k", n / 1_000)
    } else {
        format!("{:.1}m", n as f64 / 1_000_000.0)
    }
}

/// durable duration format (Grok `format_duration` lineage):
/// `<10s → "4.4s"`, `<60s → "32s"`, `<1h → "2m5s"`, else `"1h2m"`.
pub(crate) fn format_duration_short(ms: u64) -> String {
    let secs = ms / 1000;
    if secs < 10 {
        format!("{:.1}s", ms as f64 / 1000.0)
    } else if secs < 60 {
        format!("{secs}s")
    } else if secs < 3_600 {
        format!("{}m{}s", secs / 60, secs % 60)
    } else {
        format!("{}h{}m", secs / 3_600, (secs % 3_600) / 60)
    }
}

/// Activity-line duration: the same compact shape as
/// [`format_duration_short`], localized for Chinese (`17秒`, `1分5秒`,
/// `1小时2分`). English keeps `17s`. Used only by the composer running label so
/// the existing durable marker/timestamp formats stay stable.
pub(crate) fn format_duration_activity(ms: u64) -> String {
    if crate::i18n::locale() != crate::i18n::Locale::Zh {
        return format_duration_short(ms);
    }
    let secs = ms / 1000;
    if secs < 10 {
        format!("{:.1}秒", ms as f64 / 1000.0)
    } else if secs < 60 {
        format!("{secs}秒")
    } else if secs < 3_600 {
        format!("{}分{}秒", secs / 60, secs % 60)
    } else {
        format!("{}小时{}分", secs / 3_600, (secs % 3_600) / 60)
    }
}

/// Per-turn completion duration (approved completion info):
/// `3.2s` / `32s` / `1m 20s` / `1h 30m 20s`. Distinct from the compact
/// general-purpose [`format_duration_short`] (`2m5s` / `1h2m`) so the turn
/// summary stays readable and stable across Fullscreen/Minimal.
pub(crate) fn format_duration_turn(ms: u64) -> String {
    let secs = ms / 1000;
    if secs < 10 {
        return format!("{:.1}s", ms as f64 / 1000.0);
    }
    if secs < 60 {
        return format!("{secs}s");
    }
    if secs < 3_600 {
        let minutes = secs / 60;
        let seconds = secs % 60;
        return if seconds == 0 {
            format!("{minutes}m")
        } else {
            format!("{minutes}m {seconds}s")
        };
    }
    let hours = secs / 3_600;
    let minutes = (secs % 3_600) / 60;
    let seconds = secs % 60;
    if seconds > 0 {
        format!("{hours}h {minutes}m {seconds}s")
    } else if minutes > 0 {
        format!("{hours}h {minutes}m")
    } else {
        format!("{hours}h")
    }
}

/// Compact turn-total token count in the approved completion form: `999 tok`,
/// `12.3K tok`, `423K tok`, `1.2M tok` (uppercase K/M; one decimal below
/// 100K, integer thousands between 100K and 1M).
pub(crate) fn format_tokens_total(n: u64) -> String {
    if n < 1_000 {
        format!("{n} tok")
    } else if n < 100_000 {
        format!("{:.1}K tok", n as f64 / 1_000.0)
    } else if n < 1_000_000 {
        format!("{}K tok", n / 1_000)
    } else {
        format!("{:.1}M tok", n as f64 / 1_000_000.0)
    }
}

/// Local clock time (`HH:MM`) of a durable turn end. The turn end is fixed
/// history: no date is mixed in, so replayed and live rows agree.
pub(crate) fn format_clock_local(time: Option<f64>, tz_offset_minutes: i64) -> Option<String> {
    let ms = local_epoch_ms(time?, tz_offset_minutes)?;
    let rem = ms.rem_euclid(86_400_000);
    Some(format!(
        "{:02}:{:02}",
        rem / 3_600_000,
        (rem % 3_600_000) / 60_000
    ))
}

/// One rendered turn-completion summary and the display-column span of its
/// total-usage segment (relative to the label, before the renderer's `● `
/// glyph). The span lets the mouse hover target only the usage text.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct TurnCompletionText {
    pub text: String,
    pub usage_span: Option<(usize, usize)>,
}

/// the turn-completion label —
/// 「回合完成 · 3.2s · 423K tok · 结束 14:32」 with the durable elapsed folded
/// from `turn/start` → `turn/end`, the official turn total, and the local end
/// clock. `show_timing` is the caller's resolved `turnTiming` gate; when off
/// the suffix is omitted. A missing usage report is never a zero.
/// Fullscreen, Minimal live and Minimal replay share this one label/format.
/// The `●` glyph is the renderer's (Fullscreen early-return / Minimal marker
/// line).
pub(crate) fn turn_completion_text(
    show_timing: bool,
    elapsed: Option<&str>,
    total_tokens: Option<u64>,
    ended_clock: Option<&str>,
) -> TurnCompletionText {
    let plain = tr(k::MARKER_TURN_COMPLETED_PLAIN).to_string();
    if !show_timing {
        return TurnCompletionText {
            text: plain,
            usage_span: None,
        };
    }
    let mut text = plain;
    let mut usage_span = None;
    let mut append = |text: &mut String, segment: String, is_usage: bool| {
        if !text.is_empty() {
            text.push_str(" · ");
        }
        let start = UnicodeWidthStr::width(text.as_str());
        if is_usage {
            let end = start + UnicodeWidthStr::width(segment.as_str());
            usage_span = Some((start, end));
        }
        text.push_str(&segment);
    };
    if let Some(d) = elapsed {
        append(&mut text, d.to_string(), false);
    }
    if let Some(total) = total_tokens {
        append(&mut text, format_tokens_total(total), true);
    } else {
        append(&mut text, tr(k::TL_TURN_USAGE_UNAVAILABLE).to_owned(), false);
    }
    if let Some(ended) = ended_clock {
        append(&mut text, tw!(k::FS_TURN_ENDED, "t" => ended), false);
    }
    TurnCompletionText { text, usage_span }
}

pub(crate) fn turn_completion_label(
    show_timing: bool,
    elapsed: Option<&str>,
    total_tokens: Option<u64>,
    ended_clock: Option<&str>,
) -> String {
    turn_completion_text(show_timing, elapsed, total_tokens, ended_clock).text
}

/// Durable turn elapsed: `turn/start` → `turn/end` envelope times (Unix epoch
/// ms), the only authoritative replay clock. `None` when either side is
/// missing/non-finite, the clock runs backwards, or the delta rounds below one
/// millisecond. Callers render the plain `Worked` label instead of inventing a
/// zero/negative duration.
pub(crate) fn turn_elapsed_ms(start: Option<f64>, end: Option<f64>) -> Option<u64> {
    let (start, end) = (start?, end?);
    if !start.is_finite() || !end.is_finite() || end <= start {
        return None;
    }
    let ms = (end - start) as u64;
    (ms > 0).then_some(ms)
}

/// Days → (year, month, day) civil date (Howard Hinnant's algorithm).
pub(crate) fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m as u32, d as u32)
}

/// Static syntect theme (copied from the pinned grok-build rev; Apache-2.0
/// asset with Tokyo Night palette lineage recorded in
/// `licenses/NOTICE-tokyo-night.md` — see xai-crate-.md).
/// `Syntect::new` is not `const`, so the theme is lazily built once via `OnceLock`.
pub(crate) fn theme() -> &'static Syntect {
    static THEME: std::sync::OnceLock<Syntect> = std::sync::OnceLock::new();
    THEME.get_or_init(|| Syntect::new(include_bytes!("../../assets/tokyo-night.tmTheme")))
}

/// byte range of the last whitespace-delimited chunk of `text`, or `None`
/// when the text is empty or ends with whitespace (no active token — the
/// completion menu stays closed).
pub(crate) fn last_token_span(text: &str) -> Option<(usize, usize)> {
    if text.is_empty() || text.ends_with(char::is_whitespace) {
        return None;
    }
    let end = text.len();
    // `rfind` returns the BYTE index of the matched char's start; advancing by
    // 1 lands inside a multi-byte whitespace (U+3000 等全角空格) and the
    // subsequent slice panics — advance by the matched char's full UTF-8
    // length (byte indices are always char boundaries here).
    let start = text.rfind(char::is_whitespace).map_or(0, |idx| {
        idx + text[idx..].chars().next().map_or(1, |c| c.len_utf8())
    });
    Some((start, end))
}

/// Find the `/` or `$` token containing the cursor. The sigil must start the
/// buffer or follow whitespace; tokens embedded in words (including
/// URLs) are not completion triggers.
fn sigil_token_span_at(text: &str, cursor: usize, sigil: char) -> Option<(usize, usize)> {
    let prefix = text.get(..cursor)?;
    let start = prefix
        .rfind(char::is_whitespace)
        .map_or(0, |at| at + prefix[at..].chars().next().unwrap().len_utf8());
    let token = &text[start..];
    let end = start + token.find(char::is_whitespace).unwrap_or(token.len());
    let name = token.get(..end - start)?.strip_prefix(sigil)?;
    (cursor > start && !name.contains(['/', ':', '\\'])).then_some((start, end))
}

/// Find the slash token containing the cursor.
pub(crate) fn slash_token_span_at(text: &str, cursor: usize) -> Option<(usize, usize)> {
    sigil_token_span_at(text, cursor, '/')
}

/// Find the `$` skill-discovery token containing the cursor.
pub(crate) fn dollar_token_span_at(text: &str, cursor: usize) -> Option<(usize, usize)> {
    sigil_token_span_at(text, cursor, '$')
}
