use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::color::Colors;
use alacritty_terminal::vte::ansi::CursorShape;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};

use crate::i18n::{k, tr};
use crate::render::split_drawer::{SplitDrawerGeometry, render_split_drawer_chrome};
use crate::terminal::Frame;
use crate::theme::user_terminal_color;

use super::reading::{symbol, visible_width};
use super::{MAX_COLS, MAX_ROWS, State, UserTerminal};

impl UserTerminal {
    pub(super) fn render_in_drawer(&self, frame: &mut Frame<'_>, geom: &SplitDrawerGeometry) {
        if geom.outer.is_empty() {
            return;
        }
        let p = crate::theme::palette();
        let status = match self.state {
            State::Running if self.writable => Some((
                tr(k::USER_TERMINAL_RUNNING).to_owned(),
                Style::default().fg(p.accent_success),
            )),
            State::Running => Some((
                tr(k::USER_TERMINAL_READ_ONLY).to_owned(),
                Style::default().fg(p.warning),
            )),
            State::Exited => Some((
                match self.exit_code {
                    Some(code) => format!("{} ({code})", tr(k::USER_TERMINAL_EXITED)),
                    None => tr(k::USER_TERMINAL_EXITED).to_owned(),
                },
                Style::default().fg(p.accent_error),
            )),
        };
        let content = self.term.renderable_content();
        let cursor = content.cursor;
        let (grid, colors) = self.display_grid();
        let display_offset = grid.display_offset();

        let mut hint = String::from(tr(k::USER_TERMINAL_BACK));
        if let Some(message) = &self.message {
            hint.push_str(&format!(" · {message}"));
        }
        if display_offset > 0 {
            hint.push_str(&crate::i18n::tw!(
                k::USER_TERMINAL_SCROLL,
                "n" => display_offset.to_string()
            ));
        } else if self.can_write() {
            hint.push_str(tr(k::USER_TERMINAL_HELP));
        }

        render_split_drawer_chrome(
            frame,
            geom,
            tr(k::USER_TERMINAL_TITLE),
            status.as_ref().map(|(text, style)| (text.as_str(), *style)),
            Some(&hint),
            tr(k::USER_TERMINAL_CLOSE_BTN),
            true,
        );

        let body = clamp_body(geom.inner);
        if body.is_empty() {
            return;
        }
        let buffer = frame.buffer_mut();
        for indexed in grid.display_iter() {
            let row = indexed.point.line.0 + display_offset as i32;
            let col = indexed.point.column.0;
            let cell = indexed.cell;
            if row < 0
                || row >= i32::from(body.height)
                || col >= usize::from(body.width)
                || cell.flags.contains(Flags::WIDE_CHAR_SPACER)
            {
                continue;
            }
            let target = &mut buffer[(body.x + col as u16, body.y + row as u16)];
            target.set_style(cell_style(cell, colors));
            if visible_width(cell, body.width - col as u16).is_some() {
                if cell.zerowidth().is_some() {
                    target.set_symbol(&symbol(cell).collect::<String>());
                } else if !cell.c.is_control() {
                    target.set_char(cell.c);
                }
            }
        }

        if self.frozen.is_none()
            && self.can_write()
            && display_offset == 0
            && cursor.shape != CursorShape::Hidden
            && let Ok(row) = u16::try_from(cursor.point.line.0)
            && row < body.height
            && cursor.point.column.0 < usize::from(body.width)
        {
            frame.set_cursor_position(Position::new(
                body.x + cursor.point.column.0 as u16,
                body.y + row,
            ));
        }
    }
}

pub(super) fn clamp_body(inner: Rect) -> Rect {
    Rect::new(
        inner.x,
        inner.y,
        inner.width.min(MAX_COLS),
        inner.height.min(MAX_ROWS),
    )
}

fn cell_style(cell: &Cell, colors: &Colors) -> Style {
    let mut modifiers = Modifier::empty();
    modifiers.set(Modifier::BOLD, cell.flags.contains(Flags::BOLD));
    modifiers.set(Modifier::DIM, cell.flags.contains(Flags::DIM));
    modifiers.set(Modifier::ITALIC, cell.flags.contains(Flags::ITALIC));
    modifiers.set(
        Modifier::UNDERLINED,
        cell.flags.intersects(Flags::ALL_UNDERLINES),
    );
    modifiers.set(Modifier::REVERSED, cell.flags.contains(Flags::INVERSE));
    modifiers.set(Modifier::CROSSED_OUT, cell.flags.contains(Flags::STRIKEOUT));
    Style::default()
        .fg(user_terminal_color(cell.fg, colors))
        .bg(user_terminal_color(cell.bg, colors))
        .add_modifier(modifiers)
}
