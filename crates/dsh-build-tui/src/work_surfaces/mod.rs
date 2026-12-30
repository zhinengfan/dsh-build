//! Todo presentation and process-live work-surface payloads.

mod list_input;
pub(crate) mod output;
mod snapshot;
mod todo;

pub use list_input::{ListInputMode, ListInputState, ListMatchMode, ListMatcher};
pub use snapshot::{
    JobChunkDto, JobCoordinates, JobFact, JobOutputBatch, JobScope, JobSettledDto, JobSnapshot,
    SubagentSnapshot, TranscriptSnapshot, TranscriptUpdate, WorkSurfaceError, WorkSurfaceSnapshot,
    is_turn_start, parse_error, parse_job_fact, parse_job_output, parse_snapshot, parse_transcript,
    parse_transcript_update,
};
pub(crate) use snapshot::{JobDetailOutput, WorkSurfaceFence, format_duration_ms};
pub use todo::{
    TODO_DOCK_MIN_WIDTH, TODO_OVERFLOW_PREVIEW_ROWS, TodoInputMode, TodoItem, TodoMatchMode,
    TodoMatcher, TodoModel, TodoOverflow, parse_todo, todo_dock_hidden_at,
};
