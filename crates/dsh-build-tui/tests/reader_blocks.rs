//! Simplified reader regression coverage.
//!
//! These tests pin the product contract rather than the retired NoWrap/line
//! selection implementation: one prepared document, semantic block selection,
//! independent scrolling, literal search across soft wraps, source-backed
//! block/full copy, and no stale state across close/reopen.

use std::io::{self, Write};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use dsh_build_tui::dto::{PresentationEvent, kind};
use dsh_build_tui::fullscreen::ScreenMode;
use dsh_build_tui::i18n::{self, Locale};
use dsh_build_tui::terminal::Terminal;
use dsh_build_tui::tui::{
    SharedState, TimelineModel, handle_key, handle_paste, render_frame, viewer_modal_size,
};
use ratatui::backend::{Backend, ClearType, WindowSize};
use ratatui::buffer::{Buffer, Cell};
use ratatui::layout::{Position, Rect, Size};
use ratatui::style::Modifier;
use serde_json::{Value, json};
use unicode_width::UnicodeWidthStr;
use xai_ratatui_textarea::{TextArea, TextAreaState};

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
    type Error = std::io::Error;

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

    #[cfg(feature = "scrolling-regions")]
    fn scroll_region_up(&mut self, _region: std::ops::Range<u16>, _n: u16) -> std::io::Result<()> {
        Err(std::io::ErrorKind::Unsupported.into())
    }

    #[cfg(feature = "scrolling-regions")]
    fn scroll_region_down(
        &mut self,
        _region: std::ops::Range<u16>,
        _n: u16,
    ) -> std::io::Result<()> {
        Err(std::io::ErrorKind::Unsupported.into())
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

fn reader_frame(model: &mut TimelineModel, w: u16, h: u16) -> Terminal<FrameBackend> {
    let mut terminal = Terminal::new(FrameBackend::new(w, h)).unwrap();
    render_frame(
        &mut terminal,
        model,
        &mut TextArea::new(),
        &mut TextAreaState::default(),
        true,
    )
    .unwrap();
    terminal
}

fn reader_click(model: &mut TimelineModel, needle: &str) -> MouseEvent {
    let terminal = reader_frame(model, 80, 40);
    let buffer = &terminal.backend().buf;
    let panel = model
        .presentation()
        .viewer_modal_rect()
        .expect("reader was painted");
    for y in panel.y + 1..panel.bottom() - 1 {
        let text: String = (panel.x + 1..panel.right() - 1)
            .map(|x| buffer[(x, y)].symbol())
            .collect();
        if let Some(start) = text.find(needle) {
            return MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: panel.x + 1 + UnicodeWidthStr::width(&text[..start]) as u16,
                row: y,
                modifiers: KeyModifiers::NONE,
            };
        }
    }
    panic!("reader did not paint {needle}");
}

fn ev(seq: u32, kind: &str, payload: Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn zh() {
    i18n::set_locale(Locale::Zh);
}

fn assistant(model: &mut TimelineModel, body: &str) {
    model.apply(&ev(1, kind::ASSISTANT_MESSAGE, json!({ "content": body })));
}

fn chat_start() -> PresentationEvent {
    ev(
        u32::MAX,
        kind::CHAT_START,
        json!({ "sessionId": "parent", "generation": 1, "cwd": "/tmp" }),
    )
    .with_control(true)
}

fn tool_fixture() -> TimelineModel {
    let mut model = TimelineModel::new();
    model.apply(&chat_start());
    model.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({
            "name": "bash",
            "callId": "call-composite",
            "view": {
                "card": "terminal",
                "title": "run",
                "cwd": "/repo",
                "description": "probe description"
            }
        }),
    ));
    model.apply(&ev(
        2,
        kind::JOB_REGISTERED,
        json!({
            "jobId": "job-composite",
            "owner": "parent",
            "kind": "bash",
            "label": "label-composite",
            "startedAt": 100.0,
            "toolCall": { "callId": "call-composite", "rootCallId": "call-composite" }
        }),
    ));
    model.apply(
        &ev(
            u32::MAX,
            kind::JOB_OUTPUT,
            json!({
                "sessionId": "parent", "generation": 1,
                "jobId": "job-composite", "jobOwner": "parent",
                "jobKind": "bash", "jobLabel": "label-composite",
                "chunks": [
                    { "at": 0, "text": "OBS-A\r\n", "channel": "stdout" },
                    { "at": 64, "text": "OBS-B\n", "channel": "stderr", "gapBefore": true }
                ],
                "fromTotal": 0, "toTotal": 70, "lossy": false,
                "channels": ["stdout", "stderr"]
            }),
        )
        .with_control(true),
    );
    model.apply(&ev(
        3,
        kind::TOOL_RESULT,
        json!({
            "name": "bash", "callId": "call-composite", "isError": false,
            "arguments": "{\"command\":\"printf hi\"}",
            "rawContent": [{ "type": "text", "text": "A \r\n\r\nB  \r\n" }],
            "rawMeta": { "truncated": true, "spillPath": "/tmp/spill.log" },
            "view": {
                "card": "terminal", "title": "run",
                "output": "A \r\n\r\nB  \r\n",
                "cwd": "/repo", "exitCode": 0,
                "description": "probe description"
            }
        }),
    ));
    model
}

fn open_reader(model: &mut TimelineModel, width: usize, height: usize) {
    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().open_viewer();
    model.fullscreen_mut().viewer_lines(width, height);
}

fn reader_rows(model: &mut TimelineModel, width: usize, height: usize) -> Vec<String> {
    model
        .fullscreen_mut()
        .viewer_lines(width, height)
        .iter()
        .map(ToString::to_string)
        .collect()
}

fn reader_text(model: &mut TimelineModel, width: usize, height: usize) -> String {
    reader_rows(model, width, height).join("\n")
}

fn selected_copy(model: &TimelineModel) -> Option<String> {
    model.presentation().selected_reader_block_text()
}

fn press_reader(model: &mut TimelineModel, code: KeyCode) {
    assert!(
        model.presentation_mut().handle_key(&key(code)),
        "reader must consume {code:?}"
    );
}

fn type_query(model: &mut TimelineModel, query: &str) {
    for ch in query.chars() {
        assert!(
            model
                .presentation_mut()
                .handle_key(&KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE))
        );
    }
}

#[test]
fn semantic_blocks_distinguish_repeats_and_survive_width_changes() {
    zh();
    let mut model = TimelineModel::new();
    assistant(&mut model, "same\n\nsame\n\nsecond");
    open_reader(&mut model, 60, 30);
    let first = reader_text(&mut model, 60, 30);
    assert!(first.contains("区块 1/3"), "{first}");
    assert_eq!(selected_copy(&model).as_deref(), Some("same\n"));

    press_reader(&mut model, KeyCode::Down);
    let second = reader_text(&mut model, 60, 30);
    assert!(second.contains("区块 2/3"), "{second}");
    assert_eq!(
        selected_copy(&model).as_deref(),
        Some("same\n"),
        "identical paragraphs are distinct blocks with the same payload"
    );

    // Width-only reflow keeps block identity (byte offsets, not screen rows).
    let narrow = reader_text(&mut model, 24, 30);
    assert!(narrow.contains("区块 2/3"), "{narrow}");
    assert_eq!(selected_copy(&model).as_deref(), Some("same\n"));
}

#[test]
fn long_paragraph_hits_are_visible_at_mid_and_tail_and_cross_soft_wraps() {
    zh();
    let mut body = "A".repeat(3_000);
    body.push_str("NEEDLE");
    body.push_str(&"B".repeat(4_000));
    body.push_str("NEEDLE");
    body.push_str(&"C".repeat(1_000));
    let mut model = TimelineModel::new();
    assistant(&mut model, &body);
    open_reader(&mut model, 60, 20);

    press_reader(&mut model, KeyCode::Char('/'));
    type_query(&mut model, "NEEDLE");
    press_reader(&mut model, KeyCode::Enter);
    let status = model
        .presentation()
        .viewer_search_status()
        .expect("accepted search status");
    assert_eq!(status.1, 2, "two literal occurrences");
    let first_rows = reader_rows(&mut model, 60, 20);
    let first_document = first_rows
        .iter()
        .filter(|row| !row.contains("搜索:") && !row.contains("Esc 返回"))
        .cloned()
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        first_document.contains("NEEDLE"),
        "first hit is visible in a document row: {first_rows:?}"
    );
    let first_row = model.presentation().viewer_search_current_match();
    assert!(
        model.fullscreen().viewer().unwrap().scroll() > 0,
        "Enter accepts the query and scrolls the first document hit into view"
    );

    press_reader(&mut model, KeyCode::Char('n'));
    let second_rows = reader_rows(&mut model, 60, 20);
    let second_document = second_rows
        .iter()
        .filter(|row| !row.contains("搜索:") && !row.contains("Esc 返回"))
        .cloned()
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        second_document.contains("NEEDLE"),
        "second hit is visible in a document row: {second_rows:?}"
    );
    assert_ne!(
        model.presentation().viewer_search_current_match(),
        first_row,
        "n moves to a different physical occurrence"
    );
    let second_row = model.presentation().viewer_search_current_match();
    assert!(second_row.is_some());

    // A width-only resize keeps the accepted occurrence set and a visible hit.
    let resized_rows = reader_rows(&mut model, 24, 20);
    assert_eq!(
        model.presentation().viewer_search_status().map(|(_, n)| n),
        Some(2),
        "resize keeps the occurrence count"
    );
    assert!(
        resized_rows
            .iter()
            .filter(|row| !row.contains("搜索:") && !row.contains("Esc 返回"))
            .any(|row| row.contains("NEEDLE")),
        "resize keeps the current hit visible: {resized_rows:?}"
    );

    // A hit whose literal query spans a soft-wrap boundary is still found and
    // both painted fragments are on screen.
    let mut wrap_model = TimelineModel::new();
    assistant(&mut wrap_model, "ABCDEFGHIJKLMNOPQRSTUVWXYZ");
    open_reader(&mut wrap_model, 8, 20);
    press_reader(&mut wrap_model, KeyCode::Char('/'));
    type_query(&mut wrap_model, "FGHIJK");
    press_reader(&mut wrap_model, KeyCode::Enter);
    let rows = wrap_model.fullscreen_mut().viewer_lines(8, 20);
    let fragments: Vec<_> = rows
        .iter()
        .filter(|row| row.to_string().starts_with("▎▸"))
        .flat_map(|row| &row.spans)
        .filter(|span| {
            span.style
                .add_modifier
                .contains(Modifier::BOLD | Modifier::UNDERLINED)
        })
        .map(|span| span.content.as_ref())
        .collect();
    assert_eq!(fragments, ["F", "GHIJK"], "{rows:?}");
}

#[test]
fn code_block_copy_is_the_source_body_not_rendered_decorations() {
    zh();
    let json_line = r#"{"alpha":1,"beta":2,"gamma":{"delta":true,"epsilon":[1,2,3]}}"#;
    let markdown = format!("intro\n\n```json\n{json_line}\n```\n");
    let mut model = TimelineModel::new();
    assistant(&mut model, &markdown);
    open_reader(&mut model, 30, 30);
    let mut code_copy = None;
    for _ in 0..8 {
        let copy = selected_copy(&model).unwrap_or_default();
        if copy.contains("\"alpha\"") {
            code_copy = Some(copy);
            break;
        }
        press_reader(&mut model, KeyCode::Down);
    }
    assert_eq!(
        code_copy.as_deref(),
        Some(format!("{json_line}\n").as_str()),
        "code copy is the fenced body, without fences or screen decoration"
    );
    let whole = model
        .copy_viewer_whole_block()
        .and_then(|action| action.text)
        .expect("full document copy");
    assert!(whole.contains("```json") && whole.contains(json_line));
}

#[test]
fn narrow_unicode_render_never_exceeds_width_and_copy_keeps_source() {
    zh();
    let body = "中文宽度检查 👩‍💻 e\u{301} 👨‍👩‍👧‍👦 ".repeat(12);
    let mut model = TimelineModel::new();
    assistant(&mut model, &body);
    open_reader(&mut model, 40, 30);
    for width in [12usize, 20, 40] {
        for row in reader_rows(&mut model, width, 30) {
            assert!(
                UnicodeWidthStr::width(row.as_str()) <= width,
                "row overflows {width}: {row:?}"
            );
        }
    }
    assert_eq!(
        selected_copy(&model).as_deref(),
        Some(body.as_str()),
        "source copy keeps ZWJ/combining bytes exactly"
    );
}

#[test]
fn selected_oversized_block_scrolls_independently() {
    zh();
    let body = (0..120)
        .map(|i| format!("row-{i:03}"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut model = TimelineModel::new();
    assistant(&mut model, &body);
    open_reader(&mut model, 40, 12);
    let copy = selected_copy(&model);
    press_reader(&mut model, KeyCode::Down);
    assert_eq!(
        selected_copy(&model),
        copy,
        "no next block: selection stays"
    );
    let before = model.fullscreen().viewer().unwrap().scroll();
    for _ in 0..3 {
        press_reader(&mut model, KeyCode::PageDown);
    }
    let after = model.fullscreen().viewer().unwrap().scroll();
    assert!(
        after > before,
        "PageDown scrolls inside the oversized block"
    );
    assert_eq!(
        selected_copy(&model),
        copy,
        "scrolling never changes the selected block"
    );
    // Painting the same frame again does not yank the view back to the top.
    let painted = reader_rows(&mut model, 40, 12);
    assert_eq!(model.fullscreen().viewer().unwrap().scroll(), after);
    assert!(!painted.is_empty());
}

#[test]
fn append_and_resize_keep_manual_reading_position_and_selection() {
    zh();
    let mut body = String::from("head\n\n");
    for i in 0..80 {
        body.push_str(&format!("line-{i:02}\n"));
    }
    body.push_str("\ntail");
    let mut model = TimelineModel::new();
    assistant(&mut model, &body);
    open_reader(&mut model, 50, 16);
    press_reader(&mut model, KeyCode::Down);
    for _ in 0..3 {
        press_reader(&mut model, KeyCode::PageDown);
    }
    let before_scroll = model.fullscreen().viewer().unwrap().scroll();
    let hint_before = reader_text(&mut model, 50, 16);

    model.apply(&ev(
        2,
        kind::ASSISTANT_CHUNK,
        json!({ "text": format!("{body}\nappended") }),
    ));
    let after = reader_text(&mut model, 50, 16);
    assert!(
        selected_copy(&model).is_some_and(|copy| copy.starts_with("line-")),
        "selection identity survives the append"
    );
    assert_eq!(
        model.fullscreen().viewer().unwrap().scroll(),
        before_scroll,
        "append does not steal the manual reading position"
    );
    assert!(after.contains("区块 2/"), "{after}");
    assert!(!hint_before.is_empty());

    // Resize keeps the same block selected and scrolls to a valid position.
    let resized = reader_rows(&mut model, 28, 12);
    assert!(model.fullscreen().viewer().unwrap().scroll() <= 10_000);
    assert!(
        resized
            .iter()
            .all(|row| UnicodeWidthStr::width(row.as_str()) <= 28)
    );
    assert!(reader_text(&mut model, 28, 12).contains("区块 2/"));
}

#[test]
fn two_copy_scopes_have_exact_bytes_and_labels() {
    zh();
    let body = "alpha\n\nbeta\n";
    let mut model = TimelineModel::new();
    assistant(&mut model, body);
    open_reader(&mut model, 60, 20);
    let selected = model.copy_viewer_selected_block().expect("y action");
    assert_eq!(selected.text.as_deref(), Some("alpha\n"));
    assert_eq!(selected.scope.as_deref(), Some("阅读器区块"));
    let full = model.copy_viewer_whole_block().expect("Y action");
    assert_eq!(full.text.as_deref(), Some(body));
    assert_eq!(full.scope.as_deref(), Some("阅读器文档（含详情/日志）"));
}

#[test]
fn search_input_owns_printables_and_escape_ladder_is_safe() {
    zh();
    let mut model = TimelineModel::new();
    assistant(&mut model, "alpha\n\nbeta");
    open_reader(&mut model, 60, 20);
    let mut textarea = TextArea::new();
    textarea.set_text("draft");
    let shared = SharedState::new();

    handle_key(&key(KeyCode::Char('/')), &shared, &mut textarea, &mut model);
    for ch in ['q', 'y', 'n', '/'] {
        handle_key(
            &KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &shared,
            &mut textarea,
            &mut model,
        );
    }
    let input = model
        .presentation()
        .viewer_search_input_text()
        .expect("search bar owns the keys");
    assert!(
        input.contains("qy n/") || input.contains("qyn/"),
        "{input:?}"
    );
    assert!(
        shared.sink.lock().unwrap().drain().is_empty(),
        "no copy leak"
    );
    assert!(model.presentation().viewer().is_some());

    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert!(
        model.presentation().viewer().is_some(),
        "Esc cancels query first"
    );
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert!(model.presentation().viewer().is_none(), "second Esc closes");
    assert_eq!(textarea.text(), "draft", "draft preserved");
}

#[test]
fn close_a_open_b_has_no_stale_selection_search_or_hit() {
    zh();
    let mut model = TimelineModel::new();
    assistant(&mut model, "alpha\n\nbeta");
    open_reader(&mut model, 60, 20);
    press_reader(&mut model, KeyCode::Down);
    press_reader(&mut model, KeyCode::Char('/'));
    type_query(&mut model, "beta");
    press_reader(&mut model, KeyCode::Enter);
    assert!(model.presentation().viewer_search_status().is_some());
    press_reader(&mut model, KeyCode::Esc); // clear search
    model.presentation_mut().close_viewer();

    model.presentation_mut().open_text_viewer("B", "fresh text");
    model.fullscreen_mut().viewer_lines(40, 20);
    assert!(model.presentation().viewer_search_status().is_none());
    assert!(model.presentation().viewer_search_input_text().is_none());
    assert_eq!(selected_copy(&model).as_deref(), Some("fresh text"));
    let text = reader_text(&mut model, 40, 20);
    assert!(text.contains("fresh text") && !text.contains("beta"));
}

#[test]
fn same_count_replace_keeps_block_identity_but_drops_a_stale_hit() {
    zh();
    let mut model = TimelineModel::new();
    assistant(&mut model, "alpha\n\nbeta");
    open_reader(&mut model, 60, 20);
    press_reader(&mut model, KeyCode::Char('/'));
    type_query(&mut model, "beta");
    press_reader(&mut model, KeyCode::Enter);
    assert_eq!(model.presentation().viewer_search_status().unwrap().1, 1);

    assert_eq!(selected_copy(&model).as_deref(), Some("beta"));
    model.apply(&ev(
        2,
        kind::ASSISTANT_MESSAGE,
        json!({ "content": "gamma\n\ndelta" }),
    ));
    let text = reader_text(&mut model, 60, 20);
    assert!(text.contains("搜索: beta（0 命中）"), "{text}");
    assert_eq!(selected_copy(&model).as_deref(), Some("delta"));
    assert!(
        model
            .presentation()
            .viewer_search_status()
            .is_some_and(|(_, hits)| hits == 0),
        "a hit whose text vanished becomes an honest zero-match accepted search"
    );
}

#[test]
fn mouse_click_selects_block_without_leaking_to_timeline() {
    zh();
    let mut model = TimelineModel::new();
    assistant(&mut model, "alpha\n\nbeta");
    model
        .fullscreen_mut()
        .set_timeline_rect(Some(ratatui::layout::Rect::new(0, 0, 80, 40)));
    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().open_viewer();
    let click = reader_click(&mut model, "beta");
    let timeline_selection = model.fullscreen().selected_id();
    assert!(model.presentation_mut().handle_mouse(click));
    assert_eq!(
        selected_copy(&model).as_deref(),
        Some("beta"),
        "click selects the semantic block under the pointer"
    );
    // A click above the modal (still inside the timeline rect) is consumed by
    // the reader and cannot change Timeline selection.
    let outside = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 10,
        row: 0,
        modifiers: KeyModifiers::NONE,
    };
    assert!(model.presentation_mut().handle_mouse(outside));
    assert_eq!(model.fullscreen().selected_id(), timeline_selection);
}

#[test]
fn minimal_detached_entry_keeps_reader_keys_and_body() {
    zh();
    let mut model = TimelineModel::new();
    model.apply(&ev(u32::MAX, "screen_mode", json!({ "mode": "minimal" })).with_control(true));
    assert_eq!(model.screen_mode(), ScreenMode::Minimal);
    model
        .presentation_mut()
        .open_text_viewer("队列", "第一行\n第二行");
    assert!(model.presentation().viewer().is_some());
    let text = reader_text(&mut model, 40, 20);
    assert!(text.contains("第一行") && text.contains("第二行"));
    assert_eq!(selected_copy(&model).as_deref(), Some("第一行\n第二行"));
    model.presentation_mut().close_viewer();
    assert!(model.presentation().viewer().is_none());
}

#[test]
fn composite_tool_y_includes_body_details_and_observer_sources_without_chrome() {
    zh();
    let mut model = tool_fixture();
    open_reader(&mut model, 100, 200);
    let whole = model
        .copy_viewer_whole_block()
        .and_then(|action| action.text)
        .expect("whole document copy");

    assert!(
        whole.starts_with("A \r\n\r\nB  \r\n"),
        "the canonical body part keeps its exact CRLF: {whole:?}"
    );
    assert!(
        whole.contains("B  \r\n\n"),
        "the composite uses an explicit blank-line separator: {whole:?}"
    );
    for expected in [
        "{\"command\":\"printf hi\"}",
        "\"spillPath\": \"/tmp/spill.log\"",
        "\"truncated\": true",
        "probe description",
        "/repo",
        "OBS-A\r\n",
        "OBS-B\n",
    ] {
        assert!(whole.contains(expected), "Y lost {expected:?}: {whole:?}");
    }
    for chrome in [
        "原始参数",
        "原始结果",
        "结果元数据",
        "执行事实",
        "后台观察输出",
        "[stdout]",
        "[stderr]",
        "此处输出缺失",
    ] {
        assert!(
            !whole.contains(chrome),
            "UI chrome/gap {chrome:?} leaked into Y: {whole:?}"
        );
    }

    // Selected diagnostic detail block copies its own source values (labels
    // excluded), not the whole document.
    let mut detail = None;
    for _ in 0..12 {
        let copy = selected_copy(&model);
        if copy
            .as_deref()
            .is_some_and(|text| text.contains("{\"command\":\"printf hi\"}"))
        {
            detail = copy;
            break;
        }
        press_reader(&mut model, KeyCode::Down);
    }
    assert_eq!(
        detail.as_deref(),
        Some("{\"command\":\"printf hi\"}"),
        "y on the raw-argument detail block copies its source value only"
    );
    let detail_action = model
        .copy_viewer_selected_block()
        .expect("detail block copy action");
    assert_eq!(detail_action.scope.as_deref(), Some("阅读器区块"));

    // Selected observer block copies exact source bytes; the UI-only gap row
    // and channel gutter never enter the payload.
    let mut observer = None;
    for _ in 0..16 {
        let copy = selected_copy(&model);
        if copy
            .as_deref()
            .is_some_and(|text| text.starts_with("OBS-A"))
        {
            observer = copy;
            break;
        }
        press_reader(&mut model, KeyCode::Down);
    }
    assert_eq!(
        observer.as_deref(),
        Some("OBS-A\r\nOBS-B\n"),
        "observer block copy preserves CRLF/LF and skips the copy=None gap"
    );
}

#[test]
fn reopened_query_accepts_unchanged_and_edited_queries_without_a_repaint() {
    zh();
    let mut model = TimelineModel::new();
    assistant(&mut model, "alpha beta\n\nbeta gamma");
    open_reader(&mut model, 60, 20);
    press_reader(&mut model, KeyCode::Char('/'));
    type_query(&mut model, "beta");
    press_reader(&mut model, KeyCode::Enter);
    assert_eq!(
        model.presentation().viewer_search_status(),
        Some(("beta", 2)),
        "the first accepted query derives its own hit index"
    );

    // Reopen the retained query and accept it unchanged, before any repaint.
    press_reader(&mut model, KeyCode::Char('/'));
    assert!(model.presentation().viewer_search_input_text().is_some());
    press_reader(&mut model, KeyCode::Enter);
    assert_eq!(
        model.presentation().viewer_search_status(),
        Some(("beta", 2)),
        "reopened unchanged query must not become a false zero"
    );
    let first = model.presentation().viewer_search_current_match();
    assert!(first.is_some(), "reopened query reveals a real hit row");

    // n steps across the index acceptance just built.
    press_reader(&mut model, KeyCode::Char('n'));
    let second = model.presentation().viewer_search_current_match();
    assert!(
        second.is_some() && second != first,
        "accepted reopen owns a usable occurrence list"
    );

    // Edit the retained query and accept without a paint frame between.
    press_reader(&mut model, KeyCode::Char('/'));
    for _ in 0..4 {
        press_reader(&mut model, KeyCode::Backspace);
    }
    type_query(&mut model, "alpha");
    press_reader(&mut model, KeyCode::Enter);
    assert_eq!(
        model.presentation().viewer_search_status(),
        Some(("alpha", 1)),
        "edited query acceptance rebuilds the hit index too"
    );

    // Clearing the retained query and accepting closes honestly.
    press_reader(&mut model, KeyCode::Char('/'));
    for _ in 0..5 {
        press_reader(&mut model, KeyCode::Backspace);
    }
    press_reader(&mut model, KeyCode::Enter);
    assert!(model.presentation().viewer_search_status().is_none());
    assert!(model.presentation().viewer_search_input_text().is_none());
}

#[test]
fn unsupported_call_side_output_is_robustly_ignored() {
    // Deliberately out of contract: a result-only terminal `output` field is
    // placed on a pending ToolCallView. Installed call views do not carry it.
    // The reader still must not duplicate it beside a retained observer; this
    // is unsupported-input robustness, not a supported-flow preview claim.
    zh();
    let mut model = TimelineModel::new();
    model.apply(&chat_start());
    model.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({
            "name": "bash",
            "callId": "dup",
            "view": { "card": "terminal", "title": "run", "output": "SAME-PREVIEW" }
        }),
    ));
    model.apply(&ev(
        2,
        kind::JOB_REGISTERED,
        json!({
            "jobId": "j", "owner": "parent", "kind": "bash", "label": "j",
            "startedAt": 100.0,
            "toolCall": { "callId": "dup", "rootCallId": "dup" }
        }),
    ));
    model.apply(
        &ev(
            u32::MAX,
            kind::JOB_OUTPUT,
            json!({
                "sessionId": "parent", "generation": 1, "jobId": "j",
                "jobOwner": "parent", "jobKind": "bash", "jobLabel": "j",
                "chunks": [{ "at": 0, "text": "SAME-PREVIEW\n", "channel": "stdout" }],
                "fromTotal": 0, "toTotal": 14, "lossy": false, "channels": ["stdout"]
            }),
        )
        .with_control(true),
    );
    open_reader(&mut model, 80, 40);
    let whole = model
        .copy_viewer_whole_block()
        .and_then(|action| action.text)
        .expect("whole document copy");
    assert_eq!(
        whole.matches("SAME-PREVIEW").count(),
        1,
        "a preview mirroring the retained observer section is not a second source: {whole:?}"
    );
    assert!(
        !whole.contains("[stdout]"),
        "channel gutter chrome never enters Y: {whole:?}"
    );

    // Reading uses the same source ownership: one retained section, not the
    // presenter preview plus the section.
    let text = reader_text(&mut model, 80, 40);
    assert_eq!(
        text.matches("SAME-PREVIEW").count(),
        1,
        "reading and Y agree on the observer-owned source: {text}"
    );
    assert_eq!(
        selected_copy(&model).as_deref(),
        Some("SAME-PREVIEW\n"),
        "the first block is the observer source with its exact delimiter"
    );
}

#[test]
fn identical_canonical_and_observer_bytes_remain_distinct_sources() {
    zh();
    let mut model = TimelineModel::new();
    model.apply(&chat_start());
    model.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({
            "name": "bash", "callId": "same",
            // Legitimate pending call view: TerminalCallView has no `output`.
            "view": { "card": "terminal", "title": "run" }
        }),
    ));
    model.apply(&ev(
        2,
        kind::JOB_REGISTERED,
        json!({
            "jobId": "same-job", "owner": "parent", "kind": "bash", "label": "same-job",
            "startedAt": 100.0,
            "toolCall": { "callId": "same", "rootCallId": "same" }
        }),
    ));
    model.apply(
        &ev(
            u32::MAX,
            kind::JOB_OUTPUT,
            json!({
                "sessionId": "parent", "generation": 1, "jobId": "same-job",
                "jobOwner": "parent", "jobKind": "bash", "jobLabel": "same-job",
                "chunks": [{ "at": 0, "text": "SAME-BYTES\n", "channel": "stdout" }],
                "fromTotal": 0, "toTotal": 11, "lossy": false, "channels": ["stdout"]
            }),
        )
        .with_control(true),
    );
    // Real result-stage TerminalResultView carries the canonical `output`.
    model.apply(&ev(
        3,
        kind::TOOL_RESULT,
        json!({
            "name": "bash", "callId": "same", "isError": false,
            "view": { "card": "terminal", "title": "run", "output": "SAME-BYTES", "exitCode": 0 }
        }),
    ));
    open_reader(&mut model, 80, 40);
    let whole = model
        .copy_viewer_whole_block()
        .and_then(|action| action.text)
        .expect("whole document copy");
    assert_eq!(
        whole.matches("SAME-BYTES").count(),
        2,
        "a canonical result and a retained observer are distinct sources even with identical bytes: {whole:?}"
    );
    let text = reader_text(&mut model, 80, 40);
    assert!(
        text.matches("SAME-BYTES").count() >= 2,
        "both source blocks stay readable: {text}"
    );
}

#[test]
fn ordinary_markdown_and_detached_y_keep_exact_document_bytes() {
    zh();
    let markdown = "# Title\r\n\r\nplain \"quoted\" text\r\n\r\n```rust\r\nfn a() {}\r\n```\r\n";
    let mut model = TimelineModel::new();
    assistant(&mut model, markdown);
    open_reader(&mut model, 80, 40);
    assert_eq!(
        model
            .copy_viewer_whole_block()
            .and_then(|action| action.text)
            .as_deref(),
        Some(markdown),
        "ordinary Markdown Y is the exact original document bytes"
    );

    let detached = "line-one\r\nline-two  \r\n\r\ntail";
    model
        .presentation_mut()
        .open_text_viewer("Detached", detached);
    model.fullscreen_mut().viewer_lines(40, 20);
    assert_eq!(
        model
            .copy_viewer_whole_block()
            .and_then(|action| action.text)
            .as_deref(),
        Some(detached),
        "detached Y is the exact original body bytes"
    );
}

#[test]
fn unicode_smartcase_matches_without_bespoke_offsets_or_panics() {
    zh();
    for body in ["ẞé", "İé", "Äé"] {
        let mut model = TimelineModel::new();
        assistant(&mut model, body);
        open_reader(&mut model, 40, 20);
        press_reader(&mut model, KeyCode::Char('/'));
        type_query(&mut model, "é");
        press_reader(&mut model, KeyCode::Enter);
        assert_eq!(
            model.presentation().viewer_search_status().map(|(_, n)| n),
            Some(1),
            "case-insensitive literal match for {body:?}"
        );
        let rows = reader_rows(&mut model, 40, 20);
        assert!(
            rows.iter().any(|row| row.contains('é')),
            "matched source is painted for {body:?}: {rows:?}"
        );
    }
}

#[test]
fn block_boundary_move_does_not_reset_an_oversized_blocks_viewport() {
    zh();
    let body = (0..120)
        .map(|i| format!("row-{i:03}"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut model = TimelineModel::new();
    assistant(&mut model, &body);
    open_reader(&mut model, 40, 12);
    for _ in 0..3 {
        press_reader(&mut model, KeyCode::PageDown);
    }
    let scroll = model.fullscreen().viewer().unwrap().scroll();
    assert!(scroll > 0);
    press_reader(&mut model, KeyCode::Down);
    assert_eq!(model.fullscreen().viewer().unwrap().scroll(), scroll);
    press_reader(&mut model, KeyCode::Up);
    assert_eq!(model.fullscreen().viewer().unwrap().scroll(), scroll);
}

#[test]
fn live_update_keeps_open_query_and_leaves_cancelled_query_cold() {
    zh();
    let mut model = TimelineModel::new();
    assistant(&mut model, "alpha");
    open_reader(&mut model, 60, 20);
    press_reader(&mut model, KeyCode::Char('/'));
    type_query(&mut model, "zzz");
    assert!(model.presentation().viewer_search_input_text().is_some());
    model.apply(&ev(
        2,
        kind::ASSISTANT_CHUNK,
        json!({ "text": "alpha live append" }),
    ));
    let _ = model.fullscreen_mut().viewer_lines(60, 20);
    let input = model
        .presentation()
        .viewer_search_input_text()
        .expect("open query survives a live source refresh");
    assert!(input.contains("zzz"), "{input:?}");
    assert!(model.presentation().viewer_search_status().is_none());

    // Cancelling the query clears it, so a later append cannot resurrect a
    // phantom matcher/highlight.
    press_reader(&mut model, KeyCode::Esc);
    model.apply(&ev(
        3,
        kind::ASSISTANT_CHUNK,
        json!({ "text": "alpha live append gamma" }),
    ));
    let rows = model.fullscreen_mut().viewer_lines(60, 20);
    assert!(
        !rows.iter().any(|line| line
            .spans
            .iter()
            .any(|span| span.style.add_modifier.contains(Modifier::UNDERLINED))),
        "cancelled query leaves no phantom highlight"
    );
    assert!(model.presentation().viewer_search_input_text().is_none());
    assert!(model.presentation().viewer_search_status().is_none());
}

#[test]
fn table_without_blank_line_is_its_own_literal_source_block() {
    zh();
    let body = "para\n| a | b |\n|---|---|\n| 1 | 2 |\n\ntail";
    let mut model = TimelineModel::new();
    assistant(&mut model, body);
    open_reader(&mut model, 60, 30);
    let text = reader_text(&mut model, 60, 30);
    assert!(text.contains("区块 1/3"), "{text}");
    assert!(
        !text.contains('┌'),
        "reader table is literal source: {text}"
    );
    press_reader(&mut model, KeyCode::Down);
    assert_eq!(
        selected_copy(&model).as_deref(),
        Some("| a | b |\n|---|---|\n| 1 | 2 |\n"),
        "the table is a separate semantic block"
    );
    press_reader(&mut model, KeyCode::Down);
    assert_eq!(selected_copy(&model).as_deref(), Some("tail"));
}

#[test]
fn latex_delimiters_are_normalized_for_display_but_y_is_exact_source() {
    zh();
    let body = "inline \\(x^2\\) and display \\[y=1\\]";
    let mut model = TimelineModel::new();
    assistant(&mut model, body);
    open_reader(&mut model, 80, 30);
    let text = reader_text(&mut model, 80, 30);
    assert!(
        !text.contains("\\(") && !text.contains("\\["),
        "reader uses the shared LaTeX normalization: {text}"
    );
    assert_eq!(
        model
            .copy_viewer_whole_block()
            .and_then(|action| action.text)
            .as_deref(),
        Some(body),
        "ordinary Markdown Y remains exact original source"
    );
}

#[test]
fn mixed_eol_tool_body_and_crlf_detail_copy_are_preserved() {
    zh();
    let mut model = TimelineModel::new();
    model.apply(&chat_start());
    model.apply(&ev(
        1,
        "tool_call",
        json!({ "name": "bash", "callId": "eol", "view": { "card": "terminal", "title": "eol" } }),
    ));
    model.apply(&ev(
        2,
        "tool_result",
        json!({
            "name": "bash", "callId": "eol",
            "arguments": "{\r\n\"a\":1\r\n}",
            "view": { "card": "terminal", "title": "eol", "output": "A\r\nB\nC" }
        }),
    ));
    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().open_viewer();
    model.fullscreen_mut().viewer_lines(80, 40);
    let mut detail = None;
    for _ in 0..30 {
        if let Some(copy) = selected_copy(&model)
            && copy.contains("\"a\"")
        {
            detail = Some(copy);
            break;
        }
        press_reader(&mut model, KeyCode::Down);
    }
    assert_eq!(
        detail.as_deref(),
        Some("{\r\n\"a\":1\r\n}"),
        "detail source keeps its CRLF bytes"
    );
    // Reopen on the primary body to check the mixed-EOL tool source.
    model.presentation_mut().close_viewer();
    model.fullscreen_mut().open_viewer();
    model.fullscreen_mut().viewer_lines(80, 40);
    for _ in 0..2 {
        if selected_copy(&model).is_some_and(|copy| copy.contains("A\r\nB\nC")) {
            break;
        }
        press_reader(&mut model, KeyCode::Up);
    }
    let whole = model
        .copy_viewer_whole_block()
        .and_then(|action| action.text)
        .expect("Y payload");
    assert!(
        whole.starts_with("A\r\nB\nC"),
        "Y keeps each body line's own delimiter: {whole:?}"
    );
}

#[test]
fn minimal_detached_reader_owns_mouse_and_paste() {
    zh();
    let mut model = TimelineModel::new();
    model.apply(&ev(u32::MAX, "screen_mode", json!({ "mode": "minimal" })).with_control(true));
    model
        .presentation_mut()
        .open_text_viewer("队列", "first\n\nsecond");
    assert_eq!(selected_copy(&model).as_deref(), Some("first\n"));
    let click = reader_click(&mut model, "second");
    assert!(
        model.handle_fullscreen_mouse(click),
        "Minimal reader consumes its own mouse"
    );
    assert_eq!(
        selected_copy(&model).as_deref(),
        Some("second"),
        "Minimal click selects the block under the pointer"
    );

    let mut textarea = TextArea::new();
    textarea.set_text("draft");
    let before = selected_copy(&model);
    handle_paste("LEAK", &mut textarea, &mut model);
    assert_eq!(
        textarea.text(),
        "draft",
        "paste never mutates the hidden draft"
    );
    assert_eq!(
        selected_copy(&model),
        before,
        "paste never mutates the document"
    );
}

#[test]
fn selected_block_has_a_non_color_marker_and_search_does_not_rewrap() {
    zh();
    let mut model = TimelineModel::new();
    assistant(&mut model, "alpha\n\nbeta");
    open_reader(&mut model, 60, 20);
    let before = model.presentation().viewer_cache_rebuilds();
    press_reader(&mut model, KeyCode::Char('/'));
    type_query(&mut model, "beta");
    let _ = reader_rows(&mut model, 60, 20);
    assert_eq!(
        model.presentation().viewer_cache_rebuilds(),
        before,
        "search overlays never invalidate/re-wrap document layout"
    );
    press_reader(&mut model, KeyCode::Enter);
    press_reader(&mut model, KeyCode::Down);
    let rows = reader_rows(&mut model, 60, 20);
    assert!(
        rows.iter().any(|row| row.starts_with('▎')),
        "selected block carries a non-color gutter marker: {rows:?}"
    );
}

#[test]
fn empty_and_unmatched_queries_are_honest() {
    zh();
    let mut model = TimelineModel::new();
    assistant(&mut model, "alpha\n\nbeta");
    open_reader(&mut model, 60, 20);
    press_reader(&mut model, KeyCode::Char('/'));
    press_reader(&mut model, KeyCode::Enter);
    assert!(
        model.presentation().viewer_search_status().is_none(),
        "empty query has no accepted status"
    );
    press_reader(&mut model, KeyCode::Char('/'));
    type_query(&mut model, "zzz");
    press_reader(&mut model, KeyCode::Enter);
    let status = model
        .presentation()
        .viewer_search_status()
        .expect("accepted unmatched query reports honestly");
    assert_eq!(status.1, 0);
    let rows = reader_rows(&mut model, 60, 20);
    assert!(
        !rows
            .iter()
            .any(|row| row.contains("▎") && row.contains("zzz"))
    );
}

#[test]
fn zero_output_metadata_copy_keeps_its_existing_entry() {
    zh();
    let mut model = TimelineModel::new();
    model.apply(&chat_start());
    model.apply(&ev(
        1,
        "tool_call",
        json!({ "name": "bash", "callId": "zero", "view": { "card": "terminal", "title": "echo ZERO" } }),
    ));
    model.apply(&ev(
        2,
        "tool_result",
        json!({
            "name": "bash", "callId": "zero",
            "view": { "card": "terminal", "title": "echo ZERO", "output": "", "exitCode": 0 }
        }),
    ));
    model.fullscreen_mut().jump_end();
    let metadata = model
        .copy_selected_block_metadata()
        .and_then(|action| action.text)
        .expect("zero-output call still has a metadata copy entry");
    assert!(metadata.contains("echo ZERO"), "{metadata:?}");
}

#[test]
fn reader_quote_hint_matches_the_dispatched_action() {
    i18n::set_locale(Locale::En);
    let quote = KeyEvent::new(KeyCode::Char('r'), KeyModifiers::ALT);
    for (source, session, locked) in [
        (None, true, false),
        (Some(kind::USER_MESSAGE), true, false),
        (Some(kind::ASSISTANT_MESSAGE), true, false),
        (Some(kind::ASSISTANT_MESSAGE), false, false),
        (Some(kind::USER_MESSAGE), true, true),
    ] {
        let mut model = TimelineModel::new();
        if session {
            model.apply(&chat_start());
        }
        if let Some(source) = source {
            model.apply(&ev(3, source, json!({"content": "body"})));
            open_reader(&mut model, 100, 30);
        } else {
            model.presentation_mut().open_text_viewer("detail", "body");
        }
        if locked {
            model.arm_input_lock(Some("lock".into()), None);
        }

        let mut terminal = Terminal::new(FrameBackend::new(120, 30)).unwrap();
        let mut textarea = TextArea::new();
        render_frame(
            &mut terminal,
            &mut model,
            &mut textarea,
            &mut TextAreaState::default(),
            true,
        )
        .unwrap();
        let frame = &terminal.backend().buf;
        let panel = model
            .presentation()
            .viewer_modal_rect()
            .expect("reader painted");
        let mut hint = String::new();
        for y in panel.y..panel.bottom() {
            hint.extend((panel.x..panel.right()).map(|x| frame[(x, y)].symbol()));
        }
        assert!(
            hint.contains("y copy block") && hint.contains("Esc back"),
            "{hint}"
        );
        let can_quote = source.is_some() && session && !locked;
        assert_eq!(
            hint.matches("Alt+R").count(),
            usize::from(can_quote),
            "{hint}"
        );
        assert!(model.shortcuts_line(true).is_none());
        let shared = SharedState::new();
        handle_key(&quote, &shared, &mut textarea, &mut model);
        let actions = shared.sink.lock().unwrap().drain();
        if can_quote {
            assert!(actions.is_empty());
            assert_eq!(textarea.elements().len(), 1);
            let submit =
                dsh_build_tui::tui::composer_submit_action(&mut textarea, &mut model).unwrap();
            assert_eq!(submit.text.as_deref(), Some("> body"));
            assert_eq!(submit.session_id.as_deref(), Some("parent"));
            assert!(model.presentation().viewer().is_none());
        } else {
            assert!(actions.is_empty() && textarea.text().is_empty());
            assert!(model.presentation().viewer().is_some());
            if source.is_none() {
                handle_key(&key(KeyCode::Char('y')), &shared, &mut textarea, &mut model);
                let actions = shared.sink.lock().unwrap().drain();
                assert_eq!(actions.len(), 1);
                assert_eq!(actions[0].text.as_deref(), Some("body"));
                handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
                assert!(model.presentation().viewer().is_none());
            }
        }
    }
}

#[test]
fn detached_top_level_y_and_y_route_with_distinct_scopes() {
    zh();
    let mut model = TimelineModel::new();
    model.apply(&ev(u32::MAX, "screen_mode", json!({ "mode": "minimal" })).with_control(true));
    model
        .presentation_mut()
        .open_text_viewer("队列", "first\n\nsecond");
    model.fullscreen_mut().viewer_lines(40, 20);
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    handle_key(&key(KeyCode::Char('y')), &shared, &mut textarea, &mut model);
    let actions = shared.sink.lock().unwrap().drain();
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].text.as_deref(), Some("first\n"));
    assert_eq!(actions[0].scope.as_deref(), Some("阅读器区块"));
    handle_key(&key(KeyCode::Char('Y')), &shared, &mut textarea, &mut model);
    let actions = shared.sink.lock().unwrap().drain();
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].text.as_deref(), Some("first\n\nsecond"));
    assert_eq!(
        actions[0].scope.as_deref(),
        Some("阅读器文档（含详情/日志）")
    );
}

#[test]
fn blocking_card_keeps_keyboard_over_an_open_reader_query() {
    zh();
    let mut model = TimelineModel::new();
    assistant(&mut model, "alpha\n\nbeta");
    open_reader(&mut model, 60, 20);
    press_reader(&mut model, KeyCode::Char('/'));
    type_query(&mut model, "beta");
    assert!(model.presentation().viewer_search_input_text().is_some());
    model.apply(&ev(
        2,
        "approval_request",
        json!({"requestId":"ap-test","revision":1, "toolName": "bash", "callId": "c-reader", "reason": "probe" }),
    ).with_control(true));
    assert!(model.card_keyboard(), "blocking card owns the keyboard");
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    let actions = shared.sink.lock().unwrap().drain();
    assert!(
        actions.iter().any(|action| action.r#type == "approve"),
        "Enter reaches the blocking card, not the query: {:?}",
        actions.iter().map(|a| a.r#type.clone()).collect::<Vec<_>>()
    );
}

#[test]
fn minimal_reader_mouse_uses_real_frame_geometry_without_timeline_rect() {
    zh();
    let mut model = TimelineModel::new();
    model.apply(&ev(u32::MAX, "screen_mode", json!({ "mode": "minimal" })).with_control(true));
    let body = format!(
        "first\n\n{}",
        (0..120)
            .map(|i| format!("second-{i:03}"))
            .collect::<Vec<_>>()
            .join("\n")
    );
    model.presentation_mut().open_text_viewer("队列", &body);
    let mut textarea = TextArea::new();
    let mut state = TextAreaState::default();
    let mut terminal = Terminal::new(FrameBackend::new(80, 40)).unwrap();
    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, true).unwrap();

    let modal = model
        .presentation()
        .viewer_modal_rect()
        .expect("Minimal render publishes the actual reader modal rect");
    assert!(
        model.fullscreen().timeline_rect().is_none(),
        "Minimal must not invent a Timeline rect"
    );
    let click = reader_click(&mut model, "second-000");
    assert!(model.handle_fullscreen_mouse(click));
    let copy = selected_copy(&model).expect("second block copy");
    assert!(
        copy.starts_with("second-000\nsecond-001") && copy.ends_with("second-119"),
        "real-frame click selects the whole second semantic block"
    );
    let wheel = MouseEvent {
        kind: MouseEventKind::ScrollDown,
        column: modal.x + 4,
        row: modal.y + 3,
        modifiers: KeyModifiers::NONE,
    };
    assert!(model.handle_fullscreen_mouse(wheel));
    assert!(
        model.fullscreen().viewer().unwrap().scroll() > 0,
        "real-frame wheel scrolls the reader"
    );
}

#[test]
fn cancelled_and_empty_open_queries_do_not_resurrect_or_close() {
    zh();
    let mut model = TimelineModel::new();
    assistant(&mut model, "alpha\n\nbeta");
    open_reader(&mut model, 60, 20);
    press_reader(&mut model, KeyCode::Char('/'));
    type_query(&mut model, "beta");
    press_reader(&mut model, KeyCode::Esc);
    assert!(model.presentation().viewer_search_input_text().is_none());
    assert!(model.presentation().viewer_search_status().is_none());
    model.apply(&ev(
        2,
        kind::ASSISTANT_CHUNK,
        json!({ "text": " beta resurrected" }),
    ));
    let rows = model.fullscreen_mut().viewer_lines(60, 20);
    assert!(model.presentation().viewer_search_status().is_none());
    assert!(
        !rows.iter().any(|line| line
            .spans
            .iter()
            .any(|span| span.style.add_modifier.contains(Modifier::UNDERLINED))),
        "cancelled query stays cold even when the appended text contains it"
    );

    // An empty Editing query owns input and survives a source append; it must
    // not silently close just because the query is empty.
    let mut empty = TimelineModel::new();
    assistant(&mut empty, "alpha");
    open_reader(&mut empty, 60, 20);
    press_reader(&mut empty, KeyCode::Char('/'));
    assert!(empty.presentation().viewer_search_input_text().is_some());
    empty.apply(&ev(
        2,
        kind::ASSISTANT_CHUNK,
        json!({ "text": " appended" }),
    ));
    let _ = empty.fullscreen_mut().viewer_lines(60, 20);
    let input = empty
        .presentation()
        .viewer_search_input_text()
        .expect("empty Editing query stays open across append");
    assert!(input.contains('▌'), "{input:?}");
    for ch in "app".chars() {
        assert!(
            empty
                .presentation_mut()
                .handle_key(&KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE))
        );
    }
    assert!(
        empty
            .presentation()
            .viewer_search_input_text()
            .is_some_and(|text| text.contains("app")),
        "printables remain query-owned after the append"
    );

    // Selection also uses reverse video in monochrome. Search underlines
    // every hit and inverts only the current hit against that selection.
    // Accepted query + Esc clear must also stay cold when the word returns.
    let mut accepted = TimelineModel::new();
    assistant(&mut accepted, "alpha beta");
    open_reader(&mut accepted, 60, 20);
    press_reader(&mut accepted, KeyCode::Char('/'));
    type_query(&mut accepted, "beta");
    press_reader(&mut accepted, KeyCode::Enter);
    assert_eq!(accepted.presentation().viewer_search_status().unwrap().1, 1);
    assert!(
        accepted
            .fullscreen_mut()
            .viewer_lines(60, 20)
            .iter()
            .any(|line| line.spans.iter().any(|span| {
                span.content.contains("beta")
                    && span.style.add_modifier.contains(Modifier::UNDERLINED)
            }))
    );
    press_reader(&mut accepted, KeyCode::Esc);
    accepted.apply(&ev(
        2,
        kind::ASSISTANT_CHUNK,
        json!({ "text": " beta again" }),
    ));
    let rows = accepted.fullscreen_mut().viewer_lines(60, 20);
    assert!(accepted.presentation().viewer_search_status().is_none());
    assert!(
        !rows.iter().any(|line| line
            .spans
            .iter()
            .any(|span| span.style.add_modifier.contains(Modifier::UNDERLINED))),
        "cleared accepted search must not resurrect"
    );
}

#[test]
fn manual_scroll_owns_anchor_and_is_not_overridden_by_search_reveal() {
    zh();
    let body = format!(
        "{}NEEDLE{}NEEDLE{}",
        "A".repeat(3_000),
        "B".repeat(4_000),
        "C".repeat(1_000)
    );
    let mut model = TimelineModel::new();
    assistant(&mut model, &body);
    open_reader(&mut model, 60, 20);
    press_reader(&mut model, KeyCode::Char('/'));
    type_query(&mut model, "NEEDLE");
    press_reader(&mut model, KeyCode::Enter);
    assert!(model.fullscreen().viewer().unwrap().scroll() > 0);
    press_reader(&mut model, KeyCode::Home);
    assert_eq!(model.fullscreen().viewer().unwrap().scroll(), 0);

    model.apply(&ev(
        1,
        kind::ASSISTANT_CHUNK,
        json!({ "text": format!("{body} NEEDLE appended") }),
    ));
    let _ = model.fullscreen_mut().viewer_lines(60, 20);
    assert_eq!(
        model.fullscreen().viewer().unwrap().scroll(),
        0,
        "live append preserves the manual Home anchor"
    );
    assert!(
        model.presentation().viewer_search_status().is_some(),
        "query stays accepted independently of view intent"
    );

    let _ = model.fullscreen_mut().viewer_lines(24, 20);
    assert_eq!(
        model.fullscreen().viewer().unwrap().scroll(),
        0,
        "resize preserves the manual anchor instead of re-revealing the hit"
    );
    press_reader(&mut model, KeyCode::Char('n'));
    assert!(
        model.fullscreen().viewer().unwrap().scroll() > 0,
        "explicit n reveals the next occurrence again"
    );
}

#[test]
fn zero_output_and_pending_tools_do_not_put_card_chrome_in_y() {
    zh();
    let mut zero = TimelineModel::new();
    zero.apply(&chat_start());
    zero.apply(&ev(
        1,
        "tool_call",
        json!({ "name": "bash", "callId": "zero-title", "view": { "card": "terminal", "title": "执行 echo ZERO ✓ 完成" } }),
    ));
    zero.apply(&ev(
        2,
        "tool_result",
        json!({
            "name": "bash", "callId": "zero-title",
            "arguments": "{\"command\":\"echo ZERO\"}",
            "view": { "card": "terminal", "title": "执行 echo ZERO ✓ 完成", "output": "", "exitCode": 0 }
        }),
    ));
    zero.fullscreen_mut().jump_end();
    zero.fullscreen_mut().open_viewer();
    zero.fullscreen_mut().viewer_lines(80, 40);
    let whole = zero
        .copy_viewer_whole_block()
        .and_then(|action| action.text)
        .expect("zero-output tool Y");
    assert!(
        !whole.contains("执行") && !whole.contains("完成"),
        "presenter title/status chrome never enters Y: {whole:?}"
    );
    assert!(
        whole.contains("echo ZERO"),
        "raw command source remains in Y: {whole:?}"
    );
    let metadata = zero
        .copy_selected_block_metadata()
        .and_then(|action| action.text)
        .expect("UI title remains available as metadata");
    assert!(metadata.contains("执行 echo ZERO"), "{metadata:?}");
    let mut raw_args = None;
    for _ in 0..20 {
        if let Some(copy) = selected_copy(&zero)
            && copy.contains("\"command\"")
        {
            raw_args = Some(copy);
            break;
        }
        press_reader(&mut zero, KeyCode::Down);
    }
    assert_eq!(
        raw_args.as_deref(),
        Some("{\"command\":\"echo ZERO\"}"),
        "raw argument detail remains the source-backed copy"
    );

    let mut pending = TimelineModel::new();
    pending.apply(&chat_start());
    pending.apply(&ev(
        1,
        "tool_call",
        json!({ "name": "bash", "callId": "pending-title", "view": { "card": "terminal", "title": "执行 sleep 10" } }),
    ));
    pending.apply(&ev(
        2,
        "job_registered",
        json!({
            "jobId": "job-only", "owner": "parent", "kind": "bash",
            "label": "job-only", "startedAt": 100.0,
            "toolCall": { "callId": "pending-title", "rootCallId": "pending-title" }
        }),
    ));
    pending.apply(
        &ev(
            u32::MAX,
            "job_output",
            json!({
                "sessionId": "parent", "generation": 1, "jobId": "job-only",
                "jobOwner": "parent", "jobKind": "bash", "jobLabel": "job-only",
                "chunks": [{ "at": 0, "text": "ONLY-OUTPUT\n", "channel": "stdout" }],
                "fromTotal": 0, "toTotal": 12, "lossy": false, "channels": ["stdout"]
            }),
        )
        .with_control(true),
    );
    pending.fullscreen_mut().jump_end();
    pending.fullscreen_mut().open_viewer();
    pending.fullscreen_mut().viewer_lines(80, 40);
    let whole = pending
        .copy_viewer_whole_block()
        .and_then(|action| action.text)
        .expect("pending/no-canonical Y");
    assert!(
        whole.contains("ONLY-OUTPUT"),
        "observer retained: {whole:?}"
    );
    assert!(
        !whole.contains("执行") && !whole.contains("运行中") && !whole.contains("\"card\""),
        "pending title/status/JSON chrome never enters Y: {whole:?}"
    );
}

fn plan_request() -> PresentationEvent {
    ev(
        u32::MAX,
        kind::QUESTION,
        json!({
            "revision":1,"phase":"blocking","callId":"exit","requestId":"r",
            "questions":[{
                "id":"plan-review",
                "question":"Proceed?",
                "detail":"# Plan\n\nA short plan line.\n\nSecond.",
                "options":[{"label":"Back"},{"label":"Ship"}],
                "intent":{"kind":"plan-review","approve":"Ship","callId":"exit"}
            }]
        }),
    )
    .with_control(true)
    .with_session_address("parent")
}

fn review_frame(model: &mut TimelineModel, w: u16, h: u16) -> String {
    reader_frame(model, w, h)
        .backend()
        .buf
        .content
        .chunks(w as usize)
        .map(|row| row.iter().map(Cell::symbol).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn plan_full_view_replaces_only_its_own_card() {
    zh();
    let mut model = TimelineModel::new();
    model.screen_mode = ScreenMode::Fullscreen;
    model.apply(&chat_start());
    model.apply(&plan_request());
    let shared = SharedState::new();
    let mut editor = TextArea::new();
    let card = review_frame(&mut model, 60, 20);
    assert!(card.contains("Tab"), "{card}");
    handle_key(&key(KeyCode::Enter), &shared, &mut editor, &mut model);
    for (w, h) in [(60, 20), (80, 30)] {
        let frame = review_frame(&mut model, w, h);
        assert!(!frame.contains("Tab") && frame.contains("Plan"), "{frame}");
        if w == 80 {
            assert!(
                frame.contains("A short plan line.") && frame.contains("Second."),
                "{frame}"
            );
        }
    }
    handle_key(&key(KeyCode::Esc), &shared, &mut editor, &mut model);
    assert!(model.card_keyboard());
    assert!(review_frame(&mut model, 60, 20).contains("Tab"));
    assert_eq!(model.presentation().viewer_modal_rect(), None);
}

#[test]
fn incoming_plan_keeps_attached_reader_visible_and_takes_keyboard() {
    zh();
    let mut model = TimelineModel::new();
    model.screen_mode = ScreenMode::Fullscreen;
    model.apply(&chat_start());
    assistant(&mut model, "alpha body");
    open_reader(&mut model, 60, 20);
    review_frame(&mut model, 60, 20);
    let before = model.presentation().viewer_modal_rect().unwrap();
    model.apply(&plan_request());
    let after = review_frame(&mut model, 60, 20);
    assert!(model.card_keyboard() && after.contains("Tab"), "{after}");
    assert_eq!(after.matches("alpha body").count(), 2, "{after}");
    assert_ne!(model.presentation().viewer_modal_rect(), Some(before));
}

fn summary_model(text: &str) -> TimelineModel {
    zh();
    let mut model = TimelineModel::new();
    model.screen_mode = ScreenMode::Fullscreen;
    model.apply(&ev(1, "compaction_start", json!({"compactionId":"a"})));
    model.apply(&ev(
        2,
        "compaction_summary",
        json!({"compactionId":"a","summary":[{"type":"text","text":text}]}),
    ));
    model.apply(&ev(3, "compaction_end", json!({"compactionId":"a"})));
    model.fullscreen_mut().jump_end();
    model
        .fullscreen_mut()
        .set_focus(dsh_build_tui::fullscreen::FullscreenFocus::Timeline);
    model
}

#[test]
fn blocking_card_owns_summary_hint_and_first_escape() {
    for query in [None, Some(""), Some("beta")] {
        let mut model = summary_model("alpha\n\nbeta");
        let before = review_frame(&mut model, 100, 24);
        assert!(before.replace(" ", "").contains("Enter看摘要"), "{before}");
        if let Some(text) = query {
            open_reader(&mut model, 90, 20);
            if !text.is_empty() {
                press_reader(&mut model, KeyCode::Char('/'));
                type_query(&mut model, text);
            }
        }
        let saved = model.presentation().viewer_search_input_text();
        let selected = model.presentation().selected_id();
        model.apply(&ev(
            4,
            "approval_request",
            json!({"requestId":"ap-test","revision":1,"toolName":"bash","callId":"qa","reason":"waiting"}),
        ).with_control(true));
        let shared = SharedState::new();
        let mut editor = TextArea::new();
        let card = review_frame(&mut model, 100, 24);
        assert!(
            model.card_keyboard() && !card.replace(" ", "").contains("Enter看摘要"),
            "{card}"
        );
        handle_paste("hidden", &mut editor, &mut model);
        handle_key(&key(KeyCode::Esc), &shared, &mut editor, &mut model);
        assert!(!model.card_keyboard());
        assert!(shared.sink.lock().unwrap().drain().is_empty());
        assert_eq!(model.presentation().viewer_search_input_text(), saved);
        assert_eq!(model.presentation().viewer().is_some(), query.is_some());
        handle_key(&key(KeyCode::Tab), &shared, &mut editor, &mut model);
        assert!(model.card_keyboard());
        handle_key(&key(KeyCode::Esc), &shared, &mut editor, &mut model);
        assert!(!model.card_keyboard());
        assert_eq!(model.presentation().viewer_search_input_text(), saved);
        for _ in 0..(usize::from(query.is_some()) + usize::from(saved.is_some())) {
            handle_key(&key(KeyCode::Esc), &shared, &mut editor, &mut model);
        }
        assert!(model.presentation().viewer().is_none());
        assert_eq!(model.presentation().selected_id(), selected);
        assert_eq!(
            model.fullscreen_focus(),
            dsh_build_tui::fullscreen::FullscreenFocus::Composer
        );
        assert!(shared.sink.lock().unwrap().drain().is_empty());
    }
}

#[test]
fn summary_live_search_selects_and_reveals_source_before_acceptance() {
    let text = format!(
        "first\r\n\r\n{}\n\n末段 needle\r\nnext\r\n\r\nlast needle",
        "行\n".repeat(40)
    );
    let mut model = summary_model(&text);
    open_reader(&mut model, 44, 7);
    press_reader(&mut model, KeyCode::Char('/'));
    type_query(&mut model, "needle");
    let rows = reader_rows(&mut model, 44, 7);
    assert!(
        rows.iter().any(|s| s.starts_with("▸ 末段 needle")),
        "{rows:?}"
    );
    assert_eq!(
        selected_copy(&model).as_deref(),
        Some("末段 needle\r\nnext\r\n")
    );
    press_reader(&mut model, KeyCode::Enter);
    press_reader(&mut model, KeyCode::Char('n'));
    assert_eq!(selected_copy(&model).as_deref(), Some("last needle"));
    press_reader(&mut model, KeyCode::Char('N'));
    assert_eq!(
        selected_copy(&model).as_deref(),
        Some("末段 needle\r\nnext\r\n")
    );
    press_reader(&mut model, KeyCode::Esc);
    press_reader(&mut model, KeyCode::Char('/'));
    handle_paste("first", &mut TextArea::new(), &mut model);
    assert_eq!(selected_copy(&model).as_deref(), Some("first\r\n"));
    assert!(reader_text(&mut model, 100, 24).contains("▸ first"));
}

#[test]
fn short_summary_actions_stay_next_to_wrapped_content_after_resize() {
    for text in ["one line", "first\nsecond\nthird\nfourth"] {
        let mut model = summary_model(text);
        open_reader(&mut model, 100, 24);
        for (w, h) in [(120, 36), (44, 7), (44, 12), (100, 24), (130, 40)] {
            let screen = review_frame(&mut model, w, h).replace(' ', "");
            let rows = screen.lines().collect::<Vec<_>>();
            let last = rows
                .iter()
                .position(|s| s.contains(&text.lines().last().unwrap().replace(' ', "")))
                .unwrap();
            let buttons = rows.iter().position(|s| s.contains("复制区块y")).unwrap();
            assert!((1..=2).contains(&(buttons - last)), "{screen}");
        }
    }
}

#[test]
fn missing_image_reader_keeps_raw_before_actions_and_names_the_return_focus() {
    use dsh_build_tui::fullscreen::FullscreenFocus;
    zh();
    for focus in [FullscreenFocus::Composer, FullscreenFocus::Timeline] {
        let mut model = TimelineModel::new();
        model.apply(&ev(1, "turn", json!({"turn":1})));
        model.apply(&ev(
            2,
            "turn",
            json!({"turn":1,"reason":{"kind":"error","error":{
                "code":"ATTACHMENT_NOT_FOUND","message":"Attachment object is missing."
            }}}),
        ));
        model.fullscreen_mut().jump_end();
        model.fullscreen_mut().set_focus(focus);
        model.fullscreen_mut().open_viewer();
        for (w, h) in [(44, 7), (44, 12), (130, 40)] {
            let frame = reader_frame(&mut model, w, h);
            let panel = model.fullscreen().viewer_modal_rect().unwrap();
            let rows: Vec<String> = (panel.y..panel.bottom())
                .map(|y| {
                    (panel.x..panel.right())
                        .map(|x| frame.backend().buf[(x, y)].symbol())
                        .collect::<String>()
                        .replace(" ", "")
                })
                .collect();
            let row = |needle: &str| {
                rows.iter()
                    .position(|s| s.contains(needle))
                    .unwrap_or_else(|| panic!("{needle} absent in {rows:?}"))
            };
            assert!(row("错误详情") < row("历史图片附件缺失"));
            assert!(row("历史图片附件缺失") < row("Attachmentobjectismissing."));
            assert!(row("Attachmentobjectismissing.") < row("/new"));
            assert!(row("Ctrl+R") < row("PgUp"));
            assert!(rows[row("/new")].contains("单独"));
            assert!(rows[row("Ctrl+R")].contains("草稿"));
            assert!(rows[0].contains("Esc") && rows[0].contains("输入框"));
            assert_eq!(rows[0].contains("Tab"), focus == FullscreenFocus::Timeline);
        }
    }
}

#[test]
fn missing_image_pages_reach_the_raw_tail_before_the_recovery_steps() {
    zh();
    let raw = (0..25)
        .map(|i| format!("RAW-{i:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "turn", json!({"turn":1})));
    model.apply(&ev(
        2,
        "turn",
        json!({"turn":1,"reason":{"kind":"error","error":{
            "code":"ATTACHMENT_NOT_FOUND","message":raw
        }}}),
    ));
    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().open_viewer();
    let mut pages = String::new();
    for _ in 0..10 {
        let frame = review_frame(&mut model, 44, 7);
        assert!(
            frame.contains("PgUp/PgDn") && frame.contains("Esc"),
            "{frame}"
        );
        pages.push_str(&frame);
        if frame.contains("Ctrl+R") {
            break;
        }
        press_reader(&mut model, KeyCode::PageDown);
    }
    for line in raw.lines() {
        assert!(pages.contains(line), "{line} missing");
    }
    assert!(pages.find("RAW-24").unwrap() < pages.find("/new").unwrap());
    assert!(pages.contains("Ctrl+R"));
    press_reader(&mut model, KeyCode::Home);
    assert!(review_frame(&mut model, 44, 7).contains("RAW-00"));
    assert!(
        model
            .fullscreen()
            .viewer()
            .unwrap()
            .full_document_text()
            .unwrap()
            .contains(&raw)
    );
}

#[test]
fn missing_image_question_owns_first_escape_unless_details_are_detached() {
    zh();
    for detached in [false, true] {
        let mut model = TimelineModel::new();
        model.screen_mode = ScreenMode::Fullscreen;
        model.apply(&chat_start());
        model.apply(&ev(1, "turn", json!({"turn":1})));
        model.apply(&ev(
            2,
            "turn",
            json!({"turn":1,"reason":{"kind":"error","error":{
                "code":"ATTACHMENT_NOT_FOUND","message":"RAWKEY"
            }}}),
        ));
        let shared = SharedState::new();
        let mut editor = TextArea::new();
        let mut press = |event, model: &mut TimelineModel| {
            handle_key(&event, &shared, &mut editor, model);
        };
        if detached {
            press(
                KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL),
                &mut model,
            );
        } else {
            for code in [KeyCode::Tab, KeyCode::End, KeyCode::Enter] {
                press(key(code), &mut model);
            }
        }
        assert!(
            review_frame(&mut model, 100, 24)
                .replace(" ", "")
                .contains("错误详情")
        );
        model.apply(
            &ev(
                u32::MAX,
                kind::QUESTION,
                json!({"revision":1,"phase":"blocking","requestId":"q","questions":[
                    {"id":"c","question":"CARDPROBE","options":[{"label":"Stay"},{"label":"Leave"}]}
                ]}),
            )
            .with_control(true)
            .with_session_address("parent"),
        );
        let frame = review_frame(&mut model, 100, 24);
        assert_eq!(frame.replace(' ', "").contains("错误详情"), detached);
        assert!(!frame.contains("Ctrl+E"), "{frame}");
        if detached {
            assert!(frame.replace(' ', "").contains("Esc回提问"), "{frame}");
        }
        press(key(KeyCode::Esc), &mut model);
        assert_eq!(model.blocking_parked(), !detached);
        assert_eq!(model.card_keyboard(), detached);
        assert_eq!(
            review_frame(&mut model, 100, 24)
                .replace(" ", "")
                .contains("错误详情"),
            !detached
        );
        if !detached {
            let parked = review_frame(&mut model, 44, 7).replace(' ', "");
            assert!(parked.contains("Tab返回卡片"), "{parked}");
            press(key(KeyCode::Tab), &mut model);
            assert!(model.card_keyboard());
        }
        assert!(shared.sink.lock().unwrap().drain().is_empty());
    }
}

#[test]
fn summary_editing_arrows_step_hits_without_accepting_the_query() {
    let mut model = summary_model("中文 中文\n\n末段中文");
    open_reader(&mut model, 44, 7);
    press_reader(&mut model, KeyCode::Char('/'));
    type_query(&mut model, "中文");
    for (code, count) in [
        (KeyCode::Down, "2/3"),
        (KeyCode::Up, "1/3"),
        (KeyCode::Up, "3/3"),
    ] {
        press_reader(&mut model, code);
        assert!(reader_text(&mut model, 44, 7).contains(count));
        assert!(model.presentation().viewer_search_input_open());
    }
    assert_eq!(selected_copy(&model).as_deref(), Some("末段中文"));
    type_query(&mut model, "nN");
    assert!(reader_text(&mut model, 44, 7).contains("中文nN"));
    press_reader(&mut model, KeyCode::Down);
    assert!(reader_text(&mut model, 44, 7).contains("0/0"));
    for _ in 0..2 {
        press_reader(&mut model, KeyCode::Backspace);
    }
    press_reader(&mut model, KeyCode::Up);
    press_reader(&mut model, KeyCode::Enter);
    assert!(reader_text(&mut model, 44, 7).contains("3/3"));
    press_reader(&mut model, KeyCode::Char('n'));
    assert!(reader_text(&mut model, 44, 7).contains("1/3"));
    press_reader(&mut model, KeyCode::Esc);
    assert!(!reader_text(&mut model, 44, 7).contains("1/3"));
}

#[test]
fn reader_quote_bash_output_excludes_other_sections() {
    let mut model = tool_fixture();
    open_reader(&mut model, 100, 24);
    press_reader(&mut model, KeyCode::Down);
    assert_eq!(selected_copy(&model).as_deref(), Some("B  \r\n"));
    let mut editor = TextArea::new();
    let shared = SharedState::new();
    handle_key(
        &KeyEvent::new(KeyCode::Char('r'), KeyModifiers::ALT),
        &shared,
        &mut editor,
        &mut model,
    );
    assert!(shared.sink.lock().unwrap().drain().is_empty());
    assert!(model.presentation().viewer().is_none());
    let action = dsh_build_tui::tui::composer_submit_action(&mut editor, &mut model).unwrap();
    assert_eq!(action.text.as_deref(), Some("> B  "));
}
