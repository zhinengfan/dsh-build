//! 从 `tui.rs` 移出的子模块（作为 `tui` 的子模块，可直接访问父模块私有项）。

use super::paste_path::try_apply_path_paste;
use super::*;

use super::ui_runtime::UiSurface;

/// Startup paste before a frame has been declared.
pub fn handle_paste(text: &str, textarea: &mut TextArea, model: &mut TimelineModel) {
    if !model.user_terminal.is_open() {
        handle_routed_paste(model.keyboard_surface(), text, textarea, model);
    }
}

pub(super) fn handle_routed_paste(
    surface: UiSurface,
    text: &str,
    textarea: &mut TextArea,
    model: &mut TimelineModel,
) {
    if text.is_empty() {
        return;
    }
    let previous = model.toast().map(|(_, shown)| *shown);
    let applied = match surface {
        UiSurface::Sheet(layer) => apply_sheet_paste(model, layer, text),
        UiSurface::Card => {
            if let Some(review) = model.questions.last_mut().and_then(|q| q.review.as_mut()) {
                review.paste(text)
            } else {
                model
                    .active_freeform_question()
                    .is_some_and(|q| q.paste_freeform(text))
            }
        }
        UiSurface::Reader if !model.reader_hidden_by_card() => {
            model.presentation_mut().paste_viewer_search(text)
        }
        UiSurface::Workspace => apply_composer_paste(text, textarea, model),
        _ => false,
    };
    if applied {
        model.dismiss_toast_after(previous);
        model.dirty = true;
    }
}

fn apply_composer_paste(text: &str, textarea: &mut TextArea, model: &mut TimelineModel) -> bool {
    model.consume_switch_draft_restore(textarea);
    model.consume_text_submit_restore(textarea);
    if model.resume_pending {
        return false;
    }
    if model.pending_ownership_alive() {
        model.buffer_pending_str(text);
        return false;
    }
    if !composer_owns_text_input(model) {
        if !timeline_reflow_open(model) {
            return false;
        }
        model.fullscreen_mut().set_focus(FullscreenFocus::Composer);
    }
    if !try_apply_path_paste(textarea, model, text) {
        insert_pasted_text(textarea, model, text);
    }
    true
}

fn apply_sheet_paste(
    model: &mut TimelineModel,
    layer: super::modal_sheet::ModalLayer,
    text: &str,
) -> bool {
    use super::modal_sheet::ModalLayer;
    if model.sheet_to_render() != Some(layer)
        || model.sheet.help == Some(layer)
        || model.sheet.action_row == Some(layer)
        || model.selection_modal_hidden()
    {
        return false;
    }
    match layer {
        ModalLayer::Settings => model
            .settings_picker_mut()
            .is_some_and(|p| p.handle_paste(text)),
        ModalLayer::Workspace => model
            .sheet
            .workspace
            .as_mut()
            .is_some_and(|panel| panel.paste(text)),
        ModalLayer::Model => model
            .model_picker_mut()
            .is_some_and(|p| p.handle_paste(text)),
        ModalLayer::Login => model.login_mut().is_some_and(|p| p.handle_paste(text)),
        ModalLayer::Resume => {
            let applied = model
                .resume_picker_mut()
                .and_then(|p| p.handle_paste(text))
                .is_some();
            model.pending_resume_search |= applied;
            applied
        }
        _ => false,
    }
}

/// Normalize bare `\r` to `\n`, leaving `\r\n` pairs intact (grok
/// `normalize_cr` @ d71f6e0): some terminals send bare `\r` for line breaks
/// in bracketed-paste content, and `str::lines()` only splits on `\n`.
pub(crate) fn normalize_cr(text: &str) -> String {
    if !text.contains('\r') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\r' {
            if chars.peek() == Some(&'\n') {
                out.push('\r'); // `\r\n` pair stays intact.
            } else {
                out.push('\n'); // bare `\r` is a line break.
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// the paste-into-composer pipeline (grok `PromptWidget:handle_paste`
/// semantics @ d71f6e0). At/above the threshold — at least
/// `PASTE_CHIP_MIN_LINES` lines, or more than `PASTE_CHIP_BYTES` bytes — the
/// paste becomes ONE atomic `[Pasted: N lines]` (or byte-sized) chip element:
/// the full text stays in the buffer (submit sends it verbatim) while the
/// element `display` folds it to a single row. Enter on the chip expands it
/// back (`inline_element`). Smaller pastes insert inline as before.
///
/// (grok repaste-to-expand @ d71f6e0): pasting the SAME
/// content while its chip is already in the draft EXPANDS that chip in place
/// (`inline_element`) instead of inserting a second copy — the re-paste is
/// the discoverable expand gesture for content too large to comfortably
/// select for Enter-on-chip.
pub(crate) fn insert_pasted_text(textarea: &mut TextArea, model: &mut TimelineModel, raw: &str) {
    let text = normalize_cr(raw);
    if text.is_empty() {
        return;
    }
    let line_count = text.lines().count();
    let by_lines = line_count >= PASTE_CHIP_MIN_LINES;
    let by_bytes = text.len() > PASTE_CHIP_BYTES;
    if by_lines || by_bytes {
        // Repaste-to-expand: a live paste chip holding byte-identical content
        // is inlined (cursor lands after the expanded region) and the notice
        // says so; no duplicate chip is created.
        let expand_id = textarea
            .elements()
            .iter()
            .rev()
            .find(|e| e.kind == KIND_PASTE && textarea.element_text(e.id) == Some(text.as_str()))
            .map(|e| e.id);
        if let Some(id) = expand_id {
            textarea.inline_element(id);
            model.set_paste_notice(tr(k::PASTE_EXPANDED));
            model.sync_composer_after_edit(textarea);
            return;
        }
        textarea.insert_element(&text, KIND_PASTE, Some(folded_paste_display(&text)));
    } else {
        textarea.insert_str(&text);
    }
    model.sync_composer_after_edit(textarea);
}

pub(crate) fn folded_paste_display(text: &str) -> Line<'static> {
    if text.len() > PASTE_CHIP_BYTES {
        paste_chip_display_bytes(text.len())
    } else {
        paste_chip_display(text.lines().count())
    }
}

/// grok `paste_chip_display` @ d71f6e0: `[Pasted: N lines]`.
pub(crate) fn paste_chip_display(line_count: usize) -> Line<'static> {
    chip_display_line(format!(
        "Pasted: {} line{}",
        line_count,
        if line_count != 1 { "s" } else { "" }
    ))
}

/// Byte-triggered chip label: `[Pasted: 12 KB]` / `[Pasted: 1.0 MB]`
/// (decimal units, grok `paste_chip_display_bytes`).
pub(crate) fn paste_chip_display_bytes(byte_len: usize) -> Line<'static> {
    let size = if byte_len >= 1_000_000 {
        format!("{:.1} MB", byte_len as f64 / 1_000_000.0)
    } else if byte_len >= 1000 {
        format!("{} KB", byte_len / 1000)
    } else {
        format!("{byte_len} bytes")
    };
    chip_display_line(format!("Pasted: {size}"))
}

/// Image chip label: `[Image #N]` (grok `chip_line("Image #N")`).
pub(crate) fn image_chip_display(display_number: usize) -> Line<'static> {
    chip_display_line(format!("Image #{display_number}"))
}

/// The shared chip styling: dim brackets + cyan label (the textarea's own
/// default element color, so both rendering paths agree).
pub(crate) fn chip_display_line(label: String) -> Line<'static> {
    Line::from(vec![
        Span::styled("[", crate::theme::muted()),
        Span::styled(
            label,
            Style::default().fg(crate::theme::palette().accent_info),
        ),
        Span::styled("]", crate::theme::muted()),
    ])
}

/// The paste chip (if any) the cursor is strictly ON — grok's Enter-to-expand
/// targeting (`element_at_cursor`): a cursor merely adjacent to a chip keeps
/// its normal behavior (submit or newline), only an on-chip cursor expands.
pub(crate) fn paste_chip_under_cursor(textarea: &TextArea) -> Option<ElementId> {
    let element = textarea.element_at_cursor()?;
    (element.kind == KIND_PASTE).then_some(element.id)
}

/// apply a completed clipboard probe (Ctrl+V) to the composer.
/// Ownership-gated like every text-input path: with a modal/card/parker on
/// top the outcome is dropped (the same keys would be swallowed too).
pub fn apply_paste_probe(
    textarea: &mut TextArea,
    model: &mut TimelineModel,
    outcome: PasteProbeOutcome,
) {
    if let Some(layer) = model.keyboard_sheet() {
        if let PasteProbeOutcome::Text(text) = outcome {
            handle_routed_paste(UiSurface::Sheet(layer), &text, textarea, model);
        }
        return;
    }
    if model.card_keyboard() {
        if let PasteProbeOutcome::Text(text) = outcome {
            handle_routed_paste(UiSurface::Card, &text, textarea, model);
        }
        return;
    }
    if !composer_owns_text_input(model) {
        return;
    }
    let previous = model.toast().map(|(_, shown)| *shown);
    match outcome {
        PasteProbeOutcome::Image(_) if model.queue_editing().is_some() => {
            model.set_paste_notice(tr(k::PASTE_QUEUE_TEXT_ONLY));
        }
        PasteProbeOutcome::Image(image) => {
            let before = textarea.elements().len();
            insert_image_chip(textarea, model, &image.media_type, &image.data);
            if textarea.elements().len() != before {
                model.dismiss_toast_after(previous);
            }
        }
        PasteProbeOutcome::Text(text) => {
            handle_routed_paste(UiSurface::Workspace, &text, textarea, model);
        }
        PasteProbeOutcome::Empty => {
            model.set_paste_notice(tr(k::PASTE_EMPTY));
        }
        PasteProbeOutcome::Failed(reason) => {
            model.set_paste_notice(tw!(k::PASTE_READ_FAILED, "reason" => reason));
        }
    }
    model.dirty = true;
}

/// turn probed clipboard bytes into an atomic `[Image #N]` chip
/// (grok `insert_image` @ d71f6e0, preflight adjusted to DSH deployment
/// limits). The image wins over any caption text: the caller routes an
/// `Image` outcome here WITHOUT inserting the clipboard text. Every
/// rejection is a visible composer notice — nothing fails silently.
pub(crate) fn insert_image_chip(
    textarea: &mut TextArea,
    model: &mut TimelineModel,
    media_type: &str,
    data: &[u8],
) {
    match preflight_image(model, media_type, data) {
        Ok(()) => insert_image_chip_preflighted(textarea, model, media_type, data),
        Err(reject) => model.set_paste_notice(reject.notice()),
    }
}

/// One image preflight refusal. The same checks feed both the clipboard chord
/// (`insert_image_chip`, which surfaces the detailed notice) and the path
/// batch (`paste_path`, which keeps the path text and collapses reasons).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ImageReject {
    Unsupported(String),
    Cap(usize),
    SizeUnknown,
    TooSmall { width: u32, height: u32 },
    TooLarge { limit: usize },
}

impl ImageReject {
    /// Detailed, user-visible reason for the Ctrl+V chord (existing copy).
    fn notice(&self) -> String {
        match self {
            Self::Unsupported(media_type) => {
                tw!(k::PASTE_IMAGE_UNSUPPORTED, "t" => media_type.clone())
            }
            Self::Cap(max) => crate::i18n::format_tr(
                crate::i18n::tr_count(k::PASTE_MAX_IMAGES_ONE, k::PASTE_MAX_IMAGES_OTHER, *max),
                &[("n", max.to_string())],
            ),
            Self::SizeUnknown => tr(k::PASTE_SIZE_UNKNOWN).to_string(),
            Self::TooSmall { width, height } => tw!(
                k::PASTE_TOO_SMALL,
                "w" => *width,
                "h" => *height,
                "min" => MIN_IMAGE_SIDE_PX
            ),
            Self::TooLarge { limit } => tw!(
                k::PASTE_TOO_LARGE,
                "limit" => human_byte_limit(*limit)
            ),
        }
    }
}

/// The single preflight definition (grok min-side + DSH runtime
/// `imageLimits`). Never stricter than the host gate: absent/malformed DTO
/// limits fall back to the store defaults.
pub(crate) fn preflight_image(
    model: &TimelineModel,
    media_type: &str,
    data: &[u8],
) -> Result<(), ImageReject> {
    let Some(dimensions) = probe_image_dimensions(data) else {
        return Err(ImageReject::SizeUnknown);
    };
    preflight_image_shape(model, media_type, data.len(), dimensions)
}

/// Preflight with dimensions already parsed (the path batch rejects corrupt
/// images during classification, so it must not parse the header twice).
pub(crate) fn preflight_image_shape(
    model: &TimelineModel,
    media_type: &str,
    byte_len: usize,
    (width, height): (u32, u32),
) -> Result<(), ImageReject> {
    // host `imageLimits.mediaTypes`: png/jpeg/webp/gif (BMP/TIFF are not
    // attachment formats; the clipboard probe may still hand us TIFF).
    if !matches!(
        media_type,
        "image/png" | "image/jpeg" | "image/webp" | "image/gif"
    ) {
        return Err(ImageReject::Unsupported(media_type.to_string()));
    }
    let limits = model.image_limits;
    if model.image_chips.len() >= limits.max_count {
        return Err(ImageReject::Cap(limits.max_count));
    }
    if width < MIN_IMAGE_SIDE_PX || height < MIN_IMAGE_SIDE_PX {
        return Err(ImageReject::TooSmall { width, height });
    }
    if byte_len > limits.max_bytes {
        return Err(ImageReject::TooLarge {
            limit: limits.max_bytes,
        });
    }
    Ok(())
}

/// Insert a chip whose preflight already passed. Kept separate so a path
/// batch can check every item without emitting per-item notices.
pub(crate) fn insert_image_chip_preflighted(
    textarea: &mut TextArea,
    model: &mut TimelineModel,
    media_type: &str,
    data: &[u8],
) {
    model.image_counter += 1;
    let display_number = model.image_counter;
    use base64::Engine as _;
    let data_b64 = base64::engine::general_purpose::STANDARD.encode(data);
    let placeholder = format!("[Image #{display_number}]");
    let element_id = textarea.insert_element(
        &placeholder,
        KIND_IMAGE,
        Some(image_chip_display(display_number)),
    );
    // grok appends a separating space so the next chip/keystroke starts clean.
    textarea.insert_str(" ");
    model.image_chips.push(ImageChip {
        order: Some(super::composer_references::next_reference_order()),
        element_id,
        display_number,
        token_ordinal: None,
        media_type: media_type.to_string(),
        data_b64,
        name: None,
    });
    model.sync_composer_after_edit(textarea);
}
