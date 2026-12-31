use super::modal_sheet::ModalLayer;
use super::sheet_controller::{ListSheetAction, ListSheetController};
use super::ui_runtime::UiIntent;
use super::*;
use crate::list_input::{ClickTracker, QueryEditor};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct Route {
    pub provider: String,
    pub model: String,
}

impl Route {
    pub fn name(&self) -> String {
        format!("{}/{}", self.provider, self.model)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(untagged)]
pub(crate) enum Source {
    Mode(String),
    Fixed(Route),
}

pub(crate) fn mode(name: &str) -> &str {
    match name {
        "primary" => tr(k::AUX_PRIMARY),
        "auxiliary" => tr(k::AUX_FOLLOW),
        _ => name,
    }
}

pub(crate) fn source(item: &Source) -> String {
    match item {
        Source::Mode(name) => mode(name).to_owned(),
        Source::Fixed(route) => route.name(),
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Preference {
    pub model: Option<Source>,
    pub reasoning_effort: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Entry {
    pub ns: String,
    pub access: String,
    pub revision: Option<u64>,
    pub reason: Option<String>,
    pub user: Preference,
    pub value: Preference,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Resolution {
    pub source: Source,
    pub route: Option<Route>,
    pub policy: String,
    pub effort: Option<String>,
    pub ignored_effort: Option<String>,
    pub issue: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Mode {
    pub model: Option<Source>,
    pub source: Source,
    pub route: Option<Route>,
    pub issue: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Task {
    pub id: String,
    pub entry: Entry,
    pub registered: Option<bool>,
    pub enabled: Option<bool>,
    pub mode: Option<String>,
    pub default_model: String,
    pub default_effort: String,
    pub actual: Resolution,
    pub sources: Vec<Mode>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Model {
    #[serde(flatten)]
    pub route: Route,
    pub efforts: Vec<String>,
    pub default_effort: Option<String>,
    pub issue: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Failure {
    pub provider: String,
    pub issue: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Impact {
    pub id: String,
    pub after: Resolution,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Preview {
    id: String,
    request_id: String,
    draft: Preference,
    pub next: Resolution,
    pub affected: Vec<Impact>,
    pub cross_provider: bool,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Receipt {
    id: String,
    pub status: String,
    pub fields: Option<Vec<String>>,
    pub reason: Option<String>,
    pub saved: Option<bool>,
    pub effective: Option<bool>,
    #[serde(default)]
    pub pending: bool,
    #[serde(default, rename = "previewOnly")]
    pub preview_only: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct View {
    snapshot_id: u32,
    revision: u32,
    #[serde(default)]
    open: bool,
    #[serde(default)]
    pub loading: bool,
    pub profile: String,
    pub primary: Option<Route>,
    pub automatic: Option<Source>,
    pub models: Vec<Model>,
    pub failures: Vec<Failure>,
    pub unavailable: bool,
    pub rows: Vec<Task>,
    request_id: Option<String>,
    pub preview: Option<Preview>,
    pub result: Option<Receipt>,
}

#[derive(Debug, PartialEq, Eq, Clone, Copy, Default)]
pub(crate) enum Page {
    #[default]
    Overview,
    Model,
    Effort,
    Review,
    Discard,
}

/// Selection follows identity across provider updates, even while the row is absent.
#[derive(Debug, PartialEq, Eq, Clone)]
pub(crate) enum Target {
    Task(String),
    Route(Option<Source>),
    Effort(Option<String>),
    Button(bool),
}

#[derive(Debug)]
pub(crate) struct Panel {
    pub view: View,
    pub page: Page,
    task: String,
    pub edits: HashMap<String, Preference>,
    pub filter: QueryEditor,
    pub focus: Target,
    pub scroll: usize,
    pub last_scroll: usize,
    pub height: usize,
    pub changed: bool,
    pub waiting: Option<String>,
    pub saving: bool,
    pub reviewed: bool,
    pub leaving: bool,
    review_from: Page,
    click: ClickTracker<Target>,
    sequence: u64,
}

impl Panel {
    fn new(view: View) -> Self {
        let task = view.rows[0].id.clone();
        Self {
            view,
            task: task.clone(),
            page: Page::Overview,
            focus: Target::Task(task),
            edits: HashMap::new(),
            filter: QueryEditor::new(),
            scroll: 0,
            last_scroll: 0,
            height: 1,
            changed: false,
            waiting: None,
            saving: false,
            reviewed: false,
            leaving: false,
            review_from: Page::Overview,
            click: ClickTracker::new(),
            sequence: 0,
        }
    }

    pub fn row(&self) -> &Task {
        self.view
            .rows
            .iter()
            .find(|row| row.id == self.task)
            .unwrap()
    }

    pub fn draft(&self) -> &Preference {
        self.edits.get(&self.task).unwrap_or(&self.row().entry.user)
    }

    pub fn position(&self) -> (Page, Target, usize, QueryEditor) {
        (
            self.page,
            self.focus.clone(),
            self.scroll,
            self.filter.clone(),
        )
    }

    pub fn can_open_help(&self) -> bool {
        self.page != Page::Model || self.filter.is_empty()
    }

    fn update(&mut self, mut view: View) {
        if view.snapshot_id != self.view.snapshot_id
            || view.revision <= self.view.revision
            || !view.rows.iter().any(|row| row.id == self.task)
        {
            return;
        }
        if let Some(id) = &view.request_id {
            if self.waiting.as_ref() != Some(id) || self.page != Page::Review {
                return;
            }
            if let Some(preview) = &view.preview {
                if self.saving
                    || preview.request_id != *id
                    || preview.id != self.task
                    || preview.draft != *self.draft()
                {
                    return;
                }
                self.changed = false;
            } else if let Some(result) = &view.result {
                if result.id != self.task {
                    return;
                }
                if self.saving && result.status == "saved" && result.saved == Some(true) {
                    self.edits.remove(&self.task);
                    self.review_from = Page::Overview;
                }
                self.changed = result.status == "conflict";
            } else {
                return;
            }
            self.scroll = 0;
        } else {
            // An external refresh invalidates any confirmation, including its button focus.
            let previous = self.row();
            let next = view.rows.iter().find(|row| row.id == self.task).unwrap();
            let values_changed = view.profile != self.view.profile
                || previous.entry.revision.is_some()
                    && next.entry.revision.is_some()
                    && (previous.entry.revision != next.entry.revision
                        || previous.entry.value != next.entry.value
                        || previous.entry.user != next.entry.user);
            let updated = values_changed || previous.entry.access != next.entry.access;
            self.changed |= self.edits.contains_key(&self.task)
                && (values_changed
                    || self.page == Page::Review
                        && (self.waiting.is_some() || self.view.preview.is_some()));
            view.preview = None;
            if !updated && !self.view.loading {
                view.result = self.view.result.take();
            }
        }
        if !view.result.as_ref().is_some_and(|r| r.pending) {
            self.waiting = None;
            self.saving = false;
            self.leaving = false;
        }
        if self.page == Page::Review {
            self.focus = Target::Button(false);
            self.reviewed = false;
            self.scroll = 0;
        }
        self.click.clear();
        self.view = view;
    }

    pub fn route(&self, source: &Option<Source>) -> Option<&Route> {
        match source {
            Some(Source::Fixed(route)) => self
                .view
                .models
                .iter()
                .find(|m| m.route == *route)
                .map(|m| &m.route),
            _ => self
                .row()
                .sources
                .iter()
                .find(|m| &m.model == source)?
                .route
                .as_ref(),
        }
    }

    pub fn model(&self) -> Option<&Model> {
        let route = self.route(&self.draft().model)?;
        self.view.models.iter().find(|m| &m.route == route)
    }

    pub fn issue(&self, source: &Option<Source>) -> Option<&str> {
        if self.view.loading || self.view.unavailable {
            return Some("unavailable");
        }
        if let Some(Source::Fixed(route)) = source {
            if let Some(m) = self.view.models.iter().find(|m| m.route == *route) {
                return m.issue.as_deref();
            }
            return Some(
                self.view
                    .failures
                    .iter()
                    .find(|f| f.provider == route.provider)
                    .map_or("removed", |f| f.issue.as_str()),
            );
        }
        self.row()
            .sources
            .iter()
            .find(|m| &m.model == source)
            .map_or(Some("unavailable"), |m| m.issue.as_deref())
    }

    pub fn validation(&self) -> Option<&str> {
        let draft = self.draft();
        if let Some(issue) = self.issue(&draft.model) {
            return Some(issue);
        }
        if draft
            .reasoning_effort
            .as_ref()
            .is_some_and(|level| !self.model().is_some_and(|m| m.efforts.contains(level)))
        {
            return Some("effort");
        }
        None
    }

    pub fn route_options(&self) -> impl Iterator<Item = (Option<Source>, bool, String)> {
        let filter = self.filter.text().to_lowercase();
        let mode_filter = filter.clone();
        let modes = self.row().sources.iter().filter_map(move |item| {
            let name = match &item.model {
                Some(model) => source(model),
                None => format!("{} · {}", tr(k::SETTINGS_INHERITED), source(&item.source)),
            };
            let matches = mode_filter.is_empty()
                || name.to_lowercase().contains(&mode_filter)
                || matches!(&item.source, Source::Mode(mode) if mode.to_lowercase().contains(&mode_filter))
                || item.route.as_ref().is_some_and(|route| route.name().to_lowercase().contains(&mode_filter));
            matches.then(|| (item.model.clone(), item.issue.is_some(), name))
        });
        let fixed = self.view.models.iter().filter_map(move |model| {
            let name = model.route.name();
            (filter.is_empty() || name.to_lowercase().contains(&filter)).then(|| {
                (
                    Some(Source::Fixed(model.route.clone())),
                    model.issue.is_some(),
                    name,
                )
            })
        });
        modes.chain(fixed)
    }

    pub fn options(&self) -> Vec<Target> {
        match self.page {
            Page::Overview => self
                .view
                .rows
                .iter()
                .map(|row| Target::Task(row.id.clone()))
                .collect(),
            Page::Model => self
                .route_options()
                .map(|(model, ..)| Target::Route(model))
                .collect(),
            Page::Effort => std::iter::once(Target::Effort(None))
                .chain(
                    self.model()
                        .into_iter()
                        .flat_map(|m| &m.efforts)
                        .map(|level| Target::Effort(Some(level.clone()))),
                )
                .collect(),
            Page::Discard | Page::Review if self.buttons() => {
                vec![Target::Button(false), Target::Button(true)]
            }
            _ => Vec::new(),
        }
    }

    pub fn buttons(&self) -> bool {
        self.page == Page::Discard
            || self.page == Page::Review && self.view.preview.is_some() && self.waiting.is_none()
    }

    fn action(&self, kind: &str) -> TuiAction {
        let mut action = TuiAction::cancel();
        action.r#type = format!("auxiliary-{kind}");
        action.snapshot_id = Some(self.view.snapshot_id);
        action
    }

    fn show(&mut self, page: Page) {
        self.page = page;
        self.scroll = 0;
        self.last_scroll = 0;
        self.click.clear();
        self.view.preview = None;
        self.view.result = None;
        self.waiting = None;
        self.focus = match page {
            Page::Overview => Target::Task(self.task.clone()),
            Page::Model => Target::Route(self.draft().model.clone()),
            Page::Effort => Target::Effort(self.draft().reasoning_effort.clone()),
            _ => Target::Button(false),
        };
    }

    pub fn can_preview(&self) -> bool {
        self.row().entry.access == "available"
            && !self.view.loading
            && self.waiting.is_none()
            && self.validation().is_none()
            && self.draft() != &self.row().entry.user
    }

    fn preview(&mut self) -> Option<TuiAction> {
        if self.page != Page::Review {
            self.review_from = self.page;
        }
        self.show(Page::Review);
        if !self.can_preview() {
            return None;
        }
        self.sequence += 1;
        self.waiting = Some(format!("aux-{}-{}", self.view.snapshot_id, self.sequence));
        let mut action = self.action("preview");
        action.revision = Some(self.view.revision);
        action.request_id.clone_from(&self.waiting);
        action.row_id = Some(self.task.clone());
        action.values = Some(HashMap::from([
            ("model".to_owned(), serde_json::json!(self.draft().model)),
            (
                "reasoningEffort".to_owned(),
                serde_json::json!(self.draft().reasoning_effort),
            ),
        ]));
        Some(action)
    }

    fn back(&mut self) -> Option<TuiAction> {
        match self.page {
            Page::Overview if self.edits.is_empty() => return Some(self.action("close")),
            Page::Overview => self.show(Page::Discard),
            Page::Review => self.show(self.review_from),
            Page::Effort => self.show(Page::Model),
            Page::Model if !self.filter.is_empty() => {
                self.filter.clear();
                self.refilter();
            }
            Page::Model | Page::Discard => {
                if self.draft() == &self.row().entry.user {
                    self.edits.remove(&self.task);
                }
                self.show(Page::Overview);
            }
        }
        None
    }

    fn confirm(&mut self) -> Option<TuiAction> {
        if self.waiting.is_some() {
            return None;
        }
        match self.page {
            Page::Overview => {
                if self.row().entry.access == "available" || self.edits.contains_key(&self.task) {
                    self.edits.insert(self.task.clone(), self.draft().clone());
                    self.filter.clear();
                    self.show(Page::Model);
                }
            }
            Page::Model if self.options().contains(&self.focus) => {
                if let Target::Route(source) = &self.focus
                    && self.issue(source).is_none()
                {
                    self.edits.get_mut(&self.task)?.model = source.clone();
                    self.show(Page::Effort);
                }
            }
            Page::Effort if self.options().contains(&self.focus) => {
                if let Target::Effort(level) = &self.focus {
                    self.edits.get_mut(&self.task)?.reasoning_effort = level.clone();
                    return self.preview();
                }
            }
            Page::Review if self.view.preview.is_none() => {
                if self
                    .view
                    .result
                    .as_ref()
                    .is_some_and(|r| r.status == "saved")
                {
                    return self.back();
                }
                if self.can_preview() {
                    return self.preview();
                }
            }
            Page::Review | Page::Discard if self.focus != Target::Button(true) => {
                return self.back();
            }
            Page::Discard => return Some(self.action("close")),
            Page::Review if self.reviewed && self.scroll == self.last_scroll => {
                let preview = self.view.preview.take()?;
                let mut action = self.action("apply");
                action.revision = Some(self.view.revision);
                action.request_id = Some(preview.request_id);
                self.waiting.clone_from(&action.request_id);
                self.saving = true;
                return Some(action);
            }
            _ => {}
        }
        None
    }

    fn select(&mut self, target: Target) {
        if let Target::Task(id) = &target {
            self.task.clone_from(id);
            self.changed = false;
        }
        self.focus = target;
        self.scroll = 0;
    }

    fn refilter(&mut self) {
        let options = self.options();
        if !options.contains(&self.focus)
            && let Some(first) = options.into_iter().next()
        {
            self.select(first);
        }
    }

    pub fn paste(&mut self, text: &str) -> bool {
        if self.page != Page::Model || !self.filter.insert_paste(text) {
            return false;
        }
        self.refilter();
        true
    }

    fn key(&mut self, key: &KeyEvent) -> Option<TuiAction> {
        use ListSheetAction::{
            Back, Backspace, Confirm, ControlMove, Delete, End, Home, Move, Page as PageBy, Step,
            SwitchTab, Text,
        };
        if key.kind == KeyEventKind::Release {
            return None;
        }
        let input = ListSheetController::handle_key(key, false);
        let press = key.kind == KeyEventKind::Press && key.modifiers.is_empty();
        if self.saving {
            if press {
                if input == Back && self.leaving {
                    return Some(self.action("close"));
                }
                self.leaving = input == Back;
            }
            return None;
        }
        if press && input == Back {
            return self.back();
        }
        if (self.page != Page::Model && press && input == Text('r')
            || key.kind == KeyEventKind::Press
                && key.modifiers == KeyModifiers::CONTROL
                && input == Text('r'))
            && self.page != Page::Discard
        {
            self.view.preview = None;
            if self.page == Page::Review {
                self.focus = Target::Button(false);
            }
            self.waiting = None;
            self.view.loading = true;
            return Some(self.action("refresh"));
        }
        if self.view.loading || self.waiting.is_some() {
            return None;
        }
        if press && input == Confirm {
            return self.confirm();
        }
        if self.page == Page::Overview
            && press
            && input == Text('u')
            && self.row().entry.access == "available"
            && self.row().entry.user != Preference::default()
        {
            self.edits.insert(self.task.clone(), Preference::default());
            return self.preview();
        }
        if self.page == Page::Review || self.page == Page::Discard {
            match input {
                Step(delta) | SwitchTab(delta) if self.buttons() => {
                    self.focus = Target::Button(
                        delta > 0
                            && (self.page == Page::Discard || self.reviewed)
                            && self.scroll == self.last_scroll,
                    )
                }
                Move(delta) | PageBy(delta) | ControlMove(delta) => {
                    let step = if matches!(input, PageBy(_)) {
                        self.height
                    } else {
                        1
                    };
                    self.scroll = self
                        .scroll
                        .saturating_add_signed(delta * step as isize)
                        .min(self.last_scroll);
                    self.focus = Target::Button(false);
                }
                _ => {}
            }
            return None;
        }
        match input {
            PageBy(delta) if self.page == Page::Overview => {
                self.scroll = self
                    .scroll
                    .saturating_add_signed(delta * self.height as isize)
                    .min(self.last_scroll);
            }
            Move(delta) | ControlMove(delta) | PageBy(delta) => {
                let options = self.options();
                let current = options.iter().position(|item| item == &self.focus);
                let step = if matches!(input, PageBy(_)) {
                    self.height
                } else {
                    1
                };
                let index = current
                    .map_or(0, |i| i.saturating_add_signed(delta * step as isize))
                    .min(options.len().saturating_sub(1));
                self.select(options.into_iter().nth(index)?);
            }
            _ if self.page == Page::Model
                && matches!(key.modifiers, KeyModifiers::NONE | KeyModifiers::SHIFT) =>
            {
                match input {
                    Text(ch) => {
                        self.filter.insert_char(ch);
                    }
                    Backspace => {
                        self.filter.backspace();
                    }
                    Delete => {
                        self.filter.delete();
                    }
                    Step(delta) if delta < 0 => self.filter.move_left(),
                    Step(_) => self.filter.move_right(),
                    Home => self.filter.home(),
                    End => self.filter.end(),
                    _ => return None,
                }
                self.refilter();
            }
            _ => {}
        }
        None
    }
}

impl TimelineModel {
    pub(crate) fn update_auxiliary(&mut self, payload: &Value) {
        let Ok(view) = serde_json::from_value::<View>(payload.clone()) else {
            return;
        };
        if view.rows.is_empty() || view.revision == 0 {
            return;
        }
        if view.open && view.snapshot_id > self.sheet.auxiliary_snapshot {
            self.close_sheet_help();
            self.resolve_pending_to_composer();
            self.sheet.auxiliary_snapshot = view.snapshot_id;
            self.sheet.auxiliary = Some(Panel::new(view));
        } else if let Some(panel) = &mut self.sheet.auxiliary {
            panel.update(view);
        }
        self.dirty = true;
    }

    pub(crate) fn auxiliary_key(&mut self, key: &KeyEvent) -> Vec<TuiAction> {
        let Some(panel) = &mut self.sheet.auxiliary else {
            return Vec::new();
        };
        let before = panel.page;
        panel.click.clear();
        let action = panel.key(key);
        if action
            .as_ref()
            .is_some_and(|a| a.r#type == "auxiliary-close")
        {
            let pending = panel.saving;
            self.sheet.auxiliary = None;
            self.command_hint = None;
            if pending {
                self.set_transient_notice(tr(k::AUX_LEFT_UNKNOWN));
            }
            self.sheet.runtime.guard_transition(key.code);
        } else if panel.page != before || action.is_some() {
            self.sheet.runtime.guard_transition(key.code);
        }
        action.into_iter().collect()
    }

    pub(crate) fn auxiliary_mouse(&mut self, mouse: &MouseEvent) -> Vec<TuiAction> {
        let sheet = ModalLayer::Auxiliary;
        let key = match self.sheet_pointer(mouse, sheet) {
            Some(UiIntent::Help) => {
                self.toggle_sheet_help(sheet);
                return Vec::new();
            }
            Some(UiIntent::Scroll(delta)) if self.sheet.help == Some(sheet) => {
                self.sheet.scroll_help(delta);
                return Vec::new();
            }
            _ if self.sheet.help == Some(sheet) => return Vec::new(),
            Some(UiIntent::Dismiss) => KeyCode::Esc,
            Some(UiIntent::Auxiliary(target)) => {
                let Some(panel) = &mut self.sheet.auxiliary else {
                    return Vec::new();
                };
                if !panel.options().contains(&target)
                    || panel.view.loading
                    || panel.waiting.is_some()
                {
                    return Vec::new();
                }
                if matches!(target, Target::Button(_)) {
                    if panel.scroll != panel.last_scroll
                        || panel.page == Page::Review && !panel.reviewed
                    {
                        return Vec::new();
                    }
                    panel.focus = target.clone();
                } else {
                    panel.select(target.clone());
                }
                if !panel.click.click(target) {
                    return Vec::new();
                }
                KeyCode::Enter
            }
            _ => return Vec::new(),
        };
        self.auxiliary_key(&KeyEvent::new(key, KeyModifiers::NONE))
    }
}
