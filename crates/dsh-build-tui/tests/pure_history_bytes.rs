//! `PureHistory::byte_size()` must account the REAL retained bytes.
//!
//! A tool card can display one short line while carrying a huge raw JSON
//! argument string, a raw result body and a presenter view. The old accounting
//! counted only title/body, so the LRU could retain unbounded heap data for an
//! apparently tiny entry. The real byte budget now sees those payloads.

use dsh_build_tui::dto::{PresentationEvent, kind};
use dsh_build_tui::tui::TimelineModel;
use serde_json::json;

fn tool_call(seq: u32, arguments: &str) -> PresentationEvent {
    PresentationEvent::new(
        seq,
        kind::TOOL_CALL,
        json!({
            "name": "read",
            "callId": "call-1",
            "turn": 1,
            "step": 1,
            "view": { "card": "read", "title": "read a file" },
            "arguments": arguments,
        }),
    )
}

#[test]
fn raw_tool_payloads_count_toward_the_byte_budget() {
    let raw = format!("{{\"path\":\"{}\"}}", "x".repeat(1_000_000));
    let mut model = TimelineModel::new();
    model.apply(
        &PresentationEvent::new(
            u32::MAX,
            kind::SESSION_RESET,
            json!({ "sessionId": "s", "generation": 1 }),
        )
        .with_control(true),
    );
    model.apply(&tool_call(1, &raw));
    let bytes = model.take_pure_history().byte_size();
    assert!(
        bytes >= raw.len(),
        "the raw argument payload must be accounted (bytes={bytes}, raw={})",
        raw.len(),
    );
}

#[test]
fn a_single_entry_over_the_cap_is_evicted_by_real_bytes() {
    use dsh_build_tui::tui::history_cache::HistoryCache;
    let raw = format!("{{\"path\":\"{}\"}}", "x".repeat(2_000_000));
    let mut model = TimelineModel::new();
    model.apply(
        &PresentationEvent::new(
            u32::MAX,
            kind::SESSION_RESET,
            json!({ "sessionId": "s", "generation": 1 }),
        )
        .with_control(true),
    );
    model.apply(&tool_call(1, &raw));
    let history = model.take_pure_history();
    // A 1 MiB budget: the ~2 MB retained entry must not be cached.
    let mut cache = HistoryCache::new(8, 1024 * 1024);
    let anchor = dsh_build_tui::tui::history_cache::PrefixAnchor {
        seq: 1,
        kind: kind::TOOL_CALL.to_string(),
        time: None,
    };
    cache.insert("s", 1, anchor, history);
    assert_eq!(
        cache.len(),
        0,
        "the real retained size exceeded the byte cap"
    );
    assert_eq!(cache.evictions, 1);
}

fn bound_model() -> TimelineModel {
    let mut model = TimelineModel::new();
    model.apply(
        &PresentationEvent::new(
            u32::MAX,
            kind::SESSION_RESET,
            json!({ "sessionId": "s", "generation": 1 }),
        )
        .with_control(true),
    );
    model
}

#[test]
fn todo_items_and_prompt_history_count_toward_the_byte_budget() {
    // todo/write replaces the WHOLE list with an arbitrary-length array
    // without producing display nodes; the cached prefix holds every content
    // string. The old accounting never saw TodoModel.items, so a megabyte-sized
    // todo sailed past the budget unnoticed.
    let big = "y".repeat(2_000_000);
    let mut model = bound_model();
    model.apply(&PresentationEvent::new(
        1,
        kind::TODO_WRITE,
        json!({ "todos": [{ "content": big, "status": "pending" }] }),
    ));
    let bytes = model.take_pure_history().byte_size();
    assert!(
        bytes >= big.len(),
        "the todo content must be accounted (bytes={bytes}, big={})",
        big.len()
    );

    // the ↑ prompt history travels with the prefix too.
    let mut model = bound_model();
    model.apply(&PresentationEvent::new(
        1,
        kind::USER_MESSAGE,
        json!({ "content": big }),
    ));
    let bytes = model.take_pure_history().byte_size();
    assert!(
        bytes >= big.len(),
        "the prompt-history strings must be accounted (bytes={bytes})"
    );
}

#[test]
fn a_small_budget_refuses_a_big_todo() {
    // acceptance shape: small budget + big todo → the entry is refused.
    use dsh_build_tui::tui::history_cache::{HistoryCache, PrefixAnchor};
    let big = "y".repeat(512 * 1024);
    let mut model = bound_model();
    model.apply(&PresentationEvent::new(
        1,
        kind::TODO_WRITE,
        json!({ "todos": [{ "content": big, "status": "pending" }] }),
    ));
    let mut cache = HistoryCache::new(8, 64 * 1024);
    cache.insert(
        "s",
        1,
        PrefixAnchor {
            seq: 1,
            kind: kind::TODO_WRITE.to_string(),
            time: None,
        },
        model.take_pure_history(),
    );
    assert_eq!(
        cache.len(),
        0,
        "the real retained size (todo content) exceeded the small byte cap"
    );
    assert_eq!(cache.evictions, 1);
}
