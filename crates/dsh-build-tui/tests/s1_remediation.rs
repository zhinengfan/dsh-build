//! Synthetic presentation events exercise the public API without a provider or PTY.
//! Contract pinned here: one derived execution record, log-occurrence
//! identity, canonical vs retained observer sources with explicit overlap
//! uncertainty, honest per-member outcomes, and copy semantics that never mix
//! UI chrome into raw bytes.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use dsh_build_tui::dto::{PresentationEvent, kind};
use dsh_build_tui::fullscreen::{FullscreenNode, FullscreenNodeKind};
use dsh_build_tui::tui::TimelineModel;
use serde_json::{Value, json};

fn durable(seq: u32, kind_name: &str, payload: Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind_name, payload)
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

fn tool_call(seq: u32, turn: u32, step: u32, call_id: &str) -> PresentationEvent {
    durable(
        seq,
        kind::TOOL_CALL,
        json!({
            "turn": turn,
            "step": step,
            "callId": call_id,
            "name": "bash",
            "arguments": "{\"command\":\"probe\"}",
            "view": { "card": "terminal", "title": format!("bash {call_id}") },
        }),
    )
}

fn tool_result(
    seq: u32,
    turn: u32,
    step: u32,
    call_id: &str,
    output: &str,
    time: f64,
) -> PresentationEvent {
    let mut event = durable(
        seq,
        kind::TOOL_RESULT,
        json!({
            "turn": turn,
            "step": step,
            "name": "bash",
            "callId": call_id,
            "isError": false,
            "rawContent": [{ "type": "text", "text": output }],
            "rawMeta": { "exitCode": 0 },
            "view": {
                "card": "terminal",
                "title": format!("bash {call_id}"),
                "output": output,
            },
        }),
    );
    event.time = Some(time);
    event
}

fn generic_pair(
    seq_call: u32,
    seq_result: u32,
    call_id: &str,
    ack: &str,
) -> (PresentationEvent, PresentationEvent) {
    let call = durable(
        seq_call,
        kind::TOOL_CALL,
        json!({
            "turn": 1, "step": 1, "callId": call_id, "name": "bash",
            "arguments": "{\"command\":\"probe\",\"run_in_background\":true}",
            "view": { "card": "generic", "title": "probe" },
        }),
    );
    let mut result = durable(
        seq_result,
        kind::TOOL_RESULT,
        json!({
            "turn": 1, "step": 1, "name": "bash", "callId": call_id,
            "isError": false,
            "view": { "card": "generic", "title": "probe",
                      "content": [{ "type": "text", "text": ack }] },
        }),
    );
    result.time = Some(1_000.0);
    (call, result)
}

fn job_registered(seq: u32, job_id: &str, owner: &str, call_id: &str) -> PresentationEvent {
    durable(
        seq,
        kind::JOB_REGISTERED,
        json!({
            "jobId": job_id,
            "owner": owner,
            "kind": "bash",
            "label": format!("label-{job_id}"),
            "startedAt": 100.0,
            "toolCall": { "callId": call_id, "rootCallId": call_id },
        }),
    )
}

fn job_settled(
    seq: u32,
    job_id: &str,
    owner: &str,
    call_id: &str,
    status: &str,
    detail: &str,
    finished_at: f64,
) -> PresentationEvent {
    durable(
        seq,
        kind::JOB_SETTLED,
        json!({
            "jobId": job_id,
            "owner": owner,
            "kind": "bash",
            "label": format!("label-{job_id}"),
            "startedAt": 100.0,
            "finishedAt": finished_at,
            "status": status,
            "cause": "producer",
            "producerReported": true,
            "detail": detail,
            "toolCall": { "callId": call_id, "rootCallId": call_id },
        }),
    )
}

fn output_batch(
    session: &str,
    generation: u64,
    job_id: &str,
    owner: &str,
    chunks: Value,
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
        "toTotal": 64,
        "lossy": false,
        "channels": ["stdout"],
    });
    if let Some(settled) = settled {
        payload["settled"] = settled;
    }
    control(kind::JOB_OUTPUT, payload)
}

fn nodes(model: &TimelineModel, node_kind: FullscreenNodeKind) -> Vec<&FullscreenNode> {
    model
        .fullscreen()
        .nodes()
        .iter()
        .filter(|node| node.kind == node_kind)
        .collect()
}

fn tool_node<'a>(model: &'a TimelineModel, call_id: &str) -> &'a FullscreenNode {
    model
        .fullscreen()
        .nodes()
        .iter()
        .find(|node| {
            node.kind == FullscreenNodeKind::Tool && node.call_id.as_deref() == Some(call_id)
        })
        .expect("tool node")
}

fn count(haystack: &str, needle: &str) -> usize {
    haystack.matches(needle).count()
}

fn viewer_text(model: &mut TimelineModel) -> String {
    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().open_viewer();
    model
        .fullscreen_mut()
        .viewer_lines(120, 80)
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n")
}

fn section_copies(node: &FullscreenNode) -> Vec<String> {
    node.execution_sections()
        .iter()
        .flat_map(|section| section.lines.iter().filter_map(|line| line.copy.clone()))
        .collect()
}

// promoted coverage is unknown; the canonical result stays the ONE
// inline copy and all retained bytes stay reachable in the Viewer section.

#[test]
fn delayed_observer_flush_after_the_promoted_result_never_duplicates_stdout() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start("parent", 1));
    model.apply(&tool_call(1, 1, 1, "call-1"));
    model.apply(&job_registered(2, "job-1", "parent", "call-1"));
    model.apply(&tool_result(
        3,
        1,
        1,
        "call-1",
        "PARTIAL-A\n[still running after 500ms; moved to background job job-1]\n",
        1_000.0,
    ));
    // Delivered AFTER the result, but these bytes are already inside the
    // promoted consuming read. `finishedAt` (2000) outlives the result: that is
    // a STATUS fact, not an output-coverage boundary.
    model.apply(&output_batch(
        "parent",
        1,
        "job-1",
        "parent",
        json!([{ "at": 0, "text": "PARTIAL-A\n", "channel": "stdout" }]),
        Some(json!({
            "status": "completed", "detail": "exit code: 0", "cause": "producer",
            "awaited": false, "startedAt": 100.0, "finishedAt": 2_000.0,
        })),
    ));
    let node = tool_node(&model, "call-1");
    assert_eq!(
        count(&node.body, "PARTIAL-A"),
        1,
        "the promoted prefix renders exactly once in the primary source: {}",
        node.body
    );
    assert_eq!(
        section_copies(node),
        vec!["PARTIAL-A".to_string()],
        "the retained observer bytes stay reachable in their labeled section"
    );
    assert_eq!(node.promoted_job.as_deref(), Some("job-1"));
    assert!(
        !node
            .execution_rows()
            .iter()
            .any(|row| row.contains("后台输出")),
        "F1: a Tool card has no fixed retained-output metadata row: {:?}",
        node.execution_rows()
    );
}

#[test]
fn delayed_flush_carries_bytes_beyond_the_promoted_read_without_loss() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start("parent", 1));
    model.apply(&tool_call(1, 1, 1, "call-1"));
    model.apply(&job_registered(2, "job-1", "parent", "call-1"));
    // The promoted read carried only "PARTIAL-A\n"; "B-ONLY\n" was appended
    // after that read and arrives in the delayed batch.
    model.apply(&tool_result(
        3,
        1,
        1,
        "call-1",
        "PARTIAL-A\n[moved to background job job-1]\n",
        1_000.0,
    ));
    model.apply(&output_batch(
        "parent",
        1,
        "job-1",
        "parent",
        json!([
            { "at": 0, "text": "PARTIAL-A\n", "channel": "stdout" },
            { "at": 10, "text": "B-ONLY\n", "channel": "stdout" }
        ]),
        None,
    ));
    let node = tool_node(&model, "call-1");
    assert_eq!(count(&node.body, "B-ONLY"), 0, "no invented inline append");
    let copies = section_copies(node);
    assert!(copies.contains(&"PARTIAL-A".to_string()));
    assert!(
        copies.contains(&"B-ONLY".to_string()),
        "observer bytes beyond the promoted read are retained: {copies:?}"
    );
}

#[test]
fn observer_flush_before_the_result_is_not_duplicated_either() {
    // Control: the same data in the other arrival order must reach the same
    // honest state (arrival order is not an identity or a boundary).
    let mut model = TimelineModel::new();
    model.apply(&chat_start("parent", 1));
    model.apply(&tool_call(1, 1, 1, "call-1"));
    model.apply(&job_registered(2, "job-1", "parent", "call-1"));
    model.apply(&output_batch(
        "parent",
        1,
        "job-1",
        "parent",
        json!([{ "at": 0, "text": "PARTIAL-A\n", "channel": "stdout" }]),
        None,
    ));
    model.apply(&tool_result(
        3,
        1,
        1,
        "call-1",
        "PARTIAL-A\n[moved to background job job-1]\n",
        1_000.0,
    ));
    let node = tool_node(&model, "call-1");
    assert_eq!(count(&node.body, "PARTIAL-A"), 1);
    assert_eq!(section_copies(node), vec!["PARTIAL-A".to_string()]);
}

#[test]
fn whole_block_copy_is_the_primary_source_and_visible_copy_strips_chrome() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start("parent", 1));
    model.apply(&tool_call(1, 1, 1, "call-1"));
    model.apply(&job_registered(2, "job-1", "parent", "call-1"));
    model.apply(&tool_result(
        3,
        1,
        1,
        "call-1",
        "PARTIAL-A\n[moved to background job job-1]\n",
        1_000.0,
    ));
    model.apply(&output_batch(
        "parent",
        1,
        "job-1",
        "parent",
        json!([
            { "at": 0, "text": "PARTIAL-A\n", "channel": "stdout" },
            { "at": 10, "text": "B-ONLY\n", "channel": "stdout" }
        ]),
        None,
    ));
    let text = viewer_text(&mut model);
    assert!(
        text.contains("后台观察输出") && text.contains("B-ONLY"),
        "the retained observer section is always readable: {text}"
    );
    let whole = model
        .fullscreen_mut()
        .viewer_copy_text()
        .unwrap_or_default();
    assert!(
        whole.contains("PARTIAL-A") && whole.contains("B-ONLY"),
        "Y covers the opened document: canonical body + retained observer source: {whole}"
    );
    assert!(
        !whole.contains("[stdout]") && !whole.contains("后台观察输出"),
        "observer chrome never enters the composite payload: {whole}"
    );
    model.fullscreen_mut().viewer_lines(120, 80);
    let mut visible = None;
    for _ in 0..40 {
        assert!(
            model
                .fullscreen_mut()
                .handle_key(&KeyEvent::new(KeyCode::Down, KeyModifiers::NONE))
        );
        let copy = model.presentation().selected_reader_block_text();
        if copy.as_deref().is_some_and(|text| text.contains("B-ONLY")) {
            visible = copy;
            break;
        }
    }
    let visible = visible.expect("observer block selected");
    assert!(
        visible.contains("B-ONLY"),
        "selected observer block copy reaches the raw bytes"
    );
    assert!(
        !visible.contains("[stdout]") && !visible.contains("后台观察输出"),
        "copy strips UI gutters/banners: {visible}"
    );
}

// result before call keeps ONE primary node and its canonical body.

#[test]
fn result_before_call_keeps_one_node_and_the_canonical_body() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start("parent", 1));
    model.apply(&tool_result(2, 1, 1, "call-1", "RESULT-FIRST\n", 1_000.0));
    model.apply(&tool_call(1, 1, 1, "call-1"));
    let tools = nodes(&model, FullscreenNodeKind::Tool);
    assert_eq!(tools.len(), 1, "same occurrence = one primary node");
    assert_eq!(count(&tools[0].body, "RESULT-FIRST"), 1);

    let mut reversed = TimelineModel::new();
    reversed.apply(&chat_start("parent", 1));
    reversed.apply(&tool_result(1, 1, 1, "call-1", "ILLEGAL-ORDER\n", 1_000.0));
    reversed.apply(&tool_call(2, 1, 1, "call-1"));
    let reversed_tools = nodes(&reversed, FullscreenNodeKind::Tool);
    assert_eq!(
        reversed_tools.len(),
        2,
        "result(1) -> call(2) violates call_seq < result_seq and must not pair"
    );
    assert_eq!(count(&reversed_tools[0].body, "ILLEGAL-ORDER"), 1);
    assert!(reversed_tools[0].settled && !reversed_tools[1].settled);
}

#[test]
fn result_then_registration_then_call_keeps_the_canonical_body() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start("parent", 1));
    // Delivery order is result → registration → call, but the durable seq
    // order is call(1) < registration(2) < result(3): the late call proves
    // the occurrence interval, so the canonical result-first node joins it.
    model.apply(&tool_result(3, 1, 1, "call-1", "RESULT-FIRST\n", 1_000.0));
    model.apply(&job_registered(2, "job-1", "parent", "call-1"));
    model.apply(&tool_call(1, 1, 1, "call-1"));
    let tools = nodes(&model, FullscreenNodeKind::Tool);
    assert_eq!(tools.len(), 1);
    assert_eq!(count(&tools[0].body, "RESULT-FIRST"), 1);
    assert_eq!(tools[0].linked_job_ids(), ["job-1".to_string()]);
}

// occurrence identity, reused ids, ambiguity.

#[test]
fn same_call_id_in_two_turns_stays_two_executions() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start("parent", 1));
    model.apply(&tool_call(1, 1, 1, "call-0"));
    model.apply(&job_registered(2, "job-1", "parent", "call-0"));
    model.apply(&tool_result(3, 1, 1, "call-0", "FIRST\n", 1_000.0));
    model.apply(&tool_call(4, 2, 1, "call-0"));
    model.apply(&job_registered(5, "job-2", "parent", "call-0"));
    model.apply(&tool_result(6, 2, 1, "call-0", "SECOND\n", 4_000.0));
    let tools = nodes(&model, FullscreenNodeKind::Tool);
    assert_eq!(
        tools.len(),
        2,
        "a reused id in another turn is a new occurrence"
    );
    assert!(tools.iter().any(|node| node.body.contains("FIRST")));
    assert!(tools.iter().any(|node| node.body.contains("SECOND")));
    assert!(
        tools
            .iter()
            .any(|node| node.linked_job_ids() == ["job-1".to_string()])
    );
    assert!(
        tools
            .iter()
            .any(|node| node.linked_job_ids() == ["job-2".to_string()])
    );
}

#[test]
fn retried_same_call_id_inside_one_turn_and_step_stays_two_occurrences() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start("parent", 1));
    model.apply(&tool_call(1, 1, 1, "call-0"));
    model.apply(&job_registered(2, "job-1", "parent", "call-0"));
    model.apply(&tool_result(3, 1, 1, "call-0", "ATTEMPT-1\n", 1_000.0));
    // A retry in the same turn+step (provider/id fallback):
    model.apply(&tool_call(4, 1, 1, "call-0"));
    model.apply(&job_registered(5, "job-2", "parent", "call-0"));
    model.apply(&tool_result(6, 1, 1, "call-0", "ATTEMPT-2\n", 1_500.0));
    let tools = nodes(&model, FullscreenNodeKind::Tool);
    assert_eq!(
        tools.len(),
        2,
        "the log occurrence (seq), not (callId,turn,step), is the identity"
    );
    assert!(tools.iter().any(|node| node.body.contains("ATTEMPT-1")));
    assert!(tools.iter().any(|node| node.body.contains("ATTEMPT-2")));
}

#[test]
fn ambiguous_call_id_pairing_stays_unknown_instead_of_newest_wins() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start("parent", 1));
    // Two open calls with the same exact tuple and no result yet.
    model.apply(&tool_call(1, 1, 1, "call-0"));
    model.apply(&tool_call(2, 1, 1, "call-0"));
    model.apply(&tool_result(3, 1, 1, "call-0", "AMBIGUOUS\n", 1_000.0));
    let tools = nodes(&model, FullscreenNodeKind::Tool);
    assert_eq!(
        tools.len(),
        3,
        "an ambiguous candidate set never becomes the newest/nearest call"
    );
    assert_eq!(
        tools
            .iter()
            .filter(|node| node.body.contains("AMBIGUOUS"))
            .count(),
        1
    );
}

#[test]
fn registration_delivered_before_its_call_still_links_exactly_once() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start("parent", 1));
    // Registration is delivered before its call event (reordering), but the
    // durable seq order is call(1) < registration(2) < result(3).
    model.apply(&job_registered(2, "job-1", "parent", "call-1"));
    model.apply(&output_batch(
        "parent",
        1,
        "job-1",
        "parent",
        json!([{ "at": 0, "text": "EARLY\n", "channel": "stdout" }]),
        None,
    ));
    model.apply(&tool_call(1, 1, 1, "call-1"));
    model.apply(&tool_result(3, 1, 1, "call-1", "canonical\n", 1_000.0));
    assert_eq!(nodes(&model, FullscreenNodeKind::Tool).len(), 1);
    assert_eq!(nodes(&model, FullscreenNodeKind::JobOutput).len(), 0);
    let node = tool_node(&model, "call-1");
    assert_eq!(node.linked_job_ids(), ["job-1".to_string()]);
    assert_eq!(count(&node.body, "canonical"), 1);
}

// linked job outcomes stay visible while collapsed.

#[test]
fn failed_linked_job_stays_visible_on_the_collapsed_card() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start("parent", 1));
    model.apply(&tool_call(1, 1, 1, "call-1"));
    model.apply(&job_registered(2, "job-1", "parent", "call-1"));
    model.apply(&tool_result(3, 1, 1, "call-1", "still running\n", 1_000.0));
    model.apply(&job_settled(
        4,
        "job-1",
        "parent",
        "call-1",
        "failed",
        "exit code: 3",
        2_000.0,
    ));
    let node = tool_node(&model, "call-1");
    assert!(node.collapsed, "tool cards default collapsed");
    assert!(node.failed);
    assert!(
        node.execution_rows()
            .iter()
            .any(|row| row.contains("后台任务失败") && row.contains("exit code: 3")),
        "the real failure and its reason are visible while collapsed: {:?}",
        node.execution_rows()
    );
    assert!(
        node.body.contains("still running"),
        "the canonical result body is preserved untouched: {}",
        node.body
    );
}

#[test]
fn a_failed_member_is_never_hidden_by_a_later_completed_job() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start("parent", 1));
    model.apply(&tool_call(1, 1, 1, "call-1"));
    model.apply(&job_registered(2, "job-1", "parent", "call-1"));
    model.apply(&job_registered(3, "job-2", "parent", "call-1"));
    model.apply(&tool_result(4, 1, 1, "call-1", "canonical\n", 1_000.0));
    model.apply(&job_settled(
        5,
        "job-1",
        "parent",
        "call-1",
        "failed",
        "exit code: 3",
        2_000.0,
    ));
    model.apply(&job_settled(
        6,
        "job-2",
        "parent",
        "call-1",
        "completed",
        "exit code: 0",
        3_000.0,
    ));
    let node = tool_node(&model, "call-1");
    assert_eq!(node.linked_job_ids().len(), 2);
    assert_eq!(
        node.job_status(),
        Some("failed"),
        "the aggregate prefers the real failure, never last-wins"
    );
    assert!(
        node.execution_rows()
            .iter()
            .any(|row| row.contains("exit code: 3")),
        "the failed member's real detail survives: {:?}",
        node.execution_rows()
    );
}

// fence before any mutation.

#[test]
fn a_batch_with_a_conflicting_owner_cannot_mutate_the_execution() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start("parent", 1));
    model.apply(&tool_call(1, 1, 1, "call-1"));
    model.apply(&job_registered(2, "job-1", "parent", "call-1"));
    model.apply(&output_batch(
        "parent",
        1,
        "job-1",
        "intruder-session",
        json!([{ "at": 0, "text": "FOREIGN-OWNER\n", "channel": "stdout" }]),
        None,
    ));
    let node = tool_node(&model, "call-1");
    assert!(!node.body.contains("FOREIGN-OWNER"));
    assert!(section_copies(node).is_empty());
}

// completeness flags survive in the section, not in copy text.

#[test]
fn post_result_section_keeps_truncation_gap_and_spill_flags() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start("parent", 1));
    model.apply(&tool_call(1, 1, 1, "call-1"));
    model.apply(&job_registered(2, "job-1", "parent", "call-1"));
    model.apply(&tool_result(3, 1, 1, "call-1", "still running\n", 1_000.0));
    let mut payload = json!({
        "sessionId": "parent", "generation": 1, "jobId": "job-1", "jobOwner": "parent",
        "jobKind": "bash", "jobLabel": "label-job-1",
        "chunks": [
            { "at": 0, "text": "HEAD\n", "channel": "stdout" },
            { "at": 64, "text": "tail\n", "channel": "stdout", "gapBefore": true }
        ],
        "fromTotal": 0, "toTotal": 69, "lossy": false,
        "channels": ["stdout"], "truncatedHead": true,
        "spillPaths": ["/tmp/probe.spill"],
    });
    payload["settled"] = Value::Null;
    model.apply(&control(kind::JOB_OUTPUT, payload));
    model.apply(&job_settled(
        4,
        "job-1",
        "parent",
        "call-1",
        "completed",
        "exit code: 0",
        2_000.0,
    ));
    let node = tool_node(&model, "call-1");
    let section = &node.execution_sections()[0];
    assert!(
        section
            .banners
            .iter()
            .any(|banner| banner.contains("前段输出已截断")),
        "truncation is named: {:?}",
        section.banners
    );
    assert!(
        section
            .banners
            .iter()
            .any(|banner| banner.contains("输出已落盘")),
        "the retained spill path is named: {:?}",
        section.banners
    );
    assert!(
        section
            .lines
            .iter()
            .any(|line| line.display.contains("此处输出缺失") && line.copy.is_none()),
        "the gap stays an explicit chrome line"
    );
    assert_eq!(
        section_copies(node),
        vec!["HEAD".to_string(), "tail".to_string()],
        "banners/gaps never enter copy text"
    );
}

// settlement delivered before the result still marks the continuation.

#[test]
fn settlement_before_the_result_still_marks_the_background_continuation() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start("parent", 1));
    model.apply(&tool_call(1, 1, 1, "call-1"));
    model.apply(&job_registered(2, "job-1", "parent", "call-1"));
    model.apply(&output_batch(
        "parent",
        1,
        "job-1",
        "parent",
        json!([]),
        Some(json!({
            "status": "completed", "detail": "exit code: 0", "cause": "producer",
            "awaited": false, "startedAt": 100.0, "finishedAt": 2_000.0,
        })),
    ));
    model.apply(&tool_result(3, 1, 1, "call-1", "still running\n", 1_000.0));
    let node = tool_node(&model, "call-1");
    assert_eq!(node.job_status(), Some("completed"));
    assert_eq!(
        node.promoted_job.as_deref(),
        Some("job-1"),
        "the derived predicate is re-evaluated when the canonical time arrives"
    );
}

// failed/missing registration has an honest provisional surface.

#[test]
fn live_output_without_registration_is_visible_as_an_unknown_relation_node() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start("parent", 1));
    model.apply(&output_batch(
        "parent",
        1,
        "job-unregistered",
        "parent",
        json!([{ "at": 0, "text": "UNREGISTERED-OUTPUT\n", "channel": "stdout" }]),
        Some(json!({
            "status": "failed", "detail": "exit code: 9", "cause": "producer",
            "awaited": false, "startedAt": 100.0, "finishedAt": 200.0,
        })),
    ));
    let tasks = nodes(&model, FullscreenNodeKind::JobOutput);
    assert_eq!(tasks.len(), 1, "no hidden buffer, no global hiding");
    let node = tasks[0];
    assert!(node.title.contains("label-job-unregistered"));
    assert_eq!(node.job_status(), Some("failed"));
    assert_eq!(node.job_detail(), Some("exit code: 9"));
    assert!(node.body.contains("UNREGISTERED-OUTPUT"));
    assert!(node.linked_job_ids() == ["job-unregistered".to_string()]);
}

#[test]
fn a_later_registration_reconciles_the_provisional_node_in_place() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start("parent", 1));
    model.apply(&output_batch(
        "parent",
        1,
        "job-1",
        "parent",
        json!([{ "at": 0, "text": "EARLY\n", "channel": "stdout" }]),
        None,
    ));
    assert_eq!(nodes(&model, FullscreenNodeKind::JobOutput).len(), 1);
    model.apply(&tool_call(2, 1, 1, "call-1"));
    model.apply(&job_registered(3, "job-1", "parent", "call-1"));
    model.apply(&tool_result(4, 1, 1, "call-1", "canonical\n", 1_000.0));
    assert_eq!(nodes(&model, FullscreenNodeKind::JobOutput).len(), 0);
    let node = tool_node(&model, "call-1");
    assert_eq!(node.linked_job_ids(), ["job-1".to_string()]);
    assert!(section_copies(node).contains(&"EARLY".to_string()));
}

// the actual generic (run_in_background) shape reaches the section.

#[test]
fn generic_background_card_reaches_its_retained_output() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start("parent", 1));
    let (call, result) = generic_pair(1, 3, "call-1", "started background job job-1");
    model.apply(&call);
    model.apply(&job_registered(2, "job-1", "parent", "call-1"));
    model.apply(&result);
    model.apply(&output_batch(
        "parent",
        1,
        "job-1",
        "parent",
        json!([{ "at": 0, "text": "AFTER-RESULT\n", "channel": "stdout" }]),
        None,
    ));
    let node = tool_node(&model, "call-1");
    assert_eq!(count(&node.body, "AFTER-RESULT"), 0);
    assert!(section_copies(node).contains(&"AFTER-RESULT".to_string()));
    let text = viewer_text(&mut model);
    assert!(
        text.contains("AFTER-RESULT"),
        "the retained observer section is always readable: {text}"
    );
    assert!(
        text.contains("后台观察输出"),
        "with an explicit source label: {text}"
    );
}

// Minimal prints the real relation hint once; no false Tasks pointer.

#[test]
fn minimal_prints_the_real_promoted_job_hint_once() {
    let mut model = TimelineModel::new();
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    model.apply(&chat_start("parent", 1));
    model.apply(&tool_call(1, 1, 1, "call-1"));
    model.apply(&job_registered(2, "job-1", "parent", "call-1"));
    model.apply(&tool_result(
        3,
        1,
        1,
        "call-1",
        "still running\n[moved to background job job-1]\n",
        1_000.0,
    ));
    let text = model
        .take_commits(200)
        .iter()
        .map(|block| {
            block
                .lines
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(count(&text, "已转后台（job job-1）"), 1);
    assert!(
        !text.contains("输出见 Tasks"),
        "no false output pointer: {text}"
    );
    assert!(
        !text.contains("后台输出"),
        "no Viewer hint in Minimal: {text}"
    );
}

// extension: same-session stale generation is rejected.

#[test]
fn a_stale_generation_batch_is_rejected_before_mutation() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start("parent", 4));
    model.apply(&tool_call(1, 1, 1, "call-1"));
    model.apply(&job_registered(2, "job-1", "parent", "call-1"));
    model.apply(&output_batch(
        "parent",
        3,
        "job-1",
        "parent",
        json!([{ "at": 0, "text": "STALE-GEN\n", "channel": "stdout" }]),
        None,
    ));
    let node = tool_node(&model, "call-1");
    assert!(section_copies(node).is_empty());
    assert!(!node.body.contains("STALE-GEN"));
}

// lease 3: Minimal's existing explicit /expand append is bound to the
// printed execution identity, so late retained output is reachable exactly
// once without rewriting history.

fn minimal_text(model: &mut TimelineModel) -> String {
    model
        .take_commits(200)
        .iter()
        .map(|block| {
            block
                .lines
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn minimal_expand_appends_late_retained_output_once() {
    let mut model = TimelineModel::new();
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    let long_tail = (0..10)
        .map(|index| format!("LINE-{index:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    let canonical = format!("{long_tail}\n[moved to background job job-1]\n");
    model.apply(&chat_start("parent", 1));
    model.apply(&tool_call(1, 1, 1, "call-1"));
    model.apply(&job_registered(2, "job-1", "parent", "call-1"));
    model.apply(&tool_result(3, 1, 1, "call-1", &canonical, 1_000.0));
    let printed = minimal_text(&mut model);
    assert!(
        printed.contains("bash call-1"),
        "the tool card printed once: {printed}"
    );
    assert!(!printed.contains("LATE-OUTPUT"));
    // Late retained output arrives AFTER the print-once commit.
    model.apply(&output_batch(
        "parent",
        1,
        "job-1",
        "parent",
        json!([{ "at": 0, "text": "LATE-OUTPUT\n", "channel": "stdout" }]),
        None,
    ));
    let after_batch = model.peek_commits(200);
    assert!(
        !after_batch
            .iter()
            .flat_map(|block| &block.lines)
            .any(|line| line.to_string().contains("LATE-OUTPUT")),
        "the automatic print-once path never reprints the history"
    );
    model.request_expand();
    let expanded = minimal_text(&mut model);
    assert_eq!(
        count(&expanded, "LATE-OUTPUT"),
        1,
        "the explicit user-requested append carries the late retained bytes once: {expanded}"
    );
    assert!(
        expanded.contains("后台观察输出"),
        "the appended detail names its source honestly: {expanded}"
    );
}

#[test]
fn minimal_has_no_fabricated_surface_for_an_unregistered_job() {
    // Honest reachability: with no durable registration there is no tool
    // result, so Minimal prints nothing (no false pointer, no invented
    // status). The shared presentation model still carries the provisional
    // unknown-relation node (so `/expand` has no stale/fabricated card).
    let mut model = TimelineModel::new();
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    model.apply(&chat_start("parent", 1));
    model.apply(&output_batch(
        "parent",
        1,
        "job-unregistered",
        "parent",
        json!([{ "at": 0, "text": "UNREGISTERED\n", "channel": "stdout" }]),
        None,
    ));
    assert!(
        !model
            .peek_commits(200)
            .iter()
            .flat_map(|block| &block.lines)
            .any(|line| line.to_string().contains("UNREGISTERED")),
        "no fabricated Minimal row"
    );
    assert_eq!(nodes(&model, FullscreenNodeKind::JobOutput).len(), 1);
}

#[test]
fn a_registration_reconciles_a_provisional_node_even_when_the_call_exists() {
    // The call event is already folded; a live batch arrives BEFORE its durable
    // registration, so the relation is honestly unknown (standalone task node).
    // The later registration proves the exact callId and merges it in place.
    let mut model = TimelineModel::new();
    model.apply(&chat_start("parent", 1));
    model.apply(&tool_call(1, 1, 1, "call-1"));
    model.apply(&output_batch(
        "parent",
        1,
        "job-1",
        "parent",
        json!([{ "at": 0, "text": "BEFORE-REG\n", "channel": "stdout" }]),
        None,
    ));
    assert_eq!(nodes(&model, FullscreenNodeKind::JobOutput).len(), 1);
    model.apply(&job_registered(2, "job-1", "parent", "call-1"));
    assert_eq!(
        nodes(&model, FullscreenNodeKind::JobOutput).len(),
        0,
        "the proven relation merges the provisional node into the ONE execution"
    );
    let node = tool_node(&model, "call-1");
    assert_eq!(node.linked_job_ids(), ["job-1".to_string()]);
    assert!(section_copies(node).contains(&"BEFORE-REG".to_string()));
}

#[test]
fn raw_error_identity_is_retained_on_the_execution_node() {
    // the event-level `{ name, code }` is a raw durable fact. It is
    // retained verbatim for the detail surface (owns the final grammar) and
    // never fabricated when absent.
    let mut model = TimelineModel::new();
    model.apply(&chat_start("parent", 1));
    model.apply(&tool_call(1, 1, 1, "call-err"));
    let mut result = durable(
        2,
        kind::TOOL_RESULT,
        json!({
            "turn": 1, "step": 1, "name": "bash", "callId": "call-err",
            "isError": true,
            "rawContent": [{ "type": "text", "text": "denied" }],
            "errorName": "ToolDenied",
            "errorCode": "E_DENIED",
            "view": { "card": "terminal", "title": "bash call-err", "output": "denied" },
        }),
    );
    result.time = Some(1_000.0);
    model.apply(&result);
    let node = tool_node(&model, "call-err");
    assert_eq!(
        node.result_error_identity(),
        Some(("ToolDenied", "E_DENIED"))
    );
    assert_eq!(node.result_is_error(), Some(true));
}

#[test]
fn minimal_expand_is_discoverable_when_the_card_fit_at_print_time() {
    // Lease detail: the primary result may fit at print time yet
    // acquire retained output later. Discoverability must not depend on the
    // old tool_view_is_expandable=true snapshot.
    let mut model = TimelineModel::new();
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    model.apply(&chat_start("parent", 1));
    model.apply(&durable(
        1,
        kind::TOOL_CALL,
        json!({
            "turn": 1, "step": 1, "callId": "call-1", "name": "bash",
            "view": { "card": "generic", "title": "probe" },
        }),
    ));
    model.apply(&job_registered(2, "job-1", "parent", "call-1"));
    let mut result = durable(
        3,
        kind::TOOL_RESULT,
        json!({
            "turn": 1, "step": 1, "name": "bash", "callId": "call-1",
            "isError": false,
            "view": { "card": "generic", "title": "probe",
                      "content": [{ "type": "text", "text": "short result" }] },
        }),
    );
    result.time = Some(1_000.0);
    model.apply(&result);
    let printed = minimal_text(&mut model);
    // Default prints one action title; the (short) body is behind the
    // real /expand entry, so discoverability never depends on a fit-time
    // `tool_view_is_expandable` snapshot.
    assert!(
        printed.contains("/expand") && !printed.contains("short result"),
        "collapsed card must still advertise the real expansion entry: {printed}"
    );
    // The batch arrives after the print-once commit.
    model.apply(&output_batch(
        "parent",
        1,
        "job-1",
        "parent",
        json!([{ "at": 0, "text": "LATE-OUTPUT\n", "channel": "stdout" }]),
        None,
    ));
    model.request_expand();
    let expanded = minimal_text(&mut model);
    assert!(
        expanded.contains("short result"),
        "the expansion keeps the canonical body: {expanded}"
    );
    assert_eq!(
        count(&expanded, "LATE-OUTPUT"),
        1,
        "the existing explicit expansion path reaches the late bytes once: {expanded}"
    );
}

#[test]
fn minimal_expand_never_targets_a_same_id_node_after_a_reset() {
    let mut model = TimelineModel::new();
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    model.apply(&chat_start("session-a", 1));
    model.apply(&tool_call(1, 1, 1, "call-1"));
    model.apply(&job_registered(2, "job-1", "session-a", "call-1"));
    model.apply(&tool_result(3, 1, 1, "call-1", "short result\n", 1_000.0));
    let _ = minimal_text(&mut model);
    // A new session rebuilds the presentation model (node ids restart) and
    // clears the expandable record: no same-id occurrence may be targeted.
    model.reset_session_projection();
    model.apply(&chat_start("session-b", 2));
    model.request_expand();
    assert!(
        !model
            .peek_commits(200)
            .iter()
            .flat_map(|block| &block.lines)
            .any(|line| {
                let text = line.to_string();
                text.contains("short result") || text.contains("call-1")
            }),
        "no append may resolve an old identity against a new session"
    );
}
