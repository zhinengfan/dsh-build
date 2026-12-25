//! 信号恢复自检探针：安装 SIGTERM/SIGHUP 处理器
//! （处理器 = 恢复终端 + `_exit(0)`），打印 READY 后驻留。集成测试
//! （`tests/batch4_terminal_env.rs`）以子进程拉起本探针、`kill -TERM`
//! 并断言 exit code 0 —— 默认 SIGTERM 死亡是「按信号终止」，不产生
//! exit code，观察到 0 即证明处理器跑了完整恢复路径。
//!
//! 无 tty 环境（cargo test 管道）下恢复原语全部为防御性 no-op /
//! 捕获输出 —— 探针只验证「信号 → 恢复 → 干净退出」链路本身。

fn main() {
    if !dsh_build_tui::signals::install() {
        eprintln!("SIGNAL_PROBE_INSTALL_FAILED");
        std::process::exit(2);
    }
    println!("SIGNAL_PROBE_READY");
    // 驻留等待信号；由测试 kill。留 60s 上限防挂死测试机。
    std::thread::sleep(std::time::Duration::from_secs(60));
    eprintln!("SIGNAL_PROBE_TIMEOUT");
    std::process::exit(3);
}
