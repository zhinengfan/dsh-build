//! `/login` `/logout` —— Rust 登录模态切片（相关测试：
//! `tests/resume-picker-search.rs` + `tests/batch1_focus_contract.rs`）。
//!
//! 登录状态约束：
//! - `login_attempt` 控制事件 = 全量快照；`revision <=` 当前的帧整帧丢弃
//!   （内容与相位都不变）；settled/`closed` 帧关层。
//! - listing：`↑↓`/`Ctrl+P`·`Ctrl+N` 移动（`▎` 非颜色标记）、`/`·`i` 显式
//!   进过滤（**不**照抄 resume 的直接输入过滤）、`Enter` → `login-select`
//!   （rowId + revision）、`Esc` → `login-close` 且关层零状态变化。
//! - 过滤行（通用选择器语义）：输入/退格即时过滤；`↑↓`（`Ctrl+P`·`Ctrl+N`
//!   同义）直接转入匹配结果并移动选中行，退出输入焦点、保留过滤词（可再按
//!   `/`·`i` 编辑）；`Enter` 直接选中高亮行；`Esc` 清空过滤词与 `focusIds`
//!   并在一步内回到列表。零结果一律零动作。
//! - prompting(secret)：独立缓冲逐字符 `•` 渲染、绝不含明文；`Enter` 恰好
//!   一个 `login-answer`（唯一带明文的通道）且缓冲立即清空；空输入不提交。
//! - prompting(select)：`Enter` 回 option **id**。
//! - waiting_browser：`Esc`/`Ctrl+C` 各 emit 恰好一个 `login-cancel`（不退
//!   出进程）；`c` 复制 URL 连同 code、永不复制 secret。
//! 模态期 composer 零按键/零粘贴泄漏。

use std::io::{self, Write};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::backend::{Backend, ClearType, WindowSize};
use ratatui::buffer::{Buffer, Cell};
use ratatui::layout::{Position, Rect, Size};
use ratatui::{TerminalOptions, Viewport};
use serde_json::json;
use unicode_width::UnicodeWidthStr;
use xai_ratatui_textarea::{TextArea, TextAreaState};

use dsh_build_tui::SharedState;
use dsh_build_tui::dto::{PresentationEvent, kind};
use dsh_build_tui::login_picker::LoginPhase;
use dsh_build_tui::terminal::Terminal;
use dsh_build_tui::tui::{TimelineModel, handle_key, handle_login_key, handle_paste, render_frame};

fn control(kind_str: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(u32::MAX, kind_str, payload).with_control(true)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn ctrl(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
}

fn lines_text(lines: &[ratatui::text::Line<'_>]) -> String {
    lines
        .iter()
        .map(|l| l.to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

fn render(model: &TimelineModel) -> String {
    lines_text(&model.login().expect("login modal open").render_lines())
}

fn drain_types(shared: &SharedState) -> Vec<String> {
    shared
        .sink
        .lock()
        .unwrap()
        .drain()
        .into_iter()
        .map(|a| a.r#type)
        .collect()
}

fn listing_payload(revision: u32) -> serde_json::Value {
    json!({
        "revision": revision,
        "phase": "listing",
        "title": "登录",
        "list": {
            "rows": [
                { "id": "deepseek-account", "label": "DeepSeek 账号", "kind": "account" },
                { "id": "openrouter", "label": "OpenRouter", "detail": "api key",
                  "kind": "flow", "status": "signed-out" }
            ],
            "filter": "",
            "emptyHint": "没有可登录的目标"
        }
    })
}

fn secret_prompt_payload(revision: u32) -> serde_json::Value {
    json!({
        "revision": revision,
        "phase": "prompting",
        "prompt": { "kind": "secret", "message": "粘贴 API key", "placeholder": "sk-..." }
    })
}

fn text_prompt_payload(revision: u32) -> serde_json::Value {
    json!({
        "revision": revision,
        "phase": "prompting",
        "prompt": { "kind": "text", "message": "输入用户名" }
    })
}

fn select_prompt_payload(revision: u32) -> serde_json::Value {
    json!({
        "revision": revision,
        "phase": "prompting",
        "prompt": { "kind": "select", "message": "选择方法",
                    "options": [ { "id": "a-id", "label": "方法甲" },
                                 { "id": "b-id", "label": "方法乙" } ] }
    })
}

fn waiting_payload(revision: u32) -> serde_json::Value {
    json!({
        "revision": revision,
        "phase": "waiting_browser",
        "browser": { "canCancel": true, "message": "在浏览器完成登录", "url": "https://example.com/authorize",
                     "code": "WDJB-MJHT" }
    })
}

fn open_listing(revision: u32) -> TimelineModel {
    let mut model = TimelineModel::new();
    model.apply(&control(kind::LOGIN_ATTEMPT, listing_payload(revision)));
    assert!(model.login_open(), "listing payload opens the modal");
    assert!(
        model.selection_modal_open(),
        "login counts as a selection modal"
    );
    model
}

fn open_at(payload: serde_json::Value) -> TimelineModel {
    let mut model = TimelineModel::new();
    model.apply(&control(kind::LOGIN_ATTEMPT, payload));
    assert!(model.login_open(), "payload opens the modal");
    model
}

// listing：开层 / 导航零 action / Enter 恰好一个 login-select / Esc 关层

#[test]
fn listing_navigation_is_action_free_and_enter_selects_current_row() {
    let mut model = open_listing(5);
    // ↑↓ / Ctrl+P / Ctrl+N：零 action，光标随动（`▎` 标记由渲染层断言）。
    assert!(handle_login_key(&key(KeyCode::Down), &mut model).is_empty());
    assert_eq!(
        model.login().unwrap().cursor.cursor(),
        1,
        "Down moves the cursor"
    );
    assert!(handle_login_key(&ctrl('p'), &mut model).is_empty());
    assert_eq!(
        model.login().unwrap().cursor.cursor(),
        0,
        "Ctrl+P moves back"
    );
    assert!(handle_login_key(&ctrl('n'), &mut model).is_empty());
    assert_eq!(model.login().unwrap().cursor.cursor(), 1);
    assert!(handle_login_key(&key(KeyCode::Up), &mut model).is_empty());
    assert_eq!(model.login().unwrap().cursor.cursor(), 0);
    // 光标行渲染 `▎` 标记（非颜色）。
    assert!(
        render(&model).contains('▎'),
        "cursor row carries the ▎ marker: {}",
        render(&model)
    );
    // Enter：恰好一个 login-select，payload 带 rowId + 当前 revision。
    let actions = handle_login_key(&key(KeyCode::Enter), &mut model);
    assert_eq!(actions.len(), 1, "Enter emits exactly one action");
    assert_eq!(actions[0].r#type, "login-select");
    assert_eq!(actions[0].row_id.as_deref(), Some("deepseek-account"));
    assert_eq!(actions[0].revision, Some(5));
}

#[test]
fn listing_esc_emits_exactly_one_login_close_and_shuts_the_modal() {
    let mut model = open_listing(5);
    let actions = handle_login_key(&key(KeyCode::Esc), &mut model);
    assert_eq!(actions.len(), 1, "Esc emits exactly one action");
    assert_eq!(actions[0].r#type, "login-close");
    assert_eq!(actions[0].revision, Some(5));
    assert!(!model.login_open(), "Esc closes the overlay");
    assert!(!model.selection_modal_open());
}

#[test]
fn seeded_listing_filter_narrows_to_the_provider_and_clearing_restores_the_full_list() {
    // `/login <provider>` 多方式：TS 以 `list.filter` 开层 —— 用户直接看到该
    // provider 的可选方式、光标在第一行匹配项；清空搜索恢复完整行表后，行
    // 身份仍按原样回传（过滤只隐藏行，不重排/不改 id）。
    let payload = json!({
        "revision": 3,
        "phase": "listing",
        "list": {
            "rows": [
                { "id": "zhipu:llm-pi-ai:zhipu:oauth", "label": "zhipu", "kind": "flow",
                  "status": "not-configured" },
                { "id": "acme:llm-pi-ai:acme:oauth", "label": "Acme", "detail": "浏览器登录",
                  "kind": "flow", "status": "configured" },
                { "id": "acme:llm-pi-ai:acme:api-key", "label": "Acme", "detail": "API key",
                  "kind": "flow", "status": "configured" },
                { "id": "deepseek:deepseek-account-platform:default:browser", "label": "DeepSeek",
                  "kind": "account", "status": "signed-out" }
            ],
            "filter": "acme"
        }
    });
    let mut model = open_at(payload);
    assert_eq!(
        model.login().unwrap().filter.text(),
        "acme",
        "payload 的初始过滤词在开层时生效"
    );
    let text = render(&model);
    assert!(
        text.contains("浏览器登录") && text.contains("API key"),
        "the provider's methods are visible: {text}"
    );
    assert!(
        !text.contains("zhipu") && !text.contains("DeepSeek"),
        "non-matching rows stay hidden: {text}"
    );
    assert_eq!(
        model.login().unwrap().cursor.cursor(),
        0,
        "cursor sits on the first match"
    );
    let actions = handle_login_key(&key(KeyCode::Enter), &mut model);
    assert_eq!(actions.len(), 1);
    assert_eq!(
        actions[0].row_id.as_deref(),
        Some("acme:llm-pi-ai:acme:oauth"),
        "Enter returns the matching row identity, not the full-list first row"
    );

    // 清空搜索：`/` 聚焦 → Esc 清空并在同一步回到列表；完整行表回来，行序与
    // id 不变，原选中的 acme:oauth 仍可见，光标按行身份留在它上面（不是落到
    // 完整表首行）。
    assert!(handle_login_key(&key(KeyCode::Char('/')), &mut model).is_empty());
    assert!(handle_login_key(&key(KeyCode::Esc), &mut model).is_empty());
    assert_eq!(
        model.login().unwrap().filter.text(),
        "",
        "Esc clears the filter"
    );
    assert!(
        !model.login().unwrap().filter_focused,
        "the clearing Esc hands the keyboard back to the list in one step"
    );
    assert!(model.login_open(), "clearing Esc never closes the panel");
    let text = render(&model);
    assert!(
        text.contains("zhipu") && text.contains("DeepSeek") && text.contains("Acme"),
        "clearing the filter restores the full list: {text}"
    );
    assert_eq!(
        model.login().unwrap().cursor.cursor(),
        1,
        "clearing keeps the still-visible row identity"
    );
    let actions = handle_login_key(&key(KeyCode::Enter), &mut model);
    assert_eq!(
        actions[0].row_id.as_deref(),
        Some("acme:llm-pi-ai:acme:oauth"),
        "Enter after clearing keeps the selected row, not the full-list first row"
    );
}

#[test]
fn listing_focus_ids_show_exactly_the_named_rows_until_the_search_is_edited_or_cleared() {
    // `/login <provider>` 多方式：宿主把**精确命中的行 id** 放进 `focusIds`
    // （搜索词同时作为可见上下文）。初始可见集只认命中集——同名前缀 provider
    // （openai-codex）与编码字符（`a+b` → `a%2Bb`）都不会让它混入或消失。
    let payload = json!({
        "revision": 4,
        "phase": "listing",
        "list": {
            "rows": [
                { "id": "zhipu:llm-pi-ai:zhipu:oauth", "label": "zhipu", "kind": "flow" },
                { "id": "openai:llm-pi-ai:openai:oauth", "label": "OpenAI", "detail": "浏览器登录",
                  "kind": "flow", "status": "configured" },
                { "id": "openai:llm-pi-ai:openai:api-key", "label": "OpenAI", "detail": "API key",
                  "kind": "flow", "status": "configured" },
                { "id": "openai-codex:llm-pi-ai:openai-codex:oauth", "label": "OpenAI Codex",
                  "detail": "浏览器登录", "kind": "flow", "status": "configured" },
                { "id": "a%2Bb%3Allm-pi-ai%3Aa%2Bb%3Aoauth", "label": "Provider", "detail": "浏览器登录",
                  "kind": "flow", "status": "configured" }
            ],
            "filter": "openai",
            "focusIds": [
                "openai:llm-pi-ai:openai:oauth",
                "openai:llm-pi-ai:openai:api-key",
                "a%2Bb%3Allm-pi-ai%3Aa%2Bb%3Aoauth"
            ]
        }
    });
    let mut model = open_at(payload);
    let text = render(&model);
    assert!(
        text.contains("浏览器登录") && text.contains("API key"),
        "the named provider's methods are visible: {text}"
    );
    assert!(
        text.contains("Provider"),
        "the matched row with encoded identity stays visible: {text}"
    );
    assert!(
        !text.contains("OpenAI Codex"),
        "a prefix-colliding provider is not mixed in: {text}"
    );
    assert!(
        !text.contains("zhipu"),
        "unmatched rows stay hidden: {text}"
    );
    assert_eq!(
        model.login().unwrap().cursor.cursor(),
        0,
        "cursor sits on the first hit"
    );
    let actions = handle_login_key(&key(KeyCode::Enter), &mut model);
    assert_eq!(
        actions[0].row_id.as_deref(),
        Some("openai:llm-pi-ai:openai:oauth"),
        "Enter returns the named provider's first method"
    );

    // 编辑搜索（退格）：命中集让位给常规子串过滤，同前缀 provider 也按搜索
    // 自然出现（用户显式浏览全部）。
    assert!(handle_login_key(&key(KeyCode::Char('/')), &mut model).is_empty());
    assert!(handle_login_key(&key(KeyCode::Backspace), &mut model).is_empty());
    let text = render(&model);
    assert!(
        text.contains("OpenAI Codex"),
        "editing the search browses all matching rows: {text}"
    );
    assert!(
        !text.contains("zhipu"),
        "the typed search still filters: {text}"
    );

    // 清空搜索：完整行表回来（含先前隐藏的 zhipu）；原选中的 openai:oauth
    // 仍可见，光标按行身份留在它上面。
    assert!(handle_login_key(&key(KeyCode::Esc), &mut model).is_empty());
    assert_eq!(model.login().unwrap().filter.text(), "");
    assert!(!model.login().unwrap().filter_focused);
    assert!(
        model.login_open(),
        "clearing the search never closes the panel"
    );
    let text = render(&model);
    assert!(
        text.contains("zhipu") && text.contains("OpenAI Codex") && text.contains("Provider"),
        "clearing the search restores the full list: {text}"
    );
    assert_eq!(
        model.login().unwrap().cursor.cursor(),
        1,
        "clearing keeps the still-visible row identity"
    );
    let actions = handle_login_key(&key(KeyCode::Enter), &mut model);
    assert_eq!(
        actions[0].row_id.as_deref(),
        Some("openai:llm-pi-ai:openai:oauth"),
        "Enter after clearing keeps the selected row, not the full-list first row"
    );
}

#[test]
fn status_column_marks_ready_and_unknown_and_names_not_enabled() {
    let payload = json!({
        "revision": 1,
        "phase": "listing",
        "list": {
            "rows": [
                { "id": "a", "label": "AccountIn", "kind": "account", "status": "signed-in" },
                { "id": "b", "label": "AccountOut", "kind": "account", "status": "signed-out" },
                { "id": "c", "label": "KeySet", "kind": "reference", "status": "configured" },
                { "id": "d", "label": "KeyUnset", "kind": "reference", "status": "not-configured" },
                { "id": "e", "label": "KeyOff", "kind": "flow", "status": "configured-not-enabled" },
                { "id": "f", "label": "KeyUnknown", "kind": "flow", "status": "unknown" }
            ],
            "filter": ""
        }
    });
    let model = open_at(payload);
    let text = render(&model);
    let line_of = |label: &str| -> String {
        text.lines()
            .find(|line| line.contains(label))
            .unwrap_or_else(|| panic!("row {label} rendered: {text}"))
            .to_string()
    };
    // 已登录 / 已配置 → ✓（本机凭据事实，不是远端验证）。
    for label in ["AccountIn", "KeySet"] {
        assert!(
            line_of(label).contains('✓'),
            "{label} carries the ready mark: {}",
            line_of(label)
        );
    }
    // 未登录 / 未配置 → 不写字样（也不假装成 ✓ 或 ?）。
    for label in ["AccountOut", "KeyUnset"] {
        let line = line_of(label);
        assert!(
            !line.contains('✓') && !line.contains('?') && !line.contains("未启用"),
            "{label} stays unmarked: {line}"
        );
        assert_eq!(line.trim_end(), format!("    {label}"), "no status text");
    }
    // 已配置未启用 → 如实写「未启用」，不冒充成功。
    assert!(line_of("KeyOff").contains("未启用"));
    assert!(!line_of("KeyOff").contains('✓'));
    // 未知 → ?（不用文字冒充未配置），列表尾部给一行图例。
    assert_eq!(
        line_of("KeyUnknown").matches('?').count(),
        1,
        "unknown is one explicit ?: {}",
        line_of("KeyUnknown")
    );
    assert!(text.contains("✓ 已登录/已配置"), "legend for ✓: {text}");
    assert!(text.contains("? 状态未知"), "legend for ?: {text}");
    // 三列对齐：同一状态列的所有行右缘同宽（名称列 10 + 方式列 0 + 状态列 6）。
    for label in [
        "AccountIn",
        "AccountOut",
        "KeySet",
        "KeyUnset",
        "KeyOff",
        "KeyUnknown",
    ] {
        assert_eq!(
            UnicodeWidthStr::width(line_of(label).as_str()),
            22,
            "{label} row ends at the same column: {}",
            line_of(label)
        );
    }
    let ready_column = |line: String| line.chars().position(|c| c == '✓');
    assert_eq!(
        ready_column(line_of("AccountIn")),
        ready_column(line_of("KeySet")),
        "ready marks share one column"
    );
    assert!(
        !text.contains('·'),
        "no middle-dot separators anywhere in the listing: {text}"
    );
}

#[test]
fn table_columns_align_for_cjk_and_emoji_and_narrow_widths_keep_name_and_marker() {
    let payload = json!({
        "revision": 1,
        "phase": "listing",
        "list": {
            "rows": [
                { "id": "a", "label": "DeepSeek", "detail": "浏览器登录", "kind": "flow",
                  "status": "configured" },
                { "id": "b", "label": "智谱清言", "detail": "API key", "kind": "flow",
                  "status": "not-configured" },
                { "id": "c", "label": "Gemini🚀", "detail": "浏览器登录", "kind": "account",
                  "status": "unknown" },
                { "id": "d", "label": "Cloudflare AI Gateway",
                  "detail": "AWS credentials or bearer token", "kind": "flow",
                  "status": "not-configured" }
            ],
            "filter": ""
        }
    });
    let model = open_at(payload);
    let modal = model.login().unwrap();
    let rows_of = |lines: &[ratatui::text::Line<'_>]| -> Vec<String> {
        lines
            .iter()
            .map(|line| line.to_string())
            .filter(|line| {
                ["DeepSeek", "智谱清言", "Gemini", "Cloudflare"]
                    .iter()
                    .any(|label| line.contains(label))
            })
            .collect()
    };

    // 宽幅：名称列取全量名宽、方式列取内容宽，所有行同宽且
    // 状态标记右缘对齐。
    let wide_lines = modal.render_lines_width(Some(76));
    let wide = rows_of(&wide_lines);
    assert_eq!(wide.len(), 4, "four rows: {wide:?}");
    for row in &wide {
        let width = UnicodeWidthStr::width(row.as_str());
        if row.contains('▎') {
            assert_eq!(width, 76, "focused row fills the panel width: {row}");
        } else {
            assert_eq!(width, 61, "wide rows share one table width: {row}");
        }
    }
    // The focused row paints the shared full-width band; the table columns
    // themselves keep the same 61-column geometry before the trailing fill.
    let selected = wide_lines
        .iter()
        .find(|line| line.to_string().contains('▎'))
        .expect("focused login row");
    assert_eq!(selected.width(), 76, "focus band fills the panel width");
    assert_eq!(
        selected.style.bg,
        Some(dsh_build_tui::theme::selection_row_bg())
    );
    assert!(
        wide[0].trim_end().ends_with('✓'),
        "ready mark sits at the right edge"
    );
    assert!(
        wide[2].trim_end().ends_with('?'),
        "unknown mark sits at the right edge"
    );
    assert!(wide[1].contains("智谱清言") && wide[2].contains("Gemini🚀"));
    assert!(
        wide.iter().all(|row| !row.contains('·')),
        "spacing, not middle dots: {wide:?}"
    );

    // 窄屏：名称列最多占 2/5，方式列缩到下限；名称与状态标记仍在同一行。
    let narrow = rows_of(&modal.render_lines_width(Some(30)));
    for row in &narrow {
        assert_eq!(
            UnicodeWidthStr::width(row.as_str()),
            30,
            "narrow rows fit the budget exactly: {row}"
        );
    }
    assert!(
        narrow[0].ends_with('✓') && narrow[0].contains("DeepSeek"),
        "ready mark stays on the name line: {}",
        narrow[0]
    );
    assert!(
        narrow[3].contains("Cloudflare…"),
        "long names truncate with an ellipsis: {}",
        narrow[3]
    );
    assert!(
        narrow[0].contains("浏览器登…"),
        "method truncates before the status column: {}",
        narrow[0]
    );
    assert!(
        narrow[2].ends_with('?'),
        "unknown stays visible when narrow"
    );

    // 更窄：方式列整列让位，空出的宽度还给名称；名称 + 状态标记仍然可辨。
    let tight = rows_of(&modal.render_lines_width(Some(18)));
    assert!(
        tight.iter().all(|row| !row.contains("浏览器")),
        "method column yields on very narrow widths: {tight:?}"
    );
    assert!(
        tight[0].contains("DeepSeek") && tight[0].ends_with('✓'),
        "name and ready mark survive the narrowest width: {}",
        tight[0]
    );
    for row in &tight {
        assert_eq!(
            UnicodeWidthStr::width(row.as_str()),
            18,
            "tight rows use the whole budget: {row}"
        );
    }
}

#[test]
fn listing_refresh_keeps_the_selected_row_and_clamps_when_it_disappears() {
    // 全量快照重推（含 TS 侧重新排序）不能把光标悄悄挪到另一行。
    let v1 = json!({
        "revision": 1,
        "phase": "listing",
        "list": {
            "rows": [
                { "id": "a", "label": "Alpha", "kind": "flow", "status": "not-configured" },
                { "id": "b", "label": "Beta", "kind": "flow", "status": "not-configured" },
                { "id": "c", "label": "Gamma", "kind": "flow", "status": "not-configured" }
            ],
            "filter": ""
        }
    });
    let mut model = open_at(v1);
    assert!(handle_login_key(&key(KeyCode::Down), &mut model).is_empty());
    assert_eq!(model.login().unwrap().cursor.cursor(), 1, "cursor on beta");
    let v2 = json!({
        "revision": 2,
        "phase": "listing",
        "list": {
            "rows": [
                { "id": "b", "label": "Beta", "kind": "flow", "status": "configured" },
                { "id": "a", "label": "Alpha", "kind": "flow", "status": "not-configured" },
                { "id": "c", "label": "Gamma", "kind": "flow", "status": "not-configured" }
            ],
            "filter": ""
        }
    });
    model.apply(&control(kind::LOGIN_ATTEMPT, v2));
    assert_eq!(
        model.login().unwrap().cursor.cursor(),
        0,
        "the cursor follows beta to its new index"
    );
    let actions = handle_login_key(&key(KeyCode::Enter), &mut model);
    assert_eq!(
        actions[0].row_id.as_deref(),
        Some("b"),
        "Enter still picks beta"
    );

    // 选中的行从快照里消失 → 光标夹回可见范围，不越界。
    let v3 = json!({
        "revision": 3,
        "phase": "listing",
        "list": {
            "rows": [
                { "id": "a", "label": "Alpha", "kind": "flow", "status": "not-configured" },
                { "id": "c", "label": "Gamma", "kind": "flow", "status": "not-configured" }
            ],
            "filter": ""
        }
    });
    model.apply(&control(kind::LOGIN_ATTEMPT, v3));
    assert_eq!(
        model.login().unwrap().cursor.cursor(),
        0,
        "cursor clamped back"
    );
    let actions = handle_login_key(&key(KeyCode::Enter), &mut model);
    assert_eq!(
        actions[0].row_id.as_deref(),
        Some("a"),
        "Enter selects the visible row under the cursor"
    );
}

// 掩码输入（secret）：逐字符 • 渲染、零明文、一次上行、提交后清空

#[test]
fn secret_input_masks_render_and_answers_plaintext_once() {
    let mut model = open_at(secret_prompt_payload(6));
    for c in ['a', 'b', '9'] {
        assert!(handle_login_key(&key(KeyCode::Char(c)), &mut model).is_empty());
    }
    let text = render(&model);
    assert_eq!(
        text.matches('•').count(),
        3,
        "one bullet per typed char: {text}"
    );
    assert!(
        !text.contains("ab9"),
        "render never shows the plaintext or its suffix: {text}"
    );
    // Enter：恰好一个 login-answer，value = 明文；缓冲立即清空（再渲染为
    // 空 —— 零 • 残留）；浮层保持打开等下一帧（宿主推新相位或结算帧）。
    let actions = handle_login_key(&key(KeyCode::Enter), &mut model);
    assert_eq!(actions.len(), 1, "Enter emits exactly one action");
    assert_eq!(actions[0].r#type, "login-answer");
    assert_eq!(
        actions[0].value.as_deref(),
        Some("ab9"),
        "plaintext rides login-answer"
    );
    assert_eq!(actions[0].revision, Some(6));
    assert!(
        model.login_open(),
        "overlay stays open until the settled frame"
    );
    assert!(
        !render(&model).contains('•'),
        "buffer cleared right after submit: {}",
        render(&model)
    );
}

#[test]
fn secret_multibyte_input_masks_unicode_scalars_and_answers_losslessly() {
    // The ZWJ emoji has three scalars: neither UTF-8 bytes nor grapheme width
    // is the mask length. These characters do not occur in the modal chrome.
    let secret = "密鑰𠮷🧪👩\u{200d}🔬";
    assert_eq!(secret.chars().count(), 7);
    assert_ne!(secret.len(), secret.chars().count());
    for paste in [false, true] {
        let mut model = open_at(secret_prompt_payload(6));
        if paste {
            let mut textarea = TextArea::new();
            handle_paste(secret, &mut textarea, &mut model);
            assert!(textarea.text().is_empty());
        } else {
            for c in secret.chars() {
                assert!(handle_login_key(&key(KeyCode::Char(c)), &mut model).is_empty());
            }
        }
        let text = render(&model);
        assert_eq!(
            text.matches('•').count(),
            secret.chars().count(),
            "one bullet per Unicode scalar (paste={paste})"
        );
        for c in secret.chars() {
            assert!(
                !text.contains(c),
                "no input scalar reaches the render (paste={paste})"
            );
        }
        let actions = handle_login_key(&key(KeyCode::Enter), &mut model);
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].r#type, "login-answer");
        assert_eq!(actions[0].value.as_deref(), Some(secret));
        assert_eq!(actions[0].revision, Some(6));
        assert!(model.login().unwrap().input.is_empty());
        assert!(!render(&model).contains('•'));
    }
}

#[test]
fn masks_input_is_true_only_for_prompting_secret() {
    let model = open_at(secret_prompt_payload(6));
    let secret = model.login().unwrap();
    assert!(
        secret.masks_input(),
        "even an empty secret buffer is masked"
    );
    for phase in [
        LoginPhase::Listing,
        LoginPhase::WaitingBrowser,
        LoginPhase::Completing,
        LoginPhase::Settled,
    ] {
        // Keep the secret prompt attached to prove the phase check itself;
        // a settled snapshot can leave that prompt until the modal is dropped.
        let mut modal = secret.clone();
        modal.phase = phase;
        assert!(
            !modal.masks_input(),
            "a retained secret prompt must not mask outside prompting"
        );
    }
    for payload in [
        listing_payload(6),
        text_prompt_payload(6),
        select_prompt_payload(6),
        waiting_payload(6),
        json!({ "revision": 6, "phase": "prompting" }),
    ] {
        let model = open_at(payload);
        assert!(
            !model.login().unwrap().masks_input(),
            "non-secret or absent prompt is not masked"
        );
    }
}

#[test]
fn secret_never_reaches_the_debug_face_either() {
    // 掩码不变量只保证渲染面；`{:?}` 是第二条泄漏面。手写 Debug 必须只打印
    // 字符数 —— 派生 Debug 会让这条断言红（mutation 实证：把
    // `impl Debug for LoginModal` 换回 `#[derive(Debug)]`，`input_chars`
    // 消失且明文出现）。
    let mut model = open_at(secret_prompt_payload(6));
    for c in ['s', 'k', '-', 'x', '9'] {
        handle_login_key(&key(KeyCode::Char(c)), &mut model);
    }
    let debug = format!("{:?}", model.login().expect("modal open"));
    assert!(
        !debug.contains("sk-x9"),
        "debug face must never carry the secret: {debug}"
    );
    assert!(
        debug.contains("input_chars: 5"),
        "debug face reports the masked length instead: {debug}"
    );
}

#[test]
fn secret_reject_clears_the_buffer_before_cancelling() {
    let mut model = open_at(secret_prompt_payload(6));
    for c in ['s', 'k'] {
        handle_login_key(&key(KeyCode::Char(c)), &mut model);
    }
    let actions = handle_login_key(&key(KeyCode::Esc), &mut model);
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].r#type, "login-cancel");
    assert!(
        !render(&model).contains('•'),
        "reject leaves no plaintext/mask residue: {}",
        render(&model)
    );
    assert!(model.login_open(), "settled frame owns the close");
}

// prompting(text)：空输入 Enter 不产生 action

#[test]
fn empty_text_enter_emits_nothing() {
    let mut model = open_at(text_prompt_payload(6));
    assert!(
        handle_login_key(&key(KeyCode::Enter), &mut model).is_empty(),
        "empty input never submits"
    );
    // 输入后退格清空，再 Enter 仍然零 action。
    handle_login_key(&key(KeyCode::Char('x')), &mut model);
    handle_login_key(&key(KeyCode::Backspace), &mut model);
    assert!(handle_login_key(&key(KeyCode::Enter), &mut model).is_empty());
    // 非空 Enter 正常提交（对照组）。
    handle_login_key(&key(KeyCode::Char('n')), &mut model);
    let actions = handle_login_key(&key(KeyCode::Enter), &mut model);
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].r#type, "login-answer");
    assert_eq!(actions[0].value.as_deref(), Some("n"));
}

// prompting(select)：Enter 回 option.id（不是 label）

#[test]
fn select_prompt_answers_the_option_id() {
    let mut model = open_at(select_prompt_payload(6));
    // 选项列表上下到端停住（不环回）。
    assert!(handle_login_key(&key(KeyCode::Up), &mut model).is_empty());
    assert_eq!(model.login().unwrap().option_cursor, 0);
    assert!(handle_login_key(&key(KeyCode::Down), &mut model).is_empty());
    assert!(handle_login_key(&key(KeyCode::Down), &mut model).is_empty());
    assert_eq!(model.login().unwrap().option_cursor, 1);
    assert!(handle_login_key(&key(KeyCode::Up), &mut model).is_empty());
    assert_eq!(model.login().unwrap().option_cursor, 0);
    assert!(handle_login_key(&key(KeyCode::Down), &mut model).is_empty());
    let actions = handle_login_key(&key(KeyCode::Enter), &mut model);
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].r#type, "login-answer");
    assert_eq!(
        actions[0].value.as_deref(),
        Some("b-id"),
        "answers option.id"
    );
    assert_ne!(actions[0].value.as_deref(), Some("方法乙"));
}

// waiting_browser：Esc / Ctrl+C 各恰好一个 login-cancel；c 复制 url+code

#[test]
fn waiting_browser_esc_and_ctrl_c_each_cancel_exactly_once() {
    let mut model = open_at(waiting_payload(7));
    let esc = handle_login_key(&key(KeyCode::Esc), &mut model);
    assert_eq!(esc.len(), 1, "Esc emits exactly one cancel");
    assert_eq!(esc[0].r#type, "login-cancel");
    assert_eq!(esc[0].revision, Some(7));
    let ctrl_c = handle_login_key(&ctrl('c'), &mut model);
    assert_eq!(ctrl_c.len(), 1, "Ctrl+C emits exactly one cancel");
    assert_eq!(ctrl_c[0].r#type, "login-cancel");
    // 都不退出进程、不关层 —— 结算帧（settled/closed）才关层。
    assert!(model.login_open());
    // settled 帧到达 → 关层（合同 §1 不变量 4）。
    model.apply(&control(
        kind::LOGIN_ATTEMPT,
        json!({
            "revision": 8, "phase": "closed",
            "settled": { "outcome": "cancelled", "message": "已取消", "tone": "neutral" }
        }),
    ));
    assert!(!model.login_open(), "settled frame closes the overlay");
}

#[test]
fn waiting_browser_c_copies_url_with_code_never_secret() {
    let mut model = open_at(waiting_payload(7));
    let actions = handle_login_key(&key(KeyCode::Char('c')), &mut model);
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].r#type, "copy");
    let text = actions[0].text.as_deref().expect("copy carries text");
    assert!(
        text.contains("https://example.com/authorize"),
        "url copied: {text}"
    );
    assert!(
        text.contains("WDJB-MJHT"),
        "device code copied along: {text}"
    );
}

// completing：Esc / Ctrl+C 仍 emit login-cancel

#[test]
fn completing_still_cancels() {
    let mut model = open_at(json!({
        "revision": 9, "phase": "completing",
        "completing": { "canCancel": true, "message": "正在完成登录" }
    }));
    for k in [key(KeyCode::Esc), ctrl('c')] {
        let actions = handle_login_key(&k, &mut model);
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].r#type, "login-cancel");
    }
    assert!(
        model.login_open(),
        "cancelling completing waits for the settle"
    );
}

// stale revision：过期帧整帧丢弃（内容与相位都不变、不开新层）

#[test]
fn stale_revision_frame_is_dropped_whole() {
    let mut model = open_listing(5);
    // 旧 revision+ 不同相位/内容：整帧丢弃 —— 相位与内容都不变。
    model.apply(&control(
        kind::LOGIN_ATTEMPT,
        json!({ "revision": 3, "phase": "prompting",
                "prompt": { "kind": "secret", "message": "过期帧不该生效" } }),
    ));
    let modal = model.login().expect("modal stays open");
    assert_eq!(modal.phase, LoginPhase::Listing, "phase unchanged");
    assert_eq!(modal.rows.len(), 2, "rows unchanged");
    assert_eq!(modal.revision, Some(5), "revision unchanged");
    // 相等 revision（重复帧）同样丢弃：同 revision 换相位/换内容不生效
    // （合同 §2：revision <= 当前 → 整帧丢弃）。
    model.apply(&control(
        kind::LOGIN_ATTEMPT,
        json!({ "revision": 5, "phase": "prompting",
                "prompt": { "kind": "secret", "message": "重复帧不该生效" } }),
    ));
    let modal = model.login().expect("modal stays open");
    assert_eq!(
        modal.phase,
        LoginPhase::Listing,
        "duplicate revision dropped"
    );
    assert_eq!(modal.rows.len(), 2, "duplicate revision changed nothing");
    // 更新 revision正常就地刷新。
    model.apply(&control(kind::LOGIN_ATTEMPT, secret_prompt_payload(6)));
    assert_eq!(model.login().unwrap().phase, LoginPhase::Prompting);
}

#[test]
fn unknown_phase_frame_does_not_advance_the_revision_watermark() {
    // 回归：未知/缺失相位的帧必须**整帧忽略**，尤其不得推进
    // revision 水位 —— 否则一帧畸形载荷会把水位抬到未来，随后合法的较低
    // revision 帧全部被当过期丢掉（用户看到的是「浮层再也不更新」）。
    let mut model = open_listing(5);
    for bad in [
        json!({ "revision": 100, "phase": "wat" }),
        json!({ "revision": 101 }),
    ] {
        model.apply(&control(kind::LOGIN_ATTEMPT, bad));
        let modal = model.login().expect("modal stays open");
        assert_eq!(modal.phase, LoginPhase::Listing, "外观必须不变");
        assert_eq!(modal.revision, Some(5), "水位不得被畸形帧推进");
    }
    // 水位没被污染：合法 rev6 仍然生效。
    model.apply(&control(kind::LOGIN_ATTEMPT, secret_prompt_payload(6)));
    let modal = model.login().expect("modal stays open");
    assert_eq!(modal.phase, LoginPhase::Prompting, "合法帧仍被接受");
    assert_eq!(modal.revision, Some(6));
}

// listing 本地过滤：显式进入、输入即过滤、↑↓ 转入列表、Enter 直接选

/// 过滤体验用的三行载荷：前两行同名 label（Acme），便于验证「输入实时过滤
/// → 直接 ↑/↓ 选目标」，第三行用于验证清空后完整行表回来。
fn filter_payload(revision: u32) -> serde_json::Value {
    json!({
        "revision": revision,
        "phase": "listing",
        "title": "登录",
        "list": {
            "rows": [
                { "id": "acme:oauth", "label": "Acme", "detail": "浏览器登录",
                  "kind": "flow", "status": "configured" },
                { "id": "acme:api-key", "label": "Acme", "detail": "API key",
                  "kind": "flow", "status": "configured" },
                { "id": "zhipu:oauth", "label": "zhipu", "detail": "浏览器登录",
                  "kind": "flow", "status": "not-configured" }
            ],
            "filter": ""
        }
    })
}

#[test]
fn listing_filters_locally_as_soon_as_typing_starts() {
    let mut model = open_listing(5);
    for c in ['o', 'p', 'e'] {
        assert!(handle_login_key(&key(KeyCode::Char(c)), &mut model).is_empty());
    }
    assert_eq!(model.login().unwrap().filter.text(), "ope");
    assert_eq!(model.login().unwrap().visible_row_count(), 1);
    assert_eq!(model.login().unwrap().cursor.cursor(), 0);
    // 过滤行里 Enter 就是登录：不再先「提交搜索」再按一次。
    let actions = handle_login_key(&key(KeyCode::Enter), &mut model);
    assert_eq!(actions.len(), 1, "Enter emits exactly one action");
    assert_eq!(actions[0].r#type, "login-select");
    assert_eq!(actions[0].row_id.as_deref(), Some("openrouter"));
    assert_eq!(actions[0].revision, Some(5));
}

#[test]
fn filter_arrows_enter_the_matches_and_leave_the_input_focus() {
    let mut model = open_at(filter_payload(9));
    // `i` 也能进入过滤行（与 `/` 同义）。
    assert!(handle_login_key(&key(KeyCode::Char('/')), &mut model).is_empty());
    assert!(model.login().unwrap().filter_focused);
    for c in ['a', 'c'] {
        assert!(handle_login_key(&key(KeyCode::Char(c)), &mut model).is_empty());
    }
    assert_eq!(model.login().unwrap().filter.text(), "ac");
    assert_eq!(model.login().unwrap().visible_row_count(), 2);
    assert_eq!(model.login().unwrap().cursor.cursor(), 0);

    // ↓ 直接转入匹配结果：定位到**首项**，输入焦点退出、过滤词保留。
    assert!(handle_login_key(&key(KeyCode::Down), &mut model).is_empty());
    assert_eq!(model.login().unwrap().cursor.cursor(), 0);
    assert_eq!(
        model.login().unwrap().filter.text(),
        "ac",
        "the search word survives leaving the input"
    );
    assert!(
        !model.login().unwrap().filter_focused,
        "the arrow hands the keyboard back to the list"
    );
    assert!(model.login_open(), "leaving the input keeps the panel open");

    // 之后就是普通列表导航（不会弹回输入行）。
    assert!(handle_login_key(&key(KeyCode::Up), &mut model).is_empty());
    assert_eq!(model.login().unwrap().cursor.cursor(), 0);
    assert!(!model.login().unwrap().filter_focused);
    assert_eq!(model.login().unwrap().filter.text(), "ac");

    // 再按 `/` 回到过滤行编辑：过滤词仍在，继续输入即时收窄。
    assert!(handle_login_key(&key(KeyCode::Char('/')), &mut model).is_empty());
    assert!(model.login().unwrap().filter_focused);
    assert_eq!(model.login().unwrap().filter.text(), "ac");
    assert!(handle_login_key(&key(KeyCode::Char('m')), &mut model).is_empty());
    assert_eq!(model.login().unwrap().filter.text(), "acm");
    assert_eq!(model.login().unwrap().visible_row_count(), 2);

    // Ctrl+N 与 ↓ 同义（转入列表并定位首项），Ctrl+P 是列表里的上移。
    assert!(handle_login_key(&ctrl('n'), &mut model).is_empty());
    assert!(!model.login().unwrap().filter_focused);
    assert_eq!(model.login().unwrap().cursor.cursor(), 0);
    assert!(handle_login_key(&ctrl('p'), &mut model).is_empty());
    assert_eq!(model.login().unwrap().cursor.cursor(), 0);
    assert_eq!(model.login().unwrap().filter.text(), "acm");

    // ↑ 从过滤行转入列表并定位到**末项**（与 ↓ 的首项相对）。
    assert!(handle_login_key(&key(KeyCode::Char('/')), &mut model).is_empty());
    assert!(handle_login_key(&key(KeyCode::Up), &mut model).is_empty());
    assert!(!model.login().unwrap().filter_focused);
    assert_eq!(
        model.login().unwrap().cursor.cursor(),
        1,
        "up enters the list at the last match"
    );
    assert_eq!(model.login().unwrap().filter.text(), "acm");

    // Enter 选中高亮行的准确 id + 当前 revision（不是过滤前的首行）。
    assert!(handle_login_key(&key(KeyCode::Down), &mut model).is_empty());
    let actions = handle_login_key(&key(KeyCode::Enter), &mut model);
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].r#type, "login-select");
    assert_eq!(
        actions[0].row_id.as_deref(),
        Some("acme:api-key"),
        "Enter answers the highlighted match, not the first row of the full list"
    );
    assert_eq!(actions[0].revision, Some(9));
}

#[test]
fn filter_edit_from_deep_in_the_list_returns_to_the_first_match() {
    let mut model = open_at(filter_payload(11));
    // 光标先移到列表深处（zhipu：第三条）。
    assert!(handle_login_key(&key(KeyCode::Down), &mut model).is_empty());
    assert!(handle_login_key(&key(KeyCode::Down), &mut model).is_empty());
    assert_eq!(model.login().unwrap().cursor.cursor(), 2);

    // 进入过滤行本身不动光标；一开始输入，光标必须回到第一条匹配 —— 否则
    // 旧索引会把 Enter 落到用户没看的行上（这里会错选 acme:api-key）。
    assert!(handle_login_key(&key(KeyCode::Char('/')), &mut model).is_empty());
    assert_eq!(model.login().unwrap().cursor.cursor(), 2);
    assert!(handle_login_key(&key(KeyCode::Char('c')), &mut model).is_empty());
    assert_eq!(model.login().unwrap().filter.text(), "c");
    assert_eq!(model.login().unwrap().visible_row_count(), 2);
    assert_eq!(
        model.login().unwrap().cursor.cursor(),
        0,
        "typing re-anchors the cursor on the first match"
    );
    let actions = handle_login_key(&key(KeyCode::Enter), &mut model);
    assert_eq!(actions.len(), 1);
    assert_eq!(
        actions[0].row_id.as_deref(),
        Some("acme:oauth"),
        "Enter picks the first match, not the row under the old index"
    );
    assert_eq!(actions[0].revision, Some(11));

    // 退格也是改词：结果集换回全表，原选中行仍可见所以保留身份（仍是
    // acme:oauth，恰好也是首项）。
    assert!(handle_login_key(&key(KeyCode::Backspace), &mut model).is_empty());
    assert_eq!(model.login().unwrap().filter.text(), "");
    assert_eq!(model.login().unwrap().visible_row_count(), 3);
    assert_eq!(model.login().unwrap().cursor.cursor(), 0);
    let actions = handle_login_key(&key(KeyCode::Enter), &mut model);
    assert_eq!(actions[0].row_id.as_deref(), Some("acme:oauth"));

    // 先转入列表（下键定位首项），再回过滤行退格：原选中行仍可见。
    assert!(handle_login_key(&key(KeyCode::Char('c')), &mut model).is_empty());
    assert!(handle_login_key(&key(KeyCode::Down), &mut model).is_empty());
    assert!(!model.login().unwrap().filter_focused);
    assert_eq!(model.login().unwrap().cursor.cursor(), 0);
    assert!(handle_login_key(&key(KeyCode::Char('/')), &mut model).is_empty());
    assert!(model.login().unwrap().filter_focused);
    assert_eq!(
        model.login().unwrap().cursor.cursor(),
        0,
        "re-entry keeps the cursor"
    );
    assert!(handle_login_key(&key(KeyCode::Backspace), &mut model).is_empty());
    assert_eq!(model.login().unwrap().filter.text(), "");
    assert_eq!(
        model.login().unwrap().cursor.cursor(),
        0,
        "backspace keeps the still-visible row identity"
    );
    let actions = handle_login_key(&key(KeyCode::Enter), &mut model);
    assert_eq!(actions[0].row_id.as_deref(), Some("acme:oauth"));
}

#[test]
fn filter_with_no_matches_enter_is_a_silent_no_op() {
    let mut model = open_listing(5);
    // 从列表第二行开始过滤，确认零结果也不会沿用旧索引。
    assert!(handle_login_key(&key(KeyCode::Down), &mut model).is_empty());
    assert_eq!(model.login().unwrap().cursor.cursor(), 1);
    assert!(handle_login_key(&key(KeyCode::Char('/')), &mut model).is_empty());
    for c in ['z', 'z', 'z'] {
        assert!(handle_login_key(&key(KeyCode::Char(c)), &mut model).is_empty());
    }
    assert_eq!(model.login().unwrap().visible_row_count(), 0);
    assert_eq!(model.login().unwrap().cursor.cursor(), 0);
    // 零结果 Enter：无动作、不产生错误对象、不关面板、编辑态保留。
    let actions = handle_login_key(&key(KeyCode::Enter), &mut model);
    assert!(actions.is_empty(), "no row to select, no action emitted");
    assert!(model.login_open());
    assert!(!model.login().unwrap().closed);
    assert_eq!(model.login().unwrap().filter.text(), "zzz");
    assert!(model.login().unwrap().filter_focused);
    // ↑↓ 在零结果的过滤行里只交回列表：不 panic、不误选、过滤词保留。
    assert!(handle_login_key(&key(KeyCode::Down), &mut model).is_empty());
    assert!(!model.login().unwrap().filter_focused);
    assert_eq!(model.login().unwrap().cursor.cursor(), 0);
    assert_eq!(model.login().unwrap().filter.text(), "zzz");
    assert_eq!(model.login().unwrap().visible_row_count(), 0);
    assert!(
        handle_login_key(&key(KeyCode::Enter), &mut model).is_empty(),
        "zero matches stay a no-op in the list too"
    );
    assert!(model.login_open());
    // 提示文案也是中性的空状态，而不是错误。
    let text = render(&model);
    assert!(
        text.contains("没有可登录的目标"),
        "zero matches show the neutral empty hint: {text}"
    );
}

#[test]
fn filter_edits_middle_characters_and_pastes_safely() {
    let mut model = open_at(filter_payload(20));
    assert!(handle_login_key(&key(KeyCode::Char('/')), &mut model).is_empty());
    for c in "acme".chars() {
        assert!(handle_login_key(&key(KeyCode::Char(c)), &mut model).is_empty());
    }
    assert_eq!(model.login().unwrap().filter.text(), "acme");
    assert_eq!(model.login().unwrap().visible_row_count(), 2);

    // 左右移动查询光标后可在中间插入字符（不是只能追加）。
    assert!(handle_login_key(&key(KeyCode::Left), &mut model).is_empty());
    assert!(handle_login_key(&key(KeyCode::Left), &mut model).is_empty());
    assert!(handle_login_key(&key(KeyCode::Char('x')), &mut model).is_empty());
    assert_eq!(model.login().unwrap().filter.text(), "acxme");
    assert_eq!(model.login().unwrap().visible_row_count(), 0);
    let text = render(&model);
    assert!(
        text.contains("过滤：acx▌me"),
        "the cursor is drawn at its real middle position: {text}"
    );

    // Backspace 只删光标前一个字符；Delete 只删光标处字符。
    assert!(handle_login_key(&key(KeyCode::Backspace), &mut model).is_empty());
    assert_eq!(model.login().unwrap().filter.text(), "acme");
    assert_eq!(model.login().unwrap().visible_row_count(), 2);
    assert!(handle_login_key(&key(KeyCode::Home), &mut model).is_empty());
    assert!(handle_login_key(&key(KeyCode::Delete), &mut model).is_empty());
    assert_eq!(model.login().unwrap().filter.text(), "cme");
    let text = render(&model);
    assert!(text.contains("过滤：▌cme"), "{text}");

    // 安全粘贴：插到查询光标处、换行/控制字符丢弃、绝不上溢 composer。
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    textarea.set_text("draft");
    handle_paste("A\nC", &mut textarea, &mut model);
    assert_eq!(textarea.text(), "draft", "paste never reaches the composer");
    let filter = model.login().unwrap().filter.text().to_string();
    assert_eq!(filter, "ACcme");
    assert!(
        !filter.chars().any(char::is_control),
        "pasted text is single-line: {filter:?}"
    );
    assert!(model.login().unwrap().filter_focused);
    assert!(drain_types(&shared).is_empty());
}

#[test]
fn filter_change_keeps_the_still_visible_row_identity() {
    let mut model = open_at(filter_payload(21));
    // 选 acme:api-key（过滤结果第二行），再进查询输入 "ac"：两行都还可见，
    // 光标应跟着同一行，而不是回到首项。
    assert!(handle_login_key(&key(KeyCode::Down), &mut model).is_empty());
    assert_eq!(model.login().unwrap().cursor.cursor(), 1);
    assert!(handle_login_key(&key(KeyCode::Char('/')), &mut model).is_empty());
    assert!(handle_login_key(&key(KeyCode::Char('a')), &mut model).is_empty());
    assert!(handle_login_key(&key(KeyCode::Char('c')), &mut model).is_empty());
    assert_eq!(model.login().unwrap().visible_row_count(), 2);
    assert_eq!(
        model.login().unwrap().cursor.cursor(),
        1,
        "the visible row identity survives the filter change"
    );
    let actions = handle_login_key(&key(KeyCode::Enter), &mut model);
    assert_eq!(
        actions[0].row_id.as_deref(),
        Some("acme:api-key"),
        "Enter answers the same row the user had selected"
    );
}

#[test]
fn listing_ctrl_home_end_jump_and_bare_letters_search() {
    let mut model = open_at(long_listing_payload(1, 24));
    for _ in 0..5 {
        handle_login_key(&key(KeyCode::Down), &mut model);
    }
    handle_login_key(
        &KeyEvent::new(KeyCode::Home, KeyModifiers::CONTROL),
        &mut model,
    );
    assert_eq!(model.login().unwrap().cursor.cursor(), 0);
    handle_login_key(&key(KeyCode::Up), &mut model);
    assert_eq!(model.login().unwrap().cursor.cursor(), 0);
    handle_login_key(
        &KeyEvent::new(KeyCode::End, KeyModifiers::CONTROL),
        &mut model,
    );
    handle_login_key(&key(KeyCode::Down), &mut model);
    assert_eq!(model.login().unwrap().cursor.cursor(), 23);
    handle_login_key(&key(KeyCode::Char('g')), &mut model);
    assert_eq!(model.login().unwrap().filter.text(), "g");
    assert!(model.login().unwrap().filter_focused);
}

#[test]
fn closing_and_reopening_login_clears_the_temporary_filter() {
    let mut model = open_listing(5);
    assert!(handle_login_key(&key(KeyCode::Char('/')), &mut model).is_empty());
    for c in "open".chars() {
        assert!(handle_login_key(&key(KeyCode::Char(c)), &mut model).is_empty());
    }
    assert_eq!(model.login().unwrap().filter.text(), "open");
    // 首个 Esc 清空查询并回列表，第二个 Esc 才关面板。
    assert!(handle_login_key(&key(KeyCode::Esc), &mut model).is_empty());
    let actions = handle_login_key(&key(KeyCode::Esc), &mut model);
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].r#type, "login-close");
    assert!(!model.login_open());

    model.apply(&control(kind::LOGIN_ATTEMPT, listing_payload(6)));
    let modal = model.login().expect("reopen");
    assert!(
        modal.filter.text().is_empty(),
        "reopen starts with a clean query"
    );
    assert!(!modal.filter_focused);
    assert!(!render(&model).contains("过滤：open"));
}

#[test]
fn filter_esc_clears_the_seeded_search_and_hits_in_one_step() {
    let mut payload = filter_payload(4);
    payload["list"]["filter"] = json!("acme");
    payload["list"]["focusIds"] = json!(["acme:oauth", "acme:api-key"]);
    let mut model = open_at(payload);
    assert_eq!(model.login().unwrap().visible_row_count(), 2);
    assert_eq!(model.login().unwrap().focus_ids.len(), 2);

    // `/` 聚焦后 Esc：清空过滤词与精确命中集、回到列表，一步完成，面板保留。
    assert!(handle_login_key(&key(KeyCode::Char('/')), &mut model).is_empty());
    assert!(handle_login_key(&key(KeyCode::Esc), &mut model).is_empty());
    assert_eq!(model.login().unwrap().filter.text(), "");
    assert!(
        model.login().unwrap().focus_ids.is_empty(),
        "clearing the search also releases the named hit set"
    );
    assert!(!model.login().unwrap().filter_focused);
    assert_eq!(model.login().unwrap().visible_row_count(), 3);
    assert!(model.login_open());

    // 列表里的 Esc 仍关闭浮层（原有可靠语义）—— 清空那一步不会顺手关面板。
    let actions = handle_login_key(&key(KeyCode::Esc), &mut model);
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].r#type, "login-close");
    assert!(!model.login_open());
}

#[test]
fn filter_esc_on_an_empty_search_only_leaves_the_input() {
    let mut model = open_at(filter_payload(12));
    // 光标停在列表深处（第三条 zhipu）再进入过滤行。
    assert!(handle_login_key(&key(KeyCode::Down), &mut model).is_empty());
    assert!(handle_login_key(&key(KeyCode::Down), &mut model).is_empty());
    assert_eq!(model.login().unwrap().cursor.cursor(), 2);
    assert!(handle_login_key(&key(KeyCode::Char('/')), &mut model).is_empty());
    assert!(model.login().unwrap().filter_focused);
    assert!(model.login().unwrap().filter.text().is_empty());

    // 空搜索的 Esc 没有可清的东西：只交回列表，不动选中位置、不发动作。
    assert!(handle_login_key(&key(KeyCode::Esc), &mut model).is_empty());
    assert!(!model.login().unwrap().filter_focused);
    assert!(model.login_open());
    assert_eq!(model.login().unwrap().visible_row_count(), 3);
    assert_eq!(
        model.login().unwrap().cursor.cursor(),
        2,
        "an empty-query Esc keeps the selection where it was"
    );
    let actions = handle_login_key(&key(KeyCode::Enter), &mut model);
    assert_eq!(
        actions[0].row_id.as_deref(),
        Some("zhipu:oauth"),
        "Enter still selects the row under the kept cursor"
    );

    // 精确命中集（`/login <provider>` 的初始可见集）在空查询 Esc 后仍有效：
    // 不被清空，可见集与光标都保持原样。
    let mut named = filter_payload(13);
    named["list"]["focusIds"] = json!(["acme:api-key", "zhipu:oauth"]);
    let mut named_model = open_at(named);
    assert_eq!(named_model.login().unwrap().visible_row_count(), 2);
    assert_eq!(named_model.login().unwrap().focus_ids.len(), 2);
    assert!(handle_login_key(&key(KeyCode::Down), &mut named_model).is_empty());
    assert_eq!(named_model.login().unwrap().cursor.cursor(), 1);
    assert!(handle_login_key(&key(KeyCode::Char('/')), &mut named_model).is_empty());
    assert!(handle_login_key(&key(KeyCode::Esc), &mut named_model).is_empty());
    assert_eq!(
        named_model.login().unwrap().focus_ids.len(),
        2,
        "an empty-query Esc keeps the named hit set"
    );
    assert_eq!(named_model.login().unwrap().visible_row_count(), 2);
    assert_eq!(named_model.login().unwrap().cursor.cursor(), 1);
    let actions = handle_login_key(&key(KeyCode::Enter), &mut named_model);
    assert_eq!(actions[0].row_id.as_deref(), Some("zhipu:oauth"));
}

#[test]
fn filter_row_and_footer_only_advertise_live_filter_keys() {
    let mut model = open_listing(5);
    // Browse：占位行 + 完整操作提示（Enter 登录、Esc 关闭）。
    let browse = render(&model);
    assert!(browse.contains("输入以筛选登录目标"), "{browse}");
    assert!(
        browse.contains("Enter 登录") && browse.contains("Esc 关闭"),
        "browse footer keeps the documented keys: {browse}"
    );

    // 聚焦但还没输入：过滤行只有关键词位 + 光标 + Esc 返回（空查询没有可清
    // 的东西，只交回列表），页脚同样按事实写。
    assert!(handle_login_key(&key(KeyCode::Char('/')), &mut model).is_empty());
    let empty = render(&model);
    assert!(empty.contains("过滤：▌"), "{empty}");
    assert!(
        empty.contains("Esc 返回"),
        "an empty query advertises the factual Esc action: {empty}"
    );
    assert!(!empty.contains("Esc 清空"), "{empty}");
    assert!(
        empty.contains("↑/↓ 选择") && empty.contains("Enter 登录"),
        "footer still documents row selection and Enter: {empty}"
    );

    // 有过滤词：过滤行只留关键词 + 光标 + Esc 清空；提交类指导消失。
    for c in ['o', 'p', 'e'] {
        assert!(handle_login_key(&key(KeyCode::Char(c)), &mut model).is_empty());
    }
    let filtered = render(&model);
    assert!(filtered.contains("过滤：ope▌"), "{filtered}");
    assert!(filtered.contains("Esc 清空"), "{filtered}");
    assert!(
        filtered.contains("↑/↓ 选择") && filtered.contains("Enter 登录"),
        "live-filter footer documents ↑/↓ and Enter: {filtered}"
    );
    for stale in [
        "Backspace 退格",
        "Backspace 删除",
        "Enter 确认",
        "Esc 返回",
        "Esc 关闭",
    ] {
        assert!(
            !filtered.contains(stale),
            "the filter row advertises no commit/layer key ({stale}): {filtered}"
        );
    }

    // Esc 清空后回到列表：过滤行与页脚同时切回「/ 过滤 … Esc 关闭」。
    assert!(handle_login_key(&key(KeyCode::Esc), &mut model).is_empty());
    let cleared = render(&model);
    assert!(cleared.contains("输入以筛选登录目标"), "{cleared}");
    assert!(cleared.contains("Esc 关闭"), "{cleared}");
    assert!(!cleared.contains("Esc 清空"), "{cleared}");

    // `/logout` 复用 listing：footer 的 Enter 措辞跟着登出语义走，Enter 仍发
    // 同一个 login-select（被选中行的 id）。
    let mut logout_payload = filter_payload(6);
    logout_payload["list"]["action"] = json!("logout");
    let mut logout = open_at(logout_payload);
    assert!(handle_login_key(&key(KeyCode::Char('/')), &mut logout).is_empty());
    for c in ['a', 'c'] {
        assert!(handle_login_key(&key(KeyCode::Char(c)), &mut logout).is_empty());
    }
    let text = render(&logout);
    assert!(
        text.contains("Enter 登出") && text.contains("Esc 清空"),
        "logout footer keeps its sign-out wording while filtering: {text}"
    );
    assert!(!text.contains("Enter 登录"), "{text}");
    let actions = handle_login_key(&key(KeyCode::Enter), &mut logout);
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].r#type, "login-select");
    assert_eq!(actions[0].row_id.as_deref(), Some("acme:oauth"));
}

// 模态期 composer 零按键 / 零粘贴泄漏

#[test]
fn modal_period_never_leaks_keys_or_paste_into_the_composer() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    textarea.set_text("draft");
    let mut model = open_listing(5);
    // 模态期可打印键经完整 handle_key 入口也不落 composer、不外溢 action。
    handle_key(&key(KeyCode::Char('x')), &shared, &mut textarea, &mut model);
    assert_eq!(textarea.text(), "draft", "keys never reach the composer");
    assert!(
        drain_types(&shared).is_empty(),
        "printable keys emit nothing while listing"
    );
    // prompting(secret)：bracketed paste 进掩码缓冲，不进 composer；渲染与
    // 键入路径一致（逐字符 •）；提交后明文只出现在 login-answer.value。
    model.apply(&control(kind::LOGIN_ATTEMPT, secret_prompt_payload(6)));
    handle_paste("sk-secret-123", &mut textarea, &mut model);
    assert_eq!(textarea.text(), "draft", "paste never reaches the composer");
    let text = render(&model);
    assert_eq!(
        text.matches('•').count(),
        13,
        "paste renders as bullets: {text}"
    );
    assert!(
        !text.contains("sk-secret-123"),
        "paste never renders plaintext"
    );
    let actions = handle_login_key(&key(KeyCode::Enter), &mut model);
    assert_eq!(actions[0].r#type, "login-answer");
    assert_eq!(actions[0].value.as_deref(), Some("sk-secret-123"));
    assert!(drain_types(&shared).is_empty());
}

#[test]
fn login_keys_and_paste_never_enter_history_or_draft_after_settlement() {
    let pasted = "ZQ7🧪密";
    let typed = "VX8🔒鑰";
    for prompting in [false, true] {
        for draft in ["", "original draft"] {
            let shared = SharedState::new();
            let mut textarea = TextArea::new();
            textarea.set_text(draft);
            let mut model = if prompting {
                open_at(secret_prompt_payload(6))
            } else {
                open_listing(6)
            };
            model.apply(&PresentationEvent::new(
                1,
                "user_message",
                json!({"content": "prior note"}),
            ));
            let history = model.prompt_history().to_vec();
            let assert_clean = |model: &TimelineModel, textarea: &TextArea| {
                assert_eq!(textarea.text(), draft, "composer draft is unchanged");
                assert_eq!(model.prompt_history(), history.as_slice());
                assert!(!model.has_draft_stash(), "no secret draft can be recalled");
                for c in pasted.chars().chain(typed.chars()) {
                    assert!(
                        !textarea.text().contains(c),
                        "no input fragment in composer"
                    );
                    assert!(
                        model
                            .prompt_history()
                            .iter()
                            .all(|entry| !entry.contains(c)),
                        "no input fragment in prompt history"
                    );
                }
            };
            handle_paste(pasted, &mut textarea, &mut model);
            assert_clean(&model, &textarea);
            for c in typed.chars() {
                handle_key(&key(KeyCode::Char(c)), &shared, &mut textarea, &mut model);
                assert_clean(&model, &textarea);
            }
            assert!(drain_types(&shared).is_empty());
            if prompting {
                assert_eq!(model.login().unwrap().input, format!("{pasted}{typed}"));
                handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
                let actions = shared.sink.lock().unwrap().drain();
                assert_eq!(actions.len(), 1);
                assert_eq!(actions[0].r#type, "login-answer");
                assert_eq!(
                    actions[0].value.as_deref(),
                    Some(format!("{pasted}{typed}").as_str())
                );
                assert_clean(&model, &textarea);
            }
            model.apply(&control(
                kind::LOGIN_ATTEMPT,
                json!({ "revision": 7, "phase": "closed", "settled": {
                    "outcome": "cancelled", "message": "已取消", "tone": "neutral"
                } }),
            ));
            assert!(!model.login_open());
            assert_clean(&model, &textarea);
            // Exercise the public recall gesture as well as the stash marker.
            handle_key(&ctrl('s'), &shared, &mut textarea, &mut model);
            assert_clean(&model, &textarea);
            assert!(drain_types(&shared).is_empty());
        }
    }
}

// 畸形载荷：不开层、不崩溃

#[test]
fn malformed_payloads_do_not_open_the_modal() {
    let mut model = TimelineModel::new();
    for payload in [
        json!("nope"),
        json!({}),
        json!({ "phase": "wat" }),
        json!({ "phase": "closed" }),
        json!({ "revision": 1, "phase": "listing", "settled": { "outcome": "failed" } }),
    ] {
        model.apply(&control(kind::LOGIN_ATTEMPT, payload.clone()));
        assert!(
            !model.login_open(),
            "malformed payload must not open: {payload}"
        );
    }
    // prompting 载荷缺 prompt 段仍开层（降级渲染），Esc 仍可取消。
    model.apply(&control(
        kind::LOGIN_ATTEMPT,
        json!({ "revision": 2, "phase": "prompting" }),
    ));
    assert!(
        model.login_open(),
        "prompting without a prompt degrades, not crashes"
    );
    let actions = handle_login_key(&key(KeyCode::Esc), &mut model);
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].r#type, "login-cancel");
}

// 全链路：完整 handle_key 入口路由到 login 模态臂

#[test]
fn handle_key_routes_to_the_login_modal_while_open() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = open_listing(5);
    // Esc 经完整入口走模态臂（login-close），不是 composer/其它环。
    handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
    assert_eq!(drain_types(&shared), vec!["login-close"]);
    assert!(!model.login_open());
}

#[test]
fn waiting_without_url_does_not_advertise_copy() {
    for url in [None, Some("")] {
        let mut payload = waiting_payload(7);
        if let Some(url) = url {
            payload["browser"]["url"] = json!(url);
        } else {
            payload["browser"].as_object_mut().unwrap().remove("url");
        }
        let mut model = open_at(payload);
        let text = render(&model);
        assert!(!text.contains("c copy link") && !text.contains("c 复制链接"));
        assert!(text.contains("Esc"));
        assert!(handle_login_key(&key(KeyCode::Char('c')), &mut model).is_empty());
    }
    let model = open_at(waiting_payload(7));
    let text = render(&model);
    assert!(text.contains("c copy link") || text.contains("c 复制链接"));
}

#[test]
fn listing_action_selects_footer_and_absence_restores_login_default() {
    let mut payload = listing_payload(5);
    payload["list"]["action"] = json!("logout");
    let mut model = open_at(payload);
    let logout = render(&model);
    assert!(logout.contains("Enter sign out") || logout.contains("Enter 登出"));
    assert!(!logout.contains("Enter sign in") && !logout.contains("Enter 登录"));
    // Full snapshots with absent/unknown optional fields restore the old
    // producer's login semantics, rather than retaining the prior logout hint.
    model.apply(&control(kind::LOGIN_ATTEMPT, listing_payload(6)));
    let login = render(&model);
    assert!(login.contains("Enter sign in") || login.contains("Enter 登录"));
    let mut payload = listing_payload(7);
    payload["list"]["action"] = json!("unknown");
    model.apply(&control(kind::LOGIN_ATTEMPT, payload));
    assert_eq!(render(&model), login);
}

/// 真实 Fullscreen 帧的持久缓冲（同 `batch2_work_surfaces` 的 recording
/// backend 做法：整屏重绘，最终缓冲即用户看到的屏面）。
#[derive(Default)]
struct LoginFrameBackend {
    buf: Buffer,
}

impl LoginFrameBackend {
    fn new(width: u16, height: u16) -> Self {
        Self {
            buf: Buffer::empty(Rect::new(0, 0, width, height)),
        }
    }

    fn lines(&self) -> Vec<String> {
        (0..self.buf.area.height)
            .map(|y| {
                let mut row = String::new();
                for x in 0..self.buf.area.width {
                    row.push_str(self.buf[(x, y)].symbol());
                }
                row.trim_end().to_string()
            })
            .collect()
    }

    /// 去空白文本：CJK 宽字符的续行格是空格，内容断言先剥离。
    fn condensed(&self) -> String {
        self.lines()
            .into_iter()
            .map(|row| {
                row.chars()
                    .filter(|c| !c.is_whitespace())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

impl Backend for LoginFrameBackend {
    type Error = std::io::Error;

    fn draw<'a, I>(&mut self, content: I) -> io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        for (x, y, cell) in content {
            if x < self.buf.area.width && y < self.buf.area.height {
                self.buf[(x, y)] = cell.clone();
            }
        }
        Ok(())
    }

    fn hide_cursor(&mut self) -> io::Result<()> {
        Ok(())
    }

    fn show_cursor(&mut self) -> io::Result<()> {
        Ok(())
    }

    fn get_cursor_position(&mut self) -> io::Result<Position> {
        Ok(Position::ORIGIN)
    }

    fn set_cursor_position<P: Into<Position>>(&mut self, _p: P) -> io::Result<()> {
        Ok(())
    }

    fn clear(&mut self) -> io::Result<()> {
        Ok(())
    }

    fn clear_region(&mut self, _ct: ClearType) -> io::Result<()> {
        Ok(())
    }

    fn size(&self) -> io::Result<Size> {
        Ok(Size::new(self.buf.area.width, self.buf.area.height))
    }

    fn window_size(&mut self) -> io::Result<WindowSize> {
        Ok(WindowSize {
            columns_rows: Size::new(self.buf.area.width, self.buf.area.height),
            pixels: Size::new(0, 0),
        })
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }

    #[cfg(feature = "scrolling-regions")]
    fn scroll_region_up(&mut self, _region: std::ops::Range<u16>, _n: u16) -> std::io::Result<()> {
        Err(std::io::ErrorKind::Unsupported.into())
    }

    #[cfg(feature = "scrolling-regions")]
    fn scroll_region_down(
        &mut self,
        _region: std::ops::Range<u16>,
        _n: u16,
    ) -> std::io::Result<()> {
        Err(std::io::ErrorKind::Unsupported.into())
    }
}

impl Write for LoginFrameBackend {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// 一帧真实 Fullscreen 渲染后的屏面事实。
struct LoginScreen {
    lines: Vec<String>,
    condensed: String,
}

impl LoginScreen {
    fn visible_rows(&self) -> usize {
        // 目标行带方式列（`method NN`）；过滤查询里的 "Provider" 字样不算行。
        self.lines
            .iter()
            .filter(|line| line.contains("method "))
            .count()
    }

    fn cursor_row(&self) -> String {
        self.lines
            .iter()
            .find(|line| line.contains('▎'))
            .cloned()
            .unwrap_or_else(|| panic!("cursor row rendered: {:?}", self.lines))
    }

    fn bottom_border_row(&self) -> usize {
        self.lines
            .iter()
            .position(|line| line.contains('╰'))
            .unwrap_or_else(|| panic!("panel bottom border rendered: {:?}", self.lines))
    }

    fn has_legend_and_footer(&self) -> bool {
        // 窄屏 footer 可在任意词间折行（例如 Esc / 关闭 之间），断言按
        // 段存在而不是按整句连续。
        self.condensed.contains("✓已登录/已配置")
            && self.condensed.contains("?状态未知")
            && self.condensed.contains("Enter登录")
            && self.condensed.contains("Esc")
            && self.condensed.contains("关闭")
    }
}

fn login_screen(model: &mut TimelineModel, width: u16, height: u16) -> LoginScreen {
    let mut terminal = Terminal::with_options(
        LoginFrameBackend::new(width, height),
        TerminalOptions {
            viewport: Viewport::Fullscreen,
        },
    )
    .expect("terminal");
    let mut textarea = TextArea::new();
    let mut textarea_state = TextAreaState::default();
    render_frame(
        &mut terminal,
        model,
        &mut textarea,
        &mut textarea_state,
        true,
    )
    .expect("frame ok");
    let backend = terminal.backend();
    LoginScreen {
        lines: backend.lines(),
        condensed: backend.condensed(),
    }
}

fn long_listing_payload(revision: u32, count: usize) -> serde_json::Value {
    let rows: Vec<serde_json::Value> = (0..count)
        .map(|index| {
            let status = match index % 7 {
                0 => "configured",
                1 => "unknown",
                3 => "configured-not-enabled",
                _ => "not-configured",
            };
            json!({
                "id": format!("row-{index}"),
                "label": format!("Provider {index:02}"),
                "detail": format!("method {index:02}"),
                "kind": "flow",
                "status": status,
            })
        })
        .collect();
    json!({
        "revision": revision,
        "phase": "listing",
        "title": "登录",
        "list": { "rows": rows, "filter": "" }
    })
}

#[test]
fn long_listing_keeps_legend_and_footer_visible_while_scrolling() {
    let mut model = open_at(long_listing_payload(1, 24));
    let top = login_screen(&mut model, 80, 24);
    assert!(
        top.has_legend_and_footer(),
        "legend + footer visible before scrolling: {:?}",
        top.lines
    );
    // 稳定几何（打开期间面板宽高不随内容变）：80x24 时内区 14 行，页头 1 行
    // + 图例/footer 3 行，列表仍占多数（10 行）。
    assert!(
        top.visible_rows() >= 10,
        "the pinned legend/footer must not swallow most of the list: {} rows",
        top.visible_rows()
    );
    assert!(top.cursor_row().contains("Provider 00"));
    let panel_bottom = top.bottom_border_row();

    // 向下走到最后一行：窗口跟随，图例与 footer 仍常显，面板不变高。
    for _ in 0..23 {
        assert!(handle_login_key(&key(KeyCode::Down), &mut model).is_empty());
    }
    let bottom = login_screen(&mut model, 80, 24);
    assert!(
        bottom.cursor_row().contains("Provider 23"),
        "cursor follows the scroll to the last row: {}",
        bottom.cursor_row()
    );
    assert!(
        bottom.has_legend_and_footer(),
        "legend + footer stay visible at the bottom of the list: {:?}",
        bottom.lines
    );
    assert!(
        bottom.visible_rows() >= 10,
        "scrolling keeps most of the list visible: {} rows",
        bottom.visible_rows()
    );
    assert_eq!(
        bottom.bottom_border_row(),
        panel_bottom,
        "the panel height must not jitter while scrolling"
    );

    // 向上导航同样不丢说明区。
    for _ in 0..5 {
        assert!(handle_login_key(&key(KeyCode::Up), &mut model).is_empty());
    }
    let up = login_screen(&mut model, 80, 24);
    assert!(up.cursor_row().contains("Provider 18"));
    assert!(
        up.has_legend_and_footer(),
        "legend + footer survive upward navigation: {:?}",
        up.lines
    );
}

#[test]
fn listing_footer_matches_shortcuts_and_cancel_tracks_the_current_phase() {
    let mut model = open_at(long_listing_payload(1, 24));
    let screen = login_screen(&mut model, 80, 24);
    let footer = screen
        .lines
        .iter()
        .find(|line| line.contains("↑/↓"))
        .unwrap();
    assert!(
        footer.contains("Ctrl+O") && footer.contains("Ctrl+Home/End"),
        "{footer}"
    );
    for (code, row) in [(KeyCode::End, 23), (KeyCode::Home, 0)] {
        handle_login_key(&KeyEvent::new(code, KeyModifiers::CONTROL), &mut model);
        assert_eq!(model.login().unwrap().cursor.cursor(), row);
    }
    handle_login_key(&ctrl('o'), &mut model);
    assert!(model.login().unwrap().details.is_some());

    let mut model = open_at(waiting_payload(1));
    assert!(
        login_screen(&mut model, 80, 24)
            .lines
            .join("")
            .contains("Esc")
    );
    for payload in [
        json!({"revision":2,"phase":"completing","completing":{"message":"saving","canCancel":false}}),
        json!({"revision":3,"phase":"waiting_browser","browser":{"url":"https://example.com","canCancel":false}}),
        json!({"revision":4,"phase":"completing","completing":{"message":"pending"}}),
    ] {
        model.apply(&control(kind::LOGIN_ATTEMPT, payload));
        let screen = login_screen(&mut model, 80, 24).lines.join("");
        assert!(!screen.contains("Esc"), "{screen}");
        for k in [key(KeyCode::Esc), ctrl('c')] {
            assert!(handle_login_key(&k, &mut model).is_empty());
        }
    }
}

#[test]
fn narrow_listing_fits_the_footer_on_one_line_above_the_legend() {
    let mut model = open_at(long_listing_payload(1, 24));
    let wide = login_screen(&mut model, 44, 24);
    // 44 列：footer 收成一条宽度适配的单行（不再折行后被物理行截断），
    // 保留核心操作。
    let footer_lines: Vec<&String> = wide
        .lines
        .iter()
        .filter(|line| line.contains("↑/↓"))
        .collect();
    assert_eq!(
        footer_lines.len(),
        1,
        "footer is one fitted line on a narrow terminal: {:?}",
        wide.lines
    );
    let footer = footer_lines[0];
    for needle in ["↑/↓", "Enter", "Esc", "?"] {
        assert!(
            footer.contains(needle),
            "footer keeps {needle:?} at 44 columns: {footer}"
        );
    }
    assert!(
        wide.has_legend_and_footer(),
        "legend and every footer segment visible on a narrow terminal: {:?}",
        wide.lines
    );

    // 窄屏滚到列表末尾：同一条 footer 与图例仍然可见。
    for _ in 0..23 {
        assert!(handle_login_key(&key(KeyCode::Down), &mut model).is_empty());
    }
    let bottom = login_screen(&mut model, 44, 24);
    assert!(
        bottom.cursor_row().contains("Provider 23"),
        "cursor reaches the last row on a narrow terminal: {}",
        bottom.cursor_row()
    );
    assert!(
        bottom.lines.iter().any(|line| line.contains("↑/↓"))
            && bottom.lines.iter().any(|line| line.contains("Esc")),
        "both wrapped footer segments stay pinned: {:?}",
        bottom.lines
    );
    assert!(
        bottom.has_legend_and_footer(),
        "legend stays visible at the bottom on a narrow terminal: {:?}",
        bottom.lines
    );
    assert!(
        bottom.visible_rows() >= 10,
        "the pinned tail must not swallow the list on a narrow terminal: {} rows",
        bottom.visible_rows()
    );
}

fn row_lines(screen: &LoginScreen) -> Vec<&String> {
    screen
        .lines
        .iter()
        .filter(|line| line.contains("method "))
        .collect()
}

#[test]
fn search_line_is_pinned_after_scrolling_to_the_bottom() {
    // 长列表滚到底后按 `/`，过滤输入行原先随列表滚出
    // 画面；现在搜索行是钉顶页头，查询/输入始终可见。
    for (width, height) in [(80u16, 24u16), (60, 20), (44, 24)] {
        let mut model = open_at(long_listing_payload(1, 24));
        for _ in 0..23 {
            assert!(handle_login_key(&key(KeyCode::Down), &mut model).is_empty());
        }
        let bottom = login_screen(&mut model, width, height);
        assert!(
            bottom.condensed.contains("输入以筛选登录目标"),
            "{width}x{height}: filter header visible at the bottom: {:?}",
            bottom.lines
        );
        assert!(
            bottom.has_legend_and_footer(),
            "{width}x{height}: legend + footer visible at the bottom: {:?}",
            bottom.lines
        );
        assert!(
            bottom.cursor_row().contains("Provider 23"),
            "{width}x{height}: selection visible at the bottom: {}",
            bottom.cursor_row()
        );
        // 稳定几何：面板高只由终端高决定（80x24 / 44x24 内区 14 行，60x20
        // 内区 10 行），列表在钉顶搜索行与钉底图例/footer 之间仍占多数。
        let floor = if height >= 24 { 10 } else { 6 };
        assert!(
            bottom.visible_rows() >= floor,
            "{width}x{height}: the list keeps reasonable space: {} rows",
            bottom.visible_rows()
        );

        // `/` 进入搜索：聚焦输入行（空查询 + 光标块）仍在页头显示。
        assert!(handle_login_key(&key(KeyCode::Char('/')), &mut model).is_empty());
        let focused = login_screen(&mut model, width, height);
        assert!(
            focused.condensed.contains("搜索：▌"),
            "{width}x{height}: focused search line visible: {:?}",
            focused.lines
        );

        // 输入查询：文本、匹配结果、当前选择、图例与提示同屏可见。
        for c in "Provider 0".chars() {
            assert!(handle_login_key(&key(KeyCode::Char(c)), &mut model).is_empty());
        }
        let searched = login_screen(&mut model, width, height);
        assert!(
            searched.condensed.contains("搜索：Provider0▌"),
            "{width}x{height}: typed query stays visible: {:?}",
            searched.lines
        );
        let rows = row_lines(&searched);
        assert!(
            !rows.is_empty() && rows.iter().all(|row| row.contains("Provider 0")),
            "{width}x{height}: only the matching rows remain: {rows:?}"
        );
        assert!(
            rows[0].contains("Provider 00") && rows[0].contains('✓'),
            "{width}x{height}: matches keep the configured-first order: {}",
            rows[0]
        );
        assert!(
            searched.cursor_row().contains("Provider 0"),
            "{width}x{height}: the cursor row is a match: {}",
            searched.cursor_row()
        );
        assert!(
            searched.condensed.contains("↑/↓")
                && searched.condensed.contains("Enter")
                && searched.condensed.contains("Esc清空")
                && !searched.condensed.contains("?更多"),
            "{width}x{height}: live-filter footer visible while searching: {:?}",
            searched.lines
        );

        // Esc 清空查询并在同一步交回列表：完整列表按已配置优先恢复，搜索行
        // 回到常显占位，光标回到第一条 —— Enter 选中列表首行。
        assert!(handle_login_key(&key(KeyCode::Esc), &mut model).is_empty());
        assert_eq!(
            model.login().unwrap().filter.text(),
            "",
            "Esc clears the query"
        );
        assert!(
            !model.login().unwrap().filter_focused,
            "the clearing Esc hands the keyboard back to browsing"
        );
        assert!(
            model.login_open(),
            "clearing the query keeps the panel open"
        );
        let restored = login_screen(&mut model, width, height);
        assert!(
            restored.condensed.contains("输入以筛选登录目标"),
            "{width}x{height}: search row returns to its placeholder: {:?}",
            restored.lines
        );
        let restored_rows = row_lines(&restored);
        assert!(
            restored_rows[0].contains("Provider 00") && restored_rows[0].contains('✓'),
            "{width}x{height}: configured-first order restored: {}",
            restored_rows[0]
        );
        assert!(
            restored.cursor_row().contains("Provider 00"),
            "{width}x{height}: clearing the query returns to the first row: {}",
            restored.cursor_row()
        );
        let actions = handle_login_key(&key(KeyCode::Enter), &mut model);
        assert_eq!(
            actions[0].row_id.as_deref(),
            Some("row-0"),
            "{width}x{height}: Enter selects the first row after clearing"
        );
    }
}

#[test]
fn adjacent_login_modes_keep_their_pinned_header_and_footer() {
    // 登出列表共用 listing 结构：页头/底部提示不因钉顶改造回退。
    let mut payload = long_listing_payload(1, 20);
    payload["list"]["action"] = json!("logout");
    let mut logout = open_at(payload);
    for _ in 0..19 {
        assert!(handle_login_key(&key(KeyCode::Down), &mut logout).is_empty());
    }
    let screen = login_screen(&mut logout, 60, 20);
    assert!(
        screen.condensed.contains("输入以筛选登录目标"),
        "logout listing keeps its pinned filter header: {:?}",
        screen.lines
    );
    assert!(
        screen.condensed.contains("Enter登出") && screen.condensed.contains("Esc关闭"),
        "logout footer stays pinned: {:?}",
        screen.lines
    );
    assert!(screen.cursor_row().contains("Provider 19"));

    // 选择态（prompting select）长选项列表：footer 钉底、当前选项可见。
    let options: Vec<serde_json::Value> = (0..20)
        .map(|index| json!({ "id": format!("option-{index}"), "label": format!("Option {index:02}") }))
        .collect();
    let mut select = open_at(json!({
        "revision": 1,
        "phase": "prompting",
        "prompt": { "kind": "select", "message": "选择方法", "options": options }
    }));
    for _ in 0..19 {
        assert!(handle_login_key(&key(KeyCode::Down), &mut select).is_empty());
    }
    let screen = login_screen(&mut select, 60, 20);
    assert!(
        screen.condensed.contains("Enter确认") && screen.condensed.contains("Esc取消"),
        "select footer stays pinned: {:?}",
        screen.lines
    );
    assert!(
        screen.cursor_row().contains("Option 19"),
        "the selected option stays visible: {}",
        screen.cursor_row()
    );
}
