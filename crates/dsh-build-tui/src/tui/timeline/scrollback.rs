//! Minimal pending rows, replay, and committed scrollback.

use super::*;

/// The presenter description retained on a view, trimmed. Absent or blank
/// means no retained description (never a fabricated row).

fn retained_description(view: &serde_json::Value) -> Option<&str> {
    view.get("description")
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|description| !description.is_empty())
}

/// Append one full-detail row wrapped to the card width at the shared
/// two-column subordinate indent. The localized label and the description
/// value use the same path; hard paragraph breaks stay owned by the caller.
fn push_detail_line(lines: &mut Vec<Line<'static>>, line: Line<'static>, width: usize) {
    for mut row in wrap_line(&line, width.saturating_sub(2).max(1)) {
        let mut spans = vec![Span::raw("  ")];
        spans.append(&mut row.spans);
        lines.push(Line::from(spans));
    }
}

impl TimelineModel {
    pub fn visibility(&self) -> &VisibilityConfig {
        &self.visibility
    }

    /// Replace the visibility policy (wires the config from TS; the default
    /// is the settled policy).
    pub fn set_visibility(&mut self, config: VisibilityConfig) {
        self.visibility = config;
        if self.screen_mode == ScreenMode::Minimal && self.visibility.debug {
            self.release_hidden_unknown();
        }
        self.dirty = true;
    }

    /// Release retained unknown-event rows when their `unknownFallback` item
    /// turns on. Retention is bounded: the oldest overflow folds into one
    /// summary marker (nothing silently dropped).
    pub(super) fn release_hidden_unknown(&mut self) {
        if self.hidden_unknown.is_empty() && self.hidden_unknown_folded == 0 {
            return;
        }
        // Positions captured at retention time are indices in the CURRENT
        // pending vector. Insert each retained row before the pending row that
        // followed it. Insertions shift later coordinates; once an entry's
        // original position has crossed the committed frontier, that entry and
        // every later one can only append (never reinsert into native history).
        let mut inserted_at: Vec<usize> = Vec::new();
        if self.hidden_unknown_folded > 0 {
            // A folded summary is only printable while at least one retained
            // row is still uncommitted. If every retained slot already crossed
            // the frontier, the old bytes are not appended either.
            if let Some(at) = self
                .hidden_unknown
                .iter()
                .filter_map(|entry| entry.pos)
                .min()
                .map(|at| at.min(self.pending.len()))
            {
                let marker = PendingCommit::Generic {
                    title: tr(k::HIDDEN_EVENTS).into(),
                    body: Some(tw!(k::HIDDEN_EVENTS_FOLDED, "n" => self.hidden_unknown_folded)),
                    item: Some("unknownFallback".into()),
                };
                self.insert_pending_at(
                    at,
                    PendingRow {
                        commit: marker,
                        key: None,
                    },
                );
                inserted_at.push(at);
            }
            self.hidden_unknown_folded = 0;
        }
        let retained = std::mem::take(&mut self.hidden_unknown);
        for entry in retained {
            let row = entry.row;
            let Some(pos) = entry.pos else {
                // Root: a row whose original slot was already committed is
                // NOT appended later: that would reorder old history into the
                // B tail. Its data/raw stays in the shared Fullscreen model and
                // remains reachable through Debug/Viewer; Minimal never补印.
                continue;
            };
            let mut at = pos;
            for prior in &inserted_at {
                if at >= *prior {
                    at += 1;
                }
            }
            let at = at.min(self.pending.len());
            self.insert_pending_at(at, row);
            inserted_at.push(at);
        }
    }

    fn insert_pending_at(&mut self, at: usize, row: PendingRow) {
        if let Some(barrier) = &mut self.frontier_barrier
            && at < *barrier
        {
            *barrier += 1;
        }
        self.pending.insert(at, row);
    }

    fn pending_row(&mut self, commit: PendingCommit) -> PendingRow {
        let key = if let PendingCommit::Brand { .. } = &commit {
            Some(PrintKey::Brand)
        } else if let Some((seq, marker)) = &mut self.minimal_emission {
            let (seq, part) = match &commit {
                PendingCommit::User(_) => (*seq, PrintPart::User),
                PendingCommit::Thinking { .. } => (*seq, PrintPart::Thinking),
                PendingCommit::Assistant { .. } => (*seq, PrintPart::Assistant),
                PendingCommit::Tool { node_id, .. } => (
                    node_id
                        .and_then(|id| self.presentation.node_by_id(id))
                        .map_or(*seq, |node| node.seq),
                    PrintPart::Tool,
                ),
                PendingCommit::Step(_) => (*seq, PrintPart::Step),
                PendingCommit::Generic { .. } | PendingCommit::Info { .. } => {
                    (*seq, PrintPart::Info)
                }
                PendingCommit::Error { .. } => (*seq, PrintPart::Error),
                PendingCommit::Marker(_) => {
                    let part = PrintPart::Marker(*marker);
                    *marker += 1;
                    (*seq, part)
                }
                PendingCommit::Shell { execution_id, .. } => {
                    return PendingRow {
                        key: Some(PrintKey::Shell(execution_id.clone())),
                        commit,
                    };
                }
                PendingCommit::ExpandedTool { .. } | PendingCommit::Brand { .. } => {
                    return PendingRow { key: None, commit };
                }
            };
            Some(PrintKey::Event(seq, part))
        } else {
            None
        };
        PendingRow { key, commit }
    }

    fn was_printed(&self, key: Option<&PrintKey>) -> bool {
        self.minimal_printed
            .get(&self.session_id)
            .is_some_and(|printed| key.is_some_and(|key| printed.contains(key)))
    }

    pub(super) fn queue_commit(&mut self, commit: PendingCommit) {
        let row = self.pending_row(commit);
        if !self.was_printed(row.key.as_ref()) {
            self.pending.push(row);
        }
    }

    /// Keep an unknown extension's pending position while its display item is off.
    pub(super) fn retain_hidden_unknown(&mut self, commit: PendingCommit) {
        let row = self.pending_row(commit);
        if !self.was_printed(row.key.as_ref()) {
            self.retain_hidden_unknown_at(row, Some(self.pending.len()));
        }
    }

    fn retain_hidden_unknown_at(&mut self, row: PendingRow, pos: Option<usize>) {
        if self.hidden_unknown.len() >= MAX_HIDDEN_UNKNOWN {
            self.hidden_unknown.remove(0);
            self.hidden_unknown_folded += 1;
        }
        self.hidden_unknown.push(HiddenUnknown { row, pos });
    }

    /// A committed-frontier advance removes the pending prefix. A retained row
    /// whose slot was inside that prefix has crossed the frontier: it can only
    /// be appended prospectively, never reinserted/reprinted.
    fn shift_hidden_after_ack(&mut self, ack_len: usize) {
        for entry in &mut self.hidden_unknown {
            if let Some(pos) = entry.pos {
                entry.pos = if pos < ack_len {
                    None
                } else {
                    Some(pos - ack_len)
                };
            }
        }
    }

    /// Keep retained coordinates aligned when a pending row is removed by the
    /// config re-screen (no byte was committed; later coordinates shrink).
    fn shift_hidden_after_removal(&mut self, removed_index: usize, kept_len: usize) {
        for entry in &mut self.hidden_unknown {
            if let Some(pos) = entry.pos {
                if pos > removed_index {
                    entry.pos = Some(pos - 1);
                } else if pos == removed_index {
                    entry.pos = Some(kept_len);
                }
            }
        }
    }

    /// re-screen ALL not-yet-committed rows against the CURRENT
    /// `/display` items. Display config only affects live/future and still
    /// pending content; committed bytes/cursors are never touched here.
    ///
    /// A row whose configurable item turned off is dropped (prospective
    /// semantics — hidden content occupies zero bytes). Unknown extensions are
    /// the one exception: they move into bounded retention with their pending
    /// position so turning `unknownFallback` on can still release them in the
    /// real event order. `frontier_barrier` is an index into `pending`, so
    /// removals before it shift it down.
    pub(super) fn rescreen_pending(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        let barrier = self.frontier_barrier;
        let mut removed_before_barrier = 0usize;
        let mut kept = Vec::with_capacity(self.pending.len());
        for (index, row) in std::mem::take(&mut self.pending).into_iter().enumerate() {
            let item = row.commit.display_item();
            if item.is_some_and(|item| !self.minimal_item_on(item)) {
                // An interrupted primary Tool row dropped before printing
                // owns no Minimal history after all; release its identity so a
                // later first print (if any) is not suppressed.
                if let PendingCommit::Tool {
                    node_id: Some(id),
                    unfinished: true,
                    ..
                } = &row.commit
                {
                    self.minimal_unfinished_card_ids.remove(id);
                }
                if barrier.is_none_or(|barrier| index < barrier) {
                    removed_before_barrier += 1;
                }
                let retained = if item == Some("unknownFallback") {
                    Some(row)
                } else {
                    None
                };
                let kept_len = kept.len();
                self.shift_hidden_after_removal(index, kept_len);
                if let Some(commit) = retained {
                    self.retain_hidden_unknown_at(commit, Some(kept_len));
                }
            } else {
                kept.push(row);
            }
        }
        self.pending = kept;
        if let Some(barrier) = barrier {
            self.frontier_barrier = Some(barrier.saturating_sub(removed_before_barrier));
        }
    }

    /// Minimal's item gate. The `display_items` map is authoritative when
    /// present (new config-before-replay path); the legacy `VisibilityConfig`
    /// is the compatibility fallback for tests/old configs, never a second
    /// preset table.
    pub(super) fn minimal_item_on(&self, item: &str) -> bool {
        if let Some(value) = self.display_items.get(item) {
            return *value;
        }
        match item {
            "user" | "assistant" | "compaction" => true,
            "thinking" => self.visibility.thinking,
            "tools" => self.visibility.tool,
            "stepBoundary" => self.visibility.step,
            // Legacy/no-display-map config: system/developer role rows were
            // readable in Minimal before. The resolved Default map carries
            // contextInjection=false and is authoritative; this fallback only
            // serves old fixtures/old config snapshots.
            "contextInjection" => true,
            // Legacy/no-display-map config: the completion marker and its
            // elapsed were always on in Minimal before. A resolved map is
            // still authoritative (an explicit off hides them in both modes).
            "turnBoundary" | "turnTiming" => true,
            "unknownFallback" => self.visibility.debug,
            _ => false,
        }
    }

    /// Replay eligible rows, including any that were still unprinted when Minimal closed.
    pub(super) fn replay_settled_history(&mut self) {
        let queued: std::collections::HashSet<_> = self
            .pending
            .iter()
            .filter_map(|row| row.key.clone())
            .collect();
        let pending_from = self.pending.len();
        let mut markers = std::collections::HashMap::<u32, usize>::new();
        for (seq, block) in self.presentation.minimal_replay_blocks() {
            let marker = if matches!(&block, MinimalReplayBlock::Marker { .. }) {
                let count = markers.entry(seq).or_default();
                let ordinal = *count;
                *count += 1;
                ordinal
            } else {
                0
            };
            self.minimal_emission = Some((seq, marker));
            match block {
                MinimalReplayBlock::User { text } => {
                    self.queue_commit(PendingCommit::User(text));
                }
                MinimalReplayBlock::Thinking { markdown } => {
                    if self.minimal_item_on("thinking") {
                        self.queue_commit(PendingCommit::Thinking {
                            lines: render_full_markdown(&markdown, theme()),
                            collapsed: self.thinking_default == ThinkingDefault::Collapsed,
                        });
                    }
                }
                MinimalReplayBlock::Assistant { content } => {
                    self.queue_commit(PendingCommit::Assistant { content });
                }
                MinimalReplayBlock::Tool {
                    name,
                    ok,
                    unfinished,
                    view,
                    reason,
                    promoted_job,
                    started_at,
                    finished_at,
                    node_id,
                } => {
                    if self.minimal_item_on("tools") {
                        // Only an interrupted primary card needs the print-once
                        // identity (a later result can join it). A normal
                        // replayed tool is not registered. Replaying an
                        // already-printed interrupted node must not duplicate it.
                        if unfinished {
                            if let Some(id) = node_id {
                                if self.minimal_unfinished_card_ids.contains(&id) {
                                    continue;
                                }
                                self.minimal_unfinished_card_ids.insert(id);
                            }
                        }
                        self.queue_commit(PendingCommit::Tool {
                            name,
                            ok,
                            unfinished,
                            view,
                            reason,
                            promoted_job,
                            // the shared node id lets the commit resolve
                            // the same retained facts the live path sees.
                            node_id,
                            started_at,
                            finished_at,
                        });
                    }
                }
                MinimalReplayBlock::Marker { text } => {
                    self.queue_commit(PendingCommit::Marker(text));
                }
                MinimalReplayBlock::Step { number } => {
                    if self.minimal_item_on("stepBoundary") {
                        self.queue_commit(PendingCommit::Step(number));
                    }
                }
                MinimalReplayBlock::Shell { id, title, body } => {
                    let key = PrintKey::Shell(id);
                    if !self.was_printed(Some(&key)) {
                        self.pending.push(PendingRow {
                            key: Some(key),
                            commit: PendingCommit::Generic {
                                title,
                                body,
                                item: Some("unknownFallback".into()),
                            },
                        });
                    }
                }
                MinimalReplayBlock::Generic { title, body } => {
                    let node = PendingCommit::Generic {
                        title,
                        body,
                        item: Some("unknownFallback".into()),
                    };
                    if self.minimal_item_on("unknownFallback") {
                        self.queue_commit(node);
                    } else {
                        self.retain_hidden_unknown(node);
                    }
                }
                MinimalReplayBlock::Info {
                    label,
                    body,
                    item,
                    body_visible,
                } => {
                    let node = PendingCommit::Info {
                        label,
                        body,
                        item: item.clone(),
                        body_visible,
                    };
                    if item == "unknownFallback" && !self.minimal_item_on(&item) {
                        // Unknown extensions stay bounded-retained with their
                        // pending position and are released only when their own
                        // item turns on (not by blanket debug visibility).
                        self.retain_hidden_unknown(node);
                    } else {
                        // Keep the item id: the row is re-evaluated at the
                        // commit frontier, so a config change while pending
                        // cannot make it leak (typed Info commit).
                        self.queue_commit(node);
                    }
                }
                MinimalReplayBlock::Error {
                    text,
                    failed,
                    missing_image,
                } => {
                    self.queue_commit(PendingCommit::Error {
                        text,
                        failed,
                        missing_image,
                    });
                }
            }
        }
        self.minimal_emission = None;
        let mut index = 0;
        self.pending.retain(|row| {
            let keep =
                index < pending_from || row.key.as_ref().is_none_or(|key| !queued.contains(key));
            index += 1;
            keep
        });
    }

    pub(super) fn block_frontier(&mut self) {
        let barrier = self.frontier_barrier.unwrap_or(self.pending.len());
        self.frontier_barrier = Some(barrier.min(self.pending.len()));
    }

    pub(crate) fn release_frontier_if_unblocked(&mut self) {
        if self.running_tool_count() == 0 && self.approvals.is_empty() && self.questions.is_empty()
        {
            self.frontier_barrier = None;
        }
    }

    fn visible_commit_len(&self) -> usize {
        if self.resume_target.is_some() {
            return 0;
        }
        self.frontier_barrier
            .unwrap_or(self.pending.len())
            .min(self.pending.len())
    }

    /// 空会话品牌 hero 数据（`chat_start` + 空会话置位）。
    pub(crate) fn finish_brand_replay(&mut self) {
        if self
            .brand_replay_through
            .is_some_and(|through| self.applied_seq().is_some_and(|seq| seq >= through))
        {
            self.brand_replay_through = None;
            self.show_empty_brand();
        }
    }

    pub(super) fn show_empty_brand(&mut self) {
        if self.presentation.nodes().is_empty() {
            self.brand_cwd = self.session_cwd.clone();
            if self.screen_mode == ScreenMode::Minimal {
                self.queue_commit(PendingCommit::Brand {
                    cwd: self.session_cwd.clone(),
                });
            }
        }
    }

    /// Build the pending commits at `width` WITHOUT draining (print-once,
    /// write-failure retry contract: the cursor advances only on `ack_commits`).
    pub fn peek_commits(&self, width: usize) -> Vec<CommittedBlock> {
        self.pending_render_width.set(width);
        let mut out = Vec::new();
        let visible_len = self.visible_commit_len();
        for PendingRow { commit, .. } in self.pending.iter().take(visible_len) {
            // defense: the CURRENT config decides at real print time even
            // if no config event re-screened this prefix. A hidden row yields a
            // zero-line block (acked in the same pass, no bytes/placeholder).
            if commit
                .display_item()
                .is_some_and(|item| !self.minimal_item_on(item))
            {
                out.push(CommittedBlock {
                    kind: CommittedKind::Generic,
                    lines: Vec::new(),
                });
                continue;
            }
            match commit {
                PendingCommit::User(text) => {
                    // Minimal user bubble — `❯ ` prefix, BOLD, no band
                    // (Grok terminal-native user.rs:218-224), wrapped by one
                    // blank vpad row above and below (this whitespace is also
                    // the inter-turn boundary).
                    let mut lines = vec![vpad_line()];
                    lines.extend(render_user_bubble_rows(&text.clone(), width.max(1), 0));
                    lines.push(vpad_line());
                    out.push(CommittedBlock {
                        kind: CommittedKind::User,
                        lines,
                    });
                }
                PendingCommit::Assistant { content } => {
                    let mut lines = Vec::new();
                    let rendered = render_full_markdown(content, theme());
                    for line in rendered {
                        lines.extend(wrap_line(&line, width));
                    }
                    if lines.is_empty() {
                        lines.push(Line::from(""));
                    }
                    out.push(CommittedBlock {
                        kind: CommittedKind::Assistant,
                        lines,
                    });
                }
                PendingCommit::Thinking {
                    lines: thinking,
                    collapsed,
                } => {
                    out.push(CommittedBlock {
                        kind: CommittedKind::Thinking,
                        lines: render_thinking_commit(thinking, width, *collapsed),
                    });
                }
                PendingCommit::Tool {
                    name,
                    ok,
                    unfinished,
                    view,
                    reason,
                    promoted_job,
                    node_id,
                    started_at,
                    finished_at,
                } => {
                    // one compact card per settled call. Minimal has no
                    // group header, so name-based merging can only lose the
                    // individual object/identity; `/expand` remains the real
                    // full-text entry for a truncated card.
                    let node = node_id.and_then(|id| self.presentation.node_by_id(id));
                    // An interrupted boundary card is a snapshot of the typed
                    // unfinished fact. A late result may join the shared node
                    // before this queued card prints, but it must not
                    // retroactively turn the card into a failed/completed
                    // result, invent an end time/duration, or leak the result
                    // body. Normal result cards keep resolving the live node.
                    let interrupted = *unfinished || node.is_some_and(|node| node.unfinished);
                    let body = if interrupted {
                        String::new()
                    } else {
                        node.map(|node| node.body.clone()).unwrap_or_default()
                    };
                    let presenter = view
                        .as_ref()
                        .and_then(|view| view.get("title"))
                        .and_then(|value| value.as_str())
                        .unwrap_or(name)
                        .to_string();
                    let facts = ToolFacts {
                        view: view.as_ref(),
                        fallback_name: name,
                        presenter_title: &presenter,
                        body: &body,
                        settled: true,
                        failed: !*ok,
                        // live commits resolve the typed facts from the
                        // node; replay commits carry them on the block. An
                        // interrupted boundary card keeps its typed snapshot.
                        unfinished: interrupted,
                        reason: reason.as_deref(),
                        promoted_job: promoted_job.as_deref(),
                        execution_rows: &node
                            .map(|node| node.plain_execution_rows())
                            .unwrap_or_default(),
                        raw_arguments: node.and_then(|node| node.raw_arguments()),
                        result_meta: node.and_then(|node| node.result_meta.as_ref()),
                        raw_result: node.and_then(|node| node.raw_result.as_ref()),
                        result_is_error: node
                            .and_then(|node| node.result_is_error)
                            .or_else(|| (!*ok).then_some(true)),
                        working_dir: node.and_then(|node| node.working_dir.as_deref()),
                        error_name: node.and_then(|node| node.error_name.as_deref()),
                        error_code: node.and_then(|node| node.error_code.as_deref()),
                        started_at: node.and_then(|node| node.tool_started_at).or(*started_at),
                        finished_at: if interrupted {
                            *finished_at
                        } else {
                            node.and_then(|node| node.tool_finished_at).or(*finished_at)
                        },
                        show_timing: self.minimal_item_on("toolTiming"),
                    };
                    let mut lines = tool_card(
                        &facts,
                        width,
                        default_tool_display(),
                        ToolTarget::Minimal,
                        None,
                    )
                    .into_lines();
                    if lines.is_empty() {
                        lines.push(Line::from(""));
                    }
                    out.push(CommittedBlock {
                        kind: CommittedKind::Tool,
                        lines,
                    });
                }
                PendingCommit::ExpandedTool {
                    name,
                    view,
                    reason,
                    promoted_job,
                    rows,
                    sections,
                    snapshot_only,
                    started_at,
                    finished_at,
                    failed,
                    unfinished,
                    error_name,
                    error_code,
                } => {
                    let presenter = view
                        .get("title")
                        .and_then(|value| value.as_str())
                        .unwrap_or(name)
                        .to_string();
                    let facts = ToolFacts {
                        view: Some(view),
                        fallback_name: name,
                        presenter_title: &presenter,
                        body: "",
                        settled: true,
                        // Typed node state, not a `reason`-text guess.
                        failed: *failed,
                        unfinished: *unfinished,
                        reason: reason.as_deref(),
                        promoted_job: promoted_job.as_deref(),
                        execution_rows: rows,
                        raw_arguments: None,
                        result_meta: None,
                        raw_result: None,
                        result_is_error: (*failed).then_some(true),
                        working_dir: None,
                        error_name: error_name.as_deref(),
                        error_code: error_code.as_deref(),
                        started_at: *started_at,
                        finished_at: *finished_at,
                        // The facet is the same existing display item; the
                        // full-text reprint must not hide an enabled duration.
                        show_timing: self.minimal_item_on("toolTiming"),
                    };
                    let mut lines = tool_card(
                        &facts,
                        width,
                        ToolDisplay::Expanded,
                        ToolTarget::Minimal,
                        None,
                    )
                    .into_lines();
                    // follow-up (Minimal only): `/expand` is this
                    // surface's explicit full-detail reprint — Minimal has no
                    // Block Viewer. The compact inline card intentionally
                    // omits the presenter description, so restore that
                    // retained fact here, AFTER the complete result preview
                    // (the inline title->preview adjacency is untouched) and
                    // before the separately labeled observer sources. The
                    // full text is kept: one localized label plus the
                    // description, both wrapped with the shared
                    // grapheme/display-width wrapper (hard newlines stay hard
                    // breaks, CJK never splits, narrow labels wrap too). Each
                    // paragraph goes through the same `single_line` normalizer
                    // the Viewer detail uses — it strips control/bidi bytes
                    // and collapses whitespace, never truncates. An absent or
                    // blank description adds no row.
                    if let Some(description) = retained_description(view) {
                        push_detail_line(
                            &mut lines,
                            Line::from(Span::styled(
                                tr(k::TOOL_DETAIL_DESCRIPTION),
                                crate::render::tool::aux_style(),
                            )),
                            width,
                        );
                        for paragraph in description.lines() {
                            let paragraph = paragraph.trim();
                            if paragraph.is_empty() {
                                lines.push(Line::from(""));
                                continue;
                            }
                            push_detail_line(
                                &mut lines,
                                Line::from(Span::styled(
                                    crate::render::tool::single_line(paragraph),
                                    crate::render::tool::body_style(),
                                )),
                                width,
                            );
                        }
                    }
                    // the explicit user-requested `/expand` append carries
                    // the retained observer sources too. Header/banners are
                    // chrome rows; raw text stays verbatim.
                    for section in sections {
                        lines.push(Line::from(""));
                        lines.extend(wrap_line(
                            &Line::from(Span::styled(
                                section.header.clone(),
                                Style::default()
                                    .fg(crate::theme::palette().accent_info)
                                    .add_modifier(Modifier::DIM),
                            )),
                            width.max(1),
                        ));
                        for banner in &section.banners {
                            lines.extend(wrap_line(
                                &Line::from(Span::styled(banner.clone(), crate::theme::muted())),
                                width.max(1),
                            ));
                        }
                        for row in &section.lines {
                            lines.extend(wrap_line(
                                &Line::from(Span::raw(format!("  {}", row.display))),
                                width.max(1),
                            ));
                        }
                    }
                    if *snapshot_only {
                        lines.push(Line::from(Span::styled(
                            tr(k::EXPAND_SNAPSHOT_ONLY),
                            crate::theme::muted(),
                        )));
                    }
                    if lines.is_empty() {
                        lines.push(Line::from(""));
                    }
                    out.push(CommittedBlock {
                        kind: CommittedKind::Tool,
                        lines,
                    });
                }
                PendingCommit::Marker(text) => {
                    out.push(CommittedBlock {
                        kind: CommittedKind::Marker,
                        lines: vec![Line::from(Span::styled(
                            text.clone(),
                            crate::theme::muted(),
                        ))],
                    });
                }
                PendingCommit::Step(step) => {
                    out.push(CommittedBlock {
                        kind: CommittedKind::Step,
                        lines: vec![Line::from(Span::styled(
                            format!("Step {step}"),
                            crate::theme::muted(),
                        ))],
                    });
                }
                PendingCommit::Generic { title, body, .. } => {
                    let mut lines = vec![Line::from(Span::styled(
                        format!("◆ {title}"),
                        Style::default().fg(crate::theme::palette().accent_assistant),
                    ))];
                    if let Some(body) = body {
                        for line in wrap_line(&Line::from(body.clone()), width) {
                            lines.push(Line::from(
                                line.spans
                                    .iter()
                                    .map(|s| Span::styled(s.content.clone(), crate::theme::muted()))
                                    .collect::<Vec<_>>(),
                            ));
                        }
                    }
                    out.push(CommittedBlock {
                        kind: CommittedKind::Generic,
                        lines,
                    });
                }
                PendingCommit::Info {
                    label,
                    body,
                    item,
                    body_visible,
                } => {
                    // commit-frontier re-evaluation: the CURRENT config
                    // decides. A row whose item is off yields a zero-line
                    // block (acked in the same pass, printing no bytes and no
                    // blank placeholder); committed bytes are never re-read.
                    let visible = self.minimal_item_on(item);
                    let show_body = *body_visible
                        || item == "unknownFallback"
                        || self.display_preset.as_deref() == Some("debug");
                    let mut lines = Vec::new();
                    if visible {
                        let title = Line::from(Span::styled(
                            format!("◆ {label}"),
                            Style::default().fg(crate::theme::palette().accent_assistant),
                        ));
                        if item == "deliverables" {
                            lines.extend(wrap_line(&title, width));
                        } else {
                            lines.push(title);
                        }
                        if show_body && let Some(body) = body {
                            let body = if item == "deliverables" {
                                Line::from(Span::raw(body.clone()))
                            } else {
                                Line::from(body.clone())
                            };
                            for line in wrap_line(&body, width) {
                                lines.push(Line::from(
                                    line.spans
                                        .iter()
                                        .map(|span| {
                                            Span::styled(
                                                span.content.clone(),
                                                crate::theme::muted(),
                                            )
                                        })
                                        .collect::<Vec<_>>(),
                                ));
                            }
                        }
                    }
                    out.push(CommittedBlock {
                        kind: CommittedKind::Generic,
                        lines,
                    });
                }
                PendingCommit::Error {
                    text,
                    failed,
                    missing_image,
                } => {
                    // The failure_block text already carries the official
                    // outcome glyph (✗ failed / ⊘ cancelled / ‖ blocked), so
                    // Minimal must not prefix a second one. Failures (error /
                    // max-tokens) use the error accent; other endpoints keep
                    // the existing warning tone.
                    let style = if *failed {
                        Style::default().fg(crate::theme::palette().accent_error)
                    } else {
                        Style::default().fg(crate::theme::palette().warning)
                    };
                    // the card is soft-wrapped at the COMMIT width before
                    // it enters native scrollback. A long provider message used
                    // to be one over-wide Line that `insert_before` hard-clipped
                    // at the current column count — permanently losing the tail
                    // (widening or a mode switch replayed the same cut). Wrapped
                    // content survives replay, resize and mode switches.
                    let mut rows = crate::tui::widgets::wrap_line(
                        &Line::from(Span::styled(text.clone(), style)),
                        width.max(1),
                    );
                    if *failed {
                        if crate::theme::color_support() == crate::theme::ColorSupport::Mono
                            && let Some(first) = rows.first_mut()
                            && (!*missing_image || first.width() + "[ERROR] ".len() <= width)
                        {
                            first.spans.insert(
                                0,
                                Span::styled("[ERROR] ", crate::theme::error_badge_style()),
                            );
                        }
                        if *missing_image {
                            rows.extend(crate::fullscreen::missing_image_rows(
                                width,
                                ScreenMode::Minimal,
                                true,
                            ));
                        } else {
                            rows.push(Line::from(Span::styled(
                                format!("  {}", tr(k::FS_ERROR_DETAIL_HINT)),
                                crate::theme::muted(),
                            )));
                        }
                    }
                    out.push(CommittedBlock {
                        kind: CommittedKind::Error,
                        lines: rows,
                    });
                }
                PendingCommit::Brand { cwd } => {
                    // 品牌屏 print-once 提交块（Minimal）。
                    out.push(CommittedBlock {
                        kind: CommittedKind::Brand,
                        lines: brand_hero_lines(width, cwd.as_deref()),
                    });
                }
                PendingCommit::Shell {
                    execution_id: _,
                    command,
                    cwd,
                    state,
                    stdout,
                    stderr,
                    exit_code,
                    signal,
                    timed_out,
                    aborted,
                    sandbox: _,
                    error_message,
                    error_code: _,
                    job_id,
                } => {
                    // Shell block rendering (final-only, no streaming).
                    // Header: `$ command` without redundant status icon prefix.
                    let header_style = match state.as_str() {
                        "queued" | "running" => crate::theme::focus(),
                        "success" => crate::theme::secondary_text(),
                        "error" | "denied" | "dropped" => {
                            Style::default().fg(crate::theme::palette().accent_error)
                        }
                        _ => Style::default().fg(crate::theme::palette().warning),
                    };
                    let mut lines = vec![Line::from(vec![
                        Span::styled("$ ", header_style),
                        Span::styled(
                            command.clone(),
                            Style::default()
                                .fg(crate::theme::palette().text_primary)
                                .add_modifier(Modifier::BOLD),
                        ),
                    ])];
                    // CWD line
                    lines.push(Line::from(vec![
                        Span::styled("  ", crate::theme::muted()),
                        Span::styled(format!("cwd: {cwd}"), crate::theme::muted()),
                    ]));
                    // Terminal output (only for terminal states)
                    if matches!(
                        state.as_str(),
                        "success" | "error" | "denied" | "cancelled" | "dropped"
                    ) {
                        // Exit code / signal
                        if let Some(code) = exit_code {
                            lines.push(Line::from(vec![Span::styled(
                                format!("  exit: {code}"),
                                crate::theme::muted(),
                            )]));
                        }
                        if let Some(sig) = signal {
                            lines.push(Line::from(vec![Span::styled(
                                format!("  signal: {sig}"),
                                crate::theme::muted(),
                            )]));
                        }
                        // Timed out / aborted
                        if timed_out.as_ref() == Some(&true) {
                            lines.push(Line::from(vec![Span::styled(
                                "  (timed out)",
                                Style::default().fg(crate::theme::palette().warning),
                            )]));
                        }
                        if aborted.as_ref() == Some(&true) {
                            lines.push(Line::from(vec![Span::styled(
                                "  (aborted)",
                                Style::default().fg(crate::theme::palette().warning),
                            )]));
                        }
                        // host-facts: promoted-to-background / explicit
                        // background start — one localized read-only hint
                        // naming the job (the Tasks-pane anchor).
                        if let Some(job) = job_id {
                            lines.push(Line::from(vec![Span::styled(
                                format!("  {}", tw!(k::TOOLS_PROMOTED_HINT, "job" => job)),
                                Style::default()
                                    .fg(crate::theme::palette().accent_info)
                                    .add_modifier(Modifier::DIM),
                            )]));
                        }
                        // Stdout
                        if let Some(out) = stdout {
                            let out_text = out.trim_end();
                            if !out_text.is_empty() {
                                lines.push(Line::from(vec![Span::styled(
                                    "  stdout:",
                                    Style::default().fg(crate::theme::palette().accent_success),
                                )]));
                                for line in wrap_line(&Line::from(format!("    {out_text}")), width)
                                {
                                    lines.push(Line::from(
                                        line.spans
                                            .iter()
                                            .map(|s| {
                                                Span::styled(
                                                    s.content.clone(),
                                                    Style::default()
                                                        .fg(crate::theme::palette().text_secondary),
                                                )
                                            })
                                            .collect::<Vec<_>>(),
                                    ));
                                }
                            }
                        }
                        // Stderr
                        if let Some(err) = stderr {
                            let err_text = err.trim_end();
                            if !err_text.is_empty() {
                                lines.push(Line::from(vec![Span::styled(
                                    "  stderr:",
                                    Style::default().fg(crate::theme::palette().accent_error),
                                )]));
                                for line in wrap_line(&Line::from(format!("    {err_text}")), width)
                                {
                                    lines.push(Line::from(
                                        line.spans
                                            .iter()
                                            .map(|s| {
                                                Span::styled(
                                                    s.content.clone(),
                                                    Style::default()
                                                        .fg(crate::theme::palette().accent_error),
                                                )
                                            })
                                            .collect::<Vec<_>>(),
                                    ));
                                }
                            }
                        }
                        // Error message
                        // 与 Fullscreen
                        // shell_node_body 共用 i18n::translate_host_error
                        // 单一补译表，未知消息原样透传。
                        if let Some(msg) = error_message {
                            let label = crate::i18n::translate_host_error(&msg);
                            lines.push(Line::from(vec![Span::styled(
                                format!("  error: {label}"),
                                Style::default().fg(crate::theme::palette().accent_error),
                            )]));
                        }
                    }
                    out.push(CommittedBlock {
                        kind: CommittedKind::Shell,
                        lines,
                    });
                }
            }
        }
        out
    }

    /// True when there are pending commits (used by the frame loop to decide
    /// whether to attempt the print-once write).
    pub fn has_pending_commits(&self) -> bool {
        self.visible_commit_len() > 0
    }

    /// Advance the committed cursor: drop the pending commits after the frame's
    /// `insert_before` writes ALL succeeded (print-once; never called on
    /// failure — the blocks retry next frame).
    pub fn ack_commits(&mut self) {
        let ack_len = self.visible_commit_len();
        self.ack_commits_n(ack_len);
    }

    /// golden 取证：按块数就地确认（分片 insert_before
    /// 的伴生面）。与 [`Self::ack_commits`] 同一合同 —— 只统计前沿屏障内的
    /// 可见块、`last_expandable` 照记、写过的块绝不重印；`n` 由调用方按本帧
    /// 实际成片块数给出（超过可见块数时钳到可见块数）。
    pub fn ack_commits_n(&mut self, n: usize) {
        let ack_len = n.min(self.visible_commit_len());
        if ack_len == 0 {
            return;
        }
        // retained unknown rows still pending at a position inside this
        // acked prefix have crossed the frontier; they can only append later.
        self.shift_hidden_after_ack(ack_len);
        let printed: Vec<_> = self
            .pending
            .iter()
            .take(ack_len)
            .filter(|row| {
                row.commit
                    .display_item()
                    .is_none_or(|item| self.minimal_item_on(item))
            })
            .filter_map(|row| row.key.clone())
            .collect();
        if !printed.is_empty() {
            self.minimal_printed
                .entry(self.session_id.clone())
                .or_default()
                .extend(printed);
        }
        for PendingRow { commit, .. } in self.pending.iter().take(ack_len) {
            if let PendingCommit::Tool {
                name,
                view: Some(view),
                reason,
                promoted_job,
                node_id,
                ..
            } = commit
            {
                // remember the printed execution even when the card FIT at
                // print time. Late retained output must stay discoverable
                // through the existing explicit expansion path; the old
                // `tool_view_is_expandable` snapshot only marks whether the
                // card itself was truncated.
                self.last_expandable = Some(ExpandableTool {
                    name: name.clone(),
                    view: view.clone(),
                    reason: reason.clone(),
                    promoted_job: promoted_job.clone(),
                    node_id: *node_id,
                    truncated: tool_view_is_expandable(view, name, self.pending_render_width.get()),
                    session_id: self.session_id.clone(),
                    generation: self.generation,
                });
            }
        }
        self.committed_count += ack_len as u64;
        self.pending.drain(..ack_len);
        if let Some(barrier) = &mut self.frontier_barrier {
            *barrier = barrier.saturating_sub(ack_len);
        }
        // Never reset live here (option B): the acked batch belongs to
        // the previous turn, while live may already hold the new turn's first
        // chunk applied in the same drain. Pre-boundary cleanup happens at
        // `user_message` and `turn/end`.
        self.dirty = true;
    }

    /// Commit the shared fold's just-settled interrupted Tool nodes exactly
    /// once, in node (event) order, before the turn/end boundary clears live
    /// state. `finalized_ids` is the fold's per-event settlement fact (no extra
    /// scan). The card is built from the same node facts the replay path uses
    /// (`unfinished`, failure reason, linked job rows, real start time); no
    /// result body/exit code/end time/elapsed is invented. An interrupted card
    /// is never queued twice for the same node.
    pub(super) fn commit_finalized_unfinished_tools(&mut self, finalized_ids: &[u64]) {
        if !self.minimal_item_on("tools") {
            return;
        }
        for id in finalized_ids {
            if self.minimal_unfinished_card_ids.contains(id) {
                continue;
            }
            let Some(node) = self.presentation.node_by_id(*id) else {
                continue;
            };
            if node.kind != crate::fullscreen::FullscreenNodeKind::Tool || !node.unfinished {
                continue;
            }
            self.minimal_unfinished_card_ids.insert(*id);
            self.queue_commit(PendingCommit::Tool {
                name: node.title.to_string(),
                ok: false,
                unfinished: true,
                view: node.presenter_view().cloned(),
                reason: node.failure_reason.clone(),
                promoted_job: node.promoted_job.clone(),
                node_id: Some(*id),
                started_at: node.tool_started_at,
                // A tool interrupted at the boundary has no real result time;
                // never borrow a later result's finish for this card.
                finished_at: None,
            });
        }
    }

    pub fn request_expand(&mut self) {
        if self.screen_mode != ScreenMode::Minimal {
            return;
        }
        if let Some(tool) = self.last_expandable.clone() {
            // resolve the printed execution against the SHARED latest
            // projection (never a second message authority). A node id is only
            // meaningful inside the session/generation that printed it: a
            // same-id node from a later session is a DIFFERENT occurrence and
            // must never be targeted. The stored snapshot is the honest
            // fallback, explicitly labelled and never claimed to be complete.
            let identity_ok =
                tool.session_id == self.session_id && tool.generation == self.generation;
            let live = tool
                .node_id
                .filter(|_| identity_ok)
                .and_then(|node_id| self.presentation.node_by_id(node_id));
            let has_late_detail = live.is_some_and(|node| !node.execution_sections().is_empty());
            // A retained presenter description is legitimate detail even when
            // the result body is empty or fits untruncated. It does not make
            // the body truncated and never adds an inline hint/count; it only
            // lets the existing explicit `/expand` append the labeled footer.
            let has_description = live
                .and_then(|node| node.presenter_view())
                .is_some_and(|view| retained_description(view).is_some())
                || retained_description(&tool.view).is_some();
            if !tool.truncated && !has_late_detail && !has_description {
                self.command_hint =
                    Some(CommandHint::new(tr(k::EXPAND_NONE), HintOutcome::Neutral));
                self.dirty = true;
                return;
            }
            let (
                view,
                reason,
                promoted_job,
                rows,
                sections,
                snapshot_only,
                started_at,
                finished_at,
                failed,
                unfinished,
                error_name,
                error_code,
            ) = match live {
                Some(node) => (
                    node.presenter_view()
                        .cloned()
                        .unwrap_or_else(|| tool.view.clone()),
                    node.failure_reason.clone(),
                    node.promoted_job.clone(),
                    node.plain_execution_rows().into_owned(),
                    node.execution_sections().to_vec(),
                    false,
                    // The live node is the one source for the real envelope
                    // window and typed terminal state; no re-derivation from
                    // the rendered card or localized text.
                    node.tool_started_at,
                    node.tool_finished_at,
                    node.failed,
                    node.unfinished,
                    node.error_name.clone(),
                    node.error_code.clone(),
                ),
                None => {
                    // Session reset removed the live node: the stored snapshot
                    // is the honest fallback. It has no retained timing/typed
                    // error identity, so those stay absent (never fabricated).
                    let failed = tool.reason.is_some();
                    (
                        tool.view,
                        tool.reason,
                        tool.promoted_job,
                        Vec::new(),
                        Vec::new(),
                        true,
                        None,
                        None,
                        failed,
                        false,
                        None,
                        None,
                    )
                }
            };
            self.queue_commit(PendingCommit::ExpandedTool {
                name: tool.name,
                view,
                reason,
                promoted_job,
                rows,
                sections,
                snapshot_only,
                started_at,
                finished_at,
                failed,
                unfinished,
                error_name,
                error_code,
            });
            self.command_hint = Some(CommandHint::new(
                tr(k::EXPAND_APPENDED),
                HintOutcome::Neutral,
            ));
            self.dirty = true;
        } else {
            // switching straight from Fullscreen leaves no expandable
            // object yet. Surface a clear hint instead of silently dropping
            // Ctrl+E / `/expand`.
            self.command_hint = Some(CommandHint::new(tr(k::EXPAND_NONE), HintOutcome::Neutral));
            self.dirty = true;
        }
    }

    /// Compatibility alias for the pre-peek/ack tests: peek + ack in one call.
    pub fn take_commits(&mut self, width: usize) -> Vec<CommittedBlock> {
        let out = self.peek_commits(width);
        self.ack_commits();
        out
    }

    /// Streamed lines of the live assistant block (for the live region tail).
    pub fn live_view_lines(&self) -> Vec<Line<'static>> {
        if self.live.active {
            self.live.view_lines()
        } else {
            Vec::new()
        }
    }

    pub fn committed_count(&self) -> u64 {
        self.committed_count
    }
}
