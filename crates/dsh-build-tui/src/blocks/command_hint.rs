use crate::dto::payload_str;

/// One command descriptor from the DSH `ctx.commands` registry view.
#[derive(Debug, Clone)]
pub struct CommandDesc {
    pub name: String,
    pub description: String,
    pub input_hint: Option<String>,
    /// Host presentation metadata retained in the catalog; Enter routing does
    /// not consult it. The input hint still determines Tab completion text.
    pub submit_bare: bool,
    /// A bare command waits for input when the host explicitly requires it.
    pub requires_input: bool,
    /// Other host-recognized names, including aliases hidden from the menu.
    pub aliases: Vec<String>,
    /// presentation metadata: the
    /// command's handler will TAKE OVER input after Enter (opens a modal or
    /// starts a transition). Rust buffers the complete key sequence until the
    /// owning surface opens (or a short deadline returns it to the composer)
    /// — zero deterministic swallow. Declared by the host DTO
    /// (`takesOverInput` field, same extensibility face as `submitBare`);
    /// default false, old payloads unchanged. holds: no Rust-side
    /// command-name subset.
    pub takes_over_input: bool,
}

/// One user-invocable skill row from the native `ctx.skills` catalog.
/// Presentation-only: selection inserts the host-recognized `/name` token; the
/// host resolves/loads the skill through its own native mechanism.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillDesc {
    pub name: String,
    pub description: String,
}

/// 反馈分流面transient 提示的 outcome 形态。
/// - `Success` → `✓` ANSI green（accent_success）：command_result 成功、
///   应用/复制成功；
/// - `Warning` → `⚠` ANSI yellow（warning）：受限/降级/需注意；
/// - `Error` → `✗` ANSI red（accent_error）：错误/取消/decline；
/// `Neutral` → 无前缀、灰阶：纯提示/说明（中性文案契约）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HintOutcome {
    Success,
    Warning,
    Error,
    Neutral,
}

/// One transient hint text + its outcome face.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CommandHint {
    pub text: String,
    pub compact: Option<String>,
    pub outcome: HintOutcome,
}

impl CommandHint {
    pub(crate) fn new(text: impl Into<String>, outcome: HintOutcome) -> Self {
        Self {
            text: text.into(),
            compact: None,
            outcome,
        }
    }

    /// TS `command_result` payload 的可选 `outcome` 字段
    /// （"success" | "warning" | "error"；缺省/未知 = Neutral，向后兼容）。
    pub(crate) fn from_payload(payload: &serde_json::Value) -> Option<Self> {
        let text = payload_str(payload, "text")?;
        let outcome = match payload_str(payload, "outcome").as_deref() {
            Some("success") => HintOutcome::Success,
            Some("warning") => HintOutcome::Warning,
            Some("error") => HintOutcome::Error,
            _ => HintOutcome::Neutral,
        };
        let compact = payload_str(payload, "compact");
        Some(Self {
            text,
            compact,
            outcome,
        })
    }
}
