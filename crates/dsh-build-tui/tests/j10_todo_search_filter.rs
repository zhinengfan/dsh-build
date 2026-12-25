//! Todo 面板支持搜索、过滤、跳转与复制。输入条独占键盘并处理 Esc。
//!
//! - Grok 源码（上游仓库，
//!   `crates/codegen/xai-grok-pager/src/views/list_pane/`）：`state/methods.rs`
//!   `1424`（输入条独占键盘）、`1500-1540`（Enter/Esc/Ctrl+C/Backspace 语义）、
//!   `1540-1575`（`/`、`f`、`n`/`N`）、`1632-1638`（`y`）、`1745-1794`
//!   （open/accept/cancel）、`1970-2014`（即时预演 + 搜索态增量跳）；
//!   `state/mod.rs:25-32`（MatchMode）、`:167-186`（InputBarMode）、
//!   `:104-116`（n/N 包绕）；`render.rs:499-556`（底条：开条左对齐标签 /
//!   已接受匹配器右对齐 dim）、`:356-390`（命中反显 overlay）；
//!   `views/todo_pane.rs:205-214`（Todo 只启用 search/filter/copy）、
//!   `:316-327`（matcher 建在 show_done 过滤集上）、`:334-345`（`h` 先于
//!   ListPane，无行不开条）。
//!
//! 每条键一条**能真的失败**的测试（变异 → 恰红 → 还原的读数归

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use dsh_build_tui::SharedState;
use dsh_build_tui::dto::{PresentationEvent, kind};
use dsh_build_tui::i18n::{k, tr};
use dsh_build_tui::tui::{TimelineModel, handle_key};
use dsh_build_tui::work_surfaces::{TodoInputMode, TodoItem, TodoMatchMode, TodoModel};
use ratatui::style::Modifier;
use serde_json::json;
use xai_ratatui_textarea::TextArea;

fn todo_model(items: &[(&str, &str)]) -> TodoModel {
    let mut model = TodoModel::default();
    model.apply(
        items
            .iter()
            .map(|(content, status)| TodoItem {
                content: (*content).into(),
                status: (*status).into(),
            })
            .collect(),
    );
    model.open_and_focus(); // Ctrl+T 开面 = 开 + 聚焦
    model
}

fn press(model: &mut TodoModel, code: KeyCode) {
    model.handle_key(&KeyEvent::new(code, KeyModifiers::NONE));
}

fn press_shift(model: &mut TodoModel, code: char) {
    model.handle_key(&KeyEvent::new(KeyCode::Char(code), KeyModifiers::SHIFT));
}

fn type_word(model: &mut TodoModel, word: &str) {
    for c in word.chars() {
        press(model, KeyCode::Char(c));
    }
}

/// dock 行文案（含底条）。
fn rows(model: &mut TodoModel) -> Vec<String> {
    model
        .dock_lines(8, 60, true)
        .into_iter()
        .map(|line| line.to_string())
        .collect()
}

/// dock 底行（输入条 / 匹配器状态行）文案。
fn bottom_row(model: &mut TodoModel) -> String {
    model
        .dock_lines(8, 60, true)
        .last()
        .map(|line| line.to_string())
        .unwrap_or_default()
}


#[test]
fn todo_slash_opens_a_search_bar_that_keeps_every_row_and_highlights_matches() {
    let mut todo = todo_model(&[
        ("alpha one", "pending"),
        ("beta", "pending"),
        ("alpha two", "pending"),
    ]);

    // 未按键：无底条（行数合同 = 纯条目行的 形态）。
    assert_eq!(todo.input_mode(), None);
    assert_eq!(rows(&mut todo).len(), 3, "no bar before `/`");

    press(&mut todo, KeyCode::Char('/'));
    assert_eq!(
        todo.input_mode(),
        Some(TodoInputMode::Search),
        "`/` enters the search sub-state"
    );
    assert_eq!(
        bottom_row(&mut todo),
        format!("{}▌", tr(k::LIST_SEARCH_LABEL)),
        "Grok `render_bottom_bar` 的左对齐标签（空查询）"
    );

    type_word(&mut todo, "alpha");
    assert_eq!(todo.query(), "alpha");
    assert_eq!(
        todo.matcher().map(|m| m.mode()),
        Some(TodoMatchMode::Search),
        "Search mode matcher is live while typing"
    );
    assert_eq!(todo.matcher().unwrap().match_count(), 2);
    // Search ≠ Filter：所有行仍在（Grok MatchMode::Search 语义）。
    let dock = rows(&mut todo);
    assert_eq!(dock.len(), 4, "3 rows + bottom bar");
    assert_eq!(
        todo.visible_items().len(),
        3,
        "search keeps every row visible"
    );
    assert!(
        dock.iter().any(|row| row.contains("beta")),
        "non-matching row is still listed in Search mode: {dock:?}"
    );
    // 命中高亮：Grok `render.rs:356-390` 的 REVERSED overlay。
    let highlighted = todo
        .dock_lines(8, 60, true)
        .into_iter()
        .filter(|line| {
            line.spans
                .iter()
                .any(|span| span.style.add_modifier.contains(Modifier::REVERSED))
        })
        .count();
    assert_eq!(
        highlighted, 2,
        "both `alpha` rows carry a reversed match span"
    );

    // Esc = Grok `cancel_input`：清词 + 清匹配器 + 关条，面板仍开（第一级）。
    assert!(todo.is_open() && todo.is_focused());
    press(&mut todo, KeyCode::Esc);
    assert_eq!(todo.input_mode(), None, "Esc closes the bar");
    assert_eq!(todo.matcher(), None, "Esc clears the accepted matcher");
    assert!(todo.query().is_empty());
    assert!(
        todo.is_open() && todo.is_focused(),
        "Esc rung 1 keeps the panel open"
    );
    assert_eq!(rows(&mut todo).len(), 3, "bar row is gone again");

    // Esc 阶梯第二级：无条无匹配器 → 收起面板（既有合同不变）。
    press(&mut todo, KeyCode::Esc);
    assert!(!todo.is_open(), "Esc rung 2 collapses the panel");
}


#[test]
fn todo_f_opens_a_filter_bar_that_hides_non_matching_rows_and_is_not_the_h_toggle() {
    let mut todo = todo_model(&[
        ("alpha one", "pending"),
        ("beta", "pending"),
        ("alpha two", "completed"),
    ]);

    press(&mut todo, KeyCode::Char('f'));
    assert_eq!(todo.input_mode(), Some(TodoInputMode::Filter));
    assert_eq!(
        bottom_row(&mut todo),
        format!("{}▌", tr(k::LIST_FILTER_LABEL)),
        "Grok filter bar label"
    );

    type_word(&mut todo, "alpha");
    assert_eq!(
        todo.matcher().map(|m| m.mode()),
        Some(TodoMatchMode::Filter)
    );
    // Filter ≠ Search：不命中的行被隐藏。
    let dock = rows(&mut todo);
    assert!(
        !dock.iter().any(|row| row.contains("beta")),
        "non-matching row is hidden in Filter mode: {dock:?}"
    );
    assert_eq!(todo.visible_items().len(), 2, "only the two `alpha` rows");

    // `f` 与 `h` 不混：查询过滤**不改** show_completed，标题不出现「已隐藏」
    // （`h` 的 计数语义不被新键改写）。
    let title = todo.title_line(200).to_string();
    assert!(
        !title.contains('+'),
        "query filtering must not feed the `h` hidden counter: {title}"
    );

    // Enter 采纳：关条但保留过滤（Grok `accept_input`），高亮关掉（全命中）。
    press(&mut todo, KeyCode::Enter);
    assert_eq!(todo.input_mode(), None);
    assert!(todo.matcher().is_some(), "accepted filter survives Enter");
    assert!(
        !todo.show_highlights(),
        "Filter accept turns highlights off"
    );
    assert_eq!(todo.visible_items().len(), 2);
    assert_eq!(
        bottom_row(&mut todo).trim(),
        format!("[{}: alpha]", tr(k::LIST_MODE_FILTER)),
        "accepted matcher shows the right-aligned dim status line"
    );

    // 已接受匹配器上的 Esc = 清除匹配器（不收起面板，Grok 普通模式 Esc 阶梯）。
    press(&mut todo, KeyCode::Esc);
    assert_eq!(todo.matcher(), None);
    assert_eq!(todo.visible_items().len(), 3, "filter cleared");
    assert!(todo.is_open(), "panel stays open on matcher clear");
}

/// 过滤态**先取锚点再重建命中集**。
///
/// 早先 `apply_input_buffer` 先 `rebuild_matches()` 再 `anchor_of_selected()`，
/// 锚点读的是**新**过滤集的第 `selected` 行：旧选中行明明仍命中也会被换成
/// 集合里的另一行（`Enter`/`y` 因此作用于错误条目）。本用例是
/// 非零选中序列，修复前恰红。
#[test]
fn todo_filter_keeps_the_selected_row_when_it_still_matches_after_a_nonzero_selection() {
    let mut todo = todo_model(&[
        ("zzz", "pending"),
        ("alpha one", "pending"),
        ("alpha two", "pending"),
    ]);

    // 先选中第二行 `alpha one`（selected = 1），再开过滤条。
    press(&mut todo, KeyCode::Down);
    assert_eq!(todo.selected(), 1);
    assert_eq!(todo.selected_text(), Some("alpha one"));

    press(&mut todo, KeyCode::Char('f'));
    assert_eq!(todo.input_mode(), Some(TodoInputMode::Filter));

    // 输入首个命中字符：旧选中行 `alpha one` **仍匹配**，选中必须留在它上面
    // （修复前取到新集合的第 1 行 = `alpha two`）。
    press(&mut todo, KeyCode::Char('a'));
    assert_eq!(todo.visible_items().len(), 2, "both `alpha` rows match");
    assert_eq!(
        todo.selected_text(),
        Some("alpha one"),
        "the still-matching selected row keeps its anchor"
    );

    // 采纳后 `Enter` 打开的是选中行 `alpha one` 的全文视图，不是邻居。
    press(&mut todo, KeyCode::Enter);
    let action = todo
        .handle_key(&KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
        .expect("Enter opens the selected row's viewer");
    assert_eq!(action.r#type, "todo-view-open");
    assert_eq!(
        action.text.as_deref(),
        Some("alpha one"),
        "Enter opens the originally selected row: {action:?}"
    );
}

/// （fresh Todo `-20261031T231757-38683bb0`）：过滤态选中「乙」
/// 后按 `Esc` 清匹配器，选中跳回首行「甲」。
///
/// 原因：`selected` 是**可见序**（`vis_map` 的下标）。Esc 只清匹配器、把 Filter
/// 的可见集放回全集，却仍按旧的可见序索引取新集合的同一格 —— 过滤时「乙」在
/// 可见序 0，放开后 0 是「甲」。合同是「保留当前选择项身份」（N「选择锚定（无
/// id）」用 `(content, k)`；Grok 按 `stable_id` 在 `prepare_layout` 里解析，
/// `state/methods.rs:725`），可见集一变就必须按身份重定位，不能复用旧下标。
#[test]
fn todo_clearing_an_accepted_filter_keeps_the_selected_row() {
    let mut todo = todo_model(&[
        ("甲 plain", "pending"),
        ("乙 的 second", "in_progress"),
        ("丙 plain", "completed"),
        ("丁 的 fourth", "in_progress"),
        ("戊 plain", "pending"),
    ]);

    press(&mut todo, KeyCode::Char('f'));
    type_word(&mut todo, "的");
    press(&mut todo, KeyCode::Enter);
    assert_eq!(todo.visible_items().len(), 2, "only the two matches");
    assert_eq!(todo.selected_text(), Some("乙 的 second"));

    // Esc 阶梯第 2 级：只清匹配器（面板保留）。
    press(&mut todo, KeyCode::Esc);
    assert_eq!(todo.matcher(), None);
    assert_eq!(todo.visible_items().len(), 5, "filter released");
    assert_eq!(
        todo.selected_text(),
        Some("乙 的 second"),
        "the selected row survives the filter release by identity, not by visible index"
    );
    assert_eq!(todo.selected(), 1, "乙 moves to its full-list index");
    // 同一份落点也进帧：`▎` 仍在乙行，不是首行甲。
    let dock = rows(&mut todo);
    assert!(
        dock[0].contains('甲') && !dock[0].starts_with('▎'),
        "{dock:?}"
    );
    assert!(
        dock[1].starts_with('▎') && dock[1].contains('乙'),
        "dock keeps the marker on 乙: {dock:?}"
    );
}

/// 同一个缺陷的第二条路径：Esc 在**过滤条内**取消（条内 Esc = 清词 + 清匹配
/// 器 + 关条）。这也会放开 Filter 可见集，落点必须同样按身份走。条内 `↑↓`
/// 归输入条（不是选择键），故先把选中行移到「丁」再开条。
#[test]
fn todo_escaping_the_filter_bar_keeps_the_selected_row() {
    let mut todo = todo_model(&[
        ("甲 plain", "pending"),
        ("乙 的 second", "in_progress"),
        ("丙 plain", "completed"),
        ("丁 的 fourth", "in_progress"),
        ("戊 plain", "pending"),
    ]);
    press(&mut todo, KeyCode::Down);
    press(&mut todo, KeyCode::Down);
    press(&mut todo, KeyCode::Down);
    assert_eq!(todo.selected_text(), Some("丁 的 fourth"));

    press(&mut todo, KeyCode::Char('f'));
    type_word(&mut todo, "的");
    assert_eq!(todo.visible_items().len(), 2);
    assert_eq!(
        todo.selected_text(),
        Some("丁 的 fourth"),
        "the still-matching selected row keeps its anchor inside the bar"
    );

    press(&mut todo, KeyCode::Esc);
    assert_eq!(todo.input_mode(), None);
    assert_eq!(todo.matcher(), None);
    assert_eq!(todo.visible_items().len(), 5);
    assert_eq!(
        todo.selected_text(),
        Some("丁 的 fourth"),
        "bar cancel keeps the selected row's identity"
    );
    assert_eq!(todo.selected(), 3);
}

/// 同一类落点的第三条路径：`h` 切换完成项显示（列表更新）。可见集一变，选中
/// 行身份必须存续；被 `h` 藏起来的选中行才回落同索引 clamp（本 note 的既有
/// 规则「内容找不到回落同索引 clamp」）。
#[test]
fn todo_h_toggle_keeps_the_selected_row() {
    let mut todo = todo_model(&[
        ("a", "pending"),
        ("done1", "completed"),
        ("b", "in_progress"),
        ("c", "pending"),
    ]);
    press(&mut todo, KeyCode::Down);
    press(&mut todo, KeyCode::Down);
    assert_eq!(todo.selected_text(), Some("b"));
    assert_eq!(todo.selected(), 2);

    press(&mut todo, KeyCode::Char('h'));
    assert_eq!(todo.show_done_items().len(), 3, "completed row hidden");
    assert_eq!(
        todo.selected_text(),
        Some("b"),
        "h keeps the selected row; the index follows it"
    );
    assert_eq!(todo.selected(), 1);

    // 再按一次恢复完成项：身份同样存续。
    press(&mut todo, KeyCode::Char('h'));
    assert_eq!(todo.show_done_items().len(), 4);
    assert_eq!(todo.selected_text(), Some("b"));
    assert_eq!(todo.selected(), 2);

    // 选中项自己被 `h` 藏起来：内容已不在可见集 → 同索引 clamp 接管同位置行
    // （本 note 的既有规则，不是身份锚定的反例）。
    let mut hidden = todo_model(&[
        ("a", "pending"),
        ("done1", "completed"),
        ("b", "in_progress"),
    ]);
    press(&mut hidden, KeyCode::Down);
    assert_eq!(hidden.selected_text(), Some("done1"));
    press(&mut hidden, KeyCode::Char('h'));
    assert_eq!(hidden.visible_items().len(), 2);
    assert_eq!(
        hidden.selected_text(),
        Some("b"),
        "a hidden selected row falls back to the same index"
    );
    assert_eq!(hidden.selected(), 1);
}


#[test]
fn todo_n_and_shift_n_jump_between_matches_in_both_modes_and_wrap_around() {
    let mut todo = todo_model(&[
        ("alpha a", "pending"),
        ("beta", "pending"),
        ("alpha b", "pending"),
        ("gamma", "pending"),
        ("alpha c", "pending"),
    ]);

    // 无匹配器时 `n`/`N` 零动作（Grok `matcher.is_some()` 门）。
    let before = todo.selected();
    press(&mut todo, KeyCode::Char('n'));
    press_shift(&mut todo, 'N');
    assert_eq!(
        todo.selected(),
        before,
        "`n`/`N` are inert without a matcher"
    );

    // Search 态：命中下标 [0,2,4]，选中已是命中 → 停在 0。
    press(&mut todo, KeyCode::Char('/'));
    type_word(&mut todo, "alpha");
    press(&mut todo, KeyCode::Enter);
    assert_eq!(
        todo.selected(),
        0,
        "already-matching selection does not move"
    );
    press(&mut todo, KeyCode::Char('n'));
    assert_eq!(todo.selected(), 2, "n → next match");
    press(&mut todo, KeyCode::Char('n'));
    assert_eq!(todo.selected(), 4, "n → last match");
    press(&mut todo, KeyCode::Char('n'));
    assert_eq!(todo.selected(), 0, "n wraps to the first match");
    press_shift(&mut todo, 'N');
    assert_eq!(todo.selected(), 4, "N wraps back to the last match");
    press_shift(&mut todo, 'N');
    assert_eq!(todo.selected(), 2, "N → previous match");

    // Filter 态：可见集就是命中集，n/N 仍在命中间走（含包绕）。
    let mut filtered = todo_model(&[
        ("alpha a", "pending"),
        ("beta", "pending"),
        ("alpha b", "pending"),
    ]);
    press(&mut filtered, KeyCode::Char('f'));
    type_word(&mut filtered, "alpha");
    press(&mut filtered, KeyCode::Enter);
    assert_eq!(filtered.visible_items().len(), 2);
    assert_eq!(filtered.selected(), 0);
    press(&mut filtered, KeyCode::Char('n'));
    assert_eq!(filtered.selected(), 1, "n moves inside the filtered set");
    press(&mut filtered, KeyCode::Char('n'));
    assert_eq!(filtered.selected(), 0, "n wraps inside the filtered set");
    press_shift(&mut filtered, 'N');
    assert_eq!(filtered.selected(), 1);
}


/// `y` 走**仓库既有复制通道**（`TuiAction::copy_scoped`）——端到端过
/// `tui::handle_key` 的 Todo 聚焦臂，动作落进同一 `SharedState` sink。
#[test]
fn todo_y_copies_the_selected_item_through_the_existing_copy_scoped_channel() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&PresentationEvent::new(1, kind::TURN, json!({ "turn": 1 })));
    model.apply(&PresentationEvent::new(
        2,
        kind::TODO_WRITE,
        json!({
            "todos": [
                { "content": "first item", "status": "pending" },
                { "content": "second item", "status": "pending" },
            ]
        }),
    ));
    // Ctrl+T 开面即聚焦（语义）。
    model.open_todo_panel();
    assert!(model.todo_focused());
    shared.sink.lock().unwrap().drain();

    // ↓ 选到第二项 → y 复制它（复制的是**当前选中项**，不是首项）。
    handle_key(
        &KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    handle_key(
        &KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    let actions = shared.sink.lock().unwrap().drain();
    assert_eq!(actions.len(), 1, "y emits exactly one action: {actions:?}");
    assert_eq!(actions[0].r#type, "copy");
    assert_eq!(actions[0].text.as_deref(), Some("second item"));
    assert_eq!(
        actions[0].scope.as_deref(),
        Some(tr(k::TODO_COPY_SCOPE)),
        "scope label folds at emit time like every other copy site"
    );

    // 面板仍在（复制不改可见性/焦点），且 `y` 不会外溢成 composer 输入。
    assert!(model.todo_focused() && model.todo_panel_open());
    assert!(
        textarea.text().is_empty(),
        "y never leaks into the composer"
    );
    assert!(shared.sink.lock().unwrap().drain().is_empty());
}
