//! 失焦通知体系——OSC 9 终端通知 + BEL + OSC 2 标题。
//!
//! Grok 锚点 `[ui.notifications]` 默认开（docs 05:441-500）：OSC 9/777/BEL、
//! 标题 spinner→完成态。dsh 取最小对齐面：OSC 9（消息体）+ BEL（双保险——
//! 只监听 BEL 的终端也能响）、OSC 2（标题状态）。事件 = 回合完成 / 审批到
//! 达；触发是事件驱动的（mutation 落模型时置位，事件循环排水时写序列），
//! 无周期重绘。
//!
//! focus-gating 降级说明：本进程没有任何终端焦点事件面（crossterm 无
//! FocusIn/FocusOut 互通、通知前的焦点转义查询在无响应终端会挂起输入流），
//! 按 授权降级为「总是写 OSC——终端自身决定是否打扰」（OSC 9 的终端
//! 侧合同本就是失焦才弹出通知：iTerm2/Kitty/WezTerm 均如此），语义尽量贴
//! 近 Grok focus-gated。
//!
//! 写出口与 kitty 序列同款 capture 模式：生产写 `io::stdout()`（经现有输出
//! 通道——纯 TUI 写转义序列按 rev 4⑨ 语境默认采用清单合法），测试装
//! capture 后字节可断言且不触碰真实 stdout。

use std::cell::RefCell;
use std::sync::{Arc, Mutex};

/// One pending notification the event loop must emit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotifyEvent {
    /// turn/start：仅标题进入运行态（「spinner」静态形状， 先例——无
    /// 通知体、无动画）。
    TurnStarted,
    /// Approval resolved: resume the running title without another alert.
    ApprovalResumed,
    /// Cancelled/failed turn: restore the idle title without a success alert.
    TurnIdle,
    /// turn/end(completed)：回合完成（正文 = 完成标记文本）。
    TurnCompleted { summary: String },
    /// 审批到达：需要用户决策（正文 = 工具名）。
    ApprovalArrived { tool: String },
}

impl NotifyEvent {
    /// The OSC 9 message body (kept short — title-bar/notification safety).
    /// `None` = title-only event (no notification is sent).
    pub fn message(&self) -> Option<String> {
        match self {
            NotifyEvent::TurnStarted | NotifyEvent::ApprovalResumed | NotifyEvent::TurnIdle => None,
            // 完成正文 = 完成标记文本（Grok `Worked for X` 锚，en 态照抄）。
            NotifyEvent::TurnCompleted { summary } => Some(crate::i18n::tw!(
                crate::i18n::k::NOTIFY_TURN_COMPLETED,
                "summary" => summary
            )),
            NotifyEvent::ApprovalArrived { tool } => Some(crate::i18n::tw!(
                crate::i18n::k::NOTIFY_APPROVAL,
                "tool" => tool
            )),
        }
    }

    /// The OSC 2 title reflecting the new state (spinner→done, Grok 同形).
    pub fn title(&self) -> String {
        match self {
            NotifyEvent::TurnStarted | NotifyEvent::ApprovalResumed => "◐ dsh-build".to_string(),
            NotifyEvent::TurnIdle => "dsh-build".to_string(),
            NotifyEvent::TurnCompleted { .. } => "✓ dsh-build".to_string(),
            NotifyEvent::ApprovalArrived { .. } => "? dsh-build".to_string(),
        }
    }
}

/// OSC 9 desktop-notification sequence (BEL-terminated).
pub fn osc9(message: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(message.len() + 6);
    out.extend_from_slice(b"\x1b]9;");
    out.extend_from_slice(sanitize(message).as_bytes());
    out.push(0x07);
    out
}

/// Standalone BEL — terminals that only ring on BEL still get a cue.
pub const BEL: u8 = 0x07;

/// OSC 2 window-title sequence (BEL-terminated).
pub fn osc2(title: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(title.len() + 5);
    out.extend_from_slice(b"\x1b]2;");
    out.extend_from_slice(sanitize(title).as_bytes());
    out.push(0x07);
    out
}

/// Full byte payload for one notification: OSC 9 (message-bearing events)
/// + BEL + OSC 2. Title-only events write just the title sequence.
pub fn sequence(event: &NotifyEvent) -> Vec<u8> {
    sequence_with_policy(event, NotifyPolicy::default())
}

#[derive(Clone, Copy, Debug, Default)]
pub struct NotifyPolicy {
    pub suppress_turn_completed_alert: bool,
}

pub fn sequence_with_policy(event: &NotifyEvent, policy: NotifyPolicy) -> Vec<u8> {
    if policy.suppress_turn_completed_alert && matches!(event, NotifyEvent::TurnCompleted { .. }) {
        return osc2(&event.title());
    }
    let mut out = Vec::new();
    if let Some(message) = event.message() {
        out.extend(osc9(&message));
        out.push(BEL);
    }
    out.extend(osc2(&event.title()));
    out
}

/// Strip ESC/CSI/OSC-relevant control bytes so a notification body can never
/// forge escape sequences (durable text is echoed into OSC 9 verbatim).
fn sanitize(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).take(120).collect()
}

pub type NotifyCaptureSink = Arc<Mutex<Vec<u8>>>;

thread_local! {
    static NOTIFY_CAPTURE: RefCell<Option<NotifyCaptureSink>> = const { RefCell::new(None) };
}

/// Test-only：安装 thread-local capture。生产代码永不调用。
pub fn notify_capture_install(sink: NotifyCaptureSink) {
    NOTIFY_CAPTURE.with(|cap| *cap.borrow_mut() = Some(sink));
}

/// Test-only：摘除 capture，回到生产 stdout 路径。
pub fn notify_capture_remove() {
    NOTIFY_CAPTURE.with(|cap| *cap.borrow_mut() = None);
}

/// 统一写出口：capture 模式写测试 sink，生产写 stdout 并即刻 flush（通知是
/// 稀疏事件，flush 保证切窗场景下序列不被留缓冲扣住）。
pub fn emit(bytes: &[u8]) {
    NOTIFY_CAPTURE.with(|cap| {
        if let Some(sink) = cap.borrow().as_ref() {
            sink.lock()
                .expect("notify capture sink poisoned")
                .extend_from_slice(bytes);
        } else {
            use std::io::Write;
            let mut out = std::io::stdout();
            let _ = out.write_all(bytes);
            let _ = out.flush();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sequences_carry_osc9_bel_and_title() {
        let bytes = sequence(&NotifyEvent::TurnCompleted {
            summary: "3.8s".into(),
        });
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.starts_with("\x1b]9;回合完成 · 3.8s\x07"));
        assert!(text.ends_with("\x1b]2;✓ dsh-build\x07"));
        // exactly one standalone BEL between the two OSC frames
        let middle = &text[text.find('\x07').unwrap() + 1..text.rfind('\x1b').unwrap()];
        assert_eq!(middle, "\x07");
    }

    #[test]
    fn turn_start_writes_only_the_busy_title() {
        let bytes = sequence(&NotifyEvent::TurnStarted);
        assert_eq!(String::from_utf8(bytes).unwrap(), "\x1b]2;◐ dsh-build\x07");
    }

    #[test]
    fn approval_notification_names_the_tool() {
        let event = NotifyEvent::ApprovalArrived {
            tool: "bash".into(),
        };
        let text = String::from_utf8(osc9(&event.message().unwrap())).unwrap();
        assert_eq!(text, "\x1b]9;等待审批 · bash\x07");
        assert!(
            String::from_utf8(osc2(&event.title()))
                .unwrap()
                .contains("? dsh-build")
        );
    }

    #[test]
    fn durable_text_cannot_forge_escape_sequences() {
        let forged = "ok\u{1b}]2;pwned\u{7}end";
        let text = String::from_utf8(osc9(forged)).unwrap();
        assert!(!text[5..].contains('\x1b'));
        assert!(text.ends_with('\x07'));
    }

    #[test]
    fn capture_records_emitted_bytes_without_touching_stdout() {
        let sink: NotifyCaptureSink = Arc::default();
        notify_capture_install(Arc::clone(&sink));
        emit(b"\x1b]9;probe\x07");
        notify_capture_remove();
        assert_eq!(sink.lock().unwrap().as_slice(), b"\x1b]9;probe\x07");
    }
}

#[test]
fn hooks_only_suppress_completion_alerts() {
    let policy = NotifyPolicy {
        suppress_turn_completed_alert: true,
    };
    let done = NotifyEvent::TurnCompleted {
        summary: "done".into(),
    };
    assert_eq!(sequence_with_policy(&done, policy), osc2(&done.title()));
    assert!(sequence(&done).starts_with(b"\x1b]9;"));
    let approval = NotifyEvent::ApprovalArrived {
        tool: "shell".into(),
    };
    let bytes = sequence_with_policy(&approval, policy);
    assert_eq!(bytes, sequence(&approval));
    assert!(bytes.starts_with(b"\x1b]9;"));
    assert!(bytes.windows(5).any(|w| w == b"\x07\x07\x1b]2"));
    for event in [
        NotifyEvent::TurnStarted,
        NotifyEvent::ApprovalResumed,
        NotifyEvent::TurnIdle,
    ] {
        assert_eq!(sequence_with_policy(&event, policy), osc2(&event.title()));
    }
}

#[test]
fn hook_policy_follows_only_the_latest_status_snapshot() {
    use serde_json::json;
    let mut model = crate::TimelineModel::new();
    assert!(!model.orca_hooks_active());
    for (revision, values, expected) in [
        (2, json!({"orcaHooksActive": true}), true),
        (1, json!({"orcaHooksActive": false}), true),
        (3, json!({}), false),
        (4, json!({"orcaHooksActive": "true"}), false),
    ] {
        model.apply(
            &serde_json::from_value(json!({
                "seq": u32::MAX, "kind": "status_snapshot", "control": true,
                "payload": {"revision": revision, "values": values}
            }))
            .unwrap(),
        );
        assert_eq!(model.orca_hooks_active(), expected);
    }
}
