use std::collections::HashMap;

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use serde_json::Value;

use crate::dto::{TuiAction, payload_str};
use crate::i18n::{Locale, k, locale, tr, tw};
use crate::instant_save::{ConfigEdit, ConfigSurface, PendingConfig};
use crate::list_input::{ListCursor, ListEdge, ListViewport, QueryEditor, keep_identity};
use crate::render::primitives::{detail_field, muted_line};
use crate::render::sheet::{FormFieldKind, FormRow, FormSheetSource, SheetSearchSpec};
use crate::selection::{COLUMN_GAP, MARKER_GUTTER, display_width};
use crate::tui::sheet_controller::{DocDialogAction, DocDialogController};
use crate::tui::sheet_controller::{FormSheetAction, FormSheetController};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum SettingsPage {
    Conversation,
    Project,
    #[default]
    Defaults,
}

impl SettingsPage {
    pub(crate) const ALL: [Self; 3] = [Self::Conversation, Self::Project, Self::Defaults];

    pub(crate) fn scope(self) -> &'static str {
        match self {
            Self::Conversation => "session",
            Self::Project => "project",
            Self::Defaults => "user",
        }
    }

    pub(crate) fn label(self) -> &'static str {
        tr(match self {
            Self::Conversation => k::SCOPE_CONVERSATION,
            Self::Project => k::SCOPE_PROJECT,
            Self::Defaults => k::SCOPE_DEFAULTS,
        })
    }

    pub(crate) fn step(self, reverse: bool) -> Self {
        match (self, reverse) {
            (Self::Conversation, false) | (Self::Defaults, true) => Self::Project,
            (Self::Project, false) | (Self::Conversation, true) => Self::Defaults,
            (Self::Defaults, false) | (Self::Project, true) => Self::Conversation,
        }
    }

    fn includes(self, field: &SettingsField) -> bool {
        field
            .save_scope
            .as_deref()
            .is_none_or(|scope| scope == self.scope())
            && (self != Self::Conversation
                || !matches!(field.id.as_str(), "startupMode" | "sessionStartup"))
    }
}

impl FormSheetSource for SettingsPicker {
    fn title(&self) -> String {
        tr(k::SETTINGS_TITLE).into()
    }

    fn scope_badge(&self) -> Option<String> {
        Some(crate::config_picker::scope_badge(self.scope()).into())
    }

    fn tabs(&self) -> Vec<(String, bool)> {
        SettingsPage::ALL
            .into_iter()
            .map(|page| (page.label().into(), page == self.page))
            .collect()
    }

    fn search(&self) -> Option<SheetSearchSpec> {
        Some(SheetSearchSpec {
            query: self.filter.text().into(),
            placeholder: tr(k::SETTINGS_FILTER_PLACEHOLDER).into(),
            focused: self.filter_focused(),
            editor: self.filter_focused().then(|| self.filter.clone()),
        })
    }

    fn rows(&self) -> Vec<FormRow> {
        self.form_hits().into_iter().enumerate().map(|(position, hit)| {
            let (label, kind, overridden, locked) = match hit {
                SettingsHitRow::Field(index) => {
                    let field = &self.fields[index];
                    let value = self.value_label(self.page, field);
                    let kind = match field.kind {
                        SettingsFieldKind::Bool => FormFieldKind::Toggle(self.shown_value(self.page, field) == "true"),
                        SettingsFieldKind::Enum if field.options.len() > 1 => FormFieldKind::Enum(value),
                        SettingsFieldKind::Action => FormFieldKind::Action(value),
                        _ => FormFieldKind::ReadOnly(value),
                    };
                    (field.label().into(), kind, self.overridden(field), field.locked.then(|| format!("{} · {}", self.value_label(self.page, field), tr(k::SETTINGS_LOCK_MARK))))
                }
                SettingsHitRow::Jump(index) => {
                    let label = self.jump_target(index).map_or("", SettingsPage::label);
                    (self.fields[index].label().into(), FormFieldKind::Action(label.into()), false, None)
                }
                SettingsHitRow::Back => (
                    tw!(k::SETTINGS_BACK_TO_PAGE, "page" => self.return_page().map_or("", SettingsPage::label)),
                    FormFieldKind::ReadOnly(String::new()), false, None
                ),
                _ => {
                    let text = self.notice.clone().unwrap_or_else(|| tr(if self.fields.is_empty() { k::SETTINGS_EMPTY } else { k::SETTINGS_EMPTY_FILTER }).into());
                    (text, FormFieldKind::Heading, false, None)
                }
            };
            FormRow { label, kind, overridden, locked, selected: position == self.cursor() && !matches!(hit, SettingsHitRow::None) }
        }).collect()
    }

    fn cursor(&self) -> usize {
        self.cursor.cursor()
    }

    fn preferred_rows(&self) -> usize {
        self.fields
            .iter()
            .filter(|field| self.page.includes(field))
            .count()
    }

    fn explanations(&self) -> Vec<&str> {
        SettingsPicker::explanations(self).collect()
    }

    fn preferred_width(&self) -> Option<usize> {
        Some(60)
    }

    fn explanation(&self) -> Option<String> {
        self.selected_explanation().map(str::to_owned)
    }

    fn footer(&self) -> Option<String> {
        let hint = if self.filter_focused() {
            k::SHEET_SETTINGS_FILTER_SHORT
        } else {
            self.browse_hint().unwrap_or(k::SHEET_SETTINGS_KEYS_SHORT)
        };
        Some(if self.filter.is_empty() {
            format!("{} · {}", tr(hint), tr(k::SHEET_HELP))
        } else {
            tr(hint).to_owned()
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ValueSource {
    Page(SettingsPage),
    Default,
}

impl ValueSource {
    fn parse(value: Option<&Value>) -> Option<Self> {
        match value?.as_str()? {
            "session" => Some(Self::Page(SettingsPage::Conversation)),
            "project" => Some(Self::Page(SettingsPage::Project)),
            "user" => Some(Self::Page(SettingsPage::Defaults)),
            "default" => Some(Self::Default),
            _ => None,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Page(page) => page.label(),
            Self::Default => tr(k::SETTINGS_PRODUCT_DEFAULT),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) enum DefaultPreset {
    #[default]
    Loading,
    Unavailable {
        can_open: bool,
    },
    Named(String),
}

impl DefaultPreset {
    fn can_open(&self) -> bool {
        !matches!(self, Self::Unavailable { can_open: false })
    }
}

/// 未知类型降级为不可编辑行。
/// （前向兼容：新 kind 出现时旧二进制只是不响应，不 panic、不误发 apply）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsFieldKind {
    Bool,
    Enum,
    Action,
    /// 未知/缺失 kind 的降级态。
    Unsupported,
}

impl SettingsFieldKind {
    fn parse(raw: Option<&str>) -> Self {
        match raw {
            Some("bool") => Self::Bool,
            Some("enum") => Self::Enum,
            Some("action") => Self::Action,
            _ => Self::Unsupported,
        }
    }
}

/// 一个枚举选项（`enum` 字段独有；`label` 由 TS 本地化）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsOption {
    pub id: String,
    pub label: String,
    labels: Option<[String; 2]>,
}

/// 一行设置字段（wire 形状 `{ id, label, kind, value, options?, locked?,
/// lockReason? }`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsField {
    /// Stable field id in the snapshot and in the save request.
    pub id: String,
    /// 展示标签（TS 本地化，Rust 原样渲染）。
    pub label: String,
    labels: Option<[String; 2]>,
    pub kind: SettingsFieldKind,
    /// 当前 effective 值：bool 折成 `"true"`/`"false"`（与 apply 的
    /// string→string `values` 同域，单一解码口），enum = option id。
    pub value: String,
    source: Option<ValueSource>,
    scope_values: HashMap<String, ScopedValue>,
    pub options: Vec<SettingsOption>,
    /// 锁定字段仅可查看。Space/Enter 零动作。缺省 false。
    pub locked: bool,
    /// 锁定原因（宿主/载荷权威；缺省按本地「宿主锁定」级文案降级）。
    pub lock_reason: Option<String>,
    pub save_scope: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ScopedValue {
    value: String,
    inherited: bool,
    explicit: Value,
    source: Option<ValueSource>,
}

impl SettingsField {
    /// Bool 当前值（非 Bool 时恒 false —— 调用点已按 kind 分支）。
    pub fn bool_value(&self) -> bool {
        self.value == "true"
    }

    /// 行是否可编辑：锁定行与未知 kind 行都不可编辑（但语义分开：前向兼容
    /// 降级 ≠ 锁定）。
    pub fn editable(&self) -> bool {
        !self.locked && self.kind != SettingsFieldKind::Unsupported
    }

    /// 详情显示的锁定原因：载荷 `lockReason` 原样（宿主权威）；只带
    /// `locked: true` 无原因时按本地「宿主锁定」级文案降级（宿主
    /// `SettingsNamespaceView` 无锁定原因字段，0.2.0-rc.1 核对）。
    pub fn lock_label(&self) -> String {
        match &self.lock_reason {
            Some(reason) if !reason.is_empty() => reason.clone(),
            _ => tr(k::SETTINGS_LOCKED).to_string(),
        }
    }

    fn value_for(&self, scope: &str) -> &str {
        self.scope_values
            .get(scope)
            .map_or(&self.value, |entry| &entry.value)
    }

    fn label(&self) -> &str {
        localized(&self.label, &self.labels)
    }

    fn explicit(&self, scope: &str) -> Value {
        self.scope_values
            .get(scope)
            .map_or(Value::Null, |entry| entry.explicit.clone())
    }

    fn accepts(&self, value: &Value) -> bool {
        self.editable()
            && match self.kind {
                SettingsFieldKind::Bool => value.is_boolean(),
                SettingsFieldKind::Enum => self
                    .options
                    .iter()
                    .any(|option| Some(option.id.as_str()) == value.as_str()),
                _ => false,
            }
    }

    fn choice_label(&self, value: &str) -> String {
        match self.kind {
            SettingsFieldKind::Bool => tr(if value == "true" {
                k::SETTINGS_BOOL_ON
            } else {
                k::SETTINGS_BOOL_OFF
            })
            .into(),
            SettingsFieldKind::Enum => self
                .options
                .iter()
                .find(|option| option.id == value)
                .map_or_else(
                    || value.into(),
                    |option| localized(&option.label, &option.labels).into(),
                ),
            SettingsFieldKind::Action => value.into(),
            SettingsFieldKind::Unsupported => {
                if value.is_empty() {
                    "—".into()
                } else {
                    value.into()
                }
            }
        }
    }
}

/// 面板模式（Grok settings modal 的收窄形态：无 group / 无字符串编辑器）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsMode {
    /// 行导航 + Space/Enter 编辑。
    Browse,
    /// `/` 或 `i` 进入：可打印字符进查询（大小写不敏感子串匹配 label 与 id）。
    FilterFocused,
}

/// 渲染行的鼠标命中 id（渲染层逐行写入 `settings_picker_hit`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsHitRow {
    /// 不可点击行。
    None,
    /// 搜索/过滤行：单击聚焦查询输入（与 `/`·`i` 同一入口）。
    Search,
    /// 字段行（`fields` 索引）。
    Field(usize),
    Jump(usize),
    Back,
    Cycle {
        field: usize,
        reverse: bool,
    },
    Toggle(usize),
}

impl SettingsHitRow {
    fn field_index(self) -> Option<usize> {
        match self {
            Self::Field(index) | Self::Jump(index) => Some(index),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
struct SearchOrigin {
    page: SettingsPage,
    filter: QueryEditor,
    field_id: String,
    viewport: ListViewport,
}

/// 渲染层写入的命中几何：内区矩形 + 内区第 i 行的命中 id 切片。
#[derive(Debug, Clone, PartialEq)]
pub struct SettingsPickerHit {
    pub inner: Rect,
    pub rows: Vec<SettingsHitRow>,
    pub arrows: Vec<[Rect; 2]>,
    pub toggles: Vec<Rect>,
    pub search: Option<Rect>,
}

/// 三段内容 + 每行命中 id（渲染层写鼠标几何的事实源；详情视图复用同一结构）。
#[derive(Debug, Clone, PartialEq)]
pub struct SettingsSections {
    pub header: Vec<(SettingsHitRow, Line<'static>)>,
    pub list: Vec<(SettingsHitRow, Line<'static>)>,
    pub tail: Vec<Line<'static>>,
    pub cursor_line: usize,
}

struct SettingsFieldRow<'a> {
    label: &'a str,
    value: String,
    value_width: usize,
    locked: bool,
    editable: bool,
    opens_preset: bool,
    cycle: bool,
    toggle: Option<bool>,
    overridden: bool,
}

enum SettingsRow<'a> {
    Field(SettingsFieldRow<'a>),
    Text(Line<'static>),
}

#[derive(Default)]
struct SettingsColumns {
    label: usize,
    value: usize,
}

impl SettingsColumns {
    fn fit(self, width: Option<usize>) -> Self {
        let Some(width) = width else {
            return self;
        };
        let available = width.saturating_sub(MARKER_GUTTER + COLUMN_GAP);
        let label = self
            .label
            .min(available.saturating_sub(self.value.min(available / 2)));
        Self {
            label,
            value: available - label,
        }
    }
}

pub(crate) struct SettingsView<'a> {
    header: Vec<(SettingsHitRow, Line<'static>)>,
    list: Vec<(SettingsHitRow, SettingsRow<'a>, bool)>,
    tail: Vec<Line<'static>>,
    cursor_line: usize,
    columns: SettingsColumns,
    focused_query: Option<&'a QueryEditor>,
    pub(crate) list_capacity: Option<usize>,
}

impl SettingsView<'_> {
    pub(crate) fn into_sections(mut self, width: Option<usize>) -> SettingsSections {
        if let Some(query) = self.focused_query
            && let Some(width) = width
            && let Some((_, line)) = self
                .header
                .iter_mut()
                .find(|(hit, _)| *hit == SettingsHitRow::Search)
            && line.width() > width
        {
            let prefix = tw!(k::SETTINGS_FILTER, "q" => "");
            let query_width = width.saturating_sub(display_width(&prefix));
            *line = Line::from(Span::styled(
                format!("{prefix}{}", query.fitted_display(query_width)),
                crate::theme::info(),
            ));
        }
        let columns = self.columns.fit(width);
        let list = self
            .list
            .into_iter()
            .map(|(hit, row, selected)| {
                let line = match row {
                    SettingsRow::Field(row) => row.line(&columns, selected),
                    SettingsRow::Text(line) => line,
                };
                let line = if selected {
                    crate::selection::selected(line, width.unwrap_or(usize::MAX))
                } else {
                    line
                };
                (hit, line)
            })
            .collect();
        SettingsSections {
            header: self.header,
            list,
            tail: self.tail,
            cursor_line: self.cursor_line,
        }
    }
}

pub(crate) enum SettingsAction {
    Save(ConfigEdit),
    Open(TuiAction),
}

/// Settings field values and navigation.
#[derive(Debug, Clone)]
pub struct SettingsPicker {
    /// 有序字段表（**载荷序 = 展示序**；Rust 不重排）。
    pub fields: Vec<SettingsField>,
    pub(crate) page: SettingsPage,
    search_history: Vec<SearchOrigin>,
    pub(crate) default_preset: DefaultPreset,
    pub(crate) preset_open_request: Option<String>,
    /// 载荷 `revision`（单调；每次 apply 原样回传）。缺失/畸形 → None。
    pub revision: Option<u32>,
    /// 载荷 `notice`：宿主的一行反馈（warning 样式渲染在过滤行之下）。
    pub notice: Option<String>,
    /// 光标（**可见行**索引 + 浏览态 `gg`/`G`；上下到端停住）。
    pub cursor: ListCursor,
    /// 过滤查询（共用 [`QueryEditor`]：中间插入、退格/Delete、安全粘贴；
    /// 大小写不敏感子串匹配 label 与 id；模态本地，无宿主往返）。
    pub filter: QueryEditor,
    pub mode: SettingsMode,
    /// 可见窗口：滚轮只滚视口、不改选中；选中被滚出屏幕时第一次 Enter 只
    /// 把它显露回来（再次 Enter 才执行）。
    pub viewport: ListViewport,
    /// 详情视图目标（`v` 打开、`Esc`/`v` 返回）：完整 label / id / 值 /
    /// 选项表 / 锁定原因 —— 列表行是单行截断的全文入口。
    pub details: Option<String>,
    /// 详情视图自己的阅读窗口（纯滚动，不跟随选中）。首次打开从正文起点。
    pub details_viewport: ListViewport,
    /// 打开详情前的列表窗口/滚动位置：关闭详情时原样恢复。
    details_restore: Option<ListViewport>,
    /// 上一帧详情内容占的**物理行数**（长值按宽度折行后）：翻页/滚轮的上界。
    details_total: usize,
    /// Esc / 关闭键标记：true 表示本次按键后浮层应被移除。
    pub closed: bool,
    pub(crate) pending: PendingConfig,
    system_locale: Option<Locale>,
    pub(crate) preset_identity: Option<(String, Value)>,
    pending_preset_name: Option<String>,
}

impl SettingsPicker {
    /// 从 TS 的 `settings_picker` 控制事件 payload 解析。畸形载荷尽量降级：
    /// `fields` 缺失/非数组按空处理（渲染空状态）；`scopes` 缺失 → 三层默认；
    /// 仅当载荷完全非对象时返回 `None`（不开浮层，不崩溃）。
    pub fn from_payload(payload: &Value) -> Option<Self> {
        let obj = payload.as_object()?;
        let mut picker = Self {
            fields: parse_fields(obj),
            page: SettingsPage::default(),
            search_history: Vec::new(),
            default_preset: DefaultPreset::default(),
            preset_open_request: None,
            revision: parse_revision(obj),
            notice: payload_str(payload, "notice").filter(|text| !text.is_empty()),
            cursor: ListCursor::new(),
            filter: QueryEditor::new(),
            mode: SettingsMode::Browse,
            viewport: ListViewport::new(),
            details: None,
            details_viewport: ListViewport::new(),
            details_restore: None,
            details_total: 0,
            closed: false,
            pending: PendingConfig::default(),
            preset_identity: None,
            pending_preset_name: None,
            system_locale: payload
                .get("systemLocale")
                .and_then(Value::as_str)
                .and_then(Locale::from_code),
        };
        picker.restore_cursor(None);
        Some(picker)
    }

    pub fn apply_payload(&mut self, payload: &Value) -> bool {
        let Some(obj) = payload.as_object() else {
            return false;
        };
        let revision = parse_revision(obj);
        if revision < self.revision {
            return false;
        }
        let previous_id = self.selected_field_id();
        let previous_viewport = self.viewport;
        self.fields = parse_fields(obj);
        self.revision = revision;
        if let Some(system) = obj
            .get("systemLocale")
            .and_then(Value::as_str)
            .and_then(Locale::from_code)
        {
            self.system_locale = Some(system);
        }
        self.restore_cursor(previous_id.as_deref());
        if previous_id == self.selected_field_id() {
            self.viewport = previous_viewport;
        }
        if self
            .details
            .as_deref()
            .is_some_and(|id| !self.field_visible_by_id(id))
        {
            self.close_details();
        }
        true
    }

    pub(crate) fn pending_preset_id(&self) -> Option<&str> {
        self.pending.field("user", "presetDefault")?.as_str()
    }

    pub(crate) fn edit_preset(&mut self, id: String, name: String) -> Option<ConfigEdit> {
        let (current, base) = self.preset_identity.as_ref()?;
        if self.pending_preset_id().unwrap_or(current) == id {
            return None;
        }
        self.pending_preset_name = Some(name);
        Some(ConfigEdit {
            surface: ConfigSurface::Settings,
            scope: "user".into(),
            field: "presetDefault".into(),
            base: base.clone(),
            desired: Value::String(id),
        })
    }

    pub(crate) fn preview_theme(&self) -> Option<crate::theme::ThemeId> {
        let value = self.pending.field(self.scope(), "theme")?.as_str()?;
        crate::theme::ThemeId::parse(value)
    }

    pub(crate) fn preview_locale(&self) -> Option<Locale> {
        let field = self.fields.iter().find(|field| field.id == "language")?;
        let value = self.pending.field(self.scope(), "language")?;
        if !field.accepts(value) {
            return None;
        }
        match value.as_str()? {
            "system" => self.system_locale,
            code => Locale::from_code(code),
        }
    }

    /// 行是否通过当前过滤（大小写不敏感子串匹配 `label` 与 `id`）。
    fn field_matches(&self, field: &SettingsField) -> bool {
        let query = self.filter.text().trim().to_lowercase();
        if query.is_empty() {
            return true;
        }
        field.label().to_lowercase().contains(&query)
            || field.labels.as_ref().is_some_and(|labels| {
                labels
                    .iter()
                    .any(|label| label.to_lowercase().contains(&query))
            })
            || field.id.to_lowercase().contains(&query)
    }

    fn field_visible(&self, index: usize) -> bool {
        self.fields
            .get(index)
            .is_some_and(|field| self.page.includes(field) && self.field_matches(field))
    }

    fn visible_rows(&self) -> Vec<SettingsHitRow> {
        let mut rows = Vec::new();
        let mut jumps = Vec::new();
        let searching = !self.filter.text().trim().is_empty();
        for (index, field) in self.fields.iter().enumerate() {
            if !self.field_matches(field) {
                continue;
            }
            if self.page.includes(field) {
                rows.push(SettingsHitRow::Field(index));
            } else if searching && self.jump_target(index).is_some() {
                jumps.push(SettingsHitRow::Jump(index));
            }
        }
        rows.extend(jumps);
        rows
    }

    pub(crate) fn form_hits(&self) -> Vec<SettingsHitRow> {
        let mut rows = self.visible_rows();
        if self.visible_return_page().is_some() {
            rows.push(SettingsHitRow::Back);
        }
        if rows.is_empty() || self.notice.is_some() {
            rows.push(SettingsHitRow::None);
        }
        rows
    }

    fn jump_target(&self, index: usize) -> Option<SettingsPage> {
        let field = self.fields.get(index)?;
        SettingsPage::ALL
            .into_iter()
            .find(|page| page.includes(field))
    }

    fn jump_to_result(&mut self, index: usize) {
        let Some(target) = self.jump_target(index) else {
            return;
        };
        let field_id = self.fields[index].id.clone();
        self.search_history.push(SearchOrigin {
            page: self.page,
            filter: std::mem::take(&mut self.filter),
            field_id: field_id.clone(),
            viewport: self.viewport,
        });
        self.change_page(target, Some(&field_id));
    }

    pub(crate) fn return_page(&self) -> Option<SettingsPage> {
        self.search_history.last().map(|origin| origin.page)
    }

    fn go_back(&mut self) -> bool {
        let Some(origin) = self.search_history.pop() else {
            return false;
        };
        self.filter = origin.filter;
        self.change_page(origin.page, Some(&origin.field_id));
        self.viewport = origin.viewport;
        true
    }

    fn change_page(&mut self, page: SettingsPage, previous_id: Option<&str>) {
        self.page = page;
        self.mode = SettingsMode::Browse;
        self.preset_open_request = None;
        self.restore_cursor(previous_id);
    }

    /// 可见行数（= 光标可达上界；空表 → 0，光标保持 0 不 panic）。
    pub fn row_count(&self) -> usize {
        self.visible_rows().len()
    }

    /// 光标行对应的字段索引（空可见表 → None）。
    pub fn selected_field_index(&self) -> Option<usize> {
        match self.focused_row()? {
            SettingsHitRow::Field(index) => Some(index),
            _ => None,
        }
    }

    fn focused_row(&self) -> Option<SettingsHitRow> {
        self.visible_rows().get(self.cursor.cursor()).copied()
    }

    /// 光标行对应的字段 id（测试与宿主回读的稳定身份）。
    fn field_explanation(field: &SettingsField) -> Option<&str> {
        field
            .lock_reason
            .as_deref()
            .filter(|reason| field.locked && !reason.is_empty())
            .or_else(|| {
                Some(tr(match field.id.as_str() {
                    "language" => k::SETTINGS_HELP_LANGUAGE,
                    "theme" => k::SETTINGS_HELP_THEME,
                    "jobOutputThrottle" => k::SETTINGS_HELP_BACKGROUND,
                    "startupMode" | "sessionStartup" => k::SETTINGS_HELP_STARTUP,
                    "presetDefault" => k::SETTINGS_HELP_PRESET,
                    _ => return None,
                }))
            })
    }

    pub(crate) fn explanations(&self) -> impl Iterator<Item = &str> {
        self.fields
            .iter()
            .filter(|field| self.details.is_none() && self.page.includes(field))
            .filter_map(Self::field_explanation)
    }

    pub(crate) fn selected_explanation(&self) -> Option<&str> {
        Self::field_explanation(self.fields.get(self.selected_field_index()?)?)
    }

    pub fn selected_field_id(&self) -> Option<String> {
        self.focused_row()
            .and_then(SettingsHitRow::field_index)
            .and_then(|index| self.fields.get(index))
            .map(|field| field.id.clone())
    }

    /// 按字段 id 承接光标：原字段仍可见 → 它现在的可见行下标；否则首条。
    fn restore_cursor(&mut self, previous: Option<&str>) {
        let (index, len) = {
            let ids: Vec<&str> = self
                .visible_rows()
                .iter()
                .filter_map(|row| row.field_index())
                .filter_map(|index| self.fields.get(index))
                .map(|field| field.id.as_str())
                .collect();
            (keep_identity(&ids, previous.as_ref()), ids.len())
        };
        self.cursor.place(index, len);
        // 过滤/重推后选中的是本地的真实字段，窗口重新跟随它。
        self.viewport.follow();
    }

    /// 字段 id 当前是否可见（详情视图在字段被过滤掉时退回列表）。
    fn field_visible_by_id(&self, id: &str) -> bool {
        self.fields
            .iter()
            .position(|field| field.id == id)
            .is_some_and(|index| self.field_visible(index))
    }

    /// 上下移动光标（到两端停住，不环回）；窗口跟随选中。
    fn move_cursor(&mut self, delta: isize) {
        self.cursor.move_by(delta, self.row_count());
        self.viewport.follow();
    }

    /// 浏览态跳首/尾（`gg` / `G`）；窗口跟随选中。
    fn jump_cursor(&mut self, edge: ListEdge) {
        self.cursor.jump_to(edge, self.row_count());
        self.viewport.follow();
    }

    /// 从搜索框按下/上键转入列表：`↓` 定位首项、`↑` 定位末项（Grok 通用
    /// 选择器），退出输入焦点、保留查询词（再按 `/`·`i` 可继续编辑）。
    fn leave_filter(&mut self, edge: ListEdge) {
        self.jump_cursor(edge);
        self.mode = SettingsMode::Browse;
    }

    fn cursor_entry_line(&self) -> usize {
        self.cursor.cursor()
    }

    /// Enter / Space / 选项 Enter 之前：选中被滚轮滚出屏幕时先把它显露回来，
    /// 本次按键不执行 —— 绝不朝一个看不见的字段写值。
    fn reveal_selection_if_hidden(&mut self) -> bool {
        if self.viewport.selection_visible(self.cursor_entry_line()) {
            return false;
        }
        self.viewport.reveal();
        true
    }

    /// 查询编辑的统一收尾：改了就按字段身份恢复选中（原字段仍可见则保留，
    /// 否则首条；零结果光标 0、Enter 零动作）。
    fn edit_filter(&mut self, edit: impl FnOnce(&mut QueryEditor) -> bool) {
        let previous = self.selected_field_id();
        if edit(&mut self.filter) {
            self.restore_cursor(previous.as_deref());
        }
    }

    /// 过滤态标记（`mode` 的派生读面，供渲染/测试断言）。
    pub fn filter_focused(&self) -> bool {
        self.mode == SettingsMode::FilterFocused
    }

    pub fn scope(&self) -> &'static str {
        self.page.scope()
    }

    pub(crate) fn can_switch_page(&self) -> bool {
        self.details.is_none()
    }

    pub(crate) fn browse_hint(&self) -> Option<&'static str> {
        match self.focused_row() {
            Some(SettingsHitRow::Jump(_)) => Some(k::SETTINGS_GO_TO_PAGE),
            Some(SettingsHitRow::Field(index))
                if self.fields[index].kind == SettingsFieldKind::Action =>
            {
                Some(k::SETTINGS_OPEN_KEY)
            }
            Some(SettingsHitRow::Field(index)) if self.fields[index].editable() => {
                match self.fields[index].kind {
                    SettingsFieldKind::Bool => Some(k::SETTINGS_TOGGLE_KEYS),
                    SettingsFieldKind::Enum if self.fields[index].options.len() > 1 => {
                        Some(k::SETTINGS_STEP_KEYS)
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    pub(crate) fn select_scope_choice(&mut self, visible_index: usize) {
        if let Some(&page) = SettingsPage::ALL.get(visible_index)
            && self.can_switch_page()
            && page != self.page
        {
            let previous = self.selected_field_id();
            self.search_history.clear();
            self.change_page(page, previous.as_deref());
        }
    }

    /// 处理一个按键。关闭键（Ctrl+, / Cmd）先于模式路由截获；详情
    /// 视图是列表之上的只读层（`Esc`/`v` 返回，其余键吞掉）；其余键由局部
    /// 模式消费（可打印键绝不外溢到 composer）；全局退出键由 TUI 外层先让出
    /// 并交统一双按确认，不进入本地修饰键过滤。
    pub(crate) fn handle_key(&mut self, key: &KeyEvent) -> Option<SettingsAction> {
        if key.kind == KeyEventKind::Release
            || (key.kind == KeyEventKind::Repeat
                && matches!(key.code, KeyCode::Enter | KeyCode::Char(' ')))
        {
            return None;
        }
        if is_close_key(key) {
            self.request_close();
            return None;
        }
        let action =
            FormSheetController::handle_key(key, self.filter_focused(), !self.filter.is_empty());
        if self.can_switch_page()
            && let FormSheetAction::SwitchTab(delta) = action
        {
            let previous = self.selected_field_id();
            self.search_history.clear();
            self.change_page(self.page.step(delta < 0), previous.as_deref());
            return None;
        }
        if key.modifiers == KeyModifiers::CONTROL && key.code == KeyCode::Char('o') {
            if self.details.is_some() {
                self.close_details();
            } else if let Some(index) = self.selected_field_index() {
                self.open_details(self.fields[index].id.clone());
            }
            return None;
        }
        if self.details.is_some() {
            self.cursor.cancel_pending();
            return self.handle_details_key(key);
        }
        match self.mode.clone() {
            SettingsMode::Browse => self.handle_browse(key, action),
            SettingsMode::FilterFocused => self.handle_filter(key),
        }
    }

    /// 详情视图按键：`↑`/`↓`（`j`/`k`）滚动一行、`PgUp`/`PgDn` 翻页、
    /// `Home`/`End` 到首/尾、滚轮滚动；`Esc`/`v` 返回列表并恢复打开
    /// 前的选中与窗口。Enter 与其他键吞掉 —— 详情里看不到「会改哪一个字段」
    /// 的高亮，不在这里发起任何写入。
    fn handle_details_key(&mut self, key: &KeyEvent) -> Option<SettingsAction> {
        if key.code == KeyCode::Char('o') && key.modifiers == KeyModifiers::CONTROL {
            self.close_details();
            return Default::default();
        }
        if has_command_modifier(key) {
            return None;
        }
        let action = DocDialogController::handle_key(key, true);
        if action == DocDialogAction::Back || key.code == KeyCode::Char('v') {
            self.close_details();
        } else {
            let page = self.details_page();
            let total = self.details_entry_count();
            action.scroll_viewport(&mut self.details_viewport, page, total);
        }
        None
    }

    /// 打开详情：从正文起点开始，并记住原列表窗口供关闭时恢复。
    fn open_details(&mut self, id: String) {
        self.details = Some(id);
        self.details_restore = Some(self.viewport);
        self.details_viewport = ListViewport::new();
        self.details_viewport.unfollow();
        self.details_total = self.details_entry_count();
    }

    /// 关闭详情：恢复原列表选中（光标从未移动）与窗口/滚动位置（含打开中的
    /// 枚举子列表模式）。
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
        let logical = self
            .details
            .as_deref()
            .and_then(|id| self.fields.iter().find(|field| field.id == id))
            .map(|field| self.detail_entries(field).len())
            .unwrap_or(0);
        self.details_total.max(logical)
    }

    /// 渲染层写回详情折行后的物理行数（翻页/滚动上界的事实源）。
    pub fn set_details_total(&mut self, lines: usize) {
        self.details_total = lines;
    }

    /// 翻页步长 = 上一帧详情窗口高度（尚未渲染 → 10 行）。
    fn details_page(&self) -> usize {
        self.details_viewport.page_height().unwrap_or(10).max(1)
    }

    fn handle_browse(&mut self, key: &KeyEvent, action: FormSheetAction) -> Option<SettingsAction> {
        match action {
            FormSheetAction::Move(delta) => self.move_cursor(delta),
            FormSheetAction::Page(delta) => {
                let page = self.viewport.page_height().unwrap_or(1).max(1) as isize;
                self.move_cursor(delta * page);
            }
            FormSheetAction::Home => self.jump_cursor(ListEdge::First),
            FormSheetAction::End => self.jump_cursor(ListEdge::Last),
            FormSheetAction::Step(_) | FormSheetAction::ToggleOrConfirm => {
                self.cursor.cancel_pending();
                if !self.reveal_selection_if_hidden() {
                    return self.activate_focused(action, key.code == KeyCode::Enter);
                }
            }
            FormSheetAction::EnterSearch => self.focus_search(),
            FormSheetAction::Close | FormSheetAction::SearchClear => {
                self.cursor.cancel_pending();
                if self.preset_open_request.take().is_none() && !self.go_back() {
                    self.request_close();
                }
            }
            _ if !has_command_modifier(key) => match key.code {
                KeyCode::Char('i') => self.focus_search(),
                KeyCode::Char(ch) if !ch.is_control() => {
                    self.mode = SettingsMode::FilterFocused;
                    return self.handle_filter(key);
                }
                _ => self.cursor.cancel_pending(),
            },
            _ => {}
        }
        None
    }

    fn focus_search(&mut self) {
        self.cursor.cancel_pending();
        self.filter.end();
        self.mode = SettingsMode::FilterFocused;
    }

    pub fn outside_closes(&self) -> bool {
        self.details.is_none()
    }

    pub(crate) fn request_close(&mut self) {
        self.closed = true;
    }

    fn shown_value(&self, page: SettingsPage, field: &SettingsField) -> String {
        self.pending
            .field(page.scope(), &field.id)
            .filter(|value| field.accepts(value))
            .map_or_else(
                || field.value_for(page.scope()).into(),
                |value| setting_value(Some(value)),
            )
    }

    fn activate_focused(&mut self, action: FormSheetAction, enter: bool) -> Option<SettingsAction> {
        if let Some(SettingsHitRow::Jump(index)) = self.focused_row() {
            if enter {
                self.jump_to_result(index);
            }
            return None;
        }
        let index = self.selected_field_index()?;
        let field = &self.fields[index];
        if !field.editable() {
            return None;
        }
        let shown = self.shown_value(self.page, field);
        let desired = match (field.kind, action) {
            (SettingsFieldKind::Bool, FormSheetAction::ToggleOrConfirm) => {
                Value::Bool(shown != "true")
            }
            (SettingsFieldKind::Enum, FormSheetAction::Step(delta)) if field.options.len() > 1 => {
                let len = field.options.len();
                let next = field
                    .options
                    .iter()
                    .position(|option| option.id == shown)
                    .map_or(if delta < 0 { len - 1 } else { 0 }, |index| {
                        (index as isize + delta).rem_euclid(len as isize) as usize
                    });
                Value::String(field.options[next].id.clone())
            }
            (SettingsFieldKind::Action, FormSheetAction::ToggleOrConfirm) if enter => {
                let action = match field.id.as_str() {
                    "model" => TuiAction::command_submit("/model"),
                    "aux-model" => TuiAction::command_submit("/aux-model"),
                    "display" => TuiAction::command_submit("/display"),
                    "status" => TuiAction::command_submit("/status"),
                    "presetDefault"
                        if self.preset_open_request.is_none() && self.default_preset.can_open() =>
                    {
                        let mut action = TuiAction::cancel();
                        action.r#type = "agent-preset-open".into();
                        action.scope = Some("default".into());
                        action.revision = self.revision;
                        action
                    }
                    _ => return None,
                };
                return Some(SettingsAction::Open(action));
            }
            _ => return None,
        };
        let scope = self.scope();
        Some(SettingsAction::Save(ConfigEdit {
            surface: ConfigSurface::Settings,
            scope: scope.into(),
            field: field.id.clone(),
            base: field.explicit(scope),
            desired,
        }))
    }

    fn handle_filter(&mut self, key: &KeyEvent) -> Option<SettingsAction> {
        if has_command_modifier(key) {
            return None;
        }
        match key.code {
            // 有关键词才清空（连同选中身份按字段 id 承接）；空查询没有可
            // 清的东西 —— 只退回列表，面板不关、选中位置不动。
            KeyCode::Esc => {
                if !self.filter.is_empty() {
                    let previous = self.selected_field_id();
                    self.filter.clear();
                    self.restore_cursor(previous.as_deref());
                }
                self.mode = SettingsMode::Browse;
                None
            }
            // 提交过滤：回 Browse 但**保留查询**（可立刻 Space/Enter 命中行）。
            KeyCode::Enter => {
                self.mode = SettingsMode::Browse;
                None
            }
            // 搜索框上下转入列表：↓ 首项、↑ 末项（Grok 通用选择器）。
            KeyCode::Up => {
                self.leave_filter(ListEdge::Last);
                None
            }
            KeyCode::Down => {
                self.leave_filter(ListEdge::First);
                None
            }
            KeyCode::Backspace => {
                self.edit_filter(|query| query.backspace());
                None
            }
            KeyCode::Delete => {
                self.edit_filter(|query| query.delete());
                None
            }
            KeyCode::Left => {
                self.filter.move_left();
                None
            }
            KeyCode::Right => {
                self.filter.move_right();
                None
            }
            KeyCode::Home => {
                self.filter.home();
                None
            }
            KeyCode::End => {
                self.filter.end();
                None
            }
            // 可打印字符入查询（含空格；Shift 的大小写字符原样入，匹配时统一
            // 折小写）。
            KeyCode::Char(c) if !c.is_control() => {
                self.edit_filter(|query| query.insert_char(c));
                None
            }
            _ => None,
        }
    }

    pub fn handle_paste(&mut self, text: &str) -> bool {
        if self.details.is_some() {
            return false;
        }
        self.filter.end();
        self.mode = SettingsMode::FilterFocused;
        let previous = self.selected_field_id();
        if !self.filter.insert_paste(text) {
            return false;
        }
        self.restore_cursor(previous.as_deref());
        true
    }

    /// 命中行单击：搜索行聚焦查询输入；字段行**只选中**，同一行 500 ms 内的
    pub(crate) fn handle_click(&mut self, row: Option<SettingsHitRow>) -> Option<SettingsAction> {
        if self.details.is_some() {
            return None;
        }
        match row? {
            SettingsHitRow::None => None,
            SettingsHitRow::Search => {
                self.cursor.cancel_pending();
                self.filter.end();
                self.mode = SettingsMode::FilterFocused;
                None
            }
            SettingsHitRow::Field(index)
            | SettingsHitRow::Cycle { field: index, .. }
            | SettingsHitRow::Toggle(index) => {
                if !self.select_row(SettingsHitRow::Field(index)) {
                    return None;
                }
                self.viewport.follow();
                self.mode = SettingsMode::Browse;
                match row {
                    Some(SettingsHitRow::Cycle { reverse, .. }) => self.activate_focused(
                        FormSheetAction::Step(if reverse { -1 } else { 1 }),
                        false,
                    ),
                    Some(SettingsHitRow::Toggle(_)) => {
                        self.activate_focused(FormSheetAction::ToggleOrConfirm, false)
                    }
                    _ if self.fields[index].kind == SettingsFieldKind::Action => {
                        self.activate_focused(FormSheetAction::ToggleOrConfirm, true)
                    }
                    _ => None,
                }
            }
            SettingsHitRow::Jump(index) => {
                if self.can_switch_page() && self.select_row(SettingsHitRow::Jump(index)) {
                    self.jump_to_result(index);
                }
                None
            }
            SettingsHitRow::Back => {
                if self.can_switch_page() {
                    self.go_back();
                }
                None
            }
        }
    }

    /// 滚轮：**只滚视口、不改选中**（夹取，不环回）。选中因此可以停在屏幕
    /// 外，第一次 Enter/双击只把它显露回来。
    pub fn handle_wheel(&mut self, delta: isize) {
        if self.details.is_some() {
            let total = self.details_entry_count();
            self.details_viewport.wheel(delta, total);
            return;
        }
        self.viewport.wheel(delta, self.row_count());
    }

    fn select_row(&mut self, row: SettingsHitRow) -> bool {
        let visible = self.visible_rows();
        if let Some(position) = visible.iter().position(|visible| *visible == row) {
            self.cursor.place(position, visible.len());
            return true;
        }
        false
    }

    /// 光标行在 `render_tracked_lines()` 输出里的索引（兼容读面；渲染层用
    /// `render_sections()` 的三段结构）。
    pub fn cursor_line(&self) -> usize {
        self.header_line_count() + self.cursor.cursor()
    }

    fn header_line_count(&self) -> usize {
        1 + usize::from(self.notice.is_some()) + usize::from(self.visible_return_page().is_some())
    }

    /// 渲染行（丢命中 id 的视图；`tui::render_settings_picker_overlay` 负责
    /// 不透明底、居中与边框标题）。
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

    /// 渲染行 + 每行的鼠标命中 id（扁平顺序；详情视图是只读层，复用同一
    /// 结构：页头 = 详情标题、列表 = 完整字段、底栏 = 返回提示）。
    pub fn render_tracked_lines(&self) -> Vec<(SettingsHitRow, Line<'static>)> {
        let sections = self.render_sections(None);
        sections
            .header
            .into_iter()
            .chain(sections.list)
            .chain(
                sections
                    .tail
                    .into_iter()
                    .map(|line| (SettingsHitRow::None, line)),
            )
            .collect()
    }

    pub fn render_sections(&self, width: Option<usize>) -> SettingsSections {
        self.view().into_sections(width)
    }

    pub(crate) fn view(&self) -> SettingsView<'_> {
        if let Some(id) = self.details.as_deref() {
            let SettingsSections {
                header,
                list,
                tail,
                cursor_line,
            } = self.render_details_sections(id);
            return SettingsView {
                header,
                list: list
                    .into_iter()
                    .map(|(hit, line)| (hit, SettingsRow::Text(line), false))
                    .collect(),
                tail,
                cursor_line,
                columns: SettingsColumns::default(),
                focused_query: None,
                list_capacity: None,
            };
        }

        let page = self.page;
        let mut fields: Vec<_> = self
            .fields
            .iter()
            .map(|field| {
                page.includes(field).then(|| SettingsFieldRow {
                    label: field.label(),
                    value: self.value_label(page, field),
                    value_width: field
                        .options
                        .iter()
                        .map(|option| display_width(localized(&option.label, &option.labels)))
                        .max()
                        .unwrap_or(0),
                    toggle: (field.kind == SettingsFieldKind::Bool)
                        .then(|| self.shown_value(page, field) == "true"),
                    cycle: field.editable()
                        && (field.kind == SettingsFieldKind::Bool
                            || (field.kind == SettingsFieldKind::Enum && field.options.len() > 1)),
                    overridden: self.overridden(field),
                    locked: field.locked,
                    editable: field.editable(),
                    opens_preset: field.id == "presetDefault"
                        && matches!(self.default_preset, DefaultPreset::Named(_)),
                })
            })
            .collect();
        let mut columns = SettingsColumns::default();
        for row in fields.iter().flatten() {
            columns.label = columns.label.max(display_width(row.label));
            columns.value = columns.value.max(row.value_width());
        }
        let mut header = Vec::new();
        if let Some(page) = self.visible_return_page() {
            header.push((
                SettingsHitRow::Back,
                muted_line(tw!(k::SETTINGS_BACK_TO_PAGE, "page" => page.label())),
            ));
        }
        header.push((SettingsHitRow::Search, self.filter_line()));
        if let Some(notice) = &self.notice {
            header.push((
                SettingsHitRow::None,
                Line::from(Span::styled(
                    notice.clone(),
                    crate::theme::warning().add_modifier(Modifier::BOLD),
                )),
            ));
        }
        // Cross-page matches scroll within the active page's result window.
        let list_capacity = Some(fields.iter().flatten().count().max(1));
        let mut list = Vec::new();
        let tail = Vec::new();
        for (position, hit) in self.visible_rows().into_iter().enumerate() {
            let selected = position == self.cursor.cursor();
            match hit {
                SettingsHitRow::Field(index) => {
                    let row = fields[index]
                        .take()
                        .expect("visible row belongs to the active page");
                    list.push((hit, SettingsRow::Field(row), selected));
                }
                SettingsHitRow::Jump(index) => {
                    if let Some(page) = self.jump_target(index) {
                        let marker = crate::selection::marker(
                            selected,
                            crate::theme::glyph(|g| &g.selection_bar),
                        );
                        let label = self.fields[index].label();
                        let line = Line::from(format!("{marker}{} · {label} ›", page.label()));
                        list.push((hit, SettingsRow::Text(line), selected));
                    }
                }
                _ => {}
            }
        }
        if list.is_empty() {
            let label = if self.fields.is_empty() {
                tr(k::SETTINGS_EMPTY)
            } else {
                tr(k::SETTINGS_EMPTY_FILTER)
            };
            list.push((
                SettingsHitRow::None,
                SettingsRow::Text(muted_line(format!("  {label}"))),
                false,
            ));
        }
        SettingsView {
            header,
            list,
            tail,
            cursor_line: self.cursor_entry_line(),
            columns,
            focused_query: self.filter_focused().then_some(&self.filter),
            list_capacity,
        }
    }

    fn overridden(&self, field: &SettingsField) -> bool {
        self.pending.field(self.scope(), &field.id).is_some()
            || if field.id == "presetDefault" {
                self.preset_identity
                    .as_ref()
                    .is_some_and(|(_, base)| !base.is_null())
            } else {
                !field.explicit(self.scope()).is_null()
            }
    }

    fn value_label(&self, page: SettingsPage, field: &SettingsField) -> String {
        if field.id == "presetDefault" {
            if self.pending_preset_id().is_some()
                && let Some(name) = &self.pending_preset_name
            {
                return name.clone();
            }
            return match &self.default_preset {
                DefaultPreset::Loading => tr(k::SETTINGS_PRESET_LOADING).into(),
                DefaultPreset::Unavailable { .. } => tr(k::SETTINGS_PRESET_UNAVAILABLE).into(),
                DefaultPreset::Named(name) => name.clone(),
            };
        }
        field.choice_label(&self.shown_value(page, field))
    }

    fn visible_return_page(&self) -> Option<SettingsPage> {
        self.can_switch_page().then(|| self.return_page()).flatten()
    }

    /// 详情视图三段（完整 label / id / 类型 / 值 / 选项表 / 锁定原因）。
    fn render_details_sections(&self, id: &str) -> SettingsSections {
        let header = vec![(
            SettingsHitRow::None,
            Line::from(Span::styled(
                tr(k::SETTINGS_DETAILS_TITLE).to_string(),
                crate::theme::panel_heading(),
            )),
        )];
        let mut list: Vec<(SettingsHitRow, Line<'static>)> = Vec::new();
        if let Some(field) = self.fields.iter().find(|field| field.id == id) {
            for (label, value) in self.detail_entries(field) {
                list.push((SettingsHitRow::None, detail_field(label, value)));
            }
        }
        SettingsSections {
            header,
            list,
            tail: vec![Line::from(Span::styled(
                self.details_footer(),
                crate::theme::muted(),
            ))],
            cursor_line: 0,
        }
    }

    /// 详情底栏：内容超出当前窗口时给真实的位置区间与滚动键；全部放下时
    /// 只提示返回（不宣称可滚）。
    fn details_footer(&self) -> String {
        let total = self.details_entry_count();
        match self.details_viewport.rows() {
            Some((start, end)) if total > end.saturating_sub(start) => tw!(
                k::SETTINGS_DETAILS_FOOTER_SCROLL,
                "start" => (start + 1).to_string(),
                "end" => end.min(total).to_string(),
                "total" => total.to_string()
            ),
            _ => tr(k::SETTINGS_DETAILS_FOOTER).to_string(),
        }
    }

    /// 详情条目（渲染与测试共用的同一份事实源；值面只读宿主载荷）。
    fn detail_entries(&self, field: &SettingsField) -> Vec<(&'static str, String)> {
        let mut entries = vec![(tr(k::SETTINGS_DETAIL_LABEL), field.label().into())];
        if field.kind == SettingsFieldKind::Action {
            entries.push((
                tr(k::SETTINGS_DETAIL_VALUE),
                self.value_label(self.page, field),
            ));
            return entries;
        }
        if let Some(value) = field.scope_values.get(self.scope()) {
            let label = field.choice_label(&value.value);
            let source = value
                .source
                .map(ValueSource::label)
                .or_else(|| value.inherited.then(|| tr(k::SETTINGS_INHERITED)));
            entries.push((
                tr(k::SETTINGS_DETAIL_SAVED_VALUE),
                source.map_or_else(|| label.clone(), |source| format!("{label} · {source}")),
            ));
        }
        let current = field.choice_label(&field.value);
        entries.push((
            tr(k::SETTINGS_DETAIL_VALUE),
            field.source.map_or_else(
                || current.clone(),
                |source| format!("{current} · {}", source.label()),
            ),
        ));
        if !field.options.is_empty() {
            entries.push((
                tr(k::SETTINGS_DETAIL_OPTIONS),
                field
                    .options
                    .iter()
                    .map(|option| localized(&option.label, &option.labels))
                    .collect::<Vec<_>>()
                    .join(" / "),
            ));
        }
        if field.locked {
            entries.push((tr(k::SETTINGS_DETAIL_LOCKED), field.lock_label()));
        } else if field.kind == SettingsFieldKind::Unsupported {
            entries.push((
                tr(k::SETTINGS_DETAIL_STATUS),
                tr(k::SETTINGS_UNSUPPORTED).into(),
            ));
        }
        let effect = match field.id.as_str() {
            "presentEnabled" => Some(k::SETTINGS_DELIVERABLES_EFFECT),
            "jobOutputThrottle" => Some(k::SETTINGS_JOB_OUTPUT_EFFECT),
            _ => None,
        };
        if let Some(effect) = effect {
            entries.push((tr(k::SETTINGS_DETAIL_EFFECT), tr(effect).into()));
        }
        entries
    }

    /// 过滤行：聚焦态带光标字符 + 键位提示；非聚焦态也常显当前查询。
    fn filter_line(&self) -> Line<'static> {
        if self.filter_focused() {
            return Line::from(Span::styled(
                tw!(k::SETTINGS_FILTER, "q" => self.filter.display()),
                crate::theme::info(),
            ));
        }
        if !self.filter.text().trim().is_empty() {
            return Line::from(Span::styled(
                tw!(k::SETTINGS_FILTER, "q" => self.filter.text()),
                crate::theme::muted(),
            ));
        }
        Line::from(Span::styled(
            tr(k::SETTINGS_FILTER_PLACEHOLDER).to_string(),
            crate::theme::muted(),
        ))
    }
}

/// Ctrl+, / Cmd+, 是面板自带的关闭键（Grok settings modal 的
/// `is_close_key`）——在模式路由**之前**截获，任何模式一键关闭；它们同时是
/// 打开键（input.rs 的 stage-2 打开臂用同一判定发官方 `/settings`）——同一个
/// 键开关。Browse 态 Esc 的关闭由模式处理。
pub fn is_close_key(key: &KeyEvent) -> bool {
    if key.code == KeyCode::F(2) {
        return true;
    }
    key.code == KeyCode::Char(',')
        && key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::SUPER)
}

/// 设置面板与快捷键速查共用的平台提示；按键判定仍同时接受 Ctrl 和 Cmd。
pub const TOGGLE_KEYS: &str = if cfg!(target_os = "macos") {
    "F2 / Cmd+,"
} else {
    "F2 / Ctrl+,"
};

/// 带命令/控制修饰的按键不进本面板的编辑语义（除关闭键外一律吞掉）。
fn has_command_modifier(key: &KeyEvent) -> bool {
    key.modifiers
        .intersects(KeyModifiers::CONTROL | KeyModifiers::SUPER | KeyModifiers::ALT)
}

fn parse_revision(obj: &serde_json::Map<String, Value>) -> Option<u32> {
    obj.get("revision")
        .and_then(|v| v.as_u64())
        .and_then(|v| u32::try_from(v).ok())
}

/// 解析有序字段表：缺 `id` / 空 `id` 的项跳过（不可寻址的行没有 apply 语义），
/// 缺 `label` 回退 id，未知 `kind` 降级为不可编辑行。
fn setting_value(value: Option<&Value>) -> String {
    match value {
        Some(Value::Bool(on)) => on.to_string(),
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => number.to_string(),
        _ => String::new(),
    }
}

fn parse_fields(obj: &serde_json::Map<String, Value>) -> Vec<SettingsField> {
    let mut fields = Vec::new();
    let Some(raw) = obj.get("fields").and_then(|v| v.as_array()) else {
        return fields;
    };
    for item in raw {
        let Some(item) = item.as_object() else {
            continue;
        };
        let Some(id) = item.get("id").and_then(|v| v.as_str()) else {
            continue;
        };
        if id.is_empty() {
            continue;
        }
        let mut options = Vec::new();
        if let Some(raw_options) = item.get("options").and_then(|v| v.as_array()) {
            for option in raw_options {
                let Some(option) = option.as_object() else {
                    continue;
                };
                let Some(option_id) = option.get("id").and_then(|v| v.as_str()) else {
                    continue;
                };
                if option_id.is_empty() {
                    continue;
                }
                options.push(SettingsOption {
                    id: option_id.to_string(),
                    labels: parse_labels(option.get("labels")),
                    label: option
                        .get("label")
                        .and_then(|v| v.as_str())
                        .unwrap_or(option_id)
                        .to_string(),
                });
            }
        }
        fields.push(SettingsField {
            id: id.to_string(),
            labels: parse_labels(item.get("labels")),
            label: item
                .get("label")
                .and_then(|v| v.as_str())
                .unwrap_or(id)
                .to_string(),
            kind: SettingsFieldKind::parse(item.get("kind").and_then(|v| v.as_str())),
            value: setting_value(item.get("value")),
            source: ValueSource::parse(item.get("source")),
            scope_values: item
                .get("scopeValues")
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
                .map(|(scope, entry)| {
                    (
                        scope.clone(),
                        ScopedValue {
                            value: setting_value(entry.get("value")),
                            explicit: entry.get("explicit").cloned().unwrap_or(Value::Null),
                            source: ValueSource::parse(entry.get("source")),
                            inherited: entry.get("inherited").and_then(Value::as_bool)
                                == Some(true),
                        },
                    )
                })
                .collect(),
            options,
            save_scope: item
                .get("saveScope")
                .and_then(Value::as_str)
                .filter(|scope| matches!(*scope, "user" | "project" | "session"))
                .map(String::from),
            locked: item
                .get("locked")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            lock_reason: item
                .get("lockReason")
                .and_then(|v| v.as_str())
                .filter(|text| !text.is_empty())
                .map(String::from),
        });
    }
    fields
}

impl SettingsFieldRow<'_> {
    fn value_suffix(&self) -> Option<&'static str> {
        if self.locked {
            Some(tr(k::SETTINGS_LOCK_MARK))
        } else {
            self.opens_preset.then_some(">")
        }
    }

    fn value_width(&self) -> usize {
        display_width(&self.value).max(self.value_width)
            + usize::from(self.cycle) * 4
            + usize::from(self.toggle.is_some()) * 2
            + self
                .value_suffix()
                .map_or(0, |suffix| 1 + display_width(suffix))
    }

    fn line(self, columns: &SettingsColumns, selected: bool) -> Line<'static> {
        let base = crate::theme::picker_label(selected);
        let marker = crate::selection::marker(selected, crate::theme::glyph(|g| &g.selection_bar));
        let label = crate::selection::pad_cell(self.label, columns.label);
        let label_style = if self.locked {
            crate::theme::muted()
        } else if self.overridden {
            crate::theme::info()
        } else {
            base
        };
        let value_style = if self.locked {
            crate::theme::warning()
        } else if self.overridden || (self.editable && selected) {
            crate::theme::info()
        } else {
            crate::theme::muted()
        };
        let suffix = self.value_suffix();
        let cycle = self.cycle && columns.value >= 6;
        let toggle = self
            .toggle
            .filter(|_| columns.value >= if cycle { 8 } else { 3 });
        let width = columns
            .value
            .saturating_sub(usize::from(cycle) * 4 + usize::from(toggle.is_some()) * 2);
        let suffix_width = suffix.map_or(0, |text| 1 + display_width(text));
        let value = if let Some(suffix) = suffix
            && suffix_width < width
        {
            format!(
                "{} {suffix}",
                crate::selection::truncate(&self.value, width - suffix_width)
            )
        } else {
            crate::selection::truncate(&self.value, width)
        };
        let mut spans = vec![
            Span::styled(marker, base),
            Span::styled(label, label_style),
            Span::styled(
                " ".repeat(COLUMN_GAP + width.saturating_sub(display_width(&value))),
                base,
            ),
        ];
        if cycle {
            spans.push(Span::styled("◂ ", crate::theme::muted()));
        }
        if let Some(on) = toggle {
            let style = if on {
                crate::theme::success()
            } else {
                crate::theme::panel_border()
            };
            spans.push(Span::styled("● ", style));
        }
        spans.push(Span::styled(value, value_style));
        if cycle {
            spans.push(Span::styled(" ▸", crate::theme::muted()));
        }
        Line::from(spans)
    }
}

fn parse_labels(value: Option<&Value>) -> Option<[String; 2]> {
    let value = value?;
    Some([
        value.get("zh")?.as_str()?.into(),
        value.get("en")?.as_str()?.into(),
    ])
}

fn localized<'a>(fallback: &'a str, labels: &'a Option<[String; 2]>) -> &'a str {
    labels.as_ref().map_or(fallback, |labels| {
        &labels[usize::from(locale() == Locale::En)]
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn payload() -> Value {
        json!({
            "fields": [
                { "id": "thinkingCollapsed", "label": "思考默认折叠", "kind": "bool", "value": true },
                { "id": "language", "label": "语言", "kind": "enum", "value": "system",
                  "options": [
                      { "id": "system", "label": "跟随系统" },
                      { "id": "zh", "label": "中文" },
                      { "id": "en", "label": "English" }
                  ] },
                { "id": "mystery", "label": "未来字段", "kind": "future", "value": "x" }
            ],
            "scopes": ["session", "project", "user"],
            "scope": "user",
            "revision": 3
        })
    }

    fn text(picker: &SettingsPicker) -> String {
        picker
            .render_lines()
            .iter()
            .map(|line| line.to_string())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn payload_parses_ordered_fields_and_scope() {
        let picker = SettingsPicker::from_payload(&payload()).expect("payload opens the panel");
        assert_eq!(picker.row_count(), 3);
        assert_eq!(
            picker.selected_field_id().as_deref(),
            Some("thinkingCollapsed")
        );
        assert_eq!(picker.revision, Some(3));
        assert_eq!(picker.scope(), "user", "scope 索引按载荷 scopes 解析");
        assert_eq!(picker.fields[0].kind, SettingsFieldKind::Bool);
        assert!(picker.fields[0].bool_value());
        assert_eq!(picker.fields[1].kind, SettingsFieldKind::Enum);
        assert_eq!(picker.fields[2].kind, SettingsFieldKind::Unsupported);
        // 载荷序 = 展示序。
        let rendered = text(&picker);
        let bool_at = rendered.find("思考默认折叠").unwrap();
        let lang_at = rendered.find("语言").unwrap();
        assert!(
            bool_at < lang_at,
            "payload order is display order: {rendered}"
        );
        // 非对象载荷不开面板；缺 fields → 空表（空状态）。
        assert!(SettingsPicker::from_payload(&json!("nope")).is_none());
        let empty = SettingsPicker::from_payload(&json!({})).unwrap();
        assert_eq!(empty.row_count(), 0);
        assert_eq!(empty.page, SettingsPage::Defaults);
        assert!(text(&empty).contains(tr(k::SETTINGS_EMPTY)));
    }

    #[test]
    fn space_and_enter_toggle_and_arrows_step_enums() {
        let mut picker = SettingsPicker::from_payload(&payload()).unwrap();
        assert!(picker.handle_key(&key(KeyCode::Right)).is_none());
        for code in [KeyCode::Char(' '), KeyCode::Enter] {
            let Some(SettingsAction::Save(edit)) = picker.handle_key(&key(code)) else {
                panic!("expected toggle");
            };
            assert_eq!(edit.field, "thinkingCollapsed");
            assert_eq!(edit.scope, "user");
            assert_eq!(edit.desired, false);
        }
        picker.handle_key(&key(KeyCode::Down));
        assert!(picker.handle_key(&key(KeyCode::Enter)).is_none());
        let Some(SettingsAction::Save(edit)) = picker.handle_key(&key(KeyCode::Right)) else {
            panic!("expected enum change");
        };
        assert_eq!(edit.field, "language");
        assert!(!picker.closed);
    }

    #[test]
    fn help_hint_only_appears_when_question_mark_opens_help() {
        let mut picker = SettingsPicker::from_payload(&payload()).unwrap();
        assert!(picker.footer().unwrap().contains('?'));
        for c in "la?".chars() {
            picker.handle_key(&key(KeyCode::Char(c)));
        }
        assert_eq!(picker.filter.text(), "la?");
        assert!(!picker.footer().unwrap().contains('?'));
        picker.handle_key(&key(KeyCode::Esc));
        assert!(picker.footer().unwrap().contains('?'));
    }

    #[test]
    fn filter_line_esc_layers_and_query_matching_is_case_insensitive() {
        let mut picker = SettingsPicker::from_payload(&payload()).unwrap();
        picker.handle_key(&key(KeyCode::Char('/')));
        assert!(picker.filter_focused());
        for c in "LANG".chars() {
            picker.handle_key(&key(KeyCode::Char(c)));
        }
        assert_eq!(picker.filter.text(), "LANG");
        assert_eq!(picker.row_count(), 1, "大小写不敏感匹配 id");
        assert_eq!(picker.selected_field_id().as_deref(), Some("language"));
        // Backspace 退格。
        picker.handle_key(&key(KeyCode::Backspace));
        assert_eq!(picker.filter.text(), "LAN");
        // Enter 提交：回 Browse，查询保留。
        picker.handle_key(&key(KeyCode::Enter));
        assert!(!picker.filter_focused());
        assert_eq!(picker.filter.text(), "LAN");
        // 非空查询的 Esc 清空并回 Browse；再 Esc 关闭。
        picker.handle_key(&key(KeyCode::Char('/')));
        picker.handle_key(&key(KeyCode::Esc));
        assert!(!picker.filter_focused());
        assert!(picker.filter.is_empty());
        assert!(!picker.closed);
        picker.handle_key(&key(KeyCode::Esc));
        assert!(picker.closed, "Browse 态 Esc 关闭面板");
    }

    #[test]
    fn escape_closes_after_emitting_an_edit() {
        let mut picker = SettingsPicker::from_payload(&payload()).unwrap();
        assert!(matches!(
            picker.handle_key(&key(KeyCode::Enter)),
            Some(SettingsAction::Save(_))
        ));
        assert!(picker.handle_key(&key(KeyCode::Esc)).is_none());
        assert!(picker.closed);
    }

    fn locked_payload() -> Value {
        json!({
            "fields": [
                { "id": "hostManaged", "label": "托管字段", "kind": "bool", "value": true,
                  "locked": true, "lockReason": "Admin Managed" },
                { "id": "hostBare", "label": "无原因锁定", "kind": "bool", "value": false,
                  "locked": true }
            ],
            "scopes": ["user"],
            "revision": 1
        })
    }

    #[test]
    fn locked_rows_show_the_value_and_status_with_the_reason_in_details() {
        let mut picker = SettingsPicker::from_payload(&locked_payload()).unwrap();
        assert_eq!(picker.row_count(), 2);
        let rendered = text(&picker);
        assert!(rendered.contains("开 [锁]"), "{rendered}");
        assert!(rendered.contains("关 [锁]"), "{rendered}");
        assert!(!rendered.contains("Admin Managed"), "{rendered}");
        assert!(!rendered.contains("宿主锁定"), "{rendered}");
        let details = KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL);
        picker.handle_key(&details);
        assert!(text(&picker).contains("Admin Managed"));
        picker.handle_key(&key(KeyCode::Esc));
        picker.handle_key(&key(KeyCode::Down));
        picker.handle_key(&details);
        assert!(text(&picker).contains("宿主锁定"));
    }

    #[test]
    fn locked_rows_stay_read_only_and_open() {
        let mut picker = SettingsPicker::from_payload(&locked_payload()).unwrap();
        assert!(picker.handle_key(&key(KeyCode::Char(' '))).is_none());
        assert!(picker.handle_key(&key(KeyCode::Right)).is_none());
        assert!(!picker.closed);
        assert!(
            picker
                .handle_click(Some(SettingsHitRow::Field(0)))
                .is_none()
        );
        assert_eq!(picker.selected_field_id().as_deref(), Some("hostManaged"));
        assert!(!picker.closed);
        assert!(picker.handle_key(&key(KeyCode::Enter)).is_none());
        assert!(!picker.closed);
    }

    #[test]
    fn close_keys_close_a_clean_panel_in_browse_and_search() {
        for focus_search in [false, true] {
            let mut picker = SettingsPicker::from_payload(&payload()).unwrap();
            if focus_search {
                picker.handle_key(&key(KeyCode::Char('/')));
            }
            picker.handle_key(&key(KeyCode::F(2)));
            assert!(picker.closed);
        }
    }

    #[test]
    fn instant_edits_leave_the_field_and_query_hit_rows_in_place() {
        let mut picker = SettingsPicker::from_payload(&payload()).unwrap();
        let hits = |picker: &SettingsPicker| {
            picker
                .render_tracked_lines()
                .into_iter()
                .map(|(hit, _)| hit)
                .collect::<Vec<_>>()
        };
        let before = hits(&picker);
        assert_eq!(
            before,
            [
                SettingsHitRow::Search,
                SettingsHitRow::Field(0),
                SettingsHitRow::Field(1),
                SettingsHitRow::Field(2)
            ]
        );
        picker.handle_key(&key(KeyCode::Down));
        assert_eq!(picker.cursor_line(), 2);
        assert!(picker.handle_key(&key(KeyCode::Right)).is_some());
        assert_eq!(hits(&picker), before);
        assert_eq!(picker.cursor_line(), 2);
    }

    #[test]
    fn project_search_keeps_local_and_other_page_hits_and_restores_the_query() {
        let mut picker = SettingsPicker::from_payload(&json!({
            "fields": [
                {"id": "language", "label": "界面语言", "kind": "enum", "value": "system",
                 "options": [{"id": "system", "label": "跟随系统"}]},
                {"id": "presentEnabled", "label": "界面展示交付文件", "kind": "bool",
                 "value": true, "saveScope": "user"},
            ],
            "revision": 3,
        }))
        .unwrap();
        picker.handle_key(&key(KeyCode::BackTab));
        assert_eq!(picker.scope(), "project");
        assert_eq!(picker.visible_rows(), [SettingsHitRow::Field(0)]);

        picker.handle_paste("界面");
        assert_eq!(
            picker.visible_rows(),
            [SettingsHitRow::Field(0), SettingsHitRow::Jump(1)]
        );
        assert!(picker.handle_key(&key(KeyCode::Enter)).is_none());
        assert_eq!(picker.selected_field_id().as_deref(), Some("language"));
        picker.handle_key(&key(KeyCode::Down));
        assert!(picker.handle_key(&key(KeyCode::Char(' '))).is_none());
        assert_eq!(picker.scope(), "project");
        picker.viewport.scroll_to(1, 2);
        picker.viewport.track(1..2);
        let viewport = picker.viewport;
        assert!(picker.handle_key(&key(KeyCode::Enter)).is_none());
        assert_eq!(picker.scope(), "user");
        assert_eq!(
            picker.selected_field_id().as_deref(),
            Some("presentEnabled")
        );
        assert!(picker.filter.is_empty());

        assert!(picker.handle_key(&key(KeyCode::Esc)).is_none());
        assert_eq!(picker.scope(), "project");
        assert_eq!(picker.filter.text(), "界面");
        assert_eq!(
            picker.selected_field_id().as_deref(),
            Some("presentEnabled")
        );
        assert_eq!(picker.viewport, viewport);
        assert!(picker.handle_click(Some(SettingsHitRow::Jump(1))).is_none());
        assert_eq!(picker.scope(), "user");
        assert!(picker.handle_click(Some(SettingsHitRow::Back)).is_none());
        assert_eq!(picker.scope(), "project");
        assert_eq!(picker.filter.text(), "界面");
    }

    #[test]
    fn project_value_and_detail_use_the_delivered_sources() {
        let mut picker = SettingsPicker::from_payload(&json!({
            "fields": [{
                "id": "language", "label": "界面语言", "kind": "enum", "value": "zh", "source": "session",
                "scopeValues": {"project": {"value": "en", "source": "user", "inherited": true}},
                "options": [{"id": "zh", "label": "中文"}, {"id": "en", "label": "English"}],
            }],
        })).unwrap();
        picker.handle_key(&key(KeyCode::BackTab));
        assert!(!text(&picker).contains(tr(k::SCOPE_INHERITED_USER)));
        picker.handle_key(&KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL));
        let details = text(&picker);
        assert!(details.contains(&format!("English · {}", SettingsPage::Defaults.label())));
        assert!(details.contains(&format!("中文 · {}", SettingsPage::Conversation.label())));
    }

    #[test]
    fn bounded_fields_align_label_and_value_and_fill_the_cursor_row() {
        let picker = SettingsPicker::from_payload(&payload()).unwrap();
        let sections = picker.render_sections(Some(60));
        let rows: Vec<Line<'static>> = sections.list.into_iter().map(|(_, line)| line).collect();
        assert!(!rows.is_empty());
        for row in &rows {
            assert!(row.width() <= 60, "row fits the panel: {row:?}");
        }
        assert_eq!(rows[0].width(), 60, "focused field fills the width");
        assert_eq!(rows[0].style.bg, Some(crate::theme::selection_row_bg()));
        let controls = |row: &Line<'_>| {
            let text = row.to_string();
            let arrow = |glyph| display_width(&text[..text.find(glyph).expect("cycle arrow")]);
            (arrow('◂'), arrow('▸'))
        };
        let (bool_start, bool_end) = controls(&rows[0]);
        let (enum_start, enum_end) = controls(&rows[1]);
        assert_eq!(bool_end, 59);
        assert_eq!(bool_end, enum_end, "right edges align");
        assert_ne!(bool_start, enum_start, "each value keeps its own width");
    }

    #[test]
    fn locked_row_keeps_its_readable_selection_at_common_widths() {
        let picker = SettingsPicker::from_payload(&locked_payload()).unwrap();
        for width in [60usize, 80] {
            let sections = picker.render_sections(Some(width));
            let rows: Vec<Line<'static>> =
                sections.list.into_iter().map(|(_, line)| line).collect();
            let locked = &rows[0];
            let text = locked.to_string();
            assert!(
                text.contains("开 [锁]"),
                "both value and lock status are visible: {text:?}"
            );
            assert!(!text.contains('…'), "no unnecessary truncation: {text:?}");
            assert_eq!(locked.width(), width, "focused locked row fills the width");
            assert_eq!(
                locked.style.bg,
                Some(crate::theme::selection_row_bg()),
                "locked focused row uses the shared focus fill"
            );
            for span in &locked.spans {
                if let Some(fg) = span.style.fg {
                    assert!(
                        crate::theme::is_selection_foreground(fg),
                        "locked selected foreground resolves readable: {span:?}"
                    );
                }
            }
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

    fn open(count: usize) -> SettingsPicker {
        let fields: Vec<Value> = (0..count)
            .map(|index| {
                if index == 0 {
                    json!({ "id": "toggle", "label": "开关项", "kind": "bool", "value": false })
                } else {
                    json!({
                        "id": format!("field-{index}"),
                        "label": format!("设置 {index:02}"),
                        "kind": "enum",
                        "value": "a",
                        "options": [
                            { "id": "a", "label": "选项 A" },
                            { "id": "b", "label": "选项 B" },
                        ],
                    })
                }
            })
            .collect();
        SettingsPicker::from_payload(&json!({
            "fields": fields,
            "scopes": ["session", "project", "user"],
            "scope": "user",
            "revision": 7,
        }))
        .expect("payload opens")
    }

    #[test]
    fn filter_esc_with_an_empty_query_only_returns_to_the_list() {
        let mut picker = open(4);
        picker.handle_key(&key(KeyCode::Char('/')));
        assert!(picker.filter_focused());
        assert!(picker.handle_key(&key(KeyCode::Esc)).is_none());
        assert!(!picker.filter_focused());
        assert!(!picker.closed, "空词 Esc 只返回列表，不关面板");
        // 有关键词：一次 Esc 清空并返回（选中按字段身份承接）。
        picker.handle_key(&key(KeyCode::Char('/')));
        picker.handle_key(&key(KeyCode::Char('3')));
        assert_eq!(picker.selected_field_id().as_deref(), Some("field-3"));
        assert!(picker.handle_key(&key(KeyCode::Esc)).is_none());
        assert!(picker.filter.is_empty());
        assert_eq!(
            picker.selected_field_id().as_deref(),
            Some("field-3"),
            "原选中字段仍在完整表里 → 保留身份"
        );
    }

    #[test]
    fn filter_up_down_moves_into_the_list_with_first_and_last_rows() {
        let mut picker = open(5);
        picker.handle_key(&key(KeyCode::Char('/')));
        picker.handle_key(&key(KeyCode::Char('4')));
        // ↓ 到首项、↑ 到末项（Grok 通用选择器），退出输入焦点。
        picker.handle_key(&key(KeyCode::Down));
        assert!(!picker.filter_focused());
        assert_eq!(picker.cursor.cursor(), 0);
        picker.handle_key(&key(KeyCode::Char('/')));
        picker.handle_key(&key(KeyCode::Up));
        assert!(!picker.filter_focused());
        assert_eq!(picker.cursor.cursor(), picker.row_count() - 1);
        assert_eq!(picker.filter.text(), "4", "查询词保留");
    }

    #[test]
    fn click_the_search_row_focuses_the_query() {
        let mut picker = open(3);
        assert!(picker.handle_click(Some(SettingsHitRow::Search)).is_none());
        assert!(picker.filter_focused());
        assert!(picker.handle_click(Some(SettingsHitRow::None)).is_none());
    }

    #[test]
    fn clicking_the_row_selects_and_the_arrow_emits_an_edit() {
        let mut picker = open(4);
        for _ in 0..2 {
            assert!(
                picker
                    .handle_click(Some(SettingsHitRow::Field(1)))
                    .is_none()
            );
        }
        assert!(picker.handle_key(&key(KeyCode::Enter)).is_none());
        assert!(
            picker
                .handle_click(Some(SettingsHitRow::Cycle {
                    field: 1,
                    reverse: false
                }))
                .is_some()
        );
        assert!(picker.handle_key(&key(KeyCode::Enter)).is_none());
    }

    #[test]
    fn wheel_scrolls_only_and_enter_reveals_before_toggling() {
        let mut picker = open(20);
        picker.viewport.track(0..6);
        picker.handle_wheel(6);
        picker.viewport.track(6..12);
        assert_eq!(picker.cursor.cursor(), 0);
        assert!(picker.handle_key(&key(KeyCode::Enter)).is_none());
        assert!(picker.viewport.following());
        assert!(picker.handle_key(&key(KeyCode::Enter)).is_some());
    }

    #[test]
    fn paste_lands_on_the_search_line_and_read_only_layers_swallow_it() {
        let mut picker = open(4);
        // 括号粘贴：控制字符/换行被剔除、聚焦搜索行、原查询为空。
        assert!(picker.handle_paste("field\n-3\t"));
        assert!(picker.filter_focused());
        assert_eq!(picker.filter.text(), "field-3");
        assert_eq!(picker.selected_field_id().as_deref(), Some("field-3"));
        // 详情视图：只读层零消费，查询不变（也不上溢）。
        picker.handle_key(&key(KeyCode::Esc));
        picker.filter.clear();
        picker.restore_cursor(None);
        picker.handle_key(&KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL));
        assert!(picker.details.is_some());
        assert!(!picker.handle_paste("x"));
        assert!(picker.filter.is_empty());
    }

    #[test]
    fn details_open_at_the_top_scroll_and_restore_the_list_window_on_close() {
        let mut picker = open(20);
        // 列表先被滚轮拆开（窗口不跟随、停在别处）。
        picker.cursor.place(8, 20);
        picker.viewport.wheel(5, 20);
        let saved = picker.viewport;
        picker.handle_key(&KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL));
        assert_eq!(picker.details.as_deref(), Some("field-8"));
        assert_eq!(picker.details_viewport.anchor(), 0, "首次打开从正文起点");
        assert!(!picker.details_viewport.following());
        // ↑/↓ 与翻页移动阅读窗口；选中不动。
        picker.handle_key(&key(KeyCode::Down));
        assert_eq!(picker.details_viewport.anchor(), 1);
        picker.handle_key(&key(KeyCode::End));
        assert!(picker.details_viewport.anchor() > 0);
        picker.handle_key(&key(KeyCode::Home));
        assert_eq!(picker.details_viewport.anchor(), 0);
        assert_eq!(picker.cursor.cursor(), 8, "详情滚动不改列表选中");
        // 关闭详情：原列表窗口/选中位置原样恢复。
        picker.handle_key(&key(KeyCode::Esc));
        assert!(picker.details.is_none());
        assert_eq!(picker.viewport, saved);
        assert_eq!(picker.cursor.cursor(), 8);
    }

    #[test]
    fn details_show_the_full_field_and_the_lock_reason() {
        let mut picker = SettingsPicker::from_payload(&json!({
            "fields": [
                { "id": "hostManaged", "label": "一个很长很长的托管字段名", "kind": "bool",
                  "value": true, "locked": true, "lockReason": "Admin Managed by the host" }
            ],
            "scopes": ["user"],
            "revision": 1,
        }))
        .unwrap();
        picker.handle_key(&KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL));
        assert_eq!(picker.details.as_deref(), Some("hostManaged"));
        let text = picker
            .render_lines()
            .iter()
            .map(|line| line.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains(tr(k::SETTINGS_DETAILS_TITLE)), "{text}");
        assert!(text.contains("一个很长很长的托管字段名"), "{text}");
        assert!(
            text.contains("Admin Managed by the host"),
            "锁定原因完整可读: {text}"
        );
        assert!(picker.handle_key(&key(KeyCode::Enter)).is_none());
        assert!(picker.details.is_some());
        assert!(picker.handle_key(&key(KeyCode::Esc)).is_none());
        assert!(picker.details.is_none());
        assert!(!picker.closed);
    }
}
