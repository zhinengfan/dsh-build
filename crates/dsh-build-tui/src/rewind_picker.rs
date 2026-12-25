//! `/rewind` rewind picker —— 就地浮层状态机。
//!
//! 控制事件 `rewind_picker` 打开；payload 为 TS 折出的已完成 turn 表
//! （completed turns only，`boundary` = 该 turn `turn/end` 的 inclusive 源
//! seq）。无「整个会话」行 —— 每行都是一条已完成 turn。
//!
//! 确认步：Enter 先进入**确认相**（Grok
//! `RewindPhase::Confirm` 形态，views/rewind.rs:449-512——标题
//! `Rewind conversation to "…"?` + y/n radio 行、↑↓/Enter/y/n 键位、Esc 取
//! 消），确认相内 `y`/Enter 才 emit `rewind-apply`。Grok 的第三项「Yes, and
//! don't ask again」需要持久化设置面（settings registry），dsh 无对应
//! seam，收窄为两项；busy 态 CancelOffer（运行中取消并回退）同样不适用 ——
//! picker 打开守卫 `!agent_busy()` 保持，DSH 无该组合 seam，偏差记录在
//! 所属。
//!
//! 鼠标：picker 行**单击选中、双击（同一行 500ms 内）进
//! 确认相**；确认相 y/n 选项单击即生效（Grok rewind.rs:220-296 行命中 +
//! activate 的 dsh 收窄形态：不加 hover 移动，击中才响应）。命中几何由渲染
//! 层（`tui::render_rewind_picker_overlay`）折行后逐行写入
//! `TimelineModel::rewind_picker_hit`，本模块只消费命中 id。
//!
//! 本模块管理状态、按键和命中结果。`tui::render_rewind_picker_overlay` 通过
//! ListSheet 绘制选择列表，通过 DocDialog 绘制确认页。打开和关闭面板
//! 都不会写入终端历史。

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use serde_json::Value;
use std::time::{Duration, Instant};

use crate::dto::TuiAction;
use crate::i18n::{k, tr, tw};
use crate::list_input::step_selection;
use crate::tui::sheet_controller::{
    DocDialogAction, DocDialogController, ListSheetAction, ListSheetController,
};

/// 双击确认窗口（与 Timeline 选词 `WORD_SELECT_WINDOW` 同量级的独立常量；
/// 不复用以免两份合同互相牵动）。
const DOUBLE_CLICK_WINDOW: Duration = Duration::from_millis(500);

/// 非可点击行（标题 / 页脚 / 折行装饰）的命中 id。
pub const HIT_NONE: usize = usize::MAX;

/// 一条已完成的 turn 行（TS 载荷折出；`boundary` = 该 turn `turn/end` 的
/// inclusive 源 seq）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RewindTurn {
    pub turn: u64,
    pub boundary: u32,
    pub label: String,
}

/// 确认相：已选定 `boundary`，等待 y/n 二次确认。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfirmPhase {
    pub boundary: u32,
    /// 选项光标（0 = 确认回退，1 = 取消）。
    pub cursor: usize,
}

/// `/rewind` 选择器状态机。
#[derive(Debug, Clone, Default)]
pub struct RewindPicker {
    /// 光标（扁平行索引 = turn 行索引）。
    pub cursor: usize,
    /// Esc 关闭标记：true 表示本次按键后 picker 应被移除。
    pub closed: bool,
    /// 已完成 turn 行（TS 载荷折出；渲染序 = 载荷序）。
    pub turns: Vec<RewindTurn>,
    /// Durable Session Log sequence represented by the picker payload. A
    /// missing value is retained as `None` so a stale/old payload can only
    /// produce an action that TS admission rejects fail-closed.
    pub projection_revision: Option<u32>,
    /// 确认相（None = 选择相）。
    pub confirm: Option<ConfirmPhase>,
    /// 双击检测（上一次行点击的 (时刻, 行)）。
    last_click: Option<(Instant, usize)>,
}

impl RewindPicker {
    /// 从 TS 的 `rewind_picker` 控制事件 payload 解析。畸形载荷尽量降级：
    /// `turns` 缺失/非数组按空处理；仅当载荷完全非对象时返回 `None`（不开
    /// picker，不崩溃）。
    pub fn from_payload(payload: &Value) -> Option<Self> {
        let obj = payload.as_object()?;
        let mut turns = Vec::new();
        if let Some(raw) = obj.get("turns").and_then(|v| v.as_array()) {
            for item in raw {
                let Some(item) = item.as_object() else {
                    continue;
                };
                let Some(turn) = item.get("turn").and_then(|v| v.as_u64()) else {
                    continue;
                };
                let Some(boundary) = item
                    .get("boundary")
                    .and_then(|v| v.as_u64())
                    .and_then(|v| u32::try_from(v).ok())
                else {
                    continue;
                };
                let label = item
                    .get("label")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                turns.push(RewindTurn {
                    turn,
                    boundary,
                    label,
                });
            }
        }
        Some(Self {
            cursor: 0,
            closed: false,
            turns,
            projection_revision: obj
                .get("projectionRevision")
                .and_then(|value| value.as_u64())
                .and_then(|value| u32::try_from(value).ok()),
            confirm: None,
            last_click: None,
        })
    }

    /// 扁平行数 = turn 行数（无整会话行）。
    pub fn row_count(&self) -> usize {
        self.turns.len()
    }

    /// 确认相选项数（y/n）。
    const CONFIRM_OPTIONS: usize = 2;

    /// 处理一个按键。返回 `Some(TuiAction::rewind_apply)` = 确认相内二次
    /// 确认并 emit（携带该行 boundary）；Esc 关闭不 emit。其余键零消费外溢
    /// —— 上层 `handle_key` 在本臂直接吞掉（模态语义）。
    pub fn handle_key(&mut self, key: &KeyEvent) -> Option<TuiAction> {
        if key.modifiers != KeyModifiers::NONE {
            return None;
        }
        if self.confirm.is_some() {
            return self.handle_confirm_key(key);
        }
        match ListSheetController::handle_key(key, false) {
            ListSheetAction::Move(direction) if self.row_count() > 0 => {
                self.cursor = step_selection(self.cursor, direction, self.row_count(), |_| true);
                None
            }
            // Enter = 选定该行并进入确认相（不直接 emit）。
            ListSheetAction::Confirm if self.row_count() > 0 => {
                let boundary = self.turns[self.cursor].boundary;
                self.confirm = Some(ConfirmPhase {
                    boundary,
                    cursor: 0,
                });
                self.last_click = None;
                None
            }
            ListSheetAction::Back => {
                self.closed = true;
                None
            }
            _ => None,
        }
    }

    /// 确认相键位（Grok views/rewind.rs:148-160 同形收窄两项）。
    fn handle_confirm_key(&mut self, key: &KeyEvent) -> Option<TuiAction> {
        match DocDialogController::handle_key(key, false) {
            DocDialogAction::Line(direction) => {
                self.move_confirm_cursor(direction);
                None
            }
            _ if key.code == KeyCode::Char('y') && key.kind == KeyEventKind::Press => {
                self.confirm_apply()
            }
            _ if key.code == KeyCode::Char('n') => {
                self.closed = true;
                None
            }
            DocDialogAction::Confirm => {
                if self.confirm.as_ref().is_some_and(|c| c.cursor == 0) {
                    self.confirm_apply()
                } else {
                    self.closed = true;
                    None
                }
            }
            DocDialogAction::Back => {
                self.confirm = None;
                None
            }
            _ => None,
        }
    }

    fn move_confirm_cursor(&mut self, delta: isize) {
        let Some(confirm) = self.confirm.as_mut() else {
            return;
        };
        confirm.cursor = step_selection(confirm.cursor, delta, Self::CONFIRM_OPTIONS, |_| true);
    }

    /// 二次确认：emit `rewind-apply` 并关闭（Grok RewindInput::Confirm 语义）。
    fn confirm_apply(&mut self) -> Option<TuiAction> {
        let boundary = self.confirm.as_ref()?.boundary;
        self.closed = true;
        let mut action = TuiAction::rewind_apply(boundary);
        action.projection_revision = self.projection_revision;
        Some(action)
    }

    /// 命中行点击。`hit`：选择相 = turn 行索引；确认相 0/1 = y/n；
    /// `None`/越界 = 装饰行（零消费）。选择相单击选中、同窗内双击进确认相；
    /// 确认相单击即生效。
    pub fn handle_click(&mut self, hit: Option<usize>) -> Option<TuiAction> {
        let Some(hit) = hit else {
            return None;
        };
        if self.confirm.is_some() {
            let idx = hit.min(Self::CONFIRM_OPTIONS - 1);
            if let Some(confirm) = self.confirm.as_mut() {
                confirm.cursor = idx;
            }
            if idx == 0 {
                return self.confirm_apply();
            }
            self.closed = true;
            return None;
        }
        if hit >= self.turns.len() {
            return None;
        }
        let now = Instant::now();
        let double = self
            .last_click
            .is_some_and(|(at, row)| row == hit && now.duration_since(at) <= DOUBLE_CLICK_WINDOW);
        self.last_click = Some((now, hit));
        if double {
            // 双击确认 = Enter：进确认相（不直接 emit —— 确认步始终在）。
            let boundary = self.turns[hit].boundary;
            self.confirm = Some(ConfirmPhase {
                boundary,
                cursor: 0,
            });
            self.last_click = None;
            self.cursor = hit;
            return None;
        }
        self.cursor = hit;
        None
    }

    /// 渲染为浮层面板内容行（测试可直接断言；
    /// `tui::render_rewind_picker_overlay` 负责不透明底、居中与边框标题）。
    pub fn render_lines(&self) -> Vec<Line<'static>> {
        self.render_tracked_lines(usize::MAX)
            .into_iter()
            .map(|(_, line)| line)
            .collect()
    }

    /// 带命中 id 的逐**逻辑行分组**渲染（鼠标 + 视口跟随的几何事实
    /// 源）：每逻辑行经 `fit_picker_lines` 折行后成组返回（命中 id 相同；
    /// `HIT_NONE` = 标题/页脚不可点击）。`max_width == usize::MAX` 不折行。
    pub fn render_row_groups(&self, max_width: usize) -> Vec<(usize, Vec<Line<'static>>)> {
        let logical: Vec<(usize, Line<'static>)> = if self.confirm.is_some() {
            self.confirm_rows(max_width)
        } else {
            self.picking_rows(max_width)
        };
        logical
            .into_iter()
            .map(|(hit, line)| {
                let rows = if max_width == usize::MAX {
                    vec![line]
                } else {
                    crate::tui::fit_picker_lines(vec![line], max_width)
                };
                (hit, rows)
            })
            .collect()
    }

    /// 带命中 id 的逐物理行渲染（`render_row_groups` 的拍平视图）。
    pub fn render_tracked_lines(&self, max_width: usize) -> Vec<(usize, Line<'static>)> {
        self.render_row_groups(max_width)
            .into_iter()
            .flat_map(|(hit, rows)| rows.into_iter().map(move |line| (hit, line)))
            .collect()
    }

    /// 选择相行面：标题 + turn 行 + 页脚。
    fn picking_rows(&self, width: usize) -> Vec<(usize, Line<'static>)> {
        let mut out: Vec<(usize, Line<'static>)> = Vec::new();
        out.push((HIT_NONE, section(tr(k::REWIND_TITLE))));
        for (idx, turn) in self.turns.iter().enumerate() {
            let here = self.cursor == idx;
            // 行面走 i18n 键表（zh「回合 N」/en
            // 「Turn N」），不再单语硬编码。回合号按固定宽度占位，标签列
            // 因此对齐；选中行补满面板宽度。
            let text = tw!(k::REWIND_TURN_ROW,
                "marker" => crate::selection::marker(
                    here,
                    crate::theme::glyph(|g| &g.selection_bar),
                ),
                "turn" => format!("{:<3}", turn.turn),
                "label" => turn.label
            );
            let line = Line::from(Span::styled(
                text,
                Style::default().fg(if here {
                    crate::theme::palette().accent_info
                } else {
                    crate::theme::palette().text_primary
                }),
            ));
            out.push((
                idx,
                if here {
                    crate::selection::selected(line, width)
                } else {
                    line
                },
            ));
        }
        out.push((HIT_NONE, footer(tr(k::REWIND_FOOTER))));
        out
    }

    /// 确认相行面（Grok Confirm 面收窄两项）：标题 + y/n + 页脚。
    fn confirm_rows(&self, width: usize) -> Vec<(usize, Line<'static>)> {
        let mut out: Vec<(usize, Line<'static>)> = Vec::new();
        let label = self
            .turns
            .iter()
            .find(|t| Some(t.boundary) == self.confirm.as_ref().map(|c| c.boundary))
            .map(|t| t.label.clone())
            .unwrap_or_else(|| "…".to_string());
        out.push((
            HIT_NONE,
            section(&tw!(k::REWIND_CONFIRM_TITLE, "label" => label)),
        ));
        let yes_here = self.confirm.as_ref().is_some_and(|c| c.cursor == 0);
        let no_here = self.confirm.as_ref().is_some_and(|c| c.cursor == 1);
        for (hit, here, label) in [
            (0, yes_here, tr(k::REWIND_CONFIRM_YES)),
            (1, no_here, tr(k::REWIND_CONFIRM_NO)),
        ] {
            let line = Line::from(Span::styled(
                format!(
                    "{}{label}",
                    crate::selection::marker(here, crate::theme::glyph(|g| &g.selection_bar),)
                ),
                Style::default().fg(if here {
                    crate::theme::palette().accent_info
                } else {
                    crate::theme::palette().text_primary
                }),
            ));
            out.push((
                hit,
                if here {
                    crate::selection::selected(line, width)
                } else {
                    line
                },
            ));
        }
        out.push((HIT_NONE, footer(tr(k::REWIND_CONFIRM_FOOTER))));
        out
    }
}

/// 渲染层写入的命中几何（浮层内区 + 每个可视内行的命中 id）。由
/// `tui::render_rewind_picker_overlay` 每帧重建；picker 关闭时清除。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RewindPickerHit {
    /// 浮层内容内区（边框内、视口切片后）。
    pub inner: Rect,
    /// 内区第 i 行的命中 id（`HIT_NONE` = 不可点击）。
    pub rows: Vec<usize>,
}

fn section(text: &str) -> Line<'static> {
    Line::from(Span::styled(
        text.to_string(),
        Style::default()
            .fg(crate::theme::palette().gray)
            .add_modifier(Modifier::BOLD),
    ))
}

fn footer(text: &str) -> Line<'static> {
    Line::from(Span::styled(text.to_string(), crate::theme::muted()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_selected_turn_keeps_the_focus_fill_across_wraps() {
        let picker = RewindPicker::from_payload(&serde_json::json!({
            "turns": [{
                "turn": 1,
                "boundary": 5,
                "label": "这是一个非常长的回合标题，用来验证换行后的每一段仍然带有整块焦点背景而不是只剩首行"
            }]
        }))
        .expect("payload opens");
        let groups = picker.render_row_groups(24);
        let (_, rows) = groups
            .iter()
            .find(|(hit, _)| *hit == picker.cursor)
            .expect("selected turn group");
        assert!(rows.len() > 1, "the long label really wraps: {rows:?}");
        for row in rows {
            assert_eq!(row.width(), 24, "wrapped selection row fills the width");
            assert_eq!(
                row.style.bg,
                Some(crate::theme::selection_row_bg()),
                "every physical row keeps the focus fill"
            );
        }
    }
}
