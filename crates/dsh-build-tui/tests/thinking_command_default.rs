//! user-level `/thinking on|off` default.
//!
//! The TUI only mirrors the TS user-layer value through the one
//! `display_config` snapshot. These tests pin the rendering semantics:
//! - no persisted user value (`auto`) keeps the existing product behavior
//!   (streaming expanded, settle auto-collapsed);
//! - `expanded` / `collapsed` apply to already-present and future Thinking;
//! - local `e` and bulk Ctrl+E stay explicit overrides;
//! - Minimal prints the non-hidden title when collapsed, full text when
//!   expanded/auto; already-printed scrollback is never rewritten;
//! - session reset keeps the user-level default for the replayed content.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use dsh_build_tui::SharedState;
use dsh_build_tui::dto::PresentationEvent;
use dsh_build_tui::fullscreen::{FullscreenFocus, FullscreenNodeKind};
use dsh_build_tui::tui::{TimelineModel, handle_key};
use serde_json::json;
use xai_ratatui_textarea::TextArea;

fn ev(seq: u32, kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn control(kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(u32::MAX, kind, payload).with_control(true)
}

fn display_config(default: &str) -> PresentationEvent {
    display_config_rev(default, 0)
}

fn display_config_rev(default: &str, revision: u64) -> PresentationEvent {
    control(
        "display_config",
        json!({
            "version": 2,
            "preset": "default",
            "items": {},
            "minimal": { "showTool": true, "showThinking": true },
            "thinking": { "default": default, "revision": revision },
        }),
    )
}

fn legacy_display_config(collapsed: bool) -> PresentationEvent {
    control(
        "display_config",
        json!({
            "version": 2,
            "preset": "default",
            "items": {},
            "minimal": {
                "showTool": true,
                "showThinking": true,
                "thinkingCollapsed": collapsed,
            },
        }),
    )
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn thinking_nodes(model: &TimelineModel) -> Vec<&dsh_build_tui::fullscreen::FullscreenNode> {
    model
        .fullscreen()
        .nodes()
        .iter()
        .filter(|node| node.kind == FullscreenNodeKind::Thinking)
        .collect()
}

fn thinking_collapsed(model: &TimelineModel) -> Vec<bool> {
    thinking_nodes(model)
        .iter()
        .map(|node| node.collapsed)
        .collect()
}

fn stream_thinking(model: &mut TimelineModel, seq: u32, text: &str) {
    model.apply(&ev(seq, "assistant_chunk", json!({ "thinking": text })));
}

fn next_step(model: &mut TimelineModel, seq: u32) {
    model.apply(&ev(
        seq,
        "step",
        json!({ "step": seq, "boundary": "start" }),
    ));
}

fn settle_thinking(model: &mut TimelineModel, seq: u32, text: &str) {
    model.apply(&ev(
        seq,
        "assistant_message",
        json!({ "thinking": text, "content": "answer" }),
    ));
}

#[test]
fn auto_groups_the_stream_and_keeps_it_after_settle() {
    let mut model = TimelineModel::new();
    model.apply(&display_config("auto"));
    stream_thinking(&mut model, 1, "live reasoning");
    let live = frame(&mut model);
    assert!(
        live.contains("思考 × 1") && !live.contains("live reasoning"),
        "{live}"
    );
    settle_thinking(&mut model, 2, "live reasoning");
    let settled = frame(&mut model);
    assert!(
        settled.contains("思考 × 1")
            && settled.contains("answer")
            && !settled.contains("live reasoning"),
        "{settled}"
    );
}

#[test]
fn expanded_applies_to_current_and_future_thinking() {
    let mut model = TimelineModel::new();
    model.apply(&display_config("auto"));
    settle_thinking(&mut model, 1, "already here");
    assert_eq!(thinking_collapsed(&model), vec![true]);

    model.apply(&display_config("expanded"));
    assert_eq!(
        thinking_collapsed(&model),
        vec![false],
        "on expands the current session's existing Thinking"
    );

    next_step(&mut model, 2);
    stream_thinking(&mut model, 3, "next reasoning");
    settle_thinking(&mut model, 4, "next reasoning");
    assert_eq!(
        thinking_collapsed(&model),
        vec![false, false],
        "on keeps future Thinking expanded after settle"
    );
}

#[test]
fn collapsed_applies_to_current_and_future_thinking_with_visible_title() {
    let mut model = TimelineModel::new();
    model.apply(&display_config("auto"));
    stream_thinking(&mut model, 1, "already streaming");
    assert_eq!(thinking_collapsed(&model), vec![false]);

    model.apply(&display_config("collapsed"));
    assert_eq!(
        thinking_collapsed(&model),
        vec![true],
        "off collapses the current session's existing Thinking"
    );
    // The node remains foldable with its title; collapse is not a hide.
    assert!(thinking_nodes(&model)[0].foldable);

    next_step(&mut model, 2);
    stream_thinking(&mut model, 3, "next reasoning");
    assert_eq!(
        thinking_collapsed(&model),
        vec![true, true],
        "off starts future streaming Thinking collapsed"
    );
    settle_thinking(&mut model, 4, "next reasoning");
    assert_eq!(thinking_collapsed(&model), vec![true, true]);
}

fn frame(model: &mut TimelineModel) -> String {
    model
        .fullscreen_mut()
        .viewport(80, 20)
        .rows
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn manual_e_and_ctrl_e_stay_explicit_overrides() {
    let mut model = TimelineModel::new();
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    model.apply(&display_config("collapsed"));
    stream_thinking(&mut model, 1, "manual target");
    manual_expand_under_collapsed(&mut model);
    settle_thinking(&mut model, 2, "manual target");
    assert!(frame(&mut model).contains("manual target"));
    next_step(&mut model, 3);
    stream_thinking(&mut model, 4, "another target");
    let open = frame(&mut model);
    assert!(
        open.contains("manual target")
            && open.contains("answer")
            && !open.contains("another target"),
        "{open}"
    );

    // Ctrl+E is an explicit bulk action: with one expanded node it collapses
    // all current Thinking (the existing all-collapsed→expand rule).
    handle_key(
        &KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    let closed = frame(&mut model);
    assert!(
        !closed.contains("manual target") && !closed.contains("another target"),
        "{closed}"
    );
    handle_key(
        &KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(thinking_collapsed(&model), vec![false, false]);
    // It does not rewrite the user-level default: the next node still follows off.
    settle_thinking(&mut model, 5, "another target");
    next_step(&mut model, 6);
    stream_thinking(&mut model, 7, "third target");
    assert_eq!(thinking_collapsed(&model), vec![false, false, true]);
}

#[test]
fn ctrl_e_only_works_from_timeline_focus_and_is_not_a_composer_chord() {
    let mut model = TimelineModel::new();
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    model.apply(&display_config("collapsed"));
    settle_thinking(&mut model, 1, "focus target");
    assert_eq!(model.fullscreen_focus(), FullscreenFocus::Composer);
    handle_key(
        &KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(
        thinking_collapsed(&model),
        vec![true],
        "Ctrl+E stays Timeline-focus-only; composer focus is untouched"
    );
    model.fullscreen_mut().toggle_focus();
    handle_key(
        &KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(thinking_collapsed(&model), vec![false]);
}

#[test]
fn minimal_off_prints_non_hidden_title_and_on_prints_full_text() {
    let mut model = TimelineModel::new();
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    model.apply(&display_config("collapsed"));
    settle_thinking(&mut model, 1, "secret reasoning body");
    let commits = model.take_commits(80);
    let thinking = commits
        .iter()
        .find(|commit| commit.kind == dsh_build_tui::tui::CommittedKind::Thinking)
        .expect("Thinking commit");
    let text = thinking
        .lines
        .iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("Thinking"), "title is never hidden: {text}");
    assert!(
        text.contains("行") || text.contains("line"),
        "line count shown: {text}"
    );
    assert!(
        !text.contains("secret reasoning body"),
        "off does not print the body: {text}"
    );

    let mut expanded = TimelineModel::new();
    expanded.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    expanded.apply(&display_config("expanded"));
    settle_thinking(&mut expanded, 1, "visible reasoning body");
    let commits = expanded.take_commits(80);
    let thinking = commits
        .iter()
        .find(|commit| commit.kind == dsh_build_tui::tui::CommittedKind::Thinking)
        .expect("Thinking commit");
    let text = thinking
        .lines
        .iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        text.contains("visible reasoning body"),
        "on prints the body: {text}"
    );
}

#[test]
fn legacy_minimal_thinking_collapsed_payload_still_maps() {
    let mut model = TimelineModel::new();
    model.apply(&legacy_display_config(false));
    settle_thinking(&mut model, 1, "legacy expanded");
    assert_eq!(thinking_collapsed(&model), vec![false]);
}

#[test]
fn session_reset_keeps_the_user_default_for_replayed_content() {
    let mut model = TimelineModel::new();
    model.apply(&display_config("expanded"));
    model.reset_session_projection();
    settle_thinking(&mut model, 1, "replayed reasoning");
    assert_eq!(
        thinking_collapsed(&model),
        vec![false],
        "the user-level default survives a session switch and applies to replay"
    );
}

fn manual_expand_under_collapsed(model: &mut TimelineModel) {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    model.fullscreen_mut().toggle_focus();
    handle_key(&key(KeyCode::Char('e')), &shared, &mut textarea, model);
    assert!(frame(model).contains("manual target"), "manual e expands");
}

#[test]
fn unrelated_same_value_snapshot_preserves_manual_fold() {
    let mut model = TimelineModel::new();
    model.apply(&display_config("collapsed"));
    stream_thinking(&mut model, 1, "manual target");
    manual_expand_under_collapsed(&mut model);

    // A normal settings save or host notification re-pushes the same snapshot:
    // same default, same revision. It must not clear the user's manual `e`.
    model.apply(&display_config_rev("collapsed", 0));
    assert!(
        frame(&mut model).contains("manual target"),
        "same-value/same-revision snapshot must preserve the manual pin"
    );

    // The old payload fallback must not reset it either.
    model.apply(&legacy_display_config(true));
    assert!(
        frame(&mut model).contains("manual target"),
        "legacy same-value snapshot must preserve the manual pin"
    );
}

#[test]
fn newer_thinking_revision_reapplies_explicitly_even_with_same_value() {
    let mut model = TimelineModel::new();
    model.apply(&display_config("collapsed"));
    stream_thinking(&mut model, 1, "manual target");
    manual_expand_under_collapsed(&mut model);

    // An explicit `/thinking off` (same value) advances the revision and is
    // allowed to reset the manual pin.
    model.apply(&display_config_rev("collapsed", 1));
    assert!(
        !frame(&mut model).contains("manual target"),
        "a newer /thinking revision re-applies the explicit default"
    );
}

#[test]
fn changed_default_applies_without_a_revision_advance() {
    let mut model = TimelineModel::new();
    model.apply(&display_config("collapsed"));
    stream_thinking(&mut model, 1, "manual target");
    manual_expand_under_collapsed(&mut model);

    // A real default change (e.g. host notification of a profile edit) is not
    // an unrelated same-value snapshot; it may apply to current content.
    model.apply(&display_config_rev("expanded", 0));
    assert!(
        frame(&mut model).contains("manual target"),
        "changed default applies even when the revision did not advance"
    );
}

#[test]
fn stale_lower_revision_does_not_reset_manual_fold() {
    let mut model = TimelineModel::new();
    model.apply(&display_config_rev("collapsed", 2));
    stream_thinking(&mut model, 1, "manual target");
    manual_expand_under_collapsed(&mut model);

    model.apply(&display_config_rev("collapsed", 1));
    assert!(
        frame(&mut model).contains("manual target"),
        "a stale lower revision is ignored and keeps the manual pin"
    );
}
