//! `PresentationModel` 的 input 相关方法（从 `fullscreen.rs` 的 `impl` 移出；子模块可直接访问私有字段）。

use super::*;
use crate::tui::sheet_controller::{DocDialogAction, DocDialogController};

impl PresentationModel {
    pub(super) fn prefer_selected_fold(&self) -> bool {
        self.selected_change()
            || ((self.is_default_preset() || self.is_verbose_preset())
                && self
                    .selected_id
                    .and_then(|id| self.source_node(id))
                    .is_some_and(|n| n.foldable && !n.patch_rows.is_empty()))
    }

    /// Handle only Fullscreen-owned keys. The caller keeps blocking surfaces,
    /// config picker and completion ahead of this method.
    pub fn handle_key(&mut self, key: &KeyEvent) -> bool {
        // Any keyboard action can move rows under a stationary pointer.
        self.completion_hover = None;
        if self.viewer.is_some() {
            self.handle_reader_key(key);
            return true;
        }
        if key.code == KeyCode::Tab && key.modifiers.is_empty() {
            self.toggle_focus();
            return true;
        }
        // （grok docs 03:48-51）：Composer 焦点下 PageUp/
        // PageDown 平移 viewport —— 「also scroll the conversation while the
        // ordinary prompt is focused, without moving focus or changing the
        // draft」。与 Timeline 焦点 `page` 同一视口语义（follow=false 进入
        // 阅读态、锚释放；跟随恢复仍走 Tab→G/End 既有路径），键位路径独立：
        // 焦点与草稿零改动、选择不移动（Timeline page 既有合同）。Grok 的
        // Ctrl+J/K 行滚与 Ctrl+U/D 半页仅登记在 scrollback 焦点域（docs 03:
        // 41-44），composer 焦点域按原文只放行 PageUp/PageDown。Minimal 不进
        // 本函数（滚动键不归 TUI 的 settle-commit 决策不变）。
        if self.focus == FullscreenFocus::Composer && key.modifiers.is_empty() {
            match key.code {
                KeyCode::PageUp => {
                    self.page(-1);
                    return true;
                }
                KeyCode::PageDown => {
                    self.page(1);
                    return true;
                }
                _ => {}
            }
        }
        if self.focus != FullscreenFocus::Timeline {
            return false;
        }
        match key.code {
            KeyCode::Up => self.move_selection(-1),
            KeyCode::Down => self.move_selection(1),
            KeyCode::PageUp => self.page(-1),
            KeyCode::PageDown => self.page(1),
            KeyCode::Left => self.set_selected_fold(true),
            KeyCode::Right => self.set_selected_fold(false),
            KeyCode::Char('e') if key.modifiers.is_empty() => {
                if self.prefer_selected_fold() || !self.toggle_completion_usage() {
                    self.toggle_selected_fold();
                }
            }
            KeyCode::Char('e') if key.modifiers == KeyModifiers::CONTROL => {
                if self.selected_error().is_some() {
                    self.open_selected_or_latest_error_reader();
                } else {
                    self.toggle_all_thinking();
                }
            }
            KeyCode::Enter => {
                if self.selected_change() {
                    self.toggle_selected_fold();
                } else if self.selected_is_group() {
                    if self.is_default_preset() {
                        self.toggle_selected_fold();
                    } else {
                        self.set_selected_fold(false);
                    }
                } else {
                    self.open_viewer();
                }
            }
            KeyCode::End if key.modifiers.is_empty() => self.jump_end(),
            KeyCode::Char('G')
                if key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT =>
            {
                self.jump_end()
            }
            // 回合导航（Grok 轮跳）：⇧H = 上一回合组头、⇧L = 下一
            // 回合组头。落点选择/阅读语义见 `jump_turn`；crossterm 的 SHIFT
            // 解析与 `G` 同款（大写字符恒伴 SHIFT）。小写 h/l 不进本臂 —— 回
            // 流白名单按普通字母回流 Composer（§6.5 规则①不变）。
            KeyCode::Char('H')
                if key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT =>
            {
                self.jump_turn(-1)
            }
            KeyCode::Char('L')
                if key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT =>
            {
                self.jump_turn(1)
            }
            _ => return false,
        }
        true
    }

    pub(crate) fn handle_reader_key(&mut self, key: &KeyEvent) -> bool {
        self.completion_hover = None;
        let Some(reader) = &mut self.viewer else {
            return false;
        };
        if !reader.search_input_open()
            && match DocDialogController::handle_key(key, false) {
                DocDialogAction::Back => !reader.search_active(),
                DocDialogAction::Quit => true,
                DocDialogAction::Confirm => key.modifiers.is_empty() && reader.detached,
                _ => false,
            }
        {
            self.close_viewer();
            return true;
        }
        reader.handle_key(key)
    }

    pub(crate) fn handle_reader_mouse(&mut self, mouse: MouseEvent) -> bool {
        match mouse.kind {
            MouseEventKind::ScrollUp => self.viewer_scroll(-3),
            MouseEventKind::ScrollDown => self.viewer_scroll(3),
            MouseEventKind::Down(MouseButton::Left) => {
                let body = self.reader_body_rect();
                if body.contains(ratatui::layout::Position::new(mouse.column, mouse.row))
                    && let Some(reader) = self.viewer.as_mut().filter(|r| r.is_summary())
                {
                    let x = usize::from(mouse.column - body.x);
                    let y = mouse.row - body.y;
                    if y == 0 && x < reader.back_width() {
                        self.close_viewer();
                        return true;
                    }
                    if y == 1 && body.height >= 4 && !reader.empty_summary() {
                        return reader.click_search(x);
                    }
                }
                self.select_reader_block_at(mouse.column, mouse.row)
            }
            _ => false,
        }
    }

    /// keep the completion hover honest for pointer motion that
    /// the runtime routes away from the timeline (composer, modals, outside
    /// the pane). Called for every `Moved` event before routing; only the
    /// painted usage band may retain the hover.
    pub fn update_completion_hover(&mut self, mouse: &MouseEvent) -> bool {
        // Only motion can establish or clear a hover. Wheel/click/drag must
        // fall through to `handle_mouse`, even while a hover is active.
        if mouse.kind != MouseEventKind::Moved {
            return false;
        }
        let Some(rect) = self.timeline_rect else {
            self.completion_hover = None;
            return false;
        };
        if self.viewer.is_some()
            || mouse.column < rect.x
            || mouse.column >= rect.right()
            || mouse.row < rect.y
            || mouse.row >= rect.bottom()
        {
            self.completion_hover = None;
            return false;
        }
        let rel_col = mouse.column.saturating_sub(rect.x) as usize;
        let rel_row = mouse.row.saturating_sub(rect.y) as usize;
        let hit = self
            .last_row_completion_usage
            .get(rel_row)
            .copied()
            .flatten()
            .filter(|(_, start, end)| rel_col >= *start && rel_col < *end)
            .map(|(node_id, _, _)| node_id);
        self.completion_hover = hit;
        hit.is_some()
    }

    /// Drop the completion hover explicitly (modal/重要状态/切换).
    pub fn clear_completion_hover(&mut self) {
        self.completion_hover = None;
    }

    fn toggle_patch_file(&mut self, id: u64, row: usize, col: usize) -> Option<()> {
        let idx = *self.entry_index.get(&id)?;
        let entry = &self.entries[idx];
        let card = self.patch_layout(entry, self.last_width.into())?;
        let offset = self.last_row_node_offsets.get(row).copied().flatten()?;
        let gap = usize::from(entry.gap_before);
        let line = offset.checked_sub(gap)?;
        let col = col.checked_sub(usize::from(SELECTION_GUTTER) + entry.branch_width())?;
        let file = card.hit(line, col)?;
        let painted = self.last_row_texts.get(row)?;
        if !painted.contains(&card.lines[line].to_string()) {
            return None;
        }
        let node = self.node_mut(id)?;
        node.patch_open = (node.patch_open != Some(file)).then_some(file);
        node.version += 1;
        self.invalidate(id);
        self.selected_id = Some(id);
        self.focus = FullscreenFocus::Timeline;
        self.follow = false;
        let next = self.patch_layout(&self.entries[idx], self.last_width.into())?;
        self.anchor = Some(StableAnchor {
            node_id: id,
            row_offset: gap + next.file_start(file).unwrap_or(0),
            viewport_offset: row.saturating_sub(line - card.file_start(file)?),
        });
        Some(())
    }

    pub(crate) fn read_chrome(&self, p: ratatui::layout::Position) -> bool {
        let Some(rect) = self.timeline_rect.filter(|rect| rect.contains(p)) else {
            return false;
        };
        if let Some(rail) = &self.last_rail {
            return rail.contains(p.x - rect.x, p.y - rect.y);
        }
        self.scrollbar_drag
            || (self.last_total_rows > usize::from(self.last_height)
                && p.x >= rect.right().saturating_sub(2))
    }

    pub fn read_click(
        &mut self,
        click: crate::tui::selection::Click,
        pos: Option<ratatui::layout::Position>,
        area: Rect,
    ) {
        use crate::tui::selection::{Click, Control};
        let id = match click {
            Click::Text(id)
            | Click::Prompt(id)
            | Click::Tool(id)
            | Click::Control { block: id, .. } => id,
        };
        if let Some(pos) = pos {
            let row = usize::from(pos.y - area.y);
            if let Click::Control {
                action: Control::Usage,
                ..
            } = click
            {
                if let Some(node) = self.node_mut(id)
                    && node.turn_usage.is_some()
                {
                    node.usage_expanded = !node.usage_expanded;
                    node.version += 1;
                    self.invalidate(id);
                }
                return;
            }
            if self.last_row_ids.get(row).copied().flatten() != Some(id) {
                return;
            }
            match click {
                Click::Control {
                    action: Control::Sticky,
                    ..
                } => {
                    self.jump_to_prompt_node(id);
                    return;
                }
                Click::Control {
                    action: Control::Patch(_),
                    ..
                } => {
                    self.toggle_patch_file(id, row, usize::from(pos.x - area.x));
                    return;
                }
                _ => (),
            }
            self.follow = false;
            self.anchor = Some(StableAnchor {
                node_id: id,
                row_offset: self.last_row_node_offsets[row].unwrap_or(0),
                viewport_offset: row,
            });
        }
        self.selected_id = Some(id);
        self.focus = FullscreenFocus::Timeline;
        match click {
            Click::Control {
                action: Control::Summary,
                ..
            } => self.open_viewer(),
            Click::Tool(_) if pos.is_none() => self.open_viewer(),
            Click::Control {
                action: Control::Fold,
                ..
            } => self.toggle_selected_fold(),
            Click::Prompt(_) if pos.is_none() => self.toggle_selected_fold(),
            _ => (),
        }
    }

    pub fn handle_mouse(&mut self, mouse: MouseEvent) -> bool {
        // thumb drag disarms on any left-button release, even one that
        // lands outside the timeline rect (the early return below would
        // otherwise strand the armed state).
        if mouse.kind == MouseEventKind::Up(MouseButton::Left) {
            self.scrollbar_drag = false;
        }
        // The active reader owns mouse input before any Timeline-only rect
        // guard: Minimal's detached reader has no timeline_rect but does have
        // its own painted modal rect. It consumes every mouse event so hidden
        // underlay surfaces never receive a pointer event.
        if self.viewer.is_some() {
            self.handle_reader_mouse(mouse);
            return true;
        }
        let Some(rect) = self.timeline_rect else {
            return false;
        };
        if mouse.column < rect.x
            || mouse.column >= rect.right()
            || mouse.row < rect.y
            || mouse.row >= rect.bottom()
        {
            return false;
        }
        // the two-column rail replaces the scrollbar while visible.
        // Renderer and hit-test share `last_rail` geometry.
        if let Some(rail) = self.last_rail.clone() {
            let rel_col = mouse.column.saturating_sub(rect.x);
            let rel_row = mouse.row.saturating_sub(rect.y);
            let hit = rail.hit(rel_col, rel_row);
            if mouse.kind == MouseEventKind::Moved {
                if self.last_rail_hover != hit {
                    self.last_rail_hover = hit;
                    self.hover_preview = match hit {
                        Some(TimelineRailHit::Tick(turn)) => {
                            self.turn_label(turn).map(|label| (turn, label))
                        }
                        _ => None,
                    };
                }
                if hit.is_some() || rail.contains(rel_col, rel_row) {
                    return true;
                }
            }
            if rail.contains(rel_col, rel_row) {
                match mouse.kind {
                    MouseEventKind::Down(MouseButton::Left) => {
                        let target = match hit {
                            Some(TimelineRailHit::Tick(turn)) => Some(turn),
                            Some(TimelineRailHit::Up) => rail.up_target,
                            Some(TimelineRailHit::Down) => rail.down_target,
                            None => None,
                        };
                        if let Some(turn) = target {
                            self.jump_to_turn_number(turn);
                            self.focus = FullscreenFocus::Timeline;
                        }
                        return true;
                    }
                    MouseEventKind::Drag(MouseButton::Left)
                    | MouseEventKind::Up(MouseButton::Left) => return true,
                    _ => {}
                }
            }
        }
        // 右缘滚动条命中（Grok `scrollbar_grab_zone`：轨道列 + 相邻
        // 一列的容差带 —— 贴边滚动条常常被按到相邻内容列上）。Down 在命中带
        // 内点击跳转并武装拖动；拖动中 Drag 持续映射；松开（上方）解除。
        // 滚动条是纯视口器件：跳转不清折叠、不动草稿。
        if self.last_rail.is_none() && mouse.column + 1 >= rect.right().saturating_sub(1) {
            let state = ScrollbarState {
                top: self.scroll_top,
                viewport: self.last_height as usize,
                total: self.last_total_rows,
            };
            if state.total > state.viewport {
                let track = rect.height as usize;
                let cell = (mouse.row - rect.y) as usize;
                match mouse.kind {
                    MouseEventKind::Down(MouseButton::Left) => {
                        self.scroll_to_row(state.click_offset(cell, track));
                        self.scrollbar_drag = true;
                        return true;
                    }
                    MouseEventKind::Drag(MouseButton::Left) if self.scrollbar_drag => {
                        self.scroll_to_row(state.click_offset(cell, track));
                        return true;
                    }
                    _ => {}
                }
            }
        }
        match mouse.kind {
            // 滚轮步长 = 每 tick 3 行（Grok
            // input/mouse.rs:57 `DEFAULT_WHEEL_LINES_PER_TICK: u16 = 3`；
            // 终端滚轮事件无幅度语义，Grok 的 trackpad 分数累计/Auto 探测
            // 无对应输入形态，dsh 固定 wheel 档即其对齐点）。
            MouseEventKind::ScrollUp => {
                self.follow = false;
                self.scroll_top = self.scroll_top.saturating_sub(3);
                self.manual_scroll_pending = true;
                self.anchor = None;
                if let Some(id) = self
                    .last_row_ids
                    .iter()
                    .zip(&self.last_row_sticky)
                    .find_map(|(id, sticky)| (!sticky).then_some(*id).flatten())
                {
                    self.selected_id = Some(id);
                }
                true
            }
            MouseEventKind::ScrollDown => {
                if self.scroll_top + self.last_height as usize >= self.last_total_rows {
                    self.jump_end();
                    return true;
                }
                self.follow = false;
                self.scroll_top = self.scroll_top.saturating_add(3);
                self.manual_scroll_pending = true;
                self.anchor = None;
                if let Some(id) = self
                    .last_row_ids
                    .iter()
                    .zip(&self.last_row_sticky)
                    .skip(3)
                    .find_map(|(id, sticky)| (!sticky).then_some(*id).flatten())
                {
                    self.selected_id = Some(id);
                }
                true
            }
            _ => false,
        }
    }

    pub fn set_timeline_rect(&mut self, rect: Option<Rect>) {
        self.timeline_rect = rect;
    }

    pub(crate) fn set_reader_layout(&mut self, layout: crate::render::sheet::SheetFrameLayout) {
        self.reader_modal = Some(layout);
    }

    /// 渲染几何读面（查看器可视范围复制与渲染共用同
    /// 一尺寸）。None = 尚未渲染过（理论不可达：viewer 只能从已渲染的
    /// Timeline 打开）。
    pub fn timeline_rect(&self) -> Option<Rect> {
        self.timeline_rect
    }

    /// 查看器**自身**的内容尺寸（正文内区 宽×高），渲染、可视范围复制
    /// （`viewer_modal_size`）与翻页步长共用同一几何 —— 三处各算一份就会
    /// 漂移。未渲染过时退回 80×24 的保守窗口（与 `viewer_modal_size` 同
    /// 回退值）。
    /// Actual reader modal rect published by the last paint. Tests and mouse
    /// routing read this same geometry; callers must not invent a Timeline rect
    /// for the Minimal detached reader.
    pub fn viewer_modal_rect(&self) -> Option<Rect> {
        self.reader_modal.as_ref().map(|layout| layout.panel)
    }

    pub(crate) fn reader_copy_at(&self, column: u16, row: u16) -> Option<bool> {
        let body = self.reader_body_rect();
        if !body.contains(ratatui::layout::Position::new(column, row)) {
            return None;
        }
        self.viewer
            .as_ref()?
            .copy_at(usize::from(column - body.x), usize::from(row - body.y))
    }

    pub(crate) fn select_reader_block_at(&mut self, column: u16, row: u16) -> bool {
        let body = self.reader_body_rect();
        body.contains(ratatui::layout::Position::new(column, row))
            && self.viewer_click_content_row(usize::from(row - body.y))
    }

    pub(crate) fn reader_body_rect(&self) -> Rect {
        self.reader_modal.as_ref().map_or_else(
            || {
                crate::render::sheet::DocDialog::reader_layout(
                    self.timeline_rect.unwrap_or(Rect::new(0, 0, 80, 24)),
                )
                .body
            },
            |layout| layout.body,
        )
    }

    pub fn viewer_content_size(&self) -> (usize, usize) {
        let body = self.reader_body_rect();
        (body.width.max(2) as usize, body.height.max(1) as usize)
    }
}
