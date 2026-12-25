//! `/jump` is a bare Fullscreen turn picker.
//!
//! Rows fold from the presentation model's turn anchors (same source as the
//! rail); moving the cursor previews by scrolling, Enter commits locally and
//! Esc restores the reader state captured on open. No input buffer, no numeric
//! target, no TuiAction, no Session Log mutation.

use crossterm::event::KeyEvent;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use crate::fullscreen::TurnOutcome;
use crate::i18n::{k, tr, tw};
use crate::list_input::step_selection;
use crate::tui::sheet_controller::{ListSheetAction, ListSheetController};

/// One turn row folded from the existing turn anchors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JumpRow {
    pub turn: u64,
    pub label: String,
    pub outcome: TurnOutcome,
}

/// What one key press asked the owner to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JumpKey {
    /// Cursor moved: scroll the transcript to this turn (preview only).
    Preview(u64),
    /// Enter: commit this turn and close.
    Confirm(u64),
    /// Esc: restore the pre-open viewport and close.
    Cancel,
    /// Consumed but no viewport action.
    Consumed,
}

/// `/jump` picker state. The cursor is the only mutable state; rows are the
/// current projection's read-only fold.
#[derive(Debug, Clone, Default)]
pub struct JumpPicker {
    pub cursor: usize,
    pub rows: Vec<JumpRow>,
}

impl JumpPicker {
    /// Open on the turn currently at the viewport top (Grok behavior), else on
    /// the last turn. No target pre-fill.
    pub fn open(rows: Vec<JumpRow>, current_turn: Option<u64>) -> Self {
        let cursor = current_turn
            .and_then(|turn| rows.iter().position(|row| row.turn == turn))
            .unwrap_or_else(|| rows.len().saturating_sub(1));
        Self { cursor, rows }
    }

    fn move_cursor(&mut self, delta: isize) -> JumpKey {
        if self.rows.is_empty() {
            return JumpKey::Consumed;
        }
        self.cursor = step_selection(self.cursor, delta, self.rows.len(), |_| true);
        JumpKey::Preview(self.rows[self.cursor].turn)
    }

    /// Handle one key. Non-picker keys are consumed so the modal owns input.
    pub fn handle_key(&mut self, key: &KeyEvent) -> JumpKey {
        match ListSheetController::handle_key(key, true) {
            ListSheetAction::Move(direction) if key.modifiers.is_empty() => {
                self.move_cursor(direction)
            }
            ListSheetAction::Confirm if !self.rows.is_empty() => {
                JumpKey::Confirm(self.rows[self.cursor].turn)
            }
            ListSheetAction::Back => JumpKey::Cancel,
            _ => JumpKey::Consumed,
        }
    }

    /// Render the picker content: title + turn rows + footer. The turn ordinal
    /// is a picker affordance, not a transcript decoration.
    pub fn render_lines(&self) -> Vec<Line<'static>> {
        self.render_lines_width(usize::MAX)
    }

    /// Width-aware rows: the ordinal and label are blank-separated, and the
    /// focused row fills the full picker width.
    pub fn render_lines_width(&self, width: usize) -> Vec<Line<'static>> {
        let mut out: Vec<Line<'static>> = Vec::new();
        out.push(section(tr(k::JUMP_TITLE)));
        if self.rows.is_empty() {
            out.push(Line::from(Span::styled(
                tr(k::JUMP_EMPTY),
                crate::theme::muted(),
            )));
        }
        for (idx, row) in self.rows.iter().enumerate() {
            let here = self.cursor == idx;
            let text = tw!(
                k::JUMP_ROW,
                "marker" => crate::selection::marker(
                    here,
                    crate::theme::glyph(|g| &g.selection_bar),
                ),
                "turn" => format!("{:<3}", row.turn),
                "label" => row.label
            );
            let color = match row.outcome {
                TurnOutcome::Success => crate::theme::palette().accent_success,
                TurnOutcome::Failed => crate::theme::palette().accent_error,
                TurnOutcome::Cancelled => crate::theme::palette().warning,
                TurnOutcome::Neutral => crate::theme::palette().text_primary,
            };
            let mut style = Style::default().fg(if here {
                crate::theme::palette().accent_info
            } else {
                color
            });
            if here {
                style = style.add_modifier(Modifier::BOLD);
            }
            let line = Line::from(Span::styled(text, style));
            out.push(if here {
                crate::selection::selected(line, width)
            } else {
                line
            });
        }
        out.push(footer(tr(k::JUMP_FOOTER)));
        out
    }
}

fn section(text: &str) -> Line<'static> {
    Line::from(Span::styled(
        text.to_string(),
        Style::default()
            .fg(crate::theme::palette().gray)
            .add_modifier(Modifier::BOLD),
    ))
}

fn footer(text: &str) -> Line<'static> {
    Line::from(Span::styled(text.to_string(), crate::theme::muted()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_selected_turn_keeps_the_focus_fill_across_wraps() {
        let picker = JumpPicker::open(
            vec![JumpRow {
                turn: 1,
                label: "这是一个非常长的回合标题，用来验证换行后的每一段仍然带有整块焦点背景而不是只剩首行"
                    .into(),
                outcome: TurnOutcome::Success,
            }],
            Some(1),
        );
        let fitted = crate::render::frame::fit_picker_lines(picker.render_lines_width(24), 24);
        let selected: Vec<&Line<'static>> = fitted
            .iter()
            .filter(|line| line.style.bg == Some(crate::theme::selection_row_bg()))
            .collect();
        assert!(
            selected.len() > 1,
            "the long label really wraps: {fitted:?}"
        );
        for row in selected {
            assert_eq!(row.width(), 24, "wrapped selection row fills the width");
        }
    }
}
