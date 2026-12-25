//! Orca / Finder 图片路径粘贴：Grok dropped-path 分类器（Grok-first）。
//!
//! Orca 的通用终端在剪贴板只有图片时，把截图写成临时 PNG，再以
//! **bracketed paste** 发送裸绝对路径（`/var/folders/…/orca-paste-*.png`）。
//! 终端转义层送达的是 `Event::Paste(text)`，不是图片二进制，所以这里先按
//! Grok（`xai-grok-pager-render/src/prompt_images.rs` @ `2bdd1d6a`）的规则
//! 识别整段粘贴，再决定哪些 token 成为 `[Image #N]` chip、哪些保留为文本。
//!
//! Grok 语义（逐项照抄，除本节末的 DSH 底座差异）：
//! - **整段 or 全不**：按行/空白切 token；任何一个 token 不是图片、也不是
//!   存在的路径（`file://` 除外）时，整段回退为原文，绝不部分吞掉正文。
//! - **锚点**：裸 `/…`、`~/…`、Windows `X:\`/`X:/`、UNC `\\…`、`file://`；
//!   可带成对引号；POSIX 反斜杠转义还原。相对路径与 `@…` 不拦截。
//! - **混合**：整段全部可解析时，图片成 chip，非图片路径按解码/规范化后的
//!   绝对路径 + 尾随空格插入，顺序保持。
//! - **SSH**：远端会话不做路径分类（`terminal_env::is_ssh_session`）。
//! - **批量撤销**：一次粘贴的所有插入共用一个 undo group。
//!
//! DSH 底座差异（不是自行简化）：
//! - host 只接受 `image/png|jpeg|webp|gif`；BMP/TIFF 在 Grok 可成 chip，
//!   这里降级为路径文本，并给一条“当前附件不支持该格式”的提示。
//! - Grok 对“已识别但 DSH 不能附加”的图片（超数量/超大小/过小）会消费路径；
//!   这里一律**保留对应路径文本**（discrepancy：不丢用户原文），
//!   且一次粘贴最多一条简短原因。
//! - Grok 的 `~` 只是锚点，并不做 home 展开（`token_to_path` 原样返回），
//!   因此 `~/…` 在本机不存在时同样整段回退文本；这里照抄，不自行扩展。
//! - 文件大小上限是 DSH 运行时 `imageLimits.maxImageBytes`；超过上限时只读
//!   文件头做嗅探，不把整个大文件读进内存。

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use super::*;

/// Grok `DROP_CLASSIFIER_MAX_BYTES`：扫描上限 10 MiB（任何现实 drop 之上、
/// 值得逐 token 迭代的日志/代码粘贴之下）。
const DROP_CLASSIFIER_MAX_BYTES: usize = 10 * 1024 * 1024;

/// Grok `IMAGE_EXTENSIONS`：扩展名先筛，实际 MIME/尺寸再验。HEIC/AVIF/SVG
/// 等不在表内，按普通路径文本处理。
const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "bmp", "tiff", "tif"];

/// host `imageLimits.mediaTypes` 对应的扩展名子集（BMP/TIFF 是 Grok 图片但
/// DSH 不能附加）。槽位耗尽时按它决定 Cap 还是 Unsupported，不打开文件。
const HOST_IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "gif", "webp"];

/// 超过字节上限的图片只需要嗅探格式，不读完整文件。
const HEADER_SNIFF_BYTES: u64 = 64 * 1024;

/// 一个 token 的分类结果。
#[derive(Debug)]
pub(crate) enum PastePathEntry {
    /// host 可附加、且字节数在运行时上限内的图片。
    Image(PastePathImage),
    /// 已识别为图片但 DSH 不能附加（格式不受支持 / 超过字节上限）：
    /// 路径保留为文本，并记录一条原因。
    DegradedImage {
        path: PathBuf,
        reason: ImageSkipReason,
    },
    /// 普通文件/目录路径、损坏或空的图片字节、缺失的 `file://` 目标：
    /// 按规范化路径文本插入。
    NonImage { path: PathBuf },
}

/// 可成为 chip 的图片：编码字节与已解析尺寸，供现有 `insert_image_chip`
/// 预检/插入链复用；不新增存储，也不复制附件权威。
#[derive(Debug)]
pub(crate) struct PastePathImage {
    pub media_type: &'static str,
    pub bytes: Vec<u8>,
}

/// 一次粘贴里“图片未能附加”的原因。`SizeUnknown` 不在此列：损坏/不可解析
/// 的图片按 Grok 静默降级为路径文本，不发噪音提示。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ImageSkipReason {
    UnsupportedFormat,
    TooLarge,
    TooSmall,
    Cap,
}

/// 解析整段粘贴；`None` 表示按普通文本插入（用户原文逐字保留）。
///
/// `max_image_bytes` 是运行时 `ImageLimits.max_bytes`：超过它的图片不读完整
/// 字节，直接降级为路径文本 + `TooLarge`。`image_slots` 是当前 composer
/// 还能附加的图片数（`maxImagesPerMessage` 减 live chips）：槽位用完后，
/// 后续图片只按路径元信息判为路径文本，**不再读取文件字节**，避免一次
/// 粘贴多张大图时把超出数量的文件也读满内存。整段 or 全不/混合语义不变。
pub(crate) fn parse_path_paste(
    text: &str,
    max_image_bytes: usize,
    mut image_slots: usize,
) -> Option<Vec<PastePathEntry>> {
    if text.len() >= DROP_CLASSIFIER_MAX_BYTES {
        return None;
    }
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }

    let normalized = normalize_line_endings(trimmed);
    let mut result = Vec::new();
    for line in normalized.split('\n') {
        let tokens = space_split_line(line);
        if tokens.is_empty() {
            // 空行只是分隔符（Grok 同款）。
            continue;
        }
        let resolved: Vec<PastePathEntry> = tokens
            .iter()
            .filter_map(|token| try_read_dropped_path(token, max_image_bytes, &mut image_slots))
            .collect();
        // 任一 token 解析失败 → 整段回退原文，正文不被静默吞掉。
        if resolved.len() < tokens.len() {
            return None;
        }
        result.extend(resolved);
    }
    (!result.is_empty()).then_some(result)
}

/// Grok `normalize_line_endings`：`\r\n` / `\r` → `\n`，无 `\r` 时不分配。
fn normalize_line_endings(text: &str) -> Cow<'_, str> {
    if text.contains('\r') {
        Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        Cow::Borrowed(text)
    }
}

/// Grok `starts_with_path_anchor`：`/`、`~/`、Windows 盘符、UNC。
fn starts_with_path_anchor(s: &str) -> bool {
    let b = s.as_bytes();
    matches!(b.first(), Some(b'/'))
        || b.starts_with(b"~/")
        || (b.len() >= 3
            && b.first().is_some_and(|c| c.is_ascii_alphabetic())
            && b.get(1) == Some(&b':')
            && matches!(b.get(2), Some(b'\\' | b'/')))
        || b.starts_with(b"\\\\")
}

/// Grok `starts_with_drop_anchor`：裸锚点、`file://`，或二者带成对引号。
fn starts_with_drop_anchor(s: &str) -> bool {
    if starts_with_path_anchor(s) || s.starts_with("file://") {
        return true;
    }
    let unquoted = strip_matching_quotes(s);
    !std::ptr::eq(unquoted, s)
        && (starts_with_path_anchor(unquoted) || unquoted.starts_with("file://"))
}

/// Grok `split_space_before_path`：只在“空格后紧跟 drop 锚点”处切分。
fn split_space_before_path(s: &str) -> Vec<&str> {
    let bytes = s.as_bytes();
    let mut parts = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        if bytes.get(i) == Some(&b' ') && s.get(i + 1..).is_some_and(starts_with_drop_anchor) {
            if let Some(part) = s.get(start..i) {
                parts.push(part);
            }
            start = i + 1;
        }
        i += 1;
    }
    if let Some(part) = s.get(start..) {
        parts.push(part);
    }
    parts
}

/// Grok `space_split_line`：整行作为 token，除非每个空格分段都以锚点开头
/// （避免把“正文 + 路径”拆碎后误吞正文）。
fn space_split_line(line: &str) -> Vec<&str> {
    let line = line.trim();
    if line.is_empty() {
        return Vec::new();
    }
    let parts: Vec<&str> = split_space_before_path(line)
        .into_iter()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if parts.len() > 1 && parts.iter().all(|p| starts_with_drop_anchor(p)) {
        parts
    } else {
        vec![line]
    }
}

/// Grok `strip_matching_quotes`：只剥一层成对 ASCII 单/双引号。
fn strip_matching_quotes(s: &str) -> &str {
    let bytes = s.as_bytes();
    if bytes.len() >= 2
        && let (Some(&first), Some(&last)) = (bytes.first(), bytes.last())
        && ((first == b'"' && last == b'"') || (first == b'\'' && last == b'\''))
    {
        let Some(end) = s.len().checked_sub(1) else {
            return s;
        };
        return match s.get(1..end) {
            Some(inner) => inner,
            None => s,
        };
    }
    s
}

/// Grok `looks_like_windows_path`：盘符或 UNC。`shell_unescape` 必须跳过
/// Windows 路径，否则分隔符反斜杠会被当转义符吃掉。
fn looks_like_windows_path(s: &str) -> bool {
    let b = s.as_bytes();
    let drive = b.len() >= 3
        && b.first().is_some_and(|c| c.is_ascii_alphabetic())
        && b.get(1) == Some(&b':')
        && matches!(b.get(2), Some(b'\\' | b'/'));
    drive || b.starts_with(b"\\\\")
}

/// Grok `shell_unescape`：`\X` → `X`（终端粘贴的转义空格/括号）。
fn shell_unescape(s: &str) -> Cow<'_, str> {
    if !s.contains('\\') || looks_like_windows_path(s) {
        return Cow::Borrowed(s);
    }
    let mut result = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some(next) => result.push(next),
                None => result.push(c),
            }
        } else {
            result.push(c);
        }
    }
    Cow::Owned(result)
}

/// Grok `token_to_path`：裸路径（反斜杠反转义）或 `file://`（`url::Url`
/// 解析 + `to_file_path`，与 Grok 同一实现；Windows 盘符/UNC 由 url crate
/// 按平台处理，不在这里手写另一套平台语法）。
fn token_to_path(token: &str) -> Option<PathBuf> {
    let token = token.trim();
    if token.is_empty() {
        return None;
    }
    let unquoted = strip_matching_quotes(token);
    if unquoted.starts_with("file://") {
        let url = url::Url::parse(unquoted).ok()?;
        if url.scheme() != "file" {
            return None;
        }
        return url.to_file_path().ok();
    }
    let unescaped = shell_unescape(unquoted);
    Some(PathBuf::from(unescaped.into_owned()))
}

/// 图片字节的实际 MIME（Grok `mime_from_bytes` 的 DSH 子集）。返回
/// `(media_type, host_supported)`；无法识别的字节 → `None`。
fn sniff_image(bytes: &[u8]) -> Option<(&'static str, bool)> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(("image/png", true))
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        Some(("image/jpeg", true))
    } else if bytes.starts_with(b"GIF8") {
        Some(("image/gif", true))
    } else if bytes.len() >= 12
        && bytes.starts_with(b"RIFF")
        && bytes.get(8..12) == Some(b"WEBP".as_slice())
    {
        Some(("image/webp", true))
    } else if bytes.starts_with(b"II\x2a\x00") || bytes.starts_with(b"MM\x00\x2a") {
        // Grok 可附加 TIFF；host 的 imageLimits.mediaTypes 不含它。
        Some(("image/tiff", false))
    } else if bytes.starts_with(b"BM") {
        Some(("image/bmp", false))
    } else {
        None
    }
}

/// 一个已解析 token 的图片探测结果。
enum ImageProbe {
    Supported(PastePathImage),
    TooSmall,
    TooLarge,
    Unsupported,
    NotImage,
}

/// test-only: counts full-file image reads so a budget test can prove that
/// over-cap images are classified from path metadata without reading bytes.
/// Thread-local so parallel unit tests cannot pollute each other's count.
#[cfg(test)]
thread_local! {
    static FULL_IMAGE_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn reset_full_image_reads() {
    FULL_IMAGE_READS.with(|count| count.set(0));
}

#[cfg(test)]
fn full_image_reads() -> usize {
    FULL_IMAGE_READS.with(std::cell::Cell::get)
}

fn read_all(path: &Path) -> Option<Vec<u8>> {
    #[cfg(test)]
    FULL_IMAGE_READS.with(|count| count.set(count.get() + 1));
    std::fs::read(path).ok()
}

/// Grok `read_image_at_path` 的 DSH 版本：扩展名先筛、普通文件、非空、
/// 实际字节嗅探；host 支持的格式才解析尺寸，<8px 在这里直接降级（与
/// `preflight_image` 同一最小边契约，不再把可见拒绝留到插 chip 时）。
/// 超单图上限时只读头部，不整读。
fn read_image_at_path(path: PathBuf, max_image_bytes: usize) -> ImageProbe {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return ImageProbe::NotImage;
    };
    if !IMAGE_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()) {
        return ImageProbe::NotImage;
    }
    if !path.is_file() {
        return ImageProbe::NotImage;
    }
    let Ok(metadata) = std::fs::metadata(&path) else {
        return ImageProbe::NotImage;
    };
    if metadata.len() == 0 {
        return ImageProbe::NotImage;
    }
    if metadata.len() > max_image_bytes as u64 {
        let Some(header) = read_header(&path, HEADER_SNIFF_BYTES) else {
            return ImageProbe::NotImage;
        };
        return match sniff_image(&header) {
            Some((_, true)) => ImageProbe::TooLarge,
            Some((_, false)) => ImageProbe::Unsupported,
            None => ImageProbe::NotImage,
        };
    }
    let data = match read_all(&path) {
        Some(data) if !data.is_empty() => data,
        _ => return ImageProbe::NotImage,
    };
    match sniff_image(&data) {
        Some((media_type, true)) => match probe_image_dimensions(&data) {
            Some((width, height)) if width >= MIN_IMAGE_SIDE_PX && height >= MIN_IMAGE_SIDE_PX => {
                ImageProbe::Supported(PastePathImage {
                    media_type,
                    bytes: data,
                })
            }
            Some(_) => ImageProbe::TooSmall,
            // 损坏/空/不可预检的图片字节：Grok 静默当普通路径文本，
            // 不发“图坏了”的噪音提示。
            None => ImageProbe::NotImage,
        },
        Some((_, false)) => ImageProbe::Unsupported,
        None => ImageProbe::NotImage,
    }
}

fn read_header(path: &Path, cap: u64) -> Option<Vec<u8>> {
    use std::io::Read as _;
    let file = std::fs::File::open(path).ok()?;
    let mut header = Vec::new();
    file.take(cap).read_to_end(&mut header).ok()?;
    Some(header)
}

/// Extension-only image family, used when the count budget is exhausted: the
/// path is already known to be a file, so a supported-family path must stay
/// text (over cap) and an unsupported-family path keeps its format reason —
/// without opening the file. This is the DSH resource bound: no full read for
/// images that cannot become a chip anyway.
enum ExtensionImage {
    Supported,
    Unsupported,
}

fn image_extension_kind(path: &Path) -> Option<ExtensionImage> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    if HOST_IMAGE_EXTENSIONS.contains(&ext.as_str()) {
        Some(ExtensionImage::Supported)
    } else if IMAGE_EXTENSIONS.contains(&ext.as_str()) {
        Some(ExtensionImage::Unsupported)
    } else {
        None
    }
}

/// Grok `try_read_dropped_path`：裸路径必须有锚点且目标存在；`file://` 是
/// 无歧义 drop URI，即使目标缺失也保留为路径文本。
fn try_read_dropped_path(
    token: &str,
    max_image_bytes: usize,
    image_slots: &mut usize,
) -> Option<PastePathEntry> {
    let trimmed_unquoted = strip_matching_quotes(token.trim());
    let is_file_url = trimmed_unquoted.starts_with("file://");
    let is_bare_anchored = starts_with_path_anchor(trimmed_unquoted);
    if !is_file_url && !is_bare_anchored {
        return None;
    }
    let path = token_to_path(token)?;
    // 空路径与根路径不是合法 drop 目标（`file:///` 在平台上可能解码成二者）。
    if path.as_os_str().is_empty() || path == Path::new("/") {
        return None;
    }
    // NUL/CR/LF 会破坏终端文本粘贴管线（如 `file:///x%00.png`）。
    // TAB 等低控制字节是合法 Unix 文件名字节，放行（TUI 文本渲染可容忍）。
    if path
        .as_os_str()
        .as_encoded_bytes()
        .iter()
        .any(|&b| b == 0 || b == b'\r' || b == b'\n')
    {
        return None;
    }
    // 槽位用完：图片只能保留为路径文本。只查扩展名 + 普通文件，不打开文件；
    // 还不能确定的（缺失裸路径、普通非图片路径）继续走下面的存在性判定。
    if *image_slots == 0
        && path.is_file()
        && let Some(kind) = image_extension_kind(&path)
    {
        return Some(PastePathEntry::DegradedImage {
            path,
            reason: match kind {
                ExtensionImage::Supported => ImageSkipReason::Cap,
                ExtensionImage::Unsupported => ImageSkipReason::UnsupportedFormat,
            },
        });
    }
    match read_image_at_path(path.clone(), max_image_bytes) {
        ImageProbe::Supported(image) => {
            *image_slots -= 1;
            return Some(PastePathEntry::Image(image));
        }
        ImageProbe::TooSmall => {
            return Some(PastePathEntry::DegradedImage {
                path,
                reason: ImageSkipReason::TooSmall,
            });
        }
        ImageProbe::TooLarge => {
            return Some(PastePathEntry::DegradedImage {
                path,
                reason: ImageSkipReason::TooLarge,
            });
        }
        ImageProbe::Unsupported => {
            return Some(PastePathEntry::DegradedImage {
                path,
                reason: ImageSkipReason::UnsupportedFormat,
            });
        }
        ImageProbe::NotImage => {}
    }
    // 裸锚点路径必须存在（文件或目录），否则像 “/tmp is a dir” 这样的正文
    // 会整段回退；`file://` 即使目标缺失也作为路径文本插入。
    if !is_file_url && !path.exists() {
        return None;
    }
    // 规范化成功时用绝对路径（与其他代码路径看到的路径一致）；失败（断链、
    // 权限、网络挂载、缺失文件）保留解码后的原路径。
    let resolved = std::fs::canonicalize(&path).unwrap_or(path);
    Some(PastePathEntry::NonImage { path: resolved })
}

/// 把一段粘贴作为一个原子 undo group 应用到 composer。返回 `true` 表示
/// 已消费（分类成功并按 chip/文本落盘）；`false` 表示调用方继续普通文本
/// 粘贴。SSH / queue 编辑 / `!` shell 模式按现契约不分类。
pub(crate) fn try_apply_path_paste(
    textarea: &mut TextArea,
    model: &mut TimelineModel,
    text: &str,
) -> bool {
    try_apply_path_paste_with(textarea, model, text, crate::terminal_env::is_ssh_session())
}

fn try_apply_path_paste_with(
    textarea: &mut TextArea,
    model: &mut TimelineModel,
    text: &str,
    ssh: bool,
) -> bool {
    if ssh || model.queue_editing().is_some() || model.shell_mode() {
        return false;
    }
    // `maxImagesPerMessage` 减 live chips：分类器用剩余槽位决定是否读取
    // 图片字节；槽位用完后超出的图片直接是路径文本，不再整读文件。
    let remaining_slots = model
        .image_limits
        .max_count
        .saturating_sub(model.image_chips.len());
    let Some(entries) = parse_path_paste(text, model.image_limits.max_bytes, remaining_slots)
    else {
        return false;
    };
    let mut group_open = false;
    let mut skipped: Vec<ImageSkipReason> = Vec::new();
    for entry in entries {
        match entry {
            PastePathEntry::Image(image) => {
                if !group_open {
                    textarea.begin_undo_group();
                    group_open = true;
                }
                // 分类器已按同一最小边/格式/单图字节契约验证并占用槽位；
                // 这里只做无失败的 chip 插入（不再二次预检/读取）。
                insert_image_chip_preflighted(textarea, model, image.media_type, &image.bytes);
            }
            PastePathEntry::DegradedImage { path, reason } => {
                if !group_open {
                    textarea.begin_undo_group();
                    group_open = true;
                }
                skipped.push(reason);
                insert_path_text(textarea, &path);
            }
            PastePathEntry::NonImage { path } => {
                if !group_open {
                    textarea.begin_undo_group();
                    group_open = true;
                }
                insert_path_text(textarea, &path);
            }
        }
    }
    if group_open {
        textarea.end_undo_group();
    }
    model.sync_composer_after_edit(textarea);
    if let Some(notice) = path_paste_notice(&skipped) {
        model.show_toast(&notice, HintOutcome::Warning);
    }
    true
}

/// Grok：非图片路径按解码后的绝对路径 + 一个尾随空格插入；一整批共用一个
/// undo group（writer 在循环外开关）。降级图片路径同样规范化（失败保留原
/// 解码路径）。
fn insert_path_text(textarea: &mut TextArea, path: &Path) {
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    textarea.insert_str(&format!("{} ", resolved.display()));
}

/// 一次粘贴最多一条提示：单项时说明具体原因，多项时给一条汇总。
fn path_paste_notice(reasons: &[ImageSkipReason]) -> Option<String> {
    let first = *reasons.first()?;
    if reasons.len() == 1 {
        return Some(
            match first {
                ImageSkipReason::UnsupportedFormat => tr(k::PASTE_PATH_UNSUPPORTED),
                ImageSkipReason::TooLarge => tr(k::PASTE_PATH_TOO_LARGE),
                ImageSkipReason::TooSmall => tr(k::PASTE_PATH_TOO_SMALL),
                ImageSkipReason::Cap => tr(k::PASTE_PATH_CAP),
            }
            .to_string(),
        );
    }
    Some(tw!(k::PASTE_PATH_NOT_ATTACHED, "n" => reasons.len()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    const CAP: usize = 20 * 1024 * 1024;

    /// Unbounded-slot classification for the pure parser cases; the explicit
    /// budget is exercised by the resource tests below and by `try_apply`.
    fn parse_all(text: &str, max_image_bytes: usize) -> Option<Vec<PastePathEntry>> {
        parse_path_paste(text, max_image_bytes, usize::MAX)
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
                "dsh-paste-path-{}-{}-{}",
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

    #[test]
    fn absolute_png_and_existing_non_image_keep_source_order() {
        let scratch = Scratch::new();
        let image = scratch.write("shot.png", &png(32, 16));
        let text = scratch.write("notes.txt", b"hello");
        let input = format!("{}\n{}", image.display(), text.display());

        let entries = parse_all(&input, CAP).expect("classified");
        assert_eq!(entries.len(), 2);
        match &entries[0] {
            PastePathEntry::Image(img) => {
                assert_eq!(img.media_type, "image/png");
                assert_eq!(probe_image_dimensions(&img.bytes), Some((32, 16)));
                assert_eq!(img.bytes, png(32, 16));
            }
            other => panic!("expected image, got {other:?}"),
        }
        match &entries[1] {
            PastePathEntry::NonImage { path } => {
                assert_eq!(path, &std::fs::canonicalize(&text).unwrap());
            }
            other => panic!("expected non-image, got {other:?}"),
        }
    }

    #[test]
    fn multiple_images_split_on_newlines_and_anchored_spaces() {
        let scratch = Scratch::new();
        let first = scratch.write("a.png", &png(10, 10));
        let second = scratch.write("b.png", &png(11, 11));
        let input = format!("{} {}", first.display(), second.display());
        let entries = parse_all(&input, CAP).expect("classified");
        assert_eq!(
            entries.len(),
            2,
            "space split only before an anchored token"
        );

        let input = format!("{}\n\n{}", first.display(), second.display());
        let entries = parse_all(&input, CAP).expect("classified");
        assert_eq!(entries.len(), 2);
    }

    #[test]
    fn caption_or_missing_bare_path_poisons_the_whole_paste() {
        let scratch = Scratch::new();
        let image = scratch.write("shot.png", &png(32, 16));
        assert!(
            parse_all(&format!("{} 这是说明", image.display()), CAP).is_none(),
            "prose next to a path keeps the full original text"
        );
        assert!(
            parse_all(
                &format!("{}\n/missing/never-there.png", image.display()),
                CAP
            )
            .is_none(),
            "a missing bare path falls back instead of partially attaching"
        );
    }

    #[test]
    fn quoted_and_backslash_escaped_spaces_decode() {
        let scratch = Scratch::new();
        let path = scratch.write("a b.png", &png(12, 12));
        let escaped = path.display().to_string().replace(' ', "\\ ");
        let quoted = format!("\"{}\"", path.display());
        for input in [escaped, quoted] {
            let entries = parse_all(&input, CAP).expect("classified");
            assert!(
                matches!(&entries[0], PastePathEntry::Image(_)),
                "expected image, got {:?}",
                entries[0]
            );
        }
    }

    #[test]
    fn file_url_percent_decodes_and_missing_targets_stay_text() {
        let scratch = Scratch::new();
        let path = scratch.write("shot one.png", &png(16, 16));
        let url = format!("file://{}", path.display().to_string().replace(' ', "%20"));
        let entries = parse_all(&url, CAP).expect("classified");
        assert!(matches!(&entries[0], PastePathEntry::Image(_)));

        let quoted_url = format!("\"{url}\"");
        let entries = parse_all(&quoted_url, CAP).expect("quoted file url");
        assert!(matches!(&entries[0], PastePathEntry::Image(_)));

        let missing = format!("file://{}/gone.png", scratch.root.display());
        let entries = parse_all(&missing, CAP).expect("file url is unambiguous");
        assert!(
            matches!(&entries[0], PastePathEntry::NonImage { path } if path.ends_with("gone.png"))
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_file_urls_follow_the_url_crate_like_grok() {
        // Platform-only documentation parity: `url::Url::to_file_path` owns
        // drive-letter and UNC translation on Windows, exactly as Grok does.
        let drive = token_to_path("file:///C:/sample/demo").expect("drive path");
        assert!(drive.to_string_lossy().starts_with("C:"));
        let unc = token_to_path("file://server/share/x.png").expect("UNC path");
        assert!(unc.to_string_lossy().starts_with(r"\\server"));
    }

    #[cfg(unix)]
    #[test]
    fn unreadable_image_path_stays_text() {
        use std::os::unix::fs::PermissionsExt;
        let scratch = Scratch::new();
        let path = scratch.write("locked.png", &png(32, 16));
        let mut permissions = std::fs::metadata(&path).expect("metadata").permissions();
        permissions.set_mode(0o000);
        std::fs::set_permissions(&path, permissions).expect("chmod 000");

        let entries = parse_all(&path.display().to_string(), CAP).expect("classified");
        assert!(
            matches!(&entries[0], PastePathEntry::NonImage { .. }),
            "an unreadable file is kept as a path, never a chip"
        );

        let mut permissions = std::fs::metadata(&path).expect("metadata").permissions();
        permissions.set_mode(0o600);
        std::fs::set_permissions(&path, permissions).expect("restore permissions");
    }

    #[test]
    fn gif_and_webp_become_images_with_the_real_media_type() {
        let scratch = Scratch::new();
        let gif = scratch.write("a.gif", &gif(40, 24));
        let webp = scratch.write("b.webp", &webp_vp8x(32, 16));
        for (path, media_type) in [(gif, "image/gif"), (webp, "image/webp")] {
            let entries = parse_all(&path.display().to_string(), CAP).expect("classified");
            assert!(
                matches!(&entries[0], PastePathEntry::Image(img) if img.media_type == media_type),
                "{media_type} must be attachable"
            );
        }
    }

    #[test]
    fn degraded_paste_keeps_draft_and_shows_reason_above_clear_notice() {
        let _locale = crate::i18n::LocaleOverride::new(Some(crate::i18n::Locale::En));
        let scratch = Scratch::new();
        let bmp = scratch.write("shot.bmp", b"BM\x00\x00\x00\x00\x00\x00\x00\x00");
        let mut model = TimelineModel::new();
        model.set_transient_notice("Draft cleared");
        let mut editor = TextArea::new();
        editor.set_text("draft ");
        assert!(try_apply_path_paste_with(
            &mut editor,
            &mut model,
            &bmp.display().to_string(),
            false
        ));
        assert!(editor.text().contains("draft"));
        assert!(editor.text().contains("shot.bmp"));
        let (hint, _) = model.toast().unwrap();
        assert!(hint.text.contains("not supported"));
        assert_eq!(hint.outcome, HintOutcome::Warning);
        assert_eq!(model.transient_notice_text(), Some("Draft cleared"));
    }

    #[test]
    fn each_image_limit_reports_the_reason_in_a_result_card() {
        let _locale = crate::i18n::LocaleOverride::new(Some(crate::i18n::Locale::En));
        let scratch = Scratch::new();
        let small = scratch.write("tiny.png", &png(4, 4));
        let mut model = TimelineModel::new();
        let mut editor = TextArea::new();
        assert!(try_apply_path_paste_with(
            &mut editor,
            &mut model,
            &small.display().to_string(),
            false
        ));
        assert_eq!(model.toast().unwrap().0.text, tr(k::PASTE_PATH_TOO_SMALL));
        model.record_toast_clipping(false);
        let shown = model.toast().unwrap().1;
        model.dismiss_toast_after(Some(shown));
        let big = scratch.write("big.png", &png(32, 32));
        model.image_limits.max_bytes = 1;
        assert!(try_apply_path_paste_with(
            &mut editor,
            &mut model,
            &big.display().to_string(),
            false
        ));
        assert_eq!(model.toast().unwrap().0.text, tr(k::PASTE_PATH_TOO_LARGE));
        model.record_toast_clipping(false);
        let shown = model.toast().unwrap().1;
        model.dismiss_toast_after(Some(shown));
        model.image_limits.max_bytes = CAP;
        model.image_limits.max_count = 0;
        assert!(try_apply_path_paste_with(
            &mut editor,
            &mut model,
            &big.display().to_string(),
            false
        ));
        assert_eq!(model.toast().unwrap().0.text, tr(k::PASTE_PATH_CAP));
    }

    #[test]
    fn bmp_is_recognized_but_degrades_with_unsupported_reason() {
        let scratch = Scratch::new();
        let bmp = scratch.write("shot.bmp", b"BM\x00\x00\x00\x00\x00\x00\x00\x00");
        let entries = parse_all(&bmp.display().to_string(), CAP).expect("classified");
        assert!(matches!(
            &entries[0],
            PastePathEntry::DegradedImage {
                reason: ImageSkipReason::UnsupportedFormat,
                ..
            }
        ));
    }

    #[test]
    fn corrupt_or_empty_png_is_a_quiet_non_image() {
        let scratch = Scratch::new();
        let corrupt = scratch.write("broken.png", b"not really a png");
        let empty = scratch.write("empty.png", b"");
        for path in [corrupt, empty] {
            let entries = parse_all(&path.display().to_string(), CAP).expect("classified");
            assert!(
                matches!(&entries[0], PastePathEntry::NonImage { .. }),
                "corrupt bytes stay a path, no chip"
            );
        }
    }

    #[test]
    fn oversized_supported_image_degrades_without_reading_the_whole_file() {
        let scratch = Scratch::new();
        let mut huge = png(32, 16);
        huge.resize(4096, 0);
        let path = scratch.write("huge.png", &huge);
        let entries = parse_all(&path.display().to_string(), 1024).expect("classified");
        assert!(matches!(
            &entries[0],
            PastePathEntry::DegradedImage {
                reason: ImageSkipReason::TooLarge,
                ..
            }
        ));
    }

    #[test]
    fn over_cap_images_become_path_text_without_full_reads() {
        let scratch = Scratch::new();
        let mut first = png(32, 16);
        first.resize(200_000, 0);
        let mut second = png(33, 17);
        second.resize(200_000, 0);
        let a = scratch.write("a.png", &first);
        let b = scratch.write("b.png", &second);
        let input = format!("{} {}", a.display(), b.display());

        // No slot left: both are classified from extension/metadata only, so
        // no file bytes are read even though both files are valid and under
        // the single-image byte cap.
        reset_full_image_reads();
        let entries = parse_path_paste(&input, CAP, 0).expect("classified");
        assert!(matches!(
            &entries[0],
            PastePathEntry::DegradedImage {
                reason: ImageSkipReason::Cap,
                ..
            }
        ));
        assert!(matches!(
            &entries[1],
            PastePathEntry::DegradedImage {
                reason: ImageSkipReason::Cap,
                ..
            }
        ));
        assert_eq!(
            full_image_reads(),
            0,
            "over-cap images must not be read into memory"
        );

        // One slot: exactly the first image is read; the second stays text.
        reset_full_image_reads();
        let entries = parse_path_paste(&input, CAP, 1).expect("classified");
        assert!(matches!(&entries[0], PastePathEntry::Image(_)));
        assert!(matches!(
            &entries[1],
            PastePathEntry::DegradedImage {
                reason: ImageSkipReason::Cap,
                ..
            }
        ));
        assert_eq!(
            full_image_reads(),
            1,
            "only the attachable image is read in full"
        );

        // Non-image text paths are never opened either.
        let notes = scratch.write("notes.txt", b"hello");
        reset_full_image_reads();
        let entries = parse_path_paste(&notes.display().to_string(), CAP, 0).expect("classified");
        assert!(matches!(&entries[0], PastePathEntry::NonImage { .. }));
        assert_eq!(full_image_reads(), 0);
    }

    #[test]
    fn root_and_empty_file_urls_are_rejected() {
        assert!(parse_all("/", CAP).is_none());
        assert!(parse_all("file://", CAP).is_none());
        assert!(parse_all("file:///", CAP).is_none());
        assert!(parse_all("file:///x%00.png", CAP).is_none());
    }

    #[test]
    fn tilde_is_an_anchor_but_not_expanded_like_grok() {
        // Grok's `token_to_path` returns PathBuf("~/…") verbatim; the existing
        // gate then requires it to exist, so a tilde paste falls back to text.
        let input = "~/dsh-paste-path-never-exists/shot.png";
        assert!(parse_all(input, CAP).is_none());
    }

    #[test]
    fn relative_and_at_prefixed_paths_are_plain_text() {
        assert!(parse_all("shot.png", CAP).is_none());
        assert!(parse_all("@shot.png", CAP).is_none());
        assert!(parse_all("see @shot.png", CAP).is_none());
    }

    #[test]
    fn ssh_and_shell_mode_skip_classification() {
        let scratch = Scratch::new();
        let image = scratch.write("shot.png", &png(32, 16));
        let input = image.display().to_string();

        let mut model = TimelineModel::new();
        let mut textarea = TextArea::new();
        assert!(!try_apply_path_paste_with(
            &mut textarea,
            &mut model,
            &input,
            true
        ));
        assert!(textarea.text().is_empty(), "SSH falls back to plain text");

        let mut model = TimelineModel::new();
        model.shell_mode = true;
        let mut textarea = TextArea::new();
        assert!(!try_apply_path_paste_with(
            &mut textarea,
            &mut model,
            &input,
            false
        ));
        assert!(textarea.text().is_empty(), "shell mode stays text");

        let mut model = TimelineModel::new();
        model.queue_editing = Some(QueueEditState {
            id: "q1".into(),
            original: "queued".into(),
            last_synced: "queued".into(),
            last_seq: 0,
            unavailable_frames: 0,
        });
        let mut textarea = TextArea::new();
        assert!(!try_apply_path_paste_with(
            &mut textarea,
            &mut model,
            &input,
            false
        ));
        assert!(textarea.text().is_empty(), "queue editing stays text");
    }
}
