use ratatui::buffer::Buffer;
use serde_json::{Value, json};
use xai_ratatui_textarea::TextArea;

use crate::tui::{
    SharedState, TimelineModel, TuiMode, composer_submit_action, dispatch_key, dispatch_paste,
};

use super::*;

fn control(kind: &str, payload: Value) -> PresentationEvent {
    PresentationEvent::new(u32::MAX, kind, payload).with_control(true)
}

fn snapshot(session: &str, terminal: &str, attachment: &str, screen: &str) -> PresentationEvent {
    control(
        kind::USER_TERMINAL_SNAPSHOT,
        json!({
            "sessionId": session, "terminalId": terminal, "attachmentId": attachment,
            "state": "running", "writable": true, "cols": 20, "rows": 3, "screen": screen,
        }),
    )
}

fn output(session: &str, terminal: &str, attachment: &str, data: &str) -> PresentationEvent {
    control(
        kind::USER_TERMINAL_OUTPUT,
        json!({ "sessionId": session, "terminalId": terminal, "attachmentId": attachment, "data": data }),
    )
}

fn cell_symbols(
    terminal: &mut UserTerminalSurface,
    area: Rect,
    split: bool,
) -> (Buffer, Option<ratatui::layout::Position>) {
    let mut buffer = Buffer::empty(area);
    let mut frame = Frame {
        cursor_position: None,
        viewport_area: area,
        buffer: &mut buffer,
    };
    let geometry = split_drawer_geometry(area, split, tr(k::USER_TERMINAL_CLOSE_BTN));
    terminal.render_in_drawer(&mut frame, &geometry);
    let cursor = frame.cursor_position;
    (buffer, cursor)
}

#[test]
fn vt_output_paints_cells_and_keeps_osc_outside_the_frame() {
    let mut surface = UserTerminalSurface::default();
    surface.open_action(Some("a"), "first".into());
    surface.apply(
        &snapshot("a", "term", "att", "old\r\n\x1b[2;1H\x1b[38;2;1;2"),
        Some("a"),
    );
    let live = ";3m界e\u{301}\x1b]52;c;dGVzdA==\x07\x1b]0;Injected title\x1b\\";
    surface.apply(&output("a", "term", "att", live), Some("a"));
    let area = Rect::new(0, 0, 22, 5);
    let (buffer, cursor) = cell_symbols(&mut surface, area, false);
    assert_eq!(buffer[(1, 1)].symbol(), "o");
    assert_eq!(buffer[(1, 2)].symbol(), "界");
    assert_eq!(buffer[(3, 2)].symbol(), "e\u{301}");
    assert_eq!(buffer[(1, 2)].fg, ratatui::style::Color::Rgb(1, 2, 3));
    assert_eq!(cursor, Some((4, 2).into()));
    assert!(
        buffer
            .content
            .iter()
            .all(|cell| !cell.symbol().contains('\x1b'))
    );
    assert!(surface.pending_drawer_actions(area, false).is_empty());

    // Scrolled output reads back through the same grid and hides the live caret.
    surface.apply(
        &output("a", "term", "att", "\x1b[0m\r\n2\r\n3\r\n4"),
        Some("a"),
    );
    surface.mouse(MouseEventKind::ScrollUp);
    let (buffer, cursor) = cell_symbols(&mut surface, area, false);
    assert_eq!(buffer[(1, 1)].symbol(), "o");
    assert_eq!(cursor, None);
    surface.mouse(MouseEventKind::ScrollDown);
    assert!(cell_symbols(&mut surface, area, false).1.is_some());
}

#[test]
fn visible_terminal_owns_keys_and_paste_in_both_layouts() {
    for (layout, split, rows) in [("minimal", false, 22), ("fullscreen", true, 8)] {
        let mut model = TimelineModel::new();
        model.apply(&control(
            kind::CHAT_START,
            json!({ "sessionId": "a", "startupScreenMode": layout }),
        ));
        let mut textarea = TextArea::new();
        textarea.set_text("!");
        model
            .user_terminal
            .set_drawer_window(Rect::new(0, 0, 80, 24), split);
        let action = composer_submit_action(&mut textarea, &mut model).unwrap();
        assert_eq!(action.command.as_deref(), Some(""));
        assert_eq!(action.session_id.as_deref(), Some("a"));
        assert_eq!((action.cols, action.rows), (Some(78), Some(rows)));
        model.apply(&snapshot("a", "term", "att", "\x1b[?1h\x1b[?2004h"));
        textarea.set_text("preserve this draft");
        textarea.set_cursor(textarea.text().len());

        let shared = SharedState::new();
        let mut mode = TuiMode::Chat(model);
        for key in [
            KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
            KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
            KeyEvent::new(KeyCode::Up, KeyModifiers::NONE),
        ] {
            assert!(dispatch_key(&key, &shared, &mut textarea, &mut mode));
        }
        assert!(dispatch_paste("a\nb", &shared, &mut textarea, &mut mode));
        assert_eq!(textarea.text(), "preserve this draft");
        let actions = shared.sink.lock().unwrap().drain();
        assert_eq!(
            actions
                .iter()
                .filter_map(|action| action.data.as_deref())
                .collect::<Vec<_>>(),
            ["\x1b", "\x03", "\x1bOA", "\x1b[200~a\rb\x1b[201~"]
        );
        for action in actions {
            assert_eq!(action.r#type, "user-terminal-input");
            let wire = serde_json::to_value(action).unwrap();
            assert_eq!(wire["sessionId"], "a");
            assert_eq!(wire["terminalId"], "term");
            assert_eq!(wire["attachmentId"], "att");
        }

        assert!(dispatch_key(
            &KeyEvent::new(KeyCode::Left, KeyModifiers::ALT),
            &shared,
            &mut textarea,
            &mut mode,
        ));
        assert!(dispatch_paste(
            " back in chat",
            &shared,
            &mut textarea,
            &mut mode
        ));
        assert_eq!(textarea.text(), "preserve this draft back in chat");
        let actions = shared.sink.lock().unwrap().drain();
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].r#type, "user-terminal-detach");
    }
}

#[test]
fn session_switch_and_reattach_reject_old_frames_and_show_terminal_exit() {
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    model.apply(&control(kind::CHAT_START, json!({"sessionId": "a"})));
    textarea.set_text("!");
    composer_submit_action(&mut textarea, &mut model).unwrap();
    model.apply(&snapshot("a", "term", "old", "session A"));
    assert!(model.user_terminal.is_open());

    model.apply(&control(kind::SESSION_RESET, json!({"sessionId": "b"})));
    model.apply(&output("a", "term", "old", "stale"));
    assert!(!model.user_terminal.is_open());
    let actions = model
        .user_terminal
        .pending_drawer_actions(Rect::new(0, 0, 20, 4), false);
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].r#type, "user-terminal-detach");
    assert_eq!(actions[0].session_id.as_deref(), Some("a"));

    model.apply(&control(kind::SESSION_RESET, json!({"sessionId": "a"})));
    textarea.set_text("!");
    let open = composer_submit_action(&mut textarea, &mut model).unwrap();
    model.apply(&snapshot("a", "term", "old", "stale snapshot"));
    assert!(!model.user_terminal.is_open());
    let mut next = snapshot("a", "term", "new", "retained output");
    next.payload["submissionId"] = json!("stale-request");
    model.apply(&next);
    assert!(!model.user_terminal.is_open());
    next.payload["submissionId"] = json!(open.submission_id.unwrap());
    model.apply(&next);
    model.apply(&output("a", "term", "old", "\rWRONG"));
    model.apply(&output("b", "term", "new", "\rWRONG"));
    let mut state = control(
        kind::USER_TERMINAL_STATE,
        json!({
            "sessionId": "a", "terminalId": "term", "attachmentId": "old",
            "state": "exited", "writable": false, "exitCode": 7,
        }),
    );
    model.apply(&state);
    assert!(model.user_terminal.view.as_ref().unwrap().can_write());
    state.payload["attachmentId"] = json!("new");
    model.apply(&state);

    assert!(
        !model.user_terminal.is_open(),
        "only the exited view returns to chat"
    );
    assert!(!model.user_terminal.has_background(Some("a")));
    textarea.set_text("/shell");
    let reopened = composer_submit_action(&mut textarea, &mut model).unwrap();
    let mut fresh = snapshot("a", "term-fresh", "att-fresh", "new process");
    fresh.payload["submissionId"] = json!(reopened.submission_id.unwrap());
    model.apply(&fresh);
    model.apply(&state);
    assert!(
        model.user_terminal.is_open(),
        "a delayed old exit cannot close the replacement"
    );
}

#[test]
fn resize_matches_the_drawn_pty_body_and_live_queries_reply_once() {
    for (split, rows) in [(false, 23), (true, 8)] {
        let mut surface = UserTerminalSurface::default();
        surface.open_action(Some("a"), "resize".into());
        surface.apply(&snapshot("a", "term", "att", "\x1b[6n"), Some("a"));
        let area = Rect::new(0, 0, 72, 25);
        let actions = surface.pending_drawer_actions(area, split);
        assert_eq!(
            actions.len(),
            1,
            "snapshot queries are not replayed to the PTY"
        );
        assert_eq!(actions[0].r#type, "user-terminal-resize");
        assert_eq!((actions[0].cols, actions[0].rows), (Some(70), Some(rows)));

        let query = format!("\x1b[{rows};70H!\x1b[6n");
        surface.apply(&output("a", "term", "att", &query), Some("a"));
        let actions = surface.pending_drawer_actions(area, split);
        let reply = format!("\x1b[{rows};70R");
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].data.as_deref(), Some(reply.as_str()));
        assert!(surface.pending_drawer_actions(area, split).is_empty());
        let (buffer, cursor) = cell_symbols(&mut surface, area, split);
        assert_eq!(buffer[(70, 23)].symbol(), "!");
        assert_eq!(cursor, Some((70, 23).into()));
    }
}

#[test]
fn image_only_shell_draft_stays_in_the_composer() {
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    textarea.set_text("!");
    crate::tui::paste::insert_image_chip_preflighted(
        &mut textarea,
        &mut model,
        "image/png",
        &[0x89, 0x50],
    );
    let draft = textarea.text().to_owned();
    assert!(composer_submit_action(&mut textarea, &mut model).is_none());
    assert_eq!(textarea.text(), draft);
    assert_eq!(model.image_chips().len(), 1);
}

#[test]
fn receipt_settles_only_its_submission_across_session_switches() {
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    model.apply(&control(kind::CHAT_START, json!({"sessionId": "a"})));
    textarea.set_text("!first");
    let first = composer_submit_action(&mut textarea, &mut model).unwrap();
    model.apply(&control(kind::SESSION_RESET, json!({"sessionId": "b"})));
    textarea.set_text("!second");
    let second = composer_submit_action(&mut textarea, &mut model).unwrap();
    assert_eq!(model.pending_shell_submits().len(), 2);

    model.apply(&control(
        kind::SHELL_SUBMIT_ACCEPTED,
        json!({"submissionId": first.submission_id}),
    ));
    assert_eq!(model.pending_shell_submits().len(), 2);
    let mut settled = control(
        "dsh-build/shell",
        json!({
            "version": 1, "executionId": "first-run", "submissionId": first.submission_id,
            "command": "first", "cwd": "/tmp", "state": "success", "seq": 1
        }),
    );
    settled.session_id = Some("a".into());
    model.apply(&settled);
    assert_eq!(model.pending_shell_submits().len(), 1);
    assert_eq!(model.pending_shell_submits()[0].draft.text, "!second");
    model.apply(&control(
        kind::SHELL_SUBMIT_REJECTED,
        json!({"submissionId": second.submission_id, "reason": "refused"}),
    ));
    assert!(model.pending_shell_submits().is_empty());
    assert!(model.consume_draft_restore(&mut textarea));
    assert_eq!(textarea.text(), "!second");
}

#[test]
fn existing_attachment_ack_does_not_leave_a_second_open_intent() {
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    model.apply(&control(kind::CHAT_START, json!({"sessionId": "a"})));
    textarea.set_text("!");
    let first = composer_submit_action(&mut textarea, &mut model).unwrap();
    textarea.set_text("/shell");
    let second = composer_submit_action(&mut textarea, &mut model).unwrap();

    let mut opened = snapshot("a", "term", "active", "active screen");
    opened.payload["submissionId"] = json!(first.submission_id);
    model.apply(&opened);
    model.apply(&control(
        kind::SHELL_SUBMIT_ACCEPTED,
        json!({"submissionId": second.submission_id}),
    ));

    let mut late = snapshot("a", "term", "unexpected", "unwanted screen");
    late.payload["submissionId"] = json!(second.submission_id);
    model.apply(&late);
    let view = model.user_terminal.view.as_ref().unwrap();
    assert_eq!(view.attachment.attachment_id, "active");
}

#[test]
fn split_drawer_detaches_on_ctrl_bracket_and_close_button_and_passes_outside_scroll() {
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    model.apply(&control(kind::CHAT_START, json!({"sessionId": "a"})));
    textarea.set_text("!");
    let open = composer_submit_action(&mut textarea, &mut model).unwrap();
    let mut snap = snapshot("a", "term", "att", "hello");
    snap.payload["submissionId"] = json!(open.submission_id);
    model.apply(&snap);
    assert!(model.user_terminal.is_open());

    let geom = crate::render::split_drawer::split_drawer_geometry(
        Rect::new(0, 0, 100, 30),
        true,
        "× 收起",
    );
    model.user_terminal.record_drawer_geometry(&geom);

    // Wheel outside the drawer passes through to the top timeline.
    let outside_scroll = crossterm::event::MouseEvent {
        kind: MouseEventKind::ScrollUp,
        column: 10,
        row: 2,
        modifiers: KeyModifiers::NONE,
    };
    assert!(matches!(
        model.user_terminal.mouse_event(&outside_scroll),
        super::UserTerminalMouse::Pass
    ));

    // Clicking the [×] button detaches the drawer.
    let close_rect = geom.close_hit.unwrap();
    let close_click = crossterm::event::MouseEvent {
        kind: crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left),
        column: close_rect.x,
        row: close_rect.y,
        modifiers: KeyModifiers::NONE,
    };
    assert!(matches!(
        model.user_terminal.mouse_event(&close_click),
        super::UserTerminalMouse::Detach(_)
    ));
    assert!(!model.user_terminal.is_open());
    assert!(model.user_terminal.has_background(Some("a")));

    // Reopen and verify Ctrl+] detaches too.
    let mut snap2 = snapshot("a", "term", "att2", "hello again");
    textarea.set_text("/shell");
    let open2 = composer_submit_action(&mut textarea, &mut model).unwrap();
    snap2.payload["submissionId"] = json!(open2.submission_id);
    model.apply(&snap2);
    assert!(model.user_terminal.is_open());
    let detach_action = model
        .user_terminal
        .key(&KeyEvent::new(KeyCode::Char('5'), KeyModifiers::CONTROL));
    assert!(detach_action.is_some());
    assert!(!model.user_terminal.is_open());
}

#[test]
fn terminal_rows_match_painted_columns_and_wraps() {
    use alacritty_terminal::index::Line;
    use reading::TerminalRow;

    let mut surface = UserTerminalSurface::default();
    surface.open_action(Some("a"), "first".into());
    surface.apply(
        &snapshot(
            "a",
            "term",
            "att",
            "1234567890123456789界e\u{301}\x1b[8m密\x1b[0m  x\r\n  y",
        ),
        Some("a"),
    );
    let grid = surface.view.as_ref().unwrap().term.grid();
    let first = TerminalRow::from_grid(&grid[Line(0)], 20);
    assert_eq!(first.text, "1234567890123456789");
    assert!(first.wraps);
    let second = TerminalRow::from_grid(&grid[Line(1)], 20);
    assert_eq!(second.text, "界e\u{301}  x");
    assert!(!second.wraps);
    assert_eq!(second.runs[0].cells, 0..2);
    assert_eq!(second.runs[0].bytes, 0..3);
    assert_eq!(second.runs[1].bytes, 3..6);
    assert_eq!(second.runs[2].cells, 5..6);
    assert_eq!(TerminalRow::from_grid(&grid[Line(2)], 20).text, "  y");
    assert!(TerminalRow::from_grid(&grid[Line(1)], 1).runs.is_empty());
    let (buffer, _) = cell_symbols(&mut surface, Rect::new(0, 0, 22, 5), false);
    for run in second.runs {
        assert_eq!(
            buffer[(1 + run.cells.start, 2)].symbol(),
            &second.text[run.bytes]
        );
    }
}

fn draw_grid(surface: &mut UserTerminalSurface) -> (TerminalFrame, Buffer) {
    let area = Rect::new(0, 0, 22, 5);
    let (buffer, _) = cell_symbols(surface, area, false);
    (surface.read_frame().unwrap(), buffer)
}

#[test]
fn frozen_scrollback_survives_eviction_and_returns_to_live_output() {
    let mut surface = UserTerminalSurface::default();
    surface.open_action(Some("a"), "first".into());
    let screen = (0..=1005)
        .map(|i| format!("{i}"))
        .collect::<Vec<_>>()
        .join("\r\n");
    surface.apply(&snapshot("a", "term", "att", &screen), Some("a"));
    let (start, _) = draw_grid(&mut surface);
    assert_eq!(start.first_row, SCROLLBACK_ROWS);
    assert_eq!(start.total_rows, 1003);
    assert_eq!(surface.read_row(start, 0).unwrap().text, "3");
    assert!(surface.read_row(start, 1003).is_none());
    assert!(surface.freeze_read(start));
    surface.apply(
        &output("a", "term", "att", &"\r\nnew".repeat(1010)),
        Some("a"),
    );
    assert_eq!(draw_grid(&mut surface).1[(1, 3)].symbol(), "1");
    for _ in 0..10 {
        assert!(surface.pan_read(-100));
    }
    assert!(!surface.pan_read(-1));
    assert!(surface.read_frame().is_none());
    let (top, buffer) = draw_grid(&mut surface);
    assert_eq!(top.first_row, 0);
    assert_eq!(buffer[(1, 1)].symbol(), "3");
    for i in (0..start.total_rows).rev() {
        assert_eq!(
            surface.read_row(start, i).unwrap().text,
            (i + 3).to_string()
        );
    }
    assert!(surface.pan_read(1));
    assert_eq!(draw_grid(&mut surface).1[(1, 1)].symbol(), "4");
    surface.end_read();
    assert!(surface.read_row(start, 0).is_none());
    let (live, buffer) = draw_grid(&mut surface);
    assert_eq!(live.first_row, SCROLLBACK_ROWS);
    assert_eq!(buffer[(1, 3)].symbol(), "n");
    assert_eq!(surface.read_row(live, 0).unwrap().text, "new");
    assert!(!surface.freeze_read(start));
}

#[test]
fn terminal_frame_rejects_replacements_and_preserves_live_scroll_anchor() {
    let mut surface = UserTerminalSurface::default();
    surface.open_action(Some("a"), "first".into());
    let initial = snapshot("a", "term", "att", "same\r\nsame\r\n\r\nend");
    surface.apply(&initial, Some("a"));
    let (old, _) = draw_grid(&mut surface);
    surface.apply(&output("a", "term", "att", "!"), Some("a"));
    assert!(!surface.freeze_read(old));
    surface.mouse(MouseEventKind::ScrollUp);
    let (start, _) = draw_grid(&mut surface);
    assert_eq!(start.first_row, 0);
    assert_eq!(surface.read_row(start, 2).unwrap().text, "");
    assert!(surface.freeze_read(start));
    assert!(surface.pan_read(1));
    assert!(!surface.pan_read(1));
    surface.apply(&output("a", "term", "att", "\r\nmore"), Some("a"));
    surface.end_read();
    let (restored, _) = draw_grid(&mut surface);
    assert_eq!(restored.first_row, 0);
    assert_eq!(surface.read_row(restored, 0).unwrap().text, "same");
    assert!(surface.freeze_read(restored));
    surface.apply(&initial, Some("a"));
    let (next, _) = draw_grid(&mut surface);
    assert_ne!(next.opening, restored.opening);
    assert!(surface.read_row(restored, 0).is_none());
    assert!(!surface.pan_read(-1));
}

#[test]
fn terminal_read_limits_clipped_cells_and_ends_on_resize() {
    let mut surface = UserTerminalSurface::default();
    surface.open_action(Some("a"), "first".into());
    surface.apply(&snapshot("a", "term", "att", "a界\r\nb\r\nc"), Some("a"));
    let (full, _) = draw_grid(&mut surface);
    assert!(surface.freeze_read(full));
    let (buffer, _) = cell_symbols(&mut surface, Rect::new(5, 4, 4, 4), false);
    let clipped = surface.read_frame().unwrap();
    assert_eq!(clipped.body, Rect::new(6, 5, 2, 2));
    assert_eq!(buffer[(7, 5)].symbol(), " ");
    assert_eq!(surface.read_row(clipped, 0).unwrap().text, "a");
    assert!(surface.read_row(clipped, 2).is_none());
    assert!(surface.read_row(full, 0).is_none());
    assert!(surface.freeze_read(clipped));
    let esc = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
    assert_eq!(surface.key(&esc).unwrap().data.as_deref(), Some("\x1b"));
    surface.pending_drawer_actions(Rect::new(0, 0, 25, 6), false);
    assert!(surface.read_frame().is_none());
    assert!(surface.read_row(clipped, 0).is_none());
}
