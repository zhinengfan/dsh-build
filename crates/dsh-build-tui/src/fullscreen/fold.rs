//! `PresentationModel` 的 fold 相关方法（从 `fullscreen.rs` 的 `impl` 移出；子模块可直接访问私有字段）。

use super::*;

impl PresentationModel {
    pub fn apply(&mut self, event: &PresentationEvent) -> AppliedPresentation {
        self.apply_event(event, false)
    }

    pub(crate) fn apply_transcript_events(
        &mut self,
        events: &[PresentationEvent],
        expand_receipts: bool,
    ) {
        for event in events.iter().filter(|event| !event.is_control()) {
            self.apply_event(event, expand_receipts);
        }
    }

    pub(crate) fn fold_shell_event(
        &mut self,
        event: &PresentationEvent,
    ) -> Option<AppliedPresentation> {
        let block = ShellBlock::from_event_payload(&event.payload)?;
        if let Some(message_id) = &block.message_id {
            match block.notice_delivery.as_deref() {
                Some("pending") => {
                    self.shell_notice_message_ids.insert(message_id.clone());
                }
                Some("injected" | "failed") => {
                    self.shell_notice_message_ids.remove(message_id);
                }
                _ => {}
            }
        }
        let eid = block.execution_id.clone();
        let should_update = self.shell_nodes.get(&eid).is_none_or(|&existing_id| {
            self.nodes
                .iter()
                .find(|node| node.id == existing_id)
                .is_none_or(|node| block.seq >= node.seq as u64)
        });
        if should_update {
            let shell_node_id = self.upsert_shell_node(&block);
            // a manual-shell execution fact can name its real
            // background jobId (`meta['dsh-build/shell']`). Link it to
            // this ONE Shell node — the job output then updates the
            // same execution fact in place, not a model tool card and
            // not a second node.
            if let Some(job_id) = block.job_id.clone() {
                self.link_shell_job(
                    &job_id,
                    shell_node_id,
                    event.time,
                    block.stdout.is_some() || block.stderr.is_some(),
                );
            }
            // the Shell row carries the lifecycle event's
            // envelope time (latest-wins, matching the seq upsert).
            if event.time.is_some() {
                if let Some(node) = self.nodes.iter_mut().find(|node| node.id == shell_node_id) {
                    node.time = event.time;
                }
                self.invalidate(shell_node_id);
            }
        }
        self.keep_following_after_growth();
        Some(AppliedPresentation {
            surface_replaced: false,
            mutation: PresentationMutation::Generic {
                title: String::new(),
                body: String::new(),
            },
            source_event_seqs: None,
            finalized_tool_ids: Vec::new(),
        })
    }

    fn apply_event(&mut self, event: &PresentationEvent, expand_info: bool) -> AppliedPresentation {
        debug_assert!(!event.is_control());
        let mut adjacent_meter = self.pending_compaction_summary.take();

        if let Some(cwd) = extract_session_cwd(event) {
            self.session_cwd = Some(cwd);
        }
        let tool_cwd = extract_tool_cwd(event);

        // the Todo fold is the host's `todos` session projection
        // (`@deepseek-ai/dsh-tool-todo` 0.2.1-rc.5): `todo/write` replaces the
        // whole list (last write wins), any `turn/start` resets it to null, and
        // `turn/end` leaves it alone. The same rule applies to live, replay,
        // resume, fork and resync folds — one durable log must project the same
        // Todo state in every path, so there is deliberately no replay
        // exception. The Session Log itself is never rewritten.
        if event.kind == kind::TURN && is_turn_start(&event.payload) {
            self.todo.clear();
        }

        self.last_folded_execution = None;

        if event.kind == "dsh-build/shell" {
            self.break_tool_group();
            if let Some(applied) = self.fold_shell_event(event) {
                return applied;
            }
        }

        // durable job identity facts. The job relation is established by
        // the Session Log itself (`job/registered` carries the exact callId and
        // real jobId; `job/settled` repeats them with terminal facts), so no
        // job is ever guessed from command/output text or adjacency. The
        // execution node is updated in place; a malformed fact falls through to
        // the generic retained-event path rather than being dropped.
        if event.kind == kind::JOB_REGISTERED || event.kind == kind::JOB_SETTLED {
            let settled = event.kind == kind::JOB_SETTLED;
            if let Some(fact) = crate::work_surfaces::parse_job_fact(&event.payload, settled) {
                self.apply_job_fact(fact, event.seq, event.time, settled);
                self.keep_following_after_growth();
                return AppliedPresentation {
                    surface_replaced: false,
                    mutation: PresentationMutation::SessionMeta,
                    source_event_seqs: None,
                    finalized_tool_ids: Vec::new(),
                };
            }
        }

        let mut applied = AppliedPresentation::from_event(event);
        if event.kind == "workspace_changes" && event.payload.get("changes").is_some() {
            applied.mutation = match self.insert_late_changes(event) {
                Some(title) => PresentationMutation::WorkspaceChanges { title },
                None => PresentationMutation::SessionMeta,
            };
            return applied;
        }
        let paired_timeline_companion = matches!(
            &applied.mutation,
            PresentationMutation::Info { item, .. } if item == "unknownFallback"
        ) && self.is_paired_timeline_companion(event);
        let agent_completed = matches!(&applied.mutation, PresentationMutation::Info { item, .. } if item == "user")
            && event
                .display
                .as_ref()
                .and_then(|d| d.raw.as_ref())
                .and_then(|raw| raw.get("source"))
                .is_some_and(|src| {
                    src["kind"] == "subagent-settled" && src["stopReason"] == "completed"
                });
        let breaks_tool_group = applied.surface_replaced
            || match &applied.mutation {
                PresentationMutation::User { text, .. } => {
                    text.is_some()
                        && !event
                            .payload
                            .get("id")
                            .and_then(|value| value.as_str())
                            .is_some_and(|id| self.shell_notice_message_ids.contains(id))
                }
                PresentationMutation::Turn { .. }
                | PresentationMutation::RoleMessage { .. }
                | PresentationMutation::CompactionStart { .. }
                | PresentationMutation::CompactionEnd { .. }
                | PresentationMutation::CompactionPrune { .. }
                | PresentationMutation::ImageOffload { .. }
                | PresentationMutation::SessionEndSeed => true,
                PresentationMutation::ApprovalDecided { outcome, .. } => outcome != "allowed-once",
                PresentationMutation::AssistantChunk { .. }
                | PresentationMutation::AssistantMessage { .. }
                | PresentationMutation::ApprovalRequest { .. }
                | PresentationMutation::WorkspaceChanges { .. }
                | PresentationMutation::TodoWrite { .. }
                | PresentationMutation::Retry { .. }
                | PresentationMutation::RetryStarted => false,
                PresentationMutation::Generic { .. } => self.internal_group_boundary(event, false),
                PresentationMutation::Info { item, .. } => match item.as_str() {
                    "sessionLifecycle" | "requestRoute" | "contextInjection" => false,
                    "unknownFallback" => {
                        self.internal_group_boundary(event, paired_timeline_companion)
                    }
                    _ => !agent_completed,
                },
                PresentationMutation::ToolCall { .. }
                | PresentationMutation::ToolResult { .. }
                | PresentationMutation::Step { .. }
                | PresentationMutation::Title { .. }
                | PresentationMutation::SessionMeta
                | PresentationMutation::CompactionSummary { .. }
                | PresentationMutation::RequestHeaderChange { .. }
                | PresentationMutation::RequestContext { .. } => false,
            };
        if breaks_tool_group {
            self.break_tool_group();
        }
        if applied.surface_replaced {
            let checkpoint = event.payload["source"]["compactionId"]
                .as_str()
                .filter(|id| !id.is_empty());
            let compatible = |id: &str| id.is_empty() || checkpoint.is_none_or(|other| other == id);
            let adjacent_meter = adjacent_meter.take().filter(|meter| compatible(&meter.id));
            if let Some(pending) = self
                .pending_compaction_start
                .as_mut()
                .filter(|start| adjacent_meter.is_none() && compatible(&start.id))
            {
                let node_id = pending.node_id;
                if let Some(node) = self.nodes.iter_mut().find(|node| node.id == node_id) {
                    node.title = Arc::from(tr(k::FS_COMPACTED_TITLE));
                    node.body = tr(k::FS_COMPACTED_BODY).into();
                    (node.body_lines, node.body_cells) = body_metrics(&node.body);
                    if let Some(annotation) = pending.annotation.take() {
                        node.compaction_meta = Some(annotation);
                    }
                    node.time = node.time.or(event.time);
                    node.minimal_marker_rows
                        .get_or_insert_with(Vec::new)
                        .push((event.seq, tr(k::FS_SURFACE_REPLACED).into()));
                    node.version += 1;
                }
                self.invalidate(node_id);
                // The start stays registered until `compaction/end` settles
                // the lifecycle (an end-error must still be able to retitle
                // the marker to "压缩失败：…").
            } else {
                let update = adjacent_meter
                    .as_ref()
                    .is_none_or(|m| m.annotation.is_none())
                    && self
                        .nodes
                        .iter()
                        .rev()
                        .find(|node| node.kind == FullscreenNodeKind::Marker)
                        .is_some_and(|node| matches!(node.summary, SummaryDocument::Text(_)));
                self.push_compaction_marker(
                    event,
                    tr(if update {
                        k::FS_SURFACE_UPDATE
                    } else {
                        k::FS_COMPACTED_TITLE
                    }),
                    tr(k::FS_COMPACTED_BODY),
                    false,
                    adjacent_meter,
                    Some(vec![(event.seq, tr(k::FS_SURFACE_REPLACED).into())]),
                );
            }
            // One event may produce several surface nodes (e.g. Thinking +
            // Assistant), so mark EVERY node its `source_event_seqs` names.
            // Absent/empty means "do NOT guess a range" (宁缺毋错). The seq
            // index keeps this O(named seqs) instead of O(all nodes).
            if let Some(seqs) = &applied.source_event_seqs
                && !seqs.is_empty()
            {
                let mut shadowed_ids: Vec<u64> = Vec::new();
                for seq in seqs.iter().filter(|seq| **seq != event.seq) {
                    let Some(indices) = self.seq_nodes.get(seq) else {
                        continue;
                    };
                    for &index in indices {
                        let node = &mut self.nodes[index];
                        if node.seq != *seq
                            || node.kind == FullscreenNodeKind::Marker
                            || node.shadowed
                        {
                            continue;
                        }
                        node.shadowed = true;
                        node.version += 1;
                        shadowed_ids.push(node.id);
                    }
                }
                let regroup = !self.history_fold_active
                    && self.merges_thinking()
                    && shadowed_ids.iter().any(|&id| {
                        self.node_by_id(id)
                            .is_some_and(|node| node.kind == FullscreenNodeKind::Thinking)
                    });
                for id in shadowed_ids {
                    self.invalidate(id);
                }
                if regroup {
                    self.refresh_thinking_projection();
                }
            }
        }
        // Per-event carrier for the tools this fold settled at a turn
        // boundary. Empty for every non-turn event.
        let mut finalized_tool_ids = Vec::new();
        match &mut applied.mutation {
            PresentationMutation::Info { item, label, body } => {
                // ONE presentation node for a TS-classified information
                // class. The timeline defaults to a summary. The read-only
                // external receipt reader displays the body inline.
                // The classification is passed at push time so the projection
                // entry is appended/filtered by the REAL item, never by the
                // legacy Generic fallback.
                let id = self.push_node_with(
                    event.seq,
                    FullscreenNodeKind::Generic,
                    label,
                    body,
                    !expand_info,
                    true,
                    true,
                    false,
                    false,
                    None,
                    event.time,
                    false,
                    None,
                    Some(item.clone()),
                );
                if agent_completed && let Some(node) = self.node_mut(id) {
                    node.agent_completed = true;
                    let index = self.node_index[&id];
                    self.rebuild_run_region(index);
                } else if item == "contextInjection"
                    && is_routine_runtime_context(event)
                    && let Some(node) = self.node_mut(id)
                {
                    node.routine_context = true;
                } else if paired_timeline_companion && let Some(node) = self.node_mut(id) {
                    node.timeline_companion = true;
                }
                self.invalidate(id);
            }
            PresentationMutation::Title { .. } => {
                // session title is existing header/exit state, not a
                // timeline row. The Timeline consumes the mutation; the
                // projection stays node-free.
            }
            PresentationMutation::RoleMessage { role, text } => {
                self.push_node(
                    event.seq,
                    FullscreenNodeKind::Message,
                    role,
                    text,
                    false,
                    false,
                    true,
                    false,
                    false,
                    None,
                );
            }
            PresentationMutation::WorkspaceChanges { title } => {
                self.push_node(
                    event.seq,
                    FullscreenNodeKind::Meta,
                    title,
                    "",
                    false,
                    false,
                    true,
                    false,
                    false,
                    None,
                );
            }
            PresentationMutation::User { text, source } => {
                let is_shell_notice = event
                    .payload
                    .get("id")
                    .and_then(|value| value.as_str())
                    .is_some_and(|id| self.shell_notice_message_ids.remove(id));
                if !is_shell_notice {
                    // A submitted human message is an explicit return-to-latest
                    // action in the Phase 2 follow contract. A non-waking Shell
                    // notice is already represented by its dedicated node and
                    // must not look like another human turn.
                    if !self.read_layout.pinned() {
                        self.follow = true;
                        self.anchor = None;
                    }
                    self.assistant_id = None;
                    self.thinking_id = None;
                    if let Some(text) = text {
                        if !self.in_explicit_turn || self.turn_scope_closed {
                            self.open_turn_scope(None);
                        }
                        // the user row carries its envelope time for
                        // the trailing timestamp (honest: absent → hidden).
                        // Standard presets show the original request in full. Manual
                        // folding and the one-line sticky prompt remain independent.
                        let foldable = crate::fullscreen::user_prompt_is_foldable(text);
                        let collapsed = foldable && !self.standard_timeline();
                        let id = self.push_node_with(
                            event.seq,
                            FullscreenNodeKind::User,
                            "You",
                            text,
                            collapsed,
                            foldable,
                            true,
                            false,
                            false,
                            None,
                            event.time,
                            false,
                            None,
                            None,
                        );
                        if let Some(node) = self.node_mut(id) {
                            node.user_source = source.clone();
                            // The host verifies UTF-8 ranges only for text-only user messages.
                            node.user_text_only = event
                                .payload
                                .pointer("/raw/content")
                                .and_then(|content| content.as_array())
                                .is_none_or(|blocks| {
                                    blocks.iter().all(|block| block["type"] == "text")
                                });
                        }
                    }
                }
            }
            PresentationMutation::AssistantChunk { text, thinking } => {
                if let Some(thinking) = thinking {
                    self.upsert_stream_node(
                        event.seq,
                        FullscreenNodeKind::Thinking,
                        "Thinking",
                        thinking,
                        self.thinking_default.stream_collapsed(),
                        event.time,
                    );
                }
                if let Some(text) = text {
                    self.upsert_stream_node(
                        event.seq,
                        FullscreenNodeKind::Assistant,
                        "Assistant",
                        text,
                        false,
                        event.time,
                    );
                }
            }
            PresentationMutation::AssistantMessage { text, thinking } => {
                if let Some(thinking) = thinking {
                    self.upsert_stream_node(
                        event.seq,
                        FullscreenNodeKind::Thinking,
                        "Thinking",
                        thinking,
                        self.thinking_default.settled_collapsed(),
                        event.time,
                    );
                    if let Some(id) = self.thinking_id {
                        self.settle(id);
                    }
                }
                if let Some(text) = text {
                    self.upsert_stream_node(
                        event.seq,
                        FullscreenNodeKind::Assistant,
                        "Assistant",
                        text,
                        false,
                        event.time,
                    );
                    if let Some(id) = self.assistant_id {
                        self.settle(id);
                    }
                }
                // per-step usage/timing metadata on the Assistant node
                // (official payload: `usage?: TokenUsage`, `interrupted?:
                // true`; elapsed = durable step/start → assistant time).
                // Attached whenever the streamed Assistant node exists; the
                // durable `time` rides the same latest-wins upsert as `seq`.
                let usage_meta =
                    assistant_usage_meta(&event.payload, self.step_start_time, event.time);
                if let Some(id) = self.assistant_id {
                    if let Some(node) = self.node_mut(id) {
                        node.usage_meta = usage_meta;
                        node.time = event.time;
                        node.version += 1;
                    }
                    self.invalidate_content(id, true);
                }
            }
            PresentationMutation::ToolCall {
                name,
                call_id,
                turn,
                step,
                view,
                arguments,
            } => {
                let call_id = (!call_id.is_empty()).then(|| call_id.clone());
                let view = view.as_ref();
                let title = view
                    .and_then(|v| v.get("title"))
                    .and_then(|v| v.as_str())
                    .unwrap_or(name);
                let body = tool_body(view, &event.payload);
                let aggregate = view.is_some_and(tool_view_is_aggregatable);
                // identity is the LOG OCCURRENCE, not the id string. A
                // result delivered before its call already created this exact
                // occurrence (same callId + turn/step, result seq later); the
                // late call joins it instead of pushing a second primary node.
                if let Some(index) =
                    self.find_unwitnessed_result_index(call_id.as_deref(), *turn, *step, event.seq)
                {
                    let fallback_cwd = self.session_cwd.clone();
                    let id = {
                        let node = &mut self.nodes[index];
                        // The call is the authoritative raw invocation; the
                        // canonical result body already on the node stays.
                        if !name.is_empty() && name != "tool" {
                            node.settled_tool_name = Some(name.clone());
                        }
                        node.raw_arguments = arguments.clone();
                        if let Some(cwd) = tool_cwd.clone() {
                            node.working_dir = Some(cwd);
                        } else if node.working_dir.is_none() {
                            node.working_dir = fallback_cwd;
                        }
                        if node.tool_started_at.is_none() {
                            node.tool_started_at = event.time;
                        }
                        node.view = merge_call_context(view.cloned(), node.view.take(), &name);
                        if let Some(title) = node
                            .view
                            .as_ref()
                            .and_then(|view| view.get("title"))
                            .and_then(|value| value.as_str())
                        {
                            node.title = Arc::from(title);
                        }
                        node.aggregatable |= aggregate;
                        let track = node.execution.get_or_insert_with(|| {
                            Box::new(ExecutionTrack::new(JobAssociation::Call))
                        });
                        track.call_id = track.call_id.take().or_else(|| call_id.clone());
                        track.turn = track.turn.or(*turn);
                        track.step = track.step.or(*step);
                        track.call_seq = Some(event.seq);
                        node.version += 1;
                        node.id
                    };
                    self.last_folded_execution = Some(id);
                    self.invalidate(id);
                    self.refresh_execution_node(id);
                    self.reconcile_jobs();
                    // Reconcile can merge/remove nodes: re-resolve the index by
                    // the stable node id instead of the pre-merge position.
                    if let Some(index) = self.node_index.get(&id).copied() {
                        self.rebuild_run_region(index);
                    }
                } else {
                    let effective_cwd = tool_cwd.clone().or_else(|| self.session_cwd.clone());
                    let id = self.push_node_record(
                        event.seq,
                        FullscreenNodeKind::Tool,
                        title,
                        &body,
                        true,
                        true,
                        false,
                        false,
                        aggregate,
                        call_id.clone(),
                        event.time,
                        false,
                        None,
                        None,
                        None,
                    );
                    if let Some(node) = self.node_mut(id) {
                        node.view = view.cloned();
                        if !name.is_empty() && node.settled_tool_name.is_none() {
                            node.settled_tool_name = Some(name.clone());
                        }
                        // the raw invocation detail source. Kept beside the
                        // presenter view; the view is rendering-only.
                        node.raw_arguments = arguments.clone();
                        node.working_dir = effective_cwd;
                        let track = node.execution.get_or_insert_with(|| {
                            Box::new(ExecutionTrack::new(JobAssociation::Call))
                        });
                        track.call_id = call_id.clone();
                        track.turn = *turn;
                        track.step = *step;
                        track.call_seq = Some(event.seq);
                        track.base_body = Some(body);
                        node.tool_started_at = event.time;
                        node.version += 1;
                    }
                    self.last_folded_execution = Some(id);
                    if !self.history_fold_active {
                        self.append_entry_tail();
                    }
                    if self.follow || (self.selected_id.is_none() && self.nodes.len() == 1) {
                        self.selected_id = Some(id);
                    }
                    self.reconcile_jobs();
                }
            }
            PresentationMutation::ToolResult {
                name,
                call_id,
                turn,
                step,
                view,
                failed,
                reason,
                is_error,
                raw_content,
                raw_meta,
                error_name,
                error_code,
                arguments,
            } => {
                let call_id = (!call_id.is_empty()).then(|| call_id.clone());
                let view = view.as_ref();
                let terminal_result_card = view
                    .and_then(|view| view.get("card"))
                    .and_then(|card| card.as_str())
                    == Some("terminal");
                // The result body is derived ONCE. The raw facts below are
                // moved out of the mutation: the timeline families never read
                // them, and cloning a 70 KB `rawContent` per result was a real
                // deep-clone cost on a long replay (`view`/`reason` stay
                // borrowed — the Minimal families still read those).
                let result_body = tool_body(view, &event.payload);
                let (body_lines, body_cells) = body_metrics(&result_body);
                let joined = self
                    .find_witnessed_call_index(call_id.as_deref(), *turn, *step, event.seq)
                    .or_else(|| {
                        self.find_late_closed_call_index(
                            call_id.as_deref(),
                            *turn,
                            *step,
                            event.seq,
                        )
                    });
                if let Some(index) = joined {
                    let id = {
                        let node = &mut self.nodes[index];
                        node.body = result_body.clone();
                        node.body_lines = body_lines;
                        node.body_cells = body_cells;
                        node.settled = true;
                        node.failed = *failed;
                        // A real result ends any interrupted state; the status
                        // derives from typed facts only.
                        node.unfinished = false;
                        // host-facts: the raw user-facing deny reason rides
                        // its own node field (render-only row; absent → none,
                        // never a fabricated empty line).
                        node.failure_reason = reason.clone();
                        // the promoted hint is derived from the durable
                        // job relation, never from result text.
                        node.promoted_job = None;
                        node.aggregatable = !*failed && view.is_some_and(tool_view_is_aggregatable);
                        // 纠偏④（golden 发现④）: the official
                        // presenter puts `description` on the CALL view
                        // (presentBashCall → {card:'terminal', title,
                        // description}) while the result view omits it. The
                        // settled node must keep consuming that presenter
                        // field — carry the call-side `description`
                        // into the result view; a result-view summary, present
                        // or future, wins untouched.
                        node.view = merge_call_context(node.view.take(), view.cloned(), &name);
                        if let Some(title) = node
                            .view
                            .as_ref()
                            .and_then(|merged| merged.get("title"))
                            .and_then(|value| value.as_str())
                        {
                            node.title = Arc::from(title);
                        }
                        if node
                            .view
                            .as_ref()
                            .and_then(|v| v.get("card"))
                            .and_then(|v| v.as_str())
                            == Some("read")
                            && !node.fold_touched
                        {
                            node.collapsed = true;
                        }
                        if *failed {
                            // the title stays action+object; the real short
                            // reason gets its own render-only row. Never append
                            // the error to the title or duplicate it.
                            if node.failure_reason.is_none() {
                                node.failure_reason = tool_failure_summary(view, &event.payload);
                            }
                            if !node.fold_touched {
                                node.collapsed = true;
                            }
                        }
                        if event.time.is_some() {
                            node.tool_finished_at = event.time;
                        }
                        // preserve the complete durable result facts. These
                        // are moved, not cloned: the timeline families never
                        // read them after the fullscreen fold.
                        node.raw_result = raw_content.take();
                        node.result_meta = raw_meta.take();
                        node.result_is_error = is_error.or_else(|| (*failed).then_some(true));
                        if let Some(cwd) = tool_cwd.clone() {
                            node.working_dir = Some(cwd);
                        } else if node.working_dir.is_none() {
                            node.working_dir = self.session_cwd.clone();
                        }
                        if node
                            .settled_tool_name
                            .as_deref()
                            .is_none_or(|name| name == "tool")
                        {
                            node.settled_tool_name = Some(name.clone());
                        }
                        node.error_name = error_name.take();
                        node.error_code = error_code.take();
                        // The call event is the authoritative raw invocation;
                        // the result-side copy only fills a missing one (a
                        // result folded without its call).
                        if node.raw_arguments.is_none() && arguments.is_some() {
                            node.raw_arguments = arguments.take();
                        }
                        let track = node.execution.get_or_insert_with(|| {
                            Box::new(ExecutionTrack::new(JobAssociation::Call))
                        });
                        track.call_id = track.call_id.take().or_else(|| call_id.clone());
                        track.turn = track.turn.or(*turn);
                        track.step = track.step.or(*step);
                        track.base_body = Some(result_body.clone());
                        track.canonical_ready = true;
                        track.canonical_at = event.time;
                        track.result_seq = Some(event.seq);
                        track.terminal_result_card = terminal_result_card;
                        node.version += 1;
                        node.id
                    };
                    self.unsettled_tools.retain(|pending| *pending != id);
                    self.last_folded_execution = Some(id);
                    self.invalidate(id);
                    self.refresh_execution_node(id);
                    self.reconcile_jobs();
                    // Title and/or mergeability changed: rebuild the projected
                    // entries for the tool-run region containing this node.
                    // Reconcile can merge/remove nodes, so re-resolve by id.
                    if let Some(index) = self.node_index.get(&id).copied() {
                        self.rebuild_run_region(index);
                    }
                } else {
                    let effective_cwd = tool_cwd.clone().or_else(|| self.session_cwd.clone());
                    let title = name.as_str();
                    let id = self.push_node(
                        event.seq,
                        FullscreenNodeKind::Tool,
                        title,
                        &result_body,
                        true,
                        true,
                        true,
                        *failed,
                        false,
                        call_id.clone(),
                    );
                    if let Some(node) = self.node_mut(id) {
                        node.view = view.cloned();
                        node.failure_reason = reason.clone();
                        // The same failure summary a paired result gets: a
                        // presenter error without a raw `reason` still names
                        // the failure on an unpaired result.
                        if *failed && node.failure_reason.is_none() {
                            node.failure_reason = tool_failure_summary(view, &event.payload);
                        }
                        node.tool_finished_at = event.time;
                        node.raw_result = raw_content.take();
                        node.result_meta = raw_meta.take();
                        node.result_is_error = is_error.or_else(|| (*failed).then_some(true));
                        node.working_dir = effective_cwd;
                        node.settled_tool_name = Some(name.clone());
                        node.error_name = error_name.take();
                        node.error_code = error_code.take();
                        node.raw_arguments = arguments.take();
                        let track = node.execution.get_or_insert_with(|| {
                            Box::new(ExecutionTrack::new(JobAssociation::Call))
                        });
                        track.call_id = call_id.clone();
                        track.turn = *turn;
                        track.step = *step;
                        track.base_body = Some(result_body);
                        track.canonical_ready = true;
                        track.canonical_at = event.time;
                        track.result_seq = Some(event.seq);
                        track.terminal_result_card = terminal_result_card;
                        node.aggregatable = !*failed && view.is_some_and(tool_view_is_aggregatable);
                        node.version += 1;
                    }
                    self.last_folded_execution = Some(id);
                    self.invalidate(id);
                    self.refresh_execution_node(id);
                    self.reconcile_jobs();
                    if let Some(index) = self.node_index.get(&id).copied() {
                        self.rebuild_run_region(index);
                    }
                }
            }
            PresentationMutation::Turn {
                turn,
                reason,
                usage,
                decode_stats,
            } => {
                self.retrying = None;
                if reason.is_none() {
                    self.open_turn_scope(*turn);
                    self.in_explicit_turn = true;
                }
                let turn_node_id: Option<u64> = if let Some(turn) = turn {
                    self.current_turn = *turn;
                    // turn boundary rows carry the turn-start time.
                    // 回合导航：组头标题中文化（「回合 N」），并把
                    // start 侧头节点登记进锚表（⇧H/⇧L、/jump、rail tick、
                    // 当前回合指示共用）。
                    let id = self.push_node_with(
                        event.seq,
                        FullscreenNodeKind::Turn,
                        &tw!(k::FS_TURN_N, "n" => turn),
                        "",
                        false,
                        false,
                        true,
                        false,
                        false,
                        None,
                        event.time,
                        false,
                        None,
                        None,
                    );
                    if reason.is_none() {
                        self.turn_starts.push(TurnAnchor {
                            number: *turn,
                            node_id: id,
                        });
                    }
                    Some(id)
                } else {
                    None
                };
                if reason.is_none() {
                    // turn/start envelope time — the completion
                    // marker folds its elapsed from this to the end's time.
                    self.turn_start_time = event.time;
                }
                if let Some(reason) = reason {
                    // Missing end turn uses the open scope's turn evidence, never
                    // a previously displayed turn.
                    let end_turn = (*turn).or(self.turn_scope_turn);
                    // end 侧头节点是 fork 边界锚但恒隐藏 —— 置
                    // turn_closed 后无需重算投影：`is_visible` 对 Turn 恒为
                    // false（回合头不再是投影行），因此这次标记不改
                    // 任何 entry。原先每回合一次的全量 `rebuild_projection()`
                    // 是 O(history) 且随回合数叠加（实测 126 回合 311 µs/次）。
                    if let Some(node_id) = turn_node_id
                        && let Some(node) = self.node_mut(node_id)
                    {
                        node.turn_closed = true;
                    }
                    // 回合结束态表（rail tick 着色 + /jump 行）。
                    let outcome = turn_outcome(reason);
                    if let Some(turn_no) = end_turn {
                        self.turn_outcomes.insert(turn_no, outcome);
                    }
                    // completed turn → the dim「● 回合完成 · Xs」
                    // marker node (Grok `Worked for Xs` anchor). Elapsed folds
                    // from the turn/start → turn/end envelope times; a missing
                    // side renders no number. The node is selectable()-false:
                    // it changes NO selection/focus/follow semantics (negative
                    // assertions pinned by tests).
                    let completed =
                        reason.get("kind").and_then(|k| k.as_str()) == Some("completed");
                    // 回合聚合明细（耗时 + token 汇总）只来自
                    // TS 官方 `deriveTurnTokenUsage` 随 `turn/end` 下发的
                    // `usage`（与 Session Log 同一事实），Rust 不再自行累加。
                    // The shared helper enforces the durable-clock contract (finite
                    // envelope times, non-negative delta) — unknown/anomalous
                    // clocks produce None, never a fabricated 0.
                    let elapsed_ms = crate::tui::turn_elapsed_ms(self.turn_start_time, event.time);
                    let turn_usage_meta = usage
                        .as_ref()
                        .and_then(|usage| turn_usage_detail(usage, elapsed_ms));
                    self.push_changes(event, None);
                    self.push_deliveries(event, end_turn);
                    if completed {
                        // the completion marker's elapsed/usage/end-time
                        // suffix is gated by the `turnTiming` display item at
                        // render time. Keep the plain marker as the title and
                        // attach the official aggregate as a separate fact — no
                        // invented duration/total when the base fold could not
                        // prove one.
                        let marker = crate::tui::turn_completion_label(false, None, None, None);
                        let marker_id = self.push_node_with(
                            event.seq,
                            FullscreenNodeKind::TurnComplete,
                            &marker,
                            "",
                            false,
                            false,
                            true,
                            false,
                            false,
                            None,
                            event.time,
                            false,
                            None,
                            None,
                        );
                        if let Some(node) = self.nodes.iter_mut().find(|node| node.id == marker_id)
                        {
                            node.turn_elapsed_ms = elapsed_ms;
                            node.turn_usage = usage.clone();
                            if let Some((ms, tokens)) = *decode_stats {
                                node.turn_decode_ms = Some(ms);
                                node.turn_decode_tokens = Some(tokens);
                            }
                        }
                        // Completion visibility depends on timing facts attached above.
                        if !self.history_fold_active {
                            self.append_entry_tail();
                        }
                        self.keep_following_after_growth();
                    }
                    self.turn_start_time = None;
                    if let Some(node_id) = turn_node_id
                        && let Some(turn) = *turn
                        && let Some(kind) = reason["kind"].as_str().filter(|s| !s.is_empty())
                    {
                        self.turn_ends.insert(
                            node_id,
                            TurnEnd {
                                turn,
                                boundary: event.seq,
                                reason: kind.to_owned(),
                                has_final_assistant_text: event.payload["hasFinalAssistantText"]
                                    .as_bool(),
                            },
                        );
                    }
                    let block = failure_block(reason);
                    // A turn/end is the hard lifecycle boundary. Live
                    // Assistant/Thinking/Tool that did not reach their own
                    // settle event (error/aborted turns, or a tool call that
                    // never got a result) reach a terminal state here instead
                    // of lingering `settled = false` forever and being
                    // resurrected as "live" on a later Minimal handoff.
                    finalized_tool_ids = self.finalize_turn();
                    self.assistant_id = None;
                    self.thinking_id = None;
                    if let Some(block) = block {
                        // one card, one glyph. The title is the specific
                        // official cause (glyph + phrase) and the body is only
                        // the provider detail / recovery hint, so the row can
                        // never show two `✗` headers for the same failure.
                        let node_id = self.push_node(
                            event.seq,
                            FullscreenNodeKind::Error,
                            &block.title(),
                            &block.detail,
                            false,
                            false,
                            true,
                            outcome == TurnOutcome::Failed,
                            false,
                            None,
                        );
                        // 中断/失败回合没有完成标记，
                        // 回合用量汇总挂到这条既有 Error 提示的详情入口（Viewer
                        // 恒可读；行内 dim 行仍只随 `turnUsage` 出现），Default
                        // 历史不新增空行。只保留回合聚合，不做逐步明细；无 usage
                        // 时 `turn_meta` 返回 None，不造占位。Session Log 原文不变。
                        if let Some(node) = self.nodes.iter_mut().find(|node| node.id == node_id) {
                            node.error_code = block.code;
                            node.outcome = outcome;
                            node.usage_meta = turn_usage_meta;
                        }
                        self.invalidate(node_id);
                        if outcome == TurnOutcome::Cancelled
                            && self.is_default_preset()
                            && !self.history_fold_active
                        {
                            self.refresh_turn_scope_layout_flags(self.turn_scope_counter);
                        }
                    }
                    self.in_explicit_turn = false;
                    self.turn_scope_closed = true;
                    let scope = self.turn_scope_counter;
                    let mut unfinished_call =
                        self.unique_unfinished_call(&finalized_tool_ids, scope);
                    if finalized_tool_ids.is_empty() {
                        unfinished_call = self
                            .last_turn_end
                            .filter(|previous| previous.scope == scope)
                            .and_then(|previous| previous.unfinished_call)
                            .filter(|id| self.late_single_call(scope, *id).is_some());
                    }
                    self.last_turn_end = Some(TurnEndBoundary {
                        scope,
                        seq: event.seq,
                        turn: end_turn,
                        unfinished_call,
                    });
                }
            }
            PresentationMutation::Step { step, boundary } => {
                let payload_turn = event.payload.get("turn").and_then(|value| value.as_u64());
                if boundary.as_deref() == Some("start") {
                    if self.turn_scope_closed {
                        self.open_turn_scope(payload_turn);
                    } else if self.turn_scope_turn.is_none() {
                        self.turn_scope_turn = payload_turn;
                    }
                    self.assistant_id = None;
                    self.thinking_id = None;
                    // durable step-start time for the Assistant
                    // metadata row's elapsed segment.
                    self.step_start_time = event.time;
                    if let Some(step_no) = step {
                        let title = match payload_turn {
                            Some(turn_no) => format!(
                                "turn {turn_no} · step {step_no} · seq {} · {}",
                                event.seq,
                                tr(k::TL_STEP_OPEN)
                            ),
                            None => format!(
                                "step {step_no} · seq {} · {}",
                                event.seq,
                                tr(k::TL_STEP_OPEN)
                            ),
                        };
                        let id = self.push_node(
                            event.seq,
                            FullscreenNodeKind::Step,
                            &title,
                            "",
                            false,
                            false,
                            true,
                            false,
                            false,
                            None,
                        );
                        if let Some(node) = self.node_mut(id) {
                            node.step_turn = payload_turn;
                            node.step_number = Some(*step_no);
                            node.step_end_seq = None;
                            node.step_closed = false;
                        }
                    }
                } else if boundary.as_deref() == Some("end") {
                    let current_scope = self.turn_scope_counter;
                    let open_id = step.and_then(|step_no| {
                        self.nodes
                            .iter()
                            .rev()
                            .find(|node| {
                                node.kind == FullscreenNodeKind::Step
                                    && !node.step_closed
                                    && node.turn_scope == current_scope
                                    && node.step_turn == payload_turn
                                    && node.step_number == Some(step_no)
                            })
                            .map(|node| node.id)
                    });
                    if let Some(id) = open_id {
                        if let Some(node) = self.node_mut(id) {
                            let turn_no = node.step_turn;
                            let step_no = node.step_number.or(*step).unwrap_or(0);
                            node.step_end_seq = Some(event.seq);
                            node.step_closed = true;
                            node.title = Arc::from(match turn_no {
                                Some(turn_no) => format!(
                                    "turn {turn_no} · step {step_no} · seq {}–{}",
                                    node.seq, event.seq
                                ),
                                None => format!("step {step_no} · seq {}–{}", node.seq, event.seq),
                            });
                            node.version += 1;
                        }
                        self.invalidate(id);
                    } else {
                        let title = match (payload_turn, *step) {
                            (Some(turn_no), Some(step_no)) => {
                                format!("turn {turn_no} · step {step_no} · seq {}", event.seq)
                            }
                            (None, Some(step_no)) => format!("step {step_no} · seq {}", event.seq),
                            (Some(turn_no), None) => format!("turn {turn_no} · seq {}", event.seq),
                            (None, None) => format!("seq {}", event.seq),
                        };
                        let id = self.push_node(
                            event.seq,
                            FullscreenNodeKind::Step,
                            &title,
                            "",
                            false,
                            false,
                            true,
                            false,
                            false,
                            None,
                        );
                        if let Some(node) = self.node_mut(id) {
                            node.step_turn = payload_turn;
                            node.step_number = *step;
                            node.step_end_seq = Some(event.seq);
                            node.step_closed = true;
                        }
                        self.invalidate(id);
                    }
                } else if let Some(step_no) = step {
                    let id = self.push_node(
                        event.seq,
                        FullscreenNodeKind::Step,
                        &format!("Step {step_no}"),
                        "",
                        false,
                        false,
                        true,
                        false,
                        false,
                        None,
                    );
                    if let Some(node) = self.node_mut(id) {
                        node.step_turn = payload_turn;
                        node.step_number = Some(*step_no);
                        node.step_closed = true;
                    }
                }
            }
            PresentationMutation::ApprovalRequest { .. }
            | PresentationMutation::ApprovalDecided { .. }
            | PresentationMutation::SessionMeta => {}
            PresentationMutation::Retry {
                failure,
                attempt: _,
                max_attempts: _,
            } => {
                // retry 投影（只投影，不实现重试）。
                // Stage 4 the status/detail text is composed once by
                // TimelineModel (host attempt + labelled wait); the Fullscreen
                // fold only needs the fact that a retry is in flight.
                self.retrying = Some(failure.clone().unwrap_or_default());
            }
            PresentationMutation::RetryStarted => {
                // The next attempt began: the retry wait is over.
                self.retrying = None;
            }
            PresentationMutation::TodoWrite { todos } => {
                self.todo.apply(todos.clone());
            }
            PresentationMutation::CompactionStart { id } => {
                // pending marker "压缩中…" keyed by `compactionId`. The
                // node is settled IN PLACE by the lifecycle's surface replace
                // ("上下文已压缩"), `compaction/end` ("压缩失败：…" on error),
                // or end-seed / log tail ("压缩中断（未完成）") — one marker
                // row per lifecycle.
                //
                // Advisory SINGLE pending slot (contract design): a producer
                // violating the lifecycle protocol with a second
                // `compaction/start` before the first settles overwrites this
                // slot, so the FIRST marker stays "压缩中…" until the log
                // tail / end-seed resolves it as an orphan. Accepted
                // degradation — the Session Log is never
                // rewritten to repair a producer violation.
                let node_id = self.push_compaction_marker(
                    event,
                    tr(k::FS_COMPACTING),
                    "",
                    false,
                    None,
                    Some(Vec::new()),
                );
                self.pending_compaction_start = Some(PendingCompactionStart {
                    annotation: None,
                    document: SummaryDocument::Missing,
                    id: id.clone(),
                    node_id,
                });
            }
            PresentationMutation::CompactionSummary {
                id,
                text,
                tokens,
                annotation,
            } => {
                let price = tokens.map_or(CompactionPrice::Unknown, CompactionPrice::Summary);
                if let Some(start) = self.pending_compaction_start.as_mut() {
                    if !id.is_empty() && start.id == *id {
                        start.annotation = annotation.clone();
                        start.document = match text {
                            Some(text) => SummaryDocument::Text(text.clone()),
                            None if event
                                .payload
                                .get("summary")
                                .is_none_or(serde_json::Value::is_array) =>
                            {
                                SummaryDocument::Missing
                            }
                            None => SummaryDocument::Unavailable,
                        };
                        if let Some(index) = self.node_index.get(&start.node_id) {
                            let node = &mut self.nodes[*index];
                            node.time = node.time.or(event.time);
                            node.price = price;
                        }
                    } else if matches!(start.document, SummaryDocument::Missing) {
                        start.document = SummaryDocument::Unavailable;
                    }
                } else {
                    self.pending_compaction_summary = Some(PendingCompactionSummary {
                        id: id.clone(),
                        time: event.time,
                        annotation: annotation.clone(),
                        price,
                    });
                }
            }
            PresentationMutation::CompactionEnd { id, error } => {
                // settle the lifecycle. A matching pending start settles
                // its "压缩中…" marker in place; a summary annotation that no
                // replace consumed (failure / orphan, per the contract) merges
                // into the marker body so the metadata stays visible in the
                // Viewer without a separate summary row.
                if let Some(pending) = self
                    .pending_compaction_start
                    .take_if(|pending| pending.id == *id)
                {
                    if let Some(index) = self.node_index.get(&pending.node_id) {
                        let node = &mut self.nodes[*index];
                        node.time = node.time.or(event.time);
                        if let Some(err) = error {
                            node.minimal_marker_rows
                                .get_or_insert_with(Vec::new)
                                .push((event.seq, tw!(k::FS_MINIMAL_FAILED, "err" => err)));
                        } else {
                            node.summary = pending.document;
                        }
                    }
                    self.settle_compaction_marker(
                        pending.node_id,
                        match error {
                            Some(err) => CompactionOutcome::Failed(err.clone()),
                            None => CompactionOutcome::Succeeded,
                        },
                        pending.annotation,
                    );
                } else {
                    // Orphan end (no pending start, or id mismatch): the
                    // lifecycle is broken as seen from this log; the honest
                    // marker is "压缩中断（未完成）". An unrelated still-open
                    // start stays registered — its own end (or the end-seed /
                    // log tail) resolves it.
                    let annotation = adjacent_meter.and_then(|summary| summary.annotation);
                    let orphan_node_id = self.push_compaction_marker(
                        event,
                        tr(k::FS_COMPACTION_INTERRUPTED),
                        "",
                        true,
                        None,
                        None,
                    );
                    if let Some(annotation) = annotation {
                        if let Some(node) =
                            self.nodes.iter_mut().find(|node| node.id == orphan_node_id)
                        {
                            node.body = annotation;
                            (node.body_lines, node.body_cells) = body_metrics(&node.body);
                            node.version += 1;
                        }
                        self.invalidate(orphan_node_id);
                    }
                }
            }
            PresentationMutation::CompactionPrune { tokens } => {
                // the prune is the metering event of the surface replace
                // that immediately follows (official shadow-price protocol:
                // "the replacement MUST be appended synchronously right after
                // this event"), so its price rides that replace marker's meta
                // line instead of a separate row.
                let annotation =
                    tokens.map(|n| tw!(k::FS_PRUNED, "n" => crate::tui::format_tokens_short(n)));
                self.pending_compaction_summary = Some(PendingCompactionSummary {
                    id: String::new(),
                    time: event.time,
                    annotation,
                    price: CompactionPrice::Prune(*tokens),
                });
            }
            PresentationMutation::ImageOffload { targets } => {
                // host-facts: one dim marker row per target (the read-only
                // budget fact). Title = first target's segment (or the bare
                // label when the payload had none); body repeats every target
                // so the Viewer keeps the complete record. The marker renders
                // like the other dim rows — never conversation content.
                let title = if targets.is_empty() {
                    tr(k::FS_IMAGE_OFFLOADED).to_string()
                } else {
                    format!("{} · {}", tr(k::FS_IMAGE_OFFLOADED), targets[0].label())
                };
                let rows: Vec<_> = targets
                    .iter()
                    .map(|target| format!("{} · {}", tr(k::FS_IMAGE_OFFLOADED), target.label()))
                    .collect();
                let body = rows.join("\n");
                let marker = self.push_node(
                    event.seq,
                    FullscreenNodeKind::Marker,
                    &title,
                    &body,
                    false,
                    false,
                    true,
                    false,
                    false,
                    None,
                );
                if let Some(node) = self.nodes.last_mut().filter(|node| node.id == marker) {
                    node.minimal_marker_rows =
                        Some(rows.into_iter().map(|text| (event.seq, text)).collect());
                }
            }
            PresentationMutation::RequestHeaderChange { provider, model } => {
                // dim meta row "模型/配置变更 → <provider/model>".
                self.push_route_marker(
                    event.seq,
                    &tw!(k::FS_HEADER_CHANGE, "route" => format!("{provider}/{model}")),
                );
            }
            PresentationMutation::RequestContext {
                provider,
                model,
                context_window,
            } => {
                // dim meta row "路由 → <provider/model> · ctx <contextWindow>".
                // 缺失段隐藏：absent segments render nothing — a payload with
                // NEITHER provider nor model has no route segment at all, so
                // the row itself is skipped (the degenerate "路由 → /" was a
                // rendering defect); contextWindow hiding is unchanged.
                if !provider.is_empty() || !model.is_empty() {
                    let route = match (provider.is_empty(), model.is_empty()) {
                        (false, false) => format!("{provider}/{model}"),
                        (false, true) => provider.clone(),
                        (true, false) => model.clone(),
                        (true, true) => unreachable!("guarded above"),
                    };
                    let mut title = tw!(k::FS_ROUTE, "route" => route);
                    if let Some(ctx) = context_window {
                        title.push_str(&format!(" · ctx {ctx}"));
                    }
                    self.push_route_marker(event.seq, &title);
                }
            }
            PresentationMutation::SessionEndSeed => {
                // any still-pending compaction start becomes
                // "压缩中断（未完成）" — the official end-seed semantics judge
                // an unmatched open bracket as belonging to an already-ended
                // lifecycle. (Live streams normally never see end-seed; the
                // log-tail case is resolved by
                // [`PresentationModel::resolve_replay_tail_orphans`] at the
                // end of the replayed initial batch.)
                if let Some(index) = self
                    .pending_compaction_start
                    .as_ref()
                    .and_then(|pending| self.node_index.get(&pending.node_id))
                {
                    self.nodes[*index]
                        .minimal_marker_rows
                        .get_or_insert_with(Vec::new)
                        .push((event.seq, tr(k::FS_MINIMAL_INTERRUPTED).into()));
                }
                self.settle_pending_compaction_orphan();
            }
            PresentationMutation::Generic { title, body } => {
                self.push_node(
                    event.seq,
                    FullscreenNodeKind::Generic,
                    title,
                    body,
                    readable_payload_text(&event.payload).is_none(),
                    false,
                    true,
                    false,
                    false,
                    None,
                );
            }
        }
        applied.finalized_tool_ids = finalized_tool_ids;
        self.keep_following_after_growth();
        applied
    }

    /// append the one-time branch-source notice after the replay
    /// batch. The text is derived from the immutable header lineage the
    /// `chat_start` control already carries; this is presentation-only and
    /// never a Session Log write, so reopening the session cannot repeat it.
    pub(crate) fn push_branch_notice(&mut self, text: &str) -> u64 {
        let seq = self.nodes.last().map_or(0, |node| node.seq);
        let selected = self.selected_id;
        let id = self.push_node(
            seq,
            FullscreenNodeKind::Meta,
            text,
            "",
            false,
            false,
            true,
            false,
            false,
            None,
        );
        // The source row is a session-origin fact, not tunable decoration:
        // tie its visibility to the locked `user` display item so a preset that
        // hides context injection can never silently drop it.
        if let Some(&node_idx) = self.node_index.get(&id) {
            self.nodes[node_idx].display_item = Some("user".into());
        }
        // A branch notice is context, not a message: it must not steal the
        // follow selection from the user's last message.
        self.selected_id = selected;
        id
    }

    // Both display-hinted and legacy hooks retain their original debug nodes.
    // An invocation can bridge a run only when its own check passes before
    // the next operation. No decision is inferred from the display text.
    fn internal_group_boundary(&mut self, event: &PresentationEvent, paired: bool) -> bool {
        match event.kind.as_str() {
            "hook/invoked" | "hook/result" => !self.fold_group_hook(event),
            "plugin:timeline/tree" => !paired,
            _ => false,
        }
    }

    fn fold_group_hook(&mut self, event: &PresentationEvent) -> bool {
        let payload = &event.payload;
        let (Some(turn), Some(point), Some(handler)) = (
            payload.get("turn").and_then(|v| v.as_u64()),
            payload.get("point").and_then(|v| v.as_str()),
            payload.get("handlerId").and_then(|v| v.as_str()),
        ) else {
            return false;
        };
        if self.turn_scope_turn != Some(turn)
            || point.trim().is_empty()
            || handler.trim().is_empty()
        {
            return false;
        }
        let key = (point.to_owned(), handler.to_owned());
        if event.kind == "hook/invoked" {
            return self.pending_group_hooks.insert(key);
        }
        payload.get("decision").and_then(|v| v.as_str()) == Some("pass")
            && payload.get("exitCode").and_then(|v| v.as_i64()) == Some(0)
            && self.pending_group_hooks.remove(&key)
    }

    pub fn break_tool_group(&mut self) {
        self.pending_group_hooks.clear();
        self.tool_group_epoch = self.tool_group_epoch.saturating_add(1);
    }

    fn rebuild_execution_region(&mut self, node_id: u64) {
        if self.history_fold_active {
            return;
        }
        let Some(index) = self.node_index.get(&node_id).copied() else {
            return;
        };
        // Job updates cannot change the action counts of a still-grouped call.
        // Activity is painted from live facts, independent of the cached header.
        if self.entry_index.get(&node_id).is_some_and(|&idx| {
            self.entries[idx].group_type_counts.is_some() && self.is_run_member(index)
        }) {
            return;
        }
        self.rebuild_run_region(index);
    }

    fn open_turn_scope(&mut self, turn: Option<u64>) {
        self.turn_scope_counter += 1;
        self.turn_scope_turn = turn;
        self.turn_scope_closed = false;
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn push_node(
        &mut self,
        seq: u32,
        kind: FullscreenNodeKind,
        title: &str,
        body: &str,
        collapsed: bool,
        foldable: bool,
        settled: bool,
        failed: bool,
        aggregatable: bool,
        call_id: Option<String>,
    ) -> u64 {
        self.push_node_with(
            seq,
            kind,
            title,
            body,
            collapsed,
            foldable,
            settled,
            failed,
            aggregatable,
            call_id,
            None,
            false,
            None,
            None,
        )
    }

    /// settle the pending "压缩中…" marker node in place. The pending
    /// start slot is taken by the caller; this only rewrites the node.
    pub(crate) fn settle_compaction_marker(
        &mut self,
        node_id: u64,
        outcome: CompactionOutcome,
        annotation: Option<String>,
    ) {
        if let Some(node) = self.nodes.iter_mut().find(|node| node.id == node_id) {
            match outcome {
                CompactionOutcome::Failed(err) => {
                    node.title = Arc::from(tw!(k::FS_COMPACTION_FAILED, "err" => err));
                    node.failed = true;
                }
                CompactionOutcome::Succeeded => {
                    // A replace already settled the title; only a lifecycle
                    // that ended without one needs the success title here.
                    if node.title.as_ref() == tr(k::FS_COMPACTING) {
                        node.title = Arc::from(tr(k::FS_COMPACTED_TITLE));
                        node.body = tr(k::FS_COMPACTED_BODY).into();
                        (node.body_lines, node.body_cells) = body_metrics(&node.body);
                    }
                }
                CompactionOutcome::Orphaned => {
                    node.title = Arc::from(tr(k::FS_COMPACTION_INTERRUPTED));
                    node.failed = true;
                }
            }
            if matches!(node.summary, SummaryDocument::Text(_)) {
                if annotation.is_some() {
                    node.compaction_meta = annotation;
                }
                node.body.clear();
                (node.body_lines, node.body_cells) = body_metrics(&node.body);
            } else if let Some(annotation) = annotation {
                node.body = annotation;
                (node.body_lines, node.body_cells) = body_metrics(&node.body);
            }
            node.version += 1;
        }
        self.invalidate(node_id);
    }

    /// resolve a still-open `compaction/start` as orphaned
    /// ("压缩中断（未完成）"), merging any unconsumed summary annotation into
    /// the marker body. Shared by the `session/end-seed` mutation and the
    /// replay-tail resolution.
    pub(crate) fn settle_pending_compaction_orphan(&mut self) {
        self.pending_compaction_summary = None;
        if let Some(pending) = self.pending_compaction_start.take() {
            self.settle_compaction_marker(
                pending.node_id,
                CompactionOutcome::Orphaned,
                pending.annotation,
            );
        }
    }

    /// replay-tail orphan resolution. Called once when the replayed
    /// initial-event batch ends (the `chat_start` control): a
    /// `compaction/start` whose matching `compaction/end` is nowhere in the
    /// log belongs to an already-ended lifecycle (the official end-seed
    /// semantics; a crashed session leaves no end-seed, so the log tail is
    /// the equivalent authority). Live sessions never call this mid-stream —
    /// an in-flight compaction stays "压缩中…" until its real end arrives.
    pub fn resolve_replay_tail_orphans(&mut self) {
        self.settle_pending_compaction_orphan();
    }

    /// replay-tail orphan resolution gated on
    /// the replayed log prefix being KNOWN COMPLETE. `run_tui` passes
    /// `replay_complete` = no open resync barrier and no parked (deferred)
    /// events. A replay batch that ends with the tail withheld (ingress
    /// overflow / seq gap, host snapshot still pending) parks the resolution
    /// here instead of judging a still-open `compaction/start` from a
    /// truncated log; it then fires exactly once after the covering snapshot
    /// suffix has been applied — or never, if the tail never becomes
    /// authoritative. Live sessions never reach this (no replay controls →
    /// no call; an in-flight compaction stays "压缩中…" until its real end).
    pub fn resolve_replay_tail_orphans_gated(&mut self, replay_complete: bool) {
        if !replay_complete {
            self.replay_tail_orphan_owed = true;
            return;
        }
        self.settle_pending_compaction_orphan();
        self.replay_tail_orphan_owed = false;
    }

    /// whether a replay-tail orphan resolution is still parked because
    /// the replayed prefix was incomplete (see
    /// [`Self::resolve_replay_tail_orphans_gated`]).
    pub fn replay_tail_orphan_owed(&self) -> bool {
        self.replay_tail_orphan_owed
    }

    /// host-facts (MAJOR-1 fix): apply the read-only placeholder
    /// update for a user message whose images were offloaded after the bubble
    /// was already projected (live path; a pre-seeded replay fold marks
    /// inline). Updates the EXISTING User node for that seq in place — never
    /// a second bubble (a user_message re-delivery would append). Unknown
    /// seqs fail open as a fresh User node (the update must never lose the
    /// text). No follow/anchor reset: this is derived presentation, not a
    /// human turn boundary.
    ///
    /// returns whether the node model actually changed — the caller marks
    /// the fold non-stashable on a real edit, because the new body came from a
    /// control frame and the durable watermark did not move.
    pub(crate) fn apply_user_update(&mut self, target_seq: u32, text: &str) -> bool {
        let foldable = crate::fullscreen::user_prompt_is_foldable(text);
        let collapsed = foldable && !self.standard_timeline();
        if let Some(node) = self
            .nodes
            .iter_mut()
            .find(|node| node.kind == FullscreenNodeKind::User && node.seq == target_seq)
        {
            if node.body == text && !node.user_text_only {
                return false;
            }
            node.user_text_only = false;
            node.foldable = foldable;
            node.collapsed = if node.fold_touched {
                foldable && node.collapsed
            } else {
                collapsed
            };
            node.body = text.to_string();
            (node.body_lines, node.body_cells) = body_metrics(&node.body);
            node.version += 1;
            let id = node.id;
            self.invalidate(id);
            return true;
        } else {
            self.push_node_with(
                target_seq,
                FullscreenNodeKind::User,
                "You",
                text,
                collapsed,
                foldable,
                true,
                false,
                false,
                None,
                None,
                false,
                None,
                None,
            );
            return true;
        }
    }

    /// fold one `job_output` control batch into the ONE primary execution
    /// node selected by the durable job/call relation. Never a node per batch:
    ///
    /// - relation known and its tool/shell node exists → the batch becomes part
    ///   of that execution's retained observer source (Viewer detail; never
    ///   inlined beside a canonical result);
    /// - no durable registration (the host warns and continues) → the batch
    ///   immediately creates the honest UNKNOWN-RELATION task node from its
    ///   real jobId/label/kind/owner. Nothing is hidden in a buffer and no
    ///   status is invented;
    /// - every path is fenced by the real owner BEFORE any mutation.
    pub(crate) fn apply_job_output(&mut self, batch: &crate::work_surfaces::JobOutputBatch) {
        let job_id = batch.job_id.clone();
        // inherited (copied parent history) never accepts live batches: the
        // original owner differs from the current session, and copied ownership
        // transfers no execution controls.
        if let Some(owner) = self
            .job_facts
            .get(&job_id)
            .and_then(|fact| fact.owner.as_deref())
            && self
                .session_id
                .as_deref()
                .is_some_and(|current| current != owner)
        {
            return;
        }
        // fence BEFORE any node/index/body mutation. The durable
        // registration's owner is authoritative; without one, only the current
        // session may feed a live batch (inherited parent history never does).
        let Some(expected_owner) = self
            .job_facts
            .get(&job_id)
            .and_then(|fact| fact.owner.clone())
            .or_else(|| self.session_id.clone())
        else {
            return;
        };
        if let Some(owner) = batch.job_owner.as_deref()
            && owner != expected_owner
        {
            return;
        }
        let node_id = match self
            .job_nodes
            .get(&job_id)
            .copied()
            .filter(|id| self.node_index.contains_key(id))
        {
            Some(id) => id,
            None => {
                self.ensure_job_task_node(&job_id, &batch.job_label, batch.job_owner.as_deref())
            }
        };
        self.apply_batch_to_node(node_id, batch);
        self.refresh_execution_node(node_id);
        self.rebuild_execution_region(node_id);
        self.keep_following_after_growth();
    }

    /// apply one durable `job/registered` or `job/settled` fact. The
    /// relation is by exact `toolCall.callId` plus the real **registration**
    /// log interval (`call_seq < registered_seq < result_seq`), never by the
    /// newest call and never by the later settlement/update seq.
    pub(crate) fn apply_job_fact(
        &mut self,
        mut fact: crate::work_surfaces::JobFact,
        seq: u32,
        _time: Option<f64>,
        settled: bool,
    ) {
        let job_id = fact.job_id.clone();
        if settled {
            fact.settled_seq = Some(seq);
        } else {
            fact.registered_seq = Some(seq);
        }
        // A registration and its settlement are two coordinates of ONE fact
        // (and either can arrive first on a reordered path). Merge instead of
        // replacing, so a late settlement cannot erase the registration proof
        // and a late registration cannot erase terminal fields.
        let merged = match self.job_facts.get(&job_id).cloned() {
            Some(mut existing) => {
                existing.merge_from(fact);
                existing
            }
            None => fact,
        };
        self.job_facts.insert(job_id.clone(), merged.clone());
        // A durable settlement supersedes the observer-carried terminal facts.
        if merged.is_terminal() {
            self.observed_settlements.remove(&job_id);
        }
        let known_node = self
            .job_nodes
            .get(&job_id)
            .copied()
            .filter(|id| self.node_index.contains_key(id));
        if let Some(node_id) = known_node {
            // Update the currently attached node in place (tool/shell execution
            // or the honest provisional task node).
            self.link_job_to_node(&job_id, node_id, &merged);
            self.refresh_execution_node(node_id);
            self.rebuild_execution_region(node_id);
        }
        // A provisional task node whose fact now proves an exact call interval
        // is merged into that ONE execution in place.
        self.reconcile_jobs();
        // A job with no proven occurrence is still a real visible fact. The
        // honest unknown-relation task node is created immediately; a later
        // exact interval proof merges it into the execution in place.
        if !self.job_nodes.contains_key(&job_id) {
            let node_id =
                self.ensure_job_task_node(&job_id, &merged.label, merged.owner.as_deref());
            self.link_job_to_node(&job_id, node_id, &merged);
            self.refresh_execution_node(node_id);
        }
    }

    /// Replaces the execution rows' live running/stopping state from an
    /// accepted work-surface snapshot.
    pub(crate) fn apply_live_job_snapshot(&mut self, jobs: &[crate::work_surfaces::JobSnapshot]) {
        let mut next: HashMap<String, LiveJobState> = HashMap::new();
        for job in jobs {
            if !matches!(job.status.as_str(), "running" | "stopping") {
                continue;
            }
            next.insert(
                job.id.clone(),
                LiveJobState {
                    status: job.status.clone(),
                    label: (!job.label.is_empty()).then(|| job.label.clone()),
                    started_at: job.started_at.as_ref().and_then(|value| value.as_f64()),
                },
            );
        }
        if next == self.live_job_states {
            return;
        }
        let mut affected: HashSet<u64> = HashSet::new();
        for job_id in self.live_job_states.keys().chain(next.keys()) {
            if let Some(node_id) = self.job_nodes.get(job_id.as_str()).copied() {
                affected.insert(node_id);
            }
        }
        self.live_job_states = next;
        // Live job state is never persisted (PureHistory omits it) and binds to
        // execution-node display, so any running/stopping transition taints the
        // fold until an authoritative durable rebuild clears the marker. Marking
        // on the transition — not only on refreshed nodes — also covers a
        // snapshot retained before its registration: a later durable node
        // creation reads this map and would otherwise stamp live-only state
        // into a stashable prefix.
        if !affected.is_empty() || !self.live_job_states.is_empty() {
            self.mark_transient_touched();
        }
        // A snapshot that arrives before its call/registration is retained by
        // job id: the later node creation/refresh reads this map.
        for node_id in affected {
            self.refresh_execution_node(node_id);
            self.rebuild_execution_region(node_id);
        }
    }

    /// attach every durable job fact to the ONE occurrence proven by the
    /// real registration interval. A fact is linked only when exactly one
    /// occurrence proves it; zero/several or a missing registration coordinate
    /// keep the relation explicitly unknown. A provisional task node is merged
    /// into the proven execution in place.
    pub(crate) fn reconcile_jobs(&mut self) {
        let job_ids: Vec<String> = self.job_facts.keys().cloned().collect();
        let mut links: Vec<(String, u64, crate::work_surfaces::JobFact)> = Vec::new();
        for job_id in job_ids {
            let Some(fact) = self.job_facts.get(&job_id).cloned() else {
                continue;
            };
            let Some(call_id) = fact.call_id.as_deref() else {
                continue;
            };
            // Only the registration append proves the occurrence interval.
            // A settlement/update seq is a different coordinate and must not
            // become a late join proof.
            let Some(registered_seq) = fact.registered_seq else {
                continue;
            };
            if let Some(&node_id) = self.job_nodes.get(&job_id)
                && self.nodes.iter().any(|node| {
                    node.id == node_id
                        && matches!(
                            node.kind,
                            FullscreenNodeKind::Tool | FullscreenNodeKind::Shell
                        )
                })
            {
                // Already attached to a witnessed execution.
                continue;
            }
            let proven: Vec<u64> = self
                .nodes
                .iter()
                .filter(|node| node.kind == FullscreenNodeKind::Tool)
                .filter_map(|node| {
                    let track = node.execution.as_deref()?;
                    if track.call_id.as_deref() != Some(call_id) {
                        return None;
                    }
                    // The occurrence identity is the actual log interval:
                    // the call must have been witnessed before the
                    // registration, and the registration must precede the
                    // result when a result exists. A one-candidate id match
                    // without this proof is not a join.
                    let after_call = track
                        .call_seq
                        .is_some_and(|call_seq| call_seq < registered_seq);
                    let before_result = track
                        .result_seq
                        .is_none_or(|result| registered_seq < result);
                    (after_call && before_result).then_some(node.id)
                })
                .collect();
            if proven.len() == 1 {
                links.push((job_id, proven[0], fact));
            }
        }
        for (job_id, node_id, fact) in links {
            self.link_job_to_node(&job_id, node_id, &fact);
            self.refresh_execution_node(node_id);
        }
    }

    /// One owner for the merge-before-association rule shared by the live
    /// Shell receipt and the durable job-fact path. A provisional `JobOutput`
    /// may own the job mapping first; merge it into the primary node before
    /// making that node authoritative. Idempotent when already bound.
    fn bind_job_node(&mut self, job_id: &str, node_id: u64) {
        if let Some(previous) = self.job_nodes.get(job_id).copied()
            && previous != node_id
            && self.node_index.contains_key(&previous)
        {
            self.merge_execution_into(previous, node_id);
        }
        self.job_nodes.insert(job_id.to_string(), node_id);
    }

    /// a manual-shell execution fact named a real background job. Link the
    /// job to that ONE Shell node (never a model tool card); a later durable
    /// registration/observer batch then updates the same node.
    pub(crate) fn link_shell_job(
        &mut self,
        job_id: &str,
        node_id: u64,
        time: Option<f64>,
        record_has_output: bool,
    ) {
        if !self.node_index.contains_key(&node_id) {
            return;
        }
        if let Some(node) = self.nodes.iter_mut().find(|node| node.id == node_id) {
            let track = node
                .execution
                .get_or_insert_with(|| Box::new(ExecutionTrack::new(JobAssociation::Shell)));
            if track.base_body.is_none() {
                track.base_body = Some(node.body.clone());
            }
            // A receipt that carries actual stdout/stderr is the canonical
            // source for the bytes it already captured; a bare background start
            // receipt carries no command output, so the job stream is the
            // output and must render.
            if record_has_output {
                if !track.canonical_ready {
                    track.canonical_ready = true;
                    track.canonical_at = time;
                }
            } else {
                track.canonical_ready = false;
            }
        }
        self.bind_job_node(job_id, node_id);
        if let Some(fact) = self.job_facts.get(job_id).cloned() {
            self.link_job_to_node(job_id, node_id, &fact);
        }
        self.refresh_execution_node(node_id);
    }

    /// create the ONE standalone task node for a real job execution that
    /// has no witnessed tool/shell node. Keyed by the real jobId; the exact
    /// `toolCall.callId`/`rootCallId` stay recorded so different child
    /// invocations under one root remain distinguishable.
    fn ensure_job_task_node(&mut self, job_id: &str, label_hint: &str, owner: Option<&str>) -> u64 {
        if let Some(id) = self.job_nodes.get(job_id).copied()
            && self.node_index.contains_key(&id)
        {
            return id;
        }
        let fact = self.job_facts.get(job_id).cloned();
        let label = fact
            .as_ref()
            .map(|fact| fact.label.clone())
            .filter(|label| !label.is_empty())
            .or_else(|| (!label_hint.is_empty()).then(|| label_hint.to_string()))
            .unwrap_or_else(|| job_id.to_string());
        let id = self.push_node(
            u32::MAX,
            FullscreenNodeKind::JobOutput,
            &label,
            "",
            true,
            true,
            false,
            false,
            false,
            None,
        );
        if let Some(node) = self.nodes.iter_mut().find(|node| node.id == id) {
            let mut track = ExecutionTrack::new(JobAssociation::Task);
            track.job_ids.push(job_id.to_string());
            track.label = Some(label.clone());
            track.call_id = fact.as_ref().and_then(|fact| fact.call_id.clone());
            track.root_call_id = fact.as_ref().and_then(|fact| fact.root_call_id.clone());
            let owner = fact
                .as_ref()
                .and_then(|fact| fact.owner.clone())
                .or_else(|| owner.map(str::to_string));
            if let Some(owner) = owner {
                if self
                    .session_id
                    .as_deref()
                    .is_some_and(|current| current != owner)
                {
                    track.inherited = true;
                }
                track.owners.push(owner);
            }
            node.execution = Some(Box::new(track));
        }
        self.job_nodes.insert(job_id.to_string(), id);
        id
    }

    /// link one durable job fact to its primary node. Idempotent. If the
    /// job is still visible as a standalone task node, merge that node into
    /// this one so the execution keeps exactly ONE primary node.
    fn link_job_to_node(
        &mut self,
        job_id: &str,
        node_id: u64,
        fact: &crate::work_surfaces::JobFact,
    ) {
        self.bind_job_node(job_id, node_id);
        let session_id = self.session_id.clone();
        if let Some(node) = self.nodes.iter_mut().find(|node| node.id == node_id) {
            let association = match node.kind {
                FullscreenNodeKind::Tool => JobAssociation::Call,
                FullscreenNodeKind::Shell => JobAssociation::Shell,
                _ => JobAssociation::Task,
            };
            let track = node
                .execution
                .get_or_insert_with(|| Box::new(ExecutionTrack::new(association)));
            if !track.job_ids.iter().any(|id| id == job_id) {
                track.job_ids.push(job_id.to_string());
            }
            if let Some(owner) = fact.owner.as_ref()
                && !track.owners.iter().any(|seen| seen == owner)
            {
                track.owners.push(owner.clone());
            }
            if track.call_id.is_none() {
                track.call_id = fact.call_id.clone();
            }
            if track.root_call_id.is_none() {
                track.root_call_id = fact.root_call_id.clone();
            }
            if track.label.is_none() && !fact.label.is_empty() {
                track.label = Some(fact.label.clone());
            }
            let inherited = matches!(
                (session_id.as_deref(), fact.owner.as_deref()),
                (Some(current), Some(owner)) if current != owner
            );
            if inherited {
                track.inherited = true;
            }
            node.version += 1;
        }
    }

    /// fold a standalone task node's execution facts into the primary
    /// tool/shell node that later proved the same exact execution, then remove
    /// the now-duplicate node (one execution = one primary node). Retained
    /// chunks/coordinates move with the facts; no text dedup happens.
    fn merge_execution_into(&mut self, from_id: u64, into_id: u64) {
        if from_id == into_id || !self.node_index.contains_key(&from_id) {
            return;
        }
        let Some(from_index) = self.node_index.get(&from_id).copied() else {
            return;
        };
        let Some(mut src) = self.nodes[from_index].execution.take() else {
            return;
        };
        let Some(into_index) = self.node_index.get(&into_id).copied() else {
            self.nodes[from_index].execution = Some(src);
            return;
        };
        if let Some(dst) = self.nodes[into_index].execution.as_deref_mut() {
            for job in src.job_ids.drain(..) {
                if !dst.job_ids.iter().any(|seen| *seen == job) {
                    dst.job_ids.push(job);
                }
            }
            for owner in src.owners.drain(..) {
                if !dst.owners.iter().any(|seen| *seen == owner) {
                    dst.owners.push(owner);
                }
            }
            for job in src.observed.jobs.drain(..) {
                if let Some(existing) = dst
                    .observed
                    .jobs
                    .iter_mut()
                    .find(|seen| seen.job_id == job.job_id)
                {
                    for chunk in job.chunks {
                        if !existing.chunks.iter().any(|seen| seen == &chunk) {
                            existing.chunks.push(chunk);
                        }
                    }
                    for channel in job.channels {
                        if !existing.channels.contains(&channel) {
                            existing.channels.push(channel);
                        }
                    }
                    existing.lossy |= job.lossy;
                    existing.truncated_head |= job.truncated_head;
                    for path in job.spill_paths {
                        if !existing.spill_paths.contains(&path) {
                            existing.spill_paths.push(path);
                        }
                    }
                } else {
                    dst.observed.jobs.push(job);
                }
            }
            // The canonical source always moves with the facts: a result-first
            // node's body must never be lost by the merge.
            if dst.base_body.is_none() {
                dst.base_body = src.base_body.take();
            }
            if !dst.canonical_ready && src.canonical_ready {
                dst.canonical_ready = true;
                dst.canonical_at = src.canonical_at;
                dst.result_seq = src.result_seq;
                dst.terminal_result_card = src.terminal_result_card;
            }
            if dst.call_id.is_none() {
                dst.call_id = src.call_id.take();
            }
            if dst.root_call_id.is_none() {
                dst.root_call_id = src.root_call_id.take();
            }
            if dst.turn.is_none() {
                dst.turn = src.turn;
                dst.step = src.step;
            }
            if dst.label.is_none() {
                dst.label = src.label.take();
            }
            dst.inherited |= src.inherited;
            self.nodes[into_index].version += 1;
        } else {
            self.nodes[into_index].execution = Some(src);
        }
        // Repoint every job that still names the removed task node.
        for value in self.job_nodes.values_mut() {
            if *value == from_id {
                *value = into_id;
            }
        }
        // A Viewer open on the provisional node follows the same execution to
        // the primary node: keep its scroll/read anchor and force the cached
        // rows to rebuild from the live identity.
        if let Some(viewer) = self.viewer.as_mut() {
            if viewer.source_id == from_id || viewer.node_id == from_id {
                viewer.source_id = into_id;
                viewer.node_id = into_id;
                viewer.invalidate_layout();
            }
        }
        let was_selected = self.selected_id == Some(from_id);
        self.remove_node(from_id);
        if was_selected {
            // The same execution now lives on the primary node; keep the
            // reader's selection instead of dropping it with the duplicate.
            self.selected_id = Some(into_id);
        }
        self.refresh_execution_node(into_id);
    }

    /// remove one presentation node and rebuild the derived indexes. Only
    /// used to collapse a duplicate standalone task node after a late exact
    /// relation; never deletes retained raw facts (they move first).
    fn remove_node(&mut self, id: u64) {
        let Some(index) = self.node_index.get(&id).copied() else {
            return;
        };
        self.nodes.remove(index);
        self.rebuild_node_indexes();
        self.cache.clear();
        self.cached_ids.clear();
        if self.selected_id == Some(id) {
            self.selected_id = None;
        }
        self.rebuild_projection();
    }

    /// Rebuild every id-keyed index from the node list. Only node removal (a
    /// job-merge collapse) shifts positions; ordinary appends stay O(1).
    pub(crate) fn rebuild_node_indexes(&mut self) {
        self.node_index.clear();
        self.call_candidates.clear();
        self.unsettled_tools.clear();
        self.seq_nodes.clear();
        self.node_index.reserve(self.nodes.len());
        self.entry_index.reserve(self.nodes.len());
        for (index, node) in self.nodes.iter().enumerate() {
            self.node_index.insert(node.id, index);
            self.seq_nodes.entry(node.seq).or_default().push(index);
            if let Some(call_id) = node.call_id.as_deref()
                && !call_id.is_empty()
            {
                self.call_candidates
                    .entry(call_id.to_string())
                    .or_default()
                    .push(index);
            }
            if node.kind == FullscreenNodeKind::Tool && !node.settled {
                self.unsettled_tools.push(node.id);
            }
        }
    }

    /// append one observer batch to an execution node's retained source.
    /// Coordinates and completeness flags are per real job; no arrival-order
    /// index is kept, so a delayed flush can never be sliced into the wrong
    /// boundary.
    fn apply_batch_to_node(&mut self, node_id: u64, batch: &crate::work_surfaces::JobOutputBatch) {
        let session_id = self.session_id.clone();
        let job_id = batch.job_id.clone();
        let Some(node) = self.nodes.iter_mut().find(|node| node.id == node_id) else {
            return;
        };
        let association = match node.kind {
            FullscreenNodeKind::Tool => JobAssociation::Call,
            FullscreenNodeKind::Shell => JobAssociation::Shell,
            _ => JobAssociation::Task,
        };
        let track = node
            .execution
            .get_or_insert_with(|| Box::new(ExecutionTrack::new(association)));
        let inherited = matches!(
            (session_id.as_deref(), batch.job_owner.as_deref()),
            (Some(current), Some(owner)) if current != owner
        );
        if inherited {
            track.inherited = true;
        }
        if let Some(owner) = batch.job_owner.as_ref()
            && !track.owners.iter().any(|seen| seen == owner)
        {
            track.owners.push(owner.clone());
        }
        if track.label.is_none() && !batch.job_label.is_empty() {
            track.label = Some(batch.job_label.clone());
        }
        let job = track.observed.job_mut(&job_id);
        for chunk in &batch.chunks {
            if !job.chunks.iter().any(|seen| seen == chunk) {
                job.chunks.push(chunk.clone());
            }
            if let Some(channel) = chunk.channel.as_ref()
                && !job.channels.iter().any(|seen| seen == channel)
            {
                job.channels.push(channel.clone());
            }
        }
        job.lossy |= batch.lossy;
        job.truncated_head |= batch.truncated_head;
        if let Some(paths) = batch.spill_paths.as_ref() {
            for path in paths {
                if !job.spill_paths.iter().any(|seen| seen == path) {
                    job.spill_paths.push(path.clone());
                }
            }
        }
        if let Some(settled) = batch.settled.clone() {
            self.observed_settlements.insert(job_id, settled);
        }
        node.version += 1;
    }

    /// one retained-source section for a real job. Header/banners are UI
    /// chrome (rendered, never copied); lines carry verbatim producer bytes.
    fn observed_section(job: &ObservedJob) -> ExecutionSection {
        let mut banners: Vec<String> = Vec::new();
        if job.truncated_head {
            banners.push(tr(k::JOB_OUTPUT_TRIMMED).to_string());
        }
        if job.lossy {
            banners.push(tr(k::JOB_OUTPUT_LOSSY).to_string());
        }
        if !job.spill_paths.is_empty() {
            banners.push(format!(
                "{} · {}",
                tr(k::JOB_OUTPUT_SPILLED),
                job.spill_paths.join(", ")
            ));
        }
        ExecutionSection {
            header: tw!(k::FS_OBSERVED_SECTION, "job" => job.job_id.as_str()),
            key: job.job_id.clone(),
            lines: Self::observed_lines(&job.chunks),
            banners,
            trimmed: job.truncated_head,
            lossy: job.lossy,
            spill_paths: job.spill_paths.clone(),
        }
    }

    /// stitch verbatim producer bytes into logical lines. A logical line
    /// can arrive split across chunks in the same channel; `gapBefore` renders
    /// the discontinuity as chrome instead of a silent splice. The channel tag
    /// is a one-per-run display gutter (`display`), never part of `copy`.
    fn observed_lines(chunks: &[crate::work_surfaces::JobChunkDto]) -> Vec<ObservedLine> {
        fn push_piece(
            piece: &str,
            channel: &Option<String>,
            open_line: &mut bool,
            open_channel: &mut Option<Option<String>>,
            prev_row_channel: &mut Option<Option<String>>,
            lines: &mut Vec<ObservedLine>,
        ) {
            if *open_line {
                if let Some(last) = lines.last_mut() {
                    last.display.push_str(piece);
                    if let Some(copy) = last.copy.as_mut() {
                        copy.push_str(piece);
                    }
                }
                return;
            }
            let tag = if let Some(channel) = channel.as_deref() {
                if prev_row_channel
                    .as_ref()
                    .is_some_and(|prev| prev.as_deref() == Some(channel))
                {
                    String::new()
                } else {
                    format!("[{channel}] ")
                }
            } else {
                String::new()
            };
            lines.push(ObservedLine {
                display: format!("{tag}{piece}"),
                copy: Some(piece.to_string()),
                delimiter: None,
            });
            *prev_row_channel = Some(channel.clone());
            *open_channel = Some(channel.clone());
            *open_line = true;
        }

        let mut lines: Vec<ObservedLine> = Vec::new();
        let mut open_line = false;
        let mut open_channel: Option<Option<String>> = None;
        let mut prev_row_channel: Option<Option<String>> = None;
        for chunk in chunks {
            // A channel change always breaks the logical line (streams are
            // never silently spliced).
            if open_line && open_channel.as_ref() != Some(&chunk.channel) {
                open_line = false;
            }
            if chunk.gap_before {
                open_line = false;
                lines.push(ObservedLine {
                    display: tr(k::JOB_OUTPUT_GAP).to_string(),
                    copy: None,
                    delimiter: None,
                });
                prev_row_channel = None;
            }
            let mut text = chunk.text.as_str();
            loop {
                match text.find('\n') {
                    Some(position) => {
                        let raw_line = &text[..position];
                        let (line_part, delimiter) = raw_line
                            .strip_suffix('\r')
                            .map_or((raw_line, "\n"), |line| (line, "\r\n"));
                        push_piece(
                            line_part,
                            &chunk.channel,
                            &mut open_line,
                            &mut open_channel,
                            &mut prev_row_channel,
                            &mut lines,
                        );
                        if let Some(last) = lines.last_mut() {
                            last.delimiter = Some(delimiter.to_string());
                        }
                        open_line = false;
                        text = &text[position + 1..];
                        if text.is_empty() {
                            break;
                        }
                    }
                    None => {
                        if !text.is_empty() {
                            push_piece(
                                text,
                                &chunk.channel,
                                &mut open_line,
                                &mut open_channel,
                                &mut prev_row_channel,
                                &mut lines,
                            );
                        }
                        break;
                    }
                }
            }
        }
        lines
    }

    /// recompose the node's visible body/rows/sections from its retained
    /// facts. Pure presentation derivation: no new node, no collapse/selection
    /// reset, no text dedup, no arrival-order dependence.
    pub(crate) fn refresh_execution_node(&mut self, node_id: u64) {
        let Some(index) = self.node_index.get(&node_id).copied() else {
            return;
        };
        // Fast path: a tool card that already carries its presenter title and
        // canonical body, with no linked job and no retained observer facts,
        // has nothing for the recomposition below to change. The remaining
        // steps are a pure re-derivation of the same values plus a second body
        // measure — a real per-event cost on a long replay.
        //
        // It is deliberately narrow: anything abnormal (failed / denied /
        // non-zero exit), any card whose body copy comes from `view.lines`,
        // and anything with derived chrome still runs the full derivation,
        // because those paths DERIVE fields here (the failure reason, the read
        // collapse, job sections) rather than recomputing an existing one.
        let node = &self.nodes[index];
        let patch = node.settled_tool_name.as_deref() == Some("apply_patch") && node.settled;
        let expand_patch = self.expand_patch_by_default();
        let plain_result = !patch
            && node.patch_rows.is_empty()
            && node.kind == FullscreenNodeKind::Tool
            && node.execution_rows.is_empty()
            && node.execution_sections.is_empty()
            && node.promoted_job.is_none()
            && node.failure_reason.is_none()
            && !node.failed
            && !node.unfinished
            && node.settled
            && !crate::render::tool::tool_status_is_abnormal(node.view.as_ref(), node.failed)
            && node.execution.as_deref().is_some_and(|track| {
                track.canonical_ready
                    && track.job_ids.is_empty()
                    && track.observed.jobs.is_empty()
                    && track.primary_copy.is_none()
            });
        if plain_result {
            return;
        }
        // Registration order is the member order. Never let HashMap iteration
        // or a merge decide which job row/section comes first.
        let mut job_ids: Vec<String> = self.nodes[index]
            .execution
            .as_deref()
            .map(|track| track.job_ids.clone())
            .unwrap_or_default();
        job_ids.sort_by_key(|job_id| {
            (
                self.job_facts
                    .get(job_id)
                    .and_then(|fact| fact.registered_seq)
                    .unwrap_or(u32::MAX),
                job_id.clone(),
            )
        });
        let snapshots: Vec<JobSnapshot> = job_ids
            .iter()
            .filter_map(|job_id| self.job_snapshot(job_id))
            .collect();
        {
            let node = &mut self.nodes[index];
            let Some(track) = node.execution.as_deref_mut() else {
                return;
            };
            // derived aggregate: a failed member always wins over completed.
            track.status = None;
            track.detail = None;
            track.started_at = None;
            track.finished_at = None;
            if let Some(best) = snapshots
                .iter()
                .find(|snapshot| snapshot.status.as_deref() == Some("failed"))
                .or_else(|| snapshots.iter().find(|snapshot| snapshot.is_failed()))
                .or_else(|| snapshots.iter().find(|snapshot| snapshot.is_running()))
                .or_else(|| snapshots.iter().find(|snapshot| snapshot.is_terminal()))
            {
                track.status = best.status.clone();
                track.detail = best.detail.clone();
                track.started_at = best.started_at;
                track.finished_at = best.finished_at;
            }
            let job_failed = snapshots.iter().any(JobSnapshot::is_failed);
            // Member order = registration order; a job without a durable fact
            // keeps its insertion position after the ordered members.
            let order = |job_id: &str| {
                job_ids
                    .iter()
                    .position(|id| id == job_id)
                    .unwrap_or(usize::MAX)
            };
            let mut observed_jobs: Vec<&ObservedJob> = track
                .observed
                .jobs
                .iter()
                .filter(|job| job.has_retained_facts())
                .collect();
            observed_jobs.sort_by_key(|job| order(&job.job_id));
            let sections: Vec<ExecutionSection> = observed_jobs
                .into_iter()
                .map(Self::observed_section)
                .collect();
            // a real abnormal completion (host isError, or a
            // presenter-declared terminal result with a non-zero exit/signal)
            // needs the truthful short cause while collapsed. Derive it ONLY
            // from THIS execution's typed stderr observer chunks: the real
            // host reason always wins, stdout/log and display text are never
            // inspected, and absent typed stderr stays an honest absence.
            let abnormal = crate::render::tool::tool_status_is_abnormal(
                node.view.as_ref(),
                node.failed || job_failed,
            );
            if node.kind == FullscreenNodeKind::Tool && node.failure_reason.is_none() && abnormal {
                node.failure_reason = track.observed_stderr_cause(&job_ids);
            }
            let observed_line_count: u64 = sections
                .iter()
                .map(|section| {
                    section
                        .lines
                        .iter()
                        .filter(|line| line.copy.is_some())
                        .count() as u64
                })
                .sum();
            // Real channel run for the retained-output hint; never invented.
            let mut observed_channels: Vec<String> = Vec::new();
            for job in track.observed.jobs.iter() {
                for channel in &job.channels {
                    if !observed_channels.contains(channel) {
                        observed_channels.push(channel.clone());
                    }
                }
            }
            // A linked job outlived the canonical result: STATUS fact only,
            // never an output-coverage boundary.
            let outlived = track.canonical_ready.then(|| {
                snapshots
                    .iter()
                    .rev()
                    .find(|snapshot| {
                        !snapshot.is_terminal()
                            || snapshot
                                .finished_at
                                .zip(track.canonical_at)
                                .is_some_and(|(finished, canonical)| finished > canonical)
                            || snapshot
                                .settled_seq
                                .zip(track.result_seq)
                                .is_some_and(|(settled, result)| settled > result)
                    })
                    .map(|snapshot| snapshot.job_id.clone())
            });
            let outlived = outlived.flatten();
            // primary body: the canonical result, or the observer preview
            // when no canonical source exists yet (never both).
            let mut body = track.base_body.clone().unwrap_or_default();
            if !track.canonical_ready {
                let preview = sections
                    .iter()
                    .flat_map(|section| section.lines.iter())
                    .map(|line| line.display.clone())
                    .collect::<Vec<_>>()
                    .join("\n");
                match node.kind {
                    // A Tool node without a canonical result shows the observed
                    // preview instead of its call card body; a standalone task
                    // node's body IS its observed stream.
                    FullscreenNodeKind::Tool | FullscreenNodeKind::JobOutput => body = preview,
                    // The Shell block keeps its lifecycle body and appends the
                    // observed bytes: a bare background receipt has no other
                    // output source.
                    FullscreenNodeKind::Shell if !preview.is_empty() => {
                        if !body.is_empty() {
                            body.push_str("\n\n");
                        }
                        body.push_str(&preview);
                    }
                    _ => {}
                }
            }
            // The whole-block copy source for a no-canonical execution is the
            // raw observer bytes (no channel gutter, no banners). It is a
            // derived copy cache of the same sections, not a second message
            // truth. The inline body above intentionally keeps display chrome.
            let mut raw_preview = String::new();
            for line in sections.iter().flat_map(|section| section.lines.iter()) {
                if let Some(copy) = &line.copy {
                    raw_preview.push_str(copy);
                    if let Some(delimiter) = &line.delimiter {
                        raw_preview.push_str(delimiter);
                    }
                }
            }
            track.primary_copy = if track.canonical_ready || raw_preview.is_empty() {
                None
            } else if node.kind == FullscreenNodeKind::Shell {
                let mut copy = track.base_body.clone().unwrap_or_default();
                if !copy.is_empty() {
                    copy.push_str("\n\n");
                }
                copy.push_str(&raw_preview);
                Some(copy)
            } else {
                Some(raw_preview)
            };
            // chrome rows (render-only, never copied). Every non-completed
            // member status is visible, including running/stopping/unknown;
            // completed-only executions stay lightweight.
            let linked_tool = node.kind == FullscreenNodeKind::Tool;
            let has_reason = node
                .failure_reason
                .as_deref()
                .is_some_and(|reason| !reason.trim().is_empty());
            let mut rows: Vec<String> = Vec::new();
            if node.kind != FullscreenNodeKind::JobOutput {
                for snapshot in snapshots.iter().filter(|snapshot| !snapshot.is_completed()) {
                    if linked_tool {
                        // Before the result lands the action title already
                        // says running; only the matching running member row
                        // would repeat it. Stopping and unknown states remain
                        // visible. An
                        // abnormal outcome keeps its real detail row (even
                        // before the result) unless the one readable reason
                        // row owns the abnormal presentation.
                        if !node.settled
                            && matches!(snapshot.status.as_deref(), None | Some("running"))
                        {
                            continue;
                        }
                        if snapshot.is_failed() && has_reason {
                            continue;
                        }
                    }
                    let label = snapshot
                        .label
                        .clone()
                        .filter(|label| !label.is_empty())
                        .unwrap_or_else(|| snapshot.job_id.clone());
                    rows.push(Self::job_status_line(snapshot, &label));
                }
            }
            // a linked Tool's normal completion is lightweight. Its
            // exact job status/detail/identity stays on the node, in the
            // Viewer, but no fixed `Job completed ·
            // exit code · duration` row is appended for ANY linked Tool —
            // explicit background start and foreground-promoted calls alike.
            // The call's raw tool arguments are NOT interpreted here; the
            // presenter's action card is the only presentation fact used.
            //
            // The hint is a real foreground promotion: a presenter that
            // started a background job presents a generic action envelope,
            // so a terminal action card plus a durable outlived job is the
            // genuine foreground-promoted case. Everything else keeps the
            // job relation in the Viewer without claiming a move.
            let foreground_action_card = node
                .view
                .as_ref()
                .and_then(|view| view.get("card"))
                .and_then(|value| value.as_str())
                == Some("terminal");
            node.promoted_job = if node.kind == FullscreenNodeKind::JobOutput
                || (linked_tool && !foreground_action_card)
            {
                None
            } else {
                outlived.clone()
            };
            // Standalone JobOutput/Shell keep the real continuation row no
            // linked Tool gets (the Tool's settlement is lightweight above).
            if !linked_tool
                && outlived.is_some()
                && track
                    .status
                    .as_deref()
                    .is_some_and(|status| status == "completed")
            {
                let label = snapshots
                    .iter()
                    .find(|snapshot| Some(&snapshot.job_id) == outlived.as_ref())
                    .and_then(|snapshot| snapshot.label.clone())
                    .filter(|label| !label.is_empty())
                    .unwrap_or_else(|| outlived.clone().unwrap_or_default());
                if let Some(line) = Self::aggregate_status_line(track, &label)
                    && !rows.iter().any(|row| row == &line)
                {
                    rows.push(line);
                }
            }
            node.execution_status_rows = rows.len();
            let foreground_complete = linked_tool
                && track.terminal_result_card
                && node.promoted_job.is_none()
                && node.settled
                && node.result_is_error == Some(false)
                && !abnormal
                && track.status.as_deref() == Some("completed")
                && rows.is_empty();
            // a model Tool card is the ONE compact
            // action/object card; its retained observer bytes are a separate
            // Viewer source, not fixed metadata. Shell/standalone JobOutput
            // keep the folded row (read-only notification contract).
            if node.kind != FullscreenNodeKind::Tool && observed_line_count > 0 {
                if observed_channels.is_empty() {
                    rows.push(tw!(
                        k::TOOLS_BACKGROUND_OUTPUT_NO_CHANNEL,
                        "n" => observed_line_count
                    ));
                } else {
                    rows.push(tw!(
                        k::TOOLS_BACKGROUND_OUTPUT,
                        "n" => observed_line_count,
                        "channels" => observed_channels.join("/")
                    ));
                }
            } else if !sections.is_empty() {
                // Flags-only read: no retained chunks, but the real
                // truncation/loss/spill limits must not disappear. The
                // banners are already UI chrome; use them as the honest
                // visible hint (the Viewer renders the full section).
                for section in &sections {
                    if !section.banners.is_empty() {
                        let line = section.banners.join(" · ");
                        if !rows.iter().any(|row| row == &line) {
                            rows.push(line);
                        }
                    }
                }
            }
            if node.kind == FullscreenNodeKind::JobOutput {
                let label = track
                    .label
                    .clone()
                    .filter(|label| !label.is_empty())
                    .unwrap_or_else(|| node.title.to_string());
                node.title = match track.status.as_deref() {
                    Some(status) => {
                        let line = Self::aggregate_status_line(track, &label)
                            .unwrap_or_else(|| label.clone());
                        let glyph = match status {
                            "completed" => {
                                crate::status_symbols::glyph(crate::status_symbols::COMPLETED)
                            }
                            "failed" => crate::status_symbols::glyph(crate::status_symbols::FAILED),
                            "killed" | "cancelled" => {
                                crate::status_symbols::glyph(crate::status_symbols::CANCELLED)
                            }
                            "running" => crate::status_symbols::running(),
                            "stopping" => {
                                crate::status_symbols::glyph(crate::status_symbols::STOPPING)
                            }
                            "queued" => crate::status_symbols::glyph(crate::status_symbols::QUEUED),
                            _ => crate::status_symbols::glyph(crate::status_symbols::UNKNOWN),
                        };
                        Arc::from(format!("{glyph} {line}"))
                    }
                    // No reliable host status: no animation and no guessed
                    // result glyph, just the neutral unknown dot.
                    None => Arc::from(format!(
                        "{} {label}",
                        crate::status_symbols::glyph(crate::status_symbols::UNKNOWN)
                    )),
                };
                // Running/stopping never newly settles a live task node; only
                // a real terminal fact (durable or observer settlement) does.
                node.settled = snapshots.iter().any(JobSnapshot::is_terminal);
            }
            node.failed = node.failed || job_failed;
            node.body = body;
            (node.body_lines, node.body_cells) = body_metrics(&node.body);
            if patch {
                if node.failed && node.failure_reason.is_none() {
                    node.failure_reason =
                        crate::render::tool::raw_result_plain_text(node.raw_result.as_ref())
                            .as_deref()
                            .and_then(first_readable_line);
                }
                let receipt = crate::render::tool::patch_receipt(node, node.view.as_ref());
                if receipt != node.patch_rows {
                    node.patch_rows = receipt;
                    node.reset_patch_preview(expand_patch);
                }
            } else {
                node.patch_rows.clear();
                node.patch_open = None;
            }
            node.output_hints_only = !patch && foreground_complete && !rows.is_empty();
            node.execution_rows = rows;
            node.execution_sections = sections;
            node.version += 1;
        }
        self.invalidate(node_id);
    }

    /// the aggregate status/detail line from the track's derived cache.
    fn aggregate_status_line(track: &ExecutionTrack, label: &str) -> Option<String> {
        let status = track.status.as_deref()?;
        let snapshot = JobSnapshot {
            job_id: String::new(),
            label: None,
            status: Some(status.to_string()),
            terminal: !matches!(status, "running" | "stopping"),
            detail: track.detail.clone(),
            started_at: track.started_at,
            finished_at: track.finished_at,
            settled_seq: None,
        };
        Some(Self::job_status_line(&snapshot, label))
    }

    /// one honest status line from a real job's durable facts. `completed`
    /// is a producer outcome, never proof of exit code 0; an unknown status
    /// stays verbatim.
    fn job_status_line(snapshot: &JobSnapshot, label: &str) -> String {
        let mut line = match snapshot.status.as_deref() {
            Some("completed") => tw!(k::JOB_OUTPUT_DONE, "label" => label),
            Some("killed") => tw!(k::JOB_OUTPUT_KILLED, "label" => label),
            Some("failed") => tw!(k::JOB_OUTPUT_FAILED, "label" => label),
            Some("running") => tw!(k::JOB_OUTPUT_RUNNING, "label" => label),
            Some("stopping") => tw!(k::JOB_OUTPUT_STOPPING, "label" => label),
            Some(other) => format!("{other} · {label}"),
            None => label.to_string(),
        };
        if let Some(detail) = &snapshot.detail {
            line.push_str(&format!(" · {detail}"));
        }
        if let (Some(started), Some(finished)) = (snapshot.started_at, snapshot.finished_at)
            && finished >= started
        {
            line.push_str(&format!(
                " · {}",
                crate::work_surfaces::format_duration_ms((finished - started) as i64)
            ));
        }
        line
    }

    /// one linked job's effective facts: the durable Session Log fact wins;
    /// an observer-carried settlement covers a job whose durable registration
    /// failed (honest, real registry facts, never invented).
    fn job_snapshot(&self, job_id: &str) -> Option<JobSnapshot> {
        let fact = self.job_facts.get(job_id);
        let settled = self.observed_settlements.get(job_id);
        let live = self.live_job_states.get(job_id);
        if fact.is_none() && settled.is_none() && live.is_none() {
            return None;
        }
        // Terminal authority: a durable `job/settled` wins; the observer-carried
        // settlement is the existing fallback for a registration append that
        // failed. Only when neither terminal source exists does the accepted
        // live snapshot supply `running`/`stopping`. A live overlay can never
        // turn a terminal job back into a running one.
        let terminal_status = fact
            .and_then(|fact| fact.status.clone())
            .or_else(|| settled.map(|settled| settled.status.clone()));
        Some(JobSnapshot {
            job_id: job_id.to_string(),
            label: fact
                .map(|fact| fact.label.clone())
                .filter(|label| !label.is_empty())
                .or_else(|| live.and_then(|live| live.label.clone())),
            status: terminal_status
                .clone()
                .or_else(|| live.map(|live| live.status.clone())),
            terminal: terminal_status.is_some(),
            detail: fact
                .and_then(|fact| fact.detail.clone())
                .or_else(|| settled.and_then(|settled| settled.detail.clone())),
            started_at: fact
                .and_then(|fact| fact.started_at)
                .or_else(|| settled.and_then(|settled| settled.started_at))
                .or_else(|| live.and_then(|live| live.started_at)),
            finished_at: fact
                .and_then(|fact| fact.finished_at)
                .or_else(|| settled.and_then(|settled| settled.finished_at)),
            settled_seq: fact.and_then(|fact| fact.settled_seq),
        })
    }

    /// shared exact-occurrence matcher for ordinary tool calls/results
    /// (both forward and reverse arrival). Requires a non-empty exact id,
    /// compatible coordinates, a unique candidate, and raw `call_seq <
    /// result_seq`. Explicit matching turns on both sides allow provable
    /// historical backfill. Otherwise the pair must stay in the open scope
    /// and agree with its known turn: an implicit side inherits the scope's
    /// turn, a conflicting explicit turn is rejected, and an implicit scope
    /// opened after a turn/end boundary keeps both raw seqs after it.
    fn find_matching_tool_index(
        &self,
        call_id: Option<&str>,
        turn: Option<u64>,
        step: Option<u64>,
        seq_pair: impl Fn(&ExecutionTrack) -> Option<(u32, u32)>,
    ) -> Option<usize> {
        let call_id = call_id.filter(|id| !id.is_empty())?;
        let open_scope = (!self.turn_scope_closed).then_some(self.turn_scope_counter);
        let candidates: Vec<usize> = self
            .call_candidates
            .get(call_id)?
            .iter()
            .copied()
            .filter(|&index| {
                let node = &self.nodes[index];
                node.kind == FullscreenNodeKind::Tool
                    && node.call_id.as_deref() == Some(call_id)
                    && node.execution.as_deref().is_some_and(|track| {
                        let Some((call_seq, result_seq)) = seq_pair(track) else {
                            return false;
                        };
                        if call_seq >= result_seq
                            || !coords_match(track.turn, track.step, turn, step)
                        {
                            return false;
                        }
                        if matches!((track.turn, turn), (Some(l), Some(r)) if l == r) {
                            return true;
                        }
                        open_scope == Some(node.turn_scope)
                            && self.implicit_pair_allowed(track.turn, turn, call_seq, result_seq)
                    })
            })
            .collect();
        (candidates.len() == 1).then(|| candidates[0])
    }

    /// Ownership for a pair where at least one side omits its explicit turn.
    /// The raw sequence boundary of the most recent turn/end applies to every
    /// later open scope; a known scope turn must agree with every explicit
    /// turn on either side.
    fn implicit_pair_allowed(
        &self,
        track_turn: Option<u64>,
        incoming_turn: Option<u64>,
        call_seq: u32,
        result_seq: u32,
    ) -> bool {
        let after_boundary = self
            .last_turn_end
            .filter(|boundary| self.turn_scope_counter > boundary.scope);
        if let Some(boundary) = after_boundary
            && (call_seq <= boundary.seq || result_seq <= boundary.seq)
        {
            return false;
        }
        if let Some(scope_turn) = self.turn_scope_turn {
            track_turn.is_none_or(|t| t == scope_turn)
                && incoming_turn.is_none_or(|t| t == scope_turn)
        } else {
            after_boundary.is_none() || (track_turn.is_none() && incoming_turn.is_none())
        }
    }

    /// exact-occurrence pairing for a call event that arrived after its
    /// result. Identity is the log occurrence, so a reused id in another
    /// attempt/turn or a reversed seq (`call_seq >= result_seq`) can never
    /// absorb the result.
    fn find_unwitnessed_result_index(
        &self,
        call_id: Option<&str>,
        turn: Option<u64>,
        step: Option<u64>,
        call_seq: u32,
    ) -> Option<usize> {
        self.find_matching_tool_index(call_id, turn, step, |track| {
            if track.call_seq.is_some() {
                return None;
            }
            track.result_seq.map(|result_seq| (call_seq, result_seq))
        })
    }

    /// exact-occurrence pairing of a result to its witnessed call. Only a
    /// unique candidate joins; an ambiguous id stays an explicit unknown card.
    fn find_witnessed_call_index(
        &self,
        call_id: Option<&str>,
        turn: Option<u64>,
        step: Option<u64>,
        result_seq: u32,
    ) -> Option<usize> {
        self.find_matching_tool_index(call_id, turn, step, |track| {
            if track.result_seq.is_some() {
                return None;
            }
            track.call_seq.map(|call_seq| (call_seq, result_seq))
        })
    }

    /// a late result may settle the just-closed turn's sole unfinished
    /// call in place only while no later event has opened another scope, an
    /// explicit turn agrees with the closed boundary (when the boundary turn
    /// is unknown, neither side may carry an explicit turn), and raw
    /// `call_seq < result_seq`. This never relaxes the closed scope for
    /// reverse backfill or tree companions; zero or multiple unfinished calls
    /// stay unpaired.
    fn find_late_closed_call_index(
        &self,
        call_id: Option<&str>,
        turn: Option<u64>,
        step: Option<u64>,
        result_seq: u32,
    ) -> Option<usize> {
        if !self.turn_scope_closed {
            return None;
        }
        let boundary = self.last_turn_end?;
        if boundary.scope != self.turn_scope_counter {
            return None;
        }
        let call_id = call_id.filter(|id| !id.is_empty())?;
        let node_id = boundary.unfinished_call?;
        self.late_single_call(boundary.scope, node_id)?;
        let index = *self.node_index.get(&node_id)?;
        let node = self.nodes.get(index)?;
        if node.call_id.as_deref() != Some(call_id) {
            return None;
        }
        let track = node.execution.as_deref()?;
        let call_seq = track.call_seq?;
        if call_seq >= result_seq || !coords_match(track.turn, track.step, turn, step) {
            return None;
        }
        if boundary
            .turn
            .map_or(track.turn.is_some() || turn.is_some(), |boundary_turn| {
                track.turn.is_some_and(|t| t != boundary_turn)
                    || turn.is_some_and(|t| t != boundary_turn)
            })
        {
            return None;
        }
        Some(index)
    }

    fn push_route_marker(&mut self, seq: u32, title: &str) {
        let id = self.push_node(
            seq,
            FullscreenNodeKind::Marker,
            title,
            "",
            false,
            false,
            true,
            false,
            false,
            None,
        );
        self.nodes[self.node_index[&id]].route_marker = true;
    }

    fn late_single_call(&self, scope: u64, node_id: u64) -> Option<&FullscreenNode> {
        let index = *self.node_index.get(&node_id)?;
        let node = self.nodes.get(index)?;
        (node.kind == FullscreenNodeKind::Tool
            && node.turn_scope == scope
            && node.unfinished
            && node
                .execution
                .as_deref()
                .is_some_and(|track| track.result_seq.is_none() && track.call_seq.is_some()))
        .then_some(node)
    }

    fn unique_unfinished_call(&self, finalized_ids: &[u64], scope: u64) -> Option<u64> {
        let mut candidates = finalized_ids
            .iter()
            .copied()
            .filter(|id| self.late_single_call(scope, *id).is_some());
        let first = candidates.next()?;
        candidates.next().is_none().then_some(first)
    }

    /// Full-featured push: carries the envelope `time`, the `shadowed`
    /// flag, and the advisory `compaction_meta` annotation. Existing call
    /// sites use [`push_node`] for the common (unshadowed, no-meta) case.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn push_node_with(
        &mut self,
        seq: u32,
        kind: FullscreenNodeKind,
        title: &str,
        body: &str,
        collapsed: bool,
        foldable: bool,
        settled: bool,
        failed: bool,
        aggregatable: bool,
        call_id: Option<String>,
        time: Option<f64>,
        shadowed: bool,
        compaction_meta: Option<String>,
        // TS-owned classification must be present BEFORE the projection
        // entry is appended, otherwise a visible Info row would be filtered
        // out by the legacy Generic fallback and never appear.
        display_item: Option<String>,
    ) -> u64 {
        let id = self.push_node_record(
            seq,
            kind,
            title,
            body,
            collapsed,
            foldable,
            settled,
            failed,
            aggregatable,
            call_id,
            time,
            shadowed,
            compaction_meta,
            display_item,
            None,
        );
        self.finish_node_push(id, kind)
    }

    fn push_compaction_marker(
        &mut self,
        event: &PresentationEvent,
        title: &str,
        body: &str,
        failed: bool,
        meter: Option<PendingCompactionSummary>,
        minimal_rows: Option<Vec<(u32, String)>>,
    ) -> u64 {
        let (time, annotation, price) = match meter {
            Some(m) => (m.time.or(event.time), m.annotation, m.price),
            None => (event.time, None, CompactionPrice::Unknown),
        };
        let id = self.push_node_record(
            event.seq,
            FullscreenNodeKind::Marker,
            title,
            body,
            false,
            false,
            true,
            failed,
            false,
            None,
            time,
            false,
            annotation,
            None,
            None,
        );
        let node = self.nodes.last_mut().unwrap();
        node.summary = SummaryDocument::Unavailable;
        node.price = price;
        node.minimal_marker_rows = minimal_rows;
        self.finish_node_push(id, FullscreenNodeKind::Marker)
    }

    fn finish_node_push(&mut self, id: u64, kind: FullscreenNodeKind) -> u64 {
        if !self.history_fold_active && kind != FullscreenNodeKind::TurnComplete {
            self.append_entry_tail();
        }
        if self.follow || (self.selected_id.is_none() && self.nodes.len() == 1) {
            self.selected_id = Some(id);
        }
        id
    }

    /// Push one node record without running the projection tail append or
    /// updating the live selection. Callers that need to fill derived fields
    /// before the first projection (tool calls) do so, then call
    /// [`Self::append_entry_tail`] themselves.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn push_node_record(
        &mut self,
        seq: u32,
        kind: FullscreenNodeKind,
        title: &str,
        body: &str,
        collapsed: bool,
        foldable: bool,
        settled: bool,
        failed: bool,
        aggregatable: bool,
        call_id: Option<String>,
        time: Option<f64>,
        shadowed: bool,
        compaction_meta: Option<String>,
        display_item: Option<String>,
        existing_scope: Option<u64>,
    ) -> u64 {
        if kind == FullscreenNodeKind::Tool && !self.pending_group_hooks.is_empty() {
            self.break_tool_group();
        }
        if existing_scope.is_none() && self.turn_scope_closed && kind != FullscreenNodeKind::Turn {
            self.open_turn_scope(None);
        }
        let id = self.next_id;
        self.next_id += 1;
        // A collapsed Tool card's row estimate never reads its body metrics
        // (`estimated_rows` returns the compact card height), so measuring the
        // body here would scan every tool payload on a replay for a number
        // nothing consumes. It is computed lazily when the card is expanded.
        let (body_lines, body_cells) = if kind == FullscreenNodeKind::Tool && collapsed {
            (0, 0)
        } else {
            body_metrics(body)
        };
        self.nodes.push(FullscreenNode {
            change: None,
            id,
            seq,
            kind,
            title: Arc::from(title),
            body: body.to_string(),
            collapsed,
            foldable,
            settled,
            failed,
            outcome: TurnOutcome::Neutral,
            aggregatable,
            call_id,
            settled_tool_name: None,
            time,
            shadowed,
            compaction_meta,
            summary: SummaryDocument::Other,
            price: CompactionPrice::Unknown,
            minimal_marker_rows: None,
            usage_meta: None,
            usage_expanded: false,
            turn_closed: false,
            failure_reason: None,
            unfinished: false,
            tool_started_at: None,
            tool_finished_at: None,
            promoted_job: None,
            execution: None,
            execution_rows: Vec::new(),
            execution_status_rows: 0,
            patch_rows: Vec::new(),
            patch_open: None,
            output_hints_only: false,
            execution_sections: Vec::new(),
            raw_arguments: None,
            raw_result: None,
            result_meta: None,
            result_is_error: None,
            working_dir: None,
            error_name: None,
            error_code: None,
            user_source: None,
            user_text_only: false,
            display_item,
            route_marker: false,
            agent_completed: false,
            routine_context: false,
            timeline_companion: false,
            turn_elapsed_ms: None,
            turn_usage: None,
            turn_decode_ms: None,
            turn_decode_tokens: None,
            step_turn: None,
            step_number: None,
            step_end_seq: None,
            step_closed: false,
            view: None,
            body_lines,
            body_cells,
            fold_touched: false,
            group_epoch: self.tool_group_epoch,
            turn_scope: existing_scope.unwrap_or(self.turn_scope_counter),
            version: 1,
            read_revision: self.read_revision,
        });
        self.node_index.insert(id, self.nodes.len() - 1);
        self.seq_nodes
            .entry(self.nodes[self.nodes.len() - 1].seq)
            .or_default()
            .push(self.nodes.len() - 1);
        if let Some(call_id) = self.nodes[self.nodes.len() - 1].call_id.as_deref()
            && !call_id.is_empty()
        {
            self.call_candidates
                .entry(call_id.to_string())
                .or_default()
                .push(self.nodes.len() - 1);
        }
        if kind == FullscreenNodeKind::Tool && !settled {
            self.unsettled_tools.push(id);
        }
        id
    }

    /// update a node's source seq IN PLACE and keep `seq_nodes` in sync,
    /// so a later `surfaceOp: replace` naming the new seq still locates it.
    /// A full index rebuild would change the result of the same model, so the
    /// covered seq set is maintained here instead.
    pub(crate) fn retag_node_seq(&mut self, index: usize, seq: u32) {
        let Some(node) = self.nodes.get_mut(index) else {
            return;
        };
        let old = node.seq;
        if old == seq {
            return;
        }
        node.seq = seq;
        if let Some(indices) = self.seq_nodes.get_mut(&old) {
            indices.retain(|candidate| *candidate != index);
            if indices.is_empty() {
                self.seq_nodes.remove(&old);
            }
        }
        self.seq_nodes.entry(seq).or_default().push(index);
    }

    pub(crate) fn upsert_stream_node(
        &mut self,
        seq: u32,
        node_kind: FullscreenNodeKind,
        title: &str,
        body: &str,
        collapsed: bool,
        time: Option<f64>,
    ) {
        let id = match node_kind {
            FullscreenNodeKind::Assistant => {
                self.break_tool_group();
                self.assistant_id
            }
            FullscreenNodeKind::Thinking => self.thinking_id,
            _ => None,
        };
        let id = if let Some(id) = id {
            let mut appended = false;
            if let Some(&index) = self.node_index.get(&id) {
                self.retag_node_seq(index, seq);
                let node = &mut self.nodes[index];
                appended = !node.settled && body.starts_with(node.body.as_str());
                node.body = body.to_string();
                (node.body_lines, node.body_cells) = body_metrics(body);
                if time.is_some() {
                    // latest-wins envelope time (streaming chunk →
                    // settled message), matching the seq upsert.
                    node.time = time;
                }
                node.version += 1;
            }
            self.invalidate_content(id, appended);
            id
        } else {
            self.push_node_with(
                seq,
                node_kind,
                title,
                body,
                collapsed,
                node_kind == FullscreenNodeKind::Thinking,
                false,
                false,
                false,
                None,
                time,
                false,
                None,
                None,
            )
        };
        match node_kind {
            FullscreenNodeKind::Assistant => self.assistant_id = Some(id),
            FullscreenNodeKind::Thinking => self.thinking_id = Some(id),
            _ => {}
        }
    }

    pub(crate) fn settle(&mut self, id: u64) {
        let Some(index) = self.node_index.get(&id).copied() else {
            return;
        };
        {
            let node = &mut self.nodes[index];
            if node.settled {
                return;
            }
            node.settled = true;
            if node.kind == FullscreenNodeKind::Thinking && !node.fold_touched {
                // auto = 既有 settle 自动收起；expanded = 保持展开；
                // collapsed = 保持收起。手动 e/Ctrl+E 的 fold_touched 优先。
                node.collapsed = self.thinking_default.settled_collapsed();
            }
            node.version += 1;
            if node.kind == FullscreenNodeKind::Tool {
                self.unsettled_tools.retain(|pending| *pending != id);
            }
        }
        self.invalidate_content(id, self.nodes[index].kind == FullscreenNodeKind::Assistant);
        if self.nodes[index].kind == FullscreenNodeKind::Thinking && self.is_bridgeable_node(index)
        {
            self.rebuild_run_region(index);
        }
    }

    /// Upsert a Shell node (create or update in-place) for a shell
    /// execution. Identity is by executionId; latest-wins by lifecycle seq.
    /// Terminal states (success/error/cancelled/denied/dropped) settle the node.
    pub(crate) fn upsert_shell_node(&mut self, block: &ShellBlock) -> u64 {
        let eid = block.execution_id.clone();
        // R-fix (#4a-3)：Shell 行渲染已在行首带专用 `$`
        // 图标（FullscreenNodeKind::Shell icon 臂）——标题模板不再重复 `$`
        // 前缀，修掉「$ $ sleep 8」双前缀（Minimal 路径无图标，仍自带
        // `$ {command}`，两侧各自单前缀）。
        let title = match block.state.as_str() {
            "queued" => format!(
                "{} {}",
                crate::status_symbols::glyph(crate::status_symbols::QUEUED),
                tw!(k::FS_SHELL_QUEUED, "cmd" => block.command)
            ),
            "running" => format!(
                "{} {}",
                crate::status_symbols::running(),
                tw!(k::FS_SHELL_RUNNING, "cmd" => block.command)
            ),
            _ => block.command.clone(),
        };
        let body = shell_node_body(block);
        let settled = matches!(
            block.state.as_str(),
            "success" | "error" | "cancelled" | "denied" | "dropped"
        );
        let failed = matches!(block.state.as_str(), "error" | "denied");
        let seq = block.seq.min(u64::from(u32::MAX)) as u32;

        let existing_id = self.shell_nodes.get(&eid).copied();
        if let Some(id) = existing_id {
            if let Some(&index) = self.node_index.get(&id) {
                self.retag_node_seq(index, seq);
                let node = &mut self.nodes[index];
                node.title = Arc::from(title);
                node.body = body.clone();
                (node.body_lines, node.body_cells) = body_metrics(&node.body);
                node.settled = settled;
                node.failed = failed;
                // queued/running stay compact; a settled lifecycle update must
                // reveal the final state, cwd, exit metadata and output.
                node.collapsed = !settled;
                // the Shell block remains the authoritative base body; a
                // linked job's observer output stays a separate section.
                if let Some(track) = node.execution.as_deref_mut() {
                    track.base_body = Some(body.clone());
                    track.canonical_ready = settled;
                }
                node.version += 1;
            }
            self.invalidate(id);
            return id;
        }
        // First appearance: create a new node.
        let id = self.push_node(
            seq,
            FullscreenNodeKind::Shell,
            &title,
            &body,
            !settled,
            false,
            settled,
            failed,
            false,
            None,
        );
        if let Some(node) = self.nodes.iter_mut().find(|node| node.id == id) {
            let mut track = ExecutionTrack::new(JobAssociation::Shell);
            track.base_body = Some(body);
            track.canonical_ready = settled;
            node.execution = Some(Box::new(track));
        }
        self.shell_nodes.insert(eid, id);
        id
    }

    /// Settle every still-unsettled live projection at a turn boundary. This
    /// only runs on `turn/end` (any reason), so a mid-turn Minimal handoff is
    /// unaffected: those nodes are the current turn's live tail and stay
    /// unsettled until the boundary actually lands.
    ///
    /// A tool that never received its result by the boundary did NOT complete:
    /// it is settled into an explicit interrupted state (`failed`, title
    /// marker, `aggregatable = false`) so it can never be mistaken for a
    /// successful read/search row or merged into a success summary group.
    pub(crate) fn finalize_turn(&mut self) -> Vec<u64> {
        if let Some(id) = self.assistant_id {
            self.settle(id);
        }
        if let Some(id) = self.thinking_id {
            self.settle(id);
        }
        let running: Vec<usize> = self
            .unsettled_tools
            .iter()
            .filter_map(|id| self.node_index.get(id).copied())
            .collect();
        let mut finalized = Vec::with_capacity(running.len());
        for index in running {
            let id = {
                let node = &mut self.nodes[index];
                node.settled = true;
                node.failed = true;
                node.aggregatable = false;
                // keep the explicit typed fact; the title stays
                // action+object and the status row renders “未完成”.
                node.unfinished = true;
                if node.settled_tool_name.as_deref() == Some("apply_patch") {
                    node.patch_open = None;
                    node.patch_rows = vec![crate::render::tool::PatchRow::Status(k::PATCH_UNKNOWN)];
                }
                node.version += 1;
                node.id
            };
            self.invalidate(id);
            self.rebuild_run_region(index);
            finalized.push(id);
        }
        self.unsettled_tools.clear();
        finalized
    }
    /// True ONLY for a verified `plugin:timeline/tree` companion event that
    /// pairs by exact `callId` and non-conflicting coordinates with a unique,
    /// active, unsettled timeline write tool (`timeline_tree` or
    /// `timeline_tasks`) in the current open turn scope and tool-group epoch.
    fn is_paired_timeline_companion(&self, event: &PresentationEvent) -> bool {
        if event.kind != "plugin:timeline/tree" || self.turn_scope_closed {
            return false;
        }
        let Some(call_id) = event
            .payload
            .get("callId")
            .and_then(|value| value.as_str())
            .filter(|id| !id.is_empty())
        else {
            return false;
        };
        let turn = payload_u64(&event.payload, "turn");
        let step = payload_u64(&event.payload, "step");
        let Some(idx) = self.find_witnessed_call_index(Some(call_id), turn, step, event.seq) else {
            return false;
        };
        self.nodes.get(idx).is_some_and(|node| {
            node.kind == FullscreenNodeKind::Tool
                && !node.settled
                && node.turn_scope == self.turn_scope_counter
                && node.group_epoch == self.tool_group_epoch
                && node
                    .settled_tool_name
                    .as_deref()
                    .is_some_and(is_timeline_write_tool)
        })
    }
}

/// True only for routine runtime-context injections (`user_message` whose
/// producer `source.kind` is `"runtime-context"`), distinguishing them from
/// real `system_message` / `contextInjection` boundaries.
fn is_routine_runtime_context(event: &PresentationEvent) -> bool {
    if event.kind != kind::USER_MESSAGE {
        return false;
    }
    let payload_is_runtime = event
        .payload
        .get("source")
        .and_then(|s| s.get("kind"))
        .and_then(|v| v.as_str())
        == Some("runtime-context");
    let display_is_runtime = event
        .display
        .as_ref()
        .and_then(|d| d.raw.as_ref())
        .and_then(|raw| raw.get("source"))
        .and_then(|s| s.get("kind"))
        .and_then(|v| v.as_str())
        == Some("runtime-context");
    payload_is_runtime || display_is_runtime
}

/// compare the durable occurrence coordinates carried by a call and its
/// result. When either side lacks `turn`/`step`, only the exact `callId` (and
/// the unique-candidate rule) decides — never adjacency or recency.
fn coords_match(
    left_turn: Option<u64>,
    left_step: Option<u64>,
    right_turn: Option<u64>,
    right_step: Option<u64>,
) -> bool {
    left_turn.zip(right_turn).is_none_or(|(l, r)| l == r)
        && left_step.zip(right_step).is_none_or(|(l, r)| l == r)
}

impl ExecutionTrack {
    /// the first real non-empty line of the typed `stderr` observer channel
    /// of THIS execution's linked jobs. The channel is host metadata, not
    /// display text: stdout/log chunks are never inspected, so a command whose
    /// output merely contains `[stderr]` cannot fabricate a cause. Jobs are
    /// walked in durable registration order; chunks in absolute byte order.
    /// `None` = no typed stderr text (honest absence, never an invented cause).
    pub(crate) fn observed_stderr_cause(&self, ordered_job_ids: &[String]) -> Option<String> {
        const MAX_REASON_CHARS: usize = 240;
        for job_id in ordered_job_ids {
            let Some(job) = self.observed.jobs.iter().find(|job| &job.job_id == job_id) else {
                continue;
            };
            let mut chunks: Vec<&crate::work_surfaces::JobChunkDto> = job
                .chunks
                .iter()
                .filter(|chunk| chunk.channel.as_deref() == Some("stderr"))
                .collect();
            chunks.sort_by_key(|chunk| chunk.at);
            for chunk in chunks {
                for line in chunk.text.lines() {
                    let line = line.trim_end_matches('\r').trim();
                    if line.is_empty() {
                        continue;
                    }
                    let cause = crate::render::tool::single_line(line);
                    let mut chars = cause.chars();
                    let kept: String = chars.by_ref().take(MAX_REASON_CHARS).collect();
                    return Some(if chars.next().is_some() {
                        format!("{kept}…")
                    } else {
                        kept
                    });
                }
            }
        }
        None
    }
}

fn parse_cwd_from_runtime_text(text: &str) -> Option<String> {
    const MARKER: &str = "Current working directory:";
    for line in text.lines() {
        let Some(idx) = line.find(MARKER) else {
            continue;
        };
        let rest = line[idx + MARKER.len()..].trim();
        let path = if let Some(quoted) = rest.strip_prefix('"') {
            quoted.split('"').next().unwrap_or("").trim()
        } else if let Some(quoted) = rest.strip_prefix('\'') {
            quoted.split('\'').next().unwrap_or("").trim()
        } else {
            rest.trim_end_matches('.')
        };
        if !path.is_empty() {
            return Some(path.to_string());
        }
    }
    None
}

/// Extract a per-operation working directory from a single tool event.
/// Never updates `session_cwd`.
fn extract_tool_cwd(event: &PresentationEvent) -> Option<String> {
    if !matches!(
        event.kind.as_str(),
        kind::TOOL_CALL | kind::TOOL_RESULT | "dsh-build/shell"
    ) {
        return None;
    }
    for direct in [
        event.payload.get("cwd"),
        event.payload.get("view").and_then(|v| v.get("cwd")),
        event.payload.get("rawMeta").and_then(|m| m.get("cwd")),
        event.payload.get("meta").and_then(|m| m.get("cwd")),
    ] {
        if let Some(path) = direct
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(path.to_string());
        }
    }
    None
}

/// Extract an authoritative session working directory update. Only session
/// metadata / `chat_start` `cwd`, explicit `working-directory:current`
/// runtime-context sections, or `runtime-context` `Current working directory:`
/// messages update `session_cwd`.
fn extract_session_cwd(event: &PresentationEvent) -> Option<String> {
    if matches!(event.kind.as_str(), kind::SESSION_META | kind::CHAT_START) {
        if let Some(path) = event
            .payload
            .get("cwd")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(path.to_string());
        }
    }
    for sections in [
        event.payload.get("sections").and_then(|v| v.as_array()),
        event
            .payload
            .get("raw")
            .and_then(|r| r.get("sections"))
            .and_then(|v| v.as_array()),
    ]
    .into_iter()
    .flatten()
    {
        for section in sections {
            if section.get("name").and_then(|v| v.as_str()) == Some("working-directory:current") {
                for field in ["text", "content", "value"] {
                    if let Some(text) = section.get(field).and_then(|v| v.as_str())
                        && let Some(path) = parse_cwd_from_runtime_text(text)
                    {
                        return Some(path);
                    }
                }
            }
        }
    }
    let is_runtime_context = event
        .payload
        .get("source")
        .and_then(|s| s.get("kind"))
        .and_then(|v| v.as_str())
        == Some("runtime-context")
        || event
            .payload
            .get("raw")
            .and_then(|r| r.get("source"))
            .and_then(|s| s.get("kind"))
            .and_then(|v| v.as_str())
            == Some("runtime-context");
    if is_runtime_context {
        if let Some(text) = event.payload.get("content").and_then(|v| v.as_str())
            && let Some(path) = parse_cwd_from_runtime_text(text)
        {
            return Some(path);
        }
        if let Some(parts) = event
            .payload
            .get("raw")
            .and_then(|r| r.get("content"))
            .and_then(|v| v.as_array())
        {
            for part in parts {
                if let Some(text) = part.get("text").and_then(|v| v.as_str())
                    && let Some(path) = parse_cwd_from_runtime_text(text)
                {
                    return Some(path);
                }
            }
        }
    }
    None
}
