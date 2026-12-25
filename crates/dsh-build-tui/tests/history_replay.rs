use dsh_build_tui::dto::{PresentationEvent, kind};
use dsh_build_tui::tui::TimelineModel;
use dsh_build_tui::tui::history_cache::{HistoryCache, PrefixAnchor};
use dsh_build_tui::{HistoryBatchOutcome, Ingress};
use serde_json::json;

#[test]
fn multi_chunk_replay_seals_and_restores_a_warm_prefix() {
    let session = "replay";
    let events: Vec<_> = (1..=513)
        .map(|seq| {
            PresentationEvent::new(seq, "user_message", json!({ "content": seq.to_string() }))
                .with_session_address(session)
        })
        .collect();
    let mut ingress = Ingress::new();
    ingress.push(
        PresentationEvent::new(
            u32::MAX,
            kind::SESSION_RESET,
            json!({ "sessionId": session, "generation": 1 }),
        )
        .with_control(true)
        .with_session_address(session),
    );
    assert_eq!(
        ingress.begin_history_batch(session, 1, 513, None),
        HistoryBatchOutcome::Begun
    );
    for chunk in events.chunks(512) {
        assert_eq!(
            ingress.push_history_chunk(session, 1, chunk.to_vec()),
            HistoryBatchOutcome::ChunkAccepted
        );
    }
    let (outcome, sealed) = ingress.seal_history_batch(session, 1);
    assert_eq!(outcome, HistoryBatchOutcome::Sealed);
    ingress.enqueue_sealed(sealed.expect("sealed batch"));
    let _ = ingress.drain_work();

    let mut model = TimelineModel::new();
    model.begin_history_batch_fold();
    let mut live = Ingress::new();
    for event in &events {
        model.apply(event);
        live.push(event.clone());
    }
    model.end_history_batch_fold();
    assert!(live.drain().len() <= events.len());

    let mut cache = HistoryCache::with_defaults();
    let anchor = PrefixAnchor {
        seq: 513,
        kind: "user_message".into(),
        time: None,
    };
    cache.insert(session, 513, anchor, model.take_pure_history());
    let hit = cache.take(session, 513).expect("warm hit");
    assert_eq!(hit.applied_seq, 513);
    let mut restored = TimelineModel::new();
    restored.restore_pure_history(hit.history);
    restored.apply_history_delta(&events, hit.applied_seq);
}
