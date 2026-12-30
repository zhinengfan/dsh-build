use super::*;
use crate::dto::{PresentationEvent, kind};
use crate::tui::{
    FullscreenFocus, Terminal, TextAreaState,
    tests::transcript_mouse_recovery_tests::WritableBackend,
};
use crossterm::event::{KeyEvent, MouseEvent};
use ratatui::backend::TestBackend;
use serde_json::json;

fn control(kind: &str, value: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(u32::MAX, kind, value).with_control(true)
}

struct Harness {
    root: TimelineModel,
    team: TeamWorkspace,
    editor: TextArea,
    shared: SharedState,
    runtime: ReadingRuntime,
    term: Terminal<WritableBackend>,
}

impl Harness {
    fn new() -> Self {
        let mut root = TimelineModel::new();
        root.screen_mode = ScreenMode::Fullscreen;
        root.session_id = Some("root".into());
        root.generation = Some(3);
        root.apply(&PresentationEvent::new(
            7,
            kind::ASSISTANT_MESSAGE,
            json!({"content":"prefix IMAGE_OK suffix"}),
        ));
        Self {
            root,
            team: Default::default(),
            editor: TextArea::new(),
            shared: SharedState::new(),
            runtime: Default::default(),
            term: Terminal::new(WritableBackend {
                inner: TestBackend::new(160, 36),
            })
            .unwrap(),
        }
    }
    fn parts(&mut self) -> (&mut ReadingRuntime, Workspace<'_>) {
        (
            &mut self.runtime,
            Workspace {
                root: &mut self.root,
                editor: &mut self.editor,
                team: &mut self.team,
                shared: &self.shared,
            },
        )
    }
    fn draw(&mut self) {
        let (runtime, mut ws) = self.parts();
        runtime.begin(&mut ws);
        let mut state = TextAreaState::default();
        let (model, input, s) =
            self.team
                .render_parts()
                .unwrap_or((&mut self.root, &mut self.editor, &mut state));
        crate::render::frame::render_frame_reading(
            &mut self.term,
            model,
            input,
            s,
            true,
            Some(&mut self.runtime),
        )
        .unwrap();
        let (runtime, mut ws) = self.parts();
        runtime.publish(&mut ws);
    }
    fn find(&self, word: &str) -> Position {
        self.find_in(word, self.term.backend().inner.buffer().area)
    }
    fn find_in(&self, word: &str, area: Rect) -> Position {
        let b = self.term.backend().inner.buffer();
        for y in area.top()..area.bottom() {
            for x in area.left()..area.right() {
                let mut column = x;
                if word.graphemes(true).all(|g| {
                    let cell = b.cell((column, y));
                    column += g.width() as u16;
                    cell.is_some_and(|cell| cell.symbol() == g)
                }) {
                    return Position::new(x, y);
                }
            }
        }
        panic!("missing {word} in {b:?}");
    }
    fn event(&mut self, event: Event) -> bool {
        let (runtime, mut ws) = self.parts();
        runtime.event(&mut ws, &event)
    }
    fn mouse(&mut self, kind: MouseEventKind, p: Position) {
        assert!(
            self.event(Event::Mouse(MouseEvent {
                kind,
                column: p.x,
                row: p.y,
                modifiers: KeyModifiers::NONE
            })),
            "{kind:?} {p:?} {:?}",
            self.runtime
                .frames
                .iter()
                .map(|p| (&p.view, p.area))
                .collect::<Vec<_>>()
        );
    }
    fn key(&mut self, code: KeyCode, mods: KeyModifiers) -> bool {
        self.event(Event::Key(KeyEvent::new(code, mods)))
    }
    fn live_key(&mut self, code: KeyCode, mods: KeyModifiers) {
        if !self.key(code, mods) {
            crate::tui::handle_live_key(
                &KeyEvent::new(code, mods),
                &self.shared,
                &mut self.editor,
                &mut self.root,
            );
        }
    }
    fn assert_quote(&self, left: &str, body: &str, right: &str) {
        let refs = self.root.capture_references(&self.editor);
        assert_eq!(refs.len(), 1);
        let outgoing =
            crate::tui::composer_references::submitted_references(self.editor.text(), &refs).0;
        let quoted = format!(
            "> {}",
            body.strip_suffix('\n')
                .unwrap_or(body)
                .replace('\n', "\n> ")
        );
        let expected = [left, &quoted, right]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
        assert_eq!(outgoing, expected);
    }
    fn drain(&self) -> Vec<TuiAction> {
        self.shared.sink.lock().unwrap().drain()
    }
    fn action(&self, kind: &str) -> TuiAction {
        let mut actions = self.drain();
        assert_eq!(actions.len(), 1, "{actions:?}");
        let a = actions.pop().unwrap();
        assert_eq!(a.r#type, kind);
        a
    }
    fn drag(&mut self, word: &str) -> TuiAction {
        self.drag_direction(word, false)
    }
    fn drag_direction(&mut self, word: &str, reverse: bool) -> TuiAction {
        self.draw();
        let a = self.find_in(word, self.runtime.frames.last().unwrap().area);
        let b = Position::new(a.x + word.width() as u16 - 1, a.y);
        self.drag_between(a, b, reverse, word)
    }
    fn drag_between(&mut self, a: Position, b: Position, reverse: bool, word: &str) -> TuiAction {
        let (a, b) = if reverse { (b, a) } else { (a, b) };
        self.mouse(MouseEventKind::Down(MouseButton::Left), a);
        self.draw();
        self.mouse(MouseEventKind::Drag(MouseButton::Left), b);
        self.draw();
        assert!(self.drain().is_empty());
        assert!(
            self.term.backend().inner.buffer()[a]
                .modifier
                .contains(Modifier::REVERSED)
        );
        self.mouse(MouseEventKind::Up(MouseButton::Left), b);
        let copy = self.action("selection-copy");
        assert_eq!(copy.text.as_deref(), Some(word));
        self.draw();
        copy
    }
    fn result(&mut self, a: &TuiAction, status: CopyStatus) {
        let (r, mut w) = self.parts();
        r.receipt(
            &mut w,
            SelectionReceipt::Copy {
                request_id: a.request_id.as_deref().unwrap(),
                view: a.view.as_deref().unwrap(),
                status,
            },
        );
        self.draw();
    }
    fn accept(&mut self, a: &TuiAction) {
        self.quote_result(a, Ok(a.text.as_deref().unwrap()));
    }
    fn quote_result(&mut self, a: &TuiAction, result: Result<&str, &str>) {
        let (r, mut w) = self.parts();
        r.receipt(
            &mut w,
            SelectionReceipt::Quote {
                request_id: a.request_id.as_deref().unwrap(),
                view: a.view.as_deref().unwrap(),
                session_id: a.session_id.as_deref().unwrap(),
                generation: a.generation.unwrap(),
                child_session_id: a.child_session_id.as_deref(),
                from_seq: a.from_seq.unwrap(),
                result,
            },
        );
    }
    fn side(&mut self) {
        for kind in ["side_open", "side_snapshot"] {
            self.root.apply(&control(
                kind,
                json!({"parent":"root","generation":3,"child":"side"}),
            ));
        }
        let (m, _, _) = self.root.side_chat.reading_parts().unwrap();
        m.generation = Some(8);
        m.apply(&PresentationEvent::new(
            11,
            kind::ASSISTANT_MESSAGE,
            json!({"content":"side BODY end"}),
        ));
    }
    fn member(&mut self, side: bool, interactive: bool) {
        let (m, _, team) = if side {
            self.root.side_chat.reading_parts().unwrap()
        } else {
            (&mut self.root, &mut self.editor, &mut self.team)
        };
        let parent = m.session_id.clone().unwrap();
        let generation = m.generation.unwrap();
        let mode = if interactive {
            "continuable"
        } else {
            "one-shot"
        };
        team.apply(&control(kind::WORK_SURFACE_SNAPSHOT,json!({"sessionId":parent,"generation":generation,"revision":1,"initial":false,"jobs":[],"subagents":[{"kind":"child","id":"member","parentId":parent,"depth":1,"mode":mode,"canSend":interactive,"activity":"idle"}],"team":{"enabled":true,"available":true,"saving":false,"tasks":[]}})),m);
        team.note_opening(&mut TuiAction::subagent_transcript_open("member"), m);
        let ev = control(
            kind::SUBAGENT_TRANSCRIPT,
            json!({"parentSessionId":parent,"childSessionId":"member","generation":generation,"revision":1,"mode":mode,"interactive":interactive,"activity":"idle","events":[{"seq":1,"kind":"assistant_message","payload":{"content":"member CHILD end"}}]}),
        );
        if !team.apply(&ev, m) {
            m.apply(&ev);
        }
    }
}

#[test]
fn attachment_selection_inserts_only_frozen_text_in_timeline_and_reader() {
    for (kind, name, marker) in [
        ("image", "pic.png", "[Image 1]"),
        ("file", "说明.txt", "[📎 说明.txt]"),
    ] {
        for reader in [false, true] {
            for reverse in [false, true] {
                let mut h = Harness::new();
                let payload = json!({
                    "content": format!("{marker}前H中O后"),
                    "raw": {"content":[{"type":kind,"attachment":{"name":name}},{"type":"text","text":"前H中O后"}]}
                });
                h.root
                    .apply(&PresentationEvent::new(8, kind::USER_MESSAGE, payload));
                h.editor.set_text("abcd");
                h.editor.set_cursor(4);
                crate::tui::paste::insert_image_chip_preflighted(
                    &mut h.editor,
                    &mut h.root,
                    "image/png",
                    b"draft",
                );
                h.editor.set_selection(3, 1);
                h.editor.set_cursor(1);
                if reader {
                    h.root.presentation.move_selection(0);
                    h.root.presentation.open_viewer();
                    assert!(h.root.presentation.viewer().is_some());
                }
                let copy = h.drag_direction("H中O", reverse);
                h.result(&copy, CopyStatus::Clipboard);
                if reverse {
                    let p = h.find_in("Alt+R", h.runtime.frames.last().unwrap().area);
                    h.mouse(MouseEventKind::Down(MouseButton::Left), p);
                    h.mouse(MouseEventKind::Up(MouseButton::Left), p);
                } else {
                    assert!(h.key(KeyCode::Char('r'), KeyModifiers::ALT));
                }
                assert!(h.drain().is_empty());
                h.assert_quote("a", "H中O", "bcd[Image #1] ");
                assert_eq!(h.root.image_chips.len(), 1);
                assert_eq!(h.editor.elements().len(), 2);
                assert!(h.root.presentation.viewer().is_none());
            }
        }
    }
}

#[test]
fn reader_preserves_multiline_user_text_with_and_without_attachments() {
    let tail = "\n  indented line\n\n\nthird para";
    for (kind, name, marker) in [
        ("image", "pic.png", "[Image 1]"),
        ("file", "说明.txt", "[📎 说明.txt]"),
    ] {
        let body = format!("{marker}{tail}");
        let expected = format!("{marker}\n  indented line\n\n\nthird");
        for raw in [
            json!([{"type":"text","text":body}]),
            json!([{"type":kind,"attachment":{"name":name}},{"type":"text","text":tail}]),
        ] {
            for reverse in [false, true] {
                let mut h = Harness::new();
                h.root.apply(&PresentationEvent::new(
                    8,
                    kind::USER_MESSAGE,
                    json!({"content":body,"raw":{"content":raw}}),
                ));
                h.editor.set_text("ABCD");
                h.editor.set_cursor(2);
                h.root.presentation.move_selection(0);
                h.root.presentation.open_viewer();
                h.draw();
                assert_eq!(h.root.presentation.viewer_copy_text().unwrap(), body);
                let area = h.runtime.frames.last().unwrap().area;
                let start = h.find_in(marker, area);
                let end = h.find_in("d para", area);
                let copy = h.drag_between(start, end, reverse, &expected);
                assert_eq!(
                    h.find_in("indented line", area),
                    Position::new(start.x + 2, start.y + 1)
                );
                assert_eq!(end.y, start.y + 4);
                h.result(&copy, CopyStatus::Clipboard);
                assert!(h.key(KeyCode::Char('r'), KeyModifiers::ALT));
                if raw[0]["type"] == "text" {
                    let request = h.action("message-quote");
                    assert_eq!(request.text.as_deref(), Some(expected.as_str()));
                    assert_eq!(request.from_seq, Some(8));
                    h.accept(&request);
                } else {
                    assert!(h.drain().is_empty());
                }
                h.assert_quote("AB", &expected, "CD");
                assert!(h.root.presentation.viewer().is_none());
            }
        }
    }
}

#[test]
fn reader_keeps_quote_source_for_literal_attachment_labels() {
    for marker in ["[Image 1]", "[📎 说明.txt]"] {
        let mut h = Harness::new();
        let body = format!("{marker}正文");
        h.root.apply(&PresentationEvent::new(
            8,
            kind::USER_MESSAGE,
            json!({"content":body,"raw":{"content":[{"type":"text","text":body}]}}),
        ));
        h.root.presentation.move_selection(0);
        h.root.presentation.open_viewer();
        h.drag("正文");
        assert!(h.key(KeyCode::Char('r'), KeyModifiers::ALT));
        let quote = h.action("message-quote");
        assert_eq!(quote.from_seq, Some(8));
        assert_eq!(
            json!(quote.values),
            json!({"startByte":marker.len(),"endByte":body.len()})
        );
    }
}

#[test]
fn literal_attachment_labels_keep_utf8_offsets_and_rejected_quotes_never_insert() {
    for prefix in ["前", "[Image 1]前", "[📎 说明.txt]前"] {
        let mut h = Harness::new();
        let body = format!("{prefix}H中O后");
        h.root.apply(&PresentationEvent::new(
            8,
            kind::USER_MESSAGE,
            json!({
                "content":body, "raw":{"content":[{"type":"text","text":body}]}
            }),
        ));
        h.editor.set_text("draft");
        h.drag("H中O");
        assert!(h.key(KeyCode::Char('r'), KeyModifiers::ALT));
        let quote = h.action("message-quote");
        assert_eq!(quote.from_seq, Some(8));
        assert_eq!(
            json!(quote.values),
            json!({"startByte":prefix.len(),"endByte":prefix.len() + "H中O".len()})
        );
        h.quote_result(&quote, Err("rejected"));
        h.accept(&quote);
        assert_eq!(h.editor.text(), "draft");
        assert!(h.runtime.controller.span().is_some());
        assert!(h.drain().is_empty());
    }
}

#[test]
fn timeline_retries_only_frozen_text_and_quotes_once_at_original_draft() {
    let mut h = Harness::new();
    h.root.presentation.set_focus(FullscreenFocus::Timeline);
    let a = h.drag("IMAGE");
    h.result(&a, CopyStatus::Failed("busy"));
    assert!(h.key(KeyCode::Char('y'), KeyModifiers::NONE));
    let b = h.action("selection-copy");
    assert_ne!(a.request_id, b.request_id);
    assert_eq!(a.text, b.text);
    h.result(&a, CopyStatus::Clipboard);
    h.result(&b, CopyStatus::Sent);
    assert!(h.key(KeyCode::Char('r'), KeyModifiers::ALT));
    let quote = h.action("message-quote");
    assert_eq!(quote.text, a.text);
    assert_eq!(quote.from_seq, Some(7));
    h.accept(&quote);
    h.accept(&quote);
    assert_eq!(h.editor.elements().len(), 1);
    assert!(h.runtime.controller.span().is_none());
    assert!(h.drain().is_empty());
}

#[test]
fn reader_inserts_quote_and_closes_only_after_success() {
    let mut h = Harness::new();
    h.editor.set_text("abcd");
    h.editor.set_selection(3, 1);
    h.editor.set_cursor(1);
    h.root
        .presentation
        .open_text_viewer("reader", "left PLAIN right");
    h.drag("PLAIN");
    let p = h.find_in("Alt+R", h.runtime.frames.last().unwrap().area);
    h.mouse(MouseEventKind::Down(MouseButton::Left), p);
    assert!(h.root.presentation.viewer().is_some());
    h.mouse(MouseEventKind::Up(MouseButton::Left), p);
    h.assert_quote("a", "PLAIN", "bcd");
    assert!(h.root.presentation.viewer().is_none());
    assert!(h.drain().is_empty());
}

#[test]
fn side_and_nested_member_route_receipts_to_only_their_own_editor() {
    for side in [false, true] {
        for member in [false, true] {
            let mut h = Harness::new();
            if side {
                h.side();
            }
            if member {
                h.member(side, true);
            }
            h.drag(if member {
                "CHILD"
            } else if side {
                "BODY"
            } else {
                "IMAGE"
            });
            assert!(h.key(KeyCode::Char('r'), KeyModifiers::ALT));
            let quote = h.action("message-quote");
            assert_eq!(quote.side_window.is_some(), side);
            assert_eq!(
                quote.child_session_id.as_deref(),
                member.then_some("member")
            );
            h.accept(&quote);
            if side || member {
                assert!(h.editor.text().is_empty());
            }
            let (_, mut ws) = h.parts();
            let mut pane = ws.pane(side).unwrap();
            assert_eq!(pane.active().1.elements().len(), 1);
            assert_eq!(
                pane.active().0.fullscreen_focus(),
                FullscreenFocus::Composer
            );
        }
    }
}

#[test]
fn transcript_writes_quote_only_to_opener() {
    let mut h = Harness::new();
    h.member(false, false);
    h.drag("CHILD");
    assert!(h.key(KeyCode::Char('r'), KeyModifiers::ALT));
    h.assert_quote("", "CHILD", "");
    assert!(!h.root.transcript_open());
    h.action("subagent-transcript-close");
}

#[test]
fn shell_freezes_on_press_and_releases_on_typing() {
    let mut h = Harness::new();
    h.root
        .user_terminal
        .open_action(Some("root"), "first".into());
    h.root.user_terminal.apply(&control(kind::USER_TERMINAL_SNAPSHOT,json!({"sessionId":"root","terminalId":"term","attachmentId":"att","state":"running","writable":true,"cols":20,"rows":3,"screen":"grid SHELL end"})),Some("root"));
    let first = h.drag("SHELL");
    h.root.user_terminal.apply(&control(kind::USER_TERMINAL_OUTPUT,json!({"sessionId":"root","terminalId":"term","attachmentId":"att","data":"\rREPLACED"})),Some("root"));
    h.result(&first, CopyStatus::Failed("busy"));
    let pos = h.find("重");
    h.mouse(MouseEventKind::Down(MouseButton::Left), pos);
    h.mouse(MouseEventKind::Up(MouseButton::Left), pos);
    assert_eq!(h.action("selection-copy").text, first.text);
    let token = h.root.user_terminal.read_frame().unwrap();
    for (code, mods, expected) in [
        (KeyCode::Char('r'), KeyModifiers::ALT, "\x1br"),
        (KeyCode::Char('y'), KeyModifiers::NONE, "y"),
        (KeyCode::Esc, KeyModifiers::NONE, "\x1b"),
        (KeyCode::Char('c'), KeyModifiers::CONTROL, "\x03"),
    ] {
        assert!(!h.key(code, mods));
        assert_eq!(
            h.root
                .user_terminal
                .key(&KeyEvent::new(code, mods))
                .unwrap()
                .data
                .as_deref(),
            Some(expected)
        );
    }
    assert!(h.root.user_terminal.read_frame().is_none());
    h.draw();
    assert_ne!(h.root.user_terminal.read_frame(), Some(token));
    assert!(h.editor.text().is_empty());
}

#[test]
fn delayed_receipts_and_drag_back_cannot_trigger_the_old_target() {
    let mut h = Harness::new();
    h.drag("IMAGE");
    assert!(h.key(KeyCode::Char('r'), KeyModifiers::ALT));
    let quote = h.action("message-quote");
    h.root.draft_instance = crate::tui::composer_references::next_instance();
    h.accept(&quote);
    assert!(h.editor.text().is_empty());
    h.draw();
    let p = h.find("IMAGE");
    let before = (
        h.root.presentation.focus(),
        h.root.presentation.selected_id(),
    );
    h.mouse(MouseEventKind::Down(MouseButton::Left), p);
    h.mouse(
        MouseEventKind::Drag(MouseButton::Left),
        Position::new(p.x + 2, p.y),
    );
    h.mouse(MouseEventKind::Up(MouseButton::Left), p);
    assert_eq!(
        (
            h.root.presentation.focus(),
            h.root.presentation.selected_id()
        ),
        before
    );
    assert!(h.drain().is_empty());
    h.mouse(MouseEventKind::Down(MouseButton::Left), p);
    assert!(!h.event(Event::FocusLost));
    h.mouse(
        MouseEventKind::Up(MouseButton::Left),
        Position::new(p.x + 4, p.y),
    );
    assert!(h.drain().is_empty());
}

#[test]
fn stationary_edge_scroll_uses_deadline_and_keeps_focus() {
    let mut h = Harness::new();
    let body = (0..90)
        .map(|n| format!("line number {n}"))
        .collect::<Vec<_>>()
        .join("\n\n");
    h.root.apply(&PresentationEvent::new(
        8,
        kind::ASSISTANT_MESSAGE,
        json!({"content":body}),
    ));
    h.draw();
    let p = &h.runtime.frames[0];
    let r = p.layout.runs.iter().find(|r| r.row >= 4).unwrap();
    let a = Position::new(p.area.x + r.cells.start, p.area.y + r.row);
    let b = Position::new(a.x, p.area.y);
    let before = h.root.presentation.selected_id();
    h.mouse(MouseEventKind::Down(MouseButton::Left), a);
    h.mouse(MouseEventKind::Drag(MouseButton::Left), b);
    h.draw();
    let top = h.root.presentation.scroll_top();
    for _ in 0..3 {
        let (runtime, mut ws) = h.parts();
        runtime.tick(&mut ws, runtime.controller.deadline().unwrap());
        h.draw();
    }
    assert_eq!(h.root.presentation.scroll_top() + 3, top);
    assert_eq!(h.root.presentation.selected_id(), before);
    assert!(h.drain().is_empty());
    h.mouse(MouseEventKind::Up(MouseButton::Left), b);
    assert!(h.action("selection-copy").text.unwrap().lines().count() > 3);
    assert!(h.runtime.controller.deadline().is_none());
    h.draw();
    assert_eq!(h.find("复制中").y, b.y + 1);
    assert_eq!(h.root.presentation.selected_id(), before);
    assert!(h.drain().is_empty());
}

#[test]
fn composer_typing_and_minimal_never_use_reading_shortcuts() {
    let mut h = Harness::new();
    let a = h.drag("IMAGE");
    h.result(&a, CopyStatus::Failed("busy"));
    assert!(!h.key(KeyCode::Char('y'), KeyModifiers::NONE));
    assert!(h.runtime.controller.span().is_none());
    assert!(h.drain().is_empty());
    h.root.screen_mode = ScreenMode::Minimal;
    h.draw();
    assert!(h.runtime.frames.is_empty());
}

#[test]
fn focused_user_selection_changes_only_dragged_cells() {
    check_focused_selection(crate::theme::ThemeId::Catppuccin);
}

#[test]
fn focused_user_selection_on_terminal_theme() {
    check_focused_selection(crate::theme::ThemeId::Terminal);
}

fn check_focused_selection(theme: crate::theme::ThemeId) {
    let mut h = Harness::new();
    h.root.theme = theme;
    h.root.apply(&PresentationEvent::new(
        8,
        kind::USER_MESSAGE,
        json!({"content":"root start USERWORD"}),
    ));
    h.draw();
    let click = h.find("root start");
    h.mouse(MouseEventKind::Down(MouseButton::Left), click);
    h.mouse(MouseEventKind::Up(MouseButton::Left), click);
    h.draw();
    let focus = h.root.presentation.selected_id().unwrap();
    let p = h.find("USERWORD");
    let cells = |h: &Harness| {
        std::array::from_fn::<_, 8, _>(|i| {
            h.term.backend().inner.buffer()[(p.x + i as u16, p.y)].clone()
        })
    };
    let before = cells(&h);
    let reversed = theme == crate::theme::ThemeId::Terminal
        || matches!(
            crate::theme::color_support(),
            crate::theme::ColorSupport::Mono | crate::theme::ColorSupport::Ansi16
        );
    assert!(
        before
            .iter()
            .all(|c| c.modifier.contains(Modifier::REVERSED) == reversed)
    );
    let mut selected = before.clone();
    for cell in &mut selected[1..5] {
        cell.modifier.insert(if reversed {
            Modifier::UNDERLINED
        } else {
            Modifier::REVERSED
        });
    }
    let start = h.find("SERW");
    let end = Position::new(start.x + 3, start.y);
    h.mouse(MouseEventKind::Down(MouseButton::Left), start);
    h.draw();
    h.mouse(MouseEventKind::Drag(MouseButton::Left), end);
    h.draw();
    let dragging = cells(&h);
    assert!(h.drain().is_empty());
    h.mouse(MouseEventKind::Up(MouseButton::Left), end);
    assert_eq!(h.action("selection-copy").text.as_deref(), Some("SERW"));
    h.draw();
    let held = cells(&h);
    assert!(h.key(KeyCode::Esc, KeyModifiers::NONE));
    h.draw();
    assert_eq!(cells(&h), before);
    assert_eq!(h.root.presentation.selected_id(), Some(focus));
    assert!(h.drain().is_empty());
    assert_eq!(dragging, selected);
    assert_eq!(held, selected);
}

#[test]
fn navigation_removes_word_highlight_copy_and_quote_together() {
    let mut h = Harness::new();
    for (seq, kind, text) in [
        (8, kind::USER_MESSAGE, "first"),
        (9, kind::ASSISTANT_MESSAGE, "alpha beta"),
        (10, kind::USER_MESSAGE, "next"),
        (11, kind::ASSISTANT_MESSAGE, "gamma delta"),
    ] {
        h.root
            .apply(&PresentationEvent::new(seq, kind, json!({"content":text})));
    }
    h.draw();
    let p = h.find("alpha");
    for _ in 0..2 {
        h.mouse(MouseEventKind::Down(MouseButton::Left), p);
        h.mouse(MouseEventKind::Up(MouseButton::Left), p);
        h.draw();
    }
    assert_eq!(h.action("selection-copy").text.as_deref(), Some("alpha"));
    let excerpt = h.runtime.controller.excerpt().unwrap();
    assert_eq!(&*excerpt.text, "alpha");
    assert_eq!(excerpt.source.as_ref().unwrap().seq, 9);
    assert!(
        h.term.backend().inner.buffer()[p]
            .modifier
            .contains(Modifier::REVERSED)
    );
    let old = h.root.presentation.selected_id();
    assert!(!h.key(KeyCode::Down, KeyModifiers::NONE));
    assert!(
        h.root
            .presentation
            .handle_key(&KeyEvent::new(KeyCode::Down, KeyModifiers::NONE))
    );
    h.draw();
    assert_ne!(h.root.presentation.selected_id(), old);
    assert!(h.runtime.controller.excerpt().is_none());
    assert_ne!(h.root.presentation.copy_text().as_deref(), Some("alpha"));
    assert_ne!(h.root.presentation.quote_target(), Some("alpha"));
    assert!(
        !h.term.backend().inner.buffer()[p]
            .modifier
            .contains(Modifier::REVERSED)
    );
}

#[test]
fn covered_clusters_never_reappear_in_highlight_or_copy() {
    let mut h = Harness::new();
    h.draw();
    let a = h.find("IMAGE_OK");
    let p = &mut h.runtime.frames[0];
    let cover = Rect::new(a.x + 2, a.y, 3, 1);
    exclude(&mut p.layout, p.area, cover);
    p.overlays.push(cover);
    h.mouse(MouseEventKind::Down(MouseButton::Left), a);
    h.mouse(
        MouseEventKind::Up(MouseButton::Left),
        Position::new(a.x + 7, a.y),
    );
    assert_eq!(h.action("selection-copy").text.as_deref(), Some("IM\n_OK"));
    assert!(h.runtime.controller.excerpt().unwrap().source.is_none());
    let p = &h.runtime.frames[0];
    assert!(
        p.layout
            .project(h.runtime.controller.span().unwrap())
            .all(|run| !cover.contains(Position::new(
                p.area.x + run.cells.start,
                p.area.y + run.row
            )))
    );
}

#[test]
fn side_reader_hides_root_and_reopened_side_rejects_old_ticket() {
    let mut h = Harness::new();
    h.side();
    h.drag("BODY");
    assert!(h.key(KeyCode::Char('r'), KeyModifiers::ALT));
    let request = h.action("message-quote");
    h.root.side_chat.hide();
    h.side();
    h.accept(&request);
    let (m, editor, _) = h.root.side_chat.reading_parts().unwrap();
    assert!(editor.text().is_empty());
    m.presentation.open_text_viewer("side reader", "side PLAIN");
    h.draw();
    assert_eq!(h.runtime.frames.len(), 1);
    assert_eq!(h.runtime.frames[0].view.surface, Surface::Reader);
    assert!(h.runtime.frames[0].side);
}

#[test]
fn same_session_history_replay_cancels_drag_and_outstanding_quote() {
    let mut h = Harness::new();
    h.draw();
    let pos = h.find("IMAGE");
    h.mouse(MouseEventKind::Down(MouseButton::Left), pos);
    h.root.begin_history_batch_fold();
    h.root.end_history_batch_fold();
    h.draw();
    h.mouse(
        MouseEventKind::Up(MouseButton::Left),
        Position::new(pos.x + 3, pos.y),
    );
    assert!(h.drain().is_empty());
    h.drag("IMAGE");
    assert!(h.key(KeyCode::Char('r'), KeyModifiers::ALT));
    let quote = h.action("message-quote");
    h.root.begin_history_batch_fold();
    h.root.end_history_batch_fold();
    h.accept(&quote);
    assert!(h.editor.text().is_empty());
    assert!(h.editor.elements().is_empty());
}

#[test]
fn locking_parent_while_side_quote_is_pending_keeps_both_drafts_intact() {
    let mut h = Harness::new();
    h.side();
    h.drag("BODY");
    assert!(h.key(KeyCode::Char('r'), KeyModifiers::ALT));
    let quote = h.action("message-quote");
    h.root.arm_input_lock(Some("transition".into()), None);
    h.accept(&quote);
    assert!(h.editor.text().is_empty());
    assert!(
        h.root
            .side_chat
            .reading_parts()
            .unwrap()
            .1
            .text()
            .is_empty()
    );
    assert!(h.drain().is_empty());
}

#[test]
fn locked_parent_removes_side_quote_action_without_clearing_highlight() {
    let mut h = Harness::new();
    h.side();
    h.drag("BODY");
    h.root.arm_input_lock(Some("transition".into()), None);
    h.draw();
    let i = h.runtime.active().unwrap();
    assert!(!h.runtime.frames[i].can_quote);
    assert!(h.key(KeyCode::Char('r'), KeyModifiers::ALT));
    assert!(h.runtime.controller.span().is_some());
    assert!(h.drain().is_empty());
}

// Mono already reverses error badges and the focused block. Isolate the selection paint.
fn drag_highlight(h: &Harness) -> ratatui::buffer::Buffer {
    let frame = &h.runtime.frames[0];
    let mut buffer = ratatui::buffer::Buffer::empty(frame.area);
    frame.layout.highlight(
        &mut buffer,
        frame.area,
        h.runtime.controller.span().unwrap(),
    );
    buffer
}

fn model_error(width: u16, message: &str) -> Harness {
    let mut h = Harness::new();
    h.term.backend_mut().inner.resize(width, 36);
    h.root.presentation.set_display_preset(Some("verbose"));
    for (seq, kind, payload) in [
        (8, kind::TURN, json!({"turn":1,"boundary":"start"})),
        (
            9,
            kind::ASSISTANT_MESSAGE,
            json!({"content":"partial reply"}),
        ),
        (
            10,
            kind::TURN,
            json!({"turn":1,"boundary":"end","reason":{"kind":"error","error":{"message":message}}}),
        ),
    ] {
        h.root.apply(&PresentationEvent::new(seq, kind, payload));
    }
    h.draw();
    h
}

#[test]
fn model_error_message_drag() {
    for locale in [crate::i18n::Locale::Zh, crate::i18n::Locale::En] {
        let _locale = crate::i18n::LocaleOverride::new(Some(locale));
        for width in [60, 130] {
            let mut h = model_error(width, "boom failure");
            let copy = h.drag("boom failure");
            h.result(&copy, CopyStatus::Clipboard);
            assert!(h.key(KeyCode::Char('r'), KeyModifiers::ALT));
            h.assert_quote("", "boom failure", "");
            assert!(h.drain().is_empty());
        }
    }
}

#[test]
fn model_error_drag_across_decoration() {
    for (locale, expected) in [
        (
            crate::i18n::Locale::En,
            "boom failure (you can type again to continue)",
        ),
        (
            crate::i18n::Locale::Zh,
            "boom failure（可直接再次输入继续）",
        ),
    ] {
        let _locale = crate::i18n::LocaleOverride::new(Some(locale));
        for width in [130, 60] {
            let mut h = model_error(width, "boom failure");
            let first = h.find("boom");
            let tree = Position::new(first.x - 2, first.y);
            let hint = h.find("Ctrl+E");
            let (a, b) = if width == 130 {
                (tree, hint)
            } else {
                (hint, tree)
            };
            h.mouse(MouseEventKind::Down(MouseButton::Left), a);
            h.draw();
            h.mouse(MouseEventKind::Drag(MouseButton::Left), b);
            h.draw();
            assert!(h.drain().is_empty());
            let paint = drag_highlight(&h);
            h.mouse(MouseEventKind::Up(MouseButton::Left), b);
            let copy = h.action("selection-copy");
            assert_eq!(copy.text.as_deref(), Some(expected));
            for x in tree.x..=hint.x {
                assert_eq!(
                    paint[(x, first.y)].modifier.contains(Modifier::REVERSED),
                    (first.x..first.x + expected.width() as u16).contains(&x),
                    "{locale:?} {width} column {x}"
                );
            }
            h.result(&copy, CopyStatus::Clipboard);
            assert!(h.key(KeyCode::Char('r'), KeyModifiers::ALT));
            h.assert_quote("", expected, "");
            assert!(h.drain().is_empty());
        }
    }
}

#[test]
fn model_error_hint_drag_does_not_copy() {
    let mut h = model_error(130, "boom failure");
    let a = h.find("Ctrl+E");
    let b = Position::new(a.x + 5, a.y);
    h.mouse(MouseEventKind::Down(MouseButton::Left), a);
    h.mouse(MouseEventKind::Drag(MouseButton::Left), b);
    h.mouse(MouseEventKind::Up(MouseButton::Left), b);
    assert!(h.drain().is_empty());
    assert!(h.editor.text().is_empty());
}

#[test]
fn model_error_wrap_keeps_indent_and_punctuation() {
    let message = "  └ boom!\n    中e\u{301}，123456789012345678901234567890123456789012345678901234567890END.";
    let mut h = model_error(60, message);
    let a = h.find("END.");
    let b = h.find("  └ boom!");
    assert!(a.y > b.y + 1);
    let a = Position::new(a.x + 3, a.y);
    h.mouse(MouseEventKind::Down(MouseButton::Left), a);
    h.mouse(MouseEventKind::Drag(MouseButton::Left), b);
    h.draw();
    assert!(drag_highlight(&h)[b].modifier.contains(Modifier::REVERSED));
    h.mouse(MouseEventKind::Up(MouseButton::Left), b);
    let copy = h.action("selection-copy");
    assert_eq!(copy.text.as_deref(), Some(message));
    h.result(&copy, CopyStatus::Clipboard);
    assert!(h.key(KeyCode::Char('r'), KeyModifiers::ALT));
    h.assert_quote("", message, "");
    assert!(h.drain().is_empty());
}

fn failed_tool(width: u16) -> Harness {
    let mut h = Harness::new();
    h.root = TimelineModel::new();
    h.root.screen_mode = ScreenMode::Fullscreen;
    h.root.session_id = Some("session-tools-335".into());
    h.root.generation = Some(0);
    h.term.backend_mut().inner.resize(width, 36);
    h.root.presentation.set_display_preset(Some("default"));
    let args = r#"{"command":"printf TOOLCOMMAND"}"#;
    let content = json!([{"type":"text","text":"权限不足，请重试"}]);
    for (seq, kind, payload) in [
        (2, kind::TURN, json!({"turn":1,"boundary":"start"})),
        (3, kind::STEP, json!({"turn":1,"step":1,"boundary":"start"})),
        (
            5,
            kind::USER_MESSAGE,
            json!({"content":"USER tools start USERWORD 检查配置文件\nPROMPT0\nPROMPT1\nPROMPT2\nPROMPT3\nPROMPT4\nPROMPT5\nPROMPT6\nPROMPT7\nPROMPT8\nPROMPT9"}),
        ),
        (
            6,
            kind::ASSISTANT_MESSAGE,
            json!({"content":"Selected 配置文件"}),
        ),
        (
            7,
            kind::TOOL_CALL,
            json!({"turn":1,"step":1,"name":"bash","callId":"call-bash","arguments":args,"view":{"card":"generic","title":"bash","kind":"other","rawInput":args}}),
        ),
        (
            8,
            kind::TOOL_RESULT,
            json!({"turn":1,"step":1,"name":"bash","callId":"call-bash","arguments":args,"error":true,"isError":true,"rawContent":content,"rawMeta":{"exitCode":13},"view":{"card":"generic","title":"bash","rawInput":{"command":"printf TOOLCOMMAND"},"content":content}}),
        ),
        (
            9,
            kind::TOOL_CALL,
            json!({"turn":1,"step":1,"name":"apply_patch","callId":"call-apply_patch","arguments":"{\"input\":\"*** Begin Patch\\n*** Update File: selection335.txt\\n@@\\n-OLDLINE\\n+NEWLINE\\n*** End Patch\"}"}),
        ),
        (
            10,
            kind::TOOL_RESULT,
            json!({"turn":1,"step":1,"name":"apply_patch","callId":"call-apply_patch","isError":false,"rawMeta":{"diffs":[{"path":"selection335.txt","oldText":"OLDLINE\n","newText":"NEWLINE\n"}]},"rawContent":[{"type":"text","text":"Success. Updated the following files:\nM selection335.txt"}]}),
        ),
        (11, kind::STEP, json!({"turn":1,"step":1,"boundary":"end"})),
        (
            12,
            kind::TURN,
            json!({"turn":1,"boundary":"end","reason":{"kind":"completed"}}),
        ),
    ] {
        h.root.apply(&PresentationEvent::new(seq, kind, payload));
    }
    h.root.presentation.move_selection(isize::MIN);
    h.root.presentation.set_selected_fold(false);
    h.draw();
    h
}

#[test]
fn cross_tool_heading_forward() {
    cross_tool_heading_copy_and_quote(false);
}

#[test]
fn cross_tool_heading_reverse() {
    cross_tool_heading_copy_and_quote(true);
}

fn cross_tool_heading_copy_and_quote(reverse: bool) {
    let _locale = crate::i18n::LocaleOverride::new(Some(crate::i18n::Locale::En));
    for width in [130, 44] {
        let mut h = failed_tool(width);
        let a = h.find("Selected");
        let title = h.find("bash");
        let mut b = h.find("权");
        b.x += 7;
        let a = Position::new(a.x + 9, a.y);
        if width == 130 {
            assert_eq!(a, Position::new(10, 14));
            assert_eq!(b, Position::new(12, 17));
            assert_eq!(title.y, 16);
            assert_eq!(h.find("Patch").y, 19);
        }
        let focus = h.root.presentation.selected_id();
        let (start, end) = if reverse { (b, a) } else { (a, b) };
        h.mouse(MouseEventKind::Down(MouseButton::Left), start);
        h.draw();
        h.mouse(MouseEventKind::Drag(MouseButton::Left), end);
        h.draw();
        assert!(h.drain().is_empty());
        let paint = drag_highlight(&h);
        assert!(paint[a].modifier.contains(Modifier::REVERSED));
        assert!(paint[b].modifier.contains(Modifier::REVERSED));
        assert!((0..width - 2).all(|x| !paint[(x, title.y)].modifier.contains(Modifier::REVERSED)));
        h.mouse(MouseEventKind::Up(MouseButton::Left), end);
        let copy = h.action("selection-copy");
        assert_eq!(copy.text.as_deref(), Some("配置文件\n权限不足"));
        assert_eq!(h.root.presentation.selected_id(), focus);
        h.result(&copy, CopyStatus::Clipboard);
        if reverse {
            assert!(h.key(KeyCode::Char('r'), KeyModifiers::ALT));
        } else {
            let p = h.find_in("Alt+R", h.runtime.frames.last().unwrap().area);
            h.mouse(MouseEventKind::Down(MouseButton::Left), p);
            h.mouse(MouseEventKind::Up(MouseButton::Left), p);
        }
        h.assert_quote("", "配置文件\n权限不足", "");
        assert!(h.drain().is_empty());
    }
}

#[test]
fn cross_tool_heading_patch_diff_omits_only_layout_space() {
    let _locale = crate::i18n::LocaleOverride::new(Some(crate::i18n::Locale::En));
    for reverse in [false, true] {
        let mut h = failed_tool(130);
        let patch = h.find("Patch");
        for p in [Position::new(1, patch.y), Position::new(12, patch.y + 2)] {
            h.mouse(MouseEventKind::Down(MouseButton::Left), p);
            h.mouse(MouseEventKind::Up(MouseButton::Left), p);
            h.draw();
        }
        let a = h.find("- OLDLINE");
        let end = h.find("+ NEWLINE");
        let b = Position::new(end.x + 8, end.y);
        let (start, end) = if reverse { (b, a) } else { (a, b) };
        h.mouse(MouseEventKind::Down(MouseButton::Left), start);
        h.mouse(MouseEventKind::Drag(MouseButton::Left), end);
        h.draw();
        h.mouse(MouseEventKind::Up(MouseButton::Left), end);
        assert_eq!(
            h.action("selection-copy").text.as_deref(),
            Some("-OLDLINE\n+NEWLINE")
        );
        let frame = drag_highlight(&h);
        assert!(frame[a].modifier.contains(Modifier::REVERSED));
        assert!(!frame[(a.x + 1, a.y)].modifier.contains(Modifier::REVERSED));
    }
}

#[test]
fn cross_tool_heading_click_double_click_drag_and_return() {
    let _locale = crate::i18n::LocaleOverride::new(Some(crate::i18n::Locale::En));
    let mut h = failed_tool(130);
    let title = h.find("bash");
    let last = Position::new(12, 17);
    let original = h.root.presentation.selected_id();
    for end in [title, last] {
        h.mouse(MouseEventKind::Down(MouseButton::Left), title);
        h.mouse(MouseEventKind::Drag(MouseButton::Left), last);
        if end == title {
            h.mouse(MouseEventKind::Drag(MouseButton::Left), title);
        }
        h.mouse(MouseEventKind::Up(MouseButton::Left), end);
        assert_eq!(h.root.presentation.selected_id(), original);
        assert!(h.root.presentation.viewer().is_none());
        if end == title {
            assert!(h.drain().is_empty());
        } else {
            assert_eq!(h.action("selection-copy").text.as_deref(), Some("权限不足"));
            assert!(h.key(KeyCode::Esc, KeyModifiers::NONE));
        }
        h.draw();
    }
    for double in [false, true] {
        h.mouse(MouseEventKind::Down(MouseButton::Left), title);
        assert!(h.root.presentation.viewer().is_none());
        h.mouse(MouseEventKind::Up(MouseButton::Left), title);
        assert_ne!(h.root.presentation.selected_id(), original);
        assert_eq!(h.root.presentation.viewer().is_some(), double);
        h.draw();
    }
}

#[test]
fn markdown_code_drag_keeps_indent_in_copy_highlight_and_quote() {
    let body = "prefix START e\u{301}\n\nrepeat HERE\n\nrepeat HERE\n\n```txt\n  indented 中e\u{301}  1234567890123456789012345678901234567890\n\n    LASTLINE\n```\n\n\nAFTER end";
    for reader in [false, true] {
        for reverse in [false, true] {
            let mut h = Harness::new();
            h.term
                .backend_mut()
                .inner
                .resize(if reverse { 36 } else { 160 }, 36);
            if reader {
                h.root.presentation.open_markdown_viewer("code", body);
            } else {
                h.root.apply(&PresentationEvent::new(
                    8,
                    kind::ASSISTANT_MESSAGE,
                    json!({"content":body}),
                ));
            }
            h.draw();
            let mut a = h.find("START");
            let last = h.find("LASTLINE");
            let mut b = h.find("AFTER");
            let indent = Position::new(h.find("prefix START").x, last.y);
            assert_eq!(last.x, indent.x + 4);
            assert_eq!(h.find("indented").x, indent.x + 2);
            b.x += 4;
            if reverse {
                std::mem::swap(&mut a, &mut b);
            }
            h.mouse(MouseEventKind::Down(MouseButton::Left), a);
            h.draw();
            h.mouse(MouseEventKind::Drag(MouseButton::Left), b);
            h.draw();
            for x in indent.x..indent.x + 4 {
                assert!(
                    h.term.backend().inner.buffer()[(x, indent.y)]
                        .modifier
                        .contains(Modifier::REVERSED)
                );
            }
            h.mouse(MouseEventKind::Up(MouseButton::Left), b);
            let copy = h.action("selection-copy");
            let raw = &body["prefix ".len()..body.len() - " end".len()];
            assert_eq!(
                copy.text.as_deref(),
                Some(raw),
                "reader={reader}, reverse={reverse}"
            );
            h.draw();
            assert!(h.key(KeyCode::Char('r'), KeyModifiers::ALT));
            if !reader {
                let request = h.action("message-quote");
                assert_eq!(request.text.as_deref(), Some(raw));
                assert_eq!(
                    request.values.as_ref().unwrap()["startByte"],
                    "prefix ".len()
                );
                assert_eq!(
                    request.values.as_ref().unwrap()["endByte"],
                    body.len() - " end".len()
                );
                h.accept(&request);
            }
            h.assert_quote("", &copy.text.unwrap(), "");
        }
    }
}

#[test]
fn reader_detail_drag_includes_notices_and_values_without_labels() {
    let _locale = crate::i18n::LocaleOverride::new(Some(crate::i18n::Locale::En));
    let mut h = Harness::new();
    h.root.apply(&PresentationEvent::new(
        8,
        kind::TOOL_CALL,
        json!({"name":"bash","callId":"failed","arguments":"{\"flag\":true}"}),
    ));
    h.root.apply(&PresentationEvent::new(
        9,
        kind::TOOL_RESULT,
        json!({"name":"bash","callId":"failed","isError":true,"rawMeta":{"truncated":true},
            "view":{"card":"terminal","cwd":"/work","output":"denied"}}),
    ));
    h.root.presentation.jump_end();
    h.root.presentation.open_viewer();
    h.draw();
    let a = h.find("/work");
    let mut b = h.find("true}");
    b.x += 4;
    h.mouse(MouseEventKind::Down(MouseButton::Left), a);
    h.mouse(MouseEventKind::Drag(MouseButton::Left), b);
    h.draw();
    h.mouse(MouseEventKind::Up(MouseButton::Left), b);
    let copy = h.action("selection-copy");
    assert_eq!(
        copy.text.as_deref(),
        Some("/work\nerror result\nresult truncated\ndenied\n{\"flag\":true}")
    );
    for word in ["error result", "result truncated"] {
        assert!(
            drag_highlight(&h)[h.find(word)]
                .modifier
                .contains(Modifier::REVERSED)
        );
    }
    assert!(h.key(KeyCode::Char('r'), KeyModifiers::ALT));
    h.assert_quote("", &copy.text.unwrap(), "");
}

#[test]
fn patch_card_long_first_word() {
    patch_long_first_word(false);
}

#[test]
fn patch_reader_long_first_word() {
    patch_long_first_word(true);
}

fn patch_long_first_word(reader: bool) {
    let _locale = crate::i18n::LocaleOverride::new(Some(crate::i18n::Locale::En));
    let old = concat!("OLDabcdefghijklmnopqrstu", "vwxyz01234567890123456789");
    let new = concat!("  NEWabcdefghijklmnopqrstu", "vwxyz01234567890123456789 tail");
    for (reverse, drag) in [(false, true), (true, true), (true, false)] {
        let mut h = Harness::new();
        h.term.backend_mut().inner.resize(44, 36);
        h.root.apply(&PresentationEvent::new(
            8,
            kind::TOOL_CALL,
            json!({"name":"apply_patch","callId":"p","view":{"patchPlan":[]}}),
        ));
        h.root.apply(&PresentationEvent::new(
            9,
            kind::TOOL_RESULT,
            json!({"name":"apply_patch","callId":"p","isError":false,
            "rawContent":"Success. Updated the following files:\nM a.rs",
            "rawMeta":{"diffs":[{"path":"a.rs","oldText":old,"newText":new}]},
            "view":{"card":"diff","patchResult":true}}),
        ));
        h.root.presentation.jump_end();
        h.root.presentation.set_selected_fold(false);
        if reader {
            h.root.presentation.open_viewer();
        }
        h.draw();
        if !reader {
            let file = h.find("a.rs");
            h.mouse(MouseEventKind::Down(MouseButton::Left), file);
            h.mouse(MouseEventKind::Up(MouseButton::Left), file);
            h.draw();
        }
        let first = h.find("OLD");
        let sign = Position::new(first.x, first.y - 1);
        assert_eq!(h.term.backend().inner.buffer()[sign].symbol(), "-");
        let tail = h.find("tail");
        let last = Position::new(tail.x + 3, tail.y);
        let (a, b) = if reverse { (last, sign) } else { (sign, last) };
        h.mouse(MouseEventKind::Down(MouseButton::Left), a);
        if drag {
            h.mouse(MouseEventKind::Drag(MouseButton::Left), b);
            h.draw();
        }
        h.mouse(MouseEventKind::Up(MouseButton::Left), b);
        let copy = h.action("selection-copy");
        let paint = drag_highlight(&h);
        for cell in [sign, first, last] {
            assert!(paint[cell].modifier.contains(Modifier::REVERSED));
        }
        assert!(
            !paint[(sign.x + 1, sign.y)]
                .modifier
                .contains(Modifier::REVERSED)
        );
        assert_eq!(
            copy.text.as_deref(),
            Some(format!("-{old}\n+{new}").as_str())
        );
        h.draw();
        assert!(h.key(KeyCode::Char('r'), KeyModifiers::ALT));
        h.assert_quote("", &copy.text.unwrap(), "");
    }
}

#[test]
fn reader_quote_button_returns_to_typing_without_replacing_draft() {
    let _locale = crate::i18n::LocaleOverride::new(Some(crate::i18n::Locale::Zh));
    let mut h = Harness::new();
    h.editor.set_text("LR");
    h.editor.set_cursor(1);
    h.root.presentation.set_focus(FullscreenFocus::Timeline);
    h.root
        .presentation
        .open_text_viewer("reader", "left done right");
    h.drag("done");
    let p = h.find_in("Alt+R", h.runtime.frames.last().unwrap().area);
    h.mouse(MouseEventKind::Down(MouseButton::Left), p);
    h.mouse(MouseEventKind::Up(MouseButton::Left), p);
    assert!(h.root.presentation.viewer().is_none());
    assert_eq!(h.root.fullscreen_focus(), FullscreenFocus::Composer);
    h.draw();
    h.find("[引用 done]");
    h.live_key(KeyCode::Char('x'), KeyModifiers::NONE);
    assert!(h.drain().is_empty());
    let action = crate::tui::composer_submit_action(&mut h.editor, &mut h.root).unwrap();
    assert_eq!(action.text.as_deref(), Some("L\n\n> done\n\nxR"));
}

#[test]
fn fenced_quotes_use_the_original_message_and_survive_draft_recovery() {
    let fenced = "```ts\n  let 雪 = 1;  \n\n    next()\n```\n";
    let body = format!("  first\n\n{fenced}\n\nlast\n");
    for reader in [false, true] {
        let mut h = Harness::new();
        h.term.backend_mut().inner.resize(36, 30);
        h.editor.set_text("LR");
        h.editor.set_cursor(1);
        h.root.apply(&PresentationEvent::new(
            8,
            kind::ASSISTANT_MESSAGE,
            json!({"content":body}),
        ));
        h.root.presentation.jump_end();
        h.root.presentation.set_focus(FullscreenFocus::Timeline);
        h.draw();
        assert_eq!(
            h.root.presentation.copy_text().as_deref(),
            Some(body.as_str())
        );
        let expected = if reader {
            h.root.presentation.open_viewer();
            h.draw();
            h.live_key(KeyCode::Down, KeyModifiers::NONE);
            h.draw();
            // y copies runnable code, Alt+R quotes its original Markdown.
            assert_eq!(
                h.root.presentation.selected_reader_block_text().as_deref(),
                Some("  let 雪 = 1;  \n\n    next()\n")
            );
            fenced
        } else {
            &body
        };
        h.live_key(KeyCode::Char('r'), KeyModifiers::ALT);
        h.assert_quote("L", expected, "R");
        h.draw();
        h.find(if reader { "```ts" } else { "first" });
        let outgoing = format!(
            "L\n\n> {}\n\nR",
            expected.strip_suffix('\n').unwrap().replace('\n', "\n> ")
        );
        for _ in 0..2 {
            let action = crate::tui::composer_submit_action(&mut h.editor, &mut h.root).unwrap();
            assert_eq!(action.text.as_deref(), Some(outgoing.as_str()));
            h.root.resolve_text_submission(
                &json!({"submissionId":action.submission_id, "acceptance":"not-accepted"}),
            );
            assert!(h.root.consume_text_submit_restore(&mut h.editor));
            h.assert_quote("L", expected, "R");
        }
    }
}

#[test]
fn reader_keyboard_quote_takes_selected_paragraph_and_returns_to_typing() {
    let mut h = Harness::new();
    h.root.apply(&PresentationEvent::new(
        8,
        kind::ASSISTANT_MESSAGE,
        json!({"content":"before\n\nsecond\n\nafter"}),
    ));
    h.root.presentation.jump_end();
    h.root.presentation.set_focus(FullscreenFocus::Timeline);
    h.root.presentation.open_viewer();
    h.draw();
    h.live_key(KeyCode::Down, KeyModifiers::NONE);
    h.draw();
    assert_eq!(
        h.root.presentation.selected_reader_block_text().as_deref(),
        Some("second\n")
    );
    h.live_key(KeyCode::Char('r'), KeyModifiers::ALT);
    assert!(h.root.presentation.viewer().is_none());
    assert_eq!(h.root.fullscreen_focus(), FullscreenFocus::Composer);
    h.draw();
    h.live_key(KeyCode::Char('x'), KeyModifiers::NONE);
    h.assert_quote("", "second\n", "x");
    assert!(h.drain().is_empty());
}

#[test]
fn timeline_quote_uses_bash_output_without_arguments_or_previous_message() {
    let mut h = failed_tool(130);
    h.root.presentation.set_focus(FullscreenFocus::Timeline);
    h.root.presentation.move_selection(1);
    h.root.presentation.move_selection(1);
    h.draw();
    h.live_key(KeyCode::Char('r'), KeyModifiers::ALT);
    h.assert_quote("", "权限不足，请重试", "");
    assert_eq!(h.root.fullscreen_focus(), FullscreenFocus::Composer);
    assert!(h.drain().is_empty());
}

#[test]
fn invalidated_quote_does_not_capture_the_new_focused_block() {
    let mut h = Harness::new();
    h.root.presentation.jump_end();
    h.root.presentation.set_focus(FullscreenFocus::Timeline);
    h.drag("IMAGE");
    h.root.begin_history_batch_fold();
    h.root.end_history_batch_fold();
    h.draw();
    assert!(h.key(KeyCode::Char('r'), KeyModifiers::ALT));
    assert!(h.editor.text().is_empty());
    assert!(h.drain().is_empty());
}

#[test]
fn reader_quote_rejection_keeps_the_same_reader_and_draft() {
    let mut h = Harness::new();
    h.root.presentation.jump_end();
    h.root.presentation.set_focus(FullscreenFocus::Timeline);
    h.root.presentation.open_viewer();
    h.editor.set_text("orig");
    h.drag("IMAGE");
    assert!(h.key(KeyCode::Char('r'), KeyModifiers::ALT));
    let request = h.action("message-quote");
    h.quote_result(&request, Err("session expired"));
    h.accept(&request);
    assert!(h.root.presentation.viewer().is_some());
    assert_eq!(h.root.fullscreen_focus(), FullscreenFocus::Timeline);
    assert_eq!(h.editor.text(), "orig");
}

#[test]
fn quote_receipt_rechecks_message_before_the_next_paint() {
    let mut h = Harness::new();
    h.root.apply(&PresentationEvent::new(
        8,
        kind::USER_MESSAGE,
        json!({"content":"original","raw":{"content":"original"}}),
    ));
    h.root.presentation.set_focus(FullscreenFocus::Timeline);
    h.drag("original");
    assert!(h.key(KeyCode::Char('r'), KeyModifiers::ALT));
    let request = h.action("message-quote");
    assert!(h.root.presentation.apply_user_update(8, "replacement"));
    h.accept(&request);
    assert!(h.editor.text().is_empty());
    assert_eq!(h.root.fullscreen_focus(), FullscreenFocus::Timeline);
}

#[test]
fn keyboard_quote_uses_the_focused_thinking_or_failure_body() {
    let _locale = crate::i18n::LocaleOverride::new(Some(crate::i18n::Locale::En));
    let mut thinking = Harness::new();
    thinking
        .root
        .presentation
        .set_display_preset(Some("verbose"));
    thinking.root.apply(&PresentationEvent::new(
        8,
        kind::ASSISTANT_MESSAGE,
        json!({"thinking":"check approval"}),
    ));
    for (mut h, body) in [
        (thinking, "check approval"),
        (
            model_error(130, "boom failure"),
            "boom failure (you can type again to continue)",
        ),
    ] {
        h.root.presentation.jump_end();
        h.root.presentation.set_focus(FullscreenFocus::Timeline);
        h.draw();
        h.live_key(KeyCode::Char('r'), KeyModifiers::ALT);
        h.assert_quote("", body, "");
        assert!(h.drain().is_empty());
    }
}

mod release_bar;

#[test]
fn selection_takes_over_local_hints_but_keeps_reader_copy_all() {
    let _locale = crate::i18n::LocaleOverride::new(Some(crate::i18n::Locale::Zh));
    let mut h = Harness::new();
    h.root.presentation.jump_end();
    h.root.presentation.set_focus(FullscreenFocus::Timeline);
    let footer = |h: &Harness| h.root.bottom_bar_lines(150, true)[0].to_string();
    assert!(footer(&h).contains("Alt+R"));
    h.drag("IMAGE");
    assert!(!footer(&h).contains("Alt+R"));
    h.live_key(KeyCode::Esc, KeyModifiers::NONE);
    h.root.presentation.open_viewer();
    h.draw();
    let header = |h: &mut Harness| {
        h.root
            .reader_lines(150, 30)
            .iter()
            .map(ToString::to_string)
            .collect::<String>()
    };
    assert!(header(&mut h).contains("引用本段"));
    h.drag("IMAGE");
    let selected = header(&mut h);
    assert!(!selected.contains("引用本段") && !selected.contains("复制本段"));
    assert!(selected.contains("复制全文"));
    h.live_key(KeyCode::Esc, KeyModifiers::NONE);
    h.draw();
    assert!(header(&mut h).contains("复制本段"));
}

#[test]
fn select_without_copy_preserves_explicit_copy() {
    for double in [false, true] {
        let mut h = Harness::new();
        h.root.presentation.set_focus(FullscreenFocus::Timeline);
        h.root.display_items.insert("copyOnSelect".into(), false);
        h.draw();
        let a = h.find("IMAGE");
        if double {
            for _ in 0..2 {
                h.mouse(MouseEventKind::Down(MouseButton::Left), a);
                h.mouse(MouseEventKind::Up(MouseButton::Left), a);
                h.draw();
            }
        } else {
            let b = Position::new(a.x + 4, a.y);
            h.mouse(MouseEventKind::Down(MouseButton::Left), a);
            h.mouse(MouseEventKind::Drag(MouseButton::Left), b);
            h.mouse(MouseEventKind::Up(MouseButton::Left), b);
            h.draw();
        }
        assert!(h.drain().is_empty());
        assert!(h.runtime.controller.span().is_some());
        assert!(h.key(KeyCode::Char('y'), KeyModifiers::NONE));
        assert!(h.action("selection-copy").text.unwrap().contains("IMAGE"));
    }
}

#[test]
fn parent_copy_setting_protects_side_and_member_selections() {
    for member in [false, true] {
        let mut h = Harness::new();
        h.side();
        if member {
            h.member(true, true);
        }
        h.root.display_items.insert("copyOnSelect".into(), false);
        h.draw();
        let a = h.find_in(
            if member { "CHILD" } else { "BODY" },
            h.runtime.frames.last().unwrap().area,
        );
        let b = Position::new(a.x + 3, a.y);
        h.mouse(MouseEventKind::Down(MouseButton::Left), a);
        h.mouse(MouseEventKind::Drag(MouseButton::Left), b);
        h.mouse(MouseEventKind::Up(MouseButton::Left), b);
        assert!(h.runtime.controller.span().is_some());
        assert!(h.drain().is_empty());
    }
}

#[test]
fn original_newlines_joined_by_markdown_are_distinct_from_display_wraps() {
    let text =
        "start 同一段的第一行\nnext line has a very long word abcdefghijklmnopqrstuvwxyz\nlast end";
    let expected = &text["start ".len()..text.len() - " end".len()];
    for width in [36, 120] {
        for reader in [false, true] {
            let mut h = Harness::new();
            h.term.backend_mut().inner.resize(width, 28);
            h.root.apply(&PresentationEvent::new(
                8,
                kind::ASSISTANT_MESSAGE,
                json!({"content":text}),
            ));
            h.root.presentation.jump_end();
            if reader {
                h.root.presentation.open_viewer();
            }
            h.draw();
            let area = h.runtime.frames.last().unwrap().area;
            let start = h.find_in("同一", area);
            let mut end = h.find_in("last", area);
            end.x += 3;
            h.drag_between(start, end, false, expected);
            assert!(h.key(KeyCode::Char('r'), KeyModifiers::ALT));
            let request = h.action("message-quote");
            assert_eq!(request.text.as_deref(), Some(expected));
            h.accept(&request);
            h.assert_quote("", expected, "");
        }
    }
}
