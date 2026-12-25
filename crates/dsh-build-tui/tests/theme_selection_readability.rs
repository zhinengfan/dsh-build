//! Selected-row readability on the one fixed product surface: the DeepSeek
//! blue band. The below is the reason this file exists: the old
//! `is_selection_muted_at` path only remapped muted roles, so semantic ANSI
//! spans (error/system/assistant/warning) could sit below 4.5:1 on the fixed
//! blue. These tests drive real frames and resolve every visible selected
//! foreground through the product seam.
//!
//! Non-selected body/background cells are asserted structurally (Reset/named
//! ANSI only): their real contrast belongs to the user's terminal profile, so
//! no fabricated `bg_base` reading is used.

use std::io::{self, Write};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::backend::{Backend, ClearType, WindowSize};
use ratatui::buffer::{Buffer, Cell};
use ratatui::layout::{Position, Rect, Size};
use ratatui::style::Color;
use ratatui::{TerminalOptions, Viewport};
use serde_json::json;

use dsh_build_tui::dto::PresentationEvent;
use dsh_build_tui::terminal::Terminal;
use dsh_build_tui::theme::{self, ColorSupport};
use dsh_build_tui::tui::{TimelineModel, handle_key, render_frame};

struct FrameBackend {
    buf: Buffer,
}

impl FrameBackend {
    fn new(width: u16, height: u16) -> Self {
        Self {
            buf: Buffer::empty(Rect::new(0, 0, width, height)),
        }
    }

    fn row_text(&self, y: u16) -> String {
        (0..self.buf.area.width)
            .map(|x| self.buf[(x, y)].symbol())
            .collect()
    }
}

impl Backend for FrameBackend {
    type Error = std::io::Error;

    fn draw<'a, I>(&mut self, content: I) -> io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        for (x, y, cell) in content {
            if x < self.buf.area.width && y < self.buf.area.height {
                self.buf[(x, y)] = cell.clone();
            }
        }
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
    fn clear_region(&mut self, _ct: ClearType) -> io::Result<()> {
        Ok(())
    }
    fn size(&self) -> io::Result<Size> {
        Ok(Size::new(self.buf.area.width, self.buf.area.height))
    }
    fn window_size(&mut self) -> io::Result<WindowSize> {
        Ok(WindowSize {
            columns_rows: Size::new(self.buf.area.width, self.buf.area.height),
            pixels: Size::new(0, 0),
        })
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }

    #[cfg(feature = "scrolling-regions")]
    fn scroll_region_up(&mut self, _region: std::ops::Range<u16>, _n: u16) -> std::io::Result<()> {
        Err(std::io::ErrorKind::Unsupported.into())
    }

    #[cfg(feature = "scrolling-regions")]
    fn scroll_region_down(
        &mut self,
        _region: std::ops::Range<u16>,
        _n: u16,
    ) -> std::io::Result<()> {
        Err(std::io::ErrorKind::Unsupported.into())
    }
}

impl Write for FrameBackend {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn ev(seq: u32, kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn control(kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(u32::MAX, kind, payload).with_control(true)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn render(model: &mut TimelineModel) -> Terminal<FrameBackend> {
    let backend = FrameBackend::new(120, 32);
    let mut terminal = Terminal::with_options(
        backend,
        TerminalOptions {
            viewport: Viewport::Fullscreen,
        },
    )
    .expect("terminal");
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    let mut state = xai_ratatui_textarea::TextAreaState::default();
    render_frame(&mut terminal, model, &mut textarea, &mut state, true).expect("frame");
    terminal
}

/// A timeline with markdown semantics and a failed tool, so selected rows can
/// exercise inline-code, link and error accents.
fn rich_history() -> TimelineModel {
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "user_message", json!({ "content": "question" })));
    model.apply(&ev(
        2,
        "assistant_message",
        json!({ "content": "ASSIST\n\nBefore `CODE_SAMPLE` and [LINK_SAMPLE](https://example.com)." }),
    ));
    model.apply(&ev(
        3,
        "tool_call",
        json!({
            "turn": 1, "step": 1, "callId": "c1", "name": "run",
            "arguments": "{}", "view": { "card": "terminal", "title": "E_TOOL_SAMPLE" }
        }),
    ));
    model.apply(&ev(
        4,
        "tool_result",
        json!({
            "turn": 1, "step": 1, "callId": "c1", "name": "run",
            "isError": true, "error": true,
            "view": { "card": "terminal", "title": "E_TOOL_SAMPLE", "output": "boom" }
        }),
    ));
    model
}

fn indexed_rgb(index: u8) -> (u8, u8, u8) {
    let steps = [0u8, 95, 135, 175, 215, 255];
    if index >= 232 {
        let v = 8 + (index - 232) * 10;
        (v, v, v)
    } else if index >= 16 {
        let i = index - 16;
        (
            steps[(i / 36) as usize],
            steps[((i / 6) % 6) as usize],
            steps[(i % 6) as usize],
        )
    } else {
        panic!("unexpected ANSI-16 index {index}");
    }
}

fn rgb(color: Color) -> (u8, u8, u8) {
    match color {
        Color::Rgb(r, g, b) => (r, g, b),
        Color::Indexed(n) => indexed_rgb(n),
        other => panic!("expected RGB/indexed, got {other:?}"),
    }
}

fn linear(channel: u8) -> f64 {
    let c = channel as f64 / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn luminance((r, g, b): (u8, u8, u8)) -> f64 {
    0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
}

fn contrast(a: Color, b: Color) -> f64 {
    let (a, b) = (luminance(rgb(a)), luminance(rgb(b)));
    let (hi, lo) = if a >= b { (a, b) } else { (b, a) };
    (hi + 0.05) / (lo + 0.05)
}

/// Every selected band row in a real frame (a selected timeline node can
/// occupy several physical rows).
fn selected_bands(terminal: &Terminal<FrameBackend>) -> Vec<(u16, String)> {
    let backend = terminal.backend();
    let band = theme::selection_row_bg();
    (0..backend.buf.area.height)
        .filter_map(|y| {
            let row = &backend.buf;
            if (0..row.area.width).all(|x| row[(x, y)].bg != band) {
                return None;
            }
            Some((y, backend.row_text(y)))
        })
        .collect()
}

fn assert_band_cells(terminal: &Terminal<FrameBackend>, y: u16) {
    let backend = terminal.backend();
    let band = theme::selection_row_bg();
    let level = theme::color_support();
    for x in 0..backend.buf.area.width {
        let cell = &backend.buf[(x, y)];
        // The prompt arrow and other chrome are filtered by the caller; here
        // every painted cell on the band must have a resolved foreground.
        if cell.symbol().trim().is_empty()
            || cell.symbol() == "▏"
            || cell.symbol().chars().any(|c| "│╭╮╰╯─".contains(c))
        {
            continue;
        }
        let fg = cell.fg;
        assert_ne!(
            fg,
            Color::Reset,
            "band cell ({x},{y}) inherits the terminal foreground: {cell:?}"
        );
        assert!(
            theme::is_selection_foreground(fg),
            "band cell ({x},{y}) bypasses the selected-role seam: {fg:?} {cell:?}"
        );
        assert_ne!(fg, band, "band cell ({x},{y}) collapses into its fill");
        if matches!(level, ColorSupport::TrueColor | ColorSupport::Ansi256) {
            let ratio = contrast(fg, band);
            assert!(
                ratio >= 4.5,
                "band cell ({x},{y}) {fg:?} is {ratio:.2} < 4.5 on {band:?}"
            );
        }
    }
}

#[test]
fn selected_timeline_semantics_keep_a_readable_foreground() {
    let shared = dsh_build_tui::SharedState::new();
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    let mut model = rich_history();
    handle_key(&key(KeyCode::Tab), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Right), &shared, &mut textarea, &mut model);

    let terminal = render(&mut model);
    let bands = selected_bands(&terminal);
    assert!(!bands.is_empty(), "failed tool row is selected");
    assert!(
        bands.iter().any(|(_, text)| text.contains("E_TOOL_SAMPLE")),
        "selected tool row: {bands:?}"
    );
    for (y, _) in &bands {
        assert_band_cells(&terminal, *y);
    }
    let level = theme::color_support();
    let error = theme::selection_fg_at(level, Some(theme::palette().accent_error));
    let backend = terminal.backend();
    assert!(
        bands.iter().any(|(y, _)| {
            (0..backend.buf.area.width).any(|x| backend.buf[(x, *y)].fg == error)
        }),
        "failed tool keeps its error accent through the selected variant"
    );

    handle_key(&key(KeyCode::Up), &shared, &mut textarea, &mut model);
    let terminal = render(&mut model);
    let bands = selected_bands(&terminal);
    assert!(!bands.is_empty(), "assistant row is selected");
    assert!(
        bands
            .iter()
            .any(|(_, text)| { text.contains("CODE_SAMPLE") || text.contains("LINK_SAMPLE") }),
        "selected assistant rows: {bands:?}"
    );
    for (y, _) in &bands {
        assert_band_cells(&terminal, *y);
    }
    let p = theme::palette();
    let code = theme::selection_fg_at(level, Some(p.md_code));
    let link = theme::selection_fg_at(level, Some(p.link_fg));
    let backend = terminal.backend();
    let saw_semantic = bands.iter().any(|(y, _)| {
        (0..backend.buf.area.width)
            .any(|x| matches!(backend.buf[(x, *y)].fg, fg if fg == code || fg == link))
    });
    assert!(
        saw_semantic,
        "markdown semantic spans survive the selected mapping: {bands:?}"
    );
}

#[test]
fn selected_viewer_semantics_resolve_on_the_blue_band() {
    let mut model = TimelineModel::new();
    model.apply(&ev(
        1,
        "assistant_message",
        json!({ "content": "Before `CODE_SAMPLE` and [LINK_SAMPLE](https://example.com)." }),
    ));
    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().open_viewer();
    model.fullscreen_mut().handle_key(&key(KeyCode::Char('v')));
    let terminal = render(&mut model);
    let bands = selected_bands(&terminal);
    assert!(!bands.is_empty(), "viewer selection paints a band");
    assert!(
        bands
            .iter()
            .any(|(_, text)| { text.contains("CODE_SAMPLE") || text.contains("LINK_SAMPLE") }),
        "viewer selected body: {bands:?}"
    );
    for (y, _) in &bands {
        assert_band_cells(&terminal, *y);
    }
    let level = theme::color_support();
    let p = theme::palette();
    let code = theme::selection_fg_at(level, Some(p.md_code));
    let link = theme::selection_fg_at(level, Some(p.link_fg));
    let backend = terminal.backend();
    assert!(
        bands.iter().any(|(y, _)| {
            (0..backend.buf.area.width)
                .any(|x| matches!(backend.buf[(x, *y)].fg, fg if fg == code || fg == link))
        }),
        "viewer semantic spans keep readable selected variants"
    );
}

#[test]
fn selected_permission_danger_keeps_the_warning_role_readable() {
    let mut model = TimelineModel::new();
    model.apply(&control(
        "permission_picker",
        json!({
            "revision": 3,
            "currentValue": "danger-full-access",
            "options": [
                { "value": "read-only", "name": "Read-only", "sandbox": "read-only" },
                { "value": "workspace-write", "name": "Workspace Write", "sandbox": "workspace-write" },
                { "value": "danger-full-access", "name": "Danger", "sandbox": "danger-full-access" }
            ]
        }),
    ));
    // The timeline has no node yet; the picker still renders over the frame.
    let terminal = render(&mut model);
    let bands = selected_bands(&terminal);
    assert!(!bands.is_empty(), "danger option is selected");
    assert!(
        bands.iter().any(|(_, text)| text.contains('!')),
        "selected permission row: {bands:?}"
    );
    for (y, _) in &bands {
        assert_band_cells(&terminal, *y);
    }
    let warning = theme::selection_fg_at(theme::color_support(), Some(theme::palette().warning));
    let backend = terminal.backend();
    assert!(
        bands.iter().any(|(y, _)| {
            (0..backend.buf.area.width).any(|x| backend.buf[(x, *y)].fg == warning)
        }),
        "danger keeps the warning role through the selected variant"
    );
}

/// Non-selected body/background cells must be terminal-owned; no fabricated
/// app background can be used to claim a contrast reading.
#[test]
fn unselected_body_does_not_use_the_selection_fill() {
    let mut model = rich_history();
    let terminal = render(&mut model);
    let backend = terminal.backend();
    let y = (0..backend.buf.area.height)
        .find(|y| backend.row_text(*y).contains("ASSIST"))
        .expect("assistant body row");
    for x in 0..backend.buf.area.width {
        let cell = &backend.buf[(x, y)];
        assert_eq!(
            cell.bg,
            theme::palette().bg_base,
            "body uses the theme canvas"
        );
        assert!(cell.fg == Color::Reset || cell.fg == theme::palette().md_text);
    }
}
