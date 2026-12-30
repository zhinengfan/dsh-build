use super::*;
use crate::tui::auxiliary::{Page, Panel, Preference, Resolution, Route, Source, Target, Task};

fn task_name(id: &str) -> &str {
    if id == "shared" {
        tr(k::AUX_SHARED)
    } else {
        id
    }
}

fn mode(name: &str) -> &str {
    match name {
        "primary" => tr(k::AUX_PRIMARY),
        "auxiliary" => tr(k::AUX_FOLLOW),
        _ => name,
    }
}

fn source(item: &Source) -> String {
    match item {
        Source::Mode(name) => mode(name).to_owned(),
        Source::Fixed(route) => route.name(),
    }
}

fn preference(value: &Preference) -> String {
    let inherited = tr(k::SETTINGS_INHERITED);
    if *value == Preference::default() {
        return inherited.into();
    }
    format!(
        "{} / {}",
        value
            .model
            .as_ref()
            .map_or_else(|| inherited.into(), source),
        value.reasoning_effort.as_deref().unwrap_or(inherited)
    )
}

fn enabled(row: &Task) -> &'static str {
    tr(if row.registered == Some(false) {
        k::AUX_UNBOUND
    } else {
        match row.enabled {
            Some(true) => k::AUX_ON,
            Some(false) => k::AUX_OFF,
            None => k::PAGE_UNKNOWN,
        }
    })
}

fn issue(code: &str) -> &'static str {
    tr(match code {
        "removed" => k::MODEL_REMOVED,
        "unauthorized" => k::MODEL_UNAUTHORIZED,
        "effort" => k::MODEL_INVALID_EFFORT,
        _ => k::AUX_BLOCKED,
    })
}

fn route_name(route: Option<&Route>) -> String {
    route.map_or_else(|| tr(k::PAGE_UNKNOWN).to_owned(), Route::name)
}

fn route_summary(resolution: &Resolution) -> String {
    let route = route_name(resolution.route.as_ref());
    let effort = if resolution.issue.is_some() {
        tr(k::PAGE_UNKNOWN)
    } else {
        resolution.effort.as_deref().unwrap_or(tr(k::AUX_ADAPTER))
    };
    format!("{route} · {effort}")
}

struct Rows {
    width: usize,
    lines: Vec<Line<'static>>,
    hits: Vec<(usize, Target)>,
}

impl Rows {
    fn text(&mut self, text: impl Into<String>, style: Style) {
        self.lines
            .extend(wrap_line(&Line::styled(text.into(), style), self.width));
    }

    fn field(&mut self, label: &str, value: &str) {
        let width = if self.width < 56 { 10 } else { 15 };
        let label = pad_cell(label, width.max(display_width(label) + 1));
        self.lines.extend(wrap_line(
            &Line::from(vec![
                Span::styled(label, theme::panel_caption()),
                Span::raw(value.to_owned()),
            ]),
            self.width,
        ));
    }

    fn item(&mut self, panel: &Panel, target: Target, name: String, style: Style) {
        let selected = panel.focus == target;
        self.hits.push((self.lines.len(), target));
        self.lines.push(page_row(
            vec![Span::styled(
                shorten_middle(
                    &name,
                    self.width.saturating_sub(crate::selection::MARKER_GUTTER),
                ),
                style,
            )],
            self.width,
            selected,
            false,
        ));
    }

    fn warning(&mut self, actual: &Resolution) {
        if let Some(code) = &actual.issue {
            self.text(issue(code), theme::page_warning());
        }
        if let Some(level) = &actual.ignored_effort {
            self.text(
                format!("{} ({level})", tr(k::AUX_IGNORED)),
                theme::page_warning(),
            );
        }
    }

    fn task(&mut self, row: &Task) {
        if row.id == "shared" {
            return;
        }
        let mut status = enabled(row).to_string();
        if row.registered == Some(true) {
            status = format!("{} · {status}", tr(k::AUX_REGISTERED));
        }
        if let Some(mode) = &row.mode {
            status.push_str(&format!(" · {mode}"));
        }
        self.text(format!("{}  {status}", row.id), theme::focus());
        if row.enabled != Some(true) {
            let key = match row.id.as_str() {
                "session-title" => k::AUX_TITLE_HINT,
                "translation" => k::AUX_TRANSLATION_HINT,
                "timeline-report" => k::AUX_TIMELINE_HINT,
                _ => k::AUX_AUTO_HINT,
            };
            self.text(tr(key), theme::panel_caption());
            self.text(tr(k::AUX_PRESTORE), theme::panel_caption());
        }
    }

    fn access(&mut self, panel: &Panel) {
        let row = panel.row();
        let entry = &row.entry;
        let result = panel.view.result.as_ref();
        if panel.leaving {
            self.text(tr(k::AUX_LEAVE_PENDING), theme::page_warning());
        }
        if panel.saving && result.is_none() {
            self.text(tr(k::WS_SAVING), theme::focus());
        } else if panel.view.loading || panel.waiting.is_some() && result.is_none() {
            self.text(tr(k::CHANGE_LOADING), theme::focus());
        } else if let Some(result) = result {
            let status = match result.status.as_str() {
                "conflict" => k::AUX_CONFLICT,
                "denied" => k::AUX_DENIED,
                "missing" => k::AUX_MISSING,
                "saved" if result.saved == Some(true) => {
                    if entry.user == Preference::default() {
                        k::AUX_RESTORED
                    } else {
                        k::AUX_SAVED
                    }
                }
                _ if result.preview_only => k::AUX_PREVIEW_ERROR,
                _ => k::AUX_UNKNOWN,
            };
            self.text(
                tr(status),
                if result.status == "saved" {
                    theme::success()
                } else {
                    theme::page_warning()
                },
            );
            if result.status != "saved" && result.saved == Some(true) {
                self.text(tr(k::AUX_MATCHED), theme::panel_caption());
            }
            if result.effective == Some(false) && result.saved == Some(true) {
                self.text(tr(k::AUX_DIFFERS), theme::page_warning());
            }
            if let Some(fields) = &result.fields {
                self.field(tr(k::AUX_FIELD), &fields.join(", "));
            } else if matches!(result.status.as_str(), "missing" | "denied") {
                self.field(tr(k::AUX_FIELD), "model, reasoningEffort");
            }
            if let Some(reason) = &result.reason {
                self.text(reason, theme::page_warning());
            }
        } else if panel.changed && entry.access == "available" {
            self.text(tr(k::AUX_CONFLICT), theme::page_warning());
        }
        if entry.access != "available" && !result.is_some_and(|r| r.status == entry.access) {
            self.text(
                tr(match entry.access.as_str() {
                    "missing" => k::AUX_MISSING,
                    "denied" => k::AUX_DENIED,
                    _ => k::AUX_READ_FAILED,
                }),
                theme::page_warning(),
            );
            if panel.page != Page::Review {
                self.field(tr(k::AUX_PROFILE), &panel.view.profile);
                self.text(entry.ns.clone(), theme::panel_caption());
            }
            self.field(tr(k::AUX_FIELD), "model, reasoningEffort");
            if let Some(reason) = &entry.reason {
                self.text(reason, theme::page_warning());
            }
        }
    }

    fn actual(&mut self, panel: &Panel) {
        let row = panel.row();
        let entry = &row.entry;
        if entry.revision.is_some() {
            self.field(tr(k::AUX_OVERRIDE), &preference(&entry.user));
            let policy = match row.actual.policy.as_str() {
                "explicit" => entry
                    .value
                    .reasoning_effort
                    .as_deref()
                    .unwrap_or(tr(k::PAGE_UNKNOWN)),
                "default" => tr(k::AUX_ADAPTER),
                other => other,
            };
            self.field(
                tr(k::AUX_EFFECTIVE),
                &format!("{} / {policy}", source(&row.actual.source)),
            );
            let label = if row.id == "shared" || row.enabled == Some(true) {
                k::AUX_LIVE
            } else {
                k::AUX_IF_ON
            };
            self.field(tr(label), &route_summary(&row.actual));
            if !panel.view.loading {
                self.warning(&row.actual);
            }
        }
        if let Some(edit) = panel.edits.get(&row.id) {
            self.field(tr(k::AUX_DRAFT), &preference(edit));
        }
    }

    fn overview(&mut self, panel: &Panel) {
        let compact = self.width < 56;
        for row in &panel.view.rows {
            let name = pad_cell(task_name(&row.id), if compact { 16 } else { 19 });
            let edited = if panel.edits.contains_key(&row.id) {
                "*"
            } else {
                " "
            };
            let status = if row.id == "shared" { "" } else { enabled(row) };
            let status = if compact {
                String::new()
            } else {
                pad_cell(status, 15)
            };
            let mut selection = if row.entry.revision.is_none() {
                tr(k::PAGE_UNKNOWN).into()
            } else {
                let policy = match row.actual.policy.as_str() {
                    "explicit" => row.entry.value.reasoning_effort.as_deref().unwrap_or("?"),
                    "default" if row.id == "shared" => "",
                    "default" => "inherit",
                    other => other,
                };
                let label = source(&row.actual.source);
                let with_policy = format!("{label} / {policy}");
                if !policy.is_empty()
                    && (!compact || display_width(&with_policy) <= self.width.saturating_sub(19))
                {
                    with_policy
                } else {
                    label
                }
            };
            if row.actual.issue.is_some() && !panel.view.loading {
                selection.insert_str(0, "! ");
            }
            let leading = format!("{name}{edited}{status}");
            let room = self
                .width
                .saturating_sub(display_width(&leading) + crate::selection::MARKER_GUTTER);
            self.item(
                panel,
                Target::Task(row.id.clone()),
                format!("{leading}{}", shorten_middle(&selection, room)),
                theme::primary_text(),
            );
        }
        self.lines.push(rule(self.width));
        self.access(panel);
        let row = panel.row();
        self.task(row);
        if row.id != "shared" {
            self.field(
                tr(k::AUX_DEFAULTS),
                &format!("{} / {}", mode(&row.default_model), row.default_effort),
            );
        }
        self.actual(panel);
        self.lines.push(Line::default());
        self.field(tr(k::AUX_PRIMARY), &route_name(panel.view.primary.as_ref()));
        let automatic = panel
            .view
            .automatic
            .as_ref()
            .map_or_else(|| tr(k::PAGE_UNKNOWN).into(), source);
        self.field("automatic", &automatic);
        if row.id == "shared" {
            self.text(tr(k::AUX_AUTO_NOTE), theme::panel_caption());
            self.text(
                format!(
                    "{}  deepseek-account → deepseek-official → {}",
                    tr(k::AUX_HELP_AUTO),
                    tr(k::AUX_PRIMARY)
                ),
                theme::panel_caption(),
            );
        }
        self.text(tr(k::AUX_PREVIEW_NOTE), theme::panel_caption());
    }

    fn editor(&mut self, panel: &Panel) {
        self.access(panel);
        if panel.page == Page::Model {
            let query = panel.filter.display();
            let hint = if panel.filter.is_empty() {
                tr(k::MODEL_SEARCH_HINT)
            } else {
                ""
            };
            self.text(
                shorten_middle(&format!("{query} {hint}"), self.width),
                theme::focus(),
            );
        }
        if panel.changed {
            self.actual(panel);
        } else {
            self.field(tr(k::AUX_DRAFT), &preference(panel.draft()));
        }
        let current = if let Target::Route(source) = &panel.focus {
            source
        } else {
            &panel.draft().model
        };
        if let Some(code) = panel.issue(current) {
            self.text(issue(code), theme::page_warning());
            if let Some(source_id) = current {
                self.text(source(source_id), theme::panel_caption());
            }
        } else {
            self.field(tr(k::AUX_DESTINATION), &route_name(panel.route(current)));
        }
        if panel.page == Page::Effort {
            let options = panel.options();
            if let Some(default) = panel.model().and_then(|m| m.default_effort.as_deref()) {
                self.field(tr(k::AUX_ADAPTER), default);
            }
            if !options.contains(&panel.focus) {
                self.text(tr(k::MODEL_INVALID_EFFORT), theme::page_warning());
            }
            self.lines.push(rule(self.width));
            for item in options {
                if let Target::Effort(level) = &item {
                    let name = level.as_deref().unwrap_or(tr(k::SETTINGS_INHERITED)).into();
                    self.item(panel, item, name, theme::primary_text());
                }
            }
        } else {
            self.lines.push(rule(self.width));
            for (choice, disabled) in panel.route_options() {
                let name = if let Some(source_id) = &choice {
                    source(source_id)
                } else {
                    let inherited = panel
                        .row()
                        .sources
                        .iter()
                        .find(|m| m.model.is_none())
                        .map_or_else(|| "?".into(), |m| source(&m.source));
                    format!("{} · {inherited}", tr(k::SETTINGS_INHERITED))
                };
                let (name, style) = if disabled {
                    (format!("! {name}"), theme::page_warning())
                } else {
                    (name, theme::primary_text())
                };
                self.item(panel, Target::Route(choice), name, style);
            }
            if self.hits.is_empty() {
                self.text(tr(k::MODEL_NO_MATCH), theme::panel_caption());
            }
            let filter = panel.filter.text().to_lowercase();
            for f in &panel.view.failures {
                if !filter.is_empty() && !f.provider.to_lowercase().contains(&filter) {
                    continue;
                }
                let reason = if f.issue == "unauthorized" {
                    tr(k::AUX_LOGIN)
                } else {
                    issue(&f.issue).trim_start_matches("! ")
                };
                self.text(format!("! {}  {reason}", f.provider), theme::page_warning());
            }
        }
    }

    fn review(&mut self, panel: &Panel) {
        let row = panel.row();
        self.access(panel);
        self.field(tr(k::AUX_PROFILE), &panel.view.profile);
        self.text(
            format!(
                "{}  {}",
                row.entry.ns,
                row.entry
                    .revision
                    .map_or_else(String::new, |v| format!("rev {v}"))
            ),
            theme::panel_caption(),
        );
        self.task(row);
        self.actual(panel);
        let Some(preview) = &panel.view.preview else {
            if panel.waiting.is_none()
                && panel.view.result.is_none()
                && row.entry.access == "available"
            {
                if let Some(code) = panel.validation() {
                    self.text(issue(code), theme::page_warning());
                } else if panel.draft() == &row.entry.user {
                    self.text(tr(k::AUX_NO_CHANGE), theme::panel_caption());
                }
            }
            return;
        };
        self.lines.push(rule(self.width));
        if preview.cross_provider {
            self.text(
                tr(k::AUX_COST),
                theme::page_warning().add_modifier(Modifier::BOLD),
            );
        }
        self.field(tr(k::AUX_DESTINATION), &route_summary(&preview.next));
        self.warning(&preview.next);
        self.text(
            tr(if preview.affected.is_empty() {
                k::AUX_NONE
            } else {
                k::AUX_AFFECTED
            }),
            theme::focus(),
        );
        for impact in &preview.affected {
            let Some(task) = panel.view.rows.iter().find(|task| task.id == impact.id) else {
                continue;
            };
            let data = match task.id.as_str() {
                "session-title" => k::AUX_FIRST_INPUT,
                "translation" => k::AUX_TRANSLATED,
                "timeline-report" => k::AUX_HISTORY,
                _ => k::AUX_ACTIONS,
            };
            self.text(
                format!("{} · {} · {}", task.id, enabled(task), tr(data)),
                theme::primary_text(),
            );
            if impact.after.issue.is_some()
                || impact.after.ignored_effort != preview.next.ignored_effort
            {
                self.warning(&impact.after);
            }
        }
        self.text(tr(k::AUX_PREVIEW_NOTE), theme::panel_caption());
    }
}

fn footer(panel: &Panel, width: usize) -> String {
    let help = format!("? {}", tr(k::PAGE_HELP));
    let back = tr(k::HINT_BACK);
    let read = tr(k::AUX_READ);
    if panel.buttons() {
        if panel.scroll < panel.last_scroll {
            return key_hints(width, &[tr(k::AUX_MORE), back]);
        }
        return choice_keys(width, false, tr(k::PAGE_ACCEPT), tr(k::PAGE_CANCEL), true);
    }
    let enter = tr(k::KEYS_QUESTION_INPUT_SUBMIT);
    let movement = tr(k::PAGE_ARROWS);
    let available = panel.row().entry.access == "available";
    match panel.page {
        Page::Overview => {
            let edit = if available || panel.edits.contains_key(&panel.row().id) {
                tr(k::AUX_EDIT)
            } else {
                ""
            };
            let reset = if available && panel.row().entry.user != Preference::default() {
                tr(k::AUX_UNSET)
            } else {
                ""
            };
            key_hints(width, &[movement, edit, reset, &help, read, back])
        }
        Page::Model
            if panel.route_options().next().is_none()
                || matches!(&panel.focus, Target::Route(source) if panel.issue(source).is_some()) =>
        {
            key_hints(width, &[back, tr(k::AUX_REREAD), movement])
        }
        Page::Model => key_hints(
            width,
            &[
                movement,
                tr(k::AUX_NEXT),
                back,
                if panel.filter.is_empty() { &help } else { "" },
            ],
        ),
        Page::Effort => key_hints(width, &[movement, enter, back, &help]),
        _ => {
            let retry = panel.can_preview();
            key_hints(
                width,
                &[
                    if retry { enter } else { "" },
                    if panel.saving { "" } else { read },
                    back,
                    &help,
                ],
            )
        }
    }
}

fn help(frame: &mut Frame<'_>, model: &mut TimelineModel, area: Rect) {
    let sheet = ModalLayer::Auxiliary;
    let layout = super::super::overlays::render_help_doc_dialog(
        frame,
        model,
        area,
        sheet,
        tr(k::AUX_TITLE),
        &[
            ("↑↓", tr(k::SHEET_SELECT_ITEM)),
            ("Enter", tr(k::AUX_HELP_EDIT)),
            ("u", tr(k::AUX_HELP_RESET)),
            ("r / Ctrl+R", tr(k::AUX_HELP_READ)),
            ("a…z", tr(k::AUX_HELP_FILTER)),
            ("PgUp/PgDn", tr(k::AUX_HELP_SCROLL)),
            ("←→", tr(k::AUX_HELP_CHOOSE)),
            ("×2", tr(k::AUX_HELP_PRESS)),
            ("Esc", tr(k::AUX_HELP_BACK)),
            ("automatic", tr(k::AUX_HELP_AUTO)),
            ("1", "deepseek-account"),
            ("↳", "deepseek-flash"),
            ("2", "deepseek-official"),
            ("↳", "deepseek-flash"),
            ("3", tr(k::AUX_PRIMARY)),
        ],
    );
    let more = model.sheet.more;
    model
        .sheet
        .runtime
        .sheet(frame.buffer_mut(), area, layout.panel, sheet, |ctx| {
            UiLeaf::default()
                .scrolling()
                .declare(ctx, "body", layout.body);
            UiLeaf::help().declare(ctx, "back", more);
        });
}

pub(in crate::render::frame) fn render(
    frame: &mut Frame<'_>,
    model: &mut TimelineModel,
    area: Rect,
) {
    let sheet = ModalLayer::Auxiliary;
    if model.sheet.help == Some(sheet) {
        return help(frame, model, area);
    }
    let Some(panel) = model.sheet.auxiliary.as_mut() else {
        return;
    };
    let mut layout = SheetFrameLayout::page(area, model.screen_mode);
    let width = usize::from(layout.body.width);
    let title = match panel.page {
        Page::Overview if width >= 56 => format!("{} · /aux-model", tr(k::AUX_TITLE)),
        Page::Overview => tr(k::AUX_TITLE).into(),
        Page::Model => tr(k::MODEL_SCOPE_TITLE).into(),
        Page::Effort => tr(k::MODEL_STAGE_REASONING).into(),
        Page::Review
            if panel
                .view
                .preview
                .as_ref()
                .is_some_and(|p| p.cross_provider) =>
        {
            tr(k::AUX_CROSS).into()
        }
        Page::Review if panel.view.result.is_some() => tr(k::AUX_RESULT).into(),
        Page::Review => tr(k::AUX_REVIEW).into(),
        Page::Discard => tr(k::WS_DISCARD).into(),
    };
    let caption = if panel.page == Page::Overview {
        format!("{} {}", tr(k::AUX_PROFILE), panel.view.profile)
    } else {
        task_name(&panel.row().id).into()
    };
    let mut rows = Rows {
        width,
        lines: Vec::new(),
        hits: Vec::new(),
    };
    match panel.page {
        Page::Overview => rows.overview(panel),
        Page::Model | Page::Effort => rows.editor(panel),
        Page::Review => rows.review(panel),
        Page::Discard => {
            rows.text(tr(k::WS_DISCARD_ASK), theme::page_warning());
            for row in &panel.view.rows {
                if let Some(edit) = panel.edits.get(&row.id) {
                    rows.field(task_name(&row.id), &preference(edit));
                }
            }
        }
    }
    let labels = if panel.page == Page::Discard {
        [tr(k::WS_KEEP), tr(k::WS_DISCARD)]
    } else {
        [tr(k::MCP_CANCEL), tr(k::AUX_CONFIRM)]
    };
    let tail = panel
        .buttons()
        .then(|| layout.reserve_body_tail(button_rows(labels, layout.body.width), 0));
    let total = rows.lines.len();
    panel.height = usize::from(layout.body.height);
    panel.last_scroll = total.saturating_sub(panel.height);
    if let Some((index, _)) = rows.hits.iter().find(|(_, target)| target == &panel.focus)
        && (panel.page != Page::Overview || panel.scroll == 0)
    {
        panel.scroll = index.saturating_sub(panel.height.saturating_sub(1) / 2);
    }
    panel.scroll = panel.scroll.min(panel.last_scroll);
    panel.reviewed = panel.page == Page::Review
        && panel.view.preview.is_some()
        && panel.scroll == panel.last_scroll;
    let range = panel.scroll..total.min(panel.scroll + panel.height);
    layout.paint_page(frame, &title, &caption, &footer(panel, width), false);
    frame.render_widget(
        Paragraph::new(rows.lines[range.clone()].to_vec()),
        layout.body,
    );
    layout.scrollbar = (panel.last_scroll > 0)
        .then(|| Rect::new(layout.body.right(), layout.body.y, 1, layout.body.height));
    crate::render::sheet::paint_scroll_thumb(frame, layout.scrollbar, range.clone(), total);
    let buttons = tail.map(|rect| {
        buttons(
            frame,
            rect,
            labels,
            panel.focus == Target::Button(true),
            (theme::focus(), theme::selected_button_style()),
        )
    });
    model.sheet.panel = layout.panel;
    model
        .sheet
        .runtime
        .sheet(frame.buffer_mut(), area, layout.panel, sheet, |ctx| {
            UiLeaf::default()
                .scrolling()
                .declare(ctx, "body", layout.body);
            for (i, target) in rows.hits.iter().filter(|(i, _)| range.contains(i)) {
                let rect = Rect::new(
                    layout.body.x,
                    layout.body.y + (i - range.start) as u16,
                    layout.body.width,
                    1,
                );
                UiLeaf::click(UiIntent::Auxiliary(target.clone()))
                    .hover(rect)
                    .scrolling()
                    .declare(ctx, format!("entry:{i}"), rect);
            }
            if let Some(buttons) = buttons {
                for (i, rect) in buttons.into_iter().enumerate() {
                    UiLeaf::click(UiIntent::Auxiliary(Target::Button(i == 1)))
                        .hover(rect)
                        .declare(ctx, format!("choice:{i}"), rect);
                }
            }
        });
    model.sheet.layout = layout;
}
