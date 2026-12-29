use super::*;
use crate::render::sheet::{SheetFrameLayout, SheetFrameSpec, paint_sheet_frame};
use crate::selection::{display_width, marker, selected, shorten_middle};
use crate::shortcuts::ShortcutRegistry;
use crate::terminal::Frame;
use crate::theme;
use crate::tui::DeleteDecision;
use crate::tui::modal_sheet::ModalLayer;
use crate::tui::ui_runtime::{UiIntent, UiLeaf};

mod workspace;
pub(super) use workspace::render as workspace;

fn focus_marker(active: bool) -> Span<'static> {
    Span::styled(
        marker(active, theme::single_cell(|g| &g.selection_bar)),
        theme::focus(),
    )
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
        return format!(
            "{} {menu}   {}",
            theme::single_cell(|g| &g.selection_bar),
            tr(k::PAGE_OPEN)
        );
    }
    let direct = if editing { "Ctrl+L" } else { "→/Ctrl+L" };
    let short = if editing { "Ctrl+L" } else { "→" };
    let help = if empty { tr(k::SHEET_HELP) } else { "Ctrl+." };
    for hint in [
        format!("{primary}   {direct} {menu}   {help}"),
        format!("{primary}  {short} {menu}  {help}"),
        format!("{primary} {short} {menu} {help}"),
        format!("{primary}  {short} {menu}"),
        format!("{primary}  {help}"),
        primary.to_owned(),
    ] {
        if display_width(&hint) <= width {
            return hint;
        }
    }
    format!("Enter  {menu}  Esc")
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
    let mut lines = commands
        .iter()
        .enumerate()
        .map(|(i, cmd)| {
            let (keys, label) = cmd.binding();
            Line::from(vec![
                focus_marker(i == model.sheet.action_index),
                Span::styled(format!("{keys:<9}"), theme::panel_caption()),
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
        lines.push(Line::styled(tr(reason), theme::panel_caption()));
    }
    lines.push(Line::default());
    if sheet == ModalLayer::Model
        && model
            .model_picker()
            .is_some_and(|p| p.details.is_none() && p.can_confirm())
    {
        lines.push(Line::styled(
            format!("↑↓ Ctrl+P/N  {}", tr(k::MODEL_HELP_MOVE)),
            theme::panel_caption(),
        ));
        lines.push(Line::styled(
            format!("Enter  {}", tr(k::MODEL_HELP_APPLY)),
            theme::panel_caption(),
        ));
    } else if sheet == ModalLayer::Workspace {
        lines.push(Line::styled(tr(k::PAGE_MOVE), theme::panel_caption()));
    }
    lines.push(Line::styled(tr(k::PAGE_HELP), theme::panel_caption()));
    let spec = SheetFrameSpec {
        title: tr(k::PAGE_ACTIONS).into(),
        preferred_width: 48,
        preferred_rows: lines.len(),
        row_count: lines.len(),
        footer: Some(tr(k::PAGE_KEYS).into()),
        ..Default::default()
    };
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

fn buttons(frame: &mut Frame<'_>, rect: Rect, labels: [&str; 2], second: bool) -> [Rect; 2] {
    let mut x = rect.x;
    let mut y = rect.y;
    let mut areas = [Rect::default(); 2];
    for (i, text) in labels.into_iter().enumerate() {
        let focused = (i == 1) == second;
        let style = if i == 1 {
            theme::warning()
        } else {
            theme::primary_text()
        };
        let mut line = Line::from(vec![
            focus_marker(focused),
            Span::styled(text.to_owned(), style),
        ]);
        let width = (line.width() as u16).min(rect.right().saturating_sub(x));
        if focused {
            line = line.style(theme::choice_focus_styles().0.add_modifier(Modifier::BOLD));
        }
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
    let spec = SheetFrameSpec {
        title: tr(if narrow {
            k::DELETE_SHORT_TITLE
        } else {
            k::DELETE_TITLE
        })
        .into(),
        preferred_rows: if narrow { 14 } else { 10 },
        preferred_width: 58,
        footer: Some(
            if help {
                tr(k::SHEET_HELP_BACK)
            } else if narrow {
                "↑↓  Enter  Esc  ?"
            } else {
                tr(k::DELETE_KEYS)
            }
            .into(),
        ),
        ..Default::default()
    };
    let mut layout = SheetFrameLayout::for_mode(area, &spec, model.screen_mode);
    let labels = [tr(k::MCP_CANCEL), tr(k::DELETE_CONFIRM)];
    let button_rows = button_rows(labels, layout.body.width);
    let mut tail = layout.reserve_body_tail(button_rows, 0);
    let width = usize::from(layout.body.width);
    let warning = theme::warning().add_modifier(Modifier::BOLD);
    let mut rules = [k::DELETE_LINKED, k::DELETE_KEPT]
        .into_iter()
        .flat_map(|key| wrap_line(&Line::styled(tr(key), theme::primary_text()), width.max(1)))
        .collect::<Vec<_>>();
    let mut ending = wrap_line(
        &Line::styled(tr(k::DELETE_IRREVERSIBLE), warning),
        width.max(1),
    );
    if help {
        ending.extend(wrap_line(
            &Line::styled(
                format!("{}  {}", tr(k::PAGE_ACTIONS), tr(k::DELETE_HELP)),
                theme::focus(),
            ),
            width.max(1),
        ));
    }
    if usize::from(layout.body.height) < 2 + rules.len() + ending.len() {
        // At 24×7, spend every row on identity, consequences and both choices.
        layout = compact_panel(frame, area);
        tail = layout.reserve_body_tail(2, 0);
        rules = tr(k::DELETE_SHORT_RULES)
            .lines()
            .map(|line| Line::styled(line, theme::primary_text()))
            .collect();
        let notice = Span::styled(tr(k::DELETE_SHORT_WARNING), warning);
        ending.clear();
        if rules.len() == 3 {
            rules[2].push_span("  ");
            rules[2].push_span(notice);
        } else {
            ending.push(Line::from(notice));
        }
        let keys = if help {
            tr(k::SHEET_HELP_BACK)
        } else {
            "↑↓ Enter Esc"
        };
        let hint = Rect::new(tail.x, tail.y, tail.width, 1);
        frame.render_widget(
            Paragraph::new(keys)
                .right_aligned()
                .style(theme::panel_caption()),
            hint,
        );
    } else {
        paint_sheet_frame(frame, &layout, &spec);
        frame.buffer_mut().set_style(layout.header, warning);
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
    let targets = buttons(frame, tail, labels, prompt.focus == DeleteDecision::Confirm);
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
