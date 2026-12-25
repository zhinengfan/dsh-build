use dsh_build_tui::theme::{ColorSupport, color_support, palette};
use ratatui::{
    buffer::Buffer,
    style::{Color, Modifier},
};

/// Match the complete label and style of a Catppuccin tab at this terminal depth.
pub fn assert_tab(frame: &Buffer, label: &str, selected: bool) {
    let level = color_support();
    let p = palette();
    let active_bg = match level {
        ColorSupport::TrueColor => Color::Rgb(35, 48, 71),
        ColorSupport::Ansi256 => Color::Indexed(236),
        ColorSupport::Ansi16 => Color::Blue,
        ColorSupport::Mono => Color::Reset,
    };
    let (fg, bg) = if selected {
        (p.accent_focus, active_bg)
    } else {
        (p.tool_object, p.surface)
    };
    let mut found = false;
    for row in frame.content.chunks(usize::from(frame.area.width)) {
        let glyphs: Vec<_> = row
            .iter()
            .filter(|cell| !cell.symbol().trim().is_empty())
            .collect();
        for cells in glyphs.windows(label.chars().count()) {
            if cells.iter().map(|cell| cell.symbol()).collect::<String>() != label {
                continue;
            }
            found = true;
            if cells.iter().all(|cell| {
                cell.modifier.contains(Modifier::BOLD) == selected
                    && cell.modifier.contains(Modifier::REVERSED)
                        == (selected && level == ColorSupport::Mono)
                    && cell.fg == fg
                    && cell.bg == bg
            }) {
                return;
            }
        }
    }
    panic!("tab {label:?} selected={selected}, depth={level:?}, label present={found}");
}
