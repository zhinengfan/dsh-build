//! Screen-cell geometry checks for default group headers across carry and folds.

use std::io::{self, Write};

use ratatui::backend::{Backend, ClearType, WindowSize};
use ratatui::buffer::{Buffer, Cell};
use ratatui::layout::{Position, Rect, Size};
use ratatui::{TerminalOptions, Viewport};
use serde_json::json;
use xai_ratatui_textarea::{TextArea, TextAreaState};

use dsh_build_tui::dto::{PresentationEvent, kind};
use dsh_build_tui::fullscreen::FullscreenFocus;
use dsh_build_tui::i18n::{Locale, set_locale};
use dsh_build_tui::terminal::Terminal;
use dsh_build_tui::tui::{TimelineModel, render_frame};

struct FrameBackend {
    buf: Buffer,
}

impl FrameBackend {
    fn new(width: u16, height: u16) -> Self {
        Self {
            buf: Buffer::empty(Rect::new(0, 0, width, height)),
        }
    }
}

impl Backend for FrameBackend {
    type Error = io::Error;

    fn draw<'a, I>(&mut self, content: I) -> io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        for (x, y, cell) in content {
            if x < self.buf.area.width && y < self.buf.area.height {
                self.buf[(x, y)] = cell.clone();
            }
        }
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
    fn set_cursor_position<P: Into<Position>>(&mut self, _p: P) -> io::Result<()> {
        Ok(())
    }
    fn clear(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn clear_region(&mut self, _ct: ClearType) -> io::Result<()> {
        Ok(())
    }
    fn size(&self) -> io::Result<Size> {
        Ok(Size::new(self.buf.area.width, self.buf.area.height))
    }
    fn window_size(&mut self) -> io::Result<WindowSize> {
        Ok(WindowSize {
            columns_rows: Size::new(self.buf.area.width, self.buf.area.height),
            pixels: Size::new(0, 0),
        })
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Write for FrameBackend {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct Frame {
    buf: Buffer,
    rows: Vec<String>,
}

fn render(model: &mut TimelineModel, width: u16, height: u16) -> Frame {
    let backend = FrameBackend::new(width, height);
    let mut terminal = Terminal::with_options(
        backend,
        TerminalOptions {
            viewport: Viewport::Fullscreen,
        },
    )
    .expect("terminal");
    let mut textarea = TextArea::new();
    let mut state = TextAreaState::default();
    render_frame(&mut terminal, model, &mut textarea, &mut state, true).expect("frame");
    let backend = terminal.backend();
    let buf = backend.buf.clone();
    let mut rows = Vec::new();
    for y in 0..height {
        let mut row = String::new();
        let mut x = 0u16;
        while x < width {
            let cell = &buf[(x, y)];
            row.push_str(cell.symbol());
            let cell_width = unicode_width::UnicodeWidthStr::width(cell.symbol()).max(1);
            x += cell_width as u16;
        }
        rows.push(row.trim_end().to_string());
    }
    Frame { buf, rows }
}

impl Frame {
    fn find_row(&self, needle: &str) -> usize {
        self.rows
            .iter()
            .position(|row| row.contains(needle))
            .unwrap_or_else(|| panic!("row with {needle:?} missing:\n{}", self.rows.join("\n")))
    }

    fn col_of(&self, row: usize, needle: &str) -> usize {
        let width = self.buf.area.width as usize;
        for start in 0..width {
            let mut x = start;
            let mut matched = true;
            for ch in needle.chars() {
                if x >= width || self.buf[(x as u16, row as u16)].symbol() != ch.to_string() {
                    matched = false;
                    break;
                }
                x += unicode_width::UnicodeWidthChar::width(ch).unwrap_or(1);
            }
            if matched {
                return start;
            }
        }
        panic!("{needle:?} missing on row {row}: {:?}", self.rows[row]);
    }

    fn all_cols_of(&self, row: usize, needle: &str) -> Vec<usize> {
        let width = self.buf.area.width as usize;
        let mut cols = Vec::new();
        let mut x = 0usize;
        while x < width {
            let mut probe = x;
            let mut matched = true;
            for ch in needle.chars() {
                if probe >= width || self.buf[(probe as u16, row as u16)].symbol() != ch.to_string()
                {
                    matched = false;
                    break;
                }
                probe += unicode_width::UnicodeWidthChar::width(ch).unwrap_or(1);
            }
            if matched {
                cols.push(x);
                x = probe;
            } else {
                x += 1;
            }
        }
        cols
    }
}

fn control(kind_name: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(u32::MAX, kind_name, payload).with_control(true)
}

fn ev(seq: u32, kind_name: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind_name, payload)
}

fn setup(model: &mut TimelineModel) {
    model.apply(&control(
        kind::CHAT_START,
        json!({"sessionId": "group-geometry", "generation": 1, "cwd": "/repo"}),
    ));
    model.apply(&control(kind::SCREEN_MODE, json!({"mode": "fullscreen"})));
    model.apply(&control(
        kind::DISPLAY_CONFIG,
        json!({
            "preset": "default",
            "items": {
                "user": true, "assistant": true, "thinking": true, "tools": true,
                "mergeTools": true, "stepBoundary": false, "turnBoundary": true,
                "turnTiming": true, "toolTiming": false, "turnUsage": false,
                "messageClock": false, "contextInjection": false, "compaction": true,
                "requestRoute": false, "sessionLifecycle": false,
                "unknownFallback": false, "notifications": false
            }
        }),
    ));
    model.apply(&ev(1, kind::TURN, json!({"turn": 1, "boundary": "start"})));
    model.apply(&ev(
        2,
        kind::USER_MESSAGE,
        json!({"content": "carry check"}),
    ));
}

fn read_call(seq: u32, id: &str) -> PresentationEvent {
    ev(
        seq,
        kind::TOOL_CALL,
        json!({
            "turn": 1, "step": 1, "callId": id, "name": "read",
            "view": {"card": "read", "title": format!("Read src/{id}.rs"), "path": format!("src/{id}.rs")}
        }),
    )
}

fn with_nine_and_mixed(model: &mut TimelineModel) -> u32 {
    let mut seq = 3u32;
    for i in 0..9u32 {
        model.apply(&read_call(seq, &format!("r{i}")));
        seq += 1;
    }
    model.apply(&ev(
        seq,
        kind::TOOL_CALL,
        json!({
            "turn": 1, "step": 1, "callId": "b1", "name": "bash",
            "view": {"card": "terminal", "title": "echo columns"}
        }),
    ));
    seq += 1;
    model.apply(&ev(
        seq,
        kind::TOOL_CALL,
        json!({
            "turn": 1, "step": 1, "callId": "e1", "name": "edit",
            "view": {"card": "diff", "title": "Edit src/e.rs"}
        }),
    ));
    seq + 1
}

#[test]
fn carry_keeps_type_and_operator_columns_in_folded_and_expanded_headers() {
    let cases = [
        (Locale::Zh, "读取", "执行", "修改"),
        (Locale::En, "Read", "Run", "Edit"),
    ];
    for (locale, read, run, edit) in cases {
        set_locale(locale);
        for (width, height) in [(120u16, 32u16), (44, 16)] {
            let mut model = TimelineModel::new();
            setup(&mut model);
            let mut seq = with_nine_and_mixed(&mut model);
            let f9 = render(&mut model, width, height);
            let row9 = f9.find_row(read);
            let cols9 = (
                f9.col_of(row9, read),
                f9.col_of(row9, "×"),
                f9.col_of(row9, run),
                f9.all_cols_of(row9, "×"),
                f9.col_of(row9, edit),
                f9.col_of(row9, "9"),
            );
            assert_eq!(f9.rows.iter().filter(|r| r.contains(read)).count(), 1);

            model.apply(&read_call(seq, "r9"));
            seq += 1;
            let f10 = render(&mut model, width, height);
            let row10 = f10.find_row(read);
            let cols10 = (
                f10.col_of(row10, read),
                f10.col_of(row10, "×"),
                f10.col_of(row10, run),
                f10.all_cols_of(row10, "×"),
                f10.col_of(row10, edit),
                f10.col_of(row10, "10"),
            );
            assert_eq!(
                cols9.0, cols10.0,
                "type label shifted: {cols9:?} {cols10:?}"
            );
            assert_eq!(cols9.1, cols10.1, "operator shifted: {cols9:?} {cols10:?}");
            assert_eq!(
                cols9.2, cols10.2,
                "later type shifted: {cols9:?} {cols10:?}"
            );
            assert_eq!(
                cols9.3, cols10.3,
                "all operators shifted: {cols9:?} {cols10:?}"
            );
            assert_eq!(cols9.4, cols10.4, "last type shifted: {cols9:?} {cols10:?}");
            assert_eq!(
                cols9.5, cols10.5,
                "count start shifted: {cols9:?} {cols10:?}"
            );

            // Expanded primary and secondary headers keep their columns too.
            let mut expanded = TimelineModel::new();
            setup(&mut expanded);
            let mut eseq = with_nine_and_mixed(&mut expanded);
            expanded
                .fullscreen_mut()
                .set_focus(FullscreenFocus::Timeline);
            expanded.fullscreen_mut().jump_end();
            expanded.fullscreen_mut().toggle_selected_fold();
            let e9 = render(&mut expanded, width, height);
            let erow9 = e9.find_row(read);
            let ecols9 = (
                e9.col_of(erow9, read),
                e9.col_of(erow9, run),
                e9.col_of(erow9, edit),
                e9.col_of(erow9, "9"),
            );
            expanded.apply(&read_call(eseq, "r9"));
            eseq += 1;
            let e10 = render(&mut expanded, width, height);
            let erow10 = e10.find_row(read);
            let ecols10 = (
                e10.col_of(erow10, read),
                e10.col_of(erow10, run),
                e10.col_of(erow10, edit),
                e10.col_of(erow10, "10"),
            );
            assert_eq!(ecols9, ecols10, "expanded primary header shifted");

            let nested_row = e10
                .rows
                .iter()
                .position(|row| row.contains("×") && row.contains("src/r0.rs"))
                .expect("nested read group row");
            let nested_run = e9
                .rows
                .iter()
                .position(|row| row.contains("×") && row.contains("src/r0.rs"))
                .expect("nested read group row before carry");
            assert_eq!(
                e9.col_of(nested_run, "×"),
                e10.col_of(nested_row, "×"),
                "secondary operator shifted"
            );
            assert_eq!(
                e9.col_of(nested_run, "src/r0.rs"),
                e10.col_of(nested_row, "src/r0.rs"),
                "secondary target column shifted"
            );
        }
    }
    set_locale(Locale::Zh);
}

#[test]
fn long_type_header_truncates_to_one_row_without_wrapping() {
    let mut model = TimelineModel::new();
    setup(&mut model);
    let mut seq = 3u32;
    for (name, call_view, result_view) in [
        (
            "read",
            json!({"card": "read", "path": "a"}),
            json!({"card": "read", "path": "a", "lines": []}),
        ),
        (
            "write_file",
            json!({"card": "generic", "title": "w"}),
            json!({"card": "generic", "content": [{"type": "text", "text": "ok"}]}),
        ),
        (
            "edit",
            json!({"card": "diff"}),
            json!({"card": "diff", "diffs": []}),
        ),
        (
            "bash",
            json!({"card": "terminal", "title": "run"}),
            json!({"card": "terminal", "title": "run", "output": "ok", "exitCode": 0}),
        ),
        (
            "glob",
            json!({"card": "generic", "kind": "search"}),
            json!({"card": "search", "shape": "paths", "paths": ["a"], "total": 1}),
        ),
    ] {
        model.apply(&ev(
            seq,
            kind::TOOL_CALL,
            json!({"callId": format!("c{seq}"), "name": name, "isError": false, "view": call_view}),
        ));
        seq += 1;
        model.apply(&ev(seq, kind::TOOL_RESULT, json!({"callId": format!("c{}", seq - 1), "name": name, "isError": false, "view": result_view})));
        seq += 1;
    }
    let narrow = render(&mut model, 44, 16);
    let headers: Vec<usize> = narrow
        .rows
        .iter()
        .enumerate()
        .filter(|(_, row)| row.contains("读取") || row.contains("执行"))
        .map(|(index, _)| index)
        .collect();
    assert_eq!(
        headers.len(),
        1,
        "header must stay one row: {:?}",
        narrow.rows
    );
    assert!(narrow.rows[headers[0]].contains('…') || narrow.rows[headers[0]].len() < 44);
    assert!(narrow.rows.iter().all(|row| row.chars().count() <= 44));
}

#[test]
fn hundred_carry_keeps_mixed_type_columns_in_folded_and_expanded_headers() {
    let cases = [
        (Locale::Zh, "读取", "执行", "修改"),
        (Locale::En, "Read", "Run", "Edit"),
    ];
    for (locale, read, run, edit) in cases {
        set_locale(locale);
        for (width, height) in [(120u16, 32u16), (44, 16)] {
            // Folded 99 -> 100.
            let mut folded = TimelineModel::new();
            setup(&mut folded);
            let mut seq = with_ninety_nine_and_mixed(&mut folded);
            let f99 = render(&mut folded, width, height);
            let row99 = f99.find_row(read);
            let cols99 = (
                f99.col_of(row99, read),
                f99.col_of(row99, run),
                f99.col_of(row99, edit),
                f99.all_cols_of(row99, "×"),
            );
            assert_eq!(
                f99.rows
                    .iter()
                    .filter(|r| r.contains(&format!("{read} ×")))
                    .count(),
                1,
                "width={width} locale={locale:?}: collapsed 99 header rows"
            );
            assert!(
                f99.rows[row99].contains("99") && f99.rows[row99].contains("100") == false,
                "{:?}",
                f99.rows[row99]
            );
            folded.apply(&read_call(seq, "r99"));
            seq += 1;
            let f100 = render(&mut folded, width, height);
            let row100 = f100.find_row(read);
            let cols100 = (
                f100.col_of(row100, read),
                f100.col_of(row100, run),
                f100.col_of(row100, edit),
                f100.all_cols_of(row100, "×"),
            );
            assert_eq!(
                f100.rows
                    .iter()
                    .filter(|r| r.contains(&format!("{read} ×")))
                    .count(),
                1,
                "width={width} locale={locale:?}: collapsed 100 header rows"
            );
            assert!(f100.rows[row100].contains("100"), "{:?}", f100.rows[row100]);
            assert_eq!(
                cols99, cols100,
                "folded 99->100 shifted columns: width={width} locale={locale:?}"
            );
            assert!(
                f100.rows
                    .iter()
                    .all(|r| unicode_width::UnicodeWidthStr::width(r.as_str()) <= width as usize),
                "width={width}: header overflow"
            );

            // Expanded 99 -> 100 primary header carries the same columns.
            let mut expanded = TimelineModel::new();
            setup(&mut expanded);
            let mut eseq = with_ninety_nine_and_mixed(&mut expanded);
            expanded
                .fullscreen_mut()
                .set_focus(FullscreenFocus::Timeline);
            expanded.fullscreen_mut().jump_end();
            expanded.fullscreen_mut().toggle_selected_fold();
            let e99 = render(&mut expanded, width, height);
            let erow99 = e99.find_row(read);
            let ecols99 = (
                e99.col_of(erow99, read),
                e99.col_of(erow99, run),
                e99.col_of(erow99, edit),
                e99.all_cols_of(erow99, "×"),
            );
            assert!(
                e99.rows[erow99].contains(&format!("▾ {read} ×")),
                "{:?}",
                e99.rows[erow99]
            );
            expanded.apply(&read_call(eseq, "r99"));
            eseq += 1;
            let e100 = render(&mut expanded, width, height);
            let erow100 = e100.find_row(read);
            let ecols100 = (
                e100.col_of(erow100, read),
                e100.col_of(erow100, run),
                e100.col_of(erow100, edit),
                e100.all_cols_of(erow100, "×"),
            );
            assert!(
                e100.rows[erow100].contains("100"),
                "{:?}",
                e100.rows[erow100]
            );
            assert_eq!(
                ecols99, ecols100,
                "expanded 99->100 shifted columns: width={width} locale={locale:?}"
            );
            assert_eq!(
                e100.rows
                    .iter()
                    .filter(|r| r.contains(&format!("▾ {read} ×")))
                    .count(),
                1,
                "width={width}: expanded primary header must stay one row"
            );
        }
    }
    set_locale(Locale::Zh);
}

fn with_ninety_nine_and_mixed(model: &mut TimelineModel) -> u32 {
    let mut seq = 3u32;
    for i in 0..99u32 {
        model.apply(&read_call(seq, &format!("r{i}")));
        seq += 1;
    }
    model.apply(&ev(
        seq,
        kind::TOOL_CALL,
        json!({
            "turn": 1, "step": 1, "callId": "b1", "name": "bash",
            "view": {"card": "terminal", "title": "echo columns"}
        }),
    ));
    seq += 1;
    model.apply(&ev(
        seq,
        kind::TOOL_CALL,
        json!({
            "turn": 1, "step": 1, "callId": "e1", "name": "edit",
            "view": {"card": "diff", "title": "Edit src/e.rs"}
        }),
    ));
    seq + 1
}

#[test]
fn only_the_live_member_moves_and_retry_stops_the_thought() {
    set_locale(Locale::En);
    let mut model = TimelineModel::new();
    setup(&mut model);
    model.apply(&read_call(3, "reader"));
    model.apply(&ev(
        4,
        kind::TOOL_CALL,
        json!({"callId":"writer","name":"write"}),
    ));
    model.apply(
        &ev(
            5,
            kind::APPROVAL_REQUEST,
            json!({"revision":1,"requestId":"r","callId":"writer","toolName":"write"}),
        )
        .with_control(true)
        .with_session_address("group-geometry"),
    );
    let frame = render(&mut model, 100, 28);
    let row = &frame.rows[frame.find_row("Read ×")];
    assert!(!row.contains("Approve") && !row.contains('▸'), "{row}");
    model.apply(&ev(
        6,
        kind::TOOL_RESULT,
        json!({"callId":"reader","name":"read","isError":false}),
    ));
    let frame = render(&mut model, 100, 28);
    assert!(frame.rows[frame.find_row("Read ×")].contains('▸'));
    model.apply(
        &ev(
            7,
            kind::APPROVAL_DECIDED,
            json!({"revision":1,"callId":"writer","requestId":"r","outcome":"allowed-once"}),
        )
        .with_control(true)
        .with_session_address("group-geometry"),
    );
    model.apply(&ev(
        8,
        kind::TOOL_RESULT,
        json!({"callId":"writer","name":"write","isError":false}),
    ));
    model.apply(&ev(
        9,
        kind::ASSISTANT_CHUNK,
        json!({"thinking":"checking"}),
    ));
    model.apply(&ev(10, kind::LLM_RETRY, json!({"failure":"busy"})));
    let frame = render(&mut model, 100, 28);
    let row = &frame.rows[frame.find_row("Thought ×")];
    assert!(row.contains('▸') && row.contains("Retrying"), "{row}");
    model.apply(&ev(11, kind::LLM_RETRY_STARTED, json!({})));
    let frame = render(&mut model, 100, 28);
    let row = &frame.rows[frame.find_row("Thought ×")];
    assert!(!row.contains('▸') && !row.contains("Retrying"), "{row}");
}

#[test]
fn narrow_summary_keeps_the_active_segment_and_counts_omitted_calls() {
    set_locale(Locale::En);
    let mut model = TimelineModel::new();
    setup(&mut model);
    let mut seq = 3;
    for name in [
        "todo_write",
        "job_list",
        "job_output",
        "job_kill",
        "get_goal",
        "mcp__a__b",
        "probe",
        "extra",
        "read",
    ] {
        let id = seq.to_string();
        model.apply(&ev(seq, kind::TOOL_CALL, json!({"callId":id,"name":name})));
        model.apply(&ev(
            seq + 1,
            kind::TOOL_RESULT,
            json!({"callId":id,"name":name,"isError":false}),
        ));
        seq += 2;
    }
    model.apply(&ev(seq, kind::ASSISTANT_CHUNK, json!({"thinking":"one"})));
    model.apply(&ev(
        seq + 1,
        kind::ASSISTANT_CHUNK,
        json!({"thinking":"one more"}),
    ));
    let frame = render(&mut model, 44, 7);
    let row = &frame.rows[frame.find_row("Thought ×")];
    assert!(row.contains("Task × 1 · … +8 more · Thought × 1"), "{row}");
}

fn approval_key(model: &mut TimelineModel, code: crossterm::event::KeyCode) -> Option<String> {
    use crossterm::event::{KeyEvent, KeyModifiers};
    dsh_build_tui::tui::handle_approval_key(&KeyEvent::new(code, KeyModifiers::NONE), model)
        .and_then(|action| action.approval_key)
}

fn group(model: &mut TimelineModel, width: u16, text: &str) -> String {
    let frame = render(model, width, 18);
    frame.rows[frame.find_row(text)].clone()
}

#[test]
fn decisions_follow_request_ids_while_keys_follow_the_front_card() {
    use crossterm::event::KeyCode::*;
    set_locale(Locale::En);
    let mut m = TimelineModel::new();
    setup(&mut m);
    for (seq, id) in [(3, "a"), (5, "b"), (7, "c")] {
        m.apply(&read_call(seq, id));
        m.apply(
            &ev(
                seq + 1,
                kind::APPROVAL_REQUEST,
                json!({"revision":1,"requestId":format!("req-{id}"),"toolName":"read","callId":id}),
            )
            .with_control(true)
            .with_session_address("group-geometry"),
        );
    }
    let row = group(&mut m, 80, "Read ×");
    assert!(row.contains("▸") && row.contains("Approve"), "{row}");
    approval_key(&mut m, Esc);
    for (seq, id) in [
        (9, json!("req-b")),
        (10, json!("unknown")),
        (11, json!(null)),
    ] {
        m.apply(
            &ev(
                seq,
                kind::APPROVAL_DECIDED,
                json!({"revision":1,"callId":"b","requestId":id,"outcome":"cancelled"}),
            )
            .with_control(true)
            .with_session_address("group-geometry"),
        );
        assert!(m.blocking_parked());
    }
    m.apply(
        &ev(
            12,
            kind::APPROVAL_DECIDED,
            json!({"revision":1,"callId":"a","requestId":"req-a","outcome":"rejected"}),
        )
        .with_control(true)
        .with_session_address("group-geometry"),
    );
    assert!(
        m.blocking_parked(),
        "settling one parked card leaves the group parked"
    );
    let shared = dsh_build_tui::tui::SharedState::new();
    let mut editor = xai_ratatui_textarea::TextArea::new();
    dsh_build_tui::tui::handle_key(
        &crossterm::event::KeyEvent::new(Tab, crossterm::event::KeyModifiers::NONE),
        &shared,
        &mut editor,
        &mut m,
    );
    assert_eq!(approval_key(&mut m, Enter).as_deref(), Some("c"));
    let row = group(&mut m, 80, "Read ×");
    assert!(row.contains("▸") && !row.contains("Approve"), "{row}");
    m.apply(
        &ev(
            13,
            kind::APPROVAL_DECIDED,
            json!({"revision":1,"callId":"c","requestId":"req-c","outcome":"allowed-once"}),
        )
        .with_control(true)
        .with_session_address("group-geometry"),
    );
    assert!(!m.has_pending_approval());
    assert!(!group(&mut m, 80, "Read ×").contains("▸"));
    m.apply(&ev(
        14,
        kind::TOOL_RESULT,
        json!({"callId":"c","name":"read","turn":1,"step":1}),
    ));
    assert!(group(&mut m, 80, "Read ×").contains("▸"));
}

#[test]
fn missing_or_repeated_call_identity_never_marks_an_unrelated_tool() {
    use crossterm::event::KeyCode::*;
    set_locale(Locale::En);
    for call in [json!(null), json!("a")] {
        let mut m = TimelineModel::new();
        setup(&mut m);
        m.apply(&read_call(3, "a"));
        m.apply(&read_call(4, "a"));
        m.apply(
            &ev(
                5,
                kind::APPROVAL_REQUEST,
                json!({"revision":1,"requestId":"first","toolName":"read","callId":call}),
            )
            .with_control(true)
            .with_session_address("group-geometry"),
        );
        approval_key(&mut m, Esc);
        let row = group(&mut m, 80, "Read ×");
        assert!(
            !row.contains("Approve"),
            "ambiguous requests cannot mark a tool: {row}"
        );
        m.apply(&ev(
            6,
            kind::TOOL_CALL,
            json!({"name":"bash","callId":"other"}),
        ));
        assert!(!group(&mut m, 80, "Read ×").contains("▸"));
        m.reset_session_projection();
        assert!(!m.has_pending_approval());
    }
}

#[test]
fn expanded_default_reserves_space_for_the_live_tool_status() {
    use crossterm::event::KeyCode::*;
    set_locale(Locale::En);
    let mut m = TimelineModel::new();
    setup(&mut m);
    m.apply(&read_call(3, "a"));
    m.fullscreen_mut().jump_end();
    m.fullscreen_mut().toggle_selected_fold();
    for width in [44, 100] {
        let row = group(&mut m, width, "a.rs");
        assert!(row.contains("running"), "{row}");
    }
    m.apply(
        &ev(
            4,
            kind::APPROVAL_REQUEST,
            json!({"revision":1,"requestId":"req","toolName":"read"}),
        )
        .with_control(true)
        .with_session_address("group-geometry"),
    );
    approval_key(&mut m, Esc);
    let row = group(&mut m, 44, "a.rs");
    assert!(row.contains("running") && !row.contains("Approve"), "{row}");
}

#[test]
fn restored_retry_uses_terminal_width_and_clears_on_delta() {
    for (locale, label, short, long) in [
        (Locale::Zh, "思考 ×", "重试", "将重试"),
        (Locale::En, "Thought ×", "Retry", "Retrying"),
    ] {
        set_locale(locale);
        let mut m = TimelineModel::new();
        setup(&mut m);
        m.apply(&ev(3, kind::ASSISTANT_CHUNK, json!({"thinking":"partial"})));
        m.apply(&ev(
            4,
            kind::LLM_RETRY,
            json!({"failure":{"message":"busy"}}),
        ));
        let live = group(&mut m, 49, label);
        assert!(live.contains(long));
        let history = m.take_pure_history();
        m.reset_session_projection();
        m.restore_pure_history(history);
        assert_eq!(group(&mut m, 49, label), live);
        for width in [44, 48] {
            let row = group(&mut m, width, label);
            assert!(row.contains(short) && !row.contains(long), "{row}");
        }
        m.apply(&ev(5, kind::LLM_RETRY_STARTED, json!({})));
        assert!(!group(&mut m, 49, label).contains(short));
    }
}

#[test]
fn duplicate_bridge_keys_do_not_answer_another_request() {
    use crossterm::event::KeyCode::*;
    for call in [json!("same"), json!(null)] {
        let mut model = TimelineModel::new();
        setup(&mut model);
        for (seq, id) in [(3, "first"), (4, "second")] {
            model.apply(
                &ev(
                    seq,
                    kind::APPROVAL_REQUEST,
                    json!({"revision":1,"toolName":"read","requestId":id,"callId":call}),
                )
                .with_control(true)
                .with_session_address("group-geometry"),
            );
        }
        assert!(model.is_stashable(), "the pure fold contains no request");
        let decide = |model: &mut TimelineModel, code| {
            dsh_build_tui::tui::handle_approval_key(
                &crossterm::event::KeyEvent::new(code, crossterm::event::KeyModifiers::NONE),
                model,
            )
        };
        let first = decide(&mut model, Enter).unwrap();
        assert_eq!(first.request_id.as_deref(), Some("first"));
        assert_eq!(first.approval_key.as_deref(), call.as_str());
        for key in [Char(' '), Char('1'), Char('2')] {
            assert!(decide(&mut model, key).is_none());
        }
        model.apply(
            &ev(
                5,
                kind::APPROVAL_DECIDED,
                json!({"revision":1,"requestId":"first","callId":call,"outcome":"allowed-once"}),
            )
            .with_control(true)
            .with_session_address("group-geometry"),
        );
        let second = decide(&mut model, Char('2')).unwrap();
        assert_eq!(second.request_id.as_deref(), Some("second"));
        assert_eq!(second.approval_key.as_deref(), call.as_str());
        model.apply(&ev(
            6,
            kind::TURN,
            json!({"turn":1,"reason":{"kind":"cancelled"}}),
        ));
        assert!(
            model.has_pending_approval(),
            "a log entry cannot settle the callback"
        );
        model.apply(
            &ev(
                7,
                kind::APPROVAL_DECIDED,
                json!({"revision":1,"requestId":"second","callId":call,"outcome":"rejected"}),
            )
            .with_control(true)
            .with_session_address("group-geometry"),
        );
        assert!(!model.has_pending_approval());
        assert_eq!(approval_key(&mut model, Enter), None);
    }
}

#[test]
fn retry_replay_and_cancel_do_not_create_or_restart_thoughts() {
    set_locale(Locale::En);
    let mut model = TimelineModel::new();
    setup(&mut model);
    model.begin_history_batch_fold();
    model.apply(&ev(3, kind::LLM_RETRY, json!({"failure":"busy"})));
    model.end_history_batch_fold();
    assert!(
        !render(&mut model, 80, 18)
            .rows
            .iter()
            .any(|row| row.contains("Thought ×"))
    );
    model.apply(&ev(4, kind::LLM_RETRY_STARTED, json!({})));
    model.begin_history_batch_fold();
    model.apply(&ev(5, kind::ASSISTANT_CHUNK, json!({"thinking":"check"})));
    model.apply(&ev(6, kind::LLM_RETRY, json!({"failure":"busy"})));
    model.end_history_batch_fold();
    assert!(group(&mut model, 80, "Thought ×").contains("Retrying"));
    model.apply_history_delta(
        &[
            ev(
                7,
                kind::TURN,
                json!({"turn":1,"reason":{"kind":"cancelled"}}),
            ),
            ev(8, kind::TURN, json!({"turn":2})),
        ],
        6,
    );
    assert!(model.fullscreen().retrying().is_none());
    let row = group(&mut model, 80, "Thought ×");
    assert!(row.contains('▸') && !row.contains("Retrying"), "{row}");
}

#[test]
fn replay_rejects_a_repeated_call_id_even_for_distinct_tools() {
    use crossterm::event::KeyCode::*;
    set_locale(Locale::En);
    let mut model = TimelineModel::new();
    setup(&mut model);
    model.begin_history_batch_fold();
    model.apply(&read_call(3, "shared"));
    model.apply(&ev(
        4,
        kind::TOOL_CALL,
        json!({"name":"bash","callId":"shared","view":{"card":"terminal","title":"echo hi"}}),
    ));
    model.apply(
        &ev(
            5,
            kind::APPROVAL_REQUEST,
            json!({"revision":1,"requestId":"pending","toolName":"read","callId":"shared"}),
        )
        .with_control(true)
        .with_session_address("group-geometry"),
    );
    model.end_history_batch_fold();
    let row = group(&mut model, 100, "Read ×");
    assert!(!row.contains("Approve") && !row.contains("▸"), "{row}");
    model.apply(&control(kind::QUESTION,json!({"revision":1,"phase":"blocking","requestId":"q","questions":[{"id":"dest","question":"Where?","options":[{"label":"here"},{"label":"there"}]}]})).with_session_address("group-geometry"));
    assert_eq!(approval_key(&mut model, Enter), None);
    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().toggle_selected_fold();
    let row = group(&mut model, 100, "shared.rs");
    assert!(row.contains("running") && !row.contains("Approve"), "{row}");
    let row = group(&mut model, 100, "echo hi");
    assert!(row.contains("running") && !row.contains("Approve"), "{row}");
}

#[test]
fn anonymous_requests_and_decisions_do_not_consume_identified_cards() {
    use crossterm::event::KeyCode::*;
    let mut m = TimelineModel::new();
    setup(&mut m);
    m.apply(
        &ev(
            3,
            kind::APPROVAL_REQUEST,
            json!({"revision":1,"requestId":"r","toolName":"read","callId":"c"}),
        )
        .with_control(true)
        .with_session_address("group-geometry"),
    );
    m.apply(
        &ev(
            4,
            kind::APPROVAL_REQUEST,
            json!({"requestId":"ap-test","revision":1,"toolName":"write"}),
        )
        .with_control(true)
        .with_session_address("group-geometry"),
    );
    m.apply(
        &ev(
            5,
            kind::APPROVAL_DECIDED,
            json!({"callId":"c","outcome":"allowed-once"}),
        )
        .with_control(true)
        .with_session_address("group-geometry"),
    );
    assert_eq!(approval_key(&mut m, Enter).as_deref(), Some("c"));
    m.apply(
        &ev(
            6,
            kind::APPROVAL_DECIDED,
            json!({"revision":1,"callId":"c","requestId":"r","outcome":"rejected"}),
        )
        .with_control(true)
        .with_session_address("group-geometry"),
    );
    m.apply(
        &ev(7, kind::APPROVAL_DECIDED, json!({"outcome":"cancelled"}))
            .with_control(true)
            .with_session_address("group-geometry"),
    );
    assert!(m.has_pending_approval());
    m.reset_session_projection();
    assert!(!m.has_pending_approval());
}
