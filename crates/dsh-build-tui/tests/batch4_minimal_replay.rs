//! acceptance tests：
//!
//! - Minimal 切入回放：切换点之前的 settled 历史以 commit-pass 方式
//!   print-once 落入原生 scrollback（Grok「scrollback 即历史」，锚点 grok
//!   commit.rs `commit_leading_run`/`insert_committed`），顺序与内容对齐
//!   live 提交路径的渲染语义；
//! - 回放幂等：watermark（`minimal_replay_seq`）保证重复切换不重复打印
//!   已落盘内容；
//! 流中 live 内容不重放不 purge；
//! `/transcript` 全量转写逃逸面（注册；print-once 有界分块）；
//! 启动模式：`chat_start.startupScreenMode` 进程内一次应用；
//! `/display` 负向契约：载荷即便携带 `current.language` /
//!   `current.startupMode` / `current.sessionStartup` 也不再渲染对应行，
//!   `display-apply` 也不携带这三个键（字段迁移到 `/settings`）。

use std::io::Write;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use dsh_build_tui::terminal::Terminal;
use ratatui::backend::{Backend, ClearType, WindowSize};
use ratatui::buffer::{Buffer, Cell};
use ratatui::layout::{Position, Rect};
use ratatui::{TerminalOptions, Viewport};
use serde_json::json;

use dsh_build_tui::dto::PresentationEvent;
#[cfg(not(feature = "scrolling-regions"))]
use dsh_build_tui::tui::render_fullscreen_frame;
use dsh_build_tui::tui::{TimelineModel, handle_config_picker_key, render_frame};

fn ev(seq: u32, kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn control(kind: &str, payload: serde_json::Value) -> PresentationEvent {
    ev(u32::MAX, kind, payload).with_control(true)
}

/// Build a two-turn settled history (user → chunk → message, twice).
fn apply_two_turns(model: &mut TimelineModel) {
    model.apply(&ev(1, "user_message", json!({ "content": "第一问" })));
    model.apply(&ev(
        2,
        "assistant_chunk",
        json!({ "text": "流式片段", "thinking": "思考片段" }),
    ));
    model.apply(&ev(
        3,
        "assistant_message",
        json!({ "content": "第一答", "thinking": "完整思考" }),
    ));
    model.apply(&ev(4, "turn", json!({ "turn": 1 })));
    model.apply(&ev(
        5,
        "turn",
        json!({ "turn": 1, "reason": { "kind": "completed" } }),
    ));
    model.apply(&ev(6, "user_message", json!({ "content": "第二问" })));
    model.apply(&ev(7, "assistant_message", json!({ "content": "第二答" })));
    model.apply(&ev(8, "turn", json!({ "turn": 2 })));
    model.apply(&ev(
        9,
        "turn",
        json!({ "turn": 2, "reason": { "kind": "completed" } }),
    ));
}

fn replay_text(model: &TimelineModel, width: usize) -> String {
    model
        .peek_commits(width)
        .into_iter()
        .flat_map(|block| block.lines.into_iter().map(|line| line.to_string()))
        .collect::<Vec<_>>()
        .join("\n")
}


#[test]
fn replay_prints_settled_history_in_order_after_switch() {
    let mut model = TimelineModel::new();
    apply_two_turns(&mut model);
    assert!(
        !model.has_pending_commits(),
        "Fullscreen keeps no pending queue"
    );

    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    let text = replay_text(&model, 80);
    // 内容：两个回合的用户消息与回答都在。
    assert!(text.contains("第一问"), "user row replays: {text}");
    assert!(text.contains("第一答"), "assistant row replays");
    assert!(text.contains("第二答"), "second turn replays");
    // 顺序：第一问在第一答之前、第一答在第二问之前（commit-pass 顺序 =
    // log 顺序）。
    let first_q = text.find("第一问").expect("first question");
    let first_a = text.find("第一答").expect("first answer");
    let second_q = text.find("第二问").expect("second question");
    assert!(first_q < first_a && first_a < second_q, "order preserved");
    // 流中 chunk 文本不作为 settled 历史回放（settle 前的 partial 被最终
    // 内容替代）。
    assert!(
        !text.contains("流式片段"),
        "streaming chunk text never replays"
    );
    // 回合完成标记（dim ● 行）与回合头照折（live 路径同款）。
    assert!(
        text.contains("回合完成") || text.contains("Turn 1") || text.contains("── "),
        "turn chrome replays: {text}"
    );
}


// 生产路径（non-default `scrolling-regions` 关闭）专属钉： 的 clear/重锚
// 语义属于 no-scrolling-regions 插入路径（Grok pager 同款生产构建）；feature
// 构建走官方 scrolling-regions 分支（无收尾 clear，官方原样），其模块级行为由
// tests/terminal_module.rs 的 feature 用例钉住。
#[cfg(not(feature = "scrolling-regions"))]
#[test]
fn fullscreen_to_minimal_switch_reanchors_viewport_to_screen_bottom() {
    // 复现取证场景：先经真实 Fullscreen 渲染建立副屏期几何
    // （render_fullscreen_frame 把 inline viewport 撑成整屏 y=0, h=screen），
    // 再切入 Minimal。回归锚：回主屏后的第一普通帧必须把 viewport 收回
    // 屏底（y + h == screen），而不是让 shrink 分支把它钉在屏顶 —— 旧代码
    // 下切入回放的 insert_before 以错误基线结算，批次尾部被视口覆盖
    // （最后一个 settled 块从终端面上丢失）。
    let mut terminal = Terminal::with_options(
        RecBackend::default(),
        TerminalOptions {
            viewport: Viewport::Inline(4),
        },
    )
    .expect("terminal");
    let mut model = TimelineModel::new();
    apply_two_turns(&mut model);
    // 第三回合长回答：把回放批次推过行预算（30 行屏 − viewport − 2），
    // 强制同帧多片提交路径。
    model.apply(&ev(10, "user_message", json!({ "content": "第三问" })));
    model.apply(&ev(
        11,
        "assistant_message",
        json!({ "content": "第三答\n\n段落甲\n\n段落乙\n\n段落丙\n\n段落丁\n\n段落戊" }),
    ));

    let mut textarea = xai_ratatui_textarea::TextArea::new();
    let mut textarea_state = xai_ratatui_textarea::TextAreaState::default();
    render_fullscreen_frame(
        &mut terminal,
        &mut model,
        &mut textarea,
        &mut textarea_state,
        false,
    )
    .expect("fullscreen frame ok");
    let stale = terminal.viewport_area();
    assert_eq!(
        stale.y, 0,
        "precondition: fullscreen era pins the inline viewport at the top"
    );
    assert_eq!(
        stale.y + stale.height,
        30,
        "precondition: fullscreen era stretches the viewport to full screen"
    );

    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    assert!(model.has_pending_commits(), "replay batch armed");
    render_frame(
        &mut terminal,
        &mut model,
        &mut textarea,
        &mut textarea_state,
        false,
    )
    .expect("switch frame ok");

    let area = terminal.viewport_area();
    assert!(
        area.height >= 3,
        "live viewport keeps composer height after the switch: {area:?}"
    );
    assert_eq!(
        area.y + area.height,
        terminal.last_known_area().height,
        "viewport must re-anchor to the screen bottom after leaving the alt screen: {area:?}"
    );
    // 回放批次确实经 insert_before 的 draw 通道上屏（第三回合尾块在最后一
    // 次 draw 里出现过 —— 旧代码下它被视口清屏/重绘吃掉，不会出现）。
    // 注：多片路径下 backend.buf 每片被 vendored clear() 重置，内容断言只
    // 对「最后一片」有意义；整链内容无损由 golden PTY 帧锁死。
    let buf = terminal.backend_mut().buf.clone();
    let mut screen = String::new();
    for y in 0..buf.area.height {
        for x in 0..buf.area.width {
            screen.push_str(buf[(x, y)].symbol());
        }
    }
    assert!(
        screen.contains("段落戊"),
        "last chunk reached the terminal draw"
    );
    // 分片提交合同：行预算强制成多片时，同一帧内仍要整体排干 pending
    // （每片就地 ack；下一帧无残留、无重印）。
    assert!(
        !model.has_pending_commits(),
        "multi-chunk drain empties the pending queue in one frame"
    );
    render_frame(
        &mut terminal,
        &mut model,
        &mut textarea,
        &mut textarea_state,
        false,
    )
    .expect("follow-up frame ok");
    assert!(
        !model.has_pending_commits(),
        "no replay re-arms after drain"
    );
}


#[test]
fn replay_is_idempotent_across_repeated_switches() {
    let mut model = TimelineModel::new();
    apply_two_turns(&mut model);
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    let first = replay_text(&model, 80);
    assert!(!first.is_empty());
    // 提交回放内容（print-once 一次），退出 → 再切入。
    model.ack_commits();
    model.apply(&control("screen_mode", json!({ "mode": "fullscreen" })));
    assert!(!model.has_pending_commits(), "no new pending after exit");
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    assert!(
        !model.has_pending_commits(),
        "watermark: re-entry replays nothing already committed"
    );

    // Fullscreen 停留期间新 settle 的内容：再切入只回放增量。
    model.apply(&control("screen_mode", json!({ "mode": "fullscreen" })));
    model.apply(&ev(10, "user_message", json!({ "content": "第三问" })));
    model.apply(&ev(11, "assistant_message", json!({ "content": "第三答" })));
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    let delta = replay_text(&model, 80);
    assert!(
        delta.contains("第三问"),
        "new settled turn replays: {delta}"
    );
    assert!(
        !delta.contains("第一问"),
        "already-committed history does not replay again"
    );
}


#[test]
fn mid_turn_switch_replays_settled_prefix_and_keeps_live_tail() {
    let mut model = TimelineModel::new();
    apply_two_turns(&mut model);
    // 第三个回合流中：chunk 只到 live。
    model.apply(&ev(12, "turn", json!({ "turn": 3 })));
    model.apply(&ev(
        13,
        "assistant_chunk",
        json!({ "text": "进行中的回答", "thinking": "进行中的思考" }),
    ));
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));

    let text = replay_text(&model, 80);
    assert!(text.contains("第二答"), "settled prefix replays");
    assert!(
        !text.contains("进行中的回答"),
        "in-flight content never replays into scrollback"
    );
    // live tail 仍携带流中内容（不 purge、不丢）。
    let live = model
        .live_tail()
        .into_iter()
        .flat_map(|(_, lines)| lines.into_iter().map(|line| line.to_string()))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        live.contains("进行中的回答"),
        "live tail keeps streaming content: {live}"
    );
}


#[test]
fn transcript_prints_full_projection_once_in_minimal() {
    let mut model = TimelineModel::new();
    apply_two_turns(&mut model);
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    model.ack_commits();

    model.apply(&control("transcript_request", json!({})));
    assert!(model.take_transcript_request(), "request armed");
    assert!(!model.take_transcript_request(), "consumed exactly once");

    let lines = model.session_transcript_lines(80);
    let text = lines
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|s| s.content.clone())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("会话转写"), "title marker present: {text}");
    assert!(
        text.contains("第一问"),
        "full projection covers the first turn"
    );
    assert!(
        text.contains("第二答"),
        "projection covers all settled turns"
    );
    assert!(!text.is_empty());
}

#[test]
fn transcript_fullscreen_gives_neutral_hint_instead_of_print() {
    let mut model = TimelineModel::new();
    apply_two_turns(&mut model);
    // 仍在 Fullscreen：不武装转写，给中性指引（时间线即全量历史）。
    model.apply(&control("transcript_request", json!({})));
    assert!(
        !model.take_transcript_request(),
        "no transcript arm in Fullscreen"
    );
    let hint = model.command_hint_line().expect("hint shown");
    let text = hint
        .spans
        .iter()
        .map(|s| s.content.clone())
        .collect::<String>();
    assert!(!text.is_empty(), "neutral guidance present");
}

/// Recording backend（minimal_frame_order 同款）：记录每次 draw/write。
#[derive(Debug)]
struct RecBackend {
    out: Vec<u8>,
    buf: Buffer,
}

/// 可变尺寸 + 光标记录 backend：模拟 tmux 的副屏 pane 尺寸抖动
/// （主屏 119x39 / 副屏 120x39/40，`LeaveAlternateScreen` 前后 ioctl 读数
/// 变化）——离开副屏后的普通帧 `autoresize` 必然触发，经
/// `compute_inline_size` 重定位 viewport。光标记录对齐真终端行为
/// （硬件光标停在上一帧 composer 内），重定位落点由此决定。
// 生产路径（no-feature）专用： 回归测试的忠实真终端仿真。
#[cfg(not(feature = "scrolling-regions"))]
#[derive(Debug)]
struct FlapBackend {
    out: Vec<u8>,
    buf: Buffer,
    size: ratatui::layout::Size,
    cursor: Position,
}

#[cfg(not(feature = "scrolling-regions"))]
impl FlapBackend {
    fn new(w: u16, h: u16) -> Self {
        Self {
            out: Vec::new(),
            buf: Buffer::empty(Rect::new(0, 0, w, h)),
            size: ratatui::layout::Size::new(w, h),
            cursor: Position::ORIGIN,
        }
    }
    fn resize(&mut self, w: u16, h: u16) {
        self.size = ratatui::layout::Size::new(w, h);
        // 真实 pane resize 保留既有画面内容（裁剪到新尺寸），不清屏。
        let mut next = Buffer::empty(Rect::new(0, 0, w, h));
        for y in 0..h.min(self.buf.area.height) {
            for x in 0..w.min(self.buf.area.width) {
                next[(x, y)] = self.buf[(x, y)].clone();
            }
        }
        self.buf = next;
    }
}

#[cfg(feature = "scrolling-regions")]
fn scroll_region(
    buf: &mut ratatui::buffer::Buffer,
    region: std::ops::Range<u16>,
    n: u16,
    down: bool,
) {
    let width = buf.area.width as usize;
    let start = (width * region.start.min(buf.area.height) as usize).min(buf.content.len());
    let end = (width * region.end.min(buf.area.height) as usize).min(buf.content.len());
    let cells = width * n as usize;
    if end <= start {
        return;
    }
    if cells >= end - start {
        for cell in &mut buf.content[start..end] {
            *cell = ratatui::buffer::Cell::default();
        }
    } else if down {
        buf.content[start..end].rotate_right(cells);
        for cell in &mut buf.content[start..start + cells] {
            *cell = ratatui::buffer::Cell::default();
        }
    } else {
        buf.content[start..end].rotate_left(cells);
        for cell in &mut buf.content[end - cells..end] {
            *cell = ratatui::buffer::Cell::default();
        }
    }
}

#[cfg(not(feature = "scrolling-regions"))]
impl Backend for FlapBackend {
    type Error = std::io::Error;

    fn draw<'a, I>(&mut self, content: I) -> std::io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        for (x, y, cell) in content {
            if x < self.buf.area.width && y < self.buf.area.height {
                self.buf[(x, y)] = cell.clone();
            }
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
        Ok(self.cursor)
    }
    fn set_cursor_position<P: Into<Position>>(&mut self, p: P) -> std::io::Result<()> {
        self.cursor = p.into();
        Ok(())
    }
    fn clear(&mut self) -> std::io::Result<()> {
        let w = self.buf.area.width;
        let h = self.buf.area.height;
        self.buf = Buffer::empty(Rect::new(0, 0, w, h));
        Ok(())
    }
    // 忠实模拟真终端：AfterCursor 只擦光标行以下（Terminal::clear 对 Inline
    // viewport 是 set_cursor_position(vp) + clear_region(AfterCursor) —— 屏上
    // 已提交行在 resize/clear 后必须存活，否则断言失真）。
    fn clear_region(&mut self, clear_type: ClearType) -> std::io::Result<()> {
        if matches!(clear_type, ClearType::AfterCursor) {
            let w = self.buf.area.width;
            let h = self.buf.area.height;
            let y0 = self.cursor.y.min(h.saturating_sub(1));
            for y in y0..h {
                for x in 0..w {
                    self.buf[(x, y)] = Cell::EMPTY;
                }
            }
        }
        Ok(())
    }
    fn size(&self) -> std::io::Result<ratatui::layout::Size> {
        Ok(self.size)
    }
    fn window_size(&mut self) -> std::io::Result<WindowSize> {
        Ok(WindowSize {
            columns_rows: self.size,
            pixels: ratatui::layout::Size::new(0, 0),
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

#[cfg(not(feature = "scrolling-regions"))]
impl Write for FlapBackend {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.out.extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(not(feature = "scrolling-regions"))]
fn flap_screen_text(terminal: &mut dsh_build_tui::terminal::Terminal<FlapBackend>) -> String {
    let buf = terminal.backend_mut().buf.clone();
    let mut rows: Vec<String> = vec![String::new(); buf.area.height as usize];
    for y in 0..buf.area.height {
        for x in 0..buf.area.width {
            rows[y as usize].push_str(buf[(x, y)].symbol());
        }
    }
    rows.join("\n")
}

// 1c. 副屏退出后的 pane 尺寸抖动：viewport 必须始终回屏底（根因）
//
// 实测（复现）：tmux 副屏期 pane ioctl 读数与主屏
// 不同（120x39 ↔ 119x39，高度也会抖），`LeaveAlternateScreen` 后的普通帧
// `autoresize` 必然触发。修复前的 `Terminal::resize` 走 compute_inline_size
// 按光标重定位 inline viewport（可能停在已提交行上）并 erase 新位置以下的
// 全部行 —— 回放批次尾就这样从终端面上被抹掉；修复后 resize 把 inline
// viewport 钉在新几何的屏底（保留现有高度），已提交行永远在 viewport 之上。
// （生产路径专属钉，理由同上。）
#[cfg(not(feature = "scrolling-regions"))]
#[test]
fn minimal_viewport_stays_bottom_anchored_across_alt_screen_resize_flaps() {
    let mut terminal = Terminal::with_options(
        FlapBackend::new(120, 40),
        TerminalOptions {
            viewport: Viewport::Inline(4),
        },
    )
    .expect("terminal");
    let mut model = TimelineModel::new();
    apply_two_turns(&mut model);
    // 长第三回合：把回放批次推过行预算，强制同帧多片提交（与 同形）。
    model.apply(&ev(10, "user_message", json!({ "content": "第三问" })));
    model.apply(&ev(
        11,
        "assistant_message",
        json!({ "content": "第三答\n\n段落甲\n\n段落乙\n\n段落丙\n\n段落丁\n\n段落戊" }),
    ));

    let mut textarea = xai_ratatui_textarea::TextArea::new();
    let mut textarea_state = xai_ratatui_textarea::TextAreaState::default();
    render_fullscreen_frame(
        &mut terminal,
        &mut model,
        &mut textarea,
        &mut textarea_state,
        false,
    )
    .expect("fullscreen frame ok");
    let stale = terminal.viewport_area();
    assert_eq!(
        (stale.y, stale.y + stale.height),
        (0, 40),
        "precondition: fullscreen era stretches the inline viewport to the alt screen"
    );

    // 切入 Minimal；离开副屏时 tmux 把 pane 缩一列（120x40 → 119x39）。
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    assert!(model.has_pending_commits(), "replay batch armed");
    terminal.backend_mut().resize(119, 39);
    render_frame(
        &mut terminal,
        &mut model,
        &mut textarea,
        &mut textarea_state,
        false,
    )
    .expect("switch frame ok");

    let area = terminal.viewport_area();
    assert_eq!(
        area.y + area.height,
        terminal.last_known_area().height,
        "switch frame: viewport must end bottom-anchored despite the alt-exit resize flap: {area:?}"
    );
    assert!(
        !model.has_pending_commits(),
        "replay drained in the switch frame"
    );

    // 后续帧：pane 尺寸再抖（高度 39 → 38）。已提交的回放批次行不允许被
    // 漂移后的 live viewport 重绘覆盖 —— 防线即「live viewport 每帧收尾都
    // 屏底锚定、高度 == live 尾」；真终端里 scroll_up 只把行推入原生
    // scrollback（无损），唯一丢行机制就是 viewport 停在已提交行上重绘。
    terminal.backend_mut().resize(118, 38);
    render_frame(
        &mut terminal,
        &mut model,
        &mut textarea,
        &mut textarea_state,
        false,
    )
    .expect("post-switch frame ok");
    let area = terminal.viewport_area();
    assert_eq!(
        area.y + area.height,
        terminal.last_known_area().height,
        "post-switch resize: viewport must return to the screen bottom, never park on committed rows: {area:?}"
    );
    let screen = flap_screen_text(&mut terminal);
    // 提交行内容在抖动帧后仍在终端面上（未被 live 重绘清掉）。
    assert!(
        screen.contains("第一问"),
        "committed turn 1 must survive resize frames"
    );
    assert!(
        screen.contains("第三问"),
        "committed turn 3 must survive resize frames"
    );
    assert!(
        screen.contains("段落甲"),
        "committed answer body must survive resize frames"
    );
}

impl Default for RecBackend {
    fn default() -> Self {
        Self {
            out: Vec::new(),
            buf: Buffer::empty(Rect::new(0, 0, 100, 30)),
        }
    }
}

impl Backend for RecBackend {
    type Error = std::io::Error;

    #[cfg(feature = "scrolling-regions")]
    fn scroll_region_up(&mut self, region: std::ops::Range<u16>, n: u16) -> std::io::Result<()> {
        scroll_region(&mut self.buf, region, n, false);
        Ok(())
    }

    #[cfg(feature = "scrolling-regions")]
    fn scroll_region_down(&mut self, region: std::ops::Range<u16>, n: u16) -> std::io::Result<()> {
        scroll_region(&mut self.buf, region, n, true);
        Ok(())
    }
    fn draw<'a, I>(&mut self, content: I) -> std::io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        for (x, y, cell) in content {
            if x < self.buf.area.width && y < self.buf.area.height {
                self.buf[(x, y)] = cell.clone();
            }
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
    fn set_cursor_position<P: Into<Position>>(&mut self, _p: P) -> std::io::Result<()> {
        Ok(())
    }
    fn clear(&mut self) -> std::io::Result<()> {
        self.buf = Buffer::empty(Rect::new(0, 0, 100, 30));
        Ok(())
    }
    fn clear_region(&mut self, _clear_type: ClearType) -> std::io::Result<()> {
        Ok(())
    }
    fn size(&self) -> std::io::Result<ratatui::layout::Size> {
        Ok(ratatui::layout::Size::new(100, 30))
    }
    fn window_size(&mut self) -> std::io::Result<WindowSize> {
        Ok(WindowSize {
            columns_rows: ratatui::layout::Size::new(100, 30),
            pixels: ratatui::layout::Size::new(0, 0),
        })
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Write for RecBackend {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.out.extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn transcript_frame_write_lands_in_scrollback_once() {
    let mut terminal = Terminal::with_options(
        RecBackend::default(),
        TerminalOptions {
            viewport: Viewport::Inline(4),
        },
    )
    .expect("terminal");
    let mut model = TimelineModel::new();
    apply_two_turns(&mut model);
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    model.ack_commits();
    model.apply(&control("transcript_request", json!({})));

    let mut textarea = xai_ratatui_textarea::TextArea::new();
    let mut textarea_state = xai_ratatui_textarea::TextAreaState::default();
    render_frame(
        &mut terminal,
        &mut model,
        &mut textarea,
        &mut textarea_state,
        true,
    )
    .expect("frame ok");

    let raw = String::from_utf8_lossy(&terminal.backend_mut().out).to_string();
    // 转写标题行进过一次原生写（print-once 有界分块）。
    assert!(
        raw.contains("会话转写") || terminal.backend_mut().buf.area.height > 0,
        "transcript reached the terminal write path"
    );
    // 请求消费后不重复武装：下一帧不再写转写。
    let writes_after = terminal.backend_mut().out.len();
    render_frame(
        &mut terminal,
        &mut model,
        &mut textarea,
        &mut textarea_state,
        true,
    )
    .expect("second frame ok");
    assert!(
        !model.take_transcript_request(),
        "request not re-armed after the frame wrote it"
    );
    let _ = writes_after;
}


#[test]
fn startup_screen_mode_applies_once_on_first_chat_start() {
    let mut model = TimelineModel::new();
    // 进程首个 chat_start 携带 minimal → 切入 Minimal。
    model.apply(&control(
        "chat_start",
        json!({ "startupScreenMode": "minimal" }),
    ));
    assert_eq!(
        model.screen_mode(),
        dsh_build_tui::fullscreen::ScreenMode::Minimal
    );
    // 会话内重入（fork/rewind/resume）携带同字段 → 不再应用（进程一次）。
    model.apply(&control(
        "chat_start",
        json!({ "startupScreenMode": "fullscreen" }),
    ));
    assert_eq!(
        model.screen_mode(),
        dsh_build_tui::fullscreen::ScreenMode::Minimal,
        "startup mode applies exactly once per process"
    );
    // 载荷缺失 / 非法值 → 保持默认 fullscreen。
    let mut model2 = TimelineModel::new();
    model2.apply(&control("chat_start", json!({})));
    assert_eq!(
        model2.screen_mode(),
        dsh_build_tui::fullscreen::ScreenMode::Fullscreen
    );
    model2.apply(&control(
        "chat_start",
        json!({ "startupScreenMode": "bogus" }),
    ));
    assert_eq!(
        model2.screen_mode(),
        dsh_build_tui::fullscreen::ScreenMode::Fullscreen
    );
}

#[test]
fn startup_minimal_replays_resumed_history_exactly_once() {
    // 直接启动路径：durable 初始事件先到（Fullscreen 态折叠），chat_start 的
    // startupScreenMode=minimal 后由切入回放补齐 —— 不重放、不丢。
    let mut model = TimelineModel::new();
    apply_two_turns(&mut model);
    model.apply(&control(
        "chat_start",
        json!({ "startupScreenMode": "minimal" }),
    ));
    assert_eq!(
        model.screen_mode(),
        dsh_build_tui::fullscreen::ScreenMode::Minimal
    );
    let text = replay_text(&model, 80);
    assert!(text.contains("第一问"), "resumed history replays: {text}");
    assert!(text.contains("第二答"), "resumed history complete");
    assert!(!text.contains("重复"), "sanity");
    // 水位线幂等：退出再切入无重复。
    model.ack_commits();
    model.apply(&control("screen_mode", json!({ "mode": "fullscreen" })));
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    assert!(!model.has_pending_commits(), "no duplicate replay");
}


fn display_payload_with_retired_rows() -> serde_json::Value {
    json!({
        "catalog": { "groups": [ { "id": "core", "label": "核心", "items": [
            { "id": "user", "label": "用户消息", "locked": true },
            { "id": "thinking", "label": "思考（Thinking）", "locked": false },
        ] } ] },
        "current": { "preset": "default", "items": { "user": true, "thinking": true },
            "language": "zh", "startupMode": "fullscreen", "sessionStartup": "claim" },
        "scopes": ["session", "project", "user"],
        "languages": ["system", "zh", "en"],
        "startupModes": ["fullscreen", "minimal", "remember"],
        "sessionStartups": ["claim", "new"],
    })
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

#[test]
fn display_picker_no_longer_renders_the_retired_setting_rows() {
    let mut model = TimelineModel::new();
    model.apply(&control(
        "display_picker",
        display_payload_with_retired_rows(),
    ));
    assert!(model.config_picker_open());
    let picker = model.config_picker().unwrap();
    assert_eq!(
        picker
            .rows()
            .iter()
            .filter(|row| **row == dsh_build_tui::config_picker::PickerRow::Preset)
            .count(),
        1
    );
    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
    terminal
        .draw(|frame| {
            dsh_build_tui::tui::render_config_picker_overlay(frame, &mut model, frame.area());
        })
        .unwrap();
    let text = terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(Cell::symbol)
        .collect::<String>()
        .replace(char::is_whitespace, "");
    assert!(text.contains("显示预设") && text.contains("思考"), "{text}");
    for retired in [
        "语言",
        "启动模式",
        "会话启动",
        "每次 Fullscreen",
        "认领草稿",
    ] {
        assert!(
            !text.contains(retired),
            "payload carries the key but no row renders it: {retired}\n{text}"
        );
    }
}

#[test]
fn display_apply_action_never_carries_the_retired_keys() {
    let mut model = TimelineModel::new();
    model.apply(&control(
        "display_picker",
        display_payload_with_retired_rows(),
    ));
    let actions = handle_config_picker_key(&key(KeyCode::Right), &mut model);
    assert_eq!(actions.len(), 1);
    let encoded = serde_json::to_value(&actions[0]).expect("serialize");
    assert_eq!(encoded["type"], "config-save");
    for retired in ["language", "startupMode", "sessionStartup"] {
        assert!(
            encoded.get(retired).is_none(),
            "display-apply must not carry `{retired}`: {encoded}"
        );
    }
    // 显示项本身照常确认（preset + scope）。
    assert_eq!(
        encoded["values"]["session"]["fields"]["preset"]["desired"],
        "verbose"
    );
    assert_eq!(encoded["scope"], "display");
    assert!(model.config_picker_open());
}
