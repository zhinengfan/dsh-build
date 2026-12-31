//! Rust↔TS input-ship handshake + #5
//! pending-ownership merge.
//!
//! Contract under test (see `TimelineModel::input_lock` field doc + dto.rs
//! `INPUT_LOCK` / `INPUT_UNLOCK` / `DRAFT_RESTORE`):
//! - while locked, the composer stays EDITABLE but submit-class Enter keeps
//!   the draft and emits NO action (normal / `!shell` / command-shaped);
//! - a host lock is released only by the matching `input_unlock` (request-ID
//!   discipline); a Rust-local latch yields to any unlock;
//! - `session_reset` / `chat_start` clear ANY lock
//!   (anti-deadlock self-heal — no path leaves the input locked forever);
//! - `draft_restore` re-queues dropped-input text through the frame-top
//!   restore family;
//! - `takesOverInput` commands buffer the post-Enter key window and resolve
//!   with ZERO key loss (picker search / composer).

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::json;

use dsh_build_tui::SharedState;
use dsh_build_tui::dto::PresentationEvent;
use dsh_build_tui::tui::{TimelineModel, composer_submit_action, handle_key};
use xai_ratatui_textarea::TextArea;

fn control(kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(u32::MAX, kind, payload).with_control(true)
}

fn lock(request_id: &str) -> PresentationEvent {
    control(
        "input_lock",
        json!({ "requestId": request_id, "reason": "fork" }),
    )
}

fn unlock(request_id: &str) -> PresentationEvent {
    control("input_unlock", json!({ "requestId": request_id }))
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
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

fn model_with_commands() -> TimelineModel {
    let mut model = TimelineModel::new();
    model.apply(&control(
        "commands",
        json!({
            "version": 1,
            "commands": [
                { "name": "resume", "description": "resume", "takesOverInput": true },
                { "name": "new", "description": "new", "takesOverInput": true },
                { "name": "copy", "description": "copy" }
            ]
        }),
    ));
    model
}

#[test]
fn lock_blocks_submit_and_keeps_the_draft() {
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    textarea.set_text("hello while switching");
    model.apply(&lock("L1"));
    assert!(model.input_lock_alive());

    // Normal submit: nothing leaves, the draft is NOT cleared.
    assert_eq!(composer_submit_action(&mut textarea, &mut model), None);
    assert_eq!(textarea.text(), "hello while switching");
    assert!(drain_types(&shared).is_empty(), "no action may be emitted");

    // Shell path stays blocked the same way.
    textarea.set_text("!echo hi");
    assert_eq!(composer_submit_action(&mut textarea, &mut model), None);
    assert_eq!(textarea.text(), "!echo hi");

    // Command-shaped path stays blocked too (the slash line must survive).
    textarea.set_text("/resume");
    assert_eq!(composer_submit_action(&mut textarea, &mut model), None);
    assert_eq!(textarea.text(), "/resume");
    assert!(drain_types(&shared).is_empty());
}

#[test]
fn editing_still_works_while_locked() {
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    model.apply(&lock("L1"));
    // Typing keeps working (lock only gates submit-class Enter).
    handle_key(&key(KeyCode::Char('a')), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Char('b')), &shared, &mut textarea, &mut model);
    assert_eq!(
        textarea.text(),
        "ab",
        "editing the draft must stay possible"
    );
}

#[test]
fn host_lock_is_released_only_by_the_matching_request_id() {
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    textarea.set_text("draft");
    model.apply(&lock("L1"));

    // A foreign id must NOT release the host lock…
    model.apply(&unlock("L2"));
    assert!(model.input_lock_alive(), "request-ID discipline holds");
    assert_eq!(composer_submit_action(&mut textarea, &mut model), None);

    // …the id that opened it does.
    model.apply(&unlock("L1"));
    assert!(!model.input_lock_alive());
    let action = composer_submit_action(&mut textarea, &mut model);
    assert!(
        action.is_some(),
        "submit works again after the matching unlock"
    );
    assert_eq!(textarea.text(), "", "the submit clears the draft only now");
    // The caller (the composer Enter arm) forwards the action to the sink —
    // mirror it here to prove the wire carries it.
    if let Some(action) = action {
        shared.sink.lock().unwrap().push(action);
    }
    assert_eq!(drain_types(&shared), vec!["submit"]);
}

#[test]
fn empty_or_foreign_picker_completions_cannot_unlock_a_host_operation() {
    let mut model = TimelineModel::new();
    model.apply(&lock("L1"));
    for data in [json!({}), json!({"requestId":"L1", "rejected":true})] {
        model.apply(&control("resume_complete", data));
        assert!(model.input_lock_alive());
    }
}

#[test]
fn natural_controls_self_heal_any_lock() {
    let mut model = TimelineModel::new();
    for event in [
        control(
            "session_reset",
            json!({ "sessionId": "s2", "generation": 2 }),
        ),
        control("chat_start", json!({ "sessionId": "s2" })),
    ] {
        model.apply(&lock("L1"));
        assert!(model.input_lock_alive());
        model.apply(&event);
        assert!(
            !model.input_lock_alive(),
            "{} must clear the lock (anti-deadlock self-heal)",
            event.kind
        );
    }
}

#[test]
fn local_latch_yields_to_any_unlock() {
    let mut model = TimelineModel::new();
    // Local latch (no request id) — e.g. armed at the pply emit; the
    // host's admission may reject, so ANY unlock releases it.
    model.arm_input_lock(None, Some(400));
    assert!(model.input_lock_alive());
    model.apply(&unlock("whatever"));
    assert!(!model.input_lock_alive());
}

#[test]
fn draft_restore_requeues_the_text_through_the_restore_family() {
    let mut model = TimelineModel::new();
    model.apply(&control(
        "draft_restore",
        json!({ "text": "lost mid-switch" }),
    ));
    let mut textarea = TextArea::new();
    assert!(model.consume_draft_restore(&mut textarea));
    assert_eq!(textarea.text(), "lost mid-switch");
}

#[test]
fn takes_over_input_command_buffers_burst_keys_into_the_picker_search() {
    let shared = SharedState::new();
    let mut model = model_with_commands();
    let mut textarea = TextArea::new();

    // `/resume` + Enter through the composer path → command-submit emitted,
    // pending input ownership armed (the command's picker is about to open).
    for code in [
        KeyCode::Char('/'),
        KeyCode::Char('r'),
        KeyCode::Char('e'),
        KeyCode::Char('s'),
        KeyCode::Char('u'),
        KeyCode::Char('m'),
        KeyCode::Char('e'),
        KeyCode::Enter,
    ] {
        handle_key(&key(code), &shared, &mut textarea, &mut model);
    }
    assert!(drain_types(&shared).contains(&"command-submit".to_string()));

    // The scripted burst (≤20ms) must NOT land in the composer.
    for code in [KeyCode::Char('a'), KeyCode::Char('b'), KeyCode::Char('c')] {
        handle_key(&key(code), &shared, &mut textarea, &mut model);
    }
    assert_eq!(
        textarea.text(),
        "",
        "zero deterministic swallow: composer untouched"
    );

    // The picker opens → the buffered keys ARE the search query.
    model.apply(&control("resume_picker", json!({ "sessions": [] })));
    assert_eq!(model.take_pending_picker_query(), Some("abc".to_string()));
    let picker = model.resume_picker().expect("picker opened");
    assert!(
        picker
            .render_lines()
            .iter()
            .any(|line| line.to_string().contains('▌')),
        "buffered keys hand over to the search line"
    );
    assert_eq!(picker.query.text(), "abc");
}

#[test]
fn takes_over_input_without_field_keeps_today_behavior() {
    let shared = SharedState::new();
    let mut model = model_with_commands();
    let mut textarea = TextArea::new();
    for code in [
        KeyCode::Char('/'),
        KeyCode::Char('c'),
        KeyCode::Char('o'),
        KeyCode::Char('p'),
        KeyCode::Char('y'),
        KeyCode::Enter,
    ] {
        handle_key(&key(code), &shared, &mut textarea, &mut model);
    }
    // No takesOverInput on /copy → typed keys land in the composer as before.
    handle_key(&key(KeyCode::Char('z')), &shared, &mut textarea, &mut model);
    assert_eq!(textarea.text(), "z");
}

#[test]
fn pending_buffer_flushes_into_the_composer_at_unlock() {
    let shared = SharedState::new();
    let mut model = model_with_commands();
    let mut textarea = TextArea::new();
    textarea.set_text("/new");
    // Direct composer path (no menu): Enter emits command-submit + arms the
    // pending ownership (the /new transition is about to start).
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Char('o')), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Char('k')), &shared, &mut textarea, &mut model);
    assert_eq!(textarea.text(), "", "buffered during the ownership window");

    // The transition's lock arrives → the buffer is held until unlock, so it
    // lands in whichever composer the transition settles into (after the
    // session-switch draft swap, which the frame loop runs first).
    model.apply(&lock("L9"));
    let mut sink_textarea = TextArea::new();
    assert!(
        !model.consume_pending_input_ownership(&mut sink_textarea),
        "still locked — nothing flushes yet"
    );
    model.apply(&unlock("L9"));
    assert!(
        model.consume_pending_input_ownership(&mut sink_textarea),
        "unlocked → the buffer resolves"
    );
    assert_eq!(sink_textarea.text(), "ok");
}

#[test]
fn pending_buffer_times_out_back_into_the_composer() {
    let shared = SharedState::new();
    let mut model = model_with_commands();
    let mut textarea = TextArea::new();
    textarea.set_text("/new");
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Char('h')), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Char('i')), &shared, &mut textarea, &mut model);
    // No control ever arrives (host rejected the command / died): the
    // backstop deadline self-heal returns the keys verbatim to the composer.
    // (Deadline shrunk via the test hook — the real backstop is 5s.)
    if let Some(pending) = model.pending_input_ownership_for_tests() {
        pending.deadline = std::time::Instant::now() + std::time::Duration::from_millis(50);
    }
    std::thread::sleep(std::time::Duration::from_millis(120));
    let mut sink_textarea = TextArea::new();
    assert!(model.consume_pending_input_ownership(&mut sink_textarea));
    assert_eq!(sink_textarea.text(), "hi");
}

#[test]
fn other_modal_opening_control_returns_the_buffer_to_the_composer() {
    let shared = SharedState::new();
    let mut model = model_with_commands();
    let mut textarea = TextArea::new();
    textarea.set_text("/jump");
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    // /jump has no takesOverInput in this fixture — arm a pending directly
    // via a declared command then let a DIFFERENT modal open first.
    textarea.set_text("");
    model.arm_pending_input_ownership_if_takes_over("/resume");
    handle_key(&key(KeyCode::Char('x')), &shared, &mut textarea, &mut model);
    model.apply(&control("settings_picker", json!({ "fields": [] })));
    let mut sink_textarea = TextArea::new();
    assert!(
        model.consume_pending_input_ownership(&mut sink_textarea),
        "a non-resume modal resolves the buffer back to the composer"
    );
    assert_eq!(sink_textarea.text(), "x");
}

#[test]
fn command_result_settles_the_pending_back_into_the_composer() {
    let shared = SharedState::new();
    let mut model = model_with_commands();
    let mut textarea = TextArea::new();
    textarea.set_text("/new");
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Char('h')), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Char('i')), &shared, &mut textarea, &mut model);
    // The host settles the command with a visible result and NO owning
    // surface is coming (guard rejection) → the buffer returns verbatim.
    model.apply(&control(
        "command_result",
        json!({ "text": "当前已是空白会话，无需新建", "outcome": "warning" }),
    ));
    let mut sink_textarea = TextArea::new();
    assert!(model.consume_pending_input_ownership(&mut sink_textarea));
    assert_eq!(sink_textarea.text(), "hi");
}

#[test]
fn pending_ownership_buffers_editing_keys_and_does_not_dispatch_enter() {
    let shared = SharedState::new();
    let mut model = model_with_commands();
    let mut textarea = TextArea::new();
    textarea.set_text("/new");

    // The command Enter arms ownership and emits exactly one submit. A second
    // Enter in the handoff window is input for the eventual owner, not a
    // second command submission.
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    assert_eq!(drain_types(&shared), vec!["command-submit"]);
    handle_key(&key(KeyCode::Char('a')), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Char('b')), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Backspace), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    assert_eq!(
        textarea.text(),
        "",
        "the composer stays untouched in flight"
    );
    assert!(
        drain_types(&shared).is_empty(),
        "Backspace/Enter must not bypass pending ownership"
    );

    // Reject/timeout replays the exact editor sequence, so `ab` + Backspace
    // becomes `a`; the Enter is consumed as an editor event too (it must not
    // dispatch a second command while the original command is settling).
    if let Some(pending) = model.pending_input_ownership_for_tests() {
        pending.deadline = std::time::Instant::now();
    }
    let mut settled_textarea = TextArea::new();
    assert!(model.consume_pending_input_ownership(&mut settled_textarea));
    assert_eq!(settled_textarea.text(), "a\n");
}

/// re-: a buffered input-ship window must never replay
/// another surface's keys into a live queue edit (they would be written into
/// the queued row). Defer until the edit finishes.
#[test]
fn pending_input_ownership_waits_for_a_live_queue_edit() {
    let shared = SharedState::new();
    let mut model = model_with_commands();
    let mut textarea = TextArea::new();
    textarea.set_text("/new");
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    assert_eq!(drain_types(&shared), vec!["command-submit"]);
    handle_key(&key(KeyCode::Char('x')), &shared, &mut textarea, &mut model);
    assert!(model.pending_input_ownership_for_tests().is_some());
    // A real composer draft has appeared while another surface's keys are
    // still buffered. The queue load must capture THIS draft, not a replay.
    textarea.set_text("pre-edit draft");

    model.apply(&control(
        "submission_queue",
        json!({ "items": [{
            "id": "p1", "kind": "prompt", "state": "queued",
            "summary": "queued row", "cancellable": true,
            "steerable": false, "editable": true, "viewable": true
        }] }),
    ));
    model.apply(&control(
        "queue_edit_load",
        json!({ "id": "p1", "text": "queued row" }),
    ));
    assert!(model.consume_queue_edit_load(&mut textarea));
    if let Some(pending) = model.pending_input_ownership_for_tests() {
        pending.deadline = std::time::Instant::now();
    }

    let mut replay = TextArea::new();
    assert!(
        !model.consume_pending_input_ownership(&mut replay),
        "ownership replay is deferred while editing"
    );
    assert_eq!(replay.text(), "");
    assert!(model.pending_input_ownership_for_tests().is_some());
    assert!(model.queue_editing().is_some());

    model.finish_queue_edit(&mut textarea);
    assert_eq!(
        textarea.text(),
        "pre-edit draft",
        "ownership keys were not replayed into the pre-edit capture"
    );
    assert!(model.consume_pending_input_ownership(&mut replay));
    assert_eq!(replay.text(), "x", "the buffered key lands after the edit");
}

#[test]
fn cancelled_resume_owner_cannot_leak_into_the_next_picker() {
    let shared = SharedState::new();
    let mut model = model_with_commands();
    let mut textarea = TextArea::new();
    model.arm_pending_input_ownership_if_takes_over("/resume");
    handle_key(&key(KeyCode::Char('x')), &shared, &mut textarea, &mut model);

    // Closing/cancelling the owner makes the handoff composer-bound. A later
    // picker in the same process must not adopt its stale query.
    model.close_resume_picker();
    model.apply(&control("resume_picker", json!({ "sessions": [] })));
    assert_eq!(
        model.resume_picker().map(|picker| picker.query.text()),
        Some("")
    );
    assert_eq!(model.take_pending_picker_query(), None);

    let mut settled_textarea = TextArea::new();
    assert!(model.consume_pending_input_ownership(&mut settled_textarea));
    assert_eq!(settled_textarea.text(), "x");
}

#[test]
fn session_reset_and_generation_change_reject_old_picker_handoff() {
    let shared = SharedState::new();
    let mut model = model_with_commands();
    let mut textarea = TextArea::new();
    model.apply(&control(
        "chat_start",
        json!({ "sessionId": "s1", "generation": 1 }),
    ));
    model.arm_pending_input_ownership_if_takes_over("/resume");
    handle_key(&key(KeyCode::Char('x')), &shared, &mut textarea, &mut model);

    // A session/generation boundary closes the old owner. The next picker is
    // fresh even though its control arrives in the same Rust process.
    model.apply(&control(
        "session_reset",
        json!({ "sessionId": "s2", "generation": 2 }),
    ));
    model.apply(&control("resume_picker", json!({ "sessions": [] })));
    assert_eq!(
        model.resume_picker().map(|picker| picker.query.text()),
        Some("")
    );
    assert_eq!(model.take_pending_picker_query(), None);

    let mut settled_textarea = TextArea::new();
    assert!(model.consume_pending_input_ownership(&mut settled_textarea));
    assert_eq!(settled_textarea.text(), "x");
}

/// the 5s backstop deadline must be VOID while a host lock is
/// held (`flush_on_unlock` adopted) — a slow transition (resume gather takes
/// seconds) used to flush the buffer into the STILL-FROZEN old composer at
/// deadline expiry, where the session_reset draft swap then destroyed it.
/// Zero loss is deadline-independent: the buffer lands only at unlock.
#[test]
fn held_input_lock_voids_the_pending_backstop_deadline() {
    let shared = SharedState::new();
    let mut model = model_with_commands();
    let mut textarea = TextArea::new();
    textarea.set_text("/new");
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Char('o')), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Char('k')), &shared, &mut textarea, &mut model);
    // Lock arrives (transition started) — the buffer is adopted for unlock.
    model.apply(&lock("L1"));
    if let Some(pending) = model.pending_input_ownership_for_tests() {
        assert!(pending.flush_on_unlock, "lock adopts the buffer");
        // Deadline already expired — must NOT flush while the lock is held.
        pending.deadline = std::time::Instant::now() - std::time::Duration::from_millis(50);
    }
    let mut sink = TextArea::new();
    assert!(
        !model.consume_pending_input_ownership(&mut sink),
        "deadline expiry is voided while the lock is held"
    );
    assert_eq!(sink.text(), "", "nothing flushed into the frozen composer");
    // Unlock settles the transition: the buffer lands, zero loss.
    model.apply(&unlock("L1"));
    let mut settled = TextArea::new();
    assert!(model.consume_pending_input_ownership(&mut settled));
    assert_eq!(settled.text(), "ok");
}

/// arming a local latch (request_id=None, fork/rewind emit
/// sites) must NOT downgrade a held host lock — that would erase the host
/// identity, defeat the release id-discipline, and self-heal a freeze the
/// host still owns.
#[test]
fn local_latch_cannot_downgrade_a_held_host_lock() {
    let mut model = TimelineModel::new();
    model.apply(&lock("L1"));
    // A fork/rewind emit site arms its local latch mid-transition.
    model.arm_input_lock(None, Some(400));
    assert!(
        model.input_lock_alive(),
        "lock survives the downgrade attempt"
    );
    // The host identity is preserved: a missing-id unlock fails closed.
    assert!(
        !model.release_input_lock(None),
        "missing-id unlock fails closed against a host lock"
    );
    assert!(
        model.input_lock_alive(),
        "lock still held after the rejection"
    );
    // Only the matching id releases it.
    model.apply(&unlock("L1"));
    assert!(
        !model.input_lock_alive(),
        "matching id releases the host lock"
    );
}

/// the chain-wait hint fallback must come from i18n, not a
/// hardcoded zh literal (EN locale used to render "Type 参数, then Enter…").
/// Locale is thread-local and switched the production way (status_snapshot).
#[test]
fn menu_chain_wait_fallback_is_locale_aware() {
    let mut model = TimelineModel::new();
    model.apply(&control(
        "status_snapshot",
        json!({ "revision": 1, "asOfSeq": 0, "values": { "locale": "en" } }),
    ));
    assert_eq!(
        dsh_build_tui::i18n::tr("menu.chain_wait.fallback"),
        "arguments",
        "EN fallback is English"
    );
    model.apply(&control(
        "status_snapshot",
        json!({ "revision": 2, "asOfSeq": 0, "values": { "locale": "zh" } }),
    ));
    assert_eq!(
        dsh_build_tui::i18n::tr("menu.chain_wait.fallback"),
        "参数",
        "zh fallback unchanged"
    );
}

/// an `input_unlock` payload MISSING the requestId fails
/// closed against a host lock (released ONLY by the id that opened it);
/// natural controls clear any lock via `clear_input_lock()` directly.
#[test]
fn missing_id_unlock_fails_closed_against_host_lock() {
    let mut model = TimelineModel::new();
    model.apply(&lock("L1"));
    assert!(
        !model.release_input_lock(None),
        "malformed unlock (no id) must not release a host lock"
    );
    assert!(model.input_lock_alive());
}
