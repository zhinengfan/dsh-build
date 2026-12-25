use std::collections::{HashMap, VecDeque};
use std::sync::mpsc::{self, Receiver, SyncSender};

use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::vte::ansi;
use crossterm::event::{
    KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::{Position, Rect};
use serde::Deserialize;

use crate::dto::{PresentationEvent, TuiAction, kind};
use crate::i18n::{k, tr};
use crate::render::split_drawer::{SplitDrawerGeometry, split_drawer_geometry};
use crate::terminal::Frame;

mod input;
pub(crate) mod reading;
mod render;
#[cfg(test)]
mod tests;

use input::encode_key;
use reading::{FrozenGrid, TerminalFrame};
use render::clamp_body;

// The controller's default resize bounds are 500 columns by 200 rows.
const MAX_COLS: u16 = 500;
const MAX_ROWS: u16 = 200;
const SCROLLBACK_ROWS: usize = 1000;

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct Attachment {
    session_id: String,
    terminal_id: String,
    attachment_id: String,
}

impl Attachment {
    fn action(&self, action_type: &str) -> TuiAction {
        let mut action = TuiAction::cancel();
        action.r#type = action_type.into();
        action.session_id = Some(self.session_id.clone());
        action.terminal_id = Some(self.terminal_id.clone());
        action.attachment_id = Some(self.attachment_id.clone());
        action
    }

    fn input(&self, data: String) -> TuiAction {
        let mut action = self.action("user-terminal-input");
        action.data = Some(data);
        action
    }
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum State {
    Running,
    Exited,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
struct Size {
    cols: u16,
    rows: u16,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.screen_lines()
    }

    fn screen_lines(&self) -> usize {
        self.rows.into()
    }

    fn columns(&self) -> usize {
        self.cols.into()
    }
}

impl Size {
    fn valid(self) -> bool {
        self.cols >= 2 && self.rows >= 1 && self.cols <= MAX_COLS && self.rows <= MAX_ROWS
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot<'a> {
    screen: &'a str,
    state: State,
    writable: bool,
    #[serde(flatten)]
    size: Size,
    submission_id: Option<&'a str>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Status<'a> {
    state: State,
    writable: bool,
    exit_code: Option<i32>,
    message: Option<&'a str>,
}

pub(crate) enum UserTerminalMouse {
    Detach(TuiAction),
    Handled,
    Pass,
}

#[derive(Default)]
pub(crate) struct UserTerminalSurface {
    view: Option<UserTerminal>,
    pending: VecDeque<String>,
    window_size: Option<Size>,
    detached: Option<Attachment>,
    background: HashMap<String, String>,
    detach_on_reset: Option<TuiAction>,
    outer_rect: Option<Rect>,
    close_rect: Option<Rect>,
}

impl UserTerminalSurface {
    pub(crate) fn open_action(
        &mut self,
        session_id: Option<&str>,
        submission_id: String,
    ) -> TuiAction {
        if session_id.is_some() {
            self.pending.push_back(submission_id.clone());
        }
        let mut action = TuiAction::shell_execute(submission_id, "");
        action.session_id = session_id.map(str::to_owned);
        if let Some(size) = self.window_size {
            action.cols = Some(size.cols.into());
            action.rows = Some(size.rows.into());
        }
        action
    }

    pub(crate) fn settle_request(&mut self, submission_id: &str) {
        self.pending.retain(|id| id != submission_id);
    }

    pub(crate) fn set_drawer_window(&mut self, area: Rect, split_possible: bool) {
        let geom = split_drawer_geometry(area, split_possible, tr(k::USER_TERMINAL_CLOSE_BTN));
        let viewport = clamp_body(geom.inner);
        let size = Size {
            cols: viewport.width,
            rows: viewport.height,
        };
        self.window_size = size.valid().then_some(size);
    }

    pub(crate) fn record_drawer_geometry(&mut self, geom: &SplitDrawerGeometry) {
        self.outer_rect = Some(geom.outer);
        self.close_rect = geom.close_hit;
    }

    pub(crate) fn apply(&mut self, event: &PresentationEvent, session_id: Option<&str>) {
        if event.kind == kind::USER_TERMINAL_STATE
            && let Some(address) = event.payload.get("sessionId").and_then(|id| id.as_str())
            && let Some(id) = event.payload.get("terminalId").and_then(|id| id.as_str())
            && event
                .session_id
                .as_deref()
                .is_none_or(|scope| scope == address)
            && event.payload.get("state").and_then(|state| state.as_str()) == Some("exited")
        {
            if self
                .background
                .get(address)
                .is_some_and(|saved| saved == id)
            {
                self.background.remove(address);
            }
            if self.view.as_ref().is_some_and(|view| {
                view.attachment.session_id == address
                    && view.attachment.terminal_id == id
                    && event
                        .payload
                        .get("attachmentId")
                        .and_then(|id| id.as_str())
                        .is_none_or(|id| id == view.attachment.attachment_id)
            }) {
                self.view = None;
            }
            return;
        }
        let Ok(attachment) = Attachment::deserialize(&event.payload) else {
            return;
        };
        let address = attachment.session_id.as_str();
        if address.is_empty()
            || session_id != Some(address)
            || event.session_id.as_deref().is_some_and(|id| id != address)
            || attachment.terminal_id.is_empty()
            || attachment.attachment_id.is_empty()
        {
            return;
        }

        let current = self
            .view
            .as_ref()
            .is_some_and(|view| view.attachment == attachment);
        if event.kind == kind::USER_TERMINAL_SNAPSHOT {
            let Ok(snapshot) = Snapshot::deserialize(&event.payload) else {
                return;
            };
            if !snapshot.size.valid() || self.detached.as_ref() == Some(&attachment) {
                return;
            }
            if !current {
                let request = match snapshot.submission_id {
                    Some(id) => self.pending.iter().position(|pending| pending == id),
                    None => (!self.pending.is_empty()).then_some(0),
                };
                let Some(request) = request else {
                    return;
                };
                self.pending.drain(..=request);
            }
            if matches!(snapshot.state, State::Running) {
                self.background.remove(address);
                self.view = Some(UserTerminal::new(attachment, snapshot));
            }
            return;
        }

        let Some(view) = self.view.as_mut().filter(|_| current) else {
            return;
        };
        match event.kind.as_str() {
            kind::USER_TERMINAL_OUTPUT => {
                if let Some(data) = event.payload.get("data").and_then(|value| value.as_str()) {
                    view.parser.advance(&mut view.term, data.as_bytes());
                    view.live_changed();
                }
            }
            kind::USER_TERMINAL_STATE => {
                if let Ok(status) = Status::deserialize(&event.payload) {
                    view.state = status.state;
                    view.writable = status.writable;
                    view.exit_code = status.exit_code;
                    view.message = status
                        .message
                        .map(|msg| msg.chars().filter(|c| !c.is_control()).collect());
                }
            }
            _ => {}
        }
    }

    pub(crate) fn is_open(&self) -> bool {
        self.view.is_some()
    }

    pub(crate) fn has_background(&self, session: Option<&str>) -> bool {
        session.is_some_and(|id| self.background.contains_key(id))
    }

    pub(crate) fn reset(&mut self) {
        if let Some(action) = self.detach() {
            self.detach_on_reset = Some(action);
        }
        self.pending.clear();
    }

    fn detach(&mut self) -> Option<TuiAction> {
        let view = self.view.take()?;
        let action = view.attachment.action("user-terminal-detach");
        self.background.insert(
            view.attachment.session_id.clone(),
            view.attachment.terminal_id.clone(),
        );
        self.detached = Some(view.attachment);
        self.outer_rect = None;
        self.close_rect = None;
        self.pending.clear();
        Some(action)
    }

    pub(crate) fn key(&mut self, key: &KeyEvent) -> Option<TuiAction> {
        if key.kind == KeyEventKind::Release {
            return None;
        }
        if (key.modifiers == KeyModifiers::ALT && key.code == KeyCode::Left)
            // Crossterm decodes the legacy Ctrl+] byte (0x1d) as Ctrl+5.
            || (key.modifiers == KeyModifiers::CONTROL && matches!(key.code, KeyCode::Char(']' | '5')))
        {
            return self.detach();
        }

        if key.modifiers.is_empty()
            && let Some(view) = self.view.as_mut()
        {
            let scroll = match key.code {
                KeyCode::PageUp => Scroll::PageUp,
                KeyCode::PageDown => Scroll::PageDown,
                _ => return self.write_key(key),
            };
            view.term.scroll_display(scroll);
            return None;
        }
        self.write_key(key)
    }

    fn write_key(&mut self, key: &KeyEvent) -> Option<TuiAction> {
        let view = self.view.as_mut().filter(|view| view.can_write())?;
        let data = encode_key(key, *view.term.mode())?;
        view.term.scroll_display(Scroll::Bottom);
        Some(view.attachment.input(data))
    }

    pub(crate) fn paste(&mut self, text: &str) -> Option<TuiAction> {
        let view = self.view.as_mut().filter(|view| view.can_write())?;
        if text.is_empty() {
            return None;
        }
        let text = text.replace("\r\n", "\r").replace('\n', "\r");
        let data = if view.term.mode().contains(TermMode::BRACKETED_PASTE) {
            format!("\x1b[200~{}\x1b[201~", text.replace('\x1b', ""))
        } else {
            text
        };
        view.term.scroll_display(Scroll::Bottom);
        Some(view.attachment.input(data))
    }

    pub(crate) fn mouse(&mut self, kind: MouseEventKind) {
        let Some(view) = &mut self.view else {
            return;
        };
        let lines = match kind {
            MouseEventKind::ScrollUp => 3,
            MouseEventKind::ScrollDown => -3,
            _ => return,
        };
        view.term.scroll_display(Scroll::Delta(lines));
    }

    pub(crate) fn mouse_event(&mut self, mouse: &MouseEvent) -> UserTerminalMouse {
        if self.view.is_none() {
            return UserTerminalMouse::Pass;
        }
        let pos = Position::new(mouse.column, mouse.row);
        if mouse.kind == MouseEventKind::Down(MouseButton::Left)
            && self.close_rect.is_some_and(|rect| rect.contains(pos))
        {
            return match self.detach() {
                Some(action) => UserTerminalMouse::Detach(action),
                None => UserTerminalMouse::Handled,
            };
        }
        if matches!(
            mouse.kind,
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown
        ) {
            if self.outer_rect.is_none_or(|rect| rect.contains(pos)) {
                self.mouse(mouse.kind);
                return UserTerminalMouse::Handled;
            }
            return UserTerminalMouse::Pass;
        }
        if self.outer_rect.is_none_or(|rect| rect.contains(pos)) {
            UserTerminalMouse::Handled
        } else {
            UserTerminalMouse::Pass
        }
    }

    pub(crate) fn pending_drawer_actions(
        &mut self,
        area: Rect,
        split_possible: bool,
    ) -> Vec<TuiAction> {
        self.set_drawer_window(area, split_possible);
        self.drain_pending_actions()
    }

    fn drain_pending_actions(&mut self) -> Vec<TuiAction> {
        let mut actions: Vec<_> = self.detach_on_reset.take().into_iter().collect();
        let Some(view) = self.view.as_mut() else {
            return actions;
        };
        if !view.can_write() {
            for _ in view.replies.try_iter() {}
            return actions;
        }
        actions.extend(
            view.replies
                .try_iter()
                .map(|reply| view.attachment.input(reply)),
        );
        if let Some(size) = self.window_size.filter(|size| *size != view.size) {
            view.resume_live();
            view.term.resize(size);
            view.size = size;
            let mut action = view.attachment.action("user-terminal-resize");
            action.cols = Some(size.cols.into());
            action.rows = Some(size.rows.into());
            actions.push(action);
        }
        actions
    }

    pub(crate) fn render_in_drawer(&mut self, frame: &mut Frame<'_>, geom: &SplitDrawerGeometry) {
        if let Some(view) = &mut self.view {
            let body = clamp_body(geom.inner);
            if view.frozen.is_some()
                && view.painted.map(|f| f.body) != view.frame(body).map(|f| f.body)
            {
                view.resume_live();
            }
            view.render_in_drawer(frame, geom);
            view.painted = view.frame(body);
        }
    }
}

struct Replies(SyncSender<String>);

impl EventListener for Replies {
    fn send_event(&self, event: Event) {
        if let Event::PtyWrite(reply) = event {
            let _ = self.0.try_send(reply);
        }
    }
}

struct UserTerminal {
    attachment: Attachment,
    state: State,
    writable: bool,
    exit_code: Option<i32>,
    message: Option<String>,
    size: Size,
    opening: u64,
    version: u64,
    painted: Option<TerminalFrame>,
    frozen: Option<Box<FrozenGrid>>,
    term: Term<Replies>,
    parser: ansi::Processor,
    replies: Receiver<String>,
}

impl UserTerminal {
    fn new(attachment: Attachment, snapshot: Snapshot<'_>) -> Self {
        let config = Config {
            scrolling_history: SCROLLBACK_ROWS,
            ..Config::default()
        };
        let (sender, replies) = mpsc::sync_channel(32);
        let mut term = Term::new(config, &snapshot.size, Replies(sender));
        let mut parser = ansi::Processor::new();
        parser.advance(&mut term, snapshot.screen.as_bytes());
        // Only live output can request a response from this attachment.
        for _ in replies.try_iter() {}
        Self {
            attachment,
            state: snapshot.state,
            writable: snapshot.writable,
            exit_code: None,
            message: None,
            size: snapshot.size,
            opening: reading::next_opening(),
            version: 0,
            painted: None,
            frozen: None,
            term,
            parser,
            replies,
        }
    }

    fn can_write(&self) -> bool {
        matches!(self.state, State::Running) && self.writable
    }
}
