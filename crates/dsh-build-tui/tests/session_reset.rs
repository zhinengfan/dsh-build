//! session_reset: in-process session rebind (fork/rewind) clears ALL
//! session-derived state while preserving process/UI preferences.
//!
//! Contract: the `session_reset` control event (Rust `kind::SESSION_RESET`)
//! arrives in the SAME `pushEvents` batch BEFORE the child's initial events.
//! Rust's ingress drains the control tier first, so the reset applies before
//! the child's durable events rebuild the presentation.

use dsh_build_tui::bridge::{Ingress, PushOutcome};
use dsh_build_tui::dto::{PresentationEvent, kind};
use dsh_build_tui::fullscreen::ScreenMode;
use dsh_build_tui::tui::TimelineModel;
use serde_json::json;

/// Build a `session_reset` control event (the shape the TS side emits).
fn reset_event(session_id: &str, generation: u32) -> PresentationEvent {
    PresentationEvent::new(
        u32::MAX,
        "session_reset",
        json!({ "sessionId": session_id, "generation": generation }),
    )
    .with_control(true)
}

#[test]
fn session_reset_clears_presentation_nodes() {
    let mut model = TimelineModel::new();
    // Simulate an active session with several committed turns.
    model.apply(&PresentationEvent::new(
        1,
        "user_message",
        json!({ "content": "turn 1" }),
    ));
    model.apply(&PresentationEvent::new(
        2,
        "assistant_chunk",
        json!({ "content": "response 1", "toolCallId": null, "final": true }),
    ));
    model.apply(&PresentationEvent::new(
        3,
        "user_message",
        json!({ "content": "turn 2" }),
    ));
    model.apply(&PresentationEvent::new(
        4,
        "assistant_chunk",
        json!({ "content": "response 2", "toolCallId": null, "final": true }),
    ));
    assert!(
        model.fullscreen().nodes().len() >= 2,
        "expected committed nodes"
    );

    // Apply the session_reset.
    model.apply(&reset_event("child-session", 2));

    // All session-derived state must be cleared.
    assert_eq!(
        model.fullscreen().nodes().len(),
        0,
        "presentation nodes must be cleared"
    );
    assert!(!model.live_active(), "live viewport must be cleared");
    assert!(
        !model.has_pending_commits(),
        "pending commits must be cleared"
    );
    assert!(!model.has_pending_approval(), "approval must be cleared");
    assert!(!model.has_pending_questions(), "questions must be cleared");
    assert!(
        model.status_snapshot().is_none(),
        "status snapshot must be cleared"
    );
    assert!(model.applied_seq().is_none(), "watermark must be cleared");
    assert!(model.session_cwd().is_none(), "session cwd must be cleared");
    assert!(
        model.image_chips().is_empty(),
        "image chips must be cleared"
    );
    assert_eq!(model.unknown_count, 0, "unknown count must be cleared");
    assert!(
        model.hidden_unknown.is_empty(),
        "hidden unknown must be cleared"
    );
    assert!(
        model.is_model_picker_open() == false,
        "model picker must be cleared"
    );
    assert!(
        model.is_permission_picker_open() == false,
        "permission picker must be cleared"
    );
}

#[test]
fn session_reset_preserves_display_config() {
    let mut model = TimelineModel::new();

    // Set display config (process/UI preference).
    model.apply(&PresentationEvent::new(
        u32::MAX,
        "display_config",
        json!({ "preset": "compact" }),
    ));
    assert_eq!(model.display_preset(), Some("compact"));

    // Simulate an active session.
    model.apply(&PresentationEvent::new(
        1,
        "user_message",
        json!({ "content": "hi" }),
    ));

    // Apply the session_reset.
    model.apply(&reset_event("child", 1));

    // Display preset must be preserved (process/UI preference).
    assert_eq!(
        model.display_preset(),
        Some("compact"),
        "display preset must be preserved"
    );
}

#[test]
fn session_reset_preserves_command_registry() {
    let mut model = TimelineModel::new();

    // Push a command registry.
    model.apply(
        &PresentationEvent::new(
            u32::MAX,
            "commands",
            json!({
                "version": 1,
                "commands": [
                    { "name": "fork", "description": "Fork session" },
                    { "name": "rewind", "description": "Rewind" }
                ]
            }),
        )
        .with_control(true),
    );

    // Simulate an active session.
    model.apply(&PresentationEvent::new(
        1,
        "user_message",
        json!({ "content": "hi" }),
    ));

    // Apply the session_reset.
    model.apply(&reset_event("child", 1));

    // Command registry must be preserved. Typing a matching slash prefix must
    // still expose /fork after the reset.
    model.update_command_menu("/f");
    assert!(
        model.command_menu_rows() > 0,
        "preserved command registry must produce a completion row"
    );
    let rendered = model
        .command_menu_lines(8)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        rendered.contains("/fork"),
        "preserved registry must still contain /fork: {rendered}"
    );
}

#[test]
fn session_reset_then_initial_events_rebuild_prefix() {
    let mut model = TimelineModel::new();

    // Simulate the old session.
    model.apply(&PresentationEvent::new(
        1,
        "user_message",
        json!({ "content": "old turn" }),
    ));
    model.apply(&PresentationEvent::new(
        2,
        "assistant_chunk",
        json!({ "content": "old response", "toolCallId": null, "final": true }),
    ));

    // Apply the session_reset (clears old session).
    model.apply(&reset_event("child-session", 2));
    assert_eq!(
        model.fullscreen().nodes().len(),
        0,
        "old session nodes must be cleared"
    );

    // Apply the child's initial events (the prefix the child inherited).
    model.apply(&PresentationEvent::new(
        1,
        "user_message",
        json!({ "content": "inherited turn 1" }),
    ));
    model.apply(&PresentationEvent::new(
        2,
        "assistant_chunk",
        json!({ "content": "inherited response 1", "toolCallId": null, "final": true }),
    ));

    // The presentation must reflect the child's prefix.
    let nodes = model.fullscreen().nodes();
    assert!(nodes.len() >= 1, "child prefix nodes must exist");
    assert!(
        nodes[0].body.contains("inherited turn 1"),
        "child prefix must show the inherited content"
    );
    assert!(
        !nodes.iter().any(|n| n.body.contains("old turn")),
        "old session content must NOT appear after reset + rebuild"
    );
}

#[test]
fn ingress_generation_barrier_delivers_rewound_prefix_after_high_source_seq() {
    let mut ingress = Ingress::new();
    let mut model = TimelineModel::new();

    // Reproduce the real failure: the source session advanced ingress to a
    // high seq and rendered a later turn B.
    assert_eq!(
        ingress.push(PresentationEvent::new(
            90,
            kind::USER_MESSAGE,
            json!({ "content": "LATE TURN B" }),
        )),
        PushOutcome::Accepted,
    );
    for event in ingress.drain() {
        model.apply(&event);
    }
    assert!(
        model
            .fullscreen()
            .nodes()
            .iter()
            .any(|node| node.body.contains("LATE TURN B"))
    );

    // Production batch order: reset, child prefix, chat_start. The child starts
    // again at seq 0. Without an enqueue-time transport rebase, seq 0/1 are
    // suppressed as duplicates and A disappears from the active Timeline.
    assert_eq!(
        ingress.push(reset_event("rewound-child", 2)),
        PushOutcome::Control
    );
    assert_eq!(
        ingress.push(PresentationEvent::new(
            0,
            kind::USER_MESSAGE,
            json!({ "content": "INHERITED TURN A" }),
        )),
        PushOutcome::Accepted,
    );
    assert_eq!(
        ingress.push(PresentationEvent::new(
            1,
            kind::ASSISTANT_MESSAGE,
            json!({ "content": "A RESPONSE" }),
        )),
        PushOutcome::Accepted,
    );
    assert_eq!(
        ingress.push(
            PresentationEvent::new(
                u32::MAX,
                kind::CHAT_START,
                json!({ "sessionId": "rewound-child" })
            )
            .with_control(true),
        ),
        PushOutcome::Control,
    );
    assert!(!ingress.resync_requested());

    for event in ingress.drain() {
        model.apply(&event);
    }
    let nodes = model.fullscreen().nodes();
    assert!(
        nodes
            .iter()
            .any(|node| node.body.contains("INHERITED TURN A")),
        "rewound prefix A must be delivered after reset"
    );
    assert!(
        !nodes.iter().any(|node| node.body.contains("LATE TURN B")),
        "old-tail B must be absent after reset"
    );
    assert_eq!(model.applied_seq(), Some(1));
}

#[test]
fn session_reset_is_noop_on_fresh_model() {
    // The picker→chat first entry creates a fresh TimelineModel.
    // A session_reset on a fresh model must be a harmless no-op.
    let mut model = TimelineModel::new();
    model.apply(&reset_event("child", 1));

    // All state must still be at defaults.
    assert_eq!(model.fullscreen().nodes().len(), 0);
    assert!(!model.live_active());
    assert!(!model.has_pending_commits());
    assert!(model.applied_seq().is_none());
}

#[test]
fn session_reset_preserves_screen_mode() {
    let mut model = TimelineModel::new();

    // Switch to minimal mode.
    model.apply(
        &PresentationEvent::new(u32::MAX, "screen_mode", json!({ "mode": "minimal" }))
            .with_control(true),
    );

    // Simulate an active session.
    model.apply(&PresentationEvent::new(
        1,
        "user_message",
        json!({ "content": "hi" }),
    ));

    // Apply the session_reset.
    model.apply(&reset_event("child", 1));

    // Screen mode must be preserved (process/UI preference).
    assert_eq!(model.screen_mode(), ScreenMode::Minimal);
}

#[test]
fn session_reset_clears_live_viewport() {
    let mut model = TimelineModel::new();

    // The live viewport is only active in Minimal mode.
    // Switch to Minimal, then apply a chunk.
    model.apply(
        &PresentationEvent::new(u32::MAX, "screen_mode", json!({ "mode": "minimal" }))
            .with_control(true),
    );
    model.apply(&PresentationEvent::new(
        1,
        "assistant_chunk",
        json!({ "text": "partial response" }),
    ));
    assert!(
        model.live_active(),
        "live viewport should be active in minimal mode after assistant_chunk"
    );

    // Apply the session_reset.
    model.apply(&reset_event("child", 1));

    // Live viewport must be cleared.
    assert!(
        !model.live_active(),
        "live viewport must be cleared after reset"
    );
}
