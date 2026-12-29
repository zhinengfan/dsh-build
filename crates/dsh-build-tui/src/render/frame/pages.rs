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

fn buttons(frame: &mut Frame<'_>, rect: Rect, labels: [&str; 2], second: bool) -> [Rect; 2] {
    let mut x = rect.x;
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
        areas[i] = Rect::new(x, rect.y, width, rect.height.min(1));
        if !areas[i].is_empty() {
            frame.render_widget(Paragraph::new(line), areas[i]);
        }
        x = x.saturating_add(width + 3);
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
    let spec = SheetFrameSpec {
        title: tr(k::DELETE_TITLE).into(),
        preferred_rows: 10,
        preferred_width: 58,
        footer: Some(
            tr(if help {
                k::SHEET_HELP_BACK
            } else {
                k::DELETE_KEYS
            })
            .into(),
        ),
        ..Default::default()
    };
    let mut layout = SheetFrameLayout::for_mode(area, &spec, model.screen_mode);
    let tail = layout.reserve_body_tail(1, 0);
    let width = usize::from(layout.body.width);
    let height = usize::from(layout.body.height);
    let warning = theme::warning().add_modifier(Modifier::BOLD);
    let rules = [k::DELETE_LINKED, k::DELETE_KEPT]
        .into_iter()
        .flat_map(|key| wrap_line(&Line::styled(tr(key), theme::primary_text()), width.max(1)))
        .collect::<Vec<_>>();
    let mut ending = vec![Line::styled(tr(k::DELETE_IRREVERSIBLE), warning)];
    if help {
        ending.extend(wrap_line(
            &Line::styled(
                format!("{}  {}", tr(k::PAGE_ACTIONS), tr(k::DELETE_HELP)),
                theme::focus(),
            ),
            width.max(1),
        ));
    }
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
    let labels = [tr(k::MCP_CANCEL), tr(k::DELETE_CONFIRM)];
    if lines.len() > height || labels.iter().map(|s| display_width(s)).sum::<usize>() + 7 > width {
        prompt.reset();
        model.sheet.runtime.hidden(
            frame.buffer_mut(),
            area,
            crate::tui::ui_runtime::UiSurface::Sheet(sheet),
        );
        render_modal_resize_hint(frame, area);
        return;
    }
    paint_sheet_frame(frame, &layout, &spec);
    frame.buffer_mut().set_style(layout.header, warning);
    paint_footer_focus(frame, &layout, false);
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
