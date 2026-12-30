//! Statusline / composer 模型信息的悬停命中与底部提示栏摘要。
//!
//! 布局给 ratcn 提供可见字段，摘要文本由状态快照和预设派生。

use std::ops::Range;

use ratatui::layout::Rect;

use crate::i18n::{k, tr, tw};
use crate::status::{StatusSnapshot, format_duration, format_human, num_u64};

/// Statusline 的三个固定展示组（与 `/statusline` 目录分组一致）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusGroup {
    Session,
    Progress,
    Usage,
}

impl StatusGroup {
    fn label(self) -> &'static str {
        match self {
            StatusGroup::Session => tr(k::HOVER_SESSION),
            StatusGroup::Progress => tr(k::HOVER_PROGRESS),
            StatusGroup::Usage => tr(k::HOVER_USAGE),
        }
    }
}

/// 可悬停的呈现项：Statusline 某个数据项所属组，或 composer 底边状态项
/// （权限、非默认 Preset、模型/推理强度、ctx 等）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusHoverKind {
    Group(StatusGroup),
    ModelInfo,
    Permission,
    Preset,
    Context,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StatusSlot {
    Statusline,
    ComposerFooter,
}

/// The same item can occupy both slots. The returned field carries the
/// rectangle of the particular occurrence that ratcn hit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct VisibleStatusField {
    pub rect: Rect,
    pub slot: StatusSlot,
    pub kind: StatusHoverKind,
    pub item: &'static str,
}

impl VisibleStatusField {
    pub(crate) fn target(self) -> StatusHoverTarget {
        StatusHoverTarget {
            kind: self.kind,
            item: Some(self.item),
        }
    }
}

/// 组摘要类型和目录条目身份。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatusHoverTarget {
    pub kind: StatusHoverKind,
    pub item: Option<&'static str>,
}

/// 状态目录条目 → 展示组。未知/未来条目归会话组，保持可悬停而非静默。
pub fn item_group(id: &str) -> StatusGroup {
    match id {
        "turns" | "steps" | "turnElapsed" | "runningTasks" | "llmTime" | "toolTime" | "avgTTFT"
        | "tokPerSec" | "activity" | "queueBadge" => StatusGroup::Progress,
        "context" | "cacheHit" | "inputTokens" | "outputTokens" | "deepseekBalance" => {
            StatusGroup::Usage
        }
        _ => StatusGroup::Session,
    }
}

/// 一个真实显示数据项的悬停摘要类型。Statusline 的 `model` 项与 composer
/// 底边模型信息描述同一份快照事实（model/provider/effort），共用模型摘要
/// 与 `/model` 入口；其余数据项仍按所属组给组摘要（含 `/statusline` 配置
/// 入口）。未知/未来条目沿用组摘要。
pub fn hover_kind_for_item(item: &str, group: StatusGroup) -> StatusHoverKind {
    match item {
        "model" | "reasoningEffort" => StatusHoverKind::ModelInfo,
        "permissionSandbox" => StatusHoverKind::Permission,
        "context" => StatusHoverKind::Context,
        "agentPreset" => StatusHoverKind::Preset,
        _ => StatusHoverKind::Group(group),
    }
}

/// 单行摘要（未截断；渲染处按终端宽折行/截断）。
pub fn summary(kind: StatusHoverKind, snapshot: Option<&StatusSnapshot>) -> Option<String> {
    summary_for_target(StatusHoverTarget { kind, item: None }, snapshot, None)
}

/// 带当前工具套餐名的悬浮气泡摘要（缺值省略，绝不伪造）。
pub(crate) fn summary_for_target(
    target: StatusHoverTarget,
    snapshot: Option<&StatusSnapshot>,
    preset_name: Option<&str>,
) -> Option<String> {
    let StatusHoverTarget { kind, item } = target;
    let values = snapshot.map(|s| &s.values);
    let text = |key: &str| -> Option<String> {
        values
            .and_then(|m| m.get(key))
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(String::from)
    };
    let number = |key: &str| -> Option<u64> { values.and_then(|m| m.get(key)).and_then(num_u64) };
    let mut rows: Vec<String> = Vec::new();
    let push_kv = |rows: &mut Vec<String>, label: &str, value: String| {
        rows.push(format!("{label}  {value}"));
    };
    let mut hint: Option<String> = None;

    match kind {
        StatusHoverKind::ModelInfo => {
            if let Some(model) = text("model") {
                let mut val = model;
                if let Some(effort) = text("reasoningEffort") {
                    val.push_str(&format!(" ({effort})"));
                }
                push_kv(&mut rows, "模型", val);
            }
            if let Some(provider) = text("provider") {
                push_kv(&mut rows, "供应商", provider);
            }
            if let Some(name) = preset_name {
                push_kv(&mut rows, "预设", name.to_string());
            }
            hint = Some(tr(k::HOVER_MODEL_SWITCH).to_string());
        }
        StatusHoverKind::Permission => {
            if let Some(perm) = text("permission").or_else(|| text("permissionSandbox")) {
                push_kv(&mut rows, "权限", perm);
            }
            if let Some(sandbox) = text("permissionSandbox")
                && text("permission").as_deref() != Some(sandbox.as_str())
            {
                push_kv(&mut rows, "沙箱", sandbox);
            }
            hint = Some("/permission · Shift+Tab".to_string());
        }
        StatusHoverKind::Preset => {
            if let Some(name) = preset_name.filter(|s| !s.is_empty()) {
                push_kv(&mut rows, "预设", name.to_string());
            }
            hint = Some("/preset".to_string());
        }
        StatusHoverKind::Context => {
            if let Some(pct) = number("contextPct") {
                let mut val = format!("{pct}%");
                if let (Some(used), Some(max)) = (number("contextUsed"), number("contextMax")) {
                    val.push_str(&format!(" ({}/{})", format_human(used), format_human(max)));
                }
                push_kv(&mut rows, "上下文", val);
            }
            hint = Some(tr(k::HOVER_USAGE_DETAIL).to_string());
        }
        StatusHoverKind::Group(StatusGroup::Session) => {
            if let Some(name) = text("sessionName") {
                push_kv(&mut rows, "会话", name);
            } else if let Some(id) = text("sessionId") {
                push_kv(&mut rows, "会话", id);
            }
            if let Some(workdir) = text("workdir") {
                let mut dir = workdir;
                if let Some(branch) = text("gitBranch") {
                    dir.push_str(&format!(" ({branch})"));
                }
                push_kv(&mut rows, "目录", dir);
            }
            if let Some(model) = text("model") {
                let mut val = model;
                if let Some(effort) = text("reasoningEffort") {
                    val.push_str(&format!(" ({effort})"));
                }
                push_kv(&mut rows, "模型", val);
            }
            hint = Some(tr(k::HOVER_STATUSLINE_CONFIG).to_string());
        }
        StatusHoverKind::Group(StatusGroup::Progress) => {
            let mut row1 = Vec::new();
            if let Some(speed) = values
                .and_then(|m| m.get("tokPerSec"))
                .and_then(|v| crate::status::format_status_value("tokPerSec", v))
            {
                row1.push(speed);
            }
            if let Some(turns) = number("turns") {
                row1.push(tr(k::STATUS_TURNS).replace("{n}", &turns.to_string()));
            }
            if let Some(steps) = number("steps") {
                row1.push(tr(k::STATUS_STEPS).replace("{n}", &steps.to_string()));
            }
            if !row1.is_empty() {
                rows.push(row1.join("   "));
            }
            let mut row2 = Vec::new();
            if let Some(ms) = number("llmTimeMs") {
                row2.push(tw!(k::HOVER_PROGRESS_LLM, "d" => format_duration(ms)));
            }
            if let Some(ms) = number("toolTimeMs") {
                row2.push(tw!(k::HOVER_PROGRESS_TOOLS, "d" => format_duration(ms)));
            }
            if !row2.is_empty() {
                rows.push(row2.join("   "));
            }
            hint = Some(tr(k::HOVER_USAGE_DETAIL).to_string());
        }
        StatusHoverKind::Group(StatusGroup::Usage) => {
            let mut row1 = Vec::new();
            if let Some(pct) = number("contextPct") {
                row1.push(tw!(k::HOVER_USAGE_CONTEXT, "pct" => pct));
            }
            if let Some(pct) = number("cacheHitPct") {
                row1.push(tw!(k::HOVER_USAGE_CACHE, "pct" => pct));
            }
            if !row1.is_empty() {
                rows.push(row1.join("   "));
            }
            let mut row2 = Vec::new();
            if let Some(n) = number("inputTokens") {
                row2.push(tw!(k::HOVER_USAGE_INPUT, "n" => format_human(n)));
            }
            if let Some(n) = number("outputTokens") {
                row2.push(tw!(k::HOVER_USAGE_OUTPUT, "n" => format_human(n)));
            }
            if let Some(balance) = text("deepseekBalance") {
                row2.push(balance);
            }
            if !row2.is_empty() {
                rows.push(row2.join("   "));
            }
            hint = Some(tr(k::HOVER_USAGE_DETAIL).to_string());
        }
    }
    if rows.is_empty() && hint.is_none() {
        None
    } else {
        let mut out = vec![kind_group_label(kind).to_string()];
        out.extend(rows);
        if let Some(hint) = hint {
            out.push(hint);
        }
        Some(out.join("\n"))
    }
}

fn kind_group_label(kind: StatusHoverKind) -> &'static str {
    match kind {
        StatusHoverKind::ModelInfo => "模型",
        StatusHoverKind::Permission => "权限",
        StatusHoverKind::Preset => "预设",
        StatusHoverKind::Context => StatusGroup::Usage.label(),
        StatusHoverKind::Group(group) => group.label(),
    }
}

/// Statusline 行内一个数据项的命中区（显示列范围，左闭右开）+ 稳定 id + 组。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusLineHit {
    pub range: Range<usize>,
    pub item: &'static str,
    pub group: StatusGroup,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snap(values: serde_json::Value) -> StatusSnapshot {
        StatusSnapshot {
            revision: 1,
            as_of_seq: 1,
            values: values.as_object().cloned().unwrap_or_default(),
        }
    }

    #[test]
    fn model_summary_uses_only_real_provider_and_effort() {
        let full = snap(serde_json::json!({
            "model": "demo-3.0-flash",
            "provider": "demo",
            "reasoningEffort": "high"
        }));
        let text = summary(StatusHoverKind::ModelInfo, Some(&full)).unwrap();
        assert!(text.contains("demo-3.0-flash"));
        assert!(text.contains("demo"));
        assert!(text.contains("high"));
        assert!(text.contains("/model"));
        let bare = snap(serde_json::json!({ "model": "m" }));
        let text = summary(StatusHoverKind::ModelInfo, Some(&bare)).unwrap();
        assert!(
            !text.contains("provider"),
            "unreported provider not invented: {text}"
        );
        assert!(
            !text.contains("推理"),
            "unreported effort not invented: {text}"
        );
        assert!(text.contains("/model"));
    }

    #[test]
    fn item_groups_match_the_status_catalog() {
        assert_eq!(item_group("gitBranch"), StatusGroup::Session);
        assert_eq!(item_group("avgTTFT"), StatusGroup::Progress);
        assert_eq!(item_group("context"), StatusGroup::Usage);
        assert_eq!(item_group("inputTokens"), StatusGroup::Usage);
    }

    #[test]
    fn model_item_uses_the_model_summary_and_other_items_keep_group_summaries() {
        assert_eq!(
            hover_kind_for_item("model", StatusGroup::Session),
            StatusHoverKind::ModelInfo
        );
        assert_eq!(
            hover_kind_for_item("reasoningEffort", StatusGroup::Session),
            StatusHoverKind::ModelInfo,
        );
        assert_eq!(
            hover_kind_for_item("context", StatusGroup::Usage),
            StatusHoverKind::Context,
        );
        for (item, group) in [
            ("provider", StatusGroup::Session),
            ("gitBranch", StatusGroup::Session),
            ("turns", StatusGroup::Progress),
        ] {
            assert_eq!(
                hover_kind_for_item(item, group),
                StatusHoverKind::Group(group),
                "{item} 仍按目录组给摘要"
            );
        }
    }

    #[test]
    fn summary_omits_missing_metrics_but_still_names_its_group() {
        let empty = snap(serde_json::json!({}));
        let text = summary(StatusHoverKind::Group(StatusGroup::Progress), Some(&empty)).unwrap();
        assert!(text.starts_with(tr(k::HOVER_PROGRESS)));
        assert!(!text.contains("0"));
        assert!(text.contains("/usage"));
    }
}
