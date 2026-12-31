//! retry status, single error glyph and readable
//! error output in native scrollback.
//!
//! Evidence: TimelineModel commits + Fullscreen nodes. Host retry policy is
//! never implemented here; the TUI only projects. The 60-column and
//! CJK cases run through the same commit/fold paths production uses.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::json;
use xai_ratatui_textarea::TextArea;

use dsh_build_tui::SharedState;
use dsh_build_tui::dto::PresentationEvent;
use dsh_build_tui::tui::{TimelineModel, handle_key};

fn ev(seq: u32, kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn control(kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(u32::MAX, kind, payload).with_control(true)
}

fn minimal() -> TimelineModel {
    let mut model = TimelineModel::new();
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    model
}

fn take_error_rows(model: &mut TimelineModel, width: usize) -> Vec<String> {
    let commits = model.take_commits(width);
    commits
        .into_iter()
        .filter(|commit| matches!(commit.kind, dsh_build_tui::tui::CommittedKind::Error))
        .flat_map(|commit| {
            commit
                .lines
                .into_iter()
                .map(|line| line.to_string())
                .collect::<Vec<_>>()
        })
        .collect()
}

/// Compare committed rows by their content, independent of where the wrap
/// broke (a soft wrap replaces the space at the break with the row edge).
fn squash(rows: &[String]) -> String {
    rows.join(" ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("")
}

fn error_event(message: &str) -> PresentationEvent {
    ev(
        3,
        "turn",
        json!({
            "turn": 1,
            "reason": { "kind": "error", "error": { "message": message } },
        }),
    )
}

#[test]
fn control_e_keeps_readline_inside_a_draft_and_opens_error_at_the_end() {
    for mode in ["fullscreen", "minimal"] {
        let mut model = TimelineModel::new();
        model.apply(&control("screen_mode", json!({"mode": mode})));
        model.apply(&ev(1, "turn", json!({"turn": 1})));
        model.apply(&error_event("HTTP 429 rate limited: retry later"));
        let shared = SharedState::new();
        let mut editor = TextArea::new();
        editor.insert_str("draft");
        editor.set_cursor(1);
        let detail = KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL);
        handle_key(&detail, &shared, &mut editor, &mut model);
        assert_eq!(editor.cursor(), editor.text().len(), "{mode}");
        assert!(model.fullscreen().viewer().is_none(), "{mode}");
        handle_key(&detail, &shared, &mut editor, &mut model);
        let reader = model
            .fullscreen()
            .viewer()
            .expect("Ctrl+E opens error details");
        assert!(
            reader
                .full_document_text()
                .is_some_and(|text| text.contains("rate limited"))
        );
        assert_eq!(editor.text(), "draft");
    }
}

#[test]
fn minimal_error_card_soft_wraps_at_60_columns_and_keeps_the_tail() {
    let mut model = minimal();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    let message = "connect ECONNREFUSED 127.0.0.1:443 while streaming the model response; check the proxy configuration and retry";
    model.apply(&error_event(message));
    let rows = take_error_rows(&mut model, 60);
    assert!(
        rows.iter()
            .all(|row| unicode_width::UnicodeWidthStr::width(row.as_str()) <= 60),
        "every committed row fits 60 columns: {rows:?}"
    );
    assert!(
        squash(&rows).contains("proxyconfigurationandretry"),
        "the tail survives the narrow commit: {rows:?}"
    );
    assert_eq!(squash(&rows).matches('✗').count(), 1, "one glyph: {rows:?}");
}

#[test]
fn a_long_unbroken_token_and_cjk_message_are_not_mid_glyph_cut() {
    let mut model = minimal();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    let message = format!("{} 模型连接失败，请检查代理设置后重试。", "a".repeat(120));
    model.apply(&error_event(&message));
    let rows = take_error_rows(&mut model, 60);
    assert!(
        rows.iter()
            .all(|row| unicode_width::UnicodeWidthStr::width(row.as_str()) <= 60),
        "{rows:?}"
    );
    let squashed = squash(&rows);
    assert!(
        squashed.contains(&"a".repeat(120)),
        "the token is kept whole: {rows:?}"
    );
    assert!(squashed.contains("模型连接失败"), "{rows:?}");
    assert!(squashed.contains("请检查代理设置后重试"), "{rows:?}");
}

#[test]
fn replay_and_display_switch_keep_the_wrapped_error_rows() {
    // Fullscreen first (no commits), then switch to Minimal: the durable
    // turn/end replays through the same wrapped commit path.
    let message = "provider 502 bad gateway: upstream returned an invalid response while reading the stream (request id req_0123456789abcdef)";
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(&error_event(message));
    assert!(
        model.peek_commits(60).is_empty(),
        "Fullscreen keeps no queue"
    );
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    let rows = take_error_rows(&mut model, 60);
    let joined = rows.join("");
    assert!(rows.len() > 1, "the replayed card wraps: {rows:?}");
    assert!(
        rows.iter()
            .all(|row| unicode_width::UnicodeWidthStr::width(row.as_str()) <= 60),
        "{rows:?}"
    );
    assert!(joined.contains("req_0123456789abcdef"), "{rows:?}");

    // Re-loading the same durable history in a wider window produces the same
    // complete text (never the old hard-cut残句): replay is a pure fold of the
    // Session Log, independent of the earlier commit width.
    let mut wide = minimal();
    wide.apply(&ev(1, "turn", json!({ "turn": 1 })));
    wide.apply(&error_event(message));
    let wide_rows = take_error_rows(&mut wide, 120);
    assert_eq!(
        squash(&wide_rows),
        squash(&rows),
        "the same card text, only the wrap width differs: {wide_rows:?} vs {rows:?}"
    );
    assert!(
        wide_rows.len() < rows.len(),
        "a wider window needs fewer physical rows: {wide_rows:?} vs {rows:?}"
    );
}

#[test]
fn fullscreen_wraps_the_error_badge_with_the_title_without_overflow() {
    use dsh_build_tui::theme::{ColorSupport, color_support};
    let message = "Connection failed during streaming. 请检查代理设置并重试。".repeat(3);
    for width in [16, 37, 60] {
        let mut model = TimelineModel::new();
        model.apply(&ev(1, "turn", json!({ "turn": 1 })));
        model.apply(&ev(
            3,
            "turn",
            json!({
                "turn": 1, "reason": { "kind": "error", "error": {
                    "code":"IMAGE_OFFLOAD_REQUIRED", "offloadImages": 42, "message":message
                } }
            }),
        ));
        let viewport = model.fullscreen_mut().viewport(width, 80);
        for line in &viewport.rows {
            assert!(
                line.width() <= width as usize,
                "{width}: {line} ({})",
                line.width()
            );
        }
        let text = viewport
            .rows
            .iter()
            .map(ToString::to_string)
            .collect::<String>();
        assert_eq!(
            text.matches("[ERROR] ").count(),
            usize::from(color_support() == ColorSupport::Mono),
            "{text}"
        );
        let plain = text.split_whitespace().collect::<String>();
        assert_eq!(plain.matches("请检查代理设置并重试").count(), 3, "{text}");
        assert!(
            plain.contains("图片超出请求预算·自动卸载后仍不足（还需42张）└请减小"),
            "{text}"
        );
        assert!(plain.ends_with("Ctrl+E查看详情"), "{text}");
    }
}

#[test]
fn the_fullscreen_error_node_has_one_glyph_and_a_reader() {
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(&error_event("boom: provider rejected the request"));
    let node = model
        .fullscreen()
        .nodes()
        .iter()
        .find(|node| node.kind == dsh_build_tui::fullscreen::FullscreenNodeKind::Error)
        .expect("error node");
    assert!(node.title.starts_with('✗'), "title: {}", node.title);
    assert!(node.title.contains("模型错误"), "title: {}", node.title);
    assert!(!node.body.contains('✗'), "body: {}", node.body);
    assert!(node.body.contains("provider rejected the request"));

    // The raw detail stays keyboard reachable (Enter on the selected row opens
    // the reader in Fullscreen).
    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().open_viewer();
    let viewer = model
        .fullscreen_mut()
        .viewer_lines(80, 40)
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(viewer.contains("provider rejected the request"), "{viewer}");
}

#[test]
fn the_retry_status_names_the_attempt_and_stays_short_at_60_columns() {
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(&ev(
        2,
        "llm_retry",
        json!({
            "turn": 1,
            "step": 1,
            "retry": 2,
            "maxRetries": 4,
            "failure": { "message": "The provider rate limit was reached and the locally scheduled retry is waiting before the next attempt" },
        }),
    ));
    let line = model.turn_status_line(60).expect("retry row");
    let text = line.to_string();
    assert!(text.contains("重试中"), "{text}");
    assert!(text.contains("第 2/4 次"), "host attempt is named: {text}");
    assert!(text.contains("已等"), "the duration is labelled: {text}");
    assert!(
        unicode_width::UnicodeWidthStr::width(text.as_str()) <= 60,
        "{text}"
    );
    assert!(
        !text.contains("locally scheduled retry"),
        "the raw cause is not crammed into the status row: {text}"
    );
}

#[test]
fn error_cards_keep_one_glyph_across_cjk_and_english() {
    for message in ["连接被拒绝 10061", "connection refused 10061"] {
        let mut model = minimal();
        model.apply(&ev(1, "turn", json!({ "turn": 1 })));
        model.apply(&error_event(message));
        let rows = take_error_rows(&mut model, 60);
        let joined = rows.join("");
        assert_eq!(joined.matches('✗').count(), 1, "{joined}");
        assert!(joined.contains(message) || rows.len() > 1, "{rows:?}");
    }
}

#[test]
fn key_routing_still_reaches_the_timeline_after_an_error_card() {
    // Guard: the wrapped card never becomes a focus trap.
    let mut model = minimal();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(&error_event("boom"));
    let mut textarea = TextArea::new();
    let shared = dsh_build_tui::SharedState::new();
    dsh_build_tui::tui::handle_key(
        &crossterm::event::KeyEvent::new(KeyCode::Char('q'), crossterm::event::KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(textarea.text(), "q", "the composer still owns typing");
}

#[test]
fn minimal_alt_r_opens_the_same_raw_error_detail_and_keeps_the_draft() {
    // Minimal has no row selection; the existing reader gesture must reach the
    // SAME raw failure detail (no layout switch, no new key).
    let mut model = minimal();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(&error_event(
        "provider 502 bad gateway: upstream returned an invalid response while reading the stream (request id req_abcdef)",
    ));
    let rows = take_error_rows(&mut model, 60);
    assert!(
        rows.iter().any(|row| row.contains("Ctrl+E")),
        "the failure card names the reader gesture: {rows:?}"
    );
    let mut textarea = TextArea::new();
    textarea.set_text("聊天草稿保留");
    textarea.set_cursor(textarea.text().len());
    let shared = dsh_build_tui::SharedState::new();
    dsh_build_tui::tui::handle_key(
        &crossterm::event::KeyEvent::new(KeyCode::Char('r'), crossterm::event::KeyModifiers::ALT),
        &shared,
        &mut textarea,
        &mut model,
    );
    let viewer = model
        .presentation()
        .viewer()
        .expect("Alt+R opened the shared reader in Minimal");
    assert_eq!(
        viewer.title, "✗ 模型错误",
        "the reader title is the specific cause"
    );
    let text = model
        .presentation_mut()
        .viewer_lines(60, 20)
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    let squashed = text
        .replace('▎', "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("");
    assert!(
        squashed.contains("req_abcdef") && squashed.contains("upstreamreturnedaninvalidresponse"),
        "the raw provider detail is readable in Minimal: {text}"
    );
    assert_eq!(textarea.text(), "聊天草稿保留", "the draft is untouched");
    // Esc closes the reader back into Minimal with the draft intact.
    dsh_build_tui::tui::handle_key(
        &crossterm::event::KeyEvent::new(KeyCode::Esc, crossterm::event::KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(
        model.presentation().viewer().is_none(),
        "Esc returns to Minimal"
    );
    assert_eq!(textarea.text(), "聊天草稿保留");
}

#[test]
fn minimal_alt_r_still_prefers_a_newer_assistant_reply() {
    let mut model = minimal();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(&error_event("boom"));
    model.apply(&ev(2, "turn", json!({ "turn": 2 })));
    model.apply(&ev(
        3,
        "assistant_message",
        json!({ "content": "later reply body" }),
    ));
    model.apply(&ev(
        4,
        "turn",
        json!({ "turn": 2, "reason": { "kind": "completed" } }),
    ));
    let mut textarea = TextArea::new();
    let shared = dsh_build_tui::SharedState::new();
    dsh_build_tui::tui::handle_key(
        &crossterm::event::KeyEvent::new(KeyCode::Char('r'), crossterm::event::KeyModifiers::ALT),
        &shared,
        &mut textarea,
        &mut model,
    );
    let text = model
        .presentation_mut()
        .viewer_lines(80, 20)
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("later reply body"), "{text}");
    assert!(!text.contains("✗ 模型错误"), "{text}");
}

#[test]
fn processor_ids_and_lowered_limit_only_appear_in_the_matching_error_reader() {
    for (reason, present, absent) in [
        (
            json!({"kind":"max-tokens","finish":{"kind":"max-tokens","maxTokens":8192,"traceId":"T-37"}}),
            vec!["8192", "T-37"],
            vec!["requestId"],
        ),
        (
            json!({"kind":"max-tokens","finish":{"kind":"max-tokens","requestId":"R-85"}}),
            vec!["R-85"],
            vec!["traceId", "8192", "下调"],
        ),
        (
            json!({"kind":"error","error":{"code":"RATE_LIMIT","message":"Busy","requestId":"R-22","status":429,"maxTokens":444}}),
            vec!["R-22", "429"],
            vec!["traceId", "444"],
        ),
    ] {
        let mut model = minimal();
        model.apply(&ev(1, "turn", json!({"turn":1})));
        model.apply(&ev(2, "turn", json!({"turn":1,"reason":reason})));
        let rows = take_error_rows(&mut model, 37);
        assert!(
            rows.iter()
                .all(|line| unicode_width::UnicodeWidthStr::width(line.as_str()) <= 37),
            "{rows:?}"
        );
        assert!(!rows.join("").contains("Id"));
        handle_key(
            &KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL),
            &SharedState::new(),
            &mut TextArea::new(),
            &mut model,
        );
        let detail = model
            .fullscreen()
            .viewer()
            .unwrap()
            .full_document_text()
            .unwrap();
        assert!(
            present.iter().all(|value| detail.contains(value)),
            "{detail}"
        );
        assert!(
            absent.iter().all(|value| !detail.contains(value)),
            "{detail}"
        );
    }
}
