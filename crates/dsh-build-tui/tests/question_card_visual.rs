//! Ask-User-Question card visuals, asserted on the real rendered frame:
//! option rows keep their digit shortcut with a blank before a hollow/filled
//! circle (`○` unselected / `●` selected), the keyboard cursor is the same
//! whole-row band the session list paints (independent of selection), and the
//! in-card key hints name only the keys that are live right now.

use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use dsh_build_tui::SharedState;
use dsh_build_tui::clipboard::{ClipboardSource, PasteProbeOutcome, ProbeImage};
use dsh_build_tui::dto::PresentationEvent;
use dsh_build_tui::i18n::{Locale, set_locale};
use dsh_build_tui::terminal::Terminal;
use dsh_build_tui::theme;
use dsh_build_tui::tui::{
    TimelineModel, handle_approval_key, handle_key, handle_question_key, render_frame,
};
use ratatui::backend::{Backend, ClearType, WindowSize};
use ratatui::buffer::{Buffer, Cell};
use ratatui::layout::{Position, Rect, Size};
use ratatui::style::Color;
use ratatui::{TerminalOptions, Viewport};
use serde_json::json;
use unicode_width::UnicodeWidthStr;
use xai_ratatui_textarea::TextArea;

/// Recording backend: the cells the frame actually painted (styles included).
struct FrameBackend {
    buf: Buffer,
}

impl FrameBackend {
    fn new(width: u16, height: u16) -> Self {
        Self {
            buf: Buffer::empty(Rect::new(0, 0, width, height)),
        }
    }

    fn width(&self) -> u16 {
        self.buf.area.width
    }

    fn height(&self) -> u16 {
        self.buf.area.height
    }

    /// The cells that start a glyph, skipping the placeholder cell a wide
    /// glyph occupies (the terminal paints it as part of that glyph).
    fn glyph_cells(&self, y: u16) -> Vec<&Cell> {
        let mut out = Vec::new();
        let mut x = 0;
        while x < self.width() {
            let cell = &self.buf[(x, y)];
            out.push(cell);
            x += (UnicodeWidthStr::width(cell.symbol()).max(1)) as u16;
        }
        out
    }

    fn row_text(&self, y: u16) -> String {
        self.glyph_cells(y)
            .iter()
            .map(|cell| cell.symbol())
            .collect()
    }

    fn rows(&self) -> Vec<String> {
        (0..self.height()).map(|y| self.row_text(y)).collect()
    }

    fn frame_text(&self) -> String {
        self.rows().join("\n")
    }

    fn row_of(&self, needle: &str) -> u16 {
        (0..self.height())
            .find(|y| self.row_text(*y).contains(needle))
            .unwrap_or_else(|| panic!("row containing {needle:?}: {}", self.frame_text()))
    }

    /// Whether the content columns carry the focus band across the width.
    /// The Grok-style accent gutter (`┃ `) sits outside the band, exactly like
    /// Grok's accent column outside the option row background.
    fn row_has_band(&self, y: u16) -> bool {
        let band = theme::selection_row_bg();
        let mut cells = self.glyph_cells(y);
        let accent = theme::glyph(|g| &g.question_accent);
        if cells.first().is_some_and(|cell| cell.symbol() == accent) {
            cells.drain(0..2);
        }
        if cells.first().is_some_and(|cell| cell.symbol() == "▎") {
            let marker = cells.remove(0);
            assert!(
                !marker
                    .modifier
                    .intersects(ratatui::style::Modifier::REVERSED | ratatui::style::Modifier::DIM)
            );
        }
        let inverse = theme::selection_row_style_at(theme::color_support())
            .add_modifier
            .contains(ratatui::style::Modifier::REVERSED);
        !cells.is_empty()
            && cells.iter().all(|cell| {
                cell.bg == band
                    && (!inverse || cell.modifier.contains(ratatui::style::Modifier::REVERSED))
            })
    }

    fn band_rows(&self) -> Vec<u16> {
        (0..self.height())
            .filter(|y| self.row_has_band(*y))
            .collect()
    }
}

impl Backend for FrameBackend {
    type Error = std::io::Error;

    fn draw<'a, I>(&mut self, content: I) -> std::io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        for (x, y, cell) in content {
            assert!(
                y < self.height()
                    && usize::from(x) + cell.symbol().width().max(1) <= usize::from(self.width()),
                "paint outside frame at {x},{y}: {cell:?}"
            );
            self.buf[(x, y)] = cell.clone();
        }
        Ok(())
    }
    fn hide_cursor(&mut self) -> std::io::Result<()> {
        Ok(())
    }
    fn show_cursor(&mut self) -> std::io::Result<()> {
        Ok(())
    }
    fn get_cursor_position(&mut self) -> std::io::Result<Position> {
        Ok(Position::ORIGIN)
    }
    fn set_cursor_position<P: Into<Position>>(&mut self, _position: P) -> std::io::Result<()> {
        Ok(())
    }
    fn clear(&mut self) -> std::io::Result<()> {
        Ok(())
    }
    fn clear_region(&mut self, _ct: ClearType) -> std::io::Result<()> {
        Ok(())
    }
    fn size(&self) -> std::io::Result<Size> {
        Ok(Size::new(self.width(), self.height()))
    }
    fn window_size(&mut self) -> std::io::Result<WindowSize> {
        Ok(WindowSize {
            columns_rows: Size::new(self.width(), self.height()),
            pixels: Size::new(0, 0),
        })
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }

    #[cfg(feature = "scrolling-regions")]
    fn scroll_region_up(&mut self, _region: std::ops::Range<u16>, _n: u16) -> std::io::Result<()> {
        Err(std::io::ErrorKind::Unsupported.into())
    }

    #[cfg(feature = "scrolling-regions")]
    fn scroll_region_down(
        &mut self,
        _region: std::ops::Range<u16>,
        _n: u16,
    ) -> std::io::Result<()> {
        Err(std::io::ErrorKind::Unsupported.into())
    }
}

impl std::io::Write for FrameBackend {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[path = "support/interaction_frames.rs"]
mod interaction_frames;

#[path = "support/question.rs"]
mod question;
use question::preview_and_submit;

fn control(kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(u32::MAX, kind, payload).with_control(true)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn question_model(mode: &str, payload: serde_json::Value) -> TimelineModel {
    let mut model = TimelineModel::new();
    model.apply(&control("screen_mode", json!({ "mode": mode })));
    model.apply(&control("question", payload));
    model
}

fn multi_model(options: serde_json::Value) -> TimelineModel {
    question_model(
        "minimal",
        json!({
            "revision":1,"phase":"blocking","requestId": "q-visual",
            "questions": [{
                "id": "files",
                "header": "Select",
                "question": "Which files should change?",
                "multiSelect": true,
                "options": options,
            }],
        }),
    )
}

fn cells_with_text<'a>(frame: &'a FrameBackend, needle: &str) -> Vec<&'a Cell> {
    for y in 0..frame.height() {
        let cells = frame.glyph_cells(y);
        let acc: String = cells.iter().map(|cell| cell.symbol()).collect();
        if let Some(pos) = acc.find(needle) {
            let start = acc[..pos].chars().count();
            let end = start + needle.chars().count();
            return cells.into_iter().skip(start).take(end - start).collect();
        }
    }
    Vec::new()
}

fn render(model: &mut TimelineModel, width: u16, height: u16) -> FrameBackend {
    render_with_draft(model, width, height, "")
}

fn render_with_draft(
    model: &mut TimelineModel,
    width: u16,
    height: u16,
    draft: &str,
) -> FrameBackend {
    let mut textarea = TextArea::new();
    textarea.set_text(draft);
    let mut state = xai_ratatui_textarea::TextAreaState::default();
    let mut terminal = Terminal::with_options(
        FrameBackend::new(width, height),
        TerminalOptions {
            viewport: Viewport::Fullscreen,
        },
    )
    .expect("terminal");
    render_frame(&mut terminal, model, &mut textarea, &mut state, true).expect("frame");
    std::mem::replace(terminal.backend_mut(), FrameBackend::new(width, height))
}

fn options() -> serde_json::Value {
    json!([
        { "label": "a.ts", "description": "first" },
        { "label": "b.ts", "description": "second" },
        { "label": "c.ts" },
    ])
}

#[test]
fn option_rows_keep_the_digit_a_blank_and_the_radio_marker() {
    for mode in ["minimal", "fullscreen"] {
        let mut model = question_model(
            mode,
            json!({
                "revision":1,"phase":"blocking","requestId": "q-radio",
                "questions": [{
                    "id": "files",
                    "question": "Which files?",
                    "multiSelect": true,
                    "options": options(),
                }],
            }),
        );
        let frame = render(&mut model, 60, 24);
        let text = frame.frame_text();
        assert!(
            text.contains("1  ○  a.ts") && text.contains("2  ○  b.ts"),
            "{mode}: digit + blank + hollow circle on unselected options: {text}"
        );
        assert!(
            !text.contains('☐') && !text.contains('☑') && !text.contains('▸'),
            "{mode}: the old checkbox/arrow markers are gone: {text}"
        );

        // Select the second option: only its circle fills.
        assert!(handle_question_key(&key(KeyCode::Down), &mut model).is_empty());
        assert!(handle_question_key(&key(KeyCode::Char(' ')), &mut model).is_empty());
        let frame = render(&mut model, 60, 24);
        let text = frame.frame_text();
        assert!(
            text.contains("2  ●  b.ts"),
            "{mode}: filled circle marks the selection: {text}"
        );
        assert!(
            text.contains("1  ○  a.ts") && text.contains("3  ○  c.ts"),
            "{mode}: unselected options keep the hollow circle: {text}"
        );
    }
}

#[test]
fn focus_band_is_the_session_list_row_fill_and_separate_from_selection() {
    let mut model = multi_model(options());
    let frame = render(&mut model, 60, 24);
    let first = frame.row_of("a.ts");
    assert_eq!(
        frame.band_rows(),
        vec![first],
        "only the keyboard cursor row carries the band"
    );

    // Select option 1, then move the cursor to option 2: the selection stays
    // on 1 (filled circle, no band) while the band follows the keyboard.
    assert!(handle_question_key(&key(KeyCode::Char(' ')), &mut model).is_empty());
    assert!(handle_question_key(&key(KeyCode::Down), &mut model).is_empty());
    let frame = render(&mut model, 60, 24);
    let first = frame.row_of("a.ts");
    let second = frame.row_of("b.ts");
    assert_eq!(
        frame.band_rows(),
        vec![second],
        "the band follows the keyboard, not the selection"
    );
    let text = frame.frame_text();
    assert!(
        text.contains("1  ●  a.ts"),
        "the selected row keeps its filled circle: {text}"
    );
    assert!(
        !frame.row_has_band(first),
        "a selected row without the keyboard is not banded"
    );
}

#[test]
fn long_or_multiline_options_band_every_wrapped_row() {
    let mut model = multi_model(json!([
        { "label": "短选项" },
        {
            "label": "这是一个非常长的中文选项标签用来测试多行折行以及整行背景高亮是否覆盖续行",
            "description": "以及说明文字是否跟随续行",
        },
    ]));
    assert!(handle_question_key(&key(KeyCode::Down), &mut model).is_empty());
    let frame = render(&mut model, 36, 24);
    let band = frame.band_rows();
    assert!(
        band.len() >= 3,
        "a long option bands every wrapped continuation row: {band:?}\n{}",
        frame.frame_text()
    );
    assert!(
        band.windows(2).all(|pair| pair[1] == pair[0] + 1),
        "the band is contiguous: {band:?}"
    );
    assert_eq!(
        frame.row_of("短选项") + 1,
        band[0],
        "the band starts on the cursored option"
    );
    let text = frame.frame_text();
    assert!(
        text.contains("续行"),
        "the wrapped tail is actually visible: {text}"
    );
}

#[test]
fn space_toggles_multi_select_and_enter_previews_the_cursored_option() {
    let mut model = multi_model(options());
    // Space toggles the numbered option under the cursor and never submits.
    assert!(handle_question_key(&key(KeyCode::Char(' ')), &mut model).is_empty());
    assert!(handle_question_key(&key(KeyCode::Down), &mut model).is_empty());
    assert!(handle_question_key(&key(KeyCode::Down), &mut model).is_empty());
    assert!(handle_question_key(&key(KeyCode::Char(' ')), &mut model).is_empty());
    assert!(model.has_pending_questions());
    let frame = render(&mut model, 60, 24);
    let text = frame.frame_text();
    assert!(
        text.contains("1  ●  a.ts") && text.contains("2  ○  b.ts") && text.contains("3  ●  c.ts"),
        "Space toggles exactly the cursored options: {text}"
    );
    // Previewing a checked option preserves the full selection.
    let actions = preview_and_submit(&mut model, KeyCode::Enter);
    assert_eq!(actions.len(), 1, "one confirmation submits the selection");
    let answers = actions[0].answers.as_ref().expect("answers");
    assert_eq!(answers[0].selected, vec!["a.ts", "c.ts"]);
}

#[test]
fn digits_select_and_preview_on_the_last_item() {
    let mut model = multi_model(options());
    // A digit is an answer key, not a toggle: it selects the numbered option
    // and, on the last item, opens the batch preview before confirmation.
    let actions = preview_and_submit(&mut model, KeyCode::Char('3'));
    assert_eq!(actions.len(), 1);
    let answers = actions[0].answers.as_ref().expect("answers");
    assert_eq!(answers[0].selected, vec!["c.ts"]);
    assert!(!model.has_pending_questions());
}

#[test]
fn question_title_uses_a_static_theme_marker_instead_of_the_emoji() {
    for mode in ["minimal", "fullscreen"] {
        let mut model = question_model(
            mode,
            json!({
                "revision":1,"phase":"blocking","requestId": "q-title",
                "questions": [{ "id": "files", "question": "Which files?", "options": options() }],
            }),
        );
        let frame = render(&mut model, 70, 24);
        let text = frame.frame_text();
        assert!(
            !text.contains('❓'),
            "{mode}: the emoji title marker is gone: {text}"
        );
        assert!(
            text.contains("◇ [1/1] Which files?"),
            "{mode}: a static emphasis marker leads the title: {text}"
        );
        assert!(
            text.lines().any(|line| line.starts_with("┃ ◇ [1/1]")),
            "{mode}: the title carries the Grok-style left accent line: {text}"
        );
        let accent = cells_with_text(&frame, "┃");
        assert_eq!(
            accent.first().map(|cell| cell.fg),
            Some(theme::palette().accent_focus),
            "{mode}: the accent line follows the terminal theme role"
        );
        let cells = cells_with_text(&frame, "◇ [1/1]");
        assert_eq!(cells.first().map(|cell| cell.symbol()), Some("◇"));
        let marker = cells[0];
        assert_eq!(
            marker.fg,
            theme::palette().accent_focus,
            "{mode}: the marker takes the theme's focus role, not a fixed RGB"
        );
        assert!(
            marker.modifier.contains(ratatui::style::Modifier::BOLD),
            "{mode}: the marker is emphasized"
        );
    }
}

#[test]
fn missing_options_and_labels_are_reported_verbatim() {
    // No `options` array at all: the card invents no option row. It exposes a
    // real free-text answer row (the host's `custom` field) instead, so the
    // open-ended question is answerable as asked.
    let mut none = question_model(
        "minimal",
        json!({ "revision":1,"phase":"blocking","requestId": "q-missing", "questions": [{ "id": "note", "question": "Continue?" }] }),
    );
    let text = render(&mut none, 60, 24).frame_text();
    // (the status row carries its own ○ glyph; inspect the option rows only)
    assert!(!text.contains("1  ○") && !text.contains("1  ●"), "{text}");
    assert!(text.contains("输入回答…"), "free-text row: {text}");
    assert!(text.contains("Enter 预览"), "{text}");
    assert!(
        text.lines()
            .any(|line| line.starts_with("┃ ◇ [1/1] Continue?")),
        "the title still carries the accent line: {text}"
    );

    // An option the host sent without a label keeps an empty label (no
    // invented copy) while its description still renders.
    let mut bare = multi_model(json!([{ "description": "host description" }]));
    let text = render(&mut bare, 60, 24).frame_text();
    assert!(text.contains("1  ○"), "{text}");
    assert!(text.contains("host description"), "{text}");
    assert!(
        text.contains("1  ○    host description"),
        "empty label stays empty, description follows the marker: {text}"
    );
}

#[test]
fn hints_name_only_the_keys_that_are_live() {
    // One multi-select question with options: no ←→, no dots. Space toggles;
    // Enter and digits select an option and open the batch preview.
    let mut model = multi_model(options());
    let text = render(&mut model, 80, 24).frame_text();
    let hint = text
        .lines()
        .find(|line| line.contains("↑↓/Tab"))
        .unwrap_or_else(|| panic!("move hint: {text}"));
    assert!(!hint.contains('·'), "no stacked middot separators: {hint}");
    assert!(
        !hint.contains("←→"),
        "a single question has no switch key: {hint}"
    );
    assert!(hint.contains("空格切换"), "{hint}");
    assert!(hint.contains("Enter/数字 预览"), "{hint}");
    assert!(hint.contains("Esc 暂放"), "{hint}");

    // A checked option survives parking.
    assert!(handle_question_key(&key(KeyCode::Char(' ')), &mut model).is_empty());
    let text = render(&mut model, 80, 24).frame_text();
    assert!(
        text.contains("Esc 暂放") && !text.contains("Esc 取消选择"),
        "Esc parks and leaves the selected answer alone: {text}"
    );

    // Two questions: ←→ is live and named. The first item's Enter/digit
    // selects and advances. The last item opens the preview.
    let mut many = question_model(
        "minimal",
        json!({
            "revision":1,"phase":"blocking","requestId": "q-many",
            "questions": [
                { "id": "a", "question": "First?", "options": [{ "label": "x" }] },
                { "id": "b", "question": "Second?", "options": [{ "label": "y" }] },
            ],
        }),
    );
    let text = render(&mut many, 80, 24).frame_text();
    assert!(text.contains("←→ 切换问题"), "{text}");
    assert!(text.contains("Enter/数字 下一题"), "{text}");
    assert!(handle_question_key(&key(KeyCode::Right), &mut many).is_empty());
    let text = render(&mut many, 80, 24).frame_text();
    assert!(
        text.contains("Enter/数字 预览"),
        "the last answer opens the preview: {text}"
    );

    // No options: no move/digit keys are invented. The free-text row is the
    // answer surface. Enter previews a nonblank draft.
    let mut none = question_model(
        "minimal",
        json!({ "revision":1,"phase":"blocking","requestId": "q-none", "questions": [{ "id": "note", "question": "Continue?" }] }),
    );
    let text = render(&mut none, 80, 24).frame_text();
    assert!(text.contains("输入回答…"), "{text}");
    assert!(text.contains("Enter 预览"), "{text}");
    assert!(text.contains("Esc 暂放"), "{text}");
    assert!(
        !text.contains("↑↓"),
        "no cursor move without options: {text}"
    );
    assert!(
        !text.contains("数字"),
        "no digit shortcut without options: {text}"
    );

    // Parked: the only live key is the return gesture.
    assert!(handle_question_key(&key(KeyCode::Esc), &mut none).is_empty());
    assert!(none.blocking_parked());
    let text = render(&mut none, 80, 24).frame_text();
    assert!(text.contains("Tab 返回卡片"), "{text}");
    assert!(
        !text.contains("Esc 暂放"),
        "parked card names no card keys: {text}"
    );
}

#[test]
fn hints_wrap_at_narrow_widths_and_keep_the_last_key_visible() {
    for width in [80u16, 60, 44, 36] {
        let mut model = multi_model(options());
        let frame = render(&mut model, width, 30);
        let text = frame.frame_text();
        // The hint may wrap onto several rows at narrow widths (that is the
        // approved narrow-window behaviour), but no key may be dropped.
        assert!(
            text.contains("Esc") && text.contains("暂放"),
            "width {width}: the final key survives: {text}"
        );
        assert!(
            text.contains("Enter") && text.contains("预览"),
            "width {width}: the preview key survives: {text}"
        );
        for row in frame.rows().iter() {
            assert!(
                UnicodeWidthStr::width(row.as_str()) <= width as usize,
                "width {width}: row never exceeds the frame: {row:?}"
            );
        }
    }
}

#[test]
fn scrolled_card_names_the_range_and_the_scroll_gesture() {
    let mut model = question_model(
        "minimal",
        json!({
            "revision":1,"phase":"blocking","requestId": "q-scroll",
            "questions": [{
                "id": "long",
                "question": "长问题\n".repeat(12),
                "options": [{ "label": "only" }],
            }],
        }),
    );
    let frame = render(&mut model, 40, 8);
    let text = frame.frame_text();
    assert!(
        text.contains("↑↓ 滚动"),
        "the scroll gesture replaces the cursor move: {text}"
    );
    let footer = frame
        .rows()
        .into_iter()
        .find(|row| row.contains("↑↓ 滚动"))
        .unwrap_or_else(|| panic!("scroll footer: {text}"));
    let (first, last, total) = footer_range(&footer);
    assert_eq!(first, 1, "the window starts at the top: {footer:?}");
    assert!(
        last > first,
        "the range names real visible rows: {footer:?}"
    );
    assert!(last < total, "the whole body does not fit yet: {footer:?}");
    assert!(
        !footer.contains('·'),
        "no stacked middot separators: {footer}"
    );
}

#[test]
fn hint_and_secondary_copy_use_a_readable_muted_foreground() {
    let mut model = multi_model(options());
    let frame = render(&mut model, 80, 24);
    let hint_y = frame.row_of("Esc 暂放");
    // The Grok accent gutter is its own theme role, not muted copy.
    let hint_cells: Vec<&Cell> = frame
        .glyph_cells(hint_y)
        .into_iter()
        .skip(2)
        .filter(|cell| !cell.symbol().trim().is_empty())
        .collect();
    assert!(!hint_cells.is_empty());
    let muted = theme::palette().tool_aux;
    assert!(
        hint_cells
            .iter()
            .all(|cell| cell.fg == muted || cell.fg == Color::Reset),
        "hint rows use the theme's readable secondary foreground"
    );
    assert!(
        hint_cells
            .iter()
            .all(|cell| !cell.modifier.contains(ratatui::style::Modifier::DIM)),
        "hint rows stay legible"
    );
    assert_ne!(muted, Color::DarkGray);
}

#[test]
fn english_locale_keeps_the_same_markers_and_hint_shape() {
    set_locale(Locale::En);
    let mut model = multi_model(options());
    let text = render(&mut model, 80, 24).frame_text();
    assert!(text.contains("1  ○  a.ts"), "{text}");
    assert!(text.contains("↑↓/Tab move"), "{text}");
    assert!(text.contains("space toggle"), "{text}");
    assert!(text.contains("Enter/number preview"), "{text}");
    assert!(text.contains("Esc park"), "{text}");
    let hint = text
        .lines()
        .find(|line| line.contains("↑↓/Tab move"))
        .unwrap_or_else(|| panic!("move hint: {text}"));
    assert!(
        !hint.contains('·'),
        "the question hint itself stacks no middots: {hint}"
    );
}

// round 1: bar duplication, tenth-option digits, scroll totals

fn ten_options() -> serde_json::Value {
    let options = (0..10)
        .map(|i| json!({ "label": format!("opt-{i}") }))
        .collect::<Vec<_>>();
    json!(options)
}

#[test]
fn tenth_option_has_no_digit_shortcut_and_stays_reachable() {
    let mut model = multi_model(ten_options());
    let frame = render(&mut model, 80, 30);
    let text = frame.frame_text();
    for digit in 1..=9 {
        assert!(
            text.contains(&format!("{digit}  ○  opt-{}", digit - 1)),
            "options 1-9 keep their digit: {text}"
        );
    }
    let tenth = frame.row_text(frame.row_of("opt-9"));
    assert!(
        !tenth.contains("10"),
        "the tenth option must not advertise a digit shortcut: {tenth:?}"
    );
    assert!(
        tenth.starts_with("┃   ○  opt-9"),
        "the empty digit slot keeps the circle aligned after the accent gutter: {tenth:?}"
    );
    assert!(
        !text.contains("10  ○"),
        "no option row renders a two-digit shortcut: {text}"
    );
    assert!(
        text.contains("空格切换") && text.contains("Enter/1-9 预览"),
        "the hint says the digit answers stop at 9: {text}"
    );
    assert!(
        text.contains("↑↓/Tab 移动"),
        "the move keys are still named for the tenth option: {text}"
    );

    // Digit 9 previews the ninth option without touching the tenth.
    let actions = preview_and_submit(&mut model, KeyCode::Char('9'));
    assert_eq!(actions.len(), 1);
    let answers = actions[0].answers.as_ref().expect("answers");
    assert_eq!(answers[0].selected, vec!["opt-8"]);
    // … while ↑/↓ plus Space/Enter reaches the tenth.
    let mut model = multi_model(ten_options());
    for _ in 0..9 {
        assert!(handle_question_key(&key(KeyCode::Down), &mut model).is_empty());
    }
    assert!(handle_question_key(&key(KeyCode::Char(' ')), &mut model).is_empty());
    let actions = preview_and_submit(&mut model, KeyCode::Enter);
    let answers = actions[0].answers.as_ref().expect("answers");
    assert_eq!(answers[0].selected, vec!["opt-9"]);
}

#[test]
fn single_select_past_nine_names_the_limited_digits() {
    let mut model = question_model(
        "minimal",
        json!({
            "revision":1,"phase":"blocking","requestId": "q-ten-single",
            "questions": [{ "id": "pick", "question": "Pick one?", "options": ten_options() }],
        }),
    );
    let text = render(&mut model, 80, 30).frame_text();
    assert!(text.contains("Enter/1-9 预览"), "{text}");
    // ↑/↓ + Enter still reaches the tenth option.
    for _ in 0..9 {
        assert!(handle_question_key(&key(KeyCode::Down), &mut model).is_empty());
    }
    let actions = preview_and_submit(&mut model, KeyCode::Enter);
    let answers = actions[0].answers.as_ref().expect("answers");
    assert_eq!(answers[0].selected, vec!["opt-9"]);
}

#[test]
fn question_card_owns_draft_clear_hint() {
    let mut model = multi_model(options());
    model.apply(&control("screen_mode", json!({ "mode": "fullscreen" })));
    let frame = render_with_draft(&mut model, 80, 24, "");
    assert!(!frame.frame_text().contains("Ctrl+C 暂存草稿"));
    let frame = render_with_draft(&mut model, 80, 24, "draft");
    let text = frame.frame_text();
    assert_eq!(count(&text, "Ctrl+C 暂存草稿"), 1, "{text}");
    assert!(!frame.row_text(23).contains("Ctrl+C"));
}

#[test]
fn custom_answer_row_owns_digits_skip_and_ctrl_c_even_with_a_chat_draft() {
    let mut model = multi_model(options());
    model.apply(&control("screen_mode", json!({ "mode": "fullscreen" })));
    assert!(handle_question_key(&key(KeyCode::BackTab), &mut model).is_empty());
    for ch in "s2".chars() {
        assert!(handle_question_key(&key(KeyCode::Char(ch)), &mut model).is_empty());
    }
    for width in [44, 80] {
        let text = render_with_draft(&mut model, width, 24, "draft").frame_text();
        for hint in ["s2", "←→ 光标", "Ctrl+C 暂放保留"] {
            assert!(text.contains(hint), "{text}");
        }
        for hint in ["Ctrl+C 暂存草稿", "s 跳过", "Enter/数字", "空格切换"] {
            assert!(!text.contains(hint), "{text}");
        }
    }
}

#[test]
fn scroll_footer_denominator_is_the_real_body_row_count() {
    let mut model = question_model(
        "minimal",
        json!({
            "revision":1,"phase":"blocking","requestId": "q-total",
            "questions": [{
                "id": "long",
                "question": (0..20).map(|n| format!("约束{n:02}\n")).collect::<String>(),
                "detail": "底部详情",
                "options": [{ "label": "only" }],
            }],
        }),
    );
    // The last detail row ends the body, regardless of how many hint lines follow.
    let tall = render(&mut model, 50, 40);
    let body_len = tall.row_of("底部详情") as usize + 1;
    assert!(body_len > 10, "the body really is long: {body_len}");

    // A short window scrolls; walk to the tail and read the pinned range.
    let mut frame = render(&mut model, 40, 12);
    for _ in 0..80 {
        if frame.frame_text().contains("底部详情") {
            break;
        }
        assert!(handle_question_key(&key(KeyCode::Down), &mut model).is_empty());
        frame = render(&mut model, 40, 12);
    }
    assert!(
        frame.frame_text().contains("底部详情"),
        "the tail is reachable: {}",
        frame.frame_text()
    );
    let footer = frame
        .rows()
        .into_iter()
        .find(|row| row.contains("↑↓ 滚动"))
        .unwrap_or_else(|| panic!("scroll footer: {}", frame.frame_text()));
    let (first, last, total) = footer_range(&footer);
    assert_eq!(
        total, body_len,
        "the denominator is the real body length, not scroll_max + 1: {footer:?}"
    );
    assert_eq!(
        last, total,
        "at the tail the visible range ends on the real last row: {footer:?}"
    );
    assert!(first > 1, "we are scrolled past the first page: {footer:?}");
}

/// Parse the footer's `first-last/total` range.
fn footer_range(footer: &str) -> (usize, usize, usize) {
    let footer = footer
        .trim_start_matches(theme::glyph(|g| &g.question_accent))
        .trim_start();
    let range = footer
        .split_whitespace()
        .next()
        .unwrap_or_else(|| panic!("range token: {footer:?}"));
    let (span, total) = range
        .split_once('/')
        .unwrap_or_else(|| panic!("first-last/total: {footer:?}"));
    let (first, last) = span
        .split_once('-')
        .unwrap_or_else(|| panic!("first-last: {footer:?}"));
    (
        first.parse().expect("first"),
        last.parse().expect("last"),
        total.parse().expect("total"),
    )
}

// round 2: an off-screen focus must never be answered blindly

fn long_question() -> String {
    (0..20).map(|n| format!("约束{n:02}\n")).collect()
}

fn long_single_model(multi: bool) -> TimelineModel {
    question_model(
        "minimal",
        json!({
            "revision":1,"phase":"blocking","requestId": "q-offscreen",
            "questions": [{
                "id": "pick",
                "question": long_question(),
                "multiSelect": multi,
                "options": [{ "label": "first" }, { "label": "second" }],
            }],
        }),
    )
}

fn log_lines(model: &TimelineModel) -> String {
    model
        .blocking_lines()
        .iter()
        .map(|line| line.to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn enter_on_off_screen_focus_reveals_then_confirms() {
    let mut model = long_single_model(false);
    let frame = render(&mut model, 40, 12);
    assert!(
        !frame.frame_text().contains("first"),
        "the focused option starts outside the window: {}",
        frame.frame_text()
    );
    let actions = handle_question_key(&key(KeyCode::Enter), &mut model);
    assert!(
        actions.is_empty(),
        "the first Enter must not answer an off-screen focus"
    );
    assert!(model.has_pending_questions());
    let frame = render(&mut model, 40, 12);
    let row = frame.row_of("first");
    assert!(
        frame.row_has_band(row),
        "the reveal shows the focused option: {}",
        frame.frame_text()
    );
    let actions = preview_and_submit(&mut model, KeyCode::Enter);
    assert_eq!(
        actions.len(),
        1,
        "the second Enter confirms the revealed row"
    );
    let answers = actions[0].answers.as_ref().expect("answers");
    assert_eq!(answers[0].selected, vec!["first"]);
}

#[test]
fn scrolling_past_the_focus_requires_a_reveal_before_enter() {
    let mut model = question_model(
        "minimal",
        json!({
            "revision":1,"phase":"blocking","requestId": "q-scroll-away",
            "questions": [{
                "id": "pick",
                "question": "Short question",
                "options": (0..8).map(|i| json!({ "label": format!("opt-{i}") })).collect::<Vec<_>>(),
            }],
        }),
    );
    let frame = render(&mut model, 40, 12);
    assert!(frame.frame_text().contains("opt-0"), "focus starts visible");
    for _ in 0..4 {
        assert!(handle_question_key(&key(KeyCode::Down), &mut model).is_empty());
        let _ = render(&mut model, 40, 12);
    }
    let frame = render(&mut model, 40, 12);
    assert!(
        !frame.frame_text().contains("opt-0"),
        "reading further scrolled the focused option away: {}",
        frame.frame_text()
    );
    assert!(
        handle_question_key(&key(KeyCode::Enter), &mut model).is_empty(),
        "Enter after scrolling does not answer the hidden focus"
    );
    let frame = render(&mut model, 40, 12);
    assert!(
        frame.row_has_band(frame.row_of("opt-0")),
        "the reveal brings the focus back: {}",
        frame.frame_text()
    );
    let actions = preview_and_submit(&mut model, KeyCode::Enter);
    assert_eq!(actions.len(), 1);
    let answers = actions[0].answers.as_ref().expect("answers");
    assert_eq!(answers[0].selected, vec!["opt-0"]);
}

#[test]
fn tab_while_scrolled_moves_and_reveals_the_focus() {
    // Content scrolling (↑/↓) and option movement (Tab) stay distinct: Tab
    // moves the cursor and brings it back on screen, so the next Enter acts on
    // a row the user can see.
    let mut model = question_model(
        "minimal",
        json!({
            "revision":1,"phase":"blocking","requestId": "q-tab-scroll",
            "questions": [{
                "id": "pick",
                "question": "Short question",
                "options": (0..8).map(|i| json!({ "label": format!("opt-{i}") })).collect::<Vec<_>>(),
            }],
        }),
    );
    let _ = render(&mut model, 40, 12);
    for _ in 0..4 {
        assert!(handle_question_key(&key(KeyCode::Down), &mut model).is_empty());
        let _ = render(&mut model, 40, 12);
    }
    assert!(handle_question_key(&key(KeyCode::Tab), &mut model).is_empty());
    let frame = render(&mut model, 40, 12);
    assert!(
        frame.row_has_band(frame.row_of("opt-1")),
        "Tab moves the focus and reveals it: {}",
        frame.frame_text()
    );
    let actions = preview_and_submit(&mut model, KeyCode::Enter);
    assert_eq!(actions.len(), 1, "Enter answers the revealed focus");
    let answers = actions[0].answers.as_ref().expect("answers");
    assert_eq!(answers[0].selected, vec!["opt-1"]);
}

#[test]
fn digit_on_off_screen_target_reveals_before_answering() {
    let mut model = long_single_model(false);
    let frame = render(&mut model, 40, 12);
    assert!(!frame.frame_text().contains("second"));
    let actions = handle_question_key(&key(KeyCode::Char('2')), &mut model);
    assert!(
        actions.is_empty() && model.has_pending_questions(),
        "a digit must not submit an option the user cannot see"
    );
    let frame = render(&mut model, 40, 12);
    let row = frame.row_of("second");
    assert!(
        frame.row_has_band(row),
        "the digit reveals its target and focuses it: {}",
        frame.frame_text()
    );
    let actions = preview_and_submit(&mut model, KeyCode::Char('2'));
    assert_eq!(
        actions.len(),
        1,
        "the next press answers the revealed target"
    );
    let answers = actions[0].answers.as_ref().expect("answers");
    assert_eq!(answers[0].selected, vec!["second"]);
}

#[test]
fn multi_space_toggles_the_visible_focus_and_reveals_before_touching_it() {
    let mut model = long_single_model(true);
    let _ = render(&mut model, 40, 12);
    // The long question pushes the options below the window, so the first
    // Space only reveals the cursored option; it never toggles an unseen row.
    assert!(handle_question_key(&key(KeyCode::Char(' ')), &mut model).is_empty());
    assert!(model.has_pending_questions());
    let _ = render(&mut model, 40, 12);
    // The revealed cursor can now be toggled, and Space never answers.
    assert!(handle_question_key(&key(KeyCode::Char(' ')), &mut model).is_empty());
    assert!(model.has_pending_questions());
    assert!(
        log_lines(&model).contains("1  ●  first"),
        "Space toggles the visible focus: {}",
        log_lines(&model)
    );
    // Scroll the focus away: Space and Enter only reveal it first, exactly
    // like the digit path.
    for _ in 0..3 {
        assert!(handle_question_key(&key(KeyCode::Down), &mut model).is_empty());
        let _ = render(&mut model, 40, 12);
    }
    assert!(handle_question_key(&key(KeyCode::Char(' ')), &mut model).is_empty());
    assert!(model.has_pending_questions());
    let frame = render(&mut model, 40, 12);
    assert!(
        frame.row_has_band(frame.row_of("first")),
        "the reveal shows the focus: {}",
        frame.frame_text()
    );
    // Now the visible focus can be answered.
    let actions = preview_and_submit(&mut model, KeyCode::Enter);
    assert_eq!(actions.len(), 1);
    let answers = actions[0].answers.as_ref().expect("answers");
    assert_eq!(answers[0].selected, vec!["first"]);
}

#[test]
fn multi_enter_never_submits_an_empty_answer_for_an_option_question() {
    let mut model = long_single_model(true);
    let _ = render(&mut model, 40, 12);
    // The off-screen focus is revealed first; nothing is submitted.
    assert!(handle_question_key(&key(KeyCode::Enter), &mut model).is_empty());
    assert!(model.has_pending_questions());
    let frame = render(&mut model, 40, 12);
    assert!(
        frame.row_has_band(frame.row_of("first")),
        "the reveal shows the focus: {}",
        frame.frame_text()
    );
    // The next Enter selects that option; an option-bearing question never
    // confirms an empty set.
    let actions = preview_and_submit(&mut model, KeyCode::Enter);
    assert_eq!(actions.len(), 1);
    let answers = actions[0].answers.as_ref().expect("answers");
    assert_eq!(answers[0].selected, vec!["first"]);
}

#[test]
fn normal_up_down_still_moves_the_focus_and_enter_answers() {
    let mut model = question_model(
        "minimal",
        json!({
            "revision":1,"phase":"blocking","requestId": "q-normal",
            "questions": [{ "id": "pick", "question": "Pick one?", "options": options() }],
        }),
    );
    let frame = render(&mut model, 80, 24);
    assert!(
        frame.row_has_band(frame.row_of("a.ts")),
        "cursor starts on row 1"
    );
    assert!(handle_question_key(&key(KeyCode::Down), &mut model).is_empty());
    let frame = render(&mut model, 80, 24);
    assert!(
        frame.row_has_band(frame.row_of("b.ts")),
        "↓ still moves the focus in a card that fits: {}",
        frame.frame_text()
    );
    let actions = preview_and_submit(&mut model, KeyCode::Enter);
    assert_eq!(actions.len(), 1, "Enter answers the visible focus");
    let answers = actions[0].answers.as_ref().expect("answers");
    assert_eq!(answers[0].selected, vec!["b.ts"]);
}

#[test]
fn multi_question_enter_hint_says_next_until_the_last_item() {
    let mut model = question_model(
        "minimal",
        json!({
            "revision":1,"phase":"blocking","requestId": "q-two",
            "questions": [
                {
                    "id": "one",
                    "question": "First?",
                    "multiSelect": true,
                    "options": [{ "label": "x" }, { "label": "y" }],
                },
                {
                    "id": "two",
                    "question": "Second?",
                    "multiSelect": true,
                    "options": [{ "label": "p" }, { "label": "q" }],
                },
            ],
        }),
    );
    let text = render(&mut model, 80, 24).frame_text();
    assert!(
        text.contains("Enter/数字 下一题") && !text.contains("Enter/数字 预览"),
        "Enter advances to the later item here: {text}"
    );
    assert!(handle_question_key(&key(KeyCode::Char(' ')), &mut model).is_empty());
    assert!(handle_question_key(&key(KeyCode::Enter), &mut model).is_empty());
    assert!(
        model.has_pending_questions(),
        "the request still has item two"
    );
    let text = render(&mut model, 80, 24).frame_text();
    assert!(
        text.contains("Enter/数字 预览") && !text.contains("Enter/数字 下一题"),
        "Enter previews the last item: {text}"
    );
    assert!(handle_question_key(&key(KeyCode::Char(' ')), &mut model).is_empty());
    let actions = preview_and_submit(&mut model, KeyCode::Enter);
    assert_eq!(actions.len(), 1);
    let answers = actions[0].answers.as_ref().expect("answers");
    assert_eq!(answers[0].selected, vec!["x"]);
    assert_eq!(answers[1].selected, vec!["p"]);
}

// round 3: short cards, no-bar cancel, invisible cards

fn fullscreen_approval() -> TimelineModel {
    let mut model = TimelineModel::new();
    model.apply(&control("screen_mode", json!({ "mode": "fullscreen" })));
    model.apply(&PresentationEvent::new(
        2,
        "approval_request",
        json!({"requestId":"ap-test","revision":1, "toolName": "bash", "reason": "runs a command" }),
    ).with_control(true));
    model
}

fn count(haystack: &str, needle: &str) -> usize {
    haystack.match_indices(needle).count()
}

#[test]
fn approval_card_keeps_its_own_keys_at_both_heights() {
    let mut model = fullscreen_approval();
    for height in [30, 12, 30] {
        let frame = render(&mut model, 80, height);
        let text = frame.frame_text();
        assert!(
            text.contains("Tab 选择") && text.contains("Enter 确认"),
            "{text}"
        );
        assert_eq!(count(&text, "Esc 暂放"), 1, "{text}");
        assert!(!text.contains("Ctrl+C 取消请求"), "{text}");
        assert!(!frame.row_text(height - 1).contains("Ctrl+C"));
    }
    assert!(handle_approval_key(&key(KeyCode::Esc), &mut model).is_none());
    assert!(model.blocking_parked());
    let text = render(&mut model, 80, 30).frame_text();
    assert_eq!(
        count(&text, "[? 已暂放 1 条审批 · Tab 恢复整组]"),
        1,
        "{text}"
    );
    assert!(!text.contains("Enter 确认"), "{text}");
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    handle_key(&key(KeyCode::Tab), &shared, &mut textarea, &mut model);
    let text = render(&mut model, 80, 30).frame_text();
    assert_eq!(count(&text, "Enter 确认"), 1, "{text}");
    assert!(shared.sink.lock().unwrap().is_empty());
}

#[test]
fn question_card_parks_and_only_advertises_clearing_a_present_draft() {
    for mode in ["fullscreen", "minimal"] {
        let shared = SharedState::new();
        let mut textarea = TextArea::new();
        let mut model = question_model(
            mode,
            json!({"revision":1,"phase":"blocking","requestId":"q-park","questions":[{"id":"pick","question":"Pick?","options":[{"label":"a"}]}]}),
        );
        let active = render(&mut model, 80, 24).frame_text();
        assert!(active.contains("Esc 暂放"));
        assert!(!active.contains("Esc 打断回合"));
        assert!(!active.contains("Ctrl+C 暂存草稿"));
        let draft = render_with_draft(&mut model, 80, 24, "draft").frame_text();
        assert!(draft.contains("Ctrl+C 暂存草稿"));
        handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
        assert!(model.blocking_parked());
        assert!(model.has_pending_questions());
        assert!(shared.sink.lock().unwrap().drain().is_empty());
        handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
        let actions = shared.sink.lock().unwrap().drain();
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].r#type, "cancel");
    }
}

#[test]
fn invisible_card_on_a_tiny_terminal_pauses_answers_until_it_grows() {
    for (width, height) in [(20u16, 5u16), (80, 5), (80, 6)] {
        let shared = SharedState::new();
        let mut textarea = TextArea::new();
        let mut model = question_model(
            "fullscreen",
            json!({
                "revision":1,"phase":"blocking","requestId": "q-tiny",
                "questions": [{ "id": "pick", "question": "Pick?", "options": [{ "label": "a" }, { "label": "b" }] }],
            }),
        );
        let frame = render(&mut model, width, height);
        assert!(
            !frame.frame_text().contains("Pick?") || !frame.frame_text().contains("a"),
            "the card is not readable at {width}x{height}: {}",
            frame.frame_text()
        );
        // Digits and Enter must not answer a surface the user cannot read.
        handle_key(&key(KeyCode::Char('1')), &shared, &mut textarea, &mut model);
        handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
        assert!(
            shared.sink.lock().unwrap().drain().is_empty(),
            "{width}x{height}: no answer from an invisible card"
        );
        assert!(model.has_pending_questions());

        // Growing the window restores the card and its keys.
        let frame = render(&mut model, 80, 24);
        assert!(
            frame.frame_text().contains("Pick?"),
            "the grown frame shows the card: {}",
            frame.frame_text()
        );
        handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
        assert!(shared.sink.lock().unwrap().drain().is_empty());
        assert!(
            render(&mut model, 80, 24)
                .frame_text()
                .replace(' ', "")
                .contains("整组预览")
        );
        handle_key(
            &KeyEvent::new_with_kind(
                KeyCode::Enter,
                KeyModifiers::NONE,
                crossterm::event::KeyEventKind::Release,
            ),
            &shared,
            &mut textarea,
            &mut model,
        );
        handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
        let actions = shared.sink.lock().unwrap().drain();
        assert_eq!(actions.len(), 1, "the grown card answers again");
        model.apply(&control(
            "question_settled",
            json!({"requestId":"q-tiny","revision":1,"outcome":"answered"}),
        ));
        assert_eq!(actions[0].r#type, "question-answer");
        assert!(!model.has_pending_questions());
    }
}

#[test]
fn focused_option_description_keeps_a_readable_secondary_foreground() {
    let mut model = multi_model(options());
    let frame = render(&mut model, 80, 24);
    let y = frame.row_of("a.ts");
    let all_cells = frame.glyph_cells(y);
    assert_eq!(
        all_cells.first().map(|cell| cell.fg),
        Some(theme::palette().accent_focus),
        "the accent gutter keeps its own theme role"
    );
    assert_eq!(
        all_cells.first().map(|cell| cell.bg),
        Some(theme::palette().bg_base),
        "the accent gutter stays outside the focus band"
    );
    // Grok's accent column is outside the option row's focus background.
    assert_eq!(all_cells[2].symbol(), "▎");
    assert!(
        !all_cells[2]
            .modifier
            .intersects(ratatui::style::Modifier::REVERSED | ratatui::style::Modifier::DIM)
    );
    let cells: Vec<&Cell> = all_cells.into_iter().skip(3).collect();
    assert!(
        frame.row_has_band(y),
        "the highlight starts after the marker"
    );
    let controlled = matches!(
        theme::color_support(),
        theme::ColorSupport::TrueColor | theme::ColorSupport::Ansi256
    );
    if controlled {
        assert!(
            cells
                .iter()
                .any(|cell| cell.fg == theme::selection_secondary_fg()),
            "the description still exists as pinned secondary copy"
        );
        assert!(
            cells
                .iter()
                .all(|cell| !cell.modifier.contains(ratatui::style::Modifier::DIM)),
            "selected copy is not dimmed back into the band"
        );
        for cell in cells.iter().filter(|cell| !cell.symbol().trim().is_empty()) {
            assert!(
                theme::is_selection_foreground(cell.fg),
                "selected cell carries a measured foreground: {cell:?}"
            );
        }
    } else {
        let secondary = if theme::color_support() == theme::ColorSupport::Mono {
            Color::Reset
        } else {
            Color::Gray
        };
        assert_eq!(theme::selection_secondary_fg(), secondary);
        assert!(cells.iter().any(|cell| cell.fg == secondary));
        assert!(
            cells
                .iter()
                .all(|cell| cell.modifier.contains(ratatui::style::Modifier::REVERSED)),
            "16/Mono text uses inverse video only after the marker"
        );
        assert!(
            cells
                .iter()
                .all(|cell| !cell.modifier.contains(ratatui::style::Modifier::DIM)),
            "16/Mono description stays free of DIM"
        );
        assert!(
            cells.iter().all(|cell| cell.fg != Color::DarkGray),
            "16/Mono description never falls to DarkGray"
        );
    }
}

#[test]
fn fullscreen_question_secondary_copy_is_muted_not_yellow() {
    let payload = json!({
        "revision":1,"phase":"blocking","requestId": "q-muted",
        "questions": [{
            "id": "files",
            "header": "Select",
            "question": "Which files should change?",
            "options": [
                { "label": "ONE", "description": "DESC_ONE" },
                { "label": "TWO", "description": "DESC_TWO" }
            ]
        }]
    });
    let mut model = question_model("fullscreen", payload);
    let frame = render(&mut model, 100, 32);
    for needle in ["DESC_TWO", "Esc 暂放"] {
        let cells = cells_with_text(&frame, needle);
        assert!(!cells.is_empty(), "{needle} is visible");
        for cell in cells {
            assert_eq!(
                cell.fg,
                theme::palette().text_secondary,
                "{needle} uses the theme's secondary text colour"
            );
            assert!(
                !cell.modifier.contains(ratatui::style::Modifier::DIM),
                "{needle} stays legible"
            );
        }
    }
}

fn real_first_question_payload() -> serde_json::Value {
    // The payload that produced the acceptance screenshot: an open-ended
    // first item with no options, followed by option-bearing items.
    json!({
        "revision":1,"phase":"blocking","requestId": "q-real",
        "questions": [
            {
                "id": "topic",
                "header": "What next?",
                "question": "What would you like to work on in the dsh-build project?"
            },
            {
                "id": "mood",
                "header": "Mood check",
                "multiSelect": true,
                "question": "Pick any that apply — what's going on right now?",
                "options": [
                    { "label": "New task", "description": "You have a specific task in mind." },
                    { "label": "Continue in progress", "description": "Continue where a previous task left off." }
                ]
            }
        ]
    })
}

fn real_four_question_payload() -> serde_json::Value {
    // Exact batch from the acceptance session: 4 questions, the first one
    // open-ended (no `options`), the rest carrying choices.
    json!({
        "revision":1,"phase":"blocking","requestId": "q-real-four",
        "questions": [
            {
                "id": "topic",
                "header": "What next?",
                "question": "What would you like to work on in the dsh-build project?"
            },
            {
                "id": "mood",
                "header": "Mood check",
                "multiSelect": true,
                "question": "Pick any that apply — what's going on right now?",
                "options": [
                    { "label": "New task", "description": "You have a specific task in mind." },
                    { "label": "Continue in progress", "description": "Continue where a previous task left off." },
                    { "label": "Testing / just saying hi", "description": "Just testing that things work." }
                ]
            },
            {
                "id": "priority",
                "header": "Priority",
                "question": "How urgent is what you need?",
                "options": [
                    { "label": "Low", "description": "Take your time, no rush." },
                    { "label": "Medium", "description": "Nice to have soon." },
                    { "label": "High", "description": "Drop everything and handle it now." }
                ]
            },
            {
                "id": "tools",
                "header": "Tools",
                "multiSelect": true,
                "question": "Which tools would you like me to use (select all that apply)?",
                "options": [
                    { "label": "Bash / shell", "description": "Run commands in the shell." },
                    { "label": "Subagent", "description": "Delegate to a subagent." },
                    { "label": "Workflow", "description": "Orchestrate at scale with a JS script." },
                    { "label": "Web search", "description": "Search for information on the web." }
                ]
            }
        ]
    })
}

#[test]
fn option_less_first_question_accepts_free_text_and_submits_custom() {
    let mut model = question_model("fullscreen", real_first_question_payload());
    let text = render(&mut model, 100, 30).frame_text();
    assert!(
        text.contains("What would you like to work on"),
        "first item title: {text}"
    );
    assert!(
        text.contains("输入回答…") && !text.contains("1  ○  New task"),
        "the open-ended first item shows its own input, never the next item's options: {text}"
    );

    for c in "fix the header".chars() {
        assert!(handle_question_key(&key(KeyCode::Char(c)), &mut model).is_empty());
    }
    let text = render(&mut model, 100, 30).frame_text();
    assert!(
        text.contains("fix the header"),
        "typed answer is visible: {text}"
    );
    assert!(text.contains("Ctrl+C 暂放保留"), "{text}");

    // Enter on the first item advances to the second (no premature submit).
    let actions = handle_question_key(&key(KeyCode::Enter), &mut model);
    assert!(actions.is_empty(), "first item only advances");
    let text = render(&mut model, 100, 30).frame_text();
    assert!(
        text.contains("1  ○  New task"),
        "second item's options show: {text}"
    );
    assert!(text.contains("Enter/数字 预览"), "{text}");

    // The preview covers both answers. The option-less item uses
    // the host's `custom` field and never invents a selected option label.
    let actions = preview_and_submit(&mut model, KeyCode::Enter);
    assert_eq!(actions.len(), 1);
    let answers = actions[0].answers.as_ref().expect("answers");
    assert_eq!(answers.len(), 2);
    assert!(answers[0].selected.is_empty(), "{answers:?}");
    assert_eq!(answers[0].custom.as_deref(), Some("fix the header"));
    assert_eq!(answers[1].selected, vec!["New task"]);
    assert_eq!(answers[1].custom, None);
    let wire = serde_json::to_value(&actions[0]).expect("serialize action");
    assert_eq!(
        wire["answers"][0]["custom"], "fix the header",
        "the Rust→JS action carries the host `custom` field: {wire}"
    );
    assert!(
        wire["answers"][1].get("custom").is_none(),
        "option answers do not invent custom text: {wire}"
    );
}

#[test]
fn free_text_edits_at_the_cursor_across_utf8_characters() {
    let mut model = question_model(
        "fullscreen",
        json!({
            "revision":1,"phase":"blocking","requestId": "q-edit",
            "questions": [{ "id": "text", "question": "Write an answer" }]
        }),
    );
    for code in [
        KeyCode::Char('a'),
        KeyCode::Char('中'),
        KeyCode::Char('🙂'),
        KeyCode::Char('b'),
        KeyCode::Left,
        KeyCode::Left,
        KeyCode::Char('Z'),
    ] {
        assert!(handle_question_key(&key(code), &mut model).is_empty());
    }
    let middle = render(&mut model, 60, 20).frame_text();
    assert!(middle.contains("a中Z▌🙂b"), "{middle}");
    for code in [
        KeyCode::Delete,
        KeyCode::Backspace,
        KeyCode::Home,
        KeyCode::Delete,
        KeyCode::Right,
        KeyCode::Char('界'),
        KeyCode::End,
        KeyCode::Char('!'),
    ] {
        assert!(handle_question_key(&key(code), &mut model).is_empty());
    }
    let actions = preview_and_submit(&mut model, KeyCode::Enter);
    assert_eq!(
        actions[0].answers.as_ref().unwrap()[0].custom.as_deref(),
        Some("中界b!")
    );
}

#[test]
fn free_text_and_chat_draft_survive_switch_and_control_c_parking() {
    let mut model = question_model("minimal", real_first_question_payload());
    for c in "abc".chars() {
        handle_question_key(&key(KeyCode::Char(c)), &mut model);
    }
    assert!(handle_question_key(&key(KeyCode::Left), &mut model).is_empty());
    let text = render(&mut model, 90, 24).frame_text();
    assert!(
        text.contains("ab▌c") && text.contains("Tab/Shift+Tab"),
        "{text}"
    );
    assert!(handle_question_key(&key(KeyCode::Tab), &mut model).is_empty());
    let text = render(&mut model, 90, 24).frame_text();
    assert!(text.contains("Pick any that apply"), "{text}");

    assert!(handle_question_key(&key(KeyCode::Left), &mut model).is_empty());
    let text = render(&mut model, 90, 24).frame_text();
    assert!(
        text.contains("ab▌c"),
        "text and caret are kept across navigation: {text}"
    );

    let shared = SharedState::new();
    let mut editor = TextArea::new();
    editor.set_text("chat draft");
    handle_key(&key(KeyCode::Esc), &shared, &mut editor, &mut model);
    assert!(model.blocking_parked());
    handle_key(&key(KeyCode::Tab), &shared, &mut editor, &mut model);
    assert!(render(&mut model, 90, 24).frame_text().contains("ab▌c"));
    let clear = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
    handle_key(&clear, &shared, &mut editor, &mut model);
    assert!(model.blocking_parked());
    handle_key(&key(KeyCode::Tab), &shared, &mut editor, &mut model);
    assert_eq!(editor.text(), "chat draft");
    assert!(model.has_pending_questions());
    let updated = render(&mut model, 90, 24).frame_text();
    assert!(updated.contains("ab▌c"), "{updated}");
    assert!(shared.sink.lock().unwrap().drain().is_empty());
}

#[test]
fn option_less_card_and_live_job_summary_coexist_at_short_and_tall_heights() {
    for (width, height) in [(70u16, 18u16), (80, 24), (100, 40)] {
        let mut model = question_model("fullscreen", real_four_question_payload());
        model.apply(&PresentationEvent::new(
            2,
            "work_surface_snapshot",
            json!({
                "sessionId": "parent",
                "generation": 4,
                "revision": 1,
                "initial": false,
                "jobs": [{
                    "id": "job-1", "kind": "bash", "label": "pnpm test",
                    "status": "running", "origin": "tool", "owner": "parent", "scope": "current",
                    "startedAt": 10, "reported": false
                }],
                "subagents": []
            }),
        ));
        let frame = render(&mut model, width, height);
        let text = frame.frame_text();
        assert!(
            text.contains("[1/4 · What next?] What would you like to work on"),
            "{width}x{height}: the first of four items still renders: {text}"
        );
        assert!(
            text.contains("输入回答…"),
            "{width}x{height}: the free-text answer row stays reachable: {text}"
        );
        assert!(
            !text.contains("1  ○  New task"),
            "{width}x{height}: no other item's options are leaked: {text}"
        );
        assert!(
            !text.contains("pnpm test") && !text.contains("Commands"),
            "{width}x{height}: no retired Tasks dock row is painted: {text}"
        );
        assert!(
            text.contains("命令运行中") && text.contains("/team"),
            "{width}x{height}: the one-line summary still names the job entry: {text}"
        );
    }
}

#[test]
fn free_text_paste_and_long_answers_wrap_without_losing_the_hint() {
    let mut model = question_model("fullscreen", real_first_question_payload());
    let mut textarea = TextArea::new();
    dsh_build_tui::tui::handle_paste("first line\nsecond line", &mut textarea, &mut model);
    let text = render(&mut model, 60, 18).frame_text();
    assert!(
        text.contains("first line second line"),
        "paste becomes one answer line: {text}"
    );

    let long = "A".repeat(180);
    dsh_build_tui::tui::handle_paste(&long, &mut textarea, &mut model);
    let text = render(&mut model, 60, 18).frame_text();
    assert!(text.contains("AAAA"), "long answer wraps: {text}");
    assert!(
        text.contains("Enter"),
        "the live hint survives overflow: {text}"
    );
    assert!(!model.blocking_parked());
}

#[test]
fn the_accent_runs_down_the_whole_question_panel_not_only_the_title() {
    for mode in ["minimal", "fullscreen"] {
        let mut model = question_model(
            mode,
            json!({
                "revision":1,"phase":"blocking","requestId": "q-accent-panel",
                "questions": [{
                    "id": "files",
                    "header": "Select",
                    "question": "Which files?",
                    "options": options(),
                    "detail": "detail line",
                }],
            }),
        );
        let frame = render(&mut model, 80, 24);
        let title = frame.row_of("◇ [1/1");
        let hint = frame.row_of("Esc 暂放");
        assert!(title < hint, "{mode}: title before hint");
        for y in title..=hint {
            let row = frame.row_text(y);
            assert!(
                row.starts_with("┃ "),
                "{mode}: row {y} keeps the panel accent: {row:?}"
            );
            let cells = frame.glyph_cells(y);
            assert_eq!(
                cells.first().map(|cell| cell.fg),
                Some(theme::palette().accent_focus),
                "{mode}: row {y} accent takes the theme role"
            );
            assert_eq!(
                cells.first().map(|cell| cell.bg),
                Some(theme::palette().bg_base),
                "{mode}: row {y} accent stays outside focus fills"
            );
        }
        for needle in ["1  ○  a.ts", "detail line", "Esc 暂放"] {
            assert!(frame.frame_text().contains(needle), "{mode}: {needle}");
        }
    }
}

#[test]
fn the_accent_gutter_keeps_options_and_hints_usable_at_narrow_widths() {
    for width in [24u16, 26, 30] {
        let mut model = multi_model(options());
        let frame = render(&mut model, width, 24);
        let text = frame.frame_text();
        assert!(
            text.contains("1  ○  a.ts"),
            "{width}: the option survives the accent gutter: {text}"
        );
        assert!(
            text.contains("Space") || text.contains("空格切换"),
            "{width}: the live hint survives the accent gutter: {text}"
        );
        let card_rows: Vec<String> = frame
            .rows()
            .into_iter()
            .filter(|row| row.starts_with("┃ "))
            .collect();
        assert!(!card_rows.is_empty(), "{width}: the card is visible");
        for row in card_rows {
            assert!(
                UnicodeWidthStr::width(row.as_str()) <= width as usize,
                "{width}: row fits after wrapping at the content width: {row:?}"
            );
        }
    }
}

#[test]
fn multiple_free_text_answers_survive_switching_and_submit_without_loss() {
    let payload = json!({
        "revision":1,"phase":"blocking","requestId": "q-multi-free",
        "questions": [
            { "id": "topic", "question": "What should change?" },
            {
                "id": "priority",
                "question": "How urgent?",
                "options": [{ "label": "Low" }, { "label": "High" }]
            },
            { "id": "note", "question": "Anything else?" }
        ]
    });
    let mut model = question_model("fullscreen", payload);
    for c in "修复鲸尾".chars() {
        assert!(handle_question_key(&key(KeyCode::Char(c)), &mut model).is_empty());
    }
    // Switch forward to the option item, answer it, and land on the last item.
    assert!(handle_question_key(&key(KeyCode::Left), &mut model).is_empty());
    assert!(handle_question_key(&key(KeyCode::Tab), &mut model).is_empty());
    assert!(handle_question_key(&key(KeyCode::Char('1')), &mut model).is_empty());
    let text = render(&mut model, 90, 28).frame_text();
    assert!(text.contains("Anything else?"), "{text}");
    for c in "补充".chars() {
        assert!(handle_question_key(&key(KeyCode::Char(c)), &mut model).is_empty());
    }
    let mut textarea = TextArea::new();
    assert!(handle_question_key(&key(KeyCode::Left), &mut model).is_empty());
    dsh_build_tui::tui::handle_paste("，粘贴内容", &mut textarea, &mut model);

    // Walk all the way back and forward again: every answer stays in its item.
    assert!(handle_question_key(&key(KeyCode::BackTab), &mut model).is_empty());
    let text = render(&mut model, 90, 28).frame_text();
    assert!(text.contains("●  Low") || text.contains("● Low"), "{text}");
    assert!(handle_question_key(&key(KeyCode::Left), &mut model).is_empty());
    let text = render(&mut model, 90, 28).frame_text();
    assert!(text.contains("修复鲸▌尾"), "{text}");
    assert!(handle_question_key(&key(KeyCode::Tab), &mut model).is_empty());
    assert!(handle_question_key(&key(KeyCode::Right), &mut model).is_empty());
    let text = render(&mut model, 90, 28).frame_text();
    assert!(text.contains("补，粘贴内容▌充"), "{text}");

    let actions = preview_and_submit(&mut model, KeyCode::Enter);
    assert_eq!(actions.len(), 1);
    let answers = actions[0].answers.as_ref().expect("answers");
    assert_eq!(answers.len(), 3);
    assert_eq!(answers[0].custom.as_deref(), Some("修复鲸尾"));
    assert_eq!(answers[1].selected, vec!["Low"]);
    assert_eq!(answers[2].custom.as_deref(), Some("补，粘贴内容充"));
    assert!(
        answers
            .iter()
            .all(|answer| !answer.custom.as_deref().unwrap_or("").is_empty()
                || !answer.selected.is_empty()),
        "no answered item was dropped: {answers:?}"
    );
}

#[test]
fn chinese_typing_reaches_the_card_through_the_real_key_dispatch() {
    let shared = SharedState::new();
    let mut model = question_model("fullscreen", real_first_question_payload());
    let mut textarea = TextArea::new();
    for c in "中文任务".chars() {
        handle_key(&key(KeyCode::Char(c)), &shared, &mut textarea, &mut model);
    }
    assert!(
        textarea.text().is_empty(),
        "card input must not fall into the hidden composer"
    );
    let text = render(&mut model, 90, 28).frame_text();
    assert!(
        text.contains("中文任务"),
        "committed IME characters reach the free-text answer row: {text}"
    );
    handle_key(&key(KeyCode::Backspace), &shared, &mut textarea, &mut model);
    let text = render(&mut model, 90, 28).frame_text();
    assert!(
        text.contains("中文任") && !text.contains("中文任务"),
        "{text}"
    );
}

#[test]
fn the_free_text_caret_stays_visible_in_a_narrow_card() {
    for mode in ["fullscreen", "minimal"] {
        let mut model = question_model(mode, real_first_question_payload());
        let mut editor = TextArea::new();
        let answer = format!("START{}END", "中🙂".repeat(32));
        dsh_build_tui::tui::handle_paste(&answer, &mut editor, &mut model);
        let tail = render(&mut model, 60, 20).frame_text();
        assert!(tail.contains("END▌") && !tail.contains("START"), "{tail}");

        let home = KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL);
        handle_question_key(&home, &mut model);
        let head = render(&mut model, 60, 20).frame_text();
        assert!(head.contains("▌START") && !head.contains("END"), "{head}");

        let end = KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL);
        handle_question_key(&end, &mut model);
        assert!(render(&mut model, 60, 20).frame_text().contains("END▌"));
    }
}

struct GatedClipboard(Mutex<mpsc::Receiver<PasteProbeOutcome>>);

impl ClipboardSource for GatedClipboard {
    fn probe(&self) -> PasteProbeOutcome {
        self.0
            .lock()
            .unwrap()
            .recv()
            .unwrap_or(PasteProbeOutcome::Empty)
    }
}

fn request_question_paste(
    shared: &mut SharedState,
    editor: &mut TextArea,
    model: &mut TimelineModel,
) -> mpsc::Sender<PasteProbeOutcome> {
    let (tx, rx) = mpsc::channel();
    shared.set_clipboard_source(Arc::new(GatedClipboard(Mutex::new(rx))));
    let paste = KeyEvent::new(KeyCode::Char('v'), KeyModifiers::CONTROL);
    handle_key(&paste, shared, editor, model);
    tx
}

fn finish_question_paste(
    shared: &SharedState,
    editor: &mut TextArea,
    model: &mut TimelineModel,
    tx: mpsc::Sender<PasteProbeOutcome>,
    outcome: PasteProbeOutcome,
) {
    tx.send(outcome).unwrap();
    let pending = shared
        .paste_probe_rx
        .lock()
        .unwrap()
        .take()
        .expect("Ctrl+V starts a clipboard probe");
    let result = pending
        .receiver
        .recv_timeout(Duration::from_secs(2))
        .unwrap();
    pending.apply(editor, model, result);
}

#[test]
fn bracketed_and_clipboard_paste_share_the_free_text_caret_and_cleaning() {
    let mut model = question_model("minimal", real_first_question_payload());
    let mut shared = SharedState::new();
    let mut editor = TextArea::new();
    editor.set_text("chat draft");
    for code in [KeyCode::Char('a'), KeyCode::Char('界'), KeyCode::Left] {
        handle_key(&key(code), &shared, &mut editor, &mut model);
    }
    dsh_build_tui::tui::handle_paste("中\n🙂\u{1b}", &mut editor, &mut model);

    let tx = request_question_paste(&mut shared, &mut editor, &mut model);
    finish_question_paste(
        &shared,
        &mut editor,
        &mut model,
        tx,
        PasteProbeOutcome::Text("\tB\r尾\u{7}".into()),
    );
    let frame = render(&mut model, 90, 24).frame_text();
    assert!(frame.contains("a中 🙂 B 尾▌界"), "{frame}");
    assert_eq!(editor.text(), "chat draft");
}

#[test]
fn a_late_free_text_probe_cannot_reach_another_owner() {
    for focus_changes in [
        vec![KeyCode::Esc],
        vec![KeyCode::Esc, KeyCode::Tab],
        vec![KeyCode::Tab],
        vec![KeyCode::Tab, KeyCode::Left],
        vec![KeyCode::Enter, KeyCode::Enter],
    ] {
        let mut model = question_model("fullscreen", real_first_question_payload());
        let mut shared = SharedState::new();
        let mut editor = TextArea::new();
        editor.set_text("chat draft");
        dsh_build_tui::tui::handle_paste("answer", &mut editor, &mut model);
        let tx = request_question_paste(&mut shared, &mut editor, &mut model);
        for code in &focus_changes {
            handle_key(&key(*code), &shared, &mut editor, &mut model);
        }
        finish_question_paste(
            &shared,
            &mut editor,
            &mut model,
            tx,
            PasteProbeOutcome::Text("NEVER-PASTE".into()),
        );
        let frame = render(&mut model, 90, 24).frame_text();
        assert!(!frame.contains("NEVER-PASTE"), "{focus_changes:?}: {frame}");
        assert_eq!(editor.text(), "chat draft", "{focus_changes:?}");
    }
}

#[test]
fn a_free_text_probe_ignores_images() {
    let mut model = question_model("fullscreen", real_first_question_payload());
    let mut shared = SharedState::new();
    let mut editor = TextArea::new();
    editor.set_text("chat draft");
    let tx = request_question_paste(&mut shared, &mut editor, &mut model);
    finish_question_paste(
        &shared,
        &mut editor,
        &mut model,
        tx,
        PasteProbeOutcome::Image(ProbeImage {
            media_type: "image/png".into(),
            data: vec![1, 2, 3],
        }),
    );
    let frame = render(&mut model, 90, 24).frame_text();
    assert!(frame.contains("▌输入回答…"), "{frame}");
    assert_eq!(editor.text(), "chat draft");
}
