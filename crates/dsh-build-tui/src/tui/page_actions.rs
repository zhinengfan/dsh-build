use super::modal_sheet::{ModalLayer, PageClick};
use super::sheet_controller::{ListSheetAction, ListSheetController};
use super::ui_runtime::UiIntent;
use super::workspace::WorkspacePage;
use super::*;
use crate::shortcuts::{PageCommand, ShortcutRegistry};
use crossterm::event::MouseEventKind;

impl TimelineModel {
    fn moves_to_actions(&self, sheet: ModalLayer, action: ListSheetAction) -> bool {
        let right = action == ListSheetAction::Step(1);
        let down = matches!(
            action,
            ListSheetAction::Move(1) | ListSheetAction::ControlMove(1)
        );
        if !right && !down {
            return false;
        }
        match sheet {
            ModalLayer::Model => self.model_picker().is_some_and(|p| {
                p.details.is_none()
                    && p.pending_pick.is_none()
                    && (right && !p.filter_focused
                        || down && p.cursor.cursor() + 1 >= p.stage_rows())
            }),
            ModalLayer::Workspace => self.sheet.workspace.as_ref().is_some_and(|w| {
                w.page == WorkspacePage::Directories && (right || w.cursor + 1 >= w.draft.len())
            }),
            _ => false,
        }
    }

    pub(crate) fn toggle_page_actions(&mut self, sheet: ModalLayer) {
        self.sheet.page_click.clear();
        if sheet == ModalLayer::Model
            && let Some(picker) = self.model_picker_mut()
        {
            picker.cancel_click();
        }
        if let Some(prompt) = &mut self.sheet.delete {
            prompt.reset();
        }
        if let Some(panel) = &mut self.sheet.workspace {
            panel.discard = false;
        }
        self.sheet.action_index = 0;
        if self.sheet.help == Some(sheet) {
            self.close_sheet_help();
        } else {
            self.open_sheet_help(sheet);
        }
    }

    fn invoke_page_command(&mut self, sheet: ModalLayer, command: PageCommand, reverse: bool) {
        self.close_sheet_help();
        self.sheet.action_row = None;
        match sheet {
            ModalLayer::Model => {
                if let Some(p) = self.model_picker_mut() {
                    match command {
                        PageCommand::Details => p.open_details(),
                        PageCommand::Scope => p.toggle_scope(),
                        PageCommand::ClearFilter => p.clear_filter(),
                        _ => {}
                    }
                }
            }
            ModalLayer::Workspace => {
                if let Some(panel) = &mut self.sheet.workspace {
                    panel.invoke(command, reverse);
                }
            }
            _ => {}
        }
    }

    pub(super) fn handle_page_key(&mut self, sheet: ModalLayer, key: &KeyEvent) -> bool {
        self.sheet.page_click.clear();
        if (sheet == ModalLayer::DeleteSession && !self.sheet_can_open_help(sheet))
            || (sheet == ModalLayer::Model
                && self.model_picker().is_some_and(|picker| {
                    picker.conflict.is_some() || picker.pending_pick.is_some()
                }))
            || (sheet == ModalLayer::Workspace
                && self
                    .sheet
                    .workspace
                    .as_ref()
                    .is_some_and(|panel| panel.busy()))
        {
            return false;
        }
        let menu = self.sheet.help == Some(sheet);
        let row = self.sheet.action_row == Some(sheet);
        let question = key.code == KeyCode::Char('?')
            && matches!(key.modifiers, KeyModifiers::NONE | KeyModifiers::SHIFT)
            && (menu || row || self.sheet_can_open_help(sheet));
        let shortcut =
            key.modifiers == KeyModifiers::CONTROL && matches!(key.code, KeyCode::Char('.' | 'l'));
        if question || shortcut {
            if key.kind == KeyEventKind::Press {
                self.toggle_page_actions(sheet);
            }
            return true;
        }

        if key.kind == KeyEventKind::Release
            || key.kind == KeyEventKind::Repeat && matches!(key.code, KeyCode::Enter | KeyCode::Esc)
        {
            return true;
        }
        let action = ListSheetController::handle_key(key, false);
        if (menu || sheet == ModalLayer::Workspace && !row)
            && key.kind == KeyEventKind::Press
            && let Some(command) = ShortcutRegistry::page(self, sheet)
                .into_iter()
                .find(|c| c.matches(key))
        {
            let reverse =
                key.code == KeyCode::BackTab || key.modifiers.contains(KeyModifiers::SHIFT);
            self.invoke_page_command(sheet, command, reverse);
            return true;
        }
        if menu {
            let commands = ShortcutRegistry::page(self, sheet);
            match action {
                ListSheetAction::Back if key.kind == KeyEventKind::Press => {
                    self.toggle_page_actions(sheet)
                }
                ListSheetAction::Confirm if key.modifiers.is_empty() => {
                    self.sheet.runtime.guard_transition(key.code);
                    if let Some(&cmd) = commands.get(self.sheet.action_index) {
                        self.invoke_page_command(sheet, cmd, false);
                    } else {
                        self.toggle_page_actions(sheet);
                    }
                }
                _ if Self::result_detail_key(key) && sheet != ModalLayer::DeleteSession => {
                    self.open_result_reader(ResultHelpSource::Sheet(sheet));
                }
                ListSheetAction::Move(delta) | ListSheetAction::ControlMove(delta) => {
                    self.sheet.action_index = self
                        .sheet
                        .action_index
                        .saturating_add_signed(delta)
                        .min(commands.len().saturating_sub(1));
                }
                _ => {}
            }
            return true;
        }
        if row {
            match action {
                ListSheetAction::Confirm if key.modifiers.is_empty() => {
                    self.sheet.runtime.guard_transition(key.code);
                    self.toggle_page_actions(sheet)
                }
                ListSheetAction::Back
                | ListSheetAction::Step(-1)
                | ListSheetAction::Move(-1)
                | ListSheetAction::ControlMove(-1) => self.sheet.action_row = None,
                _ => {}
            }
            return true;
        }
        if self.moves_to_actions(sheet, action) {
            self.sheet.action_row = Some(sheet);
            return true;
        }
        false
    }

    pub(super) fn handle_page_mouse(&mut self, mouse: &MouseEvent, sheet: ModalLayer) {
        if sheet == ModalLayer::Workspace
            && self
                .sheet
                .workspace
                .as_ref()
                .is_some_and(|panel| panel.busy())
        {
            return;
        }
        let Some(intent) = self.sheet_pointer(mouse, sheet) else {
            if matches!(mouse.kind, MouseEventKind::Down(_)) {
                self.sheet.page_click.clear();
            }
            return;
        };
        let menu = self.sheet.help == Some(sheet);
        match intent {
            UiIntent::Help => self.toggle_page_actions(sheet),
            UiIntent::PageAction(command) if menu => {
                if let Some(index) = ShortcutRegistry::page(self, sheet)
                    .iter()
                    .position(|&c| c == command)
                {
                    self.sheet.action_index = index;
                    if self
                        .sheet
                        .page_click
                        .click(PageClick::Action(sheet, command))
                    {
                        self.invoke_page_command(sheet, command, false);
                    }
                }
            }
            UiIntent::Scroll(delta) if menu => {
                self.sheet.page_click.clear();
                self.sheet.action_index = self
                    .sheet
                    .action_index
                    .saturating_add_signed(delta)
                    .min(ShortcutRegistry::page(self, sheet).len().saturating_sub(1));
            }
            UiIntent::DeleteChoice(choice) if !menu => {
                if let Some(prompt) = &mut self.sheet.delete
                    && prompt.visible
                {
                    prompt.select(choice);
                }
            }
            UiIntent::DiscardChoice(discard) if !menu => {
                if let Some(w) = &mut self.sheet.workspace
                    && w.page == WorkspacePage::Discard
                {
                    w.discard = discard;
                    if self.sheet.page_click.click(PageClick::Discard(discard))
                        && w.accept_discard()
                    {
                        self.close_workspace();
                    }
                }
            }
            UiIntent::Directory(path) if !menu => {
                if let Some(w) = &mut self.sheet.workspace
                    && w.page == WorkspacePage::Directories
                    && let Some(index) = w.draft.iter().position(|d| d.path == path)
                {
                    self.sheet.action_row = None;
                    w.cursor = index;
                }
            }
            UiIntent::Scroll(delta) => {
                self.sheet.page_click.clear();
                if let Some(w) = &mut self.sheet.workspace {
                    self.sheet.action_row = None;
                    w.scroll_by(delta);
                }
            }
            _ => self.sheet.page_click.clear(),
        }
    }
}
