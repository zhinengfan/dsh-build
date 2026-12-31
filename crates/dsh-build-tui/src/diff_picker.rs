use std::sync::atomic::{AtomicU64, Ordering};

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind};
use serde::Deserialize;
use serde_json::Value;

use crate::dto::TuiAction;
use crate::i18n::{k, tr};
use crate::list_input::{ListViewport, QueryEditor, fit_hint_line, step_selection};
use crate::render::sheet::{ListSheetColumnRow, ListSheetRow, ListSheetSource, SheetSearchSpec};
use crate::tui::sheet_controller::{FormSheetAction as Op, FormSheetController};

pub(crate) fn unavailable_text(reason: Option<&str>) -> &'static str {
    tr(match reason {
        Some("binary") => k::CHANGE_BINARY,
        Some("oversized") => k::CHANGE_OVERSIZED,
        Some("restricted") => k::CHANGE_RESTRICTED,
        Some("released") => k::CHANGE_RELEASED,
        Some("incomplete") => k::CHANGE_INCOMPLETE,
        Some("no-git") => k::CHANGE_NO_GIT,
        Some("no-text") => k::CHANGE_NO_TEXT,
        _ => k::CHANGE_NO_DIFF,
    })
}

#[derive(Debug, Deserialize)]
struct Entry {
    path: String,
    display: String,
    status: String,
    source: String,
    staged: bool,
    added: u64,
    deleted: u64,
    previewable: bool,
    #[serde(default)]
    binary: bool,
    #[serde(default)]
    oversized: bool,
    unavailable: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Catalog {
    revision: u32,
    staged: bool,
    worktree: String,
    entries: Vec<Entry>,
    #[serde(default)]
    initial_query: String,
    #[serde(default)]
    notice: String,
}

#[derive(Debug, Default)]
enum Preview {
    #[default]
    Closed,
    Pending(String),
    Unavailable(&'static str),
    Ready(String),
}

#[derive(Debug, Default)]
pub struct DiffPickerSheet {
    catalog: Catalog,
    visible: Vec<usize>,
    cursor: usize,
    query: QueryEditor,
    in_search: bool,
    preview: Preview,
    pub(crate) viewport: ListViewport,
}

pub(crate) fn file_action(key: &KeyEvent, path: &str, staged: Option<bool>) -> Option<TuiAction> {
    if key.kind != KeyEventKind::Press || !key.modifiers.is_empty() {
        return None;
    }
    match key.code {
        KeyCode::Enter => Some(TuiAction::orca_file("diff", path.into(), staged)),
        KeyCode::Char('o') => Some(TuiAction::orca_file("open", path.into(), None)),
        _ => None,
    }
}

pub(crate) fn file_hint(width: usize, extended: &[&str]) -> String {
    let options = [
        k::KEYS_ORCA_INLINE,
        k::KEYS_ORCA_ACTIONS,
        k::KEYS_ORCA_ENTER,
        k::KEYS_ORCA_OPEN,
    ];
    let candidates = extended
        .iter()
        .chain(&options)
        .map(|key| tr(key).to_owned())
        .chain(std::iter::once(String::new()))
        .collect::<Vec<_>>();
    fit_hint_line(&candidates, Some(width))
}

impl DiffPickerSheet {
    pub(crate) fn revision(&self) -> u32 {
        self.catalog.revision
    }

    pub(crate) fn apply(
        slot: &mut Option<Self>,
        closed: Option<u32>,
        payload: &Value,
    ) -> Vec<TuiAction> {
        let mut actions = Vec::new();
        if payload["open"] == false {
            if let Some(mut old) = slot.take() {
                actions = old.collapse();
            }
            return actions;
        }
        let Ok(catalog) = Catalog::deserialize(payload) else {
            return actions;
        };
        if closed.is_some_and(|revision| catalog.revision <= revision)
            || (catalog.staged && catalog.entries.iter().any(|entry| !entry.staged))
        {
            return actions;
        }
        if let Some(current) = slot.as_mut() {
            if catalog.revision < current.catalog.revision
                || (catalog.revision == current.catalog.revision
                    && catalog.staged != current.catalog.staged)
            {
                return actions;
            }
            current.catalog = catalog;
            actions = current.collapse();
            current.filter();
        } else {
            let mut sheet = Self {
                query: QueryEditor::from_text(&catalog.initial_query),
                catalog,
                ..Self::default()
            };
            sheet.filter();
            *slot = Some(sheet);
        }
        actions
    }

    fn filter(&mut self) {
        let query = self.query.text().trim();
        self.visible = self
            .catalog
            .entries
            .iter()
            .enumerate()
            .filter_map(|(idx, row)| {
                (query.is_empty() || crate::fuzzy::fuzzy_match(&row.path, query).is_some())
                    .then_some(idx)
            })
            .collect();
        self.cursor = self.cursor.min(self.visible.len().saturating_sub(1));
        self.viewport.reveal();
    }

    fn selected(&self) -> Option<&Entry> {
        self.catalog.entries.get(*self.visible.get(self.cursor)?)
    }

    pub(crate) fn apply_preview(&mut self, payload: &Value) -> bool {
        let Preview::Pending(id) = &self.preview else {
            return false;
        };
        if payload["requestId"] != *id
            || self
                .selected()
                .is_none_or(|row| payload["path"] != row.path || payload["staged"] != row.staged)
        {
            return false;
        }
        let Some(lines) = payload["lines"].as_array() else {
            return false;
        };
        let lines = lines
            .iter()
            .filter_map(Value::as_str)
            .take(12)
            .collect::<Vec<_>>();
        self.preview = if lines.is_empty() {
            Preview::Unavailable(unavailable_text(payload["unavailable"].as_str()))
        } else {
            Preview::Ready(lines.join("\n"))
        };
        true
    }

    pub(crate) fn collapse(&mut self) -> Vec<TuiAction> {
        match std::mem::take(&mut self.preview) {
            Preview::Pending(id) => vec![TuiAction::diff_picker_cancel(id)],
            _ => Vec::new(),
        }
    }

    fn expand(&mut self) -> Vec<TuiAction> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let mut actions = self.collapse();
        if let Some(&idx) = self.visible.get(self.cursor) {
            let row = &self.catalog.entries[idx];
            if row.previewable && !row.binary && !row.oversized && row.unavailable.is_none() {
                let id = format!("dp-{}", NEXT.fetch_add(1, Ordering::Relaxed));
                actions.push(TuiAction::diff_picker_preview(
                    id.clone(),
                    row.path.clone(),
                    row.staged,
                ));
                self.preview = Preview::Pending(id);
            } else {
                self.preview = Preview::Unavailable(if row.binary {
                    tr(k::CHANGE_BINARY)
                } else if row.oversized {
                    tr(k::CHANGE_OVERSIZED)
                } else {
                    unavailable_text(row.unavailable.as_deref())
                });
            }
        }
        actions
    }

    fn select(&mut self, index: usize) -> Vec<TuiAction> {
        if self.cursor == index || index >= self.visible.len() {
            return Vec::new();
        }
        self.cursor = index;
        self.viewport.reveal();
        if matches!(self.preview, Preview::Closed) {
            Vec::new()
        } else {
            self.expand()
        }
    }

    pub(crate) fn focus_search(&mut self) {
        self.in_search = true;
    }

    pub(crate) fn select_visible(&mut self, offset: usize) -> Vec<TuiAction> {
        let Some((start, _)) = self.viewport.rows() else {
            return Vec::new();
        };
        self.select(start + offset)
    }

    pub(crate) fn handle_key(&mut self, key: &KeyEvent) -> (Vec<TuiAction>, bool) {
        if !self.in_search {
            if let Some(row) = self.selected()
                && let Some(action) = file_action(key, &row.path, Some(row.staged))
            {
                return (vec![action], false);
            }
            if key.code == KeyCode::Char('s')
                && key.modifiers.is_empty()
                && key.kind == KeyEventKind::Press
            {
                let mut actions = self.collapse();
                self.catalog.staged = !self.catalog.staged;
                self.catalog.revision = self.catalog.revision.wrapping_add(1);
                self.catalog.entries.clear();
                self.catalog.notice.clear();
                self.filter();
                actions.push(TuiAction::diff_picker_refresh(
                    self.catalog.staged,
                    self.catalog.revision,
                ));
                return (actions, false);
            }
        }
        let op = FormSheetController::handle_key(key, self.in_search, !self.query.is_empty());
        let old = self.visible.get(self.cursor).copied();
        let mut actions = Vec::new();
        match op {
            Op::Close => return (actions, true),
            Op::EnterSearch if key.kind == KeyEventKind::Press => self.focus_search(),
            Op::ExitSearch | Op::ToggleOrConfirm => self.in_search = false,
            Op::Step(1) if matches!(self.preview, Preview::Closed) => actions = self.expand(),
            Op::Step(-1) => actions = self.collapse(),
            Op::Move(delta) | Op::Page(delta) => {
                let step = if matches!(op, Op::Page(_)) {
                    self.viewport.page_height().unwrap_or(1)
                } else {
                    1
                };
                actions = self.select(step_selection(
                    self.cursor,
                    delta as isize * step as isize,
                    self.visible.len(),
                    |_| true,
                ));
            }
            Op::Home => actions = self.select(0),
            Op::End => actions = self.select(self.visible.len().saturating_sub(1)),
            Op::SearchClear | Op::SearchBackspace | Op::SearchChar(_) => {
                match op {
                    Op::SearchChar(ch) => {
                        self.query.insert_char(ch);
                    }
                    Op::SearchBackspace => {
                        self.query.backspace();
                    }
                    _ => self.query.clear(),
                }
                self.filter();
                if old != self.visible.get(self.cursor).copied()
                    && !matches!(self.preview, Preview::Closed)
                {
                    actions = self.expand();
                }
            }
            _ => {}
        }
        (actions, false)
    }

    pub(crate) fn activity(&self) -> (usize, String, bool, bool) {
        (
            self.cursor,
            self.query.text().into(),
            self.in_search,
            !matches!(self.preview, Preview::Closed),
        )
    }

    pub(crate) fn compact_preview(&self) -> Option<&str> {
        match &self.preview {
            Preview::Closed => None,
            Preview::Ready(text) => text.lines().nth(1).or_else(|| text.lines().next()),
            _ => self.explanation(),
        }
    }

    pub(crate) fn preview_lines(&self) -> Option<&str> {
        if let Preview::Ready(text) = &self.preview {
            Some(text)
        } else {
            None
        }
    }
}

impl ListSheetSource for DiffPickerSheet {
    fn title(&self) -> String {
        tr(k::DIFF_TITLE).into()
    }
    fn preferred_width(&self) -> usize {
        84
    }
    fn scope_badge(&self) -> Option<String> {
        let mut badge = self.catalog.worktree.clone();
        if self.catalog.staged {
            badge.push_str(" · ");
            badge.push_str(tr(k::DIFF_STAGED));
        }
        Some(badge)
    }
    fn search(&self) -> Option<SheetSearchSpec> {
        Some(SheetSearchSpec {
            query: self.query.text().into(),
            placeholder: tr(k::DIFF_SEARCH).into(),
            focused: self.in_search,
            editor: Some(self.query.clone()),
        })
    }
    fn cursor(&self) -> usize {
        self.cursor
    }
    fn rows(&self) -> Vec<ListSheetRow> {
        self.visible
            .iter()
            .enumerate()
            .map(|(index, &id)| ListSheetRow {
                label: self.catalog.entries[id].display.clone(),
                selected: index == self.cursor,
                detail: None,
                badge: None,
                current: false,
                indent: 0,
            })
            .collect()
    }
    fn column_rows(&self) -> Option<Vec<ListSheetColumnRow>> {
        Some(
            self.visible
                .iter()
                .map(|&id| {
                    let row = &self.catalog.entries[id];
                    let detail = if row.binary {
                        tr(k::CHANGE_BINARY).into()
                    } else if row.oversized {
                        tr(k::CHANGE_OVERSIZED).into()
                    } else {
                        format!("+{} -{}", row.added, row.deleted)
                    };
                    ListSheetColumnRow {
                        leading: vec![row.status.clone()],
                        body: row.display.clone(),
                        status: format!("{} {detail}", row.source),
                    }
                })
                .collect(),
        )
    }
    fn empty_message(&self) -> Option<String> {
        Some(if self.catalog.notice.is_empty() {
            tr(k::DIFF_EMPTY).into()
        } else {
            self.catalog.notice.clone()
        })
    }
    fn explanation_capacity(&self, _: usize) -> usize {
        self.preview_lines()
            .or_else(|| self.explanation())
            .map_or(0, |text| 1 + text.lines().count().max(1))
    }
    fn explanation(&self) -> Option<&str> {
        match &self.preview {
            Preview::Closed => (!self.catalog.notice.is_empty() && !self.visible.is_empty())
                .then_some(self.catalog.notice.as_str()),
            Preview::Pending(_) => Some(tr(k::DIFF_LOADING)),
            Preview::Unavailable(message) => Some(message),
            Preview::Ready(_) => None,
        }
    }
    fn footer(&self) -> Option<String> {
        Some(
            tr(if self.in_search {
                k::DIFF_EDIT
            } else {
                k::DIFF_KEYS
            })
            .into(),
        )
    }
    fn footer_for_width(&self, width: usize) -> Option<String> {
        if self.in_search {
            return Some(fit_hint_line(
                &[self.footer()?, "Esc".into(), String::new()],
                Some(width),
            ));
        }
        Some(file_hint(width, &[k::DIFF_KEYS, k::DIFF_SHORT]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn file_hints_keep_whole_actions_in_both_languages() {
        use crate::i18n::{Locale, LocaleOverride};
        use unicode_width::UnicodeWidthStr;

        for locale in [Locale::Zh, Locale::En] {
            let _guard = LocaleOverride::new(Some(locale));
            let picker = DiffPickerSheet::default();
            let editing = DiffPickerSheet {
                in_search: true,
                ..Default::default()
            };
            for width in 0..=120 {
                for hint in [
                    file_hint(width, &[]),
                    file_hint(width, &[k::KEYS_ORCA_FILE]),
                    picker.footer_for_width(width).unwrap(),
                ] {
                    assert!(hint.width() <= width, "{width} {hint}");
                    assert!(!hint.contains("j "));
                    if width >= tr(k::KEYS_ORCA_ACTIONS).width() {
                        assert!(hint.contains("Enter ") && hint.contains("o "), "{hint}");
                    }
                }
                let edit = editing.footer_for_width(width).unwrap();
                assert!(edit.width() <= width && !edit.contains("Diff"));
            }
        }
    }

    #[test]
    fn replacement_cancels_pending_preview() {
        let mut slot = Some(DiffPickerSheet {
            preview: Preview::Pending("old".into()),
            ..Default::default()
        });
        let actions = DiffPickerSheet::apply(
            &mut slot,
            None,
            &json!({"revision":2,"entries":[],"worktree":"repo","staged":false}),
        );
        assert_eq!(actions[0].scope.as_deref(), Some("cancel"));
        assert_eq!(actions[0].request_id.as_deref(), Some("old"));
    }
}
