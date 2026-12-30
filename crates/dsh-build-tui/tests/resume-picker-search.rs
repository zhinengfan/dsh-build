//! `/resume` 全文搜索（Rust 呈现面）（design note:
//! `docs/Reference/sessions.md`
//! 的 contract + 「呈现面（Rust）」段；[test:
//! crates/dsh-build-tui/tests/resume-picker-search.rs]）。
//!
//! 钉住的合同（frozen wire contract）：
//! - `resume_picker` 载荷新增 `revision`（单调）与行内可选 `snippet`；
//! - 搜索输入行常显（空查询 = 占位提示），`/` 或 `i` 从 Browse 聚焦；
//! - 聚焦态：可打印字符在字符光标处入查询、Backspace/Delete 删前/删后、
//!   左右/Home/End 移动、粘贴只取单行；`↓` 转入列表到**首项**、`↑` 到**末项**
//!   并保留查询词；`Enter` **执行**高亮行（当前会话只关面板，其余切换）；
//!   `Esc` 有词清空并回列表、无词只回列表；每次查询变化都 emit
//!   `resume-search { query, revision, snapshotId, searchScope }`，其余键一律吞掉；
//! - 本地标题与 ID 即时匹配，之后按服务到达顺序追加正文命中；
//! - 每帧按查询、范围和版本替换当前行的检索信息，只有完整空集才提示无匹配；
//! - 载荷重推保留查询 / 搜索聚焦态 / 光标（夹取），并用新 revision 重发一次
//!   搜索（空查询不发）。
//!
//! 端到端按键序列：`/` → 输入只存在于正文的 token → `↓`（转入列表，不再用 Enter 当
//! 提交键）→ 退格清空 → 输入标题词 → `↓` —— 全程面板不关、查询可读、命中
//! 片段紧贴其行。

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use serde_json::json;

use dsh_build_tui::dto::{PresentationEvent, TuiAction, kind};
use dsh_build_tui::resume_picker::ResumeHitRow;
use dsh_build_tui::tui::{TimelineModel, handle_resume_picker_key, handle_resume_picker_mouse};

/// PTY 探针夹具里只出现在**日志正文**的 token（标题与 id 都不含它）。
const TOKEN: &str = "RESUME_SEARCH_TOKEN_7f3a9c";

fn control(kind_str: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(u32::MAX, kind_str, payload).with_control(true)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn line(code: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(code), KeyModifiers::NONE)
}

fn lines_text(lines: &[ratatui::text::Line<'_>]) -> String {
    lines
        .iter()
        .map(|l| l.to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

/// 当前草稿、正文命中和标题命中。
fn payload() -> serde_json::Value {
    json!({
        "currentSessionId": "s-draft",
        "sessions": [
            { "sessionId": "s-draft", "title": "草稿会话", "draft": true },
            { "sessionId": "s-body", "draft": false, "cwd": "/tmp/proj" },
            { "sessionId": "s-title", "draft": false, "title": "标题里可搜的 PLAIN_TITLE_FIXTURE" }
        ],
        "prompt": "选择要恢复的会话",
        "revision": 7,
        "tzOffsetMinutes": -480
    })
}

fn open_model(payload: serde_json::Value) -> TimelineModel {
    let mut model = TimelineModel::new();
    model.apply(&control(kind::RESUME_PICKER, payload));
    assert!(model.resume_picker_open(), "payload opens the overlay");
    model
}

fn response(model: &mut TimelineModel, mut frame: serde_json::Value) {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT_FRAME: AtomicU32 = AtomicU32::new(1);
    let request = model.resume_picker().unwrap().search_request();
    let scope = request.search_scope.unwrap();
    frame["snapshotId"] = json!(request.snapshot_id);
    frame["queryRevision"] = json!(scope.query_revision);
    frame["scopeRevision"] = json!(scope.scope_revision);
    frame["sourceFrameRevision"] = json!(scope.source_frame_revision);
    frame["resultFrameRevision"] = json!(NEXT_FRAME.fetch_add(1, Ordering::Relaxed));
    model.apply(&control(kind::RESUME_SEARCH_RESULTS, frame));
}

/// 推一帧 `resume_search_results`（默认就是探针那一帧：building 之后的命中）。
fn push_results(model: &mut TimelineModel, query: &str, revision: u32, items: serde_json::Value) {
    response(
        model,
        json!({ "query": query, "revision": revision, "items": items, "complete": true, "hasMore": false }),
    );
}

/// 逐字符输入（与 tmux `send-keys -l` 同粒度：每个字符一次按键 + 一次 emit）。
fn type_text(model: &mut TimelineModel, text: &str) -> Vec<TuiAction> {
    let mut actions = Vec::new();
    for c in text.chars() {
        actions.extend(handle_resume_picker_key(&line(c), model));
    }
    actions
}


#[test]
fn payload_parses_revision_and_row_snippets() {
    let model = open_model(json!({
        "sessions": [
            { "sessionId": "s-1", "snippet": "命中片段一" },
            { "sessionId": "s-2" }
        ],
        "revision": 7
    }));
    let picker = model.resume_picker().unwrap();
    assert_eq!(picker.revision, Some(7), "载荷 revision 原样持有");
    assert_eq!(picker.sessions[0].snippet.as_deref(), Some("命中片段一"));
    assert_eq!(picker.sessions[1].snippet, None, "缺 snippet → 无片段行");
    // 载荷片段与查询无关：空查询下照渲染（宿主只为命中当前查询的行带它）。
    let text = lines_text(&picker.render_lines());
    assert!(
        text.contains("命中片段一"),
        "payload snippet renders: {text}"
    );
    // 畸形 revision 诚实降级为 None（不是 0）。
    let bare = open_model(json!({ "sessions": [{ "sessionId": "s-1" }], "revision": "nope" }));
    assert_eq!(bare.resume_picker().unwrap().revision, None);
}


#[test]
fn search_is_focused_on_open_and_typing_emits_the_revision() {
    let mut model = open_model(payload());
    // Browse 态：搜索行可见但未聚焦（提示文案），空查询下全量行表可见。
    let picker = model.resume_picker().unwrap();
    assert!(
        picker
            .render_lines()
            .iter()
            .any(|line| line.to_string().contains('▌'))
    );
    assert_eq!(picker.row_count(), 3, "空查询 = 全量行表");
    let text = lines_text(&picker.render_lines());
    assert!(text.contains("搜索"), "search row rendered: {text}");
    assert!(text.contains("输入关键词"), "empty-query hint: {text}");

    let picker = model.resume_picker().unwrap();
    assert!(
        picker
            .render_lines()
            .iter()
            .any(|line| line.to_string().contains('▌')),
        "`/` focuses the search row"
    );
    assert!(picker.query.is_empty(), "聚焦不改查询");
    let text = lines_text(&picker.render_lines());
    assert!(
        text.contains('▌'),
        "focused row carries the cursor mark: {text}"
    );

    // 逐字符：每个字符一次 `resume-search`，携带**当前**查询与载荷 revision。
    let actions = type_text(&mut model, "fla");
    assert_eq!(actions.len(), 3, "每次查询变化一个 action");
    for (index, action) in actions.iter().enumerate() {
        assert_eq!(action.r#type, "resume-search");
        assert_eq!(action.query.as_deref(), Some(&"fla"[..=index]));
        assert_eq!(
            action.revision,
            Some(7),
            "revision = 面板当前持有的载荷版本"
        );
    }
    let encoded = serde_json::to_value(&actions[2]).unwrap();
    assert_eq!(encoded["type"], "resume-search");
    assert_eq!(encoded["query"], "fla");
    assert_eq!(encoded["revision"], 7);
    assert_eq!(model.resume_picker().unwrap().query.text(), "fla");
}


#[test]
fn backspace_down_and_esc_layering() {
    let mut model = open_model(payload());

    type_text(&mut model, "flak");

    // Backspace 删光标前一个字符并发新查询。
    let action = handle_resume_picker_key(&key(KeyCode::Backspace), &mut model)
        .pop()
        .expect("Backspace emits");
    assert_eq!(action.query.as_deref(), Some("fla"));
    assert_eq!(model.resume_picker().unwrap().query.text(), "fla");

    // `↓` 从搜索框主动转入列表：到首项、保留查询词、不发动作（不切会话）。
    assert!(
        handle_resume_picker_key(&key(KeyCode::Down), &mut model).is_empty(),
        "↓ 只把键盘交回列表"
    );
    let picker = model.resume_picker().unwrap();
    assert!(
        picker
            .render_lines()
            .iter()
            .any(|line| line.to_string().contains('▌')),
        "↓ 回 Browse"
    );
    assert_eq!(picker.cursor, 0, "下键定位首项");
    assert_eq!(picker.query.text(), "fla", "查询保留");
    assert!(model.resume_picker_open(), "转回列表不关面板");

    let actions = handle_resume_picker_key(&key(KeyCode::Tab), &mut model);
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].r#type, "resume-search");
    assert_eq!(actions[0].query.as_deref(), Some("fla"));

    // Esc：有词 = 清空（发空查询）**并**回列表；面板不关。
    let action = handle_resume_picker_key(&key(KeyCode::Esc), &mut model)
        .pop()
        .expect("Esc clears a non-empty query");
    assert_eq!(action.r#type, "resume-search");
    assert_eq!(action.query.as_deref(), Some(""), "清空 = 空查询");
    assert_eq!(action.revision, Some(7));
    let picker = model.resume_picker().unwrap();
    assert!(
        picker
            .render_lines()
            .iter()
            .any(|line| line.to_string().contains('▌')),
        "有词的 Esc 清词并回列表"
    );
    assert!(picker.query.is_empty());
    assert!(model.resume_picker_open());

    handle_resume_picker_key(&key(KeyCode::Esc), &mut model);
    assert!(
        !model.resume_picker_open(),
        "Browse 的 Esc 关面板（空查询）"
    );
}

#[test]
fn search_enter_switches_to_the_highlighted_row_and_up_clamps_at_the_first() {
    let mut rows = payload();
    rows["currentSessionId"] = serde_json::Value::Null;
    let mut model = open_model(rows);

    type_text(&mut model, "s-");
    assert_eq!(model.resume_picker().unwrap().row_count(), 2);

    // 搜索框里 Enter 直接执行高亮行（首项 s-body），面板关闭、发 resume-apply。
    let action = handle_resume_picker_key(&key(KeyCode::Enter), &mut model)
        .pop()
        .expect("Enter in the search row switches");
    assert_eq!(action.r#type, "resume-apply");
    assert_eq!(action.session_id.as_deref(), Some("s-body"));
    assert!(!model.resume_picker_open(), "切换后关闭");

    // 上键在首项停住，查询仍可直接编辑。
    let mut model = open_model(payload());

    type_text(&mut model, "s-");
    assert!(handle_resume_picker_key(&key(KeyCode::Up), &mut model).is_empty());
    let picker = model.resume_picker().unwrap();
    assert!(
        picker
            .render_lines()
            .iter()
            .any(|line| line.to_string().contains('▌'))
    );
    assert_eq!(picker.cursor, 0, "上键在首项停住");
    assert_eq!(picker.query.text(), "s-", "查询保留");
}

#[test]
fn the_search_editor_supports_middle_edits_home_end_delete_and_single_line_paste() {
    let mut model = open_model(payload());

    type_text(&mut model, "ab");
    // 光标在词尾；← 到中间插入，Home/End 移动。
    handle_resume_picker_key(&key(KeyCode::Left), &mut model);
    type_text(&mut model, "X");
    assert_eq!(model.resume_picker().unwrap().query.text(), "aXb");
    handle_resume_picker_key(&key(KeyCode::Home), &mut model);
    type_text(&mut model, "Z");
    assert_eq!(model.resume_picker().unwrap().query.text(), "ZaXb");
    handle_resume_picker_key(&key(KeyCode::End), &mut model);
    handle_resume_picker_key(&key(KeyCode::Backspace), &mut model);
    assert_eq!(model.resume_picker().unwrap().query.text(), "ZaX");
    // Delete 删光标处字符（先 Home 再删除首字符）。
    handle_resume_picker_key(&key(KeyCode::Home), &mut model);
    handle_resume_picker_key(&key(KeyCode::Delete), &mut model);
    assert_eq!(model.resume_picker().unwrap().query.text(), "aX");
    // 多行粘贴只取单行（控制字符剔除），并落在光标处。
    let action = model
        .resume_picker_mut()
        .unwrap()
        .handle_paste("\nP\tQ\r\n")
        .expect("paste changes the query");
    assert_eq!(model.resume_picker().unwrap().query.text(), "PQaX");
    assert!(
        model
            .resume_picker()
            .unwrap()
            .render_lines()
            .iter()
            .any(|line| line.to_string().contains('▌'))
    );
    // 粘贴变化即一次实时搜索请求。
    assert_eq!(action.r#type, "resume-search");
    assert_eq!(action.query.as_deref(), Some("PQaX"));
}

#[test]
fn re_opening_the_picker_starts_with_an_empty_temporary_query() {
    let mut model = open_model(payload());

    type_text(&mut model, "s-body");
    handle_resume_picker_key(&key(KeyCode::Esc), &mut model);
    handle_resume_picker_key(&key(KeyCode::Esc), &mut model);
    assert!(!model.resume_picker_open());
    model.apply(&control(kind::RESUME_PICKER, payload()));
    assert!(model.resume_picker_open());
    let picker = model.resume_picker().unwrap();
    assert!(picker.query.is_empty(), "重开清掉临时搜索词");
    assert!(
        picker
            .render_lines()
            .iter()
            .any(|line| line.to_string().contains('▌'))
    );
}


#[test]
fn bracketed_paste_lands_in_the_search_row_and_queues_one_live_search() {
    use dsh_build_tui::tui::handle_paste;
    let mut model = open_model(payload());
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    // 多行粘贴只取单行（控制字符剔除），落在常驻查询行而不是 composer。
    handle_paste("plain\ntitle", &mut textarea, &mut model);
    let picker = model.resume_picker().unwrap();
    assert_eq!(picker.query.text(), "plaintitle");
    assert!(
        picker
            .render_lines()
            .iter()
            .any(|line| line.to_string().contains('▌')),
        "粘贴进入查询行"
    );
    assert!(
        textarea.text().is_empty(),
        "粘贴不上溢到 composer: {:?}",
        textarea.text()
    );
    let action = model
        .take_pending_resume_search()
        .expect("paste queues the live search");
    assert_eq!(action.r#type, "resume-search");
    assert_eq!(action.query.as_deref(), Some("plaintitle"));
}

#[test]
fn an_async_frame_that_loses_the_selected_row_requires_reselection() {
    let mut model = open_model(payload());

    type_text(&mut model, TOKEN);
    // 第一帧：body 命中 → 唯一的可见行被选中。
    push_results(
        &mut model,
        TOKEN,
        7,
        json!([{ "sessionId": "s-body", "snippet": "first" }]),
    );
    assert_eq!(
        model
            .resume_picker()
            .unwrap()
            .selected_session_id()
            .as_deref(),
        Some("s-body")
    );
    // 即使原选中来自首帧的自动定位，也不能在替换后悄悄切到另一条。
    push_results(
        &mut model,
        TOKEN,
        7,
        json!([{ "sessionId": "s-draft", "snippet": "second" }]),
    );
    let picker = model.resume_picker().unwrap();
    assert_eq!(picker.row_count(), 1, "新结果集只含 s-draft");
    assert_eq!(picker.selected_session_id(), None);
    assert!(!picker.remote_hits.contains_key("s-body"), "旧命中作废");
    assert!(handle_resume_picker_key(&key(KeyCode::Enter), &mut model).is_empty());
    assert!(model.resume_picker_open());
    handle_resume_picker_key(&key(KeyCode::Down), &mut model);
    assert_eq!(
        model
            .resume_picker()
            .unwrap()
            .selected_session_id()
            .as_deref(),
        Some("s-draft")
    );
}


/// 审查回归：a/b/c 高亮 b，输入一个把上方 a 滤掉的词。旧实现先改查询再取
/// `selected_session_id()`，`cursor == 1` 在新结果里已经指向 c —— 之后的
/// Ctrl+T / Enter 就会打在 c 上。选中必须按**修改前**捕获的真实 session id
/// 保留（此时 b 滑到首行），最终 Enter 的目标也必须是 b。
#[test]
fn query_edits_keep_the_real_selected_row_when_rows_above_are_filtered_out() {
    let mut model = open_model(json!({
        "sessions": [
            {"sessionId": "s-a", "title": "苹果"},
            {"sessionId": "s-b", "title": "香蕉", "draft": false},
            {"sessionId": "s-c", "title": "香蕉二"}
        ],
        "revision": 5,
        "frameRevision": 5
    }));
    // 初始光标在首行 a；↓ 到 b（多行列表，确保旧下标与身份不同）。
    handle_resume_picker_key(&key(KeyCode::Down), &mut model);
    assert_eq!(
        model
            .resume_picker()
            .unwrap()
            .selected_session_id()
            .as_deref(),
        Some("s-b")
    );

    type_text(&mut model, "香蕉");

    let picker = model.resume_picker().unwrap();
    assert_eq!(picker.row_count(), 2, "a 被滤掉，剩 b、c");
    assert_eq!(picker.query.text(), "香蕉");
    assert_eq!(picker.cursor, 0, "保留 b → 它现在在首行");
    assert_eq!(
        picker.selected_session_id().as_deref(),
        Some("s-b"),
        "保留的是真实 session id b，不是旧下标滑到的 c"
    );

    // 之后的置顶动作也应打在 b 上。
    let pin = handle_resume_picker_key(
        &KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL),
        &mut model,
    )
    .pop()
    .expect("Ctrl+T emits");
    assert_eq!(pin.r#type, "resume-toggle-pin");
    assert_eq!(pin.session_id.as_deref(), Some("s-b"));

    // 最终 Enter 的目标同样是 b，不是旧下标滑到的 c。
    let action = handle_resume_picker_key(&key(KeyCode::Enter), &mut model)
        .pop()
        .expect("Enter switches");
    assert_eq!(action.r#type, "resume-apply");
    assert_eq!(action.session_id.as_deref(), Some("s-b"));
    assert!(!model.resume_picker_open());

    // 清空查询（Esc 有词）也保留 b：它回到完整列表的第二行。
    let mut model = open_model(json!({
        "snapshotId": 5,
        "sessions": [
            {"sessionId": "s-a", "title": "苹果"},
            {"sessionId": "s-b", "title": "香蕉", "draft": false},
            {"sessionId": "s-c", "title": "香蕉二"}
        ],
        "revision": 5,
        "frameRevision": 5
    }));
    handle_resume_picker_key(&key(KeyCode::Down), &mut model);

    type_text(&mut model, "香蕉");
    let clear = handle_resume_picker_key(&key(KeyCode::Esc), &mut model)
        .pop()
        .unwrap();
    assert_eq!(clear.query.as_deref(), Some(""));
    response(&mut model, json!({"query":"", "revision":5, "items":[]}));
    let picker = model.resume_picker().unwrap();
    assert!(picker.query.is_empty(), "Esc 有词清空");
    assert_eq!(picker.cursor, 1, "b 回到完整列表的第二行");
    assert_eq!(
        picker.selected_session_id().as_deref(),
        Some("s-b"),
        "清空查询后仍保留 b（按 session id）"
    );
    let action = handle_resume_picker_key(&key(KeyCode::Enter), &mut model)
        .pop()
        .unwrap();
    assert_eq!(action.r#type, "resume-apply");
    assert_eq!(action.session_id.as_deref(), Some("s-b"));
}

#[test]
fn local_filter_runs_before_any_results_arrive() {
    let mut model = open_model(payload());

    type_text(&mut model, "plain_title");

    // 零远端结果：纯本地（大小写不敏感）标题匹配。
    let picker = model.resume_picker().unwrap();
    assert_eq!(picker.row_count(), 1, "只有标题命中的行");
    assert_eq!(picker.selected_session_id().as_deref(), Some("s-title"));
    let text = lines_text(&picker.render_lines());
    assert!(
        text.contains("PLAIN_TITLE_FIXTURE") && !text.contains("s-body"),
        "只有标题命中行上屏: {text}"
    );
    assert!(!text.contains("草稿会话"), "草稿行不匹配查询: {text}");

    type_text(&mut model, "-zzz");
    let searching = lines_text(&model.resume_picker().unwrap().render_lines());
    assert!(!searching.contains("没有匹配"));
    push_results(&mut model, "plain_title-zzz", 7, json!([]));
    let picker = model.resume_picker().unwrap();
    assert_eq!(picker.row_count(), 0);
    let text = lines_text(&picker.render_lines());
    assert!(
        text.contains("当前条件无匹配"),
        "the query is already in the search field: {text}"
    );
    assert!(!text.contains("/new"), "搜索无果不指向 /new: {text}");
}


#[test]
fn remote_hits_join_the_local_match_and_unknown_ids_are_dropped() {
    let mut model = open_model(payload());

    type_text(&mut model, TOKEN);

    // 只有正文命中的行在本地过滤下是空的（token 不在标题/id 里）。
    assert_eq!(
        model.resume_picker().unwrap().row_count(),
        0,
        "本地零命中（token 只在正文）"
    );

    // 远端结果：正文命中 + 一个**不在行表里**的 id（远端索引落后/越权）。
    push_results(
        &mut model,
        TOKEN,
        7,
        json!([
            { "sessionId": "s-body", "snippet": format!("请记住这个标记 {TOKEN} 并复述") },
            { "sessionId": "s-ghost", "snippet": "不该出现的行" }
        ]),
    );
    let picker = model.resume_picker().unwrap();
    assert_eq!(picker.row_count(), 1, "远端命中并入本地行表");
    assert_eq!(picker.selected_session_id().as_deref(), Some("s-body"));
    assert!(
        !picker
            .sessions
            .iter()
            .any(|row| row.session_id == "s-ghost"),
        "未知 id 绝不新增行"
    );
    assert!(picker.remote_hits.contains_key("s-body"));
    assert!(
        !picker.remote_hits.contains_key("s-ghost"),
        "未知 id 在入库前丢弃"
    );
    let text = lines_text(&picker.render_lines());
    assert!(
        text.contains("s-body") && !text.contains("s-ghost"),
        "{text}"
    );
}

#[test]
fn local_id_matches_keep_the_catalog_order() {
    let mut model = open_model(payload());

    // 「s-」同时命中三行的 ID，目录里排在首位的草稿仍在最前。
    type_text(&mut model, "s-");
    let picker = model.resume_picker().unwrap();
    assert_eq!(picker.row_count(), 3);
    let text = lines_text(&picker.render_lines());
    let draft_at = text.find("草稿会话").unwrap();
    let body_at = text.find("s-body").unwrap();
    let title_at = text.find("PLAIN_TITLE_FIXTURE").unwrap();
    assert!(
        draft_at < body_at && body_at < title_at,
        "载荷序不变: {text}"
    );
}


#[test]
fn remote_snippet_renders_directly_under_its_row_line() {
    let mut model = open_model(payload());

    type_text(&mut model, TOKEN);
    push_results(
        &mut model,
        TOKEN,
        7,
        json!([{ "sessionId": "s-body", "snippet": format!("…标记 {TOKEN} 并复述…") }]),
    );

    let picker = model.resume_picker().unwrap();
    let lines: Vec<String> = picker
        .render_lines()
        .iter()
        .map(|l| l.to_string())
        .collect();
    let row_at = lines
        .iter()
        .position(|text| text.contains("s-body"))
        .expect("matched row line");
    let snippet_at = row_at + 1;
    assert!(
        lines[snippet_at].contains(TOKEN),
        "snippet line sits directly under its row: {lines:?}"
    );
    assert!(
        !lines[snippet_at].contains("s-body"),
        "片段是独立一行（不是行内拼接）: {}",
        lines[snippet_at]
    );
    // 辅助色（中等亮度）+ 缩进（与行文本区分；不再用深灰，深底上读不出来）。
    let snippet_line = &picker.render_lines()[snippet_at];
    assert!(
        snippet_line.spans[0].style.fg.is_none()
            || snippet_line.spans[0].style.fg == Some(dsh_build_tui::theme::palette().tool_aux),
        "snippet line inherits the terminal foreground"
    );
    assert!(
        !snippet_line.spans[0]
            .style
            .add_modifier
            .contains(ratatui::style::Modifier::DIM),
        "snippet remains legible in the secondary foreground"
    );
    assert!(
        snippet_line.spans[0].content.starts_with("    "),
        "snippet indented"
    );
    // 光标行几何把片段行计入（视口跟随光标时行不漂移）。
    assert_eq!(
        picker.cursor_line(),
        lines
            .iter()
            .position(|text| text.contains("s-body"))
            .unwrap(),
        "cursor_line = 光标行的逻辑行号（含片段行）"
    );
}

#[test]
fn a_hit_without_snippet_text_still_keeps_its_row_visible() {
    let mut model = open_model(payload());

    type_text(&mut model, TOKEN);
    // 官方 FTS 命中但没有片段文本（`bestMatch.snippet` 缺失 → 空串）：行仍然
    // 可见（并集按 id 走），但不渲染空片段行。
    push_results(
        &mut model,
        TOKEN,
        7,
        json!([{ "sessionId": "s-body", "snippet": "" }]),
    );
    let picker = model.resume_picker().unwrap();
    assert_eq!(picker.row_count(), 1, "无片段文本的命中照样并集可见");
    let lines: Vec<String> = picker
        .render_lines()
        .iter()
        .map(|l| l.to_string())
        .collect();
    let row_at = lines.iter().position(|t| t.contains("s-body")).unwrap();
    assert!(
        !lines[row_at + 1].contains(TOKEN),
        "the matching row has no snippet: {:?}",
        lines[row_at + 1]
    );
    let tracked = picker.render_tracked_lines();
    assert_ne!(tracked[row_at + 1].0, tracked[row_at].0);
    // 光标几何与渲染一致（光标行就是该行）。
    assert_eq!(picker.cursor_line(), row_at);

    // 畸形结果帧（非对象 / 缺 query）完全忽略，不 panic、不动行面。
    model.apply(&control(kind::RESUME_SEARCH_RESULTS, json!("nope")));
    model.apply(&control(
        kind::RESUME_SEARCH_RESULTS,
        json!({ "items": [] }),
    ));
    let picker = model.resume_picker().unwrap();
    assert_eq!(picker.row_count(), 1);
    assert!(picker.remote_hits.contains_key("s-body"));

    // 结果帧是**数据**事件：面板没打开时它绝不开面板（只有 `resume_picker` 能开）。
    let mut bare = TimelineModel::new();
    bare.apply(&control(
        kind::RESUME_SEARCH_RESULTS,
        json!({ "query": TOKEN, "revision": 7, "items": [] }),
    ));
    assert!(!bare.resume_picker_open());
}


#[test]
fn building_line_replaces_the_result_line_until_the_next_frame() {
    let mut model = open_model(payload());

    type_text(&mut model, TOKEN);
    response(
        &mut model,
        json!({ "query": TOKEN, "revision": 7, "items": [], "building": true }),
    );
    let text = lines_text(&model.resume_picker().unwrap().render_lines());
    assert!(text.contains("正在检索…"), "building line rendered: {text}");

    // 下一帧结果覆盖状态行（building 消失、片段出现）。
    push_results(
        &mut model,
        TOKEN,
        7,
        json!([{ "sessionId": "s-body", "snippet": format!("标记 {TOKEN}") }]),
    );
    let text = lines_text(&model.resume_picker().unwrap().render_lines());
    assert!(!text.contains("正在检索"), "结果帧覆盖 building: {text}");
    assert!(text.contains(TOKEN));

    // en locale 的同一行（探针可能抓 en 帧）。
    dsh_build_tui::i18n::set_locale(dsh_build_tui::i18n::Locale::En);
    response(
        &mut model,
        json!({ "query": TOKEN, "revision": 7, "items": [], "building": true }),
    );
    let text = lines_text(&model.resume_picker().unwrap().render_lines());
    assert!(text.contains("Searching…"), "{text}");
    dsh_build_tui::i18n::set_locale(dsh_build_tui::i18n::Locale::Zh);
}

#[test]
fn error_line_is_dim_and_the_local_filter_keeps_working() {
    let mut model = open_model(payload());

    type_text(&mut model, "plain_title");
    response(
        &mut model,
        json!({
            "query": "plain_title",
            "revision": 7,
            "items": [],
            "error": "全文搜索不可用：只按标题匹配"
        }),
    );
    let picker = model.resume_picker().unwrap();
    let lines = picker.render_lines();
    let text = lines_text(&lines);
    assert!(
        text.contains("全文搜索不可用：只按标题匹配"),
        "host error one-liner rendered: {text}"
    );
    let error_line = lines
        .iter()
        .find(|l| l.to_string().contains("全文搜索不可用"))
        .expect("error line");
    assert!(
        error_line.spans[0].style.fg.is_none()
            || error_line.spans[0].style.fg == Some(dsh_build_tui::theme::palette().tool_aux),
        "error line uses neutral secondary copy"
    );
    let palette = dsh_build_tui::theme::palette();
    if palette.warning != palette.tool_aux {
        assert_ne!(error_line.spans[0].style.fg, Some(palette.warning));
    }
    // 本地过滤照旧：错误不该让列表消失。
    assert_eq!(picker.row_count(), 1, "本地标题过滤继续兜底");
    assert_eq!(picker.selected_session_id().as_deref(), Some("s-title"));
}


#[test]
fn clearing_the_query_resets_the_remote_result_set() {
    let mut model = open_model(payload());

    type_text(&mut model, TOKEN);
    push_results(
        &mut model,
        TOKEN,
        7,
        json!([{ "sessionId": "s-body", "snippet": format!("标记 {TOKEN}") }]),
    );
    assert_eq!(model.resume_picker().unwrap().row_count(), 1);

    // 逐字退格回到空查询：每次退格都发一次请求，最后一次是空查询。
    let token_len = TOKEN.chars().count();
    let mut actions = Vec::new();
    for _ in 0..token_len {
        actions.extend(handle_resume_picker_key(
            &key(KeyCode::Backspace),
            &mut model,
        ));
    }
    assert_eq!(actions.len(), token_len);
    assert_eq!(actions.last().unwrap().query.as_deref(), Some(""));
    let picker = model.resume_picker().unwrap();
    assert_eq!(picker.query.text(), "");
    assert_eq!(picker.row_count(), 3, "空查询回到全量行表");
    assert!(picker.remote_hits.is_empty(), "远端结果集随查询清空");
    assert!(picker.remote_query.is_none());
    assert!(
        picker.row_snippet(&picker.sessions[1]).is_none(),
        "旧片段不残留"
    );
    // 清空后再退格：零动作（不发空请求）。
    assert!(handle_resume_picker_key(&key(KeyCode::Backspace), &mut model).is_empty());
}

// 过期帧

#[test]
fn stale_result_frames_are_ignored_completely() {
    let mut model = open_model(payload());

    type_text(&mut model, TOKEN);

    // 错误查询：整帧丢弃（不注解、不改状态行）。
    push_results(
        &mut model,
        "another-query",
        7,
        json!([{ "sessionId": "s-body", "snippet": "别的查询的片段" }]),
    );
    let picker = model.resume_picker().unwrap();
    assert!(picker.remote_hits.is_empty(), "query 不匹配 → 丢弃");
    assert_eq!(picker.row_count(), 0, "行面不动");

    // 错误 revision（载荷已重推过）：同样丢弃。
    push_results(
        &mut model,
        TOKEN,
        6,
        json!([{ "sessionId": "s-body", "snippet": "旧 revision 的片段" }]),
    );
    assert!(
        model.resume_picker().unwrap().remote_hits.is_empty(),
        "revision 不匹配 → 丢弃"
    );

    // 过期消息不能改变当前请求的状态。
    let previous = model.resume_picker().unwrap().search_status.clone();
    response(
        &mut model,
        json!({ "query": TOKEN, "revision": 6, "items": [], "building": true }),
    );
    assert_eq!(model.resume_picker().unwrap().search_status, previous);

    // 当前帧照常应用（证明上面的丢弃不是「怎么都不生效」）。
    push_results(
        &mut model,
        TOKEN,
        7,
        json!([{ "sessionId": "s-body", "snippet": format!("标记 {TOKEN}") }]),
    );
    assert_eq!(model.resume_picker().unwrap().row_count(), 1);
}


#[test]
fn repush_preserves_query_focus_cursor_and_reemits_the_search() {
    let mut model = open_model(payload());

    type_text(&mut model, "s-");
    // `↓` 转入列表（首项），再按两次 ↓ 到末行 —— 光标位置随重推保留。
    handle_resume_picker_key(&key(KeyCode::Down), &mut model);
    handle_resume_picker_key(&key(KeyCode::Down), &mut model);
    handle_resume_picker_key(&key(KeyCode::Down), &mut model);
    let cursor = model.resume_picker().unwrap().cursor;
    assert_eq!(cursor, 2, "重推前光标在末行");

    // 宿主重推（归档往返 / 刷新）：行表与 revision 换新，查询/聚焦/光标留下。
    model.apply(&control(
        kind::RESUME_PICKER,
        json!({
            "currentSessionId": "s-draft",
            "sessions": [
                { "sessionId": "s-draft", "title": "草稿会话", "draft": true },
                { "sessionId": "s-body", "draft": false, "cwd": "/tmp/proj" }
            ],
            "prompt": "选择要恢复的会话",
            "revision": 8,
            "tzOffsetMinutes": -480
        }),
    ));
    let picker = model.resume_picker().unwrap();
    assert_eq!(picker.query.text(), "s-", "查询保留");
    assert_eq!(picker.revision, Some(8), "revision 换成新载荷的");
    assert_eq!(picker.row_count(), 2, "行表换新（s-title 已不在载荷里）");
    assert_eq!(picker.cursor, 1, "光标夹取到新的可见行数内");
    assert!(
        picker
            .render_lines()
            .iter()
            .any(|line| line.to_string().contains('▌')),
        "重推保留直接查询"
    );

    // 保留的查询非空 → 恰好一次「用新 revision 重发搜索」。
    let action = model
        .take_pending_resume_search()
        .expect("re-push re-emits the search for the preserved query");
    assert_eq!(action.r#type, "resume-search");
    assert_eq!(action.query.as_deref(), Some("s-"));
    assert_eq!(action.revision, Some(8), "新 revision");
    assert!(model.take_pending_resume_search().is_none(), "只排一次");

    // 空查询的重推不发任何搜索请求。
    let mut model = open_model(payload());
    model.apply(&control(
        kind::RESUME_PICKER,
        json!({ "sessions": [{ "sessionId": "s-body" }], "revision": 9 }),
    ));
    assert!(
        model.take_pending_resume_search().is_none(),
        "空查询重推零请求"
    );

    // 搜索聚焦态同样是保留项（聚焦中重推不丢焦点）。
    let mut focused = open_model(payload());

    type_text(&mut focused, "s-");
    focused.apply(&control(
        kind::RESUME_PICKER,
        json!({ "sessions": [{ "sessionId": "s-body" }], "revision": 9 }),
    ));
    assert!(
        focused
            .resume_picker()
            .unwrap()
            .render_lines()
            .iter()
            .any(|line| line.to_string().contains('▌')),
        "聚焦态保留"
    );
    assert!(focused.take_pending_resume_search().is_some());
}

#[test]
fn only_current_search_results_can_make_a_snippet_match() {
    let mut model = open_model(payload());

    type_text(&mut model, TOKEN);
    push_results(
        &mut model,
        TOKEN,
        7,
        json!([{ "sessionId": "s-body", "snippet": format!("标记 {TOKEN}") }]),
    );
    assert_eq!(model.resume_picker().unwrap().row_count(), 1);

    // 契约：重推清片段 —— 新载荷不带 snippet 时，远端片段作废。
    model.apply(&control(
        kind::RESUME_PICKER,
        json!({ "sessions": [{ "sessionId": "s-body" }], "revision": 8 }),
    ));
    let picker = model.resume_picker().unwrap();
    assert!(picker.remote_hits.is_empty(), "重推清远端结果集");
    assert!(
        picker.row_snippet(&picker.sessions[0]).is_none(),
        "片段清空"
    );
    assert_eq!(picker.row_count(), 0, "查询仍在 → 无片段的行不再命中");

    // 列表行上的片段不能绕过宿主字段设置和当前查询版本。
    let mut carried = open_model(payload());

    type_text(&mut carried, TOKEN);
    carried.apply(&control(
        kind::RESUME_PICKER,
        json!({
            "sessions": [{ "sessionId": "s-body", "snippet": format!("标记 {TOKEN}") }],
            "revision": 8
        }),
    ));
    let picker = carried.resume_picker().unwrap();
    assert_eq!(picker.row_count(), 0);
    assert_eq!(picker.row_snippet(&picker.sessions[0]), None);
}


#[test]
fn filters_still_hide_rows_from_the_search() {
    let mut model = open_model(payload());

    type_text(&mut model, "s-");
    assert_eq!(model.resume_picker().unwrap().row_count(), 3);
    handle_resume_picker_key(&key(KeyCode::Down), &mut model);

    // 草稿条件：真会话行被滤镜隐掉 —— 即使查询命中它们的 id，滤镜隐掉的行
    // 对搜索同样不可见（滤镜是列表级事实）。
    handle_resume_picker_key(
        &KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL),
        &mut model,
    );
    let picker = model.resume_picker().unwrap();
    assert_eq!(picker.row_count(), 1);
    assert_eq!(picker.selected_session_id().as_deref(), Some("s-draft"));
    let text = lines_text(&picker.render_lines());
    assert!(
        !text.contains("s-body") && !text.contains("PLAIN_TITLE_FIXTURE"),
        "滤镜隐掉的行对搜索同样不可见: {text}"
    );
    // 远端命中也不能把滤镜隐掉的行拉回来。
    push_results(
        &mut model,
        "s-",
        7,
        json!([{ "sessionId": "s-body", "snippet": "s- 命中" }]),
    );
    let picker = model.resume_picker().unwrap();
    assert_eq!(picker.row_count(), 1, "远端命中不越滤镜");
    assert!(!lines_text(&picker.render_lines()).contains("s-body"));
}

#[test]
fn archive_still_works_on_a_search_filtered_real_row() {
    let mut model = open_model(payload());

    type_text(&mut model, "s-body");
    handle_resume_picker_key(&key(KeyCode::Down), &mut model);
    assert_eq!(
        model
            .resume_picker()
            .unwrap()
            .selected_session_id()
            .as_deref(),
        Some("s-body")
    );
    // 保留查询，两次 Ctrl+X 归档选中行。
    assert!(
        handle_resume_picker_key(
            &KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL),
            &mut model
        )
        .is_empty()
    );
    let action = handle_resume_picker_key(
        &KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL),
        &mut model,
    )
    .pop()
    .expect("the second Ctrl+X confirms");
    assert_eq!(action.r#type, "resume-archive");
    assert_eq!(action.session_id.as_deref(), Some("s-body"));
    assert!(model.resume_picker_open(), "归档后浮层保持打开");
    // Enter 仍只切换会话（携带非空 id）。
    let action = handle_resume_picker_key(&key(KeyCode::Enter), &mut model)
        .pop()
        .expect("Enter switches");
    assert_eq!(action.r#type, "resume-apply");
    assert_eq!(action.session_id.as_deref(), Some("s-body"));
}

/// 探针的第三段：`↓` 转入列表后**不再按 `/`**，直接退格清空 token、再打标题词、
/// 再 `↓` —— 面板全程不关，标题命中的行上屏。这是「查询没作废」的承重位：
/// `↓` 只把候选导航交回 Browse（保留查询词），文本键仍归查询行。
#[test]
fn probe_phase_three_backspaces_and_retypes_without_refocusing() {
    let mut model = open_model(payload());

    type_text(&mut model, TOKEN);
    assert!(handle_resume_picker_key(&key(KeyCode::Down), &mut model).is_empty());
    assert!(
        model
            .resume_picker()
            .unwrap()
            .render_lines()
            .iter()
            .any(|line| line.to_string().contains('▌'))
    );

    // 逐字退格清空（Browse 下文本键仍落回查询行）。
    let mut cleared = 0;
    for _ in 0..TOKEN.chars().count() {
        cleared += handle_resume_picker_key(&key(KeyCode::Backspace), &mut model).len();
    }
    assert_eq!(cleared, TOKEN.chars().count(), "每次退格一个请求");
    assert!(model.resume_picker().unwrap().query.is_empty());

    // 续打标题词：首字符把键盘拉回搜索行，其余照常入查询。
    let mut typed = Vec::new();
    for c in "PLAIN_TITLE_FIXTURE".chars() {
        typed.extend(handle_resume_picker_key(&line(c), &mut model));
    }
    assert_eq!(typed.len(), "PLAIN_TITLE_FIXTURE".chars().count());
    let picker = model.resume_picker().unwrap();
    assert_eq!(picker.query.text(), "PLAIN_TITLE_FIXTURE");
    assert!(
        picker
            .render_lines()
            .iter()
            .any(|line| line.to_string().contains('▌')),
        "打字自动回到搜索行"
    );
    // `↓` 转回列表：面板仍在、查询仍在、不发 resume-apply。
    assert!(handle_resume_picker_key(&key(KeyCode::Down), &mut model).is_empty());
    assert!(model.resume_picker_open(), "转回列表不关面板");
    assert_eq!(
        model.resume_picker().unwrap().query.text(),
        "PLAIN_TITLE_FIXTURE"
    );

    let rendered = render(&mut model);
    assert!(
        rendered.contains("PLAIN_TITLE_FIXTURE"),
        "query text on the frame: {rendered}"
    );
    assert!(
        rendered.matches("PLAIN_TITLE_FIXTURE").count() >= 2,
        "locally matched row on the frame (query + row title): {rendered}"
    );
    assert!(!rendered.contains("s-body"), "非命中行不上屏");
    handle_resume_picker_key(&key(KeyCode::Esc), &mut model);
    assert!(model.resume_picker().unwrap().query.is_empty());
    handle_resume_picker_key(&key(KeyCode::Esc), &mut model);
    assert!(!model.resume_picker_open());
}


mod frame {
    use std::io::{self, Write};

    use dsh_build_tui::terminal::Terminal;
    use ratatui::backend::{Backend, ClearType, WindowSize};
    use ratatui::buffer::{Buffer, Cell};
    use ratatui::layout::{Position, Rect, Size};
    use ratatui::{TerminalOptions, Viewport};

    #[derive(Clone, Default)]
    pub struct FrameBackend {
        pub(super) buf: Buffer,
    }

    impl FrameBackend {
        pub fn new(width: u16, height: u16) -> Self {
            Self {
                buf: Buffer::empty(Rect::new(0, 0, width, height)),
            }
        }

        /// 宽字的续格在后端是空白，只读取每个字素的首格。
        pub fn text(&self) -> String {
            use unicode_width::UnicodeWidthStr;
            let mut out = String::new();
            for y in 0..self.buf.area.height {
                let mut x = 0;
                while x < self.buf.area.width {
                    let glyph = self.buf[(x, y)].symbol();
                    out.push_str(glyph);
                    x += glyph.width().max(1) as u16;
                }
                assert_eq!(x, self.buf.area.width, "wide glyph crossed the right edge");
                out.push('\n');
            }
            out
        }
    }

    #[cfg(feature = "scrolling-regions")]
    fn scroll_region(
        buf: &mut ratatui::buffer::Buffer,
        region: std::ops::Range<u16>,
        n: u16,
        down: bool,
    ) {
        let width = buf.area.width as usize;
        let start = (width * region.start.min(buf.area.height) as usize).min(buf.content.len());
        let end = (width * region.end.min(buf.area.height) as usize).min(buf.content.len());
        let cells = width * n as usize;
        if end <= start {
            return;
        }
        if cells >= end - start {
            for cell in &mut buf.content[start..end] {
                *cell = ratatui::buffer::Cell::default();
            }
        } else if down {
            buf.content[start..end].rotate_right(cells);
            for cell in &mut buf.content[start..start + cells] {
                *cell = ratatui::buffer::Cell::default();
            }
        } else {
            buf.content[start..end].rotate_left(cells);
            for cell in &mut buf.content[end - cells..end] {
                *cell = ratatui::buffer::Cell::default();
            }
        }
    }

    impl Backend for FrameBackend {
        type Error = std::io::Error;

        #[cfg(feature = "scrolling-regions")]
        fn scroll_region_up(
            &mut self,
            region: std::ops::Range<u16>,
            n: u16,
        ) -> std::io::Result<()> {
            scroll_region(&mut self.buf, region, n, false);
            Ok(())
        }

        #[cfg(feature = "scrolling-regions")]
        fn scroll_region_down(
            &mut self,
            region: std::ops::Range<u16>,
            n: u16,
        ) -> std::io::Result<()> {
            scroll_region(&mut self.buf, region, n, true);
            Ok(())
        }
        fn draw<'a, I>(&mut self, content: I) -> io::Result<()>
        where
            I: Iterator<Item = (u16, u16, &'a Cell)>,
        {
            for (x, y, cell) in content {
                assert!(x < self.buf.area.width && y < self.buf.area.height);
                self.buf[(x, y)] = cell.clone();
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
        fn set_cursor_position<P: Into<Position>>(&mut self, _position: P) -> io::Result<()> {
            Ok(())
        }
        fn clear(&mut self) -> io::Result<()> {
            Ok(())
        }
        fn clear_region(&mut self, _clear_type: ClearType) -> io::Result<()> {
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
    }

    impl Write for FrameBackend {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    pub fn terminal(width: u16, height: u16) -> Terminal<FrameBackend> {
        Terminal::with_options(
            FrameBackend::new(width, height),
            TerminalOptions {
                viewport: Viewport::Fullscreen,
            },
        )
        .expect("terminal")
    }
}

/// 渲染一帧（130×40，PTY 探针同尺寸），返回整屏符号流；命中几何写回 model。
fn render(model: &mut TimelineModel) -> String {
    render_at(model, 130, 40).text()
}

fn render_at(model: &mut TimelineModel, width: u16, height: u16) -> frame::FrameBackend {
    use dsh_build_tui::tui::render_frame;
    use xai_ratatui_textarea::{TextArea, TextAreaState};

    let mut terminal = frame::terminal(width, height);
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
    terminal.backend().clone()
}

fn mouse_click(column: u16, row: u16) -> MouseEvent {
    MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column,
        row,
        modifiers: KeyModifiers::NONE,
    }
}

#[test]
fn clicking_the_search_row_focuses_it_and_typing_goes_to_the_query() {
    let mut model = open_model(payload());
    let _ = render(&mut model);
    let hit = model.resume_picker_hit().cloned().expect("hit geometry");
    let search_row = hit
        .rows
        .iter()
        .position(|row| *row == ResumeHitRow::Search)
        .expect("search row is clickable");
    assert!(
        handle_resume_picker_mouse(
            &mouse_click(hit.inner.x + 1, hit.inner.y + search_row as u16),
            &mut model
        )
        .is_empty(),
        "单击搜索行只聚焦"
    );
    assert!(
        model
            .resume_picker()
            .unwrap()
            .render_lines()
            .iter()
            .any(|line| line.to_string().contains('▌')),
        "mouse focuses search"
    );

    // 之后的按键进查询（就地验证「打字进查询」）；"s-" 仍命中三行 id。
    let actions = type_text(&mut model, "s-");
    assert_eq!(actions.len(), 2);
    assert_eq!(actions[1].query.as_deref(), Some("s-"));
    // 单击候选行 = 选中（不发动作）；命中几何每帧重建，重取一份当前帧的。
    let _ = render(&mut model);
    let hit = model.resume_picker_hit().cloned().expect("hit geometry");
    let (row_at, row_index) = hit
        .rows
        .iter()
        .enumerate()
        .find_map(|(at, row)| match row {
            ResumeHitRow::Row(index) => Some((at, *index)),
            _ => None,
        })
        .expect("candidate row");
    assert_eq!(row_index, 0, "首条候选行");
    assert!(
        handle_resume_picker_mouse(
            &mouse_click(hit.inner.x + 1, hit.inner.y + row_at as u16),
            &mut model
        )
        .is_empty()
    );
    assert_eq!(model.resume_picker().unwrap().cursor, 0);
    // 不可点击行（版本/搜索行之下的状态行等）零消费。
    assert!(
        handle_resume_picker_mouse(&mouse_click(hit.inner.x + 1, hit.inner.y), &mut model)
            .is_empty()
    );
}


/// 端到端按键序列 + 整帧断言：命中行在帧上，**其下 3 行内**出现含 token 的
/// 片段。
#[test]
fn whole_frame_probe_sequence_shows_the_query_row_and_the_snippet_line() {
    let mut model = open_model(payload());
    // `/` 聚焦 → 输入只存在于正文的 token → `↓` 转入列表（面板不关、查询仍在）。

    type_text(&mut model, TOKEN);
    assert!(handle_resume_picker_key(&key(KeyCode::Down), &mut model).is_empty());
    // 宿主回推该查询的命中（探针里由真实 FTS 索引给出）。
    push_results(
        &mut model,
        TOKEN,
        7,
        json!([{ "sessionId": "s-body", "snippet": format!("请记住这个标记 {TOKEN} 并复述") }]),
    );

    let rendered = render(&mut model);
    let rows: Vec<&str> = rendered.lines().collect();
    let row_at = rows
        .iter()
        .position(|text| text.contains("s-body"))
        .unwrap_or_else(|| panic!("matched row on the frame: {rendered}"));
    assert!(
        rows.iter().any(|text| text.contains(TOKEN)),
        "query text / snippet on the frame: {rendered}"
    );
    let window = rows[row_at..rows.len().min(row_at + 4)].join("\n");
    assert!(
        window.contains(TOKEN),
        "snippet within 3 lines under the row (row {row_at}): {window}"
    );
    assert!(
        rows[row_at + 1].contains(TOKEN),
        "snippet sits directly under its row line: {:?}",
        rows[row_at + 1]
    );
}

fn wire_fixture() -> serde_json::Value {
    let mut data: serde_json::Value = serde_json::from_str(include_str!(
        "../../../packages/dsh-build-plugin/tests/fixtures/resume-search.json"
    ))
    .unwrap();
    data["query"] = json!("迁移脚本 🚀 timeout");
    data["revision"] = json!(7);
    data
}

fn model_with_hits() -> TimelineModel {
    let mut rows = payload();
    rows["snapshotId"] = json!(5);
    rows["frameRevision"] = json!(7);
    rows["sessions"][2]["title"] = json!("短标题");
    rows["worktreeScopeReason"] = json!("current-not-git");
    let mut model = open_model(rows);
    let data = wire_fixture();
    type_text(&mut model, data["query"].as_str().unwrap());
    response(&mut model, data);
    model
}

fn ctrl(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::CONTROL)
}

#[test]
fn search_grid_keeps_both_highlights_the_focus_and_independent_coverage_at_two_widths() {
    use ratatui::style::Modifier;
    use unicode_width::UnicodeWidthStr;

    for width in [80, 44] {
        let mut model = model_with_hits();
        for more in [false, true] {
            if more {
                handle_resume_picker_key(&ctrl(KeyCode::End), &mut model);
            }
            let frame = render_at(&mut model, width, 24);
            let text = frame.text();
            let mut highlighted = Vec::<String>::new();
            let mut focus_rows = Vec::new();
            for y in 0..24 {
                let mut x = 0;
                let mut marking = false;
                while x < width {
                    let cell = &frame.buf[(x, y)];
                    let glyph = cell.symbol();
                    if glyph == "▎" {
                        assert!(!cell.modifier.contains(Modifier::REVERSED));
                        focus_rows.push(y as usize);
                    }
                    if cell.modifier.contains(Modifier::UNDERLINED) {
                        assert!(cell.modifier.contains(Modifier::BOLD));
                        if !marking {
                            highlighted.push(String::new());
                        }
                        highlighted.last_mut().unwrap().push_str(glyph);
                        marking = true;
                    } else {
                        marking = false;
                    }
                    x += glyph.width().max(1) as u16;
                }
            }
            assert_eq!(highlighted, ["迁移脚本 🚀", "timeout"]);
            assert_eq!(focus_rows.len(), 1);
            let focused = text.lines().nth(focus_rows[0]).unwrap();
            assert!(focused.contains(if more { "继续加载" } else { "s-body" }));
            for label in [
                "[回复] #42",
                "06:13",
                "继续加载 · 单击或 Enter",
                "还有更多",
                "Ctrl+N",
                "当前目录不是 Git 仓库",
                "索引未齐",
                "全库索引 3/8",
                "稍后自动复查",
            ] {
                assert!(text.contains(label), "{label} missing");
            }
            assert!(!text.contains('%'));
        }
    }
}

#[test]
fn snippets_clip_whole_graphemes_across_highlight_boundaries_and_keep_distant_hits() {
    use ratatui::style::Modifier;
    let mut model = open_model(payload());
    type_text(&mut model, TOKEN);
    push_results(
        &mut model,
        TOKEN,
        7,
        json!([{
            "sessionId": "s-body",
            "segments": [
                {"text": "first long paragraph\n\tand extra context 👨‍"},
                {"text": "👩", "highlight": true},
                {"text": "‍👧‍👦 and a very long intervening context followed by e"},
                {"text": "\u{0301} 🇨", "highlight": true},
                {"text": "🇳 last long paragraph"}
            ]
        }]),
    );
    let picker = model.resume_picker().unwrap();
    for width in 1..=90 {
        let rows = picker.render_lines_at(Some(width));
        let excerpt = rows.iter().find(|line| {
            line.spans
                .iter()
                .any(|s| s.style.add_modifier.contains(Modifier::UNDERLINED))
        });
        if width >= 16 {
            let line = excerpt.unwrap();
            assert!(line.width() <= width);
            let marked = line
                .spans
                .iter()
                .filter(|s| s.style.add_modifier.contains(Modifier::UNDERLINED))
                .map(|s| s.content.as_ref())
                .collect::<Vec<_>>();
            assert_eq!(marked, ["👨‍👩‍👧‍👦", "e\u{301} 🇨🇳"]);
            assert!(!line.to_string().contains(['\t', '\n']));
        } else if let Some(line) = excerpt {
            assert!(line.width() <= width);
            for glyph in ["👨‍👩‍👧‍👦", "e\u{301}", "🇨🇳"] {
                let others = line.to_string().replace(glyph, "");
                assert!(!others.contains(glyph.chars().last().unwrap()));
            }
        }
    }
}

fn mouse_on(model: &TimelineModel, target: ResumeHitRow) -> MouseEvent {
    let hit = model.resume_picker_hit().unwrap();
    let y = hit.rows.iter().position(|r| *r == target).unwrap();
    mouse_click(hit.inner.x + 2, hit.inner.y + y as u16)
}

fn click(model: &mut TimelineModel, mouse: MouseEvent) -> Vec<TuiAction> {
    let actions = handle_resume_picker_mouse(&mouse, model);
    let up = MouseEvent {
        kind: MouseEventKind::Up(MouseButton::Left),
        ..mouse
    };
    assert!(handle_resume_picker_mouse(&up, model).is_empty());
    actions
}

#[test]
fn only_the_live_button_loads_more_and_an_ordinary_row_still_needs_two_clicks() {
    let mut model = model_with_hits();
    render_at(&mut model, 44, 24);
    let button = mouse_on(&model, ResumeHitRow::More);
    response(&mut model, wire_fixture());
    assert!(click(&mut model, button).is_empty());
    render_at(&mut model, 44, 24);
    let action = click(&mut model, button).pop().unwrap();
    assert_eq!(action.r#type, "resume-search");
    assert_eq!(
        action.search_scope.unwrap().follow_up.as_deref(),
        Some("more")
    );
    assert!(click(&mut model, button).is_empty());
    assert!(model.resume_picker_open());
    let mut done = wire_fixture();
    done["hasMore"] = json!(false);
    response(&mut model, done);
    render_at(&mut model, 44, 24);
    assert!(
        !model
            .resume_picker_hit()
            .unwrap()
            .rows
            .contains(&ResumeHitRow::More)
    );
    let row = mouse_on(&model, ResumeHitRow::Row(0));
    assert!(click(&mut model, row).is_empty());
    let action = click(&mut model, row).pop().unwrap();
    assert_eq!(action.r#type, "resume-apply");
    assert_eq!(action.session_id.as_deref(), Some("s-body"));
}

#[test]
fn enter_on_more_and_ctrl_n_consume_one_page_and_f5_starts_a_new_query_lifetime() {
    for direct in [true, false] {
        let mut model = model_with_hits();
        let request = model.resume_picker().unwrap().search_request();
        let next = if direct {
            ctrl(KeyCode::Char('n'))
        } else {
            handle_resume_picker_key(&key(KeyCode::Down), &mut model);
            key(KeyCode::Enter)
        };
        let action = handle_resume_picker_key(&next, &mut model).pop().unwrap();
        let scope = action.search_scope.unwrap();
        assert_eq!(scope.follow_up.as_deref(), Some("more"));
        assert!(scope.result_frame_revision.is_some());
        assert_eq!(
            scope.query_revision,
            request.search_scope.unwrap().query_revision
        );
        assert!(handle_resume_picker_key(&next, &mut model).is_empty());
        assert!(model.resume_picker_open());
        let mut stalled = wire_fixture();
        stalled["stalled"] = json!(true);
        stalled["retryAfterMs"] = serde_json::Value::Null;
        response(&mut model, stalled);
        let text = lines_text(&model.resume_picker().unwrap().render_lines());
        assert!(text.contains("无新增") && text.contains("F5") && !text.contains("继续加载"));
        assert!(handle_resume_picker_key(&ctrl(KeyCode::Char('n')), &mut model).is_empty());
        let refresh = handle_resume_picker_key(&key(KeyCode::F(5)), &mut model)
            .pop()
            .unwrap();
        let fresh = refresh.search_scope.unwrap();
        assert_eq!(fresh.follow_up, None);
        assert_eq!(fresh.result_frame_revision, None);
        assert_eq!(fresh.query_revision, scope.query_revision + 1);
        assert_eq!(fresh.scope_revision, scope.scope_revision);
        assert_eq!(fresh.include_session_ids, scope.include_session_ids);
        assert_eq!(refresh.query, request.query);
    }
}

#[test]
fn expired_follow_up_keeps_hits_and_only_ends_the_matching_wait() {
    let mut model = model_with_hits();
    let action = handle_resume_picker_key(&ctrl(KeyCode::Char('n')), &mut model)
        .pop()
        .unwrap();
    let scope = action.search_scope.unwrap();
    let mut reply = json!({
        "query": action.query, "snapshotId": action.snapshot_id, "revision": action.revision,
        "queryRevision": scope.query_revision, "scopeRevision": scope.scope_revision,
        "sourceFrameRevision": scope.source_frame_revision, "followUpExpired": true,
        "resultFrameRevision": scope.result_frame_revision.unwrap() + 1,
    });
    model.apply(&control(kind::RESUME_SEARCH_RESULTS, reply.clone()));
    assert!(render_at(&mut model, 80, 24).text().contains("正在检索"));
    reply["resultFrameRevision"] = json!(scope.result_frame_revision);
    model.apply(&control(kind::RESUME_SEARCH_RESULTS, reply.clone()));
    let frame = render_at(&mut model, 80, 24).text();
    assert!(
        !frame.contains("正在检索") && frame.contains("续查已过期"),
        "{frame}"
    );
    assert_eq!(
        model
            .resume_picker()
            .unwrap()
            .selected_session_id()
            .as_deref(),
        Some("s-body")
    );
    handle_resume_picker_key(&key(KeyCode::F(5)), &mut model);
    model.apply(&control(kind::RESUME_SEARCH_RESULTS, reply));
    assert!(render_at(&mut model, 80, 24).text().contains("正在检索"));
}

#[test]
fn only_a_visible_unchanged_picker_may_consume_a_due_recheck() {
    let mut model = model_with_hits();
    let mut data = wire_fixture();
    data["retryAfterMs"] = json!(1);
    response(&mut model, data.clone());
    std::thread::sleep(std::time::Duration::from_millis(2));
    assert!(model.take_pending_resume_search().is_none());
    render_at(&mut model, 80, 24);
    handle_resume_picker_key(&ctrl(KeyCode::Char('o')), &mut model);
    assert!(model.take_pending_resume_search().is_none());
    handle_resume_picker_key(&key(KeyCode::Esc), &mut model);
    render_at(&mut model, 80, 24);
    let action = model.take_pending_resume_search().unwrap();
    let scope = action.search_scope.unwrap();
    assert_eq!(scope.follow_up.as_deref(), Some("retry"));
    assert!(scope.result_frame_revision.is_some());
    assert!(model.take_pending_resume_search().is_none());
    assert!(handle_resume_picker_key(&ctrl(KeyCode::Char('n')), &mut model).is_empty());
    for edit in [line('x'), key(KeyCode::Tab), key(KeyCode::Esc)] {
        let mut model = model_with_hits();
        response(&mut model, data.clone());
        render_at(&mut model, 80, 24);
        handle_resume_picker_key(&edit, &mut model);
        std::thread::sleep(std::time::Duration::from_millis(2));
        assert!(model.take_pending_resume_search().is_none());
    }
}

#[test]
fn empty_requires_an_exhausted_complete_query_and_a_complete_scope() {
    let mut model = open_model(payload());
    type_text(&mut model, TOKEN);
    for (mut status, label) in [
        (json!({}), "索引覆盖未知"),
        (json!({"building":true}), "正在检索"),
        (
            json!({"complete":false, "hasMore":true, "error":"索引未齐"}),
            "还有更多",
        ),
        (json!({"complete":true, "hasMore":true}), "继续加载"),
        (
            json!({"complete":true, "hasMore":false, "scopeIncomplete":true}),
            "范围未齐",
        ),
        (json!({"error":"检索中断"}), "检索中断"),
        (json!({"complete":true, "hasMore":false}), "当前条件无匹配"),
    ] {
        status["revision"] = json!(7);
        status["query"] = json!(TOKEN);
        status["items"] = json!([]);
        let more = status["hasMore"] == true;
        response(&mut model, status);
        let text = render_at(&mut model, 44, 24).text();
        assert!(text.contains(label), "{text}");
        assert_eq!(text.contains("当前条件无匹配"), label == "当前条件无匹配");
        assert_eq!(text.contains("继续加载"), more);
        assert!(!text.contains("全库索引") && !text.contains('%'));
    }
}

#[test]
fn a_catalog_deletion_retires_the_original_target_even_if_a_later_page_is_pending() {
    let mut model = model_with_hits();
    let mut rows = payload();
    rows["snapshotId"] = json!(5);
    rows["frameRevision"] = json!(8);
    rows["sessions"].as_array_mut().unwrap().remove(1);
    model.apply(&control(kind::RESUME_PICKER, rows.clone()));
    assert!(model.take_pending_resume_search().is_some());
    let mut data = wire_fixture();
    data["items"][0]["sessionId"] = json!("s-title");
    response(&mut model, data.clone());
    assert!(render_at(&mut model, 44, 24).text().contains("请重新选择"));
    assert!(handle_resume_picker_key(&key(KeyCode::Enter), &mut model).is_empty());
    rows["sessions"] = payload()["sessions"].clone();
    rows["frameRevision"] = json!(9);
    model.apply(&control(kind::RESUME_PICKER, rows));
    response(&mut model, wire_fixture());
    assert!(handle_resume_picker_key(&key(KeyCode::Enter), &mut model).is_empty());
    handle_resume_picker_key(&key(KeyCode::Down), &mut model);
    let action = handle_resume_picker_key(&key(KeyCode::Enter), &mut model)
        .pop()
        .unwrap();
    assert_eq!(action.session_id.as_deref(), Some("s-body"));
}
