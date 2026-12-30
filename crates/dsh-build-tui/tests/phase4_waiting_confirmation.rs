//! Stage 4 — the waiting-for-confirmation face.
//!
//! Every blocked-on-the-user surface (tool approval, Plan, any
//! AskUserQuestion — active or parked) must show one honest yellow
//! 「等待确认」, and the turn clock must not advance while the user is being
//! waited on. Evidence: TimelineModel state + rendered status lines in both
//! screen modes and in NO_COLOR. Real-terminal colour is an.

use std::time::Duration;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::style::Color;
use serde_json::json;

use dsh_build_tui::SharedState;
use dsh_build_tui::dto::PresentationEvent;
use dsh_build_tui::tui::{TimelineModel, handle_key};
use xai_ratatui_textarea::TextArea;

fn ev(seq: u32, kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn control(kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(u32::MAX, kind, payload).with_control(true)
}

fn enable_activity(model: &mut TimelineModel) {
    model.apply(&control(
        "status_config",
        json!({ "version": 2, "items": { "activity": true } }),
    ));
}

fn running_model(age: Duration) -> TimelineModel {
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    enable_activity(&mut model);
    model.set_turn_started_at_for_test(Some(std::time::Instant::now() - age));
    model
}

fn status_text(model: &mut TimelineModel) -> String {
    model
        .turn_status_line(120)
        .map(|line| line.to_string())
        .unwrap_or_default()
}

fn status_fg(model: &mut TimelineModel) -> Option<Color> {
    model.turn_status_line(120).and_then(|line| {
        line.spans
            .iter()
            .find(|span| !span.content.trim().is_empty())
            .and_then(|span| span.style.fg)
    })
}

fn approval() -> PresentationEvent {
    ev(
        2,
        "approval_request",
        json!({"revision":1, "requestId": "r1", "toolName": "bash", "callId": "c1", "reason": "rm -rf" }),
    ).with_control(true)
}

fn question() -> PresentationEvent {
    control(
        "question",
        json!({
            "revision":1,"phase":"blocking","requestId": "q1",
            "questions": [{
                "id": "dest",
                "question": "选择目录",
                "options": [{ "label": "/tmp" }, { "label": "/repo" }],
            }]
        }),
    )
}

fn plan_review() -> PresentationEvent {
    control(
        "question",
        json!({
            "revision":1,"phase":"blocking","callId":"call-1","requestId": "review-1",
            "questions": [{
                "id": "plan-review",
                "question": "May I proceed?",
                "detail": "# Plan\n\n1. Step",
                "options": [{ "label": "Back to planning" }, { "label": "Ship this" }],
                "intent": { "kind": "plan-review", "approve": "Ship this", "callId": "call-1" }
            }]
        }),
    )
}

#[test]
fn approval_plan_review_and_questions_all_say_waiting_for_confirmation() {
    for (name, event) in [
        ("approval", approval()),
        ("plan review", plan_review()),
        ("question", question()),
    ] {
        let mut model = running_model(Duration::from_secs(20));
        model.apply(&event);
        let text = status_text(&mut model);
        assert!(text.contains("等待确认"), "{name}: {text}");
        assert!(
            !text.contains("运行中"),
            "{name} must not claim running: {text}"
        );
        assert!(
            !text.contains("等待审批"),
            "{name} uses the unified term: {text}"
        );
        assert_eq!(
            status_fg(&mut model),
            Some(dsh_build_tui::theme::palette().warning),
            "{name} is honestly yellow"
        );
    }
}

#[test]
fn a_parked_card_keeps_waiting_confirmation() {
    let mut model = running_model(Duration::from_secs(20));
    model.apply(&approval());
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    handle_key(
        &KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(model.blocking_parked());
    let text = status_text(&mut model);
    assert!(text.contains("等待确认"), "parked still waits: {text}");
    assert_eq!(
        status_fg(&mut model),
        Some(dsh_build_tui::theme::palette().warning)
    );
}

#[test]
fn the_turn_clock_freezes_while_waiting_and_excludes_the_wait_afterwards() {
    // 30s of turn wall time, of which the last 10s were spent on the card.
    let now = std::time::Instant::now();
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    enable_activity(&mut model);
    model.apply(&approval());
    model.set_turn_started_at_for_test(Some(now - Duration::from_secs(30)));
    model.set_turn_wait_clock_for_test(Duration::ZERO, Some(now - Duration::from_secs(10)));
    assert_eq!(
        model.turn_elapsed_display(),
        Some(Duration::from_secs(20)),
        "the clock is frozen at the wait start (no ticking while waiting)"
    );
    let text = status_text(&mut model);
    assert!(
        text.contains("等待确认") && text.contains("20秒"),
        "the displayed elapsed excludes the wait: {text}"
    );

    // The wait ended after 10s: running time is 30 - 10, not 30.
    model.set_turn_wait_clock_for_test(Duration::from_secs(10), None);
    let elapsed = model.turn_elapsed_display().expect("turn running");
    assert!(
        elapsed >= Duration::from_secs(20) && elapsed < Duration::from_secs(21),
        "waiting time is not running time: {elapsed:?}"
    );
}

#[test]
fn the_wait_clock_does_not_carry_into_the_next_turn_or_session() {
    let mut model = running_model(Duration::from_secs(10));
    model.apply(&approval());
    assert!(
        model.turn_wait_clock_for_test().1.is_some(),
        "wait recorded"
    );

    // The card settles: the wait folds into the accumulated total.
    model.apply(
        &ev(
            3,
            "approval_decided",
            json!({"revision":1,"callId":"c1", "requestId": "r1", "outcome": "allowed-once" }),
        )
        .with_control(true),
    );
    assert!(
        model.turn_wait_clock_for_test().1.is_none(),
        "a settled card stops waiting"
    );

    // A new turn starts from zero, so the previous wait cannot leak into it.
    model.apply(&ev(
        4,
        "turn",
        json!({ "turn": 1, "reason": { "kind": "completed" } }),
    ));
    model.apply(&ev(5, "turn", json!({ "turn": 2 })));
    let (total, started) = model.turn_wait_clock_for_test();
    assert_eq!(total, Duration::ZERO);
    assert!(started.is_none());
}

#[test]
fn a_session_reset_clears_the_wait_clock() {
    let mut model = running_model(Duration::from_secs(10));
    model.apply(&approval());
    model.set_turn_wait_clock_for_test(Duration::from_secs(7), Some(std::time::Instant::now()));
    model.reset_session_projection_for_test();
    let (total, started) = model.turn_wait_clock_for_test();
    assert_eq!(total, Duration::ZERO);
    assert!(started.is_none());
}

#[test]
fn minimal_shows_the_same_waiting_label_without_colour() {
    let mut model = running_model(Duration::from_secs(12));
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    model.apply(&question());
    let text = status_text(&mut model);
    assert!(
        text.contains("等待确认"),
        "Minimal carries the same state: {text}"
    );
    // NO_COLOR/Warning collapses to Reset: the wording alone must identify the
    // state (the mechanical SGR check lives in color-env-probe / the PTY leg).
    let mono = dsh_build_tui::theme::Palette::at(dsh_build_tui::theme::ColorSupport::Mono);
    assert_eq!(mono.warning, Color::Reset);
    assert_eq!(
        dsh_build_tui::theme::Palette::at(dsh_build_tui::theme::ColorSupport::TrueColor).warning,
        dsh_build_tui::theme::palette().warning
    );
}

#[test]
fn the_border_label_fits_math_uses_the_frozen_elapsed() {
    let now = std::time::Instant::now();
    let mut model = running_model(Duration::from_secs(600));
    model.set_turn_wait_clock_for_test(Duration::ZERO, Some(now - Duration::from_secs(590)));
    model.apply(&approval());
    // 10 remaining running seconds is a short timer; a wide border must fit.
    assert!(model.border_run_label_fits(60));
    let line = model
        .composer_run_line(60, ratatui::style::Style::default())
        .map(|line| line.to_string())
        .unwrap_or_default();
    assert!(line.contains("等待确认"), "{line}");
}
