//! round 2: the replay-tail orphan gate driven
//! through the REAL `run_tui` batch loop.
//!
//! The boot batch (`chat_start` + the replayed log prefix) is larger than the
//! ingress durable capacity (`Ingress::DEFAULT_DURABLE_CAPACITY` = 4096), so
//! the tail is DROPPED and the missing suffix arrives later as a host resync
//! snapshot. Regression pin: a `compaction/start` whose lifecycle end lives in
//! the dropped tail must NOT be judged from the truncated batch tail — the
//! marker stays "压缩中…" while the resync barrier is open, settles from the
//! snapshot suffix, and the orphan resolution fires exactly once afterwards.
//! A lifecycle whose start+replace are in the prefix must NOT have its
//! already-settled "上下文已压缩" marker retitled "压缩中断（未完成）" by the
//! premature resolve (and the real end must not render a second orphan
//! marker). A complete replay batch still resolves at the batch tail
//! (contract §2 log-tail authority), and live batches never resolve
//! mid-stream.
//!
//! The resync snapshots below embed the
//! inner events in the host's PRODUCTION wire shape — hand-built camelCase JSON
//! (`surfaceOp`/`sourceEventSeqs` on the replace), not serde's snake_case
//! rendering of the Rust struct — and the dropped tail carries an
//! envelope-bearing replace that is applied THROUGH the
//! `serde_json::from_value::<PresentationEvent>` parse. The replace-semantics
//! assertions (annotation consumed onto the marker meta line, source shadowed)
//! fail if the `#[serde(rename_all = "camelCase")]` on `PresentationEvent` is
//! removed.
//!
//! Driving pattern: `run_tui_with_mode` runs the real loop body once per
//! `quit_requested`-bounded round and returns the phase, so the test owns
//! the host side (serving the resync snapshot) exactly as the TS host does.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::json;

use dsh_build_tui::dto::{PresentationEvent, TuiAction, kind};
use dsh_build_tui::fullscreen::FullscreenNodeKind;
use dsh_build_tui::tui::{ActionForwarder, SharedState, TuiMode};

/// Collects the actions the loop forwards (the host-side `onAction` stand-in).
#[derive(Default)]
struct ActionCollector {
    actions: Mutex<Vec<TuiAction>>,
}

impl ActionForwarder for ActionCollector {
    fn forward(&self, action: TuiAction) -> bool {
        self.actions.lock().unwrap().push(action);
        true
    }
}

fn ev(seq: u32, kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn chat_start() -> PresentationEvent {
    PresentationEvent::new(
        u32::MAX,
        kind::CHAT_START,
        json!({ "sessionId": "s1", "generation": 1 }),
    )
    .with_control(true)
}

fn marker_titles(model: &ChatModel) -> Vec<String> {
    model
        .fullscreen()
        .nodes()
        .iter()
        .filter(|n| n.kind == FullscreenNodeKind::Marker)
        .map(|n| n.title.to_string())
        .collect()
}

/// Run the real loop for exactly one `quit_requested`-bounded round and
/// return the chat model plus the actions the round forwarded.
type ChatModel = dsh_build_tui::tui::TimelineModel;

fn run_chat_round(
    shared: &SharedState,
    collector: &Arc<ActionCollector>,
    model: ChatModel,
) -> (ChatModel, Vec<TuiAction>) {
    shared
        .quit_requested
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let mode = run_tui_chat(shared, collector, model);
    let actions = std::mem::take(&mut *collector.actions.lock().unwrap());
    (mode, actions)
}

fn run_tui_chat(
    shared: &SharedState,
    collector: &Arc<ActionCollector>,
    model: ChatModel,
) -> ChatModel {
    match dsh_build_tui::tui::run_tui_with_mode(shared, collector.as_ref(), TuiMode::Chat(model))
        .expect("headless round runs")
    {
        TuiMode::Chat(model) => model,
        TuiMode::Picker(_) => panic!("no picker in this fixture"),
    }
}

struct RecoveryHost<'a> {
    shared: &'a SharedState,
    reply: Mutex<Option<PresentationEvent>>,
}

impl ActionForwarder for RecoveryHost<'_> {
    fn forward(&self, action: TuiAction) -> bool {
        if action.r#type == "resync"
            && let Some(reply) = self.reply.lock().unwrap().take()
        {
            self.shared.ingress.lock().unwrap().push(reply);
        }
        true
    }
}

fn run_through_snapshot(replay: Vec<PresentationEvent>, cutoff: u32) -> ChatModel {
    let shared = SharedState::new();
    let host = RecoveryHost {
        shared: &shared,
        reply: Mutex::new(Some(resync_snapshot(&replay[1..], cutoff))),
    };
    for event in replay {
        shared.ingress.lock().unwrap().push(event);
    }
    // The acknowledgement is observable on real Ingress, after the reply has
    // applied in a later drain of the same loop.
    std::thread::scope(|scope| {
        let watchdog = scope.spawn(|| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                if shared.ingress.lock().unwrap().stats().last_seq == Some(cutoff) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            shared.quit_requested.store(true, Ordering::SeqCst);
        });
        let result =
            dsh_build_tui::tui::run_tui_with_mode(&shared, &host, TuiMode::Chat(ChatModel::new()))
                .unwrap();
        watchdog.join().unwrap();
        let TuiMode::Chat(model) = result else {
            panic!("chat expected")
        };
        model
    })
}

/// The boot batch: `chat_start` + a prefix that FILLS the ingress durable
/// capacity, with the WHOLE compaction lifecycle inside the DROPPED tail
/// (seqs 4097.. are overflow-dropped and arrive later via the resync
/// snapshot). seqs: 1 user ask, 2 compaction/start c1, 3..4200 filler, 4201
/// compaction/summary c1, 4202 surface replace (envelope-bearing: `surfaceOp`
/// + `sourceEventSeqs`), 4203 compaction/end c1, 4204 user after compaction.
fn boot_batch_end_in_tail() -> Vec<PresentationEvent> {
    let mut events = vec![chat_start()];
    events.push(ev(1, kind::USER_MESSAGE, json!({ "content": "old ask" })));
    events.push(ev(
        2,
        kind::COMPACTION_START,
        json!({ "compactionId": "c1", "turn": null }),
    ));
    for seq in 3..=4200u32 {
        events.push(ev(
            seq,
            kind::USER_MESSAGE,
            json!({ "content": format!("filler {seq}") }),
        ));
    }
    events.push(ev(
        4201,
        kind::COMPACTION_SUMMARY,
        json!({
            "compactionId": "c1",
            "shadowedSeqs": [1],
            "shadowedTokenCount": 12_300,
            "provider": "deepseek",
            "model": "deepseek-chat",
        }),
    ));
    let mut replace = ev(
        4202,
        kind::USER_MESSAGE,
        json!({ "content": "compacted summary", "id": "u2" }),
    );
    replace.surface_op = Some(json!({ "op": "replace", "startSeq": 1, "endSeq": 1 }));
    replace.source_event_seqs = Some(vec![1]);
    events.push(replace);
    events.push(ev(
        4203,
        kind::COMPACTION_END,
        json!({ "compactionId": "c1", "turn": null }),
    ));
    events.push(ev(
        4204,
        kind::USER_MESSAGE,
        json!({ "content": "after compaction" }),
    ));
    events
}

/// Mirror the PRODUCTION wire shape of one folded inner snapshot event
/// (`toPresentationEvent`/`buildResyncEvent` in
/// packages/dsh-build-plugin/src): a plain camelCase JS object —
/// `seq`/`kind`/`payload` plus optional `time`/`surfaceOp`/`sourceEventSeqs`
/// (`control` exists only on the wrapper). Hand-built `json!` keys, NOT
/// `serde_json::to_value(PresentationEvent)`: plain serde renders the Rust
/// struct's snake_case field names, a shape the production host never sends.
/// The gate tests embedded exactly that snake_case shape and thereby
/// masked the R5T2-02 parse defect (camelCase envelope keys silently dropped
/// by `serde_json::from_value::<PresentationEvent>`); this helper plus the
/// replace-semantics assertions below fail if the serde rename is removed.
fn wire_event(event: &PresentationEvent) -> serde_json::Value {
    let mut wire = json!({
        "seq": event.seq,
        "kind": event.kind,
        "payload": event.payload,
    });
    if let Some(time) = event.time {
        wire["time"] = json!(time);
    }
    if let Some(surface_op) = &event.surface_op {
        wire["surfaceOp"] = surface_op.clone();
    }
    if let Some(source_event_seqs) = &event.source_event_seqs {
        wire["sourceEventSeqs"] = json!(source_event_seqs);
    }
    wire
}

/// The host-side resync snapshot: the full folded log suffix keyed by
/// `fromSeq`/`lastSeq` in the exact production envelope shape (the Rust
/// handler re-derives the safe suffix from its own applied watermark).
fn resync_snapshot(events: &[PresentationEvent], last_seq: u32) -> PresentationEvent {
    let events = events.iter().map(wire_event).collect::<Vec<_>>();
    PresentationEvent::new(
        u32::MAX,
        kind::RESYNC,
        json!({ "sessionId": "s1", "generation": 1, "origin": "rust-request",
            "fromSeq": 0, "lastSeq": last_seq, "events": events }),
    )
    .with_control(true)
}

#[test]
fn replay_batch_with_overflowed_tail_defers_orphan_resolution_until_the_snapshot() {
    let shared = SharedState::new();
    let collector = Arc::new(ActionCollector::default());

    // Push the boot batch exactly like start_tui: BEFORE the loop starts.
    {
        let mut ingress = shared.ingress.lock().unwrap();
        for event in boot_batch_end_in_tail() {
            ingress.push(event);
        }
    }

    // Round 1: the batch drains; the tail was overflow-dropped, so a resync
    // is requested and the batch tail must NOT judge the open compaction.
    let (model, actions) = run_chat_round(&shared, &collector, ChatModel::new());
    assert!(
        actions
            .iter()
            .any(|a| a.r#type == "resync" && a.from_seq == Some(0)),
        "overflow must request the host snapshot: {actions:?}"
    );
    assert_eq!(
        marker_titles(&model),
        vec!["压缩中…"],
        "R5R-01 regression: the dropped-tail batch tail must NOT orphan-settle \
         the open compaction"
    );
    assert!(
        model.fullscreen().replay_tail_orphan_owed(),
        "the tail-orphan resolution stays parked while the tail is withheld"
    );

    // Round 2: the host serves the snapshot suffix; the envelope-bearing
    // replace settles the lifecycle in place, the matched end is a no-op on
    // the title, then the parked resolution fires once (a no-op now).
    let model = run_through_snapshot(boot_batch_end_in_tail(), 4204);
    assert_eq!(
        marker_titles(&model),
        vec!["上下文已压缩"],
        "the real end (from the snapshot suffix) settles the marker in place"
    );
    assert!(
        !model.fullscreen().replay_tail_orphan_owed(),
        "the parked resolution fires exactly once after the snapshot"
    );
    assert_eq!(model.applied_seq(), Some(4204), "watermark rebased");

    // R5T2-02 regression: the replace (camelCase `surfaceOp` +
    // `sourceEventSeqs` in the host JSON) must survive the
    // `serde_json::from_value::<PresentationEvent>` parse and fold as a
    // surface replace. With the serde rename removed, the envelope keys are
    // silently dropped (`#[serde(default)]` → None), the replace degrades to
    // an ordinary user node, the summary annotation is left stashed for the
    // matched end to merge into the marker BODY, and nothing is shadowed.
    let nodes = model.fullscreen().nodes();
    let marker = nodes
        .iter()
        .find(|n| n.kind == FullscreenNodeKind::Marker)
        .expect("the lifecycle marker exists");
    assert_eq!(
        marker.compaction_meta.as_deref(),
        Some("压缩摘要 · deepseek/deepseek-chat · 约 -12.3k tok"),
        "the replace consumed the summary annotation onto its meta line — \
         the snapshot's camelCase envelope keys were parsed"
    );
    assert_eq!(
        marker.body, "以下是 Session Log 的最新 surface 版本。",
        "the annotation was consumed by the replace, not merged into the \
         marker body by the later matched end"
    );
    assert!(
        nodes[0].shadowed,
        "seq 1 (old ask) is shadowed via the parsed sourceEventSeqs"
    );

    // Round 3: idle round — nothing re-resolves, no duplicate markers.
    let (model, _actions) = run_chat_round(&shared, &collector, model);
    assert_eq!(
        marker_titles(&model),
        vec!["上下文已压缩"],
        "no duplicate orphan marker after resolution"
    );
}

#[test]
fn replay_batch_with_overflowed_tail_keeps_a_settled_marker_settled() {
    let shared = SharedState::new();
    let collector = Arc::new(ActionCollector::default());

    // start+replace in the prefix, end in the dropped tail. seqs: 1 user,
    // 2 compaction/start c1, 3 surface replace (shadows seq 1),
    // 4..4100 filler, 4101 compaction/end c1 (dropped).
    let mut events = vec![chat_start()];
    events.push(ev(1, kind::USER_MESSAGE, json!({ "content": "old ask" })));
    events.push(ev(
        2,
        kind::COMPACTION_START,
        json!({ "compactionId": "c1", "turn": null }),
    ));
    let mut replace = ev(
        3,
        kind::USER_MESSAGE,
        json!({ "content": "compacted summary", "id": "u2" }),
    );
    replace.surface_op = Some(json!({ "op": "replace", "startSeq": 1, "endSeq": 1 }));
    replace.source_event_seqs = Some(vec![1]);
    events.push(replace);
    for seq in 4..=4100u32 {
        events.push(ev(
            seq,
            kind::USER_MESSAGE,
            json!({ "content": format!("filler {seq}") }),
        ));
    }
    events.push(ev(
        4101,
        kind::COMPACTION_END,
        json!({ "compactionId": "c1", "turn": null }),
    ));

    {
        let mut ingress = shared.ingress.lock().unwrap();
        for event in &events {
            ingress.push(event.clone());
        }
    }

    // Round 1: the replace already settled the marker "上下文已压缩"; the
    // dropped-tail batch tail must NOT retitle it "压缩中断（未完成）".
    let (model, _actions) = run_chat_round(&shared, &collector, ChatModel::new());
    assert_eq!(
        marker_titles(&model),
        vec!["上下文已压缩"],
        "R5R-01 regression: a settled marker is not retitled by the \
         premature batch-tail resolve"
    );
    assert!(model.fullscreen().replay_tail_orphan_owed());

    // Round 2: the real end arrives via the snapshot and settles in place —
    // no second, duplicate orphan marker.
    let model = run_through_snapshot(events, 4101);
    assert_eq!(
        marker_titles(&model),
        vec!["上下文已压缩"],
        "matched end settles in place; no duplicate orphan marker"
    );
    assert!(!model.fullscreen().replay_tail_orphan_owed());
    assert_eq!(model.applied_seq(), Some(4101));
}

#[test]
fn complete_replay_batch_still_resolves_orphans_at_the_batch_tail() {
    let shared = SharedState::new();
    let collector = Arc::new(ActionCollector::default());

    // Well under capacity: the whole replay is in the batch, so the batch
    // tail IS the log tail (contract §2 log-tail authority).
    {
        let mut ingress = shared.ingress.lock().unwrap();
        ingress.push(chat_start());
        ingress.push(ev(1, kind::USER_MESSAGE, json!({ "content": "ask" })));
        ingress.push(ev(
            2,
            kind::COMPACTION_START,
            json!({ "compactionId": "c1", "turn": null }),
        ));
    }

    let (model, actions) = run_chat_round(&shared, &collector, ChatModel::new());
    assert!(
        !actions.iter().any(|a| a.r#type == "resync"),
        "no overflow, no resync: {actions:?}"
    );
    assert_eq!(
        marker_titles(&model),
        vec!["压缩中断（未完成）"],
        "complete replay: the batch-tail orphan resolution still fires"
    );
    assert!(!model.fullscreen().replay_tail_orphan_owed());
}

#[test]
fn live_batches_never_resolve_mid_stream() {
    let shared = SharedState::new();
    let collector = Arc::new(ActionCollector::default());

    // Live batch (no replay controls): an in-flight compaction must stay
    // pending — no batch tail exists to judge it.
    {
        let mut ingress = shared.ingress.lock().unwrap();
        ingress.push(ev(1, kind::USER_MESSAGE, json!({ "content": "ask" })));
        ingress.push(ev(
            2,
            kind::COMPACTION_START,
            json!({ "compactionId": "c1", "turn": null }),
        ));
    }
    let (model, _actions) = run_chat_round(&shared, &collector, ChatModel::new());
    assert_eq!(
        marker_titles(&model),
        vec!["压缩中…"],
        "live mid-stream compaction stays pending"
    );
    assert!(!model.fullscreen().replay_tail_orphan_owed());

    // Its real end arrives live → settles normally.
    {
        let mut ingress = shared.ingress.lock().unwrap();
        ingress.push(ev(
            3,
            kind::COMPACTION_END,
            json!({ "compactionId": "c1", "turn": null }),
        ));
    }
    let (model, _actions) = run_chat_round(&shared, &collector, model);
    assert_eq!(marker_titles(&model), vec!["上下文已压缩"]);
    assert!(!model.fullscreen().replay_tail_orphan_owed());
}
