use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeleteDecision {
    Cancel,
    Confirm,
}

#[derive(Debug)]
pub(crate) struct DeletePrompt {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) focus: DeleteDecision,
    pub(crate) visible: bool,
}

impl DeletePrompt {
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
}

impl TimelineModel {
    /// Freeze the identity before displaying the question. No host action is emitted.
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
        });
        self.dirty = true;
        true
    }

    pub fn take_delete_decision(&mut self) -> Option<DeleteDecision> {
        self.sheet.decision.take()
    }

    pub(crate) fn handle_delete_key(&mut self, key: &KeyEvent) {
        use DeleteDecision::*;
        let Some(prompt) = &mut self.sheet.delete else {
            return;
        };
        if key.kind != KeyEventKind::Press || !key.modifiers.is_empty() {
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
            KeyCode::Enter => prompt.focus,
            _ => return,
        };
        self.sheet.delete = None;
        self.sheet.decision = Some(decision);
        self.sheet.runtime.transition_key = Some((key.code, Instant::now()));
    }
}
