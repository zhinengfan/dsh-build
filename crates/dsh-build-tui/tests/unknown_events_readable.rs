use std::collections::HashMap;

use dsh_build_tui::dto::PresentationEvent;
use dsh_build_tui::fullscreen::FullscreenNodeKind;
use dsh_build_tui::i18n::{Locale, k, set_locale, tr};
use dsh_build_tui::theme::palette;
use dsh_build_tui::tui::TimelineModel;
use ratatui::style::Modifier;
use ratatui::text::Line;
use serde_json::{Value, json};

fn event(seq: u32, kind: &str, payload: Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn mode(model: &mut TimelineModel, mode: &str) {
    model.apply(&event(u32::MAX, "screen_mode", json!({ "mode": mode })).with_control(true));
}

fn text(lines: &[Line<'_>]) -> String {
    lines
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|s| s.content.as_ref())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn commits(model: &TimelineModel) -> String {
    model
        .peek_commits(100)
        .iter()
        .map(|block| text(&block.lines))
        .collect::<Vec<_>>()
        .join("\n")
}

fn enable_debug(model: &mut TimelineModel) {
    let mut visibility = model.visibility().clone();
    visibility.debug = true;
    model.set_visibility(visibility);
}

fn readable_role_message(role: &str, mixed: bool) {
    set_locale(Locale::En);
    // Every new session starts with its system surface message at seq zero.
    let seq = if role == "system" { 0 } else { 1 };
    let expected_role = if role == "system" {
        "System"
    } else {
        "Developer"
    };
    let content = format!(
        "Readable instructions{}",
        if mixed { "[image][tool]" } else { "" }
    );
    // The seam derives text; the original message remains in the DTO so this
    // fixture catches accidentally rendering the entire host message as JSON.
    let input = event(
        seq,
        &format!("{role}_message"),
        json!({
            "text": content,
            "original": { "turn": 2, "step": 1, "message": {
                "role": role, "content": [{ "type": "text", "text": "RAW-JSON-MUST-NOT-RENDER" }]
            }}
        }),
    );
    let assert_output = |output: &str| {
        assert!(output.contains(expected_role), "role: {output}");
        assert!(output.contains(&content), "content: {output}");
        for forbidden in [
            "\"role\"",
            "\"content\"",
            "{",
            "}",
            "RAW-JSON-MUST-NOT-RENDER",
        ] {
            assert!(
                !output.contains(forbidden),
                "JSON leak {forbidden}: {output}"
            );
        }
    };
    let mut full = TimelineModel::new();
    full.apply(&input);
    assert_eq!(
        full.fullscreen().nodes()[0].kind,
        FullscreenNodeKind::Message
    );
    assert_eq!(full.fullscreen().nodes()[0].seq, seq);
    assert_eq!(full.fullscreen().latest_assistant_text(), None);
    assert_output(&text(&full.fullscreen_mut().viewport(100, 20).rows));
    mode(&mut full, "minimal");
    assert_output(&commits(&full));
    full.ack_commits();
    mode(&mut full, "fullscreen");
    mode(&mut full, "minimal");
    assert!(
        !full.has_pending_commits(),
        "history replay must print once"
    );

    let mut minimal = TimelineModel::new();
    mode(&mut minimal, "minimal");
    minimal.apply(&input);
    assert_output(&commits(&minimal));
    minimal.ack_commits();
    assert!(!minimal.has_pending_commits());
}

#[test]
fn a1_system_text_in_fullscreen_minimal_live_and_replay() {
    readable_role_message("system", false);
}
#[test]
fn a1_system_mixed_in_fullscreen_minimal_live_and_replay() {
    readable_role_message("system", true);
}
#[test]
fn a1_developer_text_in_fullscreen_minimal_live_and_replay() {
    readable_role_message("developer", false);
}
#[test]
fn a1_developer_mixed_in_fullscreen_minimal_live_and_replay() {
    readable_role_message("developer", true);
}

#[test]
fn a2_workspace_changes_is_one_muted_line_in_both_modes_and_replay() {
    set_locale(Locale::En);
    let input = event(
        3,
        "workspace_changes",
        json!({
            "turn": 9, "files": ["DO-NOT-LIST"], "count": 999, "summary": "DO-NOT-CLAIM"
        }),
    );
    let check_lines = |lines: &[Line<'_>]| {
        let nonempty: Vec<_> = lines
            .iter()
            .filter(|line| !text(std::slice::from_ref(line)).trim().is_empty())
            .collect();
        assert_eq!(nonempty.len(), 1, "one announcement: {}", text(lines));
        let output = text(lines);
        assert!(
            output.contains("Workspace changes · Turn 9"),
            "verified turn: {output}"
        );
        for forbidden in ["DO-NOT-LIST", "DO-NOT-CLAIM", "999", "files", "{", "}"] {
            assert!(!output.contains(forbidden), "invented details: {output}");
        }
        assert!(
            nonempty[0]
                .spans
                .iter()
                .filter(|s| s.content.contains("Workspace changes"))
                .all(
                    |s| (s.style.fg.is_none() || s.style.fg == Some(palette().gray))
                        && !s.style.add_modifier.contains(Modifier::DIM)
                ),
            "metadata uses the theme's readable secondary foreground"
        );
    };
    let mut full = TimelineModel::new();
    full.apply(&input);
    assert_eq!(full.fullscreen().nodes()[0].kind, FullscreenNodeKind::Meta);
    check_lines(&full.fullscreen_mut().viewport(100, 20).rows);
    mode(&mut full, "minimal");
    let replay = full.peek_commits(100);
    assert_eq!(replay.len(), 1);
    check_lines(&replay[0].lines);
    let mut minimal = TimelineModel::new();
    mode(&mut minimal, "minimal");
    minimal.apply(&input);
    let live = minimal.peek_commits(100);
    assert_eq!(live.len(), 1);
    check_lines(&live[0].lines);
}

#[test]
fn known_messages_and_workspace_not_hidden_by_unknown_or_compaction_switches() {
    set_locale(Locale::En);
    let mut model = TimelineModel::new();
    model.fullscreen_mut().set_display_items(&HashMap::from([
        ("unknownFallback".into(), false),
        ("compaction".into(), false),
        ("assistant".into(), false),
    ]));
    model.apply(&event(
        1,
        "system_message",
        json!({"text": "system-visible"}),
    ));
    model.apply(&event(
        2,
        "developer_message",
        json!({"text": "developer-visible"}),
    ));
    model.apply(&event(3, "workspace_changes", json!({"turn": 4})));
    assert_eq!(
        model
            .fullscreen()
            .nodes()
            .iter()
            .map(|n| n.seq)
            .collect::<Vec<_>>(),
        [1, 2, 3]
    );
    let output = text(&model.fullscreen_mut().viewport(100, 20).rows);
    for expected in [
        "System",
        "system-visible",
        "Developer",
        "developer-visible",
        "Turn 4",
    ] {
        assert!(output.contains(expected), "known event visible: {output}");
    }
    mode(&mut model, "minimal");
    let replay = commits(&model);
    for expected in [
        "System",
        "system-visible",
        "Developer",
        "developer-visible",
        "Turn 4",
    ] {
        assert!(replay.contains(expected), "replay event retained: {replay}");
    }
}

#[test]
fn a3_readable_fields_expand_without_json_and_nontext_retains_json() {
    set_locale(Locale::En);
    for field in ["text", "message", "summary"] {
        let input = event(
            1,
            "extension/readable",
            json!({field: "Readable extension", "hidden": 7}),
        );
        let mut full = TimelineModel::new();
        enable_debug(&mut full);
        full.apply(&input);
        let output = text(&full.fullscreen_mut().viewport(100, 20).rows);
        assert!(output.contains("extension/readable"));
        assert!(output.contains("Readable extension"), "{field}: {output}");
        assert!(
            !output.contains("hidden") && !output.contains('{'),
            "{output}"
        );
        mode(&mut full, "minimal");
        assert!(commits(&full).contains("Readable extension"));
        let mut minimal = TimelineModel::new();
        enable_debug(&mut minimal);
        mode(&mut minimal, "minimal");
        minimal.apply(&input);
        assert!(commits(&minimal).contains("Readable extension"));
    }
    let mut model = TimelineModel::new();
    enable_debug(&mut model);
    mode(&mut model, "minimal");
    model.apply(&event(
        2,
        "extension/json",
        json!({"n": 7, "text": " ", "message": {"nested": true}}),
    ));
    assert!(commits(&model).contains("\"n\": 7"));
    assert!(commits(&model).contains("\"nested\": true"));
    assert!(model.fullscreen().nodes()[0].body.contains("\"n\": 7"));
}

#[test]
fn i18n_new_labels_have_zh_and_en_and_missing_turn_does_not_invent_zero() {
    for locale in [Locale::Zh, Locale::En] {
        set_locale(locale);
        for key in [
            k::FS_SYSTEM_MESSAGE,
            k::FS_DEVELOPER_MESSAGE,
            k::FS_WORKSPACE_CHANGES,
            k::FS_WORKSPACE_CHANGES_TURN,
        ] {
            assert!(!tr(key).is_empty());
            assert_ne!(tr(key), key);
        }
        let mut model = TimelineModel::new();
        model.apply(&event(1, "workspace_changes", json!({"turn": -1})));
        assert_eq!(
            model.fullscreen().nodes()[0].title.as_ref(),
            tr(k::FS_WORKSPACE_CHANGES)
        );
        assert!(!model.fullscreen().nodes()[0].title.contains('0'));
    }
}

#[test]
fn role_messages_never_become_the_latest_assistant_answer() {
    let mut model = TimelineModel::new();
    model.apply(&event(
        1,
        "assistant_message",
        json!({"content": "Actual assistant answer"}),
    ));
    model.apply(&event(
        2,
        "system_message",
        json!({"text": "System instruction"}),
    ));
    model.apply(&event(
        3,
        "developer_message",
        json!({"text": "Developer instruction"}),
    ));
    assert_eq!(
        model.fullscreen().latest_assistant_text().as_deref(),
        Some("Actual assistant answer")
    );
}

/// GAP-1（Rust 半边）：既有角色消息用例的正文全是短 ASCII，多字节内容被
/// 悄悄删掉/截断时不会红。这条用 CJK + ZWJ emoji + 组合音标 + 长文本，在
/// Fullscreen 与 Minimal 两条面都断言**逐字保留**。
#[test]
fn gap1_role_message_body_keeps_multibyte_content_verbatim() {
    let cjk = "系统提示：请只读不改。";
    let emoji = "👩‍🔬🧪";
    let combining = "e\u{301}a\u{300}";
    // 长文本用「首尾哨兵 + 填充」表示：整块若被截断，尾哨兵必消失（对换行
    // 与视口裁剪都稳健），从而检验 Minimal committed scrollback 的完整性。
    let long_head = "HEAD-TOKEN-α";
    let long_tail = "TAIL-TOKEN-ω";
    let long = format!("{long_head}{}{long_tail}", "x".repeat(4096));
    let body = format!("{cjk}{emoji}{combining}{long}");
    let input = event(
        0,
        "system_message",
        json!({
            "text": body,
            "original": { "turn": 1, "step": 0, "message": { "role": "system", "content": [] } }
        }),
    );
    // 视口只渲染可见行，4KB 单行必然被裁；多字节短串必须在**任何**面上都
    // 逐字保留，长文本完整性在 Minimal committed scrollback（整块提交）上断言。
    let assert_short = |output: &str, surface: &str| {
        assert!(output.contains(cjk), "CJK 丢失（{surface}）：{output}");
        assert!(
            output.contains(emoji),
            "ZWJ emoji 丢失（{surface}）：{output}"
        );
        assert!(
            output.contains(combining),
            "组合音标丢失（{surface}）：{output}"
        );
    };
    let assert_body = |output: &str, surface: &str| {
        assert_short(output, surface);
        assert!(output.contains(long_head), "长文本头部丢失（{surface}）");
        assert!(output.contains(long_tail), "长文本尾部丢失（{surface}）");
    };

    let mut model = TimelineModel::new();
    model.apply(&input);
    assert_short(
        &text(&model.fullscreen_mut().viewport(200, 40).rows),
        "fullscreen",
    );
    mode(&mut model, "minimal");
    assert_body(&commits(&model), "minimal live");
    // ack 之后模式来回切换**不得**重印（既有合同：replay prints once）；这也
    // 是「多字节内容只在 committed 块里出现一次」的守据。
    model.ack_commits();
    mode(&mut model, "fullscreen");
    mode(&mut model, "minimal");
    assert!(
        !model.has_pending_commits(),
        "ack 之后不得再有 pending committed 块"
    );
}
