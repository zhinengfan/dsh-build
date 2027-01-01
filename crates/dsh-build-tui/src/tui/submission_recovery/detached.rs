//! A stopped writer has no retry destination. Preserve the local originals
//! in Ctrl+L, outside the ID-based draft swap used by ordinary switches.
use super::*;

impl DraftRestore {
    fn into_local_copy(self) -> DraftStash {
        let mut draft = DraftStash {
            text: self.text,
            ..Default::default()
        };
        for chip in self.chips {
            let (start, end) = payload::nth_placeholder_range(
                &draft.text,
                chip.display_number,
                chip.token_ordinal.unwrap_or(0),
            )
            .unwrap_or_else(|| {
                // A legacy restore may provide a chip without its placeholder.
                let start = draft.text.len();
                draft
                    .text
                    .push_str(&format!("[Image #{}]", chip.display_number));
                (start, draft.text.len())
            });
            draft.chips.push((start..end, chip));
        }
        if !self.diagnostics.is_empty() {
            draft.text.push_str(&self.diagnostics.join("；"));
        }
        draft.cursor = draft.text.len();
        draft
    }
}

impl TimelineModel {
    pub(crate) fn released_notice(&self) -> Option<&str> {
        self.recovery.released.as_deref()
    }

    pub(crate) fn resume_writing(&mut self) {
        self.recovery.released = None;
    }

    pub(in crate::tui) fn local_draft(&self, owner: &str, draft: DraftStash) -> PendingDraft {
        let mut row = self.pending_draft(crate::dto::next_submission_id("local"), draft);
        row.session_id = Some(owner.to_owned());
        row
    }

    pub(in crate::tui) fn keep_local_copy(&mut self, mut row: PendingDraft) {
        if row.draft.text.is_empty() && row.draft.chips.is_empty() && !row.phase.unknown() {
            return;
        }
        row.instance = None;
        row.phase = Delivery::Detached {
            unknown: row.phase.unknown(),
        };
        row.submitted_at = self.recovery.draft_edit_revision;
        self.recovery.text_submit_restore.push(row);
        self.dirty = true;
    }

    pub(in crate::tui) fn take_local_copies(
        &mut self,
        owner: &str,
        instance: Option<&str>,
        editor: Option<&TextArea>,
    ) -> Vec<PendingDraft> {
        let mut copies = Vec::new();
        let mut texts = self.take_review_text(owner, instance);
        if let Some(editor) = editor {
            copies.extend(
                self.recovery
                    .actions
                    .take()
                    .and_then(actions::InputActions::edited_copy),
            );
            copies.push(self.capture_editor_draft(editor));
            copies.extend(self.queue_edit_restore.take());
            for question in &self.questions {
                if question.sent {
                    continue;
                }
                for answer in question.answers() {
                    texts.extend(answer.custom);
                    texts.extend(answer.selected);
                }
            }
        }
        let belongs = |session: Option<&str>, entry: Option<&str>| {
            (session == Some(owner) || (session.is_none() && editor.is_some()))
                && (entry.is_none() || entry == instance)
        };
        let recovery = &mut self.recovery;
        if let Some(draft) = recovery.session_drafts.remove(owner)
            && !copies.contains(&draft)
        {
            copies.push(draft);
        }
        for (_, (_, draft)) in recovery
            .stashed_drafts
            .extract_if(|id, _| belongs(id.as_deref(), None))
        {
            copies.push(draft);
        }
        let mut originals = Vec::new();
        for rows in [
            &mut recovery.pending_text_submits,
            &mut recovery.pending_image_submits,
            &mut recovery.text_submit_restore,
        ] {
            for mut row in rows.extract_if(.., |p| {
                !p.phase.detached() && belongs(p.session_id.as_deref(), p.instance.as_deref())
            }) {
                row.session_id = Some(owner.to_owned());
                originals.push(row);
            }
        }
        for row in recovery.pending_shell_submits.extract_if(.., |p| {
            belongs(p.session_id.as_deref(), p.instance.as_deref())
        }) {
            copies.push(row.draft);
        }
        for restore in recovery.draft_restore.extract_if(.., |p| {
            belongs(p.session_id.as_deref(), p.instance.as_deref())
        }) {
            copies.push(restore.into_local_copy());
        }
        copies.extend(texts.into_iter().map(|text| DraftStash {
            text,
            ..Default::default()
        }));
        copies
            .into_iter()
            .map(|draft| self.local_draft(owner, draft))
            .chain(originals)
            .collect()
    }

    pub(crate) fn release_window(
        &mut self,
        event: &PresentationEvent,
        editor: &mut TextArea,
        team: &mut team::TeamWorkspace,
    ) {
        let data = &event.payload;
        let Some(id) = data["sessionId"].as_str() else {
            return;
        };
        if let (Some(parent), Some(opening)) = (data["parent"].as_str(), data["opening"].as_str()) {
            for draft in self.side_chat.take_local_copies(parent, Some(opening)) {
                self.keep_local_copy(draft);
            }
            return;
        }
        let Some(instance) = data["instance"].as_str() else {
            return;
        };
        let current = self.session_id() == Some(id);
        if current
            && (self.instance.as_deref() != Some(instance)
                || data["generation"]
                    .as_u64()
                    .is_some_and(|gen_id| self.generation != Some(gen_id)))
        {
            return;
        }
        if current {
            self.resume_wait = Default::default();
            self.clear_input_lock();
        }
        if current && self.released_notice().is_some() {
            if let Some(notice) = data["notice"].as_str() {
                self.recovery.released = Some(notice.to_owned());
                self.set_transient_notice(notice.to_owned());
            }
            return;
        }
        for draft in team.retire(|entry| entry == Some(instance)) {
            self.keep_local_copy(draft);
        }
        for draft in self.side_chat.take_local_copies(id, None) {
            self.keep_local_copy(draft);
        }
        for draft in self.take_local_copies(id, Some(instance), current.then_some(editor)) {
            self.keep_local_copy(draft);
        }
        if current {
            // The host can release this writer before its deletion settles.
            // Keep only the receipt reader, never an actionable confirmation.
            let receipt = self
                .sheet
                .delete
                .take()
                .filter(|prompt| prompt.can_refresh());
            let previous = std::mem::take(&mut self.sheet.runtime);
            self.reset_session_projection();
            if receipt.is_some() {
                self.sheet.delete = receipt;
                self.sheet.runtime.inherit_key_guard(&previous);
            }
            self.image_chips.clear();
            editor.set_text("");
            editor.clear_history();
            let message = data["notice"]
                .as_str()
                .unwrap_or_else(|| tr(k::INPUT_RELEASED));
            self.recovery.released = Some(message.to_owned());
            self.set_transient_notice(message.to_owned());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn stopped(instance: &str) -> PresentationEvent {
        PresentationEvent::new(
            u32::MAX,
            kind::SESSION_RELEASED,
            json!({
                "sessionId":"root","instance":instance,"notice":"Stopped"
            }),
        )
        .with_control(true)
    }

    fn key(model: &mut TimelineModel, editor: &mut TextArea, shared: &SharedState, ch: char) {
        let modifiers = if ch == 'l' {
            KeyModifiers::CONTROL
        } else {
            KeyModifiers::NONE
        };
        assert!(model.handle_input_actions(
            &KeyEvent::new(KeyCode::Char(ch), modifiers),
            shared,
            editor
        ));
    }

    #[test]
    fn release_preserves_queued_recovery_images_legacy_chips_and_diagnostics() {
        let mut model = TimelineModel::new();
        model.session_id = Some("root".into());
        model.instance = Some("entry".into());
        let mut editor = TextArea::new();
        editor.set_text("busy");
        for payload in [
            json!({"sessionId":"root", "recovery":true, "imageCount":1,
                "text":"字面 [Image #1] 附件 [Image #1]",
                "chips":[{"displayNumber":1,"mediaType":"image/png","dataB64":"AQ==","tokenOrdinal":1}]}),
            json!({"sessionId":"root","text":"旧 [Image #2]",
                "chips":[{"displayNumber":2,"mediaType":"image/png","dataB64":"Ag=="}]}),
            json!({"sessionId":"root","text":"旧附件 ",
                "chips":[{"displayNumber":3,"mediaType":"image/png","dataB64":"Aw=="}]}),
            json!({"sessionId":"root","text":"","recovery":true,"imageCount":0,
                "diagnostics":["read failed","missing attachment"]}),
            json!({"sessionId":"other","text":"not ours"}),
        ] {
            model.apply_draft_restore_control(&PresentationEvent::new(
                u32::MAX,
                "draft_restore",
                payload,
            ));
        }
        model.release_window(
            &stopped("entry"),
            &mut editor,
            &mut team::TeamWorkspace::default(),
        );
        let rows = &model.recovery.text_submit_restore;
        assert_eq!(rows.len(), 5);
        assert_eq!(rows[0].draft.text, "busy");
        for (row, prefix, data) in [
            (&rows[1], "字面 [Image #1] 附件 ", "AQ=="),
            (&rows[2], "旧 ", "Ag=="),
            (&rows[3], "旧附件 ", "Aw=="),
        ] {
            assert!(row.phase.detached());
            assert!(row.attachments);
            let draft = &row.draft;
            assert_eq!(draft.chips.len(), 1);
            assert_eq!(draft.chips[0].0, prefix.len()..draft.text.len());
            assert_eq!(draft.chips[0].1.data_b64.as_ref(), data);
        }
        assert_eq!(rows[3].draft.text, "旧附件 [Image #3]");
        assert_eq!(rows[4].draft.text, "read failed；missing attachment");
        assert_eq!(model.recovery.draft_restore.len(), 1);
        assert_eq!(model.recovery.draft_restore[0].text, "not ours");
    }

    #[test]
    fn detached_unknown_keeps_the_original_receipt_and_images_without_retry_rights() {
        let mut model = TimelineModel::new();
        let mut editor = TextArea::new();
        let shared = SharedState::new();
        model.session_id = Some("root".into());
        model.instance = Some("entry".into());
        let mut draft = TextArea::new();
        paste::insert_image_chip_preflighted(
            &mut draft,
            &mut model,
            "image/gif",
            b"GIF89a\x01\0\x01\0",
        );
        model.keep_unknown_member(
            "member".into(),
            "submit-original".into(),
            3,
            model.capture_editor_draft(&draft),
            &json!({"messageId":"message-original","reason":"waiting for confirmation"}),
        );
        model.release_window(
            &stopped("entry"),
            &mut editor,
            &mut team::TeamWorkspace::default(),
        );
        model.bind_side_submissions("root", "reopened");
        model.check_submission_status(&json!({
            "submissionId":"submit-original", "instance":"entry","attempt":3,
            "recipient":"member","messageId":"message-original","acceptance":"accepted"
        }));
        let row = &model.recovery.text_submit_restore[0];
        assert_eq!(row.phase, Delivery::Detached { unknown: true });
        assert!(row.instance.is_none());
        for c in ['l', 'r', 'e', 't', 'm', 'v'] {
            key(&mut model, &mut editor, &shared, c);
        }
        let actions = shared.sink.lock().unwrap().drain();
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].r#type, "copy");
        assert_eq!(
            actions[0].text.as_deref(),
            Some(
                "submissionId=submit-original\nattempt=3\nmessageId=message-original\nrecipient=member\nreason=waiting for confirmation"
            )
        );
        for c in ['l', 'i'] {
            key(&mut model, &mut editor, &shared, c);
        }
        let buttons = model.input_action_lines(140, 4)[3].to_string();
        assert!(buttons.contains(tr(k::INPUT_PREVIEW)) && buttons.contains(tr(k::INPUT_REMOVE)));
        key(&mut model, &mut editor, &shared, 'd');
        for code in [KeyCode::Right, KeyCode::Enter] {
            model.handle_input_actions(
                &KeyEvent::new(code, KeyModifiers::NONE),
                &shared,
                &mut editor,
            );
        }
        let row = &model.recovery.text_submit_restore[0];
        assert!(row.draft.chips.is_empty());
        assert_eq!(row.phase, Delivery::Detached { unknown: true });
        for c in ['l', 'r', 'e', 't'] {
            key(&mut model, &mut editor, &shared, c);
        }
        assert!(editor.text().is_empty());
        assert!(shared.sink.lock().unwrap().drain().is_empty());
    }

    #[test]
    fn release_keeps_unbound_inputs_and_originals_copy_only_across_same_id_reopen() {
        let mut model = TimelineModel::new();
        let mut team = team::TeamWorkspace::default();
        let mut editor = TextArea::new();
        let shared = SharedState::new();
        model.note_text_submit("unbound".into(), "first".into());
        model.session_id = Some("root".into());
        model.instance = Some("entry".into());
        editor.set_text("unsent");
        let mut quit = TuiAction::quit();
        model.attach_leave_drafts(&editor, &team, &mut quit, None);
        let values = json!(quit.values);
        assert_eq!(values["formSessions"], json!(["root"]));
        assert!(!values.to_string().contains("first"));
        model.release_window(&stopped("old"), &mut editor, &mut team);
        assert_eq!(editor.text(), "unsent");
        assert!(model.released_notice().is_none());
        model.release_window(&stopped("entry"), &mut editor, &mut team);
        model.release_window(&stopped("entry"), &mut editor, &mut team);
        assert_eq!(model.released_notice(), Some("Stopped"));
        assert!(editor.text().is_empty());
        assert!(model.recovery.pending_text_submits.is_empty());
        let rows = &model.recovery.text_submit_restore;
        assert_eq!(
            rows.iter()
                .map(|p| p.draft.text.as_str())
                .collect::<Vec<_>>(),
            ["unsent", "first"]
        );
        assert!(rows.iter().all(|p| p.phase.detached()));
        editor.set_text("cannot send");
        assert!(crate::tui::input::composer_submit_action(&mut editor, &mut model).is_none());
        editor.set_text("");
        key(&mut model, &mut editor, &shared, 'l');
        key(&mut model, &mut editor, &shared, 'r');
        assert!(shared.sink.lock().unwrap().drain().is_empty());
        key(&mut model, &mut editor, &shared, 'c');
        let copied = shared.sink.lock().unwrap().drain();
        assert_eq!(copied.len(), 1);
        assert_eq!(copied[0].r#type, "copy");
        assert_eq!(copied[0].text.as_deref(), Some("first"));
        model.apply(
            &PresentationEvent::new(
                u32::MAX,
                kind::SESSION_RESET,
                json!({
                    "sessionId":"root","instance":"fresh","generation":2,"sessionSwitch":true
                }),
            )
            .with_control(true),
        );
        assert!(model.released_notice().is_none());
        crate::tui::runtime::reconcile_editor(&mut model, &mut editor);
        assert!(editor.text().is_empty());
        assert_eq!(model.recovery.text_submit_restore.len(), 2);
    }

    #[test]
    fn stop_during_a_row_edit_preserves_both_the_edit_and_original() {
        let mut model = TimelineModel::new();
        let mut team = team::TeamWorkspace::default();
        let mut editor = TextArea::new();
        let shared = SharedState::new();
        model.session_id = Some("root".into());
        model.instance = Some("entry".into());
        model.note_text_submit("refusal".into(), "original".into());
        model.resolve_text_submission(&json!({
            "submissionId":"refusal","attempt":1,"instance":"entry","acceptance":"not-accepted",
        }));
        editor.set_text("another draft");
        for ch in ['l', 'e', 'x'] {
            key(&mut model, &mut editor, &shared, ch);
        }
        model.release_window(&stopped("entry"), &mut editor, &mut team);
        let rows = &model.recovery.text_submit_restore;
        assert!(rows.iter().all(|p| p.phase.detached()));
        for text in ["another draft", "original", "originalx"] {
            assert!(rows.iter().any(|p| p.draft.text == text), "lost {text}");
        }
        assert!(shared.sink.lock().unwrap().drain().is_empty());
    }
}
