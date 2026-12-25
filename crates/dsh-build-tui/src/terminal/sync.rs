//! First-party synchronized-output helper. Independent component — not a
//! `terminal.rs` delta.
//!
//! Byte and error contract (identical to the vendored helper this replaces):
//! Begin synchronized update (`CSI ? 2026 h`) is queued before the closure;
//! End (`CSI ? 2026 l`) is queued after it and one final flush follows.
//! Error priority: a Begin failure short-circuits (the closure never runs and
//! no End is written); once Begin succeeded, a closure error still runs the
//! End queue and the final flush, and an End/flush failure takes priority
//! over the closure error. The closure panicking is the caller's cleanup
//! responsibility (unchanged upstream stance).

use std::io::{self, Write};

use crossterm::{
    QueueableCommand as _,
    terminal::{BeginSynchronizedUpdate, EndSynchronizedUpdate},
};
use ratatui::backend::Backend;

use super::Terminal;

/// Execute `f` with synchronized terminal output to prevent flicker.
/// Gracefully ignored by terminals without synchronized-update support.
pub fn with_synchronized_output<B, F, R>(terminal: &mut Terminal<B>, f: F) -> io::Result<R>
where
    B: Backend + Write,
    F: FnOnce(&mut Terminal<B>) -> io::Result<R>,
{
    // Begin synchronized output
    terminal.backend_mut().queue(BeginSynchronizedUpdate)?;

    // Execute the provided function
    let result = f(terminal);

    // End synchronized output and flush
    terminal.backend_mut().queue(EndSynchronizedUpdate)?;
    Write::flush(terminal.backend_mut())?;

    result
}
