//! Session live-resume regressions: durable turn timing across replay, and the
//! separation between a running turn and a standalone background job.
//!
//! These tests drive the same `PresentationEvent` shapes the plugin emits on a
//! session switch: `session_reset` followed by the complete replay, including a
//! `turn/start` whose envelope `time` is earlier than the rebind.

use dsh_build_tui::dto::{PresentationEvent, kind};
use dsh_build_tui::i18n::{Locale, set_locale};
use dsh_build_tui::tui::TimelineModel;
use serde_json::json;

fn now_ms() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system clock after epoch")
        .as_millis() as f64
}

fn event(seq: u32, event_kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, event_kind, payload)
}

fn control(event_kind: &str, payload: serde_json::Value) -> PresentationEvent {
    event(u32::MAX, event_kind, payload).with_control(true)
}

fn turn_start(seq: u32, turn: u64, time: Option<f64>) -> PresentationEvent {
    let mut event = event(seq, kind::TURN, json!({ "turn": turn }));
    event.time = time;
    event
}

fn turn_end(seq: u32, turn: u64) -> PresentationEvent {
    let mut event = event(
        seq,
        kind::TURN,
        json!({ "turn": turn, "reason": { "kind": "completed" } }),
    );
    event.time = Some(now_ms());
    event
}

fn reset(session: &str) -> PresentationEvent {
    control(
        kind::SESSION_RESET,
        json!({ "sessionId": session, "generation": 1 }),
    )
}

/// Enable the activity label so `turn_status_line` exists (the boot default is
/// owned by the TS status catalog; tests that inspect the timer enable it
/// explicitly, same as batch1_feedback).
fn enable_activity(model: &mut TimelineModel) {
    model.apply(&control(
        kind::STATUS_CONFIG,
        json!({ "version": 2, "items": { "activity": true } }),
    ));
}

fn timer_text(model: &mut TimelineModel) -> String {
    // The running label is localized; these timing regressions assert the
    // numeric anchor, so pin the stable English shape independent of the
    // developer/CI locale.
    set_locale(Locale::En);
    model
        .turn_status_line(160)
        .expect("running turn shows the status row")
        .to_string()
}

#[test]
fn replayed_turn_start_keeps_durable_elapsed_after_session_reset() {
    let start = now_ms() - 42_500.0;
    let mut model = TimelineModel::new();
    enable_activity(&mut model);

    // First bind: the turn began in this process 42.5s ago.
    model.apply(&reset("session-a"));
    model.apply(&turn_start(1, 1, Some(start)));
    assert!(model.turn_status_visible());
    assert!(
        timer_text(&mut model).contains("42s"),
        "first replay anchors at the durable start: {}",
        timer_text(&mut model)
    );

    // Switch away and back: Rust clears the projection, then the complete
    // replay re-delivers the SAME durable turn/start. The timer must continue
    // from the event time, not restart at the rebind instant.
    model.apply(&reset("session-b"));
    assert!(!model.turn_status_visible(), "reset clears the old turn");
    model.apply(&reset("session-a"));
    model.apply(&turn_start(1, 1, Some(start)));
    assert!(model.turn_status_visible());
    let after_switch = timer_text(&mut model);
    assert!(
        after_switch.contains("42s"),
        "switch-back replay must not reset the timer: {after_switch}"
    );

    // A completed turn closes the timer on replay.
    model.apply(&turn_end(2, 1));
    assert!(!model.turn_status_visible(), "turn/end hides the timer");
}

#[test]
fn malformed_and_future_turn_times_degrade_without_panicking() {
    let now = now_ms();
    for (label, time) in [
        ("missing", None),
        ("non-finite", Some(f64::NAN)),
        ("future", Some(now + 60_000.0)),
    ] {
        let mut model = TimelineModel::new();
        enable_activity(&mut model);
        model.apply(&reset("session-a"));
        model.apply(&turn_start(1, 1, time));
        let text = timer_text(&mut model);
        assert!(
            text.contains("0.0s"),
            "{label} time starts at now, not a fabricated elapsed: {text}"
        );
    }

    // An epoch value far outside this platform's monotonic range must not
    // panic; the anchor falls back to now.
    let mut model = TimelineModel::new();
    enable_activity(&mut model);
    model.apply(&reset("session-a"));
    model.apply(&turn_start(1, 1, Some(1.0)));
    assert!(model.turn_status_visible());
}

#[test]
fn background_job_snapshot_never_presents_as_a_running_turn() {
    let mut model = TimelineModel::new();
    model.apply(&reset("session-a"));
    model.apply(&control(
        kind::WORK_SURFACE_SNAPSHOT,
        json!({
            "sessionId": "session-a",
            "generation": 1,
            "revision": 1,
            "initial": true,
            "jobs": [{
                "id": "bash-1",
                "kind": "bash",
                "label": "sleep 60",
                "status": "running", "owner": "session-a", "scope": "current",
                "startedAt": now_ms() - 5_000.0,
                "output": { "total": 0, "earliest": 0 },
            }],
            "subagents": [],
        }),
    ));

    let work = model
        .work_running_line(120)
        .expect("background job summary");
    assert!(
        work.to_string().contains("/team"),
        "the background job has a Team entry: {work}"
    );
    assert!(
        !model.turn_status_visible(),
        "a lone background job must not make the agent look busy/ running a turn"
    );
    assert!(
        model.turn_status_line(120).is_none(),
        "no turn timer without an open turn"
    );
}
