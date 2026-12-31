//! queue/steer interaction contract.
//!
//! Covers the queue entry points, versioned actions, dynamic queue hints,
//! keyboard ownership return, full-text viewing, and mouse selection/hover/
//! action hits shared with the real frame geometry.

use std::io::Write;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::backend::{Backend, ClearType, TestBackend, WindowSize};
use ratatui::buffer::Cell;
use ratatui::layout::{Position, Rect, Size};
use serde_json::json;
use xai_ratatui_textarea::{TextArea, TextAreaState};

use dsh_build_tui::SharedState;
use dsh_build_tui::dto::PresentationEvent;
use dsh_build_tui::fullscreen::{FullscreenFocus, ScreenMode};
use dsh_build_tui::i18n::{Locale, locale, set_locale};
use dsh_build_tui::terminal::Terminal;
use dsh_build_tui::theme;
use dsh_build_tui::tui::{TimelineModel, handle_key, render_frame};

fn control(kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(u32::MAX, kind, payload).with_control(true)
}

fn queue_payload(items: serde_json::Value) -> PresentationEvent {
    control("submission_queue", json!({ "items": items }))
}

fn full_prompt(id: &str, summary: &str) -> serde_json::Value {
    json!({
        "id": id, "kind": "prompt", "state": "queued",
        "summary": summary, "cancellable": true, "steerable": true,
        "editable": true, "viewable": true, "text": format!("{summary}\n第二行全文"),
    })
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn ctrl(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::CONTROL)
}

/// TestBackend needs the `Write` bound of the frame entry point; delegate
/// every backend call to it so the recorded cells stay identical.
struct FrameBackend(TestBackend);

impl Write for FrameBackend {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Backend for FrameBackend {
    type Error = std::io::Error;

    fn draw<'a, I>(&mut self, content: I) -> std::io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        self.0.draw(content).map_err(|never| match never {})
    }
    fn hide_cursor(&mut self) -> std::io::Result<()> {
        self.0.hide_cursor().map_err(|never| match never {})
    }
    fn show_cursor(&mut self) -> std::io::Result<()> {
        self.0.show_cursor().map_err(|never| match never {})
    }
    fn get_cursor_position(&mut self) -> std::io::Result<Position> {
        self.0.get_cursor_position().map_err(|never| match never {})
    }
    fn set_cursor_position<P: Into<Position>>(&mut self, position: P) -> std::io::Result<()> {
        self.0
            .set_cursor_position(position)
            .map_err(|never| match never {})
    }
    fn clear(&mut self) -> std::io::Result<()> {
        self.0.clear().map_err(|never| match never {})
    }
    fn clear_region(&mut self, clear_type: ClearType) -> std::io::Result<()> {
        self.0
            .clear_region(clear_type)
            .map_err(|never| match never {})
    }
    fn size(&self) -> std::io::Result<Size> {
        self.0.size().map_err(|never| match never {})
    }
    fn window_size(&mut self) -> std::io::Result<WindowSize> {
        self.0.window_size().map_err(|never| match never {})
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush().map_err(|never| match never {})
    }

    #[cfg(feature = "scrolling-regions")]
    fn scroll_region_up(&mut self, region: std::ops::Range<u16>, n: u16) -> std::io::Result<()> {
        self.0
            .scroll_region_up(region, n)
            .map_err(|never| match never {})
    }

    #[cfg(feature = "scrolling-regions")]
    fn scroll_region_down(&mut self, region: std::ops::Range<u16>, n: u16) -> std::io::Result<()> {
        self.0
            .scroll_region_down(region, n)
            .map_err(|never| match never {})
    }
}

fn frame(model: &mut TimelineModel, width: u16, height: u16) -> String {
    let mut terminal =
        Terminal::new(FrameBackend(TestBackend::new(width, height))).expect("test terminal");
    let mut textarea = TextArea::new();
    let mut state = TextAreaState::default();
    render_frame(&mut terminal, model, &mut textarea, &mut state, true).expect("frame");
    let buffer = terminal.backend().0.buffer();
    (0..height)
        .map(|y| {
            (0..width)
                .map(|x| buffer[(x, y)].symbol().to_string())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn a_new_row_after_the_last_claim_waits_for_explicit_queue_focus() {
    let receipt = json!({
        "id": "q1", "kind": "prompt", "state": "running", "phase": "host-claimed",
        "summary": "sent", "cancellable": false, "steerable": false,
    });
    for focus in ["tab", "click", "/queue", "ctrl-g"] {
        let mut model = TimelineModel::new();
        model.screen_mode = ScreenMode::Fullscreen;
        let mut editor = TextArea::new();
        let shared = SharedState::new();
        model.apply(&control(
            "submission_queue_open",
            json!({"items": [full_prompt("q1", "first")]}),
        ));
        assert!(model.queue_has_keyboard());
        model.apply(&queue_payload(json!([receipt])));
        assert!(model.queue_open() && !model.queue_has_keyboard());
        editor.insert_str("draft1");
        let items = json!([full_prompt("q2", "next"), receipt]);
        model.apply(&queue_payload(items.clone()));
        assert!(model.queue_open() && !model.queue_has_keyboard());
        for code in [KeyCode::Backspace, KeyCode::Char('x')] {
            handle_key(&key(code), &shared, &mut editor, &mut model);
        }
        assert_eq!(editor.text(), "draftx");
        assert!(shared.sink.lock().unwrap().drain().is_empty());

        match focus {
            "tab" => handle_key(&key(KeyCode::Tab), &shared, &mut editor, &mut model),
            "click" => {
                frame(&mut model, 100, 30);
                let row = model.queue().row_rect("q2").unwrap();
                let click = MouseEvent {
                    kind: MouseEventKind::Down(MouseButton::Left),
                    column: row.x + 3,
                    row: row.y,
                    modifiers: KeyModifiers::NONE,
                };
                assert!(model.handle_queue_mouse(&click).unwrap().action.is_none());
            }
            "/queue" => model.apply(&control("submission_queue_open", json!({"items":items}))),
            "ctrl-g" => {
                let toggle = ctrl(KeyCode::Char('g'));
                handle_key(&toggle, &shared, &mut editor, &mut model);
                assert!(!model.queue_open());
                handle_key(&toggle, &shared, &mut editor, &mut model);
            }
            _ => unreachable!(),
        }
        assert!(model.queue_has_keyboard(), "{focus}");
        handle_key(&key(KeyCode::Char('x')), &shared, &mut editor, &mut model);
        let actions = shared.sink.lock().unwrap().drain();
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].r#type, "queue-cancel");
        assert_eq!(actions[0].submission_id.as_deref(), Some("q2"));
        assert_eq!(editor.text(), "draftx");
    }
}

#[test]
fn untouched_queue_auto_closes_on_claim_and_reopens_without_the_keyboard() {
    let mut model = TimelineModel::new();
    let receipt = json!({"id":"q1","kind":"prompt","phase":"host-claimed","summary":"sent"});
    model.apply(&queue_payload(json!([full_prompt("q1", "first")])));
    assert!(model.queue_open() && !model.queue_has_keyboard());
    model.apply(&queue_payload(json!([receipt])));
    assert!(!model.queue_open());
    model.apply(&queue_payload(json!([full_prompt("q2", "next"), receipt])));
    assert!(model.queue_open() && !model.queue_has_keyboard());
    model.apply(&queue_payload(json!([full_prompt("q2", "next")])));
    assert!(model.queue_open() && !model.queue_has_keyboard());
}

#[test]
fn the_retired_ctrl_chords_never_take_the_queue_but_a_plain_quote_still_types() {
    let mut model = TimelineModel::new();
    model.screen_mode = ScreenMode::Fullscreen;
    model.apply(&queue_payload(json!([full_prompt("p1", "排队消息")])));
    let mut textarea = TextArea::new();
    let shared = SharedState::new();

    assert!(!model.queue_has_keyboard(), "0→N stays visible-only");
    // Stage 4 retired the whole chord family (Ctrl+; / Ctrl+4 / Ctrl+').
    handle_key(
        &ctrl(KeyCode::Char('\'')),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(
        !model.queue_has_keyboard(),
        "the retired Ctrl+' no longer takes the queue surface"
    );
    assert!(
        textarea.text().is_empty(),
        "the chord is not composer input"
    );

    // A fresh visible-only queue: the bare apostrophe is ordinary input.
    let mut model = TimelineModel::new();
    model.screen_mode = ScreenMode::Fullscreen;
    model.apply(&queue_payload(json!([full_prompt("p1", "排队消息")])));
    let mut textarea = TextArea::new();
    let shared = SharedState::new();
    handle_key(
        &key(KeyCode::Char('\'')),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(textarea.text(), "'", "plain quote input is unaffected");
    assert!(!model.queue_has_keyboard());
}

#[test]
fn focused_queue_hint_names_only_the_selected_rows_real_actions() {
    let mut model = TimelineModel::new();
    model.screen_mode = ScreenMode::Fullscreen;
    model.apply(&queue_payload(json!([
        full_prompt("p1", "可操作"),
        json!({
            "id": "s1", "kind": "shell", "state": "running",
            "summary": "pnpm test", "cancellable": false, "steerable": false,
            "editable": false, "viewable": false,
        }),
    ])));
    model.open_queue();
    let hint = model.queue_focused_hint();
    for expected in [
        "↑↓",
        "Esc 退出聚焦",
        "Tab 消息列表",
        "Ctrl+G 隐藏",
        "v 全文",
        "e 编辑",
        "Enter 插话",
        "x 撤回",
    ] {
        assert!(hint.contains(expected), "missing {expected:?} in {hint:?}");
    }
    assert!(
        !hint.contains("Esc/Tab"),
        "Esc unfocuses while Tab moves to timeline: {hint:?}"
    );

    // The shell row has none of those capabilities: no false key is named.
    handle_key(
        &key(KeyCode::Down),
        &SharedState::new(),
        &mut TextArea::new(),
        &mut model,
    );
    let hint = model.queue_focused_hint();
    for unexpected in ["v 全文", "e 编辑", "Enter 插话", "x 撤回"] {
        assert!(
            !hint.contains(unexpected),
            "false {unexpected:?} in {hint:?}"
        );
    }
}

#[test]
fn tab_returns_input_and_escape_closes_the_dock() {
    let mut model = TimelineModel::new();
    model.screen_mode = ScreenMode::Fullscreen;
    model.apply(&queue_payload(json!([full_prompt("p1", "排队消息")])));
    model.open_queue();
    assert!(model.queue_has_keyboard());

    handle_key(
        &key(KeyCode::Tab),
        &SharedState::new(),
        &mut TextArea::new(),
        &mut model,
    );
    assert!(model.queue_open(), "Tab keeps the pane visible");
    assert!(!model.queue_has_keyboard(), "Tab leaves the queue");
    assert_eq!(
        model.fullscreen_focus(),
        dsh_build_tui::fullscreen::FullscreenFocus::Timeline,
        "Fullscreen Tab moves from Queue to Timeline"
    );

    model.open_queue();
    handle_key(
        &key(KeyCode::Esc),
        &SharedState::new(),
        &mut TextArea::new(),
        &mut model,
    );
    assert!(model.queue_open(), "Esc keeps non-empty queue dock visible");
    assert!(!model.queue_has_keyboard(), "Esc unfocuses the queue");
}

#[test]
fn v_opens_the_shared_full_text_viewer_without_emitting_a_mutation() {
    let mut model = TimelineModel::new();
    model.screen_mode = ScreenMode::Fullscreen;
    model.apply(&queue_payload(json!([full_prompt("p1", "长消息")])));
    model.open_queue();
    let mut textarea = TextArea::new();
    let shared = SharedState::new();
    handle_key(&key(KeyCode::Char('v')), &shared, &mut textarea, &mut model);
    assert!(shared.sink.lock().unwrap().is_empty(), "view is local");
    let viewer = model
        .presentation()
        .viewer()
        .expect("detached full-text viewer");
    assert_eq!(viewer.title, "队列消息");
    assert!(
        model
            .presentation()
            .viewer_copy_text()
            .is_some_and(|body| body.contains("第二行全文")),
        "full text, not summary"
    );

    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert!(
        model.presentation().viewer().is_none(),
        "Esc returns to the queue"
    );
    assert!(model.queue_has_keyboard(), "queue surface is restored");
}

#[test]
fn large_queue_view_opens_from_the_on_demand_control_event() {
    let mut model = TimelineModel::new();
    model.screen_mode = ScreenMode::Fullscreen;
    model.apply(&queue_payload(json!([{
        "id": "big", "kind": "prompt", "state": "queued",
        "summary": "大消息…", "cancellable": true, "steerable": false,
        "editable": true, "viewable": true,
    }])));
    model.open_queue();
    let mut textarea = TextArea::new();
    let shared = SharedState::new();
    handle_key(&key(KeyCode::Char('v')), &shared, &mut textarea, &mut model);
    let actions = shared.sink.lock().unwrap().drain();
    assert_eq!(
        actions.first().map(|action| action.r#type.as_str()),
        Some("queue-view")
    );
    assert_eq!(
        actions
            .first()
            .and_then(|action| action.submission_id.as_deref()),
        Some("big")
    );

    model.apply(&control(
        "queue_view_load",
        json!({ "id": "big", "text": "完整的大消息正文" }),
    ));
    assert!(model.presentation().viewer().is_some(), "on-demand viewer");
    assert_eq!(
        model.presentation().viewer_copy_text().as_deref(),
        Some("完整的大消息正文")
    );

    // A late response for a row that already left the snapshot is ignored.
    model.presentation_mut().close_viewer();
    model.apply(&queue_payload(json!([])));
    model.apply(&control(
        "queue_view_load",
        json!({ "id": "big", "text": "stale" }),
    ));
    assert!(model.presentation().viewer().is_none());
}

#[test]
fn queue_mouse_uses_the_frame_geometry_for_focus_hover_and_actions() {
    let mut model = TimelineModel::new();
    model.screen_mode = ScreenMode::Fullscreen;
    model.fullscreen_mut().set_focus(FullscreenFocus::Composer);
    model.apply(&queue_payload(json!([full_prompt("p1", "一条可操作消息")])));
    frame(&mut model, 100, 30);
    assert!(!model.queue_has_keyboard(), "auto-open is visible-only");

    let row = model
        .queue()
        .row_rect("p1")
        .expect("row geometry published");
    let moved = MouseEvent {
        kind: MouseEventKind::Moved,
        column: row.x + 3,
        row: row.y,
        modifiers: KeyModifiers::NONE,
    };
    let hover = model.handle_queue_mouse(&moved).expect("hover consumed");
    assert!(hover.action.is_none());
    assert_eq!(model.queue().selected_id(), Some("p1"));
    assert!(!model.queue_has_keyboard(), "hover never takes focus");

    let click = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: row.x + 3,
        row: row.y,
        modifiers: KeyModifiers::NONE,
    };
    let clicked = model.handle_queue_mouse(&click).expect("click consumed");
    assert!(clicked.action.is_none());
    assert!(model.queue_has_keyboard(), "click focuses the row");

    // Repaint with focus: the selected row now owns real button geometry.
    frame(&mut model, 100, 30);
    let edit = model
        .queue()
        .action_rect("p1", dsh_build_tui::submission_queue::QueueAction::Edit)
        .expect("edit button geometry");
    let button = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: edit.x,
        row: edit.y,
        modifiers: KeyModifiers::NONE,
    };
    let action = model
        .handle_queue_mouse(&button)
        .and_then(|result| result.action)
        .expect("edit action");
    assert_eq!(action.r#type, "queue-edit");
    assert_eq!(action.submission_id.as_deref(), Some("p1"));

    // Clicking the input (model-level blur) returns ownership but keeps the dock.
    model.queue_blur();
    assert!(!model.queue_has_keyboard());
    assert!(model.queue_open());
}

struct LocaleGuard(Locale);

impl Drop for LocaleGuard {
    fn drop(&mut self) {
        set_locale(self.0);
    }
}

fn queue_frame_at(locale: Locale, width: u16) -> (TimelineModel, String) {
    set_locale(locale);
    let mut model = TimelineModel::new();
    model.screen_mode = ScreenMode::Fullscreen;
    model.apply(&queue_payload(json!([full_prompt(
        "p1",
        "a very long queued summary that never fits"
    )])));
    model.open_queue();
    let rendered = frame(&mut model, width, 24);
    (model, rendered)
}

fn click_queue_action(
    model: &mut TimelineModel,
    item_id: &str,
    action: dsh_build_tui::submission_queue::QueueAction,
) -> Option<dsh_build_tui::dto::TuiAction> {
    let rect = model.queue().action_rect(item_id, action)?;
    let click = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: rect.x + 1,
        row: rect.y,
        modifiers: KeyModifiers::NONE,
    };
    model
        .handle_queue_mouse(&click)
        .and_then(|result| result.action)
}

/// follow-up: a selected steerable row must keep `[Send
/// now]` when the full button chain does not fit. The row buttons are
/// priority prefixes of `[Send now][edit][cancel]`: lower-priority actions
/// are dropped first, never Send now. At widths where even Send now cannot
/// fit, the row shows no promise and the compact menu stays the honest path.
#[test]
fn send_now_survives_width_fitting_and_stays_clickable() {
    let original = locale();
    let _guard = LocaleGuard(original);
    for (locale, width, expect_send, expect_edit, expect_cancel) in [
        (Locale::En, 24u16, false, false, false),
        (Locale::En, 32, true, false, false),
        (Locale::En, 40, true, true, false),
        (Locale::En, 60, true, true, true),
        (Locale::Zh, 24, false, false, false),
        (Locale::Zh, 32, true, false, false),
        // The real frame's dock content is narrower than the terminal width
        // (borders/margins), so 40 columns still drops the lowest-priority
        // [cancel] while keeping [Send now] and [edit].
        (Locale::Zh, 40, true, true, false),
        (Locale::Zh, 60, true, true, true),
    ] {
        let (mut model, rendered) = queue_frame_at(locale, width);
        let compact = rendered.replace(' ', "");
        let send_btn = dsh_build_tui::i18n::tr(dsh_build_tui::i18n::k::QUEUE_BTN_SEND_NOW);
        let edit_btn = dsh_build_tui::i18n::tr(dsh_build_tui::i18n::k::QUEUE_BTN_EDIT);
        let cancel_btn = dsh_build_tui::i18n::tr(dsh_build_tui::i18n::k::QUEUE_BTN_CANCEL);
        assert_eq!(
            compact.contains(&send_btn.replace(' ', "")),
            expect_send,
            "{locale:?} width {width}: {rendered}"
        );
        assert_eq!(
            compact.contains(&edit_btn.replace(' ', "")),
            expect_edit,
            "{locale:?} width {width}: {rendered}"
        );
        assert_eq!(
            compact.contains(&cancel_btn.replace(' ', "")),
            expect_cancel,
            "{locale:?} width {width}: {rendered}"
        );

        let rect = model
            .queue()
            .action_rect("p1", dsh_build_tui::submission_queue::QueueAction::SendNow);
        if expect_send {
            let action = click_queue_action(
                &mut model,
                "p1",
                dsh_build_tui::submission_queue::QueueAction::SendNow,
            )
            .expect("real click on the painted Send now button");
            assert_eq!(action.r#type, "queue-send-now");
            assert_eq!(action.submission_id.as_deref(), Some("p1"));
        } else {
            assert!(
                rect.is_none(),
                "{locale:?} width {width}: no Send now geometry without a rendered button"
            );
            let row = model.queue().row_rect("p1").expect("row painted");
            let click = MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: row.x + 2,
                row: row.y,
                modifiers: KeyModifiers::NONE,
            };
            let result = model
                .handle_queue_mouse(&click)
                .expect("row click consumed");
            assert!(result.action.is_none());
            assert!(
                model.queue().menu_open(),
                "{locale:?} width {width}: the compact menu is the narrow path"
            );
        }
    }
}

/// The fit priority must not override the existing capability gate: Send now
/// is rendered only for a steerable row, and a non-steerable row keeps its
/// own edit/cancel affordances (or no buttons when it has none).
#[test]
fn send_now_width_fit_keeps_the_capability_gate() {
    let original = locale();
    let _guard = LocaleGuard(original);
    set_locale(Locale::En);

    let mut model = TimelineModel::new();
    model.screen_mode = ScreenMode::Fullscreen;
    model.apply(&queue_payload(json!([{
        "id":"s1","kind":"prompt","state":"queued","summary":"steer only",
        "cancellable":false,"steerable":true,"editable":false,"viewable":true,
        "text":"steer only"
    }])));
    model.open_queue();
    let rendered = frame(&mut model, 32, 24);
    let send_btn = dsh_build_tui::i18n::tr(dsh_build_tui::i18n::k::QUEUE_BTN_SEND_NOW);
    assert!(rendered.contains(send_btn), "{rendered}");
    let action = click_queue_action(
        &mut model,
        "s1",
        dsh_build_tui::submission_queue::QueueAction::SendNow,
    )
    .expect("steerable-only row still sends now");
    assert_eq!(action.r#type, "queue-send-now");

    let mut model = TimelineModel::new();
    model.screen_mode = ScreenMode::Fullscreen;
    model.apply(&queue_payload(json!([{
        "id":"e1","kind":"prompt","state":"queued","summary":"edit only",
        "cancellable":true,"steerable":false,"editable":true,"viewable":true,
        "text":"edit only"
    }])));
    model.open_queue();
    let rendered = frame(&mut model, 60, 24);
    assert!(!rendered.contains(send_btn), "{rendered}");
    assert!(
        model
            .queue()
            .action_rect("e1", dsh_build_tui::submission_queue::QueueAction::SendNow)
            .is_none(),
        "a non-steerable row must not gain Send now from the fit change"
    );
    assert!(
        model
            .queue()
            .action_rect("e1", dsh_build_tui::submission_queue::QueueAction::Edit)
            .is_some(),
        "the row keeps its real edit affordance"
    );
}

#[test]
fn compact_hint_names_the_real_pointer_gesture_and_enter_send_now() {
    let mut model = TimelineModel::new();
    model.screen_mode = ScreenMode::Fullscreen;
    model.update_terminal_area(Rect::new(0, 0, 46, 24));
    model.apply(&queue_payload(json!([full_prompt("p1", "窄屏消息")])));
    model.open_queue();
    let hint = model.queue_focused_hint();
    assert!(
        hint.starts_with("v 全文 · e 编辑 · Enter 插话 · x 撤回"),
        "the selected row actions lead the narrow hint: {hint}"
    );
    assert!(
        hint.contains("点击行菜单") && hint.contains("Esc 退出聚焦"),
        "{hint}"
    );
    assert!(
        !hint.contains("Enter 菜单"),
        "the hint must not claim Enter opens a menu: {hint}"
    );
    let mut textarea = TextArea::new();
    let shared = SharedState::new();
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    let actions = shared.sink.lock().unwrap().drain();
    // 普通 Enter 是 Send now（不是编辑/菜单）；e 才是编辑。
    assert_eq!(
        actions.first().map(|a| a.r#type.as_str()),
        Some("queue-send-now")
    );
}

#[test]
fn minimal_viewer_border_uses_the_readable_theme_role() {
    let mut model = TimelineModel::new();
    model.screen_mode = ScreenMode::Minimal;
    model.apply(&control(
        "submission_queue_open",
        json!({ "items": [full_prompt("p1", "Minimal 边框")] }),
    ));
    let mut textarea = TextArea::new();
    let shared = SharedState::new();
    handle_key(&key(KeyCode::Char('v')), &shared, &mut textarea, &mut model);
    let mut terminal =
        Terminal::new(FrameBackend(TestBackend::new(80, 24))).expect("test terminal");
    let mut state = TextAreaState::default();
    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, true).expect("frame");
    let buffer = terminal.backend().0.buffer();
    let border = theme::palette().prompt_border;
    let mut saw_viewer_border = false;
    for y in 0..24 {
        for x in 0..80 {
            if buffer[(x, y)].symbol() == "│" && buffer[(x, y)].fg == border {
                saw_viewer_border = true;
            }
        }
    }
    assert!(
        saw_viewer_border,
        "Minimal queue viewer must use palette prompt_border"
    );
}

#[test]
fn minimal_keeps_slash_queue_and_renders_the_full_text_viewer() {
    let mut model = TimelineModel::new();
    model.screen_mode = ScreenMode::Minimal;
    model.apply(&control(
        "submission_queue_open",
        json!({ "items": [full_prompt("p1", "Minimal 长消息")] }),
    ));
    assert!(
        model.queue_has_keyboard(),
        "`/queue` takes the Minimal surface"
    );
    let mut textarea = TextArea::new();
    let shared = SharedState::new();
    handle_key(&key(KeyCode::Char('v')), &shared, &mut textarea, &mut model);
    assert!(model.presentation().viewer().is_some());
    let screen = frame(&mut model, 80, 24);
    // Buffer symbols leave the continuation cell blank for each wide CJK
    // glyph; compare the visible glyphs without inter-cell padding.
    let visible: String = screen.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        visible.contains("队列消息"),
        "viewer title painted: {screen}"
    );
    assert!(
        visible.contains("Minimal长消息"),
        "full text painted: {screen}"
    );
}

#[test]
fn row_actions_carry_the_exact_snapshot_version_and_steer_restores_composer_focus() {
    for (code, name) in [
        (KeyCode::Char('v'), "queue-view"),
        (KeyCode::Char('e'), "queue-edit"),
        (KeyCode::Char('x'), "queue-cancel"),
        (KeyCode::Char('s'), "queue-steer"),
        (KeyCode::Enter, "queue-send-now"),
    ] {
        let mut model = TimelineModel::new();
        model.screen_mode = ScreenMode::Fullscreen;
        model.fullscreen_mut().set_focus(FullscreenFocus::Timeline);
        let mut row = full_prompt("B", "draft");
        row["text"] = json!(null);
        row["revision"] = json!(37);
        model.apply(&queue_payload(json!([row])));
        model.open_queue();
        let mut textarea = TextArea::new();
        textarea.set_text("D");
        let shared = SharedState::new();
        handle_key(&key(code), &shared, &mut textarea, &mut model);
        let actions = shared.sink.lock().unwrap().drain();
        assert_eq!(actions.len(), 1, "{name}");
        assert_eq!(actions[0].r#type, name);
        assert_eq!(actions[0].submission_id.as_deref(), Some("B"));
        assert_eq!(actions[0].snapshot_id, Some(37));
        assert_eq!(textarea.text(), "D");
        if matches!(name, "queue-steer" | "queue-send-now") {
            assert!(!model.queue_has_keyboard());
            assert_eq!(model.fullscreen_focus(), FullscreenFocus::Composer);
        }
    }
}

#[test]
fn concurrent_claim_and_return_do_not_apply_the_parked_edit_to_another_version() {
    let mut model = TimelineModel::new();
    model.screen_mode = ScreenMode::Fullscreen;
    model.apply(&control(
        "chat_start",
        json!({"sessionId":"sid","instance":"current","generation":1}),
    ));
    let mut textarea = TextArea::new();
    let shared = SharedState::new();
    textarea.set_text("A");
    handle_key(
        &ctrl(KeyCode::Char('c')),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(model.has_draft_stash());
    textarea.set_text("D");
    let rows = |rev, phase| {
        control(
            "submission_queue",
            json!({
                "instance":"current","activity":"running","items":[
                    {"id":"B","revision":rev,"kind":"prompt","phase":phase,
                     "summary":"original","editable":true,"viewable":true},
                    full_prompt("C","untouched")
                ]
            }),
        )
    };
    let load = |instance, rev| {
        control(
            "queue_edit_load",
            json!({
                "instance":instance,"id":"B","revision":rev,"text":"original"
            }),
        )
    };
    model.apply(&rows(4, "host-queued"));
    model.open_queue();
    for (instance, rev) in [("previous", 4), ("current", 2)] {
        model.apply(&load(instance, rev));
        assert!(!model.consume_queue_edit_load(&mut textarea));
        assert_eq!(textarea.text(), "D");
    }
    model.apply(&load("current", 4));
    assert!(model.consume_queue_edit_load(&mut textarea));
    textarea.set_text("parked copy");
    model.apply(&rows(6, "host-claimed"));
    assert!(model.consume_queue_edit_exit(&mut textarea));
    assert_eq!(textarea.text(), "D");
    assert!(model.has_draft_stash());
    model.apply(&rows(8, "host-queued"));
    model.apply(&load("current", 8));
    assert!(model.consume_queue_edit_load(&mut textarea));
    assert_eq!(textarea.text(), "original");
    handle_key(
        &ctrl(KeyCode::Char('c')),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(textarea.text(), "D");
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    handle_key(
        &ctrl(KeyCode::Char('l')),
        &shared,
        &mut textarea,
        &mut model,
    );
    let screen = frame(&mut model, 44, 24);
    assert!(
        screen.contains("parked copy") && screen.replace(' ', "").contains("队列修改未写入"),
        "{screen}"
    );
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    handle_key(
        &ctrl(KeyCode::Char('s')),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(textarea.text(), "A");
    textarea.set_text("");
    handle_key(
        &ctrl(KeyCode::Char('l')),
        &shared,
        &mut textarea,
        &mut model,
    );
    handle_key(&key(KeyCode::Char('e')), &shared, &mut textarea, &mut model);
    assert_eq!(textarea.text(), "parked copy");
    handle_key(
        &ctrl(KeyCode::Char('s')),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(textarea.text(), "D");
    assert!(shared.sink.lock().unwrap().drain().is_empty());
}

#[test]
fn uncertain_dispatch_allows_only_an_on_demand_check_of_the_matching_original() {
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    let shared = SharedState::new();
    model.apply(&control(
        "submission_queue_open",
        json!({"activity":"idle","items":[{
            "id":"B","revision":23,"phase":"dispatch-unknown","kind":"prompt",
            "summary":"original","cancellable":true,"editable":true,"steerable":true,
            "viewable":true, "text":"cached copy"
        }]}),
    ));
    assert!(model.queue_focused_hint().contains("v 核对"));
    assert!(!model.queue().can_resume() && !model.queue().can_clear());
    for code in [
        KeyCode::Char('e'),
        KeyCode::Char('x'),
        KeyCode::Char('s'),
        KeyCode::Char('r'),
        KeyCode::Enter,
        KeyCode::Char('v'),
    ] {
        handle_key(&key(code), &shared, &mut textarea, &mut model);
    }
    let actions = shared.sink.lock().unwrap().drain();
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].r#type, "queue-view");
    assert_eq!(actions[0].snapshot_id, Some(23));
    assert!(
        model.presentation().viewer().is_none(),
        "no cached body before checking"
    );
    for (id, revision) in [("C", 23), ("B", 21), ("B", 23)] {
        model.apply(&control(
            "queue_view_load",
            json!({"id":id,"revision":revision,"text":"matching original"}),
        ));
        assert_eq!(
            model.presentation().viewer().is_some(),
            id == "B" && revision == 23
        );
    }
}

#[test]
fn a_long_minimal_queue_keeps_the_selected_row_and_its_actions_on_screen() {
    let mut model = TimelineModel::new();
    model.screen_mode = ScreenMode::Minimal;
    let rows: Vec<_> = (0..25)
        .map(|i| full_prompt(&i.to_string(), &format!("{i:02} row")))
        .collect();
    model.apply(&queue_payload(json!(rows)));
    model.open_queue();
    let mut textarea = TextArea::new();
    let shared = SharedState::new();
    for _ in 0..24 {
        handle_key(&key(KeyCode::Down), &shared, &mut textarea, &mut model);
    }
    let screen = frame(&mut model, 44, 24);
    assert!(
        screen.contains("24 row") && screen.replace(' ', "").contains("e编辑"),
        "{screen}"
    );
    assert!(model.queue().row_rect("24").is_some());
    assert!(model.queue().row_rect("0").is_none());
}
