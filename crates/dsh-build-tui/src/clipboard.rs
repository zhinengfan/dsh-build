//! system clipboard probe for image paste (Ctrl+V) — Rust side.
//!
//! grok reference (`xai-org/grok-build` @ `d71f6e0`): `is_paste_key` is
//! **Ctrl+V** (plus Super+V) — macOS terminals intercept Cmd+V and turn it
//! into a terminal-mediated bracketed paste of the TEXT clipboard only, so an
//! app-visible chord must be a terminal key. grok then reads the clipboard
//! itself (`pbpaste` text + `osascript` raster probe on macOS, arboard
//! elsewhere) so an image clipboard survives the terminal hop. dsh-build
//! adopts the same chord (Ctrl+V) and the same macOS reading route; the
//! bracketed-paste path stays the terminal's own text paste (existing
//! `handle_paste`, now with the paste-chip threshold).
//!
//! Reading happens in Rust (not TS) because the encoded bytes must never leave
//! the presentation pipeline: the probe returns raw encoded image bytes, the
//! caller base64s them into a `TuiAction` (lossless JSON) and the
//! TS side hands them to the official DSH `admitEncodedImages` seam — the
//! attachments store owns the durable copy (no second truth).
//!
//! macOS route (grok `xai-grok-shared/src/clipboard.rs` @ d71f6e0):
//! `pbpaste -Prefer txt` for text, one `osascript` probing
//! `«class PNGf»` → `«class TIFF»` → `«class JPEG»` through temp files (no
//! brittle hex parsing of AppleScript output). TIFF is returned but rejected
//! by the composer preflight with a visible message: the DSH deployment
//! accepts `image/png | image/jpeg | image/webp | image/gif` only
//! (`dsh-attachment-local` `imageLimits.mediaTypes`), and grok's native
//! AppKit hot path is deliberately not reproduced here (unsafe FFI surface for
//! a sub-millisecond gain; the osascript round-trip is a one-shot user
//! gesture, run off the UI thread).

use std::process::Stdio;

use crate::i18n::{k, tw};
use std::sync::Arc;

/// One raster image read from the system clipboard: ENCODED bytes (the
/// macOS probe returns PNG/JPEG/TIFF), not raw pixels — suitable for base64
/// transport into DSH admission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeImage {
    pub media_type: String,
    pub data: Vec<u8>,
}

/// The outcome of one clipboard probe, consumed by the composer
/// (`apply_paste_probe` in `tui.rs`). Every variant has a visible handling:
/// `Image` inserts an `[Image #N]` chip, `Text` runs the paste-chip pipeline,
/// `Empty`/`Failed` surface a transient composer notice (visible,
/// never silent).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PasteProbeOutcome {
    /// Clipboard had text and no image: insert through the paste-chip
    /// pipeline (threshold folding). `None` text is reported as `Empty`.
    Text(String),
    /// Clipboard held a raster image; the image wins over any caption text
    /// (grok's ImageOnly/FileUrlsThenImage semantics at d71f6e0).
    Image(ProbeImage),
    /// Neither text nor image (or text empty and no raster): visible hint.
    Empty,
    /// The probe itself failed (missing tool, platform without support, …):
    /// visible hint carrying the reason.
    Failed(String),
}

/// Pluggable clipboard backend. The production source is [`OsClipboardSource`];
/// tests inject a fixture so no test depends on the real user clipboard.
pub trait ClipboardSource: Send + Sync + 'static {
    fn probe(&self) -> PasteProbeOutcome;
}

/// Run one probe on a detached thread and return the receiver for the TUI
/// loop to drain (grok defers the ~100-300 ms osascript off the event loop;
/// the TUI drain point applies it between frames).
pub fn spawn_probe(
    source: Arc<dyn ClipboardSource>,
) -> std::sync::mpsc::Receiver<PasteProbeOutcome> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(source.probe());
    });
    rx
}

/// Production clipboard source. macOS: pbpaste + osascript (see module doc).
/// Other platforms: visible `Failed` — bracketed paste remains the text paste
/// path there (macOS/Linux first-class; Linux Ctrl+V image reading
/// needs arboard/X11 selections, deferred with the platform work).
pub struct OsClipboardSource;

impl ClipboardSource for OsClipboardSource {
    fn probe(&self) -> PasteProbeOutcome {
        #[cfg(target_os = "macos")]
        {
            macos_probe()
        }
        #[cfg(not(target_os = "macos"))]
        {
            PasteProbeOutcome::Failed(crate::i18n::tr(k::CLIP_UNSUPPORTED).to_string())
        }
    }
}

/// macOS: read text, then decide whether the heavier image probe is worth it.
///
/// grok's route at d71f6e0: a lone URL skips the probe (a pasted link is a
/// navigation intent, never an image caption); every other clipboard shape
/// probes the raster and the image wins over the caption text.
#[cfg(target_os = "macos")]
fn macos_probe() -> PasteProbeOutcome {
    let text = match pbpaste_text() {
        Ok(text) => text,
        Err(error) => return PasteProbeOutcome::Failed(error),
    };
    let trimmed = text.as_deref().map(str::trim).unwrap_or("");
    let probe_wanted = if trimmed.is_empty() {
        true
    } else {
        !lone_http_url(trimmed)
    };
    let image = if probe_wanted {
        match macos_clipboard_image() {
            Ok(image) => image,
            Err(error) => return PasteProbeOutcome::Failed(error),
        }
    } else {
        None
    };
    if let Some(image) = image {
        return PasteProbeOutcome::Image(image);
    }
    match text {
        Some(text) if !text.trim().is_empty() => PasteProbeOutcome::Text(text),
        _ => PasteProbeOutcome::Empty,
    }
}

/// True when the trimmed text is a single http(s) URL (grok
/// `lone_http_url_trimmed`): pasting a link routes as text, no raster probe.
#[cfg(target_os = "macos")]
fn lone_http_url(trimmed: &str) -> bool {
    let lower = trimmed.to_lowercase();
    let is_url = lower.starts_with("http://") || lower.starts_with("https://");
    is_url && !trimmed[..].contains(char::is_whitespace)
}

/// `pbpaste -Prefer txt` — empty output maps to `None` (grok get_text).
#[cfg(target_os = "macos")]
fn pbpaste_text() -> Result<Option<String>, String> {
    let output = crate::helper_env::helper("pbpaste")
        .arg("-Prefer")
        .arg("txt")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .map_err(|error| tw!(k::CLIP_PBPASTE_UNAVAILABLE, "error" => error))?;
    if !output.status.success() {
        return Err(tw!(k::CLIP_PBPASTE_EXIT, "code" => output.status));
    }
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    if text.is_empty() {
        Ok(None)
    } else {
        Ok(Some(text))
    }
}

/// One raster class the osascript probe understands.
#[cfg(target_os = "macos")]
const RASTER_CLASSES: [&str; 3] = ["PNGf", "TIFF", "JPEG"];

/// Probe the macOS pasteboard for a raster image with ONE osascript: try
/// `«class PNGf»` → `«class TIFF»` → `«class JPEG»`, writing the winner's
/// bytes to a temp file (transfer medium — avoids hex-parsing AppleScript
/// output; grok's same shape at d71f6e0). Returns `Ok(None)` when the
/// pasteboard holds no raster ("none").
#[cfg(target_os = "macos")]
fn macos_clipboard_image() -> Result<Option<ProbeImage>, String> {
    // Unique temp files per probe: stale files from a previous class must not
    // mask a "no image" answer.
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    use std::os::unix::fs::DirBuilderExt;
    let dir = std::env::temp_dir().join(format!("dsh-build-clip-{}-{stamp}", std::process::id()));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&dir)
        .map_err(|_| crate::i18n::tr(k::CLIP_IMAGE_READ_FAILED).to_string())?;
    let mut paths = Vec::new();
    for class in RASTER_CLASSES {
        let path = dir.join(format!("{class}.bin"));
        paths.push((class, path));
    }
    let script = build_raster_probe_script(&paths);
    let result = (|| {
        let output = crate::helper_env::helper("osascript")
            .arg("-e")
            .arg(&script)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
            .map_err(|error| tw!(k::CLIP_OSASCRIPT_UNAVAILABLE, "error" => error))?;
        let class = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if !output.status.success() {
            Err(tw!(k::CLIP_OSASCRIPT_EXIT, "code" => output.status))
        } else if class == "none" {
            Ok(None)
        } else {
            match paths.iter().find(|(name, _)| *name == class) {
                Some((name, path)) => match std::fs::read(path) {
                    Ok(bytes) if !bytes.is_empty() => Ok(Some(ProbeImage {
                        media_type: media_type_for_class(name).to_string(),
                        data: bytes,
                    })),
                    _ => Err(crate::i18n::tr(k::CLIP_IMAGE_READ_FAILED).to_string()),
                },
                None => Err(tw!(k::CLIP_UNKNOWN_CLASS, "class" => class)),
            }
        }
    })();
    for (_, path) in &paths {
        let _ = std::fs::remove_file(path);
    }
    let _ = std::fs::remove_dir(dir);
    result
}

/// The AppleScript: nested try blocks per raster class, each writing the
/// clipboard bytes to the class's temp file and returning the class name
/// (`«`/`»` guillemets are required by `osascript -e`; grok same).
#[cfg(target_os = "macos")]
fn build_raster_probe_script(paths: &[(&str, std::path::PathBuf)]) -> String {
    let mut script = String::from("");
    for (class, path) in paths {
        let posix = path
            .to_string_lossy()
            .replace('\\', "\\\\")
            .replace('"', "\\\"");
        script.push_str(&format!(
            "try\n\
             set imgData to the clipboard as \u{00AB}class {class}\u{00BB}\n\
             set filePath to POSIX file \"{posix}\" as text\n\
             set fRef to open for access file filePath with write permission\n\
             set eof of fRef to 0\n\
             write imgData to fRef\n\
             close access fRef\n\
             return \"{class}\"\n\
             on error\n"
        ));
    }
    script.push_str("return \"none\"\n");
    for _ in paths {
        script.push_str("end try\n");
    }
    script
}

/// Map the pasteboard class to a media type. `image/tiff` is a deliberate
/// non-deployment type: the composer preflight rejects it with a visible
/// message (DSH accepts png/jpeg/webp/gif only).
#[cfg(target_os = "macos")]
fn media_type_for_class(class: &str) -> &'static str {
    match class {
        "PNGf" => "image/png",
        "JPEG" | "JPEGAufs" => "image/jpeg",
        "TIFF" => "image/tiff",
        _ => "application/octet-stream",
    }
}

/// Minimal ENCODED-image header probe: intrinsic `(width, height)` for PNG
/// (IHDR), JPEG (SOF markers), GIF (logical screen descriptor) and WebP
/// (VP8X / VP8 lossy / VP8L lossless). No decode — enough for the composer
/// preflight (8 px minimum side, grok semantics); the authoritative
/// validation still happens in DSH admission.
pub fn probe_image_dimensions(data: &[u8]) -> Option<(u32, u32)> {
    if data.len() >= 24 && data.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        let width = u32::from_be_bytes([data[16], data[17], data[18], data[19]]);
        let height = u32::from_be_bytes([data[20], data[21], data[22], data[23]]);
        return Some((width, height));
    }
    if data.len() >= 10 && (data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a")) {
        let width = u16::from_le_bytes([data[6], data[7]]) as u32;
        let height = u16::from_le_bytes([data[8], data[9]]) as u32;
        return Some((width, height));
    }
    if data.len() >= 16 && data.starts_with(b"RIFF") && &data[8..12] == b"WEBP" {
        return probe_webp_dimensions(&data[12..]);
    }
    if data.len() >= 4 && data[0] == 0xFF && data[1] == 0xD8 {
        let mut i = 2usize;
        while i + 9 < data.len() {
            if data[i] != 0xFF {
                i += 1;
                continue;
            }
            let marker = data[i + 1];
            // SOF0-SOF15 minus DHT/JPG/DAC carry the frame dimensions.
            if (0xC0..=0xCF).contains(&marker) && ![0xC4, 0xC8, 0xCC].contains(&marker) {
                let height = u16::from_be_bytes([data[i + 5], data[i + 6]]) as u32;
                let width = u16::from_be_bytes([data[i + 7], data[i + 8]]) as u32;
                return Some((width, height));
            }
            if marker == 0xD8 || (0xD0..=0xD7).contains(&marker) {
                i += 2;
                continue;
            }
            let length = u16::from_be_bytes([data[i + 2], data[i + 3]]) as usize;
            if length < 2 {
                return None;
            }
            i += 2 + length;
        }
        return None;
    }
    None
}

/// WebP header variants: `VP8X` (extended canvas), `VP8 ` (lossy key frame) and
/// `VP8L` (lossless). Every variant is covered so a normal `.webp` screenshot
/// or converter output is not silently treated as an unreadable path.
fn probe_webp_dimensions(chunk: &[u8]) -> Option<(u32, u32)> {
    let kind = chunk.get(..4)?;
    let size = u32::from_le_bytes(chunk.get(4..8)?.try_into().ok()?) as usize;
    let body = chunk.get(8..8usize.saturating_add(size))?;
    let (width, height) = match kind {
        b"VP8X" if body.len() >= 10 => {
            // 24-bit little-endian canvas size minus one, after flags+reserved.
            let width = 1 + u32::from_le_bytes([body[4], body[5], body[6], 0]);
            let height = 1 + u32::from_le_bytes([body[7], body[8], body[9], 0]);
            (width, height)
        }
        b"VP8 " if body.len() >= 10 && body.get(3..6) == Some(&[0x9D, 0x01, 0x2A]) => {
            // Lossy key frame: 3-byte frame tag, start code, 14-bit dimensions.
            let width = u16::from_le_bytes([body[6], body[7]]) as u32 & 0x3FFF;
            let height = u16::from_le_bytes([body[8], body[9]]) as u32 & 0x3FFF;
            (width, height)
        }
        b"VP8L" if body.len() >= 5 && body[0] == 0x2F => {
            // Lossless: signature 0x2f then 14-bit width/height minus one.
            let bits = u32::from_le_bytes([body[1], body[2], body[3], body[4]]);
            let width = 1 + (bits & 0x3FFF);
            let height = 1 + ((bits >> 14) & 0x3FFF);
            (width, height)
        }
        _ => return None,
    };
    (width > 0 && height > 0).then_some((width, height))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1x1 PNG, canonical base64 — the same fixture the seam smoke uses.
    const PNG_1X1: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89,
    ];

    #[test]
    fn png_header_dims_are_read() {
        assert_eq!(probe_image_dimensions(PNG_1X1), Some((1, 1)));
    }

    #[test]
    fn garbage_has_no_dims() {
        assert_eq!(probe_image_dimensions(b"not an image"), None);
        assert_eq!(probe_image_dimensions(&[]), None);
    }

    #[test]
    fn jpeg_sof_marker_dims_are_read() {
        // Minimal JPEG skeleton: SOI + APP0(JFIF) + SOF0 with 32x16.
        let mut data = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, 0x4A, 0x46, 0x49, 0x46];
        // SOF0: marker, length(11), precision(8), height(16), width(32), 3 comps.
        data.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x0B, 0x08, 0x00, 0x10, 0x00, 0x20, 0x03]);
        assert_eq!(probe_image_dimensions(&data), Some((32, 16)));
    }

    #[test]
    fn gif_logical_screen_dims_are_read() {
        for header in [b"GIF87a", b"GIF89a"] {
            let mut data = header.to_vec();
            data.extend_from_slice(&40u16.to_le_bytes());
            data.extend_from_slice(&24u16.to_le_bytes());
            data.extend_from_slice(&[0, 0, 0]);
            assert_eq!(probe_image_dimensions(&data), Some((40, 24)));
        }
    }

    fn webp_chunk(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut data = b"RIFF".to_vec();
        data.extend_from_slice(&0u32.to_le_bytes());
        data.extend_from_slice(b"WEBP");
        data.extend_from_slice(kind);
        data.extend_from_slice(&(body.len() as u32).to_le_bytes());
        data.extend_from_slice(body);
        data
    }

    #[test]
    fn webp_vp8x_canvas_dims_are_read() {
        let mut body = vec![0u8; 10];
        body[4..7].copy_from_slice(&[0x1F, 0x00, 0x00]); // width-1 = 31
        body[7..10].copy_from_slice(&[0x0F, 0x00, 0x00]); // height-1 = 15
        assert_eq!(
            probe_image_dimensions(&webp_chunk(b"VP8X", &body)),
            Some((32, 16))
        );
    }

    #[test]
    fn webp_lossy_key_frame_dims_are_read() {
        let mut body = vec![0u8; 10];
        body[3..6].copy_from_slice(&[0x9D, 0x01, 0x2A]);
        body[6..8].copy_from_slice(&64u16.to_le_bytes());
        body[8..10].copy_from_slice(&48u16.to_le_bytes());
        assert_eq!(
            probe_image_dimensions(&webp_chunk(b"VP8 ", &body)),
            Some((64, 48))
        );
    }

    #[test]
    fn webp_lossless_dims_are_read() {
        // 14-bit width-1 = 99, height-1 = 49 packed after the 0x2f signature.
        let bits = 99u32 | (49u32 << 14);
        let mut body = vec![0x2F];
        body.extend_from_slice(&bits.to_le_bytes());
        assert_eq!(
            probe_image_dimensions(&webp_chunk(b"VP8L", &body)),
            Some((100, 50))
        );
    }

    #[test]
    fn unknown_webp_variant_has_no_dims() {
        assert_eq!(
            probe_image_dimensions(&webp_chunk(b"NOPE", &[0u8; 16])),
            None
        );
    }
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn raster_script_escapes_posix_names() {
    let script = build_raster_probe_script(&[("PNGf", r#"a\b"c"#.into())]);
    assert!(script.contains(r#"POSIX file "a\\b\"c" as text"#));
}
