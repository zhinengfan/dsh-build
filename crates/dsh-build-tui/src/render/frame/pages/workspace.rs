use super::*;
use crate::render::frame::chrome::fitted_hint;
use crate::render::sheet::paint_scroll_thumb;
use crate::render::tool::single_line;
use crate::selection::right_cell;
use crate::tui::workspace::{DirectoryState, WorkspaceDirectory, WorkspacePage, WorkspacePanel};

fn common_root<'a>(dirs: impl Iterator<Item = &'a WorkspaceDirectory>) -> &'a str {
    use std::path::Path;
    let mut paths = dirs.map(|dir| Path::new(&dir.path));
    let Some(mut root) = paths.next().and_then(Path::parent) else {
        return "";
    };
    for path in paths {
        while root == path || !path.starts_with(root) {
            let Some(parent) = root.parent() else {
                return "";
            };
            root = parent;
        }
    }
    if root.parent().is_none() {
        ""
    } else {
        root.to_str().unwrap_or("")
    }
}

fn short_path(path: &str, root: &str, width: usize) -> String {
    let path = if root.is_empty() {
        path
    } else {
        std::path::Path::new(path)
            .strip_prefix(root)
            .ok()
            .and_then(|p| p.to_str())
            .unwrap_or(path)
    };
    let text = single_line(path);
    let path = text.as_str();
    if display_width(path) > width
        && let Some((parent, name)) = path.rsplit_once('/')
        && let Some(room) = width.checked_sub(display_width(name) + 1)
        && room >= 3
    {
        // Keep the first differing directory as well as the basename.
        let prefix = if parent.trim_start_matches('/').contains('/') {
            truncate(parent, room)
        } else {
            shorten_middle(parent, room)
        };
        return format!("{prefix}/{name}");
    }
    shorten_middle(path, width)
}

#[test]
fn short_paths_preserve_different_parents_and_the_last_component() {
    let paths = ["east", "west"].map(|branch| {
        let full = format!("/projects/仓库/production-{branch}/services/payment-checkout");
        short_path(&full, "/projects/仓库", 34)
    });
    assert_ne!(paths[0], paths[1]);
    for path in paths {
        assert!(
            display_width(&path) <= 34 && path.ends_with("/payment-checkout"),
            "{path}"
        );
    }
}

#[test]
fn relative_paths_only_hide_the_shared_directory() {
    let root = "/work/商店 🧩/ReleaseCandidate";
    for rel in ["shop-api", "east/app", "west/app"] {
        assert_eq!(short_path(&format!("{root}/{rel}"), root, 31), rel);
    }
    assert_eq!(
        short_path("/two  spaces/shop-api", "/two  spaces", 30),
        "shop-api"
    );
    for path in ["/srv/warehouse/shop-api", "/opt/catalog/shop-api"] {
        let compact = short_path(path, "", 18);
        assert!(compact.starts_with('/') && compact.ends_with("/shop-api"));
        assert!(display_width(&compact) <= 18);
    }
}

fn workspace_label(panel: &WorkspacePanel, width: usize) -> Line<'static> {
    let mut parts = vec![tr(k::WS_LOCAL)];
    if panel.actual.read_only {
        parts.push(tr(k::WS_READ_ONLY));
    }
    if panel.changed() || !panel.input.is_empty() {
        parts.push(tr(k::WS_UNSAVED));
    }
    let name = single_line(&panel.actual.name);
    let id = single_line(&panel.actual.id);
    let full = format!("{name} · {id}");
    if display_width(&full) + display_width(&parts.join(" · ")) + 4 > width {
        parts[0] = tr(k::WS_OFFLINE);
    }
    let status = parts.join(" · ");
    let room = width.saturating_sub(display_width(&status) + 4);
    if room < 3 {
        return Line::styled(truncate(&parts.join(" "), width), theme::panel_caption());
    }
    let text = if display_width(&full) <= room {
        full
    } else {
        shorten_middle(&name, room)
    };
    Line::from(vec![
        Span::styled(
            format!("[{text}]  "),
            theme::focus().add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
        ),
        Span::styled(status, theme::panel_caption()),
    ])
}

fn root_line(root: &str, width: usize) -> Line<'static> {
    field_line(
        tr(k::WS_ROOT),
        if width >= 56 { 12 } else { 8 },
        &single_line(root),
        theme::panel_caption(),
        width,
    )
}

fn notices(panel: &WorkspacePanel, width: usize) -> Vec<Line<'static>> {
    let amber = theme::page_warning();
    let mut tail = Vec::new();
    let room = width.saturating_sub(2);
    if !panel.actual.processes.is_empty() {
        let label = tr(k::WS_PROCESS);
        let names = single_line(&panel.actual.processes.join(", "));
        let mut process = format!("{label} {names}");
        let full = tr(k::WS_OLD_ACCESS);
        let access = if display_width(&process) + display_width(full) + 2 <= room {
            full
        } else {
            tr(k::WS_OLD_ACCESS_SHORT)
        };
        if display_width(&process) + display_width(access) + 2 <= room {
            process.push_str("  ");
            process.push_str(access);
        } else {
            tail.push(callout(&process, width, amber));
            process = access.into();
        }
        tail.push(callout(&process, width, amber));
    }
    tail.push(callout(
        fitted_hint(room as u16, k::WS_POLICY, k::WS_POLICY_SHORT),
        width,
        amber,
    ));
    tail
}

fn directory_tag(dir: &WorkspaceDirectory, main: bool) -> (String, Style) {
    let state = match dir.state {
        DirectoryState::Unavailable => tr(k::WS_UNAVAILABLE),
        DirectoryState::Unchecked => tr(k::WS_UNCHECKED),
        DirectoryState::Available if main => "",
        DirectoryState::Available => tr(k::WS_EXTRA),
    };
    let label = if main {
        format!("{} {state}", tr(k::WS_MAIN)).trim_end().to_owned()
    } else {
        state.to_owned()
    };
    let style = if dir.state != DirectoryState::Available {
        theme::page_warning()
    } else if main {
        theme::primary_text().add_modifier(Modifier::BOLD)
    } else {
        theme::panel_caption()
    };
    (label, style)
}

fn overview(
    panel: &WorkspacePanel,
    layout: &mut SheetFrameLayout,
    focused: bool,
) -> (Vec<Line<'static>>, Vec<(Rect, String)>) {
    let width = layout.body.width as usize;
    let height = layout.body.height as usize;
    let root = common_root(panel.draft.iter());
    let mut lines = vec![workspace_label(panel, width)];
    if !root.is_empty() && height >= 3 {
        lines.push(root_line(root, width));
    }
    if height >= 6 {
        lines.push(rule(width));
    }
    let mut tail = notices(panel, width);
    if panel
        .draft
        .iter()
        .any(|d| d.state == DirectoryState::Unavailable)
        && display_width(tr(k::WS_MISSING_HINT)) <= width
    {
        tail.push(Line::styled(tr(k::WS_MISSING_HINT), theme::panel_caption()));
    }
    let count = panel.draft.len();
    if height > lines.len() + count + tail.len() {
        tail.insert(0, Line::default());
    }
    let room = height.saturating_sub(lines.len() + tail.len()).max(1);
    let start = (panel.cursor + 1).saturating_sub(room);
    let mut targets = Vec::new();
    for (index, dir) in panel.draft.iter().enumerate().skip(start).take(room) {
        let rect = Rect::new(
            layout.body.x,
            layout.body.y + lines.len() as u16,
            layout.body.width,
            1,
        );
        targets.push((rect, dir.path.clone()));
        let (tag, style) = directory_tag(dir, index == 0);
        let tag_width = display_width(&tag).max(8).min(width.saturating_sub(7));
        let path_width = width.saturating_sub(2 + tag_width);
        let text = short_path(&dir.path, root, path_width.saturating_sub(1));
        let path_style = if dir.state == DirectoryState::Unavailable {
            style
        } else {
            theme::primary_text()
        };
        let selected = panel.cursor == index;
        lines.push(page_row(
            vec![
                Span::styled(pad_cell(&text, path_width), path_style),
                Span::styled(right_cell(&tag, tag_width), style),
            ],
            width,
            selected && focused,
            selected && !focused,
        ));
    }
    if count == 0 {
        lines.push(Line::styled(tr(k::WS_EMPTY), theme::panel_caption()));
    }
    if count > room
        && let Some((first, _)) = targets.first()
    {
        layout.scrollbar = Some(Rect::new(layout.body.right(), first.y, 1, room as u16));
    }
    lines.extend(tail);
    (lines, targets)
}

fn details(panel: &WorkspacePanel, width: usize) -> Vec<Line<'static>> {
    let mut rows = Vec::new();
    let mut field = |label: &str, value: Option<&str>| {
        rows.push(Line::styled(label.to_owned(), theme::panel_caption()));
        rows.extend(wrap_line(
            &Line::styled(
                value.unwrap_or(tr(k::PAGE_UNKNOWN)).to_owned(),
                theme::primary_text(),
            ),
            width,
        ));
    };
    field("ID", Some(&panel.actual.id));
    field(
        tr(k::WS_PATH),
        panel.draft.get(panel.cursor).map(|d| d.path.as_str()),
    );
    field(tr(k::WS_START), panel.actual.start_directory.as_deref());
    field(tr(k::WS_WORKING), panel.actual.working_directory.as_deref());
    for process in &panel.actual.processes {
        field(tr(k::WS_PROCESS), Some(process));
    }
    rows
}

fn preview_entry(
    panel: &WorkspacePanel,
    index: usize,
    root: &str,
    width: usize,
    draft: bool,
) -> Span<'static> {
    let actual = &panel.actual.directories;
    let items = if draft { &panel.draft } else { actual };
    let Some(dir) = items.get(index) else {
        return Span::raw(" ".repeat(width));
    };
    let changed = draft
        && !actual
            .iter()
            .enumerate()
            .any(|(i, old)| old == dir && (i == 0) == (index == 0));
    let (tag, tag_style) = directory_tag(dir, index == 0);
    let mark = if !draft {
        ""
    } else if changed {
        " *"
    } else {
        "  "
    };
    let number = format!("{}. ", index + 1);
    let room = width.saturating_sub(number.len() + mark.len());
    let tag = right_cell(&tag, display_width(&tag).min(room.saturating_sub(4)));
    let path_width = room.saturating_sub(display_width(&tag));
    let path = short_path(&dir.path, root, path_width.saturating_sub(1));
    let text = format!("{number}{}{tag}{mark}", pad_cell(&path, path_width));
    let style = if dir.state == DirectoryState::Unavailable {
        tag_style
    } else if changed {
        theme::focus().add_modifier(Modifier::BOLD)
    } else if draft {
        theme::primary_text()
    } else {
        theme::panel_caption()
    };
    Span::styled(text, style)
}

fn preview(panel: &WorkspacePanel, width: usize) -> (Vec<Line<'static>>, Vec<Line<'static>>) {
    let root = common_root(panel.actual.directories.iter().chain(&panel.draft));
    let mut header = Vec::new();
    if !root.is_empty() {
        header.push(root_line(root, width));
    }
    let mut lines = Vec::new();
    let actual = theme::panel_caption().add_modifier(Modifier::BOLD);
    let draft = theme::focus().add_modifier(Modifier::BOLD);
    let left = panel.actual.directories.len();
    let right = panel.draft.len();
    if width >= 56 {
        let half = (width - 3) / 2;
        let other = width - half - 3;
        let unicode = crate::terminal_env::TerminalEnv::current().unicode;
        let divider = |ch: &str| {
            let (bar, joint) = if unicode { ("─", ch) } else { ("-", "+") };
            Line::styled(
                format!("{}{joint}{}", bar.repeat(half + 1), bar.repeat(other + 1)),
                theme::panel_border(),
            )
        };
        let bar = Span::styled(if unicode { " │ " } else { " | " }, theme::panel_border());
        header.push(divider("┬"));
        header.push(Line::from(vec![
            Span::styled(pad_cell(tr(k::WS_ACTUAL_LIVE), half), actual),
            bar.clone(),
            Span::styled(pad_cell(tr(k::WS_DRAFT_PENDING), other), draft),
        ]));
        header.push(divider("┼"));
        for i in 0..left.max(right) {
            lines.push(Line::from(vec![
                preview_entry(panel, i, root, half, false),
                bar.clone(),
                preview_entry(panel, i, root, other, true),
            ]));
        }
        lines.push(divider("┴"));
    } else {
        header.push(rule(width));
        lines.push(Line::styled(tr(k::WS_ACTUAL_LIVE), actual));
        for i in 0..left {
            lines.push(Line::from(preview_entry(panel, i, root, width, false)));
        }
        lines.push(rule(width));
        lines.push(Line::styled(tr(k::WS_DRAFT_CHANGES), draft));
        for i in 0..right {
            lines.push(Line::from(preview_entry(panel, i, root, width, true)));
        }
    }
    lines.push(Line::default());
    if panel.nested() {
        lines.push(callout(tr(k::WS_NESTED), width, theme::page_warning()));
    }
    if display_width(tr(k::WS_PREVIEW_SESSIONS)) + 2 <= width {
        lines.push(callout(
            tr(k::WS_PREVIEW_SESSIONS),
            width,
            theme::page_warning(),
        ));
    }
    lines.extend(notices(panel, width));
    (header, lines)
}

fn micro_discard(panel: &WorkspacePanel, area: Rect) -> Vec<Line<'static>> {
    let width = usize::from(area.width);
    let mut lines = Vec::new();
    if area.height > 1 && display_width(tr(k::WS_TINY_ASK)) <= width {
        lines.push(Line::styled(tr(k::WS_TINY_ASK), theme::page_warning()));
    }
    if width >= 6 {
        let mut line = Line::default();
        for (selected, label) in [
            (!panel.discard, k::WS_MICRO_KEEP),
            (panel.discard, k::WS_MICRO_DISCARD),
        ] {
            let mark = if selected {
                theme::single_cell(|g| &g.selection_bar)
            } else {
                " "
            };
            line.push_span(Span::styled(mark, theme::focus()));
            let style = if selected {
                theme::selected_button_style()
            } else {
                theme::primary_text()
            };
            line.push_span(Span::styled(tr(label), style));
        }
        lines.push(line);
    } else {
        lines.push(Line::styled(
            if panel.discard { "D" } else { "K" },
            theme::focus().add_modifier(Modifier::BOLD),
        ));
    }
    lines
}

pub(in crate::render::frame) fn render(
    frame: &mut Frame<'_>,
    model: &mut TimelineModel,
    area: Rect,
) {
    use WorkspacePage::*;
    let sheet = ModalLayer::Workspace;
    if model.sheet.help == Some(sheet) {
        return actions(frame, model, area, sheet);
    }
    let row = model.sheet.action_row == Some(sheet);
    let tiny = model.selection_modal_tiny();
    let Some(panel) = &mut model.sheet.workspace else {
        return;
    };
    let mut layout = if tiny {
        compact_panel(frame, area)
    } else {
        SheetFrameLayout::page(area, model.screen_mode)
    };
    let width = usize::from(layout.body.width).max(1);
    let title = tr(match panel.page {
        Directories if width < 56 => k::WS_DIRECTORIES,
        Directories => k::WS_PAGE,
        Details => k::WS_DIRECTORY,
        Add => k::WS_ADD,
        Preview if width < 56 => k::WS_PREVIEW_SHORT,
        Preview => k::WS_PREVIEW_PAGE,
        Discard => k::WS_DISCARD_ASK,
    });
    let labels = if width < 15 {
        [tr(k::WS_TINY_KEEP), tr(k::WS_TINY_DISCARD)]
    } else {
        [tr(k::WS_KEEP), tr(k::WS_DISCARD)]
    };
    let rows = button_rows(labels, layout.body.width);
    if !tiny {
        let footer = match panel.page {
            Directories => list_footer(width, tr(k::WS_OVERVIEW_KEYS), row),
            Add => action_footer(
                width,
                &key_hints(width, &[tr(k::WS_ADD_KEYS), tr(k::WS_KEEP_KEY)]),
                false,
                panel.input.is_empty(),
                true,
            ),
            Preview => key_hints(
                width,
                &[
                    tr(k::WS_PREVIEW_KEYS),
                    tr(k::WS_EDIT_KEY),
                    &format!("? {}", tr(k::PAGE_HELP)),
                ],
            ),
            Details => details_keys(width, tr(k::MODEL_DETAILS_FOOTER)),
            Discard => choice_keys(
                width,
                rows > 1,
                tr(k::PAGE_ACCEPT),
                tr(k::WS_CONTINUE_KEY),
                false,
            ),
        };
        layout.paint_page(frame, title, &single_line(&panel.actual.id), &footer, false);
        paint_footer_focus(frame, &layout, row);
    }
    let mut targets = Vec::new();
    let mut discard_buttons = None;
    let mut body = layout.body;
    let lines = match panel.page {
        Directories => {
            let (lines, hits) = overview(panel, &mut layout, !row);
            targets = hits;
            let start = (panel.cursor + 1).saturating_sub(targets.len());
            paint_scroll_thumb(
                frame,
                layout.scrollbar,
                start..start + targets.len(),
                panel.draft.len(),
            );
            lines
        }
        Add => {
            let label = format!("{}  ", tr(k::WS_PATH));
            let rect = Rect::new(body.x, body.y, body.width, 1);
            model.sheet.search_cursor = Some(editor(frame, rect, &label, &panel.input));
            body.y += 1;
            body.height = body.height.saturating_sub(1);
            let mut rows = vec![Line::styled(
                tr(panel.notice.unwrap_or(k::WS_ADD_HINT)),
                if panel.notice.is_some() {
                    theme::warning()
                } else {
                    theme::panel_caption()
                },
            )];
            rows.extend(wrap_line(
                &Line::styled(tr(k::WS_ADD_INFO), theme::panel_caption()),
                width,
            ));
            rows
        }
        Details => details(panel, width),
        Preview => {
            let (mut header, mut rows) = preview(panel, width);
            let notice = panel.notice.map_or_else(
                || Line::styled(tr(k::WS_LOCAL), theme::panel_caption()),
                |key| {
                    Line::styled(
                        fitted_hint(body.width, key, k::WS_BLOCKED_SHORT),
                        theme::page_warning().add_modifier(Modifier::BOLD),
                    )
                },
            );
            let status = layout.reserve_body_tail(1, 0);
            frame.render_widget(Paragraph::new(notice), status);
            if header.len() + 2 <= usize::from(layout.body.height) {
                let top = layout.take_top(header.len() as u16);
                frame.render_widget(Paragraph::new(header), top);
            } else {
                header.append(&mut rows);
                rows = header;
            }
            body = layout.body;
            rows
        }
        Discard if tiny && (width < 9 || body.height < 3) => micro_discard(panel, body),
        Discard => {
            layout.body.height = layout.body.height.min(5 + rows);
            let tail = layout.reserve_body_tail(rows, 0);
            let amber = theme::page_warning();
            discard_buttons = Some(buttons(
                frame,
                tail,
                labels,
                panel.discard,
                (amber, theme::selected_button_style()),
            ));
            body = layout.body;
            let question = if display_width(tr(k::WS_DISCARD_ASK)) <= width {
                tr(k::WS_DISCARD_ASK)
            } else {
                tr(k::WS_TINY_ASK)
            };
            let mut lines = if tiny {
                vec![Line::styled(question, amber)]
            } else {
                wrap_line(
                    &Line::styled(tr(k::WS_DRAFT_ONLY), theme::primary_text()),
                    width,
                )
            };
            if tiny && body.height > 1 {
                lines.push(Line::styled(
                    choice_keys(
                        width,
                        rows > 1,
                        tr(k::PAGE_ACCEPT),
                        tr(k::WS_CONTINUE_KEY),
                        false,
                    ),
                    theme::panel_caption(),
                ));
            }
            lines
        }
    };
    let h = usize::from(body.height);
    panel.last_scroll = lines.len().saturating_sub(h);
    panel.scroll = panel.scroll.min(panel.last_scroll);
    if matches!(panel.page, Details | Preview) && panel.last_scroll > 0 {
        let track = Rect::new(body.right(), body.y, 1, body.height);
        paint_scroll_thumb(
            frame,
            Some(track),
            panel.scroll..panel.scroll + h,
            lines.len(),
        );
    }
    frame.render_widget(Paragraph::new(lines).scroll((panel.scroll as u16, 0)), body);
    let more = layout.footer.unwrap_or_default();
    model
        .sheet
        .runtime
        .sheet(frame.buffer_mut(), area, layout.panel, sheet, |ctx| {
            UiLeaf::default()
                .scrolling()
                .declare(ctx, "workspace", body);
            for (i, (rect, path)) in targets.iter().cloned().enumerate() {
                UiLeaf::click(UiIntent::Directory(path))
                    .scrolling()
                    .hover(rect)
                    .declare(ctx, format!("directory:{i}"), rect);
            }
            if let Some([keep, discard]) = discard_buttons {
                UiLeaf::click(UiIntent::DiscardChoice(false)).declare(ctx, "keep", keep);
                UiLeaf::click(UiIntent::DiscardChoice(true)).declare(ctx, "discard", discard);
            }
            UiLeaf::help().declare(ctx, "more", more);
        });
    model.sheet.panel = layout.panel;
    model.sheet.layout = layout;
    model.sheet.more = more;
}
