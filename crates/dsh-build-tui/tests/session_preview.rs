//! Unit 5B: the optimistic Fullscreen viewport preview.
//!
//! A cold open can paint the tail of an already-projected replay while the
//! host decodes the real log. The preview is a control frame, so it can never
//! become a second message authority:
//!
//! * it paints only in Fullscreen (Minimal's print-once contract never sees
//!   speculative rows);
//! * it never advances the applied-seq watermark and never folds the ↑ prompt
//!   history — the real hydration owns both;
//! * the real `session_reset` for the window replaces it wholesale, and the
//!   empty rollback frame removes it without touching a mounted real replay.

use dsh_build_tui::dto::{PresentationEvent, kind};
use dsh_build_tui::fullscreen::ScreenMode;
use dsh_build_tui::tui::TimelineModel;
use serde_json::json;

fn user(seq: u32, session: &str) -> PresentationEvent {
    PresentationEvent::new(
        seq,
        kind::USER_MESSAGE,
        json!({ "content": format!("message {seq}") }),
    )
    .with_session_address(session)
}

fn preview(session: &str, generation: i64, frames: Vec<PresentationEvent>) -> PresentationEvent {
    let from = frames.first().map(|frame| frame.seq).unwrap_or(0);
    let through = frames.iter().map(|frame| frame.seq).max().unwrap_or(0);
    PresentationEvent::new(
        u32::MAX,
        kind::SESSION_PREVIEW,
        json!({
            "sessionId": session,
            "generation": generation,
            "fromSeq": from,
            "throughSeq": through,
            "events": frames,
        }),
    )
    .with_control(true)
    .with_session_address(session)
}

fn rollback(session: &str, generation: i64) -> PresentationEvent {
    PresentationEvent::new(
        u32::MAX,
        kind::SESSION_PREVIEW_CLEAR,
        json!({ "sessionId": session, "generation": generation }),
    )
    .with_control(true)
    .with_session_address(session)
}

fn reset(session: &str, generation: u64) -> PresentationEvent {
    PresentationEvent::new(
        u32::MAX,
        kind::SESSION_RESET,
        json!({ "sessionId": session, "generation": generation }),
    )
    .with_control(true)
}

/// A source session with one committed turn, as the switch path leaves it.
fn bound_source() -> TimelineModel {
    let mut model = TimelineModel::new();
    model.apply(&reset("source", 1));
    model.apply(&user(1, "source"));
    assert_eq!(model.applied_seq(), Some(1));
    model
}

#[test]
fn a_preview_paints_the_tail_without_moving_the_watermark() {
    let mut model = bound_source();
    model.apply(&preview(
        "target",
        2,
        vec![user(10, "target"), user(11, "target")],
    ));

    assert_eq!(
        model.session_id(),
        Some("target"),
        "the preview binds its window"
    );
    assert!(
        model.fullscreen().nodes().len() >= 2,
        "the checkpoint tail is visible immediately"
    );
    assert_eq!(
        model.applied_seq(),
        None,
        "a preview never advances the durable projection watermark"
    );
    assert!(
        model.prompt_history().is_empty(),
        "↑ history belongs to the real hydration, never the preview"
    );
}

#[test]
fn minimal_drops_the_preview_on_the_floor() {
    let mut model = bound_source();
    model.screen_mode = ScreenMode::Minimal;
    model.apply(&preview("target", 2, vec![user(10, "target")]));
    assert_eq!(
        model.session_id(),
        Some("source"),
        "Minimal keeps its real window"
    );
    assert_eq!(
        model.applied_seq(),
        Some(1),
        "no speculative paint, no reset of the fold"
    );
}

#[test]
fn the_real_reset_replaces_the_preview_with_the_authoritative_replay() {
    let mut model = bound_source();
    model.apply(&preview("target", 2, vec![user(10, "target")]));
    model.apply(&reset("target", 2));
    assert!(
        model.fullscreen().nodes().is_empty(),
        "the reset empties the speculative tail before the replay"
    );
    model.apply(&user(0, "target"));
    assert_eq!(
        model.applied_seq(),
        Some(0),
        "the real replay owns the watermark"
    );
    assert_eq!(
        model.prompt_history().len(),
        1,
        "↑ history is folded exactly once"
    );
    assert_eq!(model.prompt_history()[0], "message 0");

    // A late duplicate preview for the already-mounted window is ignored: it
    // would otherwise wipe the authoritative replay that just landed.
    model.apply(&preview("target", 2, vec![user(10, "target")]));
    assert_eq!(
        model.session_id(),
        Some("target"),
        "the real window stays mounted"
    );
    assert_eq!(
        model.applied_seq(),
        Some(0),
        "the real watermark is untouched"
    );
    assert_eq!(
        model.prompt_history(),
        ["message 0"],
        "↑ history survives the late duplicate"
    );
    assert_eq!(
        model.fullscreen().nodes().len(),
        1,
        "the real replay keeps exactly its one node"
    );
    assert_eq!(
        model.fullscreen().nodes()[0].body,
        "message 0",
        "the late preview cannot replace the real row's text"
    );
}

#[test]
fn a_preview_with_an_invalid_frame_is_a_clean_miss() {
    let mut model = bound_source();
    // A frame outside the declared window, a foreign inner session, and an
    // empty frame set are each fatal to the whole checkpoint.
    for broken in [
        PresentationEvent::new(
            u32::MAX,
            kind::SESSION_PREVIEW,
            json!({
                "sessionId": "target",
                "generation": 2,
                "fromSeq": 10,
                "throughSeq": 11,
                "events": [user(10, "target"), user(12, "target")],
            }),
        )
        .with_control(true)
        .with_session_address("target"),
        PresentationEvent::new(
            u32::MAX,
            kind::SESSION_PREVIEW,
            json!({
                "sessionId": "target",
                "generation": 2,
                "fromSeq": 10,
                "throughSeq": 10,
                "events": [user(10, "other")],
            }),
        )
        .with_control(true)
        .with_session_address("target"),
        PresentationEvent::new(
            u32::MAX,
            kind::SESSION_PREVIEW,
            json!({ "sessionId": "target", "generation": 2, "fromSeq": 0, "throughSeq": 0, "events": [] }),
        )
        .with_control(true)
        .with_session_address("target"),
    ] {
        model.apply(&broken);
        assert_eq!(model.session_id(), Some("source"), "no invalid preview is applied");
        assert_eq!(model.applied_seq(), Some(1));
        assert_eq!(model.fullscreen().nodes().len(), 1);
    }
}

#[test]
fn a_content_less_user_message_frame_is_a_clean_miss() {
    let mut model = bound_source();
    // Mirror the TS checkpoint gate: a `user_message` frame without a
    // non-empty string body paints nothing and must not claim a window —
    // whether the body is missing entirely or the empty string. The frame is
    // otherwise valid, so only the content gate can reject it.
    for broken in [
        PresentationEvent::new(
            u32::MAX,
            kind::SESSION_PREVIEW,
            json!({
                "sessionId": "target",
                "generation": 2,
                "fromSeq": 10,
                "throughSeq": 10,
                "events": [{ "seq": 10, "kind": "user_message", "payload": {} }],
            }),
        )
        .with_control(true)
        .with_session_address("target"),
        PresentationEvent::new(
            u32::MAX,
            kind::SESSION_PREVIEW,
            json!({
                "sessionId": "target",
                "generation": 2,
                "fromSeq": 10,
                "throughSeq": 10,
                "events": [{ "seq": 10, "kind": "user_message", "payload": { "content": "" } }],
            }),
        )
        .with_control(true)
        .with_session_address("target"),
    ] {
        model.apply(&broken);
        assert_eq!(
            model.session_id(),
            Some("source"),
            "a content-less user_message is not applied"
        );
        assert_eq!(model.applied_seq(), Some(1));
        assert_eq!(model.fullscreen().nodes().len(), 1);
    }
}

#[test]
fn a_rollback_frame_clears_the_preview_and_is_a_no_op_after_a_real_replay() {
    let mut model = bound_source();
    model.apply(&preview("target", 2, vec![user(10, "target")]));
    model.apply(&rollback("target", 2));
    assert_eq!(
        model.session_id(),
        Some("target"),
        "identity is the window's, not the paint's"
    );
    assert!(
        model.fullscreen().nodes().is_empty(),
        "the failed resume leaves no speculative rows"
    );

    // The same clear after the real replay has replaced the preview must not
    // erase the source/target the rollback rebind just painted.
    let mut model = bound_source();
    model.apply(&reset("source", 3));
    model.apply(&user(1, "source"));
    model.apply(&rollback("target", 2));
    assert_eq!(
        model.fullscreen().nodes().len(),
        1,
        "no preview mounted, nothing to clear"
    );
}

fn addressed_rollback(session: &str, generation: i64) -> PresentationEvent {
    rollback(session, generation)
}

#[test]
fn a_checkpoint_cannot_carry_window_control_kinds() {
    let mut model = bound_source();
    // repro: a corrupted preview carries a session-start kind WITHOUT the
    // control flag. The full dispatch let it rewrite the mounted window's
    // identity (X/gen9); the durable-kind allowlist rejects the whole
    // checkpoint as a clean miss, so the identity never moves.
    let chat_start = PresentationEvent::new(
        10,
        kind::CHAT_START,
        json!({ "sessionId": "X", "generation": 9 }),
    )
    .with_session_address("target");
    model.apply(&preview("target", 2, vec![chat_start]));
    assert_eq!(model.session_id(), Some("source"), "identity is untouched");
    assert_eq!(model.generation(), Some(1));
    assert_eq!(model.applied_seq(), Some(1));
    assert_eq!(model.fullscreen().nodes().len(), 1);

    // A session_reset frame inside a checkpoint is refused the same way.
    let session_reset = PresentationEvent::new(
        11,
        kind::SESSION_RESET,
        json!({ "sessionId": "Y", "generation": 8 }),
    )
    .with_session_address("target");
    model.apply(&preview(
        "target",
        3,
        vec![user(10, "target"), session_reset],
    ));
    assert_eq!(model.session_id(), Some("source"));
    assert_eq!(model.generation(), Some(1));
    assert_eq!(
        model.fullscreen().nodes().len(),
        1,
        "no speculative row survived the refused checkpoint"
    );
}

#[test]
fn a_reversed_or_duplicated_tail_is_a_clean_miss() {
    let mut model = bound_source();
    // repro: reversed seqs [2, 1] under a declared 1..=2 window. The
    // min/max window check passes; only strict seq ordering catches it.
    let reversed = PresentationEvent::new(
        u32::MAX,
        kind::SESSION_PREVIEW,
        json!({
            "sessionId": "target",
            "generation": 2,
            "fromSeq": 1,
            "throughSeq": 2,
            "events": [user(2, "target"), user(1, "target")],
        }),
    )
    .with_control(true)
    .with_session_address("target");
    model.apply(&reversed);
    assert_eq!(
        model.session_id(),
        Some("source"),
        "a reversed tail is refused"
    );

    // A duplicated seq is refused too (the same log event cannot be folded
    // twice under one window).
    let duplicated = PresentationEvent::new(
        u32::MAX,
        kind::SESSION_PREVIEW,
        json!({
            "sessionId": "target",
            "generation": 2,
            "fromSeq": 1,
            "throughSeq": 1,
            "events": [user(1, "target"), user(1, "target")],
        }),
    )
    .with_control(true)
    .with_session_address("target");
    model.apply(&duplicated);
    assert_eq!(
        model.session_id(),
        Some("source"),
        "a duplicated tail is refused"
    );
    assert_eq!(model.applied_seq(), Some(1));
    assert_eq!(model.fullscreen().nodes().len(), 1);
}

#[test]
fn the_admission_predicate_mirrors_the_apply_guards() {
    // the runtime stash gate asks `session_preview_will_apply` BEFORE it
    // commits the outgoing fold. The predicate must agree with the reducer on
    // every guard, so a rejected preview can never empty the live screen.
    let mut model = bound_source();
    assert!(
        model.session_preview_will_apply(&preview("target", 2, vec![user(10, "target")])),
        "a valid newer window is admitted"
    );
    assert!(
        !model.session_preview_will_apply(&preview("target", 1, vec![user(10, "target")])),
        "a stale generation is refused"
    );
    assert!(
        !model.session_preview_will_apply(&preview("target", 2, vec![])),
        "an empty frame set is refused"
    );
    model.apply(&preview("target", 2, vec![user(10, "target")]));
    assert!(
        !model.session_preview_will_apply(&preview("target", 2, vec![user(10, "target")])),
        "the same window is a duplicate"
    );
    assert!(
        model.session_preview_will_apply(&preview("target", 3, vec![user(11, "target")])),
        "a newer window still applies over a mounted preview"
    );
}

#[test]
fn a_stale_older_generation_preview_cannot_replace_a_newer_mounted_preview() {
    let mut model = bound_source();
    model.apply(&preview(
        "target",
        5,
        vec![user(20, "target"), user(21, "target")],
    ));
    let painted = model.fullscreen().nodes().len();
    assert!(painted >= 2);

    // A late, older switch must not paint over the newer preview.
    model.apply(&preview("target", 4, vec![user(90, "target")]));
    model.apply(&preview("other", 1, vec![user(91, "other")]));
    assert_eq!(model.session_id(), Some("target"));
    assert_eq!(
        model.fullscreen().nodes().len(),
        painted,
        "no stale preview may replace the newer mounted one"
    );
}

#[test]
fn an_addressed_clear_only_removes_its_own_window() {
    let mut model = bound_source();
    model.apply(&preview("target", 5, vec![user(20, "target")]));
    let painted = model.fullscreen().nodes().len();
    // A rollback addressed to another window (or an older generation) is a
    // no-op: a late failure must never wipe a newer window's rows.
    model.apply(&addressed_rollback("other", 5));
    model.apply(&addressed_rollback("target", 4));
    assert_eq!(model.fullscreen().nodes().len(), painted);
    // The exact mounted window still clears.
    model.apply(&addressed_rollback("target", 5));
    assert!(model.fullscreen().nodes().is_empty());
}
