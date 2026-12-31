use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeleteDecision {
    Cancel,
    Confirm,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum DeleteStatus {
    Checking,
    Ready,
    Waiting,
    Success,
    Unsupported,
    Failed,
    Timeout,
    Partial,
    Unknown,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeleteFrame {
    request_id: String,
    session_id: String,
    status: DeleteStatus,
    message: String,
}

#[derive(Debug)]
pub(crate) struct DeletePrompt {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) focus: DeleteDecision,
    pub(crate) visible: bool,
    pub(crate) status: DeleteStatus,
    pub(crate) message: String,
    pub(crate) scroll: usize,
    pub(crate) last: usize,
    request_id: String,
    refresh: bool,
}

impl DeletePrompt {
    pub(crate) fn confirming(&self) -> bool {
        self.status == DeleteStatus::Ready
    }

    pub(crate) fn can_refresh(&self) -> bool {
        !matches!(
            self.status,
            DeleteStatus::Checking | DeleteStatus::Ready | DeleteStatus::Unsupported
        )
    }

    pub(crate) fn select(&mut self, choice: DeleteDecision) {
        if self.focus != choice {
            self.focus = choice;
            self.visible = false;
        }
    }

    pub(crate) fn reset(&mut self) {
        self.focus = DeleteDecision::Cancel;
        self.visible = false;
    }

    fn action(&self, scope: &str) -> TuiAction {
        TuiAction {
            r#type: "resume-delete".into(),
            scope: Some(scope.to_owned()),
            session_id: Some(self.id.clone()),
            request_id: Some(self.request_id.clone()),
            ..TuiAction::cancel()
        }
    }
}

impl TimelineModel {
    pub fn open_session_delete(&mut self, id: String, title: String) -> bool {
        if id.trim().is_empty()
            || self.sheet.delete.is_some()
            || self.sheet.workspace.is_some()
            || self.sheet.decision.is_some()
        {
            return false;
        }
        self.close_sheet_help();
        self.sheet.action_row = None;
        self.sheet.delete = Some(DeletePrompt {
            id,
            title,
            focus: DeleteDecision::Cancel,
            visible: false,
            status: DeleteStatus::Ready,
            message: String::new(),
            scroll: 0,
            last: 0,
            request_id: crate::dto::next_submission_id("delete"),
            refresh: false,
        });
        self.dirty = true;
        true
    }

    pub(crate) fn prepare_session_delete(&mut self) -> Option<TuiAction> {
        let (id, title, snapshot, revision) = self.resume_picker()?.delete_target()?;
        if self.released_notice().is_some() || !self.open_session_delete(id, title) {
            return None;
        }
        let prompt = self.sheet.delete.as_mut()?;
        prompt.status = DeleteStatus::Checking;
        let mut action = prompt.action("prepare");
        action.snapshot_id = Some(snapshot);
        action.revision = Some(revision);
        Some(action)
    }

    pub(crate) fn apply_delete_frame(&mut self, payload: &serde_json::Value) {
        let Ok(frame) = serde_json::from_value::<DeleteFrame>(payload.clone()) else {
            return;
        };
        let Some(prompt) = self.sheet.delete.as_mut() else {
            return;
        };
        if prompt.request_id != frame.request_id
            || prompt.id != frame.session_id
            || frame.status == DeleteStatus::Checking
            || (frame.status == DeleteStatus::Ready && prompt.status != DeleteStatus::Checking)
            || (frame.status == DeleteStatus::Waiting && prompt.status != DeleteStatus::Waiting)
            || self.sheet.decision.is_some()
        {
            return;
        }
        prompt.status = frame.status;
        prompt.message = frame.message;
        prompt.scroll = 0;
        prompt.reset();
        self.close_sheet_help();
        self.dirty = true;
    }

    pub fn take_delete_decision(&mut self) -> Option<(String, DeleteDecision)> {
        let decision = self.sheet.decision.take()?;
        if decision.1 == DeleteDecision::Cancel {
            self.sheet.delete = None;
        } else if let Some(prompt) = &mut self.sheet.delete {
            prompt.status = DeleteStatus::Waiting;
            prompt.message.clear();
            prompt.reset();
        }
        self.dirty = true;
        Some(decision)
    }

    pub(crate) fn take_delete_action(&mut self) -> Option<TuiAction> {
        let prompt = self.sheet.delete.as_mut()?;
        if std::mem::take(&mut prompt.refresh) {
            return Some(prompt.action("refresh"));
        }
        self.sheet.decision.as_ref()?;
        let request_id = prompt.request_id.clone();
        let (id, decision) = self.take_delete_decision()?;
        Some(TuiAction {
            r#type: "resume-delete".into(),
            scope: Some(
                match decision {
                    DeleteDecision::Cancel => "cancel",
                    DeleteDecision::Confirm => "confirm",
                }
                .into(),
            ),
            session_id: Some(id),
            request_id: Some(request_id),
            ..TuiAction::cancel()
        })
    }

    pub(crate) fn handle_delete_key(&mut self, key: &KeyEvent) {
        use DeleteDecision::*;
        let Some(prompt) = &mut self.sheet.delete else {
            return;
        };
        if self.sheet.decision.is_some()
            || key.kind != KeyEventKind::Press
            || !key.modifiers.is_empty()
        {
            return;
        }
        if !prompt.confirming() {
            match key.code {
                KeyCode::Esc => {
                    if prompt.status == DeleteStatus::Checking {
                        self.sheet.decision = Some((prompt.id.clone(), Cancel));
                    } else {
                        self.sheet.delete = None;
                    }
                    self.sheet.runtime.guard_transition(key.code);
                }
                KeyCode::Char('r') if prompt.can_refresh() => prompt.refresh = true,
                KeyCode::Up => prompt.scroll = prompt.scroll.saturating_sub(1),
                KeyCode::Down => prompt.scroll = (prompt.scroll + 1).min(prompt.last),
                KeyCode::Home => prompt.scroll = 0,
                KeyCode::End => prompt.scroll = prompt.last,
                _ => {}
            }
            return;
        }
        let decision = match key.code {
            KeyCode::Esc => Cancel,
            KeyCode::Left | KeyCode::Up => {
                prompt.select(Cancel);
                return;
            }
            _ if !prompt.visible => return,
            KeyCode::Right | KeyCode::Down => {
                prompt.select(Confirm);
                return;
            }
            KeyCode::Tab => {
                prompt.select(if prompt.focus == Cancel {
                    Confirm
                } else {
                    Cancel
                });
                return;
            }
            KeyCode::Enter => prompt.focus,
            _ => return,
        };
        self.sheet.decision = Some((prompt.id.clone(), decision));
        self.sheet.runtime.guard_transition(key.code);
    }
}
