//! `resume-close` 产生点 + `snapshotId` 载荷/寿命墓碑的
//!
//! 钉住的合同：
//! - Browse Esc emit **恰一次** `resume-close`，携带 `snapshotId` + `revision`；
//! - Enter（apply）只发 `resume-apply`、**不双发** close；
//! - 搜索态的分层 Esc（清词 / 离焦）零 close emit，直到真正 Browse 关层；
//! - 已结束寿命的迟到 `resume_picker` 帧被墓碑**整帧丢弃**（不开层、不刷
//!   新）；token 严格更大的新寿命照常开层；
//! - 会话切换（`reset_session_projection`）同样把旧寿命送入墓碑，且墓碑跨
//!   reset 存活（不能只依赖 TS 收到 close 的时序）；
//! - Enter（apply）结束的寿命同样入墓碑。

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::json;

use dsh_build_tui::dto::{PresentationEvent, kind};
use dsh_build_tui::tui::{TimelineModel, handle_resume_picker_key};

fn control(kind_str: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(u32::MAX, kind_str, payload).with_control(true)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn line(code: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(code), KeyModifiers::NONE)
}

fn open(payload: serde_json::Value) -> TimelineModel {
    let mut model = TimelineModel::new();
    model.apply(&control(kind::RESUME_PICKER, payload));
    assert!(model.resume_picker_open(), "payload opens the overlay");
    model
}


#[test]
fn browse_esc_emits_exactly_one_close_with_tokens() {
    let mut model = open(json!({
        "sessions": [{ "sessionId": "s1", "title": "真会话" }],
        "snapshotId": 5,
        "revision": 7
    }));
    let actions = handle_resume_picker_key(&key(KeyCode::Esc), &mut model);
    assert_eq!(actions.len(), 1, "Esc emit 恰一个 action");
    assert_eq!(actions[0].r#type, "resume-close");
    assert_eq!(
        actions[0].snapshot_id,
        Some(5),
        "snapshotId 原样回传（R3 §4）"
    );
    assert_eq!(actions[0].revision, Some(7), "revision 原样回传（R3 §4）");
    assert!(!model.resume_picker_open(), "浮层已移除，寿命终止");
    assert!(handle_resume_picker_key(&key(KeyCode::Esc), &mut model).is_empty());
    let wire = serde_json::to_value(&actions[0]).unwrap();
    assert_eq!(
        wire["snapshotId"], 5,
        "native action JSON uses the wire field name"
    );
    assert_eq!(wire["revision"], 7);
}

#[test]
fn enter_apply_does_not_double_emit_close() {
    let mut model = open(json!({
        "sessions": [{ "sessionId": "s1" }],
        "snapshotId": 5,
        "revision": 7
    }));
    let actions = handle_resume_picker_key(&key(KeyCode::Enter), &mut model);
    assert_eq!(actions.len(), 1, "Enter 只发 apply");
    assert_eq!(actions[0].r#type, "resume-apply");
    assert_eq!(actions[0].snapshot_id, Some(5));
    assert_eq!(actions[0].revision, Some(7));
    assert!(
        actions.iter().all(|a| a.r#type != "resume-close"),
        "Enter（apply）不发 close（R3 §4：不双发）"
    );
    assert!(!model.resume_picker_open());
}

#[test]
fn search_ladder_esc_clears_before_closing() {
    let mut model = open(json!({
        "sessions": [{ "sessionId": "s1", "title": "会话一" }],
        "snapshotId": 5,
        "revision": 7
    }));
    handle_resume_picker_key(&line('f'), &mut model);
    let actions = handle_resume_picker_key(&key(KeyCode::Esc), &mut model);
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].r#type, "resume-search", "搜索态 Esc 只清词");
    assert_eq!(actions[0].query.as_deref(), Some(""));
    assert!(model.resume_picker().unwrap().query.is_empty());
    let actions = handle_resume_picker_key(&key(KeyCode::Esc), &mut model);
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].r#type, "resume-close", "真正关模态才发 close");
    assert!(!model.resume_picker_open());
}

// 寿命墓碑：迟到帧不得重开面板

#[test]
fn late_frames_of_ended_life_are_tombstoned_and_new_life_opens() {
    let mut model = open(json!({
        "sessions": [{ "sessionId": "s1" }],
        "snapshotId": 5,
        "revision": 7
    }));
    let actions = handle_resume_picker_key(&key(KeyCode::Esc), &mut model);
    assert_eq!(actions[0].r#type, "resume-close");
    assert!(!model.resume_picker_open());

    // 同寿命的迟到重推（revision 更高、snapshotId 相同）→ 整帧丢弃。
    model.apply(&control(
        kind::RESUME_PICKER,
        json!({
            "sessions": [{ "sessionId": "s1" }, { "sessionId": "s2" }],
            "snapshotId": 5,
            "revision": 9
        }),
    ));
    assert!(
        !model.resume_picker_open(),
        "已结束寿命的迟到帧不得重开面板（R3 §1 墓碑）"
    );

    // 更旧寿命的迟到帧同理（token 单调，≤ 墓碑一律拒绝）。
    model.apply(&control(
        kind::RESUME_PICKER,
        json!({
            "sessions": [{ "sessionId": "s1" }],
            "snapshotId": 4,
            "revision": 6
        }),
    ));
    assert!(!model.resume_picker_open());

    // 新寿命（token 严格更大）照常开层。
    model.apply(&control(
        kind::RESUME_PICKER,
        json!({
            "sessions": [{ "sessionId": "s1", "title": "新寿命" }],
            "snapshotId": 10,
            "revision": 10
        }),
    ));
    assert!(model.resume_picker_open(), "新寿命照常开层");
    assert_eq!(model.resume_picker().unwrap().snapshot_id, Some(10));
}

#[test]
fn enter_apply_also_tombstones_the_life() {
    let mut model = open(json!({
        "sessions": [{ "sessionId": "s1" }],
        "snapshotId": 5,
        "revision": 7
    }));
    let actions = handle_resume_picker_key(&key(KeyCode::Enter), &mut model);
    assert_eq!(actions[0].r#type, "resume-apply");
    // 切换在飞窗口里的迟到重推（TS 侧构建竞速）：apply 结束的寿命同样不得
    // 被重开。
    model.apply(&control(
        kind::RESUME_PICKER,
        json!({
            "sessions": [{ "sessionId": "s1" }],
            "snapshotId": 5,
            "revision": 9
        }),
    ));
    assert!(
        !model.resume_picker_open(),
        "apply 结束的寿命迟到帧被墓碑拒绝"
    );
}

#[test]
fn session_reset_tombstones_the_life_and_survives_the_reset() {
    let mut model = open(json!({
        "sessions": [{ "sessionId": "s1" }],
        "snapshotId": 5,
        "revision": 7
    }));
    model.reset_session_projection();
    assert!(!model.resume_picker_open(), "reset 清层");
    // 切换结束后，旧寿命的迟到帧不得在新会话里重开面板 —— 墓碑跨 reset
    // 存活（reset_session_projection 刻意不清墓碑）。
    model.apply(&control(
        kind::RESUME_PICKER,
        json!({
            "sessions": [{ "sessionId": "s1" }],
            "snapshotId": 5,
            "revision": 9
        }),
    ));
    assert!(
        !model.resume_picker_open(),
        "reset 后旧寿命迟到帧被墓碑拒绝"
    );
    // 新寿命照常开层。
    model.apply(&control(
        kind::RESUME_PICKER,
        json!({
            "sessions": [{ "sessionId": "s1" }],
            "snapshotId": 6,
            "revision": 6
        }),
    ));
    assert!(model.resume_picker_open(), "新寿命在新会话里照常开层");
}

#[test]
fn frames_without_snapshot_id_bypass_the_tombstone() {
    // 旧生成端（载荷无 snapshotId）不核对墓碑：既有行为原样保留（fail-open，
    // 缺省回退）。开层 → 关层 → 无 token 帧照常开层。
    let mut model = open(json!({ "sessions": [{ "sessionId": "s1" }] }));
    handle_resume_picker_key(&key(KeyCode::Esc), &mut model);
    assert!(!model.resume_picker_open());
    model.apply(&control(
        kind::RESUME_PICKER,
        json!({ "sessions": [{ "sessionId": "s1" }] }),
    ));
    assert!(
        model.resume_picker_open(),
        "无 token 的帧不走墓碑核对（旧生成端兼容）"
    );
}

#[test]
fn known_life_rejects_stale_revision_and_unknown_or_older_life() {
    let mut model = open(json!({
        "sessions": [{"sessionId": "s1"}], "snapshotId": 5, "revision": 7
    }));
    for payload in [
        json!({"sessions": [{"sessionId": "stale"}], "snapshotId": 5, "revision": 6}),
        json!({"sessions": [{"sessionId": "duplicate"}], "snapshotId": 5, "revision": 7}),
        json!({"sessions": [{"sessionId": "unknown"}], "revision": 8}),
        json!({"sessions": [{"sessionId": "older"}], "snapshotId": 4, "revision": 9}),
    ] {
        model.apply(&control(kind::RESUME_PICKER, payload));
        let picker = model.resume_picker().unwrap();
        assert_eq!(picker.snapshot_id, Some(5));
        assert_eq!(picker.revision, Some(7));
        assert_eq!(picker.selected_session_id().as_deref(), Some("s1"));
    }
}

#[test]
fn newer_life_resets_local_state_and_old_frame_cannot_replace_it() {
    let mut model = open(json!({
        "sessions": [{"sessionId": "s1"}], "snapshotId": 5, "revision": 7
    }));

    handle_resume_picker_key(&line('f'), &mut model);
    model.apply(&control(
        kind::RESUME_PICKER,
        json!({
            "sessions": [{"sessionId": "new"}], "snapshotId": 8, "revision": 8
        }),
    ));
    let picker = model.resume_picker().unwrap();
    assert_eq!(picker.snapshot_id, Some(8));
    assert!(picker.query.is_empty());
    assert!(
        picker
            .render_lines()
            .iter()
            .any(|line| line.to_string().contains('▌'))
    );
    model.apply(&control(
        kind::RESUME_PICKER,
        json!({
            "sessions": [{"sessionId": "old"}], "snapshotId": 5, "revision": 9
        }),
    ));
    assert_eq!(
        model
            .resume_picker()
            .unwrap()
            .selected_session_id()
            .as_deref(),
        Some("new")
    );
}

#[test]
fn current_id_is_consumed_as_a_list_row_by_the_native_picker() {
    // 用户改定：当前会话留在候选行里（`●` 标记）； 用户
    // 批准后初始高亮就落在它上面（Enter 只关闭、不重载），`r` 仍跳过它。
    let model = open(json!({
        "sessions": [{"sessionId": "current"}, {"sessionId": "other"}],
        "snapshotId": 5, "revision": 5, "currentSessionId": "current"
    }));
    let picker = model.resume_picker().unwrap();
    assert!(
        picker.visible_rows().any(|row| row.session_id == "current"),
        "当前会话就是列表里的一行"
    );
    assert_eq!(picker.selected_session_id().as_deref(), Some("current"));
}
