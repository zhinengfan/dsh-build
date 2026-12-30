//! TimelineModel construction and shared presentation accessors.

mod cards;
mod chrome;
mod composer;
mod control;
mod events;
mod pickers;
mod records;
mod scrollback;
mod session;
mod surfaces;
mod turn;

use super::submission_recovery::SubmissionRecovery;
use super::*;

/// Statusline 一帧的呈现结果：单行文本 + 可悬停项的列范围（相对行首）。
#[derive(Default)]
pub(crate) struct StatusBarView {
    pub line: Option<Line<'static>>,
    pub hits: Vec<crate::status_hover::StatusLineHit>,
}

impl TimelineModel {
    pub fn new() -> Self {
        Self {
            presentation: PresentationModel::new(),
            screen_mode: ScreenMode::Fullscreen,
            show_timeline: false,
            thinking_default: ThinkingDefault::Auto,
            thinking_revision: 0,
            pending_timeline_toggle: false,
            settings_request_id: 0,
            config_saves: Default::default(),
            timeline_request_id: None,
            timeline_rail_notice_armed: false,
            fullscreen_alt_active: false,
            mouse_capture_active: false,
            committed_count: 0,
            pending: Vec::new(),
            last_expandable: None,
            minimal_unfinished_card_ids: HashSet::new(),
            pending_render_width: std::cell::Cell::new(80),
            frontier_barrier: None,
            live: LiveAssistant::new(),
            live_thinking: LiveThinking::new(),
            tools: Vec::new(),
            running_tool_ids: HashSet::new(),
            anonymous_running_tools: 0,
            approvals: Default::default(),
            approval_focus: 0,
            questions: Vec::new(),
            parked_plan_reviews: std::collections::VecDeque::new(),
            retry: RetryState::default(),
            commands: Vec::new(),
            unavailable_commands: Vec::new(),
            skills: Vec::new(),
            menu: None,
            command_menu_focused: false,
            command_token_range: None,
            command_menu_inline: false,
            command_mru: Vec::new(),
            command_hint: None,
            status: AgentStatus::Idle,
            last_tool: None,
            unknown_count: 0,
            hidden_unknown: Vec::new(),
            hidden_unknown_folded: 0,
            visibility: VisibilityConfig::default(),
            picker: None,
            rewind_picker: None,
            rewind_picker_hit: None,
            resume_picker: None,
            resume_picker_hit: None,
            pending_resume_search: false,
            pending_resume_load_all: false,
            resume_snapshot_tombstone: None,
            login: None,
            login_picker_hit: None,
            settings_picker: None,
            settings_page: Default::default(),
            default_agent_preset: Default::default(),
            default_preset_identity: None,
            settings_picker_hit: None,
            jump_picker: None,
            jump_restore: None,
            preview_status_items: None,
            shortcuts: ShortcutsModel::new(),
            shortcuts_open: false,
            sheet: Default::default(),
            display_preset: None,
            theme: Default::default(),
            rendered_theme: Default::default(),
            display_items: HashMap::new(),
            status_items: default_status_items(),
            status_snapshot: None,
            result: None,
            resume_loading: None,
            pending_results: std::collections::VecDeque::new(),
            result_detail: None,
            usage_modal: None,
            status_last_mouse: None,
            current_turn: 0,
            current_step: 0,
            last_applied_seq: HashMap::new(),
            quit_confirm_armed: None,
            rewind_esc_armed: None,
            is_side_pane: false,
            approval_parked: false,
            multiline: false,
            prompt_history: Vec::new(),
            shell_history_ids: HashSet::new(),
            history_browse: None,
            shell_mode: false,
            side_chat: Default::default(),
            user_terminal: Default::default(),
            user_terminal_primary_height: None,
            shell_menu: None,
            session_cwd: None,
            session_title: None,
            doctor: None,
            mcp: None,
            doctor_attention: Vec::new(),
            doctor_host: Vec::new(),
            path_env: std::env::var("PATH").ok(),
            image_chips: Vec::new(),
            reading_overlays: Vec::new(),
            reading_status: None,
            history_epoch: 0,
            draft_instance: super::composer_references::next_instance(),
            caret_revision: 0,
            reference_chips: Vec::new(),
            image_counter: 0,
            image_limits: ImageLimits::default(),
            paste_notice: None,
            transient_notice: None,
            composer_ta_rect: std::cell::Cell::new(None),
            composer_block_rect: std::cell::Cell::new(None),
            whale: crate::whale::WhaleTail::new(),
            terminal_area: None,
            minimal_modal_active: false,
            notify_pending: Vec::new(),
            model_capability: "unknown".into(),
            model_catalog_revision: 0,
            model_picker: None,
            pending_model_apply: None,
            model_picker_hit: None,
            permission_picker: None,
            agent_preset: None,
            closed_diff_revision: None,
            diff_picker: None,
            terminal_env: crate::terminal_env::TerminalEnv::current(),
            preset_picker: None,
            preset_picker_hit: Vec::new(),
            permission_ring: None,
            brand_cwd: None,
            submission_queue: SubmissionQueue::default(),
            queue_editing: None,
            queue_edit_seq: 0,
            queue_edit_restore: None,
            pending_queue_edit_load: Vec::new(),
            pending_queue_edit_exit: false,
            file_references: FileReferenceMenu::default(),
            copy_request: None,
            parent_session: None,
            parent_title: None,
            pending_branch_notice: None,
            recovery: SubmissionRecovery::default(),
            resume_pending: false,
            resume_target: None,
            preview_window: None,
            preview_fold: false,
            reading_positions: Default::default(),
            brand_replay_through: None,
            input_lock: None,
            pending_input_ownership: None,
            pending_picker_query: None,
            pending_draft_prefill: None,
            shell_blocks: std::collections::HashMap::new(),
            shell_committed: std::collections::VecDeque::new(),
            shell_committed_lookup: std::collections::HashSet::new(),
            shell_notice_message_ids: std::collections::HashSet::new(),
            minimal_compaction_pending: None,
            minimal_printed: Default::default(),
            minimal_emission: None,
            transcript_pending: false,
            startup_mode_applied: false,
            work_surface_fence: WorkSurfaceFence::default(),
            work_surface_error: None,
            team_panel: None,
            team_open_requested: false,
            transcript: None,
            transcript_open: false,
            session_id: None,
            instance: None,
            generation: None,
            turn_clock: TurnClock::default(),
            cancelling: false,
            streaming_thinking: false,
            streaming_assistant: false,
            dirty: false,
        }
    }

    /// Test-only rendering-channel override for the whale tail; production
    /// still derives it from `TerminalEnv`. Keeps integration tests hermetic
    /// on graphics-capable workstations.
    #[doc(hidden)]
    pub fn set_whale_mode_for_test(&mut self, mode: &str) {
        self.whale.set_mode_for_test(mode);
    }

    /// Test seam: simulate a tall-cell pixel probe while keeping the character
    /// channel active. The layout must still reserve the two columns it draws.
    #[doc(hidden)]
    pub fn set_whale_graphics_cols_for_test(&mut self, cols: u16) {
        self.whale.set_graphics_cols_for_test(cols);
    }

    /// Test seam: which scoped sheet currently has its `?` help layer open.
    #[doc(hidden)]
    pub fn sheet_help_for_test(&self) -> Option<&'static str> {
        self.sheet.help.map(|sheet| match sheet {
            crate::tui::modal_sheet::ModalLayer::Config => "config",
            crate::tui::modal_sheet::ModalLayer::Settings => "settings",
            crate::tui::modal_sheet::ModalLayer::Model => "model",
            crate::tui::modal_sheet::ModalLayer::Auxiliary => "auxiliary",
            crate::tui::modal_sheet::ModalLayer::Workspace => "workspace",
            crate::tui::modal_sheet::ModalLayer::DeleteSession => "delete-session",
            crate::tui::modal_sheet::ModalLayer::Preset => "preset",
            crate::tui::modal_sheet::ModalLayer::Login => "login",
            crate::tui::modal_sheet::ModalLayer::Resume => "resume",
            crate::tui::modal_sheet::ModalLayer::Team => "team",
            crate::tui::modal_sheet::ModalLayer::Todo => "todo",
            crate::tui::modal_sheet::ModalLayer::Diagnostics => "diagnostics",
            crate::tui::modal_sheet::ModalLayer::Usage => "usage",
            crate::tui::modal_sheet::ModalLayer::Rewind => "rewind",
            crate::tui::modal_sheet::ModalLayer::Diff => "diff",
            crate::tui::modal_sheet::ModalLayer::Jump => "jump",
            crate::tui::modal_sheet::ModalLayer::Permission => "permission",
        })
    }

    /// `notifications` display 项（display_items 缺键/旧配置 → 默认开，
    /// Grok `[ui.notifications]` 默认开对齐；rev 4⑨ 语境采用清单）。
    pub fn notifications_enabled(&self) -> bool {
        self.display_items
            .get("notifications")
            .copied()
            .unwrap_or(true)
    }

    /// Take pending notifications (event loop drains and emits the sequences).
    pub fn take_pending_notifications(&mut self) -> Vec<crate::notify::NotifyEvent> {
        std::mem::take(&mut self.notify_pending)
    }

    pub fn brand_cwd(&self) -> Option<&String> {
        self.brand_cwd.as_ref()
    }

    /// 当前 exact-route 图片能力声明（composer gate 数据源；缺失/未知
    /// → 'unknown'，fail-closed）。
    pub fn model_capability(&self) -> &str {
        &self.model_capability
    }

    pub fn screen_mode(&self) -> ScreenMode {
        self.screen_mode
    }

    pub fn presentation(&self) -> &PresentationModel {
        &self.presentation
    }

    pub fn presentation_mut(&mut self) -> &mut PresentationModel {
        &mut self.presentation
    }

    /// Fullscreen view over the shared presentation model. Kept as a narrow
    /// accessor for renderer/tests; it is not a second content model.
    pub fn fullscreen(&self) -> &PresentationModel {
        self.presentation()
    }

    pub fn fullscreen_mut(&mut self) -> &mut PresentationModel {
        self.presentation_mut()
    }

    pub fn fullscreen_focus(&self) -> FullscreenFocus {
        self.presentation.focus()
    }
}

impl Default for TimelineModel {
    fn default() -> Self {
        Self::new()
    }
}
