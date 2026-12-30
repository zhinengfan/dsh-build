//! 阶段 3 收尾回归：只有后台命令能力的合法宿主。
//!
//! 一个合法宿主配置可以只提供 `jobs`，没有 `agentTeams`/子代理能力。此时
//! `work_surface_snapshot` 仍带一个诚实的 `team` 段（`available:false`），
//! 旧 Tasks 停靠面板已退役 —— 它既不会自动弹出，也不会被 `/team` 事件当成
//! 唯一工作台之外的退路。唯一工作台保持一行摘要，Commands 标签仍能看到并
//! 停止后台命令。

use std::io::{self, Write};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use dsh_build_tui::SharedState;
use dsh_build_tui::dto::{PresentationEvent, kind};
use dsh_build_tui::terminal::Terminal;
use dsh_build_tui::tui::{TimelineModel, handle_key, render_frame};
use ratatui::backend::{Backend, ClearType, WindowSize};
use ratatui::buffer::{Buffer, Cell};
use ratatui::layout::{Position, Rect, Size};
use ratatui::{TerminalOptions, Viewport};
use serde_json::{Value, json};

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

    /// 去空白文本（CJK 宽字符的续行格是空格，内容断言须先剥离）。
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

fn control(kind_name: &str, payload: Value) -> PresentationEvent {
    PresentationEvent::new(u32::MAX, kind_name, payload).with_control(true)
}

fn key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
    KeyEvent::new(code, modifiers)
}

/// 只有 jobs 能力的宿主快照：**没有** `team` 段（老日志/无 Team 服务的合法
/// 形态）。后台命令仍在运行。
fn jobs_only_snapshot(generation: u64, revision: u64, job_status: &str) -> PresentationEvent {
    control(
        kind::WORK_SURFACE_SNAPSHOT,
        json!({
            "sessionId": "parent", "generation": generation, "revision": revision,
            "initial": false,
            "jobs": [{
                "id": "bash-1", "kind": "bash", "label": "sleep 5",
                "status": job_status, "origin": "tool", "owner": "parent", "scope": if matches!(job_status, "running" | "stopping") { "current" } else { "record" }, "startedAt": 1.0
            }],
            "subagents": []
        }),
    )
}

fn enter(model: &mut TimelineModel) {
    model.apply(&control(
        kind::CHAT_START,
        json!({ "sessionId": "parent", "generation": 1 }),
    ));
}

fn render(model: &mut TimelineModel) -> String {
    let mut terminal = Terminal::with_options(
        FrameBackend::new(100, 30),
        TerminalOptions {
            viewport: Viewport::Fullscreen,
        },
    )
    .expect("terminal");
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    let mut state = xai_ratatui_textarea::TextAreaState::default();
    render_frame(&mut terminal, model, &mut textarea, &mut state, true).expect("frame");
    terminal.backend().condensed()
}

#[test]
fn jobs_only_snapshot_never_opens_the_retired_tasks_dock() {
    let mut model = TimelineModel::new();
    enter(&mut model);
    model.apply(&jobs_only_snapshot(1, 2, "running"));
    assert!(
        !model.work_surface_visible(),
        "no dock/transcript overlay is painted for live jobs"
    );

    let screen = render(&mut model);
    assert!(
        screen.contains("1命令运行中") && screen.contains("/team"),
        "the one-line summary names the running command and its entry: {screen}"
    );
    assert!(
        !screen.contains("Commands") && !screen.contains("sleep5"),
        "no retired Tasks dock row is painted: {screen}"
    );

    for revision in [1, 2] {
        model.apply(&jobs_only_snapshot(1, revision, "completed"));
        let screen = render(&mut model);
        assert!(
            screen.contains("1命令运行中"),
            "older or duplicate revisions leave the accepted job running: {screen}"
        );
    }

    // A settled snapshot still never paints the retired dock, and the summary
    // clears with the live row.
    model.apply(&jobs_only_snapshot(1, 3, "completed"));
    let settled = render(&mut model);
    assert!(
        !settled.contains("命令运行中")
            && !settled.contains("/team")
            && !settled.contains("Commands")
            && !settled.contains("sleep5"),
        "settled command leaves no dock and no summary: {settled}"
    );
}

#[test]
fn foreground_job_promoted_to_background_updates_the_summary_without_opening_team() {
    let mut model = TimelineModel::new();
    enter(&mut model);
    for revision in [1, 2] {
        let mut snapshot = jobs_only_snapshot(1, revision, "running");
        snapshot.payload["jobs"] = json!([
            { "id": "bash-1", "kind": "bash", "label": "sleep 5",
              "status": "running", "origin": "tool", "owner": "parent", "scope": "current" },
            { "id": "plugin-1", "kind": "plugin/work", "label": "sync state",
              "status": "paused", "origin": "tool", "owner": "parent", "scope": "record" },
            { "id": "bash-2", "kind": "bash", "label": "pwd",
              "status": "completed", "origin": "tool", "owner": "parent", "scope": "record" }
        ]);
        // The bridge omits the attached registration until real detachment.
        if revision == 1 {
            snapshot.payload["jobs"].as_array_mut().unwrap().remove(0);
        }
        model.apply(&snapshot);
        assert!(!model.modal_overlay_open());
        let screen = render(&mut model);
        assert_eq!(screen.contains("命令运行中"), revision == 2, "{screen}");
        if revision == 2 {
            assert!(screen.contains("1命令运行中"), "{screen}");
        }
        assert!(
            !screen.contains("sleep5") && !screen.contains("Commands"),
            "{screen}"
        );
    }
    let shared = SharedState::new();
    let mut editor = xai_ratatui_textarea::TextArea::new();
    model.apply(&control(kind::TASKS_PANE_OPEN, json!({})));
    for _ in 0..2 {
        handle_key(
            &key(KeyCode::Tab, KeyModifiers::NONE),
            &shared,
            &mut editor,
            &mut model,
        );
    }
    let screen = render(&mut model);
    assert!(
        screen.contains("syncstateplugin-1已有记录paused")
            && screen.contains("pwdbash-2已有记录已完成"),
        "{screen}"
    );
}

#[test]
fn team_open_on_a_jobs_only_host_shows_unavailable_and_keeps_commands_visible() {
    let shared = SharedState::new();
    let mut editor = xai_ratatui_textarea::TextArea::new();
    let mut model = TimelineModel::new();
    enter(&mut model);
    model.apply(&jobs_only_snapshot(1, 1, "running"));
    model.apply(&control(kind::TASKS_PANE_OPEN, json!({})));

    // The one workbench opens even without the Team capability; its Members
    // tab must state the truth instead of offering a fake enable path.
    let members = render(&mut model);
    assert!(members.contains("Team工作台"), "{members}");
    assert!(
        members.contains("当前环境不支持Team"),
        "the unavailable state is honest: {members}"
    );
    assert!(
        !members.contains("Enter或m开启") && !members.contains("Team未开启"),
        "no fake enable hint without the capability: {members}"
    );
    handle_key(
        &key(KeyCode::Enter, KeyModifiers::NONE),
        &shared,
        &mut editor,
        &mut model,
    );
    assert!(
        shared.sink.lock().unwrap().is_empty(),
        "Enter on the unavailable Members tab emits no enable action"
    );

    // Tab reaches the Commands tab, which still hosts the live background job.
    handle_key(
        &key(KeyCode::Tab, KeyModifiers::NONE),
        &shared,
        &mut editor,
        &mut model,
    );
    let tasks = render(&mut model);
    assert!(tasks.contains("暂无共享任务"), "{tasks}");
    handle_key(
        &key(KeyCode::Tab, KeyModifiers::NONE),
        &shared,
        &mut editor,
        &mut model,
    );
    let commands = render(&mut model);
    assert!(
        commands.contains("后台命令") && commands.contains("sleep5"),
        "the Commands tab lists the running background job: {commands}"
    );
    assert!(
        commands.contains("bash-1运行"),
        "the job status is localized: {commands}"
    );
    assert!(
        !commands.contains("当前环境不支持Team"),
        "the Commands tab is not the unavailable Members empty state: {commands}"
    );

    // Ctrl+X stops exactly the selected job; no other action leaks.
    handle_key(
        &key(KeyCode::Char('x'), KeyModifiers::CONTROL),
        &shared,
        &mut editor,
        &mut model,
    );
    let actions = shared.sink.lock().unwrap().drain();
    assert_eq!(actions.len(), 1, "{actions:?}");
    assert_eq!(actions[0].r#type, "job-kill");
    assert_eq!(actions[0].job_id.as_deref(), Some("bash-1"));

    model.apply(&control(
        kind::WORK_SURFACE_ERROR,
        json!({
            "operation": "kill", "message": "stop rejected",
            "sessionId": "parent", "generation": 1
        }),
    ));
    assert_eq!(
        model
            .work_surface_error()
            .map(|error| error.message.as_str()),
        Some("stop rejected")
    );
    handle_key(
        &key(KeyCode::Char('x'), KeyModifiers::CONTROL),
        &shared,
        &mut editor,
        &mut model,
    );
    let actions = shared.sink.lock().unwrap().drain();
    assert_eq!(
        actions.len(),
        1,
        "the same job can be stopped again after a rejection"
    );
    assert_eq!(actions[0].r#type, "job-kill");
    assert_eq!(actions[0].job_id.as_deref(), Some("bash-1"));

    model.apply(&jobs_only_snapshot(1, 2, "stopping"));
    let stopping = render(&mut model);
    assert!(stopping.contains("sleep5bash-1停止中"), "{stopping}");
    model.apply(&jobs_only_snapshot(1, 3, "completed"));
    let completed = render(&mut model);
    assert!(
        completed.contains("sleep5bash-1已有记录已完成"),
        "{completed}"
    );
    assert!(!completed.contains("sleep5bash-1停止中"), "{completed}");
    handle_key(
        &key(KeyCode::Char('x'), KeyModifiers::CONTROL),
        &shared,
        &mut editor,
        &mut model,
    );
    assert!(
        shared.sink.lock().unwrap().is_empty(),
        "terminal commands have no stop action"
    );

    // Esc closes the workbench; the main session's keyboard returns and no
    // retired pane appears in its place.
    handle_key(
        &key(KeyCode::Esc, KeyModifiers::NONE),
        &shared,
        &mut editor,
        &mut model,
    );
    assert!(!model.modal_overlay_open());
    let closed = render(&mut model);
    assert!(
        !closed.contains("Team工作台")
            && !closed.contains("Commands")
            && !closed.contains("sleep5"),
        "closing the workbench returns to the plain timeline: {closed}"
    );
}

#[test]
fn available_but_disabled_team_still_offers_the_real_enable_hint() {
    let mut model = TimelineModel::new();
    enter(&mut model);
    model.apply(&control(
        kind::WORK_SURFACE_SNAPSHOT,
        json!({
            "sessionId": "parent", "generation": 1, "revision": 1, "initial": false,
            "jobs": [], "subagents": [],
            "team": { "available": true, "enabled": false, "saving": false, "tasks": [],
                      "mode": { "revision": 1, "profile": "demo", "access": "available", "stage": "idle" } }
        }),
    ));
    model.apply(&control(kind::TASKS_PANE_OPEN, json!({})));
    let screen = render(&mut model);
    assert!(
        screen.contains("Team未开启") && screen.contains("Enter或m开启"),
        "a capable host keeps the enable hint: {screen}"
    );
    assert!(
        !screen.contains("当前环境不支持Team"),
        "a capable host never claims Team is unavailable: {screen}"
    );
}

#[test]
fn session_switches_never_resurrect_the_retired_tasks_dock() {
    let mut model = TimelineModel::new();
    enter(&mut model);
    model.apply(&jobs_only_snapshot(1, 1, "running"));
    let screen = render(&mut model);
    assert!(screen.contains("1命令运行中"), "{screen}");
    model.apply(&control(
        kind::SESSION_RESET,
        json!({ "sessionId": "session-b", "generation": 2 }),
    ));
    model.apply(&control(
        kind::CHAT_START,
        json!({ "sessionId": "session-b", "generation": 2 }),
    ));
    model.apply(&control(
        kind::WORK_SURFACE_SNAPSHOT,
        json!({
            "sessionId": "session-b", "generation": 2, "revision": 1, "initial": true,
            "jobs": [], "subagents": []
        }),
    ));
    model.apply(&jobs_only_snapshot(1, 2, "running"));
    let screen = render(&mut model);
    assert!(
        !screen.contains("命令运行中") && !screen.contains("sleep5"),
        "the old session's live job never reaches the new frame: {screen}"
    );
    model.apply(&control(
        kind::SESSION_RESET,
        json!({ "sessionId": "parent", "generation": 3 }),
    ));
    model.apply(&control(
        kind::CHAT_START,
        json!({ "sessionId": "parent", "generation": 3 }),
    ));
    model.apply(&jobs_only_snapshot(1, 3, "running"));
    let screen = render(&mut model);
    assert!(
        !screen.contains("命令运行中") && !screen.contains("sleep5"),
        "an old generation cannot restore the live job after switching back: {screen}"
    );
    model.apply(&jobs_only_snapshot(3, 1, "running"));
    let screen = render(&mut model);
    assert!(
        screen.contains("1命令运行中") && screen.contains("/team"),
        "the current-generation snapshot still restores the summary: {screen}"
    );
    assert!(
        !screen.contains("Commands") && !screen.contains("sleep5"),
        "{screen}"
    );
}
