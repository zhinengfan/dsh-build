//! DELTA-D02 — safe first-party rendering frame.
//!
//! The vendored crate bridged Ratatui's private `Frame` layout with a
//! size-asserted bidirectional reinterpretation; this module owns the frame
//! instead, built only from public Ratatui types. Surface is narrow by design:
//! exactly what dsh-build's render closures use — [`Frame::area`],
//! [`Frame::render_widget`], [`Frame::set_cursor_position`],
//! [`Frame::buffer_mut`] (the frame `count` is not consumed by the app and is
//! not carried; `CompletedFrame::count` still reports it).

use ratatui::{
    buffer::Buffer,
    layout::{Position, Rect},
    widgets::Widget,
};

/// A consistent view into the terminal state for rendering one frame.
#[derive(Debug)]
pub struct Frame<'a> {
    /// Where should the cursor be after drawing this frame? `None` hides the
    /// cursor; `Some` shows it at the position after flush.
    pub(crate) cursor_position: Option<Position>,
    /// The area of the viewport.
    pub(crate) viewport_area: Rect,
    /// The buffer that is used to draw the current frame.
    pub(crate) buffer: &'a mut Buffer,
}

impl<'a> Frame<'a> {
    /// The area of the current viewport.
    pub fn area(&self) -> Rect {
        self.viewport_area
    }

    /// Gets the frame's buffer as a mutable reference.
    pub fn buffer_mut(&mut self) -> &mut Buffer {
        self.buffer
    }

    /// Renders a widget into the frame buffer.
    pub fn render_widget<W: Widget>(&mut self, widget: W, area: Rect) {
        widget.render(area, self.buffer);
    }

    /// Sets the cursor position for this frame.
    pub fn set_cursor_position<P: Into<Position>>(&mut self, position: P) {
        self.cursor_position = Some(position.into());
    }
}
