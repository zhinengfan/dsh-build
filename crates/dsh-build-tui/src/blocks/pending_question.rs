use std::sync::Arc;

use crate::dto::{QuestionAnswerItem, TuiAction};
use crate::list_input::QueryEditor;
use crate::tui::plan_review::PlanReview;

/// Digits `1`..`9` are the direct-answer shortcuts (Grok's
/// `option_index_for_key` digit half), and they are exactly the shortcuts the
/// card renders in its option column. Grok also aliases `a`..`f` to options
/// 10..15; this card does not advertise or consume those letter aliases, so
/// the shortcut surface stays the nine numbered rows the user can see.
pub(crate) const QUESTION_DIGIT_SHORTCUTS: usize = 9;

/// Map a pressed character to an option index: `1`..`9` → 0..8 (Grok
/// `option_index_for_key`). Anything else is not an answer shortcut.
pub(crate) fn digit_option_index(c: char) -> Option<usize> {
    match c {
        '1'..='9' => Some(c as usize - '1' as usize),
        _ => None,
    }
}

/// One Ask-User-Question option (from the `question` control DTO).
#[derive(Debug, Clone)]
pub(crate) struct QuestionOption {
    pub(crate) label: String,
    pub(crate) description: Option<String>,
}

/// One Ask-User-Question item (from the `question` control DTO).
#[derive(Debug, Clone)]
pub(crate) struct QuestionItem {
    pub(crate) id: String,
    pub(crate) question: String,
    pub(crate) detail: Option<String>,
    pub(crate) header: Option<String>,
    pub(crate) multi_select: bool,
    pub(crate) options: Vec<QuestionOption>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QuestionTarget {
    Option(usize),
    Custom,
    Confirm,
    Skip,
    Park,
    Restore,
    Previous,
    Next,
}

#[derive(Debug, Default, PartialEq, Eq, Clone)]
pub(crate) struct QuestionLayout {
    pub area: ratatui::layout::Rect,
    pub item: usize,
    pub parked: bool,
    pub targets: Vec<(ratatui::layout::Rect, QuestionTarget)>,
}

/// A pending Ask-User-Question request (live until answered).
#[derive(Debug)]
pub(crate) struct PendingQuestion {
    pub(crate) layout: QuestionLayout,
    pub(crate) press: Option<(u16, u16, QuestionLayout)>,
    pub(crate) request_id: String,
    pub(crate) items: Vec<QuestionItem>,
    pub(crate) review: Option<PlanReview>,
    /// Per-item selected option indices (multi-select toggling).
    pub(crate) selections: Vec<Vec<usize>>,
    freeform: Vec<QueryEditor>,
    pub(crate) paste_target: Option<Arc<()>>,
    /// The item currently accepting keyboard input. Earlier items remain in
    /// the request so the eventual action contains one answer per question.
    pub(crate) current_index: usize,
    /// Option cursor for ↑/↓ navigation inside the current item. Clamped to
    /// the item's option count; unused when the item has no options.
    pub(crate) option_cursor: usize,
    /// Physical body window, measured by the last rendered card.
    pub(crate) scroll_offset: usize,
    pub(crate) scroll_max: usize,
    pub(crate) scroll_to_cursor: bool,
    /// Physical start row of each option inside the last rendered body, and
    /// the body's total physical row count. The key handler needs them to tell
    /// whether a target is actually on screen: answering an off-screen option
    /// is never allowed, and the first press only reveals it.
    pub(crate) option_rows: Vec<usize>,
    pub(crate) body_rows: usize,
    /// Whether the last rendered window could show the card's footer hint (the
    /// card keys or the parked return gesture). The bar falls back to the
    /// return gesture when the card could not show it.
    pub(crate) hint_shown: bool,
}

impl PendingQuestion {
    pub(crate) fn from_payload(payload: &serde_json::Value) -> Option<Self> {
        let request_id = payload.get("requestId")?.as_str()?.to_string();
        let questions = payload.get("questions")?.as_array()?;
        let mut items = Vec::new();
        let mut selections = Vec::new();
        let mut freeform = Vec::new();
        for q in questions {
            let obj = q.as_object()?;
            let id = obj.get("id")?.as_str()?.to_string();
            let question = obj.get("question")?.as_str()?.to_string();
            let multi_select = obj
                .get("multiSelect")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let mut options = Vec::new();
            if let Some(raw_options) = obj.get("options").and_then(|v| v.as_array()) {
                for o in raw_options {
                    if let Some(o) = o.as_object() {
                        let label = o
                            .get("label")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        let description = o
                            .get("description")
                            .and_then(|v| v.as_str())
                            .map(String::from);
                        options.push(QuestionOption { label, description });
                    }
                }
            }
            items.push(QuestionItem {
                id,
                question,
                detail: obj.get("detail").and_then(|v| v.as_str()).map(String::from),
                header: obj.get("header").and_then(|v| v.as_str()).map(String::from),
                multi_select,
                options,
            });
            selections.push(Vec::new());
            freeform.push(QueryEditor::new());
        }
        if items.is_empty() {
            return None;
        }
        let review = PlanReview::from_question(&items, questions);
        Some(Self {
            layout: QuestionLayout::default(),
            press: None,
            request_id,
            items,
            review,
            selections,
            freeform,
            paste_target: None,
            current_index: 0,
            option_cursor: 0,
            scroll_offset: 0,
            scroll_max: 0,
            scroll_to_cursor: false,
            option_rows: Vec::new(),
            body_rows: 0,
            hint_shown: true,
        })
    }

    /// Whether an option was inside the body window of the last rendered card.
    /// Unknown layout (no frame yet) and a fully fitted card count as visible,
    /// so callers that never render keep the pre-existing key behavior.
    pub(crate) fn option_visible(&self, option_index: usize) -> bool {
        if self.scroll_max == 0 || self.body_rows == 0 {
            return true;
        }
        let Some(&row) = self.option_rows.get(option_index) else {
            return true;
        };
        let height = self.body_rows.saturating_sub(self.scroll_max);
        row >= self.scroll_offset && row < self.scroll_offset.saturating_add(height)
    }

    /// Whether the option under the keyboard cursor is on screen right now.
    pub(crate) fn cursor_visible(&self) -> bool {
        self.option_visible(self.option_cursor)
    }

    /// The item currently accepting keyboard input, if any.
    pub(crate) fn current_item(&self) -> Option<&QuestionItem> {
        self.items.get(self.current_index)
    }

    /// Whether the current item has an option list. Option-less items own the
    /// free-text input row instead of the option cursor.
    pub(crate) fn current_has_options(&self) -> bool {
        self.current_item()
            .is_some_and(|item| !item.options.is_empty())
    }

    pub(crate) fn freeform_editor(&self) -> Option<&QueryEditor> {
        if self.review.is_some() {
            return None;
        }
        self.freeform.get(self.current_index)
    }

    pub(crate) fn cursor_on_custom(&self) -> bool {
        self.review.is_none()
            && self
                .current_item()
                .is_some_and(|item| self.option_cursor >= item.options.len())
    }

    pub(crate) fn current_freeform(&self) -> &str {
        self.freeform_editor().map_or("", QueryEditor::text)
    }

    pub(crate) fn edit_freeform(&mut self, edit: impl FnOnce(&mut QueryEditor)) {
        if self.freeform_editor().is_some() {
            self.press = None;
            edit(&mut self.freeform[self.current_index]);
            self.scroll_to_cursor = true;
        }
    }

    /// Both clipboard paths use the same single-line answer format.
    pub(crate) fn paste_freeform(&mut self, text: &str) -> bool {
        let mut applied = false;
        self.edit_freeform(|editor| {
            let text = text.replace(['\r', '\n', '\t'], " ");
            applied = editor.insert_paste(&text);
        });
        applied
    }

    pub(crate) fn clear_freeform(&mut self) {
        self.edit_freeform(QueryEditor::clear);
        self.paste_target = None;
    }

    /// Move the cursor onto an option and ask the next window to scroll it into
    /// view — a reveal only, never an answer. Out-of-range indices are ignored
    /// (the digit handler keeps its "no such option" no-op).
    pub(crate) fn reveal_option(&mut self, option_index: usize) {
        let Some(item) = self.items.get(self.current_index) else {
            return;
        };
        if option_index >= item.options.len() {
            return;
        }
        self.option_cursor = option_index;
        self.scroll_to_cursor = true;
    }

    /// Reveal the current cursor without moving it (the Enter and Space
    /// guards for an off-screen focus).
    pub(crate) fn reveal_cursor(&mut self) {
        self.scroll_to_cursor = true;
    }

    /// Move the option cursor of the current item (↑/↓ navigation). No-op
    /// when the current item has no options.
    pub(crate) fn move_cursor(&mut self, delta: isize) {
        let Some(item) = self.items.get(self.current_index) else {
            return;
        };
        if item.options.is_empty() {
            return;
        }
        let max = if self.review.is_none() {
            item.options.len()
        } else {
            item.options.len().saturating_sub(1)
        };
        self.option_cursor = self.option_cursor.saturating_add_signed(delta).min(max);
        self.scroll_to_cursor = true;
    }

    /// (grok): Tab/Shift+Tab walk this question's options (and custom row)
    /// in a loop — off the last row back to the first; it never carries into
    /// another question. No-op when the current item has no options.
    pub(crate) fn walk_cursor(&mut self, forward: bool) {
        let Some(item) = self.items.get(self.current_index) else {
            return;
        };
        if item.options.is_empty() {
            return;
        }
        let len = if self.review.is_none() {
            item.options.len() + 1
        } else {
            item.options.len()
        };
        if forward {
            self.option_cursor = (self.option_cursor + 1) % len;
        } else {
            self.option_cursor = (self.option_cursor + len - 1) % len;
        }
        self.scroll_to_cursor = true;
    }

    /// (grok): ←/→ previous/next question, clamped. Navigation never
    /// answers or clears an already answered item's selection.
    pub(crate) fn nav_question(&mut self, forward: bool) {
        let index = if forward {
            (self.current_index + 1).min(self.items.len() - 1)
        } else {
            self.current_index.saturating_sub(1)
        };
        if index != self.current_index {
            self.current_index = index;
            self.paste_target = None;
        }
        self.option_cursor = 0;
        self.scroll_offset = 0;
        self.scroll_to_cursor = self.freeform_editor().is_some();
    }

    /// Space (grok `toggle_option`): toggle the cursored option without
    /// answering. Single-select toggles between chosen and unchosen;
    /// multi-select toggles membership. Space never advances or submits.
    pub(crate) fn toggle_cursor(&mut self) {
        let item_index = self.current_index;
        let option_index = self.option_cursor;
        let Some(item) = self.items.get(item_index) else {
            return;
        };
        if option_index >= item.options.len() {
            return;
        }
        let selections = &mut self.selections[item_index];
        if item.multi_select {
            if let Some(pos) = selections.iter().position(|i| *i == option_index) {
                selections.remove(pos);
            } else {
                selections.push(option_index);
            }
        } else if selections.as_slice() == [option_index] {
            selections.clear();
        } else {
            selections.clear();
            selections.push(option_index);
        }
    }

    /// Digit/Enter select (grok `select_option`, never a toggle): single-select
    /// replaces the choice, multi-select adds the option. A selection advances
    /// to the next item; selecting on the last item submits the whole batch.
    pub(crate) fn select_option(
        &mut self,
        item_index: usize,
        option_index: usize,
    ) -> Option<TuiAction> {
        let item = self.items.get(item_index)?;
        if option_index >= item.options.len() {
            return None;
        }
        let selections = &mut self.selections[item_index];
        if item.multi_select {
            if !selections.contains(&option_index) {
                selections.push(option_index);
            }
        } else {
            selections.clear();
            selections.push(option_index);
        }
        self.advance_from(item_index)
    }

    fn custom_answer(text: &str) -> Option<&str> {
        (!text.trim().is_empty()).then_some(text)
    }

    pub(crate) fn has_answer(&self) -> bool {
        self.selections
            .get(self.current_index)
            .is_some_and(|selected| !selected.is_empty())
            || Self::custom_answer(self.current_freeform()).is_some()
    }

    pub(crate) fn show_confirm(&self) -> bool {
        self.current_item().is_some_and(|item| item.multi_select)
            || Self::custom_answer(self.current_freeform()).is_some()
    }

    pub(crate) fn confirm(&mut self, item_index: usize) -> Option<TuiAction> {
        if self.cursor_on_custom() {
            self.confirm_selection()
        } else {
            self.select_option(item_index, self.option_cursor)
        }
    }

    pub(crate) fn confirm_selection(&mut self) -> Option<TuiAction> {
        if !self.has_answer() {
            return None;
        }
        self.advance_from(self.current_index)
    }

    /// Skip the current item (clearing any tentative selection/draft on this
    /// item) and advance or submit the batch.
    pub(crate) fn skip(&mut self, item_index: usize) -> Option<TuiAction> {
        self.items.get(item_index)?;
        if let Some(sel) = self.selections.get_mut(item_index) {
            sel.clear();
        }
        if let Some(editor) = self.freeform.get_mut(item_index) {
            editor.clear();
        }
        self.advance_from(item_index)
    }

    /// Move past `item_index` after an answer. Earlier answers only advance;
    /// a last-item answer reaches `items.len()` and resolves the batch.
    fn advance_from(&mut self, item_index: usize) -> Option<TuiAction> {
        self.current_index = self.current_index.max(item_index + 1);
        self.paste_target = None;
        self.option_cursor = 0;
        self.scroll_offset = 0;
        self.scroll_to_cursor = self.freeform_editor().is_some();
        self.finish_if_answered()
    }

    pub(crate) fn is_answered(&self) -> bool {
        self.current_index >= self.items.len()
    }

    pub(crate) fn finish_if_answered(&self) -> Option<TuiAction> {
        if !self.is_answered() {
            return None;
        }
        let answers = self
            .items
            .iter()
            .zip(&self.selections)
            .zip(&self.freeform)
            .map(|((item, selected), freeform)| {
                // Grok emits multi-select labels in option order, not in the
                // order the user toggled them.
                let mut indices = selected.clone();
                indices.sort_unstable();
                indices.dedup();
                QuestionAnswerItem {
                    id: item.id.clone(),
                    selected: indices
                        .iter()
                        .filter_map(|i| item.options.get(*i))
                        .map(|o| o.label.clone())
                        .collect(),
                    custom: Self::custom_answer(freeform.text()).map(str::to_owned),
                }
            })
            .collect();
        Some(TuiAction::question_answer(self.request_id.clone(), answers))
    }
}

#[cfg(test)]
mod tests {
    use super::PendingQuestion;
    use serde_json::json;

    #[test]
    fn each_answer_retains_its_own_caret_and_clear_resets_only_that_answer() {
        let mut question = PendingQuestion::from_payload(&json!({
            "requestId": "text-pair",
            "questions": [
                {"id": "first", "question": "First"},
                {"id": "second", "question": "Second"}
            ]
        }))
        .unwrap();

        question.paste_freeform("a中🙂b");
        question.edit_freeform(|editor| editor.home());
        question.edit_freeform(|editor| editor.move_right());
        question.nav_question(true);
        question.paste_freeform("另一个答案");
        question.edit_freeform(|editor| editor.move_left());

        question.nav_question(false);
        assert_eq!(
            question.freeform_editor().unwrap().split_at_cursor(),
            ("a", "中🙂b")
        );
        question.clear_freeform();
        assert_eq!(question.freeform_editor().unwrap().cursor(), 0);
        assert!(question.current_freeform().is_empty());

        question.nav_question(true);
        assert_eq!(
            question.freeform_editor().unwrap().split_at_cursor(),
            ("另一个答", "案")
        );
    }

    #[test]
    fn skip_clears_current_selection_and_submits_empty_selected() {
        let mut question = PendingQuestion::from_payload(&json!({
            "requestId": "skip-req",
            "questions": [
                {
                    "id": "q1",
                    "question": "Pick one",
                    "options": [{"label": "A"}, {"label": "B"}]
                }
            ]
        }))
        .unwrap();
        question.toggle_cursor();
        let action = question.skip(0).expect("single-item skip submits");
        assert_eq!(action.r#type, "question-answer");
        let answers = action.answers.unwrap();
        assert_eq!(answers.len(), 1);
        assert!(answers[0].selected.is_empty());
        assert!(answers[0].custom.is_none());
    }
    #[test]
    fn confirmation_never_selects_a_hovered_option_or_advances_an_empty_answer() {
        for (options, multi) in [
            (json!([]), false),
            (json!([{"label":"a"},{"label":"b"}]), false),
            (json!([{"label":"a"},{"label":"b"}]), true),
        ] {
            let mut q = PendingQuestion::from_payload(&json!({
                "requestId":"batch",
                "questions":[
                    {"id":"first","question":"First","options":options,"multiSelect":multi},
                    {"id":"last","question":"Last"}
                ]
            }))
            .unwrap();
            q.reveal_option(1);
            assert!(q.confirm_selection().is_none());
            assert_eq!(q.current_index, 0);
            q.option_cursor = q.current_item().unwrap().options.len();
            q.paste_freeform(" 　");
            assert!(q.confirm(0).is_none());
            assert_eq!(q.current_index, 0);
            assert!(q.skip(0).is_none());
            assert!(q.confirm_selection().is_none());
            q.paste_freeform("ok");
            let answers = q.confirm_selection().unwrap().answers.unwrap();
            assert_eq!(answers[1].custom.as_deref(), Some("ok"));
            assert!(answers[0].selected.is_empty() && answers[0].custom.is_none());
        }
    }

    #[test]
    fn single_confirmation_does_not_pick_the_cursor() {
        let mut q = PendingQuestion::from_payload(&json!({
            "requestId":"pick",
            "questions":[{"id":"pick","question":"File","options":[{"label":"a"},{"label":"b"}]}]
        }))
        .unwrap();
        q.reveal_option(1);
        assert!(q.confirm_selection().is_none());
        q.toggle_cursor();
        q.reveal_option(0);
        q.paste_freeform("  ");
        let answer = q.confirm_selection().unwrap().answers.unwrap().remove(0);
        assert_eq!(answer.selected, ["b"]);
        assert!(answer.custom.is_none());
    }
}
