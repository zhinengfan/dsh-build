//! 语言切换全帧换语 —— locale 单一事实源（TS `status_snapshot.
//! values.locale` 推送）驱动 Rust 全 UI 切换，抽 2 个渲染面验证（提交队列
//! 面板 / 速查表），另含 Grok 原文锚（AGENTS.md Grok-first）与折叠期文案
//! 的 en 态抽查。
//!
//! 测试线程的 locale 是 thread-local：本文件的切换不会泄漏给并行测试。

use serde_json::json;

use dsh_build_tui::dto::{PresentationEvent, kind};
use dsh_build_tui::i18n::{self, Locale};
use dsh_build_tui::shortcuts::ShortcutsModel;
use dsh_build_tui::submission_queue::SubmissionQueue;
use dsh_build_tui::tui::TimelineModel;

fn control(kind_str: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(u32::MAX, kind_str, payload).with_control(true)
}

fn lines_text(lines: &[ratatui::text::Line<'static>]) -> String {
    lines
        .iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

fn apply_locale(model: &mut TimelineModel, revision: u64, code: &str) {
    model.apply(&control(
        kind::STATUS_SNAPSHOT,
        json!({
            "revision": revision,
            "asOfSeq": 0,
            "values": { "locale": code }
        }),
    ));
}

#[test]
fn snapshot_locale_switch_flips_queue_and_shortcuts_next_frame() {
    let mut model = TimelineModel::new();
    assert_eq!(i18n::locale(), Locale::Zh, "test threads start at zh");

    // 单一事实源切换：TS 快照携带 locale → Rust 下一帧全 UI 换语言。
    apply_locale(&mut model, 1, "en");
    assert_eq!(i18n::locale(), Locale::En, "snapshot locale applies");
    // 非法代码不生效（保持现值）。
    apply_locale(&mut model, 2, "fr");
    assert_eq!(i18n::locale(), Locale::En);

    // 面 1：提交队列面板。
    let queue = SubmissionQueue::default().render_lines();
    let queue_text = lines_text(&queue);
    assert!(
        queue_text.contains("Submission queue"),
        "queue title en: {queue_text}"
    );
    assert!(queue_text.contains("No pending input"), "queue empty en");

    // 面 2：速查表（组名与动作切换；键位名不译）。
    let quickref = lines_text(&ShortcutsModel::new().lines());
    assert!(
        quickref.contains("── Input ──"),
        "quickref group en: {quickref}"
    );
    assert!(quickref.contains("History recall"), "quickref action en");

    // 切回 zh：全部同面即时还原。
    apply_locale(&mut model, 3, "zh");
    assert_eq!(i18n::locale(), Locale::Zh);
    let queue_zh = lines_text(&SubmissionQueue::default().render_lines());
    assert!(queue_zh.contains("提交队列"), "queue title zh: {queue_zh}");
}

#[test]
fn grok_anchors_hold_in_en_and_zh_baseline_holds() {
    // AGENTS.md Grok-first：Grok 原文键在 en 态照抄原串。
    i18n::set_locale(Locale::En);
    assert_eq!(i18n::tr(i18n::k::TODO_EMPTY), "No todo items.");
    assert_eq!(i18n::tr(i18n::k::TODO_ALL_DONE), "All done.");
    // 完成标记（Grok `Worked for X` 锚）经通知与标记两条路径。
    let notify = dsh_build_tui::notify::NotifyEvent::TurnCompleted {
        summary: "3.8s".into(),
    }
    .message()
    .expect("completed notification carries a body");
    assert_eq!(notify, "Worked for 3.8s");
    i18n::set_locale(Locale::Zh);
    // zh 态以现有中文文案为基准（既有 / 文案收编）。
    assert_eq!(i18n::tr(i18n::k::FS_COMPACTED_TITLE), "上下文已压缩");
    let notify_zh = dsh_build_tui::notify::NotifyEvent::TurnCompleted {
        summary: "3.8s".into(),
    }
    .message()
    .expect("completed notification carries a body");
    assert_eq!(notify_zh, "回合完成 · 3.8s");
}

#[test]
fn quickref_en_table_is_cjk_free_and_zh_labels_unchanged() {
    // （复现）：EN 速查表曾混排中文 —— 含描述性文字的键位
    // 标签（「空闲 Esc ×2」「可打印字符」等六条）硬编码在 SHORTCUT_TABLE 键
    // 位列、`tr` 只查动作列。修复后键位列渲染期查表（sc.keys.*）。
    fn cjk_free(s: &str) -> bool {
        // CJK 标点/部首 + 汉字 + 全角形式（「（查看器）」的全角括号在 FF00 段）。
        !s.chars().any(|c| {
            ('\u{3000}'..='\u{9fff}').contains(&c) || ('\u{ff00}'..='\u{ffef}').contains(&c)
        })
    }

    fn available_and_other() -> (String, String) {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use dsh_build_tui::{SharedState, tui::handle_key};
        use xai_ratatui_textarea::TextArea;
        let mut model = TimelineModel::new();
        let mut textarea = TextArea::new();
        let shared = SharedState::new();
        model.toggle_shortcuts();
        let available = lines_text(&model.shortcuts_mut().lines());
        handle_key(
            &KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
            &shared,
            &mut textarea,
            &mut model,
        );
        (available, lines_text(&model.shortcuts_mut().lines()))
    }

    i18n::set_locale(Locale::En);
    let (en, en_other) = available_and_other();
    assert!(
        cjk_free(&en) && cjk_free(&en_other),
        "EN screens must be CJK-free"
    );
    assert!(!en.contains("Esc ×2 (idle)") && !en_other.contains("Esc ×2 (idle)"));
    assert!(!en.contains("Any printable key") && en_other.contains("Any printable key"));
    assert!(!en.contains("y / Y (viewer)") && en_other.contains("y / Y (viewer)"));
    assert!(!en_other.contains("Unavailable"));

    i18n::set_locale(Locale::Zh);
    let (zh, zh_other) = available_and_other();
    assert!(!zh.contains("空闲 Esc ×2") && !zh_other.contains("空闲 Esc ×2"));
    assert!(!zh.contains("可打印字符") && zh_other.contains("可打印字符"));
    assert!(!zh.contains("y / Y（查看器）") && zh_other.contains("y / Y（查看器）"));
    assert!(!zh_other.contains("当前上下文不可用"));
    assert!(zh.contains("单击 · 滚轮"), "mouse click label zh: {zh}");
    assert!(zh.contains("双击"), "double-click label zh: {zh}");
    assert!(zh.contains("rail 刻度"), "rail tick label zh: {zh}");
}

#[test]
fn shell_aborted_error_message_is_localized_known_host_string() {
    // 取消前台 shell 后，宿主 abort 的
    // ToolExecutionResult 错误消息（runtime 常量「tool call aborted」，不落
    // Session Log）在 shell 节点 body 的 `error:` 行按 locale 补译；zh 态
    // 不再露出未翻译英文（107 尾部）。未知消息保持原样透传。
    use dsh_build_tui::fullscreen::FullscreenNodeKind;

    fn shell_node_body_with_error(error_message: &str) -> String {
        let mut model = TimelineModel::new();
        model.apply(&PresentationEvent::new(
            1,
            "dsh-build/shell",
            json!({
                "version": 1,
                "executionId": "exec-1",
                "submissionId": "sub-1",
                "command": "sleep 8",
                "cwd": "/tmp",
                "state": "cancelled",
                "seq": 3,
                "aborted": true,
                "errorMessage": error_message,
            }),
        ));
        model
            .presentation()
            .nodes()
            .iter()
            .find(|n| n.kind == FullscreenNodeKind::Shell)
            .expect("cancelled shell lands a shell node")
            .body
            .clone()
    }

    i18n::set_locale(Locale::Zh);
    let zh = shell_node_body_with_error("tool call aborted");
    assert!(
        zh.contains("错误: 工具调用已中止"),
        "zh abort label translated: {zh}"
    );
    assert!(
        !zh.contains("tool call aborted"),
        "no EN residue in zh: {zh}"
    );

    i18n::set_locale(Locale::En);
    let en = shell_node_body_with_error("tool call aborted");
    assert!(
        en.contains("error: tool call aborted"),
        "en keeps Grok anchor: {en}"
    );

    // 未知宿主消息：原样透传，不冒充翻译（宁缺毋错）。
    i18n::set_locale(Locale::Zh);
    let passthrough = shell_node_body_with_error("device busy");
    assert!(
        passthrough.contains("错误: device busy"),
        "unknown message passes through verbatim: {passthrough}"
    );
}
