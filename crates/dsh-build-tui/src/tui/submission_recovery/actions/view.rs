use super::*;
use crate::theme;

impl PendingDraft {
    fn label(&self) -> &'static str {
        tr(match self.phase {
            Delivery::Preparing => k::INPUT_PREPARING,
            Delivery::Rejected { .. } | Delivery::Shell => k::INPUT_NOT_ACCEPTED,
            Delivery::Unknown => k::INPUT_UNKNOWN,
            Delivery::Detached { unknown: true } => k::INPUT_DETACHED_UNKNOWN,
            Delivery::Detached { unknown: false } => k::INPUT_RELEASED,
            Delivery::QueueEdit { write: Some(_), .. } => k::INPUT_QUEUE_SAVING,
            Delivery::QueueEdit { write: None, .. } => k::INPUT_QUEUE_EDIT,
            Delivery::ImagesOnly => k::INPUT_ONLY_IMAGES,
        })
    }
}

fn selected(label: String) -> Vec<Span<'static>> {
    let style = if theme::color_support() == theme::ColorSupport::Mono {
        Style::default().add_modifier(Modifier::BOLD)
    } else {
        theme::selected_button_style()
    };
    vec![
        Span::styled("▎", theme::focus()),
        Span::styled(label, style),
    ]
}

fn button_line(choices: &[Choice], focus: usize, width: usize) -> Line<'static> {
    let mut buttons = Line::default();
    let mut first = 0;
    for (i, &choice) in choices.iter().enumerate() {
        let label = match choice.shortcut() {
            Some(c) => format!(" {c} {} ", choice.label()),
            None => format!(" {} ", choice.label()),
        };
        if i == focus {
            buttons.spans.extend(selected(label));
        } else {
            buttons
                .spans
                .push(Span::styled(format!(" {label}"), theme::muted()));
        }
        if i <= focus {
            while first < focus && buttons.width() > width {
                buttons.spans.remove(0);
                first += 1;
            }
        }
    }
    buttons
}

fn image_description(chip: &ImageChip) -> String {
    use base64::Engine as _;
    let raw = chip.data_b64.as_bytes();
    let prefix = &raw[..raw.len().min(4096)];
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(prefix) else {
        return format!(
            "[Image #{}] {}",
            chip.display_number,
            tr(k::INPUT_NEEDS_IMAGE)
        );
    };
    let dimensions = crate::clipboard::probe_image_dimensions(&bytes)
        .map(|(w, h)| format!(" {w}×{h}"))
        .unwrap_or_default();
    let padding = raw
        .iter()
        .rev()
        .take(2)
        .take_while(|byte| **byte == b'=')
        .count();
    let bytes = (raw.len() / 4 * 3).saturating_sub(padding);
    format!(
        "[Image #{}] {}{dimensions} · {bytes} B",
        chip.display_number, chip.media_type
    )
}

// Long pastes stay in the editor. Rendering an excerpt should not copy a
// whole log (or search its entire left half) on every frame.
fn one_line(text: &str, width: usize) -> String {
    text.chars()
        .take(width.saturating_add(1))
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

fn edit_line(editor: &TextArea, width: usize) -> Line<'static> {
    use unicode_segmentation::UnicodeSegmentation;
    let (left, right) = editor.text().split_at(editor.cursor());
    let mut remaining = width.saturating_sub(5);
    let mut start = left.len();
    for (pos, cluster) in left.grapheme_indices(true).rev() {
        let Some(rest) = remaining.checked_sub(cluster.width().max(1)) else {
            break;
        };
        remaining = rest;
        start = pos;
    }
    let marker = if start > 0 { "▎ …" } else { "▎ " };
    Line::from(vec![
        Span::styled(marker, theme::focus()),
        Span::raw(one_line(&left[start..], width)),
        Span::styled("│", theme::focus()),
        Span::raw(one_line(right, width)),
    ])
}

fn image_numbers<'a>(chips: impl Iterator<Item = &'a ImageChip>) -> String {
    let mut names = chips
        .take(4)
        .map(|chip| format!("#{}", chip.display_number))
        .collect::<Vec<_>>();
    if names.len() == 4 {
        names[3] = "…".into();
    }
    names.join(" ")
}

impl TimelineModel {
    pub(crate) fn input_action_hint(&self) -> Option<Line<'static>> {
        if self.queue_editing.is_some()
            || self.queue_has_keyboard()
            || !composer_owns_text_input(self)
        {
            return None;
        }
        if let Some(menu) = &self.recovery.actions {
            return Some(Line::styled(
                if menu.editor.is_some() {
                    tr(k::INPUT_EDIT_KEYS)
                } else if menu.replace.is_some() {
                    tr(k::INPUT_REPLACE_HINT)
                } else {
                    tr(k::INPUT_ACTION_KEYS)
                },
                theme::muted(),
            ));
        }
        let p = self.operations().max_by_key(|p| p.submitted_at);
        if p.is_none() && self.image_chips.is_empty() && !self.has_draft_stash() {
            return None;
        }
        let width = self
            .terminal_area
            .map_or(120, |area| usize::from(area.width));
        let mut line = Line::from(Span::styled("Ctrl+L  ", theme::focus()));
        if self.paste_notice_text() == Some(tr(k::PASTE_IMAGE_GATE)) && !self.image_chips.is_empty()
        {
            line.spans.push(Span::raw(format!(
                "{}  {}",
                image_numbers(self.image_chips.iter()),
                tr(k::PASTE_IMAGE_GATE)
            )));
            return Some(line);
        }
        if let Some(p) = p {
            if !p.draft.chips.is_empty() {
                let affected = image_numbers(p.draft.chips.iter().map(|(_, chip)| chip));
                line.spans.push(Span::raw(format!("{affected}  ")));
            }
            line.spans
                .push(Span::styled(p.label(), theme::secondary_text()));
            if !p.reason.is_empty() {
                line.spans
                    .push(Span::raw(format!(" · {}", one_line(&p.reason, width))));
            }
        } else {
            line.spans
                .push(Span::styled(tr(k::INPUT_ENTRY), theme::muted()));
        }
        Some(line)
    }

    pub(crate) fn input_action_lines(&self, width: usize, cap: usize) -> Vec<Line<'static>> {
        let Some(menu) = self.recovery.actions.as_ref() else {
            return vec![];
        };
        let targets = self.input_targets();
        let Some(index) = targets.iter().position(|target| *target == menu.target) else {
            return vec![Line::from(tr(k::INPUT_CHANGED))];
        };
        let p = self.operation(&menu.target);
        let label = if p.is_none() && !self.has_draft_stash() && self.image_chips.is_empty() {
            tr(k::INPUT_QUEUE)
        } else {
            p.map_or(tr(k::INPUT_COMPOSER), PendingDraft::label)
        };
        let mut title = format!("{}/{}  {label}", index + 1, targets.len());
        let mut detail = String::new();
        let mut notice = String::new();
        if let Some(p) = p {
            if !p.draft.chips.is_empty() {
                title.push_str("  ");
                title.push_str(&image_numbers(p.draft.chips.iter().map(|(_, chip)| chip)));
            }
            if let Some(to) = p.recipient.as_deref().or(p.session_id.as_deref()) {
                title.push_str(&format!(" → {}", one_line(to, width)));
            }
            detail = one_line(&p.draft.text, width);
            notice = if p.phase.unknown() {
                let record = format!(
                    "{} · {}",
                    p.message_id.as_ref().unwrap_or(&p.submission_id),
                    p.attempt
                );
                let label = tr(k::INPUT_ID);
                if record.width() + label.width() + 2 <= width {
                    format!("{label}  {record}")
                } else {
                    record
                }
            } else {
                one_line(&p.reason, width)
            };
        }
        if let Some(i) = menu.image {
            let images = menu.chips(self);
            if let Some(chip) = images.get(i) {
                title = format!(
                    "{} {}/{}  {}",
                    tr(k::INPUT_IMAGES),
                    i + 1,
                    images.len(),
                    image_description(chip)
                );
                detail = chip
                    .name
                    .as_deref()
                    .map(|name| one_line(name, width))
                    .unwrap_or_default();
            }
        } else if p.is_none() {
            if let Some((_, stash)) = self.recovery.stashed_drafts.get(&self.session_id) {
                detail = format!("{}  {}", tr(k::INPUT_SWAP), one_line(&stash.text, width));
            }
        }
        if let Some(message) = &menu.notice {
            notice = message.clone();
        }
        if let Some(choice) = menu.confirm {
            notice = tr(if choice == Choice::Remove {
                k::INPUT_CONFIRM_REMOVE
            } else if p.is_some_and(|p| p.phase.unknown()) {
                k::INPUT_UNKNOWN_CONFIRM
            } else {
                k::INPUT_CONFIRM_DISCARD
            })
            .into();
        }
        let focused = if let Some(edit) = &menu.editor {
            edit_line(&edit.area, width)
        } else {
            button_line(&menu.choices(self), menu.column, width)
        };
        if cap == 1 && menu.confirm.is_some() {
            let focus = menu.choices(self)[menu.column].label();
            let mut line = Line::from(selected(format!(" {focus} ")));
            line.spans.push(Span::raw(notice));
            return vec![line];
        }
        let mut lines = vec![
            Line::styled(title, theme::secondary_text()),
            Line::from(detail),
            Line::styled(notice, theme::muted()),
            focused,
        ];
        if cap < 4 {
            lines.remove(1);
            if cap < 3 {
                lines.remove(if menu.confirm.is_some() { 0 } else { 1 });
            }
            if cap < 2 {
                lines.remove(0);
            }
        }
        lines.truncate(cap);
        lines
    }
}
