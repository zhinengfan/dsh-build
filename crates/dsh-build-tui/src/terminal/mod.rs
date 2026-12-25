//! First-party terminal layer, replayed from the published ratatui-core terminal.
//! The source hashes and local changes are recorded in provenance/README.md.
//! BatchAppendBackend, synchronized output, and Kitty support are local.

mod backend;
mod frame;
pub mod kitty;
mod sync;
mod terminal;

pub use backend::BatchAppendBackend;
pub use frame::Frame;
pub use sync::with_synchronized_output;
pub use terminal::Terminal;
