use super::modal_sheet::ModalLayer;
use crossterm::event::{Event as TerminalEvent, KeyCode, KeyEvent, KeyEventKind, MouseEvent};
use ratatui::{buffer::Buffer, layout::Rect};
use ratcn::runtime::{
    Component, DeclareCtx, Event, EventCtx, EventResult, MouseButton, MouseKind, PaintCtx, Ratcn,
    ScopeOptions, ScrollDirection,
};
use std::time::{Duration, Instant};

// Press-only terminals can wait 500–660 ms before the first repeat.
const LEGACY_KEY_QUIET: Duration = Duration::from_secs(1);

#[derive(Clone, Debug)]
pub(crate) enum UiIntent {
    Key(UiSurface, KeyEvent),
    Pointer(PointerTarget, MouseEvent),
    ModelRow(crate::model_picker::ModelDetailsTarget),
    ModelImageChoice(bool),
    Auxiliary(super::auxiliary::Target),
    Directory(String),
    DeleteChoice(super::DeleteDecision),
    DiscardChoice(bool),
    PageAction(crate::shortcuts::PageCommand),
    ResumeRow(String),
    ResumeMore((Option<u32>, u32, u32, u32)),
    LoginTarget(String),
    LoginOption(String, Option<u32>),
    RewindTurn(u32),
    RewindConfirm(u32, usize),
    JumpTurn(u64),
    PermissionOption(String),
    PresetRow(String),
    DoctorRow(usize),
    McpRow(String, u32),
    DiagnosticKey(KeyEvent, Option<(String, u32)>),
    TodoRow(usize),
    TeamRow(String),
    TeamMember(String),
    Queue(crate::submission_queue::QueueHover),
    OpenPreset,
    RestoreParkedCard,
    Approval(String, KeyEvent),
    StatusHover(crate::status_hover::VisibleStatusField),
    ShortcutPage,
    Paste(UiSurface, String),
    Search,
    SettingsRow(crate::settings_picker::SettingsHitRow),
    ScopeTab(usize),
    ConfigScope(String),
    ConfigItem(String, bool),
    ConfigPreset(Option<bool>),
    Scroll(isize),
    Help,
    HelpHover,
    Dismiss,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PointerTarget {
    Timeline,
    Composer,
    Reader,
    Transcript,
}

#[derive(Default)]
pub(crate) struct UiInput {
    pub(crate) key: Option<KeyEvent>,
    mouse: Option<MouseEvent>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum UiSurface {
    #[default]
    Workspace,
    Sheet(ModalLayer),
    Card,
    Reader,
    Shortcuts,
    Transcript,
}

#[derive(Default, Debug)]
pub(crate) struct UiRuntime {
    pub(crate) surface: UiSurface,
    pub(crate) panel_rect: Option<Rect>,
    pub(crate) composer_needs_release: bool,
    pub(super) transition_key: Option<(KeyCode, Instant)>,
    reports_enter_release: bool,
    guard_card_char: bool,
    ignored_press: bool,
    pub(crate) last_card_click: Option<(u16, u16, std::time::Instant)>,
    pub(crate) tree: Ratcn<UiInput, UiIntent>,
}

impl UiRuntime {
    pub(crate) fn workspace(
        &mut self,
        buffer: &mut Buffer,
        area: Rect,
        composer: Option<Rect>,
        surface: UiSurface,
        mut declare: impl FnMut(&mut UiDeclaration<'_>),
    ) {
        self.surface = surface;
        self.panel_rect = None;
        self.tree.render_into(
            buffer,
            area,
            &UiInput::default(),
            crate::theme::ratcn_theme(),
            |ctx| {
                UiLeaf::keys(surface).declare(ctx, "workspace-keys", area);
                UiLeaf::pointer(PointerTarget::Timeline).declare(ctx, "timeline", area);
                if let Some(composer) = composer {
                    UiLeaf::pointer(PointerTarget::Composer).declare(ctx, "composer", composer);
                }
                declare(ctx);
            },
        );
    }

    pub(crate) fn sheet(
        &mut self,
        buffer: &mut Buffer,
        area: Rect,
        panel: Rect,
        sheet: ModalLayer,
        mut declare: impl FnMut(&mut UiDeclaration<'_>),
    ) {
        self.modal_surface(buffer, area, panel, UiSurface::Sheet(sheet), |ctx| {
            UiLeaf::click(UiIntent::Dismiss).declare(ctx, "outside", area);
            UiLeaf::keys(UiSurface::Sheet(sheet)).declare(ctx, "panel", panel);
            declare(ctx);
        });
    }

    pub(crate) fn modal_surface(
        &mut self,
        buffer: &mut Buffer,
        area: Rect,
        panel: Rect,
        surface: UiSurface,
        mut declare: impl FnMut(&mut UiDeclaration<'_>),
    ) {
        self.surface = surface;
        let panel = panel.intersection(area).intersection(buffer.area);
        self.panel_rect = (!panel.is_empty()).then_some(panel);
        // The domain view paints through the local Frame. Keep only its
        // panel pixels above ratcn's backdrop, which dims the frozen parent.
        let pixels: std::rc::Rc<[_]> = panel
            .positions()
            .map(|position| buffer[position].clone())
            .collect();
        self.tree.render_into(
            buffer,
            area,
            &UiInput::default(),
            crate::theme::ratcn_theme(),
            |ctx| {
                ctx.modal_scope("active-sheet", area, ScopeOptions::default(), |ctx| {
                    let pixels = pixels.clone();
                    ctx.paint(move |ctx| {
                        ctx.with_buffer(panel, |clip, buffer| {
                            for (position, cell) in panel.positions().zip(pixels.iter()) {
                                if clip.contains(position) {
                                    buffer[position] = cell.clone();
                                }
                            }
                        });
                    });
                    declare(ctx);
                });
            },
        );
    }

    pub(crate) fn hidden(&mut self, buffer: &mut Buffer, area: Rect, surface: UiSurface) {
        self.surface = surface;
        self.panel_rect = None;
        self.tree.render_into(
            buffer,
            area,
            &UiInput::default(),
            crate::theme::ratcn_theme(),
            |ctx| {
                UiLeaf {
                    escape_only: true,
                    ..UiLeaf::keys(surface)
                }
                .declare(ctx, "hidden-close", area);
            },
        );
    }

    pub(crate) fn cancel_pointer(&mut self) {
        self.tree.handle_event(
            Event::Mouse(ratcn::runtime::MouseEvent {
                kind: MouseKind::Exited,
                column: 0,
                row: 0,
                modifiers: Default::default(),
            }),
            &UiInput::default(),
        );
    }

    pub(super) fn guard_transition(&mut self, code: KeyCode) {
        self.transition_key = Some((code, Instant::now()));
        self.ignored_press = false;
        self.guard_card_char = false;
    }

    pub(super) fn inherit_key_guard(&mut self, previous: &Self) {
        self.transition_key = previous.transition_key;
        self.reports_enter_release = previous.reports_enter_release;
        self.ignored_press = previous.ignored_press;
        self.guard_card_char = previous.guard_card_char;
    }

    // A legacy PTY sends another Press, even when the user is still holding
    // the digit that answered the previous card. Other pages keep their own
    // key semantics, and a release always allows the next deliberate press.
    pub(super) fn guard_card_transition(&mut self, code: KeyCode) {
        self.guard_transition(code);
        self.guard_card_char = matches!(code, KeyCode::Char(_));
    }

    pub(crate) fn card_quiet_hint(&self) -> bool {
        self.guard_card_char
            && self.ignored_press
            && self
                .transition_key
                .is_some_and(|(_, at)| at.elapsed() < LEGACY_KEY_QUIET)
    }

    pub(crate) fn enter_quiet_hint(&self) -> bool {
        self.ignored_press
            && matches!(self.transition_key, Some((KeyCode::Enter, at)) if at.elapsed() < LEGACY_KEY_QUIET)
    }

    // Ratcn drops releases. Observe Enter itself before dispatch, since a
    // terminal can report releases for other keys while sending Enter as CR.
    pub(super) fn transition_tail(&mut self, key: &KeyEvent) -> bool {
        if key.kind == KeyEventKind::Release {
            self.reports_enter_release |= key.code == KeyCode::Enter;
            if self
                .transition_key
                .is_some_and(|(code, _)| key.code == code)
            {
                self.transition_key = None;
            }
            return false;
        }
        let Some((code, at)) = self.transition_key else {
            return false;
        };
        let repeated = key.code == code
            && match code {
                KeyCode::Enter => {
                    self.reports_enter_release
                        || key.kind == KeyEventKind::Repeat
                        || at.elapsed() < LEGACY_KEY_QUIET
                }
                _ => {
                    key.modifiers.is_empty()
                        && (key.kind == KeyEventKind::Repeat
                            || (self.guard_card_char && at.elapsed() < LEGACY_KEY_QUIET))
                }
            };
        // Restart the quiet period on every repeat so a long hold cannot leak.
        self.transition_key = repeated.then(|| (code, Instant::now()));
        self.ignored_press = repeated
            && key.kind == KeyEventKind::Press
            && (self.guard_card_char || (code == KeyCode::Enter && !self.reports_enter_release));
        repeated
    }

    pub(crate) fn key(&mut self, key: KeyEvent) -> Option<(UiSurface, KeyEvent)> {
        if self.transition_tail(&key) {
            return None;
        }
        let input = UiInput {
            key: Some(key),
            mouse: None,
        };
        match self.tree.handle_event(TerminalEvent::Key(key), &input) {
            EventResult::Emit(UiIntent::Key(owner, raw)) if owner == self.surface => {
                Some((owner, raw))
            }
            _ => None,
        }
    }

    pub(crate) fn paste(&mut self, text: String) -> Option<(UiSurface, String)> {
        match self
            .tree
            .handle_event(Event::Paste(text), &UiInput::default())
        {
            EventResult::Emit(UiIntent::Paste(owner, text)) if owner == self.surface => {
                Some((owner, text))
            }
            _ => None,
        }
    }

    pub(crate) fn mouse(&mut self, event: MouseEvent) -> Option<UiIntent> {
        let input = UiInput {
            key: None,
            mouse: Some(event),
        };
        match self.tree.handle_event(TerminalEvent::Mouse(event), &input) {
            EventResult::Emit(intent) => Some(intent),
            _ => None,
        }
    }
}

pub(crate) type UiDeclaration<'a> = DeclareCtx<'a, UiInput, UiIntent>;
pub(crate) type UiPaint<'a> = PaintCtx<'a, UiInput>;
type Paint = Box<dyn Fn(&mut UiPaint<'_>)>;

#[derive(Default)]
pub(crate) struct UiLeaf {
    key: Option<UiSurface>,
    escape_only: bool,
    scroll: bool,
    motion: Option<UiIntent>,
    pointer: Option<PointerTarget>,
    click: Option<UiIntent>,
    paint: Option<Paint>,
}

impl UiLeaf {
    pub(crate) fn click(intent: UiIntent) -> Self {
        Self {
            click: Some(intent),
            ..Self::default()
        }
    }

    pub(crate) fn pointer(target: PointerTarget) -> Self {
        Self {
            pointer: Some(target),
            ..Self::default()
        }
    }

    pub(crate) fn keys(owner: UiSurface) -> Self {
        Self {
            key: Some(owner),
            ..Self::default()
        }
    }

    pub(crate) fn help() -> Self {
        Self::click(UiIntent::Help).on_motion(UiIntent::HelpHover)
    }

    pub(crate) fn scrolling(mut self) -> Self {
        self.scroll = true;
        self
    }

    pub(crate) fn with_motion(mut self) -> Self {
        self.motion = self.click.clone();
        self
    }

    pub(crate) fn on_motion(mut self, intent: UiIntent) -> Self {
        self.motion = Some(intent);
        self
    }

    pub(crate) fn hover(self, area: Rect) -> Self {
        let scope_tab = matches!(self.click, Some(UiIntent::ScopeTab(_)));
        self.painted(move |ctx| {
            if ctx.hovered() {
                let primary = ctx.theme.primary;
                ctx.with_buffer(area, |area, buffer| {
                    let first = &buffer[(area.x, area.y)];
                    let selected = crate::theme::selection_row_style();
                    if !selected
                        .add_modifier
                        .contains(ratatui::style::Modifier::REVERSED)
                        && selected
                            .bg
                            .is_some_and(|bg| bg != ratatui::style::Color::Reset && bg == first.bg)
                        || scope_tab
                            && primary != ratatui::style::Color::Reset
                            && first.bg == primary
                        || first.modifier.contains(ratatui::style::Modifier::REVERSED)
                    {
                        return;
                    }
                    buffer.set_style(area, crate::theme::sheet_hover_style());
                });
            }
        })
    }

    pub(crate) fn painted(mut self, paint: impl Fn(&mut UiPaint<'_>) + 'static) -> Self {
        self.paint = Some(Box::new(paint));
        self
    }

    pub(crate) fn declare(
        self,
        ctx: &mut UiDeclaration<'_>,
        id: impl Into<ratcn::runtime::ChildId>,
        area: Rect,
    ) {
        if !area.is_empty() {
            ctx.component(id, self, area);
        }
    }
}

impl Component<UiInput, UiIntent> for UiLeaf {
    fn scope_options(&self, _: &UiInput) -> ScopeOptions {
        ScopeOptions::default().focusable(self.key.is_some())
    }

    fn declare(&mut self, _: &mut UiDeclaration<'_>) {}

    fn paint(&mut self, ctx: &mut UiPaint<'_>) {
        if let Some(paint) = &self.paint {
            paint(ctx);
        }
    }

    fn handle_event(
        &mut self,
        event: &Event,
        input: &UiInput,
        ctx: &mut EventCtx<'_>,
    ) -> EventResult<UiIntent> {
        match event {
            Event::Key(_) => match self.key.zip(input.key) {
                Some((owner, key)) if !self.escape_only || hidden_close_key(owner, &key) => {
                    EventResult::Emit(UiIntent::Key(owner, key))
                }
                _ => EventResult::Ignored,
            },
            Event::Paste(text) if !self.escape_only => {
                self.key.map_or(EventResult::Ignored, |owner| {
                    EventResult::Emit(UiIntent::Paste(owner, text.clone()))
                })
            }
            Event::Mouse(mouse) => match mouse.kind {
                MouseKind::Click(_) | MouseKind::DragEnd(_) => EventResult::Ignored,
                kind if let (Some(target), Some(raw)) = (self.pointer, input.mouse) => {
                    if matches!(target, PointerTarget::Composer | PointerTarget::Timeline)
                        && kind == MouseKind::Down(MouseButton::Left)
                    {
                        ctx.capture_pointer(MouseButton::Left);
                    }
                    EventResult::Emit(UiIntent::Pointer(target, raw))
                }
                MouseKind::Moved => self
                    .motion
                    .clone()
                    .map_or(EventResult::Ignored, EventResult::Emit),
                MouseKind::Down(MouseButton::Left) => self
                    .click
                    .clone()
                    .map_or(EventResult::Ignored, EventResult::Emit),
                MouseKind::Scroll(ScrollDirection::Up) if self.scroll => {
                    EventResult::Emit(UiIntent::Scroll(-3))
                }
                MouseKind::Scroll(ScrollDirection::Down) if self.scroll => {
                    EventResult::Emit(UiIntent::Scroll(3))
                }
                _ => EventResult::Ignored,
            },
            _ => EventResult::Ignored,
        }
    }
}

fn hidden_close_key(owner: UiSurface, key: &KeyEvent) -> bool {
    use super::modal_sheet::ModalLayer::{Preset, Settings};
    use crossterm::event::{KeyCode, KeyModifiers};
    key.code == KeyCode::Esc
        || matches!(owner, UiSurface::Sheet(Settings | Preset))
            && crate::settings_picker::is_close_key(key)
        || owner == UiSurface::Card
            && key.code == KeyCode::Char('c')
            && key.modifiers == KeyModifiers::CONTROL
        || owner == UiSurface::Shortcuts
            && key.code == KeyCode::Char('.')
            && key.modifiers == KeyModifiers::CONTROL
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;

    fn enter(kind: KeyEventKind) -> KeyEvent {
        KeyEvent::new_with_kind(KeyCode::Enter, KeyModifiers::NONE, kind)
    }

    #[test]
    fn legacy_enter_waits_for_quiet_after_the_last_repeat_or_a_different_key() {
        let mut runtime = UiRuntime::default();
        let press = enter(KeyEventKind::Press);
        for delay in [150, 500, 650, 660] {
            let previous = Instant::now() - Duration::from_millis(delay);
            runtime.transition_key = Some((KeyCode::Enter, previous));
            assert!(runtime.transition_tail(&press));
            assert!(runtime.transition_key.unwrap().1 > previous);
            assert!(runtime.enter_quiet_hint());
        }
        assert!(runtime.transition_tail(&KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT)));
        let left = KeyEvent::new(KeyCode::Left, KeyModifiers::NONE);
        assert!(!runtime.transition_tail(&left));
        assert!(!runtime.enter_quiet_hint());
        assert!(!runtime.transition_tail(&press));
        runtime.guard_transition(KeyCode::Enter);
        assert!(!runtime.enter_quiet_hint());
        assert!(runtime.transition_tail(&press));
        runtime.transition_key = Some((KeyCode::Enter, Instant::now() - Duration::from_secs(1)));
        assert!(!runtime.enter_quiet_hint());
        assert!(!runtime.transition_tail(&press));
    }

    #[test]
    fn observed_enter_releases_unlock_immediately_and_replace_the_timer() {
        let mut runtime = UiRuntime::default();
        let press = enter(KeyEventKind::Press);
        let release = enter(KeyEventKind::Release);
        runtime.guard_transition(KeyCode::Enter);
        assert!(!runtime.transition_tail(&release));
        assert!(!runtime.transition_tail(&press));
        runtime.transition_key = Some((KeyCode::Enter, Instant::now() - Duration::from_secs(2)));
        let other =
            KeyEvent::new_with_kind(KeyCode::Left, KeyModifiers::NONE, KeyEventKind::Release);
        assert!(!runtime.transition_tail(&other));
        assert!(runtime.transition_tail(&press));
        assert!(!runtime.enter_quiet_hint());
        assert!(runtime.transition_tail(&enter(KeyEventKind::Repeat)));
        assert!(!runtime.enter_quiet_hint());
        assert!(!runtime.transition_tail(&release));
        assert!(!runtime.transition_tail(&press));
    }
}
