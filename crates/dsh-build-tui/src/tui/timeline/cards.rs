//! Blocking cards, keyboard ownership, and parked-card presentation.

use super::*;
use crate::blocks::QuestionPhase;
use crate::dto::RequestBinding;

impl TimelineModel {
    pub(super) fn clear_interactions(&mut self) {
        self.approvals.clear();
        self.approval_parked = false;
        self.approval_focus = 0;
        self.stash_plan_reviews();
        self.questions.clear();
    }

    /// Audit entries are durable and carry a different ID. Only a live
    /// control belonging to this window can create or settle a card.
    pub(super) fn apply_interaction(&mut self, ev: &PresentationEvent, minimal: bool) -> bool {
        if !ev.is_control()
            || !matches!(
                ev.kind.as_str(),
                kind::QUESTION
                    | kind::QUESTION_SETTLED
                    | kind::PLAN_REVIEW_SETTLED
                    | kind::APPROVAL_REQUEST
                    | kind::APPROVAL_DECIDED
            )
        {
            return false;
        }
        if ev.session_id != self.session_id
            || ev.payload["instance"].as_str() != self.instance.as_deref()
        {
            return true;
        }
        if ev.kind == kind::QUESTION {
            if let Some(question) = PendingQuestion::from_payload(&ev.payload) {
                self.receive_question(question, minimal);
            }
            return true;
        }
        let Some(binding) = RequestBinding::read(&ev.payload) else {
            return true;
        };
        let outcome = ev.payload["outcome"].as_str().unwrap_or_default();
        match ev.kind.as_str() {
            kind::APPROVAL_REQUEST => self.receive_approval(binding, &ev.payload, minimal),
            kind::APPROVAL_DECIDED => self.settle_approval(binding, outcome, minimal),
            kind::PLAN_REVIEW_SETTLED => self.settle_plan_review(&binding, outcome),
            kind::QUESTION_SETTLED => {
                if let Some(index) = self
                    .questions
                    .iter()
                    .position(|q| q.review.is_none() && q.binding == binding)
                {
                    if matches!(outcome, "expired" | "timeout") {
                        let q = &mut self.questions[index];
                        q.phase = if outcome == "expired" {
                            QuestionPhase::Expired
                        } else {
                            if let Some(id) = ev.payload["nextRequestId"]
                                .as_str()
                                .filter(|id| !id.is_empty())
                            {
                                q.binding.request_id = id.to_owned();
                                q.binding.revision = 1;
                            }
                            QuestionPhase::Open
                        };
                        q.parked = true;
                        q.sent = false;
                        q.preview = false;
                        q.expires_at = None;
                        q.reset_layout();
                        self.questions.sort_by_key(|q| q.phase.blocking());
                    } else {
                        self.questions.remove(index);
                    }
                    self.release_frontier_if_unblocked();
                }
            }
            _ => {}
        }
        true
    }

    fn receive_question(&mut self, mut question: PendingQuestion, minimal: bool) {
        if let Some(previous) = self
            .questions
            .iter_mut()
            .find(|q| q.binding.request_id == question.binding.request_id)
        {
            previous.update(question);
            return;
        }
        if question.phase.blocking() {
            self.presentation.break_tool_group();
            if minimal && question.review.is_none() {
                self.block_frontier();
            }
            if let Some(previous) = self.questions.last_mut() {
                previous.paste_target = None;
                previous.press = None;
            }
            self.restore_plan_review(&mut question);
            self.questions.push(question);
        } else {
            // Projection updates never take the keyboard away from a live request.
            self.questions.insert(0, question);
        }
    }

    fn receive_approval(
        &mut self,
        binding: RequestBinding,
        payload: &serde_json::Value,
        minimal: bool,
    ) {
        if self
            .approvals
            .iter()
            .any(|card| card.binding.request_id == binding.request_id)
        {
            return;
        }
        let Some(tool) = payload["toolName"].as_str() else {
            return;
        };
        let call = binding.call_id.clone();
        self.approvals.push_back(PendingApproval {
            binding,
            sent: false,
            ambiguous_call: false,
            node_id: None,
            tool_name: tool.to_owned(),
            reason: payload["displayReason"]["en"]
                .as_str()
                .or_else(|| payload["reason"].as_str())
                .map(str::to_owned),
            reason_zh: payload["displayReason"]["zh"].as_str().map(str::to_owned),
            preview: None,
            patch_targets: Vec::new(),
            argument_lines: None,
            argument_wrap: None,
            expanded: false,
            scroll: 0,
            view_rows: 0,
            scroll_max: 0,
            buttons: Vec::new(),
            cursor: usize::from(tool == "apply_patch"),
            hint_shown: true,
        });
        self.refresh_approval_details(call.as_deref());
        self.notify_pending
            .push(crate::notify::NotifyEvent::ApprovalArrived {
                tool: tool.to_owned(),
            });
        if minimal {
            self.block_frontier();
        }
        self.status = AgentStatus::WaitingApproval;
    }

    /// The control tier can precede its tool/call. Re-evaluate only that call,
    /// dropping unprovable details when a duplicate appears on either side.
    pub(super) fn refresh_approval_details(&mut self, call_id: Option<&str>) {
        let Some(call) = call_id.filter(|id| !id.trim().is_empty()) else {
            return;
        };
        let unique = self
            .approvals
            .iter()
            .filter(|card| card.binding.call_id.as_deref() == Some(call))
            .count()
            == 1;
        for card in self
            .approvals
            .iter_mut()
            .filter(|card| card.binding.call_id.as_deref() == Some(call))
        {
            card.ambiguous_call |= !unique;
            let mut detail = if !card.ambiguous_call {
                self.presentation
                    .approval_call_detail(call, &card.tool_name)
            } else {
                None
            };
            card.node_id = detail.as_ref().map(|d| d.node_id);
            card.argument_lines = detail
                .as_ref()
                .and_then(|d| d.arguments.as_deref())
                .map(prepare_approval_argument_lines);
            card.patch_targets = detail
                .as_mut()
                .map_or_else(Vec::new, |d| std::mem::take(&mut d.patch_targets));
            card.preview = detail.map(|d| d.preview);
            card.expanded = false;
            card.argument_wrap = None;
            card.scroll = 0;
        }
    }

    fn settle_approval(&mut self, binding: RequestBinding, outcome: &str, minimal: bool) {
        let Some(index) = self
            .approvals
            .iter()
            .position(|card| card.binding == binding)
        else {
            return;
        };
        let card = self.approvals.remove(index).unwrap();
        if index < self.approval_focus || self.approval_focus == self.approvals.len() {
            self.approval_focus = self.approval_focus.saturating_sub(1);
        }
        if outcome != "allowed-once"
            && let Some(id) = card.node_id
        {
            self.presentation.stop_approval_activity(id);
        }
        if minimal {
            self.queue_commit(PendingCommit::Marker(format!(
                "? approval · {} · {}",
                card.tool_name, outcome
            )));
        }
        if self.approvals.is_empty() {
            self.approval_parked = false;
            self.release_frontier_if_unblocked();
            if self.status == AgentStatus::WaitingApproval {
                self.status = AgentStatus::Running;
                self.notify_pending
                    .push(crate::notify::NotifyEvent::ApprovalResumed);
            }
        }
    }

    pub(crate) fn question_focused(&self) -> bool {
        self.questions
            .last()
            .is_some_and(|q| q.phase.blocking() || self.approvals.is_empty())
    }

    /// Navigate requests of equal priority without sending or losing a draft.
    pub(crate) fn cycle_question(&mut self, forward: bool) {
        let start = self.questions.partition_point(|q| !q.phase.blocking());
        let group = if start < self.questions.len() {
            &mut self.questions[start..]
        } else {
            &mut self.questions[..]
        };
        if group.len() < 2 {
            return;
        }
        let previous = group.last_mut().unwrap();
        previous.press = None;
        previous.paste_target = None;
        previous.parked = true;
        if forward {
            group.rotate_right(1);
        } else {
            group.rotate_left(1);
        }
        self.unpark_blocking_card();
        self.dirty = true;
    }

    pub(super) fn approval_position(&self) -> (usize, usize) {
        (self.approval_focus + 1, self.approvals.len())
    }

    /// These messages belong to the request even when activity is hidden
    /// or the narrow composer has no room for its running label.
    pub(super) fn question_context(&self) -> String {
        let Some(current) = self.questions.last() else {
            return String::new();
        };
        let mut labels = Vec::new();
        if self.question_focused() && !current.phase.blocking() {
            let pending = self
                .questions
                .iter()
                .filter(|q| q.phase == QuestionPhase::Continued && !q.may_wake)
                .count();
            if pending > 0 {
                labels.push(tw!(k::QUESTION_PENDING, "n" => pending));
            }
        }
        if (!self.question_focused() || current.phase != QuestionPhase::Queued)
            && self
                .questions
                .iter()
                .any(|q| q.phase == QuestionPhase::Queued)
        {
            labels.push(tr(k::QUESTION_QUEUED).to_owned());
        }
        let count = self
            .questions
            .iter()
            .rev()
            .take_while(|q| q.phase.blocking() == current.phase.blocking())
            .count();
        if count > 1 && self.question_focused() && !current.parked {
            labels.push(tw!(k::QUESTION_SWITCH, "n" => count));
        }
        labels.join(" · ")
    }

    pub fn blocking_lines(&self) -> Vec<Line<'static>> {
        // Fullscreen reserves space for the interaction that currently owns
        // input. Do not prefix it with already answered/future question items:
        // a fixed-height prefix can otherwise hide the actionable item. A
        // parked card keeps rendering (with the Tab-return hint).
        if self.question_focused()
            && let Some(question) = self.questions.last()
        {
            return current_question_lines(
                question,
                question.parked,
                usize::MAX,
                self.question_context(),
            );
        }
        if let Some(approval) = self.approvals.get(self.approval_focus) {
            return approval_card_lines(
                approval,
                self.approval_position(),
                self.approval_parked,
                usize::MAX,
            );
        }
        Vec::new()
    }

    /// Fullscreen blocking-card height at `width`: questions and approvals
    /// wrap to physical rows before the layout budget is taken (
    /// the expanded approval arguments can be long); other surfaces keep
    /// their logical line count.
    pub(crate) fn blocking_row_count(&mut self, width: usize, draft_empty: bool) -> usize {
        if let Some(rows) = self.plan_review_rows(width) {
            return rows;
        }
        if self.question_focused()
            && let Some(question) = self.questions.last()
        {
            let mut logical =
                current_question_lines(question, question.parked, width, self.question_context());
            if let Some(cancel) = self.card_cancel_segment(draft_empty)
                && let Some(footer) = logical.last_mut()
            {
                append_question_cancel_hint(footer, cancel);
            }
            if self.screen_mode == ScreenMode::Fullscreen
                && let Some(footer) = logical.last_mut()
            {
                crate::tui::pickers::question_buttons(question, footer, question.parked, width);
            }
            return question_rows(&logical, width).len();
        }
        if let Some(approval) = self.approvals.get_mut(self.approval_focus)
            && !self.approval_parked
        {
            return approval_rows(approval, self.approval_parked, width);
        }
        0
    }

    /// Question and approval bodies are wrapped before budgeting; the
    /// approval card additionally keeps its decision rows and key hint (and,
    /// when expanded, the Ctrl+F/scroll footer) pinned while the argument
    /// body is windowed; the window also records its body viewport so the
    /// page keys can step by exactly one visible page.
    pub(crate) fn bounded_blocking_lines(
        &mut self,
        width: usize,
        height: usize,
        draft_empty: bool,
    ) -> Vec<Line<'static>> {
        if self.reading_plan() {
            return Vec::new();
        }
        let cancel_hint = self.card_cancel_segment(draft_empty);
        let context = self.question_context();
        if self.question_focused()
            && let Some(question) = self.questions.last_mut()
        {
            if let Some(review) = &mut question.review {
                return review.lines(width, height, question.parked);
            }
            if self.screen_mode != ScreenMode::Fullscreen {
                question.layout = Default::default();
                question.press = None;
            }
            return question_window(
                question,
                question.parked,
                width,
                height,
                cancel_hint,
                context,
            );
        }
        let position = self.approval_position();
        if let Some(approval) = self.approvals.get_mut(self.approval_focus) {
            return if self.approval_parked {
                Vec::new()
            } else {
                approval_window(approval, position, false, width, height)
            };
        }
        self.blocking_lines().into_iter().take(height).collect()
    }


    pub(crate) fn card_unparked(&self) -> bool {
        self.blocking_card_visible() && !self.blocking_parked()
    }

    /// A blocking card owns the keyboard (approval or question pending and the
    /// keyboard not parked). Input is routed to the card; the composer and the
    /// Timeline navigation are suspended until Tab hands it back.
    pub fn card_keyboard(&self) -> bool {
        self.card_unparked() && !self.presentation.viewer().is_some_and(|v| v.detached)
    }

    pub(crate) fn active_freeform_question(&mut self) -> Option<&mut PendingQuestion> {
        if !self.question_focused()
            || !self.card_keyboard()
            || self.card_hidden()
            || self.selection_modal_open()
            || self.shortcuts_open
            || self.user_terminal.is_open()
        {
            return None;
        }
        let question = self.questions.last_mut()?;
        (question.review.is_none() && question.cursor_on_custom()).then_some(question)
    }

    pub(crate) fn approval_waits(
        &self,
        card_visible: bool,
    ) -> HashMap<u64, crate::fullscreen::ApprovalWait> {
        use crate::fullscreen::ApprovalWait;
        let visible = card_visible
            && !self.question_focused()
            && !self.approval_parked
            && !self.card_hidden();
        self.approvals
            .iter()
            .enumerate()
            .filter_map(|(index, card)| {
                let waiting = if visible && index == self.approval_focus {
                    ApprovalWait::Silent
                } else {
                    ApprovalWait::Label
                };
                Some((card.node_id?, waiting))
            })
            .collect()
    }

    pub fn has_pending_approval(&self) -> bool {
        !self.approvals.is_empty()
    }

    pub fn has_pending_questions(&self) -> bool {
        !self.questions.is_empty()
    }

    /// An expired blocking ask no longer has a callback or an owner who can
    /// remove it. Let the user close that receipt after reading the draft.
    pub(crate) fn close_or_park_question(&mut self) {
        if self
            .questions
            .last()
            .is_some_and(|q| q.phase == QuestionPhase::Expired)
        {
            self.questions.pop();
        } else {
            self.park_blocking_card();
        }
    }

    /// Esc ladder: park the blocking card — the keyboard returns to the
    /// COMPOSER so typing works immediately; the card stays pending on screen.
    /// Supersede: grok parks to its Scrollback
    /// pane because that pane accepts text there; dsh-build's Fullscreen
    /// Timeline focus swallows keys with no text path, which stranded the
    /// keyboard when a card arrived mid-browse. Park therefore forces
    /// Fullscreen focus back to Composer if it was left on the Timeline. Tab
    /// hands the keyboard back to the card.
    pub(crate) fn park_blocking_card(&mut self) {
        if self.question_focused() {
            let q = self.questions.last_mut().unwrap();
            q.parked = true;
            q.paste_target = None;
            q.press = None;
        } else if self.has_pending_approval() {
            self.approval_parked = true;
        }
        if self.screen_mode() == ScreenMode::Fullscreen {
            if !self
                .presentation
                .viewer()
                .is_some_and(|v| v.uses_work_surface())
            {
                self.presentation.close_viewer();
            }
            if self.fullscreen_focus() == FullscreenFocus::Timeline {
                self.presentation_mut().toggle_focus();
            }
        }
    }

    /// Tab hands the keyboard back to the card (Unpark). Focus returns to
    /// the Composer so the header never claims the Timeline while the card
    /// owns all input.
    pub(crate) fn unpark_blocking_card(&mut self) {
        if self.question_focused() {
            self.questions.last_mut().unwrap().parked = false;
        } else {
            self.approval_parked = false;
        }
        if let Some(question) = self.active_freeform_question() {
            question.reveal_cursor();
        }
        if self.screen_mode() == ScreenMode::Fullscreen
            && self.fullscreen_focus() == FullscreenFocus::Timeline
        {
            self.presentation_mut().toggle_focus();
        }
    }

    pub fn blocking_parked(&self) -> bool {
        if self.question_focused() {
            self.questions.last().unwrap().parked
        } else {
            self.approval_parked
        }
    }

    /// True while a blocking card owns the keyboard but the frame cannot show
    /// it: the project's existing tiny-terminal threshold (<24x7) is the same
    /// gate the selection modals use, so an invisible card pauses mutating
    /// keys instead of answering from a surface the user cannot read.
    pub(crate) fn card_hidden(&self) -> bool {
        self.card_keyboard() && self.tiny_terminal()
    }

    /// Ctrl+C belongs to the feedback or custom answer editor first.
    pub(crate) fn card_cancel_segment(&self, draft_empty: bool) -> Option<&'static str> {
        (self.card_keyboard()
            && !draft_empty
            && !self.has_plan_review()
            && (!self.question_focused()
                || !self
                    .questions
                    .last()
                    .is_some_and(PendingQuestion::cursor_on_custom)))
        .then(|| tr(k::KEYS_QUESTION_BAR_CLEAR))
    }

    /// A parked late-reply notice leaves work, typing and quitting available.
    /// Live callbacks still own a decision even while parked.
    pub fn blocking_card_visible(&self) -> bool {
        self.waiting_for_user() || self.questions.last().is_some_and(|q| !q.parked)
    }
}
