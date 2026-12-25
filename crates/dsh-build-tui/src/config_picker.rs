use std::collections::HashMap;

use crossterm::event::KeyEvent;
use serde::Deserialize;
use serde_json::Value;

use crate::i18n::{k, tr};
use crate::instant_save::{ConfigEdit, ConfigSurface, PendingConfig};
use crate::list_input::step_selection;
use crate::tui::sheet_controller::{FormSheetAction, FormSheetController};

/// 固定 display 预设（契约；顺序即渲染顺序）。
pub const DISPLAY_PRESETS: [(&str, &str); 4] = [
    ("default", k::CFG_PRESET_DEFAULT),
    ("verbose", k::CFG_PRESET_VERBOSE),
    ("debug", k::CFG_PRESET_DEBUG),
    ("custom", k::CFG_PRESET_CUSTOM),
];

/// 恒开启且锁定的 display items（契约：user/assistant/compaction；
/// unknownFallback 可配置、只在 Debug 默认开启）。
pub const LOCKED_DISPLAY_ITEMS: [&str; 3] = ["user", "assistant", "compaction"];

/// Phase 2 固定状态条目 registry 顺序（状态行显示顺序与紧缩优先级都以它为
/// 基准）。会话、进度、用量条目和 3 个常驻反馈
/// 开关（activity/queueBadge/queuedBubble，非数据段）。
pub const STATUS_REGISTRY: &[&str] = &[
    // 会话组
    "workdir",
    "gitBranch",
    "worktree",
    "gitDirty",
    "model",
    "provider",
    "reasoningEffort",
    "permissionSandbox",
    "agentPreset",
    "sessionNameId",
    // 进度组
    "turns",
    "steps",
    "turnElapsed",
    "runningTasks",
    "llmTime",
    "toolTime",
    "avgTTFT",
    "tokPerSec",
    "activity",
    "queueBadge",
    // 用量组
    "context",
    "cacheHit",
    "inputTokens",
    "outputTokens",
    "deepseekBalance",
];

/// scope id → 显示名（当前会话 / 项目 / 用户）。
pub fn scope_label(id: &str) -> String {
    match id {
        "session" => tr(k::SCOPE_CONVERSATION).into(),
        "project" => tr(k::SCOPE_PROJECT).into(),
        "user" => tr(k::SCOPE_DEFAULTS).into(),
        other => other.into(),
    }
}

pub(crate) fn scope_badge(id: &str) -> &str {
    match id {
        "session" => tr(k::SCOPE_SHORT_SESSION),
        "project" => tr(k::SCOPE_SHORT_PROJECT),
        "user" => tr(k::SCOPE_SHORT_USER),
        other => other,
    }
}

/// picker 类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickerKind {
    Display,
    Status,
}

/// The rows shown by both the renderer and the input handlers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickerRow {
    Preset,
    Group(usize),
    Item(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogItem {
    pub id: String,
    pub label: String,
    pub locked: bool,
}

#[derive(Debug, Clone)]
pub struct CatalogGroup {
    pub id: String,
    pub label: String,
    pub items: Vec<CatalogItem>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct ScopeValue {
    preset: Option<String>,
    items: HashMap<String, bool>,
    #[serde(default)]
    explicit: Value,
}

#[derive(Debug, Clone)]
pub struct ConfigPicker {
    pub kind: PickerKind,
    pub groups: Vec<CatalogGroup>,
    pub item_order: Vec<CatalogItem>,
    effective: ScopeValue,
    scoped: HashMap<String, ScopeValue>,
    pub(crate) revision: Option<u32>,
    preset_items: HashMap<String, HashMap<String, bool>>,
    pub(crate) pending: PendingConfig,
    pub cursor: usize,
    pub(crate) viewport: crate::list_input::ListViewport,
    pub scope_selected: usize,
    pub scopes: Vec<String>,
    pub closed: bool,
}

impl ConfigPicker {
    pub fn from_payload(kind: PickerKind, payload: &Value) -> Option<Self> {
        let groups = payload.get("catalog")?.get("groups")?.as_array()?;
        let groups: Vec<_> = groups
            .iter()
            .filter_map(|group| {
                let items: Vec<_> = group
                    .get("items")?
                    .as_array()?
                    .iter()
                    .filter_map(|item| {
                        let id = item.get("id")?.as_str()?;
                        if kind == PickerKind::Display && LOCKED_DISPLAY_ITEMS.contains(&id) {
                            return None;
                        }
                        Some(CatalogItem {
                            id: id.into(),
                            label: item
                                .get("label")
                                .and_then(Value::as_str)
                                .unwrap_or(id)
                                .into(),
                            locked: item.get("locked").and_then(Value::as_bool).unwrap_or(false),
                        })
                    })
                    .collect();
                (!items.is_empty()).then(|| CatalogGroup {
                    id: group
                        .get("id")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .into(),
                    label: group
                        .get("label")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .into(),
                    items,
                })
            })
            .collect();
        let item_order: Vec<_> = groups
            .iter()
            .flat_map(|group| group.items.iter().cloned())
            .collect();
        if item_order.is_empty() {
            return None;
        }
        let effective = payload
            .get("current")
            .and_then(|value| serde_json::from_value(value.clone()).ok())
            .unwrap_or_default();
        let scoped = payload
            .get("scopeValues")
            .and_then(|value| serde_json::from_value(value.clone()).ok())
            .unwrap_or_default();
        let preset_items = payload
            .get("presets")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|preset| {
                Some((
                    preset.get("id")?.as_str()?.into(),
                    serde_json::from_value(preset.get("items")?.clone()).ok()?,
                ))
            })
            .collect();
        let scopes = payload
            .get("scopes")
            .and_then(Value::as_array)
            .map(|scopes| {
                scopes
                    .iter()
                    .filter_map(Value::as_str)
                    .map(String::from)
                    .collect::<Vec<_>>()
            })
            .filter(|scopes| !scopes.is_empty())
            .unwrap_or_else(|| vec!["session".into(), "project".into(), "user".into()]);
        let revision = payload
            .get("revision")
            .and_then(Value::as_u64)
            .and_then(|revision| revision.try_into().ok());
        let mut picker = Self {
            kind,
            groups,
            item_order,
            effective,
            scoped,
            revision,
            preset_items,
            scopes,
            pending: PendingConfig::default(),
            cursor: 0,
            viewport: crate::list_input::ListViewport::new(),
            scope_selected: 0,
            closed: false,
        };
        picker.cursor = picker
            .rows()
            .iter()
            .position(|row| !matches!(row, PickerRow::Group(_)))
            .unwrap_or(0);
        Some(picker)
    }

    pub(crate) fn refresh(&mut self, mut updated: Self) {
        if updated.revision < self.revision {
            return;
        }
        let scope = self.scope();
        updated.scope_selected = updated
            .scopes
            .iter()
            .position(|id| id == scope)
            .unwrap_or(0);
        let rows = self.rows();
        let id = match rows.get(self.cursor) {
            Some(PickerRow::Item(index)) => Some(self.item_order[*index].id.as_str()),
            _ => None,
        };
        if let Some(id) = id
            && let Some(index) = updated.item_order.iter().position(|item| item.id == id)
            && let Some(row) = updated
                .rows()
                .iter()
                .position(|row| *row == PickerRow::Item(index))
        {
            updated.cursor = row;
            updated.viewport = self.viewport;
        }
        updated.pending = std::mem::take(&mut self.pending);
        *self = updated;
    }

    fn explanation_for(&self, row: PickerRow, wallet_state: Option<&str>) -> Option<&'static str> {
        Some(tr(match row {
            PickerRow::Preset => k::CFG_HELP_PRESET,
            PickerRow::Group(_) => return None,
            PickerRow::Item(index) => match self.item_order[index].id.as_str() {
                "thinking" => k::CFG_HELP_THINKING,
                "activity" => k::CFG_HELP_ACTIVITY,
                "queueBadge" => k::CFG_HELP_QUEUE_COUNT,
                "deepseekBalance" => match wallet_state {
                    Some("signed-out") => k::CFG_HELP_BALANCE_LOGIN,
                    Some("checking") => k::CFG_HELP_BALANCE_CHECKING,
                    Some("failed") => k::CFG_HELP_BALANCE_FAILED,
                    Some("stale") => k::CFG_HELP_BALANCE_STALE,
                    _ => k::CFG_HELP_BALANCE,
                },
                _ => return None,
            },
        }))
    }

    pub(crate) fn explanations(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.rows().into_iter().flat_map(move |row| {
            let balance = matches!(row, PickerRow::Item(index) if self.item_order[index].id == "deepseekBalance");
            let states: &[_] = if balance {
                &[None, Some("signed-out"), Some("checking"), Some("failed"), Some("stale")]
            } else {
                &[None]
            };
            states.iter().copied()
                .filter_map(move |wallet_state| self.explanation_for(row, wallet_state))
        })
    }

    pub(crate) fn selected_explanation(
        &self,
        rows: &[PickerRow],
        wallet_state: Option<&str>,
    ) -> Option<&'static str> {
        self.explanation_for(*rows.get(self.cursor_line())?, wallet_state)
    }

    pub fn rows(&self) -> Vec<PickerRow> {
        let mut rows = Vec::new();
        if self.kind == PickerKind::Display {
            rows.push(PickerRow::Preset);
        }
        let mut flat = 0usize;
        for (index, group) in self.groups.iter().enumerate() {
            if !group.label.is_empty() {
                rows.push(PickerRow::Group(index));
            }
            for _ in &group.items {
                rows.push(PickerRow::Item(flat));
                flat += 1;
            }
        }
        rows
    }

    pub(crate) fn scope(&self) -> &str {
        &self.scopes[self.scope_selected]
    }

    fn saved(&self) -> &ScopeValue {
        self.scoped.get(self.scope()).unwrap_or(&self.effective)
    }

    pub(crate) fn select_scope(&mut self, index: usize) {
        if index < self.scopes.len() {
            self.scope_selected = index;
            self.viewport.reveal();
        }
    }

    pub(crate) fn surface(&self) -> ConfigSurface {
        match self.kind {
            PickerKind::Display => ConfigSurface::Display,
            PickerKind::Status => ConfigSurface::Status,
        }
    }

    pub(crate) fn overridden(&self, id: &str) -> bool {
        if self.pending.field(self.scope(), id).is_some() {
            return true;
        }
        if self.pending_preset().is_some() {
            return false;
        }
        let explicit = &self.saved().explicit;
        match self.kind {
            PickerKind::Display if id == "preset" => explicit["display"].get("preset").is_some(),
            PickerKind::Display => {
                let legacy = match id {
                    "tools" => Some("showTool"),
                    "thinking" => Some("showThinking"),
                    "turnBoundary" => Some("showTurn"),
                    "stepBoundary" => Some("showStep"),
                    _ => None,
                };
                explicit["display"]["overrides"].get(id).is_some()
                    || explicit["display"]["items"].get(id).is_some()
                    || legacy.is_some_and(|id| explicit.get(id).is_some())
            }
            PickerKind::Status => explicit["status"]["items"].get(id).is_some(),
        }
    }

    fn pending_preset(&self) -> Option<&str> {
        self.pending.field(self.scope(), "preset")?.as_str()
    }

    pub fn working_preset(&self) -> Option<&str> {
        if self.kind == PickerKind::Status {
            return None;
        }
        match self.pending.fields(self.scope()) {
            Some(fields) if fields.keys().any(|id| id != "preset") => Some("custom"),
            _ => self
                .pending_preset()
                .or(self.saved().preset.as_deref())
                .or(Some("default")),
        }
    }

    pub(crate) fn preset_label(&self) -> &str {
        let preset = self.working_preset().unwrap_or("default");
        DISPLAY_PRESETS
            .iter()
            .find(|(id, _)| *id == preset)
            .map_or(preset, |(_, label)| tr(label))
    }

    pub(crate) fn select_item(&mut self, id: &str) -> bool {
        let Some(item) = self.item_order.iter().position(|item| item.id == id) else {
            return false;
        };
        let Some(row) = self
            .rows()
            .iter()
            .position(|row| *row == PickerRow::Item(item))
        else {
            return false;
        };
        self.select_row(row);
        true
    }

    pub fn cursor_line(&self) -> usize {
        self.cursor
    }

    pub fn cursor_at_last_row(&self) -> bool {
        self.rows()
            .iter()
            .skip(self.cursor + 1)
            .all(|row| matches!(row, PickerRow::Group(_)))
    }

    pub fn items_snapshot(&self) -> HashMap<String, bool> {
        let value = self
            .pending_preset()
            .and_then(|id| self.preset_items.get(id))
            .unwrap_or(&self.saved().items);
        self.with_pending_items(value.clone())
    }

    fn with_pending_items(&self, mut items: HashMap<String, bool>) -> HashMap<String, bool> {
        if let Some(fields) = self.pending.fields(self.scope()) {
            for item in &self.item_order {
                if !item.locked
                    && let Some(on) = fields.get(&item.id).and_then(Value::as_bool)
                {
                    items.insert(item.id.clone(), on);
                }
            }
        }
        if self.kind == PickerKind::Display {
            for id in LOCKED_DISPLAY_ITEMS {
                items.insert(id.into(), true);
            }
        }
        items
    }

    fn preview_items(&self) -> Option<HashMap<String, bool>> {
        self.pending.fields(self.scope())?;
        let base = self
            .pending_preset()
            .and_then(|id| self.preset_items.get(id))
            .unwrap_or(&self.effective.items);
        Some(self.with_pending_items(base.clone()))
    }

    pub fn preview_display_items(&self) -> Option<HashMap<String, bool>> {
        (self.kind == PickerKind::Display)
            .then(|| self.preview_items())
            .flatten()
    }

    pub fn preview_display_preset(&self) -> Option<String> {
        (self.kind == PickerKind::Display && self.pending.fields(self.scope()).is_some())
            .then(|| self.working_preset().map(str::to_owned))
            .flatten()
    }

    pub fn preview_status_items(&self) -> Option<HashMap<String, bool>> {
        (self.kind == PickerKind::Status)
            .then(|| self.preview_items())
            .flatten()
    }

    pub(crate) fn select_row(&mut self, index: usize) {
        if self
            .rows()
            .get(index)
            .is_some_and(|row| !matches!(row, PickerRow::Group(_)))
        {
            self.viewport.follow();
            self.cursor = index;
        }
    }

    pub(crate) fn scroll_viewport(&mut self, delta: isize) {
        self.viewport.wheel(delta, self.rows().len());
    }

    fn move_cursor(&mut self, delta: isize) {
        let rows = self.rows();
        self.select_row(step_selection(self.cursor, delta, rows.len(), |index| {
            !matches!(rows[index], PickerRow::Group(_))
        }));
    }

    pub(crate) fn edit(&self, action: FormSheetAction) -> Option<ConfigEdit> {
        let scope = self.scope();
        if self.revision.is_some() && !self.scoped.contains_key(scope) {
            return None;
        }
        let (field, desired) = match (self.rows().get(self.cursor)?, action) {
            (PickerRow::Preset, FormSheetAction::Step(delta)) => {
                let presets = &DISPLAY_PRESETS[..DISPLAY_PRESETS.len() - 1];
                let current = self.working_preset().unwrap_or("default");
                let next = presets
                    .iter()
                    .position(|(id, _)| *id == current)
                    .map_or(if delta < 0 { presets.len() - 1 } else { 0 }, |index| {
                        (index as isize + delta).rem_euclid(presets.len() as isize) as usize
                    });
                ("preset", Value::String(presets[next].0.into()))
            }
            (PickerRow::Item(index), FormSheetAction::ToggleOrConfirm)
                if !self.item_order[*index].locked =>
            {
                let id = self.item_order[*index].id.as_str();
                (
                    id,
                    Value::Bool(!self.items_snapshot().get(id).copied().unwrap_or(false)),
                )
            }
            _ => return None,
        };
        Some(ConfigEdit {
            surface: self.surface(),
            scope: scope.into(),
            field: field.into(),
            base: self
                .saved()
                .explicit
                .as_object()
                .map_or_else(|| serde_json::json!({}), |base| Value::Object(base.clone())),
            desired,
        })
    }

    pub(crate) fn handle_key(&mut self, key: &KeyEvent) -> Option<ConfigEdit> {
        let action = FormSheetController::handle_key(key, false, false);
        match action {
            FormSheetAction::Move(delta) => self.move_cursor(delta),
            FormSheetAction::Page(delta) => {
                let page = self.viewport.page_height().unwrap_or(1).max(1) as isize;
                self.move_cursor(delta * page);
            }
            FormSheetAction::Home => self.move_cursor(-(self.rows().len() as isize)),
            FormSheetAction::End => self.move_cursor(self.rows().len() as isize),
            FormSheetAction::SwitchTab(delta) => {
                let count = self.scopes.len() as isize;
                self.select_scope((self.scope_selected as isize + delta).rem_euclid(count) as usize);
            }
            FormSheetAction::Step(_) | FormSheetAction::ToggleOrConfirm
                if self.selection_visible() =>
            {
                return self.edit(action);
            }
            FormSheetAction::Close => self.closed = true,
            _ => {}
        }
        None
    }

    fn selection_visible(&mut self) -> bool {
        if (self.cursor == 0 && self.kind == PickerKind::Display)
            || self.viewport.selection_visible(self.cursor)
        {
            true
        } else {
            self.viewport.reveal();
            false
        }
    }

    pub(crate) fn footer_hint_key(&self) -> &'static str {
        match self.rows().get(self.cursor) {
            Some(PickerRow::Preset) => k::CFG_KEYS_PRESET,
            Some(PickerRow::Item(index)) if !self.item_order[*index].locked => k::CFG_KEYS_TOGGLE,
            _ => k::SHEET_KEYS_CONFIG_SHORT,
        }
    }
}
