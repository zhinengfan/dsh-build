use super::*;
use crate::tui::session_delete::DeleteStatus;

const FIRST: &str = "session-12345678-1234-1234-1234-000000000001";
const OTHER: &str = "session-12345678-1234-1234-1234-000000000002";

fn list(p: &mut Panel, frame: u32, ids: &[&str]) {
    let rows = ids
        .iter()
        .map(|id| json!({"sessionId": id, "title": "Same", "draft": false}))
        .collect::<Vec<_>>();
    p.model.apply(
        &PresentationEvent::new(
            u32::MAX,
            kind::RESUME_PICKER,
            json!({
                "snapshotId": 3, "revision": 4, "frameRevision": frame, "sessions": rows,
            }),
        )
        .with_control(true),
    );
    p.draw();
}

fn response(p: &mut Panel, request: &str, id: &str, status: &str, message: &str) -> String {
    p.model.apply(
        &PresentationEvent::new(
            u32::MAX,
            kind::RESUME_DELETE,
            json!({
                "requestId": request, "sessionId": id, "status": status, "message": message,
            }),
        )
        .with_control(true),
    );
    p.draw()
}

fn prepare(p: &mut Panel) -> String {
    list(p, 4, &[FIRST, OTHER]);
    p.event(KeyEvent::new(Char('o'), KeyModifiers::CONTROL));
    assert!(p.draw().contains("d永久删除"));
    let detail = p.shared.sink.lock().unwrap().drain();
    assert_eq!(detail[0].r#type, "resume-workspace");
    p.keys(&[Char('d')]);
    let actions = p.shared.sink.lock().unwrap().drain();
    assert_eq!(actions.len(), 1);
    let check = &actions[0];
    assert_eq!(check.r#type, "resume-delete");
    assert_eq!(check.session_id.as_deref(), Some(FIRST));
    assert_eq!(check.scope.as_deref(), Some("prepare"));
    assert_eq!((check.snapshot_id, check.revision), (Some(3), Some(4)));
    check.request_id.clone().unwrap()
}

#[test]
fn a_truncated_session_id_disarms_delete_even_when_there_is_no_local_work() {
    let _locale = LocaleOverride::new(Some(Locale::Zh));
    for mode in [ScreenMode::Fullscreen, ScreenMode::Minimal] {
        let mut p = Panel::new();
        p.model.screen_mode = mode;
        let request = prepare(&mut p);
        response(&mut p, &request, FIRST, "ready", "");
        p.keys(&[Right]);
        p.width = 24;
        p.height = 7;
        let tiny = p.draw();
        assert!(
            tiny.contains("放大窗口") && !tiny.contains("确认永久删除"),
            "{tiny}"
        );
        p.keys(&[Right, Enter, KeyCode::Tab, Enter]);
        assert!(p.model.take_delete_action().is_none());
        p.width = 44;
        p.height = 24;
        let expanded = p.draw();
        assert!(
            expanded.contains("▎[取消]") && expanded.replace(['│', '\n'], "").contains(FIRST),
            "{expanded}"
        );
        p.keys(&[Esc]);
        assert_eq!(
            p.model.take_delete_decision(),
            Some((FIRST.into(), DeleteDecision::Cancel))
        );
    }
}

#[test]
fn permanent_delete_freezes_the_detail_and_does_not_rearm_after_submission() {
    let _locale = LocaleOverride::new(Some(Locale::Zh));
    for width in [44, 80] {
        let mut p = Panel::new();
        p.width = width;
        let request = prepare(&mut p);
        p.keys(&[Enter, Right]);
        response(&mut p, "stale", FIRST, "ready", "");
        response(&mut p, &request, OTHER, "ready", "");
        assert_eq!(
            p.model.sheet.delete.as_ref().unwrap().status,
            DeleteStatus::Checking
        );
        let ready = response(&mut p, &request, FIRST, "ready", "有未交内容 · 草稿");
        for word in ["Same", "000001", "未交内容", "▎[取消]", "无法撤销"] {
            assert!(ready.contains(word), "{ready}");
        }
        let buffer = p.buffer();
        let bar = buffer
            .content
            .iter()
            .find(|cell| cell.symbol() == "▎")
            .unwrap();
        assert_eq!(bar.fg, crate::theme::focus().fg.unwrap_or(Color::Reset));
        if width == 80 {
            let help = p.keys(&[Char('?')]);
            assert!(
                help.contains("←→/Tab切换·Enter执行当前焦点·Esc取消"),
                "{help}"
            );
            p.keys(&[Esc]);
        }
        list(&mut p, 5, &[OTHER, FIRST]);
        p.model.resume_picker_mut().unwrap().cursor = 0;
        p.model.resume_picker_mut().unwrap().details = Some(OTHER.to_owned());
        assert!(p.keys(&[KeyCode::Tab]).contains("▎[确认永久删除]"));
        p.keys(&[Enter, Enter]);
        let confirm = p.model.take_delete_action().unwrap();
        assert_eq!(confirm.session_id.as_deref(), Some(FIRST));
        assert_eq!(confirm.request_id.as_deref(), Some(request.as_str()));
        assert_eq!(confirm.scope.as_deref(), Some("confirm"));
        assert!(p.model.take_delete_action().is_none());
        let pending = response(&mut p, &request, FIRST, "ready", "old confirmation");
        assert!(
            pending.contains("结果未知") && !pending.contains("oldconfirmation"),
            "{pending}"
        );
        let partial = response(&mut p, &request, FIRST, "partial", "整组待核对");
        assert!(
            partial.contains("待核对") && partial.contains("已忽略连按回车"),
            "{partial}"
        );
        assert!(p.keys(&[Down]).contains("r刷新核对"));
        p.keys(&[Enter, Right, Enter]);
        assert!(p.model.take_delete_action().is_none());
        p.keys(&[Char('r')]);
        let refresh = p.model.take_delete_action().unwrap();
        assert_eq!(refresh.scope.as_deref(), Some("refresh"));
        assert_eq!(refresh.session_id.as_deref(), Some(FIRST));
        p.keys(&[Esc]);
        assert!(p.model.sheet.delete.is_none());
        p.assert_local();
    }
}

#[test]
fn cancel_is_the_default_and_a_late_reply_cannot_cover_workspace() {
    let _locale = LocaleOverride::new(Some(Locale::Zh));
    for key in [Esc, Enter] {
        let mut p = Panel::new();
        let request = prepare(&mut p);
        response(&mut p, &request, FIRST, "ready", "");
        p.keys(&[key]);
        let cancel = p.model.take_delete_action().unwrap();
        assert_eq!(cancel.scope.as_deref(), Some("cancel"));
        assert_eq!(cancel.session_id.as_deref(), Some(FIRST));
        assert!(p.model.sheet.delete.is_none());
        p.open_workspace();
        response(&mut p, &request, FIRST, "ready", "");
        assert!(p.model.sheet.delete.is_none());
        assert!(p.model.sheet.workspace.is_some());
        p.assert_local();
    }
}

#[test]
fn current_writer_release_preserves_only_the_receipt_and_enter_guard() {
    let _locale = LocaleOverride::new(Some(Locale::Zh));
    let mut p = Panel::new();
    p.model.session_id = Some(FIRST.into());
    p.model.instance = Some("writer".into());
    let request = prepare(&mut p);
    response(&mut p, &request, FIRST, "ready", "");
    p.event(KeyEvent::new_with_kind(
        Enter,
        KeyModifiers::NONE,
        KeyEventKind::Release,
    ));
    p.keys(&[Right, Enter]);
    assert_eq!(
        p.model.take_delete_decision(),
        Some((FIRST.into(), DeleteDecision::Confirm))
    );
    let guard = p.model.sheet.runtime.transition_key;
    assert_eq!(guard.map(|pair| pair.0), Some(Enter));
    p.model.release_window(
        &PresentationEvent::new(
            u32::MAX,
            kind::SESSION_RELEASED,
            json!({
                "sessionId": FIRST, "instance":"writer", "deleted":false, "notice":"Stopped"
            }),
        )
        .with_control(true),
        &mut p.editor,
        &mut crate::tui::team::TeamWorkspace::default(),
    );
    assert_eq!(p.model.sheet.runtime.transition_key, guard);
    assert_eq!(p.model.released_notice(), Some("Stopped"));
    assert_eq!(
        p.model.sheet.delete.as_ref().unwrap().status,
        DeleteStatus::Waiting
    );
    let timeout = response(&mut p, &request, FIRST, "timeout", "停止和释放可能仍在进行");
    assert!(
        timeout.contains("释放超时")
            && timeout.contains("可能仍在进行")
            && timeout.contains("Ctrl+L"),
        "{timeout}"
    );
    p.model.sheet.runtime.transition_key = Some((
        Enter,
        std::time::Instant::now() - std::time::Duration::from_secs(2),
    ));
    assert!(!p.model.sheet.runtime.transition_tail(&press(Enter)));
    assert!(
        !p.model
            .sheet
            .runtime
            .transition_tail(&KeyEvent::new_with_kind(
                Enter,
                KeyModifiers::NONE,
                KeyEventKind::Release
            ))
    );
    p.keys(&[Enter, Enter]);
    assert!(p.model.take_delete_action().is_none());
    assert_eq!(p.model.released_notice(), Some("Stopped"));
}

#[test]
fn delete_cannot_hide_a_local_work_warning_on_resize() {
    let _locale = LocaleOverride::new(Some(Locale::Zh));
    let mut p = Panel::new();
    let request = prepare(&mut p);
    let notice = "请核对未交内容或进行中的工作（草稿 · 正在运行的回合 · 待发送队列 · 未交表单 · Shell · 待领结果 · 终端）";
    response(&mut p, &request, FIRST, "ready", notice);
    p.keys(&[Right]);
    for (width, height) in [(44, 12), (24, 7)] {
        p.width = width;
        p.height = height;
        let small = p.draw();
        assert!(
            small.contains("放大窗口") && !small.contains("确认永久删除"),
            "{small}"
        );
        p.keys(&[Right, Enter]);
        assert!(p.model.take_delete_action().is_none());
    }
    p.width = 44;
    p.height = 24;
    let restored = p.draw();
    for label in ["▎[取消]", "草稿", "待发送队列", "终端"] {
        assert!(restored.contains(label), "{restored}");
    }
    p.keys(&[Esc]);
    assert_eq!(
        p.model.take_delete_decision(),
        Some((FIRST.into(), DeleteDecision::Cancel))
    );
}
