use super::*;
use crate::render::sheet::{SheetFrameLayout, SheetFrameSpec, SheetSearchSpec, paint_sheet_frame};
use crate::tui::ui_runtime::UiLeaf;

pub(crate) fn render(
    frame: &mut crate::terminal::Frame<'_>,
    model: &mut TimelineModel,
    base: Rect,
) {
    let mcp = model.mcp.as_ref();
    let spec = SheetFrameSpec {
        title: tr(if mcp.is_some() {
            k::MCP_TITLE
        } else {
            k::DOCTOR_TITLE
        })
        .into(),
        search: mcp.map(|p| SheetSearchSpec {
            query: p.filter.clone(),
            placeholder: tr(k::MCP_FILTER).into(),
            ..Default::default()
        }),
        preferred_width: if mcp.is_some() { 76 } else { 92 },
        preferred_rows: mcp.map_or(21, |p| p.rows.len().clamp(2, 8) + 8),
        ..Default::default()
    };
    let mut layout = SheetFrameLayout::compute(base, &spec);
    paint_sheet_frame(frame, &layout, &spec);
    // Keep the list and explanation in the same place when action labels change.
    let width = layout.body.width;
    let widest_actions = if mcp.is_some() {
        [
            ("Enter", k::MCP_TEST),
            ("Ctrl+R", k::MCP_RESTART),
            ("Ctrl+O", k::MCP_READ),
            ("Esc", k::MCP_BACK),
        ]
    } else {
        [
            ("c", k::DOCTOR_COPY),
            ("Enter", k::MCP_TITLE),
            ("Ctrl+O", k::MCP_READ),
            ("Esc", k::MCP_BACK),
        ]
    };
    let mut position = (0, 0);
    for (key, label) in widest_actions {
        place_label(
            &mut position,
            format!("{key} {}", tr(label)).width() as u16,
            width,
        );
    }
    let footer = layout.reserve_body_tail(position.1 + 1, 0);
    let explanation = model.mcp.as_mut().map(|page| {
        let tail = layout.reserve_body_tail((layout.body.height / 2).clamp(2, 6), page.rows.len());
        let desc = page.description();
        let height = desc
            .lines()
            .map(|s| wrap_line(&Line::from(s.to_owned()), usize::from(width.max(1))).len())
            .sum::<usize>();
        page.long_record = page.row().is_some_and(|r| {
            !r.detail.is_empty() || r.name.width() + r.label.width() + 4 > width as usize
        }) || height > usize::from(tail.height);
        (tail, desc)
    });
    let mcp = model.mcp.as_ref();
    let mut targets = Vec::new();
    let mut buttons = Vec::new();
    let plain = |code| KeyEvent::new(code, KeyModifiers::NONE);
    let ctrl = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
    if let Some(p) = mcp {
        if p.confirm.is_some() {
            buttons.push(("Enter", k::MCP_CONFIRM, plain(KeyCode::Enter)));
            buttons.push(("Esc", k::MCP_CANCEL, plain(KeyCode::Esc)));
        } else {
            if p.row().is_some_and(|r| r.probe && !r.busy) {
                buttons.push(("Enter", k::MCP_TEST, plain(KeyCode::Enter)));
            }
            if p.row().is_some_and(|r| r.restart && !r.busy) {
                buttons.push(("Ctrl+R", k::MCP_RESTART, ctrl('r')));
            }
            if p.long_record {
                buttons.push(("Ctrl+O", k::MCP_READ, ctrl('o')));
            }
            buttons.push(("Esc", k::MCP_BACK, plain(KeyCode::Esc)));
        }
    } else {
        if let Some(doc) = model.doctor.as_ref() {
            let tail =
                layout.reserve_body_tail((layout.body.height / 3).clamp(2, 6), doc.rows.len());
            if let Some(entry) = doc.selected() {
                if entry.copy_command.is_some() {
                    buttons.push(("c", k::DOCTOR_COPY, plain(KeyCode::Char('c'))));
                }
                if entry.mcp_server.is_some() {
                    buttons.push(("Enter", k::MCP_TITLE, plain(KeyCode::Enter)));
                }
                if render_detail(frame, tail, entry) {
                    buttons.push(("Ctrl+O", k::MCP_READ, ctrl('o')));
                }
            }
        }
        buttons.push(("Esc", k::MCP_BACK, plain(KeyCode::Esc)));
    }
    let mut position = (0, 0);
    let mut labels = Vec::new();
    for (shortcut, label, key) in buttons {
        let text = format!("{shortcut} {}", tr(label));
        let width = (text.width() as u16).min(layout.body.width);
        let (x, y) = place_label(&mut position, width, layout.body.width);
        labels.push((text, key, x, y, width));
    }
    let target = mcp
        .and_then(McpPage::row)
        .map(|r| (r.name.clone(), r.revision));
    for (text, key, x, y, w) in labels {
        if y >= footer.height {
            continue;
        }
        let rect = Rect::new(footer.x + x, footer.y + y, w, 1);
        frame.render_widget(
            Paragraph::new(text).style(Style::default().fg(crate::theme::palette().accent_focus)),
            rect,
        );
        targets.push((rect, UiIntent::DiagnosticKey(key, target.clone())));
    }
    if let (Some(page), Some((tail, desc))) = (&mut model.mcp, explanation) {
        frame.render_widget(Paragraph::new(desc).wrap(Wrap { trim: false }), tail);
        let names: Vec<_> = page.rows.iter().filter(|r| page.matches(r)).collect();
        let idx = names
            .iter()
            .position(|r| r.name == page.selected)
            .unwrap_or(0);
        page.first = window_start(page.first, idx, layout.body.height as usize);
        for (rect, r) in layout
            .row_rects
            .iter()
            .zip(names.into_iter().skip(page.first))
        {
            let selected = r.name == page.selected;
            let color = match r.tone.as_str() {
                "good" => crate::theme::palette().accent_success,
                "bad" => crate::theme::palette().accent_error,
                _ => crate::theme::palette().text_secondary,
            };
            let status_width = r
                .label
                .width()
                .min(usize::from(rect.width.saturating_sub(7)));
            let name_width = usize::from(rect.width).saturating_sub(status_width + 3);
            let (name, clipped) = truncate_prefix(&r.name, name_width);
            let name = if clipped {
                let (prefix, _) = truncate_prefix(&r.name, name_width.saturating_sub(1));
                format!("{prefix}…")
            } else {
                name
            };
            let gap = usize::from(rect.width).saturating_sub(2 + name.width() + status_width);
            let row = Line::from(vec![
                Span::raw(if selected { "› " } else { "  " }),
                Span::raw(name),
                Span::raw(" ".repeat(gap)),
                Span::styled(&r.label, Style::default().fg(color)),
            ]);
            frame.render_widget(
                Paragraph::new(row).style(if selected {
                    crate::theme::selection_row_style()
                } else {
                    Style::default()
                }),
                *rect,
            );
            targets.push((*rect, UiIntent::McpRow(r.name.clone(), r.revision)));
        }
    } else if let Some(doc) = &mut model.doctor {
        let palette = crate::theme::palette();
        let (health, color) = if doc.attention == 0 {
            (tr(k::DOCTOR_READY).to_owned(), palette.accent_success)
        } else {
            (
                tw!(k::DOCTOR_COUNT, "count" => doc.attention),
                palette.warning,
            )
        };
        let right = layout.panel.right().saturating_sub(1);
        let badge_width =
            (health.width() as u16 + 2).min(right.saturating_sub(layout.header.right()));
        if badge_width > 0 {
            frame.render_widget(
                Paragraph::new(format!(" {health} ")).style(Style::default().fg(color)),
                Rect::new(right - badge_width, layout.panel.y, badge_width, 1),
            );
        }
        let cursor = doc.cursor.cursor();
        doc.first = window_start(doc.first, cursor, layout.body.height as usize);
        if doc.first == cursor
            && cursor > 0
            && layout.body.height > 1
            && matches!(doc.rows[cursor - 1], DoctorRow::Section(_))
        {
            doc.first -= 1;
        }
        for (i, rect) in layout.row_rects.iter().enumerate() {
            let idx = doc.first + i;
            match doc.rows.get(idx) {
                Some(DoctorRow::Section(title)) => {
                    let rule = "─".repeat(usize::from(width).saturating_sub(title.width() + 3));
                    frame.render_widget(
                        Paragraph::new(format!("─ {title} {rule}")).style(crate::theme::muted()),
                        *rect,
                    );
                }
                Some(DoctorRow::Entry(entry)) => {
                    let style = if idx == cursor {
                        crate::theme::selection_row_style()
                    } else {
                        Style::default()
                    };
                    frame.render_widget(
                        Paragraph::new(entry_line(entry, usize::from(width))).style(style),
                        *rect,
                    );
                    targets.push((*rect, UiIntent::DoctorRow(idx)));
                }
                None => break,
            }
        }
    }
    model.sheet.panel = layout.panel;
    model.sheet.runtime.sheet(
        frame.buffer_mut(),
        base,
        layout.panel,
        ModalLayer::Diagnostics,
        |ctx| {
            for (i, (rect, intent)) in targets.iter().enumerate() {
                UiLeaf::click(intent.clone()).declare(ctx, format!("diagnostic-{i}"), *rect);
            }
        },
    );
    model.sheet.layout = layout;
}

fn window_start(first: usize, cursor: usize, height: usize) -> usize {
    first
        .min(cursor)
        .max(cursor.saturating_sub(height.saturating_sub(1)))
}

fn place_label(position: &mut (u16, u16), label_width: u16, width: u16) -> (u16, u16) {
    if position.0 > 0 && position.0.saturating_add(label_width) > width {
        position.0 = 0;
        position.1 += 1;
    }
    let origin = *position;
    position.0 = position.0.saturating_add(label_width).saturating_add(2);
    origin
}

fn entry_line(entry: &DoctorEntry, width: usize) -> Line<'static> {
    use crate::selection::truncate;
    let p = crate::theme::palette();
    let (icon, color) = match entry.tone {
        Tone::Ok => ("●", p.accent_success),
        Tone::Warn => ("▲", p.warning),
        Tone::Error => ("○", p.accent_error),
        Tone::Muted => ("·", p.text_secondary),
    };
    let label_width = (width / 3).min(24);
    let column = |text: &str, size: usize| {
        let clipped = truncate(&text.replace(['\n', '\r', '\t'], " "), size);
        let pad = size.saturating_sub(clipped.width());
        format!("{clipped}{}", " ".repeat(pad))
    };
    let badge = truncate(entry.badge.as_deref().unwrap_or_default(), width / 4);
    let remaining = width.saturating_sub(4 + label_width + badge.width());
    let gap = usize::from(!badge.is_empty() && remaining > 0);
    let status = Style::default().fg(color);
    Line::from(vec![
        Span::styled(format!("{icon} "), status),
        Span::styled(
            column(&entry.label, label_width),
            Style::default().fg(p.text_secondary),
        ),
        Span::raw("  "),
        Span::raw(column(&entry.summary, remaining - gap)),
        Span::styled(format!("{}{badge}", " ".repeat(gap)), status),
    ])
}

fn render_detail(frame: &mut crate::terminal::Frame<'_>, tail: Rect, entry: &DoctorEntry) -> bool {
    let width = usize::from(tail.width.max(1));
    let mut lines: Vec<_> = entry
        .detail
        .lines()
        .flat_map(|line| wrap_line(&Line::from(line.to_owned()), width))
        .collect();
    let height = usize::from(tail.height);
    let mut overflow = lines.len() > height;
    if let Some(command) = &entry.copy_command {
        let line = Line::from(Span::styled(
            format!("c {}: {command}", tr(k::DOCTOR_COPY)),
            crate::theme::focus(),
        ));
        let command = wrap_line(&line, width);
        let available = height
            .saturating_sub(command.len())
            .max(usize::from(height > 1));
        overflow = lines.len() + command.len() > height;
        lines.truncate(available);
        lines.extend(command);
    }
    frame.render_widget(Paragraph::new(lines), tail);
    overflow
}
