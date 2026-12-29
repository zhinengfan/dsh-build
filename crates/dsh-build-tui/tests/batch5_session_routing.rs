//! （一阶段）：Rust 按会话路由 + 切回整卷重放。
//!
//! Contracts (`busy-session-switch-supersede.md`):
//! 双会话交叉流回归 —— 后台会话的流不会改变当前可见会话的投影；
//!   地址互换后挡向随之翻转。
//! 切片反面—— 切片只保留当前可见投影（切走即 `session_reset`
//!   清场）；切回 = 整卷重放（屏障 + initialEvents 全量重建）；重放后能继续
//!   实时跟进（watermark 正确续链）。
//! - 屏障复位完整性：`session_reset` 清按会话账，子前缀从 0 重放不被误判
//!   duplicate（bridge.rs 屏障语义在按会话账下不回归）。
//! - 诊断计数：非当前址丢弃进 `dropped_foreign_session`（可观测，不静默）。
//!
//! 控制事件（审批/提问卡）按合同不按址分拣 —— 后台控制面的所有权归
//! （「按会话的待答提问表」重推），本文件只钉 durable/delta 流的隔离。

use dsh_build_tui::bridge::{Ingress, PushOutcome};
use dsh_build_tui::dto::{PresentationEvent, kind};
use dsh_build_tui::tui::TimelineModel;
use serde_json::json;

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

/// An addressed durable event (the envelope: `sessionId` on the event).
fn addressed(seq: u32, event_kind: &str, session: &str, content: &str) -> PresentationEvent {
    let mut event = PresentationEvent::new(
        seq,
        event_kind,
        json!({ "content": content, "toolCallId": null, "final": true }),
    );
    event.session_id = Some(session.to_owned());
    event
}

/// An addressed transient live frame (delta tier, no durable seq semantics).
fn live_frame(seq: u32, session: &str, text: &str) -> PresentationEvent {
    let mut event = PresentationEvent::new(seq, kind::ASSISTANT_CHUNK, json!({ "text": text }))
        .with_transient(true);
    event.session_id = Some(session.to_owned());
    event
}

/// Drive one production-shaped frame: drain the ingress (control → durable →
/// delta order) and apply everything to the model, looping until the queue is
/// empty so delta deferral behind a durable suffix cannot hide an event.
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

fn live_text(model: &TimelineModel) -> String {
    model
        .live_view_lines()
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
fn cross_flow_background_stream_never_changes_current_projection() {
    let mut ingress = Ingress::new();
    let mut model = TimelineModel::new();

    // 当前会话 A：绑定 + 两回合已提交内容 + 审批/提问卡挂着。
    assert_eq!(ingress.push(reset_for("session-a")), PushOutcome::Control);
    assert_eq!(
        ingress.push(chat_start_for("session-a")),
        PushOutcome::Control
    );
    assert_eq!(
        ingress.push(addressed(0, kind::USER_MESSAGE, "session-a", "A-问一")),
        PushOutcome::Accepted
    );
    assert_eq!(
        ingress.push(addressed(1, kind::ASSISTANT_MESSAGE, "session-a", "A-答一")),
        PushOutcome::Accepted
    );
    // The durable audit moves the watermark. Only the live controls mount cards.
    assert_eq!(
        ingress.push(
            PresentationEvent::new(
                2,
                kind::APPROVAL_REQUEST,
                json!({"id":"audit-only","toolName":"bash"})
            )
            .with_session_address("session-a")
        ),
        PushOutcome::Accepted
    );
    let mut approval = PresentationEvent::new(
        2,
        kind::APPROVAL_REQUEST,
        json!({"requestId":"ap-test","revision":1, "toolName": "bash", "callId": "c-a", "reason": "rm -rf" }),
    ).with_control(true);
    approval.session_id = Some("session-a".to_owned());
    assert_eq!(ingress.push(approval), PushOutcome::Control);
    ingress.push(
        PresentationEvent::new(
            u32::MAX,
            kind::QUESTION,
            json!({
                "revision":1,"phase":"blocking","requestId": "q-a",
                "questions": [{
                    "id": "dest",
                    "question": "A 的提问",
                    "options": [{ "label": "/tmp" }, { "label": "/repo" }],
                }],
            }),
        )
        .with_control(true)
        .with_session_address("session-a"),
    );
    pump(&mut ingress, &mut model);

    assert_eq!(model.session_id(), Some("session-a"));
    let before_bodies = node_bodies(&model);
    assert!(before_bodies.iter().any(|b| b.contains("A-问一")));
    assert!(before_bodies.iter().any(|b| b.contains("A-答一")));
    assert!(model.has_pending_approval(), "A 的审批卡挂着");
    assert!(model.has_pending_questions(), "A 的提问卡挂着");
    assert_eq!(model.applied_seq(), Some(2), "applied 水位 = A 的链");
    let status_before = model.status_line().0;
    assert!(
        !status_before.is_empty(),
        "等待确认态在交叉流前已建立（审批卡驱动 status）"
    );

    // 后台会话 B 的流（durable 全家 + live 帧）交替打入：分拣在 tier 变更
    // 之前发生 —— B 的任何 durable/delta 都不得触碰当前投影。
    assert_eq!(
        ingress.push(addressed(0, kind::USER_MESSAGE, "session-b", "B-问一")),
        PushOutcome::ForeignSessionDropped
    );
    assert_eq!(
        ingress.push(addressed(1, kind::ASSISTANT_MESSAGE, "session-b", "B-答一")),
        PushOutcome::ForeignSessionDropped
    );
    assert_eq!(
        ingress.push(live_frame(1, "session-b", "B-LIVE")),
        PushOutcome::ForeignSessionDropped
    );
    assert_eq!(
        ingress.push(addressed(2, kind::ASSISTANT_MESSAGE, "session-b", "B-答二")),
        PushOutcome::ForeignSessionDropped
    );
    pump(&mut ingress, &mut model);

    let after_bodies = node_bodies(&model);
    assert_eq!(
        after_bodies, before_bodies,
        "B 的流不得增删改当前投影的任何节点"
    );
    assert!(
        !after_bodies.iter().any(|b| b.contains("B-")),
        "B 的内容不得出现"
    );
    assert!(
        model.has_pending_approval() && model.has_pending_questions(),
        "卡片不受外会话流影响"
    );
    assert_eq!(
        model.status_line().0,
        status_before,
        "B 的 durable 流不得翻转 status"
    );
    assert_eq!(
        model.applied_seq(),
        Some(2),
        "applied 水位不得被外会话事件移动"
    );
    let stats = ingress.stats();
    assert_eq!(stats.dropped_foreign_session, 4, "丢弃如实计数（不静默）");
    assert_eq!(stats.durable_pending, 0, "B 的事件不得入 durable 队");
    assert!(!ingress.resync_requested(), "外会话链不是 resync 条件");
}

#[test]
fn cross_flow_cannot_evict_the_live_block() {
    let mut ingress = Ingress::new();
    let mut model = TimelineModel::new();

    assert_eq!(ingress.push(reset_for("session-a")), PushOutcome::Control);
    assert_eq!(
        ingress.push(chat_start_for("session-a")),
        PushOutcome::Control
    );
    // Minimal 模式下 live 块可见。
    ingress.push(
        PresentationEvent::new(u32::MAX, "screen_mode", json!({ "mode": "minimal" }))
            .with_control(true),
    );
    assert_eq!(
        ingress.push(addressed(0, kind::USER_MESSAGE, "session-a", "A-问一")),
        PushOutcome::Accepted
    );
    assert_eq!(
        ingress.push(live_frame(1, "session-a", "A-LIVE 流式文本")),
        PushOutcome::CoalescedDelta
    );
    pump(&mut ingress, &mut model);

    assert!(model.live_active(), "A 的 live 块活跃");
    assert!(
        live_text(&model).contains("A-LIVE"),
        "live 块显示 A 的流式文本"
    );

    // B 的 transient delta（最高频的串台向量）不得驱逐 A 的 delta 槽。
    assert_eq!(
        ingress.push(live_frame(1, "session-b", "B-LIVE 串台")),
        PushOutcome::ForeignSessionDropped
    );
    pump(&mut ingress, &mut model);

    let text = live_text(&model);
    assert!(text.contains("A-LIVE"), "A 的 live 块必须原样保留: {text}");
    assert!(
        !text.contains("B-LIVE"),
        "B 的流式帧不得进入 live 块: {text}"
    );
}

#[test]
fn address_swap_flips_the_gate() {
    let mut ingress = Ingress::new();
    let mut model = TimelineModel::new();

    // A 在前台。
    assert_eq!(ingress.push(reset_for("session-a")), PushOutcome::Control);
    assert_eq!(
        ingress.push(chat_start_for("session-a")),
        PushOutcome::Control
    );
    assert_eq!(
        ingress.push(addressed(0, kind::USER_MESSAGE, "session-a", "A-问一")),
        PushOutcome::Accepted
    );
    pump(&mut ingress, &mut model);
    assert_eq!(model.session_id(), Some("session-a"));

    // 切到 B：生产批次形状 = reset → 目标前缀 → chat_start（同一批）。
    assert_eq!(ingress.push(reset_for("session-b")), PushOutcome::Control);
    assert_eq!(
        ingress.push(addressed(0, kind::USER_MESSAGE, "session-b", "B-问一")),
        PushOutcome::Accepted
    );
    assert_eq!(
        ingress.push(chat_start_for("session-b")),
        PushOutcome::Control
    );
    pump(&mut ingress, &mut model);

    assert_eq!(model.session_id(), Some("session-b"), "投影身份切到 B");
    let bodies = node_bodies(&model);
    assert!(
        bodies.iter().any(|b| b.contains("B-问一")) && bodies.len() >= 1,
        "B 的投影在列"
    );
    assert!(
        !bodies.iter().any(|b| b.contains("A-问一")),
        "切走后旧会话投影已被 session_reset 清场（AC6 反面前半）"
    );

    // 地址互换后 A 的事件反过来被挡（互换腿）。
    assert_eq!(
        ingress.push(addressed(
            1,
            kind::ASSISTANT_MESSAGE,
            "session-a",
            "A-后台答"
        )),
        PushOutcome::ForeignSessionDropped
    );
    pump(&mut ingress, &mut model);
    assert!(
        !node_bodies(&model).iter().any(|b| b.contains("A-后台答")),
        "互换后 A 的流不得入 B 的投影"
    );
    assert_eq!(
        model.applied_seq(),
        Some(0),
        "水位跟随 B 的链，不被 A 的后台事件移动"
    );
    assert_eq!(ingress.stats().dropped_foreign_session, 1);
}


#[test]
fn switch_back_is_full_volume_replay_then_live_follow_continues() {
    let mut ingress = Ingress::new();
    let mut model = TimelineModel::new();

    // A：两个回合（第二回合进行中），日志链 seq 0..3。
    assert_eq!(ingress.push(reset_for("session-a")), PushOutcome::Control);
    assert_eq!(
        ingress.push(chat_start_for("session-a")),
        PushOutcome::Control
    );
    for (seq, content) in [
        (0, "A-问一"),
        (1, "A-答一"),
        (2, "A-问二"),
        (3, "A-答二-后台产出"),
    ] {
        let event_kind = if seq % 2 == 0 {
            kind::USER_MESSAGE
        } else {
            kind::ASSISTANT_MESSAGE
        };
        assert_eq!(
            ingress.push(addressed(seq, event_kind, "session-a", content)),
            PushOutcome::Accepted
        );
    }
    pump(&mut ingress, &mut model);
    assert_eq!(model.applied_seq(), Some(3));

    // 切到 B：A 的投影清场；A 的后台回合继续产出 —— 被挡、不入 B 的投影、
    // 不入任何缓存（红线：无第二消息状态）。
    assert_eq!(ingress.push(reset_for("session-b")), PushOutcome::Control);
    assert_eq!(
        ingress.push(addressed(0, kind::USER_MESSAGE, "session-b", "B-问一")),
        PushOutcome::Accepted
    );
    assert_eq!(
        ingress.push(chat_start_for("session-b")),
        PushOutcome::Control
    );
    assert_eq!(
        ingress.push(addressed(
            4,
            kind::ASSISTANT_MESSAGE,
            "session-a",
            "A-答三-切走期间"
        )),
        PushOutcome::ForeignSessionDropped
    );
    pump(&mut ingress, &mut model);
    assert_eq!(model.session_id(), Some("session-b"));
    assert!(
        !node_bodies(&model).iter().any(|b| b.contains("A-")),
        "切片只保留当前可见投影：A 的内容不在内存投影里"
    );
    assert_eq!(model.applied_seq(), Some(0), "水位 = B 的链");

    // 切回 A：生产批次形状 = reset（屏障清 A 的账）→ initialEvents 整卷
    // 重放（含切走期间落进日志的 seq 4）→ chat_start。
    assert_eq!(ingress.push(reset_for("session-a")), PushOutcome::Control);
    for (seq, content) in [
        (0, "A-问一"),
        (1, "A-答一"),
        (2, "A-问二"),
        (3, "A-答二-后台产出"),
        (4, "A-答三-切走期间"),
        (5, "A-答四-重放尾部"),
    ] {
        let event_kind = if seq % 2 == 0 {
            kind::USER_MESSAGE
        } else {
            kind::ASSISTANT_MESSAGE
        };
        assert_eq!(
            ingress.push(addressed(seq, event_kind, "session-a", content)),
            PushOutcome::Accepted,
            "重放子前缀从 0 不得被残留账误判 duplicate（seq {seq}）"
        );
    }
    assert_eq!(
        ingress.push(chat_start_for("session-a")),
        PushOutcome::Control
    );
    assert!(
        !ingress.resync_requested(),
        "整卷重放不产生假 gap（屏障复位完整性）"
    );
    pump(&mut ingress, &mut model);

    // 整卷重建：A 的全部日志内容按序在列，B 的可见投影不残留。
    assert_eq!(model.session_id(), Some("session-a"));
    let bodies = node_bodies(&model);
    for marker in [
        "A-问一",
        "A-答一",
        "A-问二",
        "A-答二-后台产出",
        "A-答三-切走期间",
        "A-答四-重放尾部",
    ] {
        assert!(
            bodies.iter().any(|b| b.contains(marker)),
            "切回整卷重放必须重建 {marker}"
        );
    }
    for (index, marker) in ["A-问一", "A-答三-切走期间"].iter().enumerate() {
        let position = bodies
            .iter()
            .position(|b| b.contains(marker))
            .unwrap_or_else(|| panic!("{marker} 必须在列"));
        if index == 0 {
            assert_eq!(position, 0, "重放按日志序重建（{marker} 是第一节点）");
        }
    }
    assert!(
        !bodies.iter().any(|b| b.contains("B-问一")),
        "B 的投影随切回屏障清场"
    );
    assert_eq!(
        model.applied_seq(),
        Some(5),
        "重放后水位 = 重放链尾，不得串入 B 的账或旧 A 账"
    );

    // 重放后继续实时跟进：A 的新事件按址入投影，水位正确续链；B 同时
    // 冒出的帧仍被挡。
    assert_eq!(
        ingress.push(addressed(6, kind::USER_MESSAGE, "session-a", "A-问三")),
        PushOutcome::Accepted
    );
    assert_eq!(
        ingress.push(addressed(2, kind::USER_MESSAGE, "session-b", "B-问二")),
        PushOutcome::ForeignSessionDropped
    );
    assert_eq!(
        ingress.push(addressed(
            7,
            kind::ASSISTANT_MESSAGE,
            "session-a",
            "A-答五-实时跟进"
        )),
        PushOutcome::Accepted
    );
    pump(&mut ingress, &mut model);
    let bodies = node_bodies(&model);
    assert!(
        bodies.iter().any(|b| b.contains("A-问三"))
            && bodies.iter().any(|b| b.contains("A-答五-实时跟进")),
        "重放后实时跟进的事件入投影"
    );
    assert!(
        !bodies.iter().any(|b| b.contains("B-问二")),
        "后台会话的新帧仍被挡"
    );
    assert_eq!(model.applied_seq(), Some(7), "watermark 正确续链");
    assert_eq!(ingress.stats().dropped_foreign_session, 2);
}


#[test]
fn reentry_barrier_clears_per_session_accounts_so_replay_is_not_suppressed() {
    let mut ingress = Ingress::new();
    assert_eq!(ingress.push(reset_for("session-a")), PushOutcome::Control);
    for seq in 0..=10 {
        let event_kind = if seq % 2 == 0 {
            kind::USER_MESSAGE
        } else {
            kind::ASSISTANT_MESSAGE
        };
        assert_eq!(
            ingress.push(addressed(seq, event_kind, "session-a", "A 历史内容")),
            PushOutcome::Accepted
        );
    }
    // A 的 durable 队 + live 帧挂满、按会话水位在账。
    assert_eq!(
        ingress.push(live_frame(11, "session-a", "A-LIVE")),
        PushOutcome::CoalescedDelta
    );
    let stats = ingress.stats();
    assert_eq!(stats.last_seq, Some(10), "按会话水位记在 A 的账上");
    assert_eq!(stats.durable_pending, 11);
    assert!(stats.delta_pending);

    // 重入屏障（切回同一会话也是一次 rebind）：清 durable/delta/水位/
    // resync 区间 + 入会账 —— 按会话账下的复位完整性。
    assert_eq!(ingress.push(reset_for("session-a")), PushOutcome::Control);
    let stats = ingress.stats();
    assert_eq!(stats.durable_pending, 0, "屏障清 durable 队");
    assert!(!stats.delta_pending, "屏障清 delta 槽");
    assert_eq!(stats.last_seq, None, "屏障清当前会话的水位账");
    assert!(!stats.resync_requested);

    // 子前缀从 0 重放：不再有账可撞 —— 全部 Accepted，非 DuplicateSuppressed。
    for seq in 0..=2 {
        assert_eq!(
            ingress.push(addressed(
                seq,
                kind::USER_MESSAGE,
                "session-a",
                "A 重放内容"
            )),
            PushOutcome::Accepted,
            "seq {seq} 不得被旧账 duplicate-suppress"
        );
    }
    assert_eq!(ingress.stats().last_seq, Some(2));

    // 无址 rebind（缺地址 = 保持已知会话）：引导键账同清（previous 单链语义
    // 在兼容窗口不回归）。
    let mut legacy = Ingress::new();
    let unaddressed =
        |seq: u32| PresentationEvent::new(seq, kind::USER_MESSAGE, json!({ "content": "旧面" }));
    assert_eq!(legacy.push(unaddressed(5)), PushOutcome::Accepted);
    let bare = PresentationEvent::new(u32::MAX, kind::SESSION_RESET, json!({})).with_control(true);
    assert_eq!(legacy.push(bare), PushOutcome::Control);
    assert_eq!(
        legacy.push(unaddressed(0)),
        PushOutcome::Accepted,
        "引导键账被无址屏障清空：子前缀从 0 不被判重"
    );
}


#[test]
fn model_applied_ledger_is_per_session_account() {
    let mut model = TimelineModel::new();
    model.apply(&chat_start_for("session-a"));

    // 无址事件挂当前身份账（兼容窗口 = pre-addressing 单链语义）。
    model.apply(&PresentationEvent::new(
        3,
        kind::USER_MESSAGE,
        json!({ "content": "旧发射面" }),
    ));
    // 有址事件按址入账。
    let mut a5 = PresentationEvent::new(
        5,
        kind::ASSISTANT_MESSAGE,
        json!({ "content": "A 内容", "toolCallId": null, "final": true }),
    );
    a5.session_id = Some("session-a".to_owned());
    model.apply(&a5);

    assert_eq!(model.applied_seq(), Some(5), "两笔同账，水位取最大");
    assert_eq!(model.replay_from_seq(0), 6, "resync 地板 = 当前账 + 1");

    // 错址事件直达模型（Ingress 分拣被绕过的退化路径）：只入它自己的账，
    // 动不了当前会话的可见水位 —— 串账在读取面被挡住。
    let mut foreign =
        PresentationEvent::new(99, kind::USER_MESSAGE, json!({ "content": "B 错址内容" }));
    foreign.session_id = Some("session-b".to_owned());
    model.apply(&foreign);
    assert_eq!(
        model.applied_seq(),
        Some(5),
        "外会话账不得移动当前身份的水位"
    );
    assert_eq!(model.replay_from_seq(0), 6, "resync 地板不跨会话串账");

    // 屏障清整张 applied 账：切回重放从 0 重建，无残留账。
    model.apply(&reset_for("session-b"));
    assert_eq!(model.session_id(), Some("session-b"));
    assert_eq!(model.applied_seq(), None, "屏障清 applied 账");

    // 启动窗口（身份未宣告）：无址事件记引导键账，可读。
    let mut fresh = TimelineModel::new();
    fresh.apply(&PresentationEvent::new(
        7,
        kind::USER_MESSAGE,
        json!({ "content": "引导窗口" }),
    ));
    assert_eq!(fresh.applied_seq(), Some(7));
    assert_eq!(fresh.replay_from_seq(0), 8);
}
