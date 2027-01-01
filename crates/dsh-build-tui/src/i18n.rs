//! 轻量 i18n —— 用户可见 chrome 文案的中英双语键表。
//!
//! 设计（rev 4⑥ 决策）：
//! - **自建、零依赖**：不走 i18n crate；`zh`/`en` 两组 locale 各一张查表
//!   （`TABLE`：`(key, zh, en)` 三元组，按键名排序 + 二分查找）。键名跨批
//!   稳定（4 新增文案沿用同一张表），en 缺键回退 zh，zh 也缺则原样
//!   返回键名（缺键永不 panic、永不静默丢行）。
//! - **locale 来源（单一事实源）**：language 设置项（`dsh-build` namespace
//!   的 `language: system|zh|en`，configStore 持久化）。TS 解析 effective
//!   language 后把 `locale` 字段带进 `status_snapshot.values` 推给 Rust；
//!   Rust 收到即 `set_locale`，下一帧全 UI 换语言。推送到达前（首帧/启动
//!   picker），Rust 按环境推断（`LANG`/`LC_ALL`：`zh*` → zh，其他 → en）
//!   ——「跟随系统」即默认值，不落盘。
//! - **英文基准（AGENTS.md Grok-first）**：Grok 有英文原文的键照抄原串
//!   （`No todo items.` / `All done.` / `{c} cancelled.` / `{d} done.
//!   {c} cancelled.` / `Worked for {d}`）；无对应物的键用准确直译。
//! - **复数**：不引 plural 库，按键位分支 —— `tr_count(one, other, n)`：
//!   `n == 1` 取 one 键，否则取 other 键（zh 两键同值）。
//! - **线程模型**：locale 存 thread-local —— 生产 TUI 在专用线程上收事件
//!   与渲染（`lib.rs` 线程合同），读/写都在同一线程；测试里每个测试线程
//!   有独立 locale（默认 zh），互不串扰，无需全局锁。
//!
//! 已知边界：Fullscreen/Minimal 的**折叠期**字符串（node.title/body 在事
//! 件入折时定稿，如「上下文已压缩」）不随切换重排 —— 已折叠的历史块保留
//! 入折时语言，新事件与全部渲染期字符串（状态行/浮层/提示条/面板）即时切
//! 换。重折属于 resync 路径，不在本批范围。

use std::cell::Cell;

/// 界面语言。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Locale {
    /// 中文（现有文案为基准）。
    Zh,
    /// English（Grok 原文为基准）。
    En,
}

impl Locale {
    /// locale 代码（`status_snapshot.values.locale` 的合法值）。
    pub fn code(self) -> &'static str {
        match self {
            Locale::Zh => "zh",
            Locale::En => "en",
        }
    }

    /// 解析 locale 代码（只认 `zh`/`en` 精确值；其他 = None，保持现值）。
    pub fn from_code(code: &str) -> Option<Locale> {
        match code {
            "zh" => Some(Locale::Zh),
            "en" => Some(Locale::En),
            _ => None,
        }
    }
}

/// 环境推断（纯函数，可测）：`LC_ALL` 优先于 `LANG`（POSIX 优先级）；命中
/// 值以 `zh` 开头（`zh_CN.UTF-8` 等，大小写不敏感）→ zh；其余（含未设置）
/// → en。
pub fn locale_from_env(lang: Option<&str>, lc_all: Option<&str>) -> Locale {
    let probe = lc_all
        .filter(|v| !v.trim().is_empty())
        .or_else(|| lang.filter(|v| !v.trim().is_empty()));
    match probe {
        Some(value) if value.trim().to_ascii_lowercase().starts_with("zh") => Locale::Zh,
        _ => Locale::En,
    }
}

thread_local! {
    static LOCALE: Cell<Locale> = Cell::new(Locale::Zh);
}

/// 当前线程的界面 locale（TUI 渲染线程专用；测试线程各自独立）。
pub fn locale() -> Locale {
    LOCALE.with(Cell::get)
}

/// 切换界面 locale（下一帧生效 —— 渲染期查表，无需重启/重绘指令）。
pub fn set_locale(locale: Locale) {
    LOCALE.with(|cell| cell.set(locale));
}

pub(crate) struct LocaleOverride(Option<Locale>);

impl LocaleOverride {
    pub(crate) fn new(preview: Option<Locale>) -> Self {
        Self(preview.map(|preview| {
            let previous = locale();
            set_locale(preview);
            previous
        }))
    }
}

impl Drop for LocaleOverride {
    fn drop(&mut self) {
        if let Some(previous) = self.0 {
            set_locale(previous);
        }
    }
}

/// 启动时按进程环境初始化（TUI 线程首帧前调用；不落盘 —— 跟随系统）。
pub fn init_from_env() {
    let locale = locale_from_env(
        std::env::var("LANG").ok().as_deref(),
        std::env::var("LC_ALL").ok().as_deref(),
    );
    set_locale(locale);
}

/// 应用 `status_snapshot.values.locale` 携带的 locale 代码（TS 单一事实源的
/// 推送面）。合法值才生效；返回是否发生了切换（调用方可据此标脏重绘）。
pub fn apply_locale_code(code: Option<&str>) -> bool {
    let Some(parsed) = code.and_then(Locale::from_code) else {
        return false;
    };
    let changed = parsed != locale();
    if changed {
        set_locale(parsed);
    }
    changed
}

// 键表（唯一声明处：宏同时生成键名常量与表行；按键名排序，测试兜底校验）

/// 键表声明宏：每行 `(CONST, "key", "zh", "en")` 同时生成
/// - `k::CONST`（键名常量，跨批稳定，调用点唯一书写处）；
/// - `TABLE` 行（`en == ""` 表示该键英文态回退中文）。
macro_rules! strings {
    ($(($const_name:ident, $key:literal, $zh:literal, $en:literal)),* $(,)?) => {
        /// 键名常量（稳定；/4 新增文案沿用本表）。
        pub mod k {
            $(pub const $const_name: &str = $key;)*
        }

        /// `(key, zh, en)` 全表（按键名字典序；`en == ""` → 查表回退 zh）。
        pub(crate) const TABLE: &[(&str, &str, &str)] = &[
            $(($key, $zh, $en),)*
        ];
    };
}

strings! {
    // 通用
    (COMMON_CURRENT, "common.current", "（当前）", "(current)"),
    (COMMON_UNKNOWN_ERROR, "common.unknown_error", "未知错误", "Unknown error"),
    (COMMON_BYTES, "common.bytes", "{n} 字节", "{n} bytes"),
    (COMMON_TMP_FILE, "common.tmp_file", "临时文件", "temporary file"),

    // 状态行（/statusline 条目值格式化）
    (STATUS_GIT_DIRTY, "status.git_dirty", "工作区有改动", "workspace dirty"),
    (STATUS_CLEAN, "status.clean", "干净", "clean"),
    (STATUS_TURNS, "status.turns", "{n} 轮", "{n} turns"),
    (STATUS_STEPS, "status.steps", "{n} 步", "{n} steps"),
    (STATUS_TURN_ELAPSED, "status.turn_elapsed", "运行 {d}", "ran {d}"),
    (STATUS_TASKS_ONE, "status.tasks_one", "{n} 个任务", "1 task"),
    (STATUS_TASKS_OTHER, "status.tasks_other", "{n} 个任务", "{n} tasks"),
    // 其他活会话状态段（忙时切换提示；状态行直接消费
    // status_snapshot.values.otherSessions，TS 侧唯一计算供数）。
    (STATUS_OTHER_RUNNING_ONE, "status.other_running_one", "后台 {n} 会话在跑", "1 session running"),
    (STATUS_OTHER_RUNNING_OTHER, "status.other_running_other", "后台 {n} 会话在跑", "{n} sessions running"),
    (STATUS_OTHER_WAITING_ONE, "status.other_waiting_one", "后台 {n} 会话待处理", "1 session waiting"),
    (STATUS_OTHER_WAITING_OTHER, "status.other_waiting_other", "后台 {n} 会话待处理", "{n} sessions waiting"),
    (STATUS_LLM_TIME, "status.llm_time", "LLM {d}", "LLM {d}"),
    (STATUS_TOOL_TIME, "status.tool_time", "工具调用 {d}", "tools {d}"),
    (STATUS_AVG_TTFT, "status.avg_ttft", "首 token 平均 {d}", "avg first token {d}"),
    (STATUS_CACHE_HIT, "status.cache_hit", "缓存命中 {pct}%", "cache hit {pct}%"),
    (STATUS_INPUT_TOKENS, "status.input_tokens", "输入 {n} tok", "in {n} tok"),
    (STATUS_OUTPUT_TOKENS, "status.output_tokens", "输出 {n} tok", "out {n} tok"),
    (STATUS_CONTEXT, "status.context", "上下文 {parts}", "ctx {parts}"),

    (GOAL_NAME, "goal.name", "目标", "Goal"),
    (GOAL_PHASE_READY, "goal.phase.ready", "自动续行已启用", "Auto-ready"),
    (GOAL_PHASE_REOPENED, "goal.phase.reopened", "待续行", "Needs resume"),
    (GOAL_PHASE_ACTIVE, "goal.phase.active", "进行中", "Active"),
    (GOAL_PHASE_PAUSED, "goal.phase.paused", "已暂停", "Paused"),
    (GOAL_PHASE_BLOCKED, "goal.phase.blocked", "已阻塞", "Blocked"),
    (GOAL_PHASE_COMPLETE, "goal.phase.complete", "已完成", "Complete"),
    (GOAL_ARMED, "goal.armed", "本进程已启用自动续行", "Automatic continuation armed"),
    (GOAL_DISARMED, "goal.disarmed", "本进程未启用自动续行", "Automatic continuation disarmed"),
    (GOAL_ROUNDS, "goal.rounds", "轮次 {rounds}", "Rounds {rounds}"),
    (GOAL_RESUME, "goal.resume", "输入 /goal resume 继续", "Use /goal resume to continue"),
    (GOAL_DETAIL_KEY, "goal.detail_key", "Ctrl+O 详情", "Ctrl+O details"),
    (PLAN_ACTIVE, "plan.active", "Plan", "Plan"),
    (PLAN_PENDING_ON, "plan.pending_on", "Plan（待开启）", "Plan (pending on)"),
    (PLAN_PENDING_OFF, "plan.pending_off", "Plan（待退出）", "Plan (pending off)"),
    (PLAN_REVIEW_POLICY, "plan.review_policy", "批准待本轮下步接纳才退出 · 关闭本轮保留模式", "Exit on the next accepted step this turn. Closing ends the turn in plan mode."),
    (PLAN_REVIEW_PREVIEW, "plan.review_preview", "▎ 预览本次反馈", "▎ Preview feedback"),
    (PLAN_REVIEW_PREVIOUS, "plan.review_previous", "▎ 上份反馈 · 只读", "▎ Previous feedback · read only"),
    (PLAN_REVIEW_SAVED, "plan.review_saved", "上份反馈已保留，打开新方案可取回", "Previous feedback saved for the new plan"),
    (PLAN_REVIEW_RECOVER, "plan.review_recover", "p 查看上份反馈", "p view previous feedback"),
    (PLAN_REVIEW_RECOVER_KEYS, "plan.review_recover_keys", "i 插入 · y 复制 · Esc 返回 · ↑↓ 滚动", "i insert · y copy · Esc back · ↑↓ scroll"),
    (PLAN_REVIEW_COPY_KEYS, "plan.review_copy_keys", "y 复制 · Esc 返回 · ↑↓ 滚动", "y copy · Esc back · ↑↓ scroll"),
    (PLAN_REVIEW_PREVIEW_KEYS, "plan.review_preview_keys", "Enter 提交反馈 · Esc 编辑 · ↑↓ 滚动", "Enter submit · Esc edit · ↑↓ scroll"),
    (PLAN_REVIEW_EDIT_SHORT, "plan.review_edit_short", "Enter 预览 · Esc 返回", "Enter preview · Esc back"),
    (PLAN_REVIEW_SHORT, "plan.review_short", "Enter 确认 · Esc 暂放", "Enter select · Esc park"),
    (PLAN_REVIEW_APPROVED, "plan.review_approved", "已交批准 · 本轮下一步获接纳才退出计划模式", "Exit on next accepted step this turn"),
    (PLAN_REVIEW_CLOSED, "plan.review_closed", "已关闭本轮，保留计划模式 ASK_CANCELLED", "ASK_CANCELLED · turn closed, plan kept"),
    (PLAN_REVIEW_SENT, "plan.review_sent", "本次反馈已提交 · 继续规划", "Feedback sent · planning continues"),
    (PLAN_REVIEW_INTERRUPTED, "plan.review_interrupted", "计划评审已中断 · 未作决定", "Plan review interrupted · no decision"),
    (PLAN_REVIEW_INTERRUPTED_SAVED, "plan.review_interrupted_saved", "评审已中断 · 上份反馈已保留", "Interrupted · previous feedback saved"),
    (PLAN_REVIEW_AWAY, "plan.review_away", "{id} 的计划评审已暂放", "Plan review parked in {id}"),
    (PLAN_REVIEW_PROGRESS, "plan.review_progress", "{range} · 剩余 {left} 行", "{range} · {left} rows left"),
    (PLAN_REVIEW_TITLE, "plan.review.title", "计划评审", "Plan review"),
    (PLAN_REVIEW_READ, "plan.review.read", "阅读原文", "Read plan"),
    (PLAN_REVIEW_APPROVE, "plan.review.approve", "1 批准", "1 Approve"),
    (PLAN_REVIEW_CONTINUE, "plan.review.continue", "2 反馈", "2 Feedback"),
    (PLAN_REVIEW_CLOSE, "plan.review.close", "c 关闭", "c Close"),
    (PLAN_REVIEW_FEEDBACK, "plan.review.feedback", "▎ 本次反馈", "▎ Feedback on this plan"),
    (PLAN_REVIEW_KEYS, "plan.review.keys", "Enter 确认 · Esc 暂放 · Tab 选择 · ↑↓ 翻阅", "Enter select · Esc park · Tab focus · ↑↓ read"),
    (PLAN_REVIEW_EDIT_KEYS, "plan.review.edit_keys", "Enter 预览 · Ctrl+C 暂放保留 · Esc 返回 · Shift+Enter 换行", "Enter preview · Ctrl+C park with draft · Esc back · Shift+Enter newline"),
    (PLAN_REVIEW_PARKED, "plan.review.parked", "计划评审已暂放 · Tab 返回", "Plan review parked · Tab return"),

    // /usage 只读用量面板（会话统计 / Token / 上下文）
    (USAGE_TITLE, "usage.title", "用量", "Usage"),
    (USAGE_GROUP_SESSION, "usage.group_session", "会话统计", "Session stats"),
    (USAGE_GROUP_TOKENS, "usage.group_tokens", "Token 用量", "Token usage"),
    (USAGE_GROUP_CONTEXT, "usage.group_context", "上下文", "Context"),
    (USAGE_NO_DATA, "usage.no_data", "暂无数据", "no data"),
    (USAGE_APPROX, "usage.approx", "（近似）", "(approx.)"),
    (USAGE_TURNS, "usage.turns", "轮数", "Turns"),
    (USAGE_STEPS, "usage.steps", "步数", "Steps"),
    (USAGE_LLM_TIME, "usage.llm_time", "模型用时", "Model time"),
    (USAGE_TOOL_TIME, "usage.tool_time", "工具用时", "Tool time"),
    (USAGE_AVG_TTFT, "usage.avg_ttft", "平均首 Token 延迟", "Avg first-token latency"),
    (USAGE_TOK_PER_SEC, "usage.tok_per_sec", "输出速度", "Output speed"),
    (USAGE_INPUT_TOKENS, "usage.input_tokens", "输入 Token（未缓存）", "Input tokens (uncached)"),
    (USAGE_OUTPUT_TOKENS, "usage.output_tokens", "输出 Token", "Output tokens"),
    (USAGE_CACHE_HIT, "usage.cache_hit", "缓存命中率", "Cache hit rate"),
    (USAGE_CONTEXT_USED_LIMIT, "usage.context_used_limit", "已用 / 上限", "Used / limit"),
    (USAGE_GROUP_CONTEXT_DETAILS, "usage.context_details", "上下文组成", "Context breakdown"),
    (USAGE_CONTEXT_PCT, "usage.context_pct", "占用", "Occupancy"),
    (USAGE_CONTEXT_SYSTEM, "usage.context_system", "系统", "System"),
    (USAGE_CONTEXT_TOOLS, "usage.context_tools", "工具", "Tools"),
    (USAGE_CONTEXT_MESSAGES, "usage.context_messages", "消息", "Messages"),
    (USAGE_TURN_VALUE, "usage.turn_value", "{n}", "{n}"),
    (USAGE_STEP_VALUE, "usage.step_value", "{n}", "{n}"),
    (USAGE_ACCOUNT_BALANCE, "usage.account_balance", "DeepSeek 账号余额", "DeepSeek account balance"),
    (USAGE_FOOTER, "usage.footer", "↑↓ 滚动 · Esc 关闭", "↑↓ scroll · Esc close"),
    (SHEET_USAGE_KEYS, "sheet.usage_keys", "↑↓ 滚动 · r 刷新余额 · Esc 关闭", "↑↓ scroll · r refresh · Esc close"),
    (SHEET_SCROLL_ROWS, "sheet.scroll_rows", "逐行滚动", "Scroll by row"),
    (SHEET_SCROLL_PAGE, "sheet.scroll_page", "翻页", "Page up/down"),
    (SHEET_SCROLL_HALF, "sheet.scroll_half", "滚动半页", "Scroll half a page"),
    (SHEET_SCROLL_ENDS, "sheet.scroll_ends", "跳到首尾", "First/last row"),
    (SHEET_BALANCE_REFRESH, "sheet.balance_refresh", "刷新余额", "Refresh balance"),
    (SHEET_BACK, "sheet.back", "返回上一层", "Back to panel"),
    (WS_TITLE, "workspace.title", "工作区", "Workspace"),
    (WS_PAGE, "workspace.page", "工作区与多目录 · /workspace", "Workspace · /workspace"),
    (WS_DIRECTORIES, "workspace.directories", "工作区目录", "Directories"),
    (WS_OWNER, "workspace.owner", "会话归属", "Session workspace"),
    (WS_UNBOUND, "workspace.unbound", "未绑定", "Unbound"),
    (WS_UNKNOWN, "workspace.unknown", "归属未知", "Unknown membership"),
    (WS_LINK, "workspace.link", "会话归属", "Owner"),
    (WS_START_SHORT, "workspace.start_short", "会话起点", "Start"),
    (WS_WORKING_SHORT, "workspace.working_short", "实际目录", "Working"),
    (WS_ENV_ID, "workspace.environment", "环境 ID", "Environment ID"),
    (WS_RESUME_KEYS, "workspace.resume_keys", "w 工作区", "w workspace"),
    (RESUME_DELETE_ACTION, "resume.delete_action", "d 永久删除", "d delete permanently"),
    (RESUME_DELETE_HELP, "resume.delete_help", "在详情中永久删除会话", "Delete permanently from details"),
    (WS_RESIZE, "workspace.resize", "≥ 24×7", "≥ 24×7"),
    (WS_RESIZE_ASCII, "workspace.resize_ascii", ">= 24x7", ">= 24x7"),
    (WS_SWITCH, "workspace.switch", "查看下个工作区（不改绑定）", "View next workspace (no rebind)"),
    (WS_REFRESH, "workspace.refresh", "从宿主回读", "Refresh from host"),
    (WS_CREATE, "workspace.create", "在此工作区新建会话", "New session here"),
    (WS_CHECKING, "workspace.checking", "正在核实工作区…", "Checking workspace…"),
    (WS_SAVING, "workspace.saving", "正在保存并回读…", "Saving and verifying…"),
    (WS_SAVE_WAIT, "workspace.save_wait", "保存已发出，不能取消，正在等待确认。", "Save sent. Waiting for confirmation. Cannot cancel."),
    (WS_SAVED, "workspace.saved", "已保存，回读一致。", "Saved and verified."),
    (WS_VERIFIED, "workspace.verified", "回读与草案一致。", "Readback matches the draft."),
    (WS_INVALID_PATH, "workspace.invalid_path", "! 目录不存在、不可访问或不是目录。", "! Not an accessible directory."),
    (WS_PATH_CHANGED, "workspace.path_changed", "! 路径已变，按 r 重新核实。", "! Path changed. Press r to recheck."),
    (WS_CONFLICT, "workspace.conflict", "! 实值已变，请重新核对预览。", "! List changed. Review again."),
    (WS_UNCERTAIN, "workspace.uncertain", "! 结果待核实，按 r 回读。", "! Unconfirmed. Press r to check."),
    (WS_SAVE_FAILED, "workspace.save_failed", "! 未保存，草案已保留。按 r 核对。", "! Unsaved. Draft kept. r to check."),
    (WS_CREATE_FAILED, "workspace.create_failed", "! 未切换，请核对目录和待发队列。", "! Check directory and pending queue."),
    (WS_REGISTRY_READONLY, "workspace.registry_readonly", "宿主未提供目录写入能力。", "Host directory list is read-only."),
    (WS_KEEP_MAIN, "workspace.keep_main", "! 至少要保留一个主目录。", "! Keep a main directory."),
    (WS_NO_WORKSPACES, "workspace.none", "宿主尚无工作区登记。", "No registered workspaces."),
    (WS_NO_REGISTRY, "workspace.unregistered", "工作区登记服务不可用。", "Workspace registry unavailable."),
    (WS_NO_ENVIRONMENT, "workspace.no_environment", "无法读取工作区环境，按 r 重试。", "Cannot read environment. r to retry."),
    (WS_LAST_ACTUAL, "workspace.last_actual", "上次实值（待核实）", "Last read (unverified)"),
    (WS_RECHECK, "workspace.recheck", "r 重新核实", "r recheck"),
    (WS_AFFECTED, "workspace.affected", "关联会话 {count} 个", "Linked sessions {count}"),
    (WS_SCOPE, "workspace.scope", "跟随此环境的会话下一轮更新可用目录。", "Sessions following this environment update next turn."),
    (WS_PERMISSIONS, "workspace.permissions", "工作区写入模式会把可用附加目录纳入写入范围。", "Workspace-write includes usable extra directories."),
    (WS_RESIDENT, "workspace.resident", "常驻 Shell、终端或 PTC 可能保留旧权限，需重开。", "Restart persistent shells, terminals or PTC to drop old access."),
    (WS_VERSION, "workspace.version", "宿主无版本校验，保存前重读仍可能覆盖其他进程的改动。", "No host version check. Another process’s edits could still be overwritten."),
    (WS_DELTA, "workspace.delta", "新增 {add}，移除 {remove}", "{add} added, {remove} removed"),
    (WS_MAIN_CHANGED, "workspace.main_changed", "主目录有变", "Main changed"),
    (WS_REORDERED, "workspace.reordered", "顺序有变", "Order changed"),
    (WS_UNSTAGED, "workspace.unstaged", "有尚未加入的路径", "Unstaged path"),
    (WS_ROOT, "workspace.root", "共同根", "Root"),
    (WS_EXTRA, "workspace.extra", "附加", "Extra"),
    (WS_MISSING_HINT, "workspace.missing_hint", "失效条目保留供手动核对，不会被静默移除。", "Missing directories stay listed for review."),
    (WS_PREVIEW_PAGE, "workspace.preview_page", "保存前预览 · 实值 │ 草案（有序整表）", "Review changes · ordered directories"),
    (WS_PREVIEW_SHORT, "workspace.preview_short", "实值 │ 草案", "Actual │ Draft"),
    (WS_ACTUAL_LIVE, "workspace.actual_live", "实值 (已生效)", "Actual (active)"),
    (WS_DRAFT_PENDING, "workspace.draft_pending", "草案 (待整表写入)", "Draft (pending replacement)"),
    (WS_DRAFT_CHANGES, "workspace.draft_changes", "草案 (* 有变化)", "Draft (* changed)"),
    (WS_PREVIEW_SESSIONS, "workspace.preview_sessions", "新会话从新主目录开始，原起点不变。", "New sessions use the new main directory. Existing starts stay put."),
    (WS_DRAFT_ONLY, "workspace.draft_only", "当前草案尚未写入，放弃后保留原有目录。", "Discarding this draft leaves the active directories unchanged."),
    (WS_DIRECTORY, "workspace.directory", "目录详情", "Directory details"),
    (WS_MAIN, "workspace.main", "主目录", "Main"),
    (WS_UNAVAILABLE, "workspace.unavailable", "! 失效", "! Missing"),
    (WS_UNCHECKED, "workspace.unchecked", "待核实", "Unverified"),
    (WS_ADD, "workspace.add", "添加目录", "Add directory"),
    (WS_PRIMARY, "workspace.primary", "设为主目录", "Make primary"),
    (WS_REMOVE, "workspace.remove", "移除登记", "Remove from list"),
    (WS_PREVIEW, "workspace.preview", "预览变更", "Review changes"),
    (WS_DISCARD, "workspace.discard", "放弃编辑", "Discard edits"),
    (WS_KEEP, "workspace.keep", "继续编辑", "Keep editing"),
    (WS_EMPTY, "workspace.empty", "没有目录", "No directories"),
    (WS_PATH, "workspace.path", "路径", "Path"),
    (WS_START, "workspace.start", "会话起点", "Session start"),
    (WS_WORKING, "workspace.working", "实际目录", "Working directory"),
    (WS_TERMINALS_UNKNOWN, "workspace.terminals_unknown", "部分终端状态无法核实。", "Some terminal states are unknown."),
    (WS_PROCESS, "workspace.process", "常驻进程", "Running processes"),
    (WS_OLD_ACCESS, "workspace.old_access", "可能保留旧权限，按需重开。", "may keep old access until restart."),
    (WS_PROCESS_COMPACT, "workspace.process_compact", "进程可能保留旧权限", "Access may persist"),
    (WS_OLD_ACCESS_SHORT, "workspace.old_access_short", "可能保留旧权限。", "may keep old access."),
    (WS_LOCAL, "workspace.local", "未连接 · 仅本地草案", "Offline · draft"),
    (WS_OFFLINE, "workspace.offline", "未连接", "Offline"),
    (WS_READ_ONLY, "workspace.read_only", "会话只读", "Read-only"),
    (WS_POLICY, "workspace.policy", "无逐目录权限开关，只读会话仍为只读。", "No per-directory access switch. Read-only sessions stay read-only."),
    (WS_POLICY_COMPACT, "workspace.policy_compact", "仍遵循会话权限", "No folder grants"),
    (WS_POLICY_SHORT, "workspace.policy_short", "无逐目录权限开关，仍遵循会话权限。", "No per-folder grants. Policy stays."),
    (WS_UNSAVED, "workspace.unsaved", "未保存", "Unsaved"),
    (WS_BLOCKED, "workspace.blocked", "! 未保存 · 宿主未连接，草案已保留", "! Offline. Draft kept, nothing saved."),
    (WS_BLOCKED_SHORT, "workspace.blocked_short", "! 未保存 · 草案保留", "! Unsaved · offline"),
    (WS_ADD_HINT, "workspace.add_hint", "输入绝对路径", "Use an absolute path"),
    (WS_ADD_INFO, "workspace.add_info", "输入已有目录的绝对路径。软链会解析到实际目录。", "Enter an existing absolute directory. Links resolve to their physical paths."),
    (WS_ABSOLUTE, "workspace.absolute", "! 请输入完整的绝对路径", "! Use an absolute path"),
    (WS_DUPLICATE, "workspace.duplicate", "! 目录已在列表中", "! Directory already listed"),
    (WS_NESTED, "workspace.nested", "! 目录有嵌套，父目录权限覆盖子目录。", "! Nested roots. Check parent access."),
    (WS_ADD_KEYS, "workspace.add_keys", "Enter 加入草案", "Enter add"),
    (WS_KEEP_KEY, "workspace.keep_key", "Esc 保留", "Esc keep"),
    (WS_OVERVIEW_KEYS, "workspace.overview_keys", "Enter 查看详情", "Enter view details"),
    (WS_SHORT_ADD, "workspace.short_add", "添加", "add"),
    (WS_SHORT_PRIMARY, "workspace.short_primary", "设主", "set main"),
    (WS_SHORT_REMOVE, "workspace.short_remove", "移除", "remove"),
    (WS_SHORT_PREVIEW, "workspace.short_preview", "预览", "review"),
    (WS_STAGE, "workspace.stage", "加入草案", "Add to draft"),
    (WS_TRY_SAVE, "workspace.try_save", "保存并回读", "Save and verify"),
    (WS_PREVIEW_KEYS, "workspace.preview_keys", "Enter 保存回读", "Enter save"),
    (WS_EDIT_KEY, "workspace.edit_key", "Esc 保留草案", "Esc keep draft"),
    (WS_CONTINUE_KEY, "workspace.continue_key", "Esc 继续", "Esc resume"),
    (WS_DISCARD_ASK, "workspace.discard_ask", "放弃尚未保存的编辑？", "Discard unsaved edits?"),
    (WS_TINY_BACK, "workspace.tiny_back", "Esc 返回", "Esc back"),
    (WS_MICRO_KEEP, "workspace.micro_keep", "留", "K"),
    (WS_MICRO_DISCARD, "workspace.micro_discard", "弃", "D"),
    (WS_TINY_ASK, "workspace.tiny_ask", "放弃？", "Discard?"),
    (WS_TINY_KEEP, "workspace.tiny_keep", "保留", "Keep"),
    (WS_TINY_DISCARD, "workspace.tiny_discard", "放弃", "Discard"),
    (WS_FIRST_LOCK, "workspace.first_lock", "不可移除：先设其他主目录", "Cannot remove: pick a new main folder"),
    (WS_MISSING_LOCK, "workspace.missing_lock", "不可设主：目录失效", "Cannot set as main: missing directory"),
    (DELETE_TITLE, "delete.title", "永久删除此会话？", "Permanently delete this session?"),
    (DELETE_BADGE, "delete.badge", "不可撤销", "No undo"),
    (DELETE_NAME, "delete.name", "会话标题", "Title"),
    (DELETE_ID, "delete.id", "会话 ID", "ID"),
    (DELETE_WITH, "delete.with", "连带删除", "Also delete"),
    (DELETE_KEEP, "delete.keep", "保留内容", "Keep"),
    (DELETE_RELATED, "delete.related", "其创建的子代理和侧聊", "Its subagents and side chats"),
    (DELETE_PRESERVED, "delete.preserved", "普通分支 · 回退项 · 项目文件", "Regular forks, rewind entries and project files"),
    (DELETE_KEEP_NARROW, "delete.keep_narrow", "普通分支/项目文件", "Regular forks and files"),
    (DELETE_WARNING, "delete.warning", "! 此操作无法撤销 · 已停工作不会自动重启", "! This cannot be undone. Stopped work will not restart."),
    (DELETE_LOCAL, "delete.local", "确认后仅向宿主提交一次此会话的完整 ID。", "Only this full session ID will be sent to the host, once."),
    (DELETE_LOCAL_SHORT, "delete.local_short", "仅提交此 ID 一次", "Send this ID once"),
    (DELETE_SHORT_TITLE, "delete.short_title", "永久删除会话？", "Delete this session?"),
    (DELETE_TINY, "delete.tiny", "永久删除？", "Delete?"),
    (DELETE_TINY_RULE, "delete.tiny_rule", "同时删除子代理和侧聊", "Subagents+side chats"),
    (DELETE_TINY_KEEP, "delete.tiny_keep", "保留普通分支和项目文件", "Keep forks and files"),
    (DELETE_COMPACT, "delete.compact", "窗口过小 · 已紧凑显示", "Compact layout"),
    (DELETE_RESIZE, "delete.resize", "请放大窗口核对会话 ID 和工作状态。", "Enlarge the window to check the session ID and activity."),
    (DELETE_KEYS_SHORT, "delete.keys_short", "↑↓ 切换  Enter 确定", "↑↓ move  Enter pick"),
    (DELETE_IRREVERSIBLE, "delete.irreversible", "! 此操作无法撤销", "! This cannot be undone"),
    (DELETE_CONFIRM, "delete.confirm", "确认永久删除", "Delete permanently"),
    (DELETE_SHORT_WARNING, "delete.short_warning", "! 无法撤销", "! No undo"),
    (DELETE_HELP, "delete.help", "点击只选中，按 Enter/Esc 返回确认框", "Click to select. Enter/Esc returns to the prompt."),
    (DELETE_HELP_KEYS, "delete.help_keys", "←→/Tab 切换 · Enter 执行当前焦点 · Esc 取消", "←→/Tab to switch · Enter to choose · Esc to cancel"),
    (DELETE_HELP_BACK, "delete.help_back", "Enter/Esc 返回", "Enter/Esc back"),
    (DELETE_CHECKING, "delete.checking", "正在检查删除条件…", "Checking deletion support…"),
    (DELETE_WAITING, "delete.waiting", "等待删除回执", "Waiting for deletion receipt"),
    (DELETE_PENDING, "delete.pending", "尚未收到回执，结果未知。刷新只核对状态，不会重发。", "No receipt yet. Outcome unknown. Refresh checks status without retrying."),
    (DELETE_SUCCESS, "delete.success", "永久删除已完成", "Permanently deleted"),
    (DELETE_UNSUPPORTED, "delete.unsupported", "无法永久删除", "Deletion unavailable"),
    (DELETE_FAILED, "delete.failed", "永久删除失败", "Deletion failed"),
    (DELETE_TIMEOUT, "delete.timeout", "删除失败 · 释放超时", "Release timed out"),
    (DELETE_PARTIAL, "delete.partial", "删除未完成 · 待核对", "Incomplete · verify sessions"),
    (DELETE_UNKNOWN, "delete.unknown", "删除结果未知", "Deletion outcome unknown"),
    (DELETE_STOPPED, "delete.stopped", "已停工作不会自动重启。", "Stopped work will not restart automatically."),
    (DELETE_RELEASED, "delete.released", "当前会话已停止写入。关闭列表后可按 Ctrl+L 复制余稿。", "Writing stopped in this session. Close the list and press Ctrl+L to copy drafts."),
    (DELETE_REFRESH, "delete.refresh", "r 刷新核对", "r refresh"),
    (PAGE_ACTIONS, "page.actions", "本页操作", "Page actions"),
    (PAGE_ACTION_ROW, "page.action_row", "操作", "Actions"),
    (PAGE_RUN, "page.run", "Enter 执行", "Enter run"),
    (PAGE_OPEN, "page.open", "Enter 展开", "Enter open"),
    (PAGE_ACCEPT, "page.accept", "Enter 确定", "Enter accept"),
    (PAGE_CANCEL, "page.cancel", "Esc 取消", "Esc cancel"),
    (PAGE_BACK, "page.back", "返回原位", "Go back"),
    (PAGE_DETAILS, "page.details", "查看详情", "View details"),
    (PAGE_HELP, "page.help", "帮助", "help"),
    (PAGE_CHOOSE, "page.choose", "请选择要执行的操作", "Choose an action"),
    (PAGE_ARROWS, "page.arrows", "↑↓ 移动", "↑↓ move"),
    (PAGE_SWITCH, "page.switch", "切换", "switch"),
    (PAGE_MOVE, "page.move", "↑↓ / Ctrl+P/N 移动", "↑↓ / Ctrl+P/N move"),
    (PAGE_SELECT, "page.select", "选择", "select"),
    (PAGE_UNKNOWN, "page.unknown", "未知", "Unknown"),
    (AUX_TITLE, "aux.title", "辅助模型", "Auxiliary models"),
    (AUX_PROFILE, "aux.profile", "配置档", "Profile"),
    (AUX_SHARED, "aux.shared", "共用辅助", "Shared"),
    (AUX_PRIMARY, "aux.primary", "主模型", "Primary"),
    (AUX_FOLLOW, "aux.follow", "跟共用", "Shared"),
    (AUX_OFF, "aux.off", "未启用", "Off"),
    (AUX_ON, "aux.on", "已启用", "On"),
    (AUX_UNBOUND, "aux.unbound", "未注册", "Unregistered"),
    (AUX_REGISTERED, "aux.registered", "已注册", "Registered"),
    (AUX_TITLE_HINT, "aux.title_hint", "检查会话标题插件 session-title-llm", "Check the session-title-llm plugin"),
    (AUX_TRANSLATION_HINT, "aux.translation_hint", "检查 translator 插件和 cot-translation 的 llm 模式", "Check translator and llm mode in cot-translation"),
    (AUX_TIMELINE_HINT, "aux.timeline_hint", "检查 timeline-experimental 报告开关", "Check reports in timeline-experimental"),
    (AUX_AUTO_HINT, "aux.auto_hint", "检查 auto-review 插件和 auto 权限预设", "Check auto-review and the auto permission preset"),
    (AUX_PRESTORE, "aux.prestore", "仅预存偏好，不会开启任务或变更权限。", "Preferences only. Task and permissions stay unchanged."),
    (AUX_DEFAULTS, "aux.defaults", "缺省", "Defaults"),
    (AUX_OVERRIDE, "aux.override", "已存覆盖", "Override"),
    (AUX_EFFECTIVE, "aux.effective", "当前生效", "Effective"),
    (AUX_LIVE, "aux.live", "生效路由", "Live route"),
    (AUX_IF_ON, "aux.if_on", "启用后", "If enabled"),
    (AUX_DRAFT, "aux.draft", "本地编辑", "Draft"),
    (AUX_DESTINATION, "aux.destination", "目标路由", "Destination"),
    (AUX_AUTO_NOTE, "aux.auto_note", "按生效候选表选择，调用失败不会换提供方。", "Uses the active candidates. No failover on request errors."),
    (AUX_PREVIEW_NOTE, "aux.preview_note", "仅预览目录，未发起模型调用。", "Catalog preview only. No model calls."),
    (AUX_EDIT, "aux.edit", "Enter 配置", "Enter edit"),
    (AUX_UNSET, "aux.unset", "u 恢复继承", "u reset"),
    (AUX_READ, "aux.read", "r 重读", "r refresh"),
    (AUX_PREVIEW_ERROR, "aux.preview_error", "! 无法预览，未写入。", "! Preview unavailable. Nothing written."),
    (AUX_RESTORED, "aux.restored", "已恢复继承，已回读确认。", "Inheritance restored and verified."),
    (AUX_ADAPTER, "aux.adapter", "提供方默认", "Provider default"),
    (AUX_IGNORED, "aux.ignored", "! 继承档不支持，改用提供方默认", "! Unsupported inherited effort. Using provider default"),
    (AUX_BLOCKED, "aux.blocked", "! 目录未知，请刷新后重选", "! Catalog unknown. Refresh and reselect."),
    (AUX_MISSING, "aux.missing", "! 配置档未提供此项，保存与恢复已停用。", "! Unavailable in this profile. Save and reset disabled."),
    (AUX_DENIED, "aux.denied", "! 已拒写，禁用保存和恢复。按 r 重读。", "! Write denied. Save and reset disabled. Press r to check."),
    (AUX_CONFLICT, "aux.conflict", "! 实值已变，编辑已保留，请重新确认。", "! Values changed. Draft kept. Review again."),
    (AUX_UNKNOWN, "aux.unknown", "! 回执未确认，已尝试回读。未重试。", "! Unconfirmed. Readback attempted. No retry."),
    (AUX_READ_FAILED, "aux.read_failed", "! 读取失败，按 r 重读。", "! Read failed. Press r to refresh."),
    (AUX_NO_CHANGE, "aux.no_change", "偏好没有变化", "Preference unchanged"),
    (AUX_SAVED, "aux.saved", "已保存，覆盖值已回读确认。", "Saved. Override verified."),
    (AUX_DIFFERS, "aux.differs", "! 当前生效值不同，请核对配置档。", "! Effective value differs. Check the profile."),
    (AUX_MATCHED, "aux.matched", "回读覆盖值与编辑相符。", "Readback matches the draft."),
    (AUX_FIELD, "aux.field", "字段", "Fields"),
    (AUX_NEXT, "aux.next", "Enter 下一步", "Enter next"),
    (AUX_REVIEW, "aux.review", "保存前预览", "Review changes"),
    (AUX_RESULT, "aux.result", "写入结果", "Write result"),
    (AUX_CROSS, "aux.cross", "跨提供方确认", "Confirm provider change"),
    (AUX_COST, "aux.cost", "! 数据可能发送给其他提供方并产生费用。", "! Data may go to another provider and incur charges."),
    (AUX_AFFECTED, "aux.affected", "受影响的任务", "Affected tasks"),
    (AUX_NONE, "aux.none", "目前没有任务跟随此项", "No tasks follow this setting"),
    (AUX_FIRST_INPUT, "aux.first_input", "首条输入", "First input"),
    (AUX_TRANSLATED, "aux.translated", "待译内容", "Text to translate"),
    (AUX_HISTORY, "aux.history", "会话历史", "Session history"),
    (AUX_ACTIONS, "aux.actions", "目录、动作和历史", "Directories, actions and history"),
    (AUX_CONFIRM, "aux.confirm", "确认保存", "Save"),
    (AUX_MORE, "aux.more", "↓ 查看后再确认", "↓ Read before saving"),
    (AUX_HELP_EDIT, "aux.help_edit", "配置路由和推理档", "Edit route and effort"),
    (AUX_HELP_RESET, "aux.help_reset", "预览恢复继承", "Review reset"),
    (AUX_HELP_READ, "aux.help_read", "重读实值和权限", "Refresh values and access"),
    (AUX_HELP_FILTER, "aux.help_filter", "输入文字筛选路由", "Type to filter routes"),
    (AUX_HELP_PRESS, "aux.help_press", "双击选项确认", "Double-click to confirm"),
    (AUX_HELP_BACK, "aux.help_back", "清空筛选或逐层返回", "Clear filter or go back"),
    (AUX_HELP_CHOOSE, "aux.help_choose", "选择保存或取消", "Choose Save or Cancel"),
    (AUX_HELP_SCROLL, "aux.help_scroll", "翻页查看详情", "Page through details"),
    (AUX_HELP_AUTO, "aux.help_auto", "自动候选默认顺序", "Default order"),
    (AUX_LOGIN, "aux.login", "未授权，检查 /login", "Check /login"),
    (AUX_REREAD, "aux.reread", "Ctrl+R 重读", "Ctrl+R refresh"),
    (AUX_LEAVE_PENDING, "aux.leave_pending", "! 结果未确认。再按 Esc 退出，写入仍可能完成。", "! Outcome unknown. Esc again to exit. The write may still finish."),
    (AUX_LEFT_UNKNOWN, "aux.left_unknown", "保存结果未确认，重开 /aux-model 查看现值。", "Save unconfirmed. Reopen /aux-model to read current settings."),
    (MODEL_NOW_SHORT, "model.now_short", "当前", "Now"),
    (MODEL_NOW, "model.now", "当前", "Current"),
    (MODEL_DEFAULT, "model.default", "默认", "Default"),
    (MODEL_PAGE, "model.page", "选择模型 · /model", "Select model · /model"),
    (MODEL_SAVED, "model.saved", "已保存默认", "Saved default"),
    (MODEL_NAME, "model.name", "模型名称", "Model name"),
    (MODEL_PROVIDER, "model.provider", "提供方", "Provider"),
    (MODEL_CAPABILITY, "model.capability", "能力", "Input"),
    (MODEL_IMAGE_INPUT, "model.image_input", "图+文", "Img+Txt"),
    (MODEL_TEXT_INPUT, "model.text_input", "纯文本", "Text"),
    (MODEL_REMOVED, "model.removed", "! 模型已移除，请重选模型", "! Model removed. Choose another."),
    (MODEL_UNAUTHORIZED, "model.unauthorized", "! 提供方未授权，请检查 /login", "! Check access with /login."),
    (MODEL_UNAVAILABLE, "model.unavailable", "! 目录不可用，请重试 /model", "! Catalog unavailable. Retry /model."),
    (MODEL_INVALID_EFFORT, "model.invalid_effort", "! 旧档位已失效，请重选档位", "! Effort unavailable. Choose again."),
    (MODEL_ACTIONS, "model.actions", "操作", "actions"),
    (MODEL_CONFLICT_TITLE, "model.conflict_title", "切换模型前确认 · 草稿含图片", "Before changing model · images"),
    (MODEL_CONFLICT_SHORT, "model.conflict_short", "切换前确认", "Before switching"),
    (MODEL_CONFLICT_UNSENT, "model.conflict_unsent", "未发送", "Unsent"),
    (MODEL_TEXT_CONFLICT, "model.text_conflict", "! 目标模型仅支持纯文本，未切换", "! Text-only model. No change."),
    (MODEL_UNKNOWN_CONFLICT, "model.unknown_conflict", "! 图片能力未知，未切换", "! Image support unknown. No change."),
    (MODEL_CONFLICT_TARGET, "model.conflict_target", "目标模型", "Target"),
    (MODEL_CONFLICT_DRAFTS, "model.conflict_drafts", "未交稿", "Drafts"),
    (MODEL_IMAGE_STASH, "model.image_stash", "暂存", "Stashed"),
    (MODEL_IMAGE_RESTORE, "model.image_restore", "待恢复", "Recoverable"),
    (MODEL_CONFLICT_QUEUE, "model.conflict_queue", "待发", "Queued"),
    (MODEL_CONFLICT_RETAIN, "model.conflict_retain", "原图与文字全部保留", "Original images and text kept"),
    (MODEL_CONFLICT_HINT, "model.conflict_hint", "可先移图再切，或改选图+文模型。", "Remove images first or choose an image model."),
    (MODEL_CONFLICT_BACK, "model.conflict_back", "返回保留", "Go back"),
    (MODEL_CONFLICT_OTHER, "model.conflict_other", "改选图+文", "Image models"),
    (MODEL_IMAGE_LOST, "model.image_lost", "! 图片能力已变，请重选图+文模型", "! Image support changed. Choose again."),
    (MODEL_NO_IMAGE, "model.no_image", "暂无匹配的图+文模型，Esc 返回", "No image model matches. Esc back."),
    (MODEL_EFFORT, "model.effort", "推理档位", "Reasoning"),
    (MODEL_EFFORT_LABEL, "model.effort_label", "档位", "Effort"),
    (MODEL_EFFORT_ONLY, "model.effort_only", "仅目录声明项", "Catalog levels only"),
    (MODEL_SEARCH_HINT, "model.search_hint", "输入文字筛选模型", "Type to filter"),
    (MODEL_BROWSE_HINT, "model.browse_hint", "输入文字筛选模型 · Ctrl+O 查看详情", "Type to filter · Ctrl+O for details"),
    (MODEL_EMPTY, "model.empty", "模型目录为空", "Model catalog is empty"),
    (MODEL_CLEAR_HINT, "model.clear_hint", "Esc 清空", "Esc clear"),
    (MODEL_BACK_HINT, "model.back_hint", "Esc 返回", "Esc back"),
    (MODEL_CLEAR, "model.clear", "清空筛选", "Clear filter"),
    (MODEL_OMIT, "model.omit", "提供方默认", "Provider default"),
    (MODEL_SEARCH_EMPTY, "model.search_empty", "搜索模型…", "Search models…"),
    (MODEL_SEARCH_FOCUS, "model.search_focus", "搜索：", "Search: "),
    (MODEL_HELP_SCOPE, "model.help_scope", "切换应用范围", "Switch scope"),
    (MODEL_HELP_SEARCH, "model.help_search", "输入以搜索", "Type to search"),
    (MODEL_HELP_DETAILS, "model.help_details", "查看全文", "View full description"),
    (MODEL_HELP_APPLY, "model.help_apply", "确认选中项", "Confirm selection"),
    (USAGE_FOOTER_COMPACT, "usage.footer_compact", "↑↓ · Esc 关闭", "↑↓ · Esc close"),
    (USAGE_FOOTER_MIN, "usage.footer_min", "Esc 关闭", "Esc close"),

    // Fullscreen 状态项悬停摘要（底部常驻提示栏）
    (HOVER_SESSION, "hover.session", "会话", "Session"),
    (HOVER_PROGRESS, "hover.progress", "进度", "Progress"),
    (HOVER_USAGE, "hover.usage", "用量", "Usage"),
    (HOVER_STATUSLINE_CONFIG, "hover.statusline_config", "/statusline 配置", "/statusline config"),
    (HOVER_USAGE_DETAIL, "hover.usage_detail", "/usage 查看详情", "/usage details"),
    (HOVER_MODEL_NAME, "hover.model_name", "模型 {model}", "model {model}"),
    (HOVER_MODEL_PROVIDER, "hover.model_provider", "提供方 {provider}", "provider {provider}"),
    (HOVER_MODEL_EFFORT, "hover.model_effort", "思考深度 {effort}", "thinking depth {effort}"),
    (HOVER_MODEL_SWITCH, "hover.model_switch", "/model 切换", "/model switch"),
    (HOVER_PROGRESS_LLM, "hover.progress_llm", "LLM {d}", "LLM {d}"),
    (HOVER_PROGRESS_TOOLS, "hover.progress_tools", "工具 {d}", "tools {d}"),
    (HOVER_USAGE_INPUT, "hover.usage_input", "输入 {n}", "in {n}"),
    (HOVER_USAGE_OUTPUT, "hover.usage_output", "输出 {n}", "out {n}"),
    (HOVER_USAGE_CACHE, "hover.usage_cache", "缓存命中 {pct}%", "cache hit {pct}%"),
    (HOVER_USAGE_UNCACHED_INPUT, "hover.usage_uncached_input", "未缓存输入 {n}", "uncached in {n}"),
    (HOVER_USAGE_CACHE_READ, "hover.usage_cache_read", "缓存读 {n}", "cache read {n}"),
    (HOVER_USAGE_CACHE_WRITE, "hover.usage_cache_write", "缓存写 {n}", "cache write {n}"),
    (HOVER_USAGE_REASONING, "hover.usage_reasoning", "推理 {n}", "reasoning {n}"),
    (INFO_PERMISSION_READ, "info.permission_read", "仅可查看", "Read-only"),
    (INFO_PERMISSION_WRITE, "info.permission_write", "工作区修改", "Workspace write"),
    (INFO_PERMISSION_FULL, "info.permission_full", "完全权限", "Full access"),
    (HOVER_CONTEXT_ESTIMATE, "hover.context_estimate", "估算 {used}/{max}", "Estimated {used}/{max}"),
    (HOVER_PRESET_NAME, "hover.preset_name", "Agent 预设 {name}", "Agent preset {name}"),
    (HOVER_USAGE_CONTEXT, "hover.usage_context", "上下文 {pct}%", "ctx {pct}%"),

    // Agent 活动面
    // Stage 4: one honest waiting label for every blocked-on-user
    // surface (approval, Plan, AskUserQuestion). The old
    // approval-only "waiting for approval" wording is retired.
    (ACTIVITY_WAITING_CONFIRMATION, "activity.waiting_confirmation", "等待确认", "Waiting for confirmation"),
    (ACTIVITY_THINKING, "activity.thinking", "思考中", "Thinking"),
    (ACTIVITY_RUNNING, "activity.running", "运行中", "Running"),
    (ACTIVITY_REPLYING, "activity.replying", "回复中", "Replying"),
    (ACTIVITY_ELAPSED, "activity.elapsed", "{d}", "for {d}"),
    (ACTIVITY_CANCELLING, "activity.cancelling", "取消中…", "cancelling…"),
    (ACTIVITY_RESIDENT, "activity.resident", "驻留中", "running"),
    (ACTIVITY_NOT_RESIDENT, "activity.not_resident", "未驻留", "idle"),
    (ACTIVITY_NO_ACTIVITY, "activity.no_activity", "暂无活动", "No activity"),
    (ACTIVITY_IDLE_REPORTED, "activity.idle", "空闲", "Idle"),
    (ACTIVITY_UNKNOWN, "activity.unknown", "未知", "Unknown"),
    (ACTIVITY_STREAMING, "activity.streaming", "输出中", "Streaming"),
    (MEMBER_GROUP_RESIDENT, "member.group_resident", "驻留中", "Resident"),
    (MEMBER_GROUP_UNKNOWN, "member.group_unknown", "驻留未知", "Residency unknown"),
    (MEMBER_GROUP_EXITED, "member.group_exited", "已退出", "Exited"),
    (MEMBER_MODE_CONTINUABLE, "member.mode_continuable", "成员 · 只读", "Member · Read only"),
    (MEMBER_MODE_EXTERNAL, "member.mode_external", "外部 · 只读", "External · Read only"),
    (MEMBER_MODE_ONE_SHOT, "member.mode_one_shot", "一次性 · 只读", "One-shot · Read only"),
    (MEMBER_MODE_UNKNOWN, "member.mode_unknown", "未知", "unknown"),
    // Keep the filtered provider message in the detail row.
    (ACTIVITY_RETRYING_BRIEF, "activity.retrying_brief", "重试中 · 已等 {d}", "Retrying · waited {d}"),
    (ACTIVITY_RETRYING_ATTEMPT, "activity.retrying_attempt", "重试中 · 第 {n}/{m} 次 · 已等 {d}", "Retrying · attempt {n}/{m} · waited {d}"),
    (ACTIVITY_RETRYING_ATTEMPT_OPEN, "activity.retrying_attempt_open", "重试中 · 第 {n} 次 · 已等 {d}", "Retrying · attempt {n} · waited {d}"),
    (RETRY_DETAIL_TITLE, "retry.detail_title", "重试原因", "Retry cause"),
    (ACTIVITY_QUEUE_CHIP, "activity.queue_chip", "队列 {n}", "queue {n}"),

    // 回合完成标记（Grok `Worked for X` 锚）
    (MARKER_TURN_COMPLETED, "marker.turn_completed", "回合完成 · {d}", "Worked for {d}"),
    (MARKER_TURN_COMPLETED_PLAIN, "marker.turn_completed_plain", "回合完成", "Worked"),

    // 通知（OSC 9）
    (NOTIFY_TURN_COMPLETED, "notify.turn_completed", "回合完成 · {summary}", "Worked for {summary}"),
    (NOTIFY_APPROVAL, "notify.approval", "等待审批 · {tool}", "Approval needed · {tool}"),

    // 快捷键提示条（分态）
    (KEYS_CARDS_APPROVAL, "keys.cards_approval", "Esc 暂放", "Esc parks"),
    // 审批卡槽太短、卡内键位提示放不下时的底栏兜底：把真正要用的键补在底栏。
    (KEYS_CARDS_APPROVAL_FALLBACK, "keys.cards_approval_fallback", "Enter 确认 · Esc 挂起 · Esc 暂放", "Enter confirm · Esc park · Esc parks"),
    (KEYS_QUESTION_BAR_CLEAR, "keys.question_bar_clear", "Ctrl+C 暂存草稿", "Ctrl+C stash draft"),
    (CARD_ACTIVE, "card.active", "焦点在上方卡片", "Card above has focus"),
    (CARD_REPEAT, "card.repeat", "按键重复 · 松手等一秒再按", "Key held · release, wait 1s, then press"),
    (CARD_PARKED, "card.parked", "Tab 返回卡片 · 此处发送新消息", "Tab to card · New message here"),
    (QUESTION_PARK, "question.park", "暂放", "Park"),
    (QUESTION_SKIP, "question.skip", "跳过", "Skip"),
    (QUESTION_CUSTOM, "question.custom", "输入自定义回答（可选）...", "Custom answer (optional)..."),
    (KEYS_TAB_RETURN_CARD, "keys.tab_return_card", "Tab 返回卡片", "Tab back to card"),
    // Simplified reader: semantic-block selection + independent scrolling;
    // `y` is the selected block, `Y` the opened document source (body +
    // detail/raw sections + retained observer source, blank-line separated).
    (KEYS_READER, "keys.reader", "Esc 关闭 · ↑↓ 区块 · PageUp/PageDown 滚动 · y 复制区块 · Y 复制文档 · / 搜索", "Esc close · ↑↓ block · PageUp/PageDown scroll · y copy block · Y copy document · / search"),
    (KEYS_READER_SEARCH_INPUT, "keys.reader_search_input", "搜索: {q} · Enter 确定 · Esc 取消", "Search: {q} · Enter accept · Esc cancel"),
    (KEYS_READER_SEARCH_ACCEPTED_ONE, "keys.reader_search_accepted_one", "搜索: {q}（{n} 命中） · n/N 命中 · Esc 清除", "Search: {q} ({n} hit) · n/N next · Esc clear"),
    (KEYS_READER_SEARCH_ACCEPTED_OTHER, "keys.reader_search_accepted_other", "搜索: {q}（{n} 命中） · n/N 命中 · Esc 清除", "Search: {q} ({n} hits) · n/N next · Esc clear"),
    (KEYS_SHELL_MODE, "keys.shell_mode", "! 终端 · Enter 打开或运行指令 · Tab 补全", "! Terminal · Enter open or run command · Tab complete"),
    (SIDE_END_CONFIRM, "side.end_confirm", "结束这段侧栏对话？", "End this side conversation?"),
    (SIDE_NEW_CONFIRM, "side.new_confirm", "结束本段，另开侧栏对话？", "End this conversation and start a new one?"),
    (SIDE_END_BODY, "side.end_body", "结束将中断回复、清除待发消息和草稿。已发记录保留。", "Ending stops the reply and clears queued messages and drafts. Sent messages are kept."),
    (SIDE_BACK, "side.back", "返回", "Back"),
    (SIDE_CONFIRM, "side.confirm", "确认", "Confirm"),
    (SIDE_TITLE, "side.title", "侧栏对话", "Side conversation"),
    (RESULT_SESSION, "result.session", "会话 {id}", "Session {id}"),
    (SIDE_RETURN_HINT, "side.return", "Ctrl+] 侧栏对话", "Ctrl+] side conversation"),
    (SIDE_HINT, "side.hint", "Ctrl+] 回主聊", "Ctrl+] main chat"),
    (SIDE_BUSY_HINT, "side.busy_hint", "Esc 中断侧栏对话 · Ctrl+] 回主聊", "Esc stop side conversation · Ctrl+] main chat"),
    (USER_TERMINAL_TITLE, "user_terminal.title", "持久终端", "Terminal"),
    (USER_TERMINAL_CLOSE_BTN, "user_terminal.close_btn", "× 收起", "× Hide"),
    (USER_TERMINAL_RUNNING, "user_terminal.running", "● 运行中", "● Running"),
    (USER_TERMINAL_BACK, "user_terminal.back", "Alt+← / Ctrl+] 收起（后台继续）", "Alt+← / Ctrl+] hide (keep running)"),
    (USER_TERMINAL_HELP, "user_terminal.help", " · 翻页或滚轮看历史", " · Page keys or wheel for history"),
    (USER_TERMINAL_SCROLL, "user_terminal.scroll", " · 历史 ↑{n} 行", " · History ↑{n} rows"),
    (WORK_ACTIVE_MEMBERS_ONE, "work.active_members_one", "{n} 成员运行中", "1 member running"),
    (WORK_ACTIVE_MEMBERS, "work.active_members", "{n} 成员运行中", "{n} members running"),
    (WORK_ACTIVE_EXTERNAL, "work.active_external", "{n} 外部委派运行中", "External running · {n}"),
    (WORK_ACTIVE_COMMANDS_ONE, "work.active_commands_one", "{n} 命令运行中", "1 command running"),
    (WORK_ACTIVE_COMMANDS, "work.active_commands", "{n} 命令运行中", "{n} commands running"),
    (USER_TERMINAL_BACKGROUND, "user_terminal.background", "Terminal（/shell 切回）", "Terminal (/shell to return)"),
    (USER_TERMINAL_READ_ONLY, "user_terminal.read_only", "只读", "Read-only"),
    (USER_TERMINAL_EXITED, "user_terminal.exited", "终端已退出", "Terminal exited"),
    (KEYS_SHELL_MENU, "keys.shell_menu", "! 终端 · ↑↓ 选择 · Tab 采纳 · Enter 运行 · Esc 关闭", "! Terminal · ↑↓ select · Tab accept · Enter run · Esc close"),
    (KEYS_SHELL_INDICATOR, "keys.shell_indicator", "! 终端 · Enter 打开或运行指令 · Tab 补全", "! Terminal · Enter open or run command · Tab complete"),
    // 前台 shell 在跑时取消走 Ctrl+C 且草稿保留；Esc 不停 shell，
    // 因此不得再宣称「Esc 取消/退出」。
    (KEYS_TIMELINE, "keys.timeline", "Tab 输入 · ↑↓ 选择 · ⇧H/⇧L 回合 · Enter 查看", "Tab input · ↑↓ select · ⇧H/⇧L turns · Enter view"),
    (KEYS_FORK_ARMED, "keys.fork_armed", " · f 从第 {turn} 回合分支", " · f branch from turn {turn}"),
    (KEYS_TIMELINE_TAIL, "keys.timeline_tail", " · y 复制 · G 底部 · Space 回输入", " · y copy · G bottom · Space to input"),
    // e/Ctrl+E 只在当前上下文真有作用时出现（选中可折叠节点 /
    // 存在可折叠 Thinking）；Ctrl+E 仍只属于 Timeline 焦点，不夺输入框。
    (KEYS_TIMELINE_FOLD, "keys.timeline_fold", " · e 折叠", " · e fold"),
    (KEYS_TIMELINE_THINKING_ALL, "keys.timeline_thinking_all", " · Ctrl+E 全部思考", " · Ctrl+E all thinking"),
    (KEYS_COMPLETION_DETAIL, "keys.completion_detail", " · e 回合详情", " · e turn details"),
    (KEYS_TIMELINE_TAIL_COMPLETION, "keys.timeline_tail_completion", " · y 复制 · G 底部 · Space 回输入", " · y copy · G bottom · Space to input"),
    // 普通回合忙态 Esc 永不取消，只提示真正的取消手势 Ctrl+C。
    (KEYS_BUSY_CANCEL, "keys.busy_cancel", " · Esc 打断", " · Esc interrupt"),
    (KEYS_BUSY, "keys.busy", "Tab 时间线 · Enter 排队发送 · Ctrl+Enter 插话发送 · Esc 打断", "Tab timeline · Enter queue · Ctrl+Enter steer · Esc interrupt"),
    (KEYS_IDLE, "keys.idle", "Tab 时间线 · Enter 发送", "Tab timeline · Enter send"),
    // follow-up: the composer info row names the real keyboard
    // owner without adding a row; Timeline/Composer stay the two ordinary
    // Fullscreen states, other owners are named truthfully instead of lying.
    (FOCUS_INPUT, "focus.input", "输入", "Input"),
    (FOCUS_TIMELINE, "focus.timeline", "时间线", "Timeline"),
    (FOCUS_VIEWER, "focus.viewer", "查看", "View"),
    (FOCUS_CARD, "focus.card", "卡片", "Card"),
    (FOCUS_TODO, "focus.todo", "Todo", "Todo"),
    (FOCUS_TASKS, "focus.tasks", "任务", "Tasks"),
    (FOCUS_QUEUE, "focus.queue", "队列", "Queue"),
    (FOCUS_COMPLETION, "focus.completion", "补全", "Complete"),
    (FOCUS_SELECTION, "focus.selection", "选择", "Select"),
    // Minimal only: the existing row names the operation the composer
    // owner really performs. No idle variant and no permanent bar.
    (COMPOSER_ACTION_CLEAR, "composer.action.clear", "Ctrl+C 清空（再按取消）", "Ctrl+C clear (again to cancel)"),
    (COMPOSER_ACTION_CANCEL, "composer.action.cancel", "Esc 打断回合", "Esc interrupts turn"),
    (COMPOSER_ACTION_STOP_SHELL, "composer.action.stop_shell", "Ctrl+C 停止（草稿保留）", "Ctrl+C stop (draft kept)"),
    // 选项行和自填行分别列出可用键，末题先进入整组预览。
    (KEYS_QUESTION_MOVE, "keys.question_move", "↑↓/Tab 移动", "↑↓/Tab move"),
    (KEYS_QUESTION_SCROLL_KEYS, "keys.question_scroll", "↑↓ 滚动", "↑↓ scroll"),
    (KEYS_QUESTION_TAB_MOVE, "keys.question_tab_move", "Tab 移动", "Tab move"),
    (KEYS_QUESTION_TOGGLE, "keys.question_toggle", "空格切换", "space toggle"),
    (KEYS_QUESTION_PICK, "keys.question_pick", "Enter/数字 预览", "Enter/number preview"),
    (KEYS_QUESTION_PICK_DIGITS, "keys.question_pick_digits", "Enter/1-9 预览", "Enter/1-9 preview"),
    (KEYS_QUESTION_NEXT, "keys.question_next", "Enter/数字 下一题", "Enter/number next"),
    (KEYS_QUESTION_NEXT_DIGITS, "keys.question_next_digits", "Enter/1-9 下一题", "Enter/1-9 next"),
    (KEYS_QUESTION_INPUT_EDIT, "keys.question_input_edit", "←→ 光标  Ctrl+V 粘贴", "←→ caret  Ctrl+V paste"),
    (KEYS_QUESTION_INPUT_SWITCH, "keys.question_input_switch", "Tab/Shift+Tab 切题", "Tab/Shift+Tab switch question"),
    (KEYS_QUESTION_INPUT_NEXT, "keys.question_input_next", "Enter 下一题", "Enter next"),
    (KEYS_QUESTION_INPUT_SUBMIT, "keys.question_input_submit", "Enter 预览", "Enter preview"),
    (KEYS_QUESTION_SWITCH, "keys.question_switch", "←→ 切换问题", "←→ switch question"),
    (KEYS_QUESTION_PARK_INPUT, "keys.question_park_input", "Ctrl+C 暂放保留", "Ctrl+C park with draft"),
    (KEYS_QUESTION_SKIP, "keys.question_skip", "s 跳过", "s skip"),
    (KEYS_QUESTION_PARK, "keys.question_park", "Esc 暂放", "Esc park"),
    (QUESTION_PREVIEW, "question.preview", "▎ 整组预览", "▎ Review answers"),
    (QUESTION_SKIPPED, "question.skipped", "已跳过", "Skipped"),
    (QUESTION_SEND, "question.send", "Enter 提交整组", "Enter submit"),
    (QUESTION_REVISE, "question.revise", "← 修改", "← edit"),
    (QUESTION_ACTIVE, "question.active", "限时提问", "Timed question"),
    (QUESTION_OPEN, "question.open", "等待宿主确认 · 只读", "Waiting for host · read only"),
    (QUESTION_QUEUED, "question.queued", "回答待取走", "Reply queued"),
    (QUESTION_CLAIMED, "question.claimed", "回答已取走 · 等待确认", "Reply claimed · awaiting admission"),
    (QUESTION_UNKNOWN, "question.unknown", "提交状态未知 · 请先核对", "Delivery unknown · check before resending"),
    (QUESTION_EXPIRED, "question.expired", "已到期 · 只读", "Expired · read only"),
    (QUESTION_CONTINUED, "question.continued", "可补答", "Late reply available"),
    (QUESTION_WAKE, "question.wake", "补答可能唤醒工作", "Replying may restart work"),
    (QUESTION_TIMEOUT, "question.timeout", "宿主倒计时 {n} 秒", "Host deadline in {n}s"),
    (QUESTION_HELD, "question.held", "宿主已暂停计时", "Host clock paused"),
    (QUESTION_WAIT, "question.wait", "等待宿主确认", "Awaiting host confirmation"),
    (QUESTION_SWITCH, "question.switch", "{n} 组 · Ctrl+N/P 切换", "{n} requests · Ctrl+N/P switch"),
    (QUESTION_PENDING, "question.pending", "运行中 · {n} 个问题待答", "Running · {n} pending"),
    (QUESTION_REVIEW_KEYS, "question.review_keys", "Enter 提交整组 · ← 修改 · Esc 暂放", "Enter submit · ← edit · Esc park"),
    (QUESTION_READ_KEYS, "question.read_keys", "Esc 收起 · ↑↓ 滚动", "Esc fold · ↑↓ scroll"),
    (QUESTION_EXPIRED_KEYS, "question.expired_keys", "Esc 关闭 · ↑↓ 滚动", "Esc close · ↑↓ scroll"),
    (QUESTION_FREEFORM_PLACEHOLDER, "question.freeform_placeholder", "输入回答…", "Type your answer…"),
    (SUBMIT_ALREADY_ACCEPTED, "submit.already_accepted", "本次已接受；不会自动重发", "Submission accepted; never resent automatically"),
    (SC_INPUT_ACTIONS, "input.sc_input_actions", "输入操作、未发送原稿和图片", "Input actions, unsent drafts and images"),
    (INPUT_RETRY, "input.retry", "重试", "Retry"),
    (INPUT_EDIT, "input.edit", "编辑", "Edit"),
    (INPUT_DISCARD, "input.discard", "放弃副本", "Discard copy"),
    (INPUT_COPY_RECORD, "input.copy_record", "复制核对信息", "Copy receipt details"),
    (INPUT_DETACHED_UNKNOWN, "input.detached_unknown", "送达未知 · 仅本地副本", "Delivery unknown · Local copy"),
    (INPUT_COPY_LOCAL, "input.copy_local", "复制文字", "Copy text"),
    (INPUT_RELEASED, "input.released", "原窗口已释放 · 仅本地副本", "Window released · Local copy"),
    (INPUT_ONLY_TEXT, "input.only_text", "只发文字", "Send text only"),
    (INPUT_CHECK, "input.check", "核对原记录", "Check original"),
    (INPUT_CANCEL, "input.cancel", "取消准备", "Cancel preparation"),
    (INPUT_SWAP, "input.swap", "取回或交换", "Restore or swap"),
    (INPUT_IMAGES, "input.images", "查看图片", "Images"),
    (INPUT_MODEL, "input.model", "换模型", "Change model"),
    (INPUT_PREVIEW, "input.preview", "系统预览", "Open preview"),
    (INPUT_REPLACE, "input.replace", "重选", "Replace"),
    (INPUT_REMOVE, "input.remove", "移除", "Remove"),
    (INPUT_BACK, "input.back", "返回", "Back"),
    (INPUT_CONFIRM, "input.confirm", "确认", "Confirm"),
    (INPUT_EMPTY, "input.empty", "没有暂存、图片或待处理原稿", "No stash, images or pending drafts"),
    (INPUT_CHANGED, "input.changed", "原操作已变化，请重新选择", "Operation changed. Select it again."),
    (INPUT_KEEP_IMAGES, "input.keep_images", "原图已保留。请先查看图片再移除。", "Images kept. Review them before removing."),
    (INPUT_SAVED, "input.saved", "已保存，重试才会发送", "Saved. Retry to send."),
    (INPUT_PREVIEW_FAILED, "input.preview_failed", "无法预览，可重选或移除", "Preview unavailable. Replace or remove."),
    (INPUT_REPLACED, "input.replaced", "图片已更换，尚未发送", "Image replaced. Not sent."),
    (INPUT_REPLACE_FAILED, "input.replace_failed", "请粘贴一张有效图片或其路径，原图保留", "Paste one valid image or path. Original kept."),
    (INPUT_REPLACE_HINT, "input.replace_hint", "粘贴一条图片路径，或 Ctrl+V 选剪贴板图片", "Paste one image path or press Ctrl+V for the clipboard"),
    (INPUT_ONLY_IMAGES, "input.only_images", "文字已发，图片保留", "Text sent. Images kept."),
    (INPUT_UNKNOWN, "input.unknown", "送达状态未知 · 不会自动重发", "Delivery unknown · No automatic resend"),
    (INPUT_UNKNOWN_CONFIRM, "input.unknown_confirm", "仍可能执行。仅放弃本地副本？", "May still run. Discard local copy only?"),
    (INPUT_CONFIRM_DISCARD, "input.confirm_discard", "放弃这份未发送原稿？", "Discard this unsent draft?"),
    (INPUT_CONFIRM_REMOVE, "input.confirm_remove", "仅移除选中的图片？", "Remove the selected image?"),
    (INPUT_ACTION_KEYS, "input.action_keys", "↑↓ 换项　←→ 操作　Enter 确认　Esc 返回", "↑↓ Item  ←→ Action  Enter Select  Esc Back"),
    (INPUT_EDIT_KEYS, "input.edit_keys", "就地编辑 · Enter 仅保存 · Esc 返回", "Edit here · Enter Save only · Esc Back"),
    (INPUT_COMPOSER, "input.composer", "当前输入", "Composer"),
    (INPUT_NEEDS_IMAGE, "input.needs_image", "图片不可用，请重选或明确移除", "Unavailable image. Replace or remove."),
    (INPUT_ENTRY, "input.entry", "输入操作", "Input actions"),
    (INPUT_ID, "input.id", "原记录", "Original"),
    (INPUT_NOT_ACCEPTED, "input.not_accepted", "未接受 · 原稿已保留", "Not accepted · Draft kept"),
    (INPUT_KEEP_COMMAND, "input.keep_command", "就地编辑请保留原命令名", "Keep the original command name when editing here."),
    (INPUT_KEEP_CONTENT, "input.keep_content", "原稿不能为空", "Keep some content."),
    (INPUT_COPY_SAVED, "input.copy_saved", "已保存，空框时可取回", "Saved. Restore into an empty composer."),
    (INPUT_PREPARING, "input.preparing", "本地准备中", "Preparing locally"),
    (INPUT_WITHDRAWN, "input.withdrawn", "已接收，后已撤回", "Received and later withdrawn"),
    (INPUT_QUEUED, "input.queued", "已接收，有入队记录", "Received, queue entry found"),
    (INPUT_CLAIMED, "input.claimed", "宿主已取走，仍可能退回队列", "Taken by host, may return to the queue"),
    (INPUT_RECORDED_TURN, "input.recorded_turn", "用户消息已记入，该回合已结束", "User message recorded and turn ended"),
    (INPUT_DELIVERED, "input.delivered", "已接收，有用户消息记录", "Received, user message found"),
    (SUBMIT_NOT_ACCEPTED, "submit.not_accepted", "本次未接受", "Submission not accepted"),
    (SUBMIT_ACCEPTANCE_UNKNOWN, "submit.acceptance_unknown", "送达状态未知，按 Ctrl+L 核对原记录", "Delivery unknown. Ctrl+L checks the original."),
    (SUBMIT_NEW_DRAFT_KEPT, "submit.new_draft_kept", "已保留后续输入，原文未恢复", "Newer input kept. The original was not restored."),
    (DRAFT_RECOVERY_WAITING, "submit.recovery_waiting", "有未发送的输入待恢复；清空输入框后按原顺序找回", "Unsent input is waiting to be restored; clear the composer to recover it in order"),
    (DRAFT_RECOVERY_INVALID, "submit.recovery_invalid", "输入恢复失败：草稿载荷无效，请重新输入", "Could not restore the input: invalid draft payload; please re-enter it"),
    (KEYS_APPROVAL, "keys.approval", "Enter 确认 · Esc 暂放 · Tab 选择", "Enter confirm · Esc park · Tab select"),

    // 一次性提示（notice 行 / command hint）
    // 忙时裸 Esc 的唯一反馈——回合和草稿都不动，取消走 Ctrl+C。
    (NOTICE_BUSY_ESC_CTRL_C, "notice.busy_esc_ctrl_c", "按 Ctrl+C 取消", "Press Ctrl+C to cancel"),
    (NOTICE_QUIT_CLOSE_SURFACE, "notice.quit_close_surface", "请先关闭当前面板或处理当前请求", "Close the open panel or resolve the current request before quitting"),
    (NOTICE_QUIT, "notice.quit", "再按一次 Ctrl+Q 退出", "Press Ctrl+Q again to quit"),
    (NOTICE_REWIND_ESC, "notice.rewind_esc", "再按一次 Esc 回退对话", "Press Esc again to rewind"),
    (NOTICE_DRAFT_CLEARED, "notice.draft_cleared", "草稿已暂存 · Ctrl+S 取回", "Draft stashed · Ctrl+S to restore"),
    (NOTICE_JUMP_FULLSCREEN, "notice.jump_fullscreen", "回合跳转仅在 Fullscreen 可用", "Turn jump is available in Fullscreen only"),
    (NOTICE_JUMP_NEEDS_TURNS, "notice.jump_turns", "还没有两个可跳转的回合", "No two turns to jump between yet"),
    // rework FT01：`/timeline` 在 Minimal 下不写偏好、不切模式，只给这条
    // 诚实提示（Fullscreen 才是刻度轨的可见/可交互面），并指出正确的替代模式。
    (NOTICE_TIMELINE_FULLSCREEN, "notice.timeline_fullscreen", "回合导航刻度仅在 Fullscreen 可用；用 /fullscreen 切换", "Turn ticks are Fullscreen-only; use /fullscreen"),
    // rework：`/timeline` 已保存成功、但当前真实 renderer 条件
    // 暂时画不出刻度轨时的原因行。只列真实未满足项，条件变化后由渲染期重算。
    (TIMELINE_RAIL_BLOCKED_PREFIX, "timeline.rail_blocked_prefix", "回合导航刻度已开启 · ", "Turn ticks on · "),
    (TIMELINE_RAIL_REASON_WIDTH, "timeline.rail_reason_width", "宽度 {actual} 列（需 ≥{required}）", "width {actual} (needs ≥{required})"),
    (TIMELINE_RAIL_REASON_TURNS_ONE, "timeline.rail_reason_turns_one", "当前 {actual} 回合（需 ≥{required}）", "{actual} turn (needs ≥{required})"),
    (TIMELINE_RAIL_REASON_TURNS_OTHER, "timeline.rail_reason_turns_other", "当前 {actual} 回合（需 ≥{required}）", "{actual} turns (needs ≥{required})"),
    (TIMELINE_RAIL_REASON_HEIGHT, "timeline.rail_reason_height", "高度 {actual} 行（需 ≥{required}）", "height {actual} (needs ≥{required})"),
    (TIMELINE_RAIL_REASON_SEP, "timeline.rail_reason_sep", "；", "; "),

    // 终端环境层
    // TERM=dumb 等无备用屏终端 boot 直接降级 Minimal + 提示一次；
    // Fullscreen 切换请求被拒；复用器（tmux/Zellij）提示。
    (TERMINAL_MINIMAL_DOWNGRADED, "terminal.minimal_downgraded", "终端不支持备用屏，已使用 Minimal 模式", "Terminal lacks alt-screen support; using Minimal mode"),
    (TERMINAL_MULTIPLEXER, "terminal.multiplexer", "检测到 {name}：control mode 下建议在外层普通终端使用", "Detected {name}: prefer a plain outer terminal under control mode"),
    (TERMINAL_FULLSCREEN_BLOCKED, "terminal.fullscreen_blocked", "终端不支持备用屏，无法切换 Fullscreen（保持 Minimal）", "Terminal lacks alt-screen support; Fullscreen unavailable (staying Minimal)"),
    // 极小窗分档硬撑的内容行（Grok 形态：极小时保留 composer+1 行内容）。
    (SMALL_TIER_HINT, "small.tier_hint", "窗口过小 · 已收紧留白，放大后恢复", "Window too small · spacing tightened, enlarge to restore"),
    (SMALL_TIER_COMPACT, "small.tier_compact", "窗口较小 · 紧凑显示", "Small window · compact"),
    (ENTER_IGNORED, "enter.ignored", "已忽略连按回车 · 稍候或先按方向键", "Enter ignored · wait 1s or use arrows"),
    (ENTER_IGNORED_SHORT, "enter.ignored_short", "已忽略连按回车", "Enter ignored"),
    // 退出摘要行（会话标题 + 回合数 + /resume 提示；Grok 退出摘要形态）。
    (EXIT_ENDED, "exit.ended", "会话结束", "Session ended"),
    (EXIT_RESUME_HINT, "exit.resume_hint", "输入 /resume 可恢复此会话", "type /resume to reopen it"),
    // 动态提示行的面板/补全菜单态（busy/阅读态既有分支，此为补位）。
    (KEYS_TODO_FOCUSED, "keys.todo_focused", "↑↓ 选择 · Enter 查看 · / 搜索 · f 过滤 · y 复制 · Esc 收起", "↑↓ select · Enter view · / search · f filter · y copy · Esc close"),
    // 浏览焦点段含 `gg`/`G` 首尾跳（`gg` = 当前可见集首项、`G` = 末项）。
    (KEYS_TODO_FOCUSED_PLAIN, "keys.todo_focused_plain", "↑↓ 选择 · gg/G 首尾 · / 搜索 · f 过滤 · y 复制 · Esc 收起", "↑↓ select · gg/G first/last · / search · f filter · y copy · Esc close"),
    // 两个**状态专属**提示段（「提示即契约」）——
    // `n`/`N` 只在已接受匹配器时可跳（Grok methods.rs:1560 的 `matcher.is_some()`
    // 门），入条后 `/`/`f`/`y` 不再成立（字符进查询），故各自独立成段，不把
    // 当前状态下不可用的键写进通用段。
    (KEYS_TODO_MATCHED, "keys.todo_matched", "↑↓ 选择 · gg/G 首尾 · n/N 匹配 · / 搜索 · f 过滤 · Esc 清除 · Esc 收起", "↑↓ select · gg/G first/last · n/N match · / search · f filter · Esc clear"),
    (KEYS_LIST_INPUT, "keys.list_input", "Enter 确定 · Esc 取消 · Ctrl+C 清空 · Backspace 退格", "Enter accept · Esc cancel · Ctrl+C clear · Backspace delete"),
    (KEYS_QUEUE_FOCUSED, "keys.queue_focused", "Esc 退出聚焦 · Tab 消息列表 · Ctrl+G 隐藏 · ↑↓ 选择", "Esc unfocus · Tab timeline · Ctrl+G hide · ↑↓ select"),
    // 队列聚焦提示按当前选中行的真实能力拼接，以下片段只在
    // 对应动作可用时出现（提示即契约）。
    (KEYS_QUEUE_VIEW, "keys.queue_view", "v 全文", "v full text"),
    (KEYS_QUEUE_CHECK, "keys.queue_check", "v 核对", "v check"),
    (KEYS_QUEUE_EDIT, "keys.queue_edit", "e 编辑", "e edit"),
    (KEYS_QUEUE_STEER, "keys.queue_steer", "Enter 插话", "Enter send now"),
    (KEYS_QUEUE_CANCEL, "keys.queue_cancel", "x 撤回", "x withdraw"),
    (KEYS_QUEUE_MENU, "keys.queue_menu", "点击行菜单", "click row for menu"),
    // 编辑态底栏：Enter 只结束编辑，组合 Enter 不会发送/执行 shell。
    (KEYS_QUEUE_EDITING, "keys.queue_editing", "Enter/Esc 写回 · Ctrl+C 保留修改 · Shift+Enter 换行", "Enter/Esc save · Ctrl+C keep edit · Shift+Enter newline"),
    // 队列存在而输入框/Timeline 持有键盘时的底部入口。`/queue` 始终作为
    // Stage 4：队列入口 chord 已退役，底栏只留 `/queue` 这一条可靠入口。
    (KEYS_QUEUE_ENTRY, "keys.queue_entry", " · 队列 {n} · Ctrl+G 开关", " · queue {n} · Ctrl+G toggle"),
    (KEYS_ORCA_FILE, "keys.orca_file", "↑↓ 选择 · ←→ 行内预览 · Enter 聚焦 Diff（非 Git 打开原文件） · o 聚焦原文件 · Esc 返回", "↑↓ Select · ←→ Preview · Enter Focus diff (file outside Git) · o Focus file · Esc Back"),
    (KEYS_ORCA_INLINE, "keys.orca_inline", "←→ 预览 · Enter Git 差异 · o 原文件", "←→ Preview · Enter Git diff · o File"),
    (KEYS_ORCA_ACTIONS, "keys.orca_actions", "Enter Git 差异 · o 原文件", "Enter Git diff · o File"),
    (KEYS_ORCA_ENTER, "keys.orca_enter", "Enter Git 差异", "Enter Git diff"),
    (KEYS_ORCA_OPEN, "keys.orca_open", "o 原文件", "o File"),
    (KEYS_CHANGE_FOLD, "keys.change_fold", "↑↓ 选择 · ← 收起 · → 展开 · Enter 切换 · Esc 返回", "↑↓ Select · ← Collapse · → Expand · Enter Toggle · Esc Back"),
    (KEYS_CHANGE_TOGGLE, "keys.change_toggle", "Enter 展开/收起", "Enter Expand/collapse"),
    (HINT_QUOTE, "hint.quote", "引用", "quote"),
    (HINT_COPY, "hint.copy", "复制", "copy"),
    (HINT_DETAILS, "hint.details", "详情", "view"),
    (HINT_EXPAND, "hint.expand", "展开", "expand"),
    (HINT_FOLD, "hint.fold", "折叠", "fold"),
    (HINT_INPUT, "hint.input", "Tab 输入", "Tab input"),
    (HINT_SCROLL, "hint.scroll", "↑↓ 滚动", "↑↓ scroll"),
    (HINT_FORK, "hint.fork", "分支", "Fork"),
    (FORK_INTERRUPTED, "fork.interrupted", "中断恢复的结尾不能分支", "Cannot fork a crash-recovered turn"),
    (HINT_BACK, "hint.back", "Esc 返回", "Esc back"),
    (HINT_QUOTE_BLOCK, "hint.quote_block", "引用本段", "quote block"),
    (HINT_COPY_BLOCK, "hint.copy_block", "复制本段", "copy block"),
    (HINT_COPY_ALL, "hint.copy_all", "复制全文", "copy all"),
    (HINT_BLOCK, "hint.block", "↑↓ 切段", "↑↓ block"),
    (HINT_SEARCH, "hint.search", "/ 搜索", "/ search"),
    (KEYS_HISTORY_BROWSING, "keys.history_browsing", "↑↓ 历史消息 · Esc 取消", "↑↓ history · Esc cancel"),
    (KEYS_MENU, "keys.menu", "↑↓ 选择 · Tab 采纳 · Esc 关闭", "↑↓ select · Tab accept · Esc close"),
    // doctor 自检报告（只读）。
    (MCP_TITLE, "mcp.title", "MCP 连接", "MCP connections"),
    (MCP_TEST, "mcp.test", "测试", "Test"),
    (MCP_RESTART, "mcp.restart", "重连…", "Reconnect…"),
    (MCP_READ, "mcp.read", "全文", "Read"),
    (MCP_BACK, "mcp.back", "返回", "Back"),
    (MCP_CANCEL, "mcp.cancel", "取消", "Cancel"),
    (MCP_CONFIRM, "mcp.confirm", "确认重连", "Reconnect"),
    (MCP_WARNING, "mcp.warning", "重新连接 {name}？正在使用此服务的调用可能中断。", "Reconnect {name}? Calls using this server may be interrupted."),
    (MCP_FILTER, "mcp.filter", "筛选服务", "Filter servers"),
    (MCP_EMPTY, "mcp.empty", "无受管服务", "No managed servers"),
    (MCP_UNMATCHED, "mcp.unmatched", "无匹配服务", "No matching servers"),
    (MCP_SCOPE, "mcp.scope", "只列出宿主管理的服务。Agent 私有服务和未加载的插件可能不在此处。官方连接器也可通过其他方式提供工具。测试目录与本回合授权分别计算。", "Only managed servers appear here. Agent-private servers and unloaded plugins may be absent. Official connectors can provide tools separately. Test listings and turn permissions are independent."),
    (MCP_BUSY, "mcp.busy", "处理中…", "Working…"),
    (MCP_UNTESTED, "mcp.untested", "尚未测试", "Not tested"),
    (DOCTOR_ATTENTION, "doctor.attention", "需要处理", "Needs attention"),
    (DOCTOR_READY, "doctor.ready", "● 全部就绪", "● All ready"),
    (DOCTOR_COUNT, "doctor.count", "▲ {count} 项需处理", "▲ {count} need attention"),
    (DOCTOR_COPY, "doctor.copy", "复制命令", "Copy command"),
    (DOCTOR_KITTY, "doctor.kitty", "Kitty 图形", "Kitty graphics"),
    (DOCTOR_TITLE, "doctor.title", "自检报告", "Doctor report"),
    (DOCTOR_SECTION_TERMINAL, "doctor.section_terminal", "终端能力", "Terminal capabilities"),
    (DOCTOR_FAMILY, "doctor.family", "终端家族", "Terminal family"),
    (DOCTOR_QUIT_KEY, "doctor.quit_key", "退出键", "Quit key"),
    (DOCTOR_COLOR, "doctor.color", "色深", "Color depth"),
    (DOCTOR_UNICODE, "doctor.unicode", "Unicode glyph", "Unicode glyphs"),
    (DOCTOR_ALT_SCREEN, "doctor.alt_screen", "备用屏/Inline", "Alt-screen/Inline"),
    (DOCTOR_CURSOR, "doctor.cursor", "光标形态", "Cursor shape"),
    (DOCTOR_CLIPBOARD, "doctor.clipboard", "剪贴板", "Clipboard"),
    (DOCTOR_ORCA_NOTIFY, "doctor.orca_notify", "完成由 Orca hooks 提醒，审批用 OSC 9/BEL", "Completion via Orca hooks, approvals via OSC 9/BEL"),
    (DOCTOR_NOTIFY, "doctor.notify", "通知", "Notifications"),
    (DOCTOR_MULTIPLEXER, "doctor.multiplexer", "复用器", "Multiplexer"),
    (DOCTOR_SECTION_CONFIG, "doctor.section_config", "宿主与配置", "Host and profile"),
    (DOCTOR_ON, "doctor.on", "开", "on"),
    (DOCTOR_OFF, "doctor.off", "关", "off"),
    (DOCTOR_YES, "doctor.yes", "支持", "supported"),
    (DOCTOR_NO, "doctor.no", "不支持", "unsupported"),
    (DOCTOR_AVAILABLE, "doctor.available", "可用", "available"),
    (DOCTOR_UNAVAILABLE, "doctor.unavailable", "不可用（已降级 Minimal）", "unavailable (degraded to Minimal)"),

    // 提问卡 / 审批卡
    (PATCH_PARTIAL_MOVE, "patch.partial_move", "已写入 {destination}，源文件 {source} 仍在", "Wrote {destination}, kept source {source}"),
    (PATCH_APPROVAL, "patch.approval", "确认补丁", "Review patch"),
    (PATCH_PLAN, "patch.plan", "补丁计划 · {n} 项", "Patch · {n} ops"),
    (PATCH_DELETE_ALERT, "patch.delete_alert", "⚠ 删除 {n} 项", "! Delete {n}"),
    (PATCH_ADD, "patch.add", "增", "Add"),
    (PATCH_UPDATE, "patch.update", "改", "Edit"),
    (PATCH_DELETE, "patch.delete", "删", "Delete"),
    (PATCH_MOVE, "patch.move", "移", "Move"),
    (PATCH_CHECK, "patch.check", "先预检 · 中途失败不回滚", "Preflight first · no rollback on failure"),
    (PATCH_KNOWN, "patch.known", "已知", "Known"),
    (PATCH_UNCHANGED, "patch.unchanged", "未改动任何文件", "No files changed"),
    (PATCH_SUCCESS, "patch.success", "成功", "Succeeded"),
    (PATCH_STOPPED, "patch.stopped", "中途停住", "Patch stopped"),
    (PATCH_OMITTED, "patch.omitted", "… 省略 {n} 行", "… {n} lines omitted"),
    (PATCH_COMPLETED, "patch.completed", "已完成", "Completed"),
    (PATCH_NOT_COMPLETED, "patch.not_completed", "未完成", "Incomplete"),
    (PATCH_DONE, "patch.done", "已改", "Applied"),
    (PATCH_REJECTED, "patch.rejected", "已拒绝", "Rejected"),
    (PATCH_UNKNOWN, "patch.unknown", "写入结果未确认", "Write outcome unknown"),
    (PATCH_CANCELLED, "patch.cancelled", "审批已取消", "Approval cancelled"),
    (PATCH_NO_APPROVAL, "patch.no_approval", "审批不可用 · 未执行", "Approval unavailable · skipped"),
    (PATCH_AUTO_DENIED, "patch.auto_denied", "自动审核拒绝", "Auto review denied"),
    (PATCH_AUTO_FAILED, "patch.auto_failed", "自动审核失败 · 未执行", "Auto review failed · skipped"),
    (PATCH_INVALID, "patch.invalid", "参数无效 · 未执行", "Invalid arguments · skipped"),
    (PATCH_PERMISSION, "patch.permission", "权限拒绝 · 未写入", "Permission denied · no writes"),
    (PATCH_ABORTED, "patch.aborted", "执行前中止", "Aborted before dispatch"),
    (PATCH_SKIPPED, "patch.skipped", "未执行", "Not executed"),
    (PATCH_PARK, "patch.park", "暂放", "Park"),
    (PATCH_RAW, "patch.raw", "原文", "Raw"),
    (PATCH_CLOSE, "patch.close", "收起", "Close"),
    (PATCH_PREFLIGHT, "patch.preflight", "预检未通过 · 未写入", "Rejected before any change"),
    (PATCH_FAILED, "patch.failed", "失败", "Failed"),
    (APPROVAL_COLLAPSED, "approval.collapsed", "另 {n} 条折叠", "{n} folded"),
    (APPROVAL_GROUP, "approval.group", "↑↓ 切换 · Esc 暂放整组 · Tab 选择", "↑↓ switch · Esc park all · Tab select"),
    (APPROVAL_UNVERIFIED, "approval.unverified", "无法唯一核实参数", "Cannot uniquely verify arguments"),
    (APPROVAL_PAGE, "approval.page", "PgUp/Dn 翻页", "PgUp/Dn page"),
    (APPROVAL_EXEC, "approval.exec", "  将执行 · {cmd}", "  will run · {cmd}"),
    (APPROVAL_EXEC_PREFIX, "approval.exec_prefix", "  将执行 · ", "  will run · "),
    (APPROVAL_MORE_ROWS, "approval.more_rows", "  … {n} 行更多", "  … {n} more lines"),
    // 审批卡 Ctrl+F 展开/收起完整参数。折叠态在预览截断处给出
    // 与 Grok 同形的 `… Ctrl-F to expand` 指示；展开态把收起手势与滚动范围
    // 钉在决策行上方，长参数用与 Viewer 相同的 PageUp/PageDown 与
    // Shift+↑↓/Home/End 读到最后一行，不再把溢出正文当死路计数。
    (APPROVAL_EXPAND, "approval.expand", "  Ctrl+F 展开完整参数", "  Ctrl+F expand full arguments"),
    (APPROVAL_EXPAND_MORE, "approval.expand_more", "  … {n} 行更多 · Ctrl+F 展开完整参数", "  … {n} more lines · Ctrl+F expand full arguments"),
    // 折叠入口是钉住行（真实宿主长 reason 会吃满正文）；窄窗按宽度退到
    // 短变体，最后保留裸 `Ctrl+F`，手势本身绝不被裁掉。
    (APPROVAL_EXPAND_MORE_COMPACT, "approval.expand_more_compact", "  … {n} 行 · Ctrl+F 展开", "  … {n} lines · Ctrl+F expand"),
    (APPROVAL_EXPAND_COMPACT, "approval.expand_compact", "  Ctrl+F 展开", "  Ctrl+F expand"),
    (APPROVAL_EXPAND_KEYS, "approval.expand_keys", "Ctrl+F 展开", "Ctrl+F expand"),
    (APPROVAL_COLLAPSE, "approval.collapse", "  Ctrl+F 收起完整参数", "  Ctrl+F collapse full arguments"),
    (APPROVAL_SCROLL, "approval.scroll", "Ctrl+F 收起 · {start}-{end}/{total} · PgUp/PgDn 翻页 · Shift+↑↓ 滚动", "Ctrl+F fold · {start}-{end}/{total} · PgUp/PgDn page · Shift+↑↓ scroll"),
    // 窄窗（<47 列）时整行 footer 会被终端裁掉，滚动入口随之不可知；按可用
    // 宽度退到更短的变体，最后至少保留 PgUp/Dn 这个可执行入口。
    (APPROVAL_SCROLL_COMPACT, "approval.scroll_compact", "{start}-{end}/{total} · PgUp/Dn 翻页 · Ctrl+F 收起", "{start}-{end}/{total} · PgUp/Dn page · Ctrl+F fold"),
    (APPROVAL_SCROLL_MIN, "approval.scroll_min", "PgUp/Dn 翻页 {start}-{end}/{total}", "PgUp/Dn page {start}-{end}/{total}"),
    (APPROVAL_SCROLL_MIN_COLLAPSE, "approval.scroll_min_collapse", "Ctrl+F 收起 PgUp/Dn 翻页 {start}-{end}/{total}", "Ctrl+F fold PgUp/Dn page {start}-{end}/{total}"),
    (APPROVAL_SCROLL_AND_COLLAPSE_KEYS, "approval.scroll_and_collapse_keys", "Ctrl+F 收起 PgUp/Dn 翻", "Ctrl+F fold PgUp/Dn go"),
    (APPROVAL_SCROLL_KEYS, "approval.scroll_keys", "PgUp/Dn 翻页", "PgUp/Dn page"),
    (APPROVAL_COLLAPSE_COMPACT, "approval.collapse_compact", "  Ctrl+F 收起", "  Ctrl+F collapse"),
    (APPROVAL_COLLAPSE_KEYS, "approval.collapse_keys", "Ctrl+F 收起", "Ctrl+F fold"),
    // 卡槽只有 3-4 行时正文放不下；状态行必须明说「未显示」或给出可滚动
    // 区间，不能静默只剩两个决策项。
    (APPROVAL_STATUS_HIDDEN, "approval.status_hidden", "? approval · {tool} · {n} 行未显示（窗口过小）", "? approval · {tool} · {n} lines hidden (window too small)"),
    (APPROVAL_STATUS_HIDDEN_SHORT, "approval.status_hidden_short", "? {n} 行未显示（窗口过小）", "? {n} lines hidden (window too small)"),
    (APPROVAL_STATUS_SCROLL, "approval.status_scroll", "? {tool} · {start}-{end}/{total} · PgUp/Dn 翻页", "? {tool} · {start}-{end}/{total} · PgUp/Dn page"),
    (APPROVAL_STATUS_SCROLL_SHORT, "approval.status_scroll_short", "? {start}-{end}/{total} · PgUp/Dn 翻页", "? {start}-{end}/{total} · PgUp/Dn page"),
    (APPROVAL_STATUS_CLIPPED, "approval.status_clipped", "? approval · {tool} · 还有 {n} 行", "? approval · {tool} · {n} more lines"),
    (APPROVAL_STATUS_CLIPPED_SHORT, "approval.status_clipped_short", "? 还有 {n} 行", "? {n} more lines"),
    (APPROVAL_CLIPPED, "approval.clipped", "  … 还有 {n} 行未显示（窗口高度限制）", "  … {n} more lines not shown (window height limit)"),
    (APPROVAL_ALLOW_ONCE, "approval.allow_once", "允许一次", "Allow once"),
    (APPROVAL_DENY, "approval.deny", "拒绝", "Deny"),

    // 权限预设（包装面；en 用官方英文名）
    (PERM_PRESET_READ_ONLY, "perm.preset_read_only", "只读", "Read only"),
    (PERM_PRESET_WORKSPACE_WRITE, "perm.preset_workspace_write", "工作区读写", "Workspace write"),
    (PERM_PRESET_DANGER, "perm.preset_danger", "完全访问", "Danger full access"),
    (PERM_PRESET_CUSTOM, "perm.preset_custom", "自定义", "Custom"),
    // `auto` 独立文案 —— 宿主
    // autoAdmit 集成（experimental per-call），绝不呈现为「始终批准」。
    (PERM_PRESET_AUTO, "perm.preset_auto", "自动审查", "Auto review"),
    (PERM_SWITCHED, "perm.switched", "已切换到 {label}（{value}）", "Switched to {label}"),
    (PERM_DANGER_LOCATED, "perm.danger_located", "已选中「完全访问」。按 Enter 查看确认，Esc 取消。", "Danger full access selected. Press Enter to review, or Esc to cancel."),
    // 危险确认瞬间重验发现目录/selection 已漂移 —— 确认失效，
    // 回到按环数据刷新后的列表（不 emit）。
    (PERM_CONFIRM_STALE, "perm.confirm_stale", "权限目录已变化，本次确认已失效 —— 请在列表中重新选择", "Permission catalog changed; the confirmation expired — pick again from the list"),
    // `defaultPreset`（宿主 catalog）在 `/permission` 列表内的默认标记。
    (PERM_DEFAULT_MARK, "perm.default_mark", "（默认）", "(default)"),
    (PERM_PICKER_TITLE, "perm.picker_title", "选择权限预设：", "Select permission preset:"),
    (PERM_PICKER_EMPTY, "perm.picker_empty", "  当前组合不提供权限控制", "  This combination provides no permission control"),
    (PERM_DANGER_IMPACT, "perm.danger_impact", "! 无沙箱限制 · 执行命令、修改文件", "! Unsandboxed commands and file changes"),
    (PERM_DANGER_CONFIRM, "perm.danger_confirm", "完全访问。无沙箱限制，可执行命令和修改文件。再按 Enter 确认，Esc 取消。", "Danger full access allows commands and file changes without sandboxing. Press Enter again to confirm, or Esc to cancel."),
    (PERM_DANGER_CONFIRM_COMPACT, "perm.danger_confirm_compact", "! Enter 确认 · Esc 取消", "! Enter confirm · Esc cancel"),
    (PERM_PICKER_FOOTER, "perm.picker_footer", "↑/↓ 移动 · Enter 应用 · Esc 关闭", "↑/↓ move · Enter apply · Esc close"),

    // 模型选择器（单一扁平模糊列表 + effort 子阶段；
    // 三阶段的 providers 头文案随之删除）
    (MODEL_STAGE_MODELS, "model.stage_models", "选择模型：", "Select model:"),
    (MODEL_STAGE_REASONING, "model.stage_reasoning", "选择推理档位", "Choose reasoning effort"),
    (MODEL_FILTER, "model.filter", "搜索：{q}", "Search: {q}"),
    (MODEL_NO_MATCH, "model.no_match", "找不到匹配的模型", "No matching models"),
    (MODEL_EFFORT_AUTO_DESCRIPTION, "model.effort_auto_description", "省略字段，由提供方决定", "Use provider choice"),
    (MODEL_NO_REASONING, "model.no_reasoning", "没有可选推理档位", "No reasoning levels available"),
    (MODEL_ROUTE_CHANGE, "model.route_change", "默认模型", "Default model"),
    (MODEL_SELECTED_ROUTE, "model.selected_route", "已选", "Selected"),
    (MODEL_EFFORT_BACK, "model.effort_back", "↑↓ 选择 · Enter 确认 · Esc 返回模型", "↑↓ select · Enter confirm · Esc back to models"),
    (MODEL_LOADING_EFFORT, "model.loading_effort", "正在读取思考深度… · Esc 取消", "Loading thinking depth… · Esc cancel"),
    (MODEL_DETAILS_TITLE, "model.details_title", "模型详情", "Model details"),
    (MODEL_DETAILS_FOOTER, "model.details_footer", "↑↓ 或滚轮滚动 · Esc 返回", "↑↓ or wheel to scroll · Esc back"),
    (MODEL_DETAILS_FOOTER_SCROLL, "model.details_footer_scroll", "{start}-{end}/{total} · ↑↓ 或滚轮滚动 · Esc 返回", "{start}-{end}/{total} · ↑↓ or wheel to scroll · Esc back"),
    (MODEL_DETAIL_NAME, "model.detail_name", "名称", "Name"),
    (MODEL_DETAIL_PROVIDER, "model.detail_provider", "提供方", "Provider"),
    (MODEL_DETAIL_ID, "model.detail_id", "模型 ID", "Model ID"),
    (MODEL_DETAIL_DESCRIPTION, "model.detail_description", "描述", "Description"),
    (MODEL_DETAIL_STATUS, "model.detail_status", "状态", "State"),
    (MODEL_DETAIL_NOT_CURRENT, "model.detail_not_current", "未选中", "not selected"),

    // /display / /statusline 配置选择器
    (CFG_DISPLAY_TITLE, "cfg.display_title", "消息显示", "Message display"),
    (CFG_DISPLAY_PRESET, "cfg.display_preset", "显示预设", "Display preset"),
    (CFG_PRESET_DEFAULT, "cfg.preset.default", "默认", "Default"),
    (CFG_PRESET_VERBOSE, "cfg.preset.verbose", "详细", "Detailed"),
    (CFG_PRESET_DEBUG, "cfg.preset.debug", "调试", "Debug"),
    (CFG_PRESET_CUSTOM, "cfg.preset.custom", "自定义", "Custom"),
    (CFG_CURRENT_DIFFERS, "cfg.current_differs", "生效值不同（{value}）", "Current value differs ({value})"),
    (CFG_VALUE_ON, "cfg.value_on", "开启", "On"),
    (CFG_VALUE_OFF, "cfg.value_off", "关闭", "Off"),
    (CFG_KEYS_SUMMARY, "cfg.keys_summary", "Space 展开 · Enter 保存", "Space expand · Enter save"),
    (CFG_HELP_PRESET, "cfg.help.preset", "修改单项后变为自定义。", "Edits make it Custom."),
    (CFG_HELP_THINKING, "cfg.help.thinking", "显示模型的思考过程。", "Show the model’s reasoning."),
    (CFG_HELP_ACTIVITY, "cfg.help.activity", "待确认时暂停计时。计时显示在输入框上方。", "Pauses on confirm. Timer above input."),
    (CFG_HELP_QUEUE_COUNT, "cfg.help.queue_count", "顶栏显示待发数量。", "Queued count above input."),
    (CFG_HELP_BALANCE_LOGIN, "cfg.help.balance_login", "用 /login 登录。", "Sign in with /login."),
    (CFG_HELP_BALANCE_CHECKING, "cfg.help.balance_checking", "正在查询余额。", "Checking balance…"),
    (CFG_HELP_BALANCE_FAILED, "cfg.help.balance_failed", "余额查询失败。 /usage 按 r 重试", "Check failed. /usage then r."),
    (CFG_HELP_BALANCE_STALE, "cfg.help.balance_stale", "上次余额。可在 /usage 刷新。", "Last balance. Refresh /usage."),
    (CFG_HELP_BALANCE, "cfg.help.balance", "在 /usage 查看或刷新。", "View or refresh in /usage."),
    (CFG_KEYS_PRESET, "cfg.keys_preset", "←→ 改预设 · Esc", "←→ preset · Esc"),
    (CFG_KEYS_TOGGLE, "cfg.keys_toggle", "Space/Enter 切换 · Esc", "Space/Enter toggle · Esc"),
    (CFG_KEYS_SUMMARY_SHORT, "cfg.keys_summary_short", "Space 展开 · Enter", "Space expand · Enter"),
    (CFG_KEYS_EDIT_SHORT, "cfg.keys_edit_short", "←→ · Enter · Esc", "←→ · Enter · Esc"),
    (CFG_STATUS_ITEMS, "cfg.status_items", "状态条目", "status items"),
    (CFG_PREVIEW, "cfg.preview", "预览中：{label}", "Previewing: {label}"),
    (CFG_PREVIEW_NO_CHANGE, "cfg.preview_no_change", "预览中：{label}（无变化）", "Previewing: {label} (no change)"),
    (CFG_PREVIEW_DELTA, "cfg.preview_delta", "预览中：{label}（+{on} / −{off} 项）", "Previewing: {label} (+{on} / −{off} items)"),
    (CFG_SECTION_PRESETS, "cfg.section_presets", "预设", "Presets"),
    (CFG_SECTION_ITEMS, "cfg.section_items", "自定义条目", "Items (Custom)"),
    (CFG_ITEMS_SUMMARY, "cfg.items_summary", "  {marker} 自定义条目（{on}/{total} 开）", "  {marker} Custom items ({on}/{total} on)"),
    (CFG_STATUS_TITLE, "cfg.status_title", "状态栏", "Status line"),
    (CFG_SAVED_UNAVAILABLE, "cfg.saved_unavailable", "无法读取此范围的保存设置", "Saved settings are unavailable for this scope"),
    (CFG_VALUE_SAVED, "cfg.value_saved", "保存值", "Saved value"),
    (CFG_OVERRIDE_LEGEND, "cfg.override_legend", "• 表示当前作用域已覆盖默认值", "• Overridden in this scope"),

    // settings 浮层（Grok settings modal 交互形态；字段/选项文案由 TS
    // 本地化随载荷下发，这里只收编面板自身 chrome）
    (SETTINGS_HELP_LANGUAGE, "settings.help.language", "选择界面文字使用的语言。", "Choose the interface language."),
    (SETTINGS_HELP_THEME, "settings.help.theme", "更改主题会立即保存到当前范围。", "Theme changes save immediately in the current scope."),
    (SETTINGS_HELP_BACKGROUND, "settings.help.background", "控制后台输出提示的汇总频率。", "Set how often background output is summarized."),
    (SETTINGS_HELP_STARTUP, "settings.help.startup", "下次启动 DSH 时生效。", "Takes effect the next time DSH starts."),
    (SETTINGS_HELP_PRESET, "settings.help.preset", "在子页确认后保存为新会话默认预设。", "Confirm in the picker to save the default for new sessions."),
    (SETTINGS_TITLE, "settings.title", "设置", "Settings"),
    (SCOPE_CONVERSATION, "settings.page_conversation", "当前会话", "This session"),
    (SCOPE_PROJECT, "settings.page_project", "当前项目", "This project"),
    (SCOPE_DEFAULTS, "settings.page_defaults", "用户默认", "User defaults"),
    (SCOPE_SHORT_SESSION, "scope.short_session", "会话", "Ses"),
    (SCOPE_SHORT_PROJECT, "scope.short_project", "项目", "Prj"),
    (SCOPE_SHORT_USER, "scope.short_user", "默认", "Usr"),
    (SETTINGS_BACK_TO_PAGE, "settings.back_to_page", "‹ 返回{page}", "‹ Back to {page}"),
    (SETTINGS_GO_TO_PAGE, "settings.go_to_page", "↑↓ 选择 · Enter 跳转 · / 搜索 · Esc", "↑↓ select · Enter go to page · / search · Esc"),
    (SETTINGS_TOGGLE_KEYS, "settings.toggle_keys", "Space/Enter 切换 · / · Esc", "Space/Enter toggle · / · Esc"),
    (SETTINGS_STEP_KEYS, "settings.step_keys", "←→ 改值 · / · Esc", "←→ change · / · Esc"),
    (SETTINGS_CYCLE, "settings.cycle", "逐项修改", "Change value"),
    (SETTINGS_CHOOSE_KEY, "settings.choose_key", "↑↓ 选择 · Enter 选值 · / 搜索 · Esc", "↑↓ select · Enter choose value · / search · Esc"),
    (SETTINGS_OPEN_KEY, "settings.open_key", "Enter 打开 · / · Esc", "Enter open · / · Esc"),
    (SETTINGS_TOGGLE_KEYS_SHORT, "settings.toggle_keys_short", "←→ · Enter · Esc", "←→ · Enter · Esc"),
    (SHEET_SETTINGS_CLOSE_GROUP, "sheet.settings_close_group", "关闭设置", "Close settings"),
    (SETTINGS_PRESET_LOADING, "settings.preset_loading", "正在读取默认预设", "Loading the default preset"),
    (SETTINGS_PRESET_UNAVAILABLE, "settings.preset_unavailable", "默认预设不可用", "Default preset unavailable"),
    (PRESET_SAVING_DEFAULT, "preset.saving_default", "正在保存默认预设…", "Saving the default preset…"),
    (SETTINGS_ENTER_ACTION, "settings.enter_action", "打开", "Open"),
    (PERMISSION_PANEL_TITLE, "permission.panel_title", "选择权限", "Choose permissions"),
    (EFFORT_PANEL_TITLE, "effort.panel_title", "选择思考深度", "Choose thinking depth"),
    (MODEL_SCOPE_TITLE, "model.scope_title", "选择模型", "Select model"),
    (MODEL_SAVE_AND_APPLY, "model.save_and_apply", "Enter 保存并应用到当前对话", "Enter save and apply to this conversation"),
    (MODEL_SAVE_APPLY_FOOTER, "model.save_apply_footer", "Enter 保存并应用到本对话", "Enter save and apply to this chat"),
    (MODEL_SAVE_APPLY_EXIT, "model.save_apply_exit", "Enter 保存并应用", "Enter save & apply"),
    (MODEL_DEFAULT_NAV, "model.default_nav", "↑↓ 选择 · Esc 返回", "↑↓ select · Esc back"),
    (MODEL_HELP_RECOVERY, "model.help_recovery", "恢复会话时优先使用会话记录，缺少记录时使用默认设置。", "When you resume a session, its saved model takes priority. Defaults apply if the session has no saved model."),
    (SHEET_TAB_PAGE, "sheet.tab_page", "Tab 切页 · Shift+Tab 上一页", "Tab switch page · Shift+Tab previous page"),
    (SHEET_TAB_PAGE_SHORT, "sheet.tab_page_short", "Tab 切页", "Tab switch page"),
    (SHEET_TAB_SWITCH, "sheet.tab_switch", "Tab 切换", "Tab switch"),
    (SHEET_CLOSE_HINT, "sheet.close_hint", "Esc 关闭", "Esc close"),
    (SHEET_BACK_HINT, "sheet.back_hint", "Esc 返回", "Esc back"),
    (SHEET_EXPAND, "sheet.expand", "展开", "Expand"),
    (SHEET_PICK_PRESET, "sheet.pick_preset", "选预设", "Choose preset"),
    (SHEET_HELP, "sheet.help", "? 更多", "? More"),
    (SHEET_HELP_TOOLTIP, "sheet.help_tooltip", "查看此处可用的快捷键", "Show shortcuts for this panel"),
    (SHEET_HELP_BACK, "sheet.help_back", "? / Esc 返回", "? / Esc back"),
    (RESULT_READER_TITLE, "result.reader_title", "回执全文", "Full result"),
    (RESULT_READ_HELP, "result.read_help", "查看本次回执全文", "Read the full result"),
    (RESULT_SHEET_HINT, "result.sheet_hint", "全文：? 更多 → D", "Full result: ? More → D"),
    (RESULT_SHORTCUTS_HINT, "result.shortcuts_hint", "全文：Ctrl+. → D", "Full result: Ctrl+. → D"),
    (SHEET_KEYS_SELECT, "sheet.keys_select", "↑↓ 选择 · Enter 确认 · Esc 关闭", "↑↓ select · Enter confirm · Esc close"),
    (SHEET_CLOSE, "sheet.close", "关闭面板", "Close panel"),
    (SHEET_LOGIN_COPY_LINK, "sheet.login_copy_link", "复制登录链接", "Copy login link"),
    (SHEET_CANCEL, "sheet.cancel", "请求取消", "Request cancellation"),
    (SHEET_CHANGE_TAB, "sheet.change_tab", "切换顶部标签", "Switch tabs"),
    (SHEET_TOGGLE_VALUE, "sheet.toggle_value", "切换当前值", "Change current value"),
    (SHEET_SAVE_VALUE, "sheet.save_value", "保存到选定作用域", "Save to selected scope"),
    (SHEET_OPEN_ROW, "sheet.open_row", "打开选中项", "Open selected item"),
    (SHEET_RESUME_KEYS, "sheet.resume_keys", "↑↓ 选择 · ←→ 展开/折叠 · Enter 切换 · Esc 关闭", "↑↓ select · ←→ expand/collapse · Enter switch · Esc close"),
    (SHEET_RESUME_COMPACT, "sheet.resume_compact", "↑↓ 选择 · Enter · Esc 关闭", "↑↓ select · Enter · Esc close"),
    (SHEET_RESUME_UNARCHIVE, "sheet.resume_unarchive", "在已归档页取消归档", "Unarchive in archived view"),
    (SHEET_RESUME_TREE, "sheet.resume_tree", "收起或展开会话树", "Collapse or expand branch"),
    (SHEET_RESUME_FILTER_ACTION, "sheet.resume_filter_action", "筛选会话、未读或草稿", "Filter sessions, unread or drafts"),
    (SHEET_RESUME_COPY_ID, "sheet.resume_copy_id", "复制完整 Session ID", "Copy full session ID"),
    (SHEET_RESUME_LEGEND, "sheet.resume_legend", "● 当前会话  ! 未读  !N 含 N 个未读子会话", "● current session  ! unread  !N N unread child sessions"),
    (SHEET_RESUME_PIN, "sheet.resume_pin", "切换会话置顶", "Toggle session pin"),
    (SHEET_RESUME_ARCHIVE_ACTION, "sheet.resume_archive_action", "归档选中会话", "Archive selected session"),
    (SHEET_TEAM_TITLE, "sheet.team_title", " Team 工作台 ", " Team "),
    (SHEET_SELECT_ITEM, "sheet.select_item", "选择条目", "Select item"),
    (SHEET_TEAM_ENABLE, "sheet.team_enable", "开启 Team", "Enable Team"),
    (SHEET_TEAM_DISABLE, "sheet.team_disable", "关闭 Team", "Turn off Team"),
    (SHEET_TEAM_ENTER, "sheet.team_enter", "查看记录", "View record"),
    (SHEET_TEAM_DETAIL, "sheet.team_detail", "详情", "Details"),
    (SHEET_TEAM_HIDE, "sheet.team_hide", "收起", "Hide"),
    (SHEET_TEAM_OWNER, "sheet.team_owner", "跳转到负责成员", "Jump to assignee"),
    (SHEET_TEAM_STOP, "sheet.team_stop", "终止作业", "Stop job"),
    (SHEET_TEAM_INTERRUPT, "sheet.team_interrupt", "打断回合", "Interrupt turn"),
    (SHEET_TEAM_DETAIL_SCROLL, "sheet.team_detail_scroll", "滚动正文", "Scroll detail"),
    (SHEET_TEAM_DETAIL_SCROLL_PAGE, "sheet.team_detail_scroll_page", "正文翻页", "Scroll detail page"),
    (SHEET_TEAM_DETAIL_SCROLL_ENDS, "sheet.team_detail_scroll_ends", "正文首尾", "Detail top/bottom"),
    (SHEET_TODO_FIND, "sheet.todo_find", "搜索及跳转匹配", "Find and jump to matches"),
    (SHEET_TODO_FILTER_ACTION, "sheet.todo_filter_action", "筛选或隐藏已完成", "Filter or hide completed"),
    (SHEET_COPY, "sheet.copy", "复制选中项", "Copy selected item"),
    (SC_OTHER, "sc.other", "Tab 其他情境", "Tab other contexts"),
    (SC_ACTIVE, "sc.active", "Tab 当前可用", "Tab available now"),
    (SC_OTHER_TITLE, "sc.other_title", "其他情境的快捷键", "Shortcuts in other contexts"),
    (SHEET_MOVE_CURSOR, "sheet.move_cursor", "移动输入光标", "Move the input cursor"),
    (SHEET_SETTINGS_LIST, "sheet.settings_list", "返回列表", "Return to the list"),
    (SHEET_SETTINGS_ENUM, "sheet.settings_enum", "↑↓ 选择 · Enter 保存 · Esc 返回", "↑↓ select · Enter save · Esc back"),
    (SHEET_SETTINGS_FILTER, "sheet.settings_filter", "↑↓ / Enter 返回列表 · Esc 清空/返回", "↑↓ / Enter return to list · Esc clear/back"),
    (SHEET_SETTINGS_FILTER_SHORT, "sheet.settings_filter_short", "↑↓ Enter · Esc", "↑↓ Enter · Esc"),
    (SHEET_SETTINGS_KEYS_SHORT, "sheet.settings_keys_short", "↑↓ · / · Esc", "↑↓ · / · Esc"),
    (SHEET_SETTINGS_KEYS, "sheet.settings_keys", "↑↓ 选择 · / 搜索 · Esc", "↑↓ select · / search · Esc"),
    (SHEET_KEYS_SHORT, "sheet.keys_short", "↑↓ · Enter · Esc", "↑↓ · Enter · Esc"),
    (SHEET_KEYS_CONFIG_SHORT, "sheet.keys_config_short", "↑↓ · Tab · Esc", "↑↓ · Tab · Esc"),
    (SHEET_LIST_ENDS, "sheet.list_ends", "Ctrl+Home / Ctrl+End 到列表首尾", "Ctrl+Home / Ctrl+End jump to the list ends"),
    (SHEET_LOGIN_MOVE, "sheet.login_move", "Ctrl+P / Ctrl+N 选择 · 滚轮浏览", "Ctrl+P / Ctrl+N select · wheel to scroll"),
    (SHEET_LOGIN_CANCEL, "sheet.login_cancel", "Ctrl+C 请求取消", "Ctrl+C request cancellation"),
    (SHEET_SEARCH_KEYS, "sheet.search_keys", "输入即筛选 · ←/→ Home/End 移动光标 · Backspace/Delete 编辑 · 粘贴可输入字面 ?", "Type to filter · ←/→ Home/End move the cursor · Backspace/Delete edit · paste for a literal ?"),
    (SHEET_VIEW_DETAILS, "sheet.details_key", "查看详情", "View details"),
    (SHEET_DETAIL_NAV, "sheet.detail_nav", "↑↓ PgUp/PgDn Home/End 或滚轮浏览", "↑↓ PgUp/PgDn Home/End or wheel to scroll"),
    (SHEET_SETTINGS_CLOSE, "sheet.settings_close", "F2 / Ctrl+, / Cmd+, 开关设置", "F2 / Ctrl+, / Cmd+, toggle settings"),
    (SHEET_CONFIG_CLOSE, "sheet.config_close", "Esc 关闭", "Esc close"),
    (SETTINGS_INHERITED, "settings.inherited", "继承", "Inherited"),
    (SCOPE_INHERITED_USER, "settings.inherits_user", "继承用户全局", "Inherited from user settings"),
    (SETTINGS_INHERITED_PROJECT, "settings.inherits_project", "继承当前项目", "Inherited from this project"),
    (SCOPE_USING_DEFAULT, "settings.uses_default", "使用默认值", "Using the default"),
    (SETTINGS_PRODUCT_DEFAULT, "settings.product_default", "产品默认", "Built-in default"),
    (PRESET_TITLE, "preset.title", "Agent 预设", "Agent preset"),
    (PRESET_BADGE, "preset.badge", "{name} ▾", "{name} ▾"),
    (PRESET_SUGGEST, "preset.suggest", "{name} · Agent 预设 ▾", "{name} · Agent preset ▾"),
    (PRESET_SAVE_DEFAULT, "preset.save_default", "当前对话和默认设置", "This conversation and defaults"),
    (PRESET_FUTURE, "preset.future", "仅新会话默认", "New sessions only"),
    (PRESET_FUTURE_HELP, "preset.future_help", "当前会话沿用原预设。", "Current session keeps its preset."),
    (PRESET_NO_ROWS, "preset.no_rows", "没有可用的 Agent 预设", "No agent presets available"),
    (PRESET_PICKER_KEYS, "preset.picker_keys", "↑↓ 选择 · Enter 确认 · Esc 返回", "↑↓ select · Enter confirm · Esc back"),
    (PRESET_PICKER_KEYS_SHORT, "preset.picker_keys_short", "Enter 确认 · Esc 返回", "Enter confirm · Esc back"),
    (SETTINGS_FILTER, "settings.filter", "搜索：{q}", "Search: {q}"),
    (SETTINGS_FILTER_PLACEHOLDER, "settings.filter_placeholder", "搜索设置…", "Search settings…"),
    (SETTINGS_EMPTY, "settings.empty", "（没有可显示的设置项）", "(no settings to show)"),
    (SETTINGS_EMPTY_FILTER, "settings.empty_filter", "（没有匹配的设置项）", "(no matching settings)"),
    (SETTINGS_BOOL_ON, "settings.bool_on", "开", "on"),
    (SETTINGS_BOOL_OFF, "settings.bool_off", "关", "off"),
    (SETTINGS_UNSUPPORTED, "settings.unsupported", "（不可编辑）", "(read-only)"),
    // 被锁行以锁定原因替代控件。宿主
    // `SettingsNamespaceView` 无锁定原因字段（0.2.0-rc.1 核对），载荷只带
    // `locked: true` 时按本地「宿主锁定」级文案降级；载荷带 `lockReason`
    // 时原样渲染（宿主权威）。
    (SETTINGS_LOCK_MARK, "settings.lock_mark", "[锁]", "[lock]"),
    (SETTINGS_LOCKED, "settings.locked", "宿主锁定", "Host-managed"),
    // {keys} 由设置面与速查共用的平台提示填入。
    // 开关提示：`{keys}` 是平台开关 chord（Cmd），窄窗退到最短真实键。
    // 详情视图（完整 label / id / 类型 / 值 / 选项表 / 锁定原因；v 打开）。
    (SETTINGS_DETAILS_TITLE, "settings.details_title", "设置项详情", "Setting details"),
    (SETTINGS_DETAILS_FOOTER, "settings.details_footer", "↑/↓ PgUp/PgDn 滚轮 · Esc 返回列表", "↑/↓ PgUp/PgDn wheel · Esc back"),
    (SETTINGS_DETAILS_FOOTER_SCROLL, "settings.details_footer_scroll", "{start}-{end}/{total} · ↑/↓ PgUp/PgDn 滚轮 · Esc 返回列表", "{start}-{end}/{total} · ↑/↓ PgUp/PgDn wheel · Esc back"),
    (SETTINGS_DETAIL_LABEL, "settings.detail_label", "名称", "Name"),
    (SETTINGS_DETAIL_SAVED_VALUE, "settings.detail_saved_value", "保存值", "Saved value"),
    (SETTINGS_DETAIL_VALUE, "settings.detail_value", "当前生效", "Current value"),
    (SETTINGS_DETAIL_OPTIONS, "settings.detail_options", "可选项", "Options"),
    (SETTINGS_DETAIL_STATUS, "settings.detail_status", "状态", "Status"),
    (SETTINGS_DETAIL_LOCKED, "settings.detail_locked", "锁定原因", "Lock reason"),
    (SETTINGS_DETAIL_EFFECT, "settings.detail_effect", "效果", "Effect"),
    (SETTINGS_DELIVERABLES_EFFECT, "settings.deliverables_effect", "关闭后也停用交付工具", "Turning this off also disables the deliverable tool"),
    (SETTINGS_JOB_OUTPUT_EFFECT, "settings.job_output_effect", "仅控制后台输出提示，后台任务和日志照常", "Controls background output notices. Background tasks and logs continue as usual."),

    // 提交队列
    (QUEUE_SUMMARY, "queue.summary", "队列 {parts} · /queue", "Queue {parts} · /queue"),
    (QUEUE_STATE_STAGED, "queue.state_staged", "待准入", "Preparing"),
    (QUEUE_STATE_QUEUED, "queue.state_queued", "下一回合", "Next turn"),
    (QUEUE_STATE_STEERED, "queue.state_steered", "下一步", "Next step"),
    (QUEUE_STATE_CLAIMED, "queue.state_claimed", "已取走", "Taken"),
    (QUEUE_STOPPING, "queue.stopping", "停止收尾中", "Stopping"),
    (QUEUE_WAITING, "queue.waiting", "等待继续", "Paused"),
    (QUEUE_WAITING_TO_WAKE, "queue.waiting_to_wake", "继续待处理", "Resume pending"),
    (QUEUE_REQUESTED, "queue.requested", "已请求继续", "Resume requested"),
    (QUEUE_WAKE_UNKNOWN, "queue.wake_unknown", "继续结果未知", "Resume unconfirmed"),
    (QUEUE_UNKNOWN, "queue.unknown", "送达未知", "Delivery unknown"),
    (QUEUE_CONTEXT_ORDER, "queue.context_order", "含宿主上下文，按原序", "Host context in original order"),
    (QUEUE_IN_ORDER, "queue.in_order", "按原序", "Original order"),
    (QUEUE_RESUME, "queue.resume", "r 继续", "r resume"),
    (QUEUE_FOCUS, "queue.focus", "Tab 聚焦", "Tab focus"),
    (QUEUE_CLEAR, "queue.clear", "Ctrl+X 清空", "Ctrl+X clear"),
    (QUEUE_CLEAR_CONFIRM, "queue.clear_confirm", "再按 Ctrl+X 撤回 × 标记的 {n} 项", "Ctrl+X again to withdraw {n} marked ×"),
    (QUEUE_CLEAR_EXCLUDES, "queue.clear_excludes", "保留上下文、补答和已取走项", "Keeps context, replies and taken items"),
    (QUEUE_UNSENT, "queue.unsent", "{n} 项未发送", "{n} unsent"),
    (QUEUE_PAUSE_REASON_MODEL, "queue.pause_reason_model", "模型错误结束回合", "turn failed on a model error"),
    // queue/steer interaction: the row itself distinguishes a
    // pending queue message from a message already attached to the current
    // turn. Widths mirror the old raw kind column (6 columns max).
    (QUEUE_PANEL_TITLE, "queue.panel_title", "提交队列", "Submission queue"),
    (QUEUE_KIND_QUEUE, "queue.kind_queue", "队列", "prompt"),
    (QUEUE_KIND_STEER, "queue.kind_steer", "插话发送", "steer"),
    (QUEUE_KIND_IMAGE, "queue.kind_image", "图片", "image"),
    (QUEUE_KIND_SHELL, "queue.kind_shell", "Shell", "shell"),
    (QUEUE_TITLE, "queue.title", "提交队列", "Submission queue"),
    (QUEUE_KIND_CONTEXT, "queue.kind_context", "宿主上下文", "Context"),
    (QUEUE_KIND_REPLY, "queue.kind_reply", "问题回复", "Reply"),
    (QUEUE_EMPTY, "queue.empty", "  当前没有待处理输入", "  No pending input"),
    (QUEUE_FOOTER, "queue.footer", "↑↓ 选择 · Esc 返回", "↑↓ select · Esc back"),
    (QUEUE_FOOTER_PASSIVE, "queue.footer_passive", "Tab 聚焦队列 · Ctrl+G 隐藏", "Tab focus queue · Ctrl+G hide"),
    (QUEUE_FOOTER_RECEIPT, "queue.footer_receipt", "Ctrl+G 隐藏", "Ctrl+G hide"),
    (QUEUE_FOOTER_MENU, "queue.footer_menu", "↑↓ 选择 · Enter 执行 · Esc 退出聚焦", "↑↓ select · Enter run · Esc unfocus"),
    (QUEUE_MENU_VIEW, "queue.menu_view", "查看全文", "View full text"),
    (QUEUE_MENU_EDIT, "queue.menu_edit", "编辑", "Edit"),
    (QUEUE_MENU_SEND, "queue.menu_send", "插话发送", "Send now"),
    (QUEUE_MENU_CANCEL, "queue.menu_cancel", "撤回", "Withdraw"),
    (QUEUE_BTN_SEND_NOW, "queue.btn_send_now", "[Enter 插话]", "[Enter send]"),
    (QUEUE_BTN_EDIT, "queue.btn_edit", "[e 编辑]", "[e edit]"),
    (QUEUE_BTN_CANCEL, "queue.btn_cancel", "[x 撤回]", "[x withdraw]"),
    (QUEUE_VIEW_TITLE, "queue.view_title", "队列消息", "Queued message"),
    (QUEUE_PENDING_FALLBACK, "queue.pending_fallback", "待处理输入", "Pending input"),
    (INFO_MULTILINE, "info.multiline", "多行 · 行尾 \\ 换行", "multiline · trailing \\ wraps"),
    (INFO_QUEUE_EDITING, "info.queue_editing", "编辑队列 · Enter/Esc 写回 · Ctrl+C 保留修改", "Queue edit · Enter/Esc save · Ctrl+C keep edit"),
    (INFO_QUEUE_EDIT_UNAVAILABLE, "info.queue_edit_unavailable", "条目已开始或不可编辑，未进入编辑", "The entry started or is not editable; editing did not start"),
    (INFO_QUEUE_EDIT_PARKED, "info.queue_edit_parked", "修改已保留 · e 继续编辑", "Changes kept · e to resume editing"),
    (INFO_QUEUE_EDIT_BUSY, "info.queue_edit_busy", "正在编辑另一条队列条目，先完成当前编辑", "Another queue entry is being edited; finish it first"),
    // 写回被取走（taken/gone）是用户已经看到的正常发送/消费，不再用内部
    // 状态文案打扰；只有真实写回错误才给简洁的用户可见提示。
    (INPUT_QUEUE, "input.queue", "聚焦队列", "Focus queue"),
    (INPUT_QUEUE_SAVING, "input.queue_saving", "队列修改待确认", "Queue edit unconfirmed"),
    (INPUT_QUEUE_EDIT, "input.queue_edit", "队列修改未写入", "Unsaved queue edit"),
    (INFO_QUEUE_EDIT_FINAL_FAILED, "info.queue_edit_final_failed", "条目未保存，Ctrl+L 找回修改", "Entry not saved. Ctrl+L to recover the edit."),
    (INFO_QUEUE_EDIT_EMPTY, "info.queue_edit_empty", "内容为空未写入队列，条目保留原内容", "Empty text was not written; the entry keeps its previous content"),

    // Todo 与工作区控制事件
    (TODO_EMPTY, "todo.empty", "暂无待办。", "No todo items."),
    (TODO_ALL_DONE, "todo.all_done", "全部完成。", "All done."),
    (TODO_CANCELLED, "todo.cancelled", "{c} 项取消。", "{c} cancelled."),
    (TODO_DONE_CANCELLED, "todo.done_cancelled", "{d} 项完成。{c} 项取消。", "{d} done. {c} cancelled."),
    (TODO_MORE, "todo.more", "… +{n} 项", "… +{n} more"),
    // 切片 C（todo-panel-presentation「长文本的读处」）：选中截断行的两
    // 行溢出预览 —— 行末剩余行数计数（N 为超出 2 行预览之外的折行数，与
    // Minimal 的「… +N 项」条目计数语义不同物）；以及溢出压过键位提示后仍保
    // 留的最短退出/返回提示（N Risks：Esc 收起恒先让位保留、Enter 查看次之）。
    (TODO_OVERFLOW_MORE, "todo.overflow_more", "… (+{n} 行)", "… (+{n} lines)"),
    (TODO_OVERFLOW_KEY_ESC, "todo.overflow_key_esc", "Esc 收起", "Esc collapse"),
    (TODO_OVERFLOW_KEY_ESC_CLEAR, "todo.overflow_key_esc_clear", "Esc 清除", "Esc clear"),
    (TODO_OVERFLOW_KEY_ENTER, "todo.overflow_key_enter", "Enter 查看", "Enter view"),
    // 切片 A（todo-panel-presentation 呈现节）：停靠面板标题行 —— 全量
    // 三计数（按全集，不随 `h` 过滤变化）；窄窗缩写档（降级阶梯②）；
    // `h` 隐藏后缀。标题不再用中点分隔，三组
    // 「标签 + 计数」以空白分组（全量档「进行中 N   待办 M   完成 K」），
    // 窄档退到与行级字形同源的 `▶N □M ✓K`，中英文各自按显示列判宽。
    (TODO_STATUS_ACTIVE, "todo.status_active", "进行中", "In progress"),
    (TODO_STATUS_DONE, "todo.status_done", "已完成", "Done"),
    (TODO_STATUS_PENDING, "todo.status_pending", "待处理", "Pending"),
    (TODO_STATUS_BLOCKED, "todo.status_blocked", "受阻", "Blocked"),
    (TODO_PROGRESS, "todo.progress", "{done}/{total} 完成", "{done}/{total} done"),
    (TODO_ACTIVE_COUNT, "todo.active_count", "{n} 进行中", "{n} active"),
    (TODO_BLOCKED_COUNT, "todo.blocked_count", "{n} 受阻", "{n} blocked"),
    (TODO_UNKNOWN_COUNT, "todo.unknown_count", "{n} 未知", "{n} unknown"),
    (TODO_TITLE_FULL, "todo.title_full", "进行中 {r}   待办 {p}   完成 {d}", "{r} in progress   {p} pending   {d} done"),
    (TODO_TITLE_HIDDEN, "todo.title_hidden", "（+{n} 已隐藏）", " (+{n} hidden)"),
    // Todo 面板内
    // `/` 搜索条 / `f` 过滤条 / `n`+`N` 匹配跳转 / `y` 复制。Grok 源头：
    // `views/list_pane/state/methods.rs:1540-1575`（`/`·`f`·`n`·`N`）、
    // `:1632-1638`（`y`）、`state/mod.rs:167-186`（`InputBarMode::prompt()`）、
    // `render.rs:499-556`（底部条：开条左对齐标签 / 已接受匹配器右对齐 dim
    // 状态）；具体启用配置 `views/todo_pane.rs:205-214`。
    // 标签照抄 Grok 原串形（`search: ` / `filter: `），`{mode}` 段按 locale 折。
    (LIST_SEARCH_LABEL, "list.search_label", "搜索: ", "search: "),
    (LIST_FILTER_LABEL, "list.filter_label", "过滤: ", "filter: "),
    (LIST_MODE_SEARCH, "list.mode_search", "搜索", "search"),
    (LIST_MODE_FILTER, "list.mode_filter", "过滤", "filter"),
    (LIST_MATCH_STATUS, "list.match_status", "[{mode}: {query}]", "[{mode}: {query}]"),
    (TODO_COPY_SCOPE, "todo.copy_scope", "待办项", "todo item"),
    (WS_INVALID_SNAPSHOT, "ws.invalid_snapshot", "任务快照格式无效", "Invalid task snapshot payload"),
    (WS_INVALID_TRANSCRIPT, "ws.invalid_transcript", "子代理 transcript 格式无效", "Invalid subagent transcript payload"),
    (WS_INVALID_JOB_OUTPUT, "ws.invalid_job_output", "后台输出通知格式无效", "Invalid job output notification payload"),
    (WS_PANEL_ERROR, "ws.panel_error", "Team：{msg}", "Team: {msg}"),

    // 后台任务输出通知（只读档，job_output 折叠行）
    (JOB_OUTPUT_SUMMARY, "job_output.summary", "后台输出 · {label} · {count} · {channels}", "Job output · {label} · {count} · {channels}"),
    (JOB_OUTPUT_LINES_ONE, "job_output.lines_one", "+{n} 行", "+{n} line"),
    (JOB_OUTPUT_LINES_OTHER, "job_output.lines_other", "+{n} 行", "+{n} lines"),
    (JOB_OUTPUT_COALESCED, "job_output.coalesced", "合并 {n} 次推送", "{n} pushes merged"),
    (JOB_OUTPUT_TRIMMED, "job_output.trimmed", "⋯ 前段输出已截断（完整流见落盘/注册表）⋯", "⋯ earlier output trimmed (full stream in registry/spill) ⋯"),
    (JOB_OUTPUT_GAP, "job_output.gap", "⋯ 此处输出缺失 ⋯", "⋯ output missing here ⋯"),
    (JOB_OUTPUT_LOSSY, "job_output.lossy", "⋯ 更早输出已被环淘汰 ⋯", "⋯ earlier output evicted by the ring ⋯"),
    (JOB_OUTPUT_SPILLED, "job_output.spilled", "输出已落盘", "output spilled to disk"),
    (JOB_OUTPUT_DONE, "job_output.done", "后台任务完成 · {label}", "Job completed · {label}"),
    (JOB_OUTPUT_KILLED, "job_output.killed", "后台任务已终止 · {label}", "Job stopped · {label}"),
    (JOB_OUTPUT_FAILED, "job_output.failed", "后台任务失败 · {label}", "Job failed · {label}"),
    (JOB_OUTPUT_RUNNING, "job_output.running", "后台任务运行中 · {label}", "Job running · {label}"),
    (JOB_OUTPUT_STOPPING, "job_output.stopping", "后台任务停止中 · {label}", "Job stopping · {label}"),
    (JOB_STATUS_RUNNING, "job.status_running", "运行中", "Running"),
    (JOB_STATUS_STOPPING, "job.status_stopping", "停止中", "Stopping"),
    (JOB_STATUS_COMPLETED, "job.status_completed", "已完成", "Completed"),
    (JOB_STATUS_FAILED, "job.status_failed", "失败", "Failed"),
    (JOB_STATUS_KILLED, "job.status_killed", "已终止", "Stopped"),
    (SHELL_STATUS_QUEUED, "shell.status_queued", "已排队", "queued"),
    (SHELL_STATUS_DENIED, "shell.status_denied", "已拒绝", "denied"),
    (SHELL_STATUS_DROPPED, "shell.status_dropped", "已丢弃", "dropped"),
    (SHELL_TIMED_OUT, "shell.timed_out", "已超时", "timed out"),
    (SHELL_ABORTED, "shell.aborted", "已中止", "aborted"),
    // one retained observer source in the Viewer. The overlap is honestly
    // unknown: the public seam carries no offset for the promoted consuming
    // read, so the section never claims to be disjoint from the canonical
    // result above it.
    (FS_OBSERVED_SECTION, "fs.observed_section", "后台观察输出 · {job} · 当前保留输出可能与上方结果重叠", "Background observer output · {job} · retained output may overlap the result above"),
    // a canonical primary result keeps the secondary
    // observer log collapsed behind one ordinary-user entry. The real job id
    // and overlap note stay inside the expanded diagnostic sections.
    (FS_OBSERVER_GROUP_ONE, "fs.observer_group_one", "▸ 后台日志 · {n} 行 · e 展开", "▸ Background log · {n} line · e expand"),
    (FS_OBSERVER_GROUP_OTHER, "fs.observer_group_other", "▸ 后台日志 · {n} 行 · e 展开", "▸ Background log · {n} lines · e expand"),
    (FS_OBSERVER_GROUP_EXPANDED_ONE, "fs.observer_group_expanded_one", "▾ 后台日志 · {n} 行 · e 收起", "▾ Background log · {n} line · e collapse"),
    (FS_OBSERVER_GROUP_EXPANDED_OTHER, "fs.observer_group_expanded_other", "▾ 后台日志 · {n} 行 · e 收起", "▾ Background log · {n} lines · e collapse"),
    (FS_OBSERVER_LIMITED, "fs.observer_limited", "部分输出缺失", "some output missing"),
    // one chrome row under an execution card pointing at the retained
    // detail. Counts retained logical lines only; never output text.
    (TOOLS_BACKGROUND_OUTPUT, "tools.background_output", "后台输出 {n} 行 · {channels} · Enter 查看", "Job output · {n} lines · {channels} · Enter to view"),
    (TOOLS_BACKGROUND_OUTPUT_NO_CHANNEL, "tools.background_output_no_channel", "后台输出 {n} 行 · Enter 查看", "Job output · {n} lines · Enter to view"),

    // 工具行 / 折叠
    (TOOLS_MERGED_ONE, "tools.merged_one", "浏览 {n} 项", "Browse {n} item"),
    (TOOLS_MERGED_OTHER, "tools.merged_other", "浏览 {n} 项", "Browse {n} items"),
    (THINKING_COLLAPSED, "thinking.collapsed", "▸ Thinking · {n} 行", "▸ Thinking · {n} lines"),
    (MEMBER_TRANSCRIPT_TITLE, "member_transcript.title", "成员记录", "Member transcript"),
    (TRANSCRIPT_HINT, "transcript.hint", "Esc 返回 Team 工作台 · ↑↓/PgUp/PgDn", "Esc back to Team · ↑↓/PgUp/PgDn"),
    // transcript 全量转写逃逸面（Minimal；Grok 形态是
    // $PAGER 悬停，dsh 以 print-once + 回滚提示等价实现）。
    (RESUME_WAIT_UNKNOWN, "resume.wait_unknown", "切换结果尚未确认 · Ctrl+Q 两次退出", "Switch outcome unknown · Ctrl+Q twice to quit"),
    (MINIMAL_RESUMED, "resume.minimal_separator", "── 已切换会话 ──", "── Switched session ──"),
    (TRANSCRIPT_TITLE, "transcript.title", "── 会话转写（/transcript 全量投影）──", "── Session transcript (/transcript full projection) ──"),
    (TRANSCRIPT_DONE, "transcript.done", "完整转写已打印 —— 向上滚动查看", "Full transcript printed — scroll up to review"),
    (TRANSCRIPT_FAILED, "transcript.failed", "转写输出失败（已打印部分保留）", "Transcript write failed (printed part kept)"),
    (TRANSCRIPT_EMPTY, "transcript.empty", "尚无会话内容可转写", "No session content to transcript yet"),
    (TRANSCRIPT_FULLSCREEN_HINT, "transcript.fullscreen_hint", "Fullscreen 时间线即全量历史；/transcript 在 Minimal 下打印转写", "The Fullscreen timeline is the full history; /transcript prints in Minimal"),
    (TRANSCRIPT_LIVE, "transcript.live", "…（流中内容 · 当前投影）", "…(streaming · current projection)"),
    (TRANSCRIPT_THINKING, "transcript.thinking", "▤ 思考", "▤ Thinking"),
    (EXPAND_APPENDED, "expand.appended", "完整内容已追加到 scrollback 尾部", "Full content appended to the scrollback tail"),
    (EXPAND_SNAPSHOT_ONLY, "expand.snapshot_only", "（历史快照重印：当前会话已不含该执行的最新后台输出）", "(historical snapshot reprint: the current session no longer holds this execution's latest background output)"),
    (EXPAND_NONE, "expand.none", "没有可展开的已截断块（先在 Minimal 触发一次长输出工具调用）", "No expandable truncated block (trigger one long-output tool call in Minimal first)"),
    (FOLD_HINT_OLDER, "fold.hint_older", "… {n} 行较早内容 · Enter 查看完整内容", "… {n} earlier lines · Enter to view full content"),
    (FOLD_HINT_MORE, "fold.hint_more", "… {n} 行更多 · Enter 查看完整内容", "… {n} more lines · Enter to view full content"),
    // compact tool card grammar. Action words are
    // UI vocabulary derived from the presenter card/kind; the object stays the
    // real presenter field (command/path/query/URL). No per-tool-name table.
    (TOOL_ACTION_RUN, "tool.action_run", "执行", "Run"),
    (TOOL_ACTION_READ, "tool.action_read", "读取", "Read"),
    (TOOL_ACTION_SEARCH, "tool.action_search", "搜索", "Search"),
    (TOOL_ACTION_BROWSE, "tool.action_browse", "浏览", "Browse"),
    (TOOL_ACTION_EDIT, "tool.action_edit", "修改", "Edit"),
    (TOOL_ACTION_WRITE, "tool.action_write", "写入", "Write"),
    (TOOL_ACTION_OPEN, "tool.action_open", "打开", "Open"),
    (TOOL_ACTION_THOUGHT, "tool.action_thought", "思考", "Thought"),
    (TOOL_ACTION_TASK, "tool.action_task", "待办", "Task"),
    (TOOL_ACTION_JOBS, "tool.action_jobs", "后台", "Jobs"),
    (TOOL_ACTION_GOAL, "tool.action_goal", "目标", "Goal"),
    (TOOL_ACTION_MCP, "tool.action_mcp", "MCP", "MCP"),
    (TOOL_ACTION_AGENT, "tool.action_agent", "代理", "Agent"),
    (TOOL_ACTION_TERMINAL, "tool.action_terminal", "终端", "Terminal"),
    (TOOL_ACTION_SKILL, "tool.action_skill", "技能", "Skill"),
    (TOOL_ACTION_ASK, "tool.action_ask", "提问", "Ask"),
    (TOOL_ACTION_DELIVER, "tool.action_deliver", "交付", "Deliver"),
    (TOOL_ACTION_TOOLS, "tool.action_tools", "工具", "Tools"),
    (TL_APPROVE, "tl.approve", "待确认", "Approve"),
    (TL_RETRY_SHORT, "tl.retry_short", "重试", "Retry"),
    (TL_RETRY, "tl.retry", "将重试", "Retrying"),
    (TL_MORE_ACTIONS, "tl.more_actions", "… 其余 {n} 项", "… +{n} more"),
    (TOOL_ACTION_CALL, "tool.action_call", "调用", "Call"),
    (TOOL_ACTION_PATCH, "tool.action_patch", "补丁", "Patch"),
    (TOOL_ACTION_PLAN_CREATE, "tool.action_plan_create", "创建计划", "Create plan"),
    (TOOL_ACTION_TASK_UPDATE, "tool.action_task_update", "更新任务", "Update task"),
    (TOOL_ACTION_PLAN_READ, "tool.action_plan_read", "读取计划", "Read plan"),
    (TOOL_ACTION_TASK_PULL, "tool.action_task_pull", "拉取任务", "Pull task"),
    (TOOL_ACTION_LIST_RESOURCES, "tool.action_list_resources", "列出资源", "List resources"),
    (TOOL_ACTION_LIST_TEMPLATES, "tool.action_list_templates", "列出模板", "List templates"),
    (TOOL_ACTION_READ_RESOURCE, "tool.action_read_resource", "读取资源", "Read resource"),
    (TOOL_STATUS_RUNNING, "tool.status_running", "运行中", "running"),
    (TOOL_STATUS_COMPLETED, "tool.status_completed", "完成", "completed"),
    (TOOL_STATUS_FAILED, "tool.status_failed", "失败", "failed"),
    (TOOL_STATUS_CANCELLED, "tool.status_cancelled", "已取消", "cancelled"),
    (TOOL_STATUS_UNFINISHED, "tool.status_unfinished", "未完成", "unfinished"),
    (TOOL_STATUS_STOPPED, "tool.status_stopped", "已停止", "stopped"),
    (TOOL_STATUS_UNKNOWN, "tool.status_unknown", "状态未知", "status unknown"),
    (TOOL_STATUS_EXIT, "tool.status_exit", "exit {code}", "exit {code}"),
    (TOOL_STATUS_SIGNAL, "tool.status_signal", "signal {signal}", "signal {signal}"),
    (TOOL_PREVIEW_HINT, "tool.preview_hint", "… 省略 {n} 行 · Enter 查看详情", "… {n} lines omitted · Enter for details"),
    (TOOL_MINIMAL_HINT, "tool.minimal_hint", "… 省略 {n} 行 · /expand 查看全文", "… {n} lines omitted · /expand for full text"),
    (TOOL_MINIMAL_COLLAPSED, "tool.minimal_collapsed", "… /expand 查看全文", "… /expand for full text"),
    (TOOL_DETAIL_FACTS, "tool.detail_facts", "执行事实", "Execution facts"),
    (TOOL_DETAIL_ARGS, "tool.detail_args", "原始参数", "Raw arguments"),
    (TOOL_DETAIL_RESULT, "tool.detail_result", "原始结果", "Raw result"),
    (TOOL_DETAIL_META, "tool.detail_meta", "结果元数据", "Result metadata"),
    (TOOL_DETAIL_REASON, "tool.detail_reason", "失败原因", "Failure reason"),
    (TOOL_DETAIL_DESCRIPTION, "tool.detail_description", "宿主描述", "Presenter description"),
    (TOOL_DETAIL_CWD, "tool.detail_cwd", "工作目录", "cwd"),
    (TOOL_DETAIL_OFFSET, "tool.detail_offset", "起始行", "from line"),
    (TOOL_DETAIL_TOTAL, "tool.detail_total", "总行数", "total lines"),
    (TOOL_DETAIL_EXIT, "tool.detail_exit", "退出码", "exit"),
    (TOOL_DETAIL_SIGNAL, "tool.detail_signal", "信号", "signal"),
    (TOOL_DETAIL_ERROR, "tool.detail_error", "错误", "error"),
    (TOOL_DETAIL_STARTED, "tool.detail_started", "开始", "started"),
    (TOOL_DETAIL_FINISHED, "tool.detail_finished", "完成", "finished"),
    (TOOL_DETAIL_ELAPSED, "tool.detail_elapsed", "耗时", "elapsed"),
    (TOOL_DETAIL_JOB, "tool.detail_job", "后台任务", "background job"),
    (TOOL_DETAIL_TRUNCATED, "tool.detail_truncated", "结果已截断", "result truncated"),
    (TOOL_DETAIL_SPILL, "tool.detail_spill", "输出已落盘", "output spilled to disk"),
    (TOOL_DETAIL_IS_ERROR, "tool.detail_is_error", "错误结果", "error result"),

    // 工具结果视图（Block Viewer 内容面）
    (VIEW_PATHS_TOTAL, "view.paths_total", "共 {total} 个路径{suffix}", "{total} paths{suffix}"),
    (VIEW_MATCHES_TOTAL, "view.matches_total", "共 {total} 个匹配{suffix}", "{total} matches{suffix}"),
    (VIEW_TRUNCATED, "view.truncated", "（已截断）", " (truncated)"),
    // host-facts：失败结果卡的 raw user-facing reason 行（宿主语义：仅
    // 呈现、模型不可见；有则一行、无则不占行）。
    (TOOLS_FAILURE_REASON, "tools.failure_reason", "原因 · {reason}", "reason · {reason}"),
    // 转后台提示保留真实 jobId。后台输出从 Viewer 的 `tools.background_output` 行打开。
    (TOOLS_PROMOTED_HINT, "tools.promoted_hint", "已转后台（job {job}）", "moved to background (job {job})"),

    // Fullscreen 折叠期标记（时代文案收编）
    (FS_RECENT_MESSAGES, "fs.recent_messages", "近期引用", "Recent messages"),
    (FS_CHECKPOINT_TOGGLE, "fs.checkpoint_toggle", "→ 展开 · ← 收起 · Enter 阅读", "→ Expand · ← Collapse · Enter Read"),
    (FS_ATTEMPT, "fs.attempt", "请求尝试 #{seq} · 未生成最终答复", "Attempt #{seq} · No final reply"),
    (FS_ATTEMPT_LIMIT, "fs.attempt_limit", "请求尝试 #{seq} · 达到输出上限", "Attempt #{seq} · Output limit reached"),
    (FS_ATTEMPT_FAILURE, "fs.attempt_failure", "请求尝试 #{seq} · 请求失败", "Attempt #{seq} · Request failed"),
    (FS_LOWERED_LIMIT, "fs.lowered_limit", "输出上限已下调至 {n} tokens", "Output limit lowered to {n} tokens"),
    (FS_CREDENTIAL_HINT, "fs.credential_hint", "请核对当前提供方的凭据与启动环境，再重新请求。", "Check the provider credentials and launch environment before retrying."),
    (FS_LIMIT_HINT, "fs.limit_hint", "可再次输入继续，或让模型分段回答。", "Ask for a shorter reply or continue from the cutoff."),
    (FS_SUMMARY_OPEN, "fs.summary_open", "Enter 看摘要", "Enter Summary"),
    (FS_SURFACE_UPDATE, "fs.surface_update", "上下文已更新", "Context updated"),
    (FS_SUMMARY_BLOCK_CLICK, "fs.summary_block_click", "  复制区块  ", "  Copy block  "),
    (FS_SUMMARY_ALL_CLICK, "fs.summary_all_click", "  复制文档  ", "  Copy document  "),
    (FS_SUMMARY_BACK_CLICK, "fs.summary_back_click", " ← 回对话 ", " ← Back "),
    (FS_SUMMARY_BLOCK, "fs.summary_block", " 复制区块 y ", " Copy block y "),
    (FS_SUMMARY_ALL, "fs.summary_all", " 复制文档 Y ", " Copy document Y "),
    (FS_SUMMARY_NAV, "fs.summary_nav", "↑↓ 区块 · / 搜索", "↑↓ Blocks · / Find"),
    (FS_SUMMARY_MISSING, "fs.summary_missing", "无摘要正文", "No summary text"),
    (FS_SUMMARY_RETURN, "fs.summary_return", "Tab 输入框", "Tab composer"),
    (FS_SUMMARY_PARKED, "fs.summary_parked", "Tab 返回卡片", "Tab to card"),
    (FS_SUMMARY_UNAVAILABLE, "fs.summary_unavailable", "无可用摘要", "No summary available"),
    (FS_SUMMARY_RECORD, "fs.summary_record", "Enter 查看说明 · Tab 输入框", "Enter Details · Tab composer"),
    (FS_SUMMARY_EMPTY, "fs.summary_empty", "该历史记录不包含摘要文本。", "This record has no summary text."),
    (FS_SUMMARY_BACK, "fs.summary_back", " ← Esc 回对话 ", " ← Esc Back "),
    (FS_SUMMARY_FIND, "fs.summary_find", "字面搜索", "Literal search"),
    (FS_SUMMARY_CLEAR, "fs.summary_clear", "  Esc 清除", "  Esc Clear"),
    (FS_COMPACTION_SUMMARY, "fs.compaction_summary", "压缩摘要", "Compaction summary"),
    (FS_SHADOW_TOKENS, "fs.shadow_tokens", " · 约 -{n} tok", " · ~-{n} tok"),
    (FS_ELAPSED, "fs.elapsed", "耗时 {d}", "took {d}"),
    (FS_TURN_ENDED, "fs.turn_ended", "结束 {t}", "ended {t}"),
    (FS_TURN_TOTAL, "fs.turn_total", "总用量 {n}", "total {n}"),
    (FS_TURN_ROUTE, "fs.turn_route", "路由 {routes}", "route {routes}"),
    (FS_TURN_N, "fs.turn_n", "回合 {n}", "Turn {n}"),
    // 时间线（默认活动折叠 / 详细聚合 / Debug 链路 / 回合尾）
    (TL_OPS_ONE, "tl.ops_one", "{n} 次操作", "{n} action"),
    (TL_OPS_OTHER, "tl.ops_other", "{n} 次操作", "{n} actions"),
    (TL_FILES_ONE, "tl.files_one", "{n} 个文件", "{n} file"),
    (TL_FILES_OTHER, "tl.files_other", "{n} 个文件", "{n} files"),
    (TL_PLAN_OPS_ONE, "tl.plan_ops_one", "{n} 次计划操作", "{n} plan action"),
    (TL_PLAN_OPS_OTHER, "tl.plan_ops_other", "{n} 次计划操作", "{n} plan actions"),
    (TL_RESOURCES_ONE, "tl.resources_one", "{n} 项资源", "{n} resource"),
    (TL_RESOURCES_OTHER, "tl.resources_other", "{n} 项资源", "{n} resources"),
    (TL_TEMPLATES_ONE, "tl.templates_one", "{n} 项模板", "{n} template"),
    (TL_TEMPLATES_OTHER, "tl.templates_other", "{n} 项模板", "{n} templates"),
    (TL_RESOURCE_OPS_ONE, "tl.resource_ops_one", "{n} 次资源操作", "{n} resource action"),
    (TL_RESOURCE_OPS_OTHER, "tl.resource_ops_other", "{n} 次资源操作", "{n} resource actions"),
    (TL_READ_OPS_ONE, "tl.read_ops_one", "{n} 次读取", "{n} read"),
    (TL_READ_OPS_OTHER, "tl.read_ops_other", "{n} 次读取", "{n} reads"),
    (TL_BLOCKED_ONE, "tl.blocked_one", "{n} 项受阻", "{n} blocked"),
    (TL_BLOCKED_OTHER, "tl.blocked_other", "{n} 项受阻", "{n} blocked"),
    (TL_CREATED, "tl.created", "已创建", "Created"),
    (TL_TURN_SPEED, "tl.turn_speed", "输出 {v} tok/s", "output {v} tok/s"),
    (TL_TURN_USAGE_UNAVAILABLE, "tl.turn_usage_unavailable", "本轮用量不可用", "Turn usage unavailable"),
    (TL_TURN_USAGE_TOGGLE, "tl.turn_usage_toggle", "{n} Tokens · 本轮用量", "{n} tokens · turn usage"),
    (TL_STEP_OPEN, "tl.step_open", "未结束", "open"),
    (TL_DEBUG_TRACE, "tl.debug_trace", "链路", "trace"),
    (TL_DEBUG_ID, "tl.debug_id", "标识", "id"),
    (TL_DEBUG_ARGS, "tl.debug_args", "参数", "args"),
    (TL_DEBUG_RETURN, "tl.debug_return", "返回", "result"),
    (TL_ANOMALY_TAG, "tl.anomaly_tag", "[异常]", "[ERR]"),
    (TL_PENDING_TAG, "tl.pending_tag", "[待确认]", "[WAIT]"),
    (TL_FILE_CONFLICT, "tl.file_conflict", "存在冲突", "conflict"),
    (TL_FILE_PARTIAL, "tl.file_partial", "部分文件记录", "partial file records"),
    (TL_FILE_PARTIAL_SHORT, "tl.file_partial_short", "部分记录", "partial"),
    (FS_COMPACTED_TITLE, "fs.compacted_title", "上下文已压缩", "Context compacted"),
    (FS_COMPACTED_BODY, "fs.compacted_body", "以下是 Session Log 的最新 surface 版本。", "Below is the latest surface version of the Session Log."),
    (FS_COMPACTING, "fs.compacting", "压缩中…", "Compacting…"),
    (FS_COMPACTION_INTERRUPTED, "fs.compaction_interrupted", "压缩中断（未完成）", "Compaction interrupted (incomplete)"),
    (FS_MINIMAL_INTERRUPTED, "fs.minimal_interrupted", "── 压缩中断（未完成）──", "── compaction interrupted (incomplete) ──"),
    (FS_COMPACTION_FAILED, "fs.compaction_failed", "压缩失败：{err}", "Compaction failed: {err}"),
    (FS_MINIMAL_FAILED, "fs.minimal_failed", "── 压缩失败：{err} ──", "── compaction failed: {err} ──"),
    (FS_PRUNED, "fs.pruned", "已修剪 · 约 -{n} tok", "pruned · ~-{n} tok"),
    (FS_HEADER_CHANGE, "fs.header_change", "模型/配置变更 → {route}", "Model/config changed → {route}"),
    (FS_ROUTE, "fs.route", "路由 → {route}", "Route → {route}"),
    (FS_SYSTEM_MESSAGE, "fs.system_message", "系统", "System"),
    (FS_DEVELOPER_MESSAGE, "fs.developer_message", "开发者", "Developer"),
    (FS_FILE_DELIVERED, "fs.file_delivered", "交付文件 · {name}", "Delivered · {name}"),
    (CHANGE_SHORT_WORKSPACE, "changes.short_workspace", "快照", "Snapshot"),
    (CHANGE_SHORT_TOOLS, "changes.short_tools", "工具", "Tools"),
    (CHANGE_WORKSPACE, "changes.workspace", "本轮快照", "Turn snapshot"),
    (CHANGE_TOOLS, "changes.tools", "本轮工具记录", "Turn file tools"),
    (CHANGE_ONE, "changes.one", "1 个文件", "1 file"),
    (CHANGE_SHORT_MISSING, "changes.short_missing", " · ±?", " · ±?"),
    (CHANGE_COUNT, "changes.count", "{n} 个文件", "{n} files"),
    (CHANGE_PARTIAL, "changes.partial", "（省略 {n} 项）", " ({n} omitted)"),
    (CHANGE_MISSING, "changes.missing", "部分文件无行数统计", "Missing line counts"),
    (CHANGE_MORE, "changes.more", "其余 {n} 个文件", "{n} more files"),
    (CHANGE_PRESENT, "changes.present", "已交付", "Delivered"),
    (CHANGE_BINARY, "changes.binary", "二进制", "Binary"),
    (CHANGE_OVERSIZED, "changes.oversized", "文件过大", "Oversized"),
    (CHANGE_LOADING, "changes.loading", "正在读取…", "Loading…"),
    (CHANGE_NO_DIFF, "changes.no_diff", "无可用预览", "No preview available"),
    (CHANGE_HISTORY, "changes.history", "本轮变更", "Turn changes"),
    (CHANGE_RELEASED, "changes.released", "快照已释放或未保留", "Snapshot released or unavailable"),
    (CHANGE_RESTRICTED, "changes.restricted", "路径、权限或内容受限", "Path, permissions or content restricted"),
    (CHANGE_INCOMPLETE, "changes.incomplete", "记录不完整，无法预览", "Incomplete comparison"),
    (CHANGE_NO_GIT, "changes.no_git", "无 Git 仓库", "Outside a Git repository"),
    (CHANGE_NO_TEXT, "changes.no_text", "没有可预览的文本差异", "No text changes to preview"),
    (CHANGE_CURRENT, "changes.current", "用 /diff 查看当前 Git 差异。", "Use /diff for current Git changes."),
    (CHANGE_INTERVAL, "changes.interval", "回合首尾的 Git 快照，可能包含同期外部修改。附加目录、忽略文件、Shell 和子代理的改动可能不全。", "Git snapshots for this turn may include concurrent edits and miss changes in extra directories, ignored files or work by shells and subagents."),
    (CHANGE_CAPTURE, "changes.capture", "仅比较文件工具首次操作前与收尾时的内容。附加目录、Shell 和子代理的改动可能不全。", "First file-tool capture to turn end. Extra directories, shell and subagent edits may be missing."),
    (FS_WORKSPACE_CHANGES, "fs.workspace_changes", "工作区变更", "Workspace changes"),
    (FS_WORKSPACE_CHANGES_TURN, "fs.workspace_changes_turn", "工作区变更 · 第 {n} 回合", "Workspace changes · Turn {n}"),
    (FS_MODEL_STATE, "fs.model_state", "模型状态", "Model state"),
    (FS_TURN_STATE, "fs.turn_state", "回合状态", "Turn state"),
    // R-fix (#4a-3)：Shell 行首已有专用 `$` 图标，标题
    // 不再重复 `$ ` 前缀（「$ $ sleep 8」双前缀回归）。
    (FS_SHELL_QUEUED, "fs.shell_queued", "已排队 · {cmd}", "Queued · {cmd}"),
    (FS_SHELL_RUNNING, "fs.shell_running", "运行中 · {cmd}", "Running · {cmd}"),
    (FS_SHELL_STARTED, "fs.shell_started", "已启动", "launched"),
    (FS_PRUNE_TITLE, "fs.prune_title", "已修剪", "Pruned"),
    (FS_SHADOWED_BADGE, "fs.shadowed_badge", "已压缩 · 原文保留", "Compacted · original preserved"),
    (FS_READER_HINT_COMPACT, "fs.reader_hint_compact", "Esc 返回  ↑↓ 区块  PgUp/Dn  y/Y  / 搜索", "Esc back  ↑↓ block  PgUp/Dn  y/Y  /"),
    (FS_READER_HINT, "fs.reader_hint", "Esc 返回 · ↑↓ 区块 · PageUp/PageDown 阅读 · y 复制区块 · Y 复制文档 · / 搜索", "Esc back · ↑↓ block · PageUp/PageDown read · y copy block · Y copy document · / search"),
    (FS_READER_SEARCH_INPUT, "fs.reader_search_input", "搜索: {q} · Enter 确定 · Esc 取消", "Search: {q} · Enter accept · Esc cancel"),
    (FS_READER_SEARCH_ACCEPTED_ONE, "fs.reader_search_accepted_one", "搜索: {q}（{n} 命中） · n/N 命中 · Esc 清除", "Search: {q} ({n} hit) · n/N next · Esc clear"),
    (FS_READER_SEARCH_ACCEPTED_OTHER, "fs.reader_search_accepted_other", "搜索: {q}（{n} 命中） · n/N 命中 · Esc 清除", "Search: {q} ({n} hits) · n/N next · Esc clear"),
    (FS_READER_CURRENT, "fs.reader_current", "{i}/{n} · {context} · 搜索: {q} · n/N 切换 · Esc 清除", "{i}/{n} · {context} · Search: {q} · n/N next · Esc clear"),
    (FS_READER_BLOCK_STATUS, "fs.reader_block_status", "区块 {i}/{n}", "block {i}/{n}"),
    // an accepted search makes Esc clear the matcher, not close
    // the Viewer. Same row shape as the ordinary hint (only the Esc verb
    // changes) so accepting does not move the document rows.
    // selection mode; `y` is the visible intersection of the
    // selected lines, never off-screen body.
    (FS_SURFACE_REPLACED, "fs.surface_replaced", "── surface replaced · 对话已被压缩，以下为最新版本 ──", "── surface replaced · conversation compacted, latest version below ──"),
    // Stage 4 the failure card has ONE outcome glyph. The head is the
    // specific cause (row title in Fullscreen, first word in Minimal) and the
    // detail carries only the provider message / recovery hint, so a failed
    // turn can never present two `✗` headers. The glyph itself is composed
    // from the official TurnOutcome (never localized text).
    (FS_IMAGE_MISSING_DETAIL, "fs.image_missing_detail", "错误详情", "Error details"),
    (FS_IMAGE_MISSING_HEAD, "fs.image_missing_head", "历史图片附件缺失", "Historical image attachment missing"),
    (FS_IMAGE_MISSING_CAUSE, "fs.image_missing_cause", "当前会话引用了不可用的图片附件，继续发送（含纯文本）仍会失败", "This session references an unavailable image attachment. Sending plain text will keep failing."),
    (FS_IMAGE_MISSING_MINIMAL_ACTION, "fs.image_missing_minimal_action", "在空输入框单独输入 /new 新建，或按 Ctrl+R 切换并保留草稿", "Type /new alone in an empty input box or press Ctrl+R to switch and keep your draft"),
    (FS_IMAGE_MISSING_MINIMAL_SHORT, "fs.image_missing_minimal_short", "本会话续发纯文本仍会失败", "Plain text will still fail here"),
    (FS_IMAGE_MISSING_ACTION, "fs.image_missing_action", "回到输入框（时间线按 Tab），空框单独输入 /new 新建，或按 Ctrl+R 切换并保留草稿", "In the input box (Tab from timeline), use /new alone if empty or Ctrl+R to switch and keep the draft"),
    (FS_IMAGE_MISSING_SHORT, "fs.image_missing_short", "续发仍会失败，时间线按 Tab 回输入框", "Still fails. Timeline: Tab to input"),
    (FS_IMAGE_MISSING_NEW, "fs.image_missing_new", "空框单独 /new 新建", "Empty: /new alone"),
    (FS_IMAGE_MISSING_HINT, "fs.image_missing_hint", "Ctrl+E 详情", "Ctrl+E details"),
    (FS_IMAGE_MISSING_RAW, "fs.image_missing_raw", "原文：{msg}", "Raw: {msg}"),
    (FS_IMAGE_MISSING_WHY, "fs.image_missing_why", "无法修复或跳过缺图，纯文本仍会失败。", "Cannot skip or fix it. Text fails too."),
    (FS_IMAGE_MISSING_STEPS, "fs.image_missing_steps", "· 在空输入框单独输入 /new 新建会话\n· 在输入框按 Ctrl+R 切换并保留草稿", "· New: type /new alone in empty input\n· Switch: Ctrl+R in input keeps draft"),
    (FS_IMAGE_MISSING_BACK, "fs.image_missing_back", "Esc 回输入框", "Esc to input"),
    (FS_IMAGE_MISSING_TIMELINE, "fs.image_missing_timeline", "Esc 回时间线，再按 Tab 到输入框", "Esc then Tab to input"),
    (FS_IMAGE_MISSING_QUESTION, "fs.image_missing_question", "Esc 回提问", "Esc to question"),
    (FS_IMAGE_MISSING_APPROVAL, "fs.image_missing_approval", "Esc 回审批", "Esc to approval"),
    (FS_IMAGE_MISSING_SEARCH, "fs.image_missing_search", "Esc 退出查找", "Esc to exit search"),
    (FS_IMAGE_MISSING_OPTIONS, "fs.image_missing_options", "可行操作", "Available actions"),
    (FS_IMAGE_MISSING_PARKED, "fs.image_missing_parked", "PgUp/PgDn 翻页 · Tab 返回卡片", "PgUp/PgDn scroll · Tab back to card"),
    (FS_IMAGE_MISSING_NAV, "fs.image_missing_nav", "PgUp/PgDn 翻页 · Esc 返回", "PgUp/PgDn to scroll · Esc to return"),
    (FS_TURN_ERROR_MODEL_HEAD, "fs.turn_error_model_head", "模型错误", "Model error"),
    (FS_TURN_ERROR_MODEL_DETAIL, "fs.turn_error_model_detail", "{msg}（可直接再次输入继续）", "{msg} (you can type again to continue)"),
    (FS_TURN_ERROR_ABORTED_HEAD, "fs.turn_error_aborted_head", "已取消", "Cancelled"),
    (FS_TURN_ERROR_MAX_TOKENS_HEAD, "fs.turn_error_max_tokens_head", "达到 token 上限（max-tokens）", "Token limit reached (max-tokens)"),
    (FS_TURN_ERROR_INTERRUPTED_HEAD, "fs.turn_error_interrupted_head", "已中断", "Interrupted"),
    (FS_TURN_ERROR_BLOCKED_HEAD, "fs.turn_error_blocked_head", "回合被阻断", "Turn blocked"),
    (FS_TURN_ERROR_RECOVER, "fs.turn_error_recover", "可再次输入继续", "you can type again to continue"),
    (FS_ERROR_DETAIL_HINT, "fs.error_detail_hint", "Ctrl+E 查看详情", "Ctrl+E details"),
    (PARKED_APPROVAL_PILL, "parked.approval_pill", "[? 已暂放 {n} 条审批 · Tab 恢复整组]", "[? {n} parked · Tab restore approvals]"),
    (PARKED_APPROVAL_PILL_SHORT, "parked.approval_pill_short", "[? {n} 条待审批 · Tab 恢复]", "[? {n} approvals · Tab restore]"),
    // Unknown/merge-extensible kinds classify as Neutral, so the body glyph is
    // the neutral pause (never the failure ⚠) — the same fact that drives the
    // Fullscreen title glyph/tone and Minimal's tone.
    (FS_TURN_ERROR_OTHER_HEAD, "fs.turn_error_other_head", "回合结束 · {kind}", "Turn ended · {kind}"),
    // host-facts：IMAGE_OFFLOAD_REQUIRED 终态（turn 级 reason.error，带
    // offloadImages 计数）——自动卸载已尽力仍超限的人话文案；provider 原文
    // 作 detail 保留。
    (FS_TURN_ERROR_IMAGE_OFFLOAD_HEAD, "fs.turn_error_image_offload_head", "图片超出请求预算 · 自动卸载后仍不足（还需 {n} 张）", "Request images over budget · auto-offload was not enough ({n} more needed)"),
    (FS_TURN_ERROR_IMAGE_OFFLOAD_DETAIL, "fs.turn_error_image_offload_detail", "请减小或移除图片后重试 · {msg}", "shrink or remove images and retry · {msg}"),
    // host-facts：image/offload 事件的 dim 标记行（只读预算事实；targets
    // 序号原样可示）。
    (FS_IMAGE_OFFLOADED, "fs.image_offloaded", "[图] 图片已卸载（预算）", "[img] Image offloaded (budget)"),
    (FS_IMAGE_OFFLOAD_TARGET, "fs.image_offload_target", "消息 seq {seq} · 图 {list}", "message seq {seq} · image {list}"),
    (USAGE_CACHE_READ, "usage.cache_read", "缓存读", "cache read"),
    (USAGE_CACHE_WRITE, "usage.cache_write", "缓存写", "cache write"),
    (USAGE_REASONING, "usage.reasoning", "推理", "reasoning"),
    (USAGE_INTERRUPTED, "usage.interrupted", "已中断", "interrupted"),
    (HIDDEN_EVENTS, "hidden.events", "隐藏事件", "Hidden events"),
    (HIDDEN_EVENTS_FOLDED, "hidden.events_folded", "另有 {n} 条更早的隐藏事件已折叠", "{n} earlier hidden events folded"),

    // 复制 / 剪贴板
    (COPY_TO_FILE, "copy.to_file", "剪贴板不可用，内容已写入 {path}", "Clipboard unavailable; content written to {path}"),
    (COPY_SENT, "copy.sent", "已发送至终端", "Sent to terminal"),
    (COPY_COPIED, "copy.copied", "已复制", "Copied"),
    (COPY_COPIED_WITH, "copy.copied_with", "已复制 · {scope}", "Copied · {scope}"),
    (COPY_SCOPE_TURN, "copy.scope_turn", "回合 {n} 全文", "turn {n} in full"),
    (COPY_SCOPE_BLOCK, "copy.scope_block", "选中块元数据", "selected block metadata"),
    (COPY_SCOPE_READER_BLOCK, "copy.scope_reader_block", "阅读器区块", "reader block"),
    (COPY_SCOPE_READER_FULL, "copy.scope_reader_full", "阅读器文档（含详情/日志）", "reader document (incl. details/logs)"),
    (COPY_FAILED, "copy.failed", "复制失败：{reason}", "Copy failed: {reason}"),
    (COPY_NO_ASSISTANT, "copy.no_assistant", "没有可复制的 Assistant 回复", "No Assistant reply to copy"),
    (COPY_NO_TURN, "copy.no_turn", "没有第 {n} 回合可复制", "No turn {n} to copy"),
    // 带参命令的链式等待可见化 —— Enter 被链消费
    // （菜单保持等参数）时给中性提示，禁止静默吞键（fork 已 submitBare 豁免，
    // 本提示覆盖仍走链的带参命令：/copy、/model 等）。
    (MENU_CHAIN_WAIT, "menu.chain_wait", "输入 {hint} 后 Enter 执行 · Esc 关闭", "Type {hint}, then Enter to run · Esc closes"),
    // host 未声明 inputHint 时的 fallback，此前硬编码中文
    // 「参数」在 EN locale 混排（与 同类）。
    (MENU_CHAIN_WAIT_FALLBACK, "menu.chain_wait.fallback", "参数", "arguments"),
    // 输入所有权握手 —— 会话切换冻结期间提交类
    // Enter 保留草稿不发送，本提示可见反馈（每次被拦的 Enter 重新武装）。
    (INPUT_LOCKED, "input.locked", "正在切换会话 — 草稿已保留，切换完成后按 Enter 发送", "Session switch in progress — draft kept; press Enter to send once it settles"),
    (COPY_NONE, "copy.none", "没有可复制的内容", "Nothing to copy"),
    (CLIP_UNSUPPORTED, "clip.unsupported", "当前平台暂不支持 Ctrl+V 剪贴板读取（macOS 可用；其他平台请用终端原生命中粘贴）", "Ctrl+V clipboard reading is not supported on this platform (macOS works; elsewhere use the terminal's native paste)"),
    (CLIP_PBPASTE_UNAVAILABLE, "clip.pbpaste_unavailable", "pbpaste 不可用：{error}", "pbpaste unavailable: {error}"),
    (CLIP_PBPASTE_EXIT, "clip.pbpaste_exit", "pbpaste 退出码 {code}", "pbpaste exited with {code}"),
    (CLIP_OSASCRIPT_UNAVAILABLE, "clip.osascript_unavailable", "osascript 不可用：{error}", "osascript unavailable: {error}"),
    (CLIP_OSASCRIPT_EXIT, "clip.osascript_exit", "osascript 退出码 {code}", "osascript exited with {code}"),
    (CLIP_IMAGE_READ_FAILED, "clip.image_read_failed", "剪贴板图片读取失败（临时文件为空或不可读）", "Clipboard image read failed (temp file empty or unreadable)"),
    (CLIP_UNKNOWN_CLASS, "clip.unknown_class", "osascript 返回未知类别 {class}", "osascript returned unknown class {class}"),

    // 粘贴 / 图片 chips
    (PASTE_EXPANDED, "paste.expanded", "已展开同内容粘贴块", "Expanded identical paste block"),
    (PASTE_QUEUE_TEXT_ONLY, "paste.queue_text_only", "队列编辑仅支持文本，图片未粘贴；请在普通输入框发送图片", "Queue editing supports text only; image was not pasted. Send images from the regular composer"),
    (PASTE_EMPTY, "paste.empty", "剪贴板为空或没有可粘贴的内容", "Clipboard is empty or has nothing pasteable"),
    (PASTE_READ_FAILED, "paste.read_failed", "剪贴板读取失败：{reason}", "Clipboard read failed: {reason}"),
    (PASTE_IMAGE_UNSUPPORTED, "paste.image_unsupported", "图片格式 {t} 不受当前附件支持（支持 PNG/JPEG/WebP/GIF）", "Image type {t} is not supported by attachments (PNG/JPEG/WebP/GIF)"),
    (PASTE_MAX_IMAGES_ONE, "paste.max_images_one", "最多 {n} 张图片", "At most 1 image"),
    (PASTE_MAX_IMAGES_OTHER, "paste.max_images_other", "最多 {n} 张图片", "At most {n} images"),
    (PASTE_TOO_LARGE, "paste.too_large", "图片超过 {limit} 上限（DSH 部署限额）", "Image exceeds the {limit} limit (DSH deployment cap)"),
    // Orca / Finder 图片路径粘贴：DSH 不能附加时保留用户原文路径，一次粘贴
    // 最多一条简短原因（详见 topics/composer-input-and-completion.md）。
    (PASTE_PATH_UNSUPPORTED, "paste.path_unsupported", "当前附件不支持该图片格式；路径已保留为文本", "This image format is not supported by attachments; the path was kept as text"),
    (PASTE_PATH_TOO_LARGE, "paste.path_too_large", "图片超过部署上限；路径已保留为文本", "Image exceeds the deployment cap; the path was kept as text"),
    (PASTE_PATH_CAP, "paste.path_cap", "图片数量已达上限；路径已保留为文本", "Image count limit reached; the path was kept as text"),
    (PASTE_PATH_NOT_ATTACHED, "paste.path_not_attached", "{n} 个图片路径未附加（格式、大小或数量限制）；路径已保留为文本", "{n} image paths were not attached (format, size, or count limit); the paths were kept as text"),
    (PASTE_IMAGE_SUBMIT_FAILED, "paste.image_submit_failed", "图片提交失败", "Image submission failed"),
    (PASTE_IMAGE_CHIPS_KEPT, "paste.image_chips_kept", "图片未发送；输入框已有新内容，未回填图片草稿", "Images were not sent; newer input was kept, so the image draft was not restored"),
    (PASTE_IMAGE_DRAFT_KEPT, "paste.image_draft_kept", "未发送的图片草稿未回填（输入框已有新内容）", "The unsent image draft was not restored because the composer has newer input"),
    (PASTE_IMAGE_DRAFT_NOT_READY, "paste.image_draft_not_ready", "图片草稿尚未恢复；请清空输入框后重试", "The image draft is not ready; clear the composer and try again"),
    (PASTE_STASH_KEPT, "paste.stash_kept", "已有暂存，两份草稿均保留 · Ctrl+S 交换", "Both drafts kept · Ctrl+S swaps them"),
    (PASTE_DRAFT_CHANGED, "paste.draft_changed", "草稿已变化，请重新粘贴", "Draft changed. Paste again."),
    (PASTE_CHIP_REMOVED, "paste.chip_removed", "图片 chip 已被补全编辑移除，本条消息将不带该图片", "An image chip was removed by the completion edit; this message will not carry it"),
    (PASTE_IMAGE_GATE, "paste.image_gate", "当前模型不支持图片提交（或能力未确认），草稿保留未发送", "The current model does not support image submission (or its capability is unconfirmed); draft kept, not sent"),
    (SHELL_SUBMIT_REJECTED, "shell.submit_rejected", "Shell 提交被拒绝", "Shell submission rejected"),
    // R-fix (#4a-6)：宿主 abort 时 ToolExecutionResult 的
    // 已知英文错误消息（runtime 常量，不落 Session Log）在展示层补译；
    // 未知消息保持原样透传（宁缺毋错，不冒充翻译）。
    (SHELL_ABORTED_LABEL, "shell.aborted_label", "工具调用已中止", "tool call aborted"),

    // Composer / 小屏 / 品牌屏
    (COMPOSER_STASH_PLACEHOLDER, "composer.stash_placeholder", "当前有暂存草稿 · 按 Ctrl+S 找回", "Stashed draft available · Ctrl+S to restore"),
    (COMPOSER_BUSY_PLACEHOLDER, "composer.busy_placeholder", "输入消息（Enter 排队发送 · Ctrl+Enter 插话发送）", "Type a message (Enter queues · Ctrl+Enter steers)"),
    (COMPOSER_BUSY_PLACEHOLDER_SHORT, "composer.busy_placeholder_short", "Enter 排队发送 · Ctrl+Enter 插话发送", "Enter queues · Ctrl+Enter steers"),
    (COMPOSER_PLACEHOLDER, "composer.placeholder", "输入消息…", "Type a message…"),
    (COMPOSER_RELEASED, "composer.released", "只读 · Ctrl+L 复制余稿 · Ctrl+R 选择会话 · Ctrl+N 新建", "Read-only · Ctrl+L copy drafts · Ctrl+R sessions · Ctrl+N new"),
    (MODAL_RESIZE_HINT, "modal.resize-hint", "请放大窗口（至少 24×7）· 模态操作已暂停", "Resize to at least 24×7 · modal actions paused"),
    (SMALL_TITLE, "small.title", "终端窗口过小", "Terminal window too small"),
    (SMALL_HINT, "small.hint", "放大后自动恢复 · Ctrl+Q 两次退出", "Resumes when enlarged · Ctrl+Q twice to quit"),
    (HEADER_LINEAGE, "header.lineage", " · 分支自 {title}", " · branched from {title}"),
    (FS_BRANCH_NOTICE_TITLED, "fs.branch_notice_titled", "⎇ 分支自 {title} · {id} · /resume 查看会话", "⎇ branched from {title} · {id} · /resume for sessions"),
    (FS_BRANCH_NOTICE_ID, "fs.branch_notice_id", "⎇ 分支自 {id} · /resume 查看会话", "⎇ branched from {id} · /resume for sessions"),
    (QUICKREF_SCOPE, "quickref.scope", "选择模态内不能打开速查。关闭浮层后，按两次 Ctrl+Q 或用 /quit 退出。", "Help is unavailable in a picker. Close overlays, then press Ctrl+Q twice or use /quit to exit."),
    (QUICKREF_TITLE, "quickref.title", "快捷键速查", "Shortcut reference"),
    (BANNER_TAGLINE, "banner.tagline", "v{v} · DeepSeek Harness", "v{v} · DeepSeek Harness"),

    // 速查表（纯键位名不译、缺键透传；组名/动作/含描述文字的键位标签查表）
    (SC_GROUP_INPUT, "sc.group_input", "输入", "Input"),
    (SC_GROUP_FOCUS, "sc.group_focus", "焦点与导航", "Focus & navigation"),
    (SC_GROUP_TIMELINE, "sc.group_timeline", "Timeline/分支", "Timeline/branch"),
    (SC_GROUP_WORK, "sc.group_work", "工作面", "Work surfaces"),
    (SC_GROUP_CARDS, "sc.group_cards", "阻塞卡", "Cards"),
    (SC_GROUP_COMPLETION, "sc.group_completion", "命令补全", "Command completion"),
    (SC_GROUP_SHELL, "sc.group_shell", "Shell 输入", "Shell input"),
    (SC_GROUP_MOUSE, "sc.group_mouse", "鼠标", "Mouse"),
    // 含描述性文字的键位标签此前硬编码在
    // registry 键位列、从不查表 —— EN 速查表混排中文（09-09 已报漏
    // 修）。键位名不译边界不变：纯键名（"Enter"/"Ctrl+Q ×2"）不在本表、
    // `tr` 原样透传；本组只收编「键位 + 情境」型标签，zh 文案与原字面一致。
    (SC_KEYS_ESC2_IDLE, "sc.keys.esc2_idle", "空闲 Esc ×2", "Esc ×2 (idle)"),
    (SC_KEYS_PRINTABLE, "sc.keys.printable", "可打印字符", "Any printable key"),
    (SC_KEYS_COPY_RANGE, "sc.keys.copy_range", "y / Y（查看器）", "y / Y (viewer)"),
    (SC_KEYS_MOUSE_CLICK, "sc.keys.mouse_click", "单击 · 滚轮", "Click · scroll wheel"),
    (SC_KEYS_MOUSE_DOUBLE_CLICK, "sc.keys.mouse_double_click", "双击", "Double-click"),
    (SC_KEYS_MOUSE_TICK, "sc.keys.mouse_tick", "rail 刻度", "Rail tick"),
    (SC_INPUT_MULTILINE, "sc.input_multiline", "切换 multiline（发送/换行方向反转）", "Toggle multiline (reverse send/newline)"),
    (SC_INPUT_CONTINUATION, "sc.input_continuation", "发送方向裸 Enter 前的反斜杠续行", "Backslash continuation before a sending bare Enter"),
    (SC_CONTEXT_UNAVAILABLE, "sc.context_unavailable", "当前上下文不可用", "Unavailable in this context"),
    (SC_INPUT_SEND, "sc.input_send", "发送", "Send"),
    (SC_INPUT_NEWLINE, "sc.input_newline", "换行（Ctrl+M 多行模式）", "New line (Ctrl+M multiline mode)"),
    (SC_INPUT_CTRL_C, "sc.input_ctrl_c", "暂存当前草稿", "Stash the current draft"),
    (SC_INPUT_QUIT, "sc.input_quit", "退出（1 秒内双按）", "Quit (double-press within 1s)"),
    // Composer 下 Ctrl+R 打开现成的 /resume
    // 会话选择器（同一命令、守卫与草稿保留语义）。
    (SC_INPUT_RESUME, "sc.input_resume", "打开 /resume 会话列表（草稿保留）", "Open the /resume session list (draft kept)"),
    (SC_INPUT_ESC2, "sc.input_esc2", "关闭当前层或打断主会话", "Close the current layer or interrupt the main session"),
    (SC_INPUT_HISTORY, "sc.input_history", "历史回填", "History recall"),
    // settings 浮层的打开键（同一个键开关）。
    (SC_INPUT_SETTINGS, "sc.input_settings", "设置浮层（Esc 返回/关闭）", "Settings overlay (Esc back/close)"),
    (SC_FOCUS_TAB, "sc.focus_tab", "输入 ↔ 时间线", "Input ↔ timeline"),
    (SC_FOCUS_SELECT, "sc.focus_select", "选择 / 翻页", "Select / page"),
    (SC_FOCUS_FOLD, "sc.focus_fold", "折叠 · 展开", "Fold · unfold"),
    (SC_FOCUS_VIEW, "sc.focus_view", "查看内容（阅读器）", "View content (reader)"),
    (SC_FOCUS_ORCA_FILE, "sc.focus_orca_file", "在 Orca 聚焦 Diff（非 Git 工作区打开原文件） / 聚焦原文件", "Focus diff in Orca (file outside Git) / focus original file"),
    (SC_FOCUS_READER_BLOCK, "sc.focus_reader_block", "上一 / 下一内容区块（阅读器内）", "Previous / next content block (in reader)"),
    (SC_FOCUS_READER_SCROLL, "sc.focus_reader_scroll", "阅读器内独立滚动（不改区块选择）", "Independent scroll in the reader (does not move block selection)"),
    (SC_FOCUS_READER_COPY, "sc.focus_reader_copy", "复制当前区块 / 当前打开文档（正文+详情+保留日志，阅读器内）", "Copy the selected block / opened document (body + details + retained logs; in reader)"),
    (SC_FOCUS_SELECTION, "sc.focus_selection", "行范围选择 / 取消（查看器内）", "Line-range select / clear (in viewer)"),
    (SC_FOCUS_SEARCH, "sc.focus_search", "本地搜索（查看器内）", "Local search (in viewer)"),
    (SC_FOCUS_MATCH, "sc.focus_match", "下一个 / 上一个匹配（已接受搜索时）", "Next / previous match (after accepting a search)"),
    (SC_FOCUS_CENTER, "sc.focus_center", "居中当前行（查看器内；跟随中不可用）", "Center current line (in viewer; unavailable while following)"),
    (SC_FOCUS_RAW, "sc.focus_raw", "原文 / 渲染切换（查看器内）", "Raw / rendered toggle (in viewer)"),
    (SC_FOCUS_WRAP, "sc.focus_wrap", "换行 / 不换行（查看器内）", "Wrap / no-wrap (in viewer)"),
    (SC_FOCUS_FOLLOW, "sc.focus_follow", "跟随 / 暂停实时输出（查看器内，源仍在运行）", "Follow / pause live output (in viewer while the source runs)"),
    (SC_FOCUS_BOTTOM, "sc.focus_bottom", "底部", "Bottom"),
    (SC_FOCUS_THINKING_ALL, "sc.focus_thinking_all", "折叠/展开全部思考", "Fold/unfold all thinking"),
    (SC_TL_TAB, "sc.tl_tab", "回输入框（Space 仅翻焦点不输入）", "Back to input (Space only flips focus, no typing)"),
    (SC_TL_PRINTABLE, "sc.tl_printable", "Timeline 焦点下回流输入框（首字符入草稿）", "With Timeline focus, typing returns to the input (first char enters the draft)"),
    (SC_TL_SHIFT_HL, "sc.tl_shift_hl", "上一 / 下一回合（轮跳）", "Previous / next turn (turn hop)"),
    (SC_TL_JUMP, "sc.tl_jump", "打开回合跳转列表（↑↓ 预览）", "Open the turn list (↑↓ preview)"),
    (SC_TL_TIMELINE, "sc.tl_timeline", "显示／隐藏回合导航刻度", "Show/hide turn navigation ticks"),
    (SC_TL_THINKING, "sc.tl_thinking", "切换用户全局思考默认态（on 展开，off 收起）", "User-level thinking default (on expand / off collapse; title always visible)"),
    (SC_TL_FORK, "sc.tl_fork", "有正式回答且非中断恢复时分支，否则打字回流", "Fork a finished reply unless crash-recovered, otherwise type f"),
    (SC_TL_COPY, "sc.tl_copy", "复制选中 / 查看内容", "Copy selection / view content"),
    (SC_TL_COPY_META, "sc.tl_copy_meta", "复制选中块元数据（标题+时间戳+内容）", "Copy selected block metadata (title+timestamp+content)"),
    (SC_TL_COPY_RANGE, "sc.tl_copy_range", "阅读器内：y 复制当前区块 · Y 复制当前打开文档（正文+详情+保留日志，空行分隔）", "In the reader: y copies the selected block · Y the opened document (body + details + retained logs, blank-line separated)"),
    (SC_TL_ESC, "sc.tl_esc", "运行中打断回合，保留草稿", "Interrupt the active turn and keep the draft"),
    (SC_TL_ESC2, "sc.tl_esc2", "选择回退位置", "Choose where to rewind"),
    (SC_WORK_TEAM, "sc.work_team", "打开或收起 Team 工作台", "Open or close the Team workbench"),
    (SC_WORK_TODO, "sc.work_todo", "Todo 面板", "Todo panel"),
    (SC_WORK_TASKS, "sc.work_tasks", "Team 工作台", "Team board"),
    (SC_WORK_QUEUE, "sc.work_queue", "打开队列，Tab 聚焦，r 继续，Ctrl+X 两次清空", "Open queue · Tab focus · r resume · Ctrl+X twice to clear"),
    // Stage 4: `/todo` as the shared ModalSheet. The footer keeps at most four
    // core operations + `? 更多`; the rest of the real features live in the
    // expanded help (`SHEET_TODO_*`).
    (TODO_SHEET_TITLE, "todo.sheet_title", " 待办清单 ", " Todo list "),
    (TODO_SHEET_FOOTER, "todo.sheet_footer", "↑↓ 选择 · Enter 全文 · Esc 收起", "↑↓ select · Enter full text · Esc collapse"),
    (TODO_SHEET_FOOTER_CLEAR, "todo.sheet_footer_clear", "↑↓ 选择 · Enter 全文 · Esc 清除", "↑↓ select · Enter full text · Esc clear"),
    (TODO_SHEET_FOOTER_SHORT, "todo.sheet_footer_short", "Enter · Esc 收起", "Enter · Esc collapse"),
    (TODO_SHEET_FOOTER_SHORT_CLEAR, "todo.sheet_footer_short_clear", "Enter · Esc 清除", "Enter · Esc clear"),
    (TODO_SHEET_CLOSE_KEY, "todo.sheet_close_key", "收起清单", "collapse the list"),
    (TODO_SHEET_CLEAR_KEY, "todo.sheet_clear_key", "清除匹配", "clear the match"),
    (SHEET_TODO_FILTER, "sheet.todo_filter", "/ 搜索 · f 筛选", "/ search · f filter"),
    (SHEET_TODO_HIDE_DONE, "sheet.todo_hide_done", "h 显示/隐藏已完成", "h show/hide completed"),
    (SHEET_TODO_GOTO, "sheet.todo_goto", "gg/G 首尾 · ↑↓ 选择", "gg/G first/last · ↑↓ select"),
    (SHEET_TODO_COPY, "sheet.todo_copy", "y 复制当前项", "y copy the selected item"),
    (SC_WORK_STASH, "sc.work_stash", "取回暂存或与当前草稿交换", "Restore or swap the stashed draft"),
    (SC_CARDS_WALK, "sc.cards_walk", "循环选择，暂放后返回卡片", "Cycle options or return to card"),
    (SC_CARDS_SCROLL, "sc.cards_scroll", "数字直选 · ↑↓ 卡内滚动 · Tab 选项", "Digits select · ↑↓ scroll card · Tab options"),
    (SC_CARDS_DIRECT, "sc.cards_direct", "按数字选择，↑↓ 移动或切换审批", "Select by number, move or switch approvals"),
    (SC_CARDS_APPROVAL, "sc.cards_approval", "审批时允许一次或拒绝当前项", "Allow once or deny focused approval"),
    (SC_CARDS_BATCH, "sc.cards_batch", "切换同类提问请求", "Switch between requests"),
    (SC_CARDS_PREVIEW, "sc.cards_preview", "末题预览，再按提交整组", "Review after last item, then submit"),
    (SC_CARDS_SWITCH, "sc.cards_switch", "切换问题，自填时移动光标", "Switch questions or move text cursor"),
    (SC_CARDS_ESC, "sc.cards_esc", "暂放卡片，保留回答", "Park the card and keep answers"),
    (SC_CARDS_CTRL_C, "sc.cards_ctrl_c", "暂放保留回答，审批有草稿时先暂存草稿", "Park with answers, or stash a chat draft"),
    (SC_COMP_OPEN, "sc.comp_open", "打开补全菜单", "Open completion menu"),
    (SC_COMP_ACCEPT, "sc.comp_accept", "接受 · 提交（带参命令尾空格）", "Accept · submit (trailing space for commands with args)"),
    (SC_COMP_CLOSE, "sc.comp_close", "关闭菜单", "Close menu"),
    (SC_SHELL_MODE, "sc.shell_mode", "输入 ! 后按 Enter 打开终端，可附指令", "Type ! then Enter to open the terminal, with an optional command"),
    (SC_SHELL_TAB, "sc.shell_tab", "补全命令名 / 路径", "Complete command name / path"),
    (SC_SHELL_ESC, "sc.shell_esc", "关菜单 · 再按退出模式", "Close menu · press again to exit the mode"),
    (SC_MOUSE_CLICK, "sc.mouse_click", "选择 · 滚动", "Select · scroll"),
    (SC_MOUSE_DOUBLE_CLICK, "sc.mouse_double_click", "选词", "Select word"),
    (SC_MOUSE_TICK, "sc.mouse_tick", "点击刻度跳转回合 · 悬停预览", "Click a tick to jump · hover to preview"),

    // 浮层 picker（jump / rewind / fork / resume）
    (JUMP_PANEL_TITLE, "jump.panel_title", "跳转回合", "Jump to turn"),
    (JUMP_TITLE, "jump.title", "跳转到回合：", "Jump to turn:"),
    (JUMP_EMPTY, "jump.empty", "  （还没有可跳转的回合）", "  (no jumps yet — no completed turns)"),
    (JUMP_ROW, "jump.row", "{marker}回合 {turn}  {label}", "{marker}turn {turn}  {label}"),
    (JUMP_FOOTER, "jump.footer", "↑↓/jk 预览 · Enter 跳转 · Esc 取消", "↑↓/jk preview · Enter jump · Esc cancel"),
    (REWIND_PANEL_TITLE, "rewind.panel_title", "回退对话", "Rewind conversation"),
    (REWIND_TITLE, "rewind.title", "选择 rewind 回退点：", "Select a rewind point:"),
    // 选择相 turn 行入键表（原「Turn {n}」单语硬编码）。
    (REWIND_TURN_ROW, "rewind.turn_row", "{marker}回合 {turn}  {label}", "{marker}Turn {turn}  {label}"),
    (REWIND_FOOTER, "rewind.footer", "↑/↓ 选择 · Enter 确认回退 · Esc 取消", "↑/↓ select · Enter confirm rewind · Esc cancel"),
    // rewind 确认步 —— Grok RewindPhase:Confirm 形态
    // （views/rewind.rs:449-512 `Rewind conversation to "…"?` + y/n radio 行；
    // 「不再询问」a 项需持久化设置面，dsh 无该 seam，两项收窄记录在案）。
    (REWIND_CONFIRM_TITLE, "rewind.confirm_title", "回退对话到「{label}」？", "Rewind conversation to \u{201c}{label}\u{201d}?"),
    (REWIND_CONFIRM_YES, "rewind.confirm_yes", "y 确认回退", "y Yes, rewind"),
    (REWIND_CONFIRM_NO, "rewind.confirm_no", "n 取消", "n No"),
    (REWIND_CONFIRM_FOOTER, "rewind.confirm_footer", "↑/↓ 选择 · Enter 确认 · y/n 快捷 · Esc 取消", "↑/↓ select · Enter confirm · y/n shortcut · Esc cancel"),
    (FORK_TITLE, "fork.title", "选择分支起点：", "Select a fork point:"),
    (FORK_WHOLE, "fork.whole", "  {marker} 整个会话 — 复制全部进度到子会话", "  {marker} Whole session — copy all progress into a child session"),
    (FORK_HERE, "fork.here", "   (分支到此处)", "   (fork here)"),
    (FORK_FOOTER, "fork.footer", "↑/↓ 选择 · Enter 确认分支 · Esc 取消 · 进行中的回合不参与", "↑/↓ select · Enter confirm fork · Esc cancel · in-flight turns excluded"),
    // `/resume` 会话切换面板（用户批准的重设计）
    // 顶部标题只说「切换会话」（版本行与重复的 prompt 标题已删）；三组滤镜
    // （位置/归档/条件）可组合；搜索独立一行；所有键位指导集中在底栏。
    (RESUME_REOPEN, "resume.reopen", "加载失败，重新打开 /resume 可重试", "Could not load sessions. Reopen /resume to retry."),
    (RESUME_LOADING, "resume.loading", "正在加载会话…", "Loading sessions…"),
    (RESUME_TITLE, "resume.title", "恢复会话", "Resume session"),
    (RESUME_FILTER_LOCATION, "resume.filter_location", "位置", "Location"),
    (RESUME_FILTER_ARCHIVE, "resume.filter_archive", "归档", "Archive"),
    (RESUME_FILTER_CONDITION, "resume.filter_condition", "条件", "Condition"),
    // 位置三档的语义（用户）：当前项目 = 当前 Git common-dir
    // 的全部 worktree（非 Git 回退当前目录）；当前工作树 = 同一个 worktree
    // root 含子目录；全部 = 不过滤。
    (RESUME_LOCATION_PROJECT, "resume.location_project", "当前项目", "current project"),
    (RESUME_LOCATION_WORKTREE, "resume.location_worktree", "当前工作树", "current worktree"),
    // 位置档位不可用的原因（`projectScopeReason` / `worktreeScopeReason`；
    // 两个维度共用一套原因词表）。
    (RESUME_SCOPE_REASON_CWD_MISSING, "resume.scope_reason_cwd_missing", "当前会话未记录工作目录（或目录已不存在）", "the current session has no working directory (or it no longer exists)"),
    (RESUME_SCOPE_REASON_NOT_GIT, "resume.scope_reason_not_git", "当前目录不是 Git 仓库", "the current directory is not a git repository"),
    (RESUME_SCOPE_REASON_GIT_UNAVAILABLE, "resume.scope_reason_git_unavailable", "无法执行 git", "git is unavailable"),
    (RESUME_SCOPE_REASON_UNKNOWN, "resume.scope_reason_unknown", "无法判定当前仓库", "the current repository could not be determined"),
    (RESUME_PROJECT_SCOPE_UNAVAILABLE, "resume.project_scope_unavailable", "项目筛选不可用：{reason}", "project filter unavailable: {reason}"),
    (RESUME_WORKTREE_SCOPE_UNAVAILABLE, "resume.worktree_scope_unavailable", "工作树筛选不可用：{reason}", "worktree filter unavailable: {reason}"),
    (RESUME_LOCATION_ALL, "resume.location_all", "全部", "all"),
    (RESUME_ARCHIVE_UNARCHIVED, "resume.archive_unarchived", "未归档", "active"),
    (RESUME_ARCHIVE_ARCHIVED, "resume.archive_archived", "已归档", "archived"),
    (RESUME_ARCHIVE_ALL, "resume.archive_all", "全部", "all"),
    (RESUME_CONDITION_ALL, "resume.condition_all", "全部", "all"),
    (RESUME_CONDITION_UNREAD, "resume.condition_unread", "未读", "unread"),
    (RESUME_CONDITION_DRAFT, "resume.condition_draft", "草稿", "draft"),
    // 行状态字形图例。分项之间只用留白分隔 —— 中点会把「一眼扫过」变成
    // 「读一串符号」（用户）。置顶用单色 `*`（不是 emoji），
    // 草稿是带方括号的文字标记；`!n` 的含义由图例本行说明（不另设定义提示行）。
    (RESUME_LEGEND, "resume.legend", "● 当前 ◆ 运行 ! 未读(!n=子会话) * 置顶 [草稿]/[已归档] ? 待处理", "● current ◆ running ! unread(!n=child) * pinned [draft]/[archived] ? waiting"),
    // 小屏紧凑图例：同一组含义，单空格 + `!n=子` 缩写。只在内区高度仍放得下
    // 时显示（见 `footer_lines_with`）；再小就只留键位与操作提示。
    (RESUME_LEGEND_COMPACT, "resume.legend_compact", "●当前 ◆运行 !未读(!n=子) *置顶 [草稿]/[已归档] ?待处理", "●current ◆running !unread(!n=child) *pinned [draft]/[archived] ?waiting"),
    // 底栏键位指导（两行；窄窗由渲染层折行，键位不遗漏）。`{r}` 按光标行填
    // 「r 取消归档」（归档行）或「r 最近打开」（其它行）。
    (RESUME_FOOTER_KEYS, "resume.footer_keys", "↑↓ 选择   ←→ 展开/折叠   Enter 切换   / 搜索   Esc 关闭", "↑↓ select   ←→ expand/collapse   Enter switch   / search   Esc close"),
    // 浏览态首/尾跳只在结果多于一行时追加（`g` 在查询输入态是普通文字）；
    // `g` 已武装时改说「再按 g」，让第一次按键不显得丢了。
    (RESUME_GOTO_HINT, "resume.goto_hint", "gg/G 首/尾", "gg/G first/last"),
    (RESUME_PENDING_G, "resume.pending_g", "再按 g 跳到首项", "press g again for the first session"),
    // 查询输入态底栏：只列此刻真实可用的键；`{esc}` 按是否有词二选一。
    // 方向按实际行为逐键写（`↓` 到首项、`↑` 到末项），不做「↑/↓ 首/末」这种
    // 顺序要靠猜的合并写法（窄窗折行后更容易读反）。
    (RESUME_FOOTER_SEARCH, "resume.footer_search", "↓ 首项   ↑ 末项   Enter 切换   {esc}", "↓ first   ↑ last   Enter switch   {esc}"),
    (RESUME_FILTER_ESC_CLEAR, "resume.filter_esc_clear", "Esc 清空并返回列表", "Esc clears and returns to the list"),
    (RESUME_FILTER_ESC_BACK, "resume.filter_esc_back", "Esc 返回列表", "Esc returns to the list"),
    (RESUME_ACTION_JUMP, "resume.action_jump", "r 最近打开", "r reopen latest"),
    (RESUME_ACTION_UNARCHIVE, "resume.action_unarchive", "r 取消归档", "r unarchive"),
    (RESUME_FOOTER_ACTIONS, "resume.footer_actions", "Tab 筛选维度 c 切换选项 x 归档 {r} Ctrl+T 置顶 v 详情", "Tab filter field c next option x archive {r} Ctrl+T pin v details"),
    (RESUME_PARENT_ID, "resume.parent_id", "⎇ 父会话 {id}", "⎇ parent {id}"),
    // 父为当前会话时子行降根再写父标题会读成「fork 自自己」，点名「当前会话」。
    (RESUME_PARENT_CURRENT, "resume.parent_current", "⎇ fork 自当前会话", "⎇ from the current session"),
    // 详情视图（完整标题/id/路径/两个时间/父会话/状态；`y` 复制）。
    (RESUME_DETAILS_TITLE, "resume.details_title", "会话详情", "Session details"),
    (RESUME_DETAILS_FOOTER, "resume.details_footer", "y 复制详情   Esc 返回列表", "y copy details   Esc back to the list"),
    (RESUME_DETAILS_COPIED, "resume.details_copied", "已请求复制会话详情", "session details copied"),
    (RESUME_DETAILS_COPY_SCOPE, "resume.details_copy_scope", "会话详情", "session details"),
    (RESUME_DETAIL_TITLE, "resume.detail_title", "标题", "Title"),
    (RESUME_DETAIL_ID, "resume.detail_id", "ID", "ID"),
    (RESUME_DETAIL_CWD, "resume.detail_cwd", "目录", "Directory"),
    (RESUME_DETAIL_WORKTREE, "resume.detail_worktree", "工作树", "Worktree"),
    (RESUME_DETAIL_BRANCH, "resume.detail_branch", "Git 分支", "Git branch"),
    // 非 Git / detached / 无法判定：三种「没有分支」各有各的说法，不写空白。
    (RESUME_GIT_NOT_GIT, "resume.git_not_git", "非 Git 仓库", "not a Git repository"),
    (RESUME_GIT_DETACHED, "resume.git_detached", "detached HEAD（不在分支上）", "detached HEAD (not on a branch)"),
    (RESUME_GIT_UNKNOWN, "resume.git_unknown", "未知", "unknown"),
    (RESUME_DETAIL_CREATED, "resume.detail_created", "创建", "Created"),
    (RESUME_DETAIL_MESSAGE, "resume.detail_message", "最近消息", "Last message"),
    (RESUME_DETAIL_PARENT, "resume.detail_parent", "父会话", "Parent"),
    (RESUME_DETAIL_FLAGS, "resume.detail_flags", "状态", "State"),
    (RESUME_DETAIL_NONE, "resume.detail_none", "—", "—"),
    (RESUME_FLAG_CURRENT, "resume.flag_current", "当前", "current"),
    (RESUME_FLAG_RUNNING, "resume.flag_running", "运行", "running"),
    (RESUME_FLAG_WAITING, "resume.flag_waiting", "待处理", "waiting"),
    (RESUME_FLAG_UNREAD, "resume.flag_unread", "未读", "unread"),
    (RESUME_STATE_UNKNOWN, "resume.state_unknown", "状态未知", "status unknown"),
    (RESUME_FLAG_DRAFT, "resume.flag_draft", "草稿", "draft"),
    (RESUME_FLAG_ARCHIVED, "resume.flag_archived", "已归档", "archived"),
    (RESUME_FLAG_PINNED, "resume.flag_pinned", "置顶", "pinned"),
    // 归档行不发起置顶 —— 零动作、零宿主往返、不静默。
    (RESUME_PIN_ARCHIVED, "resume.pin_archived", "已归档会话不能置顶：先把归档维度切到「已归档」、按 Ctrl+R 取消归档，再按 Ctrl+T 置顶", "Archived sessions cannot be pinned: switch the archive field to archived, unarchive with Ctrl+R, then pin with Ctrl+T"),
    (RESUME_PIN_DRAFT, "resume.pin_draft", "草稿会话不能置顶", "draft sessions cannot be pinned"),
    (RESUME_PIN_EMPTY, "resume.pin_empty", "没有可置顶的会话", "no sessions to pin"),
    // 当前行在列表里，但归档不以它为目标（本地拒绝、零宿主往返）；回车只
    // 关闭面板而不重载（`resume-close`，不伪造一次自我切换）。
    (RESUME_ARCHIVE_CURRENT, "resume.archive_current", "当前会话不能归档：先切换到别的会话", "The current session cannot be archived: switch to another session first"),
    (RESUME_ARCHIVE_DRAFT, "resume.archive_draft", "草稿会话不能归档", "draft sessions cannot be archived"),
    (RESUME_ARCHIVE_ALREADY, "resume.archive_already", "这已是已归档会话", "That session is already archived"),
    // 空状态行（PTY 探针断言 zh 子串「没有可恢复的会话」/ en 子串
    // `no resumable sessions`）。
    (RESUME_EMPTY, "resume.empty", "没有可恢复的会话，用 /new 新建", "no resumable sessions — use /new to start one"),
    // 空状态要分清楚：搜索无果 / 组合滤镜为空（未读+草稿按定义恒空）/ 只剩
    // 归档行（默认真实视图隐藏它们）。
    (RESUME_EMPTY_FILTERED, "resume.empty_filtered", "没有匹配当前筛选的会话", "no sessions match the current filters"),
    (RESUME_EMPTY_ARCHIVED_HINT, "resume.empty_archived_hint", "没有可恢复的会话，用 /new 新建（归档维度选「已归档」可查看已归档的）", "no resumable sessions — use /new to start one (pick archived in the archive field to see archived ones)"),
    // 归档确认：归档后仍可在归档视图（a）里按 r 恢复；确认步只防误触。
    (RESUME_ARCHIVE_CONFIRM, "resume.archive_confirm", "再按 Ctrl+X 归档 · Esc 返回", "Ctrl+X again to archive · Esc back"),
    (RESUME_RESTORE_CONFIRM, "resume.restore_confirm", "再按 Ctrl+R 取消归档 · Esc 返回", "Ctrl+R again to unarchive · Esc back"),
    (RESUME_UNNAMED_DRAFT, "resume.unnamed_draft", "未命名草稿", "Untitled draft"),
    (SHEET_RESUME_FILTERS, "sheet.resume_filters", "← / → 折叠、展开或移动查询光标 · Ctrl+U 未读 · Ctrl+D 草稿", "← / → fold, expand, or move the query cursor · Ctrl+U unread · Ctrl+D drafts"),
    (SHEET_RESUME_ARCHIVE, "sheet.resume_archive", "Ctrl+T 置顶 · Ctrl+X 两次归档 · 归档视图 Ctrl+R 取消归档", "Ctrl+T pin · Ctrl+X twice to archive · Ctrl+R unarchive in the archived view"),
    (SHEET_RESUME_DETAILS, "sheet.resume_details", "Ctrl+O 详情 · Ctrl+Y 复制完整 Session ID · Esc 清空查询或返回", "Ctrl+O details · Ctrl+Y copy full Session ID · Esc clears search or goes back"),

    // 全文搜索（搜索独立一行；键位指导在底栏）。`{q}` = 当前查询。
    (RESUME_SEARCH, "resume.search", "搜索：{q}", "Search: {q}"),
    (RESUME_SEARCH_PLACEHOLDER, "resume.search_placeholder", "输入关键词（标题 / 正文）…", "type a keyword (title / content)…"),
    (RESUME_SEARCH_BUILDING, "resume.search_building", "正在检索…", "Searching…"),
    (RESUME_SEARCH_EXPIRED, "resume.search_expired", "续查已过期 · F5 重新检索", "Search expired · F5 to search again"),
    (RESUME_EMPTY_SEARCH, "resume.empty_search", "当前条件无匹配", "No matches for these filters"),
    (RESUME_MATCH_TITLE, "resume.match_title", "标题", "Title"),
    (RESUME_MATCH_PROMPT, "resume.match_prompt", "提问", "Prompt"),
    (RESUME_MATCH_RESPONSE, "resume.match_response", "回复", "Reply"),
    (RESUME_MATCH_THINKING, "resume.match_thinking", "思考", "Thinking"),
    (RESUME_MATCH_CALL, "resume.match_call", "工具调用", "Tool call"),
    (RESUME_MATCH_RESULT, "resume.match_result", "工具返回", "Tool result"),
    (RESUME_SCOPE_INCOMPLETE, "resume.scope_incomplete", "范围未齐 · 待补查", "Scope incomplete · more to check"),
    (RESUME_INDEX_GLOBAL, "resume.index_global", "全库索引", "Whole index"),
    (RESUME_MORE, "resume.more", "还有更多", "More results"),
    (RESUME_LOAD_MORE, "resume.load_more", "继续加载 · 单击或 Enter", "Load more · Click or Enter"),
    (RESUME_RECHECK, "resume.recheck", "稍后自动复查", "Checking again soon"),
    (RESUME_REFRESH, "resume.refresh", "F5 重新检索", "F5 refresh"),
    (RESUME_REFRESH_HELP, "resume.refresh_help", "用同一条件从头检索", "Search again from the first page"),
    (RESUME_RESELECT, "resume.reselect", "原会话已不在结果中 · 请重新选择", "Selection gone · choose again"),
    (RESUME_STALLED, "resume.stalled", "无新增 · 已停止续查", "No new results · stopped"),
    (RESUME_UNKNOWN_COVERAGE, "resume.unknown_coverage", "索引覆盖未知", "Index coverage unknown"),

    // login /logout：登录模态浮层（`login_attempt` 全量快照 + 掩
    // 码 secret 输入）。照功能分节惯例插在 resume 族邻位（code-map (g)：
    // 键序在现表不是门禁，只须键唯一 + zh/en 非空）。标题/行文案/prompt
    // message/placeholder/emptyHint 的最终措辞由 TS 载荷给出，这里只兜浮
    // 层自渲染的骨架文案；footer 不走速查表（RESUME_FOOTER 同款惯例）。
    // 反馈：footer/提示不再用中点堆叠，改用留白分隔。
    (LOGIN_LISTING_FOOTER, "login.listing_footer", "↑/↓ 选择    / 过滤    Enter 登录    Esc 关闭", "↑/↓ select    / filter    Enter sign in    Esc close"),
    (LOGIN_LISTING_FOOTER_COMPACT, "login.listing_footer_compact", "↑/↓ · / · Enter 登录 · Esc 关闭", "↑/↓ · / · Enter sign in · Esc close"),
    (LOGIN_LISTING_FOOTER_MIN, "login.listing_footer_min", "↑/↓ · Enter 登录 · Esc 关闭", "↑/↓ · Enter sign in · Esc close"),
    (LOGIN_LOGOUT_FOOTER_COMPACT, "login.logout_footer_compact", "↑/↓ · / · Enter 登出 · Esc 关闭", "↑/↓ · / · Enter sign out · Esc close"),
    (LOGIN_LOGOUT_FOOTER_MIN, "login.logout_footer_min", "↑/↓ · Enter 登出 · Esc 关闭", "↑/↓ · Enter sign out · Esc close"),
    (LOGIN_FILTERED_FOOTER_MIN, "login.filtered_footer_min", "↑/↓ · Enter · Esc", "↑/↓ · Enter · Esc"),
    (LOGIN_LOGOUT_FOOTER, "login.logout_footer", "↑/↓ 选择    / 过滤    Enter 登出    Esc 关闭", "↑/↓ select    / filter    Enter sign out    Esc close"),
    // 过滤输入态（通用选择器语义）：输入即过滤，没有「先 Enter 确认搜索、
    // 再上下选」这层步骤；`↑↓` 转入列表，`Esc` 在有关键词时清空、空查询时
    // 只是返回列表。提示只列真实可用的键，`{esc}` 由两级动作插入，过滤行与
    // footer 同源。
    (LOGIN_LISTING_FOOTER_FILTERED, "login.listing_footer_filtered", "↑/↓ 选择    Enter 登录    {esc}", "↑/↓ select    Enter sign in    {esc}"),
    (LOGIN_LOGOUT_FOOTER_FILTERED, "login.logout_footer_filtered", "↑/↓ 选择    Enter 登出    {esc}", "↑/↓ select    Enter sign out    {esc}"),
    (LOGIN_FILTER, "login.filter", "过滤：{q}    / 聚焦", "Filter: {q}    / to focus"),
    (LOGIN_FILTER_FOCUSED, "login.filter_focused", "过滤：{q}    {esc}", "Filter: {q}    {esc}"),
    (LOGIN_GOTO_HINT, "login.goto_hint", "Ctrl+Home/End 首/尾", "Ctrl+Home/End first/last"),
    (LOGIN_FILTER_ESC_CLEAR, "login.filter_esc_clear", "Esc 清空", "Esc clears"),
    (LOGIN_FILTER_ESC_BACK, "login.filter_esc_back", "Esc 返回", "Esc back"),
    (LOGIN_FILTER_PLACEHOLDER, "login.filter_placeholder", "输入以筛选登录目标", "type to filter targets"),
    // 状态列只标可确证事实：已登录/已配置用 ✓，
    // 已配置未启用写「未启用」；未配置/未登录不写字样；读不到/不可观测用
    // ? 并在列表尾部给一行图例。✓ 只说明本机凭据事实，不表示远端验证。
    (LOGIN_ROW_CONFIGURED_NOT_ENABLED, "login.row_configured_not_enabled", "未启用", "not enabled"),
    (LOGIN_LEGEND_READY, "login.legend_ready", "✓ 已登录/已配置", "✓ signed in or configured"),
    (LOGIN_LEGEND_UNKNOWN, "login.legend_unknown", "? 状态未知", "? status unknown"),
    (LOGIN_LIST_EMPTY, "login.list_empty", "没有可登录的目标", "nothing to sign in to"),
    (LOGIN_INPUT_HINT, "login.input_hint", "  （输入后 Enter 提交    Esc 取消）", "  (type, then Enter    Esc cancels)"),
    (LOGIN_SELECT_FOOTER, "login.select_footer", "↑/↓ 选择    Enter 确认    Esc 取消", "↑/↓ select    Enter confirm    Esc cancel"),
    (LOGIN_PROMPT_FOOTER, "login.prompt_footer", "Enter 提交    Esc 取消", "Enter submit    Esc cancel"),
    (LOGIN_WAITING_FOOTER, "login.waiting_footer", "c 复制链接    Esc 取消", "c copy link    Esc cancel"),
    (LOGIN_COPY_LINK, "login.copy_link", "c 复制链接", "c copy link"),
    (LOGIN_WAITING_NO_URL_FOOTER, "login.waiting_no_url_footer", "Esc 取消", "Esc cancel"),
    (LOGIN_COMMITTING_FOOTER, "login.committing_footer", "等待凭据写入", "Waiting for credentials to save"),
    (LOGIN_COMPLETING_FOOTER, "login.completing_footer", "正在完成登录    Esc 请求取消", "finishing sign-in    Esc to request cancel"),
    (LOGIN_COPY_SCOPE, "login.copy_scope", "登录链接", "login link"),
    (LOGIN_DETAILS_HINT, "login.details_hint", "Ctrl+O 详情", "Ctrl+O details"),
    (LOGIN_PANEL_TITLE, "login.panel_title", "登录", "Sign in"),
    (LOGIN_DETAILS_TITLE, "login.details_title", "登录目标详情", "Sign-in target details"),
    (LOGIN_DETAILS_FOOTER, "login.details_footer", "↑/↓ PgUp/PgDn 滚轮 · Esc 返回列表", "↑/↓ PgUp/PgDn wheel · Esc back"),
    (LOGIN_DETAILS_FOOTER_SCROLL, "login.details_footer_scroll", "{start}-{end}/{total} · ↑/↓ PgUp/PgDn 滚轮 · Esc 返回列表", "{start}-{end}/{total} · ↑/↓ PgUp/PgDn wheel · Esc back"),
    (LOGIN_DETAIL_LABEL, "login.detail_label", "名称", "Name"),
    (LOGIN_DETAIL_ID, "login.detail_id", "ID", "ID"),
    (LOGIN_DETAIL_METHOD, "login.detail_method", "方式", "Method"),
    (LOGIN_DETAIL_STATUS, "login.detail_status", "状态", "Status"),
    // 状态文案：只报可确证事实（「已配置」≠「远端有效」）。
    (LOGIN_STATUS_SIGNED_IN, "login.status_signed_in", "✓ 已登录", "✓ signed in"),
    (LOGIN_STATUS_SIGNED_OUT, "login.status_signed_out", "未登录", "not signed in"),
    (LOGIN_STATUS_CONFIGURED, "login.status_configured", "✓ 已配置", "✓ configured"),
    (LOGIN_STATUS_NOT_CONFIGURED, "login.status_not_configured", "未配置", "not configured"),
    (LOGIN_STATUS_CONFIGURED_NOT_ENABLED, "login.status_configured_not_enabled", "已配置但未启用", "configured, not enabled"),
    (LOGIN_STATUS_UNKNOWN, "login.status_unknown", "? 状态未知", "? status unknown"),
    (LOGIN_STATUS_ABSENT, "login.status_absent", "— 载荷未提供状态", "— no status in payload"),

    // 文件引用 / 命令补全菜单
    (FR_UNAVAILABLE, "fr.unavailable", "@ 文件引用服务不可用", "@ file-reference service unavailable"),
    (FR_FOOTER, "fr.footer", "↑↓ 选择 · Enter 插入 · Esc 关闭", "↑↓ select · Enter insert · Esc close"),
    (FR_FILE_FOOTER, "fr.file_footer", "↑↓ 选择 · Enter 插入路径 · Alt+Enter 附加", "↑↓ select · Enter path · Alt+Enter attach"),
    (FR_SESSION, "fr.session", "会话", "Session"),
    (FR_SUBAGENT, "fr.subagent", "子智能体", "Subagent"),
    (SC_FOCUS_QUOTE, "sc.quote", "引用当前消息或选区", "Quote current message or selection"),
    (SC_MINIMAL_QUOTE, "sc.minimal_quote", "打开最近回复，阅读器内再次按键引用", "Open latest reply, then press again to quote"),
    (QUOTE_LABEL, "quote.label", "引用", "Quote"),
    (QUOTE_ALL, "quote.all", "Alt+R 引用全部", "Alt+R quote message"),
    (QUOTE_SELECTION, "quote.selection", "Alt+R 引用选区", "Alt+R quote selection"),
    (REFERENCE_SHELL, "reference.shell", "请先从 Shell 草稿移除附件和引用", "Remove files and references before running a shell command"),
    (MENU_NO_MATCH, "menu.no_match", "  （没有匹配项）", "  (no matches)"),
    (MENU_NO_COMMAND, "menu.no_command", "  （没有匹配的命令）", "  (no matching commands)"),
    (SHELL_HINT_COMMAND, "shell.hint_command", "命令", "command"),
    (SHELL_HINT_DIR, "shell.hint_dir", "目录", "dir"),
    (SHELL_HINT_FILE, "shell.hint_file", "文件", "file"),

    // 启动会话 picker
    (START_PROMPT, "start.prompt", "选择会话：新建或恢复（单进程单活动会话，切换在进程内完成）", "Pick a session: create new or resume (one active session per process; switching happens in-process)"),
    (START_FILTER_LABEL, "start.filter_label", "筛选 ", "Filter "),
    (START_FILTER_PLACEHOLDER, "start.filter_placeholder", "输入 title / cwd / id / parent…", "type title / cwd / id / parent…"),
    (START_NEW, "start.new", "＋ 新建会话", "＋ New session"),
    (START_FOOTER, "start.footer", "输入筛选 · Backspace 删除 · Esc 清筛选 · ↑/↓ 选择 · Enter 确认 · Ctrl+Q 退出（按两次）", "Type to filter · Backspace deletes · Esc clears · ↑/↓ select · Enter confirm · Ctrl+Q quit (twice)"),
    // VS Code 家族启动 picker 的退出键行（宿主捕获

    // Orca diff
    (DIFF_TITLE, "diff.title", "当前 Git 差异", "Current Git changes"),
    (DIFF_STAGED, "diff.staged", "已暂存", "Staged"),
    (DIFF_SEARCH, "diff.search", "/ 搜索路径", "/ Search paths"),
    (DIFF_EMPTY, "diff.empty", "没有匹配的变更", "No matching changes"),
    (DIFF_LOADING, "diff.loading", "加载预览…", "Loading preview…"),
    (DIFF_KEYS, "diff.keys", "↑↓ 选择 · ←→ 预览 · Enter 聚焦 Git 差异 · o 聚焦原文件 · s 暂存筛选 · Esc 返回", "↑↓ Select · ←→ Preview · Enter Focus Git diff · o Focus file · s Staged · Esc Back"),
    (DIFF_SHORT, "diff.short", "←→ 预览 · Enter Git 差异 · o 原文件 · s 已暂存 · Esc 返回", "←→ Preview · Enter Git diff · o File · s Staged · Esc Back"),
    (DIFF_EDIT, "diff.edit", "↑↓ 选择 · Enter/Esc 返回列表", "↑↓ Select · Enter/Esc Back to list"),
    (DIFF_COMPLETE, "diff.complete", "Tab 补全 · Enter 执行", "Tab Complete · Enter Run"),
}

// 查表 + 插值 + 复数

/// 线性查表（表按声明分组排列，非字典序）→ 一次性建好的哈希索引。
/// 翻译在 fold/渲染热路径上每事件调用多次，线性扫描 2000+ 条键在这一
/// 规模的回放里是可测的固定成本；索引只在首次调用时构建。
fn lookup(key: &str) -> Option<(&'static str, &'static str)> {
    static INDEX: std::sync::OnceLock<
        std::collections::HashMap<&'static str, (&'static str, &'static str)>,
    > = std::sync::OnceLock::new();
    INDEX
        .get_or_init(|| TABLE.iter().map(|(k, zh, en)| (*k, (*zh, *en))).collect())
        .get(key)
        .copied()
}

/// 显式 locale 查表（纯函数，测试友好）：en 缺键回退 zh；zh 也缺 → 键名
/// 原样返回（缺键永不 panic）。返回寿命跟随键名 —— 键名常量是 `&'static`
/// 时返回值同为 `&'static`（表值本身全部 `&'static`）。
pub fn tr_in<'a>(locale: Locale, key: &'a str) -> &'a str {
    match (lookup(key), locale) {
        (Some((zh, _en)), Locale::Zh) => zh,
        (Some((_, en)), Locale::En) if !en.is_empty() => en,
        (Some((zh, _en)), Locale::En) => zh,
        (None, _) => key,
    }
}

/// 当前 locale 查表。
pub fn tr<'a>(key: &'a str) -> &'a str {
    tr_in(locale(), key)
}

/// 宿主 abort 的已知英文 runtime 消息在
/// 展示层按 locale 补译（zh「工具调用已中止」/ en 原文）；未知消息原样透传。
/// fullscreen 与 tui 两处 shell 错误渲染共用此 helper（单一补译表）。
pub fn translate_host_error(message: &str) -> String {
    if message.trim() == "tool call aborted" {
        tr("shell.aborted_label").to_owned()
    } else {
        message.to_owned()
    }
}

/// 对已翻译模板做命名参数插值：`{name}` → 参数值；未知名原样保留（防御
/// 键表与调用点参数名漂移）。`{` 后无 `}` 时剩余文本原样输出。
pub fn format_tr(template: &str, params: &[(&str, String)]) -> String {
    if params.is_empty() || !template.contains('{') {
        return template.to_string();
    }
    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = template;
    'outer: while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else {
            out.push('{');
            rest = after;
            continue;
        };
        let name = &after[..close];
        for (param_name, value) in params {
            if *param_name == name {
                out.push_str(value);
                rest = &after[close + 1..];
                continue 'outer;
            }
        }
        // 未知参数名：原样保留 `{name}`。
        out.push('{');
        out.push_str(name);
        out.push('}');
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    out
}

/// 查表 + 插值（显式 locale）。
pub fn format_tr_in(locale: Locale, key: &str, params: &[(&str, String)]) -> String {
    format_tr(tr_in(locale, key), params)
}

/// 复数分支（显式 locale）：`n == 1` 取 `one_key`，否则 `other_key`，再查表。
/// zh 两键同值（中文无复数屈折）；仅按键位分支，不引 plural 规则库。
pub fn tr_count_in<'a>(locale: Locale, one_key: &'a str, other_key: &'a str, n: usize) -> &'a str {
    tr_in(locale, if n == 1 { one_key } else { other_key })
}

/// 复数分支（当前 locale）。
pub fn tr_count<'a>(one_key: &'a str, other_key: &'a str, n: usize) -> &'a str {
    tr(if n == 1 { one_key } else { other_key })
}

/// 查表 + 插值宏（调用点主形态）：`tw!(k::X, "n" => count)`；无参时等价
/// `tr(k::X).to_string()`。
macro_rules! tw {
    ($key:expr $(, $name:literal => $val:expr)* $(,)?) => {
        $crate::i18n::format_tr(
            $crate::i18n::tr($key),
            &[$( ($name, ::std::string::ToString::to_string(&($val))) ),*],
        )
    };
}

pub(crate) use tw;

#[cfg(test)]
mod tests {
    use super::*;

    /// （archive-reversibility change）：全键表 zh/en 双语无「归档不可逆」
    /// 语义的残留宣称。桶里都是字面禁串（「不可用」「不能归档」这类相邻词
    /// 不命中）。
    #[test]
    fn table_carries_no_irreversible_archive_claims_in_either_locale() {
        const FORBIDDEN: [&str; 5] = [
            "不可逆",
            "不能恢复",
            "irreversible",
            "cannot be undone",
            "one-way",
        ];
        for (key, zh, en) in TABLE {
            if matches!(*key, k::DELETE_IRREVERSIBLE | k::DELETE_WARNING) {
                assert!(zh.contains("无法撤销") && en.contains("cannot be undone"));
                continue;
            }
            for (locale, text) in [("zh", *zh), ("en", *en)] {
                for token in FORBIDDEN {
                    assert!(
                        !text.to_lowercase().contains(&token.to_lowercase()),
                        "{locale}/{key} carries a stale irreversible claim: {text}"
                    );
                }
            }
        }
    }

    #[test]
    fn locale_from_env_follows_lang_and_lc_all() {
        // zh* → zh（大小写/地区后缀不敏感）。
        assert_eq!(locale_from_env(Some("zh_CN.UTF-8"), None), Locale::Zh);
        assert_eq!(locale_from_env(Some("ZH_TW"), None), Locale::Zh);
        // LC_ALL 优先于 LANG。
        assert_eq!(
            locale_from_env(Some("en_US.UTF-8"), Some("zh_CN")),
            Locale::Zh
        );
        assert_eq!(locale_from_env(Some("zh_CN"), Some("en_US")), Locale::En);
        // 其他语言 / 未设置 → en。
        assert_eq!(locale_from_env(Some("en_US.UTF-8"), None), Locale::En);
        assert_eq!(locale_from_env(Some("ja_JP.UTF-8"), None), Locale::En);
        assert_eq!(locale_from_env(None, None), Locale::En);
        assert_eq!(locale_from_env(Some(""), Some("  ")), Locale::En);
    }

    #[test]
    fn table_keys_are_unique_and_complete() {
        // 键表卫生：键唯一、zh 非空、en 非空（双语完整收编）。
        assert!(
            TABLE.len() > 100,
            "key table unexpectedly tiny: {}",
            TABLE.len()
        );
        for (index, (key, zh, en)) in TABLE.iter().enumerate() {
            assert!(!key.is_empty());
            assert!(!zh.is_empty(), "missing zh for {key}");
            assert!(!en.is_empty(), "missing en for {key}");
            assert!(
                !TABLE[index + 1..].iter().any(|(other, _, _)| other == key),
                "duplicate key: {key}",
            );
        }
    }

    #[test]
    fn tr_lookup_both_locales_and_missing_key_falls_back_to_zh_then_key() {
        // 双表命中：zh 取现文案基准，en 取直译。
        assert_eq!(tr_in(Locale::Zh, k::QUEUE_TITLE), "提交队列");
        assert_eq!(tr_in(Locale::En, k::QUEUE_TITLE), "Submission queue");
        // 缺键回退链（en 缺 → zh；由空 en 模拟不可行——表校验非空，这里测
        // 完全未知的键：zh 态与 en 态都原样返回键名，不 panic）。
        assert_eq!(tr_in(Locale::Zh, "no.such.key"), "no.such.key");
        assert_eq!(tr_in(Locale::En, "no.such.key"), "no.such.key");
        // from_code 只认精确值。
        assert_eq!(Locale::from_code("zh"), Some(Locale::Zh));
        assert_eq!(Locale::from_code("en"), Some(Locale::En));
        assert_eq!(Locale::from_code("zh-CN"), None);
    }

    #[test]
    fn interpolation_named_params_and_unknown_param_kept_verbatim() {
        let template = tr_in(Locale::Zh, k::JUMP_ROW);
        assert_eq!(
            format_tr(
                template,
                &[
                    ("marker", "▸".into()),
                    ("turn", "3".into()),
                    ("label", "修 bug".into()),
                ]
            ),
            "▸回合 3  修 bug",
        );
        let en = format_tr(tr_in(Locale::En, k::FS_ROUTE), &[("route", "p/m".into())]);
        assert_eq!(en, "Route → p/m");
        // 未知参数名原样保留；无 `}` 的 `{` 不 panic。
        assert_eq!(format_tr("a {nope} b", &[("x", "1".into())]), "a {nope} b");
        assert_eq!(format_tr("a { b", &[]), "a { b");
        assert_eq!(format_tr("plain", &[]), "plain");
    }

    #[test]
    fn plural_branch_picks_key_by_count() {
        // 按键位分支：n == 1 → one 键，其余 → other 键（zh 两键同值）。
        assert_eq!(
            tr_count_in(Locale::En, k::STATUS_TASKS_ONE, k::STATUS_TASKS_OTHER, 1),
            "1 task",
        );
        assert_eq!(
            tr_count_in(Locale::En, k::STATUS_TASKS_ONE, k::STATUS_TASKS_OTHER, 5),
            "{n} tasks",
            "n > 1 取 other 键的模板（插值由 format_tr 完成）",
        );
        assert_eq!(
            tr_count_in(Locale::Zh, k::STATUS_TASKS_ONE, k::STATUS_TASKS_OTHER, 1),
            "{n} 个任务",
        );
        assert_eq!(
            format_tr(
                tr_count_in(Locale::En, k::TOOLS_MERGED_ONE, k::TOOLS_MERGED_OTHER, 3),
                &[("n", "3".into())]
            ),
            "Browse 3 items",
        );
    }

    #[test]
    fn grok_anchors_are_verbatim_english() {
        // AGENTS.md Grok-first：Grok 原串键照抄原文。
        assert_eq!(tr_in(Locale::En, k::TODO_EMPTY), "No todo items.");
        assert_eq!(tr_in(Locale::En, k::TODO_ALL_DONE), "All done.");
        assert_eq!(
            format_tr(tr_in(Locale::En, k::TODO_CANCELLED), &[("c", "2".into())]),
            "2 cancelled.",
        );
        assert_eq!(
            format_tr(
                tr_in(Locale::En, k::TODO_DONE_CANCELLED),
                &[("d", "1".into()), ("c", "2".into())],
            ),
            "1 done. 2 cancelled.",
        );
        assert_eq!(
            format_tr(
                tr_in(Locale::En, k::MARKER_TURN_COMPLETED),
                &[("d", "3.8s".into())]
            ),
            "Worked for 3.8s",
        );
    }

    #[test]
    fn thread_local_locale_switches_per_thread_without_global_contention() {
        // 本线程默认 zh（未 init_from_env），切换只影响本线程 —— 并行测试
        // 互不串扰（渲染线程合同）。
        assert_eq!(locale(), Locale::Zh);
        set_locale(Locale::En);
        assert_eq!(locale(), Locale::En);
        assert_eq!(tr(k::QUEUE_TITLE), "Submission queue");
        set_locale(Locale::Zh);
        assert_eq!(locale(), Locale::Zh);
        assert_eq!(tr(k::QUEUE_TITLE), "提交队列");
        std::thread::spawn(|| {
            // 新线程回到默认 zh —— 兄弟线程的切换不可见。
            assert_eq!(locale(), Locale::Zh);
        })
        .join()
        .unwrap();
    }

    #[test]
    fn apply_locale_code_applies_valid_codes_and_reports_changes() {
        set_locale(Locale::Zh);
        assert!(apply_locale_code(Some("en")));
        assert_eq!(locale(), Locale::En);
        assert!(!apply_locale_code(Some("en")), "同值不报变化");
        assert!(!apply_locale_code(Some("fr")), "非法代码不生效");
        assert!(!apply_locale_code(None));
        assert_eq!(locale(), Locale::En);
        assert!(apply_locale_code(Some("zh")));
        assert_eq!(locale(), Locale::Zh);
    }
}
