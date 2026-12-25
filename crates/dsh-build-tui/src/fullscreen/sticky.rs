//! Sticky prompt-header math adapted from xai-grok-pager
//! `scrollback/sticky.rs`, pinned source `2bdd1d6a`.
//!
//! The math is deliberately 1D and renderer-free: each user prompt is a
//! section header described by its virtual row and its content height (the
//! painted rows without the block's blank vpads). `compute_sticky_layout`
//! decides what the top strip must show once the prompt scrolls past:
//!
//! - **pinned**: the last prompt scrolled past shows its first displayable
//!   content line(s) at the top. The strip height shrinks 1:1 with the
//!   scroll-past distance and ends at exactly one content line.
//! - **pushed**: the next prompt approaches and takes the strip rows over; the
//!   outgoing header loses rows from the bottom while the next prompt stays
//!   inline at its scroll position.
//!
//! DSH adaptation: the strip is one line of the
//! original message, never Grok's fixed-height collapsed block. Every user
//! prompt pins — including an expanded one — and no separator gap row is
//! rendered below the pinned line. Grok's `sticky` flag and its "expanded is
//! never sticky" exemption therefore do not exist here; the pinned line count
//! comes from the prompt's current display state and is clamped to one line at
//! scroll positions beyond that state's content height.

/// Rendered prompt in the sticky strip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RenderedPrompt {
    pub entry_idx: usize,
    /// Content rows the strip should paint, from the prompt's first displayable
    /// line downward (1..=prompt content height).
    pub render_height: u16,
}

/// Result of the sticky computation for one viewport.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct StickyHeaderLayout {
    /// Outgoing header as the next prompt reaches the strip (first rows only).
    pub pushed: Option<RenderedPrompt>,
    /// Main pinned header (1..=prompt content height, one line at the end).
    pub pinned: Option<RenderedPrompt>,
}

impl StickyHeaderLayout {
    /// Painted strip rows. No gap row is ever added: the pinned line is the
    /// whole header, so content follows immediately below it.
    pub(crate) fn header_screen_rows(&self) -> u16 {
        self.pushed.map_or(0, |p| p.render_height) + self.pinned.map_or(0, |p| p.render_height)
    }
}

/// One user prompt as a sticky section header.
///
/// `full_height` is the number of painted content rows under the prompt's
/// **current** display mode, excluding the block's blank vpads (collapsed → up
/// to three content rows; expanded → the full body). The pinned strip shrinks
/// from it to one row; it is never padded back up to a minimum.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PromptDescriptor {
    pub entry_idx: usize,
    pub y_virtual: usize,
    pub full_height: u16,
}

/// Prompts must be sorted by `y_virtual` ascending.
pub(crate) fn compute_sticky_layout(
    scroll_offset: usize,
    viewport_height: u16,
    prompts: &[PromptDescriptor],
) -> StickyHeaderLayout {
    if prompts.is_empty() || scroll_offset == 0 || viewport_height == 0 {
        return StickyHeaderLayout::default();
    }
    let Some(pinned_idx) = prompts
        .iter()
        .rposition(|prompt| prompt.y_virtual < scroll_offset)
    else {
        return StickyHeaderLayout::default();
    };
    let Some(pinned_prompt) = prompts.get(pinned_idx) else {
        return StickyHeaderLayout::default();
    };
    let render_height = calculate_render_height(pinned_prompt, scroll_offset, viewport_height);

    // The next prompt stays inline while it is farther than the current strip
    // height; once it reaches the strip it takes the top rows over. The strip
    // has no trailing gap, so the threshold is the strip's own height.
    let next_row = prompts
        .get(pinned_idx + 1)
        .map(|next| next.y_virtual.saturating_sub(scroll_offset))
        .filter(|&row| row <= render_height as usize);

    match next_row {
        Some(0) => StickyHeaderLayout::default(),
        Some(next_row) => StickyHeaderLayout {
            pushed: Some(RenderedPrompt {
                entry_idx: pinned_prompt.entry_idx,
                render_height: next_row as u16,
            }),
            pinned: None,
        },
        None => StickyHeaderLayout {
            pushed: None,
            pinned: Some(RenderedPrompt {
                entry_idx: pinned_prompt.entry_idx,
                render_height,
            }),
        },
    }
}

fn calculate_render_height(
    prompt: &PromptDescriptor,
    scroll_offset: usize,
    viewport_height: u16,
) -> u16 {
    let scroll_past = scroll_offset
        .saturating_sub(prompt.y_virtual)
        .min(u16::MAX as usize) as u16;
    prompt
        .full_height
        .max(1)
        .saturating_sub(scroll_past)
        .max(1)
        .min(viewport_height)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prompts(specs: &[(usize, u16)]) -> Vec<PromptDescriptor> {
        specs
            .iter()
            .enumerate()
            .map(|(idx, &(y_virtual, height))| PromptDescriptor {
                entry_idx: idx,
                y_virtual,
                full_height: height,
            })
            .collect()
    }

    #[test]
    fn no_prompts_or_no_scroll_has_no_header() {
        assert_eq!(
            compute_sticky_layout(10, 24, &[]),
            StickyHeaderLayout::default()
        );
        assert_eq!(
            compute_sticky_layout(0, 24, &prompts(&[(0, 5)])),
            StickyHeaderLayout::default()
        );
        assert_eq!(
            compute_sticky_layout(10, 0, &prompts(&[(0, 5)])),
            StickyHeaderLayout::default()
        );
    }

    #[test]
    fn not_scrolled_past_any_prompt_has_no_header() {
        assert_eq!(
            compute_sticky_layout(4, 24, &prompts(&[(4, 5), (20, 5)])),
            StickyHeaderLayout::default(),
            "a prompt pins only while y_virtual < scroll_offset"
        );
    }

    #[test]
    fn scroll_past_shrinks_the_strip_to_one_line_without_a_gap() {
        let mut layout = compute_sticky_layout(1, 24, &prompts(&[(0, 3)]));
        assert_eq!(layout.pinned.unwrap().render_height, 2);
        assert_eq!(
            layout.header_screen_rows(),
            2,
            "the strip is exactly its content rows; no separator gap"
        );

        layout = compute_sticky_layout(2, 24, &prompts(&[(0, 3)]));
        assert_eq!(layout.pinned.unwrap().render_height, 1);
        assert_eq!(layout.header_screen_rows(), 1);

        layout = compute_sticky_layout(30, 24, &prompts(&[(0, 3)]));
        assert_eq!(layout.pinned.unwrap().render_height, 1);
        assert_eq!(layout.header_screen_rows(), 1, "never grows back");
    }

    #[test]
    fn a_short_prompt_pins_as_its_single_content_line() {
        let layout = compute_sticky_layout(10, 24, &prompts(&[(0, 1)]));
        let pinned = layout.pinned.expect("pinned");
        assert_eq!(pinned.render_height, 1);
        assert_eq!(layout.header_screen_rows(), 1);
    }

    #[test]
    fn an_expanded_prompt_also_shrinks_to_one_line() {
        let descriptor = PromptDescriptor {
            entry_idx: 0,
            y_virtual: 0,
            full_height: 8,
        };
        assert_eq!(
            compute_sticky_layout(1, 24, &[descriptor])
                .pinned
                .unwrap()
                .render_height,
            7
        );
        assert_eq!(
            compute_sticky_layout(4, 24, &[descriptor])
                .pinned
                .unwrap()
                .render_height,
            4
        );
        assert_eq!(
            compute_sticky_layout(7, 24, &[descriptor])
                .pinned
                .unwrap()
                .render_height,
            1
        );
        assert_eq!(
            compute_sticky_layout(9, 24, &[descriptor])
                .pinned
                .unwrap()
                .render_height,
            1,
            "expanded prompts are sticky, unlike Grok's expanded exemption"
        );
    }

    #[test]
    fn next_prompt_pushes_the_current_strip_off_the_top() {
        // The next prompt starts one row below the one-line strip, so the
        // outgoing header keeps exactly that row.
        let mut layout = compute_sticky_layout(11, 24, &prompts(&[(0, 3), (12, 1)]));
        let pushed = layout.pushed.expect("next inline prompt pushes");
        assert_eq!(pushed.entry_idx, 0);
        assert_eq!(pushed.render_height, 1);
        assert_eq!(layout.header_screen_rows(), 1, "no gap after a push strip");
        assert!(layout.pinned.is_none());

        // A taller outgoing header keeps as many first content rows as the
        // next prompt's distance allows, then finally one row.
        layout = compute_sticky_layout(9, 24, &prompts(&[(0, 12), (12, 1)]));
        let pushed = layout.pushed.expect("push transition");
        assert_eq!(pushed.render_height, 3);
        layout = compute_sticky_layout(10, 24, &prompts(&[(0, 12), (12, 1)]));
        assert_eq!(layout.pushed.unwrap().render_height, 2);

        // The next prompt reaches row 0 and takes over with no header.
        assert_eq!(
            compute_sticky_layout(12, 24, &prompts(&[(0, 12), (12, 1)])),
            StickyHeaderLayout::default()
        );
    }

    #[test]
    fn the_strip_never_exceeds_the_viewport() {
        assert_eq!(
            calculate_render_height(&prompts(&[(0, 8)])[0], 1, 2),
            2,
            "the strip is clamped to the viewport"
        );
        let layout = compute_sticky_layout(1, 2, &prompts(&[(0, 8)]));
        assert_eq!(layout.pinned.unwrap().render_height, 2);
    }
}
