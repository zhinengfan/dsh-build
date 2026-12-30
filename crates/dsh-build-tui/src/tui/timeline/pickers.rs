//! Picker state, modal visibility, and display setting previews.

use super::*;

use crate::login_picker::LoginModal;
use serde_json::Value;

impl TimelineModel {

    /// `/model` picker 是否打开（打开时键盘优先路由到它）。
    pub fn is_model_picker_open(&self) -> bool {
        self.model_picker.is_some()
    }

    /// 可变引用（按键路由用）。
    pub fn model_picker_mut(&mut self) -> Option<&mut ModelPicker> {
        self.model_picker.as_mut()
    }

    /// 只读引用（渲染/状态查询用）。
    pub fn model_picker(&self) -> Option<&ModelPicker> {
        self.model_picker.as_ref()
    }

    /// `/permission` picker 是否打开（打开时键盘优先路由到它）。
    pub fn is_permission_picker_open(&self) -> bool {
        self.permission_picker.is_some()
    }

    /// 可变引用（按键路由用）。
    pub fn permission_picker_mut(&mut self) -> Option<&mut PermissionPicker> {
        self.permission_picker.as_mut()
    }

    /// 只读引用（渲染/状态查询用）。
    pub fn permission_picker(&self) -> Option<&PermissionPicker> {
        self.permission_picker.as_ref()
    }

    /// model picker 的鼠标命中几何（渲染层每帧重建；关闭即清除）。
    pub fn model_picker_hit(&self) -> Option<&crate::model_picker::ModelPickerHit> {
        self.model_picker_hit.as_ref()
    }

    /// Esc or an acknowledged selection closes the catalog and any deferred apply.
    pub fn close_model_picker(&mut self) {
        self.sheet.action_row = None;
        self.pending_model_apply = None;
        self.model_picker = None;
        self.model_picker_hit = None;
        self.command_hint = None;
        self.resolve_pending_to_composer();
        self.dirty = true;
    }

    /// 关闭 permission picker（Esc 或 emit `command-submit` 后调用）。
    pub fn close_permission_picker(&mut self) {
        self.permission_picker = None;
        self.command_hint = None;
        self.resolve_pending_to_composer();
        self.dirty = true;
    }

    /// Shift+Tab 权限循环是否可用 —— 环数据面已
    /// 到达，且没有任何更高环拥有键盘（模态 picker/速查、阻塞卡、transcript、
    /// Todo/Tasks 焦点、queue、slash/shell/@ 菜单、Viewer）。与
    /// `timeline_reflow_open` 同源但**不限焦点**：Composer 与 Timeline 焦点
    /// 都可循环（Grok Shift+Tab 全程可用同语义）。parked 阻塞卡除外——它的
    /// Tab|BackTab 保留臂在键序里更早，优先返回卡片。
    pub fn permission_cycle_ready(&self) -> bool {
        self.permission_ring.is_some()
            && !self.config_picker_open()
            && !self.rewind_picker_open()
            && !self.resume_picker_open()
            && !self.settings_picker_open()
            && self.preset_picker.is_none()
            && !self.jump_picker_open()
            && !self.is_model_picker_open()
            && self.sheet.auxiliary.is_none()
            && !self.is_permission_picker_open()
            && !self.shortcuts_open()
            && self.approvals.is_empty()
            && self.questions.is_empty()
            && !self.transcript_open()
            && !self.todo_focused()
            && !self.queue_has_keyboard()
            && !self.blocking_parked()
            && self.menu.is_none()
            && self.shell_menu.is_none()
            && !self.file_reference_open()
            && self.fullscreen().viewer().is_none()
    }

    /// 执行一次 Shift+Tab 循环步进。返回
    /// `Some(action)` = 普通预设步进（调用方 emit 官方命令）；危险预设步进
    /// 在本方法内打开既有浮层（双 Enter 确认面）并返回 None。
    pub fn permission_cycle_step(&mut self) -> Option<TuiAction> {
        let Some(ring) = self.permission_ring.as_mut() else {
            return None;
        };
        match ring.step() {
            Some(PermissionCycleStep::Apply { value, name }) => {
                let label = crate::permission_picker::preset_zh_label(&value, &name);
                self.command_hint = Some(CommandHint::new(
                    tw!(k::PERM_SWITCHED, "label" => label, "value" => value),
                    HintOutcome::Success,
                ));
                Some(TuiAction::command_submit(format!("/permission {value}")))
            }
            Some(PermissionCycleStep::DangerConfirm { index }) => {
                // 危险预设不盲扫：打开既有 /permission 浮层（枚举/危险确认
                // 面），光标落在该行，复用双 Enter 确认（Esc 取消不 emit）。
                // 携带环的 catalog 代际 —— 确认门的过期判定对环打开的
                // 确认面同样成立。
                let (options, current, revision) = {
                    let ring = self.permission_ring.as_ref().expect("ring checked above");
                    (
                        ring.options.clone(),
                        ring.current_value.clone(),
                        ring.revision,
                    )
                };
                let picker =
                    PermissionPicker::open_danger_confirm(options, current, index, revision);
                self.permission_picker = Some(picker);
                self.command_hint = Some(CommandHint::new(
                    tr(k::PERM_DANGER_LOCATED),
                    HintOutcome::Warning,
                ));
                None
            }
            None => None,
        }
    }

    /// 危险确认是否已过期 —— 确认面的 catalog 代际落后于权限
    /// 环（catalog 热变化后 TS 重推的环更新），或环知道的当前 selection 与
    /// 确认面呈现的不一致。环缺失（服务缺席）时无从重验：按现有面放行
    /// （官方命令仍是唯一权威与审计面）。
    pub fn permission_confirm_stale(&self) -> bool {
        match (
            self.permission_picker.as_ref(),
            self.permission_ring.as_ref(),
        ) {
            (Some(picker), Some(ring)) => {
                ring.revision > picker.revision || ring.current_value != picker.current_value
            }
            _ => false,
        }
    }

    /// 确认失效处理 —— 按环数据（TS 在
    /// catalog-changed 时重推的最新目录）就地刷新确认面：**完整载荷**
    /// （options/current/revision/defaultPreset ——漏更 revision 会让
    /// 二次尝试永久过期）、解除武装、留在列表（不 emit），并给可见的失效
    /// 提示。
    pub fn expire_permission_confirm(&mut self) {
        let (options, current, revision, default_value) = match self.permission_ring.as_ref() {
            Some(ring) => (
                ring.options.clone(),
                ring.current_value.clone(),
                ring.revision,
                ring.default_value.clone(),
            ),
            None => return,
        };
        if let Some(picker) = self.permission_picker.as_mut() {
            picker.refresh_from(options, current, revision, default_value);
        }
        self.command_hint = Some(CommandHint::new(
            tr(k::PERM_CONFIRM_STALE),
            HintOutcome::Warning,
        ));
        self.dirty = true;
    }

    /// Phase 2: 配置选择器是否打开（打开时键盘优先路由到它）。
    pub fn config_picker_open(&self) -> bool {
        self.picker.is_some()
    }


    /// rewind 选择器是否打开（打开时键盘优先路由到它；config-picker
    /// 同层）。
    pub fn rewind_picker_open(&self) -> bool {
        self.rewind_picker.is_some()
    }

    pub fn rewind_picker(&self) -> Option<&RewindPicker> {
        self.rewind_picker.as_ref()
    }

    pub fn rewind_picker_mut(&mut self) -> Option<&mut RewindPicker> {
        self.rewind_picker.as_mut()
    }

    pub fn close_rewind_picker(&mut self) {
        self.rewind_picker = None;
        self.rewind_picker_hit = None;
        self.command_hint = None;
        self.resolve_pending_to_composer();
        self.dirty = true;
    }

    /// 渲染层写入的 rewind picker 鼠标命中几何（None = 不可命中）。
    pub fn rewind_picker_hit(&self) -> Option<&crate::rewind_picker::RewindPickerHit> {
        self.rewind_picker_hit.as_ref()
    }


    /// `/resume` 选择器是否打开（阻塞弹层环同层；打开时键盘优先路由）。
    pub fn resume_picker_open(&self) -> bool {
        self.resume_picker.is_some()
    }

    pub fn resume_picker(&self) -> Option<&ResumePicker> {
        self.resume_picker.as_ref()
    }

    pub fn resume_picker_mut(&mut self) -> Option<&mut ResumePicker> {
        self.resume_picker.as_mut()
    }

    pub fn close_resume_picker(&mut self) {
        // Esc/Enter 都经由本函数结束寿命 —— 结束的 snapshotId
        // 记入墓碑（Esc 的 `resume-close` emit 在 handle_key 臂，Enter 由
        // `resume-apply` 结束且不双发 close）。之后同寿命的迟到帧被
        // RESUME_PICKER 臂整帧丢弃。
        self.retire_resume_snapshot_tombstone();
        self.resume_picker = None;
        self.resume_picker_hit = None;
        self.pending_resume_search = false;
        self.pending_picker_query = None;
        self.pending_resume_load_all = false;
        self.command_hint = None;
        self.resolve_pending_to_composer();
        self.dirty = true;
    }

    /// 把当前浮层（若有）的 snapshotId 记入寿命墓碑（取 max —— token 单
    /// 调，防御性兜住乱序调用）。`reset_session_projection` 也走这里：会话
    /// 切换结束的旧寿命同样不得被迟到帧重开。
    pub(super) fn retire_resume_snapshot_tombstone(&mut self) {
        if let Some(id) = self.resume_picker.as_ref().and_then(|p| p.snapshot_id) {
            self.resume_snapshot_tombstone = Some(
                self.resume_snapshot_tombstone
                    .map_or(id, |t: u32| t.max(id)),
            );
        }
    }

    /// 渲染层写入的 resume picker 鼠标命中几何（None = 不可命中）。
    pub fn resume_picker_hit(&self) -> Option<&ResumePickerHit> {
        self.resume_picker_hit.as_ref()
    }

    pub fn address_settings_action(&mut self, mut action: TuiAction) -> TuiAction {
        action.session_id = self.session_id.clone();
        action.generation = self
            .generation
            .and_then(|generation| generation.try_into().ok());
        self.settings_request_id += 1;
        action.request_id = Some(self.settings_request_id.to_string());
        action
    }

    pub(crate) fn handle_settings_action(
        &mut self,
        action: crate::settings_picker::SettingsAction,
    ) -> Option<TuiAction> {
        use crate::settings_picker::SettingsAction;
        match action {
            SettingsAction::Save(edit) => Some(self.save_config_edit(edit)),
            SettingsAction::Open(action) if action.r#type == "agent-preset-open" => {
                let action = self.address_settings_action(action);
                if let Some(picker) = &mut self.settings_picker {
                    picker.preset_open_request.clone_from(&action.request_id);
                }
                Some(action)
            }
            SettingsAction::Open(action) => Some(action),
        }
    }

    pub fn take_pending_timeline_action(&mut self) -> Option<TuiAction> {
        if !std::mem::take(&mut self.pending_timeline_toggle) {
            return None;
        }
        let action = self.address_settings_action(TuiAction::timeline_toggle(self.show_timeline));
        self.timeline_request_id = action.request_id.clone();
        Some(action)
    }

    /// 载荷重推排定的「用新 revision 重发搜索」动作（帧循环消费 ——
    /// `apply()` 只改模型、没有 action 出口，所以这里落一个一次性待办）。
    /// 面板已关闭 / 未排定 → None。
    pub fn take_pending_resume_search(&mut self) -> Option<TuiAction> {
        if self.pending_resume_search {
            self.pending_resume_search = false;
            return self
                .resume_picker
                .as_ref()
                .map(ResumePicker::search_request);
        }
        if self.resume_picker_hit.is_none()
            || self.sheet_to_render() != Some(crate::tui::modal_sheet::ModalLayer::Resume)
            || self.sheet.help.is_some()
            || self.selection_modal_hidden()
            || self.side_chat.is_open()
            || self.shortcuts_open()
        {
            return None;
        }
        let action = self.resume_picker.as_mut()?.index_recheck(Instant::now())?;
        self.dirty = true;
        Some(action)
    }

    /// On-demand `/resume` full-corpus load parked by a control-open that
    /// already sits on `全部` (frame loop consumes it — same one-shot pattern
    /// as `take_pending_resume_search`). Panel closed / not parked → None. The
    /// request is validated against the CURRENT picker: a flag parked for a
    /// previous life (or one whose picker has since moved back to a filtered
    /// location) can never force a full-corpus load on a newer open life.
    pub fn take_pending_resume_load_all(&mut self) -> Option<TuiAction> {
        if !self.pending_resume_load_all {
            return None;
        }
        self.pending_resume_load_all = false;
        self.resume_picker
            .as_mut()
            .and_then(ResumePicker::maybe_request_remaining)
    }


    /// `/login` 登录模态是否打开（阻塞弹层环同层；打开时键盘优先路由）。
    pub fn login_open(&self) -> bool {
        self.login.is_some()
    }

    pub fn login(&self) -> Option<&LoginModal> {
        self.login.as_ref()
    }

    pub fn login_mut(&mut self) -> Option<&mut LoginModal> {
        self.login.as_mut()
    }

    /// 登录浮层的鼠标命中几何（渲染层每帧重建；关闭即清除）。
    pub fn login_picker_hit(&self) -> Option<&crate::login_picker::LoginPickerHit> {
        self.login_picker_hit.as_ref()
    }

    /// 登录模态是否正处在**掩码输入**相位：键盘调试等输入面
    /// 之外的出口据此屏蔽字符，别让 secret 逐字符落 stderr。
    pub fn login_masks_input(&self) -> bool {
        self.login.as_ref().is_some_and(|modal| modal.masks_input())
    }

    /// 关闭登录模态（listing Esc / settled 帧 / session 重绑清场）。
    pub fn close_login(&mut self) {
        self.command_hint = None;
        self.login = None;
        self.login_picker_hit = None;
        self.resolve_pending_to_composer();
        self.dirty = true;
    }


    /// `/settings` 浮层是否打开（同层；打开时键盘优先路由到它）。
    pub(crate) fn close_preset_picker(&mut self) {
        self.command_hint = None;
        self.preset_picker = None;
        self.preset_picker_hit.clear();
        self.close_sheet_help();
        self.sheet.panel = Rect::default();
        self.sheet.tabs.clear();
        self.sheet.more = Rect::default();
    }

    pub(crate) fn open_preset_action(&self) -> Option<TuiAction> {
        let mut action = TuiAction::cancel();
        action.r#type = "agent-preset-open".into();
        action.session_id = Some(self.session_id()?.to_owned());
        action.generation = Some(self.generation?.try_into().ok()?);
        Some(action)
    }

    pub fn settings_picker_open(&self) -> bool {
        self.settings_picker.is_some()
    }

    pub fn settings_picker(&self) -> Option<&SettingsPicker> {
        self.settings_picker.as_ref()
    }

    pub fn settings_picker_mut(&mut self) -> Option<&mut SettingsPicker> {
        self.settings_picker.as_mut()
    }

    /// 渲染层写入的 settings picker 鼠标命中几何（None = 不可命中）。
    pub fn settings_picker_hit(&self) -> Option<&SettingsPickerHit> {
        self.settings_picker_hit.as_ref()
    }

    pub(crate) fn request_settings_close(&mut self) {
        if let Some(picker) = self.settings_picker.as_mut() {
            picker.request_close();
            if picker.closed {
                self.close_settings_picker();
            }
        }
        self.dirty = true;
    }

    pub fn close_settings_picker(&mut self) {
        if let Some(picker) = self.settings_picker.take() {
            self.settings_page = picker.page;
        }
        if self
            .preset_picker
            .as_ref()
            .is_some_and(|picker| picker.settings_request.is_some())
        {
            self.close_preset_picker();
        }
        self.close_sheet_help();
        self.settings_picker_hit = None;
        self.command_hint = None;
        self.resolve_pending_to_composer();
        self.dirty = true;
    }


    /// `/jump` 跳转浮层是否打开（阻塞弹层环同层；打开时键盘优先路由）。
    pub fn jump_picker_open(&self) -> bool {
        self.jump_picker.is_some()
    }

    pub fn jump_picker(&self) -> Option<&JumpPicker> {
        self.jump_picker.as_ref()
    }

    pub fn jump_picker_mut(&mut self) -> Option<&mut JumpPicker> {
        self.jump_picker.as_mut()
    }

    pub fn close_jump_picker(&mut self) {
        self.jump_picker = None;
        self.command_hint = None;
        self.resolve_pending_to_composer();
        self.dirty = true;
    }

    /// restore the reader state captured when the picker opened. Used by
    /// Esc and failed-jump paths; never rewrites messages or follow history.
    pub fn restore_jump_view(&mut self) {
        if let Some((selected, anchor, follow, scroll_top)) = self.jump_restore.take() {
            self.presentation
                .restore_view(selected, anchor, follow, scroll_top);
            self.dirty = true;
        }
    }

    /// 任一不透明模态浮层（速查面板 / 配置选择器 /
    /// Viewer）是否在屏。浮层盖住 composer 输入行时硬件光标必须熄灭，否则
    /// 终端光标会透过浮层底色闪现——fullscreen 与 minimal 两条渲染路径都用
    /// 它守卫 `set_cursor_position`。
    pub fn selection_modal_open(&self) -> bool {
        self.sheet_to_render().is_some()
    }

    pub fn config_picker(&self) -> Option<&ConfigPicker> {
        self.picker.as_ref()
    }

    pub fn config_picker_mut(&mut self) -> Option<&mut ConfigPicker> {
        self.picker.as_mut()
    }

    pub(crate) fn save_config_edit(&mut self, edit: crate::instant_save::ConfigEdit) -> TuiAction {
        let action = self.config_saves.submit(self.settings_request_id + 1, edit);
        self.sync_pending_config();
        self.address_settings_action(action)
    }

    pub(super) fn settle_config_edit(&mut self, receipt: &Value) {
        if receipt["sessionId"].as_str() != self.session_id.as_deref()
            || receipt["generation"].as_u64() != self.generation
        {
            return;
        }
        if self.config_saves.settle(receipt) {
            if let Some(mut hint) = CommandHint::from_payload(receipt) {
                if hint.outcome == HintOutcome::Neutral {
                    hint.outcome = HintOutcome::Warning;
                }
                if hint.outcome != HintOutcome::Success {
                    self.show_result(hint);
                }
            }
            self.sync_pending_config();
        }
    }

    pub(super) fn sync_pending_config(&mut self) {
        if let Some(picker) = &mut self.settings_picker {
            picker.pending = self
                .config_saves
                .pending(crate::instant_save::ConfigSurface::Settings);
        }
        if let Some(picker) = &mut self.picker {
            picker.pending = self.config_saves.pending(picker.surface());
        }
        self.sync_picker_preview();
        self.dirty = true;
    }

    pub fn close_config_picker(&mut self) {
        self.command_hint = None;
        self.picker = None;
        self.sheet.runtime.surface = crate::tui::ui_runtime::UiSurface::Workspace;
        self.restore_picker_preview();
        self.resolve_pending_to_composer();
        self.dirty = true;
    }

    /// picker 导航即预览（grok `/theme` 模式）：picker 打开期间，把工作状态
    /// 投影为呈现层预览——Display 以工作预设（custom = 勾选工作副本）对应
    /// items 驱动 fullscreen presentation（仅 Fullscreen；minimal 渲染不消费
    /// `display_items`，grok 同题在 minimal 亦拒绝该命令），Status 以勾选工作
    /// 副本驱动 `status_segments`（两模式都可见）。纯呈现投影：不改 Session
    /// Log、不写 scope、不发 apply。每次 picker 按键后调用。
    pub(crate) fn sync_picker_preview(&mut self) {
        let Some(picker) = &self.picker else {
            return;
        };
        match picker.kind {
            PickerKind::Display => {
                let preview = (self.screen_mode == ScreenMode::Fullscreen)
                    .then(|| picker.preview_display_items())
                    .flatten();
                let preview_preset = (self.screen_mode == ScreenMode::Fullscreen)
                    .then(|| picker.preview_display_preset())
                    .flatten();
                self.presentation.set_display_preset(
                    preview_preset.as_deref().or(self.display_preset.as_deref()),
                );
                self.presentation
                    .set_display_items(preview.as_ref().unwrap_or(&self.display_items));
            }
            PickerKind::Status => {
                self.preview_status_items = picker.preview_status_items();
            }
        }
    }

    fn restore_picker_preview(&mut self) {
        self.presentation
            .set_display_preset(self.display_preset.as_deref());
        self.presentation.set_display_items(&self.display_items);
        self.preview_status_items = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dto::{PresentationEvent, kind};
    use serde_json::json;

    fn control(payload: serde_json::Value) -> PresentationEvent {
        PresentationEvent::new(u32::MAX, kind::RESUME_PICKER, payload).with_control(true)
    }

    #[test]
    fn held_enter_cannot_submit_the_composer_after_resume_close_or_apply() {
        use crate::tui::handle_resume_picker_key;
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        for (id, expected) in [("current", "resume-close"), ("other", "resume-apply")] {
            let mut model = TimelineModel::new();
            model.apply(&control(json!({
                "sessions": [{"sessionId": id}], "currentSessionId": "current", "revision": 1
            })));
            let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
            let action = handle_resume_picker_key(&enter, &mut model).pop().unwrap();
            assert_eq!(action.r#type, expected);
            assert!(model.resume_picker().is_none());
            assert!(model.sheet.runtime.transition_tail(&enter));
            assert!(model.sheet.runtime.enter_quiet_hint());
        }
    }

    #[test]
    fn a_held_enter_on_load_more_cannot_activate_a_session_when_the_button_disappears() {
        use crate::tui::handle_resume_picker_key;
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let mut model = TimelineModel::new();
        model.apply(&control(
            json!({"sessions":[{"sessionId":"a"}], "revision":1}),
        ));
        let picker = model.resume_picker_mut().unwrap();
        let scope = picker.handle_paste("a").unwrap().search_scope.unwrap();
        let frame = |revision, more| {
            json!({
                "query":"a", "revision":1, "queryRevision":scope.query_revision,
                "scopeRevision":scope.scope_revision, "sourceFrameRevision":scope.source_frame_revision,
                "resultFrameRevision":revision, "complete":true, "hasMore":more, "items":[{"sessionId":"a"}]
            })
        };
        assert!(picker.apply_search_results(&frame(1, true)));
        let down = KeyEvent::new(KeyCode::Down, KeyModifiers::NONE);
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        handle_resume_picker_key(&down, &mut model);
        let action = handle_resume_picker_key(&enter, &mut model).pop().unwrap();
        assert_eq!(
            action.search_scope.unwrap().follow_up.as_deref(),
            Some("more")
        );
        assert!(
            model
                .resume_picker_mut()
                .unwrap()
                .apply_search_results(&frame(2, false))
        );
        assert!(model.sheet.runtime.transition_tail(&enter));
        assert!(!model.sheet.runtime.transition_tail(&down));
        assert!(!model.sheet.runtime.transition_tail(&enter));
    }

    #[test]
    fn parked_load_all_fires_once_for_the_picker_that_parked_it() {
        let mut model = TimelineModel::new();
        // 控制打开落在全部且剩余行仍在加载：一次性请求停靠在帧循环出口。
        model.apply(&control(json!({
            "sessions": [{"sessionId":"a"}],
            "projectScopeAvailable": false, "worktreeScopeAvailable": false,
            "remainingState": "loading", "snapshotId": 1, "revision": 1,
        })));
        assert!(model.resume_picker_open());
        let action = model
            .take_pending_resume_load_all()
            .expect("停靠的请求照常发出");
        assert_eq!(action.r#type, "resume-load-all");
        assert_eq!(action.snapshot_id, Some(1));
        assert!(
            model.take_pending_resume_load_all().is_none(),
            "一次性请求已消费"
        );
    }

    #[test]
    fn a_stale_flag_cannot_force_load_all_on_a_newer_life_sitting_on_the_project_tab() {
        let mut model = TimelineModel::new();
        // 新寿命落在当前项目：本身不会停靠请求。
        model.apply(&control(json!({
            "sessions": [{"sessionId":"a","inCurrentProject":true}],
            "projectScopeAvailable": true, "worktreeScopeAvailable": true,
            "remainingState": "loading", "snapshotId": 2, "revision": 2,
        })));
        assert!(model.resume_picker_open());
        // 为旧寿命停靠的标记……
        model.pending_resume_load_all = true;
        // ……不能强加给坐在当前项目上的新寿命。
        assert!(model.take_pending_resume_load_all().is_none());
        assert!(!model.pending_resume_load_all, "拒绝也消费停靠标记");
    }
}
