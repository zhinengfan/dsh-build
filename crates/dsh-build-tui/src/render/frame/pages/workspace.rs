use super::*;
use crate::render::frame::chrome::fitted_hint;
use crate::render::sheet::paint_scroll_thumb;
use crate::render::tool::single_line;
use crate::selection::right_cell;
use crate::tui::workspace::{
    DirectoryState, WorkspaceDirectory, WorkspacePage, WorkspacePanel, status_key,
};
use std::collections::{HashMap, HashSet};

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
    let mut parts = Vec::new();
    if !panel.connected() {
        parts.push(tr(k::WS_OFFLINE).to_owned());
    } else if panel.choices.len() > 1
        && let Some(index) = panel.choices.iter().position(|id| id == &panel.actual.id)
    {
        let tab = if panel.changed() || !panel.input.is_empty() {
            ""
        } else {
            "Tab "
        };
        parts.push(format!("{tab}{}/{}", index + 1, panel.choices.len()));
    }
    if panel.actual.read_only {
        parts.push(tr(k::WS_READ_ONLY).to_owned());
    }
    if panel.changed() || !panel.input.is_empty() {
        parts.push(tr(k::WS_UNSAVED).to_owned());
    }
    let status = parts.join(" · ");
    let room = width.saturating_sub(display_width(&status) + 4);
    let name = single_line(&panel.actual.name);
    let id = single_line(&panel.actual.id);
    if id.is_empty() {
        return Line::styled(truncate(tr(k::WS_TITLE), width), theme::panel_caption());
    }
    if room < 3 {
        return Line::styled(truncate(&status, width), theme::panel_caption());
    }
    let text = if room < 12 || name.is_empty() {
        shorten_middle(&id, room)
    } else {
        let id = shorten_middle(&id, room.saturating_sub(8).max(6));
        let name = shorten_middle(&name, room.saturating_sub(display_width(&id) + 3));
        format!("{name} · {id}")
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

fn notices(panel: &WorkspacePanel, width: usize, max_rows: usize) -> Vec<Line<'static>> {
    let amber = theme::page_warning();
    let mut tail = Vec::new();
    let room = width.saturating_sub(2);
    if !panel.actual.processes.is_empty() {
        let label = tr(k::WS_PROCESS);
        let names = single_line(&panel.actual.processes.join(", "));
        let mut process = format!("{label} {names}");
        let full = tr(k::WS_OLD_ACCESS);
        let access = if display_width(&process) + display_width(full) + 1 <= room {
            full
        } else {
            tr(k::WS_OLD_ACCESS_SHORT)
        };
        if display_width(&process) + display_width(access) + 1 <= room {
            process.push(' ');
            process.push_str(access);
        } else {
            tail.push(callout(&process, width, amber));
            process = access.into();
        }
        tail.push(callout(&process, width, amber));
        let other = 1 + usize::from(panel.actual.terminals_unknown);
        if tail.len() + other > max_rows || display_width(access) > room {
            tail.clear();
            tail.push(callout(tr(k::WS_PROCESS_COMPACT), width, amber));
        }
    }
    if panel.actual.terminals_unknown {
        tail.push(callout(tr(k::WS_TERMINALS_UNKNOWN), width, amber));
    }
    let policy = fitted_hint(room as u16, k::WS_POLICY, k::WS_POLICY_SHORT);
    tail.push(callout(
        if display_width(policy) <= room {
            policy
        } else {
            tr(k::WS_POLICY_COMPACT)
        },
        width,
        amber,
    ));
    tail.truncate(max_rows);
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
    if panel.connected() && height >= 8 {
        let session = &panel.actual.session;
        let narrow = width < 56;
        let owner = session.owner();
        let positions = [
            (
                if narrow { k::WS_LINK } else { k::WS_OWNER },
                Some(owner.as_str()),
            ),
            (
                if narrow {
                    k::WS_START_SHORT
                } else {
                    k::WS_START
                },
                session.start_directory.as_deref(),
            ),
            (
                if narrow {
                    k::WS_WORKING_SHORT
                } else {
                    k::WS_WORKING
                },
                session.working_directory.as_deref(),
            ),
        ];
        let count = if height >= 12 { positions.len() } else { 1 };
        for (label, path) in positions.into_iter().take(count) {
            lines.push(field_line(
                tr(label),
                if narrow { 10 } else { 20 },
                &single_line(path.unwrap_or(tr(k::PAGE_UNKNOWN))),
                theme::panel_caption(),
                width,
            ));
        }
    }
    let notice = panel.notice.or_else(|| {
        panel
            .actual
            .unavailable_reason
            .as_deref()
            .and_then(status_key)
    });
    // The directory list scrolls independently. Reserve a row for the
    // selection and budget the warnings before optional header lines.
    let room = height.saturating_sub(lines.len() + 1 + usize::from(notice.is_some()));
    let mut tail = notices(panel, width, room);
    let root = if !root.is_empty() && room > tail.len() {
        lines.push(root_line(root, width));
        root
    } else {
        ""
    };
    if height >= 6 && room > tail.len() + usize::from(!root.is_empty()) {
        lines.push(rule(width));
    }
    if let Some(key) = notice {
        let style = if matches!(key, k::WS_SAVED | k::WS_VERIFIED) {
            theme::focus()
        } else {
            theme::page_warning()
        };
        lines.push(callout(tr(key), width, style));
    }
    if height > lines.len() + 1 + tail.len()
        && panel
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
    let row_width = if count > room {
        width.saturating_sub(2)
    } else {
        width
    };
    let mut targets = Vec::new();
    for (index, dir) in panel.draft.iter().enumerate().skip(start).take(room) {
        let rect = Rect::new(
            layout.body.x,
            layout.body.y + lines.len() as u16,
            row_width as u16,
            1,
        );
        targets.push((rect, dir.path.clone()));
        let (tag, style) = directory_tag(dir, index == 0);
        let tag_width = display_width(&tag).max(8).min(row_width.saturating_sub(7));
        let path_width = row_width.saturating_sub(2 + tag_width);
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
            row_width,
            selected && focused,
            selected && !focused,
        ));
    }
    if count == 0 && panel.actual.unavailable_reason.is_none() {
        lines.push(Line::styled(tr(k::WS_EMPTY), theme::panel_caption()));
    }
    if count > room
        && let Some((first, _)) = targets.first()
    {
        layout.scrollbar = Some(Rect::new(
            layout.body.right().saturating_sub(1),
            first.y,
            1,
            room as u16,
        ));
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
                single_line(value.unwrap_or(tr(k::PAGE_UNKNOWN))),
                theme::primary_text(),
            ),
            width,
        ));
    };
    field("ID", Some(&panel.actual.id));
    field(tr(k::WS_ENV_ID), panel.actual.environment_id.as_deref());
    field(
        tr(k::WS_MAIN),
        panel.actual.directories.first().map(|d| d.path.as_str()),
    );
    field(
        tr(k::WS_PATH),
        panel.draft.get(panel.cursor).map(|d| d.path.as_str()),
    );
    let session = &panel.actual.session;
    field(tr(k::WS_OWNER), Some(&session.owner()));
    field(tr(k::WS_START), session.start_directory.as_deref());
    field(tr(k::WS_WORKING), session.working_directory.as_deref());
    if !panel.actual.affected_session_ids.is_empty() {
        field(
            &tw!(k::WS_AFFECTED, "count" => panel.actual.affected_session_ids.len()),
            Some(&panel.actual.affected_session_ids.join(", ")),
        );
    }
    for process in &panel.actual.processes {
        field(tr(k::WS_PROCESS), Some(process));
    }
    rows
}

// Preserve the longest ordered run of existing paths. A new main only
// changes the role of two rows, and availability is not a directory edit.
fn changed_rows(actual: &[WorkspaceDirectory], draft: &[WorkspaceDirectory]) -> Vec<bool> {
    let positions: HashMap<_, _> = actual
        .iter()
        .enumerate()
        .map(|(i, d)| (&d.path, i))
        .collect();
    let mut tails: Vec<(usize, usize)> = Vec::new();
    let mut previous = vec![None; draft.len()];
    for (i, dir) in draft.iter().enumerate() {
        let Some(&rank) = positions.get(&dir.path) else {
            continue;
        };
        if (rank == 0) != (i == 0) {
            continue;
        }
        let at = tails.partition_point(|&(value, _)| value < rank);
        previous[i] = at.checked_sub(1).map(|j| tails[j].1);
        if at == tails.len() {
            tails.push((rank, i));
        } else {
            tails[at] = (rank, i);
        }
    }
    let mut changed = vec![true; draft.len()];
    let mut cursor = tails.last().map(|&(_, i)| i);
    while let Some(i) = cursor {
        changed[i] = false;
        cursor = previous[i];
    }
    changed
}

fn summary(panel: &WorkspacePanel) -> String {
    let before: HashSet<_> = panel.actual.directories.iter().map(|d| &d.path).collect();
    let after: HashSet<_> = panel.draft.iter().map(|d| &d.path).collect();
    let added = after.difference(&before).count();
    let removed = before.difference(&after).count();
    let mut parts = Vec::new();
    if panel.actual.directories.first().map(|d| &d.path) != panel.draft.first().map(|d| &d.path) {
        parts.push(tr(k::WS_MAIN_CHANGED).to_owned());
    }
    if added != 0 || removed != 0 {
        parts.push(tw!(k::WS_DELTA, "add" => added, "remove" => removed));
    } else if parts.is_empty() && panel.changed() {
        parts.push(tr(k::WS_REORDERED).to_owned());
    }
    if !panel.input.is_empty() {
        parts.push(tr(k::WS_UNSTAGED).to_owned());
    }
    parts.join(" · ")
}

fn preview_entry(
    panel: &WorkspacePanel,
    index: usize,
    root: &str,
    width: usize,
    changes: Option<&[bool]>,
) -> Span<'static> {
    let actual = &panel.actual.directories;
    let draft = changes.is_some();
    let items = if draft { &panel.draft } else { actual };
    let Some(dir) = items.get(index) else {
        return Span::raw(" ".repeat(width));
    };
    let changed = changes.is_some_and(|flags| flags[index]);
    let (tag, tag_style) = directory_tag(dir, index == 0);
    let mark = if !draft {
        ""
    } else if changed {
        " *"
    } else {
        "  "
    };
    let digits = actual.len().max(panel.draft.len()).to_string().len();
    let number = format!("{:>digits$}. ", index + 1);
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
    let changes = changed_rows(&panel.actual.directories, &panel.draft);
    let live = if panel.connected() && panel.actual.revision.is_none() {
        tr(k::WS_LAST_ACTUAL)
    } else {
        tr(k::WS_ACTUAL_LIVE)
    };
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
            Span::styled(pad_cell(live, half), actual),
            bar.clone(),
            Span::styled(pad_cell(tr(k::WS_DRAFT_PENDING), other), draft),
        ]));
        header.push(divider("┼"));
        for i in 0..left.max(right) {
            lines.push(Line::from(vec![
                preview_entry(panel, i, root, half, None),
                bar.clone(),
                preview_entry(panel, i, root, other, Some(&changes)),
            ]));
        }
        lines.push(divider("┴"));
    } else {
        header.push(rule(width));
        lines.push(Line::styled(live, actual));
        for i in 0..left {
            lines.push(Line::from(preview_entry(panel, i, root, width, None)));
        }
        lines.push(rule(width));
        lines.push(Line::styled(tr(k::WS_DRAFT_CHANGES), draft));
        for i in 0..right {
            lines.push(Line::from(preview_entry(
                panel,
                i,
                root,
                width,
                Some(&changes),
            )));
        }
    }
    let affected = &panel.actual.affected_session_ids;
    let mut notes = vec![
        tw!(k::WS_AFFECTED, "count" => affected.len()),
        summary(panel),
    ];
    notes.retain(|s| !s.is_empty());
    lines.extend(wrap_line(
        &Line::styled(notes.join(" · "), theme::panel_caption()),
        width,
    ));
    if panel.nested() {
        lines.push(callout(tr(k::WS_NESTED), width, theme::page_warning()));
    }
    for key in [
        k::WS_PREVIEW_SESSIONS,
        k::WS_SCOPE,
        k::WS_PERMISSIONS,
        k::WS_RESIDENT,
        k::WS_VERSION,
    ] {
        let text = Line::raw(tr(key));
        for line in wrap_line(&text, width.saturating_sub(2).max(1)) {
            lines.push(callout(&line.to_string(), width, theme::page_warning()));
        }
    }
    lines.extend(notices(panel, width, usize::MAX));
    for session in affected {
        lines.extend(wrap_line(
            &Line::styled(single_line(session), theme::panel_caption()),
            width,
        ));
    }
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
            Directories if panel.draft.is_empty() => {
                action_footer(width, tr(k::HINT_BACK), row, true, false)
            }
            Directories => list_footer(width, tr(k::WS_OVERVIEW_KEYS), row),
            Add => action_footer(
                width,
                &key_hints(width, &[tr(k::WS_ADD_KEYS), tr(k::WS_KEEP_KEY)]),
                false,
                panel.input.is_empty(),
                true,
            ),
            Preview if panel.saving() => format!("↑↓ {}", tr(k::SHEET_SCROLL_ROWS)),
            Preview => key_hints(
                width,
                &[
                    tr(if panel.can_save() {
                        k::WS_PREVIEW_KEYS
                    } else {
                        k::WS_RECHECK
                    }),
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
        Details => {
            let rows = details(panel, width);
            if rows.len() > usize::from(body.height) {
                body.width = body.width.saturating_sub(2);
                layout.body = body;
                details(panel, usize::from(body.width))
            } else {
                rows
            }
        }
        Preview => {
            let (mut header, mut rows) = preview(panel, width);
            // Leave one cell on either side of the thumb only when the table scrolls.
            if header.len() + rows.len() + 1 > usize::from(body.height) {
                layout.body.width = layout.body.width.saturating_sub(2);
                (header, rows) = preview(panel, usize::from(layout.body.width));
            }
            let notice = panel.notice.map_or_else(
                || {
                    Line::styled(
                        tr(if panel.connected() {
                            k::WS_UNSAVED
                        } else {
                            k::WS_LOCAL
                        }),
                        theme::panel_caption(),
                    )
                },
                |key| {
                    Line::styled(
                        truncate(tr(key), width),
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
            if !tiny && lines.len() < usize::from(body.height) {
                lines.push(callout(&summary(panel), width, amber));
            }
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
        let track = Rect::new(body.right() + u16::from(!tiny), body.y, 1, body.height);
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

#[test]
fn workspace_change_marks_follow_paths_not_offsets_or_availability() {
    let dirs = |names: &str| {
        names
            .split_whitespace()
            .map(|path| WorkspaceDirectory {
                path: path.to_owned(),
                physical: None,
                state: DirectoryState::Available,
            })
            .collect::<Vec<_>>()
    };
    let before = dirs("a b c d");
    assert_eq!(
        changed_rows(&before, &dirs("a new b c d")),
        [false, true, false, false, false]
    );
    assert_eq!(changed_rows(&before, &dirs("a c d")), [false, false, false]);
    assert_eq!(
        changed_rows(&before, &dirs("c a b d")),
        [true, true, false, false]
    );
    assert_eq!(
        changed_rows(&before, &dirs("a d b c")),
        [false, true, false, false]
    );
    let mut draft = before.clone();
    draft[1].state = DirectoryState::Unavailable;
    assert_eq!(changed_rows(&before, &draft), [false; 4]);
}
