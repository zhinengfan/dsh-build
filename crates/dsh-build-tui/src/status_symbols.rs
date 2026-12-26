//! 状态视觉的唯一符号表与动画时钟。
//!
//! 真实执行中的活动（命令、子代理、
//! 正在运行的会话）使用 Grok 的动态点；等待用户、排队、Todo 进度与执行结果
//! 使用静态符号；折叠/焦点/当前位置仍是操作标记，不拿来冒充运行状态。
//!
//! 本模块只拥有「字符 + 回退 + 动画相位」，不拥有任何业务状态。调用方必须
//! 先拿到宿主给出的真实状态（`running`/`waiting`/`completed`/…），再选择
//! 对应符号；本模块不会猜测某个界面「应该」在运行。
//!
//! 固定宽度：每个符号（含 ASCII 回退）都恰好占一列。动态点四帧宽度一致，
//! 标签不会因换帧抖动。多帧共享同一个逐帧相位：一次渲染内所有运行点同步
//! 变化，而不是各自调用 `Instant::now()` 产生错相。

use std::cell::Cell;
use std::sync::OnceLock;
use std::time::Instant;

use crate::terminal_env::TerminalEnv;
use crate::theme::Glyph;

/// 动态点的四个字符（Grok `dot_spinner_frames` 的首四帧）。
const RUNNING_UNICODE: [&str; 4] = ["\u{22c5}", ":", "\u{2e2c}", "\u{2059}"];
/// `NO_COLOR` 单色降级下的 Braille 动画帧（与设计稿 `brailleFrames` 一致）。
pub(crate) const BRAILLE_FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
/// 无 Unicode 字符集/旧终端回退：仍是一列，仍按同一节奏切换，绝不留空。
const RUNNING_ASCII: [&str; 4] = [".", ":", ".", ":"];

/// `NO_COLOR` 下的 Braille 帧（ASCII 终端回退为单列点）。
pub(crate) fn braille_for(frame: usize, use_unicode: bool) -> &'static str {
    if use_unicode {
        BRAILLE_FRAMES[frame % BRAILLE_FRAMES.len()]
    } else {
        RUNNING_ASCII[frame % RUNNING_ASCII.len()]
    }
}

/// 常规成功工具静默圆点 `•`。
pub(crate) const SILENT_DOT: Glyph = Glyph {
    unicode: "\u{2022}",
    ascii: "*",
};
/// 异步/后台通知左轨对齐符 `↳`。
pub(crate) const ARROW_REPLY: Glyph = Glyph {
    unicode: "\u{21b3}",
    ascii: ">",
};

/// 动态点一帧的驻留时间。Grok 动画 tick 约 33ms、每帧 4 tick ≈ 132ms；
/// 与 `FRAME_INTERVAL` 同一数量级，但符号节奏由本模块唯一决定。
pub(crate) const RUNNING_FRAME_MS: u128 = 132;

/// Todo 待办（Grok 静态 `□`）。
pub(crate) const PENDING: Glyph = Glyph {
    unicode: "\u{25a1}",
    ascii: "[",
};
/// Todo 进行中（Grok 静态 `▶`；不是进程运行中）。
pub(crate) const IN_PROGRESS: Glyph = Glyph {
    unicode: "\u{25b6}",
    ascii: ">",
};
/// 完成（Grok `check_mark`）。
pub(crate) const COMPLETED: Glyph = Glyph {
    unicode: "\u{2713}",
    ascii: "+",
};
/// 失败（Grok `ballot_x`）。
pub(crate) const FAILED: Glyph = Glyph {
    unicode: "\u{2717}",
    ascii: "x",
};
/// 取消：与失败分开，绝不把取消画成失败。
pub(crate) const CANCELLED: Glyph = Glyph {
    unicode: "\u{2298}",
    ascii: "-",
};
/// 暂停/阻断：静态双竖线，和取消、失败都可区分。
pub(crate) const PAUSED: Glyph = Glyph {
    unicode: "\u{2016}",
    ascii: "=",
};
/// 等待用户处理（提问/审批/会话 waiting）：静态 `?`，不转圈。
pub(crate) const WAITING: Glyph = Glyph {
    unicode: "?",
    ascii: "?",
};
/// 已排队但尚未执行：静态空心三角 + 文字，不使用动态点。
pub(crate) const QUEUED: Glyph = Glyph {
    unicode: "\u{25b7}",
    ascii: ">",
};
/// 停止中：真实状态已受理但尚未落定，静态省略号，不提前宣称完成。
pub(crate) const STOPPING: Glyph = Glyph {
    unicode: "\u{2026}",
    ascii: ".",
};
/// 重试等待：静态循环箭头，不借用动态点暗示正在执行。
pub(crate) const RETRYING: Glyph = Glyph {
    unicode: "\u{21bb}",
    ascii: "~",
};
/// 需要留意的结果（非失败）：静态 `!`，不再使用 emoji 警示。
pub(crate) const WARNING: Glyph = Glyph {
    unicode: "!",
    ascii: "!",
};
/// 未知/中性占位：只用于真实状态缺失的降级，不冒充结果。
pub(crate) const UNKNOWN: Glyph = Glyph {
    unicode: "\u{00b7}",
    ascii: ".",
};

fn unicode() -> bool {
    TerminalEnv::current().unicode
}

/// 当前终端字符集下该符号的实际形态。
pub(crate) fn glyph(symbol: Glyph) -> &'static str {
    symbol.for_unicode(unicode())
}

/// 动态点当前帧。`FRAME` 由 [`begin_frame`] 在每次渲染开始时统一推进；
/// 直接调用（测试/嵌入式）时用进程时钟兜底。
pub(crate) fn running() -> &'static str {
    running_for(unicode())
}

/// 按显式字符集能力取动态点（whale 字符通道按自己保存的启动探测结果绘制，
/// 与终端环境探测保持同一个字符集决定）。
pub(crate) fn running_for(use_unicode: bool) -> &'static str {
    let frame = current_frame();
    if use_unicode {
        RUNNING_UNICODE[frame]
    } else {
        RUNNING_ASCII[frame]
    }
}

/// 动态点占用的显示列数（恒为 1，含 ASCII 回退）。
pub(crate) const RUNNING_WIDTH: usize = 1;

/// 一个 shell 执行状态（宿主 `ShellBlock.state`）对应的状态符号。运行中
/// 返回动态点；其余返回静态结果/排队符号；未知状态不猜，返回中性点。
pub(crate) fn shell_state(state: &str) -> &'static str {
    match state {
        "queued" => glyph(QUEUED),
        "running" => running(),
        "success" => glyph(COMPLETED),
        "error" => glyph(FAILED),
        "denied" => glyph(WARNING),
        "cancelled" | "dropped" => glyph(CANCELLED),
        _ => glyph(UNKNOWN),
    }
}

/// 动态点帧数（测试与相位断言共用）。
pub(crate) const RUNNING_FRAME_COUNT: usize = RUNNING_UNICODE.len();

#[derive(Clone, Copy)]
enum Frame {
    Clock,
    Snapshot(usize),
    Pinned(usize),
}

thread_local! {
    static FRAME: Cell<Frame> = const { Cell::new(Frame::Clock) };
    #[cfg(test)]
    static ELAPSED_MS_FOR_TESTS: Cell<Option<u128>> = const { Cell::new(None) };
}

fn current_frame() -> usize {
    match FRAME.get() {
        Frame::Clock => clock_frame(),
        Frame::Snapshot(phase) | Frame::Pinned(phase) => phase,
    }
}

fn clock_frame() -> usize {
    static START: OnceLock<Instant> = OnceLock::new();
    let elapsed_ms = START.get_or_init(Instant::now).elapsed().as_millis();
    #[cfg(test)]
    let elapsed_ms = ELAPSED_MS_FOR_TESTS.get().unwrap_or(elapsed_ms);
    ((elapsed_ms / RUNNING_FRAME_MS) as usize) % RUNNING_FRAME_COUNT
}

/// 渲染入口调用：为本帧确定一个统一相位。所有随后绘制的动态点共享它，
/// 不会因为跨过 132ms 边界而在同一屏里出现两种帧。
pub(crate) fn begin_frame() {
    if !matches!(FRAME.get(), Frame::Pinned(_)) {
        FRAME.set(Frame::Snapshot(clock_frame()));
    }
}

/// 测试接缝：固定当前线程的动态点相位，让帧断言确定（不依赖执行速度）。
#[doc(hidden)]
pub fn set_frame_for_tests(frame: usize) {
    FRAME.set(Frame::Pinned(frame % RUNNING_FRAME_COUNT));
}

/// 测试接缝：恢复由真实时钟推进。
#[cfg(test)]
pub(crate) fn clear_frame_for_tests() {
    FRAME.set(Frame::Clock);
}

#[cfg(test)]
mod tests {
    use super::*;
    use unicode_width::UnicodeWidthStr;

    #[test]
    fn running_frames_are_one_column_in_both_character_sets() {
        for frame in RUNNING_UNICODE {
            assert_eq!(UnicodeWidthStr::width(frame), RUNNING_WIDTH, "{frame:?}");
        }
        for frame in RUNNING_ASCII {
            assert_eq!(UnicodeWidthStr::width(frame), RUNNING_WIDTH, "{frame:?}");
            assert!(frame.is_ascii(), "ASCII fallback must be ASCII: {frame:?}");
        }
    }

    #[test]
    fn static_status_glyphs_are_one_column_in_both_character_sets() {
        for symbol in [
            PENDING,
            IN_PROGRESS,
            COMPLETED,
            FAILED,
            CANCELLED,
            PAUSED,
            WAITING,
            QUEUED,
            STOPPING,
            RETRYING,
            WARNING,
            UNKNOWN,
        ] {
            assert_eq!(
                UnicodeWidthStr::width(symbol.unicode),
                1,
                "unicode {:?}",
                symbol.unicode
            );
            assert_eq!(
                UnicodeWidthStr::width(symbol.ascii),
                1,
                "ascii {:?}",
                symbol.ascii
            );
        }
    }

    #[test]
    fn a_render_frame_uses_one_phase_for_every_dot() {
        for phase in 0..RUNNING_FRAME_COUNT {
            set_frame_for_tests(phase);
            begin_frame();
            assert_eq!(current_frame(), phase);
            let first = running();
            let second = running();
            assert_eq!(first, second, "all dots in one render share a phase");
        }
        clear_frame_for_tests();
    }

    #[test]
    fn begin_frame_preserves_a_pin_until_cleared() {
        set_frame_for_tests(0);
        begin_frame();
        ELAPSED_MS_FOR_TESTS.set(Some(RUNNING_FRAME_MS));
        begin_frame();
        assert_eq!(running_for(true), "⋅");

        clear_frame_for_tests();
        begin_frame();
        assert_eq!(running_for(true), ":");
        ELAPSED_MS_FOR_TESTS.set(Some(2 * RUNNING_FRAME_MS));
        assert_eq!(running_for(true), ":");
        begin_frame();
        assert_eq!(running_for(true), "⸬");
        ELAPSED_MS_FOR_TESTS.set(None);
        clear_frame_for_tests();
    }

    #[test]
    fn phases_advance_at_the_grok_dot_cadence() {
        assert_eq!(RUNNING_FRAME_MS, 132);
        assert_eq!(RUNNING_FRAME_COUNT, 4);
    }
}
