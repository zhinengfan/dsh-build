//! Simplified full-text reader: one prepared document, one width-local layout.
//!
//! The reader replaces the old Block Viewer state/projection. It is still a
//! *view* of presentation DTOs only: it never writes the Session Log, never
//! keeps a second message authority, and every copy payload is exact source
//! bytes supplied by the fold/presenter — never reconstructed from wrapped
//! rendered cells.
//!
//! Semantics, in one place:
//! - blocks are semantic content units (markdown paragraphs/code blocks,
//!   plain-text paragraphs, DTO-provided detail/observer sections);
//! - `Up`/`Down` move block selection. Accepting or stepping a search
//!   selects the hit block. Page and wheel scrolling leave selection alone;
//! - `y` copies the selected block, `Y` copies the opened document source;
//! - `/` search is a literal query (smart-case), `n`/`N` step occurrences;
//! - close drops all reader-local state.
//!
//! for the source boundary examples.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::ops::Range;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use pulldown_cmark::{Event, Tag};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use regex_automata::meta::Regex;
use regex_syntax::escape;
use unicode_segmentation::UnicodeSegmentation;
use xai_grok_markdown::MarkdownBuffers;
use xai_grok_markdown_core::offset_events;

use super::read::Row;
use super::{ExecutionSection, FullscreenNode, FullscreenNodeKind};
use crate::i18n::{Locale, k, tr, tw};
use crate::list_input::QueryEditor;
use crate::render::tool::{
    ToolDetailFacts, ToolDetailSection, ToolDetailTone, aux_style, body_style, detail_sections,
    detail_value_style,
};
use crate::selection;
use crate::tui::selection::{Break, Fragment, Layout, Origin, PartKey, TextPoint};
use crate::tui::sheet_controller::{DocDialogAction, DocDialogController};

const TAG_PARAGRAPH: u64 = 0x1001;
const TAG_CODE: u64 = 0x1002;
const TAG_DETAIL: u64 = 0x1003;
const TAG_OBSERVER: u64 = 0x1004;
const TAG_TABLE: u64 = 0x1005;

/// A width-independent block of readable content.
#[derive(Debug, Clone)]
struct ReaderBlock {
    id: u64,
    lines: Vec<ReaderLine>,
    /// Source payload copied by `y` (code blocks use the parser's clean body;
    /// UI labels/banners never enter it).
    copy: String,
    fenced: Option<Range<usize>>,
}

#[derive(Debug, Clone)]
struct ReaderLine {
    line: Line<'static>,
    text: String,
    heading: bool,
    code: bool,
    blank_before: bool,
    original: Option<usize>,
    content: Option<Range<usize>>,
    diff_gap: bool,
}

impl ReaderLine {
    fn new(line: Line<'static>) -> Self {
        let text = line_text(&line);
        Self {
            content: Some(0..text.len()),
            diff_gap: false,
            line,
            text,
            heading: false,
            code: false,
            blank_before: false,
            original: None,
        }
    }

    fn mapped(line: Line<'static>, read: Option<Row>) -> Self {
        let mut line = Self::new(line);
        line.diff_gap = read.as_ref().is_some_and(|r| r.diff_gap);
        line.content = read.map(|r| r.bytes);
        line
    }

    fn plain(text: impl Into<String>, style: Style) -> Self {
        Self::new(Line::from(Span::styled(text.into(), style)))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ReaderTextKind {
    MissingImage,
    Markdown,
    Literal,
    Plain,
}

#[derive(Debug, Clone)]
struct SummaryHeader {
    clock: String,
    price_tokens: Option<u64>,
}

/// Everything the reader needs from a presentation node or detached text.
#[derive(Debug, Clone)]
pub(crate) struct ReaderSource {
    message: Option<u32>,
    summary: Option<SummaryHeader>,
    pub(crate) title: String,
    pub(crate) primary: String,
    pub(crate) full_copy: String,
    pub(crate) kind: ReaderTextKind,
    pub(crate) thinking: bool,
    pub(crate) details: Vec<ToolDetailSection>,
    pub(crate) observers: Vec<ExecutionSection>,
    /// Presenter-owned tool body rows (already stripped of tool-name logic by
    /// `body_rows`): rendered logical line + exact copy source.
    tool_rows: Option<Vec<(ReaderLine, String)>>,
    pub(crate) meta: Vec<String>,
    pub(crate) detached: bool,
    pub(crate) node_id: u64,
    pub(crate) source_id: u64,
    pub(crate) source_version: u64,
    pub(crate) group_header: bool,
}

impl ReaderSource {
    pub(crate) fn detached(title: impl Into<String>, body: impl Into<String>) -> Self {
        let body = body.into();
        Self {
            message: None,
            summary: None,
            title: title.into(),
            primary: body.clone(),
            full_copy: body,
            kind: ReaderTextKind::Literal,
            thinking: false,
            details: Vec::new(),
            observers: Vec::new(),
            tool_rows: None,
            meta: Vec::new(),
            detached: true,
            node_id: u64::MAX,
            source_id: u64::MAX,
            source_version: 0,
            group_header: false,
        }
    }
}

/// Build the reader source for one attached presentation node.
pub(crate) fn reader_source_for_node(
    node: &FullscreenNode,
    title: &str,
    source_version: u64,
    tz_offset_minutes: i64,
    show_tool_timing: bool,
    group_header: bool,
) -> ReaderSource {
    let kind = if group_header {
        ReaderTextKind::Plain
    } else {
        match node.kind {
            FullscreenNodeKind::Error if super::missing_image(node.error_code.as_deref()) => {
                ReaderTextKind::MissingImage
            }
            FullscreenNodeKind::User => ReaderTextKind::Literal,
            FullscreenNodeKind::Assistant
            | FullscreenNodeKind::Thinking
            | FullscreenNodeKind::Message => ReaderTextKind::Markdown,
            _ => ReaderTextKind::Plain,
        }
    };
    let is_tool = !group_header && node.kind == FullscreenNodeKind::Tool;
    let raw_arguments = node.raw_arguments.clone().or_else(|| {
        node.view
            .as_ref()
            .and_then(|view| view.get("rawInput"))
            .map(|value| match value {
                serde_json::Value::String(text) => text.clone(),
                other => serde_json::to_string_pretty(other)
                    .unwrap_or_else(|_| "<unserializable>".to_string()),
            })
    });
    let raw_arguments_ref = raw_arguments.as_deref();
    let body_facts = is_tool
        .then(|| {
            let view = node.view.as_ref()?;
            Some(crate::tui::ToolFacts {
                view: Some(view),
                fallback_name: &node.title,
                presenter_title: &node.title,
                body: "",
                settled: node.settled,
                failed: node.failed,
                unfinished: node.unfinished,
                reason: node.failure_reason.as_deref(),
                promoted_job: node.promoted_job.as_deref(),
                execution_rows: &node.execution_rows,
                raw_arguments: raw_arguments_ref,
                result_meta: node.result_meta.as_ref(),
                raw_result: node.raw_result.as_ref(),
                result_is_error: node.result_is_error,
                working_dir: node.working_dir.as_deref(),
                error_name: node.error_name.as_deref(),
                error_code: node.error_code.as_deref(),
                started_at: node.tool_started_at,
                finished_at: node.tool_finished_at,
                show_timing: show_tool_timing,
            })
        })
        .flatten();
    let detail_facts = is_tool
        .then(|| {
            let view = node.view.as_ref()?;
            Some(ToolDetailFacts {
                view: Some(view),
                raw_arguments: raw_arguments_ref,
                raw_result: node.raw_result.as_ref(),
                result_meta: node.result_meta.as_ref(),
                failure_reason: node.failure_reason.as_deref(),
                error_name: node.error_name.as_deref(),
                error_code: node.error_code.as_deref(),
                is_error: node.result_is_error,
                started_at: node.tool_started_at,
                finished_at: node.tool_finished_at,
                promoted_job: node.promoted_job.as_deref(),
            })
        })
        .flatten();
    let observers = if !group_header {
        node.execution_sections.clone()
    } else {
        Vec::new()
    };
    let no_canonical = node
        .execution
        .as_deref()
        .is_some_and(|track| !track.canonical_ready);
    // A no-canonical execution has no independent presenter body: its node
    // body (and the tool rows derived from it) is a display preview of the
    // retained observer sections. Those sections own the source, so the
    // preview never becomes a second reader/copy part. Canonical bodies and
    // observer sections remain separate sources even when their bytes match.
    let observer_owns_preview = no_canonical
        && !observers.is_empty()
        && matches!(
            node.kind,
            FullscreenNodeKind::Tool | FullscreenNodeKind::Shell | FullscreenNodeKind::JobOutput
        );
    let receipt = !node.patch_rows.is_empty() && node.has_patch_context();
    let mut tool_rows = if is_tool && receipt {
        let mut rows = Vec::new();
        for row in &node.patch_rows {
            let text = row.plain();
            use crate::render::tool::PatchRow;
            let read = match row {
                PatchRow::Status(_) => None,
                PatchRow::Note(_) => Some(Row::content(0..text.len())),
                PatchRow::File {
                    status,
                    action,
                    path,
                    ..
                } => {
                    let start = tr(status).len() + tr(action).len() + 3;
                    Some(Row::content(start..start + path.len()))
                }
            };
            rows.push((
                ReaderLine::mapped(Line::styled(text.clone(), body_style()), read),
                text,
            ));
            rows.extend(row.diff_lines().map(|(line, spaced)| {
                let text = line.to_string();
                let mut line = ReaderLine::new(line);
                line.diff_gap = spaced;
                (line, text)
            }));
        }
        Some(rows)
    } else if observer_owns_preview {
        None
    } else {
        body_facts.as_ref().map(|facts| {
            crate::render::tool::expanded_logical_rows(facts, 200)
                .into_iter()
                .map(|row| {
                    let mut copy = row
                        .copy
                        .unwrap_or_else(|| strip_reader_indent(&line_text(&row.line)));
                    if copy.ends_with('\n') {
                        copy.pop();
                    }
                    (ReaderLine::mapped(row.line, row.read), copy)
                })
                .collect::<Vec<_>>()
        })
    };
    if tool_rows.as_ref().is_some_and(Vec::is_empty) {
        // A pending tool call has no result body. Keep its real action/title
        // identity visible (the same card producer the inline surface uses),
        // then any presenter text fallback. Never fall back to the raw DTO
        // envelope: that is not user content.
        let rows = tool_rows.as_mut().expect("tool rows initialized");
        if let Some(facts) = body_facts.as_ref() {
            let card = crate::render::tool::tool_card(
                facts,
                200,
                crate::render::tool::ToolDisplay::Collapsed,
                crate::render::tool::ToolTarget::Fullscreen,
                None,
            );
            // A visible command can be selected. Whole-document copy uses the raw arguments.
            rows.push((
                ReaderLine::mapped(card.title, card.read.title()),
                String::new(),
            ));
        }
        if let Some(document) = node
            .view
            .as_ref()
            .and_then(crate::render::tool::presented_document)
        {
            for (line, _) in crate::render::tool::split_source_lines(&document) {
                rows.push((
                    ReaderLine::mapped(
                        Line::from(Span::styled(format!("  {line}"), body_style())),
                        Some(Row::content(2..2 + line.len())),
                    ),
                    line,
                ));
            }
        }
    }
    let tool_delimiter = if node.body.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let body_ends_with_newline = node.body.ends_with('\n');
    if let Some(rows) = tool_rows.as_mut() {
        let last = rows.len().saturating_sub(1);
        for (index, (_, copy)) in rows.iter_mut().enumerate() {
            if !copy.ends_with('\n') {
                if index < last || body_ends_with_newline {
                    copy.push_str(tool_delimiter);
                }
            }
        }
    }
    let details = if let Some(facts) = detail_facts.as_ref() {
        detail_sections(facts, tz_offset_minutes, show_tool_timing)
    } else {
        Vec::new()
    };
    // Retained observer sections are always readable blocks. When they own the
    // no-canonical preview, the primary document carries at most the Shell
    // block's independent lifecycle body, so sections are shown once with
    // their raw copy bytes instead of duplicating the preview.
    let tool_copy = tool_rows.as_ref().map(|rows| {
        rows.iter()
            .map(|(_, copy)| copy.as_str())
            .collect::<String>()
    });
    let primary = if group_header || matches!(node.summary, super::SummaryDocument::Missing) {
        String::new()
    } else if let super::SummaryDocument::Text(text) = &node.summary {
        text.clone()
    } else if observer_owns_preview {
        // A tool/job preview is the observer body, not a second source. A
        // Shell block's base body is its independent lifecycle record, so it
        // stays beside the observed sections.
        if node.kind == FullscreenNodeKind::Shell {
            node.execution
                .as_deref()
                .and_then(|track| track.base_body.clone())
                .unwrap_or_default()
        } else {
            String::new()
        }
    } else {
        node.body.clone()
    };
    // Y is the opened document's source: the primary body plus every
    // DTO-provided detail/observer section, in reading order. Each part keeps
    // its own bytes; sections are joined with one explicit blank line. This is
    // a composite export, not a claim that the bytes are one original stream.
    // For ordinary Markdown/detached text there are no extra sections, so the
    // result remains the exact original document bytes.
    let card = node
        .view
        .as_ref()
        .and_then(|view| view.get("card"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("generic");
    // Terminal/generic/web bodies are the presenter's exact text document, so
    // take the source bytes instead of re-joining logical rows with a global
    // EOL guess. Read/diff/search rows carry stable source prefixes and keep
    // their row payloads.
    let tool_has_source = tool_rows
        .as_ref()
        .is_some_and(|rows| rows.iter().any(|(_, copy)| !copy.trim().is_empty()));
    let exact_tool_body = !receipt
        && node.kind == FullscreenNodeKind::Tool
        && !no_canonical
        && matches!(card, "terminal" | "generic" | "web")
        && !node.body.is_empty()
        && tool_has_source;
    let primary_part = if exact_tool_body {
        node.body.clone()
    } else if observer_owns_preview {
        // The observer sections are the source part; keep only the genuine
        // execution base body (if any) beside them.
        primary.clone()
    } else if tool_has_source {
        tool_copy.clone().unwrap_or_default()
    } else if node.kind == FullscreenNodeKind::Tool {
        // A pending/zero-body tool has no source-backed primary document; its
        // raw arguments/details still travel in the detail sections.
        String::new()
    } else {
        primary.clone()
    };
    let full_copy = compose_full_copy(&primary_part, &details, &observers);
    let mut meta = Vec::new();
    if node.shadowed {
        meta.push(tr(k::FS_SHADOWED_BADGE).to_string());
    }
    if let Some(ts) = node
        .time
        .and_then(|time| crate::tui::format_ts_full(Some(time), tz_offset_minutes))
    {
        meta.push(ts);
    }
    if let Some(usage) = &node.usage_meta {
        meta.push(usage.clone());
    }
    let summary = matches!(
        node.summary,
        super::SummaryDocument::Text(_) | super::SummaryDocument::Missing
    );
    ReaderSource {
        message: node
            .selection_message()
            .filter(|_| !group_header && !summary && full_copy == node.body),
        summary: summary.then(|| SummaryHeader {
            clock: crate::tui::format_clock_local(node.time, tz_offset_minutes)
                .map(|clock| format!(" · {clock}"))
                .unwrap_or_default(),
            price_tokens: node.price.tokens(),
        }),
        title: if summary {
            node.compaction_meta
                .as_deref()
                .unwrap_or_else(|| tr(k::FS_COMPACTION_SUMMARY))
        } else {
            title
        }
        .to_string(),
        primary,
        full_copy,
        kind,
        thinking: !group_header && node.kind == FullscreenNodeKind::Thinking,
        details,
        observers,
        tool_rows,
        meta: if summary { Vec::new() } else { meta },
        detached: false,
        node_id: node.id,
        source_id: node.id,
        source_version,
        group_header,
    }
}

/// One block's absolute physical row range inside the document layout.
#[derive(Debug, Clone)]
struct BlockSpan {
    id: u64,
    start: usize,
    end: usize,
    /// Absolute start row and row count for each logical block line.
    line_spans: Vec<(usize, usize)>,
}

#[derive(Debug, Clone, Copy)]
struct RowSegment {
    logical_start: usize,
    logical_end: usize,
    local_start: usize,
}

#[derive(Debug, Clone)]
struct ReadLine {
    skip: usize,
    end: usize,
    diff_gap: bool,
    start: TextPoint,
    before: Break,
    source: Option<Origin>,
    original: Option<usize>,
}

#[derive(Debug, Clone)]
struct ReaderRow {
    read: Option<ReadLine>,
    line: Line<'static>,
    block: Option<u64>,
    block_line: usize,
    segments: Vec<RowSegment>,
}

#[derive(Debug, Clone)]
struct ReaderLayout {
    end: Option<TextPoint>,
    compact: bool,
    width: usize,
    rows: Vec<ReaderRow>,
    blocks: Vec<BlockSpan>,
}

impl ReaderLayout {
    fn row_of_hit(&self, block: u64, line: usize, byte: usize) -> Option<usize> {
        let span = self.blocks.iter().find(|span| span.id == block)?;
        let (start, count) = *span.line_spans.get(line)?;
        for index in start..start + count {
            let row = self.rows.get(index)?;
            if row
                .segments
                .iter()
                .any(|segment| segment.logical_start <= byte && byte < segment.logical_end)
            {
                return Some(index);
            }
        }
        Some(start)
    }

    fn anchor_at(&self, scroll: usize) -> Option<ReaderAnchor> {
        let row = self.rows.get(scroll)?;
        let block = row.block?;
        let span = self.blocks.iter().find(|span| span.id == block)?;
        Some(ReaderAnchor {
            block,
            offset: scroll.saturating_sub(span.start),
            text: line_text(&row.line),
        })
    }

    fn resolve(&self, anchor: &ReaderAnchor) -> Option<usize> {
        let span = self.blocks.iter().find(|span| span.id == anchor.block)?;
        let fallback = span
            .start
            .saturating_add(anchor.offset.min(span.end.saturating_sub(span.start)));
        if anchor.text.is_empty() {
            return Some(fallback);
        }
        // A source rewrite can prepend/insert rows inside the same block. The
        // preserved row text keeps the reader on the content they were reading
        // instead of the new bytes that appeared above it. Width-only reflows
        // fall back to the row offset because wrapped text legitimately
        // changes.
        (span.start..span.end)
            .filter_map(|row| {
                let line = self.rows.get(row)?;
                (line_text(&line.line) == anchor.text).then_some(row)
            })
            .min_by_key(|row| row.abs_diff(fallback))
            .or(Some(fallback))
    }
}

#[derive(Debug, Clone)]
struct ReaderAnchor {
    block: u64,
    offset: usize,
    text: String,
}

#[derive(Debug, Clone)]
struct SearchHit {
    block: u64,
    line: usize,
    start: usize,
    end: usize,
}

/// Search owns exactly one mode. Idle has no query ownership; Editing owns
/// every printable key (even with an empty query); Accepted owns an occurrence
/// list and `n`/`N`. This removes the old independent `input`/`active` booleans
/// and every invalid combination between them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SearchMode {
    Idle,
    Editing,
    Accepted,
}

#[derive(Debug, Clone)]
struct ReaderSearch {
    mode: SearchMode,
    query: QueryEditor,
    hits: Vec<SearchHit>,
    current: Option<usize>,
}

impl Default for ReaderSearch {
    fn default() -> Self {
        Self {
            mode: SearchMode::Idle,
            query: QueryEditor::new(),
            hits: Vec::new(),
            current: None,
        }
    }
}

impl ReaderSearch {
    fn input_open(&self) -> bool {
        self.mode == SearchMode::Editing
    }

    fn active(&self) -> bool {
        self.mode == SearchMode::Accepted
    }

    fn query(&self) -> &str {
        self.query.text()
    }

    fn input_text_with_cursor(&self) -> Option<String> {
        self.input_open().then(|| self.query.display())
    }

    fn begin(&mut self) {
        self.query.end();
        self.mode = SearchMode::Editing;
        self.hits.clear();
        self.current = None;
    }

    fn clear(&mut self) {
        self.mode = SearchMode::Idle;
        self.query.clear();
        self.hits.clear();
        self.current = None;
    }

    /// Enter the Accepted mode. The occurrence index is reader-derived state,
    /// so acceptance clears it and the caller re-derives it for the current
    /// query: accepting a retained query must not depend on a character edit
    /// or a paint frame having rebuilt the index earlier.
    fn accept(&mut self) {
        if self.query.is_empty() {
            self.mode = SearchMode::Idle;
        } else {
            self.mode = SearchMode::Accepted;
        }
        self.hits.clear();
        self.current = None;
    }
}

/// The one reader modal state. `BlockViewer` is kept as the public type name
/// because the surrounding Fullscreen/Timeline seam already speaks it.
#[derive(Debug, Clone)]
pub struct Reader {
    message: Option<u32>,
    read_layout: Layout,
    read_revision: u64,
    literal: bool,
    summary: Option<SummaryHeader>,
    back_width: usize,
    search_hits: Vec<(Range<usize>, KeyCode)>,
    pub(crate) missing_image: bool,
    copy_hits: Vec<(usize, std::ops::Range<usize>, bool)>,
    pub(crate) opening: u64,
    /// External text has no Session Log node to refresh from.
    pub detached: bool,
    pub(crate) quote_available: bool,
    pub node_id: u64,
    pub title: String,
    pub source_version: u64,
    pub(crate) source_id: u64,
    pub(crate) group_header: bool,
    pub(crate) locale: Locale,
    document: Vec<ReaderBlock>,
    full_copy: String,
    meta: Vec<String>,
    selected: Option<u64>,
    scroll: usize,
    search: ReaderSearch,
    layout: Option<ReaderLayout>,
    pending_anchor: Option<ReaderAnchor>,
    /// Number of physical-row layouts/replacements, for the existing bounded
    /// frame-work tests.
    pub(crate) cache_rebuilds: usize,
    last_window_height: usize,
    last_fixed_rows: usize,
    scroll_initialized: bool,
    search_reveal_pending: bool,
    /// True after the user explicitly scrolls/reads away from a search hit.
    /// Reflow/source updates then preserve the manual anchor instead of
    /// inferring a search-reveal intent from `search.current`.
    manual_scroll: bool,
}

impl Reader {
    pub(crate) fn markdown(body: &str) -> Self {
        let mut source = ReaderSource::detached("", body);
        source.kind = ReaderTextKind::Markdown;
        Self::new(source)
    }

    pub(crate) fn markdown_row_count(&mut self, width: usize) -> usize {
        self.ensure_layout(width, false);
        self.layout.as_ref().map_or(0, |layout| layout.rows.len())
    }

    pub(crate) fn markdown_body_lines(
        &mut self,
        width: usize,
        height: usize,
    ) -> Vec<Line<'static>> {
        self.ensure_layout(width, false);
        self.window_lines(width, height, Vec::new())
    }

    pub(crate) fn new(source: ReaderSource) -> Self {
        let document = build_document(&source);
        let selected = document.first().map(|block| block.id);
        Reader {
            message: source.message,
            read_layout: Layout::default(),
            read_revision: 0,
            literal: source.kind == ReaderTextKind::Literal,
            missing_image: source.kind == ReaderTextKind::MissingImage,
            opening: 0,
            detached: source.detached,
            quote_available: false,
            node_id: source.node_id,
            summary: source.summary,
            back_width: 0,
            search_hits: Vec::new(),
            copy_hits: Vec::new(),
            title: source.title,
            source_version: source.source_version,
            source_id: source.source_id,
            group_header: source.group_header,
            locale: crate::i18n::locale(),
            document,
            full_copy: source.full_copy,
            meta: source.meta,
            selected,
            scroll: 0,
            search: ReaderSearch::default(),
            layout: None,
            pending_anchor: None,
            cache_rebuilds: 0,
            last_window_height: 0,
            last_fixed_rows: 2,
            scroll_initialized: false,
            search_reveal_pending: false,
            manual_scroll: false,
        }
    }

    /// Force the next paint to rebuild the physical layout (for example after
    /// a merged presentation node changed its derived body in place).
    pub(crate) fn invalidate_layout(&mut self) {
        self.pending_anchor = self
            .layout
            .as_ref()
            .and_then(|layout| layout.anchor_at(self.scroll));
        self.layout = None;
    }

    /// Apply a refreshed presentation source. Reading position, block
    /// selection and the accepted search hit are preserved by stable identity
    /// when the block still exists; otherwise they reset honestly.
    pub(crate) fn update_source(&mut self, source: ReaderSource) {
        let document = build_document(&source);
        if !source.full_copy.starts_with(&self.full_copy)
            || !extends_document(&document, &self.document)
        {
            self.read_revision += 1;
        }
        self.source_version = source.source_version;
        self.locale = crate::i18n::locale();
        self.missing_image = source.kind == ReaderTextKind::MissingImage;
        self.summary = source.summary;
        self.message = source.message;
        self.literal = source.kind == ReaderTextKind::Literal;
        self.title = source.title;
        self.group_header = source.group_header;
        self.meta = source.meta;
        self.pending_anchor = self
            .layout
            .as_ref()
            .and_then(|layout| layout.anchor_at(self.scroll));
        let previous_hit = self.search.current.and_then(|index| {
            self.search.hits.get(index).map(|hit| {
                (
                    hit.block,
                    hit.line,
                    hit.start,
                    hit.end,
                    self.search.query().to_owned(),
                )
            })
        });
        let previous_selection = self.selected;
        self.document = document;
        self.full_copy = source.full_copy;
        self.layout = None;
        self.search_reveal_pending = false;
        self.selected = previous_selection
            .filter(|id| self.document.iter().any(|block| block.id == *id))
            .or_else(|| self.document.first().map(|block| block.id));
        // Query/input ownership survives source growth, including an open
        // empty query bar. Idle is the only mode that holds no query; Editing
        // and Accepted keep their exact mode/query. Only an accepted hit is
        // re-anchored, and a vanished hit becomes an honest zero-match state.
        let mode = self.search.mode;
        if mode == SearchMode::Idle {
            self.search.clear();
        } else {
            self.rebuild_search();
            if mode == SearchMode::Accepted
                && let Some((block, line, start, end, query)) = previous_hit
            {
                self.search.current = self.search.hits.iter().position(|hit| {
                    hit.block == block
                        && hit.line == line
                        && hit.start == start
                        && hit.end == end
                        && query == self.search.query()
                });
            }
        }
    }

    pub fn selected(&self) -> Option<u64> {
        self.selected
    }

    pub(crate) fn focused_paragraph(&self) -> Option<&str> {
        if self.uses_work_surface()
            || self.search_input_open()
            || (self.detached && self.node_id == u64::MAX)
        {
            return None;
        }
        let block = self
            .document
            .iter()
            .find(|block| Some(block.id) == self.selected)?;
        if let Some(range) = &block.fenced {
            return self.full_copy.get(range.clone());
        }
        self.selected_body()
    }

    pub fn selected_block_text(&self) -> Option<String> {
        self.selected_body().map(str::to_owned)
    }

    fn selected_body(&self) -> Option<&str> {
        let id = self.selected?;
        let block = self.document.iter().find(|block| block.id == id)?;
        (!block.copy.is_empty()).then_some(block.copy.as_str())
    }

    pub fn full_document_text(&self) -> Option<String> {
        (!self.full_copy.is_empty()).then(|| self.full_copy.clone())
    }

    pub fn scroll(&self) -> usize {
        self.scroll
    }

    pub fn search_input_open(&self) -> bool {
        self.search.input_open()
    }

    pub fn search_active(&self) -> bool {
        self.search.active()
    }

    pub fn search_input_text(&self) -> Option<String> {
        self.search.input_text_with_cursor()
    }

    pub fn search_status(&self) -> Option<(&str, usize)> {
        (self.search.active() && !self.search.input_open() && !self.search.query().is_empty())
            .then(|| (self.search.query(), self.search.hits.len()))
    }

    pub fn search_current_match(&self) -> Option<usize> {
        Some(self.current_hit_rows()?.start)
    }

    fn current_hit_rows(&self) -> Option<Range<usize>> {
        let hit = self.search.hits.get(self.search.current?)?;
        let layout = self.layout.as_ref()?;
        let first = layout.row_of_hit(hit.block, hit.line, hit.start)?;
        let last = layout.row_of_hit(hit.block, hit.line, hit.end.saturating_sub(1))?;
        Some(first..last.max(first) + 1)
    }

    fn query_changed(&mut self) {
        self.rebuild_search();
        self.search_reveal_pending = false;
        if self.is_summary() {
            self.focus_current_hit();
        }
    }

    fn show_matches(&self) -> bool {
        self.search.active() || (self.is_summary() && self.search.input_open())
    }

    fn handle_search_key(&mut self, key: &KeyEvent) -> bool {
        let changed = match key.code {
            KeyCode::Esc => {
                self.search.clear();
                self.search_reveal_pending = false;
                return true;
            }
            KeyCode::Up | KeyCode::Down if self.is_summary() && key.modifiers.is_empty() => {
                return self.step_hit(key.code == KeyCode::Down);
            }
            KeyCode::Enter => {
                self.manual_scroll = false;
                if self.is_summary() && self.search.current.is_some() {
                    self.search.mode = SearchMode::Accepted;
                } else {
                    self.search.accept();
                    if self.search.active() {
                        self.rebuild_search();
                    }
                }
                self.focus_current_hit();
                return true;
            }
            KeyCode::Backspace => self.search.query.backspace(),
            KeyCode::Delete => self.search.query.delete(),
            KeyCode::Left | KeyCode::Right | KeyCode::Home | KeyCode::End => {
                let cursor = self.search.query.cursor();
                match key.code {
                    KeyCode::Left => self.search.query.move_left(),
                    KeyCode::Right => self.search.query.move_right(),
                    KeyCode::Home => self.search.query.home(),
                    KeyCode::End => self.search.query.end(),
                    _ => unreachable!(),
                }
                return cursor != self.search.query.cursor();
            }
            KeyCode::Char('w') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                let cursor = self.search.query.cursor();
                self.search.query.end();
                if !self.search.query.delete_word() {
                    return cursor != self.search.query.cursor();
                }
                true
            }
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                let changed = !self.search.query.is_empty();
                self.search.query.clear();
                changed
            }
            KeyCode::Char(ch)
                if key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT =>
            {
                self.search.query.insert_char(ch)
            }
            _ => false,
        };
        if changed {
            self.query_changed();
        }
        changed
    }

    pub(crate) fn paste_search(&mut self, text: &str) -> bool {
        if !self.search.input_open() {
            return false;
        }
        let input: String = text
            .chars()
            .map(|ch| {
                if matches!(ch, '\r' | '\n' | '\t') {
                    ' '
                } else {
                    ch
                }
            })
            .filter(|ch| !ch.is_control())
            .collect();
        let applied = self.search.query.insert_paste(&input);
        if applied {
            self.query_changed();
        }
        applied
    }

    pub fn handle_key(&mut self, key: &KeyEvent) -> bool {
        if self.empty_summary() {
            return false;
        }
        if self.search.input_open() {
            return self.handle_search_key(key);
        }
        match (DocDialogController::handle_key(key, false), key.code) {
            (DocDialogAction::Back, _) if self.search.active() => {
                self.search.clear();
                self.search_reveal_pending = false;
                true
            }
            (_, KeyCode::Char('/')) if key.modifiers.is_empty() => {
                self.search.begin();
                self.search_reveal_pending = false;
                if self.is_summary() {
                    self.query_changed();
                }
                true
            }
            (_, KeyCode::Char('n')) if key.modifiers.is_empty() && self.search.active() => {
                self.step_hit(true)
            }
            (_, KeyCode::Char('N'))
                if (key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT)
                    && self.search.active() =>
            {
                self.step_hit(false)
            }
            (DocDialogAction::Line(direction), _) => self.select_block(direction),
            (DocDialogAction::Page(direction), _) => {
                self.scroll_by(direction * self.page_rows() as isize)
            }
            (DocDialogAction::Home, _) => self.scroll_to(0),
            (DocDialogAction::End, _) | (_, KeyCode::Char('G'))
                if key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT =>
            {
                let end = if self.layout.is_some() {
                    self.max_scroll()
                } else {
                    usize::MAX / 2
                };
                self.scroll_to(end)
            }
            _ => false,
        }
    }

    pub(crate) fn read_layout(&self) -> &Layout {
        &self.read_layout
    }

    pub(crate) fn read_valid(&self, fragment: &Fragment) -> bool {
        self.read_revision == fragment.version
    }

    pub(crate) fn read_area(&self, body: ratatui::layout::Rect) -> ratatui::layout::Rect {
        let fixed = self.last_fixed_rows as u16;
        ratatui::layout::Rect::new(
            body.x,
            body.y + fixed,
            body.width,
            self.last_window_height as u16,
        )
        .intersection(body)
    }

    pub fn scroll_by(&mut self, delta: isize) -> bool {
        let next = self.scroll.saturating_add_signed(delta);
        let top = if self.layout.is_some() {
            next.min(self.max_scroll())
        } else {
            // The first frame clamps a move that precedes layout.
            next
        };
        self.scroll_to(top)
    }

    fn scroll_to(&mut self, top: usize) -> bool {
        let moved = self.scroll != top;
        self.scroll = top;
        self.scroll_initialized = true;
        self.manual_scroll = true;
        self.search_reveal_pending = false;
        moved
    }

    fn page_rows(&self) -> usize {
        self.window_rows().max(1)
    }

    fn window_rows(&self) -> usize {
        self.last_window_height.max(1)
    }

    fn max_scroll(&self) -> usize {
        let Some(layout) = &self.layout else {
            return 0;
        };
        layout.rows.len().saturating_sub(self.window_rows())
    }

    fn select_block(&mut self, delta: isize) -> bool {
        if delta == 0 {
            return false;
        }
        let Some(layout) = &self.layout else {
            return false;
        };
        if layout.blocks.is_empty() {
            return false;
        }
        self.manual_scroll = true;
        self.search_reveal_pending = false;
        let Some(current) = self
            .selected
            .and_then(|id| layout.blocks.iter().position(|span| span.id == id))
        else {
            self.selected = layout.blocks.first().map(|span| span.id);
            return true;
        };
        let target = (current as isize + delta).clamp(0, layout.blocks.len() as isize - 1) as usize;
        if target == current {
            // At a block boundary Up/Down is an explicit no-op: it must not
            // yank an oversized block's viewport back to its head.
            return false;
        }
        let id = layout.blocks[target].id;
        self.selected = Some(id);
        let start = layout.blocks[target].start;
        let window = self.window_rows();
        if start < self.scroll {
            self.scroll = start;
        } else if start >= self.scroll.saturating_add(window) {
            self.scroll = start.saturating_sub(window.saturating_sub(1));
        }
        self.scroll_initialized = true;
        true
    }

    fn step_hit(&mut self, forward: bool) -> bool {
        let len = self.search.hits.len();
        if len == 0 {
            return false;
        }
        let current = self
            .search
            .current
            .unwrap_or(if forward { len - 1 } else { 0 });
        let next = if forward {
            (current + 1) % len
        } else {
            (current + len - 1) % len
        };
        self.search.current = Some(next);
        self.focus_current_hit();
        true
    }

    fn focus_current_hit(&mut self) {
        let Some(hit) = self.search.current.and_then(|i| self.search.hits.get(i)) else {
            self.search_reveal_pending = false;
            return;
        };
        self.selected = Some(hit.block);
        self.manual_scroll = false;
        self.search_reveal_pending = true;
        self.reveal_current_hit();
    }

    fn reveal_current_hit(&mut self) {
        let Some(rows) = self.current_hit_rows() else {
            self.search_reveal_pending = self.search.current.is_some();
            return;
        };
        let window = self.window_rows();
        if rows.start < self.scroll || rows.end > self.scroll.saturating_add(window) {
            let spare = window.saturating_sub(rows.len());
            self.scroll = rows.start.saturating_sub((window / 3).min(spare));
        }
        self.scroll_initialized = true;
        self.search_reveal_pending = false;
    }

    fn rebuild_search(&mut self) {
        self.search.hits.clear();
        self.search.current = None;
        let query = self.search.query().to_owned();
        if query.is_empty() {
            return;
        }
        let needle = escape(&query);
        let pattern = if query.chars().any(|ch| ch.is_uppercase()) {
            needle
        } else {
            format!("(?i){needle}")
        };
        let Ok(matcher) = Regex::new(&pattern) else {
            return;
        };
        for block in &self.document {
            for (line_index, line) in block.lines.iter().enumerate() {
                for found in matcher.find_iter(&line.text) {
                    self.search.hits.push(SearchHit {
                        block: block.id,
                        line: line_index,
                        start: found.start(),
                        end: found.end(),
                    });
                }
            }
        }
        self.search.current = (!self.search.hits.is_empty()).then_some(0);
    }

    /// Select the block under one absolute document row (mouse click).
    pub fn select_row(&mut self, doc_row: usize) -> bool {
        let Some(layout) = &self.layout else {
            return false;
        };
        let Some(row) = layout.rows.get(doc_row) else {
            return false;
        };
        let Some(id) = row.block else {
            return false;
        };
        self.manual_scroll = true;
        self.search_reveal_pending = false;
        self.selected = Some(id);
        true
    }

    /// `row` is relative to the modal's content area (title/hint included).
    pub fn click_content_row(&mut self, row: usize) -> bool {
        let fixed = self.fixed_rows();
        if row < fixed || row >= fixed + self.last_window_height {
            return false;
        }
        let doc_row = self.scroll.saturating_add(row - fixed);
        self.select_row(doc_row)
    }

    fn fixed_rows(&self) -> usize {
        self.last_fixed_rows
    }

    fn ensure_layout(&mut self, width: usize, compact: bool) {
        let width = width.max(1);
        if self
            .layout
            .as_ref()
            .is_some_and(|layout| layout.width == width && layout.compact == compact)
        {
            return;
        }
        let width_changed_anchor = self
            .layout
            .as_ref()
            .and_then(|layout| layout.anchor_at(self.scroll));
        let anchor = self.pending_anchor.take().or(width_changed_anchor);
        let inner_width = width.saturating_sub(selection::MARKER_GUTTER).max(1);
        let (mut rows, mut blocks) = build_layout(
            &self.document,
            inner_width,
            (self.is_summary() || self.literal).then_some(self.full_copy.as_str()),
            self.message,
            &self.full_copy,
            compact,
        );
        if self.missing_image
            && !compact
            && let Some(actions) = blocks.last()
            && actions.start > 0
        {
            rows[actions.start - 1].line = Line::styled(
                tr(k::FS_IMAGE_MISSING_OPTIONS),
                super::recovery_hint_style(),
            );
        }
        let mut preamble_lines = Vec::new();
        for meta in &self.meta {
            push_wrapped(
                &mut preamble_lines,
                Line::from(Span::styled(meta.clone(), crate::theme::muted())),
                width,
            );
        }
        let preamble_rows = preamble_lines.len();
        let mut preamble = preamble_lines
            .into_iter()
            .map(|line| ReaderRow {
                read: None,
                line,
                block: None,
                block_line: 0,
                segments: Vec::new(),
            })
            .collect::<Vec<_>>();
        if preamble_rows > 0 {
            for span in &mut blocks {
                span.start += preamble_rows;
                span.end += preamble_rows;
                for (start, _) in &mut span.line_spans {
                    *start += preamble_rows;
                }
            }
            preamble.extend(rows);
            rows = preamble;
        }
        self.cache_rebuilds += 1;
        let end = rows.iter().rev().find_map(|row| {
            let read = row.read.as_ref()?;
            let bytes = read.end - usize::from(read.diff_gap);
            (bytes > read.skip).then(|| TextPoint {
                byte: read.start.byte + bytes - read.skip,
                ..read.start
            })
        });
        let layout = ReaderLayout {
            end,
            compact,
            width,
            rows,
            blocks,
        };
        if !self.scroll_initialized {
            self.scroll = preamble_rows;
            self.scroll_initialized = true;
        } else {
            self.scroll = anchor
                .and_then(|anchor| layout.resolve(&anchor))
                .unwrap_or(self.scroll);
        }
        self.scroll = self
            .scroll
            .min(layout.rows.len().saturating_sub(self.window_rows()));
        self.layout = Some(layout);
        // A width reflow keeps the accepted hit identity; reveal its new
        // physical row on the next paint instead of leaving it off-screen.
        if self.show_matches() && !self.manual_scroll && self.search.current.is_some() {
            self.search_reveal_pending = true;
        }
    }

    pub(crate) fn copy_at(&self, x: usize, y: usize) -> Option<bool> {
        self.copy_hits
            .iter()
            .find(|(row, range, _)| *row == y && range.contains(&x))
            .map(|(_, _, whole)| *whole)
    }

    pub(crate) fn uses_work_surface(&self) -> bool {
        self.is_summary() || self.missing_image
    }

    pub(crate) fn is_summary(&self) -> bool {
        self.summary.is_some()
    }

    pub(super) fn empty_summary(&self) -> bool {
        self.is_summary() && self.full_copy.is_empty()
    }

    pub(super) fn back_width(&self) -> usize {
        self.back_width
    }

    pub(crate) fn summary_header_beside_toast(
        &self,
        width: usize,
        available: usize,
    ) -> Option<Line<'static>> {
        let summary = self.summary.as_ref()?;
        (self.back_width > 0).then(|| self.summary_header(summary, width, available))
    }

    fn summary_header(
        &self,
        summary: &SummaryHeader,
        panel_width: usize,
        width: usize,
    ) -> Line<'static> {
        let wide = panel_width >= 60;
        let palette = crate::theme::palette();
        let back = if self.show_matches() {
            tr(k::FS_SUMMARY_BACK_CLICK)
        } else if wide {
            tr(k::FS_SUMMARY_BACK)
        } else {
            "←Esc"
        };
        let name = if self.empty_summary() {
            k::FS_SUMMARY_MISSING
        } else {
            k::FS_COMPACTION_SUMMARY
        };
        let mut title = format!("{}{}", tr(name), summary.clock);
        let mut header = Line::from(Span::styled(back, crate::theme::active_tab_style()));
        let price_text = summary
            .price_tokens
            .map(|n| tw!(k::FS_SHADOW_TOKENS, "n" => crate::tui::format_tokens_short(n)))
            .unwrap_or_default();
        let price = price_text.trim_start_matches(" · ");
        let remaining = width.saturating_sub(header.width() + 1);
        if width < panel_width && selection::display_width(&title) > remaining {
            title = tr(name).to_owned();
            if selection::display_width(&title) > remaining {
                title.clear();
            }
        }
        if wide {
            header.spans.push(Span::styled(
                format!(" {title}"),
                Style::default()
                    .fg(palette.text_primary)
                    .add_modifier(Modifier::BOLD),
            ));
            if !title.is_empty() && header.width() + selection::display_width(price) < width {
                header = selection::fill(
                    header,
                    width - selection::display_width(price),
                    Style::default(),
                );
                header.spans.push(Span::styled(
                    price.to_owned(),
                    super::compaction_secondary(),
                ));
            }
        } else {
            let title = selection::truncate(&title, remaining);
            header = selection::fill(
                header,
                width.saturating_sub(selection::display_width(&title)),
                Style::default(),
            );
            header.spans.push(Span::styled(
                title,
                Style::default().add_modifier(Modifier::BOLD),
            ));
        }
        header.patch_style(Style::default().bg(crate::theme::ratcn_theme().secondary))
    }

    pub(super) fn click_search(&mut self, x: usize) -> bool {
        let Some(&(_, code)) = self
            .search_hits
            .iter()
            .find(|(range, _)| range.contains(&x))
        else {
            return false;
        };
        match code {
            KeyCode::Char('/') if self.search.input_open() => true,
            _ => self.handle_key(&KeyEvent::from(code)),
        }
    }

    fn summary_search(&mut self, width: usize, wide: bool) -> Line<'static> {
        let palette = crate::theme::palette();
        let mut status = String::new();
        let mut controls = Vec::new();
        if self.show_matches() {
            status = format!(
                "{}/{}",
                self.search.current.map_or(0, |i| i + 1),
                self.search.hits.len()
            );
            if wide
                && let Some(index) = self
                    .document
                    .iter()
                    .position(|b| Some(b.id) == self.selected)
            {
                status.push_str(" · ");
                status.push_str(&tw!(k::FS_READER_BLOCK_STATUS, "i" => (index+1).to_string(), "n" => self.document.len().to_string()));
            }
            if self.search.input_open() {
                controls.push(("Enter", KeyCode::Enter));
            }
            if !self.search.hits.is_empty() {
                if self.search.input_open() {
                    controls.extend([("↑", KeyCode::Up), ("↓", KeyCode::Down)]);
                } else {
                    controls.extend([("↑ N", KeyCode::Char('N')), ("↓ n", KeyCode::Char('n'))]);
                }
            }
            controls.push((
                if wide {
                    tr(k::FS_SUMMARY_CLEAR).trim()
                } else {
                    "Esc ×"
                },
                KeyCode::Esc,
            ));
        }
        let query = self
            .search_input_text()
            .unwrap_or_else(|| self.search.query().to_string());
        let (query, style) = if query.is_empty() {
            (tr(k::FS_SUMMARY_FIND), super::compaction_secondary())
        } else {
            (query.as_str(), Style::default().fg(palette.text_primary))
        };
        let buttons = controls
            .iter()
            .map(|(s, _)| selection::display_width(s) + 2)
            .sum::<usize>();
        let limit = width.saturating_sub(selection::display_width(&status) + buttons);
        self.search_hits.push((0..limit, KeyCode::Char('/')));
        let mut search = Line::from(vec![
            Span::styled(
                "/ ",
                super::compaction_secondary().add_modifier(Modifier::BOLD),
            ),
            Span::styled(selection::truncate(query, limit.saturating_sub(3)), style),
        ]);
        search = selection::fill(search, limit, Style::default());
        search.spans.push(Span::raw(status));
        let control = if crate::theme::active_theme() == crate::theme::ThemeId::Terminal {
            Style::default().add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
        } else {
            crate::theme::picker_label(true)
        };
        for (label, code) in controls {
            let start = search.width() + 2;
            let end = start + selection::display_width(label);
            if end <= width {
                self.search_hits.push((start..end, code));
                search.spans.push(Span::raw("  "));
                search.spans.push(Span::styled(label, control));
            }
        }
        search.patch_style(Style::default().bg(palette.bg_base))
    }

    fn summary_footer(
        &mut self,
        width: usize,
        row: usize,
        wide: bool,
        parked: bool,
    ) -> Line<'static> {
        let buttons = if self.search.input_open() {
            [tr(k::FS_SUMMARY_BLOCK_CLICK), tr(k::FS_SUMMARY_ALL_CLICK)]
        } else {
            [tr(k::FS_SUMMARY_BLOCK), tr(k::FS_SUMMARY_ALL)]
        };
        let buttons_width = buttons
            .iter()
            .map(|s| selection::display_width(s))
            .sum::<usize>()
            + 1;
        let left = width.saturating_sub(buttons_width);
        let nav = if parked {
            tr(k::FS_SUMMARY_PARKED)
        } else if self.search.input_open() {
            ""
        } else if wide {
            tr(k::FS_SUMMARY_NAV)
        } else {
            "↑↓  /"
        };
        let mut footer = selection::fill(
            Line::styled(
                selection::truncate(nav, left),
                super::compaction_secondary(),
            ),
            left,
            Style::default(),
        );
        for (i, button) in buttons.into_iter().enumerate() {
            if i > 0 {
                footer.spans.push(Span::raw(" "));
            }
            let start = footer.width();
            let end = start + selection::display_width(button);
            if end <= width {
                self.copy_hits.push((row, start..end, i == 1));
                footer
                    .spans
                    .push(Span::styled(button, crate::theme::selected_button_style()));
            }
        }
        footer.patch_style(Style::default().bg(crate::theme::palette().bg_base))
    }

    fn summary_lines(
        &mut self,
        width: usize,
        height: usize,
        header: Line<'static>,
        wide: bool,
        panel: super::ReaderPanel,
    ) -> Vec<Line<'static>> {
        self.back_width = header.spans[0].width();
        let mut chrome = vec![header];
        if self.empty_summary() {
            self.read_layout = Layout::default();
            self.last_window_height = 0;
            let height = if panel != super::ReaderPanel::Fixed {
                height.min(6)
            } else {
                height
            };
            chrome.resize(height, Line::default());
            if height >= 3 {
                chrome[height / 2] = Line::styled(
                    format!("  {}", tr(k::FS_SUMMARY_MISSING)),
                    Style::default().add_modifier(Modifier::BOLD),
                );
                chrome[height / 2 + 1] = Line::styled(
                    format!("  {}", tr(k::FS_SUMMARY_EMPTY)),
                    super::compaction_secondary(),
                );
            }
            if panel == super::ReaderPanel::ParkedCard && height >= 5 {
                chrome[height - 1] = Line::from(tr(k::FS_SUMMARY_PARKED));
            }
            return chrome;
        }
        if height >= 4 {
            chrome.push(self.summary_search(width, wide));
        } else if self.search.active() || self.search.input_open() {
            chrome[0] = self.summary_search(width, wide);
            self.back_width = 0;
        }
        if wide && height >= 8 {
            chrome.push(Line::styled(
                selection::truncate(&format!("  {}", self.title), width),
                super::compaction_secondary(),
            ));
            if height >= 12 {
                chrome.push(Line::default());
            }
        }
        chrome.truncate(height.saturating_sub(2));
        let height = if panel != super::ReaderPanel::Fixed {
            let rows = self.layout.as_ref().map_or(0, |layout| layout.rows.len());
            height.min(chrome.len() + rows + 2)
        } else {
            height
        };
        let mut out = self.window_lines(width, height.saturating_sub(1), chrome);
        if height < 2 {
            return out;
        }
        out.resize(height - 1, Line::default());
        out.push(self.summary_footer(
            width,
            height - 1,
            wide,
            panel == super::ReaderPanel::ParkedCard,
        ));
        out
    }

    /// Produce the modal's content lines: pinned title/hint/meta followed by
    /// the visible document window. Selection and search are presentation
    /// overlays on the same rows, never a second body.
    pub fn lines(&mut self, width: usize, height: usize) -> Vec<Line<'static>> {
        self.panel_lines(width, height, super::ReaderPanel::Fixed, false)
    }

    pub(super) fn panel_lines(
        &mut self,
        width: usize,
        height: usize,
        panel: super::ReaderPanel,
        reading_selection: bool,
    ) -> Vec<Line<'static>> {
        let compact = self.missing_image
            && self
                .document
                .iter()
                .map(|block| block.lines.len() + 1)
                .sum::<usize>()
                > height;
        self.ensure_layout(width, compact);
        let mut chrome = Vec::new();
        self.search_hits.clear();
        self.copy_hits.clear();
        if let Some(summary) = &self.summary {
            let wide = width >= 60;
            let header = self.summary_header(summary, width, width);
            return self.summary_lines(width, height, header, wide, panel);
        }
        let title = self.title.clone();
        push_wrapped(
            &mut chrome,
            Line::from(Span::styled(
                title,
                Style::default()
                    .fg(if self.missing_image {
                        crate::theme::palette().accent_error
                    } else {
                        crate::theme::palette().accent_info
                    })
                    .add_modifier(Modifier::BOLD),
            )),
            width,
        );
        if self.missing_image && !self.search.input_open() && !self.search.active() {
            chrome.truncate(height.saturating_sub(1));
            return self.window_lines(width, height, chrome);
        }
        let selected = self
            .selected
            .and_then(|id| self.document.iter().position(|block| block.id == id));
        let status = selected.map(|index| {
            tw!(
                k::FS_READER_BLOCK_STATUS,
                "i" => (index + 1).to_string(),
                "n" => self.document.len().to_string()
            )
        });
        let hint = crate::tui::wrap_line(
            &Line::styled(self.hint_text(status.as_deref()), crate::theme::muted()),
            width.max(1),
        );
        let ordinary = !self.search.active() && !self.search.input_open();
        let compact = hint.len() > 1 && chrome.len() + hint.len() + 2 > height;
        if self.search.mode == SearchMode::Accepted
            && let Some(rows) = self.current_hit_rows()
        {
            let body = rows.len().max(2);
            chrome.truncate(height.saturating_sub(body + 1));
            let budget = height.saturating_sub(chrome.len() + body).max(1);
            chrome.extend(hint.into_iter().take(budget));
        } else if ordinary && !self.detached {
            // Keep the wrapped header budget so body rows and hit targets stay put.
            let end = chrome.len() + if compact { 1 } else { hint.len() };
            let context = crate::shortcuts::QuoteHints::Reader {
                quote: !reading_selection && self.quote_available,
                copy: !reading_selection
                    && selected.is_some_and(|index| !self.document[index].copy.is_empty()),
                copy_all: !self.full_copy.is_empty(),
                multiple: self.document.len() > 1,
            };
            chrome.push(crate::shortcuts::quote_hint_line(width, context));
            if chrome.len() < end
                && let Some(status) = status
                && selection::display_width(&status) <= width
            {
                chrome.push(Line::styled(status, crate::theme::muted()));
            }
            chrome.resize(end, Line::default());
        } else if ordinary && compact {
            chrome.push(crate::tui::truncate_line(
                Line::styled(tr(k::FS_READER_HINT_COMPACT), crate::theme::muted()),
                width,
            ));
        } else {
            chrome.extend(hint);
        }
        // A tiny modal keeps at least one document row; chrome that cannot fit
        // is cut rather than painting outside the modal.
        chrome.truncate(height.saturating_sub(1));
        self.window_lines(width, height, chrome)
    }

    fn window_lines(
        &mut self,
        width: usize,
        height: usize,
        chrome: Vec<Line<'static>>,
    ) -> Vec<Line<'static>> {
        self.read_layout = Layout::default();
        self.last_fixed_rows = chrome.len();
        let window = height.saturating_sub(chrome.len()).max(1);
        let resized = self.last_window_height != window;
        self.last_window_height = window;
        if self.search_reveal_pending || (resized && !self.manual_scroll && self.show_matches()) {
            self.reveal_current_hit();
        }
        self.scroll = self.scroll.min(self.max_scroll());
        let mut out = chrome;
        let Some(layout) = &self.layout else {
            return out;
        };
        self.read_layout.end = layout.end;
        self.read_layout.revision.clock = Some(self.read_revision);
        let start = self.scroll.min(layout.rows.len());
        let end = start.saturating_add(window).min(layout.rows.len());
        for (y, row) in layout.rows[start..end].iter().enumerate() {
            if let Some(read) = &row.read {
                let text = row.line.to_string();
                let column =
                    selection::MARKER_GUTTER + selection::display_width(&text[..read.skip]);
                let painted = &text[read.skip..read.end];
                let raw = read
                    .original
                    .and_then(|offset| super::read::source_text(&self.full_copy, offset, painted));
                super::read::push_content(
                    &mut self.read_layout,
                    y as u16,
                    column as u16,
                    width as u16,
                    Fragment {
                        start: read.start,
                        text: raw.unwrap_or(painted).into(),
                        before: super::read::source_break(
                            &self.full_copy,
                            read.original,
                            &read.before,
                        ),
                        source: read.source.clone(),
                        version: self.read_revision,
                    },
                    read.diff_gap,
                );
            }
            let mut line = row.line.clone();
            let mut selected = false;
            let mut current = false;
            if let Some(block) = row.block {
                if self.missing_image {
                    let style = if layout.blocks.first().is_some_and(|raw| raw.id == block) {
                        Style::default().fg(crate::theme::palette().accent_error)
                    } else {
                        crate::theme::primary_text()
                    };
                    for span in &mut line.spans {
                        span.style = style;
                    }
                }
                let ranges = self.row_highlight_ranges(block, row.block_line, &row.segments);
                current = ranges.iter().any(|range| range.current);
                selected = self.selected == Some(block);
                if selected {
                    line = selection::selected(
                        line,
                        width.saturating_sub(selection::MARKER_GUTTER).max(1),
                    );
                }
                line = super::search::highlight_line(line, &ranges);
            }
            // Shared non-color selection gutter. Paint-only: it never enters
            // block/layout width, search segments or copy payloads.
            let mut marker = selection::marker(selected, crate::theme::glyph(|g| &g.selection_bar));
            if self.is_summary() && current {
                marker = "▸ ".into();
            } else if current {
                marker.pop();
                marker.push('▸');
            }
            let marker_style = if selected
                && self.is_summary()
                && crate::theme::active_theme() == crate::theme::ThemeId::Terminal
            {
                line.style
            } else if selected {
                crate::theme::picker_label(true)
                    .bg(line.style.bg.unwrap_or(Color::Reset))
                    .remove_modifier(Modifier::REVERSED | Modifier::DIM)
            } else {
                Style::default()
            };
            let mut spans = Vec::with_capacity(line.spans.len() + 1);
            spans.push(Span::styled(marker, marker_style));
            spans.extend(line.spans);
            line.spans = spans;
            out.push(line);
        }
        out
    }

    fn row_highlight_ranges(
        &self,
        block: u64,
        line: usize,
        segments: &[RowSegment],
    ) -> Vec<super::search::Highlight> {
        if !self.show_matches() {
            return Vec::new();
        }
        let mut ranges: Vec<super::search::Highlight> = Vec::new();
        for (index, hit) in self.search.hits.iter().enumerate() {
            if hit.block != block || hit.line != line {
                continue;
            }
            for segment in segments {
                let start = segment.logical_start.max(hit.start);
                let end = segment.logical_end.min(hit.end);
                if start < end {
                    let start = segment.local_start + (start - segment.logical_start);
                    let end = segment.local_start + (end - segment.logical_start);
                    let current = self.search.current == Some(index);
                    if let Some(previous) = ranges.last_mut()
                        && previous.end == start
                        && previous.index == index
                    {
                        previous.end = end;
                    } else {
                        ranges.push(super::search::Highlight {
                            start,
                            end,
                            index,
                            current,
                        });
                    }
                }
            }
        }
        ranges
    }

    fn hint_text(&self, status: Option<&str>) -> String {
        if let Some(query) = self.search_input_text() {
            return tw!(k::FS_READER_SEARCH_INPUT, "q" => query);
        }
        if let Some((query, matches)) = self.search_status() {
            if let Some(index) = self.search.current
                && let Some(hit) = self.search.hits.get(index)
                && let Some(block) = self.document.iter().position(|b| b.id == hit.block)
            {
                let context = self.document[..block].iter().flat_map(|b| &b.lines)
                    .chain(&self.document[block].lines[..=hit.line])
                    .rev().find(|line| line.heading)
                    .map(|line| selection::truncate(line.text.trim(), 30))
                    .unwrap_or_else(|| {
                        tw!(k::FS_READER_BLOCK_STATUS, "i" => (block+1).to_string(), "n" => self.document.len().to_string())
                    });
                return tw!(k::FS_READER_CURRENT, "i" => (index+1).to_string(), "n" => matches.to_string(), "context" => context, "q" => query);
            }
            let key = if matches == 1 {
                k::FS_READER_SEARCH_ACCEPTED_ONE
            } else {
                k::FS_READER_SEARCH_ACCEPTED_OTHER
            };
            return tw!(key, "q" => query, "n" => matches.to_string());
        }
        let mut text = tr(k::FS_READER_HINT).to_string();
        if self.quote_available {
            text.push_str(" · ");
            text.push_str(tr(k::QUOTE_ALL));
        }
        if let Some(status) = status {
            text.push_str(" · ");
            text.push_str(status);
        }
        text
    }
}

/// Kept as the public name used by the existing Fullscreen seams.
pub type BlockViewer = Reader;

fn push_wrapped(out: &mut Vec<Line<'static>>, line: Line<'static>, width: usize) {
    out.extend(crate::tui::wrap_line(&line, width.max(1)));
}

fn extends_document(new: &[ReaderBlock], old: &[ReaderBlock]) -> bool {
    let mut next = new
        .iter()
        .flat_map(|b| b.lines.iter().map(move |line| (b.id, &line.text)));
    let mut previous = old
        .iter()
        .flat_map(|b| b.lines.iter().map(move |line| (b.id, &line.text)))
        .peekable();
    while let Some((id, text)) = previous.next() {
        let Some((block, current)) = next.next() else {
            return false;
        };
        if id != block
            || !current.starts_with(text)
            || (previous.peek().is_some() && text != current)
        {
            return false;
        }
    }
    true
}

fn build_document(source: &ReaderSource) -> Vec<ReaderBlock> {
    let mut blocks = if let Some(rows) = &source.tool_rows {
        build_row_blocks(rows)
    } else {
        match source.kind {
            ReaderTextKind::Markdown => build_markdown_blocks(&source.primary, source.thinking),
            ReaderTextKind::Literal | ReaderTextKind::Plain | ReaderTextKind::MissingImage => {
                build_plain_blocks(&source.primary)
            }
        }
    };
    for (index, section) in source.details.iter().enumerate() {
        if let Some(block) = detail_block(index, section) {
            blocks.push(block);
        }
    }
    for (index, section) in source.observers.iter().enumerate() {
        if let Some(block) = observer_block(index, section) {
            blocks.push(block);
        }
    }
    blocks
}

fn detail_block(index: usize, section: &ToolDetailSection) -> Option<ReaderBlock> {
    if section.rows.is_empty() {
        return None;
    }
    let mut lines = vec![ReaderLine::plain(
        format!("  {}", section.header),
        aux_style().add_modifier(Modifier::BOLD),
    )];
    lines[0].content = None;
    for row in &section.rows {
        let value_style = match row.tone {
            ToolDetailTone::Body => body_style(),
            ToolDetailTone::Aux => aux_style(),
            ToolDetailTone::Error => detail_value_style(ToolDetailTone::Error),
        };
        let value_lines: Vec<(String, Option<String>)> =
            crate::render::tool::split_source_lines(&row.value);
        for (line_index, (text, _)) in value_lines.into_iter().enumerate() {
            let len = text.len();
            let line = if let Some(label) = row.label.as_ref().filter(|_| line_index == 0) {
                Line::from(vec![
                    Span::raw("  "),
                    Span::styled(label.clone(), aux_style()),
                    Span::raw("  "),
                    Span::styled(text.clone(), value_style),
                ])
            } else {
                Line::from(vec![Span::raw("  "), Span::styled(text, value_style)])
            };
            let mut line = ReaderLine::new(line);
            line.content = Some(line.text.len() - len..line.text.len());
            lines.push(line);
        }
        // A selected detail block is an explicit whole-section copy: values
        // are source facts, labels/banners are UI chrome and never enter it.
    }
    let _ = index;
    Some(ReaderBlock {
        fenced: None,
        id: make_id(TAG_DETAIL, &[section.kind.code()]),
        lines,
        copy: detail_section_copy(section),
    })
}

fn observer_block(index: usize, section: &ExecutionSection) -> Option<ReaderBlock> {
    if section.lines.is_empty() {
        return None;
    }
    let mut lines = vec![ReaderLine::plain(
        format!("  {}", section.localized_header()),
        Style::default()
            .fg(crate::theme::palette().accent_info)
            .add_modifier(Modifier::DIM),
    )];
    for banner in &section.localized_banners() {
        lines.push(ReaderLine::plain(
            format!("  {banner}"),
            crate::theme::muted(),
        ));
    }
    for line in &mut lines {
        line.content = None;
    }
    for row in &section.lines {
        let mut line = ReaderLine::plain(format!("  {}", row.display), body_style());
        line.content = row.copy.as_ref().map(|_| 2..line.text.len());
        lines.push(line);
    }
    let key_hash = hash_text(&section.key);
    Some(ReaderBlock {
        fenced: None,
        id: make_id(TAG_OBSERVER, &[index as u64, key_hash]),
        lines,
        copy: observer_section_copy(section),
    })
}

fn detail_section_copy(section: &ToolDetailSection) -> String {
    let mut out = String::new();
    for row in &section.rows {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&row.value);
        if let Some(delimiter) = &row.delimiter {
            out.push_str(delimiter);
        }
    }
    out
}

fn observer_section_copy(section: &ExecutionSection) -> String {
    let mut copy = String::new();
    for row in &section.lines {
        if let Some(text) = &row.copy {
            copy.push_str(text);
            if let Some(delimiter) = &row.delimiter {
                copy.push_str(delimiter);
            }
        }
    }
    copy
}

fn compose_full_copy(
    primary: &str,
    details: &[ToolDetailSection],
    observers: &[ExecutionSection],
) -> String {
    let mut out = String::new();
    append_copy_part(&mut out, primary);
    for section in details {
        append_copy_part(&mut out, &detail_section_copy(section));
    }
    for section in observers {
        append_copy_part(&mut out, &observer_section_copy(section));
    }
    out
}

/// Append one source part, preserving its bytes and ensuring exactly one blank
/// line between parts. No part is trimmed or normalized.
fn append_copy_part(out: &mut String, part: &str) {
    if part.is_empty() {
        return;
    }
    if !out.is_empty() {
        if !out.ends_with('\n') {
            out.push('\n');
        }
        if !out.ends_with("\n\n") {
            out.push('\n');
        }
    }
    out.push_str(part);
}

fn strip_reader_indent(text: &str) -> String {
    text.strip_prefix("  ").unwrap_or(text).to_string()
}

fn build_row_blocks(rows: &[(ReaderLine, String)]) -> Vec<ReaderBlock> {
    let mut blocks = Vec::new();
    let mut group: Vec<(ReaderLine, String)> = Vec::new();
    let mut start = 0usize;
    let flush =
        |group: &mut Vec<(ReaderLine, String)>, start: usize, blocks: &mut Vec<ReaderBlock>| {
            if group.is_empty() {
                return;
            }
            let lines = group.iter().map(|(line, _)| line.clone()).collect();
            let copy = group
                .iter()
                .map(|(_, copy)| copy.as_str())
                .collect::<String>();
            blocks.push(ReaderBlock {
                fenced: None,
                id: make_id(TAG_PARAGRAPH, &[start as u64]),
                lines,
                copy,
            });
            group.clear();
        };
    for (line, copy) in rows {
        if copy.trim().is_empty() && line.text.trim().is_empty() {
            flush(&mut group, start, &mut blocks);
        } else {
            if group.is_empty() {
                start = blocks.len();
            }
            let mut line = line.clone();
            line.blank_before = group.is_empty() && !blocks.is_empty();
            group.push((line, copy.clone()));
        }
    }
    flush(&mut group, start, &mut blocks);
    blocks
}

fn build_plain_blocks(text: &str) -> Vec<ReaderBlock> {
    let mut blocks = Vec::new();
    let mut group: Vec<(String, Option<String>)> = Vec::new();
    let mut group_start = 0usize;
    let mut offset = 0usize;
    for (line, delimiter) in crate::render::tool::split_source_lines(text) {
        let len = line.len() + delimiter.as_deref().map_or(0, str::len);
        if line.trim().is_empty() {
            flush_plain_group(&mut group, group_start, &mut blocks);
        } else {
            if group.is_empty() {
                group_start = offset;
            }
            group.push((line, delimiter));
        }
        offset += len;
    }
    flush_plain_group(&mut group, group_start, &mut blocks);
    blocks
}

fn flush_plain_group(
    group: &mut Vec<(String, Option<String>)>,
    start: usize,
    blocks: &mut Vec<ReaderBlock>,
) {
    if group.is_empty() {
        return;
    }
    let mut copy = String::new();
    let mut lines = Vec::with_capacity(group.len());
    for (line, delimiter) in group.drain(..) {
        copy.push_str(&line);
        if let Some(delimiter) = delimiter {
            copy.push_str(&delimiter);
        }
        lines.push(ReaderLine::plain(line, body_style()));
    }
    blocks.push(ReaderBlock {
        fenced: None,
        id: make_id(TAG_PARAGRAPH, &[start as u64]),
        lines,
        copy,
    });
}

// The renderer reports closed fences only. Parser ranges also cover an
// unfinished streaming fence and indented code.
pub(super) fn code_lines(text: &str, sources: &[usize], table_fences: &[usize]) -> Vec<bool> {
    let mut code = vec![false; sources.len()];
    if !text.contains("```")
        && !text.contains("~~~")
        && !text.contains("    ")
        && !text.contains('\t')
    {
        return code;
    }
    let starts = source_line_starts(text);
    for (event, range) in offset_events(text) {
        if let Event::Start(Tag::CodeBlock(_)) = event
            && table_fences
                .binary_search(&source_line_of(&starts, range.start))
                .is_err()
        {
            mark_code(&mut code, &starts, sources, range);
        }
    }
    code
}

fn mark_code(code: &mut [bool], starts: &[usize], sources: &[usize], range: Range<usize>) {
    let first = source_line_of(starts, range.start);
    let last = source_line_of(starts, range.end.saturating_sub(1));
    let start = sources.partition_point(|&s| s < first);
    let end = sources.partition_point(|&s| s <= last);
    code[start..end].fill(true);
}

fn build_markdown_blocks(text: &str, thinking: bool) -> Vec<ReaderBlock> {
    if text.is_empty() {
        return Vec::new();
    }
    // Reuse the same LaTeX normalization the Timeline wrapper applies. The
    // normalized snapshot is used only when it preserves source line numbers;
    // multi-line display math can join lines, in which case we honestly parse
    // the original text instead of guessing a byte/line mapping. Copy always
    // comes from the original source text.
    let normalized = xai_grok_markdown::normalize_latex_delimiters(text);
    let line_count_preserved = normalized.lines().count() == text.lines().count();
    let parse_text = if line_count_preserved {
        normalized.as_str()
    } else {
        text
    };
    let mut buffers = MarkdownBuffers::new();
    // Use the same one-shot normalization/render path as Timeline. The wrapper
    // normalizes LaTeX internally; passing the already-normalized snapshot is
    // idempotent and keeps table/code source ranges aligned with parse_text.
    let (output, _) = xai_grok_markdown::render_markdown_ratatui_with_buffers_width(
        parse_text,
        crate::tui::widgets::md_style(),
        true,
        &mut buffers,
        Some(crate::tui::widgets::theme()),
        None,
    );
    if output.lines.is_empty() {
        return build_plain_blocks(text);
    }
    let mut code = vec![false; output.lines.len()];
    let starts = source_line_starts(parse_text);
    let original_starts = source_line_starts(text);
    // Table boundaries come from the same Grok parser/event configuration used
    // for rendering. `MarkdownBuffers::table_replaces` also carries display-math
    // replacements at this pin, so it must not be used as a table detector.
    let mut headings = Vec::new();
    let mut table_ranges = Vec::new();
    for (event, range) in offset_events(parse_text) {
        match event {
            Event::Start(Tag::Heading { .. }) => {
                headings.push(source_line_of(&starts, range.start))
            }
            Event::Start(Tag::Table(_)) => table_ranges.push(range),
            Event::Start(Tag::CodeBlock(_)) => {
                mark_code(&mut code, &starts, &output.line_source_map, range)
            }
            _ => {}
        }
    }
    let table_specs: Vec<(usize, usize, usize, String)> = table_ranges
        .into_iter()
        .filter_map(|range| {
            if range.end <= range.start {
                return None;
            }
            let first = source_line_of(&starts, range.start);
            let last = source_line_of(&starts, range.end.saturating_sub(1));
            let source_start = original_starts.get(first).copied().unwrap_or(0);
            let source_end = original_starts
                .get(last.saturating_add(1))
                .copied()
                .unwrap_or(text.len());
            let copy = text
                .get(source_start..source_end.max(source_start))
                .unwrap_or_default()
                .to_string();
            (!copy.is_empty()).then_some((first, last, source_start, copy))
        })
        .collect();
    let mut table_at_output: Vec<Option<(usize, String, usize)>> = vec![None; output.lines.len()];
    let mut table_protected = vec![false; output.lines.len()];
    for (first, last, source_start, copy) in &table_specs {
        let Some(start) = output
            .line_source_map
            .iter()
            .position(|source| *source >= *first && *source <= *last)
        else {
            continue;
        };
        let end = output
            .line_source_map
            .iter()
            .enumerate()
            .skip(start)
            .take_while(|(_, source)| **source >= *first && **source <= *last)
            .map(|(index, _)| index + 1)
            .last()
            .unwrap_or(start + 1);
        table_at_output[start] = Some((end, copy.clone(), *source_start));
        for flag in &mut table_protected[start..end] {
            *flag = true;
        }
    }
    let code_ranges: Vec<Range<usize>> = output
        .code_blocks
        .iter()
        .filter(|span| !span.output_line_range.is_empty())
        .map(|span| span.output_line_range.clone())
        .collect();
    let blank_before = |source: usize| {
        source > 0
            && source < starts.len()
            && parse_text[starts[source - 1]..starts[source]]
                .trim()
                .is_empty()
    };
    let mut blocks = Vec::new();
    let mut i = 0usize;
    while i < output.lines.len() {
        if let Some((end, copy, source_start)) = table_at_output.get(i).and_then(Option::clone) {
            let lines: Vec<ReaderLine> = crate::render::tool::split_source_lines(&copy)
                .into_iter()
                .map(|(line, _)| ReaderLine::plain(line, body_style()))
                .collect();
            if !lines.is_empty() {
                blocks.push(ReaderBlock {
                    fenced: None,
                    id: make_id(TAG_TABLE, &[source_start as u64]),
                    lines,
                    copy,
                });
            }
            i = end.max(i + 1);
            continue;
        }
        if table_protected.get(i).copied().unwrap_or(false) {
            i += 1;
            continue;
        }
        if !code[i] && line_text(&output.lines[i]).trim().is_empty() {
            i += 1;
            continue;
        }
        if let Some(span) = output
            .code_blocks
            .iter()
            .find(|span| span.output_line_range.contains(&i))
        {
            let end = span.output_line_range.end.min(output.lines.len());
            let mut lines: Vec<ReaderLine> = output.lines[i..end]
                .iter()
                .cloned()
                .enumerate()
                .map(|(offset, line)| {
                    let mut line = ReaderLine::new(markdown_line(line, thinking));
                    line.original = super::read::original_offset(
                        text,
                        &original_starts,
                        output.line_source_map[i + offset],
                        &line.text,
                    );
                    line.code = true;
                    line
                })
                .collect();
            if let Some(first) = lines.first_mut() {
                let fence = source_line_of(&starts, span.source_byte_range.start).saturating_sub(1);
                first.blank_before = blank_before(fence);
                blocks.push(ReaderBlock {
                    fenced: original_starts.get(fence).and_then(|&start| {
                        let close = source_line_of(&starts, span.source_byte_range.end);
                        let end = original_starts
                            .get(close + 1)
                            .copied()
                            .unwrap_or(text.len());
                        let raw = text.get(start..end)?.trim_start();
                        (raw.starts_with("```") || raw.starts_with("~~~")).then_some(start..end)
                    }),
                    id: make_id(
                        TAG_CODE,
                        &[original_starts
                            .get(source_line_of(&starts, span.source_byte_range.start))
                            .copied()
                            .unwrap_or(0) as u64],
                    ),
                    lines,
                    copy: span.body.clone(),
                });
            }
            i = end.max(i + 1);
            continue;
        }
        let start = i;
        let mut last_source = output.line_source_map.get(i).copied().unwrap_or(0);
        i += 1;
        while i < output.lines.len() && !code_ranges.iter().any(|range| range.contains(&i)) {
            if table_at_output.get(i).is_some_and(Option::is_some)
                || table_protected.get(i).copied().unwrap_or(false)
            {
                break;
            }
            if !code[i] && line_text(&output.lines[i]).trim().is_empty() {
                break;
            }
            let source = output
                .line_source_map
                .get(i)
                .copied()
                .unwrap_or(last_source);
            if source > last_source + 1 {
                break;
            }
            last_source = last_source.max(source);
            i += 1;
        }
        let lines: Vec<ReaderLine> = (start..i)
            .map(|index| {
                let mut line =
                    ReaderLine::new(markdown_line(output.lines[index].clone(), thinking));
                line.original = super::read::original_offset(
                    text,
                    &original_starts,
                    output.line_source_map[index],
                    &line.text,
                );
                line.code = code[index];
                line.blank_before = index == start && blank_before(output.line_source_map[index]);
                line.heading = output
                    .line_source_map
                    .get(index)
                    .is_some_and(|source| headings.binary_search(source).is_ok());
                line
            })
            .collect();
        if lines.is_empty() || lines.iter().all(|line| line.text.trim().is_empty()) {
            continue;
        }
        let first_source = output.line_source_map.get(start).copied().unwrap_or(0);
        let start_byte = original_starts
            .get(first_source)
            .copied()
            .unwrap_or(0)
            .min(text.len());
        let start_byte = lines
            .first()
            .and_then(|line| line.original)
            .map_or(start_byte, |offset| offset.min(start_byte));
        let end_byte = original_starts
            .get(last_source.saturating_add(1))
            .copied()
            .unwrap_or(text.len())
            .min(text.len())
            .max(start_byte);
        blocks.push(ReaderBlock {
            fenced: None,
            id: make_id(TAG_PARAGRAPH, &[start_byte as u64]),
            lines,
            copy: text[start_byte..end_byte].to_string(),
        });
    }
    blocks
}

fn build_layout(
    document: &[ReaderBlock],
    width: usize,
    literal: Option<&str>,
    message_id: Option<u32>,
    original: &str,
    compact: bool,
) -> (Vec<ReaderRow>, Vec<BlockSpan>) {
    let mut rows = Vec::new();
    let mut blocks = Vec::with_capacity(document.len());
    let message = message_id.map(|id| (id, original));
    let mut previous = None;
    let mut source = literal.map(|text| text.lines().peekable());
    let mut base = Some(0usize);
    let mut order = 0;
    for (index, block) in document.iter().enumerate() {
        let gaps = if let Some(lines) = source.as_mut() {
            let mut gaps = 0;
            while lines.next_if(|line| line.trim().is_empty()).is_some() {
                gaps += 1;
            }
            for _ in &block.lines {
                lines.next();
            }
            gaps
        } else {
            usize::from(index > 0 && !compact)
        };
        let mapped = block
            .lines
            .first()
            .and_then(|line| super::read::original_gap(original, previous, line.original))
            .is_some();
        for _ in 0..gaps {
            order += 1;
            let read = (!mapped
                && (block.lines.first().is_some_and(|l| l.blank_before)
                    || literal.is_some()
                    || message.is_some_and(|(_, text)| {
                        base.is_some_and(|byte| {
                            text.get(byte..).is_some_and(|s| s.starts_with('\n'))
                        })
                    })))
            .then(|| {
                let source = message.and_then(|(seq, _)| {
                    base.map(|start| Origin {
                        seq,
                        bytes: start..start,
                    })
                });
                base = base.map(|n| n + 1);
                ReadLine {
                    original: None,
                    skip: 0,
                    end: 0,
                    diff_gap: false,
                    start: TextPoint {
                        part: PartKey {
                            order,
                            block: block.id,
                            line: 0,
                        },
                        byte: 0,
                    },
                    before: Break::Hard,
                    source,
                }
            });
            rows.push(ReaderRow {
                read,
                line: Line::from(""),
                block: None,
                block_line: 0,
                segments: Vec::new(),
            });
        }
        let start = rows.len();
        let mut line_spans = Vec::with_capacity(block.lines.len());
        for (line_index, line) in block.lines.iter().enumerate() {
            let line_start = rows.len();
            let mut produced = wrap_reader_line(line, width, literal.is_some());
            order += 1;
            let part = PartKey {
                order,
                block: block.id,
                line: line_index,
            };
            let gap = super::read::original_gap(original, previous, line.original);
            previous = line.original.map(|start| start + line.text.len());
            let exact = message.and_then(|(seq, text)| {
                let start = line.original.or(base)?;
                super::read::source_text(text, start, &line.text).map(|_| (seq, start))
            });
            let mut previous = None;
            for row in &mut produced {
                row.block = Some(block.id);
                row.block_line = line_index;
                let Some(range) = &line.content else { continue };
                let mut segments = row
                    .segments
                    .iter()
                    .filter(|s| range.contains(&s.logical_start));
                let first = segments.next();
                if first.is_none() && !range.is_empty() {
                    continue;
                }
                let skip = first.map_or(0, |s| s.local_start);
                let byte = first.map_or(range.start, |s| s.logical_start);
                let last = segments.next_back().or(first);
                let end = last.map_or(0, |s| s.local_start + s.logical_end - s.logical_start);
                let mut before = if previous.is_none() {
                    if let Some(before) = &gap {
                        before.clone()
                    } else if line_index == 0 && gaps == 0 {
                        Break::Block
                    } else {
                        Break::Hard
                    }
                } else if let Some(prev) = previous.filter(|p| *p < byte) {
                    Break::Space(line.text[prev..byte].into())
                } else {
                    Break::Soft
                };
                let next = last.map_or(byte, |s| s.logical_end);
                previous = Some(next);
                let start = if line.diff_gap && byte > range.start {
                    super::read::diff_continuation(byte, range.start, &mut before)
                } else {
                    byte
                };
                row.read = Some(ReadLine {
                    original: line.original.map(|offset| offset + byte),
                    skip,
                    end,
                    diff_gap: line.diff_gap && byte == range.start,
                    start: TextPoint { part, byte: start },
                    before,
                    source: exact.map(|(seq, start)| Origin {
                        seq,
                        bytes: start + byte..start + next,
                    }),
                });
            }
            base = exact.and_then(|(_, start)| {
                let end = start + line.text.len();
                message?.1.get(end..)?.starts_with('\n').then_some(end + 1)
            });
            rows.extend(produced);
            line_spans.push((line_start, rows.len().saturating_sub(line_start)));
        }
        blocks.push(BlockSpan {
            id: block.id,
            start,
            end: rows.len(),
            line_spans,
        });
    }
    if let Some(source) = source {
        rows.extend(source.map(|_| ReaderRow {
            read: None,
            line: Line::default(),
            block: None,
            block_line: 0,
            segments: Vec::new(),
        }));
    }
    (rows, blocks)
}

/// Wrap one logical line through the shared grapheme-aware wrapper, then map
/// every physical row's visible bytes back to the logical line. The mapping is
/// shared by search and free selection.
fn wrap_reader_line(line: &ReaderLine, width: usize, literal: bool) -> Vec<ReaderRow> {
    let wrapped = if literal {
        super::wrap_plain(&line.text, width, body_style())
    } else if let Some(range) = &line.content
        && range.start > 0
        && line.text[..range.start].trim().is_empty()
        && line.text[range.clone()].starts_with(char::is_whitespace)
    {
        super::wrap_plain(&line.text, width, line.line.spans.last().unwrap().style)
    } else {
        crate::tui::wrap_markdown_line(&line.line, width, line.code)
    };
    if wrapped.is_empty() {
        return Vec::new();
    }
    let logical: Vec<(usize, &str)> = line.text.grapheme_indices(true).collect();
    let mut cursor = 0usize;
    let mut rows = Vec::with_capacity(wrapped.len());
    for physical in wrapped {
        let text = line_text(&physical);
        let mut segments = Vec::new();
        let mut local_start = 0usize;
        for grapheme in text.graphemes(true) {
            while cursor < logical.len()
                && logical[cursor].1 != grapheme
                && logical[cursor].1.chars().all(char::is_whitespace)
            {
                cursor += 1;
            }
            if cursor < logical.len() && logical[cursor].1 == grapheme {
                let (start, _) = logical[cursor];
                let end = start + grapheme.len();
                segments.push(RowSegment {
                    logical_start: start,
                    logical_end: end,
                    local_start,
                });
                cursor += 1;
            }
            local_start += grapheme.len();
        }
        rows.push(ReaderRow {
            read: None,
            line: physical,
            block: None,
            block_line: 0,
            segments,
        });
    }
    // The wrapper trims trailing whitespace at a break; the final physical row
    // owns the remaining logical bytes for search only.
    rows
}

fn markdown_line(line: Line<'static>, thinking: bool) -> Line<'static> {
    if !thinking {
        return line;
    }
    let Line {
        spans,
        style,
        alignment,
    } = line;
    let mut out = Line::from(
        spans
            .into_iter()
            .map(crate::tui::widgets::thinking_span)
            .collect::<Vec<Span<'static>>>(),
    );
    out.style = style;
    out.alignment = alignment;
    out
}

fn source_line_of(starts: &[usize], byte: usize) -> usize {
    starts
        .partition_point(|start| *start <= byte)
        .saturating_sub(1)
}

pub(super) fn source_line_starts(text: &str) -> Vec<usize> {
    let mut starts = vec![0usize];
    for (index, byte) in text.bytes().enumerate() {
        if byte == b'\n' {
            starts.push(index + 1);
        }
    }
    starts
}

fn line_text(line: &Line<'static>) -> String {
    line.spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect()
}

fn hash_text(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

fn make_id(tag: u64, parts: &[u64]) -> u64 {
    let mut hasher = DefaultHasher::new();
    tag.hash(&mut hasher);
    for part in parts {
        part.hash(&mut hasher);
    }
    hasher.finish()
}

#[test]
fn search_tracks_the_occurrence_and_copy_block() {
    let mut reader = Reader::markdown("# Intro\n\n## 步骤一\n\n中文 echo echo\n\nfinal echo");
    reader.lines(60, 10);
    let press = |reader: &mut Reader, code| {
        reader.handle_key(&KeyEvent::new(code, KeyModifiers::NONE));
    };
    for ch in "/echo".chars() {
        press(&mut reader, KeyCode::Char(ch));
    }
    press(&mut reader, KeyCode::Enter);
    for (index, key) in [(1, 'n'), (2, 'n'), (3, 'n'), (1, 'N'), (3, 'N')] {
        let lines = reader.lines(60, 10);
        let expected = if index == 3 {
            "final echo"
        } else {
            "中文 echo echo"
        };
        assert_eq!(reader.selected_block_text().unwrap().trim(), expected);
        assert!(
            lines[1]
                .to_string()
                .contains(&format!("{index}/3 · 步骤一"))
        );
        let hits: Vec<_> = lines
            .iter()
            .skip(2)
            .flat_map(|l| &l.spans)
            .filter(|s| s.content == "echo")
            .collect();
        assert_eq!(hits.len(), 3);
        for (i, hit) in hits.iter().enumerate() {
            assert_eq!(
                hit.style.add_modifier.contains(Modifier::BOLD),
                i + 1 == index
            );
        }
        press(&mut reader, KeyCode::Char(key));
    }
}

#[test]
fn wrapped_current_hit_survives_width_and_height_changes() {
    let mut reader =
        Reader::markdown("## 步骤二\n\nfirst\n\nsecond\n\n第三行\n\n中文甲乙丙丁戊己庚辛\n\ntail");
    reader.lines(60, 20);
    for ch in "/甲乙丙丁戊己庚辛".chars() {
        reader.handle_key(&KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
    }
    reader.handle_key(&KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    for (width, height) in [(60, 5), (12, 7), (12, 5), (60, 8)] {
        let rows = reader.lines(width, height);
        let matched: String = rows
            .iter()
            .skip(reader.fixed_rows())
            .flat_map(|line| &line.spans)
            .filter(|span| {
                span.style
                    .add_modifier
                    .contains(Modifier::BOLD | Modifier::UNDERLINED)
            })
            .map(|span| span.content.as_ref())
            .collect();
        assert_eq!(matched, "甲乙丙丁戊己庚辛", "{width}x{height}");
    }
}

#[test]
fn free_reader_tracks_summary_and_detached_wraps_without_chrome() {
    use crate::tui::selection::Reading;
    for summary in [false, true] {
        let body = "  中e\u{301} 123456789\n\n  中e\u{301} 123456789";
        let mut source = ReaderSource::detached("not selectable", body);
        if summary {
            source.summary = Some(SummaryHeader {
                clock: String::new(),
                price_tokens: None,
            });
        }
        let mut reader = Reader::new(source);
        for width in [12, 60, 12] {
            let lines = reader.lines(width, 24);
            let area = reader.read_area(ratatui::layout::Rect::new(3, 4, width as u16, 24));
            assert!(area.y > 4);
            let layout = reader.read_layout();
            let mut doc = Reading::default();
            doc.observe(layout).unwrap();
            let span =
                layout.runs.first().unwrap().span.start..layout.runs.last().unwrap().span.end;
            let excerpt = doc.extract(&span).unwrap();
            assert_eq!(&*excerpt.text, body, "{lines:?}");
            assert!(excerpt.source.is_none());
            assert!(
                layout.runs.iter().all(
                    |r| r.cells.start >= selection::MARKER_GUTTER as u16 && r.row < area.height
                )
            );
        }
    }
}

#[test]
fn refreshed_reader_preserves_attachment_body_spacing() {
    use crate::dto::{PresentationEvent, kind};
    use serde_json::json;

    let mut model = crate::tui::TimelineModel::new();
    let tail = "\n  indented line\n\n\nthird para";
    model.apply(&PresentationEvent::new(
        8,
        kind::USER_MESSAGE,
        json!({
            "content":format!("[Image 1]{tail}"),
            "raw":{"content":[{"type":"image","attachment":{"name":"pic.png"}},{"type":"text","text":tail}]}
        }),
    ));
    let node = model.fullscreen_mut().nodes().last().unwrap();
    let source = |version| reader_source_for_node(node, "", version, 0, false, false);
    let mut reader = Reader::new(source(1));
    reader.lines(40, 20);
    reader.update_source(source(2));
    let rows: Vec<_> = reader.lines(40, 20).iter().map(line_text).collect();
    let first = rows
        .iter()
        .position(|row| row.contains("[Image 1]"))
        .unwrap();
    assert!(rows[first + 1].contains("▎   indented line"), "{rows:?}");
    assert!(rows[first + 4].contains("third para"), "{rows:?}");
}

#[test]
fn free_reader_freezes_unseen_lines_and_rejects_replaced_text() {
    use crate::tui::selection::{Invalidated, Reading};
    let original = (1..=64)
        .map(|n| format!("line {n}"))
        .collect::<Vec<_>>()
        .join("\n");
    for width in [14, 82] {
        let mut reader = Reader::new(ReaderSource::detached("title", &original));
        reader.lines(width, 8);
        let mut doc = Reading::default();
        doc.observe(reader.read_layout()).unwrap();
        let first = reader.read_layout().runs[0].span.start;
        reader.update_source(ReaderSource::detached(
            "title",
            format!("{original} more\nextra"),
        ));
        loop {
            reader.lines(width, 8);
            doc.observe(reader.read_layout()).unwrap();
            if !reader.scroll_by(1) {
                break;
            }
        }
        let last = reader.read_layout().runs.last().unwrap().span.end;
        assert_eq!(&*doc.extract(&(first..last)).unwrap().text, original);
        reader.update_source(ReaderSource::detached(
            "title",
            original.replace("line 2\n", "other\n"),
        ));
        reader.lines(width, 8);
        assert_eq!(doc.observe(reader.read_layout()), Err(Invalidated));
    }
}

#[test]
fn markdown_code_layout_keeps_indentation_across_wraps() {
    use crate::tui::selection::Reading;
    let mut reader = Reader::markdown("```rust\n  first\n\n    second 中e\u{301}  end\n```");
    for width in [60, 12] {
        let lines = reader.lines(width, 24);
        let layout = reader.read_layout();
        let mut doc = Reading::default();
        doc.observe(layout).unwrap();
        let span = layout.runs.first().unwrap().span.start..layout.runs.last().unwrap().span.end;
        assert_eq!(
            &*doc.extract(&span).unwrap().text,
            "  first\n\n    second 中e\u{301}  end",
            "{lines:?}"
        );
    }
}
