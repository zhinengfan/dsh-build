//! SIGTERM/SIGHUP 终端恢复。
//!
//! 审计留痕（Deferred）：SIGTERM/SIGHUP 直接终止时
//! `TerminalGuard` 来不及跑，raw mode / 备用屏 / 鼠标捕获全部残留在宿主
//! 终端上（每条退出路径都必须恢复终端）。本模块在 TUI 线程
//! 启动时（非 headless）安装同步信号处理器：恢复终端原语 → `_exit(0)`。
//!
//! # 异步信号安全（务实取舍，记录在案）
//!
//! 严格 async-signal-safe 的恢复只能裸 `write(2)` 转义序列 + 手工
//! `tcsetattr`——但 raw-mode 前置 termios 状态在 crossterm 的全局
//! `Mutex` 里，裸写无法拿到；而 SIGTERM 打中断言线程恰持锁/恰在写的
//! 概率是微秒级窗口。这里复用 [`crate::tui::restore_terminal`]（现有
//! 退出路径，任务依据）并立刻 `_exit`，`RESTORING` 原子位保证重入
//! （第二发信号 / 递归）直接退。已知残余风险：处理器与主线程写
//! stdout 竞争可能交错一次转义序列——比较基线是「信号后终端必然
//! 坏」，恢复尝试严格更优。
//!
//! kitty per-screen 旗标栈（thread-local）在信号路径上跳过：残留层由
//! 下次启动的 `kitty_primary_handshake` 防御性 pop 兜底（tui.rs 同一
//! 合同，SIGKILL 场景早已如此）。
//!
//! 对照：`dispose`/正常退出走 `TerminalGuard`（RAII）；
//! panic 走 guard Drop；SIGTERM/SIGHUP 自本模块起恢复。

#[cfg(unix)]
mod imp {
    use std::sync::atomic::{AtomicBool, Ordering};

    // libc ABI 常量与签名（darwin/linux 同值；不新增 libc 依赖——
    // 约束「不装依赖」，三个 extern 自包含且仅本模块使用）。
    const SIGTERM: i32 = 15;
    const SIGHUP: i32 = 1;
    const SIG_ERR: usize = usize::MAX;

    static RESTORING: AtomicBool = AtomicBool::new(false);

    unsafe extern "C" {
        fn signal(signum: i32, handler: extern "C" fn(i32)) -> usize;
        fn _exit(code: i32) -> !;
    }

    /// 信号处理器：复用 [`crate::tui::restore_terminal`]（raw mode / 备用屏 /
    /// 粘贴 / 鼠标 / 光标的一次性恢复），随后 `_exit(0)`。exit code 0 即
    /// 「处理器已跑完恢复」的观测面（默认 SIGTERM 死亡是按信号终止，
    /// 不产生 exit code —— 子进程测试据此断言）。
    extern "C" fn on_terminal_signal(_sig: i32) {
        if RESTORING.swap(true, Ordering::SeqCst) {
            // 第二发信号 / 递归：不再重入恢复，直接退。
            unsafe { _exit(0) };
        }
        crate::tui::restore_terminal();
        unsafe { _exit(0) };
    }

    /// 安装 SIGTERM/SIGHUP 处理器。返回是否全部安装成功（失败仅见于
    /// 平台异常，调用方忽略返回值也不影响正常路径）。
    pub fn install() -> bool {
        unsafe {
            let a = signal(SIGTERM, on_terminal_signal);
            let b = signal(SIGHUP, on_terminal_signal);
            a != SIG_ERR && b != SIG_ERR
        }
    }
}

/// 平台入口（非 unix 平台 no-op —— 本仓库目标 darwin/linux）。
pub fn install() -> bool {
    #[cfg(unix)]
    {
        imp::install()
    }
    #[cfg(not(unix))]
    {
        true
    }
}
