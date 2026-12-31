//! whitespace-copy repair — the missing source ship for a
//! whitespace-only first logical line of a channel run.
//!
//! Public Viewer copy actions and rendered rows only; synthetic presentation
//! events, no provider/PTY. These tests are red on `4cdea79` and green after
//! the source-range ownership fix in `fullscreen/projection.rs`.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use dsh_build_tui::dto::{PresentationEvent, kind};
use dsh_build_tui::fullscreen::FullscreenNodeKind;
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
    durable(
        seq,
        kind::TOOL_RESULT,
        json!({
            "turn": turn, "step": step, "name": "bash", "callId": id,
            "isError": false,
            "rawContent": [{ "type": "text", "text": output }],
            "rawMeta": { "exitCode": 0 },
            "view": { "card": "terminal", "title": format!("bash {id}"), "output": output },
        }),
    )
}

fn reg(seq: u32, job: &str, id: &str) -> PresentationEvent {
    durable(
        seq,
        kind::JOB_REGISTERED,
        json!({
            "jobId": job, "owner": "parent", "kind": "bash",
            "label": format!("label-{job}"), "startedAt": 100.0,
            "toolCall": { "callId": id, "rootCallId": id },
        }),
    )
}

fn batch_chunks(job: &str, chunks: &[(&str, &str)], flags: Value) -> PresentationEvent {
    let mut at = 0;
    let chunks: Vec<Value> = chunks
        .iter()
        .map(|(channel, text)| {
            let chunk = json!({ "at": at, "text": text, "channel": channel });
            at += text.len();
            chunk
        })
        .collect();
    let mut payload = json!({
        "sessionId": "parent", "generation": 1, "jobId": job,
        "jobOwner": "parent", "jobKind": "bash", "jobLabel": format!("label-{job}"),
        "chunks": chunks, "fromTotal": 0, "toTotal": at,
        "lossy": false, "channels": ["stdout"],
    });
    if let Some(object) = flags.as_object() {
        for (key, value) in object {
            payload[key] = value.clone();
        }
    }
    control(kind::JOB_OUTPUT, payload)
}

fn batch(job: &str, text: &str) -> PresentationEvent {
    batch_chunks(job, &[("stdout", text)], json!({}))
}

fn observed_scene(job: &str, chunks: &[(&str, &str)]) -> TimelineModel {
    let mut model = TimelineModel::new();
    model.apply(&chat("parent", 1));
    model.apply(&batch_chunks(job, chunks, json!({})));
    model
}

fn open_viewer(model: &mut TimelineModel) {
    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().open_viewer();
}

fn copy_visible(model: &mut TimelineModel, _width: usize, _height: usize) -> Option<String> {
    model.presentation().selected_reader_block_text()
}

fn copy_whole(model: &mut TimelineModel) -> Option<String> {
    model
        .copy_viewer_whole_block()
        .and_then(|action| action.text)
}

fn viewer_rows(model: &mut TimelineModel, width: usize) -> Vec<String> {
    model
        .fullscreen_mut()
        .viewer_lines(width, 4_000)
        .iter()
        .map(ToString::to_string)
        .collect()
}

/// The section header is UI chrome; derive it from the public section data so
/// the assertion does not depend on the active locale.
fn section_headers(model: &TimelineModel) -> Vec<String> {
    model
        .fullscreen()
        .nodes()
        .iter()
        .filter(|node| {
            matches!(
                node.kind,
                FullscreenNodeKind::Tool
                    | FullscreenNodeKind::Shell
                    | FullscreenNodeKind::JobOutput
            )
        })
        .flat_map(|node| {
            node.execution_sections()
                .iter()
                .map(|section| section.header.clone())
        })
        .collect()
}

fn assert_no_chrome(visible: &str, headers: &[String]) {
    for gutter in ["[stdout]", "[stderr]", "[log]"] {
        assert!(
            !visible.contains(gutter),
            "channel gutter {gutter} must stay chrome: {visible:?}"
        );
    }
    for header in headers {
        assert!(
            !visible.contains(header.as_str()),
            "section header must stay chrome: {visible:?}"
        );
    }
}

#[test]
fn whitespace_only_first_observed_line_keeps_its_bytes_and_delimiter() {
    // The wrapper trims a whitespace-only first line down to the channel
    // gutter row. That row still owns the real source bytes and delimiter.
    let long_spaces = format!("{}\nTAIL\n", " ".repeat(120));
    let sources = [
        "   \nTRAIL\n".to_string(),
        "   \n".to_string(),
        "   ".to_string(),
        "\t\t\nTRAIL\n".to_string(),
        "\u{3000}\u{3000}\nTRAIL\n".to_string(),
        "  \r\nTRAIL  \r\n".to_string(),
        long_spaces,
        "\n".to_string(),
        "\r\n".to_string(),
    ];
    for source in sources {
        let mut model = observed_scene("job-ws", &[("stdout", source.as_str())]);
        let headers = section_headers(&model);
        open_viewer(&mut model);
        let rows = viewer_rows(&mut model, 60);
        assert_eq!(
            copy_visible(&mut model, 60, 4_000).as_deref(),
            Some(source.as_str()),
            "visible copy reconstructs {source:?} exactly; rows={rows:?}"
        );
        assert_eq!(
            copy_whole(&mut model).as_deref(),
            Some(source.as_str()),
            "whole Y stays the primary document for {source:?}"
        );
        let visible = copy_visible(&mut model, 60, 4_000).expect("visible copy action");
        assert_no_chrome(&visible, &headers);
        assert_eq!(
            visible.matches('\n').count(),
            source.matches('\n').count(),
            "no synthetic soft-wrap LF for {source:?}"
        );
    }
}

#[test]
fn whitespace_only_later_line_is_a_passing_control() {
    // The repaired case is bounded to the gutter row: whitespace-only lines
    // after a normal line already copy through their empty physical row.
    for source in [
        "TRAIL\n   \nEND\n",
        "A\n\t\t\nB\n",
        "A\n\nB\n",
        "A\n\u{3000}\u{3000}\nB\n",
    ] {
        let mut model = observed_scene("job-control", &[("stdout", source)]);
        let headers = section_headers(&model);
        open_viewer(&mut model);
        let visible = copy_visible(&mut model, 60, 4_000).expect("visible copy action");
        assert_eq!(visible, source, "control line round-trips exactly");
        assert_no_chrome(&visible, &headers);
    }
}

#[test]
fn channel_change_whitespace_run_start_keeps_source_only_whitespace() {
    let cases: [(&[(&str, &str)], &str); 2] = [
        (&[("stdout", "A\n"), ("stderr", "   \nB\n")], "A\n   \nB\n"),
        (&[("stderr", "\t\nB\n"), ("stdout", "C\n")], "\t\nB\nC\n"),
    ];
    for (chunks, source) in cases {
        let mut model = observed_scene("job-channels", chunks);
        let headers = section_headers(&model);
        open_viewer(&mut model);
        let visible = copy_visible(&mut model, 60, 4_000).expect("visible copy action");
        assert_eq!(visible, source, "channel-run start round-trips exactly");
        assert_no_chrome(&visible, &headers);
        assert_eq!(copy_whole(&mut model).as_deref(), Some(source));
    }
}

#[test]
fn observer_block_owns_only_its_own_source_and_whole_copy_is_invariant() {
    let source = "   \nTRAIL\n";
    let mut model = observed_scene("job-window", &[("stdout", source)]);
    open_viewer(&mut model);
    model.fullscreen_mut().viewer_lines(60, 4_000);
    let visible = copy_visible(&mut model, 60, 4_000).expect("observer block copy");
    assert_eq!(
        visible, source,
        "the selected observer block owns its exact source"
    );
    let rows = viewer_rows(&mut model, 60);
    assert!(rows.iter().any(|row| row.contains("TRAIL")));
    assert_eq!(
        copy_whole(&mut model).as_deref(),
        Some(source),
        "whole Y is scroll-invariant and the source is the primary document"
    );
}

#[test]
fn multiple_retained_sections_keep_order_and_whitespace_bytes() {
    let mut model = TimelineModel::new();
    model.apply(&chat("parent", 1));
    model.apply(&call(1, 1, 1, "call-multi"));
    model.apply(&reg(2, "job-alpha", "call-multi"));
    model.apply(&reg(3, "job-beta", "call-multi"));
    model.apply(&batch("job-alpha", "   \nALPHA\n"));
    model.apply(&batch("job-beta", "\t\nBETA\n"));
    model.apply(&result(4, 1, 1, "call-multi", "CANONICAL\n"));
    let headers = section_headers(&model);
    assert_eq!(headers.len(), 2, "one retained section per real job");
    open_viewer(&mut model);
    model.fullscreen_mut().viewer_lines(80, 4_000);
    // Each retained section is its own block, in registration order. `y`
    // copies only the selected block; `Y` remains the canonical document.
    let mut copies = Vec::new();
    for _ in 0..8 {
        let copy = copy_visible(&mut model, 80, 4_000).expect("block copy");
        if copy.contains("ALPHA") || copy.contains("BETA") {
            copies.push(copy);
        }
        if copies.len() == 2 {
            break;
        }
        assert!(
            model
                .fullscreen_mut()
                .handle_key(&KeyEvent::new(KeyCode::Down, KeyModifiers::NONE))
        );
    }
    assert_eq!(
        copies,
        vec!["   \nALPHA\n".to_string(), "\t\nBETA\n".to_string()],
        "observer sections keep registration order and exact whitespace bytes"
    );
    for copy in &copies {
        for absent in ["job-beta", "{\"command\":\"probe\"}"] {
            assert!(
                !copy.contains(absent),
                "diagnostic detail source {absent:?} leaked into block copy: {copy:?}"
            );
        }
        assert_no_chrome(copy, &headers);
    }
    let whole = copy_whole(&mut model).expect("whole document copy");
    assert!(
        whole.contains("CANONICAL") && whole.contains("ALPHA") && whole.contains("BETA"),
        "Y covers the opened document (body + observer sources): {whole:?}"
    );
    assert!(
        !whole.contains("[stdout]") && !whole.contains("后台观察输出"),
        "observer chrome never enters the composite payload: {whole:?}"
    );
}

#[test]
fn all_chrome_metadata_only_section_still_produces_no_copy() {
    let mut model = observed_scene("job-empty", &[]);
    model.apply(&batch_chunks(
        "job-empty",
        &[],
        json!({ "lossy": true, "channels": [] }),
    ));
    open_viewer(&mut model);
    assert_eq!(copy_visible(&mut model, 60, 40), None, "nothing to copy");
    assert_eq!(copy_whole(&mut model), None, "no honest document");
    let rendered = viewer_rows(&mut model, 60).join("\n");
    assert!(
        !rendered.trim().is_empty(),
        "flags-only sections stay visible as chrome: {rendered:?}"
    );
}
