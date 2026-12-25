//! Minimal print-once visibility, config-before-replay ordering and
//! committed-scrollback immutability.

use dsh_build_tui::Ingress;
use dsh_build_tui::dto::{DisplayHint, PresentationEvent};
use dsh_build_tui::tui::TimelineModel;
use serde_json::{Value, json};

fn ev(seq: u32, kind: &str, payload: Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn control(kind: &str, payload: Value) -> PresentationEvent {
    ev(u32::MAX, kind, payload).with_control(true)
}

fn hinted(
    seq: u32,
    kind: &str,
    payload: Value,
    item: &str,
    label: &str,
    body: &str,
) -> PresentationEvent {
    let mut event = ev(seq, kind, payload);
    event.display = Some(DisplayHint {
        item: Some(item.into()),
        label: Some(label.into()),
        body: Some(body.into()),
        raw: None,
        node: None,
        title: None,
    });
    event
}

fn items(preset: &str) -> Value {
    let mut items = json!({
        "user": true, "assistant": true, "thinking": true, "tools": true,
        "mergeTools": true, "turnBoundary": true, "stepBoundary": false,
        "turnTiming": true, "toolTiming": false, "turnUsage": false,
        "messageClock": false, "contextInjection": false, "compaction": true,
        "requestRoute": false, "sessionLifecycle": false,
        "unknownFallback": false, "notifications": true
    });
    match preset {
        "verbose" => {
            items["mergeTools"] = json!(false);
            items["stepBoundary"] = json!(true);
            items["turnTiming"] = json!(true);
            items["turnUsage"] = json!(true);
            items["contextInjection"] = json!(true);
            items["requestRoute"] = json!(true);
        }
        "debug" => {
            items["mergeTools"] = json!(false);
            items["stepBoundary"] = json!(true);
            items["turnTiming"] = json!(true);
            items["turnUsage"] = json!(true);
            items["messageClock"] = json!(true);
            items["contextInjection"] = json!(true);
            items["requestRoute"] = json!(true);
            items["sessionLifecycle"] = json!(true);
            items["unknownFallback"] = json!(true);
        }
        _ => {}
    }
    items
}

fn config(preset: &str) -> PresentationEvent {
    let items = items(preset);
    let minimal = json!({
        "showTool": items["tools"],
        "showThinking": items["thinking"],
        "thinkingCollapsed": false,
        "showTurn": items["turnBoundary"],
        "showStep": items["stepBoundary"],
    });
    control(
        "display_config",
        json!({ "preset": preset, "items": items, "minimal": minimal }),
    )
}

fn status_config() -> PresentationEvent {
    control("status_config", json!({ "items": {} }))
}

fn replay_text(model: &TimelineModel, width: usize) -> String {
    model
        .peek_commits(width)
        .into_iter()
        .flat_map(|block| block.lines.into_iter().map(|line| line.to_string()))
        .collect::<Vec<_>>()
        .join("\n")
}

fn transcript_text(model: &mut TimelineModel) -> String {
    model
        .session_transcript_lines(80)
        .into_iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

fn apply_context(model: &mut TimelineModel) {
    model.apply(&hinted(
        2,
        "system_message",
        json!({ "text": "SYSTEM-BODY" }),
        "contextInjection",
        "系统指令",
        "SYSTEM-BODY",
    ));
}

#[test]
fn s2_minimal_direct_start_config_precedes_replay_commit() {
    let mut model = TimelineModel::new();
    // Direct-start batch: config controls, then durable replay, then chat_start.
    model.apply(&config("default"));
    model.apply(&status_config());
    model.apply(&ev(1, "user_message", json!({ "content": "hello" })));
    apply_context(&mut model);
    model.apply(&control(
        "chat_start",
        json!({ "sessionId": "s1", "startupScreenMode": "minimal" }),
    ));
    let text = replay_text(&model, 80);
    assert!(text.contains("hello"), "user content still prints: {text}");
    assert!(!text.contains("系统指令"), "no context label bytes: {text}");
    assert!(
        !text.contains("SYSTEM-BODY"),
        "no context body bytes: {text}"
    );
}

#[test]
fn s2_minimal_rebind_config_precedes_replay_commit() {
    let mut model = TimelineModel::new();
    // Rebind batch: session_reset, config, durable replay, chat_start.
    model.apply(&control("session_reset", json!({ "sessionId": "s2" })));
    model.apply(&config("default"));
    model.apply(&status_config());
    model.apply(&ev(1, "user_message", json!({ "content": "rebind" })));
    apply_context(&mut model);
    model.apply(&control(
        "chat_start",
        json!({ "sessionId": "s2", "startupScreenMode": "minimal" }),
    ));
    let text = replay_text(&model, 80);
    assert!(text.contains("rebind"), "user content still prints: {text}");
    assert!(!text.contains("系统指令") && !text.contains("SYSTEM-BODY"));
}

#[test]
fn s2_minimal_committed_history_is_never_rewritten_by_preset_switch() {
    let mut model = TimelineModel::new();
    model.apply(&config("default"));
    model.apply(&ev(1, "user_message", json!({ "content": "committed" })));
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    let first = replay_text(&model, 80);
    assert!(first.contains("committed"));
    model.ack_commits();
    assert!(!model.has_pending_commits(), "first commit pass consumed");

    // Switch to Verbose after the text is committed: no reprint of old rows.
    model.apply(&config("verbose"));
    assert!(
        !model.has_pending_commits(),
        "preset switch does not rewrite/reprint committed scrollback"
    );
    // Newly arriving context follows the new items (Verbose = one summary).
    apply_context(&mut model);
    let next = replay_text(&model, 80);
    assert!(
        next.contains("系统指令"),
        "future context follows Verbose: {next}"
    );
    assert!(
        !next.contains("committed"),
        "old committed row is not reprinted: {next}"
    );
}

#[test]
fn s2_minimal_hidden_context_keeps_each_tool_card_individual() {
    let mut model = TimelineModel::new();
    model.apply(&config("default"));
    // Two aggregatable read tools separated by hidden context.
    for (seq, call, title) in [(1, "c1", "Read A"), (3, "c2", "Read B")] {
        model.apply(&ev(
            seq,
            "tool_call",
            json!({ "name": "read", "callId": call, "view": { "card": "read", "title": title } }),
        ));
        model.apply(&ev(
            seq + 1,
            "tool_result",
            json!({ "name": "read", "callId": call, "view": { "card": "read", "text": "ok" } }),
        ));
        if seq == 1 {
            apply_context(&mut model);
        }
    }
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    let text = replay_text(&model, 100);
    assert_eq!(
        text.matches("读取").count(),
        2,
        "both tool cards print separately: {text}"
    );
    assert!(
        !text.contains("浏览") && !text.contains('×') && !text.contains("次"),
        "T7: Minimal never prints a merged summary header: {text}"
    );
}

#[test]
fn s2_minimal_unknown_is_retained_until_its_own_item_turns_on() {
    let mut model = TimelineModel::new();
    model.apply(&config("default"));
    model.apply(&hinted(
        1,
        "plugin/custom",
        json!({ "intact": true }),
        "unknownFallback",
        "未知事件 · plugin/custom",
        "{\"intact\":true}",
    ));
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    let text = replay_text(&model, 80);
    assert!(
        !text.contains("plugin/custom"),
        "hidden unknown prints zero bytes: {text}"
    );

    // Debug turns only unknownFallback on; the bounded retention releases it.
    model.apply(&config("debug"));
    let text = replay_text(&model, 80);
    assert!(
        text.contains("plugin/custom"),
        "unknown item releases retained data: {text}"
    );
}

#[test]
fn s2_minimal_transcript_bypasses_item_gating() {
    let mut model = TimelineModel::new();
    model.apply(&config("default"));
    apply_context(&mut model);
    let transcript = transcript_text(&mut model);
    assert!(
        transcript.contains("系统指令"),
        "/transcript is the explicit full-detail escape: {transcript}"
    );
}

#[test]
fn s2_minimal_pending_verbose_info_is_rescreened_before_commit() {
    let mut model = TimelineModel::new();
    model.apply(&config("verbose"));
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    apply_context(&mut model);
    let before = replay_text(&model, 80);
    assert!(
        before.contains("系统指令"),
        "Verbose pending row is printable: {before}"
    );

    // No ack: this is a pending row that has not been written yet. Switch to
    // Default before the next commit pass — the item gate must be re-evaluated
    // against the CURRENT config, not the config at creation time.
    model.apply(&config("default"));
    assert!(
        !model.has_pending_commits(),
        "hidden pending Info is dropped, no zero-byte commit left waiting"
    );
    let after = replay_text(&model, 80);
    assert!(
        after.is_empty(),
        "Default switch leaves zero bytes: {after}"
    );

    // Switching back does not resurrect a prospective hidden row.
    model.apply(&config("verbose"));
    assert!(!model.has_pending_commits(), "never reprinted");
}

#[test]
fn s2_minimal_write_failure_retry_respects_current_preset() {
    let mut model = TimelineModel::new();
    model.apply(&config("verbose"));
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    model.apply(&ev(
        1,
        "user_message",
        json!({ "content": "committed-later" }),
    ));
    apply_context(&mut model);

    // First commit attempt sees both blocks, but the terminal write "fails":
    // the caller peeks without acking, so nothing is committed.
    let first = replay_text(&model, 80);
    assert!(first.contains("committed-later") && first.contains("系统指令"));
    assert_eq!(model.committed_count(), 0, "no ack on write failure");

    // Preset changes while the batch is still pending; the retry pass must not
    // print the now-hidden context row.
    model.apply(&config("default"));
    let retry = replay_text(&model, 80);
    assert!(
        retry.contains("committed-later"),
        "visible row retries: {retry}"
    );
    assert!(
        !retry.contains("系统指令"),
        "hidden row never leaks on retry: {retry}"
    );

    model.ack_commits();
    assert_eq!(
        model.committed_count(),
        1,
        "only the visible block was committed"
    );
    assert!(
        !model.has_pending_commits(),
        "acked prefix is not reprinted"
    );
}

#[test]
fn s2_minimal_live_unknown_pending_survives_toggle_without_leak_or_loss() {
    let mut model = TimelineModel::new();
    model.apply(&config("debug"));
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    model.apply(&hinted(
        1,
        "plugin/custom",
        json!({ "intact": true }),
        "unknownFallback",
        "未知事件 · plugin/custom",
        "{\"intact\":true}",
    ));
    let before = replay_text(&model, 80);
    assert!(
        before.contains("plugin/custom"),
        "Debug pending unknown prints: {before}"
    );

    // Toggle off while still pending: retained (not leaked), then toggle back
    // on and release exactly once.
    model.apply(&config("default"));
    assert!(
        !model.has_pending_commits(),
        "hidden unknown left no pending bytes"
    );
    model.apply(&config("debug"));
    let released = replay_text(&model, 80);
    assert!(
        released.contains("plugin/custom"),
        "retained unknown released: {released}"
    );
    model.ack_commits();
    model.apply(&config("default"));
    model.apply(&config("debug"));
    assert!(
        !model.has_pending_commits(),
        "released row is never reprinted"
    );
}

#[test]
fn s2_minimal_step_pending_rescreens_to_zero_on_default_switch() {
    let mut model = TimelineModel::new();
    model.apply(&config("verbose"));
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    model.apply(&ev(1, "step", json!({ "step": 1 })));
    assert!(replay_text(&model, 80).contains("Step 1"));
    // No ack: the row is still uncommitted. The next real print frontier must
    // apply the CURRENT items, not the config at creation time.
    model.apply(&config("default"));
    assert!(
        !model.has_pending_commits(),
        "hidden Step is dropped by the config re-screen"
    );
    assert_eq!(replay_text(&model, 80), "", "no Step bytes after Default");
    assert_eq!(model.committed_count(), 0, "cursor untouched");
}

#[test]
fn s2_minimal_step_write_failure_retry_never_prints_hidden_row() {
    let mut model = TimelineModel::new();
    model.apply(&config("verbose"));
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    model.apply(&ev(1, "step", json!({ "step": 1 })));
    // A real failed insert_before peeks but never acks.
    assert!(replay_text(&model, 80).contains("Step 1"));
    assert_eq!(model.committed_count(), 0);
    model.apply(&config("default"));
    assert_eq!(
        replay_text(&model, 80),
        "",
        "retry under Default prints zero Step bytes"
    );
    model.ack_commits();
    assert_eq!(model.committed_count(), 0, "nothing visible to commit");
}

#[test]
fn s2_minimal_unknown_unacked_release_preserves_event_order() {
    let mut model = TimelineModel::new();
    model.apply(&config("default"));
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    model.apply(&ev(1, "user_message", json!({ "content": "USER-A" })));
    model.apply(&hinted(
        2,
        "plugin/custom",
        json!({ "intact": true }),
        "unknownFallback",
        "Unknown event",
        "UNKNOWN-U",
    ));
    model.apply(&ev(3, "user_message", json!({ "content": "USER-B" })));
    assert!(!replay_text(&model, 80).contains("Unknown event"));
    // No ack at all: Debug release must reinsert U between A and B.
    model.apply(&config("debug"));
    let text = replay_text(&model, 80);
    let a = text.find("USER-A").expect("A");
    let u = text.find("Unknown event").expect("U");
    let b = text.find("USER-B").expect("B");
    assert!(a < u && u < b, "real order A,U,B preserved: {text:?}");
}

#[test]
fn s2_minimal_unknown_crossed_frontier_is_not_reprinted_or_backfilled() {
    let mut model = TimelineModel::new();
    model.apply(&config("default"));
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    model.apply(&ev(1, "user_message", json!({ "content": "USER-A" })));
    model.apply(&hinted(
        2,
        "plugin/custom",
        json!({ "intact": true }),
        "unknownFallback",
        "Unknown event",
        "UNKNOWN-U",
    ));
    model.apply(&ev(3, "user_message", json!({ "content": "USER-B" })));
    // Real ack of A+B; U was retained while hidden.
    assert!(replay_text(&model, 80).contains("USER-A"));
    model.ack_commits();
    assert_eq!(model.committed_count(), 2);
    model.apply(&config("debug"));
    let text = replay_text(&model, 80);
    assert!(
        !text.contains("Unknown event"),
        "crossed-frontier data is not appended into Minimal: {text:?}"
    );
    assert!(
        !text.contains("USER-A") && !text.contains("USER-B"),
        "committed native history is never reprinted/backfilled: {text:?}"
    );
    // The shared Fullscreen model still owns the data; Debug/Viewer reaches it
    // without rewriting Minimal scrollback.
    let full_debug = model
        .fullscreen_mut()
        .viewport(100, 40)
        .rows
        .iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        full_debug.contains("Unknown event"),
        "raw/data remains reachable in the shared model: {full_debug:?}"
    );
}

#[test]
fn s2_minimal_nodeless_title_never_collapses_identical_read_members() {
    // Two genuinely aggregatable read calls separated by a node-less
    // session/title. Fullscreen sees the epoch break; Minimal replay must too.
    let mut model = TimelineModel::new();
    model.apply(&config("default"));
    for (seq, call) in [(1u32, "c1"), (4, "c2")] {
        model.apply(&ev(
            seq,
            "tool_call",
            json!({ "name": "read", "callId": call, "view": { "card": "read", "title": "READ-SAME" } }),
        ));
        model.apply(&ev(
            seq + 1,
            "tool_result",
            json!({ "name": "read", "callId": call, "view": { "card": "read", "title": "READ-SAME", "text": "ok" } }),
        ));
        if seq == 1 {
            let mut title = ev(3, "session/title", json!({ "title": "T" }));
            title.display = Some(DisplayHint {
                item: None,
                label: None,
                body: None,
                raw: None,
                node: Some(false),
                title: Some("T".into()),
            });
            model.apply(&title);
        }
    }
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    let text = replay_text(&model, 100);
    assert_eq!(
        text.matches("读取").count(),
        2,
        "both reads keep their own card: {text:?}"
    );
    assert!(
        !text.contains('×') && !text.contains("2 次") && !text.contains("浏览"),
        "T7: no name-based merge: {text:?}"
    );
}

#[test]
fn s2_minimal_identical_reads_keep_two_cards_without_a_boundary() {
    let mut model = TimelineModel::new();
    model.apply(&config("default"));
    for (seq, call) in [(1u32, "c1"), (3, "c2")] {
        model.apply(&ev(
            seq,
            "tool_call",
            json!({ "name": "read", "callId": call, "view": { "card": "read", "title": "READ-SAME" } }),
        ));
        model.apply(&ev(
            seq + 1,
            "tool_result",
            json!({ "name": "read", "callId": call, "view": { "card": "read", "title": "READ-SAME", "text": "ok" } }),
        ));
    }
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    let text = replay_text(&model, 100);
    // supersedes the old Minimal name-merge: print-once may not drop a
    // member just because two reads share a presenter title.
    assert_eq!(text.matches("读取").count(), 2, "{text:?}");
    assert!(!text.contains('×') && !text.contains("2 次"), "{text:?}");
}

#[test]
fn s2_minimal_legacy_role_message_is_gated_context_not_assistant() {
    let legacy = || {
        ev(
            1,
            "system_message",
            json!({ "role": "System", "text": "LEGACY-BODY" }),
        )
    };

    // Minimal live, Default: zero bytes.
    let mut live = TimelineModel::new();
    live.apply(&config("default"));
    live.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    live.apply(&legacy());
    assert_eq!(replay_text(&live, 80), "", "Default zero bytes");
    live.ack_commits();
    assert_eq!(live.committed_count(), 0);

    // Minimal live, Verbose: honest source label + original text.
    let mut verbose = TimelineModel::new();
    verbose.apply(&config("verbose"));
    verbose.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    verbose.apply(&legacy());
    let text = replay_text(&verbose, 80);
    assert!(
        text.starts_with("◆ ") && (text.contains("系统") || text.contains("System")),
        "honest source label: {text:?}"
    );
    assert!(
        text.contains("LEGACY-BODY"),
        "original text reachable: {text:?}"
    );
    assert!(
        !text.contains("**System**"),
        "not an Assistant markdown bubble"
    );

    // Fullscreen Fullscreen uses the same resolved context gate.
    let mut full = TimelineModel::new();
    full.apply(&config("default"));
    full.apply(&legacy());
    assert!(
        !full
            .fullscreen_mut()
            .viewport(100, 20)
            .rows
            .iter()
            .any(|line| line.to_string().contains("LEGACY-BODY")),
        "Fullscreen Default zero bytes"
    );
    full.apply(&config("verbose"));
    assert!(
        full.fullscreen_mut()
            .viewport(100, 20)
            .rows
            .iter()
            .any(|line| line.to_string().contains("LEGACY-BODY")),
        "Fullscreen Verbose reachable"
    );

    // Minimal replay, Default/Verbose parity.
    let mut replay = TimelineModel::new();
    replay.apply(&config("default"));
    replay.apply(&legacy());
    replay.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    assert_eq!(replay_text(&replay, 80), "", "replay Default zero bytes");
    replay.ack_commits();

    let mut replay_verbose = TimelineModel::new();
    replay_verbose.apply(&config("verbose"));
    replay_verbose.apply(&legacy());
    replay_verbose.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    let text = replay_text(&replay_verbose, 80);
    assert!(
        text.starts_with("◆ ") && (text.contains("系统") || text.contains("System")),
        "{text:?}"
    );
    assert!(text.contains("LEGACY-BODY"), "{text:?}");
}

#[test]
fn s2_pending_commit_display_item_mapping_is_the_single_gate_table() {
    use dsh_build_tui::tui::PendingCommit as P;
    let cases = [
        (P::Step(1), Some("stepBoundary")),
        (
            P::Generic {
                title: "u".into(),
                body: None,
                item: Some("unknownFallback".into()),
            },
            Some("unknownFallback"),
        ),
        (
            P::Info {
                label: "i".into(),
                body: None,
                item: "contextInjection".into(),
                body_visible: false,
            },
            Some("contextInjection"),
        ),
        (
            P::Tool {
                name: "read".into(),
                ok: true,
                unfinished: false,
                view: None,
                reason: None,
                promoted_job: None,
                node_id: None,
                started_at: None,
                finished_at: None,
            },
            Some("tools"),
        ),
        (P::User("u".into()), None),
        (P::Marker("m".into()), None),
        (
            P::Error {
                text: "e".into(),
                failed: true,
                missing_image: false,
            },
            None,
        ),
        (
            P::Error {
                text: "Attachment object is missing.".into(),
                failed: true,
                missing_image: true,
            },
            None,
        ),
    ];
    for (commit, expected) in cases {
        assert_eq!(commit.display_item(), expected);
    }
}

#[test]
fn s2_minimal_all_configurable_pending_categories_rescreen_together() {
    let mut on = items("default");
    on["stepBoundary"] = json!(true);
    on["turnBoundary"] = json!(true);
    on["tools"] = json!(true);
    on["thinking"] = json!(true);
    let off = json!({
        "user": true, "assistant": true, "thinking": false, "tools": false,
        "mergeTools": true, "turnBoundary": false, "stepBoundary": false,
        "turnTiming": false, "toolTiming": false, "turnUsage": false,
        "messageClock": false, "contextInjection": false, "compaction": true,
        "requestRoute": false, "sessionLifecycle": false,
        "unknownFallback": false, "notifications": true
    });
    let payload = |items: &Value| {
        let minimal = json!({
            "showTool": items["tools"],
            "showThinking": items["thinking"],
            "thinkingCollapsed": false,
            "showTurn": items["turnBoundary"],
            "showStep": items["stepBoundary"],
        });
        control(
            "display_config",
            json!({ "preset": "custom", "items": items, "minimal": minimal }),
        )
    };
    let mut model = TimelineModel::new();
    model.apply(&payload(&on));
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    model.apply(&ev(
        1,
        "tool_call",
        json!({ "name": "bash", "callId": "c1", "view": { "card": "terminal", "title": "CMD" } }),
    ));
    model.apply(&ev(2, "tool_result", json!({ "name": "bash", "callId": "c1", "view": { "card": "terminal", "title": "CMD", "output": "ok" } })));
    model.apply(&ev(3, "turn", json!({ "turn": 1 })));
    model.apply(&ev(4, "step", json!({ "step": 1 })));
    model.apply(&ev(
        5,
        "assistant_message",
        json!({ "content": "ANSWER", "thinking": "THINK" }),
    ));
    // no TurnHead commit anymore; Tool/Step/Assistant still pending.
    assert!(
        model.pending.len() >= 4,
        "configurable categories are pending"
    );
    model.apply(&payload(&off));
    // Only the locked Assistant row survives; Tool/Step/Thinking are dropped
    // by the same item table used at the print frontier (TurnHead retired).
    assert_eq!(
        model.pending.len(),
        1,
        "configurable categories re-screened"
    );
    let text = replay_text(&model, 80);
    assert!(text.contains("ANSWER"));
    assert!(!text.contains("CMD") && !text.contains("Step 1") && !text.contains("THINK"));
}

#[test]
fn s2_minimal_foreign_title_is_dropped_and_reads_stay_individual() {
    let read = |seq: u32, call: &str, session: Option<&str>| {
        let mut call_ev = ev(
            seq,
            "tool_call",
            json!({ "name": "read", "callId": call, "view": { "card": "read", "title": "READ-SAME" } }),
        );
        let mut result_ev = ev(
            seq + 1,
            "tool_result",
            json!({ "name": "read", "callId": call, "view": { "card": "read", "title": "READ-SAME", "text": "ok" } }),
        );
        call_ev.session_id = session.map(str::to_string);
        result_ev.session_id = session.map(str::to_string);
        (call_ev, result_ev)
    };
    let mut ingress = Ingress::new();
    ingress.push(control(
        "chat_start",
        json!({ "sessionId": "current", "startupScreenMode": "minimal" }),
    ));
    ingress.push(config("default"));
    let (c1, r1) = read(1, "c1", Some("current"));
    ingress.push(c1);
    ingress.push(r1);
    let mut foreign = ev(3, "session/title", json!({ "title": "FOREIGN" }));
    foreign.session_id = Some("foreign".into());
    ingress.push(foreign);
    let (c2, r2) = read(4, "c2", Some("current"));
    ingress.push(c2);
    ingress.push(r2);
    ingress.push(ev(6, "assistant_message", json!({ "content": "done" })));
    let drained = ingress.drain();
    assert!(
        drained
            .iter()
            .all(|event| event.session_id.as_deref() != Some("foreign")),
        "foreign event dropped before the model"
    );
    let mut model = TimelineModel::new();
    for event in &drained {
        model.apply(event);
    }
    let text = replay_text(&model, 100);
    assert_eq!(
        text.matches("读取").count(),
        2,
        "foreign title is dropped without losing either member: {text:?}"
    );
    assert!(!text.contains('×') && !text.contains("2 次"), "{text:?}");

    // A visible human interjection remains a real causal boundary; Minimal
    // still prints each member individually.
    let mut visible = TimelineModel::new();
    visible.apply(&config("default"));
    visible.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    for (seq, call) in [(1u32, "c1"), (4, "c2")] {
        visible.apply(&read(seq, call, None).0);
        visible.apply(&read(seq, call, None).1);
        if seq == 1 {
            visible.apply(&ev(3, "user_message", json!({ "content": "INTERJECTION" })));
        }
    }
    visible.apply(&ev(6, "assistant_message", json!({ "content": "done" })));
    let text = replay_text(&visible, 100);
    assert_eq!(text.matches("读取").count(), 2, "{text:?}");
    assert!(!text.contains('×') && !text.contains("2 次"), "{text:?}");
}
