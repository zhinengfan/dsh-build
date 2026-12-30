//! `PresentationModel` 的 viewport 相关方法（从 `fullscreen.rs` 的 `impl` 移出；子模块可直接访问私有字段）。

use super::sticky::{PromptDescriptor, compute_sticky_layout};
use super::*;

fn reading_fingerprint(node: &FullscreenNode) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hash = DefaultHasher::new();
    node.body.hash(&mut hash);
    node.title.hash(&mut hash);
    hash.finish()
}

impl PresentationModel {
    pub(crate) fn reading_position(&self) -> Option<ReadingPosition> {
        if self.follow {
            return self.pending_reading;
        }
        let anchor = self.anchor?;
        let entry = self.entries.get(*self.entry_index.get(&anchor.node_id)?)?;
        let index = *self.node_index.get(&entry.first_id())?;
        let node = &self.nodes[index];
        if !node.settled || node.seq == u32::MAX {
            return None;
        }
        Some(ReadingPosition {
            seq: node.seq,
            ordinal: self
                .seq_nodes
                .get(&node.seq)?
                .iter()
                .position(|&i| i == index)?,
            kind: node.kind,
            time: node.time,
            fingerprint: reading_fingerprint(node),
            row: anchor.row_offset.saturating_sub(entry.content_start()),
            viewport_row: anchor.viewport_offset,
        })
    }

    // Resolve against the authoritative fold, after reflow. A prefix loaded
    // ahead of this record may change every local node ID and absolute row.
    fn restore_reading_position(&mut self, height: u16) {
        if self.entries.is_empty() || height == 0 {
            return;
        }
        let Some(saved) = self.pending_reading.take() else {
            return;
        };
        if !self.follow || self.manual_scroll_pending {
            return;
        }
        let Some(&index) = self
            .seq_nodes
            .get(&saved.seq)
            .and_then(|nodes| nodes.get(saved.ordinal))
        else {
            return;
        };
        let node = &self.nodes[index];
        if !node.settled
            || node.kind != saved.kind
            || node.time != saved.time
            || reading_fingerprint(node) != saved.fingerprint
        {
            return;
        }
        let Some(&idx) = self.entry_index.get(&node.id) else {
            return;
        };
        let entry = &self.entries[idx];
        self.anchor = Some(StableAnchor {
            node_id: entry.primary_id(),
            row_offset: saved.row + entry.content_start(),
            viewport_offset: saved.viewport_row.min(usize::from(height) - 1),
        });
        self.follow = false;
        self.selected_id = None;
    }

    pub(crate) fn prev_visible(&self, mut j: isize) -> Option<usize> {
        while j >= 0 {
            if self.entry_is_visible(&self.nodes[j as usize]) {
                return Some(j as usize);
            }
            j -= 1;
        }
        None
    }

    pub(crate) fn next_visible(&self, mut j: usize) -> Option<usize> {
        while j < self.nodes.len() {
            if self.entry_is_visible(&self.nodes[j]) {
                return Some(j);
            }
            j += 1;
        }
        None
    }

    pub(crate) fn select_nearest_visible(&mut self, previous: u64) {
        let previous = source_id_for_selection(previous);
        let projected = self.projected();
        let next = projected
            .iter()
            .filter(|entry| entry.kind.selectable())
            .min_by_key(|node| node.first_id().abs_diff(previous))
            .map(ProjectedNode::primary_id);
        self.selected_id = next;
    }

    pub(crate) fn keep_following_after_growth(&mut self) {
        if self.follow {
            self.selected_id = self.last_projected_id();
        }
    }

    pub fn toggle_focus(&mut self) {
        self.focus = match self.focus {
            FullscreenFocus::Timeline => FullscreenFocus::Composer,
            FullscreenFocus::Composer => FullscreenFocus::Timeline,
        };
    }

    pub fn move_selection(&mut self, delta: isize) {
        let projected = self.projected();
        // the selection walk never lands on non-selectable
        // boundary rows (the completion marker) — arrow navigation semantics
        // are unchanged for every selectable node.
        let selectable: Vec<usize> = projected
            .iter()
            .enumerate()
            .filter_map(|(idx, entry)| entry.kind.selectable().then_some(idx))
            .collect();
        if selectable.is_empty() {
            self.selected_id = None;
            return;
        }
        let current = self
            .selected_id
            .and_then(|id| self.entry_index.get(&id))
            .and_then(|idx| selectable.iter().position(|candidate| candidate == idx))
            .unwrap_or(selectable.len() - 1);
        let last = selectable.len() - 1;
        if delta > 0 && current == last {
            // Grok follow contract: merely arriving at the final node keeps
            // manual reading mode; one additional downward action re-enters
            // follow.
            self.follow = true;
            self.anchor = None;
            return;
        }
        let next = current.saturating_add_signed(delta).min(last);
        self.selected_id = Some(projected[selectable[next]].primary_id());
        self.follow = false;
        if !self
            .last_row_ids
            .iter()
            .flatten()
            .any(|id| Some(*id) == self.selected_id)
        {
            // The next render scrolls only enough to reveal an off-screen
            // target, then records a new stable top anchor.
            self.anchor = None;
        }
    }

    pub fn page(&mut self, direction: isize) {
        let page_rows = (self.last_height as usize).saturating_sub(1).max(1);
        self.follow = false;
        self.anchor = None;
        self.scroll_top = self
            .scroll_top
            .saturating_add_signed(direction.signum() * page_rows as isize);
        self.manual_scroll_pending = true;
    }

    /// Read-only surface scrolling (child transcript arrows/wheel): move the
    /// viewport by physical rows. A no-op when the content fits, so keys and
    /// the wheel never pretend there is something to scroll. Clamped at both
    /// ends; reaching the tail re-engages follow so live appends stay pinned,
    /// while an upward read keeps the user's absolute rows stable.
    pub fn scroll_lines(&mut self, delta: isize) {
        if delta == 0 {
            return;
        }
        let max_top = self
            .last_total_rows
            .saturating_sub(self.last_height as usize);
        let next = self.scroll_top.saturating_add_signed(delta).min(max_top);
        let moved = next != self.scroll_top;
        self.scroll_top = next;
        if delta < 0 {
            // An upward reading gesture is an intent even when there is
            // nothing to scroll *yet* (the live content still fits, or the
            // first frame has not measured the viewport). Pausing follow now
            // is what keeps a later live append from yanking the reader back
            // to the tail; clearing the follow-selection drops the stale
            // highlight that otherwise stays on the last node. This is the
            // same contract as the Viewer: a manual upward read pauses
            // following, and reaching the tail again resumes it.
            self.follow = false;
            self.anchor = None;
            self.selected_id = None;
            self.manual_scroll_pending = true;
            return;
        }
        // Downward: reach (or stay at) the tail re-enters follow so new live
        // content keeps arriving at the bottom. A downward move in the middle
        // of the history is still a manual read.
        self.follow = next >= max_top;
        if moved {
            self.anchor = None;
            self.selected_id = None;
            self.manual_scroll_pending = true;
        }
    }

    /// One visible page of the same read-only scroll (`PageUp`/`PageDown`).
    pub fn scroll_page(&mut self, direction: isize) {
        let page_rows = (self.last_height as usize).saturating_sub(1).max(1) as isize;
        self.scroll_lines(direction.signum() * page_rows);
    }

    pub fn jump_end(&mut self) {
        self.pending_reading = None;
        self.follow = true;
        self.selected_id = self.last_projected_id();
        self.anchor = None;
    }

    /// 滚动条点击/拖动跳转 —— 绝对 scroll_top。视口语义与滚轮同门
    /// （follow=false 阅读态、锚释放、manual_scroll_pending 防本帧覆盖）；
    /// 选区置空（滚动条是纯视口器件，Grok 同为 view-only），避免
    /// `position_scroll` 的选区贴底分支把视口拉回选中节点。
    /// 样式源：渲染调用点读既有 `follow()`；终端主题下跟随/阅读态使用同一
    /// bright-black 滑块，仅以字形（`█`/`▓`）区分，不引入固定底色。
    pub fn scroll_to_row(&mut self, row: usize) {
        self.scroll_top = row;
        self.follow = false;
        self.anchor = None;
        self.selected_id = None;
        self.manual_scroll_pending = true;
    }

    /// Single click on the sticky one-line prompt: go back to the same
    /// message's inline position, located by **stable node id** (not text, so
    /// duplicate prompts / same-second sends / cross-turn repeats are exact).
    /// It is a pure viewport move: fold state, composer draft, submission and
    /// session are untouched. An unknown or no-longer-projected node is a safe
    /// no-op that leaves the reader where they are.
    pub fn jump_to_prompt_node(&mut self, node_id: u64) -> bool {
        let Some(&entry_idx) = self.entry_index.get(&node_id) else {
            return false;
        };
        let entry = &self.entries[entry_idx];
        if entry.kind != FullscreenNodeKind::User || entry.group_header || entry.shadowed {
            return false;
        }
        let target = entry.primary_id();
        self.selected_id = Some(target);
        self.focus = FullscreenFocus::Timeline;
        self.follow = false;
        // The anchor path in `position_scroll` resolves the node's own virtual
        // row on the next frame and keeps it pinned at the viewport top as the
        // cache neighbourhood converges on exact heights.
        self.anchor = Some(StableAnchor {
            node_id: target,
            row_offset: usize::from(entry.gap_before),
            viewport_offset: 0,
        });
        true
    }

    pub fn toggle_selected_fold(&mut self) {
        let Some(selected) = self.selected_id else {
            return;
        };
        let Some(&entry_idx) = self.entry_index.get(&selected) else {
            return;
        };
        let group = &self.entries[entry_idx];
        if !group.foldable {
            return;
        }
        let next = !group.collapsed;
        self.set_selected_fold(next);
    }

    /// The completion marker that belongs to the current selection's turn:
    /// walk forward past non-selectable structural rows (`Step` boundaries,
    /// which Verbose/Debug keep visible) until the marker. A selectable node
    /// first means the selection is not adjacent to a completion marker, and a
    /// different turn's content must never be treated as this turn's detail.
    fn completion_marker_after_selection(&self, entry_idx: usize) -> Option<&ProjectedNode> {
        self.entries[entry_idx + 1..]
            .iter()
            .find(|entry| entry.kind == FullscreenNodeKind::TurnComplete || entry.kind.selectable())
            .filter(|entry| entry.kind == FullscreenNodeKind::TurnComplete)
    }

    fn selected_usage_id(&self) -> Option<u64> {
        self.can_expand_completion_usage().then_some(())?;
        let idx = *self.entry_index.get(&self.selected_id?)?;
        Some(self.completion_marker_after_selection(idx)?.first_id())
    }

    pub(crate) fn selected_fold_state(&self) -> Option<bool> {
        if !self.prefer_selected_fold()
            && let Some(node) = self.selected_usage_id().and_then(|id| self.source_node(id))
            && node.turn_usage.is_some()
        {
            return Some(!node.usage_expanded);
        }
        let entry = &self.entries[*self.entry_index.get(&self.selected_id?)?];
        entry.foldable.then_some(entry.collapsed)
    }

    /// `e` 对「投影序中紧随当前选区的
    /// 完成标记」切换该回合完整用量详情（官方总数、缓存命中、各桶、耗时、
    /// 结束时间、路由）。标记仍不进选区/点击/跟随游走；Verbose/Debug 的
    /// `Step` 结构行位于选区与标记之间时按结构跳过（它们不可选）。无相邻
    /// 标记或无可靠用量时返回 false，调用方落回既有 `e` 折叠语义。
    pub fn toggle_completion_usage(&mut self) -> bool {
        let Some(node_id) = self.selected_usage_id() else {
            return false;
        };
        let Some(node) = self.nodes.iter_mut().find(|node| node.id == node_id) else {
            return false;
        };
        if node.turn_usage.is_none() {
            return false;
        }
        node.usage_expanded = !node.usage_expanded;
        node.version += 1;
        self.invalidate(node_id);
        true
    }

    pub(crate) fn set_selected_fold(&mut self, collapsed: bool) {
        let Some(selected) = self.selected_id else {
            return;
        };
        let Some(&entry_idx) = self.entry_index.get(&selected) else {
            return;
        };
        let group = &self.entries[entry_idx];
        if !group.foldable {
            return;
        }
        if group.group_header {
            let group_key = group.fold_key();
            let group_primary = group.primary_id();
            // the header's exact laid-out height, captured before the
            // projection rebuild replaces its estimate. Group headers render
            // their title only, so the first member entry starts exactly where
            // the header's own rows end.
            let header_rows = self.est_rows[entry_idx];
            // (grok: folding never auto-scrolls), same guard as the
            // non-group branch below: re-anchor to the header only while it (or
            // its primary row) is on screen. With the fold target off-screen the
            // viewport stays pinned to the content the user is reading —
            // `.unwrap_or(0)` used to treat the missing row as viewport row 0
            // and drag the viewport down to the group header.
            let visible_row = self
                .last_row_ids
                .iter()
                .position(|id| *id == Some(selected) || *id == Some(group_primary));
            let row_offset = visible_row
                .and_then(|row| self.last_row_node_offsets.get(row).copied().flatten())
                .unwrap_or(0);
            if collapsed {
                self.expanded_tool_groups.remove(&group_key);
            } else {
                self.expanded_tool_groups.insert(group_key);
            }
            let single_member = group
                .member_ids
                .as_ref()
                .filter(|ids| ids.len() == 1)
                .map(|ids| ids[0]);
            if let Some(member_id) = single_member
                && let Some(node) = self.nodes.iter_mut().find(|node| node.id == member_id)
                && node.kind == FullscreenNodeKind::Tool
                && node.foldable
            {
                node.collapsed = collapsed;
                node.patch_open = None;
                node.fold_touched = true;
                node.version += 1;
            }
            self.selected_id = Some(group_primary);
            // The group's member entries appear/disappear: the projection is
            // structurally different, so rebuild the index once.
            self.rebuild_projection();
            self.anchor = if let Some(viewport_offset) = visible_row {
                Some(StableAnchor {
                    node_id: group_primary,
                    viewport_offset,
                    row_offset,
                })
            } else {
                self.anchor
            };
            if !collapsed {
                self.follow = false;
            }
            if !collapsed && let Some(viewport_row) = visible_row {
                // the member entries are the content this expansion adds.
                self.reveal_expanded_group_member(
                    group_primary,
                    viewport_row,
                    row_offset,
                    header_rows,
                );
            }
            return;
        }
        let subtree = if self.selected_change() {
            if group.collapsed == collapsed {
                return;
            }
            self.fold_change(selected, collapsed)
        } else {
            None
        };
        let group = &self.entries[entry_idx];
        let ids = group
            .member_ids
            .clone()
            .unwrap_or_else(|| vec![group.first_id()]);
        let was_in_group = group.group_branch.is_some();
        let bridge_before: Vec<(u64, Option<usize>, bool)> = ids
            .iter()
            .map(|&id| {
                let idx = self.node_index.get(&id).copied();
                let bridge = idx.is_some_and(|i| self.is_bridgeable_node(i));
                (id, idx, bridge)
            })
            .collect();
        // the fold reveals exactly the rows after the entry's current
        // laid-out height, so capture that height before `invalidate` replaces
        // it with the O(1) estimate of the new shape.
        let laid_out_rows = self.est_rows[entry_idx];
        let tool_card = group.kind == FullscreenNodeKind::Tool;
        // Capture on-screen anchor position before any local run rebuild.
        let visible_row = self
            .last_row_ids
            .iter()
            .position(|id| *id == Some(selected));
        let row_offset = visible_row
            .and_then(|row| self.last_row_node_offsets.get(row).copied().flatten())
            .unwrap_or(0);
        for node in &mut self.nodes {
            if ids.contains(&node.id) && node.foldable {
                node.collapsed = collapsed;
                node.patch_open = None;
                node.fold_touched = true;
                node.version += 1;
            }
        }
        if let Some(span) = subtree {
            let end = span
                .clone()
                .rev()
                .find_map(|idx| self.entry_index.get(&self.nodes[idx].id).copied())
                .unwrap_or(entry_idx);
            let entries = span
                .filter(|&idx| self.entry_is_visible(&self.nodes[idx]))
                .map(|idx| self.single_entry(idx))
                .collect();
            self.replace_projection_span(entry_idx, end, entries);
        }
        for (id, idx, was_bridgeable) in bridge_before {
            self.invalidate(id);
            if let Some(node_idx) = idx {
                let now_bridgeable = self.is_bridgeable_node(node_idx);
                if was_in_group || was_bridgeable != now_bridgeable {
                    self.rebuild_run_region(node_idx);
                }
            }
        }
        // (grok: folding never auto-scrolls): re-anchor only when the
        // folded node is on screen — the user is reading it. When the fold
        // target is off-screen the viewport stays pinned to the content the
        // user is reading (selection moves silently; the anchor is the
        // viewport-top content, not the selection).
        self.anchor = if let Some(viewport_offset) = visible_row {
            Some(StableAnchor {
                node_id: selected,
                viewport_offset,
                row_offset,
            })
        } else {
            self.anchor
        };
        if self.selected_change()
            && !collapsed
            && let Some(row) = visible_row
            && !matches!(
                self.nodes[self.node_index[&selected]].change,
                Some(changes::ChangeRow::File { .. })
            )
        {
            self.reveal_expanded_group_member(selected, row, row_offset, self.est_rows[entry_idx]);
        } else if (tool_card || self.selected_change())
            && !collapsed
            && let Some(viewport_row) = visible_row
            && let Some(&updated_entry_idx) = self.entry_index.get(&selected)
        {
            self.reveal_expanded_tool_preview(
                updated_entry_idx,
                viewport_row,
                row_offset,
                laid_out_rows,
            );
        }
    }

    /// expanding a bottom-visible tool card may
    /// move the viewport by the fewest rows that put the first row the
    /// expansion adds on screen. `laid_out_rows` is the card's exact height
    /// from the frame that showed it, so row `laid_out_rows` is the first
    /// revealed row; a card that adds none (no presenter body) leaves the
    /// viewport untouched. A followed tail is covered too: when the first new
    /// row is already on screen, that reading frame must survive the real
    /// expanded layout exactly, so follow may not repin the same row elsewhere.
    /// When a move is needed it uses the existing anchor mechanism.
    fn reveal_expanded_tool_preview(
        &mut self,
        entry_idx: usize,
        viewport_row: usize,
        row_offset: usize,
        laid_out_rows: usize,
    ) {
        let height = self.last_height as usize;
        if height == 0 {
            return;
        }
        let first_new_row = viewport_row.saturating_add(laid_out_rows.saturating_sub(row_offset));
        // Manual reading already shows the first new row: nothing to reveal.
        // A followed tail still measures the expanded height below, because
        // only the real expanded total can say whether its tail pin would move
        // that already-visible row.
        if first_new_row < height && !self.follow {
            return;
        }
        // Measure the expanded card through the frame's own render seam: the
        // O(1) estimate that `invalidate` installed cannot tell an empty
        // preview from a real one, and the card's physical rows depend on the
        // actual content width.
        let expanded_rows = self
            .materialize(entry_idx, self.last_width.max(1), false, frame_clock_ms())
            .len()
            .max(1);
        if expanded_rows <= laid_out_rows {
            return;
        }
        self.set_entry_estimate(entry_idx, expanded_rows);
        let node_id = self.entries[entry_idx].primary_id();
        self.anchor_minimal_reveal(
            node_id,
            viewport_row,
            row_offset,
            first_new_row,
            (node_id, laid_out_rows),
        );
    }

    /// a group expansion lays its member entries out right after the
    /// header. The reveal keeps the folded header as the stable anchor and only
    /// shifts the viewport row that same header row sits on; when the header
    /// cannot stay on screen, the first member row is anchored instead.
    fn reveal_expanded_group_member(
        &mut self,
        header_id: u64,
        viewport_row: usize,
        row_offset: usize,
        header_rows: usize,
    ) {
        let Some(&index) = self.entry_index.get(&header_id) else {
            return;
        };
        let Some(member_id) = self.entries.get(index + 1).map(ProjectedNode::primary_id) else {
            return;
        };
        let first_new_row = viewport_row.saturating_add(header_rows.saturating_sub(row_offset));
        self.anchor_minimal_reveal(
            header_id,
            viewport_row,
            row_offset,
            first_new_row,
            (member_id, 0),
        );
    }

    /// the smallest reading move that keeps the first added row visible.
    /// When it is below the edge, the folded entry and its node-local row stay
    /// put and only `viewport_offset` rises by the displacement; if the header
    /// cannot remain on screen (a card taller than the viewport), the first new
    /// row takes the bottom edge — still the smallest possible move. When it is
    /// already on screen, that reading frame is kept exactly: follow pauses
    /// unless its tail pin already is the current top, so no row moves without
    /// a reveal. The existing bottom/G actions resume follow; no extra key,
    /// flag or state.
    fn anchor_minimal_reveal(
        &mut self,
        node_id: u64,
        viewport_row: usize,
        row_offset: usize,
        first_new_row: usize,
        first_new_row_anchor: (u64, usize),
    ) {
        let height = self.last_height as usize;
        if height == 0 {
            return;
        }
        if first_new_row < height {
            if !self.follow {
                return;
            }
            // The first added row already sits in the current reading frame.
            // keeps that frame exactly: following may not repin the same
            // row at another viewport position, even though it would stay
            // visible. Follow survives only when its tail pin already is that
            // frame; otherwise the existing anchor freezes the current top.
            let follow_top = self.document_rows().saturating_sub(height);
            if follow_top == self.scroll_top {
                return;
            }
            self.follow = false;
            self.anchor = Some(StableAnchor {
                node_id,
                row_offset,
                viewport_offset: viewport_row,
            });
            return;
        }
        let displacement = first_new_row - (height - 1);
        self.follow = false;
        self.anchor = Some(if displacement <= viewport_row {
            StableAnchor {
                node_id,
                viewport_offset: viewport_row - displacement,
                row_offset,
            }
        } else {
            let (content_id, content_row) = first_new_row_anchor;
            StableAnchor {
                node_id: content_id,
                row_offset: content_row,
                viewport_offset: height - 1,
            }
        });
    }

    pub fn toggle_all_thinking(&mut self) {
        let expand = self
            .nodes
            .iter()
            .filter(|node| node.kind == FullscreenNodeKind::Thinking && node.foldable)
            .all(|node| {
                self.entry_index
                    .get(&node.id)
                    .map_or(node.collapsed, |&idx| self.entries[idx].collapsed)
            });
        if !expand {
            self.close_thinking_groups();
        }
        let regroup = self.merges_thinking();
        for node in &mut self.nodes {
            if node.kind == FullscreenNodeKind::Thinking && node.foldable {
                node.collapsed = !expand;
                node.fold_touched = !regroup || expand;
                node.version += 1;
            }
        }
        self.refresh_thinking_projection();
    }

    pub(crate) fn selected_is_group(&self) -> bool {
        self.selected_id.is_some_and(|selected| {
            self.entry_index
                .get(&selected)
                .is_some_and(|&idx| self.entries[idx].group_header)
        })
    }

    pub fn open_viewer(&mut self) {
        // A modal owns the screen; drop rail hover so closing it cannot
        // resurrect a stale preview card.
        self.last_rail_hover = None;
        self.hover_preview = None;
        let Some(selected) = self.selected_id else {
            return;
        };
        let Some(&entry_idx) = self.entry_index.get(&selected) else {
            return;
        };
        let entry_title = self.entries[entry_idx].title.to_string();
        let first_id = self.entries[entry_idx].first_id();
        let group_header = self.entries[entry_idx].group_header;
        let single_member = if group_header {
            self.entries[entry_idx]
                .member_ids
                .as_ref()
                .filter(|ids| ids.len() == 1)
                .map(|ids| ids[0])
        } else {
            None
        };
        let source_id = single_member.unwrap_or(first_id);
        let Some(node) = self.source_node(source_id) else {
            return;
        };
        if matches!(node.summary, SummaryDocument::Unavailable) {
            return;
        }
        let title = if matches!(node.summary, SummaryDocument::Text(_)) {
            tr(k::FS_COMPACTION_SUMMARY).to_string()
        } else if single_member.is_some() {
            node.title.to_string()
        } else {
            entry_title
        };
        let version = if group_header {
            self.entries[entry_idx].version
        } else {
            node.version
        };
        let show_tool_timing = self
            .display_items
            .get("toolTiming")
            .copied()
            .unwrap_or(false);
        let source = super::reader::reader_source_for_node(
            node,
            &title,
            version,
            self.tz_offset_minutes,
            show_tool_timing,
            group_header && single_member.is_none(),
        );
        let mut reader = BlockViewer::new(source);
        reader.node_id = selected;
        self.open_reader(reader);
    }

    /// Open read-only external text without a Timeline selection or source node.
    pub fn open_text_viewer(&mut self, title: impl Into<String>, body: impl Into<String>) -> u64 {
        // The detached reader is an opaque modal too: the rail is not
        // interactive under it, so a stale hover must not survive the open.
        self.last_rail_hover = None;
        self.hover_preview = None;
        self.open_reader(BlockViewer::new(super::reader::ReaderSource::detached(
            title, body,
        )))
    }

    pub fn open_markdown_viewer(
        &mut self,
        title: impl Into<String>,
        body: impl Into<String>,
    ) -> u64 {
        self.last_rail_hover = None;
        self.hover_preview = None;
        let mut source = super::reader::ReaderSource::detached(title, body);
        source.kind = super::reader::ReaderTextKind::Markdown;
        self.open_reader(BlockViewer::new(source))
    }

    pub(crate) fn open_reader(&mut self, mut reader: BlockViewer) -> u64 {
        use std::sync::atomic::{AtomicU64, Ordering};

        static NEXT_OPENING: AtomicU64 = AtomicU64::new(1);
        let opening = NEXT_OPENING.fetch_add(1, Ordering::Relaxed);
        reader.opening = opening;
        self.replace_reader(Some(reader));
        opening
    }

    pub(crate) fn reader_opening(&self) -> Option<u64> {
        self.viewer.as_ref().map(|reader| reader.opening)
    }

    pub(crate) fn replace_reader(&mut self, reader: Option<BlockViewer>) -> Option<BlockViewer> {
        self.reader_modal = None;
        std::mem::replace(&mut self.viewer, reader)
    }

    pub fn close_viewer(&mut self) {
        self.reader_modal = None;
        if let Some(reader) = self.viewer.take() {
            self.viewer_cache_rebuilds = self
                .viewer_cache_rebuilds
                .saturating_add(reader.cache_rebuilds);
        }
    }

    pub fn viewer_scroll(&mut self, delta: isize) -> bool {
        delta != 0
            && self
                .viewer
                .as_mut()
                .is_some_and(|reader| reader.scroll_by(delta))
    }

    pub fn viewport(&mut self, width: u16, height: u16) -> FullscreenViewport {
        self.live_viewport(width, height, &HashMap::new(), true, self.viewer.is_none())
    }

    pub(crate) fn live_viewport(
        &mut self,
        width: u16,
        height: u16,
        waits: &HashMap<u64, ApprovalWait>,
        timeline_active: bool,
        error_shortcut: bool,
    ) -> FullscreenViewport {
        self.work.reset();
        self.materialized_body_bytes = 0;
        if self.tree_dirty {
            // Structural mutations since the last frame (appends, splices)
            // leave the Fenwick tree stale; rebuild it once, here, so every
            // bit query below is O(log N). The O(N) cost lands on the first
            // frame after an event, never on an idle frame.
            self.rebuild_fenwick();
            self.tree_dirty = false;
        }
        let width = width.max(1);
        // the rail takes the right scrollbar gutter (2 cols) when shown;
        // otherwise keep the existing 1-col scrollbar gutter. Body never has
        // a leading rail glyph anymore.
        let rail_eligible = self.show_timeline
            && width >= TIMELINE_RAIL_MIN_WIDTH
            && self.turn_starts.len() >= TIMELINE_RAIL_MIN_TURNS
            && height >= TIMELINE_RAIL_MIN_HEIGHT;
        // Keep a gutter before the scrollbar when the width can spare it.
        let reserved = 1 + u16::from(width > 4) + u16::from(rail_eligible);
        let content_width = width.saturating_sub(reserved).max(1);
        // Every row reserves a one-column focus gutter; the body wraps in the
        // rest. `content_width` stays the painted row width, so the renderer's
        // rect is unchanged. The card's own honest minimum is three columns
        // (`▾ …`), so the gutter only claims its column when the body still
        // fits beside it (narrow degrade gives the column back).
        let gutter = if content_width > SELECTION_GUTTER + 2 {
            SELECTION_GUTTER
        } else {
            0
        };
        let body_width = content_width.saturating_sub(gutter).max(1);
        let selection_bar = crate::theme::glyph(|g| &g.selection_bar);
        let now_ms = frame_clock_ms();
        self.resize_timeline(body_width, height);
        self.restore_reading_position(height);
        let preserve_manual_scroll = self.manual_scroll_pending;
        // Same-frame convergence over the cache neighbourhood. Each pass only
        // materializes entries inside the bounded window and then fixes
        // scroll/anchor coordinates; it converges after at most `window`
        // materializations and never scans the full projected history.
        loop {
            let total = self.document_rows();
            self.position_scroll(total, height, preserve_manual_scroll);
            let (cache_start, cache_end) = self.cache_bounds(total, height);
            let mut added = false;
            let mut idx = self.bit_lower_bound(cache_start);
            while idx < self.entries.len() {
                let entry_start = self.bit_prefix(idx);
                if entry_start > cache_end {
                    break;
                }
                let key = (
                    self.entries[idx].primary_id(),
                    self.entries[idx].version,
                    body_width,
                    self.entries[idx].collapsed,
                    self.entry_extra_variant(idx),
                );

                if let Some(rows) = self.cache.get(&key) {
                    let exact = rows.lines.len().max(1);
                    // A projection rebuild may have replaced a measured height with
                    // its estimate. Restore the same-width rows inside this window,
                    // including word-wrapped prompts, before painting the next block.
                    if self.est_rows[idx] != exact {
                        self.set_entry_estimate(idx, exact);
                        added = true;
                    }
                } else {
                    let selected = self
                        .selected_id
                        .is_some_and(|id| self.entries[idx].contains(id));
                    self.work.measured += 1;
                    let rows = self.materialize(idx, body_width, selected, now_ms);
                    self.set_entry_estimate(idx, rows.len().max(1));
                    added = true;
                }
                idx += 1;
            }
            if !added {
                break;
            }
        }
        let total = self.document_rows();
        // Persist a node-local anchor clamp only now that the cache
        // neighbourhood holds exact heights. Estimates must never be written
        // back to `self.anchor`: a width/fold change can transiently
        // under-estimate a node on its first cache miss, and `min` is
        // irreversible, so an early clamp would jump the anchor and never
        // recover even though the node did not actually shrink.
        if let Some(anchor) = self.anchor
            && let Some(&index) = self.entry_index.get(&anchor.node_id)
        {
            let exact = self.est_rows[index];
            let clamped = anchor.row_offset.min(exact.saturating_sub(1));
            if clamped != anchor.row_offset
                && let Some(stored) = &mut self.anchor
            {
                stored.row_offset = clamped;
            }
        }
        self.position_scroll(total, height, preserve_manual_scroll);
        self.last_total_rows = total;
        let (cache_start, cache_end) = self.cache_bounds(total, height);
        let visible_start = self.scroll_top;
        let visible_end = visible_start + height as usize;
        let mut visible: Vec<(Option<u64>, Option<usize>, bool, Line<'static>)> = (0..height)
            .map(|_| (None, None, false, Line::from("")))
            .collect();
        let mut completion_usage_rows: Vec<Option<(u64, usize, usize)>> =
            vec![None; height as usize];
        let activity = self.timeline_activity(waits, width);
        let mut error_target = None;
        let mut recovery_height = None;
        let mut recovery = None;
        self.cached_ids.clear();
        let mut idx = self.bit_lower_bound(cache_start);
        while idx < self.entries.len() {
            let entry_start = self.bit_prefix(idx);
            if entry_start > cache_end {
                break;
            }
            let key = (
                self.entries[idx].primary_id(),
                self.entries[idx].version,
                body_width,
                self.entries[idx].collapsed,
                self.entry_extra_variant(idx),
            );
            let usage_visible = self.show_turn_usage_footer();
            let completion_hit =
                if usage_visible && self.entries[idx].kind == FullscreenNodeKind::TurnComplete {
                    let node_id = self.entries[idx].primary_id();
                    let show_timing = self
                        .display_items
                        .get("turnTiming")
                        .copied()
                        .unwrap_or(true);
                    self.source_node(node_id).and_then(|node| {
                        let decode_stats = match (node.turn_decode_ms, node.turn_decode_tokens) {
                            (Some(ms), Some(tokens)) if ms > 0 && tokens > 0 => Some((ms, tokens)),
                            _ => None,
                        };
                        let layout = turn_completion_layout(
                            self.entries[idx].title.as_ref(),
                            show_timing,
                            self.entries[idx].turn_elapsed.as_deref(),
                            decode_stats,
                            usage_visible,
                            node.turn_usage.as_ref(),
                            node.usage_expanded,
                            body_width as usize,
                            self.is_verbose_preset() || self.is_debug_preset(),
                        );
                        layout.usage_span.and_then(|(start, end)| {
                            let gutter = usize::from(gutter);
                            let visible_end = gutter + body_width as usize;
                            let start = start + gutter;
                            let end = (end + gutter).min(visible_end);
                            (start < visible_end && end > start).then_some((
                                usize::from(layout.timing_row.is_some())
                                    + usize::from(self.entries[idx].gap_before),
                                (node_id, start, end),
                            ))
                        })
                    })
                } else {
                    None
                };
            if let Some(rows) = self.cache.get(&key) {
                let rows = &rows.lines;
                let entry = &self.entries[idx];
                let entry_id = entry.primary_id();
                self.cached_ids.insert(entry_id);
                let source = self.source_node(entry.first_id());
                let usage_meta_rows = self.usage_meta_rows(entry, source, body_width);
                // Only highlight the selection while the Timeline owns focus.
                // In Composer mode the selection is kept but not visually
                // marked — there is no point drawing a selection the user is
                // not navigating, and it would read as a stray highlight.
                let selected = timeline_active
                    && self.focus == FullscreenFocus::Timeline
                    && self.selected_id.is_some_and(|id| entry.contains(id));
                let gap_rows = usize::from(entry.gap_before);
                let node_end = entry_start + self.est_rows[idx];
                if node_end > visible_start && entry_start < visible_end {
                    let total_rows = rows.len();
                    let missing = entry.kind == FullscreenNodeKind::Error
                        && source.is_some_and(|node| missing_image(node.error_code.as_deref()));
                    let hide_details = missing
                        && (!error_shortcut
                            || *error_target.get_or_insert_with(|| {
                                match self.focus {
                                    FullscreenFocus::Timeline => self.selected_error(),
                                    FullscreenFocus::Composer => self.latest_turn_error(),
                                }
                                .map(|node| node.id)
                            }) != Some(entry_id));
                    let recovery_end = total_rows.saturating_sub(usage_meta_rows);
                    let recovery_start = if hide_details {
                        // The title can wrap. Only replace the recovery block before usage metadata.
                        recovery_end.saturating_sub(*recovery_height.get_or_insert_with(|| {
                            missing_image_rows(body_width.into(), ScreenMode::Fullscreen, true)
                                .len()
                        }))
                    } else {
                        recovery_end
                    };
                    let recovery_rows = (hide_details && timeline_active).then(|| {
                        recovery.get_or_insert_with(|| {
                            missing_image_rows(body_width.into(), ScreenMode::Fullscreen, false)
                        })
                    });
                    // Raw Debug details follow the anomaly card but do not
                    // belong to its colored selection surface.
                    let card_focus = selected
                        && entry.kind == FullscreenNodeKind::Tool
                        && rows.get(gap_rows).is_some_and(has_timeline_rail);
                    for (offset, line) in rows.iter().enumerate() {
                        let global_row = entry_start + offset;
                        if global_row >= visible_start && global_row < visible_end {
                            // The focus gutter is part of the row's painted
                            // width: the selected row shows the Grok
                            // selection bar there, every other row a blank, so
                            // focus survives no-color and no-24-bit terminals
                            // (the fill alone did not).
                            let is_leading_gap = offset < gap_rows;
                            let row_selected = selected
                                && !is_leading_gap
                                && (!card_focus || has_timeline_rail(line));
                            let mut styled = match (activity.get(&idx), source) {
                                (Some(state), _) if offset == gap_rows => {
                                    state.paint(entry, line, body_width as usize)
                                }
                                _ if (recovery_start..recovery_end).contains(&offset) => {
                                    // Leave unused hint rows blank to preserve cached heights and anchors.
                                    if let Some(rows) = &recovery_rows {
                                        rows.get(offset - recovery_start)
                                            .cloned()
                                            .unwrap_or_default()
                                    } else if offset + 1 == recovery_end {
                                        Line::styled(
                                            tr(k::FS_IMAGE_MISSING_WHY),
                                            crate::theme::muted(),
                                        )
                                    } else {
                                        Line::default()
                                    }
                                }
                                (_, Some(node))
                                    if row_selected
                                        && offset == gap_rows
                                        && !entry.shadowed
                                        && matches!(
                                            node.summary,
                                            SummaryDocument::Text(_) | SummaryDocument::Unavailable
                                        ) =>
                                {
                                    node.compaction_line(
                                        body_width.into(),
                                        true,
                                        self.tz_offset_minutes,
                                    )
                                }
                                _ => line.clone(),
                            };
                            if row_selected
                                && offset == gap_rows
                                && entry.kind == FullscreenNodeKind::Generic
                                && !entry.shadowed
                                && let Some(icon) = styled
                                    .spans
                                    .get_mut(usize::from(entry.group_branch.is_some()))
                            {
                                icon.style.fg = Some(crate::theme::palette().gray);
                            }
                            if row_selected
                                && offset == gap_rows
                                && self.orca
                                && self.selected_actionable_file().is_some()
                            {
                                changes::add_hint(&mut styled);
                            }
                            dress_timeline_row(
                                &mut styled,
                                matches!(
                                    entry.kind,
                                    FullscreenNodeKind::User | FullscreenNodeKind::Tool
                                ),
                                row_selected,
                                gutter,
                                selection_bar,
                                content_width,
                                body_width,
                                !is_leading_gap && entry.kind != FullscreenNodeKind::User,
                            );
                            // non-selectable rows (the completion
                            // marker) render their line but carry NO row id —
                            // mouse clicks and the stable-anchor picker can
                            // never target them (不进选区).
                            let row_id = entry
                                .kind
                                .selectable()
                                .then_some(entry_id)
                                .filter(|_| !is_leading_gap);
                            let screen_row = global_row - visible_start;
                            visible[screen_row] =
                                (row_id, Some(offset), offset == gap_rows, styled);
                            if let Some((row, hit)) = completion_hit
                                && offset == row
                            {
                                completion_usage_rows[screen_row] = Some(hit);
                            }
                        }
                    }
                }
            }
            idx += 1;
        }
        // Grok prompt parity: the sticky strip is a pure overlay on
        // the top rows. Screen row i still shows virtual row scroll_top + i,
        // which is exactly Grok's `scroll_for_content` mapping (content starts
        // at scroll + header, inside a shorter content rect); only the top
        // `header_screen_rows` rows are replaced. Scroll math, anchors and
        // selection therefore stay untouched.
        let sticky_header_rows = self.apply_sticky_prompt_header(
            &mut visible,
            height,
            body_width,
            gutter,
            selection_bar,
            content_width,
            now_ms,
        );
        self.last_row_sticky = (0..visible.len())
            .map(|row| (row as u16) < sticky_header_rows)
            .collect();
        let retained = self.cached_ids.clone();
        // `materialize` already re-inserted the current (version, collapsed)
        // shape for every entry in `cached_ids`, and every version/collapsed
        // mutation calls `invalidate`, so a retained id can never carry a
        // stale shape. Retaining on id alone avoids building a full-history
        // `HashMap` on every frame.
        self.cache
            .retain(|(id, _, _, _, _), _| retained.contains(id));
        self.last_row_ids = visible.iter().map(|(id, _, _, _)| *id).collect();
        self.last_row_node_offsets = visible.iter().map(|(_, offset, _, _)| *offset).collect();
        self.last_row_titles = visible.iter().map(|(_, _, title, _)| *title).collect();
        // A scroll/resize/frame can move the hovered band off-screen; drop the
        // hover instead of leaving a stale appended detail behind.
        if self.completion_hover.is_some_and(|id| {
            !completion_usage_rows
                .iter()
                .flatten()
                .any(|(hit, _, _)| *hit == id)
        }) {
            self.completion_hover = None;
        }
        self.last_row_completion_usage = completion_usage_rows;
        self.manual_scroll_pending = false;
        if !self.follow && self.anchor.is_none() {
            self.anchor = self
                .last_row_ids
                .iter()
                .enumerate()
                .find_map(|(viewport_offset, id)| {
                    if self
                        .last_row_sticky
                        .get(viewport_offset)
                        .copied()
                        .unwrap_or(false)
                    {
                        return None;
                    }
                    id.map(|node_id| StableAnchor {
                        node_id,
                        row_offset: self.last_row_node_offsets[viewport_offset].unwrap_or(0),
                        viewport_offset,
                    })
                });
        }
        // Pointer events can arrive together before another paint. Keep the
        // exact visible row text and content byte spans for selection hit testing.
        self.last_row_texts = visible
            .iter()
            .map(|(_, _, _, line)| line.to_string())
            .collect();
        self.read_layout = self.map_visible(content_width, gutter, body_width);
        if visible_end >= total {
            self.read_layout.mark_end();
        }
        // rail geometry is derived once here; renderer and mouse consume
        // the same struct. No body-column glyph/pointer anymore.
        let rail = if rail_eligible {
            self.rail_geometry(width, height)
        } else {
            None
        };
        self.last_rail = rail.clone();
        let hover_valid = match self.last_rail_hover {
            Some(TimelineRailHit::Tick(turn)) => {
                rail.as_ref().is_some_and(|r| r.ticks.contains(&turn))
            }
            Some(TimelineRailHit::Up) => rail.as_ref().is_some_and(|r| r.up_target.is_some()),
            Some(TimelineRailHit::Down) => rail.as_ref().is_some_and(|r| r.down_target.is_some()),
            None => false,
        };
        if !hover_valid {
            self.last_rail_hover = None;
            self.hover_preview = None;
        }
        FullscreenViewport {
            rows: visible.iter().map(|(_, _, _, line)| line.clone()).collect(),
            row_node_ids: self.last_row_ids.clone(),
            scrollbar: ScrollbarState {
                top: self.scroll_top,
                viewport: height as usize,
                total,
            },
            materialized_nodes: self.cached_ids.len(),
            materialized_body_bytes: self.materialized_body_bytes,
            content_width,
            rail,
        }
    }

    /// One projected user prompt as a sticky section header.
    fn prompt_descriptor(&self, entry_idx: usize) -> Option<PromptDescriptor> {
        let entry = self.entries.get(entry_idx)?;
        if entry.kind != FullscreenNodeKind::User || entry.group_header || entry.shadowed {
            return None;
        }
        let height = self
            .est_rows
            .get(entry_idx)
            .copied()
            .unwrap_or(1)
            .clamp(1, u16::MAX as usize) as u16;
        Some(PromptDescriptor {
            entry_idx,
            y_virtual: self.bit_prefix(entry_idx) + usize::from(entry.gap_before),
            // Only an upper bound here: the painted content height (vpads
            // removed) is measured below and replaces it before the math runs.
            full_height: height,
        })
    }

    /// Last prompt scrolled past + its successor, without a history scan:
    /// prompt entry indices are sorted, and the virtual row comes from the
    /// Fenwick prefix tree. Every projected prompt pins, including an expanded
    /// one; DSH's one-line strip has no Grok sticky flag.
    fn sticky_prompt_candidates(&self, scroll_top: usize) -> Option<(usize, Option<usize>)> {
        if scroll_top == 0 || self.user_prompt_entries.is_empty() {
            return None;
        }
        let passed = self.user_prompt_entries.partition_point(|&idx| {
            self.bit_prefix(idx) + usize::from(self.entries[idx].gap_before) < scroll_top
        });
        if passed == 0 {
            return None;
        }
        let pinned = self.user_prompt_entries[..passed]
            .iter()
            .rev()
            .find(|&&idx| self.prompt_descriptor(idx).is_some())
            .copied()?;
        // `user_prompt_entries` is sorted by entry index; the successor is the
        // next projected prompt (an expanded prompt still pushes the header).
        let position = self
            .user_prompt_entries
            .partition_point(|&idx| idx <= pinned);
        let next = self.user_prompt_entries.get(position).copied();
        Some((pinned, next))
    }

    /// Materialize one prompt entry to obtain its exact painted height. The
    /// sticky prompt sits above the viewport, so it is not in the visible
    /// cache window; retaining its id here keeps the one materialization for
    /// subsequent frames instead of re-rendering it every tick.
    fn measured_prompt_rows(
        &mut self,
        entry_idx: usize,
        width: u16,
        now_ms: i64,
    ) -> Vec<Line<'static>> {
        let id = self.entries[entry_idx].primary_id();
        let key = (
            id,
            self.entries[entry_idx].version,
            width,
            self.entries[entry_idx].collapsed,
            false,
        );
        let rows = if let Some(rows) = self.cache.get(&key) {
            rows.lines.clone()
        } else {
            self.work.measured += 1;
            self.materialize(entry_idx, width, false, now_ms)
        };
        self.cached_ids.insert(id);
        rows
    }

    /// Paint the sticky prompt strip over the top rows of the viewport.
    ///
    /// The strip is a pure overlay: screen row `i` keeps showing virtual row
    /// `scroll_top + i`. It borrows the prompt's own painted rows — blank
    /// block vpads at both ends are dropped — and shows them from the first
    /// displayable line down. The Grok shrink math reduces that count to one
    /// line as the prompt scrolls away, and the next prompt pushes the strip
    /// off from row 0. Scroll offsets, anchors, fold state and the composer are
    /// never adjusted. Strip rows carry the prompt's stable node id so a click
    /// can jump back to the inline block.
    fn apply_sticky_prompt_header(
        &mut self,
        visible: &mut [(Option<u64>, Option<usize>, bool, Line<'static>)],
        height: u16,
        body_width: u16,
        gutter: u16,
        selection_bar: &'static str,
        content_width: u16,
        now_ms: i64,
    ) -> u16 {
        /// A tiny window must not be eaten by the strip: disable sticky prompt
        /// when height <= 12 (covering 44×12 / 44×7) or keep at least two content rows.
        const MIN_STICKY_CONTENT_ROWS: u16 = 2;
        if height <= 12 || visible.is_empty() {
            return 0;
        }
        let Some((pinned_idx, next_idx)) = self.sticky_prompt_candidates(self.scroll_top) else {
            return 0;
        };
        let Some(mut pinned) = self.prompt_descriptor(pinned_idx) else {
            return 0;
        };
        let rows = self.measured_prompt_rows(pinned_idx, body_width, now_ms);
        // y_virtual starts at the card, while cached rows include its preceding gap.
        let rows = &rows[usize::from(self.entries[pinned_idx].gap_before)..];
        // Keep the scrolled portion readable until the entire prompt
        // leaves the screen. Replacing its tail with its head would skip text.
        if self.standard_timeline() && self.scroll_top < pinned.y_virtual + rows.len() {
            return 0;
        }
        // Only displayable content rows: the inline block's leading/trailing
        // vpads are not a message line and would otherwise become the visible
        // one-line header (or a blank separator).
        let content_start = rows
            .iter()
            .position(|line| !prompt_row_is_blank(line))
            .unwrap_or(0);
        let content_end = rows
            .iter()
            .rposition(|line| !prompt_row_is_blank(line))
            .map(|idx| idx + 1)
            .unwrap_or(content_start);
        if content_end <= content_start {
            return 0;
        }
        let content = &rows[content_start..content_end];
        pinned.full_height = content.len().clamp(1, u16::MAX as usize) as u16;
        let mut prompts = vec![pinned];
        if let Some(next_idx) = next_idx
            && let Some(next) = self.prompt_descriptor(next_idx)
        {
            prompts.push(next);
        }
        let layout = compute_sticky_layout(self.scroll_top, height, &prompts);
        let header_rows = layout.header_screen_rows();
        if header_rows == 0
            || header_rows.saturating_add(MIN_STICKY_CONTENT_ROWS) > height
            || header_rows as usize > visible.len()
        {
            return 0;
        }
        // Blank every strip row first: clipped/pushed edges are real blank
        // rows, never stale content showing through.
        for slot in visible.iter_mut().take(header_rows as usize) {
            *slot = (None, None, false, Line::from(""));
        }
        let selected_node = (self.focus == FullscreenFocus::Timeline)
            .then_some(self.selected_id)
            .flatten();
        if let Some(pushed) = layout.pushed {
            let node_id = self.entries[pushed.entry_idx].primary_id();
            for offset in 0..pushed.render_height as usize {
                let Some(line) = content.get(offset).cloned() else {
                    break;
                };
                let slot = &mut visible[offset];
                *slot = sticky_row(
                    line,
                    node_id,
                    offset,
                    selected_node == Some(node_id),
                    gutter,
                    selection_bar,
                    content_width,
                    body_width,
                );
            }
        }
        if let Some(pinned) = layout.pinned {
            let node_id = self.entries[pinned.entry_idx].primary_id();
            for offset in 0..pinned.render_height as usize {
                let Some(line) = content.get(offset).cloned() else {
                    break;
                };
                let Some(slot) = visible.get_mut(offset) else {
                    break;
                };
                *slot = sticky_row(
                    line,
                    node_id,
                    offset,
                    selected_node == Some(node_id),
                    gutter,
                    selection_bar,
                    content_width,
                    body_width,
                );
            }
        }
        header_rows
    }

    /// build the per-frame rail window from the one turn anchor table.
    /// Tick positions encode turn ORDER, never scroll proportion.
    fn rail_geometry(&self, width: u16, height: u16) -> Option<TimelineRail> {
        let turn_count = self.turn_starts.len();
        if turn_count < TIMELINE_RAIL_MIN_TURNS || height < TIMELINE_RAIL_MIN_HEIGHT {
            return None;
        }
        let max_ticks = height.saturating_sub(2) as usize;
        if max_ticks == 0 {
            return None;
        }
        let active_index = self
            .last_row_ids
            .iter()
            .flatten()
            .next()
            .copied()
            .map(|id| self.turn_starts.partition_point(|a| a.node_id <= id))
            .and_then(|idx| idx.checked_sub(1));
        let at_bottom =
            self.follow || self.scroll_top.saturating_add(height as usize) >= self.last_total_rows;
        let start = if turn_count <= max_ticks {
            0
        } else {
            let tail_start = turn_count - max_ticks;
            let active = active_index.unwrap_or(turn_count - 1);
            if at_bottom {
                active.min(tail_start)
            } else {
                active.saturating_sub(max_ticks / 2).min(tail_start)
            }
        };
        let end = (start + max_ticks).min(turn_count);
        let ticks: Vec<u64> = self.turn_starts[start..end]
            .iter()
            .map(|anchor| anchor.number)
            .collect();
        let total_rows = ticks.len() + 2;
        let top = height.saturating_sub(total_rows as u16) / 2;
        let active = active_index.map(|idx| self.turn_starts[idx].number);
        let up_target = active_index
            .and_then(|idx| idx.checked_sub(1))
            .map(|idx| self.turn_starts[idx].number);
        let down_target = match active_index {
            Some(idx) => self.turn_starts.get(idx + 1).map(|anchor| anchor.number),
            None => self.turn_starts.first().map(|anchor| anchor.number),
        };
        Some(TimelineRail {
            x: width.saturating_sub(2),
            height,
            ticks,
            ticks_y: top + 1,
            up_y: top,
            down_y: top + 1 + (end - start) as u16,
            active,
            up_target,
            down_target,
        })
    }

    pub(crate) fn position_scroll(
        &mut self,
        total: usize,
        height: u16,
        preserve_manual_scroll: bool,
    ) {
        let selected_index = self
            .selected_id
            .and_then(|id| self.entry_index.get(&id).copied());
        let selected_start = selected_index.map(|idx| self.bit_prefix(idx));
        let selected_height = selected_index.map(|idx| self.est_rows[idx]).unwrap_or(1);
        if preserve_manual_scroll {
            // A wheel action already chose an explicit row offset. Do not let
            // the previous frame's selection/anchor overwrite it while this
            // frame converges exact cache heights.
        } else if self.follow {
            self.scroll_top = total.saturating_sub(height as usize);
        } else if let Some(anchor) = self.anchor
            && let Some(index) = self.entry_index.get(&anchor.node_id).copied()
        {
            let start = self.bit_prefix(index);
            // Width and fold changes can make the anchored node shorter than
            // it was when the node-local row was captured. Keep the anchor on
            // that node instead of letting a stale offset spill into later
            // history. The clamped value is persisted by `viewport` only after
            // the cache neighbourhood converges on exact heights — never here,
            // where `est_rows[index]` may still be an O(1) under-estimate.
            let row_offset = anchor
                .row_offset
                .min(self.est_rows[index].saturating_sub(1));
            let target = start.saturating_add(row_offset);
            // Crossing the sticky threshold on resize or a warm bind must
            // leave the anchored line visible below the newly pinned prompt.
            let clearance = usize::from(
                height > 12
                    && anchor.viewport_offset == 0
                    && self.selected_id.is_none()
                    && self.entries[index].kind != FullscreenNodeKind::User
                    && self.sticky_prompt_candidates(target).is_some(),
            );
            self.scroll_top = target.saturating_sub(anchor.viewport_offset.max(clearance));
            // （修复）：anchor 分支跳过底部钳制。短会话（总行数不足
            // 两屏）里，前向 ⇧L//jump 落点锚在 `total - height` 之内到不了
            // 视口顶 —— 旧钳制把 scroll_top 压回底部，落点组头悬在视口上缘
            // 之外、页头仍读前一回合、PageDown 无行程（取证）。
            // 固定锚优先于底部边界：允许 scroll_top 越过 `total - height`，
            // 锚定组头真正贴顶，尾部以下渲染空白 pad；用户滚轮/PageDown/
            // follow 或新内容到达后自然收回钳制区。
            return;
        } else if let Some(start) = selected_start {
            // Sticky non-occlusion: when scrolling upward to reveal a
            // non-prompt entry under a tall viewport where the 1-line sticky
            // prompt strip can be active, keep 1 row of clearance above `start`
            // so the strip never covers the newly selected row.
            let sticky_clearance = usize::from(
                height > 12
                    && selected_index
                        .is_some_and(|idx| self.entries[idx].kind != FullscreenNodeKind::User)
                    && self.sticky_prompt_candidates(start).is_some(),
            );
            let target_top = start.saturating_sub(sticky_clearance);
            if target_top < self.scroll_top {
                self.scroll_top = target_top;
            }
            let bottom = start + selected_height;
            if selected_height + sticky_clearance > height as usize
                && selected_index.is_some_and(|idx| self.entries[idx].failed)
            {
                // Oversized diagnostic previews open at their title. Manual
                // scroll and pinned anchors are handled above.
                self.scroll_top = target_top;
            } else if bottom > self.scroll_top + height as usize {
                self.scroll_top = bottom.saturating_sub(height as usize);
            }
        }
        self.scroll_top = self.scroll_top.min(total.saturating_sub(height as usize));
    }

    fn usage_meta_rows(
        &self,
        entry: &ProjectedNode,
        source: Option<&FullscreenNode>,
        body_width: u16,
    ) -> usize {
        if (entry.kind == FullscreenNodeKind::Assistant
            || (entry.kind == FullscreenNodeKind::Error
                && source.is_some_and(|n| missing_image(n.error_code.as_deref()))
                && !entry.collapsed))
            && !entry.shadowed
            && self.inline_usage(entry.kind)
        {
            source
                .and_then(|node| node.usage_meta.as_deref())
                .map(|meta| {
                    wrap_plain(
                        meta,
                        (body_width as usize).saturating_sub(2).max(1),
                        crate::theme::muted(),
                    )
                    .len()
                })
                .unwrap_or(0)
        } else {
            0
        }
    }

    pub(crate) fn cache_bounds(&self, total: usize, height: u16) -> (usize, usize) {
        let start = self
            .scroll_top
            .saturating_sub(height as usize * CACHE_PAGES);
        let end = (self.scroll_top + height as usize * (CACHE_PAGES + 2)).min(total);
        (start, end)
    }
}

/// Whether a painted prompt row carries no displayable text (a block vpad or
/// an empty content line). The sticky strip trims these at both ends so the
/// one-line header is always part of the original message, never blank chrome.
pub(super) fn prompt_row_is_blank(line: &Line<'static>) -> bool {
    line.spans
        .iter()
        .skip(2)
        .all(|span| span.content.trim().is_empty())
}

fn row_needs_gutter(line: &Line<'_>) -> bool {
    line.spans
        .iter()
        .any(|span| span.style.bg.is_some() || !span.content.trim().is_empty())
}

fn has_timeline_rail(line: &Line<'_>) -> bool {
    line.spans
        .first()
        .is_some_and(|s| s.content == crate::theme::glyphs().timeline_rail.unicode)
}

/// Inline and sticky rows both own a single focus marker. Clear the
/// semantic rail and prompt surface before applying the selection fill.
/// Return the inserted byte count for source-backed selection ranges.
fn dress_timeline_row(
    line: &mut Line<'static>,
    semantic_rail: bool,
    selected: bool,
    gutter: u16,
    selection_bar: &'static str,
    content_width: u16,
    body_width: u16,
    cover_blank_when_selected: bool,
) {
    if !row_needs_gutter(line) && !(selected && cover_blank_when_selected) {
        if selected {
            line.style = line.style.patch(crate::theme::selection_row_style());
        }
        return;
    }
    if gutter > 0 {
        let move_glyph = selected
            && semantic_rail
            && line
                .spans
                .first()
                .is_some_and(|s| s.content == selection_bar);
        let marker = if selected {
            let focus = crate::theme::picker_label(true);
            if semantic_rail && has_timeline_rail(line) {
                for span in &mut line.spans {
                    span.style.bg = None;
                }
                line.spans[0].style = focus;
                Span::raw(" ")
            } else {
                Span::styled(
                    crate::theme::timeline_rail().unwrap_or(selection_bar),
                    focus,
                )
            }
        } else {
            Span::raw(" ")
        };
        if move_glyph {
            line.spans[0] = Span::raw(" ");
        }
        line.spans.insert(0, marker);
    }
    if selected {
        let width = if gutter > 0 {
            content_width
        } else {
            body_width
        };
        *line = crate::selection::selected(std::mem::take(line), width as usize);
    }
}

/// Apply the viewport's shared focus-gutter/selection dressing to one sticky
/// strip row, so the pinned prompt looks exactly like its inline form and can
/// carry the selection band. `local_row` is the prompt-content offset.
#[allow(clippy::too_many_arguments)]
fn sticky_row(
    line: Line<'static>,
    node_id: u64,
    local_row: usize,
    selected: bool,
    gutter: u16,
    selection_bar: &'static str,
    content_width: u16,
    body_width: u16,
) -> (Option<u64>, Option<usize>, bool, Line<'static>) {
    let mut styled = line;
    dress_timeline_row(
        &mut styled,
        true,
        selected,
        gutter,
        selection_bar,
        content_width,
        body_width,
        true,
    );
    (Some(node_id), Some(local_row), local_row == 0, styled)
}

/// per-frame wall clock for same-day/cross-day timestamp formatting
/// (render input only; the fold stays event-pure).
fn frame_clock_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}
