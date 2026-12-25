//! 子模块共享的导入面：从 `tui.rs` 移出的 `use` 语句（改为 `pub(crate) use`，
//! 以便 `tui` 及其子模块通过 `use super::*` 取到同一组依赖）。

pub(crate) use std::collections::{HashMap, HashSet};

pub(crate) use std::io;

pub(crate) use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

pub(crate) use std::sync::{Arc, Mutex};

pub(crate) use std::time::{Duration, Instant};

pub(crate) use crate::terminal::{BatchAppendBackend, Terminal, with_synchronized_output};

pub(crate) use crossterm::cursor;

pub(crate) use crossterm::event::{
    self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseEvent,
};

pub(crate) use crossterm::execute;

pub(crate) use crossterm::terminal::enable_raw_mode;

pub(crate) use ratatui::backend::{Backend, ClearType, CrosstermBackend, WindowSize};

pub(crate) use ratatui::buffer::{Buffer, Cell};

pub(crate) use ratatui::layout::{Position, Rect, Size};

pub(crate) use ratatui::style::{Color, Modifier, Style};

pub(crate) use ratatui::text::{Line, Span};

pub(crate) use ratatui::widgets::{Paragraph, Wrap};

pub(crate) use ratatui::{TerminalOptions, Viewport};

pub(crate) use unicode_width::UnicodeWidthStr;

pub(crate) use xai_grok_markdown::{MarkdownStyle, StreamingMarkdownRenderer, Syntect};

pub(crate) use xai_ratatui_textarea::{ElementId, ElementKind, TextArea, TextAreaState};

pub(crate) use crate::blocks::{
    CommandHint, HintOutcome, LiveAssistant, LiveThinking, LiveTool, PendingApproval,
    PendingQuestion, QUESTION_DIGIT_SHORTCUTS, QuestionItem, digit_option_index,
};

pub(crate) use crate::bridge::{ActionSink, Ingress};

pub(crate) use crate::clipboard::{PasteProbeOutcome, probe_image_dimensions};

pub(crate) use crate::config_picker::{ConfigPicker, PickerKind};

pub(crate) use crate::dto::{
    PickerOptions, PresentationEvent, SubmitImage, TuiAction, kind, payload_str,
};

pub(crate) use crate::file_reference::FileReferenceMenu;

pub(crate) use crate::fullscreen::{
    FullscreenFocus, MinimalReplayBlock, PresentationModel, PresentationMutation, ScreenMode,
    TimelineRailBlocker, TurnOutcome, failure_block, turn_outcome,
};

pub(crate) use crate::i18n::{k, tr, tw};

pub(crate) use crate::jump_picker::JumpPicker;

pub(crate) use crate::jump_picker::JumpRow;

pub(crate) use crate::login_picker::LoginHitRow;

pub(crate) use crate::model_picker::ModelPicker;

pub(crate) use crate::permission_picker::{PermissionCycleStep, PermissionPicker, PermissionRing};

pub(crate) use crate::resume_picker::{ResumeHitRow, ResumePicker, ResumePickerHit};

pub(crate) use crate::rewind_picker::RewindPicker;

pub(crate) use crate::settings_picker::{SettingsPicker, SettingsPickerHit};

pub(crate) use crate::shortcuts::ShortcutsModel;

pub(crate) use crate::status::{
    AgentStatus, context_bar, format_human, format_status_value, num_u64, snapshot_key,
};

pub(crate) use crate::submission_queue::SubmissionQueue;

pub(crate) use crate::work_surfaces::{
    TranscriptSnapshot, TranscriptUpdate, WorkSurfaceError, WorkSurfaceFence, WorkSurfaceSnapshot,
    parse_error, parse_job_output, parse_snapshot, parse_transcript, parse_transcript_update,
};

pub(crate) use crate::terminal::kitty::TerminalGuard;
