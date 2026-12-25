//! Minimal's print-once ledger survives a warm return.
//!
//! Minimal prints into the terminal's own scrollback. A warm switch-back must
//! not re-emit rows the session already printed, so the per-session printed
//! key set must dedupe a replayed prefix. Entering Minimal from a Fullscreen
//! session (no printed ledger yet) is handled by requesting a full replay; the
//! second return then prints nothing new.

use serde_json::json;

use dsh_build_tui::dto::{PresentationEvent, kind};
use dsh_build_tui::tui::TimelineModel;

fn ev(seq: u32, k: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, k, payload)
}

fn reset(seq: u32, session: &str, generation: u64) -> PresentationEvent {
    ev(
        u32::MAX,
        kind::SESSION_RESET,
        json!({ "sessionId": session, "generation": generation }),
    )
    .with_control(true)
}

fn log() -> Vec<PresentationEvent> {
    vec![
        ev(1, kind::USER_MESSAGE, json!({ "content": "first ask" })),
        ev(
            2,
            kind::ASSISTANT_MESSAGE,
            json!({ "content": "first answer" }),
        ),
        ev(3, kind::USER_MESSAGE, json!({ "content": "second ask" })),
        ev(
            4,
            kind::ASSISTANT_MESSAGE,
            json!({ "content": "second answer" }),
        ),
    ]
}

fn minimal_model() -> TimelineModel {
    let mut model = TimelineModel::new();
    model.apply(&ev(u32::MAX, kind::SCREEN_MODE, json!({ "mode": "minimal" })).with_control(true));
    model
}

#[test]
fn a_second_minimal_return_emits_zero_duplicate_bytes() {
    let mut model = minimal_model();
    model.apply(&reset(u32::MAX, "session-a", 1));
    for event in log() {
        model.apply(&event);
    }
    let first = model.take_commits(80);
    assert!(
        !first.is_empty(),
        "the first Minimal pass prints the session"
    );
    model.ack_commits();
    let printed_after_first = model.committed_count();
    assert!(printed_after_first > 0);

    // Warm return (same session, new generation) followed by a full replay of
    // the same log: every row is already in this session's print ledger.
    model.apply(&reset(u32::MAX, "session-a", 2));
    for event in log() {
        model.apply(&event);
    }
    let second = model.take_commits(80);
    assert!(
        second.is_empty(),
        "a repeated Minimal return must emit zero duplicate bytes (got {} rows)",
        second.len(),
    );
    assert_eq!(model.committed_count(), printed_after_first);
}

#[test]
fn a_different_session_gets_its_own_minimal_ledger() {
    let mut model = minimal_model();
    model.apply(&reset(u32::MAX, "session-a", 1));
    for event in log() {
        model.apply(&event);
    }
    model.take_commits(80);
    model.ack_commits();

    model.apply(&reset(u32::MAX, "session-b", 2));
    for event in log() {
        model.apply(&event);
    }
    let session_b = model.take_commits(80);
    assert!(
        !session_b.is_empty(),
        "another session's rows are not suppressed by A's ledger",
    );
}
