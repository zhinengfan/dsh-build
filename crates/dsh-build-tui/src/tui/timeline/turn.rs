//! Live turn clocks, activity, and retry presentation.

use super::*;

/// 运行态内容分段：活动段（retry/取消/活动标签）、紧贴活动段的耗时、队列段。
/// 分开保存是为了在窄宽度下先截断活动段、保留队列数字与耗时（队列计数不能
/// 被边框挤掉）；`border_run_label_fits` 也据此计算最小宽度。
struct RunningStatusParts {
    activity: Vec<Span<'static>>,
    queue: Option<Span<'static>>,
    timer: Option<String>,
}

impl RunningStatusParts {
    fn fit_width(&mut self, available: usize) {
        if let Some(duration) = &self.timer {
            let elapsed = tw!(k::ACTIVITY_ELAPSED, "d" => duration);
            let extra = elapsed.width().saturating_sub(duration.width());
            if self.queue.is_none() || self.minimum_width() + extra <= available {
                self.timer = Some(elapsed);
            } else if self.minimum_width() > available {
                // The moving dot still signals activity beside a long timer.
                self.activity.clear();
            }
        }
    }

    fn minimum_width(&self) -> usize {
        self.fixed_width() + if self.activity.is_empty() { 0 } else { 4 }
    }

    fn fixed_width(&self) -> usize {
        let activity = !self.activity.is_empty();
        self.timer
            .as_ref()
            .map_or(0, |timer| timer.width() + usize::from(activity))
            + self.queue.as_ref().map_or(0, |chip| {
                chip.width()
                    + if activity || self.timer.is_some() {
                        3
                    } else {
                        0
                    }
            })
    }
}

const QUEUE_SHORTCUT: &str = " (Ctrl+G)";

/// Map a durable turn/start envelope time (Unix epoch ms) onto a local
/// monotonic anchor. The anchor is what the live timer counts from, so replaying
/// the same turn after a session switch (or receiving a delayed replay) keeps
/// the elapsed value continuous instead of restarting at zero. A missing,
/// malformed or future timestamp degrades to "now" (no invented history), and
/// an anchor older than the platform's monotonic clock falls back to "now"
/// rather than panicking. Later frames use `Instant` only, so system-clock
/// rollback cannot rewind the timer.
pub(super) fn turn_timer_anchor(event_time: Option<f64>) -> Instant {
    let now = Instant::now();
    let Some(event_time) = event_time.filter(|value| value.is_finite() && *value > 0.0) else {
        return now;
    };
    let Some(wall_now_ms) = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|elapsed| elapsed.as_millis() as f64)
    else {
        return now;
    };
    let elapsed_ms = (wall_now_ms - event_time).max(0.0);
    if !elapsed_ms.is_finite() {
        return now;
    }
    // Float→integer casts saturate in Rust; `checked_sub` still guards against
    // an anchor outside this platform's monotonic range.
    let elapsed = std::time::Duration::from_millis(elapsed_ms as u64);
    now.checked_sub(elapsed).unwrap_or(now)
}

/// 运行态状态内容 → 定宽一行。`fill` 为 `None` 时用空格填满（旧
/// 独立行），`Some(style)` 时用边框色 `─` 填满（composer 上边框标签，不新增
/// 行）。活动标签放不下时截断标签；耗时紧贴活动段且只出现一次，先为它预留
/// 列（在 `…` 与耗时之间保留一列，避免 `…22s` 被读成一个数字）。宽度连
/// 耗时本身都放不下属于不可展示面，调用方用
/// [`TimelineModel::border_run_label_fits`] 避免绘制，这里只做安全截断。
fn compose_running_line(
    mut parts: RunningStatusParts,
    width: usize,
    fill: Option<Style>,
    leading_space: bool,
) -> Line<'static> {
    let width = width.max(1);
    parts.fit_width(width.saturating_sub(usize::from(leading_space)));
    let activity_w: usize = parts.activity.iter().map(Span::width).sum();
    let show_shortcut = width
        >= usize::from(leading_space) + activity_w + parts.fixed_width() + QUEUE_SHORTCUT.len();
    let RunningStatusParts {
        mut activity,
        mut queue,
        timer,
    } = parts;
    if show_shortcut && let Some(chip) = &mut queue {
        chip.content.to_mut().push_str(QUEUE_SHORTCUT);
    }
    let timer_style = crate::theme::muted();
    let fill_span = |cells: usize| -> Span<'static> {
        if cells == 0 {
            return Span::raw("");
        }
        match fill {
            Some(style) => Span::styled("─".repeat(cells), style),
            None => Span::raw(" ".repeat(cells)),
        }
    };
    // A leading space is the border-label gutter.
    let leading = leading_space && width > 1;
    let available = width.saturating_sub(usize::from(leading));
    // Reserve the queue chip first: the held count is the actionable bit and
    // must not disappear because the activity label was long. The separator
    // only exists while the activity/timer segment is non-empty.
    let queue_w = queue
        .as_ref()
        .map(|span| UnicodeWidthStr::width(span.content.as_ref()))
        .unwrap_or(0);
    let has_left = !activity.is_empty() || timer.is_some();
    let queue_reserve = if queue_w > 0 {
        queue_w.saturating_add(usize::from(has_left) * 3)
    } else {
        0
    };
    let content_budget = available.saturating_sub(queue_reserve);
    let timer_w = timer
        .as_ref()
        .map(|timer| UnicodeWidthStr::width(timer.as_str()))
        .unwrap_or(0);
    // Keep the whole timer whenever it can fit beside at least the tail of the
    // label; the status text itself is truncated instead.
    let timer_gap = usize::from(!activity.is_empty());
    let timer_kept = timer_w > 0 && content_budget >= timer_w + timer_gap;
    let timer_reserve = if timer_kept { timer_w + timer_gap } else { 0 };
    let activity_budget = content_budget.saturating_sub(timer_reserve);
    if activity_w > activity_budget {
        if activity_budget == 0 {
            activity.clear();
        } else if let Some(first) = activity.first().cloned() {
            let head_budget = activity_budget.saturating_sub(1);
            let (head, _) = truncate_prefix(&first.content, head_budget);
            activity.truncate(1);
            activity[0] = Span::styled(format!("{head}…"), first.style);
        }
    }
    let mut line = Line::default();
    if leading {
        line.spans.push(Span::raw(" "));
    }
    line.spans.extend(activity);
    if timer_kept {
        if !line.spans.is_empty() && line.width() > usize::from(leading) {
            line.spans.push(Span::raw(" "));
        }
        if let Some(timer) = timer {
            line.spans.push(Span::styled(timer, timer_style));
        }
    }
    if let Some(queue) = queue {
        if !line.spans.is_empty() && line.width() > usize::from(leading) {
            line.spans.push(Span::raw(" · "));
        }
        let used = line.width();
        let queue_budget = width.saturating_sub(used);
        if queue_w > queue_budget {
            // Impossible-to-display width: keep a marked prefix rather than
            // silently dropping the queue count.
            if queue_budget > 1 {
                let (head, _) = truncate_prefix(&queue.content, queue_budget - 1);
                line.spans
                    .push(Span::styled(format!("{head}…"), queue.style));
            } else if queue_budget == 1 {
                line.spans.push(Span::styled("…", queue.style));
            }
        } else {
            line.spans.push(queue);
        }
    }
    line.spans
        .push(fill_span(width.saturating_sub(line.width())));
    line
}

impl TimelineModel {
    pub(crate) fn turn_started_at(&self) -> Option<Instant> {
        self.turn_clock.started_at
    }

    /// Test seam: pin the running-turn clock that drives the whale animation
    /// frame, so frame transitions can be exercised without wall-clock sleeps.
    #[doc(hidden)]
    pub fn set_turn_started_at_for_test(&mut self, at: Option<std::time::Instant>) {
        self.turn_clock.started_at = at;
    }

    /// Test seam: read the waiting clock (accumulated wait, wait in progress).
    #[doc(hidden)]
    pub fn turn_wait_clock_for_test(&self) -> (std::time::Duration, Option<Instant>) {
        (self.turn_clock.wait_total, self.turn_clock.wait_started_at)
    }

    /// Test seam: pin the waiting clock (accumulated wait + a wait in
    /// progress) so the frozen/running arithmetic is exercised without sleeps.
    #[doc(hidden)]
    pub fn set_turn_wait_clock_for_test(
        &mut self,
        total: std::time::Duration,
        started: Option<std::time::Instant>,
    ) {
        self.turn_clock.wait_total = total;
        self.turn_clock.wait_started_at = started;
    }

    /// the retry status text — concise state, host-reported attempt and a
    /// labelled wait duration. Never the raw provider sentence.
    fn retry_status_text(&self) -> Option<String> {
        self.retry.failure.as_ref()?;
        let waited = self
            .retry
            .started_at
            .map(|start| start.elapsed())
            .unwrap_or_default();
        let duration = format_duration_activity(waited.as_millis() as u64);
        Some(match (self.retry.attempt, self.retry.max_attempts) {
            (Some(attempt), Some(max)) => tw!(
                k::ACTIVITY_RETRYING_ATTEMPT,
                "n" => attempt,
                "m" => max,
                "d" => duration
            ),
            (Some(attempt), None) => tw!(
                k::ACTIVITY_RETRYING_ATTEMPT_OPEN,
                "n" => attempt,
                "d" => duration
            ),
            _ => tw!(k::ACTIVITY_RETRYING_BRIEF, "d" => duration),
        })
    }

    /// A blocking card is waiting for the user: approval, Plan
    /// or any AskUserQuestion, parked or active. Waiting is the user's
    /// time, not the model's.
    pub(crate) fn waiting_for_user(&self) -> bool {
        self.has_pending_approval() || self.questions.iter().any(|q| q.phase.blocking())
    }

    /// Track waiting time against the current turn. Called from the event
    /// pipeline and once per frame, so a card that appeared or settled between
    /// events is still accounted for. While waiting, the displayed elapsed is
    /// frozen at the wait start; on resume the wait is folded into
    /// `TurnClock::wait_total` and removed from the running time.
    pub(crate) fn sync_turn_wait_clock(&mut self) {
        let waiting = self.waiting_for_user() && self.turn_clock.started_at.is_some();
        match (waiting, self.turn_clock.wait_started_at) {
            (true, None) => self.turn_clock.wait_started_at = Some(Instant::now()),
            (false, Some(started)) => {
                self.turn_clock.wait_total += started.elapsed();
                self.turn_clock.wait_started_at = None;
            }
            _ => {}
        }
    }

    /// Reset the waiting clock for a new turn / session.
    pub(crate) fn clear_turn_wait_clock(&mut self) {
        self.turn_clock.wait_total = std::time::Duration::ZERO;
        self.turn_clock.wait_started_at = None;
    }

    /// The turn elapsed the status face shows: running time only, with any
    /// waiting period excluded and frozen while the card is up.
    pub fn turn_elapsed_display(&self) -> Option<std::time::Duration> {
        let started = self.turn_clock.started_at?;
        let running = match self.turn_clock.wait_started_at {
            Some(wait) => wait.saturating_duration_since(started),
            None => started.elapsed(),
        };
        Some(running.saturating_sub(self.turn_clock.wait_total))
    }

    pub(super) fn running_tool_count(&self) -> usize {
        self.running_tool_ids.len() + self.anonymous_running_tools
    }

    pub fn live_active(&self) -> bool {
        self.live.active
    }

    /// True while the agent is busy (streaming, thinking, tool phase, or
    /// waiting for approval) — Ctrl+C must cancel, not quit. Keyed off the
    /// agent status, NOT the live assistant block: a settle or a tool call can
    /// leave `live.active` false while the turn is still running (found by the
    /// PTY acceptance run — Ctrl+C mid-turn quit instead of canceling).
    pub fn agent_busy(&self) -> bool {
        matches!(
            self.status,
            AgentStatus::Running | AgentStatus::WaitingApproval
        ) || self.running_tool_count() > 0
            || self.live.active
            || self.live_thinking.active
            || !self.tools.is_empty()
            || self.foreground_shell_running()
    }

    /// a manual `!` shell owns the foreground once it has
    /// actually STARTED, not when its queue row is merely staged.
    ///
    /// writes no session log during a foreground shell, so `shell_blocks`
    /// only gains a running entry from a live projection; the queue snapshot's
    /// `kind=shell, state=running` row is the in-flight signal. But that row is
    /// not proof of a start: the submit lane flips a shell row to `running` as
    /// soon as its lane slot arrives, while the lane task is still parked on
    /// `agent.whenIdle()` — at that point no `activeShell` exists yet and a
    /// normal agent turn may still be running. The host's own start signal is
    /// `shell-submit-accepted`, pushed right after the plugin sets
    /// `activeShell` and before `tools.execute` (folded here as
    /// `PendingShellSubmit::accepted`). Requiring it, id-correlated with the
    /// live row, keeps the foreground claim truthful through that waiting
    /// window, so the first Ctrl+C still clears the draft and Esc keeps the
    /// ordinary ladder (a `!` draft exits its mode per; other
    /// drafts cancel the agent turn). The same receipt is also pushed for a
    /// background `!cmd &` start, but TS leaves `activeShell` null there
    /// (background jobs are not foreground-cancellable), so the local
    /// `PendingShellSubmit::background` fact excludes it: a background job
    /// never owns the foreground gesture. Cancellation itself stays in
    /// TS/host (`activeShell.abort` → DSH bash kills the child); Rust only
    /// projects the intent.
    pub(crate) fn foreground_shell_running(&self) -> bool {
        self.shell_blocks.values().any(|b| b.state == "running")
            || self.submission_queue.items().iter().any(|item| {
                item.kind == "shell"
                    && item.state == "running"
                    && self.recovery.shell_foreground_started(&item.id)
            })
    }

    /// test-only: drive the cancelling face deterministically
    /// (the real path is the busy-Esc / Ctrl+C cancel gesture, which also
    /// emits the cancel action).
    #[doc(hidden)]
    pub fn set_cancelling_for_test(&mut self, value: bool) {
        self.cancelling = value;
    }

    pub(crate) fn todo_progress_line(&self, width: usize) -> Option<Line<'static>> {
        // The timer's presence follows the durable turn start/end, including
        // replay and session resets. Other foreground activity cannot open it.
        if self.turn_clock.started_at.is_none() || self.cancelling {
            return None;
        }
        self.presentation.todo().progress_line(width)
    }

    /// Live tail content as an ordered list of (kind, lines): thinking block,
    /// assistant text, running tools, retry projection, pending
    /// approval/question. The renderer composes them into the live viewport
    /// (visibility-aware).
    pub fn live_tail(&self) -> Vec<(LiveTailKind, Vec<Line<'static>>)> {
        self.live_tail_with_width(80, true)
    }

    /// Width-aware variant: `render_live_tail`/`compute_live_height` pass the
    /// live-region width so the queued bubble band spans it exactly. The
    /// no-arg form keeps the pre-existing test/presentation surface.
    pub fn live_tail_with_width(
        &self,
        width: usize,
        draft_empty: bool,
    ) -> Vec<(LiveTailKind, Vec<Line<'static>>)> {
        let mut out = Vec::new();
        let preview = self
            .config_picker()
            .and_then(|picker| picker.preview_display_items());
        let visible = |id, confirmed| {
            preview
                .as_ref()
                .and_then(|items| items.get(id).copied())
                .unwrap_or(confirmed)
        };
        if visible("thinking", self.visibility.thinking) && self.live_thinking.active {
            if self.live_thinking.collapsed {
                out.push((
                    LiveTailKind::Thinking,
                    vec![Line::from(Span::styled(
                        tw!(k::THINKING_COLLAPSED, "n" => self.live_thinking.line_count()),
                        crate::theme::muted(),
                    ))],
                ));
            } else {
                out.push((
                    LiveTailKind::Thinking,
                    vec![
                        Line::from(Span::styled(
                            "▾ Thinking",
                            Style::default()
                                .fg(crate::theme::palette().gray)
                                .add_modifier(Modifier::BOLD),
                        )),
                        // thinking 头行后强制 1 空行。
                        Line::from(""),
                    ],
                ));
                out.push((LiveTailKind::Thinking, self.live_thinking.view_lines()));
            }
        }
        if self.visibility.assistant && self.live.active {
            out.push((LiveTailKind::Assistant, self.live.view_lines()));
        }
        if visible("tools", self.visibility.tool) {
            for tool in &self.tools {
                out.push((LiveTailKind::Tool, vec![tool_call_line(tool, width)]));
            }
        }
        if let Some(retrying) = &self.retry.failure {
            // the raw provider cause lives in this detail block (not on the
            // status/border line) and it soft-wraps to the live width, so a long
            // English provider message is readable in both screen modes.
            let status = self
                .retry_status_text()
                .unwrap_or_else(|| tr(k::ACTIVITY_RETRYING_BRIEF).to_string());
            let mut lines = vec![Line::from(Span::styled(
                format!(
                    "{} {}",
                    crate::status_symbols::glyph(crate::status_symbols::RETRYING),
                    status
                ),
                Style::default().fg(crate::theme::palette().warning),
            ))];
            let dim = crate::theme::muted();
            lines.push(Line::from(Span::styled(
                tr(k::RETRY_DETAIL_TITLE).to_string(),
                dim,
            )));
            for row in crate::tui::widgets::wrap_line(
                &Line::from(Span::styled(
                    retrying.clone(),
                    Style::default().fg(crate::theme::palette().text_secondary),
                )),
                width.saturating_sub(2).max(1),
            ) {
                lines.push(Line::from(
                    std::iter::once(Span::raw("  "))
                        .chain(row.spans)
                        .collect::<Vec<_>>(),
                ));
            }
            out.push((LiveTailKind::Retrying, lines));
        }
        if !self.question_focused()
            && let Some(approval) = self.approvals.get(self.approval_focus)
            && !self.blocking_parked()
        {
            out.push((
                LiveTailKind::Approval,
                approval_card_lines(
                    approval,
                    self.approval_position(),
                    self.blocking_parked(),
                    width,
                ),
            ));
        }
        // shell blocks in live viewport (queued/running — terminal commits once).
        // Sort by (seq, execution_id) — the seq is the primary ordering, and the
        // executionId is a deterministic tie-break when two blocks share a seq
        // (which can happen across concurrent shell submissions).
        let mut shell_entries: Vec<_> = self.shell_blocks.values().collect();
        shell_entries.sort_by_key(|b| (b.seq, &b.execution_id));
        for block in shell_entries {
            let is_terminal = matches!(block.state.as_str(), "success" | "error" | "cancelled");
            if !is_terminal {
                // queued/running: render in live viewport (not committed yet).
                let icon = match block.state.as_str() {
                    "queued" => crate::status_symbols::glyph(crate::status_symbols::QUEUED),
                    "running" => crate::status_symbols::running(),
                    _ => crate::status_symbols::glyph(crate::status_symbols::UNKNOWN),
                };
                let line = format!("{icon} {}{}", block.state, block.command);
                out.push((
                    LiveTailKind::Assistant,
                    vec![Line::from(Span::styled(
                        line,
                        Style::default().fg(if block.state == "running" {
                            crate::theme::palette().accent_focus
                        } else {
                            crate::theme::palette().gray
                        }),
                    ))],
                ));
            }
        }
        // The rendered surface is the single actionable card (the current
        // item); measuring the live region by the same lines keeps Minimal's
        // reserved height equal to what is drawn instead of budgeting every
        // pending item the card deliberately hides.
        if self.question_focused()
            && let Some(question) = self.questions.last()
        {
            let mut lines = current_question_lines(
                question,
                self.blocking_parked(),
                width,
                self.question_context(),
            );
            if let Some(cancel) = self.card_cancel_segment(draft_empty)
                && let Some(footer) = lines.last_mut()
            {
                append_question_cancel_hint(footer, cancel);
            }
            out.push((LiveTailKind::Question, lines));
        }
        // Normalize embedded newlines so the paragraph composer keeps the
        // author's line breaks instead of reflowing them (UX fix found via
        // the thinking-scroll frame tests).
        out.into_iter()
            .map(|(kind, lines)| (kind, split_line_breaks(lines)))
            .collect()
    }


    /// 可见性：busy 显示、idle 隐藏（隐藏时 0 高，Grok
    /// turn_status.rs:774-788 同款）。retry 投影与取消窗口也独立成立——它们
    /// 描述 turn 尾部的运行时状态。
    pub fn turn_status_visible(&self) -> bool {
        self.agent_busy()
            || self.cancelling
            || self.presentation.retrying().is_some()
            || self.turn_clock.started_at.is_some()
    }

    /// 运行态边框标签是否有文字内容（与 `running_status_parts` 同一判定）：
    /// retry / 取消 / activity 开关 / held>0 的 queueBadge。queueBadge 也算，
    /// 否则 Minimal 会把状态行隐藏、而上边框又会画队列 chip → 两处重复。
    pub fn border_run_label_content_visible(&self) -> bool {
        self.turn_status_visible()
            && (self.cancelling
                || self.presentation.retrying().is_some()
                || self.status_item_on("activity")
                || (self.status_item_on("queueBadge") && self.submission_queue.held_count() > 0))
    }

    /// 空间不足时先隐藏快捷键；活动文字也可为计时和队列数让位。
    /// 调用方据此让鲸尾和边框标签同时出现。
    pub fn border_run_label_fits(&self, line_width: usize) -> bool {
        self.running_status_parts().is_some_and(|mut parts| {
            let available = line_width.saturating_sub(1);
            parts.fit_width(available);
            available >= parts.minimum_width()
        })
    }

    /// Current activity face `(label, accent)` — derived from live state on
    /// every call, never stored truth. Precedence: 等待审批 > 思考中 >
    /// 工具运行 > 回复中 > 运行中（retry/取消在 [`Self::turn_status_line`]
    /// 优先消费）。Grok compute_activity 的 dsh 中文投影（允许差异内）。
    fn turn_activity(&self) -> (&'static str, Color) {
        let p = crate::theme::palette();
        // every blocked-on-the-user surface (tool approval, Plan
        // any AskUserQuestion — parked or active) says the same thing
        // in the same honest yellow. It is never green "running", and the
        // elapsed clock is frozen by the waiting clock.
        if self.waiting_for_user() || self.status == AgentStatus::WaitingApproval {
            (tr(k::ACTIVITY_WAITING_CONFIRMATION), p.warning)
        } else if self.live_thinking.active || self.streaming_thinking {
            (tr(k::ACTIVITY_THINKING), p.text_secondary)
        } else if !self.tools.is_empty() || self.running_tool_count() > 0 {
            (tr(k::ACTIVITY_RUNNING), p.accent_focus)
        } else if self.live.active || self.streaming_assistant {
            (tr(k::ACTIVITY_REPLYING), p.accent_assistant)
        } else {
            (tr(k::ACTIVITY_RUNNING), p.accent_focus)
        }
    }

    /// 单行（Fullscreen 常驻）：
    /// `<活动文案> <本轮耗时>[ · 队列 N]`。
    ///
    /// - 普通运行态不再加前导 `▶`：边框已经承担运行态语义，箭头只会让
    ///   文案多占一列并与鲸尾抢空间。
    /// - 活动标签按可靠 live 信号着色；无法确定具体动作时回落「运行中」。
    /// retry 投影优先整行：`⏳ 重试中 · <headline>` 黄（只投影，
    ///   不改 TUI 重试语义）。
    /// cancelling：grace 窗口提示「取消中…」，随 turn/end 复原。
    /// - 只有一个时间：紧贴活动文案的本轮耗时（`turn/start` 起算），不再
    ///   右对齐或显示重复的阶段计时。计时由调用帧推进（帧循环约 30fps，
    ///   diff 只写变化格；没有独立定时器）。
    /// - 列裁剪：活动标签先截断，计时永不截断。
    pub fn turn_status_line(&mut self, width: usize) -> Option<Line<'static>> {
        let parts = self.running_status_parts()?;
        Some(compose_running_line(parts, width, None, false))
    }

    /// 运行态边框标签（whale tail 同一条 composer 上边框）：与
    /// `turn_status_line` 同源的活动+紧贴耗时/队列，用边框色 `─` 填充空白，
    /// 不新增任何行。`width` 是上边框可用的连续列数。
    pub fn composer_run_line(
        &mut self,
        width: usize,
        border_style: Style,
    ) -> Option<Line<'static>> {
        let parts = self.running_status_parts()?;
        Some(compose_running_line(parts, width, Some(border_style), true))
    }

    /// 共享的 内容（活动标签 + 紧贴耗时、队列 chip）。
    /// `turn_status_line`（旧独立行语义）与 `composer_run_line`（边框标签）
    /// 消费同一份可靠状态，不复制两份判断。
    fn running_status_parts(&self) -> Option<RunningStatusParts> {
        if !self.turn_status_visible() {
            return None;
        }
        let p = crate::theme::palette();
        let timer_style = crate::theme::muted();

        let retrying = self.presentation.retrying().map(String::from);
        let show_activity = self.status_item_on("activity");
        let show_queue = self.status_item_on("queueBadge");
        // activity/queueBadge 是状态目录条目；两项都关且没有
        // retry/cancelling 这类关键运行时反馈时整行不占位。retry/取消是
        // 要求保留的运行反馈，不跟这三个显示条目联动。
        if retrying.is_none() && !self.cancelling && !show_activity && !show_queue {
            return None;
        }

        let mut activity: Vec<Span<'static>> = Vec::new();
        if let Some(retry) = self.retry_status_text() {
            // concise state + a labelled elapsed. The raw provider text
            // is not repeated here; the live retry detail row carries it.
            activity.push(Span::styled(
                format!(
                    "{} {}",
                    crate::status_symbols::glyph(crate::status_symbols::RETRYING),
                    retry
                ),
                Style::default().fg(p.warning),
            ));
        } else if self.cancelling {
            activity.push(Span::styled(
                tr(k::ACTIVITY_CANCELLING),
                Style::default().fg(p.warning),
            ));
        } else if show_activity {
            // 只在 live 状态能可靠确定动作时命名它；turn_activity 的回落
            // 文案是通用的「运行中」。
            let (label, accent) = self.turn_activity();
            activity.push(Span::styled(label, Style::default().fg(accent)));
        }

        // 队列 hint（③）：活动段之后，灰。只数
        // held 行——运行中前台 shell 不计入（对齐 Grok visible_held_queue_len，
        // 见 submission_queue.rs held_count 注释）；无 held 行时 chip 不出现。
        let queued = self.submission_queue.held_count();
        let queue = (show_queue && queued > 0)
            .then(|| Span::styled(tw!(k::ACTIVITY_QUEUE_CHIP, "n" => queued), timer_style));
        if activity.is_empty() && queue.is_none() {
            // 两项都开但此刻无 held 行、也没有回合计时来源 → 不占行。
            return None;
        }

        // 本轮耗时紧贴活动文案（例如「运行中 17秒」/「Running for 17s」），
        // 不再右对齐；整条状态里只有这一个时间读数。活动关闭时不凭空造一个
        // 只有时间的标签。
        // a retry wait shows only the labelled wait duration; the turn
        // timer would be a second, unlabelled number on the same row.
        let turn_timer = if activity.is_empty() || retrying.is_some() {
            None
        } else {
            self.turn_elapsed_display()
                .map(|elapsed| format_duration_activity(elapsed.as_millis() as u64))
        };
        Some(RunningStatusParts {
            activity,
            queue,
            timer: turn_timer,
        })
    }
}
