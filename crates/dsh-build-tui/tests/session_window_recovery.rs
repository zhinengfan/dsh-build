//! Drive successive window changes and host responses through one TUI loop.

use std::sync::Mutex;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use dsh_build_tui::dto::{PresentationEvent, TuiAction, kind};
use dsh_build_tui::tui::{ActionForwarder, SharedState, TimelineModel, TuiMode};
use serde_json::json;

fn reset(id: &str, generation: u32) -> PresentationEvent {
    PresentationEvent::new(
        u32::MAX,
        kind::SESSION_RESET,
        json!({ "sessionId": id, "generation": generation }),
    )
    .with_control(true)
}

fn user(id: &str, seq: u32, content: &str) -> PresentationEvent {
    let mut event = PresentationEvent::new(seq, kind::USER_MESSAGE, json!({ "content": content }));
    event.session_id = Some(id.into());
    event
}

fn snapshot(id: &str, generation: u32, origin: &str, rows: &[&str]) -> PresentationEvent {
    let events: Vec<_> = rows
        .iter()
        .enumerate()
        .map(|(seq, content)| user(id, seq as u32, content))
        .collect();
    PresentationEvent::new(
        u32::MAX,
        kind::RESYNC,
        json!({ "sessionId": id, "generation": generation, "origin": origin,
                 "fromSeq": 0, "lastSeq": rows.len() - 1, "events": events }),
    )
    .with_control(true)
}

struct Host<'a> {
    shared: &'a SharedState,
    requests: Mutex<Vec<(Option<String>, Option<i64>)>>,
}

impl ActionForwarder for Host<'_> {
    fn forward(&self, action: TuiAction) -> bool {
        if action.r#type == "timeline-toggle" {
            self.shared.quit_requested.store(true, Ordering::SeqCst);
        }
        if action.r#type != "resync" {
            return true;
        }
        let mut requests = self.requests.lock().unwrap();
        requests.push((action.session_id, action.generation));
        let mut ingress = self.shared.ingress.lock().unwrap();
        match requests.len() {
            1 => {
                // An older window's reply reaches ingress before the reset,
                // with a cutoff greater than the target's whole replay.
                ingress.push(snapshot("A", 1, "rust-request", &["A"; 30]));
                ingress.push(reset("B", 2));
                ingress.push(user("B", 0, "B2-prefix"));
                ingress.push(user("B", 3, "B2-deferred"));
            }
            2 => {
                ingress.push(reset("B", 3));
                ingress.push(snapshot("A", 1, "rust-request", &["A"; 30]));
                ingress.push(snapshot("B", 2, "rust-request", &["B2-old"; 30]));
                ingress.push(user("B", 0, "B0"));
                ingress.push(user("B", 3, "B3"));
            }
            3 => {
                ingress.push(snapshot("B", 3, "rust-request", &["B0", "B1"]));
                ingress.push(snapshot(
                    "B",
                    3,
                    "rust-request",
                    &["B0", "B1", "B2", "B3", "B4"],
                ));
            }
            _ => {}
        }
        true
    }
}

#[test]
fn reset_owns_its_gap_and_rejects_old_snapshots_even_for_the_same_session() {
    let shared = SharedState::new();
    let host = Host {
        shared: &shared,
        requests: Mutex::new(Vec::new()),
    };
    {
        let mut ingress = shared.ingress.lock().unwrap();
        ingress.push(reset("A", 1));
        ingress.push(user("A", 0, "A0"));
        ingress.push(user("A", 3, "A3"));
    }
    let result = std::thread::scope(|scope| {
        scope.spawn(|| {
            let deadline = Instant::now() + Duration::from_secs(3);
            let mut host_gap_sent = false;
            while Instant::now() < deadline {
                let mut ingress = shared.ingress.lock().unwrap();
                if ingress.stats().last_seq == Some(4) && !host_gap_sent {
                    // No pending Rust request. This is the host's own recovery lane.
                    ingress.push(snapshot(
                        "B",
                        3,
                        "host-gap",
                        &["B0", "B1", "B2", "B3", "B4", "B5"],
                    ));
                    host_gap_sent = true;
                } else if host_gap_sent && ingress.stats().last_seq == Some(5) {
                    ingress.push(user("B", 6, "B6-live"));
                    ingress.push(
                        PresentationEvent::new(u32::MAX, kind::TIMELINE_TOGGLE, json!({}))
                            .with_control(true),
                    );
                    break;
                }
                drop(ingress);
                std::thread::sleep(Duration::from_millis(5));
            }
            while !shared.quit_requested.load(Ordering::SeqCst) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            shared.quit_requested.store(true, Ordering::SeqCst);
        });
        dsh_build_tui::tui::run_tui_with_mode(&shared, &host, TuiMode::Chat(TimelineModel::new()))
            .unwrap()
    });
    let TuiMode::Chat(model) = result else {
        panic!("chat expected")
    };
    assert_eq!(model.session_id(), Some("B"));
    let rows: Vec<_> = model
        .fullscreen()
        .nodes()
        .iter()
        .map(|node| node.body.as_str())
        .collect();
    assert_eq!(rows, ["B0", "B1", "B2", "B3", "B4", "B5", "B6-live"]);
    assert_eq!(model.applied_seq(), Some(6));
    assert_eq!(
        *host.requests.lock().unwrap(),
        [
            (Some("A".into()), Some(1)),
            (Some("B".into()), Some(2)),
            (Some("B".into()), Some(3)),
        ]
    );
}
