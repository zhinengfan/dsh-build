use super::sheet_controller::{ListSheetAction, ListSheetController};
use super::*;
use crate::list_input::QueryEditor;
use crate::shortcuts::PageCommand;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirectoryState {
    Available,
    Unavailable,
    Unchecked,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceDirectory {
    pub path: String,
    pub state: DirectoryState,
}

/// The first entry is the main directory. Process names are informational.
#[derive(Debug)]
pub struct WorkspaceSnapshot {
    pub id: String,
    pub name: String,
    pub directories: Vec<WorkspaceDirectory>,
    pub start_directory: Option<String>,
    pub working_directory: Option<String>,
    pub read_only: bool,
    pub processes: Vec<String>,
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
}

impl TimelineModel {
    pub fn open_workspace(&mut self, snapshot: WorkspaceSnapshot) -> bool {
        if self.sheet.workspace.is_some() || self.sheet.delete.is_some() {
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
        } else if page != panel.page && key.code == KeyCode::Enter {
            self.sheet.runtime.guard_transition(key.code);
        }
    }

    pub(super) fn close_workspace(&mut self) {
        self.sheet.workspace = None;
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
        self.actual.directories != self.draft
    }

    pub(crate) fn can_open_help(&self) -> bool {
        self.page != WorkspacePage::Add || self.input.is_empty()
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
        match self.page {
            WorkspacePage::Add => return vec![Stage, Back],
            WorkspacePage::Preview => return vec![TrySave, Back],
            WorkspacePage::Details | WorkspacePage::Discard => return vec![Back],
            WorkspacePage::Directories => {}
        }
        let mut actions = vec![Add];
        if self.cursor != 0
            && let Some(dir) = self.draft.get(self.cursor)
        {
            actions.push(Remove);
            if dir.state != DirectoryState::Unavailable {
                actions.push(MakePrimary);
            }
        }
        actions.push(Details);
        if self.changed() {
            actions.push(Preview);
        }
        if self.changed() || !self.input.is_empty() {
            actions.push(Discard);
        }
        actions
    }

    fn show(&mut self, page: WorkspacePage) {
        self.page = page;
        self.notice = None;
        self.scroll = 0;
        self.last_scroll = 0;
        self.discard = false;
    }

    pub(crate) fn invoke(&mut self, command: PageCommand) {
        if !self.commands().contains(&command) {
            return;
        }
        match command {
            PageCommand::Details => self.show(WorkspacePage::Details),
            PageCommand::Add => self.show(WorkspacePage::Add),
            PageCommand::Stage => self.stage_directory(),
            PageCommand::TrySave => self.notice = Some(k::WS_BLOCKED),
            PageCommand::MakePrimary => {
                let selected = self.draft.remove(self.cursor);
                self.draft.insert(0, selected);
                self.cursor = 0;
            }
            PageCommand::Remove => {
                self.draft.remove(self.cursor);
                self.cursor = self.cursor.min(self.draft.len().saturating_sub(1));
            }
            PageCommand::Preview => self.show(WorkspacePage::Preview),
            PageCommand::Discard => self.show(WorkspacePage::Discard),
            PageCommand::Scope | PageCommand::ClearFilter | PageCommand::Back => {}
        }
    }

    pub(crate) fn paste(&mut self, text: &str) -> bool {
        if self.page != WorkspacePage::Add || text.chars().any(char::is_control) {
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
        } else {
            self.cursor = self.draft.len();
            self.draft.push(WorkspaceDirectory {
                path: self.input.text().to_owned(),
                state: DirectoryState::Unchecked,
            });
            self.input.clear();
            self.show(WorkspacePage::Directories);
        }
    }

    pub(crate) fn nested(&self) -> bool {
        self.draft.iter().any(|a| {
            self.draft
                .iter()
                .any(|b| a.path != b.path && Path::new(&a.path).starts_with(&b.path))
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
            (Directories, ListSheetAction::Confirm) => self.show(Details),
            (Add, ListSheetAction::Confirm) => self.invoke(PageCommand::Stage),
            (Preview, ListSheetAction::Confirm) => self.invoke(PageCommand::TrySave),
            (Discard, ListSheetAction::Move(delta) | ListSheetAction::Step(delta)) => {
                self.discard = delta > 0
            }
            (Discard, ListSheetAction::Confirm) => return self.accept_discard(),
            _ => {}
        }
        false
    }
}
