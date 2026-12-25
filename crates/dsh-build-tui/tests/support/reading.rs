use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use dsh_build_tui::{
    fullscreen::PresentationModel,
    tui::selection::{Effect, Excerpt, Input, ReadFrame, SelectionController, Surface, ViewKey},
};
use ratatui::layout::Position;
use std::time::Instant;

#[derive(Default)]
pub struct Gesture {
    pub controller: SelectionController,
    pub copied: Option<Excerpt>,
}

impl Gesture {
    pub fn click(&mut self, m: &mut PresentationModel, mouse: MouseEvent) -> bool {
        assert_eq!(mouse.kind, MouseEventKind::Down(MouseButton::Left));
        self.mouse(m, mouse)
            && self.mouse(
                m,
                MouseEvent {
                    kind: MouseEventKind::Up(MouseButton::Left),
                    ..mouse
                },
            )
    }

    pub fn mouse(&mut self, m: &mut PresentationModel, mouse: MouseEvent) -> bool {
        let area = m.timeline_rect().unwrap();
        let at = Position::new(mouse.column, mouse.row);
        let f = ReadFrame {
            view: &ViewKey {
                path: vec![],
                surface: Surface::Timeline,
                opening: 1,
            },
            layout: m.read_layout(),
            area,
            status_row: None,
            can_retry_key: true,
            can_quote: true,
            valid: &|part| m.read_valid(part),
        };
        let input = match mouse.kind {
            MouseEventKind::Down(_) => {
                self.copied = None;
                Input::Down(at, f.click(at))
            }
            MouseEventKind::Drag(_) => Input::Move(at),
            MouseEventKind::Up(_) => Input::Up(at, f.click(at)),
            _ => unreachable!(),
        };
        let effects = self.controller.reduce(input, &f, Instant::now());
        for effect in effects {
            match effect {
                Effect::Pass => return false,
                Effect::Click(pos, click) => m.read_click(click, Some(pos), area),
                Effect::Double(click) => m.read_click(click, None, area),
                Effect::Copy(_, excerpt) => {
                    assert!(self.copied.replace(excerpt).is_none());
                }
                Effect::Pin => {
                    m.pan_read(0);
                }
                other => panic!("{other:?}"),
            }
        }
        true
    }
}
