//! reverse-order provisional-job merge regression.
//!
//! A `job_output` batch may reach the TUI before the ManualShell success
//! receipt that names its `jobId`. The batch must remain visible as the honest
//! provisional task node until the Shell receipt arrives; then the SAME
//! execution must converge into the one Shell node: no orphan JobOutput, no
//! duplicated stdout, no stale `running` status, and selection/Viewer identity
//! must follow the merge.
//!
//! The clean `04cb325` tree fails the first test: `link_shell_job` wrote the
//! job mapping before `link_job_to_node` could see the provisional node, so
//! `merge_execution_into` was skipped and the two nodes survived. These are
//! public-DTO producer-shaped fixtures, not renderer snapshots.

use dsh_build_tui::dto::{PresentationEvent, kind};
use dsh_build_tui::fullscreen::{FullscreenNode, FullscreenNodeKind, JobAssociation};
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
            "toolCall": { "callId": call_id, "rootCallId": call_id },
            "detail": detail,
        }),
    )
}

fn output_batch(
    session: &str,
    generation: u64,
    job_id: &str,
    owner: &str,
    text: &str,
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
        "chunks": [{ "at": 0, "text": text, "channel": "stdout" }],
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

/// A real `dsh-build/shell` background-start receipt. `state: success` means
/// the launch was accepted; it is not a completed job.
fn shell_receipt(
    seq: u32,
    execution_id: &str,
    job_id: &str,
    command: &str,
    state: &str,
) -> PresentationEvent {
    durable(
        seq,
        "dsh-build/shell",
        json!({
            "version": 1,
            "executionId": execution_id,
            "submissionId": format!("sub-{execution_id}"),
            "command": command,
            "cwd": "/tmp/probe",
            "state": state,
            "seq": seq,
            "background": true,
            "jobId": job_id,
        }),
    )
}

fn nodes_of(model: &TimelineModel, node_kind: FullscreenNodeKind) -> Vec<&FullscreenNode> {
    model
        .fullscreen()
        .nodes()
        .iter()
        .filter(|node| node.kind == node_kind)
        .collect()
}

fn count(haystack: &str, needle: &str) -> usize {
    haystack.match_indices(needle).count()
}

fn lines_text(lines: &[ratatui::text::Line<'static>]) -> String {
    lines
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn terminal_status(row: &str) -> bool {
    row.contains("Job stopped") || row.contains("后台任务已终止")
}

#[test]
fn provisional_output_before_shell_receipt_merges_into_one_shell_node() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start("parent", 1));
    model.apply(&job_registered(1, "job-shell", "parent", "shell-1"));
    // Producer order: the output batch is delivered before the ManualShell
    // success receipt that names the jobId.
    model.apply(&output_batch(
        "parent",
        1,
        "job-shell",
        "parent",
        "early-output\n",
        13,
        None,
    ));
    let provisional_id = {
        let provisional = nodes_of(&model, FullscreenNodeKind::JobOutput);
        assert_eq!(
            provisional.len(),
            1,
            "the honest provisional node is visible"
        );
        assert_eq!(nodes_of(&model, FullscreenNodeKind::Shell).len(), 0);
        provisional[0].id
    };

    // Select and open the provisional node before the late receipt; the
    // existing Viewer/selection migration must carry the same execution.
    model.fullscreen_mut().viewport(120, 36);
    model.fullscreen_mut().jump_end();
    assert_eq!(
        model.fullscreen().selected_id(),
        Some(provisional_id),
        "provisional task node selected"
    );
    model.fullscreen_mut().open_viewer();
    assert!(model.fullscreen().viewer().is_some());

    model.apply(&shell_receipt(
        2,
        "shell-1",
        "job-shell",
        "echo early &",
        "success",
    ));

    assert_eq!(
        nodes_of(&model, FullscreenNodeKind::JobOutput).len(),
        0,
        "the provisional node is merged, not orphaned"
    );
    let shell_id;
    let shell_body;
    let shell_sections;
    {
        let shells = nodes_of(&model, FullscreenNodeKind::Shell);
        assert_eq!(shells.len(), 1, "one primary Shell execution");
        let shell = shells[0];
        assert_eq!(shell.job_association(), Some(JobAssociation::Shell));
        assert_eq!(shell.linked_job_ids(), ["job-shell".to_string()]);
        assert_eq!(shell.execution_call_id(), Some("shell-1"));
        shell_id = shell.id;
        shell_body = shell.body.clone();
        shell_sections = shell.execution_sections().to_vec();
    }
    assert_eq!(
        shell_id,
        model.fullscreen().selected_id().unwrap_or_default(),
        "selection moved to the primary node"
    );
    let viewer_node_id = model
        .fullscreen()
        .viewer()
        .expect("viewer stays open")
        .node_id;
    assert_eq!(
        viewer_node_id, shell_id,
        "Viewer follows the merged identity"
    );

    let viewer_text = lines_text(&model.fullscreen_mut().viewer_lines(80, 20));
    assert_eq!(
        count(&viewer_text, "early-output"),
        1,
        "retained output appears exactly once in the Viewer: {viewer_text}"
    );
    let copy = model
        .fullscreen()
        .viewer_copy_text()
        .expect("viewer copy source");
    assert_eq!(
        count(&copy, "early-output"),
        1,
        "whole-block copy keeps the retained bytes once: {copy}"
    );
    assert_eq!(
        count(&shell_body, "early-output"),
        1,
        "the Shell body keeps the retained bytes once: {shell_body}"
    );
    let section_bytes: usize = shell_sections
        .iter()
        .flat_map(|section| section.lines.iter())
        .filter_map(|line| line.copy.as_deref())
        .map(|line| count(line, "early-output"))
        .sum();
    assert_eq!(section_bytes, 1, "one retained copy line for one chunk");

    model.apply(&job_settled(
        3,
        "job-shell",
        "parent",
        "shell-1",
        "killed",
        "signal: SIGTERM; cancelled from dsh-build TUI",
        1_000.0,
    ));
    let shells = nodes_of(&model, FullscreenNodeKind::Shell);
    let shell = shells[0];
    assert_eq!(shell.job_status(), Some("killed"));
    assert!(
        shell
            .execution_rows()
            .iter()
            .any(|row| terminal_status(row)),
        "truthful terminal status row: {:?}",
        shell.execution_rows()
    );
    assert!(
        !shell.title.contains("Job running"),
        "no stale running title survives: {}",
        shell.title
    );
    assert!(
        shell
            .execution_rows()
            .iter()
            .all(|row| !row.contains("Job running")),
        "no stale running row survives: {:?}",
        shell.execution_rows()
    );

    // Shell is deliberately non-foldable; the e-toggle is a guarded no-op.
    model.fullscreen_mut().toggle_selected_fold();
    let shells = nodes_of(&model, FullscreenNodeKind::Shell);
    let shell = shells[0];
    assert!(
        !shell.collapsed,
        "Shell default unfolded / e no-op preserved"
    );
}

#[test]
fn settlement_before_shell_receipt_keeps_terminal_status_and_one_node() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start("parent", 1));
    model.apply(&job_registered(1, "job-late", "parent", "shell-late"));
    // The batch already carries the terminal settlement; the Shell receipt is
    // genuinely late. The merge must still converge and keep the status.
    model.apply(&output_batch(
        "parent",
        1,
        "job-late",
        "parent",
        "late-output\n",
        12,
        Some(json!({
            "status": "killed",
            "cause": "producer",
            "detail": "signal: SIGTERM",
            "startedAt": 100.0,
            "finishedAt": 200.0,
        })),
    ));
    assert_eq!(
        nodes_of(&model, FullscreenNodeKind::JobOutput).len(),
        1,
        "settled provisional node before the receipt"
    );

    model.apply(&shell_receipt(
        2,
        "shell-late",
        "job-late",
        "sleep 60 &",
        "success",
    ));
    assert_eq!(nodes_of(&model, FullscreenNodeKind::JobOutput).len(), 0);
    let shells = nodes_of(&model, FullscreenNodeKind::Shell);
    assert_eq!(shells.len(), 1);
    let shell = shells[0];
    assert_eq!(shell.job_status(), Some("killed"));
    assert_eq!(shell.job_detail(), Some("signal: SIGTERM"));
    assert_eq!(count(&shell.body, "late-output"), 1);
    assert!(
        shell
            .execution_rows()
            .iter()
            .any(|row| terminal_status(row)),
        "terminal status after late receipt: {:?}",
        shell.execution_rows()
    );
    assert!(
        !shell.title.contains("Job running") && !shell.body.contains("Job running"),
        "no stale running state"
    );
}

#[test]
fn foreign_scope_output_never_merges_or_duplicates_local_shell() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start("parent", 1));
    model.apply(&job_registered(1, "job-local", "parent", "shell-local"));
    model.apply(&shell_receipt(
        2,
        "shell-local",
        "job-local",
        "echo local &",
        "success",
    ));
    // A foreign session/generation batch is rejected by the existing identity
    // guard; it must not create a provisional node or alter the local Shell.
    model.apply(&output_batch(
        "foreign",
        99,
        "job-foreign",
        "foreign",
        "foreign-output\n",
        15,
        None,
    ));
    assert_eq!(nodes_of(&model, FullscreenNodeKind::Shell).len(), 1);
    assert_eq!(
        nodes_of(&model, FullscreenNodeKind::JobOutput).len(),
        0,
        "foreign batch is not a local execution"
    );
    let shells = nodes_of(&model, FullscreenNodeKind::Shell);
    let shell = shells[0];
    assert_eq!(shell.linked_job_ids(), ["job-local".to_string()]);
    assert_eq!(count(&shell.body, "foreign-output"), 0);
    assert_eq!(count(&shell.body, "Job output"), 0);
}

#[test]
fn separate_jobs_are_not_cross_merged_by_the_shell_receipt() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start("parent", 1));
    model.apply(&job_registered(1, "job-a", "parent", "shell-a"));
    model.apply(&job_registered(2, "job-b", "parent", "shell-b"));
    model.apply(&output_batch(
        "parent",
        1,
        "job-a",
        "parent",
        "output-a\n",
        9,
        None,
    ));
    model.apply(&output_batch(
        "parent",
        1,
        "job-b",
        "parent",
        "output-b\n",
        9,
        None,
    ));
    assert_eq!(nodes_of(&model, FullscreenNodeKind::JobOutput).len(), 2);

    model.apply(&shell_receipt(3, "shell-a", "job-a", "echo a &", "success"));
    assert_eq!(nodes_of(&model, FullscreenNodeKind::Shell).len(), 1);
    assert_eq!(
        nodes_of(&model, FullscreenNodeKind::JobOutput).len(),
        1,
        "the exact other job remains its own provisional execution"
    );
    let shell_nodes = nodes_of(&model, FullscreenNodeKind::Shell);
    let shell = shell_nodes[0];
    assert_eq!(shell.linked_job_ids(), ["job-a".to_string()]);
    assert_eq!(count(&shell.body, "output-a"), 1);
    assert_eq!(count(&shell.body, "output-b"), 0);
    let other_nodes = nodes_of(&model, FullscreenNodeKind::JobOutput);
    let other = other_nodes[0];
    assert_eq!(other.linked_job_ids(), ["job-b".to_string()]);
    assert_eq!(count(&other.body, "output-b"), 1);
}

/// Output precedes the shell receipt and the job later settles as killed.
#[test]
fn output_before_shell_receipt_converges_to_one_shell() {
    let session = "session-fixture";
    let job_id = "bash-fixture";
    let call_id = "shell-fixture";
    let mut model = TimelineModel::new();
    model.apply(&chat_start(session, 1));
    model.apply(&durable(
        9,
        kind::JOB_REGISTERED,
        json!({
            "jobId": job_id,
            "owner": session,
            "kind": "bash",
            "label": "echo sample1 && sleep 40",
            "startedAt": 1000.0,
            "toolCall": { "callId": call_id, "rootCallId": call_id },
        }),
    ));
    model.apply(&control(
        kind::JOB_OUTPUT,
        json!({
            "sessionId": session,
            "generation": 1,
            "jobId": job_id,
            "jobOwner": session,
            "jobKind": "bash",
            "jobLabel": "echo sample1 && sleep 40",
            "chunks": [{ "at": 0, "text": "sample1\n", "channel": "stdout" }],
            "fromTotal": 0,
            "toTotal": 8,
            "lossy": false,
            "channels": ["stdout"],
        }),
    ));
    assert_eq!(
        nodes_of(&model, FullscreenNodeKind::JobOutput).len(),
        1,
        "the real output batch is visible before the Shell receipt"
    );
    assert_eq!(nodes_of(&model, FullscreenNodeKind::Shell).len(), 0);

    model.apply(&durable(
        10,
        "dsh-build/shell",
        json!({
            "version": 1,
            "executionId": call_id,
            "submissionId": "submission-fixture",
            "command": "echo sample1 && sleep 40",
            "cwd": "/workspace/project",
            "state": "success",
            "seq": 10,
            "background": true,
            "jobId": job_id,
        }),
    ));
    assert_eq!(
        nodes_of(&model, FullscreenNodeKind::JobOutput).len(),
        0,
        "the real provisional node converges into the Shell"
    );
    let shells = nodes_of(&model, FullscreenNodeKind::Shell);
    assert_eq!(shells.len(), 1);
    assert_eq!(shells[0].execution_call_id(), Some(call_id));
    assert_eq!(shells[0].linked_job_ids(), [job_id.to_string()]);
    let chunks = shells[0].observed_chunks();
    assert_eq!(chunks.len(), 1, "one retained chunk");
    assert_eq!(chunks[0].text, "sample1\n", "exact producer bytes");
    let section_copies: usize = shells[0]
        .execution_sections()
        .iter()
        .flat_map(|section| section.lines.iter())
        .filter_map(|line| line.copy.as_deref())
        .map(|line| count(line, "sample1"))
        .sum();
    assert_eq!(section_copies, 1, "exact bytes retained once");

    model.apply(&durable(
        11,
        kind::JOB_SETTLED,
        json!({
            "jobId": job_id,
            "owner": session,
            "kind": "bash",
            "label": "echo sample1 && sleep 40",
            "startedAt": 1000.0,
            "finishedAt": 6741.0,
            "status": "killed",
            "cause": "kill",
            "producerReported": true,
            "detail": "signal: SIGTERM; cancelled from dsh-build TUI",
            "toolCall": { "callId": call_id, "rootCallId": call_id },
        }),
    ));
    let shells = nodes_of(&model, FullscreenNodeKind::Shell);
    assert_eq!(shells.len(), 1);
    let shell = shells[0];
    assert_eq!(shell.job_status(), Some("killed"));
    assert_eq!(
        shell.job_detail(),
        Some("signal: SIGTERM; cancelled from dsh-build TUI")
    );
    assert!(
        shell
            .execution_rows()
            .iter()
            .any(|row| terminal_status(row)),
        "truthful terminal row: {:?}",
        shell.execution_rows()
    );
    assert!(
        !shell.title.contains("Job running")
            && shell
                .execution_rows()
                .iter()
                .all(|row| !row.contains("Job running")),
        "no stale running state"
    );
    assert_eq!(
        nodes_of(&model, FullscreenNodeKind::JobOutput).len(),
        0,
        "still exactly one primary execution after settlement"
    );
}
