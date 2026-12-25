use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::text::Line;
use serde::Deserialize;

use crate::dto::{JsonValue, TuiAction};
use crate::list_input::{ClickTracker, ListViewport};
use crate::tui::sheet_controller::{
    DocDialogAction, DocDialogController, ListSheetAction, ListSheetController,
};

#[derive(Debug, Deserialize)]
pub(crate) struct AgentPresetBadge {
    pub name: String,
    pub locked: bool,
    #[serde(default, rename = "isDefault")]
    pub is_default: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Window {
    session_id: String,
    generation: i64,
}

#[derive(Debug, Deserialize)]
pub(crate) struct PresetRow {
    pub(crate) id: String,
    pub name: String,
    pub description: String,
    pub summary: Option<String>,
    pub error: Option<String>,
}

impl PresetRow {
    pub(crate) fn short_description(&self) -> &str {
        self.summary
            .as_deref()
            .unwrap_or_else(|| self.description.lines().next().unwrap_or_default())
    }

    pub(crate) fn description_text(&self) -> &str {
        self.error.as_deref().unwrap_or(&self.description)
    }
}

#[derive(Debug)]
pub(crate) struct PresetDetails {
    pub(crate) viewport: ListViewport,
    pub(crate) rows: usize,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PresetPicker {
    pub current: Option<String>,
    pub default_id: Option<String>,
    pub default_only: bool,
    pub settings_request: Option<String>,
    window: Window,
    pub rows: Vec<PresetRow>,
    #[serde(skip)]
    pub cursor: usize,
    #[serde(skip)]
    pub save_default: bool,
    #[serde(skip)]
    pub viewport: ListViewport,
    #[serde(skip)]
    pub(crate) details: Option<PresetDetails>,
    #[serde(skip)]
    click: ClickTracker<String>,
    #[serde(skip)]
    pub closed: bool,
    #[serde(skip)]
    save: DefaultSave,
}

#[derive(Debug, Default)]
enum DefaultSave {
    #[default]
    Ready,
    Saving(String),
}

impl PresetPicker {
    pub(crate) fn select_id(&mut self, id: &str) {
        if let Some(index) = self.rows.iter().position(|row| row.id == id) {
            self.cursor = index;
        }
    }

    pub fn from_payload(payload: &JsonValue) -> Option<Self> {
        let mut picker: Self = serde_json::from_value(payload.clone()).ok()?;
        let selected = if picker.default_only {
            picker.default_id.as_deref()
        } else {
            picker.current.as_deref()
        };
        picker.cursor = picker
            .rows
            .iter()
            .position(|row| Some(row.id.as_str()) == selected)
            .unwrap_or(0);
        Some(picker)
    }

    pub fn is_current(&self, row: &PresetRow) -> bool {
        Some(row.id.as_str()) == self.current.as_deref()
    }

    pub fn is_default(&self, row: &PresetRow) -> bool {
        Some(row.id.as_str()) == self.default_id.as_deref()
    }

    pub fn saving(&self) -> bool {
        matches!(self.save, DefaultSave::Saving(_))
    }

    pub fn begin_save(&mut self, request_id: String) {
        self.save = DefaultSave::Saving(request_id);
        self.click.clear();
    }

    pub fn apply_result(&mut self, request_id: &str, saved: bool) -> bool {
        if !matches!(&self.save, DefaultSave::Saving(id) if id == request_id) {
            return false;
        }
        self.closed = saved;
        self.save = DefaultSave::Ready;
        true
    }

    pub(crate) fn inline_help(&self) -> Option<&str> {
        self.help_for(self.rows.get(self.cursor)?)
    }

    pub(crate) fn explanations(&self) -> impl Iterator<Item = &str> {
        self.rows
            .iter()
            .filter(|_| !self.details_open())
            .filter_map(|row| self.help_for(row))
    }

    fn help_for<'a>(&self, row: &'a PresetRow) -> Option<&'a str> {
        row.error
            .as_deref()
            .filter(|text| !text.trim().is_empty())
            .or_else(|| {
                (self.default_only && !self.is_default(row))
                    .then(|| crate::i18n::tr(crate::i18n::k::PRESET_FUTURE_HELP))
            })
    }

    pub(crate) fn details_open(&self) -> bool {
        self.details.is_some()
    }

    pub(crate) fn can_toggle_details(&self) -> bool {
        !self.saving() && self.rows.get(self.cursor).is_some()
    }

    pub(crate) fn detail_lines(&self) -> Vec<Line<'static>> {
        use crate::i18n::{k, tr};
        use crate::render::primitives::detail_field;

        let Some(row) = self.rows.get(self.cursor) else {
            return Vec::new();
        };
        vec![
            detail_field(tr(k::MODEL_DETAIL_NAME), row.name.clone()),
            Line::from(row.description_text().to_owned()),
        ]
    }

    pub fn toggle_scope(&mut self) {
        if !self.default_only {
            self.save_default = !self.save_default;
        }
    }

    pub fn wheel(&mut self, delta: isize) {
        if let Some(details) = &mut self.details {
            details.viewport.wheel(delta, details.rows);
            return;
        }
        if !self.saving() {
            self.viewport.wheel(delta, self.rows.len());
        }
    }

    pub fn pick(&mut self, index: usize) -> Option<TuiAction> {
        if self.details_open() || self.saving() || index >= self.rows.len() {
            return None;
        }
        self.cursor = index;
        self.viewport.follow();
        self.click
            .click(self.rows[index].id.clone())
            .then(|| self.action())
            .flatten()
    }

    pub fn key(&mut self, key: &KeyEvent) -> Option<TuiAction> {
        if key.kind == KeyEventKind::Release {
            return None;
        }
        if key.code == KeyCode::Char('o') && key.modifiers == KeyModifiers::CONTROL {
            if key.kind == KeyEventKind::Press && self.can_toggle_details() {
                self.details = if self.details.is_some() {
                    None
                } else {
                    let mut viewport = ListViewport::new();
                    viewport.unfollow();
                    Some(PresetDetails { viewport, rows: 0 })
                };
                self.click.clear();
            }
            return None;
        }
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER)
        {
            return None;
        }
        if let Some(details) = &mut self.details {
            let action = DocDialogController::handle_key(key, true);
            if action == DocDialogAction::Back && key.kind == KeyEventKind::Press {
                self.details = None;
            } else {
                let page = details.viewport.page_height().unwrap_or(1);
                action.scroll_viewport(&mut details.viewport, page, details.rows);
            }
            return None;
        }
        let action = ListSheetController::handle_key(key, true);
        if action == ListSheetAction::Back && key.kind == KeyEventKind::Press {
            self.closed = true;
            return None;
        }
        if self.saving() {
            return None;
        }
        match action {
            ListSheetAction::Move(direction) | ListSheetAction::Page(direction) => {
                let step = if matches!(action, ListSheetAction::Page(_)) {
                    self.viewport.page_height().unwrap_or(1).max(1) as isize
                } else {
                    1
                };
                self.cursor = self
                    .cursor
                    .saturating_add_signed(direction * step)
                    .min(self.rows.len().saturating_sub(1));
                self.viewport.follow();
            }
            ListSheetAction::SwitchTab(_) if key.kind == KeyEventKind::Press => self.toggle_scope(),
            ListSheetAction::Confirm => {
                if !self.viewport.selection_visible(self.cursor) {
                    self.viewport.reveal();
                } else {
                    return self.action();
                }
            }
            _ => {}
        }
        None
    }

    fn action(&self) -> Option<TuiAction> {
        let row = self.rows.get(self.cursor)?;
        let scope = if self.default_only {
            "default"
        } else if self.save_default {
            "session-and-default"
        } else {
            "session"
        };
        let mut action = TuiAction::cancel();
        action.r#type = "agent-preset-apply".into();
        action.session_id = Some(self.window.session_id.clone());
        action.generation = Some(self.window.generation);
        action.preset = Some(row.id.clone());
        action.scope = Some(scope.into());
        Some(action)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn picker(default_only: bool) -> PresetPicker {
        PresetPicker::from_payload(&json!({
            "current": "standard",
            "defaultId": "minimal",
            "defaultOnly": default_only,
            "window": { "sessionId": "session-a", "generation": 8 },
            "rows": [
                { "id": "standard", "name": "Standard", "description": "Coding tools" },
                { "id": "minimal", "name": "Minimal", "description": "Shell" },
            ],
        }))
        .expect("valid roster")
    }

    #[test]
    fn first_enter_uses_current_session_scope_until_default_is_explicit() {
        let mut picker = picker(false);
        let press = |key| KeyEvent::new(key, KeyModifiers::NONE);
        let action = picker.key(&press(KeyCode::Enter)).unwrap();
        assert_eq!(action.scope.as_deref(), Some("session"));
        assert_eq!(action.session_id.as_deref(), Some("session-a"));
        assert_eq!(action.generation, Some(8));

        picker.key(&press(KeyCode::Tab));
        picker.key(&press(KeyCode::Down));
        let action = picker.key(&press(KeyCode::Enter)).unwrap();
        assert_eq!(action.preset.as_deref(), Some("minimal"));
        assert_eq!(action.scope.as_deref(), Some("session-and-default"));
    }

    #[test]
    fn a_started_session_only_sends_user_default_actions() {
        let mut picker = picker(true);
        let press = |key| KeyEvent::new(key, KeyModifiers::NONE);
        picker.key(&press(KeyCode::Tab));
        let action = picker.key(&press(KeyCode::Enter)).unwrap();
        assert_eq!(action.preset.as_deref(), Some("minimal"));
        assert_eq!(action.scope.as_deref(), Some("default"));
    }
}
