use ratatui::text::Line;
use xai_grok_markdown::{StreamingMarkdownRenderer, Syntect};

use crate::tui::md_style;

/// Live thinking block: replace-semantics projection, expanded by default
/// (settle-commit decision, Grok default). no longer binds a Tab toggle to
/// this block (Tab is Fullscreen Composer/Timeline focus); at settle the full
/// reasoning commits into the native scrollback above the answer.
pub(crate) struct LiveThinking {
    pub(crate) renderer: StreamingMarkdownRenderer,
    pub(crate) active: bool,
    pub(crate) collapsed: bool,
}

impl LiveThinking {
    pub(crate) fn new() -> Self {
        Self {
            renderer: StreamingMarkdownRenderer::new(md_style(), true),
            active: false,
            collapsed: false,
        }
    }

    pub(crate) fn set_projection(&mut self, text: &str, syntect: &Syntect) {
        self.renderer.clear();
        // Keep Thinking on the same full-render path as the committed
        // snapshot so the live viewport does not jump when the turn settles.
        self.renderer.push(text);
        self.renderer.finish(Some(syntect));
        self.active = true;
    }

    pub(crate) fn view_lines(&self) -> Vec<Line<'static>> {
        self.renderer
            .view()
            .lines
            .iter()
            .map(|line| {
                let mut line = line.clone();
                line.spans = line
                    .spans
                    .into_iter()
                    .map(crate::tui::widgets::thinking_span)
                    .collect();
                line
            })
            .collect()
    }

    pub(crate) fn line_count(&self) -> usize {
        let rendered = self.renderer.view().lines.to_vec();
        let joined: String = rendered
            .iter()
            .map(|l| l.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        joined.lines().count().max(1)
    }

    pub(crate) fn reset(&mut self) {
        self.renderer.clear();
        self.active = false;
        // Each new turn starts from the settled default (EXPANDED —
        // settle-commit decision); any collapse is transient per turn.
        self.collapsed = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Live thinking uses the same depth-dependent role as committed thinking.
    #[test]
    fn live_thinking_lines_use_the_terminal_role_with_dim() {
        let mut live = LiveThinking::new();
        live.set_projection("live reasoning", crate::tui::widgets::theme());
        let lines = live.view_lines();
        let span = lines
            .iter()
            .flat_map(|line| line.spans.iter())
            .find(|span| span.content.contains("live reasoning"))
            .expect("live reasoning span");
        assert_eq!(
            span.style.fg,
            Some(crate::theme::palette().thinking),
            "live thinking uses the thinking role"
        );
        assert_eq!(
            span.style
                .add_modifier
                .contains(ratatui::style::Modifier::DIM),
            matches!(
                crate::theme::color_support(),
                crate::theme::ColorSupport::Ansi16 | crate::theme::ColorSupport::Mono
            )
        );
    }
}
