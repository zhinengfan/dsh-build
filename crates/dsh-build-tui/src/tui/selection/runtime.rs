use super::*;
use crate::dto::{CopyStatus, SelectionReceipt, SideWindow, TuiAction};
use crate::tui::{
    ScreenMode, SharedState, TextArea, TimelineModel,
    composer_references::{DraftKey, QuoteTicket},
    team::TeamWorkspace,
    ui_runtime::UiSurface,
    user_terminal::{UserTerminalSurface, reading::TerminalFrame},
};
use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind};
use std::time::{Duration, Instant};

pub(crate) struct Workspace<'a> {
    pub root: &'a mut TimelineModel,
    pub editor: &'a mut TextArea,
    pub team: &'a mut TeamWorkspace,
    pub shared: &'a SharedState,
}

impl Workspace<'_> {
    fn active(&mut self) -> (&mut TimelineModel, &mut TextArea) {
        self.team.current().unwrap_or((self.root, self.editor))
    }

    fn pane(&mut self, side: bool) -> Option<Workspace<'_>> {
        if side {
            let shared = self.shared;
            let (root, editor, team) = self.active().0.side_chat.reading_parts()?;
            Some(Workspace {
                root,
                editor,
                team,
                shared,
            })
        } else {
            Some(Workspace {
                root: self.root,
                editor: self.editor,
                team: self.team,
                shared: self.shared,
            })
        }
    }

    fn quote_pane(&mut self, side: bool) -> Option<Workspace<'_>> {
        if self.root.input_lock_alive()
            || self.root.preview_window.is_some()
            || self.root.resume_wait.active()
        {
            return None;
        }
        self.pane(side)
    }

    fn send(&self, action: TuiAction) {
        self.shared.sink.lock().unwrap().push(action);
    }
}

fn identity(m: &TimelineModel) -> PaneId {
    PaneId {
        session: format!(
            "{}:{}:{}",
            m.draft_instance,
            m.history_epoch,
            m.session_id.as_deref().unwrap_or_default()
        ),
        generation: m.generation.unwrap_or_default(),
    }
}

fn surface(m: &TimelineModel, host: bool) -> Option<(Surface, u64)> {
    if m.resume_wait.active() || m.sheet.runtime.composer_needs_release {
        return None;
    }
    if !host {
        match m.sheet.runtime.surface {
            UiSurface::Reader if !m.reader_hidden_by_card() => {
                return Some((Surface::Reader, m.presentation.reader_opening()?));
            }
            UiSurface::Transcript if m.transcript_open() => {
                return Some((Surface::Transcript, m.transcript.as_ref()?.opening));
            }
            UiSurface::Workspace
                if !m.modal_overlay_open()
                    && !m.menu_open()
                    && !m.shell_menu_open()
                    && !m.file_reference_open() =>
            {
                ()
            }
            _ => return None,
        }
    }
    Some((Surface::Timeline, m.draft_instance))
}

struct Published {
    bar: Option<Bar>,
    view: ViewKey,
    area: Rect,
    status_row: Option<Rect>,
    layout: Layout,
    overlays: Vec<Rect>,
    side: bool,
    host: bool,
    shell: Option<TerminalFrame>,
    target: Option<DraftKey>,
    can_quote: bool,
    can_retry_key: bool,
}

impl Published {
    fn chat(
        m: &TimelineModel,
        editor: &TextArea,
        path: Vec<PaneId>,
        side: bool,
        host: bool,
    ) -> Option<Self> {
        let (surface, opening) = surface(m, host)?;
        let p = &m.presentation;
        let (mut area, layout, can_retry_key) = match surface {
            Surface::Reader => {
                let reader = p.viewer()?;
                (
                    reader.read_area(p.reader_body_rect()),
                    reader.read_layout(),
                    !reader.search_input_open(),
                )
            }
            Surface::Transcript => {
                let mut body = m.sheet.layout.body;
                body.height = body.height.checked_sub(2)?;
                body.y += 2;
                (body, m.transcript.as_ref()?.model.read_layout(), true)
            }
            Surface::Timeline => (
                p.timeline_rect()?,
                p.read_layout(),
                !host && crate::tui::timeline_reflow_open(m),
            ),
            Surface::Shell => unreachable!(),
        };
        area.width = area.width.min(layout.width);
        if area.is_empty() {
            return None;
        }
        let status_row = if surface == Surface::Timeline {
            if host { None } else { m.reading_status }
        } else {
            above(area)
        };
        let mut layout = layout.clone();
        let overlays = if surface == Surface::Timeline {
            m.reading_overlays.clone()
        } else {
            Vec::new()
        };
        for rect in &overlays {
            exclude(&mut layout, area, *rect);
        }
        let target = if surface == Surface::Transcript {
            m.transcript.as_ref()?.opener.clone()
        } else {
            m.draft_key()
        };
        let can_quote =
            target.is_some() && (surface == Surface::Transcript || m.draft_point(editor).is_ok());
        Some(Self {
            bar: None,
            view: ViewKey {
                path,
                surface,
                opening,
            },
            area,
            status_row,
            layout,
            overlays,
            side,
            host,
            shell: None,
            target,
            can_quote,
            can_retry_key,
        })
    }

    fn terminal(term: &UserTerminalSurface, path: Vec<PaneId>) -> Option<Self> {
        let token = term.read_frame()?;
        let area = token.body;
        let mut layout = Layout {
            width: area.width,
            ..Default::default()
        };
        let mut wrapped = false;
        for y in 0..area.height {
            let row = token.first_row + usize::from(y);
            let line = term.read_row(token, row)?;
            let point = |byte| TextPoint {
                part: PartKey {
                    order: row,
                    block: token.opening,
                    line: row,
                },
                byte,
            };
            for run in line.runs {
                layout.runs.push(Run {
                    cells: run.cells,
                    row: y,
                    span: point(run.bytes.start)..point(run.bytes.end),
                });
            }
            layout.fragments.push(Fragment {
                start: point(0),
                text: line.text.into(),
                before: if wrapped {
                    Break::TerminalWrap
                } else {
                    Break::Hard
                },
                source: None,
                version: token.version,
            });
            wrapped = line.wraps;
        }
        if token.first_row + usize::from(area.height) == token.total_rows {
            layout.mark_end();
        }
        Some(Self {
            bar: None,
            view: ViewKey {
                path,
                surface: Surface::Shell,
                opening: token.opening,
            },
            area,
            status_row: above(area),
            layout,
            side: false,
            host: true,
            shell: Some(token),
            overlays: Vec::new(),
            target: None,
            can_quote: false,
            can_retry_key: false,
        })
    }

    fn frame<'a>(&'a self, valid: &'a dyn Fn(&Fragment) -> bool) -> ReadFrame<'a> {
        ReadFrame {
            view: &self.view,
            layout: &self.layout,
            area: self.area,
            status_row: self.status_row,
            can_retry_key: self.can_retry_key,
            can_quote: self.can_quote,
            valid,
        }
    }

    fn valid(&self, m: &TimelineModel, f: &Fragment) -> bool {
        match self.view.surface {
            Surface::Timeline => m.presentation.read_valid(f),
            Surface::Reader => m.presentation.viewer().is_some_and(|v| v.read_valid(f)),
            Surface::Transcript => m.transcript.as_ref().is_some_and(|t| t.model.read_valid(f)),
            Surface::Shell => m.user_terminal.read_frame() == self.shell,
        }
    }

    fn quote_valid(&self, pane: &mut Workspace, span: Option<&TextSpan>) -> bool {
        let Some(span) = span else { return false };
        let model = pane.active().0;
        self.layout
            .fragments
            .iter()
            .filter(|f| f.start < span.end && f.end() > span.start)
            .all(|f| self.valid(model, f))
    }

    fn current(&self, ws: &mut Workspace) -> bool {
        if ws.root.screen_mode != ScreenMode::Fullscreen || ws.root.resume_wait.active() {
            return false;
        }
        let mut path = vec![identity(ws.root)];
        let (active, _) = ws.active();
        if identity(active) != path[0] {
            path.push(identity(active));
        }
        if self.side {
            let Some((root, editor, team)) = active.side_chat.reading_parts() else {
                return false;
            };
            path.push(identity(root));
            let (m, _) = team.current().unwrap_or((root, editor));
            if path.last() != Some(&identity(m)) {
                path.push(identity(m));
            }
            path == self.view.path
                && surface(m, false) == Some((self.view.surface, self.view.opening))
        } else if let Some(token) = self.shell {
            path == self.view.path && active.user_terminal.read_frame() == Some(token)
        } else {
            path == self.view.path
                && self.host == (active.side_chat.is_open() || active.user_terminal.is_open())
                && surface(active, self.host) == Some((self.view.surface, self.view.opening))
        }
    }
}

fn above(area: Rect) -> Option<Rect> {
    Some(Rect::new(area.x, area.y.checked_sub(1)?, area.width, 1))
}

impl Request {
    fn wire_id(&self) -> String {
        format!("s{}-{}", self.selection, self.id)
    }
}

impl ViewKey {
    fn wire(&self) -> String {
        let path = self
            .path
            .iter()
            .map(|p| format!("{}:{}@{}", p.session.len(), p.session, p.generation))
            .collect::<Vec<_>>()
            .join("/");
        format!("{path}/{:?}/{}", self.surface, self.opening)
    }
}

#[derive(Default)]
pub(crate) struct ReadingRuntime {
    controller: SelectionController,
    root: Option<PaneId>,
    frames: Vec<Published>,
    staged: Vec<Published>,
    writable: Option<DraftKey>,
    quote: Option<(Request, QuoteTicket)>,
    quote_invalidated: bool,
}

impl ReadingRuntime {
    pub(crate) fn begin(&mut self, ws: &mut Workspace) {
        let selected_side = self.controller.span().and_then(|_| {
            let frame = &self.frames[self.active()?];
            frame.current(ws).then_some(frame.side)
        });
        for side in [false, true] {
            if let Some(mut pane) = ws.pane(side) {
                pane.active().0.presentation_mut().reading_selection = selected_side == Some(side);
            }
        }
        // Resolve the opener before drawing borrows the active member's editor.
        self.writable = self.active().and_then(|i| {
            let p = &self.frames[i];
            let key = p.target.as_ref()?;
            let pane = ws.quote_pane(p.side)?;
            let (target, editor) = pane.team.draft_for(pane.root, pane.editor, key)?;
            target.draft_point(editor).ok().map(|_| key.clone())
        });
        let root = &ws.root;
        self.root = (root.screen_mode == ScreenMode::Fullscreen && !root.resume_wait.active())
            .then(|| identity(root));
        self.staged.clear();
    }

    pub(crate) fn paint(
        &mut self,
        m: &mut TimelineModel,
        editor: &TextArea,
        buf: &mut Buffer,
        show_main: bool,
    ) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let mut path = vec![root];
        if path[0] != identity(m) {
            path.push(identity(m));
        }
        let split = m.side_chat.is_open() || m.user_terminal.is_open();
        let show_main = show_main
            && !m
                .side_chat
                .reading_parts()
                .is_some_and(|(side, editor, team)| {
                    let (model, _) = team.current().unwrap_or((side, editor));
                    model.modal_overlay_open() || model.transcript_open()
                });
        if show_main && let Some(p) = Published::chat(m, editor, path.clone(), false, split) {
            self.stage(p, m, buf);
        }
        if let Some((side, editor, team)) = m.side_chat.reading_parts() {
            path.push(identity(side));
            let (child, input) = team.current().unwrap_or((side, editor));
            if path.last() != Some(&identity(child)) {
                path.push(identity(child));
            }
            if let Some(p) = Published::chat(child, input, path, true, false) {
                self.stage(p, child, buf);
            }
        } else if let Some(p) = Published::terminal(&m.user_terminal, path) {
            self.stage(p, m, buf);
        }
    }

    fn stage(&mut self, mut p: Published, m: &mut TimelineModel, buf: &mut Buffer) {
        if self.controller.view() == Some(&p.view) {
            p.can_quote = p.target.is_some() && p.target == self.writable;
            let invalid = {
                let valid = |f: &Fragment| p.valid(m, f);
                let frame = p.frame(&valid);
                let effects = self
                    .controller
                    .reduce(Input::Redraw, &frame, Instant::now());
                p.bar = self.controller.paint(&frame, buf);
                effects.contains(&Effect::Invalidated)
            };
            if invalid {
                self.quote_invalidated = true;
                m.set_transient_notice("正文已更新，选区已取消");
            }
        }
        self.staged.push(p);
    }

    pub(crate) fn publish(&mut self, ws: &mut Workspace) {
        std::mem::swap(&mut self.frames, &mut self.staged);
        self.staged.clear();
        if self
            .controller
            .view()
            .is_some_and(|view| !self.frames.iter().any(|p| p.view == *view))
        {
            self.quote_invalidated |= self.controller.span().is_some();
            self.controller.clear();
        }
        self.cleanup(ws);
    }

    fn cleanup(&mut self, ws: &mut Workspace) {
        if self.controller.copy().is_none() {
            self.quote = None;
        }
        if !self
            .controller
            .view()
            .is_some_and(|v| v.surface == Surface::Shell)
            || (!self.controller.captured() && self.controller.span().is_none())
        {
            ws.root.user_terminal.end_read();
            if let Some((child, _)) = ws.team.current() {
                child.user_terminal.end_read();
            }
        }
    }

    pub(crate) fn timeout(&self, max: Duration) -> Duration {
        self.controller.deadline().map_or(max, |at| {
            max.min(at.saturating_duration_since(Instant::now()))
        })
    }

    fn active(&self) -> Option<usize> {
        self.frames
            .iter()
            .position(|f| Some(&f.view) == self.controller.view())
    }

    pub(crate) fn tick(&mut self, ws: &mut Workspace, now: Instant) {
        if self.controller.deadline().is_some_and(|at| now >= at)
            && let Some(i) = self.active()
        {
            self.dispatch(ws, i, Input::Tick, now);
        }
    }

    pub(crate) fn event(&mut self, ws: &mut Workspace, event: &Event) -> bool {
        let now = Instant::now();
        match event {
            Event::Mouse(mouse) => {
                let pos = Position::new(mouse.column, mouse.row);
                match mouse.kind {
                    MouseEventKind::Down(MouseButton::Left) => {
                        self.quote_invalidated = false;
                        self.controller.release();
                        let hit = self.frames.iter().rposition(|p| {
                            p.bar.as_ref().is_some_and(|bar| bar.area.contains(pos))
                                || (p.area.contains(pos)
                                    && !p.overlays.iter().any(|r| r.contains(pos)))
                        });
                        if let Some(i) = hit {
                            let p = &self.frames[i];
                            if !p.current(ws) {
                                self.clear(ws);
                                return true;
                            }
                            if p.view.surface == Surface::Timeline
                                && !p.bar.as_ref().is_some_and(|bar| bar.area.contains(pos))
                                && ws.pane(p.side).is_some_and(|mut pane| {
                                    pane.active().0.presentation.read_chrome(pos)
                                })
                            {
                                self.clear(ws);
                                return false;
                            }
                            if let Some(token) = p.shell
                                && !ws.active().0.user_terminal.freeze_read(token)
                            {
                                self.clear(ws);
                                return true;
                            }
                            let click = p.frame(&|_| true).click(pos);
                            return self.dispatch(ws, i, Input::Down(pos, click), now);
                        }
                    }
                    MouseEventKind::Drag(MouseButton::Left)
                    | MouseEventKind::Up(MouseButton::Left)
                        if self.controller.captured() =>
                    {
                        let up = mouse.kind == MouseEventKind::Up(MouseButton::Left);
                        if let Some(i) = self.active() {
                            let input = if up {
                                Input::Up(pos, self.frames[i].frame(&|_| true).click(pos))
                            } else {
                                Input::Move(pos)
                            };
                            self.dispatch(ws, i, input, now);
                        }
                        if up {
                            self.controller.release();
                        }
                        return true;
                    }
                    MouseEventKind::Moved | MouseEventKind::Drag(_) | MouseEventKind::Up(_) => {
                        return false;
                    }
                    _ => (),
                }
            }
            Event::Key(k) => {
                if k.kind == KeyEventKind::Release {
                    return false;
                }
                let quoting = k.code == KeyCode::Char('r') && k.modifiers == KeyModifiers::ALT;
                if quoting && !ws.active().0.user_terminal.is_open() {
                    if k.kind == KeyEventKind::Repeat {
                        return true;
                    }
                    if std::mem::take(&mut self.quote_invalidated) {
                        ws.active().0.set_transient_notice("选区已失效，请重新选择");
                        return true;
                    }
                }
                self.quote_invalidated = false;
                if let Some(i) = self.active()
                    && !ws.active().0.user_terminal.is_open()
                {
                    let input = match (k.code, k.modifiers) {
                        (KeyCode::Esc, KeyModifiers::NONE) => Some(Input::Escape),
                        (KeyCode::Char('r'), KeyModifiers::ALT) => {
                            Some(Input::Action(Action::Quote))
                        }
                        (KeyCode::Char('y'), KeyModifiers::NONE) => {
                            Some(Input::Action(Action::Retry))
                        }
                        _ => None,
                    };
                    if let Some(input) = input
                        && self.dispatch(ws, i, input, now)
                    {
                        return true;
                    }
                }
            }
            Event::FocusGained => return false,
            Event::FocusLost | Event::Resize(..) => {
                self.quote_invalidated |= self.controller.span().is_some();
            }
            Event::Paste(_) => self.quote_invalidated = false,
        }
        self.clear(ws);
        false
    }

    fn clear(&mut self, ws: &mut Workspace) {
        if self.controller.view().is_some() {
            self.controller.clear();
            self.cleanup(ws);
            ws.root.dirty = true;
        }
    }

    pub(crate) fn receipt(&mut self, ws: &mut Workspace, receipt: SelectionReceipt) {
        let Some(i) = self.active() else { return };
        let Some(req) = self.controller.copy() else {
            return;
        };
        let now = Instant::now();
        match &receipt {
            SelectionReceipt::Copy {
                request_id,
                view,
                status,
            } if req.wire_id() == *request_id && req.view.wire() == *view => {
                let status = match status {
                    CopyStatus::Clipboard => Status::Clipboard,
                    CopyStatus::Sent => Status::Sent,
                    CopyStatus::Failed(_) => Status::Failed,
                };
                self.dispatch(ws, i, Input::CopyResult(req.clone(), status), now);
            }
            SelectionReceipt::Quote { .. }
                if self
                    .quote
                    .as_ref()
                    .is_some_and(|(_, ticket)| ticket.matches(&receipt)) =>
            {
                let p = &self.frames[i];
                if !p.current(ws) {
                    self.clear(ws);
                    return;
                }
                let (request, ticket) = self.quote.take().unwrap();
                let ok = ws.quote_pane(p.side).is_some_and(|mut pane| {
                    if !p.quote_valid(&mut pane, self.controller.span()) {
                        return false;
                    }
                    let Some(key) = &p.target else { return false };
                    let Some((model, editor)) = pane.team.draft_for(pane.root, pane.editor, key)
                    else {
                        return false;
                    };
                    ticket
                        .finish(model, editor, &p.view.wire(), &receipt)
                        .is_ok()
                });
                self.finish_quote(ws, i, request, ok);
            }
            _ => (),
        }
    }

    fn finish_quote(&mut self, ws: &mut Workspace, i: usize, req: Request, ok: bool) {
        let p = &self.frames[i];
        self.controller.reduce(
            Input::QuoteResult(req, ok),
            &p.frame(&|_| true),
            Instant::now(),
        );
        let side = side_window(ws, p.side);
        if let Some(mut pane) = ws.pane(p.side) {
            let m = pane.active().0;
            if !ok {
                m.set_transient_notice("无法引用，草稿或原文已变化");
            } else if p.view.surface == Surface::Reader {
                m.presentation.close_viewer();
            } else if p.view.surface == Surface::Transcript
                && let Some(mut action) = m.close_transcript()
            {
                action.side_window = side;
                pane.send(action);
            }
        }
        ws.root.dirty = true;
    }

    fn quote(&mut self, ws: &mut Workspace, i: usize, req: Request, excerpt: Excerpt) {
        let p = &self.frames[i];
        let side = side_window(ws, p.side);
        let result = (|| {
            if p.side && side.is_none() {
                return None;
            }
            let mut pane = ws.quote_pane(p.side)?;
            if !p.quote_valid(&mut pane, self.controller.span()) {
                return None;
            }
            let chat = pane.root.draft_key()?.window;
            let (model, editor) =
                pane.team
                    .draft_for(pane.root, pane.editor, p.target.as_ref()?)?;
            let point = model.draft_point(editor).ok()?;
            if let Some(source) = excerpt.source
                && p.view.surface != Surface::Transcript
            {
                let (ticket, action) = point
                    .quote(
                        chat,
                        side,
                        p.view.wire(),
                        source.seq,
                        source.bytes,
                        excerpt.text,
                    )
                    .ok()?;
                pane.send(action);
                Some(Some(ticket))
            } else {
                point.insert_quote(model, editor, excerpt.text).ok()?;
                Some(None)
            }
        })();
        if let Some(Some(ticket)) = result {
            self.quote = Some((req, ticket));
        } else {
            self.finish_quote(ws, i, req, result.is_some());
        }
    }

    fn dispatch(&mut self, ws: &mut Workspace, i: usize, input: Input, now: Instant) -> bool {
        let p = &self.frames[i];
        if !p.current(ws) {
            self.clear(ws);
            return true;
        }
        let shared = ws.shared;
        let manual = ws.root.display_items.get("copyOnSelect") == Some(&false);
        let mut pane = ws.pane(p.side).unwrap();
        let m = pane.active().0;
        self.controller.manual_copy = manual || m.display_items.get("copyOnSelect") == Some(&false);
        let valid = |f: &Fragment| p.valid(m, f);
        let effects = self
            .controller
            .reduce_frame(input, &p.frame(&valid), now, p.bar.as_ref());
        let mut quote = None;
        let mut consumed = true;
        for effect in effects {
            match effect {
                Effect::Pass => consumed = false,
                Effect::Consumed => (),
                Effect::Invalidated => {
                    self.quote_invalidated = true;
                    m.set_transient_notice("正文已更新，选区已取消");
                }
                Effect::QuoteUnavailable => m.set_transient_notice("当前草稿不可写，无法引用"),
                Effect::Copy(req, excerpt) => {
                    shared.sink.lock().unwrap().push(TuiAction::selection_copy(
                        req.wire_id(),
                        req.view.wire(),
                        excerpt.text.to_string(),
                    ))
                }
                Effect::Quote(req, excerpt) => quote = Some((req, excerpt)),
                Effect::Click(_, click) | Effect::Double(click) => {
                    let pos = match effect {
                        Effect::Click(pos, _) => Some(pos),
                        _ => None,
                    };
                    match p.view.surface {
                        Surface::Timeline => m.presentation.read_click(click, pos, p.area),
                        Surface::Reader => {
                            if let Some(pos) = pos {
                                m.presentation.select_reader_block_at(pos.x, pos.y);
                            }
                        }
                        _ => (),
                    }
                }
                Effect::Pin | Effect::Pan(_) => {
                    let delta = match effect {
                        Effect::Pan(n) => n,
                        _ => 0,
                    };
                    let moved = match p.view.surface {
                        Surface::Timeline => m.presentation.pan_read(delta),
                        Surface::Reader => delta != 0 && m.presentation.viewer_scroll(delta.into()),
                        Surface::Transcript => m
                            .transcript
                            .as_mut()
                            .is_some_and(|t| t.model.pan_read(delta)),
                        Surface::Shell => m.user_terminal.pan_read(delta),
                    };
                    if delta != 0 && !moved {
                        self.controller
                            .reduce(Input::Boundary, &p.frame(&|_| true), now);
                    }
                }
            }
        }
        if let Some((req, excerpt)) = quote {
            self.quote(ws, i, req, excerpt);
        }
        self.cleanup(ws);
        ws.root.dirty |= consumed;
        consumed
    }
}

fn side_window(ws: &mut Workspace, side: bool) -> Option<SideWindow> {
    if !side {
        return None;
    }
    let parent = ws.root.draft_key()?.window;
    Some(SideWindow {
        parent: parent.session_id,
        generation: parent.generation,
        opening: ws.root.side_chat.opening(),
        child: ws.root.side_chat.reading_parts()?.0.session_id.clone(),
    })
}

#[cfg(test)]
mod tests;

// Remove covered clusters from both hit testing and the frozen text. A hole
// breaks provenance even if the two visible pieces came from one message.
fn exclude(layout: &mut Layout, area: Rect, overlay: Rect) {
    let cover = area.intersection(overlay);
    if cover.is_empty() {
        return;
    }
    let mut hidden = std::collections::BTreeMap::<PartKey, Vec<Range<usize>>>::new();
    layout.runs.retain(|run| {
        let y = area.y + run.row;
        if y < cover.y
            || y >= cover.bottom()
            || area.x + run.cells.end <= cover.x
            || area.x + run.cells.start >= cover.right()
        {
            return true;
        }
        let ranges = hidden.entry(run.span.start.part).or_default();
        if let Some(r) = ranges.last_mut()
            && r.end == run.span.start.byte
        {
            r.end = run.span.end.byte;
        } else {
            ranges.push(run.span.start.byte..run.span.end.byte);
        }
        false
    });
    if hidden.is_empty() {
        return;
    }
    let rows = std::mem::take(&mut layout.fragments);
    for row in rows {
        let Some(ranges) = hidden.get(&row.start.part) else {
            layout.fragments.push(row);
            continue;
        };
        let end = row.end().byte;
        let mut cursor = row.start.byte;
        let mut push = |start: usize, stop: usize| {
            if start >= stop {
                return;
            }
            layout.fragments.push(Fragment {
                start: TextPoint {
                    byte: start,
                    ..row.start
                },
                before: if start == row.start.byte {
                    row.before.clone()
                } else {
                    Break::Block
                },
                text: row.text[start - row.start.byte..stop - row.start.byte].into(),
                source: None,
                version: row.version,
            });
        };
        for range in ranges {
            if range.end <= cursor || range.start >= end {
                continue;
            }
            push(cursor, range.start);
            cursor = range.end;
        }
        push(cursor, end);
    }
}
