//! Queue editing, Todo, work snapshots, and child transcripts.

use super::*;
use crate::tui::sheet_controller::{DocDialogAction, DocDialogController};
use crate::tui::team::{member_mode_label, transcript_activity_label};

impl TimelineModel {
    pub fn queue_open(&self) -> bool {
        self.submission_queue.is_open()
    }

    /// Queue sits below every blocking/read-only/completion surface. It may
    /// remain open behind one that appeared asynchronously, but must not take
    /// that surface's reserved keys (notably parked-card Tab and Viewer Esc).
    /// 纠偏①: an auto-opened (never touched) pane is visible-only —
    /// `has_keyboard()` is false and printable input stays with the composer
    /// (spec §3g① 不抢焦点、不夺键).
    pub fn queue_has_keyboard(&self) -> bool {
        self.submission_queue.has_keyboard()
            && !self.blocking_parked()
            && !self.file_reference_open()
            && self.menu.is_none()
            && self.shell_menu.is_none()
            && self.presentation.viewer().is_none()
            && !self.work_surface_keyboard()
    }

    pub fn can_open_queue(&self) -> bool {
        !self.blocking_parked()
            && !self.file_reference_open()
            && self.menu.is_none()
            && self.shell_menu.is_none()
            && self.presentation.viewer().is_none()
            && !self.work_surface_keyboard()
    }

    /// Opening the queue hands off keyboard focus while keeping Todo visible.
    pub fn open_queue(&mut self) {
        self.presentation.todo_mut().unfocus();
        self.transcript_open = false;
        self.submission_queue.open();
        self.dirty = true;
    }

    pub fn queue_mut(&mut self) -> &mut SubmissionQueue {
        &mut self.submission_queue
    }

    pub fn queue(&self) -> &SubmissionQueue {
        &self.submission_queue
    }

    /// The composer (or Timeline) took a click: the queue stops owning keys
    /// but stays visible as the same docked pane. Used by the mouse router;
    /// it never closes the queue or cancels work.
    pub fn queue_blur(&mut self) {
        self.submission_queue.make_visible_only();
        self.submission_queue.close_menu();
    }

    pub(crate) fn queue_mouse_enabled(&self) -> bool {
        self.queue_editing.is_none()
            && self.presentation.viewer().is_none()
            && !self.blocking_parked()
            && self.questions.is_empty()
            && self.approvals.is_empty()
            && self.submission_queue.is_open()
    }

    pub fn handle_queue_mouse(
        &mut self,
        mouse: &MouseEvent,
    ) -> Option<crate::submission_queue::QueueMouse> {
        let target = match self.sheet.runtime.mouse(*mouse) {
            Some(super::super::ui_runtime::UiIntent::Queue(target)) => Some(target),
            _ => None,
        };
        self.handle_queue_pointer(mouse.kind, target)
    }

    pub(crate) fn handle_queue_pointer(
        &mut self,
        kind: crossterm::event::MouseEventKind,
        target: Option<crate::submission_queue::QueueHover>,
    ) -> Option<crate::submission_queue::QueueMouse> {
        if !self.queue_mouse_enabled() {
            return None;
        }
        let result = self.submission_queue.handle_pointer(kind, target);
        if result
            .action
            .as_ref()
            .is_some_and(|action| action.r#type == "queue-send-now")
        {
            self.return_from_queue_dispatch();
        }
        if let Some((title, body)) = self.submission_queue.take_view_request() {
            self.presentation.open_text_viewer(title, body);
        }
        if result.dirty || result.consumed || result.action.is_some() {
            self.dirty = true;
            return Some(result);
        }
        None
    }

    pub(crate) fn return_from_queue_dispatch(&mut self) {
        self.queue_blur();
        if self.screen_mode() == ScreenMode::Fullscreen {
            self.fullscreen_mut().set_focus(FullscreenFocus::Composer);
        }
    }

    pub fn queue_focused_hint(&self) -> String {
        let compact = self
            .terminal_area
            .is_some_and(|area| SubmissionQueue::compact_at(area.width.saturating_sub(2) as usize));
        self.submission_queue.focused_hint(false, compact)
    }

    pub fn queue_entry_hint(&self) -> Option<String> {
        if !self.submission_queue.is_open() || self.submission_queue.active_len() == 0 {
            return None;
        }
        if self.queue_has_keyboard() {
            return None;
        }
        Some(tw!(
            k::KEYS_QUEUE_ENTRY,
            "n" => self.submission_queue.active_len()
        ))
        .map(|text: String| text.to_string())
    }


    /// 队列行级编辑态。
    pub fn queue_editing(&self) -> Option<&QueueEditState> {
        self.queue_editing.as_ref()
    }

    pub(super) fn queue_edit_current(&self, edit: &QueueEditState) -> bool {
        self.submission_queue
            .items()
            .iter()
            .any(|row| row.id == edit.id && row.editable && row.revision == edit.revision)
    }

    /// Capture the normal composer only after the host has returned a current
    /// editable target. The pre-edit draft and the manual stash remain distinct.
    pub fn consume_queue_edit_load(&mut self, textarea: &mut TextArea) -> bool {
        let loads = std::mem::take(&mut self.pending_queue_edit_load);
        if self.queue_editing.is_some() || loads.is_empty() {
            return false;
        }
        let Some(edit) = loads
            .into_iter()
            .rev()
            .find(|edit| self.queue_edit_current(edit))
        else {
            self.command_hint = Some(CommandHint::new(
                tr(k::INFO_QUEUE_EDIT_UNAVAILABLE),
                HintOutcome::Warning,
            ));
            return false;
        };
        self.pending_queue_edit_exit = false;
        self.clear_queue_edit_notice();
        self.queue_edit_restore = Some(self.capture_editor_draft(textarea));
        let parked = self.take_parked_edit(&edit);
        if parked.is_none() {
            textarea.set_text(&edit.original);
            textarea.clear_history();
            textarea.set_cursor(edit.original.len());
        }
        self.queue_editing = Some(edit);
        if let Some(draft) = parked {
            self.apply_draft_stash(textarea, draft);
        } else {
            self.sync_composer_after_edit(textarea);
        }
        self.return_from_queue_dispatch();
        true
    }

    /// A changed revision, claim or disappearance ends the old edit. It never
    /// authorizes a replacement or turns the unsaved copy into a new message.
    pub fn consume_queue_edit_exit(&mut self, textarea: &mut TextArea) -> bool {
        if !std::mem::take(&mut self.pending_queue_edit_exit) {
            return false;
        }
        let Some(edit) = self.queue_editing.take() else {
            return false;
        };
        self.remember_queue_edit(&edit, self.capture_editor_draft(textarea), None);
        self.leave_queue_edit(textarea, false);
        true
    }

    #[doc(hidden)]
    pub fn queue_edit_exit_pending(&self) -> bool {
        self.pending_queue_edit_exit
    }

    fn clear_queue_edit_notice(&mut self) {
        if self.command_hint.as_ref().is_some_and(|hint| {
            hint.text == tr(k::INFO_QUEUE_EDIT_FINAL_FAILED)
                || hint.text == tr(k::INFO_QUEUE_EDIT_EMPTY)
        }) {
            self.command_hint = None;
        }
    }

    fn leave_queue_edit(&mut self, textarea: &mut TextArea, refocus: bool) {
        self.pending_queue_edit_exit = false;
        if let Some(stash) = self.queue_edit_restore.take() {
            self.apply_draft_stash(textarea, stash);
        }
        self.clear_queue_edit_notice();
        if refocus && !self.submission_queue.items().is_empty() {
            self.open_queue();
        }
        self.dirty = true;
    }

    pub(crate) fn park_queue_edit(&mut self, textarea: &mut TextArea) {
        if let Some(edit) = self.queue_editing.take() {
            let changed = textarea.text() != edit.original;
            self.remember_queue_edit(&edit, self.capture_editor_draft(textarea), None);
            self.leave_queue_edit(textarea, true);
            if changed {
                self.set_paste_notice(tr(k::INFO_QUEUE_EDIT_PARKED));
            }
        }
    }

    /// Enter/Esc write once. Between the write and its matching receipt Ctrl+L
    /// still owns a recoverable copy, even if the Inbox has already changed.
    pub fn finish_queue_edit(&mut self, textarea: &mut TextArea) -> Option<TuiAction> {
        let edit = self.queue_editing.take()?;
        let empty = textarea.text().trim().is_empty();
        let seq = if !empty && self.queue_edit_current(&edit) {
            self.queue_edit_seq.checked_add(1)
        } else {
            None
        };
        let action = seq.map(|seq| {
            self.queue_edit_seq = seq;
            TuiAction::queue_edit_sync(&edit, textarea.text().to_owned(), seq)
        });
        if !empty {
            self.remember_queue_edit(&edit, self.capture_editor_draft(textarea), seq);
        }
        self.leave_queue_edit(textarea, true);
        if empty {
            self.command_hint = Some(CommandHint::new(
                tr(k::INFO_QUEUE_EDIT_EMPTY),
                HintOutcome::Neutral,
            ));
        }
        action
    }

    pub fn work_surface_error(&self) -> Option<&WorkSurfaceError> {
        self.work_surface_error.as_ref()
    }

    pub fn transcript_open(&self) -> bool {
        self.transcript_open
    }

    /// The explicit Todo list can be visible with the composer focused.
    pub fn todo_panel_open(&self) -> bool {
        self.presentation.todo().is_open()
    }

    /// Stage 4: the Todo `ModalSheet` is the one explicit `/todo` surface in
    /// BOTH layouts (Fullscreen dock area or Minimal full-area overlay); the
    /// Minimal inline progress block is a separate presentation.
    pub fn todo_sheet_open(&self) -> bool {
        self.presentation.todo().sheet_open()
    }

    /// §6 keyboard ownership: only a focused Todo panel claims keys; an
    /// auto-expanded plan stays visible while the composer keeps input.
    pub fn todo_focused(&self) -> bool {
        self.presentation.todo().is_focused()
    }

    /// Any work-surface overlay currently painted (independent of focus).
    pub fn work_surface_visible(&self) -> bool {
        self.transcript_open || self.presentation.todo().is_open()
    }

    pub fn close_work_surfaces(&mut self) {
        self.presentation.todo_mut().close();
        self.transcript_open = false;
        self.dirty = true;
    }

    pub(crate) fn toggle_team_workbench(&mut self) {
        if let Some(panel) = &mut self.team_panel {
            panel.open();
        } else {
            self.team_open_requested = !self.team_open_requested;
        }
        self.dirty = true;
    }

    /// Explicit /todo opens and focuses the same list sheet in both modes.
    pub fn open_todo_panel(&mut self) {
        self.queue_blur();
        self.transcript_open = false;
        self.presentation.todo_mut().open_and_focus();
        self.dirty = true;
    }

    /// §6: keyboard ownership — exactly one owner. Only a FOCUSED work surface
    /// is an owner; visible-but-unfocused panels leave keys with the composer.
    pub fn work_surface_keyboard(&self) -> bool {
        self.transcript_open || self.todo_focused()
    }

    pub(super) fn accepts_surface_identity(
        &self,
        session_id: Option<&str>,
        generation: Option<u64>,
    ) -> bool {
        session_id.is_none_or(|id| {
            self.session_id
                .as_deref()
                .is_none_or(|current| current == id)
        }) && generation.is_none_or(|value| self.generation.is_none_or(|current| current == value))
    }

    pub(super) fn apply_work_surface_snapshot(&mut self, snapshot: WorkSurfaceSnapshot) {
        let session = self
            .session_id
            .get_or_insert_with(|| snapshot.session_id.clone());
        let generation = *self.generation.get_or_insert(snapshot.generation);
        if self
            .work_surface_fence
            .accept(&snapshot, session, generation)
        {
            self.presentation.apply_live_job_snapshot(&snapshot.jobs);
            self.dirty = true;
        }
    }

    pub(super) fn apply_transcript(&mut self, transcript: TranscriptSnapshot) {
        if self.session_id.as_deref() != Some(transcript.parent_session_id.as_str())
            || self.generation != Some(transcript.generation)
            || !self
                .work_surface_fence
                .contains_subagent(&transcript.child_session_id)
        {
            return;
        }
        if self
            .transcript
            .as_ref()
            .is_some_and(|current| current.revision >= transcript.revision)
        {
            return;
        }
        let mut child_model = PresentationModel::new();
        child_model.set_display_preset(self.presentation.display_preset());
        child_model.set_display_items(self.presentation.display_items());
        child_model.apply_transcript_events(&transcript.events, transcript.mode == "external");
        // §5: read-only child transcript opens in Timeline focus so the
        // reading keys advertised in the top bar actually work. A
        // read-only surface has no selectable action, so the generic follow
        // selection (the last projected node) is cleared: keeping it painted
        // a full-row blue band that just sat on the node from open time and
        // made an arrow key look dead.
        child_model.set_focus(FullscreenFocus::Timeline);
        child_model.restore_view(None, None, true, 0);
        self.transcript = Some(ChildTranscript {
            opener: self.draft_key(),
            opening: super::super::composer_references::next_instance(),
            child_session_id: transcript.child_session_id,
            label: transcript.label,
            activity: transcript.activity,
            mode: transcript.mode,
            model_label: transcript_model_label(&transcript.events),
            revision: transcript.revision,
            model: child_model,
        });
        self.presentation.todo_mut().close();
        self.transcript_open = true;
        self.dirty = true;
    }

    /// Append newly durable child events to the open transcript. The model is
    /// kept (not rebuilt) so the viewport, follow state and reading position
    /// survive: following the tail stays pinned, a user who scrolled up keeps
    /// the same absolute rows while new content lands below. A foreign
    /// session/generation or a stale revision is dropped; an update for a
    /// child that is no longer the open transcript is ignored (never cross
    /// two subagents).
    pub(super) fn apply_transcript_update(&mut self, update: TranscriptUpdate) {
        if self.session_id.as_deref() != Some(update.parent_session_id.as_str())
            || self.generation != Some(update.generation)
        {
            return;
        }
        let Some(transcript) = &mut self.transcript else {
            return;
        };
        if transcript.child_session_id != update.child_session_id
            || transcript.revision >= update.revision
        {
            return;
        }
        // A child's durable user message sets the parent timeline's
        // "return to latest" follow flag. That is right for the live parent
        // conversation and wrong for a read-only transcript: it would yank a
        // reader who scrolled up. Capture the child model's view state and
        // restore it after the fold; the tail-follow case restores follow=true
        // so new content still stays pinned. The transcript never has a
        // keyboard selection, so the fold's follow-selection is dropped rather
        // than restored — otherwise every live event repainted the same blue
        // band on the newest node while the reader was somewhere else.
        let anchor = transcript.model.anchor();
        let follow = transcript.model.follow();
        let scroll_top = transcript.model.scroll_top();
        transcript
            .model
            .apply_transcript_events(&update.events, transcript.mode == "external");
        transcript
            .model
            .restore_view(None, anchor, follow, scroll_top);
        transcript.revision = update.revision;
        transcript.activity = update.activity;
        if let Some(mode) = update.mode {
            transcript.mode = mode;
        }
        if let Some(label) = update.label {
            transcript.label = Some(label);
        }
        transcript.model.set_focus(FullscreenFocus::Timeline);
        self.dirty = true;
    }

    pub(crate) fn close_transcript(&mut self) -> Option<TuiAction> {
        self.command_hint = None;
        self.transcript_open = false;
        let child_id = self
            .transcript
            .as_ref()
            .map(|transcript| transcript.child_session_id.clone());
        // Esc returns to the Team workbench in either screen mode.
        if let Some(panel) = &mut self.team_panel {
            panel.open();
        }
        self.dirty = true;
        child_id.map(TuiAction::subagent_transcript_close)
    }

    /// Esc returns to Team. The reading keys
    /// (↑/↓/PageUp/PageDown) scroll the child transcript by line/page. They
    /// are consumed no-ops when the content fits the viewport. Everything else
    /// is swallowed — the transcript is read-only and must not leak keys
    /// (e.g. Tab or Enter) into the child model. Returns an optional TUI
    /// action.
    pub fn handle_transcript_key(&mut self, key: &KeyEvent) -> Option<TuiAction> {
        if !self.transcript_open {
            return None;
        }
        let action = DocDialogController::handle_key(key, false);
        if action == DocDialogAction::Back && key.modifiers.is_empty() {
            return self.close_transcript();
        }
        if let Some(transcript) = &mut self.transcript {
            match action {
                DocDialogAction::Line(direction) => transcript.model.scroll_lines(direction),
                DocDialogAction::Page(direction) => transcript.model.scroll_page(direction),
                _ => {}
            }
        }
        None
    }

    /// Mouse input while the read-only transcript is open: the modal owns the
    /// wheel so it always scrolls the child content, never the timeline or the
    /// composer underneath. Hover only consumes (no focus transfer), and all
    /// other mouse events are swallowed by the opaque surface.
    pub fn handle_transcript_mouse(&mut self, mouse: &MouseEvent) -> bool {
        if !self.transcript_open {
            return false;
        }
        if let Some(transcript) = &mut self.transcript {
            match mouse.kind {
                crossterm::event::MouseEventKind::ScrollUp => transcript.model.scroll_lines(-3),
                crossterm::event::MouseEventKind::ScrollDown => transcript.model.scroll_lines(3),
                _ => {}
            }
        }
        true
    }

    /// Test/render introspection: is the read-only child transcript model in
    /// Timeline focus (i.e. are the advertised reading keys actually live)?
    pub fn transcript_child_in_timeline_focus(&self) -> bool {
        self.transcript
            .as_ref()
            .is_some_and(|transcript| transcript.model.focus() == FullscreenFocus::Timeline)
    }

    pub fn transcript_lines(&mut self, width: usize, height: usize) -> Vec<Line<'static>> {
        let Some(transcript) = &mut self.transcript else {
            return Vec::new();
        };
        // §5: the top bar shows ▶/✓/✗ ONLY from a public durable/process
        // outcome. A `SubagentListEntry` carries activity, not outcome, so an
        // activity-only transcript renders the honest text — never a glyph.
        let status_text = transcript_activity_label(&transcript.activity);
        let mode_text = member_mode_label(&transcript.mode);
        // 顶栏补 model（apply_transcript 时从子事件 request 元数
        // 据推导；无数据省略）。icon 省略：Grok 的 transcript 顶栏 icon 是子
        // 代理类型/persona 图标，官方 `SubagentListEntry` 无该数据（约束内
        // 「数据缺席才隐藏」）； 合同本就禁止活动 glyph 进入顶栏，
        // elapsed 亦无权威可推导锚点。
        let model_suffix = transcript
            .model_label
            .as_deref()
            .map(|model| format!(" · {model}"))
            .unwrap_or_default();
        let hint = tr(k::TRANSCRIPT_HINT);
        // Header and hint are FIXED two rows. A long child label used to wrap
        // the header inside the Paragraph, consuming a third physical row that
        // the panel geometry never budgeted — the last viewport row was then
        // clipped at 60 columns. Truncate both to the same content width with
        // the shared grapheme-safe ellipsis helper; the panel width is derived
        // from these lines, so the inner width can never be narrower.
        // Keep the dynamic suffix (` · mode · activity · model`) even when a
        // long label overflows: truncate only the label, then append the
        // suffix. Truncating the whole header dropped the activity the top bar
        // exists to show.
        let label = transcript
            .label
            .as_deref()
            .unwrap_or(&transcript.child_session_id);
        let suffix = format!(" · {mode_text} · {status_text}{model_suffix}");
        let suffix_width = Line::from(suffix.clone()).width();
        let label_budget = width.max(1).saturating_sub(suffix_width);
        let label_text = if label_budget == 0 {
            String::new()
        } else {
            crate::render::frame::truncate_nowrap_line(Line::from(label.to_string()), label_budget)
                .to_string()
        };
        let header = crate::render::frame::truncate_nowrap_line(
            Line::from(Span::styled(
                format!("{label_text}{suffix}"),
                Style::default()
                    .fg(crate::theme::palette().accent_info)
                    .add_modifier(Modifier::BOLD),
            )),
            width.max(1),
        );
        let mut lines = vec![header];
        lines.push(crate::render::frame::truncate_nowrap_line(
            Line::from(Span::styled(hint, crate::theme::muted())),
            width.max(1),
        ));
        if height <= 2 {
            return lines.into_iter().take(height).collect();
        }
        let viewport = transcript
            .model
            .viewport(width.max(1) as u16, height.saturating_sub(2) as u16);
        lines.extend(viewport.rows);
        lines.truncate(height);
        lines
    }

    pub fn work_running_line(&self, width: usize) -> Option<Line<'static>> {
        let (members, commands, external) = self
            .team_panel
            .as_ref()
            .map_or((0, 0, 0), |panel| panel.background_counts());
        let shell = self
            .user_terminal
            .has_background(self.session_id.as_deref());
        let mut parts = Vec::new();
        if members > 0 {
            let key = if members == 1 {
                k::WORK_ACTIVE_MEMBERS_ONE
            } else {
                k::WORK_ACTIVE_MEMBERS
            };
            parts.push(tw!(key, "n" => members.to_string()));
        }
        if external > 0 {
            parts.push(tw!(k::WORK_ACTIVE_EXTERNAL, "n" => external.to_string()));
        }
        if commands > 0 {
            let key = if commands == 1 {
                k::WORK_ACTIVE_COMMANDS_ONE
            } else {
                k::WORK_ACTIVE_COMMANDS
            };
            parts.push(tw!(key, "n" => commands.to_string()));
        }
        if !parts.is_empty() {
            parts.push("/team".to_owned());
        }
        if shell {
            parts.push(tr(k::USER_TERMINAL_BACKGROUND).to_owned());
        }
        if parts.is_empty() {
            return None;
        }
        let mut text = format!("◎ {}", parts.join(" · "));
        if UnicodeWidthStr::width(text.as_str()) > width {
            text = match (members + commands + external > 0, shell) {
                (true, true) => "◎ /team · /shell",
                (true, false) => "◎ /team",
                _ => "◎ /shell",
            }
            .into();
        }
        Some(Line::styled(text, crate::theme::muted()))
    }
}
