//! Each replacement probe belongs to one image selection. Reopening the
//! same menu starts a new selection.
use super::*;

impl TimelineModel {
    fn selected_image_mut(&mut self, menu: &InputActions) -> Option<&mut ImageChip> {
        let index = menu.image?;
        if menu.target == Target::Composer {
            self.image_chips.get_mut(index)
        } else {
            let i = self.failed_position(&menu.target)?;
            let draft = &mut self.recovery.text_submit_restore[i].draft;
            draft.chips.get_mut(index).map(|(_, chip)| chip)
        }
    }

    pub(super) fn preview_input_image(&mut self, menu: &mut InputActions) {
        if let Some(chip) = self.selected_image_mut(menu) {
            if crate::terminal_env::is_ssh_session() || PreviewFile::show(chip).is_err() {
                menu.notice = Some(tr(k::INPUT_PREVIEW_FAILED).to_owned());
            }
        }
    }

    pub(super) fn remove_input_image(&mut self, editor: &mut TextArea, menu: &InputActions) {
        let Some(index) = menu.image else { return };
        let Some(chip) = self.selected_image_mut(menu) else {
            return;
        };
        if menu.target == Target::Composer {
            let Some(e) = editor.elements().iter().find(|e| e.id == chip.element_id) else {
                return;
            };
            editor.replace_range(e.range.clone(), "");
            editor.clear_history();
            self.sync_image_chips(editor);
            self.sync_composer_after_edit(editor);
        } else if let Some(i) = self.failed_position(&menu.target) {
            let row = &mut self.recovery.text_submit_restore[i];
            let mut edit = RowEditor::new(row.draft.clone());
            let range = edit.draft.chips[index].0.clone();
            edit.area.replace_range(range, "");
            edit.draft.update(&edit.area);
            row.draft = edit.draft;
            if row.draft.chips.is_empty() {
                row.attachments = !crate::tui::composer_references::submitted_references(
                    &row.draft.text,
                    &row.draft.references,
                )
                .1
                .is_empty();
                if row.draft.text.trim().is_empty() && !row.phase.unknown() {
                    self.take_input_row(i);
                } else if matches!(row.phase, Delivery::Rejected { .. }) {
                    row.phase = Delivery::Rejected {
                        can_send_text: false,
                    };
                }
            }
        }
    }

    pub(crate) fn replace_input_probe(&mut self, request: &Arc<()>, outcome: PasteProbeOutcome) {
        use crate::tui::paste_path::{PastePathEntry, parse_path_paste};
        let Some(mut menu) = self.recovery.actions.take() else {
            return;
        };
        if menu
            .replace
            .as_ref()
            .is_some_and(|token| Arc::ptr_eq(token, request))
        {
            let selected = match outcome {
                PasteProbeOutcome::Image(image) => Some((image.media_type, image.data)),
                PasteProbeOutcome::Text(text) if !crate::terminal_env::is_ssh_session() => {
                    let mut entries =
                        parse_path_paste(&text, self.image_limits.max_bytes, 1).unwrap_or_default();
                    match (entries.len(), entries.pop()) {
                        (1, Some(PastePathEntry::Image(image))) => {
                            Some((image.media_type.into(), image.bytes))
                        }
                        _ => None,
                    }
                }
                _ => None,
            };
            if let Some((media_type, bytes)) = selected {
                let count = menu.chips(self).len().saturating_sub(1);
                if let Err(error) =
                    paste::preflight_image_at_count(self, &media_type, &bytes, count)
                {
                    menu.notice = Some(error.notice());
                } else if let Some(chip) = self.selected_image_mut(&menu) {
                    use base64::Engine as _;
                    chip.media_type = media_type;
                    chip.data_b64 = base64::engine::general_purpose::STANDARD
                        .encode(bytes)
                        .into();
                    chip.name = None;
                    chip.preview = None;
                    menu.replace = None;
                    menu.notice = Some(tr(k::INPUT_REPLACED).into());
                    if menu.target == Target::Composer {
                        self.note_composer_edit();
                    }
                }
            } else {
                menu.notice = Some(tr(k::INPUT_REPLACE_FAILED).into());
            }
            self.dirty = true;
        }
        self.recovery.actions = Some(menu);
    }
}
