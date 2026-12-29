use super::*;
use crate::render::sheet::{SheetFrameLayout, SheetFrameSpec, paint_sheet_frame};
use crate::selection::{display_width, focus_marker, marker, selected, shorten_middle};
use crate::shortcuts::{PageCommand, ShortcutRegistry};
use crate::terminal::Frame;
use crate::theme;
use crate::tui::DeleteDecision;
use crate::tui::modal_sheet::ModalLayer;
use crate::tui::ui_runtime::{UiIntent, UiLeaf};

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
    let select = format!("{arrows} {}", tr(k::PAGE_SELECT));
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
    let menu = tr(k::PAGE_ACTION_ROW);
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
    let direct = if editing { "Ctrl+L" } else { "→/Ctrl+L" };
    let short = if editing { "Ctrl+L" } else { "→" };
    let help_key = if empty { "?" } else { "Ctrl+." };
    let help = format!("{help_key} {}", tr(k::PAGE_HELP));
    for hint in [
        format!("{primary}  {direct} {menu}  {help}"),
        format!("{primary}  {short} {menu}  {help}"),
        format!("{primary} {short} {menu} {help}"),
        format!("{primary}  {direct} {menu}"),
        format!("{primary}  {short} {menu}"),
    ] {
        if display_width(&hint) <= width {
            return hint;
        }
    }
    key_hints(width, &[primary, &help])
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
    let result = model.result_help_available(crate::tui::ResultHelpSource::Sheet(sheet));
    let mut spec = SheetFrameSpec {
        title: tr(k::PAGE_ACTIONS).into(),
        preferred_width: 48,
        footer: Some(String::new()),
        ..Default::default()
    };
    let width = usize::from(
        SheetFrameLayout::for_mode(area, &spec, model.screen_mode)
            .body
            .width,
    );
    let room = width.saturating_sub(crate::selection::MARKER_GUTTER);
    let (shortcut, label) = PageCommand::Details.binding();
    let both = format!("Enter/{shortcut}");
    let details = if sheet != ModalLayer::Workspace {
        shortcut
    } else if display_width(&both) + 2 + display_width(label) <= room {
        &both
    } else {
        "Enter"
    };
    let key_width = display_width(details) + 2;
    let mut lines = commands
        .iter()
        .enumerate()
        .map(|(i, cmd)| {
            let (keys, label) = cmd.binding();
            let keys = if *cmd == PageCommand::Details {
                details
            } else {
                keys
            };
            let label = if display_width(keys) + 1 + display_width(label) <= room {
                label
            } else {
                match cmd {
                    PageCommand::Details => tr(k::FOCUS_VIEWER),
                    PageCommand::Remove => tr(k::WS_SHORT_REMOVE),
                    _ => label,
                }
            };
            let pad = key_width.min(room.saturating_sub(display_width(label)));
            Line::from(vec![
                focus_marker(i == model.sheet.action_index),
                Span::styled(format!("{keys:<pad$}"), theme::panel_caption()),
                Span::styled(label, theme::primary_text()),
            ])
        })
        .collect::<Vec<_>>();
    if result {
        lines.push(Line::styled(
            format!("D  {}", tr(k::RESULT_READ_HELP)),
            theme::info(),
        ));
    }
    if let Some(reason) = model
        .sheet
        .workspace
        .as_ref()
        .and_then(|w| w.unavailable_reason())
    {
        let arrow = theme::single_cell(|g| &g.timeline_notice);
        lines.extend(wrap_line(
            &Line::styled(format!("{arrow} {}", tr(reason)), theme::panel_caption()),
            width.max(1),
        ));
    }
    lines.push(Line::default());
    if commands.len() > 1 {
        lines.push(Line::styled(tr(k::PAGE_MOVE), theme::panel_caption()));
    }
    lines.push(Line::styled(
        format!("? / Ctrl+. {}", tr(k::PAGE_HELP)),
        theme::panel_caption(),
    ));
    spec.preferred_rows = lines.len();
    spec.row_count = lines.len();
    spec.footer = Some(choice_keys(
        width,
        true,
        tr(k::PAGE_RUN),
        tr(k::HINT_BACK),
        false,
    ));
    let layout = SheetFrameLayout::for_mode(area, &spec, model.screen_mode);
    paint_sheet_frame(frame, &layout, &spec);
    paint_footer_focus(frame, &layout, false);
    let body = layout.body;
    let start = (model.sheet.action_index + 1).saturating_sub(usize::from(body.height));
    if let Some(line) = lines.get_mut(model.sheet.action_index) {
        *line = selected(std::mem::take(line), body.width.into());
    }
    frame.render_widget(Paragraph::new(lines).scroll((start as u16, 0)), body);
    let more = layout.footer.unwrap_or_default();
    model
        .sheet
        .runtime
        .sheet(frame.buffer_mut(), area, layout.panel, sheet, |ctx| {
            UiLeaf::default().scrolling().declare(ctx, "actions", body);
            for (i, (cmd, &rect)) in commands
                .iter()
                .copied()
                .skip(start)
                .zip(&layout.row_rects)
                .enumerate()
            {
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

fn button_rows(labels: [&str; 2], width: u16) -> u16 {
    let labels_width = labels.into_iter().map(display_width).sum::<usize>();
    let gutter = crate::selection::MARKER_GUTTER;
    if labels_width + gutter * 2 + 3 > usize::from(width) {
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
    severity: Style,
) -> [Rect; 2] {
    let mut x = rect.x;
    let mut y = rect.y;
    let mut areas = [Rect::default(); 2];
    for (i, text) in labels.into_iter().enumerate() {
        let focused = (i == 1) == second;
        let style = match (i, focused) {
            (0, true) => theme::selected_button_style(),
            (0, false) => theme::primary_text(),
            (_, true) => severity.add_modifier(Modifier::BOLD | Modifier::REVERSED),
            (_, false) => severity,
        };
        let line = Line::from(vec![
            focus_marker(focused),
            Span::styled(text.to_owned(), style),
        ]);
        let width = (line.width() as u16).min(rect.right().saturating_sub(x));
        areas[i] = Rect::new(x, y, width, rect.height.min(1));
        if !areas[i].is_empty() {
            frame.render_widget(Paragraph::new(line), areas[i]);
        }
        if rect.height > 1 {
            y += 1;
        } else {
            x = x.saturating_add(width + 3);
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
    let narrow = area.width < 40;
    let mut spec = SheetFrameSpec {
        title: tr(if narrow {
            k::DELETE_SHORT_TITLE
        } else {
            k::DELETE_TITLE
        })
        .into(),
        preferred_rows: if narrow { 14 } else { 10 },
        preferred_width: 58,
        footer: Some(String::new()),
        ..Default::default()
    };
    let mut layout = SheetFrameLayout::for_mode(area, &spec, model.screen_mode);
    let labels = [tr(k::MCP_CANCEL), tr(k::DELETE_CONFIRM)];
    let button_rows = button_rows(labels, layout.body.width);
    let mut tail = layout.reserve_body_tail(button_rows, 0);
    let width = usize::from(layout.body.width);
    let danger = theme::anomaly_text_style();
    let short_rules = || {
        tr(k::DELETE_SHORT_RULES)
            .lines()
            .map(|line| Line::styled(line, theme::primary_text()))
            .collect::<Vec<_>>()
    };
    let mut rules = [k::DELETE_LINKED, k::DELETE_KEPT]
        .into_iter()
        .flat_map(|key| wrap_line(&Line::styled(tr(key), theme::primary_text()), width.max(1)))
        .collect::<Vec<_>>();
    let mut ending = wrap_line(
        &Line::styled(tr(k::DELETE_IRREVERSIBLE), danger),
        width.max(1),
    );
    if help && !narrow {
        ending.extend(wrap_line(
            &Line::styled(tr(k::DELETE_HELP), theme::focus()),
            width.max(1),
        ));
    }
    let rule_rows = usize::from(layout.body.height).saturating_sub(2 + ending.len());
    if narrow
        && (rules.len() > rule_rows || rules.iter().any(|line| line.width() <= 2))
        && tr(k::DELETE_SHORT_RULES)
            .lines()
            .all(|s| display_width(s) <= width)
    {
        rules = short_rules();
    }
    if rules.len() > rule_rows {
        // At 24×7, spend every row on identity, consequences and both choices.
        layout = compact_panel(frame, area);
        tail = layout.reserve_body_tail(2, 0);
        rules = short_rules();
        let notice = Span::styled(tr(k::DELETE_SHORT_WARNING), danger);
        ending.clear();
        if rules.len() == 3 {
            rules[2].push_span("  ");
            rules[2].push_span(notice);
        } else {
            ending.push(Line::from(notice));
        }
        let keys = if help {
            tr(k::DELETE_HELP_BACK).into()
        } else {
            let room = usize::from(tail.width).saturating_sub(display_width(labels[0]) + 3);
            choice_keys(room, true, tr(k::PAGE_ACCEPT), tr(k::PAGE_CANCEL), false)
        };
        let hint = Rect::new(tail.x, tail.y, tail.width, 1);
        frame.render_widget(
            Paragraph::new(keys)
                .right_aligned()
                .style(theme::panel_caption()),
            hint,
        );
    } else {
        spec.footer = Some(if help {
            tr(k::DELETE_HELP_BACK).into()
        } else {
            choice_keys(
                width,
                button_rows > 1,
                tr(k::PAGE_ACCEPT),
                tr(k::PAGE_CANCEL),
                true,
            )
        });
        paint_sheet_frame(frame, &layout, &spec);
        frame.buffer_mut().set_style(layout.header, danger);
        paint_footer_focus(frame, &layout, false);
    }
    let width = usize::from(layout.body.width);
    let height = usize::from(layout.body.height);
    let identity_budget = height.saturating_sub(rules.len() + ending.len());
    let mut lines = Vec::new();
    let title = single_line(&prompt.title);
    let title = if title.is_empty() {
        tr(k::PAGE_UNKNOWN).into()
    } else {
        title
    };
    for (value, style) in [
        (title, theme::primary_text().add_modifier(Modifier::BOLD)),
        (
            format!("ID  {}", single_line(&prompt.id)),
            theme::panel_caption(),
        ),
    ] {
        // A long word must not push either decision off the screen.
        let limit = if identity_budget >= 4 {
            width.saturating_mul(2).saturating_sub(1)
        } else {
            width
        };
        let value = shorten_middle(&value, limit);
        let (first, more) = truncate_prefix(&value, width);
        if more {
            let rest = value[first.len()..].to_owned();
            lines.push(Line::styled(first, style));
            lines.push(Line::styled(rest, style));
        } else {
            lines.push(Line::styled(value, style));
        }
    }
    let identity_rows = lines.len();
    lines.extend(rules);
    let room = height.saturating_sub(ending.len());
    if lines.len() < room && display_width(tr(k::DELETE_STOP)) <= width {
        lines.push(Line::styled(tr(k::DELETE_STOP), theme::panel_caption()));
    }
    if lines.len() < room {
        lines.insert(identity_rows, Line::default());
    }
    if lines.len() < room {
        lines.push(Line::default());
    }
    lines.extend(ending);
    frame.render_widget(Paragraph::new(lines), layout.body);
    let targets = buttons(
        frame,
        tail,
        labels,
        prompt.focus == DeleteDecision::Confirm,
        danger,
    );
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
