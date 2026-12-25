//! `ListSheet` standard template for searchable/tabbed list pickers.

use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use unicode_width::UnicodeWidthStr;

use super::frame::{
    SheetFrameLayout, SheetFrameSpec, SheetSearchSpec, paint_scroll_thumb, paint_sheet_frame,
};
use crate::list_input::ListViewport;

#[derive(Debug, Clone)]
pub(crate) struct ListSheetRow {
    pub(crate) label: String,
    pub(crate) detail: Option<String>,
    pub(crate) badge: Option<Span<'static>>,
    pub(crate) selected: bool,
    pub(crate) current: bool,
    pub(crate) indent: usize,
}

/// Optional fixed-column row used only by callers that opt in (Team tasks and
/// background commands). The last field is the status column; leading fields
/// are reserved at their full display width and the body takes the remainder.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ListSheetColumnRow {
    pub(crate) leading: Vec<String>,
    pub(crate) body: String,
    pub(crate) status: String,
}

pub(crate) trait ListSheetSource {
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
    fn rows(&self) -> Vec<ListSheetRow>;
    fn cursor(&self) -> usize;
    fn footer(&self) -> Option<String> {
        None
    }
    /// Footer fitted to the actual footer content width; defaults to `footer`.
    fn footer_for_width(&self, _width: usize) -> Option<String> {
        self.footer()
    }
    fn empty_message(&self) -> Option<String> {
        None
    }
    fn explanation_capacity(&self, _width: usize) -> usize {
        0
    }
    fn preferred_width(&self) -> usize {
        0
    }
    fn explanation(&self) -> Option<&str> {
        None
    }
    fn detail_on_own_line(&self) -> bool {
        false
    }
    fn column_rows(&self) -> Option<Vec<ListSheetColumnRow>> {
        None
    }
    fn column_headers(&self) -> Option<ListSheetColumnRow> {
        None
    }
}

struct ColumnLayout {
    leading_widths: Vec<usize>,
    status_width: usize,
    body_width: usize,
    gap: usize,
    indent: usize,
}

impl ColumnLayout {
    fn new(
        rows: &[ListSheetColumnRow],
        headers: Option<&ListSheetColumnRow>,
        body_w: usize,
        indent: usize,
    ) -> Self {
        let marker = crate::selection::MARKER_GUTTER;
        let gap = crate::selection::COLUMN_GAP;
        let leading_count = rows.iter().map(|row| row.leading.len()).max().unwrap_or(0);
        let mut leading_widths = vec![0usize; leading_count];
        for row in rows {
            for (index, cell) in row.leading.iter().enumerate() {
                leading_widths[index] =
                    leading_widths[index].max(crate::selection::display_width(cell));
            }
        }
        let wanted_status = rows
            .iter()
            .map(|row| crate::selection::display_width(&row.status))
            .max()
            .unwrap_or(0);
        let prefix = marker + indent;
        // When there are real rows, readable headers are allowed to reserve
        // their own column width if the existing body/status layout still
        // fits. Empty lists and narrow widths keep the previous degradation.
        if !rows.is_empty()
            && let Some(headers) = headers
        {
            let mut with_headers = leading_widths.clone();
            for (index, cell) in headers.leading.iter().enumerate() {
                if let Some(width) = with_headers.get_mut(index) {
                    *width = (*width).max(crate::selection::display_width(cell));
                }
            }
            let header_status = crate::selection::display_width(&headers.status);
            let expanded_sum: usize = with_headers.iter().sum();
            let expanded_base = prefix + expanded_sum + gap.saturating_mul(leading_count + 1);
            let wanted_status = wanted_status.max(header_status);
            if expanded_base + wanted_status <= body_w {
                leading_widths = with_headers;
            }
        }
        let leading_sum: usize = leading_widths.iter().sum();
        let fixed_gaps = gap.saturating_mul(leading_count + 1);
        let base = prefix + leading_sum + fixed_gaps;
        let status_width = if base + wanted_status <= body_w {
            wanted_status
        } else {
            body_w.saturating_sub(base).min(wanted_status)
        };
        let body_width = body_w.saturating_sub(base + status_width);
        Self {
            leading_widths,
            status_width,
            body_width,
            gap,
            indent,
        }
    }

    fn line(
        &self,
        row: &ListSheetRow,
        columns: &ListSheetColumnRow,
        width: usize,
    ) -> Line<'static> {
        let glyph = crate::theme::glyph(|g| &g.selection_bar);
        let marker = crate::selection::marker(row.selected, glyph);
        let label_style = if row.current {
            crate::theme::current_choice_name()
        } else {
            crate::theme::primary_text()
        };
        let mut spans = Vec::new();
        spans.push(Span::styled(marker, crate::theme::focus()));
        if self.indent > 0 {
            spans.push(Span::raw(" ".repeat(self.indent)));
        }
        for (index, cell_width) in self.leading_widths.iter().enumerate() {
            let cell = columns.leading.get(index).map(String::as_str).unwrap_or("");
            spans.push(Span::styled(
                crate::selection::pad_cell(cell, *cell_width),
                label_style,
            ));
            spans.push(Span::raw(" ".repeat(self.gap)));
        }
        let body = crate::selection::truncate(&columns.body, self.body_width);
        let prefix_used: usize = spans.iter().map(Span::width).sum();
        let body_width = crate::selection::display_width(&body);
        spans.push(Span::styled(body, label_style));
        let status_start = width.saturating_sub(self.status_width);
        let used = prefix_used + body_width;
        if used < status_start {
            spans.push(Span::raw(" ".repeat(status_start - used)));
        }
        let status = crate::selection::truncate(&columns.status, self.status_width);
        spans.push(Span::styled(status, crate::theme::muted()));
        let line = crate::tui::truncate_line(Line::from(spans), width);
        if row.selected {
            crate::selection::selected(line, width)
        } else {
            line
        }
    }

    fn header_line(&self, headers: &ListSheetColumnRow, width: usize) -> Line<'static> {
        let style = crate::theme::muted().add_modifier(ratatui::style::Modifier::BOLD);
        let mut spans = vec![Span::raw(" ".repeat(crate::selection::MARKER_GUTTER))];
        if self.indent > 0 {
            spans.push(Span::raw(" ".repeat(self.indent)));
        }
        for (index, cell_width) in self.leading_widths.iter().enumerate() {
            let cell = headers.leading.get(index).map(String::as_str).unwrap_or("");
            spans.push(Span::styled(
                crate::selection::pad_cell(cell, *cell_width),
                style,
            ));
            spans.push(Span::raw(" ".repeat(self.gap)));
        }
        let body = crate::selection::truncate(&headers.body, self.body_width);
        let prefix_used: usize = spans.iter().map(Span::width).sum();
        let body_width = crate::selection::display_width(&body);
        spans.push(Span::styled(body, style));
        let status_start = width.saturating_sub(self.status_width);
        let used = prefix_used + body_width;
        if used < status_start {
            spans.push(Span::raw(" ".repeat(status_start - used)));
        }
        let status = crate::selection::truncate(&headers.status, self.status_width);
        spans.push(Span::styled(status, style));
        crate::tui::truncate_line(Line::from(spans), width)
    }
}

pub(crate) struct ListSheet;

impl ListSheet {
    fn spec(source: &impl ListSheetSource, rows: &[ListSheetRow]) -> SheetFrameSpec {
        let preferred_width = rows
            .iter()
            .map(|r| {
                r.indent
                    + 4
                    + UnicodeWidthStr::width(r.label.as_str())
                    + r.detail
                        .as_ref()
                        .map_or(0, |d| 2 + UnicodeWidthStr::width(d.as_str()))
                    + r.badge.as_ref().map_or(0, |badge| 2 + badge.width())
            })
            .max()
            .unwrap_or(32)
            .max(source.preferred_width());

        SheetFrameSpec {
            title: source.title(),
            scope_badge: source.scope_badge(),
            tabs: source.tabs(),
            search: source.search(),
            footer: source.footer(),
            preferred_width,
            preferred_rows: rows.len().max(1),
            max_height_limit: Some(24),
            row_count: rows.len(),
        }
    }

    pub(crate) fn render(
        frame: &mut crate::terminal::Frame<'_>,
        area: Rect,
        source: &impl ListSheetSource,
        viewport: &mut ListViewport,
    ) -> SheetFrameLayout {
        let rows = source.rows();
        let column_rows = source
            .column_rows()
            .filter(|columns| columns.len() == rows.len());
        let headers = source.column_headers().filter(|_| column_rows.is_some());
        let header_h = usize::from(headers.is_some());
        let mut spec = Self::spec(source, &rows);
        let multiline = column_rows.is_none() && area.height >= 13 && source.detail_on_own_line();
        let heights: Vec<_> = rows
            .iter()
            .map(|row| 1 + usize::from(multiline && row.detail.is_some()))
            .collect();
        spec.row_count = heights.iter().sum::<usize>() + header_h;
        spec.preferred_rows = spec.row_count.max(1);
        if rows.is_empty() && header_h > 0 {
            // Keep one row under the fixed header for the empty-state message.
            spec.preferred_rows += 1;
        }
        // The footer must be fitted to the real content width and use complete
        // action labels; discover any dropped action via its `?` helper token.
        let probe = SheetFrameLayout::compute(area, &spec);
        if let Some(rect) = probe.footer {
            if let Some(fitted) = source.footer_for_width(rect.width as usize) {
                spec.footer = Some(fitted);
            }
        }
        let explanation_rows = if area.height >= 12 {
            let width = usize::from(probe.body.width);
            source.explanation_capacity(width.max(1))
        } else {
            0
        };
        spec.preferred_rows += explanation_rows;
        let mut layout = SheetFrameLayout::compute(area, &spec);
        let preview = layout.reserve_body_tail(explanation_rows as u16, spec.row_count);
        paint_sheet_frame(frame, &layout, &spec);
        if preview.height >= 2
            && let Some(explanation) = source.explanation()
        {
            let lines = crate::tui::wrap_line(
                &Line::styled(explanation.to_owned(), crate::theme::muted()),
                usize::from(preview.width),
            );
            let lines: Vec<_> = lines
                .into_iter()
                .take(usize::from(preview.height - 1))
                .collect();
            let y = preview.bottom() - lines.len() as u16 - 1;
            frame.buffer_mut().set_string(
                preview.x,
                y,
                "─".repeat(usize::from(preview.width)),
                crate::theme::muted(),
            );
            frame.render_widget(
                Paragraph::new(lines),
                Rect::new(preview.x, y + 1, preview.width, preview.bottom() - y - 1),
            );
        }

        if layout.body.is_empty() {
            return layout;
        }

        let full_body = layout.body;
        let body_w = full_body.width as usize;
        let column_layout = column_rows.as_deref().map(|columns| {
            ColumnLayout::new(
                columns,
                headers.as_ref(),
                body_w,
                rows.first().map_or(0, |row| row.indent),
            )
        });
        let header_h = if headers.is_some() && column_layout.is_some() && full_body.height > 0 {
            1u16
        } else {
            0
        };
        if let (Some(headers), Some(layout_cols)) = (headers.as_ref(), column_layout.as_ref())
            && header_h > 0
        {
            let header_line = layout_cols.header_line(headers, body_w);
            frame.render_widget(
                Paragraph::new(header_line),
                Rect::new(full_body.x, full_body.y, full_body.width, 1),
            );
        }
        let list_body = Rect::new(
            full_body.x,
            full_body.y + header_h,
            full_body.width,
            full_body.height.saturating_sub(header_h),
        );

        if rows.is_empty() {
            if list_body.height > 0
                && let Some(empty) = source.empty_message()
            {
                let clipped = crate::selection::truncate(&empty, body_w);
                frame.render_widget(
                    Paragraph::new(Line::from(Span::styled(clipped, crate::theme::muted()))),
                    Rect::new(list_body.x, list_body.y, list_body.width, 1),
                );
            }
            viewport.track(0..0);
            layout.body = list_body;
            layout.row_rects.clear();
            layout.scrollbar = None;
            return layout;
        }

        let glyph = crate::theme::glyph(|g| &g.selection_bar);
        let window = Self::row_window(&heights, source.cursor(), viewport, list_body.height);
        let mut rendered = Vec::new();
        let mut hit_rows = Vec::new();
        for (offset, row) in rows[window.clone()].iter().enumerate() {
            let index = window.start + offset;
            let before = rendered.len();
            if let (Some(columns), Some(layout_cols)) =
                (column_rows.as_deref(), column_layout.as_ref())
            {
                rendered.push(layout_cols.line(row, &columns[index], body_w));
            } else {
                let marker = crate::selection::marker(row.selected, glyph);
                let mut spans = Vec::new();
                if row.indent > 0 {
                    spans.push(Span::raw(" ".repeat(row.indent)));
                }
                spans.push(Span::styled(marker, crate::theme::focus()));
                let label_style = if row.current {
                    crate::theme::current_choice_name()
                } else {
                    crate::theme::primary_text()
                };
                spans.push(Span::styled(row.label.clone(), label_style));
                if let Some(badge) = &row.badge {
                    spans.push(Span::raw("  "));
                    spans.push(badge.clone());
                }
                if !multiline && let Some(detail) = &row.detail {
                    spans.push(Span::styled(format!("  {detail}"), crate::theme::muted()));
                }
                let style_line = |line| {
                    let line = crate::tui::truncate_line(line, body_w);
                    if row.selected {
                        crate::selection::selected(line, body_w)
                    } else {
                        line
                    }
                };
                rendered.push(style_line(Line::from(spans)));
                if multiline
                    && let Some(detail) = &row.detail
                    && rendered.len() < usize::from(list_body.height)
                {
                    let indent = row.indent + crate::selection::MARKER_GUTTER;
                    rendered.push(style_line(Line::styled(
                        format!("{}{detail}", " ".repeat(indent)),
                        crate::theme::muted(),
                    )));
                }
            }
            hit_rows.push(Rect::new(
                list_body.x,
                list_body.y + before as u16,
                list_body.width,
                (rendered.len() - before) as u16,
            ));
        }
        frame.render_widget(Paragraph::new(rendered), list_body);
        let total_lines: usize = heights.iter().sum();
        let scrollbar = (total_lines > usize::from(list_body.height)
            && list_body.height >= 2
            && layout.panel.width >= 20)
            .then(|| {
                Rect::new(
                    layout.panel.right().saturating_sub(1),
                    list_body.y,
                    1,
                    list_body.height,
                )
            });
        if let Some(scrollbar) = scrollbar {
            crate::render::sheet::paint_scroll_thumb(
                frame,
                Some(scrollbar),
                window.clone(),
                rows.len(),
            );
        }
        layout.scrollbar = scrollbar;
        layout.body = list_body;
        layout.row_rects = hit_rows;
        layout
    }

    pub(crate) fn paint_rows(
        frame: &mut crate::terminal::Frame<'_>,
        layout: &SheetFrameLayout,
        rows: &[Line<'static>],
        cursor: usize,
        viewport: &mut ListViewport,
    ) {
        let window = Self::row_window(&vec![1; rows.len()], cursor, viewport, layout.body.height);
        frame.render_widget(Paragraph::new(rows[window.clone()].to_vec()), layout.body);
        paint_scroll_thumb(frame, layout.scrollbar, window, rows.len());
    }

    fn row_window(
        heights: &[usize],
        cursor: usize,
        viewport: &mut ListViewport,
        body_height: u16,
    ) -> std::ops::Range<usize> {
        let target = if viewport.following() {
            cursor
        } else {
            viewport.anchor()
        };
        let (window, _) = crate::render::frame::settle_picker_window(
            heights,
            viewport.anchor_mut(),
            target,
            usize::from(body_height),
        );
        viewport.track(window.clone());
        window
    }
}

/// Picker overlay content window for a line set taller than the inner rect:
/// slice around `cursor_line` so the selected row is ALWAYS visible. A plain
/// `Paragraph` clips from the first line, so on a long list the cursor keeps
/// walking off-screen and Enter confirms an invisible row in the fork picker.
/// Returns `0..total` when everything fits (no behavior change).
pub fn picker_visible_window(
    total: usize,
    cursor_line: usize,
    inner_height: usize,
) -> std::ops::Range<usize> {
    if inner_height == 0 || total <= inner_height {
        return 0..total;
    }
    let start = cursor_line
        .saturating_add(1)
        .saturating_sub(inner_height)
        .min(total - inner_height);
    start..start + inner_height
}

/// `/resume` 候选区窗口（以**整条可见会话行**为滚动单位）。
///
/// 用户：先前的视口每次渲染都按「光标贴窗口底」重算，于是底部
/// 按 `↑` 时光标还没到窗口顶部，列表就已经逐行上滚 —— 读起来像整块内容在动、
/// 光标钉在底行。这里把窗口位置（`anchor`，首条绘制的可见行下标）作为**持久
/// 状态**：光标在窗口内移动只改高亮；只有光标要越出可见顶部/底部时才移动窗口。
///
/// 参数与返回值按折行后的物理行：`entry_heights` = 每条可见会话行占的物理行数
/// （长标题/cwd 在窄窗折行、带命中片段行时 >1）、`cursor_entry` = 光标行下标、
/// `avail` = 候选区可用物理行。返回 `(候选区条目区间, 实际占用物理行)`。
///
/// 规则：
/// - **全部条目都放得下**（总高 ≤ `avail`）→ 窗口恒从 0 起、铺满末条：光标
///   在哪一屏都看得见，面板不该因为历史锚点留下顶部空白或藏掉上半屏；
/// - 光标在窗口内 → `anchor` 不动；
/// - 光标上移越过窗口顶 → `anchor` = 光标（窗口上滚一行，光标贴顶）；
/// - 光标下移越出窗口底 → 只把 `anchor` 前移到底部刚好装下**整块**光标行
///   （整行装得下就让末行贴窗口底，装不下就从首行显示）；
/// - 窗口已经到末条但底部还有余量 → 向上补齐（`anchor` 前移到刚好装满），
///   不把最后一屏留在屏幕中间、也不留不必要空白；
/// - 缩放/重推/滤镜造成行高或行数变化时同样只夹取 `anchor` 并保证光标可见，
///   不会把窗口重置回顶部；列表被滤镜清空时不改动 `anchor`（切回来窗口照旧）。
pub(crate) fn settle_picker_window(
    entry_heights: &[usize],
    anchor: &mut usize,
    cursor_entry: usize,
    avail: usize,
) -> (std::ops::Range<usize>, usize) {
    if entry_heights.is_empty() || avail == 0 {
        // 列表被滤镜清空（或窗口暂时没有可用行）时不丢窗口位置：滤镜切回来
        // 时用户回到原来的窗口，而不是被悄悄拉回顶部。
        return (0..0, 0);
    }
    let last = entry_heights.len() - 1;
    let cursor = cursor_entry.min(last);
    let total: usize = entry_heights.iter().sum();
    if total <= avail {
        // 全部放得下：窗口恒为全量（start=0），锚点随之归零。
        *anchor = 0;
        return (0..entry_heights.len(), total);
    }
    *anchor = (*anchor).min(last);
    if cursor < *anchor {
        *anchor = cursor;
    }
    // 光标在锚点之下：把锚点前移到「整块光标行刚好装进 avail」的最早位置。
    let mut used: usize = entry_heights[*anchor..=cursor].iter().sum();
    while used > avail && *anchor < cursor {
        used -= entry_heights[*anchor];
        *anchor += 1;
    }
    // 自锚点向下填满可整块放下的条目；首条本身超高时也要画出它的开头
    // （极小窗不因行高而丢掉光标）。
    let mut start = *anchor;
    let mut end = start;
    let mut lines = 0usize;
    while end < entry_heights.len() && lines + entry_heights[end] <= avail {
        lines += entry_heights[end];
        end += 1;
    }
    if end == start {
        end = (start + 1).min(entry_heights.len());
        lines = entry_heights[start];
    }
    // 窗口已经到底但仍有余量（例如刚过滤短了列表 / 折叠了子树）：向上补齐，
    // 不把最后一屏留在屏幕中间。光标在窗口内且位于补齐区之下，仍然可见。
    if end == entry_heights.len() {
        while start > 0 && lines + entry_heights[start - 1] <= avail {
            start -= 1;
            lines += entry_heights[start];
        }
    }
    *anchor = start;
    (start..end, lines)
}

/// 全部就地浮层共用的行几何函数（一处修）。
/// 超出 `max_width` 的行按 CJK 安全规则折行，续行悬挂缩进 4 格——长
/// 描述/长 title/cwd 信息不丢失（不截断关键字段），面板宽度因此永不越过
/// 底区（消除「顶出屏幕」的溢出渲染缺陷）。`max_width` 由调用方给底区内宽。
pub fn fit_picker_lines(lines: Vec<Line<'static>>, max_width: usize) -> Vec<Line<'static>> {
    if max_width == 0 {
        return lines;
    }
    let mut out = Vec::new();
    for line in lines {
        let plain = line.to_string();
        let w = UnicodeWidthStr::width(plain.as_str());
        if w <= max_width {
            out.push(line);
            continue;
        }
        // 行首 gutter（`  ▸ ` 前导格）原样保留——picker 行的选中指示列是
        // 承重视觉；续行 = gutter + 4 格悬挂缩进。wrap_line 本身按无缩进
        // 宽度折行（其 flush 会丢行首空格），缩进由本函数统一补回。
        let lead = plain
            .chars()
            .take_while(|c| *c == ' ')
            .count()
            .min(HANG_INDENT);
        let rows = crate::tui::wrap_line(&line, max_width.saturating_sub(lead + HANG_INDENT));
        for (idx, mut row) in rows.into_iter().enumerate() {
            if idx == 0 {
                if lead > 0 {
                    row.spans.insert(0, Span::raw(" ".repeat(lead)));
                }
            } else {
                row.spans.insert(
                    0,
                    Span::styled(
                        format!("{}{}", " ".repeat(lead), " ".repeat(HANG_INDENT)),
                        crate::theme::muted(),
                    ),
                );
            }
            out.push(row);
        }
    }
    // Once a logical row wraps, the selection fill from the first line is
    // preserved by `wrap_line` but the continuation rows have no trailing
    // blanks — the block loses its band at the wrap. Re-apply the shared fill
    // to every physical row that belongs to a selected logical line (the fill
    // is idempotent for rows that already fit).
    let selection_bg = crate::theme::selection_row_bg();
    out.into_iter()
        .map(|line| {
            if line.style.bg == Some(selection_bg) {
                crate::selection::selected(line, max_width)
            } else {
                line
            }
        })
        .collect()
}

const HANG_INDENT: usize = 4;
