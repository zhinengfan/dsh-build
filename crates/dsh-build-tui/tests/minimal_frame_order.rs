//! Minimal frame-order acceptance tests (minimal-first note:
//! `[test: crates/dsh-build-tui/tests/minimal_frame_order.rs]`).
//!
//! Covers the frame pipeline contract (Reference/04 §2, minimal note):
//! - commits (`insert_before`) and the viewport reposition / live redraw all
//!   happen inside ONE synchronized frame, with the commit content written
//!   before the live-region redraw;
//! - a terminal write failure does NOT advance the committed cursor: the
//!   pending blocks stay pending, the frame does not error out, and the next
//!   successful frame commits them exactly once.

use std::io::{self, Write};

use dsh_build_tui::terminal::Terminal;
use ratatui::backend::{Backend, ClearType, WindowSize};
use ratatui::buffer::{Buffer, Cell};
use ratatui::layout::{Position, Rect, Size};
use ratatui::{TerminalOptions, Viewport};
use serde_json::json;

use dsh_build_tui::dto::PresentationEvent;
use dsh_build_tui::tui::{LiveTailKind, TimelineModel, render_frame};

fn minimal_model() -> TimelineModel {
    let mut model = TimelineModel::new();
    model.apply(
        &PresentationEvent::new(u32::MAX, "screen_mode", json!({ "mode": "minimal" }))
            .with_control(true),
    );
    model
}

/// Recording backend: captures every draw (as joined cell symbols) and every
/// raw write (as a truncated string), and can be told to fail the next draw —
/// simulating a terminal write failure mid-frame. The inline terminal emits
/// per-frame cell diffs, so the recording keeps a persistent buffer exactly
/// like a real screen does.
#[derive(Debug)]
struct RecBackend {
    out: Vec<u8>,
    draws: Vec<String>,
    /// Per-draw cell payloads (the diff the backend received), joined — used
    /// to count how many draws actually wrote a given text.
    diff_draws: Vec<String>,
    writes: Vec<String>,
    fail_next_draw: bool,
    fail_on_text: Option<&'static str>,
    buf: Buffer,
}

impl Default for RecBackend {
    fn default() -> Self {
        Self {
            out: Vec::new(),
            draws: Vec::new(),
            diff_draws: Vec::new(),
            writes: Vec::new(),
            fail_next_draw: false,
            fail_on_text: None,
            buf: Buffer::empty(Rect::new(0, 0, 100, 30)),
        }
    }
}

impl RecBackend {
    fn record_draw(&mut self) {
        let buf = &self.buf;
        let mut text = String::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                text.push_str(buf[(x, y)].symbol());
            }
            text.push('\n');
        }
        self.draws.push(text);
    }
}

#[cfg(feature = "scrolling-regions")]
fn scroll_region(
    buf: &mut ratatui::buffer::Buffer,
    region: std::ops::Range<u16>,
    n: u16,
    down: bool,
) {
    let width = buf.area.width as usize;
    let start = (width * region.start.min(buf.area.height) as usize).min(buf.content.len());
    let end = (width * region.end.min(buf.area.height) as usize).min(buf.content.len());
    let cells = width * n as usize;
    if end <= start {
        return;
    }
    if cells >= end - start {
        for cell in &mut buf.content[start..end] {
            *cell = ratatui::buffer::Cell::default();
        }
    } else if down {
        buf.content[start..end].rotate_right(cells);
        for cell in &mut buf.content[start..start + cells] {
            *cell = ratatui::buffer::Cell::default();
        }
    } else {
        buf.content[start..end].rotate_left(cells);
        for cell in &mut buf.content[end - cells..end] {
            *cell = ratatui::buffer::Cell::default();
        }
    }
}

impl Backend for RecBackend {
    type Error = std::io::Error;

    #[cfg(feature = "scrolling-regions")]
    fn scroll_region_up(&mut self, region: std::ops::Range<u16>, n: u16) -> std::io::Result<()> {
        scroll_region(&mut self.buf, region, n, false);
        Ok(())
    }

    #[cfg(feature = "scrolling-regions")]
    fn scroll_region_down(&mut self, region: std::ops::Range<u16>, n: u16) -> std::io::Result<()> {
        scroll_region(&mut self.buf, region, n, true);
        Ok(())
    }
    fn draw<'a, I>(&mut self, content: I) -> io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        if self.fail_next_draw {
            self.fail_next_draw = false;
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "simulated write failure",
            ));
        }
        let content: Vec<_> = content.collect();
        let diff: String = content.iter().map(|(_, _, cell)| cell.symbol()).collect();
        if self
            .fail_on_text
            .is_some_and(|marker| diff.contains(marker))
        {
            self.fail_on_text = None;
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "later chunk failed",
            ));
        }
        for (x, y, cell) in content {
            if x < self.buf.area.width && y < self.buf.area.height {
                self.buf[(x, y)] = cell.clone();
            }
        }
        self.diff_draws.push(diff);
        self.record_draw();
        Ok(())
    }

    fn hide_cursor(&mut self) -> io::Result<()> {
        Ok(())
    }

    fn show_cursor(&mut self) -> io::Result<()> {
        Ok(())
    }

    fn get_cursor_position(&mut self) -> io::Result<Position> {
        Ok(Position::ORIGIN)
    }

    fn set_cursor_position<P: Into<Position>>(&mut self, _position: P) -> io::Result<()> {
        Ok(())
    }

    fn clear(&mut self) -> io::Result<()> {
        self.buf = Buffer::empty(Rect::new(0, 0, 100, 30));
        Ok(())
    }

    fn clear_region(&mut self, _clear_type: ClearType) -> io::Result<()> {
        Ok(())
    }

    fn size(&self) -> io::Result<Size> {
        Ok(Size::new(100, 30))
    }

    fn window_size(&mut self) -> io::Result<WindowSize> {
        Ok(WindowSize {
            columns_rows: Size::new(100, 30),
            pixels: Size::new(0, 0),
        })
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Write for RecBackend {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let text = String::from_utf8_lossy(buf);
        self.writes.push(text.chars().take(120).collect());
        self.out.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn ev(seq: u32, kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn new_terminal(backend: RecBackend) -> Terminal<RecBackend> {
    Terminal::with_options(
        backend,
        TerminalOptions {
            viewport: Viewport::Inline(4),
        },
    )
    .expect("terminal")
}

#[test]
fn terminal_reports_mouse_only_during_resume_picker_or_fullscreen() {
    let mut terminal = new_terminal(RecBackend::default());
    let mut model = minimal_model();
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    let mut state = xai_ratatui_textarea::TextAreaState::default();
    let mut mouse_commands = |model: &mut TimelineModel| {
        render_frame(&mut terminal, model, &mut textarea, &mut state, false).unwrap();
        let output = std::mem::take(&mut terminal.backend_mut().out);
        // DECSET/DECRST 1000 switch button reporting. Mode 1006 sets the SGR
        // format consumed by the actual terminal and crossterm input path.
        let output = String::from_utf8(output).unwrap();
        [1000, 1006].map(|mode| {
            (
                output.matches(&format!("\x1b[?{mode}h")).count(),
                output.matches(&format!("\x1b[?{mode}l")).count(),
            )
        })
    };
    let set_mode = |model: &mut TimelineModel, mode| {
        model.apply(&ev(u32::MAX, "screen_mode", json!({ "mode": mode })).with_control(true));
    };
    let open_picker = |model: &mut TimelineModel| {
        model.apply(&ev(u32::MAX, "resume_picker", json!({ "sessions": [] })).with_control(true));
        assert!(model.resume_picker_open());
    };

    assert_eq!(mouse_commands(&mut model), [(0, 0); 2]);
    open_picker(&mut model);
    assert_eq!(mouse_commands(&mut model), [(1, 0); 2]);
    assert_eq!(mouse_commands(&mut model), [(0, 0); 2]);
    model.close_resume_picker();
    assert_eq!(mouse_commands(&mut model), [(0, 1); 2]);
    assert_eq!(mouse_commands(&mut model), [(0, 0); 2]);

    set_mode(&mut model, "fullscreen");
    assert_eq!(mouse_commands(&mut model), [(1, 0); 2]);
    open_picker(&mut model);
    assert_eq!(mouse_commands(&mut model), [(0, 0); 2]);
    set_mode(&mut model, "minimal");
    assert_eq!(mouse_commands(&mut model), [(0, 0); 2]);
    set_mode(&mut model, "fullscreen");
    assert_eq!(mouse_commands(&mut model), [(0, 0); 2]);
    model.close_resume_picker();
    assert_eq!(mouse_commands(&mut model), [(0, 0); 2]);
    set_mode(&mut model, "minimal");
    assert_eq!(mouse_commands(&mut model), [(0, 1); 2]);
}

#[test]
fn commits_and_live_redraw_happen_in_one_frame_commit_first() {
    let mut terminal = new_terminal(RecBackend::default());
    let mut model = minimal_model();
    model.apply(&ev(
        1,
        "user_message",
        json!({ "content": "frame order probe" }),
    ));
    model.apply(&ev(2, "turn", json!({ "turn": 1 })));

    let mut textarea = xai_ratatui_textarea::TextArea::new();
    let mut textarea_state = xai_ratatui_textarea::TextAreaState::default();

    // headless=true: skip autoresize (no tty queries in tests).
    render_frame(
        &mut terminal,
        &mut model,
        &mut textarea,
        &mut textarea_state,
        true,
    )
    .expect("frame ok");

    let backend = terminal.backend_mut();
    // The committed content was written exactly once (print-once). Count via
    // the full-buffer reconstruction: the scrolling-regions diff path skips
    // unchanged space cells, so diff payloads are not a stable assertion
    // surface.
    let commit_draws = backend
        .diff_draws
        .iter()
        .filter(|d| {
            let t: String = d.chars().filter(|c| !c.is_whitespace()).collect();
            // the Minimal user row is the `❯` bubble.
            t.contains("❯frameorderprobe")
        })
        .count();
    assert_eq!(commit_draws, 1, "commit printed once");

    // The live region redraw (status line / textarea) happened after the commit.
    let commit_idx = backend
        .draws
        .iter()
        .position(|d| d.contains("❯ frame order probe"))
        .expect("commit draw present");
    // The running state now lives on the composer top border (no separate
    // status row while busy), so the live redraw carries the activity label
    // rather than `○ idle`.
    let live_idx = backend
        .draws
        .iter()
        .position(|d| {
            d.contains("▶") || d.contains("运行中") || d.contains("○ idle") || d.contains("running")
        })
        .expect("live status draw present");
    assert!(
        commit_idx < live_idx,
        "commit ({commit_idx}) must precede the live redraw ({live_idx})"
    );

    // The frame acknowledged the commit: the cursor advanced.
    assert!(
        !model.has_pending_commits(),
        "acked after a successful frame"
    );
}

#[test]
fn write_failure_keeps_cursor_and_next_frame_commits_once() {
    let mut terminal = new_terminal(RecBackend::default());
    let mut model = minimal_model();
    model.apply(&ev(1, "user_message", json!({ "content": "retry me" })));

    let mut textarea = xai_ratatui_textarea::TextArea::new();
    let mut textarea_state = xai_ratatui_textarea::TextAreaState::default();

    // Frame 1: the commit write fails. The frame must NOT error out and must
    // NOT ack — the committed cursor stays put.
    terminal.backend_mut().fail_next_draw = true;
    render_frame(
        &mut terminal,
        &mut model,
        &mut textarea,
        &mut textarea_state,
        true,
    )
    .expect("frame survives write failure");
    assert!(
        model.has_pending_commits(),
        "cursor retained after write failure"
    );

    // Frame 2: the write succeeds → the block commits exactly once.
    render_frame(
        &mut terminal,
        &mut model,
        &mut textarea,
        &mut textarea_state,
        true,
    )
    .expect("frame ok");
    assert!(
        !model.has_pending_commits(),
        "acked after the successful frame"
    );
    let commit_draws = terminal
        .backend_mut()
        .diff_draws
        .iter()
        .filter(|d| {
            let t: String = d.chars().filter(|c| !c.is_whitespace()).collect();
            // `❯` bubble row.
            t.contains("❯retryme")
        })
        .count();
    assert_eq!(commit_draws, 1, "committed exactly once across both frames");
}

#[test]
fn multi_block_write_failure_does_not_duplicate_the_first_block() {
    let mut terminal = new_terminal(RecBackend::default());
    let mut model = minimal_model();
    model.apply(&ev(
        1,
        "assistant_chunk",
        json!({ "text": "answer", "thinking": "reasoning" }),
    ));
    model.apply(&ev(
        2,
        "assistant_message",
        json!({ "content": "answer", "thinking": "reasoning" }),
    ));
    // Settle-commit queued Thinking (full text) + answer; the next prompt
    // adds the user message — all three are written as ONE insert_before
    // transaction.
    assert!(model.has_pending_commits(), "settle queued the pair");
    model.apply(&ev(3, "user_message", json!({ "content": "next" })));

    let mut textarea = xai_ratatui_textarea::TextArea::new();
    let mut textarea_state = xai_ratatui_textarea::TextAreaState::default();
    terminal.backend_mut().fail_next_draw = true;
    render_frame(
        &mut terminal,
        &mut model,
        &mut textarea,
        &mut textarea_state,
        true,
    )
    .expect("frame survives multi-block write failure");
    assert!(model.has_pending_commits(), "failed batch remains pending");

    render_frame(
        &mut terminal,
        &mut model,
        &mut textarea,
        &mut textarea_state,
        true,
    )
    .expect("retry frame succeeds");
    assert!(
        !model.has_pending_commits(),
        "whole batch is acked after retry"
    );
    let commit_draws = terminal
        .backend_mut()
        .diff_draws
        .iter()
        .filter(|draw| {
            let t: String = draw.chars().filter(|c| !c.is_whitespace()).collect();
            t.contains("Thinking") && t.contains("reasoning")
        })
        .count();
    let user_draws = terminal
        .backend_mut()
        .diff_draws
        .iter()
        .filter(|draw| {
            let t: String = draw.chars().filter(|c| !c.is_whitespace()).collect();
            // `❯` bubble row.
            t.contains("❯next")
        })
        .count();
    assert_eq!(commit_draws, 1, "Thinking commits once after retry");
    assert_eq!(user_draws, 1, "User commits once after retry");
}

#[test]
fn assistant_message_commits_thinking_and_answer_in_order() {
    // Settle-commit (Grok minimal): the settled
    // Thinking (FULL text — history is static and always open) and the answer
    // enter the native scrollback immediately, Thinking above the answer, in
    // ONE insert_before batch. Nothing stays live; the terminal's own
    // scrollback (wheel) takes over from here.
    let mut terminal = new_terminal(RecBackend::default());
    let mut model = minimal_model();
    model.apply(&PresentationEvent::new(1, "turn", json!({ "turn": 1 })));
    model.apply(&PresentationEvent::new(
        2,
        "assistant_chunk",
        json!({ "text": "partial", "thinking": "first reasoning line\nsecond reasoning line" }),
    ));
    model.apply(&PresentationEvent::new(
        3,
        "assistant_message",
        json!({ "content": "final answer", "thinking": "first reasoning line\nsecond reasoning line" }),
    ));
    model.apply(&PresentationEvent::new(
        4,
        "turn",
        json!({ "turn": 1, "reason": { "kind": "completed" } }),
    ));

    // The settle already queued the pair: full reasoning + answer.
    assert!(model.has_pending_commits(), "settle commits immediately");
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    let mut textarea_state = xai_ratatui_textarea::TextAreaState::default();
    render_frame(
        &mut terminal,
        &mut model,
        &mut textarea,
        &mut textarea_state,
        true,
    )
    .expect("commit frame ok");
    assert!(!model.has_pending_commits(), "settle batch acked");

    // The insert_before batch carries Thinking (full text) above the answer.
    let draw = terminal
        .backend()
        .draws
        .iter()
        .find(|draw| draw.contains("first reasoning line"))
        .expect("thinking committed");
    let thinking_at = draw
        .find("first reasoning line")
        .expect("reasoning committed");
    let answer_at = draw.find("final answer").expect("answer committed");
    assert!(
        thinking_at < answer_at,
        "history order Thinking→answer: {draw}"
    );

    // Nothing stays in the live region after the settle.
    assert!(
        model.live_tail().is_empty(),
        "live region is empty after settle-commit"
    );
}

#[test]
fn streaming_thinking_defaults_expanded_without_advertising_a_tab_binding() {
    // (Grok default): while the turn streams, the
    // thinking is EXPANDED by default — reasoning is visible without Tab.
    // Tab collapses to the one-line control; Tab again re-expands.
    let mut model = minimal_model();
    model.apply(&PresentationEvent::new(1, "turn", json!({ "turn": 1 })));
    model.apply(&PresentationEvent::new(
        2,
        "assistant_chunk",
        json!({ "text": "answer", "thinking": "first reasoning line\nsecond reasoning line" }),
    ));

    // Default: expanded — the full reasoning is live without any toggle.
    assert!(
        model.thinking_expanded(),
        "streaming thinking defaults to expanded"
    );
    let joined = model
        .live_tail()
        .into_iter()
        .flat_map(|(_, lines)| lines.into_iter().map(|line| line.to_string()))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        joined.contains("first reasoning line"),
        "reasoning visible: {joined}"
    );

    // The renderer can still express a collapsed state, but Minimal leaves
    // Tab to completion/input ownership and must not advertise a dead binding.
    model.toggle_thinking();
    assert!(
        !model.thinking_expanded(),
        "renderer collapses the inspector"
    );
    let collapsed = model
        .live_tail()
        .into_iter()
        .flat_map(|(_, lines)| lines.into_iter().map(|line| line.to_string()))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        collapsed.contains("▸ Thinking ·"),
        "collapsed control: {collapsed}"
    );
    assert!(
        !collapsed.contains("Tab"),
        "dead Tab hint leaked: {collapsed}"
    );
    let (status, _) = model.status_line();
    assert!(
        !status.contains("Tab"),
        "dead Tab status hint leaked: {status}"
    );
    model.toggle_thinking();
    assert!(
        model.thinking_expanded(),
        "renderer re-expands the inspector"
    );
}

#[test]
fn boundary_ack_does_not_wipe_the_new_turns_live_chunk() {
    // regression: a fast model can deliver the history-boundary user
    // message and the new turn's first chunk in the SAME ingress drain. The
    // boundary commit batch (Thinking + answer + user message) acks in the
    // same frame; the ack must not reset the live projection the new chunk
    // just activated, or the user never sees that streaming partial.
    let mut terminal = new_terminal(RecBackend::default());
    let mut model = minimal_model();
    model.apply(&PresentationEvent::new(1, "turn", json!({ "turn": 1 })));
    model.apply(&PresentationEvent::new(
        2,
        "assistant_chunk",
        json!({ "text": "old answer", "thinking": "old reasoning" }),
    ));
    model.apply(&PresentationEvent::new(
        3,
        "assistant_message",
        json!({ "content": "old answer", "thinking": "old reasoning" }),
    ));
    model.apply(&PresentationEvent::new(
        4,
        "turn",
        json!({ "turn": 1, "reason": { "kind": "completed" } }),
    ));
    // Same-drain boundary + new chunk (no render in between).
    model.apply(&PresentationEvent::new(
        5,
        "user_message",
        json!({ "content": "next" }),
    ));
    model.apply(&PresentationEvent::new(
        6,
        "assistant_chunk",
        json!({ "text": "fresh partial", "thinking": "fresh reasoning" }),
    ));

    let mut textarea = xai_ratatui_textarea::TextArea::new();
    let mut textarea_state = xai_ratatui_textarea::TextAreaState::default();
    render_frame(
        &mut terminal,
        &mut model,
        &mut textarea,
        &mut textarea_state,
        true,
    )
    .expect("boundary frame renders");
    assert!(!model.has_pending_commits(), "boundary batch acked");
    assert!(
        model
            .live_tail()
            .iter()
            .any(|(kind, lines)| *kind == LiveTailKind::Assistant
                && lines
                    .iter()
                    .any(|line| line.to_string().contains("fresh partial"))),
        "the new turn's live chunk must survive the boundary ack"
    );
}

fn resume_reset(id: &str, generation: u32, pending: bool) -> PresentationEvent {
    ev(
        u32::MAX,
        "session_reset",
        json!({
            "sessionId": id, "generation": generation, "sessionSwitch": true,
            "instance": id, "resumeRequestId": pending.then(|| format!("open-{generation}"))
        }),
    )
    .with_control(true)
}

fn resume_committed(id: &str, generation: u32) -> PresentationEvent {
    ev(
        u32::MAX,
        "resume_complete",
        json!({ "sessionId": id, "generation": generation, "instance": id, "requestId": format!("open-{generation}") }),
    )
    .with_control(true)
}

fn print_frame(terminal: &mut Terminal<RecBackend>, model: &mut TimelineModel) {
    render_frame(
        terminal,
        model,
        &mut xai_ratatui_textarea::TextArea::new(),
        &mut Default::default(),
        true,
    )
    .unwrap();
}

#[test]
fn resume_appends_only_acknowledged_session_deltas_after_success() {
    let mut terminal = new_terminal(RecBackend::default());
    let mut model = minimal_model();
    let a = ev(0, "user_message", json!({ "content": "HISTORY-ALPHA" }));
    let b = ev(0, "user_message", json!({ "content": "HISTORY-BETA" }));
    let late = ev(
        1,
        "assistant_message",
        json!({ "content": "LATE-BACKGROUND-BETA" }),
    );

    model.apply(&resume_reset("A", 0, false));
    model.apply(&a);
    print_frame(&mut terminal, &mut model);

    // A guard rejection leaves the output untouched.
    model.apply(&ev(u32::MAX, "resume_complete", json!({})).with_control(true));
    // Target enqueue succeeded, but a later bind step can still fail.
    model.apply(&resume_reset("B", 1, true));
    model.apply(&b);
    print_frame(&mut terminal, &mut model);
    model.apply(&resume_reset("A", 2, false));
    model.apply(&a);
    model.apply(&ev(u32::MAX, "resume_complete", json!({})).with_control(true));
    print_frame(&mut terminal, &mut model);

    for (id, generation, history) in [
        ("B", 3, &[&b][..]),
        ("A", 4, &[&a][..]),
        ("B", 5, &[&b, &late][..]),
    ] {
        model.apply(&resume_reset(id, generation, true));
        for event in history {
            model.apply(event);
        }
        print_frame(&mut terminal, &mut model);
        model.apply(&resume_committed(id, generation));
        print_frame(&mut terminal, &mut model);
    }

    let output = terminal.backend_mut().diff_draws.join("\n");
    assert_eq!(output.matches("HISTORY-ALPHA").count(), 1, "{output}");
    assert_eq!(output.matches("HISTORY-BETA").count(), 1, "{output}");
    assert_eq!(
        output.matches("LATE-BACKGROUND-BETA").count(),
        1,
        "{output}"
    );
    let separators: Vec<_> = output
        .match_indices("── ")
        .filter_map(|(i, _)| {
            (output[i..].starts_with("── 已切换会话")
                || output[i..].starts_with("── Switched session"))
            .then_some(i)
        })
        .collect();
    assert_eq!(separators.len(), 3, "{output}");
    assert!(separators[0] < output.find("HISTORY-BETA").unwrap());
    assert!(separators[2] < output.find("LATE-BACKGROUND-BETA").unwrap());
}

#[test]
fn partial_ack_tracks_each_block_at_the_same_sequence_across_resume() {
    let mut terminal = new_terminal(RecBackend::default());
    let mut model = minimal_model();
    model.apply(&resume_reset("A", 0, false));
    let assistant = ev(
        0,
        "assistant_message",
        json!({
            "content": "ANSWER-RETRY",
            "thinking": format!("THINKING-ACK\n\n{}", "reasoning\n\n".repeat(45)),
        }),
    );
    model.apply(&assistant);
    terminal.backend_mut().fail_on_text = Some("ANSWER-RETRY");
    print_frame(&mut terminal, &mut model);
    assert_eq!(
        terminal
            .backend_mut()
            .diff_draws
            .join("")
            .matches("THINKING-ACK")
            .count(),
        1
    );
    assert!(model.has_pending_commits(), "the later answer write failed");

    model.apply(&resume_reset("B", 1, true));
    model.apply(&resume_committed("B", 1));
    print_frame(&mut terminal, &mut model);
    model.apply(&resume_reset("A", 2, true));
    model.apply(&assistant);
    model.apply(&resume_committed("A", 2));
    print_frame(&mut terminal, &mut model);
    let output = terminal.backend_mut().diff_draws.join("\n");
    assert_eq!(output.matches("THINKING-ACK").count(), 1, "{output}");
    assert_eq!(output.matches("ANSWER-RETRY").count(), 1, "{output}");
    assert!(!model.has_pending_commits());
}

#[test]
fn unprinted_reasoning_and_new_replacement_remain_eligible() {
    let mut terminal = new_terminal(RecBackend::default());
    let mut model = minimal_model();
    model.apply(&resume_reset("A", 1, false));
    model.apply(
        &ev(
            u32::MAX,
            "display_config",
            json!({
                "items": { "thinking": false }
            }),
        )
        .with_control(true),
    );
    let answer = ev(
        0,
        "assistant_message",
        json!({
            "content": "ORIGINAL-PRINTED", "thinking": "REASONING-ELIGIBLE-LATER"
        }),
    );
    model.apply(&answer);
    print_frame(&mut terminal, &mut model);
    assert!(
        !terminal
            .backend_mut()
            .diff_draws
            .join("")
            .contains("REASONING-ELIGIBLE-LATER")
    );

    model.apply(
        &ev(
            u32::MAX,
            "display_config",
            json!({
                "items": { "thinking": true }
            }),
        )
        .with_control(true),
    );
    model.apply(&resume_reset("B", 2, true));
    model.apply(&resume_committed("B", 2));
    print_frame(&mut terminal, &mut model);
    model.apply(&resume_reset("A", 3, true));
    model.apply(&answer);
    model.apply(&resume_committed("A", 3));
    print_frame(&mut terminal, &mut model);

    let mut replacement = ev(
        1,
        "assistant_message",
        json!({ "content": "REPLACEMENT-BODY" }),
    );
    replacement.surface_op = Some(json!({ "op": "replace", "startSeq": 0, "endSeq": 0 }));
    replacement.source_event_seqs = Some(vec![0]);
    model.apply(&replacement);
    print_frame(&mut terminal, &mut model);
    model.apply(&resume_reset("B", 4, true));
    model.apply(&resume_committed("B", 4));
    print_frame(&mut terminal, &mut model);
    model.apply(&resume_reset("A", 5, true));
    model.apply(&answer);
    model.apply(&replacement);
    model.apply(&resume_committed("A", 5));
    print_frame(&mut terminal, &mut model);

    let output = terminal.backend_mut().diff_draws.join("\n");
    for row in [
        "ORIGINAL-PRINTED",
        "REASONING-ELIGIBLE-LATER",
        "surface replaced",
        "REPLACEMENT-BODY",
    ] {
        assert_eq!(output.matches(row).count(), 1, "{output}");
    }
    assert!(output.find("surface replaced").unwrap() < output.find("REPLACEMENT-BODY").unwrap());
}

#[test]
fn change_summary_is_the_only_file_card_text_in_minimal_and_transcript() {
    for replay in [false, true] {
        let mut model = if replay {
            TimelineModel::new()
        } else {
            minimal_model()
        };
        model.apply(&resume_reset("A", 1, false));
        model.apply(
            &ev(
                u32::MAX,
                "display_config",
                json!({"items":{"unknownFallback":true}}),
            )
            .with_control(true),
        );
        model.apply(&ev(1, "turn", json!({"turn":1,"boundary":"start"})));
        model.apply(&ev(
            2,
            "turn",
            json!({
                "turn":1,"boundary":"end","reason":{"kind":"completed"},
                "changes":{"token":"session-token","seq":1,"turn":1,"snapshot":true,
                    "total":4,"added":123,"deleted":2,"files":[{
                    "display":"private-name","previewable":true,"added":1,"deleted":1,
                    "presented":false,"binary":false,"oversized":false
                }]}
            }),
        ));
        if replay {
            model.apply(&ev(u32::MAX, "screen_mode", json!({"mode":"minimal"})).with_control(true));
        }
        let commits = model
            .take_commits(100)
            .into_iter()
            .flat_map(|b| b.lines)
            .collect::<Vec<_>>();
        for lines in [commits, model.session_transcript_lines(100)] {
            let text = lines
                .iter()
                .map(|line| line.to_string())
                .collect::<String>();
            assert_eq!(text.matches("+123 -2").count(), 1, "{text}");
            assert!(
                !text.contains("private-name") && !text.contains("session-token"),
                "{text}"
            );
        }
    }
}

#[test]
fn late_changes_emit_one_minimal_summary_without_repeating_the_abort() {
    let mut model = minimal_model();
    model.apply(&resume_reset("A", 1, false));
    model.apply(&ev(1, "turn", json!({"turn":1,"boundary":"start"})));
    model.apply(&ev(
        2,
        "turn",
        json!({"turn":1,"boundary":"end","reason":{"kind":"aborted"}}),
    ));
    model.apply(&ev(
        3,
        "workspace_changes",
        json!({"turn":1,"targetSeq":2,
        "changes":{"token":"private-token","seq":3,"turn":1,"snapshot":true,
        "total":4,"added":123,"deleted":2,"files":[]}}),
    ));
    for mode in ["fullscreen", "minimal"] {
        model.apply(&ev(u32::MAX, "screen_mode", json!({"mode":mode})).with_control(true));
    }
    let commits = model
        .take_commits(100)
        .into_iter()
        .flat_map(|b| b.lines)
        .collect::<Vec<_>>();
    for lines in [commits, model.session_transcript_lines(100)] {
        let text = lines
            .iter()
            .map(|line| line.to_string())
            .collect::<String>();
        assert_eq!(text.matches("+123 -2").count(), 1, "{text}");
        assert!(!text.contains("private-token"), "{text}");
    }
}
