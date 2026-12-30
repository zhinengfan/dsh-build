use super::sheet_controller::{DocDialogAction, DocDialogController};
use super::ui_runtime::{UiIntent, UiRuntime};
use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ModalLayer {
    Config,
    Settings,
    Model,
    Auxiliary,
    Workspace,
    DeleteSession,
    Diff,
    Preset,
    Login,
    Resume,
    Rewind,
    Jump,
    Permission,
    Team,
    /// `/todo` opens the same list in both screen modes.
    Todo,
    /// `/usage` is a read-only ModalSheet: `?` expands its (short) key list.
    Usage,
    Diagnostics,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum PageClick {
    Action(ModalLayer, crate::shortcuts::PageCommand),
    Discard(bool),
}

#[derive(Debug, Default)]
pub(crate) struct SheetState {
    pub(crate) help: Option<ModalLayer>,
    pub(crate) action_row: Option<ModalLayer>,
    pub(crate) action_index: usize,
    pub(super) page_click: crate::list_input::ClickTracker<PageClick>,
    pub(crate) workspace: Option<super::workspace::WorkspacePanel>,
    pub(crate) auxiliary: Option<super::auxiliary::Panel>,
    pub(super) auxiliary_snapshot: u32,
    pub(super) workspace_snapshot: u32,
    pub(super) workspace_close: Option<TuiAction>,
    pub(crate) delete: Option<super::session_delete::DeletePrompt>,
    pub(crate) decision: Option<(String, super::DeleteDecision)>,
    pub(crate) panel: Rect,
    pub(crate) layout: crate::render::sheet::SheetFrameLayout,
    pub(crate) more: Rect,
    pub(crate) tabs: Vec<Rect>,
    pub(crate) runtime: UiRuntime,
    pub(crate) todo_body: Rect,
    pub(crate) help_scroll: usize,
    pub(crate) help_last: usize,
    pub(crate) help_page: usize,
    pub(crate) usage_body: Rect,
    pub(crate) help_hover: bool,
    pub(crate) search_cursor: Option<Position>,
}

impl SheetState {
    pub(crate) fn scroll_help(&mut self, delta: isize) {
        self.help_scroll = self
            .help_scroll
            .saturating_add_signed(delta)
            .min(self.help_last);
    }
}

impl TimelineModel {
    pub(crate) fn sheet_to_render(&self) -> Option<ModalLayer> {
        use ModalLayer::*;
        if self.sheet.delete.is_some() {
            Some(DeleteSession)
        } else if self.sheet.workspace.is_some() {
            Some(Workspace)
        } else if (self.mcp.is_some() || self.doctor.is_some())
            && self.presentation.viewer().is_none()
        {
            Some(Diagnostics)
        } else if self.config_picker_open() {
            Some(Config)
        } else if self.rewind_picker_open() {
            Some(Rewind)
        } else if self.resume_picker_open() {
            Some(Resume)
        } else if self.usage_open() {
            Some(Usage)
        } else if self.jump_picker_open() {
            Some(Jump)
        } else if self.diff_picker.is_some() {
            Some(Diff)
        } else if self.preset_picker.is_some() {
            Some(Preset)
        } else if self.is_model_picker_open() {
            Some(Model)
        } else if self.sheet.auxiliary.is_some() {
            Some(Auxiliary)
        } else if self.settings_picker_open() {
            Some(Settings)
        } else if self.is_permission_picker_open() {
            Some(Permission)
        } else if self.login_open() {
            Some(Login)
        } else if self
            .team_panel
            .as_ref()
            .is_some_and(|panel| panel.is_open())
            && !self.card_keyboard()
            && self.presentation.viewer().is_none()
            && !self.transcript_open()
        {
            Some(Team)
        } else if self.todo_sheet_open() && self.presentation.viewer().is_none() {
            Some(Todo)
        } else {
            None
        }
    }

    pub(crate) fn scoped_help_open(&self) -> bool {
        self.sheet
            .help
            .is_some_and(|sheet| self.keyboard_sheet() == Some(sheet))
    }

    pub(crate) fn keyboard_sheet(&self) -> Option<ModalLayer> {
        self.sheet_to_render()
            .filter(|layer| *layer != ModalLayer::Todo || self.todo_focused())
    }

    pub(crate) fn keyboard_surface(&self) -> super::ui_runtime::UiSurface {
        use super::ui_runtime::UiSurface;

        if self.result_reader_open()
            || self.presentation().viewer().is_some_and(|v| v.detached)
            || self.presentation().viewer_search_input_open() && !self.card_keyboard()
        {
            UiSurface::Reader
        } else if let Some(sheet) = self.keyboard_sheet() {
            UiSurface::Sheet(sheet)
        } else if self.shortcuts_open() {
            UiSurface::Shortcuts
        } else if self.card_keyboard() {
            UiSurface::Card
        } else if self.transcript_open() {
            UiSurface::Transcript
        } else if self.presentation().viewer().is_some() {
            UiSurface::Reader
        } else {
            UiSurface::Workspace
        }
    }

    pub(crate) fn handle_sheet_help_key(&mut self, sheet: ModalLayer, key: &KeyEvent) -> bool {
        if matches!(
            sheet,
            ModalLayer::Model | ModalLayer::Workspace | ModalLayer::DeleteSession
        ) {
            return self.handle_page_key(sheet, key);
        }
        let question = key.code == KeyCode::Char('?')
            && matches!(key.modifiers, KeyModifiers::NONE | KeyModifiers::SHIFT);
        if !self.sheet_can_open_help(sheet) {
            let dismissing_team_help = sheet == ModalLayer::Team && self.sheet.help == Some(sheet);
            self.close_sheet_help();
            self.dirty |= dismissing_team_help;
            return dismissing_team_help;
        }
        if self.sheet.help == Some(sheet) {
            let action = DocDialogController::handle_key(key, false);
            if question || action == DocDialogAction::Back {
                self.close_sheet_help();
            } else if Self::result_detail_key(key) {
                self.open_result_reader(ResultHelpSource::Sheet(sheet));
            } else if let Some(delta) = action.scroll_delta(self.sheet.help_page) {
                self.sheet.scroll_help(delta);
            }
        } else if question {
            self.toggle_sheet_help(sheet);
        } else {
            return false;
        }
        self.dirty = true;
        true
    }

    pub(crate) fn sheet_can_open_help(&self, sheet: ModalLayer) -> bool {
        match sheet {
            ModalLayer::Settings => self
                .settings_picker()
                .is_some_and(|picker| picker.details.is_some() || picker.filter.is_empty()),
            ModalLayer::Workspace => self
                .sheet
                .workspace
                .as_ref()
                .is_some_and(|panel| panel.can_open_help()),
            ModalLayer::DeleteSession => self.sheet.delete.as_ref().is_some_and(|p| p.confirming()),
            ModalLayer::Auxiliary => self
                .sheet
                .auxiliary
                .as_ref()
                .is_some_and(|panel| panel.can_open_help()),
            ModalLayer::Model => self.model_picker().is_some_and(|picker| {
                picker.pending_pick.is_none()
                    && (picker.details.is_some() || picker.filter.is_empty())
            }),
            ModalLayer::Login => self.login().is_some_and(|picker| {
                use crate::login_picker::LoginPhase;
                match picker.phase {
                    LoginPhase::Listing => picker.details.is_some() || picker.filter.is_empty(),
                    LoginPhase::WaitingBrowser => true,
                    LoginPhase::Completing => picker.can_cancel_completion,
                    _ => false,
                }
            }),
            ModalLayer::Preset => self
                .preset_picker
                .as_ref()
                .is_some_and(|picker| !picker.saving()),
            ModalLayer::Config => self.config_picker_open(),
            ModalLayer::Resume => self
                .resume_picker()
                .is_some_and(|picker| picker.can_open_help()),
            ModalLayer::Team => self
                .team_panel
                .as_ref()
                .is_some_and(|panel| panel.can_open_help()),
            // The literal `?` rule: an empty search/filter box expands the
            // help; non-empty text records a literal question mark.
            ModalLayer::Todo => self
                .presentation
                .todo()
                .is_open()
                .then(|| self.presentation.todo().query().is_empty())
                .unwrap_or(false),
            // Read-only browse sheet: `?` always expands the key list.
            ModalLayer::Usage => true,
            ModalLayer::Diagnostics
            | ModalLayer::Diff
            | ModalLayer::Rewind
            | ModalLayer::Jump
            | ModalLayer::Permission => false,
        }
    }

    pub(crate) fn toggle_sheet_help(&mut self, sheet: ModalLayer) {
        if self.sheet.help == Some(sheet) {
            self.close_sheet_help();
        } else if self.sheet_can_open_help(sheet) {
            self.open_sheet_help(sheet);
        }
    }

    pub(super) fn open_sheet_help(&mut self, sheet: ModalLayer) {
        self.capture_result_for_help(ResultHelpSource::Sheet(sheet));
        self.sheet.help = Some(sheet);
        self.sheet.help_scroll = 0;
    }

    pub(crate) fn close_sheet_help(&mut self) {
        if let Some(sheet) = self.sheet.help.take() {
            self.sheet.page_click.clear();
            self.clear_result_help(ResultHelpSource::Sheet(sheet));
        }
    }

    pub(crate) fn sheet_pointer(
        &mut self,
        mouse: &MouseEvent,
        sheet: ModalLayer,
    ) -> Option<UiIntent> {
        self.dirty = true;
        if self.sheet_to_render() != Some(sheet) {
            return None;
        }
        if self.sheet.runtime.surface != crate::tui::ui_runtime::UiSurface::Sheet(sheet)
            || self.selection_modal_hidden()
        {
            return None;
        }
        let intent = self.sheet.runtime.mouse(*mouse);
        if mouse.kind == crossterm::event::MouseEventKind::Moved {
            self.sheet.help_hover = matches!(intent, Some(UiIntent::HelpHover));
        }
        let intent = intent?;
        if matches!(intent, UiIntent::HelpHover) {
            return None;
        }
        Some(intent)
    }

    pub(crate) fn handle_config_mouse(&mut self, mouse: &MouseEvent) -> Vec<TuiAction> {
        let Some(intent) = self.sheet_pointer(mouse, ModalLayer::Config) else {
            return Vec::new();
        };
        use super::sheet_controller::FormSheetAction;

        let help = self.sheet.help == Some(ModalLayer::Config);
        let picker = self.config_picker_mut().expect("config sheet is open");
        let mut action = None;
        match intent {
            UiIntent::ConfigScope(id) => {
                if let Some(index) = picker.scopes.iter().position(|scope| *scope == id) {
                    picker.select_scope(index);
                }
            }
            UiIntent::ConfigItem(id, toggle) => {
                if picker.select_item(&id) && toggle {
                    action = picker.edit(FormSheetAction::ToggleOrConfirm);
                }
            }
            UiIntent::ConfigPreset(reverse) => {
                picker.select_row(0);
                if let Some(reverse) = reverse {
                    action = picker.edit(FormSheetAction::Step(if reverse { -1 } else { 1 }));
                }
            }
            UiIntent::Scroll(delta) if help => self.sheet.scroll_help(delta),
            UiIntent::Scroll(delta) => picker.scroll_viewport(delta),
            UiIntent::Help => {
                self.toggle_sheet_help(ModalLayer::Config);
            }
            UiIntent::Dismiss if !help => picker.closed = true,
            _ => {}
        }
        let actions = action
            .map(|edit| self.save_config_edit(edit))
            .into_iter()
            .collect();
        if self.config_picker().is_some_and(|picker| picker.closed) {
            self.close_config_picker();
        } else {
            self.sync_picker_preview();
        }
        actions
    }

    pub(crate) fn handle_sheet_mouse(&mut self, mouse: &MouseEvent) -> Option<Vec<TuiAction>> {
        let super::ui_runtime::UiSurface::Sheet(sheet) = self.sheet.runtime.surface else {
            return None;
        };
        if matches!(sheet, ModalLayer::Workspace | ModalLayer::DeleteSession)
            || sheet == ModalLayer::Model && self.sheet.help == Some(sheet)
        {
            self.handle_page_mouse(mouse, sheet);
            return Some(Vec::new());
        }
        if matches!(
            mouse.kind,
            crossterm::event::MouseEventKind::ScrollUp
                | crossterm::event::MouseEventKind::ScrollDown
        ) && !self.selection_modal_hidden()
            && self.sheet.help != Some(sheet)
            && self.sheet.runtime.panel_rect.is_some_and(|r| {
                r.contains(ratatui::layout::Position::new(mouse.column, mouse.row))
            })
        {
            let key = KeyEvent::new(
                if mouse.kind == crossterm::event::MouseEventKind::ScrollUp {
                    KeyCode::Up
                } else {
                    KeyCode::Down
                },
                KeyModifiers::NONE,
            );
            let actions = match sheet {
                ModalLayer::Diagnostics => self.diagnostic_key(&key),
                ModalLayer::Config => handle_config_picker_key(&key, self),
                ModalLayer::Rewind => handle_rewind_picker_key(&key, self),
                ModalLayer::Resume => handle_resume_picker_key(&key, self),
                ModalLayer::Diff => self.diff_key(&key),
                ModalLayer::Preset => handle_preset_picker_key(&key, self).into_iter().collect(),
                ModalLayer::Settings => handle_settings_picker_key(&key, self),
                ModalLayer::Model => handle_model_picker_key(&key, self),
                ModalLayer::Auxiliary => self.auxiliary_key(&key),
                ModalLayer::Permission => handle_permission_picker_key(&key, self),
                ModalLayer::Workspace
                | ModalLayer::DeleteSession
                | ModalLayer::Usage
                | ModalLayer::Todo
                | ModalLayer::Jump
                | ModalLayer::Team
                | ModalLayer::Login => Vec::new(),
            };
            if !matches!(
                sheet,
                ModalLayer::Usage | ModalLayer::Todo | ModalLayer::Team | ModalLayer::Login
            ) {
                self.dirty = true;
                return Some(actions);
            }
        }
        let feedback = watch_feedback(self, self.sheet.runtime.surface);
        let actions = match sheet {
            ModalLayer::Diagnostics => self.diagnostic_mouse(mouse),
            ModalLayer::Config => self.handle_config_mouse(mouse),
            ModalLayer::Settings => handle_settings_picker_mouse(mouse, self),
            ModalLayer::Resume => handle_resume_picker_mouse(mouse, self),
            ModalLayer::Model => handle_model_picker_mouse(mouse, self),
            ModalLayer::Auxiliary => self.auxiliary_mouse(mouse),
            ModalLayer::Login => handle_login_picker_mouse(mouse, self),
            ModalLayer::Rewind => handle_rewind_picker_mouse(mouse, self),
            ModalLayer::Diff => {
                let intent = self.sheet_pointer(mouse, sheet);
                match intent {
                    Some(UiIntent::Dismiss) => self.close_diff(),
                    Some(UiIntent::Search) => {
                        if let Some(picker) = self.diff_picker.as_mut() {
                            picker.focus_search();
                        }
                        Vec::new()
                    }
                    _ if mouse.kind
                        == crossterm::event::MouseEventKind::Down(
                            crossterm::event::MouseButton::Left,
                        )
                        && !self.selection_modal_hidden()
                        && let Some(offset) =
                            self.sheet.layout.row_rects.iter().position(|r| {
                                r.contains(Position::new(mouse.column, mouse.row))
                            })
                        && let Some(picker) = self.diff_picker.as_mut() =>
                    {
                        picker.select_visible(offset)
                    }
                    _ => Vec::new(),
                }
            }
            ModalLayer::Preset => handle_preset_picker_mouse(mouse, self)
                .into_iter()
                .collect(),
            ModalLayer::Usage | ModalLayer::Todo => {
                self.handle_browse_sheet_mouse(mouse, sheet);
                Vec::new()
            }
            ModalLayer::Jump | ModalLayer::Permission => {
                self.handle_local_picker_mouse(mouse, sheet);
                Vec::new()
            }
            ModalLayer::Team | ModalLayer::Workspace | ModalLayer::DeleteSession => return None,
        };
        if let Some((shown, changed)) = feedback
            && (!actions.is_empty() || changed(self))
        {
            self.dismiss_toast_after(Some(shown));
        }
        Some(actions)
    }

    fn handle_local_picker_mouse(&mut self, mouse: &MouseEvent, sheet: ModalLayer) {
        match self.sheet_pointer(mouse, sheet) {
            Some(UiIntent::JumpTurn(turn)) => {
                if let Some(picker) = self.jump_picker.as_mut()
                    && let Some(index) = picker.rows.iter().position(|row| row.turn == turn)
                {
                    picker.cursor = index;
                    self.fullscreen_mut().jump_to_turn_number(turn);
                }
            }
            Some(UiIntent::PermissionOption(value)) => {
                if let Some(picker) = self.permission_picker.as_mut()
                    && let Some(index) = picker
                        .options
                        .iter()
                        .position(|option| option.selectable && option.value == value)
                    && index != picker.cursor
                {
                    picker.cursor = index;
                    picker.confirm_danger = false;
                }
            }
            Some(UiIntent::Dismiss) if sheet == ModalLayer::Jump => {
                self.restore_jump_view();
                self.close_jump_picker();
            }
            Some(UiIntent::Dismiss) => self.close_permission_picker(),
            _ => {}
        }
    }

    fn handle_browse_sheet_mouse(&mut self, mouse: &MouseEvent, sheet: ModalLayer) {
        let Some(intent) = self.sheet_pointer(mouse, sheet) else {
            return;
        };
        let help = self.sheet.help == Some(sheet);
        match intent {
            UiIntent::Help => self.toggle_sheet_help(sheet),
            UiIntent::Scroll(delta) if help => self.sheet.scroll_help(delta),
            UiIntent::Scroll(delta) if sheet == ModalLayer::Usage => {
                if let Some(modal) = self.usage_modal_mut() {
                    modal.scroll_by(delta);
                }
            }
            UiIntent::Scroll(delta) => self.presentation.todo_mut().scroll_sheet(delta),
            UiIntent::TodoRow(offset) => self.presentation.todo_mut().select_visible_row(offset),
            UiIntent::Dismiss if !help && sheet == ModalLayer::Usage => {
                self.close_usage();
                self.close_sheet_help();
            }
            UiIntent::Dismiss if !help => {
                self.presentation.todo_mut().close();
                self.close_sheet_help();
            }
            _ => {}
        }
    }
}

impl TimelineModel {
    pub(crate) fn diff_key(&mut self, key: &KeyEvent) -> Vec<TuiAction> {
        let Some(picker) = self.diff_picker.as_mut() else {
            return Vec::new();
        };
        let (mut actions, close) = picker.handle_key(key);
        if close {
            actions.extend(self.close_diff());
        }
        actions
    }
    fn close_diff(&mut self) -> Vec<TuiAction> {
        let Some(mut picker) = self.diff_picker.take() else {
            return Vec::new();
        };
        self.closed_diff_revision = Some(picker.revision());
        let mut actions = picker.collapse();
        actions.push(TuiAction::diff_picker_close());
        actions
    }
}
