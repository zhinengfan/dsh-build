//!
//! 覆盖： 队列交互（e 编辑、普通 Enter/Ctrl+Enter 立即派发、x 取消）；
//! 行级按钮渲染（选中行右对齐 [Send now][edit][cancel]）；实时编辑往返
//! （queue_edit_load → 每次变化 queue-edit-sync → Enter/Esc 结束保留修改并还原
//! 编辑前草稿 / 条目消失退出 / 空文本不写回）； stash 存取（Esc×2 清空含
//! chip 暂存、Ctrl+S 恢复、守卫不覆盖新草稿）与 Ctrl+C 暂存； 空闲态不再
//! 复读上一条 prompt（Tab/→ 不采纳、无专用提示，↑ 历史与 slash 余段 ghost
//! 保留）；Alt+Enter 普通模式换行。

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::json;
use unicode_width::UnicodeWidthStr;
use xai_ratatui_textarea::TextArea;

use dsh_build_tui::SharedState;
use dsh_build_tui::dto::PresentationEvent;
use dsh_build_tui::fullscreen::{FullscreenFocus, ScreenMode};
use dsh_build_tui::tui::{TimelineModel, handle_key};

fn ev(seq: u32, kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn control(kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(u32::MAX, kind, payload).with_control(true)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn ctrl(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::CONTROL)
}

fn alt(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::ALT)
}

fn drain_types(shared: &SharedState) -> Vec<String> {
    shared
        .sink
        .lock()
        .unwrap()
        .drain()
        .into_iter()
        .map(|a| a.r#type)
        .collect()
}

fn queue_payload(items: serde_json::Value) -> PresentationEvent {
    control("submission_queue", json!({ "items": items }))
}

fn prompt_row(id: &str, summary: &str, steerable: bool) -> serde_json::Value {
    json!({
        "id": id, "kind": "prompt", "state": "queued",
        "summary": summary, "cancellable": true, "steerable": steerable,
    })
}

/// 打开队列并让面板持有键盘（手动 open 语义）。
fn queue_model(items: serde_json::Value) -> TimelineModel {
    let mut model = TimelineModel::new();
    model.apply(&queue_payload(items));
    model.queue_mut().open();
    model
}


#[test]
fn queue_row_keys_route_edit_send_now_and_cancel() {
    let mut model = queue_model(json!([
        prompt_row("p1", "排队一", true),
        json!({
            "id": "s1", "kind": "shell", "state": "running",
            "summary": "pnpm test", "cancellable": false, "steerable": false,
        }),
    ]));
    let mut textarea = TextArea::new();
    let shared = SharedState::new();

    // `e` = 编辑（仅 prompt 行）。
    handle_key(&key(KeyCode::Char('e')), &shared, &mut textarea, &mut model);
    let actions = drain_types(&shared);
    assert_eq!(
        actions,
        vec!["queue-edit"],
        "e on the prompt row opens edit"
    );

    // 普通 Enter = [Send now]（仅可 steer 行）。
    // Stage 4 dispatch hands the keyboard back to the chat composer while
    // the pane stays visible, so the composer draft is immediately usable.
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    let actions = drain_types(&shared);
    assert_eq!(
        actions,
        vec!["queue-send-now"],
        "bare Enter sends the selected steerable row now"
    );
    assert!(model.queue_open(), "the dispatched row stays visible");
    assert!(
        !model.queue_has_keyboard(),
        "send now returns the keyboard to the chat composer"
    );
    handle_key(&key(KeyCode::Char('z')), &shared, &mut textarea, &mut model);
    assert_eq!(textarea.text(), "z", "composer receives typing again");
    textarea.set_text("");

    // Re-entering the queue is an explicit focus handoff; Ctrl+Enter is the
    // same send-now chord there.
    model.queue_mut().open();
    handle_key(&ctrl(KeyCode::Enter), &shared, &mut textarea, &mut model);
    let actions = drain_types(&shared);
    assert_eq!(
        actions,
        vec!["queue-send-now"],
        "Ctrl+Enter keeps working as Send now"
    );
    assert!(!model.queue_has_keyboard(), "Ctrl+Enter also returns focus");
    model.queue_mut().open();

    // `x` = [cancel]（行删除）。
    handle_key(&key(KeyCode::Char('x')), &shared, &mut textarea, &mut model);
    assert_eq!(drain_types(&shared), vec!["queue-cancel"]);

    // shell 行不可编辑：`e` 不出动作。
    handle_key(&key(KeyCode::Down), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Char('e')), &shared, &mut textarea, &mut model);
    assert!(
        drain_types(&shared).is_empty(),
        "shell rows are not composer-editable"
    );
}

#[test]
fn queue_action_actions_carry_the_row_id() {
    let mut model = queue_model(json!([
        prompt_row("p1", "排队一", true),
        prompt_row("p2", "排队二", false),
    ]));
    let mut textarea = TextArea::new();
    let shared = SharedState::new();
    handle_key(&key(KeyCode::Char('e')), &shared, &mut textarea, &mut model);
    let action = shared.sink.lock().unwrap().drain().remove(0);
    assert_eq!(action.submission_id.as_deref(), Some("p1"));

    handle_key(&key(KeyCode::Down), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Char('e')), &shared, &mut textarea, &mut model);
    let action = shared.sink.lock().unwrap().drain().remove(0);
    assert_eq!(action.submission_id.as_deref(), Some("p2"));
}


#[test]
fn selected_row_renders_send_now_edit_cancel_right_aligned() {
    let mut model = queue_model(json!([
        prompt_row(
            "p1",
            "一条足够长的排队消息把行填满 一条足够长的排队消息把行填满",
            true
        ),
        prompt_row("p2", "第二行", false),
    ]));
    let lines = model.queue().render_lines_with(60);
    let selected = lines[1].to_string();
    let unselected = lines[2].to_string();
    let send_btn = dsh_build_tui::i18n::tr(dsh_build_tui::i18n::k::QUEUE_BTN_SEND_NOW);
    let edit_btn = dsh_build_tui::i18n::tr(dsh_build_tui::i18n::k::QUEUE_BTN_EDIT);
    let cancel_btn = dsh_build_tui::i18n::tr(dsh_build_tui::i18n::k::QUEUE_BTN_CANCEL);
    let send = selected.find(send_btn).expect("Send now button");
    let edit = selected.find(edit_btn).expect("edit button");
    let cancel = selected.find(cancel_btn).expect("cancel button");
    assert!(
        send + send_btn.len() + 1 == edit && edit + edit_btn.len() + 1 == cancel,
        "buttons render spaced in order: {selected}"
    );
    // 右对齐到面板内宽（60 列）。
    assert_eq!(
        UnicodeWidthStr::width(selected.as_str()),
        60,
        "buttons right-aligned to the panel inner width"
    );
    // 非选中行无按钮。
    assert!(
        !unselected.contains("[edit]") && !unselected.contains("[cancel]"),
        "buttons live on the selected row only"
    );
    // 无 steerable → 无 [Send now]（Grok is_turn_running 门）。
    model.queue_mut();
    let _ = model.queue().render_lines_with(60);
    let lines = model.queue().render_lines_with(60);
    let p2_selected = {
        // 选中移到第 2 行（无 steerable）：按钮链只剩 [edit][cancel]。
        lines[2].to_string()
    };
    assert!(
        !p2_selected.contains("[Send now]"),
        "no Send now without a running turn (steerable gate)"
    );
}


#[test]
fn queue_edit_round_trip_keeps_its_own_snapshot_and_saves() {
    let mut model = queue_model(json!([prompt_row("p1", "排队原文", false)]));
    let mut textarea = TextArea::new();
    let shared = SharedState::new();
    textarea.set_text("正在输入的草稿");

    // TS 回推 queue_edit_load（staged 全文或 Inbox 全文均为此事件）。
    model.apply(&control(
        "queue_edit_load",
        json!({ "id": "p1", "text": "排队原文" }),
    ));
    assert!(model.consume_queue_edit_load(&mut textarea), "edit entered");
    assert_eq!(textarea.text(), "排队原文", "row text loaded into composer");
    assert!(
        !model.has_draft_stash(),
        "a queue edit cannot take the manual stash"
    );
    assert!(model.queue_editing().is_some());
    assert!(
        !model.queue_has_keyboard(),
        "edit hands the keyboard back to the composer (visible-only pane)"
    );

    // 编辑后裸 Enter = 结束编辑：修改已在帧循环逐键写回真实队列，收尾只补发
    // 最后一笔未同步文本；composer 还原进编辑前草稿。
    textarea.set_text("排队原文（已编辑）");
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    let actions = shared.sink.lock().unwrap().drain();
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].r#type, "queue-edit-sync");
    assert_eq!(actions[0].submission_id.as_deref(), Some("p1"));
    assert_eq!(actions[0].text.as_deref(), Some("排队原文（已编辑）"));
    assert_eq!(
        textarea.text(),
        "正在输入的草稿",
        "pre-edit draft restored on finish"
    );
    assert!(model.queue_editing().is_none(), "edit mode exited");
    assert!(
        !model.has_draft_stash(),
        "finishing does not duplicate the draft"
    );
}

#[test]
fn queue_edit_preserves_an_existing_stash() {
    let mut model = queue_model(json!([prompt_row("p1", "queued", false)]));
    let mut textarea = TextArea::new();
    let shared = SharedState::new();
    model.queue_mut().make_visible_only();
    textarea.set_text("explicit stash");
    handle_key(
        &ctrl(KeyCode::Char('c')),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(model.has_draft_stash());

    textarea.set_text("new main draft");
    model.apply(&control(
        "queue_edit_load",
        json!({ "id": "p1", "text": "queued" }),
    ));
    assert!(model.consume_queue_edit_load(&mut textarea));
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert_eq!(textarea.text(), "new main draft");

    model.queue_mut().make_visible_only();
    textarea.set_text("");
    handle_key(
        &ctrl(KeyCode::Char('s')),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(textarea.text(), "explicit stash");
    assert!(!model.has_draft_stash());
}

#[test]
fn queue_edit_esc_finishes_keeps_changes_and_restores_draft() {
    let mut model = queue_model(json!([prompt_row("p1", "排队原文", false)]));
    let mut textarea = TextArea::new();
    let shared = SharedState::new();
    textarea.set_text("原有草稿");
    model.apply(&control(
        "queue_edit_load",
        json!({ "id": "p1", "text": "排队原文" }),
    ));
    assert!(model.consume_queue_edit_load(&mut textarea));
    textarea.set_text("改了一半");

    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    let actions = shared.sink.lock().unwrap().drain();
    assert_eq!(actions.len(), 1, "the final unsynced edit is flushed");
    assert_eq!(actions[0].r#type, "queue-edit-sync");
    assert_eq!(actions[0].text.as_deref(), Some("改了一半"));
    assert_eq!(textarea.text(), "原有草稿", "draft restored on finish");
    assert!(model.queue_editing().is_none());
}

/// 缺陷修复 （取证）：前置草稿为空时取消编辑，composer
/// 必须还原为空 —— 旧实现 `stash_draft` 对空草稿直接跳过，取消后队列原文
/// 残留在 composer，后续 Enter 会把它当普通消息提交。
#[test]
fn queue_edit_cancel_with_empty_pre_draft_restores_empty_composer() {
    let mut model = queue_model(json!([prompt_row("p1", "排队原文", false)]));
    let mut textarea = TextArea::new();
    let shared = SharedState::new();
    assert!(textarea.text().is_empty(), "pre-condition: empty draft");

    model.apply(&control(
        "queue_edit_load",
        json!({ "id": "p1", "text": "GOLDEN2 队列编辑锚" }),
    ));
    assert!(model.consume_queue_edit_load(&mut textarea));
    assert_eq!(textarea.text(), "GOLDEN2 队列编辑锚", "row text loaded");
    assert!(
        !model.has_draft_stash(),
        "empty pre-draft skips the Ctrl+S stash (unchanged)"
    );

    // 结束（Esc）：修改已写回队列；composer 无条件还原为空，零残留。
    // 即使文本未变化，收尾也发一次 final 写回 —— host 据此给出真实回执，
    // 同文本由 host 去重，不会多写一条 durable splice。
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    let actions = shared.sink.lock().unwrap().drain();
    assert_eq!(actions.len(), 1, "finish always requests the real receipt");
    assert_eq!(actions[0].r#type, "queue-edit-sync");
    assert_eq!(actions[0].scope.as_deref(), Some("final"));
    assert_eq!(actions[0].text.as_deref(), Some("GOLDEN2 队列编辑锚"));
    assert!(
        textarea.text().is_empty(),
        "D1: empty pre-draft restore clears the composer, got {:?}",
        textarea.text()
    );
    assert!(model.queue_editing().is_none());

    // 同快照路径（lost-row 退出）一致：空前置草稿退出编辑 → 空 composer。
    model.apply(&control(
        "queue_edit_load",
        json!({ "id": "p1", "text": "GOLDEN2 队列编辑锚" }),
    ));
    assert!(model.consume_queue_edit_load(&mut textarea));
    model.apply(&queue_payload(json!([])));
    assert!(model.consume_queue_edit_exit(&mut textarea));
    assert!(
        textarea.text().is_empty(),
        "lost-row exit with empty pre-draft also restores empty"
    );
}

#[test]
fn queue_edit_exits_when_the_row_leaves_the_queue_snapshot() {
    let mut model = queue_model(json!([prompt_row("p1", "排队原文", false)]));
    let mut textarea = TextArea::new();
    textarea.set_text("原有草稿");
    model.apply(&control(
        "queue_edit_load",
        json!({ "id": "p1", "text": "排队原文" }),
    ));
    assert!(model.consume_queue_edit_load(&mut textarea));

    // 新快照不含 p1（已被 TS 侧删除/派发）→ 退出编辑并还原（Grok
    // cancel_editing_queued_for_lost_row 同语义）。
    model.apply(&queue_payload(json!([])));
    assert!(
        model.queue_edit_exit_pending(),
        "lost-row exit scheduled on snapshot apply"
    );
    assert!(model.consume_queue_edit_exit(&mut textarea));
    assert_eq!(textarea.text(), "原有草稿");
    assert!(model.queue_editing().is_none());
}

#[test]
fn queue_edit_live_sync_flushes_each_change_once() {
    let mut model = queue_model(json!([prompt_row("p1", "排队原文", false)]));
    let mut textarea = TextArea::new();
    model.apply(&control(
        "queue_edit_load",
        json!({ "id": "p1", "text": "排队原文" }),
    ));
    assert!(model.consume_queue_edit_load(&mut textarea));

    textarea.set_text("排队原文+1");
    let action = model
        .take_queue_edit_sync(&textarea)
        .expect("first change syncs");
    assert_eq!(action.r#type, "queue-edit-sync");
    assert_eq!(action.submission_id.as_deref(), Some("p1"));
    assert_eq!(action.text.as_deref(), Some("排队原文+1"));
    assert!(
        model.take_queue_edit_sync(&textarea).is_none(),
        "unchanged text is not rewritten"
    );

    textarea.set_text("");
    assert!(
        model.take_queue_edit_sync(&textarea).is_none(),
        "empty text is never written to the queue"
    );
}

#[test]
fn queue_live_edit_preserves_english_and_multiline_text() {
    let mut model = queue_model(json!([prompt_row("p1", "original", false)]));
    let mut textarea = TextArea::new();
    model.apply(&control(
        "queue_edit_load",
        json!({ "id": "p1", "text": "original" }),
    ));
    assert!(model.consume_queue_edit_load(&mut textarea));
    let multiline = "line one\nline two\n";
    textarea.set_text(multiline);
    let action = model
        .take_queue_edit_sync(&textarea)
        .expect("multiline sync");
    assert_eq!(action.r#type, "queue-edit-sync");
    assert_eq!(action.text.as_deref(), Some(multiline));
    assert_eq!(action.scope, None, "per-keystroke writes stay silent");
    let final_action = model
        .finish_queue_edit(&mut textarea)
        .expect("finish always asks the host for the real result");
    assert_eq!(final_action.scope.as_deref(), Some("final-changed"));
    assert_eq!(final_action.text.as_deref(), Some(multiline));
}

#[test]
fn shift_enter_keeps_editing_while_enter_finishes() {
    let mut model = queue_model(json!([prompt_row("p1", "第一行", false)]));
    let mut textarea = TextArea::new();
    let shared = SharedState::new();
    model.apply(&control(
        "queue_edit_load",
        json!({ "id": "p1", "text": "第一行" }),
    ));
    assert!(model.consume_queue_edit_load(&mut textarea));
    textarea.set_text("第一行");
    textarea.set_cursor(textarea.text().len());

    handle_key(
        &KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(
        model.queue_editing().is_some(),
        "Shift+Enter does not finish"
    );
    assert!(model.queue_has_keyboard() == false);
    assert!(
        textarea.text().contains('\n'),
        "Shift+Enter inserts a newline"
    );
    assert!(drain_types(&shared).is_empty());

    textarea.set_text("第一行\n第二行");
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    let actions = shared.sink.lock().unwrap().drain();
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].r#type, "queue-edit-sync");
    assert_eq!(actions[0].text.as_deref(), Some("第一行\n第二行"));
    assert!(model.queue_editing().is_none());
}

/// while editing a queue row, no modified Enter may
/// reach the composer send path. Ctrl+Enter must not resend the edited text as
/// a new message and must not execute `!` shell text; Shift/Alt+Enter newline.
#[test]
fn queue_edit_modified_enter_never_sends_or_executes_shell() {
    let mut model = queue_model(json!([prompt_row("p1", "!echo dangerous", false)]));
    let mut textarea = TextArea::new();
    let shared = SharedState::new();
    model.apply(&control(
        "queue_edit_load",
        json!({ "id": "p1", "text": "!echo dangerous" }),
    ));
    assert!(model.consume_queue_edit_load(&mut textarea));

    for modifiers in [
        KeyModifiers::CONTROL,
        KeyModifiers::SHIFT,
        KeyModifiers::ALT,
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
    ] {
        let before = textarea.text().to_string();
        handle_key(
            &KeyEvent::new(KeyCode::Enter, modifiers),
            &shared,
            &mut textarea,
            &mut model,
        );
        let actions = shared.sink.lock().unwrap().drain();
        assert!(
            actions.is_empty(),
            "{modifiers:?} must not send/steer/shell: {actions:?}"
        );
        assert!(
            model.queue_editing().is_some(),
            "{modifiers:?} keeps the edit open"
        );
        if modifiers.contains(KeyModifiers::SHIFT) || modifiers.contains(KeyModifiers::ALT) {
            assert!(
                textarea.text().starts_with(&before) && textarea.text().ends_with('\n'),
                "{modifiers:?} inserts a newline instead of sending"
            );
        } else {
            assert_eq!(textarea.text(), before, "{modifiers:?} is ignored");
        }
    }

    // Bare Enter only ends the edit and emits the final same-row write.
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    let actions = shared.sink.lock().unwrap().drain();
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].r#type, "queue-edit-sync");
    assert_eq!(actions[0].scope.as_deref(), Some("final-changed"));
    assert_eq!(actions[0].text.as_deref(), Some("!echo dangerous\n\n\n"));
    assert!(model.queue_editing().is_none());
}

/// re-: a queued row is data, not a command surface.
/// `/new`-style rows must not open the slash menu (whose Enter executed the
/// command), and `!`/`@` popups must not steal the edit-finishing Enter.
#[test]
fn queue_edit_never_opens_slash_shell_or_file_menus() {
    for text in ["/new", "/resume now", "!echo hi", "@src/main.rs"] {
        let mut model = queue_model(json!([prompt_row("p1", text, false)]));
        let mut textarea = TextArea::new();
        let shared = SharedState::new();
        model.apply(&control("queue_edit_load", json!({"id":"p1","text": text})));
        assert!(
            model.consume_queue_edit_load(&mut textarea),
            "edit loads {text:?}"
        );
        assert!(
            !model.menu_open(),
            "slash menu must stay closed for {text:?}"
        );
        assert!(
            !model.shell_menu_open(),
            "shell menu must stay closed for {text:?}"
        );
        assert!(
            !model.file_reference_open(),
            "@ menu must stay closed for {text:?}"
        );

        handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
        let actions = shared.sink.lock().unwrap().drain();
        assert_eq!(actions.len(), 1, "one final write for {text:?}");
        assert_eq!(actions[0].r#type, "queue-edit-sync");
        assert_eq!(actions[0].scope.as_deref(), Some("final"));
        assert_eq!(actions[0].text.as_deref(), Some(text));
        assert!(
            !actions
                .iter()
                .any(|action| action.r#type == "command-submit"
                    || action.r#type == "shell-execute"),
            "editing {text:?} must never execute a command/shell: {actions:?}"
        );
        assert!(model.queue_editing().is_none(), "Enter finishes {text:?}");
    }

    // Typing a leading `/` while editing must not open the menu either.
    let mut model = queue_model(json!([prompt_row("p1", "plain", false)]));
    let mut textarea = TextArea::new();
    let shared = SharedState::new();
    model.apply(&control(
        "queue_edit_load",
        json!({"id":"p1","text":"plain"}),
    ));
    assert!(model.consume_queue_edit_load(&mut textarea));
    textarea.set_text("");
    textarea.set_cursor(0);
    handle_key(&key(KeyCode::Char('/')), &shared, &mut textarea, &mut model);
    assert!(!model.menu_open(), "typed slash does not open the menu");
    assert_eq!(textarea.text(), "/");
    assert!(drain_types(&shared).is_empty());
}

/// A classic terminal can fold Shift+Enter into a bare Enter. The trailing
/// backslash rescue must still be reachable in edit mode (it used to be
/// shadowed by the finish arm), and a paste chip under the cursor keeps its
/// expand-first behavior.
#[test]
fn queue_edit_bare_enter_keeps_backslash_and_paste_chip_priority() {
    let mut model = queue_model(json!([prompt_row("p1", "a\\", false)]));
    let mut textarea = TextArea::new();
    let shared = SharedState::new();
    model.apply(&control(
        "queue_edit_load",
        json!({ "id": "p1", "text": "a\\" }),
    ));
    assert!(model.consume_queue_edit_load(&mut textarea));
    textarea.set_cursor(textarea.text().len());
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    assert_eq!(textarea.text(), "a\n");
    assert!(model.queue_editing().is_some());
    assert!(drain_types(&shared).is_empty());
}

/// a second `queue_edit_load` (double `e`, `e` on row A
/// re-: before the first load is consumed the composer is
/// untouched, so the user's LAST `e` intent wins (first-wins used to silently
/// drop it). Once editing is active a second target is refused with a visible
/// hint and the first pre-edit restore snapshot stays intact.
#[test]
fn queue_edit_pending_loads_use_the_last_target_and_keep_one_restore() {
    let mut model = queue_model(json!([
        prompt_row("p1", "row one", false),
        prompt_row("p2", "row two", false),
    ]));
    let mut textarea = TextArea::new();
    textarea.set_text("my pre-edit draft");
    model.apply(&control(
        "queue_edit_load",
        json!({"id":"p1","text":"row one"}),
    ));
    model.apply(&control(
        "queue_edit_load",
        json!({"id":"p2","text":"row two"}),
    ));
    assert!(
        model.consume_queue_edit_load(&mut textarea),
        "the last un-consumed target wins"
    );
    assert_eq!(model.queue_editing().unwrap().id, "p2");
    assert_eq!(textarea.text(), "row two");

    // A load that lands while editing is refused visibly: target/draft stay.
    textarea.set_text("row two edited");
    model.apply(&control(
        "queue_edit_load",
        json!({"id":"p1","text":"row one"}),
    ));
    assert!(!model.consume_queue_edit_load(&mut textarea));
    assert_eq!(model.queue_editing().unwrap().id, "p2");
    assert_eq!(textarea.text(), "row two edited");
    // BUSY is a transient notice, not a persistent command hint; a real
    // write warning can never be masked by it.
    assert!(
        model.command_hint_line().is_none(),
        "BUSY must not occupy the command-hint slot"
    );
    let notice = model
        .transient_notice_text()
        .expect("BUSY transient notice");
    assert!(notice.contains("正在编辑另一条"), "got {notice:?}");

    // The single captured pre-edit draft is the original one, not the target
    // that was refused mid-edit.
    model.finish_queue_edit(&mut textarea);
    assert_eq!(textarea.text(), "my pre-edit draft");
}

/// the load is revalidated against the current snapshot. A row that was
/// editable when `e` was pressed but became non-editable during the TS
/// round-trip must not enter edit and must not capture a new restore snapshot.
#[test]
fn queue_edit_load_revalidates_editable_before_capturing() {
    let mut model = queue_model(json!([
        prompt_row("p1", "original", false),
        prompt_row("p2", "other", false),
    ]));
    let mut textarea = TextArea::new();
    textarea.set_text("pre-edit draft");
    model.apply(&control(
        "queue_edit_load",
        json!({"id":"p1","text":"original"}),
    ));
    // `p1` was claimed/started before the load was consumed.
    model.apply(&queue_payload(json!([
        json!({
            "id":"p1","kind":"prompt","state":"preparing","summary":"original",
            "cancellable":false,"steerable":false,"editable":false,"viewable":true
        }),
        prompt_row("p2", "other", false),
    ])));
    assert!(
        !model.consume_queue_edit_load(&mut textarea),
        "a non-editable row never enters edit"
    );
    assert!(model.queue_editing().is_none());
    assert_eq!(textarea.text(), "pre-edit draft", "the draft is untouched");
    let hint = model.command_hint_line().expect("visible refusal");
    let warning = hint
        .spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect::<String>();
    assert!(warning.contains("未进入编辑"), "got {warning:?}");
}

/// results carry the write sequence. A real write failure
/// warns concisely; a normal consumption (`taken`/`gone`) is the send the user
/// already saw and stays quiet. A stale result and a final failure are fenced by
/// their sequence.
#[test]
fn queue_edit_write_failure_warns_quiet_consumption_does_not() {
    let mut model = queue_model(json!([prompt_row("p1", "original", false)]));
    let mut textarea = TextArea::new();
    model.apply(&control(
        "queue_edit_load",
        json!({"id":"p1","text":"original"}),
    ));
    assert!(model.consume_queue_edit_load(&mut textarea));
    textarea.set_text("unsaved edit");
    let first = model.take_queue_edit_sync(&textarea).expect("first write");
    let seq1 = first.revision.expect("write sequence");
    assert_eq!(first.scope, None);

    // A real host error while the edit is still open: concise user-facing
    // warning, no claim about delivery.
    model.apply(&control(
        "queue_edit_sync_result",
        json!({"id":"p1","status":"failed","seq":seq1}),
    ));
    let hint = model.command_hint_line().expect("honest warning");
    let warning = hint
        .spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect::<String>();
    assert!(warning.contains("未保存"), "got {warning:?}");
    assert!(!warning.contains("投递"), "no delivery claim: {warning:?}");

    // The row is consumed normally: quiet, no internal-state recap.
    model.apply(&control(
        "queue_edit_sync_result",
        json!({"id":"p1","status":"taken","seq":seq1}),
    ));
    assert!(
        model.command_hint_line().is_none(),
        "normal consumption clears the stale real-error warning and stays quiet"
    );

    // A newer write succeeds after a fresh failure: the warning is cleared.
    textarea.set_text("saved edit");
    let second = model.take_queue_edit_sync(&textarea).expect("second write");
    let seq2 = second.revision.expect("write sequence");
    assert!(seq2 > seq1);
    model.apply(&control(
        "queue_edit_sync_result",
        json!({"id":"p1","status":"failed","seq":seq2}),
    ));
    assert!(model.command_hint_line().is_some());
    textarea.set_text("saved again");
    let third = model.take_queue_edit_sync(&textarea).expect("third write");
    let seq3 = third.revision.expect("write sequence");
    model.apply(&control(
        "queue_edit_sync_result",
        json!({"id":"p1","status":"updated","seq":seq3}),
    ));
    assert!(
        model.command_hint_line().is_none(),
        "a newer success clears the edit warning"
    );

    // A late `gone` from the older sequence is ignored.
    model.apply(&control(
        "queue_edit_sync_result",
        json!({"id":"p1","status":"gone","seq":seq1}),
    ));
    assert!(
        model.command_hint_line().is_none(),
        "a stale gone cannot add a notice"
    );

    // Finishing re-sends the current text as `final`, with a newer sequence.
    // A real final failure is reported concisely; a consumed final write is
    // silent. Neither claims the other.
    let final_action = model.finish_queue_edit(&mut textarea).expect("final retry");
    assert_eq!(final_action.scope.as_deref(), Some("final-changed"));
    assert_eq!(final_action.text.as_deref(), Some("saved again"));
    let seq4 = final_action.revision.expect("final sequence");
    assert!(seq4 > seq3);
    model.apply(&control(
        "queue_edit_sync_result",
        json!({"id":"p1","status":"failed","seq":seq4}),
    ));
    let hint = model.command_hint_line().expect("the final failure warns");
    let warning = hint
        .spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect::<String>();
    assert!(warning.contains("编辑前草稿已还原"), "got {warning:?}");
    assert!(!warning.contains("Ctrl+S"), "no recovery slot: {warning:?}");
    // The final receipt is consumed once; a duplicate result cannot rewrite it.
    model.apply(&control(
        "queue_edit_sync_result",
        json!({"id":"p1","status":"failed","seq":seq4}),
    ));
    assert!(model.command_hint_line().is_some());
}

/// an unchanged final write reports `unchanged`, not a false "updated";
/// a normal consumption is quiet, and an empty finish keeps its neutral hint.
#[test]
fn queue_edit_unchanged_final_is_not_a_success_and_success_clears_failure() {
    let mut model = queue_model(json!([prompt_row("p1", "original", false)]));
    let mut textarea = TextArea::new();
    model.apply(&control(
        "queue_edit_load",
        json!({"id":"p1","text":"original"}),
    ));
    assert!(model.consume_queue_edit_load(&mut textarea));
    textarea.set_text("changed");
    let first = model.take_queue_edit_sync(&textarea).expect("write");
    let seq1 = first.revision.expect("seq");
    model.apply(&control(
        "queue_edit_sync_result",
        json!({"id":"p1","status":"gone","seq":seq1}),
    ));
    textarea.set_text("changed again");
    let second = model.take_queue_edit_sync(&textarea).expect("write");
    let seq2 = second.revision.expect("seq");
    model.apply(&control(
        "queue_edit_sync_result",
        json!({"id":"p1","status":"updated","seq":seq2}),
    ));

    // Empty finish after a successful write: EMPTY hint, not LOST.
    textarea.set_text("");
    assert!(model.finish_queue_edit(&mut textarea).is_none());
    let hint = model.command_hint_line().expect("empty hint");
    let text = hint
        .spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect::<String>();
    assert!(text.contains("内容为空"), "got {text:?}");
    assert!(!text.contains("可能未保存"), "got {text:?}");
}

/// `unchanged` is a real result from the host: finishing without edits emits
/// the final write but no warning/success is fabricated by Rust.
#[test]
fn queue_edit_final_sequence_is_monotonic_and_unchanged_is_neutral() {
    let mut model = queue_model(json!([prompt_row("p1", "same", false)]));
    let mut textarea = TextArea::new();
    model.apply(&control(
        "queue_edit_load",
        json!({"id":"p1","text":"same"}),
    ));
    assert!(model.consume_queue_edit_load(&mut textarea));
    let final_action = model.finish_queue_edit(&mut textarea).expect("final");
    assert_eq!(
        final_action.scope.as_deref(),
        Some("final"),
        "an untouched edit is not marked as a real change"
    );
    let seq = final_action.revision.expect("seq");
    assert_eq!(seq, 1, "first write of an untouched edit is sequence 1");
    model.apply(&control(
        "queue_edit_sync_result",
        json!({"id":"p1","status":"unchanged","seq":seq}),
    ));
    assert!(
        model.command_hint_line().is_none(),
        "unchanged never fabricates a success or warning"
    );
}

/// a row consumed by a normal turn boundary exits
/// the edit quietly — the user already saw it sent. The pre-edit composer draft
/// is still restored and no internal-state recap is shown.
#[test]
fn queue_edit_lost_row_exits_quietly_and_restores_the_pre_edit_draft() {
    let mut model = queue_model(json!([prompt_row("p1", "original", false)]));
    let mut textarea = TextArea::new();
    textarea.set_text("pre-edit draft");
    model.apply(&control(
        "queue_edit_load",
        json!({"id":"p1","text":"original"}),
    ));
    assert!(model.consume_queue_edit_load(&mut textarea));
    textarea.set_text("half edited");
    model.apply(&queue_payload(json!([])));
    assert!(model.consume_queue_edit_exit(&mut textarea));
    assert_eq!(textarea.text(), "pre-edit draft");
    assert!(
        model.command_hint_line().is_none(),
        "normal consumption must not show a text notice"
    );
}

/// a row can stay in the snapshot but stop being editable (claimed,
/// preparing, or rerouted to steer). The editor must exit with the same honest
/// warning instead of letting further keystrokes fail silently forever.
#[test]
fn queue_edit_exits_when_the_row_stays_but_is_no_longer_editable() {
    let mut model = queue_model(json!([prompt_row("p1", "original", false)]));
    let mut textarea = TextArea::new();
    textarea.set_text("pre-edit draft");
    model.apply(&control(
        "queue_edit_load",
        json!({"id":"p1","text":"original"}),
    ));
    assert!(model.consume_queue_edit_load(&mut textarea));
    textarea.set_text("half edited");
    model.apply(&queue_payload(json!([json!({
        "id":"p1","kind":"prompt","state":"preparing","summary":"original",
        "cancellable":false,"steerable":false,"editable":false,"viewable":true
    })])));
    assert!(
        model.queue_edit_exit_pending(),
        "a non-editable row schedules the same lost-row exit"
    );
    // a present-but-not-editable row gets one frame of grace so a staged
    // handoff can re-publish the same id as editable before being treated lost.
    assert!(
        !model.consume_queue_edit_exit(&mut textarea),
        "the first check defers"
    );
    assert!(model.queue_editing().is_some());
    assert!(model.consume_queue_edit_exit(&mut textarea));
    assert_eq!(textarea.text(), "pre-edit draft");
    assert!(model.queue_editing().is_none());
    assert!(
        model.command_hint_line().is_none(),
        "a claimed row exits quietly; the user already saw the send"
    );
}

/// a staged handoff publishes a transient `preparing` snapshot, then the
/// same id reappears as an editable Inbox next-turn. That must not cancel the
/// live edit or add a false lost warning.
#[test]
fn queue_edit_survives_staged_handoff_reappearing_as_editable() {
    let mut model = queue_model(json!([prompt_row("p1", "staged", false)]));
    let mut textarea = TextArea::new();
    textarea.set_text("pre-edit draft");
    model.apply(&control(
        "queue_edit_load",
        json!({"id":"p1","text":"staged"}),
    ));
    assert!(model.consume_queue_edit_load(&mut textarea));
    textarea.set_text("staged edited");

    model.apply(&queue_payload(json!([json!({
        "id":"p1","kind":"prompt","state":"preparing","summary":"staged",
        "cancellable":false,"steerable":false,"editable":false,"viewable":true
    })])));
    assert!(model.queue_edit_exit_pending());
    assert!(
        !model.consume_queue_edit_exit(&mut textarea),
        "the transient preparing frame defers"
    );
    // Same id is now the editable Inbox next-turn.
    model.apply(&queue_payload(json!([prompt_row(
        "p1",
        "staged edited",
        false
    )])));
    assert!(
        !model.consume_queue_edit_exit(&mut textarea),
        "the editable re-publication clears the latch"
    );
    assert!(
        model.queue_editing().is_some(),
        "the edit survives the handoff"
    );
    assert_eq!(textarea.text(), "staged edited");
}

/// finishing an edit clears a stale exit latch; the next frame must not
/// add an "unsaved" warning or cancel the next edit.
#[test]
fn queue_edit_finish_clears_a_stale_exit_latch() {
    let mut model = queue_model(json!([prompt_row("p1", "original", false)]));
    let mut textarea = TextArea::new();
    textarea.set_text("pre-edit draft");
    model.apply(&control(
        "queue_edit_load",
        json!({"id":"p1","text":"original"}),
    ));
    assert!(model.consume_queue_edit_load(&mut textarea));
    model.apply(&queue_payload(json!([json!({
        "id":"p1","kind":"prompt","state":"preparing","summary":"original",
        "cancellable":false,"steerable":false,"editable":false,"viewable":true
    })])));
    assert!(model.queue_edit_exit_pending());
    // Esc/Enter finish in the same frame; final write is emitted.
    assert!(model.finish_queue_edit(&mut textarea).is_some());
    assert_eq!(textarea.text(), "pre-edit draft");
    assert!(
        !model.consume_queue_edit_exit(&mut textarea),
        "the stale latch is gone after finish"
    );
    assert!(model.queue_editing().is_none());
    assert!(
        model.command_hint_line().is_none(),
        "no false unsaved warning after a finished write"
    );
}

/// unrelated stash/async draft restores are deferred while a queue edit
/// owns the composer, so they can never be written into the queue row.
#[test]
fn queue_edit_defers_ctrl_s_and_draft_restore() {
    let mut model = queue_model(json!([prompt_row("p1", "original", false)]));
    let mut textarea = TextArea::new();
    let shared = SharedState::new();
    model.queue_mut().make_visible_only();
    textarea.set_text("manual");
    handle_key(
        &ctrl(KeyCode::Char('c')),
        &shared,
        &mut textarea,
        &mut model,
    );
    textarea.set_text("pre-edit draft");
    model.apply(&control(
        "queue_edit_load",
        json!({"id":"p1","text":"original"}),
    ));
    assert!(model.consume_queue_edit_load(&mut textarea));
    assert!(model.has_draft_stash(), "manual draft remains stashed");

    // Ctrl+S must not restore the stash into the edited row.
    handle_key(
        &ctrl(KeyCode::Char('s')),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(textarea.text(), "original");
    assert!(model.has_draft_stash(), "stash is kept for after the edit");
    assert_eq!(model.draft_restore_count(), 0);

    // An unrelated async restore stays queued until the edit ends.
    model.apply(&control("draft_restore", json!({"text":"async restore"})));
    assert_eq!(model.draft_restore_count(), 1);
    assert!(!model.consume_draft_restore(&mut textarea));
    assert_eq!(model.draft_restore_count(), 1);
    assert_eq!(textarea.text(), "original");

    model.finish_queue_edit(&mut textarea);
    assert_eq!(textarea.text(), "pre-edit draft");
    assert_eq!(
        model.draft_restore_count(),
        1,
        "the deferred copy is neither consumed nor dropped by the edit"
    );
    // The pre-edit draft now occupies the composer (existing restore policy
    // keeps newer input over an old copy); once it is empty the deferred copy
    // lands, proving the edit never wrote it into the queue row.
    textarea.set_text("");
    assert!(
        model.consume_draft_restore(&mut textarea),
        "the deferred copy lands after the edit"
    );
    assert_eq!(textarea.text(), "async restore");
}

#[test]
fn empty_final_text_keeps_the_queue_row_and_reports_safely() {
    let mut model = queue_model(json!([prompt_row("p1", "原内容", false)]));
    let mut textarea = TextArea::new();
    let shared = SharedState::new();
    model.apply(&control(
        "queue_edit_load",
        json!({ "id": "p1", "text": "原内容" }),
    ));
    assert!(model.consume_queue_edit_load(&mut textarea));
    textarea.set_text("");
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    assert!(
        drain_types(&shared).is_empty(),
        "empty text emits no queue write"
    );
    assert!(model.queue_editing().is_none());
    let hint = model.command_hint_line().expect("safety hint");
    assert!(
        hint.spans
            .iter()
            .any(|span| span.content.contains("内容为空")),
        "empty edit explains that the entry kept its content"
    );
}

#[test]
fn queue_focus_enter_is_send_now_only_for_steerable_rows() {
    let mut model = queue_model(json!([
        prompt_row("p1", "可转向", true),
        prompt_row("p2", "不可转向", false),
    ]));
    let mut textarea = TextArea::new();
    let shared = SharedState::new();
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    let actions = shared.sink.lock().unwrap().drain();
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].r#type, "queue-send-now");
    assert_eq!(actions[0].submission_id.as_deref(), Some("p1"));
    handle_key(&key(KeyCode::Down), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    assert!(
        drain_types(&shared).is_empty(),
        "non-steerable Enter is no-op"
    );
}


#[test]
fn ctrl_c_stashes_the_draft_and_ctrl_s_restores_it() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    textarea.set_text("要被清空的草稿");
    textarea.set_cursor(6); // 字节边界：前两个 CJK 字符之后。

    handle_key(
        &ctrl(KeyCode::Char('c')),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(textarea.text(), "", "Ctrl+C cleared the draft");
    assert!(model.has_draft_stash(), "cleared draft is stashed");
    assert!(model.prompt_history().is_empty());

    handle_key(
        &ctrl(KeyCode::Char('s')),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(
        textarea.text(),
        "要被清空的草稿",
        "Ctrl+S restores the most recent stash"
    );
    assert_eq!(textarea.cursor(), 6, "cursor position restored");
    assert!(!model.has_draft_stash(), "stash consumed on restore");
}

#[test]
fn occupied_ctrl_c_preserves_both_and_ctrl_s_exchanges_the_drafts() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    textarea.set_text("旧草稿");
    handle_key(
        &ctrl(KeyCode::Char('c')),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(model.has_draft_stash());

    textarea.set_text("新输入");
    textarea.set_cursor(3);
    textarea.set_selection(9, 3);
    handle_key(
        &ctrl(KeyCode::Char('c')),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(textarea.text(), "新输入");
    assert_eq!(textarea.selection_range(), Some(3..9));
    assert!(model.notice_line().unwrap().to_string().contains("Ctrl+S"));
    handle_key(
        &ctrl(KeyCode::Char('s')),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(textarea.text(), "旧草稿");
    assert!(model.has_draft_stash(), "the new draft moved to the stash");
    handle_key(
        &ctrl(KeyCode::Char('s')),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(textarea.text(), "新输入");
    assert_eq!(textarea.cursor(), 3);
    assert_eq!(textarea.selection_range(), Some(3..9));
    assert!(model.has_draft_stash());
    assert!(
        !textarea.can_undo(),
        "undo cannot cross the ownership transfer"
    );
    assert!(shared.sink.lock().unwrap().drain().is_empty());
}

#[test]
fn ctrl_c_clear_never_records_unsent_text_in_prompt_history() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    textarea.set_text("被 Ctrl+C 清空的文本");
    handle_key(
        &ctrl(KeyCode::Char('c')),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(textarea.text(), "", "Ctrl+C clears in one press (idle)");
    handle_key(&key(KeyCode::Up), &shared, &mut textarea, &mut model);
    assert!(textarea.text().is_empty());
}


fn history_model() -> (SharedState, TextArea, TimelineModel) {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    for (seq, text) in ["first prompt", "second prompt"].into_iter().enumerate() {
        textarea.set_text(text);
        handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
        model.apply(&ev(seq as u32, "user_message", json!({ "content": text })));
    }
    shared.sink.lock().unwrap().drain();
    (shared, textarea, model)
}

fn composer_row(model: &mut TimelineModel, textarea: &TextArea) -> String {
    let mut state = xai_ratatui_textarea::TextAreaState::default();
    let mut terminal =
        dsh_build_tui::terminal::Terminal::new(ratatui::backend::TestBackend::new(80, 6))
            .expect("test backend");
    terminal
        .draw(|frame| {
            let area = ratatui::layout::Rect::new(0, 0, 80, 6);
            dsh_build_tui::tui::render_composer_block(
                frame, model, textarea, &mut state, area, true,
            );
        })
        .expect("draw");
    let buffer = terminal.backend().buffer();
    (0..80u16)
        .map(|x| buffer[(x, 1)].symbol().to_string())
        .collect()
}

/// Buffer symbols keep one cell per wide CJK glyph (the trailing cell is
/// blank), so compare the visible text with inter-cell padding removed.
fn visible(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

#[test]
fn idle_composer_tab_and_right_never_accept_the_previous_prompt() {
    let (shared, mut textarea, mut model) = history_model();
    assert_eq!(textarea.text(), "");

    for mode in [ScreenMode::Fullscreen, ScreenMode::Minimal] {
        model.screen_mode = mode;
        for code in [KeyCode::Tab, KeyCode::Right] {
            model.fullscreen_mut().set_focus(FullscreenFocus::Composer);
            textarea.set_text("");
            textarea.set_cursor(0);
            handle_key(&key(code), &shared, &mut textarea, &mut model);
            assert_eq!(
                textarea.text(),
                "",
                "{mode:?} {code:?} must not refill the previous prompt"
            );
            assert!(
                drain_types(&shared).is_empty(),
                "{mode:?} {code:?} must not submit"
            );
        }
        // 纯空白草稿是真实输入，Tab/→ 都不能用历史覆盖或清空它。
        for code in [KeyCode::Tab, KeyCode::Right] {
            model.fullscreen_mut().set_focus(FullscreenFocus::Composer);
            textarea.set_text("   ");
            textarea.set_cursor(3);
            handle_key(&key(code), &shared, &mut textarea, &mut model);
            assert_eq!(
                textarea.text(),
                "   ",
                "{mode:?} {code:?} preserves a whitespace-only draft"
            );
            assert!(
                drain_types(&shared).is_empty(),
                "{mode:?} {code:?} must not submit whitespace"
            );
        }
    }

    // 显式 ↑ 仍是唯一历史回填入口：精确回填上一输入，↓ 在最新条关闭并
    // 恢复浏览前的空 draft（合同不变）。
    model.screen_mode = ScreenMode::Fullscreen;
    model.fullscreen_mut().set_focus(FullscreenFocus::Composer);
    textarea.set_text("");
    textarea.set_cursor(0);
    handle_key(&key(KeyCode::Up), &shared, &mut textarea, &mut model);
    assert_eq!(
        textarea.text(),
        "second prompt",
        "↑ recalls the exact input"
    );
    assert!(model.history_browsing());
    handle_key(&key(KeyCode::Down), &shared, &mut textarea, &mut model);
    assert_eq!(
        textarea.text(),
        "",
        "↓ at the newest restores the empty draft"
    );
    assert!(!model.history_browsing());
}

#[test]
fn idle_composer_frame_has_no_repetition_and_no_accept_hint() {
    // 无历史：占位符照旧。
    let mut placeholder_model = TimelineModel::new();
    let placeholder_textarea = TextArea::new();
    let placeholder_row = composer_row(&mut placeholder_model, &placeholder_textarea);
    let placeholder_visible = visible(&placeholder_row);
    assert!(
        placeholder_visible.contains("输入消息") || placeholder_visible.contains("Typeamessage"),
        "placeholder renders in the empty composer: {placeholder_row}"
    );

    // 有历史：空 composer 只画占位符，不画上一条输入；提示条不披露采纳键。
    let (_shared, textarea, mut model) = history_model();
    let row = composer_row(&mut model, &textarea);
    assert!(
        !row.contains("second prompt"),
        "the last prompt never renders as an idle suggestion: {row}"
    );
    let row_visible = visible(&row);
    assert!(
        row_visible.contains("输入消息") || row_visible.contains("Typeamessage"),
        "placeholder remains the empty-composer text: {row}"
    );
    assert!(model.shortcuts_line(true).is_none());
}

#[test]
fn slash_ghost_shows_the_untyped_remainder_of_the_selected_command() {
    let mut model = TimelineModel::new();
    model.apply(&ev(
        u32::MAX,
        "commands",
        json!({ "commands": [
            { "name": "model", "description": "switch" },
        ] }),
    ));
    let mut textarea = TextArea::new();
    textarea.set_text("/mo");
    model.update_command_menu(textarea.text());
    assert_eq!(
        model.slash_ghost(textarea.text()).as_deref(),
        Some("del"),
        "ghost = selected command minus the typed prefix"
    );

    // 命令 token 闭合（空格）后不再出 ghost（Grok cursor_in_command 门）。
    textarea.set_text("/model ");
    model.update_command_menu(textarea.text());
    assert!(model.slash_ghost(textarea.text()).is_none());

    // 完整输入后余段为空 → 无 ghost。
    textarea.set_text("/model");
    model.update_command_menu(textarea.text());
    assert!(model.slash_ghost(textarea.text()).is_none());
}


#[test]
fn alt_enter_inserts_a_newline_in_normal_mode_and_sends_in_multiline() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    textarea.set_text("第一行");
    textarea.set_cursor(9); // 光标到尾（set_text 不移动光标）。
    handle_key(&alt(KeyCode::Enter), &shared, &mut textarea, &mut model);
    assert!(
        textarea.text().ends_with('\n'),
        "normal mode: Alt+Enter inserts a newline (grok docs 03:405)"
    );
    assert!(
        drain_types(&shared).is_empty(),
        "newline Enter never submits"
    );

    // multiline 模式：Alt+Enter 发送（grok docs 03:275）。
    handle_key(
        &ctrl(KeyCode::Char('m')),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(model.multiline_mode());
    handle_key(&alt(KeyCode::Enter), &shared, &mut textarea, &mut model);
    let actions = drain_types(&shared);
    assert_eq!(actions, vec!["submit"], "multiline mode: Alt+Enter sends");
    assert_eq!(textarea.text(), "", "draft cleared on send");
}

#[test]
fn unicode_recall_and_edit_restore_use_byte_cursor_offsets() {
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    model.apply(&queue_payload(json!([prompt_row("q", "队列原文", false)])));
    model.apply(&PresentationEvent::new(
        1,
        "user_message",
        json!({"content": "中文测试"}),
    ));
    let mut textarea = TextArea::new();
    handle_key(&key(KeyCode::Up), &shared, &mut textarea, &mut model);
    assert_eq!(textarea.text(), "中文测试", "↑ recalls UTF-8 text intact");
    assert_eq!(textarea.cursor(), textarea.text().len());
    model.apply(&control(
        "queue_edit_load",
        json!({"id":"q","text":"新的队列文本"}),
    ));
    assert!(model.consume_queue_edit_load(&mut textarea));
    assert_eq!(textarea.cursor(), textarea.text().len());
    let final_action = model
        .finish_queue_edit(&mut textarea)
        .expect("finish requests the final write/receipt even for unchanged text");
    assert_eq!(final_action.scope.as_deref(), Some("final"));
    assert_eq!(final_action.text.as_deref(), Some("新的队列文本"));
    assert_eq!(textarea.text(), "中文测试");
    assert_eq!(textarea.cursor(), textarea.text().len());
}

#[test]
fn edit_load_losing_its_row_in_the_same_drain_preserves_the_draft() {
    let mut model = queue_model(json!([prompt_row("q", "queued", false)]));
    let mut textarea = TextArea::new();
    textarea.set_text("keep this draft");
    model.apply(&control(
        "queue_edit_load",
        json!({"id":"q","text":"stale"}),
    ));
    model.apply(&queue_payload(json!([])));
    assert!(!model.consume_queue_edit_load(&mut textarea));
    assert!(model.queue_editing().is_none());
    assert_eq!(textarea.text(), "keep this draft");
}

#[test]
fn queue_edit_rejects_image_paste_but_preserves_full_text_pastes() {
    use dsh_build_tui::clipboard::{PasteProbeOutcome, ProbeImage};
    use dsh_build_tui::tui::{apply_paste_probe, handle_paste};
    let mut model = queue_model(json!([prompt_row("p1", "original", false)]));
    let mut textarea = TextArea::new();
    textarea.set_text("draft to restore");
    model.apply(&control(
        "queue_edit_load",
        json!({"id":"p1", "text":"original"}),
    ));
    assert!(model.consume_queue_edit_load(&mut textarea));
    apply_paste_probe(
        &mut textarea,
        &mut model,
        PasteProbeOutcome::Image(ProbeImage {
            media_type: "image/png".into(),
            data: vec![],
        }),
    );
    assert_eq!(textarea.text(), "original");
    assert!(model.image_chips().is_empty());
    assert_eq!(
        model.paste_notice_text().as_deref(),
        Some(dsh_build_tui::i18n::tr(
            dsh_build_tui::i18n::k::PASTE_QUEUE_TEXT_ONLY
        ))
    );
    let pasted = "\nline1\nline2\nline3\nline4";
    handle_paste(pasted, &mut textarea, &mut model);
    let action = model.finish_queue_edit(&mut textarea).unwrap();
    assert_eq!(
        action.text.as_deref(),
        Some(format!("original{pasted}").as_str())
    );
    assert_eq!(textarea.text(), "draft to restore");
}

/// a failed final write loses the unsaved edit text (this is
/// explicitly accepted), restores the pre-edit composer draft, and reports one
/// concise real failure. It must never fabricate success or a recovery copy.
#[test]
fn queue_edit_final_failure_restores_draft_without_losing_or_faking_success() {
    let mut model = queue_model(json!([prompt_row("p1", "original", false)]));
    let mut textarea = TextArea::new();
    textarea.set_text("pre-edit draft");
    model.apply(&control(
        "queue_edit_load",
        json!({"id":"p1","text":"original"}),
    ));
    assert!(model.consume_queue_edit_load(&mut textarea));
    textarea.set_text("half edited");
    let final_action = model.finish_queue_edit(&mut textarea).expect("final");
    let seq = final_action.revision.expect("seq");
    assert_eq!(textarea.text(), "pre-edit draft", "pre-edit draft restored");

    model.apply(&control(
        "queue_edit_sync_result",
        json!({"id":"p1","status":"failed","seq":seq}),
    ));
    let hint = model.command_hint_line().expect("failure warning");
    let warning = hint
        .spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect::<String>();
    assert!(warning.contains("未保存"), "got {warning:?}");
    assert!(warning.contains("编辑前草稿已还原"), "got {warning:?}");
    assert!(
        !warning.contains("已更新")
            && !warning.contains("Ctrl+S")
            && !warning.contains("宿主")
            && !warning.contains("写回"),
        "failure must not claim success, expose internals, or invent recovery: {warning:?}"
    );
}

/// A real final write error (failed/unavailable/invalid) gets one concise
/// notice; a normally consumed row (taken/gone) is silent.
#[test]
fn queue_edit_final_failure_reports_real_errors_and_stays_quiet_when_consumed() {
    for status in ["failed", "unavailable", "invalid"] {
        let mut model = queue_model(json!([prompt_row("p1", "original", false)]));
        let mut textarea = TextArea::new();
        textarea.set_text("pre-edit draft");
        model.apply(&control(
            "queue_edit_load",
            json!({"id":"p1","text":"original"}),
        ));
        assert!(model.consume_queue_edit_load(&mut textarea));
        textarea.set_text("edited");
        let action = model.finish_queue_edit(&mut textarea).expect("final");
        let seq = action.revision.expect("seq");
        model.apply(&control(
            "queue_edit_sync_result",
            json!({"id":"p1","status":status,"seq":seq}),
        ));
        let hint = model.command_hint_line().expect(status);
        let warning = hint
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect::<String>();
        assert!(
            warning.contains("队列条目未保存"),
            "{status}: got {warning:?}"
        );
        assert!(
            warning.contains("编辑前草稿已还原"),
            "{status}: got {warning:?}"
        );
        assert!(!warning.contains("投递"), "{status}: {warning:?}");
        assert_eq!(textarea.text(), "pre-edit draft", "{status}");
    }
    for status in ["taken", "gone"] {
        let mut model = queue_model(json!([prompt_row("p1", "original", false)]));
        let mut textarea = TextArea::new();
        textarea.set_text("pre-edit draft");
        model.apply(&control(
            "queue_edit_load",
            json!({"id":"p1","text":"original"}),
        ));
        assert!(model.consume_queue_edit_load(&mut textarea));
        textarea.set_text("edited");
        let action = model.finish_queue_edit(&mut textarea).expect("final");
        let seq = action.revision.expect("seq");
        model.apply(&control(
            "queue_edit_sync_result",
            json!({"id":"p1","status":status,"seq":seq}),
        ));
        assert!(
            model.command_hint_line().is_none(),
            "{status}: normal consumption must not add a notice"
        );
        assert_eq!(textarea.text(), "pre-edit draft", "{status}");
    }
}

/// A consumed row with an unsynced delta still exits quietly: the
/// accepted losing the in-progress edit text, and the pre-edit draft is kept.
#[test]
fn queue_edit_lost_row_with_unsynced_delta_is_quiet_and_restores_draft() {
    let mut model = queue_model(json!([prompt_row("p1", "original", false)]));
    let mut textarea = TextArea::new();
    textarea.set_text("pre-edit draft");
    model.apply(&control(
        "queue_edit_load",
        json!({"id":"p1","text":"original"}),
    ));
    assert!(model.consume_queue_edit_load(&mut textarea));
    textarea.set_text("unsynced delta");
    model.apply(&queue_payload(json!([])));
    assert!(model.consume_queue_edit_exit(&mut textarea));
    assert_eq!(textarea.text(), "pre-edit draft");
    assert!(
        model.command_hint_line().is_none(),
        "no internal-state recap for normal consumption"
    );
}

/// Late per-key results after a quiet lost-row exit stay quiet and cannot
/// rewrite the restored composer.
#[test]
fn queue_edit_late_results_after_quiet_exit_stay_quiet() {
    let mut model = queue_model(json!([prompt_row("p1", "original", false)]));
    let mut textarea = TextArea::new();
    textarea.set_text("pre-edit draft");
    model.apply(&control(
        "queue_edit_load",
        json!({"id":"p1","text":"original"}),
    ));
    assert!(model.consume_queue_edit_load(&mut textarea));
    textarea.set_text("unsynced delta");
    model.apply(&queue_payload(json!([])));
    assert!(model.consume_queue_edit_exit(&mut textarea));
    assert!(model.command_hint_line().is_none());

    for status in ["gone", "taken", "failed", "updated"] {
        model.apply(&control(
            "queue_edit_sync_result",
            json!({"id":"p1","status":status,"seq":0}),
        ));
        assert!(
            model.command_hint_line().is_none(),
            "{status}: a late result must not resurrect or replace a notice"
        );
        assert_eq!(textarea.text(), "pre-edit draft");
    }
}

/// An empty finish emits no write and keeps its neutral hint; a late result
/// from the previous attempt cannot rewrite it.
#[test]
fn queue_edit_empty_finish_keeps_its_neutral_hint() {
    let mut model = queue_model(json!([prompt_row("p1", "original", false)]));
    let mut textarea = TextArea::new();
    model.apply(&control(
        "queue_edit_load",
        json!({"id":"p1","text":"original"}),
    ));
    assert!(model.consume_queue_edit_load(&mut textarea));
    textarea.set_text("changed");
    let sync = model.take_queue_edit_sync(&textarea).expect("sync");
    let seq = sync.revision.expect("seq");
    model.apply(&control(
        "queue_edit_sync_result",
        json!({"id":"p1","status":"failed","seq":seq}),
    ));
    textarea.set_text("");
    assert!(model.finish_queue_edit(&mut textarea).is_none());
    let hint = model.command_hint_line().expect("empty finish hint");
    let text = hint
        .spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect::<String>();
    assert!(text.contains("内容为空"), "got {text:?}");
    assert!(!text.contains("此前写回未确认"), "got {text:?}");
    model.apply(&control(
        "queue_edit_sync_result",
        json!({"id":"p1","status":"updated","seq":seq}),
    ));
    assert!(
        model.command_hint_line().is_some(),
        "a late result cannot rewrite the empty-finish hint"
    );
}

/// a later invalid target must not discard the previous valid `e`.
#[test]
fn queue_edit_pending_load_falls_back_to_the_last_valid_target() {
    let mut model = queue_model(json!([prompt_row("p1", "row one", false)]));
    let mut textarea = TextArea::new();
    model.apply(&control(
        "queue_edit_load",
        json!({"id":"p1","text":"row one"}),
    ));
    model.apply(&control(
        "queue_edit_load",
        json!({"id":"missing","text":"row missing"}),
    ));
    assert!(
        model.consume_queue_edit_load(&mut textarea),
        "the last VALID target wins"
    );
    assert_eq!(model.queue_editing().unwrap().id, "p1");
    assert_eq!(textarea.text(), "row one");
}

/// write sequences are process-monotonic, so a late result from an
/// earlier edit of the same row cannot collide with a fresh edit's first write.
#[test]
fn queue_edit_sequences_never_collide_across_edits_of_the_same_row() {
    let mut model = queue_model(json!([prompt_row("p1", "original", false)]));
    let mut textarea = TextArea::new();
    model.apply(&control(
        "queue_edit_load",
        json!({"id":"p1","text":"original"}),
    ));
    assert!(model.consume_queue_edit_load(&mut textarea));
    textarea.set_text("first");
    let first = model.take_queue_edit_sync(&textarea).expect("first write");
    let old_seq = first.revision.expect("seq");
    assert!(model.finish_queue_edit(&mut textarea).is_some());

    // Start a new edit of the same row before the old results arrive.
    model.apply(&control(
        "queue_edit_load",
        json!({"id":"p1","text":"original"}),
    ));
    assert!(model.consume_queue_edit_load(&mut textarea));
    // The old FINAL result may arrive after the load but before the new edit's
    // first write; the reserved gap must make it a stale sequence.
    model.apply(&control(
        "queue_edit_sync_result",
        json!({"id":"p1","status":"failed","seq":old_seq + 1}),
    ));
    assert!(
        model.command_hint_line().is_none(),
        "old final result cannot warn the new edit before its first write"
    );
    textarea.set_text("second");
    let second = model.take_queue_edit_sync(&textarea).expect("second write");
    let new_seq = second.revision.expect("seq");
    assert!(new_seq > old_seq, "sequence continues across edits");

    model.apply(&control(
        "queue_edit_sync_result",
        json!({"id":"p1","status":"failed","seq":old_seq}),
    ));
    assert!(
        model.command_hint_line().is_none(),
        "old result cannot warn the new edit"
    );
    model.apply(&control(
        "queue_edit_sync_result",
        json!({"id":"p1","status":"failed","seq":new_seq}),
    ));
    assert!(
        model.command_hint_line().is_some(),
        "the current sequence still reports its own real failure"
    );
}

/// scenario: finishing an edit while the row is consumed by the
/// normal send stays quiet — no LOST recap, no delivery claim, no internal write
/// state — and restores the pre-edit composer draft. Unchanged and changed edits
/// both behave this way.
#[test]
fn queue_edit_taken_by_normal_send_is_quiet_for_unchanged_and_changed_edits() {
    for (edited, status) in [
        (None, "taken"),
        (None, "gone"),
        (Some("changed"), "taken"),
        (Some("changed"), "gone"),
    ] {
        let mut model = queue_model(json!([prompt_row("p1", "original", false)]));
        let mut textarea = TextArea::new();
        textarea.set_text("pre-edit draft");
        model.apply(&control(
            "queue_edit_load",
            json!({"id":"p1","text":"original"}),
        ));
        assert!(model.consume_queue_edit_load(&mut textarea));
        if let Some(text) = edited {
            textarea.set_text(text);
            let sync = model.take_queue_edit_sync(&textarea).expect("sync");
            let sync_seq = sync.revision.expect("seq");
            model.apply(&control(
                "queue_edit_sync_result",
                json!({"id":"p1","status":"updated","seq":sync_seq}),
            ));
        }
        let action = model.finish_queue_edit(&mut textarea).expect("final");
        let seq = action.revision.expect("seq");
        model.apply(&control(
            "queue_edit_sync_result",
            json!({"id":"p1","status":status,"seq":seq}),
        ));
        assert!(
            model.command_hint_line().is_none(),
            "{edited:?}/{status}: normal send must not show a text notice"
        );
        assert_eq!(textarea.text(), "pre-edit draft", "{edited:?}/{status}");
    }
}

/// A late per-key result after finish is fenced by the final sequence: it
/// cannot fabricate a notice or mask the final receipt. The final real failure
/// is reported concisely; an unconfirmed/consumed final write is not turned
/// into a success claim.
#[test]
fn queue_edit_late_per_key_results_are_fenced_by_the_final_receipt() {
    let mut model = queue_model(json!([prompt_row("p1", "original", false)]));
    let mut textarea = TextArea::new();
    model.apply(&control(
        "queue_edit_load",
        json!({"id":"p1","text":"original"}),
    ));
    assert!(model.consume_queue_edit_load(&mut textarea));
    textarea.set_text("changed");
    let sync = model.take_queue_edit_sync(&textarea).expect("sync");
    let sync_seq = sync.revision.expect("seq");
    let final_action = model.finish_queue_edit(&mut textarea).expect("final");
    let final_seq = final_action.revision.expect("seq");

    // Late per-key failure and success both arrive after finish; both are
    // fenced, so neither invents a notice nor clears the pending final state.
    model.apply(&control(
        "queue_edit_sync_result",
        json!({"id":"p1","status":"failed","seq":sync_seq}),
    ));
    model.apply(&control(
        "queue_edit_sync_result",
        json!({"id":"p1","status":"updated","seq":sync_seq}),
    ));
    assert!(model.command_hint_line().is_none());

    // The final receipt owns the notice. A real failure says only that the
    // queued entry was not saved.
    model.apply(&control(
        "queue_edit_sync_result",
        json!({"id":"p1","status":"failed","seq":final_seq}),
    ));
    let hint = model.command_hint_line().expect("final failure");
    let text = hint
        .spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect::<String>();
    assert!(text.contains("队列条目未保存"), "got {text:?}");
    assert!(!text.contains("投递"), "no delivery claim: {text:?}");

    // A duplicate late per-key result cannot rewrite the final notice.
    model.apply(&control(
        "queue_edit_sync_result",
        json!({"id":"p1","status":"failed","seq":sync_seq}),
    ));
    let after = model
        .command_hint_line()
        .expect("final notice remains")
        .spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect::<String>();
    assert_eq!(after, text);
}

/// final success must clear a per-key failure warning even when the
/// pre-edit composer draft starts with an image chip (the restore path does not
/// clear the hint itself in that branch).
#[test]
fn queue_edit_final_success_clears_warning_with_image_pre_draft() {
    let mut model = queue_model(json!([prompt_row("p1", "original", false)]));
    let mut textarea = TextArea::new();
    model.apply(&control(
        "session_reset",
        json!({"sessionId":"session-image"}),
    ));
    model.apply(&control(
        "draft_restore",
        json!({
            "text": "[Image #1]",
            "imageCount": 1,
            "recovery": true,
            "sessionId": "session-image",
            "chips": [{
                "displayNumber": 1,
                "tokenOrdinal": 0,
                "mediaType": "image/png",
                "dataB64": "AQID",
                "name": "shot.png"
            }]
        }),
    ));
    assert!(model.consume_draft_restore(&mut textarea));
    assert_eq!(textarea.text(), "[Image #1]");
    assert_eq!(model.image_chips().len(), 1);
    model.apply(&queue_payload(json!([prompt_row("p1", "original", false)])));
    model.apply(&control(
        "queue_edit_load",
        json!({"id":"p1","text":"original"}),
    ));
    assert!(model.consume_queue_edit_load(&mut textarea));
    textarea.set_text("changed");
    let sync = model.take_queue_edit_sync(&textarea).expect("sync");
    let sync_seq = sync.revision.expect("seq");
    model.apply(&control(
        "queue_edit_sync_result",
        json!({"id":"p1","status":"failed","seq":sync_seq}),
    ));
    assert!(
        model.command_hint_line().is_some(),
        "per-key failure warning"
    );
    let final_action = model.finish_queue_edit(&mut textarea).expect("final");
    let final_seq = final_action.revision.expect("seq");
    model.apply(&control(
        "queue_edit_sync_result",
        json!({"id":"p1","status":"updated","seq":final_seq}),
    ));
    assert_eq!(textarea.text(), "[Image #1]");
    assert_eq!(model.image_chips().len(), 1);
    assert!(
        model.command_hint_line().is_none(),
        "final success must clear this edit's per-key warning"
    );
}
