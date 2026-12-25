//! deterministic adversarial login snapshots, without random input or dependencies.
use std::panic::{AssertUnwindSafe, catch_unwind};

use dsh_build_tui::dto::{PresentationEvent, kind};
use dsh_build_tui::list_input::ListCursor;
use dsh_build_tui::login_picker::{
    LoginBrowser, LoginListRow, LoginModal, LoginPhase, LoginPrompt, LoginSettled,
};
use dsh_build_tui::tui::{TimelineModel, fit_picker_lines};
use serde_json::{Value, json};

// Debug deliberately omits modal input and row contents. Compare every field instead.
#[derive(Debug, PartialEq, Eq)]
struct Snapshot {
    revision: Option<u32>,
    phase: LoginPhase,
    title: String,
    rows: Vec<LoginListRow>,
    empty_hint: Option<String>,
    filter: String,
    filter_focused: bool,
    cursor: ListCursor,
    prompt: Option<LoginPrompt>,
    input: String,
    option_cursor: usize,
    browser: Option<LoginBrowser>,
    completing_message: Option<String>,
    settled: Option<LoginSettled>,
    closed: bool,
}

impl From<&LoginModal> for Snapshot {
    fn from(m: &LoginModal) -> Self {
        Self {
            revision: m.revision,
            phase: m.phase.clone(),
            title: m.title.clone(),
            rows: m.rows.clone(),
            empty_hint: m.empty_hint.clone(),
            filter: m.filter.text().to_string(),
            filter_focused: m.filter_focused,
            cursor: m.cursor,
            prompt: m.prompt.clone(),
            input: m.input.clone(),
            option_cursor: m.option_cursor,
            browser: m.browser.clone(),
            completing_message: m.completing_message.clone(),
            settled: m.settled.clone(),
            closed: m.closed,
        }
    }
}

#[derive(Clone)]
enum Expected {
    Ignore,
    Open(LoginPhase),
    Close,
}

struct Case {
    name: String,
    payload: Value,
    expected: Expected,
    revision: Option<u32>,
    rows: Option<usize>,
    options: Option<usize>,
}

fn listing() -> Value {
    json!({"revision":100,"phase":"listing","list":{"rows":[{"id":"target","label":"Target"}]}})
}

fn prompt() -> Value {
    json!({"revision":100,"phase":"prompting","prompt":{"kind":"select","message":"Choose","options":[{"id":"one"}]}})
}

fn browser() -> Value {
    json!({"revision":100,"phase":"waiting_browser","browser":{"url":"https://example.invalid","code":"code","message":"Wait"}})
}

fn case(
    name: impl Into<String>,
    payload: Value,
    expected: Expected,
    revision: Option<u32>,
) -> Case {
    Case {
        name: name.into(),
        payload,
        expected,
        revision,
        rows: None,
        options: None,
    }
}

fn matrix() -> Vec<Case> {
    let mut cases = Vec::new();
    for (name, payload) in [
        ("null", Value::Null),
        ("number", json!(7)),
        ("string", json!("text")),
        ("bool", json!(true)),
        ("array", json!([])),
        ("empty-object", json!({})),
    ] {
        cases.push(case(name, payload, Expected::Ignore, None));
    }
    for (name, phase) in [
        ("null", Value::Null),
        ("number", json!(3)),
        ("empty", json!("")),
        ("unknown", json!("wat")),
        ("case", json!("Listing")),
        ("long", json!("x".repeat(100_000))),
    ] {
        let mut payload = listing();
        payload["phase"] = phase;
        cases.push(case(
            format!("phase/{name}"),
            payload,
            Expected::Ignore,
            Some(100),
        ));
    }
    let mut missing = listing();
    missing.as_object_mut().unwrap().remove("phase");
    cases.push(case("phase/missing", missing, Expected::Ignore, Some(100)));
    for (name, revision, sortable) in [
        ("null", Value::Null, None),
        ("negative", json!(-1), None),
        ("zero", json!(0), Some(0)),
        ("max", json!(u32::MAX), Some(u32::MAX)),
        ("overflow", json!(u64::from(u32::MAX) + 1), None),
        ("fraction", json!(1.5), None),
        ("string", json!("3"), None),
        ("huge-float", json!(1e30), None),
        ("integral-float", json!(100.0), None),
    ] {
        let mut payload = listing();
        payload["revision"] = revision;
        cases.push(case(
            format!("revision/{name}"),
            payload,
            Expected::Open(LoginPhase::Listing),
            sortable,
        ));
    }
    let mut missing = listing();
    missing.as_object_mut().unwrap().remove("revision");
    cases.push(case(
        "revision/missing",
        missing,
        Expected::Open(LoginPhase::Listing),
        None,
    ));
    for (name, raw, revision) in [
        (
            "last-valid",
            r#"{"revision":1,"revision":100,"phase":"listing"}"#,
            Some(100),
        ),
        (
            "last-invalid",
            r#"{"revision":100,"revision":"3","phase":"listing"}"#,
            None,
        ),
    ] {
        cases.push(case(
            format!("revision/duplicate/{name}"),
            serde_json::from_str(raw).unwrap(),
            Expected::Open(LoginPhase::Listing),
            revision,
        ));
    }
    for (name, rows, count) in [
        ("wrong-type", json!({"id":"x"}), 0),
        ("null", Value::Null, 0),
        ("nonobjects", json!([null, 3, "x", false, []]), 0),
        ("missing-id", json!([{"label":"No id"}]), 0),
        ("empty-id", json!([{"id":""}]), 0),
        ("number-id", json!([{"id":7}]), 0),
        ("long-id", json!([{"id":"x".repeat(100_000)}]), 1),
        ("missing-label", json!([{"id":"fallback"}]), 1),
        ("unknown-status", json!([{"id":"x","status":"unknown"}]), 1),
        ("unknown-kind", json!([{"id":"x","kind":"unknown"}]), 1),
        ("duplicate-id", json!([{"id":"x"},{"id":"x"}]), 2),
        ("empty", json!([]), 0),
        (
            "ten-thousand",
            Value::Array(
                (0..10_000)
                    .map(|i| json!({"id":format!("row-{i}")}))
                    .collect(),
            ),
            10_000,
        ),
    ] {
        let mut payload = listing();
        payload["list"]["rows"] = rows;
        let mut c = case(
            format!("rows/{name}"),
            payload,
            Expected::Open(LoginPhase::Listing),
            Some(100),
        );
        c.rows = Some(count);
        cases.push(c);
    }
    for field in ["filter", "emptyHint"] {
        for (name, value) in [
            ("number", json!(7)),
            ("null", Value::Null),
            ("array", json!([])),
            ("long", json!("x".repeat(100_000))),
            ("controls", json!("\u{1b}[31m\n\r\t\u{0}")),
            ("cjk", json!("登录目标中文")),
            ("zwj", json!("👩‍💻👨‍👩‍👧‍👦")),
        ] {
            let mut payload = listing();
            payload["list"][field] = value;
            cases.push(case(
                format!("list/{field}/{name}"),
                payload,
                Expected::Open(LoginPhase::Listing),
                Some(100),
            ));
        }
    }
    for (name, value) in [
        ("null", Value::Null),
        ("number", json!(7)),
        ("string", json!("prompt")),
        ("array", json!([])),
        ("missing-kind", json!({})),
        ("unknown-kind", json!({"kind":"wat"})),
    ] {
        let mut payload = prompt();
        payload["prompt"] = value;
        cases.push(case(
            format!("prompt/{name}"),
            payload,
            Expected::Open(LoginPhase::Prompting),
            Some(100),
        ));
    }
    let mut payload = prompt();
    payload["prompt"].as_object_mut().unwrap().remove("message");
    cases.push(case(
        "prompt/missing-message",
        payload,
        Expected::Open(LoginPhase::Prompting),
        Some(100),
    ));
    for (name, value) in [
        ("null", Value::Null),
        ("number", json!(7)),
        ("object", json!({})),
    ] {
        let mut payload = prompt();
        payload["prompt"]["placeholder"] = value;
        cases.push(case(
            format!("prompt/placeholder/{name}"),
            payload,
            Expected::Open(LoginPhase::Prompting),
            Some(100),
        ));
    }
    for (name, value, count) in [
        ("nonarray", json!({}), 0),
        ("null", Value::Null, 0),
        ("nonobjects", json!([null, 7, "x", false, []]), 0),
        ("missing-id", json!([{"label":"x"}]), 0),
        ("empty-id", json!([{"id":""}]), 0),
        ("number-id", json!([{"id":7}]), 0),
        (
            "ten-thousand",
            Value::Array(
                (0..10_000)
                    .map(|i| json!({"id":format!("option-{i}")}))
                    .collect(),
            ),
            10_000,
        ),
    ] {
        let mut payload = prompt();
        payload["prompt"]["options"] = value;
        let mut c = case(
            format!("prompt/options/{name}"),
            payload,
            Expected::Open(LoginPhase::Prompting),
            Some(100),
        );
        c.options = Some(count);
        cases.push(c);
    }
    for field in ["url", "code", "message"] {
        for (name, value) in [
            ("null", Value::Null),
            ("number", json!(7)),
            ("array", json!([])),
            ("ansi", json!("\u{1b}[31mred\u{1b}[0m")),
            ("newline", json!("first\nsecond")),
            ("nul", json!("before\u{0}after")),
        ] {
            let mut payload = browser();
            payload["browser"][field] = value;
            cases.push(case(
                format!("browser/{field}/{name}"),
                payload,
                Expected::Open(LoginPhase::WaitingBrowser),
                Some(100),
            ));
        }
    }
    let mut payload = browser();
    payload["browser"]["url"] = json!(format!("https://example.invalid/{}", "x".repeat(100_000)));
    cases.push(case(
        "browser/long-url",
        payload,
        Expected::Open(LoginPhase::WaitingBrowser),
        Some(100),
    ));
    for (name, settled) in [
        ("unknown-tone", json!({"tone":"wat"})),
        ("unknown-outcome", json!({"outcome":"wat"})),
        ("null", Value::Null),
        ("number", json!(7)),
    ] {
        cases.push(case(
            format!("settled/{name}"),
            json!({"revision":100,"phase":"closed","settled":settled}),
            Expected::Close,
            Some(100),
        ));
    }
    let mut nested = Value::Null;
    for _ in 0..96 {
        nested = json!({"nested":nested});
    }
    cases.push(case(
        "nested/nonobject",
        json!([nested.clone()]),
        Expected::Ignore,
        None,
    ));
    let mut payload = listing();
    payload["list"]["rows"] = json!([{"id":nested.clone()}]);
    let mut c = case(
        "nested/row-id",
        payload,
        Expected::Open(LoginPhase::Listing),
        Some(100),
    );
    c.rows = Some(0);
    cases.push(c);
    let mut payload = prompt();
    payload["prompt"]["kind"] = nested;
    cases.push(case(
        "nested/prompt-kind",
        payload,
        Expected::Open(LoginPhase::Prompting),
        Some(100),
    ));
    cases.push(case(
        "completing/nul",
        json!({"revision":100,"phase":"completing","completing":{"message":"a\u{0}b"}}),
        Expected::Open(LoginPhase::Completing),
        Some(100),
    ));
    // Cross-field conflicts: requires unknown/missing phases to ignore the entire frame.
    cases.push(case(
        "phase/unknown-with-settled",
        json!({"revision":100,"phase":"wat","settled":null}),
        Expected::Ignore,
        Some(100),
    ));
    cases.push(case(
        "phase/missing-with-settled",
        json!({"revision":100,"settled":null}),
        Expected::Ignore,
        Some(100),
    ));
    cases
}

fn event(payload: Value) -> PresentationEvent {
    PresentationEvent::new(u32::MAX, kind::LOGIN_ATTEMPT, payload).with_control(true)
}

fn render(m: &LoginModal) {
    let lines = m.render_lines();
    for width in [0, 1, usize::MAX] {
        let _ = fit_picker_lines(lines.clone(), width);
    }
}

fn seed(phase: LoginPhase, revision: Option<u32>) -> LoginModal {
    let payload = if phase == LoginPhase::Listing {
        listing()
    } else {
        prompt()
    };
    let mut modal = LoginModal::from_payload(&payload).unwrap();
    modal.revision = revision;
    modal.title = "seed-title".into();
    modal.input = "seed-input".into();
    if phase == LoginPhase::Listing {
        modal.filter.set_text("target");
        modal.filter_focused = true;
    }
    modal
}

fn check_case(c: &Case) {
    let opened = LoginModal::from_payload(&c.payload);
    match &c.expected {
        Expected::Open(phase) => {
            let m = opened
                .as_ref()
                .expect("legal phase opens even when optional fields degrade");
            assert_eq!(&m.phase, phase);
            assert_eq!(m.revision, c.revision);
            if let Some(count) = c.rows {
                assert_eq!(m.rows.len(), count);
            }
            if let Some(count) = c.options {
                assert_eq!(m.prompt.as_ref().unwrap().options.len(), count);
            }
        }
        Expected::Ignore | Expected::Close => {
            assert!(opened.is_none(), "invalid or settled frame must not open")
        }
    }
    if let Some(m) = &opened {
        render(m);
    }
    let mut unopened_model = TimelineModel::new();
    unopened_model.apply(&event(c.payload.clone()));
    assert_eq!(
        unopened_model.login().map(Snapshot::from),
        opened.as_ref().map(Snapshot::from)
    );

    for phase in [LoginPhase::Listing, LoginPhase::Prompting] {
        // No u32 revision precedes zero: explicitly seed the documented None watermark.
        let initial_revision = if c.revision == Some(0) { None } else { Some(5) };
        if let Some(revision) = c.revision {
            assert!(
                initial_revision.is_none_or(|current| revision > current),
                "shape cases must reach the parser"
            );
        }
        let mut m = seed(phase, initial_revision);
        let before = Snapshot::from(&m);
        let mut model = TimelineModel::new();
        model.apply(&event(listing()));
        *model.login_mut().unwrap() = m.clone();
        m.apply_payload(&c.payload);
        model.apply(&event(c.payload.clone()));
        if c.revision.is_none() || matches!(c.expected, Expected::Ignore) {
            assert_eq!(
                Snapshot::from(&m),
                before,
                "rejected frame changed complete modal state"
            );
            assert_eq!(
                model.login().map(Snapshot::from),
                Some(before),
                "rejected control frame changed or closed modal"
            );
            let legal_low =
                json!({"revision":6,"phase":"completing","completing":{"message":"Recovered"}});
            m.apply_payload(&legal_low);
            model.apply(&event(legal_low));
            assert_eq!(m.phase, LoginPhase::Completing);
            assert_eq!(m.revision, Some(6));
            assert_eq!(model.login().map(Snapshot::from), Some(Snapshot::from(&m)));
        } else {
            match &c.expected {
                Expected::Open(phase) => {
                    assert_eq!(&m.phase, phase);
                    assert_eq!(m.revision, c.revision);
                    assert!(!m.closed);
                    if let Some(count) = c.rows {
                        assert_eq!(m.rows.len(), count);
                    }
                    if let Some(count) = c.options {
                        assert_eq!(m.prompt.as_ref().unwrap().options.len(), count);
                    }
                    assert_eq!(model.login().map(Snapshot::from), Some(Snapshot::from(&m)));
                }
                Expected::Close => {
                    assert!(m.closed);
                    assert_eq!(m.phase, LoginPhase::Settled);
                    assert!(!model.login_open());
                }
                Expected::Ignore => unreachable!(),
            }
        }
        render(&m);
        if let Some(m) = model.login() {
            render(m);
        }
    }
}

#[test]
fn deterministic_adversarial_payload_matrix() {
    let cases = matrix();
    eprintln!("W10 deterministic matrix: {} cases", cases.len());
    let mut failures = Vec::new();
    for c in cases {
        // Finish exercising the fixed table, then fail with compact case names rather than huge values.
        if catch_unwind(AssertUnwindSafe(|| check_case(&c))).is_err() {
            failures.push(c.name);
        }
    }
    assert!(
        failures.is_empty(),
        "adversarial cases failed: {failures:?}"
    );
}

#[test]
fn nonfinite_revisions_cannot_cross_the_json_boundary() {
    for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert!(serde_json::Number::from_f64(value).is_none());
    }
    for raw in [
        "NaN",
        "Infinity",
        "-Infinity",
        "{\"revision\":NaN,\"phase\":\"listing\"}",
    ] {
        assert!(serde_json::from_str::<Value>(raw).is_err());
    }
    let parsed: Value =
        serde_json::from_str(r#"{"revision":1,"revision":100,"phase":"listing"}"#).unwrap();
    assert_eq!(
        parsed["revision"],
        json!(100),
        "duplicate keys use their last value"
    );
}
