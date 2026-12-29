//! 从 `tui.rs` 移出的子模块（作为 `tui` 的子模块，可直接访问父模块私有项）。

use super::sheet_controller::{
    DocDialogAction, DocDialogController, ListSheetAction, ListSheetController,
};
use super::*;

mod activity;
mod route;

pub(crate) use activity::watch_feedback;
pub(crate) use route::{KeyDisposition, dispatch_chat_key};

/// The Viewer `y`/`Y` copy gesture. Both the Fullscreen Focus copy arm and
/// the detached-text owner call this one helper, so the two routes cannot
/// diverge in scope, width or action shape.
pub(super) fn viewer_copy_action(model: &mut TimelineModel, whole: bool) -> Option<TuiAction> {
    let mut action = if whole {
        model.copy_viewer_whole_block()
    } else {
        model.copy_viewer_selected_block()
    }?;
    action.request_id = model
        .presentation()
        .reader_opening()
        .map(|opening| opening.to_string());
    Some(action)
}

/// Double Ctrl+Q is the quit chord in every terminal.
pub(crate) fn is_quit_key(key: &KeyEvent) -> bool {
    is_quit_key_for(crate::terminal_env::TerminalEnv::current(), key)
}

/// 家族注入的纯形态（测试用；`is_quit_key` 读缓存环境）。
pub(crate) fn is_quit_key_for(env: crate::terminal_env::TerminalEnv, key: &KeyEvent) -> bool {
    key.modifiers == KeyModifiers::CONTROL && key.code == KeyCode::Char(env.quit_key())
}

/// Dispatch captured startup keys before the first draw.
pub(crate) fn dispatch_key(
    key: &KeyEvent,
    shared: &SharedState,
    textarea: &mut TextArea,
    mode: &mut TuiMode,
) -> bool {
    match mode {
        TuiMode::Chat(model) => {
            handle_key(key, shared, textarea, model);
            if key.kind == KeyEventKind::Release {
                return false;
            }
            model.dirty = true;
        }
        TuiMode::Picker(picker_model) => {
            if key.kind == KeyEventKind::Release {
                return false;
            }
            handle_picker_key(key, shared, picker_model);
        }
    }
    true
}

/// Dispatch captured startup paste before the first draw.
pub(crate) fn dispatch_paste(
    text: &str,
    shared: &SharedState,
    textarea: &mut TextArea,
    mode: &mut TuiMode,
) -> bool {
    if let TuiMode::Chat(model) = mode {
        if !forward_terminal_paste(text, shared, model) {
            handle_paste(text, textarea, model);
            finish_routed_paste(shared, textarea, model);
        }
        return true;
    }
    false
}

pub(crate) fn forward_terminal_paste(
    text: &str,
    shared: &SharedState,
    model: &mut TimelineModel,
) -> bool {
    if model
        .side_chat
        .paste(text, model.generation.unwrap_or(0), shared)
    {
        model.dirty = true;
        return true;
    }
    if !model.user_terminal.is_open() {
        return false;
    }
    if let Some(action) = model.user_terminal.paste(text) {
        shared.sink.lock().unwrap().push(action);
    }
    model.dirty = true;
    true
}

pub(crate) fn finish_routed_paste(
    shared: &SharedState,
    textarea: &TextArea,
    model: &mut TimelineModel,
) {
    if let Some(action) = model.take_pending_resume_search() {
        shared.sink.lock().unwrap().push(action);
    }
    if composer_owns_text_input(model)
        && let Some(action) = model.update_file_reference(textarea)
    {
        shared.sink.lock().unwrap().push(action);
    }
}

/// 启动窗口期捕获的事件按**到达顺序**回放 —— genuine typing
/// = Key Press + bracketed Paste（其余事件不回放：Resize 由首帧 `try_draw` 的
/// autoresize 采纳真实尺寸，首帧前也没有稳定的鼠标几何）。
pub fn apply_captured_events(
    events: &[Event],
    shared: &SharedState,
    mode: &mut TuiMode,
    textarea: &mut TextArea,
) -> bool {
    let mut dirty = false;
    for event in events {
        match event {
            Event::Key(key) => dirty |= dispatch_key(key, shared, textarea, mode),
            Event::Paste(text) => dirty |= dispatch_paste(text, shared, textarea, mode),
            _ => {}
        }
    }
    dirty
}

/// pending-question key handling. Returns the actions to emit.
pub fn handle_question_key(key: &KeyEvent, model: &mut TimelineModel) -> Vec<TuiAction> {
    let mut actions = Vec::new();
    if model.blocking_parked {
        return actions;
    }
    match *key {
        // (grok Esc ladder): first clears the current item's selection,
        // with nothing left to clear it parks the keyboard back at the
        // composer (the card stays pending; Tab hands it back).
        KeyEvent {
            code: KeyCode::Esc,
            modifiers,
            ..
        } if modifiers.is_empty() => {
            model.park_blocking_card();
        }
        KeyEvent {
            code: code @ (KeyCode::Left | KeyCode::Right),
            modifiers,
            ..
        } if modifiers.is_empty() => {
            if let Some(question) = model.questions.last_mut() {
                let forward = code == KeyCode::Right;
                if question.cursor_on_custom() {
                    question.edit_freeform(|editor| {
                        if forward {
                            editor.move_right();
                        } else {
                            editor.move_left();
                        }
                    });
                } else {
                    question.nav_question(forward);
                }
            }
        }
        // Choice questions retain the Grok option walk (including custom row).
        // Option-less free text uses Tab/BackTab to switch between questions.
        KeyEvent {
            code, modifiers, ..
        } if matches!(
            (code, modifiers),
            (KeyCode::Tab, KeyModifiers::NONE | KeyModifiers::SHIFT) | (KeyCode::BackTab, _)
        ) =>
        {
            if let Some(question) = model.questions.last_mut() {
                let forward = code == KeyCode::Tab && modifiers.is_empty();
                if question.current_has_options() {
                    question.walk_cursor(forward);
                } else if question.items.len() > 1 {
                    question.nav_question(forward);
                }
            }
        }
        KeyEvent {
            code, modifiers, ..
        } if model
            .questions
            .last()
            .is_some_and(PendingQuestion::cursor_on_custom)
            && matches!(
                (code, modifiers),
                (
                    KeyCode::Char(_) | KeyCode::Backspace,
                    KeyModifiers::NONE | KeyModifiers::SHIFT
                ) | (
                    KeyCode::Home | KeyCode::End | KeyCode::Delete,
                    KeyModifiers::NONE
                ) | (KeyCode::Char('a' | 'e'), KeyModifiers::CONTROL)
            ) =>
        {
            if let Some(question) = model.questions.last_mut() {
                question.edit_freeform(|editor| match (code, modifiers) {
                    (KeyCode::Home, _) | (KeyCode::Char('a'), KeyModifiers::CONTROL) => {
                        editor.home()
                    }
                    (KeyCode::End, _) | (KeyCode::Char('e'), KeyModifiers::CONTROL) => editor.end(),
                    (KeyCode::Backspace, _) => {
                        editor.backspace();
                    }
                    (KeyCode::Delete, _) => {
                        editor.delete();
                    }
                    (KeyCode::Char(c), _) => {
                        editor.insert_char(c);
                    }
                    _ => {}
                });
            }
        }
        // Digits `1`..`9` (grok `option_index_for_key`) are direct answers:
        // select the numbered option and advance, submitting on the last item.
        KeyEvent {
            code: KeyCode::Char(c),
            modifiers,
            ..
        } if modifiers.is_empty() && digit_option_index(c).is_some() => {
            let Some(option_index) = digit_option_index(c) else {
                return actions;
            };
            // Answer the latest pending question (the one on screen).
            let Some(question) = model.questions.last_mut() else {
                return actions;
            };
            let item_index = question.current_index;
            let in_range = question
                .items
                .get(item_index)
                .is_some_and(|item| option_index < item.options.len());
            if !in_range {
                // No such numbered row: the digit is not an answer here.
                return actions;
            }
            // A digit that targets a row the last frame did not show must not
            // answer it: the first press only reveals the target (same
            // reveal-then-answer ladder as Enter), the next press answers it.
            if !question.option_visible(option_index) {
                question.reveal_option(option_index);
                model.dirty = true;
                return actions;
            }
            if let Some(action) = question.select_option(item_index, option_index) {
                actions.push(action);
                model.questions.retain(|q| !q.is_answered());
                model.release_frontier_if_unblocked();
            }
        }
        KeyEvent {
            code: KeyCode::Up,
            modifiers,
            ..
        } if modifiers.is_empty() => {
            if let Some(question) = model.questions.last_mut() {
                if question.scroll_max > 0 {
                    question.scroll_offset = question.scroll_offset.saturating_sub(1);
                } else {
                    question.move_cursor(-1);
                }
            }
        }
        KeyEvent {
            code: KeyCode::Down,
            modifiers,
            ..
        } if modifiers.is_empty() => {
            if let Some(question) = model.questions.last_mut() {
                if question.scroll_max > 0 {
                    question.scroll_offset = (question.scroll_offset + 1).min(question.scroll_max);
                } else {
                    question.move_cursor(1);
                }
            }
        }
        KeyEvent {
            code: KeyCode::Char(' '),
            modifiers,
            ..
        } if modifiers.is_empty() => {
            // Space toggles the cursored option for single- and multi-select
            // alike (grok `toggle_option`); it never answers. A focus the last
            // frame did not show is revealed instead of toggled blind.
            let Some(question) = model.questions.last_mut() else {
                return actions;
            };
            if !question.cursor_visible() {
                question.reveal_cursor();
                model.dirty = true;
                return actions;
            }
            question.toggle_cursor();
        }
        KeyEvent {
            code: KeyCode::Enter,
            modifiers,
            ..
        } if modifiers.is_empty() => {
            let Some(question) = model.questions.last_mut() else {
                return actions;
            };
            let item_index = question.current_index;
            // Enter selects the cursored option (grok `select_option`) and
            // advances or submits; for an option-bearing question it never
            // confirms an empty set. An unseen focus is revealed first.
            if !question.cursor_on_custom() && !question.cursor_visible() {
                question.reveal_cursor();
                model.dirty = true;
                return actions;
            }
            if let Some(action) = question.confirm(item_index) {
                actions.push(action);
                model.questions.retain(|q| !q.is_answered());
                model.release_frontier_if_unblocked();
            }
        }
        KeyEvent {
            code: KeyCode::Char('s'),
            modifiers,
            ..
        } if modifiers.is_empty()
            && model
                .questions
                .last()
                .is_some_and(|q| q.current_has_options() && !q.cursor_on_custom()) =>
        {
            let Some(question) = model.questions.last_mut() else {
                return actions;
            };
            let item_index = question.current_index;
            if let Some(action) = question.skip(item_index) {
                actions.push(action);
                model.questions.retain(|q| !q.is_answered());
                model.release_frontier_if_unblocked();
            }
        }
        _ => {}
    }
    if !actions.is_empty() || !model.questions.is_empty() {
        model.dirty = true;
    }
    actions
}

/// Ctrl+C, the turn-level escape the card keyboard and the composer share.
pub(super) fn is_ctrl_c(key: &KeyEvent) -> bool {
    key.code == KeyCode::Char('c') && key.modifiers == KeyModifiers::CONTROL
}

/// Picker-phase key handling: ↑/↓ move, Enter picks, quit-chord double-press
/// quits after two distinct presses.
pub(crate) fn handle_picker_key(
    key: &KeyEvent,
    shared: &SharedState,
    picker_model: &mut PickerModel,
) {
    // Any other key disarms the confirmation.
    if !is_quit_key(key) {
        picker_model.quit_arm = None;
    }
    let navigation = ListSheetController::handle_key(key, false);
    match navigation {
        _ if is_quit_key(key) => {
            if key.kind != KeyEventKind::Press {
                return;
            }
            if picker_model
                .quit_arm
                .is_some_and(|at| at.elapsed() <= QUIT_CONFIRM_WINDOW)
            {
                picker_model.quit_arm = None;
                shared.sink.lock().unwrap().push(TuiAction::quit());
                shared.quit_requested.store(true, Ordering::SeqCst);
            } else {
                picker_model.quit_arm = Some(Instant::now());
            }
        }
        ListSheetAction::Move(-1) if key.modifiers.is_empty() => picker_model.move_up(),
        ListSheetAction::Move(1) if key.modifiers.is_empty() => picker_model.move_down(),
        ListSheetAction::Confirm if key.modifiers.is_empty() => {
            let id = picker_model.selected_session_id();
            shared.sink.lock().unwrap().push(TuiAction::pick(id));
        }
        ListSheetAction::Backspace if key.modifiers.is_empty() => picker_model.pop_filter(),
        ListSheetAction::Back if key.modifiers.is_empty() => picker_model.clear_filter(),
        ListSheetAction::Text(ch)
            if matches!(key.modifiers, KeyModifiers::NONE | KeyModifiers::SHIFT) =>
        {
            picker_model.push_filter(ch);
        }
        _ => {}
    }
}

/// Route display and statusline edits or an explicit save.
pub fn handle_config_picker_key(key: &KeyEvent, model: &mut TimelineModel) -> Vec<TuiAction> {
    let mut actions = Vec::new();
    let confirmed = {
        let Some(picker) = model.config_picker_mut() else {
            return actions;
        };
        picker.handle_key(key)
    };
    if let Some(action) = confirmed.map(|edit| model.save_config_edit(edit)) {
        actions.push(action);
    }
    if model.config_picker().is_some_and(|picker| picker.closed) {
        model.close_config_picker();
    } else {
        model.sync_picker_preview();
    }
    actions
}

/// `/rewind` picker 打开时的按键处理（键盘优先路由到 picker；config
/// picker 同层、相邻臂）。返回要 emit 的 action（`rewind-apply` 携带该行
/// boundary + surface identity 盖章）；Esc 关闭不 emit。
pub fn handle_rewind_picker_key(key: &KeyEvent, model: &mut TimelineModel) -> Vec<TuiAction> {
    let mut actions = Vec::new();
    let confirmed = {
        let Some(picker) = model.rewind_picker_mut() else {
            return actions;
        };
        picker.handle_key(key)
    };
    if model.rewind_picker().is_some_and(|picker| picker.closed) {
        model.close_rewind_picker();
    }
    if let Some(action) = confirmed {
        // rewind 确认即武装短命本地输入闩（deadline 自愈），
        // 封住 action→host→`input_lock` 往返窗口（pply 臂同款）。
        model.arm_input_lock(None, Some(LOCAL_INPUT_LATCH_WINDOW.as_millis() as u64));
        actions.push(stamp_branch_identity(action, model));
    }
    actions
}

pub fn handle_rewind_picker_mouse(mouse: &MouseEvent, model: &mut TimelineModel) -> Vec<TuiAction> {
    use super::modal_sheet::ModalLayer::Rewind;
    use super::ui_runtime::UiIntent;

    let mut actions = Vec::new();
    let Some(intent) = model.sheet_pointer(mouse, Rewind) else {
        return actions;
    };
    let Some(picker) = model.rewind_picker_mut() else {
        return actions;
    };
    let hit_id = match intent {
        UiIntent::RewindTurn(boundary) if picker.confirm.is_none() => picker
            .turns
            .iter()
            .position(|turn| turn.boundary == boundary),
        UiIntent::RewindConfirm(boundary, index)
            if picker
                .confirm
                .as_ref()
                .is_some_and(|confirm| confirm.boundary == boundary) =>
        {
            Some(index)
        }
        _ => None,
    };
    let confirmed = picker.handle_click(hit_id);
    if model.rewind_picker().is_some_and(|picker| picker.closed) {
        model.close_rewind_picker();
    }
    if let Some(action) = confirmed {
        // 与键盘臂同路 —— rewind-apply 确认 action 盖 surface identity。
        // 同路还包含本地输入闩（键盘臂同款）。
        model.arm_input_lock(None, Some(LOCAL_INPUT_LATCH_WINDOW.as_millis() as u64));
        actions.push(stamp_branch_identity(action, model));
    }
    actions
}

/// `/resume` picker 打开时的按键处理（键盘优先路由到 picker；
/// 阻塞弹层环同层、相邻臂）。返回要 emit 的 action（`resume-apply` 携带所选
/// 会话：Esc 关闭 emit 恰一次 `resume-close`， —— 关闭臂之后浮层
/// 已被移除，寿命就此终止）。
pub fn handle_resume_picker_key(key: &KeyEvent, model: &mut TimelineModel) -> Vec<TuiAction> {
    let mut actions = Vec::new();
    let confirmed = {
        let Some(picker) = model.resume_picker_mut() else {
            return actions;
        };
        picker.handle_key(key)
    };
    finish_resume_input(model);
    if let Some(action) = confirmed {
        actions.push(action);
    }
    actions
}

/// `/login`：登录模态打开时的按键处理（键盘优先路由；阻塞弹层环同层、
/// settings/model 臂邻位）。返回要 emit 的 action（`login-select` /
/// `login-answer` / `login-cancel` / `login-close`，各键至多一个）；listing
/// Esc 与 settled 帧置 `closed` 后由这里移除浮层 —— prompting 之后放弃走
/// `login-cancel`，浮层保持打开等结算帧关层（合同 §1 不变量 4）。
pub fn handle_login_key(key: &KeyEvent, model: &mut TimelineModel) -> Vec<TuiAction> {
    let mut actions = Vec::new();
    {
        let Some(modal) = model.login_mut() else {
            return actions;
        };
        actions.extend(modal.handle_key(key));
        if actions.iter().any(|a| a.r#type == "login-select") {
            modal.note_selection();
        }
    }
    if model.login().is_some_and(|modal| modal.closed) {
        model.close_login();
    }
    actions
}

pub fn handle_login_picker_mouse(mouse: &MouseEvent, model: &mut TimelineModel) -> Vec<TuiAction> {
    use super::modal_sheet::ModalLayer::Login;
    use super::ui_runtime::UiIntent;

    let Some(intent) = model.sheet_pointer(mouse, Login) else {
        return Vec::new();
    };
    let help = model.sheet.help == Some(Login);
    match intent {
        UiIntent::Help => {
            model.toggle_sheet_help(Login);
            return Vec::new();
        }
        UiIntent::Scroll(delta) if help => {
            model.sheet.scroll_help(delta);
            return Vec::new();
        }
        UiIntent::Dismiss if !help => {
            let Some(picker) = model.login().filter(|p| p.outside_closes()) else {
                return Vec::new();
            };
            let action = TuiAction::login_close(picker.revision);
            model.close_login();
            return vec![action];
        }
        _ => {}
    }
    let Some(picker) = model.login_mut() else {
        return Vec::new();
    };
    let hit = match intent {
        UiIntent::Scroll(delta) => {
            picker.handle_wheel(delta);
            None
        }
        UiIntent::Search => Some(LoginHitRow::Search),
        UiIntent::LoginTarget(id) => picker
            .visible_rows()
            .position(|row| row.id == id)
            .map(LoginHitRow::Row),
        UiIntent::LoginOption(id, revision) if picker.revision == revision => picker
            .prompt
            .as_ref()
            .and_then(|prompt| prompt.options.iter().position(|option| option.id == id))
            .map(LoginHitRow::Option),
        _ => None,
    };
    let actions = picker.handle_click(hit);
    if actions.iter().any(|action| action.r#type == "login-select") {
        picker.note_selection();
    }
    if model.login().is_some_and(|modal| modal.closed) {
        model.close_login();
    }
    actions
}

pub fn handle_resume_picker_mouse(mouse: &MouseEvent, model: &mut TimelineModel) -> Vec<TuiAction> {
    use super::modal_sheet::ModalLayer::Resume;
    use super::ui_runtime::UiIntent;

    let Some(intent) = model.sheet_pointer(mouse, Resume) else {
        return Vec::new();
    };
    let help = model.sheet.help == Some(Resume);
    let action = match intent {
        UiIntent::Help => {
            model.toggle_sheet_help(Resume);
            None
        }
        UiIntent::Scroll(delta) if help => {
            model.sheet.scroll_help(delta);
            None
        }
        UiIntent::Dismiss if !help => model
            .resume_picker_mut()
            .and_then(|picker| picker.outside_close()),
        UiIntent::ScopeTab(index) => match model.resume_picker_mut() {
            Some(picker) => picker.select_scope(index),
            None => None,
        },
        UiIntent::Scroll(delta) => {
            if let Some(picker) = model.resume_picker_mut() {
                picker.handle_wheel(delta);
            }
            None
        }
        UiIntent::Search => model
            .resume_picker_mut()
            .and_then(|picker| picker.handle_click(Some(ResumeHitRow::Search))),
        UiIntent::ResumeRow(id) => model
            .resume_picker_mut()
            .and_then(|picker| picker.click_session(&id)),
        _ => None,
    };
    finish_resume_input(model);
    action.into_iter().collect()
}

fn finish_resume_input(model: &mut TimelineModel) {
    if let Some(message) = model
        .resume_picker_mut()
        .and_then(|picker| picker.notice.take())
    {
        model.show_toast(&message, HintOutcome::Error);
    }
    if model.resume_picker().is_some_and(|picker| picker.closed) {
        model.close_resume_picker();
    }
}

pub(crate) fn emit_resume_actions(
    actions: Vec<TuiAction>,
    model: &mut TimelineModel,
    textarea: &TextArea,
    shared: &SharedState,
) {
    let mut sink = shared.sink.lock().unwrap();
    for action in actions {
        if action.r#type == "resume-apply" {
            model.capture_session_draft_for_switch(textarea);
            model.resume_pending = true;
        }
        sink.push(action);
    }
    model.dirty = true;
}

/// Route settings keys and address confirmed saves to the open panel.
pub fn handle_settings_picker_key(key: &KeyEvent, model: &mut TimelineModel) -> Vec<TuiAction> {
    let mut actions = Vec::new();
    let confirmed = {
        let Some(picker) = model.settings_picker_mut() else {
            return actions;
        };
        picker.handle_key(key)
    };
    if model.settings_picker().is_some_and(|picker| picker.closed) {
        model.close_settings_picker();
    }
    if let Some(action) = confirmed.and_then(|action| model.handle_settings_action(action)) {
        actions.push(action);
    }
    actions
}

pub fn handle_settings_picker_mouse(
    mouse: &MouseEvent,
    model: &mut TimelineModel,
) -> Vec<TuiAction> {
    use super::modal_sheet::ModalLayer::Settings;
    use super::ui_runtime::UiIntent;

    let Some(intent) = model.sheet_pointer(mouse, Settings) else {
        return Vec::new();
    };
    let help_open = model.sheet.help == Some(Settings);
    let mut action = None;
    match intent {
        UiIntent::SettingsRow(row) => {
            action = model
                .settings_picker_mut()
                .and_then(|picker| picker.handle_click(Some(row)));
        }
        UiIntent::ScopeTab(index) => {
            if let Some(picker) = model.settings_picker_mut() {
                picker.select_scope_choice(index);
            }
        }
        UiIntent::Scroll(delta) if help_open => model.sheet.scroll_help(delta),
        UiIntent::Scroll(delta) => {
            if let Some(picker) = model.settings_picker_mut() {
                picker.handle_wheel(delta);
            }
        }
        UiIntent::Help => {
            model.toggle_sheet_help(Settings);
        }
        UiIntent::Dismiss
            if !help_open
                && model
                    .settings_picker()
                    .is_some_and(|picker| picker.outside_closes()) =>
        {
            model.request_settings_close();
        }
        _ => {}
    }
    if model.settings_picker().is_some_and(|picker| picker.closed) {
        model.close_settings_picker();
    }
    action
        .and_then(|action| model.handle_settings_action(action))
        .into_iter()
        .collect()
}

/// `/usage` 只读面板按键：Esc 关闭；↑/↓、PageUp/PageDown、Home/End 与
/// `gg`/`G` 只滚动内容。其余按键被模态吞掉（零 composer 泄漏）。
pub fn handle_usage_key(key: &KeyEvent, model: &mut TimelineModel) {
    let action = DocDialogController::handle_key(key, key.modifiers.is_empty());
    if action == DocDialogAction::Back {
        model.close_usage();
        return;
    }
    let Some(modal) = model.usage_modal_mut() else {
        return;
    };
    match (action, key.code, key.modifiers) {
        (DocDialogAction::Home, _, _) | (_, KeyCode::Char('g'), KeyModifiers::NONE) => modal.home(),
        (DocDialogAction::End, _, KeyModifiers::NONE | KeyModifiers::SHIFT)
        | (_, KeyCode::Char('G'), KeyModifiers::NONE | KeyModifiers::SHIFT) => modal.end(),
        _ => {
            if let Some(delta) = action.scroll_delta(modal.page()) {
                modal.scroll_by(delta);
            }
        }
    }
}

/// `/jump` picker keys. Preview scrolls to the hovered turn; Enter commits
/// and closes; Esc restores the pre-open selected/anchor/follow/scroll_top.
/// Local viewport only — no TuiAction, no Session Log mutation.
pub fn handle_jump_picker_key(key: &KeyEvent, model: &mut TimelineModel) {
    let outcome = {
        let Some(picker) = model.jump_picker_mut() else {
            return;
        };
        picker.handle_key(key)
    };
    match outcome {
        crate::jump_picker::JumpKey::Preview(turn) => {
            model.fullscreen_mut().jump_to_turn_number(turn);
        }
        crate::jump_picker::JumpKey::Confirm(turn) => {
            model.fullscreen_mut().jump_to_turn_number(turn);
            model.jump_restore = None;
            model.close_jump_picker();
        }
        crate::jump_picker::JumpKey::Cancel => {
            model.restore_jump_view();
            model.close_jump_picker();
        }
        crate::jump_picker::JumpKey::Consumed => {}
    }
}

/// `/model` 扁平 picker 打开时的按键处理（键盘优先路由到 picker；与
/// config picker 同层、相邻臂）。返回要 emit 的 action（`model-pick-model`
/// —— TS 决定链入 effort 子阶段或直接应用 / `model-apply`）；Esc 关闭不
/// emit。
pub(crate) fn handle_preset_picker_key(
    key: &KeyEvent,
    model: &mut TimelineModel,
) -> Option<TuiAction> {
    let picker = model.preset_picker.as_mut()?;
    let action = picker.key(key);
    if picker.closed {
        model.close_preset_picker();
    }
    action.and_then(|action| confirm_preset_choice(model, action))
}

fn confirm_preset_choice(model: &mut TimelineModel, action: TuiAction) -> Option<TuiAction> {
    if let Some(picker) = model
        .preset_picker
        .as_ref()
        .filter(|picker| picker.settings_request.is_some())
    {
        let row = picker.rows.get(picker.cursor)?;
        if let Some(error) = &row.error {
            let error = error.clone();
            model.show_toast(&error, HintOutcome::Error);
            return None;
        }
        let edit = model
            .settings_picker
            .as_mut()
            .and_then(|parent| parent.edit_preset(action.preset?, row.name.clone()));
        model.close_preset_picker();
        return edit.map(|edit| model.save_config_edit(edit));
    }
    if action.scope.as_deref() != Some("default") {
        model.close_preset_picker();
        return Some(action);
    }
    let action = model.address_settings_action(action);
    if let Some((picker, request_id)) = model.preset_picker.as_mut().zip(action.request_id.clone())
    {
        picker.begin_save(request_id);
    }
    Some(action)
}

pub(crate) fn handle_preset_picker_mouse(
    mouse: &MouseEvent,
    model: &mut TimelineModel,
) -> Option<TuiAction> {
    use super::modal_sheet::ModalLayer::Preset;
    use super::ui_runtime::UiIntent;

    let intent = model.sheet_pointer(mouse, Preset)?;
    let help = model.sheet.help == Some(Preset);
    match intent {
        UiIntent::Help => {
            model.toggle_sheet_help(Preset);
            return None;
        }
        UiIntent::Scroll(delta) if help => {
            model.sheet.scroll_help(delta);
            return None;
        }
        UiIntent::Dismiss if !help => {
            return handle_preset_picker_key(
                &KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
                model,
            );
        }
        _ => {}
    }
    let picker = model.preset_picker.as_mut()?;
    let action = match intent {
        UiIntent::Scroll(delta) => {
            picker.wheel(delta);
            None
        }
        UiIntent::ScopeTab(index) if picker.save_default != (index == 1) => {
            return handle_preset_picker_key(
                &KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
                model,
            );
        }
        UiIntent::PresetRow(id) => {
            let index = picker.rows.iter().position(|row| row.id == id)?;
            picker.pick(index)
        }
        _ => None,
    };
    action.and_then(|action| confirm_preset_choice(model, action))
}

pub fn handle_model_picker_key(key: &KeyEvent, model: &mut TimelineModel) -> Vec<TuiAction> {
    let mut actions = Vec::new();
    let confirmed = {
        let Some(picker) = model.model_picker_mut() else {
            return actions;
        };
        let stage = picker.stage;
        let action = picker.handle_key(key);
        if picker.stage != stage {
            model.model_picker_hit = None;
        }
        action
    };
    let closed = model.model_picker().is_some_and(|picker| picker.closed);
    if closed {
        model.close_model_picker();
    }
    if closed || confirmed.is_some() {
        model.sheet.runtime.transition_key = Some((key.code, Instant::now()));
    }
    if let Some(action) = confirmed {
        actions.push(action);
    }
    actions
}

pub fn handle_model_picker_mouse(mouse: &MouseEvent, model: &mut TimelineModel) -> Vec<TuiAction> {
    use super::modal_sheet::ModalLayer::Model;
    use super::ui_runtime::UiIntent;
    use crate::model_picker::{ModelHitRow, ModelPickerScope};

    let Some(intent) = model.sheet_pointer(mouse, Model) else {
        return Vec::new();
    };
    if !matches!(intent, UiIntent::Help) {
        model.sheet.action_row = None;
    }
    let action = match intent {
        UiIntent::Help => {
            model.toggle_page_actions(Model);
            None
        }
        UiIntent::Dismiss => {
            model.close_model_picker();
            None
        }
        UiIntent::ScopeTab(index) => {
            if let Some(picker) = model.model_picker_mut() {
                picker.select_scope(ModelPickerScope::ALL[index]);
            }
            None
        }
        UiIntent::Scroll(delta) => {
            if let Some(picker) = model.model_picker_mut() {
                picker.handle_wheel(delta);
            }
            None
        }
        UiIntent::Search => model
            .model_picker_mut()
            .and_then(|picker| picker.handle_click(Some(ModelHitRow::Filter))),
        UiIntent::ModelRow(id) => model
            .model_picker_mut()
            .and_then(|picker| picker.click_identity(id)),
        _ => None,
    };
    if model.model_picker().is_some_and(|picker| picker.closed) {
        model.close_model_picker();
    }
    action.into_iter().collect()
}

/// `/permission` picker 打开时的按键处理（键盘优先路由到 picker；与
/// config/fork/model picker 同层、相邻臂）。返回要 emit 的 action
/// （`command-submit`，`/permission <preset>`）；Esc 关闭不 emit。
pub fn handle_permission_picker_key(key: &KeyEvent, model: &mut TimelineModel) -> Vec<TuiAction> {
    let mut actions = Vec::new();
    // 危险确认的**确认瞬间**重验 —— 武装中的第二 Enter 落下
    // 时，先对照最新目录（权限环的 catalog 代纪与当前 selection）。catalog
    // 热变化 / selection 漂移即确认失效：按环数据就地刷新列表、解除武装、
    // 不 emit（回到列表，防过期确认落库）。未武装或目录未变的 Enter 原样
    // 走既有路径。
    if ListSheetController::handle_key(key, false) == ListSheetAction::Confirm
        && key.modifiers.is_empty()
    {
        let armed = model
            .permission_picker()
            .is_some_and(|picker| picker.confirm_danger);
        if armed && model.permission_confirm_stale() {
            model.expire_permission_confirm();
            return actions;
        }
    }
    let confirmed = {
        let Some(picker) = model.permission_picker_mut() else {
            return actions;
        };
        picker.handle_key(key)
    };
    if model
        .permission_picker()
        .is_some_and(|picker| picker.closed)
    {
        model.close_permission_picker();
    }
    if let Some(action) = confirmed {
        actions.push(action);
    }
    actions
}

/// submit the current draft. Strip the shell prefix, drain the
/// surviving image chips as `TuiAction` payload items, clears the draft and returns the
/// ordinary `submit` action. `None` when the outgoing message is empty (the
/// draft is preserved). The `[Image #N]` placeholder tokens stay in the
/// outgoing text (grok semantics — inline anchors for the model) while the
/// encoded bytes travel in `TuiAction.images` for DSH admission.
///
/// while the input lock is held (transition
/// freeze), this is the single choke point for ALL submit-class paths that
/// would clear the draft (normal submit / `!shell` / command-shaped / the
/// Timeline `/exit` arm and Ctrl+Enter steer, which both route through here):
/// `None` + visible hint, draft kept, nothing sent. The host's `inputStopped`
/// alone cannot protect the draft — the clear happens Rust-side BEFORE any
/// action exists, so the lock must gate here.
pub fn composer_submit_action(
    textarea: &mut TextArea,
    model: &mut TimelineModel,
) -> Option<TuiAction> {
    if model.input_lock_alive() {
        model.set_input_lock_hint();
        return None;
    }
    // while a queued row is being edited the composer is
    // a projection of that row, not an outbox. No caller may turn it into a
    // new message, steer, or `!` shell execution.
    if model.queue_editing().is_some() {
        return None;
    }
    let references = model.capture_references(textarea);
    let raw = textarea.text().to_string();
    // A `session_reset` can leave the textarea's atomic image elements alive
    // while a genuine identity change has already cleared the model's chip
    // metadata. Never submit those dead elements as literal `[Image #N]`
    // text: without metadata the image cannot travel with the message, and
    // the leftover usually means a source-session draft is waiting for the
    // switch back. Clearing the composer lets the restore path replace it.
    model.sync_image_chips(textarea);
    let live_image_elements = textarea
        .elements()
        .iter()
        .filter(|element| element.kind == KIND_IMAGE)
        .count();
    if live_image_elements > model.image_chips().len() || !model.references_ready(textarea) {
        model.set_paste_notice(tr(k::PASTE_IMAGE_DRAFT_NOT_READY));
        return None;
    }
    if raw.starts_with('!') || raw.trim() == "/shell" {
        if !references.is_empty() {
            model.set_paste_notice(tr(k::REFERENCE_SHELL));
            return None;
        }
        let mut command = raw.strip_prefix('!').unwrap_or_default().to_owned();
        // Remove actual image elements, not an identical-looking string the
        // user entered as part of the command.
        let image_ranges = textarea
            .elements()
            .iter()
            .filter(|element| element.kind == KIND_IMAGE);
        // A bare /shell cannot contain an image element in its command token.
        for element in image_ranges.rev() {
            command.replace_range(element.range.start - 1..element.range.end - 1, "");
        }
        if live_image_elements > 0 {
            if command.trim().is_empty() {
                return None;
            }
            command = command.trim().to_owned();
        }
        if command.trim().is_empty() {
            command.clear();
        }
        static NEXT_SHELL_SUBMISSION: std::sync::atomic::AtomicU64 =
            std::sync::atomic::AtomicU64::new(0);
        let sequence = NEXT_SHELL_SUBMISSION.fetch_add(1, Ordering::Relaxed);
        let submission_id = format!("shell-{}-{sequence}", std::process::id());
        let session_id = model.session_id.clone();
        // Keep the exact source draft for a rejected submission. Image chips
        // stay in the composer and never travel to the terminal.
        let chips_to_preserve = model.image_chips().to_vec();
        let action = if command.is_empty() {
            let action = model
                .user_terminal
                .open_action(session_id.as_deref(), submission_id.clone());
            model.note_user_terminal_submit(submission_id, raw, command, chips_to_preserve.clone());
            action
        } else {
            let mut action = TuiAction::shell_execute(submission_id.clone(), command.clone());
            action.session_id = session_id;
            model.note_shell_submit(
                submission_id,
                raw,
                command,
                chips_to_preserve.clone(),
                false,
            );
            action
        };
        // Clear the composer text.
        model.note_composer_edit();
        textarea.set_text("");
        model.update_command_menu_at_cursor(textarea.text(), textarea.cursor());
        // Re-create the chip elements in the now-empty textarea.
        if !chips_to_preserve.is_empty() {
            for chip in &chips_to_preserve {
                let placeholder = format!("[Image #{}]", chip.display_number);
                let element_id = textarea.insert_element(
                    &placeholder,
                    KIND_IMAGE,
                    Some(image_chip_display(chip.display_number)),
                );
                // Update the chip's element_id to the new one.
                model.update_chip_element_id(chip.display_number, element_id);
                textarea.insert_str(" ");
            }
        }
        return Some(action);
    }
    let (outgoing, files) = super::composer_references::submitted_references(&raw, &references);
    if outgoing.trim().is_empty() && files.is_empty() {
        return None;
    }
    // （安全/误耗修复）：命令形草稿（`/` 开头且首 token
    // 非空，与 的 command_shaped 判定同门）绝不走普通 submit 路径 ——
    // slash 菜单被 Esc 关闭（或任何菜单不在屏的态）后按 Enter，`/jump` 这类
    // 输入此前会作为字面 prompt 入 inbox（真实 host 上即真实模型回合）。
    // Rust 不持任何本地命令子集，本臂只把命令形输入转发
    // `command-submit` 交 host 裁决（未知命令 → ✗ 未知命令，永不进模型）。
    // 图片 chip 随动作携带；host 解析为原生技能时走普通提交，否则
    // accepted/rejected 回执按 submissionId 清理或恢复草稿。
    let command_shaped = head_command_token(&raw).is_some();
    if command_shaped {
        if let Some(token) = head_command_token(&raw)
            && raw[token.len() + 1..].trim().is_empty()
            && let Some(hint) = model
                .commands
                .iter()
                .find(|command| command.name == token)
                .filter(|command| command.requires_input)
                .and_then(|command| command.input_hint.as_ref())
        {
            model.command_hint = Some(CommandHint::new(
                tw!(k::MENU_CHAIN_WAIT, "hint" => hint),
                HintOutcome::Neutral,
            ));
            model.dirty = true;
            return None;
        }
        return submit_composer_command(
            textarea,
            model,
            outgoing.trim().to_owned(),
            references,
            files,
        );
    }
    // The first side submission creates its agent. The host checks that child's
    // selected model before admitting any images.
    let unbound_side = model.is_side_pane && model.session_id().is_none();
    if !model.image_chips().is_empty() && !unbound_side && model.model_capability() != "supported" {
        model.set_paste_notice(tr(k::PASTE_IMAGE_GATE));
        return None;
    }
    // 在 drain 之前快照 chips 副本（drain 会消费 element_id 与 base64）。
    let chips_snapshot: Vec<ImageChip> = model.image_chips().to_vec();
    let images = model.drain_submit_images(textarea);
    model.note_composer_edit();
    textarea.set_text("");
    model.clear_image_chips();
    model.reference_chips.clear();
    model.update_command_menu_at_cursor(textarea.text(), textarea.cursor());
    if images.is_empty() && files.is_empty() {
        static SUBMISSION_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let sequence = SUBMISSION_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let submission_id = format!("text-{}-{sequence}", std::process::id());
        model.note_text_submit(submission_id.clone(), raw);
        model.attach_pending_references(&submission_id, references);
        let mut action = TuiAction::submit(outgoing);
        action.submission_id = Some(submission_id);
        action.session_id = model.session_id().map(str::to_owned);
        return Some(action);
    }
    // 握手 pending 副本。submissionId 在 DSH 回执里回显，TUI 用它识别
    // 「这条 ack/reject 是给我这条 pending 的」。
    let submission_id = format!(
        "img-{}-{}",
        model.image_counter,
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0)
    );
    model.note_image_submit(submission_id.clone(), raw, chips_snapshot);
    model.attach_pending_references(&submission_id, references);
    let mut action = TuiAction::submit_with_images(outgoing, images, Some(submission_id));
    action.files = (!files.is_empty()).then_some(files);
    action.session_id = model.session_id().map(str::to_owned);
    Some(action)
}

/// command submission identity. Kept on the input side: the recovery
/// domain records the pending copy under the id this adapter generates.
fn command_submission_id() -> String {
    format!(
        "cmd-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    )
}

fn head_command_token(line: &str) -> Option<&str> {
    let token = line.strip_prefix('/')?.split_whitespace().next()?;
    (!token.contains(['/', ':', '\\']) && line[1..].starts_with(token)).then_some(token)
}

/// Enter executes a typed command with arguments as written. For a bare
/// menu selection it completes the token first and prompts for required input.
pub fn command_menu_enter(textarea: &mut TextArea, model: &mut TimelineModel) -> Option<TuiAction> {
    if model.input_lock_alive() {
        model.set_input_lock_hint();
        return None;
    }
    if model.queue_editing().is_some() {
        model.close_composer_menus();
        return None;
    }
    model.sync_image_chips(textarea);
    if !model.references_ready(textarea) {
        return None;
    }
    let text = textarea.text();
    let completing_skill = !head_command_token(text).is_some_and(|token| {
        model.commands.iter().any(|command| {
            command.name == token || command.aliases.iter().any(|alias| alias == token)
        })
    }) && !head_command_token(text)
        .is_some_and(|token| model.unavailable_commands.iter().any(|name| name == token))
        && model.menu.as_ref().is_some_and(|menu| {
            menu.selected_is_skill()
                && menu
                    .selected_name()
                    .is_some_and(|name| name != text && name.starts_with(text))
        });
    if !model.command_menu_inline
        && !model.command_menu_focused
        && !completing_skill
        && head_command_token(text).is_some()
    {
        return composer_submit_action(textarea, model);
    }
    let picking_argument = model
        .menu
        .as_ref()
        .is_some_and(|menu| menu.filter.contains(' ') && menu.rows() > 0);
    if !picking_argument
        && head_command_token(text).is_some_and(|token| !text[token.len() + 1..].trim().is_empty())
    {
        return composer_submit_action(textarea, model);
    }
    let inline = model.command_menu_inline;
    let selected = model.menu.as_ref().and_then(|menu| {
        let filtered = menu.filtered();
        filtered.get(menu.selected).map(|(entry, _)| {
            (
                menu.selected_is_skill(),
                entry.requires_input,
                entry.input_hint.clone(),
            )
        })
    });
    let completed = complete_command_token(textarea, model);
    model.menu = None;
    model.command_token_range = None;
    model.command_menu_inline = false;
    model.dirty = true;
    if completed && (inline || selected.as_ref().is_some_and(|entry| entry.0)) {
        return None;
    }
    if let Some((false, true, Some(hint))) = selected {
        model.command_hint = Some(CommandHint::new(
            tw!(k::MENU_CHAIN_WAIT, "hint" => hint),
            HintOutcome::Neutral,
        ));
        return None;
    }
    if inline || head_command_token(textarea.text()).is_none() {
        return None;
    }
    composer_submit_action(textarea, model)
}

fn submit_composer_command(
    textarea: &mut TextArea,
    model: &mut TimelineModel,
    line: String,
    references: super::composer_references::SavedReferences,
    files: Vec<crate::dto::SelectedFile>,
) -> Option<TuiAction> {
    let command = line
        .strip_prefix('/')
        .and_then(|text| text.split_whitespace().next());
    if matches!(command, Some("quit" | "exit")) && model.quit_blocked_by_surface() {
        model.command_hint = Some(CommandHint::new(
            tr(k::NOTICE_QUIT_CLOSE_SURFACE),
            HintOutcome::Warning,
        ));
        model.dirty = true;
        return None;
    }
    let raw = textarea.text().to_string();
    model.note_composer_edit();
    let submission_id = command_submission_id();
    let images =
        model.note_command_submission(&raw, submission_id.clone(), textarea, !files.is_empty());
    model.attach_pending_references(&submission_id, references);
    textarea.set_text("");
    model.reference_chips.clear();
    model.menu = None;
    model.command_hint = None;
    if let Some(name) = command {
        model.record_command_mru(name);
    }
    model.arm_pending_input_ownership_if_takes_over(&line);
    let mut action = TuiAction::command_submit(line);
    action.images = images.filter(|images| !images.is_empty());
    action.files = (!files.is_empty()).then_some(files);
    action.submission_id = Some(submission_id);
    action.session_id = model.session_id().map(str::to_owned);
    Some(action)
}
