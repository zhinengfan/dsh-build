//! Session identity, replay watermarks, and projection resets.

use super::*;

use crate::dto::control::ChatStart;
use crate::tui::submission_recovery::SwitchDraft;

/// the durable presentation vocabulary a checkpoint may carry. A preview
/// paints an already-projected log tail, so only kinds the fold renders as
/// display content are admissible. Window-control and lifecycle kinds
/// (`chat_start`, `session_reset`, pickers, input locks, `job_output`,
/// `user_message_update`, …) must never ride a checkpoint — even with the
/// `control` flag omitted — so a corrupted preview cannot rewrite the mounted
/// window's identity or dispatch through the control reducers. Anything
/// outside this list (including extension vocabulary) is a whole-preview
/// clean miss; the host falls back to the full replay.
fn is_preview_kind(kind: &str) -> bool {
    matches!(
        kind,
        kind::USER_MESSAGE
            | kind::ASSISTANT_ATTEMPT
            | kind::ASSISTANT_MESSAGE
            | kind::TOOL_CALL
            | kind::TOOL_RESULT
            | kind::STEP
            | kind::TURN
            | kind::APPROVAL_REQUEST
            | kind::APPROVAL_DECIDED
            | kind::SHELL_PROMPT
            | kind::SESSION_META
            | kind::UNKNOWN
            | kind::COMPACTION_START
            | kind::COMPACTION_SUMMARY
            | kind::COMPACTION_END
            | kind::COMPACTION_PRUNE
            | kind::REQUEST_HEADER
            | kind::REQUEST_CONTEXT
            | kind::SESSION_END_SEED
            | kind::IMAGE_OFFLOAD
            | kind::TODO_WRITE
            | kind::JOB_REGISTERED
            | kind::JOB_SETTLED
            | kind::LLM_RETRY
            | kind::LLM_RETRY_STARTED
            // Kinds the host projection emits for durable role messages and
            // shell records that have no dedicated Rust constant; the fold
            // renders them through the generic/shell paths.
            | "system_message"
            | "developer_message"
            | "workspace_changes"
            | "dsh-build/shell"
    )
}

/// Strictly decode one preview's inner tail. Every field must be valid before
/// any row is applied; any failure is a clean miss for the whole checkpoint.
fn parse_preview_frames(ev: &PresentationEvent, session: &str) -> Option<Vec<PresentationEvent>> {
    let from = ev.payload.get("fromSeq").and_then(|v| v.as_u64())?;
    let through = ev.payload.get("throughSeq").and_then(|v| v.as_u64())?;
    // A u32 range, and a non-empty span.
    if through < from || through > u64::from(u32::MAX) {
        return None;
    }
    let raw = ev.payload.get("events").and_then(|v| v.as_array())?;
    if raw.is_empty() {
        return None;
    }
    let mut frames = Vec::with_capacity(raw.len());
    let mut min = u32::MAX;
    let mut max = 0u32;
    let mut prev: Option<u32> = None;
    for value in raw {
        let frame: PresentationEvent = serde_json::from_value(value.clone()).ok()?;
        if frame.is_control() || frame.is_transient() || frame.seq == u32::MAX {
            return None;
        }
        // only the durable display vocabulary may ride a checkpoint.
        if !is_preview_kind(&frame.kind) {
            return None;
        }
        // Mirror the TS checkpoint gate: a `user_message` frame must carry a
        // non-empty string body. A content-less frame paints nothing and must
        // not claim a window.
        if frame.kind == kind::USER_MESSAGE {
            let content = frame
                .payload
                .get("content")
                .and_then(serde_json::Value::as_str);
            if content.is_none_or(|text| text.is_empty()) {
                return None;
            }
        }
        // the tail is strictly seq-ordered. A reversed or duplicated
        // delivery cannot claim the declared window (min/max alone accepted
        // a reversed [2, 1] tail).
        if prev.is_some_and(|prev| frame.seq <= prev) {
            return None;
        }
        prev = Some(frame.seq);
        if frame
            .session_id
            .as_deref()
            .is_some_and(|candidate| candidate != session)
        {
            return None;
        }
        let seq = u64::from(frame.seq);
        if seq < from || seq > through {
            return None;
        }
        min = min.min(frame.seq);
        max = max.max(frame.seq);
        frames.push(frame);
    }
    // The declared window must name exactly the frames it carries: a truncated
    // or reordered tail cannot claim a wider interval than it contains.
    if u64::from(min) != from || u64::from(max) != through {
        return None;
    }
    Some(frames)
}

impl TimelineModel {
    /// Test seam: run the full session-projection reset (new session binding).
    #[doc(hidden)]
    pub fn reset_session_projection_for_test(&mut self) {
        self.reset_session_projection();
    }

    /// Unit 5B: install one optimistic viewport preview.
    ///
    /// The rows are the already-projected tail of the SAME log, delivered as a
    /// control frame. Three guardrails hold here:
    /// - fullscreen only — Minimal's print-once contract never sees speculative
    ///   rows, so this is a no-op in that mode;
    /// - the whole frame set is validated BEFORE anything is applied: outer
    ///   and inner session ids, a non-empty event array, the declared
    ///   `fromSeq`/`throughSeq` window, and every frame's kind/seq/durability.
    ///   Any invalid field makes the checkpoint a clean miss (never a partial
    ///   paint, never a rollback);
    /// - only a NEW window is accepted: a preview naming the mounted session,
    ///   or one that does not advance the generation, belongs to a superseded
    ///   switch or a duplicate delivery and is dropped;
    /// - the durable watermark and the ↑ prompt history never move — the frame
    ///   itself is control, and the inner frames fold under `preview_fold`.
    ///
    /// A preview is replaced by the first real `session_reset` for its window
    /// (see that arm) or cleared by {@link Self::apply_session_preview_clear}.
    fn apply_session_preview(&mut self, ev: &PresentationEvent) {
        let Some((window, frames)) = self.admit_session_preview(ev) else {
            return;
        };
        let incoming = window.session_id.as_str();
        let incoming_generation = u64::try_from(window.generation).unwrap_or(0);
        // Rebuild the presentation from the preview tail only. Identity,
        // generation and session-derived state are bound here so a later real
        // replay's reset is a normal wholesale replacement.
        //
        // The resume loading hint survives the intermediate reset: the host
        // handle is not attached yet, input stays latched, and the hint is the
        // only cue that the visible tail is still speculative.
        let loading = self.resume_loading.take();
        self.remember_reading_position();
        self.reset_session_projection();
        self.resume_loading = loading;
        self.adopt_session_identity(Some(incoming.to_owned()), None);
        self.generation = Some(incoming_generation);
        self.presentation.set_session_id(self.session_id.clone());
        self.presentation.begin_history_fold();
        self.preview_fold = true;
        for frame in &frames {
            self.apply(frame);
        }
        self.preview_fold = false;
        self.presentation.end_history_fold();
        // A preview produces no notifications and no authoritative tail: the
        // log's real hydration owns both.
        self.take_pending_notifications();
        self.preview_window = Some(window);
        self.dirty = true;
    }

    /// The complete admission decision for one preview, extracted so the
    /// runtime loop can ask whether a `session_preview` WILL be applied
    /// before it commits the outgoing-session stash: a rejected preview
    /// never mounts, so the stash must not move the mounted session's nodes
    /// or tracking proof out from under the live screen.
    fn admit_session_preview(
        &self,
        ev: &PresentationEvent,
    ) -> Option<(crate::bridge::DisplayWindow, Vec<PresentationEvent>)> {
        if self.screen_mode != ScreenMode::Fullscreen {
            return None;
        }
        let Some(window) = crate::bridge::DisplayWindow::from_payload(&ev.payload) else {
            return None;
        };
        let incoming = window.session_id.as_str();
        let incoming_generation = u64::try_from(window.generation).unwrap_or(0);
        let Some(frames) = parse_preview_frames(ev, incoming) else {
            return None;
        };
        // A preview is only meaningful when it announces a STRICTLY NEWER
        // window than what is mounted (the switch source, or the preview
        // already on screen), so a stale older-generation preview can never
        // replace a newer one.
        if let Some(mounted) = self.preview_window.as_ref() {
            if mounted.session_id == incoming && mounted.generation >= window.generation {
                return None;
            }
            if mounted.generation >= window.generation {
                return None;
            }
        }
        if self.session_id.as_deref() == Some(incoming) && self.preview_window.is_none() {
            return None;
        }
        if incoming_generation <= self.generation.unwrap_or(0) {
            return None;
        }
        Some((window, frames))
    }

    /// whether this model would apply a `session_preview` control right
    /// now — the exact admission guards of [`Self::apply_session_preview`],
    /// evaluated without mutating anything. The runtime stash gate uses this
    /// so a late, rejected preview can never evict the mounted session's
    /// folded history, watermark or ↑ prompt history.
    pub fn session_preview_will_apply(&self, ev: &PresentationEvent) -> bool {
        self.admit_session_preview(ev).is_some()
    }

    /// Unit 5B: drop the optimistic preview. Addressed to the exact mounted
    /// `(sessionId, generation)`; a late rollback for another window is a
    /// no-op. The projection is emptied so no speculative row survives; the
    /// caller's normal bind then refills it from the real replay.
    fn apply_session_preview_clear(&mut self, ev: &PresentationEvent) {
        let Some(window) = crate::bridge::DisplayWindow::from_payload(&ev.payload) else {
            return;
        };
        if self.preview_window.as_ref() != Some(&window) {
            return;
        }
        self.clear_session_preview();
    }

    /// Unit 5B: drop the optimistic preview (rollback, close, a superseded
    /// switch). The projection is emptied so no speculative row survives; the
    /// caller's normal bind then refills it from the real replay.
    pub(crate) fn clear_session_preview(&mut self) {
        if self.preview_window.take().is_none() {
            return;
        }
        self.reset_session_projection();
        self.dirty = true;
    }

    /// `apply` 的事件族 reducer：族内臂顺序与原单一 match 完全一致，族间按调用顺序短路。
    pub(super) fn apply_session_family(
        &mut self,
        ev: &PresentationEvent,
        mutation: Option<&PresentationMutation>,
    ) -> bool {
        match mutation {
            None if ev.kind == kind::SESSION_RESET => {
                let previous_session = self.session_id.clone();
                let previous_generation = self.generation;
                let leaving_review = self.has_plan_review();
                self.remember_reading_position();
                // Unit 5B: the real hydration for the previewed window has
                // arrived. The reset replaces the optimistic rows wholesale;
                // do not treat the frame as a rollback of the preview.
                self.preview_window = None;
                // A full replay rebuilds history from the target session’s log.
                let incoming_session = ev
                    .payload
                    .get("sessionId")
                    .and_then(|v| v.as_str())
                    .map(String::from);
                self.reset_session_projection();
                self.resume_writing();
                self.presentation.pending_reading = incoming_session
                    .as_deref()
                    .and_then(|id| self.reading_positions.take(id));
                self.adopt_session_identity(incoming_session, ev.payload["instance"].as_str());
                self.generation = ev.payload.get("generation").and_then(|v| v.as_u64());
                if leaving_review
                    && previous_session != self.session_id
                    && let Some(id) = &previous_session
                {
                    self.set_transient_notice(
                        tw!(k::PLAN_REVIEW_AWAY, "id" => crate::selection::truncate(id, 16)),
                    );
                }
                if previous_session != self.session_id || previous_generation != self.generation {
                    self.config_saves = Default::default();
                }
                // inherited-history ship is judged against the active
                // session. The replay batch that follows this control carries
                // copied `job/registered` facts whose `owner` is the parent
                // session; they are historical facts, never local controls.
                self.presentation.set_session_id(self.session_id.clone());
                if let Some(pending) = &mut self.pending_input_ownership
                    && pending.flush_on_unlock
                {
                    // The host lock has already adopted this handoff. Rebind
                    // its identity to the session that is about to receive
                    // the post-switch composer text; it remains composer-
                    // bound and can never be picked up by a new picker.
                    pending.session_id = self.session_id.clone();
                    pending.generation = self.generation;
                    pending.state = PendingInputState::ReturnToComposer;
                }
                // 会话派生状态随重绑清场——权限环与品牌 hero 属于
                // 上一会话的呈现态（新会话若为空会话，chat_start 会重新置位
                // hero）；打开中的确认面已由 reset_session_projection 清场
                // （危险确认不跨会话存活）。
                self.permission_ring = None;
                self.brand_cwd = None;
                self.pending_branch_notice = None;
                // Each window owns its draft. A fresh branch starts empty
                // unless its command supplied an explicit prefill.
                let previous = std::mem::take(&mut self.resume_wait);
                if ev.payload["sessionSwitch"] == true {
                    if let Some(id) = ev.payload["resumeRequestId"]
                        .as_str()
                        .filter(|id| !id.is_empty())
                        && let Some(target) = crate::bridge::BoundWindow::from_payload(&ev.payload)
                        && match &previous {
                            ResumeWait::AwaitingAck {
                                op_id, target_id, ..
                            } => id == op_id && *target_id == target.window.session_id,
                            ResumeWait::InstallingDraft {
                                op_id, target: old, ..
                            } => id == op_id && old == &target,
                            ResumeWait::Idle => true,
                        }
                    {
                        self.resume_wait = ResumeWait::InstallingDraft {
                            op_id: id.to_owned(),
                            target,
                            since: Instant::now(),
                        };
                        self.recovery.schedule_switch(SwitchDraft::Hold);
                        if previous_session != self.session_id
                            && self.screen_mode == ScreenMode::Minimal
                        {
                            self.queue_commit(PendingCommit::Marker(tr(k::MINIMAL_RESUMED).into()));
                        }
                    } else {
                        self.recovery.schedule_switch(SwitchDraft::Restore);
                    }
                } else if previous.active() {
                    self.recovery.schedule_switch(SwitchDraft::Restore);
                }
                if previous.active() && !self.resume_wait.active() {
                    self.recovery
                        .settle_resume(self.session_id.as_deref(), false);
                }
                // `/fork <指令>` 成功进入子会话
                // 后，指令直接成为输入框里真实、可编辑、未发送的草稿 —— 不再
                // 走「灰色 ghost + Tab/→ 接受」那一步（本项取代 的 ghost
                // 交互，保留「绝不自动发送」）。载荷缺失 = 非 fork 路径，清场。
                // 帧循环把它写进 composer；草稿非空时不覆盖，避免吞掉用户文本。
                self.pending_draft_prefill = ev
                    .payload
                    .get("draftPrefill")
                    .and_then(|v| v.as_str())
                    .filter(|text| !text.trim().is_empty())
                    .map(String::from);
                // natural lock release (anti-deadlock self-heal
                // — see the `input_lock` field doc). The rebind batch IS the
                // transition settle; a lock may only exist here because the
                // very transition delivering this reset opened it.
                self.clear_input_lock();
                self.dirty = true;
                true
            }
            None if ev.kind == kind::CHAT_START => {
                let chat = ChatStart::from_payload(&ev.payload);
                self.presentation.fork_allowed = ev.payload["forkAllowed"].as_bool() == Some(true);
                let previous_session_id = self.session_id.clone();
                let previous_instance = self.instance.clone();
                let previous_generation = self.generation;
                // the chat-start control carries the session cwd as an
                // optional presentation string (never a Context
                // or service object). It is the base for local path
                // completion; missing → the process-cwd fallback at use time.
                self.session_cwd = chat.cwd.filter(|cwd| !cwd.is_empty());
                let incoming_session = chat.session_id;
                self.adopt_session_identity(incoming_session, ev.payload["instance"].as_str());
                // bind the presentation model's inherited-ship fence
                // to the session whose replay/live events follow this control.
                self.presentation.set_session_id(self.session_id.clone());
                self.presentation.set_session_cwd(self.session_cwd.clone());
                // 会话标题（退出摘要面）。
                self.session_title = chat.title.filter(|title| !title.is_empty());
                // chat_start 载荷历来不带 generation ——
                // 缺字段时**保留**现值（同批 session_reset 刚写入的
                // surface generation 不得被清回 None，否则 fork/rewind 确认
                // action 的 盖章恒为 None，TS admission 全部 fail-closed
                // 误拒）。载荷显式携带时才覆盖。
                if let Some(value) = chat.generation {
                    self.generation = Some(value);
                }
                if previous_session_id != self.session_id
                    || previous_generation != self.generation
                    || previous_instance != self.instance
                {
                    if self.resume_wait.active() {
                        self.resume_wait = ResumeWait::Idle;
                        self.recovery.schedule_switch(SwitchDraft::Restore);
                        self.recovery
                            .settle_resume(self.session_id.as_deref(), false);
                    }
                    self.config_saves = Default::default();
                }
                if (previous_session_id != self.session_id
                    || previous_generation != self.generation)
                    && let Some(pending) = &mut self.pending_input_ownership
                {
                    if pending.flush_on_unlock {
                        pending.session_id = self.session_id.clone();
                        pending.generation = self.generation;
                        pending.state = PendingInputState::ReturnToComposer;
                    } else {
                        pending.state = PendingInputState::ReturnToComposer;
                        pending.deadline = Instant::now();
                    }
                }
                // fork 来源链（父会话 id + 已折父标题，
                // 缺失即降级，仅呈现）。session_reset 已清场，这里重植新值。
                self.parent_session = chat.parent_session.filter(|id| !id.is_empty());
                self.parent_title = chat.parent_title.filter(|title| !title.is_empty());
                // Only a branch creation carries its source. Wait for the
                // replay so the notice lands below the inherited history.
                let through_seq = chat.replay_through_seq.and_then(|v| u32::try_from(v).ok());
                self.pending_branch_notice = match (chat.branch_source, through_seq) {
                    (Some(source), Some(through_seq)) if !source.id.is_empty() => self
                        .session_id
                        .clone()
                        .map(|session_id| crate::tui::PendingBranchNotice {
                            session_id,
                            through_seq,
                            source_id: source.id,
                            source_title: source.title.filter(|title| !title.is_empty()),
                        }),
                    _ => None,
                };
                // runtime image limits from the host's attachment
                // store (authoritative preflight; the DSH admission gate is
                // still final at submit time).
                self.image_limits = ImageLimits::from_chat_start(chat.image_limits.as_ref());
                // host timezone offset for timestamp rendering (JS
                // `getTimezoneOffset()` semantics — minutes BEHIND UTC;
                // UTC+8 → -480). Matches the actual existing behaviour: a
                // missing/malformed field RETAINS the previously applied
                // offset (the producer always sends it; a "missing → UTC"
                // wording remains a separately recorded pending-verification
                // discrepancy, not redefined here).
                if let Some(minutes) = chat.tz_offset_minutes {
                    self.presentation.set_tz_offset_minutes(minutes);
                }
                // 启动模式（`fullscreen|minimal`；载荷缺失
                // = 保持 fullscreen 默认）。只在本进程首个 chat_start 应用一次；
                // 控制层先于 durable 初始事件排水 —— 切 Minimal 后初始重放照走
                // live 提交路径（直接启动路径的 durable 事件先到，则由切入
                // 回放补齐，两条路径都收敛到同一 commit pass）。
                self.apply_startup_screen_mode(chat.startup_screen_mode.as_deref());
                self.brand_replay_through = through_seq;
                if self.brand_replay_through.is_none() {
                    self.show_empty_brand();
                }
                // natural lock release (anti-deadlock self-heal
                // — see the `input_lock` field doc); same settle rationale as
                // the session_reset arm, belt and braces for direct-start.
                self.clear_input_lock();
                self.dirty = true;
                true
            }
            None if ev.kind == kind::SESSION_PREVIEW => {
                // Unit 5B: a verified checkpoint tail for the window being
                // opened. It paints the settled rows NOW so the first frame is
                // visible while the real resume + hydration run behind it. The
                // frame is a CONTROL event: it must never advance the durable
                // watermark, never print in Minimal, and never survive as the
                // authoritative history — the real replay's `session_reset`
                // replaces it wholesale under the same window.
                self.apply_session_preview(ev);
                true
            }
            None if ev.kind == kind::SESSION_PREVIEW_CLEAR => {
                self.apply_session_preview_clear(ev);
                true
            }
            None if ev.kind == kind::COMMANDS => {
                // the ctx.commands registry view (names come from the
                // registry — never a hardcoded subset).
                self.commands.clear();
                self.unavailable_commands = ev.payload["unavailable"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|name| name.as_str().map(str::to_owned))
                    .collect();
                if let Some(raw) = ev.payload.get("commands").and_then(|v| v.as_array()) {
                    for cmd in raw {
                        if let Some(obj) = cmd.as_object() {
                            let name = obj
                                .get("name")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            if name.is_empty() {
                                continue;
                            }
                            // `submit_bare` is presentation metadata
                            // (absent = false → old payloads unchanged).
                            let submit_bare = obj
                                .get("submitBare")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false);
                            // `takesOverInput` ownership declaration
                            // (absent = false → old payloads unchanged).
                            let takes_over_input = obj
                                .get("takesOverInput")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false);
                            self.commands.push(CommandDesc {
                                name,
                                description: obj
                                    .get("description")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("")
                                    .to_string(),
                                input_hint: obj
                                    .get("input")
                                    .and_then(|v| v.get("hint"))
                                    .and_then(|v| v.as_str())
                                    .map(String::from),
                                submit_bare,
                                requires_input: obj
                                    .get("requiresInput")
                                    .and_then(|v| v.as_bool())
                                    .unwrap_or(false),
                                aliases: obj
                                    .get("aliases")
                                    .and_then(|v| v.as_array())
                                    .into_iter()
                                    .flatten()
                                    .filter_map(|v| v.as_str().map(String::from))
                                    .collect(),
                                takes_over_input,
                            });
                        }
                    }
                }
                // Re-open the menu if the user is mid-`/`/`$`-typing.
                self.refresh_open_menu_candidates();
                self.dirty = true;
                true
            }
            None if ev.kind == kind::SKILLS => {
                // user-invocable native skill rows for the current
                // Agent + cwd. Presentation only — the host resolves submit.
                self.skills.clear();
                if let Some(raw) = ev.payload.get("skills").and_then(|v| v.as_array()) {
                    for skill in raw {
                        let Some(obj) = skill.as_object() else {
                            continue;
                        };
                        let name = obj
                            .get("name")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        if name.is_empty() {
                            continue;
                        }
                        self.skills.push(SkillDesc {
                            name,
                            description: obj
                                .get("description")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string(),
                        });
                    }
                }
                self.refresh_open_menu_candidates();
                self.dirty = true;
                true
            }
            None if ev.kind == kind::RESUME_COMPLETE => {
                let data = &ev.payload;
                let Some(id) = data["requestId"].as_str() else {
                    return true;
                };
                match &self.resume_wait {
                    ResumeWait::AwaitingAck {
                        op_id,
                        source_instance,
                        generation,
                        ..
                    } if id == op_id
                        && data["rejected"] == true
                        && source_instance.is_some()
                        && generation.is_some()
                        && data["sourceInstance"].as_str() == source_instance.as_deref()
                        && data["sourceGeneration"].as_u64() == *generation
                        && self.instance == *source_instance
                        && self.generation == *generation =>
                    {
                        self.recovery
                            .settle_resume(self.session_id.as_deref(), false);
                    }
                    ResumeWait::InstallingDraft { op_id, target, .. }
                        if id == op_id
                            && data["rejected"] != true
                            && self.instance.as_ref() == Some(&target.instance)
                            && self.session_id.as_ref() == Some(&target.window.session_id)
                            && self.generation == u64::try_from(target.window.generation).ok()
                            && crate::bridge::BoundWindow::from_payload(data).as_ref()
                                == Some(target) =>
                    {
                        self.recovery.schedule_switch(SwitchDraft::Restore);
                        self.recovery
                            .settle_resume(self.session_id.as_deref(), true);
                    }
                    _ => return true,
                }
                self.resume_wait = ResumeWait::Idle;
                if self.transient_notice_text() == Some(tr(k::RESUME_WAIT_UNKNOWN)) {
                    self.transient_notice = None;
                }
                self.dirty = true;
                true
            }
            None if ev.kind == kind::INPUT_LOCK => {
                // (freeze contract): the host froze input for
                // a fork/switch transition. A host lock supersedes (upgrades)
                // any local latch; the pending-ownership buffer (if any — e.g.
                // `/new` typed text) is held until unlock so it can land in
                // whichever composer the transition settles into.
                let request_id = ev
                    .payload
                    .get("requestId")
                    .and_then(|v| v.as_str())
                    .filter(|id| !id.is_empty())
                    .map(String::from);
                self.input_lock = Some(InputLockState {
                    request_id: request_id.clone(),
                    deadline: None,
                });
                if let Some(pending) = &mut self.pending_input_ownership {
                    pending.flush_on_unlock = true;
                    pending.state = PendingInputState::ReturnToComposer;
                }
                self.dirty = true;
                true
            }
            None if ev.kind == kind::INPUT_UNLOCK => {
                let request_id = ev.payload.get("requestId").and_then(|v| v.as_str());
                self.release_input_lock(request_id);
                self.dirty = true;
                true
            }
            None if ev.kind == kind::DRAFT_RESTORE => {
                self.apply_draft_restore_control(ev);
                true
            }
            None if ev.kind == kind::SUBMISSION_STATUS => {
                self.check_submission_status(&ev.payload);
                true
            }
            None if ev.kind == kind::SUBMISSION_RECEIPT => {
                self.resolve_text_submission(&ev.payload);
                true
            }
            None if ev.kind == kind::COMMAND_RESULT => {
                // 命令反馈行按 outcome 分流（payload 可选 `outcome`
                // = "success"|"warning"|"error"；缺省 = 中性 —— 旧载荷/中性
                // 文案（契约）零前缀渲染，向后兼容）。
                // command_result = 该次 command-submit
                // 的宿主结算 —— 成功 toast 之前 picker/lock 控制早已到达并
                // 接管 pending；此处再收到说明没有接管面会来（守卫拒绝、
                // unknown 命令等）→ 缓冲键原样归还 composer（零吞键）。
                if let Some(source) = ev
                    .session_id
                    .as_deref()
                    .filter(|source| self.session_id.as_deref() != Some(*source))
                {
                    if let Some(hint) = CommandHint::from_payload(&ev.payload)
                        && (ev.payload.get("toast").and_then(serde_json::Value::as_bool)
                            == Some(true)
                            || matches!(hint.outcome, HintOutcome::Warning | HintOutcome::Error))
                    {
                        self.show_foreign_result(hint, source, false);
                    }
                    return true;
                }
                self.resolve_pending_to_composer();
                if let Some(hint) = CommandHint::from_payload(&ev.payload) {
                    if ev.payload.get("toast").and_then(serde_json::Value::as_bool) == Some(true) {
                        self.show_toast(&hint.text, hint.outcome);
                    } else {
                        self.command_hint = Some(hint);
                    }
                    self.dirty = true;
                }
                true
            }
            _ => false,
        }
    }

    pub(super) fn remember_reading_position(&mut self) {
        if self.screen_mode == ScreenMode::Fullscreen
            && self.preview_window.is_none()
            && !self.preview_fold
            && !self.presentation.nodes().is_empty()
            && let Some(id) = self.session_id.as_deref()
        {
            self.reading_positions
                .remember(id, self.presentation.reading_position());
        }
    }

    /// Apply the missing suffix from an authoritative Session Log snapshot.
    /// The already-settled prefix remains in native scrollback; only events
    /// from the reported gap onward are projected again.
    pub fn apply_resync_snapshot(&mut self, events: &[PresentationEvent]) {
        // resync suffix semantics (NOT a clear-and-rebuild): the snapshot
        // the host sends back is the authoritative missing suffix (events at
        // and after `replay_from_seq`), not the full session. The model has
        // already applied everything up to the applied watermark, so the
        // submission-recovery state, shell blocks and committed ledger are
        // exactly the state that was built by the
        // events already applied. Clearing it would:
        //   (a) lose the `pending` entry for a still-running shell (the
        //       rejected/restore handshake would then be unmatched);
        //   (b) lose the `running` block in `shell_blocks` (the live viewport
        //       would go blank while DSH still owns the process);
        //   (c) re-commit a terminal shell that already committed before the
        //       gap (the dedup set is gone, the pending would re-push).
        // So we ONLY replay the missing suffix — the existing state already
        // encodes every event the snapshot doesn't carry.
        for event in events {
            self.apply(event);
        }
        self.dirty = true;
    }

    /// Adopt the authoritative session identity announced by `session_reset`
    /// or `chat_start`.
    ///
    /// Composer prompt history is current-session-only (topic
    /// composer-input-and-completion): `↑` must never recall a prompt that
    /// belongs to another session. Submission-restore copies, however, do
    /// carry their source session now: an in-flight receipt from the old
    /// session must not settle into the new one, but the copy must not be
    /// destroyed either — it is parked on the source session and restores when
    /// the user switches back. Only copies with no provable owner (created
    /// before any identity was known) are dropped on a genuine id change;
    /// keeping them would let an unowned draft leak into the new session.
    /// Same-entry resets (rollback to the live source) stay conservative, and a
    /// missing or empty id is malformed / unproven: both preserve the known
    /// identity and editor epoch instead of manufacturing a
    /// `None`/empty identity that a later same-id `chat_start` would misread
    /// as a change.
    fn adopt_session_identity(&mut self, incoming: Option<String>, instance: Option<&str>) {
        let Some(incoming) = incoming.filter(|id| !id.is_empty()) else {
            return;
        };
        let same_id = self.session_id.as_deref() == Some(incoming.as_str());
        let reopened = self
            .instance
            .as_deref()
            .zip(instance)
            .is_some_and(|(old, new)| old != new);
        if same_id && !reopened {
            // First authoritative bind following a preview or a new side drawer.
            if self.instance.is_none() && instance.is_some() {
                self.clear_interactions();
                self.instance = instance.map(str::to_owned);
            }
            return;
        }
        self.clear_interactions();
        self.instance = instance.map(str::to_owned);
        self.side_chat.hide();
        self.user_terminal.reset();
        self.prompt_history.clear();
        self.shell_history_ids.clear();
        self.history_browse = None;
        // Outstanding config previews are edits on the old session's composer;
        // they must not survive the identity change. The reset arms also guard
        // on a generation change, but the optimistic preview adopts the new
        // identity BEFORE that reset, so this is the single owner.
        self.config_saves = Default::default();
        // A genuine identity change also ends the editor's live image-chip
        // metadata. The textarea lives outside the model, so its chip
        // elements may remain as a dead leftover until the switch restore or
        // an explicit clear; `composer_submit_action` refuses to send those
        // unowned elements as literal placeholder text.
        self.clear_image_chips();
        self.recovery.retain_owned_copies();
        self.reference_chips.clear();
        self.session_id = Some(incoming);
    }

    /// in-process session rebind (fork/rewind transition). Clears ALL
    /// session-derived state so the active Timeline reflects only the NEW
    /// session's prefix. Process/UI preferences are PRESERVED:
    /// - screen mode (Fullscreen/Minimal)
    /// - display_preset, display_items, status_items (config)
    /// - visibility
    /// - commands, command_mru (command registry)
    /// - multiline (composer)
    ///
    /// Everything derived from the OLD session is cleared:
    /// - presentation (nodes/entries/index/selection/focus/scroll/viewer)
    /// - live viewport (live, live_thinking, tools, running_tool_ids)
    /// - pending commits, frontier_barrier, last_expandable
    /// - approval, questions, retrying
    /// - current_turn, current_step, last_applied_seq
    /// - status snapshot
    /// - pickers (config, fork, rewind, model, permission)
    /// - shell projection state (shell_blocks, shell_committed, notices)
    /// - hidden_unknown, unknown_count
    /// - session_cwd, image_chips, image_limits, model_capability
    /// - esc arms, quit_confirm, blocking_parked
    ///
    /// Called from `apply()` on the `session_reset` control event. The new
    /// session's initial events arrive in the SAME pushEvents batch after
    /// this control (ingress drains control first), so the presentation model
    /// is rebuilt from the child's prefix immediately.
    pub fn reset_session_projection(&mut self) {
        self.image_limits = ImageLimits::default();
        self.draft_instance = super::super::composer_references::next_instance();
        self.prompt_history.clear();
        self.shell_history_ids.clear();
        self.history_close();
        self.sheet = Default::default();
        self.team_panel = None;
        self.team_open_requested = false;
        self.side_chat.hide();
        self.user_terminal.reset();
        // Presentation: rebuild empty (preserves display_preset and display_items config).
        let display_preset = self.presentation.display_preset().map(str::to_owned);
        let display_items = self.presentation.display_items().clone();
        self.presentation = PresentationModel::new();
        self.presentation.orca = self.terminal_env.orca;
        self.presentation
            .set_display_preset(display_preset.as_deref());
        self.presentation.set_display_items(&display_items);
        // UI preference survives a session switch; the authoritative
        // persisted value is TS-owned and re-pushed with display_config.
        self.presentation.set_show_timeline(self.show_timeline);
        // user-level thinking default survives too; display_config
        // before the replay re-asserts the authoritative TS value.
        self.presentation
            .set_thinking_default(self.thinking_default, false);
        self.work_surface_fence = WorkSurfaceFence::default();
        self.transcript = None;
        self.transcript_open = false;

        // Live viewport: reset all streaming projections.
        self.live.reset();
        self.live_thinking.reset();
        self.tools.clear();
        self.running_tool_ids.clear();
        self.anonymous_running_tools = 0;

        // Pending commits and frontier.
        self.pending.clear();
        self.preview_window = None;
        self.brand_replay_through = None;
        self.frontier_barrier = None;
        self.last_expandable = None;
        // Primary-card bookkeeping belongs to the old session projection.
        self.minimal_unfinished_card_ids.clear();

        // Approval / questions / retry.
        self.clear_interactions();
        self.retry = RetryState::default();

        // Turn/step tracking and watermark.
        self.current_turn = 0;
        self.current_step = 0;
        // applied 账是当前投影的账 —— 屏障整表清。模型是单投影，
        // 账里只会有当前会话（/启动引导键）；旧会话的账随投影一起死，切回
        // 的整卷重放（子前缀从 0）因此不会被任何残留账误判。
        self.last_applied_seq.clear();
        self.transcript_pending = false;

        // Status snapshot (session-derived).
        self.status_snapshot = None;
        self.status_last_mouse = None;

        // Pickers (all session-bound overlays).
        self.sheet.workspace = None;
        self.sheet.workspace_close = None;
        self.sheet.delete = None;
        self.sheet.decision = None;
        self.sheet.runtime.transition_key = None;
        self.sheet.action_row = None;
        self.close_sheet_help();
        self.usage_modal = None;
        self.picker = None;
        self.rewind_picker = None;
        self.rewind_picker_hit = None;
        // 会话切换结束旧 `/resume` 寿命 —— snapshotId 先入墓碑再清层
        // （`resume_snapshot_tombstone` 本身刻意不清，见 model.rs 字段注）。
        self.resume_loading = None;
        self.retire_resume_snapshot_tombstone();
        self.resume_picker = None;
        self.resume_picker_hit = None;
        self.pending_resume_search = false;
        self.pending_resume_load_all = false;
        self.pending_picker_query = None;
        // `/login`：登录模态是会话派生呈现态（尝试面随会话重绑作废，
        // 与其它浮层同清场；掩码缓冲随之丢弃 —— 秘密不跨会话存活）。
        self.login = None;
        self.login_picker_hit = None;
        // A pending handoff may follow a transition only after the host has
        // opened the input lock. Without that binding, a session reset is a
        // lifecycle boundary: return its exact key sequence to the composer
        // and make it ineligible for a future picker.
        if let Some(pending) = &mut self.pending_input_ownership
            && !pending.flush_on_unlock
        {
            pending.state = PendingInputState::ReturnToComposer;
            pending.deadline = Instant::now();
        }
        // settings 的字段面来自旧会话的配置快照 —— 一并清场（宿主会随
        // 新会话重推；面板本就不跨会话存活）。
        if let Some(picker) = self.settings_picker.take() {
            self.settings_page = picker.page;
        }
        self.settings_picker_hit = None;
        self.preserve_session_results();
        self.result_detail = None;
        self.jump_picker = None;
        self.jump_restore = None;
        // rework: an unconsumed `/timeline` persist request belongs to the
        // old projection — drop it instead of carrying it into the new
        // session. The fresh PresentationModel starts without rail hover.
        self.pending_timeline_toggle = false;
        self.timeline_request_id = None;
        // rework: the blocker explanation described the old projection's
        // geometry/turn anchors; a session switch retires it too.
        self.timeline_rail_notice_armed = false;
        // rework FT04: a guard hint (e.g. `/jump`/`/timeline`) must not
        // survive a session switch as a stale cross-session surface.
        self.transient_notice = None;
        self.model_picker = None;
        self.pending_model_apply = None;
        self.model_picker_hit = None;
        self.permission_picker = None;
        self.agent_preset = None;
        self.closed_diff_revision = None;
        self.diff_picker = None;
        self.close_preset_picker();
        self.preview_status_items = None;
        self.submission_queue = SubmissionQueue::default();
        // 队列编辑态属于旧会话的队列行 —— 直接丢弃（不还原），
        // 编辑中的 composer 文本保留为普通草稿；stash 保留供 Ctrl+S。
        // 编辑前快照同属旧会话的编辑流，一并丢弃。
        self.queue_editing = None;
        self.queue_edit_restore = None;
        self.pending_queue_edit_load.clear();
        self.pending_queue_edit_exit = false;
        self.file_references.clear();
        self.copy_request = None;
        // fork 来源链属旧会话 —— 清场（chat_start 会
        // 随新会话重推）。per-session 草稿 stash 与 switch 换装待办按会话 id
        // 寻址，是安全跨 session_reset 的进程级记忆，刻意不在清场之列
        // （prompt_history 是「仅当前会话」，由 adopt_session_identity 在
        // 真正换身份时丢弃，二者语义不同）。
        self.parent_session = None;
        self.parent_title = None;

        // Shell projection state.
        //
        // Submission-restore copies are deliberately NOT cleared here: they
        // are addressed to their source
        // session and the host's switching receipt explicitly depends on
        // Rust keeping the pending copy until the ID-correlated receipt
        // arrives. `adopt_session_identity` drops only unowned copies on a
        // genuine identity change; switching back consumes the addressed
        // ones. Also do not bump the draft revision here — a same-session
        // rollback must be able to honor a receipt that arrived just before
        // this reset.
        self.shell_blocks.clear();
        self.shell_committed.clear();
        self.shell_committed_lookup.clear();
        self.shell_notice_message_ids.clear();

        // Unknown events.
        self.hidden_unknown.clear();
        self.hidden_unknown_folded = 0;
        self.unknown_count = 0;

        // Minimal compaction-pending slot belongs to the OLD session.
        self.minimal_compaction_pending = None;

        // Session cwd and title. Image-chip metadata deliberately survives a
        // reset: the textarea is outside the model and keeps its chip
        // elements, so clearing only the metadata here would leave a visible
        // dead chip (and break the preserved-chip shell restore). A genuine
        // identity change clears it in `adopt_session_identity`; same-id
        // rollback keeps the live chip draft. The submit path still refuses
        // unowned elements if a different session left them behind.
        self.session_cwd = None;
        self.presentation.set_session_cwd(None);
        self.session_title = None;
        self.doctor = None;
        self.mcp = None;
        self.doctor_attention.clear();
        self.doctor_host.clear();

        // Model capability (session route).
        self.model_capability = "unknown".into();
        self.model_catalog_revision = 0;

        // Esc arms and blocking state.
        self.quit_confirm_armed = None;

        // state belongs to the OLD session.
        self.cancelling = false;
        self.turn_clock = TurnClock::default();
        self.streaming_thinking = false;
        self.streaming_assistant = false;

        // Status: return to Idle (no active session activity).
        self.status = AgentStatus::Idle;
    }

    /// 一条 durable 事件的 applied 入账键 —— 与 Ingress 的
    /// `account_of` 同一缺省语义：有址按址；无址挂当前投影身份
    /// （`session_reset`/`chat_start` 宣告的 `sessionId`）；身份也未知的
    /// 启动窗口挂引导键 `None`。
    pub(super) fn applied_account_of(&self, ev: &PresentationEvent) -> Option<String> {
        match (ev.session_id.as_ref(), self.session_id.as_ref()) {
            (Some(addr), _) => Some(addr.clone()),
            (None, Some(current)) => Some(current.clone()),
            (None, None) => None,
        }
    }

    /// Choose the safe replay point from the model watermark. If ingress
    /// overflowed before the TUI drained its queue, this is earlier than the
    /// ingress gap itself and includes all queued-but-not-applied events in
    /// the full host snapshot. The host request is only a hint and can never
    /// rewind or skip the model's applied watermark.
    pub fn replay_from_seq(&self, _requested: u32) -> u32 {
        let applied_next = self.applied_seq().map_or(0, |last| last.saturating_add(1));
        applied_next
    }

    /// Highest durable sequence represented by this model. This is the safe
    /// watermark to use when rebasing ingress after a resync snapshot.
    ///
    /// 只报当前投影身份（`session_id`）的账；身份未知的启动窗口报
    /// 引导键账 —— 与 Ingress stats 的 `last_seq` 同一语义。
    pub fn applied_seq(&self) -> Option<u32> {
        self.last_applied_seq.get(&self.session_id.clone()).copied()
    }

    /// The bound surface generation (the `session_reset`/`chat_start` window).
    pub fn generation(&self) -> Option<u64> {
        self.generation
    }

    pub fn notice_resync(&mut self) {
        self.status = AgentStatus::Resync;
        self.dirty = true;
    }

    /// append the one-time branch-source row after the child's
    /// inherited-history replay. Only an in-process fork/rewind sends the source;
    /// the row is a presentation `Meta` node (Minimal prints the same text once
    /// through the normal commit path), so it scrolls away with the
    /// conversation and cannot reappear on `/resume`.
    pub fn flush_branch_notice(&mut self) {
        let Some(pending) = self.pending_branch_notice.as_ref() else {
            return;
        };
        // Session identity is part of the notice: a reset/switch before the
        // replay completes drops it instead of leaking it into another session.
        if self.session_id.as_deref() != Some(pending.session_id.as_str()) {
            self.pending_branch_notice = None;
            return;
        }
        if self.applied_seq().unwrap_or(0) < pending.through_seq {
            return;
        }
        let text = match &pending.source_title {
            Some(title) => {
                tw!(k::FS_BRANCH_NOTICE_TITLED, "title" => title, "id" => pending.source_id)
            }
            None => tw!(k::FS_BRANCH_NOTICE_ID, "id" => pending.source_id),
        };
        self.pending_branch_notice = None;
        self.presentation.push_branch_notice(&text);
        // The fork notice is presentation-only: the Session Log never carries
        // it, so the fold must not be stashed with the notice row until an
        // authoritative durable rebuild replaces it.
        self.presentation.mark_transient_touched();
        if self.screen_mode == ScreenMode::Minimal {
            self.queue_commit(PendingCommit::Marker(text));
        }
        self.dirty = true;
    }

    /// test/DTO hook — the session cwd carried by `chat_start`.
    pub fn set_session_cwd(&mut self, cwd: Option<String>) {
        self.session_cwd = cwd;
        self.presentation.set_session_cwd(self.session_cwd.clone());
    }

    /// the effective session cwd (DTO value when present).
    pub fn session_cwd(&self) -> Option<&str> {
        self.session_cwd.as_deref()
    }

    /// test/DTO hook — the projection identity (the `sessionId`
    /// announced by the `session_reset` / `chat_start` control). The
    /// single-projection model shows exactly this session; a `None` here is
    /// the bootstrap window before any address was announced.
    pub fn session_id(&self) -> Option<&str> {
        self.session_id.as_deref()
    }

    /// fork 来源链读面（Fullscreen 页头 lineage 标识）。
    pub fn parent_session(&self) -> Option<&str> {
        self.parent_session.as_deref()
    }

    /// 父会话标题（未折得时页头回退父 id）。
    pub fn parent_title(&self) -> Option<&str> {
        self.parent_title.as_deref()
    }
}
