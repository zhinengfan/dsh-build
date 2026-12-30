use super::{
    EffortOption, FlatModelEntry, ModelDetailsTarget, ModelPicker, ModelStage, Value, k, tr,
};
use serde::Deserialize;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Capability {
    Supported,
    Unsupported,
    #[default]
    Unknown,
}

impl Capability {
    pub(super) fn label(self) -> &'static str {
        tr(match self {
            Self::Supported => k::MODEL_IMAGE_INPUT,
            Self::Unsupported => k::MODEL_TEXT_INPUT,
            Self::Unknown => k::PAGE_UNKNOWN,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Issue {
    Removed,
    Unauthorized,
    Unavailable,
    Effort,
}

impl Issue {
    pub(super) fn hint(self) -> &'static str {
        tr(match self {
            Self::Removed => k::MODEL_REMOVED,
            Self::Unauthorized => k::MODEL_UNAUTHORIZED,
            Self::Unavailable => k::MODEL_UNAVAILABLE,
            Self::Effort => k::MODEL_INVALID_EFFORT,
        })
    }
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct Failure {
    provider: String,
    issue: Issue,
}

fn named(item: &Value) -> Option<(String, String, Option<String>)> {
    let id = item["id"].as_str().filter(|id| !id.trim().is_empty())?;
    let name = item["name"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(id);
    Some((
        id.into(),
        name.into(),
        item["description"].as_str().map(String::from),
    ))
}

pub(super) fn read_efforts(value: &Value) -> Option<Vec<EffortOption>> {
    Some(
        value
            .as_array()?
            .iter()
            .filter_map(named)
            .map(|(id, name, description)| EffortOption {
                id: Some(id),
                name,
                description,
            })
            .collect(),
    )
}

impl FlatModelEntry {
    pub(super) fn read(item: &Value) -> Option<Self> {
        let (id, name, description) = named(item)?;
        let provider = item["provider"]
            .as_str()
            .filter(|s| !s.trim().is_empty())?
            .to_owned();
        Some(Self {
            provider,
            id,
            name,
            description,
            capability: serde_json::from_value(item["capability"].clone()).unwrap_or_default(),
            efforts: read_efforts(&item["efforts"]),
            issue: serde_json::from_value(item["issue"].clone()).ok(),
        })
    }

    pub(super) fn missing(provider: String, id: String, issue: Issue) -> Self {
        Self {
            provider,
            name: id.clone(),
            id,
            description: None,
            capability: Capability::Unknown,
            efforts: None,
            issue: Some(issue),
        }
    }

    pub(super) fn matches(&self, provider: &str, id: &str) -> bool {
        self.provider == provider && self.id == id
    }

    pub(super) fn invalid_effort(&self, effort: Option<&str>) -> bool {
        self.efforts.as_ref().is_some_and(|rows| {
            effort.is_some() && !rows.iter().any(|row| row.id.as_deref() == effort)
        })
    }
}

impl ModelPicker {
    fn missing_reason(&self, provider: &str) -> Issue {
        self.failures
            .iter()
            .find(|f| f.provider == provider)
            .map(|f| f.issue)
            .or(self.issue)
            .unwrap_or(Issue::Removed)
    }

    pub(super) fn selected_entry(&self) -> Option<&FlatModelEntry> {
        self.models
            .get(*self.visible_models().get(self.cursor.cursor())?)
    }

    fn pending_issue(&self) -> Option<Issue> {
        match self.stage {
            ModelStage::Flat => self.selected_entry()?.issue,
            ModelStage::Reasoning => self
                .issue
                .or_else(|| self.stale_selected().then_some(Issue::Effort)),
        }
    }

    pub(crate) fn warning(&self) -> Option<&str> {
        if let Some(issue) = self.pending_issue() {
            return Some(issue.hint());
        }
        if self.image_capability_lost() {
            return Some(tr(k::MODEL_IMAGE_LOST));
        }
        if let Some(text) = &self.feedback {
            return Some(text);
        }
        if self.stage == ModelStage::Flat {
            if let Some(row) = self.selected_entry() {
                let current = self.current_provider.as_ref() == Some(&row.provider)
                    && self.current_model.as_ref() == Some(&row.id);
                if current && row.invalid_effort(self.current_effort.as_deref())
                    || self
                        .default_route(&row.provider, &row.id)
                        .is_some_and(|s| row.invalid_effort(s.reasoning_effort.as_deref()))
                {
                    return Some(Issue::Effort.hint());
                }
            }
            if self.image_only && self.stage_rows() == 0 {
                return Some(tr(k::MODEL_NO_IMAGE));
            }
            if self.stage_rows() == 0 {
                let query = self.filter.text().trim();
                let failed = self
                    .failures
                    .iter()
                    .find(|f| query.is_empty() || f.provider.eq_ignore_ascii_case(query));
                return self
                    .issue
                    .or_else(|| failed.map(|f| f.issue))
                    .map(Issue::hint);
            }
        }
        None
    }

    fn image_capability_lost(&self) -> bool {
        self.image_only
            && self.stage == ModelStage::Flat
            && self
                .selected_entry()
                .is_some_and(|row| row.capability != Capability::Supported)
    }

    pub(crate) fn can_confirm(&self) -> bool {
        self.can_open_details() && self.pending_issue().is_none() && !self.image_capability_lost()
    }

    pub(crate) fn can_open_details(&self) -> bool {
        self.conflict.is_none() && self.pending_pick.is_none() && self.stage_rows() != 0
    }

    pub(super) fn stale_selected(&self) -> bool {
        self.stale_effort.is_some() && self.cursor.cursor() == self.efforts.len() + 1
    }

    pub(super) fn selected_effort(&self) -> Option<&str> {
        if self.stale_selected() {
            return self.stale_effort.as_deref();
        }
        self.efforts
            .get(self.cursor.cursor())
            .and_then(|e| e.id.as_deref())
    }

    // An unavailable choice is a disabled row, never an adapter option or an implicit omission.
    pub(super) fn restore_effort(&mut self, preferred: Option<&str>) {
        self.stale_effort = preferred
            .filter(|id| !self.efforts.iter().any(|row| row.id.as_deref() == Some(id)))
            .map(str::to_owned);
        let index = self
            .effort_index(preferred)
            .unwrap_or(self.efforts.len() + 1);
        self.cursor.place(index, self.stage_rows());
    }

    pub(super) fn retain_route(
        &mut self,
        provider: &str,
        id: &str,
        old: Option<&FlatModelEntry>,
    ) -> usize {
        if let Some(index) = self.models.iter().position(|m| m.matches(provider, id)) {
            let row = &mut self.models[index];
            if let Some(old) = old
                && row.issue.is_some()
                && row.efforts.is_none()
            {
                row.name.clone_from(&old.name);
                row.description.clone_from(&old.description);
            }
            return index;
        }
        let mut stale =
            FlatModelEntry::missing(provider.into(), id.into(), self.missing_reason(provider));
        if let Some(old) = old {
            stale.name.clone_from(&old.name);
            stale.description.clone_from(&old.description);
        }
        let index = self.models.len();
        self.models.push(stale);
        index
    }

    // A provider update always carries a complete flat frame, even in an effort subpage.
    // Rebuild its parent too, so Esc can never restore an older catalog.
    pub(crate) fn preserve_window_from(&mut self, previous: &Self) {
        if self.stage == ModelStage::Flat && previous.stage == ModelStage::Reasoning {
            let (Some(provider), Some(id)) = (&previous.browse_provider, &previous.browse_model)
            else {
                return;
            };
            let index = self.retain_route(provider, id, None);
            let row = &self.models[index];
            let issue = row.issue;
            let efforts = row.efforts.clone().unwrap_or_default();
            if let Some(parent) = &previous.previous_flat {
                let mut flat = self.clone();
                flat.preserve_window_from(parent);
                self.previous_flat = Some(Box::new(flat));
            }
            self.stage = ModelStage::Reasoning;
            self.models.clear();
            self.browse_provider = Some(provider.clone());
            self.browse_model = Some(id.clone());
            self.efforts = efforts;
            self.issue = issue;
            self.filter_focused = false;
        }
        if self.stage != previous.stage
            || self.browse_provider != previous.browse_provider
            || self.browse_model != previous.browse_model
        {
            return;
        }
        if self.scope.is_some() {
            self.scope = previous.scope.or(self.scope);
        }
        match self.stage {
            ModelStage::Flat => {
                self.image_only = previous.image_only;
                self.filter = previous.filter.clone();
                self.filter_focused = previous.filter_focused;
                if let Some(old) = previous.selected_entry() {
                    let index = self.retain_route(&old.provider, &old.id, Some(old));
                    if !self.visible_models().contains(&index) {
                        // A provider can rename the model so the old filter no longer matches.
                        self.pinned = Some(index);
                    }
                    self.refilter(Some((old.provider.clone(), old.id.clone())));
                } else {
                    self.refilter(None);
                }
            }
            ModelStage::Reasoning => self.restore_effort(previous.selected_effort()),
        }
        self.viewport = previous.viewport;
        self.viewport.forget_rows();
        self.details = previous.details.clone();
        self.details_viewport = previous.details_viewport;
        self.details_restore = previous.details_restore;
        self.conflict.clone_from(&previous.conflict);
        if let Some(ModelDetailsTarget::Model { provider, id }) = &previous.details {
            self.retain_route(
                provider,
                id,
                previous.models.iter().find(|row| row.matches(provider, id)),
            );
        }
    }
}
