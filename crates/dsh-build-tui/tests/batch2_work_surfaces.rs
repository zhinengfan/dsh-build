//! （docked 行布局 + J6 系列工作面照抄）测试。
//!
//! 锚点：Grok `views/agent.rs AgentViewLayout::compute`（面板 = prompt 上方
//! 堆叠行、压缩 scrollback 从不遮挡）、`todo_pane.rs`（永不自动 + Ctrl+T +
//! ≤10 行/15% + 空态计数 + show_done 默认显示）、`queue_pane.rs`（dock 槽
//! 位 ≤3 行）、`turn_status.rs:117-152`（idle 期常驻 ◎ 行，仅后台任务）。

use std::io::{self, Write};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use dsh_build_tui::terminal::Terminal;
use ratatui::backend::{Backend, ClearType, WindowSize};
use ratatui::buffer::{Buffer, Cell};
use ratatui::layout::{Position, Rect, Size};
use ratatui::{TerminalOptions, Viewport};
use serde_json::json;

use dsh_build_tui::SharedState;
use dsh_build_tui::dto::{PresentationEvent, kind};
use dsh_build_tui::tui::{TimelineModel, handle_key, render_frame};
use dsh_build_tui::work_surfaces::TodoModel;


fn control(kind_name: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(u32::MAX, kind_name, payload).with_control(true)
}

fn key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
    KeyEvent::new(code, modifiers)
}

fn work_snapshot(
    rev: u64,
    jobs: serde_json::Value,
    subagents: serde_json::Value,
) -> PresentationEvent {
    control(
        kind::WORK_SURFACE_SNAPSHOT,
        json!({
            "sessionId": "parent", "generation": 1, "revision": rev,
            "initial": false, "jobs": jobs, "subagents": subagents,
        }),
    )
}

fn todo_write(seq: u32, items: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind::TODO_WRITE, json!({ "todos": items }))
}

/// Recording backend with a persistent full-screen buffer（同
/// minimal_frame_order 的做法；Fullscreen 帧按整屏重绘，persistent buffer 即
/// 最终屏面）。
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

    fn text(&self) -> Vec<String> {
        let mut rows = Vec::new();
        for y in 0..self.buf.area.height {
            let mut row = String::new();
            for x in 0..self.buf.area.width {
                row.push_str(self.buf[(x, y)].symbol());
            }
            rows.push(row.trim_end().to_string());
        }
        rows
    }

    /// 去空白文本（CJK 宽字符的续行格是空格，内容断言须先剥离）。
    fn condensed_rows(&self) -> Vec<String> {
        self.text()
            .into_iter()
            .map(|row| row.chars().filter(|c| !c.is_whitespace()).collect())
            .collect()
    }

    fn condensed(&self) -> String {
        self.condensed_rows().join("\n")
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

fn fullscreen_terminal(backend: FrameBackend) -> Terminal<FrameBackend> {
    Terminal::with_options(
        backend,
        TerminalOptions {
            viewport: Viewport::Fullscreen,
        },
    )
    .expect("terminal")
}

/// 一个带两回合可读时间线的 Fullscreen 模型。
fn timeline_model() -> TimelineModel {
    let mut model = TimelineModel::new();
    model.apply(&PresentationEvent::new(
        1,
        kind::USER_MESSAGE,
        json!({ "content": "第一回合提问" }),
    ));
    model.apply(&PresentationEvent::new(
        2,
        kind::ASSISTANT_MESSAGE,
        json!({ "content": "第一回合回答" }),
    ));
    model.apply(&PresentationEvent::new(
        3,
        kind::USER_MESSAGE,
        json!({ "content": "第二回合提问" }),
    ));
    model.apply(&PresentationEvent::new(
        4,
        kind::ASSISTANT_MESSAGE,
        json!({ "content": "第二回合回答" }),
    ));
    model
}

fn render_frame_to_string(model: &mut TimelineModel) -> String {
    let mut terminal = fullscreen_terminal(FrameBackend::new(100, 30));
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    let mut textarea_state = xai_ratatui_textarea::TextAreaState::default();
    render_frame(
        &mut terminal,
        model,
        &mut textarea,
        &mut textarea_state,
        true,
    )
    .expect("frame ok");
    terminal.backend().condensed()
}


#[test]
fn todo_write_never_auto_opens_live_or_on_replay() {
    // live 路径：todo_write 只落数据。
    let mut live = TimelineModel::new();
    live.apply(&todo_write(
        1,
        json!([{ "content": "探测", "status": "in_progress" }]),
    ));
    assert!(
        !live.todo_panel_open(),
        "live todo_write never opens the panel"
    );
    assert!(!live.todo_focused());
    assert_eq!(live.presentation().todo().items().len(), 1);

    // resume 回放：整段日志从零重放，同样不开（「resume 也不开」）。
    let mut replay = TimelineModel::new();
    replay.apply(&PresentationEvent::new(1, kind::TURN, json!({ "turn": 1 })));
    replay.apply(&todo_write(
        2,
        json!([
            { "content": "探测", "status": "completed" },
            { "content": "实施", "status": "in_progress" },
        ]),
    ));
    replay.apply(&todo_write(
        3,
        json!([{ "content": "实施", "status": "in_progress" }]),
    ));
    assert!(!replay.todo_panel_open(), "replayed todo_write never opens");
    assert_eq!(replay.presentation().todo().items().len(), 1);
}


#[test]
fn ctrl_t_opens_and_closes_team_without_changing_mode_or_draft() {
    for mode in ["fullscreen", "minimal"] {
        let shared = SharedState::new();
        let mut textarea = xai_ratatui_textarea::TextArea::new();
        textarea.set_text("draft");
        let mut model = TimelineModel::new();
        model.apply(&control(kind::SCREEN_MODE, json!({"mode":mode})));
        model.apply(&work_snapshot(1, json!([]), json!([])));
        let ctrl_t = key(KeyCode::Char('t'), KeyModifiers::CONTROL);
        handle_key(&ctrl_t, &shared, &mut textarea, &mut model);
        assert!(
            model.selection_modal_open(),
            "{mode}: workbench opens even without Team"
        );
        assert!(!model.todo_panel_open());
        assert!(shared.sink.lock().unwrap().drain().is_empty());
        handle_key(&ctrl_t, &shared, &mut textarea, &mut model);
        assert!(!model.selection_modal_open());
        assert_eq!(textarea.text(), "draft");
        assert!(shared.sink.lock().unwrap().drain().is_empty());
    }
}

#[test]
fn team_workbench_mode_requires_a_preview_and_confirmation_in_both_directions() {
    let shared = SharedState::new();
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    let mut model = TimelineModel::new();
    let team = |revision, enabled| {
        control(
            kind::WORK_SURFACE_SNAPSHOT,
            json!({
                "sessionId":"parent", "generation":1, "revision":revision,
                "initial":false, "jobs":[], "subagents":[],
                "team":{"available":true, "enabled":enabled, "saving":false, "tasks":[],
                        "mode": {"revision": revision, "profile": "demo", "access": "available", "stage": "idle"},}
            }),
        )
    };
    let press = |code, mods, textarea: &mut _, model: &mut _| {
        handle_key(&key(code, mods), &shared, textarea, model);
    };
    let mode_key = KeyCode::Char('m');
    let toggle = KeyCode::Char('t');
    model.apply(&team(1, false));
    press(toggle, KeyModifiers::CONTROL, &mut textarea, &mut model);
    assert!(model.selection_modal_open());
    assert!(shared.sink.lock().unwrap().drain().is_empty());

    press(mode_key, KeyModifiers::NONE, &mut textarea, &mut model);
    assert!(shared.sink.lock().unwrap().drain().is_empty());
    press(
        KeyCode::Enter,
        KeyModifiers::NONE,
        &mut textarea,
        &mut model,
    );
    let enable = shared.sink.lock().unwrap().drain();
    assert_eq!(enable.len(), 1);
    assert_eq!(enable[0].r#type, "team-mode");
    assert_eq!(enable[0].scope.as_deref(), Some("enable"));
    assert_eq!(enable[0].session_id.as_deref(), Some("parent"));
    assert_eq!(enable[0].generation, Some(1));

    assert_eq!(enable[0].revision, Some(1));
    model.apply(&team(2, true));
    press(KeyCode::Esc, KeyModifiers::NONE, &mut textarea, &mut model);
    press(toggle, KeyModifiers::CONTROL, &mut textarea, &mut model);
    assert!(!model.selection_modal_open());
    press(toggle, KeyModifiers::CONTROL, &mut textarea, &mut model);
    assert!(shared.sink.lock().unwrap().drain().is_empty());

    press(mode_key, KeyModifiers::NONE, &mut textarea, &mut model);
    press(toggle, KeyModifiers::CONTROL, &mut textarea, &mut model);
    assert!(model.selection_modal_open());
    assert!(shared.sink.lock().unwrap().drain().is_empty());
    press(KeyCode::Esc, KeyModifiers::NONE, &mut textarea, &mut model);
    assert!(model.selection_modal_open());
    assert!(shared.sink.lock().unwrap().drain().is_empty());

    press(mode_key, KeyModifiers::NONE, &mut textarea, &mut model);
    press(
        KeyCode::Enter,
        KeyModifiers::NONE,
        &mut textarea,
        &mut model,
    );
    let disable = shared.sink.lock().unwrap().drain();
    assert_eq!(disable.len(), 1);
    assert_eq!(disable[0].r#type, "team-mode");
    assert_eq!(disable[0].scope.as_deref(), Some("disable"));
    assert_eq!(disable[0].session_id.as_deref(), Some("parent"));
    assert_eq!(disable[0].generation, Some(1));
    assert_eq!(disable[0].revision, Some(2));
}

#[test]
fn closed_idle_todo_retains_last_snapshot_until_explicit_open() {
    // 面板默认隐藏：有未完成计划时也不在输入区上方留任何摘要/清单行
    // （对齐宿主语义、回退 Grok 的不展示）。
    let shared = SharedState::new();
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    let mut model = timeline_model();
    model.apply(&todo_write(
        5,
        json!([
            { "content": "待处理任务甲", "status": "pending" },
            { "content": "进行中任务乙", "status": "in_progress" },
        ]),
    ));
    assert!(!model.todo_panel_open(), "todo_write never opens the panel");
    let screen = render_frame_to_string(&mut model);
    assert!(
        !screen.contains("待处理任务甲") && !screen.contains("进行中任务乙"),
        "a closed panel renders no todo rows and no summary: {screen}"
    );
    assert!(
        screen.contains("第二回合回答"),
        "timeline stays visible: {screen}"
    );
    // 关着时键盘归 composer：输入落进草稿，不触发任何面板动作。
    handle_key(
        &key(KeyCode::Char('x'), KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(textarea.text(), "x");

    // Ctrl+T 仍手动打开既有完整面板：全部行 + 状态字形都在。
    model.open_todo_panel();
    assert!(model.todo_panel_open() && model.todo_focused());
    let expanded = render_frame_to_string(&mut model);
    assert!(
        expanded.contains("待处理任务甲") && expanded.contains("进行中任务乙"),
        "the full panel shows every row: {expanded}"
    );
    assert!(
        expanded.contains('□') && expanded.contains('▶'),
        "the full panel keeps its status glyphs: {expanded}"
    );

    // 再按 Ctrl+T 关闭：焦点回 composer，输入照常落进草稿。
    handle_key(
        &key(KeyCode::Esc, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(!model.todo_panel_open() && !model.todo_focused());
    handle_key(
        &key(KeyCode::Char('y'), KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(textarea.text(), "xy");
}


#[test]
fn todo_opens_as_the_shared_modal_sheet_with_title_rows_and_counts() {
    let mut model = timeline_model();
    model.apply(&todo_write(
        5,
        json!([
            { "content": "任务甲", "status": "in_progress" },
            { "content": "任务乙", "status": "pending" },
        ]),
    ));
    // Data alone never opens anything (contract kept).
    assert!(!model.todo_panel_open());
    model.open_todo_panel();
    assert!(model.todo_sheet_open(), "/todo opens the shared sheet");

    let mut terminal = fullscreen_terminal(FrameBackend::new(100, 30));
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    let mut state = xai_ratatui_textarea::TextAreaState::default();
    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, true).unwrap();
    let rows = terminal.backend().condensed_rows();
    let screen = rows.join("\n");
    // The sheet chrome: title, header counts and both rows inside one panel.
    assert!(screen.contains("待办清单"), "sheet title renders: {screen}");
    assert!(
        screen.contains("任务甲") && screen.contains("任务乙"),
        "every row renders: {screen}"
    );
    let title_y = rows
        .iter()
        .position(|row| row.contains("进行中1") && row.contains("待办1") && row.contains("完成0"))
        .unwrap_or_else(|| panic!("progress title row renders: {rows:?}"));
    let first_row_y = rows.iter().position(|row| row.contains("任务甲")).unwrap();
    assert!(
        title_y < first_row_y,
        "the progress header sits above the rows: title={title_y} row={first_row_y}"
    );
    // A ModalSheet: centered with margins, not the whole screen, and the
    // composer/timeline context stays visible around it.
    assert!(
        first_row_y > 0,
        "the timeline above stays visible: {rows:?}"
    );
    assert!(
        rows.iter().any(|row| row.contains("输入消息")),
        "the composer stays visible below: {rows:?}"
    );
    let border = rows
        .iter()
        .find_map(|row| row.find('╭').map(|start| &row[start..]))
        .expect("rounded top border");
    assert!(
        unicode_width::UnicodeWidthStr::width(border.trim_end()) < 100,
        "the sheet keeps right/left margins instead of spanning the screen: {border:?}"
    );
}

#[test]
fn the_todo_sheet_is_bounded_and_survives_the_narrow_window() {
    // 60×20: the sheet still fits, keeps its rows, and never exceeds the area.
    let mut model = timeline_model();
    model.apply(&todo_write(
        5,
        json!(
            (1..=12)
                .map(|i| json!({ "content": format!("任务{i}"), "status": "pending" }))
                .collect::<Vec<_>>()
        ),
    ));
    model.open_todo_panel();
    let mut terminal = fullscreen_terminal(FrameBackend::new(60, 20));
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    let mut state = xai_ratatui_textarea::TextAreaState::default();
    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, true).unwrap();
    let rows = terminal.backend().condensed_rows();
    assert_eq!(rows.len(), 20, "no vertical overflow: {rows:?}");
    assert!(
        rows.iter().any(|row| row.contains("待办清单")),
        "title fits 60 columns: {rows:?}"
    );
    assert!(
        rows.iter().any(|row| row.contains("任务1")),
        "rows render: {rows:?}"
    );
    // Inspect the buffer columns so spaces and CJK continuation cells count.
    let buffer = &terminal.backend().buf;
    let top = (0..20)
        .find(|&y| (0..60).any(|x| buffer[(x, y)].symbol() == "╭"))
        .unwrap();
    let left = (0..60).find(|&x| buffer[(x, top)].symbol() == "╭").unwrap();
    let right = (left + 1..60)
        .find(|&x| buffer[(x, top)].symbol() == "╮")
        .unwrap();
    assert!(left >= 2 && right <= 57 && (left + right).abs_diff(59) <= 1);
    let row = rows.iter().position(|row| row.contains("任务1")).unwrap() as u16;
    assert!(row > top);
    assert_eq!(buffer[(left, row)].symbol(), "│");
    assert_eq!(buffer[(right, row)].symbol(), "│");
}


#[test]
fn todo_completed_items_visible_by_default_and_dock_scrolls_within_budget() {
    let mut todo = TodoModel::default();
    todo.apply(
        (1..=12)
            .map(|i| dsh_build_tui::work_surfaces::TodoItem {
                content: format!("item {i}"),
                status: if i <= 3 {
                    "completed".into()
                } else {
                    "pending".into()
                },
            })
            .collect(),
    );
    todo.open_and_focus();
    // 默认（未按 h）completed 以 ✓ 呈现。
    let dock = todo.dock_lines(8, 60, false);
    assert!(dock.iter().take(3).all(|l| l.to_string().contains("✓")));
    // 高度预算（此处 4 行）内窗口滚动，选中之行始终可见，无提示行。
    for _ in 0..11 {
        todo.move_selected(1);
    }
    let bottom = todo.dock_lines(4, 60, true);
    assert_eq!(bottom.len(), 4, "window = height budget");
    let joined: String = bottom.iter().map(|l| l.to_string()).collect();
    assert!(
        joined.contains("item 12"),
        "selection kept visible: {joined}"
    );
    assert!(!joined.contains('+'), "no hint row in the dock: {joined}");
}


#[test]
fn unfocused_todo_dock_renders_no_selection_marker() {
    let mut todo = TodoModel::default();
    todo.apply(json_to_items());
    todo.open_and_focus(); // open + focused
    let focused = todo.dock_lines(4, 40, true);
    assert!(focused.iter().any(|l| l.to_string().contains('▎')));
    todo.unfocus();
    let unfocused = todo.dock_lines(4, 40, false);
    assert!(unfocused.iter().all(|l| !l.to_string().contains('▎')));
}

fn json_to_items() -> Vec<dsh_build_tui::work_surfaces::TodoItem> {
    (1..=6)
        .map(|i| dsh_build_tui::work_surfaces::TodoItem {
            content: format!("item {i}"),
            status: "pending".into(),
        })
        .collect()
}


#[test]
fn fullscreen_persistent_running_row_renders_above_the_composer_and_reverts() {
    let mut model = timeline_model();
    for (revision, jobs) in [
        (
            1,
            json!([{"id":"job-1","kind":"bash","label":"sleep","status":"running","origin": "tool", "owner": "parent", "scope": "current","reported":false}]),
        ),
        (2, json!([])),
    ] {
        model.apply(&control(kind::WORK_SURFACE_SNAPSHOT,json!({
            "sessionId":"parent","generation":1,"revision":revision,"initial":false,
            "subagents":[],"jobs":jobs,"team":{"available":true,"enabled":true,"saving":false,"tasks":[]}
        })));
        let screen = render_frame_to_string(&mut model);
        assert_eq!(screen.contains("/team"), revision == 1, "{screen}");
        if revision == 1 {
            let lines = screen.lines().collect::<Vec<_>>();
            let row = lines
                .iter()
                .position(|line| line.contains("/team"))
                .unwrap();
            assert!(lines.iter().skip(row + 1).any(|line| line.contains('❯')));
        }
    }
}


#[test]
fn team_pane_opens_once_in_both_modes_and_enter_selects_a_member() {
    use dsh_build_tui::{SharedState, tui::handle_key};
    for mode in ["fullscreen", "minimal"] {
        let shared = SharedState::new();
        let mut editor = xai_ratatui_textarea::TextArea::new();
        let mut model = timeline_model();
        model.apply(&control(kind::SCREEN_MODE, json!({"mode":mode})));
        model.apply(&control(kind::TASKS_PANE_OPEN, json!({})));
        model.apply(&control(kind::WORK_SURFACE_SNAPSHOT,json!({
            "sessionId":"parent","generation":1,"revision":1,"initial":false,"jobs":[],
            "subagents":[{"kind":"child","id":"c1","activity":"running","mode":"continuable","label":"scout"}],
            "team":{"available":true,"enabled":true,"saving":false,"tasks":[]}
        })));
        assert!(model.modal_overlay_open());
        let screen = render_frame_to_string(&mut model);
        assert!(
            screen.contains("scout") && screen.contains("Team"),
            "{mode}: {screen}"
        );
        handle_key(
            &key(KeyCode::Enter, KeyModifiers::NONE),
            &shared,
            &mut editor,
            &mut model,
        );
        let actions = shared.sink.lock().unwrap().drain();
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].r#type, "subagent-transcript-open");
        assert_eq!(actions[0].child_session_id.as_deref(), Some("c1"));
        handle_key(
            &key(KeyCode::Esc, KeyModifiers::NONE),
            &shared,
            &mut editor,
            &mut model,
        );
        assert!(!model.modal_overlay_open());
        let closed = render_frame_to_string(&mut model);
        assert!(!closed.contains("scout"), "{mode}: {closed}");
    }
}


#[test]
fn transcript_top_bar_carries_model_derived_from_child_request_meta() {
    let mut model = timeline_model();
    model.apply(&work_snapshot(
        1,
        json!([]),
        json!([{ "kind": "child", "id": "c1", "activity": "running", "mode": "continuable", "label": "scout" }]),
    ));
    // 子会话事件含 request/context（官方扁平 `{ provider, model, ... }`）。
    model.apply(
        &PresentationEvent::new(
            u32::MAX,
            kind::SUBAGENT_TRANSCRIPT,
            json!({
                "parentSessionId": "parent", "childSessionId": "c1",
                "generation": 1, "revision": 1, "mode": "continuable",
                "label": "scout", "activity": "running",
                "events": [
                    { "seq": 1, "kind": "user_message", "payload": { "content": "go" } },
                    { "seq": 2, "kind": "request_context",
                      "payload": { "provider": "deepseek", "model": "deepseek-v4-flash" } }
                ]
            }),
        )
        .with_control(true),
    );
    assert!(model.transcript_open());
    let lines: Vec<String> = model
        .transcript_lines(80, 12)
        .iter()
        .map(|l| l.to_string())
        .collect();
    assert!(
        lines[0].contains("deepseek-v4-flash"),
        "top bar carries the child model: {lines:?}"
    );
    // 无 request 元数据 → 无 model 段（无数据省略）。
    model.apply(
        &PresentationEvent::new(
            u32::MAX,
            kind::SUBAGENT_TRANSCRIPT,
            json!({
                "parentSessionId": "parent", "childSessionId": "c1",
                "generation": 1, "revision": 2, "mode": "continuable",
                "label": "scout", "activity": "running",
                "events": [{ "seq": 1, "kind": "user_message", "payload": { "content": "go" } }]
            }),
        )
        .with_control(true),
    );
    let lines: Vec<String> = model
        .transcript_lines(80, 12)
        .iter()
        .map(|l| l.to_string())
        .collect();
    assert!(
        !lines[0].contains("deepseek"),
        "absent meta renders no model segment: {lines:?}"
    );
}


#[test]
fn queue_dock_rows_are_bounded_and_scroll_with_selection() {
    let mut model = timeline_model();
    model.apply(&control(
        kind::SUBMISSION_QUEUE,
        json!({ "items": [
            { "id": "a", "kind": "prompt", "state": "queued", "summary": "first", "cancellable": true, "steerable": false },
            { "id": "b", "kind": "prompt", "state": "queued", "summary": "second", "cancellable": true, "steerable": false },
            { "id": "c", "kind": "prompt", "state": "queued", "summary": "third", "cancellable": true, "steerable": false },
            { "id": "d", "kind": "prompt", "state": "queued", "summary": "fourth", "cancellable": true, "steerable": false }
        ]}),
    ));
    model.queue_mut().open();
    let dock = work_dock_of(&mut model);
    assert_eq!(
        dock.len(),
        3,
        "queue dock caps at MAX_QUEUE_HEIGHT=3 (Grok queue_pane.rs:374)"
    );
    let joined: String = dock.iter().map(|l| l.to_string()).collect();
    assert!(joined.contains("first"), "window starts at top: {joined}");
    // 选中下移 → 窗口跟随（Grok ListPane 同义）。
    model
        .queue_mut()
        .handle_key(&KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    model
        .queue_mut()
        .handle_key(&KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    model
        .queue_mut()
        .handle_key(&KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    let dock = work_dock_of(&mut model);
    assert_eq!(dock.len(), 3);
    let joined: String = dock.iter().map(|l| l.to_string()).collect();
    assert!(
        joined.contains("fourth"),
        "window follows selection: {joined}"
    );
    assert!(
        !joined.contains("first"),
        "scrolled-out row leaves the window: {joined}"
    );
}

fn work_dock_of(model: &mut TimelineModel) -> Vec<ratatui::text::Line<'static>> {
    // 经内部渲染槽路径取队列 dock 行（与 render_fullscreen_frame 同一来源）。
    model.queue_mut().dock_lines(3, 90)
}

#[test]
fn small_viewport_with_queue_and_multiline_draft_keeps_composer_inside_frame() {
    for height in [7, 8, 10, 12, 16, 20, 30] {
        let mut model = timeline_model();
        model.apply(&control(
            "submission_queue",
            json!({"items": (0..4).map(|i|
            json!({"id":format!("q{i}"),"kind":"prompt","state":"queued",
                "summary":format!("queued {i}"),"cancellable":true,"steerable":true})
        ).collect::<Vec<_>>()}),
        ));
        model.apply(&PresentationEvent::new(5, kind::TURN, json!({"turn":3})));
        let mut textarea = xai_ratatui_textarea::TextArea::new();
        textarea.set_text("COMPOSER_SENTINEL\nline2\nline3\nline4\nline5\nline6\nline7\nline8");
        let mut terminal = fullscreen_terminal(FrameBackend::new(80, height));
        let mut state = xai_ratatui_textarea::TextAreaState::default();
        render_frame(&mut terminal, &mut model, &mut textarea, &mut state, true).unwrap();
        assert!(
            terminal.backend().condensed().contains("COMPOSER_SENTINEL"),
            "height={height}"
        );
        let composer = model.composer_ta_rect().expect("visible composer");
        assert!(composer.bottom() < height, "status row at height={height}");
        assert!(terminal.backend().text()[composer.y as usize - 1].contains("────"));
    }
}

#[test]
fn compressed_approval_keeps_both_decision_rows_visible() {
    for height in [7, 8, 10, 12, 16] {
        let mut model = timeline_model();
        model.apply(&PresentationEvent::new(
            5,
            kind::TOOL_CALL,
            json!({
                "name": "bash", "callId": "approval-c",
                "view": {"card": "terminal", "title": "rm -rf build/",
                    "description": "detail1\ndetail2\ndetail3\ndetail4\ndetail5"}
            }),
        ));
        model.apply(&PresentationEvent::new(
            6,
            kind::APPROVAL_REQUEST,
            json!({"requestId":"ap-test","revision":1,"toolName": "bash", "callId": "approval-c"}),
        ).with_control(true));
        let mut textarea = xai_ratatui_textarea::TextArea::new();
        let mut terminal = fullscreen_terminal(FrameBackend::new(80, height));
        render_frame(
            &mut terminal,
            &mut model,
            &mut textarea,
            &mut Default::default(),
            true,
        )
        .unwrap();
        let screen = terminal.backend().condensed();
        assert!(
            screen.contains("[1]") && screen.contains("[2]"),
            "height={height}: {screen}"
        );
        assert!(model.card_keyboard());
    }
}

#[test]
fn long_jump_list_and_wrapped_resume_keep_selected_target_visible() {
    let mut model = timeline_model();
    // guard requires >=2 turn anchors before the picker opens.
    for (seq, turn) in [(10u32, 1u64), (20, 2)] {
        model.apply(&PresentationEvent::new(
            seq,
            kind::TURN,
            json!({ "turn": turn }),
        ));
        if turn == 1 {
            model.apply(&PresentationEvent::new(
                seq + 1,
                kind::TURN,
                json!({ "turn": turn, "reason": { "kind": "completed" } }),
            ));
        }
    }
    model.apply(&control(kind::JUMP_PICKER, json!({})));
    let picker = model.jump_picker_mut().unwrap();
    picker.rows = (1..=30)
        .map(|turn| dsh_build_tui::jump_picker::JumpRow {
            turn,
            label: format!("ROW_SENTINEL_{turn}"),
            outcome: dsh_build_tui::fullscreen::TurnOutcome::Success,
        })
        .collect();
    picker.cursor = 29;
    assert!(render_frame_to_string(&mut model).contains("ROW_SENTINEL_30"));

    let mut model = timeline_model();
    model.apply(&control(
        kind::RESUME_PICKER,
        json!({
            "sessions": (0..30).map(|i| json!({"sessionId": format!("s{i}"),
                "title": format!("TARGET_{i}_{}", "long title ".repeat(30))})).collect::<Vec<_>>()
        }),
    ));
    // 行数 = 载荷行数（「新建会话」补行已退役），光标落在末行。
    model.resume_picker_mut().unwrap().cursor = 29;
    assert!(render_frame_to_string(&mut model).contains("TARGET_29_"));
}
