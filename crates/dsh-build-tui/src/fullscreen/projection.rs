//! Reader/document projection: all text comes from the existing presentation
//! DTOs; the reader itself owns only its prepared view of that source.

use super::*;

struct TimelineSpacing {
    semantic: bool,
    card: bool,
    between: bool,
    tail: bool,
}

impl TimelineSpacing {
    fn new(height: u16) -> Self {
        Self {
            semantic: height >= 10,
            card: height >= 6,
            between: height >= 4,
            tail: height >= 5,
        }
    }
}

impl ProjectedNode {
    fn continues_with(&self, next: &Self) -> bool {
        use FullscreenNodeKind::{Thinking, Tool};
        if self.failed || self.stopped || next.failed || next.stopped {
            return false;
        }
        self.kind == next.kind
            || matches!((self.kind, next.kind), (Thinking, Tool) | (Tool, Thinking))
    }

    pub(super) fn content_start(&self) -> usize {
        usize::from(self.gap_before) + usize::from(self.card_pad && !self.shadowed)
    }
}

impl PresentationModel {
    fn timeline_execution_rows<'a>(
        &self,
        entry: &ProjectedNode,
        source: &'a FullscreenNode,
        width: usize,
    ) -> std::borrow::Cow<'a, [String]> {
        if entry.group_header {
            return std::borrow::Cow::Borrowed(&[]);
        }
        let rows = source.execution_rows();
        if !entry.collapsed || source.execution_status_rows == rows.len() {
            return std::borrow::Cow::Borrowed(rows);
        }
        // Channel names, counters and spill paths can grow on every batch.
        // Only their folded summary has a one-line budget. Status stays intact.
        let (status, hints) = rows.split_at(source.execution_status_rows);
        let indent = if entry.kind == FullscreenNodeKind::Tool {
            crate::render::tool::fullscreen_card_subordinate_column()
        } else {
            2
        };
        let inner = width.saturating_sub(entry.branch_width() + indent).max(1);
        let mut rows = status.to_vec();
        rows.push(crate::render::tool::fit(&hints.join(" · "), inner));
        std::borrow::Cow::Owned(rows)
    }

    pub(super) fn expand_patch_by_default(&self) -> bool {
        self.is_verbose_preset() || self.is_custom_preset() || self.is_debug_preset()
    }

    pub(super) fn patch_layout(
        &self,
        entry: &ProjectedNode,
        width: usize,
    ) -> Option<crate::render::tool::PatchCard> {
        let node = self.source_node(entry.first_id())?;
        if node.patch_rows.is_empty() || entry.shadowed || entry.group_header {
            return None;
        }
        let width = width.saturating_sub(entry.branch_width());
        let raw_files = if self.is_debug_preset()
            && self.debug_detail(entry, self.selected_id == Some(entry.primary_id()))
            && node.patch_open.is_none()
            && (!node.has_patch_context()
                || matches!(
                    node.patch_rows.first(),
                    Some(crate::render::tool::PatchRow::Status(k::PATCH_SUCCESS))
                ))
            && crate::render::tool::raw_result_plain_text(node.raw_result.as_ref())
                .is_some_and(|s| !s.trim().is_empty())
        {
            crate::render::tool::extract_file_change_facts(
                node.view.as_ref(),
                "apply_patch",
                node.raw_arguments.as_deref(),
                node.result_meta.as_ref(),
                node.raw_result.as_ref(),
                node.settled,
                node.failed,
                node.result_is_error,
                node.working_dir.as_deref(),
            )
        } else {
            None
        };
        Some(crate::render::tool::patch_card(
            &node.patch_rows,
            width,
            node.patch_open,
            entry.collapsed,
            node.patch_failed(),
            node.failure_reason.as_deref(),
            raw_files.as_ref(),
        ))
    }

    pub(super) fn document_rows(&self) -> usize {
        let spacing = TimelineSpacing::new(self.last_height);
        let patch_tail = !spacing.semantic
            && self
                .entries
                .iter()
                .rev()
                .take(self.last_height.into())
                .take_while(|entry| {
                    self.entries
                        .last()
                        .is_some_and(|last| last.turn_scope == entry.turn_scope)
                })
                .any(|entry| {
                    entry.kind == FullscreenNodeKind::Tool
                        && !entry.shadowed
                        && self
                            .source_node(entry.first_id())
                            .is_some_and(|n| !n.patch_rows.is_empty())
                });
        self.est_total + usize::from(self.est_total > 0 && spacing.tail && !patch_tail)
    }

    fn debug_detail(&self, entry: &ProjectedNode, selected: bool) -> bool {
        if !entry.shadowed
            && !entry.group_header
            && let Some(node) = self.source_node(entry.first_id())
            && !node.patch_rows.is_empty()
        {
            return selected || (node.fold_touched && !entry.collapsed);
        }
        entry.kind == FullscreenNodeKind::Tool
            && !entry.group_header
            && !entry.shadowed
            && (!entry.collapsed
                || (selected
                    && !entry.failed
                    && !self
                        .source_node(entry.first_id())
                        .is_some_and(|node| node.unfinished)))
    }

    fn debug_boundary(&self, prev: &ProjectedNode, next: &ProjectedNode) -> bool {
        let abnormal = |entry: &ProjectedNode| {
            if entry.kind == FullscreenNodeKind::Tool
                && let Some(node) = self.source_node(entry.first_id())
            {
                entry.stopped
                    || node.unfinished
                    || crate::render::tool::tool_status_is_abnormal(
                        node.view.as_ref(),
                        entry.failed,
                    )
            } else {
                entry.failed || entry.stopped || entry.kind == FullscreenNodeKind::Error
            }
        };
        abnormal(prev)
            || abnormal(next)
            || (next.kind == FullscreenNodeKind::Step
                && self
                    .source_node(next.first_id())
                    .is_some_and(|node| node.step_end_seq != Some(node.seq)))
            || self.debug_detail(prev, self.debug_detail_selection == Some(prev.primary_id()))
    }

    fn space_entry(&mut self, idx: usize) {
        let spacing = TimelineSpacing::new(self.last_height);
        let user = FullscreenNodeKind::User;
        let footer = |entry: &ProjectedNode| {
            self.source_node(entry.first_id()).is_some_and(|n| {
                n.change.is_some() || n.display_item.as_deref() == Some("deliverables")
            })
        };
        let gap = idx > 0 && {
            let prev = &self.entries[idx - 1];
            let next = &self.entries[idx];
            if prev.kind == user || next.kind == user {
                spacing.between
            } else if self.is_debug_mode() {
                spacing.semantic && self.debug_boundary(prev, next)
            } else {
                spacing.semantic
                    && next.group_branch.is_none()
                    && (!prev.continues_with(next)
                        || (prev.kind == FullscreenNodeKind::Generic
                            && footer(prev) != footer(next)))
            }
        };
        let card = spacing.card && !self.is_debug_mode();
        let entry = &mut self.entries[idx];
        entry.gap_before = gap;
        entry.card_pad = card && entry.kind == user;
    }

    pub(crate) fn invalidate(&mut self, id: u64) {
        self.invalidate_content(id, false);
    }

    pub(super) fn invalidate_content(&mut self, id: u64, appended: bool) {
        if self.history_fold_active {
            // Mid-batch entries are never rendered; the batch-end rebuild
            // recreates every entry and clears the cache wholesale.
            return;
        }
        let projected_id = self
            .entry_index
            .get(&id)
            .map_or(id, |&idx| self.entries[idx].primary_id());
        if !appended
            && let Some(&index) = self.node_index.get(&source_id_for_selection(projected_id))
        {
            self.read_revision += 1;
            self.nodes[index].read_revision = self.read_revision;
        }
        self.cache
            .retain(|(node_id, _, _, _, _), _| *node_id != projected_id);
        self.cached_ids.remove(&projected_id);
        // Keep the cached projection entry's version/collapsed (and therefore
        // its cache key) in sync with the source node, and refresh its row
        // estimate. Without this the entry's cache key would go stale after
        // the first mutation and the frame would re-render the node forever.
        if let Some(&entry_idx) = self.entry_index.get(&id) {
            if self.entries[entry_idx].group_header {
                // Header version is the member version sum (note Deferred);
                // recompute it from the member nodes on any member bump.
                let sum = self.entries[entry_idx]
                    .member_ids
                    .as_deref()
                    .map(|ids| {
                        ids.iter()
                            .filter_map(|member| self.node_index.get(member))
                            .map(|&node_idx| self.nodes[node_idx].version)
                            .sum()
                    })
                    .unwrap_or(0);
                self.entries[entry_idx].version = sum;
            } else if let Some(&node_idx) = self.node_index.get(&id) {
                let node = &self.nodes[node_idx];
                let was_abnormal =
                    self.entries[entry_idx].failed || self.entries[entry_idx].stopped;
                let prev_settled = self.entries[entry_idx].settled;
                let prev_shadowed = self.entries[entry_idx].shadowed;
                self.entries[entry_idx].version = node.version;
                let open_thought = node.kind == FullscreenNodeKind::Thinking
                    && self.entries[entry_idx].group_branch.is_some()
                    && self.merges_thinking();
                self.entries[entry_idx].collapsed = node.collapsed && !open_thought;
                self.entries[entry_idx].foldable = node.foldable;
                self.entries[entry_idx].shadowed = node.shadowed;
                // the rendered TurnComplete marker is derived from this
                // fact, so an in-place set must reach the cached entry too.
                self.entries[entry_idx].turn_elapsed =
                    node.completion_elapsed(self.standard_timeline());
                // the projected entry carries
                // settled/failed copies too — keep them in sync so in-place
                // settles (compaction marker failure/orphan retitle, tool
                // result settle) can never render a stale running/failed
                // state from the entry copy.
                self.entries[entry_idx].settled = node.settled;
                self.entries[entry_idx].failed = node.failed;
                self.entries[entry_idx].stopped = node.stopped();
                // the Error row's glyph/tone reads the classified outcome;
                // an in-place turn/end settlement must reach the cached entry.
                self.entries[entry_idx].outcome = node.outcome;
                // in-place settles (compaction marker retitle, tool-result
                // title updates outside a run region) must reach the cached
                // projection entry — the viewport renders THIS title copy.
                self.entries[entry_idx].title = node.title.clone();
                let kind = self.entries[entry_idx].kind;
                let state_changed = prev_settled != node.settled || prev_shadowed != node.shadowed;
                if was_abnormal != (node.failed || node.stopped()) || self.is_debug_mode() {
                    self.space_entry(entry_idx);
                    self.refresh_gap(entry_idx + 1);
                }
                self.update_entry_estimate(entry_idx, self.last_width.max(1));
                if state_changed
                    && matches!(
                        kind,
                        FullscreenNodeKind::Assistant
                            | FullscreenNodeKind::Tool
                            | FullscreenNodeKind::TurnComplete
                    )
                {
                    self.refresh_turn_layout_flags(entry_idx);
                }
                return;
            }
            self.update_entry_estimate(entry_idx, self.last_width.max(1));
        }
    }

    pub(crate) fn standard_timeline(&self) -> bool {
        self.is_default_preset() || self.is_verbose_preset() || self.is_debug_preset()
    }

    pub(crate) fn inline_usage(&self, kind: FullscreenNodeKind) -> bool {
        (kind != FullscreenNodeKind::Assistant || !self.standard_timeline())
            && self
                .display_items
                .get("turnUsage")
                .copied()
                .unwrap_or(false)
    }

    pub(crate) fn is_default_preset(&self) -> bool {
        self.display_preset.as_deref() == Some("default")
    }

    pub(crate) fn is_verbose_preset(&self) -> bool {
        self.display_preset.as_deref() == Some("verbose")
    }

    pub(crate) fn is_debug_preset(&self) -> bool {
        self.display_preset.as_deref() == Some("debug")
    }

    pub(crate) fn is_custom_preset(&self) -> bool {
        self.display_preset.as_deref() == Some("custom")
    }

    /// Fullscreen Debug layout mode: gated strictly on the real `debug` preset
    /// (never inferred from `stepBoundary` in custom mode).
    pub(crate) fn is_debug_mode(&self) -> bool {
        self.is_debug_preset()
    }

    /// Fullscreen routine-activity folding: active in Default preset (or
    /// Custom when `mergeTools` is explicitly enabled), never in Detailed or
    /// Debug presets.
    pub(crate) fn is_default_merge_mode(&self) -> bool {
        !self.is_debug_preset()
            && !self.is_verbose_preset()
            && self
                .display_items
                .get("mergeTools")
                .copied()
                .unwrap_or(true)
    }

    pub(crate) fn merges_thinking(&self) -> bool {
        self.is_default_merge_mode()
            && (self.display_preset.is_some() || self.display_items.contains_key("mergeTools"))
            && self.thinking_default != ThinkingDefault::Expanded
    }

    /// Fullscreen Detailed adjacent same-operation grouping: gated strictly on
    /// the real `verbose` preset (never inferred from `turnUsage` in custom).
    pub(crate) fn is_detailed_group_mode(&self) -> bool {
        self.is_verbose_preset()
    }

    /// Fullscreen node visibility: hides `Step` boundaries in the Fullscreen
    /// `verbose` preset (where `display-catalog.ts` keeps `stepBoundary: true`
    /// for Minimal `showStep`), while honoring explicit `stepBoundary` in
    /// Debug and Custom presets.
    pub(crate) fn entry_is_visible(&self, node: &FullscreenNode) -> bool {
        if let Some(role) = &node.change {
            return (node.display_item.is_none() || node.is_visible(&self.display_items))
                && self.change_visible(role);
        }
        if node.kind == FullscreenNodeKind::Step && self.is_verbose_preset() {
            return false;
        }
        if self.is_default_preset()
            && node.kind == FullscreenNodeKind::TurnComplete
            && (!self
                .display_items
                .get("turnTiming")
                .copied()
                .unwrap_or(true)
                || (node.turn_elapsed_ms.is_none()
                    && !matches!(
                        (node.turn_decode_ms, node.turn_decode_tokens),
                        (Some(ms), Some(tokens)) if ms > 0 && tokens > 0
                    )))
        {
            return false;
        }
        node.is_visible(&self.display_items)
    }

    /// Whether message timestamps render in Fullscreen: consumes the actual
    /// delivered `messageClock` item flag (off in standard `default`/`verbose`,
    /// on in `debug`, honoring `custom` and legacy-layer overrides), falling
    /// back to off for `default`/`verbose` and on otherwise when the key is
    /// omitted for backward compatibility.
    pub(crate) fn show_message_clock(&self) -> bool {
        if let Some(&on) = self.display_items.get("messageClock") {
            return on;
        }
        !matches!(self.display_preset.as_deref(), Some("default" | "verbose"))
    }

    /// Whether the turn-completion footer includes inspectable token usage.
    pub(crate) fn show_turn_usage_footer(&self) -> bool {
        if self.is_default_preset() {
            return false;
        }
        self.is_verbose_preset()
            || self.is_debug_preset()
            || self
                .display_items
                .get("turnUsage")
                .copied()
                .unwrap_or(false)
    }

    /// Whether `e` may expand turn-completion token usage detail: disabled in
    /// the Fullscreen `default` preset so `e` falls through to normal fold
    /// toggling on the selected item, while preserved in `verbose`/`debug`,
    /// `custom`, and legacy un-presetted models.
    pub(crate) fn can_expand_completion_usage(&self) -> bool {
        !self.is_default_preset()
    }

    /// Cache key's 5th boolean: completion hover on `TurnComplete`, or
    /// Debug-mode selection expansion on individual `Tool` rows.
    pub(crate) fn entry_extra_variant(&self, entry_idx: usize) -> bool {
        let entry = &self.entries[entry_idx];
        if entry.kind == FullscreenNodeKind::TurnComplete {
            self.completion_hover == Some(entry.primary_id())
        } else if self.is_debug_mode()
            && entry.kind == FullscreenNodeKind::Tool
            && !entry.group_header
        {
            self.selected_id == Some(entry.primary_id())
        } else {
            false
        }
    }

    pub(crate) fn is_bridgeable_node(&self, node_idx: usize) -> bool {
        if !self.is_default_merge_mode() && !self.is_detailed_group_mode() {
            return false;
        }
        let node = &self.nodes[node_idx];
        self.entry_is_visible(node)
            && node.collapsed
            && !node.fold_touched
            && !node.shadowed
            && ((node.kind == FullscreenNodeKind::Thinking
                && !self.merges_thinking()
                && node.settled
                && self.thinking_default != ThinkingDefault::Expanded)
                || (node.settled
                    && node.kind == FullscreenNodeKind::Generic
                    && (node.routine_context || node.timeline_companion)))
    }

    fn prev_non_bridged_visible(&self, start: isize) -> Option<usize> {
        let mut cursor = start;
        while cursor >= 0 {
            let idx = cursor as usize;
            if self.entry_is_visible(&self.nodes[idx]) && !self.is_bridgeable_node(idx) {
                return Some(idx);
            }
            cursor -= 1;
        }
        None
    }

    fn next_non_bridged_visible(&self, start: usize) -> Option<usize> {
        let mut cursor = start;
        while cursor < self.nodes.len() {
            if self.entry_is_visible(&self.nodes[cursor]) && !self.is_bridgeable_node(cursor) {
                return Some(cursor);
            }
            cursor += 1;
        }
        None
    }

    pub(crate) fn can_share_run(&self, prev_idx: usize, cur_idx: usize) -> bool {
        if [prev_idx, cur_idx]
            .iter()
            .any(|&i| tool_name_of(&self.nodes[i]) == Some("ask_user_question"))
            || self.nodes[prev_idx].group_epoch != self.nodes[cur_idx].group_epoch
        {
            return false;
        }
        if self.is_detailed_group_mode() {
            match (
                tool_op_group_key_and_verb(&self.nodes[prev_idx]),
                tool_op_group_key_and_verb(&self.nodes[cur_idx]),
            ) {
                (Some((prev_key, _)), Some((cur_key, _))) => prev_key == cur_key,
                _ => false,
            }
        } else {
            self.is_default_merge_mode()
        }
    }

    fn build_group_header(&self, run: &[usize], nested: bool) -> ProjectedNode {
        let first_idx = run[0];
        let first_id = self.nodes[first_idx].id;
        let key = if nested {
            first_id | SUBGROUP_MASK
        } else {
            first_id
        };
        let expanded = self.expanded_tool_groups.contains(&key);
        let member_ids = run.iter().map(|&i| self.nodes[i].id).collect::<Vec<_>>();
        let version = run.iter().map(|&i| self.nodes[i].version).sum();
        if nested || self.is_detailed_group_mode() {
            let tool_run: Vec<usize> = run
                .iter()
                .copied()
                .filter(|&i| self.nodes[i].kind == FullscreenNodeKind::Tool)
                .collect();
            let (op_key, verb) = tool_op_group_key_and_verb(&self.nodes[first_idx])
                .unwrap_or_else(|| (String::new(), tr(k::TOOL_ACTION_CALL).to_string()));
            let is_file_op = matches!(op_key.as_str(), "read" | "edit" | "patch");
            let mut seen_targets: HashSet<String> = HashSet::new();
            let mut targets: Vec<String> = Vec::new();
            for &i in &tool_run {
                let node = &self.nodes[i];
                if matches!(op_key.as_str(), "edit" | "patch") {
                    if let Some(facts) = crate::render::tool::extract_file_change_facts(
                        node.view.as_ref(),
                        tool_name_of(node).unwrap_or(""),
                        node.raw_arguments.as_deref(),
                        node.result_meta.as_ref(),
                        node.raw_result.as_ref(),
                        node.settled,
                        node.failed,
                        node.result_is_error,
                        node.working_dir.as_deref(),
                    ) {
                        for path in facts.display_paths() {
                            if !path.is_empty() && seen_targets.insert(path.clone()) {
                                targets.push(path);
                            }
                        }
                    }
                    continue;
                }
                let target = tool_group_target(node);
                if !target.is_empty() && seen_targets.insert(target.clone()) {
                    targets.push(target);
                }
            }
            let target_str = if targets.is_empty() {
                None
            } else if targets.len() <= 3 {
                Some(targets.join(" · "))
            } else {
                Some(format!("{} …", targets[..3].join(" · ")))
            };
            let (group_res, group_compact_res, group_res_warning) =
                summarize_detailed_run_result(&self.nodes, &tool_run);
            return ProjectedNode {
                selection_id: group_selection_id(key),
                first_id,
                member_ids: Some(member_ids),
                kind: FullscreenNodeKind::Tool,
                title: Arc::from(format!("{verb} × {}", tool_run.len())),
                collapsed: !expanded,
                foldable: true,
                settled: true,
                failed: false,
                stopped: false,
                outcome: TurnOutcome::Neutral,
                shadowed: false,
                version,
                group_header: true,
                group_branch: None,
                turn_elapsed: None,
                turn_scope: self.nodes[first_idx].turn_scope,
                is_final_assistant: false,
                gap_before: false,
                card_pad: false,
                batch_columns: None,
                group_count: tool_run.len(),
                group_verb: Some(verb),
                group_target: target_str,
                group_target_paths: (is_file_op && !targets.is_empty()).then_some(targets),
                group_result: group_res,
                group_compact_result: group_compact_res,
                group_result_warning: group_res_warning,
                group_type_counts: None,
            };
        }
        let type_counts = default_group_type_counts(&self.nodes, run, self.merges_thinking());
        let title = default_group_title(&type_counts);
        ProjectedNode {
            selection_id: group_selection_id(key),
            first_id,
            member_ids: Some(member_ids),
            kind: FullscreenNodeKind::Tool,
            title: Arc::from(title),
            collapsed: !expanded,
            foldable: true,
            settled: true,
            failed: false,
            stopped: false,
            outcome: TurnOutcome::Neutral,
            shadowed: false,
            version,
            group_header: true,
            group_branch: None,
            turn_elapsed: None,
            turn_scope: self.nodes[first_idx].turn_scope,
            is_final_assistant: false,
            gap_before: false,
            card_pad: false,
            batch_columns: None,
            group_count: type_counts.iter().map(|segment| segment.count).sum(),
            group_verb: None,
            group_target: None,
            group_target_paths: None,
            group_result: None,
            group_compact_result: None,
            group_result_warning: false,
            group_type_counts: Some(type_counts),
        }
    }

    /// Full rebuild of the cached projection (visible order + tool-run
    /// merging), its estimates and the id → entry map. Runs only when an
    /// event structurally changes the projection — never on an idle frame.
    pub(crate) fn rebuild_projection(&mut self) {
        let visible: Vec<usize> = self
            .nodes
            .iter()
            .enumerate()
            .filter_map(|(index, node)| self.entry_is_visible(node).then_some(index))
            .collect();
        self.work.projected_scanned += visible.len();
        let mut entries: Vec<ProjectedNode> = Vec::with_capacity(self.entries.len() + 4);
        self.push_grouped_slice(&mut entries, &visible);
        let mut seg_start = 0usize;
        while seg_start < entries.len() {
            let scope = entries[seg_start].turn_scope;
            let mut seg_end = seg_start + 1;
            while seg_end < entries.len() && entries[seg_end].turn_scope == scope {
                seg_end += 1;
            }
            apply_layout_flags_for_scope(
                &self.nodes,
                &mut entries[seg_start..seg_end],
                self.display_preset.as_deref(),
            );
            seg_start = seg_end;
        }
        self.entries = entries;
        self.cache.clear();
        self.cached_ids.clear();
        for idx in 0..self.entries.len() {
            self.space_entry(idx);
        }
        self.rebuild_estimates_and_index();
    }

    /// A Default batch may contain one command. Opening a batch reveals
    /// adjacent operation summaries, each independently expandable.
    pub(crate) fn push_run_entries(&self, out: &mut Vec<ProjectedNode>, run: &[usize]) {
        if self.is_default_merge_mode() {
            self.push_default_run_entries(out, run);
            return;
        }
        let tool_count = run
            .iter()
            .filter(|&&i| self.nodes[i].kind == FullscreenNodeKind::Tool)
            .count();
        if tool_count < 2 {
            for &i in run {
                out.push(self.single_entry(i));
            }
            return;
        }
        let header = self.build_group_header(run, false);
        let expanded = !header.collapsed;
        out.push(header);
        if expanded {
            let len = run.len();
            for (idx, &i) in run.iter().enumerate() {
                let mut entry = self.single_entry(i);
                entry.group_branch = Some(if idx + 1 == len {
                    TreeBranch::Last
                } else {
                    TreeBranch::Middle
                });
                out.push(entry);
            }
        }
    }

    fn push_default_run_entries(&self, out: &mut Vec<ProjectedNode>, run: &[usize]) {
        if run.is_empty() {
            return;
        }
        let header = self.build_group_header(run, false);
        let expanded = !header.collapsed;
        out.push(header);
        if !expanded {
            return;
        }
        if self.merges_thinking()
            && run
                .iter()
                .any(|&i| self.nodes[i].kind == FullscreenNodeKind::Thinking)
        {
            for (pos, &idx) in run.iter().enumerate() {
                let mut entry = self.single_entry(idx);
                if !self.nodes[idx].fold_touched {
                    entry.collapsed = false;
                }
                entry.group_branch = Some(if pos + 1 == run.len() {
                    TreeBranch::Last
                } else {
                    TreeBranch::Middle
                });
                out.push(entry);
            }
        } else if self.is_default_preset() {
            let start = out.len();
            let mut rest = run;
            while let Some(&first) = rest.first() {
                let key = tool_op_group_key_and_verb(&self.nodes[first]);
                let count = {
                    1 + rest[1..]
                        .iter()
                        .take_while(|&&idx| {
                            key.is_some() && tool_op_group_key_and_verb(&self.nodes[idx]) == key
                        })
                        .count()
                };
                let (siblings, tail) = rest.split_at(count);
                let mut entry = if count > 1 {
                    self.build_group_header(siblings, true)
                } else {
                    let mut single = self.single_entry(first);
                    single.collapsed = false;
                    single
                };
                entry.group_branch = (run.len() > 1).then_some(if tail.is_empty() {
                    TreeBranch::Last
                } else {
                    TreeBranch::Middle
                });
                let show_members = entry.group_header && !entry.collapsed;
                out.push(entry);
                if show_members {
                    for &idx in siblings {
                        let mut child = self.single_entry(idx);
                        child.collapsed = false;
                        child.group_branch = Some(TreeBranch::Nested);
                        out.push(child);
                    }
                }
                rest = tail;
            }
            for row in &mut out[start..] {
                if row.group_branch != Some(TreeBranch::Nested) {
                    row.batch_columns = Some((usize::MAX, usize::MAX));
                }
            }
        } else {
            let len = run.len();
            let expand_single_body = self.display_preset.is_none();
            for (idx, &i) in run.iter().enumerate() {
                let mut entry = self.single_entry(i);
                if expand_single_body && len == 1 {
                    entry.collapsed = false;
                }
                entry.group_branch = (len > 1).then_some(if idx + 1 == len {
                    TreeBranch::Last
                } else {
                    TreeBranch::Middle
                });
                out.push(entry);
            }
        }
    }

    fn push_grouped_slice(&self, out: &mut Vec<ProjectedNode>, slice: &[usize]) {
        let mut run: Vec<usize> = Vec::new();
        let mut pending_bridge: Vec<usize> = Vec::new();
        for &idx in slice {
            if !run.is_empty() && self.is_bridgeable_node(idx) {
                pending_bridge.push(idx);
                continue;
            }
            let mergeable = self.is_run_member(idx);
            let continues = mergeable
                && run
                    .last()
                    .is_some_and(|&prev| self.can_share_run(prev, idx));
            if continues {
                // Keep bridged Thinking / routine runtime-context in original
                // order inside the run so expanding the group reveals them.
                run.append(&mut pending_bridge);
                run.push(idx);
            } else {
                self.push_run_entries(out, &run);
                run.clear();
                for bridged in pending_bridge.drain(..) {
                    out.push(self.single_entry(bridged));
                }
                if mergeable {
                    run.push(idx);
                } else {
                    out.push(self.single_entry(idx));
                }
            }
        }
        self.push_run_entries(out, &run);
        for bridged in pending_bridge {
            out.push(self.single_entry(bridged));
        }
    }

    pub(crate) fn single_entry(&self, node_idx: usize) -> ProjectedNode {
        let node = &self.nodes[node_idx];
        ProjectedNode {
            selection_id: node.id,
            first_id: node.id,
            member_ids: None,
            kind: node.kind,
            title: node.title.clone(),
            collapsed: node.collapsed,
            foldable: node.foldable,
            settled: node.settled,
            failed: node.failed,
            stopped: node.stopped(),
            outcome: node.outcome,
            shadowed: node.shadowed,
            version: node.version,
            group_header: false,
            group_branch: None,
            turn_elapsed: node.completion_elapsed(self.standard_timeline()),
            turn_scope: node.turn_scope,
            is_final_assistant: false,
            gap_before: false,
            card_pad: false,
            batch_columns: None,
            group_count: 0,
            group_verb: None,
            group_target: None,
            group_target_paths: None,
            group_result: None,
            group_compact_result: None,
            group_result_warning: false,
            group_type_counts: None,
        }
    }

    /// Recompute layout flags only for the turn scope containing `anchor_idx`
    /// (O(log N + turn_len), never full history).
    fn refresh_turn_layout_flags(&mut self, anchor_idx: usize) {
        if self.entries.is_empty() {
            return;
        }
        let clamped = anchor_idx.min(self.entries.len() - 1);
        let scope = self.entries[clamped].turn_scope;
        self.refresh_turn_scope_layout_flags(scope);
    }

    pub(crate) fn refresh_turn_scope_layout_flags(&mut self, scope: u64) {
        if self.entries.is_empty() {
            return;
        }
        let seg_start = self.entries.partition_point(|e| e.turn_scope < scope);
        let seg_end = self.entries.partition_point(|e| e.turn_scope <= scope);
        if seg_start >= seg_end {
            return;
        }
        let before: Vec<bool> = self.entries[seg_start..seg_end]
            .iter()
            .map(|e| e.is_final_assistant)
            .collect();
        apply_layout_flags_for_scope(
            &self.nodes,
            &mut self.entries[seg_start..seg_end],
            self.display_preset.as_deref(),
        );
        let width = self.last_width.max(1);
        for (offset, old) in before.into_iter().enumerate() {
            let idx = seg_start + offset;
            let entry = &self.entries[idx];
            if old != entry.is_final_assistant {
                let id = entry.primary_id();
                self.cache.retain(|(node_id, _, _, _, _), _| *node_id != id);
                self.cached_ids.remove(&id);
                self.update_entry_estimate(idx, width);
            }
        }
    }

    /// Append one ordinary entry at the tail: entry, id → entry map, estimate
    /// and `est_total` are kept in sync; the Fenwick tree is rebuilt lazily at
    /// the next frame start (a growing tree cannot be point-updated).
    pub(crate) fn push_entry_tail(&mut self, entry: ProjectedNode, width: u16) {
        let entry_idx = self.entries.len();
        let is_user_prompt = entry.kind == FullscreenNodeKind::User && !entry.group_header;
        self.entries.push(entry);
        self.space_entry(entry_idx);
        if is_user_prompt {
            self.user_prompt_entries.push(entry_idx);
        }
        self.entry_index
            .insert(self.entries[entry_idx].primary_id(), entry_idx);
        let est = self.estimated_rows(&self.entries[entry_idx], width);
        self.work.estimate_computed += 1;
        self.est_rows.push(est);
        self.est_bit.push(0);
        self.est_total += est;
        self.tree_dirty = true;
        self.refresh_turn_layout_flags(entry_idx);
    }

    /// Incremental tail append for `push_node`. The new node either extends a
    /// trailing summary-group run, starts a new run, or lands as an ordinary
    /// single entry. Only the tail is inspected, so a push stays O(1)-ish
    /// instead of re-projecting the whole history.
    pub(crate) fn append_entry_tail(&mut self) {
        let Some(&new_idx) = self.node_index.get(&(self.next_id - 1)) else {
            return;
        };
        let width = self.last_width.max(1);
        if !self.entry_is_visible(&self.nodes[new_idx]) {
            // Even when tools are hidden (e.g. tools=false), a following tool
            // or error proves earlier assistant prose in the same turn is not
            // a final reply and must immediately lose `✦`.
            if matches!(
                self.nodes[new_idx].kind,
                FullscreenNodeKind::Tool | FullscreenNodeKind::Error
            ) {
                let scope = self.nodes[new_idx].turn_scope;
                self.refresh_turn_scope_layout_flags(scope);
            }
            return;
        }
        let mergeable = self.is_run_member(new_idx);
        if !mergeable || self.is_default_merge_mode() {
            self.push_entry_tail(self.single_entry(new_idx), width);
            if mergeable {
                self.rebuild_run_region(new_idx);
            }
            return;
        }
        // Mergeable tool: find the previous non-bridged visible node's entry.
        let mut cursor = new_idx;
        let mut crossed_bridge = false;
        let prev_visible = loop {
            if cursor == 0 {
                break None;
            }
            cursor -= 1;
            if !self.entry_is_visible(&self.nodes[cursor]) {
                continue;
            }
            if self.is_bridgeable_node(cursor) {
                crossed_bridge = true;
                continue;
            }
            break Some(cursor);
        };
        let Some(prev_idx) = prev_visible else {
            self.push_entry_tail(self.single_entry(new_idx), width);
            return;
        };
        let prev_mergeable = self.is_run_member(prev_idx);
        let Some(&prev_entry_idx) = self.entry_index.get(&self.nodes[prev_idx].id) else {
            self.push_entry_tail(self.single_entry(new_idx), width);
            return;
        };
        if !prev_mergeable || !self.can_share_run(prev_idx, new_idx) {
            self.push_entry_tail(self.single_entry(new_idx), width);
            return;
        }
        if crossed_bridge {
            self.push_entry_tail(self.single_entry(new_idx), width);
            self.rebuild_run_region(new_idx);
            return;
        }
        if self.entries[prev_entry_idx].group_header {
            // Case 1: extend a collapsed trailing group header.
            let mut run: Vec<usize> = self.entries[prev_entry_idx]
                .member_ids
                .as_deref()
                .into_iter()
                .flatten()
                .filter_map(|id| self.node_index.get(id).copied())
                .collect();
            run.push(new_idx);
            let mut updated = self.build_group_header(&run, false);
            updated.gap_before = self.entries[prev_entry_idx].gap_before;
            let header_id = updated.primary_id();
            self.entries[prev_entry_idx] = updated;
            self.cache
                .retain(|(node_id, _, _, _, _), _| *node_id != header_id);
            self.cached_ids.remove(&header_id);
            self.entry_index
                .insert(self.nodes[new_idx].id, prev_entry_idx);
            self.update_entry_estimate(prev_entry_idx, width);
            return;
        }
        // The previous entry is an ordinary tool entry. If it is the last
        // member of an EXPANDED group (including 2+ member groups), walk back
        // past sibling member rows to locate the real group header.
        let expanded_header_idx = if self.entries[prev_entry_idx].group_branch.is_some() {
            let mut cursor = prev_entry_idx;
            while cursor > 0 && self.entries[cursor].group_branch.is_some() {
                cursor -= 1;
            }
            (self.entries[cursor].group_header
                && self.entries[cursor]
                    .member_ids
                    .as_deref()
                    .and_then(|ids| ids.last())
                    == Some(&self.nodes[prev_idx].id))
            .then_some(cursor)
        } else {
            None
        };
        if let Some(header_idx) = expanded_header_idx {
            // Case 2: extend an expanded group with a member entry.
            let mut run: Vec<usize> = self.entries[header_idx]
                .member_ids
                .as_deref()
                .into_iter()
                .flatten()
                .filter_map(|id| self.node_index.get(id).copied())
                .collect();
            run.push(new_idx);
            let updated = self.build_group_header(&run, false);
            let header_id = updated.primary_id();
            self.entries[header_idx] = updated;
            self.cache
                .retain(|(node_id, _, _, _, _), _| *node_id != header_id);
            self.cached_ids.remove(&header_id);
            self.entries[prev_entry_idx].group_branch = Some(TreeBranch::Middle);
            let prev_id = self.entries[prev_entry_idx].primary_id();
            self.invalidate(prev_id);
            let mut new_entry = self.single_entry(new_idx);
            new_entry.group_branch = Some(TreeBranch::Last);
            self.push_entry_tail(new_entry, width);
            self.update_entry_estimate(header_idx, width);
            return;
        }
        // Case 3: a new two-member run replaces the trailing single entry
        // (the trailing entry is always the last one — invisible nodes never
        // produce entries — so the splice cannot shift anything behind it).
        let prev_id = self.entries[prev_entry_idx].primary_id();
        self.entry_index.remove(&prev_id);
        let run = [prev_idx, new_idx];
        let mut replacement = Vec::new();
        self.push_run_entries(&mut replacement, &run);
        let old_est = self.est_rows[prev_entry_idx];
        self.entries
            .splice(prev_entry_idx..=prev_entry_idx, replacement);
        let mut new_ests = Vec::new();
        for idx in prev_entry_idx..self.entries.len() {
            self.space_entry(idx);
            new_ests.push(self.estimated_rows(&self.entries[idx], width));
            self.work.estimate_computed += 1;
        }
        self.est_rows
            .splice(prev_entry_idx..prev_entry_idx + 1, new_ests.iter().copied());
        // Recompute the tail of `est_total` incrementally and resync the tree
        // length; the Fenwick values are rebuilt at the next frame start.
        self.est_total = self.est_total - old_est + new_ests.iter().sum::<usize>();
        self.est_bit.resize(self.est_rows.len(), 0);
        self.tree_dirty = true;
        for (offset, entry) in self.entries.iter().enumerate().skip(prev_entry_idx) {
            self.entry_index.insert(entry.primary_id(), offset);
            if entry.group_header && entry.collapsed {
                if let Some(ids) = &entry.member_ids {
                    for member in ids {
                        self.entry_index.insert(*member, offset);
                    }
                }
            }
        }
        self.refresh_turn_layout_flags(prev_entry_idx);
    }

    /// Rebuild `est_rows`, the Fenwick prefix tree and the id → entry map
    /// from the current `entries` (O(N); invoked only on structural changes).
    pub(crate) fn rebuild_estimates_and_index(&mut self) {
        let width = self.last_width.max(1);
        let n = self.entries.len();
        let mut est_rows = Vec::with_capacity(n);
        let mut total = 0usize;
        for entry in &self.entries {
            let est = self.estimated_rows(entry, width);
            self.work.estimate_computed += 1;
            est_rows.push(est);
            total += est;
        }
        self.est_rows = est_rows;
        // O(N) Fenwick build.
        let mut bit = self.est_rows.clone();
        for i in 1..=n {
            let j = i + (i & i.wrapping_neg());
            if j <= n {
                bit[j - 1] += bit[i - 1];
            }
        }
        self.est_bit = bit;
        self.est_total = total;
        self.tree_dirty = false;
        self.user_prompt_entries.clear();
        for (idx, entry) in self.entries.iter().enumerate() {
            if entry.kind == FullscreenNodeKind::User && !entry.group_header {
                self.user_prompt_entries.push(idx);
            }
        }
        self.entry_index.clear();
        self.entry_index.reserve(n.saturating_add(4));
        for (idx, entry) in self.entries.iter().enumerate() {
            self.entry_index.insert(entry.primary_id(), idx);
            if entry.group_header && entry.collapsed {
                if let Some(ids) = &entry.member_ids {
                    for member in ids {
                        self.entry_index.insert(*member, idx);
                    }
                }
            }
        }
    }

    pub(crate) fn is_run_member(&self, node_idx: usize) -> bool {
        if !self.is_default_merge_mode() && !self.is_detailed_group_mode() {
            return false;
        }
        let node = &self.nodes[node_idx];
        if node.agent_completed {
            return self.is_default_merge_mode()
                && !self.is_detailed_group_mode()
                && self.entry_is_visible(node)
                && !node.shadowed;
        }
        if node.kind == FullscreenNodeKind::Thinking {
            return self.merges_thinking()
                && self.entry_is_visible(node)
                && !node.shadowed
                && !node.fold_touched;
        }
        if !self.entry_is_visible(node) || node.kind != FullscreenNodeKind::Tool {
            return false;
        }
        // Keep coverage warnings and search outcomes visible outside folded runs.
        if crate::render::tool::session_history(node.view.as_ref()).is_some() {
            return false;
        }
        let stopped = node.stopped();
        let abnormal =
            crate::render::tool::tool_status_is_abnormal(node.view.as_ref(), node.failed);
        let has_job_or_exec = !node.patch_rows.is_empty()
            || node.promoted_job.is_some()
            || (!node.execution_rows.is_empty() && !node.output_hints_only);
        if tool_has_abnormal_task(node) {
            return false;
        }
        if self.is_default_merge_mode() && !self.is_detailed_group_mode() {
            if stopped || node.unfinished {
                return false;
            }
            let track_status = node
                .execution
                .as_deref()
                .and_then(|track| track.status.as_deref());
            if !node.settled {
                if node.failed
                    || abnormal
                    || node.result_is_error.is_some()
                    || node.promoted_job.is_some()
                {
                    return false;
                }
                if node.execution_status_rows > 0
                    && !matches!(track_status, Some("running" | "queued"))
                {
                    return false;
                }
                return track_status
                    .is_none_or(|status| matches!(status, "running" | "queued" | "completed"));
            }
            if node.failed || node.result_is_error == Some(true) || abnormal {
                return false;
            }
            if node.result_is_error != Some(false) || has_job_or_exec {
                return false;
            }
            return node.execution.as_deref().is_some_and(|track| {
                track.canonical_ready
                    && track
                        .status
                        .as_deref()
                        .is_none_or(|status| matches!(status, "running" | "queued" | "completed"))
            });
        }
        if !node.settled
            || node.failed
            || node.unfinished
            || node.result_is_error != Some(false)
            || stopped
            || abnormal
            || tool_has_abnormal_task(node)
            || has_job_or_exec
        {
            return false;
        }
        node.execution.as_deref().is_some_and(|track| {
            track.canonical_ready
                && track
                    .status
                    .as_deref()
                    .is_none_or(|status| status == "completed")
        })
    }

    /// Return the `(min_node_idx, max_node_idx)` span of the projected tool
    /// group (collapsed or expanded) currently enclosing `target_node_idx`,
    /// if any.
    pub(crate) fn enclosing_group_node_bounds(
        &self,
        target_node_idx: usize,
    ) -> Option<(usize, usize)> {
        let node_id = self.nodes.get(target_node_idx)?.id;
        let &entry_idx = self.entry_index.get(&node_id)?;
        let header_idx = if self.entries[entry_idx].group_header
            && self.entries[entry_idx].group_branch.is_none()
        {
            entry_idx
        } else if self.entries[entry_idx].group_branch.is_some() {
            let mut cursor = entry_idx;
            while cursor > 0 && self.entries[cursor].group_branch.is_some() {
                cursor -= 1;
            }
            if self.entries[cursor].group_header {
                cursor
            } else {
                return None;
            }
        } else {
            return None;
        };
        let member_ids = self.entries[header_idx].member_ids.as_deref()?;
        let mut min_idx = usize::MAX;
        let mut max_idx = 0usize;
        for id in member_ids {
            if let Some(&idx) = self.node_index.get(id) {
                min_idx = min_idx.min(idx);
                max_idx = max_idx.max(idx);
            }
        }
        (min_idx <= max_idx).then_some((min_idx, max_idx))
    }

    /// Rebuild the projected entries for the maximal tool-run region that
    /// contains `node_idx` (visible-space, pairwise epoch-checked), widening
    /// across any enclosing old group so neither stale headers nor partial
    /// expanded branches can survive a merge/split/fold change.
    pub(crate) fn rebuild_run_region(&mut self, node_idx: usize) {
        if self.history_fold_active {
            // The whole projection is rebuilt once when the batch seals.
            return;
        }
        if !self.entry_is_visible(&self.nodes[node_idx]) {
            return;
        }
        let enclosing = self.enclosing_group_node_bounds(node_idx);
        let x_merge = self.is_run_member(node_idx);
        let x_bridge = self.is_bridgeable_node(node_idx);
        let mut l = node_idx;
        let mut r = node_idx;
        if x_merge {
            let mut cur = node_idx;
            while let Some(pv) = self.prev_non_bridged_visible(cur as isize - 1) {
                if !self.is_run_member(pv) || !self.can_share_run(pv, cur) {
                    break;
                }
                l = pv;
                cur = pv;
            }
            let mut cur = node_idx;
            while let Some(nv) = self.next_non_bridged_visible(cur + 1) {
                if !self.is_run_member(nv) || !self.can_share_run(cur, nv) {
                    break;
                }
                r = nv;
                cur = nv;
            }
        } else if x_bridge {
            let can_bridge = self
                .prev_non_bridged_visible(node_idx as isize - 1)
                .zip(self.next_non_bridged_visible(node_idx + 1))
                .filter(|&(pv, nv)| {
                    self.is_run_member(pv) && self.is_run_member(nv) && self.can_share_run(pv, nv)
                });
            if let Some((pv, nv)) = can_bridge {
                l = pv;
                let mut cur = pv;
                while let Some(pv2) = self.prev_non_bridged_visible(cur as isize - 1) {
                    if !self.is_run_member(pv2) || !self.can_share_run(pv2, cur) {
                        break;
                    }
                    l = pv2;
                    cur = pv2;
                }
                r = nv;
                let mut cur = nv;
                while let Some(nv2) = self.next_non_bridged_visible(cur + 1) {
                    if !self.is_run_member(nv2) || !self.can_share_run(cur, nv2) {
                        break;
                    }
                    r = nv2;
                    cur = nv2;
                }
            } else if enclosing.is_none() {
                return;
            }
        } else {
            if let Some(pv) = self.prev_non_bridged_visible(node_idx as isize - 1) {
                if self.is_run_member(pv) {
                    l = pv;
                    let mut cur = pv;
                    while let Some(pv2) = self.prev_non_bridged_visible(cur as isize - 1) {
                        if !self.is_run_member(pv2) || !self.can_share_run(pv2, cur) {
                            break;
                        }
                        l = pv2;
                        cur = pv2;
                    }
                }
            }
            if let Some(nv) = self.next_non_bridged_visible(node_idx + 1) {
                if self.is_run_member(nv) {
                    r = nv;
                    let mut cur = nv;
                    while let Some(nv2) = self.next_non_bridged_visible(cur + 1) {
                        if !self.is_run_member(nv2) || !self.can_share_run(cur, nv2) {
                            break;
                        }
                        r = nv2;
                        cur = nv2;
                    }
                }
            }
        }
        // Widen `(l, r)` to cover any old collapsed or expanded group touched
        // by `node_idx`, `l`, or `r` so stale group headers are always replaced.
        if let Some((gl, gr)) = enclosing {
            l = l.min(gl);
            r = r.max(gr);
        }
        loop {
            let prev_l = l;
            let prev_r = r;
            if let Some((gl, gr)) = self.enclosing_group_node_bounds(l) {
                l = l.min(gl);
                r = r.max(gr);
            }
            if let Some((gl, gr)) = self.enclosing_group_node_bounds(r) {
                l = l.min(gl);
                r = r.max(gr);
            }
            if l == prev_l && r == prev_r {
                break;
            }
        }
        let Some(&span_start_entry) = self.entry_index.get(&self.nodes[l].id) else {
            return;
        };
        let Some(&span_end_entry) = self.entry_index.get(&self.nodes[r].id) else {
            return;
        };
        let mut span_start = span_start_entry;
        // An expanded group's member entries sit behind their header entry;
        // widen `span_start` to the header so no stale header survives.
        while span_start > 0 && self.entries[span_start].group_branch.is_some() {
            span_start -= 1;
        }
        if span_start > 0
            && self.entries[span_start - 1].group_header
            && self.entries[span_start - 1]
                .member_ids
                .as_deref()
                .is_some_and(|ids| ids.contains(&self.nodes[l].id))
        {
            span_start -= 1;
        }
        let mut span_end = span_end_entry;
        if (self.entries[span_end].group_header && !self.entries[span_end].collapsed)
            || self.entries[span_end].group_branch.is_some()
        {
            while span_end + 1 < self.entries.len()
                && self.entries[span_end + 1].group_branch.is_some()
            {
                span_end += 1;
            }
        }
        if span_start > span_end {
            return;
        }
        // Include the entire old group when a member becomes standalone.
        let run_ids: HashSet<u64> = self.nodes[l..=r].iter().map(|node| node.id).collect();
        let entry_backed_by_run = |entry: &ProjectedNode| -> bool {
            entry.member_ids.as_deref().map_or_else(
                || run_ids.contains(&entry.first_id()),
                |ids| ids.iter().any(|id| run_ids.contains(id)),
            )
        };
        while span_end + 1 < self.entries.len() && entry_backed_by_run(&self.entries[span_end + 1])
        {
            span_end += 1;
        }
        while span_start > 0 && entry_backed_by_run(&self.entries[span_start - 1]) {
            span_start -= 1;
        }
        if l == r
            && span_start == span_end
            && !self.entries[span_start].group_header
            && self.entries[span_start].group_branch.is_none()
            && !x_merge
        {
            return;
        }
        let old_entries = &self.entries[span_start..=span_end];
        // Snapshot every old group header (key, primary, member ids, expanded)
        // and the member rows whose details were visibly open. Migration keeps
        // identities stable and never reopens a parent the user closed.
        let old_groups: Vec<(u64, u64, Vec<u64>, bool)> = old_entries
            .iter()
            .filter(|entry| entry.group_header)
            .filter_map(|entry| {
                let member_ids = entry.member_ids.as_ref()?;
                Some((
                    entry.fold_key(),
                    entry.primary_id(),
                    member_ids.clone(),
                    !entry.collapsed,
                ))
            })
            .collect();
        let old_closed_members: HashSet<u64> = old_groups
            .iter()
            .filter(|(_, _, _, expanded)| !*expanded)
            .flat_map(|(_, _, ids, _)| ids.iter().copied())
            .collect();
        let old_open_members: HashSet<u64> = old_entries
            .iter()
            .filter(|entry| {
                !entry.group_header && entry.kind == FullscreenNodeKind::Tool && !entry.collapsed
            })
            .map(ProjectedNode::first_id)
            .filter(|id| !old_closed_members.contains(id))
            .collect();
        let visible: Vec<usize> = (l..=r)
            .filter(|&i| self.entry_is_visible(&self.nodes[i]))
            .collect();
        let mut new_entries = Vec::new();
        self.push_grouped_slice(&mut new_entries, &visible);
        if !old_groups.is_empty() || !old_open_members.is_empty() {
            loop {
                let mut added = false;
                for entry in &new_entries {
                    if !entry.group_header || !entry.collapsed {
                        continue;
                    }
                    let Some(ids) = entry.member_ids.as_ref() else {
                        continue;
                    };
                    let preserves_expanded = old_groups.iter().any(|(_, _, old_ids, expanded)| {
                        *expanded
                            && !old_ids.is_empty()
                            && old_ids.iter().all(|id| ids.contains(id))
                    });
                    let keeps_open_content = ids.iter().any(|id| old_open_members.contains(id));
                    if (preserves_expanded || keeps_open_content)
                        && self.expanded_tool_groups.insert(entry.fold_key())
                    {
                        added = true;
                    }
                }
                if !added {
                    break;
                }
                new_entries.clear();
                self.push_grouped_slice(&mut new_entries, &visible);
            }
        }
        let new_group_keys: HashSet<u64> = new_entries
            .iter()
            .filter(|entry| entry.group_header)
            .map(ProjectedNode::fold_key)
            .collect();
        for (old_key, _, _, expanded) in &old_groups {
            if *expanded && !new_group_keys.contains(old_key) {
                self.expanded_tool_groups.remove(old_key);
            }
        }
        let remaps: Vec<(u64, u64)> = old_groups
            .iter()
            .filter_map(|(_, old_primary, old_ids, _)| {
                if new_entries
                    .iter()
                    .any(|entry| entry.group_header && entry.primary_id() == *old_primary)
                {
                    return None;
                }
                // A split can leave most members together while the group's
                // first execution becomes standalone. Follow that anchor.
                if let Some(first) = old_ids.first()
                    && let Some(entry) = new_entries.iter().find(|entry| {
                        !entry.group_header
                            && !entry.is_batch_member()
                            && entry.first_id() == *first
                    })
                {
                    return Some((*old_primary, entry.primary_id()));
                }
                let mut best: Option<(usize, usize, u64)> = None;
                for entry in new_entries.iter().filter(|entry| entry.group_header) {
                    let Some(ids) = entry.member_ids.as_ref() else {
                        continue;
                    };
                    let overlap = ids.iter().filter(|id| old_ids.contains(id)).count();
                    if overlap == 0 {
                        continue;
                    }
                    let candidate = (overlap, ids.len(), entry.primary_id());
                    if best.is_none_or(|(best_overlap, best_len, _)| {
                        overlap > best_overlap || (overlap == best_overlap && ids.len() < best_len)
                    }) {
                        best = Some(candidate);
                    }
                }
                let replacement = best.map(|(_, _, id)| id).or_else(|| {
                    new_entries
                        .iter()
                        .find(|entry| old_ids.contains(&entry.first_id()))
                        .map(ProjectedNode::primary_id)
                })?;
                Some((*old_primary, replacement))
            })
            .collect();
        self.replace_projection_span(span_start, span_end, new_entries);
        for (old_id, new_id) in remaps {
            if old_id == new_id {
                continue;
            }
            if self.selected_id == Some(old_id) {
                self.selected_id = Some(new_id);
            }
            if let Some(anchor) = &mut self.anchor
                && anchor.node_id == old_id
            {
                anchor.node_id = new_id;
            }
        }
    }

    pub(crate) fn replace_projection_span(
        &mut self,
        span_start: usize,
        span_end: usize,
        new_entries: Vec<ProjectedNode>,
    ) {
        let old_len = self.entries.len();
        let span_len = span_end + 1 - span_start;
        let removed: Vec<_> = self
            .entries
            .splice(span_start..=span_end, new_entries)
            .collect();
        let added = self.entries.len() + span_len - old_len;
        // Only the replacement and the gap before its successor can change.
        let width = self.last_width.max(1);
        let mut new_ests = Vec::with_capacity(added);
        for index in span_start..span_start + added {
            self.space_entry(index);
            let est = self.estimated_rows(&self.entries[index], width);
            self.work.estimate_computed += 1;
            new_ests.push(est);
        }
        let removed_est: usize = self.est_rows[span_start..span_start + span_len]
            .iter()
            .sum();
        let added_est: usize = new_ests.iter().sum();
        self.est_rows
            .splice(span_start..span_start + span_len, new_ests.iter().copied());
        // `est_total` is a plain sum kept incrementally; never re-sum the whole
        // history here. The Fenwick tree is rebuilt once at the next frame
        // start via `tree_dirty`.
        self.est_total = self.est_total - removed_est + added_est;
        self.est_bit.resize(self.est_rows.len(), 0);
        self.tree_dirty = true;
        // Index maintenance: the replaced span and the shifted tail are
        // rebuilt in O(span) here, but `user_prompt_entries` is still filtered
        // over the whole prompt list (O(prompts)), not just the span.
        self.user_prompt_entries.retain(|index| *index < span_start);
        for entry in &removed {
            let pid = entry.primary_id();
            self.cache
                .retain(|(node_id, _, _, _, _), _| *node_id != pid);
            self.cached_ids.remove(&pid);
            self.entry_index.remove(&pid);
            if entry.group_header && entry.collapsed {
                if let Some(ids) = &entry.member_ids {
                    for member in ids {
                        self.entry_index.remove(member);
                    }
                }
            }
        }
        for (offset, entry) in self.entries.iter().enumerate().skip(span_start) {
            self.entry_index.insert(entry.primary_id(), offset);
            if entry.kind == FullscreenNodeKind::User && !entry.group_header {
                self.user_prompt_entries.push(offset);
            }
            if entry.group_header && entry.collapsed {
                if let Some(ids) = &entry.member_ids {
                    for member in ids {
                        self.entry_index.insert(*member, offset);
                    }
                }
            }
        }
        self.refresh_gap(span_start + added);
        self.refresh_turn_layout_flags(span_start);
    }

    fn refresh_gap(&mut self, next: usize) {
        if next < self.entries.len() {
            let old = self.entries[next].gap_before;
            self.space_entry(next);
            if old != self.entries[next].gap_before {
                let id = self.entries[next].primary_id();
                self.cache.retain(|key, _| key.0 != id);
                self.cached_ids.remove(&id);
                self.update_entry_estimate(next, self.last_width.max(1));
            }
        }
    }

    /// Fenwick point-add at 1-based position `pos` (entry index + 1).
    pub(crate) fn bit_add(&mut self, pos: usize, delta: isize) {
        let n = self.entries.len();
        let mut j = pos;
        while j <= n {
            self.est_bit[j - 1] = (self.est_bit[j - 1] as isize + delta) as usize;
            j += j & j.wrapping_neg();
        }
    }

    /// Sum of `est_rows[0..count]` (the row where entry `count` starts).
    pub(crate) fn bit_prefix(&self, count: usize) -> usize {
        let mut sum = 0usize;
        let mut j = count;
        while j > 0 {
            sum += self.est_bit[j - 1];
            j -= j & j.wrapping_neg();
        }
        sum
    }

    /// Smallest entry index whose end row (`prefix(idx + 1)`) is >= `row`.
    pub(crate) fn bit_lower_bound(&self, row: usize) -> usize {
        let n = self.entries.len();
        let mut idx = 0usize;
        let mut target = row;
        let mut step = n.next_power_of_two();
        while step > 0 {
            let next = idx + step;
            if next <= n && self.est_bit[next - 1] < target {
                idx = next;
                target -= self.est_bit[next - 1];
            }
            step >>= 1;
        }
        idx
    }

    /// Recompute one entry's estimate (cache-aware) and apply the Fenwick
    /// delta. `estimate_computed` counts real recomputes.
    pub(crate) fn update_entry_estimate(&mut self, entry_idx: usize, width: u16) {
        let est = self.estimated_rows(&self.entries[entry_idx], width);
        self.work.estimate_computed += 1;
        self.set_entry_estimate(entry_idx, est);
    }

    pub(crate) fn set_entry_estimate(&mut self, entry_idx: usize, est: usize) {
        let old = self.est_rows[entry_idx];
        if est == old {
            return;
        }
        self.est_rows[entry_idx] = est;
        let delta = est as isize - old as isize;
        self.est_total = (self.est_total as isize + delta) as usize;
        if !self.tree_dirty {
            self.bit_add(entry_idx + 1, delta);
        }
    }

    /// Rebuild the Fenwick tree from `est_rows` in O(N). Called at the start
    /// of the next frame after structural mutations, and from
    /// `rebuild_estimates_and_index`.
    pub(crate) fn rebuild_fenwick(&mut self) {
        let n = self.entries.len();
        let mut bit = self.est_rows.clone();
        for i in 1..=n {
            let j = i + (i & i.wrapping_neg());
            if j <= n {
                bit[j - 1] += bit[i - 1];
            }
        }
        self.est_bit = bit;
    }

    pub(super) fn resize_timeline(&mut self, width: u16, height: u16) {
        let selection = self.selected_id.filter(|_| self.is_debug_mode());
        if selection != self.debug_detail_selection {
            let previous = std::mem::replace(&mut self.debug_detail_selection, selection);
            for id in [previous, selection].into_iter().flatten() {
                if let Some(&idx) = self.entry_index.get(&id) {
                    self.refresh_gap(idx + 1);
                }
            }
        }
        let old = TimelineSpacing::new(self.last_height);
        let new = TimelineSpacing::new(height);
        self.last_height = height;
        // The document tail never changes a cached entry or its hit regions.
        let reflow =
            old.semantic != new.semantic || old.card != new.card || old.between != new.between;
        if !reflow && width == self.last_width {
            return;
        }
        self.last_width = width;
        if reflow {
            self.cache.clear();
            self.cached_ids.clear();
            if let Some(anchor) = self.anchor
                && let Some(&idx) = self.entry_index.get(&anchor.node_id)
            {
                let before = self.entries[idx].content_start();
                self.space_entry(idx);
                let after = self.entries[idx].content_start();
                if before != after {
                    self.anchor = Some(StableAnchor {
                        row_offset: anchor.row_offset.saturating_sub(before) + after,
                        ..anchor
                    });
                }
            }
        }
        for idx in 0..self.entries.len() {
            if reflow {
                self.space_entry(idx);
            }
            self.update_entry_estimate(idx, width);
        }
    }

    /// The cached projected index. Rebuilt on structural events, borrowed on
    /// the frame path — an idle frame never re-projects the full history.
    pub(crate) fn projected(&self) -> &[ProjectedNode] {
        &self.entries
    }

    /// O(1) source-node lookup by id (append-only `node_index`, so the map
    /// never shifts). Replaces the old per-projected-node linear scan that
    /// made the idle frame quadratic in history size.
    pub(crate) fn source_node(&self, id: u64) -> Option<&FullscreenNode> {
        self.node_index.get(&id).map(|&index| &self.nodes[index])
    }

    /// Materialize semantic body text only for a viewport-neighbour entry (or
    /// an explicitly opened Viewer). The projected index intentionally carries
    /// no body clones, so an idle frame never copies the complete session
    /// text; the source node is resolved through the O(1) id → node map.
    pub(crate) fn projected_body(&mut self, entry_idx: usize, full: bool) -> String {
        let projected = &self.entries[entry_idx];
        let body = if projected.group_header {
            String::new()
        } else if let Some(node) = self.source_node(projected.first_id()) {
            if node.kind == FullscreenNodeKind::Error {
                node.failure_reason.as_ref().unwrap_or(&node.body).clone()
            } else if full {
                node.body.clone()
            } else if projected.collapsed && projected.kind != FullscreenNodeKind::User {
                // Collapsed Tool/Thinking rows withhold their body; a collapsed
                // user prompt still paints its first three content rows + ` …`,
                // so it needs the real text.
                String::new()
            } else {
                node.body.clone()
            }
        } else {
            String::new()
        };
        self.work.body_bytes = self.work.body_bytes.saturating_add(body.len());
        self.materialized_body_bytes = self.materialized_body_bytes.saturating_add(body.len());
        body
    }

    /// O(1) height estimate for non-materialized nodes. Exact row counts are
    /// learned only when a node enters the viewport cache. The scrollbar is
    /// deliberately approximate; full body text is never scanned per frame.
    pub(crate) fn estimated_rows(&self, node: &ProjectedNode, width: u16) -> usize {
        let key = (
            node.primary_id(),
            node.version,
            width,
            node.collapsed,
            false,
        );
        // User prompts keep the deterministic O(1) estimate even when the
        // render cache holds their exact rows: the sticky strip materializes a
        // prompt outside the viewport at one width, and letting that retained
        // exact height feed back into a later width would shift every row
        // below it by one (observed as resize jitter). The painted rows and
        // the sticky block still use the exact materialization; only the
        // scroll estimation stays width-stable.
        if node.kind != FullscreenNodeKind::User
            && let Some(rows) = self.cache.get(&key)
        {
            return rows.lines.len().max(1);
        }
        usize::from(node.gap_before) + self.estimate_content_rows(node, width)
    }

    fn estimate_content_rows(&self, node: &ProjectedNode, width: u16) -> usize {
        let outer_width = usize::from(width);
        let width = if node.group_branch.is_some() {
            (width as usize).saturating_sub(node.branch_width()).max(1)
        } else {
            width.max(1) as usize
        };
        let source = self.source_node(node.first_id());
        if let Some(n) = source
            && let Some(role) = &n.change
        {
            return changes::render(&mut read::ReadRows::default(), n, role, width, false).len();
        }
        if node.shadowed || source.is_some_and(|n| !matches!(n.summary, SummaryDocument::Other)) {
            return 1;
        }
        // the trailing title-row timestamp reserves its worst-case
        // width in the wrap budget, so long titles gain wrap rows — account
        // for it in the estimate (fixed TIMESTAMP_RESERVE, format-independent).
        let show_clock = self.show_message_clock();
        let timestamped = show_clock
            && matches!(
                node.kind,
                FullscreenNodeKind::User
                    | FullscreenNodeKind::Assistant
                    | FullscreenNodeKind::Shell
                    | FullscreenNodeKind::Turn
            )
            && source.is_some_and(|source| source.time.is_some());
        let title_width = UnicodeWidthStr::width(node.title.as_ref())
            .saturating_add(2)
            .saturating_add(timestamped.then_some(TIMESTAMP_RESERVE).unwrap_or(0));
        let title_rows = title_width.div_ceil(width).max(1);
        if self.is_default_preset()
            && node.kind == FullscreenNodeKind::Error
            && node.outcome == TurnOutcome::Cancelled
        {
            return title_rows;
        }
        // the compact Tool title is always truncated to ONE physical
        // row, so the collapsed estimate must not use the full presenter title
        // width; the real chrome rows (failure reason/status/promoted hint)
        // count as well. Expanded cards use the same shared preview budget the
        // renderer uses.
        if node.kind == FullscreenNodeKind::Tool && !node.group_header {
            let Some(source) = source else {
                return 1;
            };
            // the Fullscreen card renders its disclosure prefix before the
            // action title, so subordinate rows start at the shared title-text
            // column + 2. Both the wrap budget and the chrome estimates use
            // that same derived column (no local constant).
            if self.is_default_preset()
                && node.failed
                && node.collapsed
                && !source.unfinished
                && source.promoted_job.is_none()
                && source.execution_rows.is_empty()
                && source.patch_rows.is_empty()
                && let Some(reason) = source
                    .failure_reason
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
            {
                return 1 + UnicodeWidthStr::width(reason).div_ceil(width.saturating_sub(4).max(1));
            }
            let indent = crate::render::tool::fullscreen_card_subordinate_column();
            let card_width = width.saturating_sub(indent).max(1);
            // the one abnormal predicate owns this row in BOTH the
            // renderer and this estimate; the derived cause lives on the same
            // node field as a host reason.
            let mut chrome = usize::from(
                crate::render::tool::tool_status_is_abnormal(source.view.as_ref(), source.failed)
                    && source
                        .failure_reason
                        .as_deref()
                        .is_some_and(|reason| !reason.trim().is_empty()),
            );
            if let Some(card) = self.patch_layout(node, outer_width) {
                return card.lines.len();
            }
            for row in self
                .timeline_execution_rows(node, source, outer_width)
                .iter()
            {
                chrome += dim_meta_row_estimate_at(row, card_width);
            }
            if source
                .promoted_job
                .as_deref()
                .is_some_and(|job| !job.trim().is_empty())
            {
                chrome += 1;
            }
            if let Some(summary) = crate::render::tool::todo_update_lines(
                source.settled_tool_name.as_deref().unwrap_or(""),
                source.settled && !source.failed && !source.unfinished,
                source.raw_arguments.as_deref(),
                card_width,
                indent,
            ) {
                return 1 + chrome + summary.len();
            }
            if node.collapsed {
                if let Some(history) = crate::render::tool::session_history(source.view.as_ref()) {
                    chrome +=
                        crate::render::tool::history_summary(history, card_width, indent).len();
                }
                return 1 + chrome;
            }
            // A Tool card that was folded collapsed has no body metrics yet
            // (they are measured lazily, see `push_node_with`); render exactly
            // the same estimate as a card that was folded expanded.
            let (body_lines, body_cells) = if source.body_lines == 0 && !source.body.is_empty() {
                crate::fullscreen::body_metrics(&source.body)
            } else {
                (source.body_lines, source.body_cells)
            };
            let body_rows = metric_rows(body_lines, body_cells, card_width);
            let view = source.view.as_ref();
            if crate::render::tool::card_is_search(view) {
                return 1 + chrome + body_rows;
            }
            let (first, last) = crate::render::tool::preview_budget(view);
            let preview = if body_rows > first + last {
                first + last + 1
            } else {
                body_rows
            };
            return 1 + chrome + preview;
        }
        // User cards have optional padding and a two-column prefix,
        // first row keeping the timestamp reserve. A collapsed prompt keeps the
        // same frame but caps its content rows at Grok's three; the estimate
        // can never exceed that cap, so a folded prompt never reserves rows it
        // will not paint.
        if node.kind == FullscreenNodeKind::User {
            let Some(source) = source else {
                return 2 * usize::from(node.card_pad) + title_rows;
            };
            // The `❯ ` prefix / continuation indent adds two columns, and the
            // remaining text wraps in the row. Summing per logical line and
            // taking the row count as the floor is the same shape the bubble
            // renderer produces (and unlike the old ceil-of-aggregate formula
            // it does not add a phantom row to one short line).
            let content_width = prompt_content_width(width, 0, self.standard_timeline());
            let body_rows = source
                .body_lines
                .max((source.body_cells + source.body_lines * 2).div_ceil(content_width))
                .max(1);
            let body_rows = if node.collapsed {
                body_rows.min(crate::fullscreen::USER_PROMPT_COLLAPSED_MAX_LINES)
            } else {
                body_rows
            };
            return 2 * usize::from(node.card_pad) + body_rows + usize::from(timestamped);
        }
        if node.kind == FullscreenNodeKind::Step {
            return 1;
        }
        if node.group_header {
            return 1;
        }
        if node.collapsed {
            if let Some(source) = source
                && matches!(
                    node.kind,
                    FullscreenNodeKind::Shell | FullscreenNodeKind::JobOutput
                )
            {
                return title_rows
                    + self
                        .timeline_execution_rows(node, source, outer_width)
                        .iter()
                        .map(|row| dim_meta_row_estimate(row, width))
                        .sum::<usize>();
            }
            return title_rows;
        }
        let Some(source) = source else {
            return title_rows;
        };
        // assistant prose has no title row; final reply carries a 2-col
        // `✦ ` indent and optional blank separator row above it.
        if node.kind == FullscreenNodeKind::Assistant {
            if source.body_lines == 0 {
                return 1;
            }
            let timestamped = show_clock && source.time.is_some();
            let reserve = if timestamped { TIMESTAMP_RESERVE } else { 0 };
            let star_indent = if node.is_final_assistant { 2 } else { 0 };
            let body_width = width.saturating_sub(reserve + star_indent).max(1);
            let body_rows = if source.body_lines == 1 {
                source.body_cells.div_ceil(body_width).max(1)
            } else {
                metric_rows(source.body_lines, source.body_cells, body_width).max(1)
            };
            let mut rows = body_rows;
            let usage_inline = self.inline_usage(node.kind);
            if usage_inline && let Some(meta) = source.usage_meta.as_deref() {
                rows += dim_meta_row_estimate(meta, width);
            }
            return rows;
        }
        // Detailed and Debug place usage below timing, even at narrow widths.
        if node.kind == FullscreenNodeKind::TurnComplete {
            let show_timing = self
                .display_items
                .get("turnTiming")
                .copied()
                .unwrap_or(true);
            let ended = show_timing
                .then(|| crate::tui::format_clock_local(source.time, self.tz_offset_minutes))
                .flatten();
            let expanded_rows = if self.can_expand_completion_usage() && source.usage_expanded {
                source
                    .turn_usage
                    .as_ref()
                    .map(|usage| {
                        turn_usage_expanded_detail(
                            usage,
                            show_timing
                                .then_some(node.turn_elapsed.as_deref())
                                .flatten(),
                            ended.as_deref(),
                        )
                    })
                    .map(|detail| dim_meta_row_estimate(&detail, width))
                    .unwrap_or(0)
            } else {
                0
            };
            let separate_usage = (self.is_verbose_preset() || self.is_debug_preset())
                && source.turn_usage.is_some()
                && show_timing
                && (node.turn_elapsed.is_some()
                    || matches!(
                        (source.turn_decode_ms, source.turn_decode_tokens),
                        (Some(ms), Some(tokens)) if ms > 0 && tokens > 0
                    ));
            return 1 + usize::from(separate_usage) + expanded_rows;
        }
        let mut meta_rows = 0;
        // per-step/回合用量行默认折叠（`turnUsage`
        // display 项 on 才占历史行——rev 4③ 已决；
        // 把非完成回合的回合汇总挂在既有 Error 提示详情，开启时同样行内一行，
        // 估算必须与 render_node 的同一门一致，否则视口高度少算）。
        let usage_inline = self
            .display_items
            .get("turnUsage")
            .copied()
            .unwrap_or(false);
        if matches!(
            node.kind,
            FullscreenNodeKind::Assistant | FullscreenNodeKind::Error
        ) && usage_inline
            && let Some(meta) = source.usage_meta.as_deref()
        {
            meta_rows += dim_meta_row_estimate(meta, width);
        }
        let body_rows = metric_rows(source.body_lines, source.body_cells, width);
        // the thinking header row is followed by one forced blank
        // line before the body (Grok maybe_prepend_header) — account for it.
        let thinking_blank =
            usize::from(node.kind == FullscreenNodeKind::Thinking && !node.collapsed);
        title_rows
            + thinking_blank
            + meta_rows
            + if node.kind != FullscreenNodeKind::Tool
                && node.foldable
                && body_rows > INLINE_PREVIEW_ROWS
            {
                INLINE_PREVIEW_ROWS + 1
            } else {
                body_rows
            }
    }

    /// The selection id of the trailing projected entry, O(1) on the cached
    /// index. `apply` runs this after every event (including each streaming
    /// delta), so it must never project the whole history. Non-selectable
    /// entries (the completion marker) are skipped so follow never
    /// parks the selection on a presentation boundary row.
    pub(crate) fn last_projected_id(&self) -> Option<u64> {
        self.entries
            .iter()
            .rev()
            .find(|entry| entry.kind.selectable())
            .map(ProjectedNode::primary_id)
    }

    pub(crate) fn materialize(
        &mut self,
        entry_idx: usize,
        width: u16,
        selected: bool,
        now_ms: i64,
    ) -> Vec<Line<'static>> {
        let is_debug = self.is_debug_mode();
        let is_debug_tool = is_debug
            && self.entries[entry_idx].kind == FullscreenNodeKind::Tool
            && !self.entries[entry_idx].group_header;
        let hovered = self.completion_hover == Some(self.entries[entry_idx].primary_id());
        let extra_variant = if is_debug_tool {
            selected
        } else {
            self.entry_extra_variant(entry_idx)
        };
        let key = (
            self.entries[entry_idx].primary_id(),
            self.entries[entry_idx].version,
            width,
            self.entries[entry_idx].collapsed,
            extra_variant,
        );
        let mut read = read::ReadRows::default();
        let base = if let Some(lines) = self.cache.get(&key) {
            lines.lines.clone()
        } else if let Some(node) = self.source_node(key.0)
            && !node.shadowed
            && !matches!(node.summary, SummaryDocument::Other)
        {
            let mut rows = Vec::new();
            if self.entries[entry_idx].gap_before {
                rows.push(Line::default());
            }
            rows.push(node.compaction_line(width.into(), false, self.tz_offset_minutes));
            if !node.collapsed
                && let SummaryDocument::Text(text) = &node.summary
            {
                let width = usize::from(width).saturating_sub(2).max(1);
                for line in text.split('\n') {
                    rows.extend(
                        wrap_plain(line, width, crate::theme::primary_text())
                            .into_iter()
                            .map(|mut line| {
                                line.spans.insert(0, Span::raw("  "));
                                line
                            }),
                    );
                }
            }
            self.cache
                .insert(key, read.finish(rows.clone(), &self.entries[entry_idx]));
            rows
        } else if let Some(node) = self.source_node(key.0)
            && let Some(role) = &node.change
        {
            let lines = changes::render(
                &mut read,
                node,
                role,
                width.into(),
                self.entries[entry_idx].gap_before,
            );
            self.cache
                .insert(key, read.finish(lines.clone(), &self.entries[entry_idx]));
            lines
        } else {
            // Focusing a failure must not replace the cause with raw diagnostics.
            let entry = &self.entries[entry_idx];
            let show_debug_detail = is_debug && self.debug_detail(entry, selected);
            let body = self.projected_body(entry_idx, show_debug_detail);
            let (
                view,
                time,
                usage_meta,
                usage_expanded,
                failure_reason,
                promoted_job,
                execution_rows,
                raw_arguments,
                error_name,
                error_code,
                tool_started_at,
                tool_finished_at,
            ) = self.source_node(self.entries[entry_idx].first_id()).map_or(
                (
                    None,
                    None,
                    None,
                    false,
                    None,
                    None,
                    Default::default(),
                    None,
                    None,
                    None,
                    None,
                    None,
                ),
                |candidate| {
                    (
                        candidate.view.clone(),
                        candidate.time,
                        candidate.usage_meta.clone(),
                        candidate.usage_expanded,
                        candidate.failure_reason.clone(),
                        candidate.promoted_job.clone(),
                        self.timeline_execution_rows(
                            &self.entries[entry_idx],
                            candidate,
                            width.into(),
                        ),
                        candidate.raw_arguments.clone(),
                        candidate.error_name.clone(),
                        candidate.error_code.clone(),
                        candidate.tool_started_at,
                        candidate.tool_finished_at,
                    )
                },
            );
            let source = self.source_node(self.entries[entry_idx].first_id());
            let unfinished = source.is_some_and(|node| node.unfinished);
            let turn_usage = source.and_then(|node| node.turn_usage.clone());
            let turn_decode_stats =
                source.and_then(
                    |node| match (node.turn_decode_ms, node.turn_decode_tokens) {
                        (Some(ms), Some(tokens)) if ms > 0 && tokens > 0 => Some((ms, tokens)),
                        _ => None,
                    },
                );
            let call_id = source.and_then(|node| {
                node.call_id
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .or_else(|| node.execution_call_id())
            });
            let debug_trace = if is_debug_tool {
                source.and_then(|node| {
                    let track = node.execution.as_deref()?;
                    match (track.call_seq, track.result_seq) {
                        (Some(c), Some(r)) => Some(format!("call seq {c} → result seq {r}")),
                        (Some(c), None) => Some(format!("call seq {c}")),
                        (None, Some(r)) => Some(format!("result seq {r}")),
                        (None, None) => None,
                    }
                })
            } else {
                None
            };
            // Opening a Default batch reveals the same aligned results as Detailed.
            let is_detailed = self.is_detailed_group_mode()
                || (self.is_default_preset() && self.entries[entry_idx].is_batch_member());
            let patch_card = self.patch_layout(&self.entries[entry_idx], width as usize);
            let single_result = if patch_card.is_none()
                && self.entries[entry_idx].kind == FullscreenNodeKind::Tool
                && !self.entries[entry_idx].group_header
            {
                if is_debug || is_detailed {
                    source.and_then(tool_single_result_summary)
                } else if self.is_default_preset()
                    && source.is_some_and(|s| {
                        s.settled && !s.failed && !s.unfinished && s.result_is_error.is_none()
                    })
                {
                    Some((
                        format!(
                            "{} {}",
                            crate::status_symbols::glyph(crate::status_symbols::WARNING),
                            tr(k::TOOL_STATUS_UNKNOWN)
                        ),
                        false,
                        true,
                    ))
                } else if self.is_default_preset()
                    && source
                        .and_then(diff_stats_from_node)
                        .is_some_and(|(_, _, has_conflict)| has_conflict)
                {
                    Some((tr(k::TL_FILE_CONFLICT).to_string(), false, true))
                } else {
                    None
                }
            } else {
                None
            };
            let lines = render_node(
                &mut read,
                &self.entries[entry_idx],
                source.and_then(FullscreenNode::timeline_item),
                &body,
                view.as_ref(),
                time,
                usage_meta.as_deref(),
                now_ms,
                self.tz_offset_minutes,
                self.show_message_clock(),
                self.display_items
                    .get("turnTiming")
                    .copied()
                    .unwrap_or(true),
                width as usize,
                self.inline_usage(self.entries[entry_idx].kind),
                self.show_turn_usage_footer(),
                self.can_expand_completion_usage() && usage_expanded,
                turn_usage.as_ref(),
                hovered,
                failure_reason.as_deref(),
                promoted_job.as_deref(),
                &execution_rows,
                patch_card,
                raw_arguments.as_deref(),
                source.and_then(|node| node.result_meta.as_ref()),
                source.and_then(|node| node.raw_result.as_ref()),
                source.and_then(|node| node.result_is_error),
                source.and_then(|node| node.working_dir.as_deref()),
                source.and_then(|node| node.settled_tool_name.as_deref()),
                error_name.as_deref(),
                error_code.as_deref(),
                tool_started_at,
                tool_finished_at,
                self.display_items
                    .get("toolTiming")
                    .copied()
                    .unwrap_or(false),
                unfinished,
                turn_decode_stats,
                self.standard_timeline(),
                is_detailed,
                is_debug,
                show_debug_detail,
                debug_trace.as_deref(),
                call_id,
                single_result
                    .as_ref()
                    .map(|(summary, abnormal, warning)| (summary.as_str(), *abnormal, *warning)),
            );
            self.cache
                .insert(key, read.finish(lines.clone(), &self.entries[entry_idx]));
            lines
        };
        if !selected {
            return base;
        }
        let level = crate::theme::color_support();
        base.into_iter()
            .map(|line| crate::selection::selected_at(level, line, usize::MAX))
            .collect()
    }

    /// Public seam for copy gestures: read the current presentation node
    /// before copying so a source update delivered since the last paint is
    /// never copied stale.
    pub fn refresh_reader(&mut self) {
        self.refresh_reader_source();
    }

    /// Refresh the attached reader's source only when the presentation node
    /// version changes. The Session Log remains the sole message truth; the
    /// reader holds one derived document, never a second message state.
    pub(crate) fn refresh_reader_source(&mut self) {
        let Some(reader) = &self.viewer else {
            return;
        };
        if reader.detached {
            return;
        }
        let Some(node) = self.source_node(reader.source_id) else {
            return;
        };
        let group_header = reader.group_header;
        let version = if group_header {
            self.entry_index
                .get(&reader.node_id)
                .map_or(node.version, |&idx| self.entries[idx].version)
        } else {
            node.version
        };
        if reader.source_version == version && reader.locale == crate::i18n::locale() {
            return;
        }
        let title = if group_header {
            self.entry_index
                .get(&reader.node_id)
                .map(|&idx| self.entries[idx].title.to_string())
                .unwrap_or_else(|| node.title.to_string())
        } else {
            node.title.to_string()
        };
        let show_tool_timing = self
            .display_items
            .get("toolTiming")
            .copied()
            .unwrap_or(false);
        let tz_offset_minutes = self.tz_offset_minutes;
        let source = reader::reader_source_for_node(
            node,
            &title,
            version,
            tz_offset_minutes,
            show_tool_timing,
            group_header,
        );
        if let Some(reader) = &mut self.viewer {
            reader.update_source(source);
        }
    }

    pub(crate) fn selected_compaction_hint(&self) -> Option<&'static str> {
        let node = self.source_node(self.selected_id?)?;
        match node.summary {
            SummaryDocument::Unavailable => Some(tr(k::FS_SUMMARY_UNAVAILABLE)),
            SummaryDocument::Missing => Some(tr(k::FS_SUMMARY_RECORD)),
            SummaryDocument::Text(_) => Some(tr(k::FS_CHECKPOINT_TOGGLE)),
            SummaryDocument::Other => None,
        }
    }

    /// Paint/read the reader's own prepared layout. Title/hint/meta are pinned
    /// chrome; the document window and its block geometry share one layout.
    pub fn viewer_lines(&mut self, width: usize, height: usize) -> Vec<Line<'static>> {
        self.viewer_lines_for_input(width, height, true, ReaderPanel::Fixed)
    }

    pub(crate) fn viewer_lines_for_input(
        &mut self,
        width: usize,
        height: usize,
        can_insert: bool,
        panel: ReaderPanel,
    ) -> Vec<Line<'static>> {
        self.refresh_reader_source();
        let quote_available = can_insert && self.quote_target().is_some();
        self.viewer.as_mut().map_or_else(Vec::new, |reader| {
            reader.quote_available = quote_available;
            reader.panel_lines(width, height, panel, self.reading_selection)
        })
    }

    /// Mouse click inside the reader's content area. The reader owns the
    /// event; a click only moves block selection and never leaks to Timeline
    /// or the composer.
    pub(crate) fn viewer_click_content_row(&mut self, row: usize) -> bool {
        self.refresh_reader_source();
        self.viewer
            .as_mut()
            .is_some_and(|reader| reader.click_content_row(row))
    }
}

impl FullscreenNode {
    fn stopped(&self) -> bool {
        self.kind == FullscreenNodeKind::Tool
            && !self.unfinished
            && self.job_status() != Some("failed")
            && (self.job_status() == Some("killed")
                || self
                    .result_meta
                    .as_ref()
                    .and_then(|m| m.get("stopped"))
                    .and_then(|v| v.as_bool())
                    == Some(true)
                || (self.settled && tool_view_is_cancelled(self.view.as_ref())))
    }
}

fn tool_view_is_cancelled(view: Option<&serde_json::Value>) -> bool {
    let Some(view) = view else {
        return false;
    };
    if view
        .get("aborted")
        .and_then(|value| value.as_bool())
        .unwrap_or(false)
        || view
            .get("cancelled")
            .and_then(|value| value.as_bool())
            .unwrap_or(false)
    {
        return true;
    }
    matches!(
        view.get("signal")
            .and_then(|value| value.as_str())
            .map(str::trim),
        Some("SIGINT" | "SIGTERM" | "SIGHUP" | "SIGQUIT")
    )
}

fn tool_name_of(node: &FullscreenNode) -> Option<&str> {
    node.settled_tool_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn is_timeline_tool(node: &FullscreenNode) -> bool {
    tool_name_of(node).is_some_and(is_timeline_plan_tool)
}

fn is_task_tool(node: &FullscreenNode) -> bool {
    is_timeline_tool(node)
        || tool_name_of(node).is_some_and(|name| {
            domain_action(name) == Some(ToolActionKind::Task) || name.starts_with("todo_")
        })
}

fn default_group_type_counts(
    nodes: &[FullscreenNode],
    run: &[usize],
    include_thinking: bool,
) -> Vec<ActionSegment> {
    let mut counts: Vec<(ToolActionKind, usize)> = Vec::new();
    let mut unknown = None;

    for &idx in run {
        let Some(kind) = (match nodes[idx].kind {
            FullscreenNodeKind::Thinking if include_thinking => Some(ToolActionKind::Thought),
            FullscreenNodeKind::Tool => tool_action_kind(&nodes[idx]),
            _ if nodes[idx].agent_completed => Some(ToolActionKind::Agent),
            _ => None,
        }) else {
            continue;
        };
        if kind == ToolActionKind::Call {
            let name = tool_name_of(&nodes[idx]).unwrap_or_default();
            unknown.get_or_insert(name);
        }
        if let Some((_, count)) = counts.iter_mut().find(|(seen, _)| *seen == kind) {
            *count += 1;
        } else {
            counts.push((kind, 1));
        }
    }
    counts
        .into_iter()
        .map(|(kind, count)| {
            let label = if kind == ToolActionKind::Call {
                if count > 1 {
                    tr(k::TOOL_ACTION_TOOLS).to_string()
                } else {
                    crate::render::tool::single_line(unknown.unwrap_or_default())
                }
            } else {
                kind.label().to_string()
            };
            ActionSegment { kind, label, count }
        })
        .collect()
}

fn default_group_title(type_counts: &[ActionSegment]) -> String {
    type_counts
        .iter()
        .map(|s| format!("{} × {}", s.label, s.count))
        .collect::<Vec<_>>()
        .join(" · ")
}

#[derive(Debug, Clone)]
pub(super) struct ActionSegment {
    pub(super) kind: ToolActionKind,
    pub(super) label: String,
    pub(super) count: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ToolActionKind {
    Thought,
    Run,
    Read,
    Search,
    Browse,
    Edit,
    Write,
    Open,
    Patch,
    PlanCreate,
    TaskUpdate,
    PlanRead,
    TaskPull,
    ListResources,
    ListTemplates,
    ReadResource,
    Task,
    Jobs,
    Goal,
    Agent,
    Terminal,
    Skill,
    Ask,
    Deliver,
    Mcp,
    Call,
}

impl ToolActionKind {
    fn label_key(self) -> &'static str {
        match self {
            Self::Thought => k::TOOL_ACTION_THOUGHT,
            Self::Run => k::TOOL_ACTION_RUN,
            Self::Read => k::TOOL_ACTION_READ,
            Self::Search => k::TOOL_ACTION_SEARCH,
            Self::Browse => k::TOOL_ACTION_BROWSE,
            Self::Edit => k::TOOL_ACTION_EDIT,
            Self::Write => k::TOOL_ACTION_WRITE,
            Self::Open => k::TOOL_ACTION_OPEN,
            Self::Patch => k::TOOL_ACTION_PATCH,
            Self::PlanCreate => k::TOOL_ACTION_PLAN_CREATE,
            Self::TaskUpdate => k::TOOL_ACTION_TASK_UPDATE,
            Self::PlanRead => k::TOOL_ACTION_PLAN_READ,
            Self::TaskPull => k::TOOL_ACTION_TASK_PULL,
            Self::ListResources => k::TOOL_ACTION_LIST_RESOURCES,
            Self::ListTemplates => k::TOOL_ACTION_LIST_TEMPLATES,
            Self::ReadResource => k::TOOL_ACTION_READ_RESOURCE,
            Self::Task => k::TOOL_ACTION_TASK,
            Self::Jobs => k::TOOL_ACTION_JOBS,
            Self::Goal => k::TOOL_ACTION_GOAL,
            Self::Agent => k::TOOL_ACTION_AGENT,
            Self::Terminal => k::TOOL_ACTION_TERMINAL,
            Self::Skill => k::TOOL_ACTION_SKILL,
            Self::Ask => k::TOOL_ACTION_ASK,
            Self::Deliver => k::TOOL_ACTION_DELIVER,
            Self::Mcp => k::TOOL_ACTION_MCP,
            Self::Call => k::TOOL_ACTION_CALL,
        }
    }

    fn label(self) -> &'static str {
        tr(self.label_key())
    }

    fn stable_key(self) -> &'static str {
        match self {
            Self::Thought => "thought",
            Self::Run => "run",
            Self::Read => "read",
            Self::Search => "search",
            Self::Browse => "browse",
            Self::Edit => "edit",
            Self::Write => "write",
            Self::Open => "open",
            Self::Patch => "patch",
            Self::PlanCreate => "timeline_tree",
            Self::TaskUpdate => "timeline_tasks",
            Self::PlanRead => "timeline_read",
            Self::TaskPull => "timeline_pull",
            Self::ListResources => "list_mcp_resources",
            Self::ListTemplates => "list_mcp_resource_templates",
            Self::ReadResource => "read_mcp_resource",
            Self::Task => "todo",
            Self::Jobs => "jobs",
            Self::Goal => "goal",
            Self::Agent => "agent",
            Self::Terminal => "terminal",
            Self::Skill => "skill",
            Self::Ask => "ask",
            Self::Deliver => "deliver",
            Self::Mcp => "mcp",
            Self::Call => "call",
        }
    }
}

fn domain_action(name: &str) -> Option<ToolActionKind> {
    match name {
        "todo_write" | "todowrite" | "todo" | "TodoWrite" => Some(ToolActionKind::Task),
        "subagent"
        | "subagent_fork"
        | "list_agents"
        | "list_subagent_models"
        | "send_message"
        | "wait_agent" => Some(ToolActionKind::Agent),
        "user_terminal_list" | "user_terminal_read" => Some(ToolActionKind::Terminal),
        "skill" => Some(ToolActionKind::Skill),
        "ask_user_question" => Some(ToolActionKind::Ask),
        "present" => Some(ToolActionKind::Deliver),
        "job_start" | "job_list" | "job_output" | "job_kill" => Some(ToolActionKind::Jobs),
        "get_goal" | "create_goal" | "update_goal" => Some(ToolActionKind::Goal),
        _ if name.starts_with("mcp__") && name.len() > 5 => Some(ToolActionKind::Mcp),
        _ => None,
    }
}

pub(super) fn domain_label(name: &str) -> Option<&'static str> {
    domain_action(name).map(ToolActionKind::label)
}

fn strong_tool_action(name: &str) -> Option<ToolActionKind> {
    if let Some(action) = domain_action(name) {
        return Some(action);
    }
    match name {
        "apply_patch" => Some(ToolActionKind::Patch),
        "glob" => Some(ToolActionKind::Browse),
        "web_fetch" => Some(ToolActionKind::Open),
        "web_search" => Some(ToolActionKind::Search),
        "write" | "write_file" => Some(ToolActionKind::Write),
        "edit" | "edit_file" => Some(ToolActionKind::Edit),
        _ => None,
    }
}

fn view_tool_action(view: Option<&serde_json::Value>) -> Option<ToolActionKind> {
    let view = view?;
    let text = |key: &str| {
        view.get(key)
            .and_then(|value| value.as_str())
            .map(str::trim)
    };
    let card = text("card");
    let kind = text("kind");
    let shape = text("shape");
    match card {
        Some("terminal") => Some(ToolActionKind::Run),
        Some("read") => Some(ToolActionKind::Read),
        Some("diff") => Some(ToolActionKind::Edit),
        Some("search") => {
            if shape == Some("paths") {
                Some(ToolActionKind::Browse)
            } else {
                Some(ToolActionKind::Search)
            }
        }
        Some("web") => {
            if kind == Some("fetch") {
                Some(ToolActionKind::Open)
            } else {
                Some(ToolActionKind::Search)
            }
        }
        _ => match kind {
            Some("read") => Some(ToolActionKind::Read),
            Some("search") => Some(ToolActionKind::Search),
            Some("list") => Some(ToolActionKind::Browse),
            Some("execute") => Some(ToolActionKind::Run),
            Some("fetch") => Some(ToolActionKind::Open),
            Some("write") => Some(ToolActionKind::Write),
            Some("edit") => Some(ToolActionKind::Edit),
            _ => None,
        },
    }
}

fn fallback_tool_action(name: &str) -> Option<ToolActionKind> {
    if name.is_empty() {
        return None;
    }
    Some(match name {
        "bash" | "pwsh" => ToolActionKind::Run,
        "read" | "read_file" => ToolActionKind::Read,
        "write" | "write_file" => ToolActionKind::Write,
        "edit" | "edit_file" => ToolActionKind::Edit,
        "timeline_tree" => ToolActionKind::PlanCreate,
        "timeline_tasks" => ToolActionKind::TaskUpdate,
        "timeline_read" => ToolActionKind::PlanRead,
        "timeline_pull" => ToolActionKind::TaskPull,
        "list_mcp_resources" => ToolActionKind::ListResources,
        "list_mcp_resource_templates" => ToolActionKind::ListTemplates,
        "read_mcp_resource" => ToolActionKind::ReadResource,
        _ => ToolActionKind::Call,
    })
}

pub(super) fn tool_action_kind(node: &FullscreenNode) -> Option<ToolActionKind> {
    let name = tool_name_of(node);
    if let Some(kind) = name.and_then(strong_tool_action) {
        return Some(kind);
    }
    if let Some(kind) = view_tool_action(node.view.as_ref()) {
        return Some(kind);
    }
    name.and_then(fallback_tool_action)
}

/// Stable operation grouping key and localized verb derived from the single
/// `ToolActionKind` classification; default counts group by kind, never by the
/// localized label text.
fn tool_op_group_key_and_verb(node: &FullscreenNode) -> Option<(String, String)> {
    let kind = tool_action_kind(node)?;
    let key = if matches!(
        kind,
        ToolActionKind::Call | ToolActionKind::Mcp | ToolActionKind::Goal | ToolActionKind::Jobs
    ) {
        format!("tool:{}", tool_name_of(node).unwrap_or(""))
    } else {
        kind.stable_key().to_string()
    };
    Some((key, kind.label().to_string()))
}

/// Extract the group target string using the shared `derive_title_with_facts`
/// derivation so Detailed group targets match real presenter and durable facts.
fn tool_group_target(node: &FullscreenNode) -> String {
    crate::render::tool::derive_title_with_facts(
        node.view.as_ref(),
        node.title.as_ref(),
        node.settled_tool_name.as_deref().unwrap_or(""),
        node.raw_arguments.as_deref(),
        node.result_meta.as_ref(),
        node.raw_result.as_ref(),
        node.settled,
        node.failed,
        node.result_is_error,
        node.working_dir.as_deref(),
    )
    .object
}

/// Extract evidenced file-change stats and canonical paths from a single tool
/// node using the shared `extract_file_change_facts` layer.
fn diff_stats_from_node(
    node: &FullscreenNode,
) -> Option<(Option<(usize, usize)>, Vec<String>, bool)> {
    let tool_name = tool_name_of(node).unwrap_or("");
    let facts = crate::render::tool::extract_file_change_facts(
        node.view.as_ref(),
        tool_name,
        node.raw_arguments.as_deref(),
        node.result_meta.as_ref(),
        node.raw_result.as_ref(),
        node.settled,
        node.failed,
        node.result_is_error,
        node.working_dir.as_deref(),
    )?;
    let has_conflict = facts.has_conflict();
    let counts = facts.total_counts();
    let paths = facts
        .entries
        .into_iter()
        .map(|entry| entry.canonical_path)
        .collect();
    Some((counts, paths, has_conflict))
}

/// Aggregate unique modified file count, optional reliable `(+added, -deleted)`,
/// and conflict flag across a tool run for Default and Detailed group summaries.
fn is_file_write_tool(node: &FullscreenNode) -> bool {
    if tool_op_group_key_and_verb(node)
        .is_some_and(|(key, _)| matches!(key.as_str(), "edit" | "patch"))
    {
        return true;
    }
    if node
        .view
        .as_ref()
        .and_then(|v| v.get("card"))
        .and_then(|v| v.as_str())
        == Some("diff")
    {
        return true;
    }
    matches!(
        tool_name_of(node),
        Some("apply_patch" | "edit" | "edit_file" | "write" | "write_file" | "patch")
    )
}

fn summarize_run_diff(nodes: &[FullscreenNode], run: &[usize]) -> Option<FileChangeGroupSummary> {
    let mut unique_files: HashSet<String> = HashSet::new();
    let mut any_diff = false;
    let mut reliable = true;
    let mut has_conflict = false;
    let mut partial_missing = false;
    let mut total_add = 0usize;
    let mut total_del = 0usize;
    for &idx in run {
        let Some((counts, paths, node_conflict)) = diff_stats_from_node(&nodes[idx]) else {
            if is_file_write_tool(&nodes[idx]) {
                any_diff = true;
                partial_missing = true;
                reliable = false;
            }
            continue;
        };
        any_diff = true;
        has_conflict |= node_conflict;
        for p in paths {
            unique_files.insert(p);
        }
        if node_conflict {
            reliable = false;
        } else {
            match counts {
                Some((a, d)) => {
                    total_add += a;
                    total_del += d;
                }
                None => reliable = false,
            }
        }
    }
    if !any_diff {
        return None;
    }
    let line_counts = reliable.then_some((total_add, total_del));
    if unique_files.is_empty()
        && !has_conflict
        && !partial_missing
        && line_counts.is_none_or(|(a, d)| a == 0 && d == 0)
    {
        None
    } else {
        Some(FileChangeGroupSummary {
            files: unique_files.len(),
            counts: line_counts,
            has_conflict,
            partial_missing,
        })
    }
}

#[derive(Debug, Clone, Default)]
struct TaskProgressInfo {
    total: usize,
    done: usize,
    in_progress: usize,
    blocked: usize,
    anon_blocked: usize,
    status_blocked: bool,
    has_progress_status: bool,
    unknown: usize,
    progress_pct: Option<u64>,
    tree_id: Option<String>,
    is_full_snapshot: bool,
    has_tasks_or_counts: bool,
    task_statuses: Vec<(String, bool)>,
}

/// Parse RC1 task/timeline/todo progress strictly for actual task tools.
/// For `timeline_*` tools, whole-tree progress is read strictly from real
/// response ratio fields (`rawMeta.timeline.after`, `rawContent.progress.progress`,
/// or `tree.progress` in `0..=1` where `1` = `100%`) — never derived from delta
/// `tasks` completion ratio or request `arguments`.
fn parse_task_progress(node: &FullscreenNode) -> Option<TaskProgressInfo> {
    if !is_task_tool(node) {
        return None;
    }
    let is_timeline = is_timeline_tool(node);
    let full_snapshot_tool = matches!(tool_name_of(node), Some("timeline_read" | "timeline_pull"));

    fn extract_ratio_pct(v: &serde_json::Value) -> Option<u64> {
        let f = v.as_f64()?;
        if f.is_finite() && (0.0..=1.0).contains(&f) {
            Some((f * 100.0).round() as u64)
        } else {
            None
        }
    }

    fn extract_progress_pct(value: &serde_json::Value, ratio_only: bool) -> (Option<u64>, bool) {
        if let Some(after) = value.get("after").filter(|v| !v.is_null()) {
            return match extract_ratio_pct(after) {
                Some(pct) => (Some(pct), false),
                None => (None, true),
            };
        }
        if let Some(prog) = value.get("progress").filter(|v| !v.is_null()) {
            if let Some(pct) = extract_ratio_pct(prog) {
                return (Some(pct), false);
            }
            if !ratio_only
                && let Some(f) = prog.as_f64()
                && f.is_finite()
                && f > 1.0
                && f <= 100.0
            {
                return (Some(f.round() as u64), false);
            }
            if let Some(obj) = prog.as_object() {
                if let Some(inner) = obj.get("progress").filter(|v| !v.is_null()) {
                    return match extract_ratio_pct(inner) {
                        Some(pct) => (Some(pct), false),
                        None => (None, true),
                    };
                }
                if !ratio_only {
                    if let Some(n) = obj
                        .get("percentage")
                        .or_else(|| obj.get("percent"))
                        .and_then(|v| v.as_u64())
                    {
                        return (Some(n.min(100)), false);
                    }
                }
            } else {
                return (None, true);
            }
        }
        value
            .get("tree")
            .map(|t| extract_progress_pct(t, ratio_only))
            .unwrap_or((None, false))
    }

    /// Returns `Some(Ok(is_blocked))` for known progress statuses, or
    /// `Some(Err(()))` when a `progress.status` field is present with an
    /// unrecognized/malformed value.
    fn extract_progress_status(value: &serde_json::Value) -> Option<Result<bool, ()>> {
        let raw = value
            .get("progress")
            .and_then(|p| p.get("status"))
            .or_else(|| {
                value
                    .get("tree")
                    .and_then(|t| t.get("progress"))
                    .and_then(|p| p.get("status"))
            })
            .filter(|v| !v.is_null())?;
        let Some(status) = raw.as_str().map(str::trim).filter(|s| !s.is_empty()) else {
            return Some(Err(()));
        };
        match status {
            "blocked" => Some(Ok(true)),
            "completed" | "done" | "in_progress" | "active" | "pending" | "paused" | "todo"
            | "open" | "not_started" | "idle" | "running" | "ok" => Some(Ok(false)),
            _ => Some(Err(())),
        }
    }

    fn extract_tree_id(value: &serde_json::Value) -> Option<String> {
        value
            .get("tree")
            .and_then(|v| {
                v.as_str()
                    .or_else(|| v.get("id").and_then(|id| id.as_str()))
            })
            .or_else(|| value.get("activeTree").and_then(|v| v.as_str()))
            .or_else(|| value.get("treeId").and_then(|v| v.as_str()))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
    }

    fn count_items(items: &[serde_json::Value]) -> Option<TaskProgressInfo> {
        if items.is_empty() {
            return None;
        }
        let mut info = TaskProgressInfo::default();
        for item in items {
            info.total += 1;
            let Some(status) = item
                .get("status")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                info.unknown += 1;
                continue;
            };
            let has_blockers = item
                .get("blocked_by")
                .or_else(|| item.get("blockedBy"))
                .and_then(|v| v.as_array())
                .is_some_and(|arr| !arr.is_empty());
            let ready = item.get("ready").and_then(|v| v.as_bool());
            let mut is_blocked = false;
            match status {
                "completed" | "done" => info.done += 1,
                "in_progress" | "active" => info.in_progress += 1,
                "blocked" => {
                    info.blocked += 1;
                    is_blocked = true;
                }
                "pending" | "paused" | "todo" => {
                    if has_blockers && ready != Some(true) {
                        info.blocked += 1;
                        is_blocked = true;
                    }
                }
                _ => info.unknown += 1,
            }
            if let Some(id) = item
                .get("id")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                info.task_statuses.push((id.to_string(), is_blocked));
            } else if is_blocked {
                info.anon_blocked += 1;
            }
        }
        if info.total > 0 {
            info.has_tasks_or_counts = true;
            Some(info)
        } else {
            None
        }
    }

    fn from_value(
        value: &serde_json::Value,
        is_timeline: bool,
        full_snapshot_tool: bool,
    ) -> Option<TaskProgressInfo> {
        let (pct, invalid_pct) = extract_progress_pct(value, is_timeline);
        let progress_status = extract_progress_status(value);
        let tree_id = extract_tree_id(value);
        let has_tasks_array = value
            .get("todos")
            .or_else(|| value.get("tasks"))
            .and_then(|v| v.as_array())
            .is_some()
            || value
                .get("tree")
                .and_then(|t| t.get("tasks"))
                .and_then(|v| v.as_array())
                .is_some();

        let mut info = if let Some(arr) = value
            .get("todos")
            .or_else(|| value.get("tasks"))
            .and_then(|v| v.as_array())
        {
            count_items(arr)
        } else if let Some(arr) = value
            .get("tree")
            .and_then(|t| t.get("tasks"))
            .and_then(|v| v.as_array())
        {
            count_items(arr)
        } else if let Some(arr) = value
            .get("trees")
            .and_then(|v| v.as_array())
            .and_then(|arr| arr.first())
            .and_then(|t| t.get("tasks"))
            .and_then(|v| v.as_array())
        {
            count_items(arr)
        } else if let Some(next) = value.get("next").filter(|v| v.is_object()) {
            count_items(std::slice::from_ref(next))
        } else if let Some(arr) = value.as_array() {
            count_items(arr)
        } else if value.get("status").and_then(|v| v.as_str()).is_some()
            && (value.get("id").is_some()
                || value.get("subject").is_some()
                || value.get("content").is_some()
                || value.get("blocked_by").is_some()
                || value.get("blockedBy").is_some())
        {
            count_items(std::slice::from_ref(value))
        } else {
            None
        }
        .unwrap_or_default();

        let mut has_counts = false;
        if let Some(counts) = value
            .get("counts")
            .or_else(|| value.get("tree").and_then(|t| t.get("counts")))
            .and_then(|v| v.as_object())
        {
            has_counts = true;
            info.has_tasks_or_counts = true;
            let u = |k: &str| counts.get(k).and_then(|v| v.as_u64()).map(|n| n as usize);
            if info.total == 0 {
                info.done = u("done").or_else(|| u("completed")).unwrap_or(0);
                info.in_progress = u("in_progress").or_else(|| u("active")).unwrap_or(0);
                info.blocked = u("blocked").unwrap_or(0);
                info.anon_blocked = info.blocked;
                let pending = u("pending").unwrap_or(0) + u("paused").unwrap_or(0);
                info.total =
                    u("total").unwrap_or(info.done + info.in_progress + info.blocked + pending);
            } else if let Some(b) = u("blocked") {
                let id_blocked = info.task_statuses.iter().filter(|(_, blk)| *blk).count();
                let extra_anon = b.saturating_sub(id_blocked + info.anon_blocked);
                info.anon_blocked += extra_anon;
                info.blocked = info.blocked.max(b);
            }
        }
        if invalid_pct {
            info.unknown += 1;
        }
        match progress_status {
            Some(Ok(is_blk)) => {
                info.has_progress_status = true;
                info.status_blocked = is_blk;
            }
            Some(Err(())) => {
                info.has_progress_status = true;
                info.unknown += 1;
            }
            None => {}
        }
        info.tree_id = tree_id;
        info.is_full_snapshot = full_snapshot_tool && (has_tasks_array || has_counts);
        if let Some(pct) = pct {
            info.progress_pct = Some(pct);
        } else if !is_timeline && info.total > 0 {
            info.progress_pct = Some(((info.done * 100) / info.total) as u64);
        }
        (info.total > 0
            || info.progress_pct.is_some()
            || info.blocked > 0
            || info.unknown > 0
            || info.has_progress_status)
            .then_some(info)
    }

    if is_timeline {
        let meta_info = node
            .result_meta
            .as_ref()
            .and_then(|m| m.get("timeline"))
            .and_then(|v| from_value(v, true, full_snapshot_tool));
        let content_info = crate::render::tool::parse_raw_result_json(node.raw_result.as_ref())
            .and_then(|v| from_value(&v, true, full_snapshot_tool));
        match (meta_info, content_info) {
            (Some(meta), Some(content)) => {
                let mut merged = if content.has_tasks_or_counts {
                    content.clone()
                } else {
                    meta.clone()
                };
                merged.progress_pct = meta.progress_pct.or(content.progress_pct);
                merged.tree_id = meta.tree_id.or(content.tree_id);
                merged.is_full_snapshot = content.is_full_snapshot || meta.is_full_snapshot;
                merged.unknown = meta.unknown.max(content.unknown);
                if content.has_progress_status {
                    merged.has_progress_status = true;
                    merged.status_blocked = content.status_blocked;
                } else if meta.has_progress_status {
                    merged.has_progress_status = true;
                    merged.status_blocked = meta.status_blocked;
                }
                return Some(merged);
            }
            (Some(info), None) | (None, Some(info)) => return Some(info),
            (None, None) => {}
        }
    } else {
        if let Some(timeline_meta) = node.result_meta.as_ref().and_then(|m| m.get("timeline")) {
            if let Some(info) = from_value(timeline_meta, false, false) {
                return Some(info);
            }
        }
        if let Some(parsed) = crate::render::tool::parse_raw_result_json(node.raw_result.as_ref()) {
            if let Some(info) = from_value(&parsed, false, false) {
                return Some(info);
            }
        }
    }
    let is_generic = node
        .view
        .as_ref()
        .and_then(|v| v.get("card"))
        .and_then(|v| v.as_str())
        .is_none_or(|c| c == "generic");
    if is_generic {
        if let Some(view) = node.view.as_ref()
            && let Some(doc) = crate::render::tool::presented_document(view)
            && let Ok(parsed) = serde_json::from_str::<serde_json::Value>(doc.trim())
            && let Some(info) = from_value(&parsed, is_timeline, full_snapshot_tool)
        {
            return Some(info);
        }
        if !node.body.trim().is_empty()
            && let Ok(parsed) = serde_json::from_str::<serde_json::Value>(node.body.trim())
            && let Some(info) = from_value(&parsed, is_timeline, full_snapshot_tool)
        {
            return Some(info);
        }
    }
    if !is_timeline
        && let Some(raw) = node.raw_arguments.as_deref()
        && let Ok(parsed) = serde_json::from_str::<serde_json::Value>(raw)
        && let Some(info) = from_value(&parsed, false, false)
    {
        return Some(info);
    }
    None
}

/// Deduplicated blocked-task count across a tool run keyed by `(tree_id, task_id)`,
/// handling full snapshots (`timeline_read`/`timeline_pull`) vs deltas and
/// preserving anonymous blocked warnings without dropping them when id-bearing
/// tasks also exist.
fn summarize_group_blocked_count(nodes: &[FullscreenNode], run: &[usize]) -> usize {
    #[derive(Default)]
    struct TreeBlockedState {
        by_id: HashMap<String, bool>,
        anon_blocked: usize,
        status_blocked: bool,
    }
    let mut trees: HashMap<String, TreeBlockedState> = HashMap::new();
    for &idx in run {
        let Some(info) = parse_task_progress(&nodes[idx]) else {
            continue;
        };
        let tree_key = info.tree_id.unwrap_or_default();
        let state = trees.entry(tree_key).or_default();
        if info.is_full_snapshot {
            state.by_id.clear();
            for (id, is_blocked) in info.task_statuses {
                state.by_id.insert(id, is_blocked);
            }
            state.anon_blocked = info.anon_blocked;
            state.status_blocked = info.status_blocked;
        } else {
            let had_ids = !info.task_statuses.is_empty();
            for (id, is_blocked) in info.task_statuses {
                state.by_id.insert(id, is_blocked);
            }
            if info.anon_blocked > 0 || !had_ids {
                state.anon_blocked = info.anon_blocked;
            }
            if info.has_progress_status {
                state.status_blocked = info.status_blocked;
            }
        }
    }
    trees
        .values()
        .map(|state| {
            let id_blocked = state.by_id.values().filter(|&&b| b).count();
            let explicit = id_blocked + state.anon_blocked;
            if explicit > 0 {
                explicit
            } else if state.status_blocked {
                1
            } else {
                0
            }
        })
        .sum()
}

/// True when a settled tool carries an abnormal HTTP error status (`>= 400`)
/// or an abnormal task status that must stay unmerged. For timeline tools,
/// business-blocked stays mergeable and is surfaced prominently via warning
/// summary; genuinely unknown statuses stay unmerged.
fn tool_has_abnormal_task(node: &FullscreenNode) -> bool {
    let Some(info) = parse_task_progress(node) else {
        return false;
    };
    if is_timeline_tool(node) {
        info.unknown > 0
    } else {
        info.blocked > 0 || info.unknown > 0
    }
}

fn read_line_counts_from_node(node: &FullscreenNode) -> Option<(usize, Option<usize>)> {
    if let Some(view) = node.view.as_ref()
        && view.get("card").and_then(|v| v.as_str()) == Some("read")
    {
        let shown = view
            .get("lines")
            .and_then(|v| v.as_array())
            .map(Vec::len)
            .unwrap_or(0);
        let total = view
            .get("totalLines")
            .and_then(|v| v.as_u64())
            .map(|n| n as usize);
        return (shown > 0).then_some((shown, total));
    }
    if matches!(tool_name_of(node), Some("read" | "read_file"))
        && let Some(meta) = node.result_meta.as_ref()
    {
        let shown = meta
            .get("lines")
            .and_then(|v| v.as_u64())
            .map(|n| n as usize)
            .or_else(|| meta.get("lines").and_then(|v| v.as_array()).map(Vec::len))
            .unwrap_or(0);
        let total = meta
            .get("totalLines")
            .and_then(|v| v.as_u64())
            .map(|n| n as usize);
        return (shown > 0).then_some((shown, total));
    }
    None
}

fn format_blocked_badge(blocked: usize) -> String {
    crate::i18n::format_tr(
        crate::i18n::tr_count(k::TL_BLOCKED_ONE, k::TL_BLOCKED_OTHER, blocked),
        &[("n", blocked.to_string())],
    )
}

fn resource_count(count: usize, templates: bool) -> String {
    let (one, other) = if templates {
        (k::TL_TEMPLATES_ONE, k::TL_TEMPLATES_OTHER)
    } else {
        (k::TL_RESOURCES_ONE, k::TL_RESOURCES_OTHER)
    };
    crate::i18n::format_tr(
        crate::i18n::tr_count(one, other, count),
        &[("n", count.to_string())],
    )
}

/// Grounded MCP resource digest shared by Detailed single rows and Debug's
/// operation result column: list counts / template counts / first content MIME
/// (`· blob` for binary contents).
fn mcp_result_summary(node: &FullscreenNode) -> Option<String> {
    let name = tool_name_of(node)?;
    if !matches!(
        name,
        "list_mcp_resources" | "list_mcp_resource_templates" | "read_mcp_resource"
    ) {
        return None;
    }
    let value = crate::render::tool::parse_raw_result_json(node.raw_result.as_ref())
        .or_else(|| serde_json::from_str(node.body.trim()).ok())?;
    match name {
        "list_mcp_resources" => {
            let count = value.get("resources")?.as_array()?.len();
            Some(resource_count(count, false))
        }
        "list_mcp_resource_templates" => {
            let count = value.get("resourceTemplates")?.as_array()?.len();
            Some(resource_count(count, true))
        }
        "read_mcp_resource" => {
            let first = value.get("contents")?.as_array()?.first()?;
            let mime = first
                .get("mimeType")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|mime| !mime.is_empty())?;
            let blob = first.get("blob").is_some_and(|b| {
                b.as_bool().unwrap_or_else(|| {
                    b.as_str().is_some_and(|s| !s.is_empty()) || b.is_object() || b.is_array()
                })
            });
            Some(if blob {
                format!("{mime} · blob")
            } else {
                mime.to_string()
            })
        }
        _ => None,
    }
}

/// Grounded single-tool result summary `(text, is_abnormal, is_warning)` for
/// Detailed single rows, derived strictly from presenter view fields, durable
/// `result_meta`/`raw_result`, or RC1 task JSON.
fn tool_single_result_summary(node: &FullscreenNode) -> Option<(String, bool, bool)> {
    if node.settled && !node.failed && !node.unfinished && node.result_is_error.is_none() {
        return Some((
            format!(
                "{} {}",
                crate::status_symbols::glyph(crate::status_symbols::WARNING),
                tr(k::TOOL_STATUS_UNKNOWN)
            ),
            false,
            true,
        ));
    }
    if let Some((shown, total)) = read_line_counts_from_node(node) {
        let label = match total {
            Some(t) if t > shown => format!("{shown}/{t} 行"),
            _ => format!("{shown} 行"),
        };
        return Some((label, false, false));
    }
    if let Some((counts, paths, has_conflict)) = diff_stats_from_node(node) {
        let mut unique: HashSet<&str> = HashSet::new();
        for p in &paths {
            unique.insert(p.as_str());
        }
        let file_count = unique.len();
        let mut parts = Vec::new();
        if file_count > 1 {
            parts.push(crate::i18n::format_tr(
                crate::i18n::tr_count(k::TL_FILES_ONE, k::TL_FILES_OTHER, file_count),
                &[("n", file_count.to_string())],
            ));
        }
        if has_conflict {
            parts.push(tr(k::TL_FILE_CONFLICT).to_string());
            return Some((parts.join(" · "), false, true));
        }
        if let Some((add, del)) = counts
            && (add > 0 || del > 0)
        {
            parts.push(format!("+{add} −{del}"));
        }
        if !parts.is_empty() {
            return Some((parts.join(" · "), false, false));
        }
        return None;
    }
    if let Some(summary) = mcp_result_summary(node) {
        return Some((summary, false, false));
    }
    if let Some(view) = node.view.as_ref() {
        match view.get("card").and_then(|v| v.as_str()) {
            Some("search") => {
                let total = view.get("total").and_then(|v| v.as_u64()).or_else(|| {
                    view.get("files").and_then(|v| v.as_array()).map(|files| {
                        if view.get("shape").and_then(|v| v.as_str()) == Some("paths") {
                            files.len() as u64
                        } else {
                            files
                                .iter()
                                .filter_map(|f| f.get("matches").and_then(|m| m.as_array()))
                                .map(|m| m.len() as u64)
                                .sum()
                        }
                    })
                })?;
                let plus = if view
                    .get("truncated")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false)
                {
                    "+"
                } else {
                    ""
                };
                let unit = if view.get("shape").and_then(|v| v.as_str()) == Some("paths") {
                    "个文件"
                } else {
                    "处匹配"
                };
                return Some((format!("{total}{plus} {unit}"), false, false));
            }
            Some("terminal") => {
                if view.get("exitCode").and_then(|v| v.as_i64()) == Some(0) {
                    return Some(("exit 0".to_string(), false, false));
                }
                return None;
            }
            Some("web") => {
                if view.get("kind").and_then(|v| v.as_str()) == Some("fetch") {
                    let code = view.get("statusCode").and_then(|v| v.as_u64())?;
                    return Some((format!("HTTP {code}"), code >= 400, false));
                }
                if let Some(results) = view.get("results").and_then(|v| v.as_array()) {
                    return Some((format!("{} 条来源", results.len()), false, false));
                }
                return None;
            }
            _ => {}
        }
    }
    let Some(info) = parse_task_progress(node) else {
        if tool_name_of(node) == Some("timeline_tree")
            && node.settled
            && !node.failed
            && node.result_is_error == Some(false)
        {
            let created = crate::render::tool::parse_raw_result_json(node.raw_result.as_ref())
                .is_some_and(|v| {
                    v.get("activeTree").is_some()
                        || v.get("trees").is_some()
                        || v.get("tree").is_some()
                })
                || node
                    .result_meta
                    .as_ref()
                    .and_then(|m| m.get("timeline"))
                    .is_some_and(|t| t.get("tree").is_some() || t.get("activeTree").is_some());
            if created {
                return Some((tr(k::TL_CREATED).to_string(), false, false));
            }
        }
        return None;
    };
    if is_timeline_tool(node) {
        let blocked = info.blocked.max(usize::from(info.status_blocked));
        let warning = blocked > 0;
        let abnormal = info.unknown > 0;
        if tool_name_of(node) == Some("timeline_pull") {
            if blocked > 0 {
                return Some((format_blocked_badge(blocked), abnormal, true));
            }
            if info.unknown > 0 {
                return Some(("状态未知".to_string(), true, false));
            }
            if info.done > 0 {
                return Some(("已完成".to_string(), false, false));
            }
            if info.in_progress > 0 {
                return Some(("进行中".to_string(), false, false));
            }
            return Some(("待处理".to_string(), false, false));
        }
        let mut parts = Vec::new();
        if let Some(pct) = info.progress_pct {
            parts.push(format!("{pct}%"));
        } else if info.total > 0 {
            parts.push(format!("{}/{} 完成", info.done, info.total));
        }
        if blocked > 0 {
            parts.push(format_blocked_badge(blocked));
        } else if info.unknown > 0 {
            parts.push(format!("{} 未知", info.unknown));
        }
        return (!parts.is_empty()).then_some((parts.join(" · "), abnormal, warning));
    }
    let abnormal = info.blocked > 0 || info.unknown > 0;
    if info.total == 1 {
        let key = if info.blocked == 1 {
            k::TODO_STATUS_BLOCKED
        } else if info.unknown == 1 {
            k::TOOL_STATUS_UNKNOWN
        } else if info.done == 1 {
            k::TODO_STATUS_DONE
        } else if info.in_progress == 1 {
            k::TODO_STATUS_ACTIVE
        } else {
            k::TODO_STATUS_PENDING
        };
        return Some((tr(key).to_string(), abnormal, false));
    }
    let mut out = tw!(k::TODO_PROGRESS, "done" => info.done, "total" => info.total);
    for (key, count) in [
        (k::TODO_BLOCKED_COUNT, info.blocked),
        (k::TODO_UNKNOWN_COUNT, info.unknown),
        (k::TODO_ACTIVE_COUNT, info.in_progress),
    ] {
        if count > 0 {
            out.push_str(" · ");
            out.push_str(&tw!(key, "n" => count));
            break;
        }
    }
    Some((out, abnormal, false))
}

/// Compact result summary `(Option<text>, is_warning)` for a Detailed tool
/// group header derived from verified member facts.
fn summarize_detailed_run_result(
    nodes: &[FullscreenNode],
    run: &[usize],
) -> (Option<String>, Option<String>, bool) {
    if let Some(diff) = summarize_run_diff(nodes, run) {
        let files_label = |n: usize| {
            crate::i18n::format_tr(
                crate::i18n::tr_count(k::TL_FILES_ONE, k::TL_FILES_OTHER, n),
                &[("n", n.to_string())],
            )
        };
        if diff.partial_missing {
            let mut parts = vec![tr(k::TL_FILE_PARTIAL).to_string()];
            if diff.has_conflict {
                parts.push(tr(k::TL_FILE_CONFLICT).to_string());
            }
            let compact = if diff.has_conflict {
                format!(
                    "{}·{}",
                    tr(k::TL_FILE_PARTIAL_SHORT),
                    tr(k::TL_FILE_CONFLICT)
                )
            } else {
                tr(k::TL_FILE_PARTIAL_SHORT).to_string()
            };
            return (Some(parts.join(" · ")), Some(compact), true);
        }
        if diff.has_conflict {
            let mut parts = Vec::new();
            if diff.files > 0 {
                parts.push(files_label(diff.files));
            }
            parts.push(tr(k::TL_FILE_CONFLICT).to_string());
            return (
                Some(parts.join(" · ")),
                Some(tr(k::TL_FILE_CONFLICT).to_string()),
                true,
            );
        }
        if let Some((add, del)) = diff.counts
            && (add > 0 || del > 0)
        {
            let delta = format!("+{add} −{del}");
            return (Some(delta.clone()), Some(delta), false);
        }
        if diff.files > 0 {
            return (Some(files_label(diff.files)), None, false);
        }
        return (None, None, false);
    }
    if run.iter().all(|&idx| is_timeline_tool(&nodes[idx])) {
        let pcts: Vec<String> = run
            .iter()
            .filter_map(|&idx| parse_task_progress(&nodes[idx]).and_then(|i| i.progress_pct))
            .map(|pct| format!("{pct}%"))
            .collect();
        let blocked = summarize_group_blocked_count(nodes, run);
        let mut parts = Vec::new();
        if !pcts.is_empty() {
            parts.push(pcts.join(" → "));
        }
        if blocked > 0 {
            parts.push(format_blocked_badge(blocked));
        }
        if !parts.is_empty() {
            return (Some(parts.join(" · ")), None, blocked > 0);
        }
    }
    if run
        .iter()
        .all(|&idx| tool_name_of(&nodes[idx]) == Some("read_mcp_resource"))
    {
        return (Some(resource_count(run.len(), false)), None, false);
    }
    let first_key = tool_op_group_key_and_verb(&nodes[run[0]]).map(|(k, _)| k);
    match first_key.as_deref() {
        Some("edit" | "patch") => (None, None, false),
        Some("read") => {
            let mut total_lines = 0usize;
            for &idx in run {
                if let Some((shown, _)) = read_line_counts_from_node(&nodes[idx]) {
                    total_lines += shown;
                }
            }
            (
                (total_lines > 0).then(|| format!("共 {total_lines} 行")),
                None,
                false,
            )
        }
        Some("search" | "browse") => {
            let paths = nodes[run[0]]
                .view
                .as_ref()
                .and_then(|v| v.get("shape"))
                .and_then(|v| v.as_str())
                == Some("paths");
            let mut total = 0u64;
            let mut any = false;
            for &idx in run {
                if let Some(view) = nodes[idx].view.as_ref() {
                    if let Some(n) = view.get("total").and_then(|v| v.as_u64()) {
                        total += n;
                        any = true;
                    }
                }
            }
            (
                any.then(|| {
                    if paths {
                        format!("共 {total} 个文件")
                    } else {
                        format!("共 {total} 处匹配")
                    }
                }),
                None,
                false,
            )
        }
        Some("web_search") => {
            let mut total = 0usize;
            for &idx in run {
                total += nodes[idx]
                    .view
                    .as_ref()
                    .and_then(|v| v.get("results"))
                    .and_then(|v| v.as_array())
                    .map(Vec::len)
                    .unwrap_or(0);
            }
            (
                (total > 0).then(|| format!("共 {total} 条来源")),
                None,
                false,
            )
        }
        Some("run") => {
            let all_zero = run.iter().all(|&idx| {
                nodes[idx]
                    .view
                    .as_ref()
                    .and_then(|v| v.get("exitCode"))
                    .and_then(|v| v.as_i64())
                    == Some(0)
            });
            (all_zero.then(|| "exit 0".to_string()), None, false)
        }
        _ => match run
            .last()
            .and_then(|&idx| tool_single_result_summary(&nodes[idx]))
        {
            Some((text, _, warning)) => (Some(text), None, warning),
            None => (None, None, false),
        },
    }
}

/// Compute per-turn layout flags for ONE contiguous `turn_scope` slice:
/// - `is_final_assistant`: the last settled, non-shadowed Assistant in the
///   true `turn_scope` (checked against ALL `nodes` in that scope, including
///   hidden tools) when NO `Tool` or `Error` follows it. A trailing
///   `TurnComplete` never re-promotes intermediate prose that was followed by
///   a tool call.
fn apply_layout_flags_for_scope(
    nodes: &[FullscreenNode],
    entries: &mut [ProjectedNode],
    preset: Option<&str>,
) {
    if entries.is_empty() {
        return;
    }
    for entry in entries.iter_mut() {
        entry.is_final_assistant = false;
    }
    let scope = entries[0].turn_scope;
    let ns = nodes.partition_point(|n| n.turn_scope < scope);
    let ne = nodes.partition_point(|n| n.turn_scope <= scope);
    let scope_nodes = &nodes[ns..ne];

    let final_id = scope_nodes
        .iter()
        .rposition(|n| n.kind == FullscreenNodeKind::Assistant && !n.shadowed)
        .and_then(|idx| {
            let settled = scope_nodes[idx].settled;
            let has_following_activity = scope_nodes[idx + 1..].iter().any(|n| {
                n.kind == FullscreenNodeKind::Tool
                    || (n.kind == FullscreenNodeKind::Error
                        && !(preset == Some("default") && n.outcome == TurnOutcome::Cancelled))
            });
            (settled && !has_following_activity).then_some(scope_nodes[idx].id)
        });

    if let Some(fid) = final_id
        && let Some(e_idx) = entries.iter().position(|e| {
            e.kind == FullscreenNodeKind::Assistant && !e.shadowed && e.first_id == fid
        })
    {
        entries[e_idx].is_final_assistant = true;
    }
}

impl FullscreenNode {
    pub(super) fn compaction_line(
        &self,
        width: usize,
        selected: bool,
        offset: i64,
    ) -> Line<'static> {
        let readable = matches!(self.summary, SummaryDocument::Text(_));
        let pruned = !self.failed && !readable && matches!(self.price, CompactionPrice::Prune(_));
        let icon = if self.failed {
            crate::theme::glyph(|g| &g.compaction_failed)
        } else if pruned || readable || matches!(self.summary, SummaryDocument::Missing) {
            crate::theme::glyph(|g| &g.compacted)
        } else {
            crate::theme::glyph(|g| &g.timeline_anchor)
        };
        let title = if pruned {
            tr(k::FS_PRUNE_TITLE)
        } else {
            self.title.as_ref()
        };
        let clock = crate::tui::format_clock_local(self.time, offset);
        let mut label = match clock {
            Some(clock) if self.failed => format!("{icon} {clock} · {title}"),
            Some(clock) => format!("{icon} {title} · {clock}"),
            None => format!("{icon} {title}"),
        };
        if matches!(self.summary, SummaryDocument::Missing) {
            label.push_str(" · ");
            label.push_str(tr(k::FS_SUMMARY_MISSING));
        }
        let price = if self.failed {
            String::new()
        } else {
            self.price.label()
        };
        label.push_str(&price);
        let action = if selected && readable {
            if crate::selection::display_width(&label)
                + crate::selection::display_width(tr(k::FS_SUMMARY_OPEN))
                + 1
                > width
            {
                "Enter"
            } else {
                tr(k::FS_SUMMARY_OPEN)
            }
        } else if selected && matches!(self.summary, SummaryDocument::Unavailable) {
            tr(k::FS_SUMMARY_RETURN)
        } else {
            ""
        };
        let budget = width.saturating_sub(
            crate::selection::display_width(action) + usize::from(!action.is_empty()),
        );
        if crate::selection::display_width(&label) > budget && !self.failed {
            label = label
                .trim_start_matches(icon)
                .trim_start()
                .replace(" · ", " ");
            if crate::selection::display_width(&label) > budget && !price.is_empty() {
                label = label
                    .trim_end_matches(price.trim_start_matches(" · "))
                    .trim_end()
                    .to_owned();
            }
        }
        let style = if self.failed {
            Style::default().fg(crate::theme::palette().accent_error)
        } else {
            compaction_secondary()
        };
        let mut line = Line::styled(crate::selection::truncate(&label, budget), style);
        if !selected {
            return crate::selection::fill(line, width, crate::theme::panel_surface())
                .patch_style(crate::theme::panel_surface());
        }
        line = crate::selection::fill(
            line,
            width.saturating_sub(crate::selection::display_width(action)),
            Style::default(),
        );
        if !action.is_empty() {
            line.spans.push(Span::styled(
                action,
                if readable {
                    crate::theme::active_tab_style()
                } else {
                    compaction_secondary()
                },
            ));
        }
        line
    }
}
