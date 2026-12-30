//! Composer 手势、Esc 阶梯、Timeline 手势与最终 surface 兜底。

use super::*;

/// Composer 的全局控制键：`Ctrl+R`（复用官方 /resume，保留草稿）、
/// `Ctrl+V`（剪贴板探针，Timeline 回流时先翻转焦点）、`Ctrl+C`（清空
/// 当前输入）、↑/↓ 历史浏览。它们只在 Composer
/// 真正拥有输入时可达（模态/卡/菜单/工作面已在前面的环消费）。
pub(super) fn handle_composer_control_keys(
    key: &KeyEvent,
    shared: &SharedState,
    textarea: &mut TextArea,
    model: &mut TimelineModel,
) -> KeyDisposition {
    match *key {
        // 阶段 1：主输入框为空时按 `?` 直接打开快捷键速查浮层；
        // 输入非空文本时 `?` 正常作为字面字符录入。
        KeyEvent {
            code: KeyCode::Char('?'),
            modifiers,
            kind: KeyEventKind::Press,
            ..
        } if (modifiers.is_empty() || modifiers == KeyModifiers::SHIFT)
            && composer_owns_text_input(model)
            && model.queue_editing().is_none()
            && textarea.text().is_empty()
            && !model.shortcuts_open() =>
        {
            model.toggle_shortcuts();
            model.dirty = true;
        }
        // （parity plan）：Composer
        // 焦点下 `Ctrl+R` 复用**现成的** `/resume` 命令 —— 只发官方
        // `command-submit /resume`，由同一个 registry handler 跑同一
        // `resumeGuardHint`（transition / 前台 shell / 队列）并推同一个
        // `resume_picker` 控制事件；不另建 picker、不另立命令路径。模态、
        // 阻塞卡、Viewer/transcript/工作面与 Timeline 焦点都在前面的臂先
        // 消费，本臂只在 composer 真正拥有输入时可达；输入锁存活时与
        // Enter 提交同款冻结（只给既有可见提示、不发动作）；队列行编辑态
        // 保持自己的保存/取消阶梯，不被快捷键抢走。草稿原样保留（不碰
        // textarea）；`takesOverInput` 声明仍经 registry 视图读取，候选
        // 收集期间的键入进 picker 搜索或退回草稿，零吞键。
        KeyEvent {
            code: KeyCode::Char('r'),
            modifiers: KeyModifiers::CONTROL,
            kind: KeyEventKind::Press,
            ..
        } if composer_owns_text_input(model) && model.queue_editing().is_none() => {
            if model.input_lock_alive() {
                model.set_input_lock_hint();
            } else {
                model.arm_pending_input_ownership_if_takes_over("/resume");
                shared
                    .sink
                    .lock()
                    .unwrap()
                    .push(TuiAction::command_submit("/resume"));
                model.dirty = true;
            }
        }
        // Ctrl+E: when the latest turn has an Error/429 card and there is no
        // active mid-line editing conflict (empty composer or cursor at end),
        // open the Error detail reader instead of Readline end-of-line.
        KeyEvent {
            code: KeyCode::Char('e'),
            modifiers: KeyModifiers::CONTROL,
            kind: KeyEventKind::Press,
            ..
        } if composer_error_shortcut_available(model, textarea)
            && model.presentation().has_latest_turn_error() =>
        {
            model
                .presentation_mut()
                .open_selected_or_latest_error_reader();
            model.dirty = true;
        }
        // (grok is_paste_key @ d71f6e0): Ctrl+V is the paste chord the
        // app itself can see — macOS terminals intercept Cmd+V into a
        // terminal-mediated bracketed paste of the TEXT clipboard only, so
        // the image route reads the clipboard from Rust. The heavy probe
        // (osascript) runs on a detached thread; the outcome lands back via
        // `paste_probe_rx` and is applied between frames. Only a real Press
        // spawns a probe (KKP Repeat must not spam the clipboard).
        KeyEvent {
            code: KeyCode::Char('v'),
            modifiers: KeyModifiers::CONTROL,
            kind: KeyEventKind::Press,
            ..
        } if composer_owns_text_input(model) || timeline_reflow_open(model) => {
            // 规则④: Timeline 焦点下 Ctrl+V 随回流规则放行——先
            // 翻转焦点，探针结果（文本走 handle_paste 回流管线）落在草稿。
            if timeline_reflow_open(model) {
                model.fullscreen_mut().set_focus(FullscreenFocus::Composer);
            }
            shared.start_paste_probe(model, PasteProbeTarget::ComposerOrPicker);
            model.dirty = true;
        }
        KeyEvent {
            code: KeyCode::Char('c'),
            modifiers: KeyModifiers::CONTROL,
            kind: KeyEventKind::Press,
            ..
        } => {
            if composer_owns_text_input(model) || model.queue_editing().is_some() {
                clear_composer_draft(textarea, model);
            }
        }
        _ => return KeyDisposition::Pass,
    }
    KeyDisposition::Consumed
}

pub(super) fn handle_composer_history_keys(
    key: &KeyEvent,
    textarea: &mut TextArea,
    model: &mut TimelineModel,
) -> KeyDisposition {
    if !key.modifiers.is_empty()
        || !composer_owns_text_input(model)
        || model.queue_editing().is_some()
    {
        return KeyDisposition::Pass;
    }
    let text = match key.code {
        KeyCode::Up if model.history_browsing() => model.history_step(-1),
        KeyCode::Down if model.history_browsing() => {
            Some(model.history_step(1).unwrap_or_default())
        }
        KeyCode::Up if textarea.text().trim().is_empty() => model.history_open_newest(),
        _ => return KeyDisposition::Pass,
    };
    if let Some(text) = text {
        model.note_composer_edit();
        textarea.set_text(&text);
        textarea.set_cursor(text.len());
        model.update_command_menu_at_cursor(textarea.text(), textarea.cursor());
        model.dirty = true;
    }
    KeyDisposition::Consumed
}

/// Composer 的编辑与提交：multiline 开关、草稿 stash 恢复、队列行编辑的
/// Enter 阶梯、paste chip 展开、以及唯一的普通发送/换行臂。队列编辑在
/// 这里被整体截留，绝不落进普通 send/steer/shell；发送方向由 multiline
/// 事实统一决定。
pub(super) fn handle_composer_submit_keys(
    key: &KeyEvent,
    shared: &SharedState,
    textarea: &mut TextArea,
    model: &mut TimelineModel,
) -> KeyDisposition {
    match *key {
        // (grok): Ctrl+M toggles multiline input mode while the composer
        // owns the input (off = Enter sends / Shift+Enter newline; on = the
        // reverse).
        KeyEvent {
            code: KeyCode::Char('m'),
            modifiers: KeyModifiers::CONTROL,
            ..
        } if composer_owns_text_input(model) => {
            model.multiline = !model.multiline;
            model.dirty = true;
        }
        // Restore this session’s stash into a blank composer.
        KeyEvent {
            code: KeyCode::Char('s'),
            modifiers: KeyModifiers::CONTROL,
            kind: KeyEventKind::Press,
            ..
        } if composer_owns_text_input(model)
            && model.queue_editing().is_none()
            && model.has_draft_stash() =>
        {
            if model.restore_draft_stash(textarea) {
                model.close_composer_menus();
                model.shell_mode = textarea.text().starts_with('!');
                model.transient_notice = None;
            } else {
                model.command_hint = Some(CommandHint::new(
                    tr(k::PASTE_STASH_KEPT),
                    HintOutcome::Neutral,
                ));
            }
            model.dirty = true;
        }
        // queue live edit：编辑态的所有 Enter 变体在
        // 这里统一截留，绝不让通用 composer 发送臂把编辑中的队列文本当作
        // 新消息/steer 发出（文本以 `!` 开头时更不会执行 shell）。
        // - 裸 Enter：结束编辑（修改已实时写回；host 用最终写回的真实结果
        //   反馈成功/失败），还原编辑前草稿。
        // - Shift/Alt+Enter：换行（与 multiline 开关无关；契约固定）。
        // - Ctrl+Enter：忽略，既不发送也不执行 shell。
        // 裸 Enter 的优先级：paste chip 展开 > 行尾 `\` 续行 > 结束编辑 —
        // 与通用 composer 的 / 语义保持一致，经典终端把
        // Shift+Enter 折叠成裸 Enter 时 `\` 续行仍可用。
        // 守卫按编辑态本身判定，不叠 `composer_owns_text_input`。
        KeyEvent {
            code: KeyCode::Enter,
            modifiers,
            ..
        } if model.queue_editing().is_some() => {
            if modifiers.is_empty() {
                if let Some(id) = paste_chip_under_cursor(textarea) {
                    textarea.inline_element(id);
                    model.sync_composer_after_edit(textarea);
                } else if textarea.cursor() > 0
                    && textarea.text().as_bytes().get(textarea.cursor() - 1) == Some(&b'\\')
                {
                    textarea.delete_backward(1);
                    textarea.insert_str("\n");
                    model.sync_composer_after_edit(textarea);
                } else {
                    // Clear any stale menu/hint for the edited text BEFORE
                    // finish restores the pre-edit draft.
                    model.update_command_menu_at_cursor(textarea.text(), textarea.cursor());
                    if let Some(action) = model.finish_queue_edit(textarea) {
                        shared.sink.lock().unwrap().push(action);
                    }
                }
            } else if modifiers.intersects(KeyModifiers::SHIFT | KeyModifiers::ALT) {
                // textarea treats Enter as a newline regardless of modifiers;
                // never route this through the composer submit arm.
                model.input_composer_key(textarea, *key);
            }
            model.dirty = true;
        }
        // (grok try_element_interaction @ d71f6e0): Enter with the
        // cursor strictly ON a `[Pasted: …]` chip expands it inline
        // (`inline_element` — one undoable step); a cursor merely after the
        // chip keeps the normal Enter behavior (submit / newline), so a
        // paste-then-Enter flow submits the folded text directly.
        KeyEvent {
            code: KeyCode::Enter,
            modifiers,
            ..
        } if modifiers.is_empty()
            && composer_owns_text_input(model)
            && paste_chip_under_cursor(textarea).is_some() =>
        {
            if let Some(id) = paste_chip_under_cursor(textarea) {
                textarea.inline_element(id);
                model.sync_composer_after_edit(textarea);
            }
            model.dirty = true;
        }
        // (grok): Enter sends, Shift+Enter inserts a newline (and the
        // reverse in multiline mode). （grok docs 03:405
        // 「Newline: Shift+Enter or Alt+Enter」+ :275「Shift+Enter (or
        // Alt+Enter) sends」multiline 语义照抄）：Alt+Enter 与 Shift+Enter
        // 同向 —— 普通模式换行、multiline 模式发送。原「Alt+Enter 保持
        // legacy 发送」偏差撤回；Ctrl+Enter 仍保留 idle 发送。
        KeyEvent {
            code: KeyCode::Enter,
            modifiers,
            ..
        } if composer_owns_text_input(model) && model.queue_editing().is_none() => {
            // defense-in-depth — a queue edit owns the
            // composer and must never reach the generic send/steer/shell path.
            // (grok apply_backslash_continuation
            // @ prompt_widget/mod.rs:2147): a send-Enter with `\` immediately
            // before the cursor folds into a newline instead of submitting —
            // the rescue for terminals that fold Shift+Enter/Ctrl+M into
            // send. Never applies to the newline-Enter direction.
            let send_direction = crate::shortcuts::enter_sends(model.multiline, modifiers);
            if send_direction
                && modifiers.is_empty()
                && textarea.cursor() > 0
                && textarea.text().as_bytes().get(textarea.cursor() - 1) == Some(&b'\\')
            {
                textarea.delete_backward(1);
                textarea.insert_str("\n");
                model.sync_composer_after_edit(textarea);
                model.dirty = true;
                return KeyDisposition::Consumed;
            }
            if send_direction {
                if let Some(mut action) = composer_submit_action(textarea, model) {
                    // explicit Ctrl+Enter steer while running. Idle
                    // degrades to the ordinary queue path; Alt+Enter keeps
                    // its legacy send behavior without changing intent.
                    if modifiers.contains(KeyModifiers::CONTROL) && model.agent_busy() {
                        action.scope = Some("steer".into());
                    }
                    shared.sink.lock().unwrap().push(action);
                }
            } else {
                model.input_composer_key(textarea, *key);
            }
            model.dirty = true;
        }
        _ => return KeyDisposition::Pass,
    }
    KeyDisposition::Consumed
}

/// Esc 依次退出历史浏览和队列编辑，再离开队友会话或中断主会话。
/// 卡片、菜单和 Viewer 的 Esc 由更高优先级处理。
pub(super) fn handle_composer_escape_ladders(
    key: &KeyEvent,
    shared: &SharedState,
    textarea: &mut TextArea,
    model: &mut TimelineModel,
) -> KeyDisposition {
    match *key {
        // 历史只能从空输入框打开，退出时恢复空输入框。
        KeyEvent {
            code: KeyCode::Esc,
            modifiers,
            kind: KeyEventKind::Press,
            ..
        } if modifiers.is_empty() && model.history_browsing() => {
            model.history_close();
            model.note_composer_edit();
            textarea.set_text("");
            model.update_command_menu_at_cursor(textarea.text(), textarea.cursor());
            model.dirty = true;
        }
        // queue live edit：Esc 结束编辑并保留修改（修改已逐键写回
        // 队列），随后还原编辑前草稿；它绝不取消整条队列消息（那是 x）。
        // 拦截位于 busy-Esc 取消之前。守卫不叠焦点判定。
        KeyEvent {
            code: KeyCode::Esc,
            modifiers,
            kind: KeyEventKind::Press,
            ..
        } if modifiers.is_empty() && model.queue_editing().is_some() => {
            // Clear any stale menu/hint for the edited text BEFORE finish sets
            // its own neutral safety hint and restores the pre-edit draft.
            model.update_command_menu_at_cursor(textarea.text(), textarea.cursor());
            if let Some(action) = model.finish_queue_edit(textarea) {
                shared.sink.lock().unwrap().push(action);
            }
            if !model.queue().items().is_empty() {
                model.open_queue();
            }
            model.dirty = true;
        }
        KeyEvent {
            code: KeyCode::Esc,
            modifiers,
            kind: KeyEventKind::Press,
            ..
        } if modifiers.is_empty() => {
            if let Some(panel) = model.team_panel.as_mut().filter(|panel| panel.is_member()) {
                panel.request_leave();
                return KeyDisposition::Consumed;
            }
            if !model.cancelling && (model.agent_busy() || model.waiting_for_user()) {
                model.rewind_esc_armed = None;
                let mut action = TuiAction::cancel();
                action.session_id = model.session_id().map(str::to_owned);
                shared.sink.lock().unwrap().push(action);
                model.cancelling = true;
                model.dirty = true;
            } else if !model.is_side_pane
                && !model.agent_busy()
                && !model.waiting_for_user()
                && !model.cancelling
                && textarea.text().is_empty()
                && !model.input_lock_alive()
            {
                if model
                    .rewind_esc_armed
                    .is_some_and(|at| at.elapsed() <= QUIT_CONFIRM_WINDOW)
                {
                    model.rewind_esc_armed = None;
                    model.transient_notice = None;
                    shared
                        .sink
                        .lock()
                        .unwrap()
                        .push(TuiAction::command_submit("/rewind"));
                } else {
                    model.rewind_esc_armed = Some(Instant::now());
                    model.set_transient_notice(tr(k::NOTICE_REWIND_ESC));
                }
                model.dirty = true;
            }
        }
        _ => return KeyDisposition::Pass,
    }
    KeyDisposition::Consumed
}

pub(super) fn clear_composer_draft(textarea: &mut TextArea, model: &mut TimelineModel) {
    if textarea.text().is_empty() {
        return;
    }
    if model.queue_editing().is_none() {
        model.stash_draft(textarea);
        model.set_transient_notice(tr(k::NOTICE_DRAFT_CLEARED));
    }
    model.history_close();
    textarea.set_text("");
    model.clear_image_chips();
    model.reference_chips.clear();
    model.file_references.dismiss();
    model.sync_composer_after_edit(textarea);
}
