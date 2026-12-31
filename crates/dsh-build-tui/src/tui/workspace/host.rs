use super::*;
use serde_json::{Value, json};
use std::collections::HashMap;

#[derive(Deserialize)]
struct Choice {
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Frame {
    snapshot_id: u32,
    scope_revision: u32,
    revision: u32,
    scope: String,
    status: Option<String>,
    actual: Option<WorkspaceSnapshot>,
    choices: Option<Vec<Choice>>,
    draft: Option<Vec<WorkspaceDirectory>>,
    can_save: Option<bool>,
    resume: Option<crate::resume_picker::WorkspaceOrigin>,
}

impl TimelineModel {
    pub(crate) fn apply_workspace_frame(&mut self, payload: &Value) {
        let Ok(mut frame) = serde_json::from_value::<Frame>(payload.clone()) else {
            return;
        };
        if frame.scope == "open" {
            if frame.snapshot_id <= self.sheet.workspace_snapshot
                || frame.revision != 0
                || frame.scope_revision != 0
            {
                return;
            }
            let Some(actual) = frame.actual.take() else {
                return;
            };
            let id = &actual.session.session_id;
            if id.is_empty() || self.result_reader_open() || self.sheet.help.is_some() {
                return;
            }
            if let Some(origin) = &frame.resume {
                if self.keyboard_sheet() != Some(crate::tui::modal_sheet::ModalLayer::Resume)
                    || !self
                        .resume_picker()
                        .is_some_and(|picker| picker.owns_workspace_request(origin, id))
                {
                    return;
                }
            } else if self.keyboard_sheet().is_some()
                || self
                    .session_id
                    .as_ref()
                    .is_some_and(|current| current != id)
            {
                return;
            }
            if !self.open_workspace(actual) {
                return;
            }
            self.sheet.workspace_snapshot = frame.snapshot_id;
            self.resolve_pending_to_composer();
            let panel = self.sheet.workspace.as_mut().unwrap();
            panel.snapshot_id = frame.snapshot_id;
            panel.choices = frame
                .choices
                .unwrap_or_default()
                .into_iter()
                .map(|item| item.id)
                .collect();
        } else if let Some(panel) = self.sheet.workspace.as_mut() {
            panel.apply(frame);
        }
    }

    pub(crate) fn take_workspace_action(&mut self) -> Option<TuiAction> {
        self.sheet
            .workspace_close
            .take()
            .or_else(|| self.sheet.workspace.as_mut()?.outbox.take())
    }
}

impl WorkspacePanel {
    pub(crate) fn connected(&self) -> bool {
        self.snapshot_id != 0
    }

    pub(crate) fn can_save(&self) -> bool {
        self.pending.is_none() && (!self.connected() || self.preview_revision.is_some())
    }

    pub(super) fn preview(&mut self) {
        self.show(WorkspacePage::Preview);
        if self.connected() {
            self.request("preview", None, None);
        }
    }

    pub(super) fn action(&self, scope: &str, id: &str, addition: Option<String>) -> TuiAction {
        let mut values = HashMap::from([("scopeRevision".to_string(), json!(self.scope_revision))]);
        if matches!(scope, "preview" | "stage") {
            let paths: Vec<_> = self
                .draft
                .iter()
                .map(|d| d.path.as_str())
                .chain(addition.as_deref())
                .collect();
            values.insert("paths".into(), json!(paths));
        } else if scope == "save" {
            values.insert("previewRevision".into(), json!(self.preview_revision));
        }
        TuiAction {
            r#type: "workspace".into(),
            scope: Some(scope.into()),
            snapshot_id: Some(self.snapshot_id),
            revision: Some(self.revision + 1),
            row_id: Some(id.to_owned()),
            values: Some(values),
            ..TuiAction::cancel()
        }
    }

    pub(super) fn request(
        &mut self,
        scope: &'static str,
        target: Option<&str>,
        addition: Option<String>,
    ) {
        self.outbox = Some(self.action(scope, target.unwrap_or(&self.actual.id), addition));
        self.revision += 1;
        self.pending = Some(scope);
        self.target = target.map(str::to_owned);
        self.preview_revision = None;
        self.notice = Some(if scope == "save" {
            k::WS_SAVING
        } else {
            k::WS_CHECKING
        });
    }

    fn apply(&mut self, frame: Frame) {
        if frame.snapshot_id != self.snapshot_id
            || frame.scope_revision != self.scope_revision
            || frame.revision != self.revision
            || self.pending != Some(frame.scope.as_str())
        {
            return;
        }
        let expected = self.target.as_ref().unwrap_or(&self.actual.id);
        if frame.actual.as_ref().is_some_and(|row| {
            (!expected.is_empty() && row.id != *expected)
                || row.session.session_id != self.actual.session.session_id
        }) {
            return;
        }
        self.pending = None;
        self.target = None;
        let status = frame.status.as_deref().unwrap_or("unavailable");
        if frame.scope == "stage" && status == "staged" {
            if self.page == WorkspacePage::Add
                && let Some(draft) = frame.draft
            {
                self.draft = draft;
                self.cursor = self.draft.len().saturating_sub(1);
                self.input.clear();
                self.show(WorkspacePage::Directories);
            }
            return;
        }
        if let Some(mut actual) = frame.actual {
            if actual.revision.is_none() && actual.id == self.actual.id && self.changed() {
                actual.directories = self.actual.directories.clone();
                actual.affected_session_ids = self.actual.affected_session_ids.clone();
                actual.name = self.actual.name.clone();
            }
            self.actual = actual;
            self.choices = frame
                .choices
                .unwrap_or_default()
                .into_iter()
                .map(|item| item.id)
                .collect();
            if matches!(status, "saved" | "verified" | "read") {
                self.draft = self.actual.directories.clone();
                self.cursor = if status == "read" { 0 } else { self.cursor };
                self.show(WorkspacePage::Directories);
            } else if let Some(draft) = frame.draft {
                self.draft = draft;
            }
            self.cursor = self.cursor.min(self.draft.len().saturating_sub(1));
            if self.page == WorkspacePage::Preview
                && frame.can_save == Some(true)
                && self.actual.revision.is_some()
                && self.actual.unavailable_reason.is_none()
                && !self.draft.is_empty()
                && self.changed()
            {
                self.preview_revision = Some(self.revision);
            }
        }
        self.notice = status_key(status);
    }
}

pub(crate) fn status_key(status: &str) -> Option<&'static str> {
    Some(match status {
        "ready" | "read" => return None,
        "saved" => k::WS_SAVED,
        "verified" => k::WS_VERIFIED,
        "missing" => k::WS_INVALID_PATH,
        "absolute" => k::WS_ABSOLUTE,
        "duplicate" => k::WS_DUPLICATE,
        "changed" => k::WS_PATH_CHANGED,
        "conflict" => k::WS_CONFLICT,
        "pending" | "unknown" => k::WS_UNCERTAIN,
        "failed" => k::WS_SAVE_FAILED,
        "createFailed" => k::WS_CREATE_FAILED,
        "readonly" => k::WS_REGISTRY_READONLY,
        "emptyList" => k::WS_KEEP_MAIN,
        "empty" => k::WS_NO_WORKSPACES,
        "registry" => k::WS_NO_REGISTRY,
        _ => k::WS_NO_ENVIRONMENT,
    })
}
