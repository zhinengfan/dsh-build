//! 终端环境层 —— 家族探测、能力面与降级决策的单一事实源。
//!
//! 审计锚点（grok-experience-- 「终端环境探测与降级
//! 家族缺失」横切项）：（VS Code 家族退出键）、（Inline 降级 +
//! 复用器提示）、（glyph 降级探测）、（光标形态支持面）、
//! （/doctor 报告面）。全部探测读进程环境变量 —— 不查询转义序列
//! （无响应终端会挂起输入流， 同一结论），探测结果进程内缓存。
//!
//! Grok 锚点：`docs/user-guide/03-keyboard-shortcuts.md:295-297` ——
//! VS Code 家族集成终端（VS Code、Cursor、Windsurf、Zed）捕获 `Ctrl+Q`，
//! Grok 改绑 `Ctrl+D` 为唯一退出键（双击 1000ms 确认不变）。
//!
//! 纯函数合同：`from_env` 只吃显式参数（测试零进程环境依赖）；`current()`
//! 读真实环境并 OnceLock 缓存（进程生命周期内终端环境不变，与 theme
//! 色深探测同一约定）。

use std::sync::OnceLock;

/// 终端家族（VS Code 家族判定、SSH 远端判定）。Stage 4 retired the queue
/// entry chords, so the family no longer selects a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TerminalFamily {
    /// 普通终端：`Ctrl+Q` 双击退出（既有约定）。
    #[default]
    Plain,
    /// VS Code、Cursor、Windsurf 和 Zed 的集成终端。
    VsCode,
}

impl TerminalFamily {
    /// 家族名（`/doctor` 报告用，非 i18n —— 专有名词）。
    pub fn label(self) -> &'static str {
        match self {
            TerminalFamily::Plain => "generic",
            TerminalFamily::VsCode => "VS Code family",
        }
    }
}

/// 多路复用器探测（doctor 面）。tmux control mode（`tmux -C`）在
/// 环境变量里没有可靠标记 —— 本探测只报告「复用器存在」，control-mode
/// 的实际不可用性由 Inline 探测（`inline_capable`）兜底，`/doctor` 如实
/// 分行报告两条结论。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Multiplexer {
    #[default]
    None,
    Tmux,
    Zellij,
}

impl Multiplexer {
    pub fn label(self) -> &'static str {
        match self {
            Multiplexer::None => "none",
            Multiplexer::Tmux => "tmux",
            Multiplexer::Zellij => "zellij",
        }
    }
}

/// 探测到的终端能力面（一次性、进程内缓存）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalEnv {
    pub family: TerminalFamily,
    pub orca: bool,
    /// Inline viewport / 备用屏可用性。`TERM=dumb`、`TERM` 缺失 → false：
    /// boot 直接降级 Minimal，`/fullscreen` 请求被拒并提示。
    pub inline_capable: bool,
    /// Unicode glyph 支持。显式非 UTF-8 locale（C/POSIX 等）或
    /// 哑终端 → false：渲染面 glyph 走 theme 的 ASCII 降级表；locale 缺失
    /// 不降级（现代终端默认 UTF-8，无证据不降级）。
    pub unicode: bool,
    /// DECSCUSR 光标形态支持。不支持时保持终端默认 caret（块），
    /// 不发 SGR/DECSCUSR 序列。
    pub cursor_shape: bool,
    /// Kitty 图形协议支持（whale tail 精细线稿通道）。只按 TERM /
    /// TERM_PROGRAM 的已知家族保守判定，**不做**会进入输入流的 APC/DSR
    /// 查询；tmux/zellij 内 passthrough 默认关，按不支持处理，走字符降级。
    /// 误判为支持的代价是尾巴不出现（序列被忽略）；误判为不支持只是诚实
    /// 降级，不会破坏会话。
    pub kitty_graphics: bool,
    pub multiplexer: Multiplexer,
}

impl TerminalEnv {
    /// 读进程环境并构建（`current()` 的无缓存形态，测试注入用）。
    /// `is_tty` = stdout 是否真实终端（`current()` 用 `IsTty` 探测）——
    /// 非 tty（tests/pipes）沿用色深同一约定取安全默认
    /// （全能力 + Unicode），测试/管道环境永不降级。
    pub fn from_env(
        term: Option<&str>,
        term_program: Option<&str>,
        lang: Option<&str>,
        lc_all: Option<&str>,
        lc_ctype: Option<&str>,
        tmux: Option<&str>,
        zellij: Option<&str>,
        is_tty: bool,
    ) -> Self {
        Self::from_env_full(
            term,
            term_program,
            lang,
            lc_all,
            lc_ctype,
            tmux,
            zellij,
            None,
            is_tty,
        )
    }

    /// [`Self::from_env`] plus the terminal host's image-protocol hint. Orca
    /// sets `ORCA_IMAGE_PROTOCOL=kitty` on its own PTYs while `TERM` can be a
    /// generic value, so a `TERM`-only allow-list misses the precise line-art
    /// channel even though the terminal implements the protocol. The hint is
    /// trusted only for the Orca program itself and only outside tmux/zellij:
    /// those multiplexers default graphics passthrough off, so claiming
    /// support there would be a lie rather than an optimistic degradation.
    #[allow(clippy::too_many_arguments)]
    pub fn from_env_full(
        term: Option<&str>,
        term_program: Option<&str>,
        lang: Option<&str>,
        lc_all: Option<&str>,
        lc_ctype: Option<&str>,
        tmux: Option<&str>,
        zellij: Option<&str>,
        orca_image_protocol: Option<&str>,
        is_tty: bool,
    ) -> Self {
        let term = term.unwrap_or("");
        let term_lower = term.to_ascii_lowercase();
        // `TERM=dumb` / 缺失 = 无备用屏与无定位能力的哑终端 ——
        // Inline（含 Fullscreen 副屏）不可用；非 tty（tests/pipes）取
        // 安全默认（全能力）。
        let inline_capable = !is_tty || (!term_lower.is_empty() && term_lower != "dumb");
        // 窄字符集探测。真实终端按 locale 判：任一变量带 UTF-8 →
        // 支持；有变量但都不带 → 降级；变量全缺 → 现代终端默认 UTF-8。
        // 非 tty → true（无证据不降级，golden 渲染面确定性）。
        let unicode = if !is_tty || term_lower.is_empty() {
            true
        } else if term_lower == "dumb" {
            false
        } else {
            let vars: Vec<&str> = [lang, lc_all, lc_ctype].into_iter().flatten().collect();
            vars.is_empty()
                || vars.iter().any(|value| {
                    let upper = value.to_ascii_uppercase();
                    upper.contains("UTF-8") || upper.contains("UTF8")
                })
        };
        // DECSCUSR 在哑终端无意义；其余按支持处理（不探测协议 ——
        // 不支持的终端会把它当普通输入回显，比默认 caret 更糟）。
        let cursor_shape = inline_capable;
        // VS Code 家族。TERM_PROGRAM 是 VS Code / Cursor / Windsurf /
        // Zed 集成终端的官方标记（大小写不敏感；Cursor 等 fork 沿用
        // vscode 值或自报家名，均入族）。
        let family = match term_program.map(|value| value.to_ascii_lowercase()) {
            Some(value)
                if matches!(
                    value.as_str(),
                    "vscode" | "cursor" | "windsurf" | "zed" | "code"
                ) =>
            {
                TerminalFamily::VsCode
            }
            _ => TerminalFamily::Plain,
        };
        let multiplexer = if tmux.is_some_and(|value| !value.is_empty()) {
            Multiplexer::Tmux
        } else if zellij.is_some_and(|value| !value.is_empty()) {
            Multiplexer::Zellij
        } else {
            Multiplexer::None
        };
        // Whale tail graphics: conservative TERM/TERM_PROGRAM allow-list of
        // terminals that implement the kitty graphics protocol. No capability
        // query — a query reply would enter the key stream next to the existing
        // KKP handshake. Terminal multiplexers default passthrough off, so we
        // do not claim graphics there. Non-tty/headless stays false.
        let program_lower = term_program.unwrap_or("").to_ascii_lowercase();
        let graphics_term = term_lower.contains("kitty")
            || term_lower.contains("ghostty")
            || term_lower.contains("wezterm")
            || term_lower.contains("contour")
            || matches!(
                program_lower.as_str(),
                "ghostty" | "wezterm" | "kitty" | "contour"
            );
        // Orca reports the real image channel directly instead of exposing a
        // kitty/ghostty TERM. Require both markers so a leaked variable in an
        // unrelated terminal cannot turn graphics on by itself.
        let orca = program_lower == "orca";
        let orca_graphics =
            orca && orca_image_protocol.is_some_and(|value| value.eq_ignore_ascii_case("kitty"));
        let kitty_graphics = is_tty
            && multiplexer == Multiplexer::None
            && ((inline_capable && graphics_term) || orca_graphics);
        Self {
            family,
            orca,
            inline_capable,
            unicode,
            cursor_shape,
            kitty_graphics,
            multiplexer,
        }
    }

    /// 进程环境探测（缓存）。测试一律走 `from_env`，不碰真实环境。
    pub fn current() -> Self {
        static ENV: OnceLock<TerminalEnv> = OnceLock::new();
        *ENV.get_or_init(|| {
            use crossterm::tty::IsTty;
            let env = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
            Self::from_env_full(
                env("TERM").as_deref(),
                env("TERM_PROGRAM").as_deref(),
                env("LANG").as_deref(),
                env("LC_ALL").as_deref(),
                env("LC_CTYPE").as_deref(),
                env("TMUX").as_deref(),
                env("ZELLIJ").as_deref(),
                env("ORCA_IMAGE_PROTOCOL").as_deref(),
                std::io::stdout().is_tty(),
            )
        })
    }

    /// Key character for the Ctrl+Q confirmation chord.
    pub const fn quit_key(self) -> char {
        'q'
    }

    /// 退出键展示名（提示条 / 速查表 / `/doctor`）。
    pub fn quit_key_label(self) -> &'static str {
        "Ctrl+Q"
    }
}

/// 本进程是否运行在 SSH 会话中（远端判定）。
/// 标准 OpenSSH 会设置 `SSH_CONNECTION` / `SSH_CLIENT` / `SSH_TTY`；任一非空
/// 即视为远端。Stage 4 retired the queue entry chords, so this guard no longer
/// selects a queue key; it still describes the terminal environment for the
/// surfaces that need it. dsh cannot tell 「VS Code Remote」 from plain SSH, so
/// it is a conservative approximation.
pub fn is_ssh_session() -> bool {
    static SSH: OnceLock<bool> = OnceLock::new();
    *SSH.get_or_init(|| {
        let env = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
        is_ssh_session_from_env(
            env("SSH_CONNECTION").as_deref(),
            env("SSH_CLIENT").as_deref(),
            env("SSH_TTY").as_deref(),
        )
    })
}

/// 纯形态（测试零进程环境依赖）。
pub fn is_ssh_session_from_env(
    ssh_connection: Option<&str>,
    ssh_client: Option<&str>,
    ssh_tty: Option<&str>,
) -> bool {
    [ssh_connection, ssh_client, ssh_tty]
        .into_iter()
        .flatten()
        .any(|value| !value.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 家族探测矩阵：TERM_PROGRAM 官方值入族，大小写不敏感；
    /// 缺失/其他值 = Plain。
    #[test]
    fn vscode_family_detection_matrix() {
        let vscode = |program: &str| {
            TerminalEnv::from_env(
                Some("xterm-256color"),
                Some(program),
                Some("en_US.UTF-8"),
                None,
                None,
                None,
                None,
                true,
            )
            .family
        };
        assert_eq!(vscode("vscode"), TerminalFamily::VsCode);
        assert_eq!(vscode("VSCode"), TerminalFamily::VsCode);
        assert_eq!(vscode("cursor"), TerminalFamily::VsCode);
        assert_eq!(vscode("windsurf"), TerminalFamily::VsCode);
        assert_eq!(vscode("zed"), TerminalFamily::VsCode);
        assert_eq!(vscode("apple_term"), TerminalFamily::Plain);
        assert_eq!(
            TerminalEnv::from_env(
                Some("xterm-256color"),
                None,
                Some("en_US.UTF-8"),
                None,
                None,
                None,
                None,
                true
            )
            .family,
            TerminalFamily::Plain
        );
    }

    #[test]
    fn both_terminal_families_use_ctrl_q() {
        let plain = TerminalEnv::from_env(
            Some("xterm-256color"),
            Some("apple_term"),
            Some("en_US.UTF-8"),
            None,
            None,
            None,
            None,
            true,
        );
        let vsc = TerminalEnv::from_env(
            Some("xterm-256color"),
            Some("vscode"),
            Some("en_US.UTF-8"),
            None,
            None,
            None,
            None,
            true,
        );
        assert_eq!(plain.quit_key(), 'q');
        assert_eq!(plain.quit_key_label(), "Ctrl+Q");
        assert_eq!(vsc.quit_key(), 'q');
        assert_eq!(vsc.quit_key_label(), "Ctrl+Q");
    }

    /// Stage 4: the queue entry chord family (`Ctrl+;` / `Ctrl+4` / `Ctrl+'`)
    /// is retired; `/queue` and the Tab focus handoff are the entries. The terminal layer no longer
    /// advertises or interprets any of them, and SSH detection (the guard that
    /// used to discriminate Ctrl+4) still works for the surfaces that need it.
    #[test]
    fn queue_entry_chords_are_retired() {
        let vsc = TerminalEnv::from_env(
            Some("xterm-256color"),
            Some("vscode"),
            Some("en_US.UTF-8"),
            None,
            None,
            None,
            None,
            true,
        );
        assert_eq!(
            vsc.family,
            TerminalFamily::VsCode,
            "VS Code family detection stays"
        );
        assert!(!is_ssh_session_from_env(None, None, None));
        assert!(is_ssh_session_from_env(
            Some("1.2.3.4 5 6.7.8.9 22"),
            None,
            None
        ));
        assert!(is_ssh_session_from_env(None, None, Some("/dev/pts/1")));
        assert!(!is_ssh_session_from_env(Some(""), Some(""), Some("")));
    }

    /// 降级矩阵：TERM=dumb / 缺失 → Inline 不可用；哑终端同时关闭
    /// Unicode 与光标形态（既无宽度表也无 DECSCUSR）。
    #[test]
    fn dumb_term_degrades_inline_and_unicode() {
        let dumb = TerminalEnv::from_env(
            Some("dumb"),
            Some("vscode"),
            Some("en_US.UTF-8"),
            None,
            None,
            None,
            None,
            true,
        );
        assert!(!dumb.inline_capable);
        assert!(!dumb.unicode);
        assert!(!dumb.cursor_shape);
        assert_eq!(
            dumb.family,
            TerminalFamily::VsCode,
            "家族与 Inline 能力独立"
        );
        let missing = TerminalEnv::from_env(
            None,
            None,
            Some("en_US.UTF-8"),
            None,
            None,
            None,
            None,
            true,
        );
        assert!(!missing.inline_capable);
        let ok = TerminalEnv::from_env(
            Some("xterm-256color"),
            None,
            Some("en_US.UTF-8"),
            None,
            None,
            None,
            None,
            true,
        );
        assert!(ok.inline_capable);
        assert!(ok.unicode);
        assert!(ok.cursor_shape);
    }

    /// 显式非 UTF-8 locale → glyph 降级；任一变量带 UTF-8 或变量
    /// 全缺（无证据）→ 保持 Unicode（「无证据不降级」约定）。
    #[test]
    fn unicode_degrades_only_on_explicit_non_utf8_locale() {
        let c_locale = TerminalEnv::from_env(
            Some("xterm"),
            None,
            Some("C"),
            Some("C"),
            None,
            None,
            None,
            true,
        );
        assert!(!c_locale.unicode);
        let posix = TerminalEnv::from_env(
            Some("xterm"),
            None,
            Some("POSIX"),
            None,
            None,
            None,
            None,
            true,
        );
        assert!(!posix.unicode);
        let lc_ctype_only = TerminalEnv::from_env(
            Some("xterm"),
            None,
            None,
            None,
            Some("zh_CN.UTF-8"),
            None,
            None,
            true,
        );
        assert!(lc_ctype_only.unicode);
        let no_vars = TerminalEnv::from_env(
            Some("xterm-256color"),
            None,
            None,
            None,
            None,
            None,
            None,
            true,
        );
        assert!(no_vars.unicode, "locale 全缺不降级（无证据不降级）");
    }

    /// 非 tty（tests/pipes）：沿用色深「无证据不降级」同一约定，
    /// 全能力 + Unicode —— golden 渲染面对 ambient TERM=dumb 等沙箱环境
    /// 保持确定性。
    #[test]
    fn non_tty_takes_safe_full_capability_default() {
        let piped =
            TerminalEnv::from_env(Some("dumb"), None, Some("C"), None, None, None, None, false);
        assert!(piped.inline_capable);
        assert!(piped.unicode);
        assert!(piped.cursor_shape);
    }

    /// Whale tail graphics: conservative TERM/TERM_PROGRAM allow-list; never
    /// claimed for non-tty, dumb terminals or terminal multiplexers.
    #[test]
    fn kitty_graphics_detection_is_conservative() {
        let env = |term: &str, program: Option<&str>, tmux: Option<&str>, tty: bool| {
            TerminalEnv::from_env(
                Some(term),
                program,
                Some("en_US.UTF-8"),
                None,
                None,
                tmux,
                None,
                tty,
            )
            .kitty_graphics
        };
        assert!(env("xterm-ghostty", Some("ghostty"), None, true));
        assert!(env("xterm-kitty", Some("kitty"), None, true));
        assert!(env("xterm-256color", Some("WezTerm"), None, true));
        assert!(!env("foot", None, None, true));
        assert!(!env("foot-extra", None, None, true));
        assert!(!env("xterm-256color", Some("foot"), None, true));
        assert!(!env("xterm-256color", Some("Apple_Terminal"), None, true));
        assert!(!env(
            "screen-256color",
            Some("ghostty"),
            Some("/tmp/tmux"),
            true
        ));
        assert!(!env("xterm-ghostty", Some("ghostty"), None, false));
        assert!(!env("dumb", Some("ghostty"), None, true));
    }

    /// Orca: the terminal advertises the real image channel via
    /// `ORCA_IMAGE_PROTOCOL=kitty` instead of a kitty/ghostty TERM. Trust the
    /// hint only for the Orca program, only on a real tty, and never behind a
    /// multiplexer whose graphics passthrough is off.
    #[test]
    fn orca_image_protocol_is_recognized_without_claiming_multiplexed_pty() {
        let env = |program: Option<&str>,
                   protocol: Option<&str>,
                   tmux: Option<&str>,
                   zellij: Option<&str>,
                   tty: bool| {
            let terminal = TerminalEnv::from_env_full(
                Some("xterm-256color"),
                program,
                Some("en_US.UTF-8"),
                None,
                None,
                tmux,
                zellij,
                protocol,
                tty,
            );
            assert_eq!(
                terminal.orca,
                program.is_some_and(|p| p.eq_ignore_ascii_case("orca"))
            );
            terminal.kitty_graphics
        };
        assert!(
            env(Some("Orca"), Some("kitty"), None, None, true),
            "real Orca terminal with the kitty image hint gets the line-art channel"
        );
        assert!(
            env(Some("Orca"), Some("KITTY"), None, None, true),
            "the hint is case-insensitive"
        );
        assert!(
            !env(Some("Orca"), Some("kitty"), Some("/tmp/tmux-1"), None, true),
            "tmux disables graphics passthrough"
        );
        assert!(
            !env(Some("Orca"), Some("kitty"), None, Some("zellij-1"), true),
            "zellij disables graphics passthrough"
        );
        assert!(
            !env(Some("Orca"), None, None, None, true),
            "an Orca program alone is not an image-protocol claim"
        );
        assert!(
            !env(Some("Apple_Terminal"), Some("kitty"), None, None, true),
            "a leaked protocol variable in another terminal is ignored"
        );
        assert!(
            !env(Some("Orca"), Some("kitty"), None, None, false),
            "non-tty/headless stays on the text fallback"
        );
    }

    /// 复用器探测（/doctor 报告面；control mode 无环境标记，
    /// 如实只报「存在」）。
    #[test]
    fn multiplexer_detection() {
        let none = TerminalEnv::from_env(
            Some("xterm-256color"),
            None,
            Some("en_US.UTF-8"),
            None,
            None,
            None,
            None,
            true,
        );
        assert_eq!(none.multiplexer, Multiplexer::None);
        let tmux = TerminalEnv::from_env(
            Some("screen"),
            None,
            Some("en_US.UTF-8"),
            None,
            None,
            Some("/tmp/tmux-501/default,1,0"),
            None,
            true,
        );
        assert_eq!(tmux.multiplexer, Multiplexer::Tmux);
        let zellij = TerminalEnv::from_env(
            Some("xterm-256color"),
            None,
            Some("en_US.UTF-8"),
            None,
            None,
            None,
            Some("0"),
            true,
        );
        assert_eq!(zellij.multiplexer, Multiplexer::Zellij);
    }
}
