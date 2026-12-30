//! `PresentationModel` 的 state 相关方法（从 `fullscreen.rs` 的 `impl` 移出；子模块可直接访问私有字段）。

use super::*;

impl PresentationModel {
    pub fn new() -> Self {
        Self {
            nodes: Vec::new(),
            entries: Vec::new(),
            user_prompt_entries: Vec::new(),
            entry_index: HashMap::new(),
            node_index: HashMap::new(),
            call_candidates: HashMap::new(),
            unsettled_tools: Vec::new(),
            seq_nodes: HashMap::new(),
            history_fold_active: false,
            history_transient_touched: false,
            est_rows: Vec::new(),
            est_bit: Vec::new(),
            est_total: 0,
            tree_dirty: false,
            work: WorkBudget::default(),
            next_id: 1,
            current_turn: 0,
            turn_scope_counter: 0,
            turn_scope_turn: None,
            last_turn_end: None,
            in_explicit_turn: false,
            turn_scope_closed: false,
            assistant_id: None,
            thinking_id: None,
            selected_id: None,
            debug_detail_selection: None,
            focus: FullscreenFocus::Composer,
            follow: true,
            scroll_top: 0,
            anchor: None,
            pending_reading: None,
            reading_selection: false,
            viewer: None,
            viewer_cache_rebuilds: 0,
            todo: TodoModel::default(),
            show_timeline: false,
            thinking_default: ThinkingDefault::Auto,
            display_preset: None,
            display_items: HashMap::new(),
            cache: HashMap::new(),
            cached_ids: HashSet::new(),
            last_width: 0,
            last_height: 0,
            last_total_rows: 0,
            last_row_ids: Vec::new(),
            last_row_sticky: Vec::new(),
            last_row_node_offsets: Vec::new(),
            last_row_titles: Vec::new(),
            last_row_completion_usage: Vec::new(),
            completion_hover: None,
            timeline_rect: None,
            reader_modal: None,
            manual_scroll_pending: false,
            tool_group_epoch: 0,
            orca: crate::terminal_env::TerminalEnv::current().orca,
            change_actions: Vec::new(),
            pending_group_hooks: HashSet::new(),
            expanded_tool_groups: HashSet::new(),
            materialized_body_bytes: 0,
            last_row_texts: Vec::new(),
            read_layout: Default::default(),
            read_revision: 0,
            scrollbar_drag: false,
            shell_nodes: HashMap::new(),
            shell_notice_message_ids: HashSet::new(),
            turn_ends: HashMap::new(),
            turn_starts: Vec::new(),
            turn_outcomes: HashMap::new(),
            last_rail: None,
            last_rail_hover: None,
            hover_preview: None,
            pending_compaction_start: None,
            pending_compaction_summary: None,
            replay_tail_orphan_owed: false,
            step_start_time: None,
            tz_offset_minutes: 0,
            retrying: None,
            turn_start_time: None,
            session_id: None,
            session_cwd: None,
            last_folded_execution: None,
            job_facts: HashMap::new(),
            job_nodes: HashMap::new(),
            observed_settlements: HashMap::new(),
            live_job_states: HashMap::new(),
        }
    }

    /// the execution node folded by the current event (see the field doc).
    pub(crate) fn last_folded_execution(&self) -> Option<u64> {
        self.last_folded_execution
    }

    pub(crate) fn close_thinking_groups(&mut self) {
        if !self.merges_thinking() {
            return;
        }
        for entry in &self.entries {
            let Some(ids) = entry.member_ids.as_ref().filter(|_| !entry.collapsed) else {
                continue;
            };
            if ids.iter().any(|&id| {
                self.node_by_id(id)
                    .is_some_and(|n| n.kind == FullscreenNodeKind::Thinking)
            }) {
                self.expanded_tool_groups.remove(&entry.fold_key());
            }
        }
    }

    pub(crate) fn refresh_thinking_projection(&mut self) {
        self.rebuild_projection();
        if let Some(id) = self.selected_id
            && !self.entry_index.contains_key(&id)
        {
            self.select_nearest_visible(id);
        }
    }

    /// mirror the user-level `/thinking` default from the one
    /// `display_config` snapshot. `apply_existing` is true only when the
    /// payload carries a **newer** `/thinking` revision or the default itself
    /// changed; an ordinary settings save / host notification that re-pushes
    /// the same snapshot must NOT clear manual `e` / Ctrl+E pins. When applied,
    /// every existing Thinking node takes the target fold and manual pins are
    /// cleared (the explicit user-level choice wins); `auto` only changes the
    /// rule for future nodes.
    pub(crate) fn set_thinking_default(&mut self, default: ThinkingDefault, apply_existing: bool) {
        if !apply_existing {
            self.thinking_default = default;
            return;
        }
        self.close_thinking_groups();
        self.thinking_default = default;
        if default == ThinkingDefault::Auto {
            self.refresh_thinking_projection();
            return;
        }
        let target_collapsed = default == ThinkingDefault::Collapsed;
        for node in &mut self.nodes {
            if node.kind != FullscreenNodeKind::Thinking {
                continue;
            }
            node.collapsed = target_collapsed;
            node.fold_touched = false;
            node.version += 1;
        }
        self.refresh_thinking_projection();
    }

    /// resolve a presentation node by its stable id (Viewer/expand live
    /// identity; `None` after a reset → caller uses its honest snapshot).
    pub(crate) fn node_by_id(&self, id: u64) -> Option<&FullscreenNode> {
        self.node_index.get(&id).map(|&index| &self.nodes[index])
    }

    /// Mutable O(1) node lookup by stable id (same index as `node_by_id`).
    pub(crate) fn node_mut(&mut self, id: u64) -> Option<&mut FullscreenNode> {
        let index = *self.node_index.get(&id)?;
        self.nodes.get_mut(index)
    }

    /// Enter a dedicated history-batch fold: per-event projected-entry and
    /// render-cache maintenance is deferred to [`Self::end_history_fold`].
    /// The rebuild is authoritative durable-derived state, so it clears the
    /// transient-touched marker.
    pub fn begin_history_fold(&mut self) {
        self.history_fold_active = true;
        self.history_transient_touched = false;
    }

    /// Mark the model as touched by a transient/non-durable frame. Until an
    /// authoritative durable rebuild, its prefix must not be stashed.
    pub fn mark_transient_touched(&mut self) {
        self.history_transient_touched = true;
    }

    /// True when the current fold is entirely durable-derived and may be
    /// stashed as a warm-switch prefix.
    pub fn is_stashable(&self) -> bool {
        !self.history_transient_touched
    }

    /// Seal a history-batch fold with ONE full projection rebuild. The batch's
    /// final state is the single source; no intermediate entry state was ever
    /// rendered or read.
    pub fn end_history_fold(&mut self) {
        if !self.history_fold_active {
            return;
        }
        self.history_fold_active = false;
        self.cache.clear();
        self.cached_ids.clear();
        self.rebuild_projection();
        if self.follow {
            self.selected_id = self.last_projected_id();
        }
    }

    /// Take the pure folded history off this model, keeping every live/
    /// transient field where it is (see [`PureHistory`]). The model's derived
    /// indexes are rebuilt from the remaining empty node list, so a subsequent
    /// fold starts clean while the interaction state survives.
    pub fn take_pure_history(&mut self) -> PureHistory {
        self.change_actions.clear();
        for node in &mut self.nodes {
            if let Some(changes::ChangeRow::File {
                source, pending, ..
            }) = &mut node.change
            {
                *pending = None;
                node.body = source.delivery_path().unwrap_or_default().to_owned();
                node.collapsed = true;
            }
        }
        let nodes = std::mem::take(&mut self.nodes);
        let history = PureHistory {
            nodes,
            next_id: self.next_id,
            current_turn: self.current_turn,
            turn_scope_counter: self.turn_scope_counter,
            turn_scope_turn: self.turn_scope_turn,
            last_turn_end: self.last_turn_end,
            in_explicit_turn: self.in_explicit_turn,
            turn_scope_closed: self.turn_scope_closed,
            assistant_id: self.assistant_id,
            thinking_id: self.thinking_id,
            todo: std::mem::take(&mut self.todo),
            tool_group_epoch: self.tool_group_epoch,
            pending_group_hooks: std::mem::take(&mut self.pending_group_hooks),
            shell_nodes: std::mem::take(&mut self.shell_nodes),
            shell_notice_message_ids: std::mem::take(&mut self.shell_notice_message_ids),
            turn_ends: std::mem::take(&mut self.turn_ends),
            turn_starts: std::mem::take(&mut self.turn_starts),
            turn_outcomes: std::mem::take(&mut self.turn_outcomes),
            pending_compaction_start: self.pending_compaction_start.take(),
            pending_compaction_summary: self.pending_compaction_summary.take(),
            replay_tail_orphan_owed: self.replay_tail_orphan_owed,
            step_start_time: self.step_start_time,
            retrying: self.retrying.clone(),
            turn_start_time: self.turn_start_time,
            session_id: self.session_id.clone(),
            session_cwd: self.session_cwd.clone(),
            job_facts: std::mem::take(&mut self.job_facts),
            job_nodes: std::mem::take(&mut self.job_nodes),
            // Filled by `TimelineModel::take_pure_history`: the
            // presentation model does not own prompt history or turn counters.
            prompt_history: Vec::new(),
            timeline_turn: 0,
            timeline_step: 0,
        };
        // Process-live job facts never leave the live model (see `PureHistory`).
        self.observed_settlements.clear();
        self.live_job_states.clear();
        // The derived caches describe the nodes that just left this model.
        self.node_index.clear();
        self.call_candidates.clear();
        self.unsettled_tools.clear();
        self.seq_nodes.clear();
        self.entries.clear();
        self.user_prompt_entries.clear();
        self.entry_index.clear();
        self.est_rows.clear();
        self.est_bit.clear();
        self.est_total = 0;
        self.tree_dirty = false;
        self.cache.clear();
        self.cached_ids.clear();
        history
    }

    /// Restore a cached pure history prefix in place (O(1) moves; the derived
    /// projection is rebuilt once). The live/transient fields of THIS model are
    /// untouched, so a warm switch-back never resurrects a stale draft, card,
    /// shell or overlay.
    ///
    /// The caller must already have run [`TimelineModel::reset_session_projection`]
    /// (generation identity, locale, config and overlays are reset there).
    pub fn restore_pure_history(&mut self, history: PureHistory) {
        // A restore always follows a session reset in the transport contract.
        // Be defensive anyway: never merge two histories into one node list.
        self.history_transient_touched = false;
        self.node_index.clear();
        self.call_candidates.clear();
        self.unsettled_tools.clear();
        self.seq_nodes.clear();
        self.entries.clear();
        self.entry_index.clear();
        self.user_prompt_entries.clear();
        self.est_rows.clear();
        self.est_bit.clear();
        self.est_total = 0;
        self.nodes = history.nodes;
        let expand_patch = self.expand_patch_by_default();
        for node in &mut self.nodes {
            node.read_revision = self.read_revision;
            node.reset_patch_preview(expand_patch);
            node.refresh_delivery_title();
        }
        self.next_id = history.next_id;
        self.current_turn = history.current_turn;
        self.turn_scope_counter = history.turn_scope_counter;
        self.turn_scope_turn = history.turn_scope_turn;
        self.last_turn_end = history.last_turn_end;
        self.in_explicit_turn = history.in_explicit_turn;
        self.turn_scope_closed = history.turn_scope_closed;
        self.assistant_id = history.assistant_id;
        self.thinking_id = history.thinking_id;
        self.todo = history.todo;
        self.tool_group_epoch = history.tool_group_epoch;
        self.pending_group_hooks = history.pending_group_hooks;
        self.shell_nodes = history.shell_nodes;
        self.shell_notice_message_ids = history.shell_notice_message_ids;
        self.turn_ends = history.turn_ends;
        self.turn_starts = history.turn_starts;
        self.turn_outcomes = history.turn_outcomes;
        self.pending_compaction_start = history.pending_compaction_start;
        self.pending_compaction_summary = history.pending_compaction_summary;
        self.replay_tail_orphan_owed = history.replay_tail_orphan_owed;
        self.step_start_time = history.step_start_time;
        self.retrying = history.retrying;
        self.turn_start_time = history.turn_start_time;
        self.session_id = history.session_id;
        if self.session_cwd.is_none() {
            self.session_cwd = history.session_cwd;
        }
        self.job_facts = history.job_facts;
        self.job_nodes = history.job_nodes;
        // Process-live job facts always bind fresh (work-surface snapshots).
        self.observed_settlements.clear();
        self.live_job_states.clear();
        self.rebuild_node_indexes();
        self.cache.clear();
        self.cached_ids.clear();
        self.rebuild_projection();
        if self.follow {
            self.selected_id = self.last_projected_id();
        }
    }

    /// bind the presentation model to the current session identity. Called
    /// by the run loop when `chat_start`/`session_reset` establishes the
    /// active session; inherited (copied-history) job ownership is judged
    /// against it.
    pub fn set_session_id(&mut self, session_id: Option<String>) {
        self.session_id = session_id;
    }

    pub fn set_session_cwd(&mut self, session_cwd: Option<String>) {
        self.session_cwd = session_cwd.filter(|cwd| !cwd.trim().is_empty());
    }

    pub fn session_id(&self) -> Option<&str> {
        self.session_id.as_deref()
    }

    /// 当前 retry 投影 headline（None = 无 retry 在等待）。
    pub fn retrying(&self) -> Option<&str> {
        self.retrying.as_deref()
    }

    pub fn nodes(&self) -> &[FullscreenNode] {
        &self.nodes
    }

    pub fn selected_id(&self) -> Option<u64> {
        self.selected_id
    }

    pub fn focus(&self) -> FullscreenFocus {
        self.focus
    }

    /// a child transcript model is opened read-only in Timeline focus
    /// so ↑/↓/PageUp/PageDown navigate the transcript immediately; the
    /// default Composer focus would dead-end every reading key.
    pub fn set_focus(&mut self, focus: FullscreenFocus) {
        self.focus = focus;
    }

    pub fn follow(&self) -> bool {
        self.follow
    }

    pub fn anchor(&self) -> Option<StableAnchor> {
        self.anchor
    }

    pub fn scroll_top(&self) -> usize {
        self.scroll_top
    }

    /// mirror the one effective `showTimeline` snapshot from TS.
    pub fn set_show_timeline(&mut self, enabled: bool) {
        self.show_timeline = enabled;
    }

    pub fn show_timeline(&self) -> bool {
        self.show_timeline
    }

    /// rework: concrete renderer blockers for the last painted timeline
    /// rect. `None` means no Fullscreen geometry is known yet (tiny-window
    /// fallback, modal teardown, or before the first frame), so callers must
    /// not treat the rail as disabled. An empty vector means it is drawable.
    pub fn timeline_rail_blockers(&self) -> Option<Vec<TimelineRailBlocker>> {
        let rect = self.timeline_rect?;
        let mut blockers = Vec::new();
        if rect.width < TIMELINE_RAIL_MIN_WIDTH {
            blockers.push(TimelineRailBlocker::Width {
                actual: rect.width,
                required: TIMELINE_RAIL_MIN_WIDTH,
            });
        }
        if self.turn_starts.len() < TIMELINE_RAIL_MIN_TURNS {
            blockers.push(TimelineRailBlocker::Turns {
                actual: self.turn_starts.len(),
                required: TIMELINE_RAIL_MIN_TURNS,
            });
        }
        if rect.height < TIMELINE_RAIL_MIN_HEIGHT {
            blockers.push(TimelineRailBlocker::Height {
                actual: rect.height,
                required: TIMELINE_RAIL_MIN_HEIGHT,
            });
        }
        Some(blockers)
    }

    pub fn rail_hover(&self) -> Option<TimelineRailHit> {
        self.last_rail_hover
    }

    pub fn hover_preview(&self) -> Option<&str> {
        self.hover_preview.as_ref().map(|(_, text)| text.as_str())
    }

    pub fn clear_rail_hover(&mut self) {
        self.last_rail_hover = None;
        self.hover_preview = None;
    }

    /// restore the reader state captured when `/jump` opened. Values are
    /// presentation state, never message facts.
    pub fn restore_view(
        &mut self,
        selected_id: Option<u64>,
        anchor: Option<StableAnchor>,
        follow: bool,
        scroll_top: usize,
    ) {
        self.selected_id = selected_id;
        self.anchor = anchor;
        self.follow = follow;
        self.scroll_top = scroll_top;
        self.manual_scroll_pending = false;
    }

    /// rail hover preview reuses the same row label as the /jump picker.
    pub fn turn_label(&self, number: u64) -> Option<String> {
        self.jump_turn_rows()
            .into_iter()
            .find(|(turn, _, _)| *turn == number)
            .map(|(_, label, _)| label)
    }

    /// turn at the viewport top (first visible assignable row), if any.
    /// Used by `/jump` initial cursor and rail active tick.
    pub fn active_turn_number(&self) -> Option<u64> {
        let id = self.last_row_ids.iter().flatten().next().copied()?;
        let idx = self.turn_starts.partition_point(|a| a.node_id <= id);
        (idx > 0).then(|| self.turn_starts[idx - 1].number)
    }

    pub fn viewer(&self) -> Option<&BlockViewer> {
        self.viewer.as_ref()
    }

    /// The `/` query bar currently owns text input, so every printable key
    /// (including `q`/`y`/`n`/`/`) must reach it before any reader shortcut.
    pub fn viewer_search_input_open(&self) -> bool {
        self.viewer
            .as_ref()
            .is_some_and(BlockViewer::search_input_open)
    }

    pub(crate) fn paste_viewer_search(&mut self, text: &str) -> bool {
        self.viewer
            .as_mut()
            .is_some_and(|viewer| viewer.paste_search(text))
    }

    /// An accepted literal query is live; Esc clears it before closing.
    pub fn viewer_search_active(&self) -> bool {
        self.viewer.as_ref().is_some_and(BlockViewer::search_active)
    }

    pub fn viewer_search_input_text(&self) -> Option<String> {
        self.viewer
            .as_ref()
            .and_then(BlockViewer::search_input_text)
    }

    pub fn viewer_search_current_match(&self) -> Option<usize> {
        self.viewer
            .as_ref()
            .and_then(BlockViewer::search_current_match)
    }

    pub fn viewer_search_status(&self) -> Option<(&str, usize)> {
        self.viewer.as_ref().and_then(BlockViewer::search_status)
    }

    /// 回合总数（锚表长度；页头「回合 N/M」的分母）。
    pub fn turn_count(&self) -> u64 {
        self.turn_starts.len() as u64
    }

    /// Per-frame work counters from the last `viewport()` call (reset at
    /// frame start). Deterministic cost-contract evidence for tests.
    pub fn work(&self) -> WorkBudget {
        self.work
    }

    /// Test seam: a stable, comparable snapshot of the whole projection — the
    /// projected entry list (selection id, member ids, version, flags) plus the
    /// per-entry row estimates. Two fold orders/paths that agree here produce
    /// byte-identical frames.
    #[doc(hidden)]
    pub fn projection_fingerprint_for_test(&self) -> Vec<(u64, Vec<u64>, u64, bool, bool, usize)> {
        self.entries
            .iter()
            .zip(self.est_rows.iter())
            .map(|(entry, est)| {
                (
                    entry.selection_id,
                    entry.member_ids.clone().unwrap_or_default(),
                    entry.version,
                    entry.collapsed,
                    entry.group_header,
                    *est,
                )
            })
            .collect()
    }

    /// Test seam: force the O(history) reference projection rebuild so a test
    /// can compare the incremental maintenance path against it.
    #[doc(hidden)]
    pub fn rebuild_projection_for_test(&mut self) {
        self.rebuild_projection();
    }

    /// Cumulative reader physical-row layouts for deterministic frame-cost
    /// tests. A same-width frame reuses the prepared layout.
    pub fn viewer_cache_rebuilds(&self) -> usize {
        self.viewer_cache_rebuilds
            + self
                .viewer
                .as_ref()
                .map_or(0, |reader| reader.cache_rebuilds)
    }

    fn collapse_turn_usage_state(&mut self) {
        self.completion_hover = None;
        for node in &mut self.nodes {
            if node.kind == FullscreenNodeKind::TurnComplete && node.usage_expanded {
                node.usage_expanded = false;
                node.version += 1;
            }
        }
    }

    pub fn set_display_items(&mut self, items: &HashMap<String, bool>) {
        if &self.display_items == items {
            return;
        }
        let selected = self.selected_id;
        self.display_items.clone_from(items);
        if !self.show_turn_usage_footer() {
            self.collapse_turn_usage_state();
        }
        self.cache.clear();
        self.cached_ids.clear();
        self.rebuild_projection();
        if let Some(id) = selected
            && !self.entries.iter().any(|node| node.contains(id))
        {
            self.select_nearest_visible(id);
        }
    }

    pub fn set_display_preset(&mut self, preset: Option<&str>) {
        if self.display_preset.as_deref() == preset {
            return;
        }
        let selected = self.selected_id;
        self.display_preset = preset.map(str::to_owned);
        let collapse_prompts = !self.standard_timeline();
        let expand_patch = self.expand_patch_by_default();
        for node in &mut self.nodes {
            node.reset_patch_preview(expand_patch);
            if node.kind == FullscreenNodeKind::User && node.foldable && !node.fold_touched {
                node.collapsed = collapse_prompts;
            }
        }
        if !self.show_turn_usage_footer() {
            self.collapse_turn_usage_state();
        }
        self.cache.clear();
        self.cached_ids.clear();
        self.rebuild_projection();
        if let Some(id) = selected
            && !self.entries.iter().any(|node| node.contains(id))
        {
            self.select_nearest_visible(id);
        }
    }

    pub fn display_preset(&self) -> Option<&str> {
        self.display_preset.as_deref()
    }

    pub(crate) fn restyle(&mut self) {
        self.cache.clear();
        self.cached_ids.clear();
        if let Some(viewer) = &mut self.viewer {
            viewer.invalidate_layout();
        }
    }

    /// 当前生效的 display items（picker 导航预览期间 = 预览值）。
    pub fn display_items(&self) -> &HashMap<String, bool> {
        &self.display_items
    }

    pub fn todo(&self) -> &TodoModel {
        &self.todo
    }

    pub fn todo_mut(&mut self) -> &mut TodoModel {
        &mut self.todo
    }

    /// host timezone offset for timestamp rendering (JS
    /// `getTimezoneOffset()` semantics — minutes BEHIND UTC; UTC+8 → -480).
    /// Carried once on the `chat_start` control payload. Render input only;
    /// the fold stays a pure function of the event sequence.
    pub fn set_tz_offset_minutes(&mut self, minutes: i64) {
        self.tz_offset_minutes = minutes;
        // Cached rows may embed formatted timestamps; re-render.
        self.cache.clear();
        self.cached_ids.clear();
    }

    /// 块元数据复制读取主机时区偏移（与渲染同源）。
    pub fn tz_offset_minutes(&self) -> i64 {
        self.tz_offset_minutes
    }

    /// contextual fork, armed: the
    /// selected node only has to BELONG to a completed turn — it no longer
    /// has to be the `Turn` group header itself. Returns the owning turn's
    /// boundary node (the `Turn` header whose `seq` is the authoritative
    /// inclusive `pply` boundary), or `None` when the focus is not
    /// Timeline, nothing is selected, or the owning turn has not completed.
    /// An un-armed `f` is NOT intercepted — it reflows into the composer as
    /// an ordinary letter (§6.5 规则①).
    ///
    /// Membership: a turn envelope pushes a `Turn` header at start AND at
    /// end (the end header carries the completed reason and the inclusive
    /// boundary seq), so the nodes between two headers belong to the turn
    /// CLOSED by the nearest header at or after them. A selected completed
    /// header arms directly. 回合导航：start 侧组头变为可见可选 —— 它
    /// 属于它自己的回合，闭合头是它的 end 头；选中 start 头时跳过它本身向
    /// 前找闭合头（`turn_closed` 区分两侧）。
    pub(crate) fn armed_fork_turn_node(&self) -> Option<&FullscreenNode> {
        if self.focus != FullscreenFocus::Timeline {
            return None;
        }
        let id = self.selected_id?;
        let index = self.nodes.iter().position(|node| node.id == id)?;
        let closing = self.nodes[index..].iter().find(|node| {
            node.kind == FullscreenNodeKind::Turn && (node.id != id || node.turn_closed)
        })?;
        if self.turn_end(closing.id)?.reason != "completed" {
            return None;
        }
        Some(closing)
    }

    /// if the currently selected node belongs to a completed turn and
    /// the focus is on Timeline, return that turn's boundary seq (the
    /// authoritative boundary for `pply`). Returns `None` otherwise.
    pub fn fork_selected_turn(&self) -> Option<u32> {
        Some(self.turn_end(self.armed_fork_turn_node()?.id)?.boundary)
    }

    /// ④: the armed fork target's turn number for the hint
    /// bar's live landing point (「f 从第 N 回合分支」); `None` = un-armed,
    /// the bar shows no `f` entry at all.
    pub fn fork_selected_turn_number(&self) -> Option<u64> {
        let node = self.armed_fork_turn_node()?;
        Some(self.turn_end(node.id)?.turn)
    }

    pub fn turn_end(&self, closing_node_id: u64) -> Option<&TurnEnd> {
        self.turn_ends.get(&closing_node_id)
    }

    pub(crate) fn minimal_live_snapshot(&self) -> MinimalLiveSnapshot {
        let mut snapshot = MinimalLiveSnapshot::default();
        for node in &self.nodes {
            if node.settled {
                continue;
            }
            match node.kind {
                FullscreenNodeKind::Assistant => snapshot.assistant = Some(node.body.clone()),
                FullscreenNodeKind::Thinking => snapshot.thinking = Some(node.body.clone()),
                FullscreenNodeKind::Tool => {
                    if snapshot.tools.len() >= 8 {
                        snapshot.tools.remove(0);
                    }
                    snapshot.tools.push(MinimalLiveTool {
                        name: node.title.to_string(),
                        call_id: node.call_id.clone().unwrap_or_default(),
                        view: node.view.clone(),
                    });
                }
                _ => {}
            }
        }
        snapshot
    }

    /// Settled, visible history with each block's durable sequence for print tracking.
    pub(crate) fn minimal_replay_blocks(&self) -> Vec<(u32, MinimalReplayBlock)> {
        self.minimal_replay_blocks_inner(true)
    }

    pub(crate) fn minimal_replay_blocks_all(&self) -> Vec<(u32, MinimalReplayBlock)> {
        self.minimal_replay_blocks_inner(false)
    }

    fn minimal_replay_blocks_inner(
        &self,
        respect_visibility: bool,
    ) -> Vec<(u32, MinimalReplayBlock)> {
        let mut out = Vec::new();
        let shell_ids: std::collections::HashMap<_, _> = self
            .shell_nodes
            .iter()
            .map(|(execution, id)| (*id, execution.as_str()))
            .collect();
        for node in &self.nodes {
            if !node.settled || node.shadowed {
                continue;
            }
            if respect_visibility && let Some(rows) = &node.minimal_marker_rows {
                out.extend(
                    rows.iter().map(|(seq, text)| {
                        (*seq, MinimalReplayBlock::Marker { text: text.clone() })
                    }),
                );
                continue;
            }
            let mut push = |block| out.push((node.seq, block));
            if let Some(role) = &node.change
                && node.display_item.is_none()
            {
                if matches!(role, changes::ChangeRow::Summary(_)) {
                    push(MinimalReplayBlock::Marker {
                        text: node.title.to_string(),
                    });
                }
                continue;
            }
            let visible = node.is_visible(&self.display_items);
            let item = node.display_item.as_deref();
            if respect_visibility && !visible && item != Some("unknownFallback") {
                continue;
            }
            if item == Some("deliverables")
                && let Some(role) = &node.change
            {
                if role.parent().is_none()
                    && let Some((label, body)) = self.minimal_delivery(node.seq)
                {
                    push(MinimalReplayBlock::Info {
                        label,
                        body,
                        item: "deliverables".into(),
                        body_visible: true,
                    });
                }
                continue;
            }
            if let Some(item) = item {
                // TS-classified information row. The timeline decides row
                // shape (summary vs Debug body) from its preset; unknown
                // extensions are still emitted so the bounded hidden_unknown
                // retention can release them when `unknownFallback` turns on.
                push(MinimalReplayBlock::Info {
                    label: node.title.to_string(),
                    body: (!node.body.is_empty()).then(|| node.body.clone()),
                    item: item.to_string(),
                    body_visible: false,
                });
                continue;
            }
            if node.kind == FullscreenNodeKind::Tool {
                if !visible {
                    continue;
                }
                // print-once has no group header. Each member keeps its
                // own object/title and identity; never merge by tool name.
                push(MinimalReplayBlock::Tool {
                    name: node.title.to_string(),
                    ok: !node.failed,
                    unfinished: node.unfinished,
                    view: node.view.clone(),
                    reason: node.failure_reason.clone(),
                    promoted_job: node.promoted_job.clone(),
                    // retain the real envelope window from the shared
                    // model so the facet can render it in replay/transcript.
                    started_at: node.tool_started_at,
                    finished_at: node.tool_finished_at,
                    node_id: Some(node.id),
                });
                continue;
            }
            match node.kind {
                FullscreenNodeKind::User => {
                    push(MinimalReplayBlock::User {
                        text: node.body.clone(),
                    });
                }
                FullscreenNodeKind::Message => {
                    // replay and live both present legacy no-hint role
                    // messages as typed context Info with an explicit source
                    // label (reusing the existing Info semantics). The original
                    // body stays inline in Verbose, matching previous legacy
                    // readability; the contextInjection gate is unchanged.
                    push(MinimalReplayBlock::Info {
                        label: node.title.to_string(),
                        body: (!node.body.is_empty()).then(|| node.body.clone()),
                        item: "contextInjection".into(),
                        body_visible: true,
                    });
                }
                FullscreenNodeKind::Meta => {
                    push(MinimalReplayBlock::Marker {
                        text: node.title.to_string(),
                    });
                }
                FullscreenNodeKind::Thinking => {
                    push(MinimalReplayBlock::Thinking {
                        markdown: node.body.clone(),
                    });
                }
                FullscreenNodeKind::Assistant => {
                    push(MinimalReplayBlock::Assistant {
                        content: node.body.clone(),
                    });
                }
                FullscreenNodeKind::Marker if !respect_visibility && node.foldable => {
                    let body = match &node.summary {
                        SummaryDocument::Text(text) => text,
                        _ => &node.body,
                    };
                    push(MinimalReplayBlock::Generic {
                        title: node.title.to_string(),
                        body: Some(body.clone()),
                    });
                }
                FullscreenNodeKind::Marker => {
                    // 「压缩中…」是 in-flight 生命周期行，不是历史（live 路径
                    // 同样不打印 pending 行）；其余标记（压缩完成/失败/中断）
                    // 原样回放。
                    if node.title.as_ref() == tr(k::FS_COMPACTING) {
                        continue;
                    }
                    push(MinimalReplayBlock::Marker {
                        text: node.title.to_string(),
                    });
                }
                FullscreenNodeKind::Turn => {
                    // hidden anchors never print as turn headers.
                    continue;
                }
                FullscreenNodeKind::Step => {
                    // 优先读取 fold 落盘的 step_number，兼容旧标题格式 `Step {n}`。
                    if let Some(number) = node.step_number.or_else(|| {
                        node.title
                            .strip_prefix("Step ")
                            .and_then(|rest| rest.parse::<u64>().ok())
                    }) {
                        push(MinimalReplayBlock::Step { number });
                    }
                }
                FullscreenNodeKind::TurnComplete => {
                    // replay/恢复 must rebuild the SAME completion
                    // summary live showed — elapsed, official turn total and
                    // local end clock all come from the shared durable node
                    // facts (turn/start → turn/end, official `deriveTurnTokenUsage`
                    // aggregate). `/transcript` bypasses display gates (full
                    // detail), hence `!respect_visibility` keeps the summary
                    // even when `turnTiming` is off.
                    let show_timing = !respect_visibility
                        || self
                            .display_items
                            .get("turnTiming")
                            .copied()
                            .unwrap_or(true);
                    let ended = crate::tui::format_clock_local(node.time, self.tz_offset_minutes);
                    let label = crate::tui::turn_completion_label(
                        show_timing,
                        node.completion_elapsed(false).as_deref(),
                        node.turn_usage.as_ref().map(|usage| usage.total_tokens),
                        ended.as_deref(),
                    );
                    push(MinimalReplayBlock::Marker {
                        text: format!("● {label}"),
                    });
                }
                FullscreenNodeKind::Error => {
                    // the node title carries the single outcome glyph; the
                    // body is the detail. Replay composes the same one-line
                    // form Minimal printed live.
                    let missing_image = missing_image(node.error_code.as_deref());
                    let detail = if respect_visibility {
                        node.failure_reason.as_ref().unwrap_or(&node.body)
                    } else {
                        &node.body
                    };
                    let text = if detail.is_empty() || (respect_visibility && missing_image) {
                        node.title.to_string()
                    } else {
                        format!("{} · {}", node.title, detail)
                    };
                    push(MinimalReplayBlock::Error {
                        missing_image,
                        text,
                        // The fold records the official outcome ON the node, so
                        // live Fullscreen and Minimal replay cannot disagree.
                        failed: node.outcome == TurnOutcome::Failed,
                    });
                }
                FullscreenNodeKind::Shell if respect_visibility => {
                    if let Some(id) = shell_ids.get(&node.id).copied() {
                        push(MinimalReplayBlock::Shell {
                            id: id.to_owned(),
                            title: node.title.to_string(),
                            body: (!node.body.is_empty()).then(|| node.body.clone()),
                        });
                    }
                }
                FullscreenNodeKind::Generic | FullscreenNodeKind::Shell => {
                    // 未知事件与 settled 手工 Shell 都折 Generic（
                    // 不静默丢弃；Shell 的呈现降级记录在案）。
                    push(MinimalReplayBlock::Generic {
                        title: node.title.to_string(),
                        body: (!node.body.is_empty()).then(|| node.body.clone()),
                    });
                }
                FullscreenNodeKind::Tool => {
                    // Handled by the Tool branch above; unreachable here.
                }
                FullscreenNodeKind::JobOutput => {
                    // 后台输出通知是 process-live 只读档（非 durable 历
                    // 史）。Minimal 侧没有可展开面，且节点 seq 是控制哨兵
                    // （永远大于任何 durable 水位线）——回放必然重复打印，
                    // 因此整类跳过（记录在案的诚实降级：Minimal 的后台任务
                    // 可见性由 Tasks 摘要行承担）。
                    continue;
                }
            }
        }
        out
    }

    /// 已知回合的行表（/jump picker 数据面）：`(回合号, 用户消息摘要行,
    /// 结束态)`。摘要取该回合组头之后、下一组头之前的第一条 User 节点首行
    /// （无用户消息回退「回合 N」）；Session Log 仍是权威，这里只
    /// 是同一日志的只读投影。
    pub fn jump_turn_rows(&self) -> Vec<(u64, String, TurnOutcome)> {
        self.turn_starts
            .iter()
            .enumerate()
            .map(|(idx, anchor)| {
                let bound = self.turn_starts.get(idx + 1).map(|a| a.node_id);
                let label = self
                    .nodes
                    .iter()
                    .filter(|node| node.id > anchor.node_id && bound.is_none_or(|b| node.id < b))
                    .find(|node| node.kind == FullscreenNodeKind::User)
                    .map(|node| {
                        let first = node.body.lines().next().unwrap_or("").trim();
                        let mut text: String = first.chars().take(32).collect();
                        if first.chars().count() > 32 {
                            text.push('…');
                        }
                        text
                    })
                    .filter(|text| !text.is_empty())
                    .unwrap_or_else(|| tw!(k::FS_TURN_N, "n" => anchor.number));
                (
                    anchor.number,
                    label,
                    self.turn_outcomes
                        .get(&anchor.number)
                        .copied()
                        .unwrap_or(TurnOutcome::Neutral),
                )
            })
            .collect()
    }

    /// 把选择/视口跳到锚表第 `anchor_idx` 回合：落点 = 该回合组头
    /// （turnBoundary 可见时）或该回合第一个可见可选节点（组头被 /display
    /// 关掉时的降级落点）。`follow=false` + 锚定落点行 —— 与 Grok 轮跳同款
    /// 阅读语义：目标回合组头贴视口顶部，跳转即离开跟随。
    pub(crate) fn jump_to_anchor_index(&mut self, anchor_idx: usize) -> bool {
        let Some(anchor) = self.turn_starts.get(anchor_idx) else {
            return false;
        };
        let node_id = anchor.node_id;
        let projected = self.projected();
        let Some(entry) = projected
            .iter()
            .find(|entry| entry.first_id() >= node_id && entry.kind.selectable())
        else {
            return false;
        };
        let row_offset = usize::from(entry.gap_before);
        let target = entry.primary_id();
        self.selected_id = Some(target);
        self.focus = FullscreenFocus::Timeline;
        self.follow = false;
        self.anchor = Some(StableAnchor {
            node_id: target,
            row_offset,
            viewport_offset: 0,
        });
        true
    }

    /// ⇧H/⇧L 轮跳：`delta < 0` = 上一回合组头，`delta > 0` = 下一回合组头。
    /// 当前回合 = 选择节点（缺省取视口首行）所属回合；边界钳制不环绕。
    pub fn jump_turn(&mut self, delta: isize) {
        if self.turn_starts.is_empty() {
            return;
        }
        let current = self
            .selected_id
            .or_else(|| self.last_row_ids.iter().flatten().next().copied());
        // 锚表按 node_id 有序：partition_point 给出「≤ current 的锚数」，
        // 减一即当前所属回合（current 恰为组头时仍落在该组头自身）。
        let cur_idx = current
            .map(|id| {
                self.turn_starts
                    .partition_point(|a| a.node_id <= id)
                    .saturating_sub(1)
            })
            .unwrap_or(0);
        let last = self.turn_starts.len() as isize - 1;
        let target = (cur_idx as isize + delta).clamp(0, last) as usize;
        self.jump_to_anchor_index(target);
    }

    /// `/jump <N>` 确认：跳到回合号 `number` 的组头。找不到该号（超界/未
    /// 开始）返回 false，调用方维持 picker/无动作。
    pub fn jump_to_turn_number(&mut self, number: u64) -> bool {
        match self.turn_starts.iter().position(|a| a.number == number) {
            Some(idx) => self.jump_to_anchor_index(idx),
            None => false,
        }
    }

    pub(crate) fn stop_approval_activity(&mut self, id: u64) {
        if let Some(track) = self
            .node_mut(id)
            .and_then(|node| node.execution.as_deref_mut())
        {
            track.approval_stopped = true;
        }
    }

    /// 审批参数预览配对——按 callId 找同 callId 的
    /// 工具调用节点，折出「将执行的命令/参数」预览（view.title=命令行、
    /// description=摘要；官方 presenter 前台已供这些字段， 消费
    /// 面配对在 Rust 侧最内聚：fullscreen 节点本就存 call_id+view，无需 TS
    /// 增发载荷，replay/resume 的持久日志同样可配对）。 同一配对
    /// 顺带取出节点的完整原始参数（`raw_arguments`，verbatim JSON），供
    /// 审批卡 Ctrl+F 展开。身份纪律：只有唯一一个
    /// 同 callId 的工具节点才算配对；空 callId、缺 callId 或重复 callId
    /// 一律返回 None——审批卡诚实降级为无预览、无展开入口，绝不把另一个
    /// 调用的参数展示给当前审批。
    pub(crate) fn approval_call_detail(
        &self,
        call_id: &str,
        tool: &str,
    ) -> Option<ApprovalCallDetail> {
        if call_id.trim().is_empty() {
            return None;
        }
        let mut matches = self.nodes.iter().filter(|node| {
            node.kind == FullscreenNodeKind::Tool && node.call_id.as_deref() == Some(call_id)
        });
        let node = matches.next()?;
        if matches.next().is_some()
            || node.settled
            || node.shadowed
            || node.settled_tool_name.as_deref() != Some(tool)
        {
            return None;
        }
        if tool == "apply_patch"
            && let Some(plan) = node
                .view
                .as_ref()
                .and_then(|v| v.get("patchPlan"))
                .and_then(|v| v.as_array())
        {
            let mut preview = vec![tw!(k::PATCH_PLAN, "n" => plan.len())];
            let mut deletes = 0;
            let mut totals = (0u64, 0u64);
            let mut targets = Vec::new();
            let mut unknown_removals = false;
            for operation in plan {
                let path = operation["path"].as_str()?;
                let kind = match operation["kind"].as_str()? {
                    "add" => k::PATCH_ADD,
                    "delete" => {
                        deletes += 1;
                        k::PATCH_DELETE
                    }
                    "update" => k::PATCH_UPDATE,
                    "move" => k::PATCH_MOVE,
                    _ => return None,
                };
                if targets.len() < 4 {
                    let name = path
                        .rsplit_once('/')
                        .map_or_else(|| path.to_owned(), |(_, file)| format!("…{file}"));
                    targets.push(format!("{}{name}", tr(kind).chars().next()?));
                }
                let mut row = format!("{}  {path}", tr(kind));
                if let Some(destination) = operation["destination"].as_str() {
                    row.push_str(&format!(" → {destination}"));
                }
                if let (Some(added), Some(removed)) =
                    (operation["added"].as_u64(), operation["removed"].as_u64())
                {
                    totals.0 = totals.0.saturating_add(added);
                    totals.1 = totals.1.saturating_add(removed);
                    row.push_str(&format!("  +{added} -{removed}"));
                } else {
                    unknown_removals = true;
                }
                preview.push(row);
            }
            if deletes > 0 {
                preview[0].push_str(&format!(
                    " · {}",
                    tw!(k::PATCH_DELETE_ALERT, "n" => deletes)
                ));
            }
            if totals != (0, 0) {
                preview[0].push_str(&format!("  +{} -{}", totals.0, totals.1));
            }
            if unknown_removals {
                preview[0].push_str(" -?");
            }
            preview.push(tr(k::PATCH_CHECK).into());
            let mut args: serde_json::Value =
                serde_json::from_str(node.raw_arguments.as_deref()?).ok()?;
            let object = args.as_object_mut()?;
            let mut raw = object.remove("input")?.as_str()?.to_string();
            if !object.is_empty() {
                raw.push('\n');
                raw.push_str(&serde_json::to_string_pretty(object).ok()?);
            }
            return Some(ApprovalCallDetail {
                node_id: node.id,
                preview,
                patch_targets: targets,
                arguments: Some(raw),
            });
        }
        let command = node
            .raw_arguments
            .as_deref()
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok())
            .and_then(|args| args["command"].as_str().map(str::to_owned))
            .filter(|value| !value.trim().is_empty());
        let mut preview = vec![command.unwrap_or_else(|| node.title.to_string())];
        if let Some(description) = node
            .view
            .as_ref()
            .and_then(|view| view.get("description"))
            .and_then(|value| value.as_str())
            .filter(|description| !description.trim().is_empty())
        {
            preview.push(description.to_string());
        }
        Some(ApprovalCallDetail {
            node_id: node.id,
            preview,
            patch_targets: Vec::new(),
            arguments: node
                .raw_arguments
                .as_deref()
                .filter(|arguments| !arguments.trim().is_empty())
                .map(str::to_string),
        })
    }
}
