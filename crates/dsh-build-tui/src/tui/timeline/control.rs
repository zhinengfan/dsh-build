//! Control reducers for configuration, pickers, and work surfaces.

use super::*;
use serde_json::Value;

use crate::dto::control::DisplayConfig;
use crate::login_picker::LoginModal;
use crate::status::apply_display_config_minimal;
use crate::tui::team::TeamPanel;

fn doctor_rows(payload: &serde_json::Value, field: &str) -> Vec<(String, String)> {
    payload
        .get(field)
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|row| {
            let label = row.get("label")?.as_str()?.to_owned();
            let value = row.get("value")?.as_str()?.to_owned();
            Some((label, value))
        })
        .collect()
}

impl TimelineModel {
    /// `apply` 的事件族 reducer：族内臂顺序与原单一 match 完全一致，族间按调用顺序短路。
    pub(super) fn apply_config_family(
        &mut self,
        ev: &PresentationEvent,
        mutation: Option<&PresentationMutation>,
        render_minimal: bool,
    ) -> bool {
        let _ = ev;
        match mutation {
            None if ev.kind == kind::DISPLAY_CONFIG => {
                let config = DisplayConfig::from_payload(&ev.payload);
                if let Some(theme) = config.theme {
                    self.theme = theme;
                }
                // Phase 2: effective display config（TS 保存 + 重算后回推）。
                // minimal 映射进 VisibilityConfig；preset/items 保留给
                // Fullscreen 消费。
                if let Some(preset) = config.preset {
                    self.display_preset = Some(preset);
                    self.presentation
                        .set_display_preset(self.display_preset.as_deref());
                }
                if let Some(items) = config.items {
                    self.display_items.clear();
                    for (id, on) in items {
                        self.display_items.insert(id, on.as_bool().unwrap_or(false));
                    }
                    self.presentation.set_display_items(&self.display_items);
                    self.sync_picker_preview();
                }
                if let Some(minimal) = config.minimal.as_ref() {
                    apply_display_config_minimal(&mut self.visibility, minimal);
                }
                // user-level `/thinking` default. New payloads carry
                // `thinking.default` + `thinking.revision`; older payloads may
                // only carry the legacy `minimal.thinkingCollapsed` bool
                // (compat, not a second source). Re-apply existing nodes only
                // when the revision advances or the default truly changed;
                // ordinary settings saves / host notifications re-push the same
                // snapshot and must preserve manual `e` / Ctrl+E pins.
                let thinking_default = config
                    .thinking
                    .as_ref()
                    .and_then(|thinking| thinking.default_mode.as_deref())
                    .map(|value| ThinkingDefault::parse(Some(value)))
                    .or_else(|| {
                        config
                            .minimal
                            .as_ref()
                            .and_then(|minimal| minimal.thinking_collapsed)
                            .map(|collapsed| {
                                if collapsed {
                                    ThinkingDefault::Collapsed
                                } else {
                                    ThinkingDefault::Expanded
                                }
                            })
                    })
                    .unwrap_or(ThinkingDefault::Auto);
                let thinking_revision = config
                    .thinking
                    .as_ref()
                    .and_then(|thinking| thinking.revision)
                    .unwrap_or(self.thinking_revision);
                let explicit_apply = thinking_revision > self.thinking_revision;
                if thinking_revision > self.thinking_revision {
                    self.thinking_revision = thinking_revision;
                }
                let default_changed = thinking_default != self.thinking_default;
                self.apply_thinking_default(thinking_default, explicit_apply || default_changed);
                if let Some(enabled) = config
                    .timeline
                    .as_ref()
                    .and_then(|timeline| timeline.enabled)
                    && !self.pending_timeline_toggle
                    && self.timeline_request_id.is_none()
                {
                    self.show_timeline = enabled;
                    self.presentation.set_show_timeline(enabled);
                    // rework: an effective-off snapshot retires any owed
                    // blocker explanation; effective-on is not itself proof
                    // that the user just enabled it, so it never arms one.
                    if !enabled {
                        self.timeline_rail_notice_armed = false;
                    }
                }
                if render_minimal {
                    // display config acts on not-yet-committed rows too.
                    // Re-screen first, then release only retained unknown rows
                    // whose own item is now on.
                    self.rescreen_pending();
                    if self.minimal_item_on("unknownFallback") {
                        self.release_hidden_unknown();
                    }
                }
                true
            }
            None if ev.kind == kind::STATUS_CONFIG => {
                // Phase 2: effective status 条目选择（完整快照替换）。
                if let Some(items) = ev.payload.get("items").and_then(|v| v.as_object()) {
                    self.status_items.clear();
                    for (id, on) in items {
                        self.status_items
                            .insert(id.clone(), on.as_bool().unwrap_or(false));
                    }
                }
                // 条目集合变化由下一帧命中几何重新核对：仍可见的项保留
                // 悬停，消失项自然清空。
                true
            }
            None if ev.kind == kind::STATUS_SNAPSHOT => {
                // Phase 2: runtime 快照 lane —— revision 单调，旧不覆盖新。
                let revision = ev
                    .payload
                    .get("revision")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                if self
                    .status_snapshot
                    .as_ref()
                    .is_some_and(|s| s.revision >= revision)
                {
                    return true;
                }
                let as_of_seq = ev
                    .payload
                    .get("asOfSeq")
                    .and_then(|v| v.as_u64())
                    .and_then(|v| u32::try_from(v).ok())
                    .unwrap_or(0);
                let values = ev
                    .payload
                    .get("values")
                    .and_then(|v| v.as_object())
                    .cloned()
                    .unwrap_or_default();
                // language 设置的唯一事实源在 TS（configStore）；这里只
                // 消费快照携带的 locale 代码 —— 切换即生效（下一帧全 UI 换
                // 语言，无需重启）。同值不标脏。
                if crate::i18n::apply_locale_code(values.get("locale").and_then(|v| v.as_str())) {
                    self.presentation.refresh_delivery_titles();
                    self.dirty = true;
                }
                self.status_snapshot = Some(StatusSnapshot {
                    revision,
                    as_of_seq,
                    values,
                });
                // 周期快照刷新不是"离开"：保留最近鼠标坐标，由下一帧
                // 命中几何按真实可见范围重新核对（数值更新不闪掉摘要）。
                true
            }
            None if ev.kind == kind::WORK_SURFACE_SNAPSHOT => {
                if let Some(snapshot) = parse_snapshot(&ev.payload) {
                    TeamPanel::apply_snapshot(self, &ev.payload);
                    self.apply_work_surface_snapshot(snapshot);
                } else {
                    self.work_surface_error = Some(WorkSurfaceError {
                        operation: "refresh".into(),
                        message: tr(k::WS_INVALID_SNAPSHOT).into(),
                        session_id: self.session_id.clone(),
                        generation: self.generation,
                        revision: None,
                    });
                }
                true
            }
            None if ev.kind == kind::SUBAGENT_TRANSCRIPT => {
                if let Some(transcript) = parse_transcript(&ev.payload) {
                    self.apply_transcript(transcript);
                } else {
                    self.work_surface_error = Some(WorkSurfaceError {
                        operation: "transcript".into(),
                        message: tr(k::WS_INVALID_TRANSCRIPT).into(),
                        session_id: self.session_id.clone(),
                        generation: self.generation,
                        revision: None,
                    });
                }
                true
            }
            None if ev.kind == kind::SUBAGENT_TRANSCRIPT_UPDATE => {
                if let Some(update) = parse_transcript_update(&ev.payload) {
                    self.apply_transcript_update(update);
                } else {
                    self.work_surface_error = Some(WorkSurfaceError {
                        operation: "transcript".into(),
                        message: tr(k::WS_INVALID_TRANSCRIPT).into(),
                        session_id: self.session_id.clone(),
                        generation: self.generation,
                        revision: None,
                    });
                }
                true
            }
            None if ev.kind == kind::WORK_SURFACE_ERROR => {
                if let Some(error) = parse_error(&ev.payload) {
                    if self.accepts_surface_identity(error.session_id.as_deref(), error.generation)
                    {
                        self.command_hint = Some(CommandHint::new(
                            tw!(k::WS_PANEL_ERROR, "msg" => error.message),
                            HintOutcome::Error,
                        ));
                        self.work_surface_error = Some(error);
                    }
                }
                true
            }
            None if ev.kind == kind::JOB_DETAIL_OUTPUT => {
                if let Some(panel) = &mut self.team_panel {
                    self.dirty |= panel.apply_job_output(&ev.payload);
                }
                true
            }
            None if ev.kind == kind::JOB_OUTPUT => {
                // (job-output notifications): fold the batch into the
                // Fullscreen Timeline as process-live folded rows (summary +
                // expandable body, terminal summary). Session-guarded like the
                // other work-surface controls — the first batch may seed the
                // surface identity (the entry snapshot normally arrives long
                // before any job exists); afterwards anything off-identity
                // drops. Minimal consumes this kind silently — its committed
                // scrollback is print-once durable projection and the
                // notification tier has no expandable surface there
                // (recorded honest degradation).
                if let Some(batch) = parse_job_output(&ev.payload) {
                    if self.session_id.is_none() {
                        self.session_id = Some(batch.session_id.clone());
                    }
                    if self.generation.is_none() {
                        self.generation = Some(batch.generation);
                    }
                    let identity_ok = self.session_id.as_deref() == Some(batch.session_id.as_str())
                        && self.generation == Some(batch.generation);
                    if identity_ok {
                        // ONE shared presentation model. Minimal never
                        // prints a notification automatically (print-once),
                        // but the retained source stays in the same execution
                        // node so the explicit `/expand` append can reach it.
                        self.presentation_mut().apply_job_output(&batch);
                        // a job-output batch is a process-live fact folded
                        // into display nodes WITHOUT advancing the durable
                        // watermark. Mark the fold non-stashable so a later
                        // switch-away evicts the cache entry instead of caching
                        // rows the Session Log does not contain; the next
                        // authoritative history-batch fold clears the marker.
                        self.presentation.mark_transient_touched();
                        self.dirty = true;
                    }
                } else {
                    self.work_surface_error = Some(WorkSurfaceError {
                        operation: "job_output".into(),
                        message: tr(k::WS_INVALID_JOB_OUTPUT).into(),
                        session_id: self.session_id.clone(),
                        generation: self.generation,
                        revision: None,
                    });
                }
                true
            }
            None if ev.kind == kind::USER_MESSAGE_UPDATE => {
                // host-facts (MAJOR-1 fix): the deferred read-only
                // placeholder update for an image-bearing user message whose
                // images were offloaded after the bubble was projected (live
                // path). Fullscreen: update that User node IN PLACE — never a
                // second bubble. Minimal: consume silently — the committed
                // native scrollback is immutable by design; the image_offload
                // marker row (which names the attachment) is the minimal-side
                // surface for the same fact.
                let target = match (
                    ev.payload.get("seq").and_then(|value| value.as_u64()),
                    crate::dto::payload_text(&ev.payload),
                ) {
                    (Some(seq), Some(text)) => u32::try_from(seq).ok().map(|seq| (seq, text)),
                    _ => None,
                };
                if let Some((seq, text)) = target {
                    // an in-place placeholder edit rewrites node body from
                    // a control frame; when it actually changed the model, the
                    // fold is no longer a pure durable prefix and must not be
                    // stashed until an authoritative durable rebuild.
                    if self.presentation.apply_user_update(seq, &text) {
                        self.presentation.mark_transient_touched();
                    }
                    self.dirty = true;
                }
                true
            }
            None if ev.kind == kind::SCREEN_MODE => {
                if let Some(mode) = ev
                    .payload
                    .get("mode")
                    .and_then(|value| value.as_str())
                    .and_then(ScreenMode::parse)
                    && mode != self.screen_mode
                {
                    // fullscreen 与 startupScreenMode 同一
                    // 环境守卫 —— 哑终端保持 Minimal + 提示一次（请求不静默
                    // 丢弃）。
                    if mode == ScreenMode::Fullscreen && self.fullscreen_env_blocked() {
                        self.command_hint = Some(CommandHint::new(
                            tr(k::TERMINAL_FULLSCREEN_BLOCKED),
                            HintOutcome::Warning,
                        ));
                    } else {
                        match mode {
                            ScreenMode::Minimal => self.enter_minimal_mode(),
                            ScreenMode::Fullscreen => self.deactivate_minimal_renderer(),
                        }
                        self.screen_mode = mode;
                        // rework: a mode guard hint (`/timeline`/`/jump`
                        // names the mode it is unavailable in) belongs to the
                        // mode that produced it. Carrying it into the new mode
                        // would claim the command is still unavailable there.
                        self.transient_notice = None;
                        // 切换布局后等待下一次指针移动。
                        self.clear_status_hover();
                        self.presentation.clear_completion_hover();
                    }
                }
                true
            }
            None if ev.kind == kind::TIMELINE_TOGGLE => {
                // rework: `/timeline` is a Fullscreen-only control. The
                // guard reads the ACTUAL current mode at apply time (never the
                // startup preference or a TS mirror). Minimal writes nothing,
                // flips nothing and leaves the screen mode alone; only a real
                // Fullscreen toggle produces one persist request for the host.
                if self.screen_mode != ScreenMode::Fullscreen {
                    self.set_transient_notice(tr(k::NOTICE_TIMELINE_FULLSCREEN));
                    return true;
                }
                let desired = !self.show_timeline;
                self.show_timeline = desired;
                self.presentation.set_show_timeline(desired);
                self.pending_timeline_toggle = true;
                self.dirty = true;
                true
            }
            None if ev.kind == kind::TIMELINE_RESULT => {
                let request = ev.payload.get("requestId").and_then(|value| value.as_str());
                if self.pending_timeline_toggle || request != self.timeline_request_id.as_deref() {
                    return true;
                }
                self.timeline_request_id = None;
                let outcome = ev.payload.get("outcome").and_then(|value| value.as_str());
                let enabled = ev.payload.get("enabled").and_then(|value| value.as_bool());
                if let Some(enabled) = enabled {
                    self.show_timeline = enabled;
                    self.presentation.set_show_timeline(enabled);
                }
                // rework: only a host-confirmed saved+enabled toggle arms
                // the renderer-blocker explanation. A failed/overridden/
                // unavailable outcome keeps its own `command_result` text and
                // must not leave a stale rail reason behind. An unknown
                // outcome (no explicit `saved`) also proves nothing, so it
                // does not arm either.
                match outcome {
                    Some("saved") => {
                        self.timeline_rail_notice_armed = enabled == Some(true);
                        if let Some(reason) = self.timeline_rail_notice_text() {
                            self.set_transient_notice(reason);
                        }
                    }
                    Some("overridden" | "failed" | "unavailable") => {
                        self.timeline_rail_notice_armed = false;
                    }
                    _ => {}
                }
                self.dirty = true;
                true
            }
            None if ev.kind == kind::DOCTOR => {
                let doctor_items = ev
                    .payload
                    .get("items")
                    .and_then(|items| serde_json::from_value(items.clone()).ok());
                self.doctor_attention = doctor_rows(&ev.payload, "attention");
                self.doctor_host = doctor_rows(&ev.payload, "host");
                self.doctor = Some(super::super::diagnostics::DoctorPage::new(
                    self,
                    doctor_items,
                ));
                self.command_hint = None;
                self.dirty = true;
                true
            }
            None if ev.kind == kind::MCP_OPEN => {
                self.mcp = Some(super::super::diagnostics::McpPage::new(
                    ev.payload["selected"].as_str().unwrap_or_default(),
                ));
                self.command_hint = None;
                self.dirty = true;
                true
            }
            None if ev.kind == kind::MCP_SNAPSHOT => {
                if let Some(page) = self.mcp.as_mut() {
                    page.update(&ev.payload);
                }
                self.dirty = true;
                true
            }
            None if ev.kind == kind::TRANSCRIPT_REQUEST => {
                // `/transcript` 全量转写逃逸面（注册）。
                // Minimal：置位待帧管线 print-once 输出（Grok 形态是 $PAGER
                // 悬停；dsh 现阶段以回滚提示等价实现，偏差记录在案）。
                // Fullscreen：时间线本身就是全量历史，给中性指引。
                if self.is_side_pane {
                    let lines = self.session_transcript_lines(usize::MAX);
                    if lines.is_empty() {
                        self.set_transcript_empty_hint();
                    } else {
                        let text = lines
                            .iter()
                            .skip(1)
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                            .join("\n");
                        self.presentation
                            .open_text_viewer(tr(k::TRANSCRIPT_TITLE), text);
                    }
                } else if self.screen_mode == ScreenMode::Minimal {
                    self.transcript_pending = true;
                } else {
                    self.command_hint = Some(CommandHint::new(
                        tr(k::TRANSCRIPT_FULLSCREEN_HINT),
                        HintOutcome::Neutral,
                    ));
                }
                self.dirty = true;
                true
            }
            None if ev.kind == kind::EXPAND => {
                if self.is_side_pane {
                    if !self.presentation.open_latest_tool_reader() {
                        self.command_hint =
                            Some(CommandHint::new(tr(k::EXPAND_NONE), HintOutcome::Neutral));
                    }
                } else {
                    self.request_expand();
                }
                true
            }
            _ => false,
        }
    }

    /// `apply` 的事件族 reducer：族内臂顺序与原单一 match 完全一致，族间按调用顺序短路。
    pub(super) fn apply_picker_family(
        &mut self,
        ev: &PresentationEvent,
        mutation: Option<&PresentationMutation>,
    ) -> bool {
        let _ = ev;
        match mutation {
            None if ev.kind == kind::DISPLAY_PICKER || ev.kind == kind::STATUS_PICKER => {
                let kind = if ev.kind == kind::DISPLAY_PICKER {
                    PickerKind::Display
                } else {
                    PickerKind::Status
                };
                let projection =
                    ev.payload.get("projection").and_then(Value::as_bool) == Some(true);
                if let Some(mut updated) = ConfigPicker::from_payload(kind, &ev.payload) {
                    if let Some(picker) = self.picker.as_mut().filter(|picker| picker.kind == kind)
                    {
                        picker.refresh(updated);
                    } else if !projection {
                        if let Some(parent) = self.settings_picker()
                            && let Some(index) = updated
                                .scopes
                                .iter()
                                .position(|scope| scope == parent.scope())
                        {
                            updated.select_scope(index);
                        }
                        self.resolve_pending_to_composer();
                        self.close_sheet_help();
                        self.picker = Some(updated);
                    }
                    self.sync_pending_config();
                }
                true
            }
            None if ev.kind == kind::USAGE => {
                // `/usage` 只读面板：payload 为空，面板直接读当前
                // `status_snapshot`（单一事实源，不接收第二份统计快照）。
                self.resolve_pending_to_composer();
                self.open_usage();
                true
            }
            None if ev.kind == kind::REWIND_PICKER => {
                // `/rewind`、`/undo` 或空闲时连按两次 Esc 打开回退选择器。
                // TS 返回有 `turn/end` 的回合，包括中止和出错的回合。
                // 选中的截点包含该回合的 `turn/end` 事件。
                // 时间线的 `f` 快捷键另有限制，只能选择成功回合。
                // #5 merge：缓冲键原样归还 composer。
                self.resolve_pending_to_composer();
                if let Some(picker) = RewindPicker::from_payload(&ev.payload) {
                    self.rewind_picker = Some(picker);
                }
                self.dirty = true;
                true
            }
            None if ev.kind == kind::JUMP_PICKER => {
                // bare Fullscreen picker only. Rows come from
                // the one turn-anchor projection; opening captures the reader
                // state for an exact Esc restore.
                self.resolve_pending_to_composer();
                if self.screen_mode != ScreenMode::Fullscreen {
                    self.show_toast(tr(k::NOTICE_JUMP_FULLSCREEN), HintOutcome::Error);
                    self.dirty = true;
                    return true;
                }
                let rows: Vec<JumpRow> = self
                    .presentation
                    .jump_turn_rows()
                    .into_iter()
                    .map(|(turn, label, outcome)| JumpRow {
                        turn,
                        label,
                        outcome,
                    })
                    .collect();
                if rows.len() < 2 {
                    self.show_toast(tr(k::NOTICE_JUMP_NEEDS_TURNS), HintOutcome::Error);
                    self.dirty = true;
                    return true;
                }
                self.presentation.clear_rail_hover();
                if self.jump_picker.is_none() {
                    self.jump_restore = Some((
                        self.presentation.selected_id(),
                        self.presentation.anchor(),
                        self.presentation.follow(),
                        self.presentation.scroll_top(),
                    ));
                }
                let active = self.presentation.active_turn_number();
                self.jump_picker = Some(JumpPicker::open(rows, active));
                self.dirty = true;
                true
            }
            None if ev.kind == kind::AUXILIARY_PICKER => {
                self.update_auxiliary(&ev.payload);
                true
            }
            None if ev.kind == kind::MODEL_PICKER => {
                let payload = &ev.payload;
                let stage = payload["stage"].as_str();
                if let Some(request_id) = payload["requestId"].as_str() {
                    let Some(open) = self.model_picker.as_mut().filter(|p| {
                        p.pending_pick.as_deref() == Some(request_id)
                            && payload["revision"]
                                .as_u64()
                                .is_none_or(|r| r == u64::from(p.revision))
                    }) else {
                        return true;
                    };
                    match stage {
                        Some("reasoning") => {
                            if let Some(mut picker) = ModelPicker::from_payload(payload) {
                                open.pending_pick = None;
                                picker.previous_flat = self.model_picker.take().map(Box::new);
                                self.model_picker = Some(picker);
                            }
                        }
                        Some("resolved") => {
                            if let Some((provider, model)) =
                                payload["provider"].as_str().zip(payload["model"].as_str())
                            {
                                let mut action =
                                    TuiAction::model_apply(provider, model, None, open.revision);
                                action.scope = open.scope.map(|scope| scope.id().into());
                                action.snapshot_id = open.snapshot_id;
                                action.request_id = open.pending_pick.clone();
                                self.pending_model_apply = Some(action);
                            }
                        }
                        Some("applied") => self.close_model_picker(),
                        Some("image") => open.show_conflict(payload),
                        Some("failed") => {
                            open.pending_pick = None;
                            open.feedback = payload["text"].as_str().map(str::to_owned);
                        }
                        _ => return true,
                    }
                } else if let Some(mut picker) = ModelPicker::from_payload(payload) {
                    let projection = payload["projection"].as_bool() == Some(true);
                    if picker.snapshot_id.is_some() && picker.revision < self.model_catalog_revision
                    {
                        return true;
                    }
                    if projection {
                        let Some(previous) = self.model_picker.as_ref().filter(|p| {
                            p.snapshot_id == picker.snapshot_id && picker.revision > p.revision
                        }) else {
                            return true;
                        };
                        picker.preserve_window_from(previous);
                    } else {
                        self.resolve_pending_to_composer();
                    }
                    if picker.snapshot_id.is_some() {
                        self.model_catalog_revision = picker.revision;
                    }
                    self.pending_model_apply = None;
                    self.model_picker = Some(picker);
                }
                self.model_picker_hit = None;
                self.dirty = true;
                true
            }
            None if ev.kind == kind::AGENT_PRESET => {
                self.agent_preset = serde_json::from_value(ev.payload.clone()).ok();
                self.dirty = true;
                true
            }
            None if ev.kind == kind::AGENT_PRESET_DEFAULT => {
                use crate::settings_picker::DefaultPreset;

                let can_open = ev.payload.get("canOpen").and_then(Value::as_bool) == Some(true);
                if let Some(name) = ev.payload.get("name").and_then(Value::as_str) {
                    self.default_agent_preset = DefaultPreset::Named(name.into());
                } else if !can_open || !matches!(self.default_agent_preset, DefaultPreset::Named(_))
                {
                    self.default_agent_preset = DefaultPreset::Unavailable { can_open };
                }
                self.default_preset_identity =
                    ev.payload.get("id").and_then(Value::as_str).map(|id| {
                        (
                            id.into(),
                            ev.payload.get("explicit").cloned().unwrap_or(Value::Null),
                        )
                    });
                if let Some(picker) = self.settings_picker.as_mut() {
                    picker.default_preset = self.default_agent_preset.clone();
                    picker
                        .preset_identity
                        .clone_from(&self.default_preset_identity);
                }
                self.dirty = true;
                true
            }
            None if ev.kind == kind::AGENT_PRESET_OPEN_FAILED => {
                if let Some(picker) = self.settings_picker.as_mut()
                    && let Some(request_id) = ev.payload.get("requestId").and_then(Value::as_str)
                    && picker.preset_open_request.as_deref() == Some(request_id)
                {
                    picker.preset_open_request = None;
                    if let Some(message) = ev.payload.get("message").and_then(Value::as_str) {
                        self.show_toast(message, HintOutcome::Error);
                    }
                    self.dirty = true;
                }
                true
            }
            None if ev.kind == kind::AGENT_PRESET_PICKER => {
                if let Some(mut picker) =
                    crate::preset_picker::PresetPicker::from_payload(&ev.payload)
                {
                    if let Some(request_id) = picker.settings_request.as_deref() {
                        let Some(parent) = self.settings_picker.as_mut() else {
                            return true;
                        };
                        if parent.preset_open_request.as_deref() != Some(request_id) {
                            return true;
                        }
                        parent.preset_open_request = None;
                        if let Some(id) = parent.pending_preset_id() {
                            picker.select_id(id);
                        }
                        self.settings_picker_hit = None;
                    }
                    self.resolve_pending_to_composer();
                    self.preset_picker = Some(picker);
                    self.preset_picker_hit.clear();
                    self.close_sheet_help();
                    self.sheet.panel = Rect::default();
                    self.sheet.tabs.clear();
                    self.sheet.more = Rect::default();
                }
                self.dirty = true;
                true
            }
            None if ev.kind == "change_preview" => {
                self.dirty |= self.fullscreen_mut().apply_change_preview(&ev.payload);
                true
            }
            None if ev.kind == kind::AGENT_PRESET_RESULT => {
                if let Some(picker) = self.preset_picker.as_mut()
                    && let Some(request_id) = ev.payload.get("requestId").and_then(Value::as_str)
                    && let Some(saved) = ev.payload.get("saved").and_then(Value::as_bool)
                    && let Some(message) = ev.payload.get("message").and_then(Value::as_str)
                    && picker.apply_result(request_id, saved)
                {
                    if saved {
                        self.close_preset_picker();
                    }
                    self.show_toast(
                        message,
                        if saved {
                            HintOutcome::Success
                        } else {
                            HintOutcome::Error
                        },
                    );
                    self.dirty = true;
                }
                true
            }
            None if ev.kind == kind::PERMISSION_PICKER => {
                // TS 解析 `/permission` 后回推的 sandbox preset 选项 ——
                // 打开就地浮层。
                // #5 merge：缓冲键原样归还 composer。
                self.resolve_pending_to_composer();
                if let Some(picker) = PermissionPicker::from_payload(&ev.payload) {
                    self.permission_picker = Some(picker);
                }
                self.dirty = true;
                true
            }
            None if ev.kind == kind::PERMISSION_PRESETS => {
                // 权限环数据面（与 picker 载荷同形，
                // 不开浮层）。Shift+Tab 循环的环从它运行时构建（官方
                // permissionPresets.names 折出；跳 custom；危险预设受确认面
                // 保护）。应用仍走官方 command-submit 通道。
                self.permission_ring = PermissionRing::from_payload(&ev.payload);
                self.dirty = true;
                true
            }
            None if ev.kind == kind::WORKSPACE_PANEL => {
                self.apply_workspace_frame(&ev.payload);
                true
            }
            None if ev.kind == kind::RESUME_WORKSPACE => {
                if let Some(picker) = self.resume_picker.as_mut() {
                    picker.apply_workspace(&ev.payload);
                }
                true
            }
            None if ev.kind == kind::RESUME_PICKER => {
                // TS 解析 `/resume`（守卫通过）后回推的候选会话
                // 行 —— 打开就地浮层（阻塞弹层环同层）。守卫失败 TS 只发中性
                // hint，浮层不弹。
                // 寿命墓碑 —— 已结束寿命的迟到帧（snapshotId ≤
                // 墓碑）整帧丢弃：不开层、不刷新、不 dirty。不能只依赖 TS 收
                // 到 close 的时序（在飞构建/投递对销毁有窗口）；token 每帧单
                // 调，新寿命的 snapshotId 恒大于墓碑、照常开层。载荷无
                // `snapshotId` 缺失时不能替换另一个已知的打开。
                if let Some(id) = crate::resume_picker::payload_snapshot_id(&ev.payload)
                    && self
                        .resume_snapshot_tombstone
                        .is_some_and(|tomb| id <= tomb)
                {
                    return true;
                }
                if let Some(current) = self.resume_picker.as_ref().and_then(|p| p.snapshot_id) {
                    match crate::resume_picker::payload_snapshot_id(&ev.payload) {
                        Some(incoming) if incoming > current => self.close_resume_picker(),
                        Some(incoming) if incoming == current => {}
                        _ => return true,
                    }
                }
                // 面板已打开时的重推（归档往返 / 刷新）是**就地刷新**：换
                // 行表与 revision，保留查询、搜索聚焦态与光标（见
                // `ResumePicker::apply_payload`）。保留的查询非空 → 排一次
                // 「用新 revision 重发搜索」：远端结果按 revision 归属，宿主
                // 丢弃旧 revision 的结果，不重发结果面会静默变空。
                if self.resume_picker.is_some() {
                    // A re-open/refresh while the picker already owns input
                    // cannot adopt a pre-owner window. Resolve any residual
                    // handoff before applying replacement rows, so stale keys
                    // never cross this lifecycle.
                    self.resolve_pending_to_composer();
                }
                let accepted = match self.resume_picker.as_mut() {
                    Some(picker) => match picker.apply_payload(&ev.payload) {
                        Some(search) => {
                            self.pending_resume_search |= search;
                            true
                        }
                        None => false,
                    },
                    None => {
                        self.pending_picker_query = None;
                        if let Some(mut picker) = ResumePicker::from_payload(&ev.payload) {
                            // keys typed between the `/resume` Enter
                            // and this control were buffered (pending input
                            // ownership) — they ARE the search query. Focus the
                            // search line and hand them over; the frame loop
                            // emits the `resume-search` via the outbox.
                            let adopt =
                                self.pending_input_ownership
                                    .as_ref()
                                    .is_some_and(|pending| {
                                        pending.state == PendingInputState::AwaitingOwner
                                            && pending.deadline > Instant::now()
                                            && pending.session_id == self.session_id
                                            && pending.generation == self.generation
                                    });
                            if adopt {
                                if let Some(pending) = self.pending_input_ownership.take() {
                                    let query_changed = picker.ingest_buffered_keys(&pending.keys);
                                    if query_changed {
                                        self.pending_picker_query =
                                            Some(picker.query.text().to_string());
                                    }
                                }
                            }
                            // On-demand lazy `全部`/`已归档`：本打开寿命若已落在
                            // 全部且剩余行仍在加载（或失败可重试），把一次性
                            // `resume-load-all` 停在帧循环出口（控制处理没有
                            // action 出口）。纯检查不消耗一次性标记：帧循环的
                            // `take_pending_resume_load_all` 才消费它，并对当前
                            // 浮层复核，旧寿命的停靠不会强加给新寿命。
                            if picker.wants_remaining_load() {
                                self.pending_resume_load_all = true;
                            }
                            self.resume_picker = Some(picker);
                            true
                        } else {
                            // A malformed/rejected owner control must close
                            // the handoff just like an explicit cancellation;
                            // otherwise the stale window could be adopted by
                            // the next valid picker in this process.
                            self.resolve_pending_to_composer();
                            false
                        }
                    }
                };
                if accepted {
                    self.resume_loading = None;
                }
                if accepted
                    && let Some((text, success)) = self
                        .resume_picker
                        .as_mut()
                        .and_then(|picker| picker.take_host_notice(&ev.payload))
                {
                    let outcome = if success {
                        HintOutcome::Success
                    } else {
                        HintOutcome::Error
                    };
                    self.show_toast(&text, outcome);
                }
                self.dirty = true;
                true
            }
            None if ev.kind == kind::RESUME_SEARCH_RESULTS => {
                // `resume-search` 的结果帧 —— `items` 只注解面板已持有的
                // 行（未知 id 丢弃），`building` / `error` 是状态行。过期帧
                // （query 或 revision 对不上）整帧忽略：查询已换或列表已重推
                // 时，旧结果不该再改行面/片段。
                if let Some(picker) = self.resume_picker.as_mut() {
                    picker.apply_search_results(&ev.payload);
                }
                self.dirty = true;
                true
            }
            None if ev.kind == kind::CONFIG_SAVE_RESULT => {
                self.settle_config_edit(&ev.payload);
                true
            }
            None if ev.kind == kind::SETTINGS_PICKER => {
                match self.settings_picker.as_mut() {
                    Some(picker) => {
                        picker.apply_payload(&ev.payload);
                    }
                    None if ev
                        .payload
                        .get("projection")
                        .and_then(|value| value.as_bool())
                        != Some(true) =>
                    {
                        self.resolve_pending_to_composer();
                        if let Some(mut picker) = SettingsPicker::from_payload(&ev.payload) {
                            picker.page = self.settings_page;
                            picker.default_preset = self.default_agent_preset.clone();
                            picker
                                .preset_identity
                                .clone_from(&self.default_preset_identity);
                            self.settings_picker = Some(picker);
                        }
                    }
                    None => {}
                }
                self.sync_pending_config();
                true
            }
            None if ev.kind == kind::LOGIN_ATTEMPT => {
                // `/login`：登录模态全量快照——
                // 打开 / 就地刷新。revision 过期帧（`<=` 当前）与结算帧的
                // 丢弃/关层判定都在 `LoginModal::apply_payload` 内：stale 帧
                // 整帧忽略（内容与相位都不变）；settled 帧标 `closed` 后由
                // 这里关层（合同 §1 不变量 4，结果文案走 `command_result`）。
                // 开层时缓冲键原样归还 composer（#5 merge 同款）—— 本模态
                // 不收编待办键（无搜索行）；畸形/被拒的 owner control 同样
                // 关闭 handoff（resume 臂同款注释的防竞态语义）。
                self.resolve_pending_to_composer();
                match self.login.as_mut() {
                    Some(modal) => {
                        modal.apply_payload(&ev.payload);
                        if modal.closed {
                            self.close_login();
                        }
                    }
                    None => {
                        self.login = LoginModal::from_payload(&ev.payload);
                    }
                }
                self.dirty = true;
                true
            }
            _ => false,
        }
    }

    /// `apply` 的事件族 reducer：族内臂顺序与原单一 match 完全一致，族间按调用顺序短路。
    pub(super) fn apply_queue_family(
        &mut self,
        ev: &PresentationEvent,
        mutation: Option<&PresentationMutation>,
    ) -> bool {
        let _ = ev;
        match mutation {
            None if ev.kind == kind::TASKS_PANE_OPEN => {
                self.resolve_pending_to_composer();
                if let Some(panel) = &mut self.team_panel {
                    panel.open();
                } else {
                    self.team_open_requested = true;
                }
                self.dirty = true;
                true
            }
            None if ev.kind == kind::TODO_OPEN => {
                // `/todo` opens and focuses the list in both modes.
                self.open_todo_panel();
                self.dirty = true;
                true
            }
            None if ev.kind == kind::SUBMISSION_QUEUE || ev.kind == kind::SUBMISSION_QUEUE_OPEN => {
                // （队列可见性三反馈之面板自动弹出）：0→N 边沿触发
                // 自动 open —— visible-only，不抢焦点不夺键（键盘所有权由
                // `queue_has_keyboard` 在分发时判定； Tasks auto-open 同款
                // 模式）。手动开过的面板不打扰。
                // Claim receipts are presentation receipts, not new queue work:
                // the auto-open edge counts real rows only.
                let before = self.submission_queue.active_len();
                self.submission_queue
                    .apply_payload(&ev.payload, ev.kind == kind::SUBMISSION_QUEUE_OPEN);
                self.submission_queue.auto_open_edge(before);
                // 编辑中的条目已从队列消失或在快照里不再
                // 可编辑（已被 claim、变 preparing/steer）→ 退出编辑并还原
                // stash（Grok cancel_editing_queued_for_lost_row 同语义；
                // restore 在帧循环顶部执行，textarea 只在那里可达）。
                // the latch is only a hint that the
                // snapshot was unavailable, not proof the edit is over. A
                // staged handoff briefly publishes `preparing` and then
                // re-inserts the SAME row as an editable Inbox next-turn; if
                // that later snapshot is editable, drop the stale latch.
                if let Some(edit) = &self.queue_editing {
                    let editable = self
                        .submission_queue
                        .items()
                        .iter()
                        .find(|item| item.id == edit.id)
                        .is_some_and(|item| item.editable);
                    if editable {
                        self.pending_queue_edit_exit = false;
                        if let Some(edit) = self.queue_editing.as_mut() {
                            edit.unavailable_frames = 0;
                        }
                    } else {
                        self.pending_queue_edit_exit = true;
                    }
                }
                self.dirty = true;
                true
            }
            None if ev.kind == kind::QUEUE_EDIT_LOAD => {
                // TS 已解析待编辑条目全文，请求回装
                // composer（帧循环顶部消费 —— textarea 只在 run loop 可达）。
                // before the first load is consumed the
                // composer has not been captured/overwritten yet, so the user's
                // LAST `e` intent wins (first-load-wins used to silently drop
                // it). While an edit is already active, a second target is
                // refused with visible feedback instead of switching rows.
                let parsed = match (ev.payload.get("id"), ev.payload.get("text")) {
                    (Some(id), Some(text)) => match (id.as_str(), text.as_str()) {
                        (Some(id), Some(text)) => Some((id.to_string(), text.to_string())),
                        _ => None,
                    },
                    _ => None,
                };
                if let Some(load) = parsed {
                    if self.queue_editing.is_some() {
                        // a transient notice cannot mask a real write
                        // warning; it expires on its own and is never a
                        // persistent edit-state hint.
                        self.set_transient_notice(tr(k::INFO_QUEUE_EDIT_BUSY));
                    } else {
                        // keep a small newest-last history so a final
                        // target that became invalid at consume time does not
                        // silently discard the previous valid `e` intent.
                        self.pending_queue_edit_load.push(load);
                        if self.pending_queue_edit_load.len() > 4 {
                            self.pending_queue_edit_load.remove(0);
                        }
                    }
                }
                self.dirty = true;
                true
            }
            None if ev.kind == kind::QUEUE_EDIT_SYNC_RESULT => {
                // (real acceptance screenshot): a
                // queued row consumed by a normal turn boundary is the send the
                // user already saw. It is not a write failure and must stay
                // quiet — no internal-state recap and no claim about delivery.
                // Only a real write error on the current edit, or on a finished
                // edit, earns a concise notice. Results carry a write sequence;
                // older results are fenced by the current edit or receipt.
                let id = ev.payload.get("id").and_then(|value| value.as_str());
                let status = ev.payload.get("status").and_then(|value| value.as_str());
                let seq = ev
                    .payload
                    .get("seq")
                    .and_then(|value| value.as_u64())
                    .map(|value| value as u32);
                if let Some(id) = id {
                    let current = self.queue_editing.as_ref().is_some_and(|edit| {
                        edit.id == id && seq.is_none_or(|seq| seq == edit.last_seq)
                    });
                    let finished = self.queue_edit_receipt.as_ref().is_some_and(|receipt| {
                        receipt.id == id && seq.is_none_or(|seq| seq == receipt.seq)
                    });
                    if current {
                        match status {
                            Some(status @ ("failed" | "unavailable" | "invalid")) => {
                                self.show_queue_edit_warning(status);
                            }
                            Some("updated" | "unchanged") => self.clear_queue_edit_warnings(),
                            // `taken` / `gone` is the normal consumption the
                            // user already saw. Clear any stale real-error
                            // warning from this edit and stay quiet.
                            Some("taken" | "gone") => self.clear_queue_edit_warnings(),
                            _ => {}
                        }
                    } else if finished {
                        // The edit already ended and the composer is restored.
                        // A consumed row stays silent; a real write error is
                        // reported instead of a false success.
                        self.queue_edit_receipt = None;
                        match status {
                            Some("failed" | "unavailable" | "invalid") => {
                                self.show_queue_edit_final_failure();
                            }
                            Some("updated" | "unchanged") => self.clear_queue_edit_warnings(),
                            _ => {}
                        }
                    }
                }
                self.dirty = true;
                true
            }
            None if ev.kind == kind::QUEUE_VIEW_LOAD => {
                // the host resolved the full text for a
                // large queued message on demand. Only open it if the same row
                // is still in the current snapshot; a vanished row never opens
                // a stale viewer.
                let parsed = match (ev.payload.get("id"), ev.payload.get("text")) {
                    (Some(id), Some(text)) => match (id.as_str(), text.as_str()) {
                        (Some(id), Some(text)) if !text.is_empty() => {
                            Some((id.to_string(), text.to_string()))
                        }
                        _ => None,
                    },
                    _ => None,
                };
                if let Some((id, text)) = parsed
                    && self
                        .submission_queue
                        .items()
                        .iter()
                        .any(|item| item.id == id)
                {
                    self.presentation
                        .open_text_viewer(tr(k::QUEUE_VIEW_TITLE), text);
                }
                self.dirty = true;
                true
            }
            None if ev.kind == kind::DIFF_PICKER => {
                self.resolve_pending_to_composer();
                let actions = crate::diff_picker::DiffPickerSheet::apply(
                    &mut self.diff_picker,
                    self.closed_diff_revision,
                    &ev.payload,
                );
                self.fullscreen_mut().change_actions.extend(actions);
                self.dirty = true;
                true
            }
            None if ev.kind == kind::DIFF_PREVIEW => {
                if let Some(picker) = self.diff_picker.as_mut() {
                    self.dirty |= picker.apply_preview(&ev.payload);
                }
                true
            }
            None if ev.kind == kind::FILE_REFERENCE_RESULTS => {
                self.file_references.apply_payload(&ev.payload);
                self.dirty = true;
                true
            }
            None if ev.kind == kind::COPY_REQUEST => {
                // 无参 = 最近 Assistant：`/copy <N>`
                // 携带 `{ scope: 'turn', turn: N }` → 复制第 N 回合全文。
                let request = if ev.payload.get("scope").and_then(|v| v.as_str()) == Some("turn") {
                    ev.payload
                        .get("turn")
                        .and_then(|v| v.as_u64())
                        .map(CopyRequest::Turn)
                } else {
                    Some(CopyRequest::LatestAssistant)
                };
                self.copy_request = request;
                self.dirty = true;
                true
            }
            None if ev.kind == kind::COPY_RESULT && ev.payload.get("view").is_none() => {
                let field = |name: &str| ev.payload.get(name).and_then(Value::as_str);
                let status = field("status").or_else(|| field("destination"));
                let ok = ev.payload.get("ok").and_then(Value::as_bool) == Some(true);
                let (text, outcome) = match (ok, status) {
                    (true, Some("sent")) => (tr(k::COPY_SENT).to_string(), HintOutcome::Neutral),
                    (true, Some("file")) => (
                        tw!(k::COPY_TO_FILE, "path" => field("path").unwrap_or_else(|| tr(k::COMMON_TMP_FILE))),
                        HintOutcome::Warning,
                    ),
                    (true, Some("clipboard") | None) => (
                        match field("scope") {
                            Some(scope) => tw!(k::COPY_COPIED_WITH, "scope" => scope),
                            None => tr(k::COPY_COPIED).to_string(),
                        },
                        HintOutcome::Success,
                    ),
                    _ => (
                        tw!(k::COPY_FAILED, "reason" => field("reason").unwrap_or_else(|| tr(k::COMMON_UNKNOWN_ERROR))),
                        HintOutcome::Error,
                    ),
                };
                let hint = CommandHint::new(text, outcome);
                if let Some(source) = ev
                    .session_id
                    .as_deref()
                    .filter(|source| self.session_id.as_deref() != Some(*source))
                {
                    self.show_foreign_result(hint, source, true);
                    return true;
                }
                match ev.payload.get("requestId") {
                    None => self.show_copy_result(hint),
                    Some(source) => self.show_reader_copy_result(
                        hint,
                        source.as_str().and_then(|id| id.parse().ok()),
                    ),
                }
                true
            }
            None if ev.kind == kind::MODEL_DETAIL => {
                // DSH 的 exact-route 图片能力声明（composer gate 数据源）。
                // 缺失/未知值 → 不更新（fail-closed 由 'unknown' 初值保证）。
                if let Some(revision) = ev.payload["revision"]
                    .as_u64()
                    .and_then(|r| u32::try_from(r).ok())
                {
                    if revision < self.model_catalog_revision {
                        return true;
                    }
                    self.model_catalog_revision = revision;
                }
                if let Some(v) = ev.payload.get("capability").and_then(|x| x.as_str()) {
                    self.model_capability = v.to_string();
                }
                true
            }
            _ => false,
        }
    }
}
