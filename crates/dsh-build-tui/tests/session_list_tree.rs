//! `/resume` 面板重设计：Rust 树渲染与折叠。
//!
//! 钉住的合同（用户批准）：
//! - 父子树**默认展开**；`→`/`←`（`l`/`h` 同义）折叠/展开光标行子树；折叠集
//!   模态本地（重推保留、重开回默认展开）；
//! - 缩进树线、视觉缩进封顶 3 层 + `L<depth>`；搜索非空 → 整体退回平铺；
//! - 置顶段平铺。子会话在树、平铺和筛选中都保留 ↳ 及父会话信息；
//! - 当前会话是列表里的一行（`●` + 自己的 `◆`），页头「当前：…」面包屑已移除；
//! - 父行被**滤镜**藏起时子行降根显示并保留血缘尾巴（不悬空缩进）。

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::json;

use dsh_build_tui::resume_picker::{ResumeHitRow, ResumePicker};

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn line(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
}

fn open(payload: serde_json::Value) -> ResumePicker {
    ResumePicker::from_payload(&json!(payload)).expect("payload opens the picker")
}

fn visible_ids(picker: &ResumePicker) -> Vec<String> {
    picker
        .visible_rows()
        .map(|row| row.session_id.clone())
        .collect()
}

fn lines_text(picker: &ResumePicker) -> String {
    picker
        .render_lines()
        .iter()
        .map(|l| l.to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

/// 含指定子串的首条渲染行（行级断言用；夹具无 snippet 同名串）。
fn row_line<'a>(text: &'a str, needle: &str) -> &'a str {
    text.lines()
        .find(|l| l.contains(needle))
        .unwrap_or_else(|| panic!("no line contains {needle:?} in:\n{text}"))
}

/// 两层树 × 两个根的标准夹具（载荷序 = DFS 先序）：
///
/// ```text
/// root1
/// ├─ child1
/// │  └─ grand1
/// └─ child2
/// root2
/// └─ child3
/// ```
fn tree_payload() -> serde_json::Value {
    json!({
        "sessions": [
            {"sessionId": "root1", "title": "根一", "depth": 0, "childCount": 2},
            {"sessionId": "child1", "title": "子一", "depth": 1, "childCount": 1,
             "treeParentId": "root1", "parentSession": "root1"},
            {"sessionId": "grand1", "title": "孙一", "depth": 2, "childCount": 0,
             "treeParentId": "child1", "parentSession": "child1"},
            {"sessionId": "child2", "title": "子二", "depth": 1, "childCount": 0,
             "treeParentId": "root1", "parentSession": "root1"},
            {"sessionId": "root2", "title": "根二", "depth": 0, "childCount": 1},
            {"sessionId": "child3", "title": "子三", "depth": 1, "childCount": 0,
             "treeParentId": "root2", "parentSession": "root2"}
        ]
    })
}

/// 深链夹具：deep0 → … → deep5（depth 0..5，每层单子）。用于视觉封顶。
fn deep_payload() -> serde_json::Value {
    let rows: Vec<serde_json::Value> = (0..=5)
        .map(|i| {
            let mut row = json!({
                "sessionId": format!("deep{i}"),
                "title": format!("深{i}"),
                "depth": i,
                "childCount": if i < 5 { 1 } else { 0 },
            });
            if i > 0 {
                row["treeParentId"] = json!(format!("deep{}", i - 1));
                row["parentSession"] = json!(format!("deep{}", i - 1));
            }
            row
        })
        .collect();
    json!({"sessions": rows})
}


#[test]
fn subtrees_expand_by_default_and_collapse_expand_with_arrow_and_hl() {
    let mut picker = open(tree_payload());
    assert_eq!(
        visible_ids(&picker),
        vec!["root1", "child1", "grand1", "child2", "root2", "child3"],
        "默认展开整棵树"
    );
    let text = lines_text(&picker);
    assert!(text.contains("孙一") && text.contains("子三"));

    // `←` 折叠 root1：整棵子树消失，标记翻成 `+`。
    picker.handle_key(&key(KeyCode::Left));
    assert_eq!(visible_ids(&picker), vec!["root1", "root2", "child3"]);
    assert!(lines_text(&picker).contains("+ "), "折叠标记 +");
    assert_eq!(picker.selected_session_id().as_deref(), Some("root1"));

    // `→` 展开回来。
    picker.handle_key(&key(KeyCode::Right));
    assert_eq!(
        visible_ids(&picker),
        vec!["root1", "child1", "grand1", "child2", "root2", "child3"]
    );

    // ↓ 到 child1，`h` 折叠：孙行消失，光标留在 child1（当前父行）。
    picker.handle_key(&key(KeyCode::Down));
    assert_eq!(picker.selected_session_id().as_deref(), Some("child1"));
    picker.handle_key(&key(KeyCode::Left));
    assert_eq!(
        visible_ids(&picker),
        vec!["root1", "child1", "child2", "root2", "child3"]
    );
    assert_eq!(picker.selected_session_id().as_deref(), Some("child1"));

    // `l` 展开回来。
    picker.handle_key(&key(KeyCode::Right));
    assert_eq!(picker.row_count(), 6);

    // leaf 无动作：孙一上 `→`/`l`/`←`/`h` 都不改可见集。
    picker.handle_key(&key(KeyCode::Down));
    assert_eq!(picker.selected_session_id().as_deref(), Some("grand1"));
    for k in [key(KeyCode::Right), key(KeyCode::Left)] {
        picker.handle_key(&k);
    }
    assert_eq!(picker.row_count(), 6, "leaf keys are no-ops");
    assert!(picker.collapsed.is_empty());
}

#[test]
fn connectors_mark_last_child_and_ancestor_continuation_over_visible_rows() {
    let mut picker = open(tree_payload());
    // 默认展开：整棵树一次可见。
    assert_eq!(picker.row_count(), 6);
    let text = lines_text(&picker);
    // child1 有后续可见兄弟 child2 → `├─ `；child2 是末子 → `└─ `。
    assert!(row_line(&text, "子一").contains("├─ 子一"), "{text}");
    assert!(row_line(&text, "子二").contains("└─ 子二"), "{text}");
    // grand1 是末子 → `└─ `；其祖先 child1 有后续兄弟 → 续段 `│  `。
    assert!(row_line(&text, "孙一").contains("│  └─ 孙一"), "{text}");
    // child3 的祖先 root2 是**末根**（无后续兄弟）→ 续段为空格。
    assert!(row_line(&text, "子三").contains("   └─ 子三"), "{text}");
    assert!(
        !row_line(&text, "子三").contains('│'),
        "no continuation bar under a last root: {}",
        row_line(&text, "子三")
    );

    // 连接符按**可见序**判定：光标在 child1（cursor 1），`h` 折叠后孙行
    // 消失，其余行连接符不变。
    picker.handle_key(&key(KeyCode::Down));
    picker.handle_key(&key(KeyCode::Left));
    let text = lines_text(&picker);
    assert!(!text.contains("孙一"));
    assert!(row_line(&text, "子一").contains("├─ 子一"), "{text}");
    assert!(row_line(&text, "子二").contains("└─ 子二"), "{text}");
}


#[test]
fn visual_indent_caps_at_three_levels_and_marks_deeper_rows_with_l_depth() {
    let picker = open(deep_payload());
    assert_eq!(picker.row_count(), 6, "深链默认展开");
    let text = lines_text(&picker);

    let seg = "   ";
    // depth ≤ 3：真实层数缩进，无 L 标注。depth-3 行 = 两个空续段 + 连接符。
    let l3 = row_line(&text, "深3");
    assert!(l3.contains(&format!("{seg}{seg}└─ 深3")), "{l3}");
    assert!(!text.contains("L3 "), "depth 3 is not capped, no marker");

    // depth > 3：按 3 层缩进（与 depth-3 行同缩进），行首标 L<depth>。
    let l4 = row_line(&text, "深4");
    assert!(l4.contains("L4 "), "depth-4 row carries the L marker: {l4}");
    assert!(
        l4.contains(&format!("L4 {seg}{seg}└─ 深4")),
        "capped row keeps 3 visual levels: {l4}"
    );
    let l5 = row_line(&text, "深5");
    assert!(l5.contains("L5 "), "{l5}");
    assert!(l5.contains(&format!("L5 {seg}{seg}└─ 深5")), "{l5}");
    assert_ne!(l4, l5);
}


#[test]
fn detached_children_show_parent_while_tree_rows_use_only_the_branch() {
    let picker = open(json!({
        "sessions": [
            {"sessionId": "pinChild", "title": "被顶子", "depth": 1, "childCount": 0,
             "pinned": true, "parentSession": "pinRoot", "parentTitle": "被顶父"},
            {"sessionId": "pinRoot", "title": "被顶根", "depth": 0, "childCount": 0,
             "pinned": true},
            {"sessionId": "demoted", "title": "降根子", "depth": 0, "childCount": 0,
             "parentSession": "pinRoot", "parentTitle": "被顶父"},
            {"sessionId": "titled", "title": "有爹行", "depth": 0, "childCount": 0,
             "parentSession": "p9", "parentTitle": "还在爹"},
            {"sessionId": "orphan", "title": "孤儿行", "depth": 0, "childCount": 0,
             "parentSession": "gone"}
        ]
    }));
    assert_eq!(picker.row_count(), 5, "平铺段全可见");
    let text = lines_text(&picker);

    // 置顶行平铺，来源标记在标题前，置顶标记在标题后。
    let pin = row_line(&text, "被顶子");
    assert!(pin.contains("被顶子 *"), "置顶单色标记在标题后: {pin}");
    assert!(
        !pin.contains('├') && !pin.contains('└') && !pin.contains('│'),
        "{pin}"
    );
    assert!(
        pin.contains('↳') && pin.contains("被顶根 (pinRoot)"),
        "{pin}"
    );

    let demoted = row_line(&text, "降根子");
    assert!(
        demoted.contains('↳') && demoted.contains("被顶根 (pinRoot)"),
        "{demoted}"
    );
    let orphan = row_line(&text, "孤儿行");
    assert!(
        orphan.contains('↳') && orphan.contains("⎇ 父会话 gone"),
        "{orphan}"
    );
    let unknown = row_line(&text, "有爹行");
    assert!(
        unknown.contains('↳') && unknown.contains("⎇ 父会话 p9"),
        "{unknown}"
    );
    assert!(!unknown.contains("还在爹"), "{unknown}");

    let picker = open(tree_payload());
    let text = lines_text(&picker);
    let child = row_line(&text, "子一");
    assert!(child.contains("├─ 子一"), "{child}");
    assert!(
        !child.contains('↳') && !child.contains("根一 (root1)"),
        "{child}"
    );
}

#[test]
fn filtered_out_parent_demotes_the_child_with_lineage_info() {
    // 未读条件把父行筛掉、子行（未读）保留：子行降根显示并带父信息。
    let mut picker = open(json!({
        "sessions": [
            {"sessionId": "root", "title": "父会话", "depth": 0, "childCount": 1},
            {"sessionId": "kid", "title": "子会话", "depth": 1, "childCount": 0,
             "treeParentId": "root", "parentSession": "root",
             "parentTitle": "父会话", "unread": true}
        ]
    }));
    picker.handle_key(&KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    assert_eq!(visible_ids(&picker), vec!["kid"]);
    let text = lines_text(&picker);
    // 按血缘尾巴定位候选行（聚焦条件的提示行里也有「子会话」字样）。
    let kid = row_line(&text, "⎇ 父会话 父会话 (root)");
    assert!(
        !kid.contains('└') && !kid.contains('├'),
        "父行缺失时子行不悬空缩进: {kid}"
    );
    assert!(
        kid.contains('↳') && kid.contains("⎇ 父会话 父会话 (root)"),
        "保留父子信息: {kid}"
    );
}


#[test]
fn collapsed_set_survives_repush_and_resets_on_reopen() {
    let mut picker = open(tree_payload());
    // 折叠 root1 与 root2。
    picker.handle_key(&key(KeyCode::Left));
    picker.handle_key(&key(KeyCode::Down));
    picker.handle_key(&key(KeyCode::Left));
    assert!(picker.collapsed.contains("root1") && picker.collapsed.contains("root2"));
    assert_eq!(visible_ids(&picker), vec!["root1", "root2"], "两根折叠");

    // 同一次打开内的重推：行表替换，折叠集按 id 保留。
    assert_eq!(
        picker.apply_payload(&tree_payload()),
        Some(false),
        "已接收刷新且无查询不需重发搜索"
    );
    assert_eq!(visible_ids(&picker), vec!["root1", "root2"]);

    // 重推后已不存在的 id 被剪掉；仍在载荷的保留。
    let without_root2 = json!({
        "sessions": [
            {"sessionId": "root1", "title": "根一", "depth": 0, "childCount": 2},
            {"sessionId": "child1", "title": "子一", "depth": 1, "childCount": 1,
             "treeParentId": "root1"},
            {"sessionId": "grand1", "title": "孙一", "depth": 2, "childCount": 0,
             "treeParentId": "child1"},
            {"sessionId": "child2", "title": "子二", "depth": 1, "childCount": 0,
             "treeParentId": "root1"}
        ]
    });
    picker.apply_payload(&without_root2);
    assert!(picker.collapsed.contains("root1"), "surviving id kept");
    assert!(!picker.collapsed.contains("root2"), "gone ids are pruned");

    // 新出现的可折叠 id 默认展开（不在折叠集内）。
    let with_new = json!({
        "sessions": [
            {"sessionId": "root1", "title": "根一", "depth": 0, "childCount": 2},
            {"sessionId": "child1", "title": "子一", "depth": 1, "childCount": 0,
             "treeParentId": "root1"},
            {"sessionId": "child2", "title": "子二", "depth": 1, "childCount": 0,
             "treeParentId": "root1"},
            {"sessionId": "fresh", "title": "新根", "depth": 0, "childCount": 1},
            {"sessionId": "freshChild", "title": "新子", "depth": 1, "childCount": 0,
             "treeParentId": "fresh"}
        ]
    });
    picker.apply_payload(&with_new);
    assert_eq!(
        visible_ids(&picker),
        vec!["root1", "fresh", "freshChild"],
        "root1 stays collapsed, the fresh root defaults to expanded"
    );

    // 重开（from_payload）：新模态回默认展开。
    let reopened = open(tree_payload());
    assert!(reopened.collapsed.is_empty());
    assert_eq!(reopened.row_count(), 6);
}


#[test]
fn non_empty_search_flattens_and_clearing_restores_tree_with_collapsed_set() {
    let mut picker = open(tree_payload());
    // 折叠 root1，再搜索「子」：匹配行全部平铺可见、不缩进（折叠让路）。
    picker.handle_key(&key(KeyCode::Left));
    picker.handle_key(&line('子'));
    assert_eq!(picker.query.text(), "子", "非空查询 = 平铺态");
    assert_eq!(
        visible_ids(&picker),
        vec!["child1", "child2", "child3"],
        "search shows every matching row, ignoring folding"
    );
    let text = lines_text(&picker);
    for title in ["子一", "子二", "子三"] {
        let l = row_line(&text, title);
        assert!(
            !l.contains('├') && !l.contains('└') && !l.contains('│'),
            "{l}"
        );
    }
    // 非空查询保留，左右键移动文本光标。
    picker.handle_key(&key(KeyCode::Down));
    assert!(
        picker
            .render_lines()
            .iter()
            .any(|line| line.to_string().contains('▌'))
    );
    picker.handle_key(&key(KeyCode::Right));
    picker.handle_key(&key(KeyCode::Left));
    assert_eq!(
        picker.query.text(),
        "子",
        "tree keys stay swallowed in flat mode"
    );

    // 清空搜索：Esc 有词清空并回列表 → 恢复树态与折叠集（root1 仍折叠）。
    picker.handle_key(&key(KeyCode::Esc));
    assert!(
        picker
            .render_lines()
            .iter()
            .any(|line| line.to_string().contains('▌')),
        "清词后仍可直接输入查询"
    );
    assert!(picker.query.is_empty(), "清空查询 = 树态");
    assert_eq!(visible_ids(&picker), vec!["root1", "root2", "child3"]);
    assert!(!lines_text(&picker).contains("子一"));
    // 折叠集没被搜索破坏：清空后展开 root1 照常工作。
    picker.handle_key(&key(KeyCode::Right));
    assert_eq!(
        visible_ids(&picker),
        vec!["root1", "child1", "grand1", "child2", "root2", "child3"]
    );
}


#[test]
fn current_session_row_is_visible_marked_and_running() {
    let mut picker = open(json!({
        "sessions": [
            {"sessionId": "root", "title": "根会话", "depth": 0, "childCount": 1},
            {"sessionId": "cur", "title": "当前会话", "depth": 1, "childCount": 0,
             "treeParentId": "root", "parentSession": "root", "running": true,
             "lastOpenedAt": 900.0, "subtreeLastOpenedAt": 900.0},
            {"sessionId": "other", "title": "别的会话", "depth": 0, "childCount": 0,
             "lastOpenedAt": 100.0, "subtreeLastOpenedAt": 100.0}
        ],
        "currentSessionId": "cur"
    }));
    let text = lines_text(&picker);
    assert!(!text.contains("当前："), "页头独立当前行已移除: {text}");
    let current_line = row_line(&text, "当前会话");
    assert!(current_line.contains('●'), "当前行 `●`: {current_line}");
    assert!(current_line.contains('◆'), "运行菱形: {current_line}");
    assert!(
        current_line.contains("└─ "),
        "当前行保持树层级（默认展开）: {current_line}"
    );
    let other_line = row_line(&text, "别的会话");
    assert!(!other_line.contains('●'), "`●` 只挂当前行: {other_line}");

    // 向下选择另一会话，当前会话标记保持在原行。
    picker.handle_key(&key(KeyCode::Down));
    assert_eq!(picker.selected_session_id().as_deref(), Some("other"));
}


#[test]
fn mouse_hits_track_visible_rows_across_collapse() {
    let mut picker = open(tree_payload());
    // 默认展开：6 行全部可见，光标在 root1。
    let tracked = picker.render_tracked_lines();
    let row_hits: Vec<ResumeHitRow> = tracked
        .iter()
        .map(|(hit, _)| *hit)
        .filter(|hit| matches!(hit, ResumeHitRow::Row(_)))
        .collect();
    assert_eq!(row_hits.len(), 6, "one hit per visible row");
    for (pos, hit) in row_hits.iter().enumerate() {
        assert_eq!(hit, &ResumeHitRow::Row(pos), "hits are dense Row(pos)");
    }

    // 点击「孙一」所在行 → 光标移到该行（同一可见索引域）。
    let grand_pos = tracked
        .iter()
        .position(|(_, l)| l.to_string().contains("孙一"))
        .expect("grand1 rendered");
    assert_eq!(tracked[grand_pos].0, ResumeHitRow::Row(2));
    picker.handle_click(Some(tracked[grand_pos].0));
    assert_eq!(picker.selected_session_id().as_deref(), Some("grand1"));

    // 光标几何同步：cursor_line() 指向的物理行就是选中行。
    let tracked = picker.render_tracked_lines();
    let here = tracked.get(picker.cursor_line()).expect("cursor in range");
    assert_eq!(here.0, ResumeHitRow::Row(picker.cursor));
    assert!(here.1.to_string().contains("孙一"), "{:?}", here.1);

    // 折叠 child1 后行数收缩，命中面随之收缩：点击首行选中 root1。
    picker.handle_click(Some(ResumeHitRow::Row(1)));
    picker.handle_key(&key(KeyCode::Left));
    assert_eq!(picker.row_count(), 5);
    assert_eq!(picker.selected_session_id().as_deref(), Some("child1"));
    let tracked = picker.render_tracked_lines();
    assert_eq!(
        tracked
            .iter()
            .filter(|(hit, _)| matches!(hit, ResumeHitRow::Row(_)))
            .count(),
        5,
        "hit surface shrinks with the collapsed tree"
    );
    assert!(!tracked.iter().any(|(_, l)| l.to_string().contains("孙一")));
    picker.handle_click(Some(ResumeHitRow::Row(0)));
    assert_eq!(picker.selected_session_id().as_deref(), Some("root1"));
}
