use super::*;
use std::time::{Duration, Instant};

const EDGE: Duration = Duration::from_millis(80);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Click {
    Text(u64),
    Prompt(u64),
    Tool(u64),
    Control { block: u64, action: Control },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    Sticky,
    Summary,
    Patch(usize),
    Fold,
    Usage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Selected,
    Pending,
    Clipboard,
    Sent,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub view: ViewKey,
    pub selection: u64,
    pub id: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Effect {
    Pass,
    Click(Position, Click),
    Double(Click),
    Pin,
    Pan(i8),
    Copy(Request, Excerpt),
    Quote(Request, Excerpt),
    Invalidated,
    QuoteUnavailable,
    Consumed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Retry,
    Quote,
}

pub enum Input {
    Down(Position, Option<Click>),
    Move(Position),
    Up(Position, Option<Click>),
    Redraw,
    Tick,
    Boundary,
    Clear,
    Escape,
    Action(Action),
    CopyResult(Request, Status),
    QuoteResult(Request, bool),
}

pub struct ReadFrame<'a> {
    pub view: &'a ViewKey,
    pub layout: &'a Layout,
    pub area: Rect,
    pub status_row: Option<Rect>,
    pub can_retry_key: bool,
    pub can_quote: bool,
    pub valid: &'a dyn Fn(&Fragment) -> bool,
}

impl ReadFrame<'_> {
    pub fn click(&self, p: Position) -> Option<Click> {
        self.area
            .contains(p)
            .then(|| self.layout.click(self.local(p)))
            .flatten()
    }

    fn local(&self, p: Position) -> Position {
        Position::new(
            p.x.saturating_sub(self.area.x)
                .min(self.area.width.saturating_sub(1)),
            p.y.saturating_sub(self.area.y)
                .min(self.area.height.saturating_sub(1)),
        )
    }

    fn edge(&self, p: Position) -> i8 {
        if p.y <= self.area.y {
            -1
        } else if p.y >= self.area.bottom().saturating_sub(1) {
            1
        } else {
            0
        }
    }
}

#[derive(Debug)]
struct Press {
    at: Position,
    click: Option<Click>,
    forward: Option<TextSpan>,
    backward: Option<TextSpan>,
    doc: Reading,
}

#[derive(Debug, Clone, Copy)]
pub(super) enum ActiveEnd {
    Start,
    End,
}

#[derive(Debug)]
pub(super) struct ReleaseAnchor {
    pub up: Position,
    pub active: ActiveEnd,
    pub row: u16,
}

#[derive(Debug)]
struct Drag {
    press: Press,
    pointer: Position,
    range: Option<(TextSpan, ActiveEnd)>,
    edge: i8,
    deadline: Option<Instant>,
}

impl Drag {
    fn update(&mut self, frame: &ReadFrame, p: Position, now: Instant) {
        self.pointer = p;
        let edge = frame.edge(p);
        if self.edge != edge {
            self.edge = edge;
            self.deadline = (edge != 0).then_some(now + EDGE);
        }
        let end = frame.local(p);
        let left = frame.layout.snap(end, false);
        let right = frame.layout.snap(end, true);
        self.range = match (&self.press.forward, &self.press.backward, left, right) {
            (Some(a), _, Some(b), _) if b.end > a.start && (p != self.press.at || b != *a) => {
                Some((a.start..b.end, ActiveEnd::End))
            }
            (_, Some(a), _, Some(b)) if b.start < a.end && (p != self.press.at || b != *a) => {
                Some((b.start..a.end, ActiveEnd::Start))
            }
            _ => None,
        };
        if let Some(limit) = self.press.doc.limit
            && let Some((span, _)) = &mut self.range
        {
            span.end = span.end.min(limit);
            if span.is_empty() {
                self.range = None;
            }
        }
    }
}

#[derive(Debug)]
struct Selection {
    anchor: ReleaseAnchor,
    span: TextSpan,
    excerpt: Excerpt,
    selected: Reading,
    copy: Request,
    status: Status,
    quote: Option<Request>,
    bar_press: Option<(Position, Option<Action>)>,
}

#[derive(Debug, Default)]
enum Phase {
    #[default]
    Idle,
    Pressed(Press),
    Dragging(Drag),
    Held(Selection),
}

#[derive(Debug, Default)]
pub struct SelectionController {
    pub(super) manual_copy: bool,
    phase: Phase,
    view: Option<(ViewKey, Rect)>,
    last: Option<(Instant, Position, Click)>,
    serial: u64,
    discard_up: bool,
}

impl SelectionController {
    pub(super) fn view(&self) -> Option<&ViewKey> {
        self.view.as_ref().map(|(view, _)| view)
    }

    #[cfg(test)]
    pub(crate) fn excerpt(&self) -> Option<&Excerpt> {
        if let Phase::Held(s) = &self.phase {
            Some(&s.excerpt)
        } else {
            None
        }
    }

    pub(super) fn copy(&self) -> Option<&Request> {
        if let Phase::Held(s) = &self.phase {
            Some(&s.copy)
        } else {
            None
        }
    }

    pub(super) fn release(&mut self) {
        self.discard_up = false;
    }

    pub fn span(&self) -> Option<&TextSpan> {
        match &self.phase {
            Phase::Dragging(d) => d.range.as_ref().map(|(span, _)| span),
            Phase::Held(s) => Some(&s.span),
            _ => None,
        }
    }

    pub fn captured(&self) -> bool {
        self.discard_up
            || matches!(self.phase, Phase::Pressed(_) | Phase::Dragging(_))
            || matches!(&self.phase, Phase::Held(s) if s.bar_press.is_some())
    }

    pub fn bar(&self, frame: &ReadFrame) -> Option<Bar> {
        let Phase::Held(s) = &self.phase else {
            return None;
        };
        if &s.copy.view != frame.view {
            return None;
        }
        Bar::layout(frame, &s.span, &s.anchor, s.status, s.copy.selection)
    }

    pub fn paint(&self, frame: &ReadFrame, buffer: &mut Buffer) -> Option<Bar> {
        if self
            .view
            .as_ref()
            .is_some_and(|(view, area)| view == frame.view && *area == frame.area)
            && let Some(span) = self.span()
        {
            frame.layout.highlight(buffer, frame.area, span);
            if let Some(bar) = self.bar(frame) {
                bar.draw(buffer);
                return Some(bar);
            }
        }
        None
    }

    pub fn deadline(&self) -> Option<Instant> {
        match &self.phase {
            Phase::Dragging(d) => d.deadline,
            _ => None,
        }
    }

    pub fn clear(&mut self) {
        self.discard_up = self.captured();
        self.phase = Phase::Idle;
        self.last = None;
        self.view = None;
    }

    fn hold(
        &mut self,
        span: TextSpan,
        active: ActiveEnd,
        up: Position,
        mut doc: Reading,
        frame: &ReadFrame,
    ) -> Effect {
        doc.fragments
            .retain(|_, f| f.start < span.end && f.end() > span.start);
        if !doc.fragments.values().all(frame.valid) {
            return Effect::Invalidated;
        }
        let Ok(excerpt) = doc.extract(&span) else {
            return Effect::Invalidated;
        };
        self.serial += 1;
        let selection = self.serial;
        self.serial += 1;
        let copy = Request {
            view: frame.view.clone(),
            selection,
            id: self.serial,
        };
        let row = active
            .row(frame.layout, &span)
            .unwrap_or_else(|| frame.local(up).y);
        self.phase = Phase::Held(Selection {
            anchor: ReleaseAnchor { up, active, row },
            selected: doc,
            span,
            excerpt: excerpt.clone(),
            copy: copy.clone(),
            status: if self.manual_copy {
                Status::Selected
            } else {
                Status::Pending
            },
            quote: None,
            bar_press: None,
        });
        if self.manual_copy {
            Effect::Consumed
        } else {
            Effect::Copy(copy, excerpt)
        }
    }

    fn click(&mut self, press: Press, frame: &ReadFrame, now: Instant) -> Option<Effect> {
        let click = press.click?;
        if matches!(click, Click::Control { .. }) {
            self.last = None;
        } else if self.last.is_some_and(|(at, pos, target)| {
            target == click
                && pos.y == press.at.y
                && pos.x.abs_diff(press.at.x) <= 3
                && now.saturating_duration_since(at) <= crate::fullscreen::WORD_SELECT_WINDOW
        }) {
            self.last = None;
            if matches!(click, Click::Text(_)) {
                let hit = frame.layout.hit(frame.local(press.at))?;
                let span = press.doc.word(hit.start)?;
                return Some(self.hold(span, ActiveEnd::End, press.at, press.doc, frame));
            }
            return Some(Effect::Double(click));
        } else {
            self.last = Some((now, press.at, click));
        }
        Some(Effect::Click(press.at, click))
    }

    fn action(&mut self, action: Action, frame: &ReadFrame, keyboard: bool) -> Effect {
        let Phase::Held(s) = &mut self.phase else {
            return Effect::Pass;
        };
        match action {
            Action::Retry
                if matches!(s.status, Status::Selected | Status::Failed)
                    && (!keyboard
                        || frame.can_retry_key && frame.view.surface != Surface::Shell) =>
            {
                self.serial += 1;
                s.status = Status::Pending;
                s.copy.id = self.serial;
                Effect::Copy(s.copy.clone(), s.excerpt.clone())
            }
            Action::Quote if s.quote.is_some() => Effect::Consumed,
            Action::Quote if frame.view.surface != Surface::Shell && frame.can_quote => {
                self.serial += 1;
                let request = Request {
                    id: self.serial,
                    ..s.copy.clone()
                };
                s.quote = Some(request.clone());
                Effect::Quote(request, s.excerpt.clone())
            }
            Action::Quote if frame.view.surface != Surface::Shell => Effect::QuoteUnavailable,
            Action::Retry if frame.can_retry_key && frame.view.surface != Surface::Shell => {
                Effect::Consumed
            }
            _ => Effect::Pass,
        }
    }

    pub fn reduce(&mut self, input: Input, frame: &ReadFrame, now: Instant) -> Vec<Effect> {
        self.reduce_frame(input, frame, now, None)
    }

    pub(super) fn reduce_frame(
        &mut self,
        input: Input,
        frame: &ReadFrame,
        now: Instant,
        bar: Option<&Bar>,
    ) -> Vec<Effect> {
        if let Some((view, area)) = &mut self.view {
            // A single click moves focus and can add a footer before the second click.
            // Terminal resize is cancelled separately by the root event loop.
            if view == frame.view
                && area.x == frame.area.x
                && area.y == frame.area.y
                && area.width == frame.area.width
            {
                area.height = frame.area.height;
            } else {
                self.clear();
            }
        }
        let mut effects = Vec::new();
        match input {
            Input::Down(p, click) => {
                self.discard_up = false;
                if let Some(bar) = bar.filter(|b| b.area.contains(p)) {
                    if let Phase::Held(s) = &mut self.phase
                        && s.copy.selection == bar.selection
                    {
                        s.bar_press = Some((p, bar.hit(p)));
                    } else {
                        self.discard_up = true;
                    }
                    return effects;
                }
                self.phase = Phase::Idle;
                if !frame.area.contains(p) {
                    self.clear();
                    return vec![Effect::Pass];
                }
                self.view = Some((frame.view.clone(), frame.area));
                let local = frame.local(p);
                let mut doc = Reading::default();
                if doc.observe(frame.layout).is_err() {
                    self.discard_up = true;
                    return vec![Effect::Invalidated];
                }
                self.phase = Phase::Pressed(Press {
                    at: p,
                    click,
                    forward: frame.layout.snap(local, true),
                    backward: frame.layout.snap(local, false),
                    doc,
                });
            }
            Input::Move(p) | Input::Up(p, _) => {
                let up = matches!(input, Input::Up(..));
                if self.discard_up {
                    self.discard_up = !up;
                    return effects;
                }
                if let Phase::Held(s) = &mut self.phase
                    && let Some((at, action)) = s.bar_press
                {
                    if up {
                        s.bar_press = None;
                        if at == p
                            && let Some(button) = action
                            && let Some(bar) = bar
                            && bar.selection == s.copy.selection
                            && bar.hit(p) == Some(button)
                        {
                            effects.push(self.action(button, frame, false));
                        }
                    } else if p != at {
                        s.bar_press = Some((at, None));
                    }
                    return effects;
                }
                if !self.captured() {
                    return vec![Effect::Pass];
                }
                let mut drag = match std::mem::take(&mut self.phase) {
                    Phase::Pressed(press) if press.at == p => {
                        if let Input::Up(_, target) = input {
                            if press.click == target && target.is_some() {
                                effects.extend(self.click(press, frame, now));
                            } else {
                                self.last = None;
                            }
                        } else {
                            self.phase = Phase::Pressed(press);
                        }
                        return effects;
                    }
                    Phase::Pressed(press) => {
                        effects.push(Effect::Pin);
                        Drag {
                            press,
                            pointer: p,
                            range: None,
                            edge: 0,
                            deadline: None,
                        }
                    }
                    Phase::Dragging(d) => d,
                    _ => unreachable!(),
                };
                self.last = None;
                if drag.press.doc.observe(frame.layout).is_err() {
                    self.discard_up = !up;
                    effects.push(Effect::Invalidated);
                    return effects;
                }
                drag.update(frame, p, now);
                if up {
                    if let Some((span, active)) = drag.range {
                        effects.push(self.hold(span, active, p, drag.press.doc, frame));
                    }
                } else {
                    self.phase = Phase::Dragging(drag);
                }
            }
            Input::Redraw => {
                if let Phase::Held(s) = &self.phase
                    && (frame.layout.project(&s.span).next().is_none()
                        || frame
                            .layout
                            .fragments
                            .iter()
                            .filter(|f| f.start < s.span.end && f.end() > s.span.start)
                            .any(|f| !s.selected.covers(f)))
                {
                    self.clear();
                    effects.push(Effect::Invalidated);
                }
                if let Phase::Pressed(press) = &self.phase
                    && press.forward.as_ref().is_some_and(|p| {
                        press
                            .doc
                            .fragments
                            .range(..=p.start)
                            .next_back()
                            .is_none_or(|(_, f)| !(frame.valid)(f))
                    })
                {
                    self.clear();
                    effects.push(Effect::Invalidated);
                }
                if let Phase::Dragging(d) = &mut self.phase {
                    if d.press.doc.observe(frame.layout).is_err() {
                        self.clear();
                        effects.push(Effect::Invalidated);
                    } else {
                        d.update(frame, d.pointer, now);
                    }
                }
            }
            Input::Tick => {
                if let Phase::Dragging(d) = &mut self.phase
                    && d.deadline.is_some_and(|at| now >= at)
                {
                    d.deadline = Some(now + EDGE);
                    effects.push(Effect::Pan(d.edge));
                }
            }
            Input::Boundary => {
                if let Phase::Dragging(d) = &mut self.phase {
                    d.deadline = None;
                }
            }
            Input::Escape | Input::Clear => {
                let consume = matches!(input, Input::Escape)
                    && !matches!(self.phase, Phase::Idle)
                    && frame.view.surface != Surface::Shell;
                self.clear();
                if !consume {
                    effects.push(Effect::Pass);
                }
            }
            Input::Action(action) => effects.push(self.action(action, frame, true)),
            Input::CopyResult(req, status) => {
                if let Phase::Held(s) = &mut self.phase
                    && s.copy == req
                    && s.status == Status::Pending
                {
                    s.status = status;
                }
            }
            Input::QuoteResult(req, ok) => {
                if let Phase::Held(s) = &mut self.phase
                    && s.quote.as_ref() == Some(&req)
                {
                    s.quote = None;
                    if ok {
                        self.clear();
                    }
                }
            }
        }
        effects
    }
}

impl Reading {
    fn word(&self, hit: TextPoint) -> Option<TextSpan> {
        let mut word: Option<TextSpan> = None;
        for (_, row) in self
            .fragments
            .range(
                TextPoint {
                    part: hit.part,
                    byte: 0,
                }..,
            )
            .take_while(|(p, _)| p.part == hit.part)
        {
            for (byte, g) in row.text.grapheme_indices(true) {
                let start = TextPoint {
                    part: hit.part,
                    byte: row.start.byte + byte,
                };
                if let Some(span) = &word
                    && (span.end != start || !g.starts_with(crate::fullscreen::is_word_char))
                {
                    if span.contains(&hit) {
                        return word;
                    }
                    word = None;
                }
                if g.starts_with(crate::fullscreen::is_word_char) {
                    let end = TextPoint {
                        byte: start.byte + g.len(),
                        ..start
                    };
                    word.get_or_insert(start..end).end = end;
                }
            }
        }
        word.filter(|s| s.contains(&hit))
    }
}
