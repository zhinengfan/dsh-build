//! the ONE tool-title/status derivation.
//!
//! Action vocabulary comes from the presenter's `card`/`kind` (plus real view
//! fields); the object is the real command/path/query/URL. A missing reliable
//! type degrades to “调用 <tool name>” — never to a guessed category from the
//! tool name. The returned title is always safe for ONE physical terminal row:
//! control characters/newlines collapse to spaces and the object is cut with a
//! grapheme-safe ellipsis. The full presenter title stays on the node and in
//! the Viewer.

use ratatui::style::Style;
use ratatui::text::{Line, Span};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::i18n::{k, tr, tw};
use crate::tui::widgets::truncate_prefix;

#[derive(Debug, Clone, Default)]
pub(crate) struct ToolTitle {
    pub(crate) action: Option<String>,
    pub(crate) object: String,
    pub(crate) command: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ToolTone {
    Running,
    Completed,
    Failed,
    Cancelled,
    Warning,
}

#[derive(Debug, Clone)]
pub(crate) struct ToolStatus {
    pub(crate) text: String,
    pub(crate) tone: ToolTone,
}

/// True for Unicode bidi/direction formatting controls (Cf). They are not
/// printable width, but they reorder how the rest of the row is displayed, so
/// a model-produced title/object could spoof the visible order. Legitimate RTL
/// text, ZWJ (U+200D), ZWNJ (U+200C) and combining marks are NOT controls and
/// stay untouched.
fn is_bidi_control(ch: char) -> bool {
    matches!(
        ch,
        '\u{061C}'                     // ARABIC LETTER MARK
            | '\u{200E}' | '\u{200F}'  // LRM / RLM
            | '\u{202A}'..='\u{202E}'  // LRE RLE PDF LRO RLO
            | '\u{2066}'..='\u{2069}' // LRI RLI FSI PDI
    )
}

/// Collapse every control/newline/tab run into one ASCII space and drop bidi
/// direction controls. The result is a single logical line whose quotes, RTL
/// text and emoji clusters are preserved.
pub(crate) fn single_line(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut space = false;
    for ch in text.chars() {
        if is_bidi_control(ch) {
            continue;
        }
        if ch.is_control() || ch.is_whitespace() {
            space = !out.is_empty();
            continue;
        }
        if space {
            out.push(' ');
            space = false;
        }
        out.push(ch);
    }
    out
}

fn field<'a>(view: Option<&'a serde_json::Value>, key: &str) -> Option<&'a str> {
    view.and_then(|view| view.get(key))
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn raw_arg(arguments: Option<&str>, keys: &[&str]) -> Option<String> {
    let raw = arguments?;
    let parsed: serde_json::Value = serde_json::from_str(raw).ok()?;
    for key in keys {
        if let Some(value) = parsed.get(*key).and_then(|value| value.as_str())
            && !value.trim().is_empty()
        {
            return Some(value.to_string());
        }
    }
    None
}

fn presenter_is_tool_name(presenter: &str, fallback_name: &str) -> bool {
    presenter.is_empty() || presenter.trim() == fallback_name
}

fn json_str_path(value: Option<&serde_json::Value>, path: &[&str]) -> Option<String> {
    let mut cur = value?;
    for key in path {
        cur = cur.get(*key)?;
    }
    cur.as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

pub(crate) fn parse_raw_result_json(
    raw_result: Option<&serde_json::Value>,
) -> Option<serde_json::Value> {
    fn parse(text: &str) -> Option<serde_json::Value> {
        let text = text.trim();
        let payload = if text.starts_with("MCP server:") {
            text.split_once('\n')?.1
        } else {
            text
        };
        serde_json::from_str(payload).ok()
    }
    let value = raw_result?;
    match value {
        serde_json::Value::Object(_) => Some(value.clone()),
        serde_json::Value::String(text) => parse(text),
        serde_json::Value::Array(items) => items
            .iter()
            .find_map(|item| item.get("text").and_then(|v| v.as_str()).and_then(parse)),
        _ => None,
    }
}

pub(crate) fn raw_result_plain_text(raw_result: Option<&serde_json::Value>) -> Option<String> {
    let value = raw_result?;
    match value {
        serde_json::Value::String(text) => Some(crate::work_surfaces::output::plain(text)),
        serde_json::Value::Array(items) => {
            let joined: Vec<&str> = items
                .iter()
                .filter_map(|item| item.get("text").and_then(|v| v.as_str()))
                .collect();
            (!joined.is_empty()).then(|| crate::work_surfaces::output::plain(&joined.join("\n")))
        }
        _ => None,
    }
}

pub(crate) fn raw_result_debug_text(raw_result: Option<&serde_json::Value>) -> Option<String> {
    let value = raw_result?;
    match value {
        serde_json::Value::Null => None,
        serde_json::Value::String(text) => {
            (!text.trim().is_empty()).then(|| crate::work_surfaces::output::plain(text))
        }
        serde_json::Value::Array(items) => {
            if items.is_empty() {
                return None;
            }
            let mut parts = Vec::new();
            for item in items {
                if item.is_null() {
                    continue;
                }
                if let Some(obj) = item.as_object()
                    && let Some(text) = obj.get("text").and_then(|v| v.as_str())
                    && obj.keys().all(|k| k == "type" || k == "text")
                {
                    if !text.trim().is_empty() {
                        parts.push(crate::work_surfaces::output::plain(text));
                    }
                    continue;
                }
                if let Ok(serialized) = serde_json::to_string_pretty(item)
                    && !serialized.trim().is_empty()
                {
                    parts.push(serialized);
                }
            }
            (!parts.is_empty()).then(|| parts.join("\n"))
        }
        _ => serde_json::to_string_pretty(value)
            .ok()
            .filter(|s| !s.trim().is_empty()),
    }
}

/// Returns the rendered return text for a tool node based on its actual data
/// sources (`raw_result` / `view`), never treating a protocol-only event
/// envelope (`{name, callId, isError}` with no `view` and no `rawContent`) as a
/// return value. Quick-copy (`node.body`) semantics are untouched.
pub(crate) fn tool_return_text(
    view: Option<&serde_json::Value>,
    raw_result: Option<&serde_json::Value>,
    body: &str,
) -> Option<String> {
    if let Some(raw) = raw_result_debug_text(raw_result) {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    let view = view?;
    let is_diff = view.get("card").and_then(|v| v.as_str()) == Some("diff");
    if is_diff {
        return None;
    }
    let trimmed = body.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// Returns true when the generic card's `presented_document` preview text is
/// already represented by `raw_result` (either equal to the full debug text,
/// or equal to the text block(s) inside a `raw_result` content-block array).
/// Preserves genuinely distinct summaries and any legitimate internal
/// repetition inside `raw_result`.
pub(crate) fn raw_result_covers_preview_text(
    raw_result: Option<&serde_json::Value>,
    preview: &str,
) -> bool {
    let trimmed = preview.trim();
    if trimmed.is_empty() {
        return false;
    }
    let Some(full) = raw_result_debug_text(raw_result) else {
        return false;
    };
    if full.trim() == trimmed {
        return true;
    }
    if let Some(serde_json::Value::Array(items)) = raw_result {
        let mut text_blocks = Vec::new();
        let mut fallback_parts = Vec::new();
        for item in items {
            if let Some(s) = item.as_str() {
                fallback_parts.push(s.to_string());
                let t = s.trim();
                if !t.is_empty() {
                    text_blocks.push(t);
                }
            } else if let Some(obj) = item.as_object() {
                let block_type = obj.get("type").and_then(|v| v.as_str());
                let text = obj.get("text").and_then(|v| v.as_str());
                if block_type == Some("text")
                    && let Some(s) = text
                {
                    fallback_parts.push(s.to_string());
                } else if let Some(t) = block_type {
                    fallback_parts.push(format!("[{t}]"));
                }
                if let Some(s) = text
                    && obj.keys().all(|k| k == "type" || k == "text")
                {
                    let t = s.trim();
                    if !t.is_empty() {
                        text_blocks.push(t);
                    }
                }
            }
        }
        if !text_blocks.is_empty()
            && (text_blocks.join("\n") == trimmed
                || text_blocks.iter().any(|block| *block == trimmed))
        {
            return true;
        }
        if !fallback_parts.is_empty() && fallback_parts.join("\n").trim() == trimmed {
            return true;
        }
    }
    false
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FileChangeKind {
    Add,
    Modify,
    Delete,
}

impl FileChangeKind {
    pub(crate) fn badge(self) -> &'static str {
        match self {
            Self::Add => "A",
            Self::Modify => "M",
            Self::Delete => "D",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FileDiffLine {
    HunkHeader(String),
    Removed(String),
    Added(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FileChangeEntry {
    pub(crate) kind: FileChangeKind,
    pub(crate) canonical_path: String,
    pub(crate) display_path: String,
    pub(crate) added: Option<usize>,
    pub(crate) deleted: Option<usize>,
    pub(crate) diff_lines: Vec<FileDiffLine>,
    pub(crate) conflicted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FileChangeFacts {
    pub(crate) entries: Vec<FileChangeEntry>,
    pub(crate) total_added: Option<usize>,
    pub(crate) total_deleted: Option<usize>,
}

impl FileChangeFacts {
    pub(crate) fn total_counts(&self) -> Option<(usize, usize)> {
        self.total_added.zip(self.total_deleted)
    }

    pub(crate) fn has_conflict(&self) -> bool {
        self.entries.iter().any(|entry| entry.conflicted)
    }

    pub(crate) fn display_paths(&self) -> Vec<String> {
        self.entries
            .iter()
            .map(|entry| entry.display_path.clone())
            .collect()
    }
}

fn is_windows_drive_prefix(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn normalize_lexical_path(raw: &str, cwd: Option<&str>) -> String {
    let trimmed = raw.trim().replace('\\', "/");
    if trimmed.is_empty() {
        return String::new();
    }
    let combined = if trimmed.starts_with('/') || is_windows_drive_prefix(&trimmed) {
        trimmed
    } else if let Some(base) = cwd
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.replace('\\', "/"))
    {
        format!("{}/{}", base.trim_end_matches('/'), trimmed)
    } else {
        trimmed
    };

    let (prefix, rest) = if let Some(stripped) = combined.strip_prefix('/') {
        ("/", stripped)
    } else if is_windows_drive_prefix(&combined) {
        let drive = &combined[..2];
        let after = combined[2..].trim_start_matches('/');
        (drive, after)
    } else {
        ("", combined.as_str())
    };

    let mut stack: Vec<&str> = Vec::new();
    for seg in rest.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if let Some(last) = stack.last()
                    && *last != ".."
                {
                    stack.pop();
                } else if prefix.is_empty() {
                    stack.push("..");
                }
            }
            _ => stack.push(seg),
        }
    }

    if prefix == "/" {
        format!("/{}", stack.join("/"))
    } else if !prefix.is_empty() {
        if stack.is_empty() {
            format!("{prefix}/")
        } else {
            format!("{prefix}/{}", stack.join("/"))
        }
    } else {
        stack.join("/")
    }
}

pub(crate) fn display_path_for(canonical: &str, cwd: Option<&str>) -> String {
    let Some(base) = cwd.map(str::trim).filter(|s| !s.is_empty()) else {
        return canonical.to_string();
    };
    let norm_base = normalize_lexical_path(base, None);
    let norm_base = norm_base.trim_end_matches('/');
    if !norm_base.is_empty()
        && let Some(rel) = canonical.strip_prefix(norm_base)
        && let Some(rel) = rel.strip_prefix('/')
        && !rel.is_empty()
    {
        return rel.to_string();
    }
    canonical.to_string()
}

enum DiffOp<'a> {
    Equal(&'a str),
    Delete(&'a str),
    Insert(&'a str),
}

/// Compute a single ordered edit sequence within the 200,000-cell budget.
/// Returns `None` when `old_mid.len() * new_mid.len()` exceeds `MAX_CELLS` so
/// callers omit unreliable line counts and diff lines instead of falling back
/// to unordered multiset counts or whole-block delete+add.
fn ordered_diff_ops<'a>(old_mid: &[&'a str], new_mid: &[&'a str]) -> Option<Vec<DiffOp<'a>>> {
    const MAX_CELLS: usize = 200_000;
    let m = old_mid.len();
    let n = new_mid.len();
    if m == 0 {
        return Some(new_mid.iter().copied().map(DiffOp::Insert).collect());
    }
    if n == 0 {
        return Some(old_mid.iter().copied().map(DiffOp::Delete).collect());
    }
    if m.saturating_mul(n) > MAX_CELLS {
        return None;
    }
    let cols = n + 1;
    let mut dp = vec![0u32; (m + 1) * cols];
    for i in (0..m).rev() {
        for j in (0..n).rev() {
            dp[i * cols + j] = if old_mid[i] == new_mid[j] {
                dp[(i + 1) * cols + (j + 1)] + 1
            } else {
                dp[(i + 1) * cols + j].max(dp[i * cols + (j + 1)])
            };
        }
    }
    let mut ops = Vec::with_capacity(m + n);
    let (mut i, mut j) = (0usize, 0usize);
    while i < m && j < n {
        if old_mid[i] == new_mid[j] {
            ops.push(DiffOp::Equal(old_mid[i]));
            i += 1;
            j += 1;
        } else if dp[(i + 1) * cols + j] >= dp[i * cols + (j + 1)] {
            ops.push(DiffOp::Delete(old_mid[i]));
            i += 1;
        } else {
            ops.push(DiffOp::Insert(new_mid[j]));
            j += 1;
        }
    }
    while i < m {
        ops.push(DiffOp::Delete(old_mid[i]));
        i += 1;
    }
    while j < n {
        ops.push(DiffOp::Insert(new_mid[j]));
        j += 1;
    }
    Some(ops)
}

fn diff_structured_texts(
    explicit_kind: Option<FileChangeKind>,
    old_text: Option<&str>,
    new_text: Option<&str>,
    emit_hunk_header: bool,
) -> (Option<usize>, Option<usize>, Vec<FileDiffLine>) {
    match (old_text, new_text) {
        (Some(old), Some(new)) => {
            let old_lines: Vec<&str> = old.lines().collect();
            let new_lines: Vec<&str> = new.lines().collect();
            let prefix = old_lines
                .iter()
                .zip(new_lines.iter())
                .take_while(|(a, b)| a == b)
                .count();
            let old_rem = &old_lines[prefix..];
            let new_rem = &new_lines[prefix..];
            let suffix = old_rem
                .iter()
                .rev()
                .zip(new_rem.iter().rev())
                .take_while(|(a, b)| a == b)
                .count();
            let old_mid = &old_rem[..old_rem.len() - suffix];
            let new_mid = &new_rem[..new_rem.len() - suffix];
            if old_mid.is_empty() && new_mid.is_empty() {
                return (Some(0), Some(0), Vec::new());
            }
            let Some(ops) = ordered_diff_ops(old_mid, new_mid) else {
                return (None, None, Vec::new());
            };
            let mut added = 0usize;
            let mut deleted = 0usize;
            let mut diff_lines = Vec::new();
            let mut in_hunk = false;
            for op in ops {
                match op {
                    DiffOp::Equal(_) => {
                        in_hunk = false;
                    }
                    DiffOp::Delete(line) => {
                        if !in_hunk {
                            if emit_hunk_header {
                                diff_lines.push(FileDiffLine::HunkHeader("@@".to_string()));
                            }
                            in_hunk = true;
                        }
                        deleted += 1;
                        diff_lines.push(FileDiffLine::Removed(line.to_string()));
                    }
                    DiffOp::Insert(line) => {
                        if !in_hunk {
                            if emit_hunk_header {
                                diff_lines.push(FileDiffLine::HunkHeader("@@".to_string()));
                            }
                            in_hunk = true;
                        }
                        added += 1;
                        diff_lines.push(FileDiffLine::Added(line.to_string()));
                    }
                }
            }
            (Some(added), Some(deleted), diff_lines)
        }
        (None, Some(new)) if explicit_kind == Some(FileChangeKind::Add) => {
            let lines: Vec<FileDiffLine> = new
                .lines()
                .map(|line| FileDiffLine::Added(line.to_string()))
                .collect();
            (Some(lines.len()), Some(0), lines)
        }
        (Some(old), None) if explicit_kind == Some(FileChangeKind::Delete) => {
            let lines: Vec<FileDiffLine> = old
                .lines()
                .map(|line| FileDiffLine::Removed(line.to_string()))
                .collect();
            (Some(0), Some(lines.len()), lines)
        }
        _ => (None, None, Vec::new()),
    }
}

fn file_cwd<'a>(
    working_dir: Option<&'a str>,
    view: Option<&'a serde_json::Value>,
    result_meta: Option<&'a serde_json::Value>,
) -> Option<&'a str> {
    working_dir
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| field(view, "cwd"))
        .or_else(|| {
            result_meta
                .and_then(|m| m.get("cwd"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
}

fn confirmed_apply_patch_result_entries(
    text: &str,
    cwd: Option<&str>,
) -> Vec<(FileChangeKind, String)> {
    let mut lines = text.lines();
    if lines.next() != Some("Success. Updated the following files:") {
        return Vec::new();
    }
    let mut out = Vec::new();
    for line in lines {
        let trimmed = line.trim();
        let parsed = trimmed
            .strip_prefix("A ")
            .map(|p| (FileChangeKind::Add, p))
            .or_else(|| {
                trimmed
                    .strip_prefix("M ")
                    .map(|p| (FileChangeKind::Modify, p))
            })
            .or_else(|| {
                trimmed
                    .strip_prefix("D ")
                    .map(|p| (FileChangeKind::Delete, p))
            });
        if let Some((kind, path)) = parsed {
            let canonical = normalize_lexical_path(path, cwd);
            if !canonical.is_empty() {
                out.push((kind, canonical));
            }
        } else if !trimmed.is_empty() {
            break;
        }
    }
    out
}

// RC4 records ABORTED after invoking the body, even if the write has already finished.
fn patch_gate_status(code: Option<&str>) -> Option<&'static str> {
    Some(match code? {
        "APPROVAL_REJECTED" | "SANDBOX_ESCALATION_REJECTED" => k::PATCH_REJECTED,
        "APPROVAL_CANCELLED" | "SANDBOX_ESCALATION_CANCELLED" => k::PATCH_CANCELLED,
        "APPROVAL_UNAVAILABLE" | "SANDBOX_ESCALATION_UNAVAILABLE" => k::PATCH_NO_APPROVAL,
        "AUTO_REVIEW_DENIED" => k::PATCH_AUTO_DENIED,
        "AUTO_REVIEW_FAILED" => k::PATCH_AUTO_FAILED,
        "INVALID_ARGS" | "SANDBOX_ESCALATION_INVALID_ARGUMENT" => k::PATCH_INVALID,
        "FS_SANDBOX_DENIED" => k::PATCH_PERMISSION,
        "ABORTED_BEFORE_DISPATCH" => k::PATCH_ABORTED,
        "UNKNOWN_TOOL" | "INVALID_TOOL_COMPOSITION" | "HOST_UNSUPPORTED" | "HOST_UNAVAILABLE" => {
            k::PATCH_SKIPPED
        }
        "PATCH_SYNTAX" | "PATCH_SYMLINK_SOURCE" => k::PATCH_PREFLIGHT,
        _ => return None,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PatchRow {
    Status(&'static str),
    Note(String),
    File {
        status: &'static str,
        action: &'static str,
        path: String,
        counts: Option<(usize, usize)>,
        diff: Vec<FileDiffLine>,
    },
}

fn patch_action(kind: &str) -> &'static str {
    match kind {
        "A" | "add" => k::PATCH_ADD,
        "D" | "delete" => k::PATCH_DELETE,
        "M" | "update" => k::PATCH_UPDATE,
        "move" => k::PATCH_MOVE,
        _ => "?",
    }
}

fn explicit_diff_kinds(diff: &serde_json::Value) -> Vec<FileChangeKind> {
    let mut kinds = Vec::new();
    for key in ["kind", "op", "operation", "changeType", "status", "action"] {
        if let Some(raw) = diff.get(key).and_then(|v| v.as_str()) {
            let parsed = match raw.trim().to_ascii_lowercase().as_str() {
                "a" | "add" | "added" | "create" | "created" | "new" => Some(FileChangeKind::Add),
                "d" | "del" | "delete" | "deleted" | "remove" | "removed" => {
                    Some(FileChangeKind::Delete)
                }
                "m" | "mod" | "modify" | "modified" | "update" | "updated" | "edit" | "edited" => {
                    Some(FileChangeKind::Modify)
                }
                _ => None,
            };
            if let Some(k) = parsed
                && !kinds.contains(&k)
            {
                kinds.push(k);
            }
        }
    }
    kinds
}

type PatchDiffs<'a> = std::collections::HashMap<String, Vec<&'a serde_json::Value>>;

fn patch_diffs<'a>(
    meta: Option<&'a serde_json::Value>,
    view: Option<&'a serde_json::Value>,
    cwd: Option<&str>,
) -> PatchDiffs<'a> {
    let mut result = PatchDiffs::new();
    for source in [view, meta].into_iter().flatten() {
        let mut paths = PatchDiffs::new();
        for diff in source["diffs"].as_array().into_iter().flatten() {
            if let Some(path) = diff["path"].as_str()
                && (diff["oldText"].is_string() || diff["newText"].is_string())
            {
                paths
                    .entry(normalize_lexical_path(path, cwd))
                    .or_default()
                    .push(diff);
            }
        }
        result.extend(paths);
    }
    result
}

fn confirmed_files(
    confirmed: Vec<(FileChangeKind, String)>,
    cwd: Option<&str>,
    diffs: &PatchDiffs,
) -> Vec<FileChangeEntry> {
    let mut counts = std::collections::HashMap::new();
    for (_, path) in &confirmed {
        *counts.entry(path.clone()).or_insert(0) += 1;
    }
    confirmed
        .into_iter()
        .map(|(kind, path)| {
            let unique = counts[&path] == 1;
            confirmed_patch_file(kind, path, cwd, diffs, unique)
        })
        .collect()
}

fn confirmed_patch_file(
    kind: FileChangeKind,
    canonical_path: String,
    cwd: Option<&str>,
    diffs: &PatchDiffs,
    unique: bool,
) -> FileChangeEntry {
    let mut file = FileChangeEntry {
        kind,
        display_path: display_path_for(&canonical_path, cwd),
        canonical_path,
        added: None,
        deleted: None,
        diff_lines: Vec::new(),
        conflicted: false,
    };
    if !unique {
        return file;
    }
    let mut lines = Vec::new();
    let (mut added, mut deleted) = (0, 0);
    let Some(chunks) = diffs.get(&file.canonical_path) else {
        return file;
    };
    for diff in chunks {
        if explicit_diff_kinds(diff).iter().any(|k| *k != kind) {
            return file;
        }
        let old = diff["oldText"].as_str();
        let new = diff["newText"].as_str();
        if (kind == FileChangeKind::Add && old.is_some_and(|s| !s.is_empty()))
            || (kind == FileChangeKind::Delete && new.is_some_and(|s| !s.is_empty()))
        {
            return file;
        }
        let (Some(a), Some(d), chunk) = diff_structured_texts(Some(kind), old, new, true) else {
            return file;
        };
        added += a;
        deleted += d;
        lines.extend(chunk);
    }
    file.added = Some(added);
    file.deleted = Some(deleted);
    file.diff_lines = lines;
    file
}

impl PatchRow {
    fn completed(entry: FileChangeEntry) -> Self {
        Self::File {
            status: k::PATCH_DONE,
            action: patch_action(entry.kind.badge()),
            path: entry.display_path,
            counts: entry.added.zip(entry.deleted),
            diff: entry.diff_lines,
        }
    }

    fn planned(status: &'static str, op: &serde_json::Value, cwd: Option<&str>) -> Option<Self> {
        let action = patch_action(op["kind"].as_str().unwrap_or_default());
        let mut path = display_path_for(op["path"].as_str()?, cwd);
        if action == k::PATCH_MOVE
            && let Some(dest) = op["destination"].as_str()
        {
            path = format!("{path} → {}", display_path_for(dest, cwd));
        }
        Some(Self::File {
            status,
            action,
            path,
            counts: None,
            diff: Vec::new(),
        })
    }

    fn resolve_move(mut self, plan: Option<&[serde_json::Value]>, cwd: Option<&str>) -> Self {
        let Self::File {
            action,
            path,
            counts,
            diff,
            ..
        } = &mut self
        else {
            return self;
        };
        if *action != k::PATCH_UPDATE {
            return self;
        }
        let mut matches = plan.into_iter().flatten().filter(|op| {
            op["destination"]
                .as_str()
                .or_else(|| op["path"].as_str())
                .is_some_and(|p| display_path_for(&normalize_lexical_path(p, cwd), cwd) == *path)
        });
        if let Some(op) = matches.next() {
            if let Some(second) = matches.next() {
                if op["kind"] != "update"
                    || second["kind"] != "update"
                    || matches.any(|other| other["kind"] != "update")
                {
                    *action = "?";
                }
                *counts = None;
                diff.clear();
            } else if op["kind"] == "move"
                && op["destination"].is_string()
                && let Some(source) = op["path"].as_str()
            {
                *action = k::PATCH_MOVE;
                *path = format!("{} → {path}", display_path_for(source, cwd));
            }
        }
        self
    }

    pub(crate) fn plain(&self) -> String {
        match self {
            Self::Status(key) => tr(key).into(),
            Self::Note(note) => note.clone(),
            Self::File {
                status,
                action,
                path,
                counts,
                ..
            } => {
                let suffix = counts
                    .map(|(a, d)| format!("  +{a} -{d}"))
                    .unwrap_or_default();
                format!("{}  {} {path}{suffix}", tr(status), tr(action))
            }
        }
    }
}

pub(crate) fn patch_receipt(
    node: &crate::fullscreen::FullscreenNode,
    view: Option<&serde_json::Value>,
) -> Vec<PatchRow> {
    let plan = view
        .and_then(|v| v["patchPlan"].as_array())
        .map(Vec::as_slice);
    if node.unfinished || !node.settled {
        return vec![PatchRow::Status(k::PATCH_UNKNOWN)];
    }
    let raw = raw_result_plain_text(node.raw_result.as_ref())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| raw_result_plain_text(view?.get("content")))
        .unwrap_or_default();
    let text = raw.trim();
    let cwd = file_cwd(node.working_dir.as_deref(), view, node.result_meta.as_ref());
    let diffs = patch_diffs(node.result_meta.as_ref(), view, cwd);
    let failed = node.failed || node.result_is_error == Some(true);
    let preflight = failed
        && text
            .strip_prefix("Error: ")
            .unwrap_or(text)
            .starts_with("Patch rejected before any change (");
    let gate = patch_gate_status(node.error_code.as_deref());
    if failed
        && !preflight
        && let Some(key) = gate
    {
        let mut rows = Vec::new();
        for operation in plan.into_iter().flatten() {
            rows.extend(PatchRow::planned(key, operation, cwd));
        }
        if rows.is_empty() {
            rows.push(PatchRow::Status(key));
        }
        return rows;
    }
    let stopped = node
        .result_meta
        .as_ref()
        .and_then(|m| m["stopped"].as_bool());
    let partial = text.starts_with("Patch stopped after ");
    if failed && !preflight && !partial && stopped != Some(true) {
        return vec![PatchRow::Status(k::PATCH_FAILED)];
    }
    if preflight || partial {
        let mut rows = vec![PatchRow::Status(if preflight {
            gate.unwrap_or(k::PATCH_PREFLIGHT)
        } else {
            k::PATCH_STOPPED
        })];
        let mut completed = std::collections::HashMap::new();
        for (kind, path) in text.lines().filter_map(|l| l.split_once(' ')) {
            if matches!(kind, "A" | "M" | "D") {
                *completed
                    .entry(normalize_lexical_path(path, cwd))
                    .or_insert(0) += 1;
            }
        }
        let mut refused = std::collections::HashSet::new();
        let mut status = preflight.then_some(k::PATCH_FAILED);
        for line in text.lines() {
            match line {
                "Completed:" => status = Some(k::PATCH_DONE),
                "Failed:" => status = Some(k::PATCH_FAILED),
                "Outcome unknown:" => status = Some(k::PATCH_UNKNOWN),
                "Not executed:" => status = Some(k::PATCH_SKIPPED),
                _ => {
                    let Some(key) = status else {
                        continue;
                    };
                    let (kind, path) = if key == k::PATCH_DONE {
                        let Some((kind @ ("A" | "D" | "M"), path)) = line.split_once(' ') else {
                            continue;
                        };
                        (kind, path)
                    } else if let Some((number, operation)) = line
                        .strip_prefix("- operation ")
                        .and_then(|s| s.split_once(" ("))
                    {
                        if preflight && let Ok(index) = number.parse::<usize>() {
                            refused.insert(index);
                        }
                        let Some((kind, rest)) = operation.split_once(' ') else {
                            continue;
                        };
                        (
                            kind,
                            rest.split_once(", patch line ").map_or_else(
                                || rest.strip_suffix(')').unwrap_or(rest),
                                |(path, _)| path,
                            ),
                        )
                    } else if line.starts_with("  destination ") {
                        if let Some((destination, source)) = line
                            .trim()
                            .strip_prefix("destination ")
                            .and_then(|s| s.strip_suffix(" remains"))
                            .and_then(|s| s.split_once(" was written; source "))
                        {
                            rows.push(PatchRow::Note(tw!(k::PATCH_PARTIAL_MOVE, "destination" => destination, "source" => source)));
                        } else {
                            rows.push(PatchRow::Note(line.trim().into()));
                        }
                        continue;
                    } else {
                        continue;
                    };
                    let row = if key == k::PATCH_DONE {
                        let action = match kind {
                            "A" => FileChangeKind::Add,
                            "D" => FileChangeKind::Delete,
                            _ => FileChangeKind::Modify,
                        };
                        let canonical = normalize_lexical_path(path, cwd);
                        let unique = completed.get(&canonical) == Some(&1);
                        PatchRow::completed(confirmed_patch_file(
                            action, canonical, cwd, &diffs, unique,
                        ))
                    } else {
                        PatchRow::File {
                            status: key,
                            action: patch_action(kind),
                            path: display_path_for(path, cwd),
                            counts: None,
                            diff: Vec::new(),
                        }
                    };
                    rows.push(row.resolve_move(plan, cwd));
                    if let Some((_, reason)) = line
                        .split_once(", patch line ")
                        .and_then(|(_, s)| s.split_once("): "))
                    {
                        rows.push(PatchRow::Note(format!("  {reason}")));
                    }
                }
            }
        }
        if preflight && let Some(plan) = plan {
            for (index, op) in plan.iter().enumerate() {
                if !refused.contains(&(index + 1)) {
                    rows.extend(PatchRow::planned(k::PATCH_SKIPPED, op, cwd));
                }
            }
        }
        return rows;
    }
    if stopped == Some(true) {
        return vec![PatchRow::Status(k::PATCH_STOPPED)];
    }
    if text == "Success. No operations in patch." {
        return vec![PatchRow::Status(k::PATCH_UNCHANGED)];
    }
    let confirmed = confirmed_apply_patch_result_entries(text, cwd);
    if !confirmed.is_empty() {
        return confirmed_files(confirmed, cwd, &diffs)
            .into_iter()
            .map(|entry| PatchRow::completed(entry).resolve_move(plan, cwd))
            .collect();
    }
    vec![PatchRow::Status(if node.result_is_error == Some(false) {
        k::PATCH_SUCCESS
    } else {
        k::PATCH_UNKNOWN
    })]
}

/// Single evidenced file-change facts extractor shared by tool titles,
/// Default/Detailed aggregation, and Detailed/Debug layered diff views.
#[allow(clippy::too_many_arguments)]
pub(crate) fn extract_file_change_facts(
    view: Option<&serde_json::Value>,
    tool_name: &str,
    _raw_arguments: Option<&str>,
    result_meta: Option<&serde_json::Value>,
    raw_result: Option<&serde_json::Value>,
    settled: bool,
    failed: bool,
    result_is_error: Option<bool>,
    working_dir: Option<&str>,
) -> Option<FileChangeFacts> {
    let card = field(view, "card").unwrap_or("generic");
    let is_diff_card = card == "diff";
    let is_apply_patch = tool_name == "apply_patch";
    if !is_diff_card && !is_apply_patch {
        return None;
    }
    if failed || result_is_error == Some(true) {
        return None;
    }
    if result_meta
        .and_then(|m| m.get("stopped"))
        .and_then(|v| v.as_bool())
        == Some(true)
    {
        return None;
    }
    if is_apply_patch && (!settled || result_is_error != Some(false)) {
        return None;
    }

    let eff_cwd = file_cwd(working_dir, view, result_meta);

    let view_diffs = view
        .and_then(|v| v.get("diffs"))
        .and_then(|v| v.as_array())
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let meta_diffs = result_meta
        .and_then(|m| m.get("diffs"))
        .and_then(|v| v.as_array())
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    if is_apply_patch
        && let Some(text) = raw_result_plain_text(raw_result.or_else(|| view?.get("content")))
    {
        let confirmed = confirmed_apply_patch_result_entries(text.trim(), eff_cwd);
        if !confirmed.is_empty() {
            let diffs = patch_diffs(result_meta, view, eff_cwd);
            return file_change_facts(confirmed_files(confirmed, eff_cwd, &diffs));
        }
    }
    if view_diffs.is_empty() && meta_diffs.is_empty() {
        return None;
    }

    #[derive(Default)]
    struct PathEvidence {
        explicit_kinds: Vec<FileChangeKind>,
        complete_texts: Vec<(String, String)>,
        partial_old: Vec<String>,
        partial_new: Vec<String>,
    }

    let mut order: Vec<String> = Vec::new();
    let mut by_path: std::collections::HashMap<String, PathEvidence> =
        std::collections::HashMap::new();

    for diff in view_diffs.iter().chain(meta_diffs.iter()) {
        let Some(raw_path) = diff
            .get("path")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let canonical = normalize_lexical_path(raw_path, eff_cwd);
        if canonical.is_empty() {
            continue;
        }
        if !by_path.contains_key(&canonical) {
            order.push(canonical.clone());
        }
        let ev = by_path.entry(canonical).or_default();
        for k in explicit_diff_kinds(diff) {
            if !ev.explicit_kinds.contains(&k) {
                ev.explicit_kinds.push(k);
            }
        }
        let old_text = diff.get("oldText").and_then(|v| v.as_str());
        let new_text = diff.get("newText").and_then(|v| v.as_str());
        match (old_text, new_text) {
            (Some(o), Some(n)) => {
                let pair = (o.to_string(), n.to_string());
                if !ev.complete_texts.contains(&pair) {
                    ev.complete_texts.push(pair);
                }
            }
            (Some(o), None) => {
                let s = o.to_string();
                if !ev.partial_old.contains(&s) {
                    ev.partial_old.push(s);
                }
            }
            (None, Some(n)) => {
                let s = n.to_string();
                if !ev.partial_new.contains(&s) {
                    ev.partial_new.push(s);
                }
            }
            (None, None) => {}
        }
    }

    let mut entries: Vec<FileChangeEntry> = Vec::with_capacity(order.len());
    for canonical in order {
        let ev = &by_path[&canonical];
        let display_path = display_path_for(&canonical, eff_cwd);

        let all_explicit = &ev.explicit_kinds;
        let explicit_kind = (all_explicit.len() == 1).then(|| all_explicit[0]);
        let kind_conflict = all_explicit.len() > 1;
        let body_conflict = ev.complete_texts.len() > 1
            || ev.partial_old.len() > 1
            || ev.partial_new.len() > 1
            || ev.complete_texts.first().is_some_and(|(o, n)| {
                ev.partial_old.iter().any(|po| po != o) || ev.partial_new.iter().any(|pn| pn != n)
            });
        let any_non_empty_old = ev.complete_texts.iter().any(|(o, _)| !o.is_empty())
            || ev.partial_old.iter().any(|o| !o.is_empty());
        let any_non_empty_new = ev.complete_texts.iter().any(|(_, n)| !n.is_empty())
            || ev.partial_new.iter().any(|n| !n.is_empty());
        let kind_body_conflict = (explicit_kind == Some(FileChangeKind::Add) && any_non_empty_old)
            || (explicit_kind == Some(FileChangeKind::Delete) && any_non_empty_new);
        let conflicted = kind_conflict || body_conflict || kind_body_conflict;

        if conflicted {
            entries.push(FileChangeEntry {
                kind: explicit_kind.unwrap_or(FileChangeKind::Modify),
                canonical_path: canonical,
                display_path,
                added: None,
                deleted: None,
                diff_lines: Vec::new(),
                conflicted: true,
            });
            continue;
        }

        let (old_opt, new_opt) = ev
            .complete_texts
            .first()
            .map(|(o, n)| (Some(o.as_str()), Some(n.as_str())))
            .unwrap_or_else(|| {
                (
                    ev.partial_old.first().map(String::as_str),
                    ev.partial_new.first().map(String::as_str),
                )
            });
        let has_structured = matches!((old_opt, new_opt), (Some(_), Some(_)))
            || (explicit_kind == Some(FileChangeKind::Add) && new_opt.is_some())
            || (explicit_kind == Some(FileChangeKind::Delete) && old_opt.is_some());

        let (added, deleted, diff_lines) = if has_structured {
            diff_structured_texts(explicit_kind, old_opt, new_opt, is_apply_patch)
        } else {
            (None, None, Vec::new())
        };

        entries.push(FileChangeEntry {
            kind: explicit_kind.unwrap_or(FileChangeKind::Modify),
            canonical_path: canonical,
            display_path,
            added,
            deleted,
            diff_lines,
            conflicted: false,
        });
    }

    file_change_facts(entries)
}

fn file_change_facts(entries: Vec<FileChangeEntry>) -> Option<FileChangeFacts> {
    if entries.is_empty() {
        return None;
    }
    let all_known = entries
        .iter()
        .all(|entry| !entry.conflicted && entry.added.is_some() && entry.deleted.is_some());
    let total_added = all_known.then(|| entries.iter().filter_map(|e| e.added).sum());
    let total_deleted = all_known.then(|| entries.iter().filter_map(|e| e.deleted).sum());

    Some(FileChangeFacts {
        entries,
        total_added,
        total_deleted,
    })
}

fn format_unique_targets(paths: Vec<String>) -> Option<String> {
    let mut unique = Vec::new();
    for path in paths {
        if !path.is_empty() && !unique.contains(&path) {
            unique.push(path);
        }
    }
    if unique.is_empty() {
        None
    } else if unique.len() <= 3 {
        Some(unique.join(" · "))
    } else {
        Some(format!("{} …", unique[..3].join(" · ")))
    }
}

/// Derive the compact title from presenter facts only.
pub(crate) fn derive_title(
    view: Option<&serde_json::Value>,
    presenter_title: &str,
    fallback_name: &str,
    raw_arguments: Option<&str>,
) -> ToolTitle {
    derive_title_with_facts(
        view,
        presenter_title,
        fallback_name,
        raw_arguments,
        None,
        None,
        false,
        false,
        None,
        None,
    )
}

/// Derive the compact title from presenter facts plus grounded durable
/// `result_meta` / `raw_result` facts for RC1 generic-card tools.
#[allow(clippy::too_many_arguments)]
pub(crate) fn derive_title_with_facts(
    view: Option<&serde_json::Value>,
    presenter_title: &str,
    fallback_name: &str,
    raw_arguments: Option<&str>,
    result_meta: Option<&serde_json::Value>,
    raw_result: Option<&serde_json::Value>,
    settled: bool,
    failed: bool,
    result_is_error: Option<bool>,
    working_dir: Option<&str>,
) -> ToolTitle {
    let presenter = single_line(presenter_title);
    let fallback = single_line(fallback_name);
    let card = field(view, "card").unwrap_or("generic");
    let kind = field(view, "kind");
    let view_title = field(view, "title").map(single_line);

    let mut title = ToolTitle::default();

    let eff_cwd = file_cwd(working_dir, view, result_meta);
    let shorten_path = |raw: String| -> String {
        let canonical = normalize_lexical_path(&raw, eff_cwd);
        if canonical.is_empty() {
            raw
        } else {
            display_path_for(&canonical, eff_cwd)
        }
    };

    let take = |action: &str, object: Option<String>| ToolTitle {
        action: Some(action.to_string()),
        object: object.unwrap_or_default(),
        command: false,
    };

    if fallback == "apply_patch" && settled && (card == "diff" || failed) {
        return take(tr(k::TOOL_ACTION_PATCH), None);
    }
    match card {
        "terminal" => {
            // The presenter's terminal title IS the real command; prefer it
            // over a readable description so the body/description never
            // duplicates the object shown in the title.
            let command = view_title.as_ref().is_some_and(|t| !t.is_empty());
            let object = view_title
                .filter(|title| !title.is_empty())
                .or_else(|| (!presenter.is_empty()).then_some(presenter.clone()))
                .or_else(|| field(view, "description").map(single_line))
                .unwrap_or_else(|| fallback.clone());
            title = take(tr(k::TOOL_ACTION_RUN), Some(object));
            title.command = command;
        }
        "read" => {
            let object = field(view, "path")
                .map(str::to_string)
                .or_else(|| {
                    view.and_then(|view| view.get("locations"))
                        .and_then(|value| value.as_array())
                        .and_then(|items| items.first())
                        .and_then(|item| item.get("path"))
                        .and_then(|value| value.as_str())
                        .map(str::to_string)
                })
                .or_else(|| raw_arg(raw_arguments, &["file_path", "path"]))
                .map(&shorten_path)
                .or_else(|| {
                    (!presenter_is_tool_name(&presenter, &fallback)).then_some(presenter.clone())
                })
                .unwrap_or_else(|| fallback.clone());
            title = take(tr(k::TOOL_ACTION_READ), Some(object));
        }
        "diff" => {
            let file_changes = extract_file_change_facts(
                view,
                &fallback,
                raw_arguments,
                result_meta,
                raw_result,
                settled,
                failed,
                result_is_error,
                working_dir,
            );
            let object = file_changes
                .and_then(|fc| format_unique_targets(fc.display_paths()))
                .or_else(|| {
                    view.and_then(|view| view.get("diffs"))
                        .and_then(|value| value.as_array())
                        .and_then(|diffs| diffs.first())
                        .and_then(|diff| diff.get("path"))
                        .and_then(|value| value.as_str())
                        .map(str::to_string)
                        .or_else(|| raw_arg(raw_arguments, &["file_path", "path"]))
                        .map(&shorten_path)
                })
                .or_else(|| {
                    (!presenter_is_tool_name(&presenter, &fallback)).then_some(presenter.clone())
                })
                .unwrap_or_else(|| fallback.clone());
            title = take(tr(k::TOOL_ACTION_EDIT), Some(object));
        }
        "search" => {
            let paths = field(view, "shape") == Some("paths");
            let object = raw_arg(raw_arguments, &["pattern", "query"])
                .or_else(|| view_title.filter(|title| !presenter_is_tool_name(title, &fallback)))
                .or_else(|| {
                    (!presenter_is_tool_name(&presenter, &fallback)).then_some(presenter.clone())
                })
                .unwrap_or_else(|| fallback.clone());
            title = take(
                tr(if paths {
                    k::TOOL_ACTION_BROWSE
                } else {
                    k::TOOL_ACTION_SEARCH
                }),
                Some(object),
            );
        }
        "web" => {
            let object = view_title
                .or_else(|| raw_arg(raw_arguments, &["query", "url"]))
                .or_else(|| {
                    (!presenter_is_tool_name(&presenter, &fallback)).then_some(presenter.clone())
                })
                .unwrap_or_else(|| fallback.clone());
            let action = if field(view, "kind") == Some("fetch") {
                tr(k::TOOL_ACTION_OPEN)
            } else {
                tr(k::TOOL_ACTION_SEARCH)
            };
            title = take(action, Some(object));
        }
        _ => match kind {
            Some("read") => {
                let object = field(view, "path")
                    .map(str::to_string)
                    .or_else(|| raw_arg(raw_arguments, &["file_path", "path"]))
                    .map(&shorten_path)
                    .or_else(|| {
                        (!presenter_is_tool_name(&presenter, &fallback))
                            .then_some(presenter.clone())
                    })
                    .unwrap_or_else(|| fallback.clone());
                title = take(tr(k::TOOL_ACTION_READ), Some(object));
            }
            Some("search") => {
                let object = raw_arg(raw_arguments, &["pattern", "query"])
                    .or_else(|| {
                        (!presenter_is_tool_name(&presenter, &fallback))
                            .then_some(presenter.clone())
                    })
                    .unwrap_or_else(|| fallback.clone());
                title = take(tr(k::TOOL_ACTION_SEARCH), Some(object));
            }
            Some("list") => {
                let object = field(view, "path")
                    .map(str::to_string)
                    .or_else(|| raw_arg(raw_arguments, &["path", "pattern"]))
                    .map(&shorten_path)
                    .or_else(|| {
                        (!presenter_is_tool_name(&presenter, &fallback))
                            .then_some(presenter.clone())
                    })
                    .unwrap_or_else(|| fallback.clone());
                title = take(tr(k::TOOL_ACTION_BROWSE), Some(object));
            }
            Some("execute") => {
                let command = view_title.or_else(|| raw_arg(raw_arguments, &["command"]));
                let sourced = command.is_some();
                let object = command
                    .or_else(|| {
                        (!presenter_is_tool_name(&presenter, &fallback))
                            .then_some(presenter.clone())
                    })
                    .unwrap_or_else(|| fallback.clone());
                title = take(tr(k::TOOL_ACTION_RUN), Some(object));
                title.command = sourced;
            }
            _ => {
                let parsed_result = parse_raw_result_json(raw_result);
                let parsed_ref = parsed_result.as_ref();
                let presenter_opt = || {
                    (!presenter_is_tool_name(&presenter, &fallback)).then_some(presenter.clone())
                };
                match fallback.as_str() {
                    "read" | "read_file" => {
                        let object = field(view, "path")
                            .map(str::to_string)
                            .or_else(|| json_str_path(result_meta, &["path"]))
                            .or_else(|| raw_arg(raw_arguments, &["file_path", "path"]))
                            .map(&shorten_path)
                            .or_else(presenter_opt)
                            .unwrap_or_else(|| fallback.clone());
                        title = take(tr(k::TOOL_ACTION_READ), Some(object));
                    }
                    "apply_patch" | "edit" | "edit_file" | "write" | "write_file" => {
                        let file_changes = extract_file_change_facts(
                            view,
                            &fallback,
                            raw_arguments,
                            result_meta,
                            raw_result,
                            settled,
                            failed,
                            result_is_error,
                            working_dir,
                        );
                        let object = file_changes
                            .and_then(|fc| format_unique_targets(fc.display_paths()))
                            .or_else(|| {
                                raw_arg(raw_arguments, &["file_path", "path"]).map(&shorten_path)
                            })
                            .or_else(presenter_opt)
                            .unwrap_or_else(|| fallback.clone());
                        let action = match fallback.as_str() {
                            "apply_patch" => k::TOOL_ACTION_PATCH,
                            "write" | "write_file" => k::TOOL_ACTION_WRITE,
                            _ => k::TOOL_ACTION_EDIT,
                        };
                        title = take(tr(action), Some(object));
                    }
                    "timeline_tree" => {
                        let object = json_str_path(result_meta, &["timeline", "title"])
                            .or_else(|| json_str_path(parsed_ref, &["tree", "title"]))
                            .or_else(|| json_str_path(parsed_ref, &["title"]))
                            .or_else(|| raw_arg(raw_arguments, &["title", "name", "id"]))
                            .or_else(presenter_opt)
                            .unwrap_or_else(|| fallback.clone());
                        title = take(tr(k::TOOL_ACTION_PLAN_CREATE), Some(object));
                    }
                    "timeline_tasks" => {
                        let object = json_str_path(result_meta, &["timeline", "title"])
                            .or_else(|| json_str_path(parsed_ref, &["tree", "title"]))
                            .or_else(|| json_str_path(parsed_ref, &["title"]))
                            .or_else(|| raw_arg(raw_arguments, &["tree_id", "treeId", "id"]))
                            .or_else(presenter_opt)
                            .unwrap_or_else(|| fallback.clone());
                        title = take(tr(k::TOOL_ACTION_TASK_UPDATE), Some(object));
                    }
                    "timeline_read" => {
                        let first_tree_title = parsed_ref
                            .and_then(|v| v.get("trees"))
                            .and_then(|v| v.as_array())
                            .and_then(|arr| arr.first())
                            .and_then(|t| t.get("title"))
                            .and_then(|v| v.as_str())
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string);
                        let object = json_str_path(result_meta, &["timeline", "title"])
                            .or_else(|| json_str_path(parsed_ref, &["tree", "title"]))
                            .or(first_tree_title)
                            .or_else(|| json_str_path(parsed_ref, &["title"]))
                            .or_else(|| raw_arg(raw_arguments, &["tree_id", "treeId", "id"]))
                            .or_else(presenter_opt)
                            .unwrap_or_else(|| fallback.clone());
                        title = take(tr(k::TOOL_ACTION_PLAN_READ), Some(object));
                    }
                    "timeline_pull" => {
                        let object = json_str_path(parsed_ref, &["next", "title"])
                            .or_else(|| json_str_path(parsed_ref, &["task", "title"]))
                            .or_else(|| json_str_path(parsed_ref, &["tree", "title"]))
                            .or_else(|| json_str_path(parsed_ref, &["title"]))
                            .or_else(|| raw_arg(raw_arguments, &["tree_id", "treeId", "id"]))
                            .or_else(presenter_opt)
                            .unwrap_or_else(|| fallback.clone());
                        title = take(tr(k::TOOL_ACTION_TASK_PULL), Some(object));
                    }
                    "list_mcp_resources" => {
                        let object = raw_arg(raw_arguments, &["server", "uri"])
                            .or_else(presenter_opt)
                            .unwrap_or_else(|| fallback.clone());
                        title = take(tr(k::TOOL_ACTION_LIST_RESOURCES), Some(object));
                    }
                    "list_mcp_resource_templates" => {
                        let object = raw_arg(raw_arguments, &["server", "uri"])
                            .or_else(presenter_opt)
                            .unwrap_or_else(|| fallback.clone());
                        title = take(tr(k::TOOL_ACTION_LIST_TEMPLATES), Some(object));
                    }
                    "read_mcp_resource" => {
                        let object = raw_arg(raw_arguments, &["uri", "path"])
                            .or_else(presenter_opt)
                            .unwrap_or_else(|| fallback.clone());
                        title = take(tr(k::TOOL_ACTION_READ_RESOURCE), Some(object));
                    }
                    _ => {
                        // A real presenter title is already action+object vocabulary;
                        // an absent/name-only title gets the honest generic fallback.
                        if !presenter_is_tool_name(&presenter, &fallback) {
                            title.object = presenter;
                        } else {
                            title.action = Some(tr(k::TOOL_ACTION_CALL).to_string());
                            title.object = fallback.clone();
                        }
                    }
                }
            }
        },
    }

    // One common final gate for every title object source (path/location,
    // diff path, search/web query, raw arguments, presenter description). The
    // per-branch values above stay real presenter facts; only the compact
    // one-row title is collapsed/sanitized. Applying `single_line` here is
    // idempotent for branches that already used it, and the raw node/Viewer
    // bytes stay untouched.
    title.object = single_line(&title.object);
    if title.object.is_empty() {
        title.object = fallback;
        title.command = false;
    }
    title
}

fn cancelled(
    view: Option<&serde_json::Value>,
    error_name: Option<&str>,
    error_code: Option<&str>,
) -> bool {
    if view.is_some_and(|view| {
        view.get("aborted")
            .and_then(|value| value.as_bool())
            .unwrap_or(false)
            || view
                .get("cancelled")
                .and_then(|value| value.as_bool())
                .unwrap_or(false)
    }) {
        return true;
    }
    if matches!(
        field(view, "signal"),
        Some("SIGINT" | "SIGTERM" | "SIGHUP" | "SIGQUIT")
    ) {
        return true;
    }
    // Real durable error identity (verbatim name/code), never free text.
    [error_name, error_code]
        .into_iter()
        .flatten()
        .any(|identity| {
            let identity = identity.to_ascii_lowercase();
            identity.contains("abort") || identity.contains("cancel")
        })
}

fn exit_code(view: Option<&serde_json::Value>) -> Option<i64> {
    view.and_then(|view| view.get("exitCode"))
        .and_then(|value| value.as_i64())
}

fn signal(view: Option<&serde_json::Value>) -> Option<String> {
    field(view, "signal").map(str::to_string)
}

pub(crate) fn stopped_status(view: Option<&serde_json::Value>) -> ToolStatus {
    let mut text = format!("■ {}", tr(k::TOOL_STATUS_STOPPED));
    if let Some(signal) = signal(view) {
        text.push_str(" · ");
        text.push_str(&single_line(&signal));
    }
    ToolStatus {
        text,
        tone: ToolTone::Warning,
    }
}

/// Derive one status suffix from the real view facts. Normal completion yields
/// no status (no fixed success footer); running/failure/cancel always do.
pub(crate) fn derive_status(facts: &super::ToolFacts<'_>) -> Option<ToolStatus> {
    let super::ToolFacts {
        view,
        result_meta,
        settled,
        failed,
        unfinished,
        error_name,
        error_code,
        ..
    } = *facts;
    if facts.fallback_name == "apply_patch"
        && failed
        && !unfinished
        && let Some(key) = patch_gate_status(error_code)
    {
        return Some(ToolStatus {
            text: tr(key).into(),
            tone: ToolTone::Warning,
        });
    }
    let exit = exit_code(view);
    let sig = signal(view);
    if failed {
        let (symbol, text, tone) = if unfinished {
            (
                crate::status_symbols::FAILED,
                tr(k::TOOL_STATUS_UNFINISHED).to_string(),
                ToolTone::Failed,
            )
        } else if cancelled(view, error_name, error_code) {
            (
                crate::status_symbols::CANCELLED,
                tr(k::TOOL_STATUS_CANCELLED).to_string(),
                ToolTone::Cancelled,
            )
        } else {
            (
                crate::status_symbols::FAILED,
                tr(k::TOOL_STATUS_FAILED).to_string(),
                ToolTone::Failed,
            )
        };
        let mut parts = vec![format!("{} {text}", crate::status_symbols::glyph(symbol))];
        if let Some(code) = exit.filter(|code| *code != 0) {
            parts.push(tw!(k::TOOL_STATUS_EXIT, "code" => code));
        }
        if let Some(signal) = sig {
            parts.push(tw!(k::TOOL_STATUS_SIGNAL, "signal" => signal));
        }
        if let Some(code) = crate::render::tool::tool_http_failure_code(view) {
            parts.push(format!("HTTP {code}"));
        }
        return Some(ToolStatus {
            text: parts.join(" · "),
            tone,
        });
    }
    if !settled {
        // The caller owns the running marker (a dynamic dot occupies the
        // leading disclosure cell). The suffix stays plain text so the two
        // indicators never read as duplicate animation.
        return Some(ToolStatus {
            text: tr(k::TOOL_STATUS_RUNNING).to_string(),
            tone: ToolTone::Running,
        });
    }
    if let Some(code) = crate::render::tool::tool_http_failure_code(view) {
        return Some(ToolStatus {
            text: format!(
                "{} {} · HTTP {code}",
                crate::status_symbols::glyph(crate::status_symbols::FAILED),
                tr(k::TOOL_STATUS_FAILED)
            ),
            tone: ToolTone::Failed,
        });
    }
    if result_meta
        .and_then(|m| m.get("stopped"))
        .and_then(|v| v.as_bool())
        == Some(true)
    {
        return Some(ToolStatus {
            text: format!(
                "{} {}",
                crate::status_symbols::glyph(crate::status_symbols::WARNING),
                tr(k::TOOL_STATUS_STOPPED)
            ),
            tone: ToolTone::Warning,
        });
    }
    // A successful invoke whose real terminal result carries a non-zero exit
    // or a signal: never hide it behind the success card.
    if let Some(code) = exit.filter(|code| *code != 0) {
        return Some(ToolStatus {
            text: format!(
                "{} {}",
                crate::status_symbols::glyph(crate::status_symbols::WARNING),
                tw!(k::TOOL_STATUS_EXIT, "code" => code)
            ),
            tone: ToolTone::Warning,
        });
    }
    if let Some(signal) = sig {
        return Some(ToolStatus {
            text: format!(
                "{} {}",
                crate::status_symbols::glyph(crate::status_symbols::WARNING),
                tw!(k::TOOL_STATUS_SIGNAL, "signal" => signal)
            ),
            tone: ToolTone::Warning,
        });
    }
    // Ordinary completion omits the redundant "✓ completed" suffix; the
    // leading dot/chevron already communicates settled status quietly.
    None
}

pub(crate) fn status_style(tone: ToolTone) -> Style {
    let palette = crate::theme::palette();
    match tone {
        ToolTone::Running | ToolTone::Warning => Style::default().fg(palette.warning),
        ToolTone::Completed => Style::default().fg(palette.accent_success),
        ToolTone::Failed | ToolTone::Cancelled => crate::theme::anomaly_text_style(),
    }
}

/// Truncate one grapheme stream to `max` display columns, appending `…` when
/// bytes were dropped.
pub(crate) fn fit(text: &str, max: usize) -> String {
    if max == 0 {
        return String::new();
    }
    if UnicodeWidthStr::width(text) <= max {
        return text.to_string();
    }
    if max == 1 {
        return "…".to_string();
    }
    let (kept, _) = truncate_prefix(text, max - 1);
    format!("{kept}…")
}

fn fit_single_path(text: &str, max: usize) -> String {
    if max == 0 {
        return String::new();
    }
    if UnicodeWidthStr::width(text) <= max {
        return text.to_string();
    }
    if max == 1 {
        return "…".to_string();
    }
    let Some(sep_idx) = text.rfind(['/', '\\']) else {
        return fit(text, max);
    };
    let tail = &text[sep_idx..];
    let tail_w = UnicodeWidthStr::width(tail);
    if tail_w + 1 <= max {
        let prefix_budget = max - tail_w - 1;
        if prefix_budget >= 2 {
            let (kept_prefix, _) = truncate_prefix(&text[..sep_idx], prefix_budget);
            if !kept_prefix.is_empty() {
                return format!("{kept_prefix}…{tail}");
            }
        }
        return format!("…{tail}");
    }
    let basename = &text[sep_idx + 1..];
    if !basename.is_empty() && UnicodeWidthStr::width(basename) <= max {
        return basename.to_string();
    }
    let mut rev_clusters: Vec<&str> = Vec::new();
    let mut used = 0usize;
    let budget = max - 1;
    for cluster in text.graphemes(true).rev() {
        let cw = UnicodeWidthStr::width(cluster);
        if used + cw > budget {
            break;
        }
        rev_clusters.push(cluster);
        used += cw;
    }
    rev_clusters.reverse();
    format!("…{}", rev_clusters.concat())
}

/// Structured file-path list truncation to `max` display columns without
/// relying on `/` or ` · ` string heuristics: bare root filenames (`alpha.ts`,
/// `beta.ts`, `gamma.ts`) degrade via `first · +N` identically to nested paths.
pub(crate) fn fit_target_paths(paths: &[String], max: usize) -> String {
    if max == 0 || paths.is_empty() {
        return String::new();
    }
    let cleaned: Vec<String> = paths
        .iter()
        .map(|p| single_line(p))
        .filter(|p| !p.is_empty())
        .collect();
    if cleaned.is_empty() {
        return String::new();
    }
    if cleaned.len() == 1 {
        return fit_single_path(&cleaned[0], max);
    }
    let full = cleaned.join(" · ");
    if UnicodeWidthStr::width(full.as_str()) <= max {
        return full;
    }
    if max == 1 {
        return "…".to_string();
    }
    let sep_total = 3 * (cleaned.len() - 1);
    if max > sep_total {
        let per_part = (max - sep_total) / cleaned.len();
        if per_part >= 8 {
            let shortened: Vec<String> = cleaned
                .iter()
                .map(|part| fit_single_path(part, per_part))
                .collect();
            let joined = shortened.join(" · ");
            if UnicodeWidthStr::width(joined.as_str()) <= max {
                return joined;
            }
        }
    }
    let suffix = format!(" · +{}", cleaned.len() - 1);
    let suffix_w = UnicodeWidthStr::width(suffix.as_str());
    if max > suffix_w + 3 {
        let first = fit_single_path(&cleaned[0], max - suffix_w);
        return format!("{first}{suffix}");
    }
    fit_single_path(&cleaned[0], max)
}

/// Truncate a tool target to `max` display columns. For single file paths
/// containing `/` or `\`, preserve the filename / relative tail via middle
/// ellipsis (`prefix…/tail` or `…/tail`). For multi-path targets joined by
/// ` · `, shorten each path individually or show the first path's tail plus
/// the remaining count (`first · +N`) so narrow viewports never leave bare
/// directory prefixes.
pub(crate) fn fit_target(text: &str, max: usize) -> String {
    if max == 0 {
        return String::new();
    }
    if UnicodeWidthStr::width(text) <= max {
        return text.to_string();
    }
    if max == 1 {
        return "…".to_string();
    }
    if text.contains(" · ") {
        let parts: Vec<&str> = text.split(" · ").collect();
        let has_paths = parts.iter().any(|p| p.contains(['/', '\\']));
        if has_paths && parts.len() >= 2 {
            let owned: Vec<String> = parts.into_iter().map(str::to_string).collect();
            return fit_target_paths(&owned, max);
        }
        return fit(text, max);
    }
    fit_single_path(text, max)
}

/// Shared 3-column aligned row for Detailed single tool entries and Detailed
/// operation group headers: `<prefix><verb>  <target>  <result>[ · <timing>]`.
/// Uses a unified verb-column budget across single and `× N` group rows so
/// wide-screen target and result columns align vertically; at narrow widths
/// (36/44 cols) drops timing first and preserves priority (blocked/anomaly)
/// status and file tails.
#[allow(clippy::too_many_arguments)]
pub(crate) fn aligned_tool_row(
    prefix: Option<Span<'static>>,
    verb: &str,
    target: &str,
    result: Option<&str>,
    timing: Option<&str>,
    result_style: Style,
    priority_result: bool,
    width: usize,
) -> Line<'static> {
    aligned_tool_row_structured(
        prefix,
        verb,
        target,
        None,
        result,
        None,
        timing,
        result_style,
        priority_result,
        None,
        width,
    )
    .line
}

pub(crate) struct RenderedTitle {
    pub(crate) line: Line<'static>,
    pub(crate) object: Option<crate::fullscreen::read::Row>,
}

/// Structured variant of `aligned_tool_row` that accepts explicit file-target
/// paths (`target_paths`) and an optional compact result (`compact_result`,
/// e.g. `"+3 −2"` without redundant file-count prefix when `+N` is shown in
/// the target). Degradation order under tight budgets: drop timing → compress
/// redundant verb padding → prefer compact result when full result squeezes
/// multi-file targets below `first_tail · +N` → preserve filename tail + `+N`
/// and key deltas / priority anomalies.
#[allow(clippy::too_many_arguments)]
pub(crate) fn aligned_tool_row_structured(
    prefix: Option<Span<'static>>,
    verb: &str,
    target: &str,
    target_paths: Option<&[String]>,
    result: Option<&str>,
    compact_result: Option<&str>,
    timing: Option<&str>,
    result_style: Style,
    priority_result: bool,
    batch_columns: Option<(usize, usize)>,
    width: usize,
) -> RenderedTitle {
    let width = width.max(1);
    let prefix_width = super::prefix_display_width(prefix.as_ref());
    let avail = width.saturating_sub(prefix_width).max(1);

    let verb = single_line(verb);
    let target = single_line(target);
    let result_clean = result.map(single_line).filter(|s| !s.is_empty());
    let compact_clean = compact_result.map(single_line).filter(|s| !s.is_empty());
    let timing_clean = timing.map(single_line).filter(|s| !s.is_empty());

    let mut spans = Vec::new();
    if let Some(prefix) = prefix.clone() {
        spans.push(prefix);
    }

    let verb_w = UnicodeWidthStr::width(verb.as_str());
    if verb_w >= avail {
        spans.push(Span::styled(
            fit(&verb, avail),
            crate::theme::tool_verb_style(),
        ));
        return RenderedTitle {
            line: Line::from(spans),
            object: None,
        };
    }

    // Unified display-column budget accounting for `× N` suffixes and spacing.
    let verb_col_w: usize = if avail >= 64 {
        16
    } else if avail >= 52 {
        14
    } else if avail >= 40 {
        10
    } else {
        8
    };
    let target_col_w: usize = if avail >= 96 {
        36
    } else if avail >= 76 {
        32
    } else if avail >= 60 {
        26
    } else if avail >= 48 {
        20
    } else {
        14
    };

    let (verb_col_w, target_col_w) = match batch_columns {
        Some((verb, target)) if avail >= 52 => (verb.min(verb_col_w), target.min(target_col_w)),
        _ => (verb_col_w, target_col_w),
    };
    let active_paths = target_paths.filter(|p| !p.is_empty());
    let structured_multi = active_paths.filter(|p| p.len() >= 2);
    let has_target = !target.is_empty() || active_paths.is_some();
    let mut verb_pad = if has_target || result_clean.is_some() || timing_clean.is_some() {
        let desired = verb_col_w.saturating_sub(verb_w).max(1);
        if verb_w + desired + 1 <= avail {
            desired
        } else {
            1
        }
    } else {
        0
    };
    let mut verb_slot = verb_w + verb_pad;

    let mut min_target = if has_target { 4 } else { 0 };
    let desired_multi = structured_multi.map(|paths| {
        let first_clean = single_line(&paths[0]);
        let first_tail = first_clean
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(&first_clean);
        let suffix = format!(" · +{}", paths.len() - 1);
        UnicodeWidthStr::width(first_tail).min(12) + UnicodeWidthStr::width(suffix.as_str())
    });
    let target_w = if let Some(paths) = active_paths {
        UnicodeWidthStr::width(
            paths
                .iter()
                .map(|p| single_line(p))
                .collect::<Vec<_>>()
                .join(" · ")
                .as_str(),
        )
    } else {
        UnicodeWidthStr::width(target.as_str())
    };
    let combined_with_timing = match (result_clean.as_deref(), timing_clean.as_deref()) {
        (Some(res), Some(t)) => Some(format!("{res} · {t}")),
        (Some(res), None) => Some(res.to_string()),
        (None, Some(t)) => Some(t.to_string()),
        (None, None) => None,
    };

    let fits_slot = |text: &str, v_slot: usize, m_target: usize| -> Option<usize> {
        let slot = UnicodeWidthStr::width(text) + 2;
        (v_slot + m_target + slot <= avail).then_some(slot)
    };
    // Reserve shortest filename + `+N` display width uniformly across all timing
    // states (timing ON, OFF, or ABSENT) before choosing any result candidate.
    let multi_floor = desired_multi.unwrap_or(min_target);
    let allow_timing = timing_clean.is_some() && {
        let full_slot = combined_with_timing
            .as_deref()
            .map(|s| UnicodeWidthStr::width(s) + 2)
            .unwrap_or(0);
        if avail <= 48 {
            verb_slot + target_w.max(multi_floor) + full_slot <= avail
        } else {
            verb_slot + target_w.min(target_col_w).max(multi_floor) + full_slot <= avail
        }
    };

    // Unified degradation order: drop timing first → compress verb padding →
    // prefer compact_result (dropping redundant file count) while preserving
    // `multi_floor` (`first_tail · +N`) → preserve priority warnings/anomalies.
    let (chosen_result, res_slot) = if allow_timing
        && let Some(ref full) = combined_with_timing
        && let Some(slot) = fits_slot(full, verb_slot, multi_floor)
    {
        (Some(full.clone()), slot)
    } else if let Some(ref res) = result_clean {
        if let Some(slot) = fits_slot(res, verb_slot, multi_floor) {
            (Some(res.clone()), slot)
        } else {
            if verb_pad > 1 {
                verb_pad = 1;
                verb_slot = verb_w + verb_pad;
            }
            if let Some(slot) = fits_slot(res, verb_slot, multi_floor) {
                (Some(res.clone()), slot)
            } else if let Some(ref compact) = compact_clean
                && let Some(c_slot) = fits_slot(compact, verb_slot, multi_floor)
            {
                (Some(compact.clone()), c_slot)
            } else if !priority_result {
                if let Some(ref compact) = compact_clean
                    && let Some(c_slot) = fits_slot(compact, verb_slot, min_target)
                {
                    (Some(compact.clone()), c_slot)
                } else if let Some(slot) = fits_slot(res, verb_slot, min_target) {
                    (Some(res.clone()), slot)
                } else {
                    (None, 0)
                }
            } else {
                // Priority status (blocked / failed / warning / conflict):
                // compress target minimum, then keep compact or trailing priority
                // segment so narrow viewports never drop critical warnings.
                if min_target > 3 {
                    min_target = 3;
                }
                if let Some(ref compact) = compact_clean
                    && let Some(c_slot) = fits_slot(compact, verb_slot, min_target)
                {
                    (Some(compact.clone()), c_slot)
                } else if let Some(slot) = fits_slot(res, verb_slot, min_target) {
                    (Some(res.clone()), slot)
                } else if let Some(tail) = res.rsplit(" · ").next()
                    && tail != res.as_str()
                    && let Some(slot) = fits_slot(tail, verb_slot, min_target)
                {
                    (Some(tail.to_string()), slot)
                } else {
                    let max_res = avail.saturating_sub(verb_slot + min_target + 2);
                    if max_res >= 4 {
                        let source = res.rsplit(" · ").next().unwrap_or(res.as_str());
                        let fitted = fit(source, max_res);
                        let slot = UnicodeWidthStr::width(fitted.as_str()) + 2;
                        (Some(fitted), slot)
                    } else {
                        (None, 0)
                    }
                }
            }
        }
    } else if allow_timing
        && let Some(ref t) = timing_clean
        && let Some(slot) = fits_slot(t, verb_slot, multi_floor)
    {
        (Some(t.clone()), slot)
    } else {
        (None, 0)
    };

    spans.push(Span::styled(verb, crate::theme::tool_verb_style()));
    if verb_pad > 0 {
        spans.push(Span::raw(" ".repeat(verb_pad)));
    }

    let max_target_w = avail.saturating_sub(verb_slot + res_slot);
    let target_budget = if res_slot > 0 && avail >= 52 {
        target_col_w.min(max_target_w)
    } else {
        max_target_w
    };
    let mut object = None;
    if has_target && target_budget > 0 {
        let fitted = if let Some(paths) = active_paths {
            fit_target_paths(paths, target_budget)
        } else {
            fit_target(&target, target_budget)
        };
        let fitted_w = UnicodeWidthStr::width(fitted.as_str());
        let start: usize = spans.iter().map(|s| s.content.len()).sum();
        object = Some(crate::fullscreen::read::Row::content(
            start..start + fitted.len(),
        ));
        spans.push(Span::styled(fitted, crate::theme::tool_object_style()));
        if res_slot > 0 {
            let align_w = target_col_w.min(max_target_w);
            let target_pad = align_w.saturating_sub(fitted_w);
            if target_pad > 0 {
                spans.push(Span::raw(" ".repeat(target_pad)));
            }
        }
    } else if res_slot > 0 && target_col_w > 0 {
        let pad = target_col_w.min(max_target_w);
        if pad > 0 {
            spans.push(Span::raw(" ".repeat(pad)));
        }
    }

    if res_slot > 0
        && let Some(res) = chosen_result
    {
        // Keep progress and elapsed time muted. Only the warning itself
        // uses the accent, including in Detailed and Debug.
        let timing_suffix = timing_clean
            .as_deref()
            .filter(|_| allow_timing)
            .and_then(|t| res.strip_suffix(t))
            .and_then(|s| s.strip_suffix(" · "));
        let main = timing_suffix.unwrap_or(&res);
        if priority_result
            && result_style == crate::theme::timeline_warning()
            && let Some((progress, warning)) = main.rsplit_once(" · ")
        {
            spans.push(Span::styled(
                format!("  {progress}"),
                crate::theme::tool_result_style(),
            ));
            spans.push(Span::styled(format!(" · {warning}"), result_style));
        } else {
            spans.push(Span::styled(format!("  {main}"), result_style));
        }
        if timing_suffix.is_some() {
            spans.push(Span::styled(
                res[main.len()..].to_owned(),
                crate::theme::tool_result_style(),
            ));
        }
    }

    let used: usize = spans
        .iter()
        .map(|span| UnicodeWidthStr::width(span.content.as_ref()))
        .sum();
    if used > width {
        let plain = if prefix.is_some() {
            Line::from(spans[1..].to_vec()).to_string()
        } else {
            Line::from(spans).to_string()
        };
        let mut fallback = Vec::new();
        if let Some(prefix) = prefix {
            fallback.push(prefix);
        }
        fallback.push(Span::styled(
            fit(plain.trim_start_matches(' '), avail),
            crate::theme::tool_verb_style(),
        ));
        return RenderedTitle {
            line: Line::from(fallback),
            object: None,
        };
    }
    RenderedTitle {
        line: Line::from(spans),
        object,
    }
}

/// Build the one-row title line. `prefix` (disclosure glyph + space) is
/// caller-owned; its width is excluded from the title budget.
pub(crate) fn title_line(
    title: &ToolTitle,
    status: Option<&ToolStatus>,
    timing: Option<&str>,
    width: usize,
    prefix: Option<Span<'static>>,
) -> RenderedTitle {
    let prefix_width = super::prefix_display_width(prefix.as_ref());
    let avail = width.saturating_sub(prefix_width).max(1);

    let action = title
        .action
        .as_deref()
        .map(single_line)
        .filter(|action| !action.is_empty());
    let action_width = action
        .as_deref()
        .map(|action| UnicodeWidthStr::width(action) + 1)
        .unwrap_or(0);
    let mut status_text = status.map(|status| status.text.clone());
    let mut timing_text = timing.map(str::to_string);

    // Narrow-window degradation: droppable metadata (timing) leaves first;
    // running/failure/cancel text is never dropped before the object.
    let suffix_width = |status: Option<&str>, timing: Option<&str>| {
        let mut width = 0;
        if let Some(status) = status.filter(|text| !text.is_empty()) {
            width += 3 + UnicodeWidthStr::width(status);
        }
        if let Some(timing) = timing.filter(|text| !text.is_empty()) {
            width += 3 + UnicodeWidthStr::width(timing);
        }
        width
    };
    if action_width + suffix_width(status_text.as_deref(), timing_text.as_deref()) + 1 > avail {
        timing_text = None;
    }
    if action_width + suffix_width(status_text.as_deref(), None) + 1 > avail {
        // Keep the status; shrink the action word away only in the extreme.
        if suffix_width(status_text.as_deref(), None) + 1 >= avail {
            status_text = status_text.map(|text| fit(&text, avail.saturating_sub(1)));
        }
    }

    let suffix = suffix_width(status_text.as_deref(), timing_text.as_deref());
    let object_budget = avail
        .saturating_sub(action_width)
        .saturating_sub(suffix)
        .max(1);
    let object = fit_target(&title.object, object_budget);

    let mut spans = Vec::new();
    if let Some(prefix) = prefix.clone() {
        spans.push(prefix);
    }
    if let Some(action) = action
        && !object.is_empty()
    {
        spans.push(Span::styled(
            format!("{action} "),
            crate::theme::tool_verb_style(),
        ));
    } else if let Some(action) = title.action.as_deref().map(single_line) {
        // The object was cut to fit; keep the action visible on its own.
        spans.push(Span::styled(action, crate::theme::tool_verb_style()));
    }
    let start: usize = spans.iter().map(|s| s.content.len()).sum();
    let range = (!object.is_empty())
        .then(|| crate::fullscreen::read::Row::content(start..start + object.len()));
    if !object.is_empty() {
        spans.push(Span::styled(object, crate::theme::tool_object_style()));
    }
    if let Some(status) = status
        && let Some(text) = status_text
        && !text.is_empty()
    {
        spans.push(Span::styled(
            format!(" · {text}"),
            status_style(status.tone),
        ));
    }
    if let Some(timing) = timing_text.filter(|text| !text.is_empty()) {
        spans.push(Span::styled(
            format!(" · {timing}"),
            crate::theme::tool_result_style(),
        ));
    }
    let used: usize = spans
        .iter()
        .map(|span| UnicodeWidthStr::width(span.content.as_ref()))
        .sum();
    if used > avail {
        // Extreme-width honest degradation: never emit a row that the
        // terminal would silently split. Keep the prefix column and one
        // grapheme-safe text row.
        let text_only = if prefix.is_some() {
            Line::from(spans[1..].to_vec()).to_string()
        } else {
            Line::from(spans.clone()).to_string()
        };
        let plain = text_only.trim_start_matches(' ').to_string();
        let mut fallback = Vec::new();
        if let Some(prefix) = prefix {
            fallback.push(prefix);
        }
        fallback.push(Span::styled(
            fit(&plain, avail),
            crate::theme::tool_verb_style(),
        ));
        return RenderedTitle {
            line: Line::from(fallback),
            object: None,
        };
    }
    RenderedTitle {
        line: Line::from(spans),
        object: range,
    }
}
