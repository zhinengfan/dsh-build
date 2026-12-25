//! exact terminal-column regressions.
//!
//! X is the display column of the action text after the focus gutter and marker.
//! Tool content, wrapped continuations and omission hints start at X+2. The
//! assistant starts directly after the gutter. Copy returns the source text.

use serde_json::{Value, json};
use unicode_width::UnicodeWidthStr;

use dsh_build_tui::dto::{PresentationEvent, kind};
use dsh_build_tui::tui::TimelineModel;

fn ev(seq: u32, kind_str: &str, payload: Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind_str, payload)
}

fn tool_call(seq: u32, id: &str, name: &str, view: Value) -> PresentationEvent {
    ev(
        seq,
        kind::TOOL_CALL,
        json!({ "name": name, "callId": id, "view": view }),
    )
}

fn tool_result(seq: u32, id: &str, name: &str, view: Value, failed: bool) -> PresentationEvent {
    let mut payload = json!({ "name": name, "callId": id, "view": view });
    if failed {
        payload["error"] = json!(true);
    }
    ev(seq, kind::TOOL_RESULT, payload)
}

fn content_column(row: &str) -> usize {
    let body = row.trim_start();
    let content = body.strip_prefix("└ ").unwrap_or(body);
    UnicodeWidthStr::width(&row[..row.len() - content.len()])
}

fn viewport_texts(model: &mut TimelineModel, width: u16, height: u16) -> Vec<String> {
    model
        .fullscreen_mut()
        .viewport(width, height)
        .rows
        .iter()
        .map(ToString::to_string)
        .collect()
}

fn whole_copy(model: &mut TimelineModel) -> Option<String> {
    model
        .copy_viewer_whole_block()
        .and_then(|action| action.text)
}

fn tool_with_output(output: &str) -> TimelineModel {
    let mut model = TimelineModel::new();
    model.apply(&tool_call(
        1,
        "t4",
        "bash",
        json!({ "card": "terminal", "title": "run" }),
    ));
    model.apply(&tool_result(
        2,
        "t4",
        "bash",
        json!({ "card": "terminal", "output": output }),
        false,
    ));
    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().toggle_selected_fold();
    model
}

#[test]
fn t4_tool_body_and_continuations_start_at_title_text_plus_two() {
    let output = format!("{}\nEND", "x".repeat(120));
    let mut model = tool_with_output(&output);
    model.apply(&ev(
        3,
        "assistant_message",
        json!({ "content": "ASSISTANT-BODY" }),
    ));
    model.fullscreen_mut().jump_end();
    let rows = viewport_texts(&mut model, 40, 40);
    assert_eq!(
        model.fullscreen_mut().copy_text().as_deref(),
        Some("ASSISTANT-BODY"),
        "copy is the original body, no rendered indent"
    );

    let title = rows
        .iter()
        .find(|row| row.contains("run"))
        .expect("tool title row");
    let action_at = title.find("执行").expect("action word in title");
    let x = UnicodeWidthStr::width(&title[..action_at]);
    // 1 列焦点槽 + 卡片 `▾ ` 前缀：动作正文自第 3 显示列起（X），结果统一 X+2。
    assert_eq!(
        x, 3,
        "title action text starts after the focus gutter and card marker: {title:?}"
    );

    let mut saw_tool_body = false;
    for row in &rows {
        assert!(
            UnicodeWidthStr::width(row.as_str()) <= 40,
            "row overflow: {row:?}"
        );
        if row.contains('x') || row.contains("END") {
            saw_tool_body = true;
            assert_eq!(
                content_column(row),
                x + 2,
                "tool body/soft-wrap starts exactly at X+2: {row:?}"
            );
        }
        if row.contains("ASSISTANT-BODY") {
            assert!(
                row.contains("✦ ASSISTANT-BODY"),
                "final assistant carries the star marker: {row:?}"
            );
            assert_eq!(
                UnicodeWidthStr::width(row.split_once("ASSISTANT-BODY").unwrap().0),
                x,
                "final assistant body starts at column {x} (gutter + `✦ `), matching tool action column: {row:?}"
            );
        }
    }
    assert!(saw_tool_body, "tool body rendered: {rows:?}");
}

/// CJK/emoji are measured in terminal display columns; physical wrapping keeps
/// every continuation and the omission hint at X+2, and copy is the original
/// source (no indent, no omission hint).
#[test]
fn t4_cjk_emoji_wrapping_hint_and_copy_keep_source_text() {
    let line = "中文😀abc".repeat(6);
    let output = (0..12)
        .map(|index| format!("{index:02}{line}"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut model = tool_with_output(&output);
    let rows = viewport_texts(&mut model, 24, 120);

    let title_index = rows
        .iter()
        .position(|row| row.contains("执行"))
        .expect("title row");
    let hint_index = rows
        .iter()
        .position(|row| row.contains("省略"))
        .expect("omission hint");
    assert!(hint_index > title_index);
    assert!(rows[title_index + 1].trim_start().starts_with("└ 00"));
    for row in rows[title_index + 1..].iter().filter(|row| !row.is_empty()) {
        assert!(
            UnicodeWidthStr::width(row.as_str()) <= 24,
            "wrapped row overflows 24 display columns: {row:?}"
        );
        assert_eq!(
            content_column(row),
            5,
            "continuation/hint starts at X+2 = 5 (gutter + card prefix): {row:?}"
        );
    }

    model.fullscreen_mut().open_viewer();
    assert_eq!(
        whole_copy(&mut model).as_deref(),
        Some(output.as_str()),
        "whole-block copy is the original source text only"
    );
}

/// The lazy row estimate must use the same derived card column as rendering:
/// with all wrapped rows visible, the scrollbar total equals the actually
/// materialized rows plus the tail and the final content row is reachable.
#[test]
fn t4_estimate_matches_rendered_rows_for_wrapped_wide_text() {
    let line = "中文😀".repeat(20);
    let output = (0..8)
        .map(|index| format!("{index:02}{line}"))
        .collect::<Vec<_>>()
        .join("\n")
        + "\nEND";
    let mut model = tool_with_output(&output);
    let view = model.fullscreen_mut().viewport(24, 200);
    let rows = view
        .rows
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>();
    let rendered_rows = rows.iter().filter(|row| !row.is_empty()).count();
    assert_eq!(
        view.scrollbar.total,
        rendered_rows + 1,
        "estimate and materialized rows agree for the wrapped card (rows={rows:?})"
    );
    assert!(
        rows.iter().any(|row| row.contains("END")),
        "final logical line is visible: {rows:?}"
    );
    for row in rows {
        assert!(
            UnicodeWidthStr::width(row.as_str()) <= 24,
            "row overflow: {row:?}"
        );
    }
}

/// Extreme narrow widths degrade honestly: the subordinate indent gives up
/// columns before it can push content past the terminal edge.
#[test]
fn t4_narrow_width_degrades_without_overflow() {
    for width in [4u16, 5, 8] {
        let mut model = tool_with_output("xxxx");
        let view = model.fullscreen_mut().viewport(width, 40);
        let content_width = view.content_width as usize;
        let rows = view
            .rows
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>();
        // 视口规则：正文至少 3 列时保留 1 列焦点槽，否则把该列还给正文。
        let gutter = usize::from(content_width > 3);
        let body_width = content_width - gutter;
        let expected_indent = 4.min(body_width - 1) + gutter;
        if width == 4 {
            assert!(rows.iter().any(|row| row == "└ x"), "{rows:?}");
        }
        let mut saw_body = false;
        for row in &rows {
            assert!(
                UnicodeWidthStr::width(row.as_str()) <= content_width,
                "width {width} row overflow: {row:?}"
            );
            if row.contains('x') {
                saw_body = true;
                assert_eq!(
                    content_column(row),
                    expected_indent,
                    "narrow width {width} keeps a content column without overflow: {row:?}"
                );
            }
        }
        assert!(saw_body, "body rendered at width {width}: {rows:?}");
    }
}
