//! Backend wrapper providing the atomic batched LF append used by the inline
//! terminal's scroll paths. Independent first-party component — not a
//! `terminal.rs` delta.
//!
//! Why: queueing one `\n` per line through the writer gets swallowed by
//! `io::Stdout`'s line buffering, so the terminal never scrolls (PTY
//! byte-capture evidence; grok-pager-path note 2026-08-18). One multi-byte LF
//! write followed by one flush reaches the terminal and scrolls, pushing
//! committed content into the native scrollback. Unlike the retired fork
//! patch — which wrote the process stdout directly and dropped errors — this
//! wrapper keeps the write inside the [`Backend`] (observable by recording
//! test backends) and propagates write/flush errors.

use std::io::{self, Write};

use ratatui::backend::{Backend, ClearType, WindowSize};
use ratatui::buffer::Cell;
use ratatui::layout::{Position, Size};

/// Wraps any `Backend + Write` so [`Backend::append_lines`] becomes one
/// multi-byte LF write plus one flush.
///
/// Registered intentional behavioral delta vs the retired stack (2026-09-14
/// review, owner-noted): the retired `AnyBackend` never overrode
/// `append_lines`, so every append — including the boot-time inline anchor in
/// `Terminal::with_options(Inline(_))` (`compute_inline_size` appends
/// `height - 1` LFs) — was the trait-default no-op and wrote nothing. Under
/// this wrapper the boot anchor reaches the terminal as one real batched LF
/// write (exactly what the real CrosstermBackend/ upstream path does; the
/// historical silence was an artifact of the wrapper never forwarding). The
/// byte shape is pinned by `production_boot_anchor_appends_one_batched_lf`
/// in tests/terminal_module.rs.
#[derive(Debug, Default, Clone, Eq, PartialEq, Hash)]
pub struct BatchAppendBackend<B> {
    inner: B,
}

impl<B> BatchAppendBackend<B> {
    /// Wraps `inner`.
    pub fn new(inner: B) -> Self {
        Self { inner }
    }

    /// Unwraps the inner backend.
    pub fn into_inner(self) -> B {
        self.inner
    }

    /// Borrows the inner backend.
    pub fn inner(&self) -> &B {
        &self.inner
    }
}

impl<B: Backend<Error = io::Error> + Write> Backend for BatchAppendBackend<B> {
    type Error = io::Error;

    fn draw<'a, I>(&mut self, content: I) -> io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        self.inner.draw(content)
    }

    fn hide_cursor(&mut self) -> io::Result<()> {
        self.inner.hide_cursor()
    }

    fn show_cursor(&mut self) -> io::Result<()> {
        self.inner.show_cursor()
    }

    fn get_cursor_position(&mut self) -> io::Result<Position> {
        self.inner.get_cursor_position()
    }

    fn set_cursor_position<P: Into<Position>>(&mut self, position: P) -> io::Result<()> {
        self.inner.set_cursor_position(position)
    }

    fn clear(&mut self) -> io::Result<()> {
        self.inner.clear()
    }

    fn clear_region(&mut self, clear_type: ClearType) -> io::Result<()> {
        self.inner.clear_region(clear_type)
    }

    fn size(&self) -> io::Result<Size> {
        self.inner.size()
    }

    fn window_size(&mut self) -> io::Result<WindowSize> {
        self.inner.window_size()
    }

    fn flush(&mut self) -> io::Result<()> {
        Backend::flush(&mut self.inner)
    }

    /// Atomic batch append: exactly ONE multi-byte LF write + ONE flush;
    /// write/flush errors propagate. `n == 0` is a no-op (matching the
    /// terminal's own guard).
    fn append_lines(&mut self, n: u16) -> io::Result<()> {
        if n == 0 {
            return Ok(());
        }
        let lfs = vec![b'\n'; n as usize];
        Write::write_all(&mut self.inner, &lfs)?;
        Write::flush(&mut self.inner)
    }

    #[cfg(feature = "scrolling-regions")]
    fn scroll_region_up(&mut self, region: std::ops::Range<u16>, n: u16) -> io::Result<()> {
        self.inner.scroll_region_up(region, n)
    }

    #[cfg(feature = "scrolling-regions")]
    fn scroll_region_down(&mut self, region: std::ops::Range<u16>, n: u16) -> io::Result<()> {
        self.inner.scroll_region_down(region, n)
    }
}

impl<B: Write> Write for BatchAppendBackend<B> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        Write::write(&mut self.inner, buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        Write::flush(&mut self.inner)
    }
}
