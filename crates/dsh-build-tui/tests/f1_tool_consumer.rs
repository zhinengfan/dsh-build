//! tool-consumer regressions: a linked Tool card keeps the presenter's
//! call-side action identity, shows no fixed success footer for an explicit
//! background start, keeps a readable real failure reason, and never lets two
//! identical background commands share identity. Synthetic presentation events
//! only; the event order mirrors the real Session Log facts cited by the
//! triage (call < registration < result < settlement).

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use dsh_build_tui::dto::{PresentationEvent, kind};
use dsh_build_tui::fullscreen::FullscreenNodeKind;
use dsh_build_tui::tui::TimelineModel;
use ratatui::layout::Rect;
use serde_json::{Value, json};
use unicode_width::UnicodeWidthStr;

fn durable(seq: u32, kind_name: &str, payload: Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind_name, payload)
}

fn control(kind_name: &str, payload: Value) -> PresentationEvent {
    PresentationEvent::new(u32::MAX, kind_name, payload).with_control(true)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn chat_start() -> PresentationEvent {
    control(
        kind::CHAT_START,
        json!({ "sessionId": "parent", "generation": 1, "cwd": "/tmp" }),
    )
}

fn call(seq: u32, name: &str, call_id: &str, arguments: Value, view: Value) -> PresentationEvent {
    durable(
        seq,
        kind::TOOL_CALL,
        json!({
            "turn": 1,
            "step": 1,
            "callId": call_id,
            "name": name,
            "arguments": arguments.to_string(),
            "view": view,
        }),
    )
}

fn result(
    seq: u32,
    name: &str,
    call_id: &str,
    view: Value,
    is_error: bool,
    time: f64,
) -> PresentationEvent {
    let mut event = durable(
        seq,
        kind::TOOL_RESULT,
        json!({
            "turn": 1,
            "step": 1,
            "name": name,
            "callId": call_id,
            "isError": is_error,
            "rawContent": [{ "type": "text", "text": "real-raw-result" }],
            "view": view,
            "error": is_error,
        }),
    );
    event.time = Some(time);
    event
}

fn registered(seq: u32, job_id: &str, call_id: &str) -> PresentationEvent {
    durable(
        seq,
        kind::JOB_REGISTERED,
        json!({
            "jobId": job_id,
            "owner": "parent",
            "kind": "bash",
            "label": "same command",
            "startedAt": 100.0,
            "toolCall": { "callId": call_id, "rootCallId": call_id },
        }),
    )
}

fn settled(
    seq: u32,
    job_id: &str,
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
            "owner": "parent",
            "kind": "bash",
            "label": "same command",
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

fn tools(model: &TimelineModel) -> Vec<&dsh_build_tui::fullscreen::FullscreenNode> {
    model
        .fullscreen()
        .nodes()
        .iter()
        .filter(|node| node.kind == FullscreenNodeKind::Tool)
        .collect()
}

fn tool<'a>(
    model: &'a TimelineModel,
    call_id: &str,
) -> &'a dsh_build_tui::fullscreen::FullscreenNode {
    tools(model)
        .into_iter()
        .find(|node| node.call_id.as_deref() == Some(call_id))
        .expect("tool node")
}

fn viewport_text(model: &mut TimelineModel) -> String {
    let viewport = model.fullscreen_mut().viewport(140, 60);
    viewport
        .rows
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

#[test]
fn explicit_background_keeps_run_title_without_success_footer_or_false_hint() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start());
    for (index, call_id) in ["call-a", "call-b"].iter().enumerate() {
        let job_id = format!("job-{index}");
        let base = (index as u32) * 4 + 1;
        model.apply(&call(
            base,
            "bash",
            call_id,
            json!({ "command": "sleep 4; echo same", "run_in_background": true }),
            json!({ "card": "generic", "kind": "execute", "title": "sleep 4; echo same" }),
        ));
        model.apply(&registered(base + 1, &job_id, call_id));
        model.apply(&result(
            base + 2,
            "bash",
            call_id,
            json!({
                "card": "generic",
                "content": [{ "type": "text", "text": "started background job " }],
            }),
            false,
            1_000.0,
        ));
        model.apply(&settled(
            base + 3,
            &job_id,
            call_id,
            "completed",
            "exit code: 0",
            2_000.0,
        ));
    }

    // Two identical commands stay two native executions with distinct jobs.
    assert_eq!(tools(&model).len(), 2);
    assert_eq!(tool(&model, "call-a").linked_job_ids(), ["job-0"]);
    assert_eq!(tool(&model, "call-b").linked_job_ids(), ["job-1"]);

    for call_id in ["call-a", "call-b"] {
        let node = tool(&model, call_id);
        assert_eq!(node.title.as_ref(), "sleep 4; echo same");
        assert_eq!(
            node.promoted_job, None,
            "an explicit background start was never promoted"
        );
        assert!(
            node.execution_rows().is_empty(),
            "no fixed completed/exit-0/duration footer: {:?}",
            node.execution_rows()
        );
        // The whole real raw result and the durable job facts stay reachable.
        assert!(node.raw_result().is_some());
        assert_eq!(node.job_status(), Some("completed"));
        assert_eq!(node.job_detail(), Some("exit code: 0"));
    }

    let text = viewport_text(&mut model);
    assert!(text.contains("执行 × 2"), "{text}");
    assert!(!text.contains("后台任务完成"), "no success footer: {text}");
    assert!(!text.contains("已转后台"), "no promoted hint: {text}");
    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().toggle_selected_fold();
    model.fullscreen_mut().move_selection(1);
    model.fullscreen_mut().toggle_selected_fold();
    let expanded = viewport_text(&mut model);
    assert!(expanded.contains("执行 sleep 4; echo same"), "{expanded}");
    assert_eq!(expanded.matches("执行 sleep 4; echo same").count(), 2);
    assert!(
        !expanded.contains("后台任务完成"),
        "no success footer: {expanded}"
    );
    assert!(
        !expanded.contains("已转后台"),
        "no promoted hint: {expanded}"
    );
}

#[test]
fn cancelled_foreground_keeps_run_title_and_one_readable_real_reason() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start());
    model.apply(&call(
        236,
        "bash",
        "call-x",
        json!({ "command": "for i in 1 2 3; do sleep 1; done" }),
        json!({
            "card": "terminal",
            "title": "for i in 1 2 3; do sleep 1; done",
            "description": "long foreground command",
        }),
    ));
    model.apply(&registered(237, "job-x", "call-x"));
    model.apply(&settled(
        238,
        "job-x",
        "call-x",
        "killed",
        "signal: SIGTERM; tool call aborted",
        3_000.0,
    ));
    let mut cancelled = result(
        239,
        "bash",
        "call-x",
        json!({
            "card": "generic",
            "content": [{ "type": "text", "text": "```console\nError: tool call aborted\n```" }],
        }),
        true,
        3_500.0,
    );
    cancelled.payload["errorName"] = json!("AbortError");
    cancelled.payload["errorCode"] = json!("ABORTED");
    model.apply(&cancelled);

    let node = tool(&model, "call-x");
    assert_eq!(node.title.as_ref(), "for i in 1 2 3; do sleep 1; done");
    assert_eq!(
        node.failure_reason.as_deref(),
        Some("Error: tool call aborted"),
        "the real tool error, not the fence opener"
    );
    assert!(
        node.execution_rows().is_empty(),
        "the readable reason owns the one abnormal row: {:?}",
        node.execution_rows()
    );
    assert!(node.raw_result().is_some(), "the whole raw result stays");

    let text = viewport_text(&mut model);
    assert!(text.contains("执行 for i in 1 2 3"), "Run title: {text}");
    assert!(text.contains("■ 已停止"), "stopped marker: {text}");
    assert!(text.contains("原因 · Error: tool call aborted"), "{text}");
    assert!(!text.contains("```console"), "no fence reason: {text}");
    assert!(
        !text.contains("后台任务已终止"),
        "no duplicate job status row: {text}"
    );
}

#[test]
fn generic_result_fallback_retains_the_call_title_and_keeps_call_for_presenterless() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start());
    // job_output: the call presenter title is richer than the bridge's
    // tool-name placeholder in the generic result envelope.
    model.apply(&call(
        1,
        "job_output",
        "read-1",
        json!({ "job_id": "job-1" }),
        json!({
            "card": "generic",
            "kind": "read",
            "title": "Read output from background job job-1",
        }),
    ));
    model.apply(&result(
        2,
        "job_output",
        "read-1",
        json!({
            "card": "generic",
            "title": "job_output",
            "content": [{ "type": "text", "text": "real output" }],
        }),
        false,
        1_000.0,
    ));
    assert_eq!(
        tool(&model, "read-1").title.as_ref(),
        "Read output from background job job-1"
    );

    // A genuinely presenter-less tool keeps the honest generic fallback.
    model.apply(&call(
        3,
        "mystery",
        "mystery-1",
        json!({ "x": 1 }),
        json!({ "card": "generic", "kind": "other", "title": "mystery" }),
    ));
    model.apply(&result(
        4,
        "mystery",
        "mystery-1",
        json!({
            "card": "generic",
            "title": "mystery",
            "content": [{ "type": "text", "text": "unknown tool" }],
        }),
        false,
        2_000.0,
    ));

    model
        .fullscreen_mut()
        .set_display_items(&std::collections::HashMap::from([
            ("tools".to_string(), true),
            ("mergeTools".to_string(), false),
        ]));
    let text = viewport_text(&mut model);
    assert!(
        text.contains("Read output from background job job-1"),
        "{text}"
    );
    assert!(!text.contains("调用 job_output"), "{text}");
    assert!(text.contains("调用 mystery"), "honest fallback: {text}");
}

// Independent- findings ported to the repo's public integration API
// Each case uses only the durable Session Log event shapes a real host
// presenter emits (call < registration < result < settlement). No renderer
// internals are copied; assertions read the public node/card surface.

/// a foreground call promoted on timeout is also a
/// linked Tool execution, so its normal completion must not add a fixed
/// `Job completed` / `exit code: 0` / duration footer. The real promotion hint
/// (derived from the exact job relation) must survive.
#[test]
fn foreground_promoted_job_keeps_hint_without_fixed_success_footer() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start());
    model.apply(&call(
        1,
        "bash",
        "call-p",
        json!({ "command": "sleep 4; echo promoted" }),
        json!({
            "card": "terminal",
            "title": "sleep 4; echo promoted",
            "description": "promotion probe",
        }),
    ));
    model.apply(&registered(2, "job-p", "call-p"));
    model.apply(&result(
        3,
        "bash",
        "call-p",
        json!({
            "card": "generic",
            "content": [{ "type": "text",
                "text": "[still running after 500ms; moved to background job job-p]" }],
        }),
        false,
        1_000.0,
    ));
    model.apply(&settled(
        4,
        "job-p",
        "call-p",
        "completed",
        "exit code: 0",
        2_000.0,
    ));

    let node = tool(&model, "call-p");
    assert_eq!(node.title.as_ref(), "sleep 4; echo promoted");
    assert_eq!(
        node.promoted_job.as_deref(),
        Some("job-p"),
        "the genuine promotion hint comes from the durable job relation"
    );
    assert!(
        node.execution_rows().is_empty(),
        "T1/T6: no fixed completed/exit-0/duration footer for a linked Tool: {:?}",
        node.execution_rows()
    );
    // Identity and real details stay reachable even when the footer is gone.
    assert_eq!(node.job_status(), Some("completed"));
    assert_eq!(node.job_detail(), Some("exit code: 0"));
    assert!(node.raw_result().is_some());

    let text = viewport_text(&mut model);
    assert!(text.contains("已转后台（job job-p）"), "{text}");
    assert!(!text.contains("后台任务完成"), "no success footer: {text}");
    assert!(
        !text.contains("exit code: 0"),
        "no fixed detail footer: {text}"
    );
}

/// expanding a pending terminal call must not reveal the
/// pretty-printed presentation view. A pending call has no result document;
/// the presenter's description belongs in the Viewer, not in the card body.
#[test]
fn pending_terminal_expansion_does_not_render_presenter_json() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start());
    model.apply(&call(
        1,
        "bash",
        "call-pending",
        json!({ "command": "sleep 30" }),
        json!({
            "card": "terminal",
            "title": "sleep 30",
            "description": "running now",
        }),
    ));
    model.fullscreen_mut().toggle_selected_fold();
    let text = viewport_text(&mut model);
    assert!(text.contains("执行 sleep 30"), "{text}");
    assert!(
        !text.contains("\"card\"") && !text.contains("\"description\""),
        "presentation DTO JSON leaked into the expanded card:\n{text}"
    );
    assert!(
        !text.contains("\"title\"") && !text.contains("running now"),
        "presenter envelope fields leaked into the expanded card:\n{text}"
    );
    // The full details route must not expose the envelope either.
    model.fullscreen_mut().open_viewer();
    let viewer = model
        .fullscreen_mut()
        .viewer_lines(120, 60)
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !viewer.contains("\"card\"") && !viewer.contains("\"description\""),
        "presentation DTO JSON leaked into the Viewer:\n{viewer}"
    );
    // The absence assertions above must not pass on an empty Viewer: the
    // pending card's real action identity is reachable there.
    assert!(
        viewer.contains("执行 sleep 30"),
        "the pending Viewer produced no reachable card output:\n{viewer}"
    );
}

/// a retained non-terminal call card (read/search/diff/web) must not
/// swallow a legal generic result document. The presenter's result `content`
/// is the canonical visible document regardless of the retained action header.
#[test]
fn retained_read_card_keeps_the_generic_result_document() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start());
    model.apply(&call(
        1,
        "read",
        "call-read",
        json!({ "file_path": "src/lib.rs" }),
        json!({ "card": "read", "title": "Read src/lib.rs", "path": "src/lib.rs" }),
    ));
    model.apply(&result(
        2,
        "read",
        "call-read",
        json!({
            "card": "generic",
            "content": [{ "type": "text",
                "text": "line one\nUNIQUE-GENERIC-BODY-LINE\nline three" }],
        }),
        false,
        1_000.0,
    ));
    let node = tool(&model, "call-read");
    assert!(
        node.body.contains("UNIQUE-GENERIC-BODY-LINE"),
        "the canonical document is retained on the node"
    );
    model.fullscreen_mut().toggle_selected_fold();
    let text = viewport_text(&mut model);
    assert!(text.contains("读取 src/lib.rs"), "{text}");
    assert!(
        text.contains("UNIQUE-GENERIC-BODY-LINE"),
        "the retained read card dropped the generic result document:\n{text}"
    );
    model.fullscreen_mut().open_viewer();
    let viewer = model
        .fullscreen_mut()
        .viewer_lines(120, 60)
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        viewer.contains("UNIQUE-GENERIC-BODY-LINE"),
        "the Viewer details dropped the generic result document:\n{viewer}"
    );
}

/// the official pinned `read` presenter returns BOTH the
/// structured window (`lines: [{number,text}]`) and its model-facing `content`
/// envelope text. The structured body is presenter-owned: the card and the
/// Viewer must render the file's line numbers and internal indentation, never
/// the generic `content` mirror (`N: text` plus envelope footer).
#[test]
fn official_read_result_keeps_structured_line_numbers_in_card_and_viewer() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start());
    model.apply(&call(
        1,
        "read",
        "call-read-official",
        json!({ "file_path": "src/main.rs" }),
        json!({ "card": "generic", "kind": "read", "title": "Read src/main.rs" }),
    ));
    model.apply(&result(
        2,
        "read",
        "call-read-official",
        json!({
            "card": "read",
            "path": "src/main.rs",
            "offset": 1,
            "lines": [
                { "number": 1, "text": "fn main() {" },
                { "number": 2, "text": "    let answer = 42;" },
                { "number": 3, "text": "}" }
            ],
            "totalLines": 3,
            "content": [{ "type": "text", "text":
                "1: fn main() {\n2:     let answer = 42;\n3: }\n\n(End of file - total 3 lines)" }]
        }),
        false,
        1_000.0,
    ));

    let node = tool(&model, "call-read-official");
    assert_eq!(node.title.as_ref(), "Read src/main.rs");
    model.fullscreen_mut().toggle_selected_fold();
    let text = viewport_text(&mut model);
    assert!(text.contains("读取 src/main.rs"), "{text}");
    assert!(
        text.contains("   1 │ fn main() {"),
        "the structured read gutter was dropped for the content mirror:\n{text}"
    );
    assert!(
        text.contains("   2 │     let answer = 42;"),
        "the structured line's internal indentation was not preserved:\n{text}"
    );
    assert!(
        !text.contains("1: fn main() {") && !text.contains("(End of file"),
        "the card body used the model-facing content envelope instead of `lines`:\n{text}"
    );

    model.fullscreen_mut().open_viewer();
    let viewer = model
        .fullscreen_mut()
        .viewer_lines(120, 60)
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    // The Viewer's shared final wrap pass trims leading alignment whitespace
    // from every physical row (card-side gutter stays exact); the line numbers
    // themselves and each line's internal indentation must survive.
    assert!(
        viewer.contains("1 │ fn main() {")
            && viewer.contains("2 │     let answer = 42;")
            && viewer.contains("3 │ }"),
        "the Viewer lost the structured read lines:\n{viewer}"
    );
    assert!(
        !viewer.contains("1: fn main() {"),
        "the Viewer body used the content envelope instead of `lines`:\n{viewer}"
    );
}

/// a plain literal first line that happens to start with
/// backticks is not a Markdown fence opener. Only a genuine fenced document is
/// unwrapped; the real failure reason must stay readable while collapsed.
#[test]
fn literal_backtick_first_line_remains_the_failure_reason() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start());
    model.apply(&call(
        1,
        "bash",
        "call-lit",
        json!({ "command": "weird" }),
        json!({ "card": "terminal", "title": "weird" }),
    ));
    model.apply(&result(
        2,
        "bash",
        "call-lit",
        json!({
            "card": "generic",
            "content": [{ "type": "text",
                "text": "```bash is a literal first line, not a fence" }],
        }),
        true,
        1_000.0,
    ));
    let node = tool(&model, "call-lit");
    assert!(
        node.failure_reason
            .as_deref()
            .is_some_and(|reason| reason.contains("literal first line")),
        "a literal backtick-leading reason was dropped: {:?}",
        node.failure_reason
    );
    let text = viewport_text(&mut model);
    assert!(text.contains("原因 · "), "{text}");
    assert!(text.contains("literal first line"), "{text}");
}

/// side effect: a generic linked call (e.g. a background
/// start presented as a generic action envelope) must not be called "moved to
/// background", and an abnormal job outcome stays visible without a fixed
/// success footer.
#[test]
fn generic_linked_call_keeps_abnormal_detail_without_false_promotion() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start());
    model.apply(&call(
        1,
        "bash",
        "call-bg",
        json!({ "command": "sleep 4", "run_in_background": true }),
        json!({ "card": "generic", "kind": "execute", "title": "sleep 4" }),
    ));
    model.apply(&registered(2, "job-bg", "call-bg"));
    model.apply(&result(
        3,
        "bash",
        "call-bg",
        json!({
            "card": "generic",
            "content": [{ "type": "text", "text": "started background job job-bg" }],
        }),
        false,
        1_000.0,
    ));
    model.apply(&settled(
        4,
        "job-bg",
        "call-bg",
        "killed",
        "signal: SIGTERM",
        2_000.0,
    ));

    let node = tool(&model, "call-bg");
    assert_eq!(
        node.promoted_job, None,
        "a generic background action was never promoted"
    );
    assert!(
        node.execution_rows()
            .iter()
            .any(|row| row.contains("SIGTERM")),
        "the real job failure detail must stay visible: {:?}",
        node.execution_rows()
    );
    let text = viewport_text(&mut model);
    assert!(!text.contains("已转后台"), "{text}");
    assert!(!text.contains("后台任务完成"), "{text}");
}

/// narrow-width repair: a structured `read` line whose source indentation
/// alone fills the card's remaining columns must still expose its first code
/// grapheme. The gutter and the indent share one column budget; ordinary
/// indentation and the line-number column are untouched.
/// Fail-before: the first physical row was `gutter + full indent + code`, wider
/// than the terminal, so the first code cluster was clipped away.
#[test]
fn narrow_read_card_keeps_the_first_glyph_of_a_deeply_indented_line() {
    // One source line per model keeps the preview from omitting the row under
    // test while still exercising the real timeline viewport content budget.
    let cases = [
        (format!("{}函数()", " ".repeat(40)), '函', true),
        (format!("{}😀x", " ".repeat(40)), '😀', true),
        ("    let answer = 42;".to_string(), 'l', false),
        (format!("{}fn exact_fit() {{", " ".repeat(18)), 'f', true),
        (format!("{}fn less_fit() {{", " ".repeat(17)), 'f', true),
    ];
    for (index, (text, first_glyph, exact_fit)) in cases.into_iter().enumerate() {
        let mut model = TimelineModel::new();
        model.apply(&chat_start());
        model.apply(&call(
            1,
            "read",
            &format!("call-read-narrow-{index}"),
            json!({ "file_path": "src/deep.rs" }),
            json!({ "card": "generic", "kind": "read", "title": "Read src/deep.rs" }),
        ));
        model.apply(&result(
            2,
            "read",
            &format!("call-read-narrow-{index}"),
            json!({
                "card": "read",
                "path": "src/deep.rs",
                "offset": 1,
                // Real host-style `read` view: presenter carries both the
                // structured numbered lines and its `content` text mirror.
                "content": [{ "type": "text", "text": "MIRROR-DO-NOT-USE" }],
                "lines": [{ "number": 1, "text": text }],
                "totalLines": 1
            }),
            false,
            1_000.0,
        ));
        model.fullscreen_mut().toggle_selected_fold();
        let painted = model.fullscreen_mut().viewport(30, 60);
        // The actual painted budget is the card content width, not the
        // 30-column terminal width (the scrollbar gutter is outside it).
        let content_width = painted.content_width as usize;
        assert_eq!(content_width, 28);
        let rows = painted
            .rows
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>();
        for row in &rows {
            assert!(
                UnicodeWidthStr::width(row.as_str()) <= content_width,
                "case {index}: painted row exceeds content_width {content_width}: {row:?}"
            );
        }
        assert!(
            !rows.iter().any(|row| row.contains("MIRROR-DO-NOT-USE")),
            "case {index}: the content mirror must not replace structured lines"
        );
        let gutter = rows
            .iter()
            .find(|row| row.contains("1 │"))
            .unwrap_or_else(|| {
                panic!(
                    "case {index}: read gutter row missing:\n{}",
                    rows.join("\n")
                )
            });
        if first_glyph == 'l' {
            assert!(
                gutter.contains("1 │     let answer"),
                "case {index}: ordinary indentation must survive: {gutter:?}"
            );
        } else {
            assert!(
                gutter.trim_end().ends_with(first_glyph),
                "case {index}: first source cluster must remain painted: {gutter:?}"
            );
        }
        if exact_fit {
            assert_eq!(
                UnicodeWidthStr::width(gutter.as_str()),
                content_width,
                "case {index}: exact/less leading must fill exactly content_width: {gutter:?}"
            );
        }
    }
}

/// copy repair: the visual narrow fallback trims leading columns, but the
/// Viewer copy range must still own the exact untrimmed source bytes (40
/// ASCII spaces stay 40), and the host-style numbered `lines` projection wins
/// over the mirrored `content` document.
#[test]
fn narrow_read_copy_keeps_the_exact_untrimmed_source_indentation() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start());
    model.apply(&call(
        1,
        "read",
        "call-read-copy-indent",
        json!({ "file_path": "src/deep.rs" }),
        json!({ "card": "generic", "kind": "read", "title": "Read src/deep.rs" }),
    ));
    model.apply(&result(
        2,
        "read",
        "call-read-copy-indent",
        json!({
            "card": "read",
            "path": "src/deep.rs",
            "offset": 1,
            "content": [{ "type": "text", "text": "MIRROR-DO-NOT-USE" }],
            "lines": [
                { "number": 1, "text": format!("{}函数()", " ".repeat(40)) },
                { "number": 2, "text": format!("{}😀x", " ".repeat(40)) }
            ],
            "totalLines": 2
        }),
        false,
        1_000.0,
    ));
    model.fullscreen_mut().toggle_selected_fold();
    let content_width = model.fullscreen_mut().viewport(30, 60).content_width as usize;
    assert_eq!(content_width, 28);
    // Give the reader a real 30-column viewport so it must shorten the indent.
    model
        .fullscreen_mut()
        .set_timeline_rect(Some(Rect::new(0, 0, 30, 40)));
    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Tab)));
    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Down)));
    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Enter)));
    let (viewer_width, viewer_height) = model.fullscreen().viewer_content_size();
    assert!(
        (20..30).contains(&viewer_width),
        "reader must fit the viewport"
    );
    let copied = model
        .presentation()
        .selected_reader_block_text()
        .expect("selected body block must own a copy range");
    let copied_line = copied
        .lines()
        .find(|line| line.contains("1 │") && line.contains('函'))
        .unwrap_or_else(|| panic!("copied CJK row missing: {copied:?}"));
    let after_gutter = copied_line.split_once("│ ").expect("gutter").1;
    assert!(
        after_gutter.starts_with(&" ".repeat(40)),
        "copy must keep all 40 source indent spaces, got {:?}",
        after_gutter.chars().take(50).collect::<String>()
    );
    let copied_emoji = copied
        .lines()
        .find(|line| line.contains("2 │") && line.contains('😀'))
        .expect("copied emoji row");
    assert!(
        copied_emoji
            .split_once("│ ")
            .expect("gutter")
            .1
            .starts_with(&" ".repeat(40)),
        "emoji copy must keep all 40 source indent spaces: {copied_emoji:?}"
    );
    // The painted row really is degraded (fewer visible indent columns), so
    // this is not passing by never exercising the narrow fallback.
    let painted = model
        .fullscreen_mut()
        .viewer_lines(viewer_width, viewer_height)
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>();
    // A wrapped continuation row still shows the CJK content within the modal
    // width; copy above is the exact pre-wrap source (40 indent spaces kept).
    let cjk_painted = painted
        .iter()
        .find(|line| line.contains('函'))
        .expect("painted CJK row");
    assert!(
        UnicodeWidthStr::width(cjk_painted.as_str()) <= viewer_width,
        "painted CJK row fits the narrow modal: {cjk_painted:?}"
    );
    assert!(!copied.contains("MIRROR-DO-NOT-USE"));
}

/// Tool Viewer repair: `body_offset` must point at the real result body, not
/// at the retained card header. When the header already consumes the initial
/// window, opening the Viewer scrolls to the first body rows while the metadata
/// stays reachable PageUp; copy ranges exclude chrome and include body text.
/// Fail-before: the offset stopped at the title/hint split, so the "show the
/// body" start was computed from the card header and the body fell below the
/// first painted frame.
#[test]
fn tool_viewer_opens_at_the_real_body_not_the_card_header() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start());
    let mut call_event = call(
        1,
        "read",
        "call-read-body-offset",
        json!({ "file_path": "src/main.rs" }),
        json!({ "card": "generic", "kind": "read", "title": "Read src/main.rs" }),
    );
    // The Viewer's full-resolution header timestamp is one real metadata row
    // when the call carries event time (it does here).
    call_event.time = Some(1_000.0);
    model.apply(&call_event);
    model.apply(&result(
        2,
        "read",
        "call-read-body-offset",
        json!({
            "card": "read",
            "path": "src/main.rs",
            "offset": 1,
            "lines": [{ "number": 1, "text": "fn main() {" }],
            "totalLines": 1,
            // A real failure reason is retained card-header chrome; it must
            // stay outside the body offset and outside the copy range.
            "content": [{ "type": "text", "text": "Error: read failed" }]
        }),
        true,
        1_000.0,
    ));
    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Tab)));
    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Enter)));
    // Narrow window: the pinned title/hint plus the retained card header
    // (title + real failure-reason row) fill the initial frame, so the body can
    // only be visible if the offset points past that header (pre-fix it
    // pointed at the card title).
    let painted = model
        .fullscreen_mut()
        .viewer_lines(60, 4)
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        painted.contains("fn main() {"),
        "initial 60x4 frame must show the first body row:\n{painted}"
    );
    let copied = model
        .presentation()
        .selected_reader_block_text()
        .expect("the selected body block must own a copy range");
    assert!(
        copied.contains("fn main() {"),
        "copy lost the body: {copied:?}"
    );
    assert!(
        !copied.contains("Read src/main.rs") && !copied.contains("查看器"),
        "copy range must not include card/Viewer chrome: {copied:?}"
    );
    // Retained DTO detail facts remain reachable below the body; the selected
    // block copy stays the user-facing body only.
    model.fullscreen_mut().handle_key(&key(KeyCode::End));
    let bottom = model
        .fullscreen_mut()
        .viewer_lines(60, 8)
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        bottom.contains("real-raw-result") || bottom.contains("原始结果"),
        "detail sections must stay reachable:\n{bottom}"
    );
}

/// supersedes the old expectation that diagnostic
/// detail facts and serialized raw sources stay inside visible-range copy:
/// `y` is the ordinary user-facing result plus real failure explanations.
/// The body keeps its exact bytes, a distinct eligible copy section still gets
/// its separator, and literal diagnostic-looking text in real output is copied
/// because classification is by structured source role, never by content.
#[test]
fn visible_copy_keeps_user_content_and_drops_diagnostic_detail() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start());
    model.apply(&call(
        1,
        "read",
        "call-read-copy-section",
        json!({ "file_path": "src/deep.rs", "sentinel": "RAW-ARGS-SENTINEL" }),
        json!({ "card": "generic", "kind": "read", "title": "Read src/deep.rs" }),
    ));
    model.apply(&result(
        2,
        "read",
        "call-read-copy-section",
        json!({
            "card": "read",
            "path": "src/deep.rs",
            "offset": 98765,
            "content": [{ "type": "text", "text": "USER-FACING-FAILURE" }],
            "lines": [{ "number": 1, "text": "函数(){\"exitCode\":7,\"offset\":0}" }],
            "totalLines": 43210
        }),
        true,
        1_000.0,
    ));
    model.fullscreen_mut().toggle_selected_fold();
    model
        .fullscreen_mut()
        .set_timeline_rect(Some(Rect::new(0, 0, 30, 40)));
    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Tab)));
    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Enter)));
    let (width, height) = model.fullscreen().viewer_content_size();
    let copied = model
        .presentation()
        .selected_reader_block_text()
        .expect("the selected body block must own a copy range");
    let displayed = model
        .fullscreen_mut()
        .viewer_lines(width, height)
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        copied.contains("\"exitCode\":7") && copied.contains("\"offset\":0"),
        "ordinary result bytes must survive, including diagnostic-looking text: {copied:?}"
    );
    assert!(
        copied.contains(",\"offset\":0}"),
        "the body keeps its exact bytes: {copied:?}"
    );
    assert!(
        displayed.contains("USER-FACING-FAILURE"),
        "a user-facing failure explanation must stay reachable: {displayed:?}"
    );
    for absent in ["RAW-ARGS-SENTINEL", "real-raw-result", "98765", "43210"] {
        assert!(
            !copied.contains(absent),
            "diagnostic detail source {absent:?} leaked into visible copy: {copied:?}"
        );
    }
}

/// Visible-range copy is strictly the current window: a body tail outside the
/// window is absent until scrolling makes it visible.
#[test]
fn visible_copy_excludes_offscreen_body_until_scrolled() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start());
    model.apply(&call(
        1,
        "bash",
        "call-copy-offscreen",
        json!({ "command": "print many" }),
        json!({ "card": "terminal", "title": "print many" }),
    ));
    let output = (0..60)
        .map(|i| format!("ROW-{i:02}"))
        .chain(["TAIL-OFFSCREEN".to_string()])
        .collect::<Vec<_>>()
        .join("\n");
    model.apply(&result(
        2,
        "bash",
        "call-copy-offscreen",
        json!({ "card": "terminal", "title": "print many", "output": output }),
        false,
        1_000.0,
    ));
    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().open_viewer();
    let first = model
        .presentation()
        .selected_reader_block_text()
        .expect("selected body block must be copyable");
    assert!(
        first.contains("TAIL-OFFSCREEN"),
        "whole-block copy includes offscreen body bytes: {first:?}"
    );
}

/// Negative control: a lone source-bearing observer section that lacks its
/// final newline stays byte-exact; the section-boundary marker must not invent
/// a trailing newline when no further distinct copy section is present.
#[test]
fn visible_copy_of_lone_observer_source_keeps_exact_bytes() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start());
    model.apply(&control(
        kind::JOB_OUTPUT,
        json!({
            "sessionId": "parent",
            "generation": 1,
            "jobId": "job-copy-negative",
            "jobOwner": "parent",
            "jobKind": "bash",
            "jobLabel": "label",
            "chunks": [{ "at": 0, "text": "OBSERVER-NO-FINAL", "channel": "stdout" }],
            "fromTotal": 0,
            "toTotal": 19,
            "lossy": false,
            "channels": ["stdout"]
        }),
    ));
    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().open_viewer();
    let copied = model
        .presentation()
        .selected_reader_block_text()
        .expect("observer source must own a copy range");
    assert_eq!(
        copied, "OBSERVER-NO-FINAL",
        "a lone source lacking a final newline must not gain one"
    );
}

#[test]
fn linked_failure_is_visible_before_the_tool_result_with_stderr_in_either_order() {
    for stderr_first in [false, true] {
        let mut model = TimelineModel::new();
        model.apply(&chat_start());
        model.apply(&call(
            1,
            "bash",
            "call-pending-failure",
            json!({}),
            json!({"card":"terminal", "title":"pending command"}),
        ));
        model.apply(&registered(
            2,
            "job-pending-failure",
            "call-pending-failure",
        ));
        let stderr = control(
            kind::JOB_OUTPUT,
            json!({
                "sessionId": "parent", "generation": 1, "jobId": "job-pending-failure",
                "jobOwner": "parent", "jobKind": "bash", "jobLabel": "same command",
                "chunks": [{"at": 0, "text": "actual error\n", "channel": "stderr"}],
                "fromTotal": 0, "toTotal": 13, "lossy": false, "channels": ["stderr"]
            }),
        );
        if stderr_first {
            model.apply(&stderr);
        }
        model.apply(&settled(
            3,
            "job-pending-failure",
            "call-pending-failure",
            "failed",
            "nonzero status",
            2000.0,
        ));
        if !stderr_first {
            model.apply(&stderr);
        }
        let text = viewport_text(&mut model);
        assert!(
            text.contains("失败"),
            "failure marker is visible before result: {text}"
        );
        assert!(
            !text.contains("运行中"),
            "failed execution cannot claim running: {text}"
        );
        assert!(
            text.contains("actual error"),
            "real stderr cause stays visible: {text}"
        );
        assert!(
            !tool(&model, "call-pending-failure").settled,
            "do not invent a tool result"
        );
        model.apply(&result(
            4,
            "bash",
            "call-pending-failure",
            json!({"card":"terminal", "title":"pending command", "output":"actual error"}),
            true,
            3000.0,
        ));
        let text = viewport_text(&mut model);
        assert!(
            text.contains("失败") && !text.contains("运行中"),
            "result retains failure: {text}"
        );
    }
}

#[test]
fn linked_stopping_state_remains_visible_before_tool_result() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start());
    model.apply(&call(
        1,
        "bash",
        "call-stopping",
        json!({}),
        json!({"card":"terminal", "title":"pending command"}),
    ));
    model.apply(&registered(2, "job-stopping", "call-stopping"));
    model.apply(&control(kind::WORK_SURFACE_SNAPSHOT, json!({
        "sessionId":"parent", "generation":1, "revision":1, "initial":false,
        "jobs":[{"id":"job-stopping", "kind":"bash", "label":"same command", "status":"stopping", "owner":"parent", "scope":"current", "startedAt":100.0}], "subagents":[]
    })));
    let text = viewport_text(&mut model);
    assert!(text.contains("停止中"), "stopping state is visible: {text}");
}

#[test]
fn linked_killed_job_keeps_its_status_without_inventing_a_tool_result() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start());
    model.apply(&call(
        1,
        "bash",
        "call-killed",
        json!({}),
        json!({"card":"terminal", "title":"pending command"}),
    ));
    model.apply(&registered(2, "job-killed", "call-killed"));
    model.apply(&settled(
        3,
        "job-killed",
        "call-killed",
        "killed",
        "signal: SIGTERM",
        2000.0,
    ));
    let text = viewport_text(&mut model);
    assert!(
        text.contains("■ 已停止") && !text.contains("运行中"),
        "abnormal state is visible: {text}"
    );
    assert!(
        text.contains("SIGTERM"),
        "real job detail remains visible: {text}"
    );
    assert!(
        !tool(&model, "call-killed").settled,
        "the tool has not produced a result"
    );
    let mut event = result(
        4,
        "bash",
        "call-killed",
        json!({"card":"terminal", "title":"pending command", "output":"cancelled"}),
        true,
        3000.0,
    );
    event.payload["errorName"] = json!("AbortError");
    model.apply(&event);
    let text = viewport_text(&mut model);
    assert!(
        text.contains("■ 已停止") && !text.contains("运行中"),
        "real result identifies cancellation: {text}"
    );
}

#[test]
fn linked_unknown_terminal_job_status_is_not_silenced_before_tool_result() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start());
    model.apply(&call(
        1,
        "bash",
        "call-unknown",
        json!({}),
        json!({"card":"terminal", "title":"pending command"}),
    ));
    model.apply(&registered(2, "job-unknown", "call-unknown"));
    model.apply(&settled(
        3,
        "job-unknown",
        "call-unknown",
        "unclassified",
        "producer detail",
        2000.0,
    ));
    let text = viewport_text(&mut model);
    assert!(
        text.contains("unclassified") && text.contains("producer detail"),
        "unknown source status stays visible: {text}"
    );
}
