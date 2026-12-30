use super::*;
use ratatui::{buffer::Buffer, style::Modifier};
use serde_json::{Value, json};

fn control(kind: &str, payload: Value) -> PresentationEvent {
    PresentationEvent::new(u32::MAX, kind, payload).with_control(true)
}

fn job(id: &str) -> Value {
    json!({
        "id": id, "rowKey":format!("parent/{id}"), "owner":"parent", "scope":"current",
        "origin":"ptc", "kind":"bash", "label":"pnpm test", "description":"账单回归",
        "progress":"3/8", "status":"running", "output":{"earliest":0, "total":0},
    })
}

fn snapshot(revision: u64, jobs: Value) -> PresentationEvent {
    control(
        kind::WORK_SURFACE_SNAPSHOT,
        json!({
            "sessionId":"parent", "generation":3, "revision":revision, "jobs":jobs,
            "subagents":[], "team":{"available":false, "enabled":false, "saving":false, "tasks":[]}
        }),
    )
}

struct Workspace {
    model: TimelineModel,
    team: TeamWorkspace,
    editor: TextArea,
    shared: SharedState,
}

impl Workspace {
    fn new(jobs: Value) -> Self {
        crate::i18n::set_locale(crate::i18n::Locale::Zh);
        let mut ws = Self {
            model: TimelineModel::new(),
            team: TeamWorkspace::default(),
            editor: TextArea::new(),
            shared: SharedState::new(),
        };
        ws.model.apply(&control(
            kind::CHAT_START,
            json!({
                "sessionId":"parent", "generation":3, "instance":"entry-3"
            }),
        ));
        ws.shared
            .sink
            .lock()
            .unwrap()
            .bind(Some("parent"), Some("entry-3"), Some(3));
        ws.model.apply(&snapshot(1, jobs));
        ws.model.apply(&control(kind::TASKS_PANE_OPEN, json!({})));
        ws.press(KeyCode::Tab);
        ws.press(KeyCode::Tab);
        ws
    }

    fn press(&mut self, code: KeyCode) -> Vec<TuiAction> {
        let modifiers = if code == KeyCode::Char('x') {
            KeyModifiers::CONTROL
        } else {
            KeyModifiers::NONE
        };
        crate::tui::handle_key(
            &KeyEvent::new(code, modifiers),
            &self.shared,
            &mut self.editor,
            &mut self.model,
        );
        self.sync()
    }

    fn sync(&mut self) -> Vec<TuiAction> {
        self.team.sync_job_reader(&mut self.model, &self.shared);
        self.shared.sink.lock().unwrap().drain()
    }

    fn render(&mut self, width: u16) -> Buffer {
        let mut terminal = Terminal::new(
            crate::tui::tests::transcript_mouse_recovery_tests::WritableBackend {
                inner: ratatui::backend::TestBackend::new(width, 24),
            },
        )
        .unwrap();
        render_frame(
            &mut terminal,
            &mut self.model,
            &mut self.editor,
            &mut Default::default(),
            true,
        )
        .unwrap();
        terminal.backend().inner.buffer().clone()
    }

    fn output(&mut self, request: &str, from: u64, next: u64, chunks: Value) {
        self.model.apply(&control(
            kind::JOB_DETAIL_OUTPUT,
            json!({
                "sessionId":"parent", "generation":3, "jobId":"job_41f8","rowKey":"parent/job_41f8",
                "requestId":request, "earliest":4096, "fromTotal":from, "toTotal":next,
                "chunks":chunks, "lossy":from == 0,
            }),
        ));
    }
}

fn condensed(buffer: &Buffer) -> String {
    buffer
        .content
        .iter()
        .flat_map(|c| c.symbol().chars())
        .filter(|c| !c.is_whitespace())
        .collect()
}

#[test]
fn jobs_only_grid_preserves_focus_id_and_complete_actions_in_color_and_no_color() {
    for width in [44, 80] {
        let mut stopped = job("job_9c02");
        stopped["status"] = json!("stopping");
        let mut ws = Workspace::new(json!([job("job_41f8"), stopped]));
        if width == 80 && crate::theme::color_support() == crate::theme::ColorSupport::Mono {
            // Reach Jobs through both other tabs. Inverted padding over an old
            // wide glyph can leave its second column inverted after a redraw.
            for index in [0, 1, 2] {
                ws.press(KeyCode::Tab);
                let frame = ws.render(width);
                let tab = ws.model.sheet.tabs[index];
                for x in tab.x..tab.right() {
                    assert!(!frame[(x, tab.y)].modifier.contains(Modifier::REVERSED));
                }
            }
        }
        let frame = ws.render(width);
        let text = condensed(&frame);
        assert!(
            text.contains("Team·后台命令(2)") && text.contains("后台(2)"),
            "{text}"
        );
        assert!(
            text.contains("▎账单回归job_41f8") && text.contains("job_9c02停止中"),
            "{text}"
        );
        assert!(!text.contains("pnpmtest"));
        assert!(
            text.contains(if width == 44 {
                "Enter详Esc返"
            } else {
                "Enter详情Ctrl+X按ID中断?帮助"
            }),
            "{text}"
        );
        let marks: Vec<_> = frame.content.iter().filter(|c| c.symbol() == "▎").collect();
        assert_eq!(marks.len(), 1);
        assert!(!marks[0].modifier.contains(Modifier::REVERSED));
        if crate::theme::color_support() == crate::theme::ColorSupport::Mono {
            assert!(
                frame
                    .content
                    .iter()
                    .all(|c| !c.modifier.contains(Modifier::REVERSED))
            );
        }
        let open = ws.press(KeyCode::Enter);
        assert_eq!(open.len(), 1);
        let request = open[0].request_id.as_deref().unwrap();
        let raw = "中\x1b[31m文\x1b[0m\n";
        let second = 4096 + raw.len() as u64;
        ws.output(
            request,
            0,
            second + 5,
            json!([
                {"at":4096,"text":raw,"gapBefore":true},
                {"at":second,"text":"  末","gapBefore":true},
            ]),
        );
        let detail = condensed(&ws.render(width));
        for want in [
            "账单回归·job_41f8",
            "命令pnpmtest",
            "进度3/8",
            "PTC",
            "当前保留输出",
            "前序4096字节已被环形缓冲覆盖",
            "4096|中文",
            "此处输出缺失",
            &format!("{second}|末"),
        ] {
            assert!(detail.contains(want), "missing {want}: {detail}");
        }
        assert!(detail.contains(if width == 44 {
            "y复制Esc返"
        } else {
            "Ctrl+X请求中断y复制输出Esc返回"
        }));
        assert!(!detail.contains("退出码") && !detail.contains("信号") && !detail.contains('\x1b'));
        let copy = ws.press(KeyCode::Char('y'));
        assert_eq!(copy.len(), 1);
        assert_eq!(copy[0].r#type, "copy");
        assert_eq!(copy[0].text.as_deref(), Some("中文\n  末"));
    }
}

#[test]
fn same_name_bash_jobs_show_the_complete_id_when_it_fits_and_stop_the_selected_one() {
    let first = "bash-0123456789abcdef";
    let second = "bash-01234ab789abcdef";
    let mut ws = Workspace::new(json!([job(first), job(second)]));
    let wide = condensed(&ws.render(80));
    assert!(wide.contains(first) && wide.contains(second), "{wide}");
    ws.press(KeyCode::Down);
    let open = ws.press(KeyCode::Enter);
    assert_eq!(open[0].job_id.as_deref(), Some(second));
    assert!(condensed(&ws.render(44)).contains(second));
    let stop = ws.press(KeyCode::Char('x'));
    assert_eq!(stop[0].r#type, "job-kill");
    assert_eq!(stop[0].job_id.as_deref(), Some(second));
}

#[test]
fn reader_is_window_scoped_and_repeated_bytes_do_not_merge_distinct_writes() {
    let mut ws = Workspace::new(json!([job("job_41f8")]));
    let start = ws.press(KeyCode::Enter);
    assert_eq!(start[0].r#type, "job-follow");
    assert_eq!(start[0].job_id.as_deref(), Some("job_41f8"));
    assert_eq!(start[0].row_key.as_deref(), Some("parent/job_41f8"));
    assert_eq!(start[0].origin.as_ref().unwrap().instance, "entry-3");
    assert_eq!(start[0].generation, Some(3));
    let request = start[0].request_id.as_deref().unwrap();
    assert!(ws.sync().is_empty());
    for (session, generation, id, req) in [
        ("other", 3, "job_41f8", request),
        ("parent", 4, "job_41f8", request),
        ("parent", 3, "other", request),
        ("parent", 3, "job_41f8", "expired"),
    ] {
        ws.model.apply(&control(
            kind::JOB_DETAIL_OUTPUT,
            json!({
                "sessionId":session, "generation":generation, "jobId":id, "rowKey":"parent/job_41f8", "requestId":req,
                "fromTotal":0, "toTotal":5, "chunks":[{"at":0,"text":"stale"}],
            }),
        ));
    }
    ws.model.apply(&control(
        kind::JOB_DETAIL_OUTPUT,
        json!({
            "sessionId":"parent", "generation":3, "jobId":"job_41f8", "requestId":request,
            "rowKey":"unowned/job_41f8", "fromTotal":0, "toTotal":5, "chunks":[{"at":0,"text":"wrong"}],
        }),
    ));
    assert!(ws.press(KeyCode::Char('y')).is_empty());
    ws.output(request, 0, 4102, json!([{"at":4096,"text":"甲乙"}]));
    for _ in 0..2 {
        ws.output(request, 4102, 4110, json!([{"at":4099,"text":"乙😀😀"}]));
    }
    assert_eq!(
        ws.press(KeyCode::Char('y'))[0].text.as_deref(),
        Some("甲乙😀😀")
    );
    let close = ws.press(KeyCode::Esc);
    assert_eq!(close[0].request_id.as_deref(), Some(request));
    assert!(close[0].job_id.is_none());
    let reopen = ws.press(KeyCode::Enter);
    assert_ne!(reopen[0].request_id, start[0].request_id);
    ws.output(request, 0, 4102, json!([{"at":4096,"text":"迟到"}]));
    assert!(ws.press(KeyCode::Char('y')).is_empty());
    ws.model.apply(&snapshot(2, json!([])));
    let close = ws.sync();
    assert_eq!(close[0].request_id, reopen[0].request_id);
    assert!(close[0].job_id.is_none());
}

#[test]
fn only_current_owner_can_stop_and_no_cancel_is_inferred_from_a_request() {
    let mut rows = vec![job("one"), job("two")];
    for (scope, owner) in [
        ("record", Some("parent")),
        ("copied", Some("other")),
        ("unowned", None),
    ] {
        let mut row = job("two");
        row["rowKey"] = json!(scope);
        row["scope"] = json!(scope);
        row["owner"] = json!(owner);
        row["output"] = Value::Null;
        rows.push(row);
    }
    let mut ws = Workspace::new(json!(rows));
    assert_eq!(
        ws.model.team_panel.as_ref().unwrap().background_counts().1,
        2
    );
    let list = condensed(&ws.render(80));
    for tag in ["已有记录", "历史复制", "未归属"] {
        assert!(list.contains(tag), "{list}");
    }
    ws.press(KeyCode::Down);
    ws.press(KeyCode::Enter);
    let kill = ws.press(KeyCode::Char('x'));
    assert_eq!(kill.len(), 1);
    assert_eq!(kill[0].job_id.as_deref(), Some("two"));
    assert_eq!(kill[0].r#type, "job-kill");
    let mut pending = job("two");
    pending["startedAt"] = json!(1000);
    pending["stopRequestedAt"] = json!(13000);
    pending["status"] = json!("stopping");
    ws.model.apply(&snapshot(2, json!([pending, job("one")])));
    ws.team.apply(
        &control(
            "work_surface_notice",
            json!({
                "sessionId":"parent", "generation":3, "jobId":"two", "message":"已请求终止作业",
            }),
        ),
        &mut ws.model,
    );
    let screen = condensed(&ws.render(80));
    assert!(
        screen.contains("已请求中断") && screen.contains("中断等待"),
        "{screen}"
    );
    assert!(!screen.contains("已终止") && !screen.contains("Ctrl+X"));
    assert!(ws.press(KeyCode::Char('x')).is_empty());
    pending["scope"] = json!("record");
    pending["status"] = json!("completed");
    pending["finishedAt"] = json!(16000);
    pending["exitCode"] = json!(7);
    ws.model.apply(&snapshot(3, json!([job("one"), pending])));
    let screen = condensed(&ws.render(80));
    for fact in ["已完成", "退出码7", "总耗时15s", "中断等待3.0s"] {
        assert!(screen.contains(fact), "{screen}");
    }
    assert!(!screen.contains("已终止") && !screen.contains("已请求中断"));
    assert!(ws.press(KeyCode::Char('x')).is_empty());
    ws.press(KeyCode::Esc);
    assert!(!condensed(&ws.render(80)).contains("已请求"));
    ws.model.apply(&snapshot(4, json!(rows)));
    for _ in 0..3 {
        ws.press(KeyCode::Down);
        assert!(ws.press(KeyCode::Char('x')).is_empty());
        assert!(ws.press(KeyCode::Enter).is_empty());
        assert!(ws.press(KeyCode::Char('x')).is_empty());
        ws.press(KeyCode::Esc);
    }
}

#[test]
fn stop_failure_is_bound_to_the_selected_job_in_the_published_window() {
    let mut ws = Workspace::new(json!([job("one"), job("two")]));
    ws.press(KeyCode::Enter);
    let mut pending = job("one");
    pending["stopRequestedAt"] = json!(13000);
    pending["status"] = json!("stopping");
    ws.model.apply(&snapshot(2, json!([pending, job("two")])));
    assert!(ws.press(KeyCode::Char('x')).is_empty());
    for (id, generation, visible) in [("two", 3, false), ("one", 5, false), ("one", 3, true)] {
        ws.team.apply(
            &control(
                kind::WORK_SURFACE_ERROR,
                json!({
                    "sessionId":"parent", "generation":generation, "operation":"kill", "jobId":id,
                    "rowKey":format!("parent/{id}"), "message":"permission changed",
                }),
            ),
            &mut ws.model,
        );
        assert_eq!(
            condensed(&ws.render(44)).contains("permissionchanged"),
            visible
        );
    }
    for key in [
        KeyCode::PageDown,
        KeyCode::Down,
        KeyCode::Home,
        KeyCode::End,
    ] {
        ws.press(key);
        assert!(condensed(&ws.render(44)).contains("permissionchanged"));
    }
    ws.press(KeyCode::Esc);
    ws.press(KeyCode::Down);
    assert!(!condensed(&ws.render(44)).contains("permissionchanged"));
}

#[test]
fn same_id_job_readers_and_stop_errors_stay_on_the_selected_owner() {
    let mut shared = job("same");
    shared["owner"] = Value::Null;
    shared["scope"] = json!("unowned");
    shared["rowKey"] = json!("unowned/same");
    let mut ws = Workspace::new(json!([job("same"), shared]));
    let error = |key: &str| {
        control(
            kind::WORK_SURFACE_ERROR,
            json!({
                "sessionId":"parent", "generation":3, "operation":"kill", "jobId":"same",
                "rowKey":key, "message":"stop refused",
            }),
        )
    };
    ws.team.apply(&error("unowned/same"), &mut ws.model);
    assert!(!condensed(&ws.render(54)).contains("stoprefused"));
    ws.team.apply(&error("parent/same"), &mut ws.model);
    assert!(condensed(&ws.render(54)).contains("stoprefused"));
    assert_eq!(ws.press(KeyCode::Char('x'))[0].r#type, "job-kill");
    assert!(!condensed(&ws.render(54)).contains("stoprefused"));
    ws.team.apply(&error("parent/same"), &mut ws.model);
    ws.press(KeyCode::Down);
    let open = ws.press(KeyCode::Enter);
    assert_eq!(open[0].row_key.as_deref(), Some("unowned/same"));
    for key in ["parent/same", "unowned/same"] {
        ws.team.apply(&error(key), &mut ws.model);
        assert!(!condensed(&ws.render(54)).contains("stoprefused"));
    }
    ws.press(KeyCode::Esc);
    ws.press(KeyCode::Up);
    assert!(!condensed(&ws.render(54)).contains("stoprefused"));
}

#[test]
fn shell_entry_tracks_only_the_background_terminal_of_this_session() {
    let mut ws = Workspace::new(json!([job("one")]));
    assert!(!condensed(&ws.render(44)).contains("/shell"));
    let terminal = &mut ws.model.user_terminal;
    terminal.open_action(Some("parent"), "start".into());
    terminal.apply(
        &control(
            kind::USER_TERMINAL_SNAPSHOT,
            json!({
                "sessionId":"parent", "terminalId":"term", "attachmentId":"att", "state":"running",
                "writable":true, "cols":20, "rows":3, "screen":"ready",
            }),
        ),
        Some("parent"),
    );
    let detach = KeyEvent::new(KeyCode::Char(']'), KeyModifiers::CONTROL);
    assert_eq!(
        terminal.key(&detach).unwrap().r#type,
        "user-terminal-detach"
    );
    for width in [44, 80] {
        let text = condensed(&ws.render(width));
        assert!(
            text.contains("/shell") && text.contains("后台命令(1)"),
            "{text}"
        );
    }
    ws.model.user_terminal.apply(
        &control(
            kind::USER_TERMINAL_STATE,
            json!({
                "sessionId":"parent", "terminalId":"term", "state":"exited",
            }),
        ),
        Some("parent"),
    );
    assert!(!condensed(&ws.render(44)).contains("/shell"));
}

#[test]
fn an_evicted_prefix_is_released_even_when_the_total_is_unchanged() {
    let mut ws = Workspace::new(json!([job("job_41f8")]));
    let start = ws.press(KeyCode::Enter);
    let request = start[0].request_id.as_deref().unwrap();
    ws.output(request, 0, 4102, json!([{"at":4096,"text":"甲乙"}]));
    assert_eq!(
        ws.press(KeyCode::Char('y'))[0].text.as_deref(),
        Some("甲乙")
    );
    ws.model.apply(&control(
        kind::JOB_DETAIL_OUTPUT,
        json!({
            "sessionId":"parent", "generation":3, "jobId":"job_41f8","rowKey":"parent/job_41f8", "requestId":request,
            "fromTotal":4102, "toTotal":4102, "earliest":4099, "chunks":[],
        }),
    ));
    assert_eq!(ws.press(KeyCode::Char('y'))[0].text.as_deref(), Some("乙"));
    let text = condensed(&ws.render(44));
    assert!(text.contains("4099|乙") && !text.contains('甲'), "{text}");
}

#[test]
fn resized_output_wraps_whole_clusters_without_changing_offsets_or_copied_bytes() {
    let mut ws = Workspace::new(json!([job("job_41f8")]));
    let start = ws.press(KeyCode::Enter);
    let request = start[0].request_id.as_deref().unwrap();
    let wide = format!("\t{}\r\n", "甲👩‍💻e\u{301}界".repeat(300));
    let last_at = 4096 + wide.len() as u64;
    let raw = format!("{wide}  结束\n");
    let next = 4096 + raw.len() as u64;
    ws.output(request, 0, next, json!([{"at":4096,"text":raw}]));
    for width in [44, 80, 44] {
        ws.press(KeyCode::Home);
        let top = condensed(&ws.render(width));
        assert!(
            top.contains("4096|甲👩‍💻e\u{301}界") && !top.contains("结束"),
            "{top}"
        );
        ws.press(KeyCode::End);
        let bottom = condensed(&ws.render(width));
        assert!(bottom.contains(&format!("{last_at}|结束")), "{bottom}");
        assert_eq!(
            ws.press(KeyCode::Char('y'))[0].text.as_deref(),
            Some(raw.as_str())
        );
    }
    ws.output(request, next, next + 3, json!([{"at":next,"text":"新"}]));
    assert_eq!(
        ws.press(KeyCode::Char('y'))[0].text,
        Some(format!("{raw}新"))
    );
}
