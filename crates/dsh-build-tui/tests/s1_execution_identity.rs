//! one authoritative execution fact along Session Log → TS fold →
//! presentation DTO → the single Rust execution model.
//!
//! These are the source/identity foundation regressions (
//! standards /–//–): a known call+job execution has ONE primary
//! node updated in place; output never appends the same stdout twice; distinct
//! exact identities (callId/jobId) never merge by name/text/adjacency; missing
//! relations stay unknown; a completed job is never exit 0; inherited history
//! keeps facts but transfers no controls.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use dsh_build_tui::SharedState;
use dsh_build_tui::dto::{PresentationEvent, kind};
use dsh_build_tui::fullscreen::{FullscreenNode, FullscreenNodeKind, JobAssociation};
use dsh_build_tui::tui::{TimelineModel, handle_key};
use serde_json::{Value, json};
use xai_ratatui_textarea::TextArea;

fn durable(seq: u32, kind_name: &str, payload: Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind_name, payload)
}

fn durable_at(seq: u32, kind_name: &str, payload: Value, time: f64) -> PresentationEvent {
    let mut event = PresentationEvent::new(seq, kind_name, payload);
    event.time = Some(time);
    event
}

fn control(kind_name: &str, payload: Value) -> PresentationEvent {
    PresentationEvent::new(u32::MAX, kind_name, payload).with_control(true)
}

fn chat_start(session: &str, generation: u64) -> PresentationEvent {
    control(
        kind::CHAT_START,
        json!({ "sessionId": session, "generation": generation, "cwd": "/tmp" }),
    )
}

fn tool_call(seq: u32, call_id: &str, name: &str, args: &str) -> PresentationEvent {
    durable(
        seq,
        kind::TOOL_CALL,
        json!({
            "turn": 1,
            "step": 1,
            "callId": call_id,
            "name": name,
            "arguments": args,
            "view": { "card": "terminal", "title": format!("{name} {args}") },
        }),
    )
}

fn tool_result(
    seq: u32,
    call_id: &str,
    output: &str,
    is_error: bool,
    time: f64,
) -> PresentationEvent {
    durable_at(
        seq,
        kind::TOOL_RESULT,
        json!({
            "turn": 1,
            "step": 1,
            "name": "bash",
            "callId": call_id,
            "isError": is_error,
            "rawContent": [{ "type": "text", "text": output }],
            "rawMeta": { "exitCode": if is_error { 1 } else { 0 } },
            "arguments": format!("{{\"command\":\"{call_id}\"}}"),
            "view": {
                "card": "terminal",
                "title": format!("bash {call_id}"),
                "output": output,
                "exitCode": if is_error { 1 } else { 0 },
            },
            "error": if is_error { json!(true) } else { Value::Null },
        }),
        time,
    )
}

fn job_registered(
    seq: u32,
    job_id: &str,
    owner: &str,
    call_id: Option<&str>,
    root_call_id: Option<&str>,
) -> PresentationEvent {
    let mut payload = json!({
        "jobId": job_id,
        "owner": owner,
        "kind": "bash",
        "label": format!("label-{job_id}"),
        "startedAt": 100.0,
    });
    if let Some(call_id) = call_id {
        payload["toolCall"] = json!({
            "callId": call_id,
            "rootCallId": root_call_id.unwrap_or(call_id),
        });
    }
    durable(seq, kind::JOB_REGISTERED, payload)
}

fn job_settled(
    seq: u32,
    job_id: &str,
    owner: &str,
    call_id: Option<&str>,
    root_call_id: Option<&str>,
    status: &str,
    detail: Option<&str>,
    finished_at: f64,
) -> PresentationEvent {
    let mut payload = json!({
        "jobId": job_id,
        "owner": owner,
        "kind": "bash",
        "label": format!("label-{job_id}"),
        "startedAt": 100.0,
        "finishedAt": finished_at,
        "status": status,
        "cause": "producer",
        "producerReported": true,
    });
    if let Some(call_id) = call_id {
        payload["toolCall"] = json!({
            "callId": call_id,
            "rootCallId": root_call_id.unwrap_or(call_id),
        });
    }
    if let Some(detail) = detail {
        payload["detail"] = json!(detail);
    }
    durable(seq, kind::JOB_SETTLED, payload)
}

fn output_batch(
    session: &str,
    generation: u64,
    job_id: &str,
    owner: &str,
    chunks: Value,
    to_total: u64,
    settled: Option<Value>,
) -> PresentationEvent {
    let mut payload = json!({
        "sessionId": session,
        "generation": generation,
        "jobId": job_id,
        "jobOwner": owner,
        "jobKind": "bash",
        "jobLabel": format!("label-{job_id}"),
        "chunks": chunks,
        "fromTotal": 0,
        "toTotal": to_total,
        "lossy": false,
        "channels": ["stdout"],
    });
    if let Some(settled) = settled {
        payload["settled"] = settled;
    }
    control(kind::JOB_OUTPUT, payload)
}

fn nodes_of(model: &TimelineModel, node_kind: FullscreenNodeKind) -> Vec<&FullscreenNode> {
    model
        .fullscreen()
        .nodes()
        .iter()
        .filter(|node| node.kind == node_kind)
        .collect()
}

fn tool_node<'a>(model: &'a TimelineModel, call_id: &str) -> &'a FullscreenNode {
    nodes_of(model, FullscreenNodeKind::Tool)
        .into_iter()
        .find(|node| node.call_id.as_deref() == Some(call_id))
        .unwrap_or_else(|| panic!("no tool node for {call_id}"))
}

fn count(haystack: &str, needle: &str) -> usize {
    haystack.match_indices(needle).count()
}

#[test]
fn one_known_execution_is_one_primary_node_updated_in_place() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start("parent", 1));
    model.apply(&tool_call(1, "call-1", "bash", "{\"command\":\"echo hi\"}"));
    model.apply(&job_registered(
        2,
        "job-1",
        "parent",
        Some("call-1"),
        Some("root-1"),
    ));
    model.apply(&tool_result(
        3,
        "call-1",
        "line-1\nline-2\n",
        false,
        1_000.0,
    ));

    let node = tool_node(&model, "call-1");
    assert_eq!(node.linked_job_ids(), ["job-1".to_string()]);
    assert_eq!(node.execution_root_call_id(), Some("root-1"));
    assert_eq!(node.raw_arguments(), Some("{\"command\":\"echo hi\"}"));
    assert_eq!(
        node.raw_result().and_then(|value| value.get(0)),
        Some(&json!({ "type": "text", "text": "line-1\nline-2\n" }))
    );
    assert_eq!(
        node.result_meta(),
        Some(&json!({ "exitCode": 0 })),
        "tool-private presentation meta is preserved verbatim"
    );
    assert_eq!(node.result_is_error(), Some(false));
    let before_body = node.body.clone();
    let before_version = {
        // `version` is private; the observable ordering id is the node id.
        node.id
    };
    assert_eq!(
        count(&before_body, "line-1"),
        1,
        "canonical result is shown once"
    );
    // The user expands the call; later observer/settlement updates must not
    // reset that manual open state.
    model.fullscreen_mut().toggle_selected_fold();
    let before_selected = model.fullscreen().selected_id();

    // Late delivery of the SAME stdout after the result: the job finished
    // before/at the result, so the canonical source covers it. It must not be
    // appended again, and no second node may appear.
    model.apply(&output_batch(
        "parent",
        1,
        "job-1",
        "parent",
        json!([{ "at": 0, "text": "line-1\nline-2\n", "channel": "stdout" }]),
        14,
        Some(json!({
            "status": "completed",
            "cause": "producer",
            "awaited": true,
            "startedAt": 100.0,
            "finishedAt": 900.0,
        })),
    ));

    assert_eq!(
        nodes_of(&model, FullscreenNodeKind::JobOutput).len(),
        0,
        "no second primary node"
    );
    let node = tool_node(&model, "call-1");
    assert_eq!(
        node.id, before_version,
        "the same node was updated in place"
    );
    assert_eq!(
        node.body, before_body,
        "the same stdout is never appended twice"
    );
    assert_eq!(
        model.fullscreen().selected_id(),
        before_selected,
        "selection preserved"
    );
    assert!(!node.collapsed, "the user's manual open state is preserved");
    assert_eq!(node.job_status(), Some("completed"));
    assert_eq!(node.linked_job_ids(), ["job-1".to_string()]);
}

#[test]
fn reverse_order_output_before_call_merges_into_the_one_execution_node() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start("parent", 1));
    // Registration + observer output arrive BEFORE the call row (delivery
    // reordering), but the durable seq order is call(1) < registration(2) <
    // result(3), so the late call proves the occurrence interval.
    model.apply(&job_registered(
        2,
        "job-1",
        "parent",
        Some("call-1"),
        Some("root-1"),
    ));
    model.apply(&output_batch(
        "parent",
        1,
        "job-1",
        "parent",
        json!([{ "at": 0, "text": "early-output\n", "channel": "stdout" }]),
        13,
        None,
    ));
    assert_eq!(
        nodes_of(&model, FullscreenNodeKind::JobOutput).len(),
        1,
        "the witnessed execution is visible before its call row arrives"
    );
    model.apply(&tool_call(
        1,
        "call-1",
        "bash",
        "{\"command\":\"echo early\"}",
    ));
    // The standalone task node merges into the call node: one execution, one
    // primary node, no duplicated row.
    assert_eq!(nodes_of(&model, FullscreenNodeKind::JobOutput).len(), 0);
    let node = tool_node(&model, "call-1");
    let section = node
        .execution_sections()
        .first()
        .expect("retained observer section");
    assert!(
        section
            .lines
            .iter()
            .any(|line| line.display == "[stdout] early-output"),
        "the retained observer bytes move with the execution"
    );
    model.apply(&tool_result(3, "call-1", "early-output\n", false, 1_000.0));
    let node = tool_node(&model, "call-1");
    assert_eq!(
        count(&node.body, "early-output"),
        1,
        "canonical result supersedes the preview"
    );
    assert_eq!(nodes_of(&model, FullscreenNodeKind::JobOutput).len(), 0);
    assert_eq!(node.linked_job_ids(), ["job-1".to_string()]);
}

#[test]
fn result_before_a_settled_output_flush_still_prints_the_stdout_once() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start("parent", 1));
    model.apply(&tool_call(1, "call-1", "bash", "{}"));
    model.apply(&job_registered(
        2,
        "job-1",
        "parent",
        Some("call-1"),
        Some("call-1"),
    ));
    model.apply(&tool_result(3, "call-1", "done\n", false, 1_000.0));
    // The notification flag flushes AFTER the result, carrying the settlement
    // and the same bytes. It must not duplicate them.
    model.apply(&output_batch(
        "parent",
        1,
        "job-1",
        "parent",
        json!([{ "at": 0, "text": "done\n", "channel": "stdout" }]),
        5,
        Some(json!({
            "status": "completed",
            "cause": "producer",
            "awaited": true,
            "startedAt": 100.0,
            "finishedAt": 900.0,
        })),
    ));
    let node = tool_node(&model, "call-1");
    assert_eq!(count(&node.body, "done"), 1);
    assert_eq!(nodes_of(&model, FullscreenNodeKind::JobOutput).len(), 0);
    assert!(
        !node.body.contains("exit 0"),
        "a completed job is not exit 0"
    );
}

#[test]
fn promoted_job_outlives_the_result_and_updates_the_same_node() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start("parent", 1));
    model.apply(&tool_call(1, "call-1", "bash", "{}"));
    model.apply(&job_registered(
        2,
        "job-1",
        "parent",
        Some("call-1"),
        Some("call-1"),
    ));
    // A promoteOnTimeout receipt settles the CALL early; the real job runs on.
    model.apply(&tool_result(
        3,
        "call-1",
        "[moved to background job job-1]\n",
        false,
        1_000.0,
    ));
    model.apply(&output_batch(
        "parent",
        1,
        "job-1",
        "parent",
        json!([{ "at": 0, "text": "after-1\n", "channel": "stdout" }]),
        8,
        None,
    ));
    model.apply(&job_settled(
        4,
        "job-1",
        "parent",
        Some("call-1"),
        Some("call-1"),
        "completed",
        Some("exit code: 0"),
        3_000.0,
    ));
    assert_eq!(nodes_of(&model, FullscreenNodeKind::JobOutput).len(), 0);
    let node = tool_node(&model, "call-1");
    assert_eq!(node.job_status(), Some("completed"));
    assert_eq!(node.job_detail(), Some("exit code: 0"));
    assert_eq!(
        node.promoted_job.as_deref(),
        Some("job-1"),
        "hint comes from the real job relation"
    );
    // The canonical result stays the ONE inline copy; the retained observer
    // bytes are the separately labeled Viewer section (never concatenated).
    assert_eq!(count(&node.body, "after-1"), 0);
    assert_eq!(count(&node.body, "[moved to background job job-1]"), 1);
    assert!(
        node.execution_sections().iter().any(|section| section
            .lines
            .iter()
            .any(|line| line.copy.as_deref() == Some("after-1"))),
        "the retained observer bytes stay reachable in the Viewer section"
    );
    assert!(
        !node.execution_rows().iter().any(|row| {
            row.contains("exit code: 0")
                || row.contains("后台任务完成")
                || row.contains("Job completed")
        }),
        "T1/T6: a linked Tool's normal completion adds no fixed completed/exit-0/duration footer: {:?}",
        node.execution_rows()
    );
}

#[test]
fn same_text_different_call_and_job_identities_stay_distinct() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start("parent", 1));
    for (index, call_id) in ["call-a", "call-b"].iter().enumerate() {
        let seq = (index as u32) * 3 + 1;
        model.apply(&tool_call(seq, call_id, "bash", "{\"command\":\"same\"}"));
        model.apply(&job_registered(
            seq + 1,
            &format!("job-{index}"),
            "parent",
            Some(call_id),
            Some(call_id),
        ));
        model.apply(&tool_result(
            seq + 2,
            call_id,
            "same output\n",
            false,
            1_000.0,
        ));
    }
    assert_eq!(nodes_of(&model, FullscreenNodeKind::Tool).len(), 2);
    assert_ne!(
        tool_node(&model, "call-a").linked_job_ids(),
        tool_node(&model, "call-b").linked_job_ids()
    );
    assert_eq!(
        tool_node(&model, "call-a").linked_job_ids(),
        ["job-0".to_string()]
    );
    assert_eq!(
        tool_node(&model, "call-b").linked_job_ids(),
        ["job-1".to_string()]
    );
}

#[test]
fn one_root_with_different_children_keeps_each_exact_identity() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start("parent", 1));
    model.apply(&job_registered(
        1,
        "job-a",
        "parent",
        Some("child-a"),
        Some("root"),
    ));
    model.apply(&job_registered(
        2,
        "job-b",
        "parent",
        Some("child-b"),
        Some("root"),
    ));
    model.apply(&output_batch(
        "parent",
        1,
        "job-a",
        "parent",
        json!([{ "at": 0, "text": "a\n", "channel": "stdout" }]),
        2,
        None,
    ));
    model.apply(&output_batch(
        "parent",
        1,
        "job-b",
        "parent",
        json!([{ "at": 0, "text": "b\n", "channel": "stdout" }]),
        2,
        None,
    ));
    model.apply(&job_settled(
        3,
        "job-a",
        "parent",
        Some("child-a"),
        Some("root"),
        "completed",
        None,
        2_000.0,
    ));
    model.apply(&job_settled(
        4,
        "job-b",
        "parent",
        Some("child-b"),
        Some("root"),
        "completed",
        None,
        2_000.0,
    ));
    let jobs = nodes_of(&model, FullscreenNodeKind::JobOutput);
    assert_eq!(
        jobs.len(),
        2,
        "different child callIds are not one execution"
    );
    let mut calls: Vec<_> = jobs
        .iter()
        .filter_map(|node| node.execution_call_id())
        .collect();
    calls.sort_unstable();
    assert_eq!(calls, ["child-a", "child-b"]);
    for node in jobs {
        assert_eq!(
            node.execution_root_call_id(),
            Some("root"),
            "root is lineage only"
        );
        assert_eq!(node.linked_job_ids().len(), 1);
    }
}

#[test]
fn one_call_may_have_multiple_jobs_on_one_primary_node() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start("parent", 1));
    model.apply(&tool_call(1, "call-1", "bash", "{}"));
    model.apply(&job_registered(
        2,
        "job-1",
        "parent",
        Some("call-1"),
        Some("call-1"),
    ));
    model.apply(&job_registered(
        3,
        "job-2",
        "parent",
        Some("call-1"),
        Some("call-1"),
    ));
    model.apply(&output_batch(
        "parent",
        1,
        "job-1",
        "parent",
        json!([{ "at": 0, "text": "first\n", "channel": "stdout" }]),
        6,
        None,
    ));
    model.apply(&output_batch(
        "parent",
        1,
        "job-2",
        "parent",
        json!([{ "at": 0, "text": "second\n", "channel": "stdout" }]),
        7,
        None,
    ));
    model.apply(&tool_result(4, "call-1", "canonical\n", false, 1_000.0));
    let tools = nodes_of(&model, FullscreenNodeKind::Tool);
    assert_eq!(tools.len(), 1, "one call = one primary node");
    assert_eq!(
        tools[0].linked_job_ids(),
        ["job-1".to_string(), "job-2".to_string()]
    );
    assert_eq!(nodes_of(&model, FullscreenNodeKind::JobOutput).len(), 0);
    let node = tool_node(&model, "call-1");
    assert_eq!(
        node.observed_chunks().len(),
        2,
        "both jobs' observer bytes are retained"
    );
}

#[test]
fn missing_relation_is_unknown_not_an_independent_execution_claim() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start("parent", 1));
    // No toolCall: the execution exists but its call relation is unknown.
    model.apply(&job_registered(1, "job-solo", "parent", None, None));
    model.apply(&output_batch(
        "parent",
        1,
        "job-solo",
        "parent",
        json!([{ "at": 0, "text": "solo\n", "channel": "stdout" }]),
        5,
        None,
    ));
    model.apply(&job_settled(
        2,
        "job-solo",
        "parent",
        None,
        None,
        "completed",
        Some("exit code: 2"),
        2_000.0,
    ));
    let jobs = nodes_of(&model, FullscreenNodeKind::JobOutput);
    assert_eq!(jobs.len(), 1, "one task node for the real jobId");
    let node = jobs[0];
    assert_eq!(node.execution_call_id(), None, "unknown stays unknown");
    assert_eq!(node.job_association(), Some(JobAssociation::Task));
    assert_eq!(node.linked_job_ids(), ["job-solo".to_string()]);
    assert_eq!(node.job_detail(), Some("exit code: 2"));
    assert!(!node.body.contains("exit 0"));
}

#[test]
fn is_error_only_nonzero_cancel_and_unknown_status_are_honest() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start("parent", 1));
    model.apply(&tool_call(1, "call-err", "bash", "{}"));
    model.apply(&job_registered(
        2,
        "job-err",
        "parent",
        Some("call-err"),
        Some("call-err"),
    ));
    // isError-only: no event-level error object at all.
    let mut result = tool_result(3, "call-err", "boom\n", true, 1_000.0);
    if let Some(object) = result.payload.as_object_mut() {
        object.remove("error");
    }
    model.apply(&result);
    let node = tool_node(&model, "call-err");
    assert!(node.failed, "isError-only is a failure");
    assert_eq!(node.result_is_error(), Some(true));
    assert!(node.body.contains("boom"));
    assert!(!node.body.contains("exit 0"));

    model.apply(&job_settled(
        4,
        "job-err",
        "parent",
        Some("call-err"),
        Some("call-err"),
        "completed",
        Some("exit code: 3"),
        900.0,
    ));
    let node = tool_node(&model, "call-err");
    assert_eq!(node.job_detail(), Some("exit code: 3"));
    assert!(!node.body.contains("exit 0"), "completed != exit 0");

    // A second, cancelled execution on a standalone task node.
    model.apply(&job_registered(5, "job-kill", "parent", None, None));
    model.apply(&job_settled(
        6,
        "job-kill",
        "parent",
        None,
        None,
        "killed",
        Some("cancelled from TUI"),
        3_000.0,
    ));
    let jobs = nodes_of(&model, FullscreenNodeKind::JobOutput);
    let killed = jobs
        .iter()
        .find(|node| node.linked_job_ids() == ["job-kill".to_string()])
        .expect("killed task node");
    assert!(killed.failed);
    assert!(
        killed.title.contains("cancelled from TUI"),
        "terminal detail stays visible: {}",
        killed.title
    );

    // Unknown terminal status stays verbatim, never success.
    model.apply(&job_registered(7, "job-odd", "parent", None, None));
    model.apply(&job_settled(
        8,
        "job-odd",
        "parent",
        None,
        None,
        "mystery-state",
        None,
        4_000.0,
    ));
    let jobs = nodes_of(&model, FullscreenNodeKind::JobOutput);
    let odd = jobs
        .iter()
        .find(|node| node.linked_job_ids() == ["job-odd".to_string()])
        .expect("odd task node");
    assert!(odd.title.contains("mystery-state") || odd.body.contains("mystery-state"));
    assert!(
        !odd.failed,
        "an unknown status is not silently failed or successful"
    );
}

#[test]
fn inherited_history_keeps_facts_without_transferring_controls() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start("child", 1));
    model.apply(&control(
        kind::WORK_SURFACE_SNAPSHOT,
        json!({
            "sessionId": "child", "generation": 1, "revision": 1,
            "initial": true, "jobs": [], "subagents": []
        }),
    ));
    // Copied parent history: the tool execution and the job it created.
    model.apply(&tool_call(1, "call-parent", "bash", "{}"));
    model.apply(&job_registered(
        2,
        "job-parent",
        "parent",
        Some("call-parent"),
        Some("call-parent"),
    ));
    model.apply(&tool_result(
        3,
        "call-parent",
        "parent-output\n",
        false,
        500.0,
    ));
    model.apply(&job_settled(
        4,
        "job-parent",
        "parent",
        Some("call-parent"),
        Some("call-parent"),
        "completed",
        None,
        400.0,
    ));
    let node = tool_node(&model, "call-parent");
    assert!(
        node.inherited_history(),
        "original owner differs from the active session"
    );
    assert_eq!(node.job_owners(), ["parent".to_string()]);
    // An observer batch addressed to the child for a parent-owned job cannot
    // mutate the inherited history (cross-session control fence).
    let body_before = node.body.clone();
    model.apply(&output_batch(
        "child",
        1,
        "job-parent",
        "parent",
        json!([{ "at": 0, "text": "late\n", "channel": "stdout" }]),
        4,
        None,
    ));
    let node = tool_node(&model, "call-parent");
    assert_eq!(
        node.body, body_before,
        "inherited execution keeps its historical fact"
    );
    assert!(node.inherited_history());

    // The child's live snapshot is empty. Replaying parent history must not
    // add a stop action to the child's Commands tab.
    let shared = SharedState::new();
    let mut editor = TextArea::new();
    model.apply(&control(kind::TASKS_PANE_OPEN, json!({})));
    assert!(model.modal_overlay_open());
    for (code, modifiers) in [
        (KeyCode::Tab, KeyModifiers::NONE),
        (KeyCode::Tab, KeyModifiers::NONE),
        (KeyCode::Char('x'), KeyModifiers::CONTROL),
    ] {
        handle_key(
            &KeyEvent::new(code, modifiers),
            &shared,
            &mut editor,
            &mut model,
        );
    }
    assert!(
        shared.sink.lock().unwrap().is_empty(),
        "replaying the parent job must not grant a stop action in the child"
    );
}

#[test]
fn foreign_session_output_is_rejected_before_any_projection_mutation() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start("parent", 1));
    model.apply(&tool_call(1, "call-1", "bash", "{}"));
    model.apply(&job_registered(
        2,
        "job-1",
        "parent",
        Some("call-1"),
        Some("call-1"),
    ));
    let before = tool_node(&model, "call-1").body.clone();
    model.apply(&output_batch(
        "other-session",
        1,
        "job-1",
        "other-session",
        json!([{ "at": 0, "text": "foreign\n", "channel": "stdout" }]),
        7,
        None,
    ));
    let node = tool_node(&model, "call-1");
    assert_eq!(node.body, before);
    assert!(node.observed_chunks().is_empty());
}

#[test]
fn presentation_event_round_trip_preserves_raw_execution_facts() {
    let event = tool_result(7, "call-rt", "round-trip\n", false, 1_000.0);
    let encoded = serde_json::to_value(&event).expect("serializes");
    let decoded: PresentationEvent = serde_json::from_value(encoded).expect("parses back");
    assert_eq!(decoded.payload, event.payload);
    let mut model = TimelineModel::new();
    model.apply(&chat_start("parent", 1));
    model.apply(&tool_call(1, "call-rt", "bash", "{\"command\":\"rt\"}"));
    model.apply(&decoded);
    let node = tool_node(&model, "call-rt");
    assert_eq!(node.raw_arguments(), Some("{\"command\":\"rt\"}"));
    assert_eq!(
        node.raw_result()
            .and_then(|value| value.get(0))
            .and_then(|block| block.get("text")),
        Some(&json!("round-trip\n"))
    );
}

#[test]
fn human_interjections_keep_their_chronology_while_the_execution_updates() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start("parent", 1));
    model.apply(&tool_call(1, "call-1", "bash", "{}"));
    model.apply(&PresentationEvent::new(
        2,
        kind::USER_MESSAGE,
        json!({ "content": "插话", "id": "u-mid", "source": { "kind": "user" } }),
    ));
    model.apply(&job_registered(
        3,
        "job-1",
        "parent",
        Some("call-1"),
        Some("call-1"),
    ));
    model.apply(&output_batch(
        "parent",
        1,
        "job-1",
        "parent",
        json!([{ "at": 0, "text": "running\n", "channel": "stdout" }]),
        8,
        None,
    ));
    model.apply(&PresentationEvent::new(
        4,
        kind::ASSISTANT_MESSAGE,
        json!({ "content": "阶段回复" }),
    ));
    model.apply(&tool_result(5, "call-1", "done\n", false, 1_000.0));

    let kinds: Vec<_> = model
        .fullscreen()
        .nodes()
        .iter()
        .filter(|node| {
            matches!(
                node.kind,
                FullscreenNodeKind::Tool | FullscreenNodeKind::User | FullscreenNodeKind::Assistant
            )
        })
        .map(|node| node.kind)
        .collect();
    // The execution node stays at its call position; the human/assistant
    // interjections around it are never regrouped or reordered, and the
    // observer output moved INTO the call node rather than creating a row at
    // the output's later position.
    assert_eq!(
        kinds,
        [
            FullscreenNodeKind::Tool,
            FullscreenNodeKind::User,
            FullscreenNodeKind::Assistant
        ]
    );
    assert_eq!(nodes_of(&model, FullscreenNodeKind::JobOutput).len(), 0);
    let node = tool_node(&model, "call-1");
    assert_eq!(count(&node.body, "done"), 1);
    assert_eq!(
        count(&node.body, "running"),
        0,
        "preview replaced by the canonical result"
    );
}

#[test]
fn cold_replay_rebuilds_the_same_execution_identity_without_control_output() {
    // The durable replay prefix (boot/cold resume/resync suffix) carries the
    // call, result and job facts in seq order. The execution identity and raw
    // facts must be identical to the live model; observer output is absent
    // (notification tier, not durable), honestly.
    let mut model = TimelineModel::new();
    model.apply(&chat_start("parent", 1));
    model.apply(&tool_call(1, "call-1", "bash", "{\"command\":\"x\"}"));
    model.apply(&job_registered(
        2,
        "job-1",
        "parent",
        Some("call-1"),
        Some("root"),
    ));
    model.apply(&tool_result(3, "call-1", "replayed\n", false, 1_000.0));
    model.apply(&job_settled(
        4,
        "job-1",
        "parent",
        Some("call-1"),
        Some("root"),
        "completed",
        None,
        900.0,
    ));
    let node = tool_node(&model, "call-1");
    assert_eq!(node.linked_job_ids(), ["job-1".to_string()]);
    assert_eq!(node.execution_root_call_id(), Some("root"));
    assert_eq!(node.job_status(), Some("completed"));
    assert!(
        node.observed_chunks().is_empty(),
        "process-live output is not durable"
    );
    assert_eq!(node.raw_arguments(), Some("{\"command\":\"x\"}"));
    assert_eq!(count(&node.body, "replayed"), 1);

    // Resync = fresh model + the same replay suffix (session_reset clears the
    // presentation model). Identity/completeness survive; nothing duplicates.
    model.apply(&chat_start("parent", 2));
    model.reset_session_projection();
    model.apply(&chat_start("parent", 2));
    model.apply(&tool_call(1, "call-1", "bash", "{\"command\":\"x\"}"));
    model.apply(&job_registered(
        2,
        "job-1",
        "parent",
        Some("call-1"),
        Some("root"),
    ));
    model.apply(&tool_result(3, "call-1", "replayed\n", false, 1_000.0));
    assert_eq!(nodes_of(&model, FullscreenNodeKind::Tool).len(), 1);
    assert_eq!(
        tool_node(&model, "call-1").linked_job_ids(),
        ["job-1".to_string()]
    );
}

#[test]
fn lossy_and_truncated_observer_output_keeps_its_loss_coordinates() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start("parent", 1));
    apply_registration(&mut model, "job-1");
    let payload = json!({
        "sessionId": "parent",
        "generation": 1,
        "jobId": "job-1",
        "jobOwner": "parent",
        "jobKind": "bash",
        "jobLabel": "label-job-1",
        "chunks": [
            { "at": 40, "text": "tail-only\n", "channel": "stdout", "gapBefore": true }
        ],
        "fromTotal": 40,
        "toTotal": 50,
        "lossy": true,
        "truncatedHead": true,
        "channels": ["stdout"],
    });
    model.apply(&control(kind::JOB_OUTPUT, payload));
    let node = nodes_of(&model, FullscreenNodeKind::JobOutput)[0];
    let section = node
        .execution_sections()
        .first()
        .expect("flags-only retained section");
    assert!(
        section
            .banners
            .iter()
            .any(|banner| banner.contains("更早输出已被环淘汰"))
    );
    assert!(
        section
            .banners
            .iter()
            .any(|banner| banner.contains("前段输出已截断"))
    );
    assert!(
        section
            .lines
            .iter()
            .any(|line| line.display.contains("此处输出缺失") && line.copy.is_none())
    );
    let chunks = node.observed_chunks();
    assert_eq!(chunks.len(), 1);
    assert_eq!(chunks[0].at, 40, "absolute ring coordinate retained");
    assert!(chunks[0].gap_before);
}

fn apply_registration(model: &mut TimelineModel, job_id: &str) {
    model.apply(&job_registered(1, job_id, "parent", None, None));
}

#[test]
fn manual_shell_execution_links_its_background_job_without_becoming_a_model_tool() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start("parent", 1));
    // The durable manual-shell execution fact records its real background job
    // in `meta['dsh-build/shell']` (state success = start receipt).
    model.apply(&durable(
        3,
        "dsh-build/shell",
        json!({
            "version": 1,
            "executionId": "shell-1",
            "submissionId": "sub-1",
            "command": "sleep 30 &",
            "cwd": "/tmp/probe",
            "state": "success",
            "seq": 3,
            "background": true,
            "jobId": "job-shell",
        }),
    ));
    // The same real job registers through the public ToolRuntime dispatch;
    // its exact callId is the manual execution identity, never a model call.
    model.apply(&job_registered(
        4,
        "job-shell",
        "parent",
        Some("shell-1"),
        Some("shell-1"),
    ));
    model.apply(&output_batch(
        "parent",
        1,
        "job-shell",
        "parent",
        json!([{ "at": 0, "text": "background line\n", "channel": "stdout" }]),
        16,
        None,
    ));
    let shells = nodes_of(&model, FullscreenNodeKind::Shell);
    assert_eq!(shells.len(), 1, "one manual-shell execution node");
    let shell = shells[0];
    assert_eq!(shell.job_association(), Some(JobAssociation::Shell));
    assert_eq!(shell.linked_job_ids(), ["job-shell".to_string()]);
    assert_eq!(shell.execution_call_id(), Some("shell-1"));
    assert_eq!(
        nodes_of(&model, FullscreenNodeKind::Tool).len(),
        0,
        "manual shell is not a model tool card"
    );
    assert_eq!(
        nodes_of(&model, FullscreenNodeKind::JobOutput).len(),
        0,
        "no second job node"
    );
    assert!(count(&shell.body, "background line") == 1);
    assert!(
        shell.title.contains("sleep 30 &"),
        "the shell execution title survives: {}",
        shell.title
    );

    model.apply(&job_settled(
        5,
        "job-shell",
        "parent",
        Some("shell-1"),
        Some("shell-1"),
        "completed",
        Some("exit code: 0"),
        4_000.0,
    ));
    let shells = nodes_of(&model, FullscreenNodeKind::Shell);
    assert_eq!(shells.len(), 1);
    assert_eq!(shells[0].job_status(), Some("completed"));
    assert_eq!(nodes_of(&model, FullscreenNodeKind::JobOutput).len(), 0);
}
