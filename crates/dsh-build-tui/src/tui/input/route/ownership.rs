//! 键盘所有权的高优先环：退出、Viewer 搜索、设置顶部键、不可见闸门、
//! 选择模态、速查、阻塞卡与设置打开 chord。顺序由 `super::dispatch_chat_key` 持有。

use super::*;

/// 全局退出和弦（`Ctrl+Q ×2`）。
/// 阶段 1 产品铁律：任何浮层/弹窗/阻塞卡打开时禁止直接退出 TUI，须先 Esc 关闭浮层。
pub(super) fn handle_global_quit(
    key: &KeyEvent,
    shared: &SharedState,
    model: &mut TimelineModel,
) -> KeyDisposition {
    if !is_quit_key(key) {
        return KeyDisposition::Pass;
    }
    if model.quit_blocked() {
        model.quit_confirm_armed = None;
        return KeyDisposition::Consumed;
    }
    if key.kind == KeyEventKind::Press {
        if model.quit_arm_fresh() {
            model.quit_confirm_armed = None;
            shared.sink.lock().unwrap().push(TuiAction::quit());
        } else {
            model.quit_confirm_armed = Some(Instant::now());
        }
        model.dirty = true;
    }
    KeyDisposition::Consumed
}

/// Reader 搜索输入条拥有查询编辑，直到确认或取消。
pub(super) fn handle_viewer_search_owner(
    key: &KeyEvent,
    shared: &SharedState,
    model: &mut TimelineModel,
) -> KeyDisposition {
    if model.card_keyboard() || !model.presentation().viewer_search_input_open() {
        return KeyDisposition::Pass;
    }
    if key.code == KeyCode::Char('v') && key.modifiers == KeyModifiers::CONTROL {
        if key.kind == KeyEventKind::Press {
            shared.start_paste_probe(model, PasteProbeTarget::ViewerSearch);
        }
        return KeyDisposition::Consumed;
    }
    let applied = model.presentation_mut().handle_reader_key(key);
    if !model.presentation().viewer_search_input_open() {
        let mut probe = shared.paste_probe_rx.lock().unwrap();
        if probe
            .as_ref()
            .is_some_and(|pending| matches!(pending.target, PasteProbeTarget::ViewerSearch))
        {
            *probe = None;
        }
    }
    if applied {
        KeyDisposition::Applied
    } else {
        KeyDisposition::Consumed
    }
}

/// 设置的关闭键仍能处理尺寸不足、面板不可见的情况。
pub(super) fn handle_settings_modal_keys(
    key: &KeyEvent,
    shared: &SharedState,
    model: &mut TimelineModel,
) -> KeyDisposition {
    match *key {
        // `/settings` 搜索行接受 Ctrl+V 剪贴板文本（与 bracketed paste
        // 同一安全单行粘贴）。探针在后台线程读取，结果经 `apply_paste_probe`
        // 落进查询行；图片/空/失败在浮层里零消费，绝不落 composer，也不会
        // 进入 login 的 secret 通道（该模态仍吞掉 Ctrl+V）。
        KeyEvent {
            code: KeyCode::Char('v'),
            modifiers: KeyModifiers::CONTROL,
            kind: KeyEventKind::Press,
            ..
        } if model.sheet_to_render() == Some(crate::tui::modal_sheet::ModalLayer::Settings)
            && !model.selection_modal_hidden()
            && !model.scoped_help_open() =>
        {
            shared.start_paste_probe(model, PasteProbeTarget::ComposerOrPicker);
            model.dirty = true;
        }
        // The close chord works from any settings page, including the preset child.
        _ if model.settings_picker_open() && crate::settings_picker::is_close_key(key) => {
            if model
                .preset_picker
                .as_ref()
                .is_some_and(|picker| picker.settings_request.is_some())
            {
                model.close_preset_picker();
            }
            model.close_sheet_help();
            handle_settings_picker_key(key, model);
            model.dirty = true;
        }
        _ => return KeyDisposition::Pass,
    }
    KeyDisposition::Consumed
}

/// 不可见表面闸门：极小窗画不出的选择模态/阻塞卡不接收会改变状态的键。
/// 这里返回“消费但零动作”——绝不能把键漏给 Composer 或下层表面；Esc
/// 仍放行给各自既有的阶梯，Ctrl+C 仍是回合级逃生舱。
pub(super) fn handle_invisible_surface_gates(
    key: &KeyEvent,
    model: &mut TimelineModel,
) -> KeyDisposition {
    match *key {
        // an invisible selection surface cannot own mutating keys.
        // Esc retains each picker's existing ladder; settings' close chord
        // remains above this gate. Global quit is handled above both.
        _ if model.selection_modal_hidden()
            && model.keyboard_sheet().is_some()
            && key.code != KeyCode::Esc =>
        {
            model.dirty = true;
        }
        // （阻塞卡同一条可见性策略）：极小窗下 frame 画不出审批/提问卡，
        // 此时 Enter/数字/空格等会在不可见面上作答 —— 与选择模态同一条
        // <24×7 门槛暂停这些键（Esc 走卡的 park 阶梯、Ctrl+C 是回合级逃生舱，
        // 两者都不产生 question-answer/approve）。窗口放大后自动恢复。
        _ if model.card_hidden() && key.code != KeyCode::Esc && !is_ctrl_c(&key) => {
            model.dirty = true;
        }
        _ => return KeyDisposition::Pass,
    }
    KeyDisposition::Consumed
}

/// Apply the active sheet's operation. Session switches capture the draft
/// before emitting their host action.
pub(super) fn handle_sheet_key(
    sheet: crate::tui::modal_sheet::ModalLayer,
    key: &KeyEvent,
    shared: &SharedState,
    textarea: &mut TextArea,
    model: &mut TimelineModel,
) -> KeyDisposition {
    use crate::tui::modal_sheet::ModalLayer::*;
    let actions = match sheet {
        Diagnostics => model.diagnostic_key(key),
        Config => handle_config_picker_key(key, model),
        Rewind => handle_rewind_picker_key(key, model),
        Resume => {
            let actions = handle_resume_picker_key(key, model);
            emit_resume_actions(actions, model, textarea, shared);
            Vec::new()
        }
        Usage
            if key.code == KeyCode::Char('r')
                && key.modifiers.is_empty()
                && crate::usage_view::has_balance(model.status_snapshot()) =>
        {
            vec![TuiAction::account_balance_refresh()]
        }
        Usage => {
            handle_usage_key(key, model);
            Vec::new()
        }
        Jump => {
            handle_jump_picker_key(key, model);
            Vec::new()
        }
        Diff => model.diff_key(key),
        Preset => handle_preset_picker_key(key, model).into_iter().collect(),
        Settings => handle_settings_picker_key(key, model),
        Model => handle_model_picker_key(key, model),
        Auxiliary => model.auxiliary_key(key),
        Workspace => {
            model.handle_workspace_key(key);
            Vec::new()
        }
        DeleteSession => {
            model.handle_delete_key(key);
            Vec::new()
        }
        Permission => handle_permission_picker_key(key, model),
        Login => handle_login_key(key, model),
        Todo | Team => return KeyDisposition::Pass,
    };
    model.dirty = true;
    if !actions.is_empty() {
        let mut sink = shared.sink.lock().unwrap();
        for action in actions {
            sink.push(action);
        }
    }
    KeyDisposition::Consumed
}

/// Ctrl+. 打开速查。浮层打开后负责翻页、滚动和关闭。
pub(super) fn handle_shortcuts_overlay(
    key: &KeyEvent,
    model: &mut TimelineModel,
) -> KeyDisposition {
    match *key {
        _ if model.shortcuts_open() => {
            let action = DocDialogController::handle_key(key, false);
            match action {
                _ if TimelineModel::result_detail_key(key) => {
                    model.open_result_reader(ResultHelpSource::Shortcuts);
                }
                DocDialogAction::Back if model.shortcuts_mut().show_other => {
                    model.shortcuts_mut().toggle_other();
                }
                DocDialogAction::Back => model.close_shortcuts(),
                _ if key.code == KeyCode::Char('.') && key.modifiers == KeyModifiers::CONTROL => {
                    model.close_shortcuts();
                }
                _ if matches!(key.code, KeyCode::Tab | KeyCode::BackTab) => {
                    model.shortcuts_mut().toggle_other()
                }
                DocDialogAction::Home => model.shortcuts_mut().scroll_by(isize::MIN),
                DocDialogAction::End => model.shortcuts_mut().scroll_by(isize::MAX),
                _ => {
                    let shortcuts = model.shortcuts_mut();
                    if let Some(delta) = action.scroll_delta(shortcuts.page() as usize) {
                        shortcuts.scroll_by(delta);
                    }
                }
            }
            model.dirty = true;
        }
        KeyEvent {
            code: KeyCode::Char('.'),
            modifiers: KeyModifiers::CONTROL,
            ..
        } => {
            model.toggle_shortcuts();
            model.dirty = true;
        }
        _ => return KeyDisposition::Pass,
    }
    KeyDisposition::Consumed
}

/// 未 park 的审批/提问卡先于命令菜单、Viewer 和 Composer 消费输入。
/// Ctrl+C 暂放卡片并保留自填内容。主输入有草稿时沿用主输入的清空操作。
pub(super) fn handle_blocking_card(
    key: &KeyEvent,
    shared: &SharedState,
    textarea: &mut TextArea,
    model: &mut TimelineModel,
) -> KeyDisposition {
    match *key {
        _ if model.card_keyboard() => {
            if model.question_focused()
                && key.modifiers == KeyModifiers::CONTROL
                && matches!(key.code, KeyCode::Char('n' | 'p'))
            {
                if key.kind == KeyEventKind::Press {
                    model.cycle_question(key.code == KeyCode::Char('n'));
                }
                return KeyDisposition::Consumed;
            }
            if key.kind != KeyEventKind::Press && (key.code == KeyCode::Esc || is_ctrl_c(key)) {
                return KeyDisposition::Consumed;
            }
            if model.has_plan_review() {
                if let Some(action) = model.handle_plan_review_key(key) {
                    shared.sink.lock().unwrap().push(action);
                }
                model.dirty = true;
                return KeyDisposition::Consumed;
            }
            match *key {
                KeyEvent {
                    code: KeyCode::Char('v'),
                    modifiers: KeyModifiers::CONTROL,
                    kind: KeyEventKind::Press,
                    ..
                } => {
                    if let Some(question) = model.active_freeform_question() {
                        let target = Arc::new(());
                        question.paste_target = Some(Arc::clone(&target));
                        shared.start_paste_probe(model, PasteProbeTarget::FreeformQuestion(target));
                    }
                }
                KeyEvent {
                    code: KeyCode::Char('c'),
                    modifiers: KeyModifiers::CONTROL,
                    ..
                } => {
                    if key.kind == KeyEventKind::Press {
                        if model.active_freeform_question().is_some()
                            || (textarea.text().is_empty() && model.image_chips().is_empty())
                        {
                            model.park_blocking_card();
                        } else {
                            super::composer::clear_composer_draft(textarea, model);
                        }
                    }
                }
                _ => {
                    if model.question_focused() {
                        let preview = model.questions.last().is_some_and(|q| q.preview);
                        let actions = handle_question_key(key, model);
                        if !actions.is_empty()
                            || (!preview && model.questions.last().is_some_and(|q| q.preview))
                        {
                            model.sheet.runtime.guard_card_transition(key.code);
                        }
                        for action in actions {
                            shared.sink.lock().unwrap().push(action);
                        }
                    } else if let Some(action) = handle_approval_key(key, model) {
                        model.sheet.runtime.guard_card_transition(key.code);
                        shared.sink.lock().unwrap().push(action);
                    }
                }
            }
            model.dirty = true;
        }
        _ => return KeyDisposition::Pass,
    }
    KeyDisposition::Consumed
}

/// `/settings` 的打开键。它必须排在阻塞卡之后：审批/提问 pending 时危险
/// 确认不被设置面覆盖；但在任何其它表面之上，同一个 /Ctrl+, 从关闭
/// 截获臂之外落到这里即发官方 `/settings`。
pub(super) fn handle_settings_open_chord(
    key: &KeyEvent,
    shared: &SharedState,
    model: &mut TimelineModel,
) -> KeyDisposition {
    match *key {
        // `/settings` 的**打开键** ——
        // 与关闭键同一个（Ctrl+, / Cmd），「同一个键开关」由此成立：
        // 面板打开时上面的 stage-1 截获臂先关、其余任何表面（viewer/面板/
        // queue/Timeline/composer，空闲与运行中皆可）落到这里即开。阻塞卡
        // 不让位（上一臂优先）——审批/提问卡 pending 时设置面不覆盖危险
        // 确认。打开走官方 `/settings` 命令（无第二命令路径；宿主
        // registry 未注册 settings 别名时给 unknown 提示，诚实降级）。
        _ if crate::settings_picker::is_close_key(key) => {
            shared
                .sink
                .lock()
                .unwrap()
                .push(TuiAction::command_submit("/settings"));
            model.dirty = true;
        }
        _ => return KeyDisposition::Pass,
    }
    KeyDisposition::Consumed
}
