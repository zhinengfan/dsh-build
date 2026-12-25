//! Todo sheet rows and inline progress rendering.

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

use crate::i18n::{k, tr, tr_count, tw};

use super::super::list_input::truncate_text;
use super::{TODO_OVERFLOW_PREVIEW_ROWS, TodoItem, TodoModel, TodoOverflow};

impl TodoModel {
    /// 输入条 / 已接受匹配器状态行（`ListInputState::bar_line`，Grok
    /// `render_bottom_bar`，`list_pane/render.rs:499-556`）：条开着 = 左对齐
    /// `搜索: <词>`；已接受 = 右对齐 dim `[搜索: <词>]`。dock 面（`dock_lines`）
    /// 把这一行放在条目行**之下**（Grok 同：输入条是 pane 的底行），故条目区
    /// 预算是「总预算 −1 + 1 行底条」。
    pub fn input_bar_line(&self, max_width: usize) -> Option<Line<'static>> {
        self.input.bar_line(max_width)
    }

    pub fn selected_truncated(&self) -> bool {
        self.is_focused() && self.selected_truncated
    }

    /// 切片 C（N「长文本的读处」后半）：选中行被截断时（`selected_truncated`
    /// 由 dock 行渲染同帧回写），把该行**全文**溢到底部提示行，最多
    /// [`TODO_OVERFLOW_PREVIEW_ROWS`] 行。折行沿时间线同一原语
    /// `widgets::wrap_line`（N：「逐字换行的用法与判据同时间线，不新造折行
    /// 规则」）—— 按 grapheme cluster 显示列折行，CJK/emoji 不切半字。
    ///
    /// **N 的算式**：L = 全文按提示行显示预算 `width` 折行后的总行数（`\n`
    /// 硬断行，同时间线）；预览 = 前 2 行；`more_lines` = **L − 2**（L ≤ 2
    /// 时全文完整预览、无计数）。手算对照：内容「任务」×30（60 字 = 120 显
    /// 示列）在 `width = 24` 折成每行 12 字（24 列）共 L = 5 行 → N = 3
    /// （屏上 2 行预览之外，第 3–5 行被计数）。
    ///
    /// **优先级取舍（N Risks「溢出优先，键位让位」的落地）**：全文 > 2 行时
    /// 末行预算按 **计数 → `Esc` 收起 → `Enter` 查看 → 正文** 依次保留 ——
    /// 计数是本设计的合同核心恒保留；两条最短退出/返回提示整词保
    /// 留（放不下就整条不拼，绝不切半个提示）；正文吃剩余预算（可为 0，计
    /// 数起头的 `…` 兼作截断标志）。全文 ≤ 2 行时正文**绝不截**（N 合同表
    /// 「完整显示」），提示只在真实空位里整词让位。与既有截断门控的关系：
    /// 未截断行（`selected_truncated() == false`）不产生溢出。
    pub fn selected_overflow(&self, width: usize) -> Option<TodoOverflow> {
        if !self.selected_truncated() {
            return None;
        }
        let text = self.selected_text()?;
        let wrapped = crate::tui::widgets::wrap_line(&Line::from(text.to_string()), width);
        let more_lines = wrapped.len().saturating_sub(TODO_OVERFLOW_PREVIEW_ROWS);
        let mut rows: Vec<String> = wrapped
            .into_iter()
            .take(TODO_OVERFLOW_PREVIEW_ROWS)
            .map(|line| line.to_string())
            .collect();
        if let Some(last) = rows.last_mut() {
            *last = overflow_last_row(last.clone(), more_lines, width, self.matcher().is_some());
        }
        // 溢出预览住在提示行槽位里：沿用提示行的可读弱灰（不再是条目行的
        // 状态色），视觉上归属提示行而非面板条目；不再叠 DIM。
        let style = crate::theme::muted();
        Some(TodoOverflow {
            lines: rows
                .into_iter()
                .map(|row| Line::from(Span::styled(row, style)))
                .collect(),
            more_lines,
        })
    }

    /// Grok `empty_placeholder_message`（todo_pane.rs:173-182）的双语版：过滤
    /// 后无行可渲染时的占位文案。en 态照抄 Grok 原串（AGENTS.md Grok-first）。
    fn placeholder_message(&self) -> String {
        if self.items.is_empty() {
            return tr(k::TODO_EMPTY).to_string();
        }
        let completed = self
            .items
            .iter()
            .filter(|i| i.status == "completed")
            .count();
        let cancelled = self
            .items
            .iter()
            .filter(|i| i.status == "cancelled")
            .count();
        match (completed, cancelled) {
            (_, 0) => tr(k::TODO_ALL_DONE).to_string(),
            (0, c) => crate::i18n::format_tr(
                tr_count(k::TODO_CANCELLED, k::TODO_CANCELLED, c),
                &[("c", c.to_string())],
            ),
            (d, c) => crate::i18n::format_tr(
                tr(k::TODO_DONE_CANCELLED),
                &[("d", d.to_string()), ("c", c.to_string())],
            ),
        }
    }

    /// 单行渲染。`focused` 才显示 `▎ ` 选择标记（Grok
    /// `show_selection_when_unfocused: false` 同款）。返回 `(行, 是否被截断)`
    /// —— 截断标志由本函数显式给出（不再靠 `spans[1]` 反推：命中高亮会把正文
    /// 拆成多个 span）。
    fn todo_row(
        &self,
        item: &TodoItem,
        selected: bool,
        focused: bool,
        max_width: usize,
    ) -> (Line<'static>, bool) {
        let glyph = match item.status.as_str() {
            "in_progress" => crate::status_symbols::glyph(crate::status_symbols::IN_PROGRESS),
            "completed" => crate::status_symbols::glyph(crate::status_symbols::COMPLETED),
            "cancelled" => crate::status_symbols::glyph(crate::status_symbols::CANCELLED),
            _ => crate::status_symbols::glyph(crate::status_symbols::PENDING),
        };
        let style = match item.status.as_str() {
            "in_progress" => Style::default()
                .fg(crate::theme::palette().warning)
                .add_modifier(Modifier::BOLD),
            "completed" => crate::theme::muted(),
            "cancelled" => Style::default()
                .fg(crate::theme::palette().gray)
                .add_modifier(Modifier::CROSSED_OUT),
            _ => Style::default().fg(crate::theme::palette().text_secondary),
        };
        let prefix = crate::selection::marker(
            selected && focused,
            crate::theme::glyph(|g| &g.selection_bar),
        );
        // 行首（选择标记 + 状态 glyph + 空格）按**显示列**扣预算（旧实现用
        // `prefix.len()` = UTF-8 字节）；正文按剩余显示列截断，省略号在预算内。
        let lead = format!("{prefix}{glyph} ");
        let budget = max_width.saturating_sub(UnicodeWidthStr::width(lead.as_str()));
        let text = truncate_text(&item.content, budget);
        let truncated = text != item.content;
        // 泳道 14：命中高亮 —— Grok `render.rs:356-390` 的 post-pass 2 把每个
        // 命中区段反显（REVERSED），并受 `show_highlights` 门控（Filter 采纳
        // 后关掉，Grok `accept_input`）。dsh 无 `/\n` 多行条目（todo 单行），
        // 命中区段按同一大小写不敏感子串口径切 span。
        let mut spans = vec![Span::styled(lead, style)];
        let highlight = self.input.highlight_query();
        match highlight {
            Some(query) => spans.extend(highlight_spans(&text, &query, style)),
            None => spans.push(Span::styled(text, style)),
        }
        let line = Line::from(spans);
        // Whole-row focus band: the selected Todo row fills the pane width and
        // keeps the status glyph/hit foregrounds readable.
        let line = if selected && focused {
            crate::selection::selected(line, max_width)
        } else {
            line
        };
        (line, truncated)
    }

    /// 按全部 Todo 计数。宽度不足时改用状态字形，再截断缩写。
    pub fn title_line(&self, max_width: usize) -> Line<'static> {
        let (running, pending, done) = self.full_counts();
        // 「（+N 已隐藏）」只数 `h`（show_done）藏起来的行 —— 泳道 14 的 `f`
        // 查询过滤**不进**这个计数（`h` ≠ `f`，「计数不随过滤变化」语义
        // 不被新键改写）；`f` 的在场由面板底部的 `[过滤: 词]` 状态行表达。
        let hidden = self
            .items
            .len()
            .saturating_sub(self.show_done_items().len());
        let suffix = if hidden > 0 {
            tw!(k::TODO_TITLE_HIDDEN, "n" => hidden)
        } else {
            String::new()
        };
        let full = format!(
            "{}{suffix}",
            tw!(k::TODO_TITLE_FULL, "r" => running, "p" => pending, "d" => done)
        );
        let progress = crate::status_symbols::glyph(crate::status_symbols::IN_PROGRESS);
        let todo = crate::status_symbols::glyph(crate::status_symbols::PENDING);
        let check = crate::status_symbols::glyph(crate::status_symbols::COMPLETED);
        // The compact header is the SAME static symbols as the rows; the
        // running count is Todo progress, never a live-process animation.
        let abbrev = format!("{progress}{running} {todo}{pending} {check}{done}{suffix}");
        let text = if UnicodeWidthStr::width(full.as_str()) <= max_width {
            full
        } else if UnicodeWidthStr::width(abbrev.as_str()) <= max_width {
            abbrev
        } else {
            truncate_text(&abbrev, max_width)
        };
        Line::from(Span::styled(
            text,
            Style::default()
                .fg(crate::theme::palette().accent_info)
                .add_modifier(Modifier::BOLD),
        ))
    }

    /// 全集三计数。宿主三态逐字计数；`cancelled`
    /// 是防御态、不进标题文法（宿主不产出； #8 的文法冲突已由检查
    fn full_counts(&self) -> (usize, usize, usize) {
        let mut running = 0;
        let mut pending = 0;
        let mut done = 0;
        for item in &self.items {
            match item.status.as_str() {
                "in_progress" => running += 1,
                "completed" => done += 1,
                "pending" => pending += 1,
                _ => {}
            }
        }
        (running, pending, done)
    }

    /// docked 行渲染（Grok TodoPane + ListPane 同构）。`height`
    /// 为几何预算行数；内容不足时窗口即内容，超出时窗口跟随选中行滚动（不再
    /// 退化成「… +N 项」提示档）；过滤后无行时渲染一行计数占位文案。
    /// Todo sheet 在条目区之外组装标题。输入条/已接受匹配器**状态行**作为
    /// **最后一行**由本函数输出（Grok `render_bottom_bar` 同在 pane 底行，
    /// `list_pane/render.rs:499-556`）—— 在场时条目区预算让出 1 行。
    pub fn dock_lines(
        &mut self,
        height: usize,
        max_width: usize,
        focused: bool,
    ) -> Vec<Line<'static>> {
        self.selected_truncated = false;
        // The sheet body is the bounded row window; it exists only while the
        // sheet is open (the Minimal inline block uses `summary_lines`).
        if !self.sheet_open {
            return Vec::new();
        }
        // 泳道 14：输入条/匹配器状态行占底行（Grok：底条在场即 pane 少一行条目）。
        let bar = if height >= 1 {
            self.input_bar_line(max_width)
        } else {
            None
        };
        // 无底条时保持 的「至少一行条目」地板；有底条时条目区可为 0 行
        // （预算 1 行全给底条，Grok 的 body 被 split 掉同形）。
        let entry_height = if bar.is_some() {
            height.saturating_sub(1)
        } else {
            height.max(1)
        };
        // owned 快照：滚动锚更新需要 &mut self，行渲染借只读数据。
        let visible: Vec<TodoItem> = self.visible_items().into_iter().cloned().collect();
        if visible.is_empty() {
            self.last_window = (0, 0);
            let mut lines = Vec::new();
            // 查询过滤到零行 ≠ 清单为空：Grok 的 ListPane 此时渲染空列表 + 底
            // 条（占位文案只属 show_done 层的空态，`todo_pane.rs:408-421`），
            // 故匹配器在场时不冒「全部完成。」这类会撒谎的占位。
            if self.matcher().is_none() && bar.is_none() {
                lines.push(Line::from(Span::styled(
                    self.placeholder_message(),
                    crate::theme::muted(),
                )));
            }
            if let Some(bar) = bar {
                lines.push(bar);
            }
            return lines;
        }
        let height = entry_height;
        let len = visible.len();
        // ListPane keep-selected-visible：窗口始终包含 selected。
        self.scroll = self.scroll.min(len.saturating_sub(height.max(1)));
        if self.follow_selection && self.selected < self.scroll {
            self.scroll = self.selected;
        }
        if self.follow_selection && self.selected >= self.scroll + height {
            self.scroll = self.selected + 1 - height;
        }
        let (start, selected) = (self.scroll, self.selected);
        let end = (start + height).min(len);
        self.last_window = (start, end.saturating_sub(start));
        let mut lines: Vec<Line<'static>> = (start..end)
            .map(|index| {
                let (line, truncated) =
                    self.todo_row(&visible[index], index == selected, focused, max_width);
                if index == selected && focused && self.is_focused() {
                    self.selected_truncated = truncated;
                }
                line
            })
            .collect();
        if let Some(bar) = bar {
            lines.push(bar);
        }
        lines
    }

    /// The latest plan, independent of the list's selection and filters.
    pub fn progress_line(&self, width: usize) -> Option<Line<'static>> {
        if self.items.is_empty() || self.sheet_open {
            return None;
        }
        let (running, pending, done) = self.full_counts();
        let counts = tw!(k::TODO_TITLE_FULL, "r" => running, "p" => pending, "d" => done);
        let label = format!("Todo · {counts}");
        let compact = format!("Todo · ▶{running} □{pending} ✓{done}");
        let text = if UnicodeWidthStr::width(label.as_str()) <= width {
            label
        } else {
            truncate_text(&compact, width)
        };
        Some(Line::from(Span::styled(text, crate::theme::muted())))
    }
}

/// 把一行正文按**大小写不敏感子串**命中切成 span，命
/// 中段加 `Modifier::REVERSED` —— Grok `list_pane/render.rs:356-390` 的
/// 「post-pass 2: Match highlight overlay」用反显、并受 `show_highlights` 门
/// 控；dsh 无 regex 依赖，命中口径与 `TodoMatcher::rebuild` 同一处判据（同一
/// `to_lowercase().contains()` 语义）。
fn highlight_spans(text: &str, query: &str, style: Style) -> Vec<Span<'static>> {
    let lowered = text.to_lowercase();
    // 大小写折叠可能改变字节长度（罕见 Unicode）；长度不一致即退化整行不着
    // 色 —— 宁可不亮，不切错字。
    if lowered.len() != text.len() {
        return vec![Span::styled(text.to_string(), style)];
    }
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut cursor = 0usize;
    while let Some(found) = lowered[cursor..].find(query) {
        let start = cursor + found;
        let end = start + query.len();
        if !text.is_char_boundary(start) || !text.is_char_boundary(end) {
            break;
        }
        if start > cursor {
            spans.push(Span::styled(text[cursor..start].to_string(), style));
        }
        spans.push(Span::styled(
            text[start..end].to_string(),
            style.add_modifier(Modifier::REVERSED),
        ));
        cursor = end;
    }
    if cursor < text.len() {
        spans.push(Span::styled(text[cursor..].to_string(), style));
    }
    if spans.is_empty() {
        spans.push(Span::styled(text.to_string(), style));
    }
    spans
}

/// 切片 C：溢出预览**末行**的尾巴拼装（优先级取舍见
/// `TodoModel::selected_overflow` 文档）。`more_lines > 0`：计数恒保留（预
/// 算不够时它身后的提示逐条整词让位；计数起头的 `…` 兼作正文截断标志，正文
/// 按 cluster 取前缀、不补第二个省略号）；`more_lines == 0`：正文绝不截，
/// 提示只占真实空位。计数本身连 `width` 都放不下时（低于面板可见门槛的极端
/// 窗宽才可能）整段计数让位 —— 宁可少计数，不渲染切半的垃圾。
fn overflow_last_row(
    body: String,
    more_lines: usize,
    width: usize,
    matcher_active: bool,
) -> String {
    let esc = format!(
        " · {}",
        tr(if matcher_active {
            k::TODO_OVERFLOW_KEY_ESC_CLEAR
        } else {
            k::TODO_OVERFLOW_KEY_ESC
        })
    );
    let enter = format!(" · {}", tr(k::TODO_OVERFLOW_KEY_ENTER));
    let width_of = |text: &str| UnicodeWidthStr::width(text);
    if more_lines > 0 {
        let counter = tw!(k::TODO_OVERFLOW_MORE, "n" => more_lines);
        let counter_w = width_of(counter.as_str());
        if counter_w <= width {
            let mut reserved = counter_w;
            let mut tail = counter;
            if reserved + width_of(esc.as_str()) <= width {
                reserved += width_of(esc.as_str());
                tail.push_str(&esc);
            }
            if reserved + width_of(enter.as_str()) <= width {
                reserved += width_of(enter.as_str());
                tail.push_str(&enter);
            }
            let (kept, _) =
                crate::tui::widgets::truncate_prefix(&body, width.saturating_sub(reserved));
            return format!("{kept}{tail}");
        }
    }
    // 全文 ≤ 2 行（或极端窗宽计数让位）：完整显示，提示只在剩余空位整词让位。
    let mut out = body;
    let mut used = width_of(out.as_str());
    if used + width_of(esc.as_str()) <= width {
        out.push_str(&esc);
        used += width_of(esc.as_str());
    }
    if used + width_of(enter.as_str()) <= width {
        out.push_str(&enter);
    }
    out
}
