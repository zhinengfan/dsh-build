//! Per-turn completion info:
//! in the default preset, a successful turn's footer shows only durable elapsed
//! and real output speed (omitting missing values honestly). When usage is
//! enabled (`verbose`/`debug` or `custom` with `turnUsage: true`), the footer
//! adds `▸ {n} Tokens · 本轮用量`, hovering it reveals bucket detail in place,
//! and `e` toggles the full detail row (including historical turns) while
//! keeping the collapsed footer on a single line.

#[path = "support/reading.rs"]
mod reading;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
use dsh_build_tui::dto::PresentationEvent;
use dsh_build_tui::fullscreen::{FullscreenFocus, ScreenMode};
use dsh_build_tui::tui::TimelineModel;
use ratatui::layout::Rect;
use reading::Gesture;
use serde_json::{Value, json};
use unicode_width::UnicodeWidthStr;

fn ev(seq: u32, kind: &str, payload: Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn control(kind: &str, payload: Value) -> PresentationEvent {
    ev(u32::MAX, kind, payload).with_control(true)
}

fn apply_display(model: &mut TimelineModel, turn_usage: bool) {
    apply_display_with(model, turn_usage, false, true);
}

fn apply_display_with(
    model: &mut TimelineModel,
    turn_usage: bool,
    step_boundary: bool,
    turn_timing: bool,
) {
    model.apply(&control(
        "display_config",
        json!({
            "preset": "custom",
            "items": {
                "user": true, "assistant": true, "thinking": true, "tools": true,
                "mergeTools": true, "turnBoundary": true, "stepBoundary": step_boundary,
                "turnTiming": turn_timing, "toolTiming": false, "turnUsage": turn_usage,
                "messageClock": false, "contextInjection": false, "compaction": true,
                "requestRoute": false, "sessionLifecycle": false,
                "unknownFallback": false, "notifications": true
            }
        }),
    ));
}

fn usage_total() -> Value {
    json!({
        "uncachedInputTokens": 700,
        "outputTokens": 200,
        "totalTokens": 1200,
        "cacheReadTokens": 300,
        "cacheWriteTokens": 0,
        "reasoningTokens": 50,
        "routes": [{ "provider": "demo", "model": "demo-3.0-flash" }]
    })
}

/// A complete turn lifecycle matching the official attempt boundaries, ending
/// at `end_time` with the projection's `turnUsage` aggregate. `per_step_usage`
/// is the assistant settlement's own provider sample (Debug step row).
fn completed_turn(
    model: &mut TimelineModel,
    turn: u64,
    base_seq: u32,
    start_time: f64,
    end_time: f64,
    per_step_usage: Option<Value>,
    with_turn_usage: bool,
) {
    let mut start = ev(base_seq, "turn", json!({ "turn": turn }));
    start.time = Some(start_time);
    model.apply(&start);
    let mut step_start = ev(
        base_seq + 1,
        "step",
        json!({ "turn": turn, "step": 1, "boundary": "start" }),
    );
    step_start.time = Some(start_time + 100.0);
    model.apply(&step_start);
    let mut message = ev(
        base_seq + 2,
        "assistant_message",
        json!({ "content": "done", "usage": per_step_usage }),
    );
    message.time = Some(end_time - 50.0);
    model.apply(&message);
    let mut step_end = ev(
        base_seq + 3,
        "step",
        json!({ "turn": turn, "step": 1, "boundary": "end" }),
    );
    step_end.time = Some(end_time - 10.0);
    model.apply(&step_end);
    let mut payload = json!({
        "turn": turn,
        "reason": { "kind": "completed" },
        "turnUsage": with_turn_usage.then(usage_total),
    });
    if with_turn_usage {
        payload["turnDecodeMs"] = json!(4_000);
        payload["turnDecodeTokens"] = json!(200);
    }
    let mut end = ev(base_seq + 4, "turn", payload);
    end.time = Some(end_time);
    model.apply(&end);
}

fn viewport_rows(model: &mut TimelineModel, width: u16, height: u16) -> Vec<String> {
    model
        .fullscreen_mut()
        .viewport(width, height)
        .rows
        .iter()
        .map(ToString::to_string)
        .collect()
}

fn is_completion_row(line: &str) -> bool {
    line.contains("耗时 ")
        || line.contains("Tokens")
        || line.contains("回合完成")
        || line.contains("未缓存输入")
}

fn worked_row(model: &mut TimelineModel) -> String {
    viewport_rows(model, 200, 30)
        .into_iter()
        .find(|line| is_completion_row(line))
        .expect("completion row is visible")
}

fn mouse(kind: MouseEventKind, column: u16, row: u16) -> MouseEvent {
    MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    }
}

fn moved(column: u16, row: u16) -> MouseEvent {
    mouse(MouseEventKind::Moved, column, row)
}

#[test]
fn completed_turn_shows_elapsed_total_and_local_end_time_in_both_modes() {
    // Default preset: elapsed + real output speed only (no usage/end-clock).
    let mut full = TimelineModel::new();
    full.apply(&control(
        "display_config",
        json!({
            "preset": "default",
            "items": {
                "user": true, "assistant": true, "turnBoundary": true,
                "turnTiming": true, "turnUsage": false
            }
        }),
    ));
    // 4_796_200 → 4_800_000 = 3.8s; 200 tok / 4000ms = 50.0 tok/s.
    completed_turn(&mut full, 1, 1, 4_796_200.0, 4_800_000.0, None, true);
    let row = worked_row(&mut full);
    assert!(
        row.contains("耗时 3.8 s") && row.contains("输出 50.0 tok/s"),
        "default Fullscreen footer shows elapsed + speed: {row}"
    );
    assert!(
        !row.contains("Tokens")
            && !row.contains("结束")
            && !row.contains("回合完成")
            && !row.contains("缓存"),
        "default footer omits usage, end clock, and hover detail: {row}"
    );

    // Usage-enabled tier adds the inspectable token usage segment.
    apply_display(&mut full, true);
    let usage_row = worked_row(&mut full);
    assert!(
        usage_row.contains("耗时 3.8s")
            && usage_row.contains("输出 50.0 tok/s")
            && usage_row.contains("▸ 1,200 Tokens · 本轮用量"),
        "usage-enabled footer carries elapsed, speed, and token usage: {usage_row}"
    );
    assert!(
        !usage_row.contains("缓存"),
        "base row has no hover detail: {usage_row}"
    );

    let mut minimal = TimelineModel::new();
    minimal.screen_mode = ScreenMode::Minimal;
    apply_display(&mut minimal, false);
    completed_turn(&mut minimal, 1, 1, 4_796_200.0, 4_800_000.0, None, true);
    let commits = minimal
        .take_commits(20)
        .into_iter()
        .flat_map(|block| block.lines.into_iter().map(|line| line.to_string()))
        .collect::<Vec<_>>();
    assert!(
        commits
            .iter()
            .any(|line| line.contains("回合完成 · 3.8s · 1.2K tok · 结束 01:20")),
        "Minimal uses the same summary: {commits:?}"
    );
}

#[test]
fn missing_usage_is_unavailable_and_never_a_numeric_zero() {
    let mut model = TimelineModel::new();
    apply_display(&mut model, true);
    completed_turn(&mut model, 1, 1, 4_796_200.0, 4_800_000.0, None, false);
    let row = worked_row(&mut model);
    assert!(row.contains("耗时 3.8s"), "reliable elapsed remains: {row}");
    assert!(row.contains("本轮用量不可用"), "{row}");
    assert!(!row.contains("Tokens"), "no invented usage total: {row}");
    assert!(!row.contains("tok/s"), "no invented speed: {row}");
    assert!(!row.contains("0.0s"), "no invented elapsed: {row}");
    assert!(
        !row.contains("结束"),
        "Fullscreen footer omits end clock: {row}"
    );
}

#[test]
fn hovering_the_total_appends_bucket_detail_and_leaving_restores_the_row() {
    let mut model = TimelineModel::new();
    apply_display(&mut model, true);
    completed_turn(&mut model, 1, 1, 4_796_200.0, 4_800_000.0, None, true);
    let rows = viewport_rows(&mut model, 100, 30);
    let (row_index, row) = rows
        .iter()
        .enumerate()
        .find(|(_, line)| line.contains("1,200 Tokens"))
        .expect("completion row with usage");
    let usage_byte = row.find("1,200 Tokens").expect("usage segment in row");
    let usage_column = UnicodeWidthStr::width(&row[..usage_byte]);
    assert!(!row.contains("缓存命中"), "base row has no detail");

    model
        .presentation_mut()
        .set_timeline_rect(Some(Rect::new(0, 0, 100, 30)));
    let column = usage_column as u16 + 2;
    assert!(
        model.handle_fullscreen_mouse(moved(column, row_index as u16)),
        "hover over the usage segment is consumed"
    );
    let hovered = worked_row(&mut model);
    assert!(
        hovered.contains("缓存命中 30% · 未缓存输入 700 tok · 缓存读 300 tok · 缓存写 0 tok · 输出 200 tok · 推理 50 tok"),
        "hover appends exactly the available buckets: {hovered}"
    );

    model
        .presentation_mut()
        .set_timeline_rect(Some(Rect::new(0, 0, 100, 30)));
    model.handle_fullscreen_mouse(moved(0, row_index as u16));
    let restored = worked_row(&mut model);
    assert!(
        !restored.contains("缓存命中"),
        "moving away restores the base row: {restored}"
    );
}

fn open_historical_completion(model: &mut TimelineModel) {
    for _ in 0..40 {
        model
            .fullscreen_mut()
            .handle_key(&KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE));
        if viewport_rows(model, 100, 30)
            .iter()
            .any(|row| row.contains("总用量 1.2K tok"))
        {
            return;
        }
        model
            .fullscreen_mut()
            .handle_key(&KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
    }
    panic!("historical completion details are unreachable");
}

#[test]
fn e_opens_full_detail_for_historical_turns() {
    let mut model = TimelineModel::new();
    apply_display(&mut model, false);
    completed_turn(&mut model, 1, 1, 1_000.0, 4_800.0, None, true);
    completed_turn(&mut model, 2, 10, 10_000.0, 13_800.0, None, false);
    viewport_rows(&mut model, 100, 30);
    model.fullscreen_mut().set_focus(FullscreenFocus::Timeline);

    open_historical_completion(&mut model);
    let expanded = viewport_rows(&mut model, 100, 30).join("\n");
    assert!(
        expanded.contains("总用量 1.2K tok"),
        "historical turn 1 opens its complete detail: {expanded}"
    );
    assert!(
        expanded.contains("路由 demo/demo-3.0-flash"),
        "contributing route is shown when the aggregate carries it: {expanded}"
    );
    // `e` again restores the compact row (same marker, no data loss).
    assert!(
        model
            .fullscreen_mut()
            .handle_key(&KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE))
    );
    let collapsed = viewport_rows(&mut model, 100, 30).join("\n");
    assert!(
        !collapsed.contains("总用量"),
        "e collapses the full detail again: {collapsed}"
    );
}

#[test]
fn narrow_widths_keep_the_summary_on_one_ellipsized_row() {
    let mut model = TimelineModel::new();
    apply_display(&mut model, true);
    completed_turn(&mut model, 1, 1, 4_796_200.0, 4_800_000.0, None, true);
    let rows = viewport_rows(&mut model, 28, 20);
    let marker: Vec<&String> = rows
        .iter()
        .filter(|line| line.contains("耗时 3.8s"))
        .collect();
    assert_eq!(
        marker.len(),
        1,
        "one physical row at narrow width: {rows:?}"
    );
    assert!(
        marker[0].contains('…'),
        "the row is honestly ellipsized: {}",
        marker[0]
    );
    assert!(!marker[0].contains('\n'));
}

#[test]
fn debug_turn_usage_still_shows_the_per_step_provider_row_by_default_off() {
    let per_step = json!({ "inputTokens": 90, "outputTokens": 10 });
    let mut full = TimelineModel::new();
    apply_display(&mut full, false);
    completed_turn(
        &mut full,
        1,
        1,
        4_796_200.0,
        4_800_000.0,
        Some(per_step.clone()),
        true,
    );
    let default_rows = viewport_rows(&mut full, 100, 30).join("\n");
    assert!(
        !default_rows.contains("↑ 90"),
        "Default has no per-step debug row: {default_rows}"
    );

    let mut debug = TimelineModel::new();
    apply_display(&mut debug, true);
    completed_turn(
        &mut debug,
        1,
        1,
        4_796_200.0,
        4_800_000.0,
        Some(per_step),
        true,
    );
    let debug_rows = viewport_rows(&mut debug, 100, 30).join("\n");
    assert!(
        debug_rows.contains("↑ 90") && debug_rows.contains("↓ 10"),
        "Debug keeps the direct per-step usage row: {debug_rows}"
    );
}

#[test]
fn failed_turn_does_not_claim_completion_and_keeps_no_worked_row() {
    let mut model = TimelineModel::new();
    apply_display(&mut model, false);
    let mut start = ev(1, "turn", json!({ "turn": 1 }));
    start.time = Some(1_000.0);
    model.apply(&start);
    let mut end = ev(
        2,
        "turn",
        json!({
            "turn": 1,
            "reason": { "kind": "aborted" },
            "turnUsage": usage_total()
        }),
    );
    end.time = Some(4_800.0);
    model.apply(&end);
    let rows = viewport_rows(&mut model, 100, 30).join("\n");
    assert!(
        !rows.contains("回合完成") && !rows.contains("耗时 ") && !rows.contains("Tokens"),
        "a cancelled turn never renders a success footer: {rows}"
    );
}

#[test]
fn e_completion_detail_survives_visible_step_boundaries() {
    // Step boundary rows visible between the settled assistant and the
    // completion footer must not shadow `e` detail expansion.
    let mut model = TimelineModel::new();
    apply_display_with(&mut model, true, true, true);
    completed_turn(&mut model, 1, 1, 1_000.0, 4_800.0, None, true);
    completed_turn(&mut model, 2, 10, 10_000.0, 13_800.0, None, false);
    let rows = viewport_rows(&mut model, 100, 30);
    assert!(
        rows.iter().filter(|line| line.contains("step 1")).count() >= 2,
        "stepBoundary on actually renders structural rows: {rows:?}"
    );
    model.fullscreen_mut().set_focus(FullscreenFocus::Timeline);

    open_historical_completion(&mut model);
    let expanded = viewport_rows(&mut model, 120, 40).join("\n");
    assert!(
        expanded.contains("总用量 1.2K tok"),
        "the historical turn's full detail opens: {expanded}"
    );
}

#[test]
fn completion_hover_does_not_swallow_wheel_or_click() {
    let mut model = TimelineModel::new();
    apply_display(&mut model, true);
    completed_turn(&mut model, 1, 1, 4_796_200.0, 4_800_000.0, None, true);
    model
        .presentation_mut()
        .set_timeline_rect(Some(Rect::new(0, 0, 100, 30)));

    let rows = viewport_rows(&mut model, 100, 30);
    let (row_index, row) = rows
        .iter()
        .enumerate()
        .find(|(_, line)| line.contains("1,200 Tokens"))
        .expect("completion row");
    let usage_byte = row.find("1,200 Tokens").expect("usage segment");
    let usage_column = UnicodeWidthStr::width(&row[..usage_byte]) as u16;
    assert!(model.handle_fullscreen_mouse(moved(usage_column + 2, row_index as u16)));
    assert!(
        worked_row(&mut model).contains("未缓存输入 700 tok"),
        "hover is active before the non-motion events"
    );

    // Wheel must reach the timeline even while hover is active. `ScrollUp`
    // leaves follow mode; a swallowed event would leave it unchanged.
    assert!(model.fullscreen().follow(), "starts in follow mode");
    assert!(model.handle_fullscreen_mouse(mouse(MouseEventKind::ScrollUp, 5, 1,)));
    assert!(
        !model.fullscreen().follow(),
        "wheel reaches the timeline instead of being swallowed by hover"
    );

    // Left click must move focus into the timeline even while hover is active.
    model.fullscreen_mut().set_focus(FullscreenFocus::Composer);
    let rows = viewport_rows(&mut model, 100, 30);
    let (row_index, row) = rows
        .iter()
        .enumerate()
        .find(|(_, line)| line.contains("1,200 Tokens"))
        .expect("completion row");
    let usage_byte = row.find("1,200 Tokens").expect("usage segment");
    let usage_column = UnicodeWidthStr::width(&row[..usage_byte]) as u16;
    assert!(model.handle_fullscreen_mouse(moved(usage_column + 2, row_index as u16)));
    let answer_row = rows
        .iter()
        .position(|line| line.contains("done"))
        .expect("assistant row");
    model
        .presentation_mut()
        .set_timeline_rect(Some(Rect::new(0, 0, 100, 30)));
    assert!(Gesture::default().click(
        model.fullscreen_mut(),
        mouse(
            MouseEventKind::Down(crossterm::event::MouseButton::Left),
            5,
            answer_row as u16,
        )
    ));
    assert_eq!(
        model.fullscreen_focus(),
        FullscreenFocus::Timeline,
        "click is not swallowed by hover"
    );
}

#[test]
fn narrow_hover_prioritizes_visible_detail_over_the_full_summary() {
    let mut model = TimelineModel::new();
    apply_display(&mut model, true);
    completed_turn(&mut model, 1, 1, 4_796_200.0, 4_800_000.0, None, true);

    // 40 cols: narrow ellipsized footer still exposes the visible `▸` arrow as
    // a hover target that prioritizes bucket detail in place.
    let rows40 = viewport_rows(&mut model, 40, 20);
    let (row40_index, row40) = rows40
        .iter()
        .enumerate()
        .find(|(_, line)| line.contains("耗时 3.8s") && line.contains('▸'))
        .expect("40-col completion row with visible arrow");
    assert!(
        !row40.contains("未缓存输入 700 tok"),
        "40-col base row keeps the summary only: {row40}"
    );
    let arrow_byte = row40.find('▸').expect("visible usage arrow at 40 cols");
    let arrow_column = UnicodeWidthStr::width(&row40[..arrow_byte]) as u16;
    model
        .presentation_mut()
        .set_timeline_rect(Some(Rect::new(0, 0, 40, 20)));
    assert!(model.handle_fullscreen_mouse(moved(arrow_column + 1, row40_index as u16)));
    let hovered40 = viewport_rows(&mut model, 40, 20)
        .into_iter()
        .find(|line| is_completion_row(line))
        .expect("40-col hovered row");
    assert!(
        hovered40.contains("未缓存输入 700 tok"),
        "40-col hover shows the prioritized detail instead of clipping it away: {hovered40}"
    );
    model.handle_fullscreen_mouse(moved(0, 0));
    let restored40 = viewport_rows(&mut model, 40, 20)
        .into_iter()
        .find(|line| line.contains("耗时 3.8s") && line.contains('▸'))
        .expect("40-col restored completion row");
    assert!(
        !restored40.contains("未缓存输入 700 tok"),
        "40-col leaving restores the summary: {restored40}"
    );

    // 60 cols: full usage label fits intact and still hovers to detail.
    let rows = viewport_rows(&mut model, 60, 20);
    let (row_index, row) = rows
        .iter()
        .enumerate()
        .find(|(_, line)| line.contains("▸ 1,200 Tokens · 本轮用量"))
        .expect("60-col completion row with full usage text");
    assert!(
        !row.contains("未缓存输入 700 tok"),
        "base row keeps the summary only"
    );
    let usage_byte = row.find("1,200 Tokens").expect("visible usage segment");
    let usage_column = UnicodeWidthStr::width(&row[..usage_byte]) as u16;

    model
        .presentation_mut()
        .set_timeline_rect(Some(Rect::new(0, 0, 60, 20)));
    assert!(model.handle_fullscreen_mouse(moved(usage_column + 2, row_index as u16)));
    let hovered = viewport_rows(&mut model, 60, 20)
        .into_iter()
        .find(|line| is_completion_row(line))
        .expect("hovered row");
    assert!(
        hovered.contains("未缓存输入 700 tok"),
        "60-col hover shows the prioritized detail instead of clipping it away: {hovered}"
    );

    model.handle_fullscreen_mouse(moved(0, 0));
    let restored = viewport_rows(&mut model, 60, 20)
        .into_iter()
        .find(|line| line.contains("▸ 1,200 Tokens · 本轮用量"))
        .expect("restored completion row");
    assert!(
        !restored.contains("未缓存输入 700 tok"),
        "leaving restores the summary: {restored}"
    );
}

#[test]
fn completion_hover_clears_on_resize_mode_switch_and_keyboard_navigation() {
    let mut model = TimelineModel::new();
    apply_display(&mut model, true);
    completed_turn(&mut model, 1, 1, 4_796_200.0, 4_800_000.0, None, true);

    let activate = |model: &mut TimelineModel| {
        let rows = viewport_rows(model, 100, 30);
        let (row_index, row) = rows
            .iter()
            .enumerate()
            .find(|(_, line)| line.contains("1,200 Tokens"))
            .expect("completion row");
        let usage_byte = row.find("1,200 Tokens").expect("usage segment");
        let usage_column = UnicodeWidthStr::width(&row[..usage_byte]) as u16;
        model
            .presentation_mut()
            .set_timeline_rect(Some(Rect::new(0, 0, 100, 30)));
        assert!(model.handle_fullscreen_mouse(moved(usage_column + 2, row_index as u16)));
        assert!(worked_row(model).contains("未缓存输入 700 tok"));
    };

    activate(&mut model);
    model.update_terminal_area(Rect::new(0, 0, 101, 30));
    assert!(
        !worked_row(&mut model).contains("未缓存输入 700 tok"),
        "resize clears the old hover"
    );

    activate(&mut model);
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    model.apply(&control("screen_mode", json!({ "mode": "fullscreen" })));
    assert!(
        !worked_row(&mut model).contains("未缓存输入 700 tok"),
        "mode round-trip clears the hover"
    );

    activate(&mut model);
    model.fullscreen_mut().set_focus(FullscreenFocus::Timeline);
    assert!(
        model
            .fullscreen_mut()
            .handle_key(&KeyEvent::new(KeyCode::Up, KeyModifiers::NONE))
    );
    assert!(
        !worked_row(&mut model).contains("未缓存输入 700 tok"),
        "keyboard navigation clears the hover"
    );
}

#[test]
fn expanded_detail_keeps_usage_but_respects_explicit_turn_timing_off() {
    let mut model = TimelineModel::new();
    apply_display_with(&mut model, false, false, false);
    completed_turn(&mut model, 1, 1, 4_796_200.0, 4_800_000.0, None, true);
    viewport_rows(&mut model, 120, 30);
    model.fullscreen_mut().set_focus(FullscreenFocus::Timeline);
    assert!(
        model
            .fullscreen_mut()
            .handle_key(&KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE)),
        "explicit detail remains available with turnTiming off"
    );
    let expanded = viewport_rows(&mut model, 120, 40).join("\n");
    assert!(
        expanded.contains("总用量 1.2K tok"),
        "usage detail is still readable: {expanded}"
    );
    assert!(
        !expanded.contains("耗时") && !expanded.contains("结束"),
        "explicitly disabled timing stays out of the detail: {expanded}"
    );
}

#[test]
fn detailed_and_debug_usage_has_its_own_hover_row_even_at_44_columns() {
    for preset in ["verbose", "debug"] {
        let mut model = TimelineModel::new();
        apply_display(&mut model, true);
        model.fullscreen_mut().set_display_preset(Some(preset));
        completed_turn(&mut model, 1, 1, 4_796_200.0, 4_800_000.0, None, true);
        for width in [44, 100] {
            let rows = viewport_rows(&mut model, width, 30);
            let timing = rows
                .iter()
                .position(|line| line.contains("耗时 3.8 s"))
                .unwrap();
            assert!(rows[timing].contains("50.0 tok/s"), "{rows:?}");
            assert!(!rows[timing].contains("Tokens"));
            let usage = &rows[timing + 1];
            let col = UnicodeWidthStr::width(&usage[..usage.find("1,200 Tokens").unwrap()]) as u16;
            model
                .presentation_mut()
                .set_timeline_rect(Some(Rect::new(0, 0, width, 30)));
            assert!(!model.handle_fullscreen_mouse(moved(col, timing as u16)));
            assert!(model.handle_fullscreen_mouse(moved(col, timing as u16 + 1)));
            let hovered = viewport_rows(&mut model, width, 30);
            assert_eq!(hovered[timing], rows[timing]);
            assert!(hovered[timing + 1].contains("缓存命中"), "{hovered:?}");
            model.handle_fullscreen_mouse(moved(0, timing as u16));
        }
    }
}

#[test]
fn completion_never_uses_a_cumulative_snapshot_or_fills_an_unknown_cache_bucket() {
    for mode in [ScreenMode::Minimal, ScreenMode::Fullscreen] {
        let mut model = TimelineModel::new();
        model.screen_mode = mode;
        apply_display(&mut model, true);
        model.apply(&control(
            "status_snapshot",
            json!({"revision":1,"values":{
                "inputTokens":98765,"outputTokens":99999,"cacheReadTokens":0,"cacheWriteTokens":100,
                "tokPerSec":8765
            }}),
        ));
        completed_turn(&mut model, 1, 1, 10.0, 2100.0, None, false);
        let text = if mode == ScreenMode::Minimal {
            model
                .take_commits(160)
                .into_iter()
                .flat_map(|block| block.lines)
                .map(|line| line.to_string())
                .collect::<Vec<_>>()
                .join("\n")
        } else {
            viewport_rows(&mut model, 160, 32).join("\n")
        };
        assert!(text.contains("本轮用量不可用"), "{text}");
        assert!(
            !text.contains("tok/s") && !text.contains("Tokens"),
            "{text}"
        );
    }
    let mut model = TimelineModel::new();
    apply_display(&mut model, true);
    model.apply(&ev(1, "turn", json!({"turn":1})));
    model.apply(&ev(2, "assistant_message", json!({"content":"body"})));
    model.apply(&ev(3, "turn", json!({
        "turn":1,"reason":{"kind":"completed"},
        "turnUsage":{"uncachedInputTokens":10,"outputTokens":5,"totalTokens":26,"cacheWriteTokens":0}
    })));
    model.fullscreen_mut().jump_end();
    assert!(model.fullscreen_mut().toggle_completion_usage());
    let text = viewport_rows(&mut model, 160, 32).join("\n");
    assert!(
        text.contains("缓存读 暂无数据") && text.contains("缓存写 0 tok"),
        "{text}"
    );
    assert!(!text.contains("缓存命中"), "{text}");
}
