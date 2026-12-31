use super::{FlatModelEntry, ModelHitRow, k, tr};
use crate::render::tool::single_line;
use crate::selection::{
    MARKER_GUTTER, display_width, pad_cell, page_row, right_cell, shorten_middle,
};
use crate::theme;
use ratatui::text::{Line, Span};

/// Wrap the value before adding its caption, so continuation lines keep the same column.
pub(crate) fn model_field_rows(
    label: &str,
    indent: usize,
    value: &str,
    width: usize,
) -> Vec<Line<'static>> {
    let room = width.saturating_sub(indent);
    let value = Line::from(Span::styled(single_line(value), theme::primary_text()));
    let mut rows = crate::tui::wrap_line(&value, if room < 2 { 0 } else { room });
    for (index, row) in rows.iter_mut().enumerate() {
        let caption = if index == 0 { label } else { "" };
        row.spans.insert(
            0,
            Span::styled(pad_cell(caption, indent), theme::panel_caption()),
        );
    }
    if width != 0 && room < 2 {
        return crate::tui::wrap_line(&rows[0], width);
    }
    rows
}

pub(super) struct RowState {
    pub current: bool,
    pub saved: bool,
    pub focused: bool,
    pub pending: bool,
}

impl RowState {
    fn status(&self, room: usize) -> String {
        let dot = theme::single_cell(|g| &g.bullet);
        let current = tr(k::MODEL_NOW);
        let default = tr(k::MODEL_DEFAULT);
        let text = match (self.current, self.saved) {
            (true, true) => format!("{dot} {current}/{default}"),
            (true, false) => format!("{dot} {current}"),
            (false, true) => default.to_owned(),
            (false, false) => String::new(),
        };
        if self.current && display_width(&text) > room {
            if self.saved {
                let both = format!("{dot} {}/{default}", tr(k::MODEL_NOW_SHORT));
                if display_width(&both) <= room {
                    return both;
                }
            }
            if display_width(current) + 2 <= room {
                return format!("{dot} {current}");
            }
            return dot.to_owned();
        }
        text
    }

    fn badge(&self, text: String) -> Span<'static> {
        Span::styled(
            text,
            if self.current {
                theme::current_choice_name()
            } else {
                theme::panel_caption()
            },
        )
    }

    pub fn effort(&self, label: &str, description: Option<&str>, width: usize) -> Line<'static> {
        let label = single_line(label);
        let available = width.saturating_sub(MARKER_GUTTER);
        let status = self.status(available.saturating_sub(display_width(&label) + 1));
        let room =
            available.saturating_sub(display_width(&status) + usize::from(!status.is_empty()));
        let label_width = room.min(
            display_width(tr(k::MODEL_OMIT))
                .max(14)
                .max(display_width(&label).min(room / 2)),
        );
        let mut cells = vec![Span::styled(
            pad_cell(&shorten_middle(&label, label_width), label_width),
            theme::primary_text(),
        )];
        if let Some(desc) = description
            && room >= label_width + 6
        {
            cells.push(Span::styled(
                format!(
                    "  {}",
                    crate::selection::truncate(&single_line(desc), room - label_width - 2)
                ),
                theme::panel_caption(),
            ));
        }
        let used = cells.iter().map(Span::width).sum::<usize>();
        cells.push(self.badge(right_cell(&status, available.saturating_sub(used))));
        page_row(cells, width, self.focused, self.pending)
    }
}

/// Header and rows share the same display-column budget.
pub(super) struct Catalog {
    width: usize,
    name: usize,
    provider: usize,
    capability: usize,
    status: usize,
}

impl Catalog {
    pub fn new(width: Option<usize>, models: &[FlatModelEntry]) -> Self {
        let (name, provider) = if let Some(width) = width {
            (
                28.min(width.saturating_sub(42)),
                15.min(width.saturating_sub(44)),
            )
        } else {
            models.iter().fold((28, 15), |(n, p), m| {
                (
                    n.max(display_width(&m.name)),
                    p.max(display_width(&m.provider)),
                )
            })
        };
        let capability = 7;
        let used = MARKER_GUTTER + name + provider + capability + 6;
        let width = width.unwrap_or(used + 18);
        Self {
            width,
            name,
            provider,
            capability,
            status: width.saturating_sub(used),
        }
    }

    pub fn cards(&self) -> bool {
        self.width < 56
    }

    fn columns(&self, name: &str, provider: &str, cap: &str, status: &str) -> [String; 4] {
        [
            format!(
                "{}  ",
                pad_cell(&shorten_middle(name, self.name), self.name)
            ),
            format!(
                "{}  ",
                pad_cell(&shorten_middle(provider, self.provider), self.provider)
            ),
            format!("{}  ", pad_cell(cap, self.capability)),
            right_cell(status, self.status),
        ]
    }

    pub fn heading(&self) -> Line<'static> {
        let cells = self.columns(
            tr(k::MODEL_NAME),
            tr(k::MODEL_PROVIDER),
            tr(k::MODEL_CAPABILITY),
            tr(k::MODEL_DETAIL_STATUS),
        );
        Line::styled(format!("  {}", cells.concat()), theme::panel_caption())
    }

    pub fn append(
        &self,
        list: &mut Vec<(ModelHitRow, Line<'static>)>,
        index: usize,
        entry: &FlatModelEntry,
        effort: Option<&str>,
        state: RowState,
    ) {
        let hit = ModelHitRow::Row(index);
        let name = single_line(&entry.name);
        let provider = single_line(&entry.provider);
        let capability = entry.capability.label();
        let status = |room: usize| {
            let invalid = entry.issue.is_some() || entry.invalid_effort(effort);
            if invalid {
                format!("! {}", state.status(room.saturating_sub(2)))
            } else {
                state.status(room)
            }
        };
        let caption = theme::panel_caption();
        if !self.cards() {
            let [name, provider, cap, status] =
                self.columns(&name, &provider, capability, &status(self.status));
            let cells = vec![
                Span::styled(name, theme::primary_text()),
                Span::styled(provider, caption),
                Span::styled(cap, caption),
                state.badge(status),
            ];
            list.push((
                hit,
                page_row(cells, self.width, state.focused, state.pending),
            ));
            return;
        }
        let room = self.width.saturating_sub(MARKER_GUTTER);
        let pw = display_width(&provider)
            .min(12)
            .min(room.saturating_sub(2) / 2);
        let nw = room.saturating_sub(pw + 2);
        let cells = vec![
            Span::styled(
                pad_cell(&shorten_middle(&name, nw), nw),
                theme::primary_text(),
            ),
            Span::styled(format!("  {}", right_cell(&provider, pw)), caption),
        ];
        list.push((
            hit,
            page_row(cells, self.width, state.focused, state.pending),
        ));

        let status = status(room.saturating_sub(5));
        let left = room.saturating_sub(display_width(&status));
        let effort = match effort {
            Some(level) => single_line(level),
            None if state.current || state.saved => tr(k::MODEL_OMIT).to_owned(),
            None => entry
                .efforts
                .as_ref()
                .filter(|levels| !levels.is_empty())
                .map(|levels| {
                    levels
                        .iter()
                        .filter_map(|e| e.id.as_deref())
                        .collect::<Vec<_>>()
                        .join("/")
                })
                .unwrap_or_else(|| "—".to_owned()),
        };
        let info = format!(
            "{} {capability} · {} {effort}",
            tr(k::MODEL_CAPABILITY),
            tr(k::MODEL_EFFORT_LABEL)
        );
        let short = format!("{capability} · {effort}");
        let budget = left.saturating_sub(1);
        let info = if display_width(&info) <= budget {
            info
        } else if display_width(&short) <= budget {
            short
        } else {
            capability.to_owned()
        };
        list.push((
            hit,
            Line::from(vec![
                Span::styled(format!("  {}", pad_cell(&info, left)), caption),
                state.badge(status),
            ]),
        ));
    }
}
