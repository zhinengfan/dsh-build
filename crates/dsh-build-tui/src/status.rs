//! Agent status, visibility policy, and status-line value formatting.

use std::collections::HashMap;

use ratatui::style::{Modifier, Style};

use crate::config_picker::STATUS_REGISTRY;
use crate::i18n::{k, tr, tr_count, tw};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AgentStatus {
    Idle,
    Running,
    WaitingApproval,
    Resync,
}

impl AgentStatus {
    pub(crate) fn label(self) -> &'static str {
        match self {
            AgentStatus::Idle => "○ idle",
            AgentStatus::Running => "● running",
            AgentStatus::WaitingApproval => "? waiting for approval",
            AgentStatus::Resync => "! resync requested",
        }
    }

    pub(crate) fn style(self) -> Style {
        match self {
            AgentStatus::Idle => crate::theme::muted(),
            AgentStatus::Running => Style::default()
                .fg(crate::theme::palette().accent_info)
                .add_modifier(Modifier::BOLD),
            AgentStatus::WaitingApproval => Style::default().fg(crate::theme::palette().warning),
            AgentStatus::Resync => Style::default()
                .fg(crate::theme::palette().accent_error)
                .add_modifier(Modifier::BOLD),
        }
    }
}

/// User-facing information categories. The user configures these
/// categories — never raw event types.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VisibilityKind {
    User,
    Assistant,
    Thinking,
    Tool,
    Turn,
    Step,
    Runtime,
    Debug,
}

/// The display-visibility policy. Sits between the timeline nodes and the
/// renderer: the model keeps every category (replay/live identity, order and
/// content must stay consistent), the renderer only draws visible ones.
///
/// Defaults are the settled values:
/// ON = User, Assistant, Tool, Thinking (expanded — settle-commit decision
/// Grok default); OFF = Turn, Step, Runtime
/// metadata, Request metadata, Context/route details, Session lifecycle, Debug.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VisibilityConfig {
    pub user: bool,
    pub assistant: bool,
    pub thinking: bool,
    pub tool: bool,
    pub step: bool,
    pub runtime: bool,
    pub debug: bool,
}

impl Default for VisibilityConfig {
    fn default() -> Self {
        Self {
            user: true,
            assistant: true,
            thinking: true,
            tool: true,
            step: false,
            runtime: false,
            debug: false,
        }
    }
}

/// 用户级 thinking 默认展开态（`/thinking on|off`）。`auto` = 没有持久用户值
/// 时保持既有产品行为：流式展开、settle 自动收起。`expanded` / `collapsed`
/// 是显式用户选择，对当前已出现的 Thinking 与后续内容同时生效；折叠只收起
/// 正文，标题始终可见，不是 visibility 开关。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThinkingDefault {
    #[default]
    Auto,
    Expanded,
    Collapsed,
}

impl ThinkingDefault {
    pub fn parse(raw: Option<&str>) -> Self {
        match raw {
            Some("expanded") => Self::Expanded,
            Some("collapsed") => Self::Collapsed,
            _ => Self::Auto,
        }
    }

    /// 新建/流式 Thinking 的初始折叠态。`auto` 保持既有“流式展开”。
    pub fn stream_collapsed(self) -> bool {
        matches!(self, Self::Collapsed)
    }

    /// settle 时的目标折叠态（仅对未被用户手动改过的节点）。
    pub fn settled_collapsed(self) -> bool {
        !matches!(self, Self::Expanded)
    }
}

/// Phase 2 /: 把 `display_config.minimal`（showTool/showThinking/showStep）
/// 映射进 `VisibilityConfig`。Minimal 渲染的等效入口 —— 只覆盖声明字段。
/// `showTurn` 刻意不再映射： 已取消 Minimal 未来 TurnHead，`turnBoundary`
/// 只控制 Fullscreen 的真实 `TurnComplete`（经 `display_items` 快照）。
/// thinking 默认态走独立的 `display_config.thinking.default`，不是 visibility。
pub(crate) fn apply_display_config_minimal(
    config: &mut VisibilityConfig,
    minimal: &crate::dto::control::DisplayMinimal,
) {
    if let Some(value) = minimal.show_tool {
        config.tool = value;
    }
    if let Some(value) = minimal.show_thinking {
        config.thinking = value;
    }
    if let Some(value) = minimal.show_step {
        config.step = value;
    }
}

/// 默认启用的状态条目。
///
/// 额外 statusline 默认关闭，boot 阶段不预置
/// 任何条目，等 TS 侧 `status_config` 到达后再按 effective 值渲染。composer
/// 边框上的模型/推理强度/权限旗标不在这张表里，照常显示；运行、错误与审批
/// 反馈走各自的常驻通道，不受影响。
pub fn default_status_items() -> HashMap<String, bool> {
    let mut items = HashMap::new();
    for &id in STATUS_REGISTRY {
        items.insert(id.to_string(), false);
    }
    items
}

/// Phase 2 `status_snapshot` 控制事件的模型态：revision 单调，旧快照不
/// 覆盖新（runtime lane 的 cut 语义，不能推进 durable seq）。
#[derive(Debug, Clone)]
pub struct StatusSnapshot {
    pub revision: u64,
    pub as_of_seq: u32,
    /// values 原始字段（workdir/gitBranch/…/contextPct/contextUsed/…）；
    /// 缺失字段 = 数据不可用，状态行直接隐藏该项。
    pub values: serde_json::Map<String, serde_json::Value>,
}

/// 数字统一读取（serde_json 里整数/浮点都可能是 Number）。
pub(crate) fn num_u64(v: &serde_json::Value) -> Option<u64> {
    v.as_u64().or_else(|| v.as_f64().map(|f| f as u64))
}

/// 人类可读量（K/M，一位小数去尾零）：281000 → "281K"、1048576 → "1M"、
/// 18000000 → "18M"。
pub(crate) fn format_human(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{}M", trim_decimals(n as f64 / 1_000_000.0))
    } else if n >= 1_000 {
        format!("{}K", trim_decimals(n as f64 / 1_000.0))
    } else {
        n.to_string()
    }
}

fn trim_decimals(v: f64) -> String {
    let s = format!("{v:.1}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// 时长（ms）：32000 → "32s"、1015000 → "16m55s"。
pub(crate) fn format_duration(ms: u64) -> String {
    let secs = ms / 1000;
    if secs < 60 {
        format!("{secs}s")
    } else {
        format!("{}m{:02}s", secs / 60, secs % 60)
    }
}

/// 首 token 平均延迟：1900 → "1.9s"、850 → "850ms"。
pub(crate) fn format_ttft(ms: u64) -> String {
    if ms >= 1000 {
        format!("{}s", trim_decimals(ms as f64 / 1000.0))
    } else {
        format!("{ms}ms")
    }
}

/// item id → `status_snapshot.values` 键（多数同名；少数重命名/分键）。
pub(crate) fn snapshot_key(id: &str) -> &str {
    match id {
        "turnElapsed" => "turnElapsedMs",
        "llmTime" => "llmTimeMs",
        "toolTime" => "toolTimeMs",
        "cacheHit" => "cacheHitPct",
        other => other,
    }
}

/// context bar for the Status `context` segment — 10 cells of
/// `▓` (filled) / `░` (empty) driven by the percentage, contract §5 style.
pub(crate) fn context_bar(pct: u64) -> String {
    let filled = ((pct.min(100) as usize * 10) + 50) / 100;
    let mut bar = String::with_capacity(10);
    for cell in 0..10 {
        bar.push(if cell < filled { '▓' } else { '░' });
    }
    bar
}

/// 单个状态条目的值格式化（无值/类型不符 → None = 隐藏）。
pub(crate) fn format_status_value(id: &str, v: &serde_json::Value) -> Option<String> {
    match id {
        "workdir" | "gitBranch" | "worktree" | "model" | "provider" | "reasoningEffort"
        | "permissionSandbox" => v.as_str().map(String::from),
        "gitDirty" => v.as_bool().map(|b| {
            if b {
                tr(k::STATUS_GIT_DIRTY)
            } else {
                tr(k::STATUS_CLEAN)
            }
            .to_string()
        }),
        "turns" => num_u64(v).map(|n| tw!(k::STATUS_TURNS, "n" => n)),
        "steps" => num_u64(v).map(|n| tw!(k::STATUS_STEPS, "n" => n)),
        "turnElapsed" => {
            num_u64(v).map(|ms| tw!(k::STATUS_TURN_ELAPSED, "d" => format_duration(ms)))
        }
        // runningTasks 仅大于 0 时出现。
        "runningTasks" => num_u64(v).filter(|n| *n > 0).map(|n| {
            let count = n as usize;
            crate::i18n::format_tr(
                tr_count(k::STATUS_TASKS_ONE, k::STATUS_TASKS_OTHER, count),
                &[("n", n.to_string())],
            )
        }),
        "llmTime" => num_u64(v).map(|ms| tw!(k::STATUS_LLM_TIME, "d" => format_duration(ms))),
        "toolTime" => num_u64(v).map(|ms| tw!(k::STATUS_TOOL_TIME, "d" => format_duration(ms))),
        "avgTTFT" => num_u64(v).map(|ms| tw!(k::STATUS_AVG_TTFT, "d" => format_ttft(ms))),
        "tokPerSec" => v.as_f64().filter(|n| n.is_finite() && *n >= 0.0).map(|n| {
            let rate = if n > 0.0 && n < 0.05 {
                "<0.1".to_owned()
            } else {
                trim_decimals(n)
            };
            format!("{rate} tok/s")
        }),
        "cacheHit" => num_u64(v).map(|pct| tw!(k::STATUS_CACHE_HIT, "pct" => pct)),
        "inputTokens" => num_u64(v).map(|n| tw!(k::STATUS_INPUT_TOKENS, "n" => format_human(n))),
        "outputTokens" => num_u64(v).map(|n| tw!(k::STATUS_OUTPUT_TOKENS, "n" => format_human(n))),
        "deepseekBalance" => v.as_str().map(String::from),
        _ => None,
    }
}
