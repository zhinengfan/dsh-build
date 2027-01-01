use super::sheet_controller::{ListSheetAction, ListSheetController};
use super::*;
use crate::list_input::QueryEditor;
use crate::shortcuts::PageCommand;
use serde::Deserialize;
use std::path::Path;

mod host;
pub(crate) use host::status_key;

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum DirectoryState {
    Available,
    Unavailable,
    Unchecked,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct WorkspaceDirectory {
    pub path: String,
    pub physical: Option<String>,
    pub state: DirectoryState,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Binding {
    Bound,
    Unbound,
    #[default]
    Unknown,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionLocation {
    pub session_id: String,
    pub binding: Binding,
    pub workspace_id: Option<String>,
    pub workspace_name: Option<String>,
    pub main_directory: Option<String>,
    pub start_directory: Option<String>,
    pub working_directory: Option<String>,
}

impl SessionLocation {
    pub(crate) fn owner(&self) -> String {
        match (self.binding, self.workspace_id.as_deref()) {
            (Binding::Bound, Some(id)) => match self.workspace_name.as_deref() {
                Some(name) => format!("{name} · {id}"),
                None => id.to_owned(),
            },
            (Binding::Unbound, _) => tr(k::WS_UNBOUND).to_owned(),
            _ => tr(k::WS_UNKNOWN).to_owned(),
        }
    }
}

/// The selected workspace is independent of the session's direct binding.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceSnapshot {
    pub id: String,
    pub name: String,
    pub environment_id: Option<String>,
    pub revision: Option<String>,
    pub directories: Vec<WorkspaceDirectory>,
    pub affected_session_ids: Vec<String>,
    pub read_only: bool,
    pub unavailable_reason: Option<String>,
    pub processes: Vec<String>,
    #[serde(default)]
    pub terminals_unknown: bool,
    #[serde(default)]
    pub session: SessionLocation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WorkspacePage {
    Directories,
    Details,
    Add,
    Preview,
    Discard,
}

#[derive(Debug)]
pub(crate) struct WorkspacePanel {
    pub(crate) actual: WorkspaceSnapshot,
    pub(crate) draft: Vec<WorkspaceDirectory>,
    pub(crate) cursor: usize,
    pub(crate) page: WorkspacePage,
    pub(crate) input: QueryEditor,
    pub(crate) notice: Option<&'static str>,
    pub(crate) scroll: usize,
    pub(crate) last_scroll: usize,
    pub(crate) discard: bool,
    pub(crate) choices: Vec<String>,
    pub(crate) snapshot_id: u32,
    scope_revision: u32,
    revision: u32,
    pending: Option<&'static str>,
    target: Option<String>,
    outbox: Option<TuiAction>,
    preview_revision: Option<u32>,
}

impl TimelineModel {
    pub fn open_workspace(&mut self, snapshot: WorkspaceSnapshot) -> bool {
        if self.sheet.workspace.is_some()
            || self.sheet.delete.is_some()
            || self.sheet.decision.is_some()
        {
            return false;
        }
        self.close_sheet_help();
        self.sheet.action_row = None;
        self.sheet.workspace = Some(WorkspacePanel {
            draft: snapshot.directories.clone(),
            actual: snapshot,
            cursor: 0,
            page: WorkspacePage::Directories,
            input: QueryEditor::new(),
            notice: None,
            scroll: 0,
            last_scroll: 0,
            discard: false,
            choices: vec![],
            snapshot_id: 0,
            scope_revision: 0,
            revision: 0,
            pending: None,
            target: None,
            outbox: None,
            preview_revision: None,
        });
        self.dirty = true;
        true
    }

    pub(crate) fn handle_workspace_key(&mut self, key: &KeyEvent) {
        let Some(panel) = self.sheet.workspace.as_mut() else {
            return;
        };
        let page = panel.page;
        if panel.key(key) {
            self.close_workspace();
            self.sheet.runtime.guard_transition(key.code);
        } else if (page != panel.page || panel.pending.is_some()) && key.code == KeyCode::Enter {
            self.sheet.runtime.guard_transition(key.code);
        }
    }

    pub(super) fn close_workspace(&mut self) {
        if let Some(panel) = self.sheet.workspace.take()
            && panel.connected()
        {
            self.sheet.workspace_close = Some(panel.action("close", &panel.actual.id, None));
        }
        self.sheet.action_row = None;
        self.sheet.page_click.clear();
    }
}

impl WorkspacePanel {
    pub(crate) fn position(&self) -> (WorkspacePage, usize, usize, bool, QueryEditor) {
        (
            self.page,
            self.cursor,
            self.scroll,
            self.discard,
            self.input.clone(),
        )
    }

    pub(crate) fn changed(&self) -> bool {
        !self
            .actual
            .directories
            .iter()
            .map(|d| &d.path)
            .eq(self.draft.iter().map(|d| &d.path))
    }

    pub(super) fn busy(&self) -> bool {
        self.pending.is_some()
    }

    pub(crate) fn saving(&self) -> bool {
        self.pending == Some("save")
    }

    pub(crate) fn can_open_help(&self) -> bool {
        self.pending.is_none() && (self.page != WorkspacePage::Add || self.input.is_empty())
    }

    pub(crate) fn unavailable_reason(&self) -> Option<&'static str> {
        let selected = self.draft.get(self.cursor)?;
        if self.page != WorkspacePage::Directories {
            return None;
        }
        if self.cursor == 0 {
            Some(k::WS_FIRST_LOCK)
        } else {
            (selected.state == DirectoryState::Unavailable).then_some(k::WS_MISSING_LOCK)
        }
    }

    pub(crate) fn commands(&self) -> Vec<PageCommand> {
        use PageCommand::*;
        if self.pending.is_some() {
            return vec![Back];
        }
        match self.page {
            WorkspacePage::Add => return vec![Stage, Back],
            WorkspacePage::Preview => {
                let mut actions = vec![];
                if self.can_save() {
                    actions.push(TrySave);
                }
                if self.connected() {
                    actions.push(RefreshWorkspace);
                }
                actions.push(Back);
                return actions;
            }
            WorkspacePage::Details | WorkspacePage::Discard => return vec![Back],
            WorkspacePage::Directories => {}
        }
        let mut actions = Vec::new();
        if self.actual.unavailable_reason.is_none() || self.changed() || !self.input.is_empty() {
            actions.push(Add);
        }
        if !actions.is_empty()
            && self.cursor != 0
            && let Some(dir) = self.draft.get(self.cursor)
        {
            actions.push(Remove);
            if dir.state != DirectoryState::Unavailable {
                actions.push(MakePrimary);
            }
        }
        if !self.draft.is_empty() {
            actions.push(Details);
        }
        if self.changed() {
            actions.push(Preview);
        }
        if self.changed() || !self.input.is_empty() {
            actions.push(Discard);
        } else if self.connected() {
            if self.choices.len() > 1
                || self.choices.first().is_some_and(|id| id != &self.actual.id)
            {
                actions.push(NextWorkspace);
            }
            if matches!(
                self.actual.unavailable_reason.as_deref(),
                None | Some("readonly" | "pending")
            ) && self
                .actual
                .directories
                .first()
                .is_some_and(|d| d.state == DirectoryState::Available)
            {
                actions.push(CreateInWorkspace);
            }
        }
        if self.connected() {
            actions.push(RefreshWorkspace);
        }
        actions
    }

    fn show(&mut self, page: WorkspacePage) {
        self.page = page;
        self.notice = None;
        self.preview_revision = None;
        self.scroll = 0;
        self.last_scroll = 0;
        self.discard = false;
    }

    pub(crate) fn invoke(&mut self, command: PageCommand, reverse: bool) {
        if !self.commands().contains(&command) {
            return;
        }
        match command {
            PageCommand::Details => self.show(WorkspacePage::Details),
            PageCommand::Add => self.show(WorkspacePage::Add),
            PageCommand::Stage => self.stage_directory(),
            PageCommand::TrySave if self.connected() => self.request("save", None, None),
            PageCommand::TrySave => self.notice = Some(k::WS_BLOCKED),
            PageCommand::NextWorkspace => {
                let count = self.choices.len();
                let current = self.choices.iter().position(|id| id == &self.actual.id);
                let index = match current {
                    Some(i) if reverse => (i + count - 1) % count,
                    Some(i) => (i + 1) % count,
                    None if reverse => count - 1,
                    None => 0,
                };
                let id = self.choices[index].clone();
                self.scope_revision += 1;
                self.request("read", Some(&id), None);
            }
            PageCommand::RefreshWorkspace
                if self.changed() || self.page == WorkspacePage::Preview =>
            {
                self.preview()
            }
            PageCommand::RefreshWorkspace => self.request("read", None, None),
            PageCommand::CreateInWorkspace => self.request("create", None, None),
            PageCommand::MakePrimary => {
                let selected = self.draft.remove(self.cursor);
                self.draft.insert(0, selected);
                self.cursor = 0;
                self.notice = None;
            }
            PageCommand::Remove => {
                self.draft.remove(self.cursor);
                self.notice = None;
                self.cursor = self.cursor.min(self.draft.len().saturating_sub(1));
            }
            PageCommand::Preview => self.preview(),
            PageCommand::Discard => self.show(WorkspacePage::Discard),
            PageCommand::Back => self.show(WorkspacePage::Directories),
            PageCommand::Scope | PageCommand::ClearFilter => {}
        }
    }

    pub(crate) fn paste(&mut self, text: &str) -> bool {
        if self.pending.is_some()
            || self.page != WorkspacePage::Add
            || text.chars().any(char::is_control)
        {
            return false;
        }
        self.notice = None;
        self.input.insert_paste(text)
    }

    fn stage_directory(&mut self) {
        let path = Path::new(self.input.text());
        if !path.is_absolute() {
            self.notice = Some(k::WS_ABSOLUTE);
        } else if self.draft.iter().any(|d| Path::new(&d.path) == path) {
            self.notice = Some(k::WS_DUPLICATE);
        } else if self.connected() {
            self.request("stage", None, Some(self.input.text().to_owned()));
        } else {
            self.cursor = self.draft.len();
            self.draft.push(WorkspaceDirectory {
                path: self.input.text().to_owned(),
                state: DirectoryState::Unchecked,
                physical: None,
            });
            self.input.clear();
            self.show(WorkspacePage::Directories);
        }
    }

    pub(crate) fn nested(&self) -> bool {
        let roots: std::collections::HashSet<_> = self
            .draft
            .iter()
            .map(|dir| Path::new(dir.physical.as_deref().unwrap_or(&dir.path)))
            .collect();
        roots.iter().any(|path| {
            path.ancestors()
                .skip(1)
                .any(|ancestor| roots.contains(ancestor))
        })
    }

    pub(crate) fn scroll_by(&mut self, delta: isize) {
        if self.page == WorkspacePage::Directories {
            self.cursor = self
                .cursor
                .saturating_add_signed(delta)
                .min(self.draft.len().saturating_sub(1));
        } else {
            self.scroll = self
                .scroll
                .saturating_add_signed(delta)
                .min(self.last_scroll);
        }
    }

    fn edit(&mut self, action: ListSheetAction) {
        match action {
            ListSheetAction::Text(c) => {
                self.input.insert_char(c);
            }
            ListSheetAction::Backspace => {
                self.input.backspace();
            }
            ListSheetAction::Delete => {
                self.input.delete();
            }
            ListSheetAction::Step(-1) => self.input.move_left(),
            ListSheetAction::Step(1) => self.input.move_right(),
            ListSheetAction::Home => self.input.home(),
            ListSheetAction::End => self.input.end(),
            _ => return,
        }
        self.notice = None;
    }

    pub(super) fn accept_discard(&mut self) -> bool {
        if self.discard {
            return true;
        }
        self.show(WorkspacePage::Directories);
        false
    }

    /// Only an explicit discard can close a modified draft.
    fn key(&mut self, key: &KeyEvent) -> bool {
        use WorkspacePage::*;
        let action = ListSheetController::handle_key(key, false);
        if key.kind == KeyEventKind::Release {
            return false;
        }
        if self.saving() {
            if let ListSheetAction::Move(delta) | ListSheetAction::ControlMove(delta) = action {
                self.scroll_by(delta);
            } else if key.kind == KeyEventKind::Press {
                self.notice = Some(k::WS_SAVE_WAIT);
            }
            return false;
        }
        if self.pending.is_some() {
            if action != ListSheetAction::Back || key.kind != KeyEventKind::Press {
                return false;
            }
            self.pending = None;
            self.outbox = None;
            self.target = None;
            self.notice = None;
        }
        if let ListSheetAction::Move(delta) | ListSheetAction::ControlMove(delta) = action
            && self.page != Discard
        {
            self.scroll_by(delta);
            return false;
        }
        if self.page == Add
            && matches!(key.modifiers, KeyModifiers::NONE | KeyModifiers::SHIFT)
            && !matches!(action, ListSheetAction::Back | ListSheetAction::Confirm)
        {
            self.edit(action);
            return false;
        }
        if key.kind != KeyEventKind::Press || !key.modifiers.is_empty() {
            return false;
        }
        match (self.page, action) {
            (Directories, ListSheetAction::Back) if !self.changed() && self.input.is_empty() => {
                return true;
            }
            (Directories, ListSheetAction::Back) => self.show(Discard),
            (_, ListSheetAction::Back) => self.show(Directories),
            (Directories, ListSheetAction::Confirm) if !self.draft.is_empty() => self.show(Details),
            (Add, ListSheetAction::Confirm) => self.invoke(PageCommand::Stage, false),
            (Preview, ListSheetAction::Confirm) => self.invoke(PageCommand::TrySave, false),
            (Discard, ListSheetAction::Move(delta) | ListSheetAction::Step(delta)) => {
                self.discard = delta > 0
            }
            (Discard, ListSheetAction::Confirm) => return self.accept_discard(),
            _ => {}
        }
        false
    }
}
