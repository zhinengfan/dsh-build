//! 会话内切换（resume-existing）、lineage 呈现
//! 与 /copy 扩展（回合全文 / 块元数据 / 查看器范围）。
//!
//! （docs/architecture.md#会话交接与恢复）。
//! 切换的会话侧机制在 TS（switchIntoSession + coordinator resume-existing）；
//! 本文件只钉 Rust 呈现面合同：
//! - `session_reset(sessionSwitch)` → composer 草稿按 per-session stash 换装
//!   （切回源会话还原；fork/rewind 的 reset 不带标记，草稿照旧存活）；
//! - `chat_start` 携带的 fork 来源链（parentSession/parentTitle）只作呈现，
//!   session_reset 清场；
//! - `copy_request {scope:'turn', turn:N}` → 第 N 回合全文复制（带范围标签）。

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::json;
use xai_ratatui_textarea::TextArea;

use dsh_build_tui::SharedState;
use dsh_build_tui::dto::{PresentationEvent, kind};
use dsh_build_tui::fullscreen::FullscreenFocus;
use dsh_build_tui::tui::{TimelineModel, handle_key};

fn ev(seq: u32, kind_str: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind_str, payload)
}

fn control(kind_str: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(u32::MAX, kind_str, payload).with_control(true)
}

fn key(code: KeyCode) -> crossterm::event::KeyEvent {
    crossterm::event::KeyEvent::new(code, KeyModifiers::NONE)
}

fn reset_event(session_id: &str, session_switch: bool) -> PresentationEvent {
    let mut payload = json!({ "sessionId": session_id, "generation": 2 });
    if session_switch {
        payload["sessionSwitch"] = json!(true);
    }
    control(kind::SESSION_RESET, payload)
}

fn chat_start(session_id: &str) -> PresentationEvent {
    control(
        kind::CHAT_START,
        json!({ "sessionId": session_id, "cwd": "/tmp/w" }),
    )
}


#[test]
fn session_switch_swaps_draft_and_restores_on_switch_back() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start("s1"));

    // 源会话草稿在 resume-apply 发射前捕获（空草稿也捕获：切换 = 换装）。
    let mut textarea = TextArea::new();
    textarea.set_text("源会话草稿");
    model.capture_session_draft(&textarea);

    // 切到 s2：session_reset 带 sessionSwitch → 排定换装（s2 无条目 = 清空）。
    model.apply(&reset_event("s2", true));
    assert!(
        model.consume_switch_draft_restore(&mut textarea),
        "switch reset schedules the draft swap"
    );
    assert_eq!(
        textarea.text(),
        "",
        "target session has no stash → composer cleared"
    );
    // 消费即清位：重复消费是 no-op。
    assert!(!model.consume_switch_draft_restore(&mut textarea));

    // s2 里写了新草稿；切回 s1 → 还原源会话草稿（自动 stash 依赖闭环）。
    textarea.set_text("目标会话草稿");
    model.capture_session_draft(&textarea);
    model.apply(&reset_event("s1", true));
    assert!(model.consume_switch_draft_restore(&mut textarea));
    assert_eq!(
        textarea.text(),
        "源会话草稿",
        "switching back restores the source session's stashed draft"
    );
}

#[test]
fn fork_reset_without_switch_flag_never_schedules_a_draft_swap() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start("s1"));
    let mut textarea = TextArea::new();
    textarea.set_text("fork 前草稿");
    model.capture_session_draft(&textarea);

    // fork/rewind 的 session_reset 不带 sessionSwitch —— 草稿随 fork 存活
    // 是既有合同（注记），换装不得误触发。
    model.apply(&reset_event("child", false));
    assert!(
        !model.consume_switch_draft_restore(&mut textarea),
        "no swap scheduled without the sessionSwitch flag"
    );
    assert_eq!(
        textarea.text(),
        "fork 前草稿",
        "the composer draft survives a fork/rewind rebind"
    );
}

#[test]
fn capture_without_a_session_is_a_noop_and_stash_swap_is_idempotent() {
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    textarea.set_text("无会话草稿");
    // 无活动会话（理论不可达）不捕获、不 panic。
    model.capture_session_draft(&textarea);
    model.apply(&reset_event("s9", true));
    assert!(model.consume_switch_draft_restore(&mut textarea));
    assert_eq!(textarea.text(), "", "swap without any stash entry clears");
}


#[test]
fn chat_start_plants_lineage_and_session_reset_clears_it() {
    let mut model = TimelineModel::new();
    assert_eq!(model.parent_session(), None);
    assert_eq!(model.parent_title(), None);

    model.apply(&control(
        kind::CHAT_START,
        json!({
            "sessionId": "child",
            "cwd": "/tmp/w",
            "parentSession": "parent-1",
            "parentTitle": "父会话标题"
        }),
    ));
    assert_eq!(model.parent_session(), Some("parent-1"));
    assert_eq!(model.parent_title(), Some("父会话标题"));

    // 根会话（chat_start 不带 lineage 字段）→ 无标识；session_reset 清场后
    // 同样归零（chat_start 会随新会话重推）。
    model.apply(&reset_event("root", false));
    assert_eq!(model.parent_session(), None, "session reset clears lineage");
    assert_eq!(model.parent_title(), None);
    model.apply(&chat_start("root"));
    assert_eq!(model.parent_session(), None);
}


fn two_turn_model() -> TimelineModel {
    let mut model = TimelineModel::new();
    model.apply(&ev(1, kind::TURN, json!({ "turn": 1 })));
    model.apply(&ev(2, kind::USER_MESSAGE, json!({ "content": "第一问" })));
    let mut answer = ev(3, kind::ASSISTANT_MESSAGE, json!({ "content": "第一答" }));
    answer.time = Some(65000.0);
    model.apply(&answer);
    model.apply(&ev(
        4,
        kind::TURN,
        json!({ "turn": 1, "reason": { "kind": "completed" } }),
    ));
    model.apply(&ev(5, kind::TURN, json!({ "turn": 2 })));
    model.apply(&ev(6, kind::USER_MESSAGE, json!({ "content": "第二问" })));
    model.apply(&ev(
        7,
        kind::ASSISTANT_MESSAGE,
        json!({ "content": "第二答" }),
    ));
    model
}

#[test]
fn copy_request_turn_scope_resolves_that_turns_full_text() {
    let mut model = two_turn_model();
    model.apply(&control(
        kind::COPY_REQUEST,
        json!({ "scope": "turn", "turn": 2 }),
    ));
    let action = model
        .take_copy_request_action()
        .expect("turn copy yields an action");
    assert_eq!(action.r#type, "copy");
    let text = action.text.expect("copy action carries text");
    assert!(
        text.contains("第二问") && text.contains("第二答"),
        "turn 2 full text = user + assistant bodies: {text}"
    );
    assert!(
        !text.contains("第一问"),
        "turn 2 copy never leaks turn 1 content: {text}"
    );
    let scope = action.scope.expect("scope label rides the action");
    assert!(scope.contains('2'), "scope label names the turn: {scope}");
}

#[test]
fn copy_request_latest_assistant_scope_still_works() {
    let mut model = two_turn_model();
    model.apply(&control(
        kind::COPY_REQUEST,
        json!({ "scope": "latest-assistant" }),
    ));
    let action = model
        .take_copy_request_action()
        .expect("latest-assistant copy yields an action");
    assert_eq!(action.text.as_deref(), Some("第二答"));
    assert_eq!(action.scope, None, "R4 shape stays unlabeled");
}

#[test]
fn copy_request_for_a_missing_turn_degrades_to_a_neutral_hint() {
    let mut model = two_turn_model();
    model.apply(&control(
        kind::COPY_REQUEST,
        json!({ "scope": "turn", "turn": 99 }),
    ));
    assert!(
        model.take_copy_request_action().is_none(),
        "missing turn → no action"
    );
}


#[test]
fn block_metadata_copy_carries_title_timestamp_and_body() {
    let mut model = TimelineModel::new();
    let mut answer = ev(
        1,
        kind::ASSISTANT_MESSAGE,
        json!({ "content": "元数据正文" }),
    );
    answer.time = Some(65000.0);
    model.apply(&answer);
    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Tab)));
    let action = model
        .copy_selected_block_metadata()
        .expect("selected block yields metadata copy");
    assert_eq!(action.r#type, "copy");
    let text = action.text.expect("metadata text");
    assert!(text.contains("元数据正文"), "body rides the copy: {text}");
    assert!(
        text.contains("1970-01-01"),
        "full-resolution timestamp rides the copy: {text}"
    );
    assert!(
        action.scope.is_some(),
        "metadata copy is labeled for the 已复制 · <范围> hint"
    );
}


fn viewer_model() -> TimelineModel {
    let mut model = TimelineModel::new();
    // 列表正文逐行渲染（普通段落会把换行折成单行）。
    model.apply(&ev(
        1,
        kind::ASSISTANT_MESSAGE,
        json!({ "content": "- alpha\n- beta\n- gamma" }),
    ));
    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Tab)));
    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Enter)));
    assert!(model.fullscreen().viewer().is_some(), "viewer open");
    model
}

#[test]
fn viewer_selected_block_copy_is_the_whole_source_block() {
    let mut model = viewer_model();
    let visible: Vec<String> = model
        .fullscreen_mut()
        .viewer_lines(60, 3)
        .iter()
        .map(ToString::to_string)
        .collect();
    assert!(
        visible.iter().any(|row| row.contains("alpha")),
        "fixture precondition: the small window shows body rows: {visible:?}"
    );
    let action = model
        .copy_viewer_selected_block()
        .expect("the selected block copies");
    let text = action.text.expect("copy always carries text");
    assert!(
        text.contains("alpha") && text.contains("beta") && text.contains("gamma"),
        "whole block copy includes every source row, including offscreen bytes: {text:?}"
    );
    assert!(
        !text.contains("Assistant") && !text.contains("Esc"),
        "fixed chrome never enters block copy: {text:?}"
    );
    assert_eq!(
        action.scope.as_deref(),
        Some("阅读器区块"),
        "the copy is labeled as a reader block"
    );
    // Scrolling never narrows the selected block's payload.
    model.fullscreen_mut().viewer_scroll(1);
    let again = model
        .copy_viewer_selected_block()
        .expect("the same block still copies")
        .text
        .expect("copy always carries text");
    assert_eq!(text, again);
}

#[test]
fn viewer_selected_block_copy_preserves_wrapped_cjk_without_soft_newlines() {
    let body: String = "甲乙丙丁戊己庚辛壬癸".repeat(8);
    let mut model = TimelineModel::new();
    model.apply(&ev(1, kind::ASSISTANT_MESSAGE, json!({ "content": body })));
    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Tab)));
    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Enter)));
    assert!(model.fullscreen().viewer().is_some(), "viewer open");
    model.fullscreen_mut().viewer_lines(20, 200);
    let text = model
        .copy_viewer_selected_block()
        .expect("the paragraph block copies")
        .text
        .expect("copy always carries text");
    assert_eq!(text, body, "source bytes keep their exact content");
    assert!(
        !text.contains('\n') && !text.contains("Esc"),
        "soft wrap and header chrome never enter copy: {text:?}"
    );
}

#[test]
fn viewer_whole_block_copy_returns_the_full_source_body() {
    let mut model = viewer_model();
    let action = model
        .copy_viewer_whole_block()
        .expect("whole block yields an action");
    let body = action.text.expect("whole body");
    assert!(
        body.contains("alpha") && body.contains("beta") && body.contains("gamma"),
        "whole block copy keeps every line: {body}"
    );
}

#[test]
fn timeline_y_keeps_the_r4_priority_and_c_reaches_metadata() {
    // `c` 臂只截留 Timeline 焦点（本文件不驱动 run_tui 键环，这里直接验证
    // 模型方法与焦点前提）；`y` 的 优先级（选词→查看器→选中块→最近
    // Assistant）已在既有测试钉住，此处确认 copy_text 不受本批影响。
    let mut model = two_turn_model();
    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Tab)));
    assert_eq!(
        model.fullscreen().focus(),
        FullscreenFocus::Timeline,
        "c/y metadata+copy arms own keys only with Timeline focus"
    );
    assert_eq!(
        model.fullscreen().copy_text(),
        Some("第二答".to_string()),
        "R4 copy priority unchanged"
    );
}

#[test]
fn reset_installs_target_draft_before_a_key_or_paste_can_use_source_text() {
    use dsh_build_tui::{
        SharedState,
        tui::{handle_key, handle_paste},
    };
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    let shared = SharedState::new();
    model.apply(&chat_start("source"));
    textarea.set_text("SOURCE_DRAFT");
    model.capture_session_draft(&textarea);
    model.apply(&reset_event("target", true));
    model.apply(&chat_start("target"));
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    assert!(shared.sink.lock().unwrap().drain().is_empty());
    assert_eq!(textarea.text(), "");
    textarea.set_text("TARGET_DRAFT");
    model.capture_session_draft(&textarea);
    model.apply(&reset_event("source", true));
    handle_paste(" appended", &mut textarea, &mut model);
    assert_eq!(textarea.text(), " appendedSOURCE_DRAFT");
}

#[test]
fn resume_confirmation_latches_input_until_explicit_host_completion() {
    use dsh_build_tui::{
        SharedState,
        tui::{handle_key, handle_paste},
    };
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    let shared = SharedState::new();
    model.apply(&chat_start("source"));
    textarea.set_text("source draft");
    model.apply(&control(
        kind::RESUME_PICKER,
        json!({"sessions":[{"sessionId":"target"}]}),
    ));
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    assert_eq!(
        shared.sink.lock().unwrap().drain()[0].r#type,
        "resume-apply"
    );
    handle_key(&key(KeyCode::Char('x')), &shared, &mut textarea, &mut model);
    handle_paste("ignored while modal is pending", &mut textarea, &mut model);
    assert_eq!(textarea.text(), "source draft");
    model.apply(&reset_event("target", true));
    model.apply(&chat_start("target"));
    model.apply(&control(kind::RESUME_COMPLETE, json!({})));
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    assert!(shared.sink.lock().unwrap().drain().is_empty());
    assert_eq!(textarea.text(), "");
    handle_key(&key(KeyCode::Char('x')), &shared, &mut textarea, &mut model);
    assert_eq!(textarea.text(), "x");
}

#[test]
fn session_switch_starts_a_new_undo_context_but_target_edits_remain_undoable() {
    use crossterm::event::KeyEvent;
    use dsh_build_tui::{SharedState, tui::handle_key};
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    textarea.set_text("SOURCE PRIVATE DRAFT");
    model.apply(&reset_event("target", true));
    model.consume_switch_draft_restore(&mut textarea);
    let undo = KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL);
    handle_key(&undo, &shared, &mut textarea, &mut model);
    assert_eq!(
        textarea.text(),
        "",
        "undo cannot cross the session boundary"
    );
    handle_key(&key(KeyCode::Char('x')), &shared, &mut textarea, &mut model);
    assert_eq!(textarea.text(), "x");
    handle_key(&undo, &shared, &mut textarea, &mut model);
    assert_eq!(
        textarea.text(),
        "",
        "edits in the target session still undo normally"
    );
}


#[test]
fn ctrl_c_stash_survives_picker_enter_and_requires_ctrl_s_on_return() {
    use dsh_build_tui::{SharedState, tui::handle_key};
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    model.apply(&chat_start("s1"));
    textarea.set_text("非空草稿锚");

    // 清稿要保留本会话可恢复的草稿。
    handle_key(
        &KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(textarea.text(), "", "Ctrl+C clears the draft");
    assert!(
        model.has_draft_stash(),
        "Ctrl+S slot carries the cleared draft"
    );

    // picker 只能经 `/resume` 打开（此刻 composer 恒空）；Enter 发射
    // resume-apply（永远携带非空 sessionId —— 空行表不再产生动作），
    // 空捕获不得覆盖刚 stash 的非空会话条目。
    model.apply(&control(
        kind::RESUME_PICKER,
        json!({"sessions": [{"sessionId": "s1"}]}),
    ));
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);

    // 切回原会话后由 Ctrl+S 找回暂存草稿。
    model.apply(&reset_event("s2", true));
    assert!(model.consume_switch_draft_restore(&mut textarea));
    assert_eq!(textarea.text(), "", "target session has no entry → cleared");
    model.apply(&reset_event("s1", true));
    model.apply(&control(
        kind::RESUME_COMPLETE,
        json!({ "sessionId": "s1", "generation": 2 }),
    ));
    assert!(model.consume_switch_draft_restore(&mut textarea));
    assert_eq!(textarea.text(), "");
    assert!(model.has_draft_stash());
    handle_key(
        &KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(textarea.text(), "非空草稿锚");
    assert!(!model.has_draft_stash());
}

// Input history comes from the current session's replay and live events.
fn delivered(seq: u32, session: &str, text: &str) -> PresentationEvent {
    let mut event = PresentationEvent::new(
        seq,
        kind::USER_MESSAGE,
        json!({
            "content": text, "source": { "kind": "user" }
        }),
    );
    event.session_id = Some(session.to_owned());
    event
}

#[test]
fn session_identity_change_clears_prompt_history_and_browse() {
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    model.apply(&chat_start("s1"));
    let mut textarea = TextArea::new();
    model.apply(&delivered(1, "s1", "old session prompt"));
    assert_eq!(model.prompt_history(), ["old session prompt"]);

    // Open the browse so a stale position would be observable after the reset.
    handle_key(&key(KeyCode::Up), &shared, &mut textarea, &mut model);
    assert_eq!(textarea.text(), "old session prompt");
    assert!(model.history_browsing());

    model.apply(&reset_event("s2", true));
    assert!(
        model.prompt_history().is_empty(),
        "↑ history belongs to the active session only"
    );
    assert!(
        !model.history_browsing(),
        "a stale browse position is dropped"
    );
    assert!(model.consume_switch_draft_restore(&mut textarea));
    handle_key(&key(KeyCode::Up), &shared, &mut textarea, &mut model);
    assert_eq!(textarea.text(), "", "↑ cannot recall the previous session");
    assert!(!model.history_browsing());
}

#[test]
fn unrelated_success_never_clears_either_sessions_manual_stash() {
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    let mut editor = TextArea::new();
    let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
    let ctrl_s = KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL);
    model.apply(&chat_start("s1"));
    editor.set_text("first stash");
    handle_key(&ctrl_c, &shared, &mut editor, &mut model);
    editor.set_text("replacement");
    let action = dsh_build_tui::tui::composer_submit_action(&mut editor, &mut model).unwrap();

    model.apply(&reset_event("s2", true));
    assert!(model.consume_switch_draft_restore(&mut editor));
    assert!(!model.has_draft_stash());
    editor.set_text("second stash");
    handle_key(&ctrl_c, &shared, &mut editor, &mut model);
    let id = action.submission_id.unwrap();
    model.apply(&control(
        kind::SUBMISSION_RECEIPT,
        json!({
            "submissionId": id, "acceptance": "accepted", "submitted": true
        }),
    ));
    assert!(model.has_draft_stash());
    handle_key(&ctrl_s, &shared, &mut editor, &mut model);
    assert_eq!(editor.text(), "second stash");
    assert!(!model.has_draft_stash());

    model.apply(&reset_event("s1", true));
    assert!(model.consume_switch_draft_restore(&mut editor));
    assert_eq!(editor.text(), "");
    assert!(
        model.has_draft_stash(),
        "the successful submission did not own this stash"
    );
    handle_key(&ctrl_s, &shared, &mut editor, &mut model);
    assert_eq!(editor.text(), "first stash");
    assert!(!model.has_draft_stash());
}

#[test]
fn full_replay_rebuilds_history_and_ignores_late_deliveries_from_another_session() {
    let event = delivered(1, "s1", "kept prompt");
    let mut model = TimelineModel::new();
    model.apply(&chat_start("s1"));
    model.apply(&event);
    model.apply(&reset_event("s2", true));
    model.apply(&delivered(2, "s1", "late prompt"));
    assert!(model.prompt_history().is_empty());

    model.apply(&reset_event("s1", true));
    model.apply(&event);
    assert_eq!(model.prompt_history(), ["kept prompt"]);
    model.apply(&reset_event("s1", false));
    assert!(model.prompt_history().is_empty());
    model.apply(&event);
    assert_eq!(model.prompt_history(), ["kept prompt"]);
}

#[test]
fn malformed_reset_preserves_identity_and_accepts_replay() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start("s1"));
    for reset in [
        json!({"generation":7}),
        json!({"sessionId":"","generation":8}),
    ] {
        model.apply(&control(kind::SESSION_RESET, reset));
        assert_eq!(model.session_id(), Some("s1"));
        model.apply(&delivered(1, "s1", "kept prompt"));
        assert_eq!(model.prompt_history(), ["kept prompt"]);
    }
}

#[test]
fn fork_replays_only_inherited_history_and_keeps_the_editable_prefill() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start("parent"));
    let mut textarea = TextArea::new();
    model.apply(&delivered(1, "parent", "retained parent prefix"));
    model.apply(&delivered(2, "parent", "discarded parent suffix"));

    model.apply(&control(
        kind::SESSION_RESET,
        json!({
            "sessionId": "child",
            "generation": 3,
            "draftPrefill": "换一种方案重写"
        }),
    ));
    model.apply(&delivered(1, "child", "retained parent prefix"));
    assert_eq!(model.prompt_history(), ["retained parent prefix"]);
    assert!(
        model.consume_pending_draft_prefill(&mut textarea),
        "DF07 prefill remains a real editable draft"
    );
    assert_eq!(textarea.text(), "换一种方案重写");
    assert!(!model.history_browsing());
}

#[test]
fn non_empty_picker_capture_still_overwrites_the_session_entry() {
    // 守卫边界：非空捕获（草稿真的在 composer 里，如单测直驱）恒覆盖 ——
    // 最新草稿胜出的既有合同不变。
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    model.apply(&chat_start("s1"));
    textarea.set_text("旧草稿");
    model.capture_session_draft(&textarea);
    textarea.set_text("新草稿");
    model.capture_session_draft_for_switch(&textarea);
    model.apply(&reset_event("s2", true));
    assert!(model.consume_switch_draft_restore(&mut textarea));
    assert_eq!(textarea.text(), "");
    model.apply(&reset_event("s1", true));
    assert!(model.consume_switch_draft_restore(&mut textarea));
    assert_eq!(textarea.text(), "新草稿", "latest non-empty capture wins");
}

#[test]
fn repeated_switch_and_replay_restore_only_the_active_last_fifty_deliveries() {
    let shared = SharedState::new();
    let mut editor = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&chat_start("left"));
    for round in 0..12 {
        let (active, stale) = if round % 2 == 0 {
            ("right", "left")
        } else {
            ("left", "right")
        };
        model.apply(&reset_event(active, true));
        assert!(model.consume_switch_draft_restore(&mut editor));
        assert!(!model.history_browsing());
        assert!(model.prompt_history().is_empty());
        let stamp = format!("{active}-{round}");
        let prompt = |i| format!("{stamp} 第{i}次 🪴");
        let mut log = Vec::new();
        for i in 0..80 {
            let seq = 4 * i + 1;
            let mut mixed = delivered(seq, active, "");
            mixed.payload = json!({"raw":{"source":{"kind":"user"},"content":[
                {"type":"text","text":format!("  {stamp} ")},
                {"type":"image","text":"discard"},
                {"type":"text","text":format!("第{i}次 🪴  ")}
            ]}});
            let mut other = delivered(seq + 2, active, "not human");
            other.payload["source"]["kind"] = json!("system");

            log.extend([
                mixed,
                delivered(seq + 1, active, &prompt(i)),
                other,
                delivered(seq + 3, active, "   "),
            ]);
        }
        for event in &log {
            model.apply(&delivered(10000 + event.seq, stale, "late delivery"));
            model.apply(event);
        }
        let expected: Vec<_> = (30..80).map(prompt).collect();
        assert_eq!(model.prompt_history(), expected);
        let mut prefix = TimelineModel::new();
        prefix.apply(&chat_start(active));
        // Four events add one prompt, so the 50-prompt history first evicts at event 201.
        // Cuts 195..=206 cover every event kind on both sides of that boundary.
        let cut = 195 + round;
        for event in &log[..cut] {
            prefix.apply(event);
        }
        model.apply(&reset_event(active, false));
        model.restore_pure_history(prefix.take_pure_history());
        model.apply_history_delta(&log, log[cut - 1].seq);
        assert_eq!(model.prompt_history(), expected);
        model.apply(&reset_event(active, false));
        assert!(model.prompt_history().is_empty());
        for event in &log[..20] {
            model.apply(event);
        }
        assert_eq!(
            model.prompt_history(),
            (0..5).map(prompt).collect::<Vec<_>>()
        );
        handle_key(&key(KeyCode::Up), &shared, &mut editor, &mut model);
        assert_eq!(editor.text(), prompt(4));
        assert!(model.history_browsing());
    }
}
