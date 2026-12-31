use std::ops::Range;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use super::*;
use crate::bridge::DisplayWindow;
use crate::dto::{SelectedFile, SelectionReceipt, SideWindow};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DraftKey {
    pub instance: u64,
    pub window: DisplayWindow,
}

pub(super) fn next_instance() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum InsertError {
    Unavailable,
    Changed,
    Rejected,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct DraftPoint {
    key: DraftKey,
    revision: u64,
    movement: u64,
    cursor: usize,
    selection: Option<Range<usize>>,
}

pub(crate) struct QuoteTicket {
    point: DraftPoint,
    request_id: String,
    view: String,
    chat: DisplayWindow,
    child: Option<String>,
    seq: u32,
    text: Arc<str>,
}

impl DraftPoint {
    pub(crate) fn insert_quote(
        self,
        model: &mut TimelineModel,
        editor: &mut TextArea,
        text: Arc<str>,
    ) -> Result<(), InsertError> {
        if text.is_empty() {
            return Err(InsertError::Rejected);
        }
        if model.draft_point(editor)? != self {
            return Err(InsertError::Changed);
        }
        let cursor = self.selection.map_or(self.cursor, |range| {
            if self.cursor == range.start {
                range.start
            } else {
                range.end
            }
        });
        editor.clear_selection();
        editor.set_cursor(cursor);
        let cursor = editor.cursor();
        editor.begin_undo_group();
        let label = format!(
            "{} {}",
            tr(k::QUOTE_LABEL),
            text.trim_start().lines().next().unwrap_or("")
        );
        model.insert_reference_chip(editor, cursor..cursor, label, ReferenceValue::Quote(text));
        editor.end_undo_group();
        model
            .presentation_mut()
            .set_focus(FullscreenFocus::Composer);
        model.dirty = true;
        Ok(())
    }

    pub(crate) fn quote(
        self,
        chat: DisplayWindow,
        side: Option<SideWindow>,
        view: String,
        seq: u32,
        bytes: Range<usize>,
        text: Arc<str>,
    ) -> Result<(QuoteTicket, TuiAction), InsertError> {
        if view.is_empty()
            || text.is_empty()
            || bytes.len() != text.len()
            || self.key.window.generation != chat.generation
            || side
                .as_ref()
                .is_some_and(|s| s.child.as_ref() != Some(&chat.session_id))
        {
            return Err(InsertError::Rejected);
        }
        let child = (chat != self.key.window).then(|| self.key.window.session_id.clone());
        let request_id = format!("q{}", next_instance());
        let action = TuiAction {
            r#type: "message-quote".into(),
            session_id: Some(chat.session_id.clone()),
            generation: Some(chat.generation),
            child_session_id: child.clone(),
            side_window: side,
            request_id: Some(request_id.clone()),
            view: Some(view.clone()),
            from_seq: Some(seq),
            values: Some(HashMap::from([
                ("startByte".into(), bytes.start.into()),
                ("endByte".into(), bytes.end.into()),
            ])),
            ..TuiAction::submit(text.as_ref())
        };
        Ok((
            QuoteTicket {
                point: self,
                request_id,
                view,
                chat,
                child,
                seq,
                text,
            },
            action,
        ))
    }
}

impl QuoteTicket {
    pub(crate) fn matches(&self, receipt: &SelectionReceipt<'_>) -> bool {
        matches!(receipt, SelectionReceipt::Quote{request_id,view,..} if *request_id==self.request_id && *view==self.view)
    }

    pub(crate) fn finish(
        self,
        model: &mut TimelineModel,
        editor: &mut TextArea,
        current_view: &str,
        receipt: &SelectionReceipt<'_>,
    ) -> Result<(), InsertError> {
        if current_view != self.view || !self.matches(receipt) {
            return Err(InsertError::Changed);
        }
        let SelectionReceipt::Quote {
            session_id,
            generation,
            child_session_id,
            from_seq,
            result: Ok(text),
            ..
        } = receipt
        else {
            return Err(InsertError::Rejected);
        };
        if *session_id != self.chat.session_id
            || *generation != self.chat.generation
            || *child_session_id != self.child.as_deref()
            || *from_seq != self.seq
            || *text != self.text.as_ref()
        {
            return Err(InsertError::Rejected);
        }
        self.point.insert_quote(model, editor, self.text)
    }
}

impl TimelineModel {
    pub(crate) fn draft_key(&self) -> Option<DraftKey> {
        Some(DraftKey {
            instance: self.draft_instance,
            window: DisplayWindow {
                session_id: self.session_id.clone().filter(|id| !id.is_empty())?,
                generation: self.generation?.try_into().ok()?,
            },
        })
    }

    pub(crate) fn draft_point(&self, editor: &TextArea) -> Result<DraftPoint, InsertError> {
        if !self.quote_writable()
            || editor.elements().iter().any(|element| {
                element.kind == KIND_IMAGE
                    && !self
                        .image_chips
                        .iter()
                        .any(|chip| chip.element_id == element.id)
            })
            || !self.references_ready(editor)
        {
            return Err(InsertError::Unavailable);
        }
        Ok(DraftPoint {
            key: self.draft_key().ok_or(InsertError::Unavailable)?,
            revision: self
                .recovery
                .edit_revision()
                .ok_or(InsertError::Unavailable)?,
            movement: self.caret_revision,
            cursor: editor.cursor(),
            selection: editor.selection_range(),
        })
    }
}

pub(crate) const KIND_REFERENCE: ElementKind = ElementKind(4);

#[derive(Debug, Clone, PartialEq, Eq)]
enum ReferenceValue {
    File(String),
    Path(String),
    Quote(Arc<str>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ComposerReference {
    id: ElementId,
    order: u32,
    label: String,
    value: ReferenceValue,
}

pub(crate) type SavedReferences = Vec<(Range<usize>, ComposerReference)>;

pub(crate) fn next_reference_order() -> u32 {
    static SEQUENCE: AtomicU32 = AtomicU32::new(0);
    SEQUENCE.fetch_add(1, Ordering::Relaxed)
}

fn chip_label(label: &str, value: &ReferenceValue) -> Line<'static> {
    let label = crate::selection::truncate(label, 28);
    let palette = crate::theme::palette();
    let (text, color) = match value {
        ReferenceValue::File(_) => (format!("[📎 {label}]"), palette.accent_info),
        ReferenceValue::Path(_) => (format!("@{label}"), palette.text_secondary),
        ReferenceValue::Quote(_) => (format!("[{label}]"), palette.accent_info),
    };
    Line::from(Span::styled(text, Style::default().fg(color)))
}

impl TimelineModel {
    pub(crate) fn focused_quote(&self) -> Option<&str> {
        if !self.quote_writable() {
            return None;
        }
        self.presentation().quote_target()
    }

    fn quote_writable(&self) -> bool {
        self.session_id().is_some_and(|id| !id.is_empty())
            && self.generation.is_some()
            && !self.input_lock_alive()
            && !self.resume_wait.active()
            && self.preview_window.is_none()
            && self.pending_input_ownership.is_none()
            && self.pending_draft_prefill.is_none()
            && self.queue_editing.is_none()
            && self.pending_queue_edit_load.is_empty()
    }

    pub(crate) fn reader_lines(&mut self, width: usize, height: usize) -> Vec<Line<'static>> {
        use crate::fullscreen::ReaderPanel;
        let can_insert = self.quote_writable();
        let panel = if self.blocking_parked() {
            ReaderPanel::ParkedCard
        } else {
            ReaderPanel::Fit
        };
        self.presentation_mut()
            .viewer_lines_for_input(width, height, can_insert, panel)
    }

    pub(crate) fn quote_focused(&mut self, editor: &mut TextArea) {
        let Some(text) = self.focused_quote() else {
            self.set_transient_notice(if self.quote_writable() {
                "当前没有可引用的正文"
            } else {
                "当前草稿不可写，无法引用"
            });
            return;
        };
        let body = Arc::from(text);
        if self
            .draft_point(editor)
            .and_then(|point| point.insert_quote(self, editor, body))
            .is_err()
        {
            self.set_transient_notice("当前草稿不可写，无法引用");
        } else {
            self.presentation_mut().close_viewer();
        }
    }

    pub(crate) fn insert_reference(
        &mut self,
        textarea: &mut TextArea,
        range: Range<usize>,
        label: String,
        text: String,
        attach: bool,
    ) {
        let value = if attach {
            ReferenceValue::File(text)
        } else {
            ReferenceValue::Path(text)
        };
        self.insert_reference_chip(textarea, range, label, value);
    }

    fn insert_reference_chip(
        &mut self,
        textarea: &mut TextArea,
        range: Range<usize>,
        label: String,
        value: ReferenceValue,
    ) {
        let order = next_reference_order();
        let placeholder = format!("[@{order}]");
        let id = textarea.replace_range_with_element(
            range,
            &placeholder,
            KIND_REFERENCE,
            Some(chip_label(&label, &value)),
        );
        if !matches!(value, ReferenceValue::Quote(_)) {
            textarea.insert_str(" ");
        }
        self.reference_chips.push(ComposerReference {
            id,
            order,
            label,
            value,
        });
        self.note_composer_edit();
        self.sync_composer_after_edit(textarea);
    }

    pub(crate) fn capture_references(&self, textarea: &TextArea) -> SavedReferences {
        textarea
            .elements()
            .iter()
            .filter_map(|element| {
                let chip = self
                    .reference_chips
                    .iter()
                    .find(|chip| chip.id == element.id)?;
                Some((element.range.clone(), chip.clone()))
            })
            .collect()
    }

    pub(crate) fn references_ready(&self, textarea: &TextArea) -> bool {
        textarea
            .elements()
            .iter()
            .filter(|element| element.kind == KIND_REFERENCE)
            .all(|element| {
                self.reference_chips
                    .iter()
                    .any(|chip| chip.id == element.id)
            })
    }

    pub(crate) fn prune_references(&mut self, textarea: &TextArea) {
        self.reference_chips.retain(|chip| {
            (textarea.can_redo() && matches!(chip.value, ReferenceValue::Quote(_)))
                || textarea
                    .elements()
                    .iter()
                    .any(|element| element.id == chip.id)
        });
    }
}

impl ComposerReference {
    pub(super) fn mount(&mut self, editor: &mut TextArea, range: Range<usize>) {
        let token = editor.text()[range.clone()].to_owned();
        self.id = editor.replace_range_with_element(
            range,
            &token,
            KIND_REFERENCE,
            Some(chip_label(&self.label, &self.value)),
        );
    }

    pub(super) fn element_id(&self) -> ElementId {
        self.id
    }
}

fn separate_quote(out: &mut String) {
    if !out.is_empty() && !out.ends_with("\n\n") && out != "\n" {
        out.push_str(if out.ends_with('\n') { "\n" } else { "\n\n" });
    }
}

fn write_text(out: &mut String, text: &str, after_quote: &mut bool) {
    if *after_quote {
        // Count existing breaks before adding a separator, even across file chips.
        let rest = text.trim_start_matches('\n');
        out.push_str(&text[..text.len() - rest.len()]);
        if !rest.is_empty() {
            separate_quote(out);
            *after_quote = false;
        }
        out.push_str(rest);
    } else {
        out.push_str(text);
    }
}

fn write_quote(out: &mut String, text: &str) {
    separate_quote(out);
    out.push_str("> ");
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\r' || c == '\n' {
            if c == '\r' {
                chars.next_if_eq(&'\n');
            }
            if chars.peek().is_some() {
                out.push_str("\n> ");
            }
        } else {
            out.push(c);
        }
    }
}

pub(crate) fn submitted_references(
    raw: &str,
    references: &SavedReferences,
) -> (String, Vec<SelectedFile>) {
    let mut outgoing = String::with_capacity(raw.len());
    let mut files = Vec::new();
    let mut offset = 0;
    let mut after_quote = false;
    for (range, chip) in references {
        if range.end > raw.len() {
            break;
        }
        write_text(&mut outgoing, &raw[offset..range.start], &mut after_quote);
        match &chip.value {
            ReferenceValue::File(path) => files.push(SelectedFile {
                path: path.clone(),
                order: chip.order,
            }),
            ReferenceValue::Path(text) => write_text(&mut outgoing, text, &mut after_quote),
            ReferenceValue::Quote(text) => {
                write_quote(&mut outgoing, text);
                after_quote = true;
            }
        }
        offset = range.end;
    }
    write_text(&mut outgoing, &raw[offset..], &mut after_quote);
    files.sort_by_key(|file| file.order);
    (outgoing, files)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dto::PresentationEvent;

    #[test]
    fn quote_boundaries_preserve_existing_breaks_and_skip_message_edges() {
        let expand = |left: &str, body: &str, right: &str| {
            let (mut model, mut editor) = draft();
            editor.set_text(&format!("{left}{right}"));
            editor.set_cursor(left.len());
            model
                .draft_point(&editor)
                .unwrap()
                .insert_quote(&mut model, &mut editor, body.into())
                .unwrap();
            submitted_references(editor.text(), &model.capture_references(&editor)).0
        };
        assert_eq!(
            expand("", "I'll repeat it.", "\n你看看"),
            "> I'll repeat it.\n\n你看看"
        );
        assert_eq!(expand("", "a\r\n  b  \n\n", ""), "> a\n>   b  \n> ");
        assert_eq!(expand("L", "a\r\n", ""), "L\n\n> a");
        assert_eq!(expand("\n", "a\n", "\n"), "\n> a\n");
        for n in 0..=4 {
            let breaks = "\n".repeat(n);
            let gap = "\n".repeat(n.max(2));
            assert_eq!(
                expand(&format!("L{breaks}"), "a\n\n b", &format!("{breaks}R")),
                format!("L{gap}> a\n> \n>  b{gap}R")
            );
        }
        let plain = "\n  plain  \n\n\n";
        assert_eq!(submitted_references(plain, &vec![]).0, plain);
    }

    #[test]
    fn consecutive_quotes_share_one_gap() {
        let (mut model, mut editor) = draft();
        editor.set_text("");
        for text in ["one\n", "two"] {
            model
                .draft_point(&editor)
                .unwrap()
                .insert_quote(&mut model, &mut editor, text.into())
                .unwrap();
        }
        assert_eq!(
            submitted_references(editor.text(), &model.capture_references(&editor)).0,
            "> one\n\n> two"
        );
    }

    #[test]
    fn command_files_follow_pick_order_and_restore_the_rejected_draft() {
        let mut model = TimelineModel::new();
        let mut editor = TextArea::new();
        editor.set_text("/计划 follow @one");
        let end = editor.text().len();
        model.insert_reference(&mut editor, end - 4..end, "one".into(), "one".into(), true);
        model.insert_reference(&mut editor, 8..8, "two".into(), "two".into(), true);
        let before = editor.text().to_owned();
        let action = super::super::input::command_menu_enter(&mut editor, &mut model).unwrap();
        assert_eq!(action.r#type, "command-submit");
        assert!(!action.line.unwrap().contains("[@"));
        assert_eq!(
            action
                .files
                .unwrap()
                .iter()
                .map(|file| file.path.as_str())
                .collect::<Vec<_>>(),
            ["one", "two"]
        );
        let mut rejection = PresentationEvent::new(
            u32::MAX,
            "image-submit-rejected",
            serde_json::json!({"submissionId": action.submission_id, "reason":"host refused"}),
        );
        rejection.control = Some(true);
        model.apply(&rejection);
        editor.insert_str("new text");
        assert!(!model.consume_draft_restore(&mut editor));
        assert_eq!(editor.text(), "new text");
        editor.set_text("");
        assert!(model.consume_draft_restore(&mut editor));
        assert_eq!(editor.text(), before);
        assert_eq!(model.capture_references(&editor).len(), 2);
    }

    #[test]
    fn message_quote_expands_once_and_keeps_raw_session_mentions() {
        let mut model = TimelineModel::new();
        let mut editor = TextArea::new();
        model.session_id = Some("chat".into());
        model.generation = Some(1);
        model
            .draft_point(&editor)
            .unwrap()
            .insert_quote(&mut model, &mut editor, "abc\n\n雪".into())
            .unwrap();
        let end = editor.text().len();
        model.insert_reference(
            &mut editor,
            end..end,
            "@child".into(),
            "@[child](dsh-session:ImNoaWxkIg)".into(),
            false,
        );
        editor.insert_str(" follow this");
        let action = super::super::input::composer_submit_action(&mut editor, &mut model).unwrap();
        assert_eq!(action.r#type, "submit");
        let text = action.text.unwrap();
        assert!(text.contains("> abc\n> \n> 雪"));
        assert!(text.contains("@[child](dsh-session:ImNoaWxkIg)"));
        assert!(!text.contains("[@"));
    }
    #[test]
    fn quoted_draft_survives_stash_rejection_and_resubmission_without_parsing_typed_labels() {
        let (mut model, mut editor) = draft();
        editor.set_text("LR[@1][引用 a]");
        editor.set_cursor(1);
        model
            .draft_point(&editor)
            .unwrap()
            .insert_quote(&mut model, &mut editor, "a\n  b\n\n\nc".into())
            .unwrap();
        let row = serde_json::json!({"id":"p1","kind":"prompt","state":"queued","summary":"queued","cancellable":true,"steerable":false});
        model.apply(
            &PresentationEvent::new(
                u32::MAX,
                "submission_queue",
                serde_json::json!({"items":[row]}),
            )
            .with_control(true),
        );
        model.apply(
            &PresentationEvent::new(
                u32::MAX,
                "queue_edit_load",
                serde_json::json!({"id":"p1","text":"queued"}),
            )
            .with_control(true),
        );
        assert!(model.consume_queue_edit_load(&mut editor));
        assert_eq!(editor.text(), "queued");
        assert_eq!(model.draft_point(&editor), Err(InsertError::Unavailable));
        let shared = SharedState::new();
        crate::tui::handle_key(
            &crossterm::event::KeyEvent::new(
                crossterm::event::KeyCode::Esc,
                crossterm::event::KeyModifiers::NONE,
            ),
            &shared,
            &mut editor,
            &mut model,
        );
        assert!(model.queue_editing().is_none());
        assert_eq!(model.capture_references(&editor).len(), 1);
        for _ in 0..2 {
            let action =
                super::super::input::composer_submit_action(&mut editor, &mut model).unwrap();
            assert_eq!(
                action.text.as_deref(),
                Some("L\n\n> a\n>   b\n> \n> \n> c\n\nR[@1][引用 a]")
            );
            let rejected = serde_json::json!({"submissionId":action.submission_id,"acceptance":"not-accepted"});
            model.resolve_text_submission(&rejected);
            model.resolve_text_submission(&rejected);
            assert!(model.consume_text_submit_restore(&mut editor));
            assert_eq!(model.capture_references(&editor).len(), 1);
            assert!(!model.consume_text_submit_restore(&mut editor));
        }
    }

    #[test]
    fn quote_before_real_image_counts_only_the_real_anchor_for_admission() {
        let (mut model, mut editor) = draft();
        editor.set_text("");
        model
            .draft_point(&editor)
            .unwrap()
            .insert_quote(&mut model, &mut editor, "[Image #1]\r\n  body  \n".into())
            .unwrap();
        super::super::paste::insert_image_chip_preflighted(
            &mut editor,
            &mut model,
            "image/png",
            b"data",
        );
        let outgoing = submitted_references(editor.text(), &model.capture_references(&editor)).0;
        assert_eq!(outgoing, "> [Image #1]\n>   body  \n\n[Image #1] ");
        assert_eq!(model.drain_submit_images(&editor)[0].token_ordinal, Some(1));
    }

    fn draft() -> (TimelineModel, TextArea) {
        let mut model = TimelineModel::new();
        model.session_id = Some("chat".into());
        model.generation = Some(4);
        let mut editor = TextArea::new();
        editor.set_text("前旧后");
        editor.set_cursor(6);
        (model, editor)
    }

    #[test]
    fn insert_at_either_active_end_preserves_text_chips_and_undo() {
        for (anchor, head, left, right) in [(3, 6, "前旧", "后"), (6, 3, "前", "旧后")] {
            let (mut model, mut editor) = draft();
            editor.set_cursor(9);
            super::super::paste::insert_image_chip_preflighted(
                &mut editor,
                &mut model,
                "image/png",
                b"data",
            );
            model
                .draft_point(&editor)
                .unwrap()
                .insert_quote(&mut model, &mut editor, "original".into())
                .unwrap();
            let before = editor.text().to_owned();
            let original = model.capture_references(&editor)[0].1.clone();
            let image = model.image_chips.clone();
            editor.set_selection(anchor, head);
            editor.set_cursor(head);
            model
                .draft_point(&editor)
                .unwrap()
                .insert_quote(&mut model, &mut editor, " \t中é\n ".into())
                .unwrap();
            let refs = model.capture_references(&editor);
            assert_eq!(refs.len(), 2);
            assert_eq!(
                submitted_references(editor.text(), &refs).0,
                format!("{left}\n\n>  \t中é\n>  \n\n{right}[Image #1] \n\n> original")
            );
            assert!(editor.selection_range().is_none());
            assert_eq!(editor.tab_width(), 4);
            assert_eq!(model.image_chips, image);
            assert!(refs.iter().any(|(_, chip)| chip == &original));
            assert!(editor.undo());
            assert_eq!(editor.text(), before);
            assert_eq!(editor.cursor(), head);
        }
    }

    fn request(model: &TimelineModel, editor: &TextArea) -> (QuoteTicket, PresentationEvent) {
        let (ticket, action) = model
            .draft_point(editor)
            .unwrap()
            .quote(
                model.draft_key().unwrap().window,
                None,
                "v1".into(),
                8,
                3..6,
                "中".into(),
            )
            .unwrap();
        assert_eq!(action.r#type, "message-quote");
        assert_eq!(action.values.unwrap()["endByte"], 6);
        (ticket, PresentationEvent::new(u32::MAX, kind::COMPOSER_QUOTE_RESULT,serde_json::json!({
            "requestId":action.request_id,"view":"v1","sessionId":"chat","generation":4,"fromSeq":8,"ok":true,"text":"中","origin":"exact"
        })).with_control(true))
    }

    #[test]
    fn sourced_quote_is_single_use_and_entire_insertion_undoes_together() {
        let (mut model, mut editor) = draft();
        editor.set_selection(3, 6);
        let (ticket, event) = request(&model, &editor);
        let receipt = event.selection_receipt().unwrap();
        let mut pending = Some(ticket);
        for expected in [true, false] {
            let matching = pending.take_if(|t| t.matches(&receipt));
            assert_eq!(matching.is_some(), expected);
            if let Some(t) = matching {
                t.finish(&mut model, &mut editor, "v1", &receipt).unwrap();
            }
        }
        let expanded = |m: &TimelineModel, e: &TextArea| {
            submitted_references(e.text(), &m.capture_references(e)).0
        };
        assert_eq!(expanded(&model, &editor), "前旧\n\n> 中\n\n后");
        assert!(editor.undo());
        model.sync_composer_after_edit(&editor);
        assert_eq!(editor.text(), "前旧后");
        assert!(model.references_ready(&editor));
        assert!(editor.redo());
        model.sync_composer_after_edit(&editor);
        assert_eq!(expanded(&model, &editor), "前旧\n\n> 中\n\n后");
    }

    #[test]
    fn stale_receipts_never_write_even_after_return_to_the_same_position() {
        for case in [
            "cursor",
            "edit",
            "reopen",
            "lock",
            "switch",
            "queue",
            "view",
            "sequence",
            "source",
            "refused",
            "request",
            "member",
            "generation",
            "session",
        ] {
            let (mut model, mut editor) = draft();
            let (ticket, mut event) = request(&model, &editor);
            let shared = SharedState::new();
            match case {
                "cursor" => {
                    for code in [KeyCode::Left, KeyCode::Right] {
                        super::super::handle_key(
                            &KeyEvent::new(code, KeyModifiers::NONE),
                            &shared,
                            &mut editor,
                            &mut model,
                        );
                    }
                }
                "edit" => {
                    editor.insert_str("x");
                    model.sync_composer_after_edit(&editor);
                    assert!(editor.undo());
                    model.sync_composer_after_edit(&editor);
                }
                "reopen" => model = draft().0,
                "lock" => model.arm_input_lock(Some("transition".into()), None),
                "switch" => {
                    super::super::input::emit_resume_actions(
                        vec![TuiAction::resume_apply(Some("other".into()))],
                        &mut model,
                        &editor,
                        &shared,
                    );
                    let actions = shared.sink.lock().unwrap().drain();
                    assert_eq!(actions.len(), 1);
                    assert_eq!(actions[0].r#type, "resume-apply");
                }
                "queue" => {
                    model.queue_editing = Some(QueueEditState {
                        id: "a".into(),
                        original: String::new(),
                        revision: None,
                    })
                }
                "sequence" => event.payload["fromSeq"] = 9.into(),
                "source" => event.payload["text"] = "外".into(),
                "refused" => {
                    event.payload["ok"] = false.into();
                    event.payload["reason"] = "invalid".into();
                }
                "request" => event.payload["requestId"] = "qOld".into(),
                "member" => event.payload["childSessionId"] = "other".into(),
                "generation" => event.payload["generation"] = 5.into(),
                "session" => event.payload["sessionId"] = "other".into(),
                _ => {}
            }
            assert_eq!(editor.cursor(), 6, "{case}");
            let view = if case == "view" { "v2" } else { "v1" };
            assert!(
                ticket
                    .finish(
                        &mut model,
                        &mut editor,
                        view,
                        &event.selection_receipt().unwrap()
                    )
                    .is_err(),
                "{case}"
            );
            assert_eq!(editor.text(), "前旧后", "{case}");
            assert!(shared.sink.lock().unwrap().is_empty());
        }
    }
}
