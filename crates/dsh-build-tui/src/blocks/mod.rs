//! Live and interactive timeline block models.

mod command_hint;
mod command_menu;
mod live_assistant;
mod live_thinking;
mod live_tool;
mod pending_approval;
mod pending_question;
mod shell_block;
mod shell_menu;

pub use command_hint::{CommandDesc, SkillDesc};
pub(crate) use command_hint::{CommandHint, HintOutcome};
pub use command_menu::{CommandMenu, MenuEntry, MenuEntryKind, MenuScope};
pub(crate) use live_assistant::LiveAssistant;
pub(crate) use live_thinking::LiveThinking;
pub(crate) use live_tool::LiveTool;
pub(crate) use pending_approval::PendingApproval;
pub(crate) use pending_question::{
    PendingQuestion, QUESTION_DIGIT_SHORTCUTS, QuestionItem, QuestionPhase, QuestionTarget,
    digit_option_index,
};
pub use shell_block::ShellBlock;
pub use shell_menu::{SHELL_COMPLETION_CAP, ShellCandidate, ShellCandidateKind, ShellMenu};
