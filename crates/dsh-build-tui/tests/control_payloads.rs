//! Stable control-payload wire test.
//!
//! The authentic cases are driven by the checked-in fixture produced by the
//! real TS builders (`chatStartEvent` + `prependInitialConfig`); nothing in
//! this file hand-copies that producer payload. The malformed/legacy/unknown
//! cases are synthetic and deliberately separate: they pin today's per-field
//! degradation, not a stronger contract.
//!
//! These assertions are about observed model effects, so a decoder rename or a
//! dropped field fails here even when the struct still compiles.

use std::collections::HashMap;

use dsh_build_tui::dto::{PresentationEvent, kind};
use dsh_build_tui::fullscreen::{FullscreenNodeKind, ScreenMode};
use dsh_build_tui::tui::{ImageLimits, TimelineModel};
use serde_json::{Value, json};

const TS_WIRE: &str =
    include_str!("../../../packages/dsh-build-plugin/tests/fixtures/control-payloads.json");

fn fixture_events() -> Vec<PresentationEvent> {
    let root: Value = serde_json::from_str(TS_WIRE).expect("fixture is valid JSON");
    serde_json::from_value(root["events"].clone()).expect("fixture events are PresentationEvents")
}

fn display_event(events: &[PresentationEvent]) -> &PresentationEvent {
    events
        .iter()
        .find(|event| event.kind == kind::DISPLAY_CONFIG)
        .expect("fixture carries the real display_config batch")
}

fn chat_start_events(events: &[PresentationEvent]) -> Vec<&PresentationEvent> {
    events
        .iter()
        .filter(|event| event.kind == kind::CHAT_START)
        .collect()
}

fn ev(seq: u32, kind: &str, payload: Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn control(kind: &str, payload: Value) -> PresentationEvent {
    ev(u32::MAX, kind, payload).with_control(true)
}

fn thinking_collapsed(model: &TimelineModel) -> Option<bool> {
    model
        .fullscreen()
        .nodes()
        .iter()
        .rev()
        .find(|node| node.kind == FullscreenNodeKind::Thinking)
        .map(|node| node.collapsed)
}

#[test]
fn authentic_display_config_fixture_applies_to_the_model() {
    let events = fixture_events();
    let display = display_event(&events);
    let mut model = TimelineModel::new();

    model.apply(display);

    let payload = &display.payload;
    assert_eq!(
        model.display_preset(),
        payload["preset"].as_str(),
        "preset is the producer's open-vocabulary value"
    );

    let expected_items: HashMap<String, bool> = payload["items"]
        .as_object()
        .expect("producer items is an object")
        .iter()
        .map(|(id, on)| (id.clone(), on.as_bool().unwrap_or(false)))
        .collect();
    assert_eq!(
        model.display_items(),
        &expected_items,
        "the real item snapshot replaces the model map"
    );

    let minimal = &payload["minimal"];
    assert_eq!(
        model.visibility().tool,
        minimal["showTool"].as_bool().unwrap()
    );
    assert_eq!(
        model.visibility().thinking,
        minimal["showThinking"].as_bool().unwrap()
    );
    assert_eq!(
        model.visibility().step,
        minimal["showStep"].as_bool().unwrap()
    );
    assert_eq!(
        model.fullscreen().show_timeline(),
        payload["timeline"]["enabled"].as_bool().unwrap()
    );

    // `thinking.default` is a real applied semantic: settle a Thinking node
    // under the fixture's producer value ("expanded") and keep it expanded.
    model.apply(&ev(
        1,
        kind::ASSISTANT_MESSAGE,
        json!({ "thinking": "fixture reasoning", "content": "answer" }),
    ));
    assert_eq!(thinking_collapsed(&model), Some(false));
}

#[test]
fn authentic_chat_start_fixtures_apply_identity_lineage_limits_and_mode() {
    let events = fixture_events();
    let chats = chat_start_events(&events);
    assert_eq!(chats.len(), 2, "direct + branch fixture events");

    let direct = chats[0];
    let mut model = TimelineModel::new();
    model.apply(direct);

    let payload = &direct.payload;
    assert_eq!(model.session_id(), payload["sessionId"].as_str());
    assert_eq!(model.session_cwd(), payload["cwd"].as_str());
    let summary = model
        .exit_summary_line()
        .expect("bound session prints summary");
    assert!(summary.contains(payload["title"].as_str().unwrap()));
    assert_eq!(
        model.screen_mode(),
        ScreenMode::Minimal,
        "the fixture's startupScreenMode is applied on the first chat_start"
    );
    assert_eq!(
        model.image_limits().max_bytes,
        payload["imageLimits"]["maxImageBytes"].as_u64().unwrap() as usize
    );
    assert_eq!(
        model.image_limits().max_count,
        payload["imageLimits"]["maxImagesPerMessage"]
            .as_u64()
            .unwrap() as usize
    );
    assert_eq!(
        model.presentation().tz_offset_minutes(),
        payload["tzOffsetMinutes"].as_i64().unwrap()
    );

    let branch = chats[1];
    model.apply(branch);
    let payload = &branch.payload;
    assert_eq!(model.session_id(), payload["sessionId"].as_str());
    assert_eq!(model.parent_session(), payload["parentSession"].as_str());
    assert_eq!(model.parent_title(), payload["parentTitle"].as_str());
    let summary = model
        .exit_summary_line()
        .expect("bound session prints summary");
    assert!(summary.contains(payload["title"].as_str().unwrap()));
}

#[test]
fn unknown_future_keys_keep_the_raw_payload_and_known_effects() {
    let events = fixture_events();
    let mut direct = chat_start_events(&events)[0].clone();
    direct
        .payload
        .as_object_mut()
        .expect("producer payload object")
        .insert("futureControlKey".into(), json!({ "opaque": true }));
    let mut model = TimelineModel::new();
    model.apply(&direct);
    assert_eq!(model.session_id(), Some("fixture-session"));
    assert_eq!(model.session_cwd(), Some("/repo/dsh-build"));
    assert_eq!(
        direct.payload["futureControlKey"],
        json!({ "opaque": true }),
        "decoding a view never rewrites the event payload"
    );

    let mut display = display_event(&events).clone();
    display
        .payload
        .as_object_mut()
        .expect("producer payload object")
        .insert("futureDisplayKey".into(), json!(7));
    let mut model = TimelineModel::new();
    model.apply(&display);
    assert_eq!(model.display_preset(), Some("custom"));
    assert_eq!(display.payload["futureDisplayKey"], json!(7));
}

#[test]
fn malformed_chat_start_fields_degrade_like_the_old_per_field_reads() {
    let mut model = TimelineModel::new();
    model.apply(&control(
        kind::CHAT_START,
        json!({ "sessionId": "base", "cwd": "/base", "title": "Base" }),
    ));

    model.apply(&control(
        kind::CHAT_START,
        json!({
            "sessionId": 42,
            "cwd": "/still-valid",
            "title": false,
            "generation": -1,
            "startupScreenMode": [],
            "tzOffsetMinutes": 7.5,
            "imageLimits": { "maxImageBytes": "big", "maxImagesPerMessage": 0 },
            "parentSession": false,
            "parentTitle": {},
            "branchSource": "yes",
            "replayThroughSeq": 4_294_967_296u64,
        }),
    ));

    assert_eq!(
        model.session_id(),
        Some("base"),
        "malformed id keeps identity"
    );
    assert_eq!(model.session_cwd(), Some("/still-valid"));
    assert_eq!(model.parent_session(), None);
    assert_eq!(model.parent_title(), None);
    assert_eq!(
        model.image_limits(),
        ImageLimits::default(),
        "wrong/non-positive limits keep the store defaults"
    );
    assert_eq!(
        model.presentation().tz_offset_minutes(),
        0,
        "malformed offset is not applied"
    );
    assert!(
        model
            .exit_summary_line()
            .is_some_and(|summary| summary.contains("base")),
        "a wrong-typed title clears the title (summary falls back to the session id)"
    );

    // A non-object top-level payload behaves like every field being absent:
    // identity survives, but every payload-owned value degrades/clears.
    model.apply(&control(kind::CHAT_START, json!(["not", "an", "object"])));
    assert_eq!(model.session_id(), Some("base"));
    assert_eq!(model.session_cwd(), None);
    assert_eq!(model.parent_session(), None);
    assert_eq!(
        model.image_limits(),
        ImageLimits::default(),
        "absent imageLimits falls back to the store defaults"
    );
}

#[test]
fn timezone_offset_is_replaced_by_a_valid_value_and_retained_by_a_bad_one() {
    // Actual current behaviour: the offset is model state, so an absent or
    // malformed later field retains the previous value (the topic's
    // "missing → UTC" wording remains a recorded pending-verification
    // discrepancy; it is not redefined here).
    let mut model = TimelineModel::new();
    model.apply(&control(
        kind::CHAT_START,
        json!({ "sessionId": "tz", "tzOffsetMinutes": -480 }),
    ));
    assert_eq!(model.presentation().tz_offset_minutes(), -480);

    model.apply(&control(kind::CHAT_START, json!({ "sessionId": "tz" })));
    assert_eq!(model.presentation().tz_offset_minutes(), -480);

    model.apply(&control(
        kind::CHAT_START,
        json!({ "sessionId": "tz", "tzOffsetMinutes": 1.5 }),
    ));
    assert_eq!(model.presentation().tz_offset_minutes(), -480);

    model.apply(&control(
        kind::CHAT_START,
        json!({ "sessionId": "tz", "tzOffsetMinutes": 60 }),
    ));
    assert_eq!(model.presentation().tz_offset_minutes(), 60);
}

#[test]
fn malformed_display_config_fields_degrade_without_losing_valid_siblings() {
    let mut model = TimelineModel::new();
    model.apply(&control(
        kind::DISPLAY_CONFIG,
        json!({
            "preset": "first",
            "items": { "user": true, "assistant": false },
            "minimal": { "showTool": false, "showThinking": true },
            "timeline": { "enabled": true },
        }),
    ));
    assert_eq!(model.display_preset(), Some("first"));
    assert_eq!(model.display_items().get("user"), Some(&true));
    assert!(!model.visibility().tool);
    assert!(model.visibility().thinking);
    assert!(model.fullscreen().show_timeline());

    model.apply(&control(
        kind::DISPLAY_CONFIG,
        json!({
            "preset": 3,
            "items": "not-an-object",
            "minimal": { "showTool": "no", "showThinking": false, "showSteep": true },
            "thinking": { "revision": "3" },
            "timeline": { "enabled": 1 },
        }),
    ));

    assert_eq!(
        model.display_preset(),
        Some("first"),
        "a wrong-typed preset keeps the previous value"
    );
    assert_eq!(
        model.display_items().get("user"),
        Some(&true),
        "a non-object items value keeps the previous map"
    );
    assert!(
        !model.visibility().tool,
        "a wrong-typed minimal field keeps the current visibility"
    );
    assert!(
        !model.visibility().thinking,
        "a valid minimal sibling still applies"
    );
    assert!(
        model.fullscreen().show_timeline(),
        "a wrong-typed timeline value keeps the current rail preference"
    );

    // Present empty object is authoritative: it clears the map.
    model.apply(&control(kind::DISPLAY_CONFIG, json!({ "items": {} })));
    assert!(model.display_items().is_empty());

    // A present non-bool item value coerces to false (existing accepted
    // behaviour; not a new contract decision).
    model.apply(&control(
        kind::DISPLAY_CONFIG,
        json!({ "items": { "user": "yes" } }),
    ));
    assert_eq!(model.display_items().get("user"), Some(&false));

    // Non-object minimal/thinking/timeline values are absent, not hard errors.
    model.apply(&control(
        kind::DISPLAY_CONFIG,
        json!({ "minimal": "no", "thinking": [], "timeline": 4 }),
    ));
    assert!(!model.visibility().tool, "previous visibility survives");
}

#[test]
fn legacy_minimal_thinking_collapsed_still_maps_through_the_view() {
    let mut model = TimelineModel::new();
    model.apply(&control(
        kind::DISPLAY_CONFIG,
        json!({ "minimal": { "thinkingCollapsed": false } }),
    ));
    model.apply(&ev(
        1,
        kind::ASSISTANT_MESSAGE,
        json!({ "thinking": "legacy reasoning", "content": "answer" }),
    ));
    assert_eq!(
        thinking_collapsed(&model),
        Some(false),
        "legacy false means expanded"
    );
}

#[test]
fn unknown_kinds_still_reach_the_generic_projection() {
    let mut model = TimelineModel::new();
    model.apply(&ev(
        1,
        "future/control-ish",
        json!({ "sessionId": "s", "future": true }),
    ));
    let generic: Vec<_> = model
        .fullscreen()
        .nodes()
        .iter()
        .filter(|node| node.kind == FullscreenNodeKind::Generic)
        .map(|node| node.title.to_string())
        .collect();
    assert_eq!(
        generic,
        vec!["future/control-ish".to_string()],
        "no all-kind enum / catch-all decoder swallows unknown kinds"
    );
}
