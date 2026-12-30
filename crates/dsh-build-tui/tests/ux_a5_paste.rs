//! 剪贴板图片粘贴 + 大文本 paste chip。
//!
//! - 大文本粘贴 ≥ 阈值（4 行 / 10,000 字节，grok 值 @ d71f6e0）折叠为原子
//!   `[Pasted: N lines]` chip；Enter 在 chip 上展开（grok 语义），chip 后
//!   Enter 照常提交；提交文本 = 完整原文。
//! - Ctrl+V 粘贴弦 → Rust 剪贴板探针（测试注入 fixture，绝不碰真实剪贴板）
//!   → `[Image #N]` chip → `TuiAction.images` 载荷（canonical base64）。
//! - 仅有效的宿主限额参与预检。剪贴板和路径共用 DSH 媒体类型。
//! - chip 生命周期：Ctrl+C / Esc×2 清空随之丢弃；shell 模式退出不吞 chip；
//!   元素被删除的图片绝不随 submit 出站。

use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::json;
use xai_ratatui_textarea::{ElementKind, TextArea};

use dsh_build_tui::clipboard::{ClipboardSource, PasteProbeOutcome, ProbeImage};
use dsh_build_tui::tui::{SharedState, TimelineModel, apply_paste_probe, handle_key, handle_paste};

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn ctrl(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::CONTROL)
}

fn backspace() -> KeyEvent {
    KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE)
}

/// KIND_PASTE（grok @ d71f6e0 `ElementKind(1)`）—— 测试用它识别 chip 元素。
fn kind_paste() -> ElementKind {
    ElementKind(1)
}

fn kind_image() -> ElementKind {
    ElementKind(3)
}

fn drain_actions(shared: &SharedState) -> Vec<dsh_build_tui::TuiAction> {
    shared.sink.lock().unwrap().drain()
}

/// 宿主在 chat_start 会推 `model_detail`(capability)。提交路径测试需
/// 显式声明当前模型支持图片（默认 `model_capability="unknown"` 会 fail-closed
/// 拒发图片——这正是 的诚实性行为）。按真实宿主路径经 `model.apply`
/// 推送，其它字段不进展示层。
fn set_supported_image_cap(model: &mut TimelineModel) {
    let ev = dsh_build_tui::PresentationEvent {
        seq: 0xffffffff,
        kind: "model_detail".into(),
        payload: json!({ "capability": "supported" }),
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

/// 最小 PNG 头（签名 + IHDR 长度 + "IHDR" + 宽高 + 固定字节）：足够
/// `probe_image_dimensions` 解析尺寸；真实字节校验归 DSH admission。
fn png_header(width: u32, height: u32) -> Vec<u8> {
    let mut v = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    v.extend_from_slice(&[0x00, 0x00, 0x00, 0x0D]);
    v.extend_from_slice(b"IHDR");
    v.extend_from_slice(&width.to_be_bytes());
    v.extend_from_slice(&height.to_be_bytes());
    v.extend_from_slice(&[8, 6, 0, 0, 0]);
    v.extend_from_slice(&[0x00, 0x00, 0x00, 0x00]); // CRC 占位（预检不校验）
    v
}

/// 注入式剪贴板 fixture：probe() 弹出队列里的下一个结果（空队列 = Empty）。
/// 测试绝不依赖真实剪贴板。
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
        // FIFO: outcomes land in probe order.
        let mut outcomes = self.outcomes.lock().unwrap();
        if outcomes.is_empty() {
            PasteProbeOutcome::Empty
        } else {
            outcomes.remove(0)
        }
    }
}

/// Ctrl+V → 探针线程 → 应用结果：绕过真实事件循环的最短真路径。
/// （loop drain 是同一条 apply 路径的 6 行转发，循环本身不入集成测试。）
fn press_ctrl_v(shared: &SharedState, textarea: &mut TextArea, model: &mut TimelineModel) {
    handle_key(&ctrl(KeyCode::Char('v')), shared, textarea, model);
    let rx = shared
        .paste_probe_rx
        .lock()
        .unwrap()
        .take()
        .expect("Ctrl+V must spawn a probe");
    let outcome = rx.receiver.recv().expect("fixture probe must answer");
    rx.apply(textarea, model, outcome);
}

fn multiline_body(lines: usize) -> String {
    (1..=lines)
        .map(|i| format!("body line {i}"))
        .collect::<Vec<_>>()
        .join("\n")
}


#[test]
fn paste_at_or_above_line_threshold_folds_into_chip() {
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    let text = multiline_body(5);

    handle_paste(&text, &mut textarea, &mut model);

    assert_eq!(textarea.text(), text, "chip keeps the full buffer text");
    let elements = textarea.elements();
    assert_eq!(elements.len(), 1, "the paste folds into ONE element");
    assert_eq!(elements[0].kind, kind_paste());
    assert!(
        elements[0].display.is_some(),
        "the element carries a chip display line"
    );
}

#[test]
fn paste_below_threshold_inserts_inline() {
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    let text = multiline_body(3);

    handle_paste(&text, &mut textarea, &mut model);

    assert_eq!(textarea.text(), text);
    assert!(
        textarea.elements().is_empty(),
        "a 3-line paste stays plain text"
    );
}

#[test]
fn line_threshold_boundary_is_exactly_four_lines() {
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    handle_paste(&multiline_body(4), &mut textarea, &mut model);
    assert_eq!(textarea.elements().len(), 1, "4 lines fold (>= threshold)");

    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    handle_paste(&multiline_body(3), &mut textarea, &mut model);
    assert!(textarea.elements().is_empty(), "3 lines stay inline");
}

#[test]
fn byte_threshold_folds_large_single_line_paste() {
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    let big = "x".repeat(10_001);
    handle_paste(&big, &mut textarea, &mut model);
    assert_eq!(textarea.elements().len(), 1, ">10,000 bytes folds");

    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    let exact = "x".repeat(10_000);
    handle_paste(&exact, &mut textarea, &mut model);
    assert!(textarea.elements().is_empty(), "10,000 bytes stays inline");
}

#[test]
fn enter_on_chip_expands_but_enter_after_chip_submits() {
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    let text = multiline_body(6);

    // 粘贴后光标在 chip 末边界之后（element 的原子光标语义）——此时 Enter
    // 不展开、照常提交完整原文（grok：on-chip 才展开）。
    handle_paste(&text, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    let actions = drain_actions(&shared);
    assert_eq!(actions.len(), 1, "Enter after the chip submits");
    assert_eq!(actions[0].r#type, "submit");
    assert_eq!(actions[0].text.as_deref(), Some(text.as_str()));

    // 光标回到 chip 上（Left 从末边界跳到始边界）→ Enter 展开：元素消失、
    // 原文回到纯文本 draft，不产生 submit。
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    handle_paste(&text, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Left), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    assert!(drain_actions(&shared).is_empty(), "expand is an edit");
    assert!(textarea.elements().is_empty(), "the chip is gone");
    assert_eq!(textarea.text(), text, "the full paste text is restored");
}

#[test]
fn crlf_and_bare_cr_pastes_normalize() {
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    handle_paste("a\r\nb\rc\nd", &mut textarea, &mut model);
    assert_eq!(textarea.text(), "a\r\nb\nc\nd", "bare \\r becomes \\n");
}


#[test]
fn ctrl_v_probe_text_routes_through_paste_pipeline() {
    let mut shared = SharedState::new();
    shared.set_clipboard_source(FixedClipboardSource::new(vec![PasteProbeOutcome::Text(
        multiline_body(6),
    )]));
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();

    press_ctrl_v(&shared, &mut textarea, &mut model);

    assert_eq!(
        textarea.elements().len(),
        1,
        "text pastes fold by threshold"
    );
    assert_eq!(textarea.elements()[0].kind, kind_paste());
    assert!(model.paste_notice_text().is_none());
}

#[test]
fn ctrl_v_probe_image_creates_image_chip_and_submit_carries_payload() {
    let mut shared = SharedState::new();
    let png = png_header(32, 16);
    shared.set_clipboard_source(FixedClipboardSource::new(vec![PasteProbeOutcome::Image(
        ProbeImage {
            media_type: "image/png".into(),
            data: png.clone(),
        },
    )]));
    let mut model = TimelineModel::new();
    set_supported_image_cap(&mut model);
    let mut textarea = TextArea::new();

    press_ctrl_v(&shared, &mut textarea, &mut model);

    assert_eq!(
        textarea.text(),
        "[Image #1] ",
        "the chip placeholder + separator"
    );
    assert_eq!(textarea.elements().len(), 1);
    assert_eq!(textarea.elements()[0].kind, kind_image());
    let chip_data = {
        let chips = model.image_chips();
        assert_eq!(chips.len(), 1);
        assert_eq!(chips[0].display_number, 1);
        assert_eq!(chips[0].media_type, "image/png");
        chips[0].data_b64.clone()
    };
    use base64::Engine as _;
    assert_eq!(
        chip_data.as_ref(),
        base64::engine::general_purpose::STANDARD.encode(&png),
        "the payload carries canonical base64 of the encoded bytes"
    );

    // 图片 chip + 文字一起提交：text 保留 `[Image #N]` 占位 token，字节走
    // `TuiAction.images`（内容块组装在 TS 侧 attachments.ts）。
    handle_key(&key(KeyCode::Char('k')), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    let actions = drain_actions(&shared);
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].r#type, "submit");
    assert_eq!(actions[0].text.as_deref(), Some("[Image #1] k"));
    let images = actions[0].images.as_ref().expect("submit carries images");
    assert_eq!(images.len(), 1);
    assert_eq!(images[0].media_type, "image/png");
    assert_eq!(images[0].data, chip_data.as_ref());
    assert_eq!(images[0].name, None);
}

#[test]
fn second_image_chip_receives_next_display_number() {
    let mut shared = SharedState::new();
    shared.set_clipboard_source(FixedClipboardSource::new(vec![
        PasteProbeOutcome::Image(ProbeImage {
            media_type: "image/png".into(),
            data: png_header(32, 16),
        }),
        PasteProbeOutcome::Image(ProbeImage {
            media_type: "image/jpeg".into(),
            data: png_header(32, 16), // 头解析按 PNG；此处只关心 chip 编号
        }),
    ]));
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    press_ctrl_v(&shared, &mut textarea, &mut model);
    press_ctrl_v(&shared, &mut textarea, &mut model);
    assert!(textarea.text().starts_with("[Image #1] [Image #2] "));
    let chips = model.image_chips();
    assert_eq!(chips.len(), 2);
    assert_eq!(chips[0].display_number, 1);
    assert_eq!(chips[1].display_number, 2);
    assert_eq!(chips[1].media_type, "image/jpeg");
}

// 3. TUI 侧预检：限额与拒绝全部可见

#[test]
fn small_images_are_admitted_by_the_host_without_a_tui_minimum() {
    let mut shared = SharedState::new();
    shared.set_clipboard_source(FixedClipboardSource::new(vec![PasteProbeOutcome::Image(
        ProbeImage {
            media_type: "image/png".into(),
            data: png_header(7, 8),
        },
    )]));
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    press_ctrl_v(&shared, &mut textarea, &mut model);
    assert_eq!(model.image_chips().len(), 1);
    assert_eq!(textarea.text(), "[Image #1] ");
    assert!(model.paste_notice_text().is_none());
}

#[test]
fn tiff_clipboard_image_is_rejected_visibly() {
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    apply_paste_probe(
        &mut textarea,
        &mut model,
        PasteProbeOutcome::Image(ProbeImage {
            media_type: "image/tiff".into(),
            data: png_header(32, 16),
        }),
    );
    assert!(model.image_chips().is_empty());
    let notice = model.paste_notice_text().expect("rejection is visible");
    assert!(
        notice.contains("image/tiff"),
        "notice names the unsupported type: {notice}"
    );
}

#[test]
fn image_over_deployment_byte_limit_is_rejected_visibly() {
    let mut model = TimelineModel::new();
    model.apply(
        &dsh_build_tui::dto::PresentationEvent::new(
            u32::MAX,
            "chat_start",
            json!({"imageLimits": {"maxImageBytes": 20 * 1024 * 1024, "maxImagesPerMessage": 1}}),
        )
        .with_control(true),
    );
    let mut textarea = TextArea::new();
    let mut oversized = png_header(32, 16);
    oversized.resize(20 * 1024 * 1024 + 1, 0xFF); // 20 MiB + 1
    apply_paste_probe(
        &mut textarea,
        &mut model,
        PasteProbeOutcome::Image(ProbeImage {
            media_type: "image/png".into(),
            data: oversized,
        }),
    );
    assert!(model.image_chips().is_empty());
    let notice = model.paste_notice_text().expect("rejection is visible");
    assert!(
        notice.contains("20 MB"),
        "notice states the runtime cap: {notice}"
    );
}

#[test]
fn long_clipboard_image_without_a_complete_limit_round_trips_verbatim() {
    use base64::Engine;
    let mut bytes = png_header(640, 18000);
    bytes.resize(20 * 1024 * 1024 + 1, 0xab);
    for limits in [
        json!(null),
        json!({"maxImageBytes": 1}),
        json!({"maxImageBytes": 1, "maxImagesPerMessage": 0}),
        json!({"maxImageBytes": 1, "maxImagesPerMessage": 1.5}),
        json!({"maxImageBytes": 1, "maxImagesPerMessage": 9_007_199_254_740_992u64}),
    ] {
        let mut model = TimelineModel::new();
        model.apply(
            &dsh_build_tui::dto::PresentationEvent::new(
                u32::MAX,
                "chat_start",
                json!({"imageLimits": limits}),
            )
            .with_control(true),
        );
        let mut textarea = TextArea::new();
        let mut shared = SharedState::new();
        shared.set_clipboard_source(FixedClipboardSource::new(vec![PasteProbeOutcome::Image(
            ProbeImage {
                media_type: "image/png".into(),
                data: bytes.clone(),
            },
        )]));
        press_ctrl_v(&shared, &mut textarea, &mut model);
        assert_eq!(model.image_chips().len(), 1, "{limits}");
        assert!(
            base64::engine::general_purpose::STANDARD
                .decode(model.image_chips()[0].data_b64.as_bytes())
                .unwrap()
                == bytes
        );
    }
}

#[test]
fn chat_start_image_limits_drive_the_tui_preflight() {
    let mut model = TimelineModel::new();
    model.apply(
        &dsh_build_tui::dto::PresentationEvent::new(
            u32::MAX,
            "chat_start",
            json!({
                "sessionId": "s-1",
                "imageLimits": { "maxImageBytes": 4096, "maxImagesPerMessage": 2 },
            }),
        )
        .with_control(true),
    );
    assert_eq!(
        model.image_limits(),
        dsh_build_tui::tui::ImageLimits {
            max_bytes: 4096,
            max_count: 2
        },
        "the DTO limits are the runtime preflight values"
    );

    // 5 KB > 4 KB 运行时上限 → 可见拒绝（提示带 KB 上限）。
    let mut textarea = TextArea::new();
    let mut too_big = png_header(32, 16);
    too_big.resize(5 * 1024, 0xFF);
    apply_paste_probe(
        &mut textarea,
        &mut model,
        PasteProbeOutcome::Image(ProbeImage {
            media_type: "image/png".into(),
            data: too_big,
        }),
    );
    assert!(model.image_chips().is_empty());
    let notice = model.paste_notice_text().expect("rejection is visible");
    assert!(
        notice.contains("4 KB"),
        "notice states the runtime cap: {notice}"
    );

    // 上限 2 张：第 3 张被拒（运行时 maxImagesPerMessage）。
    let mut shared = SharedState::new();
    shared.set_clipboard_source(FixedClipboardSource::new(vec![
        PasteProbeOutcome::Image(ProbeImage {
            media_type: "image/png".into(),
            data: png_header(32, 16),
        }),
        PasteProbeOutcome::Image(ProbeImage {
            media_type: "image/png".into(),
            data: png_header(32, 16),
        }),
        PasteProbeOutcome::Image(ProbeImage {
            media_type: "image/png".into(),
            data: png_header(32, 16),
        }),
    ]));
    press_ctrl_v(&shared, &mut textarea, &mut model);
    press_ctrl_v(&shared, &mut textarea, &mut model);
    assert_eq!(model.image_chips().len(), 2);
    press_ctrl_v(&shared, &mut textarea, &mut model);
    assert_eq!(model.image_chips().len(), 2, "the 3rd chip is refused");
    let notice = model.paste_notice_text().expect("cap rejection is visible");
    assert!(
        notice.contains("最多 2 张图片"),
        "notice states the runtime cap: {notice}"
    );
}

#[test]
fn drain_submit_images_follows_buffer_order_not_insertion_order() {
    // 光标移到已有 chip 之前再粘第二张 —— textarea
    // 缓冲序是 #2 #1，而 chip 元数据只按插入序保留；drain 必须按当前元素
    // 区间排序，否则字节挂到错误的 `[Image #N]` 锚点上。
    let mut shared = SharedState::new();
    let first = png_header(32, 16);
    let second = png_header(64, 16);
    shared.set_clipboard_source(FixedClipboardSource::new(vec![
        PasteProbeOutcome::Image(ProbeImage {
            media_type: "image/png".into(),
            data: first.clone(),
        }),
        PasteProbeOutcome::Image(ProbeImage {
            media_type: "image/png".into(),
            data: second.clone(),
        }),
    ]));
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    press_ctrl_v(&shared, &mut textarea, &mut model);
    assert_eq!(textarea.text(), "[Image #1] ");
    // 用户把光标移到已有 chip 之前再粘第二张（等价于 Left 从 chip 的末边界
    // 跳到始边界）——textarea 缓冲序变成 #2 #1。
    textarea.set_cursor(0);
    press_ctrl_v(&shared, &mut textarea, &mut model);
    assert!(
        textarea.text().starts_with("[Image #2] [Image #1]"),
        "buffer order after the cursor move: {:?}",
        textarea.text()
    );

    let images = model.drain_submit_images(&textarea);
    assert_eq!(images.len(), 2);
    use base64::Engine as _;
    assert_eq!(
        images[0].data,
        base64::engine::general_purpose::STANDARD.encode(&second),
        "the buffer-first chip drains first"
    );
    assert_eq!(
        images[1].data,
        base64::engine::general_purpose::STANDARD.encode(&first),
        "the buffer-second chip drains second"
    );
    assert_eq!(images[0].display_number, Some(2));
    assert_eq!(images[0].token_ordinal, Some(0));
    assert_eq!(images[1].display_number, Some(1));
    assert_eq!(images[1].token_ordinal, Some(0));
}

#[test]
fn drain_submit_images_records_the_chip_occurrence_when_literal_tokens_precede_it() {
    let mut shared = SharedState::new();
    let bytes = png_header(16, 16);
    shared.set_clipboard_source(FixedClipboardSource::new(vec![PasteProbeOutcome::Image(
        ProbeImage {
            media_type: "image/png".into(),
            data: bytes.clone(),
        },
    )]));
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    press_ctrl_v(&shared, &mut textarea, &mut model);
    assert_eq!(textarea.text(), "[Image #1] ");
    // A literal `[Image #1]` before the atomic chip is ordinary user text.
    // The producer must record the chip's occurrence (1), not its first match.
    textarea.set_cursor(0);
    textarea.insert_str("literal [Image #1] ");
    assert!(textarea.text().starts_with("literal [Image #1] [Image #1]"));
    let images = model.drain_submit_images(&textarea);
    assert_eq!(images.len(), 1);
    assert_eq!(images[0].display_number, Some(1));
    assert_eq!(images[0].token_ordinal, Some(1));
}

#[test]
fn host_supplied_twenty_image_cap_is_enforced() {
    let mut shared = SharedState::new();
    let outcomes = (0..21)
        .map(|_| {
            PasteProbeOutcome::Image(ProbeImage {
                media_type: "image/png".into(),
                data: png_header(32, 16),
            })
        })
        .collect();
    shared.set_clipboard_source(FixedClipboardSource::new(outcomes));
    let mut model = TimelineModel::new();
    model.apply(
        &dsh_build_tui::dto::PresentationEvent::new(
            u32::MAX,
            "chat_start",
            json!({"imageLimits": {"maxImageBytes": 1024, "maxImagesPerMessage": 20}}),
        )
        .with_control(true),
    );
    set_supported_image_cap(&mut model);
    let mut textarea = TextArea::new();
    for _ in 0..20 {
        press_ctrl_v(&shared, &mut textarea, &mut model);
    }
    assert_eq!(model.image_chips().len(), 20);
    assert!(model.paste_notice_text().is_none());

    press_ctrl_v(&shared, &mut textarea, &mut model);
    assert_eq!(model.image_chips().len(), 20, "the 21st chip is refused");
    let notice = model.paste_notice_text().expect("cap rejection is visible");
    assert!(notice.contains("20"), "notice states the cap: {notice}");

    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    let actions = drain_actions(&shared);
    assert_eq!(actions.len(), 1);
    let images = actions[0].images.as_ref().expect("submit carries images");
    assert_eq!(images.len(), 20, "exactly the 20 admitted chips ride along");
}

#[test]
fn probe_failure_and_empty_clipboard_are_visible_not_silent() {
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    apply_paste_probe(&mut textarea, &mut model, PasteProbeOutcome::Empty);
    assert!(
        model.paste_notice_text().is_some(),
        "an empty clipboard answers visibly"
    );
    apply_paste_probe(
        &mut textarea,
        &mut model,
        PasteProbeOutcome::Failed("osascript 退出码 1".into()),
    );
    let notice = model.paste_notice_text().expect("failure is visible");
    assert!(
        notice.contains("osascript"),
        "notice carries the reason: {notice}"
    );
}


#[test]
fn ctrl_c_clear_drops_image_chips() {
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    let shared = SharedState::new();
    apply_paste_probe(
        &mut textarea,
        &mut model,
        PasteProbeOutcome::Image(ProbeImage {
            media_type: "image/png".into(),
            data: png_header(32, 16),
        }),
    );
    assert_eq!(model.image_chips().len(), 1);
    handle_key(
        &ctrl(KeyCode::Char('c')),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(textarea.text(), "");
    assert!(model.image_chips().is_empty(), "chips die with the draft");

    handle_key(&key(KeyCode::Char('h')), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    let actions = drain_actions(&shared);
    assert_eq!(actions.len(), 1);
    assert!(
        actions[0].images.is_none(),
        "a cleared chip never rides along with the next submit"
    );
}

#[test]
fn deleted_chip_element_is_not_submitted() {
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    let shared = SharedState::new();
    apply_paste_probe(
        &mut textarea,
        &mut model,
        PasteProbeOutcome::Image(ProbeImage {
            media_type: "image/png".into(),
            data: png_header(32, 16),
        }),
    );
    // 元素是原子编辑单元：chip 后再删到空（"[Image #1] " 共 11 字符）。
    for _ in 0..12 {
        handle_key(&backspace(), &shared, &mut textarea, &mut model);
    }
    assert_eq!(textarea.text(), "", "the atomic chip deletes as a unit");
    assert!(
        model.image_chips().is_empty(),
        "metadata syncs against the live elements"
    );
    handle_key(&key(KeyCode::Char('h')), &shared, &mut textarea, &mut model);
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    let actions = drain_actions(&shared);
    assert_eq!(actions.len(), 1);
    assert!(actions[0].images.is_none(), "the deleted image is gone");
}

#[test]
fn submit_resets_the_image_counter() {
    let mut model = TimelineModel::new();
    set_supported_image_cap(&mut model);
    let mut textarea = TextArea::new();
    let shared = SharedState::new();
    apply_paste_probe(
        &mut textarea,
        &mut model,
        PasteProbeOutcome::Image(ProbeImage {
            media_type: "image/png".into(),
            data: png_header(32, 16),
        }),
    );
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    drain_actions(&shared);
    assert!(model.image_chips().is_empty());

    apply_paste_probe(
        &mut textarea,
        &mut model,
        PasteProbeOutcome::Image(ProbeImage {
            media_type: "image/png".into(),
            data: png_header(32, 16),
        }),
    );
    assert_eq!(
        model.image_chips()[0].display_number,
        1,
        "numbering restarts"
    );
}

#[test]
fn idle_escape_and_stash_preserves_pasted_chip() {
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    handle_key(&key(KeyCode::Char('!')), &shared, &mut textarea, &mut model);
    assert!(model.shell_mode());
    handle_paste(&multiline_body(5), &mut textarea, &mut model);
    assert!(model.shell_mode(), "the chip lands inside shell mode");
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert_eq!(textarea.text(), format!("!{}", multiline_body(5)));
    assert_eq!(textarea.elements().len(), 1);
    assert!(model.image_chips().is_empty());
    handle_key(
        &KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(textarea.elements().is_empty());
    handle_key(
        &KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(textarea.text(), format!("!{}", multiline_body(5)));
    assert_eq!(textarea.elements().len(), 1);
    assert!(drain_actions(&shared).is_empty());
}

/// the busy rung uses the same mode-exit path, so an agent turn
/// running does not turn Esc into a cancel and the pasted chip stays intact.
#[test]
fn busy_escape_interrupts_and_preserves_pasted_chip() {
    let shared = SharedState::new();
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    model.apply(&dsh_build_tui::PresentationEvent::new(
        1,
        "turn",
        json!({ "turn": 1 }),
    ));
    assert!(model.agent_busy());
    handle_key(&key(KeyCode::Char('!')), &shared, &mut textarea, &mut model);
    handle_paste(&multiline_body(5), &mut textarea, &mut model);
    assert!(model.shell_mode(), "the chip lands inside shell mode");
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    let actions = drain_actions(&shared);
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].r#type, "cancel");
    assert_eq!(textarea.text(), format!("!{}", multiline_body(5)));
    assert_eq!(textarea.elements().len(), 1);
}

#[test]
fn chip_at_draft_start_does_not_open_completion_menus() {
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    // 粘贴体以 `/` 开头：buffer 文本会以 `/cmd` 起头，但那是 chip 的内容，
    // 不是用户打出的斜杠 —— slash 菜单必须保持关闭。
    handle_paste("/cmd\nbody2\nbody3\nbody4", &mut textarea, &mut model);
    assert_eq!(textarea.elements().len(), 1);
    assert!(!model.menu_open(), "no slash menu from chip buffer text");
    assert!(!model.shell_mode(), "no shell mode from chip buffer text");
}

#[test]
fn probe_outcome_is_dropped_when_composer_does_not_own_input() {
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    // 阻塞卡未 park 时拥有键盘：探针结果不得越过所有权边界改写 draft。
    model.apply(&dsh_build_tui::dto::PresentationEvent::new(
        1,
        "approval_request",
        serde_json::json!({"requestId":"ap-test","revision":1, "toolName": "bash", "callId": "c-1" }),
    ).with_control(true));
    assert!(model.has_pending_approval());
    apply_paste_probe(
        &mut textarea,
        &mut model,
        PasteProbeOutcome::Image(ProbeImage {
            media_type: "image/png".into(),
            data: png_header(32, 16),
        }),
    );
    assert_eq!(textarea.text(), "");
    assert!(model.image_chips().is_empty());
}

#[test]
fn shell_menu_tab_accept_preserves_a_pasted_image_chip() {
    // regression: Tab-accept used `set_text`,
    // which clears every atomic element — a pasted `[Image #N]` chip was
    // silently destroyed (stale image metadata; the literal placeholder
    // was submitted without the image, zero notice).
    use serde_json::json;
    let mut shared = SharedState::new();
    let png = png_header(32, 16);
    shared.set_clipboard_source(FixedClipboardSource::new(vec![PasteProbeOutcome::Image(
        ProbeImage {
            media_type: "image/png".into(),
            data: png.clone(),
        },
    )]));
    let mut model = TimelineModel::new();
    set_supported_image_cap(&mut model);
    // cwd fixture: `upt/` so the token after the chip completes as a
    // directory via path completion.
    let dir = std::env::temp_dir().join(format!("dsh-a5-chip-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("upt")).unwrap();
    model.apply(
        &dsh_build_tui::dto::PresentationEvent::new(
            u32::MAX,
            "chat_start",
            json!({ "cwd": dir.to_string_lossy() }),
        )
        .with_control(true),
    );

    let mut textarea = TextArea::new();
    handle_key(&key(KeyCode::Char('!')), &shared, &mut textarea, &mut model);
    press_ctrl_v(&shared, &mut textarea, &mut model); // [Image #1] chip
    for ch in "upt".chars() {
        handle_key(&key(KeyCode::Char(ch)), &shared, &mut textarea, &mut model);
    }
    assert!(model.shell_menu_open(), "path menu on `upt` must be open");

    handle_key(&key(KeyCode::Tab), &shared, &mut textarea, &mut model);
    assert_eq!(
        textarea.text(),
        "![Image #1] upt/",
        "the completed token lands after the chip"
    );
    assert_eq!(
        textarea.elements().len(),
        1,
        "the chip element must survive Tab accept"
    );
    assert_eq!(textarea.elements()[0].kind, kind_image());
    assert_eq!(
        model.image_chips().len(),
        1,
        "chip metadata must stay alive"
    );

    // `!command` now produces a shell-execute action (not submit).
    // The image chip is preserved in the composer (NOT sent with shell,
    // NOT silently discarded). It remains available for the next normal prompt.
    for ch in "color".chars() {
        handle_key(&key(KeyCode::Char(ch)), &shared, &mut textarea, &mut model);
    }
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    let actions = drain_actions(&shared);
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].r#type, "shell-execute");
    // shell-execute is {type, submissionId, command} — NO text, NO images.
    assert_eq!(actions[0].command.as_deref(), Some("upt/color"));
    assert!(
        actions[0].text.is_none(),
        "shell-execute must NOT carry text field"
    );
    assert!(
        actions[0].submission_id.is_some(),
        "shell action must have submissionId"
    );
    // shell-execute does NOT carry images; the chip stays in the composer.
    assert!(
        actions[0].images.is_none(),
        "shell-execute has no images field"
    );
    // The image chip must remain alive in the composer.
    assert_eq!(
        model.image_chips().len(),
        1,
        "image chip must be preserved for the next normal prompt"
    );
    assert_eq!(
        textarea.elements().len(),
        1,
        "image chip element must survive shell submit"
    );

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn command_menu_tab_accept_preserves_a_chip_after_the_token() {
    // regression: the slash-menu Tab path used
    // `set_text` too — a chip after the token was destroyed the same way.
    let mut shared = SharedState::new();
    let png = png_header(32, 16);
    shared.set_clipboard_source(FixedClipboardSource::new(vec![PasteProbeOutcome::Image(
        ProbeImage {
            media_type: "image/png".into(),
            data: png.clone(),
        },
    )]));
    let mut model = TimelineModel::new();
    model.apply(
        &dsh_build_tui::dto::PresentationEvent::new(
            u32::MAX,
            "commands",
            serde_json::json!({ "commands": [{ "name": "model", "description": "switch" }] }),
        )
        .with_control(true),
    );

    let mut textarea = TextArea::new();
    for ch in "/model ".chars() {
        handle_key(&key(KeyCode::Char(ch)), &shared, &mut textarea, &mut model);
    }
    assert!(
        !model.menu_open(),
        "the command separator closes completion"
    );
    press_ctrl_v(&shared, &mut textarea, &mut model);
    textarea.set_cursor("/model".len());
    model.update_command_menu_at_cursor(textarea.text(), textarea.cursor());
    assert!(
        model.menu_open(),
        "cursor on the head token can still complete"
    );

    handle_key(&key(KeyCode::Tab), &shared, &mut textarea, &mut model);
    assert_eq!(
        textarea.text(),
        "/model [Image #1] ",
        "idempotent re-completion, chip preserved verbatim"
    );
    assert_eq!(textarea.elements().len(), 1, "chip element must survive");
    assert_eq!(textarea.elements()[0].kind, kind_image());
    assert_eq!(
        model.image_chips().len(),
        1,
        "chip metadata must stay alive"
    );
}

#[test]
fn command_menu_tab_on_a_token_broken_by_a_chip_is_a_noop() {
    // Degenerate sibling: a chip pasted directly against the token breaks
    // the token (`/model[Image #1]` matches no command), so the accept
    // never fires — Tab is a no-op, the chip stays intact, nothing is
    // lost silently (the subsume-with-notice path only exists if the
    // completion actually rewrites the chip's span).
    let mut shared = SharedState::new();
    let png = png_header(32, 16);
    shared.set_clipboard_source(FixedClipboardSource::new(vec![PasteProbeOutcome::Image(
        ProbeImage {
            media_type: "image/png".into(),
            data: png.clone(),
        },
    )]));
    let mut model = TimelineModel::new();
    model.apply(
        &dsh_build_tui::dto::PresentationEvent::new(
            u32::MAX,
            "commands",
            serde_json::json!({ "commands": [{ "name": "model", "description": "switch" }] }),
        )
        .with_control(true),
    );

    let mut textarea = TextArea::new();
    for ch in "/model".chars() {
        handle_key(&key(KeyCode::Char(ch)), &shared, &mut textarea, &mut model);
    }
    press_ctrl_v(&shared, &mut textarea, &mut model); // glued: no space

    handle_key(&key(KeyCode::Tab), &shared, &mut textarea, &mut model);
    assert_eq!(
        textarea.text(),
        "/model[Image #1] ",
        "a non-matching token must not be rewritten"
    );
    assert_eq!(textarea.elements().len(), 1, "chip element stays intact");
    assert_eq!(model.image_chips().len(), 1, "chip metadata stays alive");
    assert!(
        drain_actions(&shared).is_empty(),
        "a no-op accept must not submit"
    );
}
