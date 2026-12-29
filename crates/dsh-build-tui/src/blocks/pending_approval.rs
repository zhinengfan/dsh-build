use ratatui::text::Line;
use std::sync::Arc;

/// One live approval. Neither the audit ID nor the tool name is a callback key.
#[derive(Debug)]
pub(crate) struct PendingApproval {
    pub(crate) binding: crate::dto::RequestBinding,
    pub(crate) sent: bool,
    /// Once two live callbacks report the same call, a later tool event
    /// cannot prove which of them it described.
    pub(crate) ambiguous_call: bool,
    pub(crate) node_id: Option<u64>,
    pub(crate) tool_name: String,
    pub(crate) reason: Option<String>,
    pub(crate) reason_zh: Option<String>,
    /// callId 配对的参数预览（将执行的命令/摘要，
    /// Rust 侧配对）。None = 未配对，卡片诚实降级为无预览。
    pub(crate) patch_targets: Vec<String>,
    pub(crate) preview: Option<Vec<String>>,
    /// 同一次 callId 配对中的完整原始参数，已解析/重排成
    /// verbatim 逻辑行（只在建卡时做一次；None = 未配对/宿主未给参数：
    /// 卡片保持折叠预览，Ctrl+F 为 no-op）。
    pub(crate) argument_lines: Option<Vec<Line<'static>>>,
    /// 按宽度和界面语言缓存的展开正文物理行（完整参数很大时，滚动与
    /// 高度预算复用同一份折行结果，避免每帧 parse/reindent/wrap）。
    pub(crate) argument_wrap: Option<((usize, crate::i18n::Locale), Arc<Vec<Line<'static>>>)>,
    /// Ctrl+F 展开/收起完整参数（卡片本地状态；新卡/结算即
    /// 丢弃，不跨卡存活）。
    pub(crate) expanded: bool,
    /// 展开态首个可见正文物理行（0 = 头部）。滚动只读同一份
    /// 已配对参数，不改审批原始数据，也不产生 approve/deny。
    pub(crate) scroll: usize,
    /// 上一帧窗口可容纳的正文行数与最大滚动偏移（按键分页用；渲染时按
    /// 当前宽高重新计算并夹取）。
    pub(crate) view_rows: usize,
    pub(crate) scroll_max: usize,
    /// Option cursor (0 = 允许一次, 1 = 拒绝) — grok permission-prompt
    /// Tab/Shift+Tab walk, Enter/Space confirms.
    pub(crate) cursor: usize,
    /// Whether the last rendered window could show the card's own key hint.
    /// When the slot is too short the bar carries the essentials instead, so
    /// the user always has at least one place naming the live keys.
    pub(crate) hint_shown: bool,
    pub(crate) buttons: Vec<(ratatui::layout::Rect, crossterm::event::KeyEvent)>,
}
