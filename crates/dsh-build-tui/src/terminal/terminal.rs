// Derived from crates.io ratatui-core 0.1.2, src/terminal.rs and src/terminal/.
// Copyright (c) The Ratatui Developers. Licensed under MIT or Apache-2.0.
// See provenance/README.md for the source hashes and the reviewed patch.
//
// - D01 (dsh-build): local imports and the existing narrow terminal API.
// - D02 (dsh-build): safe local Frame, with no dependency on its private layout.
// - D03 (Grok): full-height inline resize tracks the entire screen.
// - D04 (dsh-build): shorter inline viewport stays pinned to the screen bottom.
// - D05 (Grok and dsh-build): actual-height growth/shrink and native scrollback.
// - D06 (Grok): public viewport geometry for the product renderer.
// - D07 (Grok): large-buffer diff is covered by upstream Buffer::diff_iter.

mod backend;
mod buffers;
mod cursor;
mod init;
mod inline;
mod render;
mod resize;

// DELTA-D01 (dsh-build): use public Ratatui types and keep the local API.
use ratatui::{
    Viewport,
    backend::Backend,
    buffer::Buffer,
    layout::{Position, Rect},
};

/// Backend, viewport, and double-buffer state for this terminal.
#[derive(Debug, Default, Clone, Eq, PartialEq, Hash)]
pub struct Terminal<B>
where
    B: Backend,
{
    backend: B,
    buffers: [Buffer; 2],
    current: usize,
    hidden_cursor: bool,
    viewport: Viewport,
    viewport_area: Rect,
    last_known_area: Rect,
    last_known_cursor_pos: Position,
    frame_count: usize,
}

impl<B> Drop for Terminal<B>
where
    B: Backend,
{
    fn drop(&mut self) {
        // Attempt to restore the cursor state
        if self.hidden_cursor {
            if let Err(err) = self.show_cursor() {
                eprintln!("Failed to show the cursor: {err}");
            }
        }
    }
}
