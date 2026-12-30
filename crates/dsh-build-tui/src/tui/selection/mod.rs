use std::{
    collections::BTreeMap,
    ops::Range,
    sync::{Arc, Weak},
};

use ratatui::{
    buffer::Buffer,
    layout::{Position, Rect},
    style::Modifier,
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PaneId {
    pub session: String,
    pub generation: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Surface {
    Timeline,
    Reader,
    Transcript,
    Shell,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ViewKey {
    pub path: Vec<PaneId>,
    pub surface: Surface,
    pub opening: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct PartKey {
    pub order: usize,
    pub block: u64,
    pub line: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct TextPoint {
    pub part: PartKey,
    pub byte: usize,
}

pub type TextSpan = Range<TextPoint>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Origin {
    pub seq: u32,
    pub bytes: Range<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Excerpt {
    pub text: Arc<str>,
    pub source: Option<Origin>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Break {
    Soft,
    TerminalWrap,
    Space(Arc<str>),
    /// Original separator skipped by the Markdown renderer (e.g. a code fence).
    Original(Arc<str>),
    Hard,
    Block,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fragment {
    pub start: TextPoint,
    pub text: Arc<str>,
    pub before: Break,
    pub source: Option<Origin>,
    pub version: u64,
}

impl Fragment {
    fn end(&self) -> TextPoint {
        TextPoint {
            byte: self.start.byte + self.text.len(),
            ..self.start
        }
    }
}

#[derive(Clone, Debug)]
pub struct Run {
    pub cells: Range<u16>,
    pub row: u16,
    pub span: TextSpan,
}

// Captured with the painted frame, including sources outside the row cache.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Revision {
    pub clock: Option<u64>,
    pub last: Option<(usize, u64)>,
    pub streams: [Option<(u64, usize)>; 2],
}

#[derive(Clone, Debug, Default)]
pub struct Layout {
    pub runs: Vec<Run>,
    pub width: u16,
    fragments: Vec<Fragment>,
    targets: Vec<(Rect, Click)>,
    pub(crate) end: Option<TextPoint>,
    pub(crate) revision: Revision,
    pub(crate) scope: Option<Arc<()>>,
    pub(crate) stream_offsets: BTreeMap<TextPoint, usize>,
}

impl Layout {
    // All coordinates are relative to the painted document, excluding fixed controls.
    pub fn push(&mut self, row: u16, column: u16, width: u16, mut fragment: Fragment) {
        self.width = width;
        let mut x = column;
        let mut len = 0;
        for (byte, cluster) in fragment.text.grapheme_indices(true) {
            // Inside a single painted row a preserved source LF occupies
            // exactly the space used by the Markdown renderer.
            let w = if cluster == "\n" {
                1
            } else {
                cluster.width() as u16
            };
            if w > width.saturating_sub(x) {
                break;
            }
            len = byte + cluster.len();
            if w == 0 {
                continue;
            }
            let point = |offset| TextPoint {
                byte: fragment.start.byte + offset,
                ..fragment.start
            };
            self.runs.push(Run {
                cells: x..x + w,
                row,
                span: point(byte)..point(len),
            });
            x += w;
        }
        if len < fragment.text.len() {
            fragment.text = Arc::from(&fragment.text[..len]);
            if let Some(origin) = &mut fragment.source {
                origin.bytes.end = origin.bytes.start + len;
            }
        }
        self.fragments.push(fragment);
    }

    // The reading owns the pin. Dropping it on clear or invalidation releases follow.
    pub(crate) fn pinned(&self) -> bool {
        self.scope
            .as_ref()
            .is_some_and(|scope| Arc::weak_count(scope) > 0)
    }

    pub fn mark_end(&mut self) {
        self.end = self.runs.last().map(|r| r.span.end);
    }

    pub fn retains(&self, old: &Fragment) -> bool {
        self.fragments
            .iter()
            .any(|f| f.start == old.start && f.text.starts_with(old.text.as_ref()))
    }

    pub fn target(&mut self, area: Rect, click: Click) {
        self.targets.push((area, click));
    }

    pub fn click(&self, p: Position) -> Option<Click> {
        self.targets
            .iter()
            .rev()
            .find(|(area, _)| area.contains(p))
            .map(|(_, click)| *click)
            .or_else(|| self.hit(p).map(|span| Click::Text(span.start.part.block)))
    }

    pub fn hit(&self, p: Position) -> Option<TextSpan> {
        self.runs
            .iter()
            .find(|r| r.row == p.y && r.cells.contains(&p.x))
            .map(|r| r.span.clone())
    }

    fn snap(&self, p: Position, forward: bool) -> Option<TextSpan> {
        let run = if forward {
            self.runs.iter().find(|r| (r.row, r.cells.end) > (p.y, p.x))
        } else {
            self.runs
                .iter()
                .rev()
                .find(|r| (r.row, r.cells.start) <= (p.y, p.x))
        }?;
        Some(run.span.clone())
    }

    pub fn project<'a>(&'a self, span: &'a TextSpan) -> impl Iterator<Item = &'a Run> {
        self.runs
            .iter()
            .filter(|r| r.span.start < span.end && span.start < r.span.end)
    }

    pub fn highlight(&self, buffer: &mut Buffer, area: Rect, span: &TextSpan) {
        for run in self.project(span) {
            for x in run.cells.clone() {
                if x < area.width
                    && run.row < area.height
                    && let Some(cell) = buffer.cell_mut((area.x + x, area.y + run.row))
                {
                    if cell.modifier.contains(Modifier::REVERSED)
                        && !cell.modifier.contains(Modifier::UNDERLINED)
                    {
                        cell.modifier.insert(Modifier::UNDERLINED);
                    } else {
                        cell.modifier.toggle(Modifier::REVERSED);
                    }
                }
            }
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Invalidated;

// The drag keeps only text and logical breaks. Cell maps live for one frame.
#[derive(Default, Debug)]
pub struct Reading {
    fragments: BTreeMap<TextPoint, Fragment>,
    revision: Option<Revision>,
    limit: Option<TextPoint>,
    pin: Weak<()>,
}

impl Reading {
    pub fn observe(&mut self, layout: &Layout) -> Result<(), Invalidated> {
        let revision = *self.revision.get_or_insert_with(|| {
            self.limit = layout.end;
            if let Some(scope) = &layout.scope {
                self.pin = Arc::downgrade(scope);
            }
            layout.revision
        });
        for part in &layout.fragments {
            let block = part.start.part.block;
            if let Some((order, last)) = revision.last {
                if part.start.part.order > order {
                    self.limit = self.fragments.last_key_value().map(|(_, f)| f.end());
                    break;
                }
                if part.start.part.order == order && block != last {
                    return Err(Invalidated);
                }
            }
            if revision.clock.is_some_and(|clock| part.version > clock) {
                return Err(Invalidated);
            }
            if self.limit.is_some_and(|end| part.start >= end) {
                break;
            }
            let mut current = part.clone();
            if let Some((_, bytes)) = revision
                .streams
                .iter()
                .flatten()
                .find(|(id, _)| *id == block)
                && !layout.revision.streams.contains(&Some((block, *bytes)))
            {
                current.source = None;
                let start = *layout.stream_offsets.get(&part.start).ok_or(Invalidated)?;
                if revision
                    .last
                    .is_some_and(|(order, _)| part.start.part.order < order)
                {
                    // A global cutoff here would silently drop the following blocks.
                    if start + part.text.len() > *bytes {
                        return Err(Invalidated);
                    }
                } else if start >= *bytes {
                    self.limit = self.fragments.last_key_value().map(|(_, f)| f.end());
                    break;
                } else if start + part.text.len() >= *bytes {
                    self.limit = Some(TextPoint {
                        byte: part.start.byte + bytes - start,
                        ..part.start
                    });
                }
            }
            if let Some(end) = self.limit
                && current.end() > end
                && current.start.part == end.part
            {
                let len = end.byte - current.start.byte;
                if !current
                    .text
                    .grapheme_indices(true)
                    .any(|(byte, _)| byte == len)
                {
                    return Err(Invalidated);
                }
                current.text = current.text[..len].into();
                if let Some(source) = &mut current.source {
                    source.bytes.end = source.bytes.start + len;
                }
            }
            if self.covers(&current) {
                continue;
            }
            if self.fragments.contains_key(&part.start) {
                return Err(Invalidated);
            }
            self.fragments.insert(part.start, current);
        }
        Ok(())
    }

    // Appending a word can move its beginning onto the next physical row.
    fn covers(&self, current: &Fragment) -> bool {
        let Some((start, old)) = self.fragments.range(..=current.start).next_back() else {
            return false;
        };
        if start.part != current.start.part {
            return false;
        }
        let byte = current.start.byte - start.byte;
        if byte != 0 && byte >= old.text.len() {
            return false;
        }
        let stable = self.revision.and_then(|r| r.clock).is_some();
        if stable && old.version != current.version {
            return false;
        }
        old.text.get(byte..).is_some_and(|saved| {
            current.text.starts_with(saved) || (stable && saved.starts_with(current.text.as_ref()))
        })
    }

    pub fn extract(&self, span: &TextSpan) -> Result<Excerpt, Invalidated> {
        let span = span.start..self.limit.map_or(span.end, |end| span.end.min(end));
        if span.is_empty() {
            return Err(Invalidated);
        }
        let (_, first) = self
            .fragments
            .range(..=span.start)
            .next_back()
            .ok_or(Invalidated)?;
        if first.end() <= span.start {
            return Err(Invalidated);
        }
        let mut text = String::new();
        let mut source: Option<Origin> = None;
        let mut previous: Option<TextPoint> = None;
        for (_, part) in self.fragments.range(first.start..span.end) {
            let lo = span.start.max(part.start);
            let hi = span.end.min(part.end());
            if lo.part != part.start.part || hi.part != part.start.part {
                return Err(Invalidated);
            }
            let range = lo.byte - part.start.byte..hi.byte - part.start.byte;
            let slice = part.text.get(range.clone()).ok_or(Invalidated)?;
            if let Some(prev) = previous {
                match &part.before {
                    Break::Block if text.ends_with('\n') || slice.starts_with('\n') => (),
                    Break::Block | Break::Hard => text.push('\n'),
                    Break::Original(gap) => text.push_str(gap),
                    Break::Soft if prev == part.start => (),
                    Break::TerminalWrap => (),
                    Break::Space(s)
                        if prev.part == part.start.part
                            && prev.byte + s.len() == part.start.byte =>
                    {
                        text.push_str(s)
                    }
                    _ => text.push('\n'),
                }
            }
            let origin = part.source.as_ref().map(|o| Origin {
                seq: o.seq,
                bytes: o.bytes.start + range.start..o.bytes.start + range.end,
            });
            source = match (previous, source, origin) {
                (None, _, origin) => origin,
                (Some(_), Some(mut old), Some(new))
                    if old.seq == new.seq && old.bytes.start + text.len() == new.bytes.start =>
                {
                    old.bytes.end = new.bytes.end;
                    Some(old)
                }
                _ => None,
            };
            text.push_str(slice);
            previous = Some(hi);
        }
        if previous != Some(span.end) || text.is_empty() {
            return Err(Invalidated);
        }
        Ok(Excerpt {
            text: text.into(),
            source,
        })
    }
}

#[cfg(test)]
mod tests;

mod runtime;
pub(crate) use runtime::{ReadingRuntime, Workspace};
mod controller;
pub use controller::*;

mod bar;
pub use bar::Bar;
