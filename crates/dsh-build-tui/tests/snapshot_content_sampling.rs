//! The TUI snapshot's joined node text is diagnostic-only.
//!
//! The product loop publishes cheap identity/count fields every round and
//! never materializes the expensive joined body. Only an explicit
//! diagnostics read (the sampling request) materializes it, on demand:
//! freshly when the model changed that round or the snapshot holds no
//! content yet, carried over by move on quiet rounds. These tests pin the
//! contract through the real `run_tui` loop:
//!
//! * with the sampling request clear, even a dirty (painting) round keeps
//!   `content` unpopulated — the product loop never pays the cost;
//! * once the request is set, a quiet round materializes the body;
//! * a following quiet round carries the same body over instead of
//!   re-joining;
//! * clearing the request drops the body again.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use serde_json::json;

use dsh_build_tui::dto::{PresentationEvent, TuiAction, kind};
use dsh_build_tui::tui::{ActionForwarder, SharedState, TimelineModel, TuiMode};

#[derive(Default)]
struct Collector {
    actions: Mutex<Vec<TuiAction>>,
}

impl ActionForwarder for Collector {
    fn forward(&self, action: TuiAction) -> bool {
        self.actions.lock().unwrap().push(action);
        true
    }
}

fn deliver_direct(
    shared: &SharedState,
    session: &str,
    generation: u64,
    events: &[PresentationEvent],
) {
    let mut ingress = shared.ingress.lock().unwrap();
    ingress.push(
        PresentationEvent::new(
            u32::MAX,
            kind::SESSION_RESET,
            json!({ "sessionId": session, "generation": generation }),
        )
        .with_control(true),
    );
    ingress.push(
        PresentationEvent::new(
            u32::MAX,
            kind::CHAT_START,
            json!({ "sessionId": session, "generation": generation, "cwd": "/tmp/project" }),
        )
        .with_control(true),
    );
    for event in events {
        ingress.push(event.clone());
    }
}

/// Run one `quit_requested`-bounded round of the real loop.
fn round(shared: &SharedState, collector: &Arc<Collector>, model: TimelineModel) -> TimelineModel {
    shared.quit_requested.store(true, Ordering::SeqCst);
    match dsh_build_tui::tui::run_tui_with_mode(shared, collector.as_ref(), TuiMode::Chat(model))
        .expect("headless round")
    {
        TuiMode::Chat(model) => model,
        TuiMode::Picker(_) => panic!("chat expected"),
    }
}

#[test]
fn content_materializes_only_under_an_explicit_sampling_request() {
    let shared = SharedState::new();
    let collector = Arc::new(Collector::default());
    // A fresh snapshot: no body, no sampling request.
    assert!(shared.tui_snapshot.lock().unwrap().content.is_none());
    assert!(!shared.content_request.load(Ordering::SeqCst));

    // Round 1 paints a session. The round is dirty, but sampling was never
    // requested: the product loop must NOT pay the join cost.
    let message = PresentationEvent::new(
        1,
        kind::USER_MESSAGE,
        json!({ "content": "hello snapshot" }),
    )
    .with_session_address("session-a");
    deliver_direct(&shared, "session-a", 1, &[message]);
    let model = round(&shared, &collector, TimelineModel::new());
    assert_eq!(model.session_id(), Some("session-a"));
    assert!(
        shared.tui_snapshot.lock().unwrap().content.is_none(),
        "a dirty round without a sampling request keeps the body unpopulated"
    );

    // Diagnostics request: even a quiet round must materialize (the
    // debug_stats probe contract).
    shared.content_request.store(true, Ordering::SeqCst);
    let model = round(&shared, &collector, model);
    let sampled = shared
        .tui_snapshot
        .lock()
        .unwrap()
        .content
        .clone()
        .expect("a requested round materializes the body");
    assert!(sampled.contains("hello snapshot"));

    // A following quiet round carries the same body over instead of
    // re-joining it.
    let model = round(&shared, &collector, model);
    assert_eq!(
        shared.tui_snapshot.lock().unwrap().content.as_deref(),
        Some(sampled.as_str()),
        "a quiet requested round carries the previous body over"
    );

    // A dirty round under the request refreshes the body from the model.
    let live = PresentationEvent::new(
        2,
        kind::USER_MESSAGE,
        json!({ "content": "second message" }),
    )
    .with_session_address("session-a");
    shared.ingress.lock().unwrap().push(live);
    let model = round(&shared, &collector, model);
    let refreshed = shared
        .tui_snapshot
        .lock()
        .unwrap()
        .content
        .clone()
        .expect("a dirty requested round refreshes");
    assert!(refreshed.contains("second message"));
    assert_ne!(
        refreshed, sampled,
        "the refresh is a fresh join, not the carried body"
    );

    // Clearing the request drops the body: the product loop is clean again.
    shared.content_request.store(false, Ordering::SeqCst);
    let model = round(&shared, &collector, model);
    assert!(
        shared.tui_snapshot.lock().unwrap().content.is_none(),
        "without the request the body is never carried or re-joined"
    );
}
