//! Chat TUI: small live viewport at the bottom
//! (xai-ratatui-textarea input + one-line agent status) + native scrollback via
//! `xai-ratatui-inline` `insert_before`.
//!
//! Red-line compliance:
//! - **no `emit_to_scrollback` / `resize_purge_rerender`** — committed blocks are
//!   printed exactly once into the terminal's native scrollback via `insert_before`
//! - **committed frontier** — assistant content commits to scrollback only on
//!   `assistant_message` settle; until then it stays in the live region
//! - **terminal restore on all exit paths** — raw mode / bracketed paste /
//!   cursor are restored by an RAII guard that runs on quit, dispose, error and
//!   thread exit;
//! unknown event kinds are displayed, never silently dropped.
//!
//! # Payload semantics (contract with the plugin builder)
//!
//! `assistant_chunk` payload is the **current full text projection** of the live
//! assistant block (replace semantics, not incremental append). This is what
//! makes delta coalescing (latest-wins) lossless: the TUI only ever needs the
//! newest partial frame, and the `assistant_message` settle carries the final
//! authoritative content.

pub use crate::blocks::{
    CommandDesc, CommandMenu, MenuEntry, MenuEntryKind, MenuScope, SHELL_COMPLETION_CAP,
    ShellBlock, ShellCandidate, ShellCandidateKind, ShellMenu, SkillDesc,
};
pub(crate) use crate::render::frame::brand_hero_lines;
pub use crate::render::frame::{
    fit_picker_lines, picker_visible_window, render_composer_block, render_config_picker_overlay,
    render_frame, render_fullscreen_frame, render_fullscreen_scrollbar, render_jump_picker_overlay,
    render_resume_picker_overlay, render_rewind_picker_overlay, render_settings_picker_overlay,
    render_shortcuts_overlay, viewer_modal_size,
};
pub(crate) use crate::render::tool::{
    ToolDisplay, ToolFacts, ToolTarget, default_tool_display, presented_document, tool_call_line,
    tool_card, tool_view_is_aggregatable, tool_view_is_expandable,
};
pub use crate::status::{
    StatusSnapshot, ThinkingDefault, VisibilityConfig, VisibilityKind, default_status_items,
};
pub use crate::terminal::kitty::{
    KITTY_SCREEN_ALT, KITTY_SCREEN_PRIMARY, KittyCaptureSink, kitty_capture_install,
    kitty_capture_pushed_screens, kitty_capture_remove, kitty_primary_handshake, restore_terminal,
};

/// Fullscreen layouts at or below this height drop the chrome rows (header and
/// the persistent shortcuts bar). The card renderer reads the same rule so a
/// card can keep the global Ctrl+C segment when no bar can show it.
pub(crate) const CHROME_FREE_MAX_HEIGHT: u16 = 16;

/// composer image preflight (grok min-side semantics + DSH admission
/// limits): the TUI rejects early with a visible notice; the DSH attachments
/// admission remains the authoritative gate for whatever reaches it. The byte
/// and count caps are RUNTIME values carried by the `chat_start` DTO
/// (`imageLimits`, read from the host's attachment store defaults — 0.1.5-rc.1
/// `dsh-attachment-local` composes at 20 MiB / 20 images, not the stale
/// 3.5 MiB snapshot); the constants below are only the fallback for an absent
/// DTO, and they match the store defaults so an absent DTO is never stricter
/// than the host gate.
const MIN_IMAGE_SIDE_PX: u32 = 8;
const DEFAULT_IMAGE_MAX_BYTES: usize = 20 * 1024 * 1024; // 20 MiB (dsh-attachment-local default).

/// Debug-able newtype over the clipboard trait object (`dyn ClipboardSource`
/// has no Debug bound; the handle identity is all the log needs).
pub struct ClipboardSourceHandle(pub Arc<dyn crate::clipboard::ClipboardSource>);

struct FixedSizeBackend<B> {
    inner: B,
    size: Size,
}

impl<B: Backend> FixedSizeBackend<B> {
    fn new(inner: B, cols: u16, rows: u16) -> Self {
        Self {
            inner,
            size: Size::new(cols, rows),
        }
    }
}

impl<B: Backend> Backend for FixedSizeBackend<B> {
    type Error = B::Error;

    fn draw<'a, I>(&mut self, content: I) -> Result<(), Self::Error>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        self.inner.draw(content)
    }
    fn hide_cursor(&mut self) -> Result<(), Self::Error> {
        self.inner.hide_cursor()
    }
    fn show_cursor(&mut self) -> Result<(), Self::Error> {
        self.inner.show_cursor()
    }
    fn get_cursor_position(&mut self) -> Result<Position, Self::Error> {
        // Headless: never query the terminal for a cursor-position report
        // (xai-ratatui-inline's compute_inline_size does this on every viewport
        // resize; on a non-tty the DSR read fails with EPERM under the sandbox).
        Ok(Position::ORIGIN)
    }
    fn set_cursor_position<P: Into<Position>>(&mut self, position: P) -> Result<(), Self::Error> {
        self.inner.set_cursor_position(position)
    }
    fn clear(&mut self) -> Result<(), Self::Error> {
        self.inner.clear()
    }
    fn clear_region(&mut self, clear_type: ClearType) -> Result<(), Self::Error> {
        self.inner.clear_region(clear_type)
    }
    fn size(&self) -> Result<Size, Self::Error> {
        Ok(self.size)
    }
    fn window_size(&mut self) -> Result<WindowSize, Self::Error> {
        Ok(WindowSize {
            columns_rows: self.size,
            pixels: Size::new(0, 0),
        })
    }
    fn flush(&mut self) -> Result<(), Self::Error> {
        Backend::flush(&mut self.inner)
    }

    #[cfg(feature = "scrolling-regions")]
    fn scroll_region_up(
        &mut self,
        region: std::ops::Range<u16>,
        n: u16,
    ) -> Result<(), Self::Error> {
        self.inner.scroll_region_up(region, n)
    }

    #[cfg(feature = "scrolling-regions")]
    fn scroll_region_down(
        &mut self,
        region: std::ops::Range<u16>,
        n: u16,
    ) -> Result<(), Self::Error> {
        self.inner.scroll_region_down(region, n)
    }
}

impl<B: Backend + std::io::Write> std::io::Write for FixedSizeBackend<B> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.inner.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        std::io::Write::flush(&mut self.inner)
    }
}






/// Replay accepted startup typeahead before the terminal has drawn its first frame.
pub fn handle_key(
    key: &KeyEvent,
    shared: &SharedState,
    textarea: &mut TextArea,
    model: &mut TimelineModel,
) {
    if !forward_terminal_key(key, shared, model) && !model.sheet.runtime.transition_tail(key) {
        handle_routed_key(model.keyboard_surface(), key, shared, textarea, model);
    }
}

fn forward_terminal_key(key: &KeyEvent, shared: &SharedState, model: &mut TimelineModel) -> bool {
    if model.side_chat.is_open() {
        if let Some(generation) = model.generation {
            model.side_chat.key(key, generation, shared);
        }
        return true;
    }
    if (side_chat::toggle_key(key)
        || (key.code == KeyCode::Right && key.modifiers == KeyModifiers::ALT))
        && key.kind == crossterm::event::KeyEventKind::Press
        && composer_owns_text_input(model)
        && !(model.menu_open() && model.command_menu_focused)
        && model.keyboard_surface() == ui_runtime::UiSurface::Workspace
        && let (Some(id), Some(generation)) = (&model.session_id, model.generation)
    {
        shared
            .sink
            .lock()
            .unwrap()
            .push(side_chat::action("side-open", id, generation));
        return true;
    }
    if model.user_terminal.is_open() {
        if let Some(action) = model.user_terminal.key(key) {
            shared.sink.lock().unwrap().push(action);
        }
        return true;
    }
    false
}

fn handle_live_key(
    key: &KeyEvent,
    shared: &SharedState,
    textarea: &mut TextArea,
    model: &mut TimelineModel,
) {
    if forward_terminal_key(key, shared, model) {
        model.dirty = true;
        return;
    }
    let route = if input::is_quit_key(key) {
        Some((ui_runtime::UiSurface::Workspace, *key))
    } else {
        model.sheet.runtime.key(*key)
    };
    if let Some((surface, key)) = route {
        handle_routed_key(surface, &key, shared, textarea, model);
        model.dirty = true;
    }
}

fn handle_routed_key(
    surface: ui_runtime::UiSurface,
    key: &KeyEvent,
    shared: &SharedState,
    textarea: &mut TextArea,
    model: &mut TimelineModel,
) {
    if key.kind == crossterm::event::KeyEventKind::Release {
        return;
    }
    if model.queue_editing().is_some() {
        // a queued row being edited is never a command
        // surface. Close any popup that may have survived a snapshot/paste so
        // its Enter arm cannot run a slash/shell command before the edit arm.
        model.close_composer_menus();
    }
    model.consume_switch_draft_restore(textarea);
    model.consume_text_submit_restore(textarea);
    // 悬停摘要只在鼠标停留期间存在：任何键盘输入都恢复常规底部提示条，
    // 输入/模态行为不因一次悬停而被替换文案。
    model.clear_status_hover();
    // (grok): a pending confirmation arm is cleared by any other key or by
    // its timeout; only the same chord inside the window confirms.
    if !is_quit_key(key) {
        model.quit_confirm_armed = None;
    }
    if model.resume_pending && !is_quit_key(key) {
        return;
    }
    // between the Enter on a `takesOverInput` command
    // and the owning surface's control event, the whole key sequence is
    // buffered — not just printable characters. Backspace/Enter/navigation
    // otherwise bypass the handoff and either edit the wrong composer or
    // dispatch a second action. Quit remains live as the global escape hatch.
    // The sequence resolves via `consume_pending_input_ownership` (frame top)
    // or the resume-picker search flush.
    if (key.code == KeyCode::Esc || input::is_ctrl_c(key)) && model.resume_loading.take().is_some()
    {
        model.dirty = true;
    }
    if model.pending_ownership_alive() && !is_quit_key(key) {
        model.buffer_pending_key(key);
        return;
    }
    let had_overlay = model.quit_blocked();
    let previous_hint = had_overlay.then(|| model.command_hint.clone()).flatten();
    let feedback = input::watch_feedback(model, surface);
    let edits = feedback.as_ref().map(|_| {
        (
            textarea.text().to_owned(),
            textarea.cursor(),
            textarea.selection_range(),
            textarea.elements().len(),
            shared.sink.lock().unwrap().stats(),
        )
    });
    let caret = (textarea.cursor(), textarea.selection_range());
    let effect = input::dispatch_chat_key(surface, key, shared, textarea, model);
    if caret != (textarea.cursor(), textarea.selection_range()) {
        model.caret_revision = model.caret_revision.wrapping_add(1);
    }
    model.close_history_if_edited(textarea);
    if let (Some((shown, changed)), Some((text, caret, selection, elements, sent))) =
        (feedback, edits)
        && (effect == input::KeyDisposition::Applied
            || changed(model)
            || text != textarea.text()
            || caret != textarea.cursor()
            || selection != textarea.selection_range()
            || elements != textarea.elements().len()
            || sent != shared.sink.lock().unwrap().stats())
    {
        model.dismiss_toast_after(Some(shown));
    }
    if had_overlay && !model.quit_blocked() && model.command_hint == previous_hint {
        model.command_hint = None;
    }
    if composer_owns_text_input(model)
        && let Some(action) = model.update_file_reference(textarea)
    {
        shared.sink.lock().unwrap().push(action);
    }
}


mod composer_references;
mod input;
pub use crate::tui::input::*;
pub use crate::tui::model::*;
pub use crate::tui::paste::*;
pub use crate::tui::pickers::*;
pub use crate::tui::runtime::*;
pub use crate::tui::shell::*;
pub use crate::tui::submission_recovery::{DraftRestore, PendingImageSubmit, PendingShellSubmit};
pub use crate::tui::widgets::*;

pub(crate) use crate::tui::prelude::*;

pub(crate) mod diagnostics;
pub mod history_cache;
pub(crate) mod modal_sheet;
mod page_actions;
pub(crate) mod session_delete;
pub(crate) mod workspace;
pub use session_delete::DeleteDecision;
pub use workspace::{DirectoryState, WorkspaceDirectory, WorkspaceSnapshot};
mod model;
/// 曾在 ↑ 历史回看激活期间把 composer 冻结在 1 编辑行
/// （Grok `desired_height_frozen_during_history_browse` 同门：逐条踩到不同
/// 高度的条目不得逐键重排布局）。
/// （supersede）：冻结视口把多行历史条目裁成一行，
/// 「↑ 回填即完整呈现」不成立 —— 合同要求回填内容与发送时一致
/// （多行完整可见）。dsh 的 browse 无 Grok 的历史面板（冻结主要护的是
/// 面板布局），解除冻结改为内容驱动高度（desired_height clamp 到
/// max_rows）；步进时的逐条重排是条目切换的可见反馈，Grok 冻结设计记录
/// 在案，若要兼得需「冻结在开场条目高度」的后续决策。
mod paste;
mod paste_path;
mod pickers;
mod plan_goal_status;
pub(crate) mod plan_review;
mod prelude;
mod runtime;
pub mod selection;
pub(crate) mod sheet_controller;
mod shell;
mod submission_recovery;
mod team;
pub(crate) use team::TeamPanel;
mod side_chat;
mod terminal_copy;
mod timeline;
pub(crate) mod ui_runtime;
mod user_terminal;
pub(crate) mod widgets;

#[cfg(test)]
mod tests;
