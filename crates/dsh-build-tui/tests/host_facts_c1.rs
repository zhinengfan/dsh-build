//! host-facts rendering acceptance tests (change
//! `docs/architecture.md`; fixtures are the
//! - a failed tool card renders ONE raw `error.reason` row — and no row (no
//!   fabricated empty line) when the host sent none;
//! - a promoted (`promoteOnTimeout`) bash result renders the localized
//!   moved-to-background hint from the STRUCTURED durable job relation (the
//!   settlement's real finishedAt outlives the canonical result) in both the
//!   live generic-view shape and the replay terminal-view shape — never from
//!   result/view text (a result without a job relation renders no hint);
//! - the `image/offload` event renders a dim offloaded marker naming the
//!   target (with the resolved attachment names), the terminal
//!   `IMAGE_OFFLOAD_REQUIRED` turn error renders the human phrase with the
//!   offload count, and the deferred `user_message_update` updates the
//!   Fullscreen user bubble in place;
//! - a manual-shell background/promoted receipt renders the same hint.

use serde_json::json;

use dsh_build_tui::dto::PresentationEvent;
use dsh_build_tui::fullscreen::FullscreenNodeKind;
use dsh_build_tui::tui::TimelineModel;

fn ev(seq: u32, kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn minimal_model() -> TimelineModel {
    let mut model = TimelineModel::new();
    model.apply(&ev(u32::MAX, "screen_mode", json!({ "mode": "minimal" })).with_control(true));
    model
}

fn committed_text(model: &mut TimelineModel) -> String {
    // take_commits' argument is the wrap WIDTH — keep it wide so assertions
    // match logical rows, not character-wrapped fragments.
    model
        .take_commits(200)
        .iter()
        .map(|block| {
            block
                .lines
                .iter()
                .map(|line| line.to_string())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

// 事实 1：失败卡的 error.reason 行（A-evidence fact1-deny-reason.json）

#[test]
fn failed_card_renders_reason_row_when_present_and_none_when_absent() {
    // deny path: the durable tool/result carries
    // error { name, code, reason } — the projection forwards `reason`; the
    // card renders exactly one localized reason row.
    let mut model = minimal_model();
    model.apply(&ev(
        1,
        "tool_call",
        json!({ "name": "bash", "callId": "c1", "view": { "card": "terminal", "title": "bash" } }),
    ));
    model.apply(&ev(
        2,
        "tool_result",
        json!({
            "name": "bash",
            "callId": "c1",
            "view": {
                "card": "generic",
                "title": "bash",
                "content": [{ "type": "text", "text": "Error: blocked by probe policy" }],
            },
            "error": true,
            "reason": "exact scope was not authorized (probe raw user-facing reason)",
        }),
    ));
    let text = committed_text(&mut model);
    assert!(
        text.contains("原因 · exact scope was not authorized (probe raw user-facing reason)"),
        "the deny reason must render as its own row; got:\n{text}"
    );
    assert_eq!(
        text.matches("原因 · ").count(),
        1,
        "exactly one reason row (有则一行)"
    );

    // Synthetic failure path (fact1-scheduler-prepare-failure.json):
    // isError with error { name, code } and NO reason — no reason row may be
    // fabricated (无则不占行、不造空串).
    let mut model = minimal_model();
    model.apply(&ev(
        1,
        "tool_call",
        json!({ "name": "bash", "callId": "c2", "view": { "card": "terminal", "title": "bash" } }),
    ));
    model.apply(&ev(
        2,
        "tool_result",
        json!({
            "name": "bash",
            "callId": "c2",
            "view": {
                "card": "generic",
                "title": "bash",
                "content": [{ "type": "text", "text": "The tool call was interrupted after it was recorded, but no result was durably recorded." }],
            },
            "error": true,
        }),
    ));
    let text = committed_text(&mut model);
    assert!(
        !text.contains("原因 ·"),
        "a reason-less failure must not render a reason row; got:\n{text}"
    );
}

#[test]
fn promoted_result_renders_background_hint_from_the_durable_job_relation() {
    // Real durable content, verbatim from fact2-promote-model-path.json. The
    // marker text is ORDINARY result text: it never fabricates a job id.
    let durable_text = "HOST_FACTS_PROMOTE\n[still running after 500ms; moved to background job bash-1]\nThe command keeps running in the background. You will be notified when it finishes; read newer output with job_output, stop it with job_kill.";

    // Replay shape: presentBashResult routes the promoted result through the
    // terminal branch (marker inside view.output). The hint comes from the
    // durable job relation, not from sniffing that text.
    let mut model = TimelineModel::new();
    model.apply(&ev(
        1,
        "tool_call",
        json!({ "name": "bash", "callId": "b1", "view": { "card": "terminal", "title": "bash" } }),
    ));
    model.apply(&ev(
        2,
        "job_registered",
        json!({
            "jobId": "bash-1", "owner": "parent", "kind": "bash",
            "label": "echo HOST_FACTS_PROMOTE; sleep 30", "startedAt": 100.0,
            "toolCall": { "callId": "b1", "rootCallId": "b1" }
        }),
    ));
    let mut result = ev(
        3,
        "tool_result",
        json!({
            "name": "bash",
            "callId": "b1",
            "view": { "card": "terminal", "title": "echo HOST_FACTS_PROMOTE; sleep 30", "output": durable_text, "exitCode": 0 },
        }),
    );
    result.time = Some(1_000.0);
    model.apply(&result);
    // a registered job that is still non-terminal when the canonical
    // result folds IS the promoted/background case (the call stopped waiting
    // while the job continued). The hint names the real durable jobId; the
    // later settlement supplies its outcome.
    let node = model
        .fullscreen()
        .nodes()
        .iter()
        .find(|node| node.call_id.as_deref() == Some("b1"))
        .expect("tool node");
    assert_eq!(node.promoted_job.as_deref(), Some("bash-1"));
    model.apply(&ev(
        4,
        "job_settled",
        json!({
            "jobId": "bash-1", "owner": "parent", "kind": "bash",
            "label": "echo HOST_FACTS_PROMOTE; sleep 30",
            "startedAt": 100.0, "finishedAt": 2_000.0,
            "status": "completed", "cause": "producer", "producerReported": true,
            "toolCall": { "callId": "b1", "rootCallId": "b1" }
        }),
    ));
    let node = model
        .fullscreen()
        .nodes()
        .iter()
        .find(|node| node.call_id.as_deref() == Some("b1"))
        .expect("tool node");
    assert_eq!(
        node.promoted_job.as_deref(),
        Some("bash-1"),
        "the job finished after the call result → a real background continuation"
    );
    let viewport = model.fullscreen_mut().viewport(120, 40);
    let text = viewport
        .rows
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        text.contains("已转后台（job bash-1）"),
        "the replay (terminal-view) shape renders the hint from the relation; got:\n{text}"
    );

    // The SAME terminal view with NO durable job relation renders NO hint:
    // result text alone (even containing the marker) never fabricates one.
    let mut model = TimelineModel::new();
    model.apply(&ev(
        1,
        "tool_call",
        json!({ "name": "bash", "callId": "b2", "view": { "card": "terminal", "title": "bash" } }),
    ));
    model.apply(&ev(
        2,
        "tool_result",
        json!({
            "name": "bash",
            "callId": "b2",
            "view": { "card": "terminal", "title": "echo HOST_FACTS_PROMOTE; sleep 30", "output": durable_text, "exitCode": 0 },
        }),
    ));
    let viewport = model.fullscreen_mut().viewport(120, 40);
    let text = viewport
        .rows
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !text.contains("已转后台"),
        "a result without a durable job relation renders no hint; got:\n{text}"
    );

    // Live shape: the in-memory `value` was present, so the host presented a
    // generic fenced-console card; the same durable relation produces the
    // same hint.
    let mut model = TimelineModel::new();
    model.apply(&ev(
        1,
        "tool_call",
        json!({ "name": "bash", "callId": "b3", "view": { "card": "terminal", "title": "bash" } }),
    ));
    model.apply(&ev(
        2,
        "job_registered",
        json!({
            "jobId": "bash-1", "owner": "parent", "kind": "bash",
            "label": "echo HOST_FACTS_PROMOTE; sleep 30", "startedAt": 100.0,
            "toolCall": { "callId": "b3", "rootCallId": "b3" }
        }),
    ));
    let mut result = ev(
        3,
        "tool_result",
        json!({
            "name": "bash",
            "callId": "b3",
            "view": {
                "card": "generic",
                "title": "bash",
                "content": [{ "type": "text", "text": format!("```console\n{durable_text}\n```") }],
            },
        }),
    );
    result.time = Some(1_000.0);
    model.apply(&result);
    model.apply(&ev(
        4,
        "job_settled",
        json!({
            "jobId": "bash-1", "owner": "parent", "kind": "bash",
            "label": "echo HOST_FACTS_PROMOTE; sleep 30",
            "startedAt": 100.0, "finishedAt": 2_000.0,
            "status": "completed", "cause": "producer", "producerReported": true,
            "toolCall": { "callId": "b3", "rootCallId": "b3" }
        }),
    ));
    let viewport = model.fullscreen_mut().viewport(120, 40);
    let text = viewport
        .rows
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        text.contains("已转后台（job bash-1）"),
        "the live (generic-view) shape renders the same relation-derived hint; got:\n{text}"
    );
}

// 事实 3：image/offload 标记与 IMAGE_OFFLOAD_REQUIRED 人话文案

#[test]
fn image_offload_event_renders_target_marker() {
    // Real event shape: `{ targets: [{ seq: 8, imageIndexes: [0] }] }`, plus
    // the projector's derived `resolved` attachment-name annotation.
    let mut model = minimal_model();
    model.apply(&ev(
        16,
        "image_offload",
        json!({
            "targets": [{ "seq": 8, "imageIndexes": [0] }],
            "resolved": [{ "seq": 8, "names": ["first.png"] }],
        }),
    ));
    let text = committed_text(&mut model);
    assert!(
        text.contains("图片已卸载（预算）"),
        "the offload event must render the localized offloaded marker; got:\n{text}"
    );
    assert!(
        text.contains("消息 seq 8 · 图 0"),
        "the target's seq and image index must be shown verbatim; got:\n{text}"
    );
    assert!(
        text.contains("· first.png"),
        "the resolved attachment names ride the marker row (Minimal's only surface for the name); got:\n{text}"
    );
}

#[test]
fn deferred_user_message_update_rewrites_the_user_bubble_in_place() {
    // Host-facts (MAJOR-1 fix): an image offload that lands after
    // the user bubble was projected sends a `user_message_update` control
    // event. Fullscreen updates the EXISTING User node for that seq — never
    // a second bubble (a user_message re-delivery would append one).
    let mut model = TimelineModel::new(); // default Fullscreen
    model.apply(&ev(
        8,
        "user_message",
        json!({ "content": "look at these[Image 1][Image 2]" }),
    ));
    let before = model
        .presentation()
        .nodes()
        .iter()
        .filter(|node| node.kind == FullscreenNodeKind::User)
        .map(|node| node.body.clone())
        .collect::<Vec<_>>();
    assert_eq!(before, vec!["look at these[Image 1][Image 2]".to_string()]);

    model.apply(
        &ev(
            u32::MAX,
            "user_message_update",
            json!({
                "seq": 8,
                "content": "look at these[Image 1 · 已卸载 · first.png][Image 2]",
            }),
        )
        .with_control(true),
    );
    let after = model
        .presentation()
        .nodes()
        .iter()
        .filter(|node| node.kind == FullscreenNodeKind::User)
        .map(|node| node.body.clone())
        .collect::<Vec<_>>();
    assert_eq!(
        after,
        vec!["look at these[Image 1 · 已卸载 · first.png][Image 2]".to_string()],
        "the update rewrites the existing bubble in place (still exactly one User node)"
    );
}

#[test]
fn image_offload_control_can_arrive_before_its_user_message() {
    let mut model = TimelineModel::new();
    let update = ev(
        u32::MAX,
        "user_message_update",
        json!({ "seq": 8, "content": "[Image #1 · offloaded] oo" }),
    )
    .with_control(true);
    let user = ev(
        8,
        "user_message",
        json!({
            "content": "[Image #1] oo",
            "raw": { "content": [
                { "type": "image" },
                { "type": "text", "text": "[Image #1] oo" },
            ] },
        }),
    );
    model.apply(&update);
    assert_eq!(model.applied_seq(), None);
    model.apply(&user);
    let messages: Vec<_> = model
        .presentation()
        .nodes()
        .iter()
        .filter(|node| node.kind == FullscreenNodeKind::User)
        .map(|node| node.body.as_str())
        .collect();
    assert_eq!(messages, ["[Image #1 · offloaded] oo"]);
    assert_eq!(model.prompt_history(), ["[Image #1] oo"]);
    assert_eq!(model.applied_seq(), Some(8));

    model.reset_session_projection_for_test();
    model.apply(&update);
    model.reset_session_projection_for_test();
    model.apply(&user);
    assert_eq!(model.presentation().nodes()[0].body, "[Image #1] oo");
}

#[test]
fn image_offload_required_turn_error_renders_human_phrase() {
    // Terminal shape (fact3-offload-terminal.json): turn/end reason.error
    // with code + offloadImages + the provider message.
    let mut model = minimal_model();
    model.apply(&ev(1, "turn", json!({ "turn": 1 })));
    model.apply(&ev(
        2,
        "turn",
        json!({
            "turn": 1,
            "reason": {
                "kind": "error",
                "error": {
                    "message": "HOST_FACTS_PROBE: request images exceed the route budget; 1 more oldest occurrence(s) must be offloaded.",
                    "code": "IMAGE_OFFLOAD_REQUIRED",
                    "offloadImages": 1,
                },
            },
        }),
    ));
    let text = committed_text(&mut model);
    assert!(
        text.contains("图片超出请求预算"),
        "IMAGE_OFFLOAD_REQUIRED must render the human budget phrase; got:\n{text}"
    );
    assert!(
        text.contains("还需 1 张"),
        "the offloadImages count must feed the actionable sentence; got:\n{text}"
    );
    assert!(
        text.contains("request images exceed the route budget"),
        "the provider message stays as the detail; got:\n{text}"
    );
}

// 手工 `!` 路径：promoted / 后台收据的 shell 块提示行

#[test]
fn shell_block_with_job_id_renders_background_hint() {
    // The plugin records a promoted foreground result (and an explicit
    // background start) with the same `background: true` + `jobId` meta
    // shape (host-facts); the shell block renders the same hint as the
    // tool card.
    let mut model = minimal_model();
    model.apply(&ev(
        3,
        "dsh-build/shell",
        json!({
            "version": 1,
            "executionId": "shell-1",
            "submissionId": "sub-1",
            "command": "echo HOST_FACTS_PROMOTE; sleep 30",
            "cwd": "/tmp/probe",
            "state": "success",
            "seq": 3,
            "background": true,
            "jobId": "bash-2",
            "timedOut": true,
        }),
    ));
    let text = committed_text(&mut model);
    assert!(
        text.contains("已转后台（job bash-2）"),
        "the shell block must render the background hint with the job id; got:\n{text}"
    );
    assert!(
        text.contains("(timed out)"),
        "the promotion reason stays visible as the timed-out flag; got:\n{text}"
    );
}
