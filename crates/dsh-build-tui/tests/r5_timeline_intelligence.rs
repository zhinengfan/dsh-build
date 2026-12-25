//! Timeline Intelligence acceptance (contract:
//! `docs/architecture.md`).
//!
//! - Compaction lifecycle projection (success / failure / orphan / prune) in
//!   the SINGLE presentation fold, replay == live.
//! - Shadow projection: shadowed nodes render ONE dim placeholder; the Viewer
//!   keeps the full original text ("原文保留" badge); Session Log untouched.
//! - Compaction × branch boundary semantics (contract §3): a child seed either
//!   contains the whole lifecycle or none of it; both replays are honest.
//! - Timestamps (same-day `HH:MM`, cross-day `MM-DD HH:MM`, Viewer full
//!   seconds), Assistant per-step usage/timing metadata row (honest
//!   degradation), request/header change + request/context meta rows, Status
//!   context bar, Timeline rail.
//! - Copy semantics stay exact-text: no timestamps, no metadata, no rail.

use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use dsh_build_tui::dto::{PresentationEvent, kind};
use dsh_build_tui::fullscreen::{FullscreenNodeKind, PresentationModel};
use dsh_build_tui::tui::{CommittedKind, TimelineModel};
use serde_json::json;
use unicode_width::UnicodeWidthStr;

fn ev(seq: u32, kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn control(kind: &str, payload: serde_json::Value) -> PresentationEvent {
    ev(u32::MAX, kind, payload).with_control(true)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

/// Civil date from days since epoch (Howard Hinnant) — the same algorithm the
/// production formatter uses; duplicated here because the helpers are
/// `pub(crate)` and integration tests see only the public surface.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m as u32, d as u32)
}

/// UTC `HH:MM` for an epoch-ms instant (the tests run at tz offset 0).
fn hhmm_utc(epoch_ms: u64) -> String {
    let secs = (epoch_ms / 1000) as i64;
    let (_days, rem) = (secs.div_euclid(86400), secs.rem_euclid(86400));
    let (hh, mm) = (rem / 3600, (rem % 3600) / 60);
    format!("{hh:02}:{mm:02}")
}

/// UTC `MM-DD HH:MM` for an epoch-ms instant.
fn mmdd_hhmm_utc(epoch_ms: u64) -> String {
    let secs = (epoch_ms / 1000) as i64;
    let (days, rem) = (secs.div_euclid(86400), secs.rem_euclid(86400));
    let (_y, m, d) = civil_from_days(days);
    let (hh, mm) = (rem / 3600, (rem % 3600) / 60);
    format!("{m:02}-{d:02} {hh:02}:{mm:02}")
}

/// UTC `YYYY-MM-DD HH:MM:SS` for an epoch-ms instant.
fn full_utc(epoch_ms: u64) -> String {
    let secs = (epoch_ms / 1000) as i64;
    let (days, rem) = (secs.div_euclid(86400), secs.rem_euclid(86400));
    let (y, m, d) = civil_from_days(days);
    let (hh, mm, ss) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    format!("{y:04}-{m:02}-{d:02} {hh:02}:{mm:02}:{ss:02}")
}

/// One summarizing compaction lifecycle over two surface nodes (seqs 1/2):
/// start(3) → summary(4) → replace user/message(5) → end(6). The replace
/// carries the official envelope fields (`surfaceOp`, `sourceEventSeqs`).
fn lifecycle_events(summary_tokens: u64) -> Vec<PresentationEvent> {
    vec![
        ev(1, kind::USER_MESSAGE, json!({ "content": "first ask" })),
        ev(
            2,
            kind::ASSISTANT_MESSAGE,
            json!({ "content": "first answer" }),
        ),
        ev(
            3,
            kind::COMPACTION_START,
            json!({ "compactionId": "c1", "turn": 1 }),
        ),
        ev(
            4,
            kind::COMPACTION_SUMMARY,
            json!({
                "compactionId": "c1",
                "summary": [{"type": "text", "text": "summary"}],
                "shadowedSeqs": [1, 2],
                "shadowedTokenCount": summary_tokens,
                "provider": "deepseek",
                "model": "deepseek-chat",
            }),
        ),
        {
            let mut replace = ev(
                5,
                kind::USER_MESSAGE,
                json!({ "content": "compacted summary", "id": "u2" }),
            );
            replace.surface_op = Some(json!({ "op": "replace", "startSeq": 1, "endSeq": 2 }));
            replace.source_event_seqs = Some(vec![1, 2]);
            replace
        },
        ev(
            6,
            kind::COMPACTION_END,
            json!({ "compactionId": "c1", "turn": 1 }),
        ),
    ]
}

fn replay(events: &[PresentationEvent]) -> PresentationModel {
    let mut model = PresentationModel::new();
    for event in events {
        model.apply(event);
    }
    model
}

fn marker_titles(model: &PresentationModel) -> Vec<String> {
    model
        .nodes()
        .iter()
        .filter(|n| n.kind == FullscreenNodeKind::Marker)
        .map(|n| n.title.to_string())
        .collect()
}


#[test]
fn compaction_success_settles_one_marker_in_place_and_shadows_sources() {
    let model = replay(&lifecycle_events(12_300));

    assert_eq!(
        marker_titles(&model),
        vec!["上下文已压缩"],
        "ONE marker per lifecycle, settled in place"
    );
    let nodes = model.nodes();
    let marker = nodes
        .iter()
        .find(|n| n.kind == FullscreenNodeKind::Marker)
        .unwrap();
    assert_eq!(
        marker.compaction_meta.as_deref(),
        Some("压缩摘要 · deepseek/deepseek-chat · 约 -12.3k tok"),
        "summary annotation rides the marker meta line"
    );
    assert!(!marker.failed);

    // Shadow projection: source nodes marked; bodies preserved untouched
    // (Session Log is the only truth).
    assert!(nodes[0].shadowed && nodes[1].shadowed);
    assert_eq!(nodes[0].body, "first ask");
    assert_eq!(nodes[1].body, "first answer");

    // The replace event's own user/message node is the NEW surface — never
    // shadowed, appended after the settled marker.
    assert!(!nodes[3].shadowed);
    assert_eq!(nodes[3].body, "compacted summary");

    let mut tui = TimelineModel::new();
    for event in lifecycle_events(12_300) {
        tui.apply(&event);
    }
    let rows = tui.fullscreen_mut().viewport(80, 40).rows;
    let texts: Vec<String> = rows.iter().map(|l| l.to_string()).collect();
    assert!(
        texts.iter().any(|t| t.contains("· first ask")),
        "shadow placeholder (user): {texts:?}"
    );
    assert!(
        texts.iter().any(|t| t.contains("· first answer")),
        "shadow placeholder (assistant): {texts:?}"
    );
    assert_eq!(
        texts.iter().filter(|t| t.contains("已压缩")).count(),
        1,
        "{texts:?}"
    );
    assert!(
        texts
            .iter()
            .any(|t| t.contains("上下文已压缩") && t.contains("约 -12.3k tok")),
        "{texts:?}"
    );
    assert!(
        !texts.iter().any(|t| t.contains("deepseek-chat")),
        "{texts:?}"
    );
    assert!(
        !texts.iter().any(|t| t.contains("压缩中…")),
        "pending marker settled, not stacked: {texts:?}"
    );

    // Viewer on a shadowed node keeps the full original text with the
    // 原文保留 badge.
    let mut fs = replay(&lifecycle_events(12_300));
    fs.move_selection(-100); // first projected entry = shadowed user node
    fs.open_viewer();
    assert!(fs.viewer().is_some(), "viewer opened");
    assert_eq!(
        fs.viewer_copy_text().as_deref(),
        Some("first ask"),
        "Viewer shows the original body"
    );
    let viewer_text = fs
        .viewer_lines(80, 40)
        .iter()
        .map(|l| l.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        viewer_text.contains("已压缩 · 原文保留"),
        "badge present: {viewer_text}"
    );
    assert!(viewer_text.contains("first ask"), "original text kept");
}

#[test]
fn replay_and_live_fold_produce_identical_projections() {
    // Live: events applied one-by-one (viewport observations in between must
    // not influence the fold). Replay: same events into a fresh model. The
    // single fold guarantees identical projections.
    let mut live = PresentationModel::new();
    for event in lifecycle_events(500) {
        live.apply(&event);
        let _ = live.nodes().len();
        let _ = live.viewport(80, 10);
    }
    let replayed = replay(&lifecycle_events(500));
    let view = |model: &PresentationModel| {
        model
            .nodes()
            .iter()
            .map(|n| {
                (
                    n.seq,
                    n.kind,
                    n.title.to_string(),
                    n.shadowed,
                    n.compaction_meta.clone(),
                    n.usage_meta.clone(),
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(view(&live), view(&replayed), "replay == live parity");
}

#[test]
fn compaction_failure_retitles_marker_and_merges_summary_annotation() {
    let events = vec![
        ev(1, kind::USER_MESSAGE, json!({ "content": "ask" })),
        ev(
            2,
            kind::COMPACTION_START,
            json!({ "compactionId": "c1", "turn": null }),
        ),
        ev(
            3,
            kind::COMPACTION_SUMMARY,
            json!({
                "compactionId": "c1",
                "summary": [],
                "shadowedTokenCount": 900,
                "provider": "deepseek",
                "model": "deepseek-chat",
            }),
        ),
        ev(
            4,
            kind::COMPACTION_END,
            json!({ "compactionId": "c1", "turn": null, "error": "rate-limited" }),
        ),
    ];
    let model = replay(&events);
    let marker = model
        .nodes()
        .iter()
        .find(|n| n.kind == FullscreenNodeKind::Marker)
        .expect("marker exists");
    assert_eq!(marker.title.as_ref(), "压缩失败：rate-limited");
    assert!(marker.failed);
    assert_eq!(
        marker.body, "压缩摘要 · deepseek/deepseek-chat · 约 -900 tok",
        "unconsumed summary metadata merges into the failure marker body"
    );
}

#[test]
fn compaction_orphan_via_end_seed_and_via_log_tail() {
    // (a) end-seed resolution: an unmatched start at `session/end-seed` is an
    // orphaned lifecycle (official semantics).
    let events = vec![
        ev(1, kind::USER_MESSAGE, json!({ "content": "ask" })),
        ev(
            2,
            kind::COMPACTION_START,
            json!({ "compactionId": "c1", "turn": null }),
        ),
        ev(3, kind::SESSION_END_SEED, json!({})),
    ];
    let model = replay(&events);
    assert_eq!(marker_titles(&model), vec!["压缩中断（未完成）"]);
    assert!(
        model
            .nodes()
            .iter()
            .find(|n| n.kind == FullscreenNodeKind::Marker)
            .unwrap()
            .failed
    );

    // (b) log-tail resolution: a crashed session leaves no end-seed; the
    // replay-tail hook (driven by the replay batch boundary) resolves it.
    let events = vec![
        ev(1, kind::USER_MESSAGE, json!({ "content": "ask" })),
        ev(
            2,
            kind::COMPACTION_START,
            json!({ "compactionId": "c1", "turn": null }),
        ),
    ];
    let mut model = replay(&events);
    assert_eq!(
        marker_titles(&model),
        vec!["压缩中…"],
        "pending inside the fold"
    );
    model.resolve_replay_tail_orphans();
    assert_eq!(marker_titles(&model), vec!["压缩中断（未完成）"]);

    // (c) an orphan end (no matching start) is an honest broken-lifecycle
    // marker; an unrelated still-open start stays pending.
    let events = vec![
        ev(
            1,
            kind::COMPACTION_START,
            json!({ "compactionId": "a", "turn": null }),
        ),
        ev(
            2,
            kind::COMPACTION_END,
            json!({ "compactionId": "b", "turn": null }),
        ),
    ];
    let model = replay(&events);
    assert_eq!(
        marker_titles(&model),
        vec!["压缩中…", "压缩中断（未完成）"],
        "mismatched end renders the broken-lifecycle marker, start stays open"
    );
}

#[test]
fn compaction_with_prune_price_rides_the_replace_marker() {
    // Prune-only compaction: prune(2) → replace(3). Official shadow-price
    // protocol: the replacement pairs with the metering event directly before
    // it, so no separate prune row — the price rides the replace marker's
    // meta line.
    let mut events = vec![
        ev(1, kind::USER_MESSAGE, json!({ "content": "old content" })),
        ev(
            2,
            kind::COMPACTION_PRUNE,
            json!({
                "shadowedRange": { "start": 1, "end": 1 },
                "shadowedSeqs": [1],
                "shadowedTokenCount": 45_600,
            }),
        ),
        {
            let mut replace = ev(
                3,
                kind::USER_MESSAGE,
                json!({ "content": "pruned replacement", "id": "u2" }),
            );
            replace.surface_op = Some(json!({ "op": "replace", "startSeq": 1, "endSeq": 1 }));
            replace.source_event_seqs = Some(vec![1]);
            replace
        },
    ];
    events[1].time = Some(53_040_000.0);
    let mut model = replay(&events);
    let markers: Vec<_> = model
        .nodes()
        .iter()
        .filter(|n| n.kind == FullscreenNodeKind::Marker)
        .collect();
    assert_eq!(markers.len(), 1, "no separate prune marker row");
    assert_eq!(markers[0].title.as_ref(), "上下文已压缩");
    assert_eq!(
        markers[0].compaction_meta.as_deref(),
        Some("已修剪 · 约 -45.6k tok"),
        "prune price rides the replace marker meta line"
    );
    assert!(
        model.nodes()[0].shadowed,
        "source shadowed via sourceEventSeqs"
    );
    let rows = model.viewport(100, 20).rows;
    assert!(
        rows.iter()
            .any(|r| r.to_string().contains("已修剪 · 14:44 · 约 -45.6k tok")),
        "{rows:?}"
    );
    assert!(!rows.iter().any(|r| r.to_string().contains("上下文已压缩")));
    model.move_selection(-100);
    model.move_selection(1);
    model.open_viewer();
    assert!(model.viewer().is_none());
    assert!(model.copy_text().is_none());
}

#[test]
fn orphan_end_merges_the_stale_summary_annotation_into_its_marker_body() {
    // round 2 + its re-check (R5R2-02): a summary annotation
    // left unconsumed by a broken lifecycle must NOT attach to an UNRELATED
    // later replace marker — the orphan end consumes the advisory slot — and
    // it must NOT be silently dropped either: it merges into the orphan
    // marker's Viewer body (contract §2 "无 replace 跟随的 summary 并入失败/
    // 孤儿 marker 的正文"), exactly like the end-seed / log-tail orphan paths.
    let events = vec![
        ev(
            1,
            kind::COMPACTION_SUMMARY,
            json!({
                "compactionId": "c1",
                "shadowedTokenCount": 900,
                "provider": "deepseek",
                "model": "deepseek-chat",
            }),
        ),
        // Orphan end (no matching start): the broken lifecycle's metering
        // metadata merges into the orphan marker body.
        ev(
            2,
            kind::COMPACTION_END,
            json!({ "compactionId": "other", "turn": null }),
        ),
        {
            let mut replace = ev(
                3,
                kind::USER_MESSAGE,
                json!({ "content": "next surface", "id": "u2" }),
            );
            replace.surface_op = Some(json!({ "op": "replace", "startSeq": 1, "endSeq": 1 }));
            replace
        },
    ];
    let model = replay(&events);
    assert_eq!(
        marker_titles(&model),
        vec!["压缩中断（未完成）", "上下文已压缩"],
        "orphan marker + the unrelated replace marker"
    );
    let nodes = model.nodes();
    let orphan = nodes
        .iter()
        .find(|n| n.kind == FullscreenNodeKind::Marker && n.title.as_ref() == "压缩中断（未完成）")
        .expect("orphan marker exists");
    assert_eq!(
        orphan.body, "压缩摘要 · deepseek/deepseek-chat · 约 -900 tok",
        "R5R2-02: the annotation merges into the orphan marker body — \
         visible in the Viewer, not dropped"
    );
    assert_eq!(
        nodes.last().unwrap().compaction_meta,
        None,
        "R5R-06 guarantee kept: the slot is consumed, so the later \
         unrelated replace marker stays clean"
    );
}

#[test]
fn double_start_overwrites_the_single_pending_slot() {
    // Producer-violation edge (advisory SINGLE pending slot, contract
    // design): a second compaction/start before the first settles overwrites
    // the slot, so the FIRST marker can only be resolved by the log tail /
    // end-seed. The single-slot design is accepted; this pins its semantics.
    let events = vec![
        ev(
            1,
            kind::COMPACTION_START,
            json!({ "compactionId": "c1", "turn": null }),
        ),
        ev(
            2,
            kind::COMPACTION_START,
            json!({ "compactionId": "c2", "turn": null }),
        ),
        ev(
            3,
            kind::COMPACTION_END,
            json!({ "compactionId": "c2", "turn": null }),
        ),
    ];
    let mut model = replay(&events);
    assert_eq!(
        marker_titles(&model),
        vec!["压缩中…", "上下文已压缩"],
        "the slot-overwritten first lifecycle stays pending"
    );
    // The log tail / end-seed can never settle it either — the slot overwrite
    // lost its node id (single-slot design; the first marker stays "压缩中…"
    // forever, accepted as an advisory producer-violation edge).
    model.resolve_replay_tail_orphans();
    assert_eq!(
        marker_titles(&model),
        vec!["压缩中…", "上下文已压缩"],
        "the overwritten first marker is not resolvable by the log tail either"
    );
}


#[test]
fn branch_boundary_before_lifecycle_replays_pristine_originals() {
    // Boundary BEFORE the lifecycle (B < start): the child seed replays the
    // pre-compaction originals — no marker, no shadow rows.
    let all = lifecycle_events(12_300);
    let seed = &all[..2]; // user + assistant, before compaction/start
    let model = replay(seed);
    assert!(
        model
            .nodes()
            .iter()
            .all(|n| n.kind != FullscreenNodeKind::Marker),
        "no compaction markers before the boundary"
    );
    assert!(model.nodes().iter().all(|n| !n.shadowed), "no shadow rows");
    assert_eq!(model.nodes()[0].body, "first ask");
}

#[test]
fn branch_boundary_after_lifecycle_replays_parent_projection() {
    // Boundary AFTER the lifecycle (B ≥ end): the child seed folds the same
    // shadow + settled marker as the parent (deterministic replay of a longer
    // prefix — including events after the boundary — is the parent view).
    let mut all = lifecycle_events(12_300);
    all.push(ev(
        7,
        kind::USER_MESSAGE,
        json!({ "content": "after compaction" }),
    ));
    let parent = replay(&all);
    let child = replay(&all[..6]); // seed through compaction/end
    let view = |model: &PresentationModel, take: usize| {
        model
            .nodes()
            .iter()
            .take(take)
            .map(|n| (n.title.to_string(), n.shadowed, n.compaction_meta.clone()))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        view(&parent, 4),
        view(&child, 4),
        "child replay == parent prefix"
    );
    assert!(view(&child, 4).iter().any(|(_, shadowed, _)| *shadowed));
}


fn apply_clock_display(tui: &mut TimelineModel, preset: &str, message_clock: bool) {
    tui.apply(&control(
        "display_config",
        json!({
            "preset": preset,
            "items": { "user": true, "assistant": true, "messageClock": message_clock }
        }),
    ));
}

#[test]
fn user_row_renders_same_day_timestamp_and_hides_without_time() {
    let now = now_ms();
    // No envelope time → no timestamp even when custom messageClock is enabled.
    let mut tui = TimelineModel::new();
    apply_clock_display(&mut tui, "custom", true);
    tui.apply(&ev(1, kind::USER_MESSAGE, json!({ "content": "untimed" })));
    let rows = tui.fullscreen_mut().viewport(80, 10).rows;
    let title_row = rows
        .iter()
        .find(|l| l.to_string().contains("untimed"))
        .unwrap();
    assert!(
        !title_row.to_string().contains(&hhmm_utc(now)),
        "no fabricated time: {title_row:?}"
    );
    assert!(!title_row.to_string().contains(':'), "no timestamp at all");

    // With envelope time and explicit custom messageClock → trailing same-day HH:MM.
    let mut tui = TimelineModel::new();
    apply_clock_display(&mut tui, "custom", true);
    let mut timed = ev(1, kind::USER_MESSAGE, json!({ "content": "timed" }));
    timed.time = Some((now - 60_000) as f64);
    tui.apply(&timed);
    let rows = tui.fullscreen_mut().viewport(80, 10).rows;
    let title_row = rows
        .iter()
        .find(|l| l.to_string().contains("timed"))
        .unwrap();
    assert!(
        title_row.to_string().contains(&hhmm_utc(now - 60_000)),
        "same-day HH:MM trailing: {title_row:?}"
    );

    // Standard presets consume the delivered messageClock flag: default/verbose
    // deliver false (hidden), debug delivers true (shown), and explicit
    // legacy-layer override (default + messageClock: true) is honored.
    for (preset, flag, expected) in [
        ("default", false, false),
        ("verbose", false, false),
        ("debug", true, true),
        ("default", true, true),
    ] {
        apply_clock_display(&mut tui, preset, flag);
        let rows = tui.fullscreen_mut().viewport(80, 10).rows;
        let row = rows
            .iter()
            .find(|l| l.to_string().contains("timed"))
            .unwrap();
        assert_eq!(
            row.to_string().contains(&hhmm_utc(now - 60_000)),
            expected,
            "{preset} preset with messageClock={flag} expected {expected}: {row:?}"
        );
    }

    // Backward-compatibility: un-presetted / missing-key model keeps timestamps visible.
    let mut legacy = PresentationModel::new();
    legacy.apply(&timed);
    let rows = legacy.viewport(80, 10).rows;
    let row = rows
        .iter()
        .find(|l| l.to_string().contains("timed"))
        .unwrap();
    assert!(
        row.to_string().contains(&hhmm_utc(now - 60_000)),
        "missing messageClock key preserves legacy visibility: {row:?}"
    );
}

#[test]
fn cross_day_event_renders_mmdd_hhmm() {
    let now = now_ms();
    let mut tui = TimelineModel::new();
    apply_clock_display(&mut tui, "custom", true);
    let mut old = ev(1, kind::USER_MESSAGE, json!({ "content": "old message" }));
    old.time = Some((now - 48 * 3600 * 1000) as f64);
    tui.apply(&old);
    let rows = tui.fullscreen_mut().viewport(80, 10).rows;
    let title_row = rows
        .iter()
        .find(|l| l.to_string().contains("old message"))
        .unwrap();
    assert!(
        title_row
            .to_string()
            .contains(&mmdd_hhmm_utc(now - 48 * 3600 * 1000)),
        "cross-day MM-DD HH:MM: {title_row:?}"
    );
}

#[test]
fn timezone_offset_shifts_rendered_timestamps() {
    // Fixed epoch (2023-11-14 22:13:20 UTC) — deterministic, no wall-clock
    // dependence. Host offset +60 ("60 minutes behind UTC" = UTC-1):
    // local = event - 60min.
    let event_ms: u64 = 1_700_000_000_000;
    let mut tui = TimelineModel::new();
    apply_clock_display(&mut tui, "custom", true);
    tui.apply(&control(
        "chat_start",
        json!({ "sessionId": "s1", "tzOffsetMinutes": 60 }),
    ));
    let mut event = ev(1, kind::USER_MESSAGE, json!({ "content": "tz message" }));
    event.time = Some(event_ms as f64);
    tui.apply(&event);
    let rows = tui.fullscreen_mut().viewport(80, 10).rows;
    let title_row = rows
        .iter()
        .find(|l| l.to_string().contains("tz message"))
        .unwrap();
    let expected = mmdd_hhmm_utc(event_ms - 60 * 60_000);
    assert!(
        title_row.to_string().contains(&expected),
        "offset-shifted timestamp {expected} in: {title_row:?}"
    );
    // The unshifted UTC rendering must NOT appear.
    assert!(
        !title_row.to_string().contains(&mmdd_hhmm_utc(event_ms)),
        "unshifted rendering absent: {title_row:?}"
    );
}

#[test]
fn viewer_header_shows_full_timestamp_and_usage_metadata() {
    let event_ms: u64 = 1_700_000_000_000;
    let mut model = PresentationModel::new();
    let mut ask = ev(1, kind::USER_MESSAGE, json!({ "content": "ask" }));
    ask.time = Some((event_ms - 120_000) as f64);
    model.apply(&ask);
    let mut answer = ev(
        2,
        kind::ASSISTANT_MESSAGE,
        json!({
            "content": "answer body",
            "usage": {
                "inputTokens": 1234,
                "outputTokens": 56_780,
                "cacheReadTokens": 900,
                "reasoningTokens": 42,
            },
        }),
    );
    answer.time = Some(event_ms as f64);
    model.apply(&answer);
    model.jump_end(); // select the assistant node (trailing entry)
    model.open_viewer();
    let text = model
        .viewer_lines(80, 40)
        .iter()
        .map(|l| l.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        text.contains(&full_utc(event_ms)),
        "Viewer full timestamp: {text}"
    );
    assert!(
        text.contains("↑ 1.2k · ↓ 56.8k · 缓存读 900 · 推理 42"),
        "full usage metadata in Viewer: {text}"
    );
}

#[test]
fn assistant_usage_metadata_row_renders_and_degrades_honestly() {
    let now = now_ms();
    let mut model = PresentationModel::new();
    // Step opens at t-5s; assistant settles at t → 耗时 5.0s.
    let mut step = ev(
        1,
        kind::STEP,
        json!({ "turn": 1, "step": 1, "boundary": "start" }),
    );
    step.time = Some((now - 5_000) as f64);
    model.apply(&step);
    let mut answer = ev(
        2,
        kind::ASSISTANT_MESSAGE,
        json!({
            "content": "the reply",
            "usage": { "inputTokens": 800, "outputTokens": 1_500 },
            "interrupted": true,
        }),
    );
    answer.time = Some(now as f64);
    model.apply(&answer);

    let assistant = &model.nodes()[1];
    assert_eq!(
        assistant.usage_meta.as_deref(),
        Some("↑ 800 · ↓ 1.5k · 耗时 5.0s · 已中断"),
        "usage + durable elapsed + interrupted: {:?}",
        assistant.usage_meta
    );
    // per-step 用量行默认折叠进完成标记——`turnUsage`
    // display 项 on（verbose/debug）才占历史行（行为保留在显式 opt-in）。
    let items: std::collections::HashMap<String, bool> =
        [("turnUsage".to_string(), true)].into_iter().collect();
    model.set_display_items(&items);
    let rows = model.viewport(80, 10).rows;
    let texts: Vec<String> = rows.iter().map(|l| l.to_string()).collect();
    assert!(
        texts
            .iter()
            .any(|t| t.contains("↑ 800 · ↓ 1.5k · 耗时 5.0s · 已中断")),
        "metadata row in viewport with turnUsage on: {texts:?}"
    );
    // Default（无 turnUsage 项）：同一节点折叠，历史无用量行（数据仍在节点，
    // Viewer 恒可读）。
    let default_items: std::collections::HashMap<String, bool> = std::iter::empty().collect();
    model.set_display_items(&default_items);
    let rows = model.viewport(80, 10).rows;
    let texts: Vec<String> = rows.iter().map(|l| l.to_string()).collect();
    assert!(
        !texts
            .iter()
            .any(|t| t.contains("↑ 800 · ↓ 1.5k · 耗时 5.0s · 已中断")),
        "OD-2 default folds the metadata row: {texts:?}"
    );

    // Copy semantics stay exact-text: no metadata, no timestamp.
    let copied = model.copy_text().expect("assistant copy");
    assert_eq!(copied, "the reply", "copy = node body only");

    // Honest degradation: no usage + no interrupted → no metadata row.
    let mut plain = PresentationModel::new();
    plain.apply(&ev(
        1,
        kind::STEP,
        json!({ "turn": 1, "step": 1, "boundary": "start" }),
    ));
    plain.apply(&ev(
        2,
        kind::ASSISTANT_MESSAGE,
        json!({ "content": "no usage" }),
    ));
    assert!(plain.nodes()[1].usage_meta.is_none());
    let rows = plain.viewport(80, 10).rows;
    assert!(
        !rows.iter().any(|l| l.to_string().contains('↑')),
        "no fabricated metadata row"
    );
}


#[test]
fn request_header_change_renders_meta_row_initial_does_not() {
    let mut model = PresentationModel::new();
    model.apply(&ev(
        1,
        kind::REQUEST_HEADER,
        json!({ "reason": "initial", "header": { "config": { "provider": "p", "model": "m" } } }),
    ));
    assert!(
        model.nodes().is_empty(),
        "initial/resume feed Status only, no row"
    );
    model.apply(&ev(
        2,
        kind::REQUEST_HEADER,
        json!({ "reason": "change", "header": { "config": { "provider": "deepseek", "model": "deepseek-reasoner" } } }),
    ));
    assert_eq!(
        model.nodes().last().unwrap().title.as_ref(),
        "模型/配置变更 → deepseek/deepseek-reasoner"
    );
    // Malformed change (missing route) → no row (honest degradation).
    model.apply(&ev(
        3,
        kind::REQUEST_HEADER,
        json!({ "reason": "change", "header": null }),
    ));
    assert_eq!(model.nodes().len(), 1);
}

#[test]
fn request_context_renders_routing_meta_row() {
    let mut model = PresentationModel::new();
    model.apply(&ev(
        1,
        kind::REQUEST_CONTEXT,
        json!({ "provider": "deepseek", "model": "deepseek-chat", "contextWindow": 128_000 }),
    ));
    assert_eq!(
        model.nodes().last().unwrap().title.as_ref(),
        "路由 → deepseek/deepseek-chat · ctx 128000"
    );
    // Absent contextWindow → segment hidden.
    model.apply(&ev(
        2,
        kind::REQUEST_CONTEXT,
        json!({ "provider": "deepseek", "model": "deepseek-chat" }),
    ));
    assert_eq!(
        model.nodes().last().unwrap().title.as_ref(),
        "路由 → deepseek/deepseek-chat"
    );
    // round 2: a malformed payload with NEITHER provider
    // nor model has no route segment — the degenerate "路由 → /" row is
    // hidden entirely (contract: 缺失段隐藏).
    let rows_before = model.nodes().len();
    model.apply(&ev(
        3,
        kind::REQUEST_CONTEXT,
        json!({ "contextWindow": 4096 }),
    ));
    assert_eq!(
        model.nodes().len(),
        rows_before,
        "malformed route (no provider, no model) renders no row"
    );
    // A single missing segment is hidden from the title; the row stays.
    model.apply(&ev(4, kind::REQUEST_CONTEXT, json!({ "provider": "p1" })));
    assert_eq!(model.nodes().last().unwrap().title.as_ref(), "路由 → p1");
    model.apply(&ev(5, kind::REQUEST_CONTEXT, json!({ "model": "m1" })));
    assert_eq!(model.nodes().last().unwrap().title.as_ref(), "路由 → m1");
}

#[test]
fn status_context_bar_renders_contract_style() {
    let mut tui = TimelineModel::new();
    tui.apply(&control(
        "status_config",
        json!({ "version": 2, "items": { "context": true } }),
    ));
    tui.apply(&control(
        "status_snapshot",
        json!({
            "revision": 1, "asOfSeq": 1,
            "values": { "contextPct": 28, "contextUsed": 281_000, "contextMax": 1_048_576 },
        }),
    ));
    let text = tui
        .status_bar_lines(400)
        .iter()
        .map(|l| l.to_string())
        .collect::<Vec<_>>()
        .join(" | ");
    assert!(
        text.contains("上下文 ▓▓▓░░░░░░░ 28% · 281K / 1M"),
        "bar + pct + used/max: {text}"
    );
    // Only pct (no used/max) → bar + pct only.
    tui.apply(&control(
        "status_snapshot",
        json!({ "revision": 2, "asOfSeq": 2, "values": { "contextPct": 62 } }),
    ));
    let text = tui
        .status_bar_lines(400)
        .iter()
        .map(|l| l.to_string())
        .collect::<Vec<_>>()
        .join(" | ");
    assert!(
        text.contains("上下文 ▓▓▓▓▓▓░░░░ 62%"),
        "bar+pct when the denominator is absent: {text}"
    );
    assert!(!text.contains(" / "), "no fabricated denominator: {text}");
    // 100% clamps the bar.
    tui.apply(&control(
        "status_snapshot",
        json!({ "revision": 3, "asOfSeq": 3, "values": { "contextPct": 100 } }),
    ));
    let text = tui
        .status_bar_lines(400)
        .iter()
        .map(|l| l.to_string())
        .collect::<Vec<_>>()
        .join(" | ");
    assert!(text.contains("▓▓▓▓▓▓▓▓▓▓ 100%"), "full bar: {text}");
}


/// replaced the old body-first-column rail glyphs with the independent
/// right-gutter rail. The body must start at its real content column and copy
/// must stay exact text (no glyph, timestamp or pointer).
#[test]
fn body_rows_have_no_leading_rail_glyph_and_copy_stays_clean() {
    let mut model = PresentationModel::new();
    model.apply(&ev(
        1,
        "assistant_message",
        json!({ "content": "hello rail-free body" }),
    ));
    let rows = model.viewport(80, 10).rows;
    let text = rows
        .iter()
        .find(|line| line.to_string().contains("hello"))
        .map(|line| line.to_string())
        .expect("body row");
    assert!(
        text.contains("✦ hello rail-free body"),
        "settled final assistant carries the ✦ anchor: {text:?}"
    );
    let hello_byte = text.find("hello").expect("body text");
    assert_eq!(
        UnicodeWidthStr::width(&text[..hello_byte]),
        3,
        "final assistant body starts at col 3 (gutter 1 + ✦ 2): {text:?}"
    );
    for glyph in ['●', '│', '▶', '✗', '◐', '≡', '·'] {
        assert!(
            !text.starts_with(glyph),
            "no old rail glyph {glyph:?} on body row: {text:?}"
        );
    }
    let copied = model.copy_text().expect("copy text");
    assert_eq!(copied, "hello rail-free body");
}

/// The rail itself is a two-column derived geometry (enabled via the one
/// display_config snapshot); body width reserves exactly those two columns.
#[test]
fn s4_rail_keeps_a_gap_from_the_ordered_timeline() {
    let mut model = PresentationModel::new();
    model.set_show_timeline(true);
    for turn in 1..=4u64 {
        model.apply(&ev(turn as u32 * 4, "turn", json!({ "turn": turn })));
        model.apply(&ev(
            turn as u32 * 4 + 1,
            "user_message",
            json!({ "content": format!("q{turn}") }),
        ));
        model.apply(&ev(
            turn as u32 * 4 + 2,
            "turn",
            json!({ "turn": turn, "reason": { "kind": "completed" } }),
        ));
    }
    let view = model.viewport(80, 10);
    let rail = view.rail.as_ref().expect("rail eligible");
    assert_eq!(view.content_width + 1, rail.x);
    assert_eq!(rail.x, 78);
    assert!(rail.ticks.windows(2).all(|pair| pair[0] < pair[1]));
    assert_eq!(
        rail.hit(78, rail.ticks_y),
        Some(dsh_build_tui::fullscreen::TimelineRailHit::Tick(1))
    );
    assert_eq!(rail.hit(0, rail.ticks_y), None);
}


#[test]
fn minimal_orphan_marker_prints_only_when_compaction_is_open() {
    // A session WITHOUT compaction: end-seed prints nothing.
    let mut tui = TimelineModel::new();
    tui.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    tui.apply(&ev(1, kind::USER_MESSAGE, json!({ "content": "ask" })));
    tui.ack_commits(); // drain the ordinary user commit
    tui.apply(&ev(2, kind::SESSION_END_SEED, json!({})));
    assert!(
        tui.peek_commits(80).is_empty(),
        "no orphan marker without an open compaction"
    );

    // With an open compaction: the orphan marker prints ONCE.
    let mut tui = TimelineModel::new();
    tui.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    tui.apply(&ev(
        1,
        kind::COMPACTION_START,
        json!({ "compactionId": "c1", "turn": null }),
    ));
    tui.apply(&ev(2, kind::SESSION_END_SEED, json!({})));
    let commits = tui.take_commits(80);
    assert_eq!(commits.len(), 1, "exactly the orphan marker: {commits:?}");
    assert_eq!(commits[0].kind, CommittedKind::Marker);
    assert!(commits[0].lines[0].to_string().contains("压缩中断"));
    tui.ack_commits();
    assert!(tui.peek_commits(80).is_empty(), "print-once");
}

#[test]
fn minimal_compaction_failure_prints_once_and_success_stays_quiet() {
    let mut tui = TimelineModel::new();
    tui.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    tui.apply(&ev(
        1,
        kind::COMPACTION_START,
        json!({ "compactionId": "c1", "turn": null }),
    ));
    tui.apply(&ev(
        2,
        kind::COMPACTION_END,
        json!({ "compactionId": "c1", "turn": null, "error": "boom" }),
    ));
    let commits = tui.take_commits(80);
    assert_eq!(commits.len(), 1);
    assert!(commits[0].lines[0].to_string().contains("压缩失败：boom"));

    // Success: no extra marker (the replace line is the Minimal feedback).
    let mut tui = TimelineModel::new();
    tui.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    let mut replace = ev(
        1,
        kind::USER_MESSAGE,
        json!({ "content": "v2", "id": "u2" }),
    );
    replace.surface_op = Some(json!({ "op": "replace", "startSeq": 1, "endSeq": 1 }));
    tui.apply(&ev(
        2,
        kind::COMPACTION_START,
        json!({ "compactionId": "c1", "turn": null }),
    ));
    tui.apply(&replace);
    tui.apply(&ev(
        3,
        kind::COMPACTION_END,
        json!({ "compactionId": "c1", "turn": null }),
    ));
    let commits = tui.take_commits(80);
    assert!(
        commits.iter().all(|c| c.kind != CommittedKind::Marker
            || c.lines[0].to_string().contains("surface replaced")),
        "success prints no compaction failure/orphan marker: {commits:?}"
    );
    assert!(
        commits.iter().any(|c| c
            .lines
            .iter()
            .any(|l| l.to_string().contains("surface replaced"))),
        "DEC-01 replace line preserved"
    );
}

#[test]
fn minimal_compaction_failure_requires_a_matched_end() {
    // round 2 (fix): the failure marker prints ONLY for a
    // MATCHED end; a mismatched/orphan end prints nothing and does NOT clear
    // the pending slot — the unrelated open start keeps waiting for its own
    // end (id-blind clearing/blaming dropped).
    let mut tui = TimelineModel::new();
    tui.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    tui.apply(&ev(
        1,
        kind::COMPACTION_START,
        json!({ "compactionId": "c1", "turn": null }),
    ));
    // Mismatched error end: nothing prints, the slot stays open.
    tui.apply(&ev(
        2,
        kind::COMPACTION_END,
        json!({ "compactionId": "c2", "turn": null, "error": "unrelated boom" }),
    ));
    assert!(
        tui.peek_commits(80).is_empty(),
        "orphan end prints nothing in Minimal: {:?}",
        tui.peek_commits(80)
    );
    // The still-open c1's own end still prints its failure (slot not cleared).
    tui.apply(&ev(
        3,
        kind::COMPACTION_END,
        json!({ "compactionId": "c1", "turn": null, "error": "boom" }),
    ));
    let commits = tui.take_commits(80);
    assert_eq!(
        commits.len(),
        1,
        "exactly the matched failure marker: {commits:?}"
    );
    assert!(commits[0].lines[0].to_string().contains("压缩失败：boom"));
    // A matched end cleared the slot: a late repeat end prints nothing.
    tui.ack_commits();
    tui.apply(&ev(
        4,
        kind::COMPACTION_END,
        json!({ "compactionId": "c1", "turn": null, "error": "again" }),
    ));
    assert!(
        tui.peek_commits(80).is_empty(),
        "matched end (success or error) clears the slot — print-once holds"
    );
}


#[test]
fn unknown_events_stay_visible_alongside_compaction_vocabulary() {
    let mut model = PresentationModel::new();
    model.apply(&ev(1, "memory/recall", json!({ "id": "m1" })));
    model.apply(&ev(
        2,
        kind::COMPACTION_START,
        json!({ "compactionId": "c1", "turn": null }),
    ));
    model.apply(&ev(3, "team/member", json!({ "member": "x" })));
    let generic: Vec<_> = model
        .nodes()
        .iter()
        .filter(|n| n.kind == FullscreenNodeKind::Generic)
        .map(|n| n.title.to_string())
        .collect();
    assert_eq!(
        generic,
        vec!["memory/recall".to_string(), "team/member".to_string()],
        "unknown events keep their vocabulary as Generic rows (zero loss)"
    );
}


#[test]
fn rows_never_exceed_viewport_width_with_rail_and_cjk() {
    let mut model = PresentationModel::new();
    let mut ask = ev(
        1,
        kind::USER_MESSAGE,
        json!({ "content": "中文消息内容测试" }),
    );
    ask.time = Some(now_ms() as f64);
    model.apply(&ask);
    model.apply(&ev(
        2,
        kind::ASSISTANT_MESSAGE,
        json!({ "content": "中文回复，包含较长的中文段落，用于验证换行与 rail 列不冲突。" }),
    ));
    let _unused: HashMap<u16, ()> = HashMap::new();
    for width in [20u16, 41, 60, 120] {
        let rows = model.viewport(width, 30).rows;
        for row in &rows {
            let w = UnicodeWidthStr::width(row.to_string().as_str());
            assert!(
                w <= width as usize,
                "row width {w} exceeds viewport {width}: {:?}",
                row.to_string()
            );
        }
    }
}

#[test]
fn summary_reader_uses_only_the_matching_public_text() {
    let mut events = lifecycle_events(12);
    events[3].payload["summary"] = json!([
        {"type":"text","text":"first\r\n\r\n"},
        {"type":"thinking","text":"hidden"},
        {"type":"text","text":"last "}
    ]);
    let mut model = replay(&events);
    model.move_selection(-100);
    model.move_selection(2);
    model.open_viewer();
    assert_eq!(
        model.viewer_copy_text().as_deref(),
        Some("first\r\n\r\nlast ")
    );
    let lines = model.viewer_lines(100, 10);
    let header = lines[0].to_string();
    assert!(
        header.contains("Esc") && header.contains("压缩摘要") && header.ends_with("12 tok"),
        "{header}"
    );
    assert!(lines[1].to_string().contains("/ 字面搜索"));
    assert!(
        lines
            .iter()
            .skip(2)
            .any(|line| line.to_string().contains("deepseek-chat"))
    );
    assert!(lines.last().unwrap().to_string().contains("复制区块 y"));
    for height in [3, 7, 12] {
        let rows = model.viewer_lines(40, height);
        assert_eq!(rows.len(), height);
        assert!(rows.iter().all(|line| line.width() <= 40));
        let tiny = rows
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        for token in ["↑↓", "Esc", "/", "区块 y", "文档 Y", "first"] {
            assert!(tiny.contains(token), "{token}: {tiny}");
        }
        assert!(rows.last().unwrap().to_string().contains("文档 Y"));
    }
    for field in ["compactionId", "summary"] {
        let mut missing = events.clone();
        missing[3].payload[field] = json!("wrong");
        let mut model = replay(&missing);
        model.move_selection(-100);
        model.move_selection(2);
        model.open_viewer();
        assert!(model.viewer().is_none());
        assert!(model.copy_text().is_none());
        assert!(model.block_metadata_text(0).is_none());
    }
}

#[test]
fn restored_summary_prefix_and_cold_replay_open_the_same_documents() {
    let mut events = Vec::new();
    for (start, id) in [(1, "ALPHA"), (4, "BRAVO")] {
        events.push(ev(
            start,
            kind::COMPACTION_START,
            json!({"compactionId":id}),
        ));
        events.push(ev(
            start + 1,
            kind::COMPACTION_SUMMARY,
            json!({"compactionId":id,"summary":[{"type":"text","text":id}]}),
        ));
        events.push(ev(
            start + 2,
            kind::COMPACTION_END,
            json!({"compactionId":id}),
        ));
    }
    for cut in 0..=events.len() {
        let mut prefix = replay(&events[..cut]);
        let mut restored = PresentationModel::new();
        restored.restore_pure_history(prefix.take_pure_history());
        for event in &events[cut..] {
            restored.apply(event);
        }
        for (delta, expected) in [(-10, "ALPHA"), (1, "BRAVO"), (-1, "ALPHA")] {
            restored.move_selection(delta);
            let id = restored.selected_id();
            restored.open_viewer();
            assert_eq!(
                restored.viewer_copy_text().as_deref(),
                Some(expected),
                "cut {cut}"
            );
            restored.close_viewer();
            assert_eq!(restored.selected_id(), id);
            assert!(restored.block_metadata_text(0).unwrap().ends_with(expected));
        }
    }
}

#[test]
fn completed_record_without_summary_explains_why_copy_is_unavailable() {
    let mut model = replay(&[
        ev(1, kind::COMPACTION_START, json!({"compactionId":"old"})),
        ev(2, kind::COMPACTION_END, json!({"compactionId":"old"})),
    ]);
    model.move_selection(-1);
    model.open_viewer();
    let rows = model.viewer_lines(44, 7);
    assert!(
        rows.iter().any(|r| r.to_string().contains("无摘要正文")),
        "{rows:?}"
    );
    assert!(!rows.iter().any(|r| r.to_string().contains("复制")));
    assert!(model.viewer_copy_text().is_none());
    assert!(model.selected_reader_block_text().is_none());
    model.close_viewer();
    assert!(model.copy_text().is_none());
}

#[test]
fn summary_keeps_source_spacing_and_one_selection_across_search_and_resize() {
    let mut events = lifecycle_events(40);
    let text = "  alpha\r\n\r\n\r\n  - needle\r\n  - next\r\n";
    events[3].payload["summary"] = json!([{"type":"text","text":text}]);
    let mut model = replay(&events);
    model.move_selection(-100);
    model.move_selection(2);
    model.open_viewer();
    let rows = model.viewer_lines(44, 12);
    assert!(rows[2].to_string().trim_end().ends_with("  alpha"));
    assert!(rows[5].to_string().ends_with("  - needle"));
    for c in "/needle".chars() {
        model.handle_key(&crossterm::event::KeyEvent::from(
            crossterm::event::KeyCode::Char(c),
        ));
    }
    model.handle_key(&crossterm::event::KeyEvent::from(
        crossterm::event::KeyCode::Enter,
    ));
    for (w, h) in [(44, 7), (100, 20)] {
        let rows = model.viewer_lines(w, h);
        assert!(rows[1].to_string().contains("1/1"));
        assert!(rows.iter().any(|r| r.to_string().contains("needle")));
        assert_eq!(
            model.selected_reader_block_text().as_deref(),
            Some("  - needle\r\n  - next\r\n")
        );
        assert_eq!(model.viewer_copy_text().as_deref(), Some(text));
    }
}

#[test]
fn summary_header_and_body_share_a_compaction_identity() {
    let mut events = lifecycle_events(1000);
    let mut other = events[3].clone();
    other.payload = json!({"compactionId":"other","model":"unrelated","shadowedTokenCount":9999,"summary":[{"type":"text","text":"wrong"}]});
    events.insert(4, other);
    for (i, event) in events.iter_mut().enumerate() {
        event.seq = i as u32 + 1;
    }
    let mut model = replay(&events);
    model.move_selection(-100);
    model.move_selection(2);
    model.open_viewer();
    let rows = model.viewer_lines(100, 12);
    assert_eq!(model.viewer_copy_text().as_deref(), Some("summary"));
    assert!(
        rows.iter().any(|l| l.to_string().contains("deepseek-chat")),
        "{rows:?}"
    );
    assert!(!rows.iter().any(|l| l.to_string().contains("unrelated")));
}

#[test]
fn detached_compaction_meter_is_only_for_the_adjacent_replacement() {
    let events = lifecycle_events(999);
    let stray = events[3].clone();
    let replace = events[4].clone();
    let mut adjacent = replay(&[events[0].clone(), stray.clone(), replace.clone()]);
    assert!(
        adjacent
            .viewport(100, 20)
            .rows
            .iter()
            .any(|l| l.to_string().contains("999 tok"))
    );
    for gap in [
        ev(5, kind::COMPACTION_START, json!({"compactionId":"b"})),
        ev(5, kind::USER_MESSAGE, json!({"content":"break"})),
    ] {
        let mut prefix = replay(&[events[0].clone(), stray.clone()]);
        let mut model = PresentationModel::new();
        model.restore_pure_history(prefix.take_pure_history());
        model.apply(&gap);
        let mut replacement = replace.clone();
        replacement.seq = 6;
        model.apply(&replacement);
        assert!(
            !model
                .viewport(100, 20)
                .rows
                .iter()
                .any(|l| l.to_string().contains("999 tok"))
        );
        assert!(model.nodes().iter().all(|n| n.compaction_meta.is_none()));
    }
}

#[test]
fn foreign_end_cannot_take_an_open_compactions_metadata() {
    let mut events = lifecycle_events(123);
    events.insert(
        4,
        ev(
            5,
            kind::COMPACTION_END,
            json!({"compactionId":"other","error":"failed"}),
        ),
    );
    for (index, event) in events.iter_mut().enumerate() {
        event.seq = index as u32 + 1;
    }
    for cut in 0..=events.len() {
        let mut prefix = replay(&events[..cut]);
        let mut model = PresentationModel::new();
        model.restore_pure_history(prefix.take_pure_history());
        for event in &events[cut..] {
            model.apply(event);
        }
        let markers = model
            .nodes()
            .iter()
            .filter(|n| n.kind == FullscreenNodeKind::Marker)
            .collect::<Vec<_>>();
        assert!(
            markers[0]
                .compaction_meta
                .as_deref()
                .is_some_and(|s| s.contains("123 tok"))
        );
        assert!(!markers[1].body.contains("deepseek"));
        model.move_selection(-100);
        model.move_selection(2);
        model.open_viewer();
        assert_eq!(model.viewer_copy_text().as_deref(), Some("summary"));
    }
}

#[test]
fn checkpoint_identity_controls_meter_inheritance_across_replay_cuts() {
    for (started, checkpoint) in [
        (false, "other"),
        (false, "c1"),
        (true, "other"),
        (true, "c1"),
    ] {
        let mut events = lifecycle_events(999);
        events[3].time = Some(1000000.0);
        events[4].time = Some(2000000.0);
        events[4].payload["source"] =
            json!({"kind":"compact-checkpoint","compactionId":checkpoint});
        if !started {
            events.remove(2);
            events.pop();
        }
        for cut in 0..=events.len() {
            let mut prefix = replay(&events[..cut]);
            let mut model = PresentationModel::new();
            model.restore_pure_history(prefix.take_pure_history());
            for event in &events[cut..] {
                model.apply(event);
            }
            let markers: Vec<_> = model
                .nodes()
                .iter()
                .filter(|n| n.kind == FullscreenNodeKind::Marker)
                .collect();
            let matches = checkpoint == "c1";
            assert_eq!(markers.len(), if started && !matches { 2 } else { 1 });
            let last = markers.last().unwrap();
            assert_eq!(last.time, Some(if matches { 1000000.0 } else { 2000000.0 }));
            assert_eq!(last.compaction_meta.is_some(), matches);
            if started {
                assert!(
                    markers[0]
                        .compaction_meta
                        .as_deref()
                        .unwrap()
                        .contains("deepseek-chat")
                );
                assert_eq!(markers[0].time, Some(1000000.0));
            }
            let rows = model.viewport(100, 20).rows;
            assert_eq!(
                rows.iter()
                    .filter(|l| l.to_string().contains("999 tok"))
                    .count(),
                usize::from(matches || started)
            );
            model.move_selection(-100);
            model.move_selection(2);
            model.open_viewer();
            assert_eq!(
                model.viewer_copy_text().as_deref(),
                started.then_some("summary")
            );
            if started && !matches {
                model.close_viewer();
                model.move_selection(1);
                model.open_viewer();
                assert!(model.viewer_copy_text().is_none());
            }
        }
    }
}

#[test]
fn compaction_icons_follow_terminal_capabilities_through_completion() {
    let unicode = dsh_build_tui::terminal_env::TerminalEnv::current().unicode;
    let mut events = lifecycle_events(12400);
    let mut model = replay(&events[..3]);
    let icon = |model: &mut PresentationModel| {
        model
            .viewport(100, 20)
            .rows
            .iter()
            .find(|line| line.to_string().contains("压缩"))
            .unwrap()
            .to_string()
            .trim_start()
            .chars()
            .next()
            .unwrap()
    };
    assert_eq!(icon(&mut model), if unicode { '◊' } else { '/' });
    for event in &events[3..] {
        model.apply(event);
    }
    let mut restored = PresentationModel::new();
    restored.restore_pure_history(model.take_pure_history());
    assert_eq!(icon(&mut restored), if unicode { '◇' } else { '/' });
    events[5].payload["error"] = json!("failed");
    assert_eq!(icon(&mut replay(&events)), if unicode { '×' } else { 'x' });
}
