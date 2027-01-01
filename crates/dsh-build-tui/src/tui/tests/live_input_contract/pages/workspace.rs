use super::*;
use serde_json::Value;

fn snapshot() -> Value {
    json!({
        "scope": "open", "snapshotId": 6, "scopeRevision": 0, "revision": 0,
        "choices": [{"id":"ws-a", "name":"shop"}, {"id":"ws-b", "name":"shop"}],
        "actual": {
            "session": {
                "sessionId":"s-1", "binding":"bound", "workspaceId":"ws-a", "workspaceName":"shop",
                "mainDirectory":"/root/api", "startDirectory":"/start", "workingDirectory":"/working"
            },
            "id":"ws-a", "name":"shop", "environmentId":"env-a", "revision":"before",
            "directories":[{"path":"/root/api","state":"available"},
                {"path":"/root/ui","state":"available"}, {"path":"/root/old","state":"unavailable"}],
            "affectedSessionIds":["s-1","s-2"], "processes":["pid 48210"], "readOnly":true
        }
    })
}

fn apply(p: &mut Panel, frame: Value) {
    p.model
        .apply(&PresentationEvent::new(u32::MAX, kind::WORKSPACE_PANEL, frame).with_control(true));
}

fn action(p: &mut Panel, scope: &str) -> TuiAction {
    let action = p.model.take_workspace_action().unwrap();
    assert_eq!(action.r#type, "workspace");
    assert_eq!(action.scope.as_deref(), Some(scope));
    assert_eq!(action.snapshot_id, Some(6));
    action
}

#[test]
fn workspace_cannot_cover_an_unconsumed_delete_decision() {
    let mut p = Panel::new();
    p.open_delete();
    assert!(!p.model.open_workspace(Default::default()));
    p.draw();
    p.keys(&[Esc]);
    assert!(!p.model.open_workspace(Default::default()));
    apply(&mut p, snapshot());
    assert!(p.model.sheet.workspace.is_none());
    assert_eq!(
        p.model.take_delete_decision(),
        Some(("s-3388".into(), DeleteDecision::Cancel))
    );
    assert!(p.model.open_workspace(Default::default()));
    assert!(!p.model.open_session_delete("s".into(), "title".into()));
}

#[test]
fn workspace_live_tab_and_close_reject_stale_scope_window_and_wrong_target() {
    let mut p = Panel::new();
    apply(&mut p, snapshot());
    let initial = p.draw();
    for needle in ["ws-a", "/start", "/working", "pid48210"] {
        assert!(initial.contains(needle), "{initial}");
    }
    p.keys(&[KeyCode::Tab]);
    let read = action(&mut p, "read");
    assert_eq!(read.row_id.as_deref(), Some("ws-b"));
    assert_eq!(read.values.unwrap()["scopeRevision"], 1);
    let mut reply = snapshot();
    reply["scope"] = json!("read");
    reply["status"] = json!("read");
    reply["revision"] = json!(1);
    reply["scopeRevision"] = json!(1);
    reply["actual"]["id"] = json!("ws-b");
    reply["actual"]["environmentId"] = json!("env-b");
    for field in ["snapshotId", "revision", "scopeRevision"] {
        let mut stale = reply.clone();
        stale[field] = json!(0);
        apply(&mut p, stale);
    }
    let mut wrong = reply.clone();
    wrong["actual"]["id"] = json!("ws-a");
    apply(&mut p, wrong);
    assert_eq!(p.model.sheet.workspace.as_ref().unwrap().actual.id, "ws-a");
    apply(&mut p, reply);
    let actual = &p.model.sheet.workspace.as_ref().unwrap().actual;
    assert_eq!(actual.id, "ws-b");
    assert_eq!(actual.environment_id.as_deref(), Some("env-b"));
    assert_eq!(actual.session.workspace_id.as_deref(), Some("ws-a"));
    p.keys(&[KeyCode::Tab]);
    action(&mut p, "read");
    p.keys(&[Esc]);
    assert_eq!(action(&mut p, "close").values.unwrap()["scopeRevision"], 2);
    apply(&mut p, snapshot());
    assert!(p.model.sheet.workspace.is_none());
}

#[test]
fn workspace_tabs_cycle_in_both_directions() {
    let mut p = Panel::new();
    let mut frame = snapshot();
    frame["choices"] = json!([{"id":"ws-a"},{"id":"ws-b"},{"id":"ws-c"}]);
    apply(&mut p, frame.clone());
    p.draw();
    for (i, (code, modifiers, id)) in [
        (KeyCode::BackTab, KeyModifiers::SHIFT, "ws-c"),
        (KeyCode::Tab, KeyModifiers::SHIFT, "ws-b"),
        (KeyCode::Tab, KeyModifiers::NONE, "ws-c"),
        (KeyCode::Tab, KeyModifiers::NONE, "ws-a"),
        (KeyCode::BackTab, KeyModifiers::NONE, "ws-c"),
    ]
    .into_iter()
    .enumerate()
    {
        p.event(KeyEvent::new(code, modifiers));
        assert_eq!(action(&mut p, "read").row_id.as_deref(), Some(id));
        frame["scope"] = json!("read");
        frame["status"] = json!("read");
        frame["revision"] = json!(i + 1);
        frame["scopeRevision"] = json!(i + 1);
        frame["actual"]["id"] = json!(id);
        apply(&mut p, frame.clone());
        p.draw();
    }
}

#[test]
fn workspace_can_escape_a_missing_reply_without_discarding_a_dirty_draft() {
    use crate::shortcuts::PageCommand;
    for reason in ["readonly", "pending", "environment"] {
        let mut p = Panel::new();
        let mut frame = snapshot();
        frame["actual"]["unavailableReason"] = json!(reason);
        apply(&mut p, frame);
        let panel = p.model.sheet.workspace.as_mut().unwrap();
        assert!(!panel.commands().contains(&PageCommand::Add));
        if reason == "environment" {
            assert!(!panel.commands().contains(&PageCommand::CreateInWorkspace));
            continue;
        }
        panel.invoke(PageCommand::CreateInWorkspace, false);
        action(&mut p, "create");
        p.draw();
        p.keys(&[Esc]);
        action(&mut p, "close");
        assert!(p.model.sheet.workspace.is_none());
    }

    let mut p = Panel::new();
    apply(&mut p, snapshot());
    p.draw();
    p.keys(&[Down, Char('p'), Char('v')]);
    action(&mut p, "preview");
    p.keys(&[Esc]);
    assert!(!p.model.sheet.workspace.as_ref().unwrap().busy());
    let mut late = snapshot();
    late["scope"] = json!("preview");
    late["revision"] = json!(1);
    late["actual"]["name"] = json!("stale");
    apply(&mut p, late);
    assert_eq!(
        p.model.sheet.workspace.as_ref().unwrap().actual.name,
        "shop"
    );
    p.keys(&[Esc]);
    let panel = p.model.sheet.workspace.as_ref().unwrap();
    assert!(!panel.busy());
    assert_eq!(panel.page, WorkspacePage::Discard);
    assert!(panel.changed());
    p.keys(&[Right, Enter]);
    action(&mut p, "close");
}

#[test]
fn workspace_unavailable_ends_the_matching_read_and_can_close_at_the_new_scope() {
    let mut p = Panel::new();
    apply(&mut p, snapshot());
    p.draw();
    p.keys(&[KeyCode::Tab]);
    action(&mut p, "read");
    apply(
        &mut p,
        json!({"scope":"read","status":"unavailable","snapshotId":6,
        "revision":1,"scopeRevision":1}),
    );
    let panel = p.model.sheet.workspace.as_ref().unwrap();
    assert!(!panel.busy());
    assert_eq!(panel.actual.id, "ws-a");
    p.keys(&[Esc]);
    assert_eq!(action(&mut p, "close").values.unwrap()["scopeRevision"], 1);
}

#[test]
fn workspace_save_requires_review_and_keeps_both_values_after_rejection() {
    let _locale = LocaleOverride::new(Some(Locale::Zh));
    let mut p = Panel::new();
    p.width = 80;
    apply(&mut p, snapshot());
    p.draw();
    p.keys(&[Down, Char('p'), Char('v')]);
    let paths = json!(["/root/ui", "/root/api", "/root/old"]);
    assert_eq!(action(&mut p, "preview").values.unwrap()["paths"], paths);
    p.keys(&[Enter]);
    assert!(p.model.take_workspace_action().is_none());
    let mut frame = snapshot();
    frame["scope"] = json!("preview");
    frame["revision"] = json!(1);
    frame["status"] = json!("ready");
    frame["canSave"] = json!(true);
    apply(&mut p, frame.clone());
    p.draw();
    p.event(KeyEvent::new_with_kind(
        Enter,
        KeyModifiers::NONE,
        KeyEventKind::Release,
    ));
    p.keys(&[Enter]);
    let save = action(&mut p, "save");
    assert_eq!(save.values.unwrap()["previewRevision"], 1);
    let waiting = p.keys(&[Esc, Enter, Esc]);
    assert!(
        waiting.contains("正在等待确认") && !waiting.contains("Esc保留草案"),
        "{waiting}"
    );
    assert!(p.model.sheet.workspace.as_ref().unwrap().busy());
    assert!(p.model.take_workspace_action().is_none());
    frame["scope"] = json!("save");
    frame["revision"] = json!(2);
    frame["status"] = json!("failed");
    frame["canSave"] = json!(false);
    apply(&mut p, frame);
    let failed = p.draw();
    for label in [
        "未保存",
        "草案已保留",
        "1.api主目录│1.ui主目录*",
        "原起点不变",
        "宿主无版本校验",
    ] {
        assert!(failed.contains(label), "{label} missing in {failed}");
    }
    let panel = p.model.sheet.workspace.as_ref().unwrap();
    assert!(!panel.can_save());
    assert!(panel.changed());
    assert_eq!(panel.actual.affected_session_ids, ["s-1", "s-2"]);
    let discard = p.keys(&[Esc, Esc]);
    assert!(discard.contains("主目录有变"), "{discard}");
    p.keys(&[Esc]);
    let panel = p.model.sheet.workspace.as_ref().unwrap();
    assert_eq!(panel.draft[0].path, "/root/ui");
    assert_eq!(panel.actual.directories[0].path, "/root/api");
    p.keys(&[Esc, Right, Enter]);
    assert!(p.model.sheet.workspace.is_none());
    action(&mut p, "close");
    p.assert_local();
}

#[test]
fn workspace_marks_physical_nesting_and_preserves_an_unstaged_path_when_backing_out() {
    let mut p = Panel::new();
    apply(&mut p, snapshot());
    p.draw();
    p.keys(&[Char('a')]);
    p.paste("/alias");
    p.keys(&[Enter]);
    let stage = action(&mut p, "stage");
    assert_eq!(stage.values.unwrap()["paths"][3], "/alias");
    let mut draft = snapshot()["actual"]["directories"].clone();
    draft
        .as_array_mut()
        .unwrap()
        .push(json!({"path":"/alias","physical":"/root/api/sub","state":"available"}));
    let mut reply = json!({"scope":"stage", "snapshotId":6, "revision":1, "scopeRevision":0, "status":"staged", "draft":draft});
    p.keys(&[Esc]);
    assert!(!p.model.sheet.workspace.as_ref().unwrap().busy());
    apply(&mut p, reply.clone());
    let panel = p.model.sheet.workspace.as_ref().unwrap();
    assert_eq!(panel.input.text(), "/alias");
    assert!(!panel.changed());
    p.keys(&[Char('a'), Enter]);
    action(&mut p, "stage");
    reply["revision"] = json!(2);
    apply(&mut p, reply);
    let panel = p.model.sheet.workspace.as_ref().unwrap();
    assert!(panel.input.is_empty());
    assert!(panel.nested());
    assert!(panel.changed());
    assert!(
        !panel
            .commands()
            .contains(&crate::shortcuts::PageCommand::NextWorkspace)
    );
}

#[test]
fn workspace_empty_and_unavailable_states_distinguish_unknown_from_unbound() {
    let _locale = LocaleOverride::new(Some(Locale::Zh));
    for (state, reason, text) in [
        ("unknown", "registry", "归属未知"),
        ("unbound", "empty", "未绑定"),
    ] {
        let mut p = Panel::new();
        let mut empty = snapshot();
        empty["choices"] = json!([]);
        empty["actual"] = json!({
            "session":{"sessionId":"s-1", "binding":state},
            "id":"", "name":"", "directories":[], "processes":[], "affectedSessionIds":[],
            "readOnly":false, "unavailableReason": reason
        });
        apply(&mut p, empty);
        let list = p.draw();
        assert!(list.contains(text), "{list}");
        assert!(
            !list.contains("查看详情") && !list.contains("移动"),
            "{list}"
        );
        p.keys(&[Char('a'), Char('n'), Enter, KeyCode::Tab]);
        assert!(p.model.take_workspace_action().is_none());
    }
}

#[test]
fn short_workspace_keeps_process_access_warning_and_selected_directory_visible() {
    for (locale, process, policy) in [
        (Locale::Zh, "旧权限", "仍遵循会话权限"),
        (Locale::En, "Accessmaypersist", "Nofoldergrants"),
    ] {
        let _locale = LocaleOverride::new(Some(locale));
        for mode in [ScreenMode::Fullscreen, ScreenMode::Minimal] {
            for height in [8, 9] {
                for running in [true, false] {
                    let mut p = Panel::new();
                    p.model.screen_mode = mode;
                    p.height = height;
                    p.width = 24;
                    let mut frame = snapshot();
                    frame["actual"]["unavailableReason"] = json!("readonly");
                    frame["actual"]["processes"] = if running {
                        json!(["Shell 111111", "Shell 222222", "Shell 333333"])
                    } else {
                        json!([])
                    };
                    frame["actual"]["terminalsUnknown"] = json!(true);
                    apply(&mut p, frame);
                    let warning = if running { process } else { policy };
                    for text in [p.draw(), p.keys(&[Down])] {
                        assert!(text.contains(warning), "{mode:?} {height}: {text}");
                        assert!(text.contains("api") || text.contains("ui"), "{text}");
                    }
                }
            }
        }
    }
}

#[test]
fn workspace_page_rule_survives_width_one_and_tiny_hint_is_localized() {
    let mut term = Terminal::new(transcript_mouse_recovery_tests::WritableBackend {
        inner: ratatui::backend::TestBackend::new(1, 10),
    })
    .unwrap();
    term.draw(|frame| {
        let mut page =
            crate::render::sheet::SheetFrameLayout::page(frame.area(), ScreenMode::Fullscreen);
        page.paint_page(frame, "workspace", "id", "footer", false);
    })
    .unwrap();
    let mut p = Panel::new();
    p.width = 18;
    p.height = 5;
    p.open_workspace();
    let hint = if crate::terminal_env::TerminalEnv::current().unicode {
        k::WS_RESIZE
    } else {
        k::WS_RESIZE_ASCII
    };
    assert!(p.draw().contains(&tr(hint).replace(' ', "")));
}

#[test]
fn workspace_previews_align_ten_rows_and_keep_the_scroll_thumb_clear_of_the_frame() {
    let _locale = LocaleOverride::new(Some(Locale::En));
    for width in [44, 80] {
        let mut p = Panel::new();
        p.width = width;
        let mut data = snapshot();
        data["actual"]["directories"] = Value::Array(
            (1..=12)
                .map(|n| json!({"path":format!("/root/工具-{n}"), "state":"available"}))
                .collect(),
        );
        apply(&mut p, data);
        let buffer = p.buffer();
        let focus = buffer
            .content
            .iter()
            .position(|cell| cell.symbol() == "▎")
            .unwrap();
        assert!(
            buffer.content[focus..focus + 2]
                .iter()
                .all(|c| !c.modifier.contains(Modifier::REVERSED))
        );
        assert!(!buffer_text(&buffer).contains("48210  may"));
        p.keys(&[Down, Char('d'), Char('v')]);
        let buffer = p.buffer();
        let body = p.model.sheet.layout.body;
        let text = buffer_text(&buffer);
        let first = body.y + u16::from(width == 44);
        let tenth = first + 9;
        assert_eq!(buffer[(body.x, first)].symbol(), " ", "{text}");
        assert_eq!(buffer[(body.x + 1, first)].symbol(), "1");
        assert_eq!(buffer[(body.x, tenth)].symbol(), "1");
        assert_eq!(buffer[(body.x + 1, tenth)].symbol(), "0");
        for y in [first, tenth] {
            assert_eq!(buffer[(body.x + 2, y)].symbol(), ".");
            assert_eq!(buffer[(body.x + 4, y)].symbol(), "工");
            assert_eq!(buffer[(body.x + 6, y)].symbol(), "具");
        }
        let mut thumbs = 0;
        for y in body.y..body.bottom() {
            if buffer[(width - 3, y)].symbol() == "▏" {
                thumbs += 1;
                assert_eq!(buffer[(width - 4, y)].symbol(), " ");
                assert_eq!(buffer[(width - 2, y)].symbol(), " ");
                assert_eq!(buffer[(width - 1, y)].symbol(), "│");
            }
        }
        assert!(thumbs > 0, "{text}");
        if width == 44 {
            assert!(text.contains("Actual │ Draft"), "{text}");
        }
    }
}

#[test]
fn workspace_readback_with_unavailable_environment_keeps_last_actual_separate_and_disarms_save() {
    let mut p = Panel::new();
    apply(&mut p, snapshot());
    p.draw();
    p.keys(&[Down, Char('d'), Char('v')]);
    action(&mut p, "preview");
    let mut reply = snapshot();
    reply["scope"] = json!("preview");
    reply["revision"] = json!(1);
    reply["status"] = json!("environment");
    reply["actual"]["revision"] = Value::Null;
    reply["actual"]["directories"] = json!([]);
    reply["actual"]["unavailableReason"] = json!("environment");
    apply(&mut p, reply);
    let panel = p.model.sheet.workspace.as_ref().unwrap();
    assert!(!panel.can_save());
    assert_eq!(panel.actual.directories.len(), 3);
    assert_eq!(panel.draft.len(), 2);
    assert!(panel.changed());
    p.keys(&[Enter]);
    assert!(p.model.take_workspace_action().is_none());
    p.keys(&[Char('r')]);
    assert_eq!(action(&mut p, "preview").revision, Some(2));
}

#[test]
fn workspace_a_new_edit_clears_the_previous_save_receipt() {
    for (key, prior) in [(Char('p'), k::WS_SAVED), (Char('d'), k::WS_VERIFIED)] {
        let mut p = Panel::new();
        apply(&mut p, snapshot());
        p.model.sheet.workspace.as_mut().unwrap().notice = Some(prior);
        p.draw();
        p.keys(&[Down, key]);
        let panel = p.model.sheet.workspace.as_ref().unwrap();
        assert!(panel.changed());
        assert!(panel.notice.is_none());
    }
}

#[test]
fn workspace_from_resume_only_opens_over_the_originating_visible_detail() {
    let mut p = Panel::new();
    p.model.session_id = Some("other".into());
    apply(&mut p, snapshot());
    assert!(p.model.sheet.workspace.is_none());
    p.model.apply(
        &PresentationEvent::new(
            u32::MAX,
            kind::RESUME_PICKER,
            json!({
                "sessions":[{"sessionId":"s-1","draft":false,"cwd":"/start"}],
                "snapshotId":2, "revision":4
            }),
        )
        .with_control(true),
    );
    p.draw();
    p.event(KeyEvent::new(Char('o'), KeyModifiers::CONTROL));
    p.draw();
    p.keys(&[Char('w')]);
    let request = p
        .shared
        .sink
        .lock()
        .unwrap()
        .drain()
        .into_iter()
        .find(|a| a.r#type == "resume-workspace" && a.scope.as_deref() == Some("open"))
        .unwrap();
    let mut frame = snapshot();
    frame["resume"] = json!({
        "requestId":request.request_id, "snapshotId":2, "revision":4, "scopeRevision":0
    });
    p.keys(&[Char('?')]);
    apply(&mut p, frame.clone());
    assert!(p.model.sheet.workspace.is_none());
    p.keys(&[Esc]);
    apply(&mut p, frame.clone());
    assert!(p.model.sheet.workspace.is_some());
    p.draw();
    p.keys(&[Esc, Esc]);
    assert!(p.model.sheet.workspace.is_none());
    frame["snapshotId"] = json!(7);
    apply(&mut p, frame);
    assert!(p.model.sheet.workspace.is_none());
}
