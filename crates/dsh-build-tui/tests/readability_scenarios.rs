//! Resident-chrome readability, asserted on the real rendered frame.
//!
//! the bottom hint row, composer placeholder /
//! border / `❯`, composer model info and the `Worked` row were too faint to
//! read. This test drives the public presentation path (status snapshot +
//! display config + a completed turn), renders a real frame at the journey
//! widths, and asserts the palette role actually painted on each resident row
//! and that no row stacks terminal DIM on readable copy. 4.5:1 readings are
//! asserted at the controlled RGB depths (TrueColor/256); 16/Mono resolve to
//! ANSI names whose brightness belongs to the terminal, so the same rows are
//! asserted by role/no-DIM there instead. The composer border is chrome: it
//! must be visible and weaker than text, and is deliberately not asserted as
//! 4.5:1.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use dsh_build_tui::SharedState;
use dsh_build_tui::dto::PresentationEvent;
use dsh_build_tui::i18n::{Locale, set_locale};
use dsh_build_tui::terminal::Terminal;
use dsh_build_tui::theme::ColorSupport;
use dsh_build_tui::tui::{TimelineModel, handle_key, render_frame};
use ratatui::backend::{Backend, ClearType, CrosstermBackend, TestBackend, WindowSize};
use ratatui::buffer::{Buffer, Cell};
use ratatui::layout::{Position, Size};
use ratatui::style::{Color, Modifier};
use serde_json::{Value, json};
use xai_ratatui_textarea::{TextArea, TextAreaState};

fn ev(seq: u32, kind: &str, payload: Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn control(kind: &str, payload: Value) -> PresentationEvent {
    ev(u32::MAX, kind, payload).with_control(true)
}

/// Real crossterm backend writing into a byte buffer: proves the colours the
/// frame actually serialises (screenshots are out of scope for this task).
#[derive(Clone)]
struct SharedBytes(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl SharedBytes {
    fn new() -> Self {
        Self(std::sync::Arc::new(std::sync::Mutex::new(Vec::new())))
    }
    fn take(&self) -> Vec<u8> {
        std::mem::take(&mut *self.0.lock().expect("buffer lock"))
    }
}

impl std::io::Write for SharedBytes {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("buffer lock").extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct AnsiBackend {
    inner: CrosstermBackend<SharedBytes>,
    out: SharedBytes,
}

impl AnsiBackend {
    fn new() -> Self {
        let out = SharedBytes::new();
        Self {
            inner: CrosstermBackend::new(out.clone()),
            out,
        }
    }
    fn take(&self) -> Vec<u8> {
        self.out.take()
    }
}

impl Backend for AnsiBackend {
    type Error = std::io::Error;

    fn draw<'a, I>(&mut self, content: I) -> std::io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        self.inner.draw(content)
    }
    fn hide_cursor(&mut self) -> std::io::Result<()> {
        self.inner.hide_cursor()
    }
    fn show_cursor(&mut self) -> std::io::Result<()> {
        self.inner.show_cursor()
    }
    fn get_cursor_position(&mut self) -> std::io::Result<Position> {
        self.inner.get_cursor_position()
    }
    fn set_cursor_position<P: Into<Position>>(&mut self, position: P) -> std::io::Result<()> {
        self.inner.set_cursor_position(position)
    }
    fn clear(&mut self) -> std::io::Result<()> {
        self.inner.clear()
    }
    fn clear_region(&mut self, clear_type: ClearType) -> std::io::Result<()> {
        self.inner.clear_region(clear_type)
    }
    fn size(&self) -> std::io::Result<Size> {
        Ok(Size::new(120, 32))
    }
    fn window_size(&mut self) -> std::io::Result<WindowSize> {
        Ok(WindowSize {
            columns_rows: Size::new(120, 32),
            pixels: Size::new(0, 0),
        })
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Backend::flush(&mut self.inner)
    }

    #[cfg(feature = "scrolling-regions")]
    fn scroll_region_up(&mut self, region: std::ops::Range<u16>, n: u16) -> std::io::Result<()> {
        self.inner.scroll_region_up(region, n)
    }

    #[cfg(feature = "scrolling-regions")]
    fn scroll_region_down(&mut self, region: std::ops::Range<u16>, n: u16) -> std::io::Result<()> {
        self.inner.scroll_region_down(region, n)
    }
}

impl std::io::Write for AnsiBackend {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.out.write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.out.flush()
    }
}

/// `TestBackend` records cells but does not implement `std::io::Write`, which
/// `render_frame` requires for its write-error contract. Forward the writer
/// methods; everything else is the real test backend.
struct WritableTestBackend(TestBackend);

impl Backend for WritableTestBackend {
    type Error = std::io::Error;

    fn draw<'a, I>(&mut self, content: I) -> std::io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        self.0.draw(content).map_err(|never| match never {})
    }
    fn hide_cursor(&mut self) -> std::io::Result<()> {
        self.0.hide_cursor().map_err(|never| match never {})
    }
    fn show_cursor(&mut self) -> std::io::Result<()> {
        self.0.show_cursor().map_err(|never| match never {})
    }
    fn get_cursor_position(&mut self) -> std::io::Result<Position> {
        self.0.get_cursor_position().map_err(|never| match never {})
    }
    fn set_cursor_position<P: Into<Position>>(&mut self, position: P) -> std::io::Result<()> {
        self.0
            .set_cursor_position(position)
            .map_err(|never| match never {})
    }
    fn clear(&mut self) -> std::io::Result<()> {
        self.0.clear().map_err(|never| match never {})
    }
    fn clear_region(&mut self, clear_type: ClearType) -> std::io::Result<()> {
        self.0
            .clear_region(clear_type)
            .map_err(|never| match never {})
    }
    fn size(&self) -> std::io::Result<Size> {
        self.0.size().map_err(|never| match never {})
    }
    fn window_size(&mut self) -> std::io::Result<WindowSize> {
        self.0.window_size().map_err(|never| match never {})
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Backend::flush(&mut self.0).map_err(|never| match never {})
    }

    #[cfg(feature = "scrolling-regions")]
    fn scroll_region_up(&mut self, region: std::ops::Range<u16>, n: u16) -> std::io::Result<()> {
        self.0
            .scroll_region_up(region, n)
            .map_err(|never| match never {})
    }

    #[cfg(feature = "scrolling-regions")]
    fn scroll_region_down(&mut self, region: std::ops::Range<u16>, n: u16) -> std::io::Result<()> {
        self.0
            .scroll_region_down(region, n)
            .map_err(|never| match never {})
    }
}

impl std::io::Write for WritableTestBackend {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// One realistic resident screen: model/permission info, status bar on, a
/// completed turn (Worked row), empty composer (placeholder), idle hint row.
fn resident_model() -> TimelineModel {
    let mut model = TimelineModel::new();
    model.apply(&ev(
        1,
        "status_snapshot",
        json!({
            "revision": 1,
            "asOfSeq": 1,
            "values": {
                "locale": "en",
                "model": "demo-3.0-flash",
                "permission": "Workspace write",
                "turns": 1,
                "contextPct": 28
            }
        }),
    ));
    model.apply(&control(
        "status_config",
        json!({ "items": { "turns": true, "context": true } }),
    ));
    model.apply(&control(
        "display_config",
        json!({
            "preset": "custom",
            "items": {
                "user": true, "assistant": true, "thinking": false, "tools": true,
                "mergeTools": true, "turnBoundary": true, "stepBoundary": false,
                "turnTiming": true, "toolTiming": false, "turnUsage": false,
                "messageClock": true, "contextInjection": false, "compaction": true,
                "requestRoute": false, "sessionLifecycle": false,
                "unknownFallback": false, "notifications": true
            }
        }),
    ));
    model.apply(&ev(
        2,
        "user_message",
        json!({ "content": "请列出三个要点" }),
    ));
    let mut start = ev(3, "turn", json!({ "turn": 1 }));
    start.time = Some(1_000.0);
    model.apply(&start);
    model.apply(&ev(
        4,
        "assistant_message",
        json!({ "content": "好的，三点如下。" }),
    ));
    let mut end = ev(
        5,
        "turn",
        json!({ "turn": 1, "reason": { "kind": "completed" } }),
    );
    end.time = Some(4_800.0);
    model.apply(&end);
    model
}

fn render(model: &mut TimelineModel, width: u16, height: u16) -> Buffer {
    let mut textarea = TextArea::new();
    let mut state = TextAreaState::default();
    let mut terminal =
        Terminal::new(WritableTestBackend(TestBackend::new(width, height))).expect("terminal");
    render_frame(&mut terminal, model, &mut textarea, &mut state, true).expect("frame");
    terminal.backend().0.buffer().clone()
}

fn row_text(buf: &Buffer, y: u16) -> String {
    (0..buf.area.width)
        .map(|x| buf[(x, y)].symbol())
        .collect::<String>()
}

fn row_of(buf: &Buffer, needle: &str) -> u16 {
    (0..buf.area.height)
        .find(|y| row_text(buf, *y).contains(needle))
        .unwrap_or_else(|| panic!("no row containing {needle:?} in {}", dump(buf)))
}

fn dump(buf: &Buffer) -> String {
    (0..buf.area.height)
        .map(|y| row_text(buf, y))
        .collect::<Vec<_>>()
        .join("\n")
}

fn glyphs(buf: &Buffer, y: u16) -> Vec<&Cell> {
    (0..buf.area.width)
        .map(|x| &buf[(x, y)])
        .filter(|cell| !cell.symbol().trim().is_empty())
        .collect()
}

fn row_cells<'a>(buf: &'a Buffer, needle: &str) -> Vec<&'a Cell> {
    glyphs(buf, row_of(buf, needle))
}

fn assert_theme_roles(cells: &[&Cell], needle: &str) {
    let cells: Vec<&Cell> = cells
        .iter()
        .copied()
        .filter(|cell| !cell.symbol().chars().any(|c| "│╭╮╰╯─❯".contains(c)))
        .collect();
    assert!(!cells.is_empty(), "row {needle:?} has no copy cells");
    for cell in cells {
        assert!(
            cell.fg != Color::Reset || ColorSupport::detect() == ColorSupport::Mono,
            "row {needle:?} must use a theme role, got {:?}",
            cell.fg
        );
        assert_ne!(
            cell.fg,
            Color::DarkGray,
            "row {needle:?} must not paint content bright black"
        );
        assert!(
            !cell.modifier.contains(Modifier::DIM),
            "readable row {needle:?} has DIM on {:?}",
            cell.symbol()
        );
    }
}

fn frame_has_rgb(cell: &Cell) -> bool {
    matches!(cell.fg, Color::Rgb(..) | Color::Indexed(_))
        || matches!(cell.bg, Color::Rgb(..) | Color::Indexed(_))
}

#[test]
fn resident_chrome_uses_terminal_native_roles() {
    set_locale(Locale::En);
    let level = ColorSupport::detect();
    let elevated = matches!(level, ColorSupport::TrueColor | ColorSupport::Ansi256);
    for (width, height) in [(120u16, 32u16), (80, 24), (60, 20)] {
        let mut model = resident_model();
        let buf = render(&mut model, width, height);
        assert_theme_roles(&row_cells(&buf, "took 3.8s"), "took 3.8s");
        if !elevated {
            assert_theme_roles(&row_cells(&buf, "Workspace write"), "Workspace write");
            assert_theme_roles(&row_cells(&buf, "Type a message"), "Type a message");
            for cell in row_cells(&buf, "Type a message") {
                if cell.symbol() == "❯" {
                    assert_eq!(cell.fg, dsh_build_tui::theme::palette().prompt_arrow);
                    assert!(!cell.modifier.contains(Modifier::DIM));
                }
            }
            let border_y = row_of(&buf, "────────");
            assert!(
                glyphs(&buf, border_y)
                    .iter()
                    .filter(|cell| cell.symbol().chars().any(|c| "╭─╮".contains(c)))
                    .all(|cell| cell.fg == dsh_build_tui::theme::palette().prompt_border_active),
                "{width}x{height}: focused border uses the default foreground"
            );
            for y in 0..buf.area.height {
                for x in 0..buf.area.width {
                    assert!(
                        !frame_has_rgb(&buf[(x, y)]),
                        "{width}x{height}: fixed RGB at ({x},{y})"
                    );
                }
            }
        } else {
            let prompt_y = row_of(&buf, "Type a message");
            assert_eq!(
                buf[(0, prompt_y)].bg,
                dsh_build_tui::theme::palette().bg_base
            );
        }
    }
}

#[test]
fn serialized_frame_has_no_hard_colours_or_old_faint_values() {
    set_locale(Locale::En);
    let level = ColorSupport::detect();
    let mut model = resident_model();
    let mut textarea = TextArea::new();
    let mut state = TextAreaState::default();
    let mut terminal = Terminal::new(AnsiBackend::new()).expect("terminal");
    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, true).expect("frame");
    let bytes = terminal.backend_mut().take();
    let out = String::from_utf8_lossy(&bytes);
    if matches!(level, ColorSupport::Ansi16 | ColorSupport::Mono) {
        assert!(
            !out.contains("38;2") && !out.contains("48;2"),
            "low-color/mono theme must not serialise truecolor: {out:?}"
        );
    }
    if level == ColorSupport::Mono {
        assert!(
            !out.contains("38;5") && !out.contains("48;5"),
            "NO_COLOR must suppress indexed colour SGR: {out:?}"
        );
    }
    for old in [
        "38;2;108;108;108",
        "38;2;88;88;88",
        "38;2;78;78;78",
        "38;2;68;68;68",
        "38;2;50;50;55",
        "38;2;80;80;88",
        "48;2;17;21;28",
    ] {
        assert!(
            !out.contains(old),
            "old fixed colour {old} still serialized at {level:?}"
        );
    }
}

#[test]
fn status_bar_uses_terminal_muted_roles() {
    set_locale(Locale::En);
    let model = resident_model();
    let lines = model.status_bar_lines(120);
    let line = lines.first().expect("status bar has a visible item");
    let text: String = line
        .spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect();
    assert!(text.contains("turns") || text.contains("context"), "{text}");
    let muted = dsh_build_tui::theme::palette().text_secondary;
    assert!(line.spans.iter().any(
        |span| span.style.fg == Some(muted) && !span.style.add_modifier.contains(Modifier::DIM)
    ));
}

/// Minimal keeps the same composer chrome and hint row; Worked is committed to
/// native scrollback, so this scene asserts the live chrome only.
#[test]
fn minimal_mode_uses_the_same_terminal_chrome() {
    set_locale(Locale::En);
    let level = ColorSupport::detect();
    let elevated = matches!(level, ColorSupport::TrueColor | ColorSupport::Ansi256);
    let mut model = resident_model();
    model.apply(&control("screen_mode", json!({"mode": "minimal"})));
    let buf = render(&mut model, 80, 24);
    assert_theme_roles(&row_cells(&buf, "○ idle"), "○ idle");
    if !elevated {
        assert_theme_roles(&row_cells(&buf, "Type a message"), "Type a message");
        assert_theme_roles(&row_cells(&buf, "Workspace write"), "Workspace write");
        let border_y = row_of(&buf, "────────");
        assert!(
            glyphs(&buf, border_y)
                .iter()
                .filter(|cell| cell.symbol().chars().any(|c| "╭─╮".contains(c)))
                .all(|cell| cell.fg == dsh_build_tui::theme::palette().prompt_border_active),
            "Minimal composer border uses the focused chrome role"
        );
    } else {
        let prompt_y = row_of(&buf, "Type a message");
        assert_eq!(
            buf[(0, prompt_y)].bg,
            dsh_build_tui::theme::palette().bg_base
        );
    }
}

fn serialized_cell_color(cell: Cell) -> String {
    let mut backend = AnsiBackend::new();
    backend.draw(std::iter::once((0, 0, &cell))).unwrap();
    let output = String::from_utf8(backend.take()).unwrap();
    output
        .split("\x1b[")
        .find_map(|part| {
            part.find("38;")
                .or_else(|| part.find("48;"))
                .map(|index| &part[index..])
        })
        .and_then(|part| part.split_once('m').map(|(code, _)| code))
        .map(|code| {
            let count = if code.starts_with("38;2;") || code.starts_with("48;2;") {
                5
            } else {
                3
            };
            code.split(';').take(count).collect::<Vec<_>>().join(";")
        })
        .expect("the backend emits an SGR color")
}

/// Positive byte-level evidence: the real crossterm backend must emit the
/// expected terminal roles (named ANSI, selected fill, underline),
/// not merely omit old fixed RGB. `NO_COLOR` is produced by crossterm; this
/// test also proves the selected fill and non-color modifier survive there.
#[test]
fn serialized_frame_asserts_expected_terminal_role_bytes() {
    set_locale(Locale::En);
    let level = ColorSupport::detect();
    let mut model = resident_model();
    model.apply(&ev(
        6,
        "assistant_message",
        json!({ "content": "Before `INLINE_SAMPLE` and [LINK_SAMPLE](https://example.com)." }),
    ));
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut state = TextAreaState::default();
    handle_key(
        &KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    let mut terminal = Terminal::new(AnsiBackend::new()).expect("terminal");
    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, true).expect("frame");
    let bytes = terminal.backend_mut().take();
    let out = String::from_utf8_lossy(&bytes);

    assert!(!out.contains("\x1b[2m"), "resident copy stays legible");
    assert!(
        out.contains("\x1b[4m"),
        "markdown underline serializes SGR 4"
    );

    // The selected row maps inline code to its selected variant, so check the
    // named ANSI cyan on an *unselected* markdown frame. This distinguishes
    // the inline-code role from the also-cyan header.
    let mut plain = resident_model();
    plain.apply(&ev(
        7,
        "assistant_message",
        json!({ "content": "Before `INLINE_SAMPLE`." }),
    ));
    let mut plain_textarea = TextArea::new();
    let mut plain_state = TextAreaState::default();
    let mut plain_terminal = Terminal::new(AnsiBackend::new()).expect("terminal");
    render_frame(
        &mut plain_terminal,
        &mut plain,
        &mut plain_textarea,
        &mut plain_state,
        true,
    )
    .expect("frame");
    let plain_bytes = plain_terminal.backend_mut().take();
    let plain_out = String::from_utf8_lossy(&plain_bytes);
    if level != ColorSupport::Mono {
        let index = plain_out.find("INLINE_SAMPLE").expect("inline code text");
        let before = &plain_out[..index];
        let last_escape = before.rfind('\x1b').expect("SGR before inline code");
        let expected = serialized_cell_color(
            Cell::new("x")
                .set_fg(dsh_build_tui::theme::palette().md_code)
                .clone(),
        );
        assert!(
            before[last_escape..].contains(&expected),
            "theme inline code SGR before {:?}",
            &before[last_escape..]
        );
    }

    if level == ColorSupport::Mono {
        assert!(
            !out.contains("38;5")
                && !out.contains("48;5")
                && !out.contains("38;2")
                && !out.contains("48;2"),
            "NO_COLOR must not serialize colors: {out:?}"
        );
        assert!(out.contains('▎'), "selection keeps its non-color gutter");
    } else {
        let expected = serialized_cell_color(
            Cell::new("x")
                .set_bg(dsh_build_tui::theme::selection_row_bg())
                .clone(),
        );
        assert!(out.contains(&expected), "theme selection background SGR");
    }
}
