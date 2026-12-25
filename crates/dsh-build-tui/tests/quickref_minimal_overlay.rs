//! Minimal 速查浮层几何回归。
//!
//! 速查是整屏模态：自然尺寸和居中按完整终端计算。
//! Minimal 的 inline viewport 默认只有 live 区高度（约 6 行），旧实现直接拿
//! `frame.area` 布局，浮动面板只剩两条边框、内容不可见（复核帧
//! 38/39）。本测试锁四条：打开时 viewport 撑满终端且面板落在合同几何上；
//! 滚动能到末尾分组；关闭后 viewport 收回 live 高度且浮层不留残影；<24×7
//! 极小窗只显示 resize 提示（旧实现在 22/23 列 panic、24×6 开一个不可见
//! 浮层并吞掉下一个键）。
//!
//! 本文件在 随修复移植到 main 基线（DSH rc.5），断言与
//! 候选一致； 锁（浮层期间提交仍逐帧消费）保留。

use std::io::{self, Write};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::json;

use dsh_build_tui::SharedState;
use dsh_build_tui::dto::PresentationEvent;
use dsh_build_tui::terminal::Terminal;
use dsh_build_tui::tui::{TimelineModel, handle_key, render_frame};
use ratatui::TerminalOptions;
use ratatui::Viewport;
use ratatui::backend::{Backend, ClearType, WindowSize};
use ratatui::buffer::{Buffer, Cell};
use ratatui::layout::{Position, Rect, Size};
use xai_ratatui_textarea::{TextArea, TextAreaState};

/// 屏幕记录 backend：保留真实 cell 状态，并在画宽字符后清掉续格 ——
/// ratatui 的 TestBackend 不处理续格，覆写历史行时会留下残字（"鼠N标"）。
/// `render_frame` 还要求 backend 实现 `Write`（同步输出的转义序列出口）。
struct ScreenBackend {
    buf: Buffer,
    pos: Position,
}

impl ScreenBackend {
    fn new(width: u16, height: u16) -> Self {
        Self {
            buf: Buffer::empty(Rect::new(0, 0, width, height)),
            pos: Position::new(0, height.saturating_sub(1)),
        }
    }

    fn buffer(&self) -> &Buffer {
        &self.buf
    }
}

/// 记录缓冲的真实区域滚动语义：区间内各行整体位移 `n` 行，让出的行清空，
/// 与终端响应 CSI S/T 一致。空实现会留下「已滚动」位置上的旧字形，特性腿
/// 读到的画面就不是真实 backend 会显示的画面。
#[cfg(feature = "scrolling-regions")]
fn scroll_region(buf: &mut Buffer, region: std::ops::Range<u16>, n: u16, down: bool) {
    let width = buf.area.width as usize;
    let start = (width * region.start.min(buf.area.height) as usize).min(buf.content.len());
    let end = (width * region.end.min(buf.area.height) as usize).min(buf.content.len());
    let cells = width * n as usize;
    if end <= start {
        return;
    }
    if cells >= end - start {
        for cell in &mut buf.content[start..end] {
            *cell = Cell::default();
        }
    } else if down {
        buf.content[start..end].rotate_right(cells);
        for cell in &mut buf.content[start..start + cells] {
            *cell = Cell::default();
        }
    } else {
        buf.content[start..end].rotate_left(cells);
        for cell in &mut buf.content[end - cells..end] {
            *cell = Cell::default();
        }
    }
}

impl Backend for ScreenBackend {
    type Error = std::io::Error;

    // `scrolling-regions` 是仅测试使用的 ratatui 特性（生产构建不带）：
    // trait 方法只在该特性腿存在，故与生产 `FixedSizeBackend` 一样按特性门补。
    #[cfg(feature = "scrolling-regions")]
    fn scroll_region_up(&mut self, region: std::ops::Range<u16>, n: u16) -> io::Result<()> {
        scroll_region(&mut self.buf, region, n, false);
        Ok(())
    }

    #[cfg(feature = "scrolling-regions")]
    fn scroll_region_down(&mut self, region: std::ops::Range<u16>, n: u16) -> io::Result<()> {
        scroll_region(&mut self.buf, region, n, true);
        Ok(())
    }

    fn draw<'a, I>(&mut self, content: I) -> io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        let (width, height) = (self.buf.area.width, self.buf.area.height);
        for (x, y, cell) in content {
            if x < width && y < height {
                self.buf[(x, y)] = cell.clone();
                let cell_width = unicode_width::UnicodeWidthStr::width(cell.symbol()) as u16;
                for next in x + 1..x.saturating_add(cell_width).min(width) {
                    self.buf[(next, y)].reset();
                }
            }
        }
        Ok(())
    }

    fn hide_cursor(&mut self) -> io::Result<()> {
        Ok(())
    }

    fn show_cursor(&mut self) -> io::Result<()> {
        Ok(())
    }

    fn get_cursor_position(&mut self) -> io::Result<Position> {
        Ok(self.pos)
    }

    fn set_cursor_position<P: Into<Position>>(&mut self, position: P) -> io::Result<()> {
        self.pos = position.into();
        Ok(())
    }

    fn clear(&mut self) -> io::Result<()> {
        self.buf.reset();
        Ok(())
    }

    fn clear_region(&mut self, clear_type: ClearType) -> io::Result<()> {
        if clear_type == ClearType::All {
            self.buf.reset();
        }
        Ok(())
    }

    fn size(&self) -> io::Result<Size> {
        Ok(self.buf.area.as_size())
    }

    fn window_size(&mut self) -> io::Result<WindowSize> {
        Ok(WindowSize {
            columns_rows: self.buf.area.as_size(),
            pixels: Size::new(0, 0),
        })
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Write for ScreenBackend {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn minimal_model() -> TimelineModel {
    let mut model = TimelineModel::new();
    model.apply(
        &PresentationEvent::new(u32::MAX, "screen_mode", json!({ "mode": "minimal" }))
            .with_control(true),
    );
    model
}

/// 真实 Minimal 的 inline viewport 钉在屏底；backend 光标停在屏底最后一行，
/// `compute_inline_size` 才会把初始视口锚在底部（不是左上角）。
fn bottom_anchored_terminal(width: u16, height: u16) -> Terminal<ScreenBackend> {
    Terminal::with_options(
        ScreenBackend::new(width, height),
        TerminalOptions {
            viewport: Viewport::Inline(4),
        },
    )
    .expect("inline terminal")
}

fn render(
    terminal: &mut Terminal<ScreenBackend>,
    model: &mut TimelineModel,
    textarea: &mut TextArea,
    state: &mut TextAreaState,
) {
    render_frame(terminal, model, textarea, state, true).expect("frame");
}

fn screen(terminal: &Terminal<ScreenBackend>) -> String {
    let buf = terminal.backend().buffer();
    let mut out = String::new();
    for y in 0..buf.area.height {
        for x in 0..buf.area.width {
            out.push_str(buf[(x, y)].symbol());
        }
        out.push('\n');
    }
    out
}

/// 宽字符在 buffer 里占两格，续格是空格；断言前按去空白比较。
fn compact(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

fn ctrl_dot() -> KeyEvent {
    KeyEvent::new(KeyCode::Char('.'), KeyModifiers::CONTROL)
}

fn ch(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
}

fn down() -> KeyEvent {
    KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)
}

fn esc() -> KeyEvent {
    KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)
}

#[test]
fn minimal_quickref_uses_the_whole_terminal_and_restores_the_live_viewport() {
    for (width, height) in [(130u16, 40u16), (80, 24), (60, 12)] {
        let mut terminal = bottom_anchored_terminal(width, height);
        let mut model = minimal_model();
        let mut textarea = TextArea::new();
        let mut state = TextAreaState::default();

        render(&mut terminal, &mut model, &mut textarea, &mut state);
        let live = terminal.viewport_area();
        assert!(
            live.height < height,
            "{width}x{height}: Minimal 起始 viewport 应只是 live 区（{live:?}）"
        );
        assert_eq!(
            live.bottom(),
            height,
            "{width}x{height}: Minimal viewport 必须钉在屏底"
        );

        let shared = SharedState::new();
        handle_key(&ctrl_dot(), &shared, &mut textarea, &mut model);
        assert!(model.shortcuts_open());
        render(&mut terminal, &mut model, &mut textarea, &mut state);

        assert_eq!(
            terminal.viewport_area(),
            Rect::new(0, 0, width, height),
            "{width}x{height}: 速查打开时 inline viewport 必须撑满终端"
        );

        let buf = terminal.backend().buffer();
        let top = (0..height)
            .find(|&y| (0..width).any(|x| buf[(x, y)].symbol() == "╭"))
            .unwrap();
        let left = (0..width).find(|&x| buf[(x, top)].symbol() == "╭").unwrap();
        let right = (left + 1..width)
            .find(|&x| buf[(x, top)].symbol() == "╮")
            .unwrap();
        let bottom = (top + 1..height)
            .find(|&y| buf[(left, y)].symbol() == "╰")
            .unwrap();
        assert!((left + right).abs_diff(width - 1) <= 1);
        assert!((top + bottom).abs_diff(height - 1) <= 1);
        assert!(left >= 2 && right - left < 110);

        let frame = screen(&terminal);
        let text = compact(&frame);
        assert!(
            text.contains("快捷键速查"),
            "{width}x{height}: 标题必须可读，而不是只剩两条边框：\n{frame}"
        );
        assert!(
            text.contains("──输入──"),
            "{width}x{height}: 首个分组内容必须可读：\n{frame}"
        );

        // 滚动到末尾：最后一个分组「鼠标」必须可达（旧 2 行视口永远滚不到）。
        handle_key(&down(), &shared, &mut textarea, &mut model);
        assert_eq!(
            model.shortcuts_mut().scroll,
            1,
            "↓ scrolls one physical line"
        );
        for _ in 0..2 {
            let before = model.shortcuts_mut().scroll;
            handle_key(&down(), &shared, &mut textarea, &mut model);
            let after = model.shortcuts_mut().scroll;
            assert!(
                (before..=before + 1).contains(&after),
                "↓ clamps at the last page"
            );
        }
        model.shortcuts_mut().scroll_by(isize::MAX);
        render(&mut terminal, &mut model, &mut textarea, &mut state);
        let text = compact(&screen(&terminal));
        assert!(
            text.contains("鼠标"),
            "{width}x{height}: 滚到末尾必须看到最后一个分组：\n{text}"
        );

        handle_key(&esc(), &shared, &mut textarea, &mut model);
        assert!(!model.shortcuts_open());
        render(&mut terminal, &mut model, &mut textarea, &mut state);

        let restored = terminal.viewport_area();
        assert!(
            restored.height < height,
            "{width}x{height}: 关闭后 viewport 必须收回 live 高度（{restored:?}）"
        );
        assert_eq!(
            restored.bottom(),
            height,
            "{width}x{height}: 关闭后 viewport 仍钉在屏底"
        );
        let frame = screen(&terminal);
        let text = compact(&frame);
        assert!(
            !text.contains("快捷键速查") && !text.contains("鼠标"),
            "{width}x{height}: 关闭后浮层不得留残影：\n{frame}"
        );
        assert!(
            text.contains("输入消息"),
            "{width}x{height}: 关闭后 composer 必须回到屏底：\n{frame}"
        );
    }
}

/// 完整终端小于 24×7 时速查没有可读区域。旧实现
/// 仍以整屏几何开一个只有边框的浮层，且 22/23 列时 `max(24)` 超过 buffer
/// 宽度直接 panic（`index outside of buffer`）。现与选择模态共用 门槛：
/// 打开后铺满终端的 resize 提示，Esc/再按 Ctrl+. 关闭；普通键仍归浮层。
#[test]
fn tiny_terminal_shows_resize_hint_instead_of_panicking_or_swallowing_keys() {
    for (width, height) in [(22u16, 6u16), (23, 6), (24, 6)] {
        let mut terminal = bottom_anchored_terminal(width, height);
        let mut model = minimal_model();
        let mut textarea = TextArea::new();
        let mut state = TextAreaState::default();
        let shared = SharedState::new();

        render(&mut terminal, &mut model, &mut textarea, &mut state);
        handle_key(&ctrl_dot(), &shared, &mut textarea, &mut model);
        assert!(
            model.shortcuts_open(),
            "{width}x{height}: Ctrl+. 应打开速查"
        );
        // 22/23 列旧实现在这里 panic：整屏几何的 24 列地板超过 buffer 宽度。
        render(&mut terminal, &mut model, &mut textarea, &mut state);

        let frame = screen(&terminal);
        let text = compact(&frame);
        assert!(
            text.contains("请放大窗口") && text.contains("模态操作已暂停"),
            "{width}x{height}: 极小窗必须显示 resize 提示，而不是不可见浮层：\n{frame}"
        );
        assert!(
            !text.contains("快捷键速查"),
            "{width}x{height}: 极小窗不应画一个只有边框的速查面板：\n{frame}"
        );

        // 普通键不能关闭浮层并让后续字符落入输入框。
        handle_key(&ch('a'), &shared, &mut textarea, &mut model);
        assert!(model.shortcuts_open());
        assert!(textarea.text().is_empty());
        handle_key(
            &KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
            &shared,
            &mut textarea,
            &mut model,
        );
        assert!(!model.shortcuts_open(), "{width}x{height}: Esc 应关闭速查");
        render(&mut terminal, &mut model, &mut textarea, &mut state);
        let frame = screen(&terminal);
        assert!(
            !compact(&frame).contains("请放大窗口"),
            "{width}x{height}: 关闭后 resize 提示必须消失：\n{frame}"
        );

        handle_key(&ch('b'), &shared, &mut textarea, &mut model);
        assert_eq!(
            textarea.text(),
            "b",
            "{width}x{height}: 关闭后的下一次键入必须进入草稿（不吞键）"
        );
        render(&mut terminal, &mut model, &mut textarea, &mut state);
        assert!(
            compact(&screen(&terminal)).contains('b'),
            "{width}x{height}: 草稿字符必须显示在 composer：\n{}",
            screen(&terminal)
        );
    }
}

/// 24×7 是合同允许的最小尺寸：面板只有标题 + 1 行内容，但必须能打开、能
/// Esc 关闭并把 viewport 收回屏底（不 panic、不残影）。
#[test]
fn minimum_contract_size_opens_and_closes_without_residue() {
    let (width, height) = (24u16, 7u16);
    let mut terminal = bottom_anchored_terminal(width, height);
    let mut model = minimal_model();
    let mut textarea = TextArea::new();
    let mut state = TextAreaState::default();
    let shared = SharedState::new();

    render(&mut terminal, &mut model, &mut textarea, &mut state);
    handle_key(&ctrl_dot(), &shared, &mut textarea, &mut model);
    render(&mut terminal, &mut model, &mut textarea, &mut state);
    assert_eq!(
        terminal.viewport_area(),
        Rect::new(0, 0, width, height),
        "24×7: 速查打开时 viewport 撑满终端"
    );
    let frame = screen(&terminal);
    let text = compact(&frame);
    assert!(
        text.contains("快捷键速查"),
        "24×7: 面板标题必须可读：\n{frame}"
    );
    assert!(
        !text.contains("请放大窗口"),
        "24×7: 达到合同下限时不应降级成 resize 提示：\n{frame}"
    );

    handle_key(&esc(), &shared, &mut textarea, &mut model);
    render(&mut terminal, &mut model, &mut textarea, &mut state);
    assert_eq!(
        terminal.viewport_area().bottom(),
        height,
        "24×7: 关闭后 viewport 仍钉在屏底"
    );
    let text = compact(&screen(&terminal));
    assert!(
        !text.contains("快捷键速查") && text.contains("输入消息"),
        "24×7: 关闭后不得有残影、composer 回到屏底：\n{text}"
    );
}

/// 回归锁：整屏浮层打开期间结算的输出不能堆进一个
/// “关闭后再打印”的延后队列——否则浮层仍开着时直接退出会把已结算输出只留在
/// Session Log，终端上永远看不到。这里锁原有逐帧 print-once 路径：浮层打开
/// 期间提交仍会立即被 `insert_before` 消费并 ack，关闭浮层不改变这一点。
#[test]
fn settled_commits_are_consumed_while_the_overlay_is_open_not_deferred() {
    let (width, height) = (80u16, 24u16);
    let mut terminal = bottom_anchored_terminal(width, height);
    let mut model = minimal_model();
    let mut textarea = TextArea::new();
    let mut state = TextAreaState::default();
    let shared = SharedState::new();

    // 首帧建立真实 viewport/terminal area，且此时没有待提交内容。
    render(&mut terminal, &mut model, &mut textarea, &mut state);
    model.apply(&PresentationEvent::new(
        1,
        "user_message",
        json!({ "content": "DEFER_TOKEN" }),
    ));
    assert!(
        model.has_pending_commits(),
        "fixture: settle queued a commit"
    );

    handle_key(&ctrl_dot(), &shared, &mut textarea, &mut model);
    render(&mut terminal, &mut model, &mut textarea, &mut state);
    assert!(
        !model.has_pending_commits(),
        "整屏浮层打开期间提交必须仍按原有逐帧路径消费并 ack——延后队列会让\
         浮层开着直接退出时丢失终端可见输出（M1）"
    );
    let frame = screen(&terminal);
    assert!(
        compact(&frame).contains("快捷键速查"),
        "浮层仍应是当前可见帧（提交走 insert_before 进入 scrollback）：\n{frame}"
    );

    // 浮层期间再来一次 settle：同样立即消费，不得积压到关闭/退出。
    model.apply(&PresentationEvent::new(
        2,
        "user_message",
        json!({ "content": "DEFER_TOKEN_TWO" }),
    ));
    render(&mut terminal, &mut model, &mut textarea, &mut state);
    assert!(!model.has_pending_commits(), "浮层期间新增提交同样不得延后");

    // 关闭浮层后仍无积压；原有 print-once 前沿保持“恰好一次”。
    handle_key(&esc(), &shared, &mut textarea, &mut model);
    render(&mut terminal, &mut model, &mut textarea, &mut state);
    assert!(
        !model.has_pending_commits(),
        "关闭浮层后不得因为延后队列而补打一批迟到的内容"
    );
}
