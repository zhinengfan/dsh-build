//! Screen mode, status and help chrome, and hover presentation.

use super::*;

/// Statusline 一个语义段：文本 + 组 + 段内每个真实数据项的稳定 id/列范围。
struct StatusSegment {
    text: String,
    group: Option<crate::status_hover::StatusGroup>,
    items: Vec<(&'static str, std::ops::Range<usize>)>,
}

/// 单数据项语义段。
fn single_item(
    id: &'static str,
    text: String,
    group: crate::status_hover::StatusGroup,
) -> StatusSegment {
    let end = UnicodeWidthStr::width(text.as_str());
    StatusSegment {
        text,
        group: Some(group),
        items: vec![(id, 0..end)],
    }
}

/// 同一组内以 ` · ` 连接的语义段（如 turns·steps）；每项保留自己的范围。
fn joined_items(
    items: Vec<(&'static str, String)>,
    group: crate::status_hover::StatusGroup,
) -> Option<StatusSegment> {
    if items.is_empty() {
        return None;
    }
    let mut text = String::new();
    let mut ranges = Vec::new();
    for (index, (id, item)) in items.into_iter().enumerate() {
        if index > 0 {
            text.push_str(" · ");
        }
        let start = UnicodeWidthStr::width(text.as_str());
        text.push_str(&item);
        let end = UnicodeWidthStr::width(text.as_str());
        ranges.push((id, start..end));
    }
    Some(StatusSegment {
        text,
        group: Some(group),
        items: ranges,
    })
}

impl TimelineModel {
    /// 进入 Minimal 的公共入口（`screen_mode` 控制事件与启动模式共用）：
    /// 激活 live tail + settled 历史回放，并按 撤销全部工作面焦点/面板
    /// —— Minimal 的浮层无法渲染它们，任何 owner 都不得在降下来的模式里
    /// 存活。inline live-tail 投影保持不变。
    pub(crate) fn enter_minimal_mode(&mut self) {
        self.activate_minimal_renderer();
        self.transcript_open = false;
        // Minimal does not render the Block Viewer, and Minimal input routing
        // never reaches the Fullscreen model — leaving it open would keep
        // `modal_overlay_open()` true forever, suppressing the composer caret
        // and focus while Esc cannot close the invisible modal. Close it on
        // the same path `park_blocking_card` uses.
        self.presentation.close_viewer();
        self.presentation.todo_mut().unfocus();
    }

    /// 应用启动模式（进程首个 `chat_start` 携带
    /// `startupScreenMode` 时调用一次）。会话内重入（fork/rewind/resume）
    /// 不重放 —— Rust 侧模式本就跨 session_reset 保留，启动模式是进程级
    /// 本终端是否无法承载 Fullscreen 副屏（哑终端）。
    pub(super) fn fullscreen_env_blocked(&self) -> bool {
        !crate::terminal_env::TerminalEnv::current().inline_capable
    }

    /// 偏好而非会话切换指令。
    pub(super) fn apply_startup_screen_mode(&mut self, value: Option<&str>) {
        if self.startup_mode_applied {
            return;
        }
        self.startup_mode_applied = true;
        let Some(mode) = value.and_then(ScreenMode::parse) else {
            return;
        };
        if mode == self.screen_mode {
            return;
        }
        // 无备用屏终端（TERM=dumb 等）拒绝 Fullscreen
        // 启动模式 —— 保持 Minimal 并提示一次。
        if mode == ScreenMode::Fullscreen && self.fullscreen_env_blocked() {
            self.command_hint = Some(CommandHint::new(
                tr(k::TERMINAL_FULLSCREEN_BLOCKED),
                HintOutcome::Warning,
            ));
            return;
        }
        match mode {
            ScreenMode::Minimal => self.enter_minimal_mode(),
            ScreenMode::Fullscreen => self.deactivate_minimal_renderer(),
        }
        self.screen_mode = mode;
    }

    /// Activate the bounded live tail when entering Minimal.
    /// 切换点之前的 settled 历史以 commit-pass 方式 print-once
    /// 回放进原生 scrollback（Grok「scrollback 即历史」不变式，锚点 grok
    /// commit.rs `commit_leading_run`/`insert_committed`）—— 流中 live 内容
    /// 仍走 live tail，不重放、不 purge。
    fn activate_minimal_renderer(&mut self) {
        let snapshot = self.presentation.minimal_live_snapshot();
        self.live.reset();
        self.live_thinking.reset();
        self.tools.clear();
        if let Some(assistant) = snapshot.assistant {
            self.live.set_projection(&assistant, theme());
        }
        if let Some(thinking) = snapshot.thinking {
            self.live_thinking.set_projection(&thinking, theme());
        }
        self.tools
            .extend(snapshot.tools.into_iter().map(|tool| LiveTool {
                name: tool.name,
                call_id: tool.call_id,
                view: tool.view,
                ok: false,
                failed: false,
            }));
        // 回放先入 pending（commit pass 原子 print-once），frontier barrier
        // 在其后落位 —— 回放内容在 barrier 之前，照常可打印。
        self.replay_settled_history();
        if self.running_tool_count() > 0 || self.waiting_for_user() {
            self.block_frontier();
        }
    }

    pub(super) fn deactivate_minimal_renderer(&mut self) {
        self.live.reset();
        self.live_thinking.reset();
        self.tools.clear();
        self.hidden_unknown.clear();
        self.hidden_unknown_folded = 0;
        self.frontier_barrier = None;
    }

    /// mirror the user-level `/thinking` default into every
    /// presentation surface. `apply_existing` is true only for a newer
    /// `/thinking` revision or a real default change; then Fullscreen updates
    /// all existing Thinking nodes (clearing manual pins) and Minimal updates
    /// the live block and Thinking commits that have not yet printed. A
    /// same-value snapshot from an unrelated settings save keeps all manual
    /// pins. Already printed native scrollback cannot be rewritten — the
    /// existing read-only history contract — and is left untouched.
    pub(super) fn apply_thinking_default(
        &mut self,
        default: ThinkingDefault,
        apply_existing: bool,
    ) {
        self.thinking_default = default;
        self.presentation
            .set_thinking_default(default, apply_existing);
        if apply_existing && default != ThinkingDefault::Auto {
            self.live_thinking.collapsed = default == ThinkingDefault::Collapsed;
            for row in &mut self.pending {
                if let PendingCommit::Thinking { collapsed, .. } = &mut row.commit {
                    *collapsed = default == ThinkingDefault::Collapsed;
                }
            }
        }
        self.dirty = true;
    }

    /// Toggle the live thinking block's renderer state. no longer binds
    /// this to Minimal Tab; the method remains for renderer-level tests.
    pub fn toggle_thinking(&mut self) {
        if self.live_thinking.active {
            self.live_thinking.collapsed = !self.live_thinking.collapsed;
            self.dirty = true;
        }
    }

    /// Whether the live thinking inspector is expanded in the live viewport.
    pub fn thinking_expanded(&self) -> bool {
        self.live_thinking.active && !self.live_thinking.collapsed
    }

    /// transient hint for `/jump`/`/timeline` guards. Never persisted and
    /// never treated as a successful config/message change.
    pub fn set_transient_notice(&mut self, text: impl Into<String>) {
        self.transient_notice = Some((text.into(), Instant::now()));
        self.dirty = true;
    }

    pub fn transient_notice_text(&self) -> Option<&str> {
        let (text, at) = self.transient_notice.as_ref()?;
        (at.elapsed() <= std::time::Duration::from_secs(4)).then_some(text.as_str())
    }

    /// rework: the current concrete reason a host-confirmed `/timeline`
    /// enable cannot paint the rail yet. Only armed after `timeline_result`
    /// reports `saved` + `enabled`; unknown geometry (`None`) is never treated
    /// as disabled. The text is rebuilt from the last real frame rect and turn
    /// anchors on every call, so a resize or a new turn cannot leave a stale
    /// reason on screen.
    pub fn timeline_rail_notice_text(&self) -> Option<String> {
        if !self.timeline_rail_notice_armed
            || self.screen_mode != ScreenMode::Fullscreen
            || !self.show_timeline
        {
            return None;
        }
        let blockers = self.presentation.timeline_rail_blockers()?;
        if blockers.is_empty() {
            return None;
        }
        let mut reasons = Vec::with_capacity(blockers.len());
        for blocker in blockers {
            reasons.push(match blocker {
                TimelineRailBlocker::Width { actual, required } => {
                    tw!(k::TIMELINE_RAIL_REASON_WIDTH, "actual" => actual, "required" => required)
                }
                TimelineRailBlocker::Turns { actual, required } => {
                    let key = if actual == 1 {
                        k::TIMELINE_RAIL_REASON_TURNS_ONE
                    } else {
                        k::TIMELINE_RAIL_REASON_TURNS_OTHER
                    };
                    tw!(key, "actual" => actual, "required" => required)
                }
                TimelineRailBlocker::Height { actual, required } => {
                    tw!(k::TIMELINE_RAIL_REASON_HEIGHT, "actual" => actual, "required" => required)
                }
            });
        }
        let mut text = tr(k::TIMELINE_RAIL_BLOCKED_PREFIX).to_string();
        text.push_str(&reasons.join(tr(k::TIMELINE_RAIL_REASON_SEP)));
        Some(text)
    }

    /// The transient command hint line, if any. 分流（spec）:
    /// `✓` success (accent_success)、`⚠` warning、`✗` error/cancel
    /// (accent_error)、中性/提示无前缀（灰阶）。
    pub(crate) fn toast(&self) -> Option<&(CommandHint, Instant)> {
        if self.resume_loading_visible() {
            return self.resume_loading.as_ref();
        }
        self.result
            .as_ref()
            .filter(|result| result.visible)
            .map(|result| &result.receipt)
    }

    pub(crate) fn resume_loading_visible(&self) -> bool {
        self.resume_loading.as_ref().is_some_and(|(_, started)| {
            self.result
                .as_ref()
                .is_none_or(|result| !result.visible || *started > result.receipt.1)
        })
    }

    pub(crate) fn dismiss_toast_after(&mut self, previous: Option<Instant>) {
        if let Some(result) = &mut self.result
            && result.visible
            && (!result.requires_visibility() || result.painted)
            && (!result.copy
                || result.receipt.0.outcome != HintOutcome::Success
                || result.receipt.1.elapsed() >= std::time::Duration::from_secs(1))
            && Some(result.receipt.1) == previous
        {
            result.visible = false;
            if !result.clipped || result.origin.is_none() {
                self.result = None;
            }
            self.advance_result();
            self.dirty = true;
        }
    }

    pub(crate) fn show_toast(&mut self, text: &str, outcome: HintOutcome) {
        self.show_result(CommandHint::new(text, outcome));
    }

    pub(crate) fn show_result(&mut self, hint: CommandHint) {
        self.show_result_at(hint, self.result_origin(), false);
    }

    pub(super) fn label_session_result(result: &mut ResultReceipt, session: &str) {
        if !result.source_labelled {
            result.receipt.0.text = format!(
                "{} · {}",
                result.receipt.0.text,
                tw!(k::RESULT_SESSION, "id" => session)
            );
            result.receipt.0.compact = None;
            result.source_labelled = true;
        }
        result.origin = Some(ResultOrigin::Workspace);
    }

    pub(super) fn preserve_session_results(&mut self) {
        let Some(session) = self.session_id.clone() else {
            self.result = None;
            self.pending_results.clear();
            return;
        };
        let mut results = std::collections::VecDeque::new();
        if let Some(result) = self.result.take()
            && result.visible
            && result.requires_visibility()
            && (!result.painted
                || result.receipt.0.outcome != HintOutcome::Success
                || (result.copy && result.receipt.1.elapsed() < std::time::Duration::from_secs(1)))
        {
            results.push_back(result);
        }
        results.append(&mut self.pending_results);
        for result in &mut results {
            Self::label_session_result(result, &session);
            result.painted = false;
        }
        self.pending_results = results;
        self.advance_result();
    }

    pub(super) fn show_foreign_result(&mut self, mut hint: CommandHint, session: &str, copy: bool) {
        hint.text = format!(
            "{} · {}",
            hint.text,
            tw!(k::RESULT_SESSION, "id" => session)
        );
        hint.compact = None;
        self.show_result_at(hint, self.result_origin(), copy);
        if let Some(result) = self.pending_results.back_mut() {
            result.source_labelled = true;
        } else if let Some(result) = &mut self.result {
            result.source_labelled = true;
        }
    }

    pub(crate) fn show_side_results(&mut self, results: Vec<ResultReceipt>) {
        for mut result in results {
            result.receipt.0.text = format!("{} · {}", tr(k::SIDE_TITLE), result.receipt.0.text);
            self.show_result_at(result.receipt.0, self.result_origin(), result.copy);
        }
    }

    pub(crate) fn show_copy_result(&mut self, hint: CommandHint) {
        self.show_result_at(hint, self.result_origin(), true);
    }

    pub(super) fn show_reader_copy_result(&mut self, hint: CommandHint, opening: Option<u64>) {
        let origin = opening
            .map(ResultOrigin::Reader)
            .filter(|origin| self.result_origin_available(*origin));
        self.show_result_at(hint, origin, true);
    }

    fn show_result_at(&mut self, hint: CommandHint, origin: Option<ResultOrigin>, copy: bool) {
        let result = ResultReceipt {
            receipt: (hint, Instant::now()),
            origin,
            visible: true,
            clipped: false,
            copy,
            painted: false,
            source_labelled: false,
        };
        if self
            .result
            .as_ref()
            .is_some_and(|current| current.visible && (copy || current.requires_visibility()))
            || !self.pending_results.is_empty()
        {
            self.pending_results.push_back(result);
        } else {
            self.result = Some(result);
        }
        self.dirty = true;
    }

    fn advance_result(&mut self) {
        if let Some(mut result) = self.pending_results.pop_front() {
            if result
                .origin
                .is_some_and(|origin| !self.result_origin_available(origin))
            {
                result.origin = None;
            }
            result.receipt.1 = Instant::now();
            self.result = Some(result);
        }
    }

    pub(crate) fn expire_toast(&mut self, now: Instant) {
        let expired = |(hint, shown): &(CommandHint, Instant)| {
            hint.outcome == HintOutcome::Success
                && now.saturating_duration_since(*shown) >= std::time::Duration::from_secs(3)
        };
        if self
            .result
            .as_ref()
            .is_some_and(|result| (!result.copy || result.painted) && expired(&result.receipt))
        {
            self.result = None;
            self.advance_result();
            self.dirty = true;
        }
        if matches!(&self.result_detail, Some(ResultDetail::Help { receipt, .. }) if expired(receipt))
        {
            self.result_detail = None;
            self.dirty = true;
        }
    }

    fn result_origin(&self) -> Option<ResultOrigin> {
        if self.result_reader_open() || self.transcript_open() {
            return None;
        }
        if let Some(sheet) = self.keyboard_sheet() {
            return Some(ResultOrigin::Sheet(sheet));
        }
        Some(match self.presentation.reader_opening() {
            Some(reader) => ResultOrigin::Reader(reader),
            None => ResultOrigin::Workspace,
        })
    }

    fn result_origin_available(&self, origin: ResultOrigin) -> bool {
        if self.result_origin() == Some(origin) {
            return true;
        }
        self.result_reader_open()
            && matches!(
                (&self.result_detail, origin),
                (Some(ResultDetail::Reading { previous: Some(reader), .. }), ResultOrigin::Reader(opening))
                    if reader.opening == opening
            )
    }

    pub(crate) fn sync_result_origin(&mut self) {
        if matches!(&self.result_detail, Some(ResultDetail::Reading { .. }))
            && self.presentation.viewer().is_some()
            && !self.result_reader_open()
        {
            self.result_detail = None;
        }
        if self
            .result
            .as_ref()
            .and_then(|result| result.origin)
            .is_some_and(|origin| !self.result_origin_available(origin))
            && let Some(result) = &mut self.result
        {
            result.origin = None;
            result.clipped = false;
            if !result.visible {
                self.result = None;
            }
        }
    }

    pub(crate) fn record_toast_clipping(&mut self, clipped: bool) {
        if let Some(result) = &mut self.result {
            if !result.painted {
                result.receipt.1 = Instant::now();
                result.painted = true;
            }
            result.clipped = clipped && result.origin.is_some();
        }
    }

    pub(crate) fn result_help_source(&self) -> Option<ResultHelpSource> {
        if self.result_reader_open() {
            return None;
        }
        if let Some(sheet) = self.keyboard_sheet() {
            return self
                .sheet_can_open_help(sheet)
                .then_some(ResultHelpSource::Sheet(sheet));
        }
        if self
            .presentation
            .viewer()
            .is_some_and(|reader| reader.is_summary())
            && self
                .result
                .as_ref()
                .is_some_and(|result| result.copy && result.origin != self.result_origin())
        {
            return None;
        }
        (!self.transcript_open() && !self.presentation.viewer_search_input_open())
            .then_some(ResultHelpSource::Shortcuts)
    }

    pub(crate) fn capture_result_for_help(&mut self, owner: ResultHelpSource) {
        self.sync_result_origin();
        self.result_detail = self
            .result
            .as_ref()
            .filter(|result| result.clipped && result.origin.is_some())
            .map(|result| ResultDetail::Help {
                owner,
                receipt: result.receipt.clone(),
            });
    }

    pub(crate) fn result_help_available(&self, owner: ResultHelpSource) -> bool {
        matches!(&self.result_detail, Some(ResultDetail::Help { owner: active, .. }) if *active == owner)
    }

    pub(crate) fn clear_result_help(&mut self, owner: ResultHelpSource) {
        if self.result_help_available(owner) {
            self.result_detail = None;
        }
    }

    pub(crate) fn result_detail_key(key: &KeyEvent) -> bool {
        matches!(key.code, KeyCode::Char('d' | 'D'))
            && matches!(key.modifiers, KeyModifiers::NONE | KeyModifiers::SHIFT)
    }

    pub(crate) fn open_result_reader(&mut self, owner: ResultHelpSource) {
        if !self.result_help_available(owner) {
            return;
        }
        let Some(ResultDetail::Help { receipt, .. }) = self.result_detail.take() else {
            return;
        };
        if let Some(result) = &mut self.result
            && result.receipt.1 == receipt.1
        {
            result.origin = None;
            result.clipped = false;
            if !result.visible {
                self.result = None;
            }
        }
        match owner {
            ResultHelpSource::Sheet(_) => self.close_sheet_help(),
            ResultHelpSource::Shortcuts => self.close_shortcuts(),
        }
        let previous = self.presentation.replace_reader(None).map(Box::new);
        let opening = self
            .presentation
            .open_text_viewer(tr(k::RESULT_READER_TITLE), receipt.0.text);
        self.result_detail = Some(ResultDetail::Reading { opening, previous });
        self.dirty = true;
    }

    pub(crate) fn result_reader_open(&self) -> bool {
        matches!(self.result_detail, Some(ResultDetail::Reading { opening, .. })
            if self.presentation.reader_opening() == Some(opening))
    }

    pub(crate) fn restore_result_reader_parent(&mut self) {
        if self.presentation.viewer().is_none()
            && matches!(self.result_detail, Some(ResultDetail::Reading { .. }))
            && let Some(ResultDetail::Reading { previous, .. }) = self.result_detail.take()
        {
            self.presentation
                .replace_reader(previous.map(|reader| *reader));
        }
    }

    pub fn command_hint_line(&self) -> Option<Line<'static>> {
        let p = crate::theme::palette();
        self.command_hint.as_ref().map(|hint| {
            let text = &hint.text;
            // outcome 前缀走 glyph 降级表（✓✗⚠ → +x!）。
            let (prefix, color, neutral) = match hint.outcome {
                HintOutcome::Success => (
                    format!("{} ", crate::theme::glyph(|g| &g.ok)),
                    p.accent_success,
                    false,
                ),
                HintOutcome::Warning => (
                    format!("{} ", crate::theme::glyph(|g| &g.warn)),
                    p.warning,
                    false,
                ),
                HintOutcome::Error => (
                    format!("{} ", crate::theme::glyph(|g| &g.err)),
                    p.accent_error,
                    false,
                ),
                HintOutcome::Neutral => (String::new(), p.text_primary, true),
            };
            let mut style = Style::default().fg(color);
            if neutral && crate::theme::color_support() != crate::theme::ColorSupport::Mono {
                style = style.add_modifier(Modifier::DIM);
            }
            Line::from(Span::styled(format!("{prefix}{text}"), style))
        })
    }


    pub fn shortcuts_open(&self) -> bool {
        self.shortcuts_open
    }

    fn timeline_enter(&self) -> crate::shortcuts::TimelineEnter {
        use crate::shortcuts::TimelineEnter;
        if self.terminal_env().orca && self.presentation.selected_actionable_file().is_some() {
            TimelineEnter::OrcaFile
        } else if self.presentation.selected_change() {
            TimelineEnter::Fold
        } else {
            TimelineEnter::View
        }
    }

    pub fn shortcut_context(&self) -> crate::shortcuts::ShortcutContext {
        use crate::shortcuts::{HelpFocus, ShortcutContext};
        let focus = if self.selection_modal_open() {
            HelpFocus::Selection
        } else if self.card_keyboard() {
            HelpFocus::Blocking
        } else if self.transcript_open() {
            HelpFocus::ReadOnlyWork
        } else if self.presentation.viewer().is_some() {
            HelpFocus::Viewer
        } else if self.menu.is_some() || self.shell_menu.is_some() {
            HelpFocus::Completion
        } else if self.todo_focused() || self.queue_has_keyboard() {
            HelpFocus::Work
        } else if self.shell_mode {
            HelpFocus::Shell
        } else if self.screen_mode == ScreenMode::Fullscreen
            && self.fullscreen_focus() == FullscreenFocus::Timeline
        {
            HelpFocus::Timeline
        } else {
            HelpFocus::Composer
        };
        ShortcutContext {
            mode: self.screen_mode,
            multiline: self.multiline,
            focus,
            timeline_enter: self.timeline_enter(),
            timeline_fork: self.presentation.fork_selected_turn().is_some(),
            has_stash: self.has_draft_stash(),
            question_scroll: self
                .questions
                .last()
                .is_some_and(|question| question.scroll_max > 0),
            viewer_search_active: self.presentation.viewer_search_active(),
        }
    }

    pub fn shortcuts_mut(&mut self) -> &mut ShortcutsModel {
        &mut self.shortcuts
    }

    pub fn toggle_shortcuts(&mut self) {
        self.command_hint = None;
        self.shortcuts_open = !self.shortcuts_open;
        if self.shortcuts_open {
            self.capture_result_for_help(ResultHelpSource::Shortcuts);
        } else {
            self.clear_result_help(ResultHelpSource::Shortcuts);
        }
        self.shortcuts.reset_opening();
    }

    pub fn close_shortcuts(&mut self) {
        self.command_hint = None;
        self.shortcuts_open = false;
        self.clear_result_help(ResultHelpSource::Shortcuts);
    }

    pub(crate) fn handle_shortcuts_mouse(&mut self, mouse: &MouseEvent) -> bool {
        use crate::tui::ui_runtime::{UiIntent, UiSurface};
        if self.sheet.runtime.surface != UiSurface::Shortcuts {
            return false;
        }
        let feedback = watch_feedback(self, UiSurface::Shortcuts);
        match self.sheet.runtime.mouse(*mouse) {
            Some(UiIntent::Scroll(delta)) => self.shortcuts.scroll_by(delta),
            Some(UiIntent::ShortcutPage) => self.shortcuts.toggle_other(),
            Some(UiIntent::Dismiss) => self.close_shortcuts(),
            _ => return true,
        }
        if let Some((shown, changed)) = feedback
            && changed(self)
        {
            self.dismiss_toast_after(Some(shown));
        }
        self.dirty = true;
        true
    }

    /// Resize events invalidate hit targets before the next key/mouse event.
    /// 普通帧（同一 area）只刷新终端几何，不打断 hover 生命周期：最近鼠标
    /// 坐标保留，命中区在随后绘制时按同一坐标重建。只有真实 resize 才清空
    /// 坐标与摘要。
    pub fn update_terminal_area(&mut self, area: Rect) {
        let resized = self.terminal_area != Some(area);
        self.terminal_area = Some(area);
        if resized {
            self.sheet.page_click.clear();
            if let Some(prompt) = self.sheet.delete.as_mut() {
                prompt.reset();
            }
            if let Some(panel) = self.sheet.workspace.as_mut() {
                panel.discard = false;
            }
            self.clear_status_hover();
            // The pointer is over a reflowed frame: a completion hover from
            // the old geometry is stale until the next motion event.
            self.presentation.clear_completion_hover();
        }
        self.settings_picker_hit = None;
        self.preset_picker_hit.clear();
        self.resume_picker_hit = None;
        self.rewind_picker_hit = None;
        self.login_picker_hit = None;
        self.model_picker_hit = None;
    }

    /// 整屏浮层（选择模态 / `Ctrl+X` 速查）：两者都按**完整终端**布局，因此
    /// Minimal 的 inline viewport 在打开期间要暂扩到整屏（关闭时先经 diff 擦除
    /// 再收回 live 高度）。Minimal live 区通常只有约 6 行，直接以它布局会让
    /// 速查的合同几何（宽 ≤64、高占满减 4）只剩两条边框。
    pub(crate) fn full_area_overlay_open(&self) -> bool {
        self.selection_modal_open()
            || self.shortcuts_open
            // Stage 4: the Todo sheet is a full-area overlay in Minimal too (the
            // inline viewport must expand or the sheet would be squeezed).
            || self.todo_sheet_open()
            // Minimal's queue surface is a centered modal with real mouse
            // geometry; the 6-row inline viewport cannot fit it above the
            // composer, so give it the full terminal like the other modals.
            || (self.screen_mode == ScreenMode::Minimal
                && (self.submission_queue.is_open()
                    // Minimal's queue full-text view is a detached viewer: give
                    // it the full terminal too instead of a 6-row viewport.
                    || self.presentation.viewer().is_some()
                    // The read-only child transcript is also a full-area
                    // centered modal: with the inline tail height it collapsed
                    // to header+hint and overlapped the composer. Same single
                    // geometry mechanism as queue/viewer, no second layout.
                    || self.transcript_open
                    || self.team_panel.as_ref().is_some_and(|panel| panel.is_open())))
    }

    /// 极小窗：完整终端小于 24×7 时，按整屏 area 布局的模态没有可用的
    /// 呈现空间。选择模态与速查共用同一条门槛（合同：「宽 <24 或高 <7 时
    /// 显示 resize 提示，暂停不可见面上的变更动作」）。
    pub(super) fn tiny_terminal(&self) -> bool {
        self.terminal_area
            .is_some_and(|area| area.width < 24 || area.height < 7)
    }

    pub(crate) fn selection_modal_tiny(&self) -> bool {
        self.selection_modal_open() && self.tiny_terminal()
    }

    pub(crate) fn selection_modal_hidden(&self) -> bool {
        // The draft decision can still own the screen when the directory list cannot fit.
        self.selection_modal_tiny()
            && (self.sheet.help.is_some()
                || !self.sheet.workspace.as_ref().is_some_and(|panel| {
                    panel.page == crate::tui::workspace::WorkspacePage::Discard
                }))
    }

    /// 速查在极小窗下不可见：与选择模态同一条门槛，但它是只读模态、没有
    /// 变更动作可暂停，因此只负责渲染 resize 提示（输入仍走速查自身的
    /// 逃生舱，见 `tui/input.rs`）。
    pub(crate) fn shortcuts_hidden(&self) -> bool {
        self.shortcuts_open && self.tiny_terminal()
    }

    pub(crate) fn reader_hidden_by_card(&self) -> bool {
        self.card_keyboard()
            && self
                .presentation
                .viewer()
                .is_some_and(|reader| reader.uses_work_surface())
    }

    pub fn modal_overlay_open(&self) -> bool {
        self.keyboard_sheet().is_some()
            || self.shortcuts_open
            // 纠偏①: only a keyboard-OWNING queue pane is a modal — an
            // auto-opened visible-only queue keeps the composer focused
            // (cursor + border).
            || self.submission_queue.has_keyboard()
            || (self.presentation.viewer().is_some() && !self.reader_hidden_by_card())
            || self.work_surface_keyboard()
    }

    pub(crate) fn quit_blocked(&self) -> bool {
        self.quit_blocked_by_surface()
            || self.command_menu_rows() > 0
            || self.shell_menu_open()
            || self.file_reference_open()
    }

    pub(crate) fn quit_blocked_by_surface(&self) -> bool {
        self.full_area_overlay_open()
            || self.transcript_open()
            || self.presentation.viewer().is_some()
            || self
                .team_panel
                .as_ref()
                .is_some_and(|panel| panel.is_open())
            || self.blocking_card_visible()
            || self.submission_queue.menu_open()
    }

    /// Phase 2: effective display preset（Fullscreen 消费）。
    pub fn display_preset(&self) -> Option<&str> {
        self.display_preset.as_deref()
    }

    /// Phase 2: effective display items 快照（Fullscreen 消费）。
    pub fn display_items(&self) -> &HashMap<String, bool> {
        &self.display_items
    }

    /// Phase 2: effective status 条目选择（状态行过滤基准）。
    pub fn status_items(&self) -> &HashMap<String, bool> {
        &self.status_items
    }

    /// 状态目录条目的当前生效值。picker 打开期间的导航预览优先
    /// 于 effective（与 `status_segments` 的既有预览语义同源）；数据段与三个
    /// 常驻反馈（activity/queueBadge/queuedBubble）共用这一处判定。
    pub(crate) fn status_item_on(&self, id: &str) -> bool {
        if let Some(preview) = &self.preview_status_items {
            preview.get(id).copied().unwrap_or(false)
        } else {
            self.status_items.get(id).copied().unwrap_or(false)
        }
    }

    /// Phase 2: current status snapshot lane（revision 单调）。
    pub fn status_snapshot(&self) -> Option<&StatusSnapshot> {
        self.status_snapshot.as_ref()
    }

    /// `/usage` 只读面板：打开时接管键盘，Esc 关闭；数据始终读当前快照。
    pub fn usage_open(&self) -> bool {
        self.usage_modal.is_some()
    }

    pub fn usage_modal(&self) -> Option<&crate::usage_view::UsageModal> {
        self.usage_modal.as_ref()
    }

    pub fn usage_modal_mut(&mut self) -> Option<&mut crate::usage_view::UsageModal> {
        self.usage_modal.as_mut()
    }

    pub fn open_usage(&mut self) {
        self.command_hint = None;
        self.usage_modal = Some(crate::usage_view::UsageModal::new());
        self.clear_status_hover();
        self.dirty = true;
    }

    pub fn close_usage(&mut self) {
        self.command_hint = None;
        self.usage_modal = None;
        self.dirty = true;
    }

    pub(crate) fn track_workspace_hover(&mut self, mouse: &MouseEvent) {
        if mouse.kind != crossterm::event::MouseEventKind::Moved {
            return;
        }
        if self.screen_mode != ScreenMode::Fullscreen || self.quit_blocked() {
            self.presentation.clear_completion_hover();
            self.clear_status_hover();
            return;
        }
        let point = Some((mouse.column, mouse.row));
        self.dirty |= self.status_last_mouse != point;
        self.status_last_mouse = point;
        self.presentation.update_completion_hover(mouse);
    }

    /// The workspace declaration has just been rebuilt. Use its hit for the
    /// current frame, including when fresh status data arrived between moves.
    pub(crate) fn refresh_workspace_hover(
        &mut self,
    ) -> Option<crate::status_hover::VisibleStatusField> {
        use crate::tui::ui_runtime::UiIntent;

        let (column, row) = self.status_last_mouse?;
        let mouse = MouseEvent {
            kind: crossterm::event::MouseEventKind::Moved,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        };
        if self.screen_mode != ScreenMode::Fullscreen || self.quit_blocked() {
            self.presentation.clear_completion_hover();
            self.clear_status_hover();
            return None;
        }
        self.presentation.update_completion_hover(&mouse);
        match self.sheet.runtime.mouse(mouse) {
            Some(UiIntent::StatusHover(field)) => Some(field),
            _ => None,
        }
    }

    pub(crate) fn clear_status_hover(&mut self) {
        self.dirty |= self.status_last_mouse.take().is_some();
    }

    pub(crate) fn status_hover_summary(
        &self,
        field: crate::status_hover::VisibleStatusField,
    ) -> Option<String> {
        crate::status_hover::summary_for_target(
            field.target(),
            self.status_snapshot.as_ref(),
            self.agent_preset.as_ref().map(|p| p.name.as_str()),
        )
    }

    /// Mouse input follows the same ownership order as keyboard input. The
    /// blocking/config/completion layers do not expose mouse actions in, so
    /// they consume the event rather than mutating the hidden Timeline. The
    /// read-only child transcript is the one opaque work surface: it owns every
    /// mouse event before this function (runtime), and direct callers must not
    /// reach the timeline underneath. Todo/Tasks are **docked** panes, not
    /// opaque overlays: their own handlers consume hits inside the published
    /// dock rect, while clicks/scrolls over the still-visible timeline and
    /// composer must keep working. Swallowing every event merely because a
    /// visible (even unfocused) dock exists made the whole session mouse-dead
    /// after Esc closed the transcript and returned to Tasks.
    pub fn handle_fullscreen_mouse(&mut self, mouse: MouseEvent) -> bool {
        // Minimal's detached reader is an opaque modal too: route its own
        // wheel/click to the reader and consume it before composer/timeline.
        if self.screen_mode == ScreenMode::Minimal && self.presentation.viewer().is_some() {
            return self.presentation.handle_mouse(mouse);
        }
        if self.screen_mode != ScreenMode::Fullscreen {
            return false;
        }
        if self.shortcuts_open() {
            if matches!(
                mouse.kind,
                crossterm::event::MouseEventKind::ScrollUp
                    | crossterm::event::MouseEventKind::ScrollDown
            ) {
                let delta = if mouse.kind == crossterm::event::MouseEventKind::ScrollUp {
                    -1
                } else {
                    1
                };
                self.shortcuts_mut().scroll_by(delta);
                self.dirty = true;
            }
            return true;
        }
        if self.picker.is_some()
            || self.usage_open()
            || !self.questions.is_empty()
            || self.has_pending_approval()
            || self.menu.is_some()
            || self.transcript_open()
        {
            return true;
        }
        let hovered = self.presentation.update_completion_hover(&mouse);
        hovered || self.presentation.handle_mouse(mouse)
    }

    pub fn quit_confirm_armed(&self) -> bool {
        self.quit_arm_fresh()
    }

    pub(crate) fn quit_arm_fresh(&self) -> bool {
        !self.quit_blocked()
            && self
                .quit_confirm_armed
                .is_some_and(|at| at.elapsed() <= QUIT_CONFIRM_WINDOW)
    }

    /// First transient bottom notice, if present.
    pub fn shortcuts_line(&self, draft_empty: bool) -> Option<Line<'static>> {
        let width = self
            .terminal_area
            .map(|area| area.width as usize)
            .unwrap_or(usize::MAX);
        self.bottom_bar_lines(width, draft_empty).into_iter().next()
    }

    /// One bounded decision for the Fullscreen bottom bar: at most one row,
    /// reused by the layout budget and the renderer. Stage 4 moved `/todo` into
    /// a ModalSheet, so the dock-era Todo overflow no longer competes for this
    /// row; the bar carries transient notices/confirmations only.
    pub fn bottom_bar_lines(&self, width: usize, _draft_empty: bool) -> Vec<Line<'static>> {
        if self.screen_mode != ScreenMode::Fullscreen {
            return Vec::new();
        }
        // 临时通知优先（如再按一次 Ctrl+Q 退出）。
        if let Some(notice) = self.notice_line() {
            return vec![notice];
        }
        // 非默认焦点状态显示就地快捷键提示，避免所有快捷键都藏在 `?` 里。
        let context_hint = if self.card_keyboard() || self.presentation.viewer().is_some() {
            None
        } else if self.queue_editing.is_some() {
            Some(tr(k::KEYS_QUEUE_EDITING).to_string())
        } else if self.queue_has_keyboard() {
            Some(self.queue_focused_hint())
        } else if self.fullscreen_focus() == FullscreenFocus::Timeline {
            use crate::shortcuts::TimelineEnter;
            let branch = self.presentation.selected_branch();
            if matches!(
                branch,
                Some(Err(crate::fullscreen::BranchUnavailable::Interrupted))
            ) {
                return vec![Line::styled(tr(k::FORK_INTERRUPTED), crate::theme::muted())];
            }
            let fork = matches!(branch, Some(Ok(_)));
            let detail = match self.timeline_enter() {
                TimelineEnter::OrcaFile => {
                    crate::diff_picker::file_hint(width, &[k::KEYS_ORCA_FILE])
                }
                TimelineEnter::Fold => crate::list_input::fit_hint_line(
                    &[
                        tr(k::KEYS_CHANGE_FOLD).into(),
                        tr(k::KEYS_CHANGE_TOGGLE).into(),
                        String::new(),
                    ],
                    Some(width),
                ),
                TimelineEnter::View => {
                    if let Some(hint) = self.presentation.selected_compaction_hint() {
                        hint.to_string()
                    } else {
                        let view = &self.presentation;
                        let node = view.selected_id().and_then(|id| view.source_node(id));
                        let context = crate::shortcuts::QuoteHints::Timeline {
                            quote: !view.reading_selection && self.focused_quote().is_some(),
                            copy: !view.reading_selection && view.can_copy_timeline(),
                            details: node.is_some() && !view.selected_is_group(),
                            collapsed: view.selected_fold_state(),
                            fork,
                        };
                        return vec![crate::shortcuts::quote_hint_line(width, context)];
                    }
                }
            };
            Some(if fork {
                format!("f {}   {detail}", tr(k::HINT_FORK))
            } else {
                detail
            })
        } else if self.history_browsing() {
            Some(tr(k::KEYS_HISTORY_BROWSING).to_string())
        } else {
            None
        };
        context_hint
            .map(|text| {
                vec![Line::from(Span::styled(
                    self.fit_bar_text(text),
                    crate::theme::muted(),
                ))]
            })
            .unwrap_or_default()
    }

    /// Transient notice for the hint row: the armed Ctrl+Q quit confirmation
    /// outranks the armed Esc-clear confirmation (only one is ever live in
    /// practice — the Esc arm requires an idle non-empty draft, the quit arm
    /// fires from anywhere); the one-shot undo tip is the lowest.
    pub fn notice_line(&self) -> Option<Line<'static>> {
        let text = if self.quit_arm_fresh() {
            tr(k::NOTICE_QUIT).to_string()
        // short-lived mode/availability hint.
        } else if let Some(text) = self.transient_notice_text() {
            text.to_string()
        // paste outcomes (image rejected, quota reached, probe failed,
        // degraded clipboard) share the transient hint row.
        } else if let Some(text) = self.paste_notice_text() {
            text.to_string()
        } else {
            return None;
        };
        Some(Line::from(Span::styled(
            self.fit_bar_text(text),
            crate::theme::muted(),
        )))
    }

    /// Fit one transient/guard/notice line into the real terminal width using
    /// display columns. A line that does not fit is cut at a grapheme boundary
    /// and ends with `…`, so a narrow terminal never silently loses the tail
    /// without saying so. Both renderers call `update_terminal_area` before
    /// this is read; `None` (tests/early frames) keeps the text untruncated.
    fn fit_bar_text(&self, text: String) -> String {
        let width = self
            .terminal_area
            .map(|area| area.width as usize)
            .unwrap_or(usize::MAX);
        if width == 0 {
            return String::new();
        }
        if UnicodeWidthStr::width(text.as_str()) <= width {
            return text;
        }
        format!("{}…", truncate_prefix(&text, width.saturating_sub(1)).0)
    }

    pub fn status_line(&self) -> (String, Style) {
        let mut parts = vec![self.status.label().to_string()];
        if let Some(queue) = self.submission_queue.summary() {
            parts.push(queue);
        }
        if let Some(tool) = &self.last_tool {
            parts.push(format!("tool: {tool}"));
        }
        if self.visibility.debug && self.unknown_count > 0 {
            parts.push(format!("{} unknown event(s)", self.unknown_count));
        }
        (parts.join(" · "), self.status.style())
    }

    /// Red resync warning currently projected on the agent status line. The
    /// warning must stay visible even when the composer border carries the
    /// activity label (Minimal otherwise yields that row).
    pub fn resync_warning_visible(&self) -> bool {
        self.status == AgentStatus::Resync
    }

    /// Status segments rendered at the right of the composer footer.
    pub fn composer_info_spans(&self, width: usize) -> Vec<Span<'static>> {
        // No draft is available on the legacy span-only surface; treat it as
        // empty. Minimal still only names the busy cancel operation, never an
        // idle hint, so this cannot invent a permanent hint.
        self.composer_info_layout(width).0
    }

    /// 阶段 1：默认 Preset 时隐藏，仅在切到非默认 Preset 时展示其名称。
    pub(crate) fn agent_preset_badge(&self) -> Option<String> {
        let preset = self
            .agent_preset
            .as_ref()
            .filter(|preset| !preset.is_default && !preset.name.trim().is_empty())?;
        Some(preset.name.clone())
    }

    /// Live notices that sit above the composer independently of Statusline.
    pub fn composer_context_line(&self) -> Option<Line<'static>> {
        let text = if self.sheet.runtime.card_quiet_hint() {
            tr(k::CARD_REPEAT).to_string()
        } else if self.queue_editing.is_some() {
            tr(k::INFO_QUEUE_EDITING).to_string()
        } else {
            let behind_card = (self.has_plan_review() || !self.question_focused())
                .then(|| self.question_context())
                .filter(|label| !label.is_empty());
            [
                behind_card,
                self.goal_status_label(),
                self.other_sessions_status(),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ")
        };
        (!text.is_empty())
            .then(|| Line::from(Span::styled(self.fit_bar_text(text), crate::theme::muted())))
    }

    fn other_sessions_status(&self) -> Option<String> {
        let snap = self.status_snapshot.as_ref();
        if let Some(entries) = snap
            .and_then(|s| s.values.get("otherSessions"))
            .and_then(|v| v.as_array())
        {
            let running = entries
                .iter()
                .filter(|e| e.get("running").and_then(serde_json::Value::as_bool) == Some(true))
                .count();
            let waiting = entries
                .iter()
                .filter(|e| e.get("waiting").and_then(serde_json::Value::as_bool) == Some(true))
                .count();
            if running + waiting > 0 {
                let mut parts: Vec<String> = Vec::new();
                if running > 0 {
                    parts.push(crate::i18n::format_tr(
                        crate::i18n::tr_count(
                            k::STATUS_OTHER_RUNNING_ONE,
                            k::STATUS_OTHER_RUNNING_OTHER,
                            running,
                        ),
                        &[("n", running.to_string())],
                    ));
                }
                if waiting > 0 {
                    parts.push(crate::i18n::format_tr(
                        crate::i18n::tr_count(
                            k::STATUS_OTHER_WAITING_ONE,
                            k::STATUS_OTHER_WAITING_OTHER,
                            waiting,
                        ),
                        &[("n", waiting.to_string())],
                    ));
                }
                return Some(parts.join(" · "));
            }
        }
        None
    }

    /// Composer footer segments and their display-column hit ranges.
    pub(crate) fn composer_info_layout(
        &self,
        width: usize,
    ) -> (
        Vec<Span<'static>>,
        Vec<crate::status_hover::VisibleStatusField>,
    ) {
        use crate::status_hover::{StatusHoverKind, StatusSlot, VisibleStatusField};
        let palette = crate::theme::palette();
        let muted = crate::theme::muted();
        let value = |key: &str| self.status_snapshot.as_ref()?.values.get(key);
        let label = |key| value(key)?.as_str().filter(|text| !text.is_empty());
        let sandbox = label("permissionSandbox");
        let permission = match sandbox {
            Some("read-only") => Some(tr(k::INFO_PERMISSION_READ)),
            Some("workspace-write") => Some(tr(k::INFO_PERMISSION_WRITE)),
            Some(crate::permission_picker::DANGER_SANDBOX) => Some(tr(k::INFO_PERMISSION_FULL)),
            _ => label("permission").or(sandbox),
        };
        let full_access = sandbox.or_else(|| label("permission"))
            == Some(crate::permission_picker::DANGER_SANDBOX);
        let context = value("contextPct").and_then(num_u64);
        let context_label = context.map(|pct| format!("ctx {pct}%"));
        let context_style = match context {
            Some(91..) => Style::default().fg(palette.accent_error),
            Some(76..) => Style::default().fg(palette.warning),
            _ => muted,
        };
        let preset = self.agent_preset_badge();
        let parts = [
            (
                permission,
                if full_access {
                    Style::default().fg(palette.warning)
                } else {
                    muted
                },
                Some((StatusHoverKind::Permission, "permissionSandbox")),
                false,
            ),
            (
                preset.as_deref(),
                muted,
                Some((StatusHoverKind::Preset, "agentPreset")),
                true,
            ),
            (
                label("model"),
                muted,
                Some((StatusHoverKind::ModelInfo, "model")),
                true,
            ),
            (
                label("reasoningEffort"),
                muted,
                Some((StatusHoverKind::ModelInfo, "reasoningEffort")),
                false,
            ),
            (
                context_label.as_deref(),
                context_style,
                Some((StatusHoverKind::Context, "context")),
                false,
            ),
            (
                self.multiline.then(|| tr(k::INFO_MULTILINE)),
                muted,
                None,
                false,
            ),
        ];
        let parts: Vec<_> = parts
            .into_iter()
            .filter_map(|(label, style, target, flexible)| {
                label.map(|label| {
                    (
                        label,
                        style,
                        target,
                        flexible,
                        UnicodeWidthStr::width(label),
                    )
                })
            })
            .collect();
        let sep = " · ";
        let sep_width = UnicodeWidthStr::width(sep);
        let mut spans = Vec::new();
        let mut hits = Vec::new();
        let mut used = 0;
        for (index, &(label, style, target, flexible, label_width)) in parts.iter().enumerate() {
            let join = if used > 0 { sep_width } else { 0 };
            let remaining = width.saturating_sub(used + join);
            let reserve: usize = parts[index + 1..]
                .iter()
                .map(|&(_, _, _, flexible, columns)| {
                    sep_width + if flexible { columns.min(4) } else { columns }
                })
                .sum();
            let budget = if flexible {
                remaining.saturating_sub(reserve).max(remaining.min(4))
            } else {
                remaining
            };
            let text = if label_width <= budget {
                label.to_string()
            } else if flexible && budget >= 2 {
                crate::selection::truncate(label, budget)
            } else {
                continue;
            };
            if join > 0 {
                spans.push(Span::styled(sep, muted));
                used += join;
            }
            let columns = UnicodeWidthStr::width(text.as_str());
            if let Some((kind, item)) = target {
                hits.push(VisibleStatusField {
                    rect: Rect::new(used as u16, 0, columns as u16, 1),
                    slot: StatusSlot::ComposerFooter,
                    kind,
                    item,
                });
            }
            used += columns;
            spans.push(Span::styled(text, style));
        }
        (spans, hits)
    }

    /// Phase 2 状态行（两种模式共用）：单行。按 status_items 过滤 +
    /// 值缺失隐藏；同语义段内用 ' · '、段间用 ' | '；整行超宽时只在末尾
    /// 省略，不拆第二行。空行不占位（无可显示项时返回空）。
    pub fn status_bar_lines(&self, width: usize) -> Vec<Line<'static>> {
        self.status_bar_view(width).line.into_iter().collect()
    }

    /// 状态行占据的显示行数（0 / 1；0 = 空行不占位）。
    pub fn status_bar_rows(&self, width: usize) -> usize {
        usize::from(self.status_bar_view(width).line.is_some())
    }

    /// Statusline 的完整呈现：单行文本 + 每个真实显示数据项的命中列范围。
    /// 超宽只在末尾省略（不再拆两行）；命中范围随截断裁掉不完整项。
    pub(crate) fn status_bar_view(&self, width: usize) -> StatusBarView {
        if width == 0 {
            return StatusBarView::default();
        }
        let segments = self.status_segments();
        if segments.is_empty() {
            return StatusBarView::default();
        }
        let mut full = String::new();
        let mut hits: Vec<crate::status_hover::StatusLineHit> = Vec::new();
        for (index, segment) in segments.iter().enumerate() {
            if index > 0 {
                full.push_str(" | ");
            }
            let offset = UnicodeWidthStr::width(full.as_str());
            full.push_str(&segment.text);
            if let Some(group) = segment.group {
                for (item, range) in &segment.items {
                    hits.push(crate::status_hover::StatusLineHit {
                        range: offset + range.start..offset + range.end,
                        item,
                        group,
                    });
                }
            }
        }
        let full_w = UnicodeWidthStr::width(full.as_str());
        let (text, visible_w) = if full_w <= width {
            (full, full_w)
        } else {
            // 单行优先：末尾省略，绝不把一行拆成两行改变布局高度。
            let (prefix, omitted) = truncate_prefix(&full, width.saturating_sub(1));
            let prefix_w = UnicodeWidthStr::width(prefix.as_str());
            if omitted && width > 0 {
                (format!("{prefix}…"), prefix_w)
            } else {
                (prefix, prefix_w)
            }
        };
        hits.retain(|hit| hit.range.end <= visible_w);
        StatusBarView {
            line: Some(Line::from(Span::styled(text, crate::theme::muted()))),
            hits,
        }
    }

    /// 按 registry 分组顺序构建语义段（合同 §6 示例配对）：会话组逐项独立；
    /// 进度组 turns·steps / turnElapsed·runningTasks / llmTime·toolTime /
    /// avgTTFT·tokPerSec；用量组 context / cacheHit / inputTokens·
    /// outputTokens。值缺失或未启用 → 该项消失；整段为空 → 不输出。
    /// 每段记录其真实显示数据项的稳定 id + 段内列范围；恒显的非目录段
    /// （otherSessions）没有可悬停项。
    fn status_segments(&self) -> Vec<StatusSegment> {
        use crate::status_hover::StatusGroup;
        let snap = self.status_snapshot.as_ref();
        // picker 打开期间的 Status 导航预览优先于 effective（关闭即还原）。
        let enabled = |id: &str| self.status_item_on(id);
        let mut segments = Vec::new();
        if enabled("agentPreset")
            && let Some(preset) = &self.agent_preset
            && preset.locked
        {
            segments.push(single_item(
                "agentPreset",
                preset.name.clone(),
                StatusGroup::Session,
            ));
        }
        // 会话组：每项独立段，原样值。`model` / `reasoningEffort` /
        // `permissionSandbox` 默认关闭（额外 statusline 默认关），但用户
        // 在 /statusline 显式开启时确实生成对应数据行；composer 底边框的
        // 基础信息始终常驻且不受这些开关影响（见 `composer_info_spans`）。
        for id in [
            "workdir",
            "gitBranch",
            "worktree",
            "gitDirty",
            "model",
            "provider",
            "reasoningEffort",
            "permissionSandbox",
        ] {
            if !enabled(id) {
                continue;
            }
            if let Some(v) = snap.and_then(|s| s.values.get(snapshot_key(id)))
                && let Some(text) = format_status_value(id, v)
            {
                segments.push(single_item(id, text, StatusGroup::Session));
            }
        }
        if enabled("sessionNameId") {
            let name = snap
                .and_then(|s| s.values.get("sessionName"))
                .and_then(|v| v.as_str());
            let id = snap
                .and_then(|s| s.values.get("sessionId"))
                .and_then(|v| v.as_str());
            let text = match (name, id) {
                (Some(n), Some(i)) => Some(format!("{n} · {i}")),
                (Some(n), None) => Some(n.to_string()),
                (None, Some(i)) => Some(i.to_string()),
                (None, None) => None,
            };
            if let Some(text) = text {
                segments.push(single_item("sessionNameId", text, StatusGroup::Session));
            }
        }
        // 进度组 + 用量组：成对段（每项保留自己的稳定 id）。
        let pair = |ids: &[&'static str], group: StatusGroup| -> Option<StatusSegment> {
            let mut items: Vec<(&'static str, String)> = Vec::new();
            for id in ids {
                if enabled(id)
                    && let Some(v) = snap.and_then(|s| s.values.get(snapshot_key(id)))
                    && let Some(text) = format_status_value(id, v)
                {
                    items.push((id, text));
                }
            }
            joined_items(items, group)
        };
        if let Some(s) = pair(&["turns", "steps"], StatusGroup::Progress) {
            segments.push(s);
        }
        if let Some(s) = pair(&["turnElapsed", "runningTasks"], StatusGroup::Progress) {
            segments.push(s);
        }
        if let Some(s) = pair(&["llmTime", "toolTime"], StatusGroup::Progress) {
            segments.push(s);
        }
        if let Some(s) = pair(&["avgTTFT", "tokPerSec"], StatusGroup::Progress) {
            segments.push(s);
        }
        // 用量组：context 聚合值（contextPct/contextUsed/contextMax 分键）。
        // 百分比外渲染条形（`▓▓░░ 62%` 风格，按 contextPct 驱动）；
        // 只有 pct 无 used/max 时仅显示条形+pct。
        if enabled("context")
            && let Some(snap) = snap
        {
            let pct = snap.values.get("contextPct").and_then(num_u64);
            let used = snap.values.get("contextUsed").and_then(num_u64);
            let max = snap.values.get("contextMax").and_then(num_u64);
            let mut parts = Vec::new();
            if let Some(p) = pct {
                parts.push(format!("{} {p}%", context_bar(p)));
            }
            if let (Some(u), Some(m)) = (used, max) {
                parts.push(format!("{} / {}", format_human(u), format_human(m)));
            }
            if !parts.is_empty() {
                segments.push(single_item(
                    "context",
                    tw!(k::STATUS_CONTEXT, "parts" => parts.join(" · ")),
                    StatusGroup::Usage,
                ));
            }
        }
        if let Some(s) = pair(&["cacheHit"], StatusGroup::Usage) {
            segments.push(s);
        }
        if let Some(s) = pair(
            &["inputTokens", "outputTokens", "deepseekBalance"],
            StatusGroup::Usage,
        ) {
            segments.push(s);
        }
        segments
    }
}

#[test]
fn quote_hints_follow_focus_fold_and_notices() {
    use crate::i18n::{Locale, LocaleOverride};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    let _locale = LocaleOverride::new(Some(Locale::Zh));
    for long in [false, true] {
        let mut model = TimelineModel::new();
        model.screen_mode = ScreenMode::Fullscreen;
        model.session_id = Some("local".into());
        model.generation = Some(1);
        let text = "body\n".repeat(if long { 22 } else { 1 });
        model.apply(&PresentationEvent::new(
            1,
            kind::USER_MESSAGE,
            serde_json::json!({"content": text}),
        ));
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        model.presentation_mut().handle_key(&key(KeyCode::Tab));
        let bar = |m: &TimelineModel| m.bottom_bar_lines(44, true)[0].to_string();
        let core = "Alt+R 引用   y 复制   Enter 详情";
        assert!(bar(&model).starts_with(core), "{}", bar(&model));
        assert_eq!(bar(&model).contains("e 展开"), long);
        model
            .presentation_mut()
            .handle_key(&key(KeyCode::Char('e')));
        assert_eq!(bar(&model).contains("e 折叠"), long);
        model.presentation_mut().handle_key(&key(KeyCode::Enter));
        let lines = model.reader_lines(40, 16);
        assert_eq!(
            lines[1].to_string(),
            "Alt+R 引用本段   y 复制本段   Y 复制全文"
        );
        assert!(lines[4].to_string().contains("body"));
        model.presentation_mut().close_viewer();
        model.set_transient_notice("notice");
        assert_eq!(bar(&model), "notice");
    }
}
