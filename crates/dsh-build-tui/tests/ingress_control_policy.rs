//! （缝隙 3 的）：Ingress 控制层的地址策略。
//!
//! 跨层事实（busy-switch 既定合同，l18-s1-s4-verification）：
//! - durable/delta 两层在**任何层变更之前**按址分拣，外会话址一律
//!   `ForeignSessionDropped` + 计数（交付，_session_routing.rs 钉）；
//! - **控制层不做地址过滤**：带外会话址的控制事件（含 `question`）从
//!   Ingress 直入当前投影。它不串台的唯一防线在 TS 侧 —— interaction 桥
//!   sink 的窗口门（lifecycle.ts `isWindowEntry`）保证后台条目的控制输出
//!   根本不会推给 Rust。本文件把这一「防线在 TS 窗口门、控制层无地址门」
//!   的依赖钉成可观察事实：后继不得以「Rust 会按址分拣」为由拆 TS 窗口门
//!   （它不会），也不得在控制层加「看似无害」的外址丢弃加固（报告记录
//!   该加固变异恰红实证 —— 实测变异下 1014 全绿，唯此类钉红）。

use dsh_build_tui::bridge::{Ingress, PushOutcome};
use dsh_build_tui::dto::{PresentationEvent, kind};
use dsh_build_tui::tui::TimelineModel;
use serde_json::json;
use xai_ratatui_textarea::TextArea;

fn reset_for(session: &str) -> PresentationEvent {
    PresentationEvent::new(
        u32::MAX,
        kind::SESSION_RESET,
        json!({ "sessionId": session }),
    )
    .with_control(true)
}

fn chat_start_for(session: &str) -> PresentationEvent {
    PresentationEvent::new(u32::MAX, kind::CHAT_START, json!({ "sessionId": session }))
        .with_control(true)
}

fn addressed(seq: u32, event_kind: &str, session: &str, content: &str) -> PresentationEvent {
    let mut event = PresentationEvent::new(
        seq,
        event_kind,
        json!({ "content": content, "toolCallId": null, "final": true }),
    );
    event.session_id = Some(session.to_owned());
    event
}

/// 异会话址的 `question` 控制事件（呈现层形状同 重推载荷）。
fn foreign_question(request_id: &str, session: &str) -> PresentationEvent {
    let mut event = PresentationEvent::new(
        u32::MAX,
        kind::QUESTION,
        json!({ "requestId": request_id, "questions": [{ "id": "q1", "question": "Q?" }] }),
    )
    .with_control(true);
    event.session_id = Some(session.to_owned());
    event
}

fn pump(ingress: &mut Ingress, model: &mut TimelineModel) {
    loop {
        let events = ingress.drain();
        if events.is_empty() {
            break;
        }
        for event in events {
            model.apply(&event);
        }
    }
}

fn node_bodies(model: &TimelineModel) -> Vec<String> {
    model
        .fullscreen()
        .nodes()
        .iter()
        .map(|node| node.body.clone())
        .collect()
}

/// RP2（钉子）：当前会话 A 在前台时，异会话址的 question 控制事件在 Rust
/// 层**直达当前投影**（控制层无地址门）；同一股流里的外会话 durable 事件
/// 则被挡 —— 两层的策略差异是本钉的核心。
#[test]
fn foreign_addressed_control_reaches_the_current_projection_no_rust_gate() {
    let mut ingress = Ingress::new();
    let mut model = TimelineModel::new();
    ingress.push(reset_for("session-a"));
    ingress.push(chat_start_for("session-a"));
    ingress.push(addressed(0, kind::USER_MESSAGE, "session-a", "A-问"));
    pump(&mut ingress, &mut model);
    assert!(!model.has_pending_questions(), "初始无提问卡");
    let baseline = node_bodies(&model);

    // B 的 question 控制事件（带 B 址）直入控制层：无地址门 → Control 出口。
    assert_eq!(
        ingress.push(foreign_question("q-9", "session-b")),
        PushOutcome::Control,
        "控制层不做地址过滤：外址控制事件不得被拒"
    );
    assert_eq!(
        ingress.stats().dropped_foreign_session,
        0,
        "控制层外址不计数（防线不在 Rust）"
    );

    // 对照腿：同一外会话的 durable 事件仍按址被挡（durable/delta 的地址门
    // 不受本钉影响）。
    assert_eq!(
        ingress.push(addressed(
            1,
            kind::ASSISTANT_MESSAGE,
            "session-b",
            "B-后台答"
        )),
        PushOutcome::ForeignSessionDropped,
        "durable 层地址门照常：外址 durable 事件被拒"
    );
    pump(&mut ingress, &mut model);

    assert!(
        model.has_pending_questions(),
        "异会话 question 控制事件在 Rust 层直达当前投影 —— 不串台的唯一防线是 TS sink 窗口门"
    );
    assert!(
        !node_bodies(&model).iter().any(|b| b.contains("B-后台答")),
        "对照腿：外会话 durable 内容仍不入投影"
    );
    assert_eq!(
        ingress.stats().dropped_foreign_session,
        1,
        "外址丢弃计数只来自 durable 对照腿"
    );
    let after = node_bodies(&model);
    assert_eq!(
        after.len(),
        baseline.len(),
        "控制事件不增删时间线节点（卡片不在 nodes 计入）"
    );
}

/// re- /: write results travel
/// through the REAL `Ingress` (control classification + apply). A normal
/// `gone` consumption is quiet; a real `failed` warns; a newer success clears
/// it; a stale result from an older sequence is ignored.
#[test]
fn queue_edit_sync_results_use_the_real_ingress_and_drop_stale_sequences() {
    let mut ingress = Ingress::new();
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();

    assert_eq!(
        ingress.push(
            PresentationEvent::new(
                u32::MAX,
                kind::SUBMISSION_QUEUE,
                json!({ "items": [{
                    "id": "p1", "kind": "prompt", "state": "queued",
                    "summary": "row", "cancellable": true, "steerable": false,
                    "editable": true, "viewable": true
                }] })
            )
            .with_control(true)
        ),
        PushOutcome::Control
    );
    assert_eq!(
        ingress.push(
            PresentationEvent::new(
                u32::MAX,
                kind::QUEUE_EDIT_LOAD,
                json!({ "id": "p1", "text": "row" })
            )
            .with_control(true)
        ),
        PushOutcome::Control
    );
    pump(&mut ingress, &mut model);
    assert!(model.consume_queue_edit_load(&mut textarea));

    assert_eq!(
        ingress.push(
            PresentationEvent::new(
                u32::MAX,
                kind::QUEUE_EDIT_SYNC_RESULT,
                json!({ "id": "p1", "status": "gone", "seq": 0 })
            )
            .with_control(true)
        ),
        PushOutcome::Control
    );
    pump(&mut ingress, &mut model);
    assert!(
        model.command_hint_line().is_none(),
        "a normal gone consumption is quiet"
    );

    // A real write failure warns; a newer success clears it.
    textarea.set_text("row changed");
    let first = model.take_queue_edit_sync(&textarea).expect("sync");
    let failed_seq = first.revision.expect("seq");
    assert_eq!(
        ingress.push(
            PresentationEvent::new(
                u32::MAX,
                kind::QUEUE_EDIT_SYNC_RESULT,
                json!({ "id": "p1", "status": "failed", "seq": failed_seq })
            )
            .with_control(true)
        ),
        PushOutcome::Control
    );
    pump(&mut ingress, &mut model);
    let hint = model.command_hint_line().expect("failed warning");
    let text = hint
        .spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect::<String>();
    assert!(text.contains("未保存"), "got {text:?}");

    textarea.set_text("row changed again");
    let second = model.take_queue_edit_sync(&textarea).expect("sync");
    let seq = second.revision.expect("seq");
    assert_eq!(
        ingress.push(
            PresentationEvent::new(
                u32::MAX,
                kind::QUEUE_EDIT_SYNC_RESULT,
                json!({ "id": "p1", "status": "updated", "seq": seq })
            )
            .with_control(true)
        ),
        PushOutcome::Control
    );
    pump(&mut ingress, &mut model);
    assert!(model.command_hint_line().is_none());

    // Stale failure from the previous sequence is ignored.
    assert_eq!(
        ingress.push(
            PresentationEvent::new(
                u32::MAX,
                kind::QUEUE_EDIT_SYNC_RESULT,
                json!({ "id": "p1", "status": "failed", "seq": failed_seq })
            )
            .with_control(true)
        ),
        PushOutcome::Control
    );
    pump(&mut ingress, &mut model);
    assert!(
        model.command_hint_line().is_none(),
        "stale ingress result cannot resurrect the warning"
    );
}
