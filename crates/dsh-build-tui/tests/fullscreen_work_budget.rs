//! Phase 2 deterministic work-budget regression: the Fullscreen idle frame
//! must be bounded by the visible window plus the cache neighbourhood, never
//! by history size.
//!
//! The older allocation-counting test (`fullscreen_cost.rs`) cannot detect a
//! full-history `projected()` scan or per-projected-node linear lookups (its
//! own comment admits that). These tests measure the real work directly
//! through `PresentationModel::work()` — the counters reset at every
//! `viewport()` start — and pin that an idle frame performs NO projection,
//! NO estimate recompute and NO body measurement regardless of how many
//! retained history nodes exist.

use dsh_build_tui::dto::PresentationEvent;
use dsh_build_tui::tui::TimelineModel;
use serde_json::json;

fn ev(seq: u32, kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

/// One user + one assistant node per turn (the same shape the cost probe and
/// the long-history fixture use).
fn build_model(nodes: usize) -> TimelineModel {
    assert_eq!(nodes % 2, 0);
    let mut model = TimelineModel::new();
    for turn in 0..(nodes / 2) {
        model.apply(&ev(
            turn as u32 * 2 + 1,
            "user_message",
            json!({ "content": format!("question {turn}") }),
        ));
        model.apply(&ev(
            turn as u32 * 2 + 2,
            "assistant_message",
            json!({ "content": format!("answer {turn}") }),
        ));
    }
    model
}

/// The cache window spans `CACHE_PAGES` pages above and `CACHE_PAGES + 2`
/// pages below the viewport: at most `8 * height` rows of ≥1-row entries,
/// plus a small slack for boundary entries and convergence drift.
fn window_bound(height: u16) -> usize {
    8 * height as usize + 16
}

#[test]
fn idle_frame_performs_no_projection_no_estimates_and_no_measurement() {
    for nodes in [400usize, 6_400, 25_600] {
        let mut model = build_model(nodes);
        // Warm frames: materialize the cache neighbourhood and converge.
        model.fullscreen_mut().viewport(80, 20);
        model.fullscreen_mut().viewport(80, 20);
        // The idle frame itself: nothing changed since the last frame.
        model.fullscreen_mut().viewport(80, 20);
        let work = model.fullscreen().work();
        assert_eq!(
            work.projected_scanned, 0,
            "nodes={nodes}: idle frame re-projected the full history"
        );
        assert_eq!(
            work.estimate_computed, 0,
            "nodes={nodes}: idle frame recomputed per-entry estimates"
        );
        assert_eq!(
            work.measured, 0,
            "nodes={nodes}: idle frame re-measured (rendered) nodes"
        );
        assert_eq!(
            work.body_bytes, 0,
            "nodes={nodes}: idle frame copied semantic body text"
        );
    }
}

#[test]
fn cold_frame_measurement_is_bounded_by_the_cache_window_not_history() {
    let bound = window_bound(20);
    for nodes in [400usize, 6_400, 25_600] {
        let mut model = build_model(nodes);
        let viewport = model.fullscreen_mut().viewport(80, 20);
        let work = model.fullscreen().work();
        assert_eq!(
            work.projected_scanned, 0,
            "nodes={nodes}: a frame must not re-project history"
        );
        assert!(
            work.measured <= bound,
            "nodes={nodes}: measured {} exceeds the cache-window bound {bound}",
            work.measured
        );
        assert!(
            viewport.materialized_nodes <= bound,
            "nodes={nodes}: materialized {} exceeds the cache-window bound {bound}",
            viewport.materialized_nodes
        );
    }
}

#[test]
fn streaming_growth_never_reprojects_or_remeasures_history() {
    for nodes in [400usize, 25_600] {
        let mut model = build_model(nodes);
        model.fullscreen_mut().viewport(80, 20);
        // A streaming burst: 50 full-text delta slots, one apply each.
        for i in 0..50u32 {
            model.apply(&ev(
                90_000 + i,
                "assistant_chunk",
                json!({ "text": format!("delta {i}") }),
            ));
        }
        model.fullscreen_mut().viewport(80, 20);
        let work = model.fullscreen().work();
        assert_eq!(
            work.projected_scanned, 0,
            "nodes={nodes}: chunk growth must not re-project history"
        );
        assert!(
            work.measured <= window_bound(20),
            "nodes={nodes}: measured {} exceeds the cache-window bound",
            work.measured
        );
        // Only the live trailing node's estimate changes per delta: the
        // recompute count is bounded by the event count, never by N.
        assert!(
            work.estimate_computed <= 50 + window_bound(20),
            "nodes={nodes}: estimate recomputes {} scale with history",
            work.estimate_computed
        );
    }
}

#[test]
fn diagnosis_i5_reader_layout_is_shared_and_rebuilds_are_bounded() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use dsh_build_tui::i18n::{self, Locale};
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "assistant_chunk", json!({"text":"original body"})));
    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().open_viewer();
    let mut builds = 0;
    model.fullscreen_mut().viewer_lines(40, 8);
    builds += 1;
    assert_eq!(model.fullscreen().viewer_cache_rebuilds(), builds);
    model.presentation().selected_reader_block_text();
    assert_eq!(
        model.fullscreen().viewer_cache_rebuilds(),
        builds,
        "block copy shares the prepared document/layout"
    );
    model.fullscreen_mut().viewer_lines(40, 5);
    assert_eq!(
        model.fullscreen().viewer_cache_rebuilds(),
        builds,
        "height-only changes do not rebuild rows"
    );
    model.fullscreen_mut().viewer_lines(30, 5);
    builds += 1;
    assert_eq!(model.fullscreen().viewer_cache_rebuilds(), builds);
    model
        .fullscreen_mut()
        .handle_key(&KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
    model.fullscreen_mut().viewer_lines(30, 5);
    assert_eq!(
        model.fullscreen().viewer_cache_rebuilds(),
        builds,
        "retired presentation toggles are consumed no-ops"
    );
    model.fullscreen_mut().set_tz_offset_minutes(-480);
    model.fullscreen_mut().viewer_lines(30, 5);
    assert_eq!(
        model.fullscreen().viewer_cache_rebuilds(),
        builds,
        "metadata-only changes do not rebuild document rows"
    );
    i18n::set_locale(Locale::En);
    model.fullscreen_mut().viewer_lines(30, 5);
    builds += 1;
    assert_eq!(model.fullscreen().viewer_cache_rebuilds(), builds);
    model.fullscreen_mut().viewer_lines(30, 5);
    assert_eq!(
        model.fullscreen().viewer_cache_rebuilds(),
        builds,
        "locale change relocalizes once, then frames stay stable"
    );
    model.apply(&ev(
        2,
        "assistant_message",
        json!({"content":"latest body", "usage":{"inputTokens":17,"outputTokens":23}}),
    ));
    let latest = model.fullscreen_mut().viewer_lines(30, 20);
    builds += 1;
    assert!(
        latest
            .iter()
            .any(|line| line.to_string().contains("latest body"))
    );
    assert_eq!(model.fullscreen().viewer_cache_rebuilds(), builds);
    model.fullscreen_mut().viewer_lines(30, 20);
    assert_eq!(model.fullscreen().viewer_cache_rebuilds(), builds);
    i18n::set_locale(Locale::Zh);
    model.fullscreen_mut().close_viewer();
    model.fullscreen_mut().open_viewer();
    model.fullscreen_mut().viewer_lines(30, 5);
    builds += 1;
    assert_eq!(model.fullscreen().viewer_cache_rebuilds(), builds);
}
