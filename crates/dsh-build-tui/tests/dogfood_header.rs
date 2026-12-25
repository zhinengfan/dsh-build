//! 普通会话的页头不再挂「根会话」尾巴；只有确有父会话的 fork 才显示
//! 「分支自〈会话标题〉」。数据只作呈现，不改宿主标题。

use std::io::{self, Write};

use ratatui::backend::{Backend, ClearType, WindowSize};
use ratatui::buffer::{Buffer, Cell};
use ratatui::layout::{Position, Rect, Size};
use ratatui::{TerminalOptions, Viewport};
use serde_json::json;

use dsh_build_tui::dto::{PresentationEvent, kind};
use dsh_build_tui::terminal::Terminal;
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

    /// 去空白整帧文本（CJK 宽字符的续行格是空格，内容断言先剥离）。
    fn condensed(&self) -> String {
        let mut text = String::new();
        for y in 0..self.buf.area.height {
            for x in 0..self.buf.area.width {
                text.push_str(self.buf[(x, y)].symbol());
            }
        }
        text.chars().filter(|c| !c.is_whitespace()).collect()
    }
}

/// Scroll one terminal region inside the in-memory frame (feature-gate test
/// double; mirrors the other backend doubles, e.g. tests/batch4_terminal_env.rs).
#[cfg(feature = "scrolling-regions")]
fn scroll_region(buf: &mut Buffer, region: std::ops::Range<u16>, n: u16, down: bool) {
    let width = buf.area.width as usize;
    let start = (width * region.start.min(buf.area.height) as usize).min(buf.content.len());
    let end = (width * region.end.min(buf.area.height) as usize).min(buf.content.len());
    let cells = width * n as usize;
    if end <= start {
        return;
    }
    if cells >= end - start {
        for cell in &mut buf.content[start..end] {
            *cell = Cell::default();
        }
    } else if down {
        buf.content[start..end].rotate_right(cells);
        for cell in &mut buf.content[start..start + cells] {
            *cell = Cell::default();
        }
    } else {
        buf.content[start..end].rotate_left(cells);
        for cell in &mut buf.content[end - cells..end] {
            *cell = Cell::default();
        }
    }
}

impl Backend for FrameBackend {
    type Error = std::io::Error;

    #[cfg(feature = "scrolling-regions")]
    fn scroll_region_up(&mut self, region: std::ops::Range<u16>, n: u16) -> io::Result<()> {
        scroll_region(&mut self.buf, region, n, false);
        Ok(())
    }

    #[cfg(feature = "scrolling-regions")]
    fn scroll_region_down(&mut self, region: std::ops::Range<u16>, n: u16) -> io::Result<()> {
        scroll_region(&mut self.buf, region, n, true);
        Ok(())
    }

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
}

impl Write for FrameBackend {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn chat_start(payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(u32::MAX, kind::CHAT_START, payload).with_control(true)
}

fn screen(model: &mut TimelineModel) -> String {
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
    terminal.backend().condensed()
}

#[test]
fn the_persistent_page_header_is_gone_for_every_session() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start(json!({ "sessionId": "root", "cwd": "/tmp/w" })));
    model.apply(&PresentationEvent::new(
        1,
        kind::USER_MESSAGE,
        json!({ "content": "hello" }),
    ));
    let text = screen(&mut model);
    assert!(!text.contains("Fullscreen·"), "mode header retired: {text}");
    assert!(!text.contains("Composer·"), "focus header retired: {text}");
    assert!(
        !text.contains("根会话") && !text.contains("rootsession"),
        "no root marker on a normal session: {text}"
    );
}

#[test]
fn a_fork_source_row_appears_once_and_scrolls_with_history() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start(json!({
        "sessionId": "child",
        "cwd": "/tmp/w",
        "branchSource": { "id": "parent-1", "title": "父会话标题" },
        "replayThroughSeq": 1,
    })));
    model.apply(&PresentationEvent::new(
        1,
        kind::USER_MESSAGE,
        json!({ "content": "child prompt" }),
    ));
    model.flush_branch_notice();
    let text = screen(&mut model);
    assert!(
        text.contains("分支自父会话标题"),
        "fork names its source once: {text}"
    );
    assert!(text.contains("/resume"), "switch hint present: {text}");
    assert!(!text.contains("根会话"), "a fork is not a root: {text}");

    // Reopening an independent fork has no source notice.
    let mut reopened = TimelineModel::new();
    reopened.apply(&chat_start(json!({
        "sessionId": "child",
        "cwd": "/tmp/w",
    })));
    reopened.apply(&PresentationEvent::new(
        1,
        kind::USER_MESSAGE,
        json!({ "content": "child prompt" }),
    ));
    reopened.flush_branch_notice();
    let text = screen(&mut reopened);
    assert!(
        !text.contains("分支自父会话标题"),
        "the row never repeats after reopening: {text}"
    );
}

#[test]
fn a_fork_without_a_folded_title_falls_back_to_the_parent_id() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start(json!({
        "sessionId": "child",
        "cwd": "/tmp/w",
        "branchSource": { "id": "parent-1" },
        "replayThroughSeq": 1,
    })));
    model.apply(&PresentationEvent::new(
        1,
        kind::USER_MESSAGE,
        json!({ "content": "child prompt" }),
    ));
    model.flush_branch_notice();
    let text = screen(&mut model);
    assert!(
        text.contains("分支自parent-1"),
        "falls back to the parent id: {text}"
    );
}
