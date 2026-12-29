//! Timeline 手势、`@` token 原子编辑与最终 surface 兜底。

use super::*;

/// Fullscreen Timeline 的手势：contextual fork、`y/Y` 复制、`c` 元数据
/// 复制、以及白名单外的可打印字符回流 Composer。位于所有面板/菜单/卡
/// 之后，Composer 焦点下不会到达这里。
pub(super) fn handle_timeline_gestures(
    key: &KeyEvent,
    shared: &SharedState,
    textarea: &mut TextArea,
    model: &mut TimelineModel,
) -> KeyDisposition {
    match *key {
        KeyEvent {
            code: KeyCode::Char('r'),
            modifiers: KeyModifiers::ALT,
            ..
        } if model.screen_mode() == ScreenMode::Minimal
            && model.presentation().viewer().is_none() =>
        {
            model.presentation_mut().open_latest_message_reader();
            model.dirty = true;
        }
        KeyEvent {
            code: KeyCode::Char('r'),
            modifiers: KeyModifiers::ALT,
            ..
        } if (model.fullscreen_focus() == FullscreenFocus::Timeline
            || model.presentation().viewer().is_some()) =>
        {
            if key.kind == KeyEventKind::Press {
                model.quote_focused(textarea);
            }
        }
        _ if model.screen_mode() == ScreenMode::Fullscreen
            && model.fullscreen_focus() == FullscreenFocus::Timeline
            && model.presentation().viewer().is_none()
            && model.terminal_env().orca
            && let Some(path) = model.presentation().selected_actionable_file()
            && let Some(action) = crate::diff_picker::file_action(key, path, None) =>
        {
            shared.sink.lock().unwrap().push(action);
        }
        // Timeline contextual Fork — when a completed turn row is
        // selected in Timeline focus, `f` emits `pply` with that
        // turn's boundary seq. This arm is checked before the general
        // fullscreen nav arm so the key does not fall through to textarea
        // input.
        // NOTE: The guard below intentionally does NOT consume the key when
        // the screen is not Fullscreen — the arm falls through to the
        // fallback textarea input in that case.
        KeyEvent {
            code: KeyCode::Char('f'),
            modifiers,
            kind: KeyEventKind::Press,
            ..
        } if modifiers.is_empty()
            && model.screen_mode() == ScreenMode::Fullscreen
            && model.fullscreen().fork_selected_turn().is_some() =>
        {
            if let Some(boundary) = model.fullscreen().fork_selected_turn() {
                let mut action = TuiAction::fork_apply(Some(boundary));
                action.scope = Some("timeline".into());
                // pply 盖 surface identity + Rust-visible
                // projection revision；TS admission 在 freeze 前 exact 比对。
                shared
                    .sink
                    .lock()
                    .unwrap()
                    .push(stamp_branch_identity(action, model));
                // fork 转型已在 TS 同步段冻结输入，host 的
                // `input_lock` 控制在同一 JS turn 内推送 —— 这里先武装一个
                // 短命本地闩（deadline 自愈）封住 action 往返窗口：窗口内
                // Enter 不清 draft、不发 action（TS admission 拒绝时 deadline
                // 到期自动解锁，拒绝 toast 已可见）。
                model.arm_input_lock(None, Some(LOCAL_INPUT_LATCH_WINDOW.as_millis() as u64));
                model.dirty = true;
            }
        }
        // stable copy gesture in Fullscreen Timeline/Viewer. Composer owns
        // ordinary `y`; Minimal preserves native terminal selection.
        // 查看器内 `y` 升级为「可视范围」复制（WYSIWYG，
        // 与渲染同一折行路径），`Y` 复制整块；Timeline 焦点 `y` 语义不变
        // （选中词 → 选中块 → 最近 Assistant 的既有优先级）。
        _ if model.screen_mode() == ScreenMode::Fullscreen
            && (model.fullscreen_focus() == FullscreenFocus::Timeline
                || model.fullscreen().viewer().is_some())
            && let DocDialogAction::Copy { whole } =
                DocDialogController::handle_key(key, false) =>
        {
            let action = if model.fullscreen().viewer().is_some() {
                viewer_copy_action(model, whole)
            } else if whole {
                // Timeline 焦点下大写 Y 无既有语义：不截留（回流 composer）。
                None
            } else if let Some(text) = model.fullscreen().copy_text() {
                Some(TuiAction::copy(text))
            } else {
                model.show_copy_result(CommandHint::new(tr(k::COPY_NONE), HintOutcome::Warning));
                None
            };
            if let Some(action) = action {
                shared.sink.lock().unwrap().push(action);
            }
            model.dirty = true;
        }
        // Timeline 焦点 `c` —— 复制选中块元数据（标题+
        // 完整时间戳+内容）。查看器打开时 `c` 不截留（查看器只认自己的键）。
        // 本臂先于可打印回流臂（同 `f`/`y` 白名单臂位次）。
        KeyEvent {
            code: KeyCode::Char('c'),
            modifiers,
            kind: KeyEventKind::Press,
            ..
        } if modifiers.is_empty()
            && model.screen_mode() == ScreenMode::Fullscreen
            && model.fullscreen_focus() == FullscreenFocus::Timeline
            && model.fullscreen().viewer().is_none() =>
        {
            if let Some(action) = model.copy_selected_block_metadata() {
                shared.sink.lock().unwrap().push(action);
            }
            model.dirty = true;
        }
        // 规则①（方案 A，主 agent 终审）：Timeline 焦点
        // 白名单回流。单键白名单 `e`（折叠切换）/`f`（contextual
        // fork——上方臂先胜，未武装不截留）/`y`（复制，上方臂先胜）/`G`
        // （底部，含 SHIFT 形状）/`H`·`L`（回合导航 ⇧H/⇧L 轮跳，含
        // SHIFT 形状）继续落入下方 Fullscreen 臂照旧；其余可打印字符（字母/
        // 数字/标点）回流 Composer——焦点翻转 + 首字符完整入草稿（光标停其
        // 后，grok panes.rs:128-133 ActionThenForward 同款）。`Space` 仅翻转
        // 焦点不输入（显式回输入手势，panes.rs:34-50）。
        // 本臂位于全部更高环（①-⑧ + 菜单 + f/y 白名单臂）之后——高环键照旧
        // 先胜；busy/idle 同一规则（「整键静默丢弃」就此闭合）。打含
        // e/f/y 词根的句子被截留记 deliberate deviation（小写 g/h/l 无义安
        // 全，G/H/L 需 SHIFT），缓解=提示条/速查表键位命名（规则④）。
        // Composer 焦点下 H/L 不截留（本臂守卫即 Timeline 焦点）——大写
        // H/L 是正常输入字符，Grok 的全局 pane 语义在 dsh 的 §6.5 焦点合同
        // 下收窄到 Timeline 焦点域。
        KeyEvent {
            code: KeyCode::Char(ch),
            modifiers,
            ..
        } if (modifiers.is_empty() || modifiers == KeyModifiers::SHIFT)
            && !matches!(ch, 'e' | 'G' | 'H' | 'L')
            && model.screen_mode() == ScreenMode::Fullscreen
            && model.fullscreen_focus() == FullscreenFocus::Timeline
            && model.fullscreen().viewer().is_none() =>
        {
            model.fullscreen_mut().set_focus(FullscreenFocus::Composer);
            if ch != ' ' {
                model.input_composer_key(textarea, *key);
            }
            model.dirty = true;
        }
        _ => return KeyDisposition::Pass,
    }
    KeyDisposition::Consumed
}

/// `@` 引用 token 的原子编辑（Backspace/←/→ 整体跨过）。它只在 Composer
/// 拥有输入且 `@` 菜单未开时生效，因此放在 Timeline 手势之后、最终
/// surface 分派之前；token 中段/非引用仍落回普通 textarea 编辑。
pub(super) fn handle_file_reference_token_editing(
    key: &KeyEvent,
    textarea: &mut TextArea,
    model: &mut TimelineModel,
) -> KeyDisposition {
    match *key {
        // @ 引用 token 原子性（grok anchor 行为——A 类对
        // 齐「@token 整体删除/跳转」）。⌫ / ← 在 token 右缘：整体删除/整体
        // 跨过；→ 在 token 左缘（含 `@` 本位）：整体跨过。@ 补全菜单打开期
        // 间不原子（用户仍在逐字编辑 query）；token 中段/非引用 @ 一律落回
        // 普通编辑。两臂守卫 composer 键盘所有权，位于全部更高环之后。
        KeyEvent {
            code: KeyCode::Backspace,
            modifiers,
            kind: KeyEventKind::Press,
            ..
        } if modifiers.is_empty()
            && composer_owns_text_input(model)
            && !model.file_reference_open()
            && crate::file_reference::token_ending_at(textarea.text(), textarea.cursor())
                .is_some() =>
        {
            let range = crate::file_reference::token_ending_at(textarea.text(), textarea.cursor())
                .expect("guard verified adjacency");
            textarea.replace_range(range, "");
            model.sync_composer_after_edit(textarea);
            model.dirty = true;
        }
        KeyEvent {
            code: KeyCode::Left,
            modifiers,
            kind: KeyEventKind::Press,
            ..
        } if modifiers.is_empty()
            && composer_owns_text_input(model)
            && !model.file_reference_open()
            && crate::file_reference::token_ending_at(textarea.text(), textarea.cursor())
                .is_some() =>
        {
            let range = crate::file_reference::token_ending_at(textarea.text(), textarea.cursor())
                .expect("guard verified adjacency");
            textarea.set_cursor(range.start);
            model.dirty = true;
        }
        KeyEvent {
            code: KeyCode::Right,
            modifiers,
            kind: KeyEventKind::Press,
            ..
        } if modifiers.is_empty()
            && composer_owns_text_input(model)
            && !model.file_reference_open()
            && crate::file_reference::token_starting_at(textarea.text(), textarea.cursor())
                .is_some() =>
        {
            let range =
                crate::file_reference::token_starting_at(textarea.text(), textarea.cursor())
                    .expect("guard verified adjacency");
            textarea.set_cursor(range.end);
            model.dirty = true;
        }
        _ => return KeyDisposition::Pass,
    }
    KeyDisposition::Consumed
}

/// 最终 surface 分派：Fullscreen 导航（此前全部拥有者都已让位）、Minimal
/// 的 Ctrl+E/Tab no-op、以及普通 textarea 输入兜底。这是唯一保证消费的
/// 环——未匹配的键一定进入草稿或当前 surface，不会再向上泄漏。
pub(super) fn dispatch_terminal_surface(
    key: &KeyEvent,
    shared: &SharedState,
    textarea: &mut TextArea,
    model: &mut TimelineModel,
) -> bool {
    match *key {
        // Let the explicit quit commands submit with timeline focus.
        KeyEvent {
            code: KeyCode::Enter,
            modifiers,
            ..
        } if modifiers.is_empty()
            && model.screen_mode() == ScreenMode::Fullscreen
            && model.fullscreen_focus() == FullscreenFocus::Timeline
            && model.fullscreen().viewer().is_none()
            && matches!(textarea.text().trim(), "/exit" | "/quit") =>
        {
            model.fullscreen_mut().set_focus(FullscreenFocus::Composer);
            if let Some(action) = composer_submit_action(textarea, model) {
                shared.sink.lock().unwrap().push(action);
            }
            model.dirty = true;
            true
        }
        // Fullscreen owns navigation only after blocking surfaces and the
        // command menu. Composer keystrokes remain ordinary textarea input;
        // Timeline focus never edits the hidden composer.
        _ if model.screen_mode() == ScreenMode::Fullscreen
            || model.presentation().viewer().is_some() =>
        {
            let handled = model.fullscreen_mut().handle_key(key);
            if !handled && composer_owns_text_input(model) {
                model.input_composer_key(textarea, *key);
            }
            model.dirty = true;
            handled
        }
        // Minimal keeps native selection/scrollback. Ctrl+E uses the same
        // append-only full-reprint contract as `/expand`; it never pretends to
        // mutate an already committed terminal block in place.
        KeyEvent {
            code: KeyCode::Char('e'),
            modifiers: KeyModifiers::CONTROL,
            ..
        } => {
            if textarea.cursor() < textarea.text().len() && composer_owns_text_input(model) {
                model.input_composer_key(textarea, *key);
            } else {
                model.request_expand();
            }
            true
        }
        KeyEvent {
            code: KeyCode::Tab,
            modifiers,
            ..
        } if modifiers.is_empty() => false,
        // Scroll keys are NOT TUI-owned (settle-commit decision):
        // committed content lives in the terminal's native scrollback and is
        // read with the terminal's own wheel; the live region only holds
        // streaming content and follows the newest rows. ↑/↓/PageUp/PageDown
        // fall through to the textarea (plain input behavior) — the only
        // exception is the open command completion menu, which owns ↑/↓
        // (handled above) so it can move the highlight.
        _ => {
            model.input_composer_key(textarea, *key);
            false
        }
    }
}
