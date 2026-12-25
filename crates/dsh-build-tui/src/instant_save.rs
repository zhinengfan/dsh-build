use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::dto::TuiAction;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ConfigSurface {
    Settings,
    Display,
    Status,
}

impl ConfigSurface {
    fn id(self) -> &'static str {
        match self {
            Self::Settings => "settings",
            Self::Display => "display",
            Self::Status => "status",
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct ConfigEdit {
    pub(crate) surface: ConfigSurface,
    pub(crate) scope: String,
    pub(crate) field: String,
    pub(crate) base: Value,
    pub(crate) desired: Value,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct PendingConfig(BTreeMap<String, BTreeMap<String, Value>>);

impl PendingConfig {
    pub(crate) fn field(&self, scope: &str, id: &str) -> Option<&Value> {
        self.fields(scope)?.get(id)
    }

    pub(crate) fn fields(&self, scope: &str) -> Option<&BTreeMap<String, Value>> {
        self.0.get(scope)
    }
}

/// Outstanding previews for this window. The plugin owns write ordering.
#[derive(Debug, Default)]
pub(crate) struct ConfigPreviews(BTreeMap<u64, ConfigEdit>);

impl ConfigPreviews {
    pub(crate) fn submit(&mut self, request: u64, edit: ConfigEdit) -> TuiAction {
        let mut submission = json!({"fields": { &edit.field: {
            "base": edit.base, "desired": edit.desired,
        }}});
        if let Some((first, _)) = self.0.first_key_value() {
            submission["pendingFrom"] = json!(first);
        }
        let action =
            TuiAction::config_save(edit.surface.id(), [(edit.scope.clone(), submission)].into());
        self.0.insert(request, edit);
        action
    }

    pub(crate) fn pending(&self, surface: ConfigSurface) -> PendingConfig {
        let mut pending = PendingConfig::default();
        for edit in self.0.values().filter(|edit| edit.surface == surface) {
            let fields = pending.0.entry(edit.scope.clone()).or_default();
            if edit.field == "preset" {
                fields.clear();
            }
            fields.insert(edit.field.clone(), edit.desired.clone());
        }
        pending
    }

    pub(crate) fn settle(&mut self, receipt: &Value) -> bool {
        let Some(id) = receipt["requestId"].as_str().and_then(|id| id.parse().ok()) else {
            return false;
        };
        if receipt["pending"] == true {
            self.0.contains_key(&id)
        } else {
            self.0.remove(&id).is_some()
        }
    }
}
