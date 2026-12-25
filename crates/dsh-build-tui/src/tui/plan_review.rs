use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use serde_json::Value;

use crate::dto::TuiAction;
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
}

impl Focus {
    fn label(self) -> &'static str {
        tr(match self {
            Self::Read => k::PLAN_REVIEW_READ,
            Self::Approve => k::PLAN_REVIEW_APPROVE,
            Self::Continue => k::PLAN_REVIEW_CONTINUE,
            Self::Close => k::PLAN_REVIEW_CLOSE,
            Self::Feedback => k::PLAN_REVIEW_FEEDBACK,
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
}

pub(crate) enum ReviewKey {
    Stay,
    Park,
    OpenViewer,
    Decide {
        value: &'static str,
        text: Option<String>,
    },
}

const MAX_ROWS: usize = 12;

struct ReviewLayout {
    title: bool,
    body: usize,
    total: usize,
    footer: Vec<Line<'static>>,
}

impl ReviewLayout {
    fn height(&self) -> usize {
        usize::from(self.title) + self.body + self.footer.len()
    }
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
        if key.code == KeyCode::Esc && key.modifiers.is_empty() {
            if self.focus == Focus::Feedback {
                self.focus = Focus::Continue;
            } else {
                self.reset_focus();
                return ReviewKey::Park;
            }
            return ReviewKey::Stay;
        }
        if self.focus == Focus::Feedback {
            if key.code == KeyCode::Char('c') && key.modifiers == KeyModifiers::CONTROL {
                self.feedback.set_text("");
                return ReviewKey::Stay;
            }
            if key.code == KeyCode::Enter && key.modifiers.is_empty() {
                return if key.kind == KeyEventKind::Press && !self.feedback.text().trim().is_empty()
                {
                    ReviewKey::Decide {
                        value: "continue",
                        text: Some(self.feedback.text().to_string()),
                    }
                } else {
                    ReviewKey::Stay
                };
            }
            self.feedback.input(*key);
            return ReviewKey::Stay;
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
                Focus::Feedback => {}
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
            let footer = if width > 0 && height > 0 {
                vec![Line::styled(
                    tr(k::PLAN_REVIEW_PARKED),
                    crate::theme::muted(),
                )]
            } else {
                Vec::new()
            };
            return ReviewLayout {
                title: false,
                body: 0,
                total: 0,
                footer,
            };
        }
        let mut footer = if self.focus == Focus::Feedback {
            self.feedback_lines(width, height)
        } else {
            let actions = Line::from(
                self.choices()
                    .iter()
                    .map(|choice| {
                        if *choice == self.focus {
                            Span::styled(
                                format!(
                                    " {} {} ",
                                    crate::theme::glyph(|glyph| &glyph.selection_bar),
                                    choice.label()
                                ),
                                Style::default()
                                    .fg(crate::theme::palette().accent_info)
                                    .add_modifier(Modifier::BOLD),
                            )
                        } else {
                            Span::raw(format!("   {} ", choice.label()))
                        }
                    })
                    .collect::<Vec<_>>(),
            );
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
        let hint = if self.focus == Focus::Feedback {
            k::PLAN_REVIEW_EDIT_KEYS
        } else {
            k::PLAN_REVIEW_KEYS
        };
        let hint = wrap_line(
            &Line::from(Span::styled(tr(hint), crate::theme::muted())),
            width,
        );
        if footer.len() + hint.len() + 2 <= height {
            footer.extend(hint);
        } else if footer.len() + 2 < height {
            let keys = if self.focus == Focus::Feedback {
                "Enter · Esc"
            } else {
                "Tab · Enter · Esc"
            };
            footer.push(Line::from(Span::styled(keys, crate::theme::muted())));
        }

        let available = height.saturating_sub(footer.len());
        let title = available >= 2;
        let total = self.reader.markdown_row_count(width);
        let body = total.min(available - usize::from(title));
        ReviewLayout {
            title,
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
            if layout.total > layout.body {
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
        let review = self.questions.last_mut()?.review.as_mut()?;
        Some(
            review
                .layout(width, MAX_ROWS, self.blocking_parked)
                .height(),
        )
    }

    pub(crate) fn handle_plan_review_key(&mut self, key: &KeyEvent) -> Option<TuiAction> {
        let question = self.questions.last_mut()?;
        let review = question.review.as_mut()?;
        match review.key(key) {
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
            ReviewKey::Decide { value, text } => Some(TuiAction::plan_review_decision(
                &question.request_id,
                review.call_id.as_deref(),
                self.session_id.as_deref()?,
                self.generation
                    .and_then(|generation| i64::try_from(generation).ok())?,
                value,
                text,
            )),
        }
    }

    pub(crate) fn stash_plan_reviews(&mut self) {
        const LIMIT: usize = 32;
        for question in &mut self.questions {
            if let Some(mut review) = question.review.take() {
                review.reset_focus();
                if self.parked_plan_reviews.len() == LIMIT {
                    self.parked_plan_reviews.pop_front();
                }
                self.parked_plan_reviews
                    .push_back((question.request_id.clone(), review));
            }
        }
    }

    pub(crate) fn restore_plan_review(&mut self, question: &mut PendingQuestion) {
        if question.review.is_none() {
            return;
        }
        if let Some(index) = self
            .parked_plan_reviews
            .iter()
            .position(|(id, _)| id == &question.request_id)
            && let Some((_, review)) = self.parked_plan_reviews.remove(index)
        {
            question.review = Some(review);
        }
    }

    pub(crate) fn settle_plan_review(&mut self, request_id: &str) {
        self.parked_plan_reviews.retain(|(id, _)| id != request_id);
        let was_active = self
            .questions
            .last()
            .is_some_and(|question| question.request_id == request_id);
        self.questions
            .retain(|question| question.review.is_none() || question.request_id != request_id);
        if was_active {
            self.blocking_parked = false;
        }
        self.release_frontier_if_unblocked();
    }
}
