//! `/usage` 只读用量面板（会话统计 / Token 用量 / 上下文）。
//!
//! 数据唯一来源是已有的 `status_snapshot` 运行时快照（`StatusSnapshot`）：
//! 本模块只做 presentation 的行/列排版与滚动，不拉取第二份统计、不写
//! Session Log。字段缺失渲染「暂无数据」，真实零值照常显示 `0`；上下文的
//! 系统/工具/消息分类是近似值，逐项标注。
//!
//! 键盘和面板内的滚轮只控制当前阅读位置。Minimal 的原生鼠标模式保持不变。

use std::cell::Cell;

use ratatui::style::Style;
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

use crate::i18n::{k, tr, tw};
use crate::status::{StatusSnapshot, format_duration, format_human, format_ttft, num_u64};

/// `/usage` 只读面板状态：滚动位置 + 最近一帧的可见行数。
#[derive(Debug, Clone, Default)]
pub struct UsageModal {
    pub scroll: usize,
    /// 最近一帧内区可显示的内容行数（footer 之外），由渲染写入。
    viewport: Cell<usize>,
}

pub(crate) struct UsageProgress {
    pub row: usize,
    pub column: usize,
    pub width: usize,
    pub ratio: f64,
}

pub(crate) struct UsageLayout {
    pub lines: Vec<Line<'static>>,
    pub progress: Option<UsageProgress>,
    pub total: usize,
}

/// The plugin publishes wallet state only when the account service supports queries.
pub(crate) fn has_balance(snapshot: Option<&StatusSnapshot>) -> bool {
    snapshot
        .and_then(|s| s.values.get("deepseekBalanceState"))
        .is_some_and(serde_json::Value::is_string)
}

impl UsageModal {
    pub fn new() -> Self {
        Self::default()
    }

    /// 一行的滚动步长（PageUp/PageDown）。
    pub fn page(&self) -> usize {
        self.viewport.get().max(1)
    }

    pub fn scroll_by(&mut self, delta: isize) {
        self.scroll = if delta < 0 {
            self.scroll.saturating_sub(delta.unsigned_abs())
        } else {
            self.scroll.saturating_add(delta as usize)
        };
    }

    pub fn home(&mut self) {
        self.scroll = 0;
    }

    pub fn end(&mut self) {
        self.scroll = usize::MAX / 4;
    }

    /// 全部内容行（按当前快照）。缺失字段仍占一行，明确「暂无数据」。
    /// 传 `usize::MAX` 为理想宽布局（面板几何/测试用）。
    pub fn content_lines(&self, snapshot: Option<&StatusSnapshot>) -> Vec<Line<'static>> {
        self.content_lines_for_width(snapshot, usize::MAX)
    }

    /// 宽度自适应内容行：
    /// - 宽度足够时标签/值同列对齐；
    /// - 窄屏（< 标签列 + 最小值列）改为“标签一行、值缩进一行”，确保值不被
    ///   标签列挤掉（24–38 列尤其英文标签）；
    /// - 约一行行高变化只影响滚动内容，不改面板固定几何。
    pub fn content_lines_for_width(
        &self,
        snapshot: Option<&StatusSnapshot>,
        width: usize,
    ) -> Vec<Line<'static>> {
        self.layout(snapshot, width).lines
    }

    fn layout(&self, snapshot: Option<&StatusSnapshot>, width: usize) -> UsageLayout {
        let values = snapshot.map(|snapshot| &snapshot.values);
        let raw = |key: &str| values.and_then(|values| values.get(key));
        let number = |key: &str| {
            raw(key)
                .and_then(serde_json::Value::as_f64)
                .filter(|value| value.is_finite() && *value >= 0.0)
        };
        let occupancy = number("contextUsed")
            .zip(number("contextMax"))
            .filter(|(_, maximum)| *maximum > 0.0)
            .map(|(used, maximum)| used / maximum)
            .or_else(|| number("contextPct").map(|percent| percent / 100.0));
        let percent =
            number("contextPct").or_else(|| occupancy.map(|ratio| (100.0 * ratio).round()));
        let mut lines = vec![usage_heading(tr(k::USAGE_GROUP_CONTEXT))];
        let percent = percent.map(|value| format!("{value:.0}%"));
        let context_label = tr(k::USAGE_CONTEXT_PCT);
        let edge = if width == usize::MAX {
            width
        } else {
            width.saturating_sub(2)
        };
        let progress = occupancy
            .filter(|_| width != usize::MAX)
            .zip(percent.as_deref())
            .and_then(|(ratio, percent)| {
                let minimum = 2
                    + UnicodeWidthStr::width(context_label)
                    + 2
                    + 4.max(UnicodeWidthStr::width(percent))
                    + 2;
                let track = edge.saturating_sub(minimum).min(16);
                (track >= 4).then_some(UsageProgress {
                    row: 1,
                    column: edge - track,
                    width: track,
                    ratio: ratio.clamp(0.0, 1.0),
                })
            });
        let display = |key: &str| {
            raw(key)
                .and_then(|value| usage_value(key, value))
                .unwrap_or_else(|| tr(k::USAGE_NO_DATA).to_owned())
        };
        let context_amounts = format!("{} / {}", display("contextUsed"), display("contextMax"));
        let percent_edge = progress.as_ref().map_or(edge, |bar| bar.column - 2);
        push_row(&mut lines, context_label, percent, false, percent_edge);
        push_row(
            &mut lines,
            tr(k::USAGE_CONTEXT_USED_LIMIT),
            Some(context_amounts),
            false,
            edge,
        );
        paint_summary(&mut lines[1..], width);

        if has_balance(snapshot) {
            lines.push(Line::default());
            lines.push(usage_heading(tr(k::USAGE_ACCOUNT_BALANCE)));
            let wallet_start = lines.len();
            let wallet = raw("deepseekBalanceDetail")
                .and_then(serde_json::Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|line| !line.is_empty());
            let mut seen = std::collections::HashSet::new();
            let wallet: Vec<_> = wallet.filter(|line| seen.insert(*line)).collect();
            if wallet.is_empty() {
                lines.push(crate::render::primitives::muted_line(format!(
                    "  {}",
                    tr(k::USAGE_NO_DATA)
                )));
            } else {
                for line in wallet {
                    if let Some((label, amount)) = line.split_once(": ") {
                        push_row(&mut lines, label, Some(amount.to_owned()), false, edge);
                    } else {
                        push_indented(&mut lines, Line::raw(line.to_owned()), 2, edge);
                    }
                }
            }
            paint_summary(&mut lines[wallet_start..], width);
        }

        for (heading, rows) in [
            (
                k::USAGE_GROUP_SESSION,
                &[
                    ("turns", k::USAGE_TURNS, false),
                    ("steps", k::USAGE_STEPS, false),
                    ("llmTimeMs", k::USAGE_LLM_TIME, false),
                    ("toolTimeMs", k::USAGE_TOOL_TIME, false),
                    ("avgTTFT", k::USAGE_AVG_TTFT, false),
                    ("tokPerSec", k::USAGE_TOK_PER_SEC, false),
                ][..],
            ),
            (
                k::USAGE_GROUP_TOKENS,
                &[
                    ("inputTokens", k::USAGE_INPUT_TOKENS, false),
                    ("outputTokens", k::USAGE_OUTPUT_TOKENS, false),
                    ("cacheReadTokens", k::USAGE_CACHE_READ, false),
                    ("cacheWriteTokens", k::USAGE_CACHE_WRITE, false),
                    ("cacheHitPct", k::USAGE_CACHE_HIT, false),
                ][..],
            ),
            (
                k::USAGE_GROUP_CONTEXT_DETAILS,
                &[
                    ("contextSystemTokens", k::USAGE_CONTEXT_SYSTEM, true),
                    ("contextToolsTokens", k::USAGE_CONTEXT_TOOLS, true),
                    ("contextMessageTokens", k::USAGE_CONTEXT_MESSAGES, true),
                ][..],
            ),
        ] {
            lines.push(Line::default());
            lines.push(usage_heading(tr(heading)));
            for (key, label, approximate) in rows {
                let value = raw(key).and_then(|value| usage_value(key, value));
                push_row(&mut lines, tr(label), value, *approximate, edge);
            }
        }
        UsageLayout {
            total: lines.len(),
            lines,
            progress,
        }
    }

    /// 窗口化内容行：按当前内区宽做自适应列，再按 `scroll` 滚动；footer
    /// 由渲染层钉底。
    pub fn visible_lines(
        &mut self,
        snapshot: Option<&StatusSnapshot>,
        width: usize,
        height: usize,
    ) -> Vec<Line<'static>> {
        self.visible_layout(snapshot, width, height).lines
    }

    pub(crate) fn visible_layout(
        &mut self,
        snapshot: Option<&StatusSnapshot>,
        width: usize,
        height: usize,
    ) -> UsageLayout {
        let mut layout = self.layout(snapshot, width);
        if height == 0 {
            self.viewport.set(0);
            layout.lines.clear();
            layout.progress = None;
            return layout;
        }
        let viewport = height.saturating_sub(1).max(1);
        self.viewport.set(viewport);
        let start = self.scroll.min(layout.total.saturating_sub(viewport));
        self.scroll = start;
        layout.lines = layout
            .lines
            .into_iter()
            .skip(start)
            .take(viewport)
            .collect();
        layout.progress = layout.progress.and_then(|mut progress| {
            if (start..start + layout.lines.len()).contains(&progress.row) {
                progress.row -= start;
                Some(progress)
            } else {
                None
            }
        });
        layout
    }

    /// 内容总行数（理想宽布局；滚动上限由渲染时的自适应布局重算）。
    pub fn line_count(&self, snapshot: Option<&StatusSnapshot>) -> usize {
        self.content_lines(snapshot).len()
    }

    /// 钉底 footer：窄屏逐级折叠但始终保留可见的 `Esc` 关闭入口。
    pub fn footer(&self, width: usize) -> &'static str {
        let full = tr(k::USAGE_FOOTER);
        if width >= UnicodeWidthStr::width(full) {
            return full;
        }
        let compact = tr(k::USAGE_FOOTER_COMPACT);
        if width >= UnicodeWidthStr::width(compact) {
            return compact;
        }
        tr(k::USAGE_FOOTER_MIN)
    }
}

fn usage_heading(label: &'static str) -> Line<'static> {
    Line::from(Span::styled(label, crate::theme::panel_heading()))
}

fn paint_summary(lines: &mut [Line<'static>], width: usize) {
    let style = Style::default().bg(crate::theme::ratcn_theme().field);
    for line in lines {
        *line = crate::selection::fill(std::mem::take(line).style(style), width, style);
    }
}

fn push_indented(lines: &mut Vec<Line<'static>>, line: Line<'static>, pad: usize, width: usize) {
    lines.extend(
        crate::tui::widgets::wrap_line(&line, width.saturating_sub(pad).max(1))
            .into_iter()
            .map(|mut line| {
                line.spans.insert(0, Span::raw(" ".repeat(pad)));
                line
            }),
    );
}

fn push_row(
    lines: &mut Vec<Line<'static>>,
    label: &str,
    value: Option<String>,
    approximate: bool,
    edge: usize,
) {
    let mut spans = Vec::new();
    push_usage_value(&mut spans, value, approximate);
    let value_width: usize = spans.iter().map(Span::width).sum();
    let label = Span::styled(format!("  {label}"), crate::theme::muted());
    if label.width() + 2 + value_width <= edge {
        let gap = if edge == usize::MAX {
            2
        } else {
            edge - label.width() - value_width
        };
        spans.splice(..0, [label, Span::raw(" ".repeat(gap))]);
        lines.push(Line::from(spans));
    } else {
        lines.push(Line::from(label));
        push_indented(lines, Line::from(spans), 4, edge);
    }
}

/// 追加一个值（缺失 → 「暂无数据」；近似值加标注）。
fn push_usage_value(spans: &mut Vec<Span<'static>>, value: Option<String>, approximate: bool) {
    match value {
        Some(value) => {
            spans.push(Span::styled(
                value,
                Style::default().fg(crate::theme::palette().text_primary),
            ));
            if approximate {
                spans.push(Span::styled(
                    format!(" {}", tr(k::USAGE_APPROX)),
                    crate::theme::muted(),
                ));
            }
        }
        None => spans.push(Span::styled(
            tr(k::USAGE_NO_DATA).to_string(),
            crate::theme::muted(),
        )),
    }
}

/// 单字段的展示值；缺失 → None（调用方显示「暂无数据」），零 → "0"。
fn usage_value(key: &str, value: &serde_json::Value) -> Option<String> {
    let number = num_u64(value)?;
    Some(match key {
        "llmTimeMs" | "toolTimeMs" => format_duration(number),
        "avgTTFT" => format_ttft(number),
        "tokPerSec" => return crate::status::format_status_value(key, value),
        "inputTokens" | "outputTokens" | "cacheReadTokens" | "cacheWriteTokens" => {
            format_human(number)
        }
        "contextUsed" | "contextMax" => format_human(number),
        "cacheHitPct" | "contextPct" => format!("{number}%"),
        "turns" => tw!(k::USAGE_TURN_VALUE, "n" => number),
        "steps" => tw!(k::USAGE_STEP_VALUE, "n" => number),
        "contextSystemTokens" | "contextToolsTokens" | "contextMessageTokens" => {
            format_human(number)
        }
        _ => number.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(values: serde_json::Value) -> StatusSnapshot {
        StatusSnapshot {
            revision: 1,
            as_of_seq: 1,
            values: values.as_object().cloned().unwrap_or_default(),
        }
    }

    #[test]
    fn context_bar_uses_the_reported_ratio_and_keeps_the_number_when_narrow() {
        let modal = UsageModal::new();
        let layout = |values, width| modal.layout(Some(&snapshot(values)), width);
        assert!(layout(serde_json::json!({}), 100).progress.is_none());
        let zero = layout(serde_json::json!({"contextPct": 0}), 100);
        assert!(zero.lines.iter().any(|row| row.to_string().contains("0%")));
        assert_eq!(zero.progress.unwrap().ratio, 0.0);
        assert_eq!(
            layout(serde_json::json!({"contextPct": 50}), 100)
                .progress
                .unwrap()
                .ratio,
            0.5
        );
        let narrow = layout(serde_json::json!({"contextPct": 50}), 16);
        assert!(
            narrow
                .lines
                .iter()
                .any(|row| row.to_string().contains("50%"))
        );
        assert!(narrow.progress.is_none());
    }

    #[test]
    fn context_distinguishes_true_zero_small_share_and_missing_ratio() {
        let modal = UsageModal::new();
        let layout = |values| modal.layout(Some(&snapshot(values)), 60);
        let zero = layout(serde_json::json!({"contextUsed": 0, "contextMax": 1024}));
        let small =
            layout(serde_json::json!({"contextUsed": 1, "contextMax": 524288, "contextPct": 0}));
        let missing = layout(serde_json::json!({"contextUsed": 0, "contextMax": 0}));
        assert_eq!(zero.progress.unwrap().ratio, 0.0);
        assert!(small.progress.unwrap().ratio > 0.0);
        assert!(missing.progress.is_none());
        assert!(zero.lines[1].to_string().contains("0%"));
        assert!(small.lines[1].to_string().contains("0%"));
        assert!(missing.lines[1].to_string().contains(tr(k::USAGE_NO_DATA)));
        let lines: Vec<_> = zero.lines.iter().map(ToString::to_string).collect();
        assert!(
            lines
                .iter()
                .all(|line| !line.contains(tr(k::USAGE_ACCOUNT_BALANCE)))
        );
        let wallet = layout(serde_json::json!({
            "deepseekBalanceState": "checking",
            "deepseekBalanceDetail": ["Checking…"]
        }));
        let lines: Vec<_> = wallet.lines.iter().map(ToString::to_string).collect();
        let wallet = lines
            .iter()
            .position(|line| line.contains(tr(k::USAGE_ACCOUNT_BALANCE)))
            .unwrap();
        let stats = lines
            .iter()
            .position(|line| line.contains(tr(k::USAGE_GROUP_SESSION)))
            .unwrap();
        assert!(wallet > 2 && wallet < stats);
    }

    #[test]
    fn missing_fields_are_no_data_and_zero_is_zero() {
        let snap = snapshot(serde_json::json!({
            "turns": 0,
            "steps": 3,
            "inputTokens": 0,
            "outputTokens": 1200
        }));
        let lines = UsageModal::new().content_lines(Some(&snap));
        let text: Vec<String> = lines.iter().map(|line| line.to_string()).collect();
        let joined = text.join("\n");
        assert!(joined.contains("0"), "zero value rendered: {joined}");
        assert!(joined.contains("暂无数据"), "missing field named: {joined}");
        assert!(
            joined.matches("暂无数据").count() >= 5,
            "all reserved optional fields stay explicit: {joined}"
        );
    }

    #[test]
    fn context_classification_rows_are_marked_approximate() {
        let snap = snapshot(serde_json::json!({
            "contextSystemTokens": 10,
            "contextToolsTokens": 20,
            "contextMessageTokens": 30
        }));
        let lines = UsageModal::new().content_lines(Some(&snap));
        let joined = lines
            .iter()
            .map(|line| line.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(
            joined.matches("（近似）").count(),
            3,
            "each classification value marked approximate: {joined}"
        );
    }

    #[test]
    fn status_snapshot_data_fields_render_in_the_panel() {
        // Contract bridge with the data-connect branch's StatusSnapshotValues:
        // every key it now populates must be consumed by the Rust panel rather
        // than fall back to "no data".
        let snap = snapshot(serde_json::json!({
            "deepseekBalanceState": "available",
            "deepseekBalanceDetail": ["Wallet: CNY 0", "Bonus wallet: USD 42.50"],
            "turns": 3,
            "steps": 12,
            "llmTimeMs": 65_000,
            "toolTimeMs": 8_000,
            "avgTTFT": 1_900,
            "tokPerSec": 42.8,
            "inputTokens": 12_000,
            "outputTokens": 3_400,
            "cacheReadTokens": 5_000,
            "cacheWriteTokens": 100,
            "cacheHitPct": 29,
            "contextUsed": 281_000,
            "contextMax": 1_000_000,
            "contextPct": 28,
            "contextSystemTokens": 1_000,
            "contextToolsTokens": 2_000,
            "contextMessageTokens": 3_000
        }));
        let joined = UsageModal::new()
            .content_lines(Some(&snap))
            .iter()
            .map(|line| line.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        for expected in [
            "1m05s",
            "8s",
            "1.9s",
            "42.8 tok/s",
            "12K",
            "3.4K",
            "5K",
            "29%",
            "281K",
            "1M",
            "28%",
            "CNY 0",
            "USD 42.50",
        ] {
            assert!(
                joined.contains(expected),
                "populated status field {expected} rendered: {joined}"
            );
        }
        assert!(
            !joined.contains("暂无数据"),
            "data-connected snapshot has no unavailable rows: {joined}"
        );
    }

    #[test]
    fn english_context_labels_distinguish_tokens_from_the_window_ratio() {
        // the Context group used to label both the token count and the
        // percentage as "Used". Each value must now sit on a label that says
        // what it measures.
        let previous = crate::i18n::locale();
        crate::i18n::set_locale(crate::i18n::Locale::En);
        let snap = snapshot(serde_json::json!({
            "contextUsed": 281_000,
            "contextMax": 1_000_000,
            "contextPct": 28
        }));
        let texts: Vec<String> = UsageModal::new()
            .content_lines(Some(&snap))
            .iter()
            .map(|line| line.to_string())
            .collect();
        assert!(
            texts
                .iter()
                .any(|line| line.contains("Used") && line.contains("281K")),
            "the token count keeps a quantity label: {texts:?}"
        );
        assert!(
            texts
                .iter()
                .any(|line| line.contains("Occupancy") && line.contains("28%")),
            "the ratio gets its own label: {texts:?}"
        );
        assert!(
            !texts
                .iter()
                .any(|line| line.contains("Used") && line.contains("28%")),
            "the percentage never shares the token label: {texts:?}"
        );
        assert_eq!(
            texts
                .iter()
                .filter(|line| line.trim_start().starts_with("Used"))
                .count(),
            1,
            "exactly one Used label in the panel: {texts:?}"
        );
        crate::i18n::set_locale(previous);
    }

    #[test]
    fn scrolling_clamps_and_footer_reserves_one_row() {
        let snap = snapshot(serde_json::json!({}));
        let mut modal = UsageModal::new();
        let total = modal.line_count(Some(&snap));
        assert!(total > 3);
        let visible = modal.visible_lines(Some(&snap), 22, 3);
        assert_eq!(visible.len(), 2, "one row reserved for pinned footer");
        modal.end();
        let visible = modal.visible_lines(Some(&snap), 22, 3);
        assert_eq!(visible.len(), 2);
        modal.scroll_by(-1000);
        assert_eq!(modal.scroll, 0);
    }

    #[test]
    fn narrow_zh_widths_stack_labels_and_keep_values_readable() {
        let snap = snapshot(serde_json::json!({
            "inputTokens": 1200,
            "contextSystemTokens": 10
        }));
        for inner in [22usize, 28, 33] {
            let lines = UsageModal::new().content_lines_for_width(Some(&snap), inner);
            let texts: Vec<String> = lines
                .iter()
                .map(|line| line.to_string().trim().to_string())
                .collect();
            assert!(
                texts.iter().any(|line| line.contains("1.2K")),
                "input value readable at inner {inner}: {texts:?}"
            );
            assert!(
                texts
                    .iter()
                    .any(|line| line.contains("10") && line.contains("（近似）")),
                "approx value readable at inner {inner}: {texts:?}"
            );
        }
    }

    #[test]
    fn narrow_en_widths_stack_labels_and_keep_values_readable() {
        let previous = crate::i18n::locale();
        crate::i18n::set_locale(crate::i18n::Locale::En);
        let snap = snapshot(serde_json::json!({
            "inputTokens": 1200,
            "contextSystemTokens": 10
        }));
        for inner in [22usize, 29, 36] {
            let lines = UsageModal::new().content_lines_for_width(Some(&snap), inner);
            let texts: Vec<String> = lines
                .iter()
                .map(|line| line.to_string().trim().to_string())
                .collect();
            assert!(
                texts.iter().any(|line| line.contains("1.2K")),
                "input value readable at inner {inner}: {texts:?}"
            );
            assert!(
                texts
                    .iter()
                    .any(|line| line.contains("10") && line.contains("(approx.)")),
                "approx value readable at inner {inner}: {texts:?}"
            );
        }
        crate::i18n::set_locale(previous);
    }

    #[test]
    fn compact_footer_always_keeps_a_visible_esc_close_entry() {
        let modal = UsageModal::new();
        for inner in [22usize, 28, 36] {
            let footer = modal.footer(inner);
            assert!(
                footer.contains("Esc"),
                "close entry visible at {inner}: {footer}"
            );
            assert!(
                UnicodeWidthStr::width(footer) <= inner,
                "footer fits at {inner}: {footer}"
            );
        }
        assert_eq!(modal.footer(6), tr(k::USAGE_FOOTER_MIN));
    }

    #[test]
    fn no_snapshot_reports_every_field_as_unavailable() {
        let lines = UsageModal::new().content_lines(None);
        let joined = lines
            .iter()
            .map(|line| line.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(joined.contains(tr(k::USAGE_GROUP_SESSION)));
        assert!(joined.contains(tr(k::USAGE_NO_DATA)));
    }
}
