//! Overlay dispatch, transient work surfaces, and read-only panels
//! unified onto `SheetFrameLayout`, `ListSheet`, and `DocDialog`.

use super::*;
use crate::render::sheet::{
    DocButton, DocDialog, DocDialogSource, ListSheet, ListSheetRow, ListSheetSource,
    SheetFrameLayout, SheetFrameSpec, paint_sheet_frame,
};
use crate::tui::modal_sheet::ModalLayer;
use crate::tui::ui_runtime::{PointerTarget, UiIntent, UiLeaf, UiSurface};

pub(super) fn render_selection_modal(
    frame: &mut crate::terminal::Frame<'_>,
    model: &mut TimelineModel,
    area: Rect,
) -> bool {
    if model.result_reader_open() {
        return false;
    }
    let rendered = render_selection_modal_content(frame, model, area);
    if rendered {
        if model.sheet.runtime.enter_quiet_hint()
            && let Some(footer) = model.sheet.layout.footer
        {
            frame.render_widget(PanelClear, footer);
            frame.render_widget(
                Paragraph::new(super::chrome::enter_hint(footer.width))
                    .style(crate::theme::panel_surface()),
                footer,
            );
        }
        let bounds =
            super::chrome::toast_around_panel(area, model.sheet.panel, model.sheet.layout.header);
        let toast = super::chrome::render_toast(frame, model, bounds);
        if !model.scoped_help_open() && model.sheet.help_hover {
            let panel = model.sheet.panel;
            let bounds = Rect::new(area.x, area.y, area.width, area.height.saturating_sub(3));
            super::chrome::paint_tooltip_around(
                frame,
                bounds,
                model.sheet.more,
                panel.y..panel.bottom(),
                toast,
                tr(k::SHEET_HELP_TOOLTIP),
            );
        }
        render_quit_confirmation(frame, model, area);
    }
    rendered
}

struct StaticDocSource {
    title: String,
    lines: Vec<Line<'static>>,
    scroll: usize,
    buttons: Vec<DocButton>,
    footer: Option<String>,
}

impl DocDialogSource for StaticDocSource {
    fn title(&self) -> String {
        self.title.clone()
    }
    fn lines(&self, _width: usize) -> Vec<Line<'static>> {
        self.lines.clone()
    }
    fn scroll(&self) -> usize {
        self.scroll
    }
    fn buttons(&self) -> Vec<DocButton> {
        self.buttons.clone()
    }
    fn footer(&self) -> Option<String> {
        self.footer.clone()
    }
}

struct TeamDetailDoc {
    title: String,
    text: String,
    scroll: usize,
    footer: String,
}

impl DocDialogSource for TeamDetailDoc {
    fn title(&self) -> String {
        self.title.clone()
    }
    fn lines(&self, width: usize) -> Vec<Line<'static>> {
        self.text
            .split('\n')
            .flat_map(|line| {
                let wrapped = crate::tui::wrap_line(
                    &Line::styled(line.to_string(), crate::theme::primary_text()),
                    width.max(1),
                );
                if wrapped.is_empty() {
                    vec![Line::default()]
                } else {
                    wrapped
                }
            })
            .collect()
    }
    fn scroll(&self) -> usize {
        self.scroll
    }
    fn footer(&self) -> Option<String> {
        Some(self.footer.clone())
    }
}

pub(crate) fn render_help_doc_dialog(
    frame: &mut crate::terminal::Frame<'_>,
    model: &mut TimelineModel,
    area: Rect,
    sheet: ModalLayer,
    title: &str,
    entries: &[(&'static str, &'static str)],
) -> SheetFrameLayout {
    let result = model.result_help_available(crate::tui::ResultHelpSource::Sheet(sheet));
    let mut lines = Vec::new();
    if result {
        lines.push(Line::from(vec![
            Span::styled("D  ", crate::theme::info()),
            Span::raw(tr(k::RESULT_READ_HELP)),
        ]));
    }
    for (key, value) in entries {
        lines.push(Line::from(vec![
            Span::styled(format!("{key:<14}"), crate::theme::info()),
            Span::raw(*value),
        ]));
    }
    let src = StaticDocSource {
        title: title.to_string(),
        lines: lines.clone(),
        scroll: model.sheet.help_scroll,
        buttons: Vec::new(),
        footer: Some(tr(k::SHEET_HELP_BACK).into()),
    };
    let (layout, _) = DocDialog::render(frame, area, &src);
    let page = (layout.body.height as usize).max(1);
    model.sheet.help_page = page;
    model.sheet.help_last = lines.len().saturating_sub(page);
    model.sheet.help_scroll = model.sheet.help_scroll.min(model.sheet.help_last);
    model.sheet.layout = layout.clone();
    model.sheet.panel = layout.panel;
    model.sheet.more = layout.footer.unwrap_or_default();
    layout
}

/// Shortcuts quick-ref overlay rendered via `DocDialog` + `SheetFrameLayout`.
pub fn render_shortcuts_overlay(
    frame: &mut crate::terminal::Frame<'_>,
    model: &mut TimelineModel,
    area: Rect,
) {
    if !model.shortcuts_open() {
        return;
    }
    let context = model.shortcut_context();
    let result = model.result_help_available(crate::tui::ResultHelpSource::Shortcuts);
    let shortcuts = model.shortcuts_mut();
    shortcuts.set_context(context);
    let title = if shortcuts.show_other {
        tr(k::SC_OTHER_TITLE)
    } else {
        tr(k::QUICKREF_TITLE)
    };
    let alternate_hint = if shortcuts.show_other {
        tr(k::SC_ACTIVE)
    } else {
        tr(k::SC_OTHER)
    };

    struct ShortcutsDoc<'a> {
        title: &'a str,
        footer: String,
        result: bool,
        shortcuts: &'a crate::shortcuts::ShortcutsModel,
    }
    impl DocDialogSource for ShortcutsDoc<'_> {
        fn title(&self) -> String {
            self.title.to_string()
        }
        fn lines(&self, width: usize) -> Vec<Line<'static>> {
            let mut lines = self.shortcuts.physical_lines(width.max(12));
            if self.result {
                lines.insert(
                    0,
                    Line::from(vec![
                        Span::styled("D  ", crate::theme::info()),
                        Span::raw(tr(k::RESULT_READ_HELP)),
                    ]),
                );
            }
            lines
        }
        fn scroll(&self) -> usize {
            self.shortcuts.scroll
        }
        fn footer(&self) -> Option<String> {
            Some(self.footer.clone())
        }
    }

    let doc = ShortcutsDoc {
        title,
        footer: format!("{alternate_hint} · Esc"),
        result,
        shortcuts,
    };
    let (layout, _) = DocDialog::render(frame, area, &doc);
    let page = (layout.body.height as usize).max(1);
    let total = doc.lines(layout.body.width.max(12) as usize).len();
    let shortcuts = model.shortcuts_mut();
    shortcuts.set_viewport(page, total);
    let more = layout.footer.unwrap_or_default();
    #[cfg(test)]
    {
        shortcuts.panel = layout.panel;
        shortcuts.more = more;
    }
    model.sheet.layout = layout.clone();
    model.sheet.panel = layout.panel;
    model.sheet.runtime.modal_surface(
        frame.buffer_mut(),
        area,
        layout.panel,
        UiSurface::Shortcuts,
        |ctx| {
            UiLeaf::click(UiIntent::Dismiss).declare(ctx, "shortcuts-outside", area);
            UiLeaf::keys(UiSurface::Shortcuts).scrolling().declare(
                ctx,
                "shortcuts-panel",
                layout.panel,
            );
            UiLeaf::click(UiIntent::ShortcutPage).declare(ctx, "shortcuts-page", more);
        },
    );
    super::chrome::render_toast(
        frame,
        model,
        super::chrome::toast_around_panel(area, layout.panel, layout.header),
    );
}

/// Use the same card in both screen modes and scroll surplus content via `DocDialog`.
pub(crate) fn render_usage_overlay(
    frame: &mut crate::terminal::Frame<'_>,
    model: &mut TimelineModel,
    base: Rect,
) {
    if base.width < 12 || base.height < 4 {
        return;
    }
    let balance = crate::usage_view::has_balance(model.status_snapshot());
    let help = model.sheet.help == Some(ModalLayer::Usage);
    if help {
        let mut keys = vec![
            ("↑/↓ · j/k", tr(k::SHEET_SCROLL_ROWS)),
            ("PgUp/PgDn", tr(k::SHEET_SCROLL_PAGE)),
            ("Ctrl+U/D", tr(k::SHEET_SCROLL_HALF)),
            ("Home/End · g/G", tr(k::SHEET_SCROLL_ENDS)),
        ];
        if balance {
            keys.push(("r", tr(k::SHEET_BALANCE_REFRESH)));
        }
        let layout = render_help_doc_dialog(
            frame,
            model,
            base,
            ModalLayer::Usage,
            tr(k::USAGE_TITLE),
            &keys,
        );
        let more = model.sheet.more;
        model.sheet.runtime.sheet(
            frame.buffer_mut(),
            base,
            layout.panel,
            ModalLayer::Usage,
            |ctx| {
                UiLeaf::default()
                    .scrolling()
                    .declare(ctx, "usage-scroll", layout.panel);
                UiLeaf::help().declare(ctx, "usage-help", more);
            },
        );
        return;
    }

    let snapshot = model.status_snapshot().cloned();
    let Some(modal) = model.usage_modal_mut() else {
        return;
    };
    let probe_lines = modal.content_lines_for_width(snapshot.as_ref(), 60);
    let spec = SheetFrameSpec {
        title: tr(k::USAGE_TITLE).to_string(),
        scope_badge: None,
        tabs: Vec::new(),
        search: None,
        footer: Some(format!(
            "{} · {}",
            if balance && base.width >= 36 {
                tr(k::SHEET_USAGE_KEYS)
            } else {
                modal.footer(usize::from(base.width.saturating_sub(14)))
            },
            tr(k::SHEET_HELP)
        )),
        preferred_width: 66,
        preferred_rows: probe_lines.len().max(4),
        max_height_limit: None,
        row_count: probe_lines.len(),
    };
    let layout = SheetFrameLayout::compute(base, &spec);
    paint_sheet_frame(frame, &layout, &spec);
    model.sheet.layout = layout.clone();
    model.sheet.panel = layout.panel;
    model.sheet.usage_body = layout.body;
    model.sheet.more = layout.footer.unwrap_or_default();

    if !layout.body.is_empty() {
        let modal = model.usage_modal_mut().expect("usage still open");
        let w = usize::from(layout.body.width);
        let h = usize::from(layout.body.height);
        let visible_layout = modal.visible_layout(snapshot.as_ref(), w, h);
        let visible = visible_layout
            .lines
            .into_iter()
            .map(|line| truncate_nowrap_line(line, w))
            .collect::<Vec<_>>();
        frame.render_widget(Paragraph::new(visible), layout.body);
        if let Some(progress) = visible_layout.progress
            && (progress.row as u16) < layout.body.height
        {
            let theme = crate::theme::ratcn_theme();
            let mut style = ratcn::ProgressStyle::from_theme(theme);
            style.track = theme.secondary;
            frame.render_widget(
                ratcn::ProgressWidget::new(progress.ratio).style(style),
                Rect::new(
                    layout.body.x + progress.column as u16,
                    layout.body.y + progress.row as u16,
                    progress.width as u16,
                    1,
                ),
            );
        }
    }

    let more = model.sheet.more;
    let body = model.sheet.usage_body;
    model.sheet.runtime.sheet(
        frame.buffer_mut(),
        base,
        layout.panel,
        ModalLayer::Usage,
        |ctx| {
            UiLeaf::default()
                .scrolling()
                .declare(ctx, "usage-scroll", body);
            UiLeaf::help().declare(ctx, "usage-help", more);
        },
    );
}

fn render_selection_modal_content(
    frame: &mut crate::terminal::Frame<'_>,
    model: &mut TimelineModel,
    area: Rect,
) -> bool {
    model.sheet.panel = Rect::default();
    model.sheet.layout = SheetFrameLayout::default();
    model.sheet.more = Rect::default();
    model.sheet.tabs.clear();
    model.sheet.usage_body = Rect::default();
    model.sheet.todo_body = Rect::default();
    model.sheet.search_cursor = None;
    let sheet = model.sheet_to_render();
    if !matches!(model.sheet.runtime.surface, UiSurface::Sheet(active) if Some(active) == sheet) {
        model.sheet.help_hover = false;
    }
    if model.sheet.action_row != sheet {
        model.sheet.action_row = None;
    }
    if model.sheet.help != sheet {
        model.close_sheet_help();
    }
    let Some(sheet) = sheet else {
        return false;
    };
    if model.selection_modal_hidden() {
        model
            .sheet
            .runtime
            .hidden(frame.buffer_mut(), area, UiSurface::Sheet(sheet));
        if sheet == ModalLayer::Workspace && area.width >= 8 && area.height >= 2 {
            frame.render_widget(PanelClear, area);
            frame.render_widget(
                Paragraph::new(tr(if crate::terminal_env::TerminalEnv::current().unicode {
                    k::WS_RESIZE
                } else {
                    k::WS_RESIZE_ASCII
                }))
                .style(crate::theme::panel_surface()),
                area,
            );
            let hint = Rect::new(area.x, area.bottom() - 1, area.width, 1);
            frame.render_widget(Paragraph::new(tr(k::WS_TINY_BACK)), hint);
        } else {
            render_modal_resize_hint(frame, area);
        }
        return true;
    }
    match sheet {
        ModalLayer::Config => {
            if model.settings_picker_open() {
                super::pickers::render_settings_parent(frame, model, area);
            }
            render_config_picker_overlay(frame, model, area);
        }
        ModalLayer::Diagnostics => crate::tui::diagnostics::render(frame, model, area),
        ModalLayer::Usage => render_usage_overlay(frame, model, area),
        ModalLayer::Todo => render_todo_sheet(frame, model, area),
        ModalLayer::Rewind => render_rewind_picker_overlay(frame, model, area),
        ModalLayer::Resume => render_resume_picker_overlay(frame, model, area),
        ModalLayer::Login => render_login_overlay(frame, model, area),
        ModalLayer::Settings => render_settings_picker_overlay(frame, model, area),
        ModalLayer::Diff => model.render_diff_picker(frame, area),
        ModalLayer::Jump => render_jump_picker_overlay(frame, model, area),
        ModalLayer::Model => render_model_picker_overlay(frame, model, area),
        ModalLayer::Workspace => super::pages::workspace(frame, model, area),
        ModalLayer::DeleteSession => super::pages::delete_session(frame, model, area),
        ModalLayer::Permission => render_permission_picker_overlay(frame, model, area),
        ModalLayer::Preset => {
            if model
                .preset_picker
                .as_ref()
                .is_some_and(|picker| picker.settings_request.is_some())
            {
                super::pickers::render_settings_parent(frame, model, area);
            }
            render_preset_picker(frame, model, area);
        }
        ModalLayer::Team => render_team_sheet(frame, model, area),
    }
    true
}

fn render_team_sheet(
    frame: &mut crate::terminal::Frame<'_>,
    model: &mut TimelineModel,
    area: Rect,
) {
    if model.team_panel.is_none() {
        return;
    }
    let help = model.sheet.help == Some(ModalLayer::Team);
    if help {
        let entries = {
            let team = model.team_panel.as_ref().unwrap();
            team.shortcuts(area.width.saturating_sub(14 + 4)).0
        };
        let layout = render_help_doc_dialog(
            frame,
            model,
            area,
            ModalLayer::Team,
            tr(k::SHEET_TEAM_TITLE),
            &entries,
        );
        let more = model.sheet.more;
        model.sheet.runtime.sheet(
            frame.buffer_mut(),
            area,
            layout.panel,
            ModalLayer::Team,
            |ctx| {
                UiLeaf::default()
                    .scrolling()
                    .declare(ctx, "team-help-scroll", layout.panel);
                UiLeaf::help().declare(ctx, "team-help", more);
            },
        );
        return;
    }

    let (confirm_off, detail, confirm_msg) = {
        let team = model.team_panel.as_ref().unwrap();
        (
            team.is_confirm_off(),
            team.detail_text(area.width)
                .map(|text| (text, team.detail_scroll())),
            team.confirm_off_message().to_string(),
        )
    };

    if confirm_off {
        let doc = StaticDocSource {
            title: tr(k::SHEET_TEAM_TITLE).to_string(),
            lines: vec![Line::from(confirm_msg)],
            scroll: 0,
            buttons: vec![
                DocButton {
                    label: tr(k::SHEET_TEAM_CONFIRM).to_string(),
                    selected: true,
                },
                DocButton {
                    label: tr(k::SHEET_BACK).to_string(),
                    selected: false,
                },
            ],
            footer: Some(format!(
                "Enter {} · Esc {}",
                tr(k::SHEET_TEAM_CONFIRM),
                tr(k::SHEET_BACK)
            )),
        };
        let (layout, _btns) = DocDialog::render(frame, area, &doc);
        model.sheet.layout = layout.clone();
        model.sheet.panel = layout.panel;
        model.sheet.more = layout.footer.unwrap_or_default();
        let more = model.sheet.more;
        model.sheet.runtime.sheet(
            frame.buffer_mut(),
            area,
            layout.panel,
            ModalLayer::Team,
            |ctx| {
                UiLeaf::help().declare(ctx, "team-help", more);
            },
        );
        return;
    }

    if let Some((detail, requested_scroll)) = detail {
        let team = model.team_panel.as_mut().unwrap();
        let layout =
            if let Some(page) = team.render_job_detail(frame, area, model.screen_mode, &detail) {
                page
            } else {
                let doc = TeamDetailDoc {
                    title: tr(k::SHEET_TEAM_TITLE).to_string(),
                    text: detail,
                    scroll: requested_scroll,
                    footer: format!("Esc {}", tr(k::SHEET_BACK)),
                };
                let (layout, _) = DocDialog::render(frame, area, &doc);
                // Measure the same wrapped document at the actually painted body width
                // and height, then clamp the stored offset so resize/content updates can
                // never leave the view out of range.
                let body_w = usize::from(layout.body.width).max(1);
                let page = usize::from(layout.body.height).max(1);
                let wrapped_lines = doc.lines(body_w).len();
                let max_scroll = wrapped_lines.saturating_sub(page);
                team.set_detail_metrics(max_scroll, page);
                layout
            };
        model.sheet.layout = layout.clone();
        model.sheet.panel = layout.panel;
        model.sheet.more = layout.footer.unwrap_or_default();
        let more = model.sheet.more;
        model.sheet.runtime.sheet(
            frame.buffer_mut(),
            area,
            layout.panel,
            ModalLayer::Team,
            |ctx| {
                UiLeaf::default()
                    .scrolling()
                    .declare(ctx, "team-detail-scroll", layout.panel);
                UiLeaf::help().declare(ctx, "team-help", more);
            },
        );
        return;
    }

    let compact_sheet = area.height <= 9;
    struct TeamListSource<'a> {
        team: &'a crate::tui::TeamPanel,
        compact_sheet: bool,
        compact_width: usize,
    }
    impl ListSheetSource for TeamListSource<'_> {
        fn title(&self) -> String {
            if self.compact_sheet {
                self.team.compact_sheet_title()
            } else {
                tr(k::SHEET_TEAM_TITLE).into()
            }
        }
        fn tabs(&self) -> Vec<(String, bool)> {
            if self.compact_sheet {
                Vec::new()
            } else {
                self.team.tab_capsules()
            }
        }
        fn rows(&self) -> Vec<ListSheetRow> {
            self.team.list_sheet_rows()
        }
        fn column_rows(&self) -> Option<Vec<crate::render::sheet::ListSheetColumnRow>> {
            Some(self.team.list_sheet_columns())
        }
        fn column_headers(&self) -> Option<crate::render::sheet::ListSheetColumnRow> {
            Some(self.team.list_sheet_headers())
        }
        fn cursor(&self) -> usize {
            self.team.selection()
        }
        fn empty_message(&self) -> Option<String> {
            Some(self.team.empty_message().to_string())
        }
        fn preferred_width(&self) -> usize {
            if self.compact_sheet {
                self.compact_width
            } else {
                0
            }
        }
        fn footer(&self) -> Option<String> {
            if self.compact_sheet {
                return Some(self.team.compact_sheet_footer());
            }
            let (_, footer) = self.team.shortcuts(u16::MAX);
            let hint = footer
                .iter()
                .map(|(k, a)| format!("{k} {a}"))
                .collect::<Vec<_>>()
                .join(" · ");
            Some(self.team.hint_text().map_or(hint, str::to_string))
        }
        fn footer_for_width(&self, width: usize) -> Option<String> {
            Some(self.team.list_sheet_footer(width, self.compact_sheet))
        }
    }

    let mut vp = model.team_panel.as_ref().unwrap().viewport;
    let layout = {
        let team = model.team_panel.as_ref().unwrap();
        team.render_jobs(
            frame,
            area,
            model.screen_mode,
            &mut vp,
            model
                .user_terminal
                .has_background(model.session_id.as_deref()),
        )
        .or_else(|| team.render_members(frame, area, &mut vp))
        .unwrap_or_else(|| {
            ListSheet::render(
                frame,
                area,
                &TeamListSource {
                    team,
                    compact_sheet,
                    compact_width: usize::from(area.width),
                },
                &mut vp,
            )
        })
    };
    if crate::theme::color_support() == crate::theme::ColorSupport::Mono {
        // Brackets and bold mark the active tab. Inverted padding can leave
        // half a wide cell highlighted when switching to the jobs page.
        for &tab in &layout.tabs {
            frame
                .buffer_mut()
                .set_style(tab, Style::default().remove_modifier(Modifier::REVERSED));
        }
    }
    {
        let team = model.team_panel.as_mut().unwrap();
        team.sync_viewport(layout.body, vp);
    }
    model.sheet.layout = layout.clone();
    model.sheet.panel = layout.panel;
    model.sheet.tabs = layout.tabs.clone();
    model.sheet.more = layout.footer.unwrap_or_default();

    let team = model.team_panel.as_ref().unwrap();
    let more = model.sheet.more;
    let tabs = &model.sheet.tabs;
    model.sheet.runtime.sheet(
        frame.buffer_mut(),
        area,
        layout.panel,
        ModalLayer::Team,
        |ctx| {
            for (index, &tab) in tabs.iter().enumerate() {
                UiLeaf::click(UiIntent::ScopeTab(index)).hover(tab).declare(
                    ctx,
                    format!("scope:{index}"),
                    tab,
                );
            }
            team.declare_body(ctx, &layout.row_rects);
            if !more.is_empty() {
                UiLeaf::help().declare(ctx, "team-help", more);
            }
        },
    );
}

/// Draw the explicit Todo list and its counts inside the shared `ListSheet`.
pub(crate) fn render_todo_sheet(
    frame: &mut crate::terminal::Frame<'_>,
    model: &mut TimelineModel,
    base: Rect,
) {
    if !model.todo_sheet_open() || model.presentation().viewer().is_some() {
        return;
    }
    if base.width < 24 || base.height < 6 {
        return;
    }

    let layer = ModalLayer::Todo;
    let clear_active = model.presentation().todo().matcher().is_some();
    if model.sheet.help == Some(layer) {
        let layout = render_help_doc_dialog(
            frame,
            model,
            base,
            layer,
            tr(k::TODO_SHEET_TITLE),
            &[
                ("↑/↓", tr(k::SHEET_SELECT_ITEM)),
                ("Enter", tr(k::MODEL_HELP_DETAILS)),
                ("/ · n/N", tr(k::SHEET_TODO_FIND)),
                ("f · h", tr(k::SHEET_TODO_FILTER_ACTION)),
                ("y", tr(k::SHEET_TODO_COPY)),
                (
                    "Esc",
                    tr(if clear_active {
                        k::TODO_SHEET_CLEAR_KEY
                    } else {
                        k::TODO_SHEET_CLOSE_KEY
                    }),
                ),
            ],
        );
        model
            .sheet
            .runtime
            .sheet(frame.buffer_mut(), base, layout.panel, layer, |ctx| {
                UiLeaf::default()
                    .scrolling()
                    .declare(ctx, "todo-help-scroll", layout.panel);
                UiLeaf::help().declare(ctx, "todo-help-back", layout.footer.unwrap_or_default());
            });
        return;
    }
    let count = model.presentation().todo().visible_items().len();
    let spec = SheetFrameSpec {
        title: tr(k::TODO_SHEET_TITLE).into(),
        footer: Some(format!(
            "{} · {}",
            tr(if base.width >= 60 {
                if clear_active {
                    k::TODO_SHEET_FOOTER_CLEAR
                } else {
                    k::TODO_SHEET_FOOTER
                }
            } else if clear_active {
                k::TODO_SHEET_FOOTER_SHORT_CLEAR
            } else {
                k::TODO_SHEET_FOOTER_SHORT
            }),
            tr(k::SHEET_HELP)
        )),
        preferred_width: 58usize.min(base.width as usize),
        preferred_rows: count.max(1) + 2,
        row_count: count,
        ..SheetFrameSpec::default()
    };
    let mut layout = SheetFrameLayout::compute(base, &spec);
    paint_sheet_frame(frame, &layout, &spec);
    let body = layout.body;
    let list = Rect::new(
        body.x,
        body.y + 1,
        body.width,
        body.height.saturating_sub(1),
    );
    let width = body.width as usize;
    let focused = model.todo_focused();
    let todo = model.presentation_mut().todo_mut();
    let header = todo.title_line(width);
    let lines = todo.dock_lines(usize::from(list.height), width, focused);
    let (start, shown) = todo.sheet_window();
    layout.row_rects = (0..shown.min(list.height as usize))
        .map(|offset| Rect::new(list.x, list.y + offset as u16, list.width, 1))
        .collect();
    if body.height > 0 {
        frame.render_widget(
            Paragraph::new(header),
            Rect::new(body.x, body.y, body.width, 1),
        );
    }
    frame.render_widget(Paragraph::new(lines), list);
    if let Some(scrollbar) = layout.scrollbar {
        let buffer = frame.buffer_mut();
        if start > 0 {
            buffer.set_string(scrollbar.x, scrollbar.y, "▲", crate::theme::muted());
        }
        if start + shown < count {
            buffer.set_string(
                scrollbar.x,
                scrollbar.bottom() - 1,
                "▼",
                crate::theme::muted(),
            );
        }
    }
    model.sheet.layout = layout.clone();
    model.sheet.panel = layout.panel;
    model.sheet.todo_body = layout.body;
    model.sheet.more = layout.footer.unwrap_or_default();

    let more = model.sheet.more;
    let body = model.sheet.todo_body;
    let help = model.sheet.help == Some(ModalLayer::Todo);
    model.sheet.runtime.sheet(
        frame.buffer_mut(),
        base,
        layout.panel,
        ModalLayer::Todo,
        |ctx| {
            UiLeaf::default().scrolling().declare(
                ctx,
                "todo-scroll",
                if help { layout.panel } else { body },
            );
            UiLeaf::help().declare(ctx, "todo-help", more);
            if !help {
                for (offset, &area) in layout.row_rects.iter().enumerate() {
                    UiLeaf::click(UiIntent::TodoRow(offset))
                        .scrolling()
                        .hover(area)
                        .declare(ctx, format!("todo:{offset}"), area);
                }
            }
        },
    );
}

pub(super) fn minimal_queue_layout(
    model: &TimelineModel,
    base: Rect,
    composer: Option<Rect>,
) -> Option<(SheetFrameLayout, SheetFrameSpec)> {
    if !model.queue_open() {
        return None;
    }
    let lines = model.queue().render_lines();
    let spec = SheetFrameSpec {
        title: tr(k::QUEUE_PANEL_TITLE).into(),
        preferred_width: lines.iter().map(Line::width).max().unwrap_or(20),
        preferred_rows: lines.len(),
        ..SheetFrameSpec::default()
    };
    let mut layout = SheetFrameLayout::compute(base, &spec);
    if let Some(composer) = composer {
        let bottom = composer.y.saturating_sub(1);
        if layout.panel.bottom() > bottom {
            let available = Rect::new(base.x, base.y, base.width, bottom.saturating_sub(base.y));
            layout = SheetFrameLayout::compute(available, &spec);
        }
    }
    (!layout.panel.is_empty()).then_some((layout, spec))
}

pub(crate) fn render_submission_queue_overlay(
    frame: &mut crate::terminal::Frame<'_>,
    model: &mut TimelineModel,
    base: Rect,
) -> Option<Rect> {
    let (layout, spec) = minimal_queue_layout(model, base, model.composer_block_rect())?;
    let lines = model
        .queue_mut()
        .overlay_window(layout.body.width as usize, layout.body.height as usize);
    model.queue_mut().bind_overlay(layout.body);
    paint_sheet_frame(frame, &layout, &spec);
    frame.render_widget(Paragraph::new(lines), layout.body);
    let panel = layout.panel;
    model.sheet.layout = layout;
    Some(panel)
}

fn render_missing_image_reader(
    frame: &mut crate::terminal::Frame<'_>,
    model: &mut TimelineModel,
    area: Rect,
) {
    let mut layout = DocDialog::reader_layout(area);
    if layout.panel.is_empty() {
        return;
    }
    let width = layout.body.width;
    let lines = model.reader_lines(width as usize, area.height.saturating_sub(2) as usize);
    let height = lines.len() as u16 + 2;
    layout.panel.y = area.y + area.height.saturating_sub(height) / 2;
    layout.panel.height = height;
    layout.body.y = layout.panel.y + 1;
    layout.body.height = height - 2;
    DocDialog::paint_reader(frame, &layout, lines);
    let back = if model.presentation().viewer_search_input_open()
        || model.presentation().viewer_search_active()
    {
        tr(k::FS_IMAGE_MISSING_SEARCH)
    } else if model.card_unparked() {
        if model.has_pending_questions() {
            tr(k::FS_IMAGE_MISSING_QUESTION)
        } else {
            tr(k::FS_IMAGE_MISSING_APPROVAL)
        }
    } else if model.fullscreen_focus() == FullscreenFocus::Timeline {
        tr(k::FS_IMAGE_MISSING_TIMELINE)
    } else {
        tr(k::FS_IMAGE_MISSING_BACK)
    };
    let label = tr(k::FS_IMAGE_MISSING_DETAIL);
    let gap = usize::from(width).saturating_sub(
        crate::selection::display_width(label) + crate::selection::display_width(back),
    );
    let header = Line::from(vec![
        Span::styled(
            label,
            crate::theme::primary_text().add_modifier(Modifier::BOLD),
        ),
        Span::raw(" ".repeat(gap)),
        Span::styled(back, crate::theme::primary_text()),
    ]);
    let footer = Line::styled(
        if model.blocking_parked() && model.presentation.viewer().is_some_and(|v| !v.detached) {
            tr(k::FS_IMAGE_MISSING_PARKED)
        } else {
            tr(k::FS_IMAGE_MISSING_NAV)
        },
        crate::fullscreen::recovery_hint_style(),
    );
    frame
        .buffer_mut()
        .set_line(layout.body.x, layout.panel.y, &header, width);
    frame
        .buffer_mut()
        .set_line(layout.body.x, layout.panel.bottom() - 1, &footer, width);
    model.presentation_mut().set_reader_layout(layout);
}

pub(super) fn fit_summary_header(
    frame: &mut crate::terminal::Frame<'_>,
    model: &TimelineModel,
    panel: Option<Rect>,
    toast: Rect,
) {
    let Some(panel) = panel.filter(|panel| panel.y == toast.y && panel.intersects(toast)) else {
        return;
    };
    let left = toast.x.saturating_sub(panel.x);
    let Some(header) = model.presentation().viewer().and_then(|reader| {
        reader.summary_header_beside_toast(panel.width.into(), left.saturating_sub(1).into())
    }) else {
        return;
    };
    for (x, width) in [
        (panel.x, left),
        (toast.right(), panel.right().saturating_sub(toast.right())),
    ] {
        frame.render_widget(ratatui::widgets::Clear, Rect::new(x, panel.y, width, 1));
    }
    frame.render_widget(
        Paragraph::new(header).style(crate::theme::panel_surface()),
        Rect::new(panel.x, panel.y, left, 1),
    );
}

pub(crate) fn render_work_surface_overlays(
    frame: &mut crate::terminal::Frame<'_>,
    model: &mut TimelineModel,
    base: Rect,
) -> Option<Rect> {
    let plan_reader = model.reading_plan();
    let summary = model
        .presentation
        .viewer()
        .is_some_and(|reader| reader.is_summary());
    let missing_image = model
        .presentation
        .viewer()
        .is_some_and(|reader| reader.missing_image);
    let base = if plan_reader || summary || missing_image {
        frame.area()
    } else {
        base
    };
    if base.width < 3 || base.height < 3 || model.shortcuts_open() || model.card_keyboard() {
        return None;
    }
    if summary {
        let mut layout = DocDialog::summary_layout(base);
        let lines = model.reader_lines(layout.body.width.into(), layout.body.height.into());
        let spare = layout.body.height.saturating_sub(lines.len() as u16);
        for rect in [&mut layout.panel, &mut layout.body] {
            rect.y += spare / 2;
            rect.height -= spare;
        }
        DocDialog::paint_summary(frame, &layout, lines);
        model.presentation_mut().set_reader_layout(layout);
    } else if missing_image {
        render_missing_image_reader(frame, model, base);
    } else if (model.screen_mode == ScreenMode::Minimal || plan_reader)
        && model.presentation.viewer().is_some()
    {
        let layout = DocDialog::reader_layout(base);
        let content_w = layout.body.width.max(2) as usize;
        let content_h = layout.body.height.max(1) as usize;
        let lines = model.reader_lines(content_w, content_h);
        DocDialog::paint_reader(frame, &layout, lines);
        model.presentation_mut().set_reader_layout(layout);
    }
    if !model.transcript_open() {
        if model.presentation().viewer().is_some()
            && let Some(panel) = model.presentation().viewer_modal_rect()
        {
            let area = frame.area();
            model.sheet.runtime.modal_surface(
                frame.buffer_mut(),
                area,
                panel,
                UiSurface::Reader,
                |ctx| {
                    UiLeaf::keys(UiSurface::Reader).declare(ctx, "reader-keys", panel);
                    UiLeaf::pointer(PointerTarget::Reader).declare(ctx, "reader-pointer", area);
                },
            );
            if plan_reader && crate::theme::color_support() == crate::theme::ColorSupport::Mono {
                // The plan reader is already separated by its border. Preserve
                // contrast outside it even when the modal backdrop applies DIM.
                let buffer = frame.buffer_mut();
                for pos in area.positions().filter(|pos| !panel.contains(*pos)) {
                    buffer[pos].modifier.remove(Modifier::DIM);
                }
            }
            return Some(panel);
        }
        return None;
    }
    let transcript_base = if model.screen_mode() == ScreenMode::Minimal
        && let Some(composer) = model.composer_block_rect()
    {
        let bottom = composer.y.saturating_sub(1);
        Rect::new(
            base.x,
            base.y,
            base.width,
            bottom.saturating_sub(base.y).max(3),
        )
    } else {
        base
    };
    let spec = SheetFrameSpec {
        title: tr(k::MEMBER_TRANSCRIPT_TITLE).to_string(),
        footer: Some("Esc".to_string()),
        preferred_width: usize::from(transcript_base.width.saturating_sub(6)),
        preferred_rows: usize::from(transcript_base.height.saturating_sub(7)),
        max_height_limit: None,
        ..SheetFrameSpec::default()
    };
    let layout = SheetFrameLayout::compute(transcript_base, &spec);
    if layout.panel.is_empty() {
        return None;
    }
    let lines = model.transcript_lines(
        usize::from(layout.body.width),
        usize::from(layout.body.height),
    );
    paint_sheet_frame(frame, &layout, &spec);
    frame.render_widget(Paragraph::new(lines), layout.body);
    let area = frame.area();
    model.sheet.layout = layout.clone();
    model.sheet.runtime.modal_surface(
        frame.buffer_mut(),
        area,
        layout.panel,
        UiSurface::Transcript,
        |ctx| {
            UiLeaf::keys(UiSurface::Transcript).declare(ctx, "transcript-keys", layout.panel);
            UiLeaf::pointer(PointerTarget::Transcript).declare(ctx, "transcript-pointer", area);
        },
    );
    Some(layout.panel)
}

pub fn viewer_modal_size(model: &TimelineModel) -> (usize, usize) {
    model.fullscreen().viewer_content_size()
}

impl TimelineModel {
    pub fn render_diff_picker(&mut self, frame: &mut crate::terminal::Frame<'_>, area: Rect) {
        let Some(picker) = self.diff_picker.as_mut() else {
            return;
        };
        let mut viewport = picker.viewport;
        let layout = ListSheet::render(frame, area, picker, &mut viewport);
        picker.viewport = viewport;
        if area.height < 12
            && let Some(line) = picker.compact_preview()
            && let Some(footer) = layout.footer
        {
            frame.render_widget(ratatui::widgets::Clear, footer);
            frame.render_widget(ratatui::widgets::Paragraph::new(line), footer);
        } else if let Some(text) = picker.preview_lines()
            && let Some(footer) = layout.footer
        {
            let y = layout.body.bottom();
            let width = layout.body.width as usize;
            if footer.y > y + 1 {
                let x = layout.body.x;
                frame
                    .buffer_mut()
                    .set_string(x, y, "─".repeat(width), crate::theme::muted());
                for (line, row) in text.lines().zip(y + 1..footer.y) {
                    let style = match line.chars().next() {
                        Some('+') => crate::theme::success(),
                        Some('-') => Style::default().fg(crate::theme::palette().accent_error),
                        _ if line.contains("@@") => {
                            Style::default().fg(crate::theme::palette().accent_info)
                        }
                        _ => crate::theme::muted(),
                    };
                    frame.buffer_mut().set_stringn(x, row, line, width, style);
                }
            }
        }
        self.sheet.panel = layout.panel;
        self.sheet.runtime.sheet(
            frame.buffer_mut(),
            area,
            layout.panel,
            ModalLayer::Diff,
            |ctx| {
                if let Some(area) = layout.search {
                    UiLeaf::click(UiIntent::Search).declare(ctx, "diff-search", area);
                }
            },
        );
        self.sheet.layout = layout;
    }
}
