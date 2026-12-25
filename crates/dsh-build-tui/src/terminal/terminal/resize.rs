use ratatui::Viewport;
use ratatui::backend::Backend;
use ratatui::layout::Rect;

use super::Terminal;

impl<B: Backend> Terminal<B> {
    /// Resizes the viewport while preserving the product's inline anchor.
    pub fn resize(&mut self, area: Rect) -> Result<(), B::Error> {
        let next_area = match self.viewport {
            // DELTA-D03 (Grok): full-height inline is the product's Fullscreen.
            Viewport::Inline(_)
                if self.viewport_area.y == 0
                    && self.viewport_area.height >= self.last_known_area.height =>
            {
                area
            }
            // DELTA-D04 (dsh-build): keep committed rows out of the clear region,
            // even when the backend reports different sizes across screen modes.
            Viewport::Inline(_) => {
                let height = self.viewport_area.height.min(area.height);
                Rect::new(0, area.height.saturating_sub(height), area.width, height)
            }
            Viewport::Fixed(_) | Viewport::Fullscreen => area,
        };
        self.set_viewport_area(next_area);
        self.clear()?;
        self.last_known_area = area;
        Ok(())
    }

    pub fn autoresize(&mut self) -> Result<(), B::Error> {
        // fixed viewports do not get autoresized
        if matches!(self.viewport, Viewport::Fullscreen | Viewport::Inline(_)) {
            let area = self.size()?.into();
            if area != self.last_known_area {
                self.resize(area)?;
            }
        }
        Ok(())
    }

    // DELTA-D06 (Grok): the product moves the inline viewport around commits.
    pub fn viewport_area(&self) -> Rect {
        self.viewport_area
    }

    pub fn last_known_area(&self) -> Rect {
        self.last_known_area
    }

    pub fn set_viewport_area(&mut self, area: Rect) {
        self.buffers[self.current].resize(area);
        self.buffers[1 - self.current].resize(area);
        self.viewport_area = area;
    }
}
