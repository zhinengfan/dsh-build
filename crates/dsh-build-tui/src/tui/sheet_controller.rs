//! Keyboard commands shared by ListSheet, FormSheet, and DocDialog.

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use crate::list_input::ListViewport;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ListSheetAction {
    Move(isize),
    ControlMove(isize),
    Page(isize),
    Home,
    End,
    SwitchTab(isize),
    Step(isize),
    Confirm,
    Back,
    Backspace,
    Delete,
    Text(char),
    None,
}

pub(crate) struct ListSheetController;

impl ListSheetController {
    /// Browse-only lists can opt into j/k movement. Searchable lists receive
    /// those keys as text and decide when to edit their query.
    pub(crate) fn handle_key(key: &KeyEvent, vim_movement: bool) -> ListSheetAction {
        if key.kind == KeyEventKind::Release {
            return ListSheetAction::None;
        }
        match key.code {
            KeyCode::Up => ListSheetAction::Move(-1),
            KeyCode::Down => ListSheetAction::Move(1),
            KeyCode::Char('k') if vim_movement => ListSheetAction::Move(-1),
            KeyCode::Char('j') if vim_movement => ListSheetAction::Move(1),
            KeyCode::Char('p') if key.modifiers == KeyModifiers::CONTROL => {
                ListSheetAction::ControlMove(-1)
            }
            KeyCode::Char('n') if key.modifiers == KeyModifiers::CONTROL => {
                ListSheetAction::ControlMove(1)
            }
            KeyCode::PageUp => ListSheetAction::Page(-1),
            KeyCode::PageDown => ListSheetAction::Page(1),
            KeyCode::Home => ListSheetAction::Home,
            KeyCode::End => ListSheetAction::End,
            KeyCode::BackTab => ListSheetAction::SwitchTab(-1),
            KeyCode::Tab if key.modifiers.contains(KeyModifiers::SHIFT) => {
                ListSheetAction::SwitchTab(-1)
            }
            KeyCode::Tab => ListSheetAction::SwitchTab(1),
            KeyCode::Left => ListSheetAction::Step(-1),
            KeyCode::Right => ListSheetAction::Step(1),
            // Enter can open a second layer that also uses Enter.
            KeyCode::Enter if key.kind == KeyEventKind::Press => ListSheetAction::Confirm,
            KeyCode::Esc => ListSheetAction::Back,
            KeyCode::Backspace => ListSheetAction::Backspace,
            KeyCode::Delete => ListSheetAction::Delete,
            KeyCode::Char(ch) if !ch.is_control() => ListSheetAction::Text(ch),
            _ => ListSheetAction::None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FormSheetAction {
    Move(isize),
    Page(isize),
    Home,
    End,
    SwitchTab(isize),
    Step(isize),
    ToggleOrConfirm,
    EnterSearch,
    SearchChar(char),
    SearchBackspace,
    SearchClear,
    ExitSearch,
    Close,
    None,
}

pub(crate) struct FormSheetController;

impl FormSheetController {
    pub(crate) fn handle_key(key: &KeyEvent, in_search: bool, has_filter: bool) -> FormSheetAction {
        if key.kind == KeyEventKind::Release
            || (key.kind == KeyEventKind::Repeat
                && matches!(key.code, KeyCode::Enter | KeyCode::Char(' ') | KeyCode::Esc))
        {
            return FormSheetAction::None;
        }
        match key.code {
            KeyCode::Esc if key.modifiers.is_empty() => {
                if in_search {
                    FormSheetAction::ExitSearch
                } else if has_filter {
                    FormSheetAction::SearchClear
                } else {
                    FormSheetAction::Close
                }
            }
            KeyCode::Tab if key.modifiers.is_empty() && !in_search => FormSheetAction::SwitchTab(1),
            KeyCode::BackTab | KeyCode::Tab
                if !in_search && key.modifiers == KeyModifiers::SHIFT =>
            {
                FormSheetAction::SwitchTab(-1)
            }
            KeyCode::BackTab if !in_search && key.modifiers.is_empty() => {
                FormSheetAction::SwitchTab(-1)
            }
            KeyCode::Char('/') if key.modifiers.is_empty() && !in_search => {
                FormSheetAction::EnterSearch
            }
            KeyCode::Up if key.modifiers.is_empty() => FormSheetAction::Move(-1),
            KeyCode::Down if key.modifiers.is_empty() => FormSheetAction::Move(1),
            KeyCode::Char('p') if key.modifiers == KeyModifiers::CONTROL => {
                FormSheetAction::Move(-1)
            }
            KeyCode::Char('n') if key.modifiers == KeyModifiers::CONTROL => {
                FormSheetAction::Move(1)
            }
            KeyCode::PageUp => FormSheetAction::Page(-1),
            KeyCode::PageDown => FormSheetAction::Page(1),
            KeyCode::Home => FormSheetAction::Home,
            KeyCode::End => FormSheetAction::End,
            KeyCode::Left if key.modifiers.is_empty() && !in_search => FormSheetAction::Step(-1),
            KeyCode::Right if key.modifiers.is_empty() && !in_search => FormSheetAction::Step(1),
            // Both Space and Enter toggle boolean fields / confirm action fields.
            KeyCode::Enter if key.modifiers.is_empty() => FormSheetAction::ToggleOrConfirm,
            KeyCode::Char(' ') if key.modifiers.is_empty() && !in_search => {
                FormSheetAction::ToggleOrConfirm
            }
            KeyCode::Backspace if in_search => FormSheetAction::SearchBackspace,
            KeyCode::Char(c)
                if in_search
                    && (key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT) =>
            {
                FormSheetAction::SearchChar(c)
            }
            _ => FormSheetAction::None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DocDialogAction {
    Line(isize),
    Page(isize),
    HalfPage(isize),
    Home,
    End,
    Back,
    Quit,
    Copy { whole: bool },
    Confirm,
    None,
}

impl DocDialogAction {
    pub(crate) fn scroll_delta(self, page: usize) -> Option<isize> {
        match self {
            Self::Line(delta) => Some(delta),
            Self::Page(direction) => Some(direction * page as isize),
            Self::HalfPage(direction) => Some(direction * (page / 2).max(1) as isize),
            _ => None,
        }
    }

    pub(crate) fn scroll_viewport(self, viewport: &mut ListViewport, page: usize, total: usize) {
        match self {
            Self::Home => viewport.scroll_to(0, total),
            Self::End => viewport.scroll_to(total.saturating_sub(1), total),
            _ => {
                if let Some(delta) = self.scroll_delta(page) {
                    viewport.wheel(delta, total);
                }
            }
        }
    }
}

pub(crate) struct DocDialogController;

impl DocDialogController {
    pub(crate) fn handle_key(key: &KeyEvent, vim_movement: bool) -> DocDialogAction {
        match ListSheetController::handle_key(key, vim_movement) {
            ListSheetAction::Move(delta) => DocDialogAction::Line(delta),
            ListSheetAction::Page(delta) => DocDialogAction::Page(delta),
            ListSheetAction::Home => DocDialogAction::Home,
            ListSheetAction::End => DocDialogAction::End,
            ListSheetAction::Back => DocDialogAction::Back,
            ListSheetAction::Confirm => DocDialogAction::Confirm,
            ListSheetAction::Text('q') if key.modifiers.is_empty() => DocDialogAction::Quit,
            ListSheetAction::Text(c @ ('y' | 'Y'))
                if key.kind == KeyEventKind::Press
                    && matches!(key.modifiers, KeyModifiers::NONE | KeyModifiers::SHIFT) =>
            {
                DocDialogAction::Copy { whole: c == 'Y' }
            }
            ListSheetAction::Text('u') if key.modifiers == KeyModifiers::CONTROL => {
                DocDialogAction::HalfPage(-1)
            }
            ListSheetAction::Text('d') if key.modifiers == KeyModifiers::CONTROL => {
                DocDialogAction::HalfPage(1)
            }
            _ => DocDialogAction::None,
        }
    }
}
