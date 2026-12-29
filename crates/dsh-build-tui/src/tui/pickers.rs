//! 从 `tui.rs` 移出的子模块（作为 `tui` 的子模块，可直接访问父模块私有项）。

use super::*;

use std::sync::Arc;

use crate::blocks::QuestionPhase;
use crate::list_input::QUERY_CURSOR;

use crate::dto::control::ChatStartImageLimits;

/// The startup picker state: an ordered list (new-session row first, then the
/// candidate sessions newest-first) with a selection index. Pure state — the
/// terminal view renders it, keys move the selection, Enter emits the pick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickerModel {
    pub(crate) all_items: Vec<PickerItem>,
    pub(crate) items: Vec<PickerItem>,
    pub(crate) selected: usize,
    pub(crate) filter: String,
    pub(crate) prompt: String,
    /// Ctrl+Q double-press quit arm (global quit migrated from Ctrl+C).
    pub(crate) quit_arm: Option<Instant>,
}

/// Render the startup picker (inline viewport sized to the item count).
pub(crate) fn render_picker<B: Backend<Error = io::Error> + std::io::Write>(
    terminal: &mut Terminal<B>,
    picker_model: &PickerModel,
    headless: bool,
) -> io::Result<()> {
    crate::status_symbols::begin_frame();
    with_synchronized_output(terminal, |term| {
        if !headless {
            term.autoresize()?;
        }
        let height =
            (picker_model.item_count() as u16 + 3).min(term.last_known_area().height.max(1));
        term.set_viewport_height(height)?;
        term.draw(|frame| {
            let area = frame.area();
            let lines = picker_model.render_lines_with_width(Some(area.width as usize));
            let p = Paragraph::new(lines).wrap(Wrap { trim: false });
            frame.render_widget(p, area);
        })?;
        Ok(())
    })
}

/// Secondary question copy (option descriptions, the item's detail and the key
/// hints). Terminal-native muted copy keeps the default foreground and uses
/// SGR DIM, so it stays readable on both polarities and resolves to the band's
/// secondary role when selected.
fn question_secondary_style() -> Style {
    crate::theme::muted()
}

/// Append the no-bar Ctrl+C segment to a card hint row (the persistent bar
/// cannot show it in Minimal or the chrome-free Fullscreen layout). It stays
/// last so a tight slot truncates it before any of the card's own keys.
pub(crate) fn append_question_cancel_hint(line: &mut Line<'static>, cancel: &'static str) {
    line.spans.push(Span::styled(
        format!("  {cancel}"),
        question_secondary_style(),
    ));
}

/// Show the keys owned by the focused row. In the custom editor, digits,
/// spaces and "s" are input, and horizontal arrows move the caret.
fn question_hint_segments(question: &PendingQuestion, scrolling: bool) -> Vec<&'static str> {
    let Some(item) = question.current_item() else {
        return Vec::new();
    };
    let options = item.options.len();
    let later = question.current_index + 1 < question.items.len();
    let multiple = question.items.len() > 1;
    let mut parts = Vec::new();
    if scrolling {
        parts.push(tr(k::KEYS_QUESTION_SCROLL_KEYS));
    }
    if options > 0 {
        parts.push(tr(if scrolling {
            k::KEYS_QUESTION_TAB_MOVE
        } else {
            k::KEYS_QUESTION_MOVE
        }));
    }
    if question.cursor_on_custom() {
        if multiple && options == 0 {
            parts.push(tr(k::KEYS_QUESTION_INPUT_SWITCH));
        }
        parts.push(tr(k::KEYS_QUESTION_INPUT_EDIT));
        parts.push(tr(if later {
            k::KEYS_QUESTION_INPUT_NEXT
        } else {
            k::KEYS_QUESTION_INPUT_SUBMIT
        }));
        parts.push(tr(k::KEYS_QUESTION_PARK));
        parts.push(tr(k::KEYS_QUESTION_PARK_INPUT));
    } else {
        parts.push(tr(k::KEYS_QUESTION_TOGGLE));
        parts.push(tr(match (later, options > QUESTION_DIGIT_SHORTCUTS) {
            (true, true) => k::KEYS_QUESTION_NEXT_DIGITS,
            (true, false) => k::KEYS_QUESTION_NEXT,
            (false, true) => k::KEYS_QUESTION_PICK_DIGITS,
            (false, false) => k::KEYS_QUESTION_PICK,
        }));
        if multiple {
            parts.push(tr(k::KEYS_QUESTION_SWITCH));
        }
        if !item.approval {
            parts.push(tr(k::KEYS_QUESTION_SKIP));
        }
        parts.push(tr(k::KEYS_QUESTION_PARK));
    }
    parts
}

/// One hint row. Segments are separated by blanks instead of stacked `·`
/// separators so the row stays readable in Chinese and English alike, and the
/// line keeps no indent of its own (the band always starts at column 0).
fn question_hint_line(parts: &[&'static str]) -> Line<'static> {
    Line::from(
        parts
            .iter()
            .enumerate()
            .map(|(index, part)| {
                let gap = if index == 0 { "" } else { "  " };
                Span::styled(format!("{gap}{part}"), question_secondary_style())
            })
            .collect::<Vec<_>>(),
    )
}

fn freeform_answer_line(
    editor: &crate::list_input::QueryEditor,
    focused: bool,
    has_options: bool,
    width: usize,
) -> Line<'static> {
    let palette = crate::theme::palette();
    let marker = if has_options {
        crate::selection::marker(focused, crate::theme::glyph(|g| &g.selection_bar))
    } else {
        "  ".to_string()
    };
    let prefix = format!("{marker}>  ");
    let caret = if focused { QUERY_CURSOR } else { "" };
    let available = question_content_width(width)
        .saturating_sub(UnicodeWidthStr::width(prefix.as_str()) + caret.width());
    let (before, after) = editor.viewport(available);
    let placeholder = if has_options {
        tr(k::QUESTION_CUSTOM)
    } else {
        tr(k::QUESTION_FREEFORM_PLACEHOLDER)
    };
    let right = if editor.is_empty() {
        truncate_prefix(placeholder, available).0
    } else {
        after.to_owned()
    };
    let input_style = Style::default().fg(palette.text_primary);
    Line::from(vec![
        Span::styled(prefix, Style::default().fg(palette.warning)),
        Span::styled(before.to_owned(), input_style),
        Span::styled(caret, Style::default().fg(palette.warning)),
        Span::styled(
            right,
            if editor.is_empty() {
                question_secondary_style()
            } else {
                input_style
            },
        ),
    ])
}

fn question_state(question: &PendingQuestion) -> String {
    if question.sent {
        return tr(k::QUESTION_WAIT).to_owned();
    }
    let key = match question.phase {
        QuestionPhase::Blocking if question.held => k::QUESTION_HELD,
        QuestionPhase::Blocking => {
            let Some(deadline) = question.expires_at else {
                return String::new();
            };
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64;
            return tw!(k::QUESTION_TIMEOUT, "n" => deadline.saturating_sub(now).div_ceil(1000));
        }
        QuestionPhase::Timed => k::QUESTION_ACTIVE,
        QuestionPhase::Open => k::QUESTION_OPEN,
        QuestionPhase::Continued if question.may_wake => k::QUESTION_WAKE,
        QuestionPhase::Continued => k::QUESTION_CONTINUED,
        QuestionPhase::Queued => k::QUESTION_QUEUED,
        QuestionPhase::Claimed => k::QUESTION_CLAIMED,
        QuestionPhase::Unknown => k::QUESTION_UNKNOWN,
        QuestionPhase::Expired => k::QUESTION_EXPIRED,
    };
    tr(key).to_owned()
}

fn question_review_keys(question: &PendingQuestion) -> &'static str {
    tr(if question.phase == QuestionPhase::Expired {
        k::QUESTION_EXPIRED_KEYS
    } else if question.preview && !question.sent {
        k::QUESTION_REVIEW_KEYS
    } else {
        k::QUESTION_READ_KEYS
    })
}

fn question_summary(question: &PendingQuestion, parked: bool, state: String) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    if question.preview && !question.sent {
        lines.push(Line::styled(tr(k::QUESTION_PREVIEW), crate::theme::focus()));
    }
    if !state.is_empty() {
        lines.push(Line::styled(state, crate::theme::focus()));
    }
    if !parked || question.phase.blocking() {
        for (item, answer) in question.items.iter().zip(question.answers()) {
            let mut parts = answer.selected;
            parts.extend(answer.custom);
            let label = if parts.is_empty() && question.preview {
                tr(k::QUESTION_SKIPPED).to_owned()
            } else {
                parts.join(" · ")
            };
            lines.push(Line::from(item.question.clone()));
            if !label.is_empty() {
                lines.push(Line::styled(format!("  {label}"), crate::theme::focus()));
            }
        }
    }
    let keys = if parked {
        tr(k::KEYS_TAB_RETURN_CARD)
    } else {
        question_review_keys(question)
    };
    lines.push(Line::styled(keys, question_secondary_style()));
    lines
}

pub(crate) fn current_question_lines(
    question: &PendingQuestion,
    parked: bool,
    width: usize,
    context: String,
) -> Vec<Line<'static>> {
    let Some(item) = question.items.get(question.current_index) else {
        return Vec::new();
    };
    let state = [context, question_state(question)]
        .into_iter()
        .filter(|label| !label.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    if !question.editing() || (parked && !question.phase.blocking()) {
        return question_summary(question, parked, state);
    }
    let palette = crate::theme::palette();
    let marker = item
        .header
        .as_deref()
        .map_or_else(String::new, |header| format!(" · {header}"));
    let mut lines = vec![Line::from(Span::styled(
        format!(
            "{}{} [{}/{}{}] {}",
            if state.is_empty() {
                state
            } else {
                format!("{state} · ")
            },
            if question.items.len() > 1 {
                "◀ ▶"
            } else {
                "◇"
            },
            question.current_index + 1,
            question.items.len(),
            marker,
            item.question
        ),
        Style::default()
            .fg(palette.accent_focus)
            .add_modifier(Modifier::BOLD),
    ))];
    let selections = question.selected();
    for (option_index, option) in item.options.iter().enumerate() {
        let selected = selections.contains(&option_index);
        let cursor = !parked && question.option_cursor == option_index;
        let style = Style::default().fg(if selected || cursor {
            palette.text_primary
        } else {
            palette.text_secondary
        });
        // ``<marker><digit>  <radio>  <label>``: the digit stays the direct
        // answer shortcut and the blank after it is the requested 留白; the
        // hollow/filled circle alone carries selection. Past the ninth option
        // the digit slot stays blank: there is no shortcut, so drawing `10`
        // would promise a key that does nothing.
        let digit = if option_index < QUESTION_DIGIT_SHORTCUTS {
            (option_index + 1).to_string()
        } else {
            " ".to_string()
        };
        let marker = crate::selection::marker(cursor, crate::theme::glyph(|g| &g.selection_bar));
        let mut spans = vec![
            Span::styled(marker, Style::default().fg(palette.accent_info)),
            Span::styled(
                format!("{digit}  {}  ", if selected { "●" } else { "○" }),
                style,
            ),
            Span::styled(option.label.clone(), style),
        ];
        if let Some(description) = &option.description {
            spans.push(Span::styled(
                format!("  {description}"),
                question_secondary_style(),
            ));
        }
        lines.push(Line::from(spans));
    }
    if let Some(editor) = question.freeform_editor() {
        lines.push(freeform_answer_line(
            editor,
            !parked && question.cursor_on_custom(),
            !item.options.is_empty(),
            width,
        ));
    }
    if let Some(detail) = &item.detail {
        lines.push(Line::from(Span::styled(
            detail.clone(),
            question_secondary_style(),
        )));
    }
    if parked {
        lines.push(Line::from(Span::styled(
            tr(k::KEYS_TAB_RETURN_CARD).to_string(),
            question_secondary_style(),
        )));
    } else {
        lines.push(question_hint_line(&question_hint_segments(question, false)));
    }
    lines
}

/// Wrap one card row while keeping its leading indentation. The shared
/// `wrap_line` treats leading blanks as word separators and drops them, which
/// would flatten the option rows' digit column — and the tenth-and-later rows
/// rely on that blank slot to stay aligned with the numbered ones. Card rows
/// only ever indent through the first span, so that run is lifted, the rest is
/// wrapped, and the indent is re-applied to every physical row.
fn wrap_question_line(line: &Line<'static>, width: usize) -> Vec<Line<'static>> {
    let Some(first) = line.spans.first() else {
        return wrap_line(line, width);
    };
    let text = first.content.as_ref();
    let indent_chars = text.len() - text.trim_start_matches(' ').len();
    let indent = indent_chars.min(width.saturating_sub(1));
    if indent == 0 {
        return wrap_line(line, width);
    }
    let rest = &text[indent..];
    let mut spans: Vec<Span<'static>> = Vec::with_capacity(line.spans.len());
    if !rest.is_empty() {
        spans.push(Span::styled(rest.to_string(), first.style));
    }
    spans.extend(line.spans[1..].iter().cloned());
    let inner = Line::from(spans);
    wrap_line(&inner, width - indent)
        .into_iter()
        .map(|mut row| {
            row.spans
                .insert(0, Span::styled(" ".repeat(indent), first.style));
            row
        })
        .collect()
}

/// Width of the Grok-style left accent gutter: the `┃` cell plus one pad.
/// Grok uses five columns (`QUESTION_VIEW_HPAD`) for accent + two left pads +
/// two right pads; the card has no outer padding, so two columns preserve the
/// usable option width while still rendering the full-height edge.
pub(crate) const QUESTION_ACCENT_COLS: usize = 2;

/// The card's usable content width once the accent gutter is reserved.
fn question_content_width(width: usize) -> usize {
    width.saturating_sub(QUESTION_ACCENT_COLS)
}

/// The static accent cell. `bg_base` is `Reset` in the terminal theme, so the
/// focused option row's blue band starts in the content column and the accent
/// stays in the focus colour, outside the selected row.
fn question_accent_span() -> Span<'static> {
    let palette = crate::theme::palette();
    Span::styled(
        format!("{} ", crate::theme::glyph(|g| &g.question_accent)),
        Style::default()
            .fg(palette.accent_focus)
            .bg(palette.bg_base),
    )
}

fn question_accent_row(mut row: Line<'static>) -> Line<'static> {
    row.spans.insert(0, question_accent_span());
    row
}

fn question_accent_rows(rows: Vec<Line<'static>>) -> Vec<Line<'static>> {
    rows.into_iter().map(question_accent_row).collect()
}

/// Logical question lines wrapped to the card's actual content width (the
/// accent gutter is reserved here so height measurement and drawing agree).
pub(crate) fn question_rows(lines: &[Line<'static>], width: usize) -> Vec<Line<'static>> {
    let content_width = question_content_width(width);
    split_line_breaks(lines.to_vec())
        .iter()
        .flat_map(|line| wrap_question_line(line, content_width))
        .collect()
}

/// Physical start row of every logical body line once wrapped at `width`.
fn question_row_starts(logical: &[Line<'static>], width: usize) -> Vec<usize> {
    let mut starts = Vec::with_capacity(logical.len());
    let mut row = 0;
    for line in logical {
        starts.push(row);
        row += question_rows(std::slice::from_ref(line), width).len();
    }
    starts
}

/// Paint the text band only. A line-level inverse style would also invert
/// the focus marker and the accent added after wrapping.
fn selected_card_row(mut row: Line<'static>, width: usize) -> Line<'static> {
    let mut marker = None;
    if let Some(first) = row.spans.first_mut() {
        let glyph = crate::theme::single_cell(|g| &g.selection_bar);
        if let Some(rest) = first.content.strip_prefix(glyph) {
            first.content = rest.to_owned().into();
            marker = Some(Span::styled(
                glyph,
                crate::theme::focus().remove_modifier(Modifier::REVERSED | Modifier::DIM),
            ));
        }
    }
    let mut selected =
        crate::selection::selected(row, width.saturating_sub(usize::from(marker.is_some())));
    for span in &mut selected.spans {
        span.style = selected.style.patch(span.style);
    }
    Line::from(marker.into_iter().chain(selected.spans).collect::<Vec<_>>())
}

fn paint_question_focus(rows: &mut [Line<'static>], start: usize, count: usize, width: usize) {
    for row in rows.iter_mut().skip(start).take(count) {
        *row = selected_card_row(std::mem::take(row), width.max(1));
    }
}

/// Footer while the body overflows: the REAL visible row range (`first-last`
/// of `total` body rows) followed by the keys that still work in that state
/// (the parked card names only the return key).
fn question_scroll_footer(
    question: &PendingQuestion,
    parked: bool,
    first: usize,
    last: usize,
    total: usize,
) -> Line<'static> {
    let range = Span::styled(
        format!("{first}-{last}/{total}  "),
        question_secondary_style(),
    );
    if parked {
        return Line::from(vec![
            range,
            Span::styled(
                tr(k::KEYS_TAB_RETURN_CARD).to_string(),
                question_secondary_style(),
            ),
        ]);
    }
    if !question.editing() {
        let keys = if question.layout.area.is_empty() {
            question_review_keys(question)
        } else {
            tr(k::KEYS_QUESTION_SCROLL_KEYS)
        };
        return Line::from(vec![range, Span::styled(keys, question_secondary_style())]);
    }
    let mut spans = vec![range];
    spans.extend(question_hint_line(&question_hint_segments(question, true)).spans);
    Line::from(spans)
}

pub(crate) fn question_buttons(
    question: &PendingQuestion,
    footer: &mut Line<'static>,
    parked: bool,
    width: usize,
) -> Vec<(usize, usize, crate::blocks::QuestionTarget)> {
    use crate::blocks::QuestionTarget::*;
    let mut hits = Vec::new();
    let mut buttons = Line::default();
    let actions: &[_] = if parked {
        &[(k::KEYS_TAB_RETURN_CARD, Restore)]
    } else if question.phase == QuestionPhase::Expired {
        &[(k::SHEET_CLOSE_HINT, Park)]
    } else if question.preview && !question.sent {
        &[
            (k::QUESTION_SEND, Submit),
            (k::QUESTION_REVISE, Edit),
            (k::KEYS_QUESTION_PARK, Park),
        ]
    } else if !question.editing() || question.current_item().is_some_and(|item| item.approval) {
        &[(k::KEYS_QUESTION_PARK, Park)]
    } else if !question.show_confirm() {
        &[(k::QUESTION_SKIP, Skip), (k::QUESTION_PARK, Park)]
    } else {
        &[
            (k::SIDE_CONFIRM, Confirm),
            (k::QUESTION_SKIP, Skip),
            (k::QUESTION_PARK, Park),
        ]
    };
    let compact = actions
        .iter()
        .map(|(key, _)| tr(key).width() + 3)
        .sum::<usize>()
        > question_content_width(width);
    for &(key, target) in actions {
        let enabled = target != Confirm || question.has_answer();
        let style = if enabled {
            crate::theme::focus()
        } else {
            crate::theme::muted()
        };
        let button = Span::styled(format!("[{}]", tr(key)), style);
        if enabled {
            hits.push((buttons.width(), button.width(), target));
        }
        buttons.push_span(button);
        if !compact {
            buttons.push_span(" ");
        }
    }
    if !parked && question.editing() {
        let budget = question_content_width(width);
        let mut column = buttons.width();
        for span in footer.spans.drain(..) {
            if column + span.width() > budget && span.width() <= budget {
                buttons.push_span("\n");
                column = 0;
            }
            column += span.width();
            buttons.push_span(span);
        }
    }
    *footer = buttons;
    hits
}

fn bind_question_rows(
    question: &mut PendingQuestion,
    parked: bool,
    starts: &[usize],
    buttons: &[(usize, usize, crate::blocks::QuestionTarget)],
    body_height: usize,
    button_offset: usize,
) {
    use crate::blocks::QuestionTarget::*;
    let selectable = question.editing() && (!parked || question.phase.blocking());
    let custom = question.freeform_editor().is_some();
    let layout = &mut question.layout;
    layout.targets.clear();
    layout.item = question.current_index;
    layout.parked = parked;
    let area = layout.area;
    if area.is_empty() {
        return;
    }
    let count = question.items[question.current_index].options.len();
    for row in 0..body_height {
        if !selectable {
            break;
        }
        let physical = row + question.scroll_offset;
        let logical = starts.partition_point(|&start| start <= physical);
        let y = area.y + row as u16;
        if physical == 0 && question.items.len() > 1 {
            for (x, action) in [(0, Previous), (2, Next)] {
                layout.targets.push((
                    Rect::new(area.x + QUESTION_ACCENT_COLS as u16 + x, y, 1, 1),
                    action,
                ));
            }
        }
        if let Some(i) = logical
            .checked_sub(2)
            .filter(|&i| i < count || (i == count && custom))
        {
            layout.targets.push((
                Rect::new(area.x, y, area.width, 1),
                if i == count { Custom } else { Option(i) },
            ));
        }
    }
    if body_height < area.height as usize {
        for &(start, width, target) in buttons {
            let x = area.x + QUESTION_ACCENT_COLS as u16 + start as u16;
            layout.targets.push((
                Rect::new(
                    x,
                    area.y + (body_height + button_offset) as u16,
                    width as u16,
                    1,
                ),
                target,
            ));
        }
    }
}

/// One physical window over the current question. All body rows, including
/// every option continuation and detail, remain reachable before answering.
/// Footer rows are measured from the width-wrapped hint (narrow windows may
/// wrap it onto several rows) but never take the last body row away.
pub(crate) fn question_window(
    question: &mut PendingQuestion,
    parked: bool,
    width: usize,
    height: usize,
    cancel_hint: Option<&'static str>,
    context: String,
) -> Vec<Line<'static>> {
    if height == 0 {
        question.hint_shown = false;
        return Vec::new();
    }
    let mut logical = current_question_lines(question, parked, width, context);
    let Some(mut footer) = logical.pop() else {
        question.hint_shown = false;
        return Vec::new();
    };
    if let Some(cancel) = cancel_hint {
        append_question_cancel_hint(&mut footer, cancel);
    }
    // Record the physical layout: every option's start row and the body's real
    // row count. The key handler reads these to refuse answering an option
    // that the last frame did not show.
    let starts = question_row_starts(&logical, width);
    let option_count = if question.editing() {
        question.current_item().map_or(0, |item| item.options.len())
    } else {
        0
    };
    let has_freeform = question.freeform_editor().is_some();
    let selectable_rows = option_count + usize::from(has_freeform && option_count > 0);
    question.option_rows = (0..option_count)
        .filter_map(|index| starts.get(1 + index).copied())
        .collect();
    let mut body = question_rows(&logical, width);
    question.body_rows = body.len();
    let focus = (!parked && question.editing() && question.option_cursor < selectable_rows)
        .then(|| starts.get(1 + question.option_cursor).copied())
        .flatten()
        .map(|start| {
            let count = question_rows(
                std::slice::from_ref(&logical[1 + question.option_cursor]),
                width,
            )
            .len();
            (start, count)
        });
    if let Some((start, count)) = focus {
        paint_question_focus(&mut body, start, count, question_content_width(width));
    }
    let content_width = question_content_width(width);
    let interactive = !question.layout.area.is_empty();
    let buttons = if interactive {
        question_buttons(question, &mut footer, parked, width)
    } else {
        Vec::new()
    };
    // Minimal has no buttons. Keep its keyboard instructions visible.
    let footer_rows = question_rows(&[footer], width);
    let required = if interactive { 1 } else { footer_rows.len() };
    if body.len() + required <= height {
        question.scroll_offset = 0;
        question.scroll_max = 0;
        question.scroll_to_cursor = false;
        question.hint_shown = !footer_rows.is_empty();
        let body_height = body.len();
        body.extend(footer_rows.into_iter().take(height - body_height));
        bind_question_rows(question, parked, &starts, &buttons, body_height, 0);
        return question_accent_rows(body);
    }
    // Overflow: the scroll footer names the real visible range plus the live
    // keys. Measure it with the widest possible range so the reserved rows can
    // never be exceeded by the final numbers.
    let mut measure = question_scroll_footer(question, parked, 1, body.len(), body.len());
    if let Some(cancel) = cancel_hint {
        append_question_cancel_hint(&mut measure, cancel);
    }
    let range_width = format!(
        "{}-{}/{}  {}",
        body.len(),
        body.len(),
        body.len(),
        tr(k::KEYS_QUESTION_SCROLL_KEYS)
    )
    .width();
    let separate_range = interactive
        && height >= 3
        && content_width < buttons.last().map_or(0, |(x, w, _)| x + w + 1) + range_width;
    let footer_take = if separate_range {
        2
    } else if interactive {
        usize::from(height > 1)
    } else {
        wrap_line(&measure, content_width)
            .len()
            .min(height.saturating_sub(1))
    };
    question.hint_shown = footer_take > 0;
    let body_height = height - footer_take;
    question.scroll_max = body.len().saturating_sub(body_height);
    if question.scroll_to_cursor {
        if let Some((start, _)) = focus {
            question.scroll_offset = start;
        } else if !parked
            && question.freeform_editor().is_some()
            && let Some(&row) = starts.get(1)
        {
            question.scroll_offset = question
                .scroll_offset
                .clamp(row.saturating_sub(body_height.saturating_sub(1)), row);
        }
        question.scroll_to_cursor = false;
    }
    question.scroll_offset = question.scroll_offset.min(question.scroll_max);
    // The range is the real visible first/last row of the real body, not
    // `scroll_max + 1` (`scroll_max` already subtracts the visible height, so
    // that form under-reported the document and never ended at `N/N`).
    let first = question.scroll_offset + 1;
    let last = (question.scroll_offset + body_height).min(body.len());
    let mut footer = question_scroll_footer(question, parked, first, last, body.len());
    if let Some(cancel) = cancel_hint {
        append_question_cancel_hint(&mut footer, cancel);
    }
    let mut visible: Vec<_> = body
        .into_iter()
        .skip(question.scroll_offset)
        .take(body_height)
        .collect();
    if interactive && footer_take > 0 {
        let mut controls = Line::default();
        question_buttons(question, &mut controls, parked, width);
        let mut line = if separate_range {
            Line::default()
        } else {
            std::mem::take(&mut controls)
        };
        // Keep the range and whole key/verb pairs. The buttons already
        // include the parked card's return key.
        for span in footer
            .spans
            .into_iter()
            .take(if parked { 1 } else { usize::MAX })
        {
            if line.width() + span.width() > content_width {
                break;
            }
            line.push_span(span);
        }
        visible.push(line);
        if separate_range {
            visible.push(controls);
        }
    } else {
        visible.extend(
            wrap_line(&footer, content_width)
                .into_iter()
                .take(footer_take),
        );
    }
    bind_question_rows(
        question,
        parked,
        &starts,
        &buttons,
        last - first + 1,
        usize::from(separate_range),
    );
    question_accent_rows(visible)
}

/// approval card (grok permission-prompt shape): tool line, reason, the
/// two options (允许一次 / 拒绝) with the walk cursor, and the key hints.
/// `parked` renders the Tab-return hint instead of the card keys.
/// 带 callId 配对的参数预览——「将执行」的命令/摘要
/// 折叠展示（首个非空行命令 accent，余行 dim；>5 行截断计数，审批时可见将
/// 要执行什么）。
/// 配对的完整原始参数可经 Ctrl+F 展开/收起（Grok
/// `permission_view` 的同名手势）；展开只增加卡片正文，决策行走
/// walk/Esc/Ctrl+C 的原阶梯，展开本身不产生任何审批 action。
fn approval_accent_span() -> Span<'static> {
    let palette = crate::theme::palette();
    Span::styled(
        format!("{} ", crate::theme::glyph(|g| &g.question_accent)),
        Style::default().fg(palette.warning).bg(palette.bg_base),
    )
}

fn approval_accent_rows(rows: Vec<Line<'static>>) -> Vec<Line<'static>> {
    rows.into_iter()
        .map(|mut row| {
            row.spans.insert(0, approval_accent_span());
            row
        })
        .collect()
}

pub(crate) fn approval_card_lines(
    approval: &PendingApproval,
    position: (usize, usize),
    parked: bool,
    width: usize,
) -> Vec<Line<'static>> {
    let content_width = if width == usize::MAX {
        width
    } else {
        width.saturating_sub(QUESTION_ACCENT_COLS)
    };
    let mut lines = vec![Line::styled(
        approval_title(approval, position, content_width),
        approval_header_style(),
    )];
    lines.extend(approval_card_body(approval, content_width));
    if let Some(expand) = approval_expand_hint(approval, parked) {
        lines.push(expand);
    }
    if let Some(collapse) = approval_collapse_hint(approval, parked) {
        lines.push(collapse);
    }
    lines.extend(approval_card_choices(approval, parked, content_width));
    lines.push(approval_card_hint(parked, position.1, content_width));
    approval_accent_rows(lines)
}

fn approval_title(card: &PendingApproval, (index, count): (usize, usize), width: usize) -> String {
    let id = crate::selection::truncate(&card.binding.request_id, 12);
    let tool = if card.tool_name == "apply_patch" {
        tr(k::PATCH_APPROVAL)
    } else {
        &card.tool_name
    };
    let title = if count > 1 {
        let other = tw!(k::APPROVAL_COLLAPSED, "n" => count - 1);
        format!("? [{index}/{count}] {other} · {tool} · {id}")
    } else {
        format!("? approval · {tool} · {id}")
    };
    crate::selection::truncate(&title, width)
}

/// Folded preview shows at most this many summary lines; the rest is counted
/// (or, when the full arguments are paired, replaced by the pinned Ctrl+F row).
const APPROVAL_PREVIEW_ROWS: usize = 5;

/// 折叠预览的摘要行：按原文逐行展平、去空行（首行命令由 `title` 提供）。
fn approval_preview_rest(rest: &[String]) -> Vec<String> {
    rest.iter()
        .flat_map(|line| line.lines())
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(String::from)
        .collect()
}

fn patch_overview(targets: &[String], width: usize) -> String {
    let count = targets.len().min(3);
    let more = if targets.len() > count { " …" } else { "" };
    let budget = width.saturating_sub(crate::selection::display_width(more) + count - 1) / count;
    let names = targets[..count]
        .iter()
        .map(|name| crate::selection::truncate(name, budget))
        .collect::<Vec<_>>();
    format!("{}{more}", names.join(" "))
}

fn approval_card_body(approval: &PendingApproval, width: usize) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    let reason = match crate::i18n::locale() {
        crate::i18n::Locale::Zh => approval.reason_zh.as_ref().or(approval.reason.as_ref()),
        crate::i18n::Locale::En => approval.reason.as_ref(),
    };
    let call = approval
        .binding
        .call_id
        .as_deref()
        .filter(|id| !id.trim().is_empty())
        .map(|id| Line::styled(format!("  callId · {id}"), crate::theme::muted()));
    if approval.preview.is_none() {
        lines.push(Line::styled(
            tr(k::APPROVAL_UNVERIFIED),
            crate::theme::muted(),
        ));
    }
    if approval.tool_name == "apply_patch"
        && let Some(preview) = &approval.preview
    {
        if approval.expanded
            && let Some(raw) = &approval.argument_lines
        {
            lines.extend(raw.iter().cloned());
        } else {
            for (index, text) in preview.iter().enumerate() {
                let color = if index == 0 {
                    crate::theme::palette().warning
                } else if text.starts_with(tr(k::PATCH_DELETE)) {
                    crate::theme::palette().accent_error
                } else if text.starts_with(tr(k::PATCH_ADD)) {
                    crate::theme::palette().accent_success
                } else {
                    crate::theme::palette().accent_tool
                };
                lines.push(Line::from(Span::styled(
                    text.clone(),
                    Style::default().fg(color),
                )));
                if index == 0 && width <= 60 && approval.patch_targets.len() > 1 {
                    lines.push(Line::styled(
                        patch_overview(&approval.patch_targets, width),
                        Style::default().fg(crate::theme::palette().accent_tool),
                    ));
                }
            }
        }
        if let Some(reason) = reason {
            lines.push(Line::from(Span::styled(
                reason.clone(),
                crate::theme::muted(),
            )));
        }
        lines.extend(call);
        return lines;
    }
    lines.extend(call);
    if let Some(reason) = reason {
        lines.push(Line::styled(reason.clone(), crate::theme::muted()));
    }
    // 参数预览（折叠面）：第 1 行 = 命令（accent_tool），第 2 行起 = 摘要
    // dim；超过 5 行折叠为计数行（宁短不溢出阻塞面预算）。展开面把摘要
    // 换成配对的完整原始参数（verbatim JSON，必要时美化缩进），命令行保留
    // 作上下文；未配对（无 arguments）时只有折叠预览，Ctrl+F no-op。
    // （真实宿主审批证据）：Ctrl+F 入口不在这里 —— 长 reason 会
    // 吃满正文预算并把它裁掉；入口由 `approval_expand_hint` 作为钉住行渲染
    // 在决策行上方。
    if let Some(preview) = &approval.preview
        && let Some((command, rest)) = preview.split_first()
    {
        let command = command.trim();
        if !command.is_empty() {
            lines.insert(
                0,
                Line::from(Span::styled(
                    tw!(k::APPROVAL_EXEC, "cmd" => command),
                    Style::default().fg(crate::theme::palette().accent_tool),
                )),
            );
        }
        if approval.expanded
            && let Some(argument_lines) = &approval.argument_lines
        {
            lines.extend(argument_lines.iter().cloned());
            return lines;
        }
        let rest = approval_preview_rest(rest);
        for (idx, detail) in rest.iter().take(APPROVAL_PREVIEW_ROWS).enumerate() {
            let prefix = if idx == 0 && command.is_empty() {
                tr(k::APPROVAL_EXEC_PREFIX)
            } else {
                "  "
            };
            lines.push(Line::from(Span::styled(
                format!("{prefix}{detail}"),
                crate::theme::muted(),
            )));
        }
        if approval.argument_lines.is_none() && rest.len() > APPROVAL_PREVIEW_ROWS {
            lines.push(Line::from(Span::styled(
                tw!(k::APPROVAL_MORE_ROWS, "n" => rest.len() - APPROVAL_PREVIEW_ROWS),
                crate::theme::muted(),
            )));
        }
    }
    lines
}

/// 折叠态的 Ctrl+F 入口（与 Grok `permission_view` 同形的
/// `… Ctrl-F to expand` 提示）。它属于钉住的卡片镶边而不是可滚正文：真实
/// 宿主把 escalation justification 作为 verbatim 长 reason 填满正文时，该行
/// 仍留在决策行上方，用户不会只剩一个「N more lines」计数。未配对（缺/重
/// 复 callId）、无参数、已展开或已 park 时都没有入口。
fn approval_expand_hint(approval: &PendingApproval, parked: bool) -> Option<Line<'static>> {
    let hidden = approval_expand_hidden(approval, parked)?;
    Some(Line::from(Span::styled(
        if hidden > 0 {
            tw!(k::APPROVAL_EXPAND_MORE, "n" => hidden)
        } else {
            tr(k::APPROVAL_EXPAND).to_string()
        },
        crate::theme::muted(),
    )))
}

fn patch_buttons_fit(approval: &PendingApproval, width: usize) -> bool {
    approval.tool_name == "apply_patch" && width.saturating_sub(QUESTION_ACCENT_COLS) >= 41
}

/// Folded preview lines beyond the five-line budget; `None` when the card has
/// no trustworthy Ctrl+F entry (unpaired identity, no arguments, expanded or
/// parked). Zero means every preview line already fits.
fn approval_expand_hidden(approval: &PendingApproval, parked: bool) -> Option<usize> {
    if approval.expanded || parked {
        return None;
    }
    let preview = approval.preview.as_deref()?;
    approval.argument_lines.as_ref()?;
    if approval.tool_name == "apply_patch" {
        return Some(0);
    }
    let (_, rest) = preview.split_first()?;
    Some(
        approval_preview_rest(rest)
            .len()
            .saturating_sub(APPROVAL_PREVIEW_ROWS),
    )
}

/// 完整参数的呈现行。参数本身是 model 产出的 verbatim JSON
/// 字符串；能解析时按原文重排缩进（只改无意义的空白，保留键序、重复键与
/// 数字字面量——不经 serde 值往返，避免把原文重建成另一份 JSON），不可
/// 解析时按原文逐行展示——不伪造、不吞掉失败载荷。只在审批卡建立时调用
/// 一次；之后渲染/滚动复用 `PendingApproval::argument_lines`。
pub(crate) fn prepare_approval_argument_lines(arguments: &str) -> Vec<Line<'static>> {
    let text = if serde_json::from_str::<serde_json::Value>(arguments).is_ok() {
        reindent_json_verbatim(arguments)
    } else {
        arguments.to_string()
    };
    text.lines()
        .map(|line| Line::from(Span::styled(format!("  {line}"), crate::theme::muted())))
        .collect()
}

/// Insert readable indentation without re-serializing the JSON. Only
/// insignificant whitespace outside strings changes: member order, duplicate
/// keys, escapes and number literals stay byte-for-byte as the model produced
/// them. Callers validate the input first.
fn reindent_json_verbatim(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + text.len() / 4);
    let mut indent = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if in_string {
            out.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => {
                in_string = true;
                out.push(ch);
            }
            '{' | '[' => {
                out.push(ch);
                let mut lookahead = chars.clone();
                let next = lookahead.find(|c| !c.is_whitespace());
                let empty = matches!((ch, next), ('{', Some('}')) | ('[', Some(']')));
                if empty {
                    continue;
                }
                indent += 1;
                out.push('\n');
                out.push_str(&"  ".repeat(indent));
            }
            '}' | ']' => {
                if !out.ends_with('{') && !out.ends_with('[') {
                    indent = indent.saturating_sub(1);
                    out.push('\n');
                    out.push_str(&"  ".repeat(indent));
                }
                out.push(ch);
            }
            ',' => {
                out.push(ch);
                out.push('\n');
                out.push_str(&"  ".repeat(indent));
            }
            ':' => {
                out.push(ch);
                out.push(' ');
            }
            c if c.is_whitespace() => {}
            c => out.push(c),
        }
    }
    out
}

fn approval_collapse_hint(approval: &PendingApproval, parked: bool) -> Option<Line<'static>> {
    (approval.expanded
        && approval.argument_lines.is_some()
        && approval.preview.is_some()
        && !parked)
        .then(|| {
            Line::from(Span::styled(
                tr(k::APPROVAL_COLLAPSE),
                crate::theme::muted(),
            ))
        })
}

fn approval_card_choices(
    approval: &PendingApproval,
    parked: bool,
    width: usize,
) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    let mono = crate::theme::color_support() == crate::theme::ColorSupport::Mono;
    for (idx, label) in [tr(k::APPROVAL_ALLOW_ONCE), tr(k::APPROVAL_DENY)]
        .into_iter()
        .enumerate()
    {
        let cursor = !parked && approval.cursor == idx;
        let text = format!(
            "{}[{}] {label}",
            crate::selection::marker(cursor, crate::theme::glyph(|g| &g.selection_bar)),
            idx + 1
        );
        let text = if width == usize::MAX {
            text
        } else {
            crate::selection::truncate(&text, width.max(1))
        };
        let style = if mono {
            crate::theme::inline_approval_choice_style(cursor)
        } else {
            Style::default().fg(if cursor {
                crate::theme::palette().accent_info
            } else {
                crate::theme::palette().gray
            })
        };
        let line = Line::from(Span::styled(text, style));
        // Only the two decision rows are options: the reason/arguments body is
        // rendered as plain text elsewhere and never receives the focus band.
        lines.push(if cursor && !mono && width != usize::MAX {
            selected_card_row(line, width)
        } else {
            line
        });
    }
    lines
}

fn approval_card_hint(parked: bool, count: usize, width: usize) -> Line<'static> {
    let key = if parked {
        k::KEYS_TAB_RETURN_CARD
    } else if count > 1 {
        k::APPROVAL_GROUP
    } else {
        k::KEYS_APPROVAL
    };
    let text = tr(key);
    let text = if text.width() <= width {
        text
    } else {
        tr(k::KEYS_QUESTION_PARK)
    };
    Line::styled(
        crate::selection::truncate(text, width),
        crate::theme::muted(),
    )
}

/// Physical (width-wrapped) row count of the whole approval card — the
/// Fullscreen layout budget uses this so a long expanded argument body pushes
/// the timeline instead of being silently clipped horizontally. The expanded
/// body is taken from the per-width, per-language cache so the layout pass never
/// re-parses/re-wraps a huge argument payload on every frame.
pub(crate) fn approval_rows(approval: &mut PendingApproval, parked: bool, width: usize) -> usize {
    let width = width.saturating_sub(QUESTION_ACCENT_COLS).max(1);
    let expanded =
        approval.expanded && approval.argument_lines.is_some() && approval.preview.is_some();
    let body_rows = if expanded {
        expanded_body_rows(approval, width).len()
    } else {
        approval_card_body(approval, width)
            .iter()
            .map(|line| wrap_approval_line(line, width).len())
            .sum()
    };
    // One status row + body + the pinned footer (Ctrl+F expand entry while
    // collapsed, scroll/collapse entry while expanded) + decisions + the key
    // hint. This mirrors `approval_window`'s tall-window layout.
    let footer_rows = if expanded {
        usize::from(!parked)
    } else {
        usize::from(approval_expand_hint(approval, parked).is_some())
    };
    if patch_buttons_fit(approval, width + QUESTION_ACCENT_COLS) {
        return body_rows + 2;
    }
    1 + body_rows + footer_rows + 2 + 1
}

/// Wrap one approval-card row while keeping its leading indentation. The
/// generic `wrap_line` treats leading spaces as a word separator and drops
/// them, which would flatten the JSON hierarchy of the expanded arguments;
/// approval body rows are single-span (reason/command/argument text), so the
/// indent and its style can be re-applied to every wrapped row.
fn wrap_approval_line(line: &Line<'static>, width: usize) -> Vec<Line<'static>> {
    if width == 0 || line.spans.len() != 1 {
        return wrap_line(line, width);
    }
    let span = &line.spans[0];
    let text = span.content.as_ref();
    let indent = text.len() - text.trim_start_matches(' ').len();
    if indent == 0 {
        return wrap_line(line, width);
    }
    let indent = indent.min(width.saturating_sub(1));
    let rest = &text[indent..];
    if rest.is_empty() {
        return vec![line.clone()];
    }
    let inner = Line::from(Span::styled(rest.to_string(), span.style));
    wrap_line(&inner, width.saturating_sub(indent).max(1))
        .into_iter()
        .map(|mut row| {
            row.spans
                .insert(0, Span::styled(" ".repeat(indent), span.style));
            row
        })
        .collect()
}

/// Cached physical rows for the expanded body (reason + command + verbatim
/// arguments). Keyed by width: resize re-wraps once, scrolling and height
/// budgeting reuse the same rows.
fn expanded_body_rows(approval: &mut PendingApproval, width: usize) -> Arc<Vec<Line<'static>>> {
    let key = (width, crate::i18n::locale());
    if let Some((cached, rows)) = &approval.argument_wrap
        && *cached == key
    {
        return Arc::clone(rows);
    }
    let rows: Vec<Line<'static>> = approval_card_body(approval, width)
        .iter()
        .flat_map(|line| wrap_approval_line(line, width))
        .collect();
    let rows = Arc::new(rows);
    approval.argument_wrap = Some((key, Arc::clone(&rows)));
    rows
}

#[derive(Clone, Copy)]
struct ApprovalViewport {
    total: usize,
    start: usize,
    end: usize,
    rows: usize,
    max_scroll: usize,
    footer: bool,
}

/// Physical window over one approval card. The two decision rows are pinned;
/// one compact status row, the wrapped body and the pinned footer take the
/// remaining rows. When the complete arguments are expanded the body scrolls
/// (PageUp/PageDown and the Viewer's line keys), so both the head and the
/// last row are reachable instead of the card silently following its tail; the
/// footer names the visible range.
///
/// （真实宿主证据）：折叠态的 Ctrl+F 入口是钉住的镶边，不是正文
/// 尾部。长 verbatim escalation reason 可以吃满正文预算，但只要卡片有
/// status + 入口 + 两个决策（4 行），入口就占一行而不与正文抢位置；再小
/// （3 行及以下）时状态行诚实写明「N 行未显示（窗口过小）」，两个安全决策
/// 仍然拥有整张卡。展开态沿用旧阶梯（footer 需至少一行正文陪着），3-4 行
/// 时状态行给出可见区间/PgUp/Dn，绝不假装正文已完整可见。
pub(crate) fn approval_window(
    approval: &mut PendingApproval,
    position: (usize, usize),
    parked: bool,
    width: usize,
    height: usize,
) -> Vec<Line<'static>> {
    if height == 0 {
        approval.hint_shown = false;
        return Vec::new();
    }
    let content_width = width.saturating_sub(QUESTION_ACCENT_COLS).max(1);
    approval.buttons.clear();
    let patch = patch_buttons_fit(approval, width);
    let choices = if patch {
        let mut row = Line::default();
        let buttons = [
            (
                "1",
                tr(k::APPROVAL_ALLOW_ONCE),
                KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE),
            ),
            (
                "2",
                tr(k::APPROVAL_DENY),
                KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE),
            ),
            (
                "Esc",
                tr(k::PATCH_PARK),
                KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
            ),
            (
                "^F",
                tr(if approval.expanded {
                    k::PATCH_CLOSE
                } else {
                    k::PATCH_RAW
                }),
                KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL),
            ),
        ];
        for (index, (key, label, event)) in buttons.into_iter().enumerate() {
            if index == 3 && approval.argument_lines.is_none() {
                break;
            }
            let selected = index == approval.cursor;
            let mark = if selected {
                crate::theme::single_cell(|g| &g.selection_bar)
            } else {
                " "
            };
            let span = Span::styled(
                format!("{key} {label}{}", if index >= 2 { "" } else { " " }),
                crate::theme::inline_approval_choice_style(selected),
            );
            if row.width() + 1 + span.width() > content_width {
                break;
            }
            approval.buttons.push((
                Rect::new(
                    (QUESTION_ACCENT_COLS + row.width()) as u16,
                    0,
                    (span.width() + 1) as u16,
                    1,
                ),
                event,
            ));
            row.push_span(Span::styled(mark, crate::theme::focus()));
            row.spans.push(span);
        }
        vec![row]
    } else {
        approval_card_choices(approval, parked, content_width)
    };
    if height == 1 {
        approval.view_rows = 0;
        approval.scroll_max = 0;
        approval.hint_shown = false;
        return approval_accent_rows(vec![
            choices[approval.cursor.min(choices.len() - 1)].clone(),
        ]);
    }
    if height <= choices.len() {
        approval.view_rows = 0;
        approval.scroll_max = 0;
        approval.hint_shown = false;
        return approval_accent_rows(choices.into_iter().take(height).collect());
    }
    let width = width.saturating_sub(QUESTION_ACCENT_COLS).max(1);
    let expanded =
        approval.expanded && approval.argument_lines.is_some() && approval.preview.is_some();
    let body = if expanded {
        expanded_body_rows(approval, width)
    } else {
        Arc::new(
            approval_card_body(approval, width)
                .iter()
                .flat_map(|line| wrap_approval_line(line, width))
                .collect::<Vec<_>>(),
        )
    };
    let body_len = body.len();
    let expand_hidden = approval_expand_hidden(approval, parked);
    let mut remaining = height - choices.len();
    remaining = remaining.saturating_sub(1); // compact status/header row
    // Expanded: the scroll/collapse footer sits above the decisions, but only
    // earns a row when at least one body row survives beside it. Collapsed: the
    // Ctrl+F entry is the only way to read a body clipped by a long reason, so
    // it wins the last remaining row instead of the body.
    let show_footer = !patch
        && if expanded {
            !parked && remaining >= 2
        } else {
            expand_hidden.is_some() && remaining >= 1
        };
    if show_footer {
        remaining -= 1;
    }
    // The key hint takes any leftover row (a body-less card fits it one row
    // earlier); when a body exists it keeps at least one visible row. This is
    // the actual-space rule: a five-row short card shows its keys instead of
    // relying on a hardcoded minimum height.
    let show_hint = !patch && remaining > usize::from(!body.is_empty());
    approval.hint_shown = show_hint;
    if show_hint {
        remaining -= 1;
    }
    let view_rows = remaining.min(body_len);
    let max_scroll = body_len.saturating_sub(view_rows);
    approval.scroll = approval.scroll.min(max_scroll);
    approval.scroll_max = max_scroll;
    approval.view_rows = view_rows;
    let start = approval.scroll;
    let end = (start + view_rows).min(body_len);
    let view = ApprovalViewport {
        total: body_len,
        start,
        end,
        rows: view_rows,
        max_scroll,
        footer: show_footer,
    };
    let mut out = Vec::with_capacity(height);
    if patch {
        let range = if max_scroll > 0 {
            format!(
                " · {}-{end}/{body_len} · {}",
                start + 1,
                tr(k::APPROVAL_PAGE)
            )
        } else {
            String::new()
        };
        let header = approval_title(
            approval,
            position,
            content_width.saturating_sub(range.width()),
        );
        out.push(Line::styled(
            format!("{header}{range}"),
            approval_header_style(),
        ));
    } else {
        out.push(approval_status_line(
            approval,
            position,
            parked,
            content_width,
            expanded,
            view,
        ));
    }
    out.extend(body[start..end].iter().cloned());
    if show_footer {
        out.push(if expanded {
            approval_footer_line(view, content_width)
        } else {
            approval_expand_footer_line(expand_hidden.unwrap_or(0), content_width)
        });
    }
    out.extend(choices);
    if show_hint {
        out.push(approval_card_hint(parked, position.1, content_width));
    }
    approval_accent_rows(out)
}

/// One physical status/header row. It is deliberately truncated rather than
/// wrapped: at tiny heights a wrapped title would starve the body. The text
/// prioritizes the reading fact (hidden body or the live range + scroll keys)
/// before the full `approval · tool` label.
fn approval_status_line(
    approval: &PendingApproval,
    position: (usize, usize),
    parked: bool,
    width: usize,
    expanded: bool,
    view: ApprovalViewport,
) -> Line<'static> {
    let header = approval_title(approval, position, width);
    let tool = approval.tool_name.trim();
    if position.1 > 1 && view.rows > 0 {
        return Line::styled(header, approval_header_style());
    }
    if parked {
        return fit_approval_text(vec![header], width, approval_header_style());
    }
    let candidates = if expanded {
        if view.rows == 0 && view.total > 0 {
            vec![
                tw!(k::APPROVAL_STATUS_HIDDEN, "tool" => tool, "n" => view.total),
                tw!(k::APPROVAL_STATUS_HIDDEN_SHORT, "n" => view.total),
            ]
        } else if view.max_scroll > 0 && !view.footer {
            vec![
                tw!(
                    k::APPROVAL_STATUS_SCROLL,
                    "tool" => tool,
                    "start" => view.start + 1,
                    "end" => view.end,
                    "total" => view.total
                ),
                tw!(
                    k::APPROVAL_STATUS_SCROLL_SHORT,
                    "start" => view.start + 1,
                    "end" => view.end,
                    "total" => view.total
                ),
            ]
        } else {
            vec![header]
        }
    } else if view.total > view.rows {
        let hidden = view.total - view.rows;
        if view.rows == 0 {
            vec![
                tw!(k::APPROVAL_STATUS_HIDDEN, "tool" => tool, "n" => hidden),
                tw!(k::APPROVAL_STATUS_HIDDEN_SHORT, "n" => hidden),
            ]
        } else {
            vec![
                tw!(k::APPROVAL_STATUS_CLIPPED, "tool" => tool, "n" => hidden),
                tw!(k::APPROVAL_STATUS_CLIPPED_SHORT, "n" => hidden),
            ]
        }
    } else {
        vec![header]
    };
    fit_approval_text(candidates, width, approval_header_style())
}

/// Range/collapse footer with width-aware fallbacks. The old single 47-column
/// line was clipped verbatim below 47 columns, hiding the only scroll entry;
/// the compact variants keep at least PgUp/Dn visible down to narrow windows.
fn approval_footer_line(view: ApprovalViewport, width: usize) -> Line<'static> {
    let candidates = if view.max_scroll > 0 {
        vec![
            tw!(
                k::APPROVAL_SCROLL,
                "start" => view.start + 1,
                "end" => view.end,
                "total" => view.total
            ),
            tw!(
                k::APPROVAL_SCROLL_COMPACT,
                "start" => view.start + 1,
                "end" => view.end,
                "total" => view.total
            ),
            tw!(
                k::APPROVAL_SCROLL_MIN_COLLAPSE,
                "start" => view.start + 1,
                "end" => view.end,
                "total" => view.total
            ),
            tr(k::APPROVAL_SCROLL_AND_COLLAPSE_KEYS).to_string(),
            tw!(
                k::APPROVAL_SCROLL_MIN,
                "start" => view.start + 1,
                "end" => view.end,
                "total" => view.total
            ),
            tr(k::APPROVAL_SCROLL_KEYS).to_string(),
        ]
    } else {
        vec![
            tr(k::APPROVAL_COLLAPSE).to_string(),
            tr(k::APPROVAL_COLLAPSE_COMPACT).to_string(),
            tr(k::APPROVAL_COLLAPSE_KEYS).to_string(),
        ]
    };
    fit_approval_text(candidates, width, approval_hint_style())
}

/// Width-aware collapsed Ctrl+F entry. The full row names the hidden preview
/// count and the gesture; narrow widths fall back to a bare `Ctrl+F` so the
/// entry never gets truncated before the gesture on a real card.
fn approval_expand_footer_line(hidden: usize, width: usize) -> Line<'static> {
    let candidates = if hidden > 0 {
        vec![
            tw!(k::APPROVAL_EXPAND_MORE, "n" => hidden),
            tw!(k::APPROVAL_EXPAND_MORE_COMPACT, "n" => hidden),
            tr(k::APPROVAL_EXPAND_COMPACT).to_string(),
            tr(k::APPROVAL_EXPAND_KEYS).to_string(),
        ]
    } else {
        vec![
            tr(k::APPROVAL_EXPAND).to_string(),
            tr(k::APPROVAL_EXPAND_COMPACT).to_string(),
            tr(k::APPROVAL_EXPAND_KEYS).to_string(),
        ]
    };
    fit_approval_text(candidates, width, approval_hint_style())
}

/// Pick the first candidate that fits `width`; if none does, truncate the
/// shortest (last) candidate. Never emits a row wider than the window.
fn fit_approval_text(mut candidates: Vec<String>, width: usize, style: Style) -> Line<'static> {
    let width = width.max(1);
    let text = candidates
        .iter()
        .find(|text| UnicodeWidthStr::width(text.as_str()) <= width)
        .cloned()
        .unwrap_or_else(|| {
            let fallback = candidates.pop().unwrap_or_default();
            truncate_prefix(&fallback, width).0
        });
    Line::from(Span::styled(text, style))
}

fn approval_header_style() -> Style {
    Style::default()
        .fg(crate::theme::palette().warning)
        .add_modifier(Modifier::BOLD)
}

fn approval_hint_style() -> Style {
    crate::theme::muted()
}

/// 从子会话事件推导 model 标签 —— 官方 request 元数据（
/// `request/context` 扁平 `{ provider, model }` 或 `request/header`
/// `header.config.model`），取最后一条非空 model（与 meta 行同一数据
/// 面，不引入第二事实源）。elapsed 不做：无单条事件可权威推导（省略）。
pub(crate) fn transcript_model_label(events: &[PresentationEvent]) -> Option<String> {
    let mut label = None;
    for event in events {
        if event.is_control() {
            continue;
        }
        let candidate = match event.kind.as_str() {
            kind::REQUEST_CONTEXT => payload_str(&event.payload, "model"),
            kind::REQUEST_HEADER => event
                .payload
                .get("header")
                .and_then(|header| header.get("config"))
                .and_then(|config| config.get("model"))
                .and_then(|value| value.as_str())
                .map(String::from),
            _ => None,
        };
        if candidate.as_deref().is_some_and(|value| !value.is_empty()) {
            label = candidate;
        }
    }
    label
}

/// runtime image admission limits (presentation numbers only — red
/// line 4). Carried by the host in the `chat_start` control payload
/// (`imageLimits: { maxImageBytes, maxImagesPerMessage }`, read from the
/// attachment store); `Default` matches the 0.1.5-rc.1 `dsh-attachment-local`
/// defaults so an absent DTO is never stricter than the host gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageLimits {
    pub max_bytes: usize,
    pub max_count: usize,
}

/// Human-readable byte cap for notice text: whole MiB → `N MB`, whole KiB →
/// `N KB`, otherwise raw bytes (notices live on one composer hint row).
pub(crate) fn human_byte_limit(bytes: usize) -> String {
    if bytes % (1024 * 1024) == 0 {
        format!("{} MB", bytes / (1024 * 1024))
    } else if bytes % 1024 == 0 {
        format!("{} KB", bytes / 1024)
    } else {
        tw!(k::COMMON_BYTES, "n" => bytes)
    }
}

/// （外部； 合同「Boundary 与 lineage 合同」）：fork /
/// rewind 确认 action 的 surface identity 盖章 —— 构造时刻模型持有的
/// session id、generation 与 projection revision（session_reset / 快照学到的
/// 最后一个值；从未收到过为 `None`）。TS admission（`admitBranchIdentity`）据
/// 此 fail-closed 重验证 exact active session / generation / Session Log seq：旧
/// generation 或旧 projection 的确认被可见拒绝，不依赖宿主创建分支时兜底。
/// contextual `f` 的 projection revision 来自 Rust 已应用的 durable watermark；
/// rewind picker 的 revision 来自 TS picker payload，缺失则保持缺失并由 TS 拒绝。
/// 仅 stamp `pply` / `rewind-apply`；其余 action 零影响。
pub(crate) fn stamp_branch_identity(mut action: TuiAction, model: &TimelineModel) -> TuiAction {
    action = stamp_surface_identity(action, model);
    if action.r#type == "fork-apply" {
        action.projection_revision = model.applied_seq();
    }
    action
}

/// Stamp the surface that PRODUCED an action with its session identity and the
/// last generation it applied from the host (`session_reset`). TS admission
/// compares this exact pair against its delivered window and fails closed, so a
/// panel that belongs to an old window can never mutate the new session's
/// queue/state after a switch or a generation bump.
pub(crate) fn stamp_surface_identity(mut action: TuiAction, model: &TimelineModel) -> TuiAction {
    action.session_id = model.session_id.clone();
    action.generation = model.generation.map(|value| value as i64);
    action
}
impl PickerModel {
    pub fn new(options: &PickerOptions) -> Self {
        let mut items = vec![PickerItem::New];
        for session in &options.sessions {
            items.push(PickerItem::Session {
                session_id: session.session_id.clone(),
                cwd: session.cwd.clone(),
                created_at: session.created_at.map(|v| v as u64),
                title: session.title.clone(),
                parent_session: session.parent_session.clone(),
            });
        }
        Self {
            all_items: items.clone(),
            items,
            selected: 0,
            filter: String::new(),
            prompt: options
                .prompt
                .clone()
                .unwrap_or_else(|| tr(k::START_PROMPT).into()),
            quit_arm: None,
        }
    }

    pub fn item_count(&self) -> usize {
        self.items.len()
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    pub fn move_up(&mut self) {
        if self.selected > 0 {
            self.selected -= 1;
        }
    }

    pub fn move_down(&mut self) {
        if self.selected + 1 < self.items.len() {
            self.selected += 1;
        }
    }

    pub fn push_filter(&mut self, ch: char) {
        if ch.is_control() {
            return;
        }
        self.filter.push(ch);
        self.rebuild_filter();
    }

    pub fn pop_filter(&mut self) {
        self.filter.pop();
        self.rebuild_filter();
    }

    pub fn clear_filter(&mut self) {
        self.filter.clear();
        self.rebuild_filter();
    }

    fn rebuild_filter(&mut self) {
        let needle = self.filter.to_lowercase();
        self.items = self
            .all_items
            .iter()
            .filter(|item| match item {
                PickerItem::New => true,
                PickerItem::Session {
                    session_id,
                    cwd,
                    title,
                    parent_session,
                    ..
                } => {
                    needle.is_empty()
                        || [
                            Some(session_id.as_str()),
                            cwd.as_deref(),
                            title.as_deref(),
                            parent_session.as_deref(),
                        ]
                        .into_iter()
                        .flatten()
                        .any(|value| value.to_lowercase().contains(&needle))
                }
            })
            .cloned()
            .collect();
        self.selected = self.selected.min(self.items.len().saturating_sub(1));
    }

    /// The selected row's resume id — `None` means "create a new session".
    pub fn selected_session_id(&self) -> Option<String> {
        match &self.items[self.selected] {
            PickerItem::New => None,
            PickerItem::Session { session_id, .. } => Some(session_id.clone()),
        }
    }

    /// Render the picker as styled lines (testable headlessly).
    pub fn render_lines(&self) -> Vec<Line<'static>> {
        self.render_lines_with_width(None)
    }

    /// Width-aware form used by the renderer. The session title and its
    /// metadata tail are blank-separated columns (no `·`); the title column is
    /// aligned across rows and the selected row is filled edge to edge. On a
    /// narrow screen the metadata tail is truncated/dropped before the title.
    pub fn render_lines_with_width(&self, width: Option<usize>) -> Vec<Line<'static>> {
        let mut out = vec![Line::from(Span::styled(
            self.prompt.clone(),
            Style::default()
                .fg(crate::theme::palette().accent_system)
                .add_modifier(Modifier::BOLD),
        ))];
        out.push(Line::from(vec![
            Span::styled(tr(k::START_FILTER_LABEL), crate::theme::muted()),
            Span::styled(
                if self.filter.is_empty() {
                    tr(k::START_FILTER_PLACEHOLDER).to_string()
                } else {
                    self.filter.clone()
                },
                if self.filter.is_empty() {
                    crate::theme::muted()
                } else {
                    Style::default().fg(crate::theme::palette().accent_info)
                },
            ),
        ]));
        let title_of = |item: &PickerItem| match item {
            PickerItem::New => tr(k::START_NEW).to_string(),
            PickerItem::Session {
                session_id, title, ..
            } => title.clone().unwrap_or_else(|| session_id.clone()),
        };
        let title_max = self
            .items
            .iter()
            .map(|item| crate::selection::display_width(&title_of(item)))
            .max()
            .unwrap_or(0);
        let gap = crate::selection::COLUMN_GAP;
        for (idx, item) in self.items.iter().enumerate() {
            let here = idx == self.selected;
            let marker = Span::styled(
                crate::selection::marker(here, crate::theme::glyph(|g| &g.selection_bar)),
                Style::default().fg(crate::theme::palette().accent_info),
            );
            let line = match item {
                PickerItem::New => {
                    let label = tr(k::START_NEW);
                    let label = match width {
                        Some(total) => crate::selection::truncate(
                            label,
                            total.saturating_sub(crate::selection::MARKER_GUTTER).max(1),
                        ),
                        None => label.to_string(),
                    };
                    Line::from(vec![
                        marker,
                        Span::styled(
                            label,
                            Style::default().fg(crate::theme::palette().accent_info),
                        ),
                    ])
                }
                PickerItem::Session {
                    session_id,
                    cwd,
                    created_at,
                    title,
                    parent_session,
                } => {
                    let title_text = title.clone().unwrap_or_else(|| session_id.clone());
                    let mut meta: Vec<String> = Vec::new();
                    if title.is_some() {
                        meta.push(session_id.clone());
                    }
                    if let Some(cwd) = cwd {
                        meta.push(cwd.clone());
                    }
                    if let Some(created_at) = created_at {
                        meta.push(format_ts(*created_at as f64, 0));
                    }
                    if let Some(parent) = parent_session {
                        meta.push(format!("parent {parent}"));
                    }
                    let meta = meta.join("  ");
                    let (title_w, meta_w) = match width {
                        None => (title_max.max(1), usize::MAX),
                        Some(total) => {
                            let inner = total.saturating_sub(crate::selection::MARKER_GUTTER);
                            let reserve = if meta.is_empty() { 0 } else { gap + 4 };
                            let title_w = title_max.min(inner.saturating_sub(reserve)).max(1);
                            let meta_w = inner.saturating_sub(title_w).saturating_sub(gap);
                            (title_w, meta_w)
                        }
                    };
                    let title = crate::selection::pad_cell(&title_text, title_w);
                    let mut spans = vec![
                        marker,
                        Span::styled(
                            title,
                            Style::default().fg(crate::theme::palette().text_primary),
                        ),
                    ];
                    if !meta.is_empty() && meta_w > 0 {
                        spans.push(Span::styled(" ".repeat(gap), Style::default()));
                        spans.push(Span::styled(
                            if width.is_some() {
                                crate::selection::truncate(&meta, meta_w)
                            } else {
                                meta
                            },
                            crate::theme::muted(),
                        ));
                    }
                    Line::from(spans)
                }
            };
            out.push(if here {
                crate::selection::selected(line, width.unwrap_or(usize::MAX))
            } else {
                line
            });
        }
        out.push(Line::from(Span::styled(
            tr(k::START_FOOTER),
            crate::theme::muted(),
        )));
        if self
            .quit_arm
            .is_some_and(|at| at.elapsed() <= QUIT_CONFIRM_WINDOW)
        {
            out.push(Line::from(Span::styled(
                tr(k::NOTICE_QUIT),
                crate::theme::muted(),
            )));
        }
        out
    }
}

impl ImageLimits {
    /// Convert the decoded `chat_start.imageLimits` view; absent/malformed
    /// fields (and non-positive numbers) keep the defaults (the host gate
    /// stays authoritative at submit time).
    pub(crate) fn from_chat_start(wire: Option<&ChatStartImageLimits>) -> Self {
        let mut limits = Self::default();
        let Some(wire) = wire else {
            return limits;
        };
        if let Some(bytes) = wire.max_image_bytes {
            if bytes > 0 {
                limits.max_bytes = usize::try_from(bytes).unwrap_or(usize::MAX);
            }
        }
        if let Some(count) = wire.max_images_per_message {
            if count > 0 {
                limits.max_count = usize::try_from(count).unwrap_or(usize::MAX);
            }
        }
        limits
    }
}
impl Default for ImageLimits {
    fn default() -> Self {
        Self {
            max_bytes: DEFAULT_IMAGE_MAX_BYTES,
            max_count: DEFAULT_IMAGE_MAX_COUNT,
        }
    }
}
