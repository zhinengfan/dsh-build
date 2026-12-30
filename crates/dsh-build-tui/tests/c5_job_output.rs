//! job-output notifications (只读通知档) in the execution model.
//!
//! Since a `job_output` batch does NOT create a node per batch: it updates
//! the ONE primary execution node selected by the durable job relation (a tool
//! node when the exact callId matched, a manual-shell node when the shell fact
//! named the jobId, otherwise one standalone task node keyed by the real
//! jobId). The chunk grammar (channel tags, `gapBefore` omission lines,
//! stitched logical lines) and the terminal facts are unchanged; the
//! settlement updates the SAME node instead of appending a second row.
//!
//! This file pins real JobChunk-shaped fixtures through the control dispatch:
//! parse, one-node fold, increment body, terminal line, durable-fold isolation,
//! the session identity guard, and the honest no-exit-0 rule. The Minimal
//! replay skip lives in the in-crate suite (`src/tui/tests.rs`, c5 module).

use dsh_build_tui::dto::{PresentationEvent, kind};
use dsh_build_tui::fullscreen::{FullscreenNode, FullscreenNodeKind};
use dsh_build_tui::tui::TimelineModel;
use dsh_build_tui::work_surfaces::parse_job_output;
use serde_json::{Value, json};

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

/// Viewport text with the row gutter (`│  `) stripped, so multi-row body
/// assertions can match contiguous logical lines.
fn viewport_text(model: &mut TimelineModel) -> String {
    let viewport = model.fullscreen_mut().viewport(120, 40);
    viewport
        .rows
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        })
        .map(|row| row.trim_start_matches(['│', ' ']).to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

fn control_event(payload: Value) -> PresentationEvent {
    PresentationEvent::new(u32::MAX, kind::JOB_OUTPUT, payload).with_control(true)
}

fn chat_start() -> PresentationEvent {
    PresentationEvent::new(
        u32::MAX,
        kind::CHAT_START,
        json!({ "sessionId": "parent", "generation": 4, "cwd": "/tmp" }),
    )
    .with_control(true)
}

/// The durable registration a live batch joins (real jobId, original owner).
fn apply_registration(model: &mut TimelineModel, job_id: &str) {
    let mut event = PresentationEvent::new(
        9,
        kind::JOB_REGISTERED,
        json!({
            "jobId": job_id,
            "owner": "parent",
            "kind": "bash",
            "label": "sleep 1 && echo done",
            "startedAt": 1000.0,
        }),
    );
    event.time = Some(1000.0);
    model.apply(&event);
}

/// Real host shapes: `JobChunk { at, text, channel?, gapBefore? }` inside the
/// `job_output` payload (TS bridge contract).
fn batch_payload(settled: Value) -> Value {
    let mut payload = json!({
        "sessionId": "parent",
        "generation": 4,
        "jobId": "bash-1",
        "jobOwner": "parent",
        "jobKind": "bash",
        "jobLabel": "sleep 1 && echo done",
        "chunks": [
            { "at": 0, "text": "building...\n", "channel": "stdout" },
            { "at": 12, "text": "missing bytes were here", "channel": "stderr", "gapBefore": true },
            { "at": 35, "text": "done\n", "channel": "stdout" },
        ],
        "fromTotal": 0,
        "toTotal": 40,
        "lossy": false,
        "channels": ["stdout", "stderr"],
        "coalesced": 3,
    });
    if !settled.is_null() {
        payload["settled"] = settled;
    }
    payload
}

fn job_nodes(model: &TimelineModel) -> Vec<&FullscreenNode> {
    model
        .fullscreen()
        .nodes()
        .iter()
        .filter(|node| node.kind == FullscreenNodeKind::JobOutput)
        .collect()
}

#[test]
fn real_job_chunk_shapes_parse_into_the_batch_dto() {
    let batch = parse_job_output(&batch_payload(json!(null))).expect("parses");
    assert_eq!(batch.job_id, "bash-1");
    assert_eq!(batch.job_owner.as_deref(), Some("parent"));
    assert_eq!(batch.chunks.len(), 3);
    assert_eq!(batch.chunks[0].at, 0);
    assert_eq!(batch.chunks[0].channel.as_deref(), Some("stdout"));
    assert!(batch.chunks[1].gap_before, "gapBefore survives the wire");
    assert_eq!(batch.chunks[2].text, "done\n");
    assert_eq!(batch.coalesced, Some(3));
    assert!(batch.settled.is_none());
}

#[test]
fn batch_folds_into_one_collapsed_task_node_without_touching_the_durable_fold() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start());
    // A durable event first: the control batch must not interleave with the
    // log fold nor disturb later durable events.
    model.apply(&PresentationEvent::new(
        9,
        kind::USER_MESSAGE,
        json!({ "content": "hello", "id": "u1", "source": { "kind": "user" } }),
    ));
    apply_registration(&mut model, "bash-1");
    model.apply(&control_event(batch_payload(json!(null))));
    // The durable fold keeps accepting durable events normally after the
    // control batch (no resync, no watermark corruption).
    model.apply(&PresentationEvent::new(
        10,
        kind::USER_MESSAGE,
        json!({ "content": "again", "id": "u2", "source": { "kind": "user" } }),
    ));

    let nodes = job_nodes(&model);
    assert_eq!(nodes.len(), 1, "one execution = one primary node");
    let node = nodes[0];
    assert!(node.collapsed, "default = folded summary row");
    assert!(node.foldable, "e/Enter expands the increment body");
    assert_eq!(
        node.seq,
        u32::MAX,
        "control sentinel — never a durable slot"
    );
    assert!(
        node.title.contains("sleep 1 && echo done"),
        "row names the real job label: {}",
        node.title
    );
    assert_eq!(node.linked_job_ids(), ["bash-1".to_string()]);
    assert_eq!(
        model
            .fullscreen()
            .nodes()
            .iter()
            .filter(|node| node.kind == FullscreenNodeKind::User)
            .count(),
        2,
        "both durable user messages folded normally around the control batch"
    );
}

#[test]
fn expanded_body_renders_channel_tags_and_the_gap_omission_line() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start());
    apply_registration(&mut model, "bash-1");
    model.apply(&control_event(batch_payload(json!(null))));
    // Follow keeps the selection on the newest node: e expands it.
    model.fullscreen_mut().toggle_selected_fold();
    let viewport = model.fullscreen_mut().viewport(120, 40);
    let text = lines_text(&viewport.rows);
    assert!(text.contains("[stdout] building..."), "channel tag: {text}");
    assert!(text.contains("done"), "verbatim chunk text: {text}");
    assert!(
        text.contains("此处输出缺失"),
        "gapBefore renders the omission line, not a silent splice: {text}"
    );
    assert!(
        text.contains("[stderr] missing bytes were here"),
        "the chunk after the gap is intact: {text}"
    );
}

#[test]
fn settled_batch_updates_the_same_node_with_detail_and_elapsed() {
    let settled = json!({
        "status": "completed",
        "detail": "exit code: 0",
        "cause": "producer",
        "awaited": false,
        "startedAt": 1000.0,
        "finishedAt": 2000.0,
    });
    let mut model = TimelineModel::new();
    model.apply(&chat_start());
    apply_registration(&mut model, "bash-1");
    model.apply(&control_event(batch_payload(settled)));

    let nodes = job_nodes(&model);
    assert_eq!(
        nodes.len(),
        1,
        "settlement updates the batch node, never a second row"
    );
    let node = nodes[0];
    assert!(node.settled);
    assert_eq!(node.job_status(), Some("completed"));
    assert!(node.title.contains('✓'), "completed glyph: {}", node.title);
    let viewport = model.fullscreen_mut().viewport(120, 40);
    let text = lines_text(&viewport.rows);
    assert!(text.contains("后台任务完成"), "terminal phrase: {text}");
    assert!(text.contains("exit code: 0"), "producer detail: {text}");
    assert!(
        text.contains("1.0s"),
        "elapsed from real timestamps: {text}"
    );
}

#[test]
fn completed_job_is_not_exit_zero() {
    let settled = json!({
        "status": "completed",
        "cause": "producer",
        "awaited": true,
        "startedAt": 1000.0,
        "finishedAt": 2000.0,
    });
    let mut model = TimelineModel::new();
    model.apply(&chat_start());
    apply_registration(&mut model, "bash-1");
    model.apply(&control_event(batch_payload(settled)));
    let node = job_nodes(&model)[0];
    assert!(
        !node.body.contains("exit 0"),
        "no fabricated exit code: {}",
        node.body
    );
    assert!(!node.title.contains("exit 0"));
}

#[test]
fn fragmented_chunks_stitch_into_logical_lines() {
    // the host appends raw producer bytes, so `he` + `llo\n` is
    // ONE line — not two. Consecutive same-channel chunks stitch; the channel
    // tag lands on the first row of the channel run only.
    let payload = json!({
        "sessionId": "parent",
        "generation": 4,
        "jobId": "bash-1",
        "jobOwner": "parent",
        "jobKind": "bash",
        "jobLabel": "sleep 1 && echo done",
        "chunks": [
            { "at": 0, "text": "he", "channel": "stdout" },
            { "at": 2, "text": "llo\n", "channel": "stdout" },
            { "at": 6, "text": "wor", "channel": "stdout" },
            { "at": 9, "text": "ld!\n", "channel": "stdout" },
        ],
        "fromTotal": 0,
        "toTotal": 13,
        "channels": ["stdout"],
        "coalesced": 4,
    });
    let mut model = TimelineModel::new();
    model.apply(&chat_start());
    apply_registration(&mut model, "bash-1");
    model.apply(&control_event(payload));
    model.fullscreen_mut().toggle_selected_fold();
    let text = viewport_text(&mut model);
    assert!(
        text.contains("[stdout] hello\nworld!"),
        "fragments stitch into whole rows with one channel tag: {text}"
    );
    assert_eq!(
        text.matches("[stdout]").count(),
        1,
        "one tag per channel run, not per chunk: {text}"
    );
}

#[test]
fn channel_change_and_gap_break_the_stitched_line() {
    // A line breaks at a channel change or a gapBefore omission — never
    // silently spliced across streams.
    let payload = json!({
        "sessionId": "parent",
        "generation": 4,
        "jobId": "bash-1",
        "jobOwner": "parent",
        "jobKind": "bash",
        "jobLabel": "sleep 1 && echo done",
        "chunks": [
            { "at": 0, "text": "partial out", "channel": "stdout" },
            { "at": 11, "text": "err!", "channel": "stderr", "gapBefore": true },
            { "at": 15, "text": "more", "channel": "stdout" },
        ],
        "fromTotal": 0,
        "toTotal": 19,
        "channels": ["stdout", "stderr"],
    });
    let mut model = TimelineModel::new();
    model.apply(&chat_start());
    apply_registration(&mut model, "bash-1");
    model.apply(&control_event(payload));
    model.fullscreen_mut().toggle_selected_fold();
    let text = viewport_text(&mut model);
    assert!(
        text.contains("partial out\n"),
        "the open line closes at the channel change: {text}"
    );
    assert!(
        text.contains("此处输出缺失 ⋯\n[stderr] err!"),
        "gap omission renders before the post-gap chunk: {text}"
    );
    assert!(
        text.contains("err!\n[stdout] more"),
        "the channel switches back onto its own tagged row: {text}"
    );
}

#[test]
fn killed_settlement_marks_the_same_node_and_no_second_row() {
    let settled = json!({
        "status": "killed",
        "detail": "cancelled from dsh-build TUI",
        "cause": "kill",
        "awaited": true,
        "startedAt": 1000.0,
        "finishedAt": 1100.0,
    });
    let mut model = TimelineModel::new();
    model.apply(&chat_start());
    apply_registration(&mut model, "bash-2");
    // A job with no subscribed output stream: the settlement alone produces
    // the row (no fabricated history — chunks stay empty).
    let mut payload = json!({
        "sessionId": "parent",
        "generation": 4,
        "jobId": "bash-2",
        "jobOwner": "parent",
        "jobKind": "bash",
        "jobLabel": "sleep 60",
        "chunks": [],
        "channels": [],
    });
    payload["settled"] = settled;
    model.apply(&control_event(payload));
    let nodes = job_nodes(&model);
    assert_eq!(nodes.len(), 1, "one execution = one node");
    let node = nodes[0];
    assert!(node.failed, "killed job is a visible failure");
    assert!(node.title.contains('⊘'));
    let viewport = model.fullscreen_mut().viewport(120, 40);
    let text = lines_text(&viewport.rows);
    assert!(text.contains("后台任务已终止"), "killed phrase: {text}");
    assert!(text.contains("cancelled from dsh-build TUI"));

    // Style-level acceptance: the status row is dim.
    let terminal_rows = viewport
        .rows
        .iter()
        .filter(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
                .contains("后台任务已终止")
        })
        .collect::<Vec<_>>();
    assert!(
        !terminal_rows.is_empty(),
        "the terminal status is visible while collapsed"
    );
    let rendered: String = terminal_rows[0]
        .spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect();
    assert!(rendered.contains('⊘'));
    assert!(rendered.contains("cancelled from dsh-build TUI"));
}

#[test]
fn stale_or_foreign_batches_are_dropped_by_the_session_guard() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start());
    apply_registration(&mut model, "bash-1");
    model.apply(&control_event(batch_payload(json!(null))));
    assert_eq!(job_nodes(&model).len(), 1, "matching identity folds");
    let completed = batch_payload(json!({
        "status": "completed", "cause": "producer", "detail": "exit code: 0",
        "awaited": false, "startedAt": 1000.0, "finishedAt": 2000.0,
    }));
    for (field, value) in [
        ("sessionId", json!("someone-else")),
        ("generation", json!(999)),
    ] {
        let mut foreign = completed.clone();
        foreign[field] = value;
        model.apply(&control_event(foreign));
        let nodes = job_nodes(&model);
        assert_eq!(nodes.len(), 1);
        assert!(!nodes[0].settled, "wrong {field} settled the active job");
    }
    model.apply(&control_event(completed));
    let nodes = job_nodes(&model);
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0].job_status(), Some("completed"));
}

#[test]
fn malformed_payloads_surface_instead_of_panicking() {
    let mut model = TimelineModel::new();
    model.apply(&control_event(json!({ "jobId": 42 })));
    assert!(
        model.fullscreen().nodes().is_empty(),
        "malformed payload folds no node"
    );
    // the rejection is not silent — it surfaces as a
    // work-surface error (WS_INVALID_JOB_OUTPUT), never a panic.
    let error = model
        .work_surface_error()
        .expect("malformed job_output surfaces a work-surface error");
    assert_eq!(error.operation, "job_output");
}

// NOTE (Minimal side): the Minimal replay path (`minimal_replay_blocks`)
// deliberately SKIPS JobOutput nodes — their seq is the control sentinel
// (`u32::MAX`), which is greater than any durable watermark, so replaying
// them would re-print on every Fullscreen→Minimal switch; Minimal's
// committed scrollback is print-once durable projection and the notification
// tier has no expandable surface there (recorded honest degradation: the
// Tasks summary row carries Minimal's job visibility). The direct assertion
// lives in the in-crate suite (`src/tui/tests.rs`, c5 module) — the API is
// pub(crate); the replay print path itself is covered by batch4_minimal_replay.

#[test]
fn absolute_bytes_deduplicate_overlaps_but_keep_equal_writes_and_safe_indentation() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start());
    apply_registration(&mut model, "bash-1");
    let prefix = "甲乙";
    let tail = "😀\r\n\t  完成\n";
    let mut batch = batch_payload(json!(null));
    batch["chunks"] = json!([{ "at": 0, "text": prefix, "channel": "stdout" }]);
    batch["toTotal"] = json!(prefix.len());
    model.apply(&control_event(batch.clone()));
    let end = prefix.len() + tail.len();
    batch["fromTotal"] = json!(prefix.len());
    batch["toTotal"] = json!(end + tail.len());
    batch["chunks"] = json!([
        { "at": "甲".len(), "text": format!("乙{tail}"), "channel": "stdout" },
        { "at": end, "text": tail, "channel": "stdout" }
    ]);
    model.apply(&control_event(batch.clone()));
    model.apply(&control_event(batch));
    assert_eq!(job_nodes(&model).len(), 1);
    model.fullscreen_mut().open_viewer();
    let copy = model.fullscreen().viewer_copy_text().unwrap();
    assert!(copy.contains(&format!("{prefix}{tail}{tail}")), "{copy:?}");
    assert_eq!(copy.matches("😀").count(), 2);
    assert!(!copy.contains(['�', '\x1b']));
}

#[test]
fn dangerous_sequences_split_across_job_writes_are_not_displayed_or_copied() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start());
    apply_registration(&mut model, "bash-1");
    let mut at = 0;
    let chunks = [
        "保留\n  \x1b[3",
        "1m缩进\x1b[0m\x1b]52;c;payload",
        "\x07\u{9b}2J\u{202e}文字\0\n",
    ]
    .into_iter()
    .map(|text| {
        let chunk = json!({"at":at, "text":text, "channel":"stdout"});
        at += text.len();
        chunk
    })
    .collect::<Vec<_>>();
    let mut batch = batch_payload(json!(null));
    batch["chunks"] = json!(chunks);
    batch["toTotal"] = json!(at);
    model.apply(&control_event(batch));
    model.fullscreen_mut().toggle_selected_fold();
    let frame = viewport_text(&mut model);
    assert!(frame.contains("缩进文字"), "{frame}");
    assert!(
        !frame.contains("payload") && !frame.contains(['\x1b', '\x07', '\0', '\u{9b}', '\u{202e}'])
    );
    model.fullscreen_mut().open_viewer();
    let copy = model.fullscreen().viewer_copy_text().unwrap();
    assert!(copy.contains("保留\n  缩进文字\n"), "{copy:?}");
    assert!(!copy.contains("payload") && !copy.contains(['\x1b', '\x07', '\u{9b}', '\u{202e}']));
}

#[test]
fn formatted_tool_output_is_safe_and_separate_from_unproven_raw_coordinates() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start());
    model.apply(&PresentationEvent::new(
        1,
        kind::TOOL_CALL,
        json!({
            "turn":1, "step":1, "name":"bash", "callId":"run",
            "view":{"card":"terminal","title":"test"}
        }),
    ));
    model.apply(&PresentationEvent::new(
        2,
        kind::JOB_REGISTERED,
        json!({
            "jobId":"bash-1","owner":"parent","kind":"bash","label":"test","startedAt":1000,
            "toolCall":{"callId":"run","rootCallId":"run"}
        }),
    ));
    let formatted = "格式化\r\n  \x1b]52;c;BAD\x07前缀\x1b[2J\n";
    model.apply(&PresentationEvent::new(
        3,
        kind::TOOL_RESULT,
        json!({
            "turn":1,"step":1,"name":"bash","callId":"run","isError":false,
            "rawContent":[{"type":"text","text":formatted}],
            "view":{"card":"terminal","title":"test","output":formatted}
        }),
    ));
    let mut batch = batch_payload(json!(null));
    batch["chunks"] = json!([{ "at": 0, "text": "前缀和后台\n", "channel": "stdout" }]);
    model.apply(&control_event(batch));
    model.fullscreen_mut().open_viewer();
    let viewer = lines_text(&model.fullscreen_mut().viewer_lines(110, 60));
    assert!(
        viewer.contains("当前保留输出") && viewer.contains("前缀和后台"),
        "{viewer}"
    );
    let copy = model.fullscreen().viewer_copy_text().unwrap();
    assert!(
        copy.contains("格式化\r\n  前缀\n") && copy.contains("前缀和后台\n"),
        "{copy:?}"
    );
    for text in [viewer, copy] {
        // The raw JSON section can preserve the original sequence as inert
        // \u001b text. No live escape, BEL or executable OSC may survive.
        assert!(!text.contains(['\x1b', '\x07']), "{text:?}");
        assert!(!text.contains("BAD") || text.contains(r"\u001b]52;c;BAD\u0007"));
    }
}

#[test]
fn copied_execution_and_current_output_with_the_same_job_id_never_share_a_node() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start());
    let copied = json!({
        "jobId":"bash-1", "owner":"original", "kind":"bash", "label":"copied command",
        "startedAt":100, "finishedAt":200, "status":"failed", "cause":"producer",
        "detail":"earlier failure",
    });
    model.apply(&PresentationEvent::new(2, kind::JOB_SETTLED, copied));
    let before = job_nodes(&model)[0].body.clone();
    apply_registration(&mut model, "bash-1");
    model.apply(&control_event(batch_payload(json!({
        "status":"completed", "cause":"producer", "startedAt":1000, "finishedAt":1100,
    }))));
    let nodes = job_nodes(&model);
    assert_eq!(nodes.len(), 2);
    let original = nodes.iter().find(|node| node.inherited_history()).unwrap();
    let current = nodes.iter().find(|node| !node.inherited_history()).unwrap();
    assert_eq!(original.job_status(), Some("failed"));
    assert_eq!(original.body, before);
    assert!(original.observed_chunks().is_empty());
    assert_eq!(current.job_owners(), ["parent"]);
    assert_eq!(current.observed_chunks().len(), 3);
    assert_eq!(current.job_status(), Some("completed"));
    assert!(!current.body.contains("earlier failure"));
}
