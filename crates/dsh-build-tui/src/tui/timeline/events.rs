//! Presentation event dispatch and durable timeline reducers.

use super::*;

use super::turn::turn_timer_anchor;

impl TimelineModel {
    /// Begin a dedicated history-batch fold: projection/layout maintenance is
    /// deferred until [`Self::end_history_batch_fold`]. Live batches never call
    /// this, so their per-event rendering contract is unchanged.
    pub fn begin_history_batch_fold(&mut self) {
        self.history_epoch += 1;
        self.presentation.begin_history_fold();
    }

    /// Seal the history batch with one projection rebuild, then make the final
    /// visible node the follow target exactly as an event-by-event fold would.
    pub fn end_history_batch_fold(&mut self) {
        self.presentation.end_history_fold();
    }

    /// True when the current fold is entirely durable-derived and may be
    /// stashed as a warm-switch prefix.
    pub fn is_stashable(&self) -> bool {
        // A cached prefix cannot restore an interactive request for a later decision.
        self.presentation.is_stashable() && !self.approvals.iter().any(|a| a.request_id.is_some())
    }

    /// Take the pure folded history for the LRU (Unit 4). Every interactive
    /// field of this model stays in place: draft, pending approval/question,
    /// shell, overlays, selection/focus/scroll.
    pub fn take_pure_history(&mut self) -> crate::fullscreen::PureHistory {
        let mut history = self.presentation.take_pure_history();
        // the durable-derived input history and turn state belong to the
        // session prefix, so a warm switch-back restores them too.
        history.prompt_history = std::mem::take(&mut self.prompt_history);
        history.timeline_turn = self.current_turn;
        history.timeline_step = self.current_step;
        history
    }

    /// Apply ONLY the delta suffix of a warm switch-back (`seq > applied_seq`).
    /// The pure prefix was restored by [`Self::restore_pure_history`]; this
    /// folds the tail with the same projection deferral as a full batch and
    /// seeds the applied watermark to the restored prefix, so a later
    /// switch-away can stash the combined history under its true seq.
    pub fn apply_history_delta(&mut self, events: &[PresentationEvent], applied_seq: u32) {
        // The restored prefix represents every durable event through
        // `applied_seq`; the model's watermark must say so, otherwise a resync
        // would replay frames this model already holds and the LRU stash would
        // record a prefix shorter than the actual fold.
        if let Some(session_id) = self.session_id.clone() {
            let account = Some(session_id);
            let advanced = self
                .last_applied_seq
                .get(&account)
                .copied()
                .map_or(applied_seq, |last| last.max(applied_seq));
            self.last_applied_seq.insert(account, advanced);
        }
        self.presentation.begin_history_fold();
        for event in events.iter().filter(|event| event.seq > applied_seq) {
            self.apply(event);
        }
        self.presentation.end_history_fold();
        self.take_pending_notifications();
    }

    /// Restore a cached pure history prefix. The caller MUST have reset the
    /// session projection first (identity/generation/locale/config/overlays).
    pub fn restore_pure_history(&mut self, mut history: crate::fullscreen::PureHistory) {
        self.history_epoch += 1;
        // restore the durable-derived input history and turn counters
        // that predate the presentation fold.
        self.prompt_history = std::mem::take(&mut history.prompt_history);
        self.current_turn = history.timeline_turn;
        self.current_step = history.timeline_step;
        self.presentation.restore_pure_history(history);
    }

    /// The watermark of the last durable event this model folded (per the
    /// current session account), for the history cache's `applied_seq`.
    pub fn history_watermark(&self) -> Option<u32> {
        self.applied_seq()
    }

    pub fn apply(&mut self, ev: &PresentationEvent) {
        if self.side_chat.apply(
            ev,
            self.session_id.as_deref(),
            self.generation,
            &self.skills,
        ) {
            self.dirty = true;
            return;
        }
        let _theme = crate::theme::ThemeOverride::new(self.theme);
        if self.quit_confirm_armed.is_none() && self.command_hint.is_none() {
            self.apply_event(ev);
            self.sync_turn_wait_clock();
            return;
        }
        let was_blocked = self.quit_blocked();
        self.apply_event(ev);
        let blocked = self.quit_blocked();
        if blocked {
            self.quit_confirm_armed = None;
        }
        if blocked != was_blocked {
            self.command_hint = None;
        }
        self.sync_turn_wait_clock();
    }

    fn apply_event(&mut self, ev: &PresentationEvent) {
        // Settle the waiting clock against the state BEFORE the event,
        // so the wait a card caused is folded when the card's own event
        // arrives (the card never counts itself as running time).
        self.sync_turn_wait_clock();
        self.dirty = true;
        // a transient streaming/live frame can mutate the node model
        // without advancing the durable watermark. The fold is no longer a
        // pure durable prefix and must not be stashed until a durable rebuild.
        if ev.is_transient() {
            self.presentation.mark_transient_touched();
        }
        if ev.kind == kind::QUESTION {
            self.presentation.break_tool_group();
        }
        // Known control vocabulary is non-durable even when an older fixture
        // omitted `control: true`. Keep it out of the shared Session Log fold
        // and sequence watermark defensively.
        let known_control = matches!(
            ev.kind.as_str(),
            kind::CHAT_START
                | kind::SESSION_RESET
                | kind::SESSION_PREVIEW
                | kind::SESSION_PREVIEW_CLEAR
                | kind::RESUME_COMPLETE
                | kind::INPUT_LOCK
                | kind::INPUT_UNLOCK
                | kind::DRAFT_RESTORE
                | kind::QUESTION
                | kind::PLAN_REVIEW_SETTLED
                | kind::COMMANDS
                | kind::SKILLS
                | kind::COMMAND_RESULT
                | kind::SCREEN_MODE
                | kind::TIMELINE_TOGGLE
                | kind::TIMELINE_RESULT
                | kind::EXPAND
                | kind::TRANSCRIPT_REQUEST
                | kind::MCP_OPEN | kind::MCP_SNAPSHOT
                | kind::DOCTOR
                | kind::RESYNC
                | kind::DISPLAY_CONFIG
                | kind::STATUS_CONFIG
                | kind::DISPLAY_PICKER
                | kind::STATUS_PICKER
                | kind::USAGE
                | kind::STATUS_SNAPSHOT
                | kind::SUBMISSION_RECEIPT
                | kind::IMAGE_SUBMIT_ACCEPTED
                | kind::IMAGE_SUBMIT_REJECTED
                | kind::SHELL_SUBMIT_QUEUED
                | kind::SHELL_SUBMIT_ACCEPTED
                | kind::SHELL_SUBMIT_REJECTED
                | kind::SUBMISSION_QUEUE
                | kind::SUBMISSION_QUEUE_OPEN
                | kind::QUEUE_EDIT_LOAD
                | kind::QUEUE_EDIT_SYNC_RESULT
                | kind::QUEUE_VIEW_LOAD
                | kind::DIFF_PICKER | kind::DIFF_PREVIEW
                | kind::FILE_REFERENCE_RESULTS
                | kind::COPY_REQUEST
                | kind::COPY_RESULT
                | kind::WORK_SURFACE_SNAPSHOT
                | kind::SUBAGENT_TRANSCRIPT
                | kind::WORK_SURFACE_ERROR
                // job-output notification batches are control-only by
                // contract (只读通知档) — never the durable fold, never the
                // seq watermark, even if a payload omitted the control flag.
                | kind::JOB_OUTPUT
                | kind::RESUME_PICKER
                | kind::RESUME_SEARCH_RESULTS
                | kind::CONFIG_SAVE_RESULT
                | kind::SETTINGS_PICKER
                | kind::MODEL_PICKER
                // `/login`：登录模态全量快照——
                // 控制事件，永不入 durable fold 或 seq 水位（防御旧 fixture
                // 漏 control 旗标）。
                | kind::LOGIN_ATTEMPT
                // host-facts (MAJOR-1 fix): the deferred read-only
                // user-message placeholder update. Control-only by contract —
                // it must never enter the durable fold or seq watermark even
                // if a payload omitted the control flag.
                | kind::USER_MESSAGE_UPDATE
        );
        let durable = !ev.is_control() && !known_control;
        let render_minimal = self.screen_mode == ScreenMode::Minimal;
        self.minimal_emission =
            (render_minimal && durable && !ev.is_transient()).then_some((ev.seq, 0));
        let applied = if durable {
            Some(self.presentation.apply(ev))
        } else if ev.kind == "dsh-build/shell" {
            if ev
                .session_id
                .as_ref()
                .is_some_and(|id| self.session_id.as_ref() != Some(id))
            {
                if let Some(block) = ShellBlock::from_event_payload(&ev.payload)
                    && let Some(id) = block.submission_id.as_deref()
                {
                    self.cleanup_shell_terminal(id, &block.state);
                }
                return;
            }
            let folded = self.presentation.fold_shell_event(ev);
            if folded.is_some() {
                // A running-state control frame inserts a Shell node the
                // Session Log does not contain; the fold must not be stashed
                // until an authoritative durable rebuild replaces it.
                self.presentation.mark_transient_touched();
            }
            folded
        } else {
            None
        };
        // The shared fold reports exactly the Tool nodes this turn/end settled
        // into the typed interrupted state. Commit each one once from the
        // shared node facts before live state is cleared; no pre-fold all-node
        // scan and no registration of normal results.
        let finalized_tool_ids = if render_minimal {
            applied
                .as_ref()
                .map(|value| value.finalized_tool_ids.clone())
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        if !finalized_tool_ids.is_empty() {
            self.commit_finalized_unfinished_tools(&finalized_tool_ids);
        }
        if durable && !ev.is_transient() && !self.preview_fold {
            self.fold_prompt_history(ev);
            // applied 水位按会话入账（入账键与 Ingress 的 account_of
            // 同一缺省语义：有址按址 / 无址挂当前投影身份 / 启动窗口挂引导
            // 键）。`applied_seq()` 只读当前身份账 —— 即使一条错址事件直达
            // 模型（Ingress 分拣被绕过的退化路径），也只入它自己的账，动不
            // 了当前会话的可见水位。
            let account = self.applied_account_of(ev);
            let advanced = self
                .last_applied_seq
                .get(&account)
                .copied()
                .map_or(ev.seq, |last| last.max(ev.seq));
            self.last_applied_seq.insert(account, advanced);
        }
        // `surfaceOp: replace` (compaction) resets the frontier with a
        // marker, then the new version appends as ordinary nodes. The committed
        // scrollback is never cleared or reprinted.
        if render_minimal && applied.as_ref().is_some_and(|value| value.surface_replaced) {
            self.queue_commit(PendingCommit::Marker(tr(k::FS_SURFACE_REPLACED).into()));
        }
        // Status ownership: only turn/tool/approval events drive the agent
        // status. user/assistant messages, chunks, step boundaries, meta and
        // unknown events must NOT flip it — the PTY acceptance found the delta
        // slot's final chunk was applied after `assistant_message`/`turn/end`
        // and re-set Running, freezing the status after every turn; inter-turn
        // unknown events did the same. Chunks only drive the live projection.
        let mutation = applied.as_ref().map(|value| &value.mutation);
        let _handled = self.apply_assistant_family(ev, mutation, render_minimal)
            || self.apply_session_family(ev, mutation, render_minimal, durable)
            || self.apply_ledger_family(ev, mutation, render_minimal)
            || self.apply_config_family(ev, mutation, render_minimal)
            || self.apply_picker_family(ev, mutation)
            || self.apply_queue_family(ev, mutation)
            || self.apply_shell_family(ev, mutation)
            || self.apply_fallback_family(ev, mutation, render_minimal, durable);
        self.minimal_emission = None;
        // rework FT02: ONE invariant for every selection modal/picker —
        // while an opaque overlay owns the screen the rail is not an
        // interactive surface, so a hover tick/preview must not survive the
        // open. Clearing here (not in each picker arm) covers display/status/
        // rewind/resume/settings/jump/model/permission/login and any future
        // picker; closing the modal therefore cannot resurrect a stale card
        // without a new mouse move. The Viewer clears on its own open path.
        if self.selection_modal_open() {
            self.presentation.clear_rail_hover();
        }
        // 状态项悬停同样让位：审批/提问/模态/菜单/工作面一出现就清除并
        // 丢弃最近坐标，关闭后不会无鼠标移动地"复活"旧摘要。
        if self.quit_blocked() {
            self.clear_status_hover();
        }
    }

    /// `apply` 的事件族 reducer：族内臂顺序与原单一 match 完全一致，族间按调用顺序短路。
    fn apply_assistant_family(
        &mut self,
        ev: &PresentationEvent,
        mutation: Option<&PresentationMutation>,
        render_minimal: bool,
    ) -> bool {
        let _ = ev;
        match mutation {
            Some(PresentationMutation::RoleMessage { role, text }) => {
                if render_minimal && self.minimal_item_on("contextInjection") {
                    // Root: reuse the typed Info row with the real role label
                    // and original body. body_visible keeps the previous legacy
                    // inline readability in Verbose; TS-classified Info rows
                    // stay collapsed. Default is gated before creation.
                    self.queue_commit(PendingCommit::Info {
                        label: role.clone(),
                        body: (!text.is_empty()).then(|| text.clone()),
                        item: "contextInjection".into(),
                        body_visible: true,
                    });
                }
                true
            }
            Some(PresentationMutation::WorkspaceChanges { title }) => {
                if render_minimal {
                    self.queue_commit(PendingCommit::Marker(title.clone()));
                }
                true
            }
            Some(PresentationMutation::User { text, .. }) => {
                // exact-id notice fold-back. Consume the one-shot identity
                // so this derived presentation set cannot grow with session
                // length. A plugin notice is non-waking and therefore is not a
                // human history boundary and must not reset live projections.
                let is_notice_suppressed = ev.kind == kind::USER_MESSAGE
                    && ev
                        .payload
                        .get("id")
                        .and_then(|v| v.as_str())
                        .is_some_and(|id| self.shell_notice_message_ids.remove(id));
                if !is_notice_suppressed {
                    // History boundary (settle-commit decision):
                    // the previous turn's Thinking + answer were already
                    // committed at `assistant_message` — nothing is held here.
                    if render_minimal {
                        self.live.reset();
                        self.live_thinking.reset();
                    }
                    if render_minimal && let Some(text) = text {
                        self.queue_commit(PendingCommit::User(text.clone()));
                    }
                }
                true
            }
            Some(PresentationMutation::AssistantChunk { text, thinking }) => {
                if render_minimal && let Some(text) = text {
                    let syntect = theme();
                    self.live.set_projection(text, syntect);
                }
                if render_minimal && let Some(thinking) = thinking {
                    let syntect = theme();
                    self.live_thinking.set_projection(thinking, syntect);
                    // `/thinking off` collapses the live block too; `auto`
                    // keeps the existing expanded stream (and any manual state).
                    if self.thinking_default != ThinkingDefault::Auto {
                        self.live_thinking.collapsed =
                            self.thinking_default == ThinkingDefault::Collapsed;
                    }
                }
                // 流式阶段面（Fullscreen 也推进）。
                if text.is_some() {
                    self.streaming_assistant = true;
                }
                if thinking.is_some() {
                    self.streaming_thinking = true;
                }
                true
            }
            Some(PresentationMutation::AssistantMessage { text, thinking }) => {
                // Settle-commit (Grok minimal): the settled Thinking (FULL
                // text — history is static and always open) and the answer
                // enter the native scrollback immediately, Thinking above the
                // answer, in ONE insert_before batch. The terminal's own
                // scrollback (wheel) takes over from here; the live region
                // only ever holds streaming content. The frontier barrier
                // (approval/question/running tool) still holds the
                // batch until the interaction resolves.
                if render_minimal {
                    // A whitespace-only text block is not a visible reply and
                    // was filtered before this fold, but real reasoning in the
                    // same message must still reach native scrollback: gating
                    // the batch on `text` silently dropped it. Settle
                    // commits whichever real content arrived, in one batch.
                    let thinking_lines = if self.live_thinking.active {
                        Some(self.live_thinking.view_lines())
                    } else {
                        thinking
                            .as_deref()
                            .map(|value| render_full_markdown(value, theme()))
                    };
                    if self.visibility.thinking
                        && let Some(lines) = thinking_lines
                    {
                        self.queue_commit(PendingCommit::Thinking {
                            lines,
                            collapsed: self.thinking_default == ThinkingDefault::Collapsed,
                        });
                    }
                    if let Some(text) = text {
                        self.queue_commit(PendingCommit::Assistant {
                            content: text.clone(),
                        });
                    }
                    // The turn's content is committed; nothing stays live.
                    self.live.reset();
                    self.live_thinking.reset();
                }
                // settle 清流式阶段。
                self.streaming_assistant = false;
                self.streaming_thinking = false;
                true
            }
            Some(PresentationMutation::ToolCall {
                name,
                call_id,
                view,
                ..
            }) => {
                let name = name.clone();
                let call_id = call_id.clone();
                let view = view.clone();
                if call_id.is_empty() {
                    self.anonymous_running_tools += 1;
                } else {
                    self.running_tool_ids.insert(call_id.clone());
                }
                if render_minimal {
                    // Keep the tool list bounded (parallel tool calls can be many).
                    if self.tools.len() >= 8 {
                        self.tools.remove(0);
                    }
                    self.tools.push(LiveTool {
                        name: name.clone(),
                        call_id,
                        view,
                        ok: false,
                        failed: false,
                    });
                }
                self.last_tool = Some(name);
                if !self.has_pending_approval() {
                    self.status = AgentStatus::Running;
                }
                if render_minimal {
                    self.block_frontier();
                }
                true
            }
            Some(PresentationMutation::ToolResult {
                name: projected_name,
                call_id,
                view,
                failed,
                reason,
                ..
            }) => {
                // Settle the matching live tool and commit it (frontier
                // release — streaming tool results block the frontier).
                let call_id = call_id.clone();
                let failed = *failed;
                let reason = reason.clone();
                // the promoted-to-background hint comes from the durable
                // job relation on the presentation node, never from result
                // text. The node id binds the printed commit to the shared
                // latest projection so `/expand` can append late retained
                // output in place of a stale snapshot.
                let node_id = self.presentation.last_folded_execution();
                // A late result may join a node whose interrupted primary card
                // Minimal already queued/printed (turn/end or a replay of that
                // typed fact). The shared fold still updates the node, but
                // print-once must not manufacture a second primary execution.
                // Suppression is by real node identity, never by text or
                // callId reuse.
                let already_has_unfinished_card =
                    node_id.is_some_and(|id| self.minimal_unfinished_card_ids.contains(&id));
                let promoted_job: Option<String> = node_id
                    .and_then(|node_id| self.presentation.node_by_id(node_id))
                    .and_then(|node| node.promoted_job.clone());
                if render_minimal
                    && let Some(tool) = self.tools.iter_mut().find(|t| t.call_id == call_id)
                {
                    tool.ok = !failed;
                    tool.failed = failed;
                }
                if call_id.is_empty() {
                    self.anonymous_running_tools = self.anonymous_running_tools.saturating_sub(1);
                } else {
                    self.running_tool_ids.remove(&call_id);
                }
                let name = self
                    .tools
                    .iter()
                    .find(|t| t.call_id == call_id)
                    .map(|t| t.name.clone())
                    .or_else(|| Some(projected_name.clone()))
                    .unwrap_or_else(|| "tool".into());
                if render_minimal && self.visibility.tool && !already_has_unfinished_card {
                    // Keep the printed snapshot on the same merged presenter
                    // view the replay path prints (`node.view`), so live and
                    // replay snapshot detail agree. Only the SAME resolved
                    // execution may donate that view; an unresolved node
                    // keeps the current event data rather than guessing.
                    let merged_view = node_id
                        .and_then(|node_id| self.presentation.node_by_id(node_id))
                        .filter(|node| {
                            call_id.is_empty() || node.execution_call_id() == Some(call_id.as_str())
                        })
                        .and_then(|node| node.presenter_view().cloned());
                    let view = merged_view.or_else(|| view.clone());
                    // Minimal is print-once and has no group header. Never
                    // merge members by name (that loses the individual object
                    // and identity); every settled call prints its own card.
                    self.queue_commit(PendingCommit::Tool {
                        name,
                        ok: !failed,
                        // A real result ends any interrupted state; the node is
                        // the live source for this fact.
                        unfinished: false,
                        view,
                        reason,
                        promoted_job,
                        node_id,
                        started_at: None,
                        finished_at: None,
                    });
                }
                if render_minimal {
                    self.tools.retain(|t| t.call_id != call_id);
                }
                if render_minimal {
                    self.release_frontier_if_unblocked();
                }
                true
            }
            Some(PresentationMutation::Step {
                step: Some(step), ..
            }) => {
                self.current_step = *step;
                if render_minimal && self.visibility.step {
                    self.queue_commit(PendingCommit::Step(*step));
                }
                true
            }
            Some(PresentationMutation::Step { step: None, .. }) => true,
            Some(PresentationMutation::Turn {
                turn,
                reason,
                usage,
                decode_stats: _,
            }) => {
                // turn/start → running. turn/end is the authoritative idle
                // boundary and always carries `reason` in the DSH payload
                // (turn/start does not).
                let ended = reason.is_some();
                self.retry = RetryState::default();
                if let Some(turn) = turn {
                    self.current_turn = *turn;
                }
                if ended {
                    // `turn/end` is the hard lifecycle boundary. A failed or
                    // aborted turn may have no assistant/message settle event,
                    // so clear only live projections here; pending committed
                    // blocks remain queued for the normal ack path.
                    if render_minimal {
                        self.live.reset();
                        self.live_thinking.reset();
                        self.tools.clear();
                    }
                    self.running_tool_ids.clear();
                    self.anonymous_running_tools = 0;
                    self.approvals.clear();
                    let replaying_history = self
                        .brand_replay_through
                        .is_some_and(|through| ev.seq <= through);
                    // A live is settled by its provider receipt. On
                    // rebind the control tier may precede historical turn/end,
                    // so only clear questions on live turn/end boundaries.
                    if !replaying_history {
                        self.questions.retain(|question| question.review.is_some());
                        // turn/end 是硬生命周期边界——卡片随边界清空，park
                        // 标志必须一起摘掉，否则跨 turn 泄漏并降级下一张卡。
                        if self.questions.is_empty() {
                            self.reset_blocking_park();
                        }
                    }
                    if render_minimal {
                        self.frontier_barrier = None;
                    }
                    // project the runtime/session failure state as a
                    // low-key error block (reason + steer hint pointing at
                    // DSH's own capabilities — the TUI owns no retry policy).
                    if let Some(reason) = reason
                        && render_minimal
                        && let Some(block) = failure_block(reason)
                    {
                        // Failed endpoints are red; cancellation/block/unknown
                        // endpoints keep the warning tone (never mislabelled as
                        // failures). Official vocabulary owns the split.
                        self.queue_commit(PendingCommit::Error {
                            missing_image: crate::fullscreen::missing_image(block.code.as_deref()),
                            text: block.line(),
                            failed: turn_outcome(reason) == TurnOutcome::Failed,
                        });
                    }
                    if render_minimal {
                        if let Some(title) = self.presentation.change_summary(ev.seq) {
                            self.queue_commit(PendingCommit::Marker(title.to_owned()));
                        }
                        if let Some((label, body)) = self.presentation.minimal_delivery(ev.seq) {
                            self.queue_commit(PendingCommit::Info {
                                label,
                                body,
                                item: "deliverables".into(),
                                body_visible: true,
                            });
                        }
                    }
                    // /: cancelling 提示随 turn/end 复原。
                    self.cancelling = false;
                    self.turn_clock.started_at = None;
                    // The waiting clock belongs to the turn that just
                    // ended; the next turn starts from zero.
                    self.clear_turn_wait_clock();
                    self.streaming_thinking = false;
                    self.streaming_assistant = false;
                    // a failed turn leaves the host Inbox unclaimed rows
                    // behind and the host does not wake an idle Inbox by
                    // itself. Name the pause (visible strip, no focus steal)
                    // so the rows do not sit unexplained.
                    if reason
                        .as_ref()
                        .is_some_and(|reason| turn_outcome(reason) == TurnOutcome::Failed)
                    {
                        let has_unclaimed = self.submission_queue.unclaimed_host_count() > 0;
                        if has_unclaimed {
                            self.submission_queue
                                .set_pause(tr(k::QUEUE_PAUSE_REASON_MODEL).to_string());
                            // Keep the strip on screen in both modes without
                            // taking the keyboard: the user does not lose
                            // typing, and `/queue` gives the actions.
                            if !self.submission_queue.is_open() {
                                self.submission_queue.auto_open_edge(0);
                            }
                        }
                    }
                    // （回合完成标记）：completed 的 turn/end 落一条
                    // dim 行「● 回合完成 · Xs」（Grok `Worked for Xs` 锚点）。
                    // 耗时 = turn/start → turn/end 信封时间差；缺任一侧不显示
                    // 数值（宁缺毋错）。failure/cancel 终点走 failure_block
                    // 通路（上方），不落完成标记。
                    // 回合 token 聚合折进同一标记行
                    //（「● 回合完成 · Xs · ↑2.7k ↓609」）——Minimal 的
                    // scrollback 不可重渲，标记行即折叠呈现位。
                    // 回合完成 = 失焦通知事件（事件循环
                    // 排水写出；无用量数据的回合也通知完成本身）。
                    let completed = reason
                        .as_ref()
                        .and_then(|r| r.get("kind"))
                        .and_then(|k| k.as_str())
                        == Some("completed");
                    if completed {
                        // Per-turn info: the durable
                        // turn/start → turn/end elapsed, the official turn
                        // total and the local end clock ride the same Worked
                        // label in both modes. `turnTiming` gates the whole
                        // summary; any missing piece is omitted, never `0`.
                        let elapsed = turn_elapsed_ms(self.turn_clock.event_started_at, ev.time)
                            .map(format_duration_turn);
                        let ended =
                            format_clock_local(ev.time, self.presentation.tz_offset_minutes());
                        let marker_text = turn_completion_text(
                            self.minimal_item_on("turnTiming"),
                            elapsed.as_deref(),
                            usage.as_ref().map(|usage| usage.total_tokens),
                            ended.as_deref(),
                        )
                        .text;
                        self.notify_pending
                            .push(crate::notify::NotifyEvent::TurnCompleted {
                                summary: elapsed.clone().unwrap_or_else(|| "—".into()),
                            });
                        // The Worked row itself stays gated by turnBoundary:
                        // when it is off, the per-turn suffix follows it away
                        // in Fullscreen and Minimal alike.
                        if render_minimal && self.minimal_item_on("turnBoundary") {
                            self.queue_commit(PendingCommit::Marker(format!("● {marker_text}")));
                        }
                    } else {
                        self.notify_pending
                            .push(crate::notify::NotifyEvent::TurnIdle);
                    }
                    self.turn_clock.event_started_at = None;
                    self.status = AgentStatus::Idle;
                } else {
                    // turn 墙钟起点（回合计时 + 完成标记耗时）。
                    // 回合早于本次绑定开始（首次/重复/延迟 replay、切回会话）时，
                    // 起点必须仍锚在 durable `turn/start.time`，不能重置成画面
                    // 到达时刻；否则切回后计时从 0 重新走。映射到本地单调
                    // `Instant` 后，后续帧不再依赖墙钟（系统时间回拨不影响）；
                    // 缺失/非法/未来时间退化为「现在」，超大跨度由
                    // `checked_sub` 兜底（不 panic）。
                    self.turn_clock.started_at = Some(turn_timer_anchor(ev.time));
                    self.turn_clock.event_started_at = ev.time;
                    self.status = AgentStatus::Running;
                    // a new turn clears the paused-queue strip and
                    // restarts the waiting clock from zero.
                    self.submission_queue.clear_pause();
                    self.clear_turn_wait_clock();
                    // 标题进运行态（仅 OSC 2，无通知体）。
                    self.notify_pending
                        .push(crate::notify::NotifyEvent::TurnStarted);
                }
                true
            }
            Some(PresentationMutation::ApprovalRequest {
                request_id,
                tool_name,
                key,
                call_id,
                reason,
            }) => {
                if request_id.is_some()
                    && self.approvals.iter().any(|a| a.request_id == *request_id)
                {
                    return true;
                }
                if self.approvals.is_empty() && self.questions.is_empty() {
                    self.reset_blocking_park();
                }
                // callId 关联同 callId 工具调用节点
                // 的 view/args → 参数预览（Rust 侧配对，fullscreen 节点本就
                // 持久存 call_id+view）。同一配对再取完整原始
                // 参数，新卡一律从折叠态开始。缺/空/重复 callId 时配对为
                // None（不猜身份），key 仍按宿主原值回传审批结果。
                let candidates = self
                    .presentation
                    .approval_candidates(call_id.as_deref(), tool_name);
                let detail = call_id
                    .as_deref()
                    .filter(|_| candidates.len() == 1)
                    .and_then(|id| self.presentation.approval_call_detail(id));
                let (preview, patch_targets, argument_lines) = match detail {
                    Some(detail) => (
                        Some(detail.preview),
                        detail.patch_targets,
                        detail
                            .arguments
                            .as_deref()
                            .map(prepare_approval_argument_lines),
                    ),
                    None => (None, Vec::new(), None),
                };
                self.approvals.push_back(PendingApproval {
                    request_id: request_id.clone(),
                    candidates,
                    key: key.clone(),
                    tool_name: tool_name.clone(),
                    reason: reason.clone(),
                    preview,
                    patch_targets,
                    argument_lines,
                    argument_wrap: None,
                    expanded: false,
                    scroll: 0,
                    view_rows: 0,
                    scroll_max: 0,
                    buttons: Vec::new(),
                    cursor: usize::from(tool_name == "apply_patch"),
                    hint_shown: true,
                });
                // 审批到达 = 通知事件（失焦提醒面）。
                self.notify_pending
                    .push(crate::notify::NotifyEvent::ApprovalArrived {
                        tool: tool_name.clone(),
                    });
                if render_minimal {
                    self.block_frontier();
                }
                self.status = AgentStatus::WaitingApproval;
                true
            }
            Some(PresentationMutation::Retry {
                failure,
                attempt,
                max_attempts,
            }) => {
                // DSH-owned retry: project only — the message stays
                // the provider failure the runtime is retrying.
                self.retry.failure = failure.clone();
                self.retry.attempt = *attempt;
                self.retry.max_attempts = *max_attempts;
                // The wait starts now; a fresh retry event restarts it.
                self.retry.started_at = Some(Instant::now());
                self.dirty = true;
                true
            }
            Some(PresentationMutation::RetryStarted) => {
                // The next attempt began: the retry wait is over.
                self.retry = RetryState::default();
                true
            }
            _ => false,
        }
    }

    /// `apply` 的事件族 reducer：族内臂顺序与原单一 match 完全一致，族间按调用顺序短路。
    fn apply_ledger_family(
        &mut self,
        ev: &PresentationEvent,
        mutation: Option<&PresentationMutation>,
        render_minimal: bool,
    ) -> bool {
        let _ = ev;
        match mutation {
            Some(PresentationMutation::ApprovalDecided {
                request_id: Some(request_id),
                outcome,
            }) => {
                let Some(index) = self
                    .approvals
                    .iter()
                    .position(|a| a.request_id.as_ref() == Some(request_id))
                else {
                    return true;
                };
                let approval = self.approvals.remove(index).unwrap();
                if outcome != "allowed-once" {
                    self.presentation
                        .stop_approval_activity(&approval.candidates);
                }
                if render_minimal {
                    self.queue_commit(PendingCommit::Marker(format!(
                        "? approval · {} · {}",
                        approval.tool_name, outcome
                    )));
                }
                if index == 0 && self.questions.is_empty() {
                    self.reset_blocking_park();
                }
                if self.has_pending_approval() {
                    return true;
                }
                if render_minimal {
                    self.release_frontier_if_unblocked();
                }
                if self.status == AgentStatus::WaitingApproval {
                    self.status = AgentStatus::Running;
                    self.notify_pending
                        .push(crate::notify::NotifyEvent::ApprovalResumed);
                }
                true
            }
            Some(PresentationMutation::SessionMeta) => {
                // Meta envelope events do not change agent status.
                true
            }
            Some(PresentationMutation::CompactionStart { id }) => {
                // compaction start — Minimal prints no pending row (the
                // success path's replace line covers the lifecycle); the slot
                // only gates the orphan marker at end-seed / log tail.
                self.minimal_compaction_pending = Some(id.clone());
                true
            }
            Some(PresentationMutation::CompactionSummary { .. }) => {
                // compaction summary — advisory metadata. No agent status
                // change.
                true
            }
            Some(PresentationMutation::CompactionEnd { id, error }) => {
                // Minimal mirrors the Fullscreen
                // pairing discipline. The failure marker prints ONLY for a
                // MATCHED end (the open id), and a matched end — success or
                // error — clears the pending slot. A mismatched/orphan end
                // prints nothing and does NOT clear the slot: the unrelated
                // open start keeps waiting for its own end (or end-seed / log
                // tail), and blaming it with this end's error would be wrong.
                if self
                    .minimal_compaction_pending
                    .as_ref()
                    .is_some_and(|open| open == id)
                {
                    self.minimal_compaction_pending = None;
                    if render_minimal && let Some(err) = error {
                        self.queue_commit(PendingCommit::Marker(
                            tw!(k::FS_MINIMAL_FAILED, "err" => err),
                        ));
                    }
                }
                true
            }
            Some(PresentationMutation::CompactionPrune { .. }) => {
                // compaction prune — its price rides the following replace
                // line in Fullscreen; Minimal only prints the replace line.
                true
            }
            Some(PresentationMutation::ImageOffload { targets }) => {
                // host-facts: one dim marker line per target (the same
                // localized segments the Fullscreen marker folds). Read-only
                // budget fact — no agent status change.
                if render_minimal {
                    for target in targets {
                        self.queue_commit(PendingCommit::Marker(format!(
                            "{} · {}",
                            tr(k::FS_IMAGE_OFFLOADED),
                            target.label()
                        )));
                    }
                }
                true
            }
            Some(PresentationMutation::RequestHeaderChange { .. }) => {
                // model/config change meta row (Fullscreen renders it;
                // Minimal stays quiet). No agent status change.
                true
            }
            Some(PresentationMutation::RequestContext { .. }) => {
                // routing context meta row (Fullscreen renders it;
                // Minimal stays quiet). No agent status change.
                true
            }
            Some(PresentationMutation::SessionEndSeed) => {
                // session/end-seed — orphan resolution. The orphan marker
                // prints ONCE via the Minimal print-once frontier, and ONLY
                // when a compaction start is actually open (a seed without an
                // open compaction prints nothing). The end-seed semantics
                // judge ANY open bracket as belonging to an already-ended
                // lifecycle, so the slot clears unconditionally — matching the
                // Fullscreen fold's unconditional orphan settle.
                if render_minimal && self.minimal_compaction_pending.is_some() {
                    self.queue_commit(PendingCommit::Marker(tr(k::FS_MINIMAL_INTERRUPTED).into()));
                }
                self.minimal_compaction_pending = None;
                true
            }
            Some(PresentationMutation::TodoWrite { .. }) => {
                // Todo is folded into PresentationModel and rendered from
                // its bounded live projection; it never becomes scrollback.
                true
            }
            _ => false,
        }
    }

    /// `apply` 的事件族 reducer：族内臂顺序与原单一 match 完全一致，族间按调用顺序短路。
    fn apply_shell_family(
        &mut self,
        ev: &PresentationEvent,
        mutation: Option<&PresentationMutation>,
    ) -> bool {
        match mutation {
            None if matches!(
                ev.kind.as_str(),
                kind::USER_TERMINAL_SNAPSHOT
                    | kind::USER_TERMINAL_OUTPUT
                    | kind::USER_TERMINAL_STATE
            ) =>
            {
                self.user_terminal.apply(ev, self.session_id.as_deref());
                true
            }
            None if ev.kind == kind::IMAGE_SUBMIT_ACCEPTED => {
                // 图片提交握手 ack。清 pending（chip 已在 submit 时随
                // textarea 清空；admission 成功不需要恢复）。
                self.resolve_pending_image_submit(&ev.payload);
                true
            }
            None if ev.kind == kind::IMAGE_SUBMIT_REJECTED => {
                // 图片提交握手 rejected。把 raw_text + chips 副本放回
                // composer（best-effort：chip 的 element_id 已失效，重建只
                // 还元数据 + 文本，textarea 侧元素由 run_tui 帧循环顶部重建）。
                self.restore_pending_image_submit(&ev.payload);
                true
            }
            None if ev.kind == kind::SHELL_SUBMIT_QUEUED => {
                // shell submit queued — the submit path already saved the
                // backup as `accepted=false`; a duplicate queued receipt never
                // regresses an accepted slot.
                self.acknowledge_shell_submit_queued(&ev.payload);
                true
            }
            None if ev.kind == kind::SHELL_SUBMIT_ACCEPTED => {
                self.accept_shell_submit(&ev.payload);
                true
            }
            None if ev.kind == kind::SHELL_SUBMIT_REJECTED => {
                // shell submit rejected/denied — restore the draft. Works
                // for both queued and accepted states: the same restore path
                // matches by submissionId only, so a late `denied` after an
                // earlier `accepted` still restores the backup.
                self.restore_pending_shell_submit(&ev.payload);
                true
            }
            _ => false,
        }
    }

    /// `apply` 的事件族 reducer：族内臂顺序与原单一 match 完全一致，族间按调用顺序短路。
    fn apply_fallback_family(
        &mut self,
        ev: &PresentationEvent,
        mutation: Option<&PresentationMutation>,
        render_minimal: bool,
        _durable: bool,
    ) -> bool {
        let _ = ev;
        match mutation {
            Some(PresentationMutation::Generic { title, body }) => {
                // intercept `dsh-build/shell` lifecycle events. These are
                // known kinds with a specific payload shape; they must NOT
                // fall through to the generic fallback. If parsing fails
                // (malformed), fall through to the generic path below.
                if ev.kind == "dsh-build/shell" {
                    if let Some(block) = ShellBlock::from_event_payload(&ev.payload) {
                        // Latest-wins: only update if this seq is newer.
                        let eid = block.execution_id.clone();
                        let should_update = self
                            .shell_blocks
                            .get(&eid)
                            .is_none_or(|existing| block.seq >= existing.seq);
                        if should_update {
                            // Notice fold-back: record the messageId for
                            // user_message suppression when the event carries
                            // a noticeDelivery state.
                            if let Some(msg_id) = &block.message_id {
                                match block.notice_delivery.as_deref() {
                                    Some("pending") => {
                                        self.shell_notice_message_ids.insert(msg_id.clone());
                                    }
                                    Some("injected" | "failed") => {
                                        self.shell_notice_message_ids.remove(msg_id);
                                    }
                                    _ => {}
                                }
                            }
                            // Clean up the recent pool on terminal states.
                            // The submissionId from the durable event is used
                            // to identify which pending entry to remove.
                            if let Some(sub_id) = &block.submission_id {
                                self.cleanup_shell_terminal(sub_id, &block.state);
                            }
                            // Queued/running live in the live viewport
                            // from `shell_blocks` — they do NOT enter `pending`
                            // (which would commit them to scrollback via insert_before).
                            // Every terminal state (success/error/denied/cancelled/dropped)
                            // pushes one PendingCommit::Shell, committing exactly once.
                            // denied/dropped remain visible as honest outcomes even though
                            // the following rejected control also restores the draft.
                            // Duplicate/older-seq events never re-commit.
                            let is_terminal = matches!(
                                block.state.as_str(),
                                "success" | "error" | "denied" | "cancelled" | "dropped"
                            );
                            if is_terminal && !self.shell_committed_lookup.contains(&eid) {
                                let commit = block.to_pending_commit();
                                self.queue_commit(commit);
                                // Bounded ordered identity/order: the VecDeque is
                                // the authoritative "already committed" record
                                // (evict oldest at cap 256); the HashSet is a
                                // lookup companion (O(1) contains).
                                self.shell_committed.push_back(eid.clone());
                                self.shell_committed_lookup.insert(eid.clone());
                                while self.shell_committed.len() > 256 {
                                    if let Some(oldest) = self.shell_committed.pop_front() {
                                        // Only evict from the lookup when it's
                                        // still the oldest committed id; if a
                                        // duplicate insert happened, the lookup
                                        // may already be gone, which is fine —
                                        // we're evicting the oldest entry, not
                                        // the newest.
                                        self.shell_committed_lookup.remove(&oldest);
                                    }
                                }
                            }
                            if is_terminal {
                                // 纠偏②（golden 发现②）: a
                                // manual `!` shell never sees a turn/end, so
                                // the cancelling grace set by the busy-Esc
                                // cancel must be cleared by the shell node
                                // reaching its terminal state — that IS the
                                // cancel completing. Without this the
                                // row stays「取消中… · 队列 N」forever.
                                self.cancelling = false;
                                // Minimal's live state is only for queued/running.
                                // Once a block has been committed (or was
                                // already committed in a previous event), the
                                // live block is no longer needed — Fullscreen
                                // owns its own presentation nodes and never
                                // reads `shell_blocks`. Removing the terminal
                                // block here keeps `shell_blocks` bounded to
                                // the in-flight set only.
                                self.shell_blocks.remove(&eid);
                            } else {
                                self.shell_blocks.insert(eid.clone(), block);
                            }
                        }
                        // Advance the shell block display.
                        self.dirty = true;
                        return true;
                    }
                    // Malformed: fall through to generic fallback.
                }
                // Unknown kinds are legal (DSH forbids exhaustive assertNever);
                // never silently dropped — every unknown event is retained as
                // a Generic node. The default Chat hides debug nodes, while a
                // later debug visibility change can release the retained node.
                self.unknown_count += 1;
                if render_minimal {
                    let node = PendingCommit::Generic {
                        title: title.clone(),
                        body: Some(body.clone()),
                        item: Some("unknownFallback".into()),
                    };
                    if self.minimal_item_on("unknownFallback") {
                        self.queue_commit(node);
                    } else {
                        self.retain_hidden_unknown(node);
                    }
                }
                true
            }
            Some(PresentationMutation::Info {
                item, label, body, ..
            }) => {
                if render_minimal {
                    // Always keep the typed row with its category until the
                    // commit frontier. The current item is re-evaluated at
                    // commit time (and on config change), so a Verbose row
                    // that becomes pending before a Default switch cannot
                    // leak; unknown rows use the existing bounded retention.
                    let node = PendingCommit::Info {
                        label: label.clone(),
                        body: (!body.is_empty()).then(|| body.clone()),
                        item: item.clone(),
                        body_visible: false,
                    };
                    if item == "unknownFallback" && !self.minimal_item_on(item) {
                        self.retain_hidden_unknown(node);
                    } else {
                        self.queue_commit(node);
                    }
                }
                true
            }
            Some(PresentationMutation::Title { title }) => {
                // title is existing session state (header/exit summary),
                // never a new chat row and never a second title surface.
                let title = title.trim();
                if !title.is_empty() {
                    self.session_title = Some(title.to_string());
                }
                true
            }
            None => true,
            _ => false,
        }
    }
}
