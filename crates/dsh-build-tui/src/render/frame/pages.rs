use super::*;
use crate::render::sheet::SheetFrameLayout;
use crate::selection::{
    display_width, field_line, focus_marker, marker, pad_cell, page_row, shorten_middle, truncate,
};
use crate::shortcuts::{PageCommand, ShortcutRegistry};
use crate::terminal::Frame;
use crate::theme;
use crate::tui::DeleteDecision;
use crate::tui::modal_sheet::ModalLayer;
use crate::tui::session_delete::DeleteStatus;
use crate::tui::ui_runtime::{UiIntent, UiLeaf};

pub(super) mod auxiliary;
pub(super) mod model_image;
mod workspace;
pub(super) use workspace::render as workspace;

/// Each entry is a complete key and action. Drop optional entries as a unit.
pub(super) fn key_hints(width: usize, entries: &[&str]) -> String {
    let mut line = String::new();
    for entry in entries {
        let used = display_width(&line) + display_width(entry);
        let gap = if line.is_empty() {
            ""
        } else if used + 2 <= width {
            "  "
        } else {
            " "
        };
        if !entry.is_empty() && used + gap.len() <= width {
            line.push_str(gap);
            line.push_str(entry);
        }
    }
    line
}

fn choice_keys(width: usize, stacked: bool, accept: &str, back: &str, help: bool) -> String {
    let arrows = if stacked { "↑↓" } else { "←→" };
    let select = format!(
        "{arrows} {}",
        tr(if help { k::PAGE_SWITCH } else { k::PAGE_SELECT })
    );
    let extra = format!("? {}", tr(k::PAGE_HELP));
    let full = format!("{select}  {accept}  {back}");
    if display_width(&full) <= width {
        key_hints(width, &[&full, if help { &extra } else { "" }])
    } else {
        key_hints(width, &[accept, back, &select])
    }
}

pub(super) fn details_keys(width: usize, full: &str) -> String {
    if display_width(full) <= width {
        full.into()
    } else {
        key_hints(width, &[tr(k::HINT_BACK), tr(k::HINT_SCROLL)])
    }
}

pub(super) fn action_footer(
    width: usize,
    primary: &str,
    focused: bool,
    empty: bool,
    editing: bool,
) -> String {
    action_keys(
        width,
        primary,
        focused,
        empty,
        editing,
        tr(k::PAGE_ACTION_ROW),
    )
}

pub(super) fn action_keys(
    width: usize,
    primary: &str,
    focused: bool,
    empty: bool,
    editing: bool,
    menu: &str,
) -> String {
    if focused {
        let marker = theme::single_cell(|g| &g.selection_bar);
        let open = tr(k::PAGE_OPEN);
        let row = format!("{marker} {menu}  {open}");
        return if display_width(&row) <= width {
            key_hints(width, &[&row, tr(k::HINT_BACK)])
        } else {
            format!("{marker} {open}")
        };
    }
    let help = format!(
        "{} {}",
        if empty { "?" } else { "Ctrl+." },
        tr(k::PAGE_HELP)
    );
    let direct = format!("Ctrl+L {menu}");
    let short = format!("→ {menu}");
    let action = if !editing && display_width(primary) + display_width(&direct) + 2 > width {
        &short
    } else {
        &direct
    };
    key_hints(width, &[primary, action, &help])
}

pub(super) fn list_footer(width: usize, confirm: &str, focused: bool) -> String {
    if focused {
        return action_footer(width, "", true, true, false);
    }
    let movement = tr(k::PAGE_ARROWS);
    if width < 56 {
        let help = format!("? {}", tr(k::PAGE_HELP));
        return if display_width(movement) + display_width(confirm) + display_width(&help) + 4
            <= width
        {
            key_hints(width, &[movement, confirm, &help])
        } else {
            key_hints(width, &[confirm, &help])
        };
    }
    action_footer(
        width,
        &key_hints(width, &[movement, confirm]),
        false,
        true,
        false,
    )
}

pub(super) fn rule(width: usize) -> Line<'static> {
    let ch = if crate::terminal_env::TerminalEnv::current().unicode {
        "─"
    } else {
        "-"
    };
    Line::styled(ch.repeat(width), theme::panel_border())
}

pub(super) fn paint_footer_focus(frame: &mut Frame<'_>, layout: &SheetFrameLayout, focused: bool) {
    if let Some(footer) = layout.footer {
        let style = if focused {
            theme::focus().add_modifier(Modifier::BOLD)
        } else {
            theme::panel_caption()
        };
        frame.buffer_mut().set_style(footer, style);
    }
}

pub(super) fn editor(
    frame: &mut Frame<'_>,
    rect: Rect,
    label: &str,
    input: &crate::list_input::QueryEditor,
) -> Position {
    let mut line = Line::from(vec![
        focus_marker(true),
        Span::styled(label.to_owned(), theme::focus()),
    ]);
    let width = usize::from(rect.width).saturating_sub(line.width() + 1);
    let (before, after) = input.viewport(width);
    let offset = line.width() + display_width(before);
    line.push_span(Span::styled(
        format!("{before}{after}"),
        theme::primary_text(),
    ));
    frame.render_widget(PanelClear, rect);
    frame.render_widget(Paragraph::new(line).style(theme::panel_surface()), rect);
    let pos = Position::new(
        rect.x + (offset as u16).min(rect.width.saturating_sub(1)),
        rect.y,
    );
    frame.set_cursor_position(pos);
    pos
}

pub(super) fn actions(
    frame: &mut Frame<'_>,
    model: &mut TimelineModel,
    area: Rect,
    sheet: ModalLayer,
) {
    let commands = ShortcutRegistry::page(model, sheet);
    let mut layout = SheetFrameLayout::page(area, model.screen_mode);
    let width = usize::from(layout.body.width);
    let parent = tr(if sheet == ModalLayer::Workspace {
        k::WS_TITLE
    } else {
        k::MODEL_SCOPE_TITLE
    });
    let title = format!("{} · {parent}", tr(k::PAGE_ACTIONS));
    let footer = choice_keys(width, true, tr(k::PAGE_RUN), tr(k::HINT_BACK), false);
    let back = tr(k::HINT_BACK);
    let badge = if display_width(&title) + display_width(back) + 3 <= width {
        back
    } else {
        ""
    };
    layout.paint_page(frame, &title, badge, &footer, false);
    if layout.body.height >= 8 {
        let top = layout.take_top(2);
        frame.render_widget(
            Paragraph::new(tr(k::PAGE_CHOOSE)).style(theme::panel_caption()),
            top,
        );
    }
    let body = layout.body;
    let room = width.saturating_sub(crate::selection::MARKER_GUTTER);
    let key_width = if width >= 46 {
        15
    } else if width >= 30 {
        13
    } else {
        7
    };
    let command_line = |command: PageCommand, focused: bool, disabled: bool| {
        let (mut key, mut label) = command.binding();
        if command == PageCommand::Details && sheet == ModalLayer::Workspace {
            key = if key_width >= 13 {
                "Enter/Ctrl+O"
            } else {
                "Enter"
            };
        }
        if key_width + display_width(label) > room {
            label = match command {
                PageCommand::Details => tr(k::FOCUS_VIEWER),
                PageCommand::Remove => tr(k::WS_SHORT_REMOVE),
                PageCommand::MakePrimary => tr(k::WS_SHORT_PRIMARY),
                PageCommand::Preview => tr(k::WS_SHORT_PREVIEW),
                PageCommand::Add => tr(k::WS_SHORT_ADD),
                _ => label,
            };
        }
        let caption = theme::panel_caption();
        page_row(
            vec![
                Span::styled(pad_cell(key, key_width), caption),
                Span::styled(
                    truncate(label, room.saturating_sub(key_width)),
                    if disabled {
                        caption
                    } else {
                        theme::primary_text()
                    },
                ),
            ],
            width,
            focused,
            false,
        )
    };
    let unavailable = model
        .sheet
        .workspace
        .as_ref()
        .and_then(|p| p.unavailable_reason());
    let mut offsets = Vec::new();
    let mut lines = Vec::new();
    for (i, &cmd) in commands.iter().enumerate() {
        offsets.push(lines.len());
        lines.push(command_line(cmd, model.sheet.action_index == i, false));
        // A disabled row and its explanation never become keyboard or pointer targets.
        if cmd == PageCommand::Add
            && let Some(reason) = unavailable
        {
            let disabled = if reason == k::WS_FIRST_LOCK {
                PageCommand::Remove
            } else {
                PageCommand::MakePrimary
            };
            lines.push(command_line(disabled, false, true));
            let text = format!(
                "{} {}",
                theme::single_cell(|g| &g.timeline_notice),
                tr(reason)
            );
            let indent = if display_width(&text) + key_width + 2 <= width {
                2 + key_width
            } else {
                key_width
            };
            if display_width(&text) + indent <= width {
                lines.push(Line::styled(
                    format!("{}{text}", " ".repeat(indent)),
                    theme::page_warning(),
                ));
            } else {
                lines.extend(wrap_line(&Line::styled(text, theme::page_warning()), width));
            }
        }
    }
    if model.result_help_available(crate::tui::ResultHelpSource::Sheet(sheet)) {
        lines.push(Line::styled(
            format!("D  {}", tr(k::RESULT_READ_HELP)),
            theme::info(),
        ));
    }
    lines.push(Line::default());
    if commands.len() > 1 && display_width(tr(k::PAGE_MOVE)) <= width {
        lines.push(Line::styled(tr(k::PAGE_MOVE), theme::panel_caption()));
    }
    lines.push(Line::styled(
        format!("? / Ctrl+. {}", tr(k::PAGE_HELP)),
        theme::panel_caption(),
    ));
    let selected = offsets.get(model.sheet.action_index).copied().unwrap_or(0);
    let start = (selected + 1).saturating_sub(usize::from(body.height));
    frame.render_widget(Paragraph::new(lines).scroll((start as u16, 0)), body);
    let visible: Vec<_> = commands
        .iter()
        .zip(offsets)
        .filter_map(|(&cmd, offset)| {
            let row = offset.checked_sub(start)?;
            (row < usize::from(body.height))
                .then(|| (cmd, Rect::new(body.x, body.y + row as u16, body.width, 1)))
        })
        .collect();
    layout.row_rects = visible.iter().map(|(_, rect)| *rect).collect();
    let more = layout.footer.unwrap_or_default();
    model
        .sheet
        .runtime
        .sheet(frame.buffer_mut(), area, layout.panel, sheet, |ctx| {
            UiLeaf::default().scrolling().declare(ctx, "actions", body);
            for (i, (cmd, rect)) in visible.iter().copied().enumerate() {
                UiLeaf::click(UiIntent::PageAction(cmd))
                    .scrolling()
                    .hover(rect)
                    .declare(ctx, format!("action:{i}"), rect);
            }
            UiLeaf::help().declare(ctx, "more", more);
        });
    model.sheet.more = more;
    model.sheet.panel = layout.panel;
    model.sheet.layout = layout;
}

fn callout(text: &str, width: usize, style: Style) -> Line<'static> {
    let bar = if crate::terminal_env::TerminalEnv::current().unicode {
        "│"
    } else {
        "|"
    };
    Line::styled(
        format!("{bar} {}", truncate(text, width.saturating_sub(2))),
        style,
    )
}

const BUTTON_GAP: usize = 4;

fn button_rows(labels: [&str; 2], width: u16) -> u16 {
    let used: usize = labels
        .into_iter()
        .map(|s| display_width(s) + crate::selection::MARKER_GUTTER + 4)
        .sum();
    if used + BUTTON_GAP > usize::from(width) {
        2
    } else {
        1
    }
}

fn compact_panel(frame: &mut Frame<'_>, area: Rect) -> SheetFrameLayout {
    frame.render_widget(PanelClear, area);
    frame.render_widget(Block::default().style(theme::panel_surface()), area);
    SheetFrameLayout {
        backdrop: area,
        panel: area,
        body: area,
        ..Default::default()
    }
}

fn buttons(
    frame: &mut Frame<'_>,
    rect: Rect,
    labels: [&str; 2],
    second: bool,
    styles: (Style, Style),
) -> [Rect; 2] {
    choice_buttons(frame, rect, labels, second, theme::primary_text(), styles)
}

fn choice_buttons(
    frame: &mut Frame<'_>,
    rect: Rect,
    labels: [&str; 2],
    second: bool,
    first_gutter: Style,
    (accent, armed): (Style, Style),
) -> [Rect; 2] {
    let mut x = rect.x;
    let mut y = rect.y;
    let mut areas = [Rect::default(); 2];
    for (i, text) in labels.into_iter().enumerate() {
        let focused = (i == 1) == second;
        let style = match (i, focused) {
            (0, true) => theme::selected_button_style(),
            (0, false) => theme::primary_text(),
            (_, true) => armed,
            (_, false) => accent,
        };
        let gutter = if i == 0 { first_gutter } else { accent };
        let space = usize::from(rect.width).saturating_sub(crate::selection::MARKER_GUTTER);
        let label = match space.saturating_sub(display_width(text)) {
            4.. => format!("[ {text} ]"),
            2.. => format!("[{text}]"),
            _ => text.to_owned(),
        };
        let line = Line::from(vec![
            Span::styled(
                marker(focused, theme::single_cell(|g| &g.selection_bar)),
                gutter.add_modifier(Modifier::BOLD),
            ),
            Span::styled(label, style),
        ]);
        let width = (line.width() as u16).min(rect.right().saturating_sub(x));
        areas[i] = Rect::new(x, y, width, rect.height.min(1));
        if !areas[i].is_empty() {
            frame.render_widget(Paragraph::new(line), areas[i]);
        }
        if rect.height > 1 {
            y += 1;
        } else {
            x = x.saturating_add(width + BUTTON_GAP as u16);
        }
    }
    areas
}

pub(super) fn delete_session(frame: &mut Frame<'_>, model: &mut TimelineModel, area: Rect) {
    use crate::render::tool::single_line;
    let sheet = ModalLayer::DeleteSession;
    let help = model.sheet.help == Some(sheet);
    let Some(prompt) = &mut model.sheet.delete else {
        return;
    };
    if !prompt.confirming() {
        return delete_status(frame, model, area);
    }
    let mut layout = SheetFrameLayout::page(area, model.screen_mode);
    let width = usize::from(layout.body.width);
    let labels = [tr(k::MCP_CANCEL), tr(k::DELETE_CONFIRM)];
    let rows = button_rows(labels, layout.body.width);
    let space = usize::from(layout.body.height.saturating_sub(rows));
    let id = single_line(&prompt.id);
    let title = single_line(&prompt.title);
    let title = if title.is_empty() {
        tr(k::PAGE_UNKNOWN)
    } else {
        &title
    };
    let narrow = width < 40;
    let compact = space < 5;
    let (heading, badge) = if compact {
        (tr(k::DELETE_TINY), id.as_str())
    } else if narrow {
        (tr(k::DELETE_TINY), "")
    } else if display_width(tr(k::DELETE_TITLE)) + display_width(tr(k::DELETE_BADGE)) + 3 > width {
        (tr(k::DELETE_SHORT_TITLE), tr(k::DELETE_BADGE))
    } else {
        (tr(k::DELETE_TITLE), tr(k::DELETE_BADGE))
    };
    let footer = if help {
        tr(k::DELETE_HELP_BACK).to_owned()
    } else if width < 24 && rows > 1 {
        tr(k::DELETE_KEYS_SHORT).to_owned()
    } else {
        choice_keys(
            width,
            rows > 1,
            tr(k::PAGE_ACCEPT),
            tr(k::PAGE_CANCEL),
            true,
        )
    };
    let full_badge = layout.paint_page(frame, heading, badge, &footer, true);
    if compact {
        // The only visible copy of the session ID shares this row.
        layout.header = Rect::new(layout.panel.x, layout.panel.y, layout.panel.width, 1);
    }
    let danger = theme::destructive_styles();
    let mut lines = Vec::new();
    let primary = theme::primary_text().add_modifier(Modifier::BOLD);
    let mut id_visible = compact && full_badge;
    let mut id_lines = |label: &str, indent: usize| {
        let style = theme::panel_caption();
        let mut rows = crate::fullscreen::wrap_plain(&id, width.saturating_sub(indent), style);
        id_visible = rows.iter().all(|row| indent + row.width() <= width);
        for (index, row) in rows.iter_mut().enumerate() {
            let label = if index == 0 { label } else { "" };
            row.spans
                .insert(0, Span::styled(pad_cell(label, indent), style));
        }
        rows
    };
    if compact || narrow {
        if !compact && space >= 8 {
            lines.push(Line::styled(tr(k::DELETE_COMPACT), theme::page_warning()));
            lines.push(rule(width));
        }
        if !compact || space >= 4 {
            lines.push(Line::styled(shorten_middle(title, width), primary));
        }
        if !compact {
            lines.extend(id_lines("ID", 4));
        }
        lines.push(Line::styled(tr(k::DELETE_TINY_RULE), theme::primary_text()));
        if space >= 3 {
            lines.push(Line::styled(tr(k::DELETE_TINY_KEEP), theme::success()));
        }
    } else {
        let indent = if width >= 56 { 14 } else { 10 }.max(display_width(tr(k::DELETE_WITH)) + 1);
        lines.push(field_line(
            tr(k::DELETE_NAME),
            indent,
            title,
            primary,
            width,
        ));
        lines.extend(id_lines(tr(k::DELETE_ID), indent));
        if space >= 6 {
            lines.push(rule(width));
        }
        lines.push(field_line(
            tr(k::DELETE_WITH),
            indent,
            tr(k::DELETE_RELATED),
            theme::primary_text(),
            width,
        ));
        let keep = if display_width(tr(k::DELETE_PRESERVED)) + indent <= width {
            k::DELETE_PRESERVED
        } else {
            k::DELETE_KEEP_NARROW
        };
        lines.push(field_line(
            tr(k::DELETE_KEEP),
            indent,
            tr(keep),
            theme::success(),
            width,
        ));
    }
    let warning = [
        k::DELETE_WARNING,
        k::DELETE_IRREVERSIBLE,
        k::DELETE_SHORT_WARNING,
    ]
    .into_iter()
    .map(tr)
    .find(|s| display_width(s) + 2 <= width)
    .unwrap_or(tr(k::DELETE_SHORT_WARNING));
    let work = if prompt.message.is_empty() {
        Vec::new()
    } else {
        wrap_line(
            &Line::styled(single_line(&prompt.message), theme::page_warning()),
            width,
        )
    };
    if space >= lines.len() + work.len() + 3 {
        lines.push(Line::default());
    }
    lines.push(callout(
        warning,
        width,
        danger.0.add_modifier(Modifier::BOLD),
    ));
    if !id_visible || id.is_empty() || id != prompt.id || lines.len() + work.len() > space {
        // Confirmation requires the complete ID and the entire local work warning.
        prompt.reset();
        layout = SheetFrameLayout::page(area, model.screen_mode);
        layout.paint_page(frame, heading, "", tr(k::HINT_BACK), true);
        let notice = wrap_line(
            &Line::styled(tr(k::DELETE_RESIZE), theme::page_warning()),
            width,
        );
        frame.render_widget(Paragraph::new(notice), layout.body);
        model
            .sheet
            .runtime
            .sheet(frame.buffer_mut(), area, layout.panel, sheet, |_| {});
        model.sheet.more = Rect::default();
        model.sheet.panel = layout.panel;
        model.sheet.layout = layout;
        return;
    }
    lines.extend(work);
    let body = layout.body;
    let above = space.min(lines.len() + 2);
    layout.body.height = above as u16;
    frame.render_widget(Paragraph::new(lines), layout.body);
    let tail = Rect::new(body.x, layout.body.bottom(), body.width, rows);
    let targets = choice_buttons(
        frame,
        tail,
        labels,
        prompt.focus == DeleteDecision::Confirm,
        theme::focus(),
        danger,
    );
    let info = if help {
        k::DELETE_HELP
    } else {
        k::DELETE_LOCAL
    };
    let mut note = wrap_line(&Line::styled(tr(info), theme::panel_caption()), width);
    if help {
        let keys = wrap_line(
            &Line::styled(tr(k::DELETE_HELP_KEYS), theme::primary_text()),
            width,
        );
        if space > above + note.len() + keys.len() {
            note.splice(0..0, keys);
        }
    }
    if !help && display_width(tr(k::DELETE_LOCAL)) > width {
        note = vec![Line::styled(
            tr(k::DELETE_LOCAL_SHORT),
            theme::panel_caption(),
        )];
    }
    if space > above + note.len() && note.iter().all(|line| line.width() <= width) {
        let h = note.len() as u16;
        frame.render_widget(
            Paragraph::new(note),
            Rect::new(body.x, body.bottom() - h, body.width, h),
        );
    }
    prompt.visible = !help;
    let more = layout.footer.unwrap_or_default();
    model
        .sheet
        .runtime
        .sheet(frame.buffer_mut(), area, layout.panel, sheet, |ctx| {
            for (choice, rect) in [DeleteDecision::Cancel, DeleteDecision::Confirm]
                .into_iter()
                .zip(targets)
            {
                UiLeaf::click(UiIntent::DeleteChoice(choice)).declare(
                    ctx,
                    format!("delete:{choice:?}"),
                    rect,
                );
            }
            UiLeaf::help().declare(ctx, "more", more);
        });
    model.sheet.more = more;
    model.sheet.panel = layout.panel;
    model.sheet.layout = layout;
}

fn delete_status(frame: &mut Frame<'_>, model: &mut TimelineModel, area: Rect) {
    use crate::render::tool::single_line;
    use DeleteStatus::*;
    let released = model.released_notice().is_some();
    let Some(prompt) = &mut model.sheet.delete else {
        return;
    };
    let title = match prompt.status {
        Checking => k::DELETE_CHECKING,
        Ready => return,
        Waiting => k::DELETE_WAITING,
        Success => k::DELETE_SUCCESS,
        Unsupported => k::DELETE_UNSUPPORTED,
        Failed => k::DELETE_FAILED,
        Timeout => k::DELETE_TIMEOUT,
        Partial => k::DELETE_PARTIAL,
        Unknown => k::DELETE_UNKNOWN,
    };
    let danger = matches!(prompt.status, Failed | Timeout | Partial | Unknown);
    let mut layout = SheetFrameLayout::page(area, model.screen_mode);
    let width = usize::from(layout.body.width);
    let height = usize::from(layout.body.height);
    let footer = key_hints(
        width,
        &[
            if prompt.can_refresh() {
                tr(k::DELETE_REFRESH)
            } else {
                ""
            },
            tr(k::HINT_BACK),
            tr(k::HINT_SCROLL),
        ],
    );
    layout.paint_page(frame, tr(title), "", &footer, danger);
    let mut lines = vec![
        Line::styled(
            shorten_middle(&single_line(&prompt.title), width),
            theme::primary_text().add_modifier(Modifier::BOLD),
        ),
        field_line(
            "ID",
            4,
            &single_line(&prompt.id),
            theme::panel_caption(),
            width,
        ),
        rule(width),
    ];
    if prompt.status == Waiting && prompt.message.is_empty() {
        lines.push(Line::styled(tr(k::DELETE_PENDING), theme::primary_text()));
    }
    for text in prompt.message.lines() {
        lines.push(Line::styled(single_line(text), theme::primary_text()));
    }
    if danger {
        lines.push(Line::styled(tr(k::DELETE_STOPPED), theme::page_warning()));
    }
    if released {
        lines.push(Line::styled(tr(k::DELETE_RELEASED), theme::page_warning()));
        // The release notice is in this document. Keep the same notification
        // from covering the receipt title with a truncated second copy.
        layout.header = Rect::new(layout.panel.x, layout.panel.y, layout.panel.width, 1);
    }
    let rows = wrapped_rows(&lines, width);
    prompt.last = rows.len().saturating_sub(height);
    prompt.scroll = prompt.scroll.min(prompt.last);
    let visible = prompt.scroll..(prompt.scroll + height).min(rows.len());
    frame.render_widget(Paragraph::new(rows[visible.clone()].to_vec()), layout.body);
    if visible.len() < rows.len() {
        let track = Rect::new(layout.body.right(), layout.body.y, 1, layout.body.height);
        crate::render::sheet::paint_scroll_thumb(frame, Some(track), visible, rows.len());
    }
    model.sheet.runtime.sheet(
        frame.buffer_mut(),
        area,
        layout.panel,
        ModalLayer::DeleteSession,
        |_| {},
    );
    model.sheet.panel = layout.panel;
    model.sheet.more = Rect::default();
    model.sheet.layout = layout;
}
