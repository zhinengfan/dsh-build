use super::*;
use crate::tui::selection::{
    Break, Click, Control, Fragment, Layout, Origin, PartKey, Revision, TextPoint,
};
use std::ops::Range;

#[derive(Debug, Clone)]
pub(super) struct CachedLines {
    pub lines: Vec<Line<'static>>,
    pub read: ReadRows,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct ReadRows {
    rows: Vec<Option<Row>>,
    files: Vec<(usize, usize)>,
}

#[derive(Debug, Clone)]
pub(crate) struct Row {
    decoration: bool,
    line: usize,
    byte: usize,
    before: Break,
    pub(crate) bytes: Range<usize>,
    pub(crate) diff_gap: bool,
    source: Option<usize>,
}

pub(super) fn push_content(
    layout: &mut Layout,
    row: u16,
    x: u16,
    width: u16,
    mut fragment: Fragment,
    diff_gap: bool,
) {
    if !diff_gap || fragment.text.len() < 2 {
        layout.push(row, x, width, fragment);
        return;
    }
    // The sign and code are adjacent in the source but separated by one painted cell.
    let code: std::sync::Arc<str> = fragment.text[2..].into();
    fragment.text = fragment.text[..1].into();
    let mut start = fragment.start;
    let version = fragment.version;
    layout.push(row, x, width, fragment);
    if !code.is_empty() {
        start.byte += 1;
        layout.push(
            row,
            x + 2,
            width,
            Fragment {
                start,
                text: code,
                before: Break::Soft,
                source: None,
                version,
            },
        );
    }
}

// A wrap after the sign consumes the painted separator along with any source indent.
pub(super) fn diff_continuation(byte: usize, sign: usize, before: &mut Break) -> usize {
    if let Break::Space(gap) = before
        && byte == sign + 1 + gap.len()
        && let Some(indent) = gap.strip_prefix(' ')
    {
        *before = if indent.is_empty() {
            Break::Soft
        } else {
            Break::Space(indent.into())
        };
    }
    byte - 1
}

/// Map each logical Markdown row independently. A hidden fence or heading
/// must not invalidate the positions of all later rows.
pub(super) fn original_offset(
    text: &str,
    starts: &[usize],
    line: usize,
    rendered: &str,
) -> Option<usize> {
    let start = *starts.get(line)?;
    let end = starts.get(line + 1).copied().unwrap_or(text.len());
    let raw = text
        .get(start..end)?
        .strip_suffix('\n')
        .unwrap_or(&text[start..end]);
    if raw.starts_with(rendered) {
        return Some(start);
    }
    // A Markdown soft break is a source LF painted as one space. The
    // renderer points to the last input line consumed by a joined row.
    if let Some(joined) = (start + raw.len()).checked_sub(rendered.len())
        && joined < start
        && (joined == 0 || text.as_bytes().get(joined - 1) == Some(&b'\n'))
        && source_text(text, joined, rendered).is_some()
    {
        return Some(joined);
    }
    let prefix = raw.strip_suffix(rendered)?;
    prefix
        .chars()
        .all(|c| c.is_whitespace() || matches!(c, '#' | '>' | '*' | '-'))
        .then_some(start + prefix.len())
}

pub(super) fn source_text<'a>(text: &'a str, start: usize, painted: &str) -> Option<&'a str> {
    let raw = text.get(start..start + painted.len())?;
    (raw == painted
        || raw
            .bytes()
            .zip(painted.bytes())
            .all(|(from, to)| from == to || (from == b'\n' && to == b' ')))
    .then_some(raw)
}

pub(super) fn source_break(text: &str, start: Option<usize>, before: &Break) -> Break {
    if let Break::Space(gap) = before
        && let Some(offset) = start.and_then(|n| n.checked_sub(gap.len()))
        && let Some(raw) = source_text(text, offset, gap)
        && raw != gap.as_ref()
    {
        return Break::Space(raw.into());
    }
    before.clone()
}

/// Only restore structural gaps. Never bridge elided prose, tool output,
/// renderer-generated rows or unverified changes to the source.
pub(super) fn original_gap(
    text: &str,
    previous: Option<usize>,
    next: Option<usize>,
) -> Option<Break> {
    let gap = text.get(previous?..next?)?;
    if gap == "\n" {
        return Some(Break::Hard);
    }
    gap.lines()
        .all(|line| {
            let line = line.trim();
            line.is_empty()
                || line.starts_with("```")
                || line.starts_with("~~~")
                || line.chars().all(|c| matches!(c, '#' | '>' | '*' | '-'))
        })
        .then(|| Break::Original(gap.into()))
}

impl Row {
    pub(crate) fn content(bytes: Range<usize>) -> Self {
        Self {
            decoration: false,
            line: 0,
            byte: 0,
            before: Break::Hard,
            bytes,
            diff_gap: false,
            source: None,
        }
    }

    pub(crate) fn spaced_diff(&mut self, first: bool) {
        self.diff_gap = first;
        if !first {
            self.byte = diff_continuation(self.byte, 0, &mut self.before);
        }
    }

    pub(crate) fn wrapped<'a>(
        logical: &'a str,
        lines: &'a [Line<'static>],
        source: Option<usize>,
    ) -> impl Iterator<Item = Row> + 'a {
        let mut cursor = 0;
        let mut aligned = true;
        lines.iter().enumerate().map(move |(index, line)| {
            let text = line.to_string();
            let tail = if aligned { &logical[cursor..] } else { "" };
            let gap = if tail.starts_with(&text) {
                0
            } else {
                tail.len() - tail.trim_start().len()
            };
            let before = if index == 0 {
                Break::Hard
            } else if gap > 0 {
                Break::Space(tail[..gap].into())
            } else {
                Break::Soft
            };
            cursor += gap;
            aligned &= tail[gap..].starts_with(&text);
            let row = Row {
                byte: cursor,
                before,
                source: source.filter(|_| aligned).map(|base| base + cursor),
                ..Self::content(0..text.len())
            };
            cursor += text.len();
            row
        })
    }

    pub(crate) fn within(mut self, content: Range<usize>) -> Option<Self> {
        let start = content.start.max(self.byte);
        let end = content.end.min(self.byte + self.bytes.len());
        if start >= end {
            return None;
        }
        self.bytes = self.bytes.start + start - self.byte..self.bytes.start + end - self.byte;
        self.byte = start;
        Some(self)
    }

    pub(crate) fn shift(&mut self, bytes: usize) {
        self.bytes = self.bytes.start + bytes..self.bytes.end + bytes;
    }

    pub(crate) fn include_prefix(&mut self, first: bool, len: usize) {
        if first {
            self.bytes.end += len;
        } else {
            self.byte += len;
        }
    }

    pub(crate) fn after_gap(&mut self) {
        self.before = Break::Hard;
    }
}

#[test]
fn narrow_error_rows_never_copy_badge_or_icon_bytes() {
    use crate::dto::PresentationEvent;
    use serde_json::json;

    let reason =
        json!({"kind":"error","error":{"code":"IMAGE_OFFLOAD_REQUIRED","offloadImages":42}});
    let block = failure_block(&reason).unwrap();
    let mono = crate::theme::color_support() == crate::theme::ColorSupport::Mono;
    for width in 5..=16 {
        let mut model = PresentationModel::new();
        model.apply(&PresentationEvent::new(1, "turn", json!({"turn":1})));
        model.apply(&PresentationEvent::new(
            2,
            "turn",
            json!({"turn":1, "reason":reason}),
        ));
        model.viewport(width, 120);
        let node = model
            .nodes
            .iter()
            .find(|n| n.kind == FullscreenNodeKind::Error)
            .unwrap();
        let cache = model
            .cache
            .iter()
            .find(|(key, _)| key.0 == node.id)
            .unwrap()
            .1;
        let mut painted = String::new();
        let mut selected = String::new();
        for (line, row) in cache.lines.iter().zip(&cache.read.rows) {
            if let Some(row) = row.as_ref().filter(|r| r.line == 1) {
                let text = line.to_string();
                painted.push_str(&text);
                selected.push_str(&text[row.bytes.clone()]);
            }
        }
        let badge = if mono { "[ERROR] " } else { "" };
        assert_eq!(
            painted,
            format!("{badge}{}", block.title()),
            "width {width}"
        );
        assert_eq!(
            selected,
            if mono {
                block.head.clone()
            } else {
                block.title()
            },
            "width {width}"
        );
    }
}

impl ReadRows {
    pub(super) fn title(&self) -> Option<Row> {
        self.rows.first().cloned().flatten()
    }

    pub(super) fn replace_title(&mut self, row: Option<Row>) {
        if let Some(title) = self.rows.first_mut() {
            *title = row;
        } else {
            self.rows.push(row);
        }
    }

    pub(crate) fn put(&mut self, index: usize, row: Row) {
        self.rows.resize(index, None);
        self.rows.push(Some(row));
    }

    pub(super) fn patch(&mut self, card: &mut crate::render::tool::PatchCard) {
        *self = std::mem::take(&mut card.read);
        self.files = (0..card.lines.len())
            .filter_map(|i| card.hit(i, 1).map(|file| (i, file)))
            .collect();
    }

    pub(crate) fn record(
        &mut self,
        offset: usize,
        logical: &str,
        lines: &[Line<'static>],
        source: Option<usize>,
    ) {
        self.rows.resize(offset, None);
        self.rows
            .extend(Row::wrapped(logical, lines, source).map(Some));
    }

    pub(super) fn original_break(&mut self, index: usize, before: Option<Break>) {
        if let (Some(Some(row)), Some(before)) = (self.rows.get_mut(index), before) {
            row.before = before;
        }
    }

    pub(super) fn skip_prefix(&mut self, mut remaining: usize) {
        for row in self.rows.iter_mut().flatten() {
            let skip = remaining.min(row.bytes.len());
            row.bytes.start += skip;
            row.byte += skip;
            remaining -= skip;
            if remaining == 0 {
                break;
            }
        }
    }

    pub(super) fn omit(&mut self, rows: Range<usize>) {
        self.rows.resize(rows.start, None);
        self.rows.resize(
            rows.end,
            Some(Row {
                decoration: true,
                ..Row::content(0..0)
            }),
        );
    }

    pub(crate) fn truncate(&mut self, len: usize) {
        self.rows.truncate(len);
    }

    pub(super) fn clip_tail(&mut self, index: usize, line: &Line<'static>) {
        if let Some(Some(row)) = self.rows.get_mut(index) {
            row.bytes.end = line.to_string().trim_end_matches('…').trim_end().len();
        }
    }

    pub(crate) fn prefix(&mut self, index: usize, bytes: usize) {
        if let Some(Some(row)) = self.rows.get_mut(index) {
            row.shift(bytes);
        }
    }

    pub(super) fn append_body(
        &mut self,
        offset: usize,
        mut body: Self,
        hidden: usize,
        painted: usize,
    ) {
        self.rows.resize(offset, None);
        if hidden != 0 {
            body.rows.drain(..hidden);
            self.omit(offset..offset + painted - body.rows.len());
        }
        self.rows.extend(body.rows);
        if self.rows.len() < offset + painted {
            self.omit(self.rows.len()..offset + painted);
        }
    }

    pub(super) fn finish(
        mut self,
        lines: Vec<Line<'static>>,
        entry: &ProjectedNode,
    ) -> CachedLines {
        let gap = usize::from(entry.gap_before);
        self.rows.resize(lines.len() - gap, None);
        let mut logical = 0;
        for (i, line) in lines.iter().skip(gap).enumerate() {
            let branch = if entry.group_branch.is_some() {
                line.spans.first().map_or(0, |s| s.content.len())
            } else {
                0
            };
            if self.rows[i].as_ref().is_some_and(|row| row.decoration) {
                self.rows[i] = None;
                continue;
            }
            if self.rows[i].is_some() {
                self.prefix(i, branch);
            } else if entry.kind == FullscreenNodeKind::Tool
                || (entry.kind == FullscreenNodeKind::User && !entry.shadowed)
            {
                continue;
            } else {
                let text = line.to_string();
                let mut end = text.trim_end().len();
                if end <= branch {
                    continue;
                }
                let mut start = branch;
                if entry.kind == FullscreenNodeKind::Thinking {
                    let inner = &text[start..end];
                    if inner.starts_with(['╭', '╰', '┌', '└']) && inner.contains('─') {
                        continue;
                    }
                    if let Some(body) = text[..end].strip_suffix(" │") {
                        end = body.trim_end().len();
                    }
                    for prefix in ["│ ", "  ", "└ ", "▸ ", "▾ "] {
                        if text.get(start..end).is_some_and(|s| s.starts_with(prefix)) {
                            start += prefix.len();
                        }
                    }
                }
                if start >= end {
                    continue;
                }
                self.rows[i] = Some(Row::content(start..end));
            }
            if let Some(row) = &mut self.rows[i] {
                if matches!(row.before, Break::Hard | Break::Original(_)) {
                    if logical == 0 {
                        row.before = Break::Block;
                    }
                    logical += 1;
                }
                row.line = logical;
            }
        }
        if gap > 0 {
            self.rows.insert(0, None);
        }
        CachedLines { lines, read: self }
    }
}

impl PresentationModel {
    pub fn read_layout(&self) -> &Layout {
        &self.read_layout
    }

    pub fn read_valid(&self, fragment: &Fragment) -> bool {
        let key = fragment.start.part;
        self.entries.get(key.order).is_some_and(|entry| {
            entry.primary_id() == key.block
                && self
                    .source_node(entry.first_id())
                    .is_some_and(|node| node.read_revision == fragment.version)
        })
    }

    pub fn pan_read(&mut self, rows: i8) -> bool {
        let max = self
            .last_total_rows
            .saturating_sub(usize::from(self.last_height));
        let next = if rows > 0 {
            self.scroll_top
                .saturating_add(rows as usize)
                .min(max.max(self.scroll_top))
        } else {
            self.scroll_top.saturating_add_signed(rows.into())
        };
        let moved = next != self.scroll_top;
        if !moved && rows != 0 {
            return false;
        }
        self.follow = false;
        self.scroll_top = next;
        self.anchor = self.last_row_ids.iter().enumerate().find_map(|(i, id)| {
            if self.last_row_sticky[i] {
                return None;
            }
            let offset = (i as isize).checked_sub(rows as isize)?;
            Some(StableAnchor {
                node_id: (*id)?,
                row_offset: self.last_row_node_offsets[i]?,
                viewport_offset: offset.try_into().ok()?,
            })
        });
        self.manual_scroll_pending = self.anchor.is_none();
        moved
    }

    pub(super) fn map_visible(&self, width: u16, gutter: u16, body: u16) -> Layout {
        let mut layout = Layout::default();
        layout.width = width;
        layout.scope = Some(self.read_layout.scope.clone().unwrap_or_default());
        layout.revision = Revision {
            clock: Some(self.read_revision),
            last: self
                .entries
                .last()
                .map(|entry| (self.entries.len() - 1, entry.primary_id())),
            streams: [self.assistant_id, self.thinking_id].map(|id| {
                let node = self.source_node(id?)?;
                (!node.settled).then(|| (node.id, node.body.trim_end().len()))
            }),
        };
        for (i, id) in self.last_row_ids.iter().enumerate() {
            let Some(&order) = id.as_ref().and_then(|id| self.entry_index.get(id)) else {
                continue;
            };
            let entry = &self.entries[order];
            let block = entry.primary_id();
            let key = (
                block,
                entry.version,
                body,
                entry.collapsed,
                self.entry_extra_variant(order),
            );
            let Some(cache) = self.cache.get(&key) else {
                continue;
            };
            let Some(mut offset) = self.last_row_node_offsets[i] else {
                continue;
            };
            if self.last_row_sticky[i] {
                offset += cache
                    .lines
                    .iter()
                    .position(|line| !super::viewport::prompt_row_is_blank(line))
                    .unwrap_or(0);
            }
            let y = i as u16;
            let source = self.source_node(block);
            let control = |action| Click::Control { block, action };
            let click = if self.last_row_sticky[i] {
                control(Control::Sticky)
            } else if source.is_some_and(|n| {
                matches!(
                    n.summary,
                    SummaryDocument::Text(_) | SummaryDocument::Missing
                )
            }) {
                control(Control::Summary)
            } else {
                match entry.kind {
                    FullscreenNodeKind::Tool => Click::Tool(block),
                    FullscreenNodeKind::User => Click::Prompt(block),
                    _ => Click::Text(block),
                }
            };
            layout.target(Rect::new(0, y, width, 1), click);
            if !self.last_row_sticky[i]
                && self.last_row_titles[i]
                && entry.foldable
                && entry.kind != FullscreenNodeKind::User
            {
                let full = source.is_some_and(|n| n.change.is_some());
                layout.target(
                    Rect::new(0, y, if full { width } else { 2.min(width) }, 1),
                    control(Control::Fold),
                );
                if source.is_some_and(|n| !n.patch_rows.is_empty() && n.patch_failed()) {
                    layout.target(
                        Rect::new(gutter + anomaly_inset() as u16, y, 1, 1),
                        control(Control::Fold),
                    );
                }
            }
            if let Some((_, file)) = cache
                .read
                .files
                .iter()
                .find(|(line, _)| line + usize::from(entry.gap_before) == offset)
            {
                let x = gutter + entry.branch_width() as u16 + 1;
                let end = gutter + cache.lines[offset].width() as u16;
                layout.target(
                    Rect::new(x, y, end.saturating_sub(x + 1), 1),
                    control(Control::Patch(*file)),
                );
            }
            let Some(Some(row)) = cache.read.rows.get(offset) else {
                continue;
            };
            let painted = &self.last_row_texts[i];
            let bare = cache.lines[offset].to_string();
            let Some(content) = bare.get(row.bytes.clone()) else {
                continue;
            };
            let x = bare[..row.bytes.start].width() + usize::from(gutter);
            let prefix = painted
                .grapheme_indices(true)
                .scan(0, |col, (byte, g)| {
                    let current = *col;
                    *col += g.width();
                    Some((current, byte))
                })
                .find(|(col, _)| *col == x)
                .map_or(painted.len(), |(_, byte)| byte);
            let tail = &painted[prefix..];
            let text = if tail.starts_with(content) {
                content
            } else {
                tail.trim_end()
            };
            let Some(node) = self.source_node(entry.first_id()) else {
                continue;
            };
            let raw = row
                .source
                .and_then(|byte| source_text(&node.body, byte, text));
            let exact = row.source.filter(|_| raw.is_some());
            let source = exact
                .zip(node.selection_message())
                .map(|(byte, seq)| Origin {
                    seq,
                    bytes: byte..byte + text.len(),
                });
            let part = PartKey {
                order,
                block,
                line: row.line,
            };
            let start = TextPoint {
                part,
                byte: row.byte,
            };
            if let Some(byte) = exact
                && matches!(
                    node.kind,
                    FullscreenNodeKind::Assistant | FullscreenNodeKind::Thinking
                )
            {
                layout.stream_offsets.insert(start, byte);
            }
            push_content(
                &mut layout,
                i as u16,
                x as u16,
                width,
                Fragment {
                    start,
                    text: raw.unwrap_or(text).into(),
                    before: source_break(&node.body, exact, &row.before),
                    source,
                    version: node.read_revision,
                },
                row.diff_gap,
            );
        }
        for (i, hit) in self.last_row_completion_usage.iter().enumerate() {
            if let Some((block, start, end)) = *hit {
                layout.target(
                    Rect::new(start as u16, i as u16, (end - start) as u16, 1),
                    Click::Control {
                        block,
                        action: Control::Usage,
                    },
                );
            }
        }
        layout
    }
}
