//! in-place `node.seq` mutations keep the `seq_nodes` index in sync.
//!
//! A streaming/assistant merge updates an existing node's source seq without
//! removing/re-adding it. A later `surfaceOp: replace` that names the NEW seq
//! must still find that node. The reference is a direct node scan: every node
//! whose `seq` is the named one must be shadowed, and no other node may change.

use serde_json::json;

use dsh_build_tui::dto::{PresentationEvent, kind};
use dsh_build_tui::tui::TimelineModel;

fn ev(seq: u32, k: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, k, payload)
}

fn replace_naming(seq: u32, shadow: u32) -> PresentationEvent {
    let mut event = ev(seq, kind::USER_MESSAGE, json!({ "content": "compacted" }));
    event.surface_op = Some(json!({ "op": "replace", "startSeq": 1, "endSeq": seq }));
    event.source_event_seqs = Some(vec![shadow]);
    event
}

fn ids_with_seq(model: &TimelineModel, seq: u32) -> Vec<u64> {
    let mut ids: Vec<u64> = model
        .fullscreen()
        .nodes()
        .iter()
        .filter(|node| node.seq == seq)
        .map(|node| node.id)
        .collect();
    ids.sort_unstable();
    ids
}

fn shadowed_ids_with_seq(model: &TimelineModel, seq: u32) -> Vec<u64> {
    let mut ids: Vec<u64> = model
        .fullscreen()
        .nodes()
        .iter()
        .filter(|node| node.seq == seq && node.shadowed)
        .map(|node| node.id)
        .collect();
    ids.sort_unstable();
    ids
}

#[test]
fn streaming_seq_update_then_surface_replace_by_new_seq_matches_a_node_scan() {
    let mut model = TimelineModel::new();
    model.apply(&ev(
        1,
        kind::ASSISTANT_MESSAGE,
        json!({ "content": "start" }),
    ));
    // The streaming merge moves the assistant node's seq to 5 in place.
    model.apply(&ev(
        5,
        kind::ASSISTANT_CHUNK,
        json!({ "text": "grown response" }),
    ));

    let reference = ids_with_seq(&model, 5);
    assert!(
        !reference.is_empty(),
        "the streamed node carries the new seq"
    );
    let unrelated = ids_with_seq(&model, 1);

    // The replace names the NEW seq (5), the one the node was retagged to.
    model.apply(&replace_naming(9, 5));

    assert_eq!(
        shadowed_ids_with_seq(&model, 5),
        reference,
        "the index must resolve the retagged seq to every covered node",
    );
    for id in &unrelated {
        assert!(
            !model
                .fullscreen()
                .nodes()
                .iter()
                .any(|node| node.id == *id && node.shadowed),
            "a node no longer carrying the named seq must not be shadowed",
        );
    }
}

#[test]
fn streaming_seq_update_keeps_the_old_seq_from_matching_the_node() {
    let mut model = TimelineModel::new();
    model.apply(&ev(
        1,
        kind::ASSISTANT_MESSAGE,
        json!({ "content": "start" }),
    ));
    model.apply(&ev(
        5,
        kind::ASSISTANT_CHUNK,
        json!({ "text": "grown response" }),
    ));

    // A replace naming the OLD seq (1) must not shadow the node now at 5.
    model.apply(&replace_naming(9, 1));
    assert!(
        shadowed_ids_with_seq(&model, 5).is_empty(),
        "the stale seq entry was dropped from the index",
    );
}
