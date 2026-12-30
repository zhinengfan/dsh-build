//! 图片提交握手 + 能力门（合同：
//! `docs/Reference/accounts.md`
//! 「Image capability and submission transaction」+ 收口）。
//!
//! - `model_detail` 控制事件是 composer gate 的唯一能力数据源：缺失/未知 →
//!   `unknown`（fail-closed），显式值才更新。
//! - 含 chip 的草稿在能力非 `supported` 时拒发（可见 notice，草稿保留）；
//!   纯文本不受 gate 影响。
//! - 一条 admission 在途时用户可再发含图消息：pending 按 `submissionId`
//!   多槽，回执各认各的；`draft_restore` 按回执 FIFO 排队。
//! guard：rejected 回执到达时 composer 若已有新草稿（文本或新 chip），
//!   旧副本留在原操作上，不覆盖新输入。

use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::json;
use xai_ratatui_textarea::TextArea;

use dsh_build_tui::clipboard::{ClipboardSource, PasteProbeOutcome, ProbeImage};
use dsh_build_tui::dto::{PresentationEvent, kind};
use dsh_build_tui::tui::{SharedState, TimelineModel, handle_key};

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn drain_actions(shared: &SharedState) -> Vec<dsh_build_tui::TuiAction> {
    shared.sink.lock().unwrap().drain()
}

/// 最小 PNG 头（签名 + IHDR）：足够 `probe_image_dimensions` 解析尺寸。
fn png_header(width: u32, height: u32) -> Vec<u8> {
    let mut v = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    v.extend_from_slice(&[0x00, 0x00, 0x00, 0x0D]);
    v.extend_from_slice(b"IHDR");
    v.extend_from_slice(&width.to_be_bytes());
    v.extend_from_slice(&height.to_be_bytes());
    v.extend_from_slice(&[8, 6, 0, 0, 0]);
    v.extend_from_slice(&[0x00, 0x00, 0x00, 0x00]);
    v
}

/// 注入式剪贴板 fixture（绝不碰真实剪贴板）。
#[derive(Default)]
struct FixedClipboardSource {
    outcomes: std::sync::Mutex<Vec<PasteProbeOutcome>>,
}

impl FixedClipboardSource {
    fn new(outcomes: Vec<PasteProbeOutcome>) -> Arc<Self> {
        Arc::new(Self {
            outcomes: std::sync::Mutex::new(outcomes),
        })
    }
}

impl ClipboardSource for FixedClipboardSource {
    fn probe(&self) -> PasteProbeOutcome {
        let mut outcomes = self.outcomes.lock().unwrap();
        if outcomes.is_empty() {
            PasteProbeOutcome::Empty
        } else {
            outcomes.remove(0)
        }
    }
}

fn press_ctrl_v(shared: &SharedState, textarea: &mut TextArea, model: &mut TimelineModel) {
    handle_key(
        &KeyEvent::new(KeyCode::Char('v'), KeyModifiers::CONTROL),
        shared,
        textarea,
        model,
    );
    let rx = shared
        .paste_probe_rx
        .lock()
        .unwrap()
        .take()
        .expect("Ctrl+V must spawn a probe");
    let outcome = rx.receiver.recv().expect("fixture probe must answer");
    rx.apply(textarea, model, outcome);
}

/// 按真实宿主路径（`model_detail` 控制事件）声明图片能力。
fn set_capability(model: &mut TimelineModel, capability: &str) {
    let ev = PresentationEvent {
        seq: 0xffffffff,
        kind: kind::MODEL_DETAIL.to_string(),
        payload: json!({ "capability": capability }),
        surface_op: None,
        control: Some(true),
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    };
    model.apply(&ev);
}

/// 按真实回执路径（`image-submit-accepted` / `image-submit-rejected` 控制
/// 事件）通知提交结果。
fn notify(model: &mut TimelineModel, accepted: bool, submission_id: &str, reason: Option<&str>) {
    let kind = if accepted {
        kind::IMAGE_SUBMIT_ACCEPTED
    } else {
        kind::IMAGE_SUBMIT_REJECTED
    };
    let payload = match reason {
        Some(r) => json!({ "submissionId": submission_id, "reason": r }),
        None => json!({ "submissionId": submission_id }),
    };
    let ev = PresentationEvent {
        seq: 0xffffffff,
        kind: kind.to_string(),
        payload,
        surface_op: None,
        control: Some(true),
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    };
    model.apply(&ev);
}

/// 在能力 `supported` 下提交一条「图 + 文字」消息，返回 submit action。
fn submit_image_message(
    shared: &SharedState,
    model: &mut TimelineModel,
    textarea: &mut TextArea,
    suffix: char,
) -> String {
    press_ctrl_v(shared, textarea, model);
    handle_key(&key(KeyCode::Char(suffix)), shared, textarea, model);
    handle_key(&key(KeyCode::Enter), shared, textarea, model);
    let actions = drain_actions(shared);
    assert_eq!(actions.len(), 1, "含图提交应产出一个 action");
    let action = &actions[0];
    assert_eq!(action.r#type, "submit");
    assert!(action.images.is_some(), "submit 应携带图片载荷");
    action
        .submission_id
        .clone()
        .expect("R1 握手要求 submissionId 槽位")
}


#[test]
fn capability_defaults_to_unknown_and_updates_from_model_detail() {
    let mut model = TimelineModel::new();
    assert_eq!(
        model.model_capability(),
        "unknown",
        "缺失能力声明必须 fail-closed 为 unknown"
    );
    set_capability(&mut model, "supported");
    assert_eq!(model.model_capability(), "supported");
    set_capability(&mut model, "unsupported");
    assert_eq!(model.model_capability(), "unsupported");
}

#[test]
fn model_detail_without_capability_field_never_clobbers() {
    let mut model = TimelineModel::new();
    // 无 capability 字段的 model_detail（如仅 provider/model 元数据）不改 gate。
    let ev = PresentationEvent {
        seq: 0xffffffff,
        kind: kind::MODEL_DETAIL.to_string(),
        payload: json!({ "provider": "deepseek-official", "model": "deepseek-v4-flash" }),
        surface_op: None,
        control: Some(true),
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    };
    model.apply(&ev);
    assert_eq!(model.model_capability(), "unknown");
    set_capability(&mut model, "supported");
    model.apply(&PresentationEvent {
        seq: 0xffffffff,
        kind: kind::MODEL_DETAIL.to_string(),
        payload: json!({ "revision": 2 }),
        surface_op: None,
        control: Some(true),
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    });
    assert_eq!(
        model.model_capability(),
        "supported",
        "无字段回执不得抹掉已知值"
    );
}


#[test]
fn image_submit_fails_closed_when_capability_unknown() {
    let mut shared = SharedState::new();
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    let png = png_header(32, 16);
    shared.set_clipboard_source(FixedClipboardSource::new(vec![PasteProbeOutcome::Image(
        ProbeImage {
            media_type: "image/png".into(),
            data: png,
        },
    )]));

    press_ctrl_v(&shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Char('a')), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);

    assert!(
        drain_actions(&shared).is_empty(),
        "unknown 能力必须拒发含图消息"
    );
    assert_eq!(
        model.paste_notice_text(),
        Some("当前模型不支持图片提交（或能力未确认），草稿保留未发送"),
        "拒发必须可见（PRD §11）"
    );
    assert_eq!(textarea.text(), "[Image #1] a", "草稿（含 chip）保留");
    assert_eq!(model.image_chips().len(), 1, "chip 元数据保留可重试");
}

#[test]
fn image_submit_fails_closed_when_capability_unsupported() {
    let mut shared = SharedState::new();
    let mut model = TimelineModel::new();
    set_capability(&mut model, "unsupported");
    let mut textarea = TextArea::new();
    let png = png_header(32, 16);
    shared.set_clipboard_source(FixedClipboardSource::new(vec![PasteProbeOutcome::Image(
        ProbeImage {
            media_type: "image/png".into(),
            data: png,
        },
    )]));

    press_ctrl_v(&shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Char('b')), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);

    assert!(
        drain_actions(&shared).is_empty(),
        "unsupported 能力必须拒发"
    );
    assert!(model.paste_notice_text().is_some(), "拒发必须可见");
    assert_eq!(model.image_chips().len(), 1);
}

#[test]
fn image_submit_proceeds_when_capability_supported() {
    let mut shared = SharedState::new();
    let mut model = TimelineModel::new();
    set_capability(&mut model, "supported");
    let mut textarea = TextArea::new();
    let png = png_header(32, 16);
    shared.set_clipboard_source(FixedClipboardSource::new(vec![PasteProbeOutcome::Image(
        ProbeImage {
            media_type: "image/png".into(),
            data: png,
        },
    )]));

    let sid = submit_image_message(&shared, &mut model, &mut textarea, 'c');
    assert!(
        !sid.is_empty(),
        "supported 时 submit 必须携带握手 submissionId"
    );
}

#[test]
fn text_only_submit_is_unaffected_by_capability_gate() {
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    // 能力 unknown：纯文本照常提交（gate 只针对含 chip 的草稿）。
    handle_key(&key(KeyCode::Char('h')), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    let actions = drain_actions(&shared);
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].text.as_deref(), Some("h"));
    assert!(actions[0].images.is_none());
}


#[test]
fn each_pending_resolves_independently_across_two_in_flight_submits() {
    let mut shared = SharedState::new();
    let mut model = TimelineModel::new();
    set_capability(&mut model, "supported");
    let mut textarea = TextArea::new();
    let png = png_header(32, 16);
    // 两条消息各贴一张图：探针队列按粘贴顺序出结果。
    shared.set_clipboard_source(FixedClipboardSource::new(vec![
        PasteProbeOutcome::Image(ProbeImage {
            media_type: "image/png".into(),
            data: png.clone(),
        }),
        PasteProbeOutcome::Image(ProbeImage {
            media_type: "image/png".into(),
            data: png,
        }),
    ]));

    let sid1 = submit_image_message(&shared, &mut model, &mut textarea, 'a');
    let sid2 = submit_image_message(&shared, &mut model, &mut textarea, 'b');
    assert_ne!(sid1, sid2, "每条提交有独立 submissionId");

    // 第一条被 rejected：排入的必须是第一条自己的草稿副本（旧单槽实现里
    // 第二条提交已覆盖第一条的 pending，这条回执会静默失配），第二条 pending 保持。
    notify(&mut model, false, &sid1, Some("reason-one"));
    assert_eq!(model.paste_notice_text(), Some("reason-one"));
    assert!(
        model.consume_draft_restore(&mut textarea),
        "空 composer 必须消费恢复副本"
    );
    assert_eq!(textarea.text(), "[Image #1] a", "恢复的是第一条草稿");
    assert_eq!(model.image_chips().len(), 1, "chip 元数据随草稿重建");
    assert_eq!(model.image_chips()[0].display_number, 1);

    // 第二条随后 rejected：排入的是它自己的副本，但恢复出的第一条草稿已经
    // 成为当前输入——合同要求「原稿和新输入分别保留」，不得覆盖。
    notify(&mut model, false, &sid2, Some("reason-two"));
    assert_eq!(model.paste_notice_text(), Some("reason-two"));
    assert!(
        !model.consume_draft_restore(&mut textarea),
        "旧副本不得覆盖已恢复的草稿"
    );
    assert_eq!(textarea.text(), "[Image #1] a", "恢复的草稿原样保留");
    assert_eq!(model.image_chips().len(), 1);
    assert!(!model.consume_draft_restore(&mut textarea), "队列已排空");
}

#[test]
fn accepted_clears_only_matching_pending_and_leaves_other_alive() {
    let mut shared = SharedState::new();
    let mut model = TimelineModel::new();
    set_capability(&mut model, "supported");
    let mut textarea = TextArea::new();
    let png = png_header(32, 16);
    shared.set_clipboard_source(FixedClipboardSource::new(vec![
        PasteProbeOutcome::Image(ProbeImage {
            media_type: "image/png".into(),
            data: png.clone(),
        }),
        PasteProbeOutcome::Image(ProbeImage {
            media_type: "image/png".into(),
            data: png,
        }),
    ]));

    let sid1 = submit_image_message(&shared, &mut model, &mut textarea, 'a');
    let sid2 = submit_image_message(&shared, &mut model, &mut textarea, 'b');

    // 第一条 accepted：不恢复草稿、不通知；第二条 pending 保持。
    notify(&mut model, true, &sid1, None);
    assert!(
        model.paste_notice_text().is_none(),
        "accepted 不应产生 notice"
    );
    assert!(
        !model.consume_draft_restore(&mut textarea),
        "accepted 不排队恢复副本"
    );

    // 第二条随后 rejected：照常可恢复（证明 accepted 没有误清它）。
    // per-draft 编号：第二条消息的 chip 是它自己草稿的 #1。
    notify(&mut model, false, &sid2, Some("reason-b"));
    assert!(model.consume_draft_restore(&mut textarea));
    assert_eq!(textarea.text(), "[Image #1] b");
}

#[test]
fn stale_or_duplicate_receipt_cannot_restore_twice() {
    let mut shared = SharedState::new();
    let mut model = TimelineModel::new();
    set_capability(&mut model, "supported");
    let mut textarea = TextArea::new();
    let png = png_header(32, 16);
    shared.set_clipboard_source(FixedClipboardSource::new(vec![PasteProbeOutcome::Image(
        ProbeImage {
            media_type: "image/png".into(),
            data: png.clone(),
        },
    )]));

    let sid1 = submit_image_message(&shared, &mut model, &mut textarea, 'a');
    notify(&mut model, false, &sid1, Some("gone"));
    // 重复/陈旧回执（同一 submissionId 再来一次）：pending 已清，不得再恢复。
    notify(&mut model, false, &sid1, Some("stale"));
    assert!(
        model.consume_draft_restore(&mut textarea),
        "首次回执的副本仍在队首"
    );
    assert!(
        !model.consume_draft_restore(&mut textarea),
        "重复回执不得排队第二次恢复"
    );

    // 完全陌生的 submissionId 同样不得触发恢复。
    let mut shared2 = SharedState::new();
    let mut model2 = TimelineModel::new();
    set_capability(&mut model2, "supported");
    let mut textarea2 = TextArea::new();
    shared2.set_clipboard_source(FixedClipboardSource::new(vec![PasteProbeOutcome::Image(
        ProbeImage {
            media_type: "image/png".into(),
            data: png,
        },
    )]));
    let _ = submit_image_message(&shared2, &mut model2, &mut textarea2, 'z');
    notify(&mut model2, false, "img-unknown", None);
    assert!(!model2.consume_draft_restore(&mut textarea2));
}

#[test]
fn rejected_with_restore_false_settles_pending_without_refilling_the_composer() {
    let mut shared = SharedState::new();
    let mut model = TimelineModel::new();
    set_capability(&mut model, "supported");
    let mut textarea = TextArea::new();
    let png = png_header(32, 16);
    shared.set_clipboard_source(FixedClipboardSource::new(vec![PasteProbeOutcome::Image(
        ProbeImage {
            media_type: "image/png".into(),
            data: png,
        },
    )]));

    let sid = submit_image_message(&shared, &mut model, &mut textarea, 'a');
    assert_eq!(
        model.pending_image_submit_count(),
        1,
        "submit parked a pending copy"
    );
    // 明确标记为无需恢复的回执只结算原槽。
    // host 用 restore:false settle 这条握手，Rust 必须消费 pending 但不得
    // 把已发送的原文/chips 放回 composer（否则再次 Enter 会重复发送）。
    let ev = PresentationEvent {
        seq: 0xffffffff,
        kind: kind::IMAGE_SUBMIT_REJECTED.to_string(),
        payload: json!({
            "submissionId": sid,
            "reason": "attachments store unavailable",
            "restore": false,
        }),
        surface_op: None,
        control: Some(true),
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    };
    model.apply(&ev);
    assert_eq!(model.pending_image_submit_count(), 0, "handshake settled");
    assert!(
        model.paste_notice_text().is_none(),
        "restore:false 不写可见 notice（command_result 已负责告知）"
    );
    assert!(
        !model.consume_draft_restore(&mut textarea),
        "已发送文字不得回到 composer"
    );
    assert!(textarea.text().is_empty());
    assert_eq!(model.image_chips().len(), 0, "chips 不随已发送文字回填");
}

#[test]
fn degraded_text_submit_restores_only_the_unsent_chips() {
    let mut shared = SharedState::new();
    let mut model = TimelineModel::new();
    set_capability(&mut model, "supported");
    let mut textarea = TextArea::new();
    let png = png_header(32, 16);
    shared.set_clipboard_source(FixedClipboardSource::new(vec![PasteProbeOutcome::Image(
        ProbeImage {
            media_type: "image/png".into(),
            data: png,
        },
    )]));

    let sid = submit_image_message(&shared, &mut model, &mut textarea, 'a');
    let ev = PresentationEvent {
        seq: 0xffffffff,
        kind: kind::IMAGE_SUBMIT_REJECTED.to_string(),
        payload: json!({
            "submissionId": sid,
            "reason": "attachments store unavailable",
            "restoreText": false,
            "notice": false,
        }),
        surface_op: None,
        control: Some(true),
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    };
    model.apply(&ev);
    assert_eq!(model.pending_image_submit_count(), 0, "handshake settled");
    assert!(
        model.paste_notice_text().is_none(),
        "本地化 command_result 已是唯一提示，不再写内部英文 notice"
    );
    assert!(
        model.consume_draft_restore(&mut textarea),
        "空 composer 消费 chip-only 副本"
    );
    assert_eq!(
        textarea.text(),
        "[Image #1]",
        "只回填未发送图片的占位符，不恢复已发送的原文"
    );
    assert_eq!(model.image_chips().len(), 1, "未发送的 chip 回到 composer");
    assert_eq!(model.image_chips()[0].display_number, 1);
}

#[test]
fn degraded_chip_only_restore_never_overwrites_new_input() {
    let mut shared = SharedState::new();
    let mut model = TimelineModel::new();
    set_capability(&mut model, "supported");
    let mut textarea = TextArea::new();
    let png = png_header(32, 16);
    shared.set_clipboard_source(FixedClipboardSource::new(vec![PasteProbeOutcome::Image(
        ProbeImage {
            media_type: "image/png".into(),
            data: png,
        },
    )]));

    let sid = submit_image_message(&shared, &mut model, &mut textarea, 'a');
    let ev = PresentationEvent {
        seq: 0xffffffff,
        kind: kind::IMAGE_SUBMIT_REJECTED.to_string(),
        payload: json!({
            "submissionId": sid,
            "reason": "attachments store unavailable",
            "restoreText": false,
            "notice": false,
        }),
        surface_op: None,
        control: Some(true),
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    };
    model.apply(&ev);
    // 用户在回执消费前已经开始新输入：新草稿优先，图片仍留在原操作。
    handle_key(&key(KeyCode::Char('n')), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Char('e')), &shared, &mut textarea, &mut model);
    assert!(
        !model.consume_draft_restore(&mut textarea),
        "新输入在场时不得覆盖"
    );
    assert_eq!(textarea.text(), "ne", "新输入原样保留");
    assert_eq!(model.draft_restore_count(), 1, "图片仍可从原操作取回");
    assert_eq!(model.image_chips().len(), 0, "旧 chips 不叠加到新草稿");
    assert!(
        model
            .paste_notice_text()
            .is_some_and(|notice| notice.contains("未回填图片草稿")),
        "未回填图片时必须给出本地化提示，不能静默: {:?}",
        model.paste_notice_text()
    );
}

#[test]
fn degraded_chip_only_restore_keeps_whitespace_only_new_input() {
    let mut shared = SharedState::new();
    let mut model = TimelineModel::new();
    set_capability(&mut model, "supported");
    let mut textarea = TextArea::new();
    let png = png_header(32, 16);
    shared.set_clipboard_source(FixedClipboardSource::new(vec![PasteProbeOutcome::Image(
        ProbeImage {
            media_type: "image/png".into(),
            data: png,
        },
    )]));

    let sid = submit_image_message(&shared, &mut model, &mut textarea, 'a');
    let ev = PresentationEvent {
        seq: 0xffffffff,
        kind: kind::IMAGE_SUBMIT_REJECTED.to_string(),
        payload: json!({
            "submissionId": sid,
            "reason": "attachments store unavailable",
            "restoreText": false,
            "notice": false,
        }),
        surface_op: None,
        control: Some(true),
        time: None,
        source_event_seqs: None,
        transient: None,
        session_id: None,

        display: None,
    };
    model.apply(&ev);
    // 空白/换行也是用户已开始的新输入，不得被 chip-only 副本覆盖。
    for _ in 0..3 {
        handle_key(&key(KeyCode::Char(' ')), &shared, &mut textarea, &mut model);
    }
    assert!(
        !model.consume_draft_restore(&mut textarea),
        "纯空白新输入同样必须保留"
    );
    assert_eq!(textarea.text(), "   ", "空白原样保留");
    assert_eq!(model.image_chips().len(), 0, "旧 chips 不叠加");
    assert!(
        model
            .paste_notice_text()
            .is_some_and(|notice| notice.contains("未回填图片草稿")),
        "未回填图片时仍需本地化提示"
    );
}


#[test]
fn diverged_draft_blocks_restore_and_keeps_new_input() {
    let mut shared = SharedState::new();
    let mut model = TimelineModel::new();
    set_capability(&mut model, "supported");
    let mut textarea = TextArea::new();
    let png = png_header(32, 16);
    shared.set_clipboard_source(FixedClipboardSource::new(vec![PasteProbeOutcome::Image(
        ProbeImage {
            media_type: "image/png".into(),
            data: png,
        },
    )]));

    let sid = submit_image_message(&shared, &mut model, &mut textarea, 'a');
    notify(&mut model, false, &sid, Some("too late"));
    // 用户在回执到达前已经开始新草稿。
    handle_key(&key(KeyCode::Char('n')), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Char('e')), &shared, &mut textarea, &mut model);
    assert!(
        !model.consume_draft_restore(&mut textarea),
        "新草稿在场时不能覆盖它"
    );
    assert_eq!(textarea.text(), "ne", "新输入原样保留，未被覆盖");
    assert_eq!(
        model.paste_notice_text(),
        Some("too late"),
        "rejected reason 仍然可见（跳过重建不等于静默）"
    );
    assert!(
        !model.consume_draft_restore(&mut textarea),
        "再次尝试仍不能覆盖新草稿"
    );
    assert_eq!(model.draft_restore_count(), 1);
    textarea.set_text("");
    assert!(model.consume_draft_restore(&mut textarea));
    assert_eq!(textarea.text(), "[Image #1] a");
    assert_eq!(model.image_chips().len(), 1);
    assert_eq!(model.draft_restore_count(), 0);
}

#[test]
fn new_chip_in_composer_blocks_restore_and_is_kept() {
    let mut shared = SharedState::new();
    let mut model = TimelineModel::new();
    set_capability(&mut model, "supported");
    let mut textarea = TextArea::new();
    let png = png_header(32, 16);
    shared.set_clipboard_source(FixedClipboardSource::new(vec![
        PasteProbeOutcome::Image(ProbeImage {
            media_type: "image/png".into(),
            data: png.clone(),
        }),
        PasteProbeOutcome::Image(ProbeImage {
            media_type: "image/png".into(),
            data: png,
        }),
    ]));

    let sid = submit_image_message(&shared, &mut model, &mut textarea, 'a');
    notify(&mut model, false, &sid, Some("late-again"));
    // 回执后、帧循环消费前，用户又贴了一张新图（chip 即「新草稿」信号）。
    press_ctrl_v(&shared, &mut textarea, &mut model);
    assert_eq!(model.image_chips().len(), 1, "新 chip 在场");
    assert!(
        !model.consume_draft_restore(&mut textarea),
        "新 chip 在场时不能覆盖它"
    );
    assert_eq!(model.draft_restore_count(), 1, "原稿仍在拒收行");
    assert_eq!(model.image_chips().len(), 1, "新 chip 保留，未被旧副本顶掉");
    // per-draft 编号：submit 后 counter 归零，新贴的 chip 重新从 #1 开始。
    assert_eq!(
        model.image_chips()[0].display_number,
        1,
        "保留的是新贴的 chip（submit 重置编号后重新从 #1 开始）"
    );
}

#[test]
fn queued_restores_drain_in_fifo_arrival_order() {
    let mut shared = SharedState::new();
    let mut model = TimelineModel::new();
    set_capability(&mut model, "supported");
    let mut textarea = TextArea::new();
    let png = png_header(32, 16);
    shared.set_clipboard_source(FixedClipboardSource::new(vec![
        PasteProbeOutcome::Image(ProbeImage {
            media_type: "image/png".into(),
            data: png.clone(),
        }),
        PasteProbeOutcome::Image(ProbeImage {
            media_type: "image/png".into(),
            data: png,
        }),
    ]));

    let sid1 = submit_image_message(&shared, &mut model, &mut textarea, 'a');
    let sid2 = submit_image_message(&shared, &mut model, &mut textarea, 'b');
    // 回执乱序到达（第二条先到）：恢复队列按到达序 FIFO 排队，
    // 不得因单槽 Option 被后到者覆盖。
    notify(&mut model, false, &sid2, Some("r2"));
    notify(&mut model, false, &sid1, Some("r1"));
    assert!(model.consume_draft_restore(&mut textarea));
    assert_eq!(
        textarea.text(),
        "[Image #1] b",
        "先到者先重建（per-draft 编号）"
    );
    // 首次恢复后 composer 不再为空：后到的副本已成为旧结果，
    // 「原稿和新输入分别保留」，不得覆盖。
    assert!(
        !model.consume_draft_restore(&mut textarea),
        "旧副本不得覆盖已恢复的草稿"
    );
    assert_eq!(textarea.text(), "[Image #1] b", "恢复的草稿原样保留");
    assert!(!model.consume_draft_restore(&mut textarea), "队空");
}
