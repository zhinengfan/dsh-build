//! 鲸尾动画的 12 张 PNG 由作者使用 AI 工具生成导出，随仓库以 Apache-2.0 提供。
//!
//! 两条通道，按终端能力选择，绝不把降级说成精细：
//! - **kitty 图形协议**（Ghostty / kitty / WezTerm / foot / Orca 等已知支持
//!   家族）：把 12 帧一次发送（`a=t`，每块 ≤4096 base64），运行期只发
//!   placement / delete（每帧 ~50 字节）。图像只占上边框一行，高度等于一个
//!   字符格；列数按终端实际像素格长宽比与 96×96 原图比例计算，kitty 在两个
//!   维度都给出时做 letterbox 而不是拉伸，所以不会把原图压扁。`C=1` 保证
//!   放置不移动光标快照，调用方在之后恢复硬件光标。
//! - **字符降级**：一个字符行高的 2 列 braille（4×4 点阵，物理近正方形），
//!   窄字符集终端用静态 ASCII 一行；这是诚实的字符表示，不是线稿保真。
//!
//! 协议字节全部经调用方的 backend 写出（`BatchAppendBackend`），与帧同步
//! 输出同一帧；退出/切屏/空闲/模态覆盖时显式删除 placement 与本进程自己的
//! 12 份图像数据（只按自己的 id 精确删除），`cleanup_stdout()` 由
//! `restore_terminal` 兜底（含信号恢复路径）。能力探测只读环境变量，不做
//! 会污染输入流的 DSR/APC 查询；tmux/zellij 内不宣称图形支持（passthrough
//! 默认关），走字符通道。

use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use base64::Engine as _;
use ratatui::layout::Position;

use crate::terminal_env::TerminalEnv;

/// 动画帧数（资产原始 12 帧）。
pub(crate) const FRAME_COUNT: usize = 12;
/// 图像/字符尾巴占用的行数：只占 composer 上边框一行，不进入编辑区。
pub(crate) const TAIL_ROWS: u16 = 1;
/// 原图像素尺寸（12 帧均为 96×96 透明底 PNG）。
const PNG_WIDTH_PX: f64 = 96.0;
const PNG_HEIGHT_PX: f64 = 96.0;
/// 无法读到终端像素尺寸时的保守列数（常见 1:2 字符格，正方形原图 → 2 列）。
pub(crate) const DEFAULT_TAIL_COLS: u16 = 2;
/// 防御性上限：异常像素报告不应把标签推到边框另一端。
const MAX_TAIL_COLS: u16 = 8;
/// 动画速率 6.5 fps（用户资产的节奏；整数算法避免浮点漂移）。
const FRAMES_PER_1000_MS: u64 = 13; // 6.5 fps => 13 帧 / 2 秒
const MS_PER_FRAME_NUM: u64 = 2000;

/// Kitty 图形协议图像 id 前缀（DSH + 帧号）。总数固定 12，进程内独占；
/// 退出时按 id 精确删除，绝不使用 `d=A`（会删除其他应用的图像）。
const IMAGE_ID_BASE: u32 = 0x4453_4800; // "DSH\0"
const PLACEMENT_ID: u32 = 1;
const APC: &str = "\x1b_G";
const ST: &str = "\x1b\\";

/// 字符通道固定占一列：图片不可用或 Minimal 时用集中状态符号表的动态点，
/// 不再画字符鲸尾。一列宽度避免换帧时标签抖动；ASCII/无 Unicode 终端走
/// 同一张表的点回退，仍占一列。
pub(crate) const CHAR_TAIL_COLS: u16 = crate::status_symbols::RUNNING_WIDTH as u16;

const PNG_FRAMES: [&[u8]; FRAME_COUNT] = [
    include_bytes!("../assets/whale/frame_00.png"),
    include_bytes!("../assets/whale/frame_01.png"),
    include_bytes!("../assets/whale/frame_02.png"),
    include_bytes!("../assets/whale/frame_03.png"),
    include_bytes!("../assets/whale/frame_04.png"),
    include_bytes!("../assets/whale/frame_05.png"),
    include_bytes!("../assets/whale/frame_06.png"),
    include_bytes!("../assets/whale/frame_07.png"),
    include_bytes!("../assets/whale/frame_08.png"),
    include_bytes!("../assets/whale/frame_09.png"),
    include_bytes!("../assets/whale/frame_10.png"),
    include_bytes!("../assets/whale/frame_11.png"),
];

/// 本进程是否向前台终端发送过图形资产 —— 让 `restore_terminal`（正常退出、
/// panic Drop、SIGTERM/SIGHUP 恢复）知道退出前是否需要清理；从不在未发送时
/// 写任何序列。
static GRAPHICS_USED: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WhaleMode {
    /// Kitty 图形协议：精细线稿（只在已知支持家族启用）。
    Graphics,
    /// Unicode braille 字符降级（动画）。
    Cells,
    /// 窄字符集静态 ASCII 降级（不动画）。
    Ascii,
}

/// composer 渲染与图形通道路由共享的运行态。只保存终端副作用状态与动画
/// 时钟；业务状态（是否运行、耗时）由调用方从 TimelineModel 可靠数据传入。
pub(crate) struct WhaleTail {
    mode: WhaleMode,
    /// 启动时的 Unicode 能力；图形发送失败时用它决定回退到 braille 还是 ASCII。
    unicode: bool,
    /// 图形通道的列数：按终端实际字符格长宽比算出的等比宽度。只对
    /// Graphics 有效；字符通道恒为 [`DEFAULT_TAIL_COLS`]，由 [`Self::cols`]
    /// 按当前通道返回真实绘制列数（探测值不得影响字符布局）。
    graphics_cols: u16,
    /// 字符通道当前保留的列数。正常为 1（一个动态点）；图形写失败回退时
    /// 保留失败前图像实际占用的列数，使边框标签不左移、旧宽字符不残留。
    char_cols: u16,
    /// 是否可能已有本进程的 image data 到达终端。它比 `transmitted` 更保守：
    /// 发送中途失败或 fallback 后 `transmitted` 可能为 false，但终端里仍可能
    /// 留有数据，必须继续按自有 id 清理。
    image_data_may_exist: bool,
    transmitted: bool,
    /// Last placement: `(image_id, x, y, cols)`. The column count is part of
    /// the identity: a font/pixel change can move the same anchor to a new
    /// footprint, and the old cells must be repainted before the new one.
    placed: Option<(u32, u16, u16, u16)>,
    anchor: Option<(u16, u16)>,
    frame: Option<usize>,
    /// 阻塞态冻结动画时保留的帧索引。
    frozen_frame: Option<usize>,
    /// turn_started_at 缺失时的兜底动画起点（仅呈现时钟，不是业务状态）。
    run_started: Option<Instant>,
    /// 下一帧强制重新放置（Minimal 的 print-once 滚动/resize 会让旧的
    /// image placement 跟着屏幕内容上移；同一 cell 锚点不能作为“无需重画”
    /// 的证据）。`sync` 先删除旧 placement 再放新的。
    force_place: bool,
    /// 当前是否在 Fullscreen 的备用屏上。Minimal 主屏固定走字符通道
    /// （避免图片 marker 在
    /// scrollback/reflow 后残影）；只有备用屏启用精细图片。主屏也不写任何
    /// kitty 清理字节：备用屏的图像数据随离开备用屏一起被终端丢弃。
    on_alt_screen: bool,
}

impl WhaleTail {
    pub(crate) fn new() -> Self {
        let env = TerminalEnv::current();
        let mono = crate::theme::color_support() == crate::theme::ColorSupport::Mono;
        let mode = if env.kitty_graphics && !mono {
            WhaleMode::Graphics
        } else if env.unicode {
            WhaleMode::Cells
        } else {
            WhaleMode::Ascii
        };
        Self {
            mode,
            unicode: env.unicode,
            graphics_cols: if mode == WhaleMode::Graphics {
                probe_tail_cols(TAIL_ROWS)
            } else {
                DEFAULT_TAIL_COLS
            },
            char_cols: CHAR_TAIL_COLS,
            image_data_may_exist: false,
            transmitted: false,
            placed: None,
            anchor: None,
            frame: None,
            frozen_frame: None,
            run_started: None,
            force_place: false,
            // Until a renderer declares its screen we are on the primary one:
            // no image bytes may be written before that.
            on_alt_screen: false,
        }
    }

    /// 当前屏幕是否真的使用图形通道：终端支持图形且当前屏幕允许（只有
    /// Fullscreen 副屏允许）。
    pub(crate) fn graphics(&self) -> bool {
        self.mode == WhaleMode::Graphics && self.on_alt_screen
    }

    /// 按屏幕选择通道。`render_normal_frame` 传 `false`（主屏只用一行字符
    /// 尾巴），`render_fullscreen_frame` 在进入备用屏之后传 `true`。
    pub(crate) fn set_alt_screen(&mut self, on_alt: bool) {
        self.on_alt_screen = on_alt;
        if !on_alt {
            // Primary/Minimal has no image footprint to match.
            self.char_cols = CHAR_TAIL_COLS;
        }
    }

    /// 本帧尾巴实际绘制的列数。Graphics uses the probed pixel-aspect
    /// footprint; the character channel draws exactly one dynamic-dot column
    /// and must reserve exactly that, so a tall-cell probe can never push the
    /// label (or hide the pair on a narrow border) for cells that are not
    /// drawn.
    pub(crate) fn cols(&self) -> u16 {
        if self.graphics() {
            self.graphics_cols
        } else {
            self.char_cols
        }
    }

    /// 图形通道发生可观测的写入失败后，永久切到诚实的字符通道。
    /// 只由调用方在 `sync` 返回错误时调用；不消费输入、不探测终端、不假设
    /// 图像已经显示。保留 `GRAPHICS_USED`，让退出兜底仍可清理可能残留的图像。
    pub(crate) fn fallback_to_cells(&mut self) -> bool {
        if self.mode != WhaleMode::Graphics {
            return false;
        }
        self.mode = if self.unicode {
            WhaleMode::Cells
        } else {
            WhaleMode::Ascii
        };
        // The label on this screen was laid out at the failed image's footprint.
        // Keep that width for the dot so the title does not shift left into the
        // old wide glyphs (which the diff engine would leave as residue).
        self.char_cols = self.graphics_cols.max(CHAR_TAIL_COLS);
        self.graphics_cols = DEFAULT_TAIL_COLS;
        // Keep image_data_may_exist: the failed sync may have written some
        // bytes; teardown/cleanup must still use our ids to remove them.
        self.transmitted = false;
        self.placed = None;
        self.anchor = None;
        self.frame = None;
        self.force_place = false;
        true
    }

    /// Test seam: force a rendering channel instead of reading the ambient
    /// terminal. Integration tests must not depend on whether the machine
    /// running them is Ghostty/kitty or a pipe.
    pub(crate) fn set_mode_for_test(&mut self, mode: &str) {
        self.mode = match mode {
            "graphics" => WhaleMode::Graphics,
            "cells" | "unicode" => WhaleMode::Cells,
            "ascii" | "plain" => WhaleMode::Ascii,
            _ => return,
        };
        self.unicode = !matches!(self.mode, WhaleMode::Ascii);
        self.graphics_cols = DEFAULT_TAIL_COLS;
        self.char_cols = CHAR_TAIL_COLS;
        self.image_data_may_exist = false;
        self.transmitted = false;
        self.placed = None;
        self.anchor = None;
        self.frame = None;
        self.force_place = false;
    }

    /// Test seam: simulate what the pixel probe would have returned while a
    /// character channel is active. Layout tests use it to pin that Cells/Ascii
    /// reserve their REAL two drawn columns, not the graphics-only probe value.
    #[doc(hidden)]
    pub(crate) fn set_graphics_cols_for_test(&mut self, cols: u16) {
        self.graphics_cols = cols;
    }

    /// 当前帧的字符形态：彩色模式用集中状态符号表的动态点，NO_COLOR（Mono）
    /// 下切换为 Braille 帧（`⠋..⠏`，ASCII 终端回退为单列点）。
    pub(crate) fn cells(&self, frame: usize) -> [&'static str; 1] {
        self.cells_for(
            frame,
            crate::theme::color_support() == crate::theme::ColorSupport::Mono,
        )
    }

    pub(crate) fn cells_for(&self, frame: usize, mono: bool) -> [&'static str; 1] {
        if mono {
            [crate::status_symbols::braille_for(frame, self.unicode)]
        } else {
            [crate::status_symbols::running_for(self.unicode)]
        }
    }

    /// 本帧动画索引：以真实 turn 起点为主；没有 turn 起点（取消/重试
    /// 投影）时用首帧建立的呈现时钟兜底。`visible == false` 时清空兜底时钟。
    pub(crate) fn frame_index(
        &mut self,
        visible: bool,
        turn_start: Option<Instant>,
    ) -> Option<usize> {
        self.frame_index_with_pause(visible, false, turn_start)
    }

    /// 带阻塞暂停的动画索引：阻塞态（waiting / 审批 / 429 退避）冻结在当前帧，
    /// 不推进动画。
    pub(crate) fn frame_index_with_pause(
        &mut self,
        visible: bool,
        paused: bool,
        turn_start: Option<Instant>,
    ) -> Option<usize> {
        if !visible {
            self.run_started = None;
            self.frozen_frame = None;
            return None;
        }
        if paused {
            let frozen = self.frozen_frame.unwrap_or(0);
            self.frozen_frame = Some(frozen);
            return Some(frozen);
        }
        let start = match turn_start {
            Some(at) => at,
            None => *self.run_started.get_or_insert_with(Instant::now),
        };
        let ms = start.elapsed().as_millis() as u64;
        let idx = ((ms * FRAMES_PER_1000_MS / MS_PER_FRAME_NUM) as usize) % FRAME_COUNT;
        self.frozen_frame = Some(idx);
        Some(idx)
    }

    /// 帧开始：清空上一帧的锚点/帧号；已放置的图像保留到 `sync` 统一处理
    /// （同帧同帧号时零写入）。
    pub(crate) fn begin_frame(&mut self) {
        self.anchor = None;
        self.frame = None;
    }

    /// 屏幕滚动、resize 或底色主题变化时，即便锚点与帧号未变也删除并重放。
    pub(crate) fn force_next_placement(&mut self) {
        self.force_place = true;
    }

    /// 记录图形通道的锚点（图像左上角 cell；绝对屏幕坐标）。
    pub(crate) fn place_at(&mut self, x: u16, y: u16, frame: usize) {
        self.anchor = Some((x, y));
        self.frame = Some(frame);
    }

    /// 本帧图像锚点覆盖的 cell 区域（`(x, y, cols)`），即使 placement 尚未
    /// 成功写出。图形写失败时调用方用它补绘，避免终端已收到的 marker 在
    /// fallback 清空 `anchor` 之后再也无人清理。
    pub(crate) fn anchor_cells(&self) -> Option<(u16, u16, u16)> {
        self.anchor.map(|(x, y)| (x, y, self.graphics_cols))
    }

    /// Whether the next `sync` will write a placement (first show, animation
    /// frame change, forced replay or footprint change). The caller uses this
    /// to cut the border cells behind the image only when the placement will
    /// re-mark them; a steady frame must not rewrite cells, or Orca's cell
    /// markers would be erased while the image stays up.
    pub(crate) fn placement_pending(&self) -> bool {
        if !self.graphics() {
            return false;
        }
        let (Some((x, y)), Some(frame)) = (self.anchor, self.frame) else {
            return false;
        };
        self.force_place
            || !self.transmitted
            || self.placed != Some((IMAGE_ID_BASE + frame as u32, x, y, self.graphics_cols))
    }

    /// 上一帧图像覆盖、而本帧不再覆盖的 cell 区域（隐藏或换锚点）。
    /// kitty 图像位于 cell diff 之外：终端 cell 里可能留下指向该图像的
    /// marker（Orca 的 xterm image addon 即把 placement 写成 cell marker）。
    /// 删除图像数据后，marker 还在的终端会画出一块占位棋盘。调用方必须在
    /// `sync` 删除/移动图像之前，用本帧缓冲区把这块 cell 重新写回终端。
    /// 返回 `(x, y, cols)`，高度恒为 [`TAIL_ROWS`]。
    pub(crate) fn cells_to_repaint(&self) -> Option<(u16, u16, u16)> {
        let (_, old_x, old_y, old_cols) = self.placed?;
        if self.anchor == Some((old_x, old_y)) && self.graphics_cols == old_cols {
            return None;
        }
        Some((old_x, old_y, old_cols))
    }

    /// 帧后同步图形通道。调用方在 `term.draw` 之后、同步输出块内调用；
    /// `cursor` 是本帧应用光标位置（若有），放置后恢复，避免硬件光标被
    /// 挪到图像的 `C=1` 锚点。
    pub(crate) fn sync<W: Write>(
        &mut self,
        out: &mut W,
        cursor: Option<Position>,
    ) -> io::Result<()> {
        if !self.graphics() {
            return Ok(());
        }
        let Some((x, y)) = self.anchor else {
            return self.clear_all(out);
        };
        let Some(frame) = self.frame else {
            return self.clear_all(out);
        };
        if !self.transmitted {
            self.transmit_all(out)?;
            self.transmitted = true;
        }
        let image_id = IMAGE_ID_BASE + frame as u32;
        let forced = std::mem::take(&mut self.force_place);
        if !forced && self.placed == Some((image_id, x, y, self.graphics_cols)) {
            return Ok(());
        }
        self.clear_placement(out)?;
        write_move(out, x, y)?;
        // Both `c` and `r` are given so the footprint is exactly one text row.
        // kitty letterboxes when the area's aspect differs from the source
        // (the spec's rule), so the 96×96 line art is never stretched; `c` is
        // chosen from the terminal's real pixel cell ratio to avoid shrinking
        // it below the row height on unusually wide cells.
        write!(
            out,
            "{APC}a=p,i={image_id},p={PLACEMENT_ID},c={},r={TAIL_ROWS},C=1,z=1,q=2{ST}",
            self.graphics_cols
        )?;
        self.placed = Some((image_id, x, y, self.graphics_cols));
        if let Some(cursor) = cursor {
            write_move(out, cursor.x, cursor.y)?;
        }
        out.flush()
    }

    /// 删除当前 placement（换帧、强制重放时先清旧图）。
    fn clear_placement<W: Write>(&mut self, out: &mut W) -> io::Result<()> {
        let Some((image_id, _, _, _)) = self.placed.take() else {
            return Ok(());
        };
        // kitty: `d=p` means "delete placements intersecting cell x/y" and
        // therefore needs x/y; `d=i` + `p` deletes exactly this placement.
        // Lowercase `d=i` does not free the stored image data, which is what
        // we want for a frame change / forced re-placement.
        write!(out, "{APC}a=d,d=i,i={image_id},p={PLACEMENT_ID},q=2{ST}")?;
        out.flush()
    }

    /// 彻底隐藏：先删 placement，再删本进程自己的 12 份图像数据。只按自己的
    /// image id / placement id 精确删除，绝不用 `d=A` 之类会波及别家应用的
    /// 全局删除。删除命令带 `q=2`（静默失败）——我们拿不到终端确认，所以用
    /// placement + 数据双删除提高旧图残影的容错，并重置 `transmitted` 让下次
    /// 出现时重新发送；不把「已发送」当成「已消失」的证据。
    fn clear_all<W: Write>(&mut self, out: &mut W) -> io::Result<()> {
        if self.image_data_may_exist {
            // Two separate phases: lowercase `d=i` removes all placements of
            // our image ids while retaining data (this also catches any orphan
            // placement from an older bug), then uppercase `d=I` releases our
            // image data. Neither phase uses a global delete.
            self.placed = None;
            for index in 0..FRAME_COUNT {
                write!(
                    out,
                    "{APC}a=d,d=i,i={},q=2{ST}",
                    IMAGE_ID_BASE + index as u32
                )?;
            }
            for index in 0..FRAME_COUNT {
                write!(
                    out,
                    "{APC}a=d,d=I,i={},q=2{ST}",
                    IMAGE_ID_BASE + index as u32
                )?;
            }
            out.flush()?;
            self.image_data_may_exist = false;
        } else {
            self.clear_placement(out)?;
        }
        // The image is gone: no cell footprint remains to repair next frame.
        self.transmitted = false;
        // Keep GRAPHICS_USED set: the q=2 deletes are silent, so the exit
        // backstop retries the precise placement/data deletes instead of
        // assuming a hide request was honoured.
        Ok(())
    }

    /// 一次发送全部 12 帧（kitty `a=t, f=100, t=d`，4096 base64/块）。
    /// 在写第一块之前就登记 `image_data_may_exist` / `transmitted` /
    /// `GRAPHICS_USED`：如果中途写入失败，调用方的 fallback 清理会按全部
    /// 12 个自有 id 删除可能已经到达终端的部分数据，而不是因为“没发完”把
    /// 残片留给终端。
    fn transmit_all<W: Write>(&mut self, out: &mut W) -> io::Result<()> {
        self.image_data_may_exist = true;
        self.transmitted = true;
        GRAPHICS_USED.store(true, Ordering::SeqCst);
        for (index, png) in PNG_FRAMES.iter().enumerate() {
            transmit_png(out, IMAGE_ID_BASE + index as u32, png)?;
        }
        out.flush()
    }

    /// 退出/切屏前彻底清理：placement + 12 个图像数据。之后 `sync` 会重新
    /// 发送（切屏后 kitty 图像按 screen 存储，不复用旧数据）。
    pub(crate) fn teardown<W: Write>(&mut self, out: &mut W) -> io::Result<()> {
        if !self.on_alt_screen {
            // The primary screen never receives kitty bytes, including cleanup.
            // Whatever an earlier alternate-screen session left is discarded by
            // the terminal with that screen; drop the stale bookkeeping here so
            // the exit backstop cannot write deletes on the primary screen
            // either.
            self.placed = None;
            self.anchor = None;
            self.frame = None;
            self.transmitted = false;
            self.image_data_may_exist = false;
            self.force_place = false;
            GRAPHICS_USED.store(false, Ordering::SeqCst);
            return Ok(());
        }
        if self.mode != WhaleMode::Graphics && !self.image_data_may_exist {
            return Ok(());
        }
        self.clear_all(out)?;
        GRAPHICS_USED.store(false, Ordering::SeqCst);
        Ok(())
    }
}

/// `restore_terminal` 的退出兜底：只有本进程发送过图形资产才写删除序列。
/// 幂等（交换为 false），正常路径的 `teardown` 已清理时这里零写入。先按
/// 自有 image id 用小写 `d=i` 删除 placement，再用大写 `d=I` 释放数据；
/// 全部带 `q=2`，不假设终端一定回应或一定成功，也绝不使用会波及别家应用
/// 图像的单元格/全局删除。
pub(crate) fn cleanup_stdout() {
    if !GRAPHICS_USED.swap(false, Ordering::SeqCst) {
        return;
    }
    let mut out = io::stdout();
    let _ = write_cleanup(&mut out);
}

/// Exit backstop body, split out so tests can inspect its exact own-id
/// placement removal + data-release bytes without touching stdout.
fn write_cleanup<W: Write>(out: &mut W) -> io::Result<()> {
    for index in 0..FRAME_COUNT {
        let image_id = IMAGE_ID_BASE + index as u32;
        write!(out, "{APC}a=d,d=i,i={image_id},q=2{ST}")?;
        write!(out, "{APC}a=d,d=I,i={image_id},q=2{ST}")?;
    }
    out.flush()
}

fn write_move<W: Write>(out: &mut W, x: u16, y: u16) -> io::Result<()> {
    write!(out, "\x1b[{};{}H", y.saturating_add(1), x.saturating_add(1))
}

/// Columns that make the square PNG exactly `rows` text rows tall. Reads the
/// terminal's pixel size with TIOCGWINSZ (`crossterm::terminal::window_size`,
/// no escape query), divides by its cell count, and falls back to the common
/// 1:2 cell ratio when the terminal reports zero pixels. The image aspect is
/// applied explicitly so this stays correct if the asset ever changes shape.
fn probe_tail_cols(rows: u16) -> u16 {
    let Ok(size) = crossterm::terminal::window_size() else {
        return DEFAULT_TAIL_COLS;
    };
    if size.columns == 0 || size.rows == 0 || size.width == 0 || size.height == 0 {
        return DEFAULT_TAIL_COLS;
    }
    let cell_w = f64::from(size.width) / f64::from(size.columns);
    let cell_h = f64::from(size.height) / f64::from(size.rows);
    if cell_w <= 0.0 || cell_h <= 0.0 {
        return DEFAULT_TAIL_COLS;
    }
    tail_cols_for_cell_size(cell_w, cell_h, rows)
}

/// Pure geometry shared by the probe and its unit test: how many columns does
/// the square asset need to be `rows` cell-heights tall in a cell of
/// `cell_w` × `cell_h` pixels? Round to the nearest whole column; kitty still
/// letterboxes rather than stretches when the rounding is imperfect.
fn tail_cols_for_cell_size(cell_w: f64, cell_h: f64, rows: u16) -> u16 {
    if cell_w <= 0.0 || cell_h <= 0.0 {
        return DEFAULT_TAIL_COLS;
    }
    let aspect = PNG_WIDTH_PX / PNG_HEIGHT_PX;
    let cols = (f64::from(rows.max(1)) * cell_h / cell_w * aspect).round() as u16;
    cols.clamp(1, MAX_TAIL_COLS)
}

fn transmit_png<W: Write>(out: &mut W, image_id: u32, png: &[u8]) -> io::Result<()> {
    const CHUNK: usize = 4096;
    let encoded = base64::engine::general_purpose::STANDARD.encode(png);
    let mut rest = encoded.as_str();
    let mut first = true;
    loop {
        let split = rest.len().min(CHUNK);
        let (piece, tail) = rest.split_at(split);
        let more = u8::from(!tail.is_empty());
        if first {
            write!(
                out,
                "{APC}a=t,f=100,t=d,i={image_id},q=2,m={more};{piece}{ST}"
            )?;
            first = false;
        } else {
            write!(out, "{APC}m={more};{piece}{ST}")?;
        }
        if tail.is_empty() {
            break;
        }
        rest = tail;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn graphics_for_test() -> WhaleTail {
        WhaleTail {
            mode: WhaleMode::Graphics,
            unicode: true,
            graphics_cols: DEFAULT_TAIL_COLS,
            char_cols: CHAR_TAIL_COLS,
            image_data_may_exist: false,
            transmitted: false,
            placed: None,
            anchor: None,
            frame: None,
            frozen_frame: None,
            run_started: None,
            force_place: false,
            on_alt_screen: true,
        }
    }

    fn text(bytes: &[u8]) -> String {
        String::from_utf8_lossy(bytes).into_owned()
    }

    #[test]
    fn frame_index_advances_on_the_asset_cadence_and_resets_when_hidden() {
        let mut tail = graphics_for_test();
        assert_eq!(tail.frame_index(false, None), None);
        let start = Instant::now() - std::time::Duration::from_millis(1000);
        assert_eq!(tail.frame_index(true, Some(start)), Some(6));
        let start = Instant::now() - std::time::Duration::from_millis(2000);
        assert_eq!(tail.frame_index(true, Some(start)), Some(1));
        assert_eq!(tail.frame_index(false, None), None);
    }

    #[test]
    fn primary_screen_never_writes_image_bytes() {
        // Minimal keeps the capability (mode Graphics) but disables the image
        // channel: sync and teardown must emit nothing, even when an anchor
        // was recorded and even when the exit path asks for a teardown.
        let mut tail = graphics_for_test();
        tail.set_alt_screen(false);
        tail.begin_frame();
        tail.place_at(1, 2, 0);
        let mut placed = Vec::new();
        tail.sync(&mut placed, None).unwrap();
        assert!(placed.is_empty(), "primary-screen sync writes no bytes");

        tail.teardown(&mut placed).unwrap();
        assert!(placed.is_empty(), "primary-screen teardown writes no bytes");
        assert!(
            !tail.graphics(),
            "the primary screen reports the char channel"
        );
        assert_eq!(tail.cols(), CHAR_TAIL_COLS);
    }

    #[test]
    fn primary_screen_teardown_drops_stale_image_state_without_writing() {
        // Abnormal exit path: an earlier alternate-screen session left data
        // bookkeeping behind (its teardown failed) and the process now exits
        // from the primary screen. The terminal discarded that screen's
        // images, so the product must not emit the 12 delete pairs on the
        // primary screen - not even through the exit backstop.
        let mut tail = graphics_for_test();
        tail.set_alt_screen(false);
        tail.image_data_may_exist = true;
        tail.transmitted = true;
        GRAPHICS_USED.store(true, Ordering::SeqCst);
        let mut out = Vec::new();
        tail.teardown(&mut out).unwrap();
        assert!(
            out.is_empty(),
            "no kitty cleanup bytes on the primary screen: {:?}",
            text(&out)
        );
        assert!(!tail.image_data_may_exist);
        assert!(!tail.transmitted);
        assert!(
            !GRAPHICS_USED.load(Ordering::SeqCst),
            "the exit backstop must not retry the deletes on the primary screen"
        );
    }

    #[test]
    fn enabling_graphics_again_restores_the_image_channel() {
        let mut tail = graphics_for_test();
        tail.set_alt_screen(false);
        assert!(!tail.graphics());
        tail.set_alt_screen(true);
        assert!(tail.graphics());
        let mut out = Vec::new();
        tail.begin_frame();
        tail.place_at(1, 2, 0);
        tail.sync(&mut out, None).unwrap();
        assert!(
            !out.is_empty(),
            "the alternate screen transmits/places the image again"
        );
    }

    #[test]
    fn graphics_transmit_once_then_place_delete_and_teardown() {
        let mut tail = graphics_for_test();
        tail.begin_frame();
        tail.place_at(5, 10, 0);
        let mut first = Vec::new();
        tail.sync(&mut first, Some(Position::new(3, 12))).unwrap();
        let first = text(&first);
        assert_eq!(
            first.matches("a=t,f=100,t=d,i=").count(),
            FRAME_COUNT,
            "all 12 frames are transmitted once"
        );
        assert!(first.contains("\x1b[11;6H"), "placement anchors at (5,10)");
        assert!(first.contains("a=p,"), "placement is emitted");
        assert!(
            first.contains("c=2,r=1"),
            "one text-row footprint, proportional width"
        );
        assert!(
            first.ends_with("\x1b[13;4H"),
            "caret is restored: {first:?}"
        );

        // Same anchor + same frame = no terminal writes at all.
        tail.begin_frame();
        tail.place_at(5, 10, 0);
        let mut same = Vec::new();
        tail.sync(&mut same, Some(Position::new(3, 12))).unwrap();
        assert!(same.is_empty(), "unchanged frame is zero-write");

        // Screen scroll/resize: the same anchor is re-placed explicitly.
        tail.force_next_placement();
        let mut forced = Vec::new();
        tail.sync(&mut forced, None).unwrap();
        let forced = text(&forced);
        assert!(
            forced.contains("a=d,d=i,i=")
                && forced.contains("p=1")
                && forced.contains("a=p,")
                && !forced.contains("d=p"),
            "forced re-placement deletes the placement by (image, placement): {forced:?}"
        );

        // New animation frame: delete the old placement then place the next.
        tail.begin_frame();
        tail.place_at(5, 10, 1);
        let mut next = Vec::new();
        tail.sync(&mut next, None).unwrap();
        let next = text(&next);
        assert!(
            next.contains("a=d,d=i,i=")
                && next.contains("p=1")
                && next.contains("a=p,")
                && !next.contains("d=p"),
            "frame change deletes the old placement, not a cell: {next:?}"
        );

        // Idle/hidden: placement AND our 12 image data are deleted, so a stale
        // image cannot survive a status-config flip / resize / modal close.
        tail.begin_frame();
        let mut idle = Vec::new();
        tail.sync(&mut idle, None).unwrap();
        let idle = text(&idle);
        assert_eq!(
            idle.matches("a=d,d=i,i=").count(),
            FRAME_COUNT,
            "lowercase d=i removes all our image placements: {idle:?}"
        );
        assert_eq!(
            idle.matches("a=d,d=I,i=").count(),
            FRAME_COUNT,
            "uppercase d=I releases our 12 stored image data blobs: {idle:?}"
        );
        assert!(
            !idle.contains("d=p") && !idle.contains("d=A") && !idle.contains("d=a"),
            "no cell/global delete that could hit another app: {idle:?}"
        );

        // The next visible frame re-transmits the frames after the hard clear.
        tail.begin_frame();
        tail.place_at(5, 10, 2);
        let mut again = Vec::new();
        tail.sync(&mut again, Some(Position::new(3, 12))).unwrap();
        let again = text(&again);
        assert_eq!(
            again.matches("a=t,f=100,t=d,i=").count(),
            FRAME_COUNT,
            "reappearing pair re-sends the frames once: {again:?}"
        );
        assert!(again.contains("a=p,"), "placement is restored: {again:?}");

        // Teardown deletes the placement and the 12 stored images.
        let mut goodbye = Vec::new();
        tail.teardown(&mut goodbye).unwrap();
        let goodbye = text(&goodbye);
        assert_eq!(
            goodbye.matches("a=d,d=i,i=").count(),
            FRAME_COUNT,
            "teardown removes all our image placements: {goodbye:?}"
        );
        assert_eq!(
            goodbye.matches("a=d,d=I,i=").count(),
            FRAME_COUNT,
            "teardown releases our image data: {goodbye:?}"
        );
        assert!(!goodbye.contains("d=p") && !goodbye.contains("d=A"));
    }

    #[test]
    fn character_fallback_is_one_dynamic_dot_column() {
        let tail = WhaleTail {
            mode: WhaleMode::Cells,
            unicode: true,
            graphics_cols: DEFAULT_TAIL_COLS,
            char_cols: CHAR_TAIL_COLS,
            image_data_may_exist: false,
            transmitted: false,
            placed: None,
            anchor: None,
            frame: None,
            frozen_frame: None,
            run_started: None,
            force_place: false,
            on_alt_screen: true,
        };
        for frame in 0..FRAME_COUNT {
            let rows = tail.cells_for(frame, false);
            assert_eq!(rows.len(), 1, "character fallback is one text row");
            for row in rows {
                assert_eq!(row.chars().count(), 1, "frame {frame}: {row:?}");
            }
        }
        assert_eq!(tail.cols(), CHAR_TAIL_COLS);
    }

    #[test]
    fn mono_mode_uses_braille_frames_and_pause_freezes_animation() {
        let mut tail = WhaleTail {
            mode: WhaleMode::Cells,
            unicode: true,
            graphics_cols: DEFAULT_TAIL_COLS,
            char_cols: CHAR_TAIL_COLS,
            image_data_may_exist: false,
            transmitted: false,
            placed: None,
            anchor: None,
            frame: None,
            frozen_frame: None,
            run_started: None,
            force_place: false,
            on_alt_screen: true,
        };
        for frame in 0..FRAME_COUNT {
            let rows = tail.cells_for(frame, true);
            assert_eq!(rows.len(), 1);
            let ch = rows[0].chars().next().unwrap();
            assert!(
                ('\u{2800}'..='\u{28ff}').contains(&ch),
                "NO_COLOR mono mode uses braille frames: {rows:?}"
            );
            assert_eq!(rows[0].chars().count(), 1);
        }
        let start = Instant::now() - std::time::Duration::from_millis(1000);
        let active = tail.frame_index_with_pause(true, false, Some(start));
        assert_eq!(active, Some(6));
        let paused = tail.frame_index_with_pause(true, true, Some(start));
        assert_eq!(paused, Some(6), "blocked state freezes animation frame");
    }

    #[test]
    fn ascii_fallback_is_a_one_column_ascii_dot() {
        let tail = WhaleTail {
            mode: WhaleMode::Ascii,
            unicode: false,
            graphics_cols: DEFAULT_TAIL_COLS,
            char_cols: CHAR_TAIL_COLS,
            image_data_may_exist: false,
            transmitted: false,
            placed: None,
            anchor: None,
            frame: None,
            frozen_frame: None,
            run_started: None,
            force_place: false,
            on_alt_screen: true,
        };
        for frame in 0..FRAME_COUNT {
            let rows = tail.cells(frame);
            assert_eq!(rows.len(), 1);
            for row in rows {
                assert_eq!(row.chars().count(), 1);
                assert!(row.chars().all(|c| c.is_ascii()), "{row:?}");
            }
        }
    }

    #[test]
    fn proportional_footprint_tracks_the_terminal_cell_aspect() {
        // Typical terminal cells are roughly twice as tall as wide.
        assert_eq!(tail_cols_for_cell_size(8.0, 16.0, 1), 2);
        // Taller cells need another column, otherwise the square image would
        // be pillarboxed below the row height.
        assert_eq!(tail_cols_for_cell_size(8.0, 20.0, 1), 3);
        assert_eq!(tail_cols_for_cell_size(10.0, 20.0, 1), 2);
        assert_eq!(tail_cols_for_cell_size(10.0, 30.0, 1), 3);
        // Degenerate pixel reports fall back to the conservative default.
        assert_eq!(tail_cols_for_cell_size(0.0, 16.0, 1), DEFAULT_TAIL_COLS);
    }

    struct FailingWriter;
    impl Write for FailingWriter {
        fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
            Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "image write failed",
            ))
        }
        fn flush(&mut self) -> io::Result<()> {
            Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "image flush failed",
            ))
        }
    }

    #[test]
    fn observable_image_write_failure_falls_back_to_cells_without_retry() {
        let mut tail = graphics_for_test();
        tail.begin_frame();
        tail.place_at(1, 0, 0);
        assert!(tail.sync(&mut FailingWriter, None).is_err());

        assert!(tail.fallback_to_cells());
        assert!(!tail.graphics());
        // The fallback keeps the failed image's two-column footprint so the
        // border label does not shift left into the old wide glyphs.
        assert_eq!(tail.cols(), 2);
        assert_eq!(tail.cells(0)[0].chars().count(), 1);

        // Once degraded, later frames must not attempt image writes again.
        tail.begin_frame();
        let mut after = Vec::new();
        tail.sync(&mut after, None).unwrap();
        assert!(
            after.is_empty(),
            "character fallback writes no APC image bytes"
        );
        assert!(
            !tail.fallback_to_cells(),
            "fallback is one-way and idempotent"
        );
    }

    #[test]
    fn cleanup_stdout_bytes_remove_placements_and_release_own_data() {
        let mut bytes = Vec::new();
        write_cleanup(&mut bytes).unwrap();
        let bytes = text(&bytes);
        assert_eq!(bytes.matches("a=d,d=i,i=").count(), FRAME_COUNT);
        assert_eq!(bytes.matches("a=d,d=I,i=").count(), FRAME_COUNT);
        assert!(
            !bytes.contains("d=p") && !bytes.contains("d=A") && !bytes.contains("d=a"),
            "exit cleanup uses neither cell/global delete: {bytes:?}"
        );
        for index in 0..FRAME_COUNT {
            assert!(
                bytes.contains(&format!("i={}", IMAGE_ID_BASE + index as u32)),
                "own image id {} is covered",
                IMAGE_ID_BASE + index as u32
            );
        }
    }

    #[test]
    fn failed_transmit_marks_partial_data_for_exact_cleanup() {
        let mut tail = graphics_for_test();
        tail.begin_frame();
        tail.place_at(1, 0, 0);
        assert!(tail.sync(&mut FailingWriter, None).is_err());

        // transmit_all marked the attempt before writing, so a partial send is
        // cleaned by our 12 precise ids instead of being orphaned.
        let mut cleanup = Vec::new();
        tail.teardown(&mut cleanup).unwrap();
        let cleanup = text(&cleanup);
        assert_eq!(
            cleanup.matches("a=d,d=i,i=").count(),
            FRAME_COUNT,
            "partial placements are removed by own id: {cleanup:?}"
        );
        assert_eq!(
            cleanup.matches("a=d,d=I,i=").count(),
            FRAME_COUNT,
            "partial stored data is released by uppercase d=I: {cleanup:?}"
        );
        assert!(
            !cleanup.contains("d=A") && !cleanup.contains("d=a"),
            "no global deletion: {cleanup:?}"
        );
    }

    #[test]
    fn fallback_keeps_cleanup_obligation_until_teardown() {
        let mut tail = graphics_for_test();
        tail.begin_frame();
        tail.place_at(1, 0, 0);
        assert!(tail.sync(&mut FailingWriter, None).is_err());
        assert!(tail.fallback_to_cells());

        // `transmitted` is reset for no-retry, but partial data may still be
        // in the terminal; teardown must still release our own ids.
        let mut cleanup = Vec::new();
        tail.teardown(&mut cleanup).unwrap();
        let cleanup = text(&cleanup);
        assert_eq!(cleanup.matches("a=d,d=i,i=").count(), FRAME_COUNT);
        assert_eq!(cleanup.matches("a=d,d=I,i=").count(), FRAME_COUNT);
        assert!(!cleanup.contains("d=p") && !cleanup.contains("d=A"));
    }

    #[test]
    fn write_failure_falls_back_to_ascii_when_unicode_is_unavailable() {
        let mut tail = WhaleTail {
            mode: WhaleMode::Graphics,
            unicode: false,
            graphics_cols: DEFAULT_TAIL_COLS,
            char_cols: CHAR_TAIL_COLS,
            image_data_may_exist: false,
            transmitted: false,
            placed: None,
            anchor: None,
            frame: None,
            run_started: None,
            force_place: false,
            on_alt_screen: true,
            frozen_frame: None,
        };
        tail.begin_frame();
        tail.place_at(1, 0, 0);
        assert!(tail.sync(&mut FailingWriter, None).is_err());
        assert!(tail.fallback_to_cells());
        assert!(tail.cells(0)[0].is_ascii());
    }
}
