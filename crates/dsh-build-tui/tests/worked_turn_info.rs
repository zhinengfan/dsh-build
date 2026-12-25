//! Per-turn completion info: the durable `turn/start` → `turn/end` elapsed
//! rides the corresponding `Worked` row in Fullscreen and Minimal alike.
//!
//! These tests use the real `PresentationEvent` wire shape and the shared
//! timeline model — no second message source, no Session Log rewrite. The same
//! event sequence is replayable through `(start.time, end.time)`.

use dsh_build_tui::dto::PresentationEvent;
use dsh_build_tui::fullscreen::ScreenMode;
use dsh_build_tui::tui::TimelineModel;
use serde_json::{Value, json};

fn ev(seq: u32, kind: &str, payload: Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn control(kind: &str, payload: Value) -> PresentationEvent {
    ev(u32::MAX, kind, payload).with_control(true)
}

/// Resolved display items for the assertions here. `turnBoundary` and
/// `turnTiming` are the only knobs that may change per case.
fn apply_display(model: &mut TimelineModel, timing: bool, boundary: bool) {
    model.apply(&control(
        "display_config",
        json!({
            "preset": "custom",
            "items": {
                "user": true, "assistant": true, "thinking": true, "tools": true,
                "mergeTools": true, "turnBoundary": boundary, "stepBoundary": false,
                "turnTiming": timing, "toolTiming": false, "turnUsage": false,
                "messageClock": false, "contextInjection": false, "compaction": true,
                "requestRoute": false, "sessionLifecycle": false,
                "unknownFallback": false, "notifications": true
            }
        }),
    ));
}

fn talk(seq: u32) -> PresentationEvent {
    ev(seq, "assistant_message", json!({ "content": "done" }))
}

/// Apply one completed turn in wire order: start → assistant settle → end.
fn completed_turn(
    model: &mut TimelineModel,
    turn: u64,
    seqs: (u32, u32, u32),
    start: Option<f64>,
    end: Option<f64>,
    reason: &str,
) {
    let mut start_event = ev(seqs.0, "turn", json!({ "turn": turn }));
    start_event.time = start;
    model.apply(&start_event);
    model.apply(&talk(seqs.1));
    let mut end_event = ev(
        seqs.2,
        "turn",
        json!({ "turn": turn, "reason": { "kind": reason } }),
    );
    end_event.time = end;
    model.apply(&end_event);
}

fn viewport_text(model: &mut TimelineModel) -> String {
    model
        .fullscreen_mut()
        .viewport(100, 30)
        .rows
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n")
}

fn commit_lines(model: &mut TimelineModel) -> Vec<String> {
    model
        .take_commits(100)
        .into_iter()
        .flat_map(|block| block.lines.into_iter().map(|line| line.to_string()))
        .collect()
}

fn is_worked(line: &str) -> bool {
    line.contains("回合完成") || line.contains("Worked")
}

fn is_fullscreen_worked(line: &str) -> bool {
    is_worked(line) || line.contains("耗时 ") || line.contains("took ")
}

fn worked_line(model: &mut TimelineModel) -> Option<String> {
    commit_lines(model).into_iter().find(|line| is_worked(line))
}

fn plain_worked(line: &str) -> bool {
    let line = line.trim();
    line == "● 回合完成" || line == "● Worked"
}

#[test]
fn completed_turn_elapsed_rides_the_same_worked_in_both_modes() {
    let mut full = TimelineModel::new();
    apply_display(&mut full, true, true);
    completed_turn(
        &mut full,
        1,
        (1, 2, 3),
        Some(1_000.0),
        Some(4_800.0),
        "completed",
    );
    let text = viewport_text(&mut full);
    assert!(
        text.lines().any(
            |line| (line.contains("耗时 3.8s") || line.contains("took 3.8s"))
                && !line.contains("回合完成")
                && !line.contains("Worked")
        ),
        "Fullscreen: footer carries the durable turn elapsed: {text}"
    );

    let mut minimal = TimelineModel::new();
    minimal.screen_mode = ScreenMode::Minimal;
    apply_display(&mut minimal, true, true);
    completed_turn(
        &mut minimal,
        1,
        (1, 2, 3),
        Some(1_000.0),
        Some(4_800.0),
        "completed",
    );
    let marker = worked_line(&mut minimal).expect("Minimal commits the Worked row");
    assert!(
        marker.contains("3.8s"),
        "Minimal uses the same elapsed suffix: {marker}"
    );
}

#[test]
fn turn_timing_off_hides_only_the_suffix_in_both_modes() {
    let mut full = TimelineModel::new();
    apply_display(&mut full, false, true);
    completed_turn(
        &mut full,
        1,
        (1, 2, 3),
        Some(1_000.0),
        Some(4_800.0),
        "completed",
    );
    let text = viewport_text(&mut full);
    assert!(
        text.lines().any(is_worked),
        "Worked itself remains visible: {text}"
    );
    assert!(
        !text.contains("3.8s") && !text.contains("0.0s"),
        "turnTiming OFF hides the suffix without a 0 fallback: {text}"
    );

    let mut minimal = TimelineModel::new();
    minimal.screen_mode = ScreenMode::Minimal;
    apply_display(&mut minimal, false, true);
    completed_turn(
        &mut minimal,
        1,
        (1, 2, 3),
        Some(1_000.0),
        Some(4_800.0),
        "completed",
    );
    let marker = worked_line(&mut minimal).expect("Worked stays visible");
    assert!(
        plain_worked(&marker),
        "Minimal hides the same suffix: {marker}"
    );
}

#[test]
fn turn_boundary_off_removes_the_worked_and_its_info_in_both_modes() {
    let mut full = TimelineModel::new();
    apply_display(&mut full, true, false);
    completed_turn(
        &mut full,
        1,
        (1, 2, 3),
        Some(1_000.0),
        Some(4_800.0),
        "completed",
    );
    let text = viewport_text(&mut full);
    assert!(
        !text.lines().any(is_fullscreen_worked),
        "turnBoundary off hides the completion footer: {text}"
    );
    assert!(
        !text.contains("3.8s"),
        "turnBoundary off hides the turn elapsed too: {text}"
    );

    let mut minimal = TimelineModel::new();
    minimal.screen_mode = ScreenMode::Minimal;
    apply_display(&mut minimal, true, false);
    completed_turn(
        &mut minimal,
        1,
        (1, 2, 3),
        Some(1_000.0),
        Some(4_800.0),
        "completed",
    );
    assert!(
        worked_line(&mut minimal).is_none(),
        "Minimal follows the same turnBoundary gate"
    );
}

#[test]
fn unknown_or_anomalous_turn_times_never_render_zero() {
    let cases: [(&str, Option<f64>, Option<f64>); 5] = [
        ("missing start", None, Some(4_800.0)),
        ("missing end", Some(1_000.0), None),
        ("backwards clock", Some(4_800.0), Some(1_000.0)),
        ("same millisecond", Some(1_000.0), Some(1_000.0)),
        ("non-finite end", Some(1_000.0), Some(f64::INFINITY)),
    ];
    for (label, start, end) in cases {
        let mut full = TimelineModel::new();
        apply_display(&mut full, true, true);
        completed_turn(&mut full, 1, (1, 2, 3), start, end, "completed");
        let text = viewport_text(&mut full);
        let line = text
            .lines()
            .find(|line| is_worked(line))
            .unwrap_or_else(|| panic!("{label}: Worked row missing: {text}"));
        assert!(
            !line.contains("3.8s") && !line.contains("0.0s"),
            "{label}: an unknown/anomalous elapsed is never rendered, not even as 0: {line}"
        );
        assert!(
            !line.contains("tok"),
            "{label}: no usage is invented when the fixture has none: {line}"
        );

        let mut minimal = TimelineModel::new();
        minimal.screen_mode = ScreenMode::Minimal;
        apply_display(&mut minimal, true, true);
        completed_turn(&mut minimal, 1, (1, 2, 3), start, end, "completed");
        let marker = worked_line(&mut minimal)
            .unwrap_or_else(|| panic!("{label}: Minimal Worked row missing"));
        assert!(
            !marker.contains("3.8s") && !marker.contains("0.0s"),
            "{label}: Minimal never renders an anomalous elapsed as 0: {marker}"
        );
        assert!(
            !marker.contains("tok"),
            "{label}: Minimal invents no usage total: {marker}"
        );
    }
}

#[test]
fn resumed_minimal_replay_keeps_each_turns_original_elapsed() {
    let mut model = TimelineModel::new();
    apply_display(&mut model, true, true);
    completed_turn(
        &mut model,
        1,
        (1, 2, 3),
        Some(1_000.0),
        Some(4_800.0),
        "completed",
    );
    completed_turn(
        &mut model,
        2,
        (4, 5, 6),
        Some(10_000.0),
        Some(11_200.0),
        "completed",
    );

    // Entering Minimal replays the settled history through the shared durable
    // nodes — the same path a resumed session uses. Before the fix the replay
    // printed the plain node title and dropped both elapsed facts.
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    let worked: Vec<String> = commit_lines(&mut model)
        .into_iter()
        .filter(|line| is_worked(line))
        .collect();
    assert_eq!(worked.len(), 2, "both completed turns replay: {worked:?}");
    assert!(
        worked[0].contains("3.8s"),
        "turn 1 keeps its original elapsed: {worked:?}"
    );
    assert!(
        worked[1].contains("1.2s"),
        "turn 2 keeps its own elapsed: {worked:?}"
    );
}

#[test]
fn resumed_minimal_replay_honors_explicit_turn_timing_off() {
    let mut model = TimelineModel::new();
    apply_display(&mut model, true, true);
    completed_turn(
        &mut model,
        1,
        (1, 2, 3),
        Some(1_000.0),
        Some(4_800.0),
        "completed",
    );

    // Explicit user setting changed after the turn was folded but before the
    // replay/commit: the stored node fact is unchanged, the presentation gate
    // still wins.
    apply_display(&mut model, false, true);
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    let marker = worked_line(&mut model).expect("Worked replays");
    assert!(
        plain_worked(&marker),
        "explicit turnTiming off survives resume: {marker}"
    );
}

#[test]
fn failed_and_cancelled_turns_keep_failure_semantics_without_worked_elapsed() {
    for reason in ["error", "aborted"] {
        let mut full = TimelineModel::new();
        apply_display(&mut full, true, true);
        completed_turn(
            &mut full,
            1,
            (1, 2, 3),
            Some(1_000.0),
            Some(4_800.0),
            reason,
        );
        let text = viewport_text(&mut full);
        assert!(
            !text.lines().any(is_fullscreen_worked),
            "{reason}: no fabricated completion footer: {text}"
        );
        assert!(
            !text.contains("3.8s"),
            "{reason}: no elapsed on the failure projection: {text}"
        );

        let mut minimal = TimelineModel::new();
        minimal.screen_mode = ScreenMode::Minimal;
        apply_display(&mut minimal, true, true);
        completed_turn(
            &mut minimal,
            1,
            (1, 2, 3),
            Some(1_000.0),
            Some(4_800.0),
            reason,
        );
        assert!(
            worked_line(&mut minimal).is_none(),
            "{reason}: Minimal keeps the failure block, not a Worked marker"
        );
    }
}
