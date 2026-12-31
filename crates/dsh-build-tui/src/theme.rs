//! Semantic colors for DSH and the ratcn components on the same frame.

use std::cell::Cell;
use std::sync::OnceLock;

use ratatui::style::{Color, Style};

/// Terminal color depth the palette resolves for. 起
/// 支持全部四档（spec §2.5 建议表 + `NO_COLOR` 契约）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ColorSupport {
    /// `NO_COLOR`: every role is `Reset` (no colour is requested); crossterm
    /// also drops the SGR. Selection keeps its non-color marker.
    Mono,
    /// Theme roles mapped to the 16 ANSI colors.
    Ansi16,
    /// Theme roles mapped to the xterm indexed palette.
    Ansi256,
    /// Theme roles with their full RGB values.
    TrueColor,
}

impl ColorSupport {
    /// Detection mirrors the upstream rule (`color_support.rs::detect_raw`):
    /// `NO_COLOR`（非空）→ Mono；`COLORTERM=truecolor|24bit` → TrueColor;
    /// `*256color` TERM → Ansi256; a 16-color TERM (contains `color` / known
    /// 8/16-color names) → Ansi16; unknown / non-TTY (tests, pipes) →
    /// TrueColor — the same safe default upstream takes when it has no TTY
    /// evidence (so tests/headless never degrade).
    pub fn detect() -> Self {
        Self::detect_from(
            std::env::var("NO_COLOR").ok().as_deref(),
            std::env::var("COLORTERM").ok().as_deref(),
            std::env::var("TERM").ok().as_deref(),
        )
    }

    /// 纯函数探测（显式参数，测试零进程环境依赖）。
    pub fn detect_from(
        no_color: Option<&str>,
        colorterm: Option<&str>,
        term: Option<&str>,
    ) -> Self {
        if no_color.is_some_and(|value| !value.is_empty()) {
            return Self::Mono;
        }
        if let Some(ct) = colorterm {
            let ct = ct.to_ascii_lowercase();
            if ct == "truecolor" || ct == "24bit" {
                return Self::TrueColor;
            }
        }
        let Some(term) = term.filter(|value| !value.is_empty()) else {
            return Self::TrueColor;
        };
        let term = term.to_ascii_lowercase();
        if term.contains("256color") {
            return Self::Ansi256;
        }
        if term_indicates_ansi16(&term) {
            return Self::Ansi16;
        }
        Self::TrueColor
    }
}

/// 16 档 TERM 简表（「按 TERM 简表」）：含 `color` 后缀的条目 +
/// 常见 8/16 色家族名。`dumb`/`256color` 由调用方先行分流。
fn term_indicates_ansi16(term: &str) -> bool {
    if term == "dumb" {
        return false;
    }
    if term.ends_with("color") || term.ends_with("mono") {
        return true;
    }
    matches!(
        term,
        "xterm"
            | "xterm-88"
            | "xterm-color"
            | "screen"
            | "tmux"
            | "tmux-direct"
            | "linux"
            | "ansi"
            | "rxvt"
            | "rxvt-unicode"
            | "vt100"
            | "vt220"
            | "eterm"
            | "konsole"
    )
}

/// The resolved terminal palette. One struct, one owner — every colored
/// surface reads its colors here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    pub bg_base: Color,
    pub surface: Color,
    pub text_primary: Color,
    pub text_secondary: Color,
    pub thinking: Color,
    pub accent_user: Color,
    pub accent_assistant: Color,
    pub accent_tool: Color,
    pub accent_system: Color,
    pub accent_error: Color,
    pub accent_success: Color,
    pub accent_focus: Color,
    pub focus_surface: Color,
    pub accent_model: Color,
    /// Generic information accent for message/shell/command surfaces that used
    /// to write ANSI cyan directly.
    pub accent_info: Color,
    pub accent_plan: Color,
    /// 字符通道鲸尾：跟随终端默认前景（精细图片鲸尾保留品牌蓝，见 `whale.rs`）。
    pub accent_whale: Color,
    pub tool_action: Color,
    pub tool_object: Color,
    pub tool_body: Color,
    pub tool_aux: Color,
    pub dot_silent: Color,
    pub chevron: Color,
    pub gray_dim: Color,
    pub timeline_notice: Color,
    pub timeline_unknown: Color,
    pub gray: Color,
    pub gray_bright: Color,
    pub warning: Color,
    pub prompt_border: Color,
    pub prompt_border_active: Color,
    pub prompt_arrow: Color,
    pub placeholder: Color,
    pub scrollbar_bg: Color,
    pub scrollbar_fg: Color,
    pub md_heading_h1: Color,
    pub md_heading_h2: Color,
    pub md_heading_h3: Color,
    pub md_heading_h4: Color,
    pub md_heading_h5: Color,
    pub md_heading_h6: Color,
    pub md_code: Color,
    pub md_code_bg: Color,
    pub md_text: Color,
    pub md_muted: Color,
    pub link_fg: Color,
    pub md_task_checked: Color,
    pub md_task_unchecked: Color,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum ThemeId {
    #[default]
    Catppuccin,
    DefaultDark,
    Gruvbox,
    Nord,
    TokyoNight,
    Solarized,
    Terminal,
}

impl ThemeId {
    const ALL: [Self; 7] = [
        Self::Catppuccin,
        Self::DefaultDark,
        Self::Gruvbox,
        Self::Nord,
        Self::TokyoNight,
        Self::Solarized,
        Self::Terminal,
    ];

    pub(crate) fn parse(id: &str) -> Option<Self> {
        Some(match id {
            "catppuccin" => Self::Catppuccin,
            "default-dark" => Self::DefaultDark,
            "gruvbox" => Self::Gruvbox,
            "nord" => Self::Nord,
            "tokyo-night" => Self::TokyoNight,
            "solarized" => Self::Solarized,
            "terminal" => Self::Terminal,
            _ => return None,
        })
    }

    const fn theme(self) -> ratcn::Theme {
        match self {
            Self::Catppuccin => {
                let mut theme = ratcn::Theme::catppuccin();
                theme.background = Color::Rgb(12, 15, 22);
                theme.surface = Color::Rgb(19, 24, 35);
                theme.field = Color::Rgb(29, 41, 61);
                theme.secondary = Color::Rgb(23, 31, 46);
                theme.border = Color::Rgb(50, 63, 87);
                theme.ring = Color::Rgb(88, 166, 255);
                theme.primary = Color::Rgb(88, 166, 255);
                theme.foreground = Color::Rgb(228, 235, 242);
                theme.muted_foreground = Color::Rgb(91, 101, 119);
                theme.warning = Color::Rgb(210, 153, 34);
                theme.destructive = Color::Rgb(240, 113, 120);
                theme.accent = Color::Rgb(180, 200, 220);
                theme
            }
            Self::DefaultDark => ratcn::Theme::default_dark(),
            Self::Gruvbox => ratcn::Theme::gruvbox(),
            Self::Nord => ratcn::Theme::nord(),
            Self::TokyoNight => ratcn::Theme::tokyo_night(),
            Self::Solarized => ratcn::Theme::solarized(),
            Self::Terminal => {
                let mut theme = ratcn::Theme::terminal();
                theme.surface = Color::Reset;
                theme.field = Color::Reset;
                theme.secondary = Color::Reset;
                theme
            }
        }
    }
}

thread_local! {
    static ACTIVE: Cell<ThemeId> = const { Cell::new(ThemeId::Catppuccin) };
}

pub(crate) fn active_theme() -> ThemeId {
    ACTIVE.get()
}

pub(crate) struct ThemeOverride(ThemeId);

impl ThemeOverride {
    pub(crate) fn new(theme: ThemeId) -> Self {
        Self(ACTIVE.replace(theme))
    }
}

impl Drop for ThemeOverride {
    fn drop(&mut self) {
        ACTIVE.set(self.0);
    }
}

const ANSI_COLORS: [Color; 16] = [
    Color::Black,
    Color::Red,
    Color::Green,
    Color::Yellow,
    Color::Blue,
    Color::Magenta,
    Color::Cyan,
    Color::Gray,
    Color::DarkGray,
    Color::LightRed,
    Color::LightGreen,
    Color::LightYellow,
    Color::LightBlue,
    Color::LightMagenta,
    Color::LightCyan,
    Color::White,
];

fn indexed_rgb(index: u8) -> (u8, u8, u8) {
    match index {
        0..=15 => ratcn::color::resolve_rgb(ANSI_COLORS[usize::from(index)]).unwrap(),
        16..=231 => {
            const CUBE: [u8; 6] = [0, 95, 135, 175, 215, 255];
            let index = usize::from(index - 16);
            (CUBE[index / 36], CUBE[index / 6 % 6], CUBE[index % 6])
        }
        _ => {
            let gray = 8 + 10 * (index - 232);
            (gray, gray, gray)
        }
    }
}

fn color_at(color: Color, level: ColorSupport) -> Color {
    let Color::Rgb(r, g, b) = color else {
        return color;
    };
    let closest = |range: std::ops::RangeInclusive<u8>| {
        range
            .min_by_key(|&index| {
                let (rr, gg, bb) = indexed_rgb(index);
                let distance = |a: u8, b: u8| (i32::from(a) - i32::from(b)).pow(2);
                distance(rr, r) + distance(gg, g) + distance(bb, b)
            })
            .unwrap()
    };
    match level {
        ColorSupport::TrueColor => color,
        ColorSupport::Ansi256 => Color::Indexed(closest(16..=255)),
        ColorSupport::Ansi16 => ANSI_COLORS[usize::from(closest(0..=15))],
        ColorSupport::Mono => Color::Reset,
    }
}

fn theme_at(id: ThemeId, level: ColorSupport) -> &'static ratcn::Theme {
    static THEMES: OnceLock<[[ratcn::Theme; 7]; 4]> = OnceLock::new();
    let themes = THEMES.get_or_init(|| {
        [
            ColorSupport::Mono,
            ColorSupport::Ansi16,
            ColorSupport::Ansi256,
            ColorSupport::TrueColor,
        ]
        .map(|level| {
            ThemeId::ALL.map(|id| {
                let mut theme = id.theme();
                for color in [
                    &mut theme.foreground,
                    &mut theme.muted_foreground,
                    &mut theme.background,
                    &mut theme.surface,
                    &mut theme.field,
                    &mut theme.primary,
                    &mut theme.primary_foreground,
                    &mut theme.secondary,
                    &mut theme.secondary_foreground,
                    &mut theme.accent,
                    &mut theme.destructive,
                    &mut theme.destructive_foreground,
                    &mut theme.warning,
                    &mut theme.border,
                    &mut theme.ring,
                    &mut theme.cursor,
                ] {
                    *color = if level == ColorSupport::Mono {
                        Color::Reset
                    } else {
                        color_at(*color, level)
                    };
                }
                theme
            })
        })
    });
    &themes[level as usize][id as usize]
}

pub(crate) fn ratcn_theme() -> &'static ratcn::Theme {
    theme_at(active_theme(), color_support())
}

const CATPPUCCIN_SUCCESS: Color = Color::Rgb(166, 227, 161);

fn success_at(color: Color, level: ColorSupport) -> Color {
    match level {
        ColorSupport::Mono => Color::Reset,
        ColorSupport::Ansi16 => Color::Green,
        _ => color_at(color, level),
    }
}

#[derive(Clone, Copy)]
pub(crate) struct ToastAccent {
    pub decoration: Color,
    pub text: Color,
}

pub(crate) struct ToastPalette {
    pub raised: Color,
    pub foreground: Color,
    pub success: ToastAccent,
    pub error: ToastAccent,
    pub warning: ToastAccent,
    pub info: ToastAccent,
}

fn toast_palette_at(id: ThemeId, level: ColorSupport) -> &'static ToastPalette {
    static PALETTES: OnceLock<[[ToastPalette; 7]; 4]> = OnceLock::new();
    let palettes = PALETTES.get_or_init(|| {
        [
            ColorSupport::Mono,
            ColorSupport::Ansi16,
            ColorSupport::Ansi256,
            ColorSupport::TrueColor,
        ]
        .map(|level| ThemeId::ALL.map(|id| resolve_toast_palette(id, level)))
    });
    &palettes[level as usize][id as usize]
}

fn resolve_toast_palette(id: ThemeId, level: ColorSupport) -> ToastPalette {
    let mut source = id.theme();
    let (raised, success) = match id {
        ThemeId::Catppuccin => (Color::Rgb(69, 71, 90), CATPPUCCIN_SUCCESS),
        ThemeId::Nord => {
            source.destructive = Color::Rgb(229, 160, 166);
            (Color::Rgb(67, 76, 94), Color::Rgb(163, 190, 140))
        }
        _ => (source.field, CATPPUCCIN_SUCCESS),
    };
    let adapt = |color| {
        if level == ColorSupport::Mono {
            Color::Reset
        } else {
            color_at(color, level)
        }
    };
    let raised = adapt(raised);
    let text = |source, displayed| toast_text_color(source, displayed, raised, level);
    let accent = |source, decoration| ToastAccent {
        decoration,
        text: text(source, decoration),
    };
    let mut info = accent(source.accent, adapt(source.accent));
    if id == ThemeId::Nord && level == ColorSupport::Ansi256 {
        // The xterm palette rounds Nord's lightened mauve to gray. Use the
        // nearest readable xterm swatch that keeps its hue.
        info.text = Color::Indexed(218);
    }
    ToastPalette {
        raised,
        foreground: text(source.foreground, adapt(source.foreground)),
        success: accent(success, success_at(success, level)),
        error: accent(source.destructive, adapt(source.destructive)),
        warning: accent(source.warning, adapt(source.warning)),
        info,
    }
}

fn toast_text_color(source: Color, displayed: Color, raised: Color, level: ColorSupport) -> Color {
    if level < ColorSupport::Ansi256 {
        return displayed;
    }
    if raised == Color::Reset {
        // Follow the terminal's foreground/background pair. Its decoration
        // colors can still be used for the frame and rail.
        return Color::Reset;
    }
    let readable = |color| displayed_contrast(color, raised).is_some_and(|ratio| ratio >= 4.5);
    if readable(displayed) {
        return displayed;
    }
    // Retain the semantic hue with the smallest tint that survives quantization.
    let toward = if readable(Color::White) {
        Color::White
    } else {
        Color::Black
    };
    (1..=100)
        .map(|percent| color_at(ratcn::color::dim(source, toward, percent), level))
        .find(|&color| readable(color))
        .unwrap_or_else(|| color_at(toward, level))
}

pub(crate) fn toast_palette() -> &'static ToastPalette {
    toast_palette_at(active_theme(), color_support())
}

fn displayed_contrast(foreground: Color, background: Color) -> Option<f64> {
    let resolve = |color| match color {
        Color::Indexed(index) => {
            let (r, g, b) = indexed_rgb(index);
            Color::Rgb(r, g, b)
        }
        color => color,
    };
    ratcn::color::contrast(resolve(foreground), resolve(background))
}

pub(crate) fn adapt_buffer(buffer: &mut ratatui::buffer::Buffer, area: ratatui::layout::Rect) {
    let level = color_support();
    if level == ColorSupport::TrueColor {
        return;
    }
    let mut converted = std::collections::HashMap::new();
    for position in area.positions() {
        let cell = &mut buffer[position];
        if level == ColorSupport::Mono {
            cell.fg = Color::Reset;
            cell.bg = Color::Reset;
            cell.modifier.remove(ratatui::style::Modifier::DIM);
        } else {
            for color in [&mut cell.fg, &mut cell.bg] {
                if matches!(*color, Color::Rgb(..)) {
                    *color = *converted
                        .entry(*color)
                        .or_insert_with(|| color_at(*color, level));
                }
            }
        }
    }
}

impl Palette {
    pub fn at(level: ColorSupport) -> Self {
        let theme = theme_at(active_theme(), level);
        let fg = theme.foreground;
        let muted = theme.muted_foreground;
        let primary = theme.primary;
        let focus = theme.ring;
        let success = if active_theme() == ThemeId::Catppuccin {
            success_at(Color::Rgb(77, 147, 117), level)
        } else {
            success_at(CATPPUCCIN_SUCCESS, level)
        };
        let code = if active_theme() == ThemeId::Catppuccin {
            color_at(Color::Rgb(180, 200, 220), level)
        } else {
            theme.accent
        };
        let dot_silent = if level == ColorSupport::Mono {
            Color::Reset
        } else {
            color_at(Color::Rgb(104, 115, 133), level)
        };
        let chevron = if level == ColorSupport::Mono {
            Color::Reset
        } else {
            color_at(Color::Rgb(70, 81, 100), level)
        };
        let focus_surface = if level == ColorSupport::Mono {
            Color::Reset
        } else {
            theme.field
        };
        let (tool_action, tool_object) =
            if active_theme() == ThemeId::Catppuccin && level != ColorSupport::Mono {
                (
                    color_at(Color::Rgb(203, 213, 225), level),
                    color_at(Color::Rgb(139, 148, 158), level),
                )
            } else {
                (fg, muted)
            };
        let thinking = if active_theme() == ThemeId::Catppuccin && level != ColorSupport::Mono {
            color_at(Color::Rgb(107, 118, 136), level)
        } else {
            muted
        };
        Self {
            bg_base: theme.background,
            surface: theme.surface,
            text_primary: fg,
            text_secondary: muted,
            thinking,
            accent_user: primary,
            accent_assistant: theme.accent,
            accent_tool: fg,
            accent_system: primary,
            accent_error: theme.destructive,
            accent_success: success,
            accent_focus: focus,
            focus_surface,
            accent_model: primary,
            accent_info: primary,
            accent_plan: theme.warning,
            accent_whale: focus,
            tool_action,
            tool_object,
            tool_body: fg,
            tool_aux: muted,
            dot_silent,
            chevron,
            gray_dim: theme.border,
            timeline_notice: if active_theme() == ThemeId::Catppuccin {
                color_at(Color::Rgb(122, 168, 224), level)
            } else {
                primary
            },
            timeline_unknown: color_at(Color::Rgb(126, 138, 160), level),
            gray: muted,
            gray_bright: fg,
            warning: theme.warning,
            prompt_border: theme.border,
            prompt_border_active: theme.ring,
            prompt_arrow: primary,
            placeholder: muted,
            scrollbar_bg: theme.background,
            scrollbar_fg: theme.border,
            md_heading_h1: primary,
            md_heading_h2: primary,
            md_heading_h3: fg,
            md_heading_h4: fg,
            md_heading_h5: fg,
            md_heading_h6: fg,
            md_code: code,
            md_code_bg: theme.surface,
            md_text: fg,
            md_muted: muted,
            link_fg: primary,
            md_task_checked: success,
            md_task_unchecked: muted,
        }
    }
}

pub(crate) fn primary_text() -> Style {
    Style::default().fg(palette().text_primary)
}

pub(crate) fn secondary_text() -> Style {
    Style::default().fg(palette().text_secondary)
}

pub(crate) fn info() -> Style {
    Style::default().fg(palette().accent_info)
}

pub(crate) fn focus() -> Style {
    use ratatui::style::Modifier;
    if color_support() == ColorSupport::Mono {
        Style::default().add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(palette().accent_focus)
    }
}

pub(crate) fn dot_silent() -> Style {
    Style::default().fg(palette().dot_silent)
}

pub(crate) fn chevron() -> Style {
    Style::default().fg(palette().chevron)
}

pub(crate) fn code_style() -> Style {
    Style::default().fg(palette().md_code)
}

pub(crate) fn error_badge_style() -> Style {
    use ratatui::style::Modifier;
    if color_support() == ColorSupport::Mono {
        Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD)
    } else {
        Style::default()
            .fg(palette().accent_error)
            .add_modifier(Modifier::BOLD)
    }
}

pub(crate) fn active_tab_style() -> Style {
    use ratatui::style::Modifier;
    let level = color_support();
    if level == ColorSupport::Mono {
        Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD)
    } else if active_theme() == ThemeId::Catppuccin {
        Style::default()
            .bg(color_at(Color::Rgb(35, 48, 71), level))
            .fg(palette().accent_focus)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default()
            .bg(palette().accent_info)
            .fg(palette().bg_base)
            .add_modifier(Modifier::BOLD)
    }
}

pub(crate) fn selected_button_style() -> Style {
    use ratatui::style::Modifier;
    if color_support() == ColorSupport::Mono {
        Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD)
    } else {
        Style::default()
            .bg(palette().focus_surface)
            .fg(palette().text_primary)
            .add_modifier(Modifier::BOLD)
    }
}

/// Text and focused button for an irreversible decision. A terminal with
/// its own palette supplies the contrast through reverse video.
pub(crate) fn destructive_styles() -> (Style, Style) {
    use ratatui::style::Modifier;
    let level = color_support();
    if level == ColorSupport::Mono || active_theme() == ThemeId::Terminal {
        let bold = Style::default().add_modifier(Modifier::BOLD);
        return (bold, bold.add_modifier(Modifier::REVERSED));
    }
    let (ink, background, foreground) = match level {
        ColorSupport::Ansi16 => (Color::LightRed, Color::Red, Color::White),
        ColorSupport::Ansi256 => (Color::Indexed(167), Color::Indexed(88), Color::Indexed(231)),
        _ => match active_theme() {
            ThemeId::Gruvbox => (
                Color::Rgb(196, 92, 82),
                Color::Rgb(108, 46, 40),
                Color::Rgb(245, 232, 230),
            ),
            ThemeId::Nord => (
                Color::Rgb(184, 101, 109),
                Color::Rgb(100, 52, 57),
                Color::Rgb(243, 232, 234),
            ),
            ThemeId::TokyoNight => (
                Color::Rgb(200, 100, 117),
                Color::Rgb(109, 48, 60),
                Color::Rgb(244, 232, 234),
            ),
            _ => (
                Color::Rgb(201, 103, 112),
                Color::Rgb(110, 49, 57),
                Color::Rgb(244, 230, 232),
            ),
        },
    };
    (
        Style::default().fg(ink),
        Style::default()
            .bg(background)
            .fg(foreground)
            .add_modifier(Modifier::BOLD),
    )
}

pub(crate) fn page_border() -> Style {
    let color = match active_theme() {
        ThemeId::Catppuccin => Color::Rgb(111, 154, 214),
        ThemeId::Gruvbox => Color::Rgb(131, 165, 152),
        ThemeId::Nord => Color::Rgb(129, 161, 193),
        ThemeId::TokyoNight => Color::Rgb(122, 162, 247),
        _ => return panel_border(),
    };
    Style::default().fg(color_at(color, color_support()))
}

pub(crate) fn page_warning() -> Style {
    let color = match active_theme() {
        ThemeId::Catppuccin => Color::Rgb(201, 157, 74),
        ThemeId::Gruvbox => Color::Rgb(207, 158, 60),
        ThemeId::Nord => Color::Rgb(207, 179, 118),
        ThemeId::TokyoNight => Color::Rgb(207, 163, 99),
        _ => return warning(),
    };
    Style::default().fg(color_at(color, color_support()))
}

pub(crate) fn inline_approval_choice_style(selected: bool) -> Style {
    use ratatui::style::Modifier;
    if color_support() == ColorSupport::Mono {
        if selected {
            Style::default().add_modifier(Modifier::UNDERLINED | Modifier::BOLD)
        } else {
            Style::default()
        }
    } else if selected {
        Style::default().bg(palette().focus_surface)
    } else {
        Style::default()
    }
}

pub(crate) fn dim_style() -> Style {
    use ratatui::style::Modifier;
    let style = Style::default().fg(palette().text_secondary);
    if color_support() == ColorSupport::Mono {
        style
    } else {
        style.add_modifier(Modifier::DIM)
    }
}

pub(crate) fn apply_backdrop_dim(
    buffer: &mut ratatui::buffer::Buffer,
    area: ratatui::layout::Rect,
    panel: ratatui::layout::Rect,
) {
    use ratatui::style::Modifier;
    if color_support() == ColorSupport::Mono {
        return;
    }
    for pos in area.positions() {
        if !panel.contains(pos) {
            buffer[pos].modifier.insert(Modifier::DIM);
        }
    }
}

pub(crate) fn success() -> Style {
    Style::default().fg(palette().accent_success)
}

pub(crate) fn warning() -> Style {
    Style::default().fg(palette().warning)
}

pub(crate) fn system() -> Style {
    Style::default().fg(palette().accent_system)
}

pub(crate) fn patch_applied() -> Style {
    if color_support() == ColorSupport::TrueColor && active_theme() == ThemeId::Catppuccin {
        Style::default().fg(Color::Rgb(108, 218, 175))
    } else {
        success()
    }
}

pub(crate) fn patch_badge(style: Style) -> Style {
    match (style.fg, ratcn_theme().surface) {
        (Some(Color::Rgb(r, g, b)), Color::Rgb(x, y, z)) => {
            let tint = |a: u8, b: u8| ((u16::from(a) + u16::from(b) * 3) / 4) as u8;
            style
                .bg(Color::Rgb(tint(r, x), tint(g, y), tint(b, z)))
                .bold()
        }
        _ => style.bold().reversed(),
    }
}

pub(crate) fn changes_surface() -> Style {
    if timeline_rail().is_none() {
        return Style::default();
    }
    let theme = ratcn_theme();
    match (theme.surface, palette().accent_success) {
        (Color::Rgb(r, g, b), Color::Rgb(x, y, z)) => {
            let tint = |a: u8, b: u8| ((u16::from(a) * 11 + u16::from(b)) / 12) as u8;
            Style::default().bg(Color::Rgb(tint(r, x), tint(g, y), tint(b, z)))
        }
        _ => panel_surface(),
    }
}

pub(crate) fn panel_surface() -> Style {
    Style::default().bg(ratcn_theme().surface)
}

fn mix_rgb(from: Option<Color>, toward: Option<Color>, percent: u16) -> Option<Color> {
    match (from?, toward?) {
        (base @ Color::Rgb(..), tint @ Color::Rgb(..)) => {
            Some(ratcn::color::dim(base, tint, percent))
        }
        _ => None,
    }
}

pub(crate) fn team_panel_fallback() -> Option<Style> {
    if active_theme() == ThemeId::Terminal {
        Some(Style::default().fg(Color::Reset).bg(Color::Reset))
    } else if color_support() == ColorSupport::Ansi16 {
        Some(panel_surface().fg(palette().text_primary))
    } else {
        None
    }
}

fn team_surface(accent: Style, percent: u16) -> Style {
    mix_rgb(panel_surface().bg, accent.fg, percent)
        .map_or_else(Style::default, |bg| Style::default().bg(bg))
}

pub(crate) fn team_capacity_surface(accent: Style) -> Style {
    team_surface(accent, 12)
}

pub(crate) fn team_group_surface(accent: Style) -> Style {
    team_surface(accent, 7)
}

pub(crate) fn team_resident_surface() -> Style {
    team_surface(info(), 6)
}

pub(crate) fn team_success(selected: bool) -> Style {
    let style = success();
    if selected && let Some(fg) = mix_rgb(style.fg, primary_text().fg, 40) {
        return style.fg(fg);
    }
    style
}

/// Secondary labels must stay legible against both the panel and the focus band.
pub(crate) fn panel_caption() -> Style {
    Style::default().fg(palette().tool_object)
}

pub(crate) fn panel_border() -> Style {
    Style::default().fg(palette().prompt_border)
}

pub(crate) fn panel_heading() -> Style {
    info().add_modifier(ratatui::style::Modifier::BOLD)
}

pub(crate) fn user_bubble_surface_style() -> Option<(Style, Style, Style)> {
    use ratatui::style::Modifier;

    if matches!(color_support(), ColorSupport::Mono | ColorSupport::Ansi16) {
        return None;
    }
    let theme = ratcn_theme();
    let base = Style::default().bg(theme.surface);
    let bold = base.add_modifier(Modifier::BOLD);
    Some((bold.fg(theme.primary), bold.fg(theme.foreground), base))
}

/// Three eighths of a cell (3 px on the 9 px WebGL grid). Font-based
/// renderers control glyph height and may leave gaps at larger line heights.
pub(crate) fn timeline_rail() -> Option<&'static str> {
    (color_support() >= ColorSupport::Ansi256
        && active_theme() != ThemeId::Terminal
        && crate::terminal_env::TerminalEnv::current().unicode)
        .then_some(GLYPHS.timeline_rail.unicode)
}

/// Fullscreen user message block styles: `(accent_left_bar, body_text, surface_fill)`.
/// Keeps theme accent left bar and surface background in color modes, and remains
/// clearly distinguishable via bold bar + bold text in `ColorSupport::Mono`.
pub(crate) fn user_block_styles(standard: bool) -> (Style, Style, Style) {
    use ratatui::style::Modifier;
    let level = color_support();
    if level == ColorSupport::Mono {
        return (
            Style::default().add_modifier(Modifier::BOLD),
            Style::default().add_modifier(Modifier::BOLD),
            Style::default(),
        );
    }
    let theme = ratcn_theme();
    let p = palette();
    let has_surface = level >= ColorSupport::Ansi256
        && active_theme() != ThemeId::Terminal
        && theme.surface != Color::Reset;
    let cat = standard && active_theme() == ThemeId::Catppuccin && has_surface;
    let fill = if cat {
        Style::default().bg(color_at(Color::Rgb(23, 29, 42), level))
    } else if has_surface {
        Style::default().bg(theme.surface)
    } else {
        Style::default()
    };
    let rail = if cat {
        color_at(Color::Rgb(176, 164, 223), level)
    } else {
        p.accent_user
    };
    let bar = fill.fg(rail).add_modifier(Modifier::BOLD);
    let text = fill.fg(if cat {
        color_at(Color::Rgb(244, 246, 250), level)
    } else {
        p.text_primary
    });
    let text = if standard && !cat {
        text.add_modifier(Modifier::BOLD)
    } else {
        text
    };
    (bar, text, fill)
}

/// Faint `✦` marker on a settled final assistant reply.
pub(crate) fn final_star_style() -> Style {
    Style::default().fg(palette().text_secondary)
}

/// Tool row action verb: bright and bold.
pub(crate) fn tool_verb_style() -> Style {
    use ratatui::style::Modifier;
    Style::default()
        .fg(palette().tool_action)
        .add_modifier(Modifier::BOLD)
}

/// Tool row object/target: secondary weight.
pub(crate) fn tool_object_style() -> Style {
    Style::default().fg(palette().tool_object)
}

/// Tool row normal result: weak/muted.
pub(crate) fn tool_result_style() -> Style {
    timeline_tone(Color::Rgb(149, 162, 184), palette().text_secondary)
}

pub(crate) fn prompt_code_style() -> Style {
    timeline_tone(Color::Rgb(156, 213, 198), palette().accent_success)
        .add_modifier(ratatui::style::Modifier::BOLD)
}

pub(crate) fn timeline_warning() -> Style {
    timeline_tone(Color::Rgb(238, 192, 137), palette().warning)
}

fn timeline_tone(cat: Color, fallback: Color) -> Style {
    let level = color_support();
    if active_theme() == ThemeId::Catppuccin && level >= ColorSupport::Ansi256 {
        Style::default().fg(color_at(cat, level))
    } else {
        Style::default().fg(fallback)
    }
}

pub(crate) fn failed_operation_styles() -> (Style, Style) {
    let level = color_support();
    if active_theme() == ThemeId::Catppuccin && level >= ColorSupport::Ansi256 {
        (
            Style::default().fg(color_at(Color::Rgb(255, 134, 139), level)),
            Style::default().bg(color_at(Color::Rgb(32, 25, 32), level)),
        )
    } else {
        (anomaly_bar_style(), Style::default())
    }
}

/// Anomaly left bar / badge: prominent in color and reversed+bold in Mono.
pub(crate) fn anomaly_bar_style() -> Style {
    error_badge_style()
}

/// Anomaly body/result text.
pub(crate) fn anomaly_text_style() -> Style {
    use ratatui::style::Modifier;
    if color_support() == ColorSupport::Mono {
        Style::default().add_modifier(Modifier::BOLD)
    } else {
        Style::default()
            .fg(palette().accent_error)
            .add_modifier(Modifier::BOLD)
    }
}

/// Diff `+N` / `−M` summary tones.
pub(crate) fn diff_add_style() -> Style {
    use ratatui::style::Modifier;
    if color_support() == ColorSupport::Mono {
        Style::default().add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(palette().accent_success)
    }
}

pub(crate) fn diff_del_style() -> Style {
    Style::default().fg(palette().accent_error)
}

/// Debug step divider rule.
pub(crate) fn step_rule_style() -> Style {
    Style::default().fg(palette().text_secondary)
}

pub(crate) fn style_sheet(buffer: &mut ratatui::buffer::Buffer, area: ratatui::layout::Rect) {
    let theme = ratcn_theme();
    for position in area.positions() {
        let cell = &mut buffer[position];
        if cell.bg == Color::Reset {
            cell.bg = theme.surface;
        }
        if cell.fg == Color::Reset {
            cell.fg = theme.foreground;
        }
    }
}

pub(crate) fn composer_chrome(focused: bool) -> (Style, Style) {
    let palette = palette();
    let color = if focused {
        palette.prompt_border_active
    } else {
        palette.prompt_border
    };
    (
        Style::default().fg(color),
        Style::default().fg(palette.prompt_arrow),
    )
}

/// Label tone before the separate selection band is applied.
pub(crate) fn picker_label(selected: bool) -> Style {
    if selected { info() } else { primary_text() }
}

pub(crate) fn picker_section_heading() -> Style {
    Style::default()
        .fg(palette().gray)
        .add_modifier(ratatui::style::Modifier::BOLD)
}

pub fn muted() -> Style {
    Style::default().fg(ratcn_theme().muted_foreground)
}

pub fn hover_style() -> Style {
    use ratatui::style::Modifier;
    if matches!(color_support(), ColorSupport::Ansi16 | ColorSupport::Mono)
        || active_theme() == ThemeId::Terminal
    {
        Style::default().add_modifier(Modifier::UNDERLINED)
    } else {
        Style::default().bg(ratcn_theme().secondary)
    }
}

pub(crate) fn sheet_hover_style() -> Style {
    hover_style()
}

pub(crate) fn current_choice_name() -> Style {
    let style = if active_theme() == ThemeId::Nord {
        Style::default().fg(color_at(Color::Rgb(171, 196, 150), color_support()))
    } else {
        success()
    };
    style.add_modifier(ratatui::style::Modifier::BOLD)
}

pub fn init() {
    let level = color_support();
    xai_grok_markdown::set_polarity_safe_syntax(level != ColorSupport::Mono);
    let cap = if level == ColorSupport::Mono {
        xai_grok_markdown::ColorLevel::None
    } else {
        xai_grok_markdown::ColorLevel::Basic
    };
    xai_grok_markdown::set_color_level_cap(cap);
}

pub fn palette() -> &'static Palette {
    static PALETTES: OnceLock<[Palette; 7]> = OnceLock::new();
    let palettes = PALETTES.get_or_init(|| {
        ThemeId::ALL.map(|theme| {
            let _theme = ThemeOverride::new(theme);
            Palette::at(color_support())
        })
    });
    &palettes[active_theme() as usize]
}

pub fn color_support() -> ColorSupport {
    static SUPPORT: OnceLock<ColorSupport> = OnceLock::new();
    *SUPPORT.get_or_init(ColorSupport::detect)
}

/// The embedded terminal uses the application's own SGR colors and virtual
/// palette. The surrounding controls use the TUI theme like other views.
pub(crate) fn user_terminal_color(
    color: alacritty_terminal::vte::ansi::Color,
    colors: &alacritty_terminal::term::color::Colors,
) -> Color {
    use alacritty_terminal::vte::ansi;

    match color {
        ansi::Color::Spec(rgb) => Color::Rgb(rgb.r, rgb.g, rgb.b),
        ansi::Color::Indexed(index) => match colors[index as usize] {
            Some(rgb) => Color::Rgb(rgb.r, rgb.g, rgb.b),
            None => Color::Indexed(index),
        },
        ansi::Color::Named(named) => match colors[named] {
            Some(rgb) => Color::Rgb(rgb.r, rgb.g, rgb.b),
            None if (named as usize) < 16 => Color::Indexed(named as u8),
            None => Color::Reset,
        },
    }
}

pub fn selection_row_style() -> Style {
    selection_row_style_at(color_support())
}

pub fn selection_row_style_at(level: ColorSupport) -> Style {
    let style = Style::default().bg(selection_row_bg_at(level));
    if matches!(level, ColorSupport::Mono | ColorSupport::Ansi16)
        || active_theme() == ThemeId::Terminal
    {
        style.add_modifier(ratatui::style::Modifier::REVERSED)
    } else {
        style
    }
}

pub fn selection_primary_fg_at(level: ColorSupport) -> Color {
    theme_at(active_theme(), level).foreground
}

pub fn selection_secondary_fg_at(level: ColorSupport) -> Color {
    let theme = theme_at(active_theme(), level);
    selection_fg_at(level, Some(theme.muted_foreground))
}

pub fn selection_fg_at(level: ColorSupport, fg: Option<Color>) -> Color {
    let theme = theme_at(active_theme(), level);
    let color = match fg {
        Some(Color::Gray | Color::DarkGray) => Some(theme.muted_foreground),
        color => color,
    };
    color
        .filter(|&color| displayed_contrast(color, theme.field).is_some_and(|value| value >= 4.5))
        .unwrap_or(theme.foreground)
}

pub fn selection_primary_fg() -> Color {
    selection_primary_fg_at(color_support())
}

pub fn selection_secondary_fg() -> Color {
    selection_secondary_fg_at(color_support())
}

pub fn selection_fg(fg: Option<Color>) -> Color {
    selection_fg_at(color_support(), fg)
}

pub fn is_selection_foreground(fg: Color) -> bool {
    selection_fg(Some(fg)) == fg
}

pub fn selection_row_bg() -> Color {
    selection_row_bg_at(color_support())
}

pub fn selection_row_bg_at(level: ColorSupport) -> Color {
    theme_at(active_theme(), level).field
}

//
// 唯一映射处：`GlyphSet` 的每个字段一对值（Unicode 形 / ASCII 形）。探测
// 来自 `terminal_env::TerminalEnv::unicode`（UTF-8 locale 简表，spec §2.5
// 「探测 Unicode 支持或按 TERM 简表」）。渲染面按需取 [`glyphs()`]；
// 载荷面（i18n 文案、grok 原文照抄的英文键）不走降级 —— 只降级「渲染
// glyph」，不降级文本内容。

/// glyph 对（Unicode → ASCII）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Glyph {
    pub unicode: &'static str,
    pub ascii: &'static str,
}

impl Glyph {
    /// 按支持位取形。
    pub const fn for_unicode(self, unicode: bool) -> &'static str {
        if unicode { self.unicode } else { self.ascii }
    }
}

/// 全部降级对（单一声明处）。新增渲染 glyph 必须入表。
pub struct GlyphSet {
    /// Composer 前缀 ❯（spec §3d）。
    pub prompt_arrow: Glyph,
    /// 菜单/列表选中标记 ▸。
    /// 圆点/进度符 ●。
    pub bullet: Glyph,
    /// 运行中 ◐。
    pub spinner: Glyph,
    /// 警示 ⚠。
    pub warn: Glyph,
    /// 成功 ✓。
    pub ok: Glyph,
    /// 失败 ✗。
    pub err: Glyph,
    /// 后台任务 ◎。
    pub work: Glyph,
    /// 右指示 ▶。
    pub play: Glyph,
    /// 时间线选中行左侧焦点条 ▎（Grok `glyphs::selection_bar`）。
    pub selection_bar: Glyph,
    pub timeline_notice: Glyph,
    pub timeline_context: Glyph,
    pub timeline_route: Glyph,
    pub timeline_lifecycle: Glyph,
    pub timeline_unknown: Glyph,
    pub timeline_anchor: Glyph,
    pub compacted: Glyph,
    pub compaction_failed: Glyph,
    pub timeline_rail: Glyph,
    /// 提问卡标题左侧静态强调线 ┃（Grok `question_view` accent bar）。
    pub question_accent: Glyph,
    /// 助手最终回复淡 ✦ 标记。
    pub final_star: Glyph,
}

/// 常量表（字段顺序即文档）。ASCII 形取同义 ASCII 字符（spec §2.5 例：
/// ❯→>、▶→>、●→*）。
pub const GLYPHS: GlyphSet = GlyphSet {
    prompt_arrow: Glyph {
        unicode: "❯",
        ascii: ">",
    },
    bullet: Glyph {
        unicode: "●",
        ascii: "*",
    },
    spinner: Glyph {
        unicode: "◐",
        ascii: "-",
    },
    warn: Glyph {
        unicode: "!",
        ascii: "!",
    },
    ok: Glyph {
        unicode: "✓",
        ascii: "+",
    },
    err: Glyph {
        unicode: "✗",
        ascii: "x",
    },
    work: Glyph {
        unicode: "◎",
        ascii: "o",
    },
    play: Glyph {
        unicode: "▶",
        ascii: ">",
    },
    timeline_notice: Glyph {
        unicode: "↳",
        ascii: "<",
    },
    timeline_context: Glyph {
        unicode: "¦",
        ascii: "#",
    },
    timeline_route: Glyph {
        unicode: "⇄",
        ascii: "@",
    },
    timeline_lifecycle: Glyph {
        unicode: "◦",
        ascii: ",",
    },
    timeline_unknown: Glyph {
        unicode: "◌",
        ascii: "^",
    },
    timeline_anchor: Glyph {
        unicode: "◊",
        ascii: "/",
    },
    compacted: Glyph {
        unicode: "◇",
        ascii: "/",
    },
    compaction_failed: Glyph {
        unicode: "×",
        ascii: "x",
    },
    timeline_rail: Glyph {
        unicode: "▍",
        ascii: "|",
    },
    selection_bar: Glyph {
        unicode: "▎",
        ascii: "|",
    },
    question_accent: Glyph {
        unicode: "┃",
        ascii: "|",
    },
    final_star: Glyph {
        unicode: "✦",
        ascii: "*",
    },
};

pub(crate) fn single_cell(which: fn(&GlyphSet) -> &Glyph) -> &'static str {
    let value = glyph(which);
    if unicode_width::UnicodeWidthStr::width(value) == 1 {
        value
    } else {
        which(&GLYPHS).ascii
    }
}

/// 进程缓存 glyph 集（探测稳定，与 palette 同一 OnceLock 约定）。
pub fn glyphs() -> &'static GlyphSet {
    &GLYPHS
}

/// 便捷取形：按当前环境 Unicode 支持位返回该 glyph 的对应形态。
pub fn glyph(which: fn(&GlyphSet) -> &Glyph) -> &'static str {
    which(&GLYPHS).for_unicode(crate::terminal_env::TerminalEnv::current().unicode)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn team_styles_preserve_terminal_colors_and_selected_success() {
        for color in [Color::Reset, Color::Indexed(34), Color::Green] {
            let accent = Style::default().fg(color);
            assert_eq!(team_capacity_surface(accent), Style::default());
            assert_eq!(team_group_surface(accent), Style::default());
        }
        assert_eq!(team_success(false), success());
        match (success().fg, primary_text().fg) {
            (Some(fg @ Color::Rgb(..)), Some(text @ Color::Rgb(..))) => {
                assert_eq!(
                    team_success(true),
                    success().fg(ratcn::color::dim(fg, text, 40))
                );
            }
            _ => assert_eq!(team_success(true), success()),
        }
    }

    #[test]
    fn toast_text_keeps_contrast_after_palette_quantization() {
        for level in [ColorSupport::TrueColor, ColorSupport::Ansi256] {
            for id in ThemeId::ALL {
                let palette = toast_palette_at(id, level);
                let accents = [
                    palette.success,
                    palette.error,
                    palette.warning,
                    palette.info,
                ];
                let text = accents.map(|accent| accent.text);
                if id == ThemeId::Terminal {
                    assert_eq!(palette.raised, Color::Reset);
                    assert_eq!(palette.foreground, Color::Reset);
                    assert_eq!(text, [Color::Reset; 4]);
                    assert!(
                        accents
                            .iter()
                            .all(|accent| accent.decoration != Color::Reset)
                    );
                    continue;
                }
                for foreground in [palette.foreground].into_iter().chain(text) {
                    assert!(match level {
                        ColorSupport::TrueColor => matches!(foreground, Color::Rgb(..)),
                        ColorSupport::Ansi256 => matches!(foreground, Color::Indexed(16..=255)),
                        _ => unreachable!(),
                    });
                    assert!(
                        displayed_contrast(foreground, palette.raised).unwrap() >= 4.5,
                        "{id:?} {level:?}: {foreground:?} on {:?}",
                        palette.raised,
                    );
                }
                for accent in accents {
                    if displayed_contrast(accent.decoration, palette.raised).unwrap() >= 4.5 {
                        assert_eq!(accent.text, accent.decoration, "{id:?} {level:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn toast_text_keeps_lower_color_depths() {
        for id in ThemeId::ALL {
            for level in [ColorSupport::Ansi16, ColorSupport::Mono] {
                let palette = toast_palette_at(id, level);
                for accent in [
                    palette.success,
                    palette.error,
                    palette.warning,
                    palette.info,
                ] {
                    assert_eq!(accent.text, accent.decoration);
                    if level == ColorSupport::Mono {
                        assert_eq!(accent.text, Color::Reset);
                    } else {
                        assert!(ANSI_COLORS.contains(&accent.text));
                    }
                }
                if level == ColorSupport::Mono {
                    assert_eq!(palette.raised, Color::Reset);
                    assert_eq!(palette.foreground, Color::Reset);
                }
            }
        }
    }

    #[test]
    fn preset_changes_semantic_roles_and_restores_the_previous_frame() {
        let before = palette();
        {
            let _theme = ThemeOverride::new(ThemeId::Gruvbox);
            if color_support() >= ColorSupport::Ansi256 {
                assert_ne!(palette().accent_info, before.accent_info);
            }
        }
        assert_eq!(palette(), before);
    }

    #[test]
    fn mono_adaptation_removes_faint_text_and_keeps_focus_and_emphasis() {
        use ratatui::{buffer::Buffer, layout::Rect, style::Modifier};
        let area = Rect::new(0, 0, 1, 1);
        let mut buffer = Buffer::empty(area);
        let emphasis = Modifier::BOLD | Modifier::REVERSED;
        buffer[(0, 0)].modifier = emphasis | Modifier::DIM;
        adapt_buffer(&mut buffer, area);
        let cell = &buffer[(0, 0)];
        assert!(cell.modifier.contains(emphasis));
        assert_eq!(
            cell.modifier.contains(Modifier::DIM),
            color_support() != ColorSupport::Mono
        );
    }

    #[test]
    fn mono_theme_keeps_the_selection_marker_without_color() {
        let style = selection_row_style_at(ColorSupport::Mono);
        assert_eq!(style.bg, Some(Color::Reset));
        assert_eq!(selection_primary_fg_at(ColorSupport::Mono), Color::Reset);
    }

    fn production_source(text: &str) -> String {
        let lines: Vec<&str> = text.lines().collect();
        let mut out = String::new();
        let mut i = 0;
        while i < lines.len() {
            if lines[i].trim() == "#[cfg(test)]" {
                let mut item = i + 1;
                while item < lines.len()
                    && (lines[item].trim().is_empty() || lines[item].trim_start().starts_with("#["))
                {
                    item += 1;
                }
                let head = lines.get(item).map_or("", |line| line.trim_start());
                let is_use = head.starts_with("use ") || head.contains(" use ");
                let is_block =
                    head.contains("mod ") || head.contains("fn ") || head.contains("impl ");
                let mut end = item + 1;
                if is_block {
                    let mut depth = 0i32;
                    let mut started = false;
                    while end <= lines.len() {
                        let line = lines[end - 1];
                        for ch in line.chars() {
                            if ch == '{' {
                                depth += 1;
                                started = true;
                            } else if ch == '}' {
                                depth -= 1;
                            }
                        }
                        if (started && depth <= 0) || (!started && line.trim_end().ends_with(';')) {
                            break;
                        }
                        end += 1;
                    }
                }
                let _ = is_use;
                i = end.min(lines.len());
                continue;
            }
            out.push_str(lines[i]);
            out.push('\n');
            i += 1;
        }
        out
    }

    #[test]
    fn guard_keeps_production_after_early_test_items() {
        let text = "#[cfg(test)]\nuse foo::Bar;\nfn prod() { use x::Color; let _ = Color::Cyan; }\n#[cfg(test)]\nmod tests { fn t() { let _ = Color::Red; } }";
        let production = production_source(text);
        assert!(production.contains("Color::Cyan"));
        assert!(!production.contains("mod tests"));
        assert!(!production.contains("Color::Red"));

        // Regression for the original guard blind spot: files with an early
        // `#[cfg(test)] use` must still expose their production tail.
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let frame =
            std::fs::read_to_string(root.join("render/frame/timeline.rs")).expect("frame source");
        assert!(production_source(&frame).contains("pub fn render_fullscreen_scrollbar"));
        let login = std::fs::read_to_string(root.join("login_picker.rs")).expect("login source");
        assert!(production_source(&login).contains("fn login_row_style"));
    }

    /// Production UI colors must go through this palette seam. `theme.rs` is
    /// the owner, `widgets.rs`'s `anstyle_named` is a conversion table, and
    /// test items are excluded by `production_source`.
    #[test]
    fn production_named_colors_do_not_bypass_the_palette() {
        fn visit(dir: &std::path::Path, hits: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).expect("src dir") {
                let path = entry.expect("dir entry").path();
                if path.is_dir() {
                    visit(&path, hits);
                    continue;
                }
                if path.extension().and_then(|e| e.to_str()) != Some("rs") {
                    continue;
                }
                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if matches!(name, "theme.rs" | "tests.rs" | "widgets.rs") {
                    continue;
                }
                let text = std::fs::read_to_string(&path).expect("source");
                let production = production_source(&text);
                for (line_no, line) in production.lines().enumerate() {
                    let trimmed = line.trim_start();
                    if trimmed.starts_with("//") {
                        continue;
                    }
                    for color in [
                        "Color::Black",
                        "Color::DarkGray",
                        "Color::Gray",
                        "Color::Rgb",
                        "Color::Indexed",
                        "Color::Red",
                        "Color::Green",
                        "Color::Yellow",
                        "Color::Blue",
                        "Color::Magenta",
                        "Color::Cyan",
                        "Color::White",
                        "Color::LightRed",
                        "Color::LightGreen",
                        "Color::LightYellow",
                        "Color::LightBlue",
                        "Color::LightMagenta",
                        "Color::LightCyan",
                    ] {
                        if line.contains(color) {
                            hits.push(format!("{}:{}: {color}", path.display(), line_no + 1));
                        }
                    }
                }
            }
        }

        let mut hits = Vec::new();
        visit(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut hits,
        );
        assert!(
            hits.is_empty(),
            "production named colors bypass theme::palette(): {hits:#?}"
        );
    }

    #[test]
    fn detect_from_matrix_covers_all_four_levels() {
        use ColorSupport::{Ansi16, Ansi256, Mono, TrueColor};
        let d = ColorSupport::detect_from;
        assert_eq!(
            d(Some("1"), Some("truecolor"), Some("xterm-256color")),
            Mono
        );
        assert_eq!(
            d(Some(""), Some("truecolor"), Some("xterm-256color")),
            TrueColor
        );
        assert_eq!(d(None, Some("24bit"), None), TrueColor);
        assert_eq!(d(None, Some("yes"), Some("xterm-256color")), Ansi256);
        assert_eq!(d(None, None, Some("xterm")), Ansi16);
        assert_eq!(d(None, None, Some("screen")), Ansi16);
        assert_eq!(d(None, None, Some("linux")), Ansi16);
        assert_eq!(d(None, None, Some("xterm-color")), Ansi16);
        assert_eq!(d(None, None, Some("VT100")), Ansi16);
        assert_eq!(d(None, None, Some("dumb")), TrueColor);
        assert_eq!(d(None, None, Some("xterm-kitty")), TrueColor);
        assert_eq!(d(None, None, Some("")), TrueColor);
        assert_eq!(d(None, None, None), TrueColor);
    }

    #[test]
    fn detect_matches_ambient_priority_contract() {
        use ColorSupport::{Ansi16, Ansi256, Mono, TrueColor};
        let env = |key: &str| std::env::var(key).ok();
        let no_color = env("NO_COLOR").filter(|value| !value.is_empty());
        let colorterm = env("COLORTERM").map(|value| value.to_ascii_lowercase());
        let term = env("TERM").map(|value| value.to_ascii_lowercase());
        let detected = ColorSupport::detect();
        if no_color.is_some() {
            assert_eq!(detected, Mono, "NO_COLOR has priority");
        } else if colorterm
            .as_deref()
            .is_some_and(|value| matches!(value, "truecolor" | "24bit"))
        {
            assert_eq!(detected, TrueColor, "COLORTERM=truecolor");
        } else if term
            .as_deref()
            .is_some_and(|value| value.contains("256color"))
        {
            assert_eq!(detected, Ansi256, "TERM=*256color");
        } else if term.as_deref().is_some_and(|value| {
            matches!(
                value,
                "xterm" | "screen" | "linux" | "ansi" | "vt100" | "vt220" | "rxvt" | "konsole"
            ) || value.ends_with("color")
        }) {
            assert_eq!(detected, Ansi16, "16-colour TERM family");
        } else {
            assert_eq!(detected, TrueColor, "safe fallback");
        }
    }

    #[test]
    fn glyph_table_pairs_and_ascii_width() {
        let pairs = [
            GLYPHS.prompt_arrow,
            GLYPHS.bullet,
            GLYPHS.spinner,
            GLYPHS.warn,
            GLYPHS.ok,
            GLYPHS.err,
            GLYPHS.work,
            GLYPHS.play,
            GLYPHS.selection_bar,
            GLYPHS.timeline_notice,
            GLYPHS.timeline_context,
            GLYPHS.timeline_route,
            GLYPHS.timeline_lifecycle,
            GLYPHS.timeline_unknown,
            GLYPHS.timeline_anchor,
            GLYPHS.compacted,
            GLYPHS.compaction_failed,
            GLYPHS.timeline_rail,
        ];
        for g in pairs {
            assert!(!g.unicode.is_empty() && !g.ascii.is_empty());
            assert_eq!(unicode_width::UnicodeWidthStr::width(g.unicode), 1);
            assert_eq!(g.unicode.chars().count(), 1);
            assert_eq!(g.ascii.chars().count(), 1);
            assert!(g.ascii.chars().all(|c| c.is_ascii()));
            assert_eq!(g.for_unicode(true), g.unicode);
            assert_eq!(g.for_unicode(false), g.ascii);
        }
        assert_eq!(GLYPHS.prompt_arrow.ascii, ">");
        assert_eq!(GLYPHS.play.ascii, ">");
        assert_eq!(GLYPHS.bullet.ascii, "*");
        // The warning face is a plain terminal `!` on every charset: the
        // product no longer ships an emoji-presentation warning glyph.
        assert_eq!(GLYPHS.warn.unicode, "!");
        assert_eq!(GLYPHS.warn.ascii, "!");
    }
}
