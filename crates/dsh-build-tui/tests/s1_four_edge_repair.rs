//! four-edge repair — behavior-visible regressions for the final547
//! independent report's F-A//findings. Synthetic presentation events and
//! public copy/snapshot APIs only; no provider/PTY.
//!
//! The file was written to compile unchanged against the 54773e2 tree for its
//! original old-red / new-green evidence. The observer-collapse
//! change updates the affected one-document case to expand explicitly; that
//! change carries its own red/green log.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use dsh_build_tui::dto::{PresentationEvent, kind};
use dsh_build_tui::fullscreen::{FullscreenNode, FullscreenNodeKind};
use dsh_build_tui::tui::TimelineModel;
use serde_json::{Value, json};

fn durable(seq: u32, name: &str, payload: Value) -> PresentationEvent {
    PresentationEvent::new(seq, name, payload)
}

fn control(name: &str, payload: Value) -> PresentationEvent {
    PresentationEvent::new(u32::MAX, name, payload).with_control(true)
}

fn chat(session: &str, generation: u64) -> PresentationEvent {
    control(
        kind::CHAT_START,
        json!({ "sessionId": session, "generation": generation, "cwd": "/tmp" }),
    )
}

fn call(seq: u32, turn: u32, step: u32, id: &str) -> PresentationEvent {
    durable(
        seq,
        kind::TOOL_CALL,
        json!({
            "turn": turn, "step": step, "callId": id, "name": "bash",
            "arguments": "{\"command\":\"probe\"}",
            "view": { "card": "terminal", "title": format!("bash {id}") },
        }),
    )
}

fn result(seq: u32, turn: u32, step: u32, id: &str, output: &str) -> PresentationEvent {
    let mut event = durable(
        seq,
        kind::TOOL_RESULT,
        json!({
            "turn": turn, "step": step, "name": "bash", "callId": id,
            "isError": false,
            "rawContent": [{ "type": "text", "text": output }],
            "rawMeta": { "exitCode": 0 },
            "view": { "card": "terminal", "title": format!("bash {id}"), "output": output },
        }),
    );
    event.time = Some(1_000.0);
    event
}

fn generic_result(seq: u32, turn: u32, step: u32, id: &str, document: Value) -> PresentationEvent {
    let mut event = durable(
        seq,
        kind::TOOL_RESULT,
        json!({
            "turn": turn, "step": step, "name": "bash", "callId": id,
            "isError": false,
            "rawContent": [{ "type": "text", "text": "RAW-FACT" }],
            "rawMeta": { "exitCode": 0 },
            "view": { "card": "generic", "title": format!("bash {id}"), "content": document },
        }),
    );
    event.time = Some(1_000.0);
    event
}

fn reg(seq: u32, job: &str, id: &str) -> PresentationEvent {
    durable(
        seq,
        kind::JOB_REGISTERED,
        json!({
            "jobId": job, "owner": "parent", "kind": "bash",
            "label": format!("label-{job}"), "startedAt": 100.0,
            "toolCall": { "callId": id, "rootCallId": "root" },
        }),
    )
}

fn settled(seq: u32, job: &str, id: &str, status: &str, detail: &str) -> PresentationEvent {
    durable(
        seq,
        kind::JOB_SETTLED,
        json!({
            "jobId": job, "owner": "parent", "kind": "bash",
            "label": format!("label-{job}"), "startedAt": 100.0,
            "finishedAt": 2_000.0, "status": status, "cause": "producer",
            "producerReported": true, "detail": detail,
            "toolCall": { "callId": id, "rootCallId": "root" },
        }),
    )
}

fn batch(job: &str, text: &str) -> PresentationEvent {
    control(
        kind::JOB_OUTPUT,
        json!({
            "sessionId": "parent", "generation": 1, "jobId": job,
            "jobOwner": "parent", "jobKind": "bash", "jobLabel": format!("label-{job}"),
            "chunks": [{ "at": 0, "text": text, "channel": "stdout" }],
            "fromTotal": 0, "toTotal": text.len(), "lossy": false, "channels": ["stdout"],
        }),
    )
}

fn snapshot(rev: u64, jobs: Value) -> PresentationEvent {
    control(
        kind::WORK_SURFACE_SNAPSHOT,
        json!({
            "sessionId": "parent", "generation": 1, "revision": rev,
            "initial": false, "jobs": jobs, "subagents": [],
        }),
    )
}

fn nodes(model: &TimelineModel, kind: FullscreenNodeKind) -> Vec<&FullscreenNode> {
    model
        .fullscreen()
        .nodes()
        .iter()
        .filter(|node| node.kind == kind)
        .collect()
}

fn tool<'a>(model: &'a TimelineModel, call_id: &str) -> &'a FullscreenNode {
    nodes(model, FullscreenNodeKind::Tool)
        .into_iter()
        .find(|node| node.execution_call_id() == Some(call_id))
        .expect("tool node")
}

fn copy_visible(model: &mut TimelineModel, _width: usize, _height: usize) -> String {
    model
        .presentation()
        .selected_reader_block_text()
        .expect("selected block copy action")
}

fn copy_whole(model: &mut TimelineModel) -> String {
    model
        .copy_viewer_whole_block()
        .and_then(|action| action.text)
        .expect("whole-block copy action")
}

fn open_viewer(model: &mut TimelineModel) {
    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().open_viewer();
}

// F-A: raw visible copy keeps every source byte across soft wraps.

#[test]
fn copy_keeps_leading_spaces_before_a_long_token_at_viewer_widths() {
    let source = format!("  {}\n", "X".repeat(100));
    for width in [58, 60, 62] {
        let mut model = TimelineModel::new();
        model.apply(&chat("parent", 1));
        model.apply(&batch("job-a", &source));
        open_viewer(&mut model);
        assert_eq!(
            copy_visible(&mut model, width, 4_000),
            source,
            "width {width}: leading source spaces are copied exactly"
        );
        assert_eq!(
            copy_whole(&mut model),
            source,
            "width {width}: whole Y stays the primary source"
        );
        let visible = copy_visible(&mut model, width, 4_000);
        assert!(!visible.contains("[stdout]"), "channel gutter is chrome");
        assert!(
            !visible.contains("后台观察输出"),
            "section header is chrome"
        );
    }
}

#[test]
fn copy_reconstructs_crlf_blank_indent_cjk_zwj_and_missing_final_newline() {
    for source in [
        "  two-leading  \r\n\r\nCJK 中文\nemoji 👩‍👩‍👧‍👦\nend",
        "\n",
        "  only-indent-and-spaces   ",
    ] {
        let mut model = TimelineModel::new();
        model.apply(&chat("parent", 1));
        model.apply(&batch("job-a", source));
        open_viewer(&mut model);
        let visible = copy_visible(&mut model, 60, 4_000);
        assert_eq!(visible, source, "source bytes are reconstructed exactly");
        assert_eq!(copy_whole(&mut model), source);
        assert!(
            !visible.contains("[stdout]") && !visible.contains("后台观察输出"),
            "no UI chrome in the copied source"
        );
    }
}

#[test]
fn continuation_only_viewport_copies_its_owned_continuation_bytes() {
    let source = format!("  {}\n", "X".repeat(100));
    let mut model = TimelineModel::new();
    model.apply(&chat("parent", 1));
    model.apply(&batch("job-a", &source));
    open_viewer(&mut model);
    let rows = model.fullscreen_mut().viewer_lines(60, 4_000);
    let continuation = rows
        .iter()
        .position(|line| line.to_string().contains("XXXX"))
        .expect("the long token wraps to a continuation row");
    // Scroll position is body-relative: walk the body until the first wrapped
    // row is the only visible row (never count fixed chrome in the offset).
    model.fullscreen_mut().viewer_scroll(-4_000);
    let mut found = false;
    for _ in 0..64 {
        let line = model.fullscreen_mut().viewer_lines(60, 1);
        if line.iter().any(|row| row.to_string().contains("XXXX")) {
            found = true;
            break;
        }
        model.fullscreen_mut().viewer_scroll(1);
    }
    assert!(
        found,
        "the wrapped row is reachable in a one-row body window"
    );
    let visible = copy_visible(&mut model, 60, 1);
    assert!(
        visible.starts_with("  X"),
        "continuation keeps the dropped leading source spaces: {visible:?}"
    );
    assert_eq!(
        visible, source,
        "whole-block copy is the exact source, including its real final newline"
    );
    assert!(
        !visible.contains("[stdout]") && !visible.contains("后台观察输出"),
        "no UI chrome in the copied source"
    );
}

// accepted live snapshot supplies running/stopping to common rows.

#[test]
fn live_member_row_says_running_then_stopping_from_the_accepted_snapshot() {
    let mut model = TimelineModel::new();
    model.apply(&chat("parent", 1));
    model.apply(&call(1, 1, 1, "call-live"));
    model.apply(&reg(2, "job-live", "call-live"));
    model.apply(&result(3, 1, 1, "call-live", "CANONICAL\n"));
    model.apply(&snapshot(
        1,
        json!([{ "id": "job-live", "kind": "bash", "label": "label-job-live", "status": "running", "owner": "parent", "scope": "current", "startedAt": 100.0 }]),
    ));
    let rows = tool(&model, "call-live").execution_rows().to_vec();
    assert!(
        rows.iter()
            .any(|row| row.contains("运行中") && row.contains("label-job-live")),
        "running member row: {rows:?}"
    );
    assert!(
        tool(&model, "call-live").settled,
        "a live linked job does not unset the legitimate canonical result settlement"
    );
    model.fullscreen_mut().move_selection(0);
    model.fullscreen_mut().toggle_selected_fold();
    assert!(
        tool(&model, "call-live")
            .execution_rows()
            .iter()
            .any(|row| row.contains("运行中")),
        "the row survives expansion as chrome"
    );
    model.apply(&snapshot(
        2,
        json!([{ "id": "job-live", "kind": "bash", "label": "label-job-live", "status": "stopping", "owner": "parent", "scope": "current", "startedAt": 100.0 }]),
    ));
    let rows = tool(&model, "call-live").execution_rows().to_vec();
    assert!(
        rows.iter().any(|row| row.contains("停止中")),
        "stopping row: {rows:?}"
    );
    assert!(
        !rows.iter().any(|row| row.contains("运行中")),
        "stopping is not mislabelled running: {rows:?}"
    );
}

#[test]
fn snapshot_before_the_execution_is_reused_when_the_execution_appears() {
    let mut model = TimelineModel::new();
    model.apply(&chat("parent", 1));
    model.apply(&snapshot(
        1,
        json!([{ "id": "job-early", "kind": "bash", "label": "label-job-early", "status": "running", "owner": "parent", "scope": "current", "startedAt": 100.0 }]),
    ));
    model.apply(&call(2, 1, 1, "call-early"));
    model.apply(&reg(3, "job-early", "call-early"));
    model.apply(&result(4, 1, 1, "call-early", "CANONICAL\n"));
    let rows = tool(&model, "call-early").execution_rows().to_vec();
    assert!(
        rows.iter()
            .any(|row| row.contains("运行中") && row.contains("label-job-early")),
        "a snapshot that arrived before the call/registration is applied later: {rows:?}"
    );
}

#[test]
fn terminal_durable_fact_beats_a_stale_live_overlay() {
    let mut model = TimelineModel::new();
    model.apply(&chat("parent", 1));
    model.apply(&call(1, 1, 1, "call-t"));
    model.apply(&reg(2, "job-t", "call-t"));
    model.apply(&result(3, 1, 1, "call-t", "CANONICAL\n"));
    model.apply(&snapshot(
        1,
        json!([{ "id": "job-t", "kind": "bash", "label": "label-job-t", "status": "running", "owner": "parent", "scope": "current", "startedAt": 100.0 }]),
    ));
    model.apply(&settled(
        4,
        "job-t",
        "call-t",
        "killed",
        "cancelled by user",
    ));
    let rows = tool(&model, "call-t").execution_rows().to_vec();
    assert!(
        rows.iter().any(|row| row.contains("已终止")),
        "terminal row: {rows:?}"
    );
    assert!(
        !rows.iter().any(|row| row.contains("运行中")),
        "a terminal fact beats the live overlay: {rows:?}"
    );
}

#[test]
fn resync_keeps_the_accepted_live_overlay() {
    let mut model = TimelineModel::new();
    model.apply(&chat("parent", 1));
    model.apply(&call(1, 1, 1, "call-r"));
    model.apply(&reg(2, "job-r", "call-r"));
    model.apply(&result(3, 1, 1, "call-r", "CANONICAL\n"));
    model.apply(&snapshot(
        1,
        json!([{ "id": "job-r", "kind": "bash", "label": "label-job-r", "status": "running", "owner": "parent", "scope": "current", "startedAt": 100.0 }]),
    ));
    // A resync suffix replay does not rebuild the model; the current accepted
    // snapshot stays in force for the existing executions.
    model.apply_resync_snapshot(&[]);
    let rows = tool(&model, "call-r").execution_rows().to_vec();
    assert!(
        rows.iter()
            .any(|row| row.contains("运行中") && row.contains("label-job-r")),
        "resync does not silently lose live labels: {rows:?}"
    );
}

#[test]
fn stale_revision_and_foreign_snapshot_do_not_touch_live_rows() {
    let mut model = TimelineModel::new();
    model.apply(&chat("parent", 1));
    model.apply(&call(1, 1, 1, "call-s"));
    model.apply(&reg(2, "job-s", "call-s"));
    model.apply(&result(3, 1, 1, "call-s", "CANONICAL\n"));
    model.apply(&snapshot(
        2,
        json!([{ "id": "job-s", "kind": "bash", "label": "label-job-s", "status": "running", "owner": "parent", "scope": "current", "startedAt": 100.0 }]),
    ));
    for (session, generation, revision) in [
        ("parent", 1, 1),
        ("parent", 1, 2),
        ("other", 1, 5),
        ("parent", 2, 5),
    ] {
        model.apply(&control(
            kind::WORK_SURFACE_SNAPSHOT,
            json!({
                "sessionId": session, "generation": generation, "revision": revision,
                "jobs": [], "subagents": []
            }),
        ));
        let rows = tool(&model, "call-s").execution_rows();
        assert!(
            rows.iter().any(|row| row.contains("运行中")),
            "rejected snapshot {session}/{generation}/{revision} leaves the live row: {rows:?}"
        );
    }
    model.apply(&snapshot(3, json!([])));
    let rows = tool(&model, "call-s").execution_rows();
    assert!(
        !rows.iter().any(|row| row.contains("运行中")),
        "a rejected snapshot cannot advance the current revision: {rows:?}"
    );
}

#[test]
fn multi_member_rows_keep_registration_order_and_completed_is_lightweight() {
    let mut model = TimelineModel::new();
    model.apply(&chat("parent", 1));
    model.apply(&call(1, 1, 1, "call-m"));
    model.apply(&reg(2, "job-a", "call-m"));
    model.apply(&reg(3, "job-b", "call-m"));
    model.apply(&result(4, 1, 1, "call-m", "CANONICAL\n"));
    model.apply(&snapshot(
        1,
        json!([
            { "id": "job-a", "kind": "bash", "label": "alpha", "status": "running", "owner": "parent", "scope": "current", "startedAt": 100.0 },
            { "id": "job-b", "kind": "bash", "label": "beta", "status": "running", "owner": "parent", "scope": "current", "startedAt": 101.0 }
        ]),
    ));
    model.apply(&settled(5, "job-b", "call-m", "failed", "boom"));
    let rows = tool(&model, "call-m").execution_rows().to_vec();
    let alpha = rows
        .iter()
        .position(|row| row.contains("label-job-a"))
        .expect("alpha row");
    let beta = rows
        .iter()
        .position(|row| row.contains("label-job-b"))
        .expect("beta row");
    assert!(alpha < beta, "registration order: {rows:?}");
    assert!(
        rows[beta].contains("失败"),
        "failed member is explicit: {rows:?}"
    );
    model.apply(&settled(6, "job-b", "call-m", "completed", "exit code: 0"));
    let rows = tool(&model, "call-m").execution_rows().to_vec();
    assert!(
        rows.iter()
            .any(|row| row.contains("运行中") && row.contains("label-job-a")),
        "running member still visible: {rows:?}"
    );
    assert!(
        !rows.iter().any(|row| row.contains("label-job-b")),
        "completed-only member stays lightweight: {rows:?}"
    );
}

#[test]
fn running_live_job_does_not_settle_a_standalone_task_node() {
    let mut model = TimelineModel::new();
    model.apply(&chat("parent", 1));
    model.apply(&batch("job-u", "STREAM\n"));
    model.apply(&snapshot(
        1,
        json!([{ "id": "job-u", "kind": "bash", "label": "label-job-u", "status": "running", "owner": "parent", "scope": "current", "startedAt": 100.0 }]),
    ));
    let task = nodes(&model, FullscreenNodeKind::JobOutput)
        .into_iter()
        .next()
        .expect("task node");
    assert!(!task.settled, "running is not terminal");
    assert!(
        task.title.contains("运行中"),
        "the standalone task title carries the live state: {}",
        task.title
    );
}

#[test]
fn shell_live_status_rows_keep_the_non_foldable_full_body() {
    let mut model = TimelineModel::new();
    model.apply(&chat("parent", 1));
    model.apply(&durable(
        1,
        "dsh-build/shell",
        json!({
            "version": 1, "executionId": "shell-1", "submissionId": "sub-1",
            "command": "echo TOKEN && sleep 40", "cwd": "/tmp",
            "state": "success", "seq": 1, "background": true, "jobId": "bash-s",
        }),
    ));
    model.apply(&reg(2, "bash-s", "shell-call-1"));
    model.apply(&batch("bash-s", "TOKEN\n"));
    model.apply(&snapshot(
        1,
        json!([{ "id": "bash-s", "kind": "bash", "label": "label-bash-s", "status": "running", "owner": "parent", "scope": "current", "startedAt": 100.0 }]),
    ));
    let shell = nodes(&model, FullscreenNodeKind::Shell)
        .into_iter()
        .next()
        .expect("shell node");
    assert!(!shell.collapsed, "manual Shell stays non-foldable/expanded");
    assert!(shell.body.contains("TOKEN"), "body keeps the real output");
    assert!(
        shell
            .execution_rows()
            .iter()
            .any(|row| row.contains("运行中"))
    );
    let e = KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE);
    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().handle_key(&e);
    let shell = nodes(&model, FullscreenNodeKind::Shell)
        .into_iter()
        .next()
        .expect("shell node");
    assert!(
        !shell.collapsed && shell.body.contains("TOKEN"),
        "e remains a guarded no-op"
    );
}

// generic presenter document is the whole-copy source.

#[test]
fn generic_presenter_document_is_whole_copied_not_the_dto_envelope() {
    let mut model = TimelineModel::new();
    model.apply(&chat("parent", 1));
    model.apply(&call(1, 1, 1, "call-g"));
    model.apply(&reg(2, "job-g", "call-g"));
    model.apply(&generic_result(
        3,
        1,
        1,
        "call-g",
        json!([{ "type": "text", "text": "GENERIC-BODY\n" }]),
    ));
    model.fullscreen_mut().jump_end();
    let selected = model
        .fullscreen_mut()
        .copy_text()
        .expect("selected-block copy");
    assert_eq!(selected, "GENERIC-BODY\n");
    open_viewer(&mut model);
    let whole = copy_whole(&mut model);
    assert!(
        whole.starts_with("GENERIC-BODY\n\n") && whole.contains("RAW-FACT"),
        "Y is the opened document: body plus detail/raw result sections: {whole:?}"
    );
    assert!(!whole.contains("\"card\"") && !whole.contains("\"content\""));
    let visible = copy_visible(&mut model, 120, 4_000);
    assert!(visible.contains("GENERIC-BODY"));
    for copy in [selected, copy_whole(&mut model), visible] {
        assert!(!copy.contains("\"card\""), "no DTO envelope: {copy:?}");
        assert!(!copy.contains("\"content\""), "no DTO envelope: {copy:?}");
    }
}

#[test]
fn generic_document_keeps_real_fences_and_block_boundaries() {
    let document = "```console\nline-one\nline-two\n```";
    let mut model = TimelineModel::new();
    model.apply(&chat("parent", 1));
    model.apply(&call(1, 1, 1, "call-f"));
    model.apply(&generic_result(
        2,
        1,
        1,
        "call-f",
        json!([
            { "type": "text", "text": "first\n" },
            { "type": "text", "text": "second" }
        ]),
    ));
    let body = tool(&model, "call-f").body.clone();
    assert_eq!(
        body, "first\nsecond",
        "blocks are joined as the renderer presents them"
    );
    model.fullscreen_mut().jump_end();
    assert_eq!(
        model.fullscreen_mut().copy_text().as_deref(),
        Some("first\nsecond")
    );

    let mut fenced = TimelineModel::new();
    fenced.apply(&chat("parent", 1));
    fenced.apply(&call(1, 1, 1, "call-fence"));
    fenced.apply(&generic_result(
        2,
        1,
        1,
        "call-fence",
        json!([{ "type": "text", "text": document }]),
    ));
    fenced.fullscreen_mut().jump_end();
    assert_eq!(
        fenced.fullscreen_mut().copy_text().as_deref(),
        Some(document),
        "real presenter fences are preserved verbatim"
    );
}

#[test]
fn generic_nontext_or_absent_document_is_honest_and_keeps_raw_evidence() {
    let mut model = TimelineModel::new();
    model.apply(&chat("parent", 1));
    model.apply(&call(1, 1, 1, "call-n"));
    model.apply(&generic_result(
        2,
        1,
        1,
        "call-n",
        json!([{ "type": "image", "source": { "type": "base64", "data": "AAAA" } }]),
    ));
    let node = tool(&model, "call-n");
    assert_eq!(
        node.body, "",
        "non-text content is not stringified into the document"
    );
    assert!(
        node.raw_result()
            .and_then(|raw| raw.get(0))
            .and_then(|block| block.get("type"))
            .is_some(),
        "the raw result block is preserved as evidence"
    );
    model.fullscreen_mut().jump_end();
    assert_eq!(
        model.fullscreen_mut().copy_text(),
        None,
        "no envelope on absence"
    );
}

#[test]
fn generic_canonical_and_observed_sections_have_one_document() {
    let mut model = TimelineModel::new();
    model.apply(&chat("parent", 1));
    model.apply(&call(1, 1, 1, "call-c"));
    model.apply(&reg(2, "job-c", "call-c"));
    model.apply(&generic_result(
        3,
        1,
        1,
        "call-c",
        json!([{ "type": "text", "text": "CANONICAL-DOC\n" }]),
    ));
    model.apply(&batch("job-c", "OBSERVED-BYTES\n"));
    let node = tool(&model, "call-c");
    assert_eq!(
        node.body, "CANONICAL-DOC\n",
        "canonical document is the primary body"
    );
    assert!(node.execution_sections().iter().any(|section| {
        section
            .lines
            .iter()
            .any(|line| line.copy.as_deref() == Some("OBSERVED-BYTES"))
    }));
    open_viewer(&mut model);
    let whole = copy_whole(&mut model);
    assert!(
        whole.contains("CANONICAL-DOC") && whole.contains("OBSERVED-BYTES"),
        "whole Y is the opened document (body + observer source): {whole:?}"
    );
    // Retained observer sources are separate blocks; select the observer
    // block (the retired `e` toggle is a consumed no-op).
    assert!(
        model
            .fullscreen_mut()
            .handle_key(&KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE))
    );
    model.fullscreen_mut().viewer_lines(120, 4_000);
    let mut visible = copy_visible(&mut model, 120, 4_000);
    for _ in 0..40 {
        if visible.contains("OBSERVED-BYTES") {
            break;
        }
        assert!(
            model
                .fullscreen_mut()
                .handle_key(&KeyEvent::new(KeyCode::Down, KeyModifiers::NONE))
        );
        visible = copy_visible(&mut model, 120, 4_000);
    }
    assert!(visible.contains("OBSERVED-BYTES"));
    assert!(!visible.contains("\"card\"") && !visible.contains("[stdout]"));
}

#[test]
fn generic_live_update_before_repaint_is_copied_by_identity() {
    let mut model = TimelineModel::new();
    model.apply(&chat("parent", 1));
    model.apply(&call(1, 1, 1, "call-u"));
    open_viewer(&mut model);
    model.apply(&generic_result(
        2,
        1,
        1,
        "call-u",
        json!([{ "type": "text", "text": "AFTER-RESULT\n" }]),
    ));
    let whole = copy_whole(&mut model);
    assert!(
        whole.starts_with("AFTER-RESULT\n\n") && whole.contains("RAW-FACT"),
        "live Y includes the current body and its detail sections: {whole:?}"
    );
}
