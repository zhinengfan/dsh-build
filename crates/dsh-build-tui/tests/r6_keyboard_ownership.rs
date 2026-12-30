use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use dsh_build_tui::SharedState;
use dsh_build_tui::dto::{PresentationEvent, kind};
use dsh_build_tui::tui::{TimelineModel, composer_submit_action, handle_key};
use serde_json::json;
use xai_ratatui_textarea::TextArea;

fn control(kind_name: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(u32::MAX, kind_name, payload).with_control(true)
}

fn key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
    KeyEvent::new(code, modifiers)
}

fn team_snapshot(revision: u64, job_ids: &[&str], members: serde_json::Value) -> PresentationEvent {
    control(
        kind::WORK_SURFACE_SNAPSHOT,
        json!({
            "sessionId":"parent","generation":1,"revision":revision,"initial":false,
            "jobs":job_ids.iter().map(|id|json!({"id":id,"kind":"bash","label":id,"status":"running","origin":"tool","owner":"parent","scope":"current"})).collect::<Vec<_>>(),
            "subagents":members,"team":{"available":true,"enabled":true,"saving":false,"tasks":[]}
        }),
    )
}

fn open_team(model: &mut TimelineModel) {
    model.apply(&control(kind::TASKS_PANE_OPEN, json!({})));
    assert!(model.modal_overlay_open());
}

fn team_key(
    model: &mut TimelineModel,
    editor: &mut TextArea,
    shared: &SharedState,
    code: KeyCode,
    modifiers: KeyModifiers,
) {
    handle_key(&key(code, modifiers), shared, editor, model);
}

fn team_job_tab(model: &mut TimelineModel, editor: &mut TextArea, shared: &SharedState) {
    for _ in 0..2 {
        team_key(model, editor, shared, KeyCode::Tab, KeyModifiers::NONE);
    }
}

#[test]
fn global_toggles_hand_focus_without_closing_peer_surfaces() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&PresentationEvent::new(1, kind::TURN, json!({ "turn": 1 })));
    model.apply(&PresentationEvent::new(
        2,
        kind::TODO_WRITE,
        json!({ "todos": [{ "content": "work", "status": "pending" }] }),
    ));
    // Stage 4: the queue entry chords are retired, so the explicit `/queue`
    // command (model.open_queue) is the only handoff into the same surface.
    model.apply(&control(
        kind::SUBMISSION_QUEUE,
        json!({ "items": [
            {"id": "q1", "kind": "prompt", "state": "queued", "summary": "queued",
             "cancellable": true, "steerable": false}
        ]}),
    ));

    model.open_queue();
    assert!(model.queue_open());
    assert!(model.queue_has_keyboard());
    model.open_todo_panel();
    assert!(model.todo_panel_open() && model.todo_focused());
    assert!(model.queue_open(), "the peer queue stays visible");
    assert!(!model.queue_has_keyboard(), "only one face owns keys");

    // The retired Ctrl+G cannot take focus from Todo or open another surface.
    handle_key(
        &key(KeyCode::Char('g'), KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(model.todo_panel_open() && model.todo_focused());
    assert!(model.queue_open() && !model.queue_has_keyboard());

    // Re-entering the queue is another focus-only handoff.
    model.open_queue();
    assert!(model.queue_has_keyboard());
    assert!(model.todo_panel_open() && !model.todo_focused());

    // Typing with a focused queue never leaks into the composer.
    handle_key(
        &key(KeyCode::Char('z'), KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(
        textarea.text(),
        "",
        "composer text does not receive pane keys"
    );

    model.presentation_mut().todo_mut().close();
    assert!(!model.todo_panel_open());
    assert!(model.queue_open());
}

#[test]
fn todo_never_auto_opens_and_explicit_open_owns_the_keyboard() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&PresentationEvent::new(1, kind::TURN, json!({ "turn": 1 })));
    model.apply(&PresentationEvent::new(
        2,
        kind::TODO_WRITE,
        json!({ "todos": [{ "content": "one", "status": "pending" }] }),
    ));
    // （照抄 Grok todo_pane.rs:257-260）：todo_write 永不自动弹出
    // 面板 —— 数据落地、可见性不变。
    assert!(!model.todo_panel_open());
    assert!(!model.todo_focused());
    handle_key(
        &key(KeyCode::Char('h'), KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(textarea.text(), "h", "closed panel must not swallow keys");
    // Ctrl+T 打开 + 聚焦（Grok OverlayState::toggle 开态语义）。
    model.open_todo_panel();
    assert!(model.todo_panel_open());
    assert!(model.todo_focused());
    handle_key(
        &key(KeyCode::Char('h'), KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(
        textarea.text(),
        "h",
        "focused panel consumes h, composer untouched"
    );
    assert!(
        model.todo_focused(),
        "h toggled completed visibility, focus kept"
    );
    // Tab 归还键盘、面板保持可见；随后 Ctrl+T 在「可见未聚焦」态直接关闭
    // 纯可见性切换，不再「先聚焦再关闭」。
    handle_key(
        &key(KeyCode::Tab, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(!model.todo_focused());
    assert!(model.todo_panel_open(), "Tab does not close the panel");
    model.presentation_mut().todo_mut().close();
    assert!(!model.todo_panel_open());
    assert!(!model.todo_focused());
    handle_key(
        &key(KeyCode::Char('!'), KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(textarea.text(), "h!");
    assert!(shared.sink.lock().unwrap().drain().is_empty());
}

#[test]
fn tab_returns_to_composer_while_panel_stays_visible() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&PresentationEvent::new(
        1,
        kind::TODO_WRITE,
        json!({ "todos": [{ "content": "one", "status": "pending" }] }),
    ));
    model.open_todo_panel();
    assert!(model.todo_focused());
    handle_key(
        &key(KeyCode::Tab, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(!model.todo_focused(), "Tab returns to the composer");
    assert!(model.todo_panel_open(), "Tab does not close the panel");
    handle_key(
        &key(KeyCode::Char('x'), KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(
        textarea.text(),
        "x",
        "composer re-owns the keyboard after Tab"
    );
}

#[test]
fn team_workbench_ctrl_c_keeps_running_turn_and_hidden_draft() {
    let shared = SharedState::new();
    let mut editor = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&PresentationEvent::new(1, kind::TURN, json!({"turn":1})));
    model.apply(&team_snapshot(1, &["job"], json!([])));
    open_team(&mut model);
    editor.set_text("hidden draft");
    team_key(
        &mut model,
        &mut editor,
        &shared,
        KeyCode::Char('c'),
        KeyModifiers::CONTROL,
    );
    assert!(shared.sink.lock().unwrap().is_empty());
    assert_eq!(editor.text(), "hidden draft");
    assert!(model.modal_overlay_open());
    assert!(model.agent_busy());
}

#[test]
fn ctrl_g_is_inert_and_ctrl_t_does_not_open_todo_in_minimal() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&control(kind::SCREEN_MODE, json!({"mode":"minimal"})));
    model.apply(&PresentationEvent::new(1, kind::TURN, json!({"turn":1})));
    model.apply(&PresentationEvent::new(
        2,
        kind::TODO_WRITE,
        json!({"todos":[{"content":"active todo","status":"pending"}]}),
    ));
    handle_key(
        &key(KeyCode::Char('g'), KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(!model.modal_overlay_open());
    model.apply(&team_snapshot(1, &[], json!([])));
    for open in [true, false] {
        handle_key(
            &key(KeyCode::Char('t'), KeyModifiers::CONTROL),
            &shared,
            &mut textarea,
            &mut model,
        );
        assert_eq!(model.modal_overlay_open(), open);
        assert!(!model.todo_panel_open() && !model.todo_focused());
        assert!(shared.sink.lock().unwrap().drain().is_empty());
    }
    handle_key(
        &key(KeyCode::Char('z'), KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(textarea.text(), "z");
}

#[test]
fn ampersands_are_sent_as_shell_syntax() {
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    textarea.set_text("!echo hi &");
    let action = composer_submit_action(&mut textarea, &mut model).unwrap();
    assert_eq!(action.r#type, "shell-execute");
    assert_eq!(action.command.as_deref(), Some("echo hi &"));
    assert_eq!(action.background, None);

    let mut quoted = TextArea::new();
    quoted.set_text("!printf '&'");
    let action = composer_submit_action(&mut quoted, &mut model).unwrap();
    assert_eq!(action.command.as_deref(), Some("printf '&'"));
    assert_eq!(action.background, None);

    let mut escaped = TextArea::new();
    escaped.set_text("!echo \\&");
    let action = composer_submit_action(&mut escaped, &mut model).unwrap();
    assert_eq!(action.command.as_deref(), Some("echo \\&"));
    assert_eq!(action.background, None);
}

#[test]
fn transcript_escape_returns_to_the_team_workbench_without_emitting_cancel() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&control(
        kind::CHAT_START,
        json!({ "sessionId": "parent", "generation": 1 }),
    ));
    model.apply(&control(
        kind::WORK_SURFACE_SNAPSHOT,
        json!({
            "sessionId": "parent", "generation": 1, "revision": 1, "initial": true,
            "jobs": [],
            "subagents": [{ "kind": "child", "id": "child", "activity": "running", "mode": "continuable" }]
        }),
    ));
    model.apply(&control(
        kind::SUBAGENT_TRANSCRIPT,
        json!({
            "parentSessionId": "parent", "childSessionId": "child", "generation": 1,
            "revision": 2, "mode": "continuable", "activity": "running", "events": []
        }),
    ));
    assert!(model.transcript_open());
    handle_key(
        &key(KeyCode::Esc, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(!model.transcript_open());
    assert!(
        model.modal_overlay_open(),
        "Esc returns to the single Team workbench"
    );
    let actions = shared.sink.lock().unwrap().drain();
    assert_eq!(actions.len(), 1, "Esc releases the host-side live lease");
    assert_eq!(actions[0].r#type, "subagent-transcript-close");
    assert_eq!(actions[0].child_session_id.as_deref(), Some("child"));
    assert_ne!(
        actions[0].r#type, "cancel",
        "Esc never cancels the parent turn"
    );
}

/// A long child transcript: one visible node per event, each row unique so the
/// rendered viewport proves which absolute rows are on screen.
fn long_transcript_events(count: usize) -> Vec<serde_json::Value> {
    (0..count)
        .map(|index| {
            json!({
                "seq": index,
                "kind": "user_message",
                "payload": { "content": format!("line-{index:03}"), "id": format!("m{index:03}") }
            })
        })
        .collect()
}

fn open_transcript(model: &mut TimelineModel, events: Vec<serde_json::Value>, revision: u64) {
    model.apply(&control(
        kind::CHAT_START,
        json!({ "sessionId": "parent", "generation": 1 }),
    ));
    model.apply(&control(
        kind::WORK_SURFACE_SNAPSHOT,
        json!({
            "sessionId": "parent", "generation": 1, "revision": 1, "initial": true,
            "jobs": [],
            "subagents": [{ "kind": "child", "id": "child", "activity": "running", "mode": "continuable" }]
        }),
    ));
    model.apply(&control(
        kind::SUBAGENT_TRANSCRIPT,
        json!({
            "parentSessionId": "parent", "childSessionId": "child", "generation": 1,
            "revision": revision, "mode": "continuable", "activity": "running",
            "events": events
        }),
    ));
    assert!(model.transcript_open());
}

fn rendered(model: &mut TimelineModel) -> Vec<String> {
    model
        .transcript_lines(80, 10)
        .iter()
        .map(|line| line.to_string())
        .collect()
}

/// Visible `line-NNN` message ordinals, in screen order.
fn visible_message_rows(model: &mut TimelineModel) -> Vec<usize> {
    rendered(model)
        .iter()
        .filter_map(|line| {
            let start = line.find("line-")? + "line-".len();
            line.get(start..start + 3)?.parse().ok()
        })
        .collect()
}

#[test]
fn transcript_arrows_and_pages_scroll_only_when_content_overflows() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    open_transcript(&mut model, long_transcript_events(40), 2);

    // Following the tail initially: the newest message is on screen.
    let tail = visible_message_rows(&mut model);
    assert!(tail.contains(&39), "tail is followed: {tail:?}");

    handle_key(
        &key(KeyCode::PageUp, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    let page_up = visible_message_rows(&mut model);
    assert_ne!(page_up, tail, "PageUp moves a long transcript");
    assert!(!page_up.contains(&39), "the tail scrolled off: {page_up:?}");
    assert!(
        page_up.iter().min() < tail.iter().min(),
        "PageUp reveals earlier rows: {page_up:?} vs {tail:?}"
    );

    handle_key(
        &key(KeyCode::Up, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    let one_up = visible_message_rows(&mut model);
    assert!(!one_up.contains(&39));
    assert!(
        one_up.iter().min() <= page_up.iter().min(),
        "Up never moves forward: {one_up:?} vs {page_up:?}"
    );

    handle_key(
        &key(KeyCode::Down, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    let after_down = visible_message_rows(&mut model);
    assert!(
        after_down.iter().min() >= one_up.iter().min(),
        "Down never moves backward: {after_down:?} vs {one_up:?}"
    );

    // Enough PageDowns reach and then follow the tail again.
    for _ in 0..40 {
        handle_key(
            &key(KeyCode::PageDown, KeyModifiers::NONE),
            &shared,
            &mut textarea,
            &mut model,
        );
    }
    assert_eq!(
        visible_message_rows(&mut model),
        tail,
        "PageDown returns to the followed tail"
    );

    // A transcript that fits the viewport is a consumed no-op: keys must not
    // move an invisible window (the user complaint this pins).
    let mut short = TimelineModel::new();
    open_transcript(&mut short, long_transcript_events(1), 2);
    let before = rendered(&mut short);
    for code in [
        KeyCode::Up,
        KeyCode::Down,
        KeyCode::PageUp,
        KeyCode::PageDown,
    ] {
        handle_key(
            &key(code, KeyModifiers::NONE),
            &shared,
            &mut textarea,
            &mut short,
        );
        assert_eq!(rendered(&mut short), before, "no scroll when content fits");
    }
}

#[test]
fn transcript_mouse_wheel_scrolls_the_child_and_swallows_the_modal() {
    let mut model = TimelineModel::new();
    open_transcript(&mut model, long_transcript_events(40), 2);
    let tail = rendered(&mut model);

    let wheel_up = MouseEvent {
        kind: MouseEventKind::ScrollUp,
        column: 10,
        row: 5,
        modifiers: KeyModifiers::NONE,
    };
    assert!(
        model.handle_transcript_mouse(&wheel_up),
        "the modal consumes the wheel"
    );
    let after_up = rendered(&mut model);
    assert_ne!(after_up, tail, "wheel up scrolls the child transcript");
    assert!(!after_up.iter().any(|line| line.contains("line-039")));

    let wheel_down = MouseEvent {
        kind: MouseEventKind::ScrollDown,
        column: 10,
        row: 5,
        modifiers: KeyModifiers::NONE,
    };
    assert!(model.handle_transcript_mouse(&wheel_down));
    assert_ne!(rendered(&mut model), after_up, "wheel down scrolls back");

    // Hover only consumes; it neither scrolls nor transfers focus.
    let before_hover = rendered(&mut model);
    let moved = MouseEvent {
        kind: MouseEventKind::Moved,
        column: 20,
        row: 6,
        modifiers: KeyModifiers::NONE,
    };
    assert!(model.handle_transcript_mouse(&moved));
    assert_eq!(rendered(&mut model), before_hover);
    assert!(model.transcript_child_in_timeline_focus());
}

#[test]
fn live_transcript_update_appends_in_place_and_preserves_the_reading_position() {
    let mut model = TimelineModel::new();
    open_transcript(&mut model, long_transcript_events(30), 2);
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    // Follow the tail first (this frame also publishes the viewport height the
    // scroll keys need), then read two pages up.
    let _ = rendered(&mut model);
    for _ in 0..2 {
        handle_key(
            &key(KeyCode::PageUp, KeyModifiers::NONE),
            &shared,
            &mut textarea,
            &mut model,
        );
    }
    let reading = rendered(&mut model);
    let reading_rows: Vec<String> = reading.iter().skip(2).cloned().collect();

    model.apply(&control(
        kind::SUBAGENT_TRANSCRIPT_UPDATE,
        json!({
            "parentSessionId": "parent", "childSessionId": "child", "generation": 1,
            "revision": 3, "activity": "inactive",
            "events": [
                { "seq": 100, "kind": "user_message", "payload": { "content": "line-100", "id": "m100" } },
                { "seq": 101, "kind": "tool_call", "payload": { "name": "bash", "callId": "c1", "arguments": "{}" } },
                { "seq": 102, "kind": "tool_result", "payload": { "name": "bash", "callId": "c1", "view": { "item": "generic" } } }
            ]
        }),
    ));
    let after = rendered(&mut model);
    assert!(
        after[0].contains("暂无活动"),
        "the top bar follows the settled catalog: {after:?}"
    );
    assert_eq!(
        after.iter().skip(2).cloned().collect::<Vec<_>>(),
        reading_rows,
        "live appends never yank a user who scrolled up"
    );

    // A stale revision or a foreign child never mutates the open transcript.
    model.apply(&control(
        kind::SUBAGENT_TRANSCRIPT_UPDATE,
        json!({
            "parentSessionId": "parent", "childSessionId": "child", "generation": 1,
            "revision": 3, "activity": "running",
            "events": [{ "seq": 103, "kind": "user_message", "payload": { "content": "stale", "id": "m103" } }]
        }),
    ));
    model.apply(&control(
        kind::SUBAGENT_TRANSCRIPT_UPDATE,
        json!({
            "parentSessionId": "parent", "childSessionId": "other-child", "generation": 1,
            "revision": 9, "activity": "running",
            "events": [{ "seq": 104, "kind": "user_message", "payload": { "content": "foreign", "id": "m104" } }]
        }),
    ));
    model.apply(&control(
        kind::SUBAGENT_TRANSCRIPT_UPDATE,
        json!({
            "parentSessionId": "parent", "childSessionId": "child", "generation": 2,
            "revision": 10, "activity": "running",
            "events": [{ "seq": 105, "kind": "user_message", "payload": { "content": "old-generation", "id": "m105" } }]
        }),
    ));
    let after_rejects = rendered(&mut model);
    assert_eq!(after_rejects, after, "stale/foreign updates are dropped");
}

#[test]
fn live_transcript_update_follows_the_tail_when_the_user_is_at_the_bottom() {
    let mut model = TimelineModel::new();
    open_transcript(&mut model, long_transcript_events(30), 2);
    let _ = rendered(&mut model);
    model.apply(&control(
        kind::SUBAGENT_TRANSCRIPT_UPDATE,
        json!({
            "parentSessionId": "parent", "childSessionId": "child", "generation": 1,
            "revision": 3, "activity": "running",
            "events": [{ "seq": 200, "kind": "user_message", "payload": { "content": "line-200", "id": "m200" } }]
        }),
    ));
    let after = rendered(&mut model);
    assert!(
        after.iter().any(|line| line.contains("line-200")),
        "a followed tail stays pinned to new content: {after:?}"
    );
}

#[test]
fn transcript_reading_keys_work_and_tab_is_swallowed() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&control(
        kind::CHAT_START,
        json!({ "sessionId": "parent", "generation": 1 }),
    ));
    model.apply(&control(
        kind::WORK_SURFACE_SNAPSHOT,
        json!({
            "sessionId": "parent", "generation": 1, "revision": 1, "initial": true,
            "jobs": [],
            "subagents": [{ "kind": "child", "id": "child", "activity": "running", "mode": "continuable" }]
        }),
    ));
    model.apply(&control(
        kind::SUBAGENT_TRANSCRIPT,
        json!({
            "parentSessionId": "parent", "childSessionId": "child", "generation": 1,
            "revision": 2, "mode": "continuable", "activity": "running", "events": []
        }),
    ));
    assert!(model.transcript_open());
    assert!(
        model.transcript_child_in_timeline_focus(),
        "§5: transcript opens readable (B-03)"
    );
    // Reading keys reach the child model and keep it readable.
    for code in [
        KeyCode::Down,
        KeyCode::Up,
        KeyCode::PageDown,
        KeyCode::PageUp,
    ] {
        handle_key(
            &key(code, KeyModifiers::NONE),
            &shared,
            &mut textarea,
            &mut model,
        );
        assert!(model.transcript_child_in_timeline_focus());
    }
    // Tab must NOT flip the child model into composer focus (read-only view).
    handle_key(
        &key(KeyCode::Tab, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(model.transcript_child_in_timeline_focus());
    assert!(textarea.text().is_empty(), "no key leaks into the composer");
}

#[test]
fn transcript_does_not_interrupt_from_a_read_only_surface() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&control(
        kind::CHAT_START,
        json!({ "sessionId": "parent", "generation": 1 }),
    ));
    model.apply(&control(
        kind::WORK_SURFACE_SNAPSHOT,
        json!({
            "sessionId": "parent", "generation": 1, "revision": 1, "initial": true,
            "jobs": [],
            "subagents": [{ "kind": "child", "id": "child", "activity": "running", "mode": "continuable" }]
        }),
    ));
    model.apply(&control(
        kind::SUBAGENT_TRANSCRIPT,
        json!({
            "parentSessionId": "parent", "childSessionId": "child", "generation": 1,
            "revision": 2, "mode": "continuable", "activity": "running", "events": []
        }),
    ));
    handle_key(
        &key(KeyCode::Char('x'), KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(shared.sink.lock().unwrap().drain().is_empty());
    assert!(model.transcript_open());
}

// Ctrl+T / Ctrl+G 是 global toggle，但排在 modal / 未 parked blocking card /
// Viewer / completion menu 之后 —— 这些层打开时 toggle 必须 inert。

#[test]
fn global_toggles_are_inert_under_modal_pickers() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&control(
        "display_picker",
        json!({
            "catalog": { "groups": [
                { "id": "core", "label": "核心", "items": [
                    { "id": "assistant", "label": "助手回复", "locked": true },
                    { "id": "thinking", "label": "思考" }
                ]}
            ]},
            "currentPreset": "default", "scope": "session", "revision": 1
        }),
    ));
    assert!(model.config_picker_open());
    handle_key(
        &key(KeyCode::Char('t'), KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(
        model.config_picker_open(),
        "picker keeps keyboard ownership"
    );
    assert!(!model.todo_panel_open());
    handle_key(
        &key(KeyCode::Char('g'), KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(
        shared.sink.lock().unwrap().drain().is_empty(),
        "no action leaked from the modal"
    );
}

#[test]
fn global_toggles_are_inert_under_an_unparked_blocking_card() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&PresentationEvent::new(
        1,
        kind::APPROVAL_REQUEST,
        json!({"requestId":"ap-test","revision":1, "toolName": "bash", "callId": "c-7", "reason": "rm -rf" }),
    ).with_control(true));
    assert!(model.card_keyboard());
    handle_key(
        &key(KeyCode::Char('t'), KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(
        model.has_pending_approval(),
        "card keeps the pending request"
    );
    assert!(
        !model.todo_panel_open(),
        "Ctrl+T must not open Todo under an unparked card"
    );
    handle_key(
        &key(KeyCode::Char('g'), KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(
        shared.sink.lock().unwrap().drain().is_empty(),
        "no work-surface action under a card"
    );
}

#[test]
fn global_toggles_are_inert_under_the_block_viewer() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&PresentationEvent::new(1, kind::TURN, json!({ "turn": 1 })));
    model.apply(&PresentationEvent::new(
        2,
        kind::USER_MESSAGE,
        json!({ "content": "hi" }),
    ));
    model.presentation_mut().move_selection(-1);
    model.presentation_mut().open_viewer();
    assert!(model.presentation().viewer().is_some(), "viewer opened");
    handle_key(
        &key(KeyCode::Char('t'), KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(
        !model.todo_panel_open(),
        "Ctrl+T must not open Todo under the viewer"
    );
    assert!(model.presentation().viewer().is_some(), "viewer unaffected");
    handle_key(
        &key(KeyCode::Char('g'), KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(shared.sink.lock().unwrap().drain().is_empty());
}

#[test]
fn global_toggles_are_inert_under_the_completion_menu() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&control(
        "commands",
        json!({
            "version": 1,
            "commands": [{ "name": "exit", "description": "退出" }]
        }),
    ));
    textarea.insert_str("/e");
    model.update_command_menu(textarea.text());
    assert!(model.menu_open());
    handle_key(
        &key(KeyCode::Char('t'), KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(
        !model.todo_panel_open(),
        "Ctrl+T must not open Todo under the completion menu"
    );
    assert!(model.menu_open());
    handle_key(
        &key(KeyCode::Char('g'), KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(shared.sink.lock().unwrap().drain().is_empty());
}

#[test]
fn mouse_events_are_swallowed_only_by_the_opaque_transcript() {
    // The read-only transcript is an opaque full-area modal: every mouse event
    // is consumed before the timeline/composer underneath. The Todo dock is a
    // docked pane instead — visible is not opaque, and its own handler consumes
    // only hits inside the published dock rect. Treating a visible dock as a
    // global mouse blocker made the whole session mouse-dead after Esc closed
    // the transcript.
    let mut model = TimelineModel::new();
    model.apply(&PresentationEvent::new(
        1,
        kind::TODO_WRITE,
        json!({ "todos": [{ "content": "one", "status": "pending" }] }),
    ));
    model.presentation_mut().todo_mut().open_and_focus();
    assert!(model.work_surface_visible());
    let click = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 2,
        row: 2,
        modifiers: KeyModifiers::NONE,
    };
    assert!(
        !model.handle_fullscreen_mouse(click),
        "a visible dock must not swallow every mouse event"
    );

    let mut transcript = TimelineModel::new();
    open_transcript(&mut transcript, long_transcript_events(5), 2);
    assert!(transcript.transcript_open());
    assert!(
        transcript.handle_fullscreen_mouse(click),
        "the opaque transcript still owns the mouse"
    );

    // No overlay: the guard immediately returns (timeline handler may or may
    // not consume; only the overlay case is pinned here).
    let mut empty = TimelineModel::new();
    assert!(!empty.work_surface_visible());
    assert!(
        !empty.handle_fullscreen_mouse(click),
        "no overlay → no unconditional swallow"
    );
}

// todo-panel-presentation 的 Ctrl+T 全局开关 = **无模态时**的语义；
// `/resume` 模态内 Ctrl+T 是置顶切换（resume-toggle-pin）。模态臂
// （input.rs resume 分支）先于工作面聚焦臂与 work-shortcut 全局臂 —— 本钉
// 防后续把面板 toggle 提到模态臂之前。

#[test]
fn ctrl_t_inside_the_resume_modal_toggles_pin_and_never_the_todo_panel() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&PresentationEvent::new(1, kind::TURN, json!({ "turn": 1 })));
    model.apply(&PresentationEvent::new(
        2,
        kind::TODO_WRITE,
        json!({ "todos": [{ "content": "one", "status": "pending" }] }),
    ));
    // 先开 Todo 面板：若回归（toggle 提前到模态臂之前），这里的开态会被
    // Ctrl+T 关掉 —— 断言因此真的能失败。
    model.open_todo_panel();
    assert!(model.todo_panel_open() && model.todo_focused());
    // /resume 模态叠在面板之上（真会话行，置顶切换可受理）。
    model.apply(&control(
        kind::RESUME_PICKER,
        json!({
            "sessions": [{ "sessionId": "r1", "title": "真会话", "draft": false }],
            "revision": 3
        }),
    ));
    assert!(model.resume_picker_open());
    handle_key(
        &key(KeyCode::Char('t'), KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    let actions = shared.sink.lock().unwrap().drain();
    assert_eq!(actions.len(), 1, "the modal consumed Ctrl+T: {actions:?}");
    assert_eq!(actions[0].r#type, "resume-toggle-pin");
    assert!(model.resume_picker_open(), "modal stays open");
    assert!(
        model.todo_panel_open(),
        "todo manual_open unchanged — no panel toggle under the modal"
    );
    assert!(model.todo_focused(), "todo focus unchanged");
    assert!(
        textarea.text().is_empty(),
        "nothing leaks into the composer"
    );
}

#[test]
fn team_member_selection_stays_independent_of_background_jobs() {
    let shared = SharedState::new();
    let mut editor = TextArea::new();
    let mut model = TimelineModel::new();
    let members = json!([
       {"kind":"child","id":"child-1","activity":"idle","mode":"continuable","label":"scout"},
       {"kind":"child","id":"child-2","activity":"running","mode":"continuable","label":"reviewer"}
    ]);
    model.apply(&team_snapshot(
        1,
        &[
            "job-0", "job-1", "job-2", "job-3", "job-4", "job-5", "job-6", "job-7",
        ],
        members,
    ));
    open_team(&mut model);
    team_key(
        &mut model,
        &mut editor,
        &shared,
        KeyCode::Down,
        KeyModifiers::NONE,
    );
    team_key(
        &mut model,
        &mut editor,
        &shared,
        KeyCode::Enter,
        KeyModifiers::NONE,
    );
    let actions = shared.sink.lock().unwrap().drain();
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].r#type, "subagent-transcript-open");
    assert_eq!(actions[0].child_session_id.as_deref(), Some("child-2"));
}

#[test]
fn team_jobs_keep_selected_identity_when_snapshot_order_changes() {
    let shared = SharedState::new();
    let mut editor = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&team_snapshot(1, &["a", "b", "c"], json!([])));
    open_team(&mut model);
    team_job_tab(&mut model, &mut editor, &shared);
    team_key(
        &mut model,
        &mut editor,
        &shared,
        KeyCode::Down,
        KeyModifiers::NONE,
    );
    model.apply(&team_snapshot(2, &["c", "a", "b"], json!([])));
    team_key(
        &mut model,
        &mut editor,
        &shared,
        KeyCode::Char('x'),
        KeyModifiers::CONTROL,
    );
    let actions = shared.sink.lock().unwrap().drain();
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].r#type, "job-kill");
    assert_eq!(actions[0].job_id.as_deref(), Some("b"));
}

#[test]
fn team_arrows_clamp_at_both_ends_through_the_dispatcher() {
    let shared = SharedState::new();
    let mut editor = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&team_snapshot(1, &["a", "b", "c"], json!([])));
    open_team(&mut model);
    team_job_tab(&mut model, &mut editor, &shared);
    let mut press = |code, mods| team_key(&mut model, &mut editor, &shared, code, mods);
    for (movement, n, expected) in [
        (KeyCode::Up, 2, "a"),
        (KeyCode::Down, 4, "c"),
        (KeyCode::Up, 1, "b"),
    ] {
        for _ in 0..n {
            press(movement, KeyModifiers::NONE);
        }
        press(KeyCode::Char('x'), KeyModifiers::CONTROL);
        let actions = shared.sink.lock().unwrap().drain();
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].job_id.as_deref(), Some(expected));
    }
}

#[test]
fn transcript_tool_result_pairs_with_its_call_by_exact_call_id() {
    let mut model = TimelineModel::new();
    open_transcript(
        &mut model,
        vec![json!({
            "seq": 1,
            "kind": "tool_call",
            "payload": { "name": "bash", "callId": "call_child_1", "arguments": "{}" }
        })],
        2,
    );
    model.apply(&control(
        kind::SUBAGENT_TRANSCRIPT_UPDATE,
        json!({
            "parentSessionId": "parent", "childSessionId": "child", "generation": 1,
            "revision": 3, "activity": "running",
            "events": [{
                "seq": 2,
                "kind": "tool_result",
                "payload": { "name": "bash", "callId": "call_child_1", "isError": false,
                             "rawContent": [{ "type": "text", "text": "ok" }] }
            }]
        }),
    ));
    let lines = rendered(&mut model).join("\n");
    assert!(lines.contains("执行 × 1"), "{lines}");
    assert!(
        !lines.contains("未完成"),
        "the durable result must settle its exact call: {lines}"
    );
    assert!(
        !lines.contains("调用 tool") && !lines.contains("Call tool"),
        "a paired result must not become a second generic tool row: {lines}"
    );
}

#[test]
fn session_reset_drops_the_open_transcript_and_ignores_its_late_updates() {
    let mut model = TimelineModel::new();
    open_transcript(&mut model, long_transcript_events(6), 2);
    model.apply(&control(
        kind::SESSION_RESET,
        json!({ "sessionId": "next-session", "generation": 9 }),
    ));
    assert!(!model.transcript_open());
    model.apply(&control(
        kind::SUBAGENT_TRANSCRIPT_UPDATE,
        json!({
            "parentSessionId": "parent", "childSessionId": "child", "generation": 1,
            "revision": 99, "activity": "running",
            "events": [{ "seq": 99, "kind": "user_message", "payload": { "content": "late", "id": "late" } }]
        }),
    ));
    assert!(
        !model.transcript_open(),
        "a late update must never reopen a transcript across a session reset"
    );
}

#[test]
fn upward_read_intent_while_content_fits_pauses_follow_for_later_live_appends() {
    // User acceptance: while the child is still running the transcript may
    // still fit (or the first frame has not measured it). An Up press is an
    // explicit read intent and must pause follow immediately; otherwise the
    // next durable child event re-pins the view to the tail, the generic
    // follow-selection repaints the blue band at the same node, and the user
    // only regains control after the child settles and updates stop.
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    open_transcript(&mut model, long_transcript_events(2), 2);
    let opening = rendered(&mut model);
    assert!(
        opening.iter().any(|line| line.contains("line-000")),
        "short transcript shows its start: {opening:?}"
    );
    assert!(
        !opening.iter().any(|line| line.contains("▏")),
        "a read-only transcript has no selection band: {opening:?}"
    );

    handle_key(
        &key(KeyCode::Up, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );

    // Multiple incremental updates while the child keeps running: the reader
    // stays on the rows they chose, not the tail.
    for step in 0..20 {
        model.apply(&control(
            kind::SUBAGENT_TRANSCRIPT_UPDATE,
            json!({
                "parentSessionId": "parent", "childSessionId": "child", "generation": 1,
                "revision": 3 + step, "activity": "running",
                "events": [{
                    "seq": 100 + step, "kind": "user_message",
                    "payload": { "content": format!("line-{:03}", 100 + step), "id": format!("m{}", 100 + step) }
                }]
            }),
        ));
        let after = rendered(&mut model);
        assert!(
            after.iter().any(|line| line.contains("line-000")),
            "step {step}: live append yanked the reader back to the tail: {after:?}"
        );
        assert!(
            !after.iter().any(|line| line.contains("line-119")),
            "step {step}: the tail must not be forced into view: {after:?}"
        );
        assert!(
            !after.iter().any(|line| line.contains("▏")),
            "step {step}: stale selection band reappeared: {after:?}"
        );
    }

    // Returning to the tail explicitly resumes following: the next live
    // append lands at the bottom.
    for _ in 0..40 {
        handle_key(
            &key(KeyCode::PageDown, KeyModifiers::NONE),
            &shared,
            &mut textarea,
            &mut model,
        );
    }
    let tail = rendered(&mut model);
    assert!(
        tail.iter().any(|line| line.contains("line-119")),
        "PageDown returns to the followed tail: {tail:?}"
    );
    model.apply(&control(
        kind::SUBAGENT_TRANSCRIPT_UPDATE,
        json!({
            "parentSessionId": "parent", "childSessionId": "child", "generation": 1,
            "revision": 40, "activity": "running",
            "events": [{
                "seq": 200, "kind": "user_message",
                "payload": { "content": "line-200", "id": "m200" }
            }]
        }),
    ));
    let followed = rendered(&mut model);
    assert!(
        followed.iter().any(|line| line.contains("line-200")),
        "a followed tail still chases new live content: {followed:?}"
    );
}

#[test]
fn repeated_live_appends_keep_a_scrolled_reader_on_the_same_rows() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    open_transcript(&mut model, long_transcript_events(30), 2);
    let _ = rendered(&mut model);
    for _ in 0..2 {
        handle_key(
            &key(KeyCode::PageUp, KeyModifiers::NONE),
            &shared,
            &mut textarea,
            &mut model,
        );
    }
    let reading = visible_message_rows(&mut model);
    assert!(!reading.is_empty());
    assert!(
        !rendered(&mut model).iter().any(|line| line.contains("▏")),
        "manual reading drops the follow selection"
    );

    for step in 0..20 {
        model.apply(&control(
            kind::SUBAGENT_TRANSCRIPT_UPDATE,
            json!({
                "parentSessionId": "parent", "childSessionId": "child", "generation": 1,
                "revision": 3 + step, "activity": "running",
                "events": [{
                    "seq": 300 + step, "kind": "user_message",
                    "payload": { "content": format!("line-{:03}", 300 + step), "id": format!("m{}", 300 + step) }
                }]
            }),
        ));
        assert_eq!(
            visible_message_rows(&mut model),
            reading,
            "incremental update {step} moved a scrolled reader"
        );
    }
}

#[test]
fn wheel_up_while_content_fits_also_pauses_live_follow() {
    // Same intent rule for the pointer path: the transcript owns the wheel,
    // and an upward tick is a reading gesture even when the live content still
    // fits. It must not be swallowed into a later follow-to-tail.
    let mut model = TimelineModel::new();
    open_transcript(&mut model, long_transcript_events(2), 2);
    let _ = rendered(&mut model);
    let wheel_up = MouseEvent {
        kind: MouseEventKind::ScrollUp,
        column: 10,
        row: 5,
        modifiers: KeyModifiers::NONE,
    };
    assert!(model.handle_transcript_mouse(&wheel_up));
    for step in 0..10 {
        model.apply(&control(
            kind::SUBAGENT_TRANSCRIPT_UPDATE,
            json!({
                "parentSessionId": "parent", "childSessionId": "child", "generation": 1,
                "revision": 3 + step, "activity": "running",
                "events": [{
                    "seq": 400 + step, "kind": "user_message",
                    "payload": { "content": format!("line-{:03}", 400 + step), "id": format!("m{}", 400 + step) }
                }]
            }),
        ));
        let after = rendered(&mut model);
        assert!(
            after.iter().any(|line| line.contains("line-000")),
            "wheel-up intent was lost; live append yanked the reader: {after:?}"
        );
        assert!(
            !after.iter().any(|line| line.contains("line-409")),
            "wheel-up intent must not leave the live tail forced into view: {after:?}"
        );
    }
}

#[test]
fn escape_and_tab_follow_the_focused_work_surface_only() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&PresentationEvent::new(
        1,
        kind::TODO_WRITE,
        json!({ "todos": [{ "content": "one", "status": "pending" }] }),
    ));
    model.apply(&control(
        kind::SUBMISSION_QUEUE,
        json!({ "items": [
            {"id": "q1", "kind": "prompt", "state": "queued", "summary": "queued",
             "cancellable": true, "steerable": false}
        ]}),
    ));
    model.queue_mut().open();
    model.open_todo_panel();
    model.apply(&team_snapshot(1, &[], json!([])));
    open_team(&mut model);
    assert!(model.todo_panel_open());
    assert!(model.queue_open());

    // Esc closes only the Team modal.
    handle_key(
        &key(KeyCode::Esc, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(
        model.todo_focused(),
        "closing Team restores the underlying Todo owner"
    );
    assert!(model.todo_panel_open());
    assert!(model.queue_open());

    handle_key(
        &key(KeyCode::Tab, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(!model.todo_focused());
    assert!(model.todo_panel_open() && model.queue_open());
    handle_key(
        &key(KeyCode::Char('c'), KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(
        textarea.text(),
        "c",
        "after Tab the composer receives typing, never a pane"
    );
}
