use ratatui::CompletedFrame;
use ratatui::backend::Backend;
use ratatui::layout::Position;

use super::{super::Frame, Terminal};

impl<B: Backend> Terminal<B> {
    pub fn draw<F>(&mut self, render_callback: F) -> Result<CompletedFrame<'_>, B::Error>
    where
        F: FnOnce(&mut Frame),
    {
        self.try_draw(|frame| {
            render_callback(frame);
            Ok::<(), B::Error>(())
        })
    }

    pub fn try_draw<F, E>(&mut self, render_callback: F) -> Result<CompletedFrame<'_>, B::Error>
    where
        F: FnOnce(&mut Frame) -> Result<(), E>,
        E: Into<B::Error>,
    {
        // Autoresize - otherwise we get glitches if shrinking or potential desync between widgets
        // and the terminal (if growing), which may OOB.
        self.autoresize()?;

        let mut frame = self.get_frame();

        render_callback(&mut frame).map_err(Into::into)?;

        let cursor_position = frame.cursor_position;

        self.apply_buffer_with_cursor(cursor_position)
    }

    fn apply_buffer_with_cursor(
        &mut self,
        cursor_position: Option<Position>,
    ) -> Result<CompletedFrame<'_>, B::Error> {
        // Apply the buffer diff to the backend (this is the terminal's "flush" step, distinct
        // from `Backend::flush` below which flushes the backend's output).
        self.flush()?;

        // The cursor position can only be changed after the frame is flushed to stdout.
        match cursor_position {
            None => self.hide_cursor()?,
            Some(position) => {
                self.show_cursor()?;
                self.set_cursor_position(position)?;
            }
        }

        self.swap_buffers();

        // Flush any buffered backend output.
        self.backend.flush()?;

        let completed_frame = CompletedFrame {
            buffer: &self.buffers[1 - self.current],
            area: self.last_known_area,
            count: self.frame_count,
        };

        // increment frame count before returning from draw
        self.frame_count = self.frame_count.wrapping_add(1);

        Ok(completed_frame)
    }
}
