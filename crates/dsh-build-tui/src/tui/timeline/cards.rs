//! Blocking cards, keyboard ownership, and parked-card presentation.

use super::*;

impl TimelineModel {
    pub fn blocking_lines(&self) -> Vec<Line<'static>> {
        // Fullscreen reserves space for the interaction that currently owns
        // input. Do not prefix it with already answered/future question items:
        // a fixed-height prefix can otherwise hide the actionable item. A
        // parked card keeps rendering (with the Tab-return hint).
        if let Some(question) = self.questions.last() {
            return current_question_lines(question, self.blocking_parked, usize::MAX);
        }
        if let Some(approval) = self.approvals.front() {
            return approval_card_lines(approval, self.blocking_parked, usize::MAX);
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
        if let Some(question) = self.questions.last() {
            let mut logical = current_question_lines(question, self.blocking_parked, width);
            if let Some(cancel) = self.card_cancel_segment(draft_empty)
                && let Some(footer) = logical.last_mut()
            {
                append_question_cancel_hint(footer, cancel);
            }
            if self.screen_mode == ScreenMode::Fullscreen
                && let Some(footer) = logical.last_mut()
            {
                crate::tui::pickers::question_buttons(
                    question,
                    footer,
                    self.blocking_parked,
                    width,
                );
            }
            return question_rows(&logical, width).len();
        }
        if let Some(approval) = self.approvals.front_mut()
            && !self.blocking_parked
        {
            return approval_rows(approval, self.blocking_parked, width);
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
        if let Some(question) = self.questions.last_mut() {
            if let Some(review) = &mut question.review {
                return review.lines(width, height, self.blocking_parked);
            }
            if self.screen_mode != ScreenMode::Fullscreen {
                question.layout = Default::default();
                question.press = None;
            }
            return question_window(question, self.blocking_parked, width, height, cancel_hint);
        }
        if let Some(approval) = self.approvals.front_mut() {
            return if self.blocking_parked {
                Vec::new()
            } else {
                approval_window(approval, false, width, height)
            };
        }
        self.blocking_lines().into_iter().take(height).collect()
    }


    pub(crate) fn card_unparked(&self) -> bool {
        self.blocking_card_visible() && !self.blocking_parked
    }

    /// A blocking card owns the keyboard (approval or question pending and the
    /// keyboard not parked). Input is routed to the card; the composer and the
    /// Timeline navigation are suspended until Tab hands it back.
    pub fn card_keyboard(&self) -> bool {
        self.card_unparked() && !self.presentation.viewer().is_some_and(|v| v.detached)
    }

    pub(crate) fn active_freeform_question(&mut self) -> Option<&mut PendingQuestion> {
        if !self.card_keyboard()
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
        let front_visible = card_visible
            && self.questions.is_empty()
            && !self.blocking_parked
            && !self.card_hidden();
        let mut waits = HashMap::new();
        for (index, card) in self.approvals.iter().enumerate() {
            match card.candidates.as_slice() {
                [id] if index != 0 || !front_visible => {
                    waits.insert(*id, ApprovalWait::Label);
                }
                ids => {
                    for &id in ids {
                        waits.entry(id).or_insert(ApprovalWait::Silent);
                    }
                }
            }
        }
        waits
    }

    pub fn has_pending_approval(&self) -> bool {
        !self.approvals.is_empty()
    }

    pub fn has_pending_questions(&self) -> bool {
        !self.questions.is_empty()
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
        self.blocking_parked = true;
        if let Some(question) = self.questions.last_mut() {
            question.paste_target = None;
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
        self.blocking_parked = false;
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
        self.blocking_parked
    }

    /// 生命周期: park 标志只属于「当前这张」阻塞卡。
    /// 任何清空/替换卡片的事件都必须随卡片一起摘掉标志，否则它会跨 turn 边界
    /// 泄漏——下一张卡渲染出来但 `card_keyboard()` 仍为 false（打字+Enter 被
    /// 当成追发消息而不是回答），底部条也继续挂着失效的「Tab 返回卡片」。
    pub(super) fn reset_blocking_park(&mut self) {
        self.blocking_parked = false;
    }

    /// True while a blocking card owns the keyboard but the frame cannot show
    /// it: the project's existing tiny-terminal threshold (<24x7) is the same
    /// gate the selection modals use, so an invisible card pauses mutating
    /// keys instead of answering from a surface the user cannot read.
    pub(crate) fn card_hidden(&self) -> bool {
        self.card_keyboard() && self.tiny_terminal()
    }

    /// The parked chat draft can be cleared from an active approval or a
    /// choice card. A free-text question owns its own editor.
    pub(crate) fn card_cancel_segment(&self, draft_empty: bool) -> Option<&'static str> {
        (self.card_keyboard()
            && !draft_empty
            && self
                .questions
                .last()
                .is_none_or(|question| question.current_has_options()))
        .then(|| tr(k::KEYS_QUESTION_BAR_CLEAR))
    }

    /// A blocking approval/question card is visible in either screen mode
    /// (parked cards still render and still own the decision surface). Minimal
    /// collapses the composer toward its three-row floor while a card is
    /// pending.
    pub fn blocking_card_visible(&self) -> bool {
        self.has_pending_approval() || !self.questions.is_empty()
    }
}
