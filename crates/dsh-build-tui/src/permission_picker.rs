//! `/permission` 预设选择器 —— 权限预设就地浮层状态机
//! （`dto::kind::PERMISSION_PICKER` 控制事件，payload 形状见 `dto::kind` 注释；
//! 实施合同见
//! `docs/Reference/accounts.md`）。
//!
//! 纯状态 + 键盘驱动，与 `config_picker` / `model_picker` 同款浮层化 diff
//! 路径：打开/关闭零 scrollback 写入，timeline 上下文在面板四周保持可见。
//! preset 的 label/description/sandbox/approval 全部来自 DSH 载荷，Rust 不
//! 硬编码任何 preset 名单；非危险确认复用既有 `command-submit` action
//! （line = `/permission <preset>`）由官方命令写入 `permission/preset` /
//! `sandbox/mode` / `approval/policy` 并保留 command ——没有专用
//! permission action。将导致 `danger-full-access` 的选项且非当前值时需第二
//! 次 Enter 明确确认（取消不产生命令）—— 第二 Enter emit
//! `permission-confirm`（武装 token：值 + catalog 代际 + 武装时刻环可见
//! current）送 TS 复验，TS 现读宿主活面通过后才提交官方命令；Rust 侧保留
//! 本地代际快筛作第一道门。
//! options 为空时打开的是「当前组合不提供权限控制」提示面板（Esc 关闭）。

#[cfg(test)]
use crossterm::event::KeyCode;
use crossterm::event::{KeyEvent, KeyModifiers};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use serde_json::Value;

use crate::dto::TuiAction;
use crate::i18n::{k, tr};
use crate::list_input::step_selection;
use crate::render::primitives::{muted_line, section_heading};
use crate::tui::sheet_controller::{ListSheetAction, ListSheetController};

/// 危险 sandbox 标识（`PermOption.sandbox == "danger-full-access"` 的选项
/// 需要二次确认）。
pub const DANGER_SANDBOX: &str = "danger-full-access";

/// 预设值 → 中文显示名的映射表。permission-presets 官方
/// 面在本仓不可读（宿主侧插件），官方未提供中文资源 → 本地映射；未命中回退
/// 官方 `name`/原始 value（永不编造）。官方英文原文仍保留在命令 与
/// `command_result` 的细节回显里，这里只包装提示条主文案。
pub fn preset_zh_label(value: &str, official_name: &str) -> String {
    // en 态官方名优先（DSH 数据不译）——但官方名就是
    // 裸键名（`auto` 的官方形状，宿主 spec 无 name）时不作数，回退本地 en 列
    // （与 TS `permissionPresetDisplayName` 同一优先级，两侧不再漂移）；
    // 未命中回退官方 name / 原始 value，永不编造。
    if crate::i18n::locale() == crate::i18n::Locale::En
        && !official_name.is_empty()
        && official_name != value
    {
        return official_name.to_string();
    }
    let zh = match value {
        "read-only" => tr(k::PERM_PRESET_READ_ONLY),
        "workspace-write" => tr(k::PERM_PRESET_WORKSPACE_WRITE),
        "danger-full-access" => tr(k::PERM_PRESET_DANGER),
        "custom" => tr(k::PERM_PRESET_CUSTOM),
        // `auto` 独立文案 —— 宿主 autoAdmit 集成（experimental
        // per-call），绝不呈现为「始终批准」。官方 spec 无 name，
        // 不补键则 zh 态原样漏出裸键名。
        "auto" => tr(k::PERM_PRESET_AUTO),
        _ => "",
    };
    if !zh.is_empty() {
        return zh.to_string();
    }
    if official_name.is_empty() {
        value.to_string()
    } else {
        official_name.to_string()
    }
}

/// 一个权限预设选项（来自 TS 的 `permission_picker` 载荷）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermOption {
    pub value: String,
    pub name: String,
    pub description: Option<String>,
    pub sandbox: Option<String>,
    pub approval: Option<String>,
    /// 可否作为切换目标。derived not-a-preset 的 `custom` 当前值仅展示
    /// （DSH 官方 selectFor 语义：可显示为当前值，但永不是 switch target）；
    /// 光标移动跳过它，Enter 不 emit 命令。缺省 `true`。
    pub selectable: bool,
}

/// `/permission` 预设选择器状态机（拍平单面板）。
///
/// 打开时键盘优先路由到它（`tui` 侧路由），渲染为 frame 内浮层
/// （`config_picker` 同款不透明底 + ROUNDED 边框）：`handle_key` 返回
/// `Some(action)` = emit `command-submit` 并关闭；`closed == true` 表示本次
/// 按键后应被移除（emit 与否由返回值决定）。Esc 任意位置一键关闭、不 emit。
#[derive(Debug, Clone)]
pub struct PermissionPicker {
    pub options: Vec<PermOption>,
    /// 当前 effective preset value（渲染标记「（当前）」用）。
    pub current_value: Option<String>,
    /// 宿主 catalog 的 `defaultPreset`（渲染标记「（默认）」
    /// 用；载荷缺省 = None，不标记）。
    pub default_value: Option<String>,
    /// `sandbox == danger-full-access` 的选项 value 列表（二次确认门）。
    pub dangerous: Vec<String>,
    /// 光标（`options` 索引）。
    pub cursor: usize,
    /// 危险选项待确认标记：第一个 Enter 只置位并渲染确认提示，第二个
    /// Enter 才 emit 命令。
    pub confirm_danger: bool,
    /// `payload.revision`（catalog 代际 —— 确认门的「确认瞬间重验」以它
    /// 对照权限环的最新代纪；旧字段语义是原样持有，现升级为门判依据）。
    pub revision: u32,
    /// Esc 关闭标记：true 表示本次按键后 picker 应被移除。
    pub closed: bool,
}

impl PermissionPicker {
    /// 从 TS 的 `permission_picker` 控制事件 payload 解析。options 允许为
    /// 空（渲染「当前组合不提供权限控制」提示，Esc 关闭）；仅当载荷完全
    /// 非对象时返回 `None`（不开 picker，不崩溃）。
    pub fn from_payload(payload: &Value) -> Option<Self> {
        payload.as_object()?;
        let (options, current_value) = parse_options_and_current(payload);
        let revision = payload
            .get("revision")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u32;
        let dangerous = dangerous_values(&options);
        // 光标落在当前 preset（若有）上。
        let cursor = current_value
            .as_deref()
            .and_then(|c| options.iter().position(|o| o.value == c))
            .unwrap_or(0);
        Some(Self {
            options,
            current_value,
            default_value: payload
                .get("defaultPreset")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(String::from),
            dangerous,
            cursor,
            confirm_danger: false,
            revision,
            closed: false,
        })
    }

    /// 从权限环打开「危险确认面」——Shift+Tab 循环
    /// 到达 danger-full-access 时不盲扫应用，而是把既有 `/permission` 浮层
    /// （枚举/危险确认面）打开在该危险选项上，复用既有双 Enter 确认（第一
    /// Enter 武装提示、第二 Enter 才 emit 官方命令；Esc 取消不 emit）。
    /// `revision` 携带环的 catalog 代际 —— 确认门的过期判定对环路径
    /// 同样成立（0 会让确认被误判过期）。
    pub fn open_danger_confirm(
        options: Vec<PermOption>,
        current_value: Option<String>,
        cursor: usize,
        revision: u32,
    ) -> Self {
        let dangerous = dangerous_values(&options);
        Self {
            options,
            current_value,
            default_value: None,
            dangerous,
            cursor,
            confirm_danger: false,
            revision,
            closed: false,
        }
    }

    /// 按最新目录数据（权限环）就地刷新确认
    /// 面 —— 列表换新、**代际与默认标记完整跟进**（只换 options/current
    /// 会让二次尝试永久过期）、解除武装、光标夹取。用于「确认瞬间重验」发现
    /// catalog/selection 已漂移时：确认失效并回到列表（不 emit）。
    pub fn refresh_from(
        &mut self,
        options: Vec<PermOption>,
        current_value: Option<String>,
        revision: u32,
        default_value: Option<String>,
    ) {
        self.options = options;
        self.current_value = current_value;
        self.default_value = default_value;
        self.revision = revision;
        self.dangerous = dangerous_values(&self.options);
        self.confirm_danger = false;
        if self.options.is_empty() {
            self.cursor = 0;
        } else {
            self.cursor = self.cursor.min(self.options.len() - 1);
        }
    }

    /// 处理一个按键。返回 `Some(action)` = 确认 emit 且置 closed；Esc 关闭
    /// 不 emit。危险确认的第二 Enter 不再直接 emit 官方
    /// 命令 —— 返回 `permission-confirm` action（武装 token：值 + 确认面
    /// 构建时的 catalog 代际 + 武装时刻的环可见 current）送 TS 复验；TS
    /// 现读宿主活面重验后才提交官方 `/permission <preset>`。非危险行仍是
    /// `command-submit`（无门）。
    pub fn handle_key(&mut self, key: &KeyEvent) -> Option<TuiAction> {
        if key.modifiers != KeyModifiers::NONE {
            return None;
        }
        let rows = self.options.len();
        match ListSheetController::handle_key(key, false) {
            ListSheetAction::Move(direction) if rows > 1 => {
                // 武装态绑定的是光标行 —— 任何光标移动即
                // 解除武装回普通态。否则武装后 ↑/↓ 移到另一行（含另一个危险
                // 行），第二 Enter 落在光标行可绕开该行的确认。
                self.confirm_danger = false;
                self.cursor = step_selection(self.cursor, direction, rows, |row| {
                    self.options[row].selectable
                });
            }
            ListSheetAction::Confirm if rows > 0 => {
                if let Some(option) = self.options.get(self.cursor) {
                    if !option.selectable {
                        // `custom`（derived not-a-preset 当前值）不是切换
                        // 目标：Enter 不 emit 任何命令（写入只走官方
                        // /permission 路径，没有第二套权限系统）。
                        return None;
                    }
                    let value = option.value.clone();
                    if self.confirm_danger {
                        // 危险选项的第二 Enter：确认 —— 送 TS 复验
                        //（permission-confirm），由 TS 在提交官方命令前现读
                        // catalog()/current(session) 重验（XF-C 起：现读值
                        // 对照武装时刻的环可见 current，事件外漂移也
                        // fail-closed）。本地置位复位 + 关闭照旧（复验拒绝
                        // 时 TS 重推列表）。
                        self.confirm_danger = false;
                        self.closed = true;
                        return Some(TuiAction::permission_confirm(
                            value,
                            self.revision,
                            self.current_value.clone(),
                        ));
                    }
                    if self.dangerous.contains(&value)
                        && Some(value.as_str()) != self.current_value.as_deref()
                    {
                        // 危险且非当前：第一 Enter 只进入确认等待，不发命令。
                        self.confirm_danger = true;
                        return None;
                    }
                    self.closed = true;
                    return Some(TuiAction::command_submit(format!("/permission {value}")));
                }
            }
            ListSheetAction::Back => {
                self.closed = true;
                self.confirm_danger = false;
            }
            _ => {}
        }
        None
    }

    /// 渲染为浮层面板内容行（测试可直接断言；`tui` 侧浮层渲染负责不透明底、
    /// 居中与边框标题，同 `config_picker::render_lines` 约定）。
    pub fn render_lines(&self) -> Vec<Line<'static>> {
        self.render_lines_width(usize::MAX)
    }

    /// Width-aware form used by the overlay: name and status are stable
    /// blank-separated columns, the description absorbs the remaining width,
    /// and the focused row is filled edge to edge (foreground hierarchy —
    /// danger yellow, current/default labels, muted description — survives).
    fn highlights_danger(&self) -> bool {
        self.options
            .get(self.cursor)
            .is_some_and(|option| self.dangerous.contains(&option.value))
    }

    pub(crate) fn footer_rows(&self, width: usize) -> usize {
        if self.confirm_danger {
            self.danger_confirm_lines(width).len()
        } else {
            1 + usize::from(self.highlights_danger())
        }
    }

    fn danger_confirm_lines(&self, width: usize) -> Vec<Line<'static>> {
        let style = crate::theme::warning().add_modifier(Modifier::BOLD);
        let full = tr(k::PERM_DANGER_CONFIRM);
        if width >= 56 {
            return crate::tui::wrap_line(&Line::from(Span::styled(full, style)), width);
        }
        let compact = tr(k::PERM_DANGER_CONFIRM_COMPACT);
        let text = if crate::selection::display_width(compact) <= width {
            compact
        } else {
            "Enter · Esc"
        };
        vec![Line::from(Span::styled(
            crate::selection::truncate(text, width),
            style,
        ))]
    }

    pub fn render_lines_width(&self, width: usize) -> Vec<Line<'static>> {
        let mut out: Vec<Line<'static>> = Vec::new();
        out.push(section_heading(tr(k::PERM_PICKER_TITLE)));
        if self.options.is_empty() {
            out.push(Line::from(Span::styled(
                tr(k::PERM_PICKER_EMPTY),
                crate::theme::muted(),
            )));
            return out;
        }
        let name_max = self
            .options
            .iter()
            .map(|option| {
                crate::selection::display_width(&preset_zh_label(&option.value, &option.name))
            })
            .max()
            .unwrap_or(0);
        let statuses: Vec<String> = self
            .options
            .iter()
            .map(|option| {
                let mut status = String::new();
                if self.current_value.as_deref() == Some(option.value.as_str()) {
                    status.push_str(tr(k::COMMON_CURRENT));
                }
                if self.default_value.as_deref() == Some(option.value.as_str()) {
                    status.push_str(tr(k::PERM_DEFAULT_MARK));
                }
                if self.dangerous.contains(&option.value) {
                    status.push('!');
                }
                status
            })
            .collect();
        let status_max = statuses
            .iter()
            .map(|status| crate::selection::display_width(status))
            .max()
            .unwrap_or(0);
        let has_description = self
            .options
            .iter()
            .any(|option| option.description.is_some());
        let mut desired = vec![name_max.max(1)];
        let mut mins = vec![4];
        if status_max > 0 {
            desired.push(status_max);
            mins.push(2);
        }
        let inner_width =
            (width != usize::MAX).then(|| width.saturating_sub(crate::selection::MARKER_GUTTER));
        let (fixed, desc_w) = crate::selection::fixed_and_flex(
            inner_width,
            &desired,
            &mins,
            crate::selection::COLUMN_GAP,
            has_description,
            4,
        );
        let name_w = fixed[0];
        let status_w = fixed.get(1).copied().unwrap_or(0);
        let bounded = width != usize::MAX;
        for (idx, option) in self.options.iter().enumerate() {
            let cursor_here = idx == self.cursor;
            let is_current = self.current_value.as_deref() == Some(option.value.as_str());
            let is_default = self.default_value.as_deref() == Some(option.value.as_str());
            let is_danger = self.dangerous.contains(&option.value);
            let name_fg = if is_danger {
                if cursor_here {
                    crate::theme::palette().warning
                } else {
                    crate::theme::palette().text_primary
                }
            } else if cursor_here {
                crate::theme::palette().accent_info
            } else {
                crate::theme::palette().text_primary
            };
            let base = Style::default().fg(name_fg);
            let mut spans = vec![Span::styled(
                crate::selection::marker(cursor_here, crate::theme::glyph(|g| &g.selection_bar)),
                base,
            )];
            spans.push(Span::styled(
                crate::selection::pad_cell(&preset_zh_label(&option.value, &option.name), name_w),
                base,
            ));
            if status_w > 0 {
                spans.push(Span::styled(" ".repeat(crate::selection::COLUMN_GAP), base));
                if status_w >= crate::selection::display_width(&statuses[idx]) {
                    let mut status_used = 0usize;
                    if is_current {
                        let current = tr(k::COMMON_CURRENT);
                        status_used += crate::selection::display_width(current);
                        spans.push(Span::styled(current.to_string(), crate::theme::success()));
                    }
                    if is_default {
                        let default = tr(k::PERM_DEFAULT_MARK);
                        status_used += crate::selection::display_width(default);
                        spans.push(Span::styled(default.to_string(), crate::theme::muted()));
                    }
                    if is_danger {
                        status_used += 1;
                        spans.push(Span::styled("!", crate::theme::warning()));
                    }
                    if status_used < status_w {
                        spans.push(Span::styled(" ".repeat(status_w - status_used), base));
                    }
                } else {
                    // The badge column is narrower than this row's badges:
                    // truncate the whole cell to its exact budget instead of
                    // letting `（当前）（默认）⚠` push the row past the panel.
                    let status_text = if is_danger { "!" } else { &statuses[idx] };
                    spans.push(Span::styled(
                        crate::selection::pad_cell(status_text, status_w),
                        Style::default().fg(if is_danger {
                            crate::theme::palette().warning
                        } else {
                            crate::theme::palette().accent_success
                        }),
                    ));
                }
            }
            if desc_w >= 2
                && let Some(description) = &option.description
                && !description.is_empty()
            {
                spans.push(Span::styled(" ".repeat(crate::selection::COLUMN_GAP), base));
                spans.push(Span::styled(
                    if bounded {
                        crate::selection::truncate(description, desc_w)
                    } else {
                        description.clone()
                    },
                    crate::theme::muted(),
                ));
            }
            let line = Line::from(spans);
            out.push(if cursor_here {
                crate::selection::selected(line, width)
            } else {
                line
            });
        }
        if self.confirm_danger {
            out.extend(self.danger_confirm_lines(width));
        } else {
            out.push(muted_line(tr(k::PERM_PICKER_FOOTER)));
            if self.highlights_danger() {
                let note = tr(k::PERM_DANGER_IMPACT);
                let note = if width == usize::MAX {
                    note.to_string()
                } else {
                    crate::selection::truncate(note, width.max(1))
                };
                out.push(Line::from(Span::styled(note, crate::theme::warning())));
            }
        }
        out
    }
}

/// `permission_picker` / `permission_presets` 共用载荷解析：`(options,
/// currentValue)`。options 缺失/非数组按空处理（ring 场景 = 环不可用）。
fn parse_options_and_current(payload: &Value) -> (Vec<PermOption>, Option<String>) {
    let mut options = Vec::new();
    if let Some(raw) = payload.get("options").and_then(|v| v.as_array()) {
        for item in raw {
            let Some(item) = item.as_object() else {
                continue;
            };
            let Some(value) = item.get("value").and_then(|v| v.as_str()) else {
                continue;
            };
            let name = item
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or(value)
                .to_string();
            let description = item
                .get("description")
                .and_then(|v| v.as_str())
                .map(String::from);
            let sandbox = item
                .get("sandbox")
                .and_then(|v| v.as_str())
                .map(String::from);
            let approval = item
                .get("approval")
                .and_then(|v| v.as_str())
                .map(String::from);
            let selectable = item
                .get("selectable")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            options.push(PermOption {
                value: value.to_string(),
                name,
                description,
                sandbox,
                approval,
                selectable,
            });
        }
    }
    let current_value = payload
        .get("currentValue")
        .and_then(|v| v.as_str())
        .map(String::from);
    (options, current_value)
}

/// `sandbox == danger-full-access` 的选项 value 列表（二次确认门）。
fn dangerous_values(options: &[PermOption]) -> Vec<String> {
    options
        .iter()
        .filter(|o| o.sandbox.as_deref() == Some(DANGER_SANDBOX))
        .map(|o| o.value.clone())
        .collect()
}

/// Shift+Tab 权限模式循环环。数据面 = TS 运行时从
/// 官方 `permissionPresets` 进程级 **catalog()** 折出的 `permission_presets`
/// 控制事件（与 picker 载荷同形； 含 live `auto`、条件性预设按 catalog
/// 在场/缺席两态；跳 custom；危险预设保留在环内但**不盲扫**——循环到达它时
/// 打开既有浮层的双 Enter 危险确认面）。应用仍走官方
/// `command-submit /permission <preset>` 通道（保 command，无第二套
/// 权限系统）。TS 在 `permission-presets/catalog-changed` 时整环重推，
/// `revision`（catalog 代际）随之推进 —— 环的下一轮停靠点与确认门即时正确。
#[derive(Debug, Clone, Default)]
pub struct PermissionRing {
    pub options: Vec<PermOption>,
    /// 当前 effective preset value（循环起点/渲染基准）。
    pub current_value: Option<String>,
    /// 载荷 `revision`（catalog 代际；危险确认门与徽标刷新的时间基准）。
    pub revision: u32,
    /// 载荷 `defaultPreset`（确认面失效刷新时完整跟进，
    /// 「（默认）」标记不丢）。
    pub default_value: Option<String>,
}

impl PermissionRing {
    /// 从 `permission_presets` 控制事件 payload 解析（与 picker 同形）。
    pub fn from_payload(payload: &Value) -> Option<Self> {
        payload.as_object()?;
        let (options, current_value) = parse_options_and_current(payload);
        let revision = payload
            .get("revision")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u32;
        let default_value = payload
            .get("defaultPreset")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(String::from);
        Some(Self {
            options,
            current_value,
            revision,
            default_value,
        })
    }

    /// 环是否可用（至少一个可切换目标）。
    pub fn cycle_available(&self) -> bool {
        self.options.iter().any(|o| o.selectable)
    }

    fn is_dangerous(&self, value: &str) -> bool {
        dangerous_values(&self.options).iter().any(|v| v == value)
    }

    /// 循环的下一步：从当前 value 出发找下一个可选选项（跳过 non-selectable
    /// 的 `custom`，环绕）。返回 `Some((index, option))`；环空/全不可选时
    /// `None`。不修改任何状态——应用/确认由调用方决定。
    pub fn next_target(&self) -> Option<(usize, &PermOption)> {
        let rows = self.options.len();
        if rows == 0 || !self.cycle_available() {
            return None;
        }
        let start = self
            .current_value
            .as_deref()
            .and_then(|c| self.options.iter().position(|o| o.value == c))
            .unwrap_or(0);
        let mut pos = start;
        for _ in 0..rows {
            pos = (pos + 1) % rows;
            if self.options[pos].selectable {
                return Some((pos, &self.options[pos]));
            }
        }
        None
    }

    /// 循环步进的呈现决定：普通目标 = 就地应用（调用方 emit 官方命令 +
    /// banner）；危险目标 = 打开双 Enter 确认面（绝不直接 emit）。返回值
    /// 全量 owned（调用方零借用负担）。
    pub fn step(&mut self) -> Option<PermissionCycleStep> {
        let (index, value, name) = {
            let (index, option) = self.next_target()?;
            (index, option.value.clone(), option.name.clone())
        };
        if self.is_dangerous(&value) {
            return Some(PermissionCycleStep::DangerConfirm { index });
        }
        // 乐观推进 current：连续 Shift+Tab 沿环前进；TS 的官方回推随后幂等
        // 校正（失败时官方 command_result 递 ✗，环 current 由下一次
        // permission_presets 推送还原）。
        self.current_value = Some(value.clone());
        Some(PermissionCycleStep::Apply { value, name })
    }
}

/// 一次 Shift+Tab 循环步进的呈现决定。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermissionCycleStep {
    /// 普通预设：调用方 emit 官方 `/permission <value>` 命令 + 即时 banner。
    Apply {
        value: String,
        /// 官方预设名（zh 回退用）。
        name: String,
    },
    /// 危险预设：调用方打开既有浮层（双 Enter 确认面），光标落在该行。
    DangerConfirm {
        /// 危险选项在 `options` 里的索引（确认面光标位置）。
        index: usize,
    },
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
            "revision": 7,
            "currentValue": "workspace",
            "options": [
                { "value": "read-only", "name": "Read-only",
                  "description": "只读访问", "sandbox": "read-only",
                  "approval": "never" },
                { "value": "workspace", "name": "Workspace",
                  "description": "工作区读写", "sandbox": "workspace-write",
                  "approval": "standard" },
                { "value": "yolo", "name": "Yolo",
                  "description": "全权限", "sandbox": "danger-full-access",
                  "approval": "never" }
            ]
        })
    }

    #[test]
    fn parses_payload_and_marks_danger() {
        let p = PermissionPicker::from_payload(&payload()).unwrap();
        assert_eq!(p.options.len(), 3);
        assert_eq!(p.current_value.as_deref(), Some("workspace"));
        assert_eq!(p.dangerous, vec!["yolo".to_string()]);
        assert_eq!(p.revision, 7);
        assert_eq!(p.cursor, 1, "光标应落在当前 preset 上");
        assert!(!p.confirm_danger);
        assert!(!p.closed);
    }

    #[test]
    fn empty_options_still_open_with_notice() {
        let p = PermissionPicker::from_payload(&json!({ "revision": 1 })).unwrap();
        assert!(p.options.is_empty());
        let lines: Vec<String> = p.render_lines().iter().map(|l| l.to_string()).collect();
        assert!(
            lines.iter().any(|l| l.contains("当前组合不提供权限控制")),
            "empty picker 应显示提示行: {lines:?}"
        );
    }

    #[test]
    fn non_danger_enter_submits_and_closes() {
        let mut p = PermissionPicker::from_payload(&payload()).unwrap();
        p.cursor = 0;
        let action = p.handle_key(&key(KeyCode::Enter));
        let action = action.expect("非危险选项 Enter 应直接 emit");
        assert_eq!(action.r#type, "command-submit");
        assert_eq!(action.line.as_deref(), Some("/permission read-only"));
        assert!(p.closed);
        assert!(!p.confirm_danger);
    }

    #[test]
    fn danger_enter_waits_then_confirms() {
        let mut p = PermissionPicker::from_payload(&payload()).unwrap();
        p.cursor = 2;
        // 第一 Enter：进入确认等待，不 emit、不关闭。
        assert!(p.handle_key(&key(KeyCode::Enter)).is_none());
        assert!(p.confirm_danger);
        assert!(!p.closed);
        // Esc 取消：关闭、复位确认，不 emit。
        assert!(p.handle_key(&key(KeyCode::Esc)).is_none());
        assert!(p.closed);
        assert!(!p.confirm_danger);
    }

    #[test]
    fn danger_second_enter_confirms_and_closes() {
        let mut p = PermissionPicker::from_payload(&payload()).unwrap();
        p.cursor = 2;
        assert!(p.handle_key(&key(KeyCode::Enter)).is_none());
        let action = p
            .handle_key(&key(KeyCode::Enter))
            .expect("第二 Enter 应 emit 确认命令");
        // 第二 Enter 送 TS 复验（permission-confirm），
        // 官方命令由 TS 复验通过后提交。
        assert_eq!(action.r#type, "permission-confirm");
        assert_eq!(action.preset.as_deref(), Some("yolo"));
        assert_eq!(
            action.revision,
            Some(7),
            "武装 token 携带确认面构建时的 catalog 代际"
        );
        assert_eq!(
            action.armed_current.as_deref(),
            Some("workspace"),
            "武装 token 携带武装时刻的环可见 current（XF-C）"
        );
        assert!(p.closed);
        assert!(!p.confirm_danger);
    }

    #[test]
    fn danger_current_value_skips_confirmation() {
        let payload = json!({
            "revision": 1,
            "currentValue": "yolo",
            "options": [
                { "value": "yolo", "name": "Yolo",
                  "sandbox": "danger-full-access" }
            ]
        });
        let mut p = PermissionPicker::from_payload(&payload).unwrap();
        assert_eq!(p.cursor, 0);
        let action = p.handle_key(&key(KeyCode::Enter));
        // 已是当前值：无需二次确认，直接 emit。
        let action = action.expect("当前危险值 Enter 应直接 emit");
        assert_eq!(action.line.as_deref(), Some("/permission yolo"));
        assert!(p.closed);
    }

    #[test]
    fn esc_closes_without_emit_and_resets_confirmation() {
        let mut p = PermissionPicker::from_payload(&payload()).unwrap();
        p.cursor = 2;
        p.handle_key(&key(KeyCode::Enter));
        assert!(p.confirm_danger);
        assert!(p.handle_key(&key(KeyCode::Esc)).is_none());
        assert!(p.closed);
        assert!(!p.confirm_danger);
    }

    #[test]
    fn cursor_stops_at_both_ends_and_single_option_has_no_navigation() {
        let mut p = PermissionPicker::from_payload(&payload()).unwrap();
        p.cursor = 0;
        p.handle_key(&key(KeyCode::Up));
        assert_eq!(p.cursor, 0, "首项再上移停住（不环回末项）");
        p.cursor = 2;
        p.handle_key(&key(KeyCode::Down));
        assert_eq!(p.cursor, 2, "末项再下移停住（不环回首项）");
        // 到端后反方向立即移动：不是“再按一次才动”。
        p.handle_key(&key(KeyCode::Up));
        assert_eq!(p.cursor, 1, "末项按上立即到前一项");
        let mut single = PermissionPicker::from_payload(&json!({ "options": [
                { "value": "a", "name": "A" }
            ] }))
        .unwrap();
        single.handle_key(&key(KeyCode::Down));
        assert_eq!(single.cursor, 0, "单行列表不应移动光标");
    }

    /// derived not-a-preset 当前值 `custom`：展示可选（可被光标停驻、带
    /// 「（当前）」标记），但永不是切换目标（DSH 官方 selectFor 语义）。
    fn custom_payload() -> Value {
        json!({
            "revision": 3,
            "currentValue": "custom",
            "options": [
                { "value": "workspace", "name": "Workspace",
                  "sandbox": "workspace-write" },
                { "value": "custom", "name": "Custom",
                  "description": "Current sandbox and approval settings do not match a preset.",
                  "selectable": false },
                { "value": "yolo", "name": "Yolo",
                  "sandbox": "danger-full-access" }
            ]
        })
    }

    #[test]
    fn custom_current_value_is_display_only_enter_is_noop() {
        let mut p = PermissionPicker::from_payload(&custom_payload()).unwrap();
        assert_eq!(p.options[1].selectable, false, "custom 行不可选");
        assert!(p.options[0].selectable && p.options[2].selectable);
        assert_eq!(p.cursor, 1, "光标应停驻在 custom 当前值上展示");
        // Enter 在 custom 上：不 emit、不关闭、不动确认状态。
        assert!(p.handle_key(&key(KeyCode::Enter)).is_none());
        assert!(!p.closed);
        assert!(!p.confirm_danger);
    }

    #[test]
    fn cursor_skips_non_selectable_rows_without_wrapping() {
        let mut p = PermissionPicker::from_payload(&custom_payload()).unwrap();
        // cursor 停在 custom（idx 1）。Down 应跳过它落在 yolo（idx 2）。
        p.handle_key(&key(KeyCode::Down));
        assert_eq!(p.cursor, 2, "Down 从 custom 跳过不可选行");
        // 末项再 Down 停住，不环回 workspace。
        p.handle_key(&key(KeyCode::Down));
        assert_eq!(p.cursor, 2, "末项再 Down 停住（不环回）");
        // Up 从 yolo 跳过 custom 落到 workspace（idx 0）。
        p.handle_key(&key(KeyCode::Up));
        assert_eq!(p.cursor, 0, "Up 跳过 custom 落回 workspace");
        // 首项再 Up 停住。
        p.handle_key(&key(KeyCode::Up));
        assert_eq!(p.cursor, 0, "首项再 Up 停住（不环回）");
    }

    #[test]
    fn all_unselectable_rows_keep_the_cursor_in_place() {
        let payload = json!({
            "revision": 1,
            "options": [
                { "value": "a", "name": "A", "selectable": false },
                { "value": "b", "name": "B", "selectable": false }
            ]
        });
        let mut p = PermissionPicker::from_payload(&payload).unwrap();
        assert_eq!(p.cursor, 0);
        p.handle_key(&key(KeyCode::Down));
        assert_eq!(p.cursor, 0, "全不可选时原地");
        p.handle_key(&key(KeyCode::Up));
        assert_eq!(p.cursor, 0, "全不可选时反向也原地");
    }

    #[test]
    fn selectable_defaults_to_true_when_absent() {
        let p = PermissionPicker::from_payload(&payload()).unwrap();
        assert!(
            p.options.iter().all(|o| o.selectable),
            "缺省 selectable 必须为 true（既有载荷不改变行为）"
        );
    }

    #[test]
    fn renders_current_mark_and_danger_warning() {
        let p = PermissionPicker::from_payload(&payload()).unwrap();
        let lines: Vec<String> = p.render_lines().iter().map(|l| l.to_string()).collect();
        assert!(
            lines
                .iter()
                .any(|l| l.contains("Workspace") && l.contains("（当前）")),
            "当前值应标记: {lines:?}"
        );
        assert!(
            lines.iter().any(|l| l.contains("Yolo") && l.contains('!')),
            "危险选项应带 !: {lines:?}"
        );
        assert!(lines.last().is_some_and(|l| l.contains("Esc 关闭")));
    }


    fn ring_payload() -> Value {
        json!({
            "revision": 9,
            "currentValue": "read-only",
            "options": [
                { "value": "read-only", "name": "Read-only",
                  "sandbox": "read-only" },
                { "value": "workspace-write", "name": "Workspace Write",
                  "sandbox": "workspace-write" },
                { "value": "danger-full-access", "name": "Danger",
                  "sandbox": "danger-full-access" }
            ]
        })
    }

    #[test]
    fn ring_parses_and_cycles_through_presets() {
        let mut ring = PermissionRing::from_payload(&ring_payload()).unwrap();
        assert_eq!(ring.current_value.as_deref(), Some("read-only"));
        // read-only → workspace-write：普通步进 = 就地应用。
        match ring.step() {
            Some(PermissionCycleStep::Apply { value, .. }) => {
                assert_eq!(value, "workspace-write");
            }
            other => panic!("普通预设应为 Apply，得 {other:?}"),
        }
        assert_eq!(
            ring.current_value.as_deref(),
            Some("workspace-write"),
            "乐观推进 current（官方回推随后校正）"
        );
    }

    #[test]
    fn ring_wraps_and_danger_requires_confirm_face() {
        let mut ring = PermissionRing::from_payload(&ring_payload()).unwrap();
        ring.current_value = Some("danger-full-access".into());
        // danger → read-only（环绕）。
        match ring.step() {
            Some(PermissionCycleStep::Apply { value, .. }) => assert_eq!(value, "read-only"),
            other => panic!("环绕步进应为 Apply，得 {other:?}"),
        }
        // read-only → workspace-write → danger：危险步进只给确认面索引，不 emit。
        ring.step();
        match ring.step() {
            Some(PermissionCycleStep::DangerConfirm { index }) => {
                assert_eq!(index, 2, "确认面光标应落在 danger 行");
            }
            other => panic!("危险预设应为 DangerConfirm，得 {other:?}"),
        }
        // 危险步进不推进 current（未应用任何东西）。
        assert_eq!(
            ring.current_value.as_deref(),
            Some("workspace-write"),
            "危险到达不是应用，current 不动"
        );
    }

    #[test]
    fn ring_skips_custom_and_handles_empty() {
        let mut ring = PermissionRing::from_payload(&custom_payload()).unwrap();
        ring.current_value = Some("workspace".into());
        match ring.step() {
            Some(PermissionCycleStep::DangerConfirm { index }) => {
                assert_eq!(index, 2, "custom（不可选）被跳过，直达危险行");
            }
            other => panic!("得 {other:?}"),
        }
        // 空环 / 全不可选环不可用。
        let mut empty = PermissionRing::from_payload(&json!({ "options": [] })).unwrap();
        assert!(empty.step().is_none());
        let mut all_custom = PermissionRing::from_payload(&json!({ "options": [
                { "value": "custom", "name": "Custom", "selectable": false }
            ] }))
        .unwrap();
        assert!(!all_custom.cycle_available());
        assert!(all_custom.step().is_none());
    }

    #[test]
    fn danger_confirm_face_reuses_double_enter_and_official_channel() {
        let (options, current) = parse_options_and_current(&ring_payload());
        // 环打开的确认面携带环的 catalog 代际（过期判定的前提）。
        let mut face = PermissionPicker::open_danger_confirm(options, current, 2, 9);
        assert_eq!(face.revision, 9);
        // 第一 Enter：武装确认（既有面），不 emit。
        assert!(face.handle_key(&key(KeyCode::Enter)).is_none());
        assert!(face.confirm_danger);
        // 第二 Enter：武装 token（值 + 代际）送 TS 复验；
        // 官方命令通道由 TS 复验通过后提交（无第二套权限系统）。
        let action = face
            .handle_key(&key(KeyCode::Enter))
            .expect("第二 Enter emit");
        assert_eq!(action.r#type, "permission-confirm");
        assert_eq!(action.preset.as_deref(), Some("danger-full-access"));
        assert_eq!(action.revision, Some(9));
        assert_eq!(
            action.armed_current.as_deref(),
            Some("read-only"),
            "环打开的确认面 token 带环的 current（XF-C）"
        );
    }


    #[test]
    fn cursor_move_disarms_and_second_enter_hits_the_new_row_gate() {
        let mut p = PermissionPicker::from_payload(&payload()).unwrap();
        // 在危险行 yolo（idx 2）武装。
        p.cursor = 2;
        assert!(p.handle_key(&key(KeyCode::Enter)).is_none());
        assert!(p.confirm_danger, "第一 Enter 武装");
        // ↑ 移到 workspace（idx 1，非危险）：武装必须解除。
        p.handle_key(&key(KeyCode::Up));
        assert_eq!(p.cursor, 1);
        assert!(!p.confirm_danger, "光标移动解除武装（回普通态）");
        // 此刻 Enter 落在 workspace：非危险行 = 直接 emit（不经危险门）。
        let action = p
            .handle_key(&key(KeyCode::Enter))
            .expect("非危险行直接 emit");
        assert_eq!(action.r#type, "command-submit");
        assert_eq!(action.line.as_deref(), Some("/permission workspace"));

        // 关键洞：武装在危险行 A，↑/↓ 移到另一个危险行 B —— 第二 Enter 不得
        // 绕开 B 自己的确认。两段危险载荷验证：B 行 Enter 只武装，第二 Enter
        // 才送复验。
        let two_danger = json!({
            "revision": 7,
            "currentValue": "workspace",
            "options": [
                { "value": "workspace", "name": "Workspace",
                  "sandbox": "workspace-write" },
                { "value": "danger-a", "name": "Danger A",
                  "sandbox": "danger-full-access" },
                { "value": "danger-b", "name": "Danger B",
                  "sandbox": "danger-full-access" }
            ]
        });
        let mut q = PermissionPicker::from_payload(&two_danger).unwrap();
        q.cursor = 1;
        assert!(q.handle_key(&key(KeyCode::Enter)).is_none());
        assert!(q.confirm_danger);
        q.handle_key(&key(KeyCode::Down));
        assert_eq!(q.cursor, 2, "Down moves to the next danger row");
        assert!(!q.confirm_danger, "移动解除武装");
        // 末项再 Down 停住（不环回 workspace），仍解除武装。
        q.handle_key(&key(KeyCode::Down));
        assert_eq!(q.cursor, 2, "末项再 Down 停住");
        assert!(!q.confirm_danger);
        // 重新武装后第二 Enter 送复验。
        assert!(q.handle_key(&key(KeyCode::Enter)).is_none());
        assert!(q.confirm_danger);
        let action = q
            .handle_key(&key(KeyCode::Enter))
            .expect("重新武装后的第二 Enter 送复验");
        assert_eq!(action.r#type, "permission-confirm");
        assert_eq!(action.preset.as_deref(), Some("danger-b"));
    }

    #[test]
    fn zh_label_maps_known_presets_and_falls_back() {
        assert_eq!(preset_zh_label("read-only", "Read-only"), "只读");
        assert_eq!(
            preset_zh_label("workspace-write", "Workspace"),
            "工作区读写"
        );
        assert_eq!(preset_zh_label("danger-full-access", "Danger"), "完全访问");
        assert_eq!(preset_zh_label("custom", "Custom"), "自定义");
        // auto 独立文案 —— 宿主 autoAdmit 集成，绝不呈现为
        // 「始终批准」；官方 spec 无 name（裸键名漏出的病灶）。
        assert_eq!(preset_zh_label("auto", "auto"), "自动审查");
        assert_ne!(preset_zh_label("auto", "auto"), "始终批准");
        assert_eq!(
            preset_zh_label("org-enterprise", "Enterprise"),
            "Enterprise",
            "未映射预设回退官方名，不编造"
        );
        // en 态优先级与 TS `permissionPresetDisplayName`
        // 对齐 —— 官方名优先，但官方名就是裸键名（`auto` 的官方形状）时
        // 回退本地 en 列，两侧不再漂移。
        crate::i18n::set_locale(crate::i18n::Locale::En);
        assert_eq!(preset_zh_label("auto", "auto"), "Auto review");
        assert_eq!(
            preset_zh_label("workspace-write", "Workspace Write"),
            "Workspace Write"
        );
        assert_eq!(
            preset_zh_label("org-enterprise", "Enterprise"),
            "Enterprise"
        );
        crate::i18n::set_locale(crate::i18n::Locale::Zh);
        assert_eq!(preset_zh_label("auto", "auto"), "自动审查", "恢复 zh");
    }


    #[test]
    fn ring_parses_catalog_revision_and_picker_parses_default_preset() {
        let ring = PermissionRing::from_payload(&ring_payload()).unwrap();
        assert_eq!(ring.revision, 9, "环载荷的 catalog 代际");
        assert_eq!(ring.current_value.as_deref(), Some("read-only"));
        assert_eq!(ring.default_value, None, "载荷无 defaultPreset → 无标记");
        let mut payload = ring_payload();
        payload["defaultPreset"] = json!("workspace-write");
        let picker = PermissionPicker::from_payload(&payload).unwrap();
        assert_eq!(
            picker.default_value.as_deref(),
            Some("workspace-write"),
            "defaultPreset 供默认标记"
        );
        // 环同样解析 defaultPreset（确认面失效刷新时完整跟进）。
        let ring_with_default = PermissionRing::from_payload(&payload).unwrap();
        assert_eq!(
            ring_with_default.default_value.as_deref(),
            Some("workspace-write")
        );
        // 缺省载荷无标记。
        let bare = PermissionPicker::from_payload(&json!({ "options": [] })).unwrap();
        assert_eq!(bare.default_value, None);
    }

    #[test]
    fn picker_renders_localized_names_and_default_mark() {
        let mut payload = ring_payload();
        payload["defaultPreset"] = json!("read-only");
        let p = PermissionPicker::from_payload(&payload).unwrap();
        let lines: Vec<String> = p.render_lines().iter().map(|l| l.to_string()).collect();
        assert!(
            lines
                .iter()
                .any(|l| l.contains("只读") && l.contains("（默认）")),
            "默认项标记 + 本地化行名（与环 banner、徽标三处统一）: {lines:?}"
        );
        assert!(
            lines.iter().any(|l| l.contains("工作区读写")),
            "行名经映射表折算（载荷名是官方英文）"
        );
    }

    #[test]
    fn refresh_from_replaces_full_payload_disarms_and_clamps_cursor() {
        let mut p = PermissionPicker::from_payload(&ring_payload()).unwrap();
        p.cursor = 2;
        p.handle_key(&key(KeyCode::Enter));
        assert!(p.confirm_danger);
        // 目录热变化：workspace-write 行消失，当前值漂到 read-only，
        // 代际推进到 12、默认标记换成 read-only。
        let refreshed = json!({
            "revision": 12,
            "currentValue": "read-only",
            "defaultPreset": "read-only",
            "options": [
                { "value": "read-only", "name": "Read-only", "sandbox": "read-only" },
                { "value": "custom", "name": "Custom", "selectable": false }
            ]
        });
        let (options, current) = parse_options_and_current(&refreshed);
        p.refresh_from(options, current, 12, Some("read-only".into()));
        assert!(!p.confirm_danger, "刷新解除武装（回到列表）");
        assert_eq!(p.options.len(), 2);
        assert_eq!(p.dangerous.len(), 0, "危险集按新目录重折");
        assert_eq!(p.cursor, 1, "光标夹取到新列表内");
        // 代际与默认标记完整跟进 —— 漏更 revision 会让
        // 二次尝试被永久判过期。
        assert_eq!(p.revision, 12, "refresh 同步代际（M2）");
        assert_eq!(
            p.default_value.as_deref(),
            Some("read-only"),
            "refresh 同步 defaultPreset（M2）"
        );
        // 空列表不 panic。
        p.refresh_from(Vec::new(), None, 13, None);
        assert_eq!(p.cursor, 0);
        assert!(p.options.is_empty());
        assert_eq!(p.revision, 13);
    }

    /// 过期 → 完整刷新 → **重新武装 → 成功确认**——刷新后
    /// 面板代际跟上环，二次尝试不再被永久判过期。
    #[test]
    fn stale_confirm_refresh_then_rearm_confirms_with_fresh_revision() {
        let mut p = PermissionPicker::from_payload(&ring_payload()).unwrap();
        p.cursor = 2;
        p.handle_key(&key(KeyCode::Enter));
        assert!(p.confirm_danger);
        // 目录热变化（danger 行仍在列，仅代际/当前值推进）→ 失效刷新。
        let refreshed = json!({
            "revision": 12,
            "currentValue": "workspace-write",
            "options": [
                { "value": "read-only", "name": "Read-only", "sandbox": "read-only" },
                { "value": "workspace-write", "name": "Workspace Write",
                  "sandbox": "workspace-write" },
                { "value": "danger-full-access", "name": "Danger",
                  "sandbox": "danger-full-access" }
            ]
        });
        let (options, current) = parse_options_and_current(&refreshed);
        p.refresh_from(options, current, 12, None);
        assert!(!p.confirm_danger);
        assert_eq!(
            p.cursor, 2,
            "光标原位夹取（仍在三行列表内，恰为 danger 行）"
        );
        // 二次尝试：光标已在 danger 行，重新武装 → 第二 Enter 送 TS 复验，
        // token 带的是**刷新后**的代际 12（不是旧的 9/7）。
        assert!(p.handle_key(&key(KeyCode::Enter)).is_none(), "重新武装");
        let action = p
            .handle_key(&key(KeyCode::Enter))
            .expect("刷新后的确认放行");
        assert_eq!(action.r#type, "permission-confirm");
        assert_eq!(action.preset.as_deref(), Some("danger-full-access"));
        assert_eq!(action.revision, Some(12), "token = 刷新后的最新代际");
        assert_eq!(
            action.armed_current.as_deref(),
            Some("workspace-write"),
            "token = 刷新后的环可见 current（XF-C）"
        );
    }

    #[test]
    fn bounded_rows_fill_the_selected_row_and_keep_the_marker() {
        let p = PermissionPicker::from_payload(&payload()).unwrap();
        let lines = p.render_lines_width(60);
        for line in &lines {
            assert!(line.width() <= 60, "row fits the panel: {line:?}");
        }
        let selected = &lines[1 + p.cursor];
        assert!(selected.to_string().trim_start().starts_with('▎'));
        assert_eq!(selected.width(), 60);
        assert_eq!(
            selected.style.bg,
            Some(crate::theme::selection_row_bg()),
            "selected row is a full-width focus band"
        );
        assert_eq!(lines[1 + ((p.cursor + 1) % p.options.len())].style.bg, None);
    }
    #[test]
    fn highlighted_danger_explains_impact_before_enter() {
        let mut picker = PermissionPicker::from_payload(&payload()).unwrap();
        assert!(
            !picker
                .render_lines_width(56)
                .iter()
                .any(|line| line.to_string().contains(tr(k::PERM_DANGER_IMPACT)))
        );
        assert!(picker.handle_key(&key(KeyCode::Down)).is_none());
        assert_eq!(
            picker.render_lines_width(56).last().unwrap().to_string(),
            tr(k::PERM_DANGER_IMPACT)
        );
        assert!(!picker.confirm_danger);
    }

    #[test]
    fn narrow_panels_budget_status_badges_and_keep_the_confirm_visible() {
        let mut p = PermissionPicker::from_payload(&payload()).unwrap();
        p.cursor = 2;
        assert!(p.handle_key(&key(KeyCode::Enter)).is_none());
        assert!(p.confirm_danger, "first Enter arms the danger row");
        let danger_idx = p
            .options
            .iter()
            .position(|option| p.dangerous.contains(&option.value))
            .expect("danger option");
        for width in [24usize, 28, 32, 36, 39, 60, 80] {
            let lines = p.render_lines_width(width);
            for (index, line) in lines.iter().enumerate() {
                if index >= 1 && index < 1 + p.options.len() {
                    assert!(
                        line.width() <= width,
                        "width {width}: option row {index} overflows: {line:?}"
                    );
                }
            }
            let danger = &lines[1 + danger_idx];
            assert!(
                danger.to_string().contains('!'),
                "width {width}: safety badge survives the narrow column: {danger:?}"
            );
            let confirm = lines.last().expect("confirm footer");
            assert!(
                confirm.width() <= width,
                "width {width}: confirm footer overflows: {confirm:?}"
            );
            let confirmation = &lines[lines.len() - p.footer_rows(width)..];
            let text: String = confirmation.iter().map(ToString::to_string).collect();
            assert!(
                text.contains("Enter") && text.contains("Esc"),
                "width {width}: confirm footer stays actionable: {text:?}"
            );
            if width >= 60 {
                let expected = tr(k::PERM_DANGER_CONFIRM);
                assert_eq!(text.replace(' ', ""), expected.replace(' ', ""));
            }
        }
    }
}
