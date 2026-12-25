//! 900 turn 会话的切入回放性能探针（性能夹具同规模：
//! 900 回合 / ~5400 事件）。 口径：全量回放耗时 ≤ 1s 则不加
//! 「最近 N 回合」截断；超限则记录偏差。断言给 10s 硬上限防退化
//! （真实预算见 PTY/审阅记录）。

use std::time::Instant;

use dsh_build_tui::terminal::Terminal;
use ratatui::backend::{Backend, ClearType, WindowSize};
use ratatui::buffer::{Buffer, Cell};
use ratatui::layout::{Position, Rect, Size};
use ratatui::{TerminalOptions, Viewport};
use serde_json::json;

use dsh_build_tui::dto::PresentationEvent;
use dsh_build_tui::tui::{TimelineModel, render_frame};

fn ev(seq: u32, kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn control(kind: &str, payload: serde_json::Value) -> PresentationEvent {
    ev(u32::MAX, kind, payload).with_control(true)
}

#[derive(Debug, Default)]
struct SinkBackend {
    out: Vec<u8>,
    /// 每次 draw 的 cell 符号流（commit pass 经 draw 路径写出，raw write 在
    /// 测试后端上不承载内容 —— minimal_frame_order 同款断言面）。
    drawn: String,
    buf: Buffer,
}

impl SinkBackend {
    fn new() -> Self {
        Self {
            out: Vec::new(),
            drawn: String::new(),
            buf: Buffer::empty(Rect::new(0, 0, 100, 30)),
        }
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

impl Backend for SinkBackend {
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
            self.drawn.push_str(cell.symbol());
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
        Ok(())
    }
    fn clear_region(&mut self, _clear_type: ClearType) -> std::io::Result<()> {
        Ok(())
    }
    fn size(&self) -> std::io::Result<Size> {
        Ok(Size::new(100, 30))
    }
    fn window_size(&mut self) -> std::io::Result<WindowSize> {
        Ok(WindowSize {
            columns_rows: Size::new(100, 30),
            pixels: Size::new(0, 0),
        })
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl std::io::Write for SinkBackend {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.out.extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn replay_900_turns_full_history_within_budget() {
    let mut model = TimelineModel::new();
    let mut seq = 1u32;
    let build_start = Instant::now();
    for turn in 1..=900u64 {
        model.apply(&ev(seq, "turn", json!({ "turn": turn })));
        seq += 1;
        model.apply(&ev(seq, "user_message", json!({ "content": format!("这是第 {turn} 回合的问题，包含一些中文文本以覆盖 CJK 折行。") })));
        seq += 1;
        model.apply(&ev(
            seq,
            "assistant_chunk",
            json!({ "text": format!("回答 {turn} 的流式片段…"), "thinking": "推理中" }),
        ));
        seq += 1;
        model.apply(&ev(
            seq,
            "assistant_message",
            json!({ "content": format!("## 回答 {turn}\n\n这是一段**最终回答**，包含 markdown 与中文，行数足够代表真实负载。\n\n- 要点一\n- 要点二\n"), "thinking": format!("第 {turn} 回合的完整思考过程，足够长以覆盖真实推理负载。") , "usage": { "inputTokens": 100, "outputTokens": 50 } }),
        ));
        seq += 1;
        model.apply(&ev(seq, "tool_result", json!({ "name": "read", "callId": format!("c{turn}"), "ok": true, "view": { "card": "read", "title": "src/lib.rs", "lines": "fn main() {}" } })));
        seq += 1;
        model.apply(&ev(
            seq,
            "turn",
            json!({ "turn": turn, "reason": { "kind": "completed" } }),
        ));
        seq += 1;
    }
    let build = build_start.elapsed();

    // 切入回放：apply（折叠 + pending 入队）+ 首帧 commit-pass 写出。
    let switch_start = Instant::now();
    model.apply(&control("screen_mode", json!({ "mode": "minimal" })));
    let switch = switch_start.elapsed();

    let mut terminal = Terminal::with_options(
        SinkBackend::new(),
        TerminalOptions {
            viewport: Viewport::Inline(4),
        },
    )
    .expect("terminal");
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    let mut textarea_state = xai_ratatui_textarea::TextAreaState::default();
    let frame_start = Instant::now();
    render_frame(
        &mut terminal,
        &mut model,
        &mut textarea,
        &mut textarea_state,
        true,
    )
    .expect("frame ok");
    let frame = frame_start.elapsed();

    let total_turns = 900;
    println!(
        "REPLAY900 build={build:?} switch(fold+enqueue)={switch:?} first_frame(commit-pass write)={frame:?} turns={total_turns}"
    );
    // 内容完整性抽查：首尾回合都进过一次 print-once 输出（draw 符号流），
    // 且 pending 已 ack（写成功后提交游标推进）。
    assert!(
        !model.has_pending_commits(),
        "replay batch acked after the frame wrote it"
    );
    assert!(
        terminal.backend().drawn.contains("这是第 1 回合的问题"),
        "first turn present"
    );
    assert!(
        terminal.backend().drawn.contains("这是第 900 回合的问题"),
        "last turn present"
    );
    // 预算：全量实现（Grok commit pass 形态）。10s 硬上限防退化；1s 预算
    // 的实测值见 println（CI 抖动不作为断言）。
    assert!(
        switch + frame < std::time::Duration::from_secs(10),
        "replay path regressed: switch={switch:?} frame={frame:?}"
    );
}
