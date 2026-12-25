use super::projection::{ActionSegment, ToolActionKind, tool_action_kind};
use super::*;
use crate::theme;

#[derive(Clone, Copy)]
enum ActivityLabel {
    Running,
    Approval,
    Retry { narrow: bool },
}

impl ActivityLabel {
    fn label(self) -> &'static str {
        tr(match self {
            Self::Running => k::TOOL_STATUS_RUNNING,
            Self::Approval => k::TL_APPROVE,
            Self::Retry { narrow: true } => k::TL_RETRY_SHORT,
            Self::Retry { narrow: false } => k::TL_RETRY,
        })
    }
    fn style(self) -> Style {
        match self {
            Self::Approval => theme::warning(),
            Self::Running | Self::Retry { .. } => theme::tool_result_style(),
        }
    }
}

#[derive(Default)]
pub(super) struct RowActivity {
    running: Vec<ToolActionKind>,
    label: Option<ActivityLabel>,
}

impl PresentationModel {
    pub(super) fn timeline_activity(
        &self,
        waits: &HashMap<u64, ApprovalWait>,
        width: u16,
    ) -> HashMap<usize, RowActivity> {
        let mut rows = HashMap::new();
        if !self.is_default_merge_mode() {
            return rows;
        }
        for id in self.unsettled_tools.iter().copied().chain(self.thinking_id) {
            let Some(&idx) = self.entry_index.get(&id) else {
                continue;
            };
            let entry = &self.entries[idx];
            if entry.group_type_counts.is_none() && !entry.is_batch_member() {
                continue;
            }
            let Some(node) = self.source_node(id).filter(|n| !n.settled && !n.shadowed) else {
                continue;
            };
            let row = rows.entry(idx).or_insert_with(RowActivity::default);
            let kind = match node.kind {
                FullscreenNodeKind::Thinking if self.retrying.is_some() => {
                    row.label.get_or_insert(ActivityLabel::Retry {
                        narrow: width <= 48,
                    });
                    continue;
                }
                FullscreenNodeKind::Thinking => ToolActionKind::Thought,
                FullscreenNodeKind::Tool => {
                    if let Some(wait) = waits.get(&id) {
                        if matches!(wait, ApprovalWait::Label) {
                            row.label = Some(ActivityLabel::Approval);
                        }
                        continue;
                    }
                    if node
                        .execution
                        .as_ref()
                        .is_some_and(|track| track.approval_stopped)
                    {
                        continue;
                    }
                    if entry.is_batch_member() && !entry.group_header && self.is_default_preset() {
                        row.label = Some(ActivityLabel::Running);
                    }
                    tool_action_kind(node).unwrap_or(ToolActionKind::Call)
                }
                _ => continue,
            };
            if !row.running.contains(&kind) {
                row.running.push(kind);
            }
        }
        rows
    }
}

impl RowActivity {
    fn segment_style(&self, kind: ToolActionKind) -> Style {
        if self.running.contains(&kind) {
            theme::primary_text().add_modifier(Modifier::BOLD)
        } else {
            theme::tool_result_style()
        }
    }

    fn prefix(&self, collapsed: bool) -> Span<'static> {
        if !self.running.is_empty() {
            Span::styled(
                format!("{} ", crate::status_symbols::running()),
                theme::focus(),
            )
        } else {
            Span::styled(if collapsed { "▸ " } else { "▾ " }, theme::chevron())
        }
    }

    fn budget(&self, width: usize) -> usize {
        width.saturating_sub(self.label.map_or(0, |w| w.label().width() + 2))
    }

    fn finish(&self, mut line: Line<'static>, width: usize) -> Line<'static> {
        if let Some(word) = self.label {
            line = crate::tui::truncate_line(line, self.budget(width));
            line.push_span("  ");
            line.push_span(Span::styled(word.label(), word.style()));
        }
        crate::tui::truncate_line(line, width)
    }

    pub(super) fn paint(
        &self,
        entry: &ProjectedNode,
        line: &Line<'static>,
        width: usize,
    ) -> Line<'static> {
        if entry.group_type_counts.is_some() {
            return header(entry, width, self);
        }
        let mut line = line.clone();
        if let Some(prefix) = line
            .spans
            .get_mut(usize::from(entry.group_branch.is_some()))
        {
            *prefix = self.prefix(entry.collapsed);
        }
        self.finish(line, width)
    }
}

pub(super) fn header(entry: &ProjectedNode, width: usize, state: &RowActivity) -> Line<'static> {
    let segments = entry.group_type_counts.as_deref().unwrap_or_default();
    let available = state.budget(width);
    let muted = theme::tool_result_style();
    let render = |keep: &[bool], padded: bool, short: bool| {
        let mut line = Line::from(state.prefix(entry.collapsed));
        let mut omitted = 0;
        let mut append = |span: Span<'static>| {
            if line.spans.len() > 1 {
                line.push_span(Span::styled(" · ", muted));
            }
            line.push_span(span);
        };
        for (idx, ActionSegment { kind, label, count }) in segments.iter().enumerate() {
            if !keep[idx] {
                omitted += count;
                continue;
            }
            if omitted > 0 {
                append(more(omitted, short));
                omitted = 0;
            }
            let style = state.segment_style(*kind);
            let slot = if padded && idx + 1 < segments.len() {
                DEFAULT_GROUP_COUNT_WIDTH
            } else {
                0
            };
            append(Span::styled(format!("{label} × {count:<slot$}"), style));
        }
        if omitted > 0 {
            append(more(omitted, short));
        }
        line
    };
    let mut keep = vec![true; segments.len()];
    for pad in [true, false] {
        let line = render(&keep, pad, false);
        if line.width() <= available {
            return state.finish(line, width);
        }
    }
    let mut order: Vec<_> = (0..segments.len()).rev().collect();
    order.sort_by_key(|&i| {
        (
            state.running.contains(&segments[i].kind),
            i + 1 == segments.len(),
        )
    });
    for short in [false, true] {
        keep.fill(true);
        for &i in order.iter().take(order.len().saturating_sub(1)) {
            if !short && (i == 0 || state.running.contains(&segments[i].kind)) {
                break;
            }
            keep[i] = false;
            let line = render(&keep, false, short);
            if line.width() <= available {
                return state.finish(line, width);
            }
        }
    }
    if let Some(i) = keep.iter().position(|&yes| yes) {
        let mut line = Line::from(state.prefix(entry.collapsed));
        let segment = &segments[i];
        let before: usize = segments[..i].iter().map(|s| s.count).sum();
        let after: usize = segments[i + 1..].iter().map(|s| s.count).sum();
        if before > 0 {
            line.push_span(Span::styled(format!("…+{before} "), muted));
        }
        let mut suffix = format!("×{}", segment.count);
        if after > 0 {
            suffix.push_str(&format!(" …+{after}"));
        }
        let label = crate::render::tool::fit(
            &segment.label,
            available.saturating_sub(line.width() + suffix.width()),
        );
        line.push_span(Span::styled(label, state.segment_style(segment.kind)));
        line.push_span(Span::styled(suffix, muted));
        return state.finish(line, width);
    }
    state.finish(Line::from(state.prefix(entry.collapsed)), width)
}

fn more(count: usize, short: bool) -> Span<'static> {
    let text = if short {
        format!("…+{count}")
    } else {
        tw!(k::TL_MORE_ACTIONS, "n" => count.to_string())
    };
    Span::styled(text, theme::tool_result_style())
}
