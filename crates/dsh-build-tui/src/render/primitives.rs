//! Shared text rows for pickers and modal sheets.

use ratatui::text::{Line, Span};

use crate::theme;

/// Footer, empty-state, or loading copy whose prominence comes from DIM.
pub(crate) fn muted_line(text: impl Into<String>) -> Line<'static> {
    Line::from(Span::styled(text.into(), theme::muted()))
}

pub(crate) fn section_heading(text: &str) -> Line<'static> {
    Line::from(Span::styled(
        text.to_owned(),
        theme::picker_section_heading(),
    ))
}

/// A detail row with a padded, muted label and the original value.
pub(crate) fn detail_field(label: &str, value: impl Into<String>) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!("  {label}  "), theme::muted()),
        Span::styled(value.into(), theme::primary_text()),
    ])
}
