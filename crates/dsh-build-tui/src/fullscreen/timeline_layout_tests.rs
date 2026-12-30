use super::*;
use crate::dto::PresentationEvent;
use serde_json::json;

fn ev(seq: u32, kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent {
        seq,
        kind: kind.to_string(),
        payload,
        surface_op: None,
        source_event_seqs: None,
        time: None,
        display: None,
        control: None,
        transient: None,
        session_id: None,
    }
}

fn ev_t(seq: u32, kind: &str, time: f64, payload: serde_json::Value) -> PresentationEvent {
    let mut event = ev(seq, kind, payload);
    event.time = Some(time);
    event
}

fn preset_items(preset: &str) -> HashMap<String, bool> {
    let mut map = HashMap::new();
    match preset {
        "default" => {
            map.insert("mergeTools".into(), true);
            map.insert("stepBoundary".into(), false);
            map.insert("turnBoundary".into(), true);
            map.insert("turnTiming".into(), true);
            map.insert("turnUsage".into(), false);
            map.insert("messageClock".into(), false);
        }
        "verbose" => {
            map.insert("mergeTools".into(), false);
            map.insert("stepBoundary".into(), true);
            map.insert("turnBoundary".into(), true);
            map.insert("turnTiming".into(), true);
            map.insert("turnUsage".into(), true);
            map.insert("messageClock".into(), false);
        }
        "debug" => {
            map.insert("mergeTools".into(), false);
            map.insert("stepBoundary".into(), true);
            map.insert("turnBoundary".into(), true);
            map.insert("turnTiming".into(), true);
            map.insert("turnUsage".into(), true);
            map.insert("messageClock".into(), true);
        }
        _ => {}
    }
    map
}

fn render_text(model: &mut PresentationModel, width: u16, height: u16) -> String {
    let vp = model.viewport(width, height);
    vp.rows
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n")
}

use super::gesture::Gesture;
impl Gesture {
    fn redraw(&mut self, m: &PresentationModel) {
        use crate::tui::selection::*;
        self.controller.reduce(
            Input::Redraw,
            &ReadFrame {
                view: &ViewKey {
                    path: vec![],
                    surface: Surface::Timeline,
                    opening: 1,
                },
                layout: m.read_layout(),
                area: m.timeline_rect().unwrap(),
                status_row: None,
                can_retry_key: true,
                can_quote: true,
                valid: &|f| m.read_valid(f),
            },
            std::time::Instant::now(),
        );
    }
}

fn highlighted(m: &PresentationModel, gesture: &Gesture, rows: &[Line<'static>]) -> Vec<String> {
    let area = m.timeline_rect().unwrap();
    let mut buf = ratatui::buffer::Buffer::empty(area);
    for (y, line) in rows.iter().enumerate() {
        buf.set_line(area.x, area.y + y as u16, line, area.width);
    }
    let mut out = vec![String::new(); rows.len()];
    if let Some(span) = gesture.controller.span() {
        let layout = m.read_layout();
        let original = buf.clone();
        layout.highlight(&mut buf, area, span);
        for run in layout.project(span) {
            let cell = &buf[(area.x + run.cells.start, area.y + run.row)];
            assert!(cell.modifier.contains(Modifier::REVERSED));
            let before = &original[(area.x + run.cells.start, area.y + run.row)];
            if before.modifier.contains(Modifier::REVERSED) {
                assert_eq!(cell.modifier, before.modifier | Modifier::UNDERLINED);
            } else {
                assert_eq!(cell.modifier, before.modifier | Modifier::REVERSED);
            }
            out[run.row as usize].push_str(cell.symbol());
        }
    }
    out
}

fn row_text(m: &PresentationModel, row: usize) -> String {
    let layout = m.read_layout();
    let mut doc = crate::tui::selection::Reading::default();
    doc.observe(layout).unwrap();
    let mut runs = layout.runs.iter().filter(|r| r.row as usize == row);
    let first = runs.next().unwrap();
    let end = runs.last().unwrap_or(first);
    doc.extract(&(first.span.start..end.span.end))
        .unwrap()
        .text
        .to_string()
}

fn has_selection_fill(line: &Line<'static>) -> bool {
    let fill = crate::theme::selection_row_style();
    line.spans.iter().any(|span| {
        !span.content.is_empty() && span.content.chars().all(|ch| ch == ' ') && span.style == fill
    })
}

#[test]
fn presets_and_custom_switches_stay_explicit_and_isolated() {
    let mut model = PresentationModel::new();
    model.set_display_preset(Some("default"));
    model.set_display_items(&preset_items("default"));

    model.apply(&ev_t(
        1,
        kind::TURN,
        1_000.0,
        json!({"turn": 1, "boundary": "start"}),
    ));
    model.apply(&ev_t(
        2,
        kind::USER_MESSAGE,
        1_000.0,
        json!({"content": "检查配置"}),
    ));
    model.apply(&ev(
        3,
        kind::STEP,
        json!({"turn": 1, "step": 1, "boundary": "start"}),
    ));
    model.apply(&ev(
        4,
        kind::TOOL_CALL,
        json!({"callId": "c1", "name": "read_file", "turn": 1, "step": 1, "arguments": "{\"path\":\"src/a.rs\"}", "view": {"card": "read", "path": "src/a.rs"}}),
    ));
    model.apply(&ev(
        5,
        kind::TOOL_RESULT,
        json!({"callId": "c1", "name": "read_file", "isError": false, "turn": 1, "step": 1, "view": {"card": "read", "path": "src/a.rs", "lines": [{"number": 1, "text": "fn main() {}"}]}}),
    ));
    model.apply(&ev(
        6,
        kind::TOOL_CALL,
        json!({"callId": "c2", "name": "read_file", "turn": 1, "step": 1, "arguments": "{\"path\":\"src/b.rs\"}", "view": {"card": "read", "path": "src/b.rs"}}),
    ));
    model.apply(&ev(
        7,
        kind::TOOL_RESULT,
        json!({"callId": "c2", "name": "read_file", "isError": false, "turn": 1, "step": 1, "view": {"card": "read", "path": "src/b.rs", "lines": [{"number": 1, "text": "pub struct X;"}]}}),
    ));
    model.apply(&ev(
        8,
        kind::STEP,
        json!({"turn": 1, "step": 1, "boundary": "end"}),
    ));
    model.apply(&ev_t(
        9,
        kind::ASSISTANT_MESSAGE,
        2_000.0,
        json!({"content": "已完成检查。"}),
    ));
    model.apply(&ev_t(
        10,
        kind::TURN,
        3_500.0,
        json!({
            "turn": 1,
            "boundary": "end",
            "reason": {"kind": "completed"},
            "turnUsage": {"totalTokens": 1200, "uncachedInputTokens": 800, "outputTokens": 400},
            "turnDecodeMs": 2000,
            "turnDecodeTokens": 100
        }),
    ));

    // Default: routine run folded, no step header, no token usage on footer, has elapsed + speed.
    let default_out = render_text(&mut model, 100, 30);
    assert!(default_out.contains("读取 × 2"), "{default_out}");
    assert!(!default_out.contains("step 1"), "{default_out}");
    assert!(!default_out.contains("Tokens"), "{default_out}");
    assert!(default_out.contains("50.0 tok/s"), "{default_out}");
    assert!(default_out.contains("✦ "), "{default_out}");

    // Detailed (verbose): groups by op type (`× 2`), hides Step in Fullscreen even with stepBoundary=true, shows usage toggle.
    model.set_display_preset(Some("verbose"));
    model.set_display_items(&preset_items("verbose"));
    let verbose_out = render_text(&mut model, 100, 30);
    assert!(verbose_out.contains("× 2"), "{verbose_out}");
    assert!(verbose_out.contains("src/a.rs · src/b.rs"), "{verbose_out}");
    assert!(!verbose_out.contains("turn 1 · step 1"), "{verbose_out}");
    assert!(verbose_out.contains("1,200 Tokens"), "{verbose_out}");

    // Debug: shows Step with seq range, ungrouped tools, usage toggle.
    model.set_display_preset(Some("debug"));
    model.set_display_items(&preset_items("debug"));
    let debug_out = render_text(&mut model, 100, 30);
    assert!(
        debug_out.contains("turn 1 · step 1 · seq 3–8"),
        "{debug_out}"
    );
    assert!(!debug_out.contains("× 2"), "{debug_out}");

    // Custom: stepBoundary=true + mergeTools=false + turnUsage=false must NOT enter Debug or Detailed grouping.
    let mut custom = preset_items("default");
    custom.insert("mergeTools".into(), false);
    custom.insert("stepBoundary".into(), true);
    custom.insert("turnUsage".into(), false);
    model.set_display_preset(Some("custom"));
    model.set_display_items(&custom);
    let custom_out = render_text(&mut model, 100, 30);
    assert!(custom_out.contains("turn 1 · step 1"), "{custom_out}");
    assert!(!custom_out.contains("× 2"), "{custom_out}");
    assert!(!custom_out.contains("次操作"), "{custom_out}");
    assert!(!custom_out.contains("读取 × 2"), "{custom_out}");
    assert!(!custom_out.contains("Tokens"), "{custom_out}");
    assert!(!custom_out.contains("链路"), "{custom_out}");
}

#[test]
fn grouping_requires_stable_op_type_and_positive_success_evidence() {
    let mut model = PresentationModel::new();
    model.set_display_preset(Some("verbose"));
    model.set_display_items(&preset_items("verbose"));

    // Two generic tools whose free-text titles share the first word ("Check")
    // but have different settled tool names must NOT group together.
    model.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "g1", "name": "lint_tool", "view": {"card": "generic", "title": "Check alpha"}}),
    ));
    model.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({"callId": "g1", "name": "lint_tool", "view": {"card": "generic", "title": "Check alpha"}}),
    ));
    model.apply(&ev(
        3,
        kind::TOOL_CALL,
        json!({"callId": "g2", "name": "fmt_tool", "view": {"card": "generic", "title": "Check beta"}}),
    ));
    model.apply(&ev(
        4,
        kind::TOOL_RESULT,
        json!({"callId": "g2", "name": "fmt_tool", "view": {"card": "generic", "title": "Check beta"}}),
    ));

    // A cancelled/aborted tool or non-zero exit terminal must stay standalone.
    model.apply(&ev(
        5,
        kind::TOOL_CALL,
        json!({"callId": "t1", "name": "bash", "view": {"card": "terminal", "title": "echo ok"}}),
    ));
    model.apply(&ev(
        6,
        kind::TOOL_RESULT,
        json!({"callId": "t1", "name": "bash", "view": {"card": "terminal", "title": "echo ok", "exitCode": 0, "output": "ok"}}),
    ));
    model.apply(&ev(
        7,
        kind::TOOL_CALL,
        json!({"callId": "t2", "name": "bash", "view": {"card": "terminal", "title": "false"}}),
    ));
    model.apply(&ev(
        8,
        kind::TOOL_RESULT,
        json!({"callId": "t2", "name": "bash", "view": {"card": "terminal", "title": "false", "exitCode": 1, "output": ""}}),
    ));
    model.apply(&ev(
        9,
        kind::TOOL_CALL,
        json!({"callId": "t3", "name": "bash", "view": {"card": "terminal", "title": "sleep 9"}}),
    ));
    model.apply(&ev(
        10,
        kind::TOOL_RESULT,
        json!({"callId": "t3", "name": "bash", "view": {"card": "terminal", "title": "sleep 9", "aborted": true}}),
    ));

    let out = render_text(&mut model, 100, 30);
    assert!(
        !out.contains("Check ×"),
        "must not group by title first word: {out}"
    );
    assert!(
        !out.contains("× 2"),
        "abnormal/cancelled tools must not group: {out}"
    );
}

#[test]
fn non_contiguous_multi_hunk_diff_counts_only_changed_lines_and_omits_huge_diffs() {
    let mut model = PresentationModel::new();
    model.set_display_preset(Some("verbose"));
    model.set_display_items(&preset_items("verbose"));

    let mut old_lines: Vec<String> = (1..=20).map(|i| format!("line {i}")).collect();
    let mut new_lines = old_lines.clone();
    // Two non-contiguous hunks: change line 2 and line 19 (2 deleted, 2 added; 18 unchanged).
    new_lines[1] = "line 2 modified".into();
    new_lines[18] = "line 19 modified".into();

    model.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "d1", "name": "edit", "view": {"card": "diff", "diffs": [{"path": "src/a.rs", "oldText": old_lines.join("\n"), "newText": new_lines.join("\n")}]}}),
    ));
    model.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({"callId": "d1", "name": "edit", "isError": false, "view": {"card": "diff", "diffs": [{"path": "src/a.rs", "oldText": old_lines.join("\n"), "newText": new_lines.join("\n")}]}}),
    ));
    model.apply(&ev(
        3,
        kind::TOOL_CALL,
        json!({"callId": "r1", "name": "read", "view": {"card": "read", "path": "src/a.rs"}}),
    ));
    model.apply(&ev(
        4,
        kind::TOOL_RESULT,
        json!({"callId": "r1", "name": "read", "isError": false, "view": {"card": "read", "path": "src/a.rs"}}),
    ));

    let out = render_text(&mut model, 100, 20);
    assert!(out.contains("修改") && out.contains("读取"), "{out}");
    assert!(
        out.contains("+2"),
        "expected +2 for 2 non-contiguous hunks: {out}"
    );
    assert!(
        out.contains("−2"),
        "expected −2 for 2 non-contiguous hunks: {out}"
    );

    // Huge diff exceeding LCS budget must omit line counts rather than reporting wrong ones.
    let mut huge_model = PresentationModel::new();
    huge_model.set_display_preset(Some("verbose"));
    huge_model.set_display_items(&preset_items("verbose"));
    old_lines = (0..500).map(|i| format!("old-{i}")).collect();
    new_lines = (0..500).map(|i| format!("new-{i}")).collect();
    huge_model.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "d1", "name": "edit", "view": {"card": "diff", "diffs": [{"path": "src/big.rs", "oldText": old_lines.join("\n"), "newText": new_lines.join("\n")}]}}),
    ));
    huge_model.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({"callId": "d1", "name": "edit", "isError": false, "view": {"card": "diff", "diffs": [{"path": "src/big.rs", "oldText": old_lines.join("\n"), "newText": new_lines.join("\n")}]}}),
    ));
    huge_model.apply(&ev(
        3,
        kind::TOOL_CALL,
        json!({"callId": "r1", "name": "read", "view": {"card": "read", "path": "src/big.rs"}}),
    ));
    huge_model.apply(&ev(
        4,
        kind::TOOL_RESULT,
        json!({"callId": "r1", "name": "read", "isError": false, "view": {"card": "read", "path": "src/big.rs"}}),
    ));
    let huge_out = render_text(&mut huge_model, 100, 20);
    assert!(
        huge_out.contains("修改") && huge_out.contains("读取"),
        "{huge_out}"
    );
    assert!(
        !huge_out.contains("+500"),
        "huge diff must omit unreliable line counts: {huge_out}"
    );
}

#[test]
fn narrow_cjk_detailed_group_header_fits_without_overflow() {
    let mut model = PresentationModel::new();
    model.set_display_preset(Some("verbose"));
    model.set_display_items(&preset_items("verbose"));

    let cjk_a = "模块目录/子模块/非常长的中文配置路径文件一.rs";
    let cjk_b = "模块目录/子模块/非常长的中文配置路径文件二.rs";
    model.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "e1", "name": "edit", "view": {"card": "diff", "diffs": [{"path": cjk_a, "oldText": "a", "newText": "b"}]}}),
    ));
    model.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({"callId": "e1", "name": "edit", "isError": false, "view": {"card": "diff", "diffs": [{"path": cjk_a, "oldText": "a", "newText": "b"}]}}),
    ));
    model.apply(&ev(
        3,
        kind::TOOL_CALL,
        json!({"callId": "e2", "name": "edit", "view": {"card": "diff", "diffs": [{"path": cjk_b, "oldText": "x", "newText": "y"}]}}),
    ));
    model.apply(&ev(
        4,
        kind::TOOL_RESULT,
        json!({"callId": "e2", "name": "edit", "isError": false, "view": {"card": "diff", "diffs": [{"path": cjk_b, "oldText": "x", "newText": "y"}]}}),
    ));

    let vp = model.viewport(44, 12);
    for row in &vp.rows {
        assert!(
            UnicodeWidthStr::width(row.to_string().as_str()) <= 44,
            "narrow row overflowed 44 cols: {:?}",
            row.to_string()
        );
    }
    let joined = vp
        .rows
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(joined.contains("× 2"), "{joined}");
    assert!(
        joined.contains("+2 −2"),
        "result column must remain visible: {joined}"
    );
}

#[test]
fn final_star_requires_settled_final_assistant_and_matches_full_rebuild() {
    let mut model = PresentationModel::new();
    model.set_display_preset(Some("default"));
    model.set_display_items(&preset_items("default"));

    model.apply(&ev(1, kind::TURN, json!({"turn": 1, "boundary": "start"})));
    model.apply(&ev(
        2,
        kind::STEP,
        json!({"turn": 1, "step": 1, "boundary": "start"}),
    ));
    model.apply(&ev(3, kind::USER_MESSAGE, json!({"content": "hi"})));
    // Streaming chunk (unsettled): must NOT get final star yet.
    model.apply(&ev(4, kind::ASSISTANT_CHUNK, json!({"text": "正在思考"})));
    let streaming = render_text(&mut model, 80, 15);
    assert!(
        !streaming.contains("✦ "),
        "unsettled assistant must not show star: {streaming}"
    );

    // Settled intermediate prose followed by tool call: must NOT keep final star.
    model.apply(&ev(
        5,
        kind::ASSISTANT_MESSAGE,
        json!({"content": "我先读取文件。"}),
    ));
    model.apply(&ev(
        6,
        kind::TOOL_CALL,
        json!({"callId": "c1", "name": "read", "turn": 1, "step": 1, "view": {"card": "read", "path": "a.rs"}}),
    ));
    model.apply(&ev(
        7,
        kind::TOOL_RESULT,
        json!({"callId": "c1", "name": "read", "turn": 1, "step": 1, "view": {"card": "read", "path": "a.rs"}}),
    ));
    model.apply(&ev(
        8,
        kind::STEP,
        json!({"turn": 1, "step": 1, "boundary": "end"}),
    ));
    let mid = render_text(&mut model, 80, 15);
    assert!(
        mid.contains("我先读取文件。"),
        "intermediate prose must remain visible: {mid}"
    );
    assert!(
        !mid.contains("✦ 我先读取文件"),
        "intermediate prose must not keep star: {mid}"
    );

    // Second step starts and produces the final settled answer: both intermediate
    // and final prose are kept, only the final answer gets `✦`, matching full rebuild.
    model.apply(&ev(
        9,
        kind::STEP,
        json!({"turn": 1, "step": 2, "boundary": "start"}),
    ));
    model.apply(&ev(
        10,
        kind::ASSISTANT_MESSAGE,
        json!({"content": "这是最终结论。"}),
    ));
    model.apply(&ev(
        11,
        kind::STEP,
        json!({"turn": 1, "step": 2, "boundary": "end"}),
    ));
    let incremental = render_text(&mut model, 80, 15);
    assert!(
        incremental.contains("我先读取文件。"),
        "intermediate prose must stay: {incremental}"
    );
    assert!(
        !incremental.contains("✦ 我先读取文件"),
        "intermediate prose must not have star: {incremental}"
    );
    assert!(incremental.contains("✦ 这是最终结论。"), "{incremental}");
    model.rebuild_projection();
    let rebuilt = render_text(&mut model, 80, 15);
    assert_eq!(incremental, rebuilt);
}

#[test]
fn steps_pair_strictly_by_turn_and_step_without_cross_turn_guessing() {
    let mut model = PresentationModel::new();
    model.set_display_preset(Some("debug"));
    model.set_display_items(&preset_items("debug"));

    // Turn 1 step 1 left unclosed.
    model.apply(&ev(1, kind::TURN, json!({"turn": 1, "boundary": "start"})));
    model.apply(&ev(
        2,
        kind::STEP,
        json!({"turn": 1, "step": 1, "boundary": "start"}),
    ));
    // Turn 2 step 1 starts and ends; must NOT close turn 1 step 1.
    model.apply(&ev(3, kind::TURN, json!({"turn": 2, "boundary": "start"})));
    model.apply(&ev(
        4,
        kind::STEP,
        json!({"turn": 2, "step": 1, "boundary": "start"}),
    ));
    model.apply(&ev(
        5,
        kind::STEP,
        json!({"turn": 2, "step": 1, "boundary": "end"}),
    ));
    // Stray end for step 2 without a start (truncated replay) must not panic or close step 1.
    model.apply(&ev(
        6,
        kind::STEP,
        json!({"turn": 2, "step": 2, "boundary": "end"}),
    ));

    let out = render_text(&mut model, 100, 20);
    assert!(out.contains("turn 1 · step 1 · seq 2 · 未结束"), "{out}");
    assert!(out.contains("turn 2 · step 1 · seq 4–5"), "{out}");
}

#[test]
fn turn_completion_layout_and_hover_span_share_exact_columns() {
    let usage = TurnTokenUsage {
        total_tokens: 2400,
        uncached_input_tokens: 1800,
        output_tokens: 600,
        cache_read_tokens: None,
        cache_write_tokens: None,
        reasoning_tokens: None,
        routes: None,
    };
    let CompletionLayout {
        last_row: line,
        usage_span: span,
        ..
    } = turn_completion_layout(
        "回合完成",
        true,
        Some("3.2s"),
        Some((2000, 120)),
        true,
        Some(&usage),
        false,
        100,
        false,
    );
    let (start, end) = span.expect("usage span must exist");
    let prefix = format!(
        "{}    {}    ",
        tw!(k::FS_ELAPSED, "d" => "3.2s"),
        tw!(k::TL_TURN_SPEED, "v" => "60.0")
    );
    let before_w = UnicodeWidthStr::width(prefix.as_str());
    assert_eq!(start, before_w, "line={line}");
    assert!(end > start && end <= UnicodeWidthStr::width(line.as_str()));

    // Default footer hides usage and advertises no hover span.
    let CompletionLayout {
        last_row: def_line,
        usage_span: def_span,
        ..
    } = turn_completion_layout(
        "回合完成",
        true,
        Some("3.2s"),
        Some((2000, 120)),
        false,
        Some(&usage),
        false,
        100,
        false,
    );
    assert!(def_span.is_none());
    assert!(!def_line.contains("Tokens"), "{def_line}");

    // When turnTiming is off, both elapsed and output speed are hidden, while
    // the independent turnUsage toggle and hover span remain available.
    let CompletionLayout {
        last_row: no_timing_line,
        usage_span: no_timing_span,
        ..
    } = turn_completion_layout(
        "回合完成",
        false,
        Some("3.2s"),
        Some((2000, 120)),
        true,
        Some(&usage),
        false,
        100,
        false,
    );
    assert!(!no_timing_line.contains("3.2s"), "{no_timing_line}");
    assert!(!no_timing_line.contains("60.0 tok/s"), "{no_timing_line}");
    assert!(no_timing_line.contains("2,400 Tokens"), "{no_timing_line}");
    assert!(
        no_timing_span.is_some(),
        "usage hover span must remain active"
    );
}

#[test]
fn intermediate_prose_followed_by_tool_and_turn_end_never_gets_final_star() {
    let mut model = PresentationModel::new();
    model.set_display_preset(Some("default"));
    model.set_display_items(&preset_items("default"));

    model.apply(&ev_t(
        1,
        kind::TURN,
        1_000.0,
        json!({"turn": 1, "boundary": "start"}),
    ));
    model.apply(&ev_t(
        2,
        kind::USER_MESSAGE,
        1_000.0,
        json!({"content": "检查一下"}),
    ));
    model.apply(&ev_t(
        3,
        kind::ASSISTANT_MESSAGE,
        1_200.0,
        json!({"content": "我先看一下文件。"}),
    ));
    model.apply(&ev(
        4,
        kind::TOOL_CALL,
        json!({"callId": "c1", "name": "read", "turn": 1, "step": 1, "view": {"card": "read", "path": "a.rs"}}),
    ));
    model.apply(&ev(
        5,
        kind::TOOL_RESULT,
        json!({"callId": "c1", "name": "read", "turn": 1, "step": 1, "view": {"card": "read", "path": "a.rs"}}),
    ));
    model.apply(&ev_t(
        6,
        kind::TURN,
        2_000.0,
        json!({"turn": 1, "boundary": "end", "reason": {"kind": "completed"}}),
    ));

    let incremental = render_text(&mut model, 90, 20);
    assert!(
        !incremental.contains("✦ 我先看一下文件。"),
        "turn/end must not re-promote intermediate prose: {incremental}"
    );
    model.rebuild_projection();
    let rebuilt = render_text(&mut model, 90, 20);
    assert_eq!(incremental, rebuilt);
}

#[test]
fn userless_turns_and_hidden_tools_preserve_turn_scope_final_star() {
    let mut model = PresentationModel::new();
    model.set_display_preset(Some("default"));
    model.set_display_items(&preset_items("default"));

    // Two consecutive User-less turns must each keep their own final star.
    model.apply(&ev_t(
        1,
        kind::TURN,
        1_000.0,
        json!({"turn": 1, "boundary": "start"}),
    ));
    model.apply(&ev_t(
        2,
        kind::ASSISTANT_MESSAGE,
        1_200.0,
        json!({"content": "第一轮答复。"}),
    ));
    model.apply(&ev_t(
        3,
        kind::TURN,
        1_500.0,
        json!({"turn": 1, "boundary": "end", "reason": {"kind": "completed"}}),
    ));
    model.apply(&ev_t(
        4,
        kind::TURN,
        2_000.0,
        json!({"turn": 2, "boundary": "start"}),
    ));
    model.apply(&ev_t(
        5,
        kind::ASSISTANT_MESSAGE,
        2_200.0,
        json!({"content": "第二轮答复。"}),
    ));
    model.apply(&ev_t(
        6,
        kind::TURN,
        2_500.0,
        json!({"turn": 2, "boundary": "end", "reason": {"kind": "completed"}}),
    ));

    let out = render_text(&mut model, 90, 20);
    assert!(out.contains("✦ 第一轮答复。"), "{out}");
    assert!(out.contains("✦ 第二轮答复。"), "{out}");

    // Hidden tools (`tools: false`) following prose still strip `✦`.
    let mut hidden_model = PresentationModel::new();
    let mut items = preset_items("default");
    items.insert("tools".into(), false);
    hidden_model.set_display_preset(Some("custom"));
    hidden_model.set_display_items(&items);
    hidden_model.apply(&ev_t(
        1,
        kind::TURN,
        1_000.0,
        json!({"turn": 1, "boundary": "start"}),
    ));
    hidden_model.apply(&ev_t(
        2,
        kind::ASSISTANT_MESSAGE,
        1_100.0,
        json!({"content": "准备执行隐藏工具。"}),
    ));
    hidden_model.apply(&ev(
        3,
        kind::TOOL_CALL,
        json!({"callId": "h1", "name": "read", "view": {"card": "read", "path": "a.rs"}}),
    ));
    hidden_model.apply(&ev(
        4,
        kind::TOOL_RESULT,
        json!({"callId": "h1", "name": "read", "view": {"card": "read", "path": "a.rs"}}),
    ));
    hidden_model.apply(&ev_t(
        5,
        kind::TURN,
        1_500.0,
        json!({"turn": 1, "boundary": "end", "reason": {"kind": "completed"}}),
    ));
    let hidden_out = render_text(&mut hidden_model, 90, 20);
    assert!(
        !hidden_out.contains("✦ 准备执行隐藏工具。"),
        "hidden tool must still strip star from earlier prose: {hidden_out}"
    );
}

#[test]
fn expanded_group_tail_append_updates_real_header_for_three_plus_members() {
    let mut model = PresentationModel::new();
    model.set_display_preset(Some("verbose"));
    model.set_display_items(&preset_items("verbose"));

    for (seq_c, seq_r, id, path) in [(1, 2, "r1", "a.rs"), (3, 4, "r2", "b.rs")] {
        model.apply(&ev(
            seq_c,
            kind::TOOL_CALL,
            json!({"callId": id, "name": "read", "view": {"card": "read", "path": path}}),
        ));
        model.apply(&ev(
            seq_r,
            kind::TOOL_RESULT,
            json!({"callId": id, "name": "read", "isError": false, "view": {"card": "read", "path": path, "lines": [{"number": 1, "text": "x"}]}}),
        ));
    }

    let first_id = model
        .entries
        .iter()
        .find(|e| e.group_header)
        .expect("2-member group header expected")
        .first_id;
    model.expanded_tool_groups.insert(first_id);
    model.rebuild_projection();

    // Direct settled append (hits append_entry_tail expanded-group walk-back).
    model.apply(&ev(
        5,
        kind::TOOL_RESULT,
        json!({"callId": "r3", "name": "read", "isError": false, "view": {"card": "read", "path": "c.rs", "lines": [{"number": 1, "text": "y"}]}}),
    ));
    let after_three = render_text(&mut model, 100, 20);
    assert!(after_three.contains("× 3"), "{after_three}");
    assert!(after_three.contains("c.rs"), "{after_three}");
    model.rebuild_projection();
    let rebuilt_three = render_text(&mut model, 100, 20);
    assert_eq!(after_three, rebuilt_three);

    // Call -> result append (hits rebuild_run_region on expanded 3-member group).
    model.apply(&ev(
        6,
        kind::TOOL_CALL,
        json!({"callId": "r4", "name": "read", "view": {"card": "read", "path": "d.rs"}}),
    ));
    model.apply(&ev(
        7,
        kind::TOOL_RESULT,
        json!({"callId": "r4", "name": "read", "isError": false, "view": {"card": "read", "path": "d.rs", "lines": [{"number": 1, "text": "z"}]}}),
    ));
    let after_four = render_text(&mut model, 100, 20);
    assert!(after_four.contains("× 4"), "{after_four}");
    model.rebuild_projection();
    let rebuilt_four = render_text(&mut model, 100, 20);
    assert_eq!(after_four, rebuilt_four);
}

#[test]
fn missing_step_fields_and_debug_links_never_fabricate_relations() {
    let mut model = PresentationModel::new();
    model.set_display_preset(Some("debug"));
    model.set_display_items(&preset_items("debug"));

    model.apply(&ev(1, kind::TURN, json!({"turn": 1, "boundary": "start"})));
    model.apply(&ev(
        2,
        kind::STEP,
        json!({"turn": 1, "step": 1, "boundary": "start"}),
    ));
    // Missing `step` on step/end must NOT close open step 1.
    model.apply(&ev(3, kind::STEP, json!({"turn": 1, "boundary": "end"})));
    // Orphan result without a call_seq: must only show `result seq`, never fabricated call_seq.
    model.apply(&ev(
        4,
        kind::TOOL_RESULT,
        json!({"callId": "orphan1", "name": "read", "view": {"card": "read", "path": "x.rs"}}),
    ));

    let tool_entry_id = model
        .entries
        .iter()
        .find(|e| e.kind == FullscreenNodeKind::Tool)
        .expect("tool entry")
        .primary_id();
    model.selected_id = Some(tool_entry_id);

    let out = render_text(&mut model, 100, 24);
    assert!(out.contains("turn 1 · step 1 · seq 2 · 未结束"), "{out}");
    assert!(out.contains("result seq 4"), "{out}");
    assert!(
        !out.contains("call seq"),
        "must not fabricate call seq: {out}"
    );
}

#[test]
fn rc1_task_blocked_or_unknown_stays_unmerged_and_detailed_rows_align() {
    let mut model = PresentationModel::new();
    model.set_display_preset(Some("verbose"));
    model.set_display_items(&preset_items("verbose"));

    // Normal todo_write followed by blocked todo_write must NOT merge into a success group.
    let ok_args = json!({
        "todos": [
            {"id": "1", "content": "scan", "status": "completed"},
            {"id": "2", "content": "patch", "status": "in_progress"}
        ]
    });
    let blocked_args = json!({
        "todos": [
            {"id": "1", "content": "scan", "status": "completed"},
            {"id": "2", "content": "deploy", "status": "pending", "blocked_by": ["3"]}
        ]
    });
    model.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "td1", "name": "todo_write", "arguments": ok_args.to_string(), "view": {"card": "generic", "title": "更新任务"}}),
    ));
    model.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({"callId": "td1", "name": "todo_write", "isError": false, "view": {"card": "generic", "title": "更新任务"}}),
    ));
    model.apply(&ev(
        3,
        kind::TOOL_CALL,
        json!({"callId": "td2", "name": "todo_write", "arguments": blocked_args.to_string(), "view": {"card": "generic", "title": "更新任务"}}),
    ));
    model.apply(&ev(
        4,
        kind::TOOL_RESULT,
        json!({"callId": "td2", "name": "todo_write", "isError": false, "view": {"card": "generic", "title": "更新任务"}}),
    ));

    // Detailed single read rows with short and long targets share aligned result columns.
    model.apply(&ev(
        5,
        kind::TOOL_CALL,
        json!({"callId": "s1", "name": "read", "view": {"card": "read", "path": "a.rs"}}),
    ));
    model.apply(&ev(
        6,
        kind::TOOL_RESULT,
        json!({"callId": "s1", "name": "read", "isError": false, "view": {"card": "read", "path": "a.rs", "lines": [{"number": 1, "text": "fn a() {}"}]}}),
    ));
    model.apply(&ev(
        7,
        kind::TOOL_CALL,
        json!({"callId": "s2", "name": "bash", "view": {"card": "terminal", "title": "cargo test --workspace --all-targets -- --nocapture"}}),
    ));
    model.apply(&ev(
        8,
        kind::TOOL_RESULT,
        json!({"callId": "s2", "name": "bash", "isError": false, "view": {"card": "terminal", "title": "cargo test --workspace --all-targets -- --nocapture", "exitCode": 0, "output": "ok"}}),
    ));

    let wide = render_text(&mut model, 100, 24);
    assert!(
        !wide.contains("× 2"),
        "blocked task must not merge with normal task: {wide}"
    );
    assert!(wide.contains("1/2 完成 · 1 受阻"), "{wide}");
    assert!(wide.contains("1 行"), "{wide}");
    assert!(wide.contains("exit 0"), "{wide}");

    let vp44 = model.viewport(44, 24);
    for row in &vp44.rows {
        assert!(
            UnicodeWidthStr::width(row.to_string().as_str()) <= 44,
            "narrow detailed row overflowed 44 cols: {:?}",
            row.to_string()
        );
    }
    let narrow = vp44
        .rows
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        narrow.contains("exit 0"),
        "result must remain visible at 44 cols: {narrow}"
    );
}

fn runtime_context_event(seq: u32, body: &str) -> PresentationEvent {
    let mut event = ev(
        seq,
        kind::USER_MESSAGE,
        json!({
            "content": body,
            "source": {"kind": "runtime-context", "form": "snapshot"}
        }),
    );
    event.display = Some(crate::dto::DisplayHint {
        item: Some("contextInjection".into()),
        label: Some("Runtime context".into()),
        body: Some(body.into()),
        raw: Some(json!({"source": {"kind": "runtime-context", "form": "snapshot"}})),
        node: None,
        title: None,
    });
    event
}

fn plugin_timeline_tree_event(seq: u32, call_id: &str) -> PresentationEvent {
    let mut event = ev(
        seq,
        "plugin:timeline/tree",
        json!({"version": 1, "callId": call_id, "tree": {"id": "tree-1", "title": "Release review"}}),
    );
    event.display = Some(crate::dto::DisplayHint {
        item: Some("unknownFallback".into()),
        label: Some("Unknown event · plugin:timeline/tree".into()),
        body: Some("{}".into()),
        raw: None,
        node: None,
        title: None,
    });
    event
}

#[test]
fn rc1_plan3_grouping_and_blocked_status_across_steps_and_thinking() {
    let mut default_items = preset_items("default");
    default_items.insert("contextInjection".into(), false);
    default_items.insert("unknownFallback".into(), false);
    let mut verbose_items = preset_items("verbose");
    verbose_items.insert("contextInjection".into(), true);
    verbose_items.insert("unknownFallback".into(), false);

    let events = vec![
        ev_t(
            1,
            kind::TURN,
            1_000.0,
            json!({"turn": 1, "boundary": "start"}),
        ),
        ev_t(
            2,
            kind::USER_MESSAGE,
            1_000.0,
            json!({"content": "推进发布计划"}),
        ),
        ev(
            3,
            kind::STEP,
            json!({"turn": 1, "step": 1, "boundary": "start"}),
        ),
        // 1. timeline_tree creation (no progress, returns activeTree + trees)
        ev(
            4,
            kind::TOOL_CALL,
            json!({"callId": "p1", "name": "timeline_tree", "turn": 1, "step": 1, "arguments": "{\"action\":\"start\",\"title\":\"Release review\"}", "view": {"card": "generic", "title": "timeline_tree"}}),
        ),
        plugin_timeline_tree_event(5, "p1"),
        ev(
            6,
            kind::TOOL_RESULT,
            json!({
                "callId": "p1",
                "name": "timeline_tree",
                "turn": 1,
                "step": 1,
                "isError": false,
                "view": {"card": "generic", "title": "timeline_tree"},
                "rawContent": [{"type": "text", "text": json!({"activeTree": "tree-1", "trees": [{"id": "tree-1", "title": "Release review"}]}).to_string()}]
            }),
        ),
        ev(
            7,
            kind::STEP,
            json!({"turn": 1, "step": 1, "boundary": "end"}),
        ),
        ev(
            8,
            kind::STEP,
            json!({"turn": 1, "step": 2, "boundary": "start"}),
        ),
        runtime_context_event(9, "[working-directory:current]\ncwd"),
        // 2. timeline_tasks #1 (after: 0.0, two tasks active/pending)
        ev(
            10,
            kind::TOOL_CALL,
            json!({"callId": "p2", "name": "timeline_tasks", "turn": 1, "step": 2, "arguments": "{\"tasks\":[{\"id\":\"t1\",\"status\":\"active\"}]}", "view": {"card": "generic", "title": "timeline_tasks"}}),
        ),
        plugin_timeline_tree_event(11, "p2"),
        ev(
            12,
            kind::TOOL_RESULT,
            json!({
                "callId": "p2",
                "name": "timeline_tasks",
                "turn": 1,
                "step": 2,
                "isError": false,
                "view": {"card": "generic", "title": "timeline_tasks"},
                "rawContent": [{"type": "text", "text": json!({"tree": "tree-1", "progress": {"progress": 0, "status": "active"}}).to_string()}],
                "rawMeta": {"timeline": {"tree": "tree-1", "title": "Release review", "before": 0, "after": 0, "total": 2, "tasks": [{"id": "t1", "status": "active"}, {"id": "t2", "status": "pending"}]}}
            }),
        ),
        ev(
            13,
            kind::STEP,
            json!({"turn": 1, "step": 2, "boundary": "end"}),
        ),
        ev(
            14,
            kind::STEP,
            json!({"turn": 1, "step": 3, "boundary": "start"}),
        ),
        // Routine runtime-context + settled collapsed untouched Thinking between timeline_tasks #1 and #2
        runtime_context_event(15, "[sandbox:policy]\ndanger-full-access"),
        ev(
            16,
            kind::ASSISTANT_MESSAGE,
            json!({"thinking": "先完成第一项任务，再更新阻塞状态。"}),
        ),
        // 3. timeline_tasks #2 (delta with only 1 done task, whole-tree ratio after: 0.5 -> 50%, NOT 100%)
        ev(
            17,
            kind::TOOL_CALL,
            json!({"callId": "p3", "name": "timeline_tasks", "turn": 1, "step": 3, "arguments": "{\"tasks\":[{\"id\":\"t1\",\"status\":\"done\"}]}", "view": {"card": "generic", "title": "timeline_tasks"}}),
        ),
        plugin_timeline_tree_event(18, "p3"),
        ev(
            19,
            kind::TOOL_RESULT,
            json!({
                "callId": "p3",
                "name": "timeline_tasks",
                "turn": 1,
                "step": 3,
                "isError": false,
                "view": {"card": "generic", "title": "timeline_tasks"},
                "rawContent": [{"type": "text", "text": json!({"tree": "tree-1", "progress": {"progress": 0.5, "status": "pending"}}).to_string()}],
                "rawMeta": {"timeline": {"tree": "tree-1", "title": "Release review", "before": 0, "after": 0.5, "total": 1, "tasks": [{"id": "t1", "status": "done"}]}}
            }),
        ),
        ev(
            20,
            kind::STEP,
            json!({"turn": 1, "step": 3, "boundary": "end"}),
        ),
        ev(
            21,
            kind::STEP,
            json!({"turn": 1, "step": 4, "boundary": "start"}),
        ),
        // 4. timeline_tasks #3 (delta with 1 blocked task, whole-tree ratio after: 0.5 -> 50%)
        ev(
            22,
            kind::TOOL_CALL,
            json!({"callId": "p4", "name": "timeline_tasks", "turn": 1, "step": 4, "arguments": "{\"tasks\":[{\"id\":\"t2\",\"status\":\"blocked\"}]}", "view": {"card": "generic", "title": "timeline_tasks"}}),
        ),
        plugin_timeline_tree_event(23, "p4"),
        ev(
            24,
            kind::TOOL_RESULT,
            json!({
                "callId": "p4",
                "name": "timeline_tasks",
                "turn": 1,
                "step": 4,
                "isError": false,
                "view": {"card": "generic", "title": "timeline_tasks"},
                "rawContent": [{"type": "text", "text": json!({"tree": "tree-1", "progress": {"progress": 0.5, "status": "blocked"}}).to_string()}],
                "rawMeta": {"timeline": {"tree": "tree-1", "title": "Release review", "before": 0.5, "after": 0.5, "total": 1, "tasks": [{"id": "t2", "status": "blocked"}]}}
            }),
        ),
        ev(
            25,
            kind::STEP,
            json!({"turn": 1, "step": 4, "boundary": "end"}),
        ),
        ev(
            26,
            kind::STEP,
            json!({"turn": 1, "step": 5, "boundary": "start"}),
        ),
        // 5. timeline_read (full snapshot with tree.progress = 0.5, status = blocked)
        ev(
            27,
            kind::TOOL_CALL,
            json!({"callId": "p5", "name": "timeline_read", "turn": 1, "step": 5, "arguments": "{}", "view": {"card": "generic", "title": "timeline_read"}}),
        ),
        ev(
            28,
            kind::TOOL_RESULT,
            json!({
                "callId": "p5",
                "name": "timeline_read",
                "turn": 1,
                "step": 5,
                "isError": false,
                "view": {"card": "generic", "title": "timeline_read"},
                "rawContent": [{"type": "text", "text": json!({"tree": {"id": "tree-1", "title": "Release review", "progress": {"progress": 0.5, "status": "blocked"}, "tasks": [{"id": "t1", "status": "done"}, {"id": "t2", "status": "blocked"}]}}).to_string()}]
            }),
        ),
        ev(
            29,
            kind::STEP,
            json!({"turn": 1, "step": 5, "boundary": "end"}),
        ),
        ev(
            30,
            kind::STEP,
            json!({"turn": 1, "step": 6, "boundary": "start"}),
        ),
        runtime_context_event(31, "[timeline:maintenance]\ncheckpoint"),
        ev(
            32,
            kind::ASSISTANT_MESSAGE,
            json!({"thinking": "拉取下一项任务确认阻塞项。"}),
        ),
        // 6. timeline_pull
        ev(
            33,
            kind::TOOL_CALL,
            json!({"callId": "p6", "name": "timeline_pull", "turn": 1, "step": 6, "arguments": "{}", "view": {"card": "generic", "title": "timeline_pull"}}),
        ),
        ev(
            34,
            kind::TOOL_RESULT,
            json!({
                "callId": "p6",
                "name": "timeline_pull",
                "turn": 1,
                "step": 6,
                "isError": false,
                "view": {"card": "generic", "title": "timeline_pull"},
                "rawContent": [{"type": "text", "text": json!({"tree": {"id": "tree-1", "title": "Release review", "progress": {"progress": 0.5, "status": "blocked"}}, "next": "recheck-blocked", "counts": {"active": 0, "pending": 0, "blocked": 1, "paused": 0, "done": 1}, "tasks": [{"id": "t2", "title": "Confirm release approval", "status": "blocked"}]}).to_string()}]
            }),
        ),
        ev(
            35,
            kind::STEP,
            json!({"turn": 1, "step": 6, "boundary": "end"}),
        ),
        ev_t(
            36,
            kind::ASSISTANT_MESSAGE,
            2_000.0,
            json!({"content": "已完成 50%，审批受阻。"}),
        ),
    ];

    let mut model = PresentationModel::new();
    model.set_display_preset(Some("default"));
    model.set_display_items(&default_items);
    for e in &events {
        model.apply(e);
    }

    let default_live = render_text(&mut model, 100, 30);
    assert!(
        default_live.contains("创建计划 × 1")
            && default_live.contains("更新任务 × 3")
            && default_live.contains("读取计划 × 1")
            && default_live.contains("拉取任务 × 1"),
        "{default_live}"
    );
    assert!(
        !default_live.contains("未知"),
        "active/paused must not be treated as unknown: {default_live}"
    );
    model.rebuild_projection();
    let default_replay = render_text(&mut model, 100, 30);
    assert_eq!(default_live, default_replay);

    let batch = model
        .entries
        .iter()
        .find(|e| e.group_header)
        .unwrap()
        .primary_id();
    model.selected_id = Some(batch);
    model.toggle_selected_fold();
    let opened = render_text(&mut model, 100, 36);
    assert!(
        opened.contains("思考 × 2") && opened.contains("50% · 1 项受阻"),
        "{opened}"
    );
    assert_eq!(opened.matches("更新任务").count(), 4, "{opened}");
    let first = opened.find("先完成第一项任务，再更新阻塞状态。").unwrap();
    let second = opened.find("拉取下一项任务确认阻塞项。").unwrap();
    assert!(
        first < opened.rfind("更新任务").unwrap() && opened.rfind("更新任务").unwrap() < second,
        "{opened}"
    );
    model.selected_id = Some(batch);
    model.toggle_selected_fold();
    assert_eq!(render_text(&mut model, 100, 30), default_live);

    // Detailed (verbose): 4 action rows, runtime-context bridged inside 更新任务 × 3
    model.set_display_preset(Some("verbose"));
    model.set_display_items(&verbose_items);
    let verbose_out = render_text(&mut model, 110, 30);
    assert!(verbose_out.contains("创建计划"), "{verbose_out}");
    assert!(verbose_out.contains("已创建"), "{verbose_out}");
    assert!(verbose_out.contains("更新任务 × 3"), "{verbose_out}");
    assert!(
        verbose_out.contains("0% → 50% → 50% · 1 项受阻"),
        "{verbose_out}"
    );
    assert!(verbose_out.contains("读取计划"), "{verbose_out}");
    assert!(verbose_out.contains("50% · 1 项受阻"), "{verbose_out}");
    assert!(verbose_out.contains("拉取任务"), "{verbose_out}");

    // Local refresh on bridged runtime-context and bridged Thinking must match replay.
    let bridged_ctx_idx = model
        .nodes
        .iter()
        .position(|n| n.seq == 15)
        .expect("runtime-context seq 15");
    let bridged_thinking_idx = model
        .nodes
        .iter()
        .position(|n| n.seq == 16)
        .expect("thinking seq 16");
    model.rebuild_run_region(bridged_ctx_idx);
    assert_eq!(verbose_out, render_text(&mut model, 110, 30));
    model.rebuild_run_region(bridged_thinking_idx);
    assert_eq!(verbose_out, render_text(&mut model, 110, 30));

    // Expanding 更新任务 × 3 must reveal bridged Runtime context and Thinking in original order
    // while header count stays 3 (Tools only).
    let group_header = model
        .entries
        .iter()
        .find(|e| e.group_header && e.group_verb.as_deref() == Some("更新任务"))
        .expect("更新任务 × 3 header")
        .clone();
    assert_eq!(group_header.group_count, 3);
    let member_seqs: Vec<u32> = group_header
        .member_ids
        .as_deref()
        .expect("member_ids")
        .iter()
        .filter_map(|id| model.source_node(*id).map(|n| n.seq))
        .collect();
    assert_eq!(member_seqs, vec![10, 15, 16, 17, 22]);
    model.expanded_tool_groups.insert(group_header.first_id);
    model.rebuild_projection();
    let expanded_out = render_text(&mut model, 110, 40);
    let pos_ctx = expanded_out
        .find("Runtime context")
        .expect("expanded runtime-context");
    let pos_thinking = expanded_out.find("Thinking").expect("expanded thinking");
    assert!(
        pos_ctx < pos_thinking,
        "original order must be preserved: {expanded_out}"
    );
}

#[test]
fn rc1_files_apply_patch_three_files_and_generic_read_counts() {
    let mut model = PresentationModel::new();
    model.set_display_preset(Some("default"));
    model.set_display_items(&preset_items("default"));

    // Two generic-card reads with result_meta.{path, lines, totalLines}
    model.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "r1", "name": "read", "arguments": "{\"file_path\":\"src/a.txt\"}", "view": {"card": "generic", "title": "read"}}),
    ));
    model.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({"callId": "r1", "name": "read", "isError": false, "view": {"card": "generic", "title": "read"}, "rawMeta": {"path": "src/a.txt", "lines": 10, "totalLines": 20}}),
    ));
    model.apply(&ev(
        3,
        kind::TOOL_CALL,
        json!({"callId": "r2", "name": "read", "arguments": "{\"file_path\":\"src/b.txt\"}", "view": {"card": "generic", "title": "read"}}),
    ));
    model.apply(&ev(
        4,
        kind::TOOL_RESULT,
        json!({"callId": "r2", "name": "read", "isError": false, "view": {"card": "generic", "title": "read"}, "rawMeta": {"path": "src/b.txt", "lines": 5, "totalLines": 5}}),
    ));
    // Multi-file apply_patch: M a.txt, A b.txt and D c.txt with measured result diffs
    let patch_input = "*** Begin Patch\n*** Update File: src/a.txt\n@@\n-old\n+new\n*** Add File: src/b.txt\n+line1\n+line2\n*** Delete File: src/c.txt\n-gone\n*** End Patch";
    model.apply(&ev(
        5,
        kind::TOOL_CALL,
        json!({"callId": "ap1", "name": "apply_patch", "arguments": json!({"input": patch_input}).to_string(), "view": {"card": "generic", "title": "apply_patch"}}),
    ));
    model.apply(&ev(
        6,
        kind::TOOL_RESULT,
        json!({
            "callId": "ap1",
            "name": "apply_patch",
            "isError": false,
            "view": {"card": "generic", "title": "apply_patch"},
            "rawMeta": {"diffs": [
                {"path": "src/a.txt", "oldText": "old", "newText": "new"},
                {"path": "src/b.txt", "newText": "line1\nline2\n"},
                {"path": "src/c.txt", "oldText": "gone\n"}
            ]},
            "rawContent": "Success. Updated the following files:\nM src/a.txt\nA src/b.txt\nD src/c.txt"
        }),
    ));

    let default_out = render_text(&mut model, 100, 20);
    assert!(
        default_out.contains("读取 × 2") && default_out.contains("✓ 已改 · 3"),
        "{default_out}"
    );

    model.set_display_preset(Some("verbose"));
    model.set_display_items(&preset_items("verbose"));
    let verbose_out = render_text(&mut model, 110, 20);
    assert!(verbose_out.contains("读取 × 2"), "{verbose_out}");
    assert!(verbose_out.contains("共 15 行"), "{verbose_out}");
    assert!(verbose_out.contains("补丁"), "{verbose_out}");
    assert!(verbose_out.contains("+3 -2"), "{verbose_out}");
}

#[test]
fn narrow_44_col_path_preserves_tail_filename() {
    let mut model = PresentationModel::new();
    model.set_display_preset(Some("verbose"));
    model.set_display_items(&preset_items("verbose"));

    let long_path = "packages/dsh-build-plugin/src/runtime/deeply/nested/config_loader.ts";
    model.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "np1", "name": "read", "view": {"card": "read", "path": long_path}}),
    ));
    model.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({"callId": "np1", "name": "read", "isError": false, "view": {"card": "read", "path": long_path, "lines": [{"number": 1, "text": "export {};"}]}}),
    ));

    let vp44 = model.viewport(44, 12);
    for row in &vp44.rows {
        assert!(
            UnicodeWidthStr::width(row.to_string().as_str()) <= 44,
            "overflowed 44 cols: {:?}",
            row.to_string()
        );
    }
    let out = vp44
        .rows
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        out.contains("config_loader.ts"),
        "tail filename must stay visible: {out}"
    );
    assert!(
        out.contains("1 行"),
        "result column must stay visible: {out}"
    );
}

#[test]
fn failed_or_stopped_apply_patch_never_guesses_from_arguments() {
    let mut model = PresentationModel::new();
    model.set_display_preset(Some("default"));
    model.set_display_items(&preset_items("default"));

    let patch_input =
        "*** Begin Patch\n*** Add File: src/phantom.txt\n+should not count\n*** End Patch";
    // Stopped patch (isError: false, meta.stopped: true) must NOT merge or count phantom file.
    model.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "st1", "name": "apply_patch", "arguments": json!({"input": patch_input}).to_string(), "view": {"card": "generic", "title": "apply_patch"}}),
    ));
    model.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({
            "callId": "st1",
            "name": "apply_patch",
            "isError": false,
            "view": {"card": "generic", "title": "apply_patch"},
            "rawMeta": {"stopped": true},
            "rawContent": "A src/phantom.txt"
        }),
    ));
    // Failed patch (isError: true) must NOT count phantom file.
    model.apply(&ev(
        3,
        kind::TOOL_CALL,
        json!({"callId": "fl1", "name": "apply_patch", "arguments": json!({"input": patch_input}).to_string(), "view": {"card": "generic", "title": "apply_patch"}}),
    ));
    model.apply(&ev(
        4,
        kind::TOOL_RESULT,
        json!({
            "callId": "fl1",
            "name": "apply_patch",
            "isError": true,
            "view": {"card": "generic", "title": "apply_patch"},
            "rawContent": "Failed to apply patch"
        }),
    ));

    let out = render_text(&mut model, 100, 20);
    assert!(
        !out.contains("× 2"),
        "stopped/failed patches must not group: {out}"
    );
    assert!(
        !out.contains("1 个文件"),
        "stopped/failed patches must not count files: {out}"
    );
    assert!(
        !out.contains("+1"),
        "stopped/failed patches must not guess lines from input: {out}"
    );
}

#[test]
fn collapsed_thinking_bridges_replay_live_and_refresh_identically() {
    let events = vec![
        ev(1, kind::TURN, json!({"turn": 1, "boundary": "start"})),
        ev(
            2,
            kind::TOOL_CALL,
            json!({"callId": "t1", "name": "read", "view": {"card": "read", "path": "a.rs"}}),
        ),
        ev(
            3,
            kind::TOOL_RESULT,
            json!({"callId": "t1", "name": "read", "isError": false, "view": {"card": "read", "path": "a.rs", "lines": [{"number": 1, "text": "a"}]}}),
        ),
        ev(4, kind::ASSISTANT_CHUNK, json!({"thinking": "分析下一步"})),
        ev(
            5,
            kind::ASSISTANT_MESSAGE,
            json!({"thinking": "分析下一步"}),
        ),
        ev(
            6,
            kind::TOOL_CALL,
            json!({"callId": "t2", "name": "read", "view": {"card": "read", "path": "b.rs"}}),
        ),
        ev(
            7,
            kind::TOOL_RESULT,
            json!({"callId": "t2", "name": "read", "isError": false, "view": {"card": "read", "path": "b.rs", "lines": [{"number": 1, "text": "b"}]}}),
        ),
    ];

    // Live incremental fold
    let mut live = PresentationModel::new();
    live.set_display_preset(Some("default"));
    live.set_display_items(&preset_items("default"));
    for e in &events {
        live.apply(e);
    }
    let live_out = render_text(&mut live, 90, 20);
    assert!(live_out.contains("读取 × 2"), "{live_out}");

    // Full replay rebuild
    live.rebuild_projection();
    let replay_out = render_text(&mut live, 90, 20);
    assert_eq!(live_out, replay_out);

    // Local refresh on bridged Thinking node
    let thinking_idx = live
        .nodes
        .iter()
        .position(|n| n.kind == FullscreenNodeKind::Thinking)
        .expect("thinking node");
    live.rebuild_run_region(thinking_idx);
    let refresh_out = render_text(&mut live, 90, 20);
    assert_eq!(live_out, refresh_out);
}

#[test]
fn non_task_tool_with_tasks_argument_is_not_classified_as_task() {
    let mut model = PresentationModel::new();
    model.set_display_preset(Some("verbose"));
    model.set_display_items(&preset_items("verbose"));

    let args =
        json!({"tasks": [{"id": "1", "status": "blocked"}, {"id": "2", "status": "weird_state"}]});
    for (seq_c, seq_r, cid) in [(1, 2, "nt1"), (3, 4, "nt2")] {
        model.apply(&ev(
            seq_c,
            kind::TOOL_CALL,
            json!({"callId": cid, "name": "custom_runner", "arguments": args.to_string(), "view": {"card": "generic", "title": "custom_runner"}}),
        ));
        model.apply(&ev(
            seq_r,
            kind::TOOL_RESULT,
            json!({"callId": cid, "name": "custom_runner", "isError": false, "view": {"card": "generic", "title": "custom_runner"}}),
        ));
    }

    let out = render_text(&mut model, 100, 20);
    assert!(
        out.contains("× 2"),
        "non-task tool with tasks arg must still group normally: {out}"
    );
    assert!(
        !out.contains("受阻"),
        "non-task tool must not be classified as task: {out}"
    );
    assert!(
        !out.contains("未知"),
        "non-task tool must not be classified as task: {out}"
    );
}

#[test]
fn timeline_ratio_one_is_100_percent_and_delta_tasks_do_not_derive_total() {
    let mut model = PresentationModel::new();
    model.set_display_preset(Some("verbose"));
    model.set_display_items(&preset_items("verbose"));

    // Update 1: whole-tree ratio `after: 1` must render `100%`, NOT `1%`.
    model.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "u1", "name": "timeline_tasks", "arguments": "{\"tasks\":[{\"id\":\"t1\",\"status\":\"done\"}]}", "view": {"card": "generic", "title": "timeline_tasks"}}),
    ));
    model.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({
            "callId": "u1",
            "name": "timeline_tasks",
            "isError": false,
            "view": {"card": "generic", "title": "timeline_tasks"},
            "rawMeta": {"timeline": {"tree": "tree-1", "after": 1, "tasks": [{"id": "t1", "status": "done"}]}}
        }),
    ));
    // Update 2: delta with 1/1 done task and NO whole-tree ratio field must NOT derive 100%.
    model.apply(&ev(
        3,
        kind::TOOL_CALL,
        json!({"callId": "u2", "name": "timeline_tasks", "arguments": "{\"tasks\":[{\"id\":\"t2\",\"status\":\"done\"}]}", "view": {"card": "generic", "title": "timeline_tasks"}}),
    ));
    model.apply(&ev(
        4,
        kind::TOOL_RESULT,
        json!({
            "callId": "u2",
            "name": "timeline_tasks",
            "isError": false,
            "view": {"card": "generic", "title": "timeline_tasks"},
            "rawMeta": {"timeline": {"tree": "tree-1", "tasks": [{"id": "t2", "status": "done"}]}}
        }),
    ));

    let out = render_text(&mut model, 110, 20);
    assert!(out.contains("更新任务 × 2"), "{out}");
    assert!(out.contains("100%"), "ratio 1 must render 100%: {out}");
    assert!(
        !out.contains("100% → 100%"),
        "delta without ratio must not derive 100%: {out}"
    );
    assert!(!out.contains("1%"), "ratio 1 must never render 1%: {out}");
}

#[test]
fn blocked_dedup_by_tree_and_task_id_preserves_anonymous_warnings_and_excludes_task_export() {
    let mut model = PresentationModel::new();
    model.set_display_preset(Some("default"));
    model.set_display_items(&preset_items("default"));

    // Tree A: t1 blocked + 1 anonymous blocked task; then t1 unblocked -> 1 anonymous blocked remains.
    model.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "b1", "name": "timeline_tasks", "view": {"card": "generic", "title": "timeline_tasks"}}),
    ));
    model.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({
            "callId": "b1",
            "name": "timeline_tasks",
            "isError": false,
            "view": {"card": "generic", "title": "timeline_tasks"},
            "rawMeta": {"timeline": {"tree": "tree-a", "after": 0.25, "tasks": [{"id": "t1", "status": "blocked"}, {"status": "blocked"}]}}
        }),
    ));
    model.apply(&ev(
        3,
        kind::TOOL_CALL,
        json!({"callId": "b2", "name": "timeline_tasks", "view": {"card": "generic", "title": "timeline_tasks"}}),
    ));
    model.apply(&ev(
        4,
        kind::TOOL_RESULT,
        json!({
            "callId": "b2",
            "name": "timeline_tasks",
            "isError": false,
            "view": {"card": "generic", "title": "timeline_tasks"},
            "rawMeta": {"timeline": {"tree": "tree-a", "after": 0.5, "tasks": [{"id": "t1", "status": "done"}]}}
        }),
    ));
    // Tree B: same task id `t1` blocked in a different tree -> distinct (tree_id, task_id) => total 2 blocked.
    model.apply(&ev(
        5,
        kind::TOOL_CALL,
        json!({"callId": "b3", "name": "timeline_tasks", "view": {"card": "generic", "title": "timeline_tasks"}}),
    ));
    model.apply(&ev(
        6,
        kind::TOOL_RESULT,
        json!({
            "callId": "b3",
            "name": "timeline_tasks",
            "isError": false,
            "view": {"card": "generic", "title": "timeline_tasks"},
            "rawMeta": {"timeline": {"tree": "tree-b", "after": 0.0, "tasks": [{"id": "t1", "status": "blocked"}]}}
        }),
    ));

    let out = render_text(&mut model, 100, 20);
    assert!(out.contains("更新任务 × 3"), "{out}");

    // `task_export` must NOT be misclassified as a task tool.
    let mut export_model = PresentationModel::new();
    export_model.set_display_preset(Some("verbose"));
    export_model.set_display_items(&preset_items("verbose"));
    let args = json!({"tasks": [{"id": "x", "status": "blocked"}]});
    for (seq_c, seq_r, cid) in [(1, 2, "te1"), (3, 4, "te2")] {
        export_model.apply(&ev(
            seq_c,
            kind::TOOL_CALL,
            json!({"callId": cid, "name": "task_export", "arguments": args.to_string(), "view": {"card": "generic", "title": "task_export"}}),
        ));
        export_model.apply(&ev(
            seq_r,
            kind::TOOL_RESULT,
            json!({"callId": cid, "name": "task_export", "isError": false, "view": {"card": "generic", "title": "task_export"}}),
        ));
    }
    let export_out = render_text(&mut export_model, 100, 20);
    assert!(
        export_out.contains("× 2"),
        "task_export must group as ordinary tool: {export_out}"
    );
    assert!(
        !export_out.contains("受阻"),
        "task_export must not be classified as task: {export_out}"
    );
}

#[test]
fn hidden_context_preserves_group_but_todo_and_retry_do_not() {
    let mut default_items = preset_items("default");
    default_items.insert("contextInjection".into(), false);

    let mut ctx_model = PresentationModel::new();
    ctx_model.set_display_preset(Some("default"));
    ctx_model.set_display_items(&default_items);
    ctx_model.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "c1", "name": "read", "view": {"card": "read", "path": "a.rs"}}),
    ));
    ctx_model.apply(&ev(2, kind::TOOL_RESULT, json!({"callId": "c1", "name": "read", "isError": false, "view": {"card": "read", "path": "a.rs", "lines": [{"number": 1, "text": "a"}]}})));
    let mut sys_ctx = ev(3, "system_message", json!({"text": "Policy update"}));
    sys_ctx.display = Some(crate::dto::DisplayHint {
        item: Some("contextInjection".into()),
        label: Some("System instructions".into()),
        body: Some("Policy update".into()),
        raw: None,
        node: None,
        title: None,
    });
    ctx_model.apply(&sys_ctx);
    ctx_model.apply(&ev(
        4,
        kind::TOOL_CALL,
        json!({"callId": "c2", "name": "read", "view": {"card": "read", "path": "b.rs"}}),
    ));
    ctx_model.apply(&ev(5, kind::TOOL_RESULT, json!({"callId": "c2", "name": "read", "isError": false, "view": {"card": "read", "path": "b.rs", "lines": [{"number": 1, "text": "b"}]}})));
    let ctx_out = render_text(&mut ctx_model, 100, 20);
    assert!(
        ctx_out.contains("读取 × 2"),
        "hidden contextInjection split grouping: {ctx_out}"
    );

    let mut todo_model = PresentationModel::new();
    todo_model.set_display_preset(Some("default"));
    todo_model.set_display_items(&default_items);
    todo_model.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "c1", "name": "read", "view": {"card": "read", "path": "a.rs"}}),
    ));
    todo_model.apply(&ev(2, kind::TOOL_RESULT, json!({"callId": "c1", "name": "read", "isError": false, "view": {"card": "read", "path": "a.rs"}})));
    todo_model.apply(&ev(
        3,
        kind::TODO_WRITE,
        json!({"todos": [{"content": "step 1", "status": "pending"}]}),
    ));
    todo_model.apply(&ev(
        4,
        kind::TOOL_CALL,
        json!({"callId": "c2", "name": "read", "view": {"card": "read", "path": "b.rs"}}),
    ));
    todo_model.apply(&ev(5, kind::TOOL_RESULT, json!({"callId": "c2", "name": "read", "isError": false, "view": {"card": "read", "path": "b.rs"}})));
    let todo_out = render_text(&mut todo_model, 100, 20);
    assert!(
        todo_out.contains("读取 × 2"),
        "TodoWrite split the group: {todo_out}"
    );

    let mut retry_model = PresentationModel::new();
    retry_model.set_display_preset(Some("default"));
    retry_model.set_display_items(&default_items);
    retry_model.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "c1", "name": "read", "view": {"card": "read", "path": "a.rs"}}),
    ));
    retry_model.apply(&ev(2, kind::TOOL_RESULT, json!({"callId": "c1", "name": "read", "isError": false, "view": {"card": "read", "path": "a.rs"}})));
    retry_model.apply(&ev(
        3,
        kind::LLM_RETRY,
        json!({"failure": "rate limit", "retry": 1, "maxRetries": 3}),
    ));
    retry_model.apply(&ev(4, kind::LLM_RETRY_STARTED, json!({})));
    retry_model.apply(&ev(
        5,
        kind::TOOL_CALL,
        json!({"callId": "c2", "name": "read", "view": {"card": "read", "path": "b.rs"}}),
    ));
    retry_model.apply(&ev(6, kind::TOOL_RESULT, json!({"callId": "c2", "name": "read", "isError": false, "view": {"card": "read", "path": "b.rs"}})));
    let retry_out = render_text(&mut retry_model, 100, 20);
    assert!(
        retry_out.contains("读取 × 2"),
        "Retry split the group: {retry_out}"
    );
}

#[test]
fn apply_patch_measured_receipt_unifies_default_detailed_and_debug() {
    let cwd = "/repo/snap-apply-patch-update-verbose/cwd";
    let patch_input = "*** Begin Patch\n\
*** Update File: src/a.ts\n\
@@\n\
-export const alpha = 1;\n\
+export const ALPHA = 1;\n\
*** Update File: src/b.ts\n\
@@\n\
-export const beta = 2;\n\
+export const BETA = 2;\n\
*** Add File: src/c.ts\n\
+export const c = 3;\n\
*** End Patch";
    let patch_args = serde_json::json!({ "input": patch_input }).to_string();

    let events = vec![
        ev(
            9,
            kind::USER_MESSAGE,
            json!({
                "source": { "kind": "runtime-context" },
                "sections": [{
                    "name": "working-directory:current",
                    "text": format!("Current working directory: \"{cwd}\".")
                }],
                "content": format!("<system-reminder>\nCurrent working directory: \"{cwd}\".\n</system-reminder>")
            }),
        ),
        ev(
            10,
            kind::TOOL_CALL,
            json!({"callId": "r1", "name": "read", "view": {"card": "read", "path": "src/a.ts"}}),
        ),
        ev(
            11,
            kind::TOOL_RESULT,
            json!({"callId": "r1", "name": "read", "isError": false, "view": {"card": "read", "path": "src/a.ts", "lines": [{"number": 1, "text": "export const alpha = 1;"}]}}),
        ),
        ev(
            12,
            kind::TOOL_CALL,
            json!({"callId": "r2", "name": "read", "view": {"card": "read", "path": "src/b.ts"}}),
        ),
        ev(
            13,
            kind::TOOL_RESULT,
            json!({"callId": "r2", "name": "read", "isError": false, "view": {"card": "read", "path": "src/b.ts", "lines": [{"number": 1, "text": "export const beta = 2;"}]}}),
        ),
        ev(
            21,
            kind::TOOL_CALL,
            json!({
                "callId": "p1",
                "name": "apply_patch",
                "arguments": patch_args,
                "view": {
                    "card": "generic",
                    "title": "apply_patch",
                    "rawInput": { "input": patch_input }
                }
            }),
        ),
        ev(
            22,
            kind::TOOL_RESULT,
            json!({
                "callId": "p1",
                "name": "apply_patch",
                "isError": false,
                "rawMeta": {
                    "stopped": false,
                    "diffs": [
                        {"path": format!("{cwd}/src/c.ts"), "newText": "export const c = 3;\n"},
                        {
                            "path": format!("{cwd}/src/a.ts"),
                            "oldText": "export const alpha = 1;\n",
                            "newText": "export const ALPHA = 1;\n"
                        },
                        {
                            "path": format!("{cwd}/src/b.ts"),
                            "oldText": "export const beta = 2;\n",
                            "newText": "export const BETA = 2;\n"
                        }
                    ]
                },
                "rawContent": [{
                    "type": "text",
                    "text": format!(
                        "Success. Updated the following files:\nA {cwd}/src/c.ts\nM {cwd}/src/a.ts\nM {cwd}/src/b.ts"
                    )
                }],
                "view": {
                    "card": "generic",
                    "title": "apply_patch",
                    "content": [{
                        "type": "text",
                        "text": format!(
                            "Success. Updated the following files:\nA {cwd}/src/c.ts\nM {cwd}/src/a.ts\nM {cwd}/src/b.ts"
                        )
                    }]
                }
            }),
        ),
    ];

    // 1. Default mode: 3 ops, 3 files (not 5), +3 -2.
    let mut def_model = PresentationModel::new();
    def_model.set_display_preset(Some("default"));
    def_model.set_display_items(&preset_items("default"));
    for e in &events {
        def_model.apply(e);
    }
    let def_out = render_text(&mut def_model, 100, 20);
    assert!(
        def_out.contains("读取 × 2")
            && def_out.contains("✓ 已改 · 3")
            && !def_out.contains("src/a.ts"),
        "Default must show stable type counts: {def_out}"
    );

    let mut det_model = PresentationModel::new();
    det_model.set_display_preset(Some("verbose"));
    det_model.set_display_items(&preset_items("verbose"));
    for e in &events {
        det_model.apply(e);
    }
    let det_collapsed = render_text(&mut det_model, 120, 20);
    assert!(
        det_collapsed.contains("src/a.ts")
            && det_collapsed.contains("src/b.ts")
            && det_collapsed.contains("src/c.ts")
            && det_collapsed.contains("+3")
            && det_collapsed.contains("-2"),
        "Detailed file list must show normalized paths and +3/-2: {det_collapsed}"
    );
    let patch_node_id = det_model
        .nodes()
        .iter()
        .find(|n| n.call_id.as_deref() == Some("p1"))
        .expect("apply_patch node")
        .id;
    det_model.jump_end();
    assert_eq!(det_model.selected_id(), Some(patch_node_id));
    det_model.set_selected_fold(false);
    let has_status_path = |rendered: &str, badge: &str, path: &str| {
        rendered.lines().any(|line| {
            let trimmed = line.trim_start_matches(|c: char| {
                c.is_whitespace() || matches!(c, '│' | '├' | '└' | '▸' | '▾' | '•')
            });
            trimmed.strip_prefix(badge).is_some_and(|rest| {
                let after = rest.trim_start();
                after.len() < rest.len()
                    && after.strip_prefix(path).is_some_and(|tail| {
                        tail.is_empty() || tail.chars().next().is_some_and(char::is_whitespace)
                    })
            })
        })
    };
    let det_expanded = render_text(&mut det_model, 120, 40);
    assert!(
        has_status_path(&det_expanded, "改", "src/a.ts")
            && has_status_path(&det_expanded, "改", "src/b.ts")
            && has_status_path(&det_expanded, "增", "src/c.ts")
            && !det_expanded.contains("export const"),
        "{det_expanded}"
    );
    // 3. Debug mode: layered M/M/A + preserved raw 参数 & 返回.
    let mut dbg_model = PresentationModel::new();
    dbg_model.set_display_preset(Some("debug"));
    dbg_model.set_display_items(&preset_items("debug"));
    for e in &events {
        dbg_model.apply(e);
    }
    let dbg_out = render_text(&mut dbg_model, 120, 60);
    assert!(
        has_status_path(&dbg_out, "M", "src/a.ts")
            && has_status_path(&dbg_out, "M", "src/b.ts")
            && has_status_path(&dbg_out, "A", "src/c.ts")
            && dbg_out.contains("-export const alpha = 1;")
            && dbg_out.contains("+export const ALPHA = 1;")
            && dbg_out.contains("+export const c = 3;")
            && dbg_out.contains("参数")
            && dbg_out.contains("返回")
            && dbg_out.contains("Success. Updated the following files:"),
        "Debug mode must show layered M/M/A details and preserve raw 参数/返回: {dbg_out}"
    );
}

#[test]
fn apply_patch_path_normalization_without_cwd_and_no_bare_filename_guess() {
    // Even an unambiguous path does not prove the number of lines written.
    let unique_patch =
        "*** Begin Patch\n*** Add File: src/nested/c.ts\n+export const c = 3;\n*** End Patch";
    let unique_args = serde_json::json!({ "input": unique_patch }).to_string();
    let unique_raw = json!([{
        "type": "text",
        "text": "Success. Updated the following files:\nA /abs/workspace/src/nested/c.ts"
    }]);
    let unmeasured = crate::render::tool::extract_file_change_facts(
        None,
        "apply_patch",
        Some(&unique_args),
        None,
        Some(&unique_raw),
        true,
        false,
        Some(false),
        None,
    )
    .unwrap();
    assert_eq!(unmeasured.entries.len(), 1);
    assert_eq!(unmeasured.total_counts(), None);
    assert!(unmeasured.entries[0].diff_lines.is_empty());
    let measured =
        json!({"diffs":[{"path":"/abs/workspace/src/nested/c.ts","newText":"actual\n"}]});
    let facts = crate::render::tool::extract_file_change_facts(
        None,
        "apply_patch",
        Some(&unique_args),
        Some(&measured),
        Some(&unique_raw),
        true,
        false,
        Some(false),
        None,
    )
    .expect("unique multi-segment suffix should resolve");
    assert_eq!(facts.entries.len(), 1);
    assert_eq!(facts.total_counts(), Some((1, 0)));

    // Bare filename without directory separator must NOT guess/match an absolute path.
    let bare_patch = "*** Begin Patch\n*** Add File: index.ts\n+export const x = 1;\n*** End Patch";
    let bare_args = serde_json::json!({ "input": bare_patch }).to_string();
    let bare_raw = json!([{
        "type": "text",
        "text": "Success. Updated the following files:\nA /abs/workspace/pkg/index.ts"
    }]);
    let bare_facts = crate::render::tool::extract_file_change_facts(
        None,
        "apply_patch",
        Some(&bare_args),
        None,
        Some(&bare_raw),
        true,
        false,
        Some(false),
        None,
    )
    .expect("confirmed A entry exists");
    assert_eq!(bare_facts.entries.len(), 1);
    assert_eq!(
        bare_facts.total_counts(),
        None,
        "bare filename must not guess match to fabricate +1 count"
    );
}

#[test]
fn apply_patch_rejects_failed_stopped_unknown_forged_and_unmeasured_delete() {
    let patch_input =
        "*** Begin Patch\n*** Add File: src/c.ts\n+export const c = 3;\n*** End Patch";
    let patch_args = serde_json::json!({ "input": patch_input }).to_string();
    let ok_raw = json!([{
        "type": "text",
        "text": "Success. Updated the following files:\nA /repo/src/c.ts"
    }]);

    // 1. Failed (isError: true).
    assert!(
        crate::render::tool::extract_file_change_facts(
            None,
            "apply_patch",
            Some(&patch_args),
            None,
            Some(&ok_raw),
            true,
            true,
            Some(true),
            Some("/repo"),
        )
        .is_none()
    );

    // 2. Unknown (result_is_error: None).
    assert!(
        crate::render::tool::extract_file_change_facts(
            None,
            "apply_patch",
            Some(&patch_args),
            None,
            Some(&ok_raw),
            true,
            false,
            None,
            Some("/repo"),
        )
        .is_none()
    );

    // 3. Stopped (rawMeta.stopped: true).
    let stopped_meta = json!({ "stopped": true });
    assert!(
        crate::render::tool::extract_file_change_facts(
            None,
            "apply_patch",
            Some(&patch_args),
            Some(&stopped_meta),
            Some(&ok_raw),
            true,
            false,
            Some(false),
            Some("/repo"),
        )
        .is_none()
    );

    // 4. Forged non-patch output without the required success header.
    let forged_raw = json!([{
        "type": "text",
        "text": "A /repo/src/c.ts\nM /repo/src/a.ts"
    }]);
    assert!(
        crate::render::tool::extract_file_change_facts(
            None,
            "apply_patch",
            Some(&patch_args),
            None,
            Some(&forged_raw),
            true,
            false,
            Some(false),
            Some("/repo"),
        )
        .is_none()
    );

    // 5. Confirmed Delete without oldText or '-' lines must NOT infer 0 lines.
    let del_patch = "*** Begin Patch\n*** Delete File: src/old.ts\n*** End Patch";
    let del_args = serde_json::json!({ "input": del_patch }).to_string();
    let del_raw = json!([{
        "type": "text",
        "text": "Success. Updated the following files:\nD /repo/src/old.ts"
    }]);
    let del_facts = crate::render::tool::extract_file_change_facts(
        None,
        "apply_patch",
        Some(&del_args),
        None,
        Some(&del_raw),
        true,
        false,
        Some(false),
        Some("/repo"),
    )
    .expect("confirmed delete should still count the file");
    assert_eq!(del_facts.entries.len(), 1);
    assert_eq!(del_facts.entries[0].added, None);
    assert_eq!(del_facts.entries[0].deleted, None);
    assert_eq!(
        del_facts.total_counts(),
        None,
        "delete without original text must never infer 0 lines"
    );
}

#[test]
fn detailed_wide_alignment_and_narrow_36_44_priority() {
    use unicode_width::UnicodeWidthStr;

    let style = crate::theme::tool_result_style();
    let warn_style = ratatui::style::Style::default().fg(crate::theme::palette().warning);
    let prefix = Some(ratatui::text::Span::raw("▸ "));

    // 1. Wide screen (100 cols): single rows and `× 3` group header align both target and result columns.
    let rows = [
        crate::render::tool::aligned_tool_row(
            prefix.clone(),
            "创建计划",
            "项目迁移计划",
            Some("已创建"),
            None,
            style,
            false,
            100,
        ),
        crate::render::tool::aligned_tool_row(
            prefix.clone(),
            "更新任务 × 3",
            "规划 · 实现 · 验证",
            Some("0% → 50% → 50% · 1 项受阻"),
            None,
            warn_style,
            true,
            100,
        ),
        crate::render::tool::aligned_tool_row(
            prefix.clone(),
            "写入",
            "src/a.ts · src/b.ts",
            Some("+3 · −2"),
            None,
            style,
            false,
            100,
        ),
        crate::render::tool::aligned_tool_row(
            prefix.clone(),
            "查询任务",
            "任务状态",
            Some("3 项"),
            None,
            style,
            false,
            100,
        ),
    ];
    let target_cols: Vec<usize> = rows
        .iter()
        .zip([
            "项目迁移计划",
            "规划 · 实现 · 验证",
            "src/a.ts · src/b.ts",
            "任务状态",
        ])
        .map(|(line, needle)| {
            let plain: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
            let byte_idx = plain.find(needle).expect("target present");
            UnicodeWidthStr::width(&plain[..byte_idx])
        })
        .collect();
    let result_cols: Vec<usize> = rows
        .iter()
        .zip(["已创建", "0% → 50% → 50% · 1 项受阻", "+3 · −2", "3 项"])
        .map(|(line, needle)| {
            let plain: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
            let byte_idx = plain.find(needle).expect("result present");
            UnicodeWidthStr::width(&plain[..byte_idx])
        })
        .collect();
    assert!(
        target_cols.windows(2).all(|w| w[0] == w[1]),
        "wide-screen target columns must align across single and × N rows: {target_cols:?}"
    );
    assert!(
        result_cols.windows(2).all(|w| w[0] == w[1]),
        "wide-screen result columns must align across single and × N rows: {result_cols:?}"
    );

    // 2. Narrow widths (36 and 44 cols): drop timing first, prioritize blocked status, keep file tails.
    for width in [36usize, 44usize] {
        let blocked_line = crate::render::tool::aligned_tool_row(
            prefix.clone(),
            "更新任务 × 3",
            "规划与分析 · 实现与修复 · 测试与验证",
            Some("0% → 50% → 50% · 1 项受阻"),
            Some("1.8s"),
            warn_style,
            true,
            width,
        );
        let blocked_plain: String = blocked_line
            .spans
            .iter()
            .map(|s| s.content.as_ref())
            .collect();
        assert!(
            UnicodeWidthStr::width(blocked_plain.as_str()) <= width,
            "narrow row must fit within {width} cols: {blocked_plain}"
        );
        assert!(
            blocked_plain.contains("1 项受阻"),
            "narrow {width}-col row must prioritize blocked status: {blocked_plain}"
        );
        assert!(
            !blocked_plain.contains("1.8s"),
            "narrow {width}-col row must drop timing before status/target: {blocked_plain}"
        );

        let multi_path_line = crate::render::tool::aligned_tool_row(
            prefix.clone(),
            "修改",
            "packages/core/src/alpha.ts · packages/core/src/beta.ts · packages/core/src/gamma.ts",
            Some("+3 · −2"),
            Some("420ms"),
            style,
            false,
            width,
        );
        let multi_plain: String = multi_path_line
            .spans
            .iter()
            .map(|s| s.content.as_ref())
            .collect();
        assert!(
            UnicodeWidthStr::width(multi_plain.as_str()) <= width,
            "narrow multi-path row must fit within {width} cols: {multi_plain}"
        );
        assert!(
            !multi_plain.contains("420ms"),
            "narrow {width}-col multi-path row must drop timing first: {multi_plain}"
        );
        assert!(
            multi_plain.contains("alpha.ts")
                || multi_plain.contains("beta.ts")
                || multi_plain.contains("gamma.ts"),
            "narrow {width}-col multi-path row must preserve file tail instead of bare dir prefix: {multi_plain}"
        );
    }
}

#[test]
fn fold_missing_is_error_stays_unknown_and_does_not_aggregate_or_count_diff() {
    let cwd = "/repo/missing-is-error";
    let patch_input =
        "*** Begin Patch\n*** Add File: src/c.ts\n+export const c = 3;\n*** End Patch";
    let patch_args = serde_json::json!({ "input": patch_input }).to_string();

    let mut model = PresentationModel::new();
    model.set_display_preset(Some("default"));
    model.set_display_items(&preset_items("default"));
    model.apply(&ev(
        1,
        kind::USER_MESSAGE,
        json!({
            "source": { "kind": "runtime-context" },
            "sections": [{
                "name": "working-directory:current",
                "text": format!("Current working directory: \"{cwd}\".")
            }]
        }),
    ));
    model.apply(&ev(
        2,
        kind::TOOL_CALL,
        json!({"callId": "r1", "name": "read", "view": {"card": "read", "path": "src/a.ts"}}),
    ));
    model.apply(&ev(
        3,
        kind::TOOL_RESULT,
        json!({"callId": "r1", "name": "read", "isError": false, "view": {"card": "read", "path": "src/a.ts"}}),
    ));
    model.apply(&ev(
        4,
        kind::TOOL_CALL,
        json!({
            "callId": "p_unknown",
            "name": "apply_patch",
            "arguments": patch_args,
            "view": {"card": "generic", "title": "apply_patch"}
        }),
    ));
    // Omit `isError` while `error` is also absent (`failed == false`): must remain unknown (`None`).
    model.apply(&ev(
        5,
        kind::TOOL_RESULT,
        json!({
            "callId": "p_unknown",
            "name": "apply_patch",
            "rawContent": [{
                "type": "text",
                "text": format!("Success. Updated the following files:\nA {cwd}/src/c.ts")
            }],
            "view": {"card": "generic", "title": "apply_patch"}
        }),
    ));

    let node = model
        .nodes()
        .iter()
        .find(|n| n.call_id.as_deref() == Some("p_unknown"))
        .expect("apply_patch node");
    assert_eq!(
        node.result_is_error(),
        None,
        "omitted isError with failed=false must remain None (unknown)"
    );
    assert!(
        crate::render::tool::extract_file_change_facts(
            node.view.as_ref(),
            "apply_patch",
            node.raw_arguments.as_deref(),
            node.result_meta.as_ref(),
            node.raw_result.as_ref(),
            node.settled,
            node.failed,
            node.result_is_error(),
            node.working_dir.as_deref(),
        )
        .is_none(),
        "unknown isError must not count as confirmed file change"
    );
    let out = render_text(&mut model, 100, 20);
    assert!(
        !out.contains("读取 × 2") && !out.contains("1 个文件"),
        "unknown isError must not merge into Default success group: {out}"
    );
}

#[test]
fn single_tool_cwd_does_not_pollute_session_cwd_and_paired_result_keeps_call_snapshot() {
    let patch_input =
        "*** Begin Patch\n*** Add File: src/c.ts\n+export const c = 3;\n*** End Patch";
    let patch_args = serde_json::json!({ "input": patch_input }).to_string();

    let mut model = PresentationModel::new();
    model.set_display_preset(Some("verbose"));
    model.set_display_items(&preset_items("verbose"));

    // 1. Authoritative session cwd = /repo.
    model.apply(&ev(
        1,
        kind::USER_MESSAGE,
        json!({
            "source": { "kind": "runtime-context" },
            "sections": [{
                "name": "working-directory:current",
                "text": "Current working directory: \"/repo\"."
            }]
        }),
    ));
    // 2. Single tool with its own cwd = /other must NOT overwrite session_cwd.
    model.apply(&ev(
        2,
        kind::TOOL_CALL,
        json!({
            "callId": "b1",
            "name": "bash",
            "cwd": "/other",
            "view": {"card": "bash", "cwd": "/other", "command": "ls"}
        }),
    ));
    model.apply(&ev(
        3,
        kind::TOOL_RESULT,
        json!({
            "callId": "b1",
            "name": "bash",
            "isError": false,
            "rawMeta": {"cwd": "/other"},
            "view": {"card": "bash", "cwd": "/other", "command": "ls"}
        }),
    ));
    // 3. apply_patch call without cwd captures session_cwd = /repo.
    model.apply(&ev(
        4,
        kind::TOOL_CALL,
        json!({
            "callId": "p_cwd",
            "name": "apply_patch",
            "arguments": patch_args,
            "view": {"card": "generic", "title": "apply_patch"}
        }),
    ));
    // 4. Authoritative session cwd changes to /later before paired ToolResult arrives.
    model.apply(&ev(
        5,
        kind::USER_MESSAGE,
        json!({
            "source": { "kind": "runtime-context" },
            "sections": [{
                "name": "working-directory:current",
                "text": "Current working directory: \"/later\"."
            }]
        }),
    ));
    // 5. Paired ToolResult has no cwd: must preserve call-time /repo snapshot.
    model.apply(&ev(
        6,
        kind::TOOL_RESULT,
        json!({
            "callId": "p_cwd",
            "name": "apply_patch",
            "isError": false,
            "rawMeta": {"diffs":[{"path":"src/c.ts","newText":"actual"}]},
            "rawContent": [{
                "type": "text",
                "text": "Success. Updated the following files:\nA /repo/src/c.ts"
            }],
            "view": {"card": "generic", "title": "apply_patch"}
        }),
    ));

    let bash_node = model
        .nodes()
        .iter()
        .find(|n| n.call_id.as_deref() == Some("b1"))
        .expect("bash node");
    assert_eq!(bash_node.working_dir.as_deref(), Some("/other"));

    let patch_node = model
        .nodes()
        .iter()
        .find(|n| n.call_id.as_deref() == Some("p_cwd"))
        .expect("apply_patch node");
    assert_eq!(
        patch_node.working_dir.as_deref(),
        Some("/repo"),
        "paired ToolResult without cwd must keep call-time /repo snapshot, not /other or /later"
    );
    let facts = crate::render::tool::extract_file_change_facts(
        patch_node.view.as_ref(),
        "apply_patch",
        patch_node.raw_arguments.as_deref(),
        patch_node.result_meta.as_ref(),
        patch_node.raw_result.as_ref(),
        patch_node.settled,
        patch_node.failed,
        patch_node.result_is_error(),
        patch_node.working_dir.as_deref(),
    )
    .expect("facts with /repo snapshot");
    assert_eq!(facts.entries.len(), 1);
    assert_eq!(facts.entries[0].canonical_path, "/repo/src/c.ts");
    assert_eq!(facts.entries[0].display_path, "src/c.ts");
    assert_eq!(facts.total_counts(), Some((1, 0)));
}

#[test]
fn structured_diff_distinguishes_empty_file_missing_fields_and_merges_confirmed_add() {
    // 1. Empty file with explicit oldText="" and newText="" yields (Some(0), Some(0)).
    let empty_view = json!({
        "card": "diff",
        "diffs": [{ "path": "/repo/src/empty.ts", "oldText": "", "newText": "" }]
    });
    let empty_facts = crate::render::tool::extract_file_change_facts(
        Some(&empty_view),
        "edit",
        None,
        None,
        None,
        true,
        false,
        Some(false),
        Some("/repo"),
    )
    .expect("empty file diff");
    assert_eq!(empty_facts.entries[0].added, Some(0));
    assert_eq!(empty_facts.entries[0].deleted, Some(0));
    assert_eq!(empty_facts.total_counts(), Some((0, 0)));

    // 2. Missing oldText on non-explicit-Add structured diff must NOT infer Add.
    let missing_old_view = json!({
        "card": "diff",
        "diffs": [{ "path": "/repo/src/partial.ts", "newText": "const x = 1;\n" }]
    });
    let missing_old_facts = crate::render::tool::extract_file_change_facts(
        Some(&missing_old_view),
        "edit",
        None,
        None,
        None,
        true,
        false,
        Some(false),
        Some("/repo"),
    )
    .expect("partial diff keeps file entry");
    assert_eq!(
        missing_old_facts.entries[0].kind,
        crate::render::tool::FileChangeKind::Modify
    );
    assert_eq!(missing_old_facts.entries[0].added, None);
    assert_eq!(missing_old_facts.entries[0].deleted, None);
    assert_eq!(missing_old_facts.total_counts(), None);

    // 3. Confirmation supplies the kind. The receipt alone supplies the count.
    let patch_input =
        "*** Begin Patch\n*** Add File: src/c.ts\n+export const c = 3;\n*** End Patch";
    let patch_args = serde_json::json!({ "input": patch_input }).to_string();
    let partial_meta = json!({
        "stopped": false,
        "diffs": [{ "path": "/repo/src/c.ts" }]
    });
    let ok_raw = json!([{
        "type": "text",
        "text": "Success. Updated the following files:\nA /repo/src/c.ts"
    }]);
    let missing = crate::render::tool::extract_file_change_facts(
        None,
        "apply_patch",
        Some(&patch_args),
        Some(&partial_meta),
        Some(&ok_raw),
        true,
        false,
        Some(false),
        Some("/repo"),
    )
    .unwrap();
    assert_eq!(
        missing.entries[0].kind,
        crate::render::tool::FileChangeKind::Add
    );
    assert_eq!(missing.total_counts(), None);
    let measured = json!({"card":"diff","diffs":[{"path":"src/c.ts","newText":"actual"}]});
    let merged = crate::render::tool::extract_file_change_facts(
        Some(&measured),
        "apply_patch",
        Some(&patch_args),
        Some(&partial_meta),
        Some(&ok_raw),
        true,
        false,
        Some(false),
        Some("/repo"),
    )
    .expect("confirmed A should merge over incomplete structured diff");
    assert_eq!(merged.entries.len(), 1);
    assert_eq!(
        merged.entries[0].kind,
        crate::render::tool::FileChangeKind::Add
    );
    assert_eq!(merged.entries[0].added, Some(1));
    assert_eq!(merged.entries[0].deleted, Some(0));
    assert_eq!(merged.total_counts(), Some((1, 0)));
}

#[test]
fn stopped_and_unknown_is_error_surface_warning_and_never_merge() {
    for preset in ["default", "verbose", "debug"] {
        let mut model = PresentationModel::new();
        model.set_display_preset(Some(preset));
        model.set_display_items(&preset_items(preset));

        // 1. Stopped tool result (even with isError: false) must surface ⚠ 已停止 and not merge.
        model.apply(&ev(
            1,
            kind::TOOL_CALL,
            json!({"callId": "s1", "name": "read", "view": {"card": "read", "path": "a.rs"}}),
        ));
        model.apply(&ev(
            2,
            kind::TOOL_RESULT,
            json!({"callId": "s1", "name": "read", "isError": false, "rawMeta": {"stopped": true}, "view": {"card": "read", "path": "a.rs"}}),
        ));
        // 2. Settled tool result with omitted isError must surface ⚠ 状态未知 and not merge.
        model.apply(&ev(
            3,
            kind::TOOL_CALL,
            json!({"callId": "u1", "name": "read", "view": {"card": "read", "path": "b.rs"}}),
        ));
        model.apply(&ev(
            4,
            kind::TOOL_RESULT,
            json!({"callId": "u1", "name": "read", "view": {"card": "read", "path": "b.rs", "lines": [{"number": 1, "text": "fn b() {}"}]}}),
        ));
        // 3. Explicit success read after unknown must stay ungrouped (only 1 mergeable tool).
        model.apply(&ev(
            5,
            kind::TOOL_CALL,
            json!({"callId": "ok1", "name": "read", "view": {"card": "read", "path": "c.rs"}}),
        ));
        model.apply(&ev(
            6,
            kind::TOOL_RESULT,
            json!({"callId": "ok1", "name": "read", "isError": false, "view": {"card": "read", "path": "c.rs", "lines": [{"number": 1, "text": "fn c() {}"}]}}),
        ));

        assert!(
            model
                .entries
                .iter()
                .all(|e| !e.group_header || (preset == "default" && e.group_count == 1)),
            "{preset}: stopped or unknown-isError tools must never merge into a group"
        );
        let out = render_text(&mut model, 110, 20);
        let warn_glyph = crate::status_symbols::glyph(crate::status_symbols::WARNING);
        let expected_stopped = "■ 已停止";
        let expected_unknown = format!("{warn_glyph} 状态未知");
        assert!(
            out.contains(expected_stopped),
            "{preset}: stopped tool must show {expected_stopped}: {out}"
        );
        assert!(
            out.contains(&expected_unknown),
            "{preset}: omitted isError tool must show {expected_unknown}: {out}"
        );
    }
}

#[test]
fn visible_fallback_and_unknown_task_status_never_merge_without_breaking_approval_plan() {
    // 1. unknownFallback info event must break tool grouping.
    let mut fallback_model = PresentationModel::new();
    fallback_model.set_display_preset(Some("default"));
    let mut items = preset_items("default");
    items.insert("unknownFallback".into(), true);
    fallback_model.set_display_items(&items);
    fallback_model.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "r1", "name": "read", "view": {"card": "read", "path": "a.rs"}}),
    ));
    fallback_model.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({"callId": "r1", "name": "read", "isError": false, "view": {"card": "read", "path": "a.rs"}}),
    ));
    let mut unknown_ev = ev(
        3,
        "plugin:other/event",
        json!({"text": "unrecognized host event"}),
    );
    unknown_ev.display = Some(crate::dto::DisplayHint {
        item: Some("unknownFallback".into()),
        label: Some("Unknown event · plugin:other/event".into()),
        body: Some("unrecognized host event".into()),
        raw: None,
        node: None,
        title: None,
    });
    fallback_model.apply(&unknown_ev);
    fallback_model.apply(&ev(
        4,
        kind::TOOL_CALL,
        json!({"callId": "r2", "name": "read", "view": {"card": "read", "path": "b.rs"}}),
    ));
    fallback_model.apply(&ev(
        5,
        kind::TOOL_RESULT,
        json!({"callId": "r2", "name": "read", "isError": false, "view": {"card": "read", "path": "b.rs"}}),
    ));
    assert!(
        fallback_model
            .entries
            .iter()
            .all(|e| !e.group_header || e.group_count <= 1),
        "unknownFallback must break tool grouping"
    );

    // 2. timeline_tasks with unknown progress.status ("mystery") or task missing status must not merge.
    let mut unknown_task = PresentationModel::new();
    unknown_task.set_display_preset(Some("default"));
    unknown_task.set_display_items(&preset_items("default"));
    unknown_task.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "t1", "name": "timeline_tasks", "view": {"card": "generic", "title": "timeline_tasks"}}),
    ));
    unknown_task.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({
            "callId": "t1",
            "name": "timeline_tasks",
            "isError": false,
            "view": {"card": "generic", "title": "timeline_tasks"},
            "rawContent": "{\"progress\":{\"status\":\"mystery\",\"progress\":0.5}}"
        }),
    ));
    unknown_task.apply(&ev(
        3,
        kind::TOOL_CALL,
        json!({"callId": "t2", "name": "timeline_tasks", "view": {"card": "generic", "title": "timeline_tasks"}}),
    ));
    unknown_task.apply(&ev(
        4,
        kind::TOOL_RESULT,
        json!({
            "callId": "t2",
            "name": "timeline_tasks",
            "isError": false,
            "view": {"card": "generic", "title": "timeline_tasks"},
            "rawContent": "{\"tasks\":[{\"id\":\"q\"}]}"
        }),
    ));
    assert!(
        unknown_task
            .entries
            .iter()
            .all(|e| !e.group_header || e.group_count <= 1),
        "unknown progress.status and task missing status must stay unmerged"
    );

    // 3. Control: real 6-op approval plan on one tree with 4 paired
    //    plugin:timeline/tree companion events (tool_call -> companion -> tool_result)
    //    merges identically in live and batch/full rebuild across Default & Verbose,
    //    while Debug preserves all 4 companion records.
    let mut plan_events: Vec<PresentationEvent> = Vec::new();
    let mut seq: u32 = 1;
    plan_events.push(ev(seq, kind::TURN, json!({"turn": 1, "boundary": "start"})));
    seq += 1;
    let ops = [
        (
            "p1",
            "timeline_tree",
            true,
            json!({"activeTree": "tree-1", "trees": [{"id": "tree-1", "title": "Release review"}]}),
            None,
        ),
        (
            "p2",
            "timeline_tasks",
            true,
            json!({
                "tree": "tree-1",
                "title": "Release review",
                "progress": {"status": "active", "progress": 0.0},
                "tasks": [
                    {"id": "verify-examples", "status": "active"},
                    {"id": "confirm-approval", "status": "pending"}
                ]
            }),
            Some(json!({"timeline": {"tree": "tree-1", "after": 0.0}})),
        ),
        (
            "p3",
            "timeline_tasks",
            true,
            json!({
                "tree": "tree-1",
                "title": "Release review",
                "progress": {"status": "active", "progress": 0.5},
                "tasks": [{"id": "verify-examples", "status": "done"}]
            }),
            Some(json!({"timeline": {"tree": "tree-1", "after": 0.5}})),
        ),
        (
            "p4",
            "timeline_tasks",
            true,
            json!({
                "tree": "tree-1",
                "title": "Release review",
                "progress": {"status": "blocked", "progress": 0.5},
                "tasks": [{"id": "confirm-approval", "status": "blocked"}]
            }),
            Some(json!({"timeline": {"tree": "tree-1", "after": 0.5}})),
        ),
        (
            "p5",
            "timeline_read",
            false,
            json!({
                "tree": {
                    "id": "tree-1",
                    "title": "Release review",
                    "progress": 0.5,
                    "tasks": [
                        {"id": "verify-examples", "status": "done"},
                        {"id": "confirm-approval", "status": "blocked"}
                    ]
                }
            }),
            None,
        ),
        (
            "p6",
            "timeline_pull",
            false,
            json!({
                "tree": {"id": "tree-1", "title": "Release review", "progress": 0.5},
                "next": {"id": "confirm-approval", "status": "blocked"}
            }),
            None,
        ),
    ];
    for (idx, (cid, name, has_companion, body, raw_meta)) in ops.into_iter().enumerate() {
        let step_num = (idx + 1) as u32;
        plan_events.push(ev(
            seq,
            kind::STEP,
            json!({"turn": 1, "step": step_num, "boundary": "start"}),
        ));
        seq += 1;
        if idx > 0 {
            plan_events.push(runtime_context_event(seq, "cwd=/repo"));
            seq += 1;
        }
        if idx == 2 {
            plan_events.push(ev(
                seq,
                kind::ASSISTANT_CHUNK,
                json!({"thinking": "check approval"}),
            ));
            seq += 1;
            plan_events.push(ev(
                seq,
                kind::ASSISTANT_MESSAGE,
                json!({"thinking": "check approval"}),
            ));
            seq += 1;
        }
        plan_events.push(ev(
            seq,
            kind::TOOL_CALL,
            json!({
                "callId": cid,
                "name": name,
                "turn": 1,
                "step": step_num,
                "view": {"card": "generic", "title": name}
            }),
        ));
        seq += 1;
        if has_companion {
            plan_events.push(plugin_timeline_tree_event(seq, cid));
            seq += 1;
        }
        let mut res_payload = json!({
            "callId": cid,
            "name": name,
            "turn": 1,
            "step": step_num,
            "isError": false,
            "view": {"card": "generic", "title": name},
            "rawContent": [{"type": "text", "text": body.to_string()}]
        });
        if let Some(meta) = raw_meta {
            res_payload["rawMeta"] = meta;
        }
        plan_events.push(ev(seq, kind::TOOL_RESULT, res_payload));
        seq += 1;
        plan_events.push(ev(
            seq,
            kind::STEP,
            json!({"turn": 1, "step": step_num, "boundary": "end"}),
        ));
        seq += 1;
    }

    // Default: 6 次计划操作 · 1 项受阻, live == batch replay == full rebuild.
    let mut def_items = preset_items("default");
    def_items.insert("contextInjection".into(), false);
    def_items.insert("unknownFallback".into(), false);
    let mut plan_default = PresentationModel::new();
    plan_default.set_display_preset(Some("default"));
    plan_default.set_display_items(&def_items);
    let mut plan_default_batch = PresentationModel::new();
    plan_default_batch.set_display_preset(Some("default"));
    plan_default_batch.set_display_items(&def_items);
    plan_default_batch.begin_history_fold();
    for e in &plan_events {
        plan_default.apply(e);
        plan_default_batch.apply(e);
    }
    plan_default_batch.end_history_fold();
    let def_live = render_text(&mut plan_default, 110, 20);
    let def_batch = render_text(&mut plan_default_batch, 110, 20);
    assert!(
        def_live.contains("创建计划 × 1")
            && def_live.contains("更新任务 × 3")
            && def_live.contains("读取计划 × 1")
            && def_live.contains("拉取任务 × 1"),
        "Default 6-op plan with 4 paired companions must merge: {def_live}"
    );
    assert_eq!(def_live, def_batch);
    plan_default.rebuild_projection();
    assert_eq!(def_live, render_text(&mut plan_default, 110, 20));

    // Verbose: 创建计划 已创建 + 更新任务 × 3 with 0% → 50% → 50% · 1 项受阻, live == batch == rebuild.
    let mut verb_items = preset_items("verbose");
    verb_items.insert("contextInjection".into(), true);
    verb_items.insert("unknownFallback".into(), false);
    let mut plan_verbose = PresentationModel::new();
    plan_verbose.set_display_preset(Some("verbose"));
    plan_verbose.set_display_items(&verb_items);
    let mut plan_verbose_batch = PresentationModel::new();
    plan_verbose_batch.set_display_preset(Some("verbose"));
    plan_verbose_batch.set_display_items(&verb_items);
    plan_verbose_batch.begin_history_fold();
    for e in &plan_events {
        plan_verbose.apply(e);
        plan_verbose_batch.apply(e);
    }
    plan_verbose_batch.end_history_fold();
    let verb_live = render_text(&mut plan_verbose, 120, 30);
    let verb_batch = render_text(&mut plan_verbose_batch, 120, 30);
    assert!(
        verb_live.contains("创建计划")
            && verb_live.contains("已创建")
            && verb_live.contains("更新任务 × 3")
            && verb_live.contains("0% → 50% → 50%")
            && verb_live.contains("1 项受阻"),
        "Verbose 6-op plan with 4 paired companions must group 更新任务 × 3: {verb_live}"
    );
    assert_eq!(verb_live, verb_batch);
    plan_verbose.rebuild_projection();
    assert_eq!(verb_live, render_text(&mut plan_verbose, 120, 30));

    // Debug: all 4 original plugin:timeline/tree companion records are preserved and visible.
    let mut dbg_items = preset_items("debug");
    dbg_items.insert("unknownFallback".into(), true);
    let mut plan_debug = PresentationModel::new();
    plan_debug.set_display_preset(Some("debug"));
    plan_debug.set_display_items(&dbg_items);
    for e in &plan_events {
        plan_debug.apply(e);
    }
    assert_eq!(
        plan_debug
            .nodes()
            .iter()
            .filter(|n| n.display_item.as_deref() == Some("unknownFallback"))
            .count(),
        4
    );
    let dbg_out = render_text(&mut plan_debug, 120, 60);
    assert!(
        dbg_out.contains("Unknown event · plugin:timeline/tree"),
        "Debug mode must preserve plugin:timeline/tree companion records: {dbg_out}"
    );

    // 4. Negative counterexamples for plugin:timeline/tree companion matching:
    //    mismatched callId, missing callId, post-settle companion, or non-timeline tool must break grouping.
    for case in ["mismatch", "missing_call_id", "post_settle", "non_timeline"] {
        let mut neg = PresentationModel::new();
        neg.set_display_preset(Some("default"));
        neg.set_display_items(&def_items);
        neg.apply(&ev(1, kind::TURN, json!({"turn": 1, "boundary": "start"})));
        let (first_name, first_cid) = if case == "non_timeline" {
            ("read", "r1")
        } else {
            ("timeline_tasks", "t1")
        };
        neg.apply(&ev(
            2,
            kind::TOOL_CALL,
            json!({"callId": first_cid, "name": first_name, "view": {"card": "generic", "title": first_name}}),
        ));
        if case == "mismatch" {
            neg.apply(&plugin_timeline_tree_event(3, "wrong-call-id"));
        } else if case == "missing_call_id" {
            let mut missing = ev(
                3,
                "plugin:timeline/tree",
                json!({"version": 1, "tree": {"id": "tree-1", "title": "Release review"}}),
            );
            missing.display = Some(crate::dto::DisplayHint {
                item: Some("unknownFallback".into()),
                label: Some("Unknown event · plugin:timeline/tree".into()),
                body: Some("{}".into()),
                raw: None,
                node: None,
                title: None,
            });
            neg.apply(&missing);
        } else if case == "non_timeline" {
            neg.apply(&plugin_timeline_tree_event(3, "r1"));
        }
        neg.apply(&ev(
            4,
            kind::TOOL_RESULT,
            json!({
                "callId": first_cid,
                "name": first_name,
                "isError": false,
                "view": {"card": "generic", "title": first_name},
                "rawContent": [{"type": "text", "text": "{\"progress\":{\"status\":\"active\",\"progress\":0.5}}"}]
            }),
        ));
        if case == "post_settle" {
            neg.apply(&plugin_timeline_tree_event(5, "t1"));
        }
        let second_name = if case == "non_timeline" {
            "read"
        } else {
            "timeline_tasks"
        };
        neg.apply(&ev(
            6,
            kind::TOOL_CALL,
            json!({"callId": "t2", "name": second_name, "view": {"card": "generic", "title": second_name}}),
        ));
        neg.apply(&ev(
            7,
            kind::TOOL_RESULT,
            json!({
                "callId": "t2",
                "name": second_name,
                "isError": false,
                "view": {"card": "generic", "title": second_name},
                "rawContent": [{"type": "text", "text": "{\"progress\":{\"status\":\"active\",\"progress\":0.5}}"}]
            }),
        ));
        assert!(
            neg.entries
                .iter()
                .all(|e| !e.group_header || e.group_count <= 1),
            "plugin:timeline/tree counterexample `{case}` must break tool grouping"
        );
    }
}

#[test]
fn manual_expand_bridged_nodes_and_tail_append_never_overlap_group_headers() {
    for use_thinking in [false, true] {
        let mut model = PresentationModel::new();
        model.set_display_preset(Some("verbose"));
        model.set_display_items(&preset_items("verbose"));

        model.apply(&ev(
            1,
            kind::TOOL_CALL,
            json!({"callId": "r1", "name": "read", "view": {"card": "read", "path": "a.rs"}}),
        ));
        model.apply(&ev(
            2,
            kind::TOOL_RESULT,
            json!({"callId": "r1", "name": "read", "isError": false, "view": {"card": "read", "path": "a.rs", "lines": [{"number": 1, "text": "a"}]}}),
        ));
        if use_thinking {
            model.apply(&ev(
                3,
                kind::ASSISTANT_CHUNK,
                json!({"thinking": "plan step"}),
            ));
            model.apply(&ev(
                4,
                kind::ASSISTANT_MESSAGE,
                json!({"thinking": "plan step"}),
            ));
        } else {
            model.apply(&runtime_context_event(3, "cwd=/repo"));
        }
        model.apply(&ev(
            5,
            kind::TOOL_CALL,
            json!({"callId": "r2", "name": "read", "view": {"card": "read", "path": "b.rs"}}),
        ));
        model.apply(&ev(
            6,
            kind::TOOL_RESULT,
            json!({"callId": "r2", "name": "read", "isError": false, "view": {"card": "read", "path": "b.rs", "lines": [{"number": 1, "text": "b"}]}}),
        ));

        // Expand the group header so the bridged node is visible as a branch row.
        let header_sel = model
            .entries
            .iter()
            .find(|e| e.group_header)
            .expect("initial group header")
            .primary_id();
        model.selected_id = Some(header_sel);
        model.set_selected_fold(false);

        // Select and manually expand the bridged Thinking / runtime-context node.
        let bridged_id = model
            .nodes()
            .iter()
            .find(|n| {
                if use_thinking {
                    n.kind == FullscreenNodeKind::Thinking
                } else {
                    n.kind == FullscreenNodeKind::Generic && n.routine_context
                }
            })
            .expect("bridged node")
            .id;
        model.selected_id = Some(bridged_id);
        model.set_selected_fold(false);

        // Append a third read (call + result): must never produce overlapping group headers.
        model.apply(&ev(
            7,
            kind::TOOL_CALL,
            json!({"callId": "r3", "name": "read", "view": {"card": "read", "path": "c.rs"}}),
        ));
        model.apply(&ev(
            8,
            kind::TOOL_RESULT,
            json!({"callId": "r3", "name": "read", "isError": false, "view": {"card": "read", "path": "c.rs", "lines": [{"number": 1, "text": "c"}]}}),
        ));

        let live_headers: Vec<Vec<u64>> = model
            .entries
            .iter()
            .filter(|e| e.group_header)
            .map(|e| e.member_ids.clone().unwrap_or_default())
            .collect();
        let mut seen_members = std::collections::HashSet::new();
        for members in &live_headers {
            for &m in members {
                assert!(
                    seen_members.insert(m),
                    "overlapping group headers detected (use_thinking={use_thinking}): {live_headers:?}"
                );
            }
        }
        let live_out = render_text(&mut model, 100, 30);
        model.rebuild_projection();
        let rebuilt_out = render_text(&mut model, 100, 30);
        assert_eq!(
            live_out, rebuilt_out,
            "incremental projection must match full rebuild (use_thinking={use_thinking})"
        );
    }
}

#[test]
fn arrows_leave_a_collapsed_thinking_group_from_its_highlighted_header() {
    fn selected_body(model: &PresentationModel) -> &str {
        &model
            .nodes()
            .iter()
            .find(|node| Some(node.id) == model.selected_id())
            .unwrap()
            .body
    }

    for (steps, thought, reapply) in [(1, "alpha", false), (3, "beta", false), (3, "beta", true)] {
        for (direction, neighbor) in [(-1, "before"), (1, "after")] {
            let mut model = PresentationModel::new();
            model.set_display_preset(Some("default"));
            model.set_display_items(&preset_items("default"));
            for (seq, content) in [(1, "first"), (2, "before")] {
                model.apply(&ev(seq, kind::USER_MESSAGE, json!({ "content": content })));
            }
            model.apply(&ev(
                3,
                kind::ASSISTANT_MESSAGE,
                json!({"thinking": "alpha"}),
            ));
            add_read_pair(&mut model, 4, "read", "one.rs");
            model.apply(&ev(6, kind::STEP, json!({"step": 2, "boundary": "start"})));
            model.apply(&ev(7, kind::ASSISTANT_MESSAGE, json!({"thinking": "beta"})));
            for (seq, content) in [(8, "after"), (9, "last")] {
                model.apply(&ev(seq, kind::USER_MESSAGE, json!({ "content": content })));
            }

            model.toggle_focus();
            model.move_selection(-2);
            model.toggle_selected_fold();
            model.move_selection(steps);
            assert_eq!(selected_body(&model), thought);
            if reapply {
                model.set_thinking_default(ThinkingDefault::Collapsed, true);
            } else {
                model.toggle_all_thinking();
            }
            assert!(model.selected_is_group());
            model.move_selection(direction);
            assert_eq!(selected_body(&model), neighbor);
            assert!(!model.follow());
        }
    }
}

#[test]
fn ctrl_e_immediately_expands_thinking_inside_collapsed_group() {
    let mut model = PresentationModel::new();
    model.set_display_preset(Some("default"));
    model.set_display_items(&preset_items("default"));

    model.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "r1", "name": "read", "view": {"card": "read", "path": "a.rs"}}),
    ));
    model.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({"callId": "r1", "name": "read", "isError": false, "view": {"card": "read", "path": "a.rs"}}),
    ));
    model.apply(&ev(
        3,
        kind::ASSISTANT_CHUNK,
        json!({"thinking": "deep thought"}),
    ));
    model.apply(&ev(
        4,
        kind::ASSISTANT_MESSAGE,
        json!({"thinking": "deep thought"}),
    ));
    model.apply(&ev(
        5,
        kind::TOOL_CALL,
        json!({"callId": "r2", "name": "read", "view": {"card": "read", "path": "b.rs"}}),
    ));
    model.apply(&ev(
        6,
        kind::TOOL_RESULT,
        json!({"callId": "r2", "name": "read", "isError": false, "view": {"card": "read", "path": "b.rs"}}),
    ));

    let before = render_text(&mut model, 100, 20);
    assert!(before.contains("读取 × 2"), "{before}");
    assert!(!before.contains("deep thought"), "{before}");

    model.toggle_all_thinking();
    let after_ctrl_e = render_text(&mut model, 100, 20);
    assert!(
        after_ctrl_e.contains("deep thought"),
        "Ctrl+E must immediately reveal Thinking: {after_ctrl_e}"
    );
    model.rebuild_projection();
    let rebuilt = render_text(&mut model, 100, 20);
    assert_eq!(after_ctrl_e, rebuilt);
}

#[test]
fn ordered_diff_preserves_keep_handles_duplicates_empty_and_over_budget_450_500() {
    use crate::render::tool::{
        FileDiffLine, ToolFacts, expanded_logical_rows, extract_file_change_facts,
    };

    // 1. Two-hunk change with unchanged KEEP line in between: counts and body share one ordered sequence.
    let two_hunk_view = json!({
        "card": "diff",
        "diffs": [{"path": "/repo/src/a.rs", "oldText": "a\nKEEP\nb\n", "newText": "A\nKEEP\nB\n"}]
    });
    let facts = extract_file_change_facts(
        Some(&two_hunk_view),
        "edit",
        None,
        None,
        None,
        true,
        false,
        Some(false),
        Some("/repo"),
    )
    .expect("two-hunk facts");
    assert_eq!(facts.entries.len(), 1);
    assert_eq!(facts.entries[0].added, Some(2));
    assert_eq!(facts.entries[0].deleted, Some(2));
    assert_eq!(facts.total_counts(), Some((2, 2)));
    assert!(
        facts.entries[0]
            .diff_lines
            .contains(&FileDiffLine::Removed("a".into()))
    );
    assert!(
        facts.entries[0]
            .diff_lines
            .contains(&FileDiffLine::Added("A".into()))
    );
    assert!(
        facts.entries[0]
            .diff_lines
            .contains(&FileDiffLine::Removed("b".into()))
    );
    assert!(
        facts.entries[0]
            .diff_lines
            .contains(&FileDiffLine::Added("B".into()))
    );
    assert!(
        !facts.entries[0]
            .diff_lines
            .iter()
            .any(|l| matches!(l, FileDiffLine::Removed(s) | FileDiffLine::Added(s) if s == "KEEP")),
        "unchanged KEEP line between two hunks must never be marked removed/added: {:?}",
        facts.entries[0].diff_lines
    );

    // Reader logical rows consume the exact same ordered diff facts.
    let reader_facts = ToolFacts {
        view: Some(&two_hunk_view),
        fallback_name: "edit",
        presenter_title: "edit",
        body: "",
        settled: true,
        failed: false,
        unfinished: false,
        reason: None,
        promoted_job: None,
        execution_rows: &[],
        raw_arguments: None,
        result_meta: None,
        raw_result: None,
        result_is_error: Some(false),
        working_dir: Some("/repo"),
        error_name: None,
        error_code: None,
        started_at: None,
        finished_at: None,
        show_timing: false,
    };
    let reader_text: String = expanded_logical_rows(&reader_facts, 80)
        .into_iter()
        .map(|row| row.line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        reader_text.contains("- a") && reader_text.contains("+ A"),
        "{reader_text}"
    );
    assert!(
        reader_text.contains("- b") && reader_text.contains("+ B"),
        "{reader_text}"
    );
    assert!(
        !reader_text.contains("- KEEP") && !reader_text.contains("+ KEEP"),
        "{reader_text}"
    );

    // 2. Duplicate lines: x\nx\ny -> x\ny\nx is 1 deletion + 1 insertion.
    let dup_view = json!({
        "card": "diff",
        "diffs": [{"path": "/repo/src/dup.rs", "oldText": "x\nx\ny\n", "newText": "x\ny\nx\n"}]
    });
    let dup_facts = extract_file_change_facts(
        Some(&dup_view),
        "edit",
        None,
        None,
        None,
        true,
        false,
        Some(false),
        Some("/repo"),
    )
    .expect("dup facts");
    assert_eq!(dup_facts.total_counts(), Some((1, 1)));

    // 3. Empty file: "" -> "" yields +0 -0 and empty diff body.
    let empty_view = json!({
        "card": "diff",
        "diffs": [{"path": "/repo/src/empty.rs", "oldText": "", "newText": ""}]
    });
    let empty_facts = extract_file_change_facts(
        Some(&empty_view),
        "edit",
        None,
        None,
        None,
        true,
        false,
        Some(false),
        Some("/repo"),
    )
    .expect("empty facts");
    assert_eq!(empty_facts.total_counts(), Some((0, 0)));
    assert!(empty_facts.entries[0].diff_lines.is_empty());

    // 4. 450-line reversed (202,500 > 200,000) and 500-line replacement (250,000 > 200,000):
    //    both exceed budget, omit line counts and diff body, and keep file count.
    let lines_450: Vec<String> = (0..450).map(|i| format!("line-{i}")).collect();
    let rev_450: Vec<String> = lines_450.iter().rev().cloned().collect();
    let rev_view = json!({
        "card": "diff",
        "diffs": [{"path": "/repo/src/rev450.rs", "oldText": lines_450.join("\n"), "newText": rev_450.join("\n")}]
    });
    let rev_facts = extract_file_change_facts(
        Some(&rev_view),
        "edit",
        None,
        None,
        None,
        true,
        false,
        Some(false),
        Some("/repo"),
    )
    .expect("450-line reversed keeps file entry");
    assert_eq!(rev_facts.entries.len(), 1);
    assert_eq!(rev_facts.entries[0].added, None);
    assert_eq!(rev_facts.entries[0].deleted, None);
    assert!(rev_facts.entries[0].diff_lines.is_empty());
    assert_eq!(rev_facts.total_counts(), None);

    // 5. Mixed group: 1 known small diff + 1 over-budget diff must NOT treat unknown as 0.
    let old_500: Vec<String> = (0..500).map(|i| format!("o-{i}")).collect();
    let new_500: Vec<String> = (0..500).map(|i| format!("n-{i}")).collect();
    let mixed_view = json!({
        "card": "diff",
        "diffs": [
            {"path": "/repo/src/small.rs", "oldText": "old", "newText": "new"},
            {"path": "/repo/src/big500.rs", "oldText": old_500.join("\n"), "newText": new_500.join("\n")}
        ]
    });
    let mixed_facts = extract_file_change_facts(
        Some(&mixed_view),
        "edit",
        None,
        None,
        None,
        true,
        false,
        Some(false),
        Some("/repo"),
    )
    .expect("mixed facts keeps both files");
    assert_eq!(mixed_facts.entries.len(), 2);
    assert_eq!(mixed_facts.entries[0].added, Some(1));
    assert_eq!(mixed_facts.entries[0].deleted, Some(1));
    assert_eq!(mixed_facts.entries[1].added, None);
    assert_eq!(mixed_facts.entries[1].deleted, None);
    assert_eq!(
        mixed_facts.total_counts(),
        None,
        "group totals must omit counts when any member is over-budget/unknown"
    );
}

#[test]
fn authoritative_empty_diff_blocks_conflicting_args_and_merges_view_and_meta_diffs() {
    use crate::render::tool::extract_file_change_facts;

    // 1. Authoritative double-empty result must NOT fall back to conflicting apply_patch input (+alpha).
    let conflicting_patch = "*** Begin Patch\n*** Add File: src/a.ts\n+alpha\n*** End Patch";
    let conflicting_args = serde_json::json!({ "input": conflicting_patch }).to_string();
    let empty_meta = json!({
        "stopped": false,
        "diffs": [{"path": "/repo/src/a.ts", "oldText": "", "newText": ""}]
    });
    let confirmed_raw = json!([{
        "type": "text",
        "text": "Success. Updated the following files:\nA /repo/src/a.ts"
    }]);
    let empty_facts = extract_file_change_facts(
        None,
        "apply_patch",
        Some(&conflicting_args),
        Some(&empty_meta),
        Some(&confirmed_raw),
        true,
        false,
        Some(false),
        Some("/repo"),
    )
    .expect("authoritative empty diff");
    assert_eq!(empty_facts.entries.len(), 1);
    assert_eq!(empty_facts.entries[0].added, Some(0));
    assert_eq!(empty_facts.entries[0].deleted, Some(0));
    assert!(
        empty_facts.entries[0].diff_lines.is_empty(),
        "authoritative double-empty diff must not fabricate +alpha from conflicting args"
    );

    // 2. Non-empty view.diffs + rawMeta.diffs + confirmed A merge by canonical path without shadowing.
    let merge_patch = "*** Begin Patch\n*** Add File: src/c.ts\n+const c = 3;\n*** End Patch";
    let merge_args = serde_json::json!({ "input": merge_patch }).to_string();
    let view = json!({
        "card": "generic",
        "diffs": [{"path": "src/a.ts", "oldText": "a1", "newText": "a2"}]
    });
    let meta = json!({
        "stopped": false,
        "diffs": [{"path": "/repo/src/b.ts", "oldText": "b1", "newText": "b2"}, {"path": "src/c.ts", "newText":"actual"}]
    });
    let raw = json!([{
        "type": "text",
        "text": "Success. Updated the following files:\nM /repo/src/a.ts\nM /repo/src/b.ts\nA /repo/src/c.ts"
    }]);
    let merged = extract_file_change_facts(
        Some(&view),
        "apply_patch",
        Some(&merge_args),
        Some(&meta),
        Some(&raw),
        true,
        false,
        Some(false),
        Some("/repo"),
    )
    .expect("merged view + meta + confirmed A");
    assert_eq!(merged.entries.len(), 3);
    assert_eq!(
        merged.display_paths(),
        vec!["src/a.ts", "src/b.ts", "src/c.ts"]
    );
    assert_eq!(merged.total_counts(), Some((3, 2)));
}

#[test]
fn history_restore_preserves_current_session_cwd_without_rewriting_history() {
    // 1. Build history under /repo.
    let mut old_model = PresentationModel::new();
    old_model.set_display_preset(Some("verbose"));
    old_model.set_display_items(&preset_items("verbose"));
    old_model.apply(&ev(
        1,
        kind::USER_MESSAGE,
        json!({
            "source": {"kind": "runtime-context"},
            "sections": [{
                "name": "working-directory:current",
                "text": "Current working directory: \"/repo\"."
            }]
        }),
    ));
    old_model.apply(&ev(
        2,
        kind::TOOL_CALL,
        json!({"callId": "old1", "name": "read", "view": {"card": "read", "path": "/repo/src/old.rs"}}),
    ));
    old_model.apply(&ev(
        3,
        kind::TOOL_RESULT,
        json!({"callId": "old1", "name": "read", "isError": false, "view": {"card": "read", "path": "/repo/src/old.rs", "lines": [{"number": 1, "text": "fn old() {}"}]}}),
    ));
    let history = old_model.take_pure_history();

    // 2. Restore /repo history into a new session whose authoritative default cwd is /new.
    let mut new_model = PresentationModel::new();
    new_model.set_display_preset(Some("verbose"));
    new_model.set_display_items(&preset_items("verbose"));
    new_model.set_session_cwd(Some("/new".to_string()));
    new_model.restore_pure_history(history);

    // Tool with local cwd must not leak into session_cwd.
    new_model.apply(&ev(
        4,
        kind::TOOL_CALL,
        json!({"callId": "loc1", "name": "bash", "cwd": "/tmp/sub", "view": {"card": "terminal", "cwd": "/tmp/sub", "title": "ls"}}),
    ));
    new_model.apply(&ev(
        5,
        kind::TOOL_RESULT,
        json!({"callId": "loc1", "name": "bash", "isError": false, "rawMeta": {"cwd": "/tmp/sub"}, "view": {"card": "terminal", "cwd": "/tmp/sub", "title": "ls", "exitCode": 0}}),
    ));
    // Subsequent call without local cwd must use /new, never /repo or /tmp/sub.
    new_model.apply(&ev(
        6,
        kind::TOOL_CALL,
        json!({"callId": "new1", "name": "read", "view": {"card": "read", "path": "/new/src/next.rs"}}),
    ));
    new_model.apply(&ev(
        7,
        kind::TOOL_RESULT,
        json!({"callId": "new1", "name": "read", "isError": false, "view": {"card": "read", "path": "/new/src/next.rs", "lines": [{"number": 1, "text": "fn next() {}"}]}}),
    ));

    let old_node = new_model
        .nodes()
        .iter()
        .find(|n| n.call_id.as_deref() == Some("old1"))
        .expect("restored historical node");
    assert_eq!(
        old_node.working_dir.as_deref(),
        Some("/repo"),
        "historical node must retain call-time /repo directory"
    );
    let new_node = new_model
        .nodes()
        .iter()
        .find(|n| n.call_id.as_deref() == Some("new1"))
        .expect("new call node");
    assert_eq!(
        new_node.working_dir.as_deref(),
        Some("/new"),
        "new call after history restore must use authoritative /new, not restored /repo"
    );
    let out = render_text(&mut new_model, 110, 24);
    assert!(
        out.contains("src/old.rs"),
        "restored node should shorten against /repo: {out}"
    );
    assert!(
        out.contains("src/next.rs"),
        "new node should shorten against /new: {out}"
    );
    assert!(
        !out.contains("/new/src/next.rs"),
        "new node must not stay unshortened: {out}"
    );
}

#[test]
fn detailed_read_shortens_against_working_dir_and_narrow_cjk_drops_timing_first() {
    use unicode_width::UnicodeWidthStr;

    // 1. Detailed read shortens absolute path against working_dir while preserving full path on node.
    let mut model = PresentationModel::new();
    model.set_display_preset(Some("verbose"));
    model.set_display_items(&preset_items("verbose"));
    model.set_session_cwd(Some("/repo".to_string()));
    model.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "r1", "name": "read", "view": {"card": "read", "path": "/repo/src/nested/file.rs"}}),
    ));
    model.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({"callId": "r1", "name": "read", "isError": false, "view": {"card": "read", "path": "/repo/src/nested/file.rs", "lines": [{"number": 1, "text": "pub fn f() {}"}]}}),
    ));
    let out = render_text(&mut model, 100, 12);
    assert!(
        out.contains("src/nested/file.rs"),
        "expected cwd-shortened path: {out}"
    );
    assert!(
        !out.contains("/repo/src/nested/file.rs"),
        "should not show redundant cwd prefix: {out}"
    );
    let node = model
        .nodes()
        .iter()
        .find(|n| n.call_id.as_deref() == Some("r1"))
        .expect("read node");
    assert_eq!(
        node.view
            .as_ref()
            .and_then(|v| v.get("path"))
            .and_then(|v| v.as_str()),
        Some("/repo/src/nested/file.rs"),
        "full path must remain traceable on node.view"
    );

    // 2. 36/44-col CJK multi-path row drops timing first, preserves tail + extra count + result.
    let style = crate::theme::tool_result_style();
    let prefix = Some(ratatui::text::Span::raw("▸ "));
    for width in [36usize, 44usize] {
        let line = crate::render::tool::aligned_tool_row(
            prefix.clone(),
            "修改",
            "模块目录/子模块/甲文件.rs · 模块目录/子模块/乙文件.rs · 模块目录/子模块/丙文件.rs",
            Some("+3 −2"),
            Some("420ms"),
            style,
            false,
            width,
        );
        let plain: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(
            UnicodeWidthStr::width(plain.as_str()) <= width,
            "CJK narrow row overflowed {width} cols: {plain}"
        );
        assert!(
            !plain.contains("420ms"),
            "narrow {width}-col CJK row must drop timing first: {plain}"
        );
        assert!(
            plain.contains("甲文件.rs"),
            "narrow {width}-col CJK row must preserve filename tail: {plain}"
        );
        assert!(
            plain.contains("+2"),
            "narrow {width}-col CJK row must keep extra file count: {plain}"
        );
        assert!(
            plain.contains("+3 −2"),
            "narrow {width}-col CJK row must keep result: {plain}"
        );
    }
}

#[test]
fn same_path_fact_conflicts_are_order_independent_and_preserve_normal_siblings_and_debug_raw() {
    use crate::render::tool::{FileChangeKind, extract_file_change_facts};

    // 1. Incomplete status=deleted colliding with complete a->A on same path, in BOTH orders.
    let complete_diff = json!({"path": "/repo/src/a.ts", "oldText": "a\n", "newText": "A\n"});
    let deleted_stub = json!({"path": "src/a.ts", "status": "deleted"});
    let sibling_ok = json!({"path": "/repo/src/ok.ts", "oldText": "x\n", "newText": "X\n"});
    for diffs in [
        vec![
            complete_diff.clone(),
            deleted_stub.clone(),
            sibling_ok.clone(),
        ],
        vec![
            deleted_stub.clone(),
            complete_diff.clone(),
            sibling_ok.clone(),
        ],
    ] {
        let view = json!({"card": "diff", "diffs": diffs});
        let facts = extract_file_change_facts(
            Some(&view),
            "edit",
            None,
            None,
            None,
            true,
            false,
            Some(false),
            Some("/repo"),
        )
        .expect("facts with conflicted + normal sibling");
        let a_entry = facts
            .entries
            .iter()
            .find(|e| e.display_path == "src/a.ts")
            .expect("src/a.ts entry");
        assert!(
            a_entry.conflicted,
            "status=deleted vs a->A must be conflicted"
        );
        assert_eq!(a_entry.added, None);
        assert_eq!(a_entry.deleted, None);
        assert!(
            a_entry.diff_lines.is_empty(),
            "conflicted path must omit unreliable diff body"
        );
        let ok_entry = facts
            .entries
            .iter()
            .find(|e| e.display_path == "src/ok.ts")
            .expect("normal sibling preserved");
        assert!(!ok_entry.conflicted);
        assert_eq!(ok_entry.added, Some(1));
        assert_eq!(ok_entry.deleted, Some(1));
        assert_eq!(
            facts.total_counts(),
            None,
            "group total must be None when any file conflicts"
        );
    }

    // 2. Two different complete bodies on same path -> conflicted; identical duplicates -> deduplicated.
    let two_bodies_view = json!({
        "card": "diff",
        "diffs": [
            {"path": "/repo/src/a.ts", "oldText": "a", "newText": "A"},
            {"path": "src/a.ts", "oldText": "a", "newText": "B"}
        ]
    });
    let two_bodies = extract_file_change_facts(
        Some(&two_bodies_view),
        "edit",
        None,
        None,
        None,
        true,
        false,
        Some(false),
        Some("/repo"),
    )
    .expect("two different bodies");
    assert!(two_bodies.entries[0].conflicted);
    assert_eq!(two_bodies.total_counts(), None);

    let identical_view = json!({
        "card": "diff",
        "diffs": [
            {"path": "/repo/src/a.ts", "oldText": "a", "newText": "A"},
            {"path": "src/a.ts", "oldText": "a", "newText": "A"}
        ]
    });
    let identical = extract_file_change_facts(
        Some(&identical_view),
        "edit",
        None,
        None,
        None,
        true,
        false,
        Some(false),
        Some("/repo"),
    )
    .expect("identical duplicates deduplicate cleanly");
    assert_eq!(identical.entries.len(), 1);
    assert!(!identical.entries[0].conflicted);
    assert_eq!(identical.total_counts(), Some((1, 1)));

    // 3. Explicit double-empty vs non-empty on same path, symmetric regardless of order.
    let empty_diff = json!({"path": "/repo/src/a.ts", "oldText": "", "newText": ""});
    let nonempty_diff = json!({"path": "src/a.ts", "oldText": "", "newText": "hello\n"});
    for (v_diffs, m_diffs) in [
        (vec![empty_diff.clone()], vec![nonempty_diff.clone()]),
        (vec![nonempty_diff.clone()], vec![empty_diff.clone()]),
    ] {
        let view = json!({"card": "diff", "diffs": v_diffs});
        let meta = json!({"diffs": m_diffs});
        let facts = extract_file_change_facts(
            Some(&view),
            "edit",
            None,
            Some(&meta),
            None,
            true,
            false,
            Some(false),
            Some("/repo"),
        )
        .expect("double-empty vs non-empty");
        assert!(facts.entries[0].conflicted);
        assert_eq!(facts.entries[0].added, None);
        assert_eq!(facts.entries[0].deleted, None);
        assert!(facts.entries[0].diff_lines.is_empty());
        assert_eq!(facts.total_counts(), None);
    }

    // 4. Explicit Add contradicting non-empty oldText, or contradicting confirmed list (D vs A),
    //    never falls back to apply_patch input arguments.
    let patch_input = "*** Begin Patch\n*** Add File: src/a.ts\n+from_args\n*** End Patch";
    let patch_args = json!({"input": patch_input}).to_string();
    let conflict_meta = json!({
        "stopped": false,
        "diffs": [
            {"path": "/repo/src/a.ts", "status": "added", "oldText": "existing\n", "newText": "new\n"},
            {"path": "/repo/src/ok.ts", "oldText": "o\n", "newText": "n\n"}
        ]
    });
    let confirmed_raw = json!([{
        "type": "text",
        "text": "Success. Updated the following files:\nM /repo/src/a.ts\nM /repo/src/ok.ts"
    }]);
    let conflict_facts = extract_file_change_facts(
        None,
        "apply_patch",
        Some(&patch_args),
        Some(&conflict_meta),
        Some(&confirmed_raw),
        true,
        false,
        Some(false),
        Some("/repo"),
    )
    .expect("apply_patch conflict facts");
    let a = conflict_facts
        .entries
        .iter()
        .find(|e| e.display_path == "src/a.ts")
        .expect("src/a.ts");
    assert!(!a.conflicted);
    assert!(
        a.diff_lines.is_empty(),
        "must not fall back to apply_patch args on conflict"
    );
    let ok = conflict_facts
        .entries
        .iter()
        .find(|e| e.display_path == "src/ok.ts")
        .expect("src/ok.ts");
    assert!(!ok.conflicted);
    assert_eq!(ok.kind, FileChangeKind::Modify);
    assert_eq!(ok.added, Some(1));
    assert_eq!(ok.deleted, Some(1));
    assert_eq!(conflict_facts.total_counts(), None);

    let mut model = PresentationModel::new();
    model.set_display_preset(Some("debug"));
    model.set_display_items(&preset_items("debug"));
    model.set_session_cwd(Some("/repo".to_string()));
    model.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({
            "callId": "cf1",
            "name": "apply_patch",
            "arguments": patch_args,
            "view": {"card": "generic", "title": "apply_patch"}
        }),
    ));
    model.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({
            "callId": "cf1",
            "name": "apply_patch",
            "isError": false,
            "rawMeta": conflict_meta,
            "rawContent": confirmed_raw,
            "view": {
                "card": "generic",
                "title": "apply_patch",
                "content": confirmed_raw
            }
        }),
    ));
    let dbg_out = render_text(&mut model, 120, 50);
    assert!(
        dbg_out.contains("M  src/a.ts") && !dbg_out.contains("存在冲突"),
        "{dbg_out}"
    );
    assert!(
        dbg_out.contains("M  src/ok.ts"),
        "normal sibling must stay rendered: {dbg_out}"
    );
    assert!(
        dbg_out.contains("参数") && dbg_out.contains("返回"),
        "Debug raw evidence preserved: {dbg_out}"
    );
    assert!(
        !dbg_out.contains("D  src/a.ts") && !dbg_out.contains("A  src/a.ts"),
        "must not emit unreliable badge: {dbg_out}"
    );
}

#[test]
fn structured_file_target_narrow_36_44_48_and_wide_alignment() {
    use unicode_width::UnicodeWidthStr;

    // 1. Bare root filenames (alpha.ts, beta.ts, gamma.ts) in full PresentationModel at 36/44/48/120 cols.
    let mut bare_model = PresentationModel::new();
    bare_model.set_display_preset(Some("verbose"));
    bare_model.set_display_items(&preset_items("verbose"));
    bare_model.set_session_cwd(Some("/repo".to_string()));
    let bare_patch = "*** Begin Patch\n*** Update File: alpha.ts\n@@\n-a\n+A\n*** Update File: beta.ts\n@@\n-b\n+B\n*** Add File: gamma.ts\n+c\n*** End Patch";
    let bare_args = json!({"input": bare_patch}).to_string();
    bare_model.apply(&ev_t(
        1,
        kind::TOOL_CALL,
        1_000.0,
        json!({"callId": "bp1", "name": "apply_patch", "arguments": bare_args, "view": {"card": "generic", "title": "apply_patch"}}),
    ));
    bare_model.apply(&ev_t(
        2,
        kind::TOOL_RESULT,
        1_420.0,
        json!({
            "callId": "bp1",
            "name": "apply_patch",
            "isError": false,
            "rawMeta": {
                "stopped": false,
                "diffs": [
                    {"path": "/repo/alpha.ts", "oldText": "a\n", "newText": "A\n"},
                    {"path": "/repo/beta.ts", "oldText": "b\n", "newText": "B\n"},
                    {"path":"/repo/gamma.ts","newText":"actual"}
                ]
            },
            "rawContent": [{"type": "text", "text": "Success. Updated the following files:\nM /repo/alpha.ts\nM /repo/beta.ts\nA /repo/gamma.ts"}],
            "view": {"card": "generic", "title": "apply_patch"}
        }),
    ));
    let mut timing_items = preset_items("verbose");
    timing_items.insert("toolTiming".into(), true);
    bare_model.set_display_items(&timing_items);

    for width in [36u16, 44u16, 48u16] {
        let vp = bare_model.viewport(width, 10);
        for row in &vp.rows {
            assert!(
                UnicodeWidthStr::width(row.to_string().as_str()) <= width as usize,
                "bare root row overflowed {width} cols: {:?}",
                row.to_string()
            );
        }
        let out = vp
            .rows
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            out.contains("alpha.ts"),
            "width {width} must keep bare root filename alpha.ts: {out}"
        );
        assert!(
            out.contains("已改 · 3"),
            "width {width} must keep file count: {out}"
        );
        assert!(
            out.contains("+3 -2"),
            "width {width} must keep +3 -2 counts: {out}"
        );
        assert!(
            !out.contains("420ms"),
            "width {width} must drop timing before filename/+N: {out}"
        );
    }
    let wide_bare = render_text(&mut bare_model, 120, 10);
    assert!(
        wide_bare.contains("alpha.ts")
            && wide_bare.contains("beta.ts")
            && wide_bare.contains("gamma.ts")
            && wide_bare.contains("已改 · 3")
            && wide_bare.contains("+3 -2"),
        "wide 120-col view must show full bare paths and result: {wide_bare}"
    );

    let mut nested_model = PresentationModel::new();
    nested_model.set_display_preset(Some("verbose"));
    nested_model.set_display_items(&timing_items);
    nested_model.set_session_cwd(Some("/repo".to_string()));
    let nested_patch = "*** Begin Patch\n*** Update File: src/a.ts\n@@\n-a\n+A\n*** Update File: src/b.ts\n@@\n-b\n+B\n*** Add File: src/c.ts\n+c\n*** End Patch";
    nested_model.apply(&ev_t(
        1,
        kind::TOOL_CALL,
        1_000.0,
        json!({"callId": "np1", "name": "apply_patch", "arguments": json!({"input": nested_patch}).to_string(), "view": {"card": "generic", "title": "apply_patch"}}),
    ));
    nested_model.apply(&ev_t(
        2,
        kind::TOOL_RESULT,
        1_500.0,
        json!({
            "callId": "np1",
            "name": "apply_patch",
            "isError": false,
            "rawMeta": {
                "stopped": false,
                "diffs": [
                    {"path": "/repo/src/a.ts", "oldText": "a\n", "newText": "A\n"},
                    {"path": "/repo/src/b.ts", "oldText": "b\n", "newText": "B\n"},
                    {"path":"/repo/src/c.ts","newText":"actual"}
                ]
            },
            "rawContent": [{"type": "text", "text": "Success. Updated the following files:\nM /repo/src/a.ts\nM /repo/src/b.ts\nA /repo/src/c.ts"}],
            "view": {"card": "generic", "title": "apply_patch"}
        }),
    ));
    for width in [36u16, 44u16] {
        let vp = nested_model.viewport(width, 10);
        for row in &vp.rows {
            assert!(
                UnicodeWidthStr::width(row.to_string().as_str()) <= width as usize,
                "nested row overflowed {width} cols: {:?}",
                row.to_string()
            );
        }
        let out = vp
            .rows
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            out.contains("a.ts"),
            "width {width} must keep a.ts tail: {out}"
        );
        assert!(
            out.contains("已改 · 3"),
            "width {width} must keep file count: {out}"
        );
        assert!(
            out.contains("+3 -2"),
            "width {width} must keep +3 -2: {out}"
        );
    }
    nested_model.jump_end();
    nested_model.set_selected_fold(false);
    let expanded_nested = render_text(&mut nested_model, 100, 30);
    assert!(
        expanded_nested.contains("改  src/a.ts")
            && expanded_nested.contains("改  src/b.ts")
            && expanded_nested.contains("增  src/c.ts"),
        "expanded view must remain intact: {expanded_nested}"
    );

    // 3. CJK 3-file patch at 36/44 cols.
    let mut cjk_model = PresentationModel::new();
    cjk_model.set_display_preset(Some("verbose"));
    cjk_model.set_display_items(&timing_items);
    cjk_model.set_session_cwd(Some("/repo".to_string()));
    cjk_model.apply(&ev_t(
        1,
        kind::TOOL_CALL,
        1_000.0,
        json!({"callId": "cj1", "name": "edit", "view": {"card": "diff", "diffs": []}}),
    ));
    cjk_model.apply(&ev_t(
        2,
        kind::TOOL_RESULT,
        1_300.0,
        json!({
            "callId": "cj1",
            "name": "edit",
            "isError": false,
            "view": {
                "card": "diff",
                "diffs": [
                    {"path": "/repo/模块/子目录/甲文件.rs", "oldText": "a", "newText": "A"},
                    {"path": "/repo/模块/子目录/乙文件.rs", "oldText": "b", "newText": "B"},
                    {"path": "/repo/模块/子目录/丙文件.rs", "oldText": "c", "newText": "C"}
                ]
            }
        }),
    ));
    for width in [36u16, 44u16] {
        let vp = cjk_model.viewport(width, 10);
        for row in &vp.rows {
            assert!(
                UnicodeWidthStr::width(row.to_string().as_str()) <= width as usize,
                "CJK 3-file row overflowed {width} cols: {:?}",
                row.to_string()
            );
        }
        let out = vp
            .rows
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            out.contains("甲文件.rs"),
            "CJK width {width} must keep tail filename: {out}"
        );
        assert!(out.contains("+2"), "CJK width {width} must keep +2: {out}");
        assert!(
            out.contains("+3 −3"),
            "CJK width {width} must keep +3 −3: {out}"
        );
    }

    // 4. Wide-screen (100 cols) long-path target must stay capped so result column aligns with short target.
    let style = crate::theme::tool_result_style();
    let prefix = Some(ratatui::text::Span::raw("• "));
    let short_row = crate::render::tool::aligned_tool_row_structured(
        prefix.clone(),
        "读取",
        "src/a.rs",
        Some(&["src/a.rs".to_string()]),
        Some("10 行"),
        None,
        None,
        style,
        false,
        None,
        100,
    );
    let long_path =
        "packages/dsh-build-plugin/src/runtime/deeply/nested/very_long_config_loader.ts"
            .to_string();
    let long_row = crate::render::tool::aligned_tool_row_structured(
        prefix,
        "读取",
        &long_path,
        Some(&[long_path.clone()]),
        Some("10 行"),
        None,
        None,
        style,
        false,
        None,
        100,
    );
    let short_plain: String = short_row
        .line
        .spans
        .iter()
        .map(|s| s.content.as_ref())
        .collect();
    let long_plain: String = long_row
        .line
        .spans
        .iter()
        .map(|s| s.content.as_ref())
        .collect();
    let short_res_col =
        UnicodeWidthStr::width(&short_plain[..short_plain.find("10 行").expect("short result")]);
    let long_res_col =
        UnicodeWidthStr::width(&long_plain[..long_plain.find("10 行").expect("long result")]);
    assert_eq!(
        short_res_col, long_res_col,
        "wide-screen long target must stay capped to keep result columns aligned:\n{short_plain}\n{long_plain}"
    );
}

#[test]
fn same_record_multi_field_conflict_surfaces_in_detailed_default_and_debug() {
    use crate::render::tool::extract_file_change_facts;

    let diffs = json!([
        {
            "path": "/repo/src/a.ts",
            "kind": "delete",
            "status": "added",
            "oldText": "old_line\n",
            "newText": "new_line\n"
        },
        {
            "path": "/repo/src/ok.ts",
            "oldText": "x\n",
            "newText": "X\n"
        }
    ]);
    let view = json!({"card": "diff", "diffs": diffs});
    let facts = extract_file_change_facts(
        Some(&view),
        "edit",
        None,
        None,
        None,
        true,
        false,
        Some(false),
        Some("/repo"),
    )
    .expect("facts with same-record multi-field conflict");
    assert!(facts.has_conflict());
    assert_eq!(facts.total_counts(), None);
    let a = facts
        .entries
        .iter()
        .find(|e| e.display_path == "src/a.ts")
        .expect("src/a.ts");
    assert!(a.conflicted);
    assert_eq!(a.added, None);
    assert_eq!(a.deleted, None);
    assert!(a.diff_lines.is_empty());
    let ok = facts
        .entries
        .iter()
        .find(|e| e.display_path == "src/ok.ts")
        .expect("src/ok.ts");
    assert!(!ok.conflicted);
    assert_eq!(ok.added, Some(1));
    assert_eq!(ok.deleted, Some(1));

    // Detailed (verbose): collapsed shows conflict, expanded shows conflict + normal sibling.
    let mut det = PresentationModel::new();
    det.set_display_preset(Some("verbose"));
    det.set_display_items(&preset_items("verbose"));
    det.set_session_cwd(Some("/repo".to_string()));
    det.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "mf1", "name": "edit", "view": {"card": "diff", "diffs": []}}),
    ));
    det.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({"callId": "mf1", "name": "edit", "isError": false, "view": view}),
    ));
    let det_collapsed = render_text(&mut det, 110, 12);
    assert!(
        det_collapsed.contains("2 个文件 · 存在冲突"),
        "Detailed collapsed row must visibly surface conflict: {det_collapsed}"
    );
    assert!(
        !det_collapsed.contains("+1 −1"),
        "Detailed collapsed row must omit unreliable line totals on conflict: {det_collapsed}"
    );
    det.jump_end();
    det.set_selected_fold(false);
    let det_expanded = render_text(&mut det, 110, 24);
    assert!(
        det_expanded.contains("src/a.ts  存在冲突"),
        "Detailed expanded diff must mark conflicted file: {det_expanded}"
    );
    assert!(
        !det_expanded.contains("old_line") && !det_expanded.contains("new_line"),
        "Detailed expanded diff must not render unreliable conflicted diff body: {det_expanded}"
    );
    assert!(
        det_expanded.contains("src/ok.ts")
            && det_expanded.contains("- x")
            && det_expanded.contains("+ X"),
        "Detailed expanded diff must preserve normal sibling: {det_expanded}"
    );

    // Default (single ungrouped tool): collapsed row must visibly surface conflict.
    let mut def = PresentationModel::new();
    def.set_display_preset(Some("default"));
    def.set_display_items(&preset_items("default"));
    def.set_session_cwd(Some("/repo".to_string()));
    def.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "mf2", "name": "edit", "view": {"card": "diff", "diffs": []}}),
    ));
    def.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({"callId": "mf2", "name": "edit", "isError": false, "view": view}),
    ));
    let def_collapsed = render_text(&mut def, 110, 12);
    assert!(
        def_collapsed.contains("修改 × 1"),
        "Default single tool shows stable type count: {def_collapsed}"
    );
    def.jump_end();
    def.toggle_selected_fold();
    let def_expanded = render_text(&mut def, 110, 12);
    assert!(
        def_expanded.contains("存在冲突"),
        "Default expanded single tool must visibly surface conflict: {def_expanded}"
    );

    // Debug: collapsed single row shows conflict; selected detail preserves normal sibling and raw evidence.
    let mut dbg = PresentationModel::new();
    dbg.set_display_preset(Some("debug"));
    dbg.set_display_items(&preset_items("debug"));
    dbg.set_session_cwd(Some("/repo".to_string()));
    dbg.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "mf3", "name": "edit", "arguments": "{\"path\":\"src/a.ts\"}", "view": {"card": "diff", "diffs": []}}),
    ));
    dbg.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({"callId": "mf3", "name": "edit", "isError": false, "view": view}),
    ));
    let dbg_out = render_text(&mut dbg, 110, 30);
    assert!(
        dbg_out.contains("存在冲突"),
        "Debug row must visibly surface conflict: {dbg_out}"
    );
    dbg.jump_end();
    let dbg_selected = render_text(&mut dbg, 110, 40);
    assert!(
        dbg_selected.contains("?  src/a.ts  存在冲突")
            && dbg_selected.contains("M  src/ok.ts")
            && dbg_selected.contains("参数"),
        "Debug detail must show conflicted file, normal sibling, and raw args: {dbg_selected}"
    );
}

#[test]
fn patch_diffs_alone_cannot_confirm_writes_or_supply_group_totals() {
    let apply_conflict_group = |model: &mut PresentationModel| {
        model.set_session_cwd(Some("/repo".to_string()));
        // Call 1: src/a.ts (same-record conflict) + src/ok1.ts (normal)
        model.apply(&ev(
            1,
            kind::TOOL_CALL,
            json!({"callId": "gp1", "name": "apply_patch", "view": {"card": "generic", "title": "apply_patch"}}),
        ));
        model.apply(&ev(
            2,
            kind::TOOL_RESULT,
            json!({
                "callId": "gp1",
                "name": "apply_patch",
                "isError": false,
                "rawMeta": {
                    "stopped": false,
                    "diffs": [
                        {"path": "/repo/src/a.ts", "kind": "delete", "status": "added", "oldText": "a\n", "newText": "A\n"},
                        {"path": "/repo/src/ok1.ts", "oldText": "b\n", "newText": "B\n"}
                    ]
                },
                "view": {"card": "generic", "title": "apply_patch"}
            }),
        ));
        // Call 2: src/ok1.ts + src/ok2.ts (both normal; 2 files in last call, 3 unique files across group)
        model.apply(&ev(
            3,
            kind::TOOL_CALL,
            json!({"callId": "gp2", "name": "apply_patch", "view": {"card": "generic", "title": "apply_patch"}}),
        ));
        model.apply(&ev(
            4,
            kind::TOOL_RESULT,
            json!({
                "callId": "gp2",
                "name": "apply_patch",
                "isError": false,
                "rawMeta": {
                    "stopped": false,
                    "diffs": [
                        {"path": "/repo/src/ok1.ts", "oldText": "B\n", "newText": "B2\n"},
                        {"path": "/repo/src/ok2.ts", "oldText": "c\n", "newText": "C\n"}
                    ]
                },
                "view": {"card": "generic", "title": "apply_patch"}
            }),
        ));
    };

    for preset in ["default", "verbose"] {
        let mut model = PresentationModel::new();
        model.set_display_preset(Some(preset));
        model.set_display_items(&preset_items(preset));
        apply_conflict_group(&mut model);
        let frame = render_text(&mut model, 110, 12);
        assert_eq!(frame.matches("✓ 成功").count(), 2, "{frame}");
        assert!(
            !frame.contains("冲突") && !frame.contains("已改") && !frame.contains("+2"),
            "{frame}"
        );
    }
    let mut unreliable = PresentationModel::new();
    unreliable.set_display_preset(Some("verbose"));
    unreliable.set_display_items(&preset_items("verbose"));
    unreliable.set_session_cwd(Some("/repo".to_string()));
    unreliable.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "u1", "name": "apply_patch", "view": {"card": "generic", "title": "apply_patch"}}),
    ));
    unreliable.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({
            "callId": "u1",
            "name": "apply_patch",
            "isError": false,
            "rawContent": [{"type": "text", "text": "Success. Updated the following files:\nD /repo/src/old.ts"}],
            "view": {"card": "generic", "title": "apply_patch"}
        }),
    ));
    unreliable.apply(&ev(
        3,
        kind::TOOL_CALL,
        json!({"callId": "u2", "name": "apply_patch", "view": {"card": "generic", "title": "apply_patch"}}),
    ));
    unreliable.apply(&ev(
        4,
        kind::TOOL_RESULT,
        json!({
            "callId": "u2",
            "name": "apply_patch",
            "isError": false,
            "rawMeta": {
                "stopped": false,
                "diffs": [
                    {"path": "/repo/src/b.ts", "oldText": "b\n", "newText": "B\n"},
                    {"path": "/repo/src/c.ts", "oldText": "c\n", "newText": "C\n"}
                ]
            },
            "view": {"card": "generic", "title": "apply_patch"}
        }),
    ));
    let unreliable_out = render_text(&mut unreliable, 110, 12);
    assert!(
        unreliable_out.contains("删  src/old.ts")
            && !unreliable_out
                .lines()
                .find(|l| l.contains("已改"))
                .unwrap()
                .contains("+2"),
        "{unreliable_out}"
    );
}

#[test]
fn narrow_continuous_35_to_49_all_timing_states_bare_nested_and_cjk() {
    use unicode_width::UnicodeWidthStr;

    let build_model = |timing_mode: &str, case: &str| -> PresentationModel {
        let mut model = PresentationModel::new();
        model.set_display_preset(Some("verbose"));
        let mut items = preset_items("verbose");
        items.insert("toolTiming".into(), timing_mode != "off");
        model.set_display_items(&items);
        model.set_session_cwd(Some("/repo".to_string()));

        let (call_ev, res_ev) = match case {
            "bare" => {
                let patch = "*** Begin Patch\n*** Update File: alpha.ts\n@@\n-a\n+A\n*** Update File: beta.ts\n@@\n-b\n+B\n*** Add File: gamma.ts\n+c\n*** End Patch";
                (
                    ev(
                        1,
                        kind::TOOL_CALL,
                        json!({"callId": "b1", "name": "apply_patch", "arguments": json!({"input": patch}).to_string(), "view": {"card": "generic", "title": "apply_patch"}}),
                    ),
                    ev(
                        2,
                        kind::TOOL_RESULT,
                        json!({
                            "callId": "b1",
                            "name": "apply_patch",
                            "isError": false,
                            "rawMeta": {
                                "stopped": false,
                                "diffs": [
                                    {"path": "/repo/alpha.ts", "oldText": "a\n", "newText": "A\n"},
                                    {"path": "/repo/beta.ts", "oldText": "b\n", "newText": "B\n"},
                                    {"path":"/repo/gamma.ts","newText":"actual"}
                                ]
                            },
                            "rawContent": [{"type": "text", "text": "Success. Updated the following files:\nM /repo/alpha.ts\nM /repo/beta.ts\nA /repo/gamma.ts"}],
                            "view": {"card": "generic", "title": "apply_patch"}
                        }),
                    ),
                )
            }
            "nested" => {
                let patch = "*** Begin Patch\n*** Update File: src/a.ts\n@@\n-a\n+A\n*** Update File: src/b.ts\n@@\n-b\n+B\n*** Add File: src/c.ts\n+c\n*** End Patch";
                (
                    ev(
                        1,
                        kind::TOOL_CALL,
                        json!({"callId": "n1", "name": "apply_patch", "arguments": json!({"input": patch}).to_string(), "view": {"card": "generic", "title": "apply_patch"}}),
                    ),
                    ev(
                        2,
                        kind::TOOL_RESULT,
                        json!({
                            "callId": "n1",
                            "name": "apply_patch",
                            "isError": false,
                            "rawMeta": {
                                "stopped": false,
                                "diffs": [
                                    {"path": "/repo/src/a.ts", "oldText": "a\n", "newText": "A\n"},
                                    {"path": "/repo/src/b.ts", "oldText": "b\n", "newText": "B\n"},
                                    {"path":"/repo/src/c.ts","newText":"actual"}
                                ]
                            },
                            "rawContent": [{"type": "text", "text": "Success. Updated the following files:\nM /repo/src/a.ts\nM /repo/src/b.ts\nA /repo/src/c.ts"}],
                            "view": {"card": "generic", "title": "apply_patch"}
                        }),
                    ),
                )
            }
            _ => (
                ev(
                    1,
                    kind::TOOL_CALL,
                    json!({"callId": "c1", "name": "edit", "view": {"card": "diff", "diffs": []}}),
                ),
                ev(
                    2,
                    kind::TOOL_RESULT,
                    json!({
                        "callId": "c1",
                        "name": "edit",
                        "isError": false,
                        "view": {
                            "card": "diff",
                            "diffs": [
                                {"path": "/repo/模块/子目录/甲文件.rs", "oldText": "a", "newText": "A"},
                                {"path": "/repo/模块/子目录/乙文件.rs", "oldText": "b", "newText": "B"},
                                {"path": "/repo/模块/子目录/丙文件.rs", "oldText": "c", "newText": "C"}
                            ]
                        }
                    }),
                ),
            ),
        };
        let mut c = call_ev;
        let mut r = res_ev;
        if timing_mode != "absent" {
            c.time = Some(1_000.0);
            r.time = Some(1_420.0);
        }
        model.apply(&c);
        model.apply(&r);
        model
    };

    for timing_mode in ["on", "off", "absent"] {
        for (case, expected_tail, expected_delta) in [
            ("bare", "alpha.ts", "+3 -2"),
            ("nested", "a.ts", "+3 -2"),
            ("cjk", "甲文件.rs", "+3 −3"),
        ] {
            let mut model = build_model(timing_mode, case);
            for width in 35u16..=49u16 {
                let vp = model.viewport(width, 8);
                for row in &vp.rows {
                    assert!(
                        UnicodeWidthStr::width(row.to_string().as_str()) <= width as usize,
                        "overflowed {width} cols (timing={timing_mode}, case={case}): {:?}",
                        row.to_string()
                    );
                }
                let out = vp
                    .rows
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("\n");
                assert!(
                    out.contains(expected_tail),
                    "width {width} (timing={timing_mode}, case={case}) lost filename tail {expected_tail}: {out}"
                );
                assert!(
                    out.contains(if case == "cjk" { "+2" } else { "已改 · 3" }),
                    "width {width} (timing={timing_mode}, case={case}) lost file count: {out}"
                );
                assert!(
                    out.contains(expected_delta),
                    "width {width} (timing={timing_mode}, case={case}) lost delta {expected_delta}: {out}"
                );
                assert!(
                    !out.contains("….ts"),
                    "width {width} (timing={timing_mode}, case={case}) must never collapse basename to ….ts: {out}"
                );
            }
        }
    }
}

#[test]
fn debug_raw_result_fallback_shows_once_without_view_content_and_never_duplicates() {
    // 1. Missing view.content with plain/text-block rawContent: shows rawContent once under 返回,
    //    keeping 链路 / 标识 / 参数 intact.
    let raw_text = "Success. Updated the following files:\nA /repo/src/c.ts";
    let mut model = PresentationModel::new();
    model.set_display_preset(Some("debug"));
    model.set_display_items(&preset_items("debug"));
    model.set_session_cwd(Some("/repo".to_string()));
    model.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({
            "callId": "dbg_raw1",
            "name": "apply_patch",
            "arguments": "{\"input\":\"*** Begin Patch\\n*** Add File: src/c.ts\\n+const c = 1;\\n*** End Patch\"}",
            "view": {"card": "generic", "title": "apply_patch"}
        }),
    ));
    model.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({
            "callId": "dbg_raw1",
            "name": "apply_patch",
            "isError": false,
            "rawContent": [{"type": "text", "text": raw_text}],
            "view": {"card": "generic", "title": "apply_patch"}
        }),
    ));
    model.jump_end();
    let out = render_text(&mut model, 120, 40);
    assert!(out.contains("链路"), "must preserve 链路: {out}");
    assert!(
        out.contains("标识") && out.contains("dbg_raw1"),
        "must preserve 标识: {out}"
    );
    assert!(out.contains("参数"), "must preserve 参数: {out}");
    assert_eq!(
        out.matches("Success. Updated the following files:").count(),
        1,
        "raw_result fallback must be shown exactly once under 返回: {out}"
    );
    assert_eq!(
        out.lines()
            .filter(|l| l.trim_start().starts_with("返回"))
            .count(),
        1,
        "返回 label must appear once: {out}"
    );

    // 2. Non-text JSON object rawContent without view.content renders pretty JSON once under 返回.
    let mut json_model = PresentationModel::new();
    json_model.set_display_preset(Some("debug"));
    json_model.set_display_items(&preset_items("debug"));
    json_model.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "dbg_json", "name": "custom_tool", "arguments": "{\"k\":1}", "view": {"card": "generic", "title": "custom_tool"}}),
    ));
    json_model.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({
            "callId": "dbg_json",
            "name": "custom_tool",
            "isError": false,
            "rawContent": {"ok": true, "count": 3},
            "view": {"card": "generic", "title": "custom_tool"}
        }),
    ));
    json_model.jump_end();
    let json_out = render_text(&mut json_model, 120, 30);
    assert!(
        json_out.contains("\"ok\": true") && json_out.contains("\"count\": 3"),
        "non-text JSON rawContent should render under 返回: {json_out}"
    );
    assert_eq!(
        json_out
            .lines()
            .filter(|l| l.trim_start().starts_with("返回"))
            .count(),
        1,
        "返回 label must appear once for JSON fallback: {json_out}"
    );

    // 3. When view.content IS present, never duplicate content with rawContent.
    let mut dup_model = PresentationModel::new();
    dup_model.set_display_preset(Some("debug"));
    dup_model.set_display_items(&preset_items("debug"));
    dup_model.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "dbg_dup", "name": "custom_tool", "view": {"card": "generic", "title": "custom_tool"}}),
    ));
    dup_model.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({
            "callId": "dbg_dup",
            "name": "custom_tool",
            "isError": false,
            "rawContent": [{"type": "text", "text": "unique_return_payload"}],
            "view": {"card": "generic", "title": "custom_tool", "content": [{"type": "text", "text": "unique_return_payload"}]}
        }),
    ));
    dup_model.jump_end();
    let dup_out = render_text(&mut dup_model, 120, 30);
    assert_eq!(
        dup_out.matches("unique_return_payload").count(),
        1,
        "must not duplicate view.content and raw_result: {dup_out}"
    );

    // 4. When both view.content and rawContent are absent, never fabricate 返回.
    let mut empty_model = PresentationModel::new();
    empty_model.set_display_preset(Some("debug"));
    empty_model.set_display_items(&preset_items("debug"));
    empty_model.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "dbg_empty", "name": "custom_tool", "view": {"card": "generic", "title": "custom_tool"}}),
    ));
    empty_model.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({
            "callId": "dbg_empty",
            "name": "custom_tool",
            "isError": false,
            "view": {"card": "generic", "title": "custom_tool"}
        }),
    ));
    empty_model.jump_end();
    let empty_out = render_text(&mut empty_model, 120, 20);
    assert!(
        !empty_out
            .lines()
            .any(|l| l.trim_start().starts_with("返回")),
        "must not fabricate 返回 when both view.content and raw_result are absent: {empty_out}"
    );
}

#[test]
fn missing_write_evidence_blocks_group_totals_and_tool_name_paths() {
    let apply_confirmed_patch = |model: &mut PresentationModel, seq: u32, call_id: &str| {
        model.apply(&ev(
            seq,
            kind::TOOL_CALL,
            json!({
                "callId": call_id,
                "name": "apply_patch",
                "view": {"card": "diff", "title": "apply_patch"}
            }),
        ));
        model.apply(&ev(
            seq + 1,
            kind::TOOL_RESULT,
            json!({
                "callId": call_id,
                "name": "apply_patch",
                "rawContent":"Success. Updated the following files:\nM src/a.rs",
                "isError": false,
                "view": {
                    "card": "diff",
                    "title": "apply_patch",
                    "diffs": [{
                        "path": "src/a.rs",
                        "oldText": "old\n",
                        "newText": "new1\nnew2\n"
                    }]
                }
            }),
        ));
    };
    let apply_missing_patch = |model: &mut PresentationModel,
                               seq: u32,
                               call_id: &str,
                               with_args: bool| {
        let mut call_payload = json!({
            "callId": call_id,
            "name": "apply_patch",
            "view": {"card": "generic", "title": "apply_patch"}
        });
        if with_args {
            call_payload["arguments"] = json!(
                "{\"patch\":\"*** Begin Patch\\n*** Update File: src/guessed.rs\\n@@\\n-old\\n+new\\n*** End Patch\"}"
            );
        }
        model.apply(&ev(seq, kind::TOOL_CALL, call_payload));
        model.apply(&ev(
            seq + 1,
            kind::TOOL_RESULT,
            json!({
                "callId": call_id,
                "name": "apply_patch",
                "isError": false,
                "view": {"card": "generic", "title": "apply_patch"}
            }),
        ));
    };

    // 1. Swapped order (confirmed + missing, and missing + confirmed), with and without args.
    for (confirmed_first, with_args) in [(true, true), (false, true), (true, false)] {
        for preset in ["default", "verbose"] {
            let mut model = PresentationModel::new();
            model.set_display_preset(Some(preset));
            model.set_display_items(&preset_items(preset));
            if confirmed_first {
                apply_confirmed_patch(&mut model, 1, "p1");
                apply_missing_patch(&mut model, 3, "p2", with_args);
            } else {
                apply_missing_patch(&mut model, 1, "p1", with_args);
                apply_confirmed_patch(&mut model, 3, "p2");
            }
            let out = render_text(&mut model, 120, 20);
            assert_eq!(out.matches("✓ 成功").count(), 1, "{out}");
            assert_eq!(out.matches("已改").count(), 1, "{out}");
            assert_eq!(out.contains("src/a.rs"), preset == "verbose", "{out}");
            assert!(
                !out.contains("guessed.rs") && !out.contains("apply_patch"),
                "{out}"
            );
            assert!(
                out.lines()
                    .any(|l| l.contains("已改") && l.contains("+2 -1")),
                "{out}"
            );
        }
    }

    // 2. All-missing write evidence must still block totals and never show tool name as path.
    for preset in ["default", "verbose"] {
        let mut model = PresentationModel::new();
        model.set_display_preset(Some(preset));
        model.set_display_items(&preset_items(preset));
        apply_missing_patch(&mut model, 1, "m1", true);
        apply_missing_patch(&mut model, 3, "m2", false);
        let out = render_text(&mut model, 120, 20);
        assert_eq!(out.matches("✓ 成功").count(), 2, "{out}");
        assert!(
            !out.contains("guessed.rs") && !out.contains("apply_patch") && !out.contains("已改"),
            "{out}"
        );
    }

    let mut conflict_model = PresentationModel::new();
    conflict_model.set_display_preset(Some("verbose"));
    conflict_model.set_display_items(&preset_items("verbose"));
    conflict_model.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "c1", "name": "apply_patch", "view": {"card": "diff", "title": "apply_patch"}}),
    ));
    conflict_model.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({
            "callId": "c1",
            "name": "apply_patch",
            "isError": false,
            "view": {
                "card": "diff",
                "title": "apply_patch",
                "diffs": [
                    {"path": "src/x.rs", "oldText": "a\n", "newText": "b\n"},
                    {"path": "src/x.rs", "oldText": "c\n", "newText": "d\n"}
                ]
            }
        }),
    ));
    apply_missing_patch(&mut conflict_model, 3, "c2", false);
    let conflict_out = render_text(&mut conflict_model, 120, 20);
    assert!(
        !conflict_out.contains("冲突")
            && !conflict_out.contains("已改")
            && conflict_out.matches("✓ 成功").count() == 2,
        "{conflict_out}"
    );

    // 4. Read-only tools must not interfere with confirmed 3-file +3 −2 patch summary.
    let mut mixed_model = PresentationModel::new();
    mixed_model.set_display_preset(Some("verbose"));
    mixed_model.set_display_items(&preset_items("verbose"));
    for (seq, id, path) in [(1, "r1", "src/a.ts"), (3, "r2", "src/b.ts")] {
        mixed_model.apply(&ev(
            seq,
            kind::TOOL_CALL,
            json!({"callId": id, "name": "read", "view": {"card": "read", "path": path}}),
        ));
        mixed_model.apply(&ev(
            seq + 1,
            kind::TOOL_RESULT,
            json!({"callId": id, "name": "read", "isError": false, "view": {"card": "read", "path": path, "totalLines": 10}}),
        ));
    }
    mixed_model.apply(&ev(
        5,
        kind::TOOL_CALL,
        json!({"callId": "p3", "name": "apply_patch", "view": {"card": "diff", "title": "apply_patch"}}),
    ));
    mixed_model.apply(&ev(
        6,
        kind::TOOL_RESULT,
        json!({
            "callId": "p3",
            "name": "apply_patch",
            "isError": false,
            "view": {
                "card": "diff",
                "title": "apply_patch",
                "content":[{"type":"text","text":"Success. Updated the following files:\nM src/a.ts\nM src/b.ts\nA src/c.ts"}],
                "diffs": [
                    {"path": "src/a.ts", "oldText": "a1\n", "newText": "a2\n"},
                    {"path": "src/b.ts", "oldText": "b1\n", "newText": "b2\n"},
                    {"path": "src/c.ts", "oldText": "", "newText": "c1\n"}
                ]
            }
        }),
    ));
    let mixed_out = render_text(&mut mixed_model, 120, 20);
    assert!(
        mixed_out.contains("读取 × 2")
            && mixed_out.contains("已改 · 3")
            && mixed_out.contains("+3 -2")
            && !mixed_out.contains("部分文件记录"),
        "read-only tools must not trigger partial-missing on confirmed 3-file +3 −2 patch: {mixed_out}"
    );
}

#[test]
fn debug_return_content_prioritizes_raw_keeps_diff_and_mixed_blocks_without_duplication() {
    let make_debug_model = || {
        let mut model = PresentationModel::new();
        model.set_display_preset(Some("debug"));
        model.set_display_items(&preset_items("debug"));
        model
    };

    // 1. Same text in view.content and rawContent: no duplication when collapsed OR expanded.
    let mut same_model = make_debug_model();
    same_model.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "d_same", "name": "custom_tool", "view": {"card": "generic", "title": "custom_tool"}}),
    ));
    same_model.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({
            "callId": "d_same",
            "name": "custom_tool",
            "isError": false,
            "view": {"card": "generic", "title": "custom_tool", "content": "UNIQUE_SAME"},
            "rawContent": "UNIQUE_SAME"
        }),
    ));
    same_model.jump_end();
    let collapsed_same = render_text(&mut same_model, 120, 20);
    assert_eq!(
        collapsed_same.matches("UNIQUE_SAME").count(),
        1,
        "collapsed debug generic must show UNIQUE_SAME once: {collapsed_same}"
    );
    same_model.set_selected_fold(false);
    let expanded_same = render_text(&mut same_model, 120, 20);
    assert_eq!(
        expanded_same.matches("UNIQUE_SAME").count(),
        1,
        "expanded debug generic must not duplicate UNIQUE_SAME: {expanded_same}"
    );

    // 2. Differing view summary vs rawContent: rawContent takes priority under 返回.
    let mut diff_val_model = make_debug_model();
    diff_val_model.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "d_pri", "name": "custom_tool", "view": {"card": "generic", "title": "custom_tool"}}),
    ));
    diff_val_model.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({
            "callId": "d_pri",
            "name": "custom_tool",
            "isError": false,
            "view": {"card": "generic", "title": "custom_tool", "content": "VIEW_SUMMARY"},
            "rawContent": "RAW_UNIQUE_VAL"
        }),
    ));
    diff_val_model.jump_end();
    let collapsed_pri = render_text(&mut diff_val_model, 120, 20);
    assert_eq!(
        collapsed_pri.matches("RAW_UNIQUE_VAL").count(),
        1,
        "summary must not hide rawContent in collapsed debug view: {collapsed_pri}"
    );
    diff_val_model.set_selected_fold(false);
    let expanded_pri = render_text(&mut diff_val_model, 120, 20);
    assert_eq!(
        expanded_pri.matches("RAW_UNIQUE_VAL").count(),
        1,
        "summary must not hide rawContent in expanded debug view: {expanded_pri}"
    );

    // 3. Diff card with independent rawContent: keep diff body AND show independent 返回.
    let mut diff_card_model = make_debug_model();
    diff_card_model.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "d_diff", "name": "apply_patch", "view": {"card": "diff", "title": "apply_patch"}}),
    ));
    diff_card_model.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({
            "callId": "d_diff",
            "name": "apply_patch",
            "isError": false,
            "view": {
                "card": "diff",
                "title": "apply_patch",
                "diffs": [{"path": "src/d.rs", "oldText": "old_line\n", "newText": "new_line\n"}]
            },
            "rawContent": "PATCH_RAW_RETURN"
        }),
    ));
    diff_card_model.jump_end();
    let collapsed_diff = render_text(&mut diff_card_model, 120, 24);
    assert!(
        collapsed_diff.contains("src/d.rs") && collapsed_diff.contains("new_line"),
        "diff card must keep diff body in debug: {collapsed_diff}"
    );
    assert_eq!(
        collapsed_diff.matches("PATCH_RAW_RETURN").count(),
        1,
        "diff card must not swallow independent rawContent: {collapsed_diff}"
    );
    diff_card_model.set_selected_fold(false);
    let expanded_diff = render_text(&mut diff_card_model, 120, 24);
    assert_eq!(
        expanded_diff.matches("PATCH_RAW_RETURN").count(),
        1,
        "expanded diff card must show independent rawContent once: {expanded_diff}"
    );

    // 4. Mixed rawContent blocks preserve all valid non-text blocks alongside text blocks.
    let mut mixed_blocks_model = make_debug_model();
    mixed_blocks_model.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "d_mix", "name": "custom_tool", "view": {"card": "generic", "title": "custom_tool"}}),
    ));
    mixed_blocks_model.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({
            "callId": "d_mix",
            "name": "custom_tool",
            "isError": false,
            "view": {"card": "generic", "title": "custom_tool"},
            "rawContent": [
                {"type": "text", "text": "BLOCK_ONE"},
                {"type": "json", "data": "BLOCK_TWO"}
            ]
        }),
    ));
    mixed_blocks_model.jump_end();
    let mixed_out = render_text(&mut mixed_blocks_model, 120, 24);
    assert_eq!(
        mixed_out.matches("BLOCK_ONE").count(),
        1,
        "mixed blocks must keep text block: {mixed_out}"
    );
    assert_eq!(
        mixed_out.matches("BLOCK_TWO").count(),
        1,
        "mixed blocks must keep non-text block: {mixed_out}"
    );

    // 5. null, empty string, and empty array must never fabricate 返回 or [].
    for (idx, empty_raw) in [json!(null), json!(""), json!([])].into_iter().enumerate() {
        let mut empty_model = make_debug_model();
        let cid = format!("d_empty_{idx}");
        empty_model.apply(&ev(
            1,
            kind::TOOL_CALL,
            json!({"callId": cid, "name": "custom_tool", "view": {"card": "generic", "title": "custom_tool"}}),
        ));
        empty_model.apply(&ev(
            2,
            kind::TOOL_RESULT,
            json!({
                "callId": cid,
                "name": "custom_tool",
                "isError": false,
                "view": {"card": "generic", "title": "custom_tool"},
                "rawContent": empty_raw
            }),
        ));
        empty_model.jump_end();
        let empty_out = render_text(&mut empty_model, 120, 20);
        assert!(
            !empty_out
                .lines()
                .any(|l| l.trim_start().starts_with("返回")),
            "empty rawContent ({empty_raw}) must not fabricate 返回: {empty_out}"
        );
    }
}

#[test]
fn debug_apply_patch_generic_raw_meta_diffs_selected_expanded_recollapsed() {
    let raw_return = "Success. Updated the following files:\nA /repo/src/c.ts\nM /repo/src/a.ts\nM /repo/src/b.ts";
    let mut model = PresentationModel::new();
    model.set_display_preset(Some("debug"));
    model.set_display_items(&preset_items("debug"));
    model.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({
            "callId": "call_patch_real",
            "name": "apply_patch",
            "cwd": "/repo",
            "arguments": "{\"input\":\"*** Begin Patch\\n*** Update File: src/a.ts\\n@@\\n-export const alpha = 1;\\n+export const ALPHA = 1;\\n*** Update File: src/b.ts\\n@@\\n-export const beta = 2;\\n+export const BETA = 2;\\n*** Add File: src/c.ts\\n+export const c = 3;\\n*** End Patch\"}",
            "view": {"card": "generic", "title": "apply_patch"}
        }),
    ));
    model.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({
            "callId": "call_patch_real",
            "name": "apply_patch",
            "isError": false,
            "view": {
                "card": "generic",
                "title": "apply_patch",
                "content": [{"type": "text", "text": raw_return}]
            },
            "rawContent": [{"type": "text", "text": raw_return}],
            "rawMeta": {
                "diffs": [
                    {
                        "path": "/repo/src/a.ts",
                        "oldText": "export const alpha = 1;\n",
                        "newText": "export const ALPHA = 1;\n"
                    },
                    {
                        "path": "/repo/src/b.ts",
                        "oldText": "export const beta = 2;\n",
                        "newText": "export const BETA = 2;\n"
                    },
                    {
                        "path": "/repo/src/c.ts",
                        "oldText": "",
                        "newText": "export const c = 3;\n"
                    }
                ]
            }
        }),
    ));

    let standalone_line_count = |text: &str, needle: &str| {
        text.lines()
            .filter(|line| {
                line.trim_start_matches(|c: char| {
                    c.is_whitespace() || matches!(c, '▎' | '└' | '│' | '├')
                })
                .trim_end()
                    == needle
            })
            .count()
    };
    let five_diff_lines = [
        "-export const alpha = 1;",
        "+export const ALPHA = 1;",
        "-export const beta = 2;",
        "+export const BETA = 2;",
        "+export const c = 3;",
    ];

    let assert_state = |label: &str, out: &str| {
        assert_eq!(
            out.matches("M  src/a.ts").count(),
            1,
            "{label}: M src/a.ts must appear once: {out}"
        );
        assert_eq!(
            out.matches("M  src/b.ts").count(),
            1,
            "{label}: M src/b.ts must appear once: {out}"
        );
        assert_eq!(
            out.matches("A  src/c.ts").count(),
            1,
            "{label}: A src/c.ts must appear once: {out}"
        );
        for diff_line in five_diff_lines {
            assert_eq!(
                standalone_line_count(out, diff_line),
                1,
                "{label}: standalone diff line `{diff_line}` must appear once: {out}"
            );
        }
        // Verify arguments section separately from diff and raw return.
        assert!(
            out.lines().any(|l| l.trim_start().starts_with("参数"))
                && out.contains("{\"input\":\"*** Begin Patch")
                && out.contains("*** End Patch\"}"),
            "{label}: full raw arguments must be visible under 参数: {out}"
        );
        // Verify raw return section separately without duplication.
        assert!(
            out.lines().any(|l| l.trim_start().starts_with("返回")),
            "{label}: 返回 section must be visible: {out}"
        );
        assert_eq!(
            out.matches("Success. Updated the following files:").count(),
            1,
            "{label}: raw return header must appear once without duplication: {out}"
        );
        assert_eq!(
            out.matches("A /repo/src/c.ts").count(),
            1,
            "{label}: raw return A /repo/src/c.ts must appear once: {out}"
        );
        assert_eq!(
            out.matches("M /repo/src/a.ts").count(),
            1,
            "{label}: raw return M /repo/src/a.ts must appear once: {out}"
        );
        assert_eq!(
            out.matches("M /repo/src/b.ts").count(),
            1,
            "{label}: raw return M /repo/src/b.ts must appear once: {out}"
        );
    };

    // 1. Selected (collapsed).
    model.jump_end();
    let selected = render_text(&mut model, 120, 40);
    assert_state("selected", &selected);

    // 2. Expanded (Right).
    model.set_selected_fold(false);
    let expanded = render_text(&mut model, 120, 40);
    assert_state("expanded", &expanded);

    // 3. Re-collapsed (Left).
    model.set_selected_fold(true);
    let recollapsed = render_text(&mut model, 120, 40);
    assert_state("recollapsed", &recollapsed);

    // 4. Reopened (Right again).
    model.set_selected_fold(false);
    let reopened = render_text(&mut model, 120, 40);
    assert_state("reopened", &reopened);

    // 5. Reader (Enter) preserves M/M/A, all 5 diff lines, full arguments, and raw return.
    model.open_viewer();
    let viewer = model
        .viewer_lines(120, 80)
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(
        viewer.matches("M  src/a.ts").count(),
        1,
        "reader: M src/a.ts must appear once: {viewer}"
    );
    assert_eq!(
        viewer.matches("M  src/b.ts").count(),
        1,
        "reader: M src/b.ts must appear once: {viewer}"
    );
    assert_eq!(
        viewer.matches("A  src/c.ts").count(),
        1,
        "reader: A src/c.ts must appear once: {viewer}"
    );
    for diff_line in five_diff_lines {
        assert_eq!(
            standalone_line_count(&viewer, diff_line),
            1,
            "reader: standalone diff line `{diff_line}` must appear once: {viewer}"
        );
    }
    assert!(
        viewer.contains("*** Begin Patch") && viewer.contains("*** End Patch"),
        "reader must preserve full raw arguments: {viewer}"
    );
    assert_eq!(
        viewer
            .matches("Success. Updated the following files:")
            .count(),
        1,
        "reader must keep raw return once: {viewer}"
    );

    // 6. Returning from reader (Esc) restores timeline intact.
    model.close_viewer();
    let returned = render_text(&mut model, 120, 40);
    assert_state("returned", &returned);

    // 7. Copy and narrow viewport remain intact.
    let copied = model.copy_text().unwrap_or_default();
    assert!(
        copied.contains("Success. Updated the following files:") && !copied.contains('▎'),
        "copy_text must preserve source return without rail chrome: {copied}"
    );
    let extract_return_lines = |rendered: &str| -> Vec<String> {
        let mut in_return = false;
        let mut lines = Vec::new();
        for raw in rendered.lines() {
            let stripped = raw.trim_start_matches([' ', '▎', '┃', '│']);
            if !in_return {
                if stripped == "返回" {
                    in_return = true;
                } else if let Some(rest) = stripped.strip_prefix("返回  ") {
                    lines.push(rest.to_string());
                    break;
                }
            } else {
                if stripped.is_empty() {
                    break;
                }
                lines.push(stripped.to_string());
            }
        }
        lines
    };
    let narrow = render_text(&mut model, 40, 60);
    let narrow_return_lines = extract_return_lines(&narrow);
    assert_eq!(
        narrow_return_lines.concat(),
        "Success. Updated the following files:A /repo/src/c.tsM /repo/src/a.tsM /repo/src/b.ts",
        "narrow viewport return section must preserve complete raw return and exact order across soft wraps: {narrow}"
    );
    assert!(
        narrow.contains("src/a.ts") && narrow.contains("src/b.ts") && narrow.contains("src/c.ts"),
        "narrow viewport must preserve all files: {narrow}"
    );

    // 7b. Short return stays complete at 40 cols without ellipsis; long path return
    // explicitly ellipsizes inline at 40 cols and stays readable in full via Enter.
    let mut short_debug = PresentationModel::new();
    short_debug.set_display_preset(Some("debug"));
    short_debug.set_display_items(&preset_items("debug"));
    short_debug.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "sh1", "name": "custom_tool", "view": {"card": "generic", "title": "custom_tool"}}),
    ));
    short_debug.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({
            "callId": "sh1",
            "name": "custom_tool",
            "isError": false,
            "view": {"card": "generic", "title": "custom_tool"},
            "rawContent": [{"type": "text", "text": "OK: src/a.rs"}]
        }),
    ));
    short_debug.jump_end();
    short_debug.set_selected_fold(false);
    let short_narrow = render_text(&mut short_debug, 40, 24);
    assert_eq!(
        extract_return_lines(&short_narrow),
        vec!["OK: src/a.rs".to_string()],
        "short return must stay complete at 40 cols: {short_narrow}"
    );
    assert!(
        !short_narrow.contains('…') && !short_narrow.contains("行更多"),
        "short return must not ellipsize: {short_narrow}"
    );

    let long_path = format!(
        "/workspace/{}FINAL_TAIL_FILE.rs",
        "deeply_nested_segment/".repeat(24)
    );
    let mut long_debug = PresentationModel::new();
    long_debug.set_display_preset(Some("debug"));
    long_debug.set_display_items(&preset_items("debug"));
    long_debug.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "lg1", "name": "custom_tool", "view": {"card": "generic", "title": "custom_tool"}}),
    ));
    long_debug.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({
            "callId": "lg1",
            "name": "custom_tool",
            "isError": false,
            "view": {
                "card": "generic",
                "title": "custom_tool",
                "content": [{"type": "text", "text": long_path}]
            },
            "rawContent": [{"type": "text", "text": long_path}]
        }),
    ));
    long_debug.jump_end();
    long_debug.set_selected_fold(false);
    let long_narrow = render_text(&mut long_debug, 40, 40);
    let long_return_joined = extract_return_lines(&long_narrow).concat();
    assert!(
        long_return_joined.contains('…') && long_return_joined.contains("Enter"),
        "long path return must show explicit omission hint at 40 cols: {long_narrow}"
    );
    assert!(
        !long_return_joined.contains("FINAL_TAIL_FILE.rs"),
        "long path return tail must be omitted inline when exceeding preview budget: {long_narrow}"
    );
    long_debug.open_viewer();
    let long_viewer = long_debug
        .viewer_lines(120, 80)
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    let long_viewer_compact: String = long_viewer
        .lines()
        .map(|l| l.trim_start_matches([' ', '▎', '┃', '│']))
        .collect();
    assert!(
        long_viewer_compact.contains(&long_path),
        "Enter reader must display full long path without truncation: {long_viewer}"
    );
    long_debug.close_viewer();
    assert!(
        long_debug
            .copy_text()
            .unwrap_or_default()
            .contains(&long_path),
        "copy_text must preserve full long path"
    );

    // 8. Non-Debug (verbose) and search cards remain intact when expanded.
    let mut non_debug = PresentationModel::new();
    non_debug.set_display_preset(Some("verbose"));
    non_debug.set_display_items(&preset_items("verbose"));
    non_debug.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "nd1", "name": "custom_tool", "view": {"card": "generic", "title": "custom_tool"}}),
    ));
    non_debug.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({
            "callId": "nd1",
            "name": "custom_tool",
            "isError": false,
            "view": {
                "card": "generic",
                "title": "custom_tool",
                "content": [{"type": "text", "text": "VERBOSE_BODY"}]
            },
            "rawContent": [{"type": "text", "text": "VERBOSE_BODY"}]
        }),
    ));
    non_debug.jump_end();
    non_debug.set_selected_fold(false);
    let non_debug_out = render_text(&mut non_debug, 100, 20);
    assert_eq!(
        non_debug_out.matches("VERBOSE_BODY").count(),
        1,
        "non-Debug expanded generic card must still show body once: {non_debug_out}"
    );

    let mut search_debug = PresentationModel::new();
    search_debug.set_display_preset(Some("debug"));
    search_debug.set_display_items(&preset_items("debug"));
    search_debug.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "s1", "name": "grep", "view": {"card": "search", "title": "grep foo"}}),
    ));
    search_debug.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({
            "callId": "s1",
            "name": "grep",
            "isError": false,
            "view": {
                "card": "search",
                "title": "grep foo",
                "files": [
                    {
                        "path": "src/lib.rs",
                        "matches": [{"lineNumber": 12, "line": "SEARCH_HIT_LINE"}]
                    }
                ],
                "total": 1
            },
            "rawContent": [{"type": "text", "text": "RAW_SEARCH_RETURN"}]
        }),
    ));
    search_debug.jump_end();
    search_debug.set_selected_fold(false);
    let search_out = render_text(&mut search_debug, 120, 24);
    assert!(
        search_out.contains("SEARCH_HIT_LINE") && search_out.contains("RAW_SEARCH_RETURN"),
        "Debug expanded search card must keep matches and raw return: {search_out}"
    );
}

#[test]
fn debug_mixed_raw_blocks_dedup_preview_and_keep_internal_repetition() {
    let make_debug = || {
        let mut model = PresentationModel::new();
        model.set_display_preset(Some("debug"));
        model.set_display_items(&preset_items("debug"));
        model
    };

    // 1. view.content overlaps text block in mixed rawContent array: no duplicate UNIQUE when expanded.
    let mut mixed = make_debug();
    mixed.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "mx1", "name": "custom_tool", "view": {"card": "generic", "title": "custom_tool"}}),
    ));
    mixed.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({
            "callId": "mx1",
            "name": "custom_tool",
            "isError": false,
            "view": {
                "card": "generic",
                "title": "custom_tool",
                "content": [{"type": "text", "text": "UNIQUE"}]
            },
            "rawContent": [
                {"type": "text", "text": "UNIQUE"},
                {"type": "json", "data": "SECOND"}
            ]
        }),
    ));
    mixed.jump_end();
    let collapsed = render_text(&mut mixed, 120, 24);
    assert_eq!(collapsed.matches("UNIQUE").count(), 1, "{collapsed}");
    assert_eq!(collapsed.matches("SECOND").count(), 1, "{collapsed}");
    mixed.set_selected_fold(false);
    let expanded = render_text(&mut mixed, 120, 24);
    assert_eq!(
        expanded.matches("UNIQUE").count(),
        1,
        "expanded mixed raw must deduplicate preview UNIQUE against text block: {expanded}"
    );
    assert_eq!(
        expanded.matches("SECOND").count(),
        1,
        "expanded mixed raw must keep non-text block SECOND: {expanded}"
    );
    assert!(
        expanded.find("UNIQUE") < expanded.find("SECOND"),
        "mixed raw must preserve original block order: {expanded}"
    );

    // 2. Genuinely distinct summary is preserved alongside mixed rawContent.
    let mut distinct = make_debug();
    distinct.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "mx2", "name": "custom_tool", "view": {"card": "generic", "title": "custom_tool"}}),
    ));
    distinct.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({
            "callId": "mx2",
            "name": "custom_tool",
            "isError": false,
            "view": {
                "card": "generic",
                "title": "custom_tool",
                "content": [{"type": "text", "text": "DISTINCT_SUMMARY"}]
            },
            "rawContent": [
                {"type": "text", "text": "UNIQUE"},
                {"type": "json", "data": "SECOND"}
            ]
        }),
    ));
    distinct.jump_end();
    distinct.set_selected_fold(false);
    let distinct_out = render_text(&mut distinct, 120, 24);
    assert_eq!(
        distinct_out.matches("DISTINCT_SUMMARY").count(),
        1,
        "genuinely different summary must stay visible when expanded: {distinct_out}"
    );
    assert_eq!(distinct_out.matches("UNIQUE").count(), 1, "{distinct_out}");
    assert_eq!(distinct_out.matches("SECOND").count(), 1, "{distinct_out}");

    // 3. Legitimate repetition inside rawContent itself is preserved.
    let mut legit_dup = make_debug();
    legit_dup.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "mx3", "name": "custom_tool", "view": {"card": "generic", "title": "custom_tool"}}),
    ));
    legit_dup.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({
            "callId": "mx3",
            "name": "custom_tool",
            "isError": false,
            "view": {
                "card": "generic",
                "title": "custom_tool",
                "content": [{"type": "text", "text": "LEGIT_DUP"}]
            },
            "rawContent": [
                {"type": "text", "text": "LEGIT_DUP"},
                {"type": "text", "text": "LEGIT_DUP"}
            ]
        }),
    ));
    legit_dup.jump_end();
    let dup_collapsed = render_text(&mut legit_dup, 120, 24);
    assert_eq!(
        dup_collapsed.matches("LEGIT_DUP").count(),
        2,
        "collapsed view must keep both repeated raw blocks: {dup_collapsed}"
    );
    legit_dup.set_selected_fold(false);
    let dup_expanded = render_text(&mut legit_dup, 120, 24);
    assert_eq!(
        dup_expanded.matches("LEGIT_DUP").count(),
        2,
        "expanded view must suppress preview duplicate while keeping both raw blocks: {dup_expanded}"
    );
}

#[test]
fn apply_patch_mixed_cards_keep_independent_results_at_36_columns() {
    let apply_diff_patch = |model: &mut PresentationModel, seq: u32, call_id: &str| {
        model.apply(&ev(
            seq,
            kind::TOOL_CALL,
            json!({"callId": call_id, "name": "apply_patch", "view": {"card": "diff", "title": "apply_patch"}}),
        ));
        model.apply(&ev(
            seq + 1,
            kind::TOOL_RESULT,
            json!({
                "callId": call_id,
                "name": "apply_patch",
                "rawContent":"Success. Updated the following files:\nM src/a.ts",
                "isError": false,
                "view": {
                    "card": "diff",
                    "title": "apply_patch",
                    "diffs": [{"path": "src/a.ts", "oldText": "a\n", "newText": "A\n"}]
                }
            }),
        ));
    };
    let apply_generic_patch = |model: &mut PresentationModel, seq: u32, call_id: &str| {
        model.apply(&ev(
            seq,
            kind::TOOL_CALL,
            json!({"callId": call_id, "name": "apply_patch", "view": {"card": "generic", "title": "apply_patch"}}),
        ));
        model.apply(&ev(
            seq + 1,
            kind::TOOL_RESULT,
            json!({
                "callId": call_id,
                "name": "apply_patch",
                "isError": false,
                "view": {"card": "generic", "title": "apply_patch"}
            }),
        ));
    };

    for diff_first in [true, false] {
        let mut model = PresentationModel::new();
        model.set_display_preset(Some("verbose"));
        model.set_display_items(&preset_items("verbose"));
        if diff_first {
            apply_diff_patch(&mut model, 1, "p1");
            apply_generic_patch(&mut model, 3, "p2");
        } else {
            apply_generic_patch(&mut model, 1, "p1");
            apply_diff_patch(&mut model, 3, "p2");
        }
        let out = render_text(&mut model, 120, 20);
        assert!(
            out.matches("已改").count() == 1
                && out.matches("✓ 成功").count() == 1
                && out.contains("src/a.ts"),
            "{out}"
        );
        assert!(
            !out.contains("apply_patch"),
            "diff_first={diff_first}: missing-evidence member must not leak tool name into path list: {out}"
        );
    }

    // 2. Genuinely different operations (edit vs apply_patch vs read) must NOT merge in verbose.
    let mut sep_model = PresentationModel::new();
    sep_model.set_display_preset(Some("verbose"));
    sep_model.set_display_items(&preset_items("verbose"));
    sep_model.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "e1", "name": "edit", "view": {"card": "diff", "title": "edit"}}),
    ));
    sep_model.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({
            "callId": "e1",
            "name": "edit",
            "isError": false,
            "view": {
                "card": "diff",
                "title": "edit",
                "diffs": [{"path": "src/e.ts", "oldText": "x\n", "newText": "y\n"}]
            }
        }),
    ));
    apply_diff_patch(&mut sep_model, 3, "p1");
    sep_model.apply(&ev(
        5,
        kind::TOOL_CALL,
        json!({"callId": "r1", "name": "read", "view": {"card": "read", "path": "src/r.ts"}}),
    ));
    sep_model.apply(&ev(
        6,
        kind::TOOL_RESULT,
        json!({"callId": "r1", "name": "read", "isError": false, "view": {"card": "read", "path": "src/r.ts", "totalLines": 5}}),
    ));
    let sep_out = render_text(&mut sep_model, 120, 20);
    assert!(
        !sep_out.contains("× 2") && !sep_out.contains("× 3"),
        "distinct edit / apply_patch / read operations must stay separate in verbose: {sep_out}"
    );
    assert!(
        sep_out.contains("src/e.ts")
            && sep_out.contains("src/a.ts")
            && sep_out.contains("src/r.ts"),
        "all three distinct operations must remain visible: {sep_out}"
    );

    for preset in ["default", "verbose"] {
        let mut narrow = PresentationModel::new();
        narrow.set_display_preset(Some(preset));
        narrow.set_display_items(&preset_items(preset));
        narrow.apply(&ev(
            1,
            kind::TOOL_CALL,
            json!({"callId": "c1", "name": "apply_patch", "view": {"card": "diff", "title": "apply_patch"}}),
        ));
        narrow.apply(&ev(
            2,
            kind::TOOL_RESULT,
            json!({
                "callId": "c1",
                "name": "apply_patch",
                "isError": false,
                "view": {
                    "card": "diff",
                    "title": "apply_patch",
                    "diffs": [
                        {"path": "a.ts", "oldText": "a\n", "newText": "A\n"},
                        {"path": "a.ts", "oldText": "b\n", "newText": "B\n"}
                    ]
                }
            }),
        ));
        apply_generic_patch(&mut narrow, 3, "c2");
        let out36 = render_text(&mut narrow, 36, 20);
        assert_eq!(out36.matches("✓ 成功").count(), 2, "{out36}");
        assert!(
            !out36.contains("冲突") && !out36.contains("已改"),
            "{out36}"
        );
    }
}

#[test]
fn debug_counterexamples_generic_fallback_patch_no_view_terminal_none_search_empty() {
    let make_model = |preset: &str| {
        let mut model = PresentationModel::new();
        model.set_display_preset(Some(preset));
        model.set_display_items(&preset_items(preset));
        model
    };
    let standalone_line_count = |text: &str, needle: &str| {
        text.lines()
            .filter(|line| {
                line.trim_start_matches(|c: char| {
                    c.is_whitespace() || matches!(c, '▎' | '└' | '│' | '├')
                })
                .trim_end()
                    == needle
            })
            .count()
    };

    // 1. generic fallback: text + json (`UNIQUE\n[json]`) deduplicated when expanded.
    let mut gen_json = make_model("debug");
    gen_json.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "gj1", "name": "custom_tool", "view": {"card": "generic", "title": "custom_tool"}}),
    ));
    gen_json.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({
            "callId": "gj1",
            "name": "custom_tool",
            "isError": false,
            "view": {
                "card": "generic",
                "title": "custom_tool",
                "content": [{"type": "text", "text": "UNIQUE\n[json]"}]
            },
            "rawContent": [
                {"type": "text", "text": "UNIQUE"},
                {"type": "json", "data": "SECOND"}
            ]
        }),
    ));
    gen_json.jump_end();
    let gj_collapsed = render_text(&mut gen_json, 120, 24);
    assert_eq!(gj_collapsed.matches("UNIQUE").count(), 1, "{gj_collapsed}");
    assert_eq!(gj_collapsed.matches("SECOND").count(), 1, "{gj_collapsed}");
    gen_json.set_selected_fold(false);
    let gj_expanded = render_text(&mut gen_json, 120, 24);
    assert_eq!(
        gj_expanded.matches("UNIQUE").count(),
        1,
        "generic text+json fallback must not duplicate UNIQUE when expanded: {gj_expanded}"
    );
    assert_eq!(gj_expanded.matches("SECOND").count(), 1, "{gj_expanded}");
    assert!(
        !gj_expanded.contains("[json]"),
        "generic text+json fallback placeholder must be suppressed when rawContent covers it: {gj_expanded}"
    );

    // 2. generic fallback: text + image (`view.text: UNIQUE\n[image]`) deduplicated when expanded.
    let mut gen_img = make_model("debug");
    gen_img.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "gi1", "name": "custom_tool", "view": {"card": "generic", "title": "custom_tool"}}),
    ));
    gen_img.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({
            "callId": "gi1",
            "name": "custom_tool",
            "isError": false,
            "view": {
                "card": "generic",
                "title": "custom_tool",
                "text": "UNIQUE\n[image]"
            },
            "rawContent": [
                {"type": "text", "text": "UNIQUE"},
                {"type": "image", "mimeType": "image/png"}
            ]
        }),
    ));
    gen_img.jump_end();
    let gi_collapsed = render_text(&mut gen_img, 120, 24);
    assert_eq!(gi_collapsed.matches("UNIQUE").count(), 1, "{gi_collapsed}");
    assert_eq!(
        gi_collapsed.matches("image/png").count(),
        1,
        "{gi_collapsed}"
    );
    gen_img.set_selected_fold(false);
    let gi_expanded = render_text(&mut gen_img, 120, 24);
    assert_eq!(
        gi_expanded.matches("UNIQUE").count(),
        1,
        "generic text+image fallback must not duplicate UNIQUE when expanded: {gi_expanded}"
    );
    assert_eq!(gi_expanded.matches("image/png").count(), 1, "{gi_expanded}");
    assert!(
        !gi_expanded.contains("[image]"),
        "generic text+image fallback placeholder must be suppressed when rawContent covers it: {gi_expanded}"
    );

    // 3. Unknown status (`isError` omitted) + distinct summary stays intact.
    let mut unknown_status = make_model("debug");
    unknown_status.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "unk1", "name": "custom_tool", "view": {"card": "generic", "title": "custom_tool"}}),
    ));
    unknown_status.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({
            "callId": "unk1",
            "name": "custom_tool",
            "view": {
                "card": "generic",
                "title": "custom_tool",
                "text": "DISTINCT_UNKNOWN_SUMMARY"
            },
            "rawContent": [{"type": "text", "text": "RAW_UNKNOWN_BODY"}]
        }),
    ));
    unknown_status.jump_end();
    unknown_status.set_selected_fold(false);
    let unk_out = render_text(&mut unknown_status, 120, 24);
    assert_eq!(
        unk_out.matches("DISTINCT_UNKNOWN_SUMMARY").count(),
        1,
        "{unk_out}"
    );
    assert_eq!(unk_out.matches("RAW_UNKNOWN_BODY").count(), 1, "{unk_out}");
    assert!(
        !unk_out.contains("✗") && !unk_out.contains("失败"),
        "unknown status (isError omitted) must not fabricate failure: {unk_out}"
    );

    // 4. patchNoView: apply_patch with view omitted keeps diff once and raw return once.
    let mut patch_no_view = make_model("debug");
    patch_no_view.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "pnv1", "name": "apply_patch", "cwd": "/repo"}),
    ));
    patch_no_view.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({
            "callId": "pnv1",
            "name": "apply_patch",
            "isError": false,
            "rawContent": [{"type": "text", "text": "SAMPLE"}],
            "rawMeta": {
                "diffs": [
                    {"path": "/repo/src/a.ts", "oldText": "old_line\n", "newText": "new_line\n"}
                ]
            }
        }),
    ));
    patch_no_view.jump_end();
    for (label, expand) in [("collapsed", false), ("expanded", true)] {
        if expand {
            patch_no_view.set_selected_fold(false);
        }
        let out = render_text(&mut patch_no_view, 120, 30);
        assert_eq!(
            out.matches("M  src/a.ts").count(),
            1,
            "patchNoView {label}: {out}"
        );
        assert_eq!(
            standalone_line_count(&out, "-old_line"),
            1,
            "patchNoView {label}: {out}"
        );
        assert_eq!(
            standalone_line_count(&out, "+new_line"),
            1,
            "patchNoView {label}: {out}"
        );
        assert_eq!(
            out.matches("SAMPLE").count(),
            1,
            "patchNoView {label}: {out}"
        );
    }

    // 5. patchTerminal: apply_patch with terminal view keeps terminal output AND diff once.
    let mut patch_terminal = make_model("debug");
    patch_terminal.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "pt1", "name": "apply_patch", "cwd": "/repo", "view": {"card": "terminal", "title": "apply_patch"}}),
    ));
    patch_terminal.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({
            "callId": "pt1",
            "name": "apply_patch",
            "isError": false,
            "view": {"card": "terminal", "title": "apply_patch", "output": "OK"},
            "rawContent": [{"type": "text", "text": "SAMPLE"}],
            "rawMeta": {
                "diffs": [
                    {"path": "/repo/src/a.ts", "oldText": "old_line\n", "newText": "new_line\n"}
                ]
            }
        }),
    ));
    patch_terminal.jump_end();
    let pt_collapsed = render_text(&mut patch_terminal, 120, 30);
    assert_eq!(
        pt_collapsed.matches("M  src/a.ts").count(),
        1,
        "patchTerminal collapsed: {pt_collapsed}"
    );
    assert_eq!(
        standalone_line_count(&pt_collapsed, "-old_line"),
        1,
        "patchTerminal collapsed: {pt_collapsed}"
    );
    assert_eq!(
        standalone_line_count(&pt_collapsed, "+new_line"),
        1,
        "patchTerminal collapsed: {pt_collapsed}"
    );
    assert_eq!(
        pt_collapsed.matches("SAMPLE").count(),
        1,
        "patchTerminal collapsed: {pt_collapsed}"
    );
    patch_terminal.set_selected_fold(false);
    let pt_expanded = render_text(&mut patch_terminal, 120, 30);
    assert_eq!(
        pt_expanded.matches("OK").count(),
        1,
        "patchTerminal expanded must keep terminal output: {pt_expanded}"
    );
    assert_eq!(
        pt_expanded.matches("M  src/a.ts").count(),
        1,
        "patchTerminal expanded must keep diff once: {pt_expanded}"
    );
    assert_eq!(
        standalone_line_count(&pt_expanded, "-old_line"),
        1,
        "patchTerminal expanded: {pt_expanded}"
    );
    assert_eq!(
        standalone_line_count(&pt_expanded, "+new_line"),
        1,
        "patchTerminal expanded: {pt_expanded}"
    );
    assert_eq!(
        pt_expanded.matches("SAMPLE").count(),
        1,
        "patchTerminal expanded: {pt_expanded}"
    );

    // 6. none: custom_tool with view omitted avoids duplicate SAMPLE in Debug and stays intact in verbose.
    let mut none_debug = make_model("debug");
    none_debug.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "n1", "name": "custom_tool"}),
    ));
    none_debug.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({
            "callId": "n1",
            "name": "custom_tool",
            "isError": false,
            "rawContent": [{"type": "text", "text": "SAMPLE"}]
        }),
    ));
    none_debug.jump_end();
    let n_collapsed = render_text(&mut none_debug, 120, 24);
    assert_eq!(
        n_collapsed.matches("SAMPLE").count(),
        1,
        "none debug collapsed: {n_collapsed}"
    );
    none_debug.set_selected_fold(false);
    let n_expanded = render_text(&mut none_debug, 120, 24);
    assert_eq!(
        n_expanded.matches("SAMPLE").count(),
        1,
        "none debug expanded: {n_expanded}"
    );

    let mut none_verbose = make_model("verbose");
    none_verbose.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "nv1", "name": "custom_tool"}),
    ));
    none_verbose.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({
            "callId": "nv1",
            "name": "custom_tool",
            "isError": false,
            "rawContent": [{"type": "text", "text": "SAMPLE"}]
        }),
    ));
    none_verbose.jump_end();
    none_verbose.set_selected_fold(false);
    let nv_expanded = render_text(&mut none_verbose, 120, 24);
    assert!(
        nv_expanded.contains("SAMPLE"),
        "none verbose expanded must keep fallback body: {nv_expanded}"
    );

    // 7. searchEmpty: search card without files/paths falling back to generic document must not duplicate SAMPLE.
    let mut search_empty = make_model("debug");
    search_empty.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "se1", "name": "grep", "view": {"card": "search", "title": "custom_tool"}}),
    ));
    search_empty.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({
            "callId": "se1",
            "name": "grep",
            "isError": false,
            "view": {
                "card": "search",
                "title": "custom_tool",
                "content": [{"type": "text", "text": "SAMPLE"}]
            },
            "rawContent": [{"type": "text", "text": "SAMPLE"}]
        }),
    ));
    search_empty.jump_end();
    let se_collapsed = render_text(&mut search_empty, 120, 24);
    assert_eq!(
        se_collapsed.matches("SAMPLE").count(),
        1,
        "searchEmpty collapsed: {se_collapsed}"
    );
    search_empty.set_selected_fold(false);
    let se_expanded = render_text(&mut search_empty, 120, 24);
    assert_eq!(
        se_expanded.matches("SAMPLE").count(),
        1,
        "searchEmpty expanded must deduplicate fallback document against rawContent: {se_expanded}"
    );
}

#[test]
fn debug_no_return_envelope_is_never_rendered_as_return_and_keeps_copy() {
    let make_model = |preset: &str| {
        let mut model = PresentationModel::new();
        model.set_display_preset(Some(preset));
        model.set_display_items(&preset_items(preset));
        model
    };

    // extra.log case 5: tool_result with only protocol envelope {name, callId, isError},
    // no view and no rawContent.
    let mut debug_model = make_model("debug");
    debug_model.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "q", "name": "none"}),
    ));
    debug_model.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({"callId": "q", "name": "none", "isError": false}),
    ));
    debug_model.jump_end();
    for (label, expand) in [("collapsed", false), ("expanded", true)] {
        if expand {
            debug_model.set_selected_fold(false);
        }
        let out = render_text(&mut debug_model, 120, 24);
        assert!(
            !out.contains("返回"),
            "no-return envelope must not fabricate 返回 ({label}): {out}"
        );
        assert!(
            !out.contains("\"callId\"")
                && !out.contains("\"isError\"")
                && !out.contains("\"name\""),
            "no-return envelope JSON must not be rendered ({label}): {out}"
        );
        assert!(
            out.contains("标识") && out.contains("q"),
            "debug trace/id metadata must remain intact ({label}): {out}"
        );
    }
    let copied = debug_model.copy_text().unwrap_or_default();
    assert!(
        copied.contains("\"callId\": \"q\"")
            && copied.contains("\"isError\": false")
            && copied.contains("\"name\": \"none\""),
        "quick-copy semantics must remain unchanged: {copied}"
    );

    let mut verbose_model = make_model("verbose");
    verbose_model.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "q", "name": "none"}),
    ));
    verbose_model.apply(&ev(
        2,
        kind::TOOL_RESULT,
        json!({"callId": "q", "name": "none", "isError": false}),
    ));
    verbose_model.jump_end();
    verbose_model.set_selected_fold(false);
    let verbose_out = render_text(&mut verbose_model, 120, 24);
    assert!(
        !verbose_out.contains("\"callId\"")
            && !verbose_out.contains("\"isError\"")
            && !verbose_out.contains("\"name\""),
        "verbose expanded no-return envelope must not render protocol JSON: {verbose_out}"
    );
    assert!(
        verbose_model
            .copy_text()
            .unwrap_or_default()
            .contains("\"callId\": \"q\""),
        "verbose quick-copy semantics must remain unchanged"
    );
}

#[test]
fn timeline_tree_companion_rejects_boundary_name_and_ambiguity_counterexamples() {
    let mut def_items = preset_items("default");
    def_items.insert("contextInjection".into(), false);
    def_items.insert("unknownFallback".into(), false);

    let make_tree_ev = |seq: u32, payload: serde_json::Value| {
        let mut e = ev(seq, "plugin:timeline/tree", payload);
        e.display = Some(crate::dto::DisplayHint {
            item: Some("unknownFallback".into()),
            label: Some("Unknown event · plugin:timeline/tree".into()),
            body: Some("{}".into()),
            raw: None,
            node: None,
            title: None,
        });
        e
    };

    // 1. Boundary counterexamples: cross-turn, cross-step, turn/step coordinate
    //    conflict, and epoch bump (e.g., retry between call and companion) must break grouping.
    for case in [
        "cross_turn",
        "cross_step",
        "turn_conflict",
        "step_conflict",
        "epoch_bump",
    ] {
        let mut model = PresentationModel::new();
        model.set_display_preset(Some("default"));
        model.set_display_items(&def_items);
        model.apply(&ev(1, kind::TURN, json!({"turn": 1, "boundary": "start"})));
        model.apply(&ev(
            2,
            kind::TOOL_CALL,
            json!({"callId": "c1", "name": "timeline_tasks", "turn": 1, "step": 1, "view": {"card": "generic", "title": "timeline_tasks"}}),
        ));
        match case {
            "cross_turn" => {
                model.apply(&ev(
                    3,
                    kind::TURN,
                    json!({"turn": 1, "boundary": "end", "reason": {"kind": "completed"}}),
                ));
                model.apply(&ev(4, kind::TURN, json!({"turn": 2, "boundary": "start"})));
                model.apply(&make_tree_ev(5, json!({"version": 1, "callId": "c1"})));
            }
            "cross_step" => {
                model.apply(&ev(
                    3,
                    kind::STEP,
                    json!({"turn": 1, "step": 2, "boundary": "start"}),
                ));
                model.apply(&make_tree_ev(
                    4,
                    json!({"version": 1, "callId": "c1", "turn": 1, "step": 2}),
                ));
            }
            "turn_conflict" => {
                model.apply(&make_tree_ev(
                    3,
                    json!({"version": 1, "callId": "c1", "turn": 2, "step": 1}),
                ));
            }
            "step_conflict" => {
                model.apply(&make_tree_ev(
                    3,
                    json!({"version": 1, "callId": "c1", "turn": 1, "step": 2}),
                ));
            }
            "epoch_bump" => {
                model.apply(&ev(
                    3,
                    kind::APPROVAL_DECIDED,
                    json!({"outcome":"rejected"}),
                ));
                model.apply(&make_tree_ev(
                    4,
                    json!({"version": 1, "callId": "c1", "turn": 1, "step": 1}),
                ));
            }
            _ => unreachable!(),
        }
        model.apply(&ev(
            10,
            kind::TOOL_RESULT,
            json!({
                "callId": "c1",
                "name": "timeline_tasks",
                "turn": 1,
                "step": 1,
                "isError": false,
                "view": {"card": "generic", "title": "timeline_tasks"},
                "rawContent": [{"type": "text", "text": "{\"progress\":{\"status\":\"active\",\"progress\":0.5}}"}]
            }),
        ));
        model.apply(&ev(
            11,
            kind::TOOL_CALL,
            json!({"callId": "c2", "name": "timeline_tasks", "turn": 1, "step": 1, "view": {"card": "generic", "title": "timeline_tasks"}}),
        ));
        model.apply(&ev(
            12,
            kind::TOOL_RESULT,
            json!({
                "callId": "c2",
                "name": "timeline_tasks",
                "turn": 1,
                "step": 1,
                "isError": false,
                "view": {"card": "generic", "title": "timeline_tasks"},
                "rawContent": [{"type": "text", "text": "{\"progress\":{\"status\":\"active\",\"progress\":0.5}}"}]
            }),
        ));
        assert!(
            model
                .entries
                .iter()
                .all(|e| !e.group_header || e.group_count <= 1),
            "boundary counterexample `{case}` must break tool grouping"
        );
    }

    // 2. Names counterexamples: whitespace-padded callId, read-only timeline tools
    //    (timeline_read / timeline_pull), and spoofed prefix `timeline_custom`.
    for (label, tool_name, companion_cid) in [
        ("trimmed_call_id", "timeline_tasks", " c1 "),
        ("read_only_timeline_read", "timeline_read", "c1"),
        ("read_only_timeline_pull", "timeline_pull", "c1"),
        ("spoofed_prefix", "timeline_custom", "c1"),
    ] {
        let mut model = PresentationModel::new();
        model.set_display_preset(Some("default"));
        model.set_display_items(&def_items);
        model.apply(&ev(1, kind::TURN, json!({"turn": 1, "boundary": "start"})));
        model.apply(&ev(
            2,
            kind::TOOL_CALL,
            json!({"callId": "c1", "name": tool_name, "turn": 1, "step": 1, "view": {"card": "generic", "title": tool_name}}),
        ));
        model.apply(&make_tree_ev(
            3,
            json!({"version": 1, "callId": companion_cid, "turn": 1, "step": 1}),
        ));
        model.apply(&ev(
            4,
            kind::TOOL_RESULT,
            json!({
                "callId": "c1",
                "name": tool_name,
                "turn": 1,
                "step": 1,
                "isError": false,
                "view": {"card": "generic", "title": tool_name}
            }),
        ));
        model.apply(&ev(
            5,
            kind::TOOL_CALL,
            json!({"callId": "c2", "name": tool_name, "turn": 1, "step": 1, "view": {"card": "generic", "title": tool_name}}),
        ));
        model.apply(&ev(
            6,
            kind::TOOL_RESULT,
            json!({
                "callId": "c2",
                "name": tool_name,
                "turn": 1,
                "step": 1,
                "isError": false,
                "view": {"card": "generic", "title": tool_name}
            }),
        ));
        assert!(
            model
                .entries
                .iter()
                .all(|e| !e.group_header || e.group_count <= 1),
            "names counterexample `{label}` must not bridge plugin:timeline/tree"
        );
    }

    // Spoofed prefix `timeline_custom` must NOT be classified as a plan tool.
    let mut spoof_plan = PresentationModel::new();
    spoof_plan.set_display_preset(Some("default"));
    spoof_plan.set_display_items(&def_items);
    for (sc, sr, cid) in [(1, 2, "s1"), (3, 4, "s2")] {
        spoof_plan.apply(&ev(
            sc,
            kind::TOOL_CALL,
            json!({"callId": cid, "name": "timeline_custom", "view": {"card": "generic", "title": "timeline_custom"}}),
        ));
        spoof_plan.apply(&ev(
            sr,
            kind::TOOL_RESULT,
            json!({"callId": cid, "name": "timeline_custom", "isError": false, "view": {"card": "generic", "title": "timeline_custom"}}),
        ));
    }
    let spoof_out = render_text(&mut spoof_plan, 100, 12);
    assert!(
        spoof_out.contains("工具 × 2") && !spoof_out.contains("计划操作"),
        "spoofed `timeline_custom` must not be classified as plan ops: {spoof_out}"
    );

    // 3. Ambiguity counterexample: two simultaneous unsettled timeline_tasks calls
    //    sharing `callId` must reject the companion event instead of guessing via `any`.
    let mut ambig = PresentationModel::new();
    ambig.set_display_preset(Some("default"));
    ambig.set_display_items(&def_items);
    ambig.apply(&ev(1, kind::TURN, json!({"turn": 1, "boundary": "start"})));
    ambig.apply(&ev(
        2,
        kind::TOOL_CALL,
        json!({"callId": "dup", "name": "timeline_tasks", "turn": 1, "step": 1, "view": {"card": "generic", "title": "timeline_tasks"}}),
    ));
    ambig.apply(&ev(
        3,
        kind::TOOL_CALL,
        json!({"callId": "dup", "name": "timeline_tasks", "turn": 1, "step": 1, "view": {"card": "generic", "title": "timeline_tasks"}}),
    ));
    ambig.apply(&make_tree_ev(4, json!({"version": 1, "callId": "dup"})));
    assert!(
        ambig
            .nodes()
            .iter()
            .filter(|n| n.display_item.as_deref() == Some("unknownFallback"))
            .all(|n| !n.timeline_companion),
        "ambiguous duplicate unsettled callId must not mark companion as paired"
    );

    // 4. Positive missing-coordinates control: unique unsettled compatible candidate succeeds.
    let mut unique_missing = PresentationModel::new();
    unique_missing.set_display_preset(Some("default"));
    unique_missing.set_display_items(&def_items);
    unique_missing.apply(&ev(1, kind::TURN, json!({"turn": 1, "boundary": "start"})));
    unique_missing.apply(&ev(
        2,
        kind::TOOL_CALL,
        json!({"callId": "u1", "name": "timeline_tree", "turn": 1, "step": 1, "view": {"card": "generic", "title": "timeline_tree"}}),
    ));
    unique_missing.apply(&make_tree_ev(3, json!({"version": 1, "callId": "u1"})));
    unique_missing.apply(&ev(
        4,
        kind::TOOL_RESULT,
        json!({"callId": "u1", "name": "timeline_tree", "turn": 1, "step": 1, "isError": false, "view": {"card": "generic", "title": "timeline_tree"}}),
    ));
    unique_missing.apply(&ev(
        5,
        kind::TOOL_CALL,
        json!({"callId": "u2", "name": "timeline_tasks", "turn": 1, "step": 1, "view": {"card": "generic", "title": "timeline_tasks"}}),
    ));
    unique_missing.apply(&ev(
        6,
        kind::TOOL_RESULT,
        json!({"callId": "u2", "name": "timeline_tasks", "turn": 1, "step": 1, "isError": false, "view": {"card": "generic", "title": "timeline_tasks"}}),
    ));
    let unique_out = render_text(&mut unique_missing, 100, 12);
    assert!(
        unique_out.contains("创建计划 × 1") && unique_out.contains("更新任务 × 1"),
        "missing coordinates with unique unsettled candidate should pair cleanly: {unique_out}"
    );
}

#[test]
fn drag_and_double_click_use_rendered_geometry_for_cjk_wrapped_decorations_and_symbols() {
    let mut gesture = Gesture::default();
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    use unicode_width::UnicodeWidthStr;

    let mouse = |kind, col: usize, row: usize| MouseEvent {
        kind,
        column: col as u16,
        row: row as u16,
        modifiers: KeyModifiers::NONE,
    };

    // 1. Forward & backward drag, CJK left/right half-cells, trailing English,
    //    decoration-only drag, and native symbol preservation (`✦ ` in body).
    let mut model = PresentationModel::new();
    model.set_display_preset(Some("default"));
    model.set_display_items(&preset_items("default"));
    model.apply(&ev(
        1,
        kind::USER_MESSAGE,
        json!({"content": "▎ 原文自带符号 alpha"}),
    ));
    model.apply(&ev(
        2,
        kind::ASSISTANT_MESSAGE,
        json!({"content": "✦ 中文前缀 hello_world 后续"}),
    ));
    model.set_timeline_rect(Some(Rect::new(0, 0, 80, 20)));
    let vp = model.viewport(80, 20);

    // Locate User row and Assistant row.
    let (user_row, user_text) = vp
        .rows
        .iter()
        .enumerate()
        .find_map(|(r, l)| {
            let s = l.to_string();
            s.contains("原文自带符号").then_some((r, s))
        })
        .expect("user row");
    let (asst_row, asst_text) = vp
        .rows
        .iter()
        .enumerate()
        .find_map(|(r, l)| {
            let s = l.to_string();
            s.contains("hello_world").then_some((r, s))
        })
        .expect("assistant row");

    // Dragging only in the decoration/focus-rail columns (0..=2 on final assistant:
    // col 0 gutter + col 1..=2 `✦ `) must NOT select decoration glyphs.
    gesture.mouse(
        &mut model,
        mouse(MouseEventKind::Down(MouseButton::Left), 0, asst_row),
    );
    model.viewport(80, 20);
    gesture.mouse(
        &mut model,
        mouse(MouseEventKind::Drag(MouseButton::Left), 2, asst_row),
    );
    gesture.mouse(
        &mut model,
        mouse(MouseEventKind::Up(MouseButton::Left), 2, asst_row),
    );
    assert_eq!(
        gesture.copied.as_ref(),
        None,
        "dragging strictly in decoration columns must not create a fragment selection"
    );

    // Native symbol preservation on User message (`▎ 原文`): dragging from col 0 into `原文`
    // clamps to content start (col 3) and preserves the literal `▎ ` inside user text.
    let user_orig_byte = user_text.find("原文").expect("原文 in user row");
    let user_orig_end_col = UnicodeWidthStr::width(&user_text[..user_orig_byte + "原文".len()]) - 1;
    gesture.mouse(
        &mut model,
        mouse(MouseEventKind::Down(MouseButton::Left), 0, user_row),
    );
    model.viewport(80, 20);
    gesture.mouse(
        &mut model,
        mouse(
            MouseEventKind::Drag(MouseButton::Left),
            user_orig_end_col,
            user_row,
        ),
    );
    gesture.mouse(
        &mut model,
        mouse(
            MouseEventKind::Up(MouseButton::Left),
            user_orig_end_col,
            user_row,
        ),
    );
    assert_eq!(
        gesture.copied.as_ref().map(|e| e.text.as_ref()),
        Some("▎ 原文"),
        "user native leading `▎ ` must be preserved without heuristic stripping"
    );

    // Native symbol preservation on final Assistant (`✦ 中文前缀`): body starts at col 3
    // (after gutter + decorative `✦ `), so dragging from col 3 to the right half-cell of `中`
    // selects `"✦ 中"`.
    let body_star_byte = asst_text.find("✦ 中文").expect("native star in assistant");
    let body_star_col = UnicodeWidthStr::width(&asst_text[..body_star_byte]);
    let zhong_byte = asst_text.find('中').expect("中");
    let zhong_left_col = UnicodeWidthStr::width(&asst_text[..zhong_byte]);
    let zhong_right_col = zhong_left_col + 1;

    // Forward drag ending on right half-cell of `中`.
    gesture.mouse(
        &mut model,
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            body_star_col,
            asst_row,
        ),
    );
    model.viewport(80, 20);
    gesture.mouse(
        &mut model,
        mouse(
            MouseEventKind::Drag(MouseButton::Left),
            zhong_right_col,
            asst_row,
        ),
    );
    gesture.mouse(
        &mut model,
        mouse(
            MouseEventKind::Up(MouseButton::Left),
            zhong_right_col,
            asst_row,
        ),
    );
    assert_eq!(
        gesture.copied.as_ref().map(|e| e.text.as_ref()),
        Some("✦ 中"),
        "forward drag to CJK right half-cell must keep native `✦ ` and full CJK char"
    );

    // Backward drag from `hello_world` back onto left half-cell of `中`.
    let hello_byte = asst_text.find("hello_world").expect("hello_world");
    let hello_end_col = UnicodeWidthStr::width(&asst_text[..hello_byte + "hello_world".len()]) - 1;
    gesture.mouse(
        &mut model,
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            hello_end_col,
            asst_row,
        ),
    );
    model.viewport(80, 20);
    gesture.mouse(
        &mut model,
        mouse(
            MouseEventKind::Drag(MouseButton::Left),
            zhong_left_col,
            asst_row,
        ),
    );
    gesture.mouse(
        &mut model,
        mouse(
            MouseEventKind::Up(MouseButton::Left),
            zhong_left_col,
            asst_row,
        ),
    );
    assert_eq!(
        gesture.copied.as_ref().map(|e| e.text.as_ref()),
        Some("中文前缀 hello_world"),
        "backward drag across CJK + trailing English must select exact range"
    );

    // Viewport highlight for drag selection must highlight the exact selected text.
    let highlighted_vp = model.viewport(80, 20);
    let rev_spans = &highlighted(&model, &gesture, &highlighted_vp.rows)[asst_row];
    assert_eq!(rev_spans, "中文前缀 hello_world");

    // Double-click on trailing English word `hello_world` after CJK text selects and highlights it.
    let hello_col = UnicodeWidthStr::width(&asst_text[..hello_byte]) + 2;
    gesture.click(
        &mut model,
        mouse(MouseEventKind::Down(MouseButton::Left), hello_col, asst_row),
    );
    model.viewport(80, 20);
    gesture.click(
        &mut model,
        mouse(MouseEventKind::Down(MouseButton::Left), hello_col, asst_row),
    );
    assert_eq!(
        gesture.copied.as_ref().map(|e| e.text.as_ref()),
        Some("hello_world"),
        "double-click on English after CJK must use display columns, not byte offsets"
    );
    let word_vp = model.viewport(80, 20);
    let word_rev = &highlighted(&model, &gesture, &word_vp.rows)[asst_row];
    assert_eq!(word_rev, "hello_world");
    assert!(
        has_selection_fill(&word_vp.rows[asst_row]),
        "word selection must preserve the selected row's fill"
    );

    // Double-click on right half-cell of CJK `中` selects the CJK word `中文前缀`.
    gesture.click(
        &mut model,
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            zhong_right_col,
            asst_row,
        ),
    );
    model.viewport(80, 20);
    gesture.click(
        &mut model,
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            zhong_right_col,
            asst_row,
        ),
    );
    assert_eq!(
        gesture.copied.as_ref().map(|e| e.text.as_ref()),
        Some("中文前缀"),
        "double-click on CJK right half-cell must select the full CJK word"
    );

    // 2. Multi-line wrapped continuation drag on narrow width: must exclude
    //    continuation hanging indent (`  `) and reconstruct exact source text.
    let mut wrap_model = PresentationModel::new();
    wrap_model.set_display_preset(Some("default"));
    wrap_model.set_display_items(&preset_items("default"));
    wrap_model.apply(&ev(
        1,
        kind::ASSISTANT_MESSAGE,
        json!({"content": "alpha_segment beta_segment gamma_segment delta_segment"}),
    ));
    wrap_model.set_timeline_rect(Some(Rect::new(0, 0, 32, 12)));
    let wvp = wrap_model.viewport(32, 12);
    let row0 = wvp
        .rows
        .iter()
        .position(|l| l.to_string().contains("alpha_segment"))
        .expect("wrapped row 0");
    let row1 = wvp
        .rows
        .iter()
        .position(|l| l.to_string().contains("delta_segment"))
        .expect("wrapped continuation row");
    assert!(row1 > row0, "narrow width must wrap onto continuation row");
    let r0_text = wvp.rows[row0].to_string();
    let r1_text = wvp.rows[row1].to_string();
    let start_col = UnicodeWidthStr::width(&r0_text[..r0_text.find("beta_segment").unwrap()]);
    let end_col =
        UnicodeWidthStr::width(&r1_text[..r1_text.find("delta_segment").unwrap() + "delta".len()])
            - 1;
    gesture.mouse(
        &mut wrap_model,
        mouse(MouseEventKind::Down(MouseButton::Left), start_col, row0),
    );
    wrap_model.viewport(32, 12);
    gesture.mouse(
        &mut wrap_model,
        mouse(MouseEventKind::Drag(MouseButton::Left), end_col, row1),
    );
    gesture.mouse(
        &mut wrap_model,
        mouse(MouseEventKind::Up(MouseButton::Left), end_col, row1),
    );
    assert_eq!(
        gesture.copied.as_ref().map(|e| e.text.as_ref()),
        Some("beta_segment gamma_segment delta"),
        "cross-row wrapped drag must exclude continuation indent and match source text"
    );
}

#[test]
fn fold_tool_pairing_bidirectional_seq_order_scope_ambiguity_and_replay_parity() {
    let run_both = |events: &[PresentationEvent]| -> (PresentationModel, PresentationModel) {
        let mut live = PresentationModel::new();
        live.set_display_preset(Some("debug"));
        live.set_display_items(&preset_items("debug"));
        let mut batch = PresentationModel::new();
        batch.set_display_preset(Some("debug"));
        batch.set_display_items(&preset_items("debug"));
        batch.begin_history_fold();
        for event in events {
            live.apply(event);
            batch.apply(event);
        }
        batch.end_history_fold();
        let snap = |m: &PresentationModel| {
            m.nodes()
                .iter()
                .filter(|n| n.kind == FullscreenNodeKind::Tool)
                .map(|n| {
                    let track = n.execution.as_deref();
                    (
                        n.call_id.clone(),
                        track.and_then(|t| t.turn),
                        track.and_then(|t| t.step),
                        n.settled,
                        track.and_then(|t| t.call_seq),
                        track.and_then(|t| t.result_seq),
                    )
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(snap(&live), snap(&batch), "live and batch fold must match");
        (live, batch)
    };

    // 1. Same-turn missing turn/step/both on ToolResult still pairs uniquely.
    let same_turn_missing = vec![
        ev(1, kind::TURN, json!({"turn": 1, "boundary": "start"})),
        ev(
            2,
            kind::TOOL_CALL,
            json!({"callId": "m1", "name": "read", "turn": 1, "step": 1}),
        ),
        ev(
            3,
            kind::TOOL_RESULT,
            json!({"callId": "m1", "name": "read", "step": 1, "isError": false}),
        ),
        ev(
            4,
            kind::TOOL_CALL,
            json!({"callId": "m2", "name": "read", "turn": 1, "step": 2}),
        ),
        ev(
            5,
            kind::TOOL_RESULT,
            json!({"callId": "m2", "name": "read", "turn": 1, "isError": false}),
        ),
        ev(
            6,
            kind::TOOL_CALL,
            json!({"callId": "m3", "name": "read", "turn": 1, "step": 3}),
        ),
        ev(
            7,
            kind::TOOL_RESULT,
            json!({"callId": "m3", "name": "read", "isError": false}),
        ),
    ];
    let (m, _) = run_both(&same_turn_missing);
    let tools: Vec<_> = m
        .nodes()
        .iter()
        .filter(|n| n.kind == FullscreenNodeKind::Tool)
        .collect();
    assert_eq!(tools.len(), 3);
    assert!(tools.iter().all(|n| n.settled));

    // 2. Cross-turn missing turn must NOT absorb old closed-turn unsettled call,
    //    while reused callId in new turn pairs with new turn and explicit old-turn
    //    backfill settles the old turn call.
    let cross_turn = vec![
        ev(1, kind::TURN, json!({"turn": 1, "boundary": "start"})),
        ev(
            2,
            kind::TOOL_CALL,
            json!({"callId": "shared", "name": "read", "turn": 1, "step": 1}),
        ),
        ev(
            3,
            kind::TOOL_CALL,
            json!({"callId": "old_only", "name": "read", "turn": 1, "step": 2}),
        ),
        ev(
            4,
            kind::TURN,
            json!({"turn": 1, "boundary": "end", "reason": {"kind": "completed"}}),
        ),
        ev(5, kind::TURN, json!({"turn": 2, "boundary": "start"})),
        // Missing turn must NOT absorb `old_only` from closed turn 1.
        ev(
            6,
            kind::TOOL_RESULT,
            json!({"callId": "old_only", "name": "read", "isError": false}),
        ),
        // Reused `shared` in turn 2: missing-turn result hits turn 2 uniquely.
        ev(
            7,
            kind::TOOL_CALL,
            json!({"callId": "shared", "name": "read", "turn": 2, "step": 1}),
        ),
        ev(
            8,
            kind::TOOL_RESULT,
            json!({"callId": "shared", "name": "read", "isError": false}),
        ),
        // Explicit old-turn backfill with turn=1, step=1 settles turn 1 `shared`.
        ev(
            9,
            kind::TOOL_RESULT,
            json!({"callId": "shared", "name": "read", "turn": 1, "step": 1, "isError": false}),
        ),
    ];
    let (m, _) = run_both(&cross_turn);
    let old_only_nodes: Vec<_> = m
        .nodes()
        .iter()
        .filter(|n| n.kind == FullscreenNodeKind::Tool && n.call_id.as_deref() == Some("old_only"))
        .collect();
    assert_eq!(
        old_only_nodes.len(),
        2,
        "missing-turn result in turn 2 must not absorb closed turn 1 call"
    );
    let old_call = old_only_nodes[0];
    let late_result = old_only_nodes[1];
    assert!(old_call.settled && old_call.failed && old_call.unfinished);
    let old_track = old_call.execution.as_deref().expect("old call track");
    assert_eq!(old_track.call_seq, Some(3));
    assert_eq!(old_track.result_seq, None);
    assert!(late_result.settled && !late_result.failed && !late_result.unfinished);
    let late_track = late_result.execution.as_deref().expect("late result track");
    assert_eq!(late_track.call_seq, None);
    assert_eq!(late_track.result_seq, Some(6));
    let shared_nodes: Vec<_> = m
        .nodes()
        .iter()
        .filter(|n| n.kind == FullscreenNodeKind::Tool && n.call_id.as_deref() == Some("shared"))
        .collect();
    assert_eq!(shared_nodes.len(), 2);
    assert_eq!(
        shared_nodes[0].execution.as_deref().and_then(|t| t.turn),
        Some(1)
    );
    assert_eq!(
        shared_nodes[0]
            .execution
            .as_deref()
            .and_then(|t| t.call_seq),
        Some(2)
    );
    assert_eq!(
        shared_nodes[0]
            .execution
            .as_deref()
            .and_then(|t| t.result_seq),
        Some(9)
    );
    assert_eq!(
        shared_nodes[1].execution.as_deref().and_then(|t| t.turn),
        Some(2)
    );
    assert_eq!(
        shared_nodes[1]
            .execution
            .as_deref()
            .and_then(|t| t.call_seq),
        Some(7)
    );
    assert_eq!(
        shared_nodes[1]
            .execution
            .as_deref()
            .and_then(|t| t.result_seq),
        Some(8)
    );

    let s3_late = vec![
        ev(1, kind::TURN, json!({"turn": 1, "boundary": "start"})),
        ev(
            2,
            kind::TOOL_CALL,
            json!({"callId": "late", "name": "read", "view": {"card": "read", "path": "late.rs"}}),
        ),
        ev(
            3,
            kind::TURN,
            json!({"turn": 1, "boundary": "end", "reason": {"kind": "aborted"}}),
        ),
        ev(
            4,
            kind::TOOL_RESULT,
            json!({"callId": "late", "name": "read", "isError": false, "view": {"card": "read", "path": "late.rs", "lines": [{"number": 1, "text": "LATE"}]}}),
        ),
    ];
    let (m, _) = run_both(&s3_late);
    let late_tools: Vec<_> = m
        .nodes()
        .iter()
        .filter(|n| n.kind == FullscreenNodeKind::Tool)
        .collect();
    assert_eq!(
        late_tools.len(),
        1,
        "S3 late result must settle the one shared unfinished call"
    );
    assert!(late_tools[0].settled && !late_tools[0].failed && !late_tools[0].unfinished);
    let late_track = late_tools[0].execution.as_deref().expect("late track");
    assert_eq!(late_track.call_seq, Some(2));
    assert_eq!(late_track.result_seq, Some(4));
    assert!(late_tools[0].body.contains("LATE"));

    let two_unfinished = vec![
        ev(1, kind::TURN, json!({"turn": 1, "boundary": "start"})),
        ev(2, kind::TOOL_CALL, json!({"callId": "u1", "name": "read"})),
        ev(3, kind::TOOL_CALL, json!({"callId": "u2", "name": "read"})),
        ev(
            4,
            kind::TURN,
            json!({"turn": 1, "boundary": "end", "reason": {"kind": "aborted"}}),
        ),
        ev(
            5,
            kind::TOOL_RESULT,
            json!({"callId": "u1", "name": "read", "isError": false}),
        ),
    ];
    let (m, _) = run_both(&two_unfinished);
    let tools: Vec<_> = m
        .nodes()
        .iter()
        .filter(|n| n.kind == FullscreenNodeKind::Tool)
        .collect();
    assert_eq!(
        tools.len(),
        3,
        "non-unique unfinished calls must not settle late"
    );
    assert!(tools[0].unfinished && tools[1].unfinished && tools[2].settled);

    let one_side_conflict = vec![
        ev(1, kind::TURN, json!({"turn": 1, "boundary": "start"})),
        ev(
            2,
            kind::TOOL_CALL,
            json!({"callId": "late_c", "name": "read"}),
        ),
        ev(
            3,
            kind::TURN,
            json!({"turn": 1, "boundary": "end", "reason": {"kind": "aborted"}}),
        ),
        ev(
            4,
            kind::TOOL_RESULT,
            json!({"callId": "late_c", "name": "read", "turn": 2, "isError": false}),
        ),
    ];
    let (m, _) = run_both(&one_side_conflict);
    assert_eq!(
        m.nodes()
            .iter()
            .filter(|n| n.kind == FullscreenNodeKind::Tool)
            .count(),
        2,
        "single-side turn conflict must not settle the closed call"
    );

    let orphan_cross_boundary = vec![
        ev(1, kind::TURN, json!({"turn": 1, "boundary": "start"})),
        ev(
            5,
            kind::TURN,
            json!({"turn": 1, "boundary": "end", "reason": {"kind": "completed"}}),
        ),
        ev(
            6,
            kind::TOOL_RESULT,
            json!({"callId": "orphan", "name": "read", "isError": false}),
        ),
        ev(
            4,
            kind::TOOL_CALL,
            json!({"callId": "orphan", "name": "read"}),
        ),
    ];
    let (m, _) = run_both(&orphan_cross_boundary);
    let orphan_tools: Vec<_> = m
        .nodes()
        .iter()
        .filter(|n| n.kind == FullscreenNodeKind::Tool)
        .collect();
    assert_eq!(
        orphan_tools.len(),
        2,
        "implicit scope must not cross the turn/end boundary"
    );
    let orphan_result_track = orphan_tools[0].execution.as_deref().expect("orphan result");
    assert_eq!(orphan_result_track.call_seq, None);
    assert_eq!(orphan_result_track.result_seq, Some(6));
    let old_call_track = orphan_tools[1].execution.as_deref().expect("old call");
    assert_eq!(old_call_track.call_seq, Some(4));
    assert_eq!(old_call_track.result_seq, None);
    assert!(!orphan_tools[1].settled);

    let old_result_new_call = vec![
        ev(1, kind::TURN, json!({"turn": 1, "boundary": "start"})),
        ev(
            5,
            kind::TURN,
            json!({"turn": 1, "boundary": "end", "reason": {"kind": "completed"}}),
        ),
        ev(
            8,
            kind::TOOL_RESULT,
            json!({"callId": "old_explicit", "name": "read", "turn": 1, "isError": false}),
        ),
        ev(
            6,
            kind::TOOL_CALL,
            json!({"callId": "old_explicit", "name": "read"}),
        ),
    ];
    let (m, _) = run_both(&old_result_new_call);
    let explicit_tools: Vec<_> = m
        .nodes()
        .iter()
        .filter(|n| n.kind == FullscreenNodeKind::Tool)
        .collect();
    assert_eq!(
        explicit_tools.len(),
        2,
        "explicit old result must not claim new missing-turn call"
    );
    assert_eq!(
        explicit_tools[0].execution.as_deref().and_then(|t| t.turn),
        Some(1)
    );
    assert_eq!(
        explicit_tools[1].execution.as_deref().and_then(|t| t.turn),
        None
    );

    let both_explicit_old = vec![
        ev(1, kind::TURN, json!({"turn": 1, "boundary": "start"})),
        ev(
            2,
            kind::TOOL_CALL,
            json!({"callId": "old_ok", "name": "read", "turn": 1, "step": 1}),
        ),
        ev(
            5,
            kind::TURN,
            json!({"turn": 1, "boundary": "end", "reason": {"kind": "completed"}}),
        ),
        ev(
            7,
            kind::TOOL_RESULT,
            json!({"callId": "old_ok", "name": "read", "turn": 1, "step": 1, "isError": false}),
        ),
    ];
    let (m, _) = run_both(&both_explicit_old);
    let explicit_ok: Vec<_> = m
        .nodes()
        .iter()
        .filter(|n| n.kind == FullscreenNodeKind::Tool)
        .collect();
    assert_eq!(
        explicit_ok.len(),
        1,
        "explicit matching old turn is a provable backfill"
    );
    assert_eq!(
        explicit_ok[0]
            .execution
            .as_deref()
            .and_then(|t| t.result_seq),
        Some(7)
    );
    assert!(!explicit_ok[0].unfinished);

    // 3. Valid reverse arrival (`call_seq: 2 < result_seq: 6`) pairs cleanly,
    //    while invalid reverse order (`call_seq > result_seq`) and cross-turn
    //    old-result + new-call are rejected.
    let valid_reverse = vec![
        ev(1, kind::TURN, json!({"turn": 1, "boundary": "start"})),
        ev(
            6,
            kind::TOOL_RESULT,
            json!({"callId": "rev_ok", "name": "read", "turn": 1, "step": 1, "isError": false}),
        ),
        ev(
            2,
            kind::TOOL_CALL,
            json!({"callId": "rev_ok", "name": "read", "turn": 1, "step": 1}),
        ),
    ];
    let (m, _) = run_both(&valid_reverse);
    let rev_tools: Vec<_> = m
        .nodes()
        .iter()
        .filter(|n| n.kind == FullscreenNodeKind::Tool)
        .collect();
    assert_eq!(
        rev_tools.len(),
        1,
        "valid out-of-order call(2) < result(6) must pair"
    );
    assert_eq!(
        rev_tools[0].execution.as_deref().and_then(|t| t.call_seq),
        Some(2)
    );
    assert_eq!(
        rev_tools[0].execution.as_deref().and_then(|t| t.result_seq),
        Some(6)
    );

    for (res_seq, call_seq) in [(1u32, 2u32), (2u32, 4u32)] {
        let invalid_reverse = vec![
            ev(1, kind::TURN, json!({"turn": 1, "boundary": "start"})),
            ev(
                res_seq,
                kind::TOOL_RESULT,
                json!({"callId": "rev_bad", "name": "read", "turn": 1, "step": 1, "isError": false}),
            ),
            ev(
                call_seq,
                kind::TOOL_CALL,
                json!({"callId": "rev_bad", "name": "read", "turn": 1, "step": 1}),
            ),
        ];
        let (m, _) = run_both(&invalid_reverse);
        let tools: Vec<_> = m
            .nodes()
            .iter()
            .filter(|n| n.kind == FullscreenNodeKind::Tool)
            .collect();
        assert_eq!(
            tools.len(),
            2,
            "invalid reverse order call({call_seq}) > result({res_seq}) must not pair"
        );
    }

    // 4. Ambiguous duplicate callId in the same turn must not guess in either direction.
    let ambiguous_forward = vec![
        ev(1, kind::TURN, json!({"turn": 1, "boundary": "start"})),
        ev(
            2,
            kind::TOOL_CALL,
            json!({"callId": "dup", "name": "read", "turn": 1, "step": 1}),
        ),
        ev(
            3,
            kind::TOOL_CALL,
            json!({"callId": "dup", "name": "read", "turn": 1, "step": 1}),
        ),
        ev(
            4,
            kind::TOOL_RESULT,
            json!({"callId": "dup", "name": "read", "turn": 1, "step": 1, "isError": false}),
        ),
    ];
    let (m, _) = run_both(&ambiguous_forward);
    let dup_tools: Vec<_> = m
        .nodes()
        .iter()
        .filter(|n| n.kind == FullscreenNodeKind::Tool)
        .collect();
    assert_eq!(dup_tools.len(), 3, "ambiguous forward match must not guess");
    assert!(!dup_tools[0].settled && !dup_tools[1].settled && dup_tools[2].settled);

    let ambiguous_reverse = vec![
        ev(1, kind::TURN, json!({"turn": 1, "boundary": "start"})),
        ev(
            5,
            kind::TOOL_RESULT,
            json!({"callId": "dup_r", "name": "read", "turn": 1, "step": 1, "isError": false}),
        ),
        ev(
            6,
            kind::TOOL_RESULT,
            json!({"callId": "dup_r", "name": "read", "turn": 1, "step": 1, "isError": false}),
        ),
        ev(
            2,
            kind::TOOL_CALL,
            json!({"callId": "dup_r", "name": "read", "turn": 1, "step": 1}),
        ),
    ];
    let (m, _) = run_both(&ambiguous_reverse);
    let dup_r_tools: Vec<_> = m
        .nodes()
        .iter()
        .filter(|n| n.kind == FullscreenNodeKind::Tool)
        .collect();
    assert_eq!(
        dup_r_tools.len(),
        3,
        "ambiguous reverse match must not guess"
    );
}

#[test]
fn fold_tool_pairing_scope_turn_ownership_and_step_evidence() {
    let run = |events: &[PresentationEvent]| -> PresentationModel {
        let mut model = PresentationModel::new();
        model.set_display_preset(Some("debug"));
        model.set_display_items(&preset_items("debug"));
        model.begin_history_fold();
        for event in events {
            model.apply(event);
        }
        model.end_history_fold();
        model
    };
    let tools = |m: &PresentationModel| -> Vec<_> {
        m.nodes()
            .iter()
            .filter(|n| n.kind == FullscreenNodeKind::Tool)
            .map(|n| {
                let track = n.execution.as_deref();
                (
                    track.and_then(|t| t.call_seq),
                    track.and_then(|t| t.result_seq),
                    n.settled,
                )
            })
            .collect()
    };
    let start = |seq, n| ev(seq, kind::TURN, json!({"turn": n, "boundary": "start"}));
    let end = |seq, n| {
        ev(
            seq,
            kind::TURN,
            json!({"turn": n, "boundary": "end", "reason": {"kind": "aborted"}}),
        )
    };

    for (result_turn, expect_paired) in [(1, false), (2, true)] {
        for reverse in [false, true] {
            let call = ev(7, kind::TOOL_CALL, json!({"callId": "A", "name": "read"}));
            let result = ev(
                8,
                kind::TOOL_RESULT,
                json!({"callId": "A", "name": "read", "turn": result_turn, "isError": false}),
            );
            let mut events = vec![start(1, 2)];
            if reverse {
                events.extend([result, call]);
            } else {
                events.extend([call, result]);
            }
            let found = tools(&run(&events));
            if expect_paired {
                assert_eq!(found.len(), 1, "turn 2 result pairs without a prior end");
                assert_eq!(found[0], (Some(7), Some(8), true));
            } else {
                assert_eq!(found.len(), 2, "explicit turn 1 must not claim turn 2 call");
            }
        }
    }

    let missing_step = vec![
        start(1, 1),
        ev(2, kind::TOOL_CALL, json!({"callId": "A", "name": "read"})),
        end(3, 1),
        ev(4, kind::STEP, json!({"turn": 2, "boundary": "start"})),
        ev(
            5,
            kind::TOOL_RESULT,
            json!({"callId": "A", "name": "read", "isError": false}),
        ),
    ];
    assert_eq!(
        tools(&run(&missing_step)).len(),
        2,
        "step start without step number closes the late window and opens turn 2"
    );

    for (result_turn, expect_paired) in [(1, false), (2, true), (3, false)] {
        let events = vec![
            start(1, 1),
            end(3, 1),
            ev(
                4,
                kind::STEP,
                json!({"turn": 2, "step": 1, "boundary": "start"}),
            ),
            ev(5, kind::TOOL_CALL, json!({"callId": "A", "name": "read"})),
            ev(
                6,
                kind::TOOL_RESULT,
                json!({"callId": "A", "name": "read", "turn": result_turn, "isError": false}),
            ),
        ];
        let found = tools(&run(&events));
        if expect_paired {
            assert_eq!(found, vec![(Some(5), Some(6), true)]);
        } else {
            assert_eq!(
                found.len(),
                2,
                "step scope turn 2 rejects explicit turn {result_turn}"
            );
        }
    }

    let conflicting_step = vec![
        start(1, 1),
        end(3, 1),
        start(4, 2),
        ev(
            5,
            kind::STEP,
            json!({"turn": 3, "step": 1, "boundary": "start"}),
        ),
        ev(6, kind::TOOL_CALL, json!({"callId": "A", "name": "read"})),
        ev(
            7,
            kind::TOOL_RESULT,
            json!({"callId": "A", "name": "read", "turn": 2, "isError": false}),
        ),
    ];
    let m = run(&conflicting_step);
    assert_eq!(tools(&m), vec![(Some(6), Some(7), true)]);
    let step = m
        .nodes()
        .iter()
        .find(|n| n.kind == FullscreenNodeKind::Step)
        .expect("step node keeps its raw payload turn");
    assert_eq!(step.step_turn, Some(3));
}

#[test]
fn turn_end_without_number_uses_scope_turn_for_outcome_and_late_pairing() {
    // Synthetic non-standard RC1 input: `turn/end` omits `turn`; the open
    // scope's turn evidence comes from the preceding step or stays unknown.
    let run_both = |events: &[PresentationEvent]| -> (PresentationModel, PresentationModel) {
        let mut live = PresentationModel::new();
        live.set_display_preset(Some("debug"));
        live.set_display_items(&preset_items("debug"));
        let mut batch = PresentationModel::new();
        batch.set_display_preset(Some("debug"));
        batch.set_display_items(&preset_items("debug"));
        batch.begin_history_fold();
        for event in events {
            live.apply(event);
            batch.apply(event);
        }
        batch.end_history_fold();
        (live, batch)
    };
    let tools = |m: &PresentationModel| -> Vec<_> {
        m.nodes()
            .iter()
            .filter(|n| n.kind == FullscreenNodeKind::Tool)
            .map(|n| {
                let track = n.execution.as_deref();
                (
                    track.and_then(|t| t.call_seq),
                    track.and_then(|t| t.result_seq),
                    n.settled,
                    n.unfinished,
                )
            })
            .collect()
    };
    let outcomes = |m: &PresentationModel| -> Vec<(u64, TurnOutcome)> {
        let mut rows: Vec<_> = m
            .turn_outcomes
            .iter()
            .map(|(turn, outcome)| (*turn, *outcome))
            .collect();
        rows.sort_by_key(|(turn, _)| *turn);
        rows
    };
    let events = |end_turn: Option<u64>, result_turn: u64| -> Vec<PresentationEvent> {
        let mut end = json!({"reason": {"kind": "aborted"}});
        if let Some(turn) = end_turn {
            end["turn"] = json!(turn);
        }
        vec![
            ev(1, kind::TURN, json!({"turn": 1, "boundary": "start"})),
            ev(
                2,
                kind::TURN,
                json!({"turn": 1, "boundary": "end", "reason": {"kind": "aborted"}}),
            ),
            ev(
                3,
                kind::STEP,
                json!({"turn": 2, "step": 1, "boundary": "start"}),
            ),
            ev(
                4,
                kind::TOOL_CALL,
                json!({"callId": "A", "name": "read", "step": 1}),
            ),
            ev(5, kind::TURN, end),
            ev(
                6,
                kind::TOOL_RESULT,
                json!({"callId": "A", "name": "read", "step": 1, "turn": result_turn, "isError": false}),
            ),
        ]
    };

    for result_turn in [1u64, 2u64] {
        let (missing_live, missing_batch) = run_both(&events(None, result_turn));
        let (explicit_live, explicit_batch) = run_both(&events(Some(2), result_turn));
        assert_eq!(tools(&missing_live), tools(&missing_batch));
        assert_eq!(tools(&explicit_live), tools(&explicit_batch));
        assert_eq!(
            tools(&missing_live),
            tools(&explicit_live),
            "missing end turn must match explicit turn 2"
        );
        if result_turn == 1 {
            assert_eq!(
                tools(&missing_live),
                vec![(Some(4), None, true, true), (None, Some(6), true, false)]
            );
        } else {
            assert_eq!(tools(&missing_live), vec![(Some(4), Some(6), true, false)]);
        }
        assert_eq!(outcomes(&missing_live), outcomes(&explicit_live));
        assert_eq!(
            outcomes(&missing_live),
            vec![(1, TurnOutcome::Cancelled), (2, TurnOutcome::Cancelled),]
        );
    }

    let overwrite = vec![
        ev(1, kind::TURN, json!({"turn": 1, "boundary": "start"})),
        ev(
            2,
            kind::TURN,
            json!({"turn": 1, "boundary": "end", "reason": {"kind": "completed"}}),
        ),
        ev(
            3,
            kind::STEP,
            json!({"turn": 2, "step": 1, "boundary": "start"}),
        ),
        ev(4, kind::TURN, json!({"reason": {"kind": "aborted"}})),
    ];
    let (overwrite_live, overwrite_batch) = run_both(&overwrite);
    assert_eq!(
        outcomes(&overwrite_live),
        vec![(1, TurnOutcome::Success), (2, TurnOutcome::Cancelled)]
    );
    assert_eq!(outcomes(&overwrite_batch), outcomes(&overwrite_live));
    assert_eq!(
        overwrite_live
            .jump_turn_rows()
            .first()
            .map(|row| (row.0, row.2)),
        Some((1, TurnOutcome::Success))
    );

    let unknown_scope = vec![
        ev(1, kind::TURN, json!({"turn": 1, "boundary": "start"})),
        ev(
            2,
            kind::TURN,
            json!({"turn": 1, "boundary": "end", "reason": {"kind": "completed"}}),
        ),
        ev(3, kind::USER_MESSAGE, json!({"content": "NEW"})),
        ev(
            4,
            kind::TOOL_CALL,
            json!({"callId": "A", "name": "read", "step": 1}),
        ),
        ev(5, kind::TURN, json!({"reason": {"kind": "aborted"}})),
        ev(
            6,
            kind::TOOL_RESULT,
            json!({"callId": "A", "name": "read", "step": 1, "turn": 1, "isError": false}),
        ),
    ];
    let (unknown_live, unknown_batch) = run_both(&unknown_scope);
    assert_eq!(
        tools(&unknown_live),
        vec![(Some(4), None, true, true), (None, Some(6), true, false)]
    );
    assert_eq!(tools(&unknown_batch), tools(&unknown_live));
    assert_eq!(outcomes(&unknown_live), vec![(1, TurnOutcome::Success)]);
    assert_eq!(outcomes(&unknown_batch), outcomes(&unknown_live));
}

#[test]
fn double_click_word_selection_anchors_source_position_across_duplicates_and_reflow() {
    let mut gesture = Gesture::default();
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    use unicode_width::UnicodeWidthStr;

    let mouse = |kind, col: usize, row: usize| MouseEvent {
        kind,
        column: col as u16,
        row: row as u16,
        modifiers: KeyModifiers::NONE,
    };

    // 1. Repeated identical lines in the same node (both final assistant with `✦`
    //    and intermediate assistant without `✦`): double-clicking the 3rd "same"
    //    highlights ONLY that row, never the 1st row.
    for intermediate in [false, true] {
        let mut model = PresentationModel::new();
        model.set_display_preset(Some("default"));
        model.set_display_items(&preset_items("default"));
        model.apply(&ev(
            1,
            kind::ASSISTANT_MESSAGE,
            json!({"content": "same\n\nsame\n\nsame\n\nsame"}),
        ));
        if intermediate {
            model.apply(&ev(
                2,
                kind::TOOL_CALL,
                json!({"callId": "t1", "name": "read", "view": {"card": "read", "path": "a.rs"}}),
            ));
            model.apply(&ev(
                3,
                kind::TOOL_RESULT,
                json!({"callId": "t1", "name": "read", "isError": false, "view": {"card": "read", "path": "a.rs"}}),
            ));
        }
        model.set_timeline_rect(Some(Rect::new(0, 0, 60, 20)));
        let vp = model.viewport(60, 20);
        let same_rows: Vec<(usize, String)> = vp
            .rows
            .iter()
            .enumerate()
            .filter_map(|(r, l)| {
                let s = l.to_string();
                s.contains("same").then_some((r, s))
            })
            .collect();
        assert_eq!(
            same_rows.len(),
            4,
            "expected 4 repeated rows (intermediate={intermediate})"
        );
        let (target_row, target_text) = &same_rows[2];
        let col = UnicodeWidthStr::width(&target_text[..target_text.find("same").unwrap()]) + 1;
        gesture.click(
            &mut model,
            mouse(MouseEventKind::Down(MouseButton::Left), col, *target_row),
        );
        model.viewport(60, 20);
        gesture.click(
            &mut model,
            mouse(MouseEventKind::Down(MouseButton::Left), col, *target_row),
        );
        assert_eq!(
            gesture.controller.excerpt().map(|e| e.text.as_ref()),
            Some("same")
        );
        assert_eq!(
            gesture.copied.as_ref().map(|e| e.text.as_ref()),
            Some("same")
        );

        let highlighted = model.viewport(60, 20);
        let rev_rows: Vec<_> = self::highlighted(&model, &gesture, &highlighted.rows)
            .iter()
            .enumerate()
            .filter_map(|(r, s)| (s == "same").then_some(r))
            .collect();
        assert_eq!(
            rev_rows,
            vec![*target_row],
            "only clicked repeated row must be highlighted (intermediate={intermediate})"
        );
    }

    // 2. Width reflow 39 -> 22 -> 39 keeps highlight and copy synchronized.
    let mut reflow = PresentationModel::new();
    reflow.set_display_preset(Some("default"));
    reflow.set_display_items(&preset_items("default"));
    reflow.apply(&ev(
        1,
        kind::ASSISTANT_MESSAGE,
        json!({"content": "中文前缀 hello_world 后续文本 alpha_beta"}),
    ));
    reflow.set_timeline_rect(Some(Rect::new(0, 0, 39, 12)));
    let vp39 = reflow.viewport(39, 12);
    let (row39, text39) = vp39
        .rows
        .iter()
        .enumerate()
        .find_map(|(r, l)| {
            let s = l.to_string();
            s.contains("hello_world").then_some((r, s))
        })
        .expect("hello_world at 39 cols");
    let col39 = UnicodeWidthStr::width(&text39[..text39.find("hello_world").unwrap()]) + 2;
    gesture.click(
        &mut reflow,
        mouse(MouseEventKind::Down(MouseButton::Left), col39, row39),
    );
    reflow.viewport(39, 12);
    gesture.click(
        &mut reflow,
        mouse(MouseEventKind::Down(MouseButton::Left), col39, row39),
    );
    assert_eq!(
        gesture.controller.excerpt().map(|e| e.text.as_ref()),
        Some("hello_world")
    );
    assert_eq!(
        gesture.copied.as_ref().map(|e| e.text.as_ref()),
        Some("hello_world")
    );

    // Shrink to 22 cols: highlight follows reflowed word and copy stays synchronized.
    reflow.set_timeline_rect(Some(Rect::new(0, 0, 22, 12)));
    let vp22 = reflow.viewport(22, 12);
    let rev22 = highlighted(&reflow, &gesture, &vp22.rows).concat();
    assert_eq!(
        rev22, "hello_world",
        "reflow to 22 cols must keep highlight synced"
    );
    assert_eq!(
        gesture.controller.excerpt().map(|e| e.text.as_ref()),
        Some("hello_world")
    );
    assert_eq!(
        gesture.copied.as_ref().map(|e| e.text.as_ref()),
        Some("hello_world")
    );
    let (word_row22, _) = vp22
        .rows
        .iter()
        .enumerate()
        .find(|(_, line)| line.to_string().contains("hello_world"))
        .expect("reflowed word row");
    assert!(
        has_selection_fill(&vp22.rows[word_row22]),
        "selection fill must survive reflow and word overlay"
    );
    if matches!(
        crate::theme::color_support(),
        crate::theme::ColorSupport::Mono
    ) {
        assert!(
            vp22.rows.iter().any(|line| {
                let fill = crate::theme::selection_row_style();
                line.spans.iter().any(|span| {
                    span.style == fill
                        && span.style.add_modifier.contains(Modifier::REVERSED)
                        && span.content.chars().all(|ch| ch == ' ')
                })
            }),
            "mono focus fill blanks stay reversed independently of body selection"
        );
    }

    // Widen back to 39 cols: highlight and copy remain synchronized.
    reflow.set_timeline_rect(Some(Rect::new(0, 0, 39, 12)));
    let vp39_back = reflow.viewport(39, 12);
    let rev39_back = highlighted(&reflow, &gesture, &vp39_back.rows).concat();
    assert_eq!(
        rev39_back, "hello_world",
        "reflow back to 39 cols must keep highlight synced"
    );
    assert_eq!(
        gesture.controller.excerpt().map(|e| e.text.as_ref()),
        Some("hello_world")
    );
    assert_eq!(
        gesture.copied.as_ref().map(|e| e.text.as_ref()),
        Some("hello_world")
    );
    let (word_row39, _) = vp39_back
        .rows
        .iter()
        .enumerate()
        .find(|(_, line)| line.to_string().contains("hello_world"))
        .expect("restored word row");
    assert!(has_selection_fill(&vp39_back.rows[word_row39]));

    // 3. Unmappable selection (e.g. node hidden via display_items) clears both
    //    highlight and copy in sync.
    let mut hide_asst = preset_items("default");
    hide_asst.insert("assistant".into(), false);
    reflow.set_display_preset(Some("custom"));
    reflow.set_display_items(&hide_asst);
    let vp_hidden = reflow.viewport(39, 12);
    gesture.redraw(&reflow);
    assert!(
        highlighted(&reflow, &gesture, &vp_hidden.rows)
            .concat()
            .is_empty(),
        "unmappable word selection must clear highlight"
    );
    assert_eq!(
        gesture.controller.excerpt().map(|e| e.text.as_ref()),
        None,
        "unmappable word selection must clear copy state"
    );
}

#[test]
fn drag_selection_projects_exact_text_across_widths_and_clears_when_hidden() {
    let mut gesture = Gesture::default();
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    use unicode_width::UnicodeWidthStr;

    let mouse = |kind, col: usize, row: usize| MouseEvent {
        kind,
        column: col as u16,
        row: row as u16,
        modifiers: KeyModifiers::NONE,
    };

    let mut model = PresentationModel::new();
    model.set_display_preset(Some("default"));
    model.set_display_items(&preset_items("default"));
    model.apply(&ev(
        1,
        kind::ASSISTANT_MESSAGE,
        json!({"content": "alpha beta gamma delta epsilon zeta eta theta iota kappa"}),
    ));
    model.set_timeline_rect(Some(Rect::new(0, 0, 39, 12)));
    let vp = model.viewport(39, 12);
    let (start_row, start_text) = vp
        .rows
        .iter()
        .enumerate()
        .find_map(|(r, l)| {
            let s = l.to_string();
            s.contains("beta").then_some((r, s))
        })
        .expect("beta row");
    let word_byte = |text: &str, word: &str| {
        text.match_indices(word)
            .find_map(|(idx, _)| {
                let boundary =
                    |ch: Option<char>| ch.is_none_or(|c| !c.is_alphanumeric() && c != '_');
                (boundary(text[..idx].chars().next_back())
                    && boundary(text[idx + word.len()..].chars().next()))
                .then_some(idx)
            })
            .expect("word boundary in rendered row")
    };
    let (end_row, end_text) = vp
        .rows
        .iter()
        .enumerate()
        .find_map(|(r, l)| {
            let s = l.to_string();
            let boundary = |ch: Option<char>| ch.is_none_or(|c| !c.is_alphanumeric() && c != '_');
            s.match_indices("eta")
                .any(|(idx, _)| {
                    boundary(s[..idx].chars().next_back())
                        && boundary(s[idx + "eta".len()..].chars().next())
                })
                .then_some((r, s))
        })
        .expect("exact eta word row");
    assert!(end_row > start_row, "fixture must wrap across rows");
    let start_col = UnicodeWidthStr::width(&start_text[..word_byte(&start_text, "beta")]);
    let end_byte = word_byte(&end_text, "eta") + "eta".len();
    let end_col = UnicodeWidthStr::width(&end_text[..end_byte]) - 1;
    gesture.mouse(
        &mut model,
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            start_col,
            start_row,
        ),
    );
    model.viewport(39, 12);
    gesture.mouse(
        &mut model,
        mouse(MouseEventKind::Drag(MouseButton::Left), end_col, end_row),
    );
    gesture.mouse(
        &mut model,
        mouse(MouseEventKind::Up(MouseButton::Left), end_col, end_row),
    );
    let selected = "beta gamma delta epsilon zeta eta";
    assert_eq!(
        gesture.copied.as_ref().map(|e| e.text.as_ref()),
        Some(selected)
    );
    assert_eq!(
        gesture
            .copied
            .as_ref()
            .map(|e| (e.text.to_string(), e.source.is_some())),
        Some((selected.to_owned(), true))
    );
    let rev39 = model.viewport(39, 12);
    assert_eq!(
        highlighted(&model, &gesture, &rev39.rows).concat(),
        "beta gamma delta epsilonzeta eta"
    );

    model.set_timeline_rect(Some(Rect::new(0, 0, 22, 12)));
    let rev22 = model.viewport(22, 12);
    assert_eq!(
        gesture.copied.as_ref().map(|e| e.text.as_ref()),
        Some(selected)
    );
    assert_eq!(
        gesture
            .copied
            .as_ref()
            .map(|e| (e.text.to_string(), e.source.is_some())),
        Some((selected.to_owned(), true))
    );
    let rev22_text = highlighted(&model, &gesture, &rev22.rows).concat();
    for needle in ["beta", "gamma", "delta", "epsilon", "zeta", "eta"] {
        assert!(
            rev22_text.contains(needle),
            "reflowed highlight missing {needle}: {rev22_text}"
        );
    }
    for outside in ["alpha", "theta", "iota", "kappa"] {
        assert!(
            !rev22_text.contains(outside),
            "reflowed highlight leaked {outside}: {rev22_text}"
        );
    }

    model.set_timeline_rect(Some(Rect::new(0, 0, 39, 12)));
    let rev39_back = model.viewport(39, 12);
    assert_eq!(
        gesture.copied.as_ref().map(|e| e.text.as_ref()),
        Some(selected)
    );
    assert_eq!(
        highlighted(&model, &gesture, &rev39_back.rows).concat(),
        "beta gamma delta epsilonzeta eta"
    );

    let mut hide = preset_items("default");
    hide.insert("assistant".into(), false);
    model.set_display_preset(Some("custom"));
    model.set_display_items(&hide);
    let hidden = model.viewport(39, 12);
    gesture.redraw(&model);
    assert!(
        highlighted(&model, &gesture, &hidden.rows)
            .concat()
            .is_empty()
    );
    assert_ne!(
        gesture.controller.excerpt().map(|e| e.text.as_ref()),
        Some(selected)
    );
    assert_ne!(
        model.quote_target().map(str::to_owned),
        Some(selected.to_owned())
    );
    assert_ne!(
        gesture.controller.excerpt().map(|e| e.source.is_some()),
        Some(true)
    );

    let mut dup = PresentationModel::new();
    dup.set_display_preset(Some("default"));
    dup.set_display_items(&preset_items("default"));
    dup.apply(&ev(
        1,
        kind::ASSISTANT_MESSAGE,
        json!({"content": "same\n\nsame\n\nsame\n\nsame"}),
    ));
    dup.set_timeline_rect(Some(Rect::new(0, 0, 39, 12)));
    let dup_vp = dup.viewport(39, 12);
    let dup_rows: Vec<(usize, String)> = dup_vp
        .rows
        .iter()
        .enumerate()
        .filter_map(|(r, l)| {
            let text = l.to_string();
            text.contains("same").then_some((r, text))
        })
        .collect();
    assert_eq!(dup_rows.len(), 4);
    let (dup_target, dup_text) = &dup_rows[2];
    let dup_start = UnicodeWidthStr::width(&dup_text[..dup_text.find("same").unwrap()]);
    let dup_end = dup_start + "same".len() - 1;
    gesture.mouse(
        &mut dup,
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            dup_start,
            *dup_target,
        ),
    );
    dup.viewport(39, 12);
    gesture.mouse(
        &mut dup,
        mouse(
            MouseEventKind::Drag(MouseButton::Left),
            dup_end,
            *dup_target,
        ),
    );
    gesture.mouse(
        &mut dup,
        mouse(MouseEventKind::Up(MouseButton::Left), dup_end, *dup_target),
    );
    assert_eq!(
        gesture.copied.as_ref().map(|e| e.text.as_ref()),
        Some("same")
    );
    let dup_rev = dup.viewport(39, 12);
    assert_eq!(highlighted(&dup, &gesture, &dup_rev.rows).concat(), "same");
    let highlighted_rows: Vec<_> = highlighted(&dup, &gesture, &dup_rev.rows)
        .iter()
        .enumerate()
        .filter_map(|(r, s)| (!s.is_empty()).then_some(r))
        .collect();
    assert_eq!(
        highlighted_rows,
        vec![*dup_target],
        "only the clicked duplicate is highlighted"
    );
    dup.set_timeline_rect(Some(Rect::new(0, 0, 22, 12)));
    let dup22 = dup.viewport(22, 12);
    assert_eq!(
        gesture.copied.as_ref().map(|e| e.text.as_ref()),
        Some("same")
    );
    assert_eq!(highlighted(&dup, &gesture, &dup22.rows).concat(), "same");
    dup.set_timeline_rect(Some(Rect::new(0, 0, 39, 12)));
    let dup39 = dup.viewport(39, 12);
    assert_eq!(
        gesture.copied.as_ref().map(|e| e.text.as_ref()),
        Some("same")
    );
    assert_eq!(highlighted(&dup, &gesture, &dup39.rows).concat(), "same");

    let mut md = PresentationModel::new();
    md.set_display_preset(Some("default"));
    md.set_display_items(&preset_items("default"));
    md.apply(&ev(
        1,
        kind::ASSISTANT_MESSAGE,
        json!({"content": "**粗体** 普通 alpha"}),
    ));
    md.set_timeline_rect(Some(Rect::new(0, 0, 60, 12)));
    let md_vp = md.viewport(60, 12);
    let (md_row, md_text) = md_vp
        .rows
        .iter()
        .enumerate()
        .find_map(|(r, l)| {
            let s = l.to_string();
            s.contains("粗体").then_some((r, s))
        })
        .expect("markdown row");
    let md_start = UnicodeWidthStr::width(&md_text[..md_text.find("粗体").unwrap()]);
    let md_end =
        UnicodeWidthStr::width(&md_text[..md_text.find("alpha").unwrap() + "alpha".len()]) - 1;
    gesture.mouse(
        &mut md,
        mouse(MouseEventKind::Down(MouseButton::Left), md_start, md_row),
    );
    md.viewport(60, 12);
    gesture.mouse(
        &mut md,
        mouse(MouseEventKind::Drag(MouseButton::Left), md_end, md_row),
    );
    gesture.mouse(
        &mut md,
        mouse(MouseEventKind::Up(MouseButton::Left), md_end, md_row),
    );
    assert_eq!(
        gesture.copied.as_ref().map(|e| e.text.as_ref()),
        Some("粗体 普通 alpha")
    );
    let md_rev = md.viewport(60, 12);
    assert_eq!(
        highlighted(&md, &gesture, &md_rev.rows).concat(),
        "粗体 普通 alpha"
    );
    assert!(
        md_rev.rows[md_row].spans.iter().any(|span| {
            span.content.contains("粗体") && span.style.add_modifier.contains(Modifier::BOLD)
        }),
        "markdown bold modifier and reverse selection overlay must coexist"
    );
}

#[test]
fn message_clock_consumes_delivered_flag_and_matches_height_estimation() {
    let mut model = PresentationModel::new();
    model.set_tz_offset_minutes(0);
    let long_body = "a".repeat(34);
    model.apply(&ev_t(
        1,
        kind::ASSISTANT_MESSAGE,
        3_661_000.0,
        json!({"content": long_body}),
    ));

    // Missing-key backward compatibility on fresh un-presetted model: clock ON.
    assert!(model.show_message_clock());
    let legacy_out = render_text(&mut model, 60, 10);
    assert!(
        legacy_out.contains("01:01"),
        "missing key on un-presetted model shows clock: {legacy_out}"
    );

    // Standard presets: default/verbose OFF, debug ON.
    for (preset, expected) in [("default", false), ("verbose", false), ("debug", true)] {
        model.set_display_preset(Some(preset));
        model.set_display_items(&preset_items(preset));
        assert_eq!(model.show_message_clock(), expected);
        let out = render_text(&mut model, 60, 10);
        assert_eq!(out.contains("01:01"), expected, "preset={preset}: {out}");
    }

    // Legacy-layer override: default preset with delivered messageClock=true -> ON.
    let mut legacy_override = preset_items("default");
    legacy_override.insert("messageClock".into(), true);
    model.set_display_preset(Some("default"));
    model.set_display_items(&legacy_override);
    assert!(model.show_message_clock());
    assert!(render_text(&mut model, 60, 10).contains("01:01"));

    // Height estimation matches materialized rows for plain single lines with
    // messageClock off and on.
    let build = |clock_on: bool, body: &str| {
        let mut m = PresentationModel::new();
        m.set_tz_offset_minutes(0);
        m.apply(&ev_t(
            1,
            kind::ASSISTANT_MESSAGE,
            3_661_000.0,
            json!({"content": body}),
        ));
        let mut items = preset_items("custom");
        items.insert("messageClock".into(), clock_on);
        m.set_display_preset(Some("custom"));
        m.set_display_items(&items);
        m
    };
    for clock_on in [false, true] {
        let probe = build(clock_on, "a");
        let entry = probe.entries[0].clone();
        let star_indent = usize::from(entry.is_final_assistant) * 2;
        let clock_reserve = if clock_on { TIMESTAMP_RESERVE } else { 0 };
        let effective_width = 44usize.saturating_sub(clock_reserve + star_indent).max(1);
        for len in [
            effective_width - 1,
            effective_width,
            effective_width + 1,
            2 * effective_width - 1,
            2 * effective_width,
            2 * effective_width + 1,
        ] {
            let body = "a".repeat(len);
            let mut m = build(clock_on, &body);
            let entry = m.entries[0].clone();
            let est = m.estimated_rows(&entry, 44);
            let actual = m.materialize(0, 44, false, 1_000_000_000).len();
            assert_eq!(
                est, actual,
                "estimated_rows ({est}) must match materialized rows ({actual}) at len={len}, W={effective_width}, messageClock={clock_on}"
            );
        }

        for body in ["alpha_beta", "abc!"] {
            let mut m = build(clock_on, body);
            let entry = m.entries[0].clone();
            let est = m.estimated_rows(&entry, 44);
            let actual = m.materialize(0, 44, false, 1_000_000_000).len();
            assert_eq!(
                est, actual,
                "estimated_rows ({est}) must match materialized rows ({actual}) for {body:?}, messageClock={clock_on}"
            );
        }

        let mut anchor = build(clock_on, &"a".repeat(effective_width + 1));
        anchor.set_timeline_rect(Some(Rect::new(0, 0, 44, 12)));
        let first = anchor.viewport(44, 12);
        let first_fp = anchor.projection_fingerprint_for_test();
        let second = anchor.viewport(44, 12);
        let second_fp = anchor.projection_fingerprint_for_test();
        assert_eq!(
            first_fp[0].5, 2,
            "one wrap-boundary-over line must materialize as two rows (messageClock={clock_on})"
        );
        assert_eq!(
            first.scrollbar.total,
            first_fp[0].5 + 1,
            "scroll total includes the unselectable tail after both wrapped rows"
        );
        assert_eq!(
            first_fp, second_fp,
            "first materialization must not shift the plain single-line estimate (messageClock={clock_on})"
        );
        assert_eq!(
            first.scrollbar.total, second.scrollbar.total,
            "scroll total stays stable after first materialization (messageClock={clock_on})"
        );
    }
}

#[test]
fn default_preset_e_key_and_usage_collapse_on_switch() {
    let mut model = PresentationModel::new();
    model.set_display_preset(Some("default"));
    model.set_display_items(&preset_items("default"));

    model.apply(&ev_t(
        1,
        kind::TURN,
        1_000.0,
        json!({"turn": 1, "boundary": "start"}),
    ));
    model.apply(&ev(
        2,
        kind::TOOL_CALL,
        json!({"callId": "t1", "name": "read", "view": {"card": "read", "path": "a.rs"}}),
    ));
    model.apply(&ev(
        3,
        kind::TOOL_RESULT,
        json!({"callId": "t1", "name": "read", "isError": false, "view": {"card": "read", "path": "a.rs", "lines": [{"number": 1, "text": "fn a() {}"}]}}),
    ));
    model.apply(&ev_t(
        4,
        kind::TURN,
        4_800.0,
        json!({
            "turn": 1,
            "boundary": "end",
            "reason": {"kind": "completed"},
            "turnUsage": {
                "uncachedInputTokens": 700,
                "outputTokens": 200,
                "totalTokens": 1200,
                "cacheReadTokens": 300,
                "cacheWriteTokens": 0,
                "reasoningTokens": 50
            },
            "turnDecodeMs": 4000,
            "turnDecodeTokens": 200
        }),
    ));

    // 1. Default preset: footer is 1 line (elapsed + speed), `e` does NOT expand
    //    usage and falls through to fold toggle on the selected foldable tool.
    model.set_focus(FullscreenFocus::Timeline);
    model.jump_end();
    let before = render_text(&mut model, 100, 20);
    assert!(
        before.contains("耗时 3.8 s") && before.contains("50.0 tok/s"),
        "{before}"
    );
    assert!(
        !before.contains("Tokens") && !before.contains("总用量"),
        "{before}"
    );
    assert!(
        !before.contains("fn a() {}"),
        "tool starts collapsed: {before}"
    );

    let e_key = KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE);
    assert!(model.handle_key(&e_key));
    let after_e_default = render_text(&mut model, 100, 20);
    assert!(
        !after_e_default.contains("总用量"),
        "default preset `e` must not expand turn usage: {after_e_default}"
    );
    assert!(
        after_e_default.contains("读取 × 1")
            && after_e_default.contains("a.rs")
            && after_e_default.contains("fn a() {}"),
        "default preset `e` falls through to selected item fold toggle: {after_e_default}"
    );

    // 2. Switch to verbose: `e` expands usage; simulate hover; switching into
    //    default collapses leftover usage and clears hover while preserving data.
    model.set_display_preset(Some("verbose"));
    model.set_display_items(&preset_items("verbose"));
    assert!(model.handle_key(&e_key));
    let verbose_expanded = render_text(&mut model, 100, 20);
    assert!(
        verbose_expanded.contains("总用量 1.2K tok"),
        "{verbose_expanded}"
    );
    let tc_id = model
        .nodes()
        .iter()
        .find(|n| n.kind == FullscreenNodeKind::TurnComplete)
        .expect("turn complete node")
        .id;
    model.completion_hover = Some(tc_id);

    model.set_display_preset(Some("default"));
    model.set_display_items(&preset_items("default"));
    assert_eq!(
        model.completion_hover, None,
        "switching to default must clear completion_hover"
    );
    let back_default = render_text(&mut model, 100, 20);
    assert!(
        !back_default.contains("总用量") && !back_default.contains("Tokens"),
        "switching to default must collapse leftover expanded usage: {back_default}"
    );
    assert!(
        model
            .source_node(tc_id)
            .and_then(|n| n.turn_usage.as_ref())
            .is_some(),
        "underlying turn_usage data must be preserved"
    );

    // 3. Switch back to verbose (starts collapsed), expand again, then switch to
    //    custom(turnUsage=false): collapses leftover + clears hover, yet explicit
    //    `e` in custom still expands usage.
    model.set_display_preset(Some("verbose"));
    model.set_display_items(&preset_items("verbose"));
    let verbose_re = render_text(&mut model, 100, 20);
    assert!(
        !verbose_re.contains("总用量"),
        "re-entering verbose stays collapsed: {verbose_re}"
    );
    assert!(model.handle_key(&e_key));
    assert!(render_text(&mut model, 100, 20).contains("总用量 1.2K tok"));
    model.completion_hover = Some(tc_id);

    let mut custom_hide = preset_items("default");
    custom_hide.insert("turnUsage".into(), false);
    model.set_display_preset(Some("custom"));
    model.set_display_items(&custom_hide);
    assert_eq!(
        model.completion_hover, None,
        "hiding turnUsage must clear completion_hover"
    );
    assert!(
        !render_text(&mut model, 100, 20).contains("总用量"),
        "hiding turnUsage must collapse leftover expanded usage"
    );
    assert!(model.handle_key(&e_key));
    assert!(
        render_text(&mut model, 100, 20).contains("总用量 1.2K tok"),
        "custom explicit `e` must still expand turn usage"
    );

    // 4. Reader priority: while viewer is open, `e` does not toggle turn usage.
    model.open_viewer();
    assert!(model.viewer().is_some());
    assert!(model.handle_key(&e_key));
    model.close_viewer();
    assert!(
        render_text(&mut model, 100, 20).contains("总用量 1.2K tok"),
        "reader open must take priority over timeline `e`"
    );
}

#[test]
fn debug_prose_follows_steps_and_activity_without_extra_rows() {
    let mut model = PresentationModel::new();
    model.set_display_preset(Some("debug"));
    model.set_display_items(&preset_items("debug"));
    model.apply(&ev(1, kind::TURN, json!({"turn":1,"boundary":"start"})));
    model.apply(&ev(
        2,
        kind::STEP,
        json!({"turn":1,"step":1,"boundary":"start"}),
    ));
    model.apply(&ev(
        3,
        kind::ASSISTANT_MESSAGE,
        json!({"content":"first prose"}),
    ));
    model.apply(&ev(
        4,
        kind::STEP,
        json!({"turn":1,"step":1,"boundary":"end"}),
    ));
    model.apply(&ev(
        5,
        kind::STEP,
        json!({"turn":1,"step":2,"boundary":"start"}),
    ));
    model.apply(&ev(
        6,
        kind::TOOL_CALL,
        json!({"callId":"a","name":"read","turn":1,"step":2}),
    ));
    model.apply(&ev(
        7,
        kind::TOOL_RESULT,
        json!({"callId":"a","name":"read","isError":false}),
    ));
    model.apply(&ev(
        8,
        kind::ASSISTANT_MESSAGE,
        json!({"content":"second prose"}),
    ));
    model.apply(&ev(
        9,
        kind::TOOL_CALL,
        json!({"callId":"b","name":"read","turn":1,"step":2}),
    ));
    let out = render_text(&mut model, 100, 30);
    let lines: Vec<_> = out.lines().collect();
    let before = |text: &str| {
        lines[lines
            .iter()
            .position(|row| row.contains(text))
            .unwrap_or_else(|| panic!("{out}"))
            - 1]
    };
    assert!(before("first prose").contains("step 1"), "{out}");
    assert!(before("second prose").contains("read"), "{out}");
}

#[test]
fn debug_operation_rows_show_aligned_results_and_keep_expanded_details() {
    use unicode_width::UnicodeWidthStr;

    let mut model = PresentationModel::new();
    model.set_display_preset(Some("debug"));
    model.set_display_items(&preset_items("debug"));
    model.apply(&ev(1, kind::TURN, json!({"turn": 1, "boundary": "start"})));
    model.apply(&ev(
        2,
        kind::STEP,
        json!({"turn": 1, "step": 1, "boundary": "start"}),
    ));
    model.apply(&ev(
        3,
        kind::TOOL_CALL,
        json!({"callId": "r1", "name": "read", "turn": 1, "step": 1, "arguments": "{\"path\":\"src/a.ts\"}", "view": {"card": "read", "path": "src/a.ts"}}),
    ));
    model.apply(&ev(
        4,
        kind::TOOL_RESULT,
        json!({
            "callId": "r1",
            "name": "read",
            "turn": 1,
            "step": 1,
            "isError": false,
            "view": {"card": "read", "path": "src/a.ts", "lines": [{"number": 1, "text": "fn a() {}"}]}
        }),
    ));
    model.apply(&ev(
        5,
        kind::TOOL_CALL,
        json!({"callId": "p1", "name": "timeline_pull", "turn": 1, "step": 1, "arguments": "{}", "view": {"card": "generic", "title": "timeline_pull"}}),
    ));
    model.apply(&ev(
        6,
        kind::TOOL_RESULT,
        json!({
            "callId": "p1",
            "name": "timeline_pull",
            "turn": 1,
            "step": 1,
            "isError": false,
            "rawContent": [{"type": "text", "text": json!({
                "tree": {"id": "t1", "title": "Release review"},
                "next": "recheck-blocked",
                "counts": {"active": 0, "pending": 0, "blocked": 1, "paused": 0, "done": 1},
                "tasks": [{"id": "confirm-approval", "title": "Confirm release approval", "status": "blocked"}]
            }).to_string()}],
            "view": {"card": "generic", "title": "timeline_pull"}
        }),
    ));
    model.apply(&ev(
        7,
        kind::STEP,
        json!({"turn": 1, "step": 1, "boundary": "end"}),
    ));
    model.apply(&ev(
        8,
        kind::TURN,
        json!({"turn": 1, "boundary": "end", "reason": {"kind": "completed"}}),
    ));

    // Collapsed and unselected: each Debug operation row still carries the
    // aligned verb/object/result columns, not just the object title.
    model.selected_id = None;
    let out = render_text(&mut model, 100, 30);
    assert!(
        out.contains("1 行"),
        "read result digest must render: {out}"
    );
    assert!(
        out.contains("1 项受阻"),
        "timeline_pull blocked digest must render: {out}"
    );
    let target_col = |needle: &str| -> usize {
        let line = out
            .lines()
            .find(|line| line.contains(needle))
            .unwrap_or_else(|| panic!("missing row for {needle}: {out}"));
        let byte_idx = line.find(needle).expect("needle in line");
        UnicodeWidthStr::width(&line[..byte_idx])
    };
    assert_eq!(
        target_col("src/a.ts"),
        target_col("Release review"),
        "Debug operation rows must align the object column across verbs: {out}"
    );
    assert!(
        out.lines()
            .any(|line| line.contains("读取") && line.contains("src/a.ts")),
        "read row must keep verb+object: {out}"
    );

    // Selecting adds the detail block without removing the operation row's
    // result column or duplicating it.
    let read_id = model
        .nodes()
        .iter()
        .find(|node| node.call_id.as_deref() == Some("r1"))
        .expect("read node")
        .id;
    model.selected_id = Some(read_id);
    let selected = render_text(&mut model, 100, 30);
    assert!(
        selected.contains("链路") && selected.contains("标识") && selected.contains("r1"),
        "selected Debug row must reveal trace/id: {selected}"
    );
    assert!(selected.contains("参数"), "{selected}");
    assert!(selected.contains("1 行"), "{selected}");
}

#[test]
fn mcp_resource_rows_show_grounded_digests_in_default_and_detailed() {
    let mcp_result = |seq: u32, call_id: &str, name: &str, body: &str| {
        ev(
            seq,
            kind::TOOL_RESULT,
            json!({
                "callId": call_id,
                "name": name,
                "isError": false,
                "rawContent": [{"type": "text", "text": format!("MCP server: catalog\n{body}")}],
                "view": {"card": "generic", "title": name}
            }),
        )
    };
    let events = vec![
        ev(1, kind::TURN, json!({"turn": 1, "boundary": "start"})),
        ev(
            2,
            kind::TOOL_CALL,
            json!({"callId": "m1", "name": "list_mcp_resources", "turn": 1, "step": 1, "arguments": "{\"server\":\"catalog\"}", "view": {"card": "generic", "title": "list_mcp_resources"}}),
        ),
        mcp_result(
            3,
            "m1",
            "list_mcp_resources",
            r#"{"resources":[{"name":"memo","uri":"memo://text","mimeType":"text/plain"},{"name":"binary","uri":"memo://binary","mimeType":"application/octet-stream"}]}"#,
        ),
        ev(
            4,
            kind::TOOL_CALL,
            json!({"callId": "m2", "name": "list_mcp_resource_templates", "turn": 1, "step": 1, "arguments": "{\"server\":\"catalog\"}", "view": {"card": "generic", "title": "list_mcp_resource_templates"}}),
        ),
        mcp_result(
            5,
            "m2",
            "list_mcp_resource_templates",
            r#"{"resourceTemplates":[{"name":"greeting","uriTemplate":"memo://greeting/{name}","mimeType":"text/plain"}]}"#,
        ),
        ev(
            6,
            kind::TOOL_CALL,
            json!({"callId": "m3", "name": "read_mcp_resource", "turn": 1, "step": 2, "arguments": "{\"server\":\"catalog\",\"uri\":\"memo://text\"}", "view": {"card": "generic", "title": "read_mcp_resource"}}),
        ),
        mcp_result(
            7,
            "m3",
            "read_mcp_resource",
            r#"{"contents":[{"uri":"memo://text","mimeType":"text/plain","text":"hello"}]}"#,
        ),
        ev(
            8,
            kind::TOOL_CALL,
            json!({"callId": "m4", "name": "read_mcp_resource", "turn": 1, "step": 2, "arguments": "{\"server\":\"catalog\",\"uri\":\"memo://greeting/reader\"}", "view": {"card": "generic", "title": "read_mcp_resource"}}),
        ),
        mcp_result(
            9,
            "m4",
            "read_mcp_resource",
            r#"{"contents":[{"uri":"memo://greeting/reader","mimeType":"text/plain","text":"Hello, reader."}]}"#,
        ),
        ev(
            10,
            kind::TOOL_CALL,
            json!({"callId": "m5", "name": "read_mcp_resource", "turn": 1, "step": 3, "arguments": "{\"server\":\"catalog\",\"uri\":\"memo://binary\"}", "view": {"card": "generic", "title": "read_mcp_resource"}}),
        ),
        mcp_result(
            11,
            "m5",
            "read_mcp_resource",
            r#"{"contents":[{"uri":"memo://binary","mimeType":"application/octet-stream","blob":"AAAA"}]}"#,
        ),
        ev(
            12,
            kind::TURN,
            json!({"turn": 1, "boundary": "end", "reason": {"kind": "completed"}}),
        ),
    ];

    // Default folds all five successful resource operations into one batch.
    let mut def = PresentationModel::new();
    def.set_display_preset(Some("default"));
    def.set_display_items(&preset_items("default"));
    for event in &events {
        def.apply(event);
    }
    let def_out = render_text(&mut def, 110, 20);
    assert!(
        def_out.contains("列出资源 × 1")
            && def_out.contains("列出模板 × 1")
            && def_out.contains("读取资源 × 3"),
        "{def_out}"
    );

    // Detailed single rows show grounded MCP digests; adjacent same-type
    // read_mcp_resource calls collapse into one `× 2` group with its count.
    let mut det = PresentationModel::new();
    det.set_display_preset(Some("verbose"));
    det.set_display_items(&preset_items("verbose"));
    for event in &events {
        det.apply(event);
    }
    let det_out = render_text(&mut det, 120, 30);
    assert!(det_out.contains("列出资源"), "{det_out}");
    assert!(det_out.contains("2 项资源"), "{det_out}");
    assert!(det_out.contains("1 项模板"), "{det_out}");
    assert!(det_out.contains("读取资源 × 3"), "{det_out}");
    assert!(det_out.contains("3 项资源"), "{det_out}");

    // Expanding the adjacent read group shows the grounded per-call digests.
    let read_group_id = det
        .entries
        .iter()
        .find(|entry| entry.group_header && entry.group_verb.as_deref() == Some("读取资源"))
        .expect("read_mcp_resource group header")
        .first_id;
    det.expanded_tool_groups.insert(read_group_id);
    det.rebuild_projection();
    let expanded = render_text(&mut det, 120, 30);
    assert!(
        expanded.matches("text/plain").count() >= 2,
        "each text resource row must show its MIME digest: {expanded}"
    );
    assert!(
        expanded.contains("application/octet-stream · blob"),
        "binary resource row must show MIME plus blob marker: {expanded}"
    );
}

#[test]
fn standard_prompt_and_activity_keep_their_rhythm_across_replay_and_manual_folds() {
    let mut model = PresentationModel::new();
    let prompt = format!(
        "{}final instruction",
        "Review the release checklist. ".repeat(18)
    );
    model.apply(&ev(1, kind::USER_MESSAGE, json!({"content":prompt})));
    model.set_display_preset(Some("default"));
    model.set_display_items(&preset_items("default"));
    model.apply(&ev(
        2,
        kind::ASSISTANT_MESSAGE,
        json!({"content":"Starting review."}),
    ));
    for i in 0..3 {
        model.apply(&ev(
            3 + i * 2,
            kind::TOOL_CALL,
            json!({"name":"read","callId":i.to_string()}),
        ));
        model.apply(&ev(
            4 + i * 2,
            kind::TOOL_RESULT,
            json!({"name":"read","callId":i.to_string(),"isError":false}),
        ));
    }
    model.apply(&ev(
        9,
        kind::STEP,
        json!({"step":2,"turn":1,"boundary":"start"}),
    ));
    model.apply(&ev(
        10,
        kind::ASSISTANT_MESSAGE,
        json!({"content":"Review complete: ready."}),
    ));
    let live = render_text(&mut model, 100, 40);
    assert!(live.contains("final instruction"), "{live}");
    let rows: Vec<_> = live.lines().collect();
    let start = rows
        .iter()
        .position(|row| row.contains("Starting review."))
        .unwrap();
    assert!(rows[start - 1].trim().is_empty(), "{live}");
    assert!(
        rows[start + 1].trim().is_empty() && rows[start + 2].contains("读取 × 3"),
        "{live}"
    );
    assert!(
        rows[start + 3].trim().is_empty() && rows[start + 4].contains("✦ Review complete: ready."),
        "{live}"
    );
    model.rebuild_projection();
    assert_eq!(live, render_text(&mut model, 100, 40));
    model.selected_id = Some(model.nodes()[0].id);
    model.toggle_selected_fold();
    model.set_display_preset(Some("debug"));
    assert!(!render_text(&mut model, 100, 40).contains("final instruction"));
    model.toggle_selected_fold();
    assert!(render_text(&mut model, 100, 40).contains("final instruction"));
}

#[test]
fn default_command_batch_is_success_only_and_preserves_failure_cause() {
    for failed in [false, true] {
        let mut model = PresentationModel::new();
        model.set_display_preset(Some("default"));
        model.set_display_items(&preset_items("default"));
        let view = json!({"card":"terminal","title":"check release","content":[{"type":"text","text":"missing record"}]});
        model.apply(&ev(
            1,
            kind::ASSISTANT_MESSAGE,
            json!({"thinking":"thought","content":"Checking."}),
        ));
        model.apply(&ev(
            2,
            kind::TOOL_CALL,
            json!({"name":"bash","callId":"cmd","view":view}),
        ));
        model.apply(&ev(
            3,
            kind::TOOL_RESULT,
            json!({"name":"bash","callId":"cmd","view":view,"isError":failed}),
        ));
        let text = render_text(&mut model, 100, 26);
        assert!(
            !text.contains("Thinking") && !text.contains("check release"),
            "{text}"
        );
        assert_eq!(text.contains("执行 × 1"), !failed, "{text}");
        assert_eq!(text.contains("bash · 失败"), failed, "{text}");
        assert_eq!(text.contains("missing record"), failed, "{text}");
        model.rebuild_projection();
        assert_eq!(render_text(&mut model, 100, 26), text);
        model.selected_id = model.last_projected_id();
        model.toggle_selected_fold();
        let expanded = render_text(&mut model, 100, 26);
        assert!(expanded.contains("check release"), "{expanded}");
        if failed {
            assert_eq!(expanded.matches("missing record").count(), 1, "{expanded}");
        }
        model.toggle_all_thinking();
        assert!(render_text(&mut model, 100, 26).contains("thought"));
        model.toggle_all_thinking();
        assert!(!render_text(&mut model, 100, 26).contains("Thinking"));
    }
}

#[test]
fn default_prompt_wraps_inline_code_but_keeps_literal_source_intact() {
    let render = |text: &str| {
        render_user_block(
            &mut read::ReadRows::default(),
            text,
            12,
            0,
            None,
            true,
            true,
        )
        .into_iter()
        .map(|l| {
            assert!(l.width() <= 12);
            l.to_string()
                .chars()
                .skip(2)
                .collect::<String>()
                .trim_end()
                .to_owned()
        })
        .collect::<String>()
    };
    assert_eq!(render("核对`abcdefghijkl`。"), "核对abcdefghijkl。");
    assert_eq!(render("a `open"), "a `open");
    let fenced = "```sh\n`ls`\n```";
    assert_eq!(render(fenced), fenced.replace('\n', ""));
    assert_eq!(render(r"a \`b`"), r"a \`b`");
}

#[test]
fn default_footer_preserves_fractional_seconds_and_provider_decode_rate() {
    let mut model = PresentationModel::new();
    model.set_display_preset(Some("default"));
    model.set_display_items(&preset_items("default"));
    model.apply(&ev_t(1, kind::TURN, 1000.0, json!({"turn":1})));
    model.apply(&ev_t(
        2,
        kind::TURN,
        19400.0,
        json!({
            "turn":1, "reason":{"kind":"completed"},
            "turnDecodeMs":10000, "turnDecodeTokens":326
        }),
    ));
    let text = render_text(&mut model, 100, 20);
    assert!(text.contains("耗时 18.4 s    输出 32.6 tok/s"), "{text}");
}

#[test]
fn passing_hook_pairs_preserve_command_groups_across_fold_paths() {
    for hinted in [false, true] {
        for path in ["live", "history", "restore"] {
            for case in [
                "pass", "block", "nonzero", "pending", "orphan", "handler", "point", "turn",
                "unknown",
            ] {
                let mut model = PresentationModel::new();
                model.set_display_preset(Some("default"));
                let mut items = preset_items("default");
                items.insert("unknownFallback".into(), false);
                model.set_display_items(&items);
                if path == "history" {
                    model.begin_history_fold();
                }
                model.apply(&ev(1, kind::TURN, json!({"turn":1})));
                let hook = |seq, name: &str, data| {
                    let mut event = ev(seq, name, data);
                    if hinted {
                        event.display = Some(
                            serde_json::from_value(json!({
                                "item":"unknownFallback", "label":name, "body":"diagnostic"
                            }))
                            .unwrap(),
                        );
                    }
                    event
                };
                for (seq, id) in [(2, "first"), (6, "second")] {
                    let view = json!({"card":"terminal","title":format!("echo {id}")});
                    model.apply(&ev(
                        seq,
                        kind::TOOL_CALL,
                        json!({"name":"bash","callId":id,"view":view}),
                    ));
                    if seq == 2 {
                        let mut data = json!({"turn":1, "point":"PreToolUse", "handlerId":"probe"});
                        if case != "orphan" {
                            model.apply(&hook(3, "hook/invoked", data.clone()));
                        }
                        if path == "restore" {
                            let prefix = model.take_pure_history();
                            model.restore_pure_history(prefix);
                        }
                        data["decision"] = json!("pass");
                        data["exitCode"] = json!(0);
                        match case {
                            "block" => data["decision"] = json!("block"),
                            "nonzero" => data["exitCode"] = json!(1),
                            "handler" => data["handlerId"] = json!("other"),
                            "point" => data["point"] = json!("PostToolUse"),
                            "turn" => data["turn"] = json!(2),
                            _ => {}
                        }
                        if case != "pending" {
                            let name = if case == "unknown" {
                                "plugin/check"
                            } else {
                                "hook/result"
                            };
                            model.apply(&hook(4, name, data));
                        }
                    }
                    model.apply(&ev(
                        seq + 3,
                        kind::TOOL_RESULT,
                        json!({"name":"bash","callId":id,"view":view,"isError":false}),
                    ));
                }
                if path == "history" {
                    model.end_history_fold();
                }
                let text = render_text(&mut model, 100, 24);
                assert_eq!(
                    text.contains("执行 × 2"),
                    case == "pass",
                    "{path} {hinted} {case}: {text}"
                );
                model.rebuild_projection();
                assert_eq!(render_text(&mut model, 100, 24), text);
                if case != "pass" {
                    continue;
                }
                model.selected_id = model.last_projected_id();
                model.toggle_selected_fold();
                let open = render_text(&mut model, 100, 24);
                assert!(open.contains("执行 × 2"), "{open}");
                model.move_selection(1);
                model.toggle_selected_fold();
                let nested = render_text(&mut model, 100, 24);
                assert!(
                    nested
                        .lines()
                        .any(|s| s.contains("first") && !s.contains("second")),
                    "{nested}"
                );
                assert!(
                    nested
                        .lines()
                        .any(|s| s.contains("second") && !s.contains("first")),
                    "{nested}"
                );
                items.insert("unknownFallback".into(), true);
                model.set_display_preset(Some("debug"));
                model.set_display_items(&items);
                let debug = render_text(&mut model, 100, 24);
                assert!(
                    debug.contains("hook/invoked") && debug.contains("hook/result"),
                    "{debug}"
                );
            }
        }
    }
}

#[test]
fn default_group_children_keep_edit_action_and_path_without_a_presenter() {
    for name in ["edit", "edit_file", "write", "write_file"] {
        let mut model = PresentationModel::new();
        model.set_display_preset(Some("default"));
        model.set_display_items(&preset_items("default"));
        for (seq, path) in [(1, "first.rs"), (3, "second.rs")] {
            model.apply(&ev(
                seq,
                kind::TOOL_CALL,
                json!({
                    "name":name, "callId":path, "arguments":json!({"path":path}).to_string()
                }),
            ));
            model.apply(&ev(
                seq + 1,
                kind::TOOL_RESULT,
                json!({
                    "name":name, "callId":path, "isError":false
                }),
            ));
        }
        model.selected_id = model.last_projected_id();
        model.toggle_selected_fold();
        model.move_selection(1);
        model.toggle_selected_fold();
        let text = render_text(&mut model, 100, 24);
        let action = if name.starts_with("write") {
            "写入"
        } else {
            "修改"
        };
        for path in ["first.rs", "second.rs"] {
            assert!(
                text.lines().any(|l| l.contains(action) && l.contains(path)),
                "{name}: {text}"
            );
        }
    }
}

#[test]
fn prompt_rail_covers_padding_blank_lines_and_rich_text_in_all_presets() {
    let _theme = crate::theme::ThemeOverride::new(crate::theme::ThemeId::Catppuccin);
    for preset in ["default", "verbose", "debug"] {
        let mut model = PresentationModel::new();
        model.set_display_preset(Some(preset));
        model.set_display_items(&preset_items(preset));
        model.apply(&ev_t(
            1,
            kind::USER_MESSAGE,
            1000.0,
            json!({"content":"检查 `src/lib.rs` 路径\n\n结束"}),
        ));
        let rows = model.viewport(80, 16).rows;
        let first = rows
            .iter()
            .position(|row| row.to_string().contains("检查"))
            .unwrap();
        let pad = usize::from(preset != "debug");
        assert_eq!(first, pad);
        let (rail, _, fill) = crate::theme::user_block_styles(true);
        for line in &rows[first - pad..=first + 2 + pad] {
            assert_eq!(line.spans[0].content, " ");
            assert_eq!(line.spans[1].style.bg, rail.bg);
            if crate::theme::color_support() >= crate::theme::ColorSupport::Ansi256 {
                assert_eq!(rail.bg, fill.bg);
                assert_eq!(line.spans[1].content, "▍");
                assert!(
                    line.spans[2..].iter().all(|span| span.style.bg == fill.bg),
                    "{line:?}"
                );
            } else {
                assert!(!line.spans[1].content.trim().is_empty());
            }
        }
        assert_eq!(row_text(&model, first), "检查 src/lib.rs 路径");
        model.set_focus(FullscreenFocus::Timeline);
        model.selected_id = model.last_projected_id();
        let selected = model.viewport(80, 16);
        for line in &selected.rows[first - pad..=first + 2 + pad] {
            if crate::theme::color_support() >= crate::theme::ColorSupport::Ansi256 {
                assert_eq!(line.spans[0].style.bg, None);
                assert_eq!(line.spans[1].content, "▍");
                assert_eq!(line.spans[1].style.fg, crate::theme::picker_label(true).fg);
                assert!(line.spans[2..].iter().all(|span| span.style.bg.is_none()));
            } else {
                assert_eq!(
                    line.spans[0].content,
                    crate::theme::glyph(|g| &g.selection_bar)
                );
                assert_eq!(line.spans[1].content, " ");
            }
        }
    }
}

#[test]
fn failure_rail_spans_each_visible_row_without_overriding_focus_fill() {
    let _theme = crate::theme::ThemeOverride::new(crate::theme::ThemeId::Catppuccin);
    for preset in ["default", "verbose", "debug"] {
        for width in [44, 112] {
            let mut model = PresentationModel::new();
            model.set_display_preset(Some(preset));
            model.set_display_items(&preset_items(preset));
            let view = json!({"card":"terminal","title":"check release","content":[{"type":"text","text":"missing record in the release approval folder"}]});
            model.apply(&ev(
                1,
                kind::TOOL_CALL,
                json!({"name":"bash","callId":"cmd","view":view,"arguments":"{}"}),
            ));
            model.apply(&ev(
                2,
                kind::TOOL_RESULT,
                json!({"name":"bash","callId":"cmd","view":view,"isError":true}),
            ));
            for expanded in [false, true] {
                if expanded {
                    model.set_focus(FullscreenFocus::Timeline);
                    model.selected_id = model.last_projected_id();
                    model.toggle_selected_fold();
                }
                let frame = model.viewport(width, 40);
                let mut rows: Vec<_> = frame
                    .rows
                    .iter()
                    .zip(&frame.row_node_ids)
                    .filter_map(|(line, id)| id.map(|_| line))
                    .collect();
                if preset == "default" {
                    rows.retain(|line| !line.to_string().contains("执行 ×"));
                }
                assert!(rows.len() >= 2, "{rows:?}");
                if crate::theme::color_support() >= crate::theme::ColorSupport::Ansi256 {
                    let (accent, surface) = crate::theme::failed_operation_styles();
                    let focus = crate::theme::picker_label(true).fg;
                    assert!(
                        rows[0]
                            .spans
                            .iter()
                            .any(|s| s.content.contains("失败") && s.style.fg == accent.fg),
                        "{:?}",
                        rows[0]
                    );
                    let card_end = if expanded && preset == "debug" {
                        rows.iter()
                            .position(|line| line.to_string().contains("链路"))
                            .expect("expanded trace")
                    } else {
                        rows.len()
                    };
                    assert!(card_end >= 2);
                    for line in &rows[card_end..] {
                        assert_ne!(line.style.bg, Some(crate::theme::selection_row_bg()));
                        assert_ne!(line.style.bg, surface.bg);
                    }
                    for line in &rows[..card_end] {
                        assert_eq!(line.spans[1].content, "▍");
                        if expanded {
                            assert_eq!(line.spans[0].style.bg, None);
                            assert_eq!(line.spans[1].style.fg, focus);
                            assert!(line.spans.iter().all(|s| s.style.bg != accent.fg));
                            assert_eq!(line.style.bg, Some(crate::theme::selection_row_bg()));
                            assert_ne!(line.spans.last().unwrap().style.bg, surface.bg);
                        } else {
                            assert_eq!(line.spans[1].style.fg, accent.fg, "{preset}: {line:?}");
                            assert_eq!(line.style.bg, surface.bg);
                        }
                    }
                } else {
                    assert!(rows.iter().all(|line| !line.to_string().trim().is_empty()));
                }
            }
        }
    }
}

#[test]
fn narrow_failure_keeps_short_words_together() {
    let rows = failed_operation_rows(
        &mut read::ReadRows::default(),
        "bash",
        "cat: fixtures/approval.txt: No such file or directory",
        41,
    );
    assert_eq!(rows.len(), 3);
    assert!(rows[2].to_string().contains("file or directory"));
    assert!(rows.iter().all(|line| line.width() <= 41));
}

#[test]
fn timing_values_keep_emphasis_without_a_usage_row() {
    for preset in ["default", "verbose", "debug"] {
        for usage in [
            json!(null),
            json!({"outputTokens":326,"totalTokens":326}),
            json!({"totalTokens":1200,"uncachedInputTokens":874,"outputTokens":326}),
        ] {
            let mut model = PresentationModel::new();
            model.set_display_preset(Some(preset));
            model.set_display_items(&preset_items(preset));
            model.apply(&ev_t(1, kind::TURN, 1000.0, json!({"turn":1})));
            model.apply(&ev_t(2, kind::TURN, 19400.0, json!({"turn":1, "reason":{"kind":"completed"}, "turnDecodeMs":10000, "turnDecodeTokens":326, "turnUsage":usage})));
            let frame = model.viewport(44, 8);
            for value in ["18.4 s", "32.6 tok/s"] {
                assert!(
                    frame
                        .rows
                        .iter()
                        .flat_map(|line| &line.spans)
                        .any(|span| span.content == value
                            && span.style.add_modifier.contains(Modifier::BOLD)),
                    "{preset} {usage}: {:?}",
                    frame.rows
                );
            }
        }
    }
}

#[test]
fn narrow_failure_stays_readable_on_focus_expand_and_close() {
    for preset in ["default", "verbose", "debug"] {
        let mut model = PresentationModel::new();
        model.set_display_preset(Some(preset));
        model.set_display_items(&preset_items(preset));
        let reason = "cat: fixtures/approval.txt: No such file or directory";
        let view = json!({"card":"terminal","title":"cat fixtures/approval.txt","content":[{"type":"text","text":reason}]});
        model.apply(&ev_t(1, kind::TURN, 1000., json!({"turn":2})));
        model.apply(&ev(
            2,
            kind::USER_MESSAGE,
            json!({"content":"再查一次缺少的记录，保留失败原因。"}),
        ));
        model.apply(&ev(
            3,
            kind::STEP,
            json!({"turn":2,"step":1,"boundary":"start"}),
        ));
        model.apply(&ev(4, kind::TOOL_CALL, json!({"name":"bash","callId":"cmd","view":view,"arguments":"{\"command\":\"cat fixtures/approval.txt\"}"})));
        model.apply(&ev(5, kind::TOOL_RESULT, json!({"name":"bash","callId":"cmd","view":view,"isError":true,"rawContent":[{"type":"text","text":reason}]})));
        let failed = model.last_projected_id();
        model.apply(&ev(
            6,
            kind::STEP,
            json!({"turn":2,"step":1,"boundary":"end"}),
        ));
        model.apply(&ev(
            7,
            kind::STEP,
            json!({"turn":2,"step":2,"boundary":"start"}),
        ));
        model.apply(&ev_t(
            8,
            kind::ASSISTANT_MESSAGE,
            18000.,
            json!({"content":"未找到审批文件，无法确认授权。"}),
        ));
        model.apply(&ev_t(9, kind::TURN, 19400., json!({"turn":2,"reason":{"kind":"completed"},"turnDecodeMs":10000,"turnDecodeTokens":326})));
        for state in ["initial", "focus", "expanded", "closed"] {
            match state {
                "focus" => {
                    model.set_focus(FullscreenFocus::Timeline);
                    model.selected_id = failed;
                }
                "expanded" | "closed" => model.set_selected_fold(state == "closed"),
                _ => {}
            }
            let text = render_text(&mut model, 44, 8);
            assert!(
                text.contains("失败")
                    && text.contains("fixtures/approval.txt:")
                    && text.contains("file or directory"),
                "{preset} {state}: {text}"
            );
            assert_eq!(
                text.contains("链路"),
                preset == "debug" && state == "expanded",
                "{preset} {state}: {text}"
            );
            if preset != "debug" {
                assert_eq!(text.matches("file or directory").count(), 1);
            }
        }
    }
}

// Default type counts, failures, expansion and selection

#[test]
fn default_first_call_shows_stable_type_count_only() {
    for width in [120u16, 60, 44, 32] {
        let mut model = PresentationModel::new();
        model.set_display_preset(Some("default"));
        model.set_display_items(&preset_items("default"));
        model.apply(&ev(
            1,
            kind::TOOL_CALL,
            json!({
                "callId": "r1",
                "name": "read",
                "view": {"card": "read", "title": "Read src/secret.rs", "path": "src/secret.rs"}
            }),
        ));
        let out = render_text(&mut model, width, 12);
        assert!(out.contains("读取 × 1"), "width={width}: {out}");
        assert!(
            !out.contains("src/secret.rs")
                && !out.contains("Read src/secret")
                && !out.contains("运行中"),
            "width={width}: header leaks target/in-progress: {out}"
        );
        let header_rows = out.lines().filter(|l| l.contains("读取")).count();
        assert_eq!(header_rows, 1, "width={width}: one header row: {out}");
        for line in out.lines() {
            assert!(
                UnicodeWidthStr::width(line) <= width as usize,
                "width={width}: overflow {line:?}"
            );
        }
    }
}

#[test]
fn default_mixed_run_counts_by_first_appearance_and_is_stable() {
    let mut model = PresentationModel::new();
    model.set_display_preset(Some("default"));
    model.set_display_items(&preset_items("default"));
    let mut seq = 1u32;
    for i in 0..6u32 {
        model.apply(&ev(
            seq,
            kind::TOOL_CALL,
            json!({"callId": format!("r{i}"), "name": "read", "turn": 1, "step": 1,
                "view": {"card": "read", "title": format!("Read src/f{i}.rs"), "path": format!("src/f{i}.rs")}}),
        ));
        seq += 1;
        if i == 2 {
            model.apply(&ev(
                seq,
                kind::STEP,
                json!({"turn": 1, "step": 2, "boundary": "start"}),
            ));
            seq += 1;
            model.apply(&runtime_context_event(seq, "[context] note"));
            seq += 1;
        }
    }
    for i in 0..4u32 {
        model.apply(&ev(
            seq,
            kind::TOOL_CALL,
            json!({"callId": format!("b{i}"), "name": "bash", "turn": 1, "step": 2,
                "view": {"card": "terminal", "title": format!("echo secret-{i}")}}),
        ));
        seq += 1;
    }
    model.apply(&ev(
        seq,
        kind::TOOL_CALL,
        json!({"callId": "g1", "name": "glob", "turn": 1, "step": 2,
            "view": {"card": "generic", "kind": "search", "title": "glob **/*.rs"}}),
    ));
    seq += 1;
    model.apply(&ev(
        seq,
        kind::STEP,
        json!({"turn": 1, "step": 2, "boundary": "end"}),
    ));

    let collapsed = render_text(&mut model, 120, 16);
    assert!(
        collapsed.contains("读取 × 6   · 执行 × 4   · 浏览 × 1"),
        "{collapsed}"
    );
    assert!(
        !collapsed.contains("echo secret") && !collapsed.contains("src/f0.rs"),
        "{collapsed}"
    );
    // Out-of-order results must not recount or reorder type labels.
    for i in [4u32, 0, 5, 2, 1, 3] {
        model.apply(&ev(
            seq,
            kind::TOOL_RESULT,
            json!({"callId": format!("r{i}"), "name": "read", "turn": 1, "step": 1, "isError": false,
                "view": {"card": "read", "title": format!("Read src/f{i}.rs"), "path": format!("src/f{i}.rs"),
                    "lines": [{"number": 1, "text": format!("body-{i}")}]}}),
        ));
        seq += 1;
    }
    for i in [2u32, 0, 3, 1] {
        model.apply(&ev(
            seq,
            kind::TOOL_RESULT,
            json!({"callId": format!("b{i}"), "name": "bash", "turn": 1, "step": 2, "isError": false,
                "view": {"card": "terminal", "title": format!("echo secret-{i}"), "output": "ok", "exitCode": 0}}),
        ));
        seq += 1;
    }
    model.apply(&ev(
        seq,
        kind::TOOL_RESULT,
        json!({"callId": "g1", "name": "glob", "turn": 1, "step": 2, "isError": false,
            "view": {"card": "search", "shape": "paths", "paths": ["src/a.rs"], "total": 1}}),
    ));
    let after = render_text(&mut model, 120, 16);
    assert!(
        after.contains("读取 × 6   · 执行 × 4   · 浏览 × 1"),
        "glob/result drift or recount: {after}"
    );
    for width in [60u16, 44, 32] {
        let narrow = render_text(&mut model, width, 16);
        let header = narrow
            .lines()
            .find(|l| l.contains("读取"))
            .unwrap_or_default();
        assert!(
            !header.contains("echo") && !header.contains("src/"),
            "width={width}: {header:?}"
        );
        let count = narrow.lines().filter(|l| l.contains("读取 ×")).count();
        assert_eq!(count, 1, "width={width}: single-line header: {narrow}");
    }
    model.rebuild_projection();
    assert_eq!(render_text(&mut model, 120, 16), after);
}

#[test]
fn write_edit_glob_web_fetch_have_stable_distinct_types() {
    let mut model = PresentationModel::new();
    model.set_display_preset(Some("default"));
    model.set_display_items(&preset_items("default"));
    let cases = [
        (
            "read",
            json!({"card": "generic", "kind": "read", "title": "Read a"}),
            json!({"card": "read", "path": "a", "lines": []}),
            "读取",
        ),
        (
            "write_file",
            json!({"card": "generic", "title": "write_file"}),
            json!({"card": "generic", "content": [{"type": "text", "text": "ok"}]}),
            "写入",
        ),
        (
            "edit",
            json!({"card": "diff", "title": "Edit"}),
            json!({"card": "diff", "diffs": []}),
            "修改",
        ),
        (
            "glob",
            json!({"card": "generic", "kind": "search", "title": "glob"}),
            json!({"card": "search", "shape": "paths", "paths": ["a"], "total": 1}),
            "浏览",
        ),
        (
            "web_fetch",
            json!({"card": "generic", "kind": "fetch", "title": "fetch"}),
            json!({"card": "web", "kind": "fetch", "url": "https://x"}),
            "打开",
        ),
    ];
    let mut seq = 1u32;
    for (i, (name, call_view, result_view, _)) in cases.iter().enumerate() {
        model.apply(&ev(
            seq,
            kind::TOOL_CALL,
            json!({"callId": format!("c{i}"), "name": name, "view": call_view}),
        ));
        seq += 1;
        model.apply(&ev(
            seq,
            kind::TOOL_RESULT,
            json!({"callId": format!("c{i}"), "name": name, "isError": false, "view": result_view}),
        ));
        seq += 1;
    }
    let out = render_text(&mut model, 120, 12);
    assert!(
        out.contains("读取 × 1   · 写入 × 1   · 修改 × 1   · 浏览 × 1   · 打开 × 1"),
        "{out}"
    );
}

#[test]
fn failure_splits_successful_runs_and_keeps_reason_in_place() {
    let mut model = PresentationModel::new();
    model.set_display_preset(Some("default"));
    model.set_display_items(&preset_items("default"));
    model.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "r1", "name": "read", "view": {"card": "read", "path": "a.rs"}}),
    ));
    model.apply(&ev(2, kind::TOOL_RESULT, json!({"callId": "r1", "name": "read", "isError": false, "view": {"card": "read", "path": "a.rs", "lines": []}})));
    model.apply(&ev(
        3,
        kind::TOOL_CALL,
        json!({"callId": "r2", "name": "read", "view": {"card": "read", "path": "b.rs"}}),
    ));
    let running = render_text(&mut model, 100, 12);
    assert!(running.contains("读取 × 2"), "{running}");
    model.apply(&ev(
        4,
        kind::TOOL_RESULT,
        json!({"callId": "r2", "name": "read", "isError": true,
        "view": {"card": "generic", "content": [{"type": "text", "text": "permission denied"}]}}),
    ));
    let failed = render_text(&mut model, 100, 12);
    assert!(
        failed.contains("读取 × 1") && failed.contains("read · 失败"),
        "{failed}"
    );
    assert!(
        failed.contains("permission denied"),
        "reason hidden: {failed}"
    );
    model.apply(&ev(
        5,
        kind::TOOL_CALL,
        json!({"callId": "r3", "name": "read", "view": {"card": "read", "path": "c.rs"}}),
    ));
    model.apply(&ev(6, kind::TOOL_RESULT, json!({"callId": "r3", "name": "read", "isError": false, "view": {"card": "read", "path": "c.rs", "lines": []}})));
    let after = render_text(&mut model, 100, 12);
    assert_eq!(after.matches("读取 × 1").count(), 2, "{after}");
    assert!(after.contains("permission denied"), "{after}");
    assert_eq!(after.matches("permission denied").count(), 1, "{after}");
}

#[test]
fn hidden_unknown_event_does_not_split_run() {
    let mut model = PresentationModel::new();
    model.set_display_preset(Some("default"));
    let mut items = preset_items("default");
    items.insert("unknownFallback".into(), false);
    model.set_display_items(&items);
    model.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "r1", "name": "read", "view": {"card": "read", "path": "r1.rs"}}),
    ));
    model.apply(&ev(2, kind::TOOL_RESULT, json!({"callId": "r1", "name": "read", "isError": false, "view": {"card": "read", "path": "r1.rs", "lines": []}})));
    let mut unknown = ev(3, "plugin:other/event", json!({"text": "unrecognized"}));
    unknown.display = Some(crate::dto::DisplayHint {
        item: Some("unknownFallback".into()),
        label: Some("Unknown event".into()),
        body: Some("unrecognized".into()),
        raw: None,
        node: None,
        title: None,
    });
    model.apply(&unknown);
    model.apply(&ev(
        4,
        kind::TOOL_CALL,
        json!({"callId": "r2", "name": "read", "view": {"card": "read", "path": "r2.rs"}}),
    ));
    model.apply(&ev(5, kind::TOOL_RESULT, json!({"callId": "r2", "name": "read", "isError": false, "view": {"card": "read", "path": "r2.rs", "lines": []}})));
    let out = render_text(&mut model, 100, 12);
    assert!(out.contains("读取 × 2"), "{out}");
}

#[test]
fn expanded_group_live_append_result_and_output_keep_fold_and_anchor() {
    let mut model = PresentationModel::new();
    model.set_display_preset(Some("default"));
    model.set_display_items(&preset_items("default"));
    model.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId": "r1", "name": "read", "view": {"card": "read", "path": "a.rs"}}),
    ));
    model.apply(&ev(2, kind::TOOL_RESULT, json!({"callId": "r1", "name": "read", "isError": false, "view": {"card": "read", "path": "a.rs", "lines": [{"number": 1, "text": "a"}]}})));
    model.apply(&ev(
        3,
        kind::TOOL_CALL,
        json!({"callId": "b1", "name": "bash", "view": {"card": "terminal", "title": "tail -f"}}),
    ));
    let _ = model.viewport(80, 16);
    model.set_focus(FullscreenFocus::Timeline);
    let header = model
        .entries
        .iter()
        .find(|e| e.group_header)
        .unwrap()
        .primary_id();
    model.selected_id = Some(header);
    model.toggle_selected_fold();
    let expanded = render_text(&mut model, 80, 16);
    assert!(expanded.contains("▾ 读取 × 1   · 执行 × 1"), "{expanded}");
    assert!(!model.follow, "manual expansion pauses follow");
    assert_eq!(model.anchor.as_ref().map(|a| a.node_id), Some(header));
    // New call joins the expanded group in place.
    model.apply(&ev(
        4,
        kind::TOOL_CALL,
        json!({"callId": "r2", "name": "read", "view": {"card": "read", "path": "b.rs"}}),
    ));
    let after_call = render_text(&mut model, 80, 16);
    assert!(
        after_call.contains("▾ 读取 × 2   · 执行 × 1"),
        "{after_call}"
    );
    assert_eq!(model.anchor.as_ref().map(|a| a.node_id), Some(header));
    assert!(!model.follow);
    // Live job output refreshes the expanded card.
    let mut reg = ev(
        6,
        kind::JOB_REGISTERED,
        json!({
            "jobId": "j1", "owner": "parent", "kind": "bash", "label": "tail -f", "startedAt": 1.0,
            "toolCall": {"callId": "b1", "rootCallId": "b1"}
        }),
    );
    reg.seq = 6;
    model.apply(&reg);
    if model.session_id.is_none() {
        model.session_id = Some("parent".to_string());
    }
    let output_payload = json!({
        "sessionId": "parent", "generation": 1, "jobId": "j1", "jobOwner": "parent",
        "jobKind": "bash", "jobLabel": "tail -f",
        "chunks": [{"at": 0, "text": "STREAM-LINE-1\n", "channel": "stdout"}],
        "fromTotal": 0, "toTotal": 15, "lossy": false, "channels": ["stdout"]
    });
    let batch = crate::work_surfaces::parse_job_output(&output_payload).expect("job output batch");
    model.apply_job_output(&batch);
    let live = render_text(&mut model, 80, 20);
    assert!(
        live.contains("STREAM-LINE-1"),
        "live output missing: {live}"
    );
    assert!(live.contains("▾ 读取 × 2   · 执行 × 1"), "{live}");
    assert!(!model.follow);
    assert_eq!(model.anchor.as_ref().map(|a| a.node_id), Some(header));
}

#[test]
fn header_click_toggles_the_group() {
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    let mut model = PresentationModel::new();
    model.set_display_preset(Some("default"));
    model.set_display_items(&preset_items("default"));
    for (seq, cid) in [(1, "r1"), (3, "r2")] {
        model.apply(&ev(
            seq,
            kind::TOOL_CALL,
            json!({"callId": cid, "name": "read", "view": {"card": "read", "path": "a.rs"}}),
        ));
        model.apply(&ev(seq + 1, kind::TOOL_RESULT, json!({"callId": cid, "name": "read", "isError": false, "view": {"card": "read", "path": "a.rs", "lines": []}})));
    }
    model.set_focus(FullscreenFocus::Timeline);
    model.set_timeline_rect(Some(Rect::new(0, 0, 80, 20)));
    let vp = model.viewport(80, 20);
    let row = vp
        .rows
        .iter()
        .position(|l| l.to_string().contains("读取 × 2"))
        .unwrap();
    assert!(model.entries[0].collapsed);
    let click = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 0,
        row: row as u16,
        modifiers: crossterm::event::KeyModifiers::NONE,
    };
    assert!(Gesture::default().click(&mut model, click));
    assert!(
        !model
            .entries
            .iter()
            .find(|e| e.group_header)
            .unwrap()
            .collapsed,
        "click expands"
    );
    let vp = model.viewport(80, 20);
    let row = vp
        .rows
        .iter()
        .position(|l| l.to_string().contains("读取 × 2"))
        .unwrap();
    let click = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 0,
        row: row as u16,
        modifiers: crossterm::event::KeyModifiers::NONE,
    };
    assert!(Gesture::default().click(&mut model, click));
    assert!(
        model
            .entries
            .iter()
            .find(|e| e.group_header)
            .unwrap()
            .collapsed,
        "second click collapses"
    );
}

#[test]
fn long_reply_selection_covers_internal_blank_lines_not_message_gap() {
    let mut model = PresentationModel::new();
    model.set_display_preset(Some("default"));
    model.set_display_items(&preset_items("default"));
    model.apply(&ev(1, kind::USER_MESSAGE, json!({"content": "question"})));
    model.apply(&ev(
        2,
        kind::ASSISTANT_MESSAGE,
        json!({"content": "第一段\n\n第二段\n\n```\ncode\n```\n\n第四段"}),
    ));
    model.apply(&ev(3, kind::USER_MESSAGE, json!({"content": "next"})));
    let assistant = model
        .nodes
        .iter()
        .find(|n| n.kind == FullscreenNodeKind::Assistant)
        .map(|n| n.id)
        .unwrap();
    model.set_focus(FullscreenFocus::Timeline);
    model.selected_id = Some(assistant);
    model.follow = false;
    let vp = model.viewport(60, 24);
    let selected_bg = crate::theme::selection_row_bg();
    let mut internal_blank_selected = false;
    let mut leading_gap_unselected = true;
    for (line, id) in vp.rows.iter().zip(&vp.row_node_ids) {
        let text = line.to_string();
        if text.trim().is_empty() || text.trim() == "▍" {
            if *id == Some(assistant) {
                internal_blank_selected |= line.style.bg == Some(selected_bg)
                    || line.spans.iter().any(|s| s.style.bg == Some(selected_bg));
            } else if id.is_none() {
                leading_gap_unselected &= line.style.bg != Some(selected_bg)
                    && line.spans.iter().all(|s| s.style.bg != Some(selected_bg));
            }
        }
    }
    assert!(
        internal_blank_selected,
        "internal blank line not covered: {vp:?}"
    );
    assert!(leading_gap_unselected, "message gap got selected: {vp:?}");
}

fn group_running_model() -> PresentationModel {
    let mut model = PresentationModel::new();
    model.set_display_preset(Some("default"));
    model.set_display_items(&preset_items("default"));
    model.apply(&ev(1, kind::TURN, json!({"turn": 1, "boundary": "start"})));
    model.apply(&ev(
        2,
        kind::USER_MESSAGE,
        json!({"content": "group fold check"}),
    ));
    model
}

fn add_read_pair(model: &mut PresentationModel, seq: u32, id: &str, path: &str) {
    model.apply(&ev(
        seq,
        kind::TOOL_CALL,
        json!({"turn": 1, "step": 1, "callId": id, "name": "read",
            "view": {"card": "read", "path": path}}),
    ));
    model.apply(&ev(
        seq + 1,
        kind::TOOL_RESULT,
        json!({"turn": 1, "step": 1, "callId": id, "name": "read", "isError": false,
            "view": {"card": "read", "path": path,
                "lines": [{"number": 1, "text": format!("body of {path}")}], "totalLines": 1}}),
    ));
}

fn nested_group_entry(model: &PresentationModel) -> (usize, u64) {
    model
        .entries
        .iter()
        .enumerate()
        .find(|(_, entry)| entry.group_header && entry.group_verb.is_some())
        .map(|(idx, entry)| (idx, entry.primary_id()))
        .expect("nested group header")
}

#[test]
fn appending_same_type_keeps_open_member_details_visible() {
    let mut model = group_running_model();
    add_read_pair(&mut model, 3, "r1", "src/a.rs");
    model.apply(&ev(
        5,
        kind::TOOL_CALL,
        json!({"turn": 1, "step": 1, "callId": "b1", "name": "bash",
            "view": {"card": "terminal", "title": "sleep 5"}}),
    ));
    add_read_pair(&mut model, 7, "r2", "src/b.rs");
    let _ = model.viewport(100, 24);
    let parent = model
        .entries
        .iter()
        .find(|entry| entry.group_header && entry.group_verb.is_none())
        .expect("parent header")
        .primary_id();
    model.selected_id = Some(parent);
    model.toggle_selected_fold();
    let before = render_text(&mut model, 100, 24);
    assert!(before.contains("body of src/b.rs"), "{before}");
    model.apply(&ev(
        9,
        kind::TOOL_CALL,
        json!({"turn": 1, "step": 1, "callId": "r3", "name": "read",
            "view": {"card": "read", "path": "src/c.rs"}}),
    ));
    let (nested_idx, _) = nested_group_entry(&model);
    assert!(
        !model.entries[nested_idx].collapsed,
        "new same-type subgroup must preserve the open member: {:?}",
        render_text(&mut model, 100, 24)
    );
    let after = render_text(&mut model, 100, 24);
    assert!(after.contains("body of src/b.rs"), "{after}");
    assert!(after.contains("src/c.rs"), "{after}");
}

#[test]
fn expanded_secondary_group_keeps_focus_and_anchor_across_append_and_results() {
    let mut model = group_running_model();
    add_read_pair(&mut model, 3, "r1", "src/a.rs");
    model.apply(&ev(
        5,
        kind::TOOL_CALL,
        json!({"turn": 1, "step": 1, "callId": "b1", "name": "bash",
            "view": {"card": "terminal", "title": "sleep 5"}}),
    ));
    model.apply(&ev(
        7,
        kind::TOOL_CALL,
        json!({"turn": 1, "step": 1, "callId": "r2", "name": "read",
            "view": {"card": "read", "path": "src/b.rs"}}),
    ));
    model.apply(&ev(
        8,
        kind::TOOL_CALL,
        json!({"turn": 1, "step": 1, "callId": "r3", "name": "read",
            "view": {"card": "read", "path": "src/c.rs"}}),
    ));
    let _ = model.viewport(100, 24);
    let parent = model
        .entries
        .iter()
        .find(|entry| entry.group_header && entry.group_verb.is_none())
        .expect("parent header")
        .primary_id();
    model.selected_id = Some(parent);
    model.toggle_selected_fold();
    let (nested_idx, nested_primary) = nested_group_entry(&model);
    let _ = nested_idx;
    model.selected_id = Some(nested_primary);
    model.toggle_selected_fold();
    model.anchor = Some(StableAnchor {
        node_id: nested_primary,
        row_offset: 0,
        viewport_offset: 0,
    });
    model.follow = false;
    let _ = render_text(&mut model, 100, 24);
    model.apply(&ev(
        9,
        kind::TOOL_CALL,
        json!({"turn": 1, "step": 1, "callId": "r4", "name": "read",
            "view": {"card": "read", "path": "src/d.rs"}}),
    ));
    let (idx, _) = nested_group_entry(&model);
    assert!(
        !model.entries[idx].collapsed,
        "secondary group collapsed on append"
    );
    assert_eq!(model.selected_id, Some(nested_primary));
    assert_eq!(
        model.anchor.as_ref().map(|anchor| anchor.node_id),
        Some(nested_primary)
    );
    // Out-of-order results must keep the same expanded secondary group and focus.
    model.apply(&ev(
        10,
        kind::TOOL_RESULT,
        json!({"turn": 1, "step": 1, "callId": "r3", "name": "read", "isError": false,
            "view": {"card": "read", "path": "src/c.rs",
                "lines": [{"number": 1, "text": "body of src/c.rs"}], "totalLines": 1}}),
    ));
    model.apply(&ev(
        11,
        kind::TOOL_RESULT,
        json!({"turn": 1, "step": 1, "callId": "r2", "name": "read", "isError": false,
            "view": {"card": "read", "path": "src/b.rs",
                "lines": [{"number": 1, "text": "body of src/b.rs"}], "totalLines": 1}}),
    ));
    let (idx, _) = nested_group_entry(&model);
    assert!(
        !model.entries[idx].collapsed,
        "secondary group collapsed on results"
    );
    assert_eq!(model.selected_id, Some(nested_primary));
    assert_eq!(
        model.anchor.as_ref().map(|anchor| anchor.node_id),
        Some(nested_primary)
    );
    let text = render_text(&mut model, 100, 24);
    assert!(
        text.contains("src/b.rs") && text.contains("src/c.rs") && text.contains("src/d.rs"),
        "{text}"
    );
}

#[test]
fn closing_parent_stays_closed_when_output_continues() {
    let mut model = group_running_model();
    add_read_pair(&mut model, 3, "r1", "src/a.rs");
    model.apply(&ev(
        5,
        kind::TOOL_CALL,
        json!({"turn": 1, "step": 1, "callId": "b1", "name": "bash",
            "view": {"card": "terminal", "title": "tail -f"}}),
    ));
    add_read_pair(&mut model, 7, "r2", "src/b.rs");
    model.apply(&ev(
        9,
        kind::TOOL_CALL,
        json!({"turn": 1, "step": 1, "callId": "r3", "name": "read",
            "view": {"card": "read", "path": "src/c.rs"}}),
    ));
    let _ = model.viewport(100, 24);
    let parent = model
        .entries
        .iter()
        .find(|entry| entry.group_header && entry.group_verb.is_none())
        .expect("parent header")
        .primary_id();
    model.selected_id = Some(parent);
    model.toggle_selected_fold();
    let (nested, _) = nested_group_entry(&model);
    model.selected_id = Some(model.entries[nested].primary_id());
    model.toggle_selected_fold();
    // Simulate an old visible child detail state before the parent is closed.
    let r2_node = model
        .nodes
        .iter_mut()
        .find(|node| node.call_id.as_deref() == Some("r2"))
        .expect("r2 node");
    r2_node.collapsed = false;
    r2_node.fold_touched = true;
    model.selected_id = Some(parent);
    model.toggle_selected_fold();
    let closed_parent_index = model
        .entries
        .iter()
        .position(|entry| entry.primary_id() == parent)
        .expect("parent entry");
    assert!(model.entries[closed_parent_index].collapsed);
    // New call + live job output arrive while the parent is explicitly closed.
    model.apply(&ev(
        11,
        kind::TOOL_CALL,
        json!({"turn": 1, "step": 1, "callId": "r4", "name": "read",
            "view": {"card": "read", "path": "src/d.rs"}}),
    ));
    model.apply(&ev(
        12,
        kind::JOB_REGISTERED,
        json!({"jobId": "j1", "owner": "parent", "kind": "bash", "label": "tail -f",
            "startedAt": 1.0, "toolCall": {"callId": "b1", "rootCallId": "b1"}}),
    ));
    if model.session_id.is_none() {
        model.session_id = Some("parent".to_string());
    }
    let payload = json!({
        "sessionId": "parent", "generation": 1, "jobId": "j1", "jobOwner": "parent",
        "jobKind": "bash", "jobLabel": "tail -f",
        "chunks": [{"at": 0, "text": "STREAM\n", "channel": "stdout"}],
        "fromTotal": 0, "toTotal": 7, "lossy": false, "channels": ["stdout"]
    });
    let batch = crate::work_surfaces::parse_job_output(&payload).expect("job output");
    model.apply_job_output(&batch);
    let closed_parent_index = model
        .entries
        .iter()
        .position(|entry| entry.primary_id() == parent)
        .expect("parent entry after output");
    assert!(
        model.entries[closed_parent_index].collapsed,
        "closed parent reopened: {:?}",
        render_text(&mut model, 100, 24)
    );
    let text = render_text(&mut model, 100, 24);
    assert!(
        !text.contains("body of src/b.rs") && !text.contains("STREAM"),
        "{text}"
    );
    assert!(
        text.contains("读取 × 4") || text.contains("读取 ×"),
        "{text}"
    );
}

#[test]
fn first_member_failure_keeps_expansion_and_reason_in_place() {
    let mut model = group_running_model();
    model.apply(&ev(
        3,
        kind::TOOL_CALL,
        json!({"turn": 1, "step": 1, "callId": "r1", "name": "read",
            "view": {"card": "read", "path": "src/a.rs"}}),
    ));
    model.apply(&ev(
        4,
        kind::TOOL_CALL,
        json!({"turn": 1, "step": 1, "callId": "b1", "name": "bash",
            "view": {"card": "terminal", "title": "sleep 5"}}),
    ));
    let _ = model.viewport(100, 24);
    let parent = model
        .entries
        .iter()
        .find(|entry| entry.group_header && entry.group_verb.is_none())
        .expect("parent header")
        .primary_id();
    model.selected_id = Some(parent);
    model.toggle_selected_fold();
    let before = render_text(&mut model, 100, 24);
    assert!(
        before.contains("src/a.rs") && before.contains("sleep 5"),
        "{before}"
    );
    model.apply(&ev(
        5,
        kind::TOOL_RESULT,
        json!({"turn": 1, "step": 1, "callId": "r1", "name": "read", "isError": true,
            "view": {"card": "generic", "content": [{"type": "text", "text": "permission denied"}]}}),
    ));
    assert!(model.entries.iter().any(|e| e.group_header && !e.collapsed));
    let after = render_text(&mut model, 100, 24);
    assert!(after.contains("read · 失败"), "{after}");
    assert!(after.contains("permission denied"), "{after}");
    let reason_row = after
        .lines()
        .position(|line| line.contains("permission denied"))
        .expect("reason row");
    let bash_row = after
        .lines()
        .position(|line| line.contains("sleep 5"))
        .expect("bash row");
    assert!(
        reason_row < bash_row,
        "failure reason moved from its place: {after}"
    );
}

#[test]
fn page_up_then_live_output_keeps_top_rows() {
    let mut model = PresentationModel::new();
    model.set_display_preset(Some("default"));
    model.set_display_items(&preset_items("default"));
    for turn in 1..=8u32 {
        let base = (turn - 1) * 4 + 1;
        model.apply(&ev(base, kind::TURN, json!({"turn": turn})));
        model.apply(&ev(
            base + 1,
            kind::USER_MESSAGE,
            json!({"content": format!("q{turn}")}),
        ));
        let body = (0..10)
            .map(|i| format!("a{turn} line {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        model.apply(&ev(
            base + 2,
            kind::ASSISTANT_MESSAGE,
            json!({"content": body}),
        ));
        model.apply(&ev(
            base + 3,
            kind::TURN,
            json!({"turn": turn, "reason": {"kind": "completed"}}),
        ));
    }
    let _ = model.viewport(100, 10);
    model.set_focus(FullscreenFocus::Timeline);
    model.page(-1);
    let before = model.viewport(100, 10);
    assert!(!model.follow, "page up must pause follow");
    assert!(before.scrollbar.top > 0, "fixture must be scrolled");
    let before_rows: Vec<String> = before
        .rows
        .iter()
        .take(6)
        .map(ToString::to_string)
        .collect();
    model.apply(&ev(41, kind::TURN, json!({"turn": 9, "boundary": "start"})));
    model.apply(&ev(
        22,
        kind::STEP,
        json!({"turn": 6, "step": 1, "boundary": "start"}),
    ));
    model.apply(&ev(
        23,
        kind::TOOL_CALL,
        json!({"turn": 6, "step": 1, "callId": "r1", "name": "read",
        "view": {"card": "read", "path": "src/live.rs"}}),
    ));
    model.apply(&ev(44, kind::TOOL_RESULT, json!({"turn": 9, "step": 1, "callId": "r1", "name": "read", "isError": false,
        "view": {"card": "read", "path": "src/live.rs", "lines": [{"number": 1, "text": "live body"}]}})));
    let after = model.viewport(100, 10);
    let after_rows: Vec<String> = after.rows.iter().take(6).map(ToString::to_string).collect();
    assert!(!model.follow, "live output must not resume follow");
    assert_eq!(before_rows, after_rows, "top rows moved after live output");
    assert_eq!(before.scrollbar.top, after.scrollbar.top);
}

#[test]
fn cross_step_mixed_calls_keep_one_group_live_and_history() {
    let mut items = preset_items("default");
    items.insert("unknownFallback".into(), false);
    let mut events = Vec::new();
    let mut seq = 1u32;
    macro_rules! push {
        ($kind_name:expr, $payload:expr $(,)?) => {{
            events.push(ev(seq, $kind_name, $payload));
            seq += 1;
        }};
    }
    push!(kind::TURN, json!({"turn": 1, "boundary": "start"}));
    push!(kind::USER_MESSAGE, json!({"content": "四步混合检查"}));
    push!(
        kind::STEP,
        json!({"turn": 1, "step": 1, "boundary": "start"}),
    );
    push!(
        "hook/invoked",
        json!({"turn": 1, "point": "PreToolUse", "handlerId": "safe-probe"}),
    );
    push!(
        "hook/result",
        json!({"turn": 1, "point": "PreToolUse", "handlerId": "safe-probe", "decision": "pass", "exitCode": 0}),
    );
    for (cid, cmd) in [("b1", "echo step-b1")] {
        push!(
            kind::TOOL_CALL,
            json!({"turn":1,"step":1,"callId":cid,"name":"bash","view":{"card":"terminal","title":cmd}}),
        );
        push!(
            kind::TOOL_RESULT,
            json!({"turn":1,"step":1,"callId":cid,"name":"bash","isError":false,"view":{"card":"terminal","title":cmd,"output":"ok","exitCode":0}}),
        );
    }
    push!(
        kind::TOOL_CALL,
        json!({"turn":1,"step":1,"callId":"g1","name":"glob","view":{"card":"generic","kind":"search","title":"glob src/**/*.rs"}}),
    );
    push!(
        kind::TOOL_RESULT,
        json!({"turn":1,"step":1,"callId":"g1","name":"glob","isError":false,"view":{"card":"search","shape":"paths","paths":["src/a.rs"],"total":1}}),
    );
    push!(kind::STEP, json!({"turn": 1, "step": 1, "boundary": "end"}));
    events.push(ev(
        seq,
        kind::ASSISTANT_MESSAGE,
        json!({"thinking": "step 2 隐藏思考"}),
    ));
    seq += 1;
    events.push(runtime_context_event(
        seq,
        "[working-directory:current] src",
    ));
    seq += 1;
    push!(
        kind::STEP,
        json!({"turn": 1, "step": 2, "boundary": "start"}),
    );
    for (cid, path) in [("r1", "src/r1.rs"), ("r2", "src/r2.rs")] {
        push!(
            kind::TOOL_CALL,
            json!({"turn":1,"step":2,"callId":cid,"name":"read","view":{"card":"read","path":path}}),
        );
        push!(
            kind::TOOL_RESULT,
            json!({"turn":1,"step":2,"callId":cid,"name":"read","isError":false,"view":{"card":"read","path":path,"lines":[]}}),
        );
    }
    for cid in ["b2", "b3"] {
        let cmd = format!("echo step-{cid}");
        push!(
            kind::TOOL_CALL,
            json!({"turn":1,"step":2,"callId":cid,"name":"bash","view":{"card":"terminal","title":cmd}}),
        );
        push!(
            kind::TOOL_RESULT,
            json!({"turn":1,"step":2,"callId":cid,"name":"bash","isError":false,"view":{"card":"terminal","title":cmd,"output":"ok","exitCode":0}}),
        );
    }
    push!(kind::STEP, json!({"turn": 1, "step": 2, "boundary": "end"}));
    push!(
        kind::STEP,
        json!({"turn": 1, "step": 3, "boundary": "start"}),
    );
    for (cid, path) in [("r3", "src/r3.rs"), ("r4", "src/r4.rs")] {
        push!(
            kind::TOOL_CALL,
            json!({"turn":1,"step":3,"callId":cid,"name":"read","view":{"card":"read","path":path}}),
        );
        push!(
            kind::TOOL_RESULT,
            json!({"turn":1,"step":3,"callId":cid,"name":"read","isError":false,"view":{"card":"read","path":path,"lines":[]}}),
        );
    }
    push!(
        kind::TOOL_CALL,
        json!({"turn":1,"step":3,"callId":"b4","name":"bash","view":{"card":"terminal","title":"echo step-b4"}}),
    );
    push!(
        kind::TOOL_RESULT,
        json!({"turn":1,"step":3,"callId":"b4","name":"bash","isError":false,"view":{"card":"terminal","title":"echo step-b4","output":"ok","exitCode":0}}),
    );
    push!(kind::STEP, json!({"turn": 1, "step": 3, "boundary": "end"}));
    push!(
        kind::STEP,
        json!({"turn": 1, "step": 4, "boundary": "start"}),
    );
    for (cid, path) in [("r5", "src/r5.rs"), ("r6", "src/r6.rs")] {
        push!(
            kind::TOOL_CALL,
            json!({"turn":1,"step":4,"callId":cid,"name":"read","view":{"card":"read","path":path}}),
        );
        push!(
            kind::TOOL_RESULT,
            json!({"turn":1,"step":4,"callId":cid,"name":"read","isError":false,"view":{"card":"read","path":path,"lines":[]}}),
        );
    }
    push!(kind::STEP, json!({"turn": 1, "step": 4, "boundary": "end"}));
    push!(
        kind::ASSISTANT_MESSAGE,
        json!({"content": "混合调用完成。"}),
    );
    push!(
        kind::TURN,
        json!({"turn": 1, "reason": {"kind": "completed"}}),
    );

    let mut live = PresentationModel::new();
    live.set_display_preset(Some("default"));
    live.set_display_items(&items);
    for event in &events {
        live.apply(event);
        let text = render_text(&mut live, 100, 24);
        let header_rows: Vec<&str> = text
            .lines()
            .filter(|line| {
                line.contains("×")
                    && (line.contains("执行") || line.contains("浏览") || line.contains("读取"))
            })
            .collect();
        assert!(
            header_rows.len() <= 1,
            "run split into multiple headers: {text}"
        );
        assert!(
            !text.contains("echo step")
                && !text.contains("src/r1.rs")
                && !text.contains("step 2 隐藏思考"),
            "collapsed run leaked details: {text}"
        );
    }
    let final_live = render_text(&mut live, 120, 30);
    assert!(
        final_live.contains("执行 × 4   · 浏览 × 1   · 思考 × 1   · 读取 × 6"),
        "{final_live}"
    );
    let header = live
        .entries
        .iter()
        .find(|entry| entry.group_header)
        .expect("one group header")
        .primary_id();
    live.selected_id = Some(header);
    live.toggle_selected_fold();
    let expanded = render_text(&mut live, 120, 30);
    for needle in [
        "echo step-b1",
        "glob src/**/*.rs",
        "src/r1.rs",
        "src/r2.rs",
        "src/r3.rs",
        "src/r4.rs",
        "src/r5.rs",
        "src/r6.rs",
    ] {
        assert!(
            expanded.contains(needle),
            "expanded run missing {needle}: {expanded}"
        );
    }

    let mut history = PresentationModel::new();
    history.set_display_preset(Some("default"));
    history.set_display_items(&items);
    history.begin_history_fold();
    for event in &events {
        history.apply(event);
    }
    history.end_history_fold();
    assert_eq!(render_text(&mut history, 120, 30), final_live);
    history.selected_id = Some(header);
    history.toggle_selected_fold();
    assert_eq!(render_text(&mut history, 120, 30), expanded);
    history.rebuild_projection();
    assert_eq!(render_text(&mut history, 120, 30), expanded);
}

#[test]
fn web_fetch_http_failure_splits_groups_and_stays_visible_live_and_history() {
    let events = vec![
        ev(1, kind::TURN, json!({"turn": 1, "boundary": "start"})),
        ev(2, kind::USER_MESSAGE, json!({"content": "抓取检查"})),
        ev(
            3,
            kind::TOOL_CALL,
            json!({"turn":1,"step":1,"callId":"r1","name":"read","view":{"card":"read","path":"a.rs"}}),
        ),
        ev(
            4,
            kind::TOOL_RESULT,
            json!({"turn":1,"step":1,"callId":"r1","name":"read","isError":false,"view":{"card":"read","path":"a.rs","lines":[]}}),
        ),
        ev(
            5,
            kind::TOOL_CALL,
            json!({"turn":1,"step":1,"callId":"w1","name":"web_fetch","view":{"card":"generic","kind":"fetch","title":"fetch https://x/404"}}),
        ),
        ev(
            6,
            kind::TOOL_RESULT,
            json!({"turn":1,"step":1,"callId":"w1","name":"web_fetch","isError":false,"view":{"card":"web","kind":"fetch","url":"https://x/404","statusCode":404}}),
        ),
        ev(
            7,
            kind::TOOL_CALL,
            json!({"turn":1,"step":1,"callId":"r2","name":"read","view":{"card":"read","path":"b.rs"}}),
        ),
        ev(
            8,
            kind::TOOL_RESULT,
            json!({"turn":1,"step":1,"callId":"r2","name":"read","isError":false,"view":{"card":"read","path":"b.rs","lines":[]}}),
        ),
        ev(
            9,
            kind::TOOL_CALL,
            json!({"turn":1,"step":1,"callId":"b1","name":"bash","view":{"card":"terminal","title":"echo tail"}}),
        ),
        ev(
            10,
            kind::TOOL_RESULT,
            json!({"turn":1,"step":1,"callId":"b1","name":"bash","isError":false,"view":{"card":"terminal","title":"echo tail","output":"tail","exitCode":0}}),
        ),
    ];
    let mut live = PresentationModel::new();
    live.set_display_preset(Some("default"));
    live.set_display_items(&preset_items("default"));
    for (idx, event) in events.iter().enumerate() {
        live.apply(event);
        if idx == 4 {
            assert!(render_text(&mut live, 100, 16).contains("读取 × 1   · 打开 × 1"));
        }
        if idx == 5 {
            let after = render_text(&mut live, 100, 16);
            assert!(
                after.contains("读取 × 1") && !after.contains("打开 × 1"),
                "404 included in group: {after}"
            );
            assert!(
                after.contains("HTTP 404") && after.contains("失败"),
                "404 hidden: {after}"
            );
        }
        if idx == 7 {
            let after = render_text(&mut live, 100, 16);
            assert_eq!(
                after
                    .lines()
                    .filter(|line| line.contains("×") && line.contains("读取"))
                    .count(),
                2,
                "404 did not split the group: {after}"
            );
            assert!(!after.contains("打开 × 1"), "{after}");
            assert!(after.contains("HTTP 404"), "{after}");
        }
    }
    let live_text = render_text(&mut live, 100, 16);
    assert!(live_text.contains("读取 × 1   · 执行 × 1"), "{live_text}");
    assert_eq!(live_text.matches("HTTP 404").count(), 1, "{live_text}");
    let header = live
        .entries
        .iter()
        .find(|entry| entry.group_header)
        .unwrap()
        .primary_id();
    live.selected_id = Some(header);
    live.toggle_selected_fold();
    let expanded = render_text(&mut live, 110, 24);
    assert!(
        expanded.contains("https://x/404") && expanded.contains("HTTP 404"),
        "{expanded}"
    );

    let mut history = PresentationModel::new();
    history.set_display_preset(Some("default"));
    history.set_display_items(&preset_items("default"));
    history.begin_history_fold();
    for event in &events {
        history.apply(event);
    }
    history.end_history_fold();
    assert_eq!(render_text(&mut history, 100, 16), live_text);
    history.rebuild_projection();
    assert_eq!(render_text(&mut history, 100, 16), live_text);
    history.selected_id = Some(header);
    history.toggle_selected_fold();
    assert_eq!(render_text(&mut history, 110, 24), expanded);
}

enum SpillOrder {
    SettledFirst,
    ResultFirst,
}

fn spilled_run(
    order: SpillOrder,
    status: &str,
    finished_at: u32,
    view: serde_json::Value,
    is_error: bool,
    history: bool,
) -> PresentationModel {
    let mut model = PresentationModel::new();
    model.set_display_preset(Some("default"));
    model.set_display_items(&preset_items("default"));
    model.session_id = Some("parent".into());
    if history {
        model.begin_history_fold();
    }
    add_read_pair(&mut model, 1, "a", "a.rs");
    let call =
        json!({"callId":"run","name":"bash","view":{"card":"terminal","title":"large-output"}});
    model.apply(&ev(3, kind::TOOL_CALL, call));
    let mut job = json!({"jobId":"j","owner":"parent","kind":"bash","label":"large-output","startedAt":1,
        "toolCall":{"callId":"run","rootCallId":"run"}});
    model.apply(&ev(4, kind::JOB_REGISTERED, job.clone()));
    let (result_seq, settled_seq) = match order {
        SpillOrder::SettledFirst => (6, 5),
        SpillOrder::ResultFirst => (5, 6),
    };
    let result = ev_t(
        result_seq,
        kind::TOOL_RESULT,
        6.0,
        json!({"callId":"run","name":"bash","isError":is_error,"view":view}),
    );
    if result_seq < settled_seq {
        model.apply(&result);
    }
    let batch = crate::work_surfaces::parse_job_output(&json!({
        "sessionId":"parent","generation":1,"jobId":"j","jobOwner":"parent","jobKind":"bash","jobLabel":"large-output",
        "chunks":[],"fromTotal":0,"toTotal":0,"lossy":false,"channels":[],"truncatedHead":true,"spillPaths":["/tmp/run.log"]
    })).unwrap();
    model.apply_job_output(&batch);
    job["status"] = json!(status);
    job["finishedAt"] = json!(finished_at);
    job["cause"] = json!("producer");
    job["producerReported"] = json!(true);
    model.apply(&ev(settled_seq, kind::JOB_SETTLED, job));
    if result_seq > settled_seq {
        model.apply(&result);
    }
    add_read_pair(&mut model, 7, "b", "b.rs");
    if history {
        model.end_history_fold();
    }
    model
}

fn assert_standalone_spill(mut model: PresentationModel) {
    let node = model
        .nodes
        .iter()
        .find(|n| n.call_id.as_deref() == Some("run"))
        .unwrap();
    assert!(!node.output_hints_only);
    for width in [36, 120] {
        let folded = render_text(&mut model, width, 30);
        assert!(folded.contains("large-output"), "{folded}");
        assert_eq!(folded.matches("读取 × 1").count(), 2, "{folded}");
    }
}

#[test]
fn promoted_spill_stays_standalone_when_job_finishes_by_result_time() {
    for finished_at in [6, 5] {
        let view = json!({"card":"generic","content":[{"type":"text","text":"[still running after 500ms; moved to background job j]"}]});
        assert_standalone_spill(spilled_run(
            SpillOrder::SettledFirst,
            "completed",
            finished_at,
            view,
            false,
            false,
        ));
    }
}

#[test]
fn promoted_terminal_spill_stays_standalone_when_settlement_follows_result() {
    for history in [false, true] {
        for finished_at in [6, 5] {
            let view = json!({"card":"terminal","title":"large-output","exitCode":0});
            let model = spilled_run(
                SpillOrder::ResultFirst,
                "completed",
                finished_at,
                view,
                false,
                history,
            );
            let node = model
                .nodes
                .iter()
                .find(|n| n.call_id.as_deref() == Some("run"))
                .unwrap();
            assert_eq!(node.promoted_job.as_deref(), Some("j"));
            assert_standalone_spill(model);
        }
    }
}

#[test]
fn abnormal_foreground_spill_stays_standalone() {
    for (status, exit, error) in [
        ("completed", 1, false),
        ("completed", 0, true),
        ("failed", 1, true),
        ("cancelled", 1, true),
    ] {
        let view = json!({"card":"terminal","title":"large-output","exitCode":exit});
        assert_standalone_spill(spilled_run(
            SpillOrder::SettledFirst,
            status,
            5,
            view,
            error,
            false,
        ));
    }
}

#[test]
fn foreground_spill_keeps_the_group_and_expanded_notice() {
    for history in [false, true] {
        for width in [36, 120] {
            let view = json!({"card":"terminal","title":"large-output","exitCode":0});
            let mut model = spilled_run(
                SpillOrder::SettledFirst,
                "completed",
                5,
                view,
                false,
                history,
            );
            let folded = render_text(&mut model, width, 30);
            assert!(
                folded.contains("读取 × 2") && folded.contains("执行 × 1"),
                "{folded}"
            );
            assert!(!folded.contains("落盘"), "{folded}");
            model.selected_id = model
                .entries
                .iter()
                .find(|e| e.group_header)
                .map(|e| e.primary_id());
            model.toggle_selected_fold();
            let expanded = render_text(&mut model, width, 30);
            assert!(
                expanded.contains("输出已落盘") && expanded.contains("已截断"),
                "{expanded}"
            );
            model.toggle_selected_fold();
            assert_eq!(render_text(&mut model, width, 30), folded);
        }
    }
}

#[test]
fn delivery_receipts_between_steps_keep_one_seven_tool_group() {
    let mut events = Vec::new();
    for (step, names) in [
        (1, &["bash", "glob"][..]),
        (2, &["write", "read", "grep"][..]),
        (3, &["read", "bash"][..]),
    ] {
        let mut push = |kind, data| events.push(ev(events.len() as u32 + 1, kind, data));
        push(kind::STEP, json!({"turn":1,"step":step,"boundary":"start"}));
        for name in names {
            let mut data =
                json!({"turn":1,"step":step,"name":name,"callId":format!("{step}-{name}")});
            push(kind::TOOL_CALL, data.clone());
            data["isError"] = json!(false);
            push(kind::TOOL_RESULT, data);
        }
        push(kind::STEP, json!({"turn":1,"step":step,"boundary":"end"}));
        if step < 3 {
            let seq = events.len() as u32 + 1;
            let mut receipt = ev(
                seq,
                "session-log-deepseek/delivery-accepted",
                json!({"sessionId":"s","throughSeq":seq-1}),
            );
            receipt.display = Some(crate::dto::DisplayHint {
                item: Some("sessionLifecycle".into()),
                label: Some(receipt.kind.clone()),
                raw: Some(receipt.payload.clone()),
                body: None,
                node: None,
                title: None,
            });
            events.push(receipt);
        }
    }
    for history in [false, true] {
        let mut model = PresentationModel::new();
        model.set_display_preset(Some("default"));
        model.set_display_items(&preset_items("default"));
        if history {
            model.begin_history_fold();
        }
        for event in &events {
            model.apply(event);
            if !history {
                let _ = model.viewport(100, 20);
            }
        }
        if history {
            model.end_history_fold();
        }
        let text = render_text(&mut model, 100, 20);
        assert_eq!(model.entries.len(), 1, "{text}");
        assert_eq!(model.entries[0].group_count, 7, "{text}");
    }
}

#[test]
fn thought_stream_counts_once_and_expands_in_place() {
    let mut model = PresentationModel::new();
    model.set_display_preset(Some("default"));
    model.set_display_items(&preset_items("default"));
    for (seq, kind, body) in [
        (1, kind::ASSISTANT_CHUNK, "alpha"),
        (2, kind::ASSISTANT_CHUNK, "alpha beta"),
        (3, kind::ASSISTANT_MESSAGE, "alpha beta"),
    ] {
        model.apply(&ev(seq, kind, json!({"thinking":body})));
        let frame = render_text(&mut model, 44, 7);
        assert!(
            frame.contains("思考 × 1") && !frame.contains("alpha"),
            "{frame}"
        );
    }
    model.selected_id = Some(model.entries[0].primary_id());
    model.toggle_selected_fold();
    let frame = render_text(&mut model, 44, 7);
    assert!(frame.contains("alpha beta"), "{frame}");
}

#[test]
fn thought_and_prose_share_an_event_but_only_prose_breaks_the_run() {
    for history in [false, true] {
        let mut model = PresentationModel::new();
        model.set_display_preset(Some("default"));
        let mut items = preset_items("default");
        items.insert("contextInjection".into(), false);
        model.set_display_items(&items);
        if history {
            model.begin_history_fold();
        }
        add_read_pair(&mut model, 1, "a", "a.rs");
        model.apply(&ev(
            3,
            kind::APPROVAL_REQUEST,
            json!({"key":"check","toolName":"read"}),
        ));
        model.apply(&ev(
            4,
            kind::APPROVAL_DECIDED,
            json!({"outcome":"allowed-once"}),
        ));
        let mut snapshot = ev(5, "workspace_changes", json!({"turn":1}));
        snapshot.display = Some(crate::dto::DisplayHint {
            item: Some("contextInjection".into()),
            label: Some("Workspace changes".into()),
            body: None,
            raw: None,
            node: None,
            title: None,
        });
        model.apply(&snapshot);
        if !history {
            model.apply(&ev(6, kind::ASSISTANT_CHUNK, json!({"thinking":"plan"})));
            model.apply(&ev(7, kind::ASSISTANT_CHUNK, json!({"content":"Next."})));
            let live = render_text(&mut model, 44, 7);
            assert!(
                live.contains("读取 × 1   · 思考 × 1") && live.contains("Next."),
                "{live}"
            );
        }
        model.apply(&ev(
            8,
            kind::ASSISTANT_MESSAGE,
            json!({"thinking":"plan","content":"Next."}),
        ));
        add_read_pair(&mut model, 9, "b", "b.rs");
        if history {
            model.end_history_fold();
        }
        let frame = render_text(&mut model, 44, 7);
        assert!(
            frame.contains("读取 × 1   · 思考 × 1") && !frame.contains("plan"),
            "{frame}"
        );
        assert_eq!(frame.matches("读取 × 1").count(), 2, "{frame}");
        assert!(
            frame.find("思考").unwrap() < frame.find("Next.").unwrap()
                && frame.find("Next.").unwrap() < frame.rfind("读取").unwrap(),
            "{frame}"
        );
        items.insert("thinking".into(), false);
        model.set_display_items(&items);
        let hidden = render_text(&mut model, 44, 7);
        assert!(
            !hidden.contains("思考") && hidden.matches("读取 × 1").count() == 2,
            "{hidden}"
        );
        items.insert("thinking".into(), true);
        model.set_display_items(&items);
        assert_eq!(render_text(&mut model, 44, 7), frame);
    }
}

#[test]
fn thoughts_stream_normally_outside_merged_display() {
    for (preset, merge, default) in [
        ("verbose", true, ThinkingDefault::Auto),
        ("debug", true, ThinkingDefault::Auto),
        ("default", false, ThinkingDefault::Auto),
        ("default", true, ThinkingDefault::Expanded),
        ("custom", true, ThinkingDefault::Auto),
    ] {
        let mut model = PresentationModel::new();
        model.set_display_preset(Some(preset));
        let mut items = preset_items("default");
        items.insert("mergeTools".into(), merge);
        model.set_display_items(&items);
        model.set_thinking_default(default, true);
        model.apply(&ev(
            1,
            kind::ASSISTANT_CHUNK,
            json!({"thinking":"stream body"}),
        ));
        let frame = render_text(&mut model, 44, 7);
        assert_eq!(frame.contains("stream body"), preset != "custom", "{frame}");
        assert_eq!(frame.contains("思考 × 1"), preset == "custom", "{frame}");
    }
}

#[test]
fn replaced_thought_leaves_the_live_group_as_in_replay() {
    let mut model = PresentationModel::new();
    model.set_display_preset(Some("default"));
    model.set_display_items(&preset_items("default"));
    model.apply(&ev(1, kind::ASSISTANT_MESSAGE, json!({"thinking":"old"})));
    add_read_pair(&mut model, 2, "read", "a.rs");
    let mut replacement = ev(4, kind::USER_MESSAGE, json!({"content":"compacted"}));
    replacement.surface_op = Some(json!({"op":"replace","startSeq":1,"endSeq":1}));
    replacement.source_event_seqs = Some(vec![1]);
    model.apply(&replacement);
    let live = render_text(&mut model, 80, 20);
    assert!(
        !live.contains("思考 ×") && live.contains("读取 × 1"),
        "{live}"
    );
    model.rebuild_projection();
    assert_eq!(live, render_text(&mut model, 80, 20));
}

#[test]
fn default_actions_survive_result_titles_and_count_unknown_calls() {
    let mut model = PresentationModel::new();
    model.set_display_preset(Some("default"));
    model.set_display_items(&preset_items("default"));
    for (i, name) in [
        "job_list",
        "job_output",
        "job_kill",
        "todo_write",
        "get_goal",
        "mcp__a__b",
        "probe",
        "probe",
        "extra",
        "custom_read",
    ]
    .into_iter()
    .enumerate()
    {
        let seq = i as u32 * 2 + 1;
        let id = seq.to_string();
        let action = if matches!(name, "job_list" | "custom_read") {
            "read"
        } else {
            "other"
        };
        model.apply(&ev(
            seq,
            kind::TOOL_CALL,
            json!({"name":name,"callId":id,"view":{"card":"generic","kind":action,"title":name}}),
        ));
        model.apply(&ev(
            seq + 1,
            kind::TOOL_RESULT,
            json!({"name":name,"callId":id,"isError":false,"view":{"card":"generic","title":"Result"}}),
        ));
        if name == "job_list" {
            assert_eq!(model.nodes[0].view.as_ref().unwrap()["kind"], "read");
        }
        if i == 7 {
            let screen = render_text(&mut model, 150, 10);
            assert!(screen.contains("工具 × 2"), "{screen}");
        }
    }
    let output = render_text(&mut model, 150, 10);
    for label in [
        "后台 × 3",
        "待办 × 1",
        "目标 × 1",
        "MCP × 1",
        "工具 × 3",
        "读取 × 1",
    ] {
        assert!(output.contains(label), "{output}");
    }
}

#[test]
fn exact_invocation_survives_a_placeholder_result_in_either_order() {
    let call = ev(
        1,
        kind::TOOL_CALL,
        json!({"name":"job_list","turn":1,"step":1,"callId":"job","view":{"card":"generic","kind":"read"}}),
    );
    let result = ev(
        2,
        kind::TOOL_RESULT,
        json!({"name":"tool","turn":1,"step":1,"callId":"job","isError":false,"view":{"card":"generic","title":"tool"}}),
    );
    for events in [[&call, &result], [&result, &call]] {
        for history in [true, false] {
            let mut model = PresentationModel::new();
            model.set_display_preset(Some("default"));
            model.set_display_items(&preset_items("default"));
            if history {
                model.begin_history_fold();
            }
            for event in events {
                model.apply(event);
            }
            if history {
                model.end_history_fold();
            }
            let text = render_text(&mut model, 44, 7);
            assert!(text.contains("后台 × 1"), "{text}");
        }
    }
}

#[test]
fn default_stats_leave_one_plain_row_before_prompt_and_at_tail() {
    let mut model = PresentationModel::new();
    model.set_display_preset(Some("default"));
    model.set_display_items(&preset_items("default"));
    model.apply(&ev_t(1, kind::TURN, 1000.0, json!({"turn":1})));
    model.apply(&ev(2, kind::ASSISTANT_MESSAGE, json!({"content":"answer"})));
    model.apply(&ev_t(
        3,
        kind::TURN,
        19400.0,
        json!({"turn":1,"reason":{"kind":"completed"}}),
    ));
    for height in [1, 2, 1, 2] {
        let vp = model.viewport(44, height);
        assert!(
            vp.rows[height as usize - 1].to_string().contains("18.4 s"),
            "{:?}",
            vp.rows
        );
        if height == 2 {
            assert!(vp.rows[0].to_string().contains("answer"));
        }
    }
    let vp = model.viewport(44, 5);
    assert!(vp.rows[1].to_string().contains("18.4 s"));
    assert_eq!(vp.scrollbar.total, 3);
    assert!(vp.rows[2].to_string().trim().is_empty());
    assert_eq!(vp.row_node_ids[2], None);
    model.apply(&ev(4, kind::USER_MESSAGE, json!({"content":"next"})));
    for width in [100, 44, 100] {
        let vp = model.viewport(width, 20);
        let stats = vp
            .rows
            .iter()
            .position(|r| r.to_string().contains("18.4 s"))
            .unwrap();
        assert_eq!(vp.row_node_ids[stats + 1], None);
        assert!(
            vp.rows[stats + 2]
                .spans
                .iter()
                .any(|s| s.style.bg.is_some())
        );
        assert!(vp.rows[stats + 3].to_string().contains("next"));
    }
}

#[test]
fn timeline_spacing_tracks_live_content_and_net_height() {
    let mut model = PresentationModel::new();
    model.set_display_preset(Some("default"));
    model.set_display_items(&preset_items("default"));
    model.apply(&ev(1, kind::USER_MESSAGE, json!({"content":"Start"})));
    model.apply(&ev(2, kind::TURN, json!({"turn":1})));
    model.apply(&ev(3, kind::ASSISTANT_CHUNK, json!({"thinking":"Looking"})));
    for (height, prompt, thought, total) in [
        (6, 1, 4, 6),
        (5, 0, 2, 4),
        (4, 0, 2, 3),
        (3, 0, 1, 2),
        (6, 1, 4, 6),
    ] {
        let vp = model.viewport(44, height);
        assert!(vp.rows[prompt].to_string().contains("Start"));
        assert!(
            vp.rows[thought].to_string().contains("× 1"),
            "H={height} {:?}",
            vp.rows
        );
        assert_eq!(model.last_total_rows, total);
        if height >= 5 {
            assert_eq!(vp.row_node_ids[thought + 1], None);
            assert!(vp.rows[thought + 1].to_string().trim().is_empty());
        }
        if height >= 4 {
            assert_eq!(vp.row_node_ids[thought - 1], None);
        }
    }
}

#[test]
fn reading_anchor_tracks_text_when_prompt_padding_and_role_gap_change() {
    let mut model = PresentationModel::new();
    model.set_display_preset(Some("default"));
    model.set_display_items(&preset_items("default"));
    assert_eq!(model.viewport(44, 6).scrollbar.total, 0);
    model.apply(&ev(1, kind::USER_MESSAGE, json!({"content":"first"})));
    model.apply(&ev(
        2,
        kind::USER_MESSAGE,
        json!({"content":"second\nmore"}),
    ));
    model.apply(&ev(
        3,
        kind::ASSISTANT_MESSAGE,
        json!({"content":"answer\n\nparagraph"}),
    ));
    let vp = model.viewport(44, 6);
    let second = model.nodes()[1].id;
    assert!(vp.rows.iter().any(|row| row.to_string().contains("answer")));
    model.scroll_to_row(5);
    for height in [6, 5, 4, 3, 6] {
        let vp = model.viewport(44, height);
        assert_eq!(vp.row_node_ids[0], Some(second));
        assert!(
            vp.rows[0].to_string().contains("second"),
            "H={height} {:?}",
            vp.rows
        );
        assert!(vp.rows[1].to_string().contains("more"));
    }
}

#[test]
fn hidden_activity_does_not_split_prompts_or_enter_the_copy_range() {
    for preset in ["default", "verbose", "debug", "custom"] {
        let mut model = PresentationModel::new();
        let mut items = preset_items(preset);
        items.insert("tools".into(), false);
        items.insert("messageClock".into(), true);
        model.set_display_preset(Some(preset));
        model.set_display_items(&items);
        model.apply(&ev(1, kind::USER_MESSAGE, json!({"content":"first"})));
        model.apply(&ev(
            2,
            kind::TOOL_CALL,
            json!({"name":"read","callId":"hidden"}),
        ));
        model.apply(&ev_t(
            3,
            kind::USER_MESSAGE,
            1000.0,
            json!({"content":"second"}),
        ));
        for height in [5, 3, 5] {
            let vp = model.viewport(80, height);
            let second = if height == 3 { 1 } else { 2 };
            assert!(vp.rows[0].to_string().contains("first"));
            assert_eq!(vp.scrollbar.total, if height == 3 { 2 } else { 4 });
            assert_eq!(row_text(&model, second), "second");
            if height == 5 {
                assert_eq!(vp.row_node_ids[1], None);
                assert_eq!(vp.row_node_ids[3], None);
            }
            model.rebuild_projection();
            assert_eq!(vp.rows, model.viewport(80, height).rows);
        }
    }
}

#[test]
fn sticky_prompt_replaces_the_gap_as_soon_as_the_card_leaves_view() {
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};

    for preset in ["default", "verbose", "debug"] {
        let mut model = PresentationModel::new();
        model.set_display_preset(Some(preset));
        model.set_display_items(&preset_items(preset));
        model.set_timeline_rect(Some(Rect::new(0, 0, 120, 14)));
        let list = (1..=24)
            .map(|n| format!("- item{n:02}"))
            .collect::<Vec<_>>()
            .join("\n");
        for (seq, prompt) in [(1, "first"), (3, "second\nlast line")] {
            model.apply(&ev(seq, kind::USER_MESSAGE, json!({"content":prompt})));
            model.apply(&ev(
                seq + 1,
                kind::ASSISTANT_MESSAGE,
                json!({"content":list}),
            ));
        }
        let all = model.viewport(120, 80);
        for prompt in ["first", "second"] {
            let text = all
                .rows
                .iter()
                .position(|line| line.to_string().contains(prompt))
                .unwrap();
            let id = all.row_node_ids[text].unwrap();
            let bottom = all
                .row_node_ids
                .iter()
                .rposition(|row| *row == Some(id))
                .unwrap();
            if prompt == "second" {
                model.scroll_to_row(text - 2);
                let pushed = model.viewport(120, 14);
                assert!(pushed.rows[0].to_string().contains("first"));
                assert!(pushed.rows[2].to_string().contains("second"));
            }
            let pad = usize::from(preset != "debug");
            for top in text - pad..=bottom {
                model.scroll_to_row(top);
                let inline = model.viewport(120, 14);
                assert_eq!(inline.rows[0], all.rows[top]);
            }
            model.scroll_to_row(bottom + 1);
            let pinned = model.viewport(120, 14);
            assert!(
                pinned.rows[0].to_string().contains(prompt),
                "{preset} {prompt}"
            );
            assert!(pinned.rows[1].to_string().contains("item01"));
            use crate::tui::selection::{Click, Control};
            assert_eq!(
                model.read_layout().click((4, 0).into()),
                Some(Click::Control {
                    block: id,
                    action: Control::Sticky
                })
            );
            assert_eq!(
                model
                    .read_layout()
                    .runs
                    .first()
                    .unwrap()
                    .span
                    .start
                    .part
                    .block,
                id
            );
            Gesture::default().click(
                &mut model,
                MouseEvent {
                    kind: MouseEventKind::Down(MouseButton::Left),
                    column: 4,
                    row: 0,
                    modifiers: KeyModifiers::NONE,
                },
            );
            let jumped = model.viewport(120, 14);
            assert_eq!(jumped.scrollbar.top, text - pad);
            assert_eq!(jumped.row_node_ids[pad], Some(id));
        }
    }
}

#[test]
fn completed_agent_receipt_joins_actions_only_with_success_evidence() {
    for reason in ["completed", "error", "aborted", ""] {
        let mut model = PresentationModel::new();
        model.set_display_preset(Some("default"));
        let mut items = preset_items("default");
        items.insert("user".into(), true);
        model.set_display_items(&items);
        model.apply(&ev(
            1,
            kind::TOOL_CALL,
            json!({"name":"subagent","callId":"a"}),
        ));
        model.apply(&ev(
            2,
            kind::TOOL_RESULT,
            json!({"name":"subagent","callId":"a","isError":false}),
        ));
        let mut notice = ev(3, kind::USER_MESSAGE, json!({"content":"receipt"}));
        notice.display = Some(crate::dto::DisplayHint {
            item: Some("user".into()),
            label: Some("receipt".into()),
            body: Some("details".into()),
            raw: Some(json!({"source":{"kind":"subagent-settled","stopReason":reason}})),
            node: None,
            title: None,
        });
        model.apply(&notice);
        let live = render_text(&mut model, 80, 12);
        assert_eq!(live.contains("代理 × 2"), reason == "completed", "{live}");
        assert_eq!(live.contains("receipt"), reason != "completed", "{live}");
        model.rebuild_projection();
        assert_eq!(live, render_text(&mut model, 80, 12));
    }
}

#[test]
fn semantic_gaps_reflow_without_splitting_stream_updates() {
    let mut model = PresentationModel::new();
    model.set_display_preset(Some("default"));
    model.set_display_items(&preset_items("default"));
    add_read_pair(&mut model, 1, "r", "a.rs");
    for (i, text) in ["first", "first line", "first line  \nsecond"]
        .iter()
        .enumerate()
    {
        model.apply(&ev(
            3 + i as u32,
            kind::ASSISTANT_CHUNK,
            json!({"content":text}),
        ));
    }
    for (height, gap) in [
        (10, true),
        (9, false),
        (5, false),
        (4, false),
        (3, false),
        (10, true),
    ] {
        let text = render_text(&mut model, 44, height);
        assert_eq!(text.matches("first").count(), 1, "{text}");
        let lines = text.lines().collect::<Vec<_>>();
        let i = lines.iter().position(|row| row.contains("first")).unwrap();
        assert_eq!(lines[i - 1].trim().is_empty(), gap, "{text}");
        assert!(lines[i + 1].contains("second"), "{text}");
    }
}

#[test]
fn narrow_active_action_accounts_for_both_sides() {
    let mut model = PresentationModel::new();
    model.set_display_preset(Some("default"));
    model.set_display_items(&preset_items("default"));
    for (i, name) in [
        "read",
        "skill",
        "job_list",
        "present",
        "subagent",
        "user_terminal_list",
    ]
    .iter()
    .enumerate()
    {
        let seq = i as u32 * 2 + 1;
        model.apply(&ev(
            seq,
            kind::TOOL_CALL,
            json!({"callId":name,"name":name}),
        ));
        if *name != "job_list" {
            model.apply(&ev(
                seq + 1,
                kind::TOOL_RESULT,
                json!({"callId":name,"name":name,"isError":false}),
            ));
        }
    }
    let mut seen = false;
    for width in 19..=44 {
        let vp = model.viewport(width, 7);
        let line = vp.rows[0].to_string();
        if line.contains("…+2") && line.contains("…+3") {
            assert!(line.replace(' ', "").contains("后台×1"), "{line}");
            seen = true;
        }
    }
    assert!(seen);
}

#[test]
fn expanded_agent_receipts_are_contiguous_branches() {
    for thinking in [false, true] {
        for count in [1, 2] {
            let mut events = Vec::new();
            if thinking {
                events.push(ev(
                    1,
                    kind::ASSISTANT_MESSAGE,
                    json!({"thinking":"planning"}),
                ));
            }
            events.push(ev(
                2,
                kind::TOOL_CALL,
                json!({"name":"subagent","callId":"a"}),
            ));
            events.push(ev(
                3,
                kind::TOOL_RESULT,
                json!({"name":"subagent","callId":"a","isError":false}),
            ));
            for i in 0..count {
                let mut notice = ev(4 + i, kind::USER_MESSAGE, json!({"content":"done"}));
                notice.display = Some(crate::dto::DisplayHint {
                    item: Some("user".into()),
                    label: Some(format!("receipt{i}")),
                    body: None,
                    raw: Some(
                        json!({"source":{"kind":"subagent-settled","stopReason":"completed"}}),
                    ),
                    node: None,
                    title: None,
                });
                events.push(notice);
            }
            let expand = |replay| {
                let mut model = PresentationModel::new();
                model.set_display_preset(Some("default"));
                let mut items = preset_items("default");
                items.insert("user".into(), true);
                model.set_display_items(&items);
                if replay {
                    model.apply_transcript_events(&events, false);
                } else {
                    for event in &events {
                        model.apply(event);
                    }
                }
                let collapsed = render_text(&mut model, 90, 20);
                assert!(
                    collapsed.contains(&format!("代理 × {}", count + 1)),
                    "{collapsed}"
                );
                model.selected_id = Some(
                    model
                        .entries
                        .iter()
                        .find(|e| e.group_header)
                        .unwrap()
                        .primary_id(),
                );
                model.toggle_selected_fold();
                let expanded = render_text(&mut model, 90, 20);
                (model, expanded)
            };
            let (mut model, expanded) = expand(false);
            assert_eq!(expanded, expand(true).1);
            let mut lines = expanded.lines().skip_while(|row| !row.contains("subagent"));
            assert!(lines.next().is_some(), "{expanded}");
            for i in 0..count {
                assert!(
                    lines.next().unwrap().contains(&format!("receipt{i}")),
                    "{expanded}"
                );
            }
            let children = model
                .entries
                .iter()
                .skip_while(|e| !e.group_header)
                .skip(1)
                .collect::<Vec<_>>();
            assert_eq!(
                children.len(),
                count as usize + 1 + usize::from(thinking),
                "{expanded}"
            );
            for (i, child) in children.iter().enumerate() {
                assert_eq!(
                    child.group_branch,
                    Some(if i + 1 == children.len() {
                        TreeBranch::Last
                    } else {
                        TreeBranch::Middle
                    }),
                    "{expanded}"
                );
            }
            model.rebuild_projection();
            assert_eq!(expanded, render_text(&mut model, 90, 20));
        }
    }
}

#[test]
fn turn_changes_keep_nested_folds_across_reflow_and_replay() {
    for history in [false, true] {
        let mut model = PresentationModel::new();
        model.set_display_preset(Some("verbose"));
        let mut items = preset_items("verbose");
        items.insert("deliverables".into(), true);
        model.set_display_items(&items);
        if history {
            model.begin_history_fold();
        }
        let files = (0..10)
            .map(|n| json!({"display":format!("file-{n}"),"added":2,"deleted":1,"binary":n==9,"oversized":false,"previewable":n!=9,"presented":n==0}))
            .collect::<Vec<_>>();
        model.apply(&ev_t(
            1,
            kind::TURN,
            1000.,
            json!({"turn":1,"boundary":"start"}),
        ));
        model.apply(&ev(2, kind::ASSISTANT_MESSAGE, json!({"content":"result"})));
        model.apply(&ev_t(
            3,
            kind::TURN,
            2000.,
            json!({
                "turn": 1, "boundary": "end", "reason": {"kind": "completed"},
                "turnUsage":{"uncachedInputTokens":700,"outputTokens":200,"totalTokens":1200,"cacheReadTokens":300},
                "changes": {"turn":1,"seq":2,"token":"live","snapshot": true, "total":100,"added":500,"deleted":333, "files": files},
            }),
        ));
        if history {
            model.end_history_fold();
        }
        let frame = render_text(&mut model, 120, 30);
        assert!(
            frame.contains(tr(k::CHANGE_MISSING)) && !frame.contains("file-1"),
            "{frame}"
        );
        let header = model.nodes.iter().find(|n| n.change.is_some()).unwrap().id;
        model.selected_id = Some(header);
        model.follow = false;
        model.set_focus(FullscreenFocus::Timeline);
        model.handle_key(&crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('e'),
            crossterm::event::KeyModifiers::NONE,
        ));
        assert!(model.change_actions.is_empty());
        let frame = render_text(&mut model, 120, 30);
        assert!(
            frame.contains("file-5") && !frame.contains("file-6"),
            "{frame}"
        );
        model.move_selection(1);
        model.toggle_selected_fold();
        let request = model.change_actions.pop().unwrap();
        assert_eq!(request.values.unwrap()["index"], 0);
        model.toggle_selected_fold();
        assert_eq!(
            model.change_actions.pop().unwrap().scope.as_deref(),
            Some("cancel")
        );
        model.toggle_selected_fold();
        assert!(
            !model.apply_change_preview(&json!({"requestId":request.request_id,"lines":["stale"]}))
        );
        let request = model.change_actions.pop().unwrap();
        assert!(model.apply_change_preview(
            &json!({"requestId":request.request_id,"lines":["-old","+new"]})
        ));
        let frame = render_text(&mut model, 120, 30);
        assert!(
            frame.contains("├─ ▾ file-0")
                && frame.contains("│   -old")
                && frame.contains("+500 -333")
                && frame.contains("90"),
            "{frame}"
        );
        assert!(!format!("{:?}", model.minimal_replay_blocks_all()).contains("-old"));
        let copy = model.copy_text().unwrap();
        assert!(copy.contains("file-0") && copy.contains("-old\n+new"));
        model.toggle_selected_fold();
        assert!(!model.copy_text().unwrap().contains("-old"));
        model.move_selection(6);
        model.toggle_selected_fold();
        let open = render_text(&mut model, 120, 30);
        assert!(
            open.contains("├─ ▸ file-5")
                && open.contains("└─ ▾")
                && open.contains("  ├─ ▸ file-6")
                && open.contains("  └─ ▸ file-9"),
            "{open}"
        );
        model.rebuild_projection();
        assert_eq!(open, render_text(&mut model, 120, 30));
        model.move_selection(1);
        model.toggle_selected_fold();
        let request = model.change_actions.pop().unwrap();
        assert!(
            model
                .apply_change_preview(&json!({"requestId":request.request_id,"lines":["+nested"]}))
        );
        let nested = render_text(&mut model, 120, 30);
        assert!(nested.contains("  │   +nested"), "{nested}");
        model.selected_id = Some(header);
        model.toggle_selected_fold();
        let narrow = render_text(&mut model, 44, 7);
        assert_eq!(
            narrow.matches(tr(k::CHANGE_SHORT_WORKSPACE)).count(),
            1,
            "{narrow}"
        );
        assert!(!narrow.contains("file-9"));
        let saved = model.take_pure_history();
        let mut restored = PresentationModel::new();
        restored.set_display_items(&items);
        restored.restore_pure_history(saved);
        restored.selected_id = Some(header);
        restored.toggle_selected_fold();
        let frame = render_text(&mut restored, 120, 30);
        assert!(
            frame.contains("file-9") && !frame.contains("-old"),
            "{frame}"
        );
    }
}

#[test]
fn late_changes_precede_delivery_and_failure_in_the_original_scope() {
    for history in [false, true] {
        let mut model = PresentationModel::new();
        if history {
            model.begin_history_fold();
        }
        model.apply(&ev(1, kind::TURN, json!({"turn":1,"boundary":"start"})));
        model.apply(&ev(
            2,
            kind::TURN,
            json!({"turn":1,"boundary":"end",
            "reason":{"kind":"error","error":{"message":"broken"}},
            "deliverables":[{"path":"old.md"}]}),
        ));
        model.apply(&ev(3, kind::TURN, json!({"turn":2,"boundary":"start"})));
        let marker = ev(
            4,
            "workspace_changes",
            json!({"turn":1,"targetSeq":2,
            "changes":{"turn":1,"seq":4,"token":"one","snapshot":true,
                "total":1,"added":42,"deleted":3,"files":[]}}),
        );
        model.apply(&marker);
        model.apply(&marker);
        if history {
            model.end_history_fold();
        }
        let text = render_text(&mut model, 120, 30);
        assert_eq!(text.matches("+42 -3").count(), 1, "{text}");
        let nodes = &model.nodes;
        let card = nodes.iter().position(|n| n.change.is_some()).unwrap();
        assert_eq!(nodes[card].turn_scope, nodes[0].turn_scope);
        assert_eq!(
            nodes[card + 1].display_item.as_deref(),
            Some("deliverables")
        );
        assert_eq!(nodes[card + 2].kind, FullscreenNodeKind::Error);
        assert_eq!(model.turn_scope_turn, Some(2));
    }
}

#[test]
fn debug_boundaries_follow_visible_roles_and_height() {
    let mut model = PresentationModel::new();
    model.set_display_preset(Some("debug"));
    model.set_display_items(&preset_items("debug"));
    model.apply(&ev(1, kind::USER_MESSAGE, json!({"content":"prompt"})));
    model.apply(&ev(2, kind::ASSISTANT_MESSAGE, json!({"content":"answer"})));
    model.apply(&ev(
        3,
        kind::STEP,
        json!({"turn":1,"step":2,"boundary":"start"}),
    ));
    model.apply(&ev(4, kind::ASSISTANT_MESSAGE, json!({"content":"next"})));
    for h in [20, 6, 20] {
        model.viewport(60, h);
        assert!(!model.entries[0].card_pad);
        assert_eq!(
            model
                .entries
                .iter()
                .map(|e| e.gap_before)
                .collect::<Vec<_>>(),
            [false, true, h >= 10, false]
        );
    }
}

#[test]
fn debug_detail_gap_tracks_selection_fold_and_history() {
    for history in [false, true] {
        let mut model = PresentationModel::new();
        model.set_display_preset(Some("debug"));
        model.set_display_items(&preset_items("debug"));
        if history {
            model.begin_history_fold();
        }
        model.apply(&ev(
            1,
            kind::TOOL_CALL,
            json!({"callId":"a","name":"read","arguments":"{}"}),
        ));
        model.apply(&ev(
            2,
            kind::TOOL_RESULT,
            json!({"callId":"a","name":"read","isError":false}),
        ));
        model.apply(&ev(3, kind::ASSISTANT_MESSAGE, json!({"content":"answer"})));
        if history {
            model.end_history_fold();
        }
        let check = |model: &mut PresentationModel, gap: bool| {
            let out = render_text(model, 80, 24);
            let rows: Vec<_> = out.lines().collect();
            let i = rows.iter().position(|row| row.contains("answer")).unwrap();
            assert_eq!(rows[i - 1].trim().is_empty(), gap, "{out}");
            assert!(!gap || !rows[i - 2].trim().is_empty(), "{out}");
        };
        check(&mut model, false);
        model.move_selection(-1);
        check(&mut model, true);
        model.set_selected_fold(false);
        model.move_selection(1);
        check(&mut model, true);
        model.move_selection(-1);
        model.set_selected_fold(true);
        model.move_selection(1);
        check(&mut model, false);
    }
}

#[test]
fn debug_orphan_step_end_is_not_a_new_step() {
    let mut model = PresentationModel::new();
    model.set_display_preset(Some("debug"));
    model.set_display_items(&preset_items("debug"));
    model.apply(&ev(
        1,
        kind::ASSISTANT_MESSAGE,
        json!({"content":"before end"}),
    ));
    render_text(&mut model, 80, 20);
    model.apply(&ev(2, kind::STEP, json!({"step":3,"boundary":"end"})));
    for _ in 0..2 {
        let out = render_text(&mut model, 80, 20);
        assert!(out.lines().nth(1).unwrap().contains("step 3"), "{out}");
        model.rebuild_projection();
    }
}

#[test]
fn debug_tool_status_separates_only_abnormal_results() {
    for (view, stopped, unfinished, gap) in [
        (json!({"card":"terminal","exitCode":0}), false, false, false),
        (json!({"card":"terminal","exitCode":1}), false, false, true),
        (
            json!({"card":"terminal","signal":"SIGTERM"}),
            false,
            false,
            true,
        ),
        (
            json!({"card":"web","kind":"fetch","statusCode":404}),
            false,
            false,
            true,
        ),
        (
            json!({"card":"web","kind":"fetch","statusCode":500}),
            false,
            false,
            true,
        ),
        (json!({"card":"terminal"}), true, false, true),
        (json!({"card":"terminal"}), false, true, true),
    ] {
        let mut model = PresentationModel::new();
        model.set_display_preset(Some("debug"));
        let mut items = preset_items("debug");
        items.insert("stepBoundary".into(), false);
        model.set_display_items(&items);
        model.apply(&ev(1, kind::ASSISTANT_MESSAGE, json!({"content":"before"})));
        model.apply(&ev(
            2,
            kind::TOOL_CALL,
            json!({"name":"bash","callId":"cmd","arguments":"{}"}),
        ));
        if unfinished {
            model.finalize_turn();
        } else {
            model.apply(&ev(
                3,
                kind::TOOL_RESULT,
                json!({"name":"bash","callId":"cmd","isError":false,
                       "view":view,"rawMeta":{"stopped":stopped}}),
            ));
        }
        model.apply(&ev(4, kind::STEP, json!({"step":2,"boundary":"start"})));
        model.apply(&ev(5, kind::ASSISTANT_MESSAGE, json!({"content":"after"})));
        let out = render_text(&mut model, 80, 24);
        let rows: Vec<_> = out.lines().collect();
        let before = rows.iter().position(|s| s.contains("before")).unwrap();
        let after = rows.iter().position(|s| s.contains("after")).unwrap();
        let middle = &rows[before + 1..after];
        assert_eq!(
            middle.iter().take_while(|r| r.trim().is_empty()).count(),
            usize::from(gap),
            "{view} {out}"
        );
        assert_eq!(
            middle
                .iter()
                .rev()
                .take_while(|r| r.trim().is_empty())
                .count(),
            usize::from(gap),
            "{view} {out}"
        );
    }
}

#[test]
fn debug_selected_compacted_tool_has_no_detail_gap() {
    let mut model = PresentationModel::new();
    model.set_display_preset(Some("debug"));
    model.set_display_items(&preset_items("debug"));
    add_read_pair(&mut model, 1, "read", "a.rs");
    let mut replacement = ev(3, kind::ASSISTANT_MESSAGE, json!({"content":"compacted"}));
    replacement.surface_op = Some(json!({"op":"replace","startSeq":1,"endSeq":2}));
    replacement.source_event_seqs = Some(vec![1, 2]);
    model.apply(&replacement);
    model.jump_end();
    model.move_selection(-2);
    let out = render_text(&mut model, 80, 20);
    let mut lines = out.lines();
    assert_eq!(lines.next().unwrap().trim(), "· read", "{out}");
    assert_eq!(out.matches("已压缩").count(), 1, "{out}");
    assert!(lines.next().unwrap().contains("上下文已压缩"), "{out}");
}

#[test]
fn patch_receipts_separate_partial_success_from_missing_or_repeated_effects() {
    for (raw, stopped, expected) in [
        (
            "Patch stopped after 1 of 3 operations.\nCompleted:\nM a\nFailed:\n- operation 2 (add b, patch line 5): error\nNot executed:\n- operation 3 (delete c)",
            true,
            vec![
                "中途停住",
                "已改  改 a",
                "失败  增 b",
                "  error",
                "未执行  删 c",
            ],
        ),
        (
            "Patch stopped after 0 of 1 operations.\nOutcome unknown:\n- operation 1 (add a, patch line 2): interrupted",
            true,
            vec!["中途停住", "写入结果未确认  增 a", "  interrupted"],
        ),
        (
            "Success. Updated the following files:\nM a\nM a",
            false,
            vec!["已改  改 a", "已改  改 a"],
        ),
        ("", false, vec!["成功"]),
    ] {
        let mut model = PresentationModel::new();
        model.apply(&ev(1,kind::TOOL_CALL,json!({"name":"apply_patch","callId":"c","view":{"card":"diff","patchPlan":[{"kind":"add","path":"phantom","added":800}]}})));
        model.apply(&ev(2,kind::TOOL_RESULT,json!({"name":"apply_patch","callId":"c","isError":false,"rawContent":raw,"rawMeta":{"stopped":stopped},"view":{"card":"diff"}})));
        assert_eq!(model.nodes()[0].plain_execution_rows().as_ref(), expected);
        for preset in ["default", "verbose", "debug", "custom"] {
            model.set_display_preset(Some(preset));
            model.set_display_items(&preset_items(preset));
            model.selected_id = None;
            let frame = render_text(&mut model, 110, 36);
            assert!(
                !frame.contains("phantom") && !frame.contains("800"),
                "{frame}"
            );
            assert_eq!(
                frame.matches("中途停住").count(),
                usize::from(stopped),
                "{frame}"
            );
            assert_eq!(
                frame.matches("✕ 失败").count(),
                usize::from(stopped),
                "{frame}"
            );
            for reason in ["error", "interrupted"] {
                assert_eq!(
                    frame.matches(reason).count(),
                    usize::from(raw.contains(reason)),
                    "{frame}"
                );
            }
            if raw.contains("M a\nM a") {
                assert_eq!(frame.matches("✓ 已改 · 2").count(), 1, "{frame}");
                assert!(!frame.contains("+1") && !frame.contains("-1"), "{frame}");
            }
            for (file, status) in [
                ("改  a", "已完成"),
                ("增  b", "未完成"),
                ("删  c", "未执行"),
                ("增  a", "写入结果未确认"),
            ] {
                let n = expected
                    .iter()
                    .filter(|r| r.contains(&file.replace("  ", " ")))
                    .count();
                assert_eq!(
                    frame
                        .lines()
                        .filter(|l| l.contains(file) && (!stopped || l.contains(status)))
                        .count(),
                    if preset == "default" { 0 } else { n },
                    "{frame}"
                );
            }
        }
    }
}

#[test]
fn patch_preflight_skips_other_operations_and_errors_are_not_missing_receipts() {
    for (code, text, expected) in [
        ("PATCH_SYNTAX", "invalid patch", "预检未通过"),
        ("EACCES", "permission denied", "失败"),
        (
            "FS_PATCH_MISMATCH",
            "Error: Patch rejected before any change (1 problems):\n- operation 1 (update a, patch line 2): mismatch",
            "未执行  删 b",
        ),
    ] {
        let mut model = PresentationModel::new();
        model.apply(&ev(1, kind::TOOL_CALL, json!({"name":"apply_patch","callId":"p","view":{"patchPlan":[{"kind":"update","path":"a"},{"kind":"delete","path":"b"}]}})));
        model.apply(&ev(2, kind::TOOL_RESULT, json!({"name":"apply_patch","callId":"p","isError":true,"errorCode":code,"rawContent":text})));
        let receipt = model.nodes()[0].plain_execution_rows().join("\n");
        assert!(
            receipt.contains(expected) && !receipt.contains("已改"),
            "{receipt}"
        );
        for preset in ["default", "verbose", "custom", "debug"] {
            model.set_display_preset(Some(preset));
            model.set_display_items(&preset_items(preset));
            model.selected_id = None;
            let frame = render_text(&mut model, 110, 40);
            assert_eq!(frame.matches("✕ 失败").count(), 1, "{frame}");
            if code == "FS_PATCH_MISMATCH" {
                assert_eq!(frame.matches("mismatch").count(), 1, "{frame}");
                for (path, status) in [("改  a", "未完成"), ("删  b", "未执行")] {
                    assert_eq!(
                        frame
                            .lines()
                            .filter(|l| l.contains(path) && l.contains(status))
                            .count(),
                        usize::from(preset != "default"),
                        "{frame}"
                    );
                }
            }
        }
    }
}

#[test]
fn patch_gate_results_distinguish_refusal_from_an_interrupted_write() {
    for (code, status) in [
        ("APPROVAL_REJECTED", "已拒绝"),
        ("SANDBOX_ESCALATION_REJECTED", "已拒绝"),
        ("APPROVAL_CANCELLED", "已取消"),
        ("SANDBOX_ESCALATION_CANCELLED", "已取消"),
        ("APPROVAL_UNAVAILABLE", "审批不可用"),
        ("SANDBOX_ESCALATION_UNAVAILABLE", "审批不可用"),
        ("AUTO_REVIEW_DENIED", "自动审核拒绝"),
        ("AUTO_REVIEW_FAILED", "自动审核失败"),
        ("SANDBOX_ESCALATION_INVALID_ARGUMENT", "参数无效"),
        ("INVALID_ARGS", "参数无效"),
        ("UNKNOWN_TOOL", "未执行"),
        ("INVALID_TOOL_COMPOSITION", "未执行"),
        ("HOST_UNSUPPORTED", "未执行"),
        ("HOST_UNAVAILABLE", "未执行"),
        ("ABORTED_BEFORE_DISPATCH", "执行前中止"),
        ("FS_SANDBOX_DENIED", "权限拒绝"),
        ("ABORTED", "失败"),
        ("INVALID_TOOL_OUTPUT", "失败"),
        ("TOOL_CONTEXT_UNAVAILABLE", "失败"),
    ] {
        for plan in [
            json!({}),
            json!({"patchPlan":[{"kind":"add","path":"alpha"},{"kind":"delete","path":"beta"}]}),
        ] {
            let mut model = PresentationModel::new();
            model.set_display_preset(Some("verbose"));
            model.apply(&ev(
                1,
                kind::TOOL_CALL,
                json!({"name":"apply_patch","callId":"gate","view":plan}),
            ));
            model.apply(&ev(2,kind::TOOL_RESULT,json!({"name":"apply_patch","callId":"gate","isError":true,"errorCode":code,"rawContent":"Error: witness"})));
            for preset in ["default", "verbose", "custom", "debug"] {
                model.set_display_preset(Some(preset));
                model.set_display_items(&preset_items(preset));
                model.selected_id = None;
                let frame = render_text(&mut model, 110, 40);
                assert_eq!(
                    frame.matches("✕ 失败").count(),
                    1,
                    "{code} {preset} {frame}"
                );
                assert!(
                    frame.contains(status) && !frame.contains("未确认"),
                    "{code} {preset} {frame}"
                );
                assert_eq!(frame.matches("witness").count(), 1, "{frame}");
                for path in ["增  alpha", "删  beta"] {
                    assert_eq!(
                        frame.matches(path).count(),
                        usize::from(
                            status != "失败"
                                && preset != "default"
                                && plan.get("patchPlan").is_some()
                        ),
                        "{frame}"
                    );
                }
            }
        }
    }
}

#[test]
fn patch_result_card_aligns_confirmed_stats_and_keeps_paths() {
    let mut model = PresentationModel::new();
    model.apply(&ev(1,kind::TOOL_CALL,json!({"name":"apply_patch","callId":"c","view":{"card":"diff","patchPlan":[{"kind":"add","path":"b","added":800}]}})));
    model.apply(&ev(2,kind::TOOL_RESULT,json!({"name":"apply_patch","callId":"c","isError":false,"rawContent":"Success. Updated the following files:\nM src/alpha.rs\nA b\nD old","rawMeta":{"diffs":[{"path":"src/alpha.rs","oldText":"x\n","newText":"y\n"},{"path":"b","newText":"z\n"},{"path":"old","oldText":"z\n"}]},"view":{"card":"diff","patchResult":true}})));
    for preset in ["default", "verbose", "custom", "debug"] {
        model.set_display_preset(Some(preset));
        model.set_display_items(&preset_items(preset));
        for width in [44, 100] {
            let frame = render_text(&mut model, width, 35);
            assert_eq!(frame.matches("已改").count(), 1, "{frame}");
            assert!(frame.contains("+2 -2"), "{frame}");
            for (left, right) in [
                ("改  src/alpha.rs", "+1 -1"),
                ("增  b", "+1"),
                ("删  old", "-1"),
            ] {
                assert_eq!(
                    frame.lines().any(|line| line.contains(left)
                        && line.trim_end().ends_with(&format!("{right} │"))),
                    preset != "default",
                    "{frame}"
                );
            }
            assert!(!frame.contains("800"));
        }
    }
}

#[test]
fn patch_card_replay_and_wrapped_click_keep_the_right_file() {
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    let path = "目录/long-directory-name/long-file-name-第二行.txt";
    for history in [false, true] {
        let mut model = PresentationModel::new();
        model.set_display_preset(Some("verbose"));
        if history {
            model.begin_history_fold();
        }
        model.apply(&ev(1,kind::TOOL_CALL,json!({"name":"apply_patch","callId":"p","view":{"patchPlan":[{"kind":"move","path":"old.txt","destination":path},{"kind":"add","path":"new.txt","added":999}]}})));
        model.apply(&ev(2,kind::TOOL_RESULT,json!({"name":"apply_patch","callId":"p","isError":false,"rawContent":format!("Success. Updated the following files:\nM {path}\nA new.txt"),"rawMeta":{"diffs":[{"path":path,"oldText":"before","newText":"after"}]}})));
        if history {
            model.end_history_fold();
        }
        model.set_timeline_rect(Some(Rect::new(0, 0, 44, 20)));
        let frame = render_text(&mut model, 44, 20);
        assert!(
            frame.contains("已知 +1 -1") && frame.contains("移  old.txt") && !frame.contains("999"),
            "{frame}"
        );
        let row = frame.lines().position(|s| s.contains("第二行")).unwrap();
        Gesture::default().click(
            &mut model,
            MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: 10,
                row: row as u16,
                modifiers: KeyModifiers::NONE,
            },
        );
        assert!(model.viewer().is_none());
        let opened = render_text(&mut model, 44, 20);
        assert!(
            opened.contains("- before") && opened.contains("+ after") && opened.contains("new.txt"),
            "{opened}"
        );
        let click = |m: &mut PresentationModel, row| {
            Gesture::default().click(
                m,
                MouseEvent {
                    kind: MouseEventKind::Down(MouseButton::Left),
                    column: 10,
                    row,
                    modifiers: KeyModifiers::NONE,
                },
            );
        };
        let second = opened.lines().position(|s| s.contains("new.txt")).unwrap();
        click(&mut model, second as u16);
        let switched = render_text(&mut model, 44, 20);
        assert!(
            switched.contains("- before")
                && !switched.contains("未提供差异")
                && !switched
                    .lines()
                    .find(|l| l.contains("new.txt"))
                    .unwrap()
                    .contains("▸"),
            "{switched}"
        );
        model.open_viewer();
        let doc = model.viewer().unwrap().full_document_text().unwrap();
        assert!(
            doc.contains(path)
                && doc.contains("- before")
                && doc.contains("+ after")
                && doc.contains("new.txt"),
            "{doc}"
        );
    }
}

#[test]
fn patch_truncated_stop_cannot_become_a_complete_success() {
    let mut model = PresentationModel::new();
    model.set_display_preset(Some("verbose"));
    model.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"name":"apply_patch","callId":"p"}),
    ));
    model.apply(&ev(2,kind::TOOL_RESULT,json!({"name":"apply_patch","callId":"p","isError":false,"rawContent":"Patch stopped after 1 of 2 operations.\nCompleted:\nM first\nFailed:","rawMeta":{"stopped":true}})));
    let frame = render_text(&mut model, 80, 20);
    assert!(
        frame.contains("失败") && frame.contains("first") && !frame.contains("1 / 1"),
        "{frame}"
    );
}
#[test]
fn patch_late_result_replaces_cancelled_receipt() {
    for plan in [true, false] {
        for card in ["generic", "diff"] {
            for (failed, raw, expected) in [
                (
                    false,
                    "Success. Updated the following files:\nM a",
                    "✓ 已改",
                ),
                (true, "write failed", "失败"),
                (false, "", "✓ 成功"),
            ] {
                for history in [false, true] {
                    let mut m = PresentationModel::new();
                    if history {
                        m.begin_history_fold();
                    }
                    m.apply(&ev(1, kind::TURN, json!({"turn":1,"boundary":"start"})));
                    let mut call = json!({"name":"apply_patch","callId":"c","turn":1,"step":1,"view":{"card":"generic","title":"apply_patch"}});
                    if plan {
                        call["view"]["patchPlan"] = json!([{"kind":"update","path":"a"}]);
                    }
                    m.apply(&ev(2, kind::TOOL_CALL, call));
                    m.apply(&ev(
                        3,
                        kind::TURN,
                        json!({"turn":1,"boundary":"end","reason":{"kind":"aborted"}}),
                    ));
                    if !history {
                        assert!(render_text(&mut m, 80, 16).contains("未确认"));
                    }
                    m.apply(&ev(4,kind::TOOL_RESULT,json!({"name":"apply_patch","turn":1,"step":1,"callId":"c","isError":failed,"rawContent":raw,"view":{"card":card,"title":"apply_patch"}})));
                    if history {
                        m.end_history_fold();
                    }
                    let frame = render_text(&mut m, 80, 16);
                    assert!(frame.contains(expected), "{frame}");
                    assert_eq!(frame.matches("写入结果未确认").count(), 0, "{frame}");
                    let node = m
                        .nodes()
                        .iter()
                        .find(|n| n.call_id.as_deref() == Some("c"))
                        .unwrap();
                    assert_eq!(node.patch_rows.len(), 1);
                    assert_eq!(
                        node.plain_execution_rows().len(),
                        node.execution_rows.len() + 1
                    );
                    assert_eq!(
                        frame.contains("✓ 已改"),
                        !failed && !raw.is_empty(),
                        "{frame}"
                    );
                    if expected == "✓ 已改" {
                        assert!(!frame.contains("未确认"), "{frame}");
                    }
                }
            }
        }
    }
}

#[test]
fn patch_stopped_move_uses_only_a_unique_destination() {
    for ambiguous in [false, true] {
        let mut model = PresentationModel::new();
        model.set_display_preset(Some("verbose"));
        let mut plan = vec![json!({"kind":"move","path":"目录/源","destination":"dst/x"})];
        if ambiguous {
            plan.push(json!({"kind":"move","path":"other/源","destination":"dst/x"}));
        }
        model.apply(&ev(
            1,
            kind::TOOL_CALL,
            json!({"name":"apply_patch","callId":"x","view":{"patchPlan":plan}}),
        ));
        model.apply(&ev(2,kind::TOOL_RESULT,json!({"name":"apply_patch","callId":"x","isError":false,"rawContent":"Patch stopped after 1 of 2 operations.\nCompleted:\nM dst/x\nFailed:\n- operation 2 (add b, patch line 5): denied","rawMeta":{"stopped":true,"diffs":[{"path":"目录/源","oldText":"x","newText":""}]}})));
        let frame = render_text(&mut model, 80, 20);
        assert!(
            frame.contains(if ambiguous {
                "?   dst/x"
            } else {
                "移  目录/源 → dst/x"
            }),
            "{frame}"
        );
        assert!(!frame.contains("-1"), "{frame}");
    }
}

#[test]
fn patch_short_viewport_keeps_call_and_turn_counts_separate() {
    let mut m = PresentationModel::new();
    m.set_display_preset(Some("default"));
    let mut items = preset_items("default");
    items.insert("deliverables".into(), true);
    m.set_display_items(&items);
    m.apply(&ev_t(
        1,
        kind::TURN,
        1000.,
        json!({"turn":1,"boundary":"start"}),
    ));
    m.apply(&ev(
        2,
        kind::TOOL_CALL,
        json!({"name":"apply_patch","callId":"x","view":{"patchPlan":[]}}),
    ));
    m.apply(&ev(3,kind::TOOL_RESULT,json!({"name":"apply_patch","callId":"x","isError":false,"rawContent":"Success. Updated the following files:\nD old\nA new","rawMeta":{"diffs":[{"path":"old","oldText":"gone","newText":""}]}})));
    m.apply(&ev(4, kind::ASSISTANT_MESSAGE, json!({"content":"done"})));
    m.apply(&ev_t(5,kind::TURN,2000.,json!({"turn":1,"boundary":"end","reason":{"kind":"completed"},"changes":{"turn":1,"seq":2,"token":"live","snapshot":true,"total":2,"added":8,"deleted":1,"files":[{"display":"old","added":0,"deleted":1,"binary":false,"oversized":false,"previewable":true,"presented":false}]}})));
    for height in [5, 8, 20, 5] {
        m.jump_end();
        let frame = render_text(&mut m, 44, height);
        for text in ["已改", "已知", "-1", "done", "+8"] {
            assert!(frame.contains(text), "{height} {frame}");
        }
    }
}

#[test]
fn patch_receipts_do_not_advertise_keys_owned_by_other_surfaces() {
    let mut m = PresentationModel::new();
    for i in 0..2 {
        let call = i.to_string();
        m.apply(&ev(
            2 * i + 1,
            kind::TOOL_CALL,
            json!({"name":"apply_patch","callId":call,"view":{"patchPlan":[]}}),
        ));
        m.apply(&ev(2*i+2,kind::TOOL_RESULT,json!({"name":"apply_patch","callId":call,"isError":false,"rawContent":format!("Success. Updated the following files:\nM file{i}")})));
    }
    for height in [5, 24, 5] {
        m.jump_end();
        let frame = render_text(&mut m, 44, height);
        assert!(
            !frame.contains("file1")
                && !frame.contains("详情")
                && frame.matches("已改").count() == 2,
            "{frame}"
        );
        assert!(
            !frame.contains("Enter") && !frame.contains("e 展开") && !frame.contains("点文件"),
            "{frame}"
        );
    }
}

#[test]
fn patch_file_click_switches_one_inline_diff_and_reopen_resets_it() {
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    for preset in ["default", "verbose", "custom", "debug"] {
        for history in [false, true] {
            let mut m = PresentationModel::new();
            m.set_display_preset(Some(preset));
            m.set_display_items(&preset_items(preset));
            if history {
                m.begin_history_fold();
            }
            m.apply(&ev(
                1,
                kind::TOOL_CALL,
                json!({"name":"apply_patch","callId":"c","view":{"patchPlan":[]}}),
            ));
            m.apply(&ev(2,kind::TOOL_RESULT,json!({"name":"apply_patch","callId":"c","isError":false,"rawContent":"Success. Updated the following files:\nM a\nM b","rawMeta":{"diffs":[{"path":"a","oldText":"before","newText":"after"},{"path":"b","oldText":"old","newText":"other"}]},"view":{"card":"diff","patchResult":true}})));
            if history {
                m.end_history_fold();
            }
            m.jump_end();
            m.set_timeline_rect(Some(Rect::new(0, 0, 88, 40)));
            let initial = render_text(&mut m, 88, 40);
            assert_eq!(initial.contains("改  a"), preset != "default", "{initial}");
            if preset == "default" {
                let row = initial
                    .lines()
                    .position(|l| l.contains("▸ 补丁"))
                    .expect(&initial);
                Gesture::default().click(
                    &mut m,
                    MouseEvent {
                        kind: MouseEventKind::Down(MouseButton::Left),
                        column: 1,
                        row: row as u16,
                        modifiers: KeyModifiers::NONE,
                    },
                );
            }
            let click = |m: &mut PresentationModel, text: &str| {
                let frame = render_text(m, 88, 40);
                let row = frame
                    .lines()
                    .position(|line| line.contains(text))
                    .expect(&frame);
                use crate::tui::selection::{Click, Control};
                assert!(matches!(
                    m.read_layout().click((10, row as u16).into()),
                    Some(Click::Control {
                        action: Control::Patch(_),
                        ..
                    })
                ));
                Gesture::default().click(
                    m,
                    MouseEvent {
                        kind: MouseEventKind::Down(MouseButton::Left),
                        column: 10,
                        row: row as u16,
                        modifiers: KeyModifiers::NONE,
                    },
                );
                render_text(m, 88, 40)
            };
            let files = render_text(&mut m, 88, 40);
            assert!(
                !files.contains("- before") && !files.contains("+ other"),
                "{files}"
            );
            let first = click(&mut m, "改  a");
            assert_eq!(first.matches("- before").count(), 1, "{first}");
            let mut doc = crate::tui::selection::Reading::default();
            let layout = m.read_layout();
            doc.observe(layout).unwrap();
            let diff = first.lines().position(|l| l.contains("- before")).unwrap() as u16;
            let mut runs = layout.runs.iter().filter(|r| r.row == diff);
            let span = runs.next().unwrap().span.start..runs.last().unwrap().span.end;
            assert_eq!(&*doc.extract(&span).unwrap().text, "-before");
            assert!(!first.contains("+ other"));
            let second = click(&mut m, "改  b");
            assert!(
                second.contains("+ other") && !second.contains("- before"),
                "{second}"
            );
            assert!(!click(&mut m, "改  b").contains("+ other"));
            assert!(click(&mut m, "改  a").contains("+ after"));
            m.handle_key(&KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE));
            assert!(!render_text(&mut m, 88, 40).contains("改  a"));
            m.handle_key(&KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE));
            let reopened = render_text(&mut m, 88, 40);
            assert!(
                reopened.contains("改  a")
                    && !reopened.contains("+ after")
                    && !reopened.contains("+ other"),
                "{reopened}"
            );
        }
    }
}

#[test]
fn patch_repeated_updates_keep_the_action_without_assigning_diffs() {
    let mut m = PresentationModel::new();
    m.set_display_preset(Some("verbose"));
    m.apply(&ev(1,kind::TOOL_CALL,json!({"name":"apply_patch","callId":"c","view":{"patchPlan":[{"kind":"update","path":"dir/a"},{"kind":"update","path":"dir/a"},{"kind":"move","path":"other","destination":"elsewhere/a"}]}})));
    m.apply(&ev(2,kind::TOOL_RESULT,json!({"name":"apply_patch","callId":"c","isError":false,"rawContent":"Success. Updated the following files:\nM dir/a\nM dir/a","rawMeta":{"diffs":[{"path":"dir/a","oldText":"before","newText":"after"},{"path":"dir/a","oldText":"after","newText":"before"}]}})));
    let frame = render_text(&mut m, 88, 24);
    assert_eq!(frame.matches("改  dir/a").count(), 2, "{frame}");
    assert!(
        frame.contains("已改 · 2") && !frame.contains("+1") && !frame.contains("-1"),
        "{frame}"
    );
    for row in &m.nodes()[0].patch_rows {
        assert!(row.diff_lines().next().is_none());
    }
}

#[test]
fn patch_file_list_hides_long_preview() {
    let mut m = PresentationModel::new();
    m.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"name":"apply_patch","callId":"c","view":{"patchPlan":[]}}),
    ));
    m.apply(&ev(2,kind::TOOL_RESULT,json!({"name":"apply_patch","callId":"c","isError":false,"rawContent":"Success. Updated the following files:\nM a","rawMeta":{"diffs":[{"path":"a","oldText":"old\n".repeat(22),"newText":"new"}]},"view":{"card":"diff","patchResult":true}})));
    m.jump_end();
    m.set_selected_fold(false);
    let frame = render_text(&mut m, 88, 40);
    assert!(
        frame.contains("+1 -22") && !frame.contains("old") && !frame.contains("省略"),
        "{frame}"
    );
}

#[test]
fn delivered_tree_keeps_its_own_folds_previews_and_turn() {
    for history in [false, true] {
        let mut m = PresentationModel::new();
        let mut items = preset_items("default");
        items.insert("deliverables".into(), true);
        m.set_display_items(&items);
        m.set_display_preset(Some("default"));
        if history {
            m.begin_history_fold();
        }
        m.apply(&ev(1, kind::TURN, json!({"turn":1,"boundary":"start"})));
        m.apply(&ev(
            2,
            kind::TURN,
            json!({"turn":1,"boundary":"end","reason":{"kind":"completed"},
            "deliverables":[{"path":"raw/a.rs","description":"Previous"}]}),
        ));
        m.apply(&ev(3, kind::TURN, json!({"turn":2,"boundary":"start"})));
        m.apply(&ev(
            4,
            kind::ASSISTANT_MESSAGE,
            json!({"content":"between deliveries"}),
        ));
        m.apply(&ev(5, kind::TURN, json!({"turn":2,"boundary":"end","reason":{"kind":"completed"},
            "changes":{"turn":2,"seq":4,"token":"live","snapshot":false,"total":1,"added":5,"deleted":3,
            "files":[{"path":"raw/a.rs","display":"tool.rs","added":5,"deleted":3,
                "binary":false,"oversized":false,"previewable":true,"presented":true}]},
            "deliverables":[{"path":"raw/a.rs","description":"Source\ncode"},{"path":" "},
                {"path":"b.rs","description":"Second"}]})));
        if history {
            m.end_history_fold();
        }
        m.set_focus(FullscreenFocus::Timeline);
        m.follow = false;
        let group_title = tw!(k::FS_FILE_DELIVERED, "name" => tw!(k::CHANGE_COUNT,"n" => 2));
        let screen = render_text(&mut m, 120, 36);
        for label in [
            "Previous",
            "between deliveries",
            "+5 -3",
            &group_title,
            "Source code",
            "Second",
        ] {
            assert_eq!(screen.matches(label).count(), 1, "{screen}");
        }
        assert!(
            screen.contains("├─ ▸ ") && screen.contains("└─ ▸ b.rs"),
            "{screen}"
        );
        let group = m.nodes.iter().find(|n| *n.title == group_title).unwrap().id;
        let tools = m
            .nodes
            .iter()
            .find(|n| n.title.contains("+5 -3"))
            .unwrap()
            .id;
        m.selected_id = Some(group);
        assert!(m.selected_actionable_file().is_none());
        m.move_selection(1);
        assert_eq!(m.selected_actionable_file(), Some("raw/a.rs"));
        m.set_selected_fold(false);
        let first = m.change_actions.pop().unwrap();
        assert_eq!(first.values.as_ref().unwrap()["turn"], 2);
        assert_eq!(first.values.as_ref().unwrap()["path"], "raw/a.rs");
        m.move_selection(1);
        assert_eq!(m.copy_text().as_deref(), Some("b.rs"));
        m.set_selected_fold(false);
        let second = m.change_actions.pop().unwrap();
        assert_eq!(second.values.as_ref().unwrap()["path"], "b.rs");
        assert!(m.apply_change_preview(
            &json!({"requestId": first.request_id, "lines":["+first preview"]})
        ));
        let frame = render_text(&mut m, 56, 30);
        assert!(
            frame.contains("│   +first preview") && frame.contains("└─ ▾ b.rs"),
            "{frame}"
        );
        m.selected_id = Some(tools);
        m.set_selected_fold(false);
        m.move_selection(1);
        m.set_selected_fold(false);
        let tool = m.change_actions.pop().unwrap();
        assert_eq!(tool.values.as_ref().unwrap()["token"], "live");
        m.move_selection(-1);
        m.set_selected_fold(true);
        assert_eq!(m.change_actions.pop().unwrap().request_id, tool.request_id);
        assert!(m.change_actions.is_empty());
        assert!(render_text(&mut m, 120, 36).contains("+first preview"));
        m.move_selection(1);
        assert_eq!(m.selected_id, Some(group));
        m.set_selected_fold(true);
        assert_eq!(m.selected_id, Some(group));
        let cancel = m.change_actions.pop().unwrap();
        assert_eq!(cancel.scope.as_deref(), Some("cancel"));
        assert_eq!(cancel.request_id, second.request_id);
        assert!(
            !m.apply_change_preview(&json!({"requestId": second.request_id,"lines":["+stale"]}))
        );
        m.scroll_lines(-36);
        m.selected_id = Some(group);
        let closed = render_text(&mut m, 120, 36);
        assert!(
            !closed.contains("Second") && !closed.contains("+first preview"),
            "{closed}"
        );
        assert!(
            closed.contains("Previous") && closed.contains("+5 -3"),
            "{closed}"
        );
        m.rebuild_projection();
        assert_eq!(closed, render_text(&mut m, 120, 36));
        m.set_selected_fold(false);
        let saved = m.take_pure_history();
        let mut restored = PresentationModel::new();
        restored.set_display_items(&items);
        restored.restore_pure_history(saved);
        let screen = render_text(&mut restored, 120, 36);
        assert!(
            screen.contains("Second") && !screen.contains("+first preview"),
            "{screen}"
        );
        items.insert("deliverables".into(), false);
        restored.set_display_items(&items);
        let screen = render_text(&mut restored, 120, 36);
        assert!(
            !screen.contains("Second")
                && !screen.contains(&group_title)
                && screen.contains("+5 -3"),
            "{screen}"
        );
    }
}

#[test]
fn delivery_preview_retains_path_and_rejects_cancelled_reply() {
    let mut m = PresentationModel::new();
    let mut items = preset_items("verbose");
    items.insert("deliverables".into(), true);
    m.set_display_items(&items);
    m.apply(&ev(1, kind::TURN, json!({"turn":1,"boundary":"start"})));
    m.apply(&ev(2,kind::TURN,json!({"turn":1,"boundary":"end","reason":{"kind":"completed"},"deliverables":[{"path":"raw/a.rs","description":"Label"}]})));
    m.selected_id = Some(
        m.nodes
            .iter()
            .find(|n| n.display_item.as_deref() == Some("deliverables"))
            .unwrap()
            .id,
    );
    m.set_focus(FullscreenFocus::Timeline);
    let collapsed = render_text(&mut m, 120, 30);
    let title = collapsed
        .lines()
        .find(|line| line.contains("Label"))
        .unwrap();
    assert!(
        title.contains("▸ ") && !title.contains("└─") && !title.contains("├─"),
        "{title}"
    );
    let narrow = m.viewport(16, 20);
    assert_eq!(
        narrow
            .row_node_ids
            .iter()
            .filter(|id| **id == m.selected_id)
            .count(),
        1
    );
    m.viewport(120, 30);
    m.toggle_selected_fold();
    let req = m.change_actions.pop().unwrap();
    assert_eq!(req.values.as_ref().unwrap()["turn"], 1);
    assert_eq!(req.values.unwrap()["path"], "raw/a.rs");
    let frame = render_text(&mut m, 120, 30);
    assert!(
        frame.contains("raw/a.rs") && frame.contains(tr(k::CHANGE_LOADING)),
        "{frame}"
    );
    m.toggle_selected_fold();
    let cancel = m.change_actions.pop().unwrap();
    assert_eq!(cancel.scope.as_deref(), Some("cancel"));
    assert_eq!(cancel.request_id, req.request_id);
    assert!(!m.apply_change_preview(&json!({"requestId":req.request_id,"lines":["late"]})));
    m.toggle_selected_fold();
    let req = m.change_actions.pop().unwrap();
    assert!(m.apply_change_preview(&json!({"requestId":req.request_id,"lines":["@@","-old","+new","3","4","5","6","7","8","overflow"]})));
    let frame = render_text(&mut m, 120, 30);
    assert!(
        frame.contains("   raw/a.rs") && frame.contains("   +new") && !frame.contains("overflow"),
        "{frame}"
    );
    assert_eq!(m.selected_actionable_file(), Some("raw/a.rs"));
    assert!(!format!("{:?}", m.minimal_replay_blocks_all()).contains("+new"));
}

fn streaming_run() -> (PresentationModel, serde_json::Value) {
    let mut model = PresentationModel::new();
    model.set_display_preset(Some("default"));
    model.set_display_items(&preset_items("default"));
    model.session_id = Some("parent".into());
    for seq in 1..=24 {
        model.apply(&ev(
            seq,
            kind::USER_MESSAGE,
            json!({"content":format!("prompt {seq}")}),
        ));
    }
    model.apply(&ev(
        25,
        kind::ASSISTANT_CHUNK,
        json!({"thinking":"planning"}),
    ));
    model.apply(&ev(
        26,
        kind::ASSISTANT_MESSAGE,
        json!({"thinking":"planning done"}),
    ));
    add_read_pair(&mut model, 27, "read", "a.rs");
    model.apply(&ev(
        29,
        kind::TOOL_CALL,
        json!({"callId":"run","name":"bash","view":{"card":"terminal","title":"tail -f"}}),
    ));
    let job = json!({"jobId":"j","owner":"parent","kind":"bash","label":"tail -f","startedAt":1,
        "toolCall":{"callId":"run","rootCallId":"run"}});
    model.apply(&ev(30, kind::JOB_REGISTERED, job.clone()));
    (model, job)
}

fn stream_output(model: &mut PresentationModel, at: u32, channel: &str, spill: bool) {
    let mut payload = json!({
        "sessionId":"parent","generation":1,"jobId":"j","jobOwner":"parent","jobKind":"bash","jobLabel":"tail -f",
        "chunks":[{"at":at,"text":"chunk\n","channel":channel}],
        "fromTotal":at,"toTotal":at+6,"lossy":false,"channels":[channel]
    });
    if spill {
        payload["spillPaths"] = json!(["/tmp/run.log"]);
    }
    model.apply_job_output(&crate::work_surfaces::parse_job_output(&payload).unwrap());
}

#[test]
fn collapsed_command_stays_in_place_through_spill_and_settlement() {
    let (mut model, mut job) = streaming_run();
    let before = model.viewport(56, 10);
    assert!(before.scrollbar.top > 0);
    assert!(
        before
            .rows
            .iter()
            .any(|row| row.to_string().contains("执行 × 1"))
    );
    let selected = model.selected_id();
    let check = |model: &mut PresentationModel| {
        let frame = model.viewport(56, 10);
        assert_eq!(
            frame.scrollbar,
            before.scrollbar,
            "{}",
            render_text(model, 56, 10)
        );
        assert_eq!(frame.row_node_ids, before.row_node_ids);
        assert_eq!(model.selected_id(), selected);
        assert!(model.follow());
    };
    stream_output(&mut model, 0, "stdout", false);
    check(&mut model);
    stream_output(&mut model, 6, "stderr", true);
    check(&mut model);
    model.apply_live_job_snapshot(&[serde_json::from_value(
        json!({"id":"j","kind":"bash","label":"tail -f","status":"running"}),
    )
    .unwrap()]);
    check(&mut model);
    stream_output(&mut model, 12, "stdout", false);
    check(&mut model);
    model.apply_live_job_snapshot(&[]);
    check(&mut model);
    job["status"] = json!("completed");
    job["finishedAt"] = json!(5);
    job["cause"] = json!("producer");
    job["producerReported"] = json!(true);
    model.apply(&ev(31, kind::JOB_SETTLED, job));
    check(&mut model);
    model.apply(&ev_t(
        32,
        kind::TOOL_RESULT,
        6.0,
        json!({"callId":"run","name":"bash","isError":false,
            "view":{"card":"terminal","title":"tail -f","exitCode":0}}),
    ));
    check(&mut model);
    model.apply(&ev(
        33,
        kind::TOOL_CALL,
        json!({"name":"subagent","callId":"child"}),
    ));
    check(&mut model);
    model.apply(&ev(
        34,
        kind::TOOL_RESULT,
        json!({"name":"subagent","callId":"child","isError":false}),
    ));
    check(&mut model);
    model.apply(&ev(35, kind::ASSISTANT_CHUNK, json!({"content":"answer"})));
    let prose = render_text(&mut model, 80, 10);
    assert!(
        prose.contains("执行 × 1") && prose.contains("answer"),
        "{prose}"
    );
}

#[test]
fn offscreen_collapsed_output_keeps_the_reading_scrollbar() {
    let (mut model, _) = streaming_run();
    model.viewport(20, 6);
    model.scroll_lines(-50);
    let before = model.viewport(20, 6);
    assert!(!model.follow());
    stream_output(&mut model, 0, "stdout", false);
    stream_output(&mut model, 6, "stderr", true);
    let after = model.viewport(20, 6);
    assert_eq!(after.rows, before.rows);
    assert_eq!(after.scrollbar, before.scrollbar);
    assert!(!model.follow());
}

#[test]
fn standalone_collapsed_output_keeps_one_counter_row_across_channels() {
    let mut model = PresentationModel::new();
    model.set_display_preset(Some("default"));
    model.set_display_items(&preset_items("default"));
    model.session_id = Some("parent".into());
    stream_output(&mut model, 0, "stdout", false);
    let before = model.viewport(42, 8);
    assert!(
        before
            .rows
            .iter()
            .any(|row| row.to_string().contains("stdout"))
    );
    stream_output(&mut model, 6, "stderr", false);
    let after = model.viewport(42, 8);
    assert_eq!(
        after.scrollbar,
        before.scrollbar,
        "{}",
        render_text(&mut model, 42, 8)
    );
    let wide = render_text(&mut model, 80, 8);
    assert!(
        wide.contains("stdout/stderr") && !wide.contains("chunk"),
        "{wide}"
    );
    model.toggle_selected_fold();
    assert!(render_text(&mut model, 80, 8).contains("[stderr] chunk"));
}

#[test]
fn collapsed_command_keeps_keyboard_focus_when_promoted() {
    let mut model = group_running_model();
    model.session_id = Some("parent".into());
    let call = json!({"callId":"run","name":"bash","view":{"card":"terminal","title":"tail -f"}});
    model.apply(&ev(3, kind::TOOL_CALL, call));
    model.apply(&ev(
        4,
        kind::JOB_REGISTERED,
        json!({
            "jobId":"j","owner":"parent","kind":"bash","label":"tail -f","startedAt":1,
            "toolCall":{"callId":"run","rootCallId":"run"}
        }),
    ));
    model.set_focus(FullscreenFocus::Timeline);
    model.viewport(80, 12);
    model.move_selection(-1);
    model.move_selection(1);
    assert!(model.selected_is_group() && !model.follow());
    stream_output(&mut model, 0, "stdout", true);
    model.apply(&ev(
        5,
        kind::TOOL_RESULT,
        json!({
            "callId":"run","name":"bash","isError":false,
            "view":{"card":"terminal","title":"tail -f","output":"first part"}
        }),
    ));
    let folded = render_text(&mut model, 80, 12);
    assert!(
        folded.contains("tail -f") && !folded.contains("first part"),
        "{folded}"
    );
    model.toggle_selected_fold();
    let expanded = render_text(&mut model, 80, 12);
    assert!(expanded.contains("first part"), "{expanded}");
    assert!(!model.follow());
}

#[test]
fn split_keeps_focus_and_viewport_on_first_execution() {
    for failed in [false, true] {
        for calls in [&["run"][..], &["run", "a", "b"], &["a", "b", "run"]] {
            let mut model = group_running_model();
            model.session_id = Some("parent".into());
            let first = calls[0] == "run";
            for (i, id) in calls.iter().enumerate() {
                model.apply(&ev(
                    3 + i as u32,
                    kind::TOOL_CALL,
                    json!({"callId":id,"name":"bash","view":{"card":"terminal","title":"tail -f"}}),
                ));
            }
            model.apply(&ev(
                6,
                kind::JOB_REGISTERED,
                json!({
                    "jobId":"j","owner":"parent","kind":"bash","label":"tail -f","startedAt":1,
                    "toolCall":{"callId":"run","rootCallId":"run"}
                }),
            ));
            model.set_focus(FullscreenFocus::Timeline);
            model.viewport(80, 10);
            let group = model.entries.last().unwrap();
            let ids = group.member_ids.as_ref().unwrap();
            assert_eq!(ids.len(), calls.len());
            let old = group.primary_id();
            let expected = if first { ids[0] } else { old };
            model.follow = false;
            model.selected_id = Some(old);
            model.anchor = Some(StableAnchor {
                node_id: old,
                row_offset: 0,
                viewport_offset: 0,
            });
            let before = model.viewport(80, 10);
            if !failed {
                stream_output(&mut model, 0, "stdout", true);
            }
            model.apply(&ev(
                7,
                kind::TOOL_RESULT,
                json!({
                    "callId":"run","name":"bash","isError":failed,
                    "view":{"card":"terminal","title":"tail -f","output":"first part",
                            "exitCode":if failed {1}else{0}}
                }),
            ));
            let after = model.viewport(80, 10);
            assert_eq!(model.selected_id(), Some(expected));
            assert_eq!(model.anchor.as_ref().unwrap().node_id, expected);
            let row = before
                .row_node_ids
                .iter()
                .position(|id| *id == Some(old))
                .unwrap();
            assert_eq!(after.row_node_ids[row], Some(expected));
            assert!(!model.follow());
        }
    }
}

#[test]
fn delivery_copies_raw_path() {
    let mut m = PresentationModel::new();
    let mut items = preset_items("verbose");
    items.insert("deliverables".into(), true);
    m.set_display_items(&items);
    m.apply(&ev(1, kind::TURN, json!({"turn":1,"boundary":"start"})));
    let path = "raw/a file.rs";
    m.apply(&ev(
        2,
        kind::TURN,
        json!({
            "turn":1,"boundary":"end","reason":{"kind":"completed"},
            "deliverables":[{"path":path,"description":"Label"}]
        }),
    ));
    m.selected_id = Some(
        m.nodes
            .iter()
            .find(|n| n.display_item.as_deref() == Some("deliverables"))
            .unwrap()
            .id,
    );
    assert_eq!(m.copy_text().as_deref(), Some(path));
    m.toggle_selected_fold();
    assert_eq!(m.copy_text().as_deref(), Some(path));
}

#[test]
fn narrow_collapsed_command_stays_fixed() {
    for preset in ["verbose", "custom"] {
        let mut model = PresentationModel::new();
        model.set_display_preset(Some(preset));
        model.set_display_items(&preset_items("verbose"));
        model.session_id = Some("parent".into());
        stream_output(&mut model, 0, "stdout", false);
        let before = model.viewport(40, 10);
        for (at, channel, spill) in [(6, "stderr", false), (12, "stdout", true)] {
            stream_output(&mut model, at, channel, spill);
            let after = model.viewport(40, 10);
            assert_eq!(
                before.scrollbar,
                after.scrollbar,
                "{preset} {}",
                render_text(&mut model, 40, 10)
            );
            assert_eq!(before.row_node_ids, after.row_node_ids);
        }
        model.toggle_selected_fold();
        let expanded = render_text(&mut model, 40, 24);
        assert!(
            expanded.contains("[stderr] chunk")
                && expanded.matches("[stdout] chunk").count() == 2
                && expanded
                    .split_whitespace()
                    .collect::<String>()
                    .contains("stdout/stderr·Enter查看"),
            "{expanded}"
        );
    }
}

#[test]
fn single_change_keeps_tree_and_hint_within_width() {
    let mut model = PresentationModel::new();
    model.apply(&ev(1, kind::TURN, json!({"turn":1,"boundary":"start"})));
    model.apply(&ev(2, kind::TURN, json!({"turn":1,"boundary":"end","reason":{"kind":"completed"},
        "changes":{"turn":1,"seq":1,"token":"live","snapshot":false,"total":1,"added":1,"deleted":0,
        "files":[{"display":"one.rs","added":1,"deleted":0,"binary":false,"oversized":false,"previewable":true,"presented":false}]}})));
    let mut file = model
        .nodes
        .iter()
        .find(|n| matches!(n.change, Some(changes::ChangeRow::File { .. })))
        .unwrap()
        .clone();
    for collapsed in [true, false] {
        file.collapsed = collapsed;
        file.body = "+line".repeat(20);
        for width in [40, 50, 60, 100] {
            let mut rows = changes::render(
                &mut read::ReadRows::default(),
                &file,
                file.change.as_ref().unwrap(),
                width,
                false,
            );
            changes::add_hint(&mut rows[0]);
            let label = rows[0].to_string();
            assert!(
                label.contains(if collapsed {
                    "└─ ▸ one.rs"
                } else {
                    "└─ ▾ one.rs"
                }),
                "{label}"
            );
            assert!(rows.iter().all(|r| r.width() <= width));
            if width == 100 {
                assert!(label.contains(tr(k::KEYS_ORCA_INLINE)));
            }
            if !collapsed {
                assert!(rows.len() > 2);
                assert!(
                    rows[1..].iter().all(|r| r
                        .to_string()
                        .chars()
                        .skip(1)
                        .take(5)
                        .all(|c| c == ' '))
                );
            }
        }
    }
}

#[test]
fn patch_host_hunks_and_fold_defaults() {
    for stopped in [false, true] {
        let mut m = PresentationModel::new();
        m.set_display_preset(Some("default"));
        let raw = if stopped {
            "Patch stopped after 1 of 2 operations.\nCompleted:\nM src/a.txt\nFailed:\n- operation 2 (update b, patch line 8): mismatch"
        } else {
            "Success. Updated the following files:\nM src/a.txt"
        };
        let diffs = json!([{"path":"src/a.txt","oldText":"gamma","newText":"GAMMA"},{"path":"src/a.txt","oldText":"alpha\nbeta","newText":"ALPHA\nbeta"}]);
        m.apply(&ev(
            1,
            kind::TOOL_CALL,
            json!({"name":"apply_patch","callId":"p"}),
        ));
        m.apply(&ev(2,kind::TOOL_RESULT,json!({"name":"apply_patch","callId":"p","isError":false,"rawContent":raw,"rawMeta":{"stopped":stopped,"diffs":diffs},"view":{"card":"diff","patchResult":true,"diffs":diffs}})));
        m.jump_end();
        let closed = render_text(&mut m, 80, 24);
        assert!(
            !closed.contains("src/a.txt") && closed.contains("+2 -2"),
            "{closed}"
        );
        assert_eq!(
            closed
                .matches(if stopped { "失败" } else { "已改" })
                .count(),
            1,
            "{closed}"
        );
        assert_eq!(closed.contains("mismatch"), stopped, "{closed}");
        for preset in ["verbose", "default", "verbose"] {
            m.set_display_preset(Some(preset));
            m.set_display_items(&preset_items(preset));
            let frame = render_text(&mut m, 80, 24);
            assert_eq!(frame.contains("src/a.txt"), preset == "verbose", "{frame}");
            assert!(
                !frame.contains("冲突") && !frame.contains("详情") && !frame.contains("ALPHA"),
                "{frame}"
            );
        }
        let files = render_text(&mut m, 80, 24);
        m.set_timeline_rect(Some(Rect::new(0, 0, 80, 24)));
        let row = files
            .lines()
            .position(|line| line.contains("src/a.txt"))
            .expect(&files);
        Gesture::default().click(
            &mut m,
            MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: 10,
                row: row as u16,
                modifiers: KeyModifiers::NONE,
            },
        );
        let open = render_text(&mut m, 80, 24);
        for needle in ["- gamma", "+ GAMMA", "- alpha", "+ ALPHA"] {
            assert_eq!(open.matches(needle).count(), 1, "{open}");
        }
        let history = m.take_pure_history();
        m.set_display_preset(Some("default"));
        m.restore_pure_history(history);
        let restored = render_text(&mut m, 80, 24);
        assert!(
            !restored.contains("src/a.txt") && !restored.contains("+ ALPHA"),
            "{restored}"
        );
        m.set_display_preset(Some("verbose"));
        let restored = render_text(&mut m, 80, 24);
        assert!(
            restored.contains("src/a.txt") && !restored.contains("+ ALPHA"),
            "{restored}"
        );
        let lines: Vec<_> = m.nodes()[0]
            .patch_rows
            .iter()
            .flat_map(|r| r.diff_lines())
            .map(|(l, _)| l.to_string())
            .collect();
        assert_eq!(lines.iter().filter(|s| s.starts_with("+ ")).count(), 2);
    }
}

#[test]
fn patch_host_outcome_precedes_preview_and_has_no_empty_disclosure() {
    let success = "Success. Updated the following files:\nM a.txt";
    let stopped =
        "Patch stopped after 0 of 1 operations.\nNot executed:\n- operation 1 (delete a.txt)";
    for (payload, label, files) in [
        (json!({"rawContent":success}), "✓ 已改 · 1", true),
        (
            json!({"view":{"content":[{"type":"text","text":success}]}}),
            "✓ 已改 · 1",
            true,
        ),
        (
            json!({"isError":false,"view":{"diffs":[{"path":"a.txt","oldText":"x","newText":"y"}]}}),
            "✓ 成功",
            false,
        ),
        (
            json!({"isError":false,"rawContent":"Success. No operations in patch."}),
            "未改动任何文件",
            false,
        ),
        (
            json!({"isError":true,"rawContent":success}),
            "✕ 失败",
            false,
        ),
        (
            json!({"rawContent":success,"rawMeta":{"stopped":true}}),
            "中途停住",
            false,
        ),
        (
            json!({"isError":false,"rawContent":stopped,"rawMeta":{"stopped":true}}),
            "中途停住",
            true,
        ),
        (json!({}), "写入结果未确认", false),
    ] {
        for preset in ["default", "verbose", "custom", "debug"] {
            let mut m = PresentationModel::new();
            m.set_display_preset(Some(preset));
            m.set_display_items(&preset_items(preset));
            m.begin_history_fold();
            m.apply(&ev(
                1,
                kind::TOOL_CALL,
                json!({"name":"apply_patch","callId":"p"}),
            ));
            let mut result = payload.clone();
            result["name"] = json!("apply_patch");
            result["callId"] = json!("p");
            m.apply(&ev(2, kind::TOOL_RESULT, result));
            m.end_history_fold();
            m.selected_id = None;
            let frame = render_text(&mut m, 100, 24);
            let line = frame.lines().find(|l| l.contains("补丁")).expect(&frame);
            assert_eq!(
                frame.matches(label).count(),
                1,
                "{payload} {preset} {frame}"
            );
            assert_eq!(line.contains('▸') || line.contains('▾'), files, "{frame}");
            if label == "中途停住" || label == "✕ 失败" {
                assert!(line.contains("✕ 失败") && !line.contains("已改"), "{line}");
                if crate::theme::color_support() == crate::theme::ColorSupport::Mono {
                    assert!(line.contains("异常"), "{line}");
                } else {
                    assert!(line.contains('▍') || line.contains('▎'), "{line}");
                }
            }
            if label == "✓ 成功" {
                assert!(
                    !frame.contains("a.txt") && !frame.contains("+1") && !line.contains('1'),
                    "{frame}"
                );
            }
            if payload["rawContent"] == stopped {
                assert_eq!(
                    frame.matches("未执行").count(),
                    usize::from(preset != "default"),
                    "{frame}"
                );
            }
        }
    }
}

#[test]
fn patch_e_preserves_usage_priority_outside_foldable_standard_receipts() {
    for preset in ["default", "verbose", "custom", "debug"] {
        for files in [true, false] {
            let mut m = PresentationModel::new();
            m.set_display_preset(Some(preset));
            let mut items = preset_items(preset);
            items.insert("turnUsage".into(), true);
            m.set_display_items(&items);
            m.apply(&ev_t(
                1,
                kind::TURN,
                1000.,
                json!({"turn":1,"boundary":"start"}),
            ));
            m.apply(&ev(
                2,
                kind::TOOL_CALL,
                json!({"callId":"k","name":"apply_patch","view":{"patchPlan":[]}}),
            ));
            let text = if files {
                "Success. Updated the following files:\nM first.txt"
            } else {
                "Success. No operations in patch."
            };
            m.apply(&ev(
                3,
                kind::TOOL_RESULT,
                json!({"callId":"k","name":"apply_patch","isError":false,"rawContent":text}),
            ));
            m.apply(&ev_t(4,kind::TURN,4000.,json!({"turn":1,"boundary":"end","reason":{"kind":"completed"},"turnUsage":{"uncachedInputTokens":700,"outputTokens":200,"totalTokens":1200,"cacheReadTokens":300,"cacheWriteTokens":0,"reasoningTokens":50}})));
            m.set_focus(FullscreenFocus::Timeline);
            m.jump_end();
            let before = render_text(&mut m, 110, 40);
            m.handle_key(&KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE));
            let after = render_text(&mut m, 110, 40);
            let usage = preset != "default" && !(files && preset == "verbose");
            assert_eq!(
                m.nodes().iter().any(|n| n.usage_expanded),
                usage,
                "{preset} {files} {after}"
            );
            assert_eq!(
                after.contains("first.txt") != before.contains("first.txt"),
                files && !usage,
                "{preset} {after}"
            );
        }
    }
}

#[test]
fn patch_failure_disclosure_and_debug_raw_sections_are_independent() {
    let mut m = PresentationModel::new();
    m.set_display_preset(Some("default"));
    m.set_display_items(&preset_items("default"));
    m.apply(&ev(1,kind::TOOL_CALL,json!({"name":"apply_patch","callId":"a","arguments":"{\"input\":\"original\"}","view":{"patchPlan":[]}})));
    m.apply(&ev(2,kind::TOOL_RESULT,json!({"name":"apply_patch","callId":"a","isError":false,"rawContent":"Patch stopped after 0 of 1 operations.\nNot executed:\n- operation 1 (delete alpha.txt)","rawMeta":{"stopped":true}})));
    m.set_timeline_rect(Some(Rect::new(0, 0, 80, 30)));
    let frame = render_text(&mut m, 80, 30);
    let (row, header) = frame
        .lines()
        .enumerate()
        .find(|(_, l)| l.contains("▸"))
        .expect(&frame);
    let col = unicode_width::UnicodeWidthStr::width(header.split_once('▸').unwrap().0);
    Gesture::default().click(
        &mut m,
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: col as u16,
            row: row as u16,
            modifiers: KeyModifiers::NONE,
        },
    );
    let opened = render_text(&mut m, 80, 30);
    assert_eq!(opened.matches("删  alpha.txt").count(), 1, "{opened}");
    m.set_display_preset(Some("debug"));
    m.set_display_items(&preset_items("debug"));
    let debug = render_text(&mut m, 100, 40);
    for needle in [
        "删  alpha.txt",
        "original",
        "Patch stopped after",
        "参数",
        "返回",
        "✕ 失败",
    ] {
        assert_eq!(debug.matches(needle).count(), 1, "{debug}");
    }
}

#[test]
fn free_reading_tracks_real_rows_across_wrap_fold_and_append() {
    use crate::tui::selection::Reading;
    let mut model = PresentationModel::new();
    let question = "  重复e\u{301}\n\n  重复e\u{301}\n第四行";
    model.apply(&ev(1, kind::USER_MESSAGE, json!({"content":question})));
    model.selected_id = Some(model.entries[0].primary_id());
    model.set_selected_fold(false);
    let reply = "check config 文件 1234567890123456789";
    model.apply(&ev(2, kind::ASSISTANT_MESSAGE, json!({"content":reply})));
    for width in [18, 80, 18] {
        let view = model.viewport(width, 24);
        let layout = model.read_layout();
        let mut doc = Reading::default();
        doc.observe(layout).unwrap();
        let first = layout.runs.first().unwrap();
        let last = layout.runs.last().unwrap();
        let middle = layout
            .runs
            .iter()
            .find(|r| r.span.start.part.block == last.span.start.part.block)
            .unwrap();
        let excerpt = doc.extract(&(middle.span.start..last.span.end)).unwrap();
        assert_eq!(&*excerpt.text, reply, "{:?}", view.rows);
        assert_eq!(excerpt.source.unwrap().bytes, 0..reply.len());
        let span = first.span.start..last.span.end;
        let across = doc.extract(&span).unwrap();
        assert_eq!(
            &*across.text,
            format!("{question}\n{reply}"),
            "{:?}",
            view.rows
        );
        assert!(across.source.is_none());
        assert!(layout.hit((0, first.row).into()).is_none());
        let mut buf = ratatui::buffer::Buffer::empty(Rect::new(0, 0, width, 24));
        for (i, line) in view.rows.iter().enumerate() {
            buf.set_line(0, i as u16, line, width);
        }
        layout.highlight(&mut buf, Rect::new(0, 0, width, 24), &span);
        assert!(
            buf[(first.cells.start, first.row)]
                .modifier
                .contains(Modifier::REVERSED)
        );
        assert_eq!(buf[(last.cells.start, last.row)].symbol(), "9");
    }
    let old = model.read_layout().runs[0].span.clone();
    model.apply(&ev(3, kind::USER_MESSAGE, json!({"content":"next"})));
    model.viewport(18, 24);
    assert_eq!(old, model.read_layout().runs[0].span);
    model.selected_id = Some(old.start.part.block);
    model.set_selected_fold(true);
    model.viewport(18, 24);
    let layout = model.read_layout();
    let mut doc = Reading::default();
    doc.observe(layout).unwrap();
    let end = layout
        .runs
        .iter()
        .rev()
        .find(|r| r.span.start.part.block == old.start.part.block)
        .unwrap()
        .span
        .end;
    let folded = doc.extract(&(old.start..end)).unwrap();
    assert!(!folded.text.contains("第四行"));
    assert!(!folded.text.contains('…'));
}

#[test]
fn free_pan_preserves_focus_across_cache_eviction_and_reverse() {
    use crate::tui::selection::Reading;
    let mut model = PresentationModel::new();
    for seq in 1..=100 {
        model.apply(&ev(
            seq,
            kind::USER_MESSAGE,
            json!({"content":format!("reply{seq}")}),
        ));
    }
    model.viewport(32, 5);
    let focus = model.selected_id;
    let mut doc = Reading::default();
    doc.observe(model.read_layout()).unwrap();
    let end = model.read_layout().runs.last().unwrap().span.end;
    for _ in 0..600 {
        if !model.pan_read(-1) {
            break;
        }
        model.viewport(32, 5);
        doc.observe(model.read_layout()).unwrap();
    }
    assert_eq!(model.scroll_top, 0);
    assert!(!model.cached_ids.contains(&end.part.block));
    let first = model.read_layout().runs.first().unwrap().span.start;
    let excerpt = doc.extract(&(first..end)).unwrap();
    assert_eq!(
        &*excerpt.text,
        (1..=100)
            .map(|s| format!("reply{s}"))
            .collect::<Vec<_>>()
            .join("\n")
    );
    for _ in 0..600 {
        if !model.pan_read(1) {
            break;
        }
        model.viewport(32, 5);
    }
    assert_eq!(model.read_layout().runs.last().unwrap().span.end, end);
    assert_eq!(model.selected_id, focus);
}

#[test]
fn free_reading_excludes_structured_line_numbers_and_keeps_code_indent() {
    use crate::tui::selection::{Layout, Reading};
    let mut m = PresentationModel::new();
    m.set_display_preset(Some("verbose"));
    m.set_display_items(&preset_items("verbose"));
    m.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId":"read","name":"read","view":{"card":"read","path":"a.rs"}}),
    ));
    m.apply(&ev(2,kind::TOOL_RESULT,json!({"callId":"read","name":"read","isError":false,"view":{"card":"read","path":"a.rs","lines":[{"number":42,"text":"  let value = 12345;"},{"number":43,"text":"  let value = 12345;"}]}})));
    m.jump_end();
    m.set_selected_fold(false);
    let check = |layout: &Layout, lines: &[Line<'static>], fixed: usize| {
        let mut doc = Reading::default();
        doc.observe(layout).unwrap();
        let row = lines
            .iter()
            .position(|line| line.to_string().contains("42 │"))
            .unwrap_or_else(|| panic!("{lines:?}"))
            - fixed;
        let mut runs = layout.runs.iter().filter(|r| r.row == row as u16);
        let span = runs.next().unwrap().span.start..runs.last().unwrap().span.end;
        assert_eq!(&*doc.extract(&span).unwrap().text, "  let value = 12345;");
    };
    let rows = m.viewport(80, 24);
    check(m.read_layout(), &rows.rows, 0);
    m.open_viewer();
    let reader = m.viewer.as_mut().unwrap();
    let lines = reader.lines(80, 24);
    let area = reader.read_area(Rect::new(0, 0, 80, 24));
    check(reader.read_layout(), &lines, area.y as usize);
}

#[test]
fn free_stream_append_freezes_the_painted_tail_and_replacement_cancels() {
    use crate::tui::selection::*;
    let mut model = PresentationModel::new();
    model.apply(&ev(1, kind::ASSISTANT_CHUNK, json!({"text":"hello"})));
    model.viewport(40, 6);
    let view = ViewKey {
        path: vec![],
        surface: Surface::Timeline,
        opening: 1,
    };
    let mut c = SelectionController::default();
    let now = std::time::Instant::now();
    let send = |c: &mut SelectionController, m: &PresentationModel, input| {
        c.reduce(
            input,
            &ReadFrame {
                view: &view,
                layout: m.read_layout(),
                area: Rect::new(0, 0, 38, 6),
                status_row: None,
                can_retry_key: true,
                can_quote: true,
                valid: &|f| m.read_valid(f),
            },
            now,
        )
    };
    let first = &model.read_layout().runs[0];
    let p = ratatui::layout::Position::new(first.cells.start, first.row);
    send(
        &mut c,
        &model,
        Input::Down(p, Some(Click::Text(first.span.start.part.block))),
    );
    assert_eq!(
        send(&mut c, &model, Input::Move((p.x + 2, p.y).into())),
        vec![Effect::Pin]
    );
    model.pan_read(0);
    model.apply(&ev(2, kind::ASSISTANT_CHUNK, json!({"text":"hello more"})));
    model.viewport(40, 6);
    assert!(send(&mut c, &model, Input::Redraw).is_empty());
    let copy = send(&mut c, &model, Input::Up((38, p.y).into(), None));
    assert!(
        matches!(&copy[..],[Effect::Copy(_,e)] if &*e.text=="hello" && e.source.is_none()),
        "{copy:?}"
    );
    model.apply(&ev(3, kind::ASSISTANT_CHUNK, json!({"text":"changed"})));
    model.viewport(40, 6);
    assert_eq!(
        send(&mut c, &model, Input::Redraw),
        vec![Effect::Invalidated]
    );
    assert!(c.span().is_none());
}

fn free_tool_excerpt(m: &PresentationModel, first: usize, last: usize) -> String {
    let layout = m.read_layout();
    let mut doc = crate::tui::selection::Reading::default();
    doc.observe(layout).unwrap();
    let start = layout
        .runs
        .iter()
        .find(|r| r.row == first as u16)
        .unwrap()
        .span
        .start;
    let end = layout
        .runs
        .iter()
        .rev()
        .find(|r| r.row == last as u16)
        .unwrap()
        .span
        .end;
    doc.extract(&(start..end)).unwrap().text.to_string()
}

fn free_terminal_model(output: &str) -> PresentationModel {
    let mut m = PresentationModel::new();
    m.set_display_preset(Some("verbose"));
    m.set_display_items(&preset_items("verbose"));
    m.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"callId":"t","name":"terminal","view":{"card":"terminal","command":"echo"}}),
    ));
    m.apply(&ev(2,kind::TOOL_RESULT,json!({"callId":"t","name":"terminal","isError":false,"view":{"card":"terminal","command":"echo","output":output,"exitCode":0}})));
    m.jump_end();
    m.set_selected_fold(false);
    m
}

#[test]
fn free_tool_wraps_keep_raw_indent_blank_lines_and_words() {
    let output = "  first word 中文e\u{301} 1234567890123456789\n\n  same";
    let mut m = free_terminal_model(output);
    for width in [29, 100] {
        let viewport = m.viewport(width, 24);
        let row = |needle: &str| {
            viewport
                .rows
                .iter()
                .position(|l| l.to_string().contains(needle))
                .unwrap_or_else(|| panic!("{:?}", viewport.rows))
        };
        assert_eq!(
            free_tool_excerpt(&m, row("first"), row("same")),
            output,
            "{:?}",
            viewport.rows
        );
    }
}

#[test]
fn free_patch_wraps_keep_diff_signs_without_card_edges() {
    let mut m = PresentationModel::new();
    m.set_display_preset(Some("verbose"));
    m.set_display_items(&preset_items("verbose"));
    let before = "  first same word 12345678901234567890123456789";
    let after = "  last 中文 98765432109876543210987654321";
    let path = "very/long/filename/that/wraps/even/on/a/medium/screen.rs";
    m.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"name":"apply_patch","callId":"c","view":{"patchPlan":[]}}),
    ));
    m.apply(&ev(2,kind::TOOL_RESULT,json!({"name":"apply_patch","callId":"c","isError":false,"rawContent":format!("Success. Updated the following files:\nM {path}"),"rawMeta":{"diffs":[{"path":path,"oldText":before,"newText":after}]},"view":{"card":"diff","patchResult":true}})));
    m.jump_end();
    let id = m.selected_id.unwrap();
    let node = m.node_mut(id).unwrap();
    node.patch_open = node
        .patch_rows
        .iter()
        .position(|p| p.diff_lines().next().is_some());
    node.collapsed = false;
    node.version += 1;
    m.invalidate(id);
    for width in [30, 96] {
        let viewport = m.viewport(width, 26);
        let row = |needle: &str| {
            viewport
                .rows
                .iter()
                .position(|l| l.to_string().contains(needle))
                .unwrap_or_else(|| panic!("{:?}", viewport.rows))
        };
        let file = free_tool_excerpt(&m, row("╭") + 1, row("- ") - 1);
        assert!(
            file.contains(path) && !file.contains(['│', '▾']),
            "{file:?}"
        );
        assert!(!file.contains("     "), "{file:?}");
        assert_eq!(
            free_tool_excerpt(&m, row("- "), row("╰") - 1),
            format!("-{before}\n+{after}"),
            "{:?}",
            viewport.rows
        );
    }
}

fn free_offscreen_update(
    width: u16,
    height: u16,
    update: PresentationEvent,
) -> Result<String, crate::tui::selection::Invalidated> {
    use crate::tui::selection::*;
    let mut m = PresentationModel::new();
    for seq in 1..=48 {
        m.apply(&ev(
            seq,
            kind::USER_MESSAGE,
            json!({"content":format!("row{seq}")}),
        ));
    }
    m.apply(&ev(49, kind::ASSISTANT_CHUNK, json!({"text":"original"})));
    m.scroll_to_row(0);
    m.viewport(width, height);
    let tail = m.entries.last().unwrap().primary_id();
    assert!(!m.cached_ids.contains(&tail));
    let view = ViewKey {
        path: vec![],
        surface: Surface::Timeline,
        opening: 1,
    };
    let mut c = SelectionController::default();
    let send = |c: &mut SelectionController, m: &PresentationModel, input| {
        c.reduce(
            input,
            &ReadFrame {
                view: &view,
                layout: m.read_layout(),
                area: Rect::new(0, 0, width - 2, height),
                status_row: None,
                can_retry_key: true,
                can_quote: true,
                valid: &|f| m.read_valid(f),
            },
            std::time::Instant::now(),
        )
    };
    let r = &m.read_layout().runs[0];
    let start = ratatui::layout::Position::new(r.cells.start, r.row);
    let end = ratatui::layout::Position::new(width - 2, height);
    send(&mut c, &m, Input::Down(start, None));
    assert_eq!(send(&mut c, &m, Input::Move(end)), vec![Effect::Pin]);
    m.pan_read(0);
    m.apply(&update);
    for _ in 0..260 {
        m.viewport(width, height);
        if send(&mut c, &m, Input::Redraw).contains(&Effect::Invalidated) {
            assert!(send(&mut c, &m, Input::Up(end, None)).is_empty());
            return Err(Invalidated);
        }
        if !m.pan_read(1) {
            break;
        }
    }
    assert!(!m.cached_ids.contains(&m.entries[0].primary_id()));
    assert_eq!(m.selected_id, None);
    let result = send(&mut c, &m, Input::Up(end, None));
    c.clear();
    m.apply(&ev(
        51,
        kind::USER_MESSAGE,
        json!({"content":"after clear"}),
    ));
    assert!(m.follow);
    match &result[..] {
        [Effect::Copy(_, e)] => Ok(e.text.to_string()),
        [Effect::Invalidated] => Err(Invalidated),
        _ => panic!("{result:?}"),
    }
}

#[test]
fn free_offscreen_stream_growth_keeps_original_tail() {
    let mut rows = (1..=48).map(|i| format!("row{i}")).collect::<Vec<_>>();
    rows.push("original".into());
    for (width, height) in [(16, 4), (32, 5), (100, 14)] {
        let next = "original more words 12345";
        for update in [
            ev(50, kind::ASSISTANT_CHUNK, json!({"text":next})),
            ev(50, kind::ASSISTANT_MESSAGE, json!({"content":next})),
        ] {
            assert_eq!(
                free_offscreen_update(width, height, update).unwrap(),
                rows.join("\n")
            );
        }
    }
}

#[test]
fn free_offscreen_new_block_is_outside_the_pressed_document() {
    let result = free_offscreen_update(
        32,
        5,
        ev(50, kind::USER_MESSAGE, json!({"content":"extra"})),
    )
    .unwrap();
    assert!(result.ends_with("row48\noriginal"), "{result:?}");
}

#[test]
fn free_offscreen_replacement_never_copies_a_new_tail() {
    for text in ["changed", "original\u{301}"] {
        assert_eq!(
            free_offscreen_update(32, 5, ev(50, kind::ASSISTANT_CHUNK, json!({"text":text}))),
            Err(crate::tui::selection::Invalidated)
        );
    }
}

#[test]
fn free_reverse_keeps_evicted_stream_prefix_and_detects_a_late_edit() {
    use crate::tui::selection::Reading;
    for (width, height) in [(16, 4), (84, 12)] {
        let mut model = PresentationModel::new();
        let mut expected = Vec::new();
        for seq in 1..=80 {
            let line = format!("line {seq}");
            model.apply(&ev(seq, kind::USER_MESSAGE, json!({"content":line})));
            expected.push(line);
        }
        let tail = "hello abc";
        model.apply(&ev(81, kind::ASSISTANT_CHUNK, json!({"text":tail})));
        expected.push(tail.into());
        model.viewport(width, height);
        let focus = model.selected_id;
        let end = model.read_layout().runs.last().unwrap().span.end;
        let mut doc = Reading::default();
        doc.observe(model.read_layout()).unwrap();
        model.pan_read(0);
        model.apply(&ev(
            82,
            kind::ASSISTANT_CHUNK,
            json!({"text":"hello abcdefghijklm"}),
        ));
        for _ in 0..500 {
            model.viewport(width, height);
            doc.observe(model.read_layout()).unwrap();
            if !model.pan_read(-1) {
                break;
            }
        }
        assert_eq!(model.scroll_top, 0);
        let start = model.read_layout().runs.first().unwrap().span.start;
        assert_eq!(
            &*doc.extract(&(start..end)).unwrap().text,
            expected.join("\n")
        );
        assert!(!model.cached_ids.contains(&end.part.block));
        assert_eq!(model.selected_id, focus);
        model.apply_user_update(70, "changed");
        for _ in 0..500 {
            if !model.pan_read(1) {
                panic!("replacement went unnoticed");
            }
            model.viewport(width, height);
            if doc.observe(model.read_layout()).is_err() {
                break;
            }
        }
    }
}

#[test]
fn free_terminal_preview_omits_fold_hint_and_never_restores_hidden_rows() {
    let mut m = free_terminal_model("one\ntwo\nhidden\nalso hidden\nthree\nfour\nfive");
    for width in [24, 88] {
        let viewport = m.viewport(width, 24);
        let row = |needle: &str| {
            viewport
                .rows
                .iter()
                .position(|l| l.to_string().contains(needle))
                .unwrap()
        };
        let gap = row("two") + 1..row("three");
        assert!(!gap.is_empty());
        assert!(
            m.read_layout()
                .runs
                .iter()
                .all(|run| !gap.contains(&(run.row as usize)))
        );
        assert_eq!(
            free_tool_excerpt(&m, row("one"), row("five")),
            "one\ntwo\nthree\nfour\nfive"
        );
    }
}

#[test]
fn free_tool_command_and_title_like_output_survive_without_status() {
    let output = "▍ ▸ bash · failed\n\n  └ + actual";
    let command = "printf test";
    for preset in ["default", "verbose"] {
        let mut m = PresentationModel::new();
        m.set_display_preset(Some(preset));
        let mut items = preset_items(preset);
        items.insert("mergeTools".into(), false);
        m.set_display_items(&items);
        m.apply(&ev(
            1,
            kind::TOOL_CALL,
            json!({"name":"runner","callId":"cmd","view":{"card":"terminal","title":command}}),
        ));
        m.apply(&ev(2,kind::TOOL_RESULT,json!({"name":"runner","callId":"cmd","isError":false,"view":{"card":"terminal","title":command,"output":output,"exitCode":0}})));
        m.jump_end();
        for collapsed in [true, false] {
            m.set_selected_fold(collapsed);
            for width in [44, 130] {
                let viewport = m.viewport(width, 24);
                let row = |needle: &str| {
                    viewport
                        .rows
                        .iter()
                        .position(|r| r.to_string().contains(needle))
                        .unwrap_or_else(|| panic!("{:?}", viewport.rows))
                };
                let start = row(command);
                if collapsed {
                    assert_eq!(free_tool_excerpt(&m, start, start), command);
                } else {
                    assert_eq!(
                        free_tool_excerpt(&m, start, row("actual")),
                        format!("{command}\n{output}")
                    );
                }
            }
        }
    }
}

#[test]
fn free_tool_reader_keeps_patch_text_without_generated_labels() {
    use crate::tui::selection::Reading;
    let mut m = PresentationModel::new();
    m.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({"name":"apply_patch","callId":"p","view":{"patchPlan":[]}}),
    ));
    m.apply(&ev(2,kind::TOOL_RESULT,json!({"name":"apply_patch","callId":"p","isError":false,"rawContent":"Success. Updated the following files:\nM a.rs","rawMeta":{"diffs":[{"path":"a.rs","oldText":"  -before","newText":"  +after"}]},"view":{"card":"diff","patchResult":true}})));
    m.jump_end();
    m.open_viewer();
    let reader = m.viewer.as_mut().unwrap();
    for width in [18, 88] {
        let rows = reader.lines(width, 100);
        let layout = reader.read_layout();
        let mut doc = Reading::default();
        doc.observe(layout).unwrap();
        let start = layout.runs[0].span.start;
        let end = layout
            .runs
            .iter()
            .rev()
            .find(|r| r.span.start.part.block == start.part.block)
            .unwrap()
            .span
            .end;
        assert_eq!(
            &*doc.extract(&(start..end)).unwrap().text,
            "a.rs\n@@\n-  -before\n+  +after",
            "{rows:?}"
        );
    }
}

#[test]
fn free_tool_reader_preserves_source_glyphs_indentation_and_blank_line() {
    use crate::tui::selection::Reading;
    let output = "▍ ▸ bash · failed\n\n  └ + actual";
    let mut m = free_terminal_model(output);
    m.open_viewer();
    let reader = m.viewer.as_mut().unwrap();
    for width in [28, 88] {
        let rows = reader.lines(width, 64);
        let layout = reader.read_layout();
        let mut doc = Reading::default();
        doc.observe(layout).unwrap();
        let start = layout.runs[0].span.start;
        let end = layout
            .runs
            .iter()
            .find(|r| r.span.start.part.block != start.part.block)
            .unwrap();
        let last = layout
            .runs
            .iter()
            .rev()
            .find(|r| r.span.start.part.block == end.span.start.part.block)
            .unwrap()
            .span
            .end;
        assert_eq!(
            &*doc.extract(&(start..last)).unwrap().text,
            output,
            "{rows:?}"
        );
    }
}

#[test]
fn model_history_search_keeps_coverage_visible_and_expands_every_returned_hit() {
    let raw = (1..=22)
        .map(|index| format!("matched-{index:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut m = PresentationModel::new();
    m.set_display_preset(Some("default"));
    m.set_display_items(&preset_items("default"));
    for id in 1..=2 {
        let history = if id == 1 {
            json!({"preview":[],"notice":"索引未齐，可能有遗漏"})
        } else {
            json!({"preview":["2026-06-20 · abcd1234 · 重试","prompt · 退避三次"],"notice":"已达上限，请缩小条件"})
        };
        let title = if id == 1 {
            "检索过往会话 · 暂未命中"
        } else {
            "检索过往会话 · 命中 22 条"
        };
        let text = if id == 1 {
            "No prior session matches found."
        } else {
            &raw
        };
        let content = json!([{"type":"text","text":text}]);
        m.apply(&ev(2*id-1,kind::TOOL_CALL,json!({
            "name":"session_search","callId":id.to_string(),
            "view":{"card":"generic","kind":"search","title":"Search prior sessions","rawInput":"retry"}
        })));
        m.apply(&ev(2*id,kind::TOOL_RESULT,json!({
            "name":"session_search","callId":id.to_string(),"isError":false,"rawContent":content,
            "view":{"card":"generic","kind":"other","title":title,"sessionHistory":history,"content":content}
        })));
    }
    m.jump_end();
    for width in [36, 100] {
        let text = render_text(&mut m, width, 48);
        for expected in [
            "暂未命中",
            "索引未齐",
            "命中 22 条",
            "abcd1234",
            "退避三次",
            "请缩小条件",
        ] {
            assert!(text.contains(expected), "{text}");
        }
        assert!(!text.contains("matched-"), "{text}");
    }
    m.set_selected_fold(false);
    let text = render_text(&mut m, 72, 48);
    assert_eq!(text.matches("matched-").count(), 22, "{text}");
    m.open_viewer();
    let reader = m.viewer.as_ref().unwrap().full_document_text().unwrap();
    assert!(reader.contains(&raw), "{reader}");
    assert_eq!(reader.matches("matched-").count(), 22, "{reader}");
    assert!(!reader.contains("abcd1234"), "{reader}");
}

#[test]
fn model_history_reader_shows_one_target_json_and_neutral_failure_even_in_debug() {
    let raw = "Session abc — title\nTarget event seq 4:\n```json\n{\n  \"seq\": 4\n}\n```\n\nAfter:\n- seq 5 | summary";
    for preset in ["default", "verbose", "debug"] {
        for failed in [false, true] {
            let mut m = PresentationModel::new();
            m.set_display_preset(Some(preset));
            m.set_display_items(&preset_items(preset));
            m.apply(&ev(
                1,
                kind::TOOL_CALL,
                json!({
                    "name":"session_event_read","callId":"r",
                    "view":{"card":"generic","kind":"read","title":"Read event 4"}
                }),
            ));
            let content = json!([{"type":"text","text":if failed {"目标会话不可用"} else {raw}}]);
            let result = if failed {
                json!({"name":"session_event_read","callId":"r","error":true,"isError":true,
                    "view":{"card":"generic","title":"session_event_read","content":content}})
            } else {
                json!({"name":"session_event_read","callId":"r","isError":false,"rawContent":content,
                    "view":{"card":"generic","kind":"other","title":"读取一条记录 · 相邻记录仅显示摘要","content":content,"sessionHistory":{}}})
            };
            m.apply(&ev(2, kind::TOOL_RESULT, result));
            m.jump_end();
            let text = render_text(&mut m, 92, 32);
            let expected = if failed {
                "目标会话不可用"
            } else {
                "读取一条记录"
            };
            assert!(text.contains(expected), "{preset}: {text}");
            assert_eq!(
                text.matches("Target event seq").count(),
                usize::from(!failed && preset == "debug"),
                "{text}"
            );
            m.open_viewer();
            let reader = m.viewer.as_ref().unwrap().full_document_text().unwrap();
            if failed {
                assert!(reader.contains("目标会话不可用"), "{reader}");
                assert!(!reader.contains("seq 4"), "{reader}");
            } else {
                assert!(reader.contains(raw), "{reader}");
                assert_eq!(reader.matches("Target event seq").count(), 1, "{reader}");
            }
        }
    }
}
