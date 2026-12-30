//! 终端环境层集成。
//!
//! 覆盖审计条目：
//! VS Code 家族退出键改绑（纯矩阵在 `terminal_env` 单测 +
//!   `tui.rs` 内嵌单测）；此处回归 Plain 家族 Ctrl+D 不是退出键、
//!   `/exit` 任意焦点可用（Timeline 焦点裸 Enter 提交）；
//! 退出摘要行（标题 + 回合数 + /resume 提示）；
//! 动态提示条的面板/补全菜单态（busy/阅读态既有分支之外补位）；
//! 极小窗分档硬撑（composer + 1 行内容提示替代纯「窗口过小」）；
//! `/doctor` 控制事件 → 只读报告行（终端能力 + 配置诊断）；
//! 启动期键入捕获缓冲按常规键路由回放。

use std::io::Write;

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use dsh_build_tui::terminal::Terminal;
use ratatui::backend::{Backend, ClearType, WindowSize};
use ratatui::buffer::{Buffer, Cell};
use ratatui::layout::{Position, Rect, Size};
use ratatui::{TerminalOptions, Viewport};
use serde_json::json;
use xai_ratatui_textarea::TextArea;

use dsh_build_tui::SharedState;
use dsh_build_tui::dto::{PickerOptions, PresentationEvent};
use dsh_build_tui::fullscreen::FullscreenFocus;
use dsh_build_tui::terminal_env::{TerminalEnv, TerminalFamily};
use dsh_build_tui::tui::{
    PickerModel, TimelineModel, TuiMode, apply_captured_events, composer_submit_action, handle_key,
    render_frame,
};

fn ev(seq: u32, kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn control(kind: &str, payload: serde_json::Value) -> PresentationEvent {
    ev(u32::MAX, kind, payload).with_control(true)
}

fn key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
    KeyEvent::new(code, modifiers)
}

fn line_text(line: &ratatui::text::Line<'_>) -> String {
    line.spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect()
}

#[test]
fn exit_summary_names_title_turns_and_resume_hint() {
    let mut model = TimelineModel::new();
    assert!(
        model.exit_summary_line().is_none(),
        "未开过会话（picker 直接退出）不打印摘要"
    );
    model.apply(&ev(
        1,
        "chat_start",
        json!({ "sessionId": "s1", "title": "调试编译错误" }),
    ));
    model.apply(&ev(2, "turn", json!({ "turn": 1 })));
    let summary = model.exit_summary_line().expect("开过会话 → 有摘要");
    assert!(summary.contains("会话结束"), "{summary}");
    assert!(summary.contains("调试编译错误"), "{summary}");
    assert!(summary.contains("1 轮"), "{summary}");
    assert!(summary.contains("/resume"), "{summary}");

    // 无标题回退 sessionId。
    let mut model = TimelineModel::new();
    model.apply(&ev(1, "chat_start", json!({ "sessionId": "abc-123" })));
    let summary = model.exit_summary_line().expect("session_id 即算开过会话");
    assert!(summary.contains("abc-123"), "{summary}");
}

#[test]
fn doctor_report_prints_terminal_caps_and_config_rows() {
    let mut model = TimelineModel::new();
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    model.apply(&ev(
        1,
        "doctor",
        json!({
            "attention": [{ "label": "MCP", "value": "请检查连接" }],
            "host": [{ "label": "DSH", "value": "0.2.2-rc.5" }],
        }),
    ));
    assert!(model.selection_modal_open());

    let lines = model.doctor_report_lines(100);
    let text: Vec<String> = lines.iter().map(|line| line_text(line)).collect();
    assert!(text.iter().any(|row| row.contains("自检报告")), "{text:?}");
    assert!(text.iter().any(|row| row.contains("终端家族")), "{text:?}");
    assert!(text.iter().any(|row| row.contains("色深")), "{text:?}");
    assert!(text.iter().any(|row| row.contains("备用屏")), "{text:?}");
    // 退出键与运行环境家族一致（测试进程按 ambient env 探测）。
    let env = TerminalEnv::current();
    assert!(
        text.iter().any(|row| row.contains(env.quit_key_label())),
        "{text:?}"
    );
    assert!(text[1].contains("需要处理"), "{text:?}");
    assert!(text[2].contains("MCP: 请检查连接"), "{text:?}");
    assert!(
        text.iter().any(|row| row.contains("DSH: 0.2.2-rc.5")),
        "{text:?}"
    );
}

#[test]
fn doctor_in_fullscreen_opens_the_diagnostics_sheet() {
    let mut model = TimelineModel::new();
    model.apply(&control("screen_mode", json!({ "mode": "fullscreen" })));
    model.apply(&ev(
        1,
        "doctor",
        json!({ "host": [{ "label": "DSH", "value": "0.2.2-rc.5" }] }),
    ));
    assert!(model.selection_modal_open());
    assert!(model.presentation().viewer().is_none());
}

#[test]
fn doctor_pending_is_cleared_by_session_reset() {
    let mut model = TimelineModel::new();
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    model.apply(&ev(1, "doctor", json!({ "config": {} })));
    assert!(model.selection_modal_open());
    model.apply(&ev(2, "doctor", json!({ "config": { "language": "en" } })));
    model.apply(&ev(
        3,
        "session_reset",
        json!({ "sessionId": "child-1", "generation": 2 }),
    ));
    assert!(!model.selection_modal_open());
}

#[test]
fn captured_startup_typing_replays_keys_and_pastes_in_order() {
    use crossterm::event::Event;

    // 启动窗口期捕获的是 genuine typing 的**事件序列** —— bracketed paste 与
    // 按键同权、保序，回放走与主循环同一分发（旧实现只缓存 KeyEvent，Paste 在
    // `Ok(_) => {}` 分支被丢掉，用户首帧前的粘贴凭空消失）。
    let shared = SharedState::new();
    let mut mode = TuiMode::Chat(TimelineModel::new());
    let mut textarea = TextArea::new();
    let captured = vec![
        Event::Key(key(KeyCode::Char('a'), KeyModifiers::NONE)),
        Event::Paste("你".to_string()),
        Event::Key(key(KeyCode::Char('b'), KeyModifiers::NONE)),
        Event::Paste("好".to_string()),
    ];
    assert!(apply_captured_events(
        &captured,
        &shared,
        &mut mode,
        &mut textarea
    ));
    assert_eq!(
        textarea.text(),
        "a你b好",
        "captured keys and pastes replay in arrival order"
    );

    // KKP Release 事件不带文本：捕获/回放都不得二次输入。
    let captured = vec![
        Event::Key(key(KeyCode::Char('c'), KeyModifiers::NONE)),
        Event::Key(KeyEvent::new_with_kind(
            KeyCode::Char('c'),
            KeyModifiers::NONE,
            KeyEventKind::Release,
        )),
    ];
    assert!(apply_captured_events(
        &captured,
        &shared,
        &mut mode,
        &mut textarea
    ));
    assert_eq!(textarea.text(), "a你b好c", "Release events carry no text");

    // Picker 相位：按键照旧路由到筛选（同一入口），Paste 丢弃（startup
    // picker 无粘贴语义 —— 消费面门控与主循环一致）。
    let mut mode = TuiMode::Picker(PickerModel::new(&PickerOptions {
        sessions: vec![],
        prompt: None,
    }));
    let mut textarea = TextArea::new();
    let captured = vec![
        Event::Key(key(KeyCode::Char('a'), KeyModifiers::NONE)),
        Event::Paste("粘贴".to_string()),
    ];
    assert!(apply_captured_events(
        &captured,
        &shared,
        &mut mode,
        &mut textarea
    ));
    assert!(matches!(mode, TuiMode::Picker(_)));
    assert_eq!(
        textarea.text(),
        "",
        "the startup picker has no paste consumer; it must not leak into a draft"
    );
}

#[test]
fn exit_submits_from_timeline_focus_and_ctrl_d_is_not_a_quit_in_plain_family() {
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();

    // Plain 家族（cargo test 进程无 TERM_PROGRAM=vscode*）下 Ctrl+D 不是
    // 退出键：连按两次不得产生 quit action（改绑不误伤普通终端）。
    assert_eq!(
        TerminalEnv::from_env(
            Some("xterm-256color"),
            None,
            None,
            None,
            None,
            None,
            None,
            true
        )
        .family,
        TerminalFamily::Plain
    );
    for _ in 0..2 {
        handle_key(
            &key(KeyCode::Char('d'), KeyModifiers::CONTROL),
            &shared,
            &mut textarea,
            &mut model,
        );
    }
    let types: Vec<String> = shared
        .sink
        .lock()
        .unwrap()
        .drain()
        .into_iter()
        .map(|action| action.r#type)
        .collect();
    assert!(!types.iter().any(|t| t == "quit"), "{types:?}");

    // Timeline 焦点下草稿已是 /exit（可打印回流在先）→ 裸 Enter 提交命令。
    textarea.set_text("/exit");
    model.fullscreen_mut().set_focus(FullscreenFocus::Timeline);
    handle_key(
        &key(KeyCode::Enter, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    let types: Vec<String> = shared
        .sink
        .lock()
        .unwrap()
        .drain()
        .into_iter()
        .map(|action| action.r#type)
        .collect();
    assert!(
        types.iter().any(|t| t == "command-submit"),
        "Timeline 焦点裸 Enter 提交 /exit：{types:?}"
    );
    assert!(
        model.fullscreen_focus() == FullscreenFocus::Composer,
        "提交后焦点回 Composer"
    );
}

#[test]
fn quit_is_equivalent_to_exit_on_timeline_bare_enter_without_owning_other_slash_commands() {
    // `/quit` is the second registry name for `/exit`. The existing
    // Timeline bare-Enter shortcut must accept both tokens; it must not become a
    // general Timeline slash-submit path.
    for token in ["/exit", "/quit"] {
        let shared = SharedState::new();
        let mut model = TimelineModel::new();
        let mut textarea = TextArea::new();
        model.fullscreen_mut().set_focus(FullscreenFocus::Timeline);
        assert!(!model.menu_open(), "menu is not open for token {token}");
        textarea.set_text(token);
        handle_key(
            &key(KeyCode::Enter, KeyModifiers::NONE),
            &shared,
            &mut textarea,
            &mut model,
        );
        let actions = shared.sink.lock().unwrap().drain();
        let submits: Vec<&str> = actions
            .iter()
            .filter(|action| action.r#type == "command-submit")
            .filter_map(|action| action.line.as_deref())
            .collect();
        assert_eq!(
            submits,
            vec![token],
            "Timeline 菜单未接管 Enter 时 {token} 走 command-submit"
        );
        assert_eq!(
            model.fullscreen_focus(),
            FullscreenFocus::Composer,
            "提交 {token} 后焦点回 Composer"
        );
    }

    // Negative guard: any other slash draft keeps the old Timeline Enter
    // behavior (viewer / group expansion), never a command-submit action.
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    model.fullscreen_mut().set_focus(FullscreenFocus::Timeline);
    textarea.set_text("/model");
    handle_key(
        &key(KeyCode::Enter, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    let actions = shared.sink.lock().unwrap().drain();
    assert!(
        actions
            .iter()
            .all(|action| action.r#type != "command-submit"),
        "非退出 slash 不得被 Timeline 裸 Enter 提交：{actions:?}"
    );
    assert_eq!(
        model.fullscreen_focus(),
        FullscreenFocus::Timeline,
        "非退出 slash 的 Timeline Enter 语义未改"
    );
}

#[test]
fn completion_and_todo_keep_focus_without_resident_shortcuts() {
    let mut model = TimelineModel::new();

    // 补全菜单打开 → 菜单键位最相关。
    model.apply(&ev(
        1,
        "commands",
        json!({ "version": 1, "commands": [ { "name": "model", "description": "选择模型" } ] }),
    ));
    model.update_command_menu("/mo");
    assert!(model.menu_open());
    assert!(model.shortcuts_line(true).is_none());

    model.update_command_menu("");
    model.apply(&control("todo_open", json!({})));
    assert!(model.todo_focused(), "/todo 打开即聚焦");
    assert!(model.shortcuts_line(true).is_none());
}

/// Recording backend（persistent buffer；同 batch2_work_surfaces 的做法）。
#[derive(Default)]
struct FrameBackend {
    buf: Buffer,
    cursor: Option<Position>,
}

impl FrameBackend {
    fn new(width: u16, height: u16) -> Self {
        Self {
            buf: Buffer::empty(Rect::new(0, 0, width, height)),
            cursor: None,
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
                    .filter(|c| !c.is_whitespace())
                    .collect::<String>(),
            );
        }
        rows.join("\n")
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

impl Backend for FrameBackend {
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
    fn draw<'a, I>(&mut self, content: I) -> std::io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        for (x, y, cell) in content {
            if x < self.buf.area.width && y < self.buf.area.height {
                self.buf[(x, y)] = cell.clone();
                // A terminal clears continuation cells when it paints a wide
                // glyph. The diff omits those cells; retaining their old
                // symbols would invent text in this recording backend.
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
        Ok(self.cursor.unwrap_or(Position::ORIGIN))
    }
    fn set_cursor_position<P: Into<Position>>(&mut self, p: P) -> std::io::Result<()> {
        self.cursor = Some(p.into());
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

fn render_tiny_frame(width: u16, height: u16) -> String {
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    let mut state = xai_ratatui_textarea::TextAreaState::default();
    let mut terminal = Terminal::with_options(
        FrameBackend::new(width, height),
        TerminalOptions {
            viewport: Viewport::Fullscreen,
        },
    )
    .expect("terminal");
    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, true).expect("frame");
    terminal.backend().condensed()
}

#[test]
fn tiny_window_keeps_composer_and_content_hint_instead_of_flat_floor() {
    // 高度 4..=6 且宽度足够 → 分档：1 行内容提示 + 最小 composer。
    let screen = render_tiny_frame(40, 5);
    assert!(screen.contains("已收紧留白"), "内容提示行：{screen}");
    assert!(
        screen.contains("────────"),
        "composer 顶部分割线在屏：{screen}"
    );

    // 高度 <4（composer 块放不下）→ 整屏地板（旧行为保留）。
    let screen = render_tiny_frame(40, 3);
    assert!(screen.contains("终端窗口过小"), "{screen}");
    assert!(screen.contains("放大后自动恢复"), "{screen}");

    // 宽度不足 → 整屏地板。
    let screen = render_tiny_frame(20, 10);
    assert!(screen.contains("终端窗口过小"), "{screen}");
}

#[test]
fn collapsed_layout_tier_shows_the_promised_hint_line() {
    // the persistent page header is gone, so the small-window hint
    // states the honest effect (spacing tightened) instead of claiming a
    // collapsed header. The 7..=16 tier still shows it, and ≥17 does not.
    for h in [7u16, 8, 9, 10, 12, 14, 16] {
        let screen = render_tiny_frame(80, h);
        assert!(
            screen.contains("已收紧留白"),
            "y={h} 收紧档缺提示行：{screen}"
        );
        assert!(
            screen.contains("────────"),
            "y={h} composer 顶部分割线在屏：{screen}"
        );
        assert!(
            !screen.contains("Fullscreen·"),
            "y={h} 常驻页头已移除：{screen}"
        );
    }

    // y≥17 has room for the normal rhythm → the hint row disappears.
    let screen = render_tiny_frame(80, 17);
    assert!(
        !screen.contains("已收紧留白"),
        "y=17 不应有收紧提示：{screen}"
    );
    assert!(
        !screen.contains("Fullscreen·"),
        "y=17 常驻页头已移除：{screen}"
    );
}

// Diagnosis: final physical frame + production key routing.
fn settings_fixture() -> serde_json::Value {
    json!({ "revision": 1, "scope": "session", "scopes": ["session", "project", "user"],
        "fields": [{ "id": "thinkingCollapsed", "label": "VISIBLE-SETTING", "kind": "bool", "value": true }] })
}

#[test]
fn diagnosis_i1_hidden_settings_pauses_changes_in_both_screen_modes() {
    for mode in ["fullscreen", "minimal"] {
        for (width, height) in [(23, 20), (80, 6), (80, 3)] {
            let mut terminal = Terminal::new(FrameBackend::new(width, height)).unwrap();
            let shared = SharedState::new();
            let mut model = TimelineModel::new();
            model.apply(&control("screen_mode", json!({ "mode": mode })));
            model.apply(&control("settings_picker", settings_fixture()));
            let mut textarea = TextArea::new();
            let mut state = xai_ratatui_textarea::TextAreaState::default();
            render_frame(&mut terminal, &mut model, &mut textarea, &mut state, true).unwrap();
            let pixels = terminal.backend().condensed().replace('\n', "");
            assert!(
                pixels.contains("请放大窗口"),
                "{mode} {width}×{height}: {pixels}"
            );
            assert!(pixels.contains("模态操作已暂停"), "{pixels}");
            assert!(
                !pixels.contains("VISIBLE-SETTING"),
                "hidden surface: {pixels}"
            );
            for code in [
                KeyCode::Char(' '),
                KeyCode::Enter,
                KeyCode::Char('1'),
                KeyCode::Char('s'),
            ] {
                handle_key(
                    &key(code, KeyModifiers::NONE),
                    &shared,
                    &mut textarea,
                    &mut model,
                );
            }
            assert!(shared.sink.lock().unwrap().drain().is_empty());
            assert_eq!(textarea.text(), "");
            handle_key(
                &key(KeyCode::Esc, KeyModifiers::NONE),
                &shared,
                &mut textarea,
                &mut model,
            );
            assert!(
                !model.settings_picker_open(),
                "Browse Esc closes hidden settings"
            );
            assert!(shared.sink.lock().unwrap().drain().is_empty());
        }
    }
}

#[test]
fn diagnosis_i1_resize_invalidates_mouse_targets_and_restores_visible_actions() {
    let mut terminal = Terminal::new(FrameBackend::new(80, 7)).unwrap();
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    model.apply(&control("settings_picker", settings_fixture()));
    let mut textarea = TextArea::new();
    let mut state = xai_ratatui_textarea::TextAreaState::default();
    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, true).unwrap();
    assert!(terminal.backend().condensed().contains("VISIBLE-SETTING"));
    assert!(model.settings_picker_hit().is_some());
    // Resize gate runs before the next frame or key; stale mouse actions fail closed.
    model.update_terminal_area(Rect::new(0, 0, 80, 6));
    assert!(model.settings_picker_hit().is_none());
    handle_key(
        &key(KeyCode::Enter, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(shared.sink.lock().unwrap().drain().is_empty());
    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, true).unwrap();
    handle_key(
        &key(KeyCode::Right, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(shared.sink.lock().unwrap().drain().is_empty());
    handle_key(
        &key(KeyCode::Enter, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    let actions = shared.sink.lock().unwrap().drain();
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].r#type, "config-save");
    assert_eq!(actions[0].scope.as_deref(), Some("settings"));
    assert_eq!(
        actions[0].values.as_ref().unwrap()["user"]["fields"]["thinkingCollapsed"]["desired"],
        json!(false)
    );
}

#[test]
fn diagnosis_i1_hidden_model_cannot_switch_and_growing_restores_confirmation() {
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    model.apply(&control(
        "model_picker",
        json!({ "stage": "flat", "revision": 1,
        "models": [{ "provider": "fixture", "id": "m1", "name": "VISIBLE-MODEL" }] }),
    ));
    let mut textarea = TextArea::new();
    let mut state = xai_ratatui_textarea::TextAreaState::default();
    let mut tiny = Terminal::new(FrameBackend::new(80, 6)).unwrap();
    render_frame(&mut tiny, &mut model, &mut textarea, &mut state, true).unwrap();
    assert!(tiny.backend().condensed().contains("请放大窗口"));
    for code in [KeyCode::Char(' '), KeyCode::Enter] {
        handle_key(
            &key(code, KeyModifiers::NONE),
            &shared,
            &mut textarea,
            &mut model,
        );
    }
    assert!(shared.sink.lock().unwrap().drain().is_empty());
    assert!(model.is_model_picker_open());
    let mut grown = Terminal::new(FrameBackend::new(80, 12)).unwrap();
    render_frame(&mut grown, &mut model, &mut textarea, &mut state, true).unwrap();
    assert!(grown.backend().condensed().contains("VISIBLE-MODEL"));
    handle_key(
        &key(KeyCode::Enter, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    let actions = shared.sink.lock().unwrap().drain();
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].r#type, "model-pick-model");
    assert_eq!(actions[0].model.as_deref(), Some("m1"));
}

#[test]
fn diagnosis_u1_worker_reports_structured_fatal_after_terminal_return() {
    use dsh_build_tui::TuiAction;
    use dsh_build_tui::tui::{ActionForwarder, run_tui_worker};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};
    struct Capture<'a> {
        shared: &'a SharedState,
        restored: &'a AtomicBool,
        actions: Mutex<Vec<TuiAction>>,
    }
    impl ActionForwarder for Capture<'_> {
        fn forward(&self, action: TuiAction) -> bool {
            assert!(self.restored.load(Ordering::SeqCst));
            assert!(self.shared.ui_stopped.load(Ordering::SeqCst));
            self.actions.lock().unwrap().push(action);
            true
        }
    }
    let shared = SharedState::new();
    let restored = AtomicBool::new(false);
    let capture = Capture {
        shared: &shared,
        restored: &restored,
        actions: Mutex::new(vec![]),
    };
    run_tui_worker(&shared, &capture, || {
        restored.store(true, Ordering::SeqCst);
        Err(std::io::Error::new(
            std::io::ErrorKind::BrokenPipe,
            "injected frame failure",
        ))
    });
    let actions = capture.actions.lock().unwrap();
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].r#type, "fatal");
    assert_eq!(actions[0].text.as_deref(), Some("injected frame failure"));
    assert_eq!(
        actions[0].values.as_ref().unwrap()["kind"],
        json!("BrokenPipe")
    );
    assert_eq!(
        actions[0].values.as_ref().unwrap()["stage"],
        json!("run_tui")
    );
}

#[test]
fn diagnosis_u6_question_full_text_is_reachable_in_rendered_windows() {
    for mode in ["fullscreen", "minimal"] {
        for with_options in [false, true] {
            let shared = SharedState::new();
            let mut model = TimelineModel::new();
            model.apply(&control("screen_mode", json!({"mode": mode})));
            let markers: Vec<_> = (0..24).map(|i| format!("约束{i:02}")).collect();
            let options = if with_options {
                json!([{"label": markers[8..12].join("\n"), "description": markers[12..16].join("\n")},
                       {"label": "第二项", "description": markers[16..20].join("\n")}])
            } else {
                json!([])
            };
            let question = if with_options {
                markers[..8].join("\n")
            } else {
                markers[..20].join("\n")
            };
            model.apply(&control(
                "question",
                json!({"revision":1,"phase":"blocking","requestId": "u6", "questions": [{
                    "id": "q", "question": question, "detail": markers[20..].join("\n"),
                    "options": options, "multiSelect": with_options
                }]}),
            ));
            let mut textarea = TextArea::new();
            let mut state = xai_ratatui_textarea::TextAreaState::default();
            let mut terminal = Terminal::new(FrameBackend::new(24, 12)).unwrap();
            let mut seen = std::collections::HashSet::new();
            for _ in 0..70 {
                render_frame(&mut terminal, &mut model, &mut textarea, &mut state, true).unwrap();
                let frame = terminal.backend().condensed();
                // The scroll footer names the REAL visible range:
                // `first-last/total` of the body rows.
                assert!(
                    frame.lines().any(|row| {
                        row.split_once("↑↓").is_some_and(|(position, _)| {
                            // The card's Grok-style left accent gutter is part
                            // of the visual row, not the range token.
                            let position = position.trim_start_matches('┃').trim_start();
                            let Some((span, total)) = position
                                .split_whitespace()
                                .next()
                                .and_then(|range| range.split_once('/'))
                            else {
                                return false;
                            };
                            let Some((first, last)) = span.split_once('-') else {
                                return false;
                            };
                            matches!(
                                (
                                    first.parse::<usize>(),
                                    last.parse::<usize>(),
                                    total.parse::<usize>()
                                ),
                                (Ok(first), Ok(last), Ok(total))
                                    if first > 0 && first <= last && last <= total
                            )
                        })
                    }),
                    "window position indicator: {mode}: {frame}"
                );
                for marker in &markers {
                    if frame.contains(marker) {
                        seen.insert(marker.clone());
                    }
                }
                handle_key(
                    &key(KeyCode::Down, KeyModifiers::NONE),
                    &shared,
                    &mut textarea,
                    &mut model,
                );
                assert!(
                    shared.sink.lock().unwrap().drain().is_empty(),
                    "scroll never answers"
                );
            }
            assert_eq!(
                seen.len(),
                markers.len(),
                "{mode}, options={with_options}: {seen:?}"
            );
            if with_options {
                handle_key(
                    &key(KeyCode::Tab, KeyModifiers::NONE),
                    &shared,
                    &mut textarea,
                    &mut model,
                );
                render_frame(&mut terminal, &mut model, &mut textarea, &mut state, true).unwrap();
                assert!(terminal.backend().condensed().contains("第二项"));
                // Space only toggles the visible second option; it never
                // answers, so the batch stays pending until Enter.
                handle_key(
                    &key(KeyCode::Char(' '), KeyModifiers::NONE),
                    &shared,
                    &mut textarea,
                    &mut model,
                );
                assert!(shared.sink.lock().unwrap().drain().is_empty());
            } else {
                for code in [KeyCode::Enter, KeyCode::Char('好')] {
                    handle_key(
                        &key(code, KeyModifiers::NONE),
                        &shared,
                        &mut textarea,
                        &mut model,
                    );
                    assert!(shared.sink.lock().unwrap().drain().is_empty());
                    assert!(model.has_pending_questions());
                }
            }
            handle_key(
                &key(KeyCode::Enter, KeyModifiers::NONE),
                &shared,
                &mut textarea,
                &mut model,
            );
            assert!(
                shared.sink.lock().unwrap().drain().is_empty(),
                "preview only"
            );
            handle_key(
                &KeyEvent::new_with_kind(
                    KeyCode::Enter,
                    KeyModifiers::NONE,
                    crossterm::event::KeyEventKind::Release,
                ),
                &shared,
                &mut textarea,
                &mut model,
            );
            handle_key(
                &key(KeyCode::Enter, KeyModifiers::NONE),
                &shared,
                &mut textarea,
                &mut model,
            );
            let actions = shared.sink.lock().unwrap().drain();
            assert_eq!(actions.len(), 1);
            assert_eq!(actions[0].r#type, "question-answer");
            let answer = &actions[0].answers.as_ref().unwrap()[0];
            if with_options {
                assert_eq!(answer.selected, ["第二项"]);
            } else {
                assert_eq!(answer.custom.as_deref(), Some("好"));
            }
            assert!(model.has_pending_questions(), "await host settlement");
            model.apply(&control(
                "question_settled",
                json!({
                    "requestId":"u6","revision":1,"outcome":"answered"
                }),
            ));
            assert!(!model.has_pending_questions());
        }
    }
}

#[test]
fn diagnosis_u6_wraps_long_question_and_option_before_budgeting() {
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    model.apply(&control("question", json!({"revision":1,"phase":"blocking","requestId": "wrap", "questions": [{
        "id": "q", "question": "题".repeat(70) + "题干尾", "detail": "详情尾",
        "options": [{"label": "选".repeat(70) + "选项尾", "description": "说".repeat(70) + "说明尾"}]
    }]})));
    let mut terminal = Terminal::new(FrameBackend::new(24, 12)).unwrap();
    let mut textarea = TextArea::new();
    let mut state = xai_ratatui_textarea::TextAreaState::default();
    let mut seen = String::new();
    for _ in 0..70 {
        render_frame(&mut terminal, &mut model, &mut textarea, &mut state, true).unwrap();
        seen.push_str(&terminal.backend().condensed().replace('\n', ""));
        handle_key(
            &key(KeyCode::Down, KeyModifiers::NONE),
            &shared,
            &mut textarea,
            &mut model,
        );
    }
    for tail in ["题干尾", "选项尾", "说明尾", "详情尾"] {
        assert!(
            seen.contains(tail),
            "final visible rows must contain {tail}"
        );
    }
    assert!(shared.sink.lock().unwrap().drain().is_empty());
    for _ in 0..70 {
        handle_key(
            &key(KeyCode::Up, KeyModifiers::NONE),
            &shared,
            &mut textarea,
            &mut model,
        );
    }
    let mut grown = Terminal::new(FrameBackend::new(80, 30)).unwrap();
    render_frame(&mut grown, &mut model, &mut textarea, &mut state, true).unwrap();
    assert!(grown.backend().condensed().contains("题干尾"));
}

fn text_submission(model: &mut TimelineModel, textarea: &mut TextArea, text: &str) -> String {
    textarea.set_text(text);
    textarea.set_cursor(text.len());
    let action = composer_submit_action(textarea, model).unwrap();
    assert_eq!(action.r#type, "submit");
    assert_eq!(action.text.as_deref(), Some(text));
    assert_eq!(textarea.text(), "");
    action
        .submission_id
        .expect("every composer text submit has an identity")
}

fn text_receipt(model: &mut TimelineModel, id: &str, acceptance: &str) {
    model.apply(&control(
        "submission-receipt",
        json!({
            "submissionId": id, "acceptance": acceptance, "reason": "injected handoff error"
        }),
    ));
}

#[test]
fn diagnosis_u2_unaccepted_draft_restores_editably_in_the_real_frame_path() {
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    let id = text_submission(&mut model, &mut textarea, " original draft ");
    text_receipt(&mut model, &id, "not-accepted");
    let mut terminal = Terminal::new(FrameBackend::new(80, 24)).unwrap();
    let mut state = xai_ratatui_textarea::TextAreaState::default();
    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, true).unwrap();
    assert!(
        textarea.text().is_empty(),
        "no failed copy is injected by rendering"
    );
    assert!(terminal.backend().condensed().contains("未接受"));
    assert!(terminal.backend().condensed().contains("Ctrl+L"));
    for event in [
        key(KeyCode::Char('l'), KeyModifiers::CONTROL),
        key(KeyCode::Char('e'), KeyModifiers::NONE),
    ] {
        handle_key(&event, &shared, &mut textarea, &mut model);
    }
    assert_eq!(textarea.text(), " original draft ");
    handle_key(
        &key(KeyCode::Char('x'), KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(textarea.text(), " original draft x");
    assert!(
        shared.sink.lock().unwrap().drain().is_empty(),
        "recovery never resends"
    );
    // Duplicate/foreign receipts cannot append or replace this editable text.
    text_receipt(&mut model, &id, "not-accepted");
    text_receipt(&mut model, "foreign", "not-accepted");
    assert!(!model.consume_text_submit_restore(&mut textarea));
    assert_eq!(textarea.text(), " original draft x");
}

#[test]
fn diagnosis_u2_later_input_including_whitespace_or_edit_then_clear_keeps_ownership() {
    for later in [KeyCode::Char('n'), KeyCode::Char(' ')] {
        let shared = SharedState::new();
        let mut model = TimelineModel::new();
        let mut textarea = TextArea::new();
        let id = text_submission(&mut model, &mut textarea, "failed original");
        handle_key(
            &key(later, KeyModifiers::NONE),
            &shared,
            &mut textarea,
            &mut model,
        );
        let new_text = textarea.text().to_string();
        text_receipt(&mut model, &id, "unknown");
        assert!(!model.consume_text_submit_restore(&mut textarea));
        assert_eq!(textarea.text(), new_text);
        assert!(line_text(&model.command_hint_line().unwrap()).contains("状态未知"));
        // An unknown handoff remains outside delivered input history.
        textarea.set_text("");
        handle_key(
            &key(KeyCode::Up, KeyModifiers::NONE),
            &shared,
            &mut textarea,
            &mut model,
        );
        assert_eq!(textarea.text(), "");
        assert!(shared.sink.lock().unwrap().drain().is_empty());
    }
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    let id = text_submission(&mut model, &mut textarea, "older");
    handle_key(
        &key(KeyCode::Char('x'), KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    handle_key(
        &key(KeyCode::Backspace, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(textarea.text(), "");
    text_receipt(&mut model, &id, "not-accepted");
    assert!(!model.consume_text_submit_restore(&mut textarea));
    assert_eq!(
        textarea.text(),
        "",
        "empty after later edits is not the old submission's baseline"
    );
}

#[test]
fn diagnosis_u2_history_recall_then_clear_relinquishes_old_submission_ownership() {
    for clear in [
        key(KeyCode::Esc, KeyModifiers::NONE),
        key(KeyCode::Down, KeyModifiers::NONE),
        key(KeyCode::Char('c'), KeyModifiers::CONTROL),
    ] {
        let shared = SharedState::new();
        let mut model = TimelineModel::new();
        let mut textarea = TextArea::new();
        model.apply(&PresentationEvent::new(
            1,
            "user_message",
            json!({
                "content": "history original"
            }),
        ));
        let id = text_submission(&mut model, &mut textarea, "undelivered draft");
        handle_key(
            &key(KeyCode::Up, KeyModifiers::NONE),
            &shared,
            &mut textarea,
            &mut model,
        );
        assert_eq!(textarea.text(), "history original");
        handle_key(&clear, &shared, &mut textarea, &mut model);
        assert_eq!(textarea.text(), "");
        text_receipt(&mut model, &id, "not-accepted");
        assert!(!model.consume_text_submit_restore(&mut textarea));
        assert_eq!(
            textarea.text(),
            "",
            "history/clear edits must retain ownership"
        );
        assert!(shared.sink.lock().unwrap().drain().is_empty());
    }
}

#[test]
fn diagnosis_u2_empty_navigation_and_noop_delete_still_allow_failure_recovery() {
    for code in [
        KeyCode::Left,
        KeyCode::Home,
        KeyCode::Backspace,
        KeyCode::Delete,
    ] {
        let shared = SharedState::new();
        let mut model = TimelineModel::new();
        let mut textarea = TextArea::new();
        let id = text_submission(&mut model, &mut textarea, "recover me");
        handle_key(
            &key(code, KeyModifiers::NONE),
            &shared,
            &mut textarea,
            &mut model,
        );
        assert_eq!(textarea.text(), "");
        text_receipt(&mut model, &id, "not-accepted");
        assert!(model.consume_text_submit_restore(&mut textarea), "{code:?}");
        assert_eq!(textarea.text(), "recover me");
        assert!(shared.sink.lock().unwrap().drain().is_empty());
    }
}

#[test]
fn diagnosis_u2_accepted_error_is_visible_and_never_restores_or_resends() {
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    let id = text_submission(&mut model, &mut textarea, "already committed");
    text_receipt(&mut model, &id, "accepted");
    assert!(!model.consume_text_submit_restore(&mut textarea));
    assert_eq!(textarea.text(), "");
    assert!(line_text(&model.command_hint_line().unwrap()).contains("已接受"));
    assert!(shared.sink.lock().unwrap().drain().is_empty());
    text_receipt(&mut model, &id, "not-accepted");
    assert!(!model.consume_text_submit_restore(&mut textarea));
}

#[test]
fn diagnosis_u2_late_failure_does_not_restore_over_a_newer_submission_or_session() {
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    let old = text_submission(&mut model, &mut textarea, "old");
    let new = text_submission(&mut model, &mut textarea, "new");
    assert_ne!(old, new);
    text_receipt(&mut model, &new, "accepted");
    text_receipt(&mut model, &old, "unknown");
    assert!(!model.consume_text_submit_restore(&mut textarea));
    assert_eq!(textarea.text(), "");
    let source = text_submission(&mut model, &mut textarea, "source session");
    model.apply(&control(
        "session_reset",
        json!({"sessionId": "next", "generation": 2}),
    ));
    text_receipt(&mut model, &source, "not-accepted");
    assert!(!model.consume_text_submit_restore(&mut textarea));
    assert_eq!(textarea.text(), "");
}

#[test]
fn parked_approval_keeps_quit_commands_from_leaving_chat() {
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    model.apply(
        &ev(
            1,
            "approval_request",
            json!({"requestId":"ap-test","revision":1,"callId":"request","toolName":"bash"}),
        )
        .with_control(true),
    );
    handle_key(
        &key(KeyCode::Esc, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(model.blocking_parked());
    for command in ["/quit", "/exit"] {
        textarea.set_text(command);
        textarea.set_cursor(command.len());
        handle_key(
            &key(KeyCode::Enter, KeyModifiers::NONE),
            &shared,
            &mut textarea,
            &mut model,
        );
        assert_eq!(textarea.text(), command);
        assert!(shared.sink.lock().unwrap().drain().is_empty());
        assert!(model.command_hint_line().is_some());
    }
}

#[test]
fn selection_modals_block_quit_even_when_hidden() {
    let chord = key(
        KeyCode::Char(TerminalEnv::current().quit_key()),
        KeyModifiers::CONTROL,
    );
    for mode in ["fullscreen", "minimal"] {
        for (width, height) in [(80, 24), (23, 6)] {
            for (kind, payload) in [
                ("settings_picker", settings_fixture()),
                (
                    "model_picker",
                    json!({"stage":"flat","revision":1,"models":[{"provider":"fixture","id":"test","name":"test"}]}),
                ),
            ] {
                let shared = SharedState::new();
                let mut model = TimelineModel::new();
                let mut textarea = TextArea::new();
                model.apply(&control("screen_mode", json!({"mode":mode})));
                model.apply(&control(kind, payload));
                let mut terminal = Terminal::new(FrameBackend::new(width, height)).unwrap();
                let mut state = xai_ratatui_textarea::TextAreaState::default();
                render_frame(&mut terminal, &mut model, &mut textarea, &mut state, true).unwrap();
                handle_key(&chord, &shared, &mut textarea, &mut model);
                assert!(!model.quit_confirm_armed());
                handle_key(&chord, &shared, &mut textarea, &mut model);
                assert!(shared.sink.lock().unwrap().drain().is_empty());
                assert!(model.selection_modal_open());
                render_frame(&mut terminal, &mut model, &mut textarea, &mut state, true).unwrap();
                assert!(!terminal.backend().condensed().contains("再按"));
                handle_key(
                    &key(KeyCode::Esc, KeyModifiers::NONE),
                    &shared,
                    &mut textarea,
                    &mut model,
                );
                shared.sink.lock().unwrap().drain();
                assert!(!model.selection_modal_open());
                handle_key(&chord, &shared, &mut textarea, &mut model);
                assert!(model.quit_confirm_armed());
                let mut repeat = chord;
                repeat.kind = KeyEventKind::Repeat;
                handle_key(&repeat, &shared, &mut textarea, &mut model);
                assert!(shared.sink.lock().unwrap().drain().is_empty());
                handle_key(&chord, &shared, &mut textarea, &mut model);
                let actions = shared.sink.lock().unwrap().drain();
                assert_eq!(actions.len(), 1);
                assert_eq!(actions[0].r#type, "quit");
                assert_eq!(textarea.text(), "");
            }
        }
    }
}

#[test]
fn diagnosis_u4_settings_keeps_escape_ladder_and_help_scope() {
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    model.apply(&control("settings_picker", settings_fixture()));
    handle_key(
        &key(KeyCode::Char('.'), KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(!model.shortcuts_open());
    handle_key(
        &key(KeyCode::Esc, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(!model.settings_picker_open());
    assert!(shared.sink.lock().unwrap().drain().is_empty());
    model.apply(&control("settings_picker", settings_fixture()));
    handle_key(
        &key(KeyCode::F(2), KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    handle_key(
        &key(KeyCode::Char('.'), KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(model.shortcuts_open());
    let text: String = model
        .shortcuts_mut()
        .physical_lines(80)
        .iter()
        .map(line_text)
        .collect();
    assert!(text.contains("输入") && !text.contains("Unavailable"));
    let toggle_keys = if cfg!(target_os = "macos") {
        "F2 / Cmd+,"
    } else {
        "F2 / Ctrl+,"
    };
    assert!(
        text.contains(toggle_keys),
        "platform settings shortcut: {text}"
    );
}

#[test]
fn diagnosis_u5_help_send_and_newline_match_real_enter_routes_in_both_modes() {
    use dsh_build_tui::i18n::k;
    use dsh_build_tui::shortcuts::ShortcutRegistry;
    for mode in ["fullscreen", "minimal"] {
        for multiline in [false, true] {
            for modifiers in [KeyModifiers::NONE, KeyModifiers::SHIFT, KeyModifiers::ALT] {
                let shared = SharedState::new();
                let mut model = TimelineModel::new();
                let mut textarea = TextArea::new();
                model.apply(&control("screen_mode", json!({"mode":mode})));
                if multiline {
                    handle_key(
                        &key(KeyCode::Char('m'), KeyModifiers::CONTROL),
                        &shared,
                        &mut textarea,
                        &mut model,
                    );
                }
                let groups = ShortcutRegistry::new(model.shortcut_context()).groups();
                let input = &groups
                    .iter()
                    .find(|(group, _)| *group == k::SC_GROUP_INPUT)
                    .unwrap()
                    .1;
                let label = if modifiers.is_empty() {
                    "Enter"
                } else {
                    "Shift+Enter / Alt+Enter"
                };
                let row = input.iter().find(|(keys, _, _)| *keys == label).unwrap();
                assert!(row.2);
                textarea.set_text("sample");
                handle_key(
                    &key(KeyCode::Enter, modifiers),
                    &shared,
                    &mut textarea,
                    &mut model,
                );
                let actions = shared.sink.lock().unwrap().drain();
                if row.1 == k::SC_INPUT_SEND {
                    assert_eq!(actions.len(), 1);
                    assert_eq!(actions[0].r#type, "submit");
                } else {
                    assert_eq!(row.1, k::SC_INPUT_NEWLINE);
                    assert!(actions.is_empty());
                    assert!(textarea.text().contains('\n'));
                }
            }
        }
    }
}

#[test]
fn diagnosis_u5_screen_and_context_registry_names_reachable_work_actions() {
    use dsh_build_tui::i18n::k;
    use dsh_build_tui::shortcuts::{HelpFocus, ShortcutContext, ShortcutRegistry};
    for mode in ["fullscreen", "minimal"] {
        let shared = SharedState::new();
        let mut model = TimelineModel::new();
        let mut textarea = TextArea::new();
        model.apply(&control("screen_mode", json!({"mode":mode})));
        model.apply(&control(
            "work_surface_snapshot",
            json!({
                "sessionId":"parent", "generation":1, "revision":1, "initial":false,
                "jobs":[], "subagents":[]
            }),
        ));
        let context = model.shortcut_context();
        let groups = ShortcutRegistry::new(context).groups();
        let work = &groups
            .iter()
            .find(|(group, _)| *group == k::SC_GROUP_WORK)
            .unwrap()
            .1;
        assert_eq!(
            work.iter()
                .find(|(keys, _, _)| *keys == "Ctrl+T")
                .unwrap()
                .1,
            k::SC_WORK_TEAM
        );
        assert!(work.iter().all(|(keys, _, _)| *keys != "Ctrl+G"));
        handle_key(
            &key(KeyCode::Char('g'), KeyModifiers::CONTROL),
            &shared,
            &mut textarea,
            &mut model,
        );
        assert!(!model.work_surface_visible());
        assert!(!model.work_surface_keyboard());
        assert!(!model.modal_overlay_open());
        assert!(shared.sink.lock().unwrap().is_empty());
        handle_key(
            &key(KeyCode::Char('t'), KeyModifiers::CONTROL),
            &shared,
            &mut textarea,
            &mut model,
        );
        assert!(model.selection_modal_open(), "{mode}: Ctrl+T opens Team");
        assert!(!model.todo_focused());
        let viewer = ShortcutContext {
            focus: HelpFocus::Viewer,
            ..context
        };
        let groups = ShortcutRegistry::new(viewer).groups();
        let work = &groups
            .iter()
            .find(|(group, _)| *group == k::SC_GROUP_WORK)
            .unwrap()
            .1;
        assert!(work.iter().all(|(_, _, active)| !active));
        let input = &groups
            .iter()
            .find(|(group, _)| *group == k::SC_GROUP_INPUT)
            .unwrap()
            .1;
        assert!(
            !input
                .iter()
                .find(|(_, action, _)| *action == k::SC_INPUT_QUIT)
                .unwrap()
                .2
        );
        let mut help = dsh_build_tui::shortcuts::ShortcutsModel::new();
        help.set_context(viewer);
        let text: String = help.lines().iter().map(line_text).collect();
        assert!(!text.contains("当前上下文不可用"));
        assert!(
            !text.contains("Ctrl+Q ×2"),
            "Viewer cannot quit through this shortcut"
        );
    }
}

#[test]
fn team_workbench_blocks_quit_at_small_height() {
    // 阶段 3 收尾：Minimal 的 `/tasks` 只读浮层已随旧 Tasks 面退役，`/team`
    // 是唯一工作台（Minimal 也能打开）。它在极小窗（无可读几何）仍是模态：
    // 打开期间 quit 不得先臂；关闭后两次 quit 键照常生效。
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    model.apply(&control("screen_mode", json!({"mode":"minimal"})));
    model.apply(&control(
        "work_surface_snapshot",
        json!({
            "sessionId": "parent", "generation": 1, "revision": 1, "initial": false,
            "jobs": [], "subagents": [],
            "team": {"available": true, "enabled": true, "saving": false, "tasks": []}
        }),
    ));
    model.apply(&control("tasks_pane_open", json!({})));
    let mut terminal = Terminal::new(FrameBackend::new(80, 3)).unwrap();
    let mut state = xai_ratatui_textarea::TextAreaState::default();
    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, true).unwrap();
    let chord = key(
        KeyCode::Char(TerminalEnv::current().quit_key()),
        KeyModifiers::CONTROL,
    );
    handle_key(&chord, &shared, &mut textarea, &mut model);
    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, true).unwrap();
    assert!(!terminal.backend().condensed().contains("再按一次"));
    handle_key(&chord, &shared, &mut textarea, &mut model);
    assert!(shared.sink.lock().unwrap().drain().is_empty());
    handle_key(
        &key(KeyCode::Esc, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    handle_key(&chord, &shared, &mut textarea, &mut model);
    assert!(model.quit_confirm_armed());
    handle_key(&chord, &shared, &mut textarea, &mut model);
    assert_eq!(shared.sink.lock().unwrap().drain()[0].r#type, "quit");
}

#[test]
fn diagnosis_u5_viewer_raw_and_stash_are_available_only_in_their_real_context() {
    use dsh_build_tui::i18n::k;
    use dsh_build_tui::shortcuts::ShortcutRegistry;
    let binding = |model: &TimelineModel, group: &str, action: &str| {
        let groups = ShortcutRegistry::new(model.shortcut_context()).groups();
        groups
            .iter()
            .find(|(name, _)| *name == group)
            .unwrap()
            .1
            .iter()
            .find(|(_, name, _)| *name == action)
            .unwrap()
            .2
    };
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    model.apply(&ev(1, "assistant_chunk", json!({"text":"body"})));
    model.fullscreen_mut().set_focus(FullscreenFocus::Timeline);
    model.fullscreen_mut().jump_end();
    assert!(!binding(
        &model,
        k::SC_GROUP_FOCUS,
        k::SC_FOCUS_READER_BLOCK
    ));
    model.fullscreen_mut().open_viewer();
    assert!(binding(&model, k::SC_GROUP_FOCUS, k::SC_FOCUS_READER_BLOCK));
    handle_key(
        &key(KeyCode::Char('r'), KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(
        model.fullscreen().viewer().is_some(),
        "retired raw toggle is a consumed no-op"
    );
    model.fullscreen_mut().close_viewer();
    model.fullscreen_mut().set_focus(FullscreenFocus::Composer);
    assert!(!binding(&model, k::SC_GROUP_WORK, k::SC_WORK_STASH));
    textarea.set_text("stash draft");
    handle_key(
        &key(KeyCode::Char('c'), KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(model.has_draft_stash());
    assert!(binding(&model, k::SC_GROUP_WORK, k::SC_WORK_STASH));
    model.fullscreen_mut().set_focus(FullscreenFocus::Timeline);
    assert!(!binding(&model, k::SC_GROUP_WORK, k::SC_WORK_STASH));
    handle_key(
        &key(KeyCode::Char('s'), KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(textarea.text(), "");
    model.fullscreen_mut().set_focus(FullscreenFocus::Composer);
    handle_key(
        &key(KeyCode::Char('s'), KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(textarea.text(), "stash draft");
}

#[test]
fn diagnosis_u5_overflow_question_help_names_scroll_and_tab_selection() {
    use dsh_build_tui::i18n::k;
    use dsh_build_tui::shortcuts::ShortcutRegistry;
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    // Two pending requests: help must read the last/active card, like routing.
    model.apply(&control("question", json!({"revision":1,"phase":"blocking","requestId":"older-q","questions":[{"id":"older","question":"short question","options":[]}]})));
    model.apply(&control("question", json!({"revision":1,"phase":"blocking","requestId":"help-q","questions":[{"id":"q","question":"long question\n".repeat(20),"options":[{"label":"a"},{"label":"b"}]}]})));
    let mut terminal = Terminal::new(FrameBackend::new(24, 12)).unwrap();
    let mut state = xai_ratatui_textarea::TextAreaState::default();
    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, true).unwrap();
    let context = model.shortcut_context();
    assert!(context.question_scroll);
    let groups = ShortcutRegistry::new(context).groups();
    let cards = &groups
        .iter()
        .find(|(group, _)| *group == k::SC_GROUP_CARDS)
        .unwrap()
        .1;
    assert!(
        cards
            .iter()
            .any(|(keys, action, active)| *action == k::SC_CARDS_SCROLL
                && keys.contains("Tab")
                && *active)
    );
    handle_key(
        &key(KeyCode::Down, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(shared.sink.lock().unwrap().drain().is_empty());
}

#[test]
fn diagnosis_c3_composer_border_reserves_states_before_long_model_names() {
    use dsh_build_tui::fullscreen::ScreenMode;
    use dsh_build_tui::i18n::{k, tr};
    let condensed = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<String>();
    for mode in [ScreenMode::Fullscreen, ScreenMode::Minimal] {
        for name in ["ascii-model-".repeat(30), "长中文模型👩‍💻".repeat(30)] {
            for (width, queue) in [(48, false), (100, true)] {
                let mut model = TimelineModel::new();
                model.apply(&ev(0, "screen_mode", json!({"mode": if mode == ScreenMode::Minimal { "minimal" } else { "fullscreen" }})).with_control(true));
                model.apply(
                    &ev(
                        1,
                        "status_snapshot",
                        json!({"revision": 1, "values": {
                            "model": name, "reasoningEffort": "high", "permission": "自动审查", "contextPct": 91
                        }}),
                    )
                    .with_control(true),
                );
                let mut textarea = TextArea::new();
                handle_key(
                    &KeyEvent::new(KeyCode::Char('m'), KeyModifiers::CONTROL),
                    &SharedState::new(),
                    &mut textarea,
                    &mut model,
                );
                if queue {
                    model.apply(&ev(2, "submission_queue", json!({"items": [{"id": "q1", "kind": "prompt", "state": "queued", "summary": "editable"}]})).with_control(true));
                    model.apply(
                        &ev(
                            2,
                            "queue_edit_load",
                            json!({"id": "q1", "text": "editable"}),
                        )
                        .with_control(true),
                    );
                    assert!(model.consume_queue_edit_load(&mut textarea));
                }
                let mut terminal = Terminal::with_options(
                    FrameBackend::new(width, 24),
                    TerminalOptions {
                        viewport: Viewport::Fullscreen,
                    },
                )
                .unwrap();
                let mut state = xai_ratatui_textarea::TextAreaState::default();
                render_frame(&mut terminal, &mut model, &mut textarea, &mut state, true).unwrap();
                let y = model.composer_ta_rect().unwrap().bottom();
                let border: String = (0..width)
                    .map(|x| terminal.backend().buf[(x, y)].symbol())
                    .collect();
                let border = condensed(&border);
                assert!(border.contains("自动审查"), "{mode:?}: {border}");
                if queue {
                    assert!(
                        border.contains(&condensed(tr(k::INFO_MULTILINE))),
                        "{border}"
                    );
                    assert!(
                        terminal
                            .backend()
                            .condensed()
                            .contains(&condensed(tr(k::INFO_QUEUE_EDITING))),
                        "{}",
                        terminal.backend().condensed()
                    );
                }
                // The model is lower priority than the already-fitting state
                // text: show an honest trailing elision when a meaningful
                // prefix fits, otherwise omit it rather than leave a lone `…`.
                let model_prefix = border.contains("ascii-model") || border.contains("长中文模型");
                assert!(
                    !model_prefix || border.contains('…'),
                    "model prefix must be elided honestly: {border}"
                );
                assert!(
                    border.contains("high") && border.contains("ctx91%"),
                    "{border}"
                );
                assert!(!border.contains('╯'), "{border}");
            }
        }
    }
}

#[test]
fn diagnosis_c3_border_information_respects_even_tiny_column_budgets() {
    use unicode_width::UnicodeWidthStr;
    let mut model = TimelineModel::new();
    model.apply(
        &ev(
            1,
            "status_snapshot",
            json!({"revision": 1, "values": {
                "model": "👩‍💻中文 long model", "permission": "自动审查"
            }}),
        )
        .with_control(true),
    );
    for width in 0..60 {
        let text: String = model
            .composer_info_spans(width)
            .iter()
            .map(|span| span.content.as_ref())
            .collect();
        assert!(
            UnicodeWidthStr::width(text.as_str()) <= width,
            "{width}: {text}"
        );
        if width >= 10 {
            assert!(text.contains("自动审查"));
        }
        if width == 1 {
            assert!(text.is_empty());
        }
        if width == 11 {
            assert_eq!(
                text.trim(),
                "自动审查",
                "width 11 keeps the whole safety badge; no lone model ellipsis"
            );
        }
    }
}

#[test]
fn diagnosis_i5_long_viewer_idle_and_scroll_frames_reuse_physical_rows() {
    for tool in [false, true] {
        let body = (0..4_000)
            .map(|i| format!("row-{i:04} **markdown** 中文👩‍💻 with a long but stable body"))
            .collect::<Vec<_>>()
            .join("\n");
        let mut model = TimelineModel::new();
        if tool {
            model.apply(&ev(
                1,
                "tool_call",
                json!({"callId":"t", "name":"arbitrary"}),
            ));
            model.apply(&ev(2, "tool_result", json!({"callId":"t", "name":"arbitrary", "view":{"card":"terminal", "title":"long output", "output":body}})));
        } else {
            model.apply(&ev(1, "assistant_chunk", json!({"thinking":body})));
        }
        model.fullscreen_mut().jump_end();
        model.fullscreen_mut().set_focus(FullscreenFocus::Timeline);
        model
            .fullscreen_mut()
            .handle_key(&KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        model.fullscreen_mut().open_viewer();
        let mut terminal = Terminal::new(FrameBackend::new(100, 40)).unwrap();
        let mut textarea = TextArea::new();
        let mut state = xai_ratatui_textarea::TextAreaState::default();
        let before = model.fullscreen().viewer_cache_rebuilds();
        render_frame(&mut terminal, &mut model, &mut textarea, &mut state, true).unwrap();
        assert_eq!(model.fullscreen().viewer_cache_rebuilds(), before + 1);
        for _ in 0..30 {
            render_frame(&mut terminal, &mut model, &mut textarea, &mut state, true).unwrap();
        }
        assert_eq!(
            model.fullscreen().viewer_cache_rebuilds(),
            before + 1,
            "idle full frames rebuilt the Viewer"
        );
        for _ in 0..10 {
            model.fullscreen_mut().viewer_scroll(3);
            render_frame(&mut terminal, &mut model, &mut textarea, &mut state, true).unwrap();
        }
        assert_eq!(
            model.fullscreen().viewer_cache_rebuilds(),
            before + 1,
            "scroll full frames rebuilt the Viewer"
        );
        assert!(model.fullscreen().viewer().unwrap().scroll() > 0);
        assert!(terminal.backend().condensed().contains("row-"));
    }
}

//
// 失败批次由 TS 从已 claim 的 payload.messages 重建，经既有 `draft_restore`
// 控制送到 Rust。这里只验证 Rust 侧输入所有权：精确文本/图片、来源会话、
// 不覆盖新草稿、不自动提交；host 的零请求与 inbox 不写入由 TS live 测试覆盖。

fn recovery_draft(session: &str, text: &str) -> PresentationEvent {
    let mut event = control(
        "draft_restore",
        json!({ "text": text, "imageCount": 0, "recovery": true, "sessionId": session }),
    );
    event.session_id = Some(session.to_string());
    event
}

fn recovery_image_draft(session: &str, text: &str) -> PresentationEvent {
    let mut event = control(
        "draft_restore",
        json!({
            "text": text,
            "imageCount": 1,
            "recovery": true,
            "sessionId": session,
            "chips": [{
                "displayNumber": 1,
                "tokenOrdinal": 0,
                "mediaType": "image/png",
                "dataB64": "AQID",
                "name": "shot.png"
            }]
        }),
    );
    event.session_id = Some(session.to_string());
    event
}

#[test]
fn prestep_recovery_applies_exact_text_draft_without_submitting() {
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    model.apply(&control("session_reset", json!({ "sessionId": "s1" })));
    model.apply(&recovery_draft("s1", "  original\n\n "));
    assert!(model.consume_draft_restore(&mut textarea));
    assert_eq!(textarea.text(), "  original\n\n ");
    assert!(
        shared.sink.lock().unwrap().drain().is_empty(),
        "restoring a draft must never emit a submit action"
    );
}

#[test]
fn prestep_recovery_rebuilds_image_chips_from_the_control_payload() {
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    model.apply(&control("session_reset", json!({ "sessionId": "s1" })));
    model.apply(&recovery_image_draft("s1", "see [Image #1]"));
    assert!(model.consume_draft_restore(&mut textarea));
    assert_eq!(textarea.text(), "see [Image #1]");
    let chips = model.image_chips();
    assert_eq!(chips.len(), 1);
    assert_eq!(chips[0].display_number, 1);
    assert_eq!(chips[0].media_type, "image/png");
    assert_eq!(chips[0].data_b64.as_ref(), "AQID");
    assert_eq!(chips[0].name.as_deref(), Some("shot.png"));
}

#[test]
fn prestep_recovery_never_overwrites_a_newer_draft_and_waits_for_an_empty_composer() {
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    model.apply(&control("session_reset", json!({ "sessionId": "s1" })));
    model.apply(&recovery_draft("s1", "old input"));
    textarea.set_text("new draft");
    assert!(!model.consume_draft_restore(&mut textarea));
    assert_eq!(textarea.text(), "new draft");
    assert!(
        model.paste_notice_text().is_some(),
        "waiting recovery is visible"
    );
    // A second frame must not drop the old input or overwrite the new draft.
    assert!(!model.consume_draft_restore(&mut textarea));
    assert_eq!(textarea.text(), "new draft");
    textarea.set_text("");
    assert!(model.consume_draft_restore(&mut textarea));
    assert_eq!(textarea.text(), "old input");
}

#[test]
fn prestep_recovery_is_scoped_to_its_source_session_and_survives_switch_back() {
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    model.apply(&control("session_reset", json!({ "sessionId": "s2" })));
    model.apply(&recovery_draft("s1", "source session only"));
    assert!(!model.consume_draft_restore(&mut textarea));
    assert_eq!(
        textarea.text(),
        "",
        "a foreign-session draft never reaches the new composer"
    );
    model.apply(&control("session_reset", json!({ "sessionId": "s1" })));
    assert!(model.consume_draft_restore(&mut textarea));
    assert_eq!(textarea.text(), "source session only");
}

#[test]
fn prestep_recovery_keeps_multiple_messages_in_order_without_a_silent_cap() {
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    model.apply(&control("session_reset", json!({ "sessionId": "s1" })));
    model.apply(&recovery_draft("s1", "first"));
    model.apply(&recovery_draft("s1", "second"));
    assert!(model.consume_draft_restore(&mut textarea));
    assert_eq!(textarea.text(), "first");
    assert!(!model.consume_draft_restore(&mut textarea));
    assert_eq!(textarea.text(), "first");
    textarea.set_text("");
    assert!(model.consume_draft_restore(&mut textarea));
    assert_eq!(textarea.text(), "second");
}

#[test]
fn prestep_recovery_rejects_malformed_chips_instead_of_restoring_text_only() {
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    model.apply(&control("session_reset", json!({ "sessionId": "s1" })));
    let mut event = control(
        "draft_restore",
        json!({
            "text": "must not appear",
            "recovery": true,
            "sessionId": "s1",
            "chips": "not-an-array"
        }),
    );
    event.session_id = Some("s1".to_string());
    model.apply(&event);
    assert!(
        model.consume_draft_restore(&mut textarea),
        "the source session consumes the enqueue-time diagnostic"
    );
    assert_eq!(textarea.text(), "");
    assert!(
        line_text(&model.command_hint_line().unwrap()).contains("恢复失败"),
        "malformed recovery is diagnosed, never silently text-only"
    );
}

#[test]
fn legacy_draft_restore_still_discards_the_copy_when_a_newer_draft_exists() {
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    model.apply(&control("session_reset", json!({ "sessionId": "s1" })));
    model.apply(&control("draft_restore", json!({ "text": "legacy copy" })));
    textarea.set_text("new draft");
    assert!(!model.consume_draft_restore(&mut textarea));
    textarea.set_text("");
    assert!(
        !model.consume_draft_restore(&mut textarea),
        "legacy copy was discarded"
    );
    assert_eq!(textarea.text(), "");
}

#[test]
fn prestep_recovery_does_not_overwrite_a_whitespace_only_draft() {
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    model.apply(&control("session_reset", json!({ "sessionId": "s1" })));
    model.apply(&recovery_draft("s1", "old claimed input"));
    textarea.set_text("   \n\t  ");
    let whitespace = textarea.text().to_string();
    assert!(
        !model.consume_draft_restore(&mut textarea),
        "whitespace is a real new draft"
    );
    assert_eq!(textarea.text(), whitespace);
    textarea.set_text("");
    assert!(model.consume_draft_restore(&mut textarea));
    assert_eq!(textarea.text(), "old claimed input");
}

fn recovery_image_payload(
    session: &str,
    text: &str,
    image_count: usize,
    chips: serde_json::Value,
) -> PresentationEvent {
    let mut event = control(
        "draft_restore",
        json!({
            "text": text,
            "imageCount": image_count,
            "recovery": true,
            "sessionId": session,
            "chips": chips,
        }),
    );
    event.session_id = Some(session.to_string());
    event
}

#[test]
fn prestep_recovery_binds_the_chip_to_its_token_ordinal_not_the_first_literal() {
    let text = "literal [Image #2] then the real [Image #1]";
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    model.apply(&control("session_reset", json!({ "sessionId": "s1" })));
    model.apply(&recovery_image_payload(
        "s1",
        text,
        1,
        json!([{ "displayNumber": 1, "tokenOrdinal": 0, "mediaType": "image/png", "dataB64": "AQID" }]),
    ));
    assert!(model.consume_draft_restore(&mut textarea));
    assert_eq!(textarea.text(), text);
    let expected = text.find("[Image #1]").unwrap();
    assert_eq!(textarea.elements().len(), 1);
    assert_eq!(
        textarea.elements()[0].range.start,
        expected,
        "the literal [Image #2] must not be claimed"
    );
}

#[test]
fn prestep_recovery_binds_after_textarea_normalization_and_unicode_prefix() {
    let text = "前缀\temoji 🙂 [Image #1]";
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    model.apply(&control("session_reset", json!({ "sessionId": "s1" })));
    model.apply(&recovery_image_payload(
        "s1",
        text,
        1,
        json!([{ "displayNumber": 1, "tokenOrdinal": 0, "mediaType": "image/png", "dataB64": "AQID" }]),
    ));
    assert!(model.consume_draft_restore(&mut textarea));
    let normalized = textarea.text().to_string();
    let expected = normalized.find("[Image #1]").unwrap();
    assert_eq!(textarea.elements().len(), 1);
    assert_eq!(
        textarea.elements()[0].range.start,
        expected,
        "ranges are computed on the real buffer after set_text normalization"
    );
}

#[test]
fn prestep_recovery_rejects_missing_chip_placeholder_as_a_whole_payload() {
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    model.apply(&control("session_reset", json!({ "sessionId": "s1" })));
    model.apply(&recovery_image_payload(
        "s1",
        "see [Image #1]",
        1,
        json!([{ "displayNumber": 2, "tokenOrdinal": 0, "mediaType": "image/png", "dataB64": "AQID" }]),
    ));
    assert!(model.consume_draft_restore(&mut textarea));
    assert_eq!(
        textarea.text(),
        "",
        "invalid recovery never applies a partial text draft"
    );
    assert!(model.image_chips().is_empty());
    assert!(line_text(&model.command_hint_line().unwrap()).contains("恢复失败"));
}

#[test]
fn prestep_recovery_rejects_explicit_empty_chips_when_image_count_claims_images() {
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    model.apply(&control("session_reset", json!({ "sessionId": "s1" })));
    model.apply(&recovery_image_payload(
        "s1",
        "see [Image #1]",
        1,
        json!([]),
    ));
    assert!(model.consume_draft_restore(&mut textarea));
    assert_eq!(textarea.text(), "");
    assert!(line_text(&model.command_hint_line().unwrap()).contains("恢复失败"));
}

#[test]
fn prestep_recovery_allows_a_true_text_only_literal_placeholder() {
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    model.apply(&control("session_reset", json!({ "sessionId": "s1" })));
    model.apply(&recovery_image_payload(
        "s1",
        "literal [Image #1] only",
        0,
        json!([]),
    ));
    assert!(model.consume_draft_restore(&mut textarea));
    assert_eq!(textarea.text(), "literal [Image #1] only");
    assert!(model.image_chips().is_empty());
}

fn recovery_diagnostics(session: &str, messages: serde_json::Value) -> PresentationEvent {
    let mut event = control(
        "draft_restore",
        json!({
            "text": "",
            "imageCount": 0,
            "recovery": true,
            "sessionId": session,
            "diagnostics": messages,
        }),
    );
    event.session_id = Some(session.to_string());
    event
}

#[test]
fn prestep_recovery_failure_diagnostic_waits_for_its_source_session() {
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    model.apply(&control("session_reset", json!({ "sessionId": "s2" })));
    model.apply(&recovery_diagnostics(
        "s1",
        json!(["source input could not be restored"]),
    ));
    assert!(!model.consume_draft_restore(&mut textarea));
    assert_eq!(
        textarea.text(),
        "",
        "a foreign diagnostic must not touch the new session"
    );
    assert!(
        model.command_hint_line().is_none(),
        "and must not toast here"
    );
    model.apply(&control("session_reset", json!({ "sessionId": "s1" })));
    assert!(model.consume_draft_restore(&mut textarea));
    assert_eq!(textarea.text(), "", "diagnostic-only is not an empty draft");
    assert!(
        line_text(&model.command_hint_line().unwrap()).contains("could not be restored"),
        "the source session sees the preserved failure reason"
    );
}

#[test]
fn invalid_recovery_payload_is_diagnosed_at_enqueue_and_never_applied_to_a_foreign_session() {
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    model.apply(&control("session_reset", json!({ "sessionId": "s2" })));
    model.apply(&recovery_image_payload(
        "s1",
        "see [Image #1]",
        1,
        json!([{ "displayNumber": 2, "tokenOrdinal": 0, "mediaType": "image/png", "dataB64": "AQID" }]),
    ));
    assert!(!model.consume_draft_restore(&mut textarea));
    assert_eq!(
        textarea.text(),
        "",
        "a foreign invalid payload cannot touch s2"
    );
    assert!(
        model.command_hint_line().is_none(),
        "and must not toast in s2"
    );
    model.apply(&control("session_reset", json!({ "sessionId": "s1" })));
    assert!(model.consume_draft_restore(&mut textarea));
    assert_eq!(
        textarea.text(),
        "",
        "the invalid payload was replaced by a diagnostic-only entry, not applied"
    );
    assert!(model.image_chips().is_empty());
    assert!(
        line_text(&model.command_hint_line().unwrap()).contains("恢复失败"),
        "the source session sees the enqueue-time rejection"
    );
}

fn recovery_test_chip(display_number: usize, token_ordinal: usize) -> serde_json::Value {
    json!({
        "displayNumber": display_number,
        "tokenOrdinal": token_ordinal,
        "mediaType": "image/png",
        "dataB64": "AQID",
        "name": "test.png"
    })
}

fn malformed_recovery_cases() -> Vec<(&'static str, serde_json::Value)> {
    vec![
        (
            "chips is not an array",
            json!({
                "text": "foreign malformed payload",
                "imageCount": 0,
                "recovery": true,
                "sessionId": "src",
                "chips": "not-an-array"
            }),
        ),
        (
            "a chip has no mediaType",
            json!({
                "text": "foreign [Image #1]",
                "imageCount": 1,
                "recovery": true,
                "sessionId": "src",
                "chips": [{
                    "displayNumber": 1,
                    "tokenOrdinal": 0,
                    "dataB64": "AQID"
                }]
            }),
        ),
        (
            "a chip has displayNumber 0",
            json!({
                "text": "foreign [Image #1]",
                "imageCount": 1,
                "recovery": true,
                "sessionId": "src",
                "chips": [recovery_test_chip(0, 0)]
            }),
        ),
        (
            "diagnostics is not an array",
            json!({
                "text": "",
                "imageCount": 0,
                "recovery": true,
                "sessionId": "src",
                "diagnostics": "not-an-array"
            }),
        ),
        (
            "a diagnostic item is not a string",
            json!({
                "text": "",
                "imageCount": 0,
                "recovery": true,
                "sessionId": "src",
                "diagnostics": ["ok", 7]
            }),
        ),
        (
            "imageCount is a string",
            json!({
                "text": "foreign",
                "imageCount": "1",
                "recovery": true,
                "sessionId": "src"
            }),
        ),
        (
            "imageCount is negative",
            json!({
                "text": "foreign",
                "imageCount": -1,
                "recovery": true,
                "sessionId": "src"
            }),
        ),
        (
            "imageCount is fractional",
            json!({
                "text": "foreign",
                "imageCount": 1.5,
                "recovery": true,
                "sessionId": "src"
            }),
        ),
        (
            "recovery is not a boolean",
            json!({
                "text": "foreign",
                "imageCount": 0,
                "recovery": "true",
                "sessionId": "src"
            }),
        ),
        (
            "text is not a string",
            json!({
                "text": 7,
                "imageCount": 0,
                "recovery": true,
                "sessionId": "src"
            }),
        ),
        (
            "text is missing",
            json!({
                "recovery": true,
                "imageCount": 0,
                "sessionId": "src"
            }),
        ),
    ]
}

#[test]
fn early_recovery_shape_errors_are_source_scoped_and_preserve_the_current_draft() {
    for (mode, envelope_source) in [("payload", "other-src"), ("envelope", "src")] {
        for (case, mut payload) in malformed_recovery_cases() {
            if mode == "envelope" {
                payload
                    .as_object_mut()
                    .expect("malformed case payload is an object")
                    .remove("sessionId");
            }
            let label = format!("{case} via {mode} source");
            let mut model = TimelineModel::new();
            let mut textarea = TextArea::new();
            model.apply(&control("session_reset", json!({ "sessionId": "dst" })));
            model.apply(&recovery_image_payload(
                "dst",
                "dst keeps [Image #1]",
                1,
                json!([recovery_test_chip(1, 0)]),
            ));
            assert!(
                model.consume_draft_restore(&mut textarea),
                "{label}: dst setup must restore"
            );
            let dst_text = textarea.text().to_string();
            let dst_chips = model.image_chips().to_vec();
            assert_eq!(dst_text, "dst keeps [Image #1]", "{label}: dst setup text");
            assert_eq!(dst_chips.len(), 1, "{label}: dst setup chip");
            assert!(
                model.command_hint_line().is_none(),
                "{label}: dst setup hint"
            );

            let mut event = control("draft_restore", payload);
            event.session_id = Some(envelope_source.to_string());
            model.apply(&event);
            assert!(
                !model.consume_draft_restore(&mut textarea),
                "{label}: a foreign malformed payload must not consume in dst"
            );
            assert_eq!(textarea.text(), dst_text, "{label}: dst text changed");
            assert_eq!(
                model.image_chips(),
                &dst_chips[..],
                "{label}: dst chip changed"
            );
            assert!(
                model.command_hint_line().is_none(),
                "{label}: dst must not see the foreign error"
            );

            if mode == "payload" {
                // The payload address must win over the differently-addressed
                // envelope; the envelope session must stay clean.
                model.apply(&control(
                    "session_reset",
                    json!({ "sessionId": envelope_source }),
                ));
                assert!(
                    !model.consume_draft_restore(&mut textarea),
                    "{label}: the payload address wins over the envelope"
                );
                assert!(
                    model.command_hint_line().is_none(),
                    "{label}: the envelope session must not see the error"
                );
            }

            model.apply(&control("session_reset", json!({ "sessionId": "src" })));
            textarea.set_text("");
            assert!(
                model.consume_draft_restore(&mut textarea),
                "{label}: the source session consumes the diagnostic"
            );
            assert_eq!(
                textarea.text(),
                "",
                "{label}: diagnostic-only is not a draft"
            );
            assert!(
                model.image_chips().is_empty(),
                "{label}: no chip at the source"
            );
            assert!(
                line_text(&model.command_hint_line().unwrap()).contains("恢复失败"),
                "{label}: the source session sees the rejection"
            );
        }
    }
}

#[test]
fn recovery_payload_without_usable_text_is_diagnosed_at_its_source() {
    for (label, payload) in [
        (
            "missing text",
            json!({
                "recovery": true,
                "imageCount": 0,
                "sessionId": "src"
            }),
        ),
        (
            "non-string text",
            json!({
                "text": 7,
                "recovery": true,
                "imageCount": 0,
                "sessionId": "src"
            }),
        ),
    ] {
        let mut model = TimelineModel::new();
        let mut textarea = TextArea::new();
        model.apply(&control("session_reset", json!({ "sessionId": "dst" })));
        model.apply(&control("draft_restore", payload));
        assert!(
            !model.consume_draft_restore(&mut textarea),
            "{label}: the foreign diagnostic waits for its source"
        );
        assert!(
            model.command_hint_line().is_none(),
            "{label}: dst must stay clean"
        );
        model.apply(&control("session_reset", json!({ "sessionId": "src" })));
        assert!(
            model.consume_draft_restore(&mut textarea),
            "{label}: the source consumes the rejection"
        );
        assert_eq!(textarea.text(), "", "{label}: no empty text draft");
        assert!(
            line_text(&model.command_hint_line().unwrap()).contains("恢复失败"),
            "{label}: the source sees the missing-text rejection"
        );
    }
}

#[test]
fn early_recovery_errors_keep_the_rule_based_source_fallback() {
    // recovery == true falls back to the control event's envelope session when
    // the payload carries no sessionId.
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    model.apply(&control("session_reset", json!({ "sessionId": "dst" })));
    let mut event = control(
        "draft_restore",
        json!({
            "text": "foreign",
            "imageCount": 0,
            "recovery": true,
            "chips": "not-an-array"
        }),
    );
    event.session_id = Some("src".to_string());
    model.apply(&event);
    assert!(
        model.command_hint_line().is_none(),
        "the envelope-addressed error must not toast in dst"
    );
    assert!(!model.consume_draft_restore(&mut textarea));
    model.apply(&control("session_reset", json!({ "sessionId": "src" })));
    assert!(model.consume_draft_restore(&mut textarea));
    assert!(
        line_text(&model.command_hint_line().unwrap()).contains("恢复失败"),
        "the envelope source sees the rejection"
    );
}

#[test]
fn legacy_restore_malformed_chips_keep_the_immediate_current_hint() {
    // recovery absent = legacy: the envelope fallback never applied, so the
    // malformed payload is surfaced immediately in the current session.
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    model.apply(&control("session_reset", json!({ "sessionId": "dst" })));
    let mut event = control(
        "draft_restore",
        json!({ "text": "legacy", "chips": "not-an-array" }),
    );
    event.session_id = Some("src".to_string());
    model.apply(&event);
    assert!(
        line_text(&model.command_hint_line().unwrap()).contains("恢复失败"),
        "legacy malformed payload keeps its current hint"
    );
    assert!(!model.consume_draft_restore(&mut textarea));
    assert_eq!(textarea.text(), "");
}

#[test]
fn recovery_shape_error_without_any_source_is_visible_immediately() {
    for (case, mut payload) in malformed_recovery_cases() {
        payload
            .as_object_mut()
            .expect("malformed case payload is an object")
            .remove("sessionId");
        let mut model = TimelineModel::new();
        let mut textarea = TextArea::new();
        model.apply(&control("session_reset", json!({ "sessionId": "s1" })));
        model.apply(&control("draft_restore", payload));
        assert!(
            line_text(&model.command_hint_line().unwrap()).contains("恢复失败"),
            "{case}: without any source address the current session sees the error"
        );
        assert!(
            !model.consume_draft_restore(&mut textarea),
            "{case}: the rejected payload is not queued"
        );
        assert_eq!(textarea.text(), "", "{case}");
        assert!(model.image_chips().is_empty(), "{case}");
    }
}

#[test]
fn valid_recovery_and_legacy_payloads_still_apply_after_the_single_parse_exit() {
    // Normal recovery payload with one real chip.
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    model.apply(&control("session_reset", json!({ "sessionId": "s1" })));
    model.apply(&recovery_image_payload(
        "s1",
        "normal [Image #1]",
        1,
        json!([recovery_test_chip(1, 0)]),
    ));
    assert!(model.consume_draft_restore(&mut textarea));
    assert_eq!(textarea.text(), "normal [Image #1]");
    assert_eq!(model.image_chips().len(), 1);

    // Image-only recovery: the producer synthesizes the placeholder text.
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    model.apply(&control("session_reset", json!({ "sessionId": "s1" })));
    model.apply(&recovery_image_payload(
        "s1",
        "[Image #3]",
        1,
        json!([recovery_test_chip(3, 0)]),
    ));
    assert!(model.consume_draft_restore(&mut textarea));
    assert_eq!(textarea.text(), "[Image #3]");
    assert_eq!(model.image_chips().len(), 1);
    assert_eq!(model.image_chips()[0].display_number, 3);

    // Text-only recovery carrying a literal placeholder token.
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    model.apply(&control("session_reset", json!({ "sessionId": "s1" })));
    model.apply(&recovery_image_payload(
        "s1",
        "literal [Image #1] only",
        0,
        json!([]),
    ));
    assert!(model.consume_draft_restore(&mut textarea));
    assert_eq!(textarea.text(), "literal [Image #1] only");
    assert!(model.image_chips().is_empty());

    // Legacy (recovery absent) text-only restore keeps its old behavior.
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    model.apply(&control("session_reset", json!({ "sessionId": "s1" })));
    model.apply(&control("draft_restore", json!({ "text": "legacy copy" })));
    assert!(model.consume_draft_restore(&mut textarea));
    assert_eq!(textarea.text(), "legacy copy");
}

#[test]
fn composer_has_three_rows_and_keeps_cursor_geometry() {
    struct ComposerFrame {
        rows: Vec<String>,
        rect: Rect,
        cursor: Option<Position>,
    }

    fn frame(width: u16, height: u16, draft: &str) -> ComposerFrame {
        let mut model = TimelineModel::new();
        let mut textarea = TextArea::new();
        textarea.set_text(draft);
        textarea.set_cursor(draft.len());
        let mut state = xai_ratatui_textarea::TextAreaState::default();
        let mut terminal = Terminal::with_options(
            FrameBackend::new(width, height),
            TerminalOptions {
                viewport: Viewport::Fullscreen,
            },
        )
        .expect("terminal");
        render_frame(&mut terminal, &mut model, &mut textarea, &mut state, true).expect("frame");
        let buf = &terminal.backend().buf;
        let rows = (0..height)
            .map(|y| (0..width).map(|x| buf[(x, y)].symbol()).collect::<String>())
            .collect::<Vec<_>>();
        ComposerFrame {
            rows,
            rect: model.composer_ta_rect().expect("composer rect"),
            cursor: terminal.backend().cursor,
        }
    }

    for (width, height) in [(60, 20), (80, 24), (120, 40), (80, 12)] {
        let composed = frame(width, height, "draft");
        let y = composed.rect.y;
        assert_eq!(y + 2, height, "{width}x{height}");
        assert!(
            composed.rows[(y - 1) as usize]
                .chars()
                .all(|cell| cell == '─')
        );
        assert!(composed.rows[y as usize].contains("draft"));
        assert!(composed.rows[(y + 1) as usize].trim().is_empty());
        assert_eq!(composed.rect.height, 1);
        let cursor = composed.cursor.expect("composer owns the hardware cursor");
        assert_eq!(cursor.y, y);
        assert_eq!(cursor.x, composed.rect.x + "draft".len() as u16);
    }
    let multiline = frame(80, 24, "one\ntwo\nthree");
    let y = multiline.rect.y as usize;
    assert_eq!(multiline.rect.height, 3);
    assert!(multiline.rows[y].contains("one"));
    assert!(multiline.rows[y + 2].contains("three"));
}
