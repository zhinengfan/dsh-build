use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use serde_json::Value;

use crate::dto::{RequestBinding, TuiAction};
use crate::fullscreen::BlockViewer;
use crate::i18n::{k, tr, tw};
use crate::tui::{PendingQuestion, QuestionItem, TextArea, TimelineModel, wrap_line};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Focus {
    #[default]
    Read,
    Approve,
    Continue,
    Close,
    Feedback,
    Preview,
    Previous,
}

impl Focus {
    fn label(self) -> &'static str {
        tr(match self {
            Self::Read => k::PLAN_REVIEW_READ,
            Self::Approve => k::PLAN_REVIEW_APPROVE,
            Self::Continue => k::PLAN_REVIEW_CONTINUE,
            Self::Close => k::PLAN_REVIEW_CLOSE,
            Self::Feedback => k::PLAN_REVIEW_FEEDBACK,
            Self::Preview => k::PLAN_REVIEW_PREVIEW,
            Self::Previous => k::PLAN_REVIEW_PREVIOUS,
        })
    }
}

#[derive(Debug)]
pub(crate) struct PlanReview {
    pub(crate) call_id: Option<String>,
    has_decline: bool,
    focus: Focus,
    reader: BlockViewer,
    full_view: Option<u64>,
    feedback: TextArea,
    previous: Option<String>,
    text_scroll: usize,
    text_max: usize,
}

/// Only editable data survives a switch. A freshly published request,
/// including its owner and revision, supplies all decision authority.
#[derive(Debug)]
pub(crate) struct SavedFeedback {
    session: String,
    instance: String,
    binding: Option<RequestBinding>,
    feedback: TextArea,
    previous: Option<String>,
    parked: bool,
    sent: bool,
}

pub(crate) enum ReviewKey {
    Stay,
    Park,
    OpenViewer,
    Copy(String),
    Decide {
        value: &'static str,
        text: Option<String>,
    },
}

const MAX_ROWS: usize = 12;

struct ReviewLayout {
    title: bool,
    title_policy: bool,
    body: usize,
    total: usize,
    footer: Vec<Line<'static>>,
}

impl ReviewLayout {
    fn height(&self) -> usize {
        usize::from(self.title) + self.body + self.footer.len()
    }
}

/// Wrap at key-and-verb boundaries so a narrow footer never strands a key.
fn key_rows(keys: &str, width: usize) -> Vec<Line<'static>> {
    let mut rows = Vec::new();
    let mut row = String::new();
    for segment in keys.split(" · ") {
        if !row.is_empty()
            && crate::selection::display_width(&row) + 3 + crate::selection::display_width(segment)
                > width
        {
            rows.push(Line::styled(
                std::mem::take(&mut row),
                crate::theme::muted(),
            ));
        }
        if !row.is_empty() {
            row.push_str(" · ");
        }
        row.push_str(&crate::selection::truncate(segment, width));
    }
    rows.push(Line::styled(row, crate::theme::muted()));
    rows
}

impl PlanReview {
    pub(crate) fn from_question(items: &[QuestionItem], questions: &[Value]) -> Option<Self> {
        let ([item], [raw]) = (items, questions) else {
            return None;
        };
        let intent = raw.get("intent")?;
        if intent.get("kind")?.as_str()? != "plan-review" || item.multi_select {
            return None;
        }
        let approve = intent.get("approve")?.as_str()?;
        if item.options.len() > 2 || !item.options.iter().any(|option| option.label == approve) {
            return None;
        }
        Some(Self {
            call_id: intent
                .get("callId")
                .and_then(Value::as_str)
                .map(String::from),
            has_decline: item.options.iter().any(|option| option.label != approve),
            focus: Focus::Read,
            full_view: None,
            reader: BlockViewer::markdown(item.detail.as_deref()?),
            feedback: TextArea::new(),
            previous: None,
            text_scroll: 0,
            text_max: 0,
        })
    }

    fn choices(&self) -> &[Focus] {
        if self.has_decline {
            &[Focus::Read, Focus::Approve, Focus::Continue, Focus::Close]
        } else {
            &[Focus::Read, Focus::Approve, Focus::Close]
        }
    }

    pub(crate) fn reset_focus(&mut self) {
        self.focus = Focus::Read;
    }

    pub(crate) fn input_position(&self) -> impl PartialEq + use<> {
        (
            self.focus,
            self.reader.selected(),
            self.reader.scroll(),
            self.text_scroll,
            self.feedback.text().to_owned(),
            self.feedback.cursor(),
        )
    }

    pub(crate) fn paste(&mut self, text: &str) -> bool {
        if self.focus != Focus::Feedback {
            return false;
        }
        let text = text
            .replace("\r\n", "\n")
            .replace('\r', "\n")
            .chars()
            .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
            .collect::<String>();
        if text.is_empty() {
            return false;
        }
        self.feedback.insert_str(&text);
        true
    }

    pub(crate) fn key(&mut self, key: &KeyEvent) -> ReviewKey {
        if key.kind == KeyEventKind::Release {
            return ReviewKey::Stay;
        }
        if key.code == KeyCode::Char('c') && key.modifiers == KeyModifiers::CONTROL {
            return ReviewKey::Park;
        }
        if key.code == KeyCode::Esc && key.modifiers.is_empty() {
            self.focus = match self.focus {
                Focus::Feedback => Focus::Continue,
                Focus::Preview => Focus::Feedback,
                Focus::Previous => Focus::Read,
                _ => {
                    self.reset_focus();
                    return ReviewKey::Park;
                }
            };
            return ReviewKey::Stay;
        }
        if self.focus == Focus::Feedback {
            if key.code == KeyCode::Enter && key.modifiers.is_empty() {
                if key.kind == KeyEventKind::Press && !self.feedback.text().trim().is_empty() {
                    self.focus = Focus::Preview;
                    self.text_scroll = 0;
                }
            } else {
                self.feedback.input(*key);
            }
            return ReviewKey::Stay;
        }
        if !key.modifiers.is_empty() && key.modifiers != KeyModifiers::SHIFT {
            return ReviewKey::Stay;
        }
        if matches!(self.focus, Focus::Preview | Focus::Previous) {
            let press = key.kind == KeyEventKind::Press && key.modifiers.is_empty();
            match key.code {
                KeyCode::Up => self.text_scroll = self.text_scroll.saturating_sub(1),
                KeyCode::Down => self.text_scroll = (self.text_scroll + 1).min(self.text_max),
                KeyCode::Home => self.text_scroll = 0,
                KeyCode::End => self.text_scroll = self.text_max,
                KeyCode::Enter if press && self.focus == Focus::Preview => {
                    return ReviewKey::Decide {
                        value: "continue",
                        text: Some(self.feedback.text().to_owned()),
                    };
                }
                KeyCode::Char('y') if press && self.focus == Focus::Previous => {
                    if let Some(text) = &self.previous {
                        return ReviewKey::Copy(text.clone());
                    }
                }
                KeyCode::Char('i')
                    if press && self.focus == Focus::Previous && self.has_decline =>
                {
                    if let Some(text) = &self.previous {
                        self.feedback.insert_str(text);
                        self.focus = Focus::Feedback;
                    }
                }
                _ => {}
            }
            return ReviewKey::Stay;
        }
        if key.kind == KeyEventKind::Press && key.modifiers.is_empty() {
            match key.code {
                KeyCode::Char('1') => {
                    return ReviewKey::Decide {
                        value: "approve",
                        text: None,
                    };
                }
                KeyCode::Char('2') if self.has_decline => {
                    self.focus = Focus::Feedback;
                    return ReviewKey::Stay;
                }
                KeyCode::Char('c') => {
                    return ReviewKey::Decide {
                        value: "close",
                        text: None,
                    };
                }
                KeyCode::Char('p') if self.previous.is_some() => {
                    self.focus = Focus::Previous;
                    self.text_scroll = 0;
                    return ReviewKey::Stay;
                }
                _ => {}
            }
        }
        match *key {
            KeyEvent {
                code: KeyCode::Tab | KeyCode::BackTab | KeyCode::Left | KeyCode::Right,
                modifiers,
                ..
            } if modifiers.is_empty() || modifiers == KeyModifiers::SHIFT => {
                let choices = self.choices();
                let current = choices
                    .iter()
                    .position(|focus| *focus == self.focus)
                    .unwrap_or(0);
                let stride = if matches!(key.code, KeyCode::BackTab | KeyCode::Left)
                    || modifiers == KeyModifiers::SHIFT
                {
                    choices.len() - 1
                } else {
                    1
                };
                self.focus = choices[(current + stride) % choices.len()];
            }
            KeyEvent {
                code: KeyCode::Enter,
                kind: KeyEventKind::Press,
                modifiers,
                ..
            } if modifiers.is_empty() => match self.focus {
                Focus::Read => return ReviewKey::OpenViewer,
                Focus::Approve => {
                    return ReviewKey::Decide {
                        value: "approve",
                        text: None,
                    };
                }
                Focus::Continue => self.focus = Focus::Feedback,
                Focus::Close => {
                    return ReviewKey::Decide {
                        value: "close",
                        text: None,
                    };
                }
                Focus::Feedback | Focus::Preview | Focus::Previous => {}
            },
            KeyEvent {
                code: KeyCode::Up, ..
            } if self.focus == Focus::Read => {
                self.reader.scroll_by(-1);
            }
            KeyEvent {
                code: KeyCode::Down,
                ..
            } if self.focus == Focus::Read => {
                self.reader.scroll_by(1);
            }
            KeyEvent {
                code: KeyCode::PageUp | KeyCode::PageDown | KeyCode::Home | KeyCode::End,
                ..
            } if self.focus == Focus::Read => {
                self.reader.handle_key(key);
            }
            _ => {}
        }
        ReviewKey::Stay
    }

    fn layout(&mut self, width: usize, height: usize, parked: bool) -> ReviewLayout {
        let height = height.min(MAX_ROWS);
        if parked || width == 0 || height == 0 {
            let mut footer = Vec::new();
            if width > 0 && height > 0 {
                footer.extend(wrap_line(
                    &Line::styled(tr(k::PLAN_REVIEW_PARKED), crate::theme::muted()),
                    width,
                ));
                if self.previous.is_some() {
                    footer.extend(wrap_line(
                        &Line::styled(tr(k::PLAN_REVIEW_SAVED), crate::theme::focus()),
                        width,
                    ));
                }
                footer.truncate(height);
            }
            return ReviewLayout {
                title: false,
                title_policy: false,
                body: 0,
                total: 0,
                footer,
            };
        }
        if matches!(self.focus, Focus::Preview | Focus::Previous) {
            let text = if self.focus == Focus::Previous {
                self.previous.as_deref().unwrap_or_default()
            } else {
                self.feedback.text()
            };
            let key = match self.focus {
                Focus::Previous if self.has_decline => k::PLAN_REVIEW_RECOVER_KEYS,
                Focus::Previous => k::PLAN_REVIEW_COPY_KEYS,
                _ => k::PLAN_REVIEW_PREVIEW_KEYS,
            };
            let mut keys = key_rows(tr(key), width);
            keys.truncate(height.saturating_sub(2));
            let rows = text
                .lines()
                .flat_map(|s| wrap_line(&Line::from(s.to_owned()), width))
                .collect::<Vec<_>>();
            let available = height.saturating_sub(1 + keys.len());
            self.text_max = rows.len().saturating_sub(available);
            self.text_scroll = self.text_scroll.min(self.text_max);
            let mut footer = vec![Line::styled(self.focus.label(), crate::theme::focus())];
            footer.extend(rows.into_iter().skip(self.text_scroll).take(available));
            footer.extend(keys);
            return ReviewLayout {
                title: false,
                title_policy: false,
                body: 0,
                total: 0,
                footer,
            };
        }
        let mut footer = if self.focus == Focus::Feedback {
            self.feedback_lines(width, height)
        } else {
            let mut actions = Line::default();
            for choice in self.choices() {
                let focused = *choice == self.focus;
                actions.push_span(crate::selection::focus_marker(focused));
                actions.push_span(Span::styled(
                    format!("{} ", choice.label()),
                    if focused {
                        crate::theme::focus()
                    } else {
                        Style::default()
                    },
                ));
            }
            let wrapped = wrap_line(&actions, width);
            if wrapped.len() + 2 <= height {
                wrapped
            } else {
                vec![Line::from(format!(
                    "{} {}",
                    crate::theme::glyph(|g| &g.selection_bar),
                    self.focus.label()
                ))]
            }
        };
        let editing = self.focus == Focus::Feedback;
        if !editing && self.previous.is_some() {
            let mut saved = wrap_line(
                &Line::styled(tr(k::PLAN_REVIEW_SAVED), crate::theme::focus()),
                width,
            );
            saved.push(Line::from(tr(k::PLAN_REVIEW_RECOVER)));
            if saved.len() + footer.len() + 2 <= height {
                saved.append(&mut footer);
                footer = saved;
            }
        }
        let total = self.reader.markdown_row_count(width);
        let title_policy = !editing
            && crate::selection::display_width(tr(k::PLAN_REVIEW_TITLE))
                + 3
                + crate::selection::display_width(tr(k::PLAN_REVIEW_POLICY))
                <= width
            && total + footer.len() + 2 <= height;
        if !editing && !title_policy {
            let policy = wrap_line(
                &Line::styled(tr(k::PLAN_REVIEW_POLICY), crate::theme::muted()),
                width,
            );
            if policy.len() + footer.len() + 3 <= height {
                footer.extend(policy);
            }
        }
        let hint = if editing {
            k::PLAN_REVIEW_EDIT_KEYS
        } else {
            k::PLAN_REVIEW_KEYS
        };
        let keys = key_rows(tr(hint), width);
        if footer.len() + keys.len() + 2 <= height {
            footer.extend(keys);
        } else if footer.len() + 2 < height {
            let key = if editing {
                k::PLAN_REVIEW_EDIT_SHORT
            } else {
                k::PLAN_REVIEW_SHORT
            };
            footer.push(Line::styled(
                crate::selection::truncate(tr(key), width),
                crate::theme::muted(),
            ));
        }

        let available = height.saturating_sub(footer.len());
        let title = available >= 2;
        let body = total.min(available - usize::from(title));
        ReviewLayout {
            title,
            title_policy,
            body,
            total,
            footer,
        }
    }

    pub(crate) fn lines(
        &mut self,
        width: usize,
        height: usize,
        parked: bool,
    ) -> Vec<Line<'static>> {
        let layout = self.layout(width, height, parked);
        let mut lines = Vec::with_capacity(layout.height());
        if layout.body > 0 {
            lines.extend(self.reader.markdown_body_lines(width, layout.body));
        }
        if layout.title {
            let mut title = tr(k::PLAN_REVIEW_TITLE).to_owned();
            if layout.title_policy && layout.total <= layout.body {
                title.push_str(" · ");
                title.push_str(tr(k::PLAN_REVIEW_POLICY));
            } else if layout.total > layout.body {
                let start = self.reader.scroll() + 1;
                let end = start + layout.body - 1;
                let left = layout.total - end;
                let range = format!("{start}–{end}/{}", layout.total);
                let progress =
                    tw!(k::PLAN_REVIEW_PROGRESS,"range"=>range.clone(),"left"=>left.to_string());
                if crate::selection::display_width(&title)
                    + 3
                    + crate::selection::display_width(&progress)
                    <= width
                {
                    title.push_str(" · ");
                    title.push_str(&progress);
                } else {
                    title = format!("{range} ↓{left}");
                }
            }
            lines.insert(
                0,
                Line::styled(
                    title,
                    Style::default()
                        .fg(crate::theme::palette().accent_info)
                        .add_modifier(Modifier::BOLD),
                ),
            );
        }
        lines.extend(layout.footer);
        lines
    }

    fn feedback_lines(&self, width: usize, height: usize) -> Vec<Line<'static>> {
        let cursor = self.feedback.cursor();
        let text = self.feedback.text();
        let before = &text[..cursor];
        let after = &text[cursor..];
        let before_lines: Vec<_> = before.split('\n').collect();
        let mut after_lines = after.split('\n');
        let at_cursor = Line::from(vec![
            Span::raw(before_lines.last().copied().unwrap_or_default().to_owned()),
            Span::styled(
                "│",
                Style::default().fg(crate::theme::palette().accent_info),
            ),
            Span::raw(after_lines.next().unwrap_or_default().to_owned()),
        ]);
        let mut lines = vec![Line::from(Focus::Feedback.label())];
        let edit_rows = height.saturating_sub(3).clamp(1, 4);
        let cursor_row = wrap_line(
            &Line::from(format!(
                "{}│",
                before_lines.last().copied().unwrap_or_default()
            )),
            width,
        )
        .len()
        .saturating_sub(1);
        let preceding = before_lines
            .iter()
            .take(before_lines.len().saturating_sub(1))
            .flat_map(|line| wrap_line(&Line::from((*line).to_owned()), width))
            .collect::<Vec<_>>();
        let wrapped = wrap_line(&at_cursor, width);
        let window_start = (preceding.len() + cursor_row + 1).saturating_sub(edit_rows);
        lines.extend(
            preceding
                .into_iter()
                .chain(wrapped)
                .chain(after_lines.flat_map(|line| wrap_line(&Line::from(line.to_owned()), width)))
                .skip(window_start)
                .take(edit_rows),
        );
        if height == 1 {
            lines.remove(0);
        }
        lines
    }
}

impl TimelineModel {
    pub(super) fn take_review_text(
        &mut self,
        session: &str,
        instance: Option<&str>,
    ) -> Vec<String> {
        if self.session_id() == Some(session) {
            self.stash_plan_reviews();
        }
        let mut texts = Vec::new();
        self.parked_plan_reviews.retain(|saved| {
            if saved.session != session || Some(saved.instance.as_str()) != instance {
                return true;
            }
            texts.push(saved.feedback.text().to_owned());
            texts.extend(saved.previous.clone());
            false
        });
        texts
    }

    pub(super) fn collect_review_drafts(
        &self,
        drafts: &mut super::submission_recovery::LeaveDrafts,
    ) {
        let mut collect = |session: &str, feedback: &TextArea, previous: &Option<String>| {
            if !feedback.text().is_empty() || previous.is_some() {
                drafts.add(session, ("plan", feedback.text(), previous));
            }
        };
        if let Some(session) = self.session_id() {
            for review in self.questions.iter().filter_map(|q| q.review.as_ref()) {
                collect(session, &review.feedback, &review.previous);
            }
        }
        for saved in &self.parked_plan_reviews {
            collect(&saved.session, &saved.feedback, &saved.previous);
        }
    }

    pub(crate) fn has_plan_review(&self) -> bool {
        self.questions.last().is_some_and(|q| q.review.is_some())
    }

    pub(crate) fn reading_plan(&self) -> bool {
        self.questions
            .last()
            .and_then(|q| q.review.as_ref()?.full_view)
            .is_some_and(|opening| self.presentation.reader_opening() == Some(opening))
    }

    pub(crate) fn plan_review_rows(&mut self, width: usize) -> Option<usize> {
        if self.reading_plan() {
            return Some(0);
        }
        let question = self.questions.last_mut()?;
        let review = question.review.as_mut()?;
        Some(review.layout(width, MAX_ROWS, question.parked).height())
    }

    pub(crate) fn handle_plan_review_key(&mut self, key: &KeyEvent) -> Option<TuiAction> {
        let question = self.questions.last_mut()?;
        let review = question.review.as_mut()?;
        if question.sent {
            if key.kind == KeyEventKind::Press
                && ((key.code == KeyCode::Esc && key.modifiers.is_empty())
                    || super::input::is_ctrl_c(key))
            {
                self.park_blocking_card();
            }
            return None;
        }
        let before = review.focus;
        let result = review.key(key);
        if (before != review.focus
            && matches!(review.focus, Focus::Preview | Focus::Feedback)
            && key.code != KeyCode::Esc)
            || matches!(result, ReviewKey::Decide { .. } | ReviewKey::OpenViewer)
        {
            self.sheet.runtime.guard_card_transition(key.code);
        }
        match result {
            ReviewKey::Copy(text) => Some(TuiAction::copy(text)),
            ReviewKey::Stay => None,
            ReviewKey::Park => {
                self.park_blocking_card();
                None
            }
            ReviewKey::OpenViewer => {
                let detail = question
                    .items
                    .first()
                    .and_then(|item| item.detail.as_deref())
                    .unwrap_or_default();
                review.full_view = Some(
                    self.presentation
                        .open_markdown_viewer(tr(k::PLAN_REVIEW_TITLE), detail),
                );
                None
            }
            ReviewKey::Decide { value, text } => {
                let action = TuiAction::plan_review_decision(
                    &question.binding,
                    self.session_id.as_deref()?,
                    self.generation
                        .and_then(|generation| i64::try_from(generation).ok())?,
                    value,
                    text,
                );
                question.sent = true;
                Some(action)
            }
        }
    }

    fn save_feedback(&mut self, question: &mut PendingQuestion, withdrawn: bool) {
        let (Some(session), Some(instance)) = (&self.session_id, &self.instance) else {
            return;
        };
        let Some(review) = question.review.take() else {
            return;
        };
        if withdrawn && review.feedback.text().trim().is_empty() && review.previous.is_none() {
            return;
        }
        self.parked_plan_reviews
            .retain(|saved| saved.session != *session || saved.instance != *instance);
        if self.parked_plan_reviews.len() >= 32 {
            self.parked_plan_reviews.pop_front();
        }
        self.parked_plan_reviews.push_back(SavedFeedback {
            session: session.clone(),
            instance: instance.clone(),
            binding: (!withdrawn).then(|| question.binding.clone()),
            feedback: review.feedback,
            previous: review.previous,
            parked: question.parked,
            sent: question.sent,
        });
    }

    pub(crate) fn stash_plan_reviews(&mut self) {
        if let Some(index) = self.questions.iter().position(|q| q.review.is_some()) {
            let mut question = self.questions.remove(index);
            self.save_feedback(&mut question, false);
        }
    }

    pub(crate) fn restore_plan_review(&mut self, question: &mut PendingQuestion) {
        let Some(review) = &mut question.review else {
            return;
        };
        // A receipt describes the previous plan. Do not show it next to a
        // fresh decision, or erase unrelated host notifications.
        if self.transient_notice_text().is_some_and(|message| {
            [
                k::PLAN_REVIEW_APPROVED,
                k::PLAN_REVIEW_CLOSED,
                k::PLAN_REVIEW_SENT,
                k::PLAN_REVIEW_INTERRUPTED,
                k::PLAN_REVIEW_INTERRUPTED_SAVED,
            ]
            .into_iter()
            .any(|key| tr(key) == message)
        }) {
            self.transient_notice = None;
        }
        let Some(index) = self.parked_plan_reviews.iter().position(|saved| {
            Some(&saved.session) == self.session_id.as_ref()
                && Some(&saved.instance) == self.instance.as_ref()
        }) else {
            return;
        };
        let saved = self.parked_plan_reviews.remove(index).unwrap();
        if saved.binding.as_ref() == Some(&question.binding) {
            question.parked = saved.parked;
            question.sent = saved.sent;
            review.feedback = saved.feedback;
            review.previous = saved.previous;
        } else if saved.feedback.text().trim().is_empty() {
            review.previous = saved.previous;
        } else {
            review.previous = Some(saved.feedback.text().to_owned());
        }
    }

    pub(crate) fn settle_plan_review(&mut self, binding: &RequestBinding, outcome: &str) {
        let Some(index) = self
            .questions
            .iter()
            .position(|q| q.review.is_some() && q.binding == *binding)
        else {
            return;
        };
        let mut question = self.questions.remove(index);
        let review = question.review.as_ref().unwrap();
        if review.full_view.is_some() && review.full_view == self.presentation.reader_opening() {
            self.presentation.close_viewer();
        }
        let notice = match outcome {
            "approved" => k::PLAN_REVIEW_APPROVED,
            "closed" => k::PLAN_REVIEW_CLOSED,
            "feedback" => k::PLAN_REVIEW_SENT,
            _ => {
                let saved = !review.feedback.text().trim().is_empty() || review.previous.is_some();
                self.save_feedback(&mut question, true);
                if saved {
                    k::PLAN_REVIEW_INTERRUPTED_SAVED
                } else {
                    k::PLAN_REVIEW_INTERRUPTED
                }
            }
        };
        self.set_transient_notice(tr(notice));
        self.release_frontier_if_unblocked();
    }
}
