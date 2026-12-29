use super::*;
use crate::render::frame::chrome::fitted_hint;
use crate::render::sheet::paint_scroll_thumb;
use crate::render::tool::single_line;
use crate::selection::pad_cell;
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
    let compact;
    let path = if !root.is_empty()
        && let Some(rest) = path.strip_prefix(root)
        && (width < 40 || display_width(path) > width)
    {
        compact = format!("…{rest}");
        &compact
    } else {
        path
    };
    if display_width(path) > width
        && let Some((parent, name)) = path.rsplit_once('/')
        && let Some(room) = width.checked_sub(display_width(name) + 1)
        && room >= 3
    {
        let prefix = crate::selection::truncate(parent, room);
        return format!("{prefix}/{name}");
    }
    shorten_middle(path, width)
}

fn preview_path(path: &str, root: &str, width: usize) -> String {
    if display_width(path) <= width {
        return path.to_owned();
    }
    // Hide only whole shared directories. Never trade a distinguishing segment
    // for another level of the common prefix.
    let mut hidden = root;
    while let Some((parent, _)) = hidden.rsplit_once('/')
        && !parent.is_empty()
        && let Some(rest) = path.strip_prefix(parent)
        && display_width(rest) < width
    {
        hidden = parent;
    }
    short_path(path, hidden, width)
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
fn preview_shows_the_nearest_parent_that_fits_both_columns() {
    let root = "/work/商店 🧩/ReleaseCandidate";
    let api = format!("{root}/shop-api");
    assert_eq!(preview_path(&api, root, 31), "…/ReleaseCandidate/shop-api");
    assert_eq!(preview_path(&api, root, 18), "…/shop-api");
    assert_eq!(preview_path(&api, root, 60), api);
    for parent in ["east", "west"] {
        let name = format!("{parent}/app");
        assert_eq!(
            preview_path(&format!("{root}/{name}"), root, 15),
            format!("…/{name}")
        );
    }
}

fn overview_keys(panel: &WorkspacePanel, width: usize, row: bool) -> String {
    let back = if panel.changed() || !panel.input.is_empty() {
        tr(k::HINT_BACK)
    } else {
        tr(k::SHEET_CLOSE_HINT)
    };
    let open = tr(k::WS_OVERVIEW_KEYS);
    let short = format!("Enter {}", tr(k::FOCUS_VIEWER));
    let mut primary = if display_width(open) + 2 + display_width(back) <= width {
        key_hints(width, &[open, back])
    } else {
        key_hints(width, &[&short, back])
    };
    if width >= 60 && !row {
        for cmd in panel.commands() {
            let label = match cmd {
                PageCommand::Add => k::WS_SHORT_ADD,
                PageCommand::Remove => k::WS_SHORT_REMOVE,
                PageCommand::MakePrimary => k::WS_SHORT_PRIMARY,
                PageCommand::Preview => k::WS_SHORT_PREVIEW,
                _ => continue,
            };
            let hint = format!("  {} {}", cmd.binding().0, tr(label));
            let menu = display_width(tr(k::PAGE_ACTION_ROW)) + 4;
            if display_width(&primary) + display_width(&hint) + menu <= width {
                primary.push_str(&hint);
            }
        }
    }
    action_footer(width, &primary, row, true, false)
}

fn status(panel: &WorkspacePanel, width: usize) -> String {
    let mut parts = vec![tr(k::WS_LOCAL)];
    if panel.actual.read_only {
        parts.push(tr(k::WS_READ_ONLY));
    }
    if panel.changed() || !panel.input.is_empty() {
        parts.push(tr(k::WS_UNSAVED));
    }
    let full = parts.join(" · ");
    if display_width(&full) <= width {
        full
    } else {
        parts[0] = tr(k::WS_OFFLINE);
        parts.join(" ")
    }
}

fn directory(
    dir: &WorkspaceDirectory,
    root: &str,
    width: usize,
    main: bool,
    focus: bool,
) -> Line<'static> {
    let mut tail = String::new();
    if main {
        tail.push_str(tr(k::WS_MAIN));
        if dir.state != DirectoryState::Available {
            tail.push(' ');
        }
    }
    match dir.state {
        DirectoryState::Unavailable => tail.push_str(tr(k::WS_UNAVAILABLE)),
        DirectoryState::Unchecked => tail.push_str(tr(k::WS_UNCHECKED)),
        DirectoryState::Available => {}
    }
    let tag = if dir.state == DirectoryState::Unavailable {
        theme::warning().add_modifier(Modifier::BOLD)
    } else {
        theme::panel_caption()
    };
    let budget = width.saturating_sub(3 + display_width(&tail));
    let text = short_path(&dir.path, root, budget);
    let line = Line::from(vec![
        focus_marker(focus),
        Span::styled(pad_cell(&text, budget), theme::primary_text()),
        Span::styled(format!(" {tail}"), tag),
    ]);
    if focus { selected(line, width) } else { line }
}

fn overview(
    panel: &WorkspacePanel,
    layout: &mut SheetFrameLayout,
    focused: bool,
) -> (Vec<Line<'static>>, Vec<(Rect, String)>) {
    let width = layout.body.width as usize;
    let height = layout.body.height as usize;
    let root = common_root(panel.draft.iter());
    let mut lines = wrap_line(
        &Line::styled(status(panel, width), theme::panel_caption()),
        width.max(1),
    );
    if height >= 7 {
        lines.push(Line::styled(
            format!(
                "ID  {}",
                shorten_middle(&panel.actual.id, width.saturating_sub(4))
            ),
            theme::panel_caption(),
        ));
    }
    let mut tail = Vec::new();
    if !panel.actual.processes.is_empty() {
        let label = tr(k::WS_PROCESS);
        let names = panel.actual.processes.join(", ");
        tail.push(Line::from(vec![
            Span::styled(format!("{label}  "), theme::panel_caption()),
            Span::styled(
                shorten_middle(&names, width.saturating_sub(display_width(label) + 2)),
                theme::primary_text(),
            ),
        ]));
        tail.push(Line::styled(
            format!(
                "{} {}",
                theme::single_cell(|g| &g.timeline_notice),
                fitted_hint(
                    layout.body.width.saturating_sub(2),
                    k::WS_OLD_ACCESS,
                    k::WS_OLD_ACCESS_SHORT
                )
            ),
            theme::warning(),
        ));
    }
    tail.push(Line::styled(
        fitted_hint(layout.body.width, k::WS_POLICY, k::WS_POLICY_SHORT),
        theme::panel_caption(),
    ));
    let count = panel.draft.len();
    if height >= lines.len() + count + tail.len() + 2 {
        lines.push(Line::default());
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
        let mut line = directory(
            dir,
            root,
            width,
            index == 0,
            focused && panel.cursor == index,
        );
        if !focused && panel.cursor == index {
            line.spans[0] = Span::styled(
                marker(true, theme::single_cell(|g| &g.timeline_notice)),
                theme::panel_caption(),
            );
        }
        lines.push(line);
    }
    if count == 0 {
        lines.push(Line::styled(tr(k::WS_EMPTY), theme::panel_caption()));
    }
    if count > room
        && let Some((first, _)) = targets.first()
    {
        layout.scrollbar = Some(Rect::new(layout.panel.right() - 1, first.y, 1, room as u16));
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

fn preview(panel: &WorkspacePanel, width: usize) -> Vec<Line<'static>> {
    let root = common_root(panel.actual.directories.iter().chain(&panel.draft));
    let col = width.saturating_sub(3) / 2;
    let mut lines = Vec::new();
    for i in 0..panel.actual.directories.len().max(panel.draft.len()) {
        let old = panel.actual.directories.get(i);
        let new = panel.draft.get(i);
        let value = |item: Option<&WorkspaceDirectory>| {
            item.map_or_else(|| "—".into(), |dir| preview_path(&dir.path, root, col))
        };
        lines.push(Line::from(vec![
            Span::styled(pad_cell(&value(old), col), theme::panel_caption()),
            Span::styled(if old == new { "   " } else { " → " }, theme::focus()),
            Span::styled(
                value(new),
                if old == new {
                    theme::panel_caption()
                } else {
                    theme::primary_text().add_modifier(Modifier::BOLD)
                },
            ),
        ]));
    }
    lines.push(Line::default());
    if panel.nested() {
        lines.extend(wrap_line(
            &Line::styled(tr(k::WS_NESTED), theme::warning()),
            width,
        ));
    }
    for key in [
        k::WS_NEW_SESSION,
        k::WS_OLD_SESSION,
        k::WS_OLD_ACCESS,
        k::WS_POLICY,
    ] {
        lines.extend(wrap_line(
            &Line::styled(tr(key), theme::panel_caption()),
            width,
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
    let title = match panel.page {
        Directories => format!("{} · {}", tr(k::WS_TITLE), single_line(&panel.actual.name)),
        Details => tr(k::WS_DIRECTORY).into(),
        Add => tr(k::WS_ADD).into(),
        Preview => tr(k::WS_PREVIEW).into(),
        Discard => tr(k::WS_DISCARD).into(),
    };
    let mut spec = SheetFrameSpec {
        title,
        preferred_width: 66,
        footer: Some(String::new()),
        preferred_rows: match panel.page {
            Directories => panel.draft.len().max(1) + 8,
            Add => 6,
            Discard => 4,
            _ => 14,
        },
        ..Default::default()
    };
    let mut layout = if tiny {
        compact_panel(frame, area)
    } else {
        SheetFrameLayout::for_mode(area, &spec, model.screen_mode)
    };
    let width = usize::from(layout.body.width).max(1);
    let labels = if width < 15 {
        [tr(k::WS_TINY_KEEP), tr(k::WS_TINY_DISCARD)]
    } else {
        [tr(k::WS_KEEP), tr(k::WS_DISCARD)]
    };
    let rows = button_rows(labels, layout.body.width);
    if !tiny {
        spec.footer = Some(match panel.page {
            Directories => overview_keys(panel, width, row),
            Add => action_footer(
                width,
                &key_hints(width, &[tr(k::WS_ADD_KEYS), tr(k::WS_KEEP_KEY)]),
                false,
                panel.input.is_empty(),
                true,
            ),
            Preview => key_hints(width, &[tr(k::WS_PREVIEW_KEYS), tr(k::WS_EDIT_KEY)]),
            Details => details_keys(width, tr(k::MODEL_DETAILS_FOOTER)),
            Discard => choice_keys(
                width,
                rows > 1,
                tr(k::PAGE_ACCEPT),
                tr(k::WS_CONTINUE_KEY),
                false,
            ),
        });
        paint_sheet_frame(frame, &layout, &spec);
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
            let label = panel.notice.map_or_else(
                || tr(k::WS_LOCAL),
                |key| fitted_hint(body.width, key, k::WS_BLOCKED_SHORT),
            );
            let header = Line::from(vec![
                Span::styled(
                    pad_cell(tr(k::WS_ACTUAL), width.saturating_sub(3) / 2),
                    theme::panel_caption(),
                ),
                Span::styled(
                    format!("   {}", tr(k::WS_DRAFT)),
                    theme::primary_text().add_modifier(Modifier::BOLD),
                ),
            ]);
            let info = Line::styled(
                label,
                if panel.notice.is_some() {
                    theme::warning().add_modifier(Modifier::BOLD)
                } else {
                    theme::panel_caption()
                },
            );
            frame.render_widget(Paragraph::new(vec![info, header]), body);
            let skip = 2.min(body.height);
            body.y += skip;
            body.height -= skip;
            preview(panel, width)
        }
        Discard if tiny && (width < 9 || body.height < 3) => {
            let mut lines = Vec::new();
            if body.height > 1 && display_width(tr(k::WS_TINY_ASK)) <= width {
                lines.push(Line::styled(tr(k::WS_TINY_ASK), theme::warning()));
            }
            let (label, initial) = if panel.discard {
                (tr(k::WS_TINY_DISCARD), "D")
            } else {
                (tr(k::WS_TINY_KEEP), "K")
            };
            let line = if display_width(label) < width {
                format!("{}{label}", theme::single_cell(|g| &g.selection_bar))
            } else if display_width(label) == width {
                label.into()
            } else {
                initial.into()
            };
            lines.push(Line::styled(
                line,
                theme::focus().add_modifier(Modifier::BOLD),
            ));
            lines
        }
        Discard => {
            let tail = layout.reserve_body_tail(rows, 0);
            discard_buttons = Some(buttons(
                frame,
                tail,
                labels,
                panel.discard,
                theme::warning(),
            ));
            body = layout.body;
            let question = if display_width(tr(k::WS_DISCARD_ASK)) <= width {
                tr(k::WS_DISCARD_ASK)
            } else {
                tr(k::WS_TINY_ASK)
            };
            let mut lines = vec![Line::styled(question, theme::warning())];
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
        let track = Rect::new(layout.panel.right() - 1, body.y, 1, body.height);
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
