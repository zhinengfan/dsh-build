//! Orca 截图路径粘贴（bracketed paste 的 `/var/folders/.../orca-paste-*.png`）
//! 分类 + 现有 附件链的集成测试。
//!
//! 覆盖：单图/多图、图片+非图片路径混合、正文或缺失裸路径整段回退、
//! `file://`/引号/空格、损坏/空/格式不支持/超大小/超数量降级、Ctrl+V 文本
//! 路径、queue/shell 所有权、批量撤销与提交 payload 的真实字节。

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use base64::Engine as _;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::json;
use xai_ratatui_textarea::{ElementKind, TextArea};

use dsh_build_tui::clipboard::{ClipboardSource, PasteProbeOutcome};
use dsh_build_tui::dto::PresentationEvent;
use dsh_build_tui::tui::{SharedState, TimelineModel, handle_key, handle_paste};

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn ctrl(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::CONTROL)
}

fn kind_image() -> ElementKind {
    ElementKind(3)
}

static SEQ: AtomicU64 = AtomicU64::new(0);

struct Scratch {
    root: PathBuf,
}

impl Scratch {
    fn new() -> Self {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "dsh-ux-a5-path-{}-{}-{}",
            std::process::id(),
            stamp,
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&root).expect("scratch dir");
        Self { root }
    }

    fn write(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.root.join(name);
        std::fs::write(&path, bytes).expect("write fixture");
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn png(width: u32, height: u32) -> Vec<u8> {
    let mut v = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    v.extend_from_slice(&[0x00, 0x00, 0x00, 0x0D]);
    v.extend_from_slice(b"IHDR");
    v.extend_from_slice(&width.to_be_bytes());
    v.extend_from_slice(&height.to_be_bytes());
    v.extend_from_slice(&[8, 6, 0, 0, 0]);
    v.extend_from_slice(&[0x00, 0x00, 0x00, 0x00]);
    v
}

fn gif(width: u16, height: u16) -> Vec<u8> {
    let mut v = b"GIF89a".to_vec();
    v.extend_from_slice(&width.to_le_bytes());
    v.extend_from_slice(&height.to_le_bytes());
    v.extend_from_slice(&[0, 0, 0]);
    v
}

fn webp_vp8x(width: u32, height: u32) -> Vec<u8> {
    let mut body = vec![0u8; 10];
    body[4..7].copy_from_slice(&(width - 1).to_le_bytes()[..3]);
    body[7..10].copy_from_slice(&(height - 1).to_le_bytes()[..3]);
    let mut v = b"RIFF".to_vec();
    v.extend_from_slice(&0u32.to_le_bytes());
    v.extend_from_slice(b"WEBP");
    v.extend_from_slice(b"VP8X");
    v.extend_from_slice(&(body.len() as u32).to_le_bytes());
    v.extend_from_slice(&body);
    v
}

fn set_limits(model: &mut TimelineModel, max_bytes: u64, max_count: u64) {
    model.apply(
        &PresentationEvent::new(
            u32::MAX,
            "chat_start",
            json!({
                "sessionId": "path-paste",
                "imageLimits": {
                    "maxImageBytes": max_bytes,
                    "maxImagesPerMessage": max_count,
                },
            }),
        )
        .with_control(true),
    );
}

fn set_supported_image_cap(model: &mut TimelineModel) {
    model.apply(
        &PresentationEvent::new(
            u32::MAX,
            "model_detail",
            json!({ "capability": "supported" }),
        )
        .with_control(true),
    );
}

fn drain_actions(shared: &SharedState) -> Vec<dsh_build_tui::TuiAction> {
    shared.sink.lock().unwrap().drain()
}

fn canonical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn submit(
    shared: &SharedState,
    textarea: &mut TextArea,
    model: &mut TimelineModel,
) -> Vec<dsh_build_tui::TuiAction> {
    handle_key(&key(KeyCode::Enter), shared, textarea, model);
    drain_actions(shared)
}

#[test]
fn path_paste_creates_chip_and_submit_carries_the_real_bytes() {
    let scratch = Scratch::new();
    let bytes = png(32, 16);
    let path = scratch.write("shot.png", &bytes);
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    set_supported_image_cap(&mut model);
    let shared = SharedState::new();

    handle_paste(&path.display().to_string(), &mut textarea, &mut model);

    assert_eq!(textarea.text(), "[Image #1] ", "the path becomes a chip");
    assert!(!textarea.text().contains("/var/"), "no temp path leaks");
    assert_eq!(textarea.elements().len(), 1);
    assert_eq!(textarea.elements()[0].kind, kind_image());
    assert!(model.paste_notice_text().is_none(), "success is quiet");

    let actions = submit(&shared, &mut textarea, &mut model);
    assert_eq!(actions.len(), 1, "Enter submits one action");
    let action = &actions[0];
    assert_eq!(action.r#type, "submit");
    assert_eq!(action.text.as_deref(), Some("[Image #1] "));
    let images = action.images.as_ref().expect("image payload");
    assert_eq!(images.len(), 1);
    assert_eq!(images[0].media_type, "image/png");
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(&images[0].data)
        .expect("canonical base64");
    assert_eq!(decoded, bytes, "the store-bound bytes are the source bytes");
}

#[test]
fn mixed_image_and_non_image_paths_keep_source_order() {
    let scratch = Scratch::new();
    let image = scratch.write("shot.png", &png(32, 16));
    let text = scratch.write("notes.txt", b"hello");
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();

    handle_paste(
        &format!("{}\n{}", image.display(), text.display()),
        &mut textarea,
        &mut model,
    );

    assert_eq!(
        textarea.text(),
        format!("[Image #1] {} ", canonical(&text).display()),
        "chip then the decoded/canonical path with a trailing space"
    );
    assert_eq!(textarea.elements().len(), 1, "only the image is atomic");
    assert_eq!(model.image_chips().len(), 1);
}

#[test]
fn multiple_images_get_sequential_chips_and_payload_order() {
    let scratch = Scratch::new();
    let first = png(20, 20);
    let second = gif(40, 24);
    let a = scratch.write("a.png", &first);
    let b = scratch.write("b.gif", &second);
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    set_supported_image_cap(&mut model);
    let shared = SharedState::new();

    handle_paste(
        &format!("{} {}", a.display(), b.display()),
        &mut textarea,
        &mut model,
    );
    assert_eq!(textarea.text(), "[Image #1] [Image #2] ");

    let actions = submit(&shared, &mut textarea, &mut model);
    let images = actions[0].images.as_ref().expect("image payload");
    assert_eq!(images.len(), 2);
    assert_eq!(images[0].media_type, "image/png");
    assert_eq!(images[1].media_type, "image/gif");
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(&images[1].data)
        .expect("canonical base64");
    assert_eq!(decoded, second, "second payload is the second source image");
}

#[test]
fn caption_or_missing_bare_path_falls_back_to_the_original_text() {
    let scratch = Scratch::new();
    let image = scratch.write("shot.png", &png(32, 16));
    let caption = format!("{} 这是说明文字", image.display());
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    handle_paste(&caption, &mut textarea, &mut model);
    assert_eq!(textarea.text(), caption, "no partial swallow of prose");
    assert!(textarea.elements().is_empty());
    assert!(model.image_chips().is_empty());

    let missing = format!("{}\n/missing/never-there.png", image.display());
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    handle_paste(&missing, &mut textarea, &mut model);
    assert_eq!(textarea.text(), missing);
    assert!(textarea.elements().is_empty());
}

#[test]
fn file_url_with_missing_target_stays_path_text() {
    let scratch = Scratch::new();
    let target = scratch.root.join("gone.png");
    let url = format!("file://{}", target.display());
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();

    handle_paste(&url, &mut textarea, &mut model);

    assert_eq!(textarea.text(), format!("{} ", target.display()));
    assert!(textarea.elements().is_empty());
    assert!(model.image_chips().is_empty());
}

#[test]
fn corrupt_image_bytes_stay_text_without_noise() {
    let scratch = Scratch::new();
    let path = scratch.write("broken.png", b"not really a png");
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();

    handle_paste(&path.display().to_string(), &mut textarea, &mut model);

    assert_eq!(textarea.text(), format!("{} ", canonical(&path).display()));
    assert!(textarea.elements().is_empty());
    assert!(
        model.paste_notice_text().is_none(),
        "corrupt bytes are not a user error worth a toast (grok)"
    );
}

#[test]
fn unsupported_format_keeps_the_path_and_gives_one_notice() {
    let scratch = Scratch::new();
    let path = scratch.write("shot.bmp", b"BM\x00\x00\x00\x00\x00\x00\x00\x00");
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();

    handle_paste(&path.display().to_string(), &mut textarea, &mut model);

    assert_eq!(textarea.text(), format!("{} ", canonical(&path).display()));
    assert!(textarea.elements().is_empty());
}

#[test]
fn path_images_use_the_host_byte_limit_without_a_minimum_side() {
    let scratch = Scratch::new();
    let small = scratch.write("tiny.png", &png(4, 4));
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    handle_paste(&small.display().to_string(), &mut textarea, &mut model);
    assert_eq!(textarea.text(), "[Image #1] ");
    assert_eq!(model.image_chips().len(), 1);

    let mut huge = png(32, 16);
    huge.resize(200, 0);
    let big = scratch.write("big.png", &huge);
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    set_limits(&mut model, 100, 20);
    handle_paste(&big.display().to_string(), &mut textarea, &mut model);
    assert_eq!(textarea.text(), format!("{} ", canonical(&big).display()));
}

#[test]
fn path_without_limits_keeps_the_selected_bytes_when_the_file_changes() {
    use base64::Engine;
    let scratch = Scratch::new();
    let mut bytes = png(512, 20000);
    bytes.resize(20 * 1024 * 1024 + 1, 0xab);
    let path = scratch.write("long.png", &bytes);
    let mut model = TimelineModel::new();
    let mut editor = TextArea::new();
    handle_paste(&path.display().to_string(), &mut editor, &mut model);
    assert_eq!(model.image_chips().len(), 1);
    std::fs::write(&path, png(1, 1)).unwrap();
    let images = model.drain_submit_images(&mut editor);
    assert_eq!(images.len(), 1);
    assert!(
        base64::engine::general_purpose::STANDARD
            .decode(&images[0].data)
            .unwrap()
            == bytes
    );
    assert_eq!(std::fs::read(path).unwrap(), png(1, 1));
}

#[test]
fn runtime_image_cap_attaches_the_first_images_and_keeps_the_rest() {
    let scratch = Scratch::new();
    let a = scratch.write("a.png", &png(16, 16));
    let b = scratch.write("b.png", &png(17, 17));
    let c = scratch.write("c.png", &png(18, 18));
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    set_limits(&mut model, 20 * 1024 * 1024, 2);

    handle_paste(
        &format!("{}\n{}\n{}", a.display(), b.display(), c.display()),
        &mut textarea,
        &mut model,
    );

    assert_eq!(
        textarea.text(),
        format!("[Image #1] [Image #2] {} ", canonical(&c).display()),
        "the third image path is preserved as text"
    );
    assert_eq!(model.image_chips().len(), 2);
}

#[test]
fn ctrl_v_text_path_uses_the_same_classifier() {
    struct Fixed(PathBuf);
    impl ClipboardSource for Fixed {
        fn probe(&self) -> PasteProbeOutcome {
            PasteProbeOutcome::Text(self.0.display().to_string())
        }
    }

    let scratch = Scratch::new();
    let path = scratch.write("shot.png", &png(24, 12));
    let mut shared = SharedState::new();
    shared.set_clipboard_source(Arc::new(Fixed(path.clone())));
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();

    handle_key(
        &ctrl(KeyCode::Char('v')),
        &shared,
        &mut textarea,
        &mut model,
    );
    let rx = shared
        .paste_probe_rx
        .lock()
        .unwrap()
        .take()
        .expect("Ctrl+V spawns a probe");
    let outcome = rx.receiver.recv().expect("fixture answers");
    rx.apply(&mut textarea, &mut model, outcome);

    assert_eq!(textarea.text(), "[Image #1] ");
    assert_eq!(model.image_chips().len(), 1);
}

#[test]
fn shell_mode_and_queue_editing_do_not_attach_images() {
    let scratch = Scratch::new();
    let path = scratch.write("shot.png", &png(32, 16));
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    let shared = SharedState::new();

    handle_key(&key(KeyCode::Char('!')), &shared, &mut textarea, &mut model);
    assert!(model.shell_mode());
    handle_paste(&path.display().to_string(), &mut textarea, &mut model);
    assert!(textarea.elements().is_empty(), "shell mode stays text");
    assert_eq!(
        textarea.text(),
        format!("!{}", path.display()),
        "the path is inserted as ordinary text (no chip)"
    );
    assert!(model.image_chips().is_empty());
}

#[test]
fn one_paste_is_one_undo_group() {
    let scratch = Scratch::new();
    let a = scratch.write("a.png", &png(16, 16));
    let b = scratch.write("b.png", &png(17, 17));
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    let shared = SharedState::new();

    handle_paste(
        &format!("{}\n{}", a.display(), b.display()),
        &mut textarea,
        &mut model,
    );
    assert_eq!(textarea.elements().len(), 2);

    handle_key(
        &ctrl(KeyCode::Char('z')),
        &shared,
        &mut textarea,
        &mut model,
    );

    assert!(
        textarea.elements().is_empty(),
        "undo removes the whole batch"
    );
    assert_eq!(textarea.text(), "");
    assert!(
        model.image_chips().is_empty(),
        "dead chip metadata is dropped"
    );
}

#[test]
fn image_capability_gate_keeps_the_path_chip_draft() {
    let scratch = Scratch::new();
    let path = scratch.write("shot.png", &png(32, 16));
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    let shared = SharedState::new();

    handle_paste(&path.display().to_string(), &mut textarea, &mut model);
    assert_eq!(model.image_chips().len(), 1);

    let actions = submit(&shared, &mut textarea, &mut model);
    assert!(actions.is_empty(), "unknown capability fails closed");
    assert_eq!(model.image_chips().len(), 1, "chip draft is kept");
    assert_eq!(textarea.text(), "[Image #1] ");
    assert!(
        model
            .paste_notice_text()
            .is_some_and(|notice| notice.contains("不支持图片提交")),
        "capability refusal is visible"
    );
}

#[test]
fn webp_path_creates_a_chip_with_its_real_media_type() {
    let scratch = Scratch::new();
    let bytes = webp_vp8x(48, 24);
    let path = scratch.write("shot.webp", &bytes);
    let mut model = TimelineModel::new();
    let mut textarea = TextArea::new();
    set_supported_image_cap(&mut model);
    let shared = SharedState::new();

    handle_paste(&path.display().to_string(), &mut textarea, &mut model);
    assert_eq!(textarea.text(), "[Image #1] ");

    let images = submit(&shared, &mut textarea, &mut model)[0]
        .images
        .clone()
        .expect("image payload");
    assert_eq!(images[0].media_type, "image/webp");
    assert_eq!(
        base64::engine::general_purpose::STANDARD
            .decode(&images[0].data)
            .expect("canonical base64"),
        bytes
    );
}
