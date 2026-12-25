use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};

use alacritty_terminal::grid::{Dimensions, Grid, Row, Scroll};
use alacritty_terminal::index::Line;
use alacritty_terminal::term::cell::{Cell, Flags, LineLength};
use alacritty_terminal::term::color::Colors;
use ratatui::layout::Rect;

use super::{UserTerminal, UserTerminalSurface};

pub(crate) struct TerminalRow {
    pub text: String,
    pub runs: Vec<TerminalRun>,
    pub wraps: bool,
}

pub(crate) struct TerminalRun {
    pub cells: Range<u16>,
    pub bytes: Range<usize>,
}

pub(super) fn visible_width(cell: &Cell, remaining: u16) -> Option<u16> {
    if cell
        .flags
        .intersects(Flags::HIDDEN | Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
        || (cell.c.is_control() && cell.c != '\t')
    {
        return None;
    }
    let width = if cell.flags.contains(Flags::WIDE_CHAR) {
        2
    } else {
        1
    };
    (width <= remaining).then_some(width)
}

pub(super) fn symbol(cell: &Cell) -> impl Iterator<Item = char> + '_ {
    let base = if cell.c == '\t' { ' ' } else { cell.c };
    std::iter::once(base).chain(
        cell.zerowidth()
            .into_iter()
            .flatten()
            .copied()
            .filter(|c| !c.is_control()),
    )
}

impl TerminalRow {
    pub(super) fn from_grid(row: &Row<Cell>, width: u16) -> Self {
        let len = row.line_length().0.min(usize::from(width));
        let mut text = String::with_capacity(len);
        let mut runs = Vec::with_capacity(len);
        for (col, cell) in row[..].iter().take(len).enumerate() {
            let start = col as u16;
            let Some(span) = visible_width(cell, width - start) else {
                continue;
            };
            let byte = text.len();
            text.extend(symbol(cell));
            runs.push(TerminalRun {
                cells: start..start + span,
                bytes: byte..text.len(),
            });
        }
        let wraps = row.len() <= usize::from(width)
            && row
                .last()
                .is_some_and(|cell| cell.flags.contains(Flags::WRAPLINE));
        Self { text, runs, wraps }
    }
}

pub(super) fn next_opening() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

pub(super) struct FrozenGrid {
    grid: Grid<Cell>,
    colors: Colors,
}

/// A row key is (opening, version, first_row + screen_y - body.y).
/// Run columns are relative to body.x. Row zero is the oldest retained line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TerminalFrame {
    pub opening: u64,
    pub version: u64,
    pub body: Rect,
    pub first_row: usize,
    pub total_rows: usize,
}

impl UserTerminal {
    pub(super) fn display_grid(&self) -> (&Grid<Cell>, &Colors) {
        match &self.frozen {
            Some(read) => (&read.grid, &read.colors),
            None => (self.term.grid(), self.term.colors()),
        }
    }

    pub(super) fn frame(&self, mut body: Rect) -> Option<TerminalFrame> {
        let (grid, _) = self.display_grid();
        body.width = body.width.min(self.size.cols);
        body.height = body.height.min(self.size.rows);
        (!body.is_empty()).then_some(TerminalFrame {
            opening: self.opening,
            version: self.version,
            body,
            first_row: grid.history_size() - grid.display_offset(),
            total_rows: grid.history_size() + usize::from(body.height),
        })
    }

    pub(super) fn live_changed(&mut self) {
        if self.frozen.is_none() {
            self.version += 1;
            self.painted = None;
        }
    }

    pub(super) fn resume_live(&mut self) {
        self.frozen = None;
        self.live_changed();
    }
}

impl UserTerminalSurface {
    /// Publish this token only after the drawer draw succeeds.
    pub(crate) fn read_frame(&self) -> Option<TerminalFrame> {
        let view = self.view.as_ref()?;
        let frame = view.painted?;
        (view.frame(frame.body)? == frame).then_some(frame)
    }

    pub(crate) fn freeze_read(&mut self, frame: TerminalFrame) -> bool {
        let Some(view) = self.view.as_mut() else {
            return false;
        };
        if view.painted != Some(frame) || view.frame(frame.body) != Some(frame) {
            return false;
        }
        view.frozen.get_or_insert_with(|| {
            Box::new(FrozenGrid {
                grid: view.term.grid().clone(),
                colors: *view.term.colors(),
            })
        });
        true
    }

    pub(crate) fn read_row(&self, frame: TerminalFrame, row: usize) -> Option<TerminalRow> {
        let view = self.view.as_ref()?;
        let current = view.painted?;
        if frame.opening != current.opening
            || frame.version != current.version
            || frame.body != current.body
            || row >= current.total_rows
        {
            return None;
        }
        let (grid, _) = view.display_grid();
        let line = Line(row as i32 - grid.history_size() as i32);
        Some(TerminalRow::from_grid(&grid[line], frame.body.width))
    }

    /// Positive deltas move toward newer rows. Redraw before hit testing again.
    pub(crate) fn pan_read(&mut self, rows: i8) -> bool {
        let Some(read) = self.view.as_mut().and_then(|view| view.frozen.as_mut()) else {
            return false;
        };
        let before = read.grid.display_offset();
        read.grid.scroll_display(Scroll::Delta(-i32::from(rows)));
        before != read.grid.display_offset()
    }

    pub(crate) fn end_read(&mut self) {
        if let Some(view) = &mut self.view
            && view.frozen.is_some()
        {
            view.resume_live();
        }
    }
}
