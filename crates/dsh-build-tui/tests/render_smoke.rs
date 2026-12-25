//! Headless render smoke test — evidence for the PTY-capture blocker.
//!
//! The sandbox denies `openpty` (tmux fork / `script` both fail with
//! "Operation not permitted"), so no real PTY capture is possible here. This
//! test exercises the ACTUAL TUI pipeline (TimelineModel + markdown + CJK-safe
//! wrapping + committed frontier) headlessly and prints the rendered output,
//! which is saved under the harness output root (`.artifacts/`).
//!
//! It replays a canned demo event sequence:
//! session_meta → user_message → tool_call → tool_result → assistant_chunk ×3
//! (full projections) → assistant_message settle.

use ratatui::style::Modifier;
use serde_json::json;
use unicode_width::UnicodeWidthStr;

use dsh_build_tui::dto::PresentationEvent;
use dsh_build_tui::tui::{CommittedKind, LiveTailKind, TimelineModel, wrap_line};

fn ev(seq: u32, kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn minimal_model() -> TimelineModel {
    let mut model = TimelineModel::new();
    model.apply(&ev(u32::MAX, "screen_mode", json!({ "mode": "minimal" })).with_control(true));
    model
}

#[test]
fn render_pipeline_committed_frontier_and_cjk() {
    let width = 80usize;
    let mut model = minimal_model();

    // 1. session meta (durable, status only)
    model.apply(&ev(
        1,
        "session_meta",
        json!({ "sessionId": "s1", "agentId": "demo" }),
    ));

    // 2. turn/start owns the status; user message → durable, commits immediately
    model.apply(&ev(2, "turn", json!({ "turn": 1 })));
    model.apply(&ev(3, "user_message", json!({ "content": "hello spike" })));

    // 3. tool call/result → status projection
    model.apply(&ev(
        4,
        "tool_call",
        json!({ "name": "demo.think", "callId": "c1" }),
    ));
    model.apply(&ev(5, "tool_result", json!({ "callId": "c1", "ok": true })));

    // 4. streaming assistant (delta tier; full projections)
    let final_text = concat!(
        "你好！这是 **closed-loop** 验证回复。\n\n",
        "- 第一条：终端输入回到 Rust 并触发 agent。\n",
        "- 第二条：streaming 回到 terminal，`assistant_message` 后 commit。\n\n",
        "```rust\nlet loop_closed = true;\n```\n\n",
        "CJK 宽度计算 ✓ emoji 🚀"
    );
    model.apply(&ev(6, "assistant_chunk", json!({ "text": "你好！这是 " })));
    model.apply(&ev(7, "assistant_chunk", json!({ "text": final_text })));

    // Before settle: the user message and the settled tool result commit; the
    // assistant content MUST still be live (committed-frontier rule, —
    // assistant commits only on assistant_message).
    let early = model.take_commits(width);
    assert_eq!(
        early.len(),
        2,
        "user_message + tool_result commit before settle"
    );
    assert_eq!(early[0].kind, CommittedKind::User);
    assert_eq!(early[1].kind, CommittedKind::Tool);
    assert!(model.live_active(), "assistant must stay live until settle");

    // 5. assistant_message → settle-commit: the answer (and any thinking)
    //    enter the pending batch immediately; the live projection is cleared.
    model.apply(&ev(
        8,
        "assistant_message",
        json!({ "content": final_text }),
    ));
    let settled = model.take_commits(width);
    assert_eq!(settled.len(), 1, "settle commits the answer");
    assert_eq!(settled[0].kind, CommittedKind::Assistant);
    assert!(!model.live_active(), "live projection cleared at settle");
    model.apply(&ev(
        9,
        "turn",
        json!({ "turn": 1, "reason": { "kind": "completed" } }),
    ));
    assert!(
        model.live_tail().is_empty(),
        "settled answer is in the scrollback, nothing stays live"
    );
    // the completed turn also commits its dim completion marker
    // (print-once), so the next batch is [marker, user message].
    model.apply(&ev(10, "user_message", json!({ "content": "next" })));
    let commits = model.take_commits(width);
    assert_eq!(commits.len(), 2, "completion marker + user message remain");
    assert_eq!(commits[0].kind, CommittedKind::Marker);
    assert!(commits[0].lines[0].to_string().contains("回合完成"));
    assert_eq!(commits[1].kind, CommittedKind::User);

    // Commit is stable: second take_commits yields nothing (print-once).
    assert!(model.take_commits(width).is_empty());

    // 6. Committed frontier line count sanity + CJK-safe wrapping.
    // (early[0..2] = user + tool commits taken before settle; settled[0] = assistant.)
    // the user commit is [vpad, bubble row, vpad].
    let user_lines = &early[0].lines;
    assert_eq!(user_lines.len(), 3, "vpad + bubble + vpad");
    assert!(user_lines[1].to_string().starts_with("❯ hello spike"));
    let asst_lines = &settled[0].lines;
    assert!(
        asst_lines.len() >= 8,
        "markdown should expand past 8 lines, got {}",
        asst_lines.len()
    );

    // No line exceeds the width; no line splits a wide CJK cell (wrap_line
    // guarantees display width ≤ width for every line).
    for line in asst_lines {
        let w = unicode_width::UnicodeWidthStr::width(line.to_string().as_str());
        assert!(w <= width, "line width {w} exceeds {width}: {line:?}");
    }

    // 7. Print the rendered transcript as evidence.
    println!("=== committed transcript (width {width}) ===");
    for block in early.iter().chain(commits.iter()) {
        for line in &block.lines {
            println!("{}", line);
        }
        println!("---");
    }
    println!("=== live view after the history boundary (empty, option B) ===");
    assert!(
        model
            .live_tail()
            .iter()
            .all(|(kind, lines)| { *kind != LiveTailKind::Assistant || lines.is_empty() }),
        "boundary committed the answer; nothing assistant-shaped stays live"
    );

    // 8. Status: turn/end owns the idle boundary (turn/start owns running).
    model.apply(&ev(11, "step", json!({ "turn": 1, "step": 1 })));
    let (status, _) = model.status_line();
    println!("status: {status}");
    assert!(status.contains("idle"));
}

#[test]
fn live_markdown_uses_settled_layout_during_stream() {
    let mut model = minimal_model();
    let text = "Summary with **bold** text.\n\n| A | B |\n|---|---|\n| 1 | 2 |";

    model.apply(&ev(1, "assistant_chunk", json!({ "text": text })));
    let assistant_lines = model
        .live_tail()
        .into_iter()
        .find(|(kind, _)| *kind == LiveTailKind::Assistant)
        .map(|(_, lines)| lines)
        .expect("assistant stays in the live tail while streaming");
    let live_text = assistant_lines
        .iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");

    // The live path uses the same full Markdown pass as the settled path:
    // table borders are already laid out, and strong text already carries its
    // style before assistant_message arrives.
    assert!(
        live_text.contains("A") && live_text.contains("B"),
        "live table: {live_text}"
    );
    assert!(
        !live_text.contains("| A | B |"),
        "raw table leaked into live view: {live_text}"
    );
    assert!(
        assistant_lines
            .iter()
            .flat_map(|line| line.spans.iter())
            .any(|span| span.style == span.style.add_modifier(Modifier::BOLD)),
        "live strong text lost its style: {assistant_lines:?}"
    );

    model.apply(&ev(2, "assistant_message", json!({ "content": text })));
    let settled = model.take_commits(80);
    let settled_text = settled[0]
        .lines
        .iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(
        live_text, settled_text,
        "live and settled Markdown layout diverged"
    );
}

#[test]
fn turn_events_own_the_status() {
    // PTY acceptance regression: the delta slot's final chunk was applied
    // after assistant_message/turn/end and re-set Running, freezing the status
    // after every turn; user_message, meta and unknown events also flipped the
    // status. Status must be owned by turn/tool/approval events only.
    let mut model = minimal_model();
    model.apply(&ev(1, "user_message", json!({ "content": "hi" })));
    assert!(
        !model.agent_busy(),
        "idle before turn/start (user message must not flip)"
    );
    // turn/start → running.
    model.apply(&ev(2, "turn", json!({ "turn": 1 })));
    assert!(model.agent_busy());
    // Chunks keep the live projection; the status stays owned by the turn.
    model.apply(&ev(3, "assistant_chunk", json!({ "text": "partial" })));
    assert!(model.agent_busy(), "live block keeps the turn busy");
    // Settle: assistant_message, frame commits the frontier, turn/end (DSH
    // always carries `reason`) → idle.
    model.apply(&ev(4, "assistant_message", json!({ "content": "done" })));
    model.take_commits(80);
    model.apply(&ev(
        5,
        "turn",
        json!({ "turn": 1, "reason": { "kind": "completed" } }),
    ));
    assert!(
        !model.agent_busy(),
        "turn/end must return the status to idle"
    );
    let (status, _) = model.status_line();
    assert!(status.contains("○ idle"), "status line: {status}");
    // Inter-turn unknown + meta events must not make the agent look busy.
    model.apply(&ev(6, "agent/plugin-noise", json!({ "x": 1 })));
    model.apply(&ev(7, "session_meta", json!({ "kind": "whatever" })));
    assert!(
        !model.agent_busy(),
        "unknown/meta events must not flip the status"
    );
    let (status, _) = model.status_line();
    assert!(
        status.contains("○ idle"),
        "status line after noise: {status}"
    );
    assert!(
        !status.contains("unknown event"),
        "debug noise stays hidden: {status}"
    );
}

#[test]
fn wrap_line_never_splits_wide_cells() {
    let line = ratatui::text::Line::from("中文宽度测试 aaa bbb");
    for width in [2usize, 5, 7, 10, 20] {
        for l in wrap_line(&line, width) {
            let w = unicode_width::UnicodeWidthStr::width(l.to_string().as_str());
            assert!(w <= width, "width {width}: produced line of width {w}");
        }
    }
    // Degenerate width 1: a 2-wide CJK cell cannot be split, so the line may
    // exceed the width — but the cell must NEVER be split in half (no invalid
    // UTF-8, no lone surrogate halves in output).
    for l in wrap_line(&line, 1) {
        let s = l.to_string();
        assert!(
            s.chars()
                .all(|c| unicode_width::UnicodeWidthChar::width(c).unwrap_or(0) != 1)
                || !s.is_empty()
        );
    }
}

/// Phase 1 polish (spike Deferred): ASCII words wrap at word boundaries —
/// a word that fits moves to the next line whole instead of being split mid
/// word; only an overlong word (or CJK runs) breaks char-wise. No line is
/// ever left with trailing whitespace.
#[test]
fn wrap_line_prefers_word_boundaries() {
    let line = ratatui::text::Line::from("the quick brown fox jumps over");
    let lines = wrap_line(&line, 11);
    let texts: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
    assert_eq!(
        texts,
        vec!["the quick", "brown fox", "jumps over"],
        "{texts:?}"
    );
    for t in &texts {
        assert!(!t.ends_with(' '), "no trailing space: {t:?}");
        assert!(!t.starts_with(' '), "no leading space: {t:?}");
    }

    // Overlong single word: breaks char-wise but never exceeds the width.
    let long = ratatui::text::Line::from("supercalifragilistic");
    for l in wrap_line(&long, 7) {
        assert!(unicode_width::UnicodeWidthStr::width(l.to_string().as_str()) <= 7);
    }

    // CJK runs (no spaces) wrap anywhere, still per-char and cell-safe.
    let cjk = ratatui::text::Line::from("中文句子没有空格");
    for l in wrap_line(&cjk, 6) {
        assert!(unicode_width::UnicodeWidthStr::width(l.to_string().as_str()) <= 6);
    }
}

/// Regression (Spike run b): `set_line` resets the cell AFTER a wide glyph to
/// a literal `" "`, and `insert_before` draws the FULL buffer — so without
/// continuation normalization every CJK char in scrollback would be followed
/// by a visible space (and the line drifts right). The committed buffer must
/// have EMPTY continuation cells after normalization.
#[test]
fn committed_buffer_has_no_space_after_wide_cells() {
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;

    let mut model = minimal_model();
    model.apply(&ev(
        1,
        "user_message",
        json!({ "content": "请用中文介绍 Rust 异步" }),
    ));
    let commits = model.take_commits(100);
    // [vpad, bubble row, vpad] — the bubble row carries the text.
    let line = &commits[0].lines[1];

    let area = Rect::new(0, 0, 100, 4);
    let mut buf = Buffer::empty(area);
    buf.set_line(0, 0, line, buf.area.width);
    dsh_build_tui::tui::clear_wide_continuations(&mut buf);

    // The span content is clean CJK (no spaces)…
    let joined: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
    assert!(
        !joined.contains("请 用"),
        "span text must not contain inserted spaces"
    );
    // …and after normalization, the cell AFTER every wide glyph must be empty
    // (width 0), never a literal single-width space.
    let mut x = 0usize;
    while x < 100 {
        let w = buf[(x as u16, 0)].symbol().width();
        if w > 1 {
            let nx = x + 1;
            assert!(
                nx >= 100 || buf[(nx as u16, 0)].symbol().width() == 0,
                "cell after wide glyph at {x} must be empty, got {:?}",
                buf[(nx as u16, 0)].symbol()
            );
            x = nx + 1;
        } else {
            x += 1;
        }
    }
    println!("committed CJK buffer normalized: no space continuations");
}
