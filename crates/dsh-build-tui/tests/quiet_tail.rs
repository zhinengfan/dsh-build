//! Quiet-tail rendering regression: a final assistant body must become visible
//! without requiring a later user message or structural Timeline append.

use dsh_build_tui::bridge::{Ingress, PushOutcome};
use dsh_build_tui::dto::{PresentationEvent, kind};
use dsh_build_tui::tui::TimelineModel;
use serde_json::json;

fn rendered(model: &mut TimelineModel) -> String {
    model
        .fullscreen_mut()
        .viewport(80, 20)
        .rows
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn cached_stream_node_refreshes_when_final_body_arrives() {
    let mut model = TimelineModel::new();
    model.apply(&PresentationEvent::new(
        1,
        kind::ASSISTANT_CHUNK,
        json!({ "text": "" }),
    ));
    let before = rendered(&mut model);
    assert!(!before.contains("QUIET_TAIL_FINAL"));

    model.apply(&PresentationEvent::new(
        2,
        kind::ASSISTANT_MESSAGE,
        json!({ "content": "QUIET_TAIL_FINAL" }),
    ));
    let after = rendered(&mut model);
    assert!(
        after.contains("QUIET_TAIL_FINAL"),
        "final body must invalidate the already-materialized node cache:\n{after}"
    );
}

#[test]
fn final_after_thinking_collapse_stays_visible_at_follow_tail() {
    let mut ingress = Ingress::new();
    let mut model = TimelineModel::new();
    for seq in 0..60 {
        model.apply(&PresentationEvent::new(
            seq,
            kind::USER_MESSAGE,
            json!({ "content": format!("historical row {seq}: {}", "x".repeat(120)) }),
        ));
    }
    let _history_frame = rendered(&mut model);
    let thinking = "The model is reasoning about the requested exact response. This body is long enough to occupy multiple wrapped rows before it collapses at settle.";

    assert_eq!(
        ingress.push(PresentationEvent::new(
            70,
            kind::ASSISTANT_CHUNK,
            json!({ "text": "QUIET_TAIL_ONE_7391", "thinking": thinking }),
        )),
        PushOutcome::CoalescedDelta,
    );
    assert_eq!(
        ingress.push(PresentationEvent::new(
            71,
            kind::ASSISTANT_MESSAGE,
            json!({ "content": "QUIET_TAIL_ONE_7391", "thinking": thinking }),
        )),
        PushOutcome::Accepted,
    );
    assert_eq!(
        ingress.push(PresentationEvent::new(
            72,
            kind::STEP,
            json!({ "boundary": "end", "turn": 1, "step": 1 })
        )),
        PushOutcome::Accepted,
    );
    assert_eq!(
        ingress.push(PresentationEvent::new(
            73,
            kind::TURN,
            json!({ "turn": 1, "reason": { "kind": "completed" } })
        )),
        PushOutcome::Accepted,
    );

    for event in ingress.drain() {
        model.apply(&event);
    }
    let _stream_frame = rendered(&mut model);
    for event in ingress.drain() {
        model.apply(&event);
    }
    let final_frame = rendered(&mut model);
    assert!(
        final_frame.contains("QUIET_TAIL_ONE_7391"),
        "thinking collapse and settle must keep the final assistant body in the follow viewport:\n{final_frame}"
    );
}

#[test]
fn ingress_delta_then_final_renders_on_second_drain_without_next_user_event() {
    let mut ingress = Ingress::new();
    let mut model = TimelineModel::new();

    assert_eq!(
        ingress.push(PresentationEvent::new(
            1,
            kind::ASSISTANT_CHUNK,
            json!({ "text": "" }),
        )),
        PushOutcome::CoalescedDelta,
    );
    assert_eq!(
        ingress.push(PresentationEvent::new(
            2,
            kind::ASSISTANT_MESSAGE,
            json!({ "content": "QUIET_TAIL_FINAL" }),
        )),
        PushOutcome::Accepted,
    );

    for event in ingress.drain() {
        model.apply(&event);
    }
    let _stream_frame = rendered(&mut model);

    for event in ingress.drain() {
        model.apply(&event);
    }
    assert!(ingress.is_empty());
    let final_frame = rendered(&mut model);
    assert!(
        final_frame.contains("QUIET_TAIL_FINAL"),
        "quiet final must render without a later input event:\n{final_frame}"
    );
}
