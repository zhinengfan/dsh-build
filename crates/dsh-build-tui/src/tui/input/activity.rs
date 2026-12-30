use super::*;
use crate::list_input::QueryEditor;
use crate::tui::modal_sheet::ModalLayer;
use crate::tui::ui_runtime::UiSurface;

type Change = Box<dyn FnOnce(&TimelineModel) -> bool>;

fn observe<T: PartialEq + 'static>(
    model: &TimelineModel,
    read: impl Fn(&TimelineModel) -> T + 'static,
) -> Change {
    let before = read(model);
    Box::new(move |model| before != read(model))
}

fn query(editor: &QueryEditor) -> (String, usize) {
    (editor.text().to_owned(), editor.cursor())
}

fn observe_surface(model: &TimelineModel, surface: UiSurface) -> Change {
    use ModalLayer::*;
    match surface {
        UiSurface::Sheet(Workspace) => {
            observe(model, |m| m.sheet.workspace.as_ref().map(|p| p.position()))
        }
        UiSurface::Sheet(DeleteSession) => {
            observe(model, |m| m.sheet.delete.as_ref().map(|p| p.focus))
        }
        UiSurface::Sheet(Auxiliary) => {
            observe(model, |m| m.sheet.auxiliary.as_ref().map(|p| p.position()))
        }
        UiSurface::Sheet(Model) => observe(model, |m| {
            m.model_picker().map(|p| {
                (
                    p.stage,
                    p.scope,
                    p.cursor.cursor(),
                    p.viewport,
                    query(&p.filter),
                    p.filter_focused,
                    p.details.clone(),
                    p.details_viewport,
                    p.pending_pick.is_some(),
                )
            })
        }),
        UiSurface::Sheet(Settings) => observe(model, |m| {
            m.settings_picker().map(|p| {
                (
                    p.page,
                    p.cursor.cursor(),
                    p.viewport,
                    p.mode.clone(),
                    query(&p.filter),
                    p.details.clone(),
                    p.details_viewport,
                    p.pending.clone(),
                )
            })
        }),
        UiSurface::Sheet(Config) => observe(model, |m| {
            m.config_picker().map(|p| {
                (
                    p.scope_selected,
                    p.cursor,
                    p.viewport,
                    p.working_preset().map(str::to_owned),
                    p.pending.clone(),
                )
            })
        }),
        UiSurface::Sheet(Resume) => observe(model, |m| {
            m.resume_picker().map(|p| {
                (
                    p.cursor,
                    p.viewport_anchor,
                    p.view_following,
                    query(&p.query),
                    p.location,
                    p.archive_view,
                    p.condition,
                    p.archive_confirm.clone(),
                    p.details.clone(),
                    p.collapsed.len(),
                    p.can_open_help(),
                )
            })
        }),
        UiSurface::Sheet(Diff) => observe(model, |m| m.diff_picker.as_ref().map(|p| p.activity())),
        UiSurface::Sheet(Preset) => observe(model, |m| {
            m.preset_picker.as_ref().map(|p| {
                (
                    p.cursor,
                    p.viewport,
                    p.save_default,
                    p.details.as_ref().map(|d| d.viewport),
                    p.saving(),
                )
            })
        }),
        UiSurface::Sheet(Login) => observe(model, |m| {
            m.login().map(|p| {
                (
                    p.phase.clone(),
                    p.cursor.cursor(),
                    p.viewport,
                    p.option_cursor,
                    p.input.len(),
                    query(&p.filter),
                    p.filter_focused,
                    p.details.clone(),
                    p.details_viewport,
                )
            })
        }),
        UiSurface::Sheet(Rewind) => observe(model, |m| {
            m.rewind_picker().map(|p| (p.cursor, p.confirm.clone()))
        }),
        UiSurface::Sheet(Jump) => observe(model, |m| m.jump_picker.as_ref().map(|p| p.cursor)),
        UiSurface::Sheet(Permission) => observe(model, |m| {
            m.permission_picker
                .as_ref()
                .map(|p| (p.cursor, p.confirm_danger))
        }),
        UiSurface::Sheet(Diagnostics) => Box::new(|_| false),
        UiSurface::Sheet(Usage) => observe(model, |m| m.usage_modal().map(|p| p.scroll)),
        UiSurface::Sheet(Team) => {
            observe(model, |m| m.team_panel.as_ref().map(|p| p.input_position()))
        }
        UiSurface::Sheet(Todo) => observe(model, |m| m.presentation().todo().input_position()),
        UiSurface::Shortcuts => observe(model, |m| {
            (
                m.shortcuts_open(),
                m.shortcuts.show_other,
                m.shortcuts.scroll,
            )
        }),
        UiSurface::Reader => Box::new(|_| false),
        UiSurface::Transcript => observe(model, |m| {
            (
                m.transcript_open(),
                m.transcript.as_ref().and_then(|t| t.model.anchor()),
            )
        }),
        UiSurface::Card => observe(model, |m| {
            (
                m.questions.last().map(|q| {
                    (
                        q.current_index,
                        q.option_cursor,
                        q.scroll_offset,
                        q.selected().to_vec(),
                        q.preview,
                        q.freeform_editor().map(query),
                        q.review.as_ref().map(|r| r.input_position()),
                    )
                }),
                m.approvals
                    .get(m.approval_focus)
                    .map(|a| (m.approval_focus, a.cursor, a.scroll, a.expanded)),
            )
        }),
        UiSurface::Workspace => observe(model, |m| {
            (
                m.fullscreen_focus(),
                (m.presentation().anchor(), m.presentation().selected_id()),
                m.queue_has_keyboard(),
                (
                    m.queue().selected_id().map(str::to_owned),
                    m.queue().menu_open(),
                    m.queue_open(),
                ),
                m.menu.as_ref().map(|menu| menu.selected),
                m.shell_menu.as_ref().map(|menu| menu.selected),
                m.file_reference_open(),
                m.history_browsing(),
                m.quit_confirm_armed(),
            )
        }),
    }
}

pub(crate) fn watch_feedback(
    model: &TimelineModel,
    surface: UiSurface,
) -> Option<(Instant, Change)> {
    let (_, shown) = model.toast()?;
    let changed = observe_surface(model, surface);
    let sheet = model.sheet_to_render();
    let help = (
        model.sheet.help,
        model.sheet.help_scroll,
        model.sheet.action_row,
        model.sheet.action_index,
    );
    let reader = model.presentation().viewer().is_some();
    let card = model.card_keyboard();
    let shortcuts = model.shortcuts_open();
    let completion = (
        model.menu.is_some(),
        model.shell_menu.is_some(),
        model.file_reference_open(),
    );
    Some((
        *shown,
        Box::new(move |m| {
            sheet != m.sheet_to_render()
                || help
                    != (
                        m.sheet.help,
                        m.sheet.help_scroll,
                        m.sheet.action_row,
                        m.sheet.action_index,
                    )
                || reader != m.presentation().viewer().is_some()
                || card != m.card_keyboard()
                || completion
                    != (
                        m.menu.is_some(),
                        m.shell_menu.is_some(),
                        m.file_reference_open(),
                    )
                || shortcuts != m.shortcuts_open()
                || changed(m)
        }),
    ))
}
