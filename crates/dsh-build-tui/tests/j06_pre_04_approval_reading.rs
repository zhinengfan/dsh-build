//! 回归：审批卡完整参数的「读得到头尾」与身份纪律。
//!
//! 覆盖四种情况。
//! 1. Minimal 展开态不能走 live-tail 底部跟随（头部不可达、无截断提示）；
//! 2. Fullscreen 8-9 行终端卡槽只剩 3-4 行时，正文不可见必须有明确提示；
//! 3. <47 列 footer 不能被裁掉滚动入口；
//! 4. 缺 callId / 重复 callId 时不得借用其他调用的参数（匹配不可靠即无展开）。
//!
//! 全部经真实 `render_frame` / `render_fullscreen_frame` 与 `handle_key`
//! 分发；滚动只读，绝不产生 approve/deny/取消 action。

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::json;

use dsh_build_tui::SharedState;
use dsh_build_tui::dto::PresentationEvent;
use dsh_build_tui::fullscreen::ScreenMode;
use dsh_build_tui::terminal::Terminal;
use dsh_build_tui::theme;
use dsh_build_tui::tui::{
    TimelineModel, handle_approval_key, handle_key, render_frame, render_fullscreen_frame,
};
use ratatui::backend::{Backend, ClearType, WindowSize};
use ratatui::buffer::{Buffer, Cell};
use ratatui::layout::{Position, Rect, Size};
use ratatui::style::Modifier;
use std::io::Write;
use xai_ratatui_textarea::{TextArea, TextAreaState};

/// Recording backend: `render_frame`/`render_fullscreen_frame` require
/// `Backend + Write`, which `TestBackend` does not implement.
#[derive(Default)]
struct FrameBackend {
    buf: Buffer,
}

impl FrameBackend {
    fn new(width: u16, height: u16) -> Self {
        Self {
            buf: Buffer::empty(Rect::new(0, 0, width, height)),
        }
    }

    fn condensed(&self) -> String {
        let mut rows = Vec::new();
        for y in 0..self.buf.area.height {
            let mut row = String::new();
            for x in 0..self.buf.area.width {
                row.push_str(self.buf[(x, y)].symbol());
            }
            rows.push(
                row.chars()
                    .filter(|ch| !ch.is_whitespace())
                    .collect::<String>(),
            );
        }
        rows.join("\n")
    }
}

/// Assign the recording buffer real scroll-region semantics: the region's rows
/// move by `n` and the vacated rows are blanked, like a terminal answering
/// CSI S/T. A no-op stub would leave stale glyphs where the recorded frame
/// claims scrolled rows, so the `scrolling-regions` leg would then read a
/// screen the real backend never shows.
#[cfg(feature = "scrolling-regions")]
fn scroll_region(buf: &mut Buffer, region: std::ops::Range<u16>, n: u16, down: bool) {
    let width = buf.area.width as usize;
    let start = (width * region.start.min(buf.area.height) as usize).min(buf.content.len());
    let end = (width * region.end.min(buf.area.height) as usize).min(buf.content.len());
    let cells = width * n as usize;
    if end <= start {
        return;
    }
    if cells >= end - start {
        for cell in &mut buf.content[start..end] {
            *cell = Cell::default();
        }
    } else if down {
        buf.content[start..end].rotate_right(cells);
        for cell in &mut buf.content[start..start + cells] {
            *cell = Cell::default();
        }
    } else {
        buf.content[start..end].rotate_left(cells);
        for cell in &mut buf.content[end - cells..end] {
            *cell = Cell::default();
        }
    }
}

impl Backend for FrameBackend {
    type Error = std::io::Error;

    // `scrolling-regions` is a test-only ratatui feature (production builds
    // without it): the trait methods exist only in that leg, so they are gated
    // here exactly like the production `FixedSizeBackend` passthrough.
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

    fn draw<'a, I>(&mut self, content: I) -> std::io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        for (x, y, cell) in content {
            if x < self.buf.area.width && y < self.buf.area.height {
                self.buf[(x, y)] = cell.clone();
                let width = unicode_width::UnicodeWidthStr::width(cell.symbol()) as u16;
                for next in x + 1..x.saturating_add(width).min(self.buf.area.width) {
                    self.buf[(next, y)].reset();
                }
            }
        }
        Ok(())
    }
    fn hide_cursor(&mut self) -> std::io::Result<()> {
        Ok(())
    }
    fn show_cursor(&mut self) -> std::io::Result<()> {
        Ok(())
    }
    fn get_cursor_position(&mut self) -> std::io::Result<Position> {
        Ok(Position::ORIGIN)
    }
    fn set_cursor_position<P: Into<Position>>(&mut self, _p: P) -> std::io::Result<()> {
        Ok(())
    }
    fn clear(&mut self) -> std::io::Result<()> {
        Ok(())
    }
    fn clear_region(&mut self, _ct: ClearType) -> std::io::Result<()> {
        Ok(())
    }
    fn size(&self) -> std::io::Result<Size> {
        Ok(Size::new(self.buf.area.width, self.buf.area.height))
    }
    fn window_size(&mut self) -> std::io::Result<WindowSize> {
        Ok(WindowSize {
            columns_rows: Size::new(self.buf.area.width, self.buf.area.height),
            pixels: Size::new(0, 0),
        })
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Write for FrameBackend {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn ev(seq: u32, kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn ctrl_f() -> KeyEvent {
    KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL)
}

fn shift_key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::SHIFT)
}

fn long_arguments() -> String {
    serde_json::to_string(&json!({
        "command": "printf 'one\\ntwo\\nthree'",
        "items": (0..80).collect::<Vec<_>>(),
        "tailMarker": "END-OF-ARGS",
    }))
    .expect("arguments serialize")
}

fn approval_model(mode: ScreenMode) -> TimelineModel {
    let mut model = TimelineModel::new();
    model.screen_mode = mode;
    model.apply(&ev(
        1,
        "tool_call",
        json!({
            "name": "bash",
            "callId": "c-long",
            "view": { "card": "terminal", "title": "printf …", "description": "长参数" },
            "arguments": long_arguments(),
        }),
    ));
    model.apply(
        &ev(
            2,
            "approval_request",
            json!({"requestId":"ap-test","revision":1, "toolName": "bash", "callId": "c-long" }),
        )
        .with_control(true),
    );
    model
}

/// The glyph cells occupied by `needle` on its row (wide-glyph continuation
/// cells are skipped by the symbol check).
fn cells_with_text<'a>(backend: &'a FrameBackend, needle: &str) -> Vec<&'a Cell> {
    for y in 0..backend.buf.area.height {
        let mut acc = String::new();
        let mut cells: Vec<(usize, &Cell)> = Vec::new();
        for x in 0..backend.buf.area.width {
            let cell = &backend.buf[(x, y)];
            let symbol = cell.symbol();
            if symbol.is_empty() {
                continue;
            }
            let start = acc.chars().count();
            acc.push_str(symbol);
            cells.push((start, cell));
        }
        if let Some(pos) = acc.find(needle) {
            let start = acc[..pos].chars().count();
            let end = start + needle.chars().count();
            return cells
                .into_iter()
                .filter(|(index, _)| *index >= start && *index < end)
                .map(|(_, cell)| cell)
                .collect();
        }
    }
    Vec::new()
}

fn screen_text(terminal: &Terminal<FrameBackend>) -> String {
    terminal.backend().condensed()
}

fn render_minimal(model: &mut TimelineModel, width: u16, height: u16) -> Terminal<FrameBackend> {
    let mut textarea = TextArea::new();
    let mut state = TextAreaState::default();
    let mut terminal = Terminal::new(FrameBackend::new(width, height)).expect("terminal");
    render_frame(&mut terminal, model, &mut textarea, &mut state, true).expect("minimal frame");
    terminal
}

fn render_fullscreen(model: &mut TimelineModel, width: u16, height: u16) -> Terminal<FrameBackend> {
    let mut textarea = TextArea::new();
    let mut state = TextAreaState::default();
    let mut terminal = Terminal::new(FrameBackend::new(width, height)).expect("terminal");
    render_fullscreen_frame(&mut terminal, model, &mut textarea, &mut state, true)
        .expect("fullscreen frame");
    terminal
}

#[test]
fn minimal_expanded_arguments_reach_head_and_tail_without_actions() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = approval_model(ScreenMode::Minimal);

    handle_key(&ctrl_f(), &shared, &mut textarea, &mut model);
    assert!(
        shared.sink.lock().unwrap().is_empty(),
        "Ctrl+F only displays"
    );
    let head = render_minimal(&mut model, 80, 24);
    let head = screen_text(&head);
    assert!(
        head.contains("\"items\""),
        "Minimal head is reachable: {head}"
    );
    assert!(
        head.contains("允许一次") && head.contains("拒绝"),
        "Minimal decisions stay pinned: {head}"
    );

    for scroll in [
        key(KeyCode::PageDown),
        shift_key(KeyCode::Down),
        key(KeyCode::End),
    ] {
        handle_key(&scroll, &shared, &mut textarea, &mut model);
        assert!(
            shared.sink.lock().unwrap().is_empty(),
            "{scroll:?} must not answer or cancel"
        );
    }
    let tail = render_minimal(&mut model, 80, 24);
    let tail = screen_text(&tail);
    assert!(
        tail.contains("END-OF-ARGS"),
        "Minimal tail is reachable: {tail}"
    );
    assert!(
        tail.contains("允许一次") && tail.contains("拒绝"),
        "Minimal decisions stay pinned at the tail: {tail}"
    );
    assert!(model.has_pending_approval(), "card stays pending");
    assert_eq!(textarea.text(), "", "scrolling never types into the draft");

    // Home returns to the head; the same window owns both ends.
    handle_key(&key(KeyCode::Home), &shared, &mut textarea, &mut model);
    let head_again = render_minimal(&mut model, 80, 24);
    let head_again = screen_text(&head_again);
    assert!(
        head_again.contains("\"items\""),
        "Home returns to the head: {head_again}"
    );
}

#[test]
fn fullscreen_tiny_screens_name_the_hidden_body_or_scroll_range() {
    let mut model = approval_model(ScreenMode::Fullscreen);
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    handle_key(&ctrl_f(), &shared, &mut textarea, &mut model);
    assert!(shared.sink.lock().unwrap().is_empty());

    // 8-row terminal: the blocking slot shrinks to 3 rows (status + 2
    // decisions). The card must say the body is hidden, not silently omit it.
    let eight = render_fullscreen(&mut model, 80, 8);
    let eight = screen_text(&eight);
    assert!(
        eight.contains("未显示（窗口过小）"),
        "8-row card names the hidden body: {eight}"
    );
    assert!(
        eight.contains("允许一次") && eight.contains("拒绝"),
        "8-row card keeps both decisions: {eight}"
    );

    // 9-row terminal: 4 rows leave one real body row; the status carries the
    // live range and the scroll entry so the body is known to be scrollable.
    let nine = render_fullscreen(&mut model, 80, 9);
    let nine = screen_text(&nine);
    assert!(
        nine.contains("PgUp/Dn"),
        "9-row card exposes the scroll entry: {nine}"
    );
    assert!(
        nine.contains("允许一次") && nine.contains("拒绝"),
        "9-row card keeps both decisions: {nine}"
    );
}

#[test]
fn narrow_fullscreen_footer_keeps_the_scroll_entry() {
    let mut model = approval_model(ScreenMode::Fullscreen);
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    handle_key(&ctrl_f(), &shared, &mut textarea, &mut model);
    assert!(shared.sink.lock().unwrap().is_empty());

    // 24 columns is the narrowest Fullscreen card (below that the floor
    // branch takes over). The legacy 47-column footer was cut before its
    // PgUp/PgDn segment here, so the only scroll entry vanished.
    let narrow = render_fullscreen(&mut model, 24, 20);
    let narrow = screen_text(&narrow);
    assert!(
        narrow.contains("PgUp"),
        "24-column footer keeps the scroll entry: {narrow}"
    );
    assert!(
        narrow.contains("Ctrl+F"),
        "24-column footer keeps the collapse gesture: {narrow}"
    );
    assert!(
        narrow.contains("允许一次") && narrow.contains("拒绝"),
        "24-column decisions stay pinned: {narrow}"
    );
}

#[test]
fn missing_or_duplicate_call_id_never_borrows_another_calls_arguments() {
    // Duplicate callId: two different tool calls share the id. Picking either
    // one would show the wrong approval body, so no preview and no expansion.
    let mut duplicate = TimelineModel::new();
    duplicate.apply(&ev(
        1,
        "tool_call",
        json!({
            "name": "bash",
            "callId": "dup",
            "view": { "card": "terminal", "title": "command-A" },
            "arguments": "{\"secret\":\"A\"}",
        }),
    ));
    duplicate.apply(&ev(
        2,
        "tool_call",
        json!({
            "name": "bash",
            "callId": "dup",
            "view": { "card": "terminal", "title": "command-B" },
            "arguments": "{\"secret\":\"B\"}",
        }),
    ));
    duplicate.apply(
        &ev(
            3,
            "approval_request",
            json!({"requestId":"ap-test","revision":1, "toolName": "bash", "callId": "dup" }),
        )
        .with_control(true),
    );
    let card = duplicate
        .blocking_lines()
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !card.contains("command-A") && !card.contains("command-B"),
        "duplicate callId must not pick either call: {card}"
    );
    assert!(
        !card.contains("Ctrl+F 展开"),
        "duplicate callId must not advertise an expansion: {card}"
    );
    assert!(
        handle_approval_key(&ctrl_f(), &mut duplicate).is_none(),
        "Ctrl+F is a no-op without a reliable identity"
    );
    let after = duplicate
        .blocking_lines()
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !after.contains("Ctrl+F 展开"),
        "still no expansion: {after}"
    );

    // Missing callId: the approval's `key` falls back to the tool name for
    // the host round-trip, but that is not an identity to match on.
    let mut missing = TimelineModel::new();
    missing.apply(&ev(
        1,
        "tool_call",
        json!({
            "name": "bash",
            "callId": "solo",
            "view": { "card": "terminal", "title": "solo-command" },
            "arguments": "{\"secret\":\"solo\"}",
        }),
    ));
    missing.apply(
        &ev(
            2,
            "approval_request",
            json!({"requestId":"ap-test","revision":1, "toolName": "bash" }),
        )
        .with_control(true),
    );
    let card = missing
        .blocking_lines()
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !card.contains("solo-command") && !card.contains("将执行"),
        "missing callId must not borrow a same-tool call: {card}"
    );
    assert!(
        handle_approval_key(&ctrl_f(), &mut missing).is_none(),
        "Ctrl+F is a no-op when the approval has no callId"
    );

    // A unique callId still pairs normally (the conservative rule must not
    // disable the feature).
    let mut unique = TimelineModel::new();
    unique.apply(&ev(
        1,
        "tool_call",
        json!({
            "name": "bash",
            "callId": "uniq",
            "view": { "card": "terminal", "title": "uniq-command" },
            "arguments": "{\"secret\":\"unique\"}",
        }),
    ));
    unique.apply(
        &ev(
            2,
            "approval_request",
            json!({"requestId":"ap-test","revision":1, "toolName": "bash", "callId": "uniq" }),
        )
        .with_control(true),
    );
    let card = unique
        .blocking_lines()
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        card.contains("将执行 · uniq-command") && card.contains("Ctrl+F 展开完整参数"),
        "unique callId still pairs: {card}"
    );
}


/// 真实 `01-approval.txt` 的批准形状：宿主把 escalation justification 作为
/// 长 reason（实际换行 + 约 80 段 `\n` 字面量）先于参数预览填入正文，长单行
/// command 再占数行。折叠态正文窗口因而被 reason 吃满 —— 修复前 Ctrl+F 入口
/// 就在被裁掉的尾部，只剩状态行的「N more lines」。
fn long_reason() -> String {
    let justification = (1..=80)
        .map(|n| format!("J06-HOST-BODY-{n:02}\\n"))
        .collect::<String>();
    format!("escalate sandbox to danger-full-access:\nJ06-HOST-HEAD\\n{justification}J06-HOST-TAIL")
}

fn long_command() -> String {
    format!("printf '{}' > host-marker.txt", "ARG ".repeat(90))
}

fn long_reason_model(mode: ScreenMode) -> TimelineModel {
    let mut model = TimelineModel::new();
    model.screen_mode = mode;
    model.apply(&ev(
        1,
        "tool_call",
        json!({
            "name": "bash",
            "callId": "call-j06-host",
            "view": { "card": "terminal", "title": long_command() },
            "arguments": serde_json::to_string(&json!({
                "command": long_command(),
                "timeoutMs": 60000,
                "tailMarker": "ARGS-END",
            }))
            .expect("arguments serialize"),
        }),
    ));
    model.apply(
        &ev(
            2,
            "approval_request",
            json!({"requestId":"ap-test","revision":1,
                "toolName": "bash",
                "callId": "call-j06-host",
                "reason": long_reason(),
            }),
        )
        .with_control(true),
    );
    model
}

#[test]
fn fullscreen_long_reason_keeps_the_ctrl_f_entry_and_decisions() {
    let mut model = long_reason_model(ScreenMode::Fullscreen);
    for (width, height) in [(100u16, 29u16), (80, 20), (60, 14), (40, 10), (24, 10)] {
        let frame = render_fullscreen(&mut model, width, height);
        let text = screen_text(&frame);
        assert!(
            text.contains("Ctrl+F"),
            "{width}x{height} keeps the expansion entry: {text}"
        );
        assert!(
            text.contains("允许一次") && text.contains("拒绝"),
            "{width}x{height} keeps both decisions: {text}"
        );
    }

    // The common 100x29 host terminal: the reason really overflows the window,
    // so the status row and the pinned entry coexist instead of the entry
    // being swallowed by the body.
    let frame = render_fullscreen(&mut model, 100, 29);
    let text = screen_text(&frame);
    assert!(
        text.contains("还有") || text.contains("未显示"),
        "the long reason is still windowed, not silently truncated: {text}"
    );
    assert!(
        text.contains("[1]") && text.contains("[2]"),
        "both numbered decisions reach the screen: {text}"
    );
    assert!(model.has_pending_approval(), "rendering never answers");
}

#[test]
fn fullscreen_tiny_height_degrades_honestly_but_keeps_safe_choices() {
    // 9-row terminal -> 4-row card: status + Ctrl+F entry + both decisions.
    let mut model = long_reason_model(ScreenMode::Fullscreen);
    let nine = screen_text(&render_fullscreen(&mut model, 80, 9));
    assert!(
        nine.contains("Ctrl+F"),
        "the 4-row card keeps the entry: {nine}"
    );
    assert!(
        nine.contains("允许一次") && nine.contains("拒绝"),
        "the 4-row card keeps both decisions: {nine}"
    );

    // 8-row terminal -> 3-row card: no row can hold status + entry + both
    // decisions. The card names the hidden body and keeps the safe choices.
    let mut model = long_reason_model(ScreenMode::Fullscreen);
    let eight = screen_text(&render_fullscreen(&mut model, 80, 8));
    assert!(
        eight.contains("未显示（窗口过小）"),
        "the 3-row card names the hidden body: {eight}"
    );
    assert!(
        eight.contains("允许一次") && eight.contains("拒绝"),
        "the 3-row card keeps both decisions: {eight}"
    );
}

#[test]
fn minimal_long_reason_keeps_the_entry_and_expanded_tail() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = long_reason_model(ScreenMode::Minimal);

    let collapsed = screen_text(&render_minimal(&mut model, 100, 24));
    assert!(
        collapsed.contains("Ctrl+F"),
        "Minimal collapsed keeps the entry: {collapsed}"
    );
    assert!(
        collapsed.contains("允许一次") && collapsed.contains("拒绝"),
        "Minimal collapsed keeps both decisions: {collapsed}"
    );
    assert!(
        !collapsed.contains("ARGS-END"),
        "the folded preview does not leak the full arguments: {collapsed}"
    );

    handle_key(&ctrl_f(), &shared, &mut textarea, &mut model);
    assert!(
        shared.sink.lock().unwrap().is_empty(),
        "Ctrl+F only displays"
    );
    let head = screen_text(&render_minimal(&mut model, 100, 24));
    assert!(
        head.contains("Ctrl+F"),
        "Minimal expanded names the way back: {head}"
    );
    assert!(
        head.contains("允许一次") && head.contains("拒绝"),
        "Minimal expanded keeps both decisions: {head}"
    );

    handle_key(&key(KeyCode::End), &shared, &mut textarea, &mut model);
    let tail = screen_text(&render_minimal(&mut model, 100, 24));
    assert!(
        tail.contains("ARGS-END"),
        "Minimal expanded reaches the argument tail: {tail}"
    );
    assert!(
        tail.contains("允许一次") && tail.contains("拒绝"),
        "Minimal tail keeps both decisions: {tail}"
    );
    assert!(shared.sink.lock().unwrap().is_empty());
    assert!(model.has_pending_approval());
}

#[test]
fn parked_long_reason_card_restores_the_choices_via_the_capsule_gesture() {
    let mut model = long_reason_model(ScreenMode::Fullscreen);
    assert!(handle_approval_key(&key(KeyCode::Esc), &mut model).is_none());
    assert!(model.blocking_parked());
    let text = screen_text(&render_fullscreen(&mut model, 100, 29));
    assert!(
        !text.contains("Ctrl+F"),
        "a parked card does not advertise the expansion: {text}"
    );
    assert!(
        text.contains("[?已暂放1条审批·Tab恢复整组]"),
        "the capsule names the return gesture: {text}"
    );
    assert!(
        !text.contains("允许一次") && !text.contains("拒绝"),
        "the capsule releases the inline decision rows: {text}"
    );
    assert!(model.has_pending_approval());
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let restore = key(KeyCode::Tab);
    handle_key(&restore, &shared, &mut textarea, &mut model);
    let restored = screen_text(&render_fullscreen(&mut model, 100, 29));
    assert!(
        restored.contains("允许一次") && restored.contains("拒绝"),
        "{restored}"
    );
    assert!(
        !restored.contains("已暂放1条审批·Tab恢复整组"),
        "{restored}"
    );
    assert!(shared.sink.lock().unwrap().is_empty());
}

#[test]
fn missing_call_id_long_reason_has_no_entry_in_a_windowed_card() {
    let mut model = TimelineModel::new();
    model.screen_mode = ScreenMode::Fullscreen;
    model.apply(&ev(
        1,
        "tool_call",
        json!({
            "name": "bash",
            "callId": "solo",
            "view": { "card": "terminal", "title": "solo-command" },
            "arguments": "{\"secret\":\"solo\"}",
        }),
    ));
    model.apply(&ev(
        2,
        "approval_request",
        json!({"requestId":"ap-test","revision":1, "toolName": "bash", "reason": long_reason() }),
    ).with_control(true));
    let text = screen_text(&render_fullscreen(&mut model, 100, 20));
    assert!(
        !text.contains("Ctrl+F"),
        "no identity means no expansion entry: {text}"
    );
    assert!(
        text.contains("允许一次") && text.contains("拒绝"),
        "the windowed degraded card keeps both decisions: {text}"
    );
}

fn reason_model(mode: ScreenMode) -> TimelineModel {
    let mut model = TimelineModel::new();
    model.screen_mode = mode;
    model.apply(
        &ev(
            1,
            "approval_request",
            json!({"requestId":"ap-test","revision":1,
                "toolName": "bash",
                "callId": "c-reason",
                "reason": "REASON_ROW",
                "arguments": "{\"command\":\"printf REASON_ROW\"}"
            }),
        )
        .with_control(true),
    );
    model
}

#[test]
fn fullscreen_approval_secondary_copy_is_muted_not_yellow() {
    let mut model = reason_model(ScreenMode::Fullscreen);
    let terminal = render_fullscreen(&mut model, 100, 32);
    let backend = terminal.backend();
    let cells = cells_with_text(backend, "REASON_ROW");
    assert!(!cells.is_empty(), "approval reason text is present");
    for cell in cells {
        assert_eq!(
            cell.fg,
            theme::palette().text_secondary,
            "approval reason uses the theme's secondary text colour"
        );
        assert!(
            !cell.modifier.contains(Modifier::DIM),
            "approval reason stays legible"
        );
    }
}

#[test]
fn minimal_collapsed_approval_selected_row_keeps_the_blue_band() {
    let mut model = approval_model(ScreenMode::Minimal);
    let terminal = render_minimal(&mut model, 60, 12);
    let backend = terminal.backend();
    let band = theme::selection_row_bg();
    let mut rows = Vec::new();
    for y in 0..backend.buf.area.height {
        if (0..backend.buf.area.width).any(|x| backend.buf[(x, y)].bg == band) {
            rows.push(y);
        }
    }
    assert!(
        !rows.is_empty(),
        "Minimal approval keeps the selected-row blue band: {}",
        screen_text(&terminal)
    );
    for y in rows {
        for x in 0..backend.buf.area.width {
            let cell = &backend.buf[(x, y)];
            if cell.symbol().trim().is_empty() || cell.bg != band {
                continue;
            }
            assert!(
                theme::is_selection_foreground(cell.fg),
                "Minimal approval selected cell ({x},{y}) bypasses the selected-role seam: {cell:?}"
            );
        }
    }
}
