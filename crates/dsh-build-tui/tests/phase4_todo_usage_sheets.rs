//! Stage 4 — `/todo` and `/usage` as the shared `ModalSheet`.
//!
//! One container contract: rounded border + title, `▲/▼` overflow marks, one
//! footer row with at most four core operations plus `? 更多`, Esc closes, an
//! outside click closes a pure browse sheet, and the real features survive.
//! Evidence is the real `render_frame` pipeline in both screen modes.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use dsh_build_tui::SharedState;
use dsh_build_tui::dto::PresentationEvent;
use dsh_build_tui::terminal::Terminal;
use dsh_build_tui::tui::{TimelineModel, handle_key, render_frame};
use ratatui::TerminalOptions;
use ratatui::Viewport;
use ratatui::layout::Rect;
use serde_json::json;
use xai_ratatui_textarea::TextArea;

/// A frame backend that never writes to a real terminal.
struct FrameBackend {
    buf: ratatui::buffer::Buffer,
}

impl FrameBackend {
    fn new(width: u16, height: u16) -> Self {
        Self {
            buf: ratatui::buffer::Buffer::empty(Rect::new(0, 0, width, height)),
        }
    }

    fn rows(&self) -> Vec<String> {
        (0..self.buf.area.height)
            .map(|y| {
                (0..self.buf.area.width)
                    .map(|x| self.buf[(x, y)].symbol().to_string())
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect()
    }
}

impl std::io::Write for FrameBackend {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl ratatui::backend::Backend for FrameBackend {
    type Error = std::io::Error;

    fn draw<'a, I>(&mut self, content: I) -> std::io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a ratatui::buffer::Cell)>,
    {
        for (x, y, cell) in content {
            if let Some(target) = self.buf.cell_mut((x, y)) {
                *target = cell.clone();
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

    fn get_cursor_position(&mut self) -> std::io::Result<ratatui::layout::Position> {
        Ok(ratatui::layout::Position::new(0, 0))
    }

    fn set_cursor_position<P: Into<ratatui::layout::Position>>(
        &mut self,
        _position: P,
    ) -> std::io::Result<()> {
        Ok(())
    }

    fn clear(&mut self) -> std::io::Result<()> {
        self.buf.reset();
        Ok(())
    }

    fn clear_region(&mut self, _clear_type: ratatui::backend::ClearType) -> std::io::Result<()> {
        self.buf.reset();
        Ok(())
    }

    fn size(&self) -> std::io::Result<ratatui::layout::Size> {
        Ok(self.buf.area.as_size())
    }

    fn window_size(&mut self) -> std::io::Result<ratatui::backend::WindowSize> {
        Ok(ratatui::backend::WindowSize {
            columns_rows: self.buf.area.as_size(),
            pixels: ratatui::layout::Size::new(0, 0),
        })
    }

    fn flush(&mut self) -> std::io::Result<()> {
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

fn control(kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(u32::MAX, kind, payload).with_control(true)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn press(model: &mut TimelineModel, textarea: &mut TextArea, key: KeyEvent) -> Vec<String> {
    let shared = SharedState::new();
    handle_key(&key, &shared, textarea, model);
    shared
        .sink
        .lock()
        .unwrap()
        .drain()
        .into_iter()
        .map(|action| action.r#type)
        .collect()
}

fn frame(model: &mut TimelineModel, width: u16, height: u16) -> Vec<String> {
    frame_rows(model, width, height)
        .into_iter()
        .map(|row| row.chars().filter(|c| !c.is_whitespace()).collect())
        .collect()
}

fn frame_rows(model: &mut TimelineModel, width: u16, height: u16) -> Vec<String> {
    rendered_frame(model, width, height).backend().rows()
}

fn rendered_frame(model: &mut TimelineModel, width: u16, height: u16) -> Terminal<FrameBackend> {
    let mut terminal = Terminal::with_options(
        FrameBackend::new(width, height),
        TerminalOptions {
            viewport: Viewport::Fullscreen,
        },
    )
    .expect("terminal");
    let mut textarea = TextArea::new();
    let mut state = xai_ratatui_textarea::TextAreaState::default();
    render_frame(&mut terminal, model, &mut textarea, &mut state, true).expect("frame");
    terminal
}

fn model_with_todos(count: usize) -> TimelineModel {
    let mut model = TimelineModel::new();
    model.apply(&PresentationEvent::new(
        1,
        "todo_write",
        json!({ "todos": (0..count)
            .map(|i| json!({ "content": format!("任务{i}"), "status": "pending" }))
            .collect::<Vec<_>>() }),
    ));
    model
}

#[test]
fn slash_todo_opens_the_shared_sheet_not_a_dock() {
    let mut model = model_with_todos(2);
    assert!(!model.todo_panel_open(), "data never opens the surface");
    model.apply(&control("todo_open", json!({})));
    assert!(model.todo_panel_open());
    assert!(model.todo_sheet_open());
    assert!(model.todo_focused(), "the sheet owns the keyboard");

    let rows = frame(&mut model, 100, 30);
    let screen = rows.join("\n");
    assert!(screen.contains("待办清单"), "{screen}");
    assert!(
        screen.contains("任务0") && screen.contains("任务1"),
        "{screen}"
    );
    // One-row footer with `? 更多` (the shared chrome owns it).
    let footer = rows
        .iter()
        .find(|row| row.contains("?更多"))
        .unwrap_or_else(|| panic!("footer row renders: {rows:?}"));
    assert!(footer.contains("Enter全文"), "{footer:?}");
    assert!(
        footer.contains("Esc 收起") || footer.contains("Esc收起"),
        "{footer:?}"
    );
}

#[test]
fn todo_sheet_question_mark_expands_help_and_esc_closes() {
    let mut model = model_with_todos(3);
    model.apply(&control("todo_open", json!({})));
    let mut textarea = TextArea::new();
    // Empty query: `?` expands the sheet help instead of typing.
    press(&mut model, &mut textarea, key(KeyCode::Char('?')));
    assert_eq!(
        model.sheet_help_for_test(),
        Some("todo"),
        "the sheet help layer is open"
    );
    press(&mut model, &mut textarea, key(KeyCode::Esc));
    assert_eq!(model.sheet_help_for_test(), None, "Esc closes the help");
    assert!(model.todo_sheet_open(), "the sheet itself stays open");
    press(&mut model, &mut textarea, key(KeyCode::Esc));
    assert!(!model.todo_sheet_open(), "the next Esc closes the sheet");
}

#[test]
fn a_non_empty_todo_query_records_a_literal_question_mark() {
    let mut model = model_with_todos(3);
    model.apply(&control("todo_open", json!({})));
    let mut textarea = TextArea::new();
    // Open the filter bar and type a real query, then a literal `?`.
    press(&mut model, &mut textarea, key(KeyCode::Char('f')));
    for ch in ['a', 'b'] {
        press(&mut model, &mut textarea, key(KeyCode::Char(ch)));
    }
    assert_eq!(model.presentation().todo().query(), "ab");
    press(&mut model, &mut textarea, key(KeyCode::Char('?')));
    assert_eq!(
        model.presentation().todo().query(),
        "ab?",
        "non-empty queries keep a literal question mark"
    );
    assert_eq!(model.sheet_help_for_test(), None);
}

#[test]
fn todo_sheet_shows_overflow_marks_and_keeps_the_selection_visible() {
    let mut model = model_with_todos(40);
    model.apply(&control("todo_open", json!({})));
    let rows = frame(&mut model, 80, 24);
    let screen = rows.join("\n");
    assert!(screen.contains('▼'), "below-overflow mark: {screen}");
    assert!(!screen.contains('▲'), "nothing hidden above yet: {screen}");

    let mut textarea = TextArea::new();
    for _ in 0..30 {
        press(&mut model, &mut textarea, key(KeyCode::Down));
    }
    let rows = frame(&mut model, 80, 24);
    let screen = rows.join("\n");
    assert!(screen.contains('▲'), "above-overflow mark: {screen}");
    assert!(
        screen.contains("任务30"),
        "the selected row stays in the window: {screen}"
    );
}

#[test]
fn live_todo_progress_yields_to_the_explicit_sheet_and_returns_after_esc() {
    for mode in ["fullscreen", "minimal"] {
        let mut model = TimelineModel::new();
        model.apply(&control("screen_mode", json!({"mode":mode})));
        model.apply(&PresentationEvent::new(1, "turn", json!({"turn":1})));
        model.apply(&PresentationEvent::new(
            2,
            "todo_write",
            json!({
                "todos":[{"content":"任务0","status":"pending"}]
            }),
        ));
        let mut textarea = TextArea::new();
        for (width, height) in [(120, 40), (80, 24), (60, 20)] {
            let screen = frame(&mut model, width, height).join("\n");
            assert_eq!(screen.matches("Todo").count(), 1, "{screen}");
            assert!(!screen.contains("任务0") && !model.todo_focused());
        }
        model.apply(&control("todo_open", json!({})));
        let screen = frame(&mut model, 60, 20).join("\n");
        assert!(model.todo_sheet_open() && model.todo_focused());
        assert!(
            screen.contains("待办清单") && screen.contains("任务0"),
            "{screen}"
        );
        assert!(!screen.contains("Todo · "), "{screen}");
        assert!(
            screen.contains("Esc 收起") || screen.contains("Esc收起"),
            "{screen}"
        );
        press(&mut model, &mut textarea, key(KeyCode::Esc));
        assert!(!model.todo_sheet_open() && !model.todo_focused());
        assert!(frame(&mut model, 60, 20).join("\n").contains("Todo"));
        model.apply(&PresentationEvent::new(
            3,
            "turn",
            json!({"turn":1,"reason":{"kind":"cancelled"}}),
        ));
        assert!(!frame(&mut model, 60, 20).join("\n").contains("Todo · "));
        assert_eq!(model.presentation().todo().items()[0].content, "任务0");
        model.apply(&PresentationEvent::new(4, "turn", json!({"turn":2})));
        assert!(model.presentation().todo().items().is_empty());
    }
}

#[test]
fn minimal_sheet_help_and_search_follow_the_same_contract() {
    let mut model = model_with_todos(3);
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    model.apply(&control("todo_open", json!({})));
    let mut textarea = TextArea::new();
    press(&mut model, &mut textarea, key(KeyCode::Char('?')));
    assert_eq!(model.sheet_help_for_test(), Some("todo"));
    let rows = frame(&mut model, 80, 24);
    let screen = rows.join("\n");
    assert!(
        screen.contains("复制") || screen.contains("筛选"),
        "{screen}"
    );
    press(&mut model, &mut textarea, key(KeyCode::Esc));
    assert_eq!(model.sheet_help_for_test(), None);
    assert!(model.todo_sheet_open());
    // `/` opens the in-sheet search bar, exactly like Fullscreen.
    press(&mut model, &mut textarea, key(KeyCode::Char('/')));
    press(&mut model, &mut textarea, key(KeyCode::Char('任')));
    assert_eq!(model.presentation().todo().query(), "任");
    press(&mut model, &mut textarea, key(KeyCode::Esc));
    assert_eq!(
        model.presentation().todo().query(),
        "",
        "Esc clears the bar"
    );
    assert!(model.todo_sheet_open(), "and keeps the sheet");
}

#[test]
fn usage_is_a_sheet_with_one_footer_and_question_mark_help() {
    let mut model = TimelineModel::new();
    model.apply(&PresentationEvent::new(
        1,
        "status_snapshot",
        json!({
            "values": {
                "model": "deepseek-chat",
                "tokensIn": 1200,
                "tokensOut": 400,
                "contextPct": 30,
            }
        }),
    ));
    model.open_usage();
    let rows = frame(&mut model, 100, 30);
    let screen = rows.join("\n");
    assert!(screen.contains("用量"), "sheet title: {screen}");
    let footer = rows
        .iter()
        .find(|row| row.contains("?更多"))
        .unwrap_or_else(|| panic!("shared footer renders: {rows:?}"));
    assert!(footer.contains("Esc关闭"), "{footer:?}");

    let mut textarea = TextArea::new();
    press(&mut model, &mut textarea, key(KeyCode::Char('?')));
    assert_eq!(model.sheet_help_for_test(), Some("usage"));
    press(&mut model, &mut textarea, key(KeyCode::Esc));
    assert_eq!(model.sheet_help_for_test(), None);
    assert!(model.usage_open(), "help Esc keeps the sheet");
    press(&mut model, &mut textarea, key(KeyCode::Esc));
    assert!(!model.usage_open(), "the next Esc closes /usage");
}

#[test]
fn todo_and_usage_sheets_fit_60x20() {
    for usage in [false, true] {
        let mut model = model_with_todos(20);
        if usage {
            model.open_usage();
        } else {
            model.apply(&control("todo_open", json!({})));
        }
        let rows = frame(&mut model, 60, 20);
        assert_eq!(rows.len(), 20, "no overflow");
        let screen = rows.join("\n");
        assert!(
            screen.contains(if usage { "用量" } else { "待办清单" }),
            "{screen}"
        );
        assert!(
            rows.iter().any(|row| if usage {
                row.contains("Esc关闭") || row.contains("Escclose")
            } else {
                row.contains("Esc 收起") || row.contains("Esc收起")
            }),
            "footer stays reachable at 60x20: {rows:?}"
        );
        assert!(
            rows.iter()
                .any(|row| row.contains("?更多") || row.contains("?more")),
            "`? 更多` stays reachable at 60x20: {rows:?}"
        );
    }
}

#[test]
fn enter_on_a_truncated_row_opens_the_shared_reader_from_the_sheet() {
    let body = "溢流夹具行宽校验用例".repeat(16) + "尾锚";
    let mut model = TimelineModel::new();
    model.apply(&PresentationEvent::new(
        1,
        "todo_write",
        json!({ "todos": [{ "content": body, "status": "pending" }] }),
    ));
    model.apply(&control("todo_open", json!({})));
    // Paint the sheet at 60x40 (a narrow window with a truncated row).
    let _ = frame(&mut model, 60, 40);
    assert!(
        model.presentation().todo().selected_truncated(),
        "the long row is truncated inside the sheet"
    );
    let mut textarea = TextArea::new();
    let actions = press(&mut model, &mut textarea, key(KeyCode::Enter));
    assert!(actions.is_empty(), "the view opens locally: {actions:?}");
    let viewer = model.presentation().viewer().expect("reader opened");
    assert!(
        viewer.detached,
        "todo full text uses the shared detached reader"
    );
    assert_eq!(
        model.presentation().viewer_copy_text().as_deref(),
        Some(body.as_str())
    );
}

#[test]
fn enter_opens_the_reader_after_a_copy_toast_and_a_resize() {
    let body = "溢流夹具行宽校验用例".repeat(16) + "尾锚";
    let mut model = TimelineModel::new();
    model.apply(&PresentationEvent::new(
        1,
        "todo_write",
        json!({ "todos": [
            { "content": "短任务", "status": "completed" },
            { "content": body, "status": "pending" },
        ] }),
    ));
    model.apply(&control("todo_open", json!({})));
    let _ = frame(&mut model, 130, 40);
    let mut textarea = TextArea::new();
    press(&mut model, &mut textarea, key(KeyCode::Char('G')));
    let copy = press(&mut model, &mut textarea, key(KeyCode::Char('y')));
    assert_eq!(copy, vec!["copy"]);
    // The host answers the copy with a toast, exactly like production.
    model.apply(&control(
        "command_result",
        json!({ "text": "已复制 · 待办项", "outcome": "success" }),
    ));
    let _ = frame(&mut model, 60, 40);
    assert!(model.todo_focused(), "the sheet keeps the keyboard");
    let actions = press(&mut model, &mut textarea, key(KeyCode::Enter));
    assert!(actions.is_empty(), "{actions:?}");
    assert!(
        model.presentation().viewer().is_some(),
        "Enter opens the reader after a copy toast and a resize"
    );
}

#[test]
fn the_todo_leg_key_sequence_still_opens_the_reader() {
    // Replays the acceptance leg's key order: open, move, hide/show, gg/G,
    // search/filter bars, copy, then Enter.
    let body = "溢流夹具行宽校验用例".repeat(16) + "尾锚";
    let mut model = model_with_todos(0);
    model.apply(&PresentationEvent::new(
        2,
        "todo_write",
        json!({ "todos": [
            { "content": "完成甲", "status": "completed" },
            { "content": "进行甲", "status": "in_progress" },
            { "content": body.clone(), "status": "pending" },
        ] }),
    ));
    model.open_todo_panel();
    let mut textarea = TextArea::new();
    let mut press_all = |model: &mut TimelineModel, keys: &[KeyCode]| {
        for code in keys {
            press(model, &mut textarea, key(*code));
        }
    };
    press_all(&mut model, &[KeyCode::Char('L')]);
    press_all(&mut model, &[KeyCode::Down, KeyCode::Down]);
    press_all(&mut model, &[KeyCode::Char('h'), KeyCode::Char('h')]);
    press_all(&mut model, &[KeyCode::Char('g'), KeyCode::Char('g')]);
    press_all(&mut model, &[KeyCode::Char('G')]);
    press_all(&mut model, &[KeyCode::Char('/')]);
    press_all(&mut model, &[KeyCode::Char('验'), KeyCode::Enter]);
    press_all(&mut model, &[KeyCode::Char('n'), KeyCode::Char('N')]);
    press_all(&mut model, &[KeyCode::Esc]);
    press_all(&mut model, &[KeyCode::Char('f')]);
    press_all(&mut model, &[KeyCode::Char('验'), KeyCode::Esc]);
    press_all(
        &mut model,
        &[KeyCode::Char('/'), KeyCode::Char('验'), KeyCode::Esc],
    );
    press_all(&mut model, &[KeyCode::Char('y')]);
    model.apply(&control(
        "command_result",
        json!({ "text": "已复制 · 待办项", "outcome": "success" }),
    ));
    press_all(&mut model, &[KeyCode::Char('G')]);
    assert!(model.todo_focused(), "focus survives the leg sequence");
    let _ = frame(&mut model, 130, 40);
    let actions = press(&mut model, &mut textarea, key(KeyCode::Enter));
    assert!(actions.is_empty(), "{actions:?}");
    assert!(
        model.presentation().viewer().is_some(),
        "Enter opens the reader after the full leg sequence; hint={:?}",
        model.presentation().todo().input_mode()
    );
}

#[test]
fn slash_todo_is_idempotent_in_both_layouts() {
    for mode in ["fullscreen", "minimal"] {
        let mut model = model_with_todos(2);
        model.apply(&control("screen_mode", json!({ "mode": mode })));
        let mut textarea = TextArea::new();
        for _ in 0..2 {
            model.apply(&control("todo_open", json!({})));
            assert!(model.todo_sheet_open() && model.todo_focused(), "{mode}");
        }
        let ctrl_t = KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL);
        assert!(press(&mut model, &mut textarea, ctrl_t).is_empty());
        assert!(
            model.todo_sheet_open() && model.todo_focused(),
            "sheet owns the key"
        );
        press(&mut model, &mut textarea, key(KeyCode::Esc));
        assert!(!model.todo_sheet_open(), "{mode}");
    }
}

#[test]
fn scoped_help_selection_copy_is_localized_and_model_specific() {
    use dsh_build_tui::i18n::{Locale, set_locale};

    for (locale, item, model_only, details) in [
        (
            Locale::Zh,
            "选择条目",
            "本页操作·选择模型",
            "Ctrl+O查看详情",
        ),
        (
            Locale::En,
            "Selectitem",
            "Pageactions·Selectmodel",
            "Ctrl+OViewdetails",
        ),
    ] {
        set_locale(locale);
        let cases = [
            ("todo_open", json!({})),
            (
                "resume_picker",
                json!({"sessions":[{"sessionId":"a","title":"Row"}]}),
            ),
            (
                "settings_picker",
                json!({"fields":[{"id":"thinking","label":"Thinking","kind":"bool","value":true}]}),
            ),
            (
                "display_picker",
                json!({"catalog":{"groups":[{"id":"main","items":[{"id":"thinking","label":"Thinking"}]}]}}),
            ),
            (
                "login_attempt",
                json!({"phase":"listing","title":"Login","revision":1,
                "list":{"rows":[{"id":"a","label":"Account","kind":"account"}]}}),
            ),
            (
                "model_picker",
                json!({"stage":"flat","revision":1,
                "models":[{"provider":"p","id":"m","name":"Model"}],
                "current":{"provider":"p","model":"m"}}),
            ),
            (
                "agent_preset_picker",
                json!({"defaultId":"p","defaultOnly":false,
                "window":{"sessionId":"parent","generation":1},
                "rows":[{"id":"p","name":"Preset","description":"Description"}]}),
            ),
            ("usage", json!({})),
        ];
        for (event, payload) in cases {
            let mut model = model_with_todos(2);
            model.apply(&control(event, payload));
            let mut textarea = TextArea::new();
            press(&mut model, &mut textarea, key(KeyCode::Char('?')));
            let page = frame(&mut model, 120, 40).join("\n");
            assert!(
                model.sheet_help_for_test().is_some(),
                "{locale:?} {event}: {page}"
            );
            assert_eq!(
                page.contains(model_only),
                event == "model_picker",
                "{event}: {page}"
            );
            if event == "model_picker" {
                assert!(page.contains(details) && !page.contains("Ctrl+L"), "{page}");
            }
            assert_eq!(
                page.contains(item),
                !matches!(event, "model_picker" | "usage"),
                "{event}: {page}"
            );
        }
    }
}

#[test]
fn team_help_footer_and_keyboard_agree_with_the_selected_row() {
    let mut model = TimelineModel::new();
    model.apply(&control("work_surface_snapshot", json!({
        "sessionId":"parent", "generation":1, "revision":1, "initial":false,
        "subagents":[{"id":"member-7","kind":"child","mode":"continuable","label":"Member"}],
        "jobs":[
            {"id":"job-12","kind":"bash","label":"Active command","owner":"parent","scope":"current","status":"running","detail":"Active detail witness"},
            {"id":"job-13","kind":"bash","label":"Finished command","owner":"parent","scope":"record","status":"completed","detail":"Finished detail witness"}
        ],
        "team":{"available":true,"enabled":true,"saving":false,
                "mode":{"revision":1,"profile":"demo","access":"available","stage":"idle"},"tasks":[
            {"id":"task-1","subject":"Task with owner","description":"Task detail witness",
             "status":"pending","ready":true,"blockedBy":[],"ownerId":"member-7","writeScopeWarnings":[]},
            {"id":"task-2","subject":"Task without owner","description":"Other detail",
             "status":"pending","ready":true,"blockedBy":[],"writeScopeWarnings":[]}
        ]}
    })));
    let mut textarea = TextArea::new();
    let ctrl = |ch| KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL);
    let more = key(KeyCode::Char('?'));
    press(&mut model, &mut textarea, ctrl('t'));
    let text = frame(&mut model, 120, 40).join("\n");
    assert!(
        text.contains("m关闭Team") && text.contains("Enter查看记录"),
        "{text}"
    );
    press(&mut model, &mut textarea, more);
    let text = frame(&mut model, 120, 40).join("\n");
    assert!(
        text.contains("选择条目") && !text.contains("跳转到负责成员"),
        "{text}"
    );
    press(&mut model, &mut textarea, key(KeyCode::Esc));

    press(&mut model, &mut textarea, key(KeyCode::Tab));
    press(&mut model, &mut textarea, key(KeyCode::Char('m')));
    assert!(
        !frame_rows(&mut model, 120, 40)
            .join("\n")
            .contains("关闭Team？")
    );
    press(&mut model, &mut textarea, more);
    let text = frame(&mut model, 120, 40).join("\n");
    assert!(
        text.contains("跳转到负责成员") && !text.contains("关闭Team"),
        "{text}"
    );
    press(&mut model, &mut textarea, key(KeyCode::Esc));
    assert_eq!(
        press(&mut model, &mut textarea, ctrl('o')),
        ["subagent-transcript-open"]
    );
    press(&mut model, &mut textarea, key(KeyCode::Down));
    press(&mut model, &mut textarea, more);
    assert!(
        !frame_rows(&mut model, 120, 40)
            .join("\n")
            .contains("跳转到负责队友")
    );
    press(&mut model, &mut textarea, key(KeyCode::Esc));

    press(&mut model, &mut textarea, key(KeyCode::Tab));
    let text = frame(&mut model, 120, 40).join("\n");
    assert!(
        text.contains("Enter详情") && text.contains("Ctrl+X按ID中断"),
        "{text}"
    );
    press(&mut model, &mut textarea, key(KeyCode::Enter));
    let text = frame(&mut model, 120, 40).join("\n");
    assert!(
        text.contains("Activedetailwitness") && text.contains("job-12"),
        "{text}"
    );
    assert_eq!(press(&mut model, &mut textarea, ctrl('x')), ["job-kill"]);
    // Down scrolls the open detail body without switching the selected object.
    press(&mut model, &mut textarea, key(KeyCode::Down));
    let text = frame(&mut model, 120, 40).join("\n");
    assert!(
        text.contains("Esc返回") && text.contains("Activedetailwitness"),
        "{text}"
    );
    press(&mut model, &mut textarea, key(KeyCode::Esc));
    press(&mut model, &mut textarea, key(KeyCode::Down));
    let text = frame(&mut model, 120, 40).join("\n");
    assert!(
        text.contains("Enter详情") && !text.contains("Ctrl+X按ID中断"),
        "{text}"
    );
    assert!(press(&mut model, &mut textarea, ctrl('x')).is_empty());
    press(&mut model, &mut textarea, key(KeyCode::Enter));
    assert!(
        frame(&mut model, 120, 40)
            .join("\n")
            .contains("Finisheddetailwitness")
    );
}

#[test]
fn team_history_headers_do_not_consume_member_navigation_steps() {
    let mut model = TimelineModel::new();
    let members: Vec<_> = (1..=12).map(|i| json!({
        "id":format!("child-{i}"),"kind":"child","mode":"continuable","canSend":true,"label":format!("Member-{i:02}"),
        "residency":if i <= 2 {"resident"} else {"exited"},
        "turn":if i == 1 {"output"} else {"idle"}
    })).collect();
    model.apply(&control("work_surface_snapshot", json!({
        "sessionId":"parent","generation":1,"revision":1,"initial":false,"jobs":[],"subagents":members,
        "team":{"available":true,"enabled":true,"saving":false,"tasks":[],"capacity":{"running":2,"limit":8}}
    })));
    let mut editor = TextArea::new();
    press(
        &mut model,
        &mut editor,
        KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL),
    );
    let wide = frame(&mut model, 130, 40).join("\n");
    for expected in [
        "驻留中(2)",
        "已退出(10)",
        "●●○○○○○○",
        "还能派6位",
        "输出中",
        "空闲",
        "共12名成员",
        "2/8",
    ] {
        assert!(wide.contains(expected), "{wide}");
    }
    let rows = frame_rows(&mut model, 130, 40);
    let row = |text: &str| {
        rows.iter()
            .position(|line| line.replace(' ', "").contains(text))
            .unwrap_or_else(|| panic!("{text} {rows:?}"))
    };
    assert_eq!(row("还能派"), row("共享任务") + 1);
    assert_eq!(row("还能派"), row("2/8"));
    assert_eq!(row("共12名成员"), row("Team"));
    assert_eq!(row("驻留中(2)"), row("Member-01") - 1);
    assert_eq!(row("已退出(10)"), row("Member-02") + 1);
    assert_eq!(row("Member-03"), row("已退出(10)") + 1);
    let selected = &rows[row("Member-01")];
    let selected_clean = selected.replace(' ', "");
    assert!(
        selected_clean.contains("▎")
            && selected_clean.contains("Member-01")
            && selected_clean.ends_with("输出中·可续聊│"),
        "{selected}"
    );
    assert!(!selected_clean.contains("[驻留"), "{selected}");
    let idle = rows[row("Member-02")].replace(' ', "");
    assert!(idle.contains("空闲") && !idle.contains("可继续"), "{idle}");
    let exited = rows[row("Member-03")].replace(' ', "");
    assert!(
        exited.contains("×")
            && !exited.contains("空闲")
            && !exited.contains("可继续")
            && !exited.contains("一次性"),
        "{exited}"
    );
    for banned in [
        "当前在内存",
        "仅会话活动",
        "Session activity only",
        "未确认",
        "未驻留",
        "可继续",
        "一次性",
        "resume",
    ] {
        assert!(!wide.contains(banned), "{banned} still visible: {wide}");
    }
    press(&mut model, &mut editor, key(KeyCode::Char('h')));
    let folded = frame(&mut model, 130, 40).join("\n");
    assert!(
        folded.contains("共12名成员")
            && folded.contains("已退出(10)")
            && folded.replace(' ', "").contains("h展开")
            && !folded.contains("Member-03"),
        "{folded}"
    );
    press(&mut model, &mut editor, key(KeyCode::Char('h')));
    use dsh_build_tui::i18n::{Locale, set_locale};
    set_locale(Locale::En);
    let tiny = frame(&mut model, 44, 7).join("\n").replace(' ', "");
    set_locale(Locale::Zh);
    assert!(
        tiny.contains("Members")
            && tiny.contains("free6")
            && tiny.contains("Resident(2)")
            && tiny.contains("Streaming")
            && tiny.contains("EnterChat")
            && tiny.contains("hHide")
            && tiny.contains("Escclose")
            && tiny.contains("Tab")
            && tiny.contains("?"),
        "{tiny}"
    );
    for i in 1..=12 {
        let tiny = frame(&mut model, 44, 7).join("\n");
        assert!(tiny.contains(&format!("▎Member-{i:02}")), "{tiny}");
        press(&mut model, &mut editor, key(KeyCode::Down));
    }
    press(&mut model, &mut editor, key(KeyCode::Char('h')));
    let hidden = frame(&mut model, 44, 12).join("\n");
    assert!(
        hidden.contains("2/2") && hidden.contains("已退出(10)") && !hidden.contains("Member-03"),
        "{hidden}"
    );
}

#[test]
fn team_capacity_is_independent_of_residency_and_selection() {
    let mut model = TimelineModel::new();
    let mut editor = TextArea::new();
    for (revision, capacity, expected) in [
        (1, json!(null), "名额未确认"),
        (2, json!({"running":8,"limit":8}), "已满·暂不能再派"),
        (3, json!({"running":5,"limit":3}), "超额2位·暂不能再派"),
        (4, json!({"running":35,"limit":100}), "████░░░░░░还能派65位"),
    ] {
        let mut members = vec![
            json!({"id":"a","kind":"child","label":"第一个","residency":"exited","mode":"continuable"}),
            json!({"id":"b","kind":"child","label":"很长的名字LongName".repeat(10),"residency":"exited","mode":"one-shot"}),
        ];
        if revision > 1 {
            members.reverse();
        }
        model.apply(&control("work_surface_snapshot",json!({
            "sessionId":"parent","generation":1,"revision":revision,"initial":false,"jobs":[],"subagents":members,
            "team":{"available":true,"enabled":true,"saving":false,"tasks":[],"capacity":capacity}
        })));
        if revision == 1 {
            press(
                &mut model,
                &mut editor,
                KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL),
            );
            press(&mut model, &mut editor, key(KeyCode::End));
        }
        let rows = frame(&mut model, 130, 40);
        let text = rows.join("\n");
        assert!(
            text.contains(expected) && text.contains("已退出(2)") && !text.contains("驻留("),
            "{text}"
        );
        assert!(
            rows.iter().any(|r| {
                let line = r.replace(' ', "");
                line.contains("▎×很长")
                    && line.contains("…一次性·只读│")
                    && !line.contains("可续聊")
                    && !line.contains("空闲")
                    && !line.contains("运行中")
            }),
            "{text}"
        );
        for banned in ["[已退出]", "可继续", "[未确认]", "仅会话活动"] {
            assert!(!text.contains(banned), "{banned}: {text}");
        }
        if revision == 1 {
            assert!(!text.contains("还能派"), "{text}");
        }
        if revision == 3 {
            assert!(
                text.contains("●●●│●●") && text.contains("已占5/上限3"),
                "{text}"
            );
        }
    }
}

#[test]
fn compact_team_members_fill_available_width_in_both_languages() {
    use dsh_build_tui::i18n::{Locale, set_locale};
    for locale in [Locale::Zh, Locale::En] {
        set_locale(locale);
        for count in [12, 0] {
            let mut model = TimelineModel::new();
            let members: Vec<_> = (0..count).map(|i| json!({
                "id":format!("c{i}"), "kind":"child", "label":format!("M{i}"), "mode":"continuable",
                "residency":if i < 2 {"resident"} else {"exited"}, "turn":"idle"
            })).collect();
            model.apply(&control("work_surface_snapshot", json!({
                "sessionId":"parent","generation":1,"revision":1,"initial":false,"jobs":[],"subagents":members,
                "team":{"available":true,"enabled":true,"saving":false,"tasks":[]}
            })));
            let mut editor = TextArea::new();
            press(
                &mut model,
                &mut editor,
                KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL),
            );
            for key_code in [KeyCode::Home, KeyCode::End, KeyCode::Char('h')] {
                press(&mut model, &mut editor, key(key_code));
                for (width, height, margin) in [(44, 7, 0), (44, 12, 0), (56, 12, 2)] {
                    let rows = frame_rows(&mut model, width, height);
                    let top = rows.iter().position(|r| r.contains("╭ Team")).unwrap();
                    let bottom = rows.iter().position(|r| r.contains('╰')).unwrap();
                    for row in &rows[top..=bottom] {
                        let cells: Vec<_> = row.chars().collect();
                        assert!(
                            matches!(cells.get(margin), Some('╭' | '│' | '╰'))
                                && matches!(
                                    cells.get(width as usize - 1 - margin),
                                    Some('╮' | '│' | '▏' | '╯')
                                ),
                            "{}",
                            rows.join("\n")
                        );
                    }
                }
                if count == 0 {
                    break;
                }
            }
        }
    }
    set_locale(Locale::Zh);
}

#[test]
fn team_compact_keeps_names_capacity_and_group_context() {
    use dsh_build_tui::i18n::{Locale, set_locale};
    for language in [Locale::En, Locale::Zh] {
        set_locale(language);
        let mut model = TimelineModel::new();
        let members: Vec<_> = (1..=12)
            .map(|i| {
                json!({
                    "id": format!("child{i}"), "kind":"child", "mode":"continuable",
                    "label": format!("M{i:02}"), "turn":"idle",
                    "residency": if i<=2 {"resident"} else {"exited"}
                })
            })
            .collect();
        model.apply(&control(
            "work_surface_snapshot",
            json!({
                "sessionId":"parent","generation":1,"revision":1,"initial":false,
                "jobs":[],"subagents":members,"team":{"available":true,"enabled":true,
                "saving":false,"tasks":[],"capacity":{"running":2,"limit":8}}
            }),
        ));
        let mut editor = TextArea::new();
        press(
            &mut model,
            &mut editor,
            KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL),
        );
        for height in [7, 12] {
            press(&mut model, &mut editor, key(KeyCode::Home));
            let top = frame(&mut model, 44, height).join("\n");
            let group = if language == Locale::Zh {
                "驻留中"
            } else {
                "Resident"
            };
            let exited = if language == Locale::Zh {
                "已退出"
            } else {
                "Exited"
            };
            assert!(
                top.contains(group)
                    && top.contains("(2)")
                    && top.contains("M01")
                    && top.contains("M02")
                    && top.contains("1/12")
                    && top.contains("2/8"),
                "{top}"
            );
            if height == 7 {
                assert!(top.contains(exited) && !top.contains("M03"), "{top}");
            } else {
                assert!(
                    top.contains(exited) && top.contains("M03") && !top.contains("M12"),
                    "{top}"
                );
            }
            press(&mut model, &mut editor, key(KeyCode::End));
            let end = frame(&mut model, 44, height).join("\n");
            let end_clean = end.replace(' ', "");
            assert!(
                end_clean.contains("▎")
                    && end_clean.contains("M12")
                    && end_clean.contains(&format!("{exited}·")),
                "selected M12 stays visible with scrolled-off group context: {end}"
            );
            assert!(
                !end_clean.contains("(10)"),
                "the group header itself scrolled away: {end}"
            );
            for _ in 0..9 {
                press(&mut model, &mut editor, key(KeyCode::Up));
                frame(&mut model, 44, height);
            }
            let up = frame(&mut model, 44, height).join("\n");
            assert!(
                up.replace(' ', "").contains("▎") && up.contains("M03") && up.contains(exited),
                "{up}"
            );
        }
        press(&mut model, &mut editor, key(KeyCode::Home));
        for code in [KeyCode::Down, KeyCode::Char('h')] {
            press(&mut model, &mut editor, key(code));
            let tiny = frame(&mut model, 24, 7).join("\n");
            assert!(
                tiny.contains("2/8") && tiny.contains("M01") && tiny.contains("▎M02"),
                "{tiny}"
            );
        }
    }
    set_locale(Locale::Zh);
}

#[test]
fn team_focus_ratios_stay_whole_at_the_last_member() {
    let mut model = TimelineModel::new();
    let mut editor = TextArea::new();
    let members: Vec<_> = (1..=12)
        .map(|i| {
            json!({
                "id":format!("c{i}"),"kind":"child","label":format!("M{i:02}"),"mode":"continuable",
                "residency":"resident","turn":"idle"
            })
        })
        .collect();
    for (rev, (running, limit)) in [(10, 10u32), (10, 11), (12, 12), (2, 100), (2, u32::MAX)]
        .into_iter()
        .enumerate()
    {
        model.apply(&control("work_surface_snapshot",json!({
            "sessionId":"parent","generation":1,"revision":rev+1,"initial":false,"jobs":[],"subagents":members,
            "team":{"available":true,"enabled":true,"saving":false,"tasks":[],"capacity":{"running":running,"limit":limit}}
        })));
        if rev == 0 {
            press(
                &mut model,
                &mut editor,
                KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL),
            );
        }
        press(&mut model, &mut editor, key(KeyCode::End));
        for width in [24, 25] {
            let text = frame_rows(&mut model, width, 7).join("\n");
            let title = text.lines().find(|s| s.contains("Tab")).unwrap();
            assert!(
                title.contains("12/12")
                    && title.contains("Tab ?")
                    && text
                        .split_once("Tab")
                        .unwrap()
                        .1
                        .contains(&format!("{running}/{limit}"))
                    && text.contains("▎ M12"),
                "{text}"
            );
        }
    }
}

#[test]
fn team_focus_off_and_help_fit_the_smallest_panel() {
    use dsh_build_tui::i18n::{Locale, set_locale};
    for (locale, prompt, enable) in [
        (Locale::En, "Enter or m to enable", "Enable"),
        (Locale::Zh, "Enter 或 m 开启", "开启"),
    ] {
        set_locale(locale);
        let mut model = TimelineModel::new();
        let mut editor = TextArea::new();
        model.apply(&control("work_surface_snapshot",json!({
            "sessionId":"parent","generation":1,"revision":1,"initial":false,"jobs":[],"subagents":[],
            "team":{"available":true,"enabled":false,"saving":false,"tasks":[],
                    "mode": {"revision": 1, "profile": "demo", "access": "available", "stage": "idle"},}
        })));
        press(
            &mut model,
            &mut editor,
            KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL),
        );
        for width in [24, 35, 36] {
            let text = frame(&mut model, width, 7).join("\n");
            assert!(text.contains(&prompt.replace(' ', "")), "{text}");
        }
        press(&mut model, &mut editor, key(KeyCode::Char('?')));
        let help = frame(&mut model, 24, 7).join("\n");
        assert!(
            help.contains(&format!("Enter{enable}")) && help.contains(&format!("m{enable}")),
            "{help}"
        );
    }
    set_locale(Locale::Zh);
}

#[test]
fn team_focus_help_tracks_saving() {
    let mut model = TimelineModel::new();
    let mut editor = TextArea::new();
    for (revision, saving) in [(1, false), (2, true), (3, false)] {
        model.apply(&control("work_surface_snapshot",json!({
            "sessionId":"parent","generation":1,"revision":revision,"initial":false,"jobs":[],"subagents":[],
            "team":{"available":true,"enabled":true,"saving":saving,"tasks":[],"capacity":{"running":0,"limit":8}}
        })));
        if revision == 1 {
            press(
                &mut model,
                &mut editor,
                KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL),
            );
        }
        let text = frame_rows(&mut model, 24, 7).join("\n");
        assert_eq!(text.contains("Tab ?"), !saving, "{text}");
        if saving {
            press(&mut model, &mut editor, key(KeyCode::Char('?')));
            assert_eq!(frame_rows(&mut model, 24, 7).join("\n"), text);
        }
    }
}

#[test]
fn team_visible_help_consumes_the_key_that_dismisses_it_during_save() {
    let ctrl = |ch| KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL);
    for (input, expected) in [
        (key(KeyCode::Enter), "subagent-transcript-open"),
        (ctrl('x'), "subagent-interrupt"),
    ] {
        let mut model = TimelineModel::new();
        let mut editor = TextArea::new();
        let snapshot = |revision, saving| {
            control(
                "work_surface_snapshot",
                json!({
                    "sessionId":"parent","generation":1,"revision":revision,"initial":false,"jobs":[],
                    "subagents":[{"id":"c1","kind":"child","label":"M01","mode":"continuable",
                    "activity":"running","residency":"resident","turn":"output","canSend":true,"canStop":true}],
                    "team":{"available":true,"enabled":true,"saving":saving,"tasks":[],
                            "mode": {"revision": revision, "profile": "demo", "access": "available", "stage": "idle"},}
                }),
            )
        };
        model.apply(&snapshot(1, false));
        press(&mut model, &mut editor, ctrl('t'));
        press(&mut model, &mut editor, key(KeyCode::Char('m')));
        assert_eq!(
            press(&mut model, &mut editor, key(KeyCode::Enter)),
            ["team-mode"]
        );
        press(&mut model, &mut editor, key(KeyCode::Esc));
        press(&mut model, &mut editor, key(KeyCode::Char('?')));
        model.apply(&snapshot(2, true));
        let pending = frame(&mut model, 44, 12).join("\n");
        assert!(
            pending.contains("Ctrl+X") && !pending.contains("M01"),
            "{pending}"
        );
        let actions = press(&mut model, &mut editor, input);
        assert!(actions.is_empty(), "{actions:?}");
        let list = frame(&mut model, 44, 12).join("\n");
        // The live member retains its stop shortcut after the help overlay closes.
        assert!(list.contains("M01") && list.contains("Ctrl+X"), "{list}");
        assert_eq!(press(&mut model, &mut editor, input), [expected]);
    }
}

#[test]
fn team_member_text_keeps_contrast_on_both_sides_of_the_selection() {
    use dsh_build_tui::theme::{self, ColorSupport};
    use ratatui::style::Modifier;
    let mut model = TimelineModel::new();
    let mut editor = TextArea::new();
    let members: Vec<_> = [
        ("Alpha", "resident"),
        ("Beta", "exited"),
        ("Gamma", "unknown"),
    ]
    .into_iter()
    .map(|(name, residency)| {
        json!({
            "id":name, "label":name, "kind":"child", "mode":"continuable",
            "residency":residency, "turn":"idle"
        })
    })
    .collect();
    model.apply(&control("work_surface_snapshot", json!({
        "sessionId":"parent","generation":1,"revision":1,"initial":false,"jobs":[],"subagents":members,
        "team":{"available":true,"enabled":true,"saving":false,"tasks":[]}
    })));
    press(
        &mut model,
        &mut editor,
        KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL),
    );
    for selected in ["Alpha", "Gamma", "Beta"] {
        let terminal = rendered_frame(&mut model, 44, 12);
        let backend = terminal.backend();
        let rows = backend.rows();
        for name in ["Alpha", "Beta", "Gamma"] {
            let y = rows.iter().position(|row| row.contains(name)).unwrap();
            assert_eq!(rows[y].contains('▎'), name == selected, "{}", rows[y]);
        }
        if theme::color_support() == ColorSupport::Ansi16 {
            for (y, row) in rows.iter().enumerate().skip(1).take(rows.len() - 2) {
                for x in 1..backend.buf.area.width - 1 {
                    let cell = &backend.buf[(x, y as u16)];
                    if cell.symbol().trim().is_empty() {
                        continue;
                    }
                    assert_eq!(cell.fg, theme::selection_primary_fg(), "{row} {cell:?}");
                    assert_ne!(cell.fg, cell.bg, "{row}");
                    assert_eq!(
                        cell.modifier.contains(Modifier::REVERSED),
                        row.contains(selected),
                        "{row}"
                    );
                }
            }
        }
        press(&mut model, &mut editor, key(KeyCode::Down));
    }
}

#[test]
fn balance_row_help_and_action_follow_the_current_capability() {
    for mode in ["fullscreen", "minimal"] {
        let mut model = TimelineModel::new();
        model.apply(&control("screen_mode", json!({"mode":mode})));
        model.open_usage();
        let mut input = TextArea::new();
        for (revision, available) in [(1, false), (2, true), (3, false)] {
            let mut values = json!({"turns":0,"steps":0});
            if available {
                values["deepseekBalanceState"] = json!("available");
                values["deepseekBalanceDetail"] = json!(["Wallet: CNY 12.34"]);
                values["tokPerSec"] = json!(42.8);
                values["steps"] = json!(1);
                values["turns"] = json!(1);
            }
            model.apply(&control(
                "status_snapshot",
                json!({"revision":revision,"values":values}),
            ));
            let screen = frame(&mut model, 96, 38).join("\n");
            assert_eq!(screen.contains("账号余额"), available, "{screen}");
            assert_eq!(screen.contains("刷新余额"), available, "{screen}");
            assert_eq!(screen.contains("42.8tok/s"), available, "{screen}");
            assert!(!screen.contains("0tok/s"), "{screen}");
            let actions = press(&mut model, &mut input, key(KeyCode::Char('r')));
            assert_eq!(
                actions,
                if available {
                    vec!["account-balance-refresh"]
                } else {
                    vec![]
                }
            );
            press(&mut model, &mut input, key(KeyCode::Char('?')));
            let help = frame(&mut model, 96, 38).join("\n");
            assert_eq!(help.contains("刷新余额"), available, "{help}");
            press(&mut model, &mut input, key(KeyCode::Esc));
        }
    }
}
