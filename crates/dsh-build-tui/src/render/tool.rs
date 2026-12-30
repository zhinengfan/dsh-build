//! Rendering for DSH-presented tool calls and results.
//!
//! ONE compact-card grammar shared by the Fullscreen timeline, the
//! reader and Minimal.  The presenter's `card`/`kind` and real view
//! fields decide the action/object title; the card shape decides the preview
//! budget (terminal 2/3, read 5/3, other 7/8). hierarchy is relative to
//! the ACTUAL title text column: subordinate rows start two display columns
//! after the title text (X+2), so a caller-owned disclosure prefix shifts the
//! whole subordinate block with the title instead of silently collapsing the
//! hierarchy.  Nothing width-dependent is stored on the node: every row is
//! re-derived from the current `(view, facts, width)` at render time, so
//! resize recalculates the real omission count.  Copy sources remain the node
//! body / primary copy — the indent and omission hint are render chrome only.

mod card;
mod detail;
mod receipt;
mod title;
pub(crate) use receipt::{PatchCard, patch_card};

use ratatui::style::Style;
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

/// Extra display columns between the title text column (X) and every
/// subordinate row (result body, chrome, omission hint): the X+2 offset.
const SUBORDINATE_INDENT: usize = 2;

/// Fullscreen timeline disclosure prefixes. The glyph plus one space is
/// chrome owned by the caller; the title text starts after it, so the shared
/// renderer derives X from `display_width(prefix)` and offsets subordinate
/// rows by X+2. Both states use the same one-column glyph, so they are
/// interchangeable for geometry.
pub(crate) const FS_TOOL_PREFIX_COLLAPSED: &str = "▸ ";
pub(crate) const FS_TOOL_PREFIX_EXPANDED: &str = "▾ ";

/// Leading cell for one tool card. While the host says the call is still
/// running, the dynamic dot occupies the old disclosure triangle's cell and
/// remains that row's expand/collapse entry (click and the existing keyboard
/// path are unchanged). Once the host settles the call, the disclosure arrow
/// returns and the title carries the static result face. The dot and the
/// arrows all occupy the same two display columns, so the title never shifts
/// as the state changes.
pub(crate) fn fullscreen_tool_prefix(settled: bool, collapsed: bool) -> String {
    if settled {
        if collapsed {
            "• ".to_string()
        } else {
            FS_TOOL_PREFIX_EXPANDED.to_string()
        }
    } else {
        format!("{} ", crate::status_symbols::running())
    }
}

/// 带语义样式的 Fullscreen 工具前缀：运行中用 Focus 蓝，失败用 Error 红，
/// 已完成折叠态用静默圆点 •，展开态用中性 chevron ▾。
pub(crate) fn fullscreen_tool_prefix_span(
    settled: bool,
    collapsed: bool,
    failed: bool,
) -> Span<'static> {
    let text = if settled && failed {
        "✗ ".to_string()
    } else {
        fullscreen_tool_prefix(settled, collapsed)
    };
    let style = if !settled {
        crate::theme::focus()
    } else if failed {
        error_style()
    } else if collapsed {
        crate::theme::dot_silent()
    } else {
        crate::theme::chevron()
    };
    Span::styled(text, style)
}

fn display_width(text: &str) -> usize {
    UnicodeWidthStr::width(text)
}

fn prefix_display_width(prefix: Option<&Span<'static>>) -> usize {
    prefix.map_or(0, |span| display_width(span.content.as_ref()))
}

/// The title text column (X) for a caller-owned prefix.
fn title_text_column(prefix: Option<&Span<'static>>) -> usize {
    prefix_display_width(prefix)
}

/// First display column of the subordinate rows (X+2).
fn subordinate_column(prefix: Option<&Span<'static>>) -> usize {
    title_text_column(prefix).saturating_add(SUBORDINATE_INDENT)
}

/// The Fullscreen timeline card's subordinate column, derived from the ONE
/// disclosure-prefix definition above. Used by the row estimate so layout and
/// rendering cannot drift.
pub(crate) fn fullscreen_card_subordinate_column() -> usize {
    display_width(FS_TOOL_PREFIX_EXPANDED).saturating_add(SUBORDINATE_INDENT)
}

use crate::blocks::LiveTool;
use crate::i18n::{k, tr, tw};
use crate::tui::wrap_line;

use self::card::body_rows;
pub(crate) use self::card::{CardBodyKind, CardRow, file_change_detail_rows};
use self::title::title_line;

pub(crate) use self::title::{
    FileChangeEntry, FileChangeFacts, FileChangeKind, FileDiffLine, PatchRow, aligned_tool_row,
    aligned_tool_row_structured, derive_status, derive_title, derive_title_with_facts,
    display_path_for, extract_file_change_facts, fit, parse_raw_result_json, patch_receipt,
    raw_result_covers_preview_text, raw_result_debug_text, raw_result_plain_text, stopped_status,
    tool_return_text,
};

pub(crate) use self::title::single_line;

pub(crate) use detail::{
    ToolDetailFacts, ToolDetailSection, ToolDetailTone, detail_sections, duration_text,
    split_source_lines,
};

/// Presentation modes, selected by the DTO shape (never by tool name).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ToolDisplay {
    Collapsed,
    Preview,
    Expanded,
}

/// Where the compact card is rendered. Minimal has no in-place fold: a
/// collapsed card offers the real `/expand` reprint entry instead of a fake
/// popup; Fullscreen's preview hint names `Enter`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ToolTarget {
    Fullscreen,
    Minimal,
}

/// Everything the compact card needs. All facts are borrowed from the
/// presentation node / DTO; none is invented.
pub(crate) struct ToolFacts<'a> {
    pub(crate) view: Option<&'a serde_json::Value>,
    pub(crate) fallback_name: &'a str,
    pub(crate) presenter_title: &'a str,
    /// The node's semantic body (generic fallback when no presenter view).
    pub(crate) body: &'a str,
    pub(crate) settled: bool,
    pub(crate) failed: bool,
    /// typed interrupted fact retained on the node; never recovered from
    /// the localized title text.
    pub(crate) unfinished: bool,
    pub(crate) reason: Option<&'a str>,
    pub(crate) promoted_job: Option<&'a str>,
    pub(crate) execution_rows: &'a [String],
    pub(crate) raw_arguments: Option<&'a str>,
    pub(crate) result_meta: Option<&'a serde_json::Value>,
    pub(crate) raw_result: Option<&'a serde_json::Value>,
    pub(crate) result_is_error: Option<bool>,
    pub(crate) working_dir: Option<&'a str>,
    pub(crate) error_name: Option<&'a str>,
    pub(crate) error_code: Option<&'a str>,
    pub(crate) started_at: Option<f64>,
    pub(crate) finished_at: Option<f64>,
    pub(crate) show_timing: bool,
}

/// The rendered card: exactly one physical title row plus the following
/// chrome/body rows. Callers put the title wherever their surface needs it.
#[derive(Debug, Clone)]
pub(crate) struct ToolCard {
    pub(crate) read: crate::fullscreen::read::ReadRows,
    pub(crate) title: Line<'static>,
    pub(crate) lines: Vec<Line<'static>>,
    chrome_len: usize,
    pub(crate) body_kind: CardBodyKind,
}

impl ToolCard {
    /// Drop the card's rendered body rows while keeping title and chrome rows.
    pub(crate) fn clear_body(&mut self) {
        self.lines.truncate(self.chrome_len);
        self.read.truncate(1 + self.chrome_len);
        self.body_kind = CardBodyKind::None;
    }

    pub(crate) fn into_lines(self) -> Vec<Line<'static>> {
        let mut lines = Vec::with_capacity(self.lines.len() + 1);
        lines.push(self.title);
        lines.extend(self.lines);
        lines
    }
}

fn palette() -> &'static crate::theme::Palette {
    crate::theme::palette()
}

pub(crate) fn body_style() -> Style {
    Style::default().fg(palette().tool_body)
}

pub(crate) fn aux_style() -> Style {
    crate::theme::muted()
}

pub(crate) fn detail_value_style(tone: ToolDetailTone) -> Style {
    match tone {
        ToolDetailTone::Body => body_style(),
        ToolDetailTone::Aux => aux_style(),
        ToolDetailTone::Error => error_style(),
    }
}

pub(crate) fn object_style() -> Style {
    Style::default().fg(palette().tool_object)
}

fn error_style() -> Style {
    Style::default().fg(palette().accent_error)
}

/// The default in-place state for every model tool call: one action title.
/// Result bodies appear only after an explicit expansion (`/expand` in
/// Minimal, the fold key in Fullscreen, Enter in the reader). /.
pub(crate) fn default_tool_display() -> ToolDisplay {
    ToolDisplay::Collapsed
}

/// presenter categories that may be treated as one browse run. The
/// category comes from the presenter's card/kind, never from a tool-name table.
pub(crate) fn tool_view_is_aggregatable(view: &serde_json::Value) -> bool {
    let card = view.get("card").and_then(|value| value.as_str());
    let kind = view.get("kind").and_then(|value| value.as_str());
    matches!(card, Some("read" | "search" | "list"))
        || matches!(kind, Some("read" | "search" | "list"))
}

/// the presenter's visible text document for the generic card shape.
/// This is the ONE extraction used by the generic render arm and by the node
/// body/copy, so rendering, the reader detail and copy cannot drift.
pub(crate) fn presented_document(view: &serde_json::Value) -> Option<String> {
    if let Some(content) = view.get("content").and_then(|value| value.as_array()) {
        let mut document = String::new();
        let mut any = false;
        for block in content {
            let Some(text) = block.get("text").and_then(|value| value.as_str()) else {
                continue;
            };
            if text.is_empty() {
                continue;
            }
            if any && !document.ends_with('\n') {
                document.push('\n');
            }
            document.push_str(text);
            any = true;
        }
        return any.then_some(document);
    }
    view.get("text")
        .and_then(|value| value.as_str())
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

/// The pending-call line for one live tool. It uses the same title/status
/// grammar as a settled card, including the explicit “运行中” text.
pub(crate) fn tool_call_line(tool: &LiveTool, width: usize) -> Line<'static> {
    let presenter = tool
        .view
        .as_ref()
        .and_then(|view| view.get("title"))
        .and_then(|value| value.as_str())
        .unwrap_or(&tool.name);
    let facts = ToolFacts {
        view: tool.view.as_ref(),
        fallback_name: &tool.name,
        presenter_title: presenter,
        body: "",
        settled: false,
        failed: false,
        unfinished: false,
        reason: None,
        promoted_job: None,
        execution_rows: &[],
        raw_arguments: None,
        result_meta: None,
        raw_result: None,
        result_is_error: None,
        working_dir: None,
        error_name: None,
        error_code: None,
        started_at: None,
        finished_at: None,
        show_timing: false,
    };
    tool_card(
        &facts,
        width,
        ToolDisplay::Collapsed,
        ToolTarget::Fullscreen,
        Some(Span::styled(
            fullscreen_tool_prefix(false, true),
            aux_style(),
        )),
    )
    .title
}

/// Build one compact tool card. `prefix` is the caller-owned disclosure glyph
/// (its display width is excluded from the one-row title budget).
pub(crate) fn tool_card(
    facts: &ToolFacts<'_>,
    width: usize,
    display: ToolDisplay,
    target: ToolTarget,
    prefix: Option<Span<'static>>,
) -> ToolCard {
    let status = derive_status(facts);
    tool_card_with_status(facts, width, display, target, prefix, status.as_ref())
}

pub(crate) fn tool_card_with_status(
    facts: &ToolFacts<'_>,
    width: usize,
    display: ToolDisplay,
    target: ToolTarget,
    prefix: Option<Span<'static>>,
    status: Option<&title::ToolStatus>,
) -> ToolCard {
    let width = width.max(1);
    let view = facts.view;
    let title = derive_title_with_facts(
        view,
        facts.presenter_title,
        facts.fallback_name,
        facts.raw_arguments,
        facts.result_meta,
        facts.raw_result,
        facts.settled,
        facts.failed,
        facts.result_is_error,
        facts.working_dir,
    );
    let timing = facts
        .show_timing
        .then(|| duration_text(facts.started_at, facts.finished_at))
        .flatten();
    let has_prefix = prefix.is_some();
    let body_column = subordinate_column(prefix.as_ref()).min(width.saturating_sub(1));
    let inner = width.saturating_sub(body_column).max(1);
    let rendered = title_line(&title, status, timing.as_deref(), width, prefix);

    let mut read = crate::fullscreen::read::ReadRows::default();
    if title.command
        && let Some(row) = rendered.object
    {
        read.put(0, row);
    }
    let lines = tool_chrome_lines(&mut read, facts, inner, body_column, target);
    let chrome_len = lines.len();
    let (body, body_kind) = tool_body_lines_at(facts, inner, body_column, display, target);
    let mut body = body
        .into_iter()
        .enumerate()
        .map(|(i, row)| {
            if let Some(slice) = row.read {
                read.put(1 + chrome_len + i, slice);
            }
            row.line
        })
        .collect::<Vec<_>>();
    if has_prefix
        && lines.is_empty()
        && body_column >= 2
        && let Some(first) = body.first_mut()
        && let Some(lead) = first.spans.first_mut()
        && lead.content.as_ref().starts_with("  ")
        && lead.content.as_ref().trim().is_empty()
    {
        let remaining = lead.content.len().saturating_sub(2);
        *lead = Span::raw(" ".repeat(remaining));
        read.prefix(1, "└ ".len() - 2);
        first
            .spans
            .insert(1, Span::styled("└ ", crate::theme::chevron()));
    }
    ToolCard {
        read,
        title: rendered.line,
        lines: body.into_iter().fold(lines, |mut out, line| {
            out.push(line);
            out
        }),
        chrome_len,
        body_kind,
    }
}

pub(crate) fn tool_http_failure_code(view: Option<&serde_json::Value>) -> Option<u64> {
    let view = view?;
    if view.get("card").and_then(|value| value.as_str()) != Some("web")
        || view.get("kind").and_then(|value| value.as_str()) != Some("fetch")
    {
        return None;
    }
    view.get("statusCode")
        .and_then(|value| value.as_u64())
        .filter(|code| *code >= 400)
}

/// the ONE abnormal-outcome predicate shared by the folded card, the
/// reason row and the height estimate. `failed` is the host `isError` fact; a
/// presenter-declared terminal result whose real exit code is non-zero or whose
/// signal is non-empty is abnormal even though DSH deliberately reports a
/// non-zero exit as a non-error tool result. A successful command keeps no
/// failure chrome even when it wrote to stderr. A web fetch result with an HTTP
/// status code of 400 or higher is abnormal as well.
pub(crate) fn tool_status_is_abnormal(view: Option<&serde_json::Value>, failed: bool) -> bool {
    if failed || tool_http_failure_code(view).is_some() {
        return true;
    }
    view.is_some_and(|view| {
        view.get("card").and_then(|value| value.as_str()) == Some("terminal")
            && (view
                .get("exitCode")
                .and_then(|value| value.as_i64())
                .is_some_and(|code| code != 0)
                || view
                    .get("signal")
                    .and_then(|value| value.as_str())
                    .is_some_and(|signal| !signal.trim().is_empty()))
    })
}

/// Chrome rows that follow the title: one real abnormal reason (collapsed
/// included), derived job/status rows, and the promoted hint. All are UI
/// chrome and never part of copy. the result preview follows the title
/// directly; the presenter description stays in the Enter detail. `inner` is
/// the wrap budget AFTER the caller-owned `indent` display columns; both derive
/// from the title's actual text column.
fn tool_chrome_lines(
    read: &mut crate::fullscreen::read::ReadRows,
    facts: &ToolFacts<'_>,
    inner: usize,
    indent: usize,
    target: ToolTarget,
) -> Vec<Line<'static>> {
    let inner = inner.max(1);
    let mut lines: Vec<Line<'static>> = Vec::new();
    if tool_status_is_abnormal(facts.view, facts.failed)
        && let Some(reason) = facts
            .reason
            .map(str::trim)
            .filter(|reason| !reason.is_empty())
    {
        let reason = single_line(reason);
        let text = if target == ToolTarget::Fullscreen && inner + indent <= 48 {
            reason.clone()
        } else {
            tw!(k::TOOLS_FAILURE_REASON, "reason" => &reason)
        };
        if target == ToolTarget::Fullscreen {
            let branch = indent >= 2 && inner > 2;
            let budget = inner - 2 * usize::from(branch);
            let wrapped = wrap_line(&Line::styled(text.clone(), error_style()), budget);
            let content = text.len() - reason.len()..text.len();
            for (i, row) in crate::fullscreen::read::Row::wrapped(&text, &wrapped, None).enumerate()
            {
                if let Some(row) = row.within(content.clone()) {
                    read.put(1 + i, row);
                }
            }
            for (i, mut row) in wrapped.into_iter().enumerate() {
                let connector = if i == 0 { "└ " } else { "  " };
                read.prefix(i + 1, indent + if branch { connector.len() } else { 0 });
                if branch {
                    row.spans
                        .insert(0, Span::styled(connector, crate::theme::chevron()));
                }
                row.spans.insert(0, Span::raw(" ".repeat(indent)));
                lines.push(row);
            }
        } else if indent >= 2 {
            let reason_text = fit(&text, inner.saturating_sub(2).max(1));
            lines.push(Line::from(vec![
                Span::raw(" ".repeat(indent)),
                Span::styled("└ ", crate::theme::chevron()),
                Span::styled(reason_text, error_style()),
            ]));
        } else {
            push_one_line(&mut lines, indent, &fit(&text, inner), error_style());
        }
    }
    for row in facts.execution_rows {
        push_chrome(&mut lines, row, inner, indent, aux_style());
    }
    if let Some(job) = facts
        .promoted_job
        .map(str::trim)
        .filter(|job| !job.is_empty())
    {
        let text = tw!(k::TOOLS_PROMOTED_HINT, "job" => job);
        push_chrome(&mut lines, &text, inner, indent, aux_style());
    }
    lines
}

/// Reader logical-row projection: the same card body with one row per logical
/// source line, so the reader can wrap it at its own viewport width instead of
/// inheriting the card's pre-wrapped physical rows. Copy stays source-backed.
pub(crate) fn expanded_logical_rows(facts: &ToolFacts<'_>, width: usize) -> Vec<CardRow> {
    expanded_rows(facts, width, false)
}

fn expanded_rows(facts: &ToolFacts<'_>, width: usize, wrap: bool) -> Vec<CardRow> {
    let width = width.max(1);
    let indent = SUBORDINATE_INDENT.min(width.saturating_sub(1));
    let inner = width.saturating_sub(indent).max(1);
    body_rows(facts, inner, indent, wrap, false).0
}

/// The card body/preview rows after the title and chrome plus the rendered body
/// kind. `Collapsed` returns no result rows on Fullscreen (one compact title,
/// plus Minimal's real `/expand` entry); `Preview` applies the per-card
/// physical-row budget; `Expanded` shows the complete body.
fn tool_body_lines_at(
    facts: &ToolFacts<'_>,
    inner: usize,
    indent: usize,
    display: ToolDisplay,
    target: ToolTarget,
) -> (Vec<CardRow>, CardBodyKind) {
    let inner = inner.max(1);
    let plain = |line| CardRow {
        line,
        read: None,
        copy: None,
    };
    if display == ToolDisplay::Collapsed
        && let Some(history) = session_history(facts.view)
    {
        let mut lines = history_summary(history, inner, indent);
        if target == ToolTarget::Minimal {
            push_one_line(
                &mut lines,
                indent,
                &fit(tr(k::TOOL_MINIMAL_COLLAPSED), inner),
                aux_style(),
            );
        }
        return (lines.into_iter().map(plain).collect(), CardBodyKind::None);
    }
    if display != ToolDisplay::Expanded
        && let Some(lines) = todo_update_lines(
            facts.fallback_name,
            facts.settled && !facts.failed && !facts.unfinished,
            facts.raw_arguments,
            inner,
            indent,
        )
    {
        return (
            lines.into_iter().map(plain).collect(),
            CardBodyKind::Structured,
        );
    }
    let (mut body, kind) = body_rows(facts, inner, indent, true, target == ToolTarget::Fullscreen);
    if display == ToolDisplay::Collapsed {
        let mut lines = Vec::new();
        if target == ToolTarget::Minimal && !body.is_empty() {
            push_one_line(
                &mut lines,
                indent,
                &fit(tr(k::TOOL_MINIMAL_COLLAPSED), inner),
                aux_style(),
            );
        }
        return (lines.into_iter().map(plain).collect(), CardBodyKind::None);
    }
    if display == ToolDisplay::Preview && !card_is_search(facts.view) {
        body = preview_rows(body, facts, inner, target, indent);
    }
    let kind = if body.is_empty() {
        CardBodyKind::None
    } else {
        kind
    };
    (body, kind)
}

pub(crate) fn session_history(view: Option<&serde_json::Value>) -> Option<&serde_json::Value> {
    view?
        .get("sessionHistory")
        .filter(|value| value.is_object())
}

/// Compact excerpts are display-only. Expansion and the reader use the
/// original text blocks, including the host's visibility boundaries.
pub(crate) fn history_summary(
    history: &serde_json::Value,
    width: usize,
    indent: usize,
) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    if let Some(preview) = history["preview"].as_array() {
        for line in preview.iter().filter_map(serde_json::Value::as_str) {
            push_one_line(
                &mut lines,
                indent,
                &fit(&single_line(line), width),
                body_style(),
            );
        }
    }
    if let Some(notice) = history["notice"].as_str().filter(|text| !text.is_empty()) {
        push_chrome(&mut lines, notice, width, indent, crate::theme::warning());
    }
    lines
}

/// Successful todo_write replaces the entire list with the items from this
/// exact call. The host trims their content and rejects invalid lists before
/// recording a successful result. The current /todo state never enters this
/// card, so later replacements cannot change live or replayed history.
pub(crate) fn todo_update_lines(
    name: &str,
    successful: bool,
    arguments: Option<&str>,
    width: usize,
    indent: usize,
) -> Option<Vec<Line<'static>>> {
    if name != "todo_write" || !successful {
        return None;
    }
    #[derive(serde::Deserialize)]
    struct Arguments {
        todos: Vec<crate::work_surfaces::TodoItem>,
    }
    let arguments: Arguments = serde_json::from_str(arguments?).ok()?;
    let mut pending = 0;
    let mut active = 0;
    let mut done = 0;
    for item in &arguments.todos {
        match item.status.as_str() {
            "pending" => pending += 1,
            "in_progress" => active += 1,
            "completed" => done += 1,
            _ => return None,
        }
    }
    let counts = tw!(k::TODO_TITLE_FULL, "r" => active, "p" => pending, "d" => done);
    let count_text = if unicode_width::UnicodeWidthStr::width(counts.as_str()) <= width {
        counts
    } else {
        format!("▶{active} □{pending} ✓{done}")
    };
    let mut lines = Vec::new();
    push_one_line(&mut lines, indent, &fit(&count_text, width), aux_style());
    let items = arguments.todos.iter();
    let status = if active > 0 {
        "in_progress"
    } else if pending > 0 {
        "pending"
    } else {
        "completed"
    };
    let (glyph, glyph_style, text_style) = match status {
        "in_progress" => (
            crate::status_symbols::glyph(crate::status_symbols::IN_PROGRESS),
            crate::theme::warning(),
            crate::theme::primary_text(),
        ),
        "pending" => (
            " ",
            crate::theme::secondary_text(),
            crate::theme::secondary_text(),
        ),
        _ => (
            crate::status_symbols::glyph(crate::status_symbols::COMPLETED),
            crate::theme::dim_style(),
            crate::theme::dim_style(),
        ),
    };
    for item in items.filter(|item| item.status == status).take(2) {
        let content = fit(
            &single_line(item.content.trim()),
            width.saturating_sub(4).max(1),
        );
        lines.push(Line::from(vec![
            Span::raw(" ".repeat(indent)),
            Span::styled(format!("[{glyph}] "), glyph_style),
            Span::styled(content, text_style),
        ]));
    }
    Some(lines)
}

/// the ONE card-shape classifier and physical-row budget, shared by the
/// renderer and the pre-materialization height estimate so they cannot drift.
pub(crate) fn card_is_search(view: Option<&serde_json::Value>) -> bool {
    view.and_then(|view| view.get("card"))
        .and_then(|value| value.as_str())
        == Some("search")
        || session_history(view).is_some_and(|history| history["preview"].is_array())
}

/// The per-card preview budget. Terminal/read/search keep their established
/// shape; terminal gains 's first-2/last-3 rule. Other cards keep the
/// existing 7+8 physical-row contract. The search card has only collapsed/full
/// states (no secondary budget).
pub(crate) fn preview_budget(view: Option<&serde_json::Value>) -> (usize, usize) {
    match view
        .and_then(|view| view.get("card"))
        .and_then(|value| value.as_str())
    {
        Some("terminal") => (2, 3),
        Some("read") => (5, 3),
        _ => (7, 8),
    }
}

fn preview_rows(
    mut body: Vec<CardRow>,
    facts: &ToolFacts<'_>,
    inner: usize,
    target: ToolTarget,
    indent: usize,
) -> Vec<CardRow> {
    let (first, last) = preview_budget(facts.view);
    if body.len() <= first + last {
        return body;
    }
    let hidden = body.len() - first - last;
    let mut tail = body.split_off(body.len() - last);
    body.truncate(first);
    let hint = match target {
        ToolTarget::Fullscreen if facts.fallback_name == "apply_patch" => {
            tw!(k::PATCH_OMITTED, "n" => hidden)
        }
        ToolTarget::Fullscreen => tw!(k::TOOL_PREVIEW_HINT, "n" => hidden),
        ToolTarget::Minimal => tw!(k::TOOL_MINIMAL_HINT, "n" => hidden),
    };
    card::push_chrome(&mut body, &hint, inner, indent, aux_style(), true);
    if let Some(read) = tail.first_mut().and_then(|row| row.read.as_mut()) {
        read.after_gap();
    }
    body.extend(tail);
    body
}

fn push_chrome(
    lines: &mut Vec<Line<'static>>,
    text: &str,
    inner: usize,
    indent: usize,
    style: Style,
) {
    let rows = wrap_line(&Line::from(Span::styled(text.to_string(), style)), inner);
    for row in rows {
        push_indented(lines, indent, row);
    }
}

fn push_one_line(lines: &mut Vec<Line<'static>>, indent: usize, text: &str, style: Style) {
    lines.push(Line::from(vec![
        Span::raw(" ".repeat(indent)),
        Span::styled(text.to_string(), style),
    ]));
}

pub(super) fn push_indented(lines: &mut Vec<Line<'static>>, indent: usize, row: Line<'static>) {
    let mut spans = Vec::with_capacity(row.spans.len() + 1);
    spans.push(Span::raw(" ".repeat(indent)));
    spans.extend(row.spans);
    lines.push(Line::from(spans));
}

/// True when the card has more physical rows than its default display.
pub(crate) fn tool_view_is_expandable(view: &serde_json::Value, name: &str, width: usize) -> bool {
    let facts = ToolFacts {
        view: Some(view),
        fallback_name: name,
        presenter_title: view
            .get("title")
            .and_then(|value| value.as_str())
            .unwrap_or(name),
        body: "",
        settled: true,
        failed: false,
        unfinished: false,
        reason: None,
        promoted_job: None,
        execution_rows: &[],
        raw_arguments: None,
        result_meta: None,
        raw_result: None,
        result_is_error: Some(false),
        working_dir: None,
        error_name: None,
        error_code: None,
        started_at: None,
        finished_at: None,
        show_timing: false,
    };
    let preview = tool_card(
        &facts,
        width,
        default_tool_display(),
        ToolTarget::Minimal,
        None,
    )
    .into_lines();
    let full = tool_card(
        &facts,
        width,
        ToolDisplay::Expanded,
        ToolTarget::Minimal,
        None,
    )
    .into_lines();
    preview != full
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn facts<'a>(view: &'a serde_json::Value, title: &'a str, body: &'a str) -> ToolFacts<'a> {
        ToolFacts {
            view: Some(view),
            fallback_name: "tool",
            presenter_title: title,
            body,
            settled: true,
            failed: false,
            unfinished: false,
            reason: None,
            promoted_job: None,
            execution_rows: &[],
            raw_arguments: None,
            result_meta: None,
            raw_result: None,
            result_is_error: Some(false),
            working_dir: None,
            error_name: None,
            error_code: None,
            started_at: None,
            finished_at: None,
            show_timing: false,
        }
    }

    fn text(lines: &[Line<'static>]) -> String {
        lines
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn terminal_output(rows: usize) -> String {
        (0..rows)
            .map(|index| format!("line-{index:02}"))
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn terminal_preview_keeps_two_then_three_and_counts_real_rows() {
        let view = json!({"card":"terminal","title":"pnpm test","output":terminal_output(12)});
        let f = facts(&view, "pnpm test", "");
        let card = tool_card(&f, 80, ToolDisplay::Preview, ToolTarget::Fullscreen, None);
        let rendered = text(&card.lines);
        assert!(rendered.contains("line-00"));
        assert!(rendered.contains("line-11"));
        assert!(!rendered.contains("line-02"), "{rendered}");
        assert!(
            rendered.contains("省略 7 行 · Enter 查看详情"),
            "{rendered}"
        );
        assert_eq!(
            card.lines
                .iter()
                .filter(|line| line.to_string().contains("line-"))
                .count(),
            5
        );
    }

    #[test]
    fn four_line_terminal_output_is_fully_visible() {
        let view = json!({"card":"terminal","title":"four","output":terminal_output(4)});
        let f = facts(&view, "four", "");
        let card = tool_card(&f, 80, ToolDisplay::Preview, ToolTarget::Fullscreen, None);
        let rendered = text(&card.lines);
        for index in 0..4 {
            assert!(rendered.contains(&format!("line-{index:02}")), "{rendered}");
        }
    }

    #[test]
    fn read_preview_keeps_five_then_three() {
        let lines: Vec<_> = (0..12)
            .map(|index| json!({"number":index + 1,"text":format!("row-{index:02}")}))
            .collect();
        let view = json!({"card":"read","path":"src/a.ts","lines":lines});
        let f = facts(&view, "Read src/a.ts", "");
        let card = tool_card(&f, 80, ToolDisplay::Preview, ToolTarget::Fullscreen, None);
        let rendered = text(&card.lines);
        assert!(rendered.contains("row-00") && rendered.contains("row-11"));
        assert!(!rendered.contains("row-05"), "{rendered}");
        assert!(rendered.contains("省略 4 行"), "{rendered}");
    }

    #[test]
    fn search_has_only_collapsed_and_full_states() {
        let files: Vec<_> = (0..3)
            .map(|file| {
                json!({"path":format!("file-{file}"),"matches":(0..10).map(|m|json!({"lineNumber":m,"line":format!("M-{m:02}")})).collect::<Vec<_>>()})
            })
            .collect();
        let view = json!({"card":"search","files":files,"total":30});
        let f = facts(&view, "Grep M", "");
        let preview = tool_card(&f, 80, ToolDisplay::Preview, ToolTarget::Fullscreen, None);
        let full = tool_card(&f, 80, ToolDisplay::Expanded, ToolTarget::Fullscreen, None);
        assert_eq!(preview.lines, full.lines);
    }

    #[test]
    fn model_history_minimal_marks_partial_results_in_text_and_reprints_the_original() {
        let raw =
            "Session search results (1):\n\n1. Session session-abcd1234 — 重试\n   Snippet: 预算";
        let title = "检索过往会话 · 命中 1 条";
        let view = json!({
            "card":"generic","kind":"other","title":title,
            "sessionHistory":{
                "preview":["2026-06-20 · abcd1234 · 重试","12:30:04.000Z · prompt · 预算"],
                "notice":"索引未齐，可能有遗漏 · 已达上限，请缩小条件"
            },
            "content":[{"type":"text","text":raw}]
        });
        let f = facts(&view, title, raw);
        for width in [32, 88] {
            let compact = tool_card(&f, width, ToolDisplay::Collapsed, ToolTarget::Minimal, None);
            let rendered = text(&compact.lines);
            assert!(
                compact.lines.iter().all(|line| line.width() <= width),
                "{rendered}"
            );
            for token in [
                "abcd1234",
                "12:30:04.000Z",
                "索引未齐",
                "缩小条件",
                "/expand",
            ] {
                assert!(rendered.contains(token), "{rendered}");
            }
        }
        let full = tool_card(&f, 88, ToolDisplay::Expanded, ToolTarget::Minimal, None);
        let rendered = text(&full.lines);
        assert_eq!(
            rendered.matches("session-abcd1234").count(),
            1,
            "{rendered}"
        );
        assert!(rendered.contains("Snippet: 预算"), "{rendered}");
    }

    #[test]
    fn title_is_one_safe_row_with_ellipsis_and_detail_keeps_full_text() {
        let long = format!("执行\n{}\n\"quoted\" 👩‍💻", "很长的中文标题".repeat(20));
        let view = json!({"card":"generic","title":long,"content":[{"type":"text","text":"body"}]});
        let f = facts(&view, &long, "");
        let card = tool_card(&f, 40, ToolDisplay::Collapsed, ToolTarget::Fullscreen, None);
        let title = card.title.to_string();
        assert!(!title.contains('\n'), "{title:?}");
        assert!(title.contains('…'), "{title:?}");
        assert!(unicode_width::UnicodeWidthStr::width(title.as_str()) <= 40);
    }

    #[test]
    fn body_and_continuations_start_two_columns_after_the_block_baseline() {
        let long = format!("{}END", "x".repeat(200));
        let view = json!({"card":"terminal","title":"run","output":long});
        let f = facts(&view, "run", "");
        let card = tool_card(&f, 40, ToolDisplay::Preview, ToolTarget::Fullscreen, None);
        let body = &card.lines[0..];
        assert!(
            body.iter().all(|line| line.to_string().starts_with("  ")),
            "{body:?}"
        );
    }

    #[test]
    fn collapsed_success_has_no_description_exit_or_counts() {
        let view =
            json!({"card":"terminal","title":"run","output":"x","exitCode":0,"description":"why"});
        let mut f = facts(&view, "run", "x");
        f.reason = Some("ignored");
        let card = tool_card(&f, 80, ToolDisplay::Collapsed, ToolTarget::Fullscreen, None);
        let rendered = text(&card.into_lines());
        assert!(!rendered.contains("exit 0"), "{rendered}");
        assert!(!rendered.contains("why"), "{rendered}");
        assert!(!rendered.contains("隐藏"), "{rendered}");
        assert_eq!(rendered.lines().count(), 1, "{rendered}");
    }

    #[test]
    fn failed_card_keeps_one_short_reason_row() {
        let view = json!({"card":"generic","title":"mystery.tool","content":[{"type":"text","text":"real failure text"}]});
        let mut f = facts(&view, "mystery.tool", "");
        f.failed = true;
        f.reason = Some("real failure text");
        let card = tool_card(&f, 80, ToolDisplay::Collapsed, ToolTarget::Fullscreen, None);
        let rendered = text(&card.into_lines());
        assert!(rendered.contains("失败"), "{rendered}");
        assert!(rendered.contains("原因"), "{rendered}");
        assert_eq!(rendered.lines().count(), 2, "{rendered}");
    }

    #[test]
    fn nonzero_exit_and_cancel_are_visible_text() {
        let view = json!({"card":"terminal","title":"run","output":"x","exitCode":3});
        let f = facts(&view, "run", "x");
        let card = tool_card(&f, 80, ToolDisplay::Collapsed, ToolTarget::Fullscreen, None);
        assert!(card.title.to_string().contains("exit 3"));

        let cancelled_view = json!({"card":"terminal","title":"run","output":"","signal":"SIGINT"});
        let mut cancelled = facts(&cancelled_view, "run", "");
        cancelled.failed = true;
        cancelled.reason = Some("cancelled by user");
        let card = tool_card(
            &cancelled,
            80,
            ToolDisplay::Collapsed,
            ToolTarget::Fullscreen,
            None,
        );
        let rendered = text(&card.into_lines());
        assert!(rendered.contains("已取消"), "{rendered}");
        assert!(rendered.contains("SIGINT"), "{rendered}");
    }

    #[test]
    fn tool_styles_use_readable_terminal_roles() {
        use ratatui::style::{Color, Modifier};
        let view = json!({"card":"terminal","title":"run","output":"line\nline\nline\nline\nline\nline\nline\nline\nline"});
        let mut f = facts(&view, "run", "line");
        f.show_timing = true;
        f.started_at = Some(0.0);
        f.finished_at = Some(1_500.0);
        let card = tool_card(
            &f,
            40,
            ToolDisplay::Preview,
            ToolTarget::Fullscreen,
            Some(Span::styled("▸ ", aux_style())),
        );
        let palette = crate::theme::palette();
        assert_eq!(card.title.spans[1].style.fg, Some(palette.tool_action));
        assert!(
            card.title.spans[1]
                .style
                .add_modifier
                .contains(Modifier::BOLD),
            "action is emphasized by weight"
        );
        assert_eq!(card.title.spans[2].style.fg, Some(palette.tool_object));
        let mut lines = vec![card.title];
        lines.extend(card.lines);
        for line in &lines {
            for span in &line.spans {
                assert_ne!(
                    span.style.fg,
                    Some(Color::DarkGray),
                    "tool card content must not use decoration DarkGray: {span:?}"
                );
            }
        }
        let body = lines
            .iter()
            .flat_map(|line| line.spans.iter())
            .find(|span| span.content.as_ref() == "line")
            .expect("body span");
        assert_eq!(body.style.fg, Some(palette.tool_body));
        let hint = lines
            .iter()
            .flat_map(|line| line.spans.iter())
            .find(|span| span.content.contains("省略"))
            .expect("hint span");
        assert!(
            hint.style.fg.is_none() || hint.style.fg == Some(palette.tool_aux),
            "aux copy uses the theme's secondary text colour: {hint:?}"
        );
        assert!(
            !hint.style.add_modifier.contains(Modifier::DIM),
            "aux copy stays legible"
        );
    }

    #[test]
    fn extreme_narrow_width_degrades_without_overflow() {
        use unicode_width::UnicodeWidthStr;
        let view = json!({"card":"terminal","title":"a very long command","output":"line\nline\nline\nline\nline\nline"});
        let f = facts(&view, "a very long command", "");
        let card = tool_card(
            &f,
            8,
            ToolDisplay::Preview,
            ToolTarget::Fullscreen,
            Some(Span::styled("▸ ", aux_style())),
        );
        let mut lines = vec![card.title];
        lines.extend(card.lines);
        for line in &lines {
            assert!(
                UnicodeWidthStr::width(line.to_string().as_str()) <= 8,
                "narrow title/body overflow: {line:?}"
            );
        }

        let read = json!({"card":"read","path":"x","lines":[{"number":1234,"text":"BODY"}]});
        let rf = facts(&read, "Read x", "");
        let card = tool_card(&rf, 6, ToolDisplay::Preview, ToolTarget::Minimal, None);
        let mut lines = vec![card.title];
        lines.extend(card.lines);
        for line in &lines {
            assert!(
                UnicodeWidthStr::width(line.to_string().as_str()) <= 6,
                "narrow read gutter overflow: {line:?}"
            );
        }
    }

    #[test]
    fn tool_timing_is_a_real_duration_facet_not_a_detail_switch() {
        let view = json!({"card":"terminal","title":"run","output":"x"});
        let mut f = facts(&view, "run", "x");
        f.started_at = Some(1_000.0);
        f.finished_at = Some(2_500.0);
        let off = tool_card(&f, 80, ToolDisplay::Collapsed, ToolTarget::Fullscreen, None);
        assert!(!off.title.to_string().contains("1.5s"));
        f.show_timing = true;
        let on = tool_card(&f, 80, ToolDisplay::Collapsed, ToolTarget::Fullscreen, None);
        assert!(on.title.to_string().contains("1.5s"));
        // Turning the facet on never changes the body/preview rows.
        let off_preview = tool_card(&f, 80, ToolDisplay::Preview, ToolTarget::Fullscreen, None);
        f.show_timing = false;
        let without = tool_card(&f, 80, ToolDisplay::Preview, ToolTarget::Fullscreen, None);
        assert_eq!(off_preview.lines, without.lines);
    }

    /// (old `diagnosis_i6_diff_preview_has_one_physical_budget_and_a_marker`):
    /// one whole-card budget across every file, the real hidden count, and the
    /// tail kept.
    #[test]
    fn diff_preview_keeps_one_whole_card_budget() {
        let diffs: Vec<_> = (0..3)
            .map(|file| {
                let old_text = (0..30)
                    .map(|index| format!("OLD-{file}-{index}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                let new_text = (0..30)
                    .map(|index| format!("NEW-{file}-{index}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                json!({ "path": format!("file-{file}"), "oldText": old_text, "newText": new_text })
            })
            .collect();
        let view = json!({"card":"diff","title":"Edit many","diffs":diffs});
        let f = facts(&view, "Edit many", "");
        let card = tool_card(&f, 100, ToolDisplay::Preview, ToolTarget::Fullscreen, None);
        let rendered = text(&card.lines);
        // 3 paths + 3*(30+30) rows = 183; 7+8 preview -> 168 hidden.
        assert!(rendered.contains("省略 168 行"), "{rendered}");
        assert!(rendered.contains("NEW-2-29"), "{rendered}");
        assert!(!rendered.contains("OLD-0-6"), "{rendered}");
        assert_eq!(
            rendered
                .lines()
                .filter(|row| row.contains("OLD-") || row.contains("NEW-"))
                .count(),
            14,
            "{rendered}"
        );
    }

    /// (old `diagnosis_i6_search_expansion_has_no_per_file_or_match_budget`):
    /// 20 files x 20 matches all reach the full body.
    #[test]
    fn search_expansion_has_no_per_file_or_match_cap() {
        let files: Vec<_> = (0..20)
            .map(|file| {
                json!({
                    "path": format!("file-{file}"),
                    "matches": (0..20)
                        .map(|m| json!({"lineNumber": m + 1, "line": format!("M-{file}-{m}")}))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        let view = json!({"card":"search","title":"Grep M","files":files,"total":400});
        let f = facts(&view, "Grep M", "");
        let preview = tool_card(&f, 120, ToolDisplay::Preview, ToolTarget::Fullscreen, None);
        let full = tool_card(&f, 120, ToolDisplay::Expanded, ToolTarget::Fullscreen, None);
        assert_eq!(preview.lines, full.lines);
        let rendered = text(&full.lines);
        assert!(
            rendered.contains("M-0-0") && rendered.contains("M-19-19"),
            "{rendered}"
        );
        assert_eq!(
            rendered.lines().filter(|row| row.contains("M-")).count(),
            400,
            "no per-file or per-match cap"
        );
    }

    /// (old `diagnosis_i6_read_previews_five_then_three_physical_rows`):
    /// physical rows are counted after wrapping, and the hidden count is real.
    #[test]
    fn read_preview_recounts_wrapped_physical_rows() {
        let lines: Vec<_> = (0..12)
            .map(|index| json!({"number": index + 1, "text": "R".repeat(60)}))
            .collect();
        let view = json!({"card":"read","path":"src/long.txt","lines":lines});
        let f = facts(&view, "Read src/long.txt", "");
        // inner = 38; the 7-column gutter leaves 31 -> each row wraps to 2.
        let card = tool_card(&f, 40, ToolDisplay::Preview, ToolTarget::Fullscreen, None);
        let rendered = text(&card.lines);
        assert!(rendered.contains("省略 16 行"), "{rendered}");
        assert_eq!(
            rendered.lines().filter(|row| row.contains('R')).count(),
            8,
            "first 5 + last 3 physical rows: {rendered}"
        );
    }
}
