//! `/login` `/logout`：登录模态浮层 —— `login_attempt` 控制事件的就地
//! 模态状态机（阻塞弹层环同层，`resume_picker` 同构）。
//!
//! 数据面：`login_attempt`
//! 是**全量快照**流 —— TS 对每次状态变化都推一帧完整载荷，Rust 只按
//! `revision` 丢过期帧（`revision <=` 当前 → 整帧丢弃，内容与相位都不变），
//! 从不合并增量。行集合（哪些 provider 成行、行状态、DeepSeek 三行）由
//! TS 的行身份模型决定，Rust 只持呈现行并原样回传选择；`status` 是
//! TS 给出的证据态（账号轴/key 轴 + 显式 unknown，文案见 i18n）；`kind`
//! （flow/reference/account）同样是 TS 侧语义，Rust 不解释。`list.focusIds`
//! 是 `/login <provider>` 的**精确命中行 id 集**：搜索未编辑前它决定可见集
//! （不受子串/编码影响），一编辑或清空搜索即失效、回到完整行表的常规过滤。
//!
//! 相位状态机：`listing`（行 + 光标 + 本地过滤）/ `prompting`（text /
//! secret / select）/ `waiting_browser` / `completing` / `settled`。settled
//! 帧（`phase === 'closed'` 或携带 `settled` 段）之后浮层关闭（合同 §1 不
//! 变量 4），结果文案由 TS 以 `command_result` 另推一行 —— 本浮层不引第二
//! 条消息状态。
//!
//! 掩码输入（全新地面）：`prompting(secret)` 用独立
//! `String` 缓冲，**不得**进 composer `TextArea`（草稿会 stash/restore、被
//! `!` 预览、被队列回装 —— 每条都是明文泄漏面）。渲染按字符数打 `•`；提交
//！时把明文装进**一次** `login-answer`（唯一允许携带明文的通道），随后立即
//! 清空缓冲。Esc 拒答同样先清缓冲再 emit `login-cancel`（宿主结算
//! `cancelled`）。
//!
//! `tui::render_login_overlay` 通过 ListSheet 绘制目标列表，通过 DocDialog
//! 绘制提示和详情。打开和关闭面板不写入终端历史，且保留当前视口高度
//!
//! 列表呈现（反馈）：行是**三列表格**——名称 / 方式 /
//! 状态，用留白对齐，不用中点分隔；状态列只标可确证事实（已登录/已配置
//! 用 ✓、已配置未启用写「未启用」、未知用 ? 并带一行图例、未配置/未登录
//! 不写字样）。列宽由**全量行**的内容与可用宽度算出一次（`LoginTableLayout`），
//! 过滤/翻动不改变列宽，避免列表每帧跳动；窄屏先让方式列收窄/让位，名称
//! 与状态标记（✓ / ?）始终留在同一行。行序由 TS 数据源一次稳定排序给出
//! （已登录/已配置在前），Rust 只按载荷序渲染。
//!
//! 浮层内容分三段（`render_parts_width`）：钉顶页头（listing 的搜索/过滤
//! 行）、中部滚动区（目标行）、钉底说明区（状态图例 + footer）。长列表滚
//! 到底后按 `/` 仍能看到并编辑查询，图例与 Enter/Esc 提示也常显。
//!
//! 过滤行沿用通用选择器的键盘模型（搜索输入与候选列表共用一把选择光标）：
//! 输入/退格/Delete/粘贴即时过滤；过滤变化后光标按**真实行身份**恢复 ——
//! 原选中行仍可见就保留，否则首项。查询行由共用 [`QueryEditor`] 持有文本与
//! 字符光标，左右/Home/End 可移到中间编辑，粘贴只取单行（控制字符丢弃）。
//! `↑↓`（`Ctrl+P`·`Ctrl+N` 同义）从过滤行直接转入匹配结果：**下键定位首项、
//! 上键定位末项**（Grok 通用选择器），同时退出输入焦点、保留过滤词（之后
//! 再按 `/`·`i` 可继续编辑）。`Enter` 直接选中高亮行；`Esc` 在有关键词时
//! 清空过滤词与命名命中集并回到列表，空查询时只退回列表（选中位置与命中集
//! 都不动）。列表浏览态上下到端停住，`gg` 跳首、`G` 跳尾，行数 >1 时 footer
//! 如实提示；查询输入态 `g` 是文字，不抢搜索。全程没有「先 Enter 确认搜索、
//! 再上下选」这一步，过滤行也只提示 `Esc`，不出现 Backspace/Enter 的提交
//! 指导。

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
#[cfg(test)]
use ratatui::style::Color;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use serde_json::{Map, Value};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::dto::{TuiAction, payload_str};
use crate::i18n::{k, tr, tw};
use crate::list_input::{
    ClickTracker, ListCursor, ListEdge, ListViewport, QueryEditor, fit_hint_line, keep_identity,
};
use crate::render::primitives::{detail_field, muted_line};
use crate::tui::sheet_controller::{DocDialogAction, DocDialogController};
use crate::tui::sheet_controller::{ListSheetAction, ListSheetController};

/// 尝试相位（wire `phase` 的 Rust 镜像；`settled` 是防御态 —— 结算帧到达
/// 时置此相位并标 `closed`，由调用方立即关层，正常不进入渲染）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginPhase {
    Listing,
    Prompting,
    WaitingBrowser,
    Completing,
    Settled,
}

/// 行状态（wire `status`；文案走 i18n，信息不靠颜色）。两条证据轴：账号行
/// 是 `SignedIn`/`SignedOut`（宿主账号视图），key 行（flow record / reference）
/// 是 `Configured`/`NotConfigured`/`ConfiguredNotEnabled`——凭据存在不推断远端
/// 有效；`Unknown` 是不可观测（读失败/seam 缺席）的显式状态，绝不冒充任一
/// 确定值。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginRowStatus {
    SignedOut,
    SignedIn,
    Configured,
    NotConfigured,
    ConfiguredNotEnabled,
    Unknown,
}

/// 一条登录目标行（wire `list.rows[]`；camelCase → snake_case）。`id` 跨帧
/// 稳定（行身份），Enter 原样回传；`kind` 是 TS 侧语义（flow/reference/
/// account），Rust 不解释、只透传持有。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginListRow {
    pub id: String,
    pub label: String,
    pub detail: Option<String>,
    pub kind: Option<String>,
    pub status: Option<LoginRowStatus>,
}

/// prompting 输入类型（wire `prompt.kind`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginPromptKind {
    Text,
    Secret,
    Select,
}

/// select 相位的一个选项；Enter 回 `id`（**不是** label —— 合同 §4）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginPromptOption {
    pub id: String,
    pub label: String,
    pub description: Option<String>,
}

/// prompting 段（wire `prompt`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginPrompt {
    pub kind: LoginPromptKind,
    pub message: String,
    pub placeholder: Option<String>,
    pub options: Vec<LoginPromptOption>,
}

/// waiting_browser 段（wire `browser`）。`c` 复制 `url`（连同 `code`）；
/// `expiresAt` 是宿主侧计时事实，Rust 不计时、不渲染倒计时。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginBrowser {
    pub message: String,
    pub url: Option<String>,
    pub code: Option<String>,
}

/// settled 段（wire `settled`）。Rust 只透传文案与 tone 呈现事实；语义
/// （ authorized/cancelled/failed 的处置）全在宿主。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginSettled {
    pub outcome: String,
    pub message: String,
    pub tone: String,
}

/// `/login` 浮层状态机。打开时键盘优先路由到它
/// （`tui::handle_login_key`）；行 = 可见登录目标（本地过滤后）。
///
/// `Debug` 是**手写**的（见下）：`input` 可能是 secret 明文，派生 Debug
/// 会让任何 `{:?}` 把它打印出来 —— 掩码不变量只保证渲染面，不保证
/// 调试面；手写实现只输出字符数。
#[derive(Clone)]
pub struct LoginModal {
    /// 当前帧 `revision`（单调；stale 帧 `<=` 当前整帧丢弃）。缺失/畸形 →
    /// None（防御：动作原样携带 None，宿主按合同丢弃）。
    pub revision: Option<u32>,
    pub phase: LoginPhase,
    /// 载荷 `title`（TS 给出的浮层标题最终文案；空则渲染层回退 `/login`）。
    pub title: String,
    // listing
    /// 登录目标行（**载荷序 = 展示序**；Rust 不重排，过滤只隐藏不动序）。
    pub rows: Vec<LoginListRow>,
    /// Optional list.action hint; absent/unknown retains the login footer for
    /// backward compatibility with older TS producers.
    pub list_is_logout: bool,
    selection_pending: bool,
    /// 载荷 `list.emptyHint`（零行时的中性提示；缺省走 i18n 兜底）。
    pub empty_hint: Option<String>,
    /// 本地过滤词（`/`/`i` 进入；大小写不敏感子串匹配 label/detail/id）。
    /// 输入即过滤：每敲/退一个字符立刻重算可见集，没有「先提交搜索」这一步。
    /// 合同 §2 不变量 3：过滤词不上行。开层初值 = 载荷 `list.filter`；
    /// 开层后 Rust 本地态为唯一权威（重推不回读载荷初值）。共用
    /// [`QueryEditor`]：支持中间插入、退格/Delete 与安全粘贴。
    pub filter: QueryEditor,
    /// 载荷 `list.focusIds`：按名命令的**精确命中行 id 集**（初始可见集）。
    /// 非空时可见性只由它决定（不再用 filter 子串，避免同名前缀 provider
    /// 混入与 id 编码字符漏配）；用户一编辑/清空搜索即清空本集，回到常规
    /// 全表子串搜索。空 = 普通完整列表。
    pub focus_ids: Vec<String>,
    /// 过滤行是否聚焦（`/`·`i` 显式进入，settings_picker 的 FilterFocused 同款
    /// 进入键）。聚焦期间输入/退格即时过滤；`↑↓` 转入列表导航并**退出**本
    /// 焦点（过滤词保留，可再按 `/`·`i` 回来编辑）—— 通用选择器的
    /// 「搜索输入与候选列表共用一把光标」模型，不做常驻输入态。
    pub filter_focused: bool,
    /// 光标（可见行索引）+ 浏览态 `gg`/`G` 手势；上下到端停住。
    pub cursor: ListCursor,
    /// 可见窗口：滚轮只滚视口、不改选中；选中被滚出屏幕时第一次 Enter 只
    /// 把它显露回来（再次 Enter 才执行）。
    pub viewport: ListViewport,
    /// 详情视图目标（可见行 id）；`v` 打开、`Esc`/`v` 返回列表。只读，无
    /// 宿主动作 —— 完整 label/方式/状态在这里查看。
    pub details: Option<String>,
    /// 详情视图自己的阅读窗口（纯滚动，不跟随选中）。首次打开从正文起点。
    pub details_viewport: ListViewport,
    /// 打开详情前的列表窗口/滚动位置：关闭详情时原样恢复。
    details_restore: Option<ListViewport>,
    /// 上一帧详情内容占的**物理行数**（长值按宽度折行后）：翻页/滚轮的上界。
    details_total: usize,
    /// 同一行的双击判定（单击只选中，双击才执行）。
    click: ClickTracker<String>,
    // prompting
    pub prompt: Option<LoginPrompt>,
    /// text/secret 输入缓冲（模态本地；secret 渲染为 `•`，绝不进
    /// composer）。提交/拒答后立即清空。
    pub input: String,
    /// select 相位光标（options 索引）。
    pub option_cursor: usize,
    // waiting_browser
    pub browser: Option<LoginBrowser>,
    // completing
    pub completing_message: Option<String>,
    pub can_cancel_completion: bool,
    // settled
    pub settled: Option<LoginSettled>,
    /// 关层标记：listing Esc（emit `login-close` 后）与 settled 帧置位，
    /// 由调用方（input 臂 / timeline 臂）移除浮层。
    pub closed: bool,
}

/// 手写 `Debug`：**绝不**打印 `input`（可能是 secret 明文），只打印它的
/// 字符数。其余字段照常。这是「掩码不变量」在调试面上的补强 —— 派生
/// `Debug` 会让一次 `{:?}` 泄漏明文（渲染面已经掩码，调试面也要掩码）。
impl std::fmt::Debug for LoginModal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoginModal")
            .field("revision", &self.revision)
            .field("phase", &self.phase)
            .field("title", &self.title)
            .field("rows", &self.rows.len())
            .field("filter", &self.filter.text())
            .field("query_cursor", &self.filter.cursor())
            .field("focus_ids", &self.focus_ids.len())
            .field("filter_focused", &self.filter_focused)
            .field("cursor", &self.cursor.cursor())
            .field("pending_g", &self.cursor.pending_g())
            .field("details", &self.details)
            .field("prompt", &self.prompt)
            .field("input_chars", &self.input.chars().count())
            .field("option_cursor", &self.option_cursor)
            .field("browser", &self.browser)
            .field("completing_message", &self.completing_message)
            .field("settled", &self.settled)
            .field("closed", &self.closed)
            .finish()
    }
}

/// 渲染行的鼠标命中 id（渲染层逐行写入 `TimelineModel::login_picker_hit`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginHitRow {
    /// 不可点击行（图例 / footer / 提示）。
    None,
    /// 搜索/过滤行：单击聚焦查询输入（与 `/`·`i` 同一入口）。
    Search,
    /// 目标行（**可见行**索引，过滤后的列表空间）。
    Row(usize),
    /// prompting(select) 的一个选项行（真实按钮：单击即回该选项 id）。
    Option(usize),
}

/// 渲染层写入的命中几何：内区矩形 + 内区第 i 行的命中 id。
#[derive(Debug, Clone, PartialEq)]
pub struct LoginPickerHit {
    pub inner: Rect,
    pub rows: Vec<LoginHitRow>,
}

/// 浮层内容的三段：`header` 是钉顶页头（listing 的过滤/搜索行，长列表也不
/// 随列表滚走）、`list` 是可滚动区（目标行/输入面）、`tail` 是钉底常显的
/// 说明与键位提示（状态图例 + footer）。`cursor_line` 是 `list` 内的光标
/// 行号（渲染层按它算滚动窗口）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginPanelLines {
    pub header: Vec<Line<'static>>,
    pub list: Vec<Line<'static>>,
    pub tail: Vec<Line<'static>>,
    pub cursor_line: usize,
}

/// 同上，但每行携带鼠标命中 id（渲染层据此写逐行命中几何）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginPanelSections {
    pub header: Vec<(LoginHitRow, Line<'static>)>,
    pub list: Vec<(LoginHitRow, Line<'static>)>,
    pub tail: Vec<Line<'static>>,
    pub cursor_line: usize,
}

impl LoginModal {
    /// 从 TS 的 `login_attempt` 控制事件 payload 解析。畸形载荷降级：缺
    /// `phase` / 未知相位 / 结算帧 → `None`（不开层，不崩溃 —— 开层判据
    /// 只有「有一帧可呈现的 listing/prompting/waiting/completing 快照」）。
    pub fn from_payload(payload: &Value) -> Option<Self> {
        let obj = payload.as_object()?;
        let phase = obj.get("phase").and_then(|v| v.as_str())?;
        // 结算/关闭帧不开层（合同 §1 不变量 4：settled 之后浮层关闭，结果
        // 文案走 `command_result`）。**`settled` 必须是对象才算结算信号**：
        // `"settled": null` / 数字 / 字符串都是畸形载荷，不能驱动状态
        // （对抗矩阵：`{"revision":6,"settled":null}` 曾关掉已开浮层）。
        if phase == "closed" || is_settled_signal(obj) {
            return None;
        }
        let mut modal = Self {
            revision: parse_revision(obj),
            phase: LoginPhase::Listing,
            title: payload_str(payload, "title").unwrap_or_default(),
            rows: Vec::new(),
            list_is_logout: false,
            selection_pending: false,
            empty_hint: None,
            filter: QueryEditor::new(),
            focus_ids: Vec::new(),
            filter_focused: false,
            cursor: ListCursor::new(),
            viewport: ListViewport::new(),
            details: None,
            details_viewport: ListViewport::new(),
            details_restore: None,
            details_total: 0,
            click: ClickTracker::new(),
            prompt: None,
            input: String::new(),
            option_cursor: 0,
            browser: None,
            completing_message: None,
            can_cancel_completion: true,
            settled: None,
            closed: false,
        };
        match phase {
            "listing" => {
                modal.list_is_logout =
                    payload.pointer("/list/action").and_then(Value::as_str) == Some("logout");
                modal.rows = parse_rows(obj);
                modal.empty_hint = parse_empty_hint(obj);
                modal.filter = QueryEditor::from_text(
                    obj.get("list")
                        .and_then(|list| list.get("filter"))
                        .and_then(|v| v.as_str())
                        .unwrap_or(""),
                );
                modal.focus_ids = parse_focus_ids(obj);
            }
            "prompting" => {
                modal.phase = LoginPhase::Prompting;
                modal.prompt = parse_prompt(obj);
            }
            "waiting_browser" => {
                modal.phase = LoginPhase::WaitingBrowser;
                modal.browser = parse_browser(obj);
            }
            "completing" => {
                modal.phase = LoginPhase::Completing;
                modal.completing_message = parse_completing(obj);
                modal.can_cancel_completion = !matches!(
                    payload.pointer("/completing/canCancel"),
                    Some(Value::Bool(false))
                );
            }
            _ => return None,
        }
        Some(modal)
    }

    /// 面板已打开时的全量快照重推（就地刷新）。合同 §2 不变量 1 的呈现侧
    /// 镜像：`revision <=` 当前（过期/重复帧）或帧不可排序（缺 `revision`）
    /// → **整帧丢弃**，内容与相位都不变。结算帧（`phase === 'closed'` 或
    /// 携带 `settled` 段）置 `Settled` 相位并标 `closed`（调用方立即关层，
    /// 合同 §1 不变量 4）。未知/畸形相位同样整帧忽略。
    pub fn apply_payload(&mut self, payload: &Value) {
        let Some(obj) = payload.as_object() else {
            return;
        };
        let Some(new_revision) = parse_revision(obj) else {
            return;
        };
        if self.revision.is_some_and(|current| new_revision <= current) {
            return;
        }
        let phase = obj.get("phase").and_then(|v| v.as_str());
        // 结算/关闭：`phase === 'closed'`，或**非 null 对象**形态的 `settled`
        // 段（对抗矩阵：`"settled": null` 是畸形载荷，不得驱动状态）。
        if phase == Some("closed") || is_settled_signal(obj) {
            self.selection_pending = false;
            self.phase = LoginPhase::Settled;
            self.settled = parse_settled(obj);
            self.closed = true;
            return;
        }
        match phase {
            Some("listing") => {
                // 显示更新的光标/选择位置：重推前后**按行身份**承接当前
                // 光标行（排序或状态变化把行挪了位，光标跟着同一行走，不会
                // 悄悄落到另一行上）；行已不存在（被摘除/被过滤掉）才夹回
                // 可见范围。
                let previous = self.selected_row().map(|row| row.id.clone());
                self.list_is_logout =
                    payload.pointer("/list/action").and_then(Value::as_str) == Some("logout");
                self.phase = LoginPhase::Listing;
                self.rows = parse_rows(obj);
                self.empty_hint = parse_empty_hint(obj);
                // 命中集是宿主事实（不是用户输入）：每次 listing 全量快照
                // 以载荷为准；缺席 = 普通完整列表。
                self.focus_ids = parse_focus_ids(obj);
                // 过滤词是 Rust 本地状态（合同 §2 不变量 3）：重推不回读载荷
                // `list.filter` 初值；光标按上面的行身份承接。
                self.prompt = None;
                self.browser = None;
                self.completing_message = None;
                self.settled = None;
                self.input.clear();
                self.option_cursor = 0;
                // 详情视图只在目标行仍存在时保留；行表换了一轮就回到列表
                // （并恢复打开详情前的列表窗口）。
                if let Some(id) = self.details.clone()
                    && !self.rows.iter().any(|row| row.id == id)
                {
                    self.close_details();
                }
                self.restore_cursor(previous.as_deref());
            }
            Some("prompting") => {
                self.phase = LoginPhase::Prompting;
                let fresh = parse_prompt(obj);
                // 同一 prompt 的重推不吞键入（就地刷新语义）；prompt 实质
                // 变化（消息/类型/选项不同）才重置输入与选项光标。
                let unchanged = self.prompt.is_some() && self.prompt.as_ref() == fresh.as_ref();
                self.prompt = fresh;
                self.rows = Vec::new();
                self.empty_hint = None;
                self.browser = None;
                self.completing_message = None;
                self.settled = None;
                self.filter.clear();
                self.filter_focused = false;
                self.cursor = ListCursor::new();
                self.viewport = ListViewport::new();
                self.details = None;
                self.details_viewport = ListViewport::new();
                self.details_restore = None;
                self.details_total = 0;
                self.click.clear();
                if !unchanged {
                    self.input.clear();
                    self.option_cursor = 0;
                }
                self.clamp_option_cursor();
            }
            Some("waiting_browser") => {
                self.phase = LoginPhase::WaitingBrowser;
                self.browser = parse_browser(obj);
                self.rows = Vec::new();
                self.empty_hint = None;
                self.prompt = None;
                self.completing_message = None;
                self.settled = None;
                self.filter.clear();
                self.filter_focused = false;
                self.cursor = ListCursor::new();
                self.viewport = ListViewport::new();
                self.details = None;
                self.details_viewport = ListViewport::new();
                self.details_restore = None;
                self.details_total = 0;
                self.click.clear();
                self.input.clear();
                self.option_cursor = 0;
            }
            Some("completing") => {
                self.phase = LoginPhase::Completing;
                self.completing_message = parse_completing(obj);
                self.can_cancel_completion = !matches!(
                    payload.pointer("/completing/canCancel"),
                    Some(Value::Bool(false))
                );
                self.rows = Vec::new();
                self.empty_hint = None;
                self.prompt = None;
                self.browser = None;
                self.settled = None;
                self.filter.clear();
                self.filter_focused = false;
                self.cursor = ListCursor::new();
                self.viewport = ListViewport::new();
                self.details = None;
                self.details_viewport = ListViewport::new();
                self.details_restore = None;
                self.details_total = 0;
                self.click.clear();
                self.input.clear();
                self.option_cursor = 0;
            }
            // 未知/缺失相位：整帧忽略 —— **不得**推进 revision 水位。否则
            // 一帧畸形载荷会把水位抬到未来，随后合法的较低 revision 帧全部
            // 被当过期丢掉。注释此前已写「整帧忽略」，这里
            // 让代码与注释一致。
            _ => return,
        }
        self.selection_pending = false;
        self.revision = Some(new_revision);
    }


    /// 可见性：先把按名命令的精确命中集当作唯一判据（`focusIds`，与搜索
    /// 的子串语义无关）；focus 集为空才走常规本地过滤（大小写不敏感子串：
    /// label / detail / id，空过滤恒真）。用户一编辑/清空搜索即清空 focus
    /// 集（见 `handle_filter_key`），回到全表浏览。
    fn row_visible(&self, row: &LoginListRow) -> bool {
        if !self.focus_ids.is_empty() {
            return self.focus_ids.iter().any(|id| id == &row.id);
        }
        let query = self.filter.text().trim().to_lowercase();
        if query.is_empty() {
            return true;
        }
        row.label.to_lowercase().contains(&query)
            || row.id.to_lowercase().contains(&query)
            || row
                .detail
                .as_deref()
                .is_some_and(|detail| detail.to_lowercase().contains(&query))
    }

    /// 可见行（过滤后的行表；渲染、光标与计数共用的单一事实源）。
    pub fn visible_rows(&self) -> impl Iterator<Item = &LoginListRow> {
        self.rows.iter().filter(|row| self.row_visible(row))
    }

    /// 可见行数。
    pub fn visible_row_count(&self) -> usize {
        self.visible_rows().count()
    }

    /// 光标行（可见行索引 → 行）。空可见列表 → None。
    fn selected_row(&self) -> Option<&LoginListRow> {
        self.visible_rows().nth(self.cursor.cursor())
    }

    /// 当前选中行的稳定身份（过滤/快照变化后据它恢复光标）。
    fn selected_row_id(&self) -> Option<String> {
        self.selected_row().map(|row| row.id.clone())
    }

    /// 过滤词变化（键入 / 退格 / Delete / 粘贴 / 清空）后的统一收尾：命名
    /// 命中集让位给常规子串过滤；光标按**真实行身份**恢复 —— 原选中行仍
    /// 可见就跟着它到新下标，已不可见才回到第一条匹配。沿用旧下标会在结果
    /// 重排后指向另一行，Enter 就可能选中用户没看过的对象；零结果光标 0、
    /// Enter 零动作。
    fn refilter(&mut self, previous: Option<String>) {
        self.focus_ids.clear();
        self.restore_cursor(previous.as_deref());
    }

    /// 清空本地过滤：过滤词与命名命中集一起清掉（完整行表自然回来）；原
    /// 选中行仍可见则保留它的身份。过滤行的聚焦态不在此处改（回列表由调用
    /// 点决定）。
    fn clear_filter(&mut self, previous: Option<String>) {
        self.filter.clear();
        self.refilter(previous);
    }

    /// 按行 id 承接光标：原行仍可见 → 它现在的下标（行序/状态变化不改变
    /// 「Enter 会选到哪一行」）；行不在了 → 首项。
    fn restore_cursor(&mut self, previous: Option<&str>) {
        let (index, len) = {
            let visible: Vec<&str> = self.visible_rows().map(|row| row.id.as_str()).collect();
            (keep_identity(&visible, previous.as_ref()), visible.len())
        };
        self.cursor.place(index, len);
        // 过滤/快照变化后选中的是本地的真实对象，窗口重新跟随它。
        self.viewport.follow();
    }

    fn clamp_option_cursor(&mut self) {
        let options = self
            .prompt
            .as_ref()
            .map_or(0, |prompt| prompt.options.len());
        self.option_cursor = if options == 0 {
            0
        } else {
            self.option_cursor.min(options - 1)
        };
    }

    /// 上下移动选中行（到两端停住，不环回）；窗口重新跟随选中。
    fn move_cursor(&mut self, delta: isize) {
        self.cursor.move_by(delta, self.visible_row_count());
        self.viewport.follow();
    }

    /// 浏览态跳首/尾（`gg` / `G`）；窗口重新跟随选中。
    fn jump_cursor(&mut self, edge: ListEdge) {
        self.cursor.jump_to(edge, self.visible_row_count());
        self.viewport.follow();
    }

    /// select 选项光标：与列表一致，上下到两端停住（不环回）。
    fn move_option_cursor(&mut self, delta: isize) {
        let options = self
            .prompt
            .as_ref()
            .map_or(0, |prompt| prompt.options.len());
        if options == 0 {
            return;
        }
        let last = options as isize - 1;
        self.option_cursor = (self.option_cursor as isize + delta).clamp(0, last) as usize;
    }


    /// 处理一个按键，返回要 emit 的 action 列表（每键至多一个动作 —— 模态
    /// 语义下绝无多发）。严格按合同 §4 键表；键表之外的键一律吞掉（模态
    /// 期 `composer_owns_text_input` 为 false，零 composer 泄漏）。退出进程
    /// 的键（Ctrl+Q×2 / Ctrl+D）不归本环 —— 头部全局闸先于模态臂。
    pub(crate) fn outside_closes(&self) -> bool {
        self.phase == LoginPhase::Listing && !self.selection_pending
    }

    pub(crate) fn note_selection(&mut self) {
        self.selection_pending = true;
    }

    pub fn handle_key(&mut self, key: &KeyEvent) -> Vec<TuiAction> {
        // 详情视图是列表之上的只读层：`Esc`/`v` 返回，其余键一律吞掉
        // （看不到光标行就不在这里发起任何登录动作）。
        if self.details.is_some() {
            self.cursor.cancel_pending();
            return self.handle_details_key(key);
        }
        match self.phase {
            LoginPhase::Listing => self.handle_listing_key(key),
            LoginPhase::Prompting => self.handle_prompting_key(key),
            LoginPhase::WaitingBrowser => self.handle_waiting_key(key),
            LoginPhase::Completing => self.handle_completing_key(key),
            // settled 帧已关层（`closed`）；防御态下零动作。
            LoginPhase::Settled => Vec::new(),
        }
    }

    /// listing：`↑↓`/`Ctrl+P`·`Ctrl+N` 移动（`▎` 非颜色标记）；`/` 或 `i`
    /// 进过滤（显式进入键，settings_picker 先例）；`Enter` → `login-select`
    /// （当前行 id + 当前 revision）；`Esc` → `login-close` 并关层，零状态
    /// 变化。空可见列表 Enter 零动作。
    fn handle_listing_key(&mut self, key: &KeyEvent) -> Vec<TuiAction> {
        if key.modifiers == KeyModifiers::CONTROL && key.code == KeyCode::Char('o') {
            if let Some(id) = self.selected_row().map(|row| row.id.clone()) {
                self.open_details(id);
            }
            return Vec::new();
        }
        let action = ListSheetController::handle_key(key, false);
        if let ListSheetAction::Page(direction) = action
            && key.modifiers.is_empty()
        {
            let page = self.viewport.page_height().unwrap_or(1).max(1) as isize;
            self.filter_focused = false;
            self.move_cursor(direction * page);
            return Vec::new();
        }
        if self.filter_focused {
            return self.handle_filter_key(key, action);
        }
        match action {
            ListSheetAction::Home if key.modifiers == KeyModifiers::CONTROL => {
                self.jump_cursor(ListEdge::First)
            }
            ListSheetAction::End if key.modifiers == KeyModifiers::CONTROL => {
                self.jump_cursor(ListEdge::Last)
            }
            ListSheetAction::Move(delta) if key.modifiers.is_empty() => self.move_cursor(delta),
            ListSheetAction::ControlMove(delta) => self.move_cursor(delta),
            ListSheetAction::Confirm if key.modifiers.is_empty() => {
                return self.execute_selected().into_iter().collect();
            }
            ListSheetAction::Back if key.modifiers.is_empty() => {
                self.closed = true;
                return vec![TuiAction::login_close(self.revision)];
            }
            ListSheetAction::Text('/') if key.modifiers.is_empty() => {
                self.filter.end();
                self.filter_focused = true;
            }
            ListSheetAction::Text(_)
                if matches!(key.modifiers, KeyModifiers::NONE | KeyModifiers::SHIFT) =>
            {
                self.filter_focused = true;
                return self.handle_filter_key(key, action);
            }
            _ => {}
        }
        self.cursor.cancel_pending();
        Vec::new()
    }

    /// listing 过滤行（显式进入，通用选择器语义）：输入/退格/Delete/粘贴
    /// **即时**改可见集，光标按真实行身份恢复（原选中行仍可见则保留，否则
    /// 首项）；`↑↓` 与 `Ctrl+P`·`Ctrl+N` 从过滤行转入匹配结果 —— **下键到
    /// 首项、上键到末项**（Grok 通用选择器），并退出输入焦点、保留过滤词
    /// （之后按 `/`·`i` 可继续编辑）；左右/Home/End 在过滤词内移动光标，
    /// 因此中间字符可改、退格只删光标前字符；`Enter` 直接对高亮行发
    /// `login-select`（零结果零动作）；`Esc` 清空过滤词与命名命中集并回到
    /// 列表，空查询时只退回列表（面板不关、选中位置与命中集不变）。
    fn handle_filter_key(&mut self, key: &KeyEvent, action: ListSheetAction) -> Vec<TuiAction> {
        if has_command_modifier(key) && !matches!(action, ListSheetAction::ControlMove(_)) {
            return Vec::new();
        }
        match action {
            ListSheetAction::Back => {
                // 空查询没有可清的东西：只退出输入、把键盘交回列表 —— 选中
                // 位置与按名命令的命中集（`/login <provider>` 的初始可见集）
                // 都原样保留。有关键词才清空（含命中集）并回到列表；原选中
                // 行仍在完整表里就保留身份。
                if !self.filter.is_empty() {
                    let previous = self.selected_row_id();
                    self.clear_filter(previous);
                }
                self.filter_focused = false;
            }
            ListSheetAction::Confirm => {
                // 直接执行高亮行：过滤行不再是「搜索提交」态，Enter 就是登录
                // （与列表同一执行点：屏外选中先显露、再次才执行）。零结果
                // 没有可选中行 → 零动作。
                return self.execute_selected().into_iter().collect();
            }
            ListSheetAction::Move(delta) | ListSheetAction::ControlMove(delta) => {
                self.leave_filter(if delta < 0 {
                    ListEdge::Last
                } else {
                    ListEdge::First
                });
            }
            ListSheetAction::Backspace => {
                let previous = self.selected_row_id();
                if self.filter.backspace() {
                    self.refilter(previous);
                }
            }
            ListSheetAction::Delete => {
                let previous = self.selected_row_id();
                if self.filter.delete() {
                    self.refilter(previous);
                }
            }
            ListSheetAction::Step(-1) => self.filter.move_left(),
            ListSheetAction::Step(1) => self.filter.move_right(),
            ListSheetAction::Home => self.filter.home(),
            ListSheetAction::End => self.filter.end(),
            ListSheetAction::Text(c) => {
                let previous = self.selected_row_id();
                if self.filter.insert_char(c) {
                    self.refilter(previous);
                }
            }
            _ => {}
        }
        Vec::new()
    }

    /// 过滤行里的上/下键：把光标定位到匹配结果的末项（上）/首项（下），再
    /// 把键盘交回列表（过滤词保留）。零可见行时两种定位都落到 0 —— 不
    /// panic、不误选。
    fn leave_filter(&mut self, edge: ListEdge) {
        self.jump_cursor(edge);
        self.filter_focused = false;
    }

    /// prompting：按 `prompt.kind` 分派。`prompt` 段缺失（畸形帧）时 Esc 仍
    /// 可取消、其余键吞掉（不崩、不外溢）。
    fn handle_prompting_key(&mut self, key: &KeyEvent) -> Vec<TuiAction> {
        let Some(prompt) = self.prompt.clone() else {
            if key.code == KeyCode::Esc && key.modifiers == KeyModifiers::NONE {
                return vec![TuiAction::login_cancel(self.revision)];
            }
            return Vec::new();
        };
        match prompt.kind {
            LoginPromptKind::Select => self.handle_select_key(key),
            LoginPromptKind::Text | LoginPromptKind::Secret => self.handle_text_key(key),
        }
    }

    /// prompting(select)：`↑↓` 移动选项光标；`Enter` 回选中 option 的
    /// **id**（不是 label）；`Esc` → 拒答（emit `login-cancel`，宿主结算
    /// `cancelled` —— 合同 §4「人说不要而不是失败」）。
    fn handle_select_key(&mut self, key: &KeyEvent) -> Vec<TuiAction> {
        if key.modifiers != KeyModifiers::NONE {
            return Vec::new();
        }
        match ListSheetController::handle_key(key, false) {
            ListSheetAction::Move(direction) => {
                self.move_option_cursor(direction);
                Vec::new()
            }
            ListSheetAction::Confirm => {
                let option = self
                    .prompt
                    .as_ref()
                    .and_then(|prompt| prompt.options.get(self.option_cursor));
                match option {
                    Some(option) => {
                        vec![TuiAction::login_answer(option.id.clone(), self.revision)]
                    }
                    None => Vec::new(),
                }
            }
            ListSheetAction::Back => {
                self.input.clear();
                vec![TuiAction::login_cancel(self.revision)]
            }
            _ => Vec::new(),
        }
    }

    /// prompting(text/secret)：可打印 / 退格本地行编辑（括号粘贴走
    /// `handle_paste` 同一缓冲）；`Enter` 提交 —— **空输入不提交** —— 明文
    /// 装进一次 `login-answer` 后缓冲立即清空（掩码不变量：secret 只经该
    /// 通道上行一次）；`Esc` 拒答（先清缓冲，不留明文残迹）→
    /// `login-cancel`。
    fn handle_text_key(&mut self, key: &KeyEvent) -> Vec<TuiAction> {
        if has_command_modifier(key) {
            return Vec::new();
        }
        match ListSheetController::handle_key(key, false) {
            ListSheetAction::Confirm => {
                if self.input.is_empty() {
                    return Vec::new();
                }
                let value = std::mem::take(&mut self.input);
                vec![TuiAction::login_answer(value, self.revision)]
            }
            ListSheetAction::Back => {
                self.input.clear();
                vec![TuiAction::login_cancel(self.revision)]
            }
            ListSheetAction::Backspace => {
                self.input.pop();
                Vec::new()
            }
            ListSheetAction::Text(c) => {
                self.input.push(c);
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    /// waiting_browser：`c` 复制 URL（连同 device code —— 复制面只有
    /// url/code，**永不**有 secret）；`Esc` / `Ctrl+C` 各 emit **恰好一个**
    /// `login-cancel`，且都不退出进程（退出键是 Ctrl+Q×2 / Ctrl+D，归头部
    /// 全局闸）。浮层保持打开：结算帧到达后关层（合同 §1 不变量 4）。
    fn handle_waiting_key(&mut self, key: &KeyEvent) -> Vec<TuiAction> {
        if key.modifiers == KeyModifiers::NONE && key.code == KeyCode::Char('c') {
            let Some(url) = self.browser_url() else {
                return Vec::new();
            };
            let mut text = url;
            if let Some(code) = self.browser_code() {
                text.push(' ');
                text.push_str(&code);
            }
            return vec![TuiAction::copy_scoped(
                text,
                tr(k::LOGIN_COPY_SCOPE).to_string(),
            )];
        }
        if is_login_cancel_key(key) {
            return vec![TuiAction::login_cancel(self.revision)];
        }
        Vec::new()
    }

    /// completing：宿主对 `committing` 相拒绝中断、等结算；`Esc`/`Ctrl+C`
    /// 仍 emit `login-cancel`（动作照发，呈现归宿主 —— 合同 §4）。
    fn handle_completing_key(&mut self, key: &KeyEvent) -> Vec<TuiAction> {
        if self.can_cancel_completion && is_login_cancel_key(key) {
            return vec![TuiAction::login_cancel(self.revision)];
        }
        Vec::new()
    }

    /// 括号粘贴（`tui/paste.rs` 路由臂调用）：
    /// - prompting text/secret：追加进同一个（掩码）输入缓冲 —— 控制字符
    ///   （含粘贴文本里的换行）丢弃，键入与粘贴两条路径的渲染一致（逐字符
    ///   `•`）；
    /// - listing 且过滤行聚焦：插到查询光标处并即时重筛（共用
    ///   [`QueryEditor::insert_paste`] 的安全粘贴，单行、无控制字符）；
    /// - 其余相位零消费：粘贴绝不上溢 composer，也绝不进列表/URL 面。
    pub fn handle_paste(&mut self, text: &str) -> bool {
        let prompting_text = self.phase == LoginPhase::Prompting
            && self
                .prompt
                .as_ref()
                .is_some_and(|prompt| prompt.kind != LoginPromptKind::Select);
        if prompting_text {
            let before = self.input.len();
            for c in text.chars().filter(|c| !c.is_control()) {
                self.input.push(c);
            }
            return self.input.len() != before;
        }
        if self.phase == LoginPhase::Listing && self.filter_focused {
            let previous = self.selected_row_id();
            if self.filter.insert_paste(text) {
                self.refilter(previous);
                return true;
            }
        }
        false
    }


    /// Enter / 双击的**唯一执行点**：空可见列表零动作；选中被滚轮滚出屏幕时
    /// 第一次只把窗口滚回选中行（显露），再次 Enter 才 emit `login-select`。
    fn execute_selected(&mut self) -> Option<TuiAction> {
        if self.visible_row_count() == 0 {
            return None;
        }
        if !self.viewport.selection_visible(self.cursor.cursor()) {
            self.viewport.reveal();
            return None;
        }
        let row = self.selected_row()?;
        Some(TuiAction::login_select(row.id.clone(), self.revision))
    }

    /// 详情视图按键：`↑`/`↓`（`j`/`k`）滚动一行、`PgUp`/`PgDn` 翻页、
    /// `Home`/`End` 到首/尾、滚轮滚动；`Esc`/`v` 返回列表并恢复打开
    /// 前的选中与窗口。Enter 与其他键吞掉 —— 详情里没有「会登录哪一行」的
    /// 高亮，不在这里发起登录。
    fn handle_details_key(&mut self, key: &KeyEvent) -> Vec<TuiAction> {
        if key.code == KeyCode::Char('o') && key.modifiers == KeyModifiers::CONTROL {
            self.close_details();
            return Default::default();
        }
        if has_command_modifier(key) {
            return Vec::new();
        }
        let action = DocDialogController::handle_key(key, true);
        if action == DocDialogAction::Back || key.code == KeyCode::Char('v') {
            self.close_details();
        } else {
            let page = self.details_page();
            let total = self.details_entry_count();
            action.scroll_viewport(&mut self.details_viewport, page, total);
        }
        Vec::new()
    }

    /// 打开详情：从正文起点开始，并记住原列表窗口供关闭时恢复。
    fn open_details(&mut self, id: String) {
        self.details = Some(id);
        self.details_restore = Some(self.viewport);
        self.details_viewport = ListViewport::new();
        self.details_viewport.unfollow();
        self.details_total = self.details_entry_count();
        self.click.clear();
    }

    /// 关闭详情：恢复原列表选中（光标从未移动）与窗口/滚动位置。
    fn close_details(&mut self) {
        self.details = None;
        self.details_viewport = ListViewport::new();
        self.details_total = 0;
        if let Some(viewport) = self.details_restore.take() {
            self.viewport = viewport;
        }
    }

    /// 详情内容行数（翻页/滚轮上界与「是否还有内容」判断）：优先用上一帧
    /// 折行后的物理行数，尚未渲染时退回逻辑条目数。
    fn details_entry_count(&self) -> usize {
        let logical = self
            .details
            .as_deref()
            .and_then(|id| self.rows.iter().find(|row| row.id == id))
            .map(|row| self.detail_entries(row).len())
            .unwrap_or(0);
        self.details_total.max(logical)
    }

    /// 渲染层写回详情折行后的物理行数（翻页/滚动上界的事实源）。
    pub fn set_details_total(&mut self, lines: usize) {
        self.details_total = lines;
    }

    /// 翻页步长 = 上一帧详情窗口高度（尚未渲染 → 10 行）。
    fn details_page(&self) -> usize {
        self.details_viewport.page_height().unwrap_or(10).max(1)
    }

    /// 详情条目（渲染与测试共用的同一份事实源；只陈述载荷可确证的事实）。
    fn detail_entries(&self, row: &LoginListRow) -> Vec<(&'static str, String)> {
        let mut entries = vec![
            (tr(k::LOGIN_DETAIL_LABEL), row.label.clone()),
            (tr(k::LOGIN_DETAIL_ID), row.id.clone()),
        ];
        if let Some(detail) = row.detail.as_deref().filter(|text| !text.is_empty()) {
            entries.push((tr(k::LOGIN_DETAIL_METHOD), detail.to_string()));
        }
        entries.push((
            tr(k::LOGIN_DETAIL_STATUS),
            status_full_label(row.status).to_string(),
        ));
        entries
    }


    /// 命中行单击：搜索行聚焦查询输入；目标行**只选中**；同一行在双击窗口
    /// 内的第二次单击才执行（等价 Enter）。非 listing / 详情视图 / 不可点击
    /// 行零消费（点击绝不顺手登录一行）。
    pub fn handle_click(&mut self, row: Option<LoginHitRow>) -> Vec<TuiAction> {
        if self.details.is_some() {
            return Vec::new();
        }
        let Some(row) = row else {
            return Vec::new();
        };
        // prompting(select)：选项是真实按钮，单击即选中并回该选项 id（与
        // Enter 同一动作；secret 相位没有可点选项，绝不经此通道）。
        if self.phase == LoginPhase::Prompting {
            let LoginHitRow::Option(index) = row else {
                return Vec::new();
            };
            let Some(prompt) = self.prompt.clone() else {
                return Vec::new();
            };
            if prompt.kind != LoginPromptKind::Select {
                return Vec::new();
            }
            let Some(option) = prompt.options.get(index) else {
                return Vec::new();
            };
            self.option_cursor = index;
            return vec![TuiAction::login_answer(option.id.clone(), self.revision)];
        }
        if self.phase != LoginPhase::Listing {
            return Vec::new();
        }
        match row {
            LoginHitRow::None => Vec::new(),
            LoginHitRow::Search => {
                self.click.clear();
                self.filter.end();
                self.filter_focused = true;
                Vec::new()
            }
            LoginHitRow::Row(index) => {
                let Some(id) = self.visible_rows().nth(index).map(|row| row.id.clone()) else {
                    return Vec::new();
                };
                let len = self.visible_row_count();
                let double = self.click.click(id);
                self.cursor.place(index, len);
                self.filter_focused = false;
                self.viewport.follow();
                if double {
                    self.execute_selected().into_iter().collect()
                } else {
                    Vec::new()
                }
            }
            // select 相位已在上面处理；其余相位没有可点选项。
            LoginHitRow::Option(_) => Vec::new(),
        }
    }

    /// 滚轮：**只滚视口、不改选中**（夹取，不环回）。选中因此可以停在屏幕
    /// 外，第一次 Enter 只把它显露回来。详情视图里滚轮滚动详情本身。
    pub fn handle_wheel(&mut self, delta: isize) {
        if self.details.is_some() {
            let total = self.details_entry_count();
            self.details_viewport.wheel(delta, total);
            return;
        }
        if self.phase != LoginPhase::Listing {
            return;
        }
        self.viewport.wheel(delta, self.visible_row_count());
    }


    /// 掩码相位：`prompting` 且 `prompt.kind == secret`。
    pub fn masks_input(&self) -> bool {
        self.phase == LoginPhase::Prompting
            && self
                .prompt
                .as_ref()
                .is_some_and(|prompt| prompt.kind == LoginPromptKind::Secret)
    }

    /// 渲染为浮层面板内容行（测试可直接断言；
    /// `tui::render_login_overlay` 负责不透明底、居中与边框标题）。
    ///
    /// 掩码不变量：secret 相位的任何输出只含与输入字符数相等的 `•`，绝不
    /// 出现明文或其后缀片段（载荷本身也不携带明文 —— 合同 §1 不变量 3）。
    pub fn render_lines(&self) -> Vec<Line<'static>> {
        self.render_lines_width(None)
    }

    /// 宽度感知的渲染（浮层知道底区宽度时用这个）：`available_width` 是
    /// 面板可用的内容列数，表格列宽据此收缩；`None` = 不设上限（测试/无宽
    /// 上下文按内容列宽渲染）。列宽只由**全量行**的内容决定，本地过滤与
    /// 光标移动都不改变它，所以列表不会逐帧跳动。
    pub fn render_lines_width(&self, available_width: Option<usize>) -> Vec<Line<'static>> {
        let parts = self.render_parts_width(available_width);
        let mut lines = parts.header;
        lines.extend(parts.list);
        lines.extend(parts.tail);
        lines
    }

    /// 面板内容分成「钉顶页头（`header`）」「可滚动区（`list`）」「钉底区
    /// （`tail`）」：搜索/过滤行属于 `header`（长列表滚到底后按 `/` 仍能看
    /// 到查询），footer 提示行与状态图例属于 `tail`，二者由浮层固定在内区
    /// 顶部/底部常显。`cursor_line` 是 `list` 内的光标行号。
    ///
    /// 这是「图例不可见」「搜索行随列表滚走」的修复要点：说明和搜索输入都
    /// 不能跟着列表滚出屏幕；footer 在窄屏会折成多行，也不能只钉住最后一行。
    pub fn render_parts_width(&self, available_width: Option<usize>) -> LoginPanelLines {
        let parts = self.render_sections_width(available_width);
        LoginPanelLines {
            header: parts.header.into_iter().map(|(_, line)| line).collect(),
            list: parts.list.into_iter().map(|(_, line)| line).collect(),
            tail: parts.tail,
            cursor_line: parts.cursor_line,
        }
    }

    /// 三段 + 每行命中 id —— 渲染层写鼠标几何的事实源。详情视图（`v`）是
    /// 列表之上的只读层，复用同一份三段结构：页头 = 详情标题、列表 = 完整
    /// 字段、底栏 = 返回提示。
    pub fn render_sections_width(&self, available_width: Option<usize>) -> LoginPanelSections {
        if let Some(id) = self.details.as_deref()
            && self.phase == LoginPhase::Listing
        {
            return self.render_details_width(id);
        }
        let mut header: Vec<(LoginHitRow, Line<'static>)> = Vec::new();
        let mut list: Vec<(LoginHitRow, Line<'static>)> = Vec::new();
        let mut tail: Vec<Line<'static>> = Vec::new();
        let mut cursor_line = 0;
        match self.phase {
            LoginPhase::Listing => {
                header.push((LoginHitRow::Search, self.filter_line()));
                cursor_line = self.cursor.cursor();
                if self.visible_row_count() == 0 {
                    let text = self
                        .empty_hint
                        .clone()
                        .filter(|text| !text.trim().is_empty())
                        .unwrap_or_else(|| tr(k::LOGIN_LIST_EMPTY).to_string());
                    list.push((LoginHitRow::None, muted_line(format!("  {text}"))));
                } else {
                    let layout = LoginTableLayout::for_rows(&self.rows, available_width);
                    for (visible, row) in self.visible_rows().enumerate() {
                        list.push((
                            LoginHitRow::Row(visible),
                            row_line(
                                row,
                                self.cursor.cursor() == visible,
                                layout,
                                available_width,
                            ),
                        ));
                    }
                    if let Some(legend) = self.legend_line() {
                        tail.push(legend);
                    }
                }
                tail.push(muted_line(self.listing_footer_fit(available_width)));
            }
            LoginPhase::Prompting => match self.prompt.as_ref() {
                Some(prompt) => {
                    list.push((LoginHitRow::None, message_line(&prompt.message)));
                    match prompt.kind {
                        LoginPromptKind::Select => {
                            cursor_line = 1 + self.option_cursor;
                            let label_max = prompt
                                .options
                                .iter()
                                .map(|option| display_width(&option.label))
                                .max()
                                .unwrap_or(0);
                            for (index, option) in prompt.options.iter().enumerate() {
                                list.push((
                                    LoginHitRow::Option(index),
                                    option_line(
                                        option,
                                        self.option_cursor == index,
                                        label_max,
                                        available_width,
                                    ),
                                ));
                            }
                            tail.push(muted_line(tr(k::LOGIN_SELECT_FOOTER)));
                        }
                        LoginPromptKind::Text | LoginPromptKind::Secret => {
                            list.push((LoginHitRow::None, self.input_line(prompt)));
                            tail.push(muted_line(tr(k::LOGIN_PROMPT_FOOTER)));
                        }
                    }
                }
                None => {
                    // 畸形 prompting 帧：无 prompt 段仍可 Esc 取消，给一行
                    // 中性占位（不崩、不空面板）。
                    list.push((LoginHitRow::None, muted_line(tr(k::LOGIN_INPUT_HINT))));
                    tail.push(muted_line(tr(k::LOGIN_PROMPT_FOOTER)));
                }
            },
            LoginPhase::WaitingBrowser => {
                if let Some(browser) = &self.browser {
                    if !browser.message.trim().is_empty() {
                        list.push((LoginHitRow::None, message_line(&browser.message)));
                    }
                    // URL 独立高亮并钉住：waiting 相位无列表光标
                    // （`cursor_line == 0`），渲染窗口恒从顶部开始，URL 行
                    // 不会被内滚裁出面板。
                    if let Some(url) = browser.url.as_deref().filter(|url| !url.is_empty()) {
                        list.push((
                            LoginHitRow::None,
                            Line::from(Span::styled(
                                format!("  {url}"),
                                Style::default()
                                    .fg(crate::theme::palette().accent_model)
                                    .add_modifier(Modifier::BOLD),
                            )),
                        ));
                    }
                    if let Some(code) = browser.code.as_deref().filter(|code| !code.is_empty()) {
                        list.push((
                            LoginHitRow::None,
                            Line::from(Span::styled(
                                format!("  {code}"),
                                crate::theme::info().add_modifier(Modifier::BOLD),
                            )),
                        ));
                    }
                }
                tail.push(muted_line(tr(if self.browser_url().is_some() {
                    k::LOGIN_WAITING_FOOTER
                } else {
                    k::LOGIN_WAITING_NO_URL_FOOTER
                })));
            }
            LoginPhase::Completing => {
                if let Some(message) = self
                    .completing_message
                    .as_deref()
                    .filter(|message| !message.trim().is_empty())
                {
                    list.push((LoginHitRow::None, message_line(message)));
                }
                tail.push(muted_line(tr(k::LOGIN_COMPLETING_FOOTER)));
            }
            // settled 帧立即关层（`closed`）；此防御渲染只陈述可确证事实
            // 文案（TS 已同时推 `command_result` 行 —— 本浮层不引第二条消
            // 息状态）。
            LoginPhase::Settled => {
                if let Some(settled) = &self.settled {
                    let color = match settled.tone.as_str() {
                        "success" => crate::theme::palette().accent_success,
                        "error" => crate::theme::palette().accent_error,
                        _ => crate::theme::palette().accent_system,
                    };
                    list.push((
                        LoginHitRow::None,
                        Line::from(Span::styled(
                            settled.message.clone(),
                            Style::default().fg(color).add_modifier(Modifier::BOLD),
                        )),
                    ));
                }
            }
        }
        LoginPanelSections {
            header,
            list,
            tail,
            cursor_line,
        }
    }

    /// 详情视图三段（完整 label / id / 方式 / 状态；只读）。
    fn render_details_width(&self, id: &str) -> LoginPanelSections {
        let header = vec![(
            LoginHitRow::None,
            Line::from(Span::styled(
                tr(k::LOGIN_DETAILS_TITLE).to_string(),
                crate::theme::panel_heading(),
            )),
        )];
        let mut list: Vec<(LoginHitRow, Line<'static>)> = Vec::new();
        if let Some(row) = self.rows.iter().find(|row| row.id == id) {
            for (label, value) in self.detail_entries(row) {
                list.push((LoginHitRow::None, detail_field(label, value)));
            }
        }
        LoginPanelSections {
            header,
            list,
            tail: vec![muted_line(self.details_footer())],
            cursor_line: 0,
        }
    }

    /// 详情底栏：内容超出当前窗口时给真实的位置区间与滚动键；全部放下时
    /// 只提示返回（不宣称可滚）。
    fn details_footer(&self) -> String {
        let total = self.details_entry_count();
        match self.details_viewport.rows() {
            Some((start, end)) if total > end.saturating_sub(start) => tw!(
                k::LOGIN_DETAILS_FOOTER_SCROLL,
                "start" => (start + 1).to_string(),
                "end" => end.min(total).to_string(),
                "total" => total.to_string()
            ),
            _ => tr(k::LOGIN_DETAILS_FOOTER).to_string(),
        }
    }

    /// 过滤行 `Esc` 的提示，与真实动作一一对应：有关键词是**清空**（连同
    /// 命中集一起清掉并回到列表），空查询没有可清的东西 —— 只**返回**列表。
    fn filter_esc_hint(&self) -> &'static str {
        tr(if self.filter.is_empty() {
            k::LOGIN_FILTER_ESC_BACK
        } else {
            k::LOGIN_FILTER_ESC_CLEAR
        })
    }

    /// 过滤行常显（可读段 + 键位自解释；Browse 也要看得见当前过滤词）。
    ///
    /// 聚焦态只写**关键词 + 输入光标 + `Esc` 提示**：输入即过滤，没有
    /// 「Backspace 退格 / Enter 确认」这类提交指导；`Esc` 的措辞跟实际动作
    /// 走（清空 / 返回），过滤行与页脚共用同一份。
    fn filter_line(&self) -> Line<'static> {
        if self.filter_focused {
            Line::from(Span::styled(
                tw!(
                    k::LOGIN_FILTER_FOCUSED,
                    "q" => self.filter.display(),
                    "esc" => self.filter_esc_hint()
                ),
                crate::theme::info(),
            ))
        } else if !self.filter.text().trim().is_empty() {
            Line::from(Span::styled(
                tw!(k::LOGIN_FILTER, "q" => self.filter.text()),
                crate::theme::muted(),
            ))
        } else {
            muted_line(tr(k::LOGIN_FILTER_PLACEHOLDER))
        }
    }

    /// 列表底部操作提示：浏览态 `↑/↓ 选择 / 过滤 Enter 登录 Esc 关闭`，行
    /// 数 >1 时再补真实可用的 `gg/G 首/尾`（单行列表没有可跳的端，不显示）；
    /// 过滤输入态按**真实可用**的键给提示 —— `↑/↓` 转入列表选行、`Enter`
    /// 直接登录、`Esc` 清空过滤词回列表（空查询时只是返回），此态 `g` 是
    /// 查询字符，故不提示 `gg/G`。`/logout` 复用 listing 时 `Enter` 的措辞
    /// 跟着 `list.action` 走（登出语义不变）。
    fn listing_footer(&self) -> String {
        if self.filter_focused {
            return tw!(
                if self.list_is_logout {
                    k::LOGIN_LOGOUT_FOOTER_FILTERED
                } else {
                    k::LOGIN_LISTING_FOOTER_FILTERED
                },
                "esc" => self.filter_esc_hint()
            );
        }
        let mut footer = tr(if self.list_is_logout {
            k::LOGIN_LOGOUT_FOOTER
        } else {
            k::LOGIN_LISTING_FOOTER
        })
        .to_string();
        if self.visible_row_count() > 1 {
            footer.push_str("    ");
            footer.push_str(tr(k::LOGIN_GOTO_HINT));
        }
        if self.visible_row_count() > 0 {
            footer.push_str("    ");
            footer.push_str(tr(k::LOGIN_DETAILS_HINT));
        }
        footer
    }

    /// 宽度适配的列表 footer：先按真实可用键位收成**单行**（完整 → 紧凑 →
    /// 最小核心），放不下才用最小集 —— 尾部空间优先留给键位，窄且矮时不会
    /// 把一行提示折成多行再按物理行截掉前半段。
    pub(crate) fn listing_footer_fit(&self, width: Option<usize>) -> String {
        if self.filter_focused {
            return fit_hint_line(
                &[
                    self.listing_footer(),
                    tr(k::LOGIN_FILTERED_FOOTER_MIN).to_string(),
                ],
                width,
            );
        }
        let (compact_key, min_key) = if self.list_is_logout {
            (k::LOGIN_LOGOUT_FOOTER_COMPACT, k::LOGIN_LOGOUT_FOOTER_MIN)
        } else {
            (k::LOGIN_LISTING_FOOTER_COMPACT, k::LOGIN_LISTING_FOOTER_MIN)
        };
        let extras = self.listing_footer_extras();
        let mut compact = tr(compact_key).to_string();
        compact.push_str(&extras);
        // 再窄一档：同一组核心键 + 短标签的 gg/G 与 v（不折行，44 列仍能
        // 同时看到 Enter/Esc/gg/G/v）。
        let mut tight = tr(compact_key).to_string();
        if self.visible_row_count() > 1 {
            tight.push_str(" · gg/G");
        }
        if self.visible_row_count() > 0 {
            tight.push_str(" · v");
        }
        let min = tr(min_key).to_string();
        fit_hint_line(&[self.listing_footer(), compact, tight, min], width)
    }

    /// 列表 footer 的可选提示段（`gg/G` 只在多行列表有意义；`v 详情` 只在
    /// 有选中行时可用）。
    fn listing_footer_extras(&self) -> String {
        let mut extras = String::new();
        if self.visible_row_count() > 1 {
            extras.push_str(" · ");
            extras.push_str(tr(k::LOGIN_GOTO_HINT));
        }
        if self.visible_row_count() > 0 {
            extras.push_str(" · ");
            extras.push_str(tr(k::LOGIN_DETAILS_HINT));
        }
        extras
    }

    /// 状态列的图例（只在可见行真有用到符号时出现）：`✓` = 已登录或已配
    /// 置（本机凭据事实，不推断远端有效）；`?` = 状态读不到。用留白分隔，
    /// 不用中点；未配置/未登录行不写字样，所以无需图例。
    fn legend_line(&self) -> Option<Line<'static>> {
        let ready = self.visible_rows().any(|row| {
            matches!(
                row.status,
                Some(LoginRowStatus::SignedIn | LoginRowStatus::Configured)
            )
        });
        let unknown = self
            .visible_rows()
            .any(|row| row.status == Some(LoginRowStatus::Unknown));
        if !ready && !unknown {
            return None;
        }
        let palette = crate::theme::palette();
        // 与名称列同一起点（gutter 4 格），读起来是表格的注脚而不是另一行。
        let mut parts: Vec<Span<'static>> = vec![Span::raw("    ")];
        if ready {
            parts.push(Span::styled(
                tr(k::LOGIN_LEGEND_READY).to_string(),
                Style::default().fg(palette.accent_success),
            ));
        }
        if unknown {
            if !parts.is_empty() {
                parts.push(Span::raw("   "));
            }
            parts.push(Span::styled(
                tr(k::LOGIN_LEGEND_UNKNOWN).to_string(),
                Style::default().fg(palette.accent_system),
            ));
        }
        Some(Line::from(parts))
    }

    /// text/secret 输入行：secret 按字符数打 `•`（`chars().count()`，不是
    /// 字节数 —— CJK/多字节输入的掩码长度必须等于字符数）；text 原样回显。
    /// 空输入显示 placeholder（载荷给）或中性提示（i18n 兜底），带光标字
    /// 符 `▌`（resume 搜索行同款）。
    fn input_line(&self, prompt: &LoginPrompt) -> Line<'static> {
        let masked = prompt.kind == LoginPromptKind::Secret;
        if self.input.is_empty() {
            let placeholder = prompt
                .placeholder
                .as_deref()
                .filter(|text| !text.is_empty())
                .map(|text| format!("  {text}▌"))
                .unwrap_or_else(|| tr(k::LOGIN_INPUT_HINT).to_string());
            return muted_line(placeholder);
        }
        let shown = if masked {
            "•".repeat(self.input.chars().count())
        } else {
            self.input.clone()
        };
        Line::from(Span::styled(format!("  {shown}▌"), crate::theme::info()))
    }

    /// waiting_browser 的复制面（`c`）：URL 连同 device code；URL 缺席时零
    /// 动作（不静默复制半份）。
    pub(crate) fn browser_url(&self) -> Option<String> {
        self.browser
            .as_ref()?
            .url
            .clone()
            .filter(|url| !url.trim().is_empty())
    }

    fn browser_code(&self) -> Option<String> {
        self.browser
            .as_ref()?
            .code
            .clone()
            .filter(|code| !code.trim().is_empty())
    }
}

/// Esc（无修饰）或 Ctrl+C —— waiting_browser / completing 两相的取消键对
/// （合同 §4：模态内 Ctrl+C 空闲被收编为取消，退出键是 Ctrl+Q×2/Ctrl+D）。
fn is_login_cancel_key(key: &KeyEvent) -> bool {
    (key.code == KeyCode::Esc && key.modifiers == KeyModifiers::NONE)
        || (key.code == KeyCode::Char('c') && key.modifiers == KeyModifiers::CONTROL)
}

/// 带命令/控制修饰的按键不进本面板的编辑语义（一律吞掉）；SHIFT 放行 ——
/// 大写字母在多数终端带 SHIFT 送达（resume_picker 同款）。
fn has_command_modifier(key: &KeyEvent) -> bool {
    key.modifiers
        .intersects(KeyModifiers::CONTROL | KeyModifiers::SUPER | KeyModifiers::ALT)
}

fn login_row_style(here: bool) -> Style {
    let base = crate::theme::picker_label(here);
    if here {
        base.patch(crate::theme::selection_row_style())
    } else {
        base
    }
}

/// 光标 gutter（2 格留白 + 标记 + 1 格间距）。
const LOGIN_ROW_GUTTER_W: usize = 4;
/// 列间留白（中点分隔换成留白）。
const LOGIN_COL_GAP: usize = 2;
/// 名称列下限/上限：下限保证短名也有可读的列宽，上限防一个超长名把方式列
/// 挤没；总宽再由可用宽度进一步收缩（`LoginTableLayout`）。
const LOGIN_NAME_MIN: usize = 6;
const LOGIN_NAME_MAX: usize = 24;
/// 方式列下限/上限：放不下时先收窄方式列，再不行整列让位（窄屏优先保住
/// 名称与状态标记）。
const LOGIN_METHOD_MIN: usize = 8;
const LOGIN_METHOD_MAX: usize = 32;
/// 状态列的符号：只用可确证事实 —— 已登录/已配置 = `✓`，未知 = `?`
/// （未配置/未登录不写字样，没有符号可标）。
const LOGIN_STATUS_READY: &str = "✓";
const LOGIN_STATUS_UNKNOWN: &str = "?";

/// 列表三列的列宽（单元格数；`0` = 该列不渲染）。由**全量行**的内容和
/// 可用宽度算出，本地过滤/光标移动不改变它 —— 列表不会逐帧跳动。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LoginTableLayout {
    name_w: usize,
    method_w: usize,
    status_w: usize,
}

impl LoginTableLayout {
    fn for_rows(rows: &[LoginListRow], available_width: Option<usize>) -> Self {
        let name_max = rows
            .iter()
            .map(|row| display_width(&row.label))
            .max()
            .unwrap_or(0);
        let method_max = rows
            .iter()
            .filter_map(|row| row.detail.as_deref())
            .map(display_width)
            .max()
            .unwrap_or(0);
        let status_max = rows
            .iter()
            .map(|row| display_width(status_label(row.status)))
            .max()
            .unwrap_or(0);
        let natural_name_w = name_max.clamp(LOGIN_NAME_MIN, LOGIN_NAME_MAX);
        let mut name_w = natural_name_w;
        let mut method_w = if method_max == 0 {
            0
        } else {
            method_max.clamp(LOGIN_METHOD_MIN, LOGIN_METHOD_MAX)
        };
        let mut status_w = status_max;
        let Some(budget) = available_width else {
            return Self {
                name_w,
                method_w,
                status_w,
            };
        };
        // 收缩次序：名称列最多占可用宽的 2/5（给方式列留出可读空间），
        // 方式列可缩到下限、再不够就整列让位并把空间还给名称；状态标记最后
        // 处理（极端窄屏才截断，符号本身优先保留）。
        let total = |name_w: usize, method_w: usize, status_w: usize| {
            LOGIN_ROW_GUTTER_W
                + name_w
                + if method_w > 0 {
                    LOGIN_COL_GAP + method_w
                } else {
                    0
                }
                + if status_w > 0 {
                    LOGIN_COL_GAP + status_w
                } else {
                    0
                }
        };
        if method_w > 0 {
            name_w = name_w.min((budget * 2 / 5).max(LOGIN_NAME_MIN));
            let room = budget.saturating_sub(total(name_w, 0, status_w) + LOGIN_COL_GAP);
            method_w = if room >= LOGIN_METHOD_MIN {
                room.min(method_w)
            } else {
                0
            };
        }
        // 定完方式列后把余量还给名称：方式列让位（窄屏）或已够宽时都不留
        // 无主空白，名称也能少截一点。
        name_w = natural_name_w.min(budget.saturating_sub(total(0, method_w, status_w)));
        if total(name_w, method_w, status_w) > budget {
            name_w = budget.saturating_sub(total(0, method_w, status_w));
        }
        if status_w > 0 {
            let room = budget.saturating_sub(total(name_w.max(1), method_w, 0) + LOGIN_COL_GAP);
            status_w = status_w.min(room.max(1));
        }
        Self {
            name_w,
            method_w,
            status_w,
        }
    }
}

/// 状态列的文案（`""` = 该行不写字样）。
fn status_label(status: Option<LoginRowStatus>) -> &'static str {
    match status {
        Some(LoginRowStatus::SignedIn | LoginRowStatus::Configured) => LOGIN_STATUS_READY,
        Some(LoginRowStatus::ConfiguredNotEnabled) => tr(k::LOGIN_ROW_CONFIGURED_NOT_ENABLED),
        Some(LoginRowStatus::Unknown) => LOGIN_STATUS_UNKNOWN,
        // 未配置 / 未登录与「载荷没给状态」都不写字样：不宣称未配置，也不
        // 把缺席伪装成任一确定值。
        Some(LoginRowStatus::NotConfigured | LoginRowStatus::SignedOut) | None => "",
    }
}

/// 状态的**完整**文案（详情视图用；列表宽度只放得下符号与短词）。
fn status_full_label(status: Option<LoginRowStatus>) -> &'static str {
    match status {
        Some(LoginRowStatus::SignedIn) => tr(k::LOGIN_STATUS_SIGNED_IN),
        Some(LoginRowStatus::SignedOut) => tr(k::LOGIN_STATUS_SIGNED_OUT),
        Some(LoginRowStatus::Configured) => tr(k::LOGIN_STATUS_CONFIGURED),
        Some(LoginRowStatus::NotConfigured) => tr(k::LOGIN_STATUS_NOT_CONFIGURED),
        Some(LoginRowStatus::ConfiguredNotEnabled) => tr(k::LOGIN_STATUS_CONFIGURED_NOT_ENABLED),
        Some(LoginRowStatus::Unknown) => tr(k::LOGIN_STATUS_UNKNOWN),
        // 载荷没给状态：不冒充任一确定值。
        None => tr(k::LOGIN_STATUS_ABSENT),
    }
}

/// 状态列样式（字形本身已区分语义，颜色只是一层强调；✓ 不表示远端验证）。
fn status_style(status: Option<LoginRowStatus>) -> Style {
    let palette = crate::theme::palette();
    match status {
        Some(LoginRowStatus::SignedIn | LoginRowStatus::Configured) => {
            Style::default().fg(palette.accent_success)
        }
        Some(LoginRowStatus::ConfiguredNotEnabled) => Style::default().fg(palette.warning),
        Some(LoginRowStatus::Unknown) => Style::default().fg(palette.accent_system),
        _ => Style::default(),
    }
}

/// 一条登录目标行（三列：名称 / 方式 / 状态）。整行（含留白填充）共用行
/// 样式，选中行是连续的一整条选中底 + `▎` 标记；方式列在选中行上提亮。
/// 选中底只由行样式承载一次，各单元格不再叠旧底色（不再出现双色）。
fn row_line(
    row: &LoginListRow,
    here: bool,
    layout: LoginTableLayout,
    width: Option<usize>,
) -> Line<'static> {
    let row_style = login_row_style(here);
    let mut spans: Vec<Span<'static>> = vec![Span::styled(
        format!(
            "  {} ",
            if here {
                crate::theme::glyph(|g| &g.selection_bar)
            } else {
                " "
            }
        ),
        row_style,
    )];
    spans.push(Span::styled(pad_cell(&row.label, layout.name_w), row_style));
    if layout.method_w > 0 {
        spans.push(Span::styled(" ".repeat(LOGIN_COL_GAP), row_style));
        let method_style = if here {
            crate::theme::primary_text()
        } else {
            crate::theme::muted()
        };
        spans.push(Span::styled(
            pad_cell(row.detail.as_deref().unwrap_or(""), layout.method_w),
            method_style,
        ));
    }
    if layout.status_w > 0 {
        spans.push(Span::styled(" ".repeat(LOGIN_COL_GAP), row_style));
        spans.push(Span::styled(
            pad_left_cell(status_label(row.status), layout.status_w),
            status_style(row.status),
        ));
    }
    let line = Line::from(spans);
    if here {
        crate::selection::selected(line, width.unwrap_or(usize::MAX))
    } else {
        line
    }
}

/// 单行文本的显示宽度（CJK/emoji 按终端列算，不按字节/字符数）。
fn display_width(text: &str) -> usize {
    UnicodeWidthStr::width(text)
}

/// 截断到 `width` 显示列（宽字符不劈半；有截断时留一格给 `…`）。超长名/
/// 超长方式在窄屏上收缩，状态标记仍留在同一行。
fn truncate_cell(text: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    if display_width(text) <= width {
        return text.to_string();
    }
    let budget = width - 1;
    let mut used = 0usize;
    let mut out = String::new();
    for ch in text.chars() {
        let cell = UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + cell > budget {
            break;
        }
        used += cell;
        out.push(ch);
    }
    // 不留「空格 + …」的毛边（截断点落在词间空格时）。
    while out.ends_with(' ') {
        out.pop();
    }
    out.push('…');
    out
}

/// 左对齐单元格：截断后补空格到列宽（让同一列的后继列对齐）。
fn pad_cell(text: &str, width: usize) -> String {
    let fitted = truncate_cell(text, width);
    let pad = width.saturating_sub(display_width(&fitted));
    format!("{fitted}{}", " ".repeat(pad))
}

/// 右对齐单元格（状态列）：前置空格，行尾不留空格。
fn pad_left_cell(text: &str, width: usize) -> String {
    let fitted = truncate_cell(text, width);
    let pad = width.saturating_sub(display_width(&fitted));
    format!("{}{fitted}", " ".repeat(pad))
}

/// select 选项行：`▎` 标记 + label 列 + description（留白分隔）。label
/// 列按本轮全部选项对齐，选中行补满面板宽度；description 变窄时先截断，
/// 关键动作（label）不被挤走。
fn option_line(
    option: &LoginPromptOption,
    here: bool,
    label_w: usize,
    width: Option<usize>,
) -> Line<'static> {
    let row_style = login_row_style(here);
    let marker = crate::selection::marker(here, crate::theme::glyph(|g| &g.selection_bar));
    let mut spans: Vec<Span<'static>> = vec![Span::styled(marker, row_style)];
    let bounded = width.is_some();
    spans.push(Span::styled(
        if bounded {
            crate::selection::pad_cell(&option.label, label_w)
        } else {
            option.label.clone()
        },
        row_style,
    ));
    if let Some(description) = option
        .description
        .as_deref()
        .filter(|text| !text.is_empty())
    {
        let budget = width.map(|total| {
            total.saturating_sub(
                crate::selection::MARKER_GUTTER + label_w + crate::selection::COLUMN_GAP,
            )
        });
        if budget != Some(0) {
            spans.push(Span::styled(
                " ".repeat(crate::selection::COLUMN_GAP),
                row_style,
            ));
            let text = match (bounded, budget) {
                (true, Some(budget)) => crate::selection::truncate(description, budget.max(1)),
                _ => description.to_string(),
            };
            spans.push(Span::styled(text, crate::theme::muted()));
        }
    }
    let line = Line::from(spans);
    if here {
        crate::selection::selected(line, width.unwrap_or(usize::MAX))
    } else {
        line
    }
}

/// prompt / browser message 行（accent_system 加粗，resume 的 prompt 行
/// 同款）。
fn message_line(text: &str) -> Line<'static> {
    Line::from(Span::styled(
        text.to_string(),
        crate::theme::system().add_modifier(Modifier::BOLD),
    ))
}

/// 载荷 `revision`（单调计数）→ `u32`；缺失/畸形/超界 → None。
fn parse_revision(obj: &Map<String, Value>) -> Option<u32> {
    obj.get("revision")
        .and_then(|v| v.as_u64())
        .and_then(|v| u32::try_from(v).ok())
}

/// 载荷 `list.rows` → 行表：缺 `id` / 空 id 的项跳过（不可寻址的行没有选
/// 择语义）。行表保持载荷序原样（排序权属在 TS）。
fn parse_rows(obj: &Map<String, Value>) -> Vec<LoginListRow> {
    let mut rows = Vec::new();
    let Some(raw) = obj
        .get("list")
        .and_then(|list| list.get("rows"))
        .and_then(|v| v.as_array())
    else {
        return rows;
    };
    for item in raw {
        let Some(item) = item.as_object() else {
            continue;
        };
        let Some(id) = item.get("id").and_then(|v| v.as_str()) else {
            continue;
        };
        if id.is_empty() {
            continue;
        }
        rows.push(LoginListRow {
            id: id.to_string(),
            label: item
                .get("label")
                .and_then(|v| v.as_str())
                .unwrap_or(id)
                .to_string(),
            detail: item
                .get("detail")
                .and_then(|v| v.as_str())
                .filter(|text| !text.is_empty())
                .map(String::from),
            kind: item
                .get("kind")
                .and_then(|v| v.as_str())
                .filter(|text| !text.is_empty())
                .map(String::from),
            status: match item.get("status").and_then(|v| v.as_str()) {
                Some("signed-out") => Some(LoginRowStatus::SignedOut),
                Some("signed-in") => Some(LoginRowStatus::SignedIn),
                Some("configured") => Some(LoginRowStatus::Configured),
                Some("not-configured") => Some(LoginRowStatus::NotConfigured),
                Some("configured-not-enabled") => Some(LoginRowStatus::ConfiguredNotEnabled),
                Some("unknown") => Some(LoginRowStatus::Unknown),
                _ => None,
            },
        });
    }
    rows
}

/// 载荷 `list.focusIds` → 按名命令的初始可见集（只收非空字符串 id；
/// 畸形项跳过——不可寻址的行 id 本来也 R 不选）。
fn parse_focus_ids(obj: &Map<String, Value>) -> Vec<String> {
    let Some(raw) = obj
        .get("list")
        .and_then(|list| list.get("focusIds"))
        .and_then(|v| v.as_array())
    else {
        return Vec::new();
    };
    raw.iter()
        .filter_map(|value| value.as_str())
        .filter(|id| !id.is_empty())
        .map(String::from)
        .collect()
}

/// 载荷 `list.emptyHint`。
fn parse_empty_hint(obj: &Map<String, Value>) -> Option<String> {
    obj.get("list")
        .and_then(|list| list.get("emptyHint"))
        .and_then(|v| v.as_str())
        .filter(|text| !text.is_empty())
        .map(String::from)
}

/// 载荷 `prompt` → 输入面；未知 `kind` → None（相位保持 prompting 的降级
/// 渲染，Esc 仍可取消）。
fn parse_prompt(obj: &Map<String, Value>) -> Option<LoginPrompt> {
    let prompt = obj.get("prompt")?;
    let kind = match prompt.get("kind").and_then(|v| v.as_str())? {
        "text" => LoginPromptKind::Text,
        "secret" => LoginPromptKind::Secret,
        "select" => LoginPromptKind::Select,
        _ => return None,
    };
    let mut options = Vec::new();
    if let Some(raw) = prompt.get("options").and_then(|v| v.as_array()) {
        for item in raw {
            let Some(item) = item.as_object() else {
                continue;
            };
            let Some(id) = item.get("id").and_then(|v| v.as_str()) else {
                continue;
            };
            if id.is_empty() {
                continue;
            }
            options.push(LoginPromptOption {
                id: id.to_string(),
                label: item
                    .get("label")
                    .and_then(|v| v.as_str())
                    .unwrap_or(id)
                    .to_string(),
                description: item
                    .get("description")
                    .and_then(|v| v.as_str())
                    .filter(|text| !text.is_empty())
                    .map(String::from),
            });
        }
    }
    Some(LoginPrompt {
        kind,
        message: prompt
            .get("message")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        placeholder: prompt
            .get("placeholder")
            .and_then(|v| v.as_str())
            .filter(|text| !text.is_empty())
            .map(String::from),
        options,
    })
}

/// 载荷 `browser` → waiting_browser 面。
fn parse_browser(obj: &Map<String, Value>) -> Option<LoginBrowser> {
    let browser = obj.get("browser")?;
    Some(LoginBrowser {
        message: browser
            .get("message")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        url: browser
            .get("url")
            .and_then(|v| v.as_str())
            .filter(|text| !text.is_empty())
            .map(String::from),
        code: browser
            .get("code")
            .and_then(|v| v.as_str())
            .filter(|text| !text.is_empty())
            .map(String::from),
    })
}

/// 载荷 `completing.message`。
fn parse_completing(obj: &Map<String, Value>) -> Option<String> {
    obj.get("completing")
        .and_then(|completing| completing.get("message"))
        .and_then(|v| v.as_str())
        .filter(|text| !text.is_empty())
        .map(String::from)
}

/// 载荷是否携带**有效**的结算信号：`settled` 存在且是 JSON **对象**。
///
/// `"settled": null`（或数字/字符串/数组）是畸形载荷 —— 判据要求「有结算段」
/// 而不是「有 `settled` 这个键」，否则一帧 `{"revision":6,"settled":null}`
/// 就会关掉已打开的浮层（对抗矩阵抓到的原始行为）。
fn is_settled_signal(obj: &Map<String, Value>) -> bool {
    obj.get("settled").is_some_and(|value| value.is_object())
}

/// 载荷 `settled` → 结算面（只陈述可确证事实的文案与 tone）。
fn parse_settled(obj: &Map<String, Value>) -> Option<LoginSettled> {
    let settled = obj.get("settled")?;
    Some(LoginSettled {
        outcome: settled
            .get("outcome")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        message: settled
            .get("message")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        tone: settled
            .get("tone")
            .and_then(|v| v.as_str())
            .unwrap_or("neutral")
            .to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn payload(count: usize) -> Value {
        let rows: Vec<Value> = (0..count)
            .map(|index| {
                json!({
                    "id": format!("target-{index}"),
                    "label": format!("目标 {index:02}"),
                    "detail": format!("method-{index}"),
                    "status": if index % 2 == 0 { "configured" } else { "unknown" },
                })
            })
            .collect();
        json!({
            "revision": 1,
            "phase": "listing",
            "title": "登录",
            "list": { "rows": rows, "filter": "" }
        })
    }

    fn open(count: usize) -> LoginModal {
        LoginModal::from_payload(&payload(count)).expect("listing opens")
    }

    #[test]
    fn filter_changes_keep_the_same_visible_target_or_fall_back_to_the_first() {
        let mut modal = open(4);
        // 光标走到 target-2，再输入只命中它的查询：选中身份跨过滤保留。
        modal.handle_key(&key(KeyCode::Down));
        modal.handle_key(&key(KeyCode::Down));
        assert_eq!(modal.selected_row_id().as_deref(), Some("target-2"));
        modal.handle_key(&key(KeyCode::Char('/')));
        modal.handle_key(&key(KeyCode::Char('2')));
        assert_eq!(modal.visible_row_count(), 1);
        assert_eq!(
            modal.selected_row_id().as_deref(),
            Some("target-2"),
            "仍可见的真实对象被保留"
        );
        // 查询改成只命中另一行：原行消失 → 回到首条匹配。
        modal.handle_key(&key(KeyCode::Backspace));
        modal.handle_key(&key(KeyCode::Char('3')));
        assert_eq!(modal.selected_row_id().as_deref(), Some("target-3"));
        // 零结果：没有可选项，Enter 零动作。
        modal.handle_key(&key(KeyCode::Char('z')));
        assert_eq!(modal.visible_row_count(), 0);
        assert!(modal.execute_selected().is_none());
    }

    #[test]
    fn click_selects_only_and_a_double_click_executes_the_target() {
        let mut modal = open(3);
        // 单击第二行：只选中，不发动作。
        assert!(modal.handle_click(Some(LoginHitRow::Row(1))).is_empty());
        assert_eq!(modal.selected_row_id().as_deref(), Some("target-1"));
        // 同一行的第二次单击 = Enter（login-select 携带行 id + revision）。
        let actions = modal.handle_click(Some(LoginHitRow::Row(1)));
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].r#type, "login-select");
        assert_eq!(actions[0].row_id.as_deref(), Some("target-1"));
        assert!(!modal.closed, "select 不关层（结算帧才关）");
        // 点到别处不算双击；不可点击行零消费。
        let mut modal = open(3);
        assert!(modal.handle_click(Some(LoginHitRow::Row(0))).is_empty());
        assert!(modal.handle_click(Some(LoginHitRow::Row(2))).is_empty());
        assert!(modal.handle_click(Some(LoginHitRow::None)).is_empty());
        // 搜索行单击聚焦查询（与 `/` 同一入口）。
        assert!(modal.handle_click(Some(LoginHitRow::Search)).is_empty());
        assert!(modal.filter_focused);
    }

    #[test]
    fn wheel_scrolls_the_viewport_only_and_enter_reveals_before_executing() {
        let mut modal = open(20);
        modal.cursor.place(8, 20);
        // 上一帧窗口停在首屏（光标在屏外时被滚轮拆开）。
        modal.viewport.track(0..5);
        modal.handle_wheel(3);
        assert_eq!(modal.cursor.cursor(), 8, "滚轮不改选中");
        assert!(!modal.viewport.following());
        // 选中被滚出屏幕：第一次 Enter 只把窗口交回跟随，不发动作。
        assert!(modal.handle_key(&key(KeyCode::Enter)).is_empty());
        assert!(!modal.closed);
        assert!(modal.viewport.following(), "第一次 Enter 显露选中");
        // 再 Enter 才真正登录。
        let actions = modal.handle_key(&key(KeyCode::Enter));
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].row_id.as_deref(), Some("target-8"));
    }

    #[test]
    fn a_select_option_is_a_real_button_for_clicks() {
        let mut modal = LoginModal::from_payload(&json!({
            "revision": 4,
            "phase": "prompting",
            "prompt": {
                "kind": "select",
                "message": "选择登录方式",
                "options": [
                    { "id": "browser", "label": "浏览器授权" },
                    { "id": "device", "label": "设备码" },
                ],
            },
        }))
        .expect("prompting opens");
        let actions = modal.handle_click(Some(LoginHitRow::Option(1)));
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].r#type, "login-answer");
        assert_eq!(actions[0].value.as_deref(), Some("device"));
        assert_eq!(modal.option_cursor, 1);
        // 文本/secret 相位没有可点选项（点击绝不经此通道带走明文）。
        let mut text = LoginModal::from_payload(&json!({
            "revision": 5,
            "phase": "prompting",
            "prompt": { "kind": "secret", "message": "API key" },
        }))
        .unwrap();
        assert!(text.handle_click(Some(LoginHitRow::Option(0))).is_empty());
    }

    #[test]
    fn details_open_at_the_top_scroll_and_restore_the_list_window_on_close() {
        let mut modal = open(20);
        modal.cursor.place(8, 20);
        modal.viewport.wheel(5, 20);
        let saved = modal.viewport;
        modal.handle_key(&KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL));
        assert_eq!(modal.details.as_deref(), Some("target-8"));
        assert_eq!(modal.details_viewport.anchor(), 0, "首次打开从正文起点");
        assert!(!modal.details_viewport.following());
        modal.handle_key(&key(KeyCode::Down));
        assert_eq!(modal.details_viewport.anchor(), 1);
        modal.handle_wheel(3);
        assert!(modal.details_viewport.anchor() > 1, "滚轮阅读详情");
        assert_eq!(modal.cursor.cursor(), 8, "详情滚动不改列表选中");
        modal.handle_key(&key(KeyCode::Esc));
        assert!(modal.details.is_none());
        assert_eq!(modal.viewport, saved, "关闭恢复原列表窗口");
        assert_eq!(modal.cursor.cursor(), 8);
    }

    #[test]
    fn details_show_the_full_target_and_esc_returns_without_acting() {
        let mut modal = open(2);
        modal.handle_key(&KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL));
        assert_eq!(modal.details.as_deref(), Some("target-0"));
        let text = modal
            .render_lines_width(None)
            .iter()
            .map(|line| line.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains(tr(k::LOGIN_DETAILS_TITLE)), "{text}");
        assert!(text.contains("目标 00"), "完整 label: {text}");
        assert!(text.contains(tr(k::LOGIN_STATUS_CONFIGURED)), "{text}");
        // 详情里 Enter 不发起登录，Esc 返回列表。
        assert!(modal.handle_key(&key(KeyCode::Enter)).is_empty());
        assert!(modal.details.is_some());
        assert!(modal.handle_key(&key(KeyCode::Esc)).is_empty());
        assert!(modal.details.is_none());
        assert!(!modal.closed);
    }

    #[test]
    fn selected_listing_row_has_one_full_width_band_and_no_old_cell_fill() {
        let modal = open(3);
        let lines = modal.render_lines_width(Some(80));
        let selected = lines
            .iter()
            .find(|line| line.to_string().contains('▎'))
            .expect("selected login row");
        assert_eq!(selected.width(), 80, "selected row fills the panel width");
        assert_eq!(
            selected.style.bg,
            Some(crate::theme::selection_row_bg()),
            "selected row uses the shared focus fill"
        );
        let mut backgrounds: Vec<Option<Color>> = selected
            .spans
            .iter()
            .map(|span| span.style.bg)
            .filter(|bg| *bg != None)
            .collect();
        backgrounds.sort_by_key(|bg| format!("{bg:?}"));
        backgrounds.dedup();
        assert_eq!(
            backgrounds,
            vec![Some(crate::theme::selection_row_bg())],
            "no second (old bg_light) fill remains under the shared band"
        );
        for span in &selected.spans {
            if let Some(fg) = span.style.fg {
                assert!(
                    crate::theme::is_selection_foreground(fg),
                    "selected row foreground resolves readable: {span:?}"
                );
            }
        }
    }
}
