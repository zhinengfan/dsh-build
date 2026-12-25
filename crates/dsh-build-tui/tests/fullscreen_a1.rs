//! Viewer raw 切换与折叠锚定（折叠不跳视口）测试。
//! 覆盖 grok 行为：Viewer `r` 原文/渲染切换；折叠一个不在视口内的节点时
//! 视口保持原位（锚定到当前可见内容），只有 selection 移动。

#[path = "support/reading.rs"]
mod reading;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;
use reading::Gesture;
use serde_json::json;

use dsh_build_tui::dto::PresentationEvent;
use dsh_build_tui::fullscreen::{FullscreenFocus, PresentationModel};
use dsh_build_tui::tui::TimelineModel;

fn ev(seq: u32, kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

/// A long thinking node (foldable) followed by enough user nodes to scroll.
fn model_with_foldable_head() -> (TimelineModel, u64) {
    let mut model = TimelineModel::new();
    let thinking = (0..60)
        .map(|line| format!("reasoning row {line:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    model.apply(&ev(1, "assistant_chunk", json!({ "thinking": thinking })));
    let thinking_id = model.fullscreen().nodes()[0].id;
    for seq in 2..=16 {
        model.apply(&ev(
            seq,
            "user_message",
            json!({ "content": format!("later node {seq}") }),
        ));
    }
    (model, thinking_id)
}

fn view_top_id(model: &mut TimelineModel) -> Option<u64> {
    let view = model.fullscreen_mut().viewport(36, 8);
    view.row_node_ids.iter().flatten().next().copied()
}

#[test]
fn folding_the_visible_node_keeps_its_title_in_the_viewport() {
    let (mut model, thinking_id) = model_with_foldable_head();
    // Scroll up until the thinking node is visible and anchored inside it
    // (the anchor is recorded during viewport() convergence, same pattern as
    // the folding-clamp test).
    let mut anchored = false;
    for _ in 0..40 {
        model.fullscreen_mut().page(-1);
        let _ = model.fullscreen_mut().viewport(36, 8);
        if model
            .fullscreen()
            .anchor()
            .is_some_and(|a| a.node_id == thinking_id)
        {
            anchored = true;
            break;
        }
    }
    assert!(anchored, "anchor never reached the thinking node");
    model.fullscreen_mut().toggle_selected_fold();
    let top = view_top_id(&mut model);
    assert_eq!(
        top,
        Some(thinking_id),
        "folding the visible node keeps its folded title at the anchor"
    );
}

/// A long foldable Thinking node followed by a merged read-tool group. The
/// group header is the trailing selectable entry, so follow parks both the
/// selection and the viewport tail on it.
fn model_with_merged_tool_group() -> (TimelineModel, u64) {
    let mut model = TimelineModel::new();
    let thinking = (0..60)
        .map(|line| format!("reasoning row {line:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    model.apply(&ev(1, "assistant_chunk", json!({ "thinking": thinking })));
    let thinking_id = model.fullscreen().nodes()[0].id;
    for (seq, call_id) in [(2u32, "a"), (4u32, "b")] {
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
            seq + 1,
            "tool_result",
            json!({
                "callId": call_id,
                "isError": false,
                "view": { "card": "read", "title": format!("read {call_id}"), "output": "ok" }
            }),
        ));
    }
    model.fullscreen_mut().set_focus(FullscreenFocus::Timeline);
    (model, thinking_id)
}

/// The merged group header id (the masked group selection id, not the first
/// member's node id) once follow has parked the viewport on the tail.
fn merged_group_header(model: &mut TimelineModel, height: u16) -> u64 {
    let view = model.fullscreen_mut().viewport(36, height);
    let header = view
        .row_node_ids
        .iter()
        .flatten()
        .next_back()
        .copied()
        .expect("a tail row is on screen");
    assert_eq!(
        model.fullscreen().selected_id(),
        Some(header),
        "follow parks the selection on the trailing entry"
    );
    assert_eq!(view.row_node_ids.last(), Some(&None));
    let last = view
        .rows
        .get(height as usize - 2)
        .map(ToString::to_string)
        .unwrap_or_default();
    assert!(
        last.contains("读取 × 2"),
        "the trailing entry is the merged read-tool group header: {last:?}"
    );
    header
}

/// off-screen half: the fold target is off-screen, so the anchor (and
/// therefore the viewport) must not move. The group-header branch used to
/// re-anchor with `.position(..).unwrap_or(0)`, which dragged the viewport
/// down to the group header's own row.
#[test]
fn folding_an_off_screen_group_header_keeps_the_viewport_anchor() {
    let (mut model, thinking_id) = model_with_merged_tool_group();
    let header = merged_group_header(&mut model, 8);

    // PageUp twice: the user reads earlier content. The selection stays on the
    // merged group header while the header itself leaves the viewport.
    let mut off_screen = false;
    for _ in 0..2 {
        assert!(model.fullscreen_mut().handle_key(&key(KeyCode::PageUp)));
        let view = model.fullscreen_mut().viewport(36, 8);
        if view.row_node_ids.iter().flatten().all(|id| *id != header) {
            off_screen = true;
        }
    }
    assert!(off_screen, "the group header left the viewport");
    let view = model.fullscreen_mut().viewport(36, 8);
    assert_eq!(
        model.fullscreen().selected_id(),
        Some(header),
        "the selection stays on the off-screen group header"
    );
    assert_eq!(
        view.row_node_ids.iter().flatten().next().copied(),
        Some(thinking_id),
        "the viewport reads the Thinking node"
    );
    let anchor_before = model.fullscreen().anchor();
    let top_before = view.row_node_ids.iter().flatten().next().copied();
    let total_before = view.scrollbar.total;

    // `e` folds the selected group (expands it). The fold target is
    // off-screen: the viewport stays pinned to what the user is reading.
    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Char('e'))));
    assert_eq!(
        model.fullscreen().anchor(),
        anchor_before,
        "folding an off-screen group header must not re-anchor"
    );
    let view = model.fullscreen_mut().viewport(36, 8);
    assert!(
        view.scrollbar.total > total_before,
        "the fold expanded the merged group"
    );
    assert_eq!(
        view.row_node_ids.iter().flatten().next().copied(),
        top_before,
        "the viewport top row is unchanged by the off-screen fold"
    );
}

/// on-screen half (companion, must keep working): when the folded node
/// IS on screen the anchor re-pins to its own row, so the folded header stays
/// the stable reading anchor. adds one refinement: if the
/// first real member row was below the viewport (a bottom header), the
/// viewport moves by the minimum needed for it while the header keeps the same
/// anchor row, one row higher. Collapse and off-screen targets keep the pure
/// rule.
#[test]
fn folding_an_on_screen_group_header_re_anchors_to_its_own_row() {
    let (mut model, thinking_id) = model_with_merged_tool_group();
    let header = merged_group_header(&mut model, 8);

    // PageDown enters manual reading mode at the tail: the header is still
    // visible above the tail while the anchor records the row above it.
    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::PageDown)));
    let view = model.fullscreen_mut().viewport(36, 8);
    let header_row = view
        .row_node_ids
        .iter()
        .position(|id| *id == Some(header))
        .expect("the group header is on screen");
    let top_before = view.row_node_ids.iter().flatten().next().copied();
    let total_before = view.scrollbar.total;
    let top_row_before = view.scrollbar.top;
    assert_eq!(
        top_before,
        Some(thinking_id),
        "the viewport reads the Thinking node"
    );
    assert_eq!(
        model.fullscreen().anchor().map(|anchor| anchor.node_id),
        top_before,
        "the anchor sits on the row above the header"
    );

    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Char('e'))));
    let anchor = model
        .fullscreen()
        .anchor()
        .expect("folding a visible node re-anchors");
    assert_eq!(
        anchor.node_id, header,
        "the anchor follows the folded group header"
    );
    // The first member fits in the old tail row.
    let minimal_reveal = 0;
    assert_eq!(
        anchor.viewport_offset,
        header_row - minimal_reveal,
        "the folded header keeps its own anchor row, shifted only by the minimal reveal"
    );
    let view = model.fullscreen_mut().viewport(36, 8);
    assert!(
        view.scrollbar.total > total_before,
        "the fold expanded the merged group"
    );
    assert_eq!(
        view.scrollbar.top,
        top_row_before + minimal_reveal,
        "the viewport moved only enough for the first real member row"
    );
    assert_eq!(
        view.row_node_ids.iter().position(|id| *id == Some(header)),
        Some(header_row - minimal_reveal),
        "the header stayed on screen, one row above the revealed member"
    );
    let member_text = view.rows[header_row + 1].to_string();
    assert!(
        member_text.contains("read a"),
        "the first real member row became visible: {member_text}"
    );
    assert_eq!(
        view.row_node_ids.iter().flatten().next().copied(),
        top_before,
        "the minimal reveal keeps the viewport top row on the Thinking node"
    );
}

#[test]
fn double_click_selects_the_word_under_the_cursor_and_highlights_it() {
    let mut gesture = Gesture::default();
    let click = |gesture: &mut Gesture, model: &mut TimelineModel, col: u16, row: u16| {
        gesture.click(
            model.fullscreen_mut(),
            MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: col,
                row,
                modifiers: KeyModifiers::empty(),
            },
        )
    };
    let mut model = TimelineModel::new();
    model.apply(&ev(
        1,
        "assistant_message",
        json!({ "content": "hello world and more" }),
    ));
    model.apply(&ev(2, "user_message", json!({ "content": "another" })));
    model
        .fullscreen_mut()
        .set_timeline_rect(Some(Rect::new(0, 0, 40, 12)));
    let initial = model.fullscreen_mut().viewport(39, 12);
    // Final assistant reply starts after the 1-col focus gutter and 2-col `✦ `
    // prefix; locate "hello" from the rendered row rather than a stale column.
    let row = 0u16;
    let initial_text = initial.rows[row as usize].to_string();
    let hello_col = initial_text
        .find("hello")
        .map(|byte| initial_text[..byte].chars().count() as u16)
        .expect("rendered assistant row must contain hello");
    let col = hello_col + 1; // inside "hello"
    assert!(
        click(&mut gesture, &mut model, col, row),
        "first click hits a node row"
    );
    assert!(
        gesture.copied.is_none() && gesture.controller.span().is_none(),
        "single click selects no word"
    );
    // The real terminal renders a frame between the two clicks (fps pacing);
    // the frame after the first click captures the row texts the second click
    // needs.
    let before_word = model.fullscreen_mut().viewport(39, 12);
    let before_row = &before_word.rows[row as usize];
    let before_hello_colors = before_row
        .spans
        .iter()
        .find(|s| s.content.contains("hello"))
        .map(|s| (s.style.fg, s.style.bg))
        .expect("hello span before word selection");
    let before_row_colors = (before_row.style.fg, before_row.style.bg);
    assert!(
        click(&mut gesture, &mut model, col, row),
        "second click within the window selects the word"
    );
    assert_eq!(
        gesture.copied.as_ref().map(|e| e.text.as_ref()),
        Some("hello")
    );

    let view = model.fullscreen_mut().viewport(39, 12);
    let body_row = &view.rows[row as usize];
    let text = body_row
        .spans
        .iter()
        .map(|s| s.content.as_ref())
        .collect::<String>();
    assert!(text.contains("hello"), "row content preserved: {text:?}");
    let after_hello_colors = body_row
        .spans
        .iter()
        .find(|s| s.content.contains("hello"))
        .map(|s| (s.style.fg, s.style.bg))
        .expect("hello span after word selection");
    assert_eq!(
        after_hello_colors, before_hello_colors,
        "word selection preserves the selected text's foreground and background"
    );
    assert_eq!(
        (body_row.style.fg, body_row.style.bg),
        before_row_colors,
        "word selection preserves the row foreground and background"
    );
    let area = model.fullscreen().timeline_rect().unwrap();
    let mut buffer = ratatui::buffer::Buffer::empty(area);
    buffer.set_line(0, row, body_row, area.width);
    let before = buffer.clone();
    let layout = model.fullscreen().read_layout();
    let span = gesture.controller.span().unwrap();
    let selected = layout
        .project(span)
        .flat_map(|run| run.cells.clone().map(move |x| (x, run.row)));
    assert!(selected.eq((hello_col..hello_col + 5).map(|x| (x, row))));
    layout.highlight(&mut buffer, area, span);
    for x in [hello_col - 1, hello_col + 5] {
        assert_eq!(buffer[(x, row)], before[(x, row)]);
    }
    let highlighted = (hello_col..hello_col + 5).all(|x| {
        let cell = &buffer[(x, row)];
        assert_eq!(
            (cell.fg, cell.bg),
            (before[(x, row)].fg, before[(x, row)].bg)
        );
        cell.modifier.contains(ratatui::style::Modifier::REVERSED)
    });
    assert!(
        highlighted,
        "word rendered with polarity-safe reverse video"
    );
    assert!(
        body_row.style.bg.is_some()
            || body_row
                .style
                .add_modifier
                .contains(ratatui::style::Modifier::REVERSED),
        "selected row fill survives the word overlay"
    );

    // A later single click clears the word selection.
    assert!(click(&mut gesture, &mut model, hello_col + 10, row));
    assert!(
        gesture.copied.is_none() && gesture.controller.span().is_none(),
        "a later single click clears the selection"
    );
}

#[test]
fn first_content_char_selects_first_word_after_the_focus_gutter() {
    // Final assistant replies carry the 1-col Timeline focus gutter plus the
    // 2-col `✦ ` prefix; locate the real first content char from the rendered
    // row and verify gutter/prefix columns do not select while the first
    // content char and interior both select "hello".
    fn double_click_word(col: u16) -> Option<String> {
        let mut model = TimelineModel::new();
        model.apply(&ev(
            1,
            "assistant_message",
            json!({ "content": "hello world" }),
        ));
        model
            .fullscreen_mut()
            .set_timeline_rect(Some(Rect::new(0, 0, 40, 12)));
        let row = 0u16;
        let mut gesture = Gesture::default();
        let mut click = |model: &mut TimelineModel| {
            gesture.click(
                model.fullscreen_mut(),
                MouseEvent {
                    kind: MouseEventKind::Down(MouseButton::Left),
                    column: col,
                    row,
                    modifiers: KeyModifiers::empty(),
                },
            )
        };
        let _ = model.fullscreen_mut().viewport(39, 12);
        assert!(
            click(&mut model),
            "first click arms the double-click window"
        );
        // The real terminal renders a frame between the two clicks; the frame
        // after the first click captures the row texts (same pattern as the
        // mid-word test above).
        let _ = model.fullscreen_mut().viewport(39, 12);
        assert!(click(&mut model), "second click completes the double-click");
        gesture
            .copied
            .as_ref()
            .map(|e| e.text.as_ref())
            .map(String::from)
    }

    let mut probe = TimelineModel::new();
    probe.apply(&ev(
        1,
        "assistant_message",
        json!({ "content": "hello world" }),
    ));
    let rendered = probe.fullscreen_mut().viewport(39, 12).rows[0].to_string();
    let first_content_col = rendered
        .find("hello")
        .map(|byte| rendered[..byte].chars().count() as u16)
        .expect("rendered assistant row must contain hello");

    assert_eq!(
        double_click_word(0),
        None,
        "clicking the focus gutter must not select a word"
    );
    assert_eq!(
        double_click_word(first_content_col),
        Some("hello".into()),
        "clicking the first content char selects the first word"
    );
    assert_eq!(
        double_click_word(first_content_col + 1),
        Some("hello".into()),
        "clicking inside the first word keeps the same selection"
    );
}

fn _presentation_type_check(_: &PresentationModel) {}

#[test]
fn viewer_r_is_a_consumed_noop_and_rendered_markdown_stays() {
    let mut model = TimelineModel::new();
    model.apply(&ev(
        1,
        "assistant_message",
        json!({ "content": "# Title\n\n- item one\n- item two" }),
    ));
    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Tab)));
    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Enter)));
    let rendered = model.fullscreen_mut().viewer_lines(60, 20);
    let text = rendered
        .iter()
        .map(|l| l.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !text.contains("# Title"),
        "rendered view hides markdown chars: {text}"
    );
    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Char('r'))));
    let after = model.fullscreen_mut().viewer_lines(60, 20);
    let after_text = after
        .iter()
        .map(|l| l.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(
        after_text, text,
        "the retired raw toggle is a consumed no-op"
    );
}

#[test]
fn diagnosis_i3_live_body_metadata_and_prepend_keep_the_reading_anchor() {
    let mut model = PresentationModel::new();
    let body = (0..30)
        .map(|i| format!("ANCHOR-{i:02} fixed row"))
        .collect::<Vec<_>>()
        .join("\n");
    model.apply(&ev(1, "assistant_chunk", json!({"text":body})));
    model.jump_end();
    model.open_viewer();
    model.viewer_lines(40, 6);
    // Upward scroll pauses follow and creates a real reading anchor.
    model.viewer_scroll(-10);
    let before = model.viewer_lines(40, 6);
    // The first rows are fixed chrome (title/hint); the reading anchor is
    // the first visible body row, exactly what scrolling owns.
    let anchor = before
        .iter()
        .map(ToString::to_string)
        .find(|row| row.contains("ANCHOR-"))
        .expect("the reading window shows a body row");
    assert!(anchor.contains("ANCHOR-"), "{anchor}");
    let id = model.viewer().unwrap().node_id;
    let version = model.viewer().unwrap().source_version;
    let grown = format!("inserted row above\nsecond inserted row above\n{body}\nLATEST-TAIL");
    // Live growth keeps the reading anchor (no settle yet).
    model.apply(&ev(2, "assistant_chunk", json!({"text":grown})));
    let after = model.viewer_lines(40, 6);
    // Whole copy uses the live source even before the next frame refresh.
    assert_eq!(
        model.viewer_copy_text_live().as_deref(),
        Some(grown.as_str())
    );
    let after_rows: Vec<String> = after.iter().map(ToString::to_string).collect();
    // The anchor is the FIRST visible body row after relocation — not
    // merely somewhere in the window. A regression that leaves prepended
    // rows above the semantic anchor would surface ANCHOR-00/01 here.
    let after_anchor = after_rows
        .iter()
        .find(|row| row.contains("ANCHOR-"))
        .expect("the reading window still shows a body row");
    let marker = anchor
        .split_whitespace()
        .find(|part| part.starts_with("ANCHOR-"))
        .unwrap();
    assert!(
        after_anchor.contains(marker),
        "relocated anchor must be the first visible body row: {marker}: {after_rows:?}"
    );
    assert_eq!(model.viewer().unwrap().node_id, id);
    assert!(model.viewer().unwrap().source_version > version);
    assert_eq!(model.viewer_copy_text().as_deref(), Some(grown.as_str()));
    assert!(!after_rows.iter().any(|row| row.contains("LATEST-TAIL")));
    // keeps the contract: settling a
    // source the reader had manually paused below the tail keeps the
    // reading anchor. It must not force the final tail (pinned Grok
    // `tick` reveals unconditionally — recorded divergence).
    let mut settled = ev(
        3,
        "assistant_message",
        json!({"content":grown,"usage":{"inputTokens":1234,"outputTokens":56},"interrupted":true}),
    );
    settled.time = Some(1_700_000_000_000.0);
    model.apply(&settled);
    let settled_rows: Vec<String> = model
        .viewer_lines(40, 6)
        .iter()
        .map(ToString::to_string)
        .collect();
    let settled_anchor = settled_rows
        .iter()
        .find(|row| row.contains("ANCHOR-"))
        .expect("the settled reading window still shows a body row");
    assert!(
        settled_anchor.contains(marker),
        "settle must keep the paused reading anchor: {marker}: {settled_rows:?}"
    );
    assert!(
        !settled_rows.iter().any(|row| row.contains("LATEST-TAIL")),
        "settle must not force the tail after a manual pause: {settled_rows:?}"
    );
    model.viewer_scroll(-1_000);
    let head = model
        .viewer_lines(80, 60)
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(head.contains("2023-11-14"), "{head}");
    assert!(
        head.contains("↑ 1.2k · ↓ 56") && head.contains("已中断"),
        "{head}"
    );
    assert!(head.contains("LATEST-TAIL"));
}

#[test]
fn diagnosis_i3_tool_view_and_failure_metadata_refresh_together() {
    let mut model = PresentationModel::new();
    model.apply(&ev(1, "tool_call", json!({"name":"bash","callId":"live-tool","view":{"card":"terminal","title":"old title","output":"OLD-BODY"}})));
    model.jump_end();
    model.open_viewer();
    let initial = model
        .viewer_lines(80, 30)
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(initial.contains("OLD-BODY"));
    let version = model.viewer().unwrap().source_version;
    // the promoted-to-background hint no longer comes from result text.
    // A real durable job registration links the exact callId; the settlement's
    // finishedAt after the result proves the job outlived it.
    model.apply(&ev(
        2,
        "job_registered",
        json!({
            "jobId":"job-live","owner":"parent","kind":"bash","label":"live job",
            "startedAt":100.0,"toolCall":{"callId":"live-tool","rootCallId":"live-tool"}
        }),
    ));
    let mut result = ev(
        3,
        "tool_result",
        json!({"callId":"live-tool","isError":true,"reason":"LATEST-REASON","view":{"card":"terminal","title":"latest title","output":"LATEST-BODY","exitCode":1}}),
    );
    result.time = Some(1000.0);
    model.apply(&result);
    model.apply(&ev(4, "job_settled", json!({
        "jobId":"job-live","owner":"parent","kind":"bash","label":"live job",
        "startedAt":100.0,"finishedAt":2000.0,"status":"completed","cause":"producer","producerReported":true,
        "toolCall":{"callId":"live-tool","rootCallId":"live-tool"}
    })));
    let rows = model
        .viewer_lines(80, 30)
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        rows.contains("LATEST-BODY") && rows.contains("LATEST-REASON") && rows.contains("job-live"),
        "{rows}"
    );
    assert!(
        !rows.contains("OLD-BODY") && !rows.contains("old title"),
        "{rows}"
    );
    assert!(model.viewer().unwrap().source_version > version);
}

#[test]
fn diagnosis_i3_removed_anchor_clamps_and_reopening_uses_latest_body() {
    let mut model = PresentationModel::new();
    let body = (0..30)
        .map(|i| format!("ROW-{i:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    model.apply(&ev(1, "assistant_chunk", json!({"text":body})));
    model.jump_end();
    model.open_viewer();
    model.viewer_scroll(18);
    model.viewer_lines(40, 6);
    model.apply(&ev(2, "assistant_chunk", json!({"text":"short latest"})));
    let rows = model.viewer_lines(40, 6);
    assert!(
        rows.iter()
            .any(|line| line.to_string().contains("short latest"))
    );
    assert_eq!(model.viewer().unwrap().scroll(), 0);
    model.close_viewer();
    model.open_viewer();
    assert_eq!(model.viewer().unwrap().scroll(), 0);
    assert_eq!(model.viewer_copy_text().as_deref(), Some("short latest"));
}
