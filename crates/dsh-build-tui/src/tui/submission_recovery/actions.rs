//! Ctrl+L addresses the original operation or the composer. The editor on a
//! failed row has its own cursor and undo history, separate from the live
//! draft and manual stash.
use super::*;
mod images;
mod view;

#[derive(Clone, PartialEq, Eq)]
enum Target {
    Submission(String, u32),
    Composer,
}

struct RowEditor {
    draft: DraftStash,
    area: TextArea,
}

impl RowEditor {
    fn new(mut draft: DraftStash) -> Self {
        let mut area = TextArea::new();
        draft.mount(&mut area);
        Self { draft, area }
    }

    fn validate(&self, command: bool) -> Result<(), &'static str> {
        let text = self.area.text();
        if text.trim().is_empty() {
            return Err(tr(k::INPUT_KEEP_CONTENT));
        }
        if command
            && super::super::input::head_command_token(text)
                != super::super::input::head_command_token(&self.draft.text)
        {
            return Err(tr(k::INPUT_KEEP_COMMAND));
        }
        // Never send a selection that dropped some of the original images.
        if self.draft.chips.iter().any(|(_, chip)| {
            !self
                .area
                .elements()
                .iter()
                .any(|e| e.id == chip.element_id && e.kind == KIND_IMAGE)
        }) {
            return Err(tr(k::INPUT_KEEP_IMAGES));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Choice {
    CopyLocal,
    CopyRecord,
    Retry,
    Edit,
    Discard,
    OnlyText,
    Check,
    Cancel,
    Stash,
    Queue,
    Images,
    Model,
    Preview,
    Replace,
    Remove,
    Back,
    Confirm,
}

impl Choice {
    fn label(self) -> &'static str {
        use Choice::*;
        tr(match self {
            CopyLocal => k::INPUT_COPY_LOCAL,
            CopyRecord => k::INPUT_COPY_RECORD,
            Retry => k::INPUT_RETRY,
            Edit => k::INPUT_EDIT,
            Discard => k::INPUT_DISCARD,
            OnlyText => k::INPUT_ONLY_TEXT,
            Check => k::INPUT_CHECK,
            Cancel => k::INPUT_CANCEL,
            Stash => k::INPUT_SWAP,
            Queue => k::INPUT_QUEUE,
            Images => k::INPUT_IMAGES,
            Model => k::INPUT_MODEL,
            Preview => k::INPUT_PREVIEW,
            Replace => k::INPUT_REPLACE,
            Remove => k::INPUT_REMOVE,
            Back => k::INPUT_BACK,
            Confirm => k::INPUT_CONFIRM,
        })
    }

    fn shortcut(self) -> Option<char> {
        use Choice::*;
        Some(match self {
            CopyLocal => 'c',
            Retry => 'r',
            Edit => 'e',
            OnlyText => 't',
            Check | Preview | CopyRecord => 'v',
            Cancel | Discard => 'x',
            Stash => 's',
            Queue => 'q',
            Images => 'i',
            Model => 'm',
            Replace => 'p',
            Remove => 'd',
            Back | Confirm => return None,
        })
    }
}

pub(super) struct InputActions {
    target: Target,
    column: usize,
    image: Option<usize>,
    replace: Option<Arc<()>>,
    confirm: Option<Choice>,
    editor: Option<RowEditor>,
    notice: Option<String>,
}

impl InputActions {
    pub(super) fn edited_text(&self) -> Option<&str> {
        self.editor.as_ref().map(|edit| edit.area.text())
    }

    pub(super) fn edited_copy(self) -> Option<DraftStash> {
        let mut edit = self.editor?;
        if edit.draft.text == edit.area.text() {
            return None;
        }
        edit.draft.update(&edit.area);
        Some(edit.draft)
    }

    fn new(target: Target) -> Self {
        Self {
            target,
            column: 0,
            image: None,
            replace: None,
            confirm: None,
            editor: None,
            notice: None,
        }
    }

    fn choices(&self, model: &TimelineModel) -> Vec<Choice> {
        use Choice::*;
        if self.confirm.is_some() {
            return vec![Back, Confirm];
        }
        if self.image.is_some() {
            return vec![Preview, Replace, Remove, Back];
        }
        let mut choices = Vec::new();
        if let Some(p) = model.operation(&self.target) {
            match p.phase {
                Delivery::Preparing => {
                    choices.push(Check);
                    if p.attachments || !p.command {
                        choices.push(Cancel);
                    }
                }
                Delivery::Unknown => choices.extend([Check, Discard]),
                Delivery::Detached { unknown } => {
                    choices.push(CopyLocal);
                    if unknown {
                        choices.push(CopyRecord);
                    }
                    if !p.draft.chips.is_empty() {
                        choices.push(Images);
                    }
                    choices.push(Discard);
                }
                Delivery::Rejected { can_send_text } => {
                    choices.extend([Edit, Retry]);
                    if can_send_text {
                        choices.push(OnlyText);
                    }
                }
                Delivery::ImagesOnly => choices.push(Edit),
                Delivery::Shell | Delivery::QueueEdit { .. } => choices.extend([Edit, Discard]),
            }
            if matches!(p.phase, Delivery::Rejected { .. } | Delivery::ImagesOnly) {
                if !p.draft.chips.is_empty() {
                    choices.extend([Images, Model]);
                }
                choices.push(Discard);
            }
        } else if self.target == Target::Composer {
            if model.has_draft_stash() {
                choices.push(Stash);
            }
            if !model.image_chips.is_empty() {
                choices.extend([Images, Model]);
            }
            if model.queue().active_len() > 0 && model.can_open_queue() {
                choices.push(Queue);
            }
        }
        choices
    }

    fn chips<'a>(&self, model: &'a TimelineModel) -> Vec<&'a ImageChip> {
        match &self.target {
            Target::Composer => model.image_chips.iter().collect(),
            _ => model
                .operation(&self.target)
                .into_iter()
                .flat_map(|p| p.draft.chips.iter().map(|(_, chip)| chip))
                .collect(),
        }
    }
}

impl TimelineModel {
    fn operations(&self) -> impl Iterator<Item = &PendingDraft> {
        let slots = &self.recovery;
        slots
            .text_submit_restore
            .iter()
            .rev()
            .chain(&slots.pending_image_submits)
            .chain(&slots.pending_text_submits)
            .filter(|p| {
                p.phase.detached()
                    || (p.session_id == self.session_id && p.instance == self.instance)
            })
    }

    fn operation(&self, target: &Target) -> Option<&PendingDraft> {
        let Target::Submission(id, attempt) = target else {
            return None;
        };
        self.operations()
            .find(|p| p.submission_id == *id && p.attempt == *attempt)
    }

    fn failed_position(&self, target: &Target) -> Option<usize> {
        let Target::Submission(id, attempt) = target else {
            return None;
        };
        self.recovery.text_submit_restore.iter().position(|p| {
            (p.phase.detached() || (p.session_id == self.session_id && p.instance == self.instance))
                && p.submission_id == *id
                && p.attempt == *attempt
        })
    }

    /// Keep a row in its original position when it changes phase or retries.
    fn input_targets(&self) -> Vec<Target> {
        let mut rows = self.operations().collect::<Vec<_>>();
        rows.sort_by_key(|p| std::cmp::Reverse(p.submitted_at));
        let mut targets = rows
            .into_iter()
            .map(|p| Target::Submission(p.submission_id.clone(), p.attempt))
            .collect::<Vec<_>>();
        if self.has_draft_stash()
            || !self.image_chips.is_empty()
            || (self.queue().active_len() > 0 && self.can_open_queue())
        {
            targets.push(Target::Composer);
        }
        targets
    }

    pub(super) fn take_input_row(&mut self, index: usize) -> PendingDraft {
        let row = self.recovery.text_submit_restore.remove(index);
        // Only retire feedback belonging to this operation. A later warning
        // or a different original must survive.
        if self
            .command_hint
            .as_ref()
            .is_some_and(|hint| hint.text == row.rejection_hint())
        {
            self.command_hint = None;
        }
        if self.paste_notice_text() == Some(&row.reason) {
            self.paste_notice = None;
        }
        row
    }

    pub(crate) fn has_input_operations(&self) -> bool {
        self.operations().next().is_some()
    }

    pub(crate) fn input_actions_open(&self) -> bool {
        self.recovery.actions.is_some()
    }

    pub(crate) fn handle_input_actions(
        &mut self,
        key: &KeyEvent,
        shared: &SharedState,
        editor: &mut TextArea,
    ) -> bool {
        let toggle = key.code == KeyCode::Char('l') && key.modifiers == KeyModifiers::CONTROL;
        if !self.input_actions_open() && !toggle {
            return false;
        }
        if !composer_owns_text_input(self)
            || self.queue_has_keyboard()
            || self.queue_editing.is_some()
            || self.input_lock_alive()
        {
            return self.input_actions_open();
        }
        if key.kind != KeyEventKind::Press {
            return true;
        }
        self.dirty = true;
        if toggle {
            if self.recovery.actions.take().is_none() {
                if let Some(first) = self.input_targets().into_iter().next() {
                    self.sheet.runtime.cancel_pointer();
                    self.recovery.actions = Some(InputActions::new(first));
                } else {
                    self.set_paste_notice(tr(k::INPUT_EMPTY));
                }
            }
            return true;
        }
        let Some(mut menu) = self.recovery.actions.take() else {
            return false;
        };
        let targets = self.input_targets();
        let Some(row) = targets.iter().position(|t| t == &menu.target) else {
            self.set_paste_notice(tr(k::INPUT_CHANGED));
            return true;
        };
        let back = key.code == KeyCode::Esc || super::super::input::is_ctrl_c(key);
        let enter = key.code == KeyCode::Enter && key.modifiers.is_empty();
        if enter {
            self.sheet.runtime.guard_transition(KeyCode::Enter);
        }
        if let Some(mut edit) = menu.editor.take() {
            if enter {
                if let Some(i) = self.failed_position(&menu.target) {
                    let original = &mut self.recovery.text_submit_restore[i];
                    if let Err(reason) = edit.validate(original.command) {
                        menu.notice = Some(reason.into());
                        menu.editor = Some(edit);
                    } else {
                        edit.draft.update(&edit.area);
                        original.draft = edit.draft;
                        if let Delivery::QueueEdit { write, .. } = &mut original.phase {
                            *write = None;
                        }
                        menu.notice = Some(
                            tr(if matches!(original.phase, Delivery::Rejected { .. }) {
                                k::INPUT_SAVED
                            } else {
                                k::INPUT_COPY_SAVED
                            })
                            .into(),
                        );
                    }
                }
            } else if !back {
                if key.code == KeyCode::Enter {
                    edit.area.insert_str("\n");
                } else {
                    edit.area.input(*key);
                }
                menu.notice = None;
                menu.editor = Some(edit);
            }
            self.recovery.actions = Some(menu);
            return true;
        }
        if back {
            if menu.confirm.take().is_some()
                || menu.replace.take().is_some()
                || menu.image.take().is_some()
            {
                menu.notice = None;
                menu.column = 0;
                self.recovery.actions = Some(menu);
            }
            return true;
        }
        if let Some(token) = &menu.replace {
            if key.code == KeyCode::Char('v') && key.modifiers == KeyModifiers::CONTROL {
                shared.start_paste_probe(self, PasteProbeTarget::ReplaceImage(token.clone()));
            }
            self.recovery.actions = Some(menu);
            return true;
        }
        let choices = menu.choices(self);
        if choices.is_empty() {
            return true;
        }
        if menu.confirm.is_none() && matches!(key.code, KeyCode::Up | KeyCode::Down) {
            let delta = if key.code == KeyCode::Up { -1 } else { 1 };
            if let Some(index) = menu.image {
                menu.image = Some(step(index, delta, menu.chips(self).len()));
                menu.notice = None;
            } else {
                menu = InputActions::new(targets[step(row, delta, targets.len())].clone());
            }
        } else if matches!(
            key.code,
            KeyCode::Left | KeyCode::Right | KeyCode::Tab | KeyCode::BackTab
        ) {
            let delta = if matches!(key.code, KeyCode::Left | KeyCode::BackTab) {
                -1
            } else {
                1
            };
            menu.column = step(menu.column, delta, choices.len());
        } else {
            let picked = if enter {
                choices.get(menu.column).copied()
            } else if let KeyCode::Char(c) = key.code
                && key.modifiers.is_empty()
            {
                choices
                    .into_iter()
                    .find(|choice| choice.shortcut() == Some(c))
            } else {
                None
            };
            if let Some(choice) = picked
                && self.select_input_action(&mut menu, choice, editor, shared)
            {
                return true;
            }
        }
        self.recovery.actions = Some(menu);
        true
    }

    /// True closes the menu. Confirmations always start on Back.
    fn select_input_action(
        &mut self,
        menu: &mut InputActions,
        choice: Choice,
        editor: &mut TextArea,
        shared: &SharedState,
    ) -> bool {
        use Choice::*;
        menu.column = 0;
        menu.notice = None;
        match choice {
            CopyLocal | CopyRecord => {
                if let Some(row) = self.operation(&menu.target) {
                    let text = if choice == CopyRecord {
                        format!(
                            "submissionId={}\nattempt={}\nmessageId={}\nrecipient={}\nreason={}",
                            row.submission_id,
                            row.attempt,
                            row.message_id.as_deref().unwrap_or_default(),
                            row.recipient.as_deref().unwrap_or_default(),
                            row.reason
                        )
                    } else {
                        row.draft.text.clone()
                    };
                    shared.sink.lock().unwrap().push(TuiAction::copy(text));
                }
                return true;
            }
            Edit => {
                let Some(i) = self.failed_position(&menu.target) else {
                    return true;
                };
                if editor.text().is_empty() && self.image_chips.is_empty() {
                    self.move_input_row(i, editor);
                    return true;
                }
                menu.editor = Some(RowEditor::new(
                    self.recovery.text_submit_restore[i].draft.clone(),
                ));
            }
            Queue => {
                self.open_queue();
                return true;
            }
            Stash => {
                self.restore_draft_stash(editor);
                return true;
            }
            OnlyText | Retry => {
                let Some(index) = self.failed_position(&menu.target) else {
                    return true;
                };
                let p = &self.recovery.text_submit_restore[index];
                let Some(next) = p.attempt.checked_add(1) else {
                    return false;
                };
                let Some(mut action) =
                    p.draft
                        .action(p.command, self.session_id(), Some((&p.submission_id, next)))
                else {
                    return false;
                };
                let mut p = self.take_input_row(index);
                p.attempt = next;
                p.text_only = choice == OnlyText;
                p.phase = Delivery::Preparing;
                p.message_id = None;
                p.reason.clear();
                p.attachments = action.images.is_some() || action.files.is_some();
                if p.text_only {
                    action.scope = Some("text-only".into());
                }
                if let Some(line) = &action.line {
                    self.arm_pending_input_ownership_if_takes_over(line);
                }
                self.recovery.prepare(p);
                shared.sink.lock().unwrap().push(action);
                return true;
            }
            Check | Cancel => {
                let Some(p) = self.operation(&menu.target) else {
                    return true;
                };
                let action = submission_query(&p.submission_id, p.attempt, choice == Cancel);
                shared.sink.lock().unwrap().push(action);
                return true;
            }
            Images => menu.image = Some(0),
            Preview => self.preview_input_image(menu),
            Replace => menu.replace = Some(Arc::new(())),
            Model => {
                if let Some(p) = self.operation(&menu.target)
                    && p.recipient.is_some()
                    && p.recipient != self.session_id
                {
                    let mut action = TuiAction::cancel();
                    action.r#type = "submission-model".into();
                    action.submission_id = Some(p.submission_id.clone());
                    action.attempt = Some(p.attempt);
                    action.request_id = Some(crate::dto::next_submission_id("cmd"));
                    shared.sink.lock().unwrap().push(action);
                    return true;
                }
                self.arm_pending_input_ownership_if_takes_over("/model");
                shared
                    .sink
                    .lock()
                    .unwrap()
                    .push(TuiAction::command_submit("/model"));
                return true;
            }
            Discard | Remove => menu.confirm = Some(choice),
            Back => {
                if menu.confirm.take().is_none() {
                    menu.image = None;
                }
            }
            Confirm => {
                match menu.confirm.take() {
                    Some(Discard) => {
                        if let Some(i) = self.failed_position(&menu.target) {
                            self.take_input_row(i);
                        }
                    }
                    Some(Remove) => self.remove_input_image(editor, menu),
                    _ => return false,
                }
                return true;
            }
        }
        false
    }
}

fn step(index: usize, delta: isize, len: usize) -> usize {
    (index as isize + delta).rem_euclid(len.max(1) as isize) as usize
}

impl TimelineModel {
    pub(super) fn close_input_target(&mut self, pending: &PendingDraft) {
        if self.recovery.actions.as_ref().is_some_and(|menu| {
            pending.session_id == self.session_id && pending.instance == self.instance
                && matches!(&menu.target, Target::Submission(id, attempt) if id == &pending.submission_id && *attempt == pending.attempt)
        }) {
            self.recovery.actions = None;
        }
    }

    pub(crate) fn input_action_paste(&mut self, text: &str) -> bool {
        let Some(menu) = self.recovery.actions.as_mut() else {
            return false;
        };
        if let Some(edit) = &mut menu.editor {
            let text = paste::normalize_cr(text);
            if text.len() > PASTE_CHIP_BYTES || text.lines().count() >= PASTE_CHIP_MIN_LINES {
                edit.area.insert_element(
                    &text,
                    KIND_PASTE,
                    Some(paste::folded_paste_display(&text)),
                );
            } else {
                edit.area.insert_str(&text);
            }
            return true;
        }
        if let Some(request) = menu.replace.clone() {
            self.replace_input_probe(&request, PasteProbeOutcome::Text(text.into()));
            return true;
        }
        false
    }
}
