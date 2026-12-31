//! Global commands, active sheet input, and workspace gestures. Once a sheet
//! is visible its declared leaf receives the raw key. Surface handlers own
//! operations such as saving a draft and forwarding a session switch.

use super::*;

mod composer;
mod ownership;
mod surfaces;
mod timeline;

/// A handler may own the key without performing an action.
#[must_use]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KeyDisposition {
    Consumed,
    Applied,
    Pass,
}

impl KeyDisposition {
    fn is_consumed(self) -> bool {
        !matches!(self, Self::Pass)
    }
}

pub(crate) fn dispatch_chat_key(
    surface: super::super::ui_runtime::UiSurface,
    key: &KeyEvent,
    shared: &SharedState,
    textarea: &mut TextArea,
    model: &mut TimelineModel,
) -> KeyDisposition {
    use super::super::modal_sheet::ModalLayer;
    use super::super::ui_runtime::UiSurface;
    use KeyDisposition::{Applied, Consumed, Pass};

    if ownership::handle_global_quit(key, shared, model).is_consumed() {
        return Consumed;
    }
    if key.code != KeyCode::Esc {
        model.rewind_esc_armed = None;
    }
    if matches!(
        surface,
        UiSurface::Sheet(ModalLayer::Settings | ModalLayer::Preset)
    ) && ownership::handle_settings_modal_keys(key, shared, model).is_consumed()
    {
        return Consumed;
    }
    if ownership::handle_invisible_surface_gates(key, model).is_consumed() {
        return Consumed;
    }
    if let UiSurface::Sheet(sheet) = surface {
        if model.keyboard_sheet() != Some(sheet) {
            return Consumed;
        }
        if model.handle_sheet_help_key(sheet, key) {
            return Consumed;
        }
        let handled = match sheet {
            ModalLayer::Team => crate::tui::team::TeamPanel::root_key(model, key, shared),
            ModalLayer::Todo if model.todo_focused() => {
                surfaces::handle_work_surfaces_and_queue(key, shared, model).is_consumed()
            }
            ModalLayer::Todo => true,
            _ => ownership::handle_sheet_key(sheet, key, shared, textarea, model).is_consumed(),
        };
        return if handled { Consumed } else { Pass };
    }
    if surface == UiSurface::Workspace && model.handle_input_actions(key, shared, textarea) {
        return Consumed;
    }
    if let Some(notice) = model.released_notice() {
        if key.kind == KeyEventKind::Press
            && key.modifiers == KeyModifiers::CONTROL
            && matches!(key.code, KeyCode::Char('r' | 'n'))
        {
            let command = if key.code == KeyCode::Char('r') {
                "/resume"
            } else {
                "/new"
            };
            shared
                .sink
                .lock()
                .unwrap()
                .push(TuiAction::command_submit(command));
        } else {
            model.set_transient_notice(notice.to_owned());
        }
        return Consumed;
    }
    if surface == UiSurface::Reader && model.reader_hidden_by_card() {
        return Consumed;
    }
    if matches!(surface, UiSurface::Workspace | UiSurface::Card)
        && !model.reader_hidden_by_card()
        && key.code == KeyCode::Esc
        && key.modifiers.is_empty()
    {
        if surfaces::handle_completion_menus(key, shared, textarea, model).is_consumed() {
            return Consumed;
        }
        if model.history_browsing()
            && composer::handle_composer_escape_ladders(key, shared, textarea, model).is_consumed()
        {
            return Consumed;
        }
        if model.presentation().viewer().is_some() {
            let applied = model.presentation_mut().handle_reader_key(key);
            model.restore_result_reader_parent();
            model.dirty = true;
            return if applied { Applied } else { Consumed };
        }
    }
    match surface {
        UiSurface::Shortcuts => return ownership::handle_shortcuts_overlay(key, model),
        UiSurface::Card => {
            let result = ownership::handle_shortcuts_overlay(key, model);
            return if result.is_consumed() {
                result
            } else {
                ownership::handle_blocking_card(key, shared, textarea, model)
            };
        }
        UiSurface::Reader => {
            if model
                .presentation()
                .viewer()
                .is_some_and(|v| v.uses_work_surface() && !v.detached)
                && surfaces::handle_parked_return_chord(key, model).is_consumed()
            {
                return Consumed;
            }
            let effect = ownership::handle_viewer_search_owner(key, shared, model);
            if effect.is_consumed() {
                return effect;
            }
            if !model.result_reader_open()
                && (ownership::handle_shortcuts_overlay(key, model).is_consumed()
                    || ownership::handle_settings_open_chord(key, shared, model).is_consumed())
            {
                return Consumed;
            }
            let local = surfaces::handle_read_only_surfaces(key, shared, textarea, model);
            model.restore_result_reader_parent();
            if local.is_consumed() {
                return local;
            }
            let effect = timeline::handle_timeline_gestures(key, shared, textarea, model);
            if effect.is_consumed() {
                return effect;
            }
            let applied = model.presentation_mut().handle_reader_key(key);
            model.restore_result_reader_parent();
            return if applied { Applied } else { Consumed };
        }
        UiSurface::Transcript => {
            return surfaces::handle_read_only_surfaces(key, shared, textarea, model);
        }
        UiSurface::Workspace => {}
        UiSurface::Sheet(_) => unreachable!(),
    }
    if ownership::handle_shortcuts_overlay(key, model).is_consumed() {
        return Consumed;
    }
    if ownership::handle_settings_open_chord(key, shared, model).is_consumed() {
        return Consumed;
    }
    if key.code == KeyCode::Char('a')
        && key.modifiers == KeyModifiers::CONTROL
        && surfaces::handle_parked_return_chord(key, model).is_consumed()
    {
        return Consumed;
    }
    if key.code == KeyCode::Char('o')
        && key.modifiers == KeyModifiers::CONTROL
        && key.kind == KeyEventKind::Press
        && model.open_goal_detail()
    {
        return Consumed;
    }
    if surfaces::handle_work_surfaces_and_queue(key, shared, model).is_consumed() {
        return Consumed;
    }
    if composer::handle_composer_history_keys(key, textarea, model).is_consumed() {
        return Consumed;
    }
    if surfaces::handle_completion_menus(key, shared, textarea, model).is_consumed() {
        return Consumed;
    }
    if surfaces::handle_parked_return_chord(key, model).is_consumed() {
        return Consumed;
    }
    if surfaces::handoff_tab_to_visible_queue(key, model).is_consumed() {
        return Consumed;
    }
    if surfaces::handle_permission_cycle(key, shared, model).is_consumed() {
        return Consumed;
    }
    if composer::handle_composer_control_keys(key, shared, textarea, model).is_consumed() {
        return Consumed;
    }
    if composer::handle_composer_submit_keys(key, shared, textarea, model).is_consumed() {
        return Consumed;
    }
    if composer::handle_composer_escape_ladders(key, shared, textarea, model).is_consumed() {
        return Consumed;
    }
    if timeline::handle_timeline_gestures(key, shared, textarea, model).is_consumed() {
        return Consumed;
    }
    if timeline::handle_file_reference_token_editing(key, textarea, model).is_consumed() {
        return Consumed;
    }
    if timeline::dispatch_terminal_surface(key, shared, textarea, model) {
        Consumed
    } else {
        Pass
    }
}
