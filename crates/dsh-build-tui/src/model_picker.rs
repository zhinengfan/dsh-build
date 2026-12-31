//! Model catalog and effort picker. The host resolves capabilities and owns
//! session selection and Profile persistence. The picker owns navigation and
//! accepts lookup results only while their request is open.

mod catalog;
mod conflict;
mod rows;

use catalog::{Capability, Failure, Issue, read_efforts};
pub(crate) use conflict::ImageConflict;
pub(crate) use rows::model_field_rows;
use rows::{Catalog, RowState};

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use serde_json::Value;

use crate::dto::TuiAction;
use crate::i18n::{k, tr, tw};
use crate::list_input::{
    ClickTracker, ListCursor, ListEdge, ListViewport, QueryEditor, keep_identity,
};
use crate::render::primitives::{muted_line, section_heading};
use crate::tui::sheet_controller::{
    DocDialogAction, DocDialogController, ListSheetAction, ListSheetController,
};

/// 选择器阶段（`payload.stage`：`'flat' | 'reasoning'`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelStage {
    /// 全目录扁平模糊列表（`/model` 无参入口）。
    Flat,
    /// effort 子阶段（reasoning 模型自扁平列表链入，或 `/effort` 无参）。
    Reasoning,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelPickerScope {
    Session,
    Profile,
}

impl ModelPickerScope {
    pub(crate) const ALL: [Self; 2] = [Self::Session, Self::Profile];

    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Session => "session",
            Self::Profile => "profile",
        }
    }
}

/// 扁平列表的一个条目（来自 TS 的全目录 catalog；provider 是行元数据）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlatModelEntry {
    pub provider: String,
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    capability: Capability,
    efforts: Option<Vec<EffortOption>>,
    issue: Option<Issue>,
}

/// 一个 reasoning effort 选项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffortOption {
    pub id: Option<String>,
    pub name: String,
    pub description: Option<String>,
}

/// 渲染行的鼠标命中 id（渲染层逐行写入 `TimelineModel::model_picker_hit`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelHitRow {
    /// 不可点击行（section 头 / footer / 空结果提示）。
    None,
    /// 扁平阶段的常驻筛选行：单击把查询光标放回文末（可继续直接打字）。
    Filter,
    /// 候选行（当前阶段的可见列表空间：扁平 = `visible_models()` 下标，
    /// effort = `efforts` 下标或末尾的提供方默认操作）。
    Row(usize),
}

/// 渲染层写入的命中几何：内区矩形 + 内区第 i 行的命中 id。
#[derive(Debug, Clone, PartialEq)]
pub struct ModelPickerHit {
    pub inner: Rect,
    pub body: Rect,
    pub scopes: [Rect; 2],
    pub rows: Vec<ModelHitRow>,
}

/// Full descriptions retain the selected route or effort across catalog updates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelDetailsTarget {
    Model { provider: String, id: String },
    Effort(Option<String>),
}

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct SavedModel {
    provider: String,
    model: String,
    reasoning_effort: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ModelPicker {
    pub stage: ModelStage,
    pub scope: Option<ModelPickerScope>,
    pub models: Vec<FlatModelEntry>,
    pub efforts: Vec<EffortOption>,
    saved: Option<SavedModel>,
    issue: Option<Issue>,
    failures: Vec<Failure>,
    stale_effort: Option<String>,
    pinned: Option<usize>,
    pub(crate) image_only: bool,
    pub(crate) snapshot_id: Option<u32>,
    pub(crate) feedback: Option<String>,
    pub(crate) conflict: Option<ImageConflict>,
    pub(crate) pending_pick: Option<String>,
    pub(crate) previous_flat: Option<Box<ModelPicker>>,
    pub current_provider: Option<String>,
    pub current_model: Option<String>,
    pub current_effort: Option<String>,
    /// effort 子阶段正在确认的 exact 路由（来自顶层 `payload.provider` /
    /// `payload.model`，即扁平列表选中行回传的那一对，而非
    /// `payload.current.*`）—— model-apply 用这一对，不依赖当前真实选择
    /// （用户在浏览 A 而当前是 B 时，动作必须 emit A）。
    pub browse_provider: Option<String>,
    pub browse_model: Option<String>,
    pub revision: u32,
    /// 选中行（可见列表空间）+ 浏览态 `gg`/`G`；上下到端停住。
    pub cursor: ListCursor,
    /// 目录刷新保留过滤串和编辑光标。仅扁平阶段消费；
    /// 共用 [`QueryEditor`]：直接打字即筛，左右/Home/End 移动查询光标，
    /// Backspace/Delete 编辑中间字符，粘贴剔除控制字符。
    pub filter: QueryEditor,
    pub(crate) filter_focused: bool,
    /// 可见窗口：滚轮只滚视口、不改选中；选中被滚出屏幕时第一次 Enter 只
    /// 把它显露回来（再次 Enter 才执行）。
    pub viewport: ListViewport,
    /// 详情视图（`Ctrl+O` 打开、`Esc`/`Ctrl+O` 返回）。
    pub details: Option<ModelDetailsTarget>,
    /// 详情视图自己的阅读窗口（纯滚动，不跟随选中）。首次打开从正文起点。
    pub details_viewport: ListViewport,
    /// 打开详情前的列表窗口/滚动位置：关闭详情时原样恢复。
    details_restore: Option<ListViewport>,
    /// 上一帧详情内容占的**物理行数**（长值按宽度折行后）：翻页/滚轮的上界。
    details_total: usize,
    /// 同一行的双击判定（单击只选中，双击才执行）。
    click: ClickTracker<ModelDetailsTarget>,
    pub closed: bool,
}

impl ModelPicker {
    // Omission follows the provider default. It is not an adapter effort ID.
    fn has_default_action(&self) -> bool {
        !self.efforts.is_empty() || self.stale_effort.is_some()
    }

    fn effort_index(&self, id: Option<&str>) -> Option<usize> {
        if id.is_none() {
            return self.has_default_action().then_some(self.efforts.len());
        }
        self.efforts
            .iter()
            .position(|effort| effort.id.as_deref() == id)
            .or_else(|| (id == self.stale_effort.as_deref()).then_some(self.efforts.len() + 1))
    }

    fn default_selected(&self) -> bool {
        self.stage == ModelStage::Reasoning
            && self.has_default_action()
            && self.cursor.cursor() == self.efforts.len()
    }

    /// 当前阶段的行数（导航与渲染共用单一事实源）。
    pub(crate) fn stage_rows(&self) -> usize {
        match self.stage {
            ModelStage::Flat => self.visible_models().len(),
            ModelStage::Reasoning => {
                self.efforts.len()
                    + usize::from(self.has_default_action())
                    + usize::from(self.stale_effort.is_some())
            }
        }
    }

    /// 扁平阶段模糊过滤后的可见列表（`models` 索引空间）。空过滤 = 目录
    /// 原序；非空 = `crate::fuzzy::fuzzy_match` 子序列命中（haystack =
    /// `id + name + provider`，大小写不敏感），评分降序、同分保持目录原序
    /// （与 slash 菜单同一匹配器与排序约定）。
    pub fn visible_models(&self) -> Vec<usize> {
        let query = self.filter.text().trim();
        let visible = |idx: usize, entry: &FlatModelEntry| {
            !self.image_only
                || self.pinned == Some(idx)
                || entry.capability == Capability::Supported && entry.issue.is_none()
        };
        if query.is_empty() {
            return self
                .models
                .iter()
                .enumerate()
                .filter_map(|(idx, m)| visible(idx, m).then_some(idx))
                .collect();
        }
        let mut scored: Vec<(usize, i64)> = self
            .models
            .iter()
            .enumerate()
            .filter_map(|(idx, m)| {
                if !visible(idx, m) {
                    return None;
                }
                let haystack = format!("{} {} {}", m.id, m.name, m.provider);
                crate::fuzzy::fuzzy_match(&haystack, query)
                    .map(|hit| (idx, hit.score))
                    .or_else(|| (self.pinned == Some(idx)).then_some((idx, i64::MIN)))
            })
            .collect();
        scored.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        scored.into_iter().map(|(idx, _)| idx).collect()
    }

    /// 光标行在 `render_lines()` 输出里的索引（渲染层视口裁剪用）。
    /// section 头恒在首行；扁平阶段常驻筛选行再 +1。
    pub fn cursor_line(&self) -> usize {
        1 + usize::from(self.stage == ModelStage::Flat) + self.cursor.cursor()
    }

    fn browse_is_current(&self) -> bool {
        self.browse_provider == self.current_provider && self.browse_model == self.current_model
    }

    fn default_route(&self, provider: &str, model: &str) -> Option<&SavedModel> {
        self.saved
            .as_ref()
            .filter(|saved| saved.provider == provider && saved.model == model)
    }

    fn browse_default(&self) -> Option<&SavedModel> {
        self.default_route(
            self.browse_provider.as_deref()?,
            self.browse_model.as_deref()?,
        )
    }

    pub(crate) fn selection_summary(&self, width: usize) -> Vec<Line<'static>> {
        use crate::selection::{display_width, field_line, shorten_middle};
        use crate::theme;

        let saved_label = tr(if width < 56 || self.stage == ModelStage::Reasoning {
            k::MODEL_DEFAULT
        } else {
            k::MODEL_SAVED
        });
        let indent = if width < 56 { 8 } else { 12 }.max(display_width(saved_label) + 1);
        let route = |provider: &str, id: &str, effort: Option<&str>| {
            use crate::render::tool::single_line;
            let provider = single_line(provider);
            let id = single_line(id);
            let effort = single_line(effort.unwrap_or_else(|| tr(k::MODEL_OMIT)));
            let room = width.saturating_sub(indent + 4);
            let level = shorten_middle(&effort, room.saturating_sub(4));
            let available = room.saturating_sub(display_width(&level));
            let provider_width = (available / 3).max(available.saturating_sub(display_width(&id)));
            let provider = shorten_middle(&provider, provider_width);
            let model = shorten_middle(&id, available.saturating_sub(display_width(&provider)));
            format!("{provider}/{model} · {level}")
        };
        let current = self
            .current_provider
            .as_deref()
            .zip(self.current_model.as_deref())
            .map(|(p, id)| route(p, id, self.current_effort.as_deref()));
        let saved = self
            .saved
            .as_ref()
            .map(|s| route(&s.provider, &s.model, s.reasoning_effort.as_deref()));
        vec![
            field_line(
                tr(k::MODEL_NOW),
                indent,
                current.as_deref().unwrap_or(tr(k::PAGE_UNKNOWN)),
                theme::current_choice_name(),
                width,
            ),
            field_line(
                saved_label,
                indent,
                saved.as_deref().unwrap_or(tr(k::PAGE_UNKNOWN)),
                theme::panel_caption(),
                width,
            ),
        ]
    }

    fn target_line(
        label: &str,
        provider: &str,
        model: &str,
        effort: Option<&str>,
        width: Option<usize>,
    ) -> Line<'static> {
        use crate::selection::{display_width, shorten_middle};
        let effort = effort.unwrap_or_else(|| tr(k::MODEL_OMIT));
        let width = width.unwrap_or(usize::MAX);
        let full = format!("{label} {provider}/{model} · {effort}");
        let text = if display_width(&full) <= width {
            full
        } else {
            let route = format!("{provider}/{model}");
            let suffix = format!(" · {effort}");
            let room = width.saturating_sub(display_width(&suffix));
            if display_width(label) + 1 + display_width(&route) <= room {
                format!("{label} {route}{suffix}")
            } else if display_width(label) + 2 + display_width(model) <= room {
                format!("{label}  {model}{suffix}")
            } else if display_width(model) <= room {
                format!("{model}{suffix}")
            } else if room >= 3 {
                format!("{}{suffix}", shorten_middle(model, room))
            } else {
                shorten_middle(&format!("{route}{suffix}"), width)
            }
        };
        Line::styled(text, crate::theme::info())
    }

    fn profile_route_change(&self) -> Option<(&SavedModel, &str, &str)> {
        if self.scope != Some(ModelPickerScope::Profile) || self.pending_pick.is_some() {
            return None;
        }
        let saved = self.saved.as_ref()?;
        let (provider, model) = match self.stage {
            ModelStage::Flat => {
                let visible = self.visible_models();
                let entry = self.models.get(*visible.get(self.cursor.cursor())?)?;
                (entry.provider.as_str(), entry.id.as_str())
            }
            ModelStage::Reasoning => (
                self.browse_provider.as_deref()?,
                self.browse_model.as_deref()?,
            ),
        };
        (saved.provider != provider || saved.model != model).then_some((saved, provider, model))
    }

    pub(crate) fn list_capacity(&self) -> usize {
        match self.stage {
            ModelStage::Flat => self.models.len(),
            ModelStage::Reasoning => self.stage_rows(),
        }
        .max(1)
    }

    pub(crate) fn default_route_can_change(&self) -> bool {
        self.stage == ModelStage::Flat
            && self.scope == Some(ModelPickerScope::Profile)
            && self.pending_pick.is_none()
            && self.saved.as_ref().is_some_and(|saved| {
                self.models
                    .iter()
                    .any(|row| row.provider != saved.provider || row.id != saved.model)
            })
    }

    pub(crate) fn catalog_heading(&self, width: usize) -> Option<Line<'static>> {
        let catalog = Catalog::new(Some(width), &self.models);
        (self.stage == ModelStage::Flat && !catalog.cards()).then(|| catalog.heading())
    }

    pub(crate) fn selected_explanation(&self) -> Option<&str> {
        let cursor = self.cursor.cursor();
        match self.stage {
            ModelStage::Flat => self
                .models
                .get(*self.visible_models().get(cursor)?)?
                .description
                .as_deref(),
            ModelStage::Reasoning if self.default_selected() => {
                Some(tr(k::MODEL_EFFORT_AUTO_DESCRIPTION))
            }
            ModelStage::Reasoning => self.efforts.get(cursor)?.description.as_deref(),
        }
        .filter(|text| !text.trim().is_empty())
    }

    fn profile_route_hint(&self, width: Option<usize>) -> Option<Line<'static>> {
        use crate::selection::{display_width, truncate};

        let (saved, provider, model) = self.profile_route_change()?;
        let from = format!("{}/{}", saved.provider, saved.model);
        let to = format!("{provider}/{model}");
        let label = tr(k::MODEL_ROUTE_CHANGE);
        let width = width.unwrap_or(usize::MAX);
        let detailed = self.efforts.get(self.cursor.cursor()).map(|pending| {
            let default = tr(k::MODEL_OMIT);
            let previous = saved.reasoning_effort.as_deref().unwrap_or(default);
            let pending = pending.id.as_deref().unwrap_or(default);
            format!("{label} {from} ({previous}) → {to} ({pending})")
        });
        let routes_width = display_width(&from) + display_width(&to) + 3;
        let line = if let Some(line) = detailed.filter(|line| display_width(line) <= width) {
            line
        } else if routes_width + display_width(label) < width {
            format!("{label} {from} → {to}")
        } else if routes_width <= width {
            format!("{from} → {to}")
        } else {
            fn short_model<'a>(provider: &str, model: &'a str) -> &'a str {
                model
                    .strip_prefix(provider)
                    .and_then(|suffix| suffix.strip_prefix(['-', '/']))
                    .filter(|suffix| !suffix.is_empty())
                    .unwrap_or(model)
            }

            let old_model = short_model(&saved.provider, &saved.model);
            let new_model = short_model(provider, model);
            let available = width.saturating_sub(3);
            let old_width =
                (display_width(&saved.provider) + display_width(old_model) + 1).min(available / 2);
            let new_width =
                (display_width(provider) + display_width(new_model) + 1).min(available - old_width);
            let fit_route = |provider: &str, model: &str, width: usize| {
                let model_width = display_width(model).min(width / 2);
                let provider_width = width.saturating_sub(model_width + 1);
                format!(
                    "{}/{}",
                    truncate(provider, provider_width),
                    truncate(model, model_width)
                )
            };
            format!(
                "{} → {}",
                fit_route(&saved.provider, old_model, available - new_width),
                fit_route(provider, new_model, new_width),
            )
        };
        Some(muted_line(line))
    }

    /// 从 TS 的 `model_picker` 控制事件 payload 解析。stage 未知（含已被
    /// 取代的 三阶段 `'providers'`/`'models'`）时返回 `None`。
    pub fn from_payload(payload: &Value) -> Option<Self> {
        let stage = match payload.get("stage")?.as_str()? {
            "flat" | "image" => ModelStage::Flat,
            "reasoning" => ModelStage::Reasoning,
            _ => return None,
        };
        let models = if payload["stage"] == "flat" {
            payload["models"]
                .as_array()?
                .iter()
                .filter_map(FlatModelEntry::read)
                .collect()
        } else {
            Vec::new()
        };
        let efforts = if stage == ModelStage::Reasoning {
            read_efforts(&payload["efforts"])?
        } else {
            Vec::new()
        };
        let saved: Option<SavedModel> = payload
            .get("saved")
            .and_then(|value| serde_json::from_value(value.clone()).ok());

        // current 三元组先解析——扁平阶段光标基线也要用它（光标落当前
        // exact 路由，不再恒 0）。
        let current_provider = payload
            .get("current")
            .and_then(|c| c.get("provider"))
            .and_then(|v| v.as_str())
            .map(String::from);
        let current_model = payload
            .get("current")
            .and_then(|c| c.get("model"))
            .and_then(|v| v.as_str())
            .map(String::from);
        let current_effort = payload
            .get("current")
            .and_then(|c| c.get("reasoningEffort"))
            .and_then(|v| v.as_str())
            .map(String::from);

        let browse_provider = payload
            .get("provider")
            .and_then(|v| v.as_str())
            .map(String::from);
        let browse_model = payload
            .get("model")
            .and_then(|v| v.as_str())
            .map(String::from);
        let revision = payload
            .get("revision")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u32;

        let scope = match payload.get("scope").and_then(Value::as_str) {
            _ if payload["sessionOnly"].as_bool() == Some(true) => None,
            Some("profile") => Some(ModelPickerScope::Profile),
            _ => Some(ModelPickerScope::Session),
        };
        let mut picker = Self {
            stage,
            scope,
            models,
            efforts,
            saved,
            issue: serde_json::from_value(payload["issue"].clone()).ok(),
            failures: serde_json::from_value(payload["failures"].clone()).unwrap_or_default(),
            stale_effort: None,
            pinned: None,
            image_only: payload["imageOnly"].as_bool() == Some(true),
            feedback: None,
            conflict: None,
            snapshot_id: payload["snapshotId"]
                .as_u64()
                .and_then(|id| id.try_into().ok()),
            pending_pick: None,
            previous_flat: None,
            current_provider,
            current_model,
            current_effort,
            browse_provider,
            browse_model,
            revision,
            cursor: ListCursor::new(),
            filter: QueryEditor::new(),
            filter_focused: false,
            viewport: ListViewport::new(),
            details: None,
            details_viewport: ListViewport::new(),
            details_restore: None,
            details_total: 0,
            click: ClickTracker::new(),
            closed: false,
        };
        match stage {
            ModelStage::Flat => {
                let key = picker
                    .current_provider
                    .clone()
                    .zip(picker.current_model.clone());
                if let Some((provider, id)) = &key {
                    picker.retain_route(provider, id, None);
                }
                if let Some(saved) = picker.saved.clone() {
                    picker.retain_route(&saved.provider, &saved.model, None);
                }
                picker.refilter(key);
                picker.filter_focused = picker.models.is_empty();
            }
            ModelStage::Reasoning => {
                let saved = picker.browse_default();
                let preferred = if picker.browse_is_current()
                    && !(picker.scope == Some(ModelPickerScope::Profile) && saved.is_some())
                {
                    picker.current_effort.clone()
                } else {
                    saved.and_then(|saved| saved.reasoning_effort.clone())
                };
                picker.restore_effort(preferred.as_deref());
            }
        }
        if payload["stage"] == "image" {
            picker.show_conflict(payload);
            picker.conflict.as_ref()?;
        }
        Some(picker)
    }

    pub(crate) fn cancel_click(&mut self) {
        self.click.clear();
    }

    pub fn toggle_scope(&mut self) {
        self.click.clear();
        self.scope = self.scope.map(|scope| match scope {
            ModelPickerScope::Session => ModelPickerScope::Profile,
            ModelPickerScope::Profile => ModelPickerScope::Session,
        });
    }

    pub(crate) fn select_scope(&mut self, scope: ModelPickerScope) {
        if self.scope.is_some() && self.pending_pick.is_none() {
            self.click.clear();
            self.scope = Some(scope);
        }
    }

    pub fn handle_key(&mut self, key: &KeyEvent) -> Option<TuiAction> {
        if key.kind == KeyEventKind::Release
            || (key.kind == KeyEventKind::Repeat
                && matches!(
                    key.code,
                    KeyCode::Enter | KeyCode::Esc | KeyCode::Tab | KeyCode::BackTab
                ))
            || (key.code == KeyCode::Enter && !key.modifiers.is_empty())
        {
            return None;
        }
        if self.conflict.is_some() {
            return self.handle_conflict_key(key);
        }
        if self.pending_pick.is_some() {
            self.closed = key.code == KeyCode::Esc;
            return None;
        }
        self.feedback = None;
        if self.details.is_some() {
            self.cursor.cancel_pending();
            return self.handle_details_key(key);
        }
        if key.code == KeyCode::Char('o') && key.modifiers == KeyModifiers::CONTROL {
            self.open_details();
            return None;
        }
        let action = ListSheetController::handle_key(key, false);
        if has_command_modifier(key) && !matches!(action, ListSheetAction::ControlMove(_)) {
            return None;
        }
        let rows = self.stage_rows();
        match action {
            // 上下到两端停住（不环回）；扁平阶段这样也仍能直接打字。
            ListSheetAction::Move(direction)
            | ListSheetAction::ControlMove(direction)
            | ListSheetAction::Page(direction) => {
                let step = if matches!(action, ListSheetAction::Page(_)) {
                    self.viewport.page_height().unwrap_or(1) as isize
                } else {
                    1
                };
                let delta = direction * step;
                self.filter_focused = false;
                self.click.clear();
                self.cursor.move_by(delta, rows);
                self.viewport.follow();
                return None;
            }
            ListSheetAction::Confirm => return self.execute_selected(),
            ListSheetAction::SwitchTab(_) => {
                self.toggle_scope();
                return None;
            }
            ListSheetAction::Back => {
                if let Some(previous) = self.previous_flat.take() {
                    *self = *previous;
                } else if !self.filter.is_empty() {
                    self.clear_filter();
                } else if self.image_only {
                    self.image_only = false;
                    self.clear_filter();
                } else {
                    self.closed = true;
                }
                return None;
            }
            _ if self.stage == ModelStage::Flat => {
                // 扁平阶段保留「直接打字即筛」例外：可打印字符写进查询，
                // 不触发浏览态 gg/G（`g` 就是搜索文字）。
                self.handle_flat_edit(action);
                return None;
            }
            _ => {
                self.handle_reasoning_browse(key, rows);
                return None;
            }
        }
    }

    /// Enter / 双击的**唯一执行点**：空列表零动作；选中被滚轮滚出屏幕时
    /// 第一次只把窗口滚回选中行（显露），再次 Enter 才执行。
    fn execute_selected(&mut self) -> Option<TuiAction> {
        if !self.can_confirm() {
            return None;
        }
        if !self.viewport.selection_visible(self.cursor.cursor()) {
            self.viewport.reveal();
            return None;
        }
        let mut action = match self.stage {
            ModelStage::Flat => {
                let entry = self.selected_entry()?;
                TuiAction::model_pick_model(&entry.provider, &entry.id, self.revision)
            }
            ModelStage::Reasoning => {
                let (provider, model) = self
                    .browse_provider
                    .clone()
                    .zip(self.browse_model.clone())
                    .or_else(|| {
                        self.current_provider
                            .clone()
                            .zip(self.current_model.clone())
                    })?;
                TuiAction::model_apply(
                    provider,
                    model,
                    self.selected_effort().map(str::to_owned),
                    self.revision,
                )
            }
        };
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT_PICK: AtomicU64 = AtomicU64::new(1);
        let request_id = NEXT_PICK.fetch_add(1, Ordering::Relaxed).to_string();
        self.pending_pick = Some(request_id.clone());
        action.scope = self.scope.map(|scope| scope.id().into());
        action.snapshot_id = self.snapshot_id;
        action.request_id = Some(request_id);
        Some(action)
    }

    /// 打开详情：从正文起点开始，并记住原列表窗口供关闭时恢复。
    pub(crate) fn open_details(&mut self) {
        if !self.can_open_details() {
            return;
        }
        self.details = self.row_identity(self.cursor.cursor());
        if self.details.is_some() {
            self.details_restore = Some(self.viewport);
            self.details_viewport = ListViewport::new();
            self.details_viewport.unfollow();
            self.details_total = self.details_entry_count();
            self.click.clear();
        }
    }

    /// 关闭详情：恢复原列表选中（光标从未移动）与窗口/滚动位置。
    fn close_details(&mut self) {
        self.details = None;
        self.details_viewport = ListViewport::new();
        self.details_total = 0;
        if let Some(viewport) = self.details_restore.take() {
            self.viewport = viewport;
        }
    }

    /// 详情内容行数（翻页/滚轮上界与「是否还有内容」判断）：优先用上一帧
    /// 折行后的物理行数，尚未渲染时退回逻辑条目数。
    fn details_entry_count(&self) -> usize {
        self.details_total.max(self.detail_entries().len())
    }

    /// 渲染层写回详情折行后的物理行数（翻页/滚动上界的事实源）。
    pub fn set_details_total(&mut self, lines: usize) {
        self.details_total = lines;
    }

    /// 翻页步长 = 上一帧详情窗口高度（尚未渲染 → 10 行）。
    fn details_page(&self) -> usize {
        self.details_viewport.page_height().unwrap_or(10).max(1)
    }

    /// 详情视图按键：`↑`/`↓`（`j`/`k`）滚动一行、`PgUp`/`PgDn` 翻页、
    /// `Home`/`End` 到首/尾、滚轮滚动；`Esc`/`Ctrl+O` 返回列表并恢复打开
    /// 前的选中与窗口。Enter 与其他键吞掉。
    fn handle_details_key(&mut self, key: &KeyEvent) -> Option<TuiAction> {
        if key.code == KeyCode::Char('o') && key.modifiers == KeyModifiers::CONTROL {
            self.close_details();
            return None;
        }
        let action = DocDialogController::handle_key(key, true);
        if has_command_modifier(key) && !matches!(action, DocDialogAction::HalfPage(_)) {
            return None;
        }
        if action == DocDialogAction::Back {
            self.close_details();
        } else {
            let page = self.details_page();
            let total = self.details_entry_count();
            action.scroll_viewport(&mut self.details_viewport, page, total);
        }
        None
    }

    /// 扁平阶段查询编辑：字符/退格/Delete 变化后按**真实行身份**重筛
    /// （原选中模型仍可见则保留，否则首项）；左右/Home/End 只移动查询光标，
    /// 因此中间字符可改、退格只删光标前字符。
    fn handle_flat_edit(&mut self, action: ListSheetAction) {
        match action {
            ListSheetAction::Text(_)
            | ListSheetAction::Backspace
            | ListSheetAction::Delete
            | ListSheetAction::Step(_)
            | ListSheetAction::Home
            | ListSheetAction::End => {}
            _ => return,
        }
        self.filter_focused = true;
        self.click.clear();
        match action {
            ListSheetAction::Text(c) => {
                let previous = self.selected_key();
                if self.filter.insert_char(c) {
                    self.pinned = None;
                    self.refilter(previous);
                }
            }
            ListSheetAction::Backspace => {
                let previous = self.selected_key();
                if self.filter.backspace() {
                    self.pinned = None;
                    self.refilter(previous);
                }
            }
            ListSheetAction::Delete => {
                let previous = self.selected_key();
                if self.filter.delete() {
                    self.pinned = None;
                    self.refilter(previous);
                }
            }
            ListSheetAction::Step(-1) => self.filter.move_left(),
            ListSheetAction::Step(1) => self.filter.move_right(),
            ListSheetAction::Home => self.filter.home(),
            ListSheetAction::End => self.filter.end(),
            _ => {}
        }
    }

    /// effort 子阶段是纯浏览列表（无文本输入）：`gg` 跳首、`G` 跳尾；其他
    /// 键取消待确认 `g`，不把浏览手势带进后续按键。
    fn handle_reasoning_browse(&mut self, key: &KeyEvent, rows: usize) {
        if matches!(key.modifiers, KeyModifiers::NONE | KeyModifiers::SHIFT)
            && key.code == KeyCode::Char('G')
        {
            self.cursor.jump_to(ListEdge::Last, rows);
            // 跳首/尾立即把窗口交回跟随：滚轮拆开的窗口不会逼用户多按一次
            // Enter 去「显露」。
            self.viewport.follow();
            return;
        }
        if key.modifiers == KeyModifiers::NONE && key.code == KeyCode::Char('g') {
            if self.cursor.press_g(rows) {
                self.viewport.follow();
            }
            return;
        }
        self.cursor.cancel_pending();
    }

    /// 当前选中的扁平条目身份（provider + model id；扁平列表内唯一）。
    fn selected_key(&self) -> Option<(String, String)> {
        let index = *self.visible_models().get(self.cursor.cursor())?;
        let entry = self.models.get(index)?;
        Some((entry.provider.clone(), entry.id.clone()))
    }

    pub(crate) fn clear_filter(&mut self) {
        self.click.clear();
        let previous = self.selected_key();
        self.filter.clear();
        self.pinned = None;
        self.filter_focused = self.models.is_empty();
        self.refilter(previous);
    }

    /// 过滤变化后按真实模型身份恢复选中。零结果时 Enter 无动作。
    fn refilter(&mut self, previous: Option<(String, String)>) {
        let (index, len) = {
            let visible = self.visible_models();
            let keys: Vec<(&str, &str)> = visible
                .iter()
                .filter_map(|&index| self.models.get(index))
                .map(|entry| (entry.provider.as_str(), entry.id.as_str()))
                .collect();
            let previous_key = previous
                .as_ref()
                .map(|(provider, id)| (provider.as_str(), id.as_str()));
            (keep_identity(&keys, previous_key.as_ref()), keys.len())
        };
        self.cursor.place(index, len);
        // 过滤变化后选中的是本地的真实对象，窗口重新跟随它。
        self.viewport.follow();
    }

    /// 括号粘贴（`tui/paste.rs` 路由臂调用）：扁平阶段插到查询光标处并即时
    /// 重筛（共用 [`QueryEditor::insert_paste`] 的安全粘贴，控制字符/换行
    /// 丢弃）；effort 子阶段无文本输入，零消费，绝不上溢 composer。
    pub fn handle_paste(&mut self, text: &str) -> bool {
        if self.pending_pick.is_some() {
            return false;
        }
        // 详情是只读层：粘贴绝不改一个看不见的查询（也不上溢 composer）。
        if self.conflict.is_some() || self.details.is_some() || self.stage != ModelStage::Flat {
            return false;
        }
        let previous = self.selected_key();
        if !self.filter.insert_paste(text) {
            return false;
        }
        self.filter_focused = true;
        self.click.clear();
        self.pinned = None;
        self.refilter(previous);
        true
    }

    pub(crate) fn row_identity(&self, index: usize) -> Option<ModelDetailsTarget> {
        match self.stage {
            ModelStage::Flat => {
                let entry = self.models.get(*self.visible_models().get(index)?)?;
                Some(ModelDetailsTarget::Model {
                    provider: entry.provider.clone(),
                    id: entry.id.clone(),
                })
            }
            ModelStage::Reasoning => (index < self.stage_rows()).then(|| {
                ModelDetailsTarget::Effort(if index == self.efforts.len() + 1 {
                    self.stale_effort.clone()
                } else {
                    self.efforts.get(index).and_then(|e| e.id.clone())
                })
            }),
        }
    }

    pub(crate) fn click_identity(&mut self, target: ModelDetailsTarget) -> Option<TuiAction> {
        let index = match target {
            ModelDetailsTarget::Model { provider, id } if self.stage == ModelStage::Flat => {
                self.visible_models().iter().position(|&index| {
                    self.models[index].provider == provider && self.models[index].id == id
                })
            }
            ModelDetailsTarget::Effort(id) if self.stage == ModelStage::Reasoning => {
                self.effort_index(id.as_deref())
            }
            _ => None,
        }?;
        self.handle_click(Some(ModelHitRow::Row(index)))
    }

    /// 同一行的第二次单击才执行，筛选行只定位光标。
    pub fn handle_click(&mut self, row: Option<ModelHitRow>) -> Option<TuiAction> {
        if self.conflict.is_some() || self.pending_pick.is_some() {
            return None;
        }
        if self.details.is_some() {
            return None;
        }
        self.feedback = None;
        let row = row?;
        match row {
            ModelHitRow::None => None,
            ModelHitRow::Filter => {
                self.click.clear();
                if self.stage == ModelStage::Flat {
                    self.filter_focused = true;
                    self.filter.end();
                }
                None
            }
            ModelHitRow::Row(index) => {
                let len = self.stage_rows();
                if index >= len {
                    return None;
                }
                self.filter_focused = false;
                let id = self.row_identity(index)?;
                let double = self.click.click(id);
                self.cursor.place(index, len);
                self.viewport.follow();
                if double {
                    self.execute_selected()
                } else {
                    None
                }
            }
        }
    }

    /// 滚轮：**只滚视口、不改选中**（夹取，不环回）。选中因此可以停在屏幕
    /// 外，第一次 Enter 只把它显露回来。
    pub fn handle_wheel(&mut self, delta: isize) {
        if let Some(conflict) = &mut self.conflict {
            conflict.scroll(delta);
            return;
        }
        if self.pending_pick.is_some() {
            return;
        }
        if self.details.is_some() {
            let total = self.details_entry_count();
            self.details_viewport.wheel(delta, total);
            return;
        }
        self.viewport.wheel(delta, self.stage_rows());
    }

    /// 渲染为浮层面板内容行（测试可直接断言；`tui` 侧浮层渲染负责不透明底、
    /// 居中与边框标题，同 `config_picker::render_lines` 约定）。
    pub fn render_lines(&self) -> Vec<Line<'static>> {
        let sections = self.render_sections(None);
        sections
            .header
            .into_iter()
            .map(|(_, line)| line)
            .chain(sections.list.into_iter().map(|(_, line)| line))
            .chain(sections.tail)
            .collect()
    }

    /// 三段 + 每行命中 id：页头 = section 头（扁平阶段再加常驻筛选行）、
    /// 列表 = 候选行、底栏 = 路由链与键位提示。详情视图复用同一结构。
    pub fn render_sections(&self, width: Option<usize>) -> ModelSections {
        self.sections_with_focus(width, !self.filter_focused)
    }

    pub(crate) fn sections_with_focus(&self, width: Option<usize>, focused: bool) -> ModelSections {
        if self.details.is_some() {
            return self.render_details_sections(width.unwrap_or(0));
        }
        let rows = self.stage_rows();
        let mut header: Vec<(ModelHitRow, Line<'static>)> = Vec::new();
        let mut list: Vec<(ModelHitRow, Line<'static>)> = Vec::new();
        let mut tail: Vec<Line<'static>> = Vec::new();
        header.push((
            ModelHitRow::None,
            section_heading(match self.stage {
                ModelStage::Flat => tr(k::MODEL_STAGE_MODELS),
                ModelStage::Reasoning => tr(k::MODEL_STAGE_REASONING),
            }),
        ));
        // 扁平阶段常驻筛选行（输入即筛的可感知位；光标即输入位——面板打开
        // 期间键盘归 picker，无独立输入框）。
        if self.stage == ModelStage::Flat {
            header.push((
                ModelHitRow::Filter,
                Line::from(Span::styled(
                    tw!(k::MODEL_FILTER, "q" => self.filter.display()),
                    crate::theme::info(),
                )),
            ));
        }
        let state = |index, current, saved| RowState {
            current,
            saved,
            focused: focused && index == self.cursor.cursor(),
            pending: !focused && index == self.cursor.cursor(),
        };
        match self.stage {
            ModelStage::Flat => {
                let catalog = Catalog::new(width, &self.models);
                for (index, &model_index) in self.visible_models().iter().enumerate() {
                    let model = &self.models[model_index];
                    let current = self.current_provider.as_deref() == Some(model.provider.as_str())
                        && self.current_model.as_deref() == Some(model.id.as_str());
                    let default = self.default_route(&model.provider, &model.id);
                    let effort = if current {
                        self.current_effort.as_deref()
                    } else {
                        default.and_then(|d| d.reasoning_effort.as_deref())
                    };
                    catalog.append(
                        &mut list,
                        index,
                        model,
                        effort,
                        state(index, current, default.is_some()),
                    );
                }
                if rows == 0 {
                    let label = if self.models.is_empty() {
                        k::MODEL_EMPTY
                    } else {
                        k::MODEL_NO_MATCH
                    };
                    list.push((ModelHitRow::None, muted_line(tr(label))));
                }
            }
            ModelStage::Reasoning => {
                let saved = self
                    .browse_provider
                    .as_deref()
                    .zip(self.browse_model.as_deref())
                    .and_then(|(provider, model)| self.default_route(provider, model));
                let current_route = self.browse_is_current()
                    && self.browse_provider.is_some()
                    && self.browse_model.is_some();
                let effort_row =
                    |index: usize, id: Option<&str>, label: &str, description: Option<&str>| {
                        let active = current_route && self.current_effort.as_deref() == id;
                        let default = saved.is_some_and(|s| s.reasoning_effort.as_deref() == id);
                        let line = state(index, active, default).effort(
                            label,
                            description,
                            width.unwrap_or(76),
                        );
                        (ModelHitRow::Row(index), line)
                    };
                for (index, effort) in self.efforts.iter().enumerate() {
                    list.push(effort_row(
                        index,
                        effort.id.as_deref(),
                        &effort.name,
                        effort.description.as_deref(),
                    ));
                }
                if self.has_default_action() {
                    list.push(effort_row(
                        self.efforts.len(),
                        None,
                        tr(k::MODEL_OMIT),
                        Some(tr(k::MODEL_EFFORT_AUTO_DESCRIPTION)),
                    ));
                } else {
                    list.push((
                        ModelHitRow::None,
                        Line::from(Span::styled(
                            tr(k::MODEL_NO_REASONING),
                            crate::theme::muted(),
                        )),
                    ));
                }
                if let Some(stale) = &self.stale_effort {
                    list.push(effort_row(
                        self.efforts.len() + 1,
                        Some(stale),
                        &format!("! {stale}"),
                        None,
                    ));
                }
                let provider = self
                    .browse_provider
                    .as_deref()
                    .or(self.current_provider.as_deref())
                    .unwrap_or("?");
                let model = self
                    .browse_model
                    .as_deref()
                    .or(self.current_model.as_deref())
                    .unwrap_or("?");
                let effort = self.selected_effort();
                if self.scope != Some(ModelPickerScope::Profile) && rows > 0 {
                    tail.push(Self::target_line(
                        tr(k::MODEL_SELECTED_ROUTE),
                        provider,
                        model,
                        effort,
                        width,
                    ));
                }
            }
        }
        tail.extend(self.profile_route_hint(width));
        let cursor_line = list
            .iter()
            .position(|(hit, _)| *hit == ModelHitRow::Row(self.cursor.cursor()))
            .unwrap_or(0);
        let footer = if self.can_confirm() {
            tr(k::SHEET_KEYS_SELECT)
        } else {
            tr(k::SHEET_CLOSE_HINT)
        };
        tail.push(muted_line(footer));
        ModelSections {
            header,
            list,
            tail,
            cursor_line,
        }
    }

    /// 详情视图三段（完整显示名 / provider / id / 描述 / 是否当前）。
    fn render_details_sections(&self, width: usize) -> ModelSections {
        let header = vec![(
            ModelHitRow::None,
            Line::from(Span::styled(
                tr(k::MODEL_DETAILS_TITLE).to_string(),
                crate::theme::panel_heading(),
            )),
        )];
        let mut list: Vec<(ModelHitRow, Line<'static>)> = Vec::new();
        let entries = self.detail_entries();
        let indent = entries
            .iter()
            .map(|(label, _)| crate::selection::display_width(label))
            .max()
            .unwrap_or(0)
            + 2;
        for (label, value) in entries {
            list.extend(
                model_field_rows(label, indent, &value, width)
                    .into_iter()
                    .map(|line| (ModelHitRow::None, line)),
            );
        }
        if let Some(issue) = self.warning() {
            let warning = Line::styled(issue.to_owned(), crate::theme::page_warning());
            list.extend(
                crate::tui::wrap_line(&warning, width)
                    .into_iter()
                    .map(|line| (ModelHitRow::None, line)),
            );
        }
        ModelSections {
            header,
            list,
            tail: vec![muted_line(self.details_footer())],
            cursor_line: 0,
        }
    }

    /// 详情底栏：内容超出当前窗口时给真实的位置区间与滚动键；全部放下时
    /// 只提示返回（不宣称可滚）。
    pub(crate) fn details_footer(&self) -> String {
        let total = self.details_entry_count();
        match self.details_viewport.rows() {
            Some((start, end)) if total > end.saturating_sub(start) => tw!(
                k::MODEL_DETAILS_FOOTER_SCROLL,
                "start" => (start + 1).to_string(),
                "end" => end.min(total).to_string(),
                "total" => total.to_string()
            ),
            _ => tr(k::MODEL_DETAILS_FOOTER).to_string(),
        }
    }

    /// 详情条目（渲染与测试共用的同一份事实源）。
    fn detail_entries(&self) -> Vec<(&'static str, String)> {
        let status = |current, saved| {
            let text = match (current, saved) {
                (true, true) => format!("{} · {}", tr(k::COMMON_CURRENT), tr(k::MODEL_SAVED)),
                (true, false) => tr(k::COMMON_CURRENT).to_owned(),
                (false, true) => tr(k::MODEL_SAVED).to_owned(),
                _ => tr(k::MODEL_DETAIL_NOT_CURRENT).to_owned(),
            };
            (tr(k::MODEL_DETAIL_STATUS), text)
        };
        match &self.details {
            Some(ModelDetailsTarget::Model { provider, id }) => {
                let entry = self
                    .models
                    .iter()
                    .find(|m| m.provider == *provider && m.id == *id);
                let mut entries = Vec::new();
                if let Some(entry) = entry {
                    entries.push((tr(k::MODEL_DETAIL_NAME), entry.name.clone()));
                }
                entries.push((tr(k::MODEL_DETAIL_PROVIDER), provider.clone()));
                entries.push((tr(k::MODEL_DETAIL_ID), id.clone()));
                if let Some(row) = entry {
                    entries.push((tr(k::MODEL_CAPABILITY), row.capability.label().into()));
                    if let Some(efforts) = &row.efforts
                        && row.issue.is_none()
                    {
                        let value = if efforts.is_empty() {
                            tr(k::MODEL_NO_REASONING).to_owned()
                        } else {
                            efforts
                                .iter()
                                .filter_map(|e| e.id.as_deref())
                                .chain([tr(k::MODEL_OMIT)])
                                .collect::<Vec<_>>()
                                .join(" · ")
                        };
                        entries.push((tr(k::MODEL_EFFORT_LABEL), value));
                    }
                }
                if let Some(description) = entry
                    .and_then(|entry| entry.description.as_deref())
                    .filter(|text| !text.is_empty())
                {
                    entries.push((tr(k::MODEL_DETAIL_DESCRIPTION), description.to_string()));
                }
                let current = self.current_provider.as_deref() == Some(provider.as_str())
                    && self.current_model.as_deref() == Some(id.as_str());
                entries.push(status(current, self.default_route(provider, id).is_some()));
                entries
            }
            Some(ModelDetailsTarget::Effort(id)) => {
                let effort = self.efforts.iter().find(|effort| effort.id == *id);
                let mut entries = Vec::new();
                if let Some(effort) = effort {
                    entries.push((tr(k::MODEL_DETAIL_NAME), effort.name.clone()));
                }
                if let Some(id) = id {
                    entries.push((tr(k::MODEL_DETAIL_ID), id.clone()));
                } else {
                    entries.push((tr(k::MODEL_DETAIL_NAME), tr(k::MODEL_OMIT).into()));
                    entries.push((
                        tr(k::MODEL_DETAIL_DESCRIPTION),
                        tr(k::MODEL_EFFORT_AUTO_DESCRIPTION).into(),
                    ));
                }
                if let Some(description) = effort
                    .and_then(|effort| effort.description.as_deref())
                    .filter(|text| !text.is_empty())
                {
                    entries.push((tr(k::MODEL_DETAIL_DESCRIPTION), description.to_string()));
                }
                let current = self.browse_is_current() && self.current_effort == *id;
                let saved = self
                    .browse_default()
                    .is_some_and(|saved| saved.reasoning_effort == *id);
                entries.push(status(current, saved));
                entries
            }
            None => Vec::new(),
        }
    }
}

/// 三段内容 + 每行命中 id（渲染层写鼠标几何的事实源）。
#[derive(Debug, Clone, PartialEq)]
pub struct ModelSections {
    pub header: Vec<(ModelHitRow, Line<'static>)>,
    pub list: Vec<(ModelHitRow, Line<'static>)>,
    pub tail: Vec<Line<'static>>,
    pub cursor_line: usize,
}

/// 命令修饰键（Ctrl/Super/Alt；SHIFT 不算——它是大写字符的载体）。
/// `settings_picker::has_command_modifier` 同语义（各模块私有小函数）。
fn has_command_modifier(key: &KeyEvent) -> bool {
    key.modifiers
        .intersects(KeyModifiers::CONTROL | KeyModifiers::SUPER | KeyModifiers::ALT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn flat_payload() -> Value {
        json!({
            "stage": "flat",
            "revision": 7,
            "models": [
                { "provider": "deepseek-official", "id": "deepseek-chat", "name": "Chat" },
                { "provider": "deepseek-official", "id": "deepseek-reasoner", "name": "Reasoner" },
                { "provider": "demo", "id": "demo-agent-3.0-flash", "name": "Demo Flash" },
            ],
            "current": { "provider": "deepseek-official", "model": "deepseek-chat", "reasoningEffort": "low" },
        })
    }

    fn reasoning_payload() -> Value {
        json!({
            "stage": "reasoning",
            "revision": 7,
            "provider": "deepseek-official",
            "model": "deepseek-reasoner",
            "efforts": [
                { "id": "low", "name": "Low" },
                { "id": "high", "name": "High" },
            ],
            "current": { "provider": "deepseek-official", "model": "deepseek-reasoner", "reasoningEffort": "low" },
        })
    }

    fn marked_current(row: &Line<'_>, name: &str) -> bool {
        row.spans.iter().any(|s| s.content.trim_end() == name) && row.to_string().contains('●')
    }

    #[test]
    fn flat_parses_catalog_and_renders_provider_metadata() {
        let p = ModelPicker::from_payload(&flat_payload()).unwrap();
        assert_eq!(p.stage, ModelStage::Flat);
        assert_eq!(p.models.len(), 3);
        assert_eq!(p.revision, 7);
        let lines: Vec<String> = p.render_lines().iter().map(|l| l.to_string()).collect();
        assert!(
            lines.iter().any(|l| l.contains("选择模型：")),
            "header: {lines:?}"
        );
        assert!(
            lines
                .iter()
                .any(|l| l.contains("Chat") && l.contains("deepseek-official")),
            "provider 元数据随行: {lines:?}"
        );
        assert!(
            lines
                .iter()
                .any(|l| l.contains("Demo Flash") && l.contains("demo")),
            "跨 provider 条目各带自己的 provider: {lines:?}"
        );
        assert!(lines.last().is_some_and(|l| l.contains("Esc 关闭")));
    }

    #[test]
    fn flat_keeps_current_default_and_cursor_independent_in_both_scopes() {
        let mut payload = flat_payload();
        payload["saved"] = json!({"provider": "demo", "model": payload["models"][2]["id"]});
        let mut picker = ModelPicker::from_payload(&payload).unwrap();
        picker.handle_key(&key(KeyCode::Down));
        for _ in 0..2 {
            let rows = picker.render_sections(Some(60)).list;
            assert!(marked_current(&rows[0].1, "Chat"));
            assert!(rows[1].1.to_string().starts_with("▎ "));
            assert!(rows[0].1.to_string().contains('●'));
            assert!(rows[2].1.to_string().contains(tr(k::MODEL_DEFAULT)));
            assert!(!rows[2].1.to_string().contains('●'));
            assert!(!marked_current(&rows[2].1, "Demo Flash"));
            picker.toggle_scope();
        }
    }

    #[test]
    fn flat_cursor_lands_on_current_and_marks_it() {
        let p = ModelPicker::from_payload(&flat_payload()).unwrap();
        assert_eq!(
            p.cursor.cursor(),
            0,
            "光标落当前 exact 路由（provider+model）"
        );
        let rows = p.render_sections(None).list;
        assert!(marked_current(&rows[0].1, "Chat"));
        assert!(rows[0].1.to_string().starts_with("▎ Chat"));
        assert_eq!(
            rows.iter()
                .filter(|(_, row)| row.to_string().contains('●'))
                .count(),
            1
        );
        assert!(rows[0].1.to_string().contains('●'));
        // A missing current model remains visible and must be reselected.
        let payload = json!({
            "stage": "flat",
            "models": [{ "provider": "p", "id": "m1", "name": "M1" }],
            "current": { "provider": "ghost", "model": "m-x" },
        });
        let mut p = ModelPicker::from_payload(&payload).unwrap();
        assert_eq!(p.cursor.cursor(), 1);
        assert_eq!(p.warning(), Some(tr(k::MODEL_REMOVED)));
        assert!(p.handle_key(&key(KeyCode::Enter)).is_none());
    }

    #[test]
    fn legacy_three_stage_payloads_never_open() {
        // 取代 三阶段合同：providers/models 载荷不开 picker。
        let providers = json!({
            "stage": "providers",
            "revision": 3,
            "providers": [{ "id": "p", "name": "P" }],
            "current": { "provider": "p", "model": "m" },
        });
        assert!(ModelPicker::from_payload(&providers).is_none());
        let models = json!({
            "stage": "models",
            "revision": 3,
            "provider": "p",
            "models": [{ "id": "m", "name": "M" }],
            "current": { "provider": "p", "model": "m" },
        });
        assert!(ModelPicker::from_payload(&models).is_none());
        assert!(ModelPicker::from_payload(&json!({ "stage": "weird" })).is_none());
    }

    #[test]
    fn flat_fuzzy_filter_ranks_and_enter_emits_pick_model() {
        let mut p = ModelPicker::from_payload(&flat_payload()).unwrap();
        // "ags" 子序列命中 Demo Flash（id/name/provider 全 haystack）。
        p.handle_key(&key(KeyCode::Char('A')));
        p.handle_key(&key(KeyCode::Char('g')));
        p.handle_key(&key(KeyCode::Char('s')));
        assert_eq!(p.filter.text(), "Ags");
        let visible = p.visible_models();
        assert_eq!(visible.len(), 1);
        assert_eq!(p.cursor.cursor(), 0, "过滤变化后光标回首个可见行");
        let action = p
            .handle_key(&key(KeyCode::Enter))
            .expect("筛选行 Enter emit");
        assert_eq!(action.r#type, "model-pick-model");
        assert_eq!(action.provider.as_deref(), Some("demo"));
        assert_eq!(action.model.as_deref(), Some("demo-agent-3.0-flash"));
        assert_eq!(
            action.revision,
            Some(7),
            "Enter 携带面板 revision（host 按代际拒绝旧面板）"
        );
        assert_eq!(p.pending_pick, action.request_id);
        assert!(!p.closed);
        // Backspace 退格恢复全量（Enter 前的状态可回退）。
        let mut p = ModelPicker::from_payload(&flat_payload()).unwrap();
        p.handle_key(&key(KeyCode::Char('A')));
        p.handle_key(&key(KeyCode::Backspace));
        assert!(p.filter.is_empty());
        assert_eq!(p.visible_models().len(), 3);
    }

    #[test]
    fn flat_filter_no_match_row_and_enter_disabled() {
        let mut payload = flat_payload();
        payload["failures"] = json!([{ "provider": "zzz", "issue": "unauthorized" }]);
        let mut p = ModelPicker::from_payload(&payload).unwrap();
        p.handle_key(&key(KeyCode::Char('z')));
        p.handle_key(&key(KeyCode::Char('z')));
        assert!(p.visible_models().is_empty());
        assert!(
            p.render_lines()
                .iter()
                .any(|l| l.to_string().contains(tr(k::MODEL_NO_MATCH))),
            "空结果应有可见提示行"
        );
        assert!(
            p.handle_key(&key(KeyCode::Enter)).is_none(),
            "空结果 Enter 不 emit"
        );
        assert_eq!(
            p.warning(),
            None,
            "unrelated providers cannot explain a miss"
        );
        p.handle_key(&key(KeyCode::Char('z')));
        assert_eq!(p.warning(), Some(tr(k::MODEL_UNAUTHORIZED)));
    }

    #[test]
    fn reasoning_enter_waits_for_acknowledgement_after_applying_effort() {
        let mut p = ModelPicker::from_payload(&reasoning_payload()).unwrap();
        assert_eq!(p.stage, ModelStage::Reasoning);
        p.cursor.place(1, p.stage_rows());
        let action = p.handle_key(&key(KeyCode::Enter)).expect("apply");
        assert_eq!(action.r#type, "model-apply");
        assert_eq!(action.provider.as_deref(), Some("deepseek-official"));
        assert_eq!(action.model.as_deref(), Some("deepseek-reasoner"));
        assert_eq!(action.reasoning_effort.as_deref(), Some("high"));
        assert_eq!(action.revision, Some(7));
        assert!(!p.closed);
        assert_eq!(p.pending_pick, action.request_id);
    }

    #[test]
    fn profile_scope_keeps_pending_effort_and_marks_only_the_saved_route() {
        let mut payload = reasoning_payload();
        payload["saved"] = json!({
            "provider": "another-provider",
            "model": "deepseek-reasoner",
            "reasoningEffort": "high",
        });
        let mut picker = ModelPicker::from_payload(&payload).unwrap();
        picker.handle_key(&key(KeyCode::Down));
        let cursor = picker.cursor.cursor();
        assert!(picker.handle_key(&key(KeyCode::Tab)).is_none());
        assert_eq!(picker.cursor.cursor(), cursor);
        let sections = picker.render_sections(Some(32));
        assert!(!sections.list.iter().any(|(_, row)| {
            let text = row.to_string();
            text.contains("High") && text.contains(tr(k::MODEL_DEFAULT))
        }));
        assert_eq!(
            sections.tail.len(),
            2,
            "one route hint plus the keyboard footer"
        );
        let hint = sections.tail[0].to_string();
        assert!(hint.contains("anoth") && hint.contains(" → ") && hint.contains("deep"));
        assert!(sections.tail[0].width() <= 32);
        let action = picker.handle_key(&key(KeyCode::Enter)).unwrap();
        assert_eq!(action.scope.as_deref(), Some("profile"));
        assert_eq!(action.reasoning_effort.as_deref(), Some("high"));

        payload["saved"]["provider"] = json!("deepseek-official");
        payload["scope"] = json!("profile");
        let picker = ModelPicker::from_payload(&payload).unwrap();
        let sections = picker.render_sections(None);
        assert_eq!(
            sections.tail.len(),
            1,
            "only the keyboard footer on the same route"
        );
        assert!(sections.list.iter().any(|(_, row)| {
            let row = row.to_string();
            row.contains("High") && row.contains(tr(k::MODEL_DEFAULT)) && !row.contains('●')
        }));
    }

    #[test]
    fn reasoning_uses_browse_route_not_current() {
        // 链入时 exact 路由来自扁平列表选中行（顶层 provider/model），
        // 不是当前真实选择。
        let payload = json!({
            "stage": "reasoning",
            "revision": 1,
            "provider": "provider-A",
            "model": "m1",
            "efforts": [{ "id": "low", "name": "Low" }],
            "current": { "provider": "provider-B", "model": "m-other" },
        });
        let mut p = ModelPicker::from_payload(&payload).unwrap();
        let action = p.handle_key(&key(KeyCode::Enter)).expect("apply");
        assert_eq!(action.r#type, "model-apply");
        assert_eq!(action.provider.as_deref(), Some("provider-A"));
        assert_eq!(action.model.as_deref(), Some("m1"));
        // footer 链也展示浏览路由。
        let lines: Vec<String> = p.render_lines().iter().map(|l| l.to_string()).collect();
        assert!(
            lines.iter().any(|l| l.contains("provider-A/m1")),
            "{lines:?}"
        );
    }

    #[test]
    fn the_catalog_contains_only_adapter_efforts_and_keeps_opaque_ids() {
        let mut payload = reasoning_payload();
        payload["efforts"] = json!([
            {"id":"light+1", "name":"Light"}, {"id":""}, {"id":"high"}
        ]);
        let mut p = ModelPicker::from_payload(&payload).unwrap();
        let ids = p
            .efforts
            .iter()
            .map(|e| e.id.as_deref())
            .collect::<Vec<_>>();
        assert_eq!(ids, [Some("light+1"), Some("high")]);
        p.cursor.place(0, p.stage_rows());
        let action = p.handle_key(&key(KeyCode::Enter)).unwrap();
        assert_eq!(action.reasoning_effort.as_deref(), Some("light+1"));
    }

    #[test]
    fn long_routes_keep_distinguishing_suffixes_after_filtering() {
        let _locale = crate::i18n::LocaleOverride::new(Some(crate::i18n::Locale::Zh));
        let mut payload = flat_payload();
        let family = "视觉语言模型🧩".repeat(12);
        payload["current"] =
            json!({"provider":"east", "model":format!("{family}-A"), "reasoningEffort":"low"});
        payload["saved"] =
            json!({"provider":"west", "model":format!("{family}-B"), "reasoningEffort":"high"});
        let mut p = ModelPicker::from_payload(&payload).unwrap();
        p.handle_paste("no matches");
        for width in [76, 60, 40] {
            let summary = p.selection_summary(width);
            assert_eq!(summary.len(), 2);
            assert!(summary.iter().all(|l| l.width() <= width));
            let text = summary.iter().map(ToString::to_string).collect::<String>();
            assert!(
                text.contains("east/")
                    && text.contains("-A · low")
                    && text.contains("west/")
                    && text.contains("-B · high"),
                "{text}"
            );
        }
        assert!(!p.can_confirm());
    }

    #[test]
    fn provider_default_has_one_label_in_the_catalog_and_selected_route() {
        use crate::i18n::{Locale, LocaleOverride};
        for locale in [Locale::Zh, Locale::En] {
            let _locale = LocaleOverride::new(Some(locale));
            let picker = ModelPicker::from_payload(&json!({
                "stage": "reasoning", "provider": "demo", "model": "vision-3",
                "efforts": [{"id":"low"}]
            }))
            .unwrap();
            for width in [40, 60] {
                let sections = picker.render_sections(Some(width));
                let default = tr(k::MODEL_OMIT);
                let (_, last) = sections.list.last().unwrap();
                assert!(last.to_string().contains(default));
                let selected = &sections.tail[0];
                assert!(selected.width() <= width);
                let selected = selected.to_string();
                for token in ["vision-3", default] {
                    assert!(selected.contains(token), "{selected}");
                }
            }
        }
    }

    #[test]
    fn empty_efforts_offer_no_implicit_apply() {
        let payload = json!({
            "stage": "reasoning",
            "revision": 2,
            "provider": "p",
            "model": "m",
            "efforts": [],
            "current": { "provider": "p", "model": "m" },
        });
        let mut p = ModelPicker::from_payload(&payload).unwrap();
        assert!(p.handle_key(&key(KeyCode::Enter)).is_none());
        assert!(!p.closed);
        assert!(
            p.render_lines()
                .iter()
                .any(|l| l.to_string().contains(tr(k::MODEL_NO_REASONING))),
            "空 efforts 有可见提示行"
        );
    }

    #[test]
    fn esc_closes_without_emit() {
        let mut p = ModelPicker::from_payload(&flat_payload()).unwrap();
        assert!(p.handle_key(&key(KeyCode::Esc)).is_none());
        assert!(p.closed);
    }

    #[test]
    fn reasoning_cursor_lands_on_current_effort() {
        let p = ModelPicker::from_payload(&reasoning_payload()).unwrap();
        assert_eq!(p.cursor.cursor(), 0, "光标落当前 effort");
        let rows = p.render_sections(None).list;
        assert!(marked_current(&rows[0].1, "Low"));
        // A removed effort stays visible until the user deliberately picks a replacement.
        let payload = json!({
            "stage": "reasoning",
            "provider": "p",
            "model": "m",
            "efforts": [
                { "id": "low", "name": "Low" },
                { "id": "high", "name": "High" },
            ],
            "current": { "provider": "p", "model": "m", "reasoningEffort": "ghost" },
        });
        let mut p = ModelPicker::from_payload(&payload).unwrap();
        assert_eq!(p.selected_effort(), Some("ghost"));
        assert_eq!(p.warning(), Some(tr(k::MODEL_INVALID_EFFORT)));
        assert!(p.handle_key(&key(KeyCode::Enter)).is_none());
        p.handle_key(&key(KeyCode::Up));
        assert!(p.default_selected());
        assert_eq!(
            p.handle_key(&key(KeyCode::Enter)).unwrap().reasoning_effort,
            None
        );
    }

    #[test]
    fn reasoning_auto_is_current_and_applies_without_an_effort_id() {
        let mut payload = reasoning_payload();
        payload["current"]
            .as_object_mut()
            .unwrap()
            .remove("reasoningEffort");
        let mut picker = ModelPicker::from_payload(&payload).unwrap();
        let rows = picker.render_sections(None).list;
        assert!(
            rows.iter()
                .any(|(_, row)| marked_current(row, tr(k::MODEL_OMIT)))
        );
        let action = picker
            .execute_selected()
            .expect("Auto applies the current model");
        assert_eq!(action.reasoning_effort, None);
        assert_eq!(action.model.as_deref(), Some("deepseek-reasoner"));
    }

    #[test]
    fn reasoning_substage_ignores_other_route_current_effort() {
        let payload = json!({
            "stage": "reasoning",
            "revision": 3,
            "provider": "provider-A",
            "model": "m1",
            "efforts": [
                { "id": "low", "name": "Low" },
                { "id": "high", "name": "High" },
            ],
            "current": { "provider": "provider-B", "model": "m-other", "reasoningEffort": "low" },
        });
        let p = ModelPicker::from_payload(&payload).unwrap();
        assert_eq!(p.cursor.cursor(), 2, "新路由默认选择 Auto");
        let lines: Vec<String> = p.render_lines().iter().map(|l| l.to_string()).collect();
        assert!(
            !p.render_sections(None)
                .list
                .iter()
                .any(|(_, row)| marked_current(row, "Low"))
        );
        assert!(
            lines
                .iter()
                .any(|l| l.contains("provider-A/m1") && l.contains(tr(k::MODEL_OMIT))),
            "footer 显示待选 Auto: {lines:?}"
        );

        // 浏览路由 == 当前路由时行为不变：沿用当前档位定位并标注。
        let same = json!({
            "stage": "reasoning",
            "revision": 3,
            "provider": "provider-B",
            "model": "m-other",
            "efforts": [
                { "id": "low", "name": "Low" },
                { "id": "high", "name": "High" },
            ],
            "current": { "provider": "provider-B", "model": "m-other", "reasoningEffort": "low" },
        });
        let p = ModelPicker::from_payload(&same).unwrap();
        assert_eq!(
            p.cursor.cursor(),
            0,
            "同路由沿用 current.reasoningEffort 定位"
        );
        assert!(marked_current(&p.render_sections(None).list[0].1, "Low"));
    }

    #[test]
    fn flat_arrows_stop_at_edges_and_filter_changes_keep_the_visible_identity() {
        let mut p = ModelPicker::from_payload(&flat_payload()).unwrap();
        p.handle_key(&key(KeyCode::Up));
        assert_eq!(p.cursor.cursor(), 0, "up at the first row stops");
        p.handle_key(&key(KeyCode::Down));
        p.handle_key(&key(KeyCode::Down));
        assert_eq!(p.cursor.cursor(), 2);
        p.handle_key(&key(KeyCode::Down));
        assert_eq!(p.cursor.cursor(), 2, "down at the last row stops");
        p.handle_key(&key(KeyCode::Up));
        assert_eq!(p.cursor.cursor(), 1);

        // "e" 仍匹配全部条目：光标跟着仍可见的 Reasoner，不回到首项。
        p.handle_key(&key(KeyCode::Char('e')));
        assert_eq!(p.filter.text(), "e");
        assert_eq!(p.cursor.cursor(), 1);
        // "ez" 无匹配：光标回 0，Enter 零动作。
        p.handle_key(&key(KeyCode::Char('z')));
        assert_eq!(p.filter.text(), "ez");
        assert_eq!(p.visible_models().len(), 0);
        assert_eq!(p.cursor.cursor(), 0);
        assert!(p.handle_key(&key(KeyCode::Enter)).is_none());
        // 退格恢复 "e"：此前无可见行，回到首项。
        p.handle_key(&key(KeyCode::Backspace));
        assert_eq!(p.filter.text(), "e");
        assert_eq!(p.cursor.cursor(), 0);
    }

    #[test]
    fn flat_query_edits_middle_characters_and_pastes_onto_one_line() {
        let mut p = ModelPicker::from_payload(&flat_payload()).unwrap();
        for c in "Ags".chars() {
            p.handle_key(&key(KeyCode::Char(c)));
        }
        assert_eq!(p.filter.text(), "Ags");
        assert_eq!(p.visible_models().len(), 1, "Demo only");
        // 光标移到中间后 Backspace 只删光标前字符，再插回同一位置。
        p.handle_key(&key(KeyCode::Left));
        p.handle_key(&key(KeyCode::Backspace));
        assert_eq!(p.filter.text(), "As");
        p.handle_key(&key(KeyCode::Char('g')));
        assert_eq!(p.filter.text(), "Ags");
        // Home + Delete 删光标处字符。
        p.handle_key(&key(KeyCode::Home));
        p.handle_key(&key(KeyCode::Delete));
        assert_eq!(p.filter.text(), "gs");
        // 粘贴插到光标处，控制字符/换行丢弃。
        p.handle_paste("x\ny");
        assert_eq!(p.filter.text(), "xygs");
        assert!(!p.filter.text().chars().any(char::is_control));
    }

    #[test]
    fn flat_g_is_query_text_and_reasoning_gg_g_jump_to_ends() {
        let mut flat = ModelPicker::from_payload(&flat_payload()).unwrap();
        flat.handle_key(&key(KeyCode::Char('g')));
        assert_eq!(flat.filter.text(), "g", "flat stage keeps direct typing");
        assert_eq!(flat.visible_models().len(), 1, "Demo matches g");
        assert!(!flat.cursor.pending_g(), "g never arms a jump in flat mode");
        assert!(
            !flat
                .render_lines()
                .last()
                .unwrap()
                .to_string()
                .contains("gg/G")
        );

        let mut reasoning = ModelPicker::from_payload(&reasoning_payload()).unwrap();
        reasoning.handle_key(&key(KeyCode::Down));
        reasoning.handle_key(&key(KeyCode::Down));
        assert_eq!(reasoning.cursor.cursor(), 2, "down stops at the Auto row");
        reasoning.handle_key(&key(KeyCode::Up));
        reasoning.handle_key(&key(KeyCode::Up));
        assert_eq!(reasoning.cursor.cursor(), 0, "up stops at the first effort");
        reasoning.handle_key(&key(KeyCode::Char('g')));
        reasoning.handle_key(&key(KeyCode::Char('g')));
        assert_eq!(reasoning.cursor.cursor(), 0);
        reasoning.handle_key(&KeyEvent::new(KeyCode::Char('G'), KeyModifiers::SHIFT));
        assert_eq!(reasoning.cursor.cursor(), 2, "G jumps to the Auto row");
    }

    #[test]
    fn flat_filter_accepts_shift_uppercase_and_drops_command_modifiers() {
        // 真实终端大写字母以 SHIFT 修饰到达——必须进筛选串（
        // settings_picker 筛选臂同款姿势）。
        let mut p = ModelPicker::from_payload(&flat_payload()).unwrap();
        p.handle_key(&KeyEvent::new(KeyCode::Char('A'), KeyModifiers::SHIFT));
        p.handle_key(&key(KeyCode::Char('g')));
        p.handle_key(&key(KeyCode::Char('s')));
        assert_eq!(p.filter.text(), "Ags", "SHIFT 大写入筛");
        assert_eq!(p.visible_models().len(), 1);

        // Ctrl 组合是命令修饰键，不进筛选。
        let mut p = ModelPicker::from_payload(&flat_payload()).unwrap();
        p.handle_key(&KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL));
        assert!(p.filter.is_empty());
        assert_eq!(p.visible_models().len(), 3);
    }

    #[test]
    fn narrow_cards_distinguish_provider_default_from_an_unknown_effort() {
        use crate::i18n::{Locale, LocaleOverride};
        for locale in [Locale::Zh, Locale::En] {
            let _locale = LocaleOverride::new(Some(locale));
            let mut payload = flat_payload();
            payload["current"]["reasoningEffort"] = Value::Null;
            payload["saved"] = json!({"provider":"demo","model":"demo-agent-3.0-flash"});
            let picker = ModelPicker::from_payload(&payload).unwrap();
            let rows = picker.render_sections(Some(40)).list;
            assert!(rows.iter().all(|(_, row)| row.width() == 40));
            for i in [1, 5] {
                assert!(rows[i].1.to_string().contains(tr(k::MODEL_OMIT)));
            }
            assert!(rows[3].1.to_string().contains('—'));
            assert!(!rows[3].1.to_string().contains(tr(k::MODEL_OMIT)));
        }
    }

    #[test]
    fn catalog_uses_shared_column_boundaries_and_a_separate_focus_gutter() {
        let p = ModelPicker::from_payload(&flat_payload()).unwrap();
        for width in [56, 60, 76, 78] {
            let rows = p.render_sections(Some(width)).list;
            let heading = p.catalog_heading(width).unwrap().to_string();
            assert_eq!(rows.len(), 3);
            for (_, row) in &rows {
                assert_eq!(row.width(), width);
                let cells = &row.spans;
                assert_eq!(cells[0].width(), 2);
                assert!(
                    !cells[0]
                        .style
                        .add_modifier
                        .contains(ratatui::style::Modifier::REVERSED)
                );
                for (index, label) in [(1, k::MODEL_PROVIDER), (2, k::MODEL_CAPABILITY)] {
                    let start = heading.split_once(tr(label)).unwrap().0;
                    let offset: usize = cells[..=index].iter().map(Span::width).sum();
                    assert_eq!(offset, crate::selection::display_width(start));
                }
                assert_eq!(cells[3].content.trim(), tr(k::PAGE_UNKNOWN));
            }
            assert!(marked_current(&rows[0].1, "Chat"));
            assert_eq!(
                rows[0].1.spans[1].style,
                crate::theme::selected_button_style()
            );
            assert_eq!(rows[1].1.spans[1].style.bg, None);
        }
    }
}

#[cfg(test)]
mod interaction_tests {
    use super::*;
    use serde_json::json;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn flat(count: usize) -> ModelPicker {
        let models: Vec<Value> = (0..count)
            .map(|index| {
                json!({
                    "provider": "provider-a",
                    "id": format!("model-{index}"),
                    "name": format!("Model {index:02}"),
                    "description": "很长的描述文本，用于验证详情视图里能看到完整的说明内容",
                })
            })
            .collect();
        ModelPicker::from_payload(&json!({
            "stage": "flat",
            "revision": 9,
            "models": models,
            "current": { "provider": "provider-a", "model": "model-0" },
        }))
        .expect("flat payload opens")
    }

    fn effort() -> ModelPicker {
        ModelPicker::from_payload(&json!({
            "stage": "reasoning",
            "revision": 3,
            "provider": "provider-a",
            "model": "model-1",
            "efforts": [
                { "id": "low", "name": "Low", "description": "省 token，先想后说" },
                { "id": "high", "name": "High", "description": "更长的推理链" },
            ],
            "current": { "provider": "provider-a", "model": "model-1" },
        }))
        .expect("reasoning payload opens")
    }

    #[test]
    fn click_selects_only_and_a_double_click_picks_the_model() {
        let mut picker = flat(3);
        assert!(picker.handle_click(Some(ModelHitRow::Row(2))).is_none());
        assert_eq!(picker.cursor.cursor(), 2, "单击只选中");
        let action = picker
            .handle_click(Some(ModelHitRow::Row(2)))
            .expect("双击执行");
        assert_eq!(action.r#type, "model-pick-model");
        assert_eq!(action.model.as_deref(), Some("model-2"));
        assert_eq!(action.revision, Some(9));
        assert_eq!(picker.pending_pick, action.request_id);
        // 点到别处重新起算：不会把两次无关点击连成执行。
        let mut picker = flat(3);
        assert!(picker.handle_click(Some(ModelHitRow::Row(0))).is_none());
        assert!(picker.handle_click(Some(ModelHitRow::Row(1))).is_none());
        assert!(!picker.closed);
        // 筛选行单击把查询光标放回文末（不执行、不关闭）。
        assert!(picker.handle_click(Some(ModelHitRow::Filter)).is_none());
        assert!(!picker.closed);
    }

    #[test]
    fn wheel_scrolls_the_viewport_only_and_enter_reveals_before_picking() {
        let mut picker = flat(20);
        picker.cursor.place(8, 20);
        picker.viewport.track(0..5);
        picker.handle_wheel(3);
        assert_eq!(picker.cursor.cursor(), 8, "滚轮不改选中");
        assert!(!picker.viewport.following());
        assert!(
            picker.handle_key(&key(KeyCode::Enter)).is_none(),
            "屏外选中：第一次 Enter 只显露"
        );
        assert!(!picker.closed);
        assert!(picker.viewport.following());
        let action = picker
            .handle_key(&key(KeyCode::Enter))
            .expect("再次 Enter 执行");
        assert_eq!(action.model.as_deref(), Some("model-8"));
    }

    #[test]
    fn ctrl_o_opens_the_details_view_with_the_full_description_in_both_stages() {
        let mut picker = flat(2);
        picker.handle_key(&KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL));
        assert_eq!(
            picker.details,
            Some(ModelDetailsTarget::Model {
                provider: "provider-a".into(),
                id: "model-0".into(),
            })
        );
        let text = picker
            .render_lines()
            .iter()
            .map(|line| line.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains(tr(k::MODEL_DETAILS_TITLE)), "{text}");
        assert!(text.contains("很长的描述文本"), "完整描述在详情里: {text}");
        // 详情里 Enter/字母键不发起模型切换，Esc 返回列表。
        assert!(picker.handle_key(&key(KeyCode::Enter)).is_none());
        assert!(!picker.closed);
        assert!(picker.handle_key(&key(KeyCode::Char('x'))).is_none());
        assert!(picker.handle_key(&key(KeyCode::Esc)).is_none());
        assert!(picker.details.is_none());
        assert!(!picker.closed, "Esc 在详情里只返回列表");

        // effort 子阶段同样可查详情（完整档位描述）。
        let mut picker = effort();
        picker.handle_key(&key(KeyCode::Char('G')));
        picker.handle_key(&key(KeyCode::Up));
        picker.handle_key(&KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL));
        assert_eq!(
            picker.details,
            Some(ModelDetailsTarget::Effort(Some("high".into())))
        );
        let text = picker
            .render_lines()
            .iter()
            .map(|line| line.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("更长的推理链"), "{text}");
        assert!(
            picker
                .handle_key(&KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL))
                .is_none()
        );
        assert!(picker.details.is_none());
    }

    #[test]
    fn model_details_distinguish_missing_data_from_no_reasoning() {
        let mut payload = json!({
            "stage": "flat", "models": [{"provider":"p","id":"m","efforts":[]}]
        });
        let mut picker = ModelPicker::from_payload(&payload).unwrap();
        picker.open_details();
        assert!(
            picker
                .detail_entries()
                .iter()
                .any(|(label, value)| *label == tr(k::MODEL_EFFORT_LABEL)
                    && value == tr(k::MODEL_NO_REASONING))
        );
        payload["models"][0]["issue"] = json!("unavailable");
        let mut picker = ModelPicker::from_payload(&payload).unwrap();
        picker.open_details();
        assert!(
            !picker
                .detail_entries()
                .iter()
                .any(|(label, _)| *label == tr(k::MODEL_EFFORT_LABEL))
        );
    }

    #[test]
    fn model_detail_continuations_align_even_at_narrow_widths() {
        let rows = model_field_rows("Effort", 13, "low · high · Provider default", 40);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].to_string(), "Effort       low · high · Provider");
        assert_eq!(rows[1].to_string(), "             default");
        assert_eq!(rows[0].spans[0].style, crate::theme::panel_caption());
        assert!(rows.iter().all(|line| line.width() <= 40));
    }

    #[test]
    fn details_open_at_the_top_scroll_and_restore_the_list_window_on_close() {
        let mut picker = flat(20);
        picker.cursor.place(8, 20);
        picker.viewport.wheel(5, 20);
        let saved = picker.viewport;
        picker.handle_key(&KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL));
        assert!(picker.details.is_some());
        assert_eq!(picker.details_viewport.anchor(), 0, "首次打开从正文起点");
        assert!(!picker.details_viewport.following());
        picker.handle_key(&key(KeyCode::Down));
        assert_eq!(picker.details_viewport.anchor(), 1);
        picker.handle_wheel(3);
        assert!(picker.details_viewport.anchor() > 1, "滚轮阅读详情");
        assert_eq!(picker.cursor.cursor(), 8, "详情滚动不改列表选中");
        picker.handle_key(&KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL));
        assert!(picker.details.is_none());
        assert_eq!(picker.viewport, saved, "关闭恢复原列表窗口");
        assert_eq!(picker.cursor.cursor(), 8);
    }

    #[test]
    fn effort_browse_stops_at_ends_and_keeps_direct_typing_in_flat() {
        let mut picker = effort();
        picker.handle_key(&key(KeyCode::Down));
        assert_eq!(picker.cursor.cursor(), 2, "Down 到自动档停住");
        picker.handle_key(&key(KeyCode::Down));
        assert_eq!(picker.cursor.cursor(), 2);
        picker.handle_key(&key(KeyCode::Up));
        picker.handle_key(&key(KeyCode::Up));
        assert_eq!(picker.cursor.cursor(), 0, "Up 到首项停住");
        // 扁平阶段 `g` 仍是查询文字，不抢成跳首。
        let mut flat = flat(3);
        flat.handle_key(&key(KeyCode::Char('g')));
        assert_eq!(flat.filter.text(), "g");
        assert!(!flat.cursor.pending_g());
    }
}
