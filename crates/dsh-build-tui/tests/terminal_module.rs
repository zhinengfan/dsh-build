//! Behavior tests for the first-party terminal module; see
//! `docs/architecture.md#终端与诊断`.
//!
//! Coverage map:
//! - official render/diff lifecycle, no-change frames, wide chars (baseline)
//! - full-height inline resize grow/shrink/round-trip (DELTA-D03)
//! - bottom-pinned inline resize (DELTA-D04)
//! - `set_viewport_height` drift lockstep + grow scroll + bottom-anchored
//!   shrink (DELTA-D05; shrink re-anchor)
//! - large-buffer diff beyond 65535 cells (DELTA-D07)
//! - `insert_before` standard path (+ scrolling-regions branch under the
//!   non-default feature)
//! - synchronized output pairing, byte order and error priority
//! - atomic batch LF append: one write, one flush, error propagation
//! - Drop-phase cursor restore (official baseline behavior)

use std::io::{self, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering as AtomicOrdering};

use dsh_build_tui::terminal::{BatchAppendBackend, Terminal, with_synchronized_output};
use ratatui::backend::{Backend, ClearType, WindowSize};
use ratatui::buffer::{Buffer, Cell, CellDiffOption};
use ratatui::layout::{Position, Rect, Size};
use ratatui::widgets::Paragraph;
use ratatui::{TerminalOptions, Viewport};


/// Screen-emulating recording backend: paints draws into a persistent buffer
/// (like a real screen), records draw payloads, `append_lines` calls, raw
/// write chunks, flushes and cursor positions. The cursor starts at the
/// bottom row (like a shell prompt) so inline boot anchoring matches a real
/// terminal.
#[derive(Debug)]
struct RecBackend {
    buf: Buffer,
    size: Size,
    cursor: Position,
    draws: Vec<Vec<(u16, u16, String)>>,
    appends: Vec<u16>,
    writes: Vec<Vec<u8>>,
    write_flushes: usize,
    backend_flushes: usize,
    cursor_sets: Vec<Position>,
    region_ups: Vec<(u16, u16, u16)>,
    region_downs: Vec<(u16, u16, u16)>,
    show_cursor_calls: usize,
}

impl RecBackend {
    fn new(width: u16, height: u16) -> Self {
        Self {
            buf: Buffer::empty(Rect::new(0, 0, width, height)),
            size: Size::new(width, height),
            cursor: Position::new(0, height.saturating_sub(1)),
            draws: Vec::new(),
            appends: Vec::new(),
            writes: Vec::new(),
            write_flushes: 0,
            backend_flushes: 0,
            cursor_sets: Vec::new(),
            region_ups: Vec::new(),
            region_downs: Vec::new(),
            show_cursor_calls: 0,
        }
    }

    fn set_size(&mut self, width: u16, height: u16) {
        self.size = Size::new(width, height);
        self.buf.resize(Rect::new(0, 0, width, height));
        self.cursor.y = self.cursor.y.min(height.saturating_sub(1));
    }

    fn clear_records(&mut self) {
        self.draws.clear();
        self.appends.clear();
        self.writes.clear();
        self.write_flushes = 0;
        self.backend_flushes = 0;
        self.cursor_sets.clear();
        self.region_ups.clear();
        self.region_downs.clear();
    }

    /// Scrolls the whole screen up by `n` rows (emulating `\n` at the bottom):
    /// content moves up and out, blank rows appear at the bottom.
    fn screen_scroll_up(&mut self, n: u16) {
        let width = self.buf.area.width as usize;
        let cells = (width * n as usize).min(self.buf.content.len());
        self.buf.content.rotate_left(cells);
        for cell in self.buf.content.iter_mut().rev().take(cells) {
            *cell = Cell::default();
        }
    }

    fn screen_text(&self) -> String {
        let mut out = String::new();
        for y in 0..self.buf.area.height {
            for x in 0..self.buf.area.width {
                out.push_str(self.buf[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }
}

impl Backend for RecBackend {
    type Error = std::io::Error;

    fn draw<'a, I>(&mut self, content: I) -> io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        let mut payload = Vec::new();
        for (x, y, cell) in content {
            payload.push((x, y, cell.symbol().to_string()));
            if x < self.buf.area.width && y < self.buf.area.height {
                self.buf[(x, y)] = cell.clone();
            }
        }
        self.draws.push(payload);
        Ok(())
    }

    fn hide_cursor(&mut self) -> io::Result<()> {
        Ok(())
    }

    fn show_cursor(&mut self) -> io::Result<()> {
        self.show_cursor_calls += 1;
        Ok(())
    }

    fn get_cursor_position(&mut self) -> io::Result<Position> {
        Ok(self.cursor)
    }

    fn set_cursor_position<P: Into<Position>>(&mut self, position: P) -> io::Result<()> {
        let position = position.into();
        self.cursor_sets.push(position);
        self.cursor = position;
        Ok(())
    }

    fn clear(&mut self) -> io::Result<()> {
        self.buf.reset();
        Ok(())
    }

    fn clear_region(&mut self, clear_type: ClearType) -> io::Result<()> {
        match clear_type {
            ClearType::All => self.buf.reset(),
            ClearType::AfterCursor => {
                // Real-terminal semantics: erase from the cursor to the end of
                // the screen (the terminal only ever clears from an x=0 row
                // start here, but implement the general shape).
                let width = self.buf.area.width;
                let height = self.buf.area.height;
                for y in self.cursor.y..height {
                    let x_start = if y == self.cursor.y { self.cursor.x } else { 0 };
                    for x in x_start..width {
                        self.buf[(x, y)] = Cell::default();
                    }
                }
            }
            ClearType::BeforeCursor | ClearType::UntilNewLine | ClearType::CurrentLine => {
                // Not used by the terminal module.
            }
        }
        Ok(())
    }

    fn size(&self) -> io::Result<Size> {
        Ok(self.size)
    }

    fn window_size(&mut self) -> io::Result<WindowSize> {
        Ok(WindowSize {
            columns_rows: self.size,
            pixels: Size::new(0, 0),
        })
    }

    fn flush(&mut self) -> io::Result<()> {
        self.backend_flushes += 1;
        Ok(())
    }

    /// Like a real terminal: `\n` × n at (or below) the cursor moves the
    /// cursor down and scrolls the screen once the bottom is reached.
    fn append_lines(&mut self, n: u16) -> io::Result<()> {
        self.appends.push(n);
        let max_y = self.buf.area.height.saturating_sub(1);
        let lines_after = max_y.saturating_sub(self.cursor.y);
        if n > lines_after {
            self.screen_scroll_up(n - lines_after);
        }
        self.cursor.y = self.cursor.y.saturating_add(n).min(max_y);
        Ok(())
    }

    #[cfg(feature = "scrolling-regions")]
    fn scroll_region_up(&mut self, region: std::ops::Range<u16>, n: u16) -> io::Result<()> {
        self.region_ups.push((region.start, region.end, n));
        let width = self.buf.area.width as usize;
        let start =
            (width * region.start.min(self.buf.area.height) as usize).min(self.buf.content.len());
        let end =
            (width * region.end.min(self.buf.area.height) as usize).min(self.buf.content.len());
        let cells = width * n as usize;
        if end > start {
            if cells >= end - start {
                for cell in self.buf.content[start..end].iter_mut() {
                    *cell = Cell::default();
                }
            } else {
                self.buf.content[start..end].rotate_left(cells);
                for cell in self.buf.content[end - cells..end].iter_mut() {
                    *cell = Cell::default();
                }
            }
        }
        Ok(())
    }

    #[cfg(feature = "scrolling-regions")]
    fn scroll_region_down(&mut self, region: std::ops::Range<u16>, n: u16) -> io::Result<()> {
        self.region_downs.push((region.start, region.end, n));
        let width = self.buf.area.width as usize;
        let start =
            (width * region.start.min(self.buf.area.height) as usize).min(self.buf.content.len());
        let end =
            (width * region.end.min(self.buf.area.height) as usize).min(self.buf.content.len());
        let cells = width * n as usize;
        if end > start {
            if cells >= end - start {
                for cell in self.buf.content[start..end].iter_mut() {
                    *cell = Cell::default();
                }
            } else {
                self.buf.content[start..end].rotate_right(cells);
                for cell in self.buf.content[start..start + cells].iter_mut() {
                    *cell = Cell::default();
                }
            }
        }
        Ok(())
    }
}

impl Write for RecBackend {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.writes.push(buf.to_vec());
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.write_flushes += 1;
        Ok(())
    }
}

fn inline_terminal(width: u16, height: u16, viewport_height: u16) -> Terminal<RecBackend> {
    Terminal::with_options(
        RecBackend::new(width, height),
        TerminalOptions {
            viewport: Viewport::Inline(viewport_height),
        },
    )
    .expect("inline terminal")
}

fn draw_text(t: &mut Terminal<RecBackend>, text: &str) {
    t.draw(|frame| {
        frame.render_widget(Paragraph::new(text), frame.area());
    })
    .expect("draw ok");
}

fn payload_symbols(draw: &[(u16, u16, String)]) -> Vec<(u16, u16, String)> {
    draw.iter()
        .filter(|(_, _, s)| !s.is_empty())
        .cloned()
        .collect()
}


#[test]
fn draw_diff_lifecycle_emits_only_changes() {
    let mut t = inline_terminal(80, 24, 3);
    t.backend_mut().clear_records();
    draw_text(&mut t, "hello");
    draw_text(&mut t, "world");
    let draws = &t.backend().draws;
    assert_eq!(draws.len(), 2, "two draws, one flush each");
    let first = payload_symbols(&draws[0]);
    assert_eq!(first.len(), 5, "first frame emits the five hello cells");
    assert_eq!(first[0], (0, 21, "h".to_string()));
    let second = payload_symbols(&draws[1]);
    assert_eq!(
        second.len(),
        4,
        "second frame emits only the changed cells (shared 'l' skipped)"
    );
    assert_eq!(second[0], (0, 21, "w".to_string()));
    assert_eq!(second[3], (4, 21, "d".to_string()));
}

#[test]
fn no_change_frame_emits_nothing() {
    let mut t = inline_terminal(80, 24, 3);
    draw_text(&mut t, "stable");
    t.backend_mut().clear_records();
    draw_text(&mut t, "stable");
    assert!(
        t.backend().draws.last().unwrap().is_empty(),
        "unchanged frame must produce an empty diff payload"
    );
}

#[test]
fn wide_char_diff_skips_continuation_cells() {
    let mut t = inline_terminal(80, 24, 3);
    t.backend_mut().clear_records();
    draw_text(&mut t, "漢字");
    let draws = &t.backend().draws;
    assert_eq!(draws.len(), 1);
    let payload = payload_symbols(&draws[0]);
    assert_eq!(
        payload,
        vec![(0, 21, "漢".to_string()), (2, 21, "字".to_string())],
        "wide-char continuation cells must never be emitted as literal draws"
    );
}

#[test]
fn diff_refreshes_replaced_wide_cell_without_drawing_skipped_cell() {
    let mut t = inline_terminal(80, 24, 3);
    let y = t.viewport_area().y;
    t.draw(|frame| {
        frame.buffer_mut()[(0, y)]
            .set_symbol("漢")
            .set_bg(ratatui::style::Color::Blue);
    })
    .unwrap();
    t.backend_mut().clear_records();

    t.draw(|frame| {
        let buffer = frame.buffer_mut();
        buffer[(0, y)].set_symbol("A");
        buffer[(2, y)]
            .set_symbol("K")
            .set_diff_option(CellDiffOption::Skip);
        frame.set_cursor_position((3, y));
    })
    .unwrap();

    let backend = t.backend();
    assert_eq!(
        payload_symbols(&backend.draws[0]),
        vec![(0, y, "A".to_string()), (1, y, " ".to_string())]
    );
    assert_eq!(backend.cursor, Position::new(3, y));
}

// ───────────────────────── DELTA-D03: full-height resize ─────────────────────────

fn full_height_terminal(width: u16, height: u16) -> Terminal<RecBackend> {
    Terminal::with_options(
        RecBackend::new(width, height),
        TerminalOptions {
            viewport: Viewport::Inline(height),
        },
    )
    .expect("full-height terminal")
}

#[test]
fn full_height_inline_grows_with_terminal() {
    let mut t = full_height_terminal(80, 24);
    assert_eq!(t.viewport_area(), Rect::new(0, 0, 80, 24));
    t.backend_mut().set_size(80, 40);
    t.autoresize().unwrap();
    assert_eq!(
        t.viewport_area(),
        Rect::new(0, 0, 80, 40),
        "full-height viewport must grow with the terminal (dsh-build Fullscreen/tiny-window path)"
    );
}

#[test]
fn full_height_inline_grows_in_width() {
    let mut t = full_height_terminal(80, 24);
    t.backend_mut().set_size(120, 24);
    t.autoresize().unwrap();
    assert_eq!(t.viewport_area(), Rect::new(0, 0, 120, 24));
}

#[test]
fn full_height_inline_shrinks_with_terminal() {
    let mut t = full_height_terminal(80, 40);
    t.backend_mut().set_size(80, 20);
    t.autoresize().unwrap();
    assert_eq!(t.viewport_area(), Rect::new(0, 0, 80, 20));
}

#[test]
fn full_height_inline_tracks_across_shrink_then_grow() {
    let mut t = full_height_terminal(80, 30);
    t.backend_mut().set_size(80, 10);
    t.autoresize().unwrap();
    assert_eq!(t.viewport_area(), Rect::new(0, 0, 80, 10));
    t.backend_mut().set_size(100, 50);
    t.autoresize().unwrap();
    assert_eq!(t.viewport_area(), Rect::new(0, 0, 100, 50));
}

#[test]
fn small_inline_viewport_is_not_forced_full() {
    let mut t = inline_terminal(80, 24, 3);
    t.backend_mut().set_size(120, 40);
    t.autoresize().unwrap();
    assert_eq!(t.viewport_area().height, 3, "height stays clamped");
    assert_eq!(t.viewport_area().width, 120, "width tracks the resize");
}

// ───────────────────────── DELTA-D04: bottom-pinned resize ─────────────────────────

#[test]
fn inline_resize_bottom_pins_across_size_flaps() {
    // a bottom-anchored inline viewport stays bottom-anchored when the
    // terminal size flaps (tmux main/alt-screen pane-size jitter); it must
    // never re-anchor around the hardware cursor and erase committed rows.
    let mut t = inline_terminal(80, 40, 4);
    assert_eq!(t.viewport_area(), Rect::new(0, 36, 80, 4), "boot: bottom");
    t.backend_mut().set_size(79, 39);
    t.autoresize().unwrap();
    assert_eq!(
        t.viewport_area(),
        Rect::new(0, 35, 79, 4),
        "resize keeps the height and pins the viewport to the new screen bottom"
    );
    t.backend_mut().set_size(80, 40);
    t.autoresize().unwrap();
    assert_eq!(
        t.viewport_area(),
        Rect::new(0, 36, 80, 4),
        "flap back: bottom"
    );
}

// ───────────────────────── DELTA-D05: set_viewport_height ─────────────────────────

#[test]
fn set_viewport_height_grows_from_actual_height_after_out_of_band_shrink() {
    // Minimal mode shrinks the viewport out-of-band via `set_viewport_area`;
    // a subsequent `set_viewport_height` must judge grow/shrink against the
    // ACTUAL area height (not the stale stored height) and re-anchor at the
    // bottom.
    let mut t = inline_terminal(80, 24, 10);
    assert_eq!(t.viewport_area(), Rect::new(0, 14, 80, 10));
    t.set_viewport_area(Rect {
        x: 0,
        y: 21,
        width: 80,
        height: 3,
    });
    t.backend_mut().clear_records();
    t.set_viewport_height(10).unwrap();
    assert_eq!(
        t.viewport_area(),
        Rect::new(0, 14, 80, 10),
        "grow must be detected and the viewport re-anchored at the screen bottom"
    );
    #[cfg(not(feature = "scrolling-regions"))]
    assert_eq!(
        t.backend().appends,
        vec![7],
        "grow overflow (21+10-24) must scroll committed rows into scrollback"
    );
    #[cfg(feature = "scrolling-regions")]
    assert_eq!(
        t.backend().appends,
        Vec::<u16>::new(),
        "scrolling-regions variant: grow re-anchors without the unused scroll_up TODO path"
    );
}

#[test]
fn set_viewport_height_grow_overflow_scrolls_committed_rows() {
    let mut t = inline_terminal(80, 24, 3);
    assert_eq!(t.viewport_area(), Rect::new(0, 21, 80, 3));
    t.backend_mut().clear_records();
    t.set_viewport_height(10).unwrap();
    #[cfg(not(feature = "scrolling-regions"))]
    assert_eq!(t.backend().appends, vec![7], "grow overflow scrolls");
    #[cfg(feature = "scrolling-regions")]
    assert_eq!(t.backend().appends, Vec::<u16>::new());
    assert_eq!(
        t.viewport_area(),
        Rect::new(0, 14, 80, 10),
        "viewport stays bottom-anchored after growing"
    );
}

#[test]
fn set_viewport_height_shrink_keeps_bottom_and_locksteps_stored_height() {
    // shrink 必须底边锚定——inline viewport 的合同
    // 是「钉在屏底」（DELTA-D04 同款不变式）。旧 keep-top 收缩让 composer
    // 连同 live 区悬在屏中、下方留死空白，且空闲期无 insert_before 重锚，
    // 永不自愈。
    let mut t = inline_terminal(80, 24, 10);
    assert_eq!(t.viewport_area(), Rect::new(0, 14, 80, 10));
    t.backend_mut().clear_records();
    t.set_viewport_height(4).unwrap();
    assert_eq!(
        t.backend().appends,
        Vec::<u16>::new(),
        "shrink never scrolls"
    );
    assert_eq!(
        t.viewport_area(),
        Rect::new(0, 20, 80, 4),
        "shrink keeps the bottom edge pinned to the screen bottom"
    );
    // Stored height must be in lockstep: a later terminal resize keeps using
    // the actual height (width tracks, height stays).
    t.backend_mut().set_size(100, 24);
    t.autoresize().unwrap();
    assert_eq!(t.viewport_area().width, 100);
}

#[test]
fn set_viewport_height_shrink_preserves_bottom_edge_when_not_yet_pinned() {
    // 启动早期 viewport 尚未触底（贴在 shell prompt 之下，随内容生长）：
    // shrink 不得把它拽到屏底（否则 composer 与上方内容脱节出现空档）——
    // 底边保持原位。已触底（常态）时「底边保持」就是「钉在屏底」。
    let mut t = inline_terminal(80, 24, 10);
    assert_eq!(t.viewport_area(), Rect::new(0, 14, 80, 10));
    // Simulate the pre-pin state: viewport parked mid-screen.
    t.set_viewport_area(Rect {
        x: 0,
        y: 6,
        width: 80,
        height: 10,
    });
    t.set_viewport_height(4).unwrap();
    assert_eq!(
        t.viewport_area(),
        Rect::new(0, 12, 80, 4),
        "shrink keeps the bottom edge (16) instead of drifting or jumping"
    );
}

#[test]
fn set_viewport_height_round_trip_stays_bottom_pinned() {
    // 菜单开（grow）→ 关（shrink）往返后 composer 仍在屏底（Minimal
    // /display、slash 菜单开关的真实序列）。
    let mut t = inline_terminal(80, 24, 5);
    assert_eq!(t.viewport_area(), Rect::new(0, 19, 80, 5));
    t.set_viewport_height(13).unwrap();
    assert_eq!(t.viewport_area(), Rect::new(0, 11, 80, 13), "grow: bottom");
    t.set_viewport_height(5).unwrap();
    assert_eq!(
        t.viewport_area(),
        Rect::new(0, 19, 80, 5),
        "shrink back: bottom edge never drifts"
    );
}

// ───────────────────────── DELTA-D07: large-buffer diff ─────────────────────────

#[test]
fn diff_beyond_65535_cells_keeps_absolute_coordinates() {
    // 420 × 160 = 67 200 cells. The old Ratatui 0.29 diff used a u16 flat
    // index. Keep testing the far cell after switching to Buffer::diff_iter.
    let mut t = full_height_terminal(420, 160);
    t.backend_mut().clear_records();
    t.draw(|frame| {
        frame.render_widget(Paragraph::new("X"), Rect::new(418, 159, 1, 1));
    })
    .unwrap();
    let draws = &t.backend().draws;
    assert_eq!(draws.len(), 1);
    let payload = payload_symbols(&draws[0]);
    assert!(
        payload.contains(&(418, 159, "X".to_string())),
        "the far cell must be drawn at its absolute position, got {payload:?}"
    );
    assert_eq!(payload.len(), 1, "exactly one changed cell");
}


#[test]
fn insert_before_pushes_committed_lines_above_the_bottom_viewport() {
    let mut t = inline_terminal(80, 24, 3);
    assert_eq!(t.viewport_area(), Rect::new(0, 21, 80, 3));
    t.backend_mut().clear_records();
    t.insert_before(2, |buf| {
        buf.set_string(0, 0, "AA", ratatui::style::Style::default());
        buf.set_string(0, 1, "BB", ratatui::style::Style::default());
    })
    .unwrap();
    let screen = t.backend().screen_text();
    let lines: Vec<&str> = screen.lines().collect();
    assert_eq!(
        lines[19].trim_end(),
        "AA",
        "first inserted line above the viewport"
    );
    assert_eq!(
        lines[20].trim_end(),
        "BB",
        "second inserted line above the viewport"
    );
    assert_eq!(
        t.viewport_area(),
        Rect::new(0, 21, 80, 3),
        "viewport stays bottom-anchored"
    );
    #[cfg(not(feature = "scrolling-regions"))]
    assert_eq!(
        t.backend().appends,
        vec![2],
        "standard path scrolls exactly the overflow via one append call"
    );
    #[cfg(feature = "scrolling-regions")]
    assert!(
        !t.backend().region_ups.is_empty(),
        "scrolling-regions path scrolls via scroll_region_up"
    );
}

#[test]
fn insert_before_large_batch_lands_in_order_with_viewport_at_bottom() {
    let mut t = inline_terminal(80, 24, 3);
    t.backend_mut().clear_records();
    t.insert_before(40, |buf| {
        for i in 0..40u16 {
            buf.set_string(
                0,
                i,
                format!("LINE-{i:02}"),
                ratatui::style::Style::default(),
            );
        }
    })
    .unwrap();
    let screen = t.backend().screen_text();
    let lines: Vec<&str> = screen.lines().collect();
    // Both insert_before paths converge on the same screen content: the last
    // 21 inserted lines sit in order directly above the bottom viewport.
    let expected: Vec<String> = (19..40u16).map(|i| format!("LINE-{i:02}")).collect();
    let on_screen: Vec<&str> = lines[..21].to_vec();
    let on_screen_trimmed: Vec<String> =
        on_screen.iter().map(|l| l.trim_end().to_string()).collect();
    assert_eq!(on_screen_trimmed, expected);
    assert_eq!(t.viewport_area().y, 21, "viewport bottom-anchored");
    #[cfg(not(feature = "scrolling-regions"))]
    assert_eq!(
        t.backend().appends,
        vec![21, 19],
        "standard path: two append calls (chunk loop + final fit)"
    );
    #[cfg(feature = "scrolling-regions")]
    assert!(
        !t.backend().region_ups.is_empty(),
        "scrolling-regions path scrolls via scroll_region_up"
    );
}


#[cfg(feature = "scrolling-regions")]
#[test]
fn insert_before_full_height_uses_region_scrolling() {
    let mut t = full_height_terminal(80, 24);
    t.backend_mut().clear_records();
    t.insert_before(5, |buf| {
        for i in 0..5u16 {
            buf.set_string(0, i, format!("R{i}"), ratatui::style::Style::default());
        }
    })
    .unwrap();
    assert_eq!(
        t.backend().region_ups.len(),
        5,
        "full-height viewport borrows the top line once per inserted line"
    );
    for (start, end, n) in &t.backend().region_ups {
        assert_eq!((*start, *end, *n), (0, 1, 1), "top-line scroll region");
    }
}


/// Byte-recording backend for the sync helper: injectable failures at
/// Begin/End queue time (both are writes), closure time and flush time.
#[derive(Debug, Default)]
struct SyncBackend {
    out: Vec<u8>,
    flushed: usize,
    fail_begin_write: bool,
    fail_end_write: bool,
    fail_flush: bool,
}

impl Backend for SyncBackend {
    type Error = std::io::Error;

    #[cfg(feature = "scrolling-regions")]
    fn scroll_region_up(&mut self, _region: std::ops::Range<u16>, _n: u16) -> io::Result<()> {
        Ok(())
    }

    #[cfg(feature = "scrolling-regions")]
    fn scroll_region_down(&mut self, _region: std::ops::Range<u16>, _n: u16) -> io::Result<()> {
        Ok(())
    }
    fn draw<'a, I>(&mut self, _content: I) -> io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        Ok(())
    }
    fn hide_cursor(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn show_cursor(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn get_cursor_position(&mut self) -> io::Result<Position> {
        Ok(Position::ORIGIN)
    }
    fn set_cursor_position<P: Into<Position>>(&mut self, _p: P) -> io::Result<()> {
        Ok(())
    }
    fn clear(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn clear_region(&mut self, _c: ClearType) -> io::Result<()> {
        Ok(())
    }
    fn size(&self) -> io::Result<Size> {
        Ok(Size::new(80, 24))
    }
    fn window_size(&mut self) -> io::Result<WindowSize> {
        Ok(WindowSize {
            columns_rows: Size::new(80, 24),
            pixels: Size::new(0, 0),
        })
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Write for SyncBackend {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let in_end = String::from_utf8_lossy(buf).contains("\x1b[?2026l");
        if (self.fail_begin_write && !in_end) || (self.fail_end_write && in_end) {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "write failed"));
        }
        self.out.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.flushed += 1;
        if self.fail_flush {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "flush failed"));
        }
        Ok(())
    }
}

fn sync_terminal(backend: SyncBackend) -> Terminal<BatchAppendBackend<SyncBackend>> {
    Terminal::with_options(
        BatchAppendBackend::new(backend),
        TerminalOptions {
            viewport: Viewport::Fixed(Rect::new(0, 0, 80, 24)),
        },
    )
    .unwrap()
}

#[test]
fn synchronized_output_pairs_begin_end_and_flushes_once() {
    let mut t = sync_terminal(SyncBackend::default());
    with_synchronized_output(&mut t, |term| {
        Write::write_all(term.backend_mut(), b"CONTENT")?;
        Ok(())
    })
    .unwrap();
    let out = String::from_utf8_lossy(&t.backend().inner().out).to_string();
    let begins = out
        .match_indices("\x1b[?2026h")
        .map(|(i, _)| i)
        .collect::<Vec<_>>();
    let ends = out
        .match_indices("\x1b[?2026l")
        .map(|(i, _)| i)
        .collect::<Vec<_>>();
    let content = out
        .match_indices("CONTENT")
        .map(|(i, _)| i)
        .collect::<Vec<_>>();
    assert_eq!(begins.len(), 1, "exactly one Begin");
    assert_eq!(ends.len(), 1, "exactly one End");
    assert!(
        begins[0] < content[0] && content[0] < ends[0],
        "content must sit between Begin and End"
    );
    assert_eq!(t.backend().inner().flushed, 1, "one final flush");
}

#[test]
fn synchronized_output_orders_kitty_alt_screen_and_cursor_writes() {
    let mut t = sync_terminal(SyncBackend::default());
    with_synchronized_output(&mut t, |term| {
        // The app emits kitty push/pop, alternate-screen enter/leave and
        // cursor commands via the same writer inside the sync window; the
        // helper must only guarantee framing around them.
        Write::write_all(term.backend_mut(), b"<KITTY-PUSH>")?;
        Write::write_all(term.backend_mut(), b"<ALT-ENTER>")?;
        Write::write_all(term.backend_mut(), b"<CURSOR-HIDE>")?;
        Ok(())
    })
    .unwrap();
    let out = String::from_utf8_lossy(&t.backend().inner().out).to_string();
    let begin = out.find("\x1b[?2026h").unwrap();
    let kitty = out.find("<KITTY-PUSH>").unwrap();
    let alt = out.find("<ALT-ENTER>").unwrap();
    let cursor = out.find("<CURSOR-HIDE>").unwrap();
    let end = out.find("\x1b[?2026l").unwrap();
    assert!(begin < kitty && kitty < alt && alt < cursor && cursor < end);
}

#[test]
fn synchronized_output_closure_error_still_emits_end_and_returns_it() {
    let mut t = sync_terminal(SyncBackend::default());
    let result = with_synchronized_output(&mut t, |term| {
        Write::write_all(term.backend_mut(), b"X")?;
        Err::<(), io::Error>(io::Error::new(io::ErrorKind::Other, "closure boom"))
    });
    let backend = t.backend().inner();
    assert_eq!(
        result.unwrap_err().kind(),
        io::ErrorKind::Other,
        "closure error is returned when End+flush succeed"
    );
    let out = String::from_utf8_lossy(&backend.out).to_string();
    let end = out.find("\x1b[?2026l").unwrap();
    let x = out.find('X').unwrap();
    assert!(x < end, "End is still written after a failing closure");
    assert_eq!(backend.flushed, 1, "final flush still runs");
}

#[test]
fn synchronized_output_begin_failure_short_circuits() {
    let mut t = sync_terminal(SyncBackend {
        fail_begin_write: true,
        ..SyncBackend::default()
    });
    let result = with_synchronized_output(&mut t, |term| {
        Write::write_all(term.backend_mut(), b"SHOULD-NOT-RUN")?;
        Ok(())
    });
    assert!(result.is_err(), "Begin failure propagates");
    let out = String::from_utf8_lossy(&t.backend().inner().out).to_string();
    assert!(!out.contains("SHOULD-NOT-RUN"), "closure never runs");
    assert!(!out.contains("\x1b[?2026l"), "no End without Begin");
}

#[test]
fn synchronized_output_end_failure_overrides_closure_error() {
    let mut t = sync_terminal(SyncBackend {
        fail_end_write: true,
        ..SyncBackend::default()
    });
    let result = with_synchronized_output(&mut t, |_term| {
        Err::<(), io::Error>(io::Error::new(io::ErrorKind::Other, "closure boom"))
    });
    assert_eq!(
        result.unwrap_err().kind(),
        io::ErrorKind::BrokenPipe,
        "End-queue failure takes priority over the closure error"
    );
}

#[test]
fn synchronized_output_flush_failure_overrides_closure_error() {
    let mut t = sync_terminal(SyncBackend {
        fail_flush: true,
        ..SyncBackend::default()
    });
    let result = with_synchronized_output(&mut t, |_term| {
        Err::<(), io::Error>(io::Error::new(io::ErrorKind::Other, "closure boom"))
    });
    assert_eq!(
        result.unwrap_err().kind(),
        io::ErrorKind::BrokenPipe,
        "final-flush failure takes priority over the closure error"
    );
}


#[test]
fn batch_append_emits_one_write_and_one_flush() {
    let rec = RecBackend::new(80, 24);
    let mut backend = BatchAppendBackend::new(rec);
    backend.append_lines(5).unwrap();
    let rec = backend.into_inner();
    assert_eq!(
        rec.writes,
        vec![b"\n\n\n\n\n".to_vec()],
        "exactly ONE multi-byte LF write"
    );
    assert_eq!(rec.write_flushes, 1, "exactly ONE flush");
}

#[test]
fn batch_append_zero_is_a_noop() {
    let rec = RecBackend::new(80, 24);
    let mut backend = BatchAppendBackend::new(rec);
    backend.append_lines(0).unwrap();
    let rec = backend.into_inner();
    assert!(rec.writes.is_empty());
    assert_eq!(rec.write_flushes, 0);
}

#[test]
fn batch_append_propagates_write_errors() {
    #[derive(Debug, Default)]
    struct FailingWrite {
        fail_write: bool,
        fail_flush: bool,
        flushed: usize,
        writes: usize,
    }
    impl Backend for FailingWrite {
        type Error = std::io::Error;

        #[cfg(feature = "scrolling-regions")]
        fn scroll_region_up(&mut self, _region: std::ops::Range<u16>, _n: u16) -> io::Result<()> {
            Ok(())
        }

        #[cfg(feature = "scrolling-regions")]
        fn scroll_region_down(&mut self, _region: std::ops::Range<u16>, _n: u16) -> io::Result<()> {
            Ok(())
        }
        fn draw<'a, I>(&mut self, _: I) -> io::Result<()>
        where
            I: Iterator<Item = (u16, u16, &'a Cell)>,
        {
            Ok(())
        }
        fn hide_cursor(&mut self) -> io::Result<()> {
            Ok(())
        }
        fn show_cursor(&mut self) -> io::Result<()> {
            Ok(())
        }
        fn get_cursor_position(&mut self) -> io::Result<Position> {
            Ok(Position::ORIGIN)
        }
        fn set_cursor_position<P: Into<Position>>(&mut self, _: P) -> io::Result<()> {
            Ok(())
        }
        fn clear(&mut self) -> io::Result<()> {
            Ok(())
        }
        fn clear_region(&mut self, _: ClearType) -> io::Result<()> {
            Ok(())
        }
        fn size(&self) -> io::Result<Size> {
            Ok(Size::new(10, 10))
        }
        fn window_size(&mut self) -> io::Result<WindowSize> {
            Ok(WindowSize {
                columns_rows: Size::new(10, 10),
                pixels: Size::new(0, 0),
            })
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    impl Write for FailingWrite {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.writes += 1;
            if self.fail_write {
                Err(io::Error::new(io::ErrorKind::BrokenPipe, "write failed"))
            } else {
                Ok(buf.len())
            }
        }
        fn flush(&mut self) -> io::Result<()> {
            self.flushed += 1;
            if self.fail_flush {
                Err(io::Error::new(io::ErrorKind::BrokenPipe, "flush failed"))
            } else {
                Ok(())
            }
        }
    }

    let mut backend = BatchAppendBackend::new(FailingWrite {
        fail_write: true,
        ..FailingWrite::default()
    });
    let err = backend.append_lines(3).unwrap_err();
    assert_eq!(
        err.kind(),
        io::ErrorKind::BrokenPipe,
        "write error propagates"
    );
    assert_eq!(
        backend.into_inner().flushed,
        0,
        "no flush after write error"
    );
}

#[test]
fn batch_append_propagates_flush_errors() {
    #[derive(Debug, Default)]
    struct FlushFailWrite {
        flushed: usize,
        writes: usize,
    }
    impl Backend for FlushFailWrite {
        type Error = std::io::Error;

        #[cfg(feature = "scrolling-regions")]
        fn scroll_region_up(&mut self, _region: std::ops::Range<u16>, _n: u16) -> io::Result<()> {
            Ok(())
        }

        #[cfg(feature = "scrolling-regions")]
        fn scroll_region_down(&mut self, _region: std::ops::Range<u16>, _n: u16) -> io::Result<()> {
            Ok(())
        }
        fn draw<'a, I>(&mut self, _: I) -> io::Result<()>
        where
            I: Iterator<Item = (u16, u16, &'a Cell)>,
        {
            Ok(())
        }
        fn hide_cursor(&mut self) -> io::Result<()> {
            Ok(())
        }
        fn show_cursor(&mut self) -> io::Result<()> {
            Ok(())
        }
        fn get_cursor_position(&mut self) -> io::Result<Position> {
            Ok(Position::ORIGIN)
        }
        fn set_cursor_position<P: Into<Position>>(&mut self, _: P) -> io::Result<()> {
            Ok(())
        }
        fn clear(&mut self) -> io::Result<()> {
            Ok(())
        }
        fn clear_region(&mut self, _: ClearType) -> io::Result<()> {
            Ok(())
        }
        fn size(&self) -> io::Result<Size> {
            Ok(Size::new(10, 10))
        }
        fn window_size(&mut self) -> io::Result<WindowSize> {
            Ok(WindowSize {
                columns_rows: Size::new(10, 10),
                pixels: Size::new(0, 0),
            })
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    impl Write for FlushFailWrite {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.writes += 1;
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            self.flushed += 1;
            Err(io::Error::new(io::ErrorKind::BrokenPipe, "flush failed"))
        }
    }

    let mut backend = BatchAppendBackend::new(FlushFailWrite::default());
    let err = backend.append_lines(3).unwrap_err();
    assert_eq!(
        err.kind(),
        io::ErrorKind::BrokenPipe,
        "flush error propagates out of append_lines"
    );
    let inner = backend.into_inner();
    assert_eq!(inner.writes, 1, "the batched write happened exactly once");
    assert_eq!(inner.flushed, 1, "the flush happened exactly once");
}

#[test]
fn batch_append_passthrough_real_crossterm_backend() {
    // Real production shape for the scroll path: BatchAppendBackend directly
    // around a real CrosstermBackend (only the stdout handle is a recording
    // stand-in behind an Arc, since CrosstermBackend exposes no inner-writer
    // accessor on the default feature set). Asserts the batch survives the
    // crossterm pass-through as ONE raw write_all plus ONE flush.
    #[derive(Debug, Default)]
    struct ArcRecorder {
        writes: Arc<std::sync::Mutex<Vec<Vec<u8>>>>,
        write_flushes: Arc<AtomicUsize>,
    }
    impl Backend for ArcRecorder {
        type Error = std::io::Error;

        #[cfg(feature = "scrolling-regions")]
        fn scroll_region_up(&mut self, _region: std::ops::Range<u16>, _n: u16) -> io::Result<()> {
            Ok(())
        }

        #[cfg(feature = "scrolling-regions")]
        fn scroll_region_down(&mut self, _region: std::ops::Range<u16>, _n: u16) -> io::Result<()> {
            Ok(())
        }
        fn draw<'a, I>(&mut self, _: I) -> io::Result<()>
        where
            I: Iterator<Item = (u16, u16, &'a Cell)>,
        {
            Ok(())
        }
        fn hide_cursor(&mut self) -> io::Result<()> {
            Ok(())
        }
        fn show_cursor(&mut self) -> io::Result<()> {
            Ok(())
        }
        fn get_cursor_position(&mut self) -> io::Result<Position> {
            Ok(Position::ORIGIN)
        }
        fn set_cursor_position<P: Into<Position>>(&mut self, _: P) -> io::Result<()> {
            Ok(())
        }
        fn clear(&mut self) -> io::Result<()> {
            Ok(())
        }
        fn clear_region(&mut self, _: ClearType) -> io::Result<()> {
            Ok(())
        }
        fn size(&self) -> io::Result<Size> {
            Ok(Size::new(80, 24))
        }
        fn window_size(&mut self) -> io::Result<WindowSize> {
            Ok(WindowSize {
                columns_rows: Size::new(80, 24),
                pixels: Size::new(0, 0),
            })
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    impl Write for ArcRecorder {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.writes.lock().expect("recorder").push(buf.to_vec());
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            self.write_flushes.fetch_add(1, AtomicOrdering::SeqCst);
            Ok(())
        }
    }

    let recorder = ArcRecorder::default();
    let writes = recorder.writes.clone();
    let flushes = recorder.write_flushes.clone();
    let mut backend = BatchAppendBackend::new(ratatui::backend::CrosstermBackend::new(recorder));
    backend.append_lines(3).unwrap();
    assert_eq!(
        *writes.lock().expect("recorder"),
        vec![b"\n\n\n".to_vec()],
        "one multi-byte LF write through the real crossterm backend"
    );
    assert_eq!(
        flushes.load(AtomicOrdering::SeqCst),
        1,
        "one flush through the real backend"
    );
}

#[test]
fn production_boot_anchor_appends_one_batched_lf() {
    // Registered intentional behavioral delta: the
    // production construction shape is
    // `Terminal::with_options(BatchAppendBackend::new(backend), Inline(4))`,
    // so the boot-time inline anchor (`compute_inline_size` appends
    // `height - 1` LFs) now reaches the terminal — the retired AnyBackend
    // left append_lines as a silent no-op. This pins the real topology: boot
    // emits exactly one batched LF write of height-1 bytes with one flush.
    let rec = RecBackend::new(80, 24);
    let t = Terminal::with_options(
        BatchAppendBackend::new(rec),
        TerminalOptions {
            viewport: Viewport::Inline(4),
        },
    )
    .unwrap();
    let rec = t.backend().inner();
    assert_eq!(
        rec.writes,
        vec![b"\n\n\n".to_vec()],
        "boot anchor = one batched 3-LF write (Inline(4), cursor at the bottom row)"
    );
    assert_eq!(rec.write_flushes, 1, "boot anchor flushes exactly once");
    assert_eq!(t.viewport_area().height, 4, "viewport height unaffected");
}


/// Production interleaving model: frames flow through the backend writer
/// while kitty / alternate-screen / cursor bytes flow through the standalone
/// `io::stdout()` handle (`kitty_emit`) — two writer objects over the same
/// file descriptor. This models that with two handles over one shared sink
/// and asserts the synchronized-update framing brackets both streams. Only
/// same-fd write order and the framing are asserted; no OS-level atomicity is
/// claimed.
#[derive(Clone, Default)]
struct SharedSink(Arc<std::sync::Mutex<Vec<u8>>>);

impl SharedSink {
    fn bytes(&self) -> Vec<u8> {
        self.0.lock().expect("sink poisoned").clone()
    }
}

impl Write for SharedSink {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.lock().expect("sink poisoned").extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct SinkBackend {
    sink: SharedSink,
}

impl Backend for SinkBackend {
    type Error = std::io::Error;

    fn draw<'a, I>(&mut self, _: I) -> io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        Ok(())
    }
    fn hide_cursor(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn show_cursor(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn get_cursor_position(&mut self) -> io::Result<Position> {
        Ok(Position::ORIGIN)
    }
    fn set_cursor_position<P: Into<Position>>(&mut self, _: P) -> io::Result<()> {
        Ok(())
    }
    fn clear(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn clear_region(&mut self, _: ClearType) -> io::Result<()> {
        Ok(())
    }
    fn size(&self) -> io::Result<Size> {
        Ok(Size::new(80, 24))
    }
    fn window_size(&mut self) -> io::Result<WindowSize> {
        Ok(WindowSize {
            columns_rows: Size::new(80, 24),
            pixels: Size::new(0, 0),
        })
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }

    #[cfg(feature = "scrolling-regions")]
    fn scroll_region_up(&mut self, _region: std::ops::Range<u16>, _n: u16) -> io::Result<()> {
        Ok(())
    }

    #[cfg(feature = "scrolling-regions")]
    fn scroll_region_down(&mut self, _region: std::ops::Range<u16>, _n: u16) -> io::Result<()> {
        Ok(())
    }
}

impl Write for SinkBackend {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.sink.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.sink.flush()
    }
}

#[derive(Clone, Default)]
struct KittyHandle {
    sink: SharedSink,
}

impl Write for KittyHandle {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.sink.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.sink.flush()
    }
}

#[test]
fn synchronized_output_frames_both_writer_handles_over_one_fd() {
    let sink = SharedSink::default();
    let mut kitty = KittyHandle { sink: sink.clone() };
    let mut t = Terminal::with_options(
        BatchAppendBackend::new(SinkBackend { sink: sink.clone() }),
        TerminalOptions {
            viewport: Viewport::Fixed(Rect::new(0, 0, 80, 24)),
        },
    )
    .unwrap();
    with_synchronized_output(&mut t, |term| {
        // Production order inside the sync window: kitty push (separate
        // stdout handle), frame bytes (backend writer), alt-screen leave
        // (separate handle again — render_frame's alt-exit branch).
        kitty.write_all(b"<KITTY-PUSH>")?;
        Write::write_all(term.backend_mut(), b"<FRAME-BYTES>")?;
        kitty.write_all(b"<ALT-LEAVE>")?;
        Ok(())
    })
    .unwrap();
    let out = String::from_utf8_lossy(&sink.bytes()).to_string();
    let begin = out.find("\x1b[?2026h").expect("Begin present");
    let push = out.find("<KITTY-PUSH>").expect("kitty bytes present");
    let frame = out.find("<FRAME-BYTES>").expect("frame bytes present");
    let leave = out.find("<ALT-LEAVE>").expect("alt bytes present");
    let end = out.find("\x1b[?2026l").expect("End present");
    assert!(begin < push && push < frame && frame < leave && leave < end);
}


#[test]
fn drop_restores_hidden_cursor_and_swallows_backend_errors() {
    let show_calls = Arc::new(AtomicUsize::new(0));
    let fail_show = Arc::new(AtomicBool::new(false));

    struct DropBackend {
        show_calls: Arc<AtomicUsize>,
        fail_show: Arc<AtomicBool>,
        hidden: bool,
    }
    impl Backend for DropBackend {
        type Error = std::io::Error;

        #[cfg(feature = "scrolling-regions")]
        fn scroll_region_up(&mut self, _region: std::ops::Range<u16>, _n: u16) -> io::Result<()> {
            Ok(())
        }

        #[cfg(feature = "scrolling-regions")]
        fn scroll_region_down(&mut self, _region: std::ops::Range<u16>, _n: u16) -> io::Result<()> {
            Ok(())
        }
        fn draw<'a, I>(&mut self, _: I) -> io::Result<()>
        where
            I: Iterator<Item = (u16, u16, &'a Cell)>,
        {
            Ok(())
        }
        fn hide_cursor(&mut self) -> io::Result<()> {
            self.hidden = true;
            Ok(())
        }
        fn show_cursor(&mut self) -> io::Result<()> {
            self.show_calls.fetch_add(1, AtomicOrdering::SeqCst);
            if self.fail_show.load(AtomicOrdering::SeqCst) {
                return Err(io::Error::new(io::ErrorKind::Other, "show failed"));
            }
            Ok(())
        }
        fn get_cursor_position(&mut self) -> io::Result<Position> {
            Ok(Position::ORIGIN)
        }
        fn set_cursor_position<P: Into<Position>>(&mut self, _: P) -> io::Result<()> {
            Ok(())
        }
        fn clear(&mut self) -> io::Result<()> {
            Ok(())
        }
        fn clear_region(&mut self, _: ClearType) -> io::Result<()> {
            Ok(())
        }
        fn size(&self) -> io::Result<Size> {
            Ok(Size::new(10, 10))
        }
        fn window_size(&mut self) -> io::Result<WindowSize> {
            Ok(WindowSize {
                columns_rows: Size::new(10, 10),
                pixels: Size::new(0, 0),
            })
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let mut t = Terminal::with_options(
        DropBackend {
            show_calls: show_calls.clone(),
            fail_show: fail_show.clone(),
            hidden: false,
        },
        TerminalOptions {
            viewport: Viewport::Fixed(Rect::new(0, 0, 10, 10)),
        },
    )
    .unwrap();
    t.hide_cursor().unwrap();
    fail_show.store(true, AtomicOrdering::SeqCst);
    drop(t);
    assert_eq!(
        show_calls.load(AtomicOrdering::SeqCst),
        1,
        "Drop shows a hidden cursor exactly once (official baseline behavior)"
    );
}
