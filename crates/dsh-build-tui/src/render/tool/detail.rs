//! the ONE tool-detail field projection used by the Block Viewer.
//!
//! Reads only facts already retained on the presentation node: the complete
//! raw `arguments`, the durable result content value, the tool-private result
//! meta, real cwd/exit/signal/error identity, the two envelope times, and the
//! real truncation/spill limits. Absent fields render nothing — no fabricated
//! `exit 0`, duration, cwd, or success. Labels are UI chrome.

use serde_json::Value;

use crate::i18n::{k, tr};

use super::title::single_line;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ToolDetailTone {
    Body,
    Aux,
    Error,
}

#[derive(Debug, Clone)]
pub(crate) struct ToolDetailRow {
    /// UI label (chrome) when the row is one labeled fact.
    pub(crate) label: Option<String>,
    /// Visible value text.
    pub(crate) value: String,
    /// Real source delimiter for a row split from a raw multi-line payload.
    /// `None` for a labeled single-line fact; copy joins such rows with `\n`.
    pub(crate) delimiter: Option<String>,
    pub(crate) tone: ToolDetailTone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ToolDetailSectionKind {
    Facts,
    Args,
    Result,
    Meta,
}

impl ToolDetailSectionKind {
    pub(crate) fn code(self) -> u64 {
        match self {
            Self::Facts => 1,
            Self::Args => 2,
            Self::Result => 3,
            Self::Meta => 4,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct ToolDetailSection {
    pub(crate) header: String,
    pub(crate) kind: ToolDetailSectionKind,
    pub(crate) rows: Vec<ToolDetailRow>,
}

pub(crate) struct ToolDetailFacts<'a> {
    pub(crate) view: Option<&'a Value>,
    pub(crate) raw_arguments: Option<&'a str>,
    pub(crate) raw_result: Option<&'a Value>,
    pub(crate) result_meta: Option<&'a Value>,
    pub(crate) failure_reason: Option<&'a str>,
    pub(crate) error_name: Option<&'a str>,
    pub(crate) error_code: Option<&'a str>,
    pub(crate) is_error: Option<bool>,
    pub(crate) started_at: Option<f64>,
    pub(crate) finished_at: Option<f64>,
    pub(crate) promoted_job: Option<&'a str>,
}

/// Split raw text into `(line, delimiter)` pairs, preserving `\r\n` and a
/// missing final delimiter exactly. Empty input yields no rows.
pub(crate) fn split_source_lines(text: &str) -> Vec<(String, Option<String>)> {
    let mut out = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        if let Some(position) = rest.find('\n') {
            let raw = &rest[..position];
            let (line, delimiter) = raw
                .strip_suffix('\r')
                .map_or((raw, "\n"), |line| (line, "\r\n"));
            out.push((line.to_string(), Some(delimiter.to_string())));
            rest = &rest[position + 1..];
        } else {
            out.push((rest.to_string(), None));
            break;
        }
    }
    out
}

fn value_string(value: Option<&Value>, key: &str) -> Option<String> {
    value
        .and_then(|value| value.get(key))
        .and_then(|value| value.as_str())
        .map(str::to_string)
        .filter(|text| !text.trim().is_empty())
}

fn value_bool(value: Option<&Value>, key: &str) -> bool {
    value
        .and_then(|value| value.get(key))
        .and_then(|value| value.as_bool())
        .unwrap_or(false)
}

fn push_labeled(rows: &mut Vec<ToolDetailRow>, label: &str, value: String, tone: ToolDetailTone) {
    if value.trim().is_empty() {
        return;
    }
    rows.push(ToolDetailRow {
        label: Some(label.to_string()),
        value: crate::work_surfaces::output::plain(&value),
        delimiter: None,
        tone,
    });
}

fn push_notice(rows: &mut Vec<ToolDetailRow>, value: String, tone: ToolDetailTone) {
    if value.trim().is_empty() {
        return;
    }
    rows.push(ToolDetailRow {
        label: None,
        value,
        delimiter: None,
        tone,
    });
}

fn push_raw(rows: &mut Vec<ToolDetailRow>, text: &str) {
    for (line, delimiter) in split_source_lines(&crate::work_surfaces::output::plain(text)) {
        rows.push(ToolDetailRow {
            label: None,
            value: line,
            delimiter,
            tone: ToolDetailTone::Body,
        });
    }
}

fn push_fact(rows: &mut Vec<ToolDetailRow>, label: &str, value: String, tone: ToolDetailTone) {
    push_labeled(rows, label, value, tone);
}

fn pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_else(|_| "<unserializable>".to_string())
}

/// Build the complete detail document. `None`/empty facts produce no sections.
pub(crate) fn detail_sections(
    facts: &ToolDetailFacts<'_>,
    tz_offset_minutes: i64,
    show_timing: bool,
) -> Vec<ToolDetailSection> {
    let view = facts.view;
    let mut sections = Vec::new();

    let mut facts_rows: Vec<ToolDetailRow> = Vec::new();
    if let Some(description) = value_string(view, "description") {
        push_fact(
            &mut facts_rows,
            tr(k::TOOL_DETAIL_DESCRIPTION),
            single_line(&description),
            ToolDetailTone::Body,
        );
    }
    if let Some(cwd) = value_string(view, "cwd") {
        push_fact(
            &mut facts_rows,
            tr(k::TOOL_DETAIL_CWD),
            cwd,
            ToolDetailTone::Body,
        );
    }
    // the read card's own window coordinates are retained facts; keep them
    // reachable in the detail instead of dropping them with the old header.
    if view
        .and_then(|view| view.get("card"))
        .and_then(Value::as_str)
        == Some("read")
    {
        if let Some(offset) = view
            .and_then(|view| view.get("offset"))
            .and_then(Value::as_u64)
        {
            push_fact(
                &mut facts_rows,
                tr(k::TOOL_DETAIL_OFFSET),
                offset.to_string(),
                ToolDetailTone::Body,
            );
        }
        if let Some(total) = view
            .and_then(|view| view.get("totalLines"))
            .and_then(Value::as_u64)
        {
            push_fact(
                &mut facts_rows,
                tr(k::TOOL_DETAIL_TOTAL),
                total.to_string(),
                ToolDetailTone::Body,
            );
        }
    }
    if let Some(code) = view
        .and_then(|view| view.get("exitCode"))
        .and_then(|value| value.as_i64())
    {
        push_fact(
            &mut facts_rows,
            tr(k::TOOL_DETAIL_EXIT),
            code.to_string(),
            ToolDetailTone::Body,
        );
    }
    if let Some(signal) = value_string(view, "signal") {
        push_fact(
            &mut facts_rows,
            tr(k::TOOL_DETAIL_SIGNAL),
            signal,
            ToolDetailTone::Body,
        );
    }
    if facts.error_name.is_some() || facts.error_code.is_some() {
        let text = match (facts.error_name, facts.error_code) {
            (Some(name), Some(code)) => format!("{name} ({code})"),
            (Some(name), None) => name.to_string(),
            (None, Some(code)) => code.to_string(),
            (None, None) => String::new(),
        };
        push_fact(
            &mut facts_rows,
            tr(k::TOOL_DETAIL_ERROR),
            text,
            ToolDetailTone::Error,
        );
    }
    if facts.is_error == Some(true) && facts.error_name.is_none() && facts.error_code.is_none() {
        push_notice(
            &mut facts_rows,
            tr(k::TOOL_DETAIL_IS_ERROR).to_string(),
            ToolDetailTone::Error,
        );
    }
    if let Some(started) = facts
        .started_at
        .and_then(|time| crate::tui::format_ts_full(Some(time), tz_offset_minutes))
    {
        push_fact(
            &mut facts_rows,
            tr(k::TOOL_DETAIL_STARTED),
            started,
            ToolDetailTone::Body,
        );
    }
    if let Some(finished) = facts
        .finished_at
        .and_then(|time| crate::tui::format_ts_full(Some(time), tz_offset_minutes))
    {
        push_fact(
            &mut facts_rows,
            tr(k::TOOL_DETAIL_FINISHED),
            finished,
            ToolDetailTone::Body,
        );
    }
    if show_timing
        && let (Some(started), Some(finished)) = (facts.started_at, facts.finished_at)
        && started.is_finite()
        && finished.is_finite()
        && finished >= started
    {
        push_fact(
            &mut facts_rows,
            tr(k::TOOL_DETAIL_ELAPSED),
            crate::tui::format_duration_short((finished - started) as u64),
            ToolDetailTone::Aux,
        );
    }
    if let Some(job) = facts.promoted_job.filter(|job| !job.trim().is_empty()) {
        push_fact(
            &mut facts_rows,
            tr(k::TOOL_DETAIL_JOB),
            job.to_string(),
            ToolDetailTone::Aux,
        );
    }
    // Real truncation/spill limits from the durable result meta or the
    // presenter's own search flag. Never claimed when the field is absent.
    if value_bool(view, "truncated") || value_bool(facts.result_meta, "truncated") {
        push_notice(
            &mut facts_rows,
            tr(k::TOOL_DETAIL_TRUNCATED).to_string(),
            ToolDetailTone::Aux,
        );
    }
    if let Some(spill) = value_string(facts.result_meta, "spillPath") {
        push_fact(
            &mut facts_rows,
            tr(k::TOOL_DETAIL_SPILL),
            spill,
            ToolDetailTone::Aux,
        );
    }
    if let Some(reason) = facts
        .failure_reason
        .map(str::trim)
        .filter(|reason| !reason.is_empty())
    {
        push_labeled(
            &mut facts_rows,
            tr(k::TOOL_DETAIL_REASON),
            reason.to_string(),
            ToolDetailTone::Error,
        );
    }
    if !facts_rows.is_empty() {
        sections.push(ToolDetailSection {
            header: tr(k::TOOL_DETAIL_FACTS).to_string(),
            kind: ToolDetailSectionKind::Facts,
            rows: facts_rows,
        });
    }

    if let Some(raw) = facts.raw_arguments.filter(|raw| !raw.trim().is_empty()) {
        let mut rows = Vec::new();
        push_raw(&mut rows, raw);
        if !rows.is_empty() {
            sections.push(ToolDetailSection {
                header: tr(k::TOOL_DETAIL_ARGS).to_string(),
                kind: ToolDetailSectionKind::Args,
                rows,
            });
        }
    }
    // A history tool's single text block is already the exact primary
    // document. Do not append the same event as escaped JSON a second time.
    if let Some(raw) = facts.raw_result
        && !(super::session_history(view).is_some()
            && view.and_then(|v| v.get("content")) == Some(raw))
    {
        let mut rows = Vec::new();
        push_raw(&mut rows, &pretty(raw));
        if !rows.is_empty() {
            sections.push(ToolDetailSection {
                header: tr(k::TOOL_DETAIL_RESULT).to_string(),
                kind: ToolDetailSectionKind::Result,
                rows,
            });
        }
    }
    if let Some(meta) = facts.result_meta {
        let mut rows = Vec::new();
        push_raw(&mut rows, &pretty(meta));
        if !rows.is_empty() {
            sections.push(ToolDetailSection {
                header: tr(k::TOOL_DETAIL_META).to_string(),
                kind: ToolDetailSectionKind::Meta,
                rows,
            });
        }
    }

    sections
}

/// The real duration text shared by the compact title and the detail row.
pub(crate) fn duration_text(started: Option<f64>, finished: Option<f64>) -> Option<String> {
    match (started, finished) {
        (Some(start), Some(end)) if start.is_finite() && end.is_finite() && end >= start => {
            Some(crate::tui::format_duration_short((end - start) as u64))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn raw_lines_preserve_crlf_and_missing_final_delimiter() {
        assert_eq!(
            split_source_lines(" a \r\n\r\nb"),
            vec![
                (" a ".to_string(), Some("\r\n".to_string())),
                (String::new(), Some("\r\n".to_string())),
                ("b".to_string(), None),
            ]
        );
        assert!(split_source_lines("").is_empty());
    }

    #[test]
    fn absent_fields_are_not_fabricated() {
        let view = json!({"card":"terminal","output":"x"});
        let facts = ToolDetailFacts {
            view: Some(&view),
            raw_arguments: None,
            raw_result: None,
            result_meta: None,
            failure_reason: None,
            error_name: None,
            error_code: None,
            is_error: None,
            started_at: None,
            finished_at: None,
            promoted_job: None,
        };
        assert!(detail_sections(&facts, 0, true).is_empty());
    }

    #[test]
    fn real_times_meta_and_raw_values_are_all_reachable() {
        let view =
            json!({"card":"terminal","output":"x","exitCode":3,"cwd":"/repo","signal":"SIGTERM"});
        let result = json!([{"type":"text","text":"out"}]);
        let meta = json!({"truncated":true,"spillPath":"/tmp/spill.log"});
        let facts = ToolDetailFacts {
            view: Some(&view),
            raw_arguments: Some("{\"command\":\"a\\r\\nb\"}"),
            raw_result: Some(&result),
            result_meta: Some(&meta),
            failure_reason: Some("denied"),
            error_name: Some("ToolError"),
            error_code: Some("E1"),
            is_error: Some(true),
            started_at: Some(1_000.0),
            finished_at: Some(2_500.0),
            promoted_job: Some("job-1"),
        };
        let sections = detail_sections(&facts, 0, true);
        let joined = sections
            .iter()
            .flat_map(|section| section.rows.iter())
            .map(|row| {
                row.label.as_ref().map_or_else(
                    || row.value.clone(),
                    |label| format!("{label} {}", row.value),
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(joined.contains("/repo"));
        assert!(joined.contains("退出码 3"), "{joined}");
        assert!(joined.contains("SIGTERM"));
        assert!(joined.contains("1.5s"));
        assert!(joined.contains("ToolError"));
        assert!(joined.contains("spill.log"));
        assert!(joined.contains("denied"));
        assert!(joined.contains("\"command\""));
    }
}
