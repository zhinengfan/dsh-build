//! Verify text and chrome styles in rendered conversation frames.

use std::io::{self, Write};

use ratatui::backend::{Backend, ClearType, WindowSize};
use ratatui::buffer::{Buffer, Cell};
use ratatui::layout::{Position, Rect, Size};
use ratatui::style::{Color, Modifier};
use ratatui::{TerminalOptions, Viewport};
use serde_json::json;

use dsh_build_tui::dto::PresentationEvent;
use dsh_build_tui::terminal::Terminal;
use dsh_build_tui::theme::palette;
use dsh_build_tui::tui::{TimelineModel, render_frame};

#[derive(Default)]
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
        let mut text = String::new();
        for x in 0..self.buf.area.width {
            text.push_str(self.buf[(x, y)].symbol());
        }
        text
    }

    /// Cells covered by ASCII `needle`, scanned row by row. All markers in
    /// this test are ASCII so continuation cells of wide glyphs cannot split
    /// them.
    fn find_ascii(&self, needle: &str) -> Vec<(u16, u16)> {
        let mut hits = Vec::new();
        for y in 0..self.buf.area.height {
            let text = self.row_text(y);
            let mut offset = 0;
            while let Some(pos) = text[offset..].find(needle) {
                let x = offset + pos;
                for i in 0..needle.len() {
                    hits.push((x as u16 + i as u16, y));
                }
                offset = x + needle.len();
            }
        }
        hits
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

/// One completed turn (user bubble + assistant body + Worked marker) followed
/// by an unsettled thinking chunk. Settled Thinking collapses by contract, so
/// the unsettled node is the path that actually renders the reasoning body;
/// it is the same role the committed/live paths use.
fn hierarchy_model() -> TimelineModel {
    let mut model = TimelineModel::new();
    let mut start = ev(1, "turn", json!({ "turn": 1 }));
    start.time = Some(1_000.0);
    model.apply(&start);
    model.apply(&ev(
        2,
        "user_message",
        json!({ "content": "USERMAIN 主题层级示例" }),
    ));
    model.apply(&ev(
        3,
        "assistant_message",
        json!({ "content": "BODYMAIN 正文层级示例" }),
    ));
    let mut end = ev(
        4,
        "turn",
        json!({ "turn": 1, "reason": { "kind": "completed" } }),
    );
    end.time = Some(1_400.0);
    model.apply(&end);
    model.apply(&ev(
        5,
        "assistant_chunk",
        json!({ "thinking": "THINKMAIN 推理层级示例" }),
    ));
    model
}

fn render(model: &mut TimelineModel) -> (Terminal<FrameBackend>, u16, u16) {
    let (width, height) = (120, 32);
    let backend = FrameBackend::new(width, height);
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
    (terminal, width, height)
}

fn assert_region(backend: &FrameBackend, cells: &[(u16, u16)], name: &str, fg: Color, dim: bool) {
    assert!(!cells.is_empty(), "{name} is visible in the frame");
    for &(x, y) in cells {
        let cell = &backend.buf[(x, y)];
        assert_eq!(cell.fg, fg, "{name} cell ({x},{y}) role");
        assert_eq!(
            cell.modifier.contains(Modifier::DIM),
            dim,
            "{name} cell ({x},{y}) DIM mismatch"
        );
    }
}

#[test]
fn rendered_body_thinking_and_auxiliary_copy_use_terminal_roles() {
    let p = palette();
    let level = dsh_build_tui::theme::ColorSupport::detect();
    let elevated = matches!(
        level,
        dsh_build_tui::theme::ColorSupport::TrueColor | dsh_build_tui::theme::ColorSupport::Ansi256
    );
    let (terminal, width, height) = render(&mut hierarchy_model());
    let backend = terminal.backend();

    // User bubble uses the unified elevated surface on TrueColor/256 and
    // degrades to the terminal canvas on 16-color / NO_COLOR.
    let user = backend.find_ascii("USERMAIN");
    assert!(!user.is_empty(), "user body is visible in the frame");
    if elevated {
        let want_bg = p.surface;
        for &(x, y) in &user {
            assert_eq!(backend.buf[(x, y)].bg, want_bg, "user bubble surface");
            assert!(!backend.buf[(x, y)].modifier.contains(Modifier::DIM));
        }
    } else {
        assert_region(backend, &user, "user body", p.text_primary, false);
        for &(x, y) in &user {
            assert_eq!(backend.buf[(x, y)].bg, p.bg_base, "user bubble canvas");
        }
    }
    let body = backend.find_ascii("BODYMAIN");
    assert_region(backend, &body, "assistant body", p.md_text, false);

    let thinking = backend.find_ascii("THINKMAIN");
    assert_region(
        backend,
        &thinking,
        "thinking body",
        p.thinking,
        level == dsh_build_tui::theme::ColorSupport::Ansi16,
    );

    // Worked marker row.
    let worked_row = (0..height)
        .find(|&y| {
            let compact: String = backend
                .row_text(y)
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect();
            compact.contains("耗时0.4s") || compact.contains("took0.4s")
        })
        .expect("completion marker row is visible");
    for x in 0..width {
        let cell = &backend.buf[(x, worked_row)];
        if !cell.symbol().trim().is_empty() {
            assert_eq!(cell.fg, p.gray, "Worked cell ({x},{worked_row}) role");
            assert!(
                !cell.modifier.contains(Modifier::DIM),
                "Worked stays legible"
            );
        }
    }

    let placeholder_row = (0..height)
        .find(|&y| {
            let compact: String = backend
                .row_text(y)
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect();
            compact.contains("输入消息") || compact.contains("Typeamessage")
        })
        .expect("empty composer renders its placeholder");
    if elevated {
        assert_eq!(
            backend.buf[(0, placeholder_row)].bg,
            p.bg_base,
            "composer keeps the terminal canvas background"
        );
    } else {
        let placeholder_x = (0..width)
            .find(|&x| {
                let cell = &backend.buf[(x, placeholder_row)];
                cell.fg == p.placeholder && !cell.symbol().trim().is_empty() && cell.symbol() != "❯"
            })
            .expect("placeholder text is the muted cell on the empty edit row");
        assert!(
            !backend.buf[(placeholder_x, placeholder_row)]
                .modifier
                .contains(Modifier::DIM),
            "placeholder stays legible"
        );
        assert!(
            placeholder_row > 0
                && (0..width).any(|x| {
                    backend.buf[(x, placeholder_row - 1)].fg == p.prompt_border_active
                }),
            "focused composer top border sits directly above the edit row"
        );
    }

    assert!((0..height).all(|row| !backend.row_text(row).contains("Tab ")));
}

#[test]
fn typed_draft_including_prompt_glyph_stays_legible() {
    let backend = FrameBackend::new(120, 32);
    let mut terminal = Terminal::with_options(
        backend,
        TerminalOptions {
            viewport: Viewport::Fullscreen,
        },
    )
    .expect("terminal");
    let mut model = hierarchy_model();
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    let arrow = dsh_build_tui::theme::glyph(|glyphs| &glyphs.prompt_arrow);
    textarea.set_text(&format!("DRAFT_SAMPLE{arrow}"));
    let mut state = xai_ratatui_textarea::TextAreaState::default();
    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, true).expect("frame");
    let backend = terminal.backend();
    let y = (0..backend.buf.area.height)
        .find(|y| backend.row_text(*y).contains("DRAFT_SAMPLE"))
        .expect("typed draft row");
    let draft_end = (1..backend.buf.area.width)
        .find(|&x| backend.buf[(x - 1, y)].symbol() == "L" && backend.buf[(x, y)].symbol() == "E")
        .expect("last draft letter");
    let ordinary = &backend.buf[(draft_end, y)];
    let typed_arrow = &backend.buf[(draft_end + 1, y)];
    assert_eq!(typed_arrow.symbol(), arrow);
    assert_eq!(
        typed_arrow.fg, ordinary.fg,
        "typed arrow inherits draft color"
    );
    assert_eq!(typed_arrow.modifier, ordinary.modifier);
    for x in 0..backend.buf.area.width {
        let cell = &backend.buf[(x, y)];
        if cell.symbol().trim().is_empty() {
            continue;
        }
        assert!(
            !cell.modifier.contains(Modifier::DIM),
            "typed draft stays legible"
        );
    }
}
