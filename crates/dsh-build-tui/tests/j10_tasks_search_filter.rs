use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use dsh_build_tui::SharedState;
use dsh_build_tui::dto::{PresentationEvent, kind};
use dsh_build_tui::tui::{TimelineModel, handle_key};
use serde_json::json;
use xai_ratatui_textarea::TextArea;

/// 后台命令行的停止手势只有 **Ctrl+X**（旧 Tasks 面的裸 `x` 已退役）：端到端
/// 过 `tui::handle_key` 的真实 `/team` 工作台路由，动作落进同一
/// `SharedState` sink。裸 `y`/`x` 不得复制或中断，也不得写进 composer。
#[test]
fn team_job_selection_uses_only_control_x_to_stop() {
    let control =
        |kind, payload| PresentationEvent::new(u32::MAX, kind, payload).with_control(true);
    let shared = SharedState::new();
    let mut editor = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&control(kind::WORK_SURFACE_SNAPSHOT,json!({
       "sessionId":"parent","generation":1,"revision":1,"initial":false,
       "jobs":[{"id":"j1","kind":"bash","label":"first task","status":"running","origin":"tool","owner":"parent","scope":"current"},{"id":"j2","kind":"bash","label":"second task","status":"running","origin":"tool","owner":"parent","scope":"current"}],
       "subagents":[],"team":{"available":true,"enabled":true,"saving":false,"tasks":[]}
    })));
    model.apply(&control(kind::TASKS_PANE_OPEN, json!({})));
    for code in [
        KeyCode::Tab,
        KeyCode::Tab,
        KeyCode::Down,
        KeyCode::Char('y'),
        KeyCode::Char('x'),
    ] {
        handle_key(
            &KeyEvent::new(code, KeyModifiers::NONE),
            &shared,
            &mut editor,
            &mut model,
        );
    }
    assert!(shared.sink.lock().unwrap().is_empty());
    assert!(editor.text().is_empty());
    handle_key(
        &KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL),
        &shared,
        &mut editor,
        &mut model,
    );
    let actions = shared.sink.lock().unwrap().drain();
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].r#type, "job-kill");
    assert_eq!(actions[0].job_id.as_deref(), Some("j2"));
}
