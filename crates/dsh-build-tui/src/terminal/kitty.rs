//! Kitty keyboard protocol ownership and terminal teardown.
//!
//! This file is an application-level companion to the provenance-pinned
//! first-party terminal implementation. It is intentionally included from
//! `tui.rs` with `#[path]` so the existing files in `terminal/` remain byte-for-byte
//! unchanged.

use std::cell::RefCell;
use std::io::{self, Write};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};

use crossterm::cursor;
use crossterm::event::{
    DisableMouseCapture, KeyboardEnhancementFlags, PopKeyboardEnhancementFlags,
    PushKeyboardEnhancementFlags,
};
use crossterm::execute;
use crossterm::terminal::{LeaveAlternateScreen, disable_raw_mode};

/// Restores the terminal on every exit path (Drop runs on panic too).
pub(crate) struct TerminalGuard;

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        restore_terminal();
    }
}

/// Kitty 键盘协议握手记录（Ghostty 实测）：不 push 时
/// 连 Ghostty 这类 KKP 终端也退回经典编码——`Ctrl+M`≡Enter、`Shift+Enter` 折叠。
/// 旗标 = grok 基础集 `DISAMBIGUATE_ESCAPE_CODES | REPORT_EVENT_TYPES`
/// （`negotiated_kitty_flags`）。代价是 release 事件开始到达，入口处
/// 统一按 kind 过滤（见事件循环）。grok 的第三位
/// `REPORT_ALL_KEYS_AS_ESCAPE_CODES` 仅其 `/gboom` 游戏追加，本 crate 无
/// 消费方，刻意不推。pop 按原子记录取值，防并发 teardown 重复。
/// Kitty 协议旗标按 screen 独立持有——Ghostty `Screen.zig:68` 的
/// `kitty_keyboard: KeyFlagStack` 是 per-Screen 字段，主/副屏各自一栈、
/// 切屏不继承。因此 push/pop 必须绑定
/// screen 生命周期：进入某 screen 后 push、离开前 pop、teardown 只清实际
/// push 过的 screen；位图记录「哪个 screen 被本进程 push 过」，杜绝：
/// ① 在主屏 push、副屏用键（shift+enter 零事件根因）；② teardown 时
/// pop 副屏却把主屏态漏给 shell（退出乱码根因）；③ 同 TTY 双流重复 pop
/// （kitty pop 是栈操作，非幂等开关）。
pub const KITTY_SCREEN_PRIMARY: u8 = 1;
pub const KITTY_SCREEN_ALT: u8 = 2;
static KITTY_PUSHED_SCREENS: AtomicU8 = AtomicU8::new(0);

/// KKP 序列出口可注入。生产路径（未安装 capture）字节
/// 不变：序列仍写 `io::stdout()`，位图仍用进程级 `KITTY_PUSHED_SCREENS`。
/// 测试经 [`kitty_capture_install`] 注册 thread-local capture——共享
/// [`KittyCaptureSink`]（测试的 recording backend 同写这一个 sink，push/pop
/// 序列与 alternate-screen 进出的交错才在同一条字节流里可断言）+ 测试局部位
/// 图（从 0 起，不受进程级位图的跨测试污染）。thread-local 保证同进程并行
/// 测试互不串扰；`96654d7` 终版根因修复的 push/pop 配次由此获得自动化覆盖。
pub type KittyCaptureSink = Arc<Mutex<Vec<u8>>>;

struct KittyCapture {
    sink: KittyCaptureSink,
    pushed_screens: u8,
}

thread_local! {
    static KITTY_CAPTURE: RefCell<Option<KittyCapture>> = const { RefCell::new(None) };
}

/// Test-only安装 thread-local kitty capture。生产代码
/// 永不调用；capture 从空位图开始，与进程级 `KITTY_PUSHED_SCREENS` 无关。
pub fn kitty_capture_install(sink: KittyCaptureSink) {
    KITTY_CAPTURE.with(|cap| {
        *cap.borrow_mut() = Some(KittyCapture {
            sink,
            pushed_screens: 0,
        });
    });
}

/// Test-only读 capture 局部位图（未安装时返回 0）。
pub fn kitty_capture_pushed_screens() -> u8 {
    KITTY_CAPTURE.with(|cap| cap.borrow().as_ref().map_or(0, |c| c.pushed_screens))
}

/// Test-only摘除 capture，回到生产 stdout 路径。
pub fn kitty_capture_remove() {
    KITTY_CAPTURE.with(|cap| {
        *cap.borrow_mut() = None;
    });
}

/// 统一写出口：capture 模式写测试 sink，生产写 stdout。命令构造两侧完全
/// 相同，保证生产字节序列不变。
fn kitty_emit(write: impl FnOnce(&mut KittyWriter<'_>) -> io::Result<()>) {
    KITTY_CAPTURE.with(|cap| {
        if let Some(capture) = cap.borrow_mut().as_mut() {
            let guard = capture.sink.lock().expect("kitty capture sink poisoned");
            let _ = write(&mut KittyWriter::Capture(guard));
        } else {
            let _ = write(&mut KittyWriter::Stdout(io::stdout()));
        }
    });
}

/// [`kitty_emit`] 的写目标：包装 `Stdout` 或 capture 缓冲，二者都实现
/// `io::Write`，crossterm 命令（`execute!`）对它们逐字节同构。
enum KittyWriter<'a> {
    Stdout(io::Stdout),
    Capture(std::sync::MutexGuard<'a, Vec<u8>>),
}

impl Write for KittyWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            KittyWriter::Stdout(out) => out.write(buf),
            KittyWriter::Capture(buf_vec) => buf_vec.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            KittyWriter::Stdout(out) => out.flush(),
            KittyWriter::Capture(_) => Ok(()),
        }
    }
}

/// 位图 fetch_or（capture 模式操作测试局部位图，生产操作进程级原子量），
/// 返回旧值——与原 `fetch_or` 语义一致。
pub(crate) fn kitty_bitmap_fetch_or(screen: u8) -> u8 {
    KITTY_CAPTURE.with(|cap| {
        if let Some(capture) = cap.borrow_mut().as_mut() {
            let prev = capture.pushed_screens;
            capture.pushed_screens |= screen;
            prev
        } else {
            KITTY_PUSHED_SCREENS.fetch_or(screen, Ordering::SeqCst)
        }
    })
}

/// 位图 fetch_and(!screen)，返回旧值。
pub(crate) fn kitty_bitmap_fetch_and(screen: u8) -> u8 {
    KITTY_CAPTURE.with(|cap| {
        if let Some(capture) = cap.borrow_mut().as_mut() {
            let prev = capture.pushed_screens;
            capture.pushed_screens &= !screen;
            prev
        } else {
            KITTY_PUSHED_SCREENS.fetch_and(!screen, Ordering::SeqCst)
        }
    })
}

/// 位图读（teardown 判「哪个 screen 被本进程 push 过」）。
pub(crate) fn kitty_bitmap_load(screen: u8) -> bool {
    KITTY_CAPTURE.with(|cap| {
        if let Some(capture) = cap.borrow().as_ref() {
            capture.pushed_screens & screen != 0
        } else {
            KITTY_PUSHED_SCREENS.load(Ordering::SeqCst) & screen != 0
        }
    })
}

pub(crate) fn kitty_push_screen(screen: u8) {
    if kitty_bitmap_fetch_or(screen) & screen != 0 {
        return;
    }
    let flags = KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
        | KeyboardEnhancementFlags::REPORT_EVENT_TYPES;
    kitty_emit(|out| execute!(out, PushKeyboardEnhancementFlags(flags)));
}

pub(crate) fn kitty_pop_screen(screen: u8) {
    if kitty_bitmap_fetch_and(screen) & screen == 0 {
        return;
    }
    kitty_emit(|out| execute!(out, PopKeyboardEnhancementFlags));
}

/// Test-only启动 KKP 握手 = 防御性 pop 一次 + 主屏 push。
/// SIGKILL/SIGTERM 终止的上一个会话来不及 teardown，Ghostty 的 per-screen
/// flag 栈里残留 ≥1 层；只 push 不 pop 时新会话叠在残留上、teardown 只弹掉
/// 自己那层——「退出后 shell CSI-u 乱码」从此永久化。一次 pop
/// 在空栈上是无害 no-op，成本可忽略。bf3e03e 以「Pop→Push 在 Ghostty 降级
/// 协商」为由移除了它；该归因已被 v0.11.1 item 6 正式作废留痕，
/// 依据作废的归因做的移除一并回滚。信号处理器（SIGTERM/SIGHUP 主动清理）
/// 仍不在本 crate 范围。
pub fn kitty_primary_handshake() {
    kitty_emit(|out| execute!(out, PopKeyboardEnhancementFlags));
    kitty_push_screen(KITTY_SCREEN_PRIMARY);
}

/// Disable raw mode, leave alternate screen (defensive no-op for the
/// inline viewport, which never enters it), disable bracketed paste, show cursor.
pub fn restore_terminal() {
    // Whale-tail kitty images are a terminal-side layer the diff engine cannot
    // clear: delete them first, while the screen that owns the placement is
    // still current. No-op unless this process actually transmitted frames.
    crate::whale::cleanup_stdout();
    // teardown 时的物理 screen 由位图决定：副屏有 push 记录则先在副屏 pop，
    // LeaveAlternateScreen 回到主屏后再清主屏（grok：Leave 前 pop、次序
    // 精确一次；kitty pop 是栈操作，靠位图保证不重不漏）。
    // 序列经 `kitty_emit` 出口——capture 模式下进测试 sink，生产仍写 stdout。
    if kitty_bitmap_load(KITTY_SCREEN_ALT) {
        kitty_pop_screen(KITTY_SCREEN_ALT);
    }
    kitty_emit(|out| {
        execute!(
            out,
            cursor::Show,
            crossterm::event::DisableBracketedPaste,
            crossterm::event::DisableFocusChange,
            DisableMouseCapture,
            LeaveAlternateScreen
        )
    });
    if kitty_bitmap_load(KITTY_SCREEN_PRIMARY) {
        kitty_pop_screen(KITTY_SCREEN_PRIMARY);
    }
    let _ = disable_raw_mode();
    let _ = io::stdout().flush();
}
