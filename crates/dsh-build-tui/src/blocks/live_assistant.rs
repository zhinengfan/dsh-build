use ratatui::text::Line;
use xai_grok_markdown::{StreamingMarkdownRenderer, Syntect};

use crate::tui::md_style;

pub(crate) struct LiveAssistant {
    pub(crate) renderer: StreamingMarkdownRenderer,
    pub(crate) active: bool,
}

impl LiveAssistant {
    pub(crate) fn new() -> Self {
        Self {
            renderer: StreamingMarkdownRenderer::new(md_style(), true),
            active: false,
        }
    }

    /// Replace-semantics projection (see module docs): clear + push the full
    /// text, so delta coalescing is lossless. `finish` intentionally uses the
    /// same full Markdown pass as the settled scrollback path: the live tail
    /// must not jump from a streaming/plain interpretation to a differently
    /// laid-out committed table, fence, or link when the turn settles.
    pub(crate) fn set_projection(&mut self, text: &str, syntect: &Syntect) {
        self.renderer.clear();
        self.renderer.push(text);
        self.renderer.finish(Some(syntect));
        self.active = true;
    }

    pub(crate) fn view_lines(&self) -> Vec<Line<'static>> {
        self.renderer.view().lines.to_vec()
    }

    pub(crate) fn reset(&mut self) {
        self.renderer.clear();
        self.active = false;
    }
}
