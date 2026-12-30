//! main-surface composer/status slice:
//! - adaptive composer breathing rows, tightening to borders + edit row when short;
//! - running activity/phase timing on the composer top border (no extra row),
//!   with the whale-tail char/graphics anchor beside it;
//! - extra statusline stays off by default; model/effort/permission live on the
//!   border and are controlled by the same `/statusline` items;
//! - a panel that owns the keyboard does not leave stale shortcut hints on the
//!   bar behind it.
//!
//! The graphics tests model terminal cells and kitty markers. A graphics
//! terminal is needed to check how the PNG composites over those cells.

use dsh_build_tui::dto::PresentationEvent;
use dsh_build_tui::fullscreen::{FullscreenFocus, ScreenMode};
use dsh_build_tui::theme::{ColorSupport, color_support};
use dsh_build_tui::tui::{TimelineModel, render_frame};
use std::io::{self, Write};

use ratatui::backend::{Backend, ClearType, TestBackend, WindowSize};
use ratatui::buffer::{Buffer, Cell};
use ratatui::layout::{Position, Rect, Size};
use ratatui::style::Color;
use ratatui::{TerminalOptions, Viewport};
use serde_json::json;
use unicode_width::UnicodeWidthStr;
use xai_ratatui_textarea::{TextArea, TextAreaState};

/// TestBackend + the `Write` surface `render_frame` requires (the real backend
/// is a writer; the frame itself is inspected through the buffer).
struct WTest {
    inner: TestBackend,
    fail_image_writes: bool,
    image_writes: usize,
}

impl WTest {
    fn new(inner: TestBackend) -> Self {
        Self {
            inner,
            fail_image_writes: false,
            image_writes: 0,
        }
    }

    fn failing_images(inner: TestBackend) -> Self {
        Self {
            inner,
            fail_image_writes: true,
            image_writes: 0,
        }
    }
}

impl Write for WTest {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.starts_with(b"\x1b_G") {
            self.image_writes += 1;
            if self.fail_image_writes {
                return Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "image write failed",
                ));
            }
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Backend for WTest {
    type Error = std::io::Error;

    fn draw<'a, I>(&mut self, content: I) -> io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        self.inner.draw(content).map_err(|never| match never {})
    }

    fn hide_cursor(&mut self) -> io::Result<()> {
        self.inner.hide_cursor().map_err(|never| match never {})
    }

    fn show_cursor(&mut self) -> io::Result<()> {
        self.inner.show_cursor().map_err(|never| match never {})
    }

    fn get_cursor_position(&mut self) -> io::Result<Position> {
        self.inner
            .get_cursor_position()
            .map_err(|never| match never {})
    }

    fn set_cursor_position<P: Into<Position>>(&mut self, position: P) -> io::Result<()> {
        self.inner
            .set_cursor_position(position)
            .map_err(|never| match never {})
    }

    fn clear(&mut self) -> io::Result<()> {
        self.inner.clear().map_err(|never| match never {})
    }

    fn clear_region(&mut self, clear_type: ClearType) -> io::Result<()> {
        self.inner
            .clear_region(clear_type)
            .map_err(|never| match never {})
    }

    fn size(&self) -> io::Result<Size> {
        self.inner.size().map_err(|never| match never {})
    }

    fn window_size(&mut self) -> io::Result<WindowSize> {
        self.inner.window_size().map_err(|never| match never {})
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush().map_err(|never| match never {})
    }

    #[cfg(feature = "scrolling-regions")]
    fn scroll_region_up(&mut self, region: std::ops::Range<u16>, n: u16) -> std::io::Result<()> {
        self.inner
            .scroll_region_up(region, n)
            .map_err(|never| match never {})
    }

    #[cfg(feature = "scrolling-regions")]
    fn scroll_region_down(&mut self, region: std::ops::Range<u16>, n: u16) -> std::io::Result<()> {
        self.inner
            .scroll_region_down(region, n)
            .map_err(|never| match never {})
    }
}

/// Test backend modelling the cell-marker contract of Orca's xterm image
/// addon (the host terminal of the reported artifact): a kitty placement is
/// recorded as an image marker on every covered cell. Deleting the image data
/// removes it from storage but *does not* rewrite the cells; a marker whose
/// image is gone is exactly what the addon paints as its checkerboard
/// placeholder. A normal text write to the cell removes the marker, which is
/// the invariant the product must uphold when it stops rendering the whale.
///
/// The model also keeps the two screens apart (primary vs alternate): the
/// terminal's alternate screen starts blank, and leaving it discards its
/// cells and its images (`wipeAlternate`). Without that split, a clear issued
/// after `EnterAlternateScreen` would falsely appear to clean the primary
/// screen and a regression test could pass for the wrong reason.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Screen {
    Primary,
    Alt,
}

struct MarkerBackend {
    inner: TestBackend,
    /// Reported terminal size; mutable so a test can drive a real resize.
    size: (u16, u16),
    /// 0-based cursor position.
    cursor: (u16, u16),
    screen: Screen,
    /// Image ids whose data is present, and the screen that owns them.
    images: std::collections::HashMap<u32, Screen>,
    /// Image markers attached to buffer cells, per screen.
    markers: std::collections::HashMap<(Screen, u16, u16), u32>,
    esc: Vec<u8>,
    /// Cells written inside the footprint of a wide glyph emitted just before
    /// them in the same draw run. The terminal diff never does that; a repaint
    /// that does advances the cursor past the glyph and overwrites the next
    /// character.
    continuation_writes: usize,
    /// Clear requests received, to prove scrollback is never cleared.
    clear_types: Vec<ClearType>,
    /// Every cell written, per screen (the repair path must be the only writer
    /// of stale rows outside the current viewport).
    written_cells: std::collections::HashSet<(Screen, u16, u16)>,
    /// Completed APC sequences received (kitty transmissions / placement /
    /// deletes), total and per screen. The primary screen must never receive
    /// any of them, not even cleanup deletes.
    image_commands: usize,
    primary_image_commands: usize,
    alt_image_commands: usize,
    /// Fail the next flush that follows a placement, modelling a partial
    /// graphics write (placement delivered, flush fails).
    fail_flush_after_placement: bool,
    placement_since_flush: bool,
}

impl MarkerBackend {
    fn new(inner: TestBackend) -> Self {
        let size = inner.size().expect("test backend size");
        Self {
            inner,
            size: (size.width, size.height),
            cursor: (0, 0),
            screen: Screen::Primary,
            images: std::collections::HashMap::new(),
            markers: std::collections::HashMap::new(),
            esc: Vec::new(),
            continuation_writes: 0,
            clear_types: Vec::new(),
            written_cells: std::collections::HashSet::new(),
            image_commands: 0,
            primary_image_commands: 0,
            alt_image_commands: 0,
            fail_flush_after_placement: false,
            placement_since_flush: false,
        }
    }

    fn with_reported_size(mut self, width: u16, height: u16) -> Self {
        self.size = (width, height);
        self
    }

    fn failing_partial_graphics(mut self) -> Self {
        self.fail_flush_after_placement = true;
        self
    }

    /// The terminal state that makes the addon draw a placeholder: a marker
    /// cell whose image data no longer exists.
    fn has_orphan_markers(&self) -> bool {
        self.markers
            .values()
            .any(|id| !self.images.contains_key(id))
    }

    fn primary_marker_count(&self) -> usize {
        self.markers
            .keys()
            .filter(|(screen, _, _)| *screen == Screen::Primary)
            .count()
    }

    fn enter_alternate_screen(&mut self) {
        if self.screen != Screen::Alt {
            self.screen = Screen::Alt;
            // The alternate screen starts blank.
            self.markers.retain(|key, _| key.0 != Screen::Alt);
        }
    }

    fn leave_alternate_screen(&mut self) {
        if self.screen == Screen::Alt {
            self.screen = Screen::Primary;
            // xterm clears the alternate buffer on exit; the addon also wipes
            // alternate-owned images (`wipeAlternate`).
            self.markers.retain(|key, _| key.0 != Screen::Alt);
            self.images.retain(|_, screen| *screen != Screen::Alt);
        }
    }

    fn parse_apc(&mut self, control: &str) {
        self.image_commands += 1;
        match self.screen {
            Screen::Primary => self.primary_image_commands += 1,
            Screen::Alt => self.alt_image_commands += 1,
        }
        let mut fields = std::collections::HashMap::new();
        for pair in control.trim_start_matches('G').split(',') {
            let mut kv = pair.split('=');
            if let (Some(key), Some(value)) = (kv.next(), kv.next()) {
                fields.insert(key, value);
            }
        }
        let id = fields.get("i").and_then(|v| v.parse::<u32>().ok());
        match fields.get("a").copied() {
            Some("t") => {
                if let Some(id) = id {
                    self.images.insert(id, self.screen);
                }
            }
            Some("p") => {
                let Some(id) = id else { return };
                let cols = fields
                    .get("c")
                    .and_then(|v| v.parse::<u16>().ok())
                    .unwrap_or(1);
                let rows = fields
                    .get("r")
                    .and_then(|v| v.parse::<u16>().ok())
                    .unwrap_or(1);
                for dy in 0..rows {
                    for dx in 0..cols {
                        self.markers.insert(
                            (
                                self.screen,
                                self.cursor.0.saturating_add(dx),
                                self.cursor.1.saturating_add(dy),
                            ),
                            id,
                        );
                    }
                }
                self.placement_since_flush = true;
            }
            Some("d") => match fields.get("d").copied() {
                // Orca deletes the stored image for both forms; placements
                // themselves were markers, so the markers stay behind.
                Some("I") => {
                    if let Some(id) = id {
                        self.images.remove(&id);
                    }
                }
                Some("i") if fields.get("p").is_none() => {
                    if let Some(id) = id {
                        self.images.remove(&id);
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }

    fn handle_csi(&mut self, body: &str, final_byte: char) {
        if !body.starts_with('?') || !matches!(final_byte, 'h' | 'l') {
            return;
        }
        for param in body.trim_start_matches('?').split(';') {
            match (param, final_byte) {
                ("1049" | "1047" | "47", 'h') => self.enter_alternate_screen(),
                ("1049" | "1047" | "47", 'l') => self.leave_alternate_screen(),
                _ => {}
            }
        }
    }

    fn feed(&mut self, byte: u8) {
        self.esc.push(byte);
        if self.esc.starts_with(b"\x1b[") {
            if self.esc.len() >= 3 && self.esc.last().is_some_and(|b| (0x40..=0x7e).contains(b)) {
                let sequence = std::mem::take(&mut self.esc);
                let text = String::from_utf8_lossy(&sequence);
                let body = text
                    .trim_start_matches("\x1b[")
                    .trim_end_matches(|c: char| c.is_ascii_alphabetic())
                    .to_string();
                let final_byte = text.chars().last().unwrap_or(' ');
                if final_byte == 'H'
                    && let Some((row, col)) = body.split_once(';')
                    && let (Ok(row), Ok(col)) = (row.parse::<u16>(), col.parse::<u16>())
                {
                    self.cursor = (col.saturating_sub(1), row.saturating_sub(1));
                }
                self.handle_csi(&body, final_byte);
                return;
            }
        } else if self.esc.starts_with(b"\x1b_") {
            if self.esc.ends_with(b"\x1b\\") {
                let sequence = std::mem::take(&mut self.esc);
                let text = String::from_utf8_lossy(&sequence);
                let control = text
                    .trim_start_matches("\x1b_")
                    .trim_end_matches("\x1b\\")
                    .split(';')
                    .next()
                    .unwrap_or("");
                self.parse_apc(control);
            }
            return;
        } else if !b"\x1b".starts_with(&self.esc[..1.min(self.esc.len())]) {
            self.esc.clear();
        }
    }
}

impl Write for MarkerBackend {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        for byte in buf {
            self.feed(*byte);
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.fail_flush_after_placement && self.placement_since_flush {
            // The placement reached the terminal, but the flush that would
            // make it visible reports an error.
            self.fail_flush_after_placement = false;
            self.placement_since_flush = false;
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "graphics flush failed",
            ));
        }
        self.placement_since_flush = false;
        Ok(())
    }
}

impl Backend for MarkerBackend {
    type Error = std::io::Error;

    fn draw<'a, I>(&mut self, content: I) -> io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        let cells: Vec<(u16, u16, Cell)> = content.map(|(x, y, c)| (x, y, c.clone())).collect();
        // Where the previous written glyph ended, so a write that lands inside
        // its footprint (the corruption this test guards against) is counted.
        let mut covered: Option<(u16, u16)> = None;
        for (x, y, cell) in &cells {
            if let Some((row, until)) = covered
                && row == *y
                && *x < until
            {
                self.continuation_writes += 1;
            }
            let width = UnicodeWidthStr::width(cell.symbol()).max(1) as u16;
            self.written_cells.insert((self.screen, *x, *y));
            self.markers.remove(&(self.screen, *x, *y));
            // A wide glyph replaces its continuation cells with fresh spacers.
            for offset in 1..width {
                self.markers
                    .remove(&(self.screen, x.saturating_add(offset), *y));
            }
            covered = Some((*y, x.saturating_add(width)));
            self.cursor = (x.saturating_add(width), *y);
        }
        self.inner
            .draw(cells.iter().map(|(x, y, c)| (*x, *y, c)))
            .map_err(|never| match never {})
    }

    fn hide_cursor(&mut self) -> io::Result<()> {
        self.inner.hide_cursor().map_err(|never| match never {})
    }

    fn show_cursor(&mut self) -> io::Result<()> {
        self.inner.show_cursor().map_err(|never| match never {})
    }

    fn get_cursor_position(&mut self) -> io::Result<Position> {
        Ok(Position {
            x: self.cursor.0,
            y: self.cursor.1,
        })
    }

    fn set_cursor_position<P: Into<Position>>(&mut self, position: P) -> io::Result<()> {
        let position = position.into();
        self.cursor = (position.x, position.y);
        self.inner
            .set_cursor_position(position)
            .map_err(|never| match never {})
    }

    fn clear(&mut self) -> io::Result<()> {
        self.clear_types.push(ClearType::All);
        self.markers.retain(|key, _| key.0 != self.screen);
        self.inner.clear().map_err(|never| match never {})
    }

    fn clear_region(&mut self, clear_type: ClearType) -> io::Result<()> {
        self.clear_types.push(clear_type);
        // xterm's erase resets every erased cell (and with it the image
        // marker), so the terminal-side placeholder source disappears too.
        let (cx, cy) = self.cursor;
        let screen = self.screen;
        self.markers.retain(|(cell_screen, x, y), _| {
            if *cell_screen != screen {
                return true;
            }
            match clear_type {
                ClearType::All => false,
                ClearType::AfterCursor => *y < cy || (*y == cy && *x < cx),
                ClearType::BeforeCursor => *y < cy || (*y == cy && *x <= cx),
                ClearType::CurrentLine => *y != cy,
                ClearType::UntilNewLine => *y != cy || *x < cx,
            }
        });
        self.inner
            .clear_region(clear_type)
            .map_err(|never| match never {})
    }

    fn size(&self) -> io::Result<Size> {
        Ok(Size {
            width: self.size.0,
            height: self.size.1,
        })
    }

    fn window_size(&mut self) -> io::Result<WindowSize> {
        Ok(WindowSize {
            columns_rows: Size {
                width: self.size.0,
                height: self.size.1,
            },
            pixels: Size {
                width: 0,
                height: 0,
            },
        })
    }

    fn flush(&mut self) -> io::Result<()> {
        <Self as Write>::flush(self)
    }

    #[cfg(feature = "scrolling-regions")]
    fn scroll_region_up(&mut self, region: std::ops::Range<u16>, n: u16) -> std::io::Result<()> {
        self.inner
            .scroll_region_up(region, n)
            .map_err(|never| match never {})
    }

    #[cfg(feature = "scrolling-regions")]
    fn scroll_region_down(&mut self, region: std::ops::Range<u16>, n: u16) -> std::io::Result<()> {
        self.inner
            .scroll_region_down(region, n)
            .map_err(|never| match never {})
    }
}

#[test]
fn hiding_the_graphics_whale_repaints_the_cells_that_carried_its_image_marker() {
    let mut model = running_model();
    model.set_whale_mode_for_test("graphics");
    let mut textarea = TextArea::new();
    textarea.set_text("hello");
    let mut state = TextAreaState::default();
    let mut terminal =
        dsh_build_tui::terminal::Terminal::new(MarkerBackend::new(TestBackend::new(80, 24)))
            .expect("marker test terminal");

    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, false)
        .expect("running frame");
    assert!(
        !terminal.backend().images.is_empty(),
        "the graphics channel transmitted the whale frames"
    );
    assert!(
        !terminal.backend().markers.is_empty(),
        "the placement attached image markers to the composer border cells"
    );
    assert!(
        terminal
            .backend()
            .markers
            .keys()
            .all(|(screen, _, _)| *screen == Screen::Alt),
        "the running Fullscreen markers live on the alternate screen"
    );
    assert_eq!(terminal.backend().primary_image_commands, 0);
    assert!(
        !terminal.backend().has_orphan_markers(),
        "while running, every marker resolves to a stored image"
    );

    let caret_before = terminal.backend_mut().get_cursor_position().unwrap();
    model.apply(&ev(
        2,
        "turn",
        json!({ "turn": 1, "reason": { "kind": "completed" } }),
    ));
    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, false).expect("idle frame");

    assert!(
        !terminal.backend().has_orphan_markers(),
        "hiding the whale must leave no cell carrying a marker whose image data \
         was deleted; that is exactly the checkerboard placeholder in the \
         reported screenshot"
    );
    assert_eq!(
        terminal.backend_mut().get_cursor_position().unwrap(),
        caret_before,
        "repainting the image cells must not move the hardware caret away from \
         the composer"
    );

    // The snapshot dies with the placement: a second idle frame has no diff,
    // so any write to the old image cells would mean a stale footprint is
    // being replayed forever.
    let old_cells: Vec<(Screen, u16, u16)> = terminal.backend().markers.keys().copied().collect();
    terminal.backend_mut().written_cells.clear();
    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, false).expect("second idle");
    for cell in &old_cells {
        assert!(
            !terminal.backend().written_cells.contains(cell),
            "no repair after the image is hidden: {cell:?}"
        );
    }
    assert!(
        terminal.backend().markers.is_empty(),
        "no markers remain once the image is hidden"
    );
}

fn ev(seq: u32, kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn control(kind: &str, payload: serde_json::Value) -> PresentationEvent {
    ev(u32::MAX, kind, payload).with_control(true)
}

fn status_items(activity: bool, model: bool, effort: bool, permission: bool) -> serde_json::Value {
    json!({
        "version": 2,
        "items": {
            "activity": activity,
            "queueBadge": true,
            "queuedBubble": false,
            "model": model,
            "reasoningEffort": effort,
            "permissionSandbox": permission,
        }
    })
}

fn row_text(buf: &Buffer, y: u16) -> String {
    (0..buf.area.width)
        .map(|x| buf[(x, y)].symbol().to_string())
        .collect()
}

fn render_with(
    model: &mut TimelineModel,
    textarea: &mut TextArea,
    width: u16,
    height: u16,
) -> Buffer {
    let mut state = TextAreaState::default();
    let mut terminal =
        dsh_build_tui::terminal::Terminal::new(WTest::new(TestBackend::new(width, height)))
            .expect("test terminal");
    render_frame(&mut terminal, model, textarea, &mut state, true).expect("frame");
    terminal.backend().inner.buffer().clone()
}

fn render_fullscreen(model: &mut TimelineModel, textarea: &mut TextArea) -> Buffer {
    render_with(model, textarea, 80, 24)
}

/// Real Minimal path: an inline viewport whose height is derived from the
/// composer — the case that exposed the height-basis mismatch.
fn render_inline(
    model: &mut TimelineModel,
    textarea: &mut TextArea,
    width: u16,
    height: u16,
) -> Buffer {
    let mut state = TextAreaState::default();
    let mut terminal = dsh_build_tui::terminal::Terminal::with_options(
        WTest::new(TestBackend::new(width, height)),
        TerminalOptions {
            viewport: Viewport::Inline(1),
        },
    )
    .expect("inline terminal");
    render_frame(&mut terminal, model, textarea, &mut state, true).expect("frame");
    terminal.backend().inner.buffer().clone()
}

fn compact_frame(buf: &Buffer) -> String {
    (0..buf.area.height)
        .map(|y| row_text(buf, y))
        .collect::<String>()
        .chars()
        .filter(|c| *c != ' ')
        .collect()
}

fn running_model() -> TimelineModel {
    dsh_build_tui::set_status_frame_for_tests(0);
    let mut model = TimelineModel::new();
    // Character-fallback assertions must not depend on the terminal running
    // the test (a real Ghostty/kitty TTY would select the graphics channel).
    model.set_whale_mode_for_test("cells");
    model.apply(&control(
        "status_config",
        status_items(true, false, false, false),
    ));
    model.apply(&control(
        "status_snapshot",
        json!({
            "revision": 1,
            "asOfSeq": 7,
            "values": {
                "model": "demo-3.0-flash",
                "reasoningEffort": "high",
                "permission": "自动审查",
            }
        }),
    ));
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model
}

#[test]
fn fullscreen_running_state_lives_on_the_composer_border() {
    let mut model = running_model();
    let mut textarea = TextArea::new();
    textarea.set_text("hello");
    let buf = render_fullscreen(&mut model, &mut textarea);
    let top = composer_top(&model);
    let bottom = composer_bottom(&model);
    assert!(top < bottom, "composer spans top..bottom");
    assert_eq!(bottom - top + 1, 3, "divider + edit row + status");
    let top_row = row_text(&buf, top);
    let top_compact = top_row.replace(' ', "");
    assert!(!top_compact.contains('▶'), "{top_row}");
    assert!(top_compact.contains("运行中"), "{top_row}");
    // Char fallback (headless test terminal: no kitty graphics): frame 0 of
    // the one-row dynamic dot sits on the border row.
    assert!(
        top_compact.contains('⋅'),
        "the dynamic-dot fallback occupies the border row: {top_row}"
    );
    // Exactly one elapsed reading, tight against the activity text (no
    // right-aligned second clock).
    assert_eq!(
        top_compact.matches('秒').count(),
        1,
        "one and only one elapsed value on the border: {top_row}"
    );
    // The row above the composer is not a second running-status row.
    let above: String = row_text(&buf, top.saturating_sub(1))
        .chars()
        .filter(|c| *c != ' ')
        .collect();
    assert!(
        !above.contains("▶") && !above.contains("运行中") && !above.contains("running"),
        "no extra running-status row above the composer: {above:?}"
    );

    // Horizontal padding: two columns before the prompt arrow.
    let edit_row = row_text(&buf, top + 1);
    let head: String = edit_row.chars().take(4).collect();
    assert_eq!(
        head, "  ❯ ",
        "left padding before the prompt arrow: {edit_row:?}"
    );
    assert!(
        edit_row.contains("hello"),
        "running state leaves the draft on its edit row: {edit_row:?}"
    );
    assert!(
        !edit_row.contains('⋅') && !edit_row.contains("运行中"),
        "the dot/label never spill onto the edit row: {edit_row:?}"
    );
    assert_eq!(
        model.composer_ta_rect().expect("published textarea").y,
        top + 1,
        "the caret is on the edit row immediately below the divider"
    );

    // Model/effort/permission stay on the bottom border, exactly once.
    let bottom_row = row_text(&buf, bottom);
    let bottom_compact: String = bottom_row.chars().filter(|c| *c != ' ').collect();
    assert!(
        bottom_compact.contains("自动审查"),
        "permission badge: {bottom_row}"
    );
    assert!(
        bottom_compact.contains("demo-3.0-flash·high"),
        "model info: {bottom_row}"
    );
    let whole: String = (0..buf.area.height).map(|y| row_text(&buf, y)).collect();
    assert_eq!(
        whole.matches("demo-3.0-flash").count(),
        1,
        "model info is never duplicated into a statusline row"
    );
}

#[test]
fn character_tail_reserves_its_two_drawn_columns_on_a_narrow_border() {
    let mut model = running_model();
    model.set_whale_graphics_cols_for_test(2);
    model.apply(&control(
        "submission_queue",
        json!({ "items": [{
            "id": "p1", "kind": "prompt", "state": "queued",
            "summary": "待发", "cancellable": true, "steerable": true,
        }] }),
    ));
    let mut textarea = TextArea::new();
    textarea.set_text("hi");
    for (locale, activity, timer, long_timer, count) in [
        (
            dsh_build_tui::i18n::Locale::Zh,
            '运',
            "0.0秒",
            "1小时23分",
            "队列1",
        ),
        (
            dsh_build_tui::i18n::Locale::En,
            'R',
            "0.0s",
            "1h23m",
            "queue1",
        ),
    ] {
        dsh_build_tui::i18n::set_locale(locale);
        model.set_turn_started_at_for_test(Some(
            std::time::Instant::now() + std::time::Duration::from_secs(60),
        ));
        for width in [26, 60] {
            let buf = render_with(&mut model, &mut textarea, width, 12);
            let top_row = row_text(&buf, composer_top(&model));
            let compact: String = top_row.split_whitespace().collect();
            assert!(compact.contains('⋅'), "{locale:?} {width}: {top_row}");
            assert_eq!(
                top_row.chars().position(|c| c == activity),
                Some(4),
                "{top_row}"
            );
            assert!(
                compact.contains(timer) && compact.contains(count),
                "{top_row}"
            );
            if width == 60 {
                assert!(compact.contains(&format!("{count}(Ctrl+G)")), "{top_row}");
            } else {
                assert!(!compact.contains("Ctrl+G"), "{top_row}");
            }
        }
        model.set_turn_started_at_for_test(Some(
            std::time::Instant::now() - std::time::Duration::from_secs(83 * 60),
        ));
        let buf = render_with(&mut model, &mut textarea, 26, 12);
        let row = row_text(&buf, composer_top(&model));
        let compact: String = row.split_whitespace().collect();
        assert!(
            compact.contains('⋅') && compact.contains(long_timer),
            "{row}"
        );
        assert!(
            compact.contains(count) && !compact.contains("Ctrl+G"),
            "{row}"
        );
    }
}

#[test]
fn idle_divider_has_no_animation_and_sits_above_the_draft() {
    let mut model = TimelineModel::new();
    model.set_whale_mode_for_test("cells");
    let mut textarea = TextArea::new();
    textarea.set_text("hello");
    let buf = render_fullscreen(&mut model, &mut textarea);
    let top = composer_top(&model);
    let bottom = composer_bottom(&model);
    assert_eq!(bottom - top + 1, 3, "idle composer occupies three rows");

    let top_compact: String = row_text(&buf, top).chars().filter(|c| *c != ' ').collect();
    assert!(
        top_compact.chars().all(|c| c == '─'),
        "idle top border is an ordinary border, no running label or whale: {top_compact}"
    );
    assert!(
        !top_compact.contains("运行中") && !top_compact.contains('⋅') && !top_compact.contains('s'),
        "no idle status/whale/timer residue: {top_compact}"
    );

    let edit = row_text(&buf, top + 1);
    assert!(edit.contains("hello") && !edit.contains('⋅'), "{edit:?}");
}

#[test]
fn minimal_running_state_uses_the_border_not_a_separate_agent_row() {
    let mut model = running_model();
    model.screen_mode = ScreenMode::Minimal;
    let mut textarea = TextArea::new();
    textarea.set_text("hello");
    let buf = render_fullscreen(&mut model, &mut textarea);
    let top = composer_top(&model);
    let top_row = row_text(&buf, top);
    let top_compact: String = top_row.chars().filter(|c| *c != ' ').collect();
    assert!(
        top_compact.contains("运行中"),
        "border label in Minimal: {top_row}"
    );
    let above = row_text(&buf, top.saturating_sub(1));
    assert!(
        !above.contains('●'),
        "the old `● running` row yields while the border label is present: {above:?}"
    );
}

#[test]
fn statusline_items_add_rows_without_gating_the_border() {
    let mut model = TimelineModel::new();
    // Shipped default effective catalog: every extra data row off,
    // including model/effort/permission whose base info lives on the border.
    model.apply(&control(
        "status_config",
        json!({
            "version": 2,
            "items": {
                "workdir": false, "gitBranch": false, "worktree": false,
                "gitDirty": false, "model": false, "provider": false,
                "reasoningEffort": false, "permissionSandbox": false,
                "sessionNameId": false, "turns": false, "steps": false,
                "turnElapsed": false, "runningTasks": false, "llmTime": false,
                "toolTime": false, "avgTTFT": false, "tokPerSec": false,
                "cacheHit": false, "context": false, "inputTokens": false,
                "outputTokens": false, "activity": true, "queueBadge": true,
                "queuedBubble": false
            }
        }),
    ));
    model.apply(&control(
        "status_snapshot",
        json!({
            "revision": 1, "asOfSeq": 3,
            "values": {
                "model": "demo-3.0-flash",
                "reasoningEffort": "high",
                "permission": "自动审查",
                "permissionSandbox": "自动审查",
            }
        }),
    ));
    assert_eq!(
        model.status_bar_rows(120),
        0,
        "the extra statusline stays off with the shipped defaults"
    );
    let border: String = model
        .composer_info_spans(120)
        .iter()
        .map(|span| span.content.as_ref())
        .collect();
    assert!(border.contains("自动审查") && border.contains("demo-3.0-flash · high"));

    // The three ids are real optional rows now: enabling them adds the info
    // to the extra statusline, while the border remains the base information.
    model.apply(&control(
        "status_config",
        status_items(true, true, true, true),
    ));
    assert_eq!(model.status_bar_rows(120), 1, "enabled items are real");
    let bar = model.status_bar_lines(120)[0].to_string();
    assert!(
        bar.contains("demo-3.0-flash") && bar.contains("high") && bar.contains("自动审查"),
        "enabled model/effort/permission appear in the optional statusline: {bar:?}"
    );
    let border: String = model
        .composer_info_spans(120)
        .iter()
        .map(|span| span.content.as_ref())
        .collect();
    assert!(
        border.contains("自动审查") && border.contains("demo-3.0-flash · high"),
        "border info is independent of the statusline toggles: {border:?}"
    );

    // Turning them off (including an old config saved that way) removes only
    // the optional row; the border and its permission signal stay.
    model.apply(&control(
        "status_config",
        status_items(true, false, false, false),
    ));
    let border: String = model
        .composer_info_spans(120)
        .iter()
        .map(|span| span.content.as_ref())
        .collect();
    assert!(
        border.contains("自动审查") && border.contains("demo-3.0-flash · high"),
        "border info stays constant regardless of the statusline toggles: {border:?}"
    );
    assert_eq!(
        model.status_bar_rows(120),
        0,
        "disabled ids create no optional row"
    );

    // A user-enabled data item is still a normal statusline row.
    model.apply(&control(
        "status_config",
        json!({ "version": 2, "items": { "context": true } }),
    ));
    model.apply(&control(
        "status_snapshot",
        json!({ "revision": 2, "asOfSeq": 4, "values": { "contextPct": 62 } }),
    ));
    assert_eq!(model.status_bar_rows(120), 1);
    assert!(model.status_bar_lines(120)[0].to_string().contains("62%"));
}

#[test]
fn config_panel_does_not_leave_stale_shortcut_hints_behind_it() {
    let mut model = TimelineModel::new();
    assert!(model.shortcuts_line(true).is_none());
    model.apply(&control(
        "status_picker",
        json!({
            "catalog": {
                "groups": [
                    { "id": "session", "label": "会话", "items": [
                        { "id": "workdir", "label": "工作目录" },
                        { "id": "model", "label": "模型" }
                    ]}
                ]
            },
            "current": { "items": { "workdir": false, "model": true } },
            "scopes": ["session", "project", "user"]
        }),
    ));
    assert!(model.config_picker_open());
    assert!(
        model.shortcuts_line(true).is_none(),
        "panel footer owns the keys; the base bar must not advertise background actions"
    );
    model.close_config_picker();
    assert!(model.shortcuts_line(true).is_none());
}

#[test]
fn composer_mouse_rect_tracks_the_padded_text_area() {
    let mut model = running_model();
    let mut textarea = TextArea::new();
    textarea.set_text("hello");
    let _ = render_fullscreen(&mut model, &mut textarea);
    let rect: Rect = model.composer_ta_rect().expect("published text area");
    assert_eq!(rect.x, 2 + 2, "hpad + `❯ ` prefix");
    assert_eq!(rect.width, 80 - 4 - 2, "both pads + prefix");
    assert!(rect.height >= 1);
}

#[test]
fn minimal_blocking_card_keeps_the_compact_composer() {
    let mut model = TimelineModel::new();
    model.set_whale_mode_for_test("cells");
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    model.apply(&control(
        "question",
        json!({
            "revision":1,"phase":"blocking","requestId": "q-composer-priority",
            "questions": [{
                "id": "long",
                "question": "长问题\n".repeat(12),
                "options": [{ "label": "only" }]
            }]
        }),
    ));
    let mut textarea = TextArea::new();
    let buf = render_with(&mut model, &mut textarea, 40, 8);
    let top = composer_top(&model);
    let bottom = composer_bottom(&model);
    assert_eq!(
        bottom - top + 1,
        3,
        "a visible blocking card collapses the composer to border + one edit row"
    );
    let text = compact_frame(&buf);
    assert!(
        text.contains("↑↓滚动"),
        "the card keeps its real scroll keys: {text}"
    );
}

#[test]
fn minimal_queue_chip_is_not_duplicated_between_border_and_status_row() {
    let mut model = TimelineModel::new();
    model.set_whale_mode_for_test("cells");
    model.apply(&control(
        "status_config",
        json!({
            "version": 2,
            "items": {
                "activity": false, "queueBadge": true, "queuedBubble": false,
                "model": true, "reasoningEffort": true, "permissionSandbox": true
            }
        }),
    ));
    model.apply(&control(
        "status_snapshot",
        json!({
            "revision": 1, "asOfSeq": 3,
            "values": {
                "model": "demo-3.0-flash", "reasoningEffort": "high",
                "permission": "自动审查"
            }
        }),
    ));
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(&control(
        "submission_queue",
        json!({
            "items": [{
                "id": "q1", "kind": "prompt", "state": "queued",
                "summary": "排队消息", "cancellable": true, "steerable": false
            }]
        }),
    ));
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    let mut textarea = TextArea::new();
    let buf = render_with(&mut model, &mut textarea, 80, 24);
    let top = composer_top(&model);
    let top_row = row_text(&buf, top);
    assert!(
        top_row
            .chars()
            .filter(|c| *c != ' ')
            .collect::<String>()
            .contains("队列1"),
        "queueBadge is on the border: {top_row}"
    );
    let text = compact_frame(&buf);
    assert!(
        !text.contains("●running") && !text.contains("●运行"),
        "the agent status row yields instead of duplicating the queue chip: {text}"
    );
}

#[test]
fn narrow_minimal_keeps_the_running_row_when_the_border_cannot_fit() {
    let mut model = running_model();
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    let mut textarea = TextArea::new();
    // 7 columns: the border cannot reserve timer + a readable activity label.
    let buf = render_with(&mut model, &mut textarea, 7, 6);
    let text = compact_frame(&buf);
    assert!(
        text.contains('●'),
        "the agent row survives when the border label does not fit: {text:?}"
    );
    assert!(
        text.contains("●run") || text.contains("●运行"),
        "running state is still named, not silently lost: {text:?}"
    );
}

#[test]
fn resync_warning_survives_the_border_label_in_minimal() {
    let mut model = running_model();
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    model.notice_resync();
    let mut textarea = TextArea::new();
    let buf = render_with(&mut model, &mut textarea, 80, 24);
    let text = compact_frame(&buf);
    assert!(
        text.contains("resync"),
        "the red resync warning keeps a visible row: {text:?}"
    );
}

#[test]
fn transcript_panel_suppresses_stale_base_shortcut_hints() {
    use dsh_build_tui::dto::PresentationEvent;
    use dsh_build_tui::work_surfaces::TranscriptSnapshot;

    let mut model = TimelineModel::new();
    model.apply(&control(
        "chat_start",
        json!({ "sessionId": "parent", "generation": 4 }),
    ));
    model.apply(&control(
        "work_surface_snapshot",
        json!({
            "sessionId": "parent", "generation": 4, "revision": 1,
            "initial": true, "jobs": [],
            "subagents": [{
                "kind": "child", "id": "child-1", "activity": "inactive",
                "mode": "one-shot", "label": "worker"
            }]
        }),
    ));
    model.apply(&control(
        "subagent_transcript",
        serde_json::to_value(TranscriptSnapshot {
            parent_session_id: "parent".into(),
            child_session_id: "child-1".into(),
            generation: 4,
            revision: 1,
            mode: "one-shot".into(),
            label: Some("worker".into()),
            activity: "inactive".into(),
            theme: None,
            events: vec![PresentationEvent::new(
                1,
                "user_message",
                json!({ "content": "child log" }),
            )],
        })
        .expect("snapshot json"),
    ));
    assert!(model.transcript_open());
    assert!(
        model.shortcuts_line(true).is_none(),
        "the transcript overlay owns the keys; the base bar must stay blank"
    );
}

#[test]
fn minimal_inline_viewport_shows_every_line_of_a_multiline_draft() {
    let mut model = TimelineModel::new();
    model.set_whale_mode_for_test("cells");
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    let mut textarea = TextArea::new();
    textarea.set_text("L1\nL2\nL3\nL4\nL5");
    let buf = render_inline(&mut model, &mut textarea, 80, 24);
    let top = composer_top(&model);
    let bottom = composer_bottom(&model);
    assert_eq!(
        bottom - top + 1,
        7,
        "5 edit rows + divider + status fit the inline viewport"
    );
    assert_eq!(
        model.composer_ta_rect().expect("published textarea").y,
        top + 1,
        "Minimal textarea starts directly beneath the divider"
    );
    assert_eq!(
        model.composer_ta_rect().expect("published textarea").height,
        5,
        "Minimal textarea owns exactly the five draft rows"
    );
    let text = compact_frame(&buf);
    for line in ["L1", "L2", "L3", "L4", "L5"] {
        assert!(text.contains(line), "line {line} is visible: {text:?}");
    }
}

#[test]
fn minimal_inline_question_card_gets_the_composer_rows() {
    let mut model = TimelineModel::new();
    model.set_whale_mode_for_test("cells");
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    model.apply(&control(
        "question",
        json!({
            "revision":1,"phase":"blocking","requestId": "q-inline",
            "questions": [{
                "id": "long",
                "question": "长问题\n".repeat(12),
                "options": [{ "label": "only" }]
            }]
        }),
    ));
    let mut textarea = TextArea::new();
    let buf = render_inline(&mut model, &mut textarea, 40, 8);
    let top = composer_top(&model);
    let bottom = composer_bottom(&model);
    assert_eq!(
        bottom - top + 1,
        3,
        "card collapses the composer in inline mode"
    );
    let text = compact_frame(&buf);
    assert!(
        text.matches("长问题").count() >= 3,
        "the inline card window keeps multiple body rows: {text:?}"
    );
    assert!(
        text.contains("↑↓"),
        "the card keeps its scroll hint: {text:?}"
    );
}

#[test]
fn minimal_inline_approval_card_gets_the_composer_rows() {
    let mut model = TimelineModel::new();
    model.set_whale_mode_for_test("cells");
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    model.apply(&ev(
        1,
        "approval_request",
        json!({"requestId":"ap-test","revision":1, "toolName": "bash", "reason": "runs a command" }),
    ).with_control(true));
    let mut textarea = TextArea::new();
    let buf = render_inline(&mut model, &mut textarea, 40, 8);
    let top = composer_top(&model);
    let bottom = composer_bottom(&model);
    assert_eq!(
        bottom - top + 1,
        3,
        "approval collapses the composer in inline mode"
    );
    let text = compact_frame(&buf);
    assert!(
        text.contains("允许") || text.contains("bash") || text.contains("runsacommand"),
        "the inline approval card remains visible: {text:?}"
    );
}

fn composer_top(model: &TimelineModel) -> u16 {
    model.composer_ta_rect().expect("visible composer").y - 1
}

fn composer_bottom(model: &TimelineModel) -> u16 {
    model.composer_ta_rect().expect("visible composer").bottom()
}

fn top_border_compact(buf: &Buffer, model: &TimelineModel) -> String {
    row_text(buf, composer_top(model)).replace(' ', "")
}

fn has_running_dot(text: &str) -> bool {
    // `running_model` pins frame 0, so the shared dot is `⋅` on every render.
    text.contains('⋅')
}

#[test]
fn status_config_without_status_text_hides_the_whale_too() {
    let mut model = running_model();
    model.apply(&control(
        "status_config",
        status_items(false, false, false, false),
    ));
    let mut textarea = TextArea::new();
    textarea.set_text("hello");
    let buf = render_fullscreen(&mut model, &mut textarea);
    let top = top_border_compact(&buf, &model);
    assert!(
        !has_running_dot(&top) && !top.contains("运行中") && !top.contains('秒'),
        "no status text means no whale and no timer: {top}"
    );
    assert!(
        top.chars().all(|c| c == '─'),
        "the border returns to its ordinary form: {top}"
    );
}

#[test]
fn whale_and_label_disappear_together_at_turn_end() {
    let mut model = running_model();
    let mut textarea = TextArea::new();
    textarea.set_text("hello");
    let running = top_border_compact(&render_fullscreen(&mut model, &mut textarea), &model);
    assert!(
        has_running_dot(&running) && running.contains("运行中"),
        "{running}"
    );

    model.apply(&ev(
        2,
        "turn",
        json!({ "turn": 1, "reason": { "kind": "completed" } }),
    ));
    let idle = top_border_compact(&render_fullscreen(&mut model, &mut textarea), &model);
    assert!(
        !has_running_dot(&idle) && !idle.contains("运行中") && !idle.contains('秒'),
        "status and image vanish on the same frame: {idle}"
    );
}

#[test]
fn resize_hides_and_restores_the_pair_as_one_unit() {
    let mut model = running_model();
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    let mut textarea = TextArea::new();
    textarea.set_text("hello");

    let wide = top_border_compact(&render_with(&mut model, &mut textarea, 80, 24), &model);
    assert!(has_running_dot(&wide) && wide.contains("运行中"), "{wide}");

    // Too narrow for a label + one-row image: neither is drawn.
    let narrow = top_border_compact(&render_with(&mut model, &mut textarea, 12, 20), &model);
    assert!(
        !has_running_dot(&narrow) && !narrow.contains("运行中"),
        "narrow resize drops both parts: {narrow}"
    );

    // Widening again restores both together.
    let restored = top_border_compact(&render_with(&mut model, &mut textarea, 80, 24), &model);
    assert!(
        has_running_dot(&restored) && restored.contains("运行中"),
        "{restored}"
    );
}

#[test]
fn modal_overlay_hides_the_pair_and_restores_it_on_close() {
    let mut model = running_model();
    let mut textarea = TextArea::new();
    textarea.set_text("hello");
    model.apply(&control(
        "status_picker",
        json!({
            "catalog": {
                "groups": [
                    { "id": "session", "label": "会话", "items": [
                        { "id": "workdir", "label": "工作目录" },
                        { "id": "model", "label": "模型" }
                    ]}
                ]
            },
            "current": { "items": { "activity": true } },
            "scopes": ["session", "project", "user"]
        }),
    ));
    assert!(model.config_picker_open());
    let covered = top_border_compact(&render_fullscreen(&mut model, &mut textarea), &model);
    assert!(
        !has_running_dot(&covered) && !covered.contains("运行中"),
        "an open modal hides the whole pair: {covered}"
    );

    model.close_config_picker();
    let restored = top_border_compact(&render_fullscreen(&mut model, &mut textarea), &model);
    assert!(
        has_running_dot(&restored) && restored.contains("运行中"),
        "closing the modal restores both: {restored}"
    );
}

#[test]
fn short_window_clamps_a_long_draft_to_the_three_row_floor() {
    let mut model = TimelineModel::new();
    model.set_whale_mode_for_test("cells");
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    let mut textarea = TextArea::new();
    textarea.set_text(
        &(1..=20)
            .map(|n| format!("line-{n}"))
            .collect::<Vec<_>>()
            .join("\n"),
    );
    let buf = render_inline(&mut model, &mut textarea, 40, 6);
    let top = composer_top(&model);
    let bottom = composer_bottom(&model);
    assert_eq!(
        bottom - top + 1,
        3,
        "a short window keeps the safe 3-row floor instead of overflowing"
    );
    let text = compact_frame(&buf);
    assert!(
        text.contains("line-1"),
        "the first draft line stays visible: {text:?}"
    );
    assert_eq!(
        model.composer_ta_rect().expect("published textarea").y,
        top + 1,
        "the caret row stays between the borders even when clamped"
    );
}

#[test]
fn observable_image_write_error_falls_back_to_character_whale_with_text() {
    let mut model = running_model();
    model.set_whale_mode_for_test("graphics");
    let mut textarea = TextArea::new();
    textarea.set_text("hello");
    let mut state = TextAreaState::default();
    let mut terminal =
        dsh_build_tui::terminal::Terminal::new(WTest::failing_images(TestBackend::new(80, 24)))
            .expect("failing-image test terminal");

    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, true).expect("first frame");
    let first = terminal.backend().inner.buffer().clone();
    let first_top = top_border_compact(&first, &model);
    assert!(
        first_top.contains("运行中") && !has_running_dot(&first_top),
        "graphics mode still draws the running text, not the fallback yet: {first_top}"
    );
    let writes_after_first = terminal.backend().image_writes;
    assert!(writes_after_first > 0, "the image writer was exercised");

    // The next frame must use honest character cells and must not retry images.
    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, true)
        .expect("fallback frame");
    let second = terminal.backend().inner.buffer().clone();
    let second_top = top_border_compact(&second, &model);
    assert!(
        has_running_dot(&second_top) && second_top.contains("运行中"),
        "write failure falls back to the dynamic-dot fallback with its status: {second_top}"
    );
    assert_eq!(
        terminal.backend().image_writes,
        writes_after_first,
        "no repeated image retransmission after the fallback"
    );

    // The fallback is a normal character mode: status text and dynamic-dot fallback
    // still vanish together at turn end.
    model.apply(&ev(
        2,
        "turn",
        json!({ "turn": 1, "reason": { "kind": "completed" } }),
    ));
    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, true).expect("idle frame");
    let idle = terminal.backend().inner.buffer().clone();
    let idle_top = top_border_compact(&idle, &model);
    assert!(
        !has_running_dot(&idle_top) && !idle_top.contains("运行中"),
        "fallback obeys the shared pair lifecycle: {idle_top}"
    );
    assert_eq!(
        terminal.backend().image_writes,
        writes_after_first,
        "idle must not resume image writes"
    );
}

/// CJK assistant content, so the rows above the composer contain wide glyphs
/// (leading cell + `skip` continuation cell).
fn add_cjk_turns(model: &mut TimelineModel, turns: u32) {
    let mut seq = 100;
    for turn in 1..=turns {
        model.apply(&ev(
            seq,
            "user_message",
            json!({ "content": format!("第 {turn} 个问题：{}", "甲乙丙丁戊己庚辛壬癸".repeat(10)) }),
        ));
        seq += 1;
        model.apply(&ev(
            seq,
            "assistant_message",
            json!({ "turn": turn, "step": 1,
                "message": { "id": format!("m{turn}"), "role": "assistant",
                    "content": [{ "type": "text", "text": format!("回答 {turn}：{}", "中文字符测试行内容".repeat(3)) }] } }),
        ));
        seq += 1;
        model.apply(&ev(
            seq,
            "turn",
            json!({ "turn": turn, "reason": { "kind": "completed" } }),
        ));
        seq += 1;
    }
}

#[test]
fn a_moving_image_never_writes_wide_glyph_continuation_cells() {
    let mut model = running_model();
    model.set_whale_mode_for_test("graphics");
    model.set_whale_graphics_cols_for_test(4);
    add_cjk_turns(&mut model, 12);
    model.apply(&ev(999, "turn", json!({ "turn": 13 })));
    let mut textarea = TextArea::new();
    textarea.set_text("hello");
    let mut state = TextAreaState::default();
    let mut terminal = dsh_build_tui::terminal::Terminal::new(
        MarkerBackend::new(TestBackend::new(80, 32)).with_reported_size(80, 24),
    )
    .expect("marker terminal");

    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, false).expect("first frame");
    assert!(
        !terminal.backend().markers.is_empty(),
        "precondition: the running composer placed the whale"
    );

    terminal.backend_mut().size = (80, 32);
    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, false)
        .expect("resized frame");

    assert_eq!(
        terminal.backend().continuation_writes,
        0,
        "repainting the old image cells must not write inside a wide glyph's \
         footprint: that advances the terminal past the glyph and overwrites \
         the next character"
    );
}

#[test]
fn partial_graphics_write_falls_back_without_orphan_markers() {
    let mut model = running_model();
    model.set_whale_mode_for_test("graphics");
    let mut textarea = TextArea::new();
    textarea.set_text("hello");
    let mut state = TextAreaState::default();
    let mut terminal = dsh_build_tui::terminal::Terminal::new(
        MarkerBackend::new(TestBackend::new(80, 24)).failing_partial_graphics(),
    )
    .expect("marker test terminal");

    // The placement reaches the terminal, then the flush fails: the image is
    // displayed but `sync` reports an error and the product falls back.
    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, false)
        .expect("partial-write frame");
    assert!(
        !terminal.backend().has_orphan_markers(),
        "a graphics write that fails after the placement landed must not leave \
         markers whose data the fallback teardown deletes"
    );
    // The cut border must be restored when the placement is abandoned: the
    // fallback repaints the pre-cut border cells, so a transparent gap cannot
    // outlive the image.
    let buf = terminal.backend().inner.buffer().clone();
    let top = composer_top(&model);
    let row = row_text(&buf, top);
    assert!(
        row.chars().skip(1).take(3).all(|c| c == '─'),
        "fallback restores the border under the failed footprint: {row:?}"
    );
    assert_whale_surface(&buf, top, 2, "─");

    // The next frame uses the honest character channel with no image writes.
    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, false)
        .expect("fallback frame");
    let top = top_border_compact(&terminal.backend().inner.buffer().clone(), &model);
    assert!(
        has_running_dot(&top) && top.contains("运行中"),
        "the fallback still shows the dynamic-dot fallback and its status: {top}"
    );
}

#[test]
fn minimal_uses_the_character_whale_even_when_graphics_are_supported() {
    // (option 2): the primary screen only ever draws the
    // one-row dynamic-dot fallback, so no kitty image marker can survive a resize,
    // a scrollback reflow or a screen switch there.
    let mut model = running_model();
    model.set_whale_mode_for_test("graphics");
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    let mut textarea = TextArea::new();
    textarea.set_text("hello");
    let mut state = TextAreaState::default();
    let mut terminal = dsh_build_tui::terminal::Terminal::with_options(
        MarkerBackend::new(TestBackend::new(80, 24)),
        TerminalOptions {
            viewport: Viewport::Inline(1),
        },
    )
    .expect("inline marker terminal");

    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, false)
        .expect("minimal frame");
    let top = top_border_compact(&terminal.backend().inner.buffer().clone(), &model);
    assert!(
        has_running_dot(&top) && top.contains("运行中"),
        "the dynamic-dot fallback and its status share the border: {top}"
    );
    assert!(
        terminal.backend().images.is_empty() && terminal.backend().markers.is_empty(),
        "Minimal must place no image and no cell marker"
    );
    assert_eq!(
        terminal.backend().image_commands,
        0,
        "Minimal must not write any kitty image bytes"
    );
    assert!(!terminal.backend().has_orphan_markers());
}

#[test]
fn minimal_fullscreen_minimal_keeps_the_pair_and_uses_each_channel() {
    let mut model = running_model();
    model.set_whale_mode_for_test("graphics");
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    let mut textarea = TextArea::new();
    textarea.set_text("hello");
    let mut state = TextAreaState::default();
    let mut terminal = dsh_build_tui::terminal::Terminal::with_options(
        MarkerBackend::new(TestBackend::new(80, 24)),
        TerminalOptions {
            viewport: Viewport::Inline(1),
        },
    )
    .expect("inline marker terminal");

    // Minimal: character channel on the primary screen.
    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, false)
        .expect("minimal frame");
    let top = top_border_compact(&terminal.backend().inner.buffer().clone(), &model);
    assert!(has_running_dot(&top) && top.contains("运行中"), "{top}");
    assert_eq!(terminal.backend().primary_marker_count(), 0);
    assert_eq!(terminal.backend().image_commands, 0);

    let primary_commands_before = terminal.backend().primary_image_commands;

    // Fullscreen: the fine image channel lives on the alternate screen.
    model.apply(&control("screen_mode", json!({ "mode": "fullscreen" })));
    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, false)
        .expect("fullscreen frame");
    assert!(
        terminal.backend().alt_image_commands > 0,
        "Fullscreen transmits and places the whale frames on the alternate screen"
    );
    assert_eq!(
        terminal.backend().primary_image_commands,
        primary_commands_before,
        "entering Fullscreen writes no kitty bytes on the primary screen \
         (the pre-entry teardown there is bookkeeping only)"
    );
    assert!(
        !terminal.backend().markers.is_empty(),
        "Fullscreen places the image footprint"
    );
    assert!(
        terminal
            .backend()
            .markers
            .keys()
            .all(|(screen, _, _)| *screen == Screen::Alt),
        "every Fullscreen marker lives on the alternate screen"
    );

    // Back to Minimal: the alternate screen is discarded, the character
    // channel takes over again and nothing is left on the primary screen.
    let primary_commands_in_fullscreen = terminal.backend().primary_image_commands;
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, false)
        .expect("minimal return frame");
    let top = top_border_compact(&terminal.backend().inner.buffer().clone(), &model);
    assert!(
        has_running_dot(&top) && top.contains("运行中"),
        "the pair is back on the character channel: {top}"
    );
    assert_eq!(terminal.backend().primary_marker_count(), 0);
    assert_eq!(
        terminal.backend().primary_image_commands,
        primary_commands_in_fullscreen,
        "returning to Minimal writes no kitty bytes on the primary screen"
    );
    assert!(
        !terminal.backend().has_orphan_markers(),
        "the alternate screen's markers went away with it"
    );

    // Turn end hides both parts together in Minimal.
    model.apply(&ev(
        2,
        "turn",
        json!({ "turn": 1, "reason": { "kind": "completed" } }),
    ));
    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, false)
        .expect("idle minimal frame");
    let top = top_border_compact(&terminal.backend().inner.buffer().clone(), &model);
    assert!(
        !has_running_dot(&top) && !top.contains("运行中"),
        "idle border carries neither whale nor status: {top}"
    );
    assert!(!terminal.backend().has_orphan_markers());
}

#[test]
fn minimal_resize_while_running_stays_on_the_character_channel() {
    let mut model = running_model();
    model.set_whale_mode_for_test("graphics");
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    let mut textarea = TextArea::new();
    textarea.set_text("hello");
    let mut state = TextAreaState::default();
    // The inner backend is large enough for the target size; the product first
    // sees 80x24, exactly like a pane that is then dragged to 100x30.
    let mut backend = MarkerBackend::new(TestBackend::new(100, 30)).with_reported_size(80, 24);
    backend.cursor = (0, 23);
    let mut terminal = dsh_build_tui::terminal::Terminal::with_options(
        backend,
        TerminalOptions {
            viewport: Viewport::Inline(1),
        },
    )
    .expect("inline marker terminal");
    assert_eq!(terminal.last_known_area().width, 80);
    assert_eq!(terminal.last_known_area().height, 24);
    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, false).expect("80x24 frame");
    assert!(terminal.backend().markers.is_empty());
    assert_eq!(terminal.backend().image_commands, 0);

    // Width and height change together: the primary screen has no marker to
    // strand, and the dynamic-dot fallback just re-renders in the new geometry.
    terminal.backend_mut().size = (100, 30);
    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, false)
        .expect("100x30 frame");
    assert_eq!(terminal.last_known_area().width, 100);
    assert_eq!(terminal.last_known_area().height, 30);
    let top = top_border_compact(&terminal.backend().inner.buffer().clone(), &model);
    assert!(
        has_running_dot(&top) && top.contains("运行中"),
        "the running pair survives the resize: {top}"
    );
    assert!(
        terminal.backend().markers.is_empty() && terminal.backend().images.is_empty(),
        "no image marker exists on the primary screen across a resize"
    );
    assert_eq!(
        terminal.backend().primary_image_commands,
        0,
        "no kitty bytes on the primary screen across a resize"
    );
    assert_eq!(
        terminal.backend().image_commands,
        0,
        "no kitty bytes at all while Minimal is the only screen"
    );
    assert!(!terminal.backend().has_orphan_markers());
}

fn first_graphics_frame() -> (
    dsh_build_tui::terminal::Terminal<MarkerBackend>,
    TimelineModel,
    TextArea,
    TextAreaState,
) {
    let mut model = running_model();
    model.set_whale_mode_for_test("graphics");
    model.set_turn_started_at_for_test(Some(
        std::time::Instant::now() + std::time::Duration::from_secs(60),
    ));
    let mut textarea = TextArea::new();
    textarea.set_text("hello");
    let mut state = TextAreaState::default();
    let mut terminal =
        dsh_build_tui::terminal::Terminal::new(MarkerBackend::new(TestBackend::new(80, 24)))
            .expect("marker terminal");
    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, false).expect("first frame");
    (terminal, model, textarea, state)
}

fn marker_positions(backend: &MarkerBackend) -> std::collections::HashSet<(Screen, u16, u16)> {
    backend.markers.keys().copied().collect()
}

#[test]
fn fullscreen_steady_frame_keeps_the_image_markers() {
    let (mut terminal, mut model, mut textarea, mut state) = first_graphics_frame();
    let placed = marker_positions(terminal.backend());
    assert!(!placed.is_empty(), "precondition: image placed");
    assert!(
        placed.iter().all(|(screen, _, _)| *screen == Screen::Alt),
        "the real render path places the image on the alternate screen"
    );
    assert_eq!(
        terminal.backend().primary_image_commands,
        0,
        "the primary screen receives no kitty bytes"
    );
    let commands_after_first = terminal.backend().image_commands;

    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, false)
        .expect("steady frame");
    assert_eq!(
        marker_positions(terminal.backend()),
        placed,
        "a steady Fullscreen frame keeps the image markers"
    );
    assert_eq!(
        terminal.backend().image_commands,
        commands_after_first,
        "a steady frame writes no placement/delete bytes"
    );
    assert_whale_surface(
        terminal.backend().inner.buffer(),
        composer_top(&model),
        2,
        " ",
    );
}

#[test]
fn fullscreen_focus_moves_and_restores_the_whale_without_leftover_markers() {
    let (mut terminal, mut model, mut textarea, mut state) = first_graphics_frame();
    let placed = marker_positions(terminal.backend());
    assert_eq!(placed.len(), 2);
    let original_top = composer_top(&model);
    assert!(model.bottom_bar_lines(80, false).is_empty());
    for (focus, top, hints) in [
        (FullscreenFocus::Timeline, original_top - 1, 1),
        (FullscreenFocus::Composer, original_top, 0),
    ] {
        model.fullscreen_mut().set_focus(focus);
        let before = terminal.backend().image_commands;
        render_frame(&mut terminal, &mut model, &mut textarea, &mut state, false)
            .expect("focus change");
        assert_eq!(model.bottom_bar_lines(80, false).len(), hints);
        assert_eq!(composer_top(&model), top);
        let expected = placed
            .iter()
            .map(|&(screen, x, y)| (screen, x, y - (original_top - top)))
            .collect();
        assert_eq!(
            marker_positions(terminal.backend()),
            expected,
            "old placement cleared"
        );
        assert!(!terminal.backend().has_orphan_markers());
        assert_eq!(terminal.backend().primary_image_commands, 0);
        assert_whale_surface(terminal.backend().inner.buffer(), top, 2, " ");
        let after = terminal.backend().image_commands;
        assert!(
            after > before,
            "geometry change moves the graphics placement"
        );
        render_frame(&mut terminal, &mut model, &mut textarea, &mut state, false)
            .expect("steady focus");
        assert_eq!(terminal.backend().image_commands, after);
        assert_eq!(marker_positions(terminal.backend()), expected);
    }
}

#[test]
fn catppuccin_whale_cuts_only_the_composer_border_stroke() {
    assert_graphics_whale_border_cut("catppuccin");
}

#[test]
fn nord_whale_cuts_only_the_composer_border_stroke() {
    assert_graphics_whale_border_cut("nord");
}

#[test]
fn terminal_theme_whale_cuts_only_the_composer_border_stroke() {
    assert_graphics_whale_border_cut("terminal");
}

fn assert_graphics_whale_border_cut(theme: &str) {
    let mut model = running_model();
    model.apply(&control("display_config", json!({ "theme": theme })));
    model.set_whale_mode_for_test("graphics");
    model.set_whale_graphics_cols_for_test(3);
    let mut textarea = TextArea::new();
    textarea.set_text("hello");
    let mut state = TextAreaState::default();
    let mut terminal =
        dsh_build_tui::terminal::Terminal::new(MarkerBackend::new(TestBackend::new(80, 24)))
            .expect("marker terminal");

    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, false).expect("first frame");
    let buf = terminal.backend().inner.buffer().clone();
    let top = composer_top(&model);
    let row = row_text(&buf, top);
    let chars: Vec<char> = row.chars().collect();
    assert_eq!(chars[0], '─', "the divider starts at the left edge: {row}");
    let region_bg = buf[(4, top)].bg;
    match (theme, color_support()) {
        ("terminal", _) | (_, ColorSupport::Mono) => {
            assert_eq!(region_bg, Color::Reset);
        }
        (_, ColorSupport::TrueColor) => assert!(matches!(region_bg, Color::Rgb(..))),
        (_, ColorSupport::Ansi256) => assert!(matches!(region_bg, Color::Indexed(_))),
        (_, ColorSupport::Ansi16) => {
            assert!(!matches!(
                region_bg,
                Color::Reset | Color::Rgb(..) | Color::Indexed(_)
            ));
        }
    }
    assert_whale_surface(&buf, top, 3, " ");
    assert!(
        row.contains('运') && row.contains('行') && row.contains('中'),
        "the running label still starts after the cut: {row:?}"
    );
    assert!(
        row.matches('─').count() > 10,
        "only the footprint is cut, not the border run: {row:?}"
    );
    assert!(
        !terminal.backend().has_orphan_markers(),
        "the cut must not orphan the image markers"
    );
}

fn assert_whale_surface(buf: &Buffer, top: u16, cols: u16, symbol: &str) {
    let adjacent = &buf[(1 + cols, top)];
    assert_eq!(adjacent.symbol(), "─");
    for x in 1..=cols {
        let cell = &buf[(x, top)];
        assert_eq!(cell.symbol(), symbol, "footprint at ({x}, {top})");
        assert_eq!(cell.bg, adjacent.bg, "footprint background at ({x}, {top})");
        if symbol == " " {
            assert_eq!(cell.fg, Color::Reset);
            assert!(cell.modifier.is_empty());
        }
    }
}

#[test]
fn graphics_whale_replays_the_same_placement_after_a_theme_change() {
    let mut model = running_model();
    model.set_whale_mode_for_test("graphics");
    // Keep the animation index at zero while changing themes.
    model.set_turn_started_at_for_test(Some(
        std::time::Instant::now() + std::time::Duration::from_secs(60),
    ));
    let mut textarea = TextArea::new();
    textarea.set_text("hello");
    let mut state = TextAreaState::default();
    let mut terminal =
        dsh_build_tui::terminal::Terminal::new(MarkerBackend::new(TestBackend::new(80, 24)))
            .expect("marker terminal");

    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, false).expect("first frame");
    let top = composer_top(&model);
    let markers = terminal.backend().markers.clone();
    assert_eq!(markers.len(), 2);
    let commands = terminal.backend().image_commands;
    let old_bg = terminal.backend().inner.buffer()[(3, top)].bg;
    let cursor = terminal.backend().cursor;

    model.apply(&control("display_config", json!({ "theme": "nord" })));
    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, false).expect("new theme");
    let buf = terminal.backend().inner.buffer();
    if matches!(
        color_support(),
        ColorSupport::TrueColor | ColorSupport::Ansi256
    ) {
        assert_ne!(buf[(3, top)].bg, old_bg);
    }
    assert_eq!(composer_top(&model), top);
    assert_whale_surface(buf, top, 2, " ");
    assert_eq!(
        terminal.backend().image_commands,
        commands + 2,
        "one delete and one replacement"
    );
    assert_eq!(
        terminal.backend().markers,
        markers,
        "same image ID and footprint"
    );
    assert_eq!(terminal.backend().cursor, cursor);
    assert!(!terminal.backend().has_orphan_markers());
}

#[test]
fn graphics_whale_restores_its_surface_when_a_theme_write_is_rejected() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use dsh_build_tui::tui::handle_settings_picker_key;

    let mut model = running_model();
    model.set_whale_mode_for_test("graphics");
    let mut textarea = TextArea::new();
    textarea.set_text("hello");
    let mut state = TextAreaState::default();
    let mut terminal =
        dsh_build_tui::terminal::Terminal::new(MarkerBackend::new(TestBackend::new(80, 24)))
            .expect("marker terminal");

    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, false).expect("first frame");
    let original_top = composer_top(&model);
    let original_bg = terminal.backend().inner.buffer()[(3, original_top)].bg;
    let original_cursor = terminal.backend().cursor;
    model.apply(&control(
        "settings_picker",
        json!({ "fields": [
            { "id": "theme", "label": "Theme", "kind": "enum", "value": "catppuccin",
              "options": [
                  { "id": "catppuccin", "label": "Catppuccin" },
                  { "id": "terminal", "label": "Terminal" }
              ] }
        ] }),
    ));
    assert!(model.settings_picker_open());
    let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
    let save = handle_settings_picker_key(&key(KeyCode::Right), &mut model)
        .pop()
        .unwrap();
    assert_eq!(save.r#type, "config-save");
    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, false).expect("preview");
    let buf = terminal.backend().inner.buffer();
    assert_eq!(
        buf[(0, 0)].bg,
        Color::Reset,
        "the pending write previews Terminal"
    );
    assert!(terminal.backend().markers.is_empty());
    assert!(terminal.backend().images.is_empty());
    assert_ne!(
        buf[(1, original_top)].symbol(),
        " ",
        "the old footprint was repainted"
    );

    model.apply(&control("settings_picker", json!({
        "projection": true,
        "revision": 2,
        "fields": [{ "id": "theme", "label": "Theme", "kind": "enum", "value": "catppuccin",
            "options": [{"id": "catppuccin", "label": "Catppuccin"}, {"id": "terminal", "label": "Terminal"}]
        }]
    })));
    model.apply(&control(
        "config_save_result",
        json!({"requestId":save.request_id, "sessionId": save.session_id, "generation": save.generation, "outcome":"error","text":"Fixture write rejected"}),
    ));
    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, false).expect("rejection");
    assert_eq!(terminal.backend().inner.buffer()[(0, 0)].bg, original_bg);
    assert!(handle_settings_picker_key(&key(KeyCode::Esc), &mut model).is_empty());
    assert!(!model.settings_picker_open());
    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, false)
        .expect("close after rejection");
    let buf = terminal.backend().inner.buffer();
    assert_eq!(composer_top(&model), original_top);
    assert_eq!(buf[(3, original_top)].bg, original_bg);
    assert_whale_surface(buf, original_top, 2, " ");
    assert_eq!(terminal.backend().markers.len(), 2);
    assert!(!terminal.backend().has_orphan_markers());
    assert_eq!(terminal.backend().cursor, original_cursor);
}

#[test]
fn graphics_whale_border_cut_survives_animation_and_resize_and_restores_on_hide() {
    let mut model = running_model();
    model.set_whale_mode_for_test("graphics");
    model.set_whale_graphics_cols_for_test(3);
    model.set_turn_started_at_for_test(Some(
        std::time::Instant::now() - std::time::Duration::from_millis(200),
    ));
    let mut textarea = TextArea::new();
    textarea.set_text("hello");
    let mut state = TextAreaState::default();
    let mut terminal = dsh_build_tui::terminal::Terminal::new(
        MarkerBackend::new(TestBackend::new(100, 30)).with_reported_size(80, 24),
    )
    .expect("marker terminal");

    let assert_cut = |terminal: &dsh_build_tui::terminal::Terminal<MarkerBackend>,
                      model: &TimelineModel| {
        let buf = terminal.backend().inner.buffer();
        let top = composer_top(model);
        let row = row_text(buf, top);
        assert_whale_surface(buf, top, 3, " ");
        assert!(row.contains('运'), "label stays after the cut: {row:?}");
        let markers = &terminal.backend().markers;
        assert_eq!(markers.len(), 3);
        assert!((1..=3).all(|x| markers.contains_key(&(Screen::Alt, x, top))));
        assert!(!terminal.backend().has_orphan_markers());
    };

    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, false).expect("frame 0");
    assert_cut(&terminal, &model);
    let first_markers = terminal.backend().markers.clone();

    // Next animation frame: the image is re-placed over the same cut.
    model.set_turn_started_at_for_test(Some(
        std::time::Instant::now() - std::time::Duration::from_millis(500),
    ));
    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, false)
        .expect("animated frame");
    assert_cut(&terminal, &model);
    assert_ne!(
        terminal.backend().markers,
        first_markers,
        "the animation frame changed the placed image"
    );

    // Resize: the footprint moves/reflows, the new border row is cut and no
    // old marker is stranded.
    terminal.backend_mut().size = (100, 30);
    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, false)
        .expect("resized frame");
    assert_cut(&terminal, &model);

    // Turn end hides the image; the real border stays restored.
    model.apply(&ev(
        2,
        "turn",
        json!({ "turn": 1, "reason": { "kind": "completed" } }),
    ));
    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, false).expect("idle frame");
    let buf = terminal.backend().inner.buffer().clone();
    let row = row_text(&buf, composer_top(&model));
    assert!(
        row.chars().skip(1).take(3).all(|c| c == '─'),
        "hiding the image restores the border: {row:?}"
    );
    assert_whale_surface(&buf, composer_top(&model), 3, "─");
    assert!(terminal.backend().markers.is_empty());
    assert!(terminal.backend().images.is_empty());

    // Returning to the primary/Minimal screen while the turn is still running
    // discards the alt screen (and the cut existed only there); the character
    // channel owns the border again with no image markers.
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, false)
        .expect("minimal return frame");
    assert!(terminal.backend().markers.is_empty());
    assert_eq!(terminal.backend().primary_marker_count(), 0);
}

#[test]
fn minimal_character_whale_keeps_the_border_text_and_never_cuts_it() {
    let mut model = running_model();
    model.set_whale_mode_for_test("graphics");
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    let mut textarea = TextArea::new();
    textarea.set_text("hello");
    let mut state = TextAreaState::default();
    let mut terminal = dsh_build_tui::terminal::Terminal::with_options(
        MarkerBackend::new(TestBackend::new(80, 24)).with_reported_size(80, 24),
        TerminalOptions {
            viewport: Viewport::Inline(1),
        },
    )
    .expect("inline terminal");
    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, false)
        .expect("minimal frame");
    let buf = terminal.backend().inner.buffer().clone();
    let row = row_text(&buf, composer_top(&model));
    assert!(row.contains('⋅'), "character channel dot: {row:?}");
    assert!(
        row.matches('─').count() > 10,
        "Minimal keeps the ordinary border and only replaces its one dot cell: {row:?}"
    );
    assert!(terminal.backend().markers.is_empty());
}
