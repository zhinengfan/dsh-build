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
        if let Some((title, body)) = self.submission_queue.take_view_request() {
            self.presentation.open_text_viewer(title, body);
        }
        if result.dirty || result.consumed || result.action.is_some() {
            self.dirty = true;
            return Some(result);
        }
        None
    }

    /// Dynamic focused-queue hint: only capabilities the selected row really
    /// has are named. Empty/absent selections fall back to plain navigation.
    pub fn queue_focused_hint(&self) -> String {
        let (editable, steerable, cancellable, viewable) =
            self.submission_queue.selected_capabilities();
        let compact = self
            .terminal_area
            .is_some_and(|area| SubmissionQueue::compact_at(area.width.saturating_sub(2) as usize));
        // On a narrow terminal the one-row bar clips its tail. The compact
        // menu is the primary pointer/touch path there, so name it before the
        // per-row accelerators instead of after them. An open menu already
        // carries its own navigation footer.
        let mut parts = if self.submission_queue.menu_open() {
            vec![tr(k::QUEUE_FOOTER_MENU).to_string()]
        } else {
            let mut base = vec![tr(k::KEYS_QUEUE_FOCUSED).to_string()];
            if compact {
                base.push(tr(k::KEYS_QUEUE_MENU).to_string());
            }
            base
        };
        if viewable {
            parts.push(tr(k::KEYS_QUEUE_VIEW).to_string());
        }
        if editable {
            parts.push(tr(k::KEYS_QUEUE_EDIT).to_string());
        }
        if steerable {
            parts.push(tr(k::KEYS_QUEUE_STEER).to_string());
        }
        if cancellable {
            parts.push(tr(k::KEYS_QUEUE_CANCEL).to_string());
        }
        parts.join(" · ")
    }

    /// Bottom-bar entry while the queue is visible but the composer/Timeline
    /// still owns input. Stage 4 retired the Ctrl+; / Ctrl+4 chords, so
    /// `/queue` is the one (and only) named entry.
    pub fn queue_entry_hint(&self) -> Option<String> {
        if !self.submission_queue.is_open() || self.submission_queue.items().is_empty() {
            return None;
        }
        if self.queue_has_keyboard() {
            return None;
        }
        Some(tw!(
            k::KEYS_QUEUE_ENTRY,
            "n" => self.submission_queue.items().len()
        ))
        .map(|text: String| text.to_string())
    }


    /// 队列行级编辑态。
    pub fn queue_editing(&self) -> Option<&QueueEditState> {
        self.queue_editing.as_ref()
    }

    /// Capture the composer before queue editing, including an empty draft.
    fn capture_queue_edit_restore(&mut self, textarea: &TextArea) {
        self.queue_edit_restore = Some(self.capture_editor_draft(textarea));
    }

    /// 编辑取消/退出时无条件还原编辑前 composer 状态（空 → 清空）。
    /// 返回是否还原（有快照即 true，无论快照是否为空）。
    fn restore_queue_edit_restore(&mut self, textarea: &mut TextArea) -> bool {
        let Some(stash) = self.queue_edit_restore.take() else {
            return false;
        };
        self.apply_draft_stash(textarea, stash);
        true
    }

    /// 帧循环顶部消费 `queue_edit_load`：保存编辑前快照 → 回装条目全文 → 进入
    /// 编辑态。面板转 visible-only（编辑期间键盘归 composer，Grok
    /// set_active_pane(Prompt) 同义）。返回是否进入编辑。
    pub fn consume_queue_edit_load(&mut self, textarea: &mut TextArea) -> bool {
        // one edit at a time. While an edit is
        // active, a second target is refused (the apply arm already showed the
        // visible hint). Before the first consume, the composer has not been
        // captured, so the pending slot always holds the user's LAST `e`.
        if self.queue_editing.is_some() {
            self.pending_queue_edit_load.clear();
            return false;
        }
        if self.pending_queue_edit_load.is_empty() {
            return false;
        }
        // Revalidate against the CURRENT snapshot and use the LAST target that
        // is still editable. A later target that was claimed between `e` and
        // the TS round-trip must not discard the earlier valid intent.
        let chosen = std::mem::take(&mut self.pending_queue_edit_load)
            .into_iter()
            .rev()
            .find(|(id, _)| {
                self.submission_queue
                    .items()
                    .iter()
                    .find(|item| &item.id == id)
                    .is_some_and(|item| item.editable)
            });
        let Some((id, text)) = chosen else {
            self.command_hint = Some(CommandHint::new(
                tr(k::INFO_QUEUE_EDIT_UNAVAILABLE),
                HintOutcome::Warning,
            ));
            return false;
        };
        // A stale latch/receipt from a previous edit must never cancel this new
        // edit or clear its warning later.
        self.pending_queue_edit_exit = false;
        self.queue_edit_receipt = None;
        self.clear_queue_edit_warnings();
        self.capture_queue_edit_restore(textarea);
        textarea.set_text(&text);
        textarea.clear_history();
        textarea.set_cursor(text.len());
        // Set the edit state BEFORE recomputing composer menus: a loaded row
        // whose text starts with `/`, `!` or `@` must not open a popup.
        // Reserve a gap when starting a new edit so a late result from the
        // previous edit (ending at the current global sequence) can never match
        // this edit before its first write.
        if self.queue_edit_seq > 0 {
            self.queue_edit_seq = self.queue_edit_seq.saturating_add(1);
        }
        let seq_base = self.queue_edit_seq;
        self.queue_editing = Some(QueueEditState {
            id,
            original: text.clone(),
            last_synced: text,
            last_seq: seq_base,
            unavailable_frames: 0,
        });
        self.sync_composer_after_edit(textarea);
        // 面板降为 visible-only：编辑期间不再劫持键盘。
        self.submission_queue.make_visible_only();
        // visible-only 只解决「面板不夺键」——键盘
        // 所有权真正归 composer 还需要焦点在场（`composer_owns_text_input`
        // 是焦点判定）。焦点若停在 Timeline（用户回读期间 Tab 过去），Esc 会
        // 落进 busy-Esc 取消臂误杀回合、再经 DSH cancel 默认清掉队列。照
        // Grok enter_queue_edit 的 set_active_pane(Prompt) 把焦点一并归还
        // （Minimal 无焦点概念，跳过）。
        if self.screen_mode() == ScreenMode::Fullscreen {
            self.fullscreen_mut().set_focus(FullscreenFocus::Composer);
        }
        true
    }

    /// 帧循环顶部消费「编辑条目已消失」：退出编辑、还原编辑前 composer
    /// （Grok cancel_editing_queued_for_lost_row 同语义：无条件还原）。
    /// 条目的消费可能是回合结束的正常 claim，也可能是 host 取消；无论哪种，
    /// 用户已经看到它离开队列，因此安静退出：不重述内部写回状态、不声称
    /// 投递结果。 明确要求正常发出场景不要文字提醒；未写回
    /// 的编辑文本丢失已被接受，只有编辑前草稿必须还原。
    ///
    /// a latch must be revalidated against the LATEST
    /// snapshot and bound to the current edit. A staged handoff briefly shows
    /// the row as `preparing` and then re-inserts the same id as editable; a
    /// present-but-not-editable row therefore needs two consecutive frame-top
    /// checks before it is treated as lost (a missing row still exits at once).
    /// Finishing an edit clears the latch, so a stale flag can never cancel the
    /// next edit.
    pub fn consume_queue_edit_exit(&mut self, textarea: &mut TextArea) -> bool {
        if !self.pending_queue_edit_exit {
            return false;
        }
        let Some(edit) = self.queue_editing.as_ref() else {
            self.pending_queue_edit_exit = false;
            return false;
        };
        let row = self
            .submission_queue
            .items()
            .iter()
            .find(|item| item.id == edit.id);
        if row.is_some_and(|item| item.editable) {
            self.pending_queue_edit_exit = false;
            if let Some(edit) = self.queue_editing.as_mut() {
                edit.unavailable_frames = 0;
            }
            return false;
        }
        if row.is_some() {
            let frames = {
                let edit = self.queue_editing.as_mut().expect("edit checked above");
                edit.unavailable_frames = edit.unavailable_frames.saturating_add(1);
                edit.unavailable_frames
            };
            if frames < 2 {
                return false;
            }
        }
        self.queue_editing.take();
        self.pending_queue_edit_exit = false;
        self.queue_edit_receipt = None;
        self.restore_queue_edit_restore(textarea);
        // a row consumed at a turn boundary is the
        // normal send the user already saw. Exit quietly: no LOST recap, no
        // delivery claim, no internal write details. The pre-edit composer
        // draft is still restored; losing the in-progress edit text is the
        // accepted behavior.
        self.clear_queue_edit_warnings();
        true
    }

    /// Show a concise real write error while the edit is still open. The user
    /// needs to know their live save is not landing; the message names no host
    /// internals and makes no delivery claim.
    pub(super) fn show_queue_edit_warning(&mut self, status: &str) {
        let message = match status {
            "unavailable" => tr(k::INFO_QUEUE_EDIT_WRITE_UNAVAILABLE),
            "invalid" => tr(k::INFO_QUEUE_EDIT_WRITE_INVALID),
            _ => tr(k::INFO_QUEUE_EDIT_WRITE_FAILED),
        };
        self.command_hint = Some(CommandHint::new(message, HintOutcome::Warning));
    }

    /// The edit ended normally but the final write really failed (the row was
    /// not consumed; it could not be saved). One concise line, no internal
    /// reasons and no invented recovery.
    pub(super) fn show_queue_edit_final_failure(&mut self) {
        self.command_hint = Some(CommandHint::new(
            tr(k::INFO_QUEUE_EDIT_FINAL_FAILED),
            HintOutcome::Warning,
        ));
    }

    /// Clear notices produced by the queue edit flow only; unrelated command
    /// feedback must survive.
    pub(super) fn clear_queue_edit_warnings(&mut self) {
        let is_edit_notice = self.command_hint.as_ref().is_some_and(|hint| {
            matches!(
                hint.text.as_str(),
                text if text == tr(k::INFO_QUEUE_EDIT_WRITE_FAILED)
                    || text == tr(k::INFO_QUEUE_EDIT_WRITE_UNAVAILABLE)
                    || text == tr(k::INFO_QUEUE_EDIT_WRITE_INVALID)
                    || text == tr(k::INFO_QUEUE_EDIT_FINAL_FAILED)
                    || text == tr(k::INFO_QUEUE_EDIT_EMPTY)
            )
        });
        if is_edit_notice {
            self.command_hint = None;
        }
    }

    /// test/诊断面：lost-row 退出是否已排定（loop-top 前观察）。
    #[doc(hidden)]
    pub fn queue_edit_exit_pending(&self) -> bool {
        self.pending_queue_edit_exit
    }

    /// Frame-loop live sync: while a queue row is being edited, every composer
    /// change is written back to that same real queue row (staged lane draft /
    /// Inbox next-turn). Empty text is deliberately NOT written: the queue keeps
    /// its last non-empty content instead of receiving an empty pending turn.
    /// Called after `consume_queue_edit_load/exit`, before the action drain.
    pub fn take_queue_edit_sync(&mut self, textarea: &TextArea) -> Option<TuiAction> {
        let (id, text) = {
            let edit = self.queue_editing.as_ref()?;
            let text = textarea.text();
            if text.trim().is_empty() || text == edit.last_synced {
                return None;
            }
            (edit.id.clone(), text.to_string())
        };
        self.queue_edit_seq = self.queue_edit_seq.saturating_add(1);
        let seq = self.queue_edit_seq;
        if let Some(edit) = self.queue_editing.as_mut() {
            edit.last_seq = seq;
            edit.last_synced = text.clone();
        }
        Some(TuiAction::queue_edit_sync(id, text, seq))
    }

    /// 编辑态收尾（Esc/Enter 同义）：修改已经逐键写回真实队列，这里总是把
    /// 当前文本作为最后一笔发给 host（同文本由 host 去重），然后无条件还原
    /// 编辑前草稿。成功/失败的反馈只由 host 对这次真实写回的回执决定 ——
    /// Rust 不预判「已更新」；同文本回执为 `unchanged`，不会弹成功提示。
    /// 空文本不写回（队列保留上一次非空内容），并给中性安全提示。正常消费
    /// （taken/gone）安静；只有真实写回错误给一行简洁提示。
    pub fn finish_queue_edit(&mut self, textarea: &mut TextArea) -> Option<TuiAction> {
        let edit = self.queue_editing.take()?;
        // Finishing owns the end of this edit: a stale lost-row latch from the
        // same frame must not warn or cancel anything afterwards.
        self.pending_queue_edit_exit = false;
        let text = textarea.text().to_string();
        let empty_dropped = text.trim().is_empty();
        let sync = if empty_dropped {
            // No text to write: the queue keeps its previous non-empty
            // content. No receipt is retained — no write was sent, so a late
            // result belongs to an older attempt and must not rewrite anything.
            self.queue_edit_receipt = None;
            None
        } else {
            // Always retry the final text, even when it equals `last_synced`:
            // a prior per-keystroke write may have failed and only this final
            // attempt is toasted by the host.
            self.queue_edit_seq = self.queue_edit_seq.saturating_add(1);
            let seq = self.queue_edit_seq;
            self.queue_edit_receipt = Some(QueueEditReceipt {
                id: edit.id.clone(),
                seq,
            });
            let mut action = TuiAction::queue_edit_sync_final(edit.id.clone(), text.clone(), seq);
            // A final write can be host-deduped (`unchanged`) when the last
            // keystroke already landed. Only a net change from the row's
            // original text may show the success receipt; an untouched edit
            // stays silent.
            if text != edit.original {
                action.scope = Some("final-changed".into());
            }
            Some(action)
        };
        self.restore_queue_edit_restore(textarea);
        // finishing an edit hands the keyboard back to the still-visible
        // queue, not to the composer — the next `x`/`e`/Enter belongs to the
        // queue the user is looking at. An emptied queue has no keyboard by
        // construction, and the composer keeps its restored draft.
        self.submission_queue.open();
        // A per-keystroke failure warning described an edit that is now over
        // ("typing again writes it again" is no longer true). Clear it; the
        // final receipt either lands silently (consumed/saved) or reports one
        // concise real failure.
        self.clear_queue_edit_warnings();
        if empty_dropped {
            self.command_hint = Some(CommandHint::new(
                tr(k::INFO_QUEUE_EDIT_EMPTY),
                HintOutcome::Neutral,
            ));
        }
        sync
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
