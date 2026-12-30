//! Phase 2 acceptance: logical history, lazy viewport cache,
//! stable anchor/follow, tool grouping, fold and screen-mode switching.

#[path = "support/reading.rs"]
mod reading;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
use dsh_build_tui::dto::{DisplayHint, PresentationEvent};
use dsh_build_tui::fullscreen::{
    FullscreenFocus, FullscreenNodeKind, FullscreenViewport, ScreenMode,
};
use dsh_build_tui::theme::palette;
use dsh_build_tui::tui::TimelineModel;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use reading::Gesture;
use serde_json::json;
use unicode_width::UnicodeWidthStr;

fn ev(seq: u32, kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn control(kind: &str, payload: serde_json::Value) -> PresentationEvent {
    ev(u32::MAX, kind, payload).with_control(true)
}

/// Exact rendered row count of a single assistant node holding `body` at the
/// given terminal width (the cache neighbourhood converges, so the scrollbar
/// total is the node's precise rendered height, title row included).
fn exact_height(body: &str, width: u16) -> usize {
    let mut probe = TimelineModel::new();
    probe.apply(&ev(1, "assistant_message", json!({ "content": body })));
    probe.fullscreen_mut().viewport(width, 4).scrollbar.total
}

/// A wide Markdown table with long, unbreakable cells. It keeps a deep narrow
/// viewport for anchor/resize coverage while exercising width-constrained cell
/// wrapping at adjacent 44–46 column budgets.
fn long_cell_table() -> String {
    let mut body = String::from("| # | text |\n|---|------|\n");
    for i in 0..45 {
        body.push_str(&format!("| {i} | {} |\n", "b".repeat(150)));
    }
    body
}

#[test]
fn fullscreen_is_default_and_control_switch_is_current_model_only() {
    let mut model = TimelineModel::new();
    assert_eq!(model.screen_mode(), ScreenMode::Fullscreen);
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    assert_eq!(model.screen_mode(), ScreenMode::Minimal);
    model.apply(&control("screen_mode", json!({ "mode": "invalid" })));
    assert_eq!(
        model.screen_mode(),
        ScreenMode::Minimal,
        "bad control is ignored"
    );
    model.apply(&control("screen_mode", json!({ "mode": "fullscreen" })));
    assert_eq!(model.screen_mode(), ScreenMode::Fullscreen);
}

#[test]
fn complete_history_is_retained_but_only_viewport_neighbourhood_materializes() {
    let mut model = TimelineModel::new();
    let long_body = "正文".repeat(1024);
    for turn in 0..400u32 {
        model.apply(&ev(
            turn * 2 + 1,
            "user_message",
            json!({ "content": format!("问题 {turn}：这是一些中文宽字符") }),
        ));
        model.apply(&ev(
            turn * 2 + 2,
            "assistant_message",
            json!({ "content": format!("回答 {turn}\n{long_body}") }),
        ));
    }
    assert_eq!(
        model.fullscreen().nodes().len(),
        800,
        "no load-older pagination or history loss"
    );
    let viewport = model.fullscreen_mut().viewport(60, 18);
    assert_eq!(viewport.rows.len(), 18);
    assert!(
        viewport.materialized_nodes < 160,
        "viewport cache must stay local: {}",
        viewport.materialized_nodes
    );
    assert!(
        viewport.materialized_body_bytes < long_body.len() * 20,
        "one frame may clone viewport-neighbour bodies, not all 400 bodies: {} bytes",
        viewport.materialized_body_bytes
    );
    assert!(viewport.scrollbar.total > viewport.scrollbar.viewport);
    assert_eq!(
        viewport.scrollbar.top + viewport.scrollbar.viewport,
        viewport.scrollbar.total,
        "resume follows bottom"
    );
}

#[test]
fn entering_minimal_replays_settled_history_once() {
    // （supersede）：切入 Minimal 时，切换点
    // 之前的 settled 历史以 commit-pass 方式 print-once 回放进原生
    // scrollback（Grok「scrollback 即历史」不变式，锚点 grok commit.rs
    // `commit_leading_run`/`insert_committed`）；流中 live 内容仍走 live
    // tail，不重放不 purge。旧断言「不 dump 100 turns」随
    let mut model = TimelineModel::new();
    for turn in 0..100u32 {
        model.apply(&ev(
            turn * 3 + 1,
            "user_message",
            json!({ "content": format!("question {turn}") }),
        ));
        model.apply(&ev(
            turn * 3 + 2,
            "assistant_chunk",
            json!({ "text": format!("partial {turn}"), "thinking": format!("reason {turn}") }),
        ));
        model.apply(&ev(
            turn * 3 + 3,
            "assistant_message",
            json!({ "content": format!("answer {turn}"), "thinking": format!("reason {turn}") }),
        ));
    }
    assert_eq!(model.fullscreen().nodes().len(), 300);
    assert!(
        !model.has_pending_commits(),
        "Fullscreen must not retain an unacked Minimal history queue"
    );
    assert!(
        !model.live_active(),
        "Fullscreen must not build live Markdown twice"
    );
    assert!(
        model.live_tail().is_empty(),
        "no inactive Minimal rich tail"
    );

    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    // 切入回放：settled 历史整段进 pending（commit pass 一次 print-once）。
    assert!(
        model.has_pending_commits(),
        "entering Minimal replays the settled history before the switch point"
    );
    let replay = model
        .peek_commits(80)
        .into_iter()
        .flat_map(|block| block.lines.into_iter().map(|line| line.to_string()))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        replay.contains("question 0"),
        "first turn replays: {replay}"
    );
    assert!(replay.contains("answer 99"), "last settled turn replays");
    // 流中内容不重放：本会话所有节点都已 settle（chunk 后总有 message），
    // 回放里不出现 chunk 期的 partial 文本。
    assert!(
        !replay.contains("partial"),
        "streaming-era chunk text never replays as settled history"
    );
    // 重复切换不重复打印：退出推进水位线，再切入不新增 pending。
    model.ack_commits();
    model.apply(&control("screen_mode", json!({ "mode": "fullscreen" })));
    assert!(!model.has_pending_commits(), "exit drops nothing new");
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    assert!(
        !model.has_pending_commits(),
        "re-entering Minimal after a full stint replays nothing (watermark idempotent)"
    );
    assert!(
        model.live_tail().is_empty(),
        "fully settled history keeps no live tail"
    );
}

#[test]
fn switching_to_minimal_mid_turn_hands_off_only_the_bounded_live_tail() {
    let mut model = TimelineModel::new();
    model.apply(&ev(
        1,
        "assistant_chunk",
        json!({ "text": "partial answer", "thinking": "current reasoning" }),
    ));
    model.apply(&ev(
        2,
        "tool_call",
        json!({ "name": "read", "callId": "live-read", "view": { "card": "read", "title": "read src/lib.rs" } }),
    ));
    assert!(!model.live_active(), "inactive Minimal renderer stays cold");

    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    let text = model
        .live_tail()
        .into_iter()
        .flat_map(|(_, lines)| lines.into_iter().map(|line| line.to_string()))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("partial answer"), "assistant handoff: {text}");
    assert!(
        text.contains("current reasoning"),
        "thinking handoff: {text}"
    );
    assert!(text.contains("read src/lib.rs"), "tool handoff: {text}");
    assert!(!model.has_pending_commits(), "handoff is live-only");
}

#[test]
fn first_viewport_uses_exact_cached_heights_without_a_second_frame_jump() {
    let mut model = TimelineModel::new();
    for seq in 1..=8 {
        model.apply(&ev(
            seq * 2 - 1,
            "user_message",
            json!({ "content": format!("prompt {seq}") }),
        ));
        model.apply(&ev(
            seq * 2,
            "assistant_message",
            json!({
                "content": format!(
                    "## Section {seq}\n\n- first item with **bold text**\n- second item\n\n| A | B |\n|---|---|\n| {seq} | value |"
                )
            }),
        ));
    }
    let first = model.fullscreen_mut().viewport(32, 12);
    let second = model.fullscreen_mut().viewport(32, 12);
    assert_eq!(first.scrollbar, second.scrollbar);
    assert_eq!(first.row_node_ids, second.row_node_ids);
    assert_eq!(
        first.rows, second.rows,
        "an idle second frame must not reflow"
    );
}

#[test]
fn stable_selection_anchor_survives_live_growth_resize_and_fold() {
    let mut model = TimelineModel::new();
    for turn in 0..30u32 {
        model.apply(&ev(
            turn * 2 + 1,
            "user_message",
            json!({ "content": format!("u{turn}") }),
        ));
        model.apply(&ev(
            turn * 2 + 2,
            "assistant_message",
            json!({ "content": format!("a{turn}\nmore") }),
        ));
    }
    // Keep the selection inside the window, below the sticky prompt.
    model.fullscreen_mut().viewport(50, 16);
    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().move_selection(-3);
    let selected = model.fullscreen().selected_id().expect("selection");
    let first_view = model.fullscreen_mut().viewport(50, 16);
    assert!(first_view.rows[0].to_string().contains("u27"));
    let (anchor_row, top_anchor) = first_view
        .row_node_ids
        .iter()
        .enumerate()
        .skip(1)
        .find_map(|(row, id)| id.map(|id| (row, id)))
        .expect("first history row below the sticky prompt");
    assert!(!model.fullscreen().follow());
    assert_eq!(
        model.fullscreen().anchor().map(|a| a.node_id),
        Some(top_anchor),
        "stable anchor is the visible top, not the newly selected row"
    );
    assert_ne!(
        top_anchor, selected,
        "selection may move without jumping to top"
    );

    model.apply(&ev(
        1000,
        "assistant_chunk",
        json!({ "text": "live growth" }),
    ));
    let before_resize = model.fullscreen().selected_id();
    let resized = model.fullscreen_mut().viewport(31, 7);
    assert_eq!(
        model.fullscreen().selected_id(),
        before_resize,
        "live growth/resize keeps identity anchor"
    );
    assert!(
        !model.fullscreen().follow(),
        "reading position does not snap to bottom"
    );
    assert_eq!(
        resized.row_node_ids[anchor_row],
        Some(top_anchor),
        "live growth and resize preserve the visible top identity"
    );

    model.fullscreen_mut().jump_end();
    assert!(model.fullscreen().follow());
    model.apply(&ev(
        1001,
        "assistant_chunk",
        json!({ "text": "live growth again" }),
    ));
    let view = model.fullscreen_mut().viewport(31, 7);
    assert_eq!(
        view.scrollbar.top + view.scrollbar.viewport,
        view.scrollbar.total,
        "follow sticks to latest"
    );
}

#[test]
fn wheel_anchor_preserves_the_row_inside_one_long_node_across_idle_frames() {
    let mut model = TimelineModel::new();
    let body = (0..80)
        .map(|line| format!("assistant line {line:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    model.apply(&ev(1, "assistant_message", json!({ "content": body })));
    let initial = model.fullscreen_mut().viewport(40, 8);
    assert!(
        initial.scrollbar.top > 3,
        "fixture must exceed one viewport"
    );
    model
        .fullscreen_mut()
        .set_timeline_rect(Some(Rect::new(0, 0, 40, 8)));
    assert!(model.fullscreen_mut().handle_mouse(MouseEvent {
        kind: MouseEventKind::ScrollUp,
        column: 1,
        row: 1,
        modifiers: KeyModifiers::empty(),
    }));
    let after_wheel = model.fullscreen_mut().viewport(40, 8);
    let idle_next = model.fullscreen_mut().viewport(40, 8);
    assert!(after_wheel.scrollbar.top < initial.scrollbar.top);
    assert_eq!(
        idle_next.scrollbar.top, after_wheel.scrollbar.top,
        "node-local anchor cannot snap back to the node title"
    );
    assert_eq!(
        idle_next.rows, after_wheel.rows,
        "idle frame jumped within node"
    );
}

#[test]
fn resize_clamps_a_node_local_anchor_to_the_shorter_layout() {
    let body = "wrapped anchor text ".repeat(80);
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "assistant_message", json!({ "content": body })));
    let anchor_id = model.fullscreen().nodes()[0].id;
    for seq in 2..=14 {
        model.apply(&ev(
            seq,
            "user_message",
            json!({ "content": format!("later node {seq}") }),
        ));
    }

    model.fullscreen_mut().viewport(18, 6);
    for _ in 0..40 {
        model.fullscreen_mut().page(-1);
        model.fullscreen_mut().viewport(18, 6);
        if model
            .fullscreen()
            .anchor()
            .is_some_and(|anchor| anchor.node_id == anchor_id && anchor.row_offset > 40)
        {
            break;
        }
    }
    let before = model
        .fullscreen()
        .anchor()
        .expect("anchor inside long node");
    assert_eq!(before.node_id, anchor_id);
    assert!(before.row_offset > 40, "fixture needs a deep narrow offset");

    // The node must genuinely shrink when widened, and the clamp must land on
    // the exact new last row (not merely "less than before").
    let narrow_height = exact_height(&body, 18);
    let wide_height = exact_height(&body, 120);
    assert!(
        wide_height < narrow_height,
        "fixture must actually shorten when widened: {narrow_height} -> {wide_height}"
    );

    let wide = model.fullscreen_mut().viewport(120, 6);
    assert_eq!(
        wide.row_node_ids.iter().flatten().next().copied(),
        Some(anchor_id),
        "a stale wrapped-row offset must not spill into later nodes"
    );
    let after = model.fullscreen().anchor().expect("anchor persisted");
    assert_eq!(after.node_id, anchor_id);
    assert_eq!(
        after.row_offset,
        wide_height - 1,
        "clamped offset must equal the node's exact new last row"
    );
}

#[test]
fn resize_that_does_not_shorten_a_node_keeps_anchor_and_scroll_exactly() {
    let body = long_cell_table();
    assert_eq!(
        exact_height(&body, 44),
        exact_height(&body, 45),
        "fixture height must be stable across a +1 column change"
    );
    assert_eq!(exact_height(&body, 44), exact_height(&body, 46));

    let mut model = TimelineModel::new();
    for seq in 1..=13 {
        model.apply(&ev(
            seq,
            "user_message",
            json!({ "content": format!("earlier {seq}") }),
        ));
    }
    model.apply(&ev(14, "assistant_message", json!({ "content": body })));
    let anchor_id = model.fullscreen().nodes().last().unwrap().id;

    // Follow the bottom: the table is the last node, so it is materialized to
    // its exact height and the viewport sits deep inside it.
    model.fullscreen_mut().jump_end();
    let at_bottom = model.fullscreen_mut().viewport(44, 6);
    assert!(
        at_bottom.scrollbar.top > 300,
        "fixture must sit deep inside the table: {}",
        at_bottom.scrollbar.top
    );

    // Exit follow with a single wheel-up so the next frame records a stable
    // node-local anchor inside the table, below the ~209-row O(1) estimate.
    model
        .fullscreen_mut()
        .set_timeline_rect(Some(Rect::new(0, 0, 44, 6)));
    assert!(model.fullscreen_mut().handle_mouse(MouseEvent {
        kind: MouseEventKind::ScrollUp,
        column: 1,
        row: 1,
        modifiers: KeyModifiers::empty(),
    }));
    let v44 = model.fullscreen_mut().viewport(44, 6);
    let before = model.fullscreen().anchor().expect("anchor inside table");
    assert_eq!(before.node_id, anchor_id);
    assert!(
        before.row_offset > 250,
        "anchor must sit below the O(1) estimate: {}",
        before.row_offset
    );
    let top44 = v44.scrollbar.top;

    let v45 = model.fullscreen_mut().viewport(45, 6);
    let anchor45 = model.fullscreen().anchor().expect("anchor survives resize");
    assert_eq!(anchor45.node_id, anchor_id);
    assert_eq!(
        anchor45.row_offset, before.row_offset,
        "a +1 column resize that does not shorten the node must not move the anchor"
    );
    assert_eq!(
        v45.scrollbar.top, top44,
        "a +1 column resize that does not shorten the node must not move scroll_top"
    );

    let v44b = model.fullscreen_mut().viewport(44, 6);
    let anchor44b = model
        .fullscreen()
        .anchor()
        .expect("anchor survives resize back");
    assert_eq!(anchor44b.row_offset, before.row_offset);
    assert_eq!(
        v44b.scrollbar.top, top44,
        "resizing back to the original width must reproduce the original position"
    );
}

#[test]
fn folding_clamps_an_anchor_captured_inside_the_expanded_body() {
    let mut model = TimelineModel::new();
    let thinking = (0..40)
        .map(|line| format!("reasoning row {line}"))
        .collect::<Vec<_>>()
        .join("\n");
    model.apply(&ev(1, "assistant_chunk", json!({ "thinking": thinking })));
    let thinking_id = model.fullscreen().nodes()[0].id;
    for seq in 2..=14 {
        model.apply(&ev(
            seq,
            "user_message",
            json!({ "content": format!("later node {seq}") }),
        ));
    }

    model.fullscreen_mut().viewport(24, 6);
    let mut visible = None;
    for _ in 0..20 {
        model.fullscreen_mut().page(-1);
        let view = model.fullscreen_mut().viewport(24, 6);
        if model
            .fullscreen()
            .anchor()
            .is_some_and(|anchor| anchor.node_id == thinking_id && anchor.row_offset > 4)
        {
            visible = Some(view);
            break;
        }
    }
    let view = visible.expect("viewport anchored inside Thinking");
    assert_eq!(
        view.row_node_ids.iter().flatten().next().copied(),
        Some(thinking_id)
    );
    model
        .fullscreen_mut()
        .set_timeline_rect(Some(Rect::new(0, 0, 24, 6)));
    assert!(Gesture::default().click(
        model.fullscreen_mut(),
        MouseEvent {
            kind: MouseEventKind::Down(crossterm::event::MouseButton::Left),
            column: 8,
            row: 0,
            modifiers: KeyModifiers::empty(),
        }
    ));
    model.fullscreen_mut().toggle_selected_fold();
    let folded = model.fullscreen_mut().viewport(24, 6);
    assert_eq!(
        folded.row_node_ids.iter().flatten().next().copied(),
        Some(thinking_id),
        "folding must keep the anchor on the folded node title"
    );
}

#[test]
fn page_keys_move_by_visible_rows_even_when_one_node_spans_many_pages() {
    let mut model = TimelineModel::new();
    let body = (0..60)
        .map(|line| format!("page line {line:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    model.apply(&ev(1, "assistant_message", json!({ "content": body })));
    let initial = model.fullscreen_mut().viewport(36, 8);
    model.fullscreen_mut().page(-1);
    let page_up = model.fullscreen_mut().viewport(36, 8);
    let idle = model.fullscreen_mut().viewport(36, 8);
    assert!(
        page_up.scrollbar.top < initial.scrollbar.top,
        "PageUp was inert"
    );
    assert_eq!(idle.scrollbar.top, page_up.scrollbar.top);
    model.fullscreen_mut().page(1);
    let page_down = model.fullscreen_mut().viewport(36, 8);
    assert!(
        page_down.scrollbar.top > page_up.scrollbar.top,
        "PageDown was inert"
    );
}

#[test]
fn arriving_at_bottom_requires_one_more_down_action_to_resume_follow() {
    let mut model = TimelineModel::new();
    for seq in 1..=6 {
        model.apply(&ev(
            seq,
            "user_message",
            json!({ "content": format!("row {seq}") }),
        ));
    }
    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().move_selection(-2);
    assert!(!model.fullscreen().follow());
    model.fullscreen_mut().move_selection(1);
    assert!(!model.fullscreen().follow());
    model.fullscreen_mut().move_selection(1);
    assert!(
        !model.fullscreen().follow(),
        "arriving at the final node is still manual"
    );
    model.fullscreen_mut().move_selection(1);
    assert!(
        model.fullscreen().follow(),
        "the extra downward action resumes follow"
    );
}

#[test]
fn a_new_user_message_resumes_follow_from_manual_history_reading() {
    let mut model = TimelineModel::new();
    for seq in 1..=6 {
        model.apply(&ev(
            seq,
            "user_message",
            json!({ "content": format!("row {seq}") }),
        ));
    }
    model.fullscreen_mut().move_selection(-3);
    assert!(!model.fullscreen().follow());
    model.apply(&ev(7, "user_message", json!({ "content": "new prompt" })));
    assert!(model.fullscreen().follow());
    assert_eq!(
        model.fullscreen().selected_id(),
        model.fullscreen().nodes().last().map(|node| node.id)
    );
}

#[test]
fn same_turn_multiple_steps_keep_distinct_assistant_and_thinking_nodes() {
    let mut model = TimelineModel::new();
    model.apply(&ev(
        1,
        "step",
        json!({ "turn": 1, "step": 1, "boundary": "start" }),
    ));
    model.apply(&ev(
        2,
        "assistant_message",
        json!({ "content": "first answer", "thinking": "first thought" }),
    ));
    model.apply(&ev(
        3,
        "step",
        json!({ "turn": 1, "step": 1, "boundary": "end" }),
    ));
    model.apply(&ev(
        4,
        "step",
        json!({ "turn": 1, "step": 2, "boundary": "start" }),
    ));
    model.apply(&ev(
        5,
        "assistant_message",
        json!({ "content": "second answer", "thinking": "second thought" }),
    ));

    let assistants = model
        .fullscreen()
        .nodes()
        .iter()
        .filter(|node| node.kind == FullscreenNodeKind::Assistant)
        .collect::<Vec<_>>();
    let thinking = model
        .fullscreen()
        .nodes()
        .iter()
        .filter(|node| node.kind == FullscreenNodeKind::Thinking)
        .collect::<Vec<_>>();
    assert_eq!(assistants.len(), 2);
    assert_eq!(thinking.len(), 2);
    assert_eq!(assistants[0].body, "first answer");
    assert_eq!(assistants[1].body, "second answer");
}

#[test]
fn whitespace_only_assistant_text_keeps_no_placeholder_row() {
    // a tool-only step still emits an `assistant/message` whose only text
    // block is a newline. The defensive empty-body glyph must not become a
    // bare `◆` timeline row; the step's usage stays in the turn aggregate.
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "user_message", json!({ "content": "run the tool" })));
    model.apply(&ev(2, "turn", json!({ "turn": 1 })));
    model.apply(&ev(
        3,
        "assistant_message",
        json!({
            "content": "\n",
            "usage": { "inputTokens": 10, "outputTokens": 2 },
        }),
    ));
    model.apply(&ev(
        4,
        "tool_call",
        json!({ "name": "bash", "callId": "call-1", "arguments": "{}" }),
    ));
    model.apply(&ev(
        5,
        "tool_result",
        json!({ "name": "bash", "callId": "call-1", "content": "ok" }),
    ));
    model.apply(&ev(
        6,
        "turn",
        json!({
            "turn": 1,
            "reason": { "kind": "completed" },
            "turnUsage": { "uncachedInputTokens": 10, "outputTokens": 2, "totalTokens": 12 },
        }),
    ));

    assert!(
        model
            .fullscreen()
            .nodes()
            .iter()
            .all(|node| node.kind != FullscreenNodeKind::Assistant),
        "whitespace-only assistant text must not create a timeline node"
    );
    let marker = model
        .fullscreen()
        .nodes()
        .iter()
        .find(|node| node.kind == FullscreenNodeKind::TurnComplete)
        .expect("completed turn marker");
    assert!(
        marker.turn_usage.as_ref().is_some_and(|usage| {
            usage.uncached_input_tokens == 10
                && usage.output_tokens == 2
                && usage.total_tokens == 12
        }),
        "the official turn aggregate is attached: {:?}",
        marker.turn_usage
    );
    let viewport = model.fullscreen_mut().viewport(80, 20);
    let text = viewport
        .rows
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !text.lines().any(|line| line.trim() == "◆"),
        "no bare placeholder row: {text}"
    );
    assert!(
        text.contains("bash"),
        "the real tool execution stays: {text}"
    );
}

#[test]
fn whitespace_only_thinking_keeps_no_placeholder_row_but_keeps_the_answer() {
    // reasoning models can emit `thinking: " "` on an otherwise real
    // answer. That is not a visible reasoning block and must not create a
    // Thinking node (whose empty body renders a placeholder row); the answer
    // and the turn usage aggregation stay intact.
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "user_message", json!({ "content": "explain" })));
    model.apply(&ev(2, "turn", json!({ "turn": 1 })));
    model.apply(&ev(
        3,
        "assistant_message",
        json!({
            "content": "real answer",
            "thinking": " \n\t ",
            "usage": { "inputTokens": 10, "outputTokens": 2 },
        }),
    ));
    model.apply(&ev(
        4,
        "turn",
        json!({
            "turn": 1,
            "reason": { "kind": "completed" },
            "turnUsage": { "uncachedInputTokens": 10, "outputTokens": 2, "totalTokens": 12 },
        }),
    ));

    let nodes = model.fullscreen().nodes();
    assert!(
        nodes
            .iter()
            .all(|node| node.kind != FullscreenNodeKind::Thinking),
        "whitespace-only thinking must not create a Thinking node"
    );
    let assistants = nodes
        .iter()
        .filter(|node| node.kind == FullscreenNodeKind::Assistant)
        .collect::<Vec<_>>();
    assert_eq!(assistants.len(), 1, "the real answer stays");
    assert_eq!(assistants[0].body, "real answer");
    let marker = nodes
        .iter()
        .find(|node| node.kind == FullscreenNodeKind::TurnComplete)
        .expect("completed turn marker");
    assert!(
        marker.turn_usage.as_ref().is_some_and(|usage| {
            usage.uncached_input_tokens == 10
                && usage.output_tokens == 2
                && usage.total_tokens == 12
        }),
        "the official turn aggregate is attached: {:?}",
        marker.turn_usage
    );
    let viewport = model.fullscreen_mut().viewport(80, 20);
    let text = viewport
        .rows
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !text.lines().any(|line| line.trim() == "◆"),
        "no bare placeholder row: {text}"
    );
}

#[test]
fn blank_assistant_text_keeps_real_thinking_exactly() {
    // (Fullscreen side): a blank text block is not a reply, but the real
    // reasoning in the same message is content and must keep its exact bytes.
    let thinking = "\n  first thought  \nsecond line\n";
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(&ev(
        2,
        "assistant_chunk",
        json!({ "text": "\n", "thinking": "\n  first thought" }),
    ));
    model.apply(&ev(
        3,
        "assistant_message",
        json!({
            "content": "\n\n",
            "thinking": thinking,
            "usage": { "inputTokens": 5, "outputTokens": 1 },
        }),
    ));
    model.apply(&ev(
        4,
        "turn",
        json!({
            "turn": 1,
            "reason": { "kind": "completed" },
            "turnUsage": { "uncachedInputTokens": 5, "outputTokens": 1, "totalTokens": 6 },
        }),
    ));

    let nodes = model.fullscreen().nodes();
    assert!(
        nodes
            .iter()
            .all(|node| node.kind != FullscreenNodeKind::Assistant),
        "blank assistant text must not create an Assistant node"
    );
    let thinkings = nodes
        .iter()
        .filter(|node| node.kind == FullscreenNodeKind::Thinking)
        .collect::<Vec<_>>();
    assert_eq!(thinkings.len(), 1, "the real thinking stays");
    assert_eq!(
        thinkings[0].body, thinking,
        "real thinking keeps its exact bytes"
    );
    assert!(thinkings[0].settled, "the settled message settles thinking");
    let marker = nodes
        .iter()
        .find(|node| node.kind == FullscreenNodeKind::TurnComplete)
        .expect("completed turn marker");
    assert!(
        marker
            .turn_usage
            .as_ref()
            .is_some_and(|usage| { usage.uncached_input_tokens == 5 && usage.output_tokens == 1 }),
        "the turn's official aggregate is still attached: {:?}",
        marker.turn_usage
    );
    // Settled Thinking auto-collapses; expand it to prove the body rendered.
    model.fullscreen_mut().toggle_all_thinking();
    let viewport = model.fullscreen_mut().viewport(80, 20);
    let text = viewport
        .rows
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        text.contains("first thought"),
        "the captured viewport shows the reasoning: {text}"
    );
    assert!(
        !text.lines().any(|line| line.trim() == "◆"),
        "no bare placeholder row: {text}"
    );
}

#[test]
fn aborted_turn_keeps_turn_usage_in_existing_error_detail() {
    // blank assistant/thinking steps do not get their
    // own node, so the turn aggregate moves to the existing interrupt Error
    // block detail (Enter/Viewer). No new default row, no per-step detail; the
    // Session Log still owns the raw events.
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(&ev(
        2,
        "assistant_message",
        json!({ "content": "\n", "usage": { "inputTokens": 10, "outputTokens": 2 } }),
    ));
    model.apply(&ev(
        3,
        "assistant_message",
        json!({ "content": "\n\n\n", "usage": { "inputTokens": 5, "outputTokens": 1 } }),
    ));
    model.apply(&ev(
        4,
        "turn",
        json!({
            "turn": 1,
            "reason": { "kind": "aborted", "reason": "user" },
            "turnUsage": { "uncachedInputTokens": 15, "outputTokens": 3, "totalTokens": 18 },
        }),
    ));

    let nodes = model.fullscreen().nodes();
    assert!(
        nodes
            .iter()
            .all(|node| node.kind != FullscreenNodeKind::Assistant),
        "blank-only steps create no Assistant node"
    );
    let error = nodes
        .iter()
        .find(|node| node.kind == FullscreenNodeKind::Error)
        .expect("the existing aborted-turn error block");
    // Stage 4 the specific state is the row title; the body is only the
    // detail. The visible card still says the same thing.
    let visible = format!("{} {}", error.title, error.body);
    assert!(visible.contains("已取消"), "turn state: {visible}");
    let meta = error.usage_meta.as_deref().expect("turn usage summary");
    assert!(
        meta.contains("↑ 15") && meta.contains("↓ 3"),
        "both blank steps aggregate once into the turn summary: {meta}"
    );

    // Default（`turnUsage` off）：既有 Error 提示不变，历史不新增用量行。
    let visible = model
        .fullscreen_mut()
        .viewport(80, 20)
        .rows
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(visible.contains("已取消"), "{visible}");
    assert!(
        !visible.contains('↑') && !visible.contains('↓'),
        "no usage row by default: {visible}"
    );

    // 既有详情入口（Error 行 Enter → Viewer）仍可读到回合汇总。
    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().open_viewer();
    let viewer = model
        .fullscreen_mut()
        .viewer_lines(80, 40)
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(viewer.contains("已取消"), "{viewer}");
    assert!(
        viewer.contains("↑ 15") && viewer.contains("↓ 3"),
        "the Viewer shows the turn usage summary: {viewer}"
    );
}

#[test]
fn error_turn_without_usage_shows_no_summary_placeholder() {
    // usage 缺失时隐藏；error 与 interrupted 两种非完成回合都保留各自既有
    // 状态文案（只补回合汇总，不改状态语义）。
    for (reason, expected) in [
        (
            json!({ "kind": "error", "error": { "message": "boom" } }),
            "模型错误",
        ),
        (json!({ "kind": "interrupted" }), "已中断"),
    ] {
        let mut model = TimelineModel::new();
        model.apply(&ev(1, "turn", json!({ "turn": 1 })));
        model.apply(&ev(2, "assistant_message", json!({ "content": "\n" })));
        model.apply(&ev(3, "turn", json!({ "turn": 1, "reason": reason })));

        let nodes = model.fullscreen().nodes();
        let error = nodes
            .iter()
            .find(|node| node.kind == FullscreenNodeKind::Error)
            .expect("non-completed turn error block");
        let visible = format!("{} {}", error.title, error.body);
        assert!(visible.contains(expected), "state text: {visible}");
        assert!(
            error.usage_meta.is_none(),
            "missing usage hides the summary: {:?}",
            error.usage_meta
        );
        model.fullscreen_mut().jump_end();
        model.fullscreen_mut().open_viewer();
        let viewer = model
            .fullscreen_mut()
            .viewer_lines(80, 40)
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(viewer.contains(expected), "{viewer}");
        assert!(
            !viewer.contains("↑ 1.2k") && !viewer.contains("↓ 56"),
            "no fabricated summary row: {viewer}"
        );
    }
}

#[test]
fn error_block_tone_follows_the_official_turn_outcome() {
    // cancellation/blocked/unknown endpoints must not borrow the failure
    // red or the「模型状态」title. The official TurnOutcome drives the title
    // glyph, title/body tone and the label; the body text remains
    // failure_block's official phrase.
    // Stage 4 the row title IS the specific cause and carries the single
    // outcome glyph; the body is the detail (no second glyph, no second
    // header). Cancellation/blocked/unknown never borrow the failure tone.
    for (reason, icon, title, body_needle, tone) in [
        (
            json!({ "kind": "aborted", "reason": "user" }),
            '⊘',
            "已取消",
            "可再次输入继续",
            palette().warning,
        ),
        (
            json!({ "kind": "interrupted" }),
            '⊘',
            "已中断",
            "可再次输入继续",
            palette().warning,
        ),
        (
            json!({ "kind": "blocked" }),
            '‖',
            "回合被阻断",
            "可再次输入继续",
            palette().warning,
        ),
        (
            json!({ "kind": "future-reason" }),
            '‖',
            "回合结束",
            "可再次输入继续",
            palette().warning,
        ),
        (
            json!({ "kind": "error", "error": { "message": "boom" } }),
            '✗',
            "模型错误",
            "boom",
            palette().accent_error,
        ),
        (
            json!({ "kind": "max-tokens" }),
            '✗',
            "达到 token 上限",
            "可再次输入继续",
            palette().accent_error,
        ),
    ] {
        let mut model = TimelineModel::new();
        model.apply(&ev(1, "turn", json!({ "turn": 1 })));
        model.apply(&ev(2, "turn", json!({ "turn": 1, "reason": reason })));

        let viewport = model.fullscreen_mut().viewport(80, 20);
        let rows = &viewport.rows;
        let title_row = rows
            .iter()
            .find(|line| line.to_string().contains(title))
            .unwrap_or_else(|| panic!("title row「{title}」missing in {:?}", rows));
        let title_text = title_row.to_string();
        let mono =
            dsh_build_tui::theme::color_support() == dsh_build_tui::theme::ColorSupport::Mono;
        let prefix = if mono && icon == '✗' {
            format!("[ERROR] {icon}")
        } else {
            icon.to_string()
        };
        assert!(
            title_text.trim_start().starts_with(&prefix),
            "expected outcome prefix {prefix}: {title_text:?}"
        );
        let title_fg = title_row
            .spans
            .iter()
            .find(|span| span.content.contains(title))
            .and_then(|span| span.style.fg);
        assert_eq!(
            title_fg,
            Some(tone),
            "title tone for {reason}: {title_text:?}"
        );

        let body_row = rows
            .iter()
            .find(|line| line.to_string().contains(body_needle))
            .unwrap_or_else(|| panic!("body「{body_needle}」missing in {:?}", rows));
        let body_fg = body_row
            .spans
            .iter()
            .find(|span| span.content.contains(body_needle))
            .and_then(|span| span.style.fg);
        assert_eq!(
            body_fg,
            Some(tone),
            "body tone for {reason}: {:?}",
            body_row.to_string()
        );
        // exactly one outcome glyph per card — the body never repeats it.
        assert!(
            !body_row.to_string().contains(icon),
            "the body must not repeat {icon} for {reason}: {:?}",
            body_row.to_string()
        );
        let card = rows
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(
            card.matches(icon).count(),
            1,
            "one outcome glyph in the whole card for {reason}: {card}"
        );
    }
}

#[test]
fn turn_usage_summary_never_counts_across_turns() {
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(&ev(
        2,
        "assistant_message",
        json!({ "content": "done", "usage": { "inputTokens": 100, "outputTokens": 10 } }),
    ));
    model.apply(&ev(
        3,
        "turn",
        json!({
            "turn": 1,
            "reason": { "kind": "completed" },
            "turnUsage": { "uncachedInputTokens": 100, "outputTokens": 10, "totalTokens": 110 },
        }),
    ));
    model.apply(&ev(4, "turn", json!({ "turn": 2 })));
    model.apply(&ev(
        5,
        "assistant_message",
        json!({ "content": "\n", "usage": { "inputTokens": 7, "outputTokens": 3 } }),
    ));
    model.apply(&ev(
        6,
        "turn",
        json!({
            "turn": 2,
            "reason": { "kind": "aborted" },
            "turnUsage": { "uncachedInputTokens": 7, "outputTokens": 3, "totalTokens": 10 },
        }),
    ));

    let nodes = model.fullscreen().nodes();
    let marker = nodes
        .iter()
        .find(|node| node.kind == FullscreenNodeKind::TurnComplete)
        .expect("completed turn 1 marker");
    assert_eq!(
        marker.turn_usage.as_ref().map(|usage| usage.total_tokens),
        Some(110),
        "turn 1 aggregate stays its own"
    );
    let error = nodes
        .iter()
        .find(|node| node.kind == FullscreenNodeKind::Error)
        .expect("aborted turn 2 error block");
    assert_eq!(
        error.usage_meta.as_deref(),
        Some("↑ 7 · ↓ 3 · 缓存读 暂无数据 · 缓存写 暂无数据"),
        "turn 2 aggregate never inherits turn 1 usage"
    );
    assert!(
        nodes
            .iter()
            .any(|node| node.kind == FullscreenNodeKind::Assistant),
        "the completed turn's real body still rendered as a node"
    );
}

#[test]
fn error_turn_usage_row_is_gated_by_turn_usage_and_minimal_stays_plain() {
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(&ev(
        2,
        "assistant_message",
        json!({ "content": "\n", "usage": { "inputTokens": 10, "outputTokens": 2 } }),
    ));
    model.apply(&ev(
        3,
        "turn",
        json!({
            "turn": 1,
            "reason": { "kind": "aborted" },
            "turnUsage": { "uncachedInputTokens": 10, "outputTokens": 2, "totalTokens": 12 },
        }),
    ));

    let default_total = model.fullscreen_mut().viewport(80, 1).scrollbar.total;
    model.fullscreen_mut().set_display_items(
        &[("turnUsage".to_string(), true)]
            .into_iter()
            .collect::<std::collections::HashMap<_, _>>(),
    );
    let text = model
        .fullscreen_mut()
        .viewport(80, 10)
        .rows
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("↑ 10") && text.contains("↓ 2"), "{text}");
    let usage_total = model.fullscreen_mut().viewport(80, 1).scrollbar.total;
    assert_eq!(
        usage_total,
        default_total + 1,
        "the row estimate accounts for the Error usage line"
    );

    // Minimal 没有详情入口，维持既有 Error block 文本（不补行、不造占位）。
    let mut minimal = TimelineModel::new();
    minimal.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    minimal.apply(&ev(1, "turn", json!({ "turn": 1 })));
    minimal.apply(&ev(
        2,
        "assistant_message",
        json!({ "content": "\n", "usage": { "inputTokens": 10, "outputTokens": 2 } }),
    ));
    minimal.apply(&ev(
        3,
        "turn",
        json!({
            "turn": 1,
            "reason": { "kind": "aborted" },
            "turnUsage": { "uncachedInputTokens": 10, "outputTokens": 2, "totalTokens": 12 },
        }),
    ));
    let committed = minimal
        .take_commits(80)
        .iter()
        .flat_map(|block| block.lines.iter())
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(committed.contains("已取消"), "{committed}");
    assert!(
        !committed.contains('↑') && !committed.contains('↓'),
        "Minimal has no detail entry: {committed}"
    );
    assert!(!committed.contains('◆'), "no placeholder row: {committed}");
}

#[test]
fn whitespace_stream_chunks_replace_without_losing_real_text_bytes() {
    // Streaming uses replacement semantics: blank chunks create no node, and
    // the later full chunks replace the partial body. Real leading/trailing
    // whitespace is data, not padding to trim.
    let body = "\n  indented\nsecond line  ";
    let thinking = "\n  reasoning indented\nsecond thought  \n";
    let mut model = TimelineModel::new();
    model.apply(&ev(
        1,
        "assistant_chunk",
        json!({ "text": "\n", "thinking": " \n" }),
    ));
    assert!(
        model.fullscreen().nodes().is_empty(),
        "whitespace-only chunks create no nodes"
    );
    model.apply(&ev(
        2,
        "assistant_chunk",
        json!({ "text": "\n  indented", "thinking": "\n  reasoning indented" }),
    ));
    model.apply(&ev(
        3,
        "assistant_chunk",
        json!({ "text": body, "thinking": thinking }),
    ));

    let nodes = model.fullscreen().nodes();
    let assistants = nodes
        .iter()
        .filter(|node| node.kind == FullscreenNodeKind::Assistant)
        .collect::<Vec<_>>();
    assert_eq!(
        assistants.len(),
        1,
        "one replacement node, not one per chunk"
    );
    assert_eq!(
        assistants[0].body, body,
        "replace keeps the full chunk bytes verbatim"
    );
    let thinkings = nodes
        .iter()
        .filter(|node| node.kind == FullscreenNodeKind::Thinking)
        .collect::<Vec<_>>();
    assert_eq!(thinkings.len(), 1, "one replacement Thinking node");
    assert_eq!(thinkings[0].body, thinking, "thinking bytes stay verbatim");

    model.apply(&ev(
        4,
        "assistant_message",
        json!({ "content": body, "thinking": thinking }),
    ));
    let nodes = model.fullscreen().nodes();
    assert_eq!(
        nodes
            .iter()
            .filter(|node| node.kind == FullscreenNodeKind::Assistant)
            .count(),
        1,
        "the settle must not duplicate the streamed node"
    );
    assert!(
        nodes
            .iter()
            .filter(|node| {
                node.kind == FullscreenNodeKind::Assistant
                    || node.kind == FullscreenNodeKind::Thinking
            })
            .all(|node| node.settled),
        "settle settles both streamed nodes"
    );
    let viewport = model.fullscreen_mut().viewport(80, 20);
    let text = viewport
        .rows
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        text.contains("second line"),
        "the real answer is rendered: {text}"
    );
    assert!(
        !text.lines().any(|line| line.trim() == "◆"),
        "no bare placeholder row: {text}"
    );
}

#[test]
fn resync_filters_whitespace_content_but_keeps_real_thinking() {
    // replay/resync uses the same event fold: the blank text/thinking filter
    // and the real reasoning must behave exactly as in the live path.
    let thinking = "\n  recovered thought  \n";
    let mut model = TimelineModel::new();
    model.apply_resync_snapshot(&[
        ev(1, "user_message", json!({ "content": "go" })),
        ev(2, "turn", json!({ "turn": 1 })),
        ev(
            3,
            "assistant_chunk",
            json!({ "text": "\n", "thinking": " " }),
        ),
        ev(
            4,
            "assistant_message",
            json!({
                "content": "\n",
                "thinking": thinking,
                "usage": { "inputTokens": 6, "outputTokens": 2 },
            }),
        ),
        ev(
            5,
            "turn",
            json!({
                "turn": 1,
                "reason": { "kind": "completed" },
                "turnUsage": { "uncachedInputTokens": 6, "outputTokens": 2, "totalTokens": 8 },
            }),
        ),
    ]);

    let nodes = model.fullscreen().nodes();
    assert!(
        nodes
            .iter()
            .all(|node| node.kind != FullscreenNodeKind::Assistant),
        "resync applies the same whitespace-only text filter"
    );
    let thinkings = nodes
        .iter()
        .filter(|node| node.kind == FullscreenNodeKind::Thinking)
        .collect::<Vec<_>>();
    assert_eq!(thinkings.len(), 1, "resync keeps the real thinking");
    assert_eq!(thinkings[0].body, thinking);
    let marker = nodes
        .iter()
        .find(|node| node.kind == FullscreenNodeKind::TurnComplete)
        .expect("completed turn marker");
    assert!(
        marker.turn_usage.as_ref().is_some_and(|usage| {
            usage.uncached_input_tokens == 6 && usage.output_tokens == 2 && usage.total_tokens == 8
        }),
        "resync keeps the official turn aggregate: {:?}",
        marker.turn_usage
    );
    let viewport = model.fullscreen_mut().viewport(80, 20);
    let text = viewport
        .rows
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !text.lines().any(|line| line.trim() == "◆"),
        "no bare placeholder row: {text}"
    );
}

#[test]
fn fullscreen_and_viewer_use_markdown_and_streaming_lifecycle_defaults() {
    let mut model = TimelineModel::new();
    let markdown = "Summary with **bold** text.\n\n| A | B |\n|---|---|\n| 1 | 2 |";
    model.apply(&ev(
        1,
        "assistant_chunk",
        json!({ "text": markdown, "thinking": "live thought" }),
    ));
    let live_thinking = model
        .fullscreen()
        .nodes()
        .iter()
        .find(|node| node.kind == FullscreenNodeKind::Thinking)
        .expect("live thinking node");
    assert!(
        !live_thinking.collapsed,
        "streaming Thinking shows its tail"
    );

    model.apply(&ev(
        2,
        "assistant_message",
        json!({ "content": markdown, "thinking": "live thought" }),
    ));
    assert!(
        model
            .fullscreen()
            .nodes()
            .iter()
            .find(|node| node.kind == FullscreenNodeKind::Thinking)
            .unwrap()
            .collapsed,
        "settled Thinking auto-collapses when the user did not touch fold"
    );
    let viewport = model.fullscreen_mut().viewport(80, 20);
    let text = viewport
        .rows
        .iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains('A') && text.contains('B'));
    assert!(
        !text.contains("| A | B |"),
        "raw Markdown table leaked: {text}"
    );
    assert!(
        viewport
            .rows
            .iter()
            .flat_map(|line| line.spans.iter())
            .any(|span| span.style == span.style.add_modifier(Modifier::BOLD)),
        "Fullscreen lost Markdown strong styling"
    );

    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().open_viewer();
    let viewer = model.fullscreen_mut().viewer_lines(80, 20);
    let viewer_text = viewer
        .iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        viewer_text.contains("| A | B |"),
        "the reader shows the table's source document: {viewer_text}"
    );
}

#[test]
fn viewer_narrow_markdown_table_copy_preserves_cjk_emoji_and_long_unbroken_cells() {
    let long_token = "Q".repeat(160);
    let markdown = format!("| 字段 | 最后输出 |\n| --- | --- |\n| 中文 🧭 | {long_token} |\n");
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "assistant_message", json!({ "content": markdown })));
    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().open_viewer();

    for width in [14usize, 18, 24] {
        let rows = model.fullscreen_mut().viewer_lines(width, 512);
        assert!(
            !rows.is_empty(),
            "Viewer must display the table at width {width}"
        );
        let rendered = rows
            .iter()
            .map(|row| {
                let text = row.to_string();
                assert!(
                    UnicodeWidthStr::width(text.as_str()) <= width,
                    "Viewer row exceeds {width} display columns: {text:?}"
                );
                text
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            rendered.contains("| 字段 |"),
            "reader shows the literal table source: {rendered}"
        );

        let copied = model
            .copy_viewer_selected_block()
            .and_then(|action| action.text)
            .expect("the table block should be copyable");
        assert!(
            copied.contains("| 字段 |") && copied.contains(&long_token),
            "copy must carry the source table bytes, including the long cell: {copied}"
        );
        assert!(
            !copied.contains('┌') && !copied.contains('│'),
            "copy must not carry rendered grid decorations: {copied}"
        );
        assert!(
            copied.contains("中文 🧭") && copied.contains(&long_token),
            "source copy keeps CJK/emoji and the unbroken cell: {copied}"
        );
    }
}

#[test]
fn width_constrained_markdown_keeps_mermaid_diagrams_in_fullscreen_and_viewer() {
    let markdown = "```mermaid\ngraph TD\n  A[Start] --> B[Done]\n```\n";
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "assistant_message", json!({ "content": markdown })));

    let fullscreen = model.fullscreen_mut().viewport(40, 40);
    let fullscreen_text = fullscreen
        .rows
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        fullscreen_text.contains('▼')
            && fullscreen_text.contains("Start")
            && fullscreen_text.contains("Done"),
        "Fullscreen should keep the rendered Mermaid diagram: {fullscreen_text}"
    );
    assert!(
        !fullscreen_text.contains("graph TD") && !fullscreen_text.contains("A[Start]"),
        "Fullscreen regressed to raw Mermaid source: {fullscreen_text}"
    );

    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().open_viewer();
    let viewer = model.fullscreen_mut().viewer_lines(40, 40);
    let viewer_text = viewer
        .iter()
        .map(|row| {
            let text = row.to_string();
            assert!(
                UnicodeWidthStr::width(text.as_str()) <= 40,
                "Viewer Mermaid row exceeds the terminal width: {text:?}"
            );
            text
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        viewer_text.contains('▼') && viewer_text.contains("Start") && viewer_text.contains("Done"),
        "Viewer should keep the rendered Mermaid diagram: {viewer_text}"
    );
    assert!(
        !viewer_text.contains("graph TD") && !viewer_text.contains("A[Start]"),
        "Viewer regressed to raw Mermaid source: {viewer_text}"
    );
}

#[test]
fn long_streaming_thinking_previews_the_latest_tail() {
    let mut model = TimelineModel::new();
    let thinking = (0..30)
        .map(|index| format!("reason-{index:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    model.apply(&ev(1, "assistant_chunk", json!({ "thinking": thinking })));
    let viewport = model.fullscreen_mut().viewport(24, 20);
    let visible = viewport
        .rows
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        visible.contains("reason-29"),
        "latest thought must stay visible"
    );
    assert!(visible.contains("行较早内容"), "{visible}");
    assert!(
        !visible.contains("reason-00"),
        "live preview shows the tail, not the oldest prefix"
    );
}

#[test]
fn failed_tool_stays_folded_but_exposes_error_first_line() {
    let mut model = TimelineModel::new();
    model.apply(&ev(
        1,
        "tool_call",
        json!({ "name": "write", "callId": "failed", "view": { "card": "diff", "title": "write file" } }),
    ));
    model.apply(&ev(
        2,
        "tool_result",
        json!({ "name": "write", "callId": "failed", "error": true, "view": { "card": "generic", "title": "write file", "content": [{ "type": "text", "text": "permission denied\nmore detail" }] } }),
    ));
    let failed = model
        .fullscreen()
        .nodes()
        .iter()
        .find(|node| node.kind == FullscreenNodeKind::Tool)
        .unwrap();
    assert!(failed.collapsed);
    // the title stays action+object; the real short reason lives on its
    // own render-only row and is visible even while collapsed.
    assert!(!failed.title.contains("permission denied"));
    assert_eq!(
        failed.failure_reason.as_deref(),
        Some("permission denied"),
        "one real short reason on the node"
    );
    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().open_viewer();
    let viewer = model
        .fullscreen_mut()
        .viewer_lines(80, 40)
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        viewer.contains("more detail"),
        "the complete presenter result stays reachable in the Viewer: {viewer}"
    );
    let visible = model
        .fullscreen_mut()
        .viewport(80, 10)
        .rows
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(visible.contains("失败"), "{visible}");
    assert!(visible.contains("permission denied"), "{visible}");
    assert!(
        !visible.contains("more detail"),
        "one short reason row: {visible}"
    );
}

#[test]
fn default_fullscreen_keeps_turn_failures_visible() {
    for (reason, expected) in [
        (
            json!({ "kind": "error", "error": { "message": "quota exhausted" } }),
            "quota exhausted",
        ),
        (json!({ "kind": "aborted", "reason": "user" }), "已取消"),
        (json!({ "kind": "max-tokens" }), "token 上限"),
        (json!({ "kind": "provider-paused" }), "provider-paused"),
    ] {
        let mut model = TimelineModel::new();
        model.apply(&ev(1, "turn", json!({ "turn": 1 })));
        model.apply(&ev(
            2,
            "assistant_chunk",
            json!({ "text": "partial answer" }),
        ));
        model.apply(&ev(3, "turn", json!({ "turn": 1, "reason": reason })));

        assert!(
            model
                .fullscreen()
                .nodes()
                .iter()
                .any(|node| node.kind == FullscreenNodeKind::Error),
            "failure is stored in the shared presentation history"
        );
        let viewport = model.fullscreen_mut().viewport(80, 12);
        let visible = viewport
            .rows
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(visible.contains(expected), "visible failure: {visible}");
        assert!(visible.contains("再次输入"), "steer hint: {visible}");
    }

    let mut completed = TimelineModel::new();
    completed.apply(&ev(1, "turn", json!({ "turn": 1 })));
    completed.apply(&ev(
        2,
        "turn",
        json!({ "turn": 1, "reason": { "kind": "completed" } }),
    ));
    assert!(
        completed
            .fullscreen()
            .nodes()
            .iter()
            .all(|node| node.kind != FullscreenNodeKind::Error),
        "successful completion does not invent an error node"
    );
}

#[test]
fn failed_turn_settles_interrupted_nodes_and_minimal_does_not_resurrect_them() {
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(&ev(
        2,
        "assistant_chunk",
        json!({ "text": "partial answer", "thinking": "partial reasoning" }),
    ));
    model.apply(&ev(
        3,
        "tool_call",
        json!({ "name": "read", "callId": "aborted-read", "view": { "card": "read", "title": "read file" } }),
    ));
    model.apply(&ev(
        4,
        "turn",
        json!({ "turn": 1, "reason": { "kind": "aborted" } }),
    ));

    let nodes = model.fullscreen().nodes();
    let thinking = nodes
        .iter()
        .find(|n| n.kind == FullscreenNodeKind::Thinking)
        .expect("thinking node");
    assert!(thinking.settled, "aborted Thinking must settle");
    assert!(thinking.collapsed, "settled Thinking auto-collapses");
    let assistant = nodes
        .iter()
        .find(|n| n.kind == FullscreenNodeKind::Assistant)
        .expect("assistant node");
    assert!(assistant.settled, "aborted Assistant must settle");
    let tool = nodes
        .iter()
        .find(|n| n.kind == FullscreenNodeKind::Tool)
        .expect("tool node");
    assert!(
        tool.settled,
        "aborted Tool must settle instead of showing running forever"
    );

    // Complete three more normal turns; the aborted tail must stay settled.
    for turn in 2..=4u32 {
        model.apply(&ev(turn * 10, "turn", json!({ "turn": turn })));
        model.apply(&ev(
            turn * 10 + 1,
            "user_message",
            json!({ "content": format!("q {turn}") }),
        ));
        model.apply(&ev(
            turn * 10 + 2,
            "assistant_message",
            json!({ "content": format!("a {turn}") }),
        ));
        model.apply(&ev(
            turn * 10 + 3,
            "turn",
            json!({ "turn": turn, "reason": { "kind": "completed" } }),
        ));
    }

    // Minimal handoff must only take the bounded current live tail, never the
    // cancelled old answer / reasoning / ghost running tool.
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    let text = model
        .live_tail()
        .into_iter()
        .flat_map(|(_, lines)| lines.into_iter().map(|line| line.to_string()))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !text.contains("partial answer"),
        "cancelled answer resurrected: {text}"
    );
    assert!(
        !text.contains("partial reasoning"),
        "cancelled reasoning resurrected: {text}"
    );
    assert!(
        !text.contains("read file"),
        "cancelled tool resurrected: {text}"
    );
}

#[test]
fn interrupted_tools_never_join_the_success_summary_group() {
    // Two read tool calls never receive a result; the turn is aborted. Each
    // must settle into an explicit interrupted state (failed, typed
    // `unfinished`, status text 未完成, non-aggregatable) and must NOT be
    // merged into a "浏览 2 项"
    // success summary — that would masquerade an interrupted tool as a
    // completed read.
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    for (seq, call_id) in [(2, "a"), (3, "b")] {
        model.apply(&ev(
            seq,
            "tool_call",
            json!({
                "name": "read",
                "callId": call_id,
                "view": { "card": "read", "title": format!("read {call_id}") }
            }),
        ));
    }
    model.apply(&ev(
        4,
        "turn",
        json!({ "turn": 1, "reason": { "kind": "aborted" } }),
    ));

    let tools: Vec<_> = model
        .fullscreen()
        .nodes()
        .iter()
        .filter(|n| n.kind == FullscreenNodeKind::Tool)
        .collect();
    assert_eq!(tools.len(), 2, "both logical tool nodes are retained");
    for tool in &tools {
        assert!(
            tool.settled,
            "interrupted tool settles at the turn boundary"
        );
        assert!(tool.failed, "interrupted tool is failed, never a success");
        assert!(
            !tool.aggregatable,
            "interrupted tool must never merge into a success summary group"
        );
        // the interrupted state is a typed fact; the title stays
        // action+object and the status row owns the localized text.
        assert!(tool.unfinished, "typed interrupted fact is set");
        assert!(
            !tool.title.contains("未完成"),
            "the title must not carry the status text: {}",
            tool.title
        );
    }

    let viewport = model.fullscreen_mut().viewport(80, 12);
    let text = viewport
        .rows
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !text.contains("浏览 2 项"),
        "interrupted tools were merged into a success summary: {text}"
    );
    assert!(
        text.contains("未完成"),
        "interrupted marker visible: {text}"
    );
    assert!(
        text.contains("已取消"),
        "turn-level aborted reason visible: {text}"
    );
}

#[test]
fn dsh_error_object_results_are_failed_and_stay_out_of_summary_groups() {
    // DSH `tool/result` types `error?: { name; code }` (an object, not a
    // boolean; unchanged rc.7 → 0.1.5-rc.1 — Reference/08 §5.2). The verbatim fold path delivers exactly
    // that shape; both renderers must project it as failed and keep the tools
    // out of the read/search success group.
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    for (seq, call_id) in [(2, "a"), (3, "b")] {
        model.apply(&ev(
            seq,
            "tool_call",
            json!({
                "name": "read",
                "callId": call_id,
                "view": { "card": "read", "title": format!("read {call_id}") }
            }),
        ));
    }
    for (seq, call_id) in [(4, "a"), (5, "b")] {
        model.apply(&ev(
            seq,
            "tool_result",
            json!({
                "name": "read",
                "callId": call_id,
                "error": { "name": "ToolError", "code": "E_READ" },
                "view": { "card": "read", "title": format!("read {call_id}"), "output": "boom" }
            }),
        ));
    }
    model.apply(&ev(
        6,
        "turn",
        json!({ "turn": 1, "reason": { "kind": "completed" } }),
    ));

    for tool in model
        .fullscreen()
        .nodes()
        .iter()
        .filter(|n| n.kind == FullscreenNodeKind::Tool)
    {
        assert!(tool.settled);
        assert!(
            tool.failed,
            "DSH error-object result must project as failed"
        );
        assert!(
            !tool.aggregatable,
            "failed tool must never join the success summary group"
        );
    }
    let viewport = model.fullscreen_mut().viewport(80, 12);
    let text = viewport
        .rows
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !text.contains("浏览 2 项"),
        "failed tools were merged into a success summary: {text}"
    );
    assert!(
        text.contains("boom"),
        "failure first line is exposed: {text}"
    );
}

#[test]
fn successful_read_run_still_merges_into_a_summary_group() {
    // Control: the interrupted/error fixes must not break genuine grouping —
    // completed, aggregatable, non-failed read tools still merge.
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    for (seq, call_id) in [(2, "a"), (3, "b")] {
        model.apply(&ev(
            seq,
            "tool_call",
            json!({
                "name": "read",
                "callId": call_id,
                "view": { "card": "read", "title": format!("read {call_id}") }
            }),
        ));
        model.apply(&ev(
            seq + 10,
            "tool_result",
            json!({
                "name": "read",
                "callId": call_id,
                "isError": false,
                "view": { "card": "read", "title": format!("read {call_id}"), "output": "ok" }
            }),
        ));
    }
    model.apply(&ev(
        30,
        "turn",
        json!({ "turn": 1, "reason": { "kind": "completed" } }),
    ));
    let viewport = model.fullscreen_mut().viewport(80, 12);
    let text = viewport
        .rows
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        text.contains("读取 × 2"),
        "successful consecutive reads must still group: {text}"
    );
}

#[test]
fn thinking_and_tools_fold_and_only_presenter_categories_group() {
    let mut model = TimelineModel::new();
    model.apply(&ev(
        1,
        "assistant_message",
        json!({ "content": "done", "thinking": "reason\nline 2" }),
    ));
    for (seq, id, card) in [(2, "r1", "read"), (4, "r2", "search"), (6, "w1", "diff")] {
        model.apply(&ev(
            seq,
            "tool_call",
            json!({ "name": id, "callId": id, "view": { "card": card, "title": id } }),
        ));
        model.apply(&ev(
            seq + 1,
            "tool_result",
            json!({ "callId": id, "isError": false, "view": { "card": card, "title": id, "output": "body" } }),
        ));
    }
    let tool_nodes = model
        .fullscreen()
        .nodes()
        .iter()
        .filter(|n| n.kind == FullscreenNodeKind::Tool)
        .count();
    assert_eq!(
        tool_nodes, 3,
        "logical nodes stay complete even when projected as a group"
    );
    let collapsed_before = model
        .fullscreen()
        .nodes()
        .iter()
        .filter(|n| n.kind == FullscreenNodeKind::Thinking && n.collapsed)
        .count();
    assert_eq!(collapsed_before, 1);

    // Default projection groups the consecutive settled routine tools into one
    // summary header.
    model.fullscreen_mut().jump_end();
    let grouped = model.fullscreen_mut().viewport(80, 20);
    let grouped_text = grouped
        .rows
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        grouped_text.contains("读取 × 1   · 搜索 × 1   · 修改 × 1"),
        "consecutive settled routine tools must group into a header: {grouped_text}"
    );
    assert!(
        !grouped_text.contains("r1")
            && !grouped_text.contains("r2")
            && !grouped_text.contains("w1"),
        "collapsed group members are hidden behind the header: {grouped_text}"
    );

    // mergeTools=false must expose each tool as its own row (falsifiable: the
    // header disappears and each member title reappears).
    model
        .fullscreen_mut()
        .set_display_items(&std::collections::HashMap::from([
            ("user".into(), true),
            ("assistant".into(), true),
            ("thinking".into(), true),
            ("tools".into(), true),
            ("mergeTools".into(), false),
            ("unknownFallback".into(), true),
        ]));
    let ungrouped = model.fullscreen_mut().viewport(80, 20);
    let ungrouped_text = ungrouped
        .rows
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !ungrouped_text.contains("读取 × 1   · 搜索 × 1   · 修改 × 1"),
        "mergeTools=false removes the summary header: {ungrouped_text}"
    );
    assert!(
        ungrouped_text.contains("r1")
            && ungrouped_text.contains("r2")
            && ungrouped_text.contains("w1"),
        "mergeTools=false exposes each tool individually: {ungrouped_text}"
    );
}

#[test]
fn manual_fold_is_not_overridden_by_live_settle_or_group_updates() {
    let mut model = TimelineModel::new();
    model.apply(&ev(
        1,
        "assistant_chunk",
        json!({ "thinking": "reason line" }),
    ));
    let thinking_id = model
        .fullscreen()
        .nodes()
        .iter()
        .find(|n| n.kind == FullscreenNodeKind::Thinking)
        .expect("thinking")
        .id;
    let thinking_collapsed = |model: &TimelineModel| {
        model
            .fullscreen()
            .nodes()
            .iter()
            .find(|n| n.id == thinking_id)
            .unwrap()
            .collapsed
    };

    // The user manually expands the streaming thinking (two toggles mark
    // `fold_touched` while leaving it expanded).
    model.fullscreen_mut().toggle_selected_fold();
    model.fullscreen_mut().toggle_selected_fold();
    assert!(
        !thinking_collapsed(&model),
        "fixture starts manually expanded"
    );

    // Live streaming update must not re-collapse the manual fold.
    model.apply(&ev(
        2,
        "assistant_chunk",
        json!({ "thinking": "reason line\nmore reasoning" }),
    ));
    assert!(
        !thinking_collapsed(&model),
        "live update overrode the manual fold"
    );

    // Group/display recompute must not re-collapse the manual fold.
    model
        .fullscreen_mut()
        .set_display_items(&std::collections::HashMap::from([
            ("user".into(), true),
            ("assistant".into(), true),
            ("thinking".into(), true),
            ("tools".into(), true),
            ("mergeTools".into(), true),
            ("unknownFallback".into(), true),
        ]));
    assert!(
        !thinking_collapsed(&model),
        "group/display recompute overrode the manual fold"
    );

    // Settle auto-collapses only untouched Thinking; a manual expand survives.
    model.apply(&ev(
        3,
        "assistant_message",
        json!({ "content": "done", "thinking": "reason line\nmore reasoning" }),
    ));
    assert!(
        !thinking_collapsed(&model),
        "settle overrode the manual fold"
    );
}

#[test]
fn mutation_failure_approval_and_question_break_an_otherwise_aggregatable_tool_run() {
    // Each scenario places a settled read A, a breaker, then a settled read B.
    // The breaker must stop A and B from collapsing into one summary group.
    let read_pair = |model: &mut TimelineModel, seq: &mut u32, id: &str| {
        *seq += 1;
        model.apply(&ev(
            *seq,
            "tool_call",
            json!({ "name": "read", "callId": id, "view": { "card": "read", "title": id } }),
        ));
        *seq += 1;
        model.apply(&ev(
            *seq,
            "tool_result",
            json!({ "callId": id, "view": { "card": "read", "title": id, "output": id } }),
        ));
    };
    let scenarios: Vec<(&str, Box<dyn Fn(&mut TimelineModel, &mut u32)>)> = vec![
        (
            "mutation",
            Box::new(|model, seq| {
                *seq += 1;
                model.apply(&ev(
                    *seq,
                    "tool_call",
                    json!({ "name": "write", "callId": "w", "view": { "card": "diff", "title": "w" } }),
                ));
                *seq += 1;
                model.apply(&ev(
                    *seq,
                    "tool_result",
                    json!({ "callId": "w", "view": { "card": "diff", "title": "w", "output": "diff" } }),
                ));
            }),
        ),
        (
            "failure",
            Box::new(|model, seq| {
                *seq += 1;
                model.apply(&ev(
                    *seq,
                    "tool_call",
                    json!({ "name": "read", "callId": "f", "view": { "card": "read", "title": "f" } }),
                ));
                *seq += 1;
                model.apply(&ev(
                    *seq,
                    "tool_result",
                    json!({ "callId": "f", "error": true, "view": { "card": "generic", "title": "f", "output": "boom" } }),
                ));
            }),
        ),
        (
            "approval",
            Box::new(|model, seq| {
                *seq += 1;
                model.apply(&ev(
                    *seq,
                    "approval_request",
                    json!({"requestId":"ap-test","revision":1, "toolName": "bash", "callId": "c-approval" }),
                ).with_control(true));
            }),
        ),
        (
            "question",
            Box::new(|model, _seq| {
                model.apply(&control(
                    "question",
                    json!({ "revision":1,"phase":"blocking","requestId": "q", "questions": [{ "id": "x", "question": "continue" }] }),
                ));
            }),
        ),
    ];

    for (name, breaker) in scenarios {
        let mut model = TimelineModel::new();
        let mut seq = 0u32;
        read_pair(&mut model, &mut seq, "a");
        breaker(&mut model, &mut seq);
        read_pair(&mut model, &mut seq, "b");
        let view = model.fullscreen_mut().viewport(80, 10);
        let text = view
            .rows
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            !text.contains("浏览 2 项"),
            "{name} breaker must split the read/search run: {text}"
        );
    }
}

#[test]
fn surface_replace_is_a_marker_without_rewriting_history() {
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "user_message", json!({ "content": "before" })));
    let mut replacement = ev(2, "assistant_message", json!({ "content": "after" }));
    replacement.surface_op = Some(json!({ "op": "replace", "startSeq": 0, "endSeq": 1 }));
    model.apply(&replacement);
    assert_eq!(model.fullscreen().nodes().len(), 3);
    assert!(
        model
            .fullscreen()
            .nodes()
            .iter()
            .any(|node| node.kind == FullscreenNodeKind::Marker)
    );
    assert!(
        model
            .fullscreen()
            .nodes()
            .iter()
            .any(|node| node.body == "before")
    );
}

#[test]
fn execute_fold_opens_complete_inline_output_and_viewer_keeps_the_body() {
    let mut model = TimelineModel::new();
    let output = (0..80)
        .map(|line| format!("line-{line:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    model.apply(&ev(1, "tool_call", json!({ "name": "bash", "callId": "long", "view": { "card": "terminal", "title": "long output" } })));
    model.apply(&ev(2, "tool_result", json!({ "callId": "long", "view": { "card": "terminal", "title": "long output", "output": output } })));
    model.fullscreen_mut().toggle_focus();
    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().toggle_selected_fold();
    let viewport = model.fullscreen_mut().viewport(80, 30);
    let inline = viewport
        .rows
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    // terminal in-place expansion is the first-2/last-3 physical preview,
    // not the whole output; the hint names the real omitted count and Enter.
    assert!(inline.contains("line-00"), "{inline}");
    assert!(inline.contains("line-01"), "{inline}");
    assert!(
        !inline.contains("line-40"),
        "middle rows stay folded: {inline}"
    );
    assert!(
        inline.contains("line-79"),
        "tail row is previewed: {inline}"
    );
    assert!(inline.contains("省略 75 行 · Enter 查看详情"), "{inline}");
    model.fullscreen_mut().toggle_selected_fold();
    let collapsed = model
        .fullscreen_mut()
        .viewport(80, 30)
        .rows
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !collapsed.contains("省略"),
        "collapsed is one title: {collapsed}"
    );
    assert!(!collapsed.contains("line-79"));
    model.fullscreen_mut().open_viewer();
    assert!(
        model
            .fullscreen()
            .viewer_copy_text()
            .is_some_and(|body| body.contains("line-79")),
        "Viewer remains complete"
    );
}

#[test]
fn tool_timeline_and_viewer_preserve_presenter_semantics_instead_of_raw_json() {
    let mut model = TimelineModel::new();
    model.apply(&ev(
        1,
        "tool_call",
        json!({
            "name": "fs_read",
            "callId": "read-1",
            "view": { "card": "read", "title": "Read src/main.rs", "path": "src/main.rs" }
        }),
    ));
    model.apply(&ev(
        2,
        "tool_result",
        json!({
            "name": "fs_read",
            "callId": "read-1",
            "view": {
                "card": "read",
                "title": "Read src/main.rs",
                "path": "src/main.rs",
                "offset": 7,
                "totalLines": 40,
                "lines": [
                    { "number": 7, "text": "fn main() {" },
                    { "number": 8, "text": "    println!(\"hello\");" }
                ]
            }
        }),
    ));
    model.fullscreen_mut().toggle_selected_fold();
    let timeline = model
        .fullscreen_mut()
        .viewport(80, 12)
        .rows
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        timeline.contains("7 │") && timeline.contains("fn main()"),
        "{timeline}"
    );
    assert!(
        !timeline.contains("\"card\""),
        "raw presenter JSON leaked: {timeline}"
    );

    model.fullscreen_mut().open_viewer();
    let viewer = model
        .fullscreen_mut()
        .viewer_lines(80, 20)
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        viewer.contains("src/main.rs") && viewer.contains("println!"),
        "{viewer}"
    );
    assert!(
        !viewer.contains("\"totalLines\""),
        "raw presenter JSON leaked: {viewer}"
    );
}

#[test]
fn long_tool_presenter_lines_wrap_before_timeline_height_and_viewer_scroll() {
    let mut model = TimelineModel::new();
    let long_line = format!("START-{}-ENDMARK", "x".repeat(240));
    model.apply(&ev(
        1,
        "tool_call",
        json!({ "name": "read", "callId": "long-read", "view": { "card": "read", "title": "Read long.rs" } }),
    ));
    model.apply(&ev(
        2,
        "tool_result",
        json!({
            "name": "read",
            "callId": "long-read",
            "view": {
                "card": "read",
                "title": "Read long.rs",
                "path": "long.rs",
                "offset": 1,
                "totalLines": 1,
                "lines": [{ "number": 1, "text": long_line }]
            }
        }),
    ));
    model.fullscreen_mut().toggle_selected_fold();
    let timeline = model.fullscreen_mut().viewport(20, 5);
    assert!(
        timeline.scrollbar.total >= 10 && timeline.scrollbar.total > timeline.scrollbar.viewport,
        "read physical preview (5 + marker + 3) missing from cache height: {:?}",
        timeline.scrollbar
    );

    model.fullscreen_mut().open_viewer();
    let before = model.fullscreen_mut().viewer_lines(20, 10);
    // Walk the body until two adjacent *document* rows (the `▎` marker rows;
    // never the title/hint/detail footer) reconstitute the whole wrapped tail
    // marker. A `contains("END") || contains("MARK")` check is not enough.
    let mut after = before.clone();
    let mut copied = None;
    let mut reconstructed = None;
    for _ in 0..64 {
        model.fullscreen_mut().viewer_scroll(1);
        after = model.fullscreen_mut().viewer_lines(20, 10);
        let document_rows: Vec<String> = after
            .iter()
            .map(ToString::to_string)
            .filter(|row| row.starts_with('▎'))
            .map(|row| row.trim_start_matches('▎').trim().to_string())
            .collect();
        for pair in document_rows.windows(2) {
            let joined = format!("{}{}", pair[0], pair[1]);
            if joined.contains("ENDMARK") {
                reconstructed = Some(joined);
                copied = model.fullscreen().selected_reader_block_text();
                break;
            }
        }
        if reconstructed.is_some() {
            break;
        }
    }
    assert_ne!(before, after, "Viewer scroll ignored visually wrapped rows");
    let reconstructed = reconstructed
        .expect("two adjacent reader document rows must reconstitute the whole ENDMARK token");
    assert!(
        reconstructed.contains("ENDMARK"),
        "adjacent document rows carry the ordered tail marker: {reconstructed:?}"
    );
    let copied = copied.expect("visible tail rows are copyable");
    // Soft wrap may interleave the gutter alignment with the token; the token's
    // bytes must still be reachable in order through the copy path.
    let compact: String = copied.chars().filter(|ch| !ch.is_whitespace()).collect();
    assert!(
        compact.contains("ENDMARK"),
        "tail bytes reachable through the exact-copy path: {copied:?}"
    );
}

#[test]
fn every_viewport_row_stays_within_the_terminal_width_even_for_cjk_fold_hints() {
    // A long Tool output plus CJK text forces both the presenter body and the
    // inline fold-hint lines to reflow at narrow widths. A hint line wider
    // than the viewport would be silently split by the downstream Paragraph
    // into two screen rows while the cache records one, desynchronizing
    // `row_node_ids` from the real screen rows.
    let output = (0..80)
        .map(|i| format!("line-{i:02} 中文宽字符宽度检查"))
        .collect::<Vec<_>>()
        .join("\n");
    for width in [24u16, 30, 36] {
        let mut model = TimelineModel::new();
        model.apply(&ev(
            1,
            "tool_call",
            json!({ "name": "bash", "callId": "w", "view": { "card": "terminal", "title": "中文长输出" } }),
        ));
        model.apply(&ev(
            2,
            "tool_result",
            json!({ "callId": "w", "view": { "card": "terminal", "title": "中文长输出", "output": output } }),
        ));
        model.fullscreen_mut().toggle_focus();
        model.fullscreen_mut().jump_end();
        model.fullscreen_mut().toggle_selected_fold();
        let viewport = model.fullscreen_mut().viewport(width, 12);
        assert_eq!(
            viewport.row_node_ids.len(),
            viewport.rows.len(),
            "one cache row must map to exactly one viewport row"
        );
        for (row, line) in viewport.rows.iter().enumerate() {
            let text = line.to_string();
            let cells = UnicodeWidthStr::width(text.as_str());
            assert!(
                cells <= width as usize,
                "row {row} overflows width {width} ({cells} cells): {text:?}"
            );
        }
    }

    // The same invariant holds for the Markdown body path (CJK assistant).
    let mut markdown = TimelineModel::new();
    markdown.apply(&ev(
        1,
        "assistant_message",
        json!({ "content": "中文段落测试：这是一段用于验证 CJK 宽字符在窄宽度下仍然按 content_width 换行、且不会产生超宽行的正文内容，重复填充以确保需要换行。".repeat(6) }),
    ));
    for width in [24u16, 30, 36] {
        let viewport = markdown.fullscreen_mut().viewport(width, 8);
        for (row, line) in viewport.rows.iter().enumerate() {
            let text = line.to_string();
            let cells = UnicodeWidthStr::width(text.as_str());
            assert!(
                cells <= width as usize,
                "markdown row {row} overflows width {width} ({cells} cells): {text:?}"
            );
        }
    }

    // Streaming Thinking exercises the OTHER hint line (`… N 行较早内容 ·
    // Enter 查看完整内容`), which occupies 37 cells —
    // wider than content width 20. It must also reflow at 24/30/36 columns.
    let reasoning = (0..30)
        .map(|i| format!("reason-{i:02} 中文推理宽字符检查"))
        .collect::<Vec<_>>()
        .join("\n");
    for width in [24u16, 30, 36] {
        let mut streaming = TimelineModel::new();
        streaming.apply(&ev(1, "assistant_chunk", json!({ "thinking": reasoning })));
        let viewport = streaming.fullscreen_mut().viewport(width, 16);
        let text = viewport
            .rows
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            text.contains("行较早内容"),
            "streaming thinking must show the earlier-content hint: {text}"
        );
        for (row, line) in viewport.rows.iter().enumerate() {
            let text = line.to_string();
            let cells = UnicodeWidthStr::width(text.as_str());
            assert!(
                cells <= width as usize,
                "thinking hint/body row {row} overflows width {width} ({cells} cells): {text:?}"
            );
        }
    }
}

/// Viewer 的 PageUp/PageDown 步长 = **它自己**的
/// 可见正文高度（固定 chrome 不算），不是背景 Timeline 的视口高度。旧行为：
/// 背景高 20、模态内区 4 时一次跳 20 行正文，中间 16 行永远不会被读到
/// （Grok `list_pane` 的 `viewport_height` 语义）。
#[test]
fn viewer_page_keys_step_by_the_viewers_own_content_height() {
    let mut model = TimelineModel::new();
    let body = (0..60)
        .map(|line| format!("body row {line:02}"))
        .collect::<Vec<_>>()
        .join("  \n");
    model.apply(&ev(1, "assistant_message", json!({ "content": body })));

    // Reader pages must tile the rendered body after the pinned header and keys.
    model.fullscreen_mut().viewport(80, 20);
    model
        .fullscreen_mut()
        .set_timeline_rect(Some(Rect::new(0, 0, 80, 20)));
    let (width, height) = model.fullscreen().viewer_content_size();
    model.fullscreen_mut().open_viewer();
    // The real run loop paints before it reads a key; build the same layout so
    // the page step is derived from the modal's visible body height.
    let visible_body = |model: &mut TimelineModel| -> Vec<usize> {
        model
            .fullscreen_mut()
            .viewer_lines(width, height)
            .iter()
            .filter_map(|line| {
                line.to_string()
                    .split_once("body row ")?
                    .1
                    .trim()
                    .parse()
                    .ok()
            })
            .collect()
    };
    let first = visible_body(&mut model);
    assert!(
        (2..20).contains(&first.len()),
        "{width}x{height}: {first:?}"
    );

    let page_down = KeyEvent::new(KeyCode::PageDown, KeyModifiers::empty());
    let page_up = KeyEvent::new(KeyCode::PageUp, KeyModifiers::empty());
    let scroll = |model: &TimelineModel| {
        model
            .fullscreen()
            .viewer()
            .expect("viewer stays open")
            .scroll()
    };

    let mut last = first;
    for page in 1..=3 {
        assert!(model.fullscreen_mut().handle_key(&page_down));
        let rows = visible_body(&mut model);
        assert_eq!(rows.len(), last.len());
        assert_eq!(
            rows[0],
            last[last.len() - 1] + 1,
            "page {page} starts at the next row"
        );
        assert_eq!(scroll(&model), page * last.len());
        last = rows;
    }
    assert!(model.fullscreen_mut().handle_key(&page_up));
    assert_eq!(
        scroll(&model),
        2 * last.len(),
        "PageUp steps back by one body page"
    );
}

#[test]
fn viewer_end_clamps_persistent_scroll_so_one_up_moves_immediately() {
    let mut model = TimelineModel::new();
    let body = (0..40)
        .map(|line| format!("viewer row {line:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    model.apply(&ev(1, "assistant_message", json!({ "content": body })));
    model.fullscreen_mut().open_viewer();

    assert!(
        model
            .fullscreen_mut()
            .handle_key(&KeyEvent::new(KeyCode::End, KeyModifiers::empty(),))
    );
    let bottom = model.fullscreen_mut().viewer_lines(24, 6);
    let bottom_scroll = model.fullscreen().viewer().unwrap().scroll();
    assert!(bottom_scroll > 0, "fixture must have a scrollable Viewer");

    assert!(
        model
            .fullscreen_mut()
            .handle_key(&KeyEvent::new(KeyCode::PageUp, KeyModifiers::empty(),))
    );
    let previous = model.fullscreen_mut().viewer_lines(24, 6);
    assert!(
        model.fullscreen().viewer().unwrap().scroll() < bottom_scroll,
        "PageUp after End must move the reader immediately"
    );
    assert_ne!(previous, bottom, "PageUp after End stayed visually inert");
}

/// Fullscreen shell node creation and lifecycle update (latest-wins by seq).
/// A shell execution with identity executionId creates a dedicated Shell node
/// (NOT a tool card) and updates in-place as lifecycle seq advances.
#[test]
fn fullscreen_shell_node_creates_and_updates_by_execution_id() {
    dsh_build_tui::set_status_frame_for_tests(0);
    let mut model = TimelineModel::new();
    // Default is Fullscreen mode.
    assert_eq!(model.screen_mode(), ScreenMode::Fullscreen);

    // Queued event — creates the Shell node.
    model.apply(&ev(
        1,
        "dsh-build/shell",
        json!({
            "version": 1,
            "executionId": "exec-1",
            "submissionId": "sub-1",
            "command": "ls -la",
            "cwd": "/tmp",
            "state": "queued",
            "seq": 1,
        }),
    ));

    // Exactly one Shell node exists.
    let fs = model.fullscreen();
    let shell_nodes: Vec<_> = fs
        .nodes()
        .iter()
        .filter(|n| n.kind == FullscreenNodeKind::Shell)
        .collect();
    assert_eq!(
        shell_nodes.len(),
        1,
        "Expected exactly one Shell node after queued event"
    );
    assert!(!shell_nodes[0].settled, "Queued node should not be settled");
    assert!(shell_nodes[0].collapsed, "Queued node should stay compact");
    assert_eq!(&*shell_nodes[0].title, "▷ 已排队 · ls -la");
    assert!(shell_nodes[0].body.contains("已排队"));
    assert!(shell_nodes[0].body.contains("工作目录: /tmp"));

    // Running event — updates the same node in-place (same id).
    model.apply(&ev(
        2,
        "dsh-build/shell",
        json!({
            "version": 1,
            "executionId": "exec-1",
            "submissionId": "sub-1",
            "command": "ls -la",
            "cwd": "/tmp",
            "state": "running",
            "seq": 2,
        }),
    ));
    let fs = model.fullscreen();
    let shell_nodes: Vec<_> = fs
        .nodes()
        .iter()
        .filter(|n| n.kind == FullscreenNodeKind::Shell)
        .collect();
    assert_eq!(
        shell_nodes.len(),
        1,
        "Still exactly one Shell node after running event"
    );
    assert!(
        !shell_nodes[0].settled,
        "Running node should not be settled"
    );
    assert_eq!(&*shell_nodes[0].title, "⋅ 运行中 · ls -la");
    assert!(shell_nodes[0].body.contains("运行中"));

    // Success terminal event — updates the same node, settles it.
    model.apply(&ev(
        3,
        "dsh-build/shell",
        json!({
            "version": 1,
            "executionId": "exec-1",
            "submissionId": "sub-1",
            "command": "ls -la",
            "cwd": "/tmp",
            "state": "success",
            "seq": 3,
            "stdout": "file1\nfile2",
            "exitCode": 0,
        }),
    ));
    let fs = model.fullscreen();
    let shell_nodes: Vec<_> = fs
        .nodes()
        .iter()
        .filter(|n| n.kind == FullscreenNodeKind::Shell)
        .collect();
    assert_eq!(
        shell_nodes.len(),
        1,
        "Still exactly one Shell node after success event"
    );
    assert!(shell_nodes[0].settled, "Success node should be settled");
    assert_eq!(
        shell_nodes[0].seq, 3,
        "the in-place Shell node must advance to the latest lifecycle seq so compaction shadowing targets the delivered event"
    );
    assert_eq!(&*shell_nodes[0].title, "ls -la");
    // R-fix (#4a-3)：行首 `$` 图标由渲染层注入，标题不再自带 `$ ` 前缀
    // （回归锚：fullscreen Shell 行不得出现「$ $ cmd」双前缀）。
    assert!(
        !shell_nodes[0].collapsed,
        "Settled Shell node must reveal state, metadata, and output"
    );
    assert!(!shell_nodes[0].failed, "Success node should not be failed");
    assert!(shell_nodes[0].body.contains("完成"));
    assert!(shell_nodes[0].body.contains("退出码: 0"));
    assert!(shell_nodes[0].body.contains("file1\nfile2"));
}

/// Fullscreen shell latest-wins — an older seq must NOT overwrite a
/// newer state. Out-of-order events are ignored (latest wins).
#[test]
fn fullscreen_shell_latest_wins_by_seq() {
    let mut model = TimelineModel::new();

    // seq 3 success first.
    model.apply(&ev(
        1,
        "dsh-build/shell",
        json!({
            "version": 1,
            "executionId": "exec-1",
            "submissionId": "sub-1",
            "command": "ls",
            "cwd": "/tmp",
            "state": "success",
            "seq": 3,
            "exitCode": 0,
        }),
    ));

    // seq 2 running — should NOT overwrite the success state.
    model.apply(&ev(
        2,
        "dsh-build/shell",
        json!({
            "version": 1,
            "executionId": "exec-1",
            "submissionId": "sub-1",
            "command": "ls",
            "cwd": "/tmp",
            "state": "running",
            "seq": 2,
        }),
    ));

    let fs = model.fullscreen();
    let shell_nodes: Vec<_> = fs
        .nodes()
        .iter()
        .filter(|n| n.kind == FullscreenNodeKind::Shell)
        .collect();
    assert_eq!(shell_nodes.len(), 1);
    assert!(
        shell_nodes[0].body.contains("完成"),
        "Older seq must not overwrite newer state"
    );
}

/// Fullscreen shell replay parity — replaying all lifecycle events from
/// scratch must produce the same final node state as a single live apply.
#[test]
fn fullscreen_shell_replay_parity() {
    let events: Vec<(u32, serde_json::Value)> = vec![
        (
            1,
            json!({
                "version": 1,
                "executionId": "exec-r",
                "submissionId": "sub-r",
                "command": "echo hello",
                "cwd": "/home",
                "state": "queued",
                "seq": 1,
            }),
        ),
        (
            2,
            json!({
                "version": 1,
                "executionId": "exec-r",
                "submissionId": "sub-r",
                "command": "echo hello",
                "cwd": "/home",
                "state": "running",
                "seq": 2,
            }),
        ),
        (
            3,
            json!({
                "version": 1,
                "executionId": "exec-r",
                "submissionId": "sub-r",
                "command": "echo hello",
                "cwd": "/home",
                "state": "success",
                "seq": 3,
                "stdout": "hello",
                "exitCode": 0,
            }),
        ),
    ];

    // Live apply.
    let mut live = TimelineModel::new();
    for (seq, payload) in &events {
        live.apply(&ev(*seq, "dsh-build/shell", payload.clone()));
    }
    let live_nodes: Vec<_> = live
        .fullscreen()
        .nodes()
        .iter()
        .filter(|n| n.kind == FullscreenNodeKind::Shell)
        .collect();
    assert_eq!(live_nodes.len(), 1);

    // Replay: fresh model, same events.
    let mut replay = TimelineModel::new();
    for (seq, payload) in &events {
        replay.apply(&ev(*seq, "dsh-build/shell", payload.clone()));
    }
    let replay_nodes: Vec<_> = replay
        .fullscreen()
        .nodes()
        .iter()
        .filter(|n| n.kind == FullscreenNodeKind::Shell)
        .collect();
    assert_eq!(replay_nodes.len(), 1);

    // Parity: same title, body, settled, failed.
    assert_eq!(live_nodes[0].title, replay_nodes[0].title);
    assert_eq!(live_nodes[0].body, replay_nodes[0].body);
    assert_eq!(live_nodes[0].settled, replay_nodes[0].settled);
    assert_eq!(live_nodes[0].failed, replay_nodes[0].failed);
}

/// Fullscreen shell — denied state settles as failed.
#[test]
fn fullscreen_shell_denied_settles_failed() {
    let mut model = TimelineModel::new();
    model.apply(&ev(
        1,
        "dsh-build/shell",
        json!({
            "version": 1,
            "executionId": "exec-d",
            "submissionId": "sub-d",
            "command": "rm -rf /",
            "cwd": "/",
            "state": "denied",
            "seq": 1,
            "errorMessage": "Sandbox policy denied",
        }),
    ));
    let fs = model.fullscreen();
    let shell_nodes: Vec<_> = fs
        .nodes()
        .iter()
        .filter(|n| n.kind == FullscreenNodeKind::Shell)
        .collect();
    assert_eq!(shell_nodes.len(), 1);
    assert!(shell_nodes[0].settled, "Denied node should be settled");
    assert!(shell_nodes[0].failed, "Denied node should be failed");
    assert!(shell_nodes[0].body.contains("已拒绝"));
    assert!(shell_nodes[0].body.contains("Sandbox policy denied"));
}

/// the persisted, non-waking Shell notice is folded into its dedicated
/// Shell node and never masquerades as a second human message in Fullscreen.
#[test]
fn fullscreen_shell_notice_suppresses_only_matching_user_message() {
    let mut model = TimelineModel::new();
    model.apply(&ev(
        1,
        "dsh-build/shell",
        json!({
            "version": 1,
            "executionId": "exec-notice",
            "submissionId": "sub-notice",
            "command": "printf token",
            "cwd": "/tmp",
            "state": "success",
            "seq": 1,
            "stdout": "token",
            "exitCode": 0,
            "noticeDelivery": "pending",
            "messageId": "message-notice",
        }),
    ));
    model.apply(&ev(
        2,
        "user_message",
        json!({ "id": "message-notice", "content": "Manual Shell result" }),
    ));
    assert_eq!(
        model
            .fullscreen()
            .nodes()
            .iter()
            .filter(|node| node.kind == FullscreenNodeKind::User)
            .count(),
        0,
        "matching plugin notice must not render as a human bubble"
    );

    model.apply(&ev(
        3,
        "user_message",
        json!({ "id": "message-human", "content": "real prompt" }),
    ));
    let users: Vec<_> = model
        .fullscreen()
        .nodes()
        .iter()
        .filter(|node| node.kind == FullscreenNodeKind::User)
        .collect();
    assert_eq!(users.len(), 1, "ordinary human prompt must remain visible");
    assert_eq!(&*users[0].body, "real prompt");
}

/// repair: a `Step` boundary is sourced only from `{turn, step}` — no body,
/// no presenter view, no raw payload. Verbose still lists it as a visible
/// anchor, but it must never become the selection or open an empty Viewer.
/// Fail-before: the Step row was selectable, so Tab/Enter opened a modal whose
/// only rows were the title and hint.
#[test]
fn bodyless_step_boundary_is_a_visible_anchor_not_an_empty_viewer() {
    let mut model = TimelineModel::new();
    model.apply(&ev(
        1,
        "step",
        json!({ "turn": 1, "step": 1, "boundary": "start" }),
    ));
    model.apply(&ev(
        2,
        "step",
        json!({ "turn": 1, "step": 1, "boundary": "end" }),
    ));
    model
        .fullscreen_mut()
        .set_display_items(&std::collections::HashMap::from([
            ("user".into(), true),
            ("assistant".into(), true),
            ("tools".into(), true),
            ("stepBoundary".into(), true),
            ("turnBoundary".into(), false),
        ]));
    let painted = model.fullscreen_mut().viewport(60, 10);
    let text = painted
        .rows
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        text.contains("step 1"),
        "Step boundary keeps the anchor row: {text}"
    );
    assert!(
        !text.contains("▸") && !text.contains("▾"),
        "a bodyless anchor must not advertise an expand action: {text}"
    );
    let step = model
        .fullscreen()
        .nodes()
        .iter()
        .find(|node| node.kind == FullscreenNodeKind::Step)
        .expect("step node");
    assert!(!step.foldable, "Step carries no foldable body");

    // Tab focuses Timeline. Up is a real selection walk: pre-fix it parked on
    // the trailing Step row, which is exactly the row Enter then inspected.
    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Tab)));
    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Up)));
    // Enter must never open a title-only modal for that structural row.
    let _ = model.fullscreen_mut().handle_key(&key(KeyCode::Enter));
    assert!(
        model.fullscreen().viewer().is_none(),
        "Enter on a bodyless Step boundary opened an empty Viewer"
    );
    assert!(
        model.fullscreen().selected_id().is_none_or(|id| model
            .fullscreen()
            .nodes()
            .iter()
            .find(|node| node.id == id)
            .is_none_or(|node| node.kind != FullscreenNodeKind::Step)),
        "structural Step rows must not own the selection"
    );
    // The anchor row is still painted after the failed action.
    let after = model.fullscreen_mut().viewport(60, 10);
    let after_text = after
        .rows
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        after_text.contains("step 1"),
        "anchor row stays visible: {after_text}"
    );
}


/// Real history above the card: follow pins the viewport to the bottom, so the
/// last projected card's header sits on the last row once the history fills
/// the screen.
fn f3_history(model: &mut TimelineModel, turns: u32) {
    for turn in 0..turns {
        model.apply(&ev(
            turn * 2 + 1,
            "user_message",
            json!({ "content": format!("question {turn}") }),
        ));
        model.apply(&ev(
            turn * 2 + 2,
            "assistant_message",
            json!({ "content": format!("answer {turn}") }),
        ));
    }
}

fn f3_terminal_tool(model: &mut TimelineModel, seq: u32, call_id: &str, output: &str) {
    model.apply(&ev(
        seq,
        "tool_call",
        json!({
            "name": "bash",
            "callId": call_id,
            "view": { "card": "terminal", "title": "long output" }
        }),
    ));
    model.apply(&ev(
        seq + 1,
        "tool_result",
        json!({
            "callId": call_id,
            "view": { "card": "terminal", "title": "long output", "output": output }
        }),
    ));
}

fn f3_long_output() -> String {
    (0..80)
        .map(|line| format!("line-{line:02}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// leave follow with the last projected card's header on the viewport's
/// last row — the "bottom visible card" the minimal-scroll rule is about.
fn f3_bottom_card_in_manual_reading(
    model: &mut TimelineModel,
    width: u16,
    height: u16,
) -> FullscreenViewport {
    model.fullscreen_mut().set_focus(FullscreenFocus::Timeline);
    model.fullscreen_mut().jump_end();
    let _ = model.fullscreen_mut().viewport(width, height);
    model.fullscreen_mut().move_selection(-1);
    let _ = model.fullscreen_mut().viewport(width, height);
    model.fullscreen_mut().move_selection(1);
    let tail = model.fullscreen_mut().viewport(width, height);
    model.fullscreen_mut().scroll_to_row(tail.scrollbar.top - 1);
    model.fullscreen_mut().move_selection(0);
    let before = model.fullscreen_mut().viewport(width, height);
    let selected = model
        .fullscreen()
        .selected_id()
        .expect("bottom card selection");
    assert!(!model.fullscreen().follow(), "fixture must leave follow");
    assert_eq!(
        before.row_node_ids.last().copied().flatten(),
        Some(selected),
        "fixture must put the card header on the last viewport row"
    );
    before
}

fn f3_assert_bottom_tool_expansion(width: u16, height: u16) {
    let mut model = TimelineModel::new();
    f3_history(&mut model, 12);
    f3_terminal_tool(&mut model, 25, "long", &f3_long_output());
    let before = f3_bottom_card_in_manual_reading(&mut model, width, height);
    let bottom = height as usize - 1;
    assert!(
        before.rows[bottom].to_string().contains("long output"),
        "{width}x{height} fixture header: {}",
        before.rows[bottom]
    );
    assert!(
        !before
            .rows
            .iter()
            .any(|row| row.to_string().contains("line-00")),
        "{width}x{height}: a collapsed card shows no output"
    );

    let selected = model.fullscreen().selected_id().expect("card selection");
    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Right)));
    let after = model.fullscreen_mut().viewport(width, height);
    assert_eq!(
        model.fullscreen().anchor().map(|anchor| anchor.node_id),
        Some(selected),
        "{width}x{height}: the expanded card keeps its own stable anchor"
    );
    assert!(
        after.rows[bottom].to_string().contains("line-00"),
        "{width}x{height}: the first real expanded content row must be visible: {}",
        after.rows[bottom]
    );
    assert!(
        after.rows[bottom - 1].to_string().contains("long output"),
        "{width}x{height}: the header stays visible above the first content row: {}",
        after.rows[bottom - 1]
    );
    assert_eq!(
        after.scrollbar.top,
        before.scrollbar.top + 1,
        "{width}x{height}: displacement must be the one row the first content row was below the edge"
    );
    assert!(
        !after
            .rows
            .iter()
            .any(|row| row.to_string().contains("line-01")),
        "{width}x{height}: minimal scroll shows exactly the first revealed row"
    );
    assert_eq!(
        after.scrollbar.total,
        before.scrollbar.total + 6,
        "{width}x{height}: the real terminal preview (2 + hint + 3) is laid out, not an estimate"
    );
}

#[test]
fn bottom_tool_expansion_scrolls_minimally_at_120x32() {
    f3_assert_bottom_tool_expansion(120, 32);
}

#[test]
fn bottom_tool_expansion_scrolls_minimally_at_80x24() {
    f3_assert_bottom_tool_expansion(80, 24);
}

#[test]
fn bottom_tool_expansion_scrolls_minimally_at_60x20() {
    f3_assert_bottom_tool_expansion(60, 20);
}

#[test]
fn expanding_an_already_visible_tool_preview_does_not_move() {
    let mut model = TimelineModel::new();
    f3_history(&mut model, 12);
    f3_terminal_tool(&mut model, 25, "visible", &f3_long_output());
    // A step boundary closes the streaming assistant identity. Without it the
    // trailing message would replace the previous history reply in place and
    // leave the tool card as the last projected node.
    model.apply(&ev(27, "step", json!({ "step": 2, "boundary": "start" })));
    model.apply(&ev(
        28,
        "assistant_message",
        json!({ "content": "after the card" }),
    ));
    model.fullscreen_mut().set_focus(FullscreenFocus::Timeline);
    model.fullscreen_mut().jump_end();
    let _ = model.fullscreen_mut().viewport(80, 24);
    model.fullscreen_mut().move_selection(-1);
    let before = model.fullscreen_mut().viewport(80, 24);
    let selected = model.fullscreen().selected_id().expect("card selection");
    let header_row = before
        .row_node_ids
        .iter()
        .position(|id| *id == Some(selected))
        .expect("card is on screen");
    assert!(
        header_row + 1 < 24,
        "fixture: the first content row slot is already on screen"
    );
    assert!(
        before.row_node_ids[header_row + 1].is_none()
            && before.row_node_ids[header_row + 2].is_some(),
        "fixture: a semantic gap separates the card and trailing node"
    );
    let top = before.scrollbar.top;

    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Right)));
    let after = model.fullscreen_mut().viewport(80, 24);
    assert_eq!(
        after.scrollbar.top, top,
        "an already visible first content row must not scroll"
    );
    assert!(
        after.rows[header_row].to_string().contains("long output"),
        "the header keeps its place: {}",
        after.rows[header_row]
    );
    assert!(
        after.rows[header_row + 1].to_string().contains("line-00"),
        "the preview fills the space below the header"
    );
}

#[test]
fn collapsing_the_expanded_bottom_tool_keeps_the_header_anchor() {
    let mut model = TimelineModel::new();
    f3_history(&mut model, 12);
    f3_terminal_tool(&mut model, 25, "long", &f3_long_output());
    let before = f3_bottom_card_in_manual_reading(&mut model, 80, 24);
    let selected = model.fullscreen().selected_id().expect("card selection");

    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Right)));
    let expanded = model.fullscreen_mut().viewport(80, 24);
    assert_eq!(expanded.scrollbar.top, before.scrollbar.top + 1);

    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Left)));
    let collapsed = model.fullscreen_mut().viewport(80, 24);
    assert_eq!(
        collapsed.scrollbar.top, expanded.scrollbar.top,
        "collapse keeps the header where the expansion left it"
    );
    assert_eq!(
        collapsed.scrollbar.total, before.scrollbar.total,
        "collapse returns to the exact collapsed height"
    );
    assert!(
        collapsed.rows[22].to_string().contains("long output"),
        "the header is still visible: {}",
        collapsed.rows[22]
    );
    assert_eq!(model.fullscreen().selected_id(), Some(selected));
    assert!(!model.fullscreen().follow());
}

#[test]
fn expanding_an_offscreen_tool_card_keeps_the_manual_reading_anchor() {
    let mut model = TimelineModel::new();
    f3_history(&mut model, 20);
    f3_terminal_tool(&mut model, 41, "long", &f3_long_output());
    let _before = f3_bottom_card_in_manual_reading(&mut model, 80, 24);
    let selected = model.fullscreen().selected_id().expect("card selection");

    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::PageUp)));
    let _ = model.fullscreen_mut().viewport(80, 24);
    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::PageUp)));
    let away = model.fullscreen_mut().viewport(80, 24);
    assert!(
        !away.row_node_ids.iter().flatten().any(|id| *id == selected),
        "fixture: the selected card is off screen"
    );
    assert!(
        away.scrollbar.top > 0,
        "fixture must scroll away from the top"
    );
    let top = away.scrollbar.top;

    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Right)));
    let after = model.fullscreen_mut().viewport(80, 24);
    assert_eq!(
        after.scrollbar.top, top,
        "an off-screen fold target must not move the viewport"
    );
    let node = model
        .fullscreen()
        .nodes()
        .iter()
        .find(|node| node.id == selected)
        .expect("tool node");
    assert!(!node.collapsed, "the off-screen card still expanded");
    assert!(
        !after
            .rows
            .iter()
            .any(|row| row.to_string().contains("line-00")),
        "no forced reveal for an off-screen target"
    );
}

#[test]
fn expanding_a_tool_without_output_adds_no_invented_preview_or_scroll() {
    let mut model = TimelineModel::new();
    f3_history(&mut model, 12);
    f3_terminal_tool(&mut model, 25, "empty", "");
    let before = f3_bottom_card_in_manual_reading(&mut model, 80, 24);
    let selected = model.fullscreen().selected_id().expect("card selection");
    let top = before.scrollbar.top;
    let total = before.scrollbar.total;

    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Right)));
    let after = model.fullscreen_mut().viewport(80, 24);
    let node = model
        .fullscreen()
        .nodes()
        .iter()
        .find(|node| node.id == selected)
        .expect("tool node");
    assert!(!node.collapsed, "the card expanded");
    assert_eq!(
        after.scrollbar.total, total,
        "honest absence: no body row is invented"
    );
    assert_eq!(after.scrollbar.top, top, "nothing new to reveal: no scroll");
    assert!(
        after.rows[23].to_string().contains("long output"),
        "the title stays on the bottom row: {}",
        after.rows[23]
    );
}

#[test]
fn expanding_a_bottom_tool_group_reveals_its_first_member_minimally() {
    let mut model = TimelineModel::new();
    f3_history(&mut model, 12);
    for (seq, id, card) in [(25, "r1", "read"), (27, "r2", "search")] {
        model.apply(&ev(
            seq,
            "tool_call",
            json!({ "name": id, "callId": id, "view": { "card": card, "title": id } }),
        ));
        model.apply(&ev(
            seq + 1,
            "tool_result",
            json!({ "callId": id, "isError": false, "view": { "card": card, "title": id, "output": "body" } }),
        ));
    }
    let before = f3_bottom_card_in_manual_reading(&mut model, 80, 24);
    assert!(
        before.rows[23]
            .to_string()
            .contains("读取 × 1   · 搜索 × 1"),
        "fixture group header: {}",
        before.rows[23]
    );
    let header = model
        .fullscreen()
        .selected_id()
        .expect("group header selection");
    let top = before.scrollbar.top;

    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Right)));
    let expanded = model.fullscreen_mut().viewport(80, 24);
    assert_eq!(
        model.fullscreen().anchor().map(|anchor| anchor.node_id),
        Some(header),
        "the group reveal keeps the header as the stable anchor"
    );
    assert_eq!(
        expanded.scrollbar.top,
        top + 1,
        "the first member row enters with exactly one row of displacement"
    );
    assert!(
        expanded.rows[23].to_string().contains("r1"),
        "the first member table row is visible: {}",
        expanded.rows[23]
    );
    assert!(
        expanded.rows[22]
            .to_string()
            .contains("读取 × 1   · 搜索 × 1"),
        "the group header stays visible: {}",
        expanded.rows[22]
    );

    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Left)));
    let collapsed = model.fullscreen_mut().viewport(80, 24);
    assert_eq!(
        collapsed.scrollbar.top, expanded.scrollbar.top,
        "collapsing the group keeps the header anchor"
    );
    assert!(
        collapsed.rows[22]
            .to_string()
            .contains("读取 × 1   · 搜索 × 1"),
        "the header is still visible after collapse: {}",
        collapsed.rows[22]
    );
}

#[test]
fn resizing_recomputes_the_minimal_reveal_from_the_new_layout() {
    let mut model = TimelineModel::new();
    f3_history(&mut model, 12);
    f3_terminal_tool(&mut model, 25, "long", &f3_long_output());

    let wide_before = f3_bottom_card_in_manual_reading(&mut model, 120, 32);
    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Right)));
    let wide = model.fullscreen_mut().viewport(120, 32);
    assert_eq!(
        wide.scrollbar.top,
        wide_before.scrollbar.top + 1,
        "the wide layout gets the same minimal reveal"
    );
    assert!(wide.rows[31].to_string().contains("line-00"));

    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Left)));
    let _ = model.fullscreen_mut().viewport(120, 32);

    // The same card after the layout shrank: wrapped rows and the viewport
    // height both changed, so the reveal must use the new actual geometry.
    let narrow_before = f3_bottom_card_in_manual_reading(&mut model, 60, 20);
    assert!(
        narrow_before.rows[19].to_string().contains("long output"),
        "fixture header after resize: {}",
        narrow_before.rows[19]
    );
    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Right)));
    let narrow = model.fullscreen_mut().viewport(60, 20);
    assert_eq!(
        narrow.scrollbar.top,
        narrow_before.scrollbar.top + 1,
        "the narrow layout reveals the first content row minimally"
    );
    assert!(narrow.rows[19].to_string().contains("line-00"));
    assert!(narrow.rows[18].to_string().contains("long output"));
}


/// Follow leaves one plain row below the header.
/// Expanding can fill that slot without displacing the header.
fn f3_bottom_card_under_follow(
    model: &mut TimelineModel,
    width: u16,
    height: u16,
) -> FullscreenViewport {
    model.fullscreen_mut().set_focus(FullscreenFocus::Timeline);
    model.fullscreen_mut().jump_end();
    let before = model.fullscreen_mut().viewport(width, height);
    assert!(
        model.fullscreen().follow(),
        "fixture: follow owns the bottom"
    );
    let selected = model
        .fullscreen()
        .selected_id()
        .expect("bottom card selection");
    assert_eq!(
        before.row_node_ids[height as usize - 2],
        Some(selected),
        "fixture: follow pins the header above the tail"
    );
    assert_eq!(before.row_node_ids.last(), Some(&None));
    before
}

fn f3_tall_search_tool(model: &mut TimelineModel, seq: u32) {
    model.apply(&ev(
        seq,
        "tool_call",
        json!({
            "name": "grep",
            "callId": "tall-search",
            "view": { "card": "search", "title": "search tall" }
        }),
    ));
    let body = (0..60)
        .map(|line| format!("line-{line:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    model.apply(&ev(
        seq + 1,
        "tool_result",
        json!({
            "callId": "tall-search",
            "view": {
                "card": "search",
                "title": "search tall",
                "output": body,
                "content": [{ "type": "text", "text": body }]
            }
        }),
    ));
}

fn f3_assert_follow_tall_search_expansion(width: u16, height: u16) {
    let mut model = TimelineModel::new();
    f3_history(&mut model, 12);
    f3_tall_search_tool(&mut model, 25);
    let before = f3_bottom_card_under_follow(&mut model, width, height);
    let bottom = height as usize - 1;
    assert!(
        before.rows[bottom - 1].to_string().contains("search tall"),
        "{width}x{height} fixture header: {}",
        before.rows[bottom - 1]
    );
    assert!(
        !before
            .rows
            .iter()
            .any(|row| row.to_string().contains("line-00")),
        "{width}x{height}: a collapsed card shows no result rows"
    );

    let selected = model.fullscreen().selected_id().expect("card selection");
    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Right)));
    let after = model.fullscreen_mut().viewport(width, height);
    assert!(
        !model.fullscreen().follow(),
        "{width}x{height}: the minimal reveal pauses follow instead of tail-jumping"
    );
    assert_eq!(
        model.fullscreen().anchor().map(|anchor| anchor.node_id),
        Some(selected),
        "{width}x{height}: the expanded card keeps its own stable anchor"
    );
    assert_eq!(
        after.scrollbar.top, before.scrollbar.top,
        "{width}x{height}: the first result fills the old tail row"
    );
    assert!(
        after.rows[bottom].to_string().contains("line-00"),
        "{width}x{height}: the first real expanded row must be visible: {}",
        after.rows[bottom]
    );
    assert!(
        after.rows[bottom - 1].to_string().contains("search tall"),
        "{width}x{height}: the header stays directly above the first content row: {}",
        after.rows[bottom - 1]
    );
    assert!(
        !after
            .rows
            .iter()
            .any(|row| row.to_string().contains("line-01")),
        "{width}x{height}: no scroll past the first revealed row"
    );
    assert_eq!(
        after.scrollbar.total,
        before.scrollbar.total + 60,
        "{width}x{height}: the search full body is laid out, not an estimate"
    );

    let anchor_after = model
        .fullscreen()
        .anchor()
        .map(|anchor| (anchor.node_id, anchor.row_offset, anchor.viewport_offset));
    let idle = model.fullscreen_mut().viewport(width, height);
    assert_eq!(
        idle.scrollbar.top, after.scrollbar.top,
        "{width}x{height}: an idle frame keeps the reveal"
    );
    assert_eq!(
        idle.scrollbar.total, after.scrollbar.total,
        "{width}x{height}: an idle frame keeps the exact expanded height"
    );
    assert_eq!(
        idle.rows
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
        after
            .rows
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
        "{width}x{height}: idle frames do not re-reveal or drift"
    );
    assert_eq!(
        model.fullscreen().anchor().map(|anchor| (
            anchor.node_id,
            anchor.row_offset,
            anchor.viewport_offset
        )),
        anchor_after,
        "{width}x{height}: the stable anchor survives idle frames"
    );
}

#[test]
fn followed_tall_search_expansion_reveals_minimally_at_120x32() {
    f3_assert_follow_tall_search_expansion(120, 32);
}

#[test]
fn followed_tall_search_expansion_reveals_minimally_at_80x24() {
    f3_assert_follow_tall_search_expansion(80, 24);
}

#[test]
fn followed_tall_search_expansion_reveals_minimally_at_60x20() {
    f3_assert_follow_tall_search_expansion(60, 20);
}

#[test]
fn followed_bounded_tool_preview_reveals_the_first_row_minimally() {
    let mut model = TimelineModel::new();
    f3_history(&mut model, 12);
    f3_terminal_tool(&mut model, 25, "long", &f3_long_output());
    let before = f3_bottom_card_under_follow(&mut model, 80, 24);
    assert!(
        before.rows[22].to_string().contains("long output"),
        "fixture header: {}",
        before.rows[22]
    );
    let selected = model.fullscreen().selected_id().expect("card selection");

    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Right)));
    let after = model.fullscreen_mut().viewport(80, 24);
    assert!(
        !model.fullscreen().follow(),
        "the bounded preview uses the same minimal reveal and pauses follow"
    );
    assert_eq!(
        model.fullscreen().anchor().map(|anchor| anchor.node_id),
        Some(selected)
    );
    assert_eq!(
        after.scrollbar.top, before.scrollbar.top,
        "the first preview fills the old tail row"
    );
    assert_eq!(
        after.scrollbar.total,
        before.scrollbar.total + 6,
        "the real terminal preview (2 + hint + 3) is laid out"
    );
    assert!(
        after.rows[23].to_string().contains("line-00"),
        "first real preview row: {}",
        after.rows[23]
    );
    assert!(
        after.rows[22].to_string().contains("long output"),
        "header stays above it: {}",
        after.rows[22]
    );
    assert!(
        !after
            .rows
            .iter()
            .any(|row| row.to_string().contains("line-01")),
        "no extra displacement"
    );
    let idle = model.fullscreen_mut().viewport(80, 24);
    assert_eq!(idle.scrollbar.top, after.scrollbar.top);
    assert_eq!(idle.scrollbar.total, after.scrollbar.total);
}

#[test]
fn followed_bottom_tool_group_reveals_its_first_member_minimally() {
    let mut model = TimelineModel::new();
    f3_history(&mut model, 12);
    for (seq, id, card) in [(25, "r1", "read"), (27, "r2", "search")] {
        model.apply(&ev(
            seq,
            "tool_call",
            json!({ "name": id, "callId": id, "view": { "card": card, "title": id } }),
        ));
        model.apply(&ev(
            seq + 1,
            "tool_result",
            json!({ "callId": id, "isError": false, "view": { "card": card, "title": id, "output": "body" } }),
        ));
    }
    let before = f3_bottom_card_under_follow(&mut model, 80, 24);
    assert!(
        before.rows[22]
            .to_string()
            .contains("读取 × 1   · 搜索 × 1"),
        "fixture group header: {}",
        before.rows[22]
    );
    let header = model
        .fullscreen()
        .selected_id()
        .expect("group header selection");
    let top = before.scrollbar.top;

    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Right)));
    let after = model.fullscreen_mut().viewport(80, 24);
    assert!(
        !model.fullscreen().follow(),
        "the group reveal pauses follow like the tool-card reveal"
    );
    assert_eq!(
        model.fullscreen().anchor().map(|anchor| anchor.node_id),
        Some(header),
        "the group reveal keeps the header as the stable anchor"
    );
    assert_eq!(
        after.scrollbar.top, top,
        "the first member fills the old tail row"
    );
    assert!(
        after.rows[23].to_string().contains("r1"),
        "the first member table row is visible: {}",
        after.rows[23]
    );
    assert!(
        after.rows[22].to_string().contains("读取 × 1   · 搜索 × 1"),
        "the group header stays visible: {}",
        after.rows[22]
    );
    let idle = model.fullscreen_mut().viewport(80, 24);
    assert_eq!(idle.scrollbar.top, after.scrollbar.top);
    assert_eq!(idle.scrollbar.total, after.scrollbar.total);
}

#[test]
fn followed_bodyless_tool_expansion_keeps_follow_and_does_not_scroll() {
    let mut model = TimelineModel::new();
    f3_history(&mut model, 12);
    f3_terminal_tool(&mut model, 25, "empty", "");
    let before = f3_bottom_card_under_follow(&mut model, 80, 24);
    let top = before.scrollbar.top;
    let total = before.scrollbar.total;

    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Right)));
    let after = model.fullscreen_mut().viewport(80, 24);
    assert!(
        model.fullscreen().follow(),
        "nothing was added: follow stays and no reading move is invented"
    );
    assert_eq!(after.scrollbar.top, top, "nothing new to reveal: no scroll");
    assert_eq!(
        after.scrollbar.total, total,
        "honest absence: no body row is invented"
    );
    assert!(after.rows[22].to_string().contains("long output"));
}

#[test]
fn followed_already_visible_tool_preview_expansion_does_not_scroll() {
    let mut model = TimelineModel::new();
    // A short session keeps blank rows below the followed tail, so the first
    // preview row is already inside the viewport before the expansion.
    f3_history(&mut model, 2);
    f3_terminal_tool(&mut model, 5, "short", &f3_long_output());
    model.fullscreen_mut().set_focus(FullscreenFocus::Timeline);
    model.fullscreen_mut().jump_end();
    let before = model.fullscreen_mut().viewport(80, 24);
    assert!(model.fullscreen().follow());
    let selected = model.fullscreen().selected_id().expect("card selection");
    let header_row = before
        .row_node_ids
        .iter()
        .position(|id| *id == Some(selected))
        .expect("card is on screen");
    assert!(
        header_row + 1 < 24,
        "fixture: the first content row slot is already on screen"
    );
    assert!(before.rows[header_row].to_string().contains("long output"));
    let top = before.scrollbar.top;
    let total = before.scrollbar.total;

    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Right)));
    let after = model.fullscreen_mut().viewport(80, 24);
    assert!(
        model.fullscreen().follow(),
        "an already visible first row leaves follow alone"
    );
    assert_eq!(after.scrollbar.top, top, "already visible: no scroll");
    assert_eq!(after.scrollbar.total, total + 6);
    assert!(after.rows[header_row].to_string().contains("long output"));
    assert!(
        after.rows[header_row + 1].to_string().contains("line-00"),
        "the preview fills the space below the header"
    );
}

#[test]
fn followed_repeated_expand_and_collapse_keep_the_revealed_anchor() {
    let mut model = TimelineModel::new();
    f3_history(&mut model, 12);
    f3_terminal_tool(&mut model, 25, "long", &f3_long_output());
    let before = f3_bottom_card_under_follow(&mut model, 80, 24);
    let selected = model.fullscreen().selected_id().expect("card selection");
    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Right)));
    let expanded = model.fullscreen_mut().viewport(80, 24);
    assert_eq!(expanded.scrollbar.top, before.scrollbar.top);
    let top = expanded.scrollbar.top;

    // A repeated expand adds nothing: no movement, no follow resume.
    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Right)));
    let repeated = model.fullscreen_mut().viewport(80, 24);
    assert!(!model.fullscreen().follow());
    assert_eq!(repeated.scrollbar.top, top);
    assert_eq!(repeated.scrollbar.total, expanded.scrollbar.total);
    assert!(repeated.rows[23].to_string().contains("line-00"));

    // Collapse keeps the header anchor the reveal established.
    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Left)));
    let collapsed = model.fullscreen_mut().viewport(80, 24);
    assert!(!model.fullscreen().follow());
    assert_eq!(collapsed.scrollbar.top, top);
    assert_eq!(collapsed.scrollbar.total, before.scrollbar.total);
    assert_eq!(
        model.fullscreen().anchor().map(|anchor| anchor.node_id),
        Some(selected)
    );
    assert!(collapsed.rows[22].to_string().contains("long output"));
}

#[test]
fn g_restores_the_followed_tail_after_a_follow_paused_reveal() {
    let mut model = TimelineModel::new();
    f3_history(&mut model, 12);
    f3_tall_search_tool(&mut model, 25);
    let before = f3_bottom_card_under_follow(&mut model, 80, 24);
    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Right)));
    let revealed = model.fullscreen_mut().viewport(80, 24);
    assert!(!model.fullscreen().follow());
    assert_eq!(revealed.scrollbar.top, before.scrollbar.top);

    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Char('G'))));
    let tail = model.fullscreen_mut().viewport(80, 24);
    assert!(
        model.fullscreen().follow(),
        "G restores follow through the existing jump_end mechanism"
    );
    assert!(
        model.fullscreen().anchor().is_none(),
        "jump_end drops the reading anchor"
    );
    assert_eq!(
        tail.scrollbar.top + 24,
        tail.scrollbar.total,
        "G pins the current tail"
    );
    assert!(
        tail.rows[22].to_string().contains("line-59"),
        "the restored tail shows the last real row: {}",
        tail.rows[22]
    );
}


fn f3_assert_short_follow_tall_search(width: u16, height: u16) {
    let mut model = TimelineModel::new();
    f3_history(&mut model, 2);
    f3_tall_search_tool(&mut model, 5);
    model.fullscreen_mut().set_focus(FullscreenFocus::Timeline);
    model.fullscreen_mut().jump_end();
    let before = model.fullscreen_mut().viewport(width, height);
    assert!(
        model.fullscreen().follow(),
        "{width}x{height} fixture: follow owns the short tail"
    );
    assert!(
        before.scrollbar.total < height as usize,
        "{width}x{height} fixture: short session total {}",
        before.scrollbar.total
    );
    let selected = model.fullscreen().selected_id().expect("card selection");
    let header_row = before
        .row_node_ids
        .iter()
        .position(|id| *id == Some(selected))
        .expect("the card is on screen");
    assert!(
        header_row + 1 < height as usize,
        "{width}x{height} fixture: the first new row slot is already on screen"
    );
    assert!(
        !before
            .rows
            .iter()
            .any(|row| row.to_string().contains("line-00")),
        "{width}x{height} fixture: a collapsed card shows no result rows"
    );
    let top = before.scrollbar.top;
    let total = before.scrollbar.total;

    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Right)));
    let after = model.fullscreen_mut().viewport(width, height);
    assert!(
        !model.fullscreen().follow(),
        "{width}x{height}: tail following would hide the first real row, so follow pauses"
    );
    assert_eq!(
        model.fullscreen().anchor().map(|anchor| anchor.node_id),
        Some(selected),
        "{width}x{height}: the reading position is anchored on the card"
    );
    assert_eq!(
        after.scrollbar.top, top,
        "{width}x{height}: no scroll is needed for an already-visible first row"
    );
    assert_eq!(
        after.scrollbar.total,
        total + 60,
        "{width}x{height}: the search full body is laid out"
    );
    assert!(
        after.rows[header_row].to_string().contains("search tall"),
        "{width}x{height}: the header stays where it was read: {}",
        after.rows[header_row]
    );
    assert!(
        after.rows[header_row + 1].to_string().contains("line-00"),
        "{width}x{height}: the first real expanded row stays visible: {}",
        after.rows[header_row + 1]
    );

    let anchor_after = model
        .fullscreen()
        .anchor()
        .map(|anchor| (anchor.node_id, anchor.row_offset, anchor.viewport_offset));
    let idle = model.fullscreen_mut().viewport(width, height);
    assert_eq!(
        idle.scrollbar.top, after.scrollbar.top,
        "{width}x{height}: an idle frame keeps the reading position"
    );
    assert_eq!(idle.scrollbar.total, after.scrollbar.total);
    assert!(
        idle.rows[header_row + 1].to_string().contains("line-00"),
        "{width}x{height}: idle frames keep the first real row visible"
    );
    assert_eq!(
        idle.rows
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
        after
            .rows
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
        "{width}x{height}: idle frames do not drift"
    );
    assert_eq!(
        model.fullscreen().anchor().map(|anchor| (
            anchor.node_id,
            anchor.row_offset,
            anchor.viewport_offset
        )),
        anchor_after
    );

    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Char('G'))));
    let tail = model.fullscreen_mut().viewport(width, height);
    assert!(
        model.fullscreen().follow(),
        "{width}x{height}: G restores follow through jump_end"
    );
    assert!(model.fullscreen().anchor().is_none());
    assert_eq!(
        tail.scrollbar.top,
        tail.scrollbar.total - height as usize,
        "{width}x{height}: G pins the current tail"
    );
    assert!(
        tail.rows[height as usize - 2]
            .to_string()
            .contains("line-59"),
        "{width}x{height}: the restored tail shows the last real row: {}",
        tail.rows[height as usize - 2]
    );
}

#[test]
fn short_followed_tall_search_keeps_first_row_at_120x32() {
    f3_assert_short_follow_tall_search(120, 32);
}

#[test]
fn short_followed_tall_search_keeps_first_row_at_80x24() {
    f3_assert_short_follow_tall_search(80, 24);
}

#[test]
fn short_followed_tall_search_keeps_first_row_at_60x20() {
    f3_assert_short_follow_tall_search(60, 20);
}


/// The same fixture shape at each height: a followed short session that the
/// real preview budget pushes across one screen. The turn count is found by
/// the invariant, so the assertion body stays single-sourced.
fn f3_assert_crossing_followed_preview_keeps_reading_frame(width: u16, height: u16) {
    let mut fixture = None;
    for turns in 2u32..=40 {
        let mut model = TimelineModel::new();
        f3_history(&mut model, turns - 1);
        model.apply(&ev(
            turns * 2 - 1,
            "user_message",
            json!({"content":"review\nthis"}),
        ));
        model.apply(&ev(
            turns * 2,
            "assistant_message",
            json!({"content":"checking"}),
        ));
        f3_terminal_tool(&mut model, turns * 2 + 1, "crossing", &f3_long_output());
        model.fullscreen_mut().set_focus(FullscreenFocus::Timeline);
        model.fullscreen_mut().jump_end();
        let before = model.fullscreen_mut().viewport(width, height);
        if before.scrollbar.total < height as usize && before.scrollbar.total + 6 > height as usize
        {
            fixture = Some((model, before, turns));
            break;
        }
    }
    let Some((mut model, before, turns)) = fixture else {
        panic!("{width}x{height}: no followed short-then-crossing session fixture");
    };
    assert!(
        model.fullscreen().follow(),
        "{width}x{height}: fixture follow ({turns} turns)"
    );
    assert_eq!(before.scrollbar.top, 0, "{width}x{height}: fixture top");
    let selected = model.fullscreen().selected_id().expect("card selection");
    let header_row = before
        .row_node_ids
        .iter()
        .position(|id| *id == Some(selected))
        .expect("the card is on screen");
    assert!(
        header_row + 1 < height as usize,
        "{width}x{height}: fixture: the first added row slot is already on screen ({turns} turns)"
    );
    assert!(
        !before
            .rows
            .iter()
            .any(|row| row.to_string().contains("line-00")),
        "{width}x{height}: fixture: a collapsed card shows no preview rows"
    );
    let top = before.scrollbar.top;
    let total = before.scrollbar.total;
    let before_header = before.rows[header_row].to_string();
    assert!(
        before_header.contains("long output"),
        "{width}x{height}: fixture card title: {before_header}"
    );

    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Right)));
    let after = model.fullscreen_mut().viewport(width, height);
    assert!(
        !model.fullscreen().follow(),
        "{width}x{height}: following would repin an already-visible first row, so follow pauses ({turns} turns)"
    );
    assert_eq!(
        model.fullscreen().anchor().map(|anchor| anchor.node_id),
        Some(selected),
        "{width}x{height}: the reading frame stays anchored on the card"
    );
    assert_eq!(
        after.scrollbar.top, top,
        "{width}x{height}: the first added row was already visible, so the frame must not move ({turns} turns)"
    );
    assert_eq!(
        after.scrollbar.total,
        total + 6,
        "{width}x{height}: the real terminal preview (2 + hint + 3) is laid out"
    );
    assert_eq!(
        after.row_node_ids[header_row],
        Some(selected),
        "{width}x{height}: the selected card keeps its physical row"
    );
    assert!(
        after.rows[header_row].to_string().contains("long output"),
        "{width}x{height}: the user-facing title stays unchanged (only the disclosure glyph may change): {}",
        after.rows[header_row]
    );
    assert!(
        after.rows[header_row + 1].to_string().contains("line-00"),
        "{width}x{height}: the first real preview row stays directly below the header: {}",
        after.rows[header_row + 1]
    );

    let anchor_after = model
        .fullscreen()
        .anchor()
        .map(|anchor| (anchor.node_id, anchor.row_offset, anchor.viewport_offset));
    let idle = model.fullscreen_mut().viewport(width, height);
    assert_eq!(
        idle.scrollbar.top, after.scrollbar.top,
        "{width}x{height}: an idle frame keeps the zero-move frame"
    );
    assert_eq!(idle.scrollbar.total, after.scrollbar.total);
    assert_eq!(
        idle.rows
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
        after
            .rows
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
        "{width}x{height}: idle frames do not drift"
    );
    assert_eq!(
        model.fullscreen().anchor().map(|anchor| (
            anchor.node_id,
            anchor.row_offset,
            anchor.viewport_offset
        )),
        anchor_after
    );

    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Char('G'))));
    let tail = model.fullscreen_mut().viewport(width, height);
    assert!(
        model.fullscreen().follow(),
        "{width}x{height}: G restores follow through jump_end"
    );
    assert!(model.fullscreen().anchor().is_none());
    assert_eq!(
        tail.scrollbar.top,
        tail.scrollbar.total - height as usize,
        "{width}x{height}: G pins the expanded tail"
    );
    let last_real = tail
        .rows
        .iter()
        .rev()
        .map(ToString::to_string)
        .find(|row| !row.trim().is_empty())
        .expect("the tail has rows");
    assert!(
        last_real.contains("line-79"),
        "{width}x{height}: the restored tail shows the last real preview row: {last_real}"
    );
}

#[test]
fn crossing_followed_preview_keeps_the_reading_frame_at_120x32() {
    f3_assert_crossing_followed_preview_keeps_reading_frame(120, 32);
}

#[test]
fn crossing_followed_preview_keeps_the_reading_frame_at_80x24() {
    f3_assert_crossing_followed_preview_keeps_reading_frame(80, 24);
}

#[test]
fn crossing_followed_preview_keeps_the_reading_frame_at_60x20() {
    f3_assert_crossing_followed_preview_keeps_reading_frame(60, 20);
}

#[test]
fn multicolumn_table_recovers_after_extreme_narrow_resize() {
    let markdown = "| A | B | C | D | E |\n|---|---|---|---|---|\n| 1 | 2 | 3 | 4 | 5 |\n";
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "assistant_message", json!({ "content": markdown })));
    let wide = model
        .fullscreen_mut()
        .viewport(40, 100)
        .rows
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        wide.contains("│ A │ B │ C │ D │ E │") && wide.contains("│ 1 │ 2 │ 3 │ 4 │ 5 │"),
        "wide table: {wide}"
    );
    let narrow = model.fullscreen_mut().viewport(8, 100);
    let narrow_text = narrow
        .rows
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        narrow
            .rows
            .iter()
            .all(|line| UnicodeWidthStr::width(line.to_string().as_str()) <= 8),
        "narrow rows must fit: {narrow_text}"
    );
    assert!(
        !narrow_text.contains('┌') && !narrow_text.contains('│'),
        "an impossible grid must fall back to literal source, not broken borders: {narrow_text}"
    );
    let restored = model
        .fullscreen_mut()
        .viewport(40, 100)
        .rows
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        restored.contains("│ A │ B │ C │ D │ E │") && restored.contains("│ 1 │ 2 │ 3 │ 4 │ 5 │"),
        "resized table: {restored}"
    );
    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().open_viewer();
    let narrow_viewer = model.fullscreen_mut().viewer_lines(10, 100);
    let narrow_viewer_text = narrow_viewer
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        narrow_viewer
            .iter()
            .all(|line| UnicodeWidthStr::width(line.to_string().as_str()) <= 10),
        "narrow viewer rows must fit: {narrow_viewer_text}"
    );
    assert!(
        !narrow_viewer_text.contains('┌') && !narrow_viewer_text.contains('│'),
        "narrow Viewer must show literal source, not broken borders: {narrow_viewer_text}"
    );
    let restored_viewer = model
        .fullscreen_mut()
        .viewer_lines(42, 100)
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        restored_viewer.contains("| A | B | C | D | E |")
            && restored_viewer.contains("| 1 | 2 | 3 | 4 | 5 |"),
        "resized reader table keeps source bytes: {restored_viewer}"
    );
}

/// Builds a wide GFM table with `columns` one-grapheme header/body cells.
fn multi_column_markdown(columns: usize) -> String {
    let headers = (1..=columns)
        .map(|column| format!("C{column}"))
        .collect::<Vec<_>>()
        .join(" | ");
    let delimiters = (1..=columns).map(|_| "---").collect::<Vec<_>>().join("|");
    let values = (1..=columns)
        .map(|column| column.to_string())
        .collect::<Vec<_>>()
        .join(" | ");
    format!("| {headers} |\n|{delimiters}|\n| {values} |\n")
}

#[test]
fn extreme_narrow_multicolumn_table_does_not_show_broken_grid_fragments() {
    let markdown = "| A | B | C | D | E |\n|---|---|---|---|---|\n| 1 | 2 | 3 | 4 | 5 |\n";
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "assistant_message", json!({ "content": markdown })));

    // The 5-column grid needs 3*5+1 borders/padding plus one grapheme per
    // column = 21 content columns; 8 and 10 cannot hold it.
    for width in [8u16, 10] {
        let rows = model.fullscreen_mut().viewport(width, 100).rows;
        let text = rows
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            rows.iter()
                .all(|line| UnicodeWidthStr::width(line.to_string().as_str()) <= width as usize),
            "{width}: rows must fit: {text}"
        );
        assert!(
            !text.contains('┌') && !text.contains('│'),
            "{width}: impossible grid must degrade to literal source: {text}"
        );
        for token in ["A", "B", "C", "D", "E", "1", "2", "3", "4", "5"] {
            assert!(text.contains(token), "{width}: cell {token} lost: {text}");
        }
    }

    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().open_viewer();
    let rows = model.fullscreen_mut().viewer_lines(10, 100);
    let text = rows
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        rows.iter()
            .all(|line| UnicodeWidthStr::width(line.to_string().as_str()) <= 10),
        "viewer rows must fit: {text}"
    );
    assert!(
        !text.contains('┌') && !text.contains('│'),
        "viewer must not show a broken grid: {text}"
    );
    let copied = model
        .copy_viewer_selected_block()
        .and_then(|action| action.text)
        .expect("the table block should be copyable");
    assert!(
        copied.contains("| A | B | C | D | E |"),
        "copy must carry the full original table row: {copied}"
    );
    assert!(
        !copied.contains('┌') && !copied.contains('│'),
        "copy must not carry fabricated borders: {copied}"
    );
}

#[test]
fn adjacent_and_indented_tables_degrade_then_restore_on_resize() {
    let table = "| A | B | C | D | E |\n|---|---|---|---|---|\n| 1 | 2 | 3 | 4 | 5 |\n";
    let indented = |spaces: usize| {
        let prefix = " ".repeat(spaces);
        table
            .lines()
            .map(|line| format!("{prefix}{line}\n"))
            .collect::<String>()
    };
    let cases = [
        format!("text before\n{table}"),
        format!("## Heading\n{table}"),
        indented(1),
        indented(2),
        indented(3),
    ];

    for (case, markdown) in cases.iter().enumerate() {
        let mut model = TimelineModel::new();
        model.apply(&ev(1, "assistant_message", json!({ "content": markdown })));
        // Final assistant reply reserves 2 cols for `✦ ` in addition to the
        // scrollbar/focus gutters (5 cols total), so 11 viewport cols gives 6
        // markdown content cols.
        let narrow = model.fullscreen_mut().viewport(11, 100);
        let narrow_text = narrow
            .rows
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            narrow
                .rows
                .iter()
                .all(|line| UnicodeWidthStr::width(line.to_string().as_str()) <= 10),
            "case {case}: rows must fit the narrow width: {narrow_text}"
        );
        assert!(
            !narrow_text.contains('┌') && !narrow_text.contains('│'),
            "case {case}: an impossible adjacent/indented grid must degrade, \
             not show broken borders: {narrow_text}"
        );
        assert!(
            narrow_text.contains("| A |") && narrow_text.contains("| 1 |"),
            "case {case}: the literal table source must survive: {narrow_text}"
        );

        let wide_text = model
            .fullscreen_mut()
            .viewport(40, 100)
            .rows
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            wide_text.contains("│ A │ B │ C │ D │ E │")
                && wide_text.contains("│ 1 │ 2 │ 3 │ 4 │ 5 │"),
            "case {case}: the real grid must return when the width can hold it: {wide_text}"
        );

        if case == 0 {
            // Copy follows the visible literal fallback; it must carry the
            // original row, not wrapped fragments or fabricated borders.
            model.fullscreen_mut().viewport(11, 100);
            model.fullscreen_mut().jump_end();
            model.fullscreen_mut().open_viewer();
            model.fullscreen_mut().viewer_lines(8, 100);
            assert!(
                model
                    .fullscreen_mut()
                    .handle_key(&KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)),
                "select the table block"
            );
            let copied = model
                .copy_viewer_selected_block()
                .and_then(|action| action.text)
                .expect("the table block is copyable");
            assert!(
                copied.contains("| A | B | C | D | E |")
                    && copied.contains("| 1 | 2 | 3 | 4 | 5 |"),
                "copy must carry the full original table rows: {copied}"
            );
            assert!(
                !copied.contains('┌') && !copied.contains('│'),
                "copy must not carry grid fragments: {copied}"
            );
        }
    }
}

#[test]
fn container_narrow_tables_degrade_instead_of_slicing_the_grid() {
    let table = "| A | B | C | D | E |\n|---|---|---|---|---|\n| 1 | 2 | 3 | 4 | 5 |\n";
    let quoted = table
        .lines()
        .map(|line| format!("> {line}\n"))
        .collect::<String>();
    let listed = format!(
        "- item\n\n{}\n",
        table
            .lines()
            .map(|line| format!("    {line}\n"))
            .collect::<String>()
    );

    for (case, markdown) in [("blockquote", quoted), ("list", listed)] {
        let mut model = TimelineModel::new();
        model.apply(&ev(
            1,
            "assistant_message",
            json!({ "content": markdown.clone() }),
        ));
        let narrow = model.fullscreen_mut().viewport(11, 100);
        let narrow_text = narrow
            .rows
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            narrow
                .rows
                .iter()
                .all(|line| UnicodeWidthStr::width(line.to_string().as_str()) <= 10),
            "{case}: rows must fit the narrow width: {narrow_text}"
        );
        assert!(
            !narrow_text.contains('┌') && !narrow_text.contains("│ A │ B │"),
            "{case}: an impossible container table must degrade, not slice the grid: {narrow_text}"
        );
        assert!(
            narrow_text.contains("| A") && narrow_text.contains("| 1"),
            "{case}: the literal table source must survive: {narrow_text}"
        );

        let wide_text = model
            .fullscreen_mut()
            .viewport(80, 100)
            .rows
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            wide_text.contains("│ A │ B │ C │ D │ E │")
                && wide_text.contains("│ 1 │ 2 │ 3 │ 4 │ 5 │"),
            "{case}: the real grid must return when the width can hold it: {wide_text}"
        );

        model.fullscreen_mut().viewport(11, 100);
        model.fullscreen_mut().jump_end();
        model.fullscreen_mut().open_viewer();
        model.fullscreen_mut().viewer_lines(10, 100);
        let mut copied = None;
        for _ in 0..12 {
            let candidate = model
                .copy_viewer_selected_block()
                .and_then(|action| action.text);
            if candidate
                .as_deref()
                .is_some_and(|text| text.contains("| A | B | C | D | E |"))
            {
                copied = candidate;
                break;
            }
            assert!(
                model
                    .fullscreen_mut()
                    .handle_key(&KeyEvent::new(KeyCode::Down, KeyModifiers::NONE))
            );
        }
        let copied = copied.expect("the table block is copyable");
        assert!(
            copied.contains("| A | B | C | D | E |") && copied.contains("| 1 | 2 | 3 | 4 | 5 |"),
            "{case}: copy must carry the full original table rows: {copied}"
        );
        assert!(
            !copied.contains('┌'),
            "{case}: copy must not carry fabricated borders: {copied}"
        );
    }
}

#[test]
fn table_fallback_boundary_matches_the_real_grid_minimum() {
    let markdown = "| A | B | C | D | E |\n|---|---|---|---|---|\n| 1 | 2 | 3 | 4 | 5 |\n";
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "assistant_message", json!({ "content": markdown })));

    // The 5-column grid needs 21 content columns. Fullscreen reserves 2 cols
    // for scrollbar + pre-scrollbar gutter, 1 col for the focus gutter, and
    // 2 cols for the final assistant `✦ ` hanging indent (5 cols total), so
    // 25 total gives 20 content cols (degrades) and 26 gives 21 (first width
    // that can hold the grid).
    let too_narrow = model
        .fullscreen_mut()
        .viewport(25, 100)
        .rows
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !too_narrow.contains('┌') && !too_narrow.contains('│'),
        "25 columns must degrade, not slice the grid: {too_narrow}"
    );
    let fits = model
        .fullscreen_mut()
        .viewport(26, 100)
        .rows
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        fits.contains("│ A │ B │ C │ D │ E │"),
        "26 columns can hold the grid and must keep it: {fits}"
    );
}

#[test]
fn eight_and_ten_column_tables_degrade_then_restore_on_resize() {
    for (columns, narrow, wide) in [(8usize, 30u16, 80u16), (10, 40, 120)] {
        let markdown = multi_column_markdown(columns);
        let mut model = TimelineModel::new();
        model.apply(&ev(
            1,
            "assistant_message",
            json!({ "content": markdown.clone() }),
        ));

        let rows = model.fullscreen_mut().viewport(narrow, 200).rows;
        let text = rows
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            rows.iter()
                .all(|line| UnicodeWidthStr::width(line.to_string().as_str()) <= narrow as usize),
            "{columns} columns at {narrow}: rows must fit: {text}"
        );
        assert!(
            !text.contains('┌') && !text.contains('│'),
            "{columns} columns at {narrow}: must not show broken grid fragments: {text}"
        );
        assert!(
            text.contains("C1") && text.contains(&format!("C{columns}")),
            "{columns} columns at {narrow}: header text lost: {text}"
        );

        let restored = model
            .fullscreen_mut()
            .viewport(wide, 200)
            .rows
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            restored.contains('┌')
                && restored.contains(&format!("│ C{columns} │"))
                && restored.contains("│ 1 "),
            "{columns} columns at {wide}: the real grid must return: {restored}"
        );

        // Viewer follows the same geometry and copy stays the visible text.
        model.fullscreen_mut().jump_end();
        model.fullscreen_mut().open_viewer();
        let viewer_rows = model.fullscreen_mut().viewer_lines(narrow as usize, 400);
        let viewer_text = viewer_rows
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            viewer_rows.iter().all(|line| {
                UnicodeWidthStr::width(line.to_string().as_str()) <= narrow as usize
            }),
            "{columns} columns viewer at {narrow}: rows must fit: {viewer_text}"
        );
        assert!(
            !viewer_text.contains('┌') && !viewer_text.contains('│'),
            "{columns} columns viewer at {narrow}: must not show broken grid fragments: {viewer_text}"
        );
        let restored_viewer = model
            .fullscreen_mut()
            .viewer_lines(wide as usize, 400)
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            restored_viewer.contains("| C1") && restored_viewer.contains(&format!("C{columns}")),
            "{columns} columns reader keeps the table source: {restored_viewer}"
        );
    }
}

#[test]
fn long_user_prompt_starts_collapsed_with_three_content_rows_and_ellipsis() {
    let mut model = TimelineModel::new();
    let body = [
        "line one",
        "line two",
        "line three",
        "line four",
        "line five",
    ]
    .join("\n");
    model.apply(&ev(1, "user_message", json!({ "content": body })));
    let id = model.fullscreen().nodes()[0].id;
    let collapsed = model.fullscreen_mut().viewport(60, 20);
    let node = model
        .fullscreen()
        .nodes()
        .iter()
        .find(|node| node.id == id)
        .expect("user node");
    assert!(node.foldable, "a five-line prompt is foldable");
    assert!(node.collapsed, "Grok default for a foldable prompt");
    assert_eq!(
        collapsed.scrollbar.total, 6,
        "vpad + 3 content + vpad + tail"
    );
    assert_eq!(collapsed.rows[0].to_string().trim(), "");
    assert!(collapsed.rows[1].to_string().contains("line one"));
    assert!(collapsed.rows[2].to_string().contains("line two"));
    assert!(collapsed.rows[3].to_string().contains("line three"));
    assert!(
        collapsed.rows[3].to_string().trim_end().ends_with('…'),
        "the third content row advertises hidden content: {}",
        collapsed.rows[3]
    );
    assert_eq!(collapsed.rows[4].to_string().trim(), "");
    assert!(
        !collapsed
            .rows
            .iter()
            .any(|row| row.to_string().contains("line four")),
        "collapsed rows never paint the hidden tail"
    );

    // Existing fold gesture: the followed selection sits on the new prompt.
    assert_eq!(model.fullscreen().selected_id(), Some(id));
    model.fullscreen_mut().toggle_selected_fold();
    let expanded = model.fullscreen_mut().viewport(60, 20);
    let node = model
        .fullscreen()
        .nodes()
        .iter()
        .find(|node| node.id == id)
        .expect("user node");
    assert!(!node.collapsed);
    assert!(
        expanded
            .rows
            .iter()
            .any(|row| row.to_string().contains("line five")),
        "expanding restores the full prompt"
    );
    assert!(expanded.scrollbar.total > collapsed.scrollbar.total);
}

#[test]
fn short_user_prompt_starts_expanded_and_pins_once_scrolled_past() {
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "user_message", json!({ "content": "short prompt" })));
    let id = model.fullscreen().nodes()[0].id;
    for seq in 2..24 {
        model.apply(&ev(
            seq,
            "workspace_changes",
            json!({ "title": format!("filler {seq}") }),
        ));
    }
    model.fullscreen_mut().scroll_to_row(0);
    let viewport = model.fullscreen_mut().viewport(80, 20);
    let node = model
        .fullscreen()
        .nodes()
        .iter()
        .find(|node| node.id == id)
        .expect("user node");
    assert!(!node.foldable);
    assert!(!node.collapsed);
    assert!(viewport.rows[1].to_string().contains("short prompt"));

    model.fullscreen_mut().scroll_to_row(2);
    let pinned = model.fullscreen_mut().viewport(80, 20);
    assert_eq!(pinned.row_node_ids[0], Some(id));
    assert!(pinned.rows[0].to_string().contains("short prompt"));
    assert!(
        !pinned.rows[0].to_string().trim().is_empty(),
        "the one-line strip is the message itself, never a vpad"
    );
}

/// A long prompt followed by one-row filler messages and a second long prompt.
fn sticky_story() -> (TimelineModel, u64, u64) {
    let mut model = TimelineModel::new();
    let first = "A".repeat(400);
    let second = "B".repeat(400);
    model.apply(&ev(1, "user_message", json!({ "content": first })));
    for seq in 2..32 {
        model.apply(&ev(
            seq,
            "workspace_changes",
            json!({ "title": format!("filler {seq}") }),
        ));
    }
    model.apply(&ev(40, "user_message", json!({ "content": second })));
    for seq in 41..71 {
        model.apply(&ev(
            seq,
            "workspace_changes",
            json!({ "title": format!("tail {seq}") }),
        ));
    }
    let nodes = model.fullscreen().nodes();
    let first_id = nodes[0].id;
    let second_id = nodes
        .iter()
        .find(|node| node.body.starts_with('B'))
        .map(|node| node.id)
        .expect("second prompt node");
    (model, first_id, second_id)
}

/// Row where a prompt's inline block starts (its first node id owns row 0).
fn prompt_start_row(model: &mut TimelineModel, id: u64) -> usize {
    let total = model.fullscreen_mut().viewport(60, 20).scrollbar.total;
    for row in 0..total {
        model.fullscreen_mut().scroll_to_row(row);
        if model.fullscreen_mut().viewport(60, 20).row_node_ids[0] == Some(id) {
            return row;
        }
    }
    panic!("prompt start row is reachable");
}

#[test]
fn sticky_prompt_narrows_to_one_original_line_and_restores_the_inline_block() {
    let (mut model, first_id, second_id) = sticky_story();
    model.fullscreen_mut().scroll_to_row(0);
    let viewport_start = model.fullscreen_mut().viewport(60, 20);
    assert_eq!(
        viewport_start.rows[0].to_string().trim(),
        "",
        "inline block keeps its leading vpad"
    );
    assert!(viewport_start.rows[1].to_string().contains("AAAA"));
    assert!(viewport_start.rows[3].to_string().trim_end().ends_with('…'));

    // One row scrolled past: the strip holds the first two content rows.
    model.fullscreen_mut().scroll_to_row(1);
    let intermediate = model.fullscreen_mut().viewport(60, 20);
    assert_eq!(intermediate.row_node_ids[0], Some(first_id));
    assert!(
        intermediate.rows[0].to_string().contains('┃')
            && intermediate.rows[0].to_string().contains("AAAA")
            && !intermediate.rows[0].to_string().trim_end().ends_with('…'),
        "first narrowing strip row carries the user block bar and body: {}",
        intermediate.rows[0]
    );
    assert!(
        intermediate.rows[1].to_string().contains("AAAA")
            && !intermediate.rows[1].to_string().trim_end().ends_with('…'),
        "the second content row is still the narrowing strip: {}",
        intermediate.rows[1]
    );
    assert!(
        intermediate.rows[2].to_string().trim_end().ends_with('…'),
        "the row below the strip is the inline tail, not a blank separator"
    );

    // Further past: exactly the first displayable line remains, with no vpad
    // and no extra sticky gap below it.
    model.fullscreen_mut().scroll_to_row(2);
    let pinned = model.fullscreen_mut().viewport(60, 20);
    assert_eq!(pinned.row_node_ids[0], Some(first_id));
    assert!(
        pinned.rows[0].to_string().contains('┃') && pinned.rows[0].to_string().contains("AAAA"),
        "the pinned line is the prompt's first displayable line"
    );
    assert!(
        pinned.rows[1].to_string().trim_end().ends_with('…'),
        "only one strip row: the next row is the scrolled inline tail: {}",
        pinned.rows[1]
    );
    assert_eq!(
        pinned.rows[2].to_string().trim(),
        "",
        "the block's bottom vpad stays part of the scrolled history"
    );

    model.fullscreen_mut().scroll_to_row(3);
    let one_line = model.fullscreen_mut().viewport(60, 20);
    assert_eq!(one_line.row_node_ids[0], Some(first_id));
    assert!(one_line.rows[0].to_string().contains("AAAA"));
    assert_eq!(
        one_line.rows[1].to_string().trim(),
        "",
        "no sticky separator row follows the one-line strip"
    );
    assert!(
        one_line.rows[2].to_string().trim().is_empty()
            && !one_line.rows[3].to_string().trim().is_empty(),
        "one role gap follows the prompt padding before history"
    );

    // Back at the original position the normal inline block is restored.
    model.fullscreen_mut().scroll_to_row(0);
    let restored = model.fullscreen_mut().viewport(60, 20);
    assert_eq!(restored.rows[0].to_string().trim(), "");
    assert!(restored.rows[1].to_string().contains("AAAA"));
    assert!(
        restored.rows[3].to_string().trim_end().ends_with('…'),
        "the historical collapsed shape is restored"
    );
    let node = model
        .fullscreen()
        .nodes()
        .iter()
        .find(|node| node.id == first_id)
        .expect("first prompt");
    assert!(node.collapsed, "narrowing never changes the fold state");

    // Handoff: the next prompt pushes the outgoing one-line strip.
    let second_y = prompt_start_row(&mut model, second_id);
    model.fullscreen_mut().scroll_to_row(second_y - 1);
    let pushed = model.fullscreen_mut().viewport(60, 20);
    assert_eq!(pushed.row_node_ids[0], Some(first_id));
    assert!(pushed.rows[0].to_string().contains("AAAA"));
    assert_eq!(pushed.row_node_ids[1], Some(second_id));
    assert!(
        pushed.rows[2].to_string().contains("BBBB"),
        "the next prompt stays inline right below the strip"
    );

    model.fullscreen_mut().scroll_to_row(second_y);
    let handed_off = model.fullscreen_mut().viewport(60, 20);
    assert_eq!(handed_off.row_node_ids[0], Some(second_id));
    assert!(handed_off.rows[1].to_string().contains("BBBB"));
}

#[test]
fn expanded_prompt_pins_and_restores_its_expanded_height() {
    let mut model = TimelineModel::new();
    let body = (1..=8)
        .map(|line| format!("expanded line {line}"))
        .collect::<Vec<_>>()
        .join("\n");
    model.apply(&ev(1, "user_message", json!({ "content": body })));
    let id = model.fullscreen().nodes()[0].id;
    // A foldable prompt starts collapsed; expand it through the existing fold
    // gesture while it is the followed tail, then add history below it.
    model.fullscreen_mut().viewport(60, 20);
    assert_eq!(model.fullscreen().selected_id(), Some(id));
    model.fullscreen_mut().toggle_selected_fold();
    for seq in 2..34 {
        model.apply(&ev(
            seq,
            "workspace_changes",
            json!({ "title": format!("filler {seq}") }),
        ));
    }
    model.fullscreen_mut().scroll_to_row(0);
    let expanded = model.fullscreen_mut().viewport(60, 20);
    assert_eq!(
        expanded
            .rows
            .iter()
            .filter(|row| row.to_string().contains("expanded line"))
            .count(),
        8,
        "the expanded inline block paints every line"
    );

    model.fullscreen_mut().scroll_to_row(1);
    let thick = model.fullscreen_mut().viewport(60, 20);
    assert_eq!(thick.row_node_ids[0], Some(id));
    assert!(thick.rows[0].to_string().contains("expanded line 1"));
    assert!(
        !thick.rows[0].to_string().trim().is_empty(),
        "an expanded prompt pins too, unlike Grok's expanded exemption"
    );

    // Scroll past the whole expanded block: one original line remains.
    model.fullscreen_mut().scroll_to_row(8);
    let one_line = model.fullscreen_mut().viewport(60, 20);
    assert_eq!(one_line.row_node_ids[0], Some(id));
    assert!(one_line.rows[0].to_string().contains("expanded line 1"));
    assert_eq!(
        one_line.rows[1].to_string().trim(),
        "",
        "no extra sticky separator row"
    );

    model.fullscreen_mut().scroll_to_row(0);
    let restored = model.fullscreen_mut().viewport(60, 20);
    assert_eq!(
        restored
            .rows
            .iter()
            .filter(|row| row.to_string().contains("expanded line"))
            .count(),
        8,
        "returning to the original position restores the expanded height"
    );
    let node = model
        .fullscreen()
        .nodes()
        .iter()
        .find(|node| node.id == id)
        .expect("user node");
    assert!(
        !node.collapsed,
        "the fold state never changed during scrolling"
    );
}

#[test]
fn single_click_on_the_sticky_line_jumps_to_the_stable_message_identity() {
    let repeated = format!("SAME PROMPT TEXT {}", "repeat ".repeat(30));
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "user_message", json!({ "content": repeated })));
    model.apply(&ev(
        2,
        "assistant_message",
        json!({ "content": (1..=60).map(|n| format!("reply {n}")).collect::<Vec<_>>().join("\n") }),
    ));
    model.apply(&ev(3, "user_message", json!({ "content": repeated })));
    model.apply(&ev(
        4,
        "assistant_message",
        json!({ "content": (1..=60).map(|n| format!("tail {n}")).collect::<Vec<_>>().join("\n") }),
    ));
    let users: Vec<u64> = model
        .fullscreen()
        .nodes()
        .iter()
        .filter(|node| node.kind == FullscreenNodeKind::User)
        .map(|node| node.id)
        .collect();
    assert_eq!(users.len(), 2, "duplicate prompts are distinct nodes");
    let (first_id, second_id) = (users[0], users[1]);
    let first_node = model
        .fullscreen()
        .nodes()
        .iter()
        .find(|node| node.id == first_id)
        .expect("first prompt");
    assert!(first_node.foldable && first_node.collapsed);

    model.fullscreen_mut().viewport(60, 20);
    model
        .fullscreen_mut()
        .set_timeline_rect(Some(Rect::new(0, 0, 60, 20)));
    model.fullscreen_mut().scroll_to_row(2);
    let sticky = model.fullscreen_mut().viewport(60, 20);
    assert_eq!(sticky.row_node_ids[0], Some(first_id));
    assert!(sticky.rows[0].to_string().contains("SAME PROMPT TEXT"));
    assert!(sticky.rows[0].to_string().contains('┃'));

    let clicked = Gesture::default().click(
        model.fullscreen_mut(),
        MouseEvent {
            kind: MouseEventKind::Down(crossterm::event::MouseButton::Left),
            column: 4,
            row: 0,
            modifiers: KeyModifiers::empty(),
        },
    );
    assert!(clicked, "the sticky row consumes the click");
    let restored = model.fullscreen_mut().viewport(60, 20);
    assert_eq!(
        restored.row_node_ids[0],
        Some(first_id),
        "the exact duplicate whose strip was clicked is restored"
    );
    assert_eq!(
        restored.rows[0].to_string().trim(),
        "",
        "the inline block starts at its original leading vpad"
    );
    assert!(restored.rows[1].to_string().contains("SAME PROMPT TEXT"));
    assert_eq!(model.fullscreen().selected_id(), Some(first_id));
    let node = model
        .fullscreen()
        .nodes()
        .iter()
        .find(|node| node.id == first_id)
        .expect("first prompt");
    assert!(node.collapsed, "the jump does not toggle the fold");
    assert_ne!(second_id, first_id);

    // An unavailable identity is a safe no-op: the reader stays put.
    model.fullscreen_mut().scroll_to_row(2);
    let before = model.fullscreen_mut().viewport(60, 20);
    assert_eq!(before.row_node_ids[0], Some(first_id));
    assert!(!model.fullscreen_mut().jump_to_prompt_node(u64::MAX));
    let after = model.fullscreen_mut().viewport(60, 20);
    assert_eq!(
        after.row_node_ids[0],
        Some(first_id),
        "an unknown node never jumps somewhere else"
    );
}

#[test]
fn sticky_line_tracks_resize_without_adding_blank_rows() {
    let (mut model, first_id, _second_id) = sticky_story();
    model.fullscreen_mut().scroll_to_row(3);
    let wide = model.fullscreen_mut().viewport(100, 20);
    assert_eq!(wide.row_node_ids[0], Some(first_id));
    assert!(wide.rows[0].to_string().contains('┃') && wide.rows[0].to_string().contains("AAAA"));

    let narrow = model.fullscreen_mut().viewport(40, 20);
    assert_eq!(narrow.row_node_ids[0], Some(first_id));
    assert!(
        narrow.rows[0].to_string().contains('┃') && narrow.rows[0].to_string().contains("AAAA"),
        "the strip is re-truncated at the new width: {}",
        narrow.rows[0]
    );
    assert!(
        UnicodeWidthStr::width(narrow.rows[0].to_string().as_str()) <= 40,
        "the one-line strip never exceeds the terminal width"
    );
    assert_eq!(narrow.rows[1].to_string().trim(), "");

    let back_wide = model.fullscreen_mut().viewport(60, 20);
    assert_eq!(back_wide.row_node_ids[0], Some(first_id));
    assert!(back_wide.rows[0].to_string().contains("AAAA"));
}

#[test]
fn double_clicking_a_collapsed_prompt_toggles_its_fold() {
    let mut model = TimelineModel::new();
    let body = ["line one", "line two", "line three", "line four"].join("\n");
    model.apply(&ev(1, "user_message", json!({ "content": body })));
    let id = model.fullscreen().nodes()[0].id;
    model.fullscreen_mut().viewport(60, 20);
    model
        .fullscreen_mut()
        .set_timeline_rect(Some(Rect::new(0, 0, 60, 20)));
    let mut gesture = Gesture::default();
    let click = |gesture: &mut Gesture, model: &mut TimelineModel| {
        gesture.click(
            model.fullscreen_mut(),
            MouseEvent {
                kind: MouseEventKind::Down(crossterm::event::MouseButton::Left),
                column: 4,
                row: 1,
                modifiers: KeyModifiers::empty(),
            },
        )
    };
    assert!(
        click(&mut gesture, &mut model),
        "first click selects the prompt row"
    );
    assert!(
        click(&mut gesture, &mut model),
        "second click within the window toggles"
    );
    let node = model
        .fullscreen()
        .nodes()
        .iter()
        .find(|node| node.id == id)
        .unwrap();
    assert!(!node.collapsed, "double-click expands the prompt");
    let expanded = model.fullscreen_mut().viewport(60, 20);
    assert!(
        expanded
            .rows
            .iter()
            .any(|row| row.to_string().contains("line four"))
    );

    // A second double-click folds it back to the historical collapsed shape.
    assert!(click(&mut gesture, &mut model));
    assert!(click(&mut gesture, &mut model));
    let node = model
        .fullscreen()
        .nodes()
        .iter()
        .find(|node| node.id == id)
        .unwrap();
    assert!(node.collapsed);
}

#[test]
fn branch_notice_is_appended_once_after_the_replay_and_not_on_reopen() {
    let mut model = TimelineModel::new();
    model.apply(&control(
        "chat_start",
        json!({
            "sessionId": "child-session",
            "branchSource": { "id": "parent-session", "title": "Parent title" },
            "replayThroughSeq": 2,
        }),
    ));
    model.apply(&ev(1, "user_message", json!({ "content": "child prompt" })));
    model.apply(&ev(
        2,
        "assistant_message",
        json!({ "content": "child reply" }),
    ));
    let before = model.fullscreen().nodes().len();
    model.flush_branch_notice();
    let nodes = model.fullscreen().nodes();
    assert_eq!(nodes.len(), before + 1, "exactly one source row");
    let notice = nodes.last().expect("branch notice");
    assert_eq!(notice.kind, FullscreenNodeKind::Meta);
    assert!(notice.title.contains("分支自 Parent title"));
    assert!(notice.title.contains("/resume"));
    let viewport = model.fullscreen_mut().viewport(80, 20);
    assert!(
        viewport
            .rows
            .iter()
            .any(|row| row.to_string().contains("分支自 Parent title")),
        "the notice is an ordinary history row"
    );
    // Consumed once: a second flush in the same session is a no-op.
    model.flush_branch_notice();
    assert_eq!(model.fullscreen().nodes().len(), before + 1);

    // Reopening an independent fork has no source notice.
    let mut reopened = TimelineModel::new();
    reopened.apply(&control(
        "chat_start",
        json!({
            "sessionId": "child-session",
        }),
    ));
    reopened.apply(&ev(1, "user_message", json!({ "content": "child prompt" })));
    reopened.apply(&ev(
        2,
        "assistant_message",
        json!({ "content": "child reply" }),
    ));
    reopened.flush_branch_notice();
    assert_eq!(
        reopened.fullscreen().nodes().len(),
        before,
        "no source row appears after reopening the session"
    );
    assert!(
        reopened
            .fullscreen()
            .nodes()
            .iter()
            .all(|node| !node.title.contains("分支自")),
        "lineage data stays available, the one-time row does not repeat"
    );
}

#[test]
fn single_click_on_the_prompt_top_vpad_does_not_fold_but_a_double_click_does() {
    let mut model = TimelineModel::new();
    let body = ["one", "two", "three", "four"].join("\n");
    model.apply(&ev(1, "user_message", json!({ "content": body })));
    let id = model.fullscreen().nodes()[0].id;
    model.fullscreen_mut().viewport(60, 20);
    model
        .fullscreen_mut()
        .set_timeline_rect(Some(Rect::new(0, 0, 60, 20)));
    let mut gesture = Gesture::default();
    let click = |gesture: &mut Gesture, model: &mut TimelineModel| {
        gesture.click(
            model.fullscreen_mut(),
            MouseEvent {
                kind: MouseEventKind::Down(crossterm::event::MouseButton::Left),
                column: 0,
                row: 0,
                modifiers: KeyModifiers::empty(),
            },
        )
    };
    // Row 0 is the blank vpad; the left-edge glyph click belongs to foldable
    // non-User rows, so a prompt must not fold on one click.
    assert!(click(&mut gesture, &mut model));
    let node = model
        .fullscreen()
        .nodes()
        .iter()
        .find(|node| node.id == id)
        .unwrap();
    assert!(node.collapsed, "one vpad click must not fold the prompt");
    assert!(gesture.copied.is_none());
    // The approved Grok prompt gesture is the double click.
    assert!(click(&mut gesture, &mut model));
    let node = model
        .fullscreen()
        .nodes()
        .iter()
        .find(|node| node.id == id)
        .unwrap();
    assert!(!node.collapsed, "a prompt double-click expands it");
}

fn click_node_title(model: &mut TimelineModel, node_id: u64) -> bool {
    let viewport = model.fullscreen_mut().viewport(100, 30);
    let row = viewport
        .row_node_ids
        .iter()
        .position(|id| *id == Some(node_id))
        .expect("node has a visible row");
    model
        .fullscreen_mut()
        .set_timeline_rect(Some(Rect::new(0, 0, 100, 30)));
    Gesture::default().click(
        model.fullscreen_mut(),
        MouseEvent {
            kind: MouseEventKind::Down(crossterm::event::MouseButton::Left),
            column: 0,
            row: row as u16,
            modifiers: KeyModifiers::empty(),
        },
    )
}

#[test]
fn single_click_on_a_foldable_job_output_title_toggles_its_fold() {
    let mut model = TimelineModel::new();
    model.apply(&control(
        "chat_start",
        json!({ "sessionId": "parent", "generation": 4, "cwd": "/tmp" }),
    ));
    model.apply(&ev(
        9,
        "job_registered",
        json!({
            "jobId": "bash-1",
            "owner": "parent",
            "kind": "bash",
            "label": "sleep 1 && echo done",
            "startedAt": 1000.0,
        }),
    ));
    model.apply(&control(
        "job_output",
        json!({
            "sessionId": "parent",
            "generation": 4,
            "jobId": "bash-1",
            "jobOwner": "parent",
            "jobKind": "bash",
            "jobLabel": "sleep 1 && echo done",
            "chunks": [{ "at": 0, "text": "done\n", "channel": "stdout" }],
            "fromTotal": 0,
            "toTotal": 5,
            "lossy": false,
            "channels": ["stdout"],
            "coalesced": 1,
        }),
    ));
    let job = model
        .fullscreen()
        .nodes()
        .iter()
        .find(|node| node.kind == FullscreenNodeKind::JobOutput)
        .expect("the batch folds into a JobOutput node");
    let job_id = job.id;
    assert!(job.foldable && job.collapsed, "JobOutput starts collapsed");
    click_node_title(&mut model, job_id);
    let job = model
        .fullscreen()
        .nodes()
        .iter()
        .find(|node| node.id == job_id)
        .expect("JobOutput node");
    assert!(
        !job.collapsed,
        "a left-edge title click expands the foldable JobOutput row"
    );
}

#[test]
fn single_click_on_a_foldable_generic_title_toggles_its_fold() {
    let mut model = TimelineModel::new();
    model
        .fullscreen_mut()
        .set_display_items(&std::collections::HashMap::from([(
            "tools".to_string(),
            true,
        )]));
    let mut info = ev(1, "info_probe", json!({}));
    info.display = Some(DisplayHint {
        item: Some("tools".into()),
        label: Some("Probe info".into()),
        body: Some("probe body".into()),
        raw: None,
        node: None,
        title: None,
    });
    model.apply(&info);
    let generic = model
        .fullscreen()
        .nodes()
        .iter()
        .find(|node| node.kind == FullscreenNodeKind::Generic)
        .expect("Info folds into a Generic node");
    let generic_id = generic.id;
    assert!(
        generic.foldable && generic.collapsed,
        "Info starts collapsed"
    );
    click_node_title(&mut model, generic_id);
    let generic = model
        .fullscreen()
        .nodes()
        .iter()
        .find(|node| node.id == generic_id)
        .expect("Generic node");
    assert!(
        !generic.collapsed,
        "a left-edge title click expands the foldable Generic row"
    );
}

#[test]
fn double_click_on_a_short_prompt_is_grok_prompt_semantics_not_word_selection() {
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "user_message", json!({ "content": "short prompt" })));
    let id = model.fullscreen().nodes()[0].id;
    model.fullscreen_mut().viewport(80, 20);
    model
        .fullscreen_mut()
        .set_timeline_rect(Some(Rect::new(0, 0, 80, 20)));
    let mut gesture = Gesture::default();
    for _ in 0..2 {
        gesture.click(
            model.fullscreen_mut(),
            MouseEvent {
                kind: MouseEventKind::Down(crossterm::event::MouseButton::Left),
                column: 4,
                row: 1,
                modifiers: KeyModifiers::empty(),
            },
        );
    }
    let node = model
        .fullscreen()
        .nodes()
        .iter()
        .find(|node| node.id == id)
        .unwrap();
    assert!(
        !node.foldable && !node.collapsed,
        "a short prompt stays expanded"
    );
    assert!(
        gesture.copied.is_none(),
        "Grok consumes the prompt double-click; it never starts word selection"
    );
    assert!(model.fullscreen().viewer().is_none());
}

#[test]
fn branch_notice_waits_for_a_split_replay_and_appends_exactly_once() {
    let mut model = TimelineModel::new();
    model.apply(&control(
        "chat_start",
        json!({
            "sessionId": "child-split",
            "branchSource": { "id": "parent-split", "title": "Split parent" },
            "replayThroughSeq": 2,
        }),
    ));
    model.apply(&ev(1, "user_message", json!({ "content": "first half" })));
    model.flush_branch_notice();
    assert!(
        model
            .fullscreen()
            .nodes()
            .iter()
            .all(|node| !node.title.contains("分支自")),
        "the row must not appear before the replay reaches its announced seq"
    );
    // The replay continues in a later ingress batch.
    model.apply(&ev(
        2,
        "assistant_message",
        json!({ "content": "second half" }),
    ));
    model.flush_branch_notice();
    let nodes = model.fullscreen().nodes();
    assert_eq!(
        nodes
            .iter()
            .filter(|node| node.title.contains("分支自"))
            .count(),
        1,
        "exactly one source row after the split replay completes"
    );
    assert!(nodes.last().unwrap().title.contains("分支自"));
    model.flush_branch_notice();
    assert_eq!(
        model
            .fullscreen()
            .nodes()
            .iter()
            .filter(|node| node.title.contains("分支自"))
            .count(),
        1,
        "later drains never duplicate the row"
    );
}

#[test]
fn branch_notice_is_placed_after_a_resync_snapshot_that_completes_the_replay() {
    let mut model = TimelineModel::new();
    model.apply(&control(
        "chat_start",
        json!({
            "sessionId": "child-resync",
            "branchSource": { "id": "parent-resync" },
            "replayThroughSeq": 4,
        }),
    ));
    model.apply(&ev(1, "user_message", json!({ "content": "start" })));
    model.flush_branch_notice();
    assert!(
        model
            .fullscreen()
            .nodes()
            .iter()
            .all(|node| !node.title.contains("分支自"))
    );
    // The missing suffix arrives as the host's resync snapshot.
    model.apply_resync_snapshot(&[
        ev(2, "assistant_message", json!({ "content": "two" })),
        ev(3, "user_message", json!({ "content": "three" })),
        ev(4, "assistant_message", json!({ "content": "four" })),
    ]);
    model.flush_branch_notice();
    let nodes = model.fullscreen().nodes();
    assert!(nodes.last().unwrap().title.contains("分支自"));
    assert!(
        nodes[..nodes.len() - 1]
            .iter()
            .any(|node| node.body.contains("four"))
    );
}

#[test]
fn branch_notice_is_dropped_when_the_session_changes_before_the_replay_completes() {
    let mut model = TimelineModel::new();
    model.apply(&control(
        "chat_start",
        json!({
            "sessionId": "child-a",
            "branchSource": { "id": "parent-a" },
            "replayThroughSeq": 99,
        }),
    ));
    // A new bind wins before child-a's replay watermark is reached.
    model.apply(&control(
        "session_reset",
        json!({ "sessionId": "child-b", "generation": 2 }),
    ));
    model.apply(&control(
        "chat_start",
        json!({ "sessionId": "child-b", "parentSession": "parent-b" }),
    ));
    model.apply(&ev(1, "user_message", json!({ "content": "child b" })));
    model.flush_branch_notice();
    assert!(
        model
            .fullscreen()
            .nodes()
            .iter()
            .all(|node| !node.title.contains("分支自")),
        "child-a's pending row must never leak into child-b"
    );
}

#[test]
fn missing_history_image_has_recovery_and_raw_details_only_for_the_host_code() {
    let raw = format!("{}raw-tail", "long ".repeat(50));
    for code in [
        "ATTACHMENT_NOT_FOUND",
        "ATTACHMENT_READ_FAILED",
        "ATTACHMENT_CORRUPT",
        "IMAGE_OFFLOAD_REQUIRED",
        "ENOENT",
        "API_ERROR",
        "",
    ] {
        let missing = code == "ATTACHMENT_NOT_FOUND";
        let mut model = TimelineModel::new();
        let mut error =
            json!({"message": if missing { &raw } else { "Attachment object is missing." }});
        if !code.is_empty() {
            error["code"] = json!(code);
        }
        model.apply(&ev(1, "turn", json!({"turn":1})));
        model.apply(&ev(
            2,
            "turn",
            json!({"turn":1,"reason":{"kind":"error","error":error}}),
        ));
        for width in [130, 44] {
            let rows = model.fullscreen_mut().viewport(width, 12).rows;
            let text = rows.iter().map(ToString::to_string).collect::<String>();
            assert_eq!(text.contains("历史图片附件缺失"), missing, "{code} {text}");
            if missing {
                for token in ["仍会失败", "/new", "Ctrl+E"] {
                    assert!(text.contains(token), "{text}");
                }
                assert!(!text.contains("再次输入") && !text.contains("raw-tail"));
                if width == 130 {
                    assert!(text.contains("纯文本") && text.contains("Ctrl+R"));
                }
            }
        }
        if missing {
            model.fullscreen_mut().jump_end();
            model.fullscreen_mut().open_viewer();
            let detail = model
                .fullscreen_mut()
                .viewer_lines(100, 40)
                .iter()
                .map(ToString::to_string)
                .collect::<String>();
            for token in ["raw-tail", "/new", "Ctrl+R", "纯文本", "无法修复"] {
                assert!(detail.contains(token), "{detail}");
            }
            assert!(!detail.contains("再次输入"));
        }
    }
}

#[test]
fn missing_image_minimal_replay_matches_live_and_keeps_reader_hint() {
    let mut model = TimelineModel::new();
    let error = json!({"turn": 1, "reason": {"kind": "error", "error": {
        "code":"ATTACHMENT_NOT_FOUND", "message":"Attachment object is missing."
    }}});
    let minimal = control("screen_mode", json!({"mode":"minimal"}));
    model.apply(&minimal);
    model.apply(&ev(1, "turn", json!({"turn":1})));
    let end = ev(2, "turn", error);
    model.apply(&end);
    let rows = |model: &TimelineModel| {
        model
            .peek_commits(44)
            .into_iter()
            .flat_map(|block| block.lines)
            .map(|row| row.to_string())
            .collect::<Vec<_>>()
            .join("\n")
    };
    let live = rows(&model);
    assert!(
        live.contains("历史图片附件缺失") && live.contains("/new") && live.contains("Ctrl+E"),
        "{live}"
    );
    assert!(!live.contains("再次输入"));
    assert!(
        !live.contains("Tab"),
        "Minimal has no timeline focus: {live}"
    );
    model.ack_commits();
    model.apply(&control("screen_mode", json!({"mode":"fullscreen"})));
    model.apply(&minimal);
    assert!(rows(&model).is_empty(), "acknowledged rows print once");
    let mut replay = TimelineModel::new();
    replay.apply(&ev(1, "turn", json!({"turn":1})));
    replay.apply(&end);
    replay.apply(&minimal);
    assert_eq!(rows(&replay), live);
}
