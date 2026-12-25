//! `/resume` 面板重设计：状态字形（`●` 当前、`◆` 运行、`!`/`!n` 未读、
//! `?` 待确认）的 Rust 渲染面。
//!
//! 钉住的合同（用户批准）：
//! - 多状态可**叠加**：当前 + 运行 + 未读可以同时挂在同一行；归档行强制不亮
//!   未读（TS 侧恒不下发，Rust 回退列防畸形载荷）；
//! - 未读后代聚合：`!n` 优先于自身 `!`；折叠子树的新活动必须一眼可见；
//! - 字段可选、缺失即无字形；非法值不造字形（不得由缺省伪造状态）；
//! - 字形不破坏树几何（缩进/连接符/搜索平铺/命中几何）。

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

/// 含指定子串的**候选行**（按命中 id 定位，避开滤镜栏/图例/键位里的同名字串）。
fn row_line<'a>(picker: &'a ResumePicker, needle: &str) -> String {
    picker
        .render_tracked_lines()
        .into_iter()
        .filter(|(hit, _)| matches!(hit, ResumeHitRow::Row(_)))
        .map(|(_, line)| line.to_string())
        .find(|line| line.contains(needle))
        .unwrap_or_else(|| panic!("no session row contains {needle:?}"))
}

/// 两层树夹具：root1 聚合 1 条未读后代，child1 自身未读。
fn badge_tree_payload() -> serde_json::Value {
    json!({
        "sessions": [
            {"sessionId": "root1", "title": "根一", "depth": 0, "childCount": 1,
             "unreadDescendantCount": 1},
            {"sessionId": "child1", "title": "子一", "depth": 1, "childCount": 0,
             "treeParentId": "root1", "parentSession": "root1", "unread": true}
        ]
    })
}


#[test]
fn unread_badge_renders_and_descendant_count_takes_precedence() {
    let picker = open(json!({
        "sessions": [
            {"sessionId": "own", "title": "自身未读", "depth": 0, "childCount": 0,
             "unread": true},
            {"sessionId": "agg", "title": "聚合祖先", "depth": 0, "childCount": 0,
             "unreadDescendantCount": 2},
            {"sessionId": "both", "title": "both", "depth": 0, "childCount": 0,
             "unread": true, "unreadDescendantCount": 3},
            {"sessionId": "none", "title": "无字形", "depth": 0, "childCount": 0}
        ]
    }));
    let own = row_line(&picker, "自身未读");
    assert!(own.contains('!'), "own unread renders !: {own}");
    assert!(!own.contains("!2"), "{own}");
    let agg = row_line(&picker, "聚合祖先");
    assert!(agg.contains("!2"), "aggregate renders !n: {agg}");
    let both = row_line(&picker, "both");
    assert!(both.contains("!3"), "count wins when both set: {both}");
    let none = row_line(&picker, "无字形");
    assert!(!none.contains('!'), "absent fields render no glyph: {none}");
}

#[test]
fn malformed_badge_fields_degrade_to_no_badge() {
    let picker = open(json!({
        "sessions": [
            {"sessionId": "neg", "title": "负数", "depth": 0, "childCount": 0,
             "unreadDescendantCount": -2},
            {"sessionId": "str", "title": "字符串", "depth": 0, "childCount": 0,
             "unreadDescendantCount": "many"},
            {"sessionId": "strbool", "title": "假布尔", "depth": 0, "childCount": 0,
             "unread": "yes", "running": 1}
        ]
    }));
    for title in ["负数", "字符串", "假布尔"] {
        let l = row_line(&picker, title);
        assert!(
            !l.contains('!') && !l.contains('◆') && !l.contains('●') && !l.contains('?'),
            "非法值不造字形: {l}"
        );
    }
}


#[test]
fn folded_ancestor_still_shows_aggregated_unread_and_expand_keeps_tree_prefix() {
    let mut picker = open(badge_tree_payload());
    // 默认展开：父子都可见；root1 的聚合计数与 child1 的自身未读各自表达。
    assert_eq!(visible_ids(&picker), vec!["root1", "child1"]);
    let root = row_line(&picker, "根一");
    assert!(root.contains("!1"), "ancestor aggregate: {root}");

    picker.handle_key(&key(KeyCode::Left));
    assert_eq!(visible_ids(&picker), vec!["root1"], "折叠后只剩根行");
    let folded = row_line(&picker, "根一");
    assert!(
        folded.contains("!1"),
        "folded ancestor still shows the aggregate: {folded}"
    );

    // 展开：child1 出现，树线前缀仍在、字形随行。
    picker.handle_key(&key(KeyCode::Right));
    let child = row_line(&picker, "子一");
    assert!(
        child.contains("└─ 子一") && child.ends_with("  !"),
        "expanded child keeps the tree prefix and ends with its unread status: {child}"
    );
}

#[test]
fn badges_survive_search_flattening_and_fieldless_rows_stay_clean() {
    let mut picker = open(badge_tree_payload());
    picker.handle_key(&line('子'));
    assert_eq!(visible_ids(&picker), vec!["child1"], "搜索平铺只留命中行");
    let flat = row_line(&picker, "子一");
    assert!(
        flat.contains('!') && !flat.contains('├'),
        "search-flat keeps the glyph and drops the connector: {flat}"
    );

    let mut bare = open(json!({
        "sessions": [{"sessionId": "s1", "title": "素行", "depth": 0, "childCount": 0}]
    }));
    let bare_row = row_line(&bare, "素行");
    assert!(
        !bare_row.contains('!') && !bare_row.contains('◆') && !bare_row.contains('●'),
        "无字形载荷的行保持干净: {bare_row}"
    );
    bare.handle_key(&line('素'));
    assert!(!row_line(&bare, "素行").contains('!'));
}

#[test]
fn archived_rows_never_render_the_unread_badge_even_if_a_payload_says_so() {
    let mut picker = open(json!({
        "sessions": [
            {"sessionId": "gone", "title": "已归档行", "depth": 0, "childCount": 0,
             "archived": true, "unread": true, "unreadDescendantCount": 4},
            {"sessionId": "live", "title": "未归档行", "depth": 0, "childCount": 0,
             "archived": false, "unread": true}
        ]
    }));
    picker.handle_key(&key(KeyCode::Tab));
    assert_eq!(visible_ids(&picker), vec!["gone"]);
    let archived_row = row_line(&picker, "已归档行");
    assert!(
        archived_row.contains("已归档"),
        "定位到的是归档行: {archived_row}"
    );
    assert!(
        !archived_row.contains('!'),
        "archived rows are force-dark: {archived_row}"
    );

    let normal = open(json!({
        "sessions": [{"sessionId": "live", "title": "未归档行", "depth": 0,
                      "childCount": 0, "archived": false, "unread": true}]
    }));
    assert!(row_line(&normal, "未归档行").contains('!'));
}

#[test]
fn badge_only_frame_keeps_order_cursor_and_snippet_geometry() {
    dsh_build_tui::set_status_frame_for_tests(0);
    let mut picker = open(json!({
        "sessions": [
            {"sessionId": "a", "title": "行一", "depth": 0, "childCount": 0},
            {"sessionId": "b", "title": "行二", "depth": 0, "childCount": 0},
            {"sessionId": "c", "title": "行三", "depth": 0, "childCount": 0,
             "snippet": "命中片段"}
        ]
    }));
    picker.handle_key(&key(KeyCode::Down));
    picker.handle_key(&key(KeyCode::Down));
    assert_eq!(picker.selected_session_id().as_deref(), Some("c"));

    let badge_frame = json!({
        "sessions": [
            {"sessionId": "a", "title": "行一", "depth": 0, "childCount": 0,
             "unread": true},
            {"sessionId": "b", "title": "行二", "depth": 0, "childCount": 0,
             "running": true},
            {"sessionId": "c", "title": "行三", "depth": 0, "childCount": 0,
             "snippet": "命中片段", "unreadDescendantCount": 1}
        ]
    });
    let _ = picker.apply_payload(&badge_frame);
    assert_eq!(
        picker.selected_session_id().as_deref(),
        Some("c"),
        "徽标帧按 id 回定位，光标行不被字形挪动"
    );
    let lines = picker.render_lines();
    let at = |needle: &str| {
        lines
            .iter()
            .position(|l| l.to_string().contains(needle))
            .expect("row line present")
    };
    assert!(
        at("行一") < at("行二") && at("行二") < at("行三"),
        "载荷序保持"
    );
    assert!(row_line(&picker, "行一").contains('!'));
    assert!(row_line(&picker, "行二").contains('◆'));
    assert!(row_line(&picker, "行三").contains("!1"));
    let c_at = at("行三");
    assert!(
        lines[c_at + 1].to_string().contains("命中片段"),
        "snippet stays directly under its row: {:?}",
        lines[c_at + 1]
    );
}
