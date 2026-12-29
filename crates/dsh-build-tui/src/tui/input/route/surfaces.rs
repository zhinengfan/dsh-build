//! 阅读面、工作面、队列与补全菜单的拥有环。

use super::*;

/// 只读阅读面：detached 文本 Viewer、child transcript、Minimal `/tasks`。
/// 它们拥有自己的键并保持下层 Todo 焦点 parked；detached Viewer 的 `y/Y`
/// 复用一个 copy 助手，避免路由与 Fullscreen 副本分叉。零动作仍消费。
pub(super) fn handle_read_only_surfaces(
    key: &KeyEvent,
    shared: &SharedState,
    textarea: &mut TextArea,
    model: &mut TimelineModel,
) -> KeyDisposition {
    let local_reader = model
        .presentation()
        .viewer()
        .is_some_and(|viewer| viewer.detached || model.screen_mode() == ScreenMode::Minimal);
    match *key {
        KeyEvent {
            code: KeyCode::Char('r'),
            modifiers: KeyModifiers::ALT,
            ..
        } if local_reader => {
            if key.kind == KeyEventKind::Press {
                model.quote_focused(textarea);
            }
        }
        _ if local_reader
            && let DocDialogAction::Copy { whole } =
                DocDialogController::handle_key(key, false) =>
        {
            if let Some(action) = viewer_copy_action(model, whole) {
                shared.sink.lock().unwrap().push(action);
            }
            model.dirty = true;
        }
        // Detached work-surface text owns keys while keeping the Todo focus
        // parked underneath. Timeline Viewer's existing routing stays intact.
        _ if local_reader => {
            return if model.presentation_mut().handle_reader_key(key) {
                KeyDisposition::Applied
            } else {
                KeyDisposition::Consumed
            };
        }
        // child transcript is a read-only viewer and outranks Todo, queue
        // and composer. Esc returns to the `/team` workbench; it never cancels
        // the child or its parent turn.
        _ if model.transcript_open() => {
            if let Some(action) = model.handle_transcript_key(key) {
                shared.sink.lock().unwrap().push(action);
            }
            model.dirty = true;
        }
        _ => return KeyDisposition::Pass,
    }
    KeyDisposition::Consumed
}

/// 工作面与队列的所有权环：Todo（仅聚焦时）、全局 `Ctrl+T`、队列行操作与
/// 队列入口 chord。可见但未聚焦的面不抢键；队列 chord 可以从 Todo
/// 手里接管键盘，而已打开的队列先按行语义消费。顺序保证工作面键不会落进
/// Composer。
pub(super) fn handle_work_surfaces_and_queue(
    key: &KeyEvent,
    shared: &SharedState,
    model: &mut TimelineModel,
) -> KeyDisposition {
    match *key {
        // The explicit Todo sheet retains the keyboard until its own exit.
        _ if model.todo_focused() => {
            if let Some(action) = model.presentation_mut().todo_mut().handle_key(key) {
                // `todo-view-open`（Enter 看全文）由面板自己消费；其余 action
                // （`y` 复制 = `copy`/`copy_scoped`）
                // 必须照常落到 sink —— 此前本臂把所有非 view-open 动作静默
                // 丢掉，`y` 因此上游有处理器也到不了宿主。
                if action.r#type == "todo-view-open" {
                    if let (Some(title), Some(body)) = (
                        action
                            .values
                            .as_ref()
                            .and_then(|values| values.get("title"))
                            .and_then(|title| title.as_str()),
                        action.text.as_deref(),
                    ) {
                        model.presentation_mut().open_text_viewer(title, body);
                    }
                } else {
                    shared.sink.lock().unwrap().push(action);
                }
            }
            model.dirty = true;
        }
        key if model.presentation().viewer().is_none()
            && model.menu.is_none()
            && model.shell_menu.is_none()
            && !model.is_side_pane
            && crate::shortcuts::is_team_shortcut(&key) =>
        {
            model.toggle_team_workbench();
        }
        // Ctrl+G toggles the queue dock visibility when items are queued.
        KeyEvent {
            code: KeyCode::Char('g'),
            modifiers: KeyModifiers::CONTROL,
            kind: KeyEventKind::Press,
            ..
        } if model.presentation().viewer().is_none()
            && model.menu.is_none()
            && model.shell_menu.is_none()
            && !model.queue().items().is_empty() =>
        {
            if model.queue_open() {
                model.queue_mut().close();
            } else {
                model.open_queue();
            }
            model.dirty = true;
        }
        // queue panel is below blocking/picker/shortcuts ship and
        // above Timeline/Composer. It only emits actions the snapshot marks
        // as legal. 队列行级编辑回装期间键盘归 composer（编辑流
        // 拥有输入，Grok dirty-edit focus lock 同义）。
        _ if model.queue_has_keyboard() && model.queue_editing.is_none() => {
            if key.code == KeyCode::Tab
                && key.modifiers.is_empty()
                && model.screen_mode() == ScreenMode::Fullscreen
            {
                model.queue_blur();
                model.fullscreen_mut().set_focus(FullscreenFocus::Timeline);
                model.dirty = true;
                return KeyDisposition::Consumed;
            }
            if matches!(key.code, KeyCode::BackTab)
                || (key.code == KeyCode::Tab && key.modifiers == KeyModifiers::SHIFT)
            {
                model.queue_blur();
                model.dirty = true;
                return KeyDisposition::Consumed;
            }
            if key.kind != KeyEventKind::Press
                && matches!(
                    (key.code, key.modifiers),
                    (KeyCode::Char('r'), KeyModifiers::NONE)
                        | (KeyCode::Char('x'), KeyModifiers::CONTROL)
                )
            {
                return KeyDisposition::Consumed;
            }
            let action = model.queue_mut().handle_key(key);
            if let Some((title, body)) = model.queue_mut().take_view_request() {
                model.presentation_mut().open_text_viewer(title, body);
            }
            // "send now" is a dispatch, not a navigation — the keyboard
            // returns to the chat composer while the pane stays visible, so
            // the ordinary composer draft (text + chips) is immediately
            // usable again. A refusal/claimed receipt changes nothing here.
            let dispatched = action
                .as_ref()
                .is_some_and(|action| action.r#type == "queue-send-now");
            if let Some(mut action) = action {
                // The two paused-queue operations act on the WHOLE remaining
                // queue, so they carry the producing window's exact
                // session+generation; TS fails closed when that window is no
                // longer the delivered one (switch or generation bump).
                if matches!(
                    action.r#type.as_str(),
                    "queue-resume-unclaimed" | "queue-clear-unclaimed"
                ) {
                    action = crate::tui::pickers::stamp_surface_identity(action, model);
                }
                shared.sink.lock().unwrap().push(action);
            }
            if dispatched {
                model.queue_blur();
            }
            model.dirty = true;
        }
        // Stage 4: the queue entry chords (`Ctrl+;` / `Ctrl+4` / `Ctrl+'`) are
        // RETIRED. `/queue` opens the pane explicitly, and Tab hands it the
        // keyboard when it is already visible and non-empty (see
        // `handoff_tab_to_visible_queue`, after the completion menus and the
        // parked-card chord). An open pane keeps its row keys
        // (`handle_queue_mouse`/`queue_has_keyboard` above). `Ctrl+Q` stays the
        // global quit arm and was never a queue key.
        _ => return KeyDisposition::Pass,
    }
    KeyDisposition::Consumed
}

/// parked 阻塞卡只有一个保留手势：Tab/Shift+Tab 把键盘交还卡片。它必须
/// 在补全菜单之前，否则 parked + 菜单开着时 Tab 会被菜单采纳。
pub(super) fn handle_parked_return_chord(
    key: &KeyEvent,
    model: &mut TimelineModel,
) -> KeyDisposition {
    match *key {
        // (grok Esc ladder) + a parked blocking card
        // keeps only ONE reserved key — Tab hands the keyboard back to the
        // card. The arm must sit ABOVE the command-menu arms: parked +
        // completion menu open (typing `/` is legal while parked), a bare Tab
        // must return to the card, not accept the highlighted token —
        // 「Tab 是唯一返回手势」(197778e) otherwise breaks exactly when a menu
        // is on screen. The menu keeps ↑/↓/Enter/Esc while parked; only Tab
        // is reserved. Shift+Tab 是同一手势的另一
        // 方向——kitty 协议下 crossterm 的 CSI-u 解析（codepoint 9 + SHIFT）
        // 送达为裸 `BackTab`，legacy 解析（协议不可用的终端）同样送达
        // `BackTab`；`Tab`+`SHIFT` 臂是 belt-and-braces（真实终端几乎不可
        // 达）。两个形状都接住，契约对双向成立。Everything else falls
        // through to the normal composer arms below:
        // `composer_owns_text_input` grants ownership while parked, so Enter
        // submits, Shift+Enter/Ctrl+M behave exactly like the idle composer
        // and the DSH seam owns any queueing of a mid-turn send.
        // grok parity: park = the prompt keeps working (
        // acceptance; the earlier "route to timeline-nav" variant stranded
        // typing AND submitting).
        KeyEvent {
            code: KeyCode::Tab | KeyCode::BackTab,
            modifiers,
            ..
        } if (modifiers.is_empty() || modifiers == KeyModifiers::SHIFT)
            && model.blocking_parked =>
        {
            model.unpark_blocking_card();
            model.dirty = true;
        }
        KeyEvent {
            code: KeyCode::Char('a'),
            modifiers: KeyModifiers::CONTROL,
            kind: KeyEventKind::Press,
            ..
        } if model.blocking_parked && model.has_pending_approval() => {
            model.unpark_blocking_card();
            model.dirty = true;
        }
        _ => return KeyDisposition::Pass,
    }
    KeyDisposition::Consumed
}

/// Stage 4: Tab hands the keyboard to a VISIBLE, non-empty queue.
///
/// This sits after the completion menus (Tab accepts a completion) and after
/// the parked-card return chord (Tab hands back to the card), so it never steals
/// those. Without a visible queue it passes, which keeps the existing Fullscreen
/// Composer↔Timeline Tab toggle and Minimal's inert Tab exactly as they were.
/// Leaving the queue stays the queue's own Tab (return to the composer), and the
/// retired Ctrl+; / Ctrl+4 chords stay retired.
pub(super) fn handoff_tab_to_visible_queue(
    key: &KeyEvent,
    model: &mut TimelineModel,
) -> KeyDisposition {
    let tab = matches!(
        *key,
        KeyEvent {
            code: KeyCode::Tab,
            modifiers,
            kind: KeyEventKind::Press,
            ..
        } if modifiers.is_empty()
    );
    if !tab {
        return KeyDisposition::Pass;
    }
    if model.queue_has_keyboard()
        || model.queue_editing.is_some()
        || model.todo_focused()
        || model.todo_sheet_open()
        || model.presentation().viewer().is_some()
        || model.menu.is_some()
        || model.shell_menu.is_some()
        || model.file_reference_open()
        || model.blocking_parked
        || model.has_pending_approval()
        || !model.questions.is_empty()
    {
        return KeyDisposition::Pass;
    }
    if !model.queue_open() || model.queue().active_len() == 0 {
        return KeyDisposition::Pass;
    }
    model.open_queue();
    model.dirty = true;
    KeyDisposition::Consumed
}

/// 空闲 `BackTab` 的权限预设环。它排在 parked 返回手势与所有补全菜单
/// 之后、Composer 之前；`permission_cycle_ready` 自己排除模态/卡/菜单。
pub(super) fn handle_permission_cycle(
    key: &KeyEvent,
    shared: &SharedState,
    model: &mut TimelineModel,
) -> KeyDisposition {
    match *key {
        // （A 半，grok modes.rs Shift+Tab 权限模式循环）：零
        // 弹层低摩擦直达手势（第①层）。键位冲突排查结论：BackTab
        // （=Shift+Tab 在 kitty CSI-u 与 legacy 解码下的实际送达形状，见上方
        // 注释）此前只被三处消费——parked 保留臂（上一臂，优先返回卡片，
        // 语义不变）、 提问选项遍历与速查模态（`permission_cycle_ready`
        // 守卫排除）；空闲态 BackTab 落到 composer 时无任何既有语义（不进
        // 草稿）。环从 TS 运行时 `permission_presets` 数据面构建（官方
        // permissionPresets.names，无硬编码名单）；跳过 derived
        // `custom`；危险预设不盲扫——到达即打开既有浮层双 Enter 确认面；
        // 普通步进每步 emit 官方 `command-submit /permission <preset>`
        // （保 command，无第二套权限系统）+ banner 即时反馈。与
        // `/permission` 弹层共存：弹层保留为枚举/危险确认面。
        KeyEvent {
            code: KeyCode::BackTab,
            ..
        } if model.permission_cycle_ready() => {
            if let Some(action) = model.permission_cycle_step() {
                shared.sink.lock().unwrap().push(action);
            }
            model.dirty = true;
        }
        _ => return KeyDisposition::Pass,
    }
    KeyDisposition::Consumed
}

/// 补全菜单所有权：`@` 文件引用、slash/shell 命令菜单。三类菜单互斥
/// （draft 前缀与 cursor token 派生），同一份次序内先 `@` 再 slash/shell；
/// Tab/Enter 只采纳，Esc 只关菜单，↑/↓/Ctrl+P/Ctrl+N 只移高亮。零动作
/// 也消费，绝不能把菜单键送进草稿。
pub(super) fn handle_completion_menus(
    key: &KeyEvent,
    shared: &SharedState,
    textarea: &mut TextArea,
    model: &mut TimelineModel,
) -> KeyDisposition {
    match *key {
        KeyEvent {
            code: KeyCode::Enter,
            modifiers: KeyModifiers::ALT,
            ..
        } if model.file_reference_open() && model.file_references.can_attach() => {
            if let Some((range, label, path)) = model.file_references.take_chip(true) {
                model.insert_reference(textarea, range, label, path, true);
            }
        }
        KeyEvent {
            code: KeyCode::Tab | KeyCode::Enter,
            modifiers,
            ..
        } if modifiers.is_empty() && model.file_reference_open() => {
            if model.file_references.command_file() && key.code == KeyCode::Enter {
                if key.kind != KeyEventKind::Press {
                    return KeyDisposition::Consumed;
                }
                model.file_references.accept(textarea);
                model.sync_composer_after_edit(textarea);
                return super::composer::handle_composer_submit_keys(key, shared, textarea, model);
            }
            if let Some((range, label, mention)) = model.file_references.take_chip(false) {
                model.insert_reference(textarea, range, label, mention, false);
            } else if let Some(mut action) = model.file_references.accept(textarea) {
                action.session_id = model.session_id().map(str::to_owned);
                shared.sink.lock().unwrap().push(action);
            }
            model.dirty = true;
        }
        KeyEvent {
            code: KeyCode::Esc,
            modifiers,
            ..
        } if modifiers.is_empty() && model.file_reference_open() => {
            model.file_references.dismiss();
            model.dirty = true;
        }
        KeyEvent {
            code: KeyCode::Up,
            modifiers,
            ..
        } if modifiers.is_empty() && model.file_reference_open() => {
            model.file_references.move_selection(-1);
            model.dirty = true;
        }
        KeyEvent {
            code: KeyCode::Down,
            modifiers,
            ..
        } if modifiers.is_empty() && model.file_reference_open() => {
            model.file_references.move_selection(1);
            model.dirty = true;
        }
        // the command completion menu steals its own keys next
        // (grok: overlays/dropdowns steal Esc before any escape policy).
        // Tab accepts the highlighted command (token completion, no execute,
        // no cycle); Enter accepts + submits; Esc closes; ↑/↓/Ctrl+P/Ctrl+N
        // move the highlight without editing the input.
        KeyEvent {
            code: KeyCode::Tab,
            modifiers,
            ..
        } if modifiers.is_empty() && model.menu.is_some() => {
            command_menu_tab(textarea, model);
            model.dirty = true;
        }
        KeyEvent {
            code: KeyCode::Enter,
            modifiers,
            ..
        } if modifiers.is_empty() && model.menu.is_some() => {
            if let Some(action) = command_menu_enter(textarea, model) {
                shared.sink.lock().unwrap().push(action);
            }
        }
        KeyEvent {
            code: KeyCode::Esc,
            modifiers,
            ..
        } if modifiers.is_empty() && model.menu.is_some() => {
            model.menu = None;
            model.command_token_range = None;
            model.command_menu_inline = false;
            model.dirty = true;
        }
        KeyEvent {
            code: KeyCode::Up,
            modifiers,
            ..
        } if modifiers.is_empty() && model.menu.is_some() => {
            model.menu_move(-1);
            model.dirty = true;
        }
        KeyEvent {
            code: KeyCode::Down,
            modifiers,
            ..
        } if modifiers.is_empty() && model.menu.is_some() => {
            model.menu_move(1);
            model.dirty = true;
        }
        KeyEvent {
            code: KeyCode::Char('p'),
            modifiers: KeyModifiers::CONTROL,
            ..
        } if model.menu.is_some() => {
            model.menu_move(-1);
            model.dirty = true;
        }
        KeyEvent {
            code: KeyCode::Char('n'),
            modifiers: KeyModifiers::CONTROL,
            ..
        } if model.menu.is_some() => {
            model.menu_move(1);
            model.dirty = true;
        }
        // Tab completes the highlighted shell token. Enter stays with
        // the composer so the shell receives the draft as written.
        KeyEvent {
            code: KeyCode::Tab,
            modifiers,
            ..
        } if modifiers.is_empty() && model.shell_menu.is_some() => {
            shell_menu_tab(textarea, model);
            model.dirty = true;
        }
        KeyEvent {
            code: KeyCode::Esc,
            modifiers,
            ..
        } if modifiers.is_empty() && model.shell_menu.is_some() => {
            model.shell_menu = None;
            model.dirty = true;
        }
        KeyEvent {
            code: KeyCode::Up,
            modifiers,
            ..
        } if modifiers.is_empty() && model.shell_menu.is_some() => {
            model.shell_menu_move(-1);
            model.dirty = true;
        }
        KeyEvent {
            code: KeyCode::Down,
            modifiers,
            ..
        } if modifiers.is_empty() && model.shell_menu.is_some() => {
            model.shell_menu_move(1);
            model.dirty = true;
        }
        KeyEvent {
            code: KeyCode::Char('p'),
            modifiers: KeyModifiers::CONTROL,
            ..
        } if model.shell_menu.is_some() => {
            model.shell_menu_move(-1);
            model.dirty = true;
        }
        KeyEvent {
            code: KeyCode::Char('n'),
            modifiers: KeyModifiers::CONTROL,
            ..
        } if model.shell_menu.is_some() => {
            model.shell_menu_move(1);
            model.dirty = true;
        }
        _ => return KeyDisposition::Pass,
    }
    KeyDisposition::Consumed
}
