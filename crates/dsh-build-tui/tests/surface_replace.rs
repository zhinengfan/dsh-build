//! `surfaceOp: replace` acceptance tests (note:
//! `[test: crates/dsh-build-tui/tests/surface_replace.rs]`).
//!
//! Compaction rewrites arrive as a surface event with
//! `surfaceOp: { op: 'replace', startSeq, endSeq }`. In minimal / native scrollback
//! mode the committed history cannot be rewritten in place, so the behavior is
//! (option A): a "surface replaced" marker node is appended at the
//! replace position, then the new version renders as subsequent nodes —
//! append-only, never clear / reprint.

use serde_json::json;

use dsh_build_tui::dto::PresentationEvent;
use dsh_build_tui::tui::{CommittedKind, TimelineModel};

fn ev(seq: u32, kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn minimal_model() -> TimelineModel {
    let mut model = TimelineModel::new();
    model.apply(&ev(u32::MAX, "screen_mode", json!({ "mode": "minimal" })).with_control(true));
    model
}

fn replace_ev(seq: u32, kind: &str, payload: serde_json::Value) -> PresentationEvent {
    let mut e = PresentationEvent::new(seq, kind, payload);
    e.surface_op = Some(json!({ "op": "replace", "startSeq": 1, "endSeq": 4 }));
    e
}

#[test]
fn replace_emits_marker_then_appends_the_new_version() {
    let mut model = minimal_model();
    // Ordinary history before the compaction: the user message and the
    // settle-committed answer both reached the pending batch.
    model.apply(&ev(1, "user_message", json!({ "content": "first ask" })));
    model.apply(&ev(
        2,
        "assistant_message",
        json!({ "content": "first answer" }),
    ));
    let before = model.take_commits(80);
    assert_eq!(
        before.len(),
        2,
        "user + settled answer commit before replace"
    );
    assert_eq!(before[0].kind, CommittedKind::User);
    assert_eq!(before[1].kind, CommittedKind::Assistant);

    // Compaction rewrites the surface: the marker appends at the replace
    // position, and the new version settles immediately above it, in order.
    model.apply(&replace_ev(
        3,
        "assistant_message",
        json!({ "content": "compacted summary" }),
    ));
    let commits = model.peek_commits(80);
    assert_eq!(commits.len(), 2, "marker + new settled version");
    assert_eq!(commits[0].kind, CommittedKind::Marker);
    assert!(
        commits[0].lines[0].to_string().contains("surface replaced"),
        "marker text: {}",
        commits[0].lines[0]
    );
    assert_eq!(commits[1].kind, CommittedKind::Assistant);
    assert!(
        commits[1]
            .lines
            .iter()
            .any(|l| l.to_string().contains("compacted summary"))
    );
    model.apply(&ev(4, "user_message", json!({ "content": "next ask" })));
    let commits = model.peek_commits(80);
    assert_eq!(commits.len(), 3, "marker + new version + user message");
    assert_eq!(commits[0].kind, CommittedKind::Marker);
    assert_eq!(commits[1].kind, CommittedKind::Assistant);
    assert!(
        commits[1]
            .lines
            .iter()
            .any(|l| l.to_string().contains("compacted summary"))
    );
    assert_eq!(commits[2].kind, CommittedKind::User);

    // Committed history is untouched: the earlier blocks were already printed
    // once (print-once) and are NOT re-emitted or cleared.
    model.ack_commits();
    assert!(
        model.peek_commits(80).is_empty(),
        "no re-emission after ack"
    );
    assert_eq!(
        model.committed_count(),
        5,
        "user + marker + previous + new + user"
    );
}

#[test]
fn replace_on_user_message_also_marks() {
    let mut model = minimal_model();
    model.apply(&replace_ev(
        1,
        "user_message",
        json!({ "content": "second version of the ask" }),
    ));
    let commits = model.take_commits(80);
    assert_eq!(commits.len(), 2);
    assert_eq!(commits[0].kind, CommittedKind::Marker);
    assert_eq!(commits[1].kind, CommittedKind::User);
    // the user commit is [vpad, bubble row, vpad].
    assert!(commits[1].lines[1].to_string().contains("second version"));
}

#[test]
fn plain_append_surface_has_no_marker() {
    let mut model = minimal_model();
    let mut e = PresentationEvent::new(1, "user_message", json!({ "content": "hi" }));
    e.surface_op = Some(json!("append"));
    model.apply(&e);
    let commits = model.take_commits(80);
    assert_eq!(commits.len(), 1);
    assert_eq!(commits[0].kind, CommittedKind::User);
}
