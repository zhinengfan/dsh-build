//! integration regressions: assistant hierarchy, Minimal turn-head removal,
//! causal order under interjections, and narrow-window rail fallback.

use std::collections::HashMap;

use serde_json::json;

use dsh_build_tui::dto::{PresentationEvent, kind};
use dsh_build_tui::fullscreen::{PresentationModel, ScreenMode};
use dsh_build_tui::tui::TimelineModel;

fn ev(seq: u32, kind_str: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind_str, payload)
}

fn control(kind_str: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(u32::MAX, kind_str, payload).with_control(true)
}

fn items(entries: &[(&str, bool)]) -> HashMap<String, bool> {
    entries
        .iter()
        .map(|(id, on)| ((*id).to_string(), *on))
        .collect()
}

#[test]
fn assistant_has_no_role_title_and_timestamp_rides_first_body_row() {
    let mut model = PresentationModel::new();
    let mut message = ev(
        1,
        kind::ASSISTANT_MESSAGE,
        json!({ "content": "ASSIST-BODY", "usage": { "inputTokens": 3 } }),
    );
    message.time = Some(1_700_000_000_000.0);
    model.apply(&message);
    model.set_display_items(&items(&[("assistant", true), ("messageClock", false)]));
    let without_clock = model.viewport(80, 10).rows;
    let row_off = without_clock
        .iter()
        .find(|line| line.to_string().contains("ASSIST-BODY"))
        .map(|line| line.to_string())
        .expect("assistant body row");
    assert!(
        !row_off.contains("Assistant"),
        "no generic role title: {row_off:?}"
    );
    assert!(
        row_off.contains("✦ ASSIST-BODY"),
        "final assistant renders the star prefix: {row_off:?}"
    );
    assert_eq!(
        unicode_width::UnicodeWidthStr::width(row_off.split_once("ASSIST-BODY").unwrap().0),
        3,
        "final assistant body starts at column 3 (gutter + `✦ `): {row_off:?}"
    );

    model.set_display_items(&items(&[("assistant", true), ("messageClock", true)]));
    let with_clock = model.viewport(80, 10).rows;
    let row_on = with_clock
        .iter()
        .find(|line| line.to_string().contains("ASSIST-BODY"))
        .map(|line| line.to_string())
        .expect("assistant body row with clock");
    assert!(
        row_on.len() > row_off.len(),
        "messageClock timestamp overlays the first body row: {row_on:?} vs {row_off:?}"
    );
    assert_eq!(
        model.copy_text().as_deref(),
        Some("ASSIST-BODY"),
        "copy is the original body only (no timestamp/role)"
    );
}

#[test]
fn minimal_never_prints_turn_heads_live() {
    let mut model = TimelineModel::new();
    model.screen_mode = ScreenMode::Minimal;
    model.apply(&ev(1, kind::TURN, json!({ "turn": 1 })));
    assert!(
        model.peek_commits(80).is_empty(),
        "turn/start emits no print-once TurnHead"
    );
    model.apply(&ev(2, kind::USER_MESSAGE, json!({ "content": "hello" })));
    let commits = model.peek_commits(80);
    assert!(
        commits
            .iter()
            .all(|block| !format!("{:?}", block.kind).contains("Turn")),
        "user block only: {:?}",
        commits.iter().map(|block| block.kind).collect::<Vec<_>>()
    );
}

#[test]
fn mid_turn_interjection_and_stage_reply_keep_real_seq_order() {
    let mut model = PresentationModel::new();
    model.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({ "name": "bash", "callId": "c1", "view": { "card": "terminal", "title": "RUN" } }),
    ));
    model.apply(&ev(
        2,
        kind::USER_MESSAGE,
        json!({ "content": "MID-INTERJECTION" }),
    ));
    model.apply(&ev(
        3,
        kind::ASSISTANT_MESSAGE,
        json!({ "content": "STAGE-REPLY" }),
    ));
    let rows: Vec<String> = model
        .viewport(80, 20)
        .rows
        .iter()
        .map(|l| l.to_string())
        .collect();
    let pos = |needle: &str| rows.iter().position(|row| row.contains(needle));
    let tool = pos("执行 × 1").expect("tool title");
    let mid = pos("MID-INTERJECTION").expect("mid-turn user row");
    let reply = pos("STAGE-REPLY").expect("stage reply row");
    assert!(tool < mid && mid < reply, "seq order preserved: {rows:?}");
}

#[test]
fn narrow_24x4_hides_rail_and_keeps_content_safe() {
    let mut model = TimelineModel::new();
    model.apply(&control(
        kind::DISPLAY_CONFIG,
        json!({
            "preset": "default",
            "items": { "user": true, "assistant": true, "turnBoundary": true },
            "timeline": { "enabled": true }
        }),
    ));
    for turn in 1..=2u64 {
        model.apply(&ev(turn as u32 * 3, kind::TURN, json!({ "turn": turn })));
        model.apply(&ev(
            turn as u32 * 3 + 1,
            kind::USER_MESSAGE,
            json!({ "content": format!("q{turn}") }),
        ));
    }
    let narrow = model.fullscreen_mut().viewport(24, 4);
    assert!(narrow.rail.is_none(), "24 cols never draws the rail");
    assert_eq!(narrow.content_width, 22);
    assert_eq!(narrow.rows.len(), 4);

    let edge = model.fullscreen_mut().viewport(60, 3);
    let rail = edge.rail.as_ref().expect("60x3 is eligible");
    assert_eq!(rail.ticks.len(), 1, "3 rows => one tick + two chevrons");
    assert_eq!(edge.content_width + 1, rail.x);
}

#[test]
fn show_timeline_survives_session_reset_and_turn_boundary_only_hides_marker() {
    let mut model = TimelineModel::new();
    model.apply(&control(
        kind::DISPLAY_CONFIG,
        json!({
            "preset": "default",
            "items": { "user": true, "assistant": true, "turnBoundary": true },
            "timeline": { "enabled": true }
        }),
    ));
    for turn in 1..=2u64 {
        model.apply(&ev(turn as u32 * 4, kind::TURN, json!({ "turn": turn })));
        model.apply(&ev(
            turn as u32 * 4 + 1,
            kind::USER_MESSAGE,
            json!({ "content": format!("q{turn}") }),
        ));
    }
    model.apply(&ev(
        9,
        kind::TURN,
        json!({ "turn": 2, "reason": { "kind": "completed" } }),
    ));
    assert!(model.fullscreen().show_timeline());
    model.reset_session_projection();
    assert!(
        model.fullscreen().show_timeline(),
        "effective UI preference survives a session switch"
    );

    // turnBoundary off hides the completion marker, but hidden anchors remain
    // available for jump/fork.
    model.apply(&control(
        kind::DISPLAY_CONFIG,
        json!({
            "preset": "custom",
            "items": { "turnBoundary": false, "user": true, "assistant": true },
            "timeline": { "enabled": true }
        }),
    ));
    for turn in 1..=2u64 {
        model.apply(&ev(
            20 + turn as u32 * 2,
            kind::TURN,
            json!({ "turn": turn }),
        ));
        model.apply(&ev(
            21 + turn as u32 * 2,
            kind::USER_MESSAGE,
            json!({ "content": format!("r{turn}") }),
        ));
    }
    model.apply(&ev(
        30,
        kind::TURN,
        json!({ "turn": 2, "reason": { "kind": "completed" } }),
    ));
    let rows = model.fullscreen_mut().viewport(80, 30).rows;
    assert!(
        !rows.iter().any(|row| row.to_string().contains("回合完成")),
        "turnBoundary off hides the completion marker"
    );
    assert_eq!(model.fullscreen().turn_count(), 2);
    assert!(model.fullscreen_mut().jump_to_turn_number(2));
}


#[test]
fn timeline_toggle_uses_actual_mode_and_emits_exactly_one_persist_request() {
    // Fullscreen: flip + exactly one persist action (no second authority).
    let mut model = TimelineModel::new();
    assert_eq!(model.screen_mode(), ScreenMode::Fullscreen);
    model.apply(&control(kind::TIMELINE_TOGGLE, json!({})));
    assert!(model.fullscreen().show_timeline());
    let action = model
        .take_pending_timeline_action()
        .expect("Fullscreen toggle emits the persist request");
    assert_eq!(action.r#type, "timeline-toggle");
    assert_eq!(action.values.unwrap()["showTimeline"], true);
    assert!(
        model.take_pending_timeline_action().is_none(),
        "the action is consumed exactly once"
    );

    model.apply(&control(kind::TIMELINE_TOGGLE, json!({})));
    let off = model.take_pending_timeline_action().expect("second toggle");
    assert_eq!(off.r#type, "timeline-toggle");
    assert_eq!(off.values.unwrap()["showTimeline"], false);
    model.apply(&control(
        kind::DISPLAY_CONFIG,
        json!({ "timeline": { "enabled": true } }),
    ));
    model.apply(&control(
        kind::TIMELINE_RESULT,
        json!({
            "outcome": "saved", "enabled": true, "requestId": action.request_id
        }),
    ));
    assert!(!model.fullscreen().show_timeline());
    model.apply(&control(
        kind::TIMELINE_RESULT,
        json!({
            "outcome": "saved", "enabled": false, "requestId": off.request_id
        }),
    ));

    // Fullscreen -> Minimal: the SAME command must not write/flip and must give
    // the honest hint; the mode itself never changes.
    model.apply(&control(kind::SCREEN_MODE, json!({ "mode": "minimal" })));
    let before = model.fullscreen().show_timeline();
    model.apply(&control(kind::TIMELINE_TOGGLE, json!({})));
    assert_eq!(model.screen_mode(), ScreenMode::Minimal);
    assert_eq!(
        model.fullscreen().show_timeline(),
        before,
        "Minimal never flips the persisted preference mirror"
    );
    assert!(
        model.take_pending_timeline_action().is_none(),
        "Minimal never produces a settings write request"
    );
    assert!(
        model
            .transient_notice_text()
            .is_some_and(|text| text.contains("Fullscreen")),
        "Minimal shows a real Fullscreen-only hint"
    );
    // Returning to Fullscreen retires the mode-specific guard hint: it must
    // not claim `/timeline` is unavailable in the mode that is now active.
    model.apply(&control(kind::SCREEN_MODE, json!({ "mode": "fullscreen" })));
    assert!(
        model.transient_notice_text().is_none(),
        "the Minimal-only guard hint must not survive the mode switch"
    );

    // Minimal startup (not "startup mode pretending to be live"): same guard.
    let mut minimal = TimelineModel::new();
    minimal.screen_mode = ScreenMode::Minimal;
    minimal.apply(&control(kind::TIMELINE_TOGGLE, json!({})));
    assert!(!minimal.fullscreen().show_timeline());
    assert!(minimal.take_pending_timeline_action().is_none());
    assert!(minimal.transient_notice_text().is_some());
}

#[test]
fn timeline_result_mirrors_effective_readback_and_reverts_optimistic_flip() {
    let mut model = TimelineModel::new();
    model.apply(&control(kind::TIMELINE_TOGGLE, json!({})));
    assert!(model.fullscreen().show_timeline());
    let action = model.take_pending_timeline_action().unwrap();

    // Save failure/unavailable: host readback is the old effective value.
    model.apply(&control(
        kind::TIMELINE_RESULT,
        json!({ "outcome": "failed", "enabled": false, "requestId": action.request_id }),
    ));
    assert!(!model.fullscreen().show_timeline());
    assert!(!model.presentation().show_timeline());

    // The ordinary display_config readback is authoritative too.
    model.apply(&control(
        kind::DISPLAY_CONFIG,
        json!({ "items": {}, "timeline": { "enabled": true } }),
    ));
    assert!(model.fullscreen().show_timeline());

    // Higher-layer override: user write succeeded, effective stayed off.
    model.apply(&control(
        kind::TIMELINE_RESULT,
        json!({ "outcome": "overridden", "enabled": false }),
    ));
    assert!(!model.fullscreen().show_timeline());

    model.apply(&control(
        kind::TIMELINE_RESULT,
        json!({ "outcome": "saved", "enabled": true }),
    ));
    assert!(model.fullscreen().show_timeline());
}


use dsh_build_tui::i18n::{Locale, k, set_locale, tr};
use ratatui::layout::Rect;

fn arm_saved_timeline_enable(model: &mut TimelineModel) {
    model.apply(&control(kind::TIMELINE_TOGGLE, json!({})));
    let action = model.take_pending_timeline_action().unwrap();
    model.apply(&control(
        kind::TIMELINE_RESULT,
        json!({ "outcome": "saved", "enabled": true, "requestId": action.request_id }),
    ));
}

fn add_turn(model: &mut TimelineModel, turn: u64, seq: u32) {
    model.apply(&ev(seq, kind::TURN, json!({ "turn": turn })));
    model.apply(&ev(
        seq + 1,
        kind::USER_MESSAGE,
        json!({ "content": format!("q{turn}") }),
    ));
}

#[test]
fn timeline_saved_enable_reports_actual_blockers_and_clears_after_change() {
    let mut model = TimelineModel::new();
    // 0 turns: width is fine, turn count is the only real blocker.
    model
        .presentation_mut()
        .set_timeline_rect(Some(Rect::new(0, 0, 80, 20)));
    arm_saved_timeline_enable(&mut model);
    let zero = model.timeline_rail_notice_text().expect("0-turn reason");
    assert!(zero.contains("回合导航刻度已开启"), "{zero}");
    assert!(zero.contains("当前 0 回合（需 ≥2）"), "{zero}");
    assert!(!zero.contains("宽度"), "width is fine at 80 cols: {zero}");
    assert!(model.fullscreen_mut().viewport(80, 20).rail.is_none());

    // 1 real turn: still one short; the text follows the real anchor count.
    add_turn(&mut model, 1, 10);
    let one = model.timeline_rail_notice_text().expect("1-turn reason");
    assert!(one.contains("当前 1 回合（需 ≥2）"), "{one}");

    // 2 real turns: the rail becomes drawable and the reason disappears.
    add_turn(&mut model, 2, 20);
    let viewport = model.fullscreen_mut().viewport(80, 20);
    assert!(viewport.rail.is_some(), "80x20 + 2 turns draws the rail");
    assert_eq!(
        model.timeline_rail_notice_text(),
        None,
        "a drawn rail is unambiguous success; no reason line"
    );

    // Shrink below 60 columns: the rail is gone and the reason now names the
    // actual current width, never the old turn count.
    model
        .presentation_mut()
        .set_timeline_rect(Some(Rect::new(0, 0, 59, 20)));
    assert!(model.fullscreen_mut().viewport(59, 20).rail.is_none());
    let narrow = model.timeline_rail_notice_text().expect("width reason");
    assert!(narrow.contains("宽度 59 列（需 ≥60）"), "{narrow}");
    assert!(
        !narrow.contains("当前"),
        "turns are no longer a blocker: {narrow}"
    );

    // Grow back: the condition change retires the reason, no stale report.
    model
        .presentation_mut()
        .set_timeline_rect(Some(Rect::new(0, 0, 80, 20)));
    assert!(model.fullscreen_mut().viewport(80, 20).rail.is_some());
    assert_eq!(model.timeline_rail_notice_text(), None);
}

#[test]
fn timeline_blocker_lists_every_real_unmet_condition() {
    let mut model = TimelineModel::new();
    model
        .presentation_mut()
        .set_timeline_rect(Some(Rect::new(0, 0, 40, 2)));
    arm_saved_timeline_enable(&mut model);
    let text = model.timeline_rail_notice_text().expect("multi reason");
    assert!(text.contains("宽度 40 列（需 ≥60）"), "{text}");
    assert!(text.contains("当前 0 回合（需 ≥2）"), "{text}");
    assert!(text.contains("高度 2 行（需 ≥3）"), "{text}");
    assert_eq!(
        text.matches("；").count(),
        2,
        "all reasons joined once: {text}"
    );
}

#[test]
fn timeline_blocker_unknown_geometry_is_not_treated_as_disabled() {
    let mut model = TimelineModel::new();
    arm_saved_timeline_enable(&mut model);
    assert_eq!(
        model.timeline_rail_notice_text(),
        None,
        "no frame geometry yet = unknown, never a fabricated reason"
    );
    model
        .presentation_mut()
        .set_timeline_rect(Some(Rect::new(0, 0, 48, 20)));
    assert!(
        model
            .timeline_rail_notice_text()
            .is_some_and(|text| text.contains("宽度 48")),
        "once the real rect is known, the actual reason appears"
    );
    model.presentation_mut().set_timeline_rect(None);
    assert_eq!(
        model.timeline_rail_notice_text(),
        None,
        "losing geometry returns to unknown, not disabled"
    );
}

#[test]
fn timeline_blocker_requires_saved_enable_and_effective_on() {
    let mut model = TimelineModel::new();
    model
        .presentation_mut()
        .set_timeline_rect(Some(Rect::new(0, 0, 48, 20)));
    arm_saved_timeline_enable(&mut model);
    assert!(model.timeline_rail_notice_text().is_some());

    // A later saved disable retires the reason.
    model.apply(&control(
        kind::TIMELINE_RESULT,
        json!({ "outcome": "saved", "enabled": false }),
    ));
    assert_eq!(model.timeline_rail_notice_text(), None);

    // Failed/overridden outcomes carry their own command_result text and do
    // not arm a rail reason.
    for outcome in ["failed", "overridden", "unavailable"] {
        let mut failed = TimelineModel::new();
        failed
            .presentation_mut()
            .set_timeline_rect(Some(Rect::new(0, 0, 48, 20)));
        failed.apply(&control(
            kind::TIMELINE_RESULT,
            json!({ "outcome": outcome, "enabled": false }),
        ));
        assert_eq!(
            failed.timeline_rail_notice_text(),
            None,
            "{outcome} must not claim an enabled rail"
        );
    }

    // An effective-off display_config snapshot also retires it.
    model.apply(&control(
        kind::TIMELINE_RESULT,
        json!({ "outcome": "saved", "enabled": true }),
    ));
    assert!(model.timeline_rail_notice_text().is_some());
    model.apply(&control(
        kind::DISPLAY_CONFIG,
        json!({ "items": {}, "timeline": { "enabled": false } }),
    ));
    assert_eq!(model.timeline_rail_notice_text(), None);
}

fn armed_rail_model(rect: Rect) -> TimelineModel {
    let mut model = TimelineModel::new();
    model.presentation_mut().set_timeline_rect(Some(rect));
    arm_saved_timeline_enable(&mut model);
    assert!(model.timeline_rail_notice_text().is_some());
    model
}

#[test]
fn timeline_blocker_is_fullscreen_only_and_yields_to_other_surfaces() {
    // A saved toggle reports its current blocker as a transient notice.
    let idle = armed_rail_model(Rect::new(0, 0, 48, 20));
    assert!(
        idle.notice_line()
            .unwrap()
            .to_string()
            .contains("回合导航刻度已开启")
    );

    // Transient notices still outrank it.
    let mut transient = armed_rail_model(Rect::new(0, 0, 48, 20));
    transient.set_transient_notice("另一条提示");
    let line = transient.shortcuts_line(true).expect("transient notice");
    assert!(line.to_string().contains("另一条提示"), "{line:?}");
    assert!(!line.to_string().contains("回合导航刻度已开启"));

    // Approval/question cards own their own key hints.
    let mut card = TimelineModel::new();
    card.apply(
        &ev(
            1,
            kind::APPROVAL_REQUEST,
            json!({"requestId":"ap-test","revision":1, "callId": "call-1", "toolName": "bash" }),
        )
        .with_control(true),
    );
    assert!(card.shortcuts_line(true).is_none());

    // Panels/overlays carry their own footer; the shared bar stays empty.
    let mut panel = TimelineModel::new();
    add_turn(&mut panel, 1, 10);
    add_turn(&mut panel, 2, 20);
    panel.apply(&control(kind::JUMP_PICKER, json!({})));
    assert!(panel.jump_picker_open(), "jump panel opened");
    assert!(
        panel.shortcuts_line(true).is_none(),
        "panel footer owns the bar; no rail reason underneath"
    );

    // Viewer key hints outrank the rail reason.
    let mut viewer = TimelineModel::new();
    viewer.presentation_mut().open_text_viewer("title", "body");
    assert!(viewer.shortcuts_line(true).is_none());

    // Minimal never shows the Fullscreen rail's blocker reason.
    let mut minimal = TimelineModel::new();
    minimal
        .presentation_mut()
        .set_timeline_rect(Some(Rect::new(0, 0, 48, 20)));
    arm_saved_timeline_enable(&mut minimal);
    minimal.screen_mode = ScreenMode::Minimal;
    assert_eq!(minimal.timeline_rail_notice_text(), None);
}

#[test]
fn minimal_timeline_notice_truncates_by_display_width() {
    use unicode_width::UnicodeWidthStr as Width;

    let mut minimal = TimelineModel::new();
    minimal.screen_mode = ScreenMode::Minimal;
    minimal.update_terminal_area(Rect::new(0, 0, 40, 24));
    minimal.apply(&control(kind::TIMELINE_TOGGLE, json!({})));
    let hint = minimal.notice_line().expect("minimal hint").to_string();
    assert!(Width::width(hint.as_str()) <= 40, "{hint:?}");
    assert!(hint.ends_with('…'), "{hint:?}");
    assert!(hint.contains("Fullscreen"), "{hint:?}");
}

#[test]
fn timeline_rail_text_and_titles_are_accurate_in_both_locales() {
    set_locale(Locale::Zh);
    assert_eq!(tr(k::SC_TL_TIMELINE), "显示／隐藏回合导航刻度");
    assert!(tr(k::NOTICE_TIMELINE_FULLSCREEN).contains("Fullscreen"));
    assert!(tr(k::NOTICE_TIMELINE_FULLSCREEN).contains("/fullscreen"));

    let mut zh = TimelineModel::new();
    zh.presentation_mut()
        .set_timeline_rect(Some(Rect::new(0, 0, 48, 20)));
    arm_saved_timeline_enable(&mut zh);
    let zh_text = zh.timeline_rail_notice_text().expect("zh reason");
    assert_eq!(
        zh_text,
        "回合导航刻度已开启 · 宽度 48 列（需 ≥60）；当前 0 回合（需 ≥2）"
    );

    set_locale(Locale::En);
    assert_eq!(tr(k::SC_TL_TIMELINE), "Show/hide turn navigation ticks");
    let mut en = TimelineModel::new();
    en.presentation_mut()
        .set_timeline_rect(Some(Rect::new(0, 0, 48, 20)));
    arm_saved_timeline_enable(&mut en);
    let en_text = en.timeline_rail_notice_text().expect("en reason");
    assert_eq!(
        en_text,
        "Turn ticks on · width 48 (needs ≥60); 0 turns (needs ≥2)"
    );
    set_locale(Locale::Zh);
}
