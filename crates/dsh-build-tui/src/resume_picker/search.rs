//! Search excerpts and per-response navigation for the session picker.

use super::*;
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Debug, Clone)]
pub struct SearchHit {
    pub(super) order: usize,
    pub(super) snippet: String,
    highlights: Vec<Range<usize>>,
    source: Option<&'static str>,
    seq: Option<u64>,
    time: Option<f64>,
}

impl SearchHit {
    pub(super) fn from_item(item: &Value, order: usize) -> Self {
        let mut snippet = String::new();
        let mut highlights = Vec::new();
        if let Some(segments) = item["segments"].as_array() {
            for segment in segments {
                let start = snippet.len();
                snippet.push_str(segment["text"].as_str().unwrap_or_default());
                if segment["highlight"] == true && snippet.len() > start {
                    highlights.push(start..snippet.len());
                }
            }
        } else if let Some(text) = item["snippet"].as_str() {
            snippet.push_str(text);
        }
        let source = match item["field"].as_str() {
            Some("title") => Some(k::RESUME_MATCH_TITLE),
            Some("prompt") => Some(k::RESUME_MATCH_PROMPT),
            Some("response") => Some(k::RESUME_MATCH_RESPONSE),
            Some("thinking") => Some(k::RESUME_MATCH_THINKING),
            Some("tool-call") => Some(k::RESUME_MATCH_CALL),
            Some("tool-result") => Some(k::RESUME_MATCH_RESULT),
            _ => None,
        };
        Self {
            order,
            snippet,
            highlights,
            source,
            seq: item["seq"].as_u64(),
            time: item["time"]
                .as_f64()
                .filter(|t| (0.0..=8.64e15).contains(t)),
        }
    }
}

pub(super) fn snippet_line(
    raw: &str,
    hit: Option<&SearchHit>,
    width: Option<usize>,
    tz: i64,
) -> Line<'static> {
    let width = width.unwrap_or(240);
    let runs = snippet_runs(raw, hit.map_or(&[], |h| h.highlights.as_slice()));
    // Spend columns on the hits first, sharing the rest between context
    // runs. A distant second hit need not disappear behind a long prefix.
    let mut marked = runs.iter().filter(|(hit, _)| *hit).count();
    let mut gaps = runs.len() - marked;
    let hit_width: usize = runs
        .iter()
        .filter(|(hit, _)| *hit)
        .map(|(_, s)| s.width())
        .sum();
    // Preserve enough space for the highlights and one ellipsis per gap
    // before adding the date, time and decorative indent.
    let prefix = snippet_prefix(hit, tz, width, (hit_width + gaps).max(8));
    let budget = width - prefix.width();
    let mut spans = vec![Span::styled(prefix, secondary_style())];
    let mut hit_budget = hit_width.min(budget.saturating_sub(gaps.min(budget / 3)));
    let mut context_budget = budget - hit_budget;
    let hits_fit = hit_width <= hit_budget;
    let context_fits = runs
        .iter()
        .filter(|(hit, _)| !*hit)
        .map(|(_, s)| s.width())
        .sum::<usize>()
        <= context_budget;
    let has_hits = marked > 0;
    for (i, (is_hit, text)) in runs.into_iter().enumerate() {
        let (remaining, count, style) = if is_hit {
            (
                &mut hit_budget,
                &mut marked,
                crate::theme::info().add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
            )
        } else {
            (&mut context_budget, &mut gaps, secondary_style())
        };
        let allowance = if (is_hit && hits_fit) || (!is_hit && context_fits) {
            text.width()
        } else {
            *remaining / *count
        };
        let fitted = if i == 0 && !is_hit && has_hits && allowance > 0 && text.width() > allowance {
            let mut columns = allowance - 1;
            let mut start = text.len();
            for (offset, glyph) in text.grapheme_indices(true).rev() {
                let Some(left) = columns.checked_sub(glyph.width()) else {
                    break;
                };
                columns = left;
                start = offset;
            }
            format!("…{}", &text[start..])
        } else {
            truncate_to_width(&text, allowance)
        };
        *count -= 1;
        *remaining = remaining.saturating_sub(fitted.width());
        if !fitted.is_empty() {
            spans.push(Span::styled(fitted, style));
        }
    }
    Line::from(spans)
}

fn snippet_prefix(hit: Option<&SearchHit>, tz: i64, width: usize, reserve: usize) -> String {
    let mut label = String::new();
    let available = width.saturating_sub(reserve);
    if let Some(hit) = hit {
        if let Some(source) = hit.source {
            label.push_str(&format!("[{}] ", tr(source)));
        }
        if let Some(seq) = hit.seq {
            label.push_str(&format!("#{seq} "));
        }
        if let Some(ms) = hit.time {
            let stamp = crate::tui::format_ts(ms, tz);
            let short = stamp.rsplit(' ').next().unwrap_or_default();
            for time in [stamp.as_str(), short] {
                if label.width() + time.width() < available {
                    label.push_str(time);
                    label.push(' ');
                    break;
                }
            }
        }
    }
    let indent = " ".repeat(available.saturating_sub(label.width()).min(4));
    truncate_to_width(&(indent + &label), width.saturating_sub(4))
}

fn snippet_runs(raw: &str, highlights: &[Range<usize>]) -> Vec<(bool, String)> {
    let mut ranges = highlights.iter().peekable();
    // Segment the whole excerpt: even a valid scalar boundary can fall
    // inside a flag, a combining sequence or a family emoji.
    let mut runs: Vec<(bool, String)> = Vec::new();
    let mut space = None;
    for (start, cluster) in raw.grapheme_indices(true) {
        while ranges.peek().is_some_and(|span| span.end <= start) {
            ranges.next();
        }
        let marked = ranges
            .peek()
            .is_some_and(|span| span.start < start + cluster.len());
        if cluster.chars().any(|c| c.is_control() || c.is_whitespace()) {
            space = (!runs.is_empty()).then_some(marked);
            continue;
        }
        if let Some(marked) = space.take() {
            push_run(&mut runs, marked, " ");
        }
        push_run(&mut runs, marked, cluster);
    }
    runs
}

fn push_run(runs: &mut Vec<(bool, String)>, highlight: bool, text: &str) {
    if let Some((previous, run)) = runs.last_mut()
        && *previous == highlight
    {
        run.push_str(text);
    } else {
        runs.push((highlight, text.to_owned()));
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct SearchProgress {
    pub(super) complete: bool,
    pub(super) has_more: bool,
    pub(super) stalled: bool,
    pub(super) scope_incomplete: bool,
    retry_at: Option<Instant>,
    counts: Option<(u64, u64)>,
}

impl SearchProgress {
    pub(super) fn from_payload(payload: &Value) -> Self {
        let counts = &payload["counts"];
        Self {
            complete: payload["complete"] == true && payload["hasMore"].is_boolean(),
            has_more: payload["hasMore"] == true && payload["building"] != true,
            stalled: payload["stalled"] == true,
            scope_incomplete: payload["scopeIncomplete"] == true,
            retry_at: payload["retryAfterMs"]
                .as_u64()
                .filter(|ms| *ms > 0 && payload["complete"] == false)
                .and_then(|ms| Instant::now().checked_add(Duration::from_millis(ms))),
            counts: counts["indexed"]
                .as_u64()
                .zip(counts["total"].as_u64())
                .filter(|(indexed, total)| indexed <= total),
        }
    }
}

impl ResumePicker {
    pub(crate) fn more_available(&self) -> bool {
        self.progress.has_more
            && !self.progress.stalled
            && self.can_switch_scope()
            && self.search_flat()
    }

    pub(crate) fn more_line(&self) -> Option<Line<'static>> {
        self.more_available().then(|| {
            let cursor = if self.more_focused { "▎ " } else { "  " };
            Line::styled(
                format!("{cursor}{}", tr(k::RESUME_LOAD_MORE)),
                crate::theme::focus().add_modifier(Modifier::BOLD),
            )
        })
    }

    pub(crate) fn search_stamp(&self) -> (Option<u32>, u32, u32, u32) {
        (
            self.snapshot_id,
            self.query_revision,
            self.scope_revision,
            self.result_frame_revision,
        )
    }

    pub(super) fn load_more(&mut self) -> Option<TuiAction> {
        self.more_available().then(|| self.follow_up("more"))
    }

    pub(crate) fn index_recheck(&mut self, now: Instant) -> Option<TuiAction> {
        if !self.can_switch_scope() || self.progress.retry_at? > now || !self.search_flat() {
            return None;
        }
        Some(self.follow_up("retry"))
    }

    fn follow_up(&mut self, kind: &str) -> TuiAction {
        let mut action = self.search_request();
        let scope = action.search_scope.as_mut().expect("search scope");
        scope.follow_up = Some(kind.into());
        scope.result_frame_revision = Some(self.result_frame_revision);
        self.last_click = None;
        self.progress = SearchProgress::default();
        self.search_status = Some(ResumeSearchStatus::Building);
        action
    }

    pub(crate) fn search_notes(&self, width: usize) -> Vec<Line<'static>> {
        let mut lines = Vec::new();
        let mut note = |text| lines.push(picker_note(text, width));
        let mut counts = self
            .progress
            .counts
            .map(|(indexed, total)| format!("{} {indexed}/{total}", tr(k::RESUME_INDEX_GLOBAL)));
        if let Some(status) = &self.search_status {
            let mut text = match status {
                ResumeSearchStatus::Building => tr(k::RESUME_SEARCH_BUILDING).to_owned(),
                ResumeSearchStatus::Error(message) => message.clone(),
            };
            if let Some(label) = &counts
                && text.width() + label.width() + 5 <= width
            {
                text.push_str(" · ");
                text.push_str(label);
                counts = None;
            }
            note(text);
        }
        if self.search_flat() && self.pending_scope() {
            note(tr(k::RESUME_SCOPE_INCOMPLETE).into());
        }
        if let Some(label) = counts {
            note(label);
        }
        let mut hints = Vec::new();
        if self.progress.stalled {
            hints.push(tr(k::RESUME_STALLED));
        } else if self.progress.has_more {
            hints.push(tr(k::RESUME_MORE));
        }
        if self.progress.retry_at.is_some() {
            hints.push(tr(k::RESUME_RECHECK));
        } else if self.progress.stalled
            || matches!(self.search_status, Some(ResumeSearchStatus::Error(_)))
        {
            hints.push(tr(k::RESUME_REFRESH));
        }
        if self.more_available() && hints.join(" · ").width() + " · Ctrl+N".width() <= width {
            hints.insert(1, "Ctrl+N");
        }
        if !hints.is_empty() {
            note(hints.join(" · "));
        }
        if matches!(self.search_selection, SearchSelection::NeedsChoice) {
            note(tr(k::RESUME_RESELECT).into());
        }
        lines
    }
}
