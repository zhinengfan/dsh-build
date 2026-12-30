//! Visible scope, search, and action contracts for the session picker.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::json;

use dsh_build_tui::dto::{PresentationEvent, kind};
use dsh_build_tui::resume_picker::{
    ResumeArchiveView, ResumeCondition, ResumeLocation, ResumePicker,
};
use dsh_build_tui::tui::{TimelineModel, handle_resume_picker_key};

fn control(kind_str: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(u32::MAX, kind_str, payload).with_control(true)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn line(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
}

fn ctrl(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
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

fn line_with<'a>(text: &'a str, needle: &str) -> &'a str {
    text.lines()
        .find(|line| line.contains(needle))
        .unwrap_or_else(|| panic!("no line contains {needle}: {text}"))
}

fn lines_text(picker: &ResumePicker) -> String {
    picker
        .render_lines()
        .iter()
        .map(|l| l.to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

/// 三类行的标准夹具：真会话 / 草稿 / 归档（载荷序即展示序）。
fn mixed_payload() -> serde_json::Value {
    json!({
        "sessions": [
            {"sessionId": "r1", "title": "真会话一", "draft": false},
            {"sessionId": "d1", "title": "草稿一", "draft": true},
            {"sessionId": "a1", "title": "归档一", "archived": true, "draft": false}
        ],
        "revision": 3
    })
}

fn tab(picker: &mut ResumePicker) {
    let action = picker.handle_key(&key(KeyCode::Tab));
    if picker.query.is_empty() {
        assert!(action.is_none());
    } else {
        let action = action.unwrap();
        assert_eq!(action.r#type, "resume-search");
        assert_eq!(action.query.as_deref(), Some(picker.query.text()));
    }
}

fn letters(picker: &mut ResumePicker, text: &str) {
    for character in text.chars() {
        assert_eq!(
            picker.handle_key(&line(character)).unwrap().r#type,
            "resume-search"
        );
    }
}

fn across_worktrees() -> serde_json::Value {
    json!({
        "projectScopeAvailable": true,
        "worktreeScopeAvailable": true,
        "sessions": [
            {"sessionId":"here", "title":"shared here", "unread":true, "inCurrentProject":true,"inCurrentWorktree":true},
            {"sessionId":"sibling", "title":"shared sibling","inCurrentProject":true,"inCurrentWorktree":false},
            {"sessionId":"elsewhere", "title":"shared elsewhere", "draft":false},
            {"sessionId":"other-draft", "title":"shared draft", "draft":true},
            {"sessionId":"old", "title":"shared archived", "archived":true,"inCurrentProject":true,"inCurrentWorktree":true}
        ]
    })
}

#[test]
fn four_scopes_keep_archive_rows_separate_without_reordering() {
    let payload = across_worktrees();
    let mut picker = open(payload);
    for expected in [
        vec!["here", "sibling"],
        vec!["here"],
        vec!["here", "sibling", "elsewhere"],
        vec!["old"],
        vec!["here", "sibling"],
    ] {
        assert_eq!(visible_ids(&picker), expected);
        assert_eq!(picker.sessions.len(), 5);
        tab(&mut picker);
    }
}

#[test]
fn site_and_condition_filters_compose_with_a_query() {
    let mut picker = open(across_worktrees());
    letters(&mut picker, "shared");
    assert_eq!(visible_ids(&picker), ["here", "sibling"]);
    picker.handle_key(&ctrl('u'));
    assert_eq!(visible_ids(&picker), ["here"]);
    tab(&mut picker);
    assert_eq!(visible_ids(&picker), ["here"]);
    tab(&mut picker);
    picker.handle_key(&ctrl('d'));
    assert_eq!(visible_ids(&picker), ["other-draft"]);
    picker.handle_key(&ctrl('d'));
    tab(&mut picker);
    assert_eq!(visible_ids(&picker), ["old"]);
    assert_eq!(picker.query.text(), "shared");
}

#[test]
fn body_only_search_requests_filter_ids_before_local_title_matching() {
    let mut data = across_worktrees();
    data["projectScopeIncomplete"] = json!(true);
    let mut picker = open(data);
    let scope = |picker: &ResumePicker| {
        assert_eq!(picker.row_count(), 0);
        picker.search_request().search_scope.unwrap()
    };
    picker.handle_paste("body only");
    assert_eq!(scope(&picker).include_session_ids, ["here", "sibling"]);
    assert!(scope(&picker).scope_incomplete);
    assert!(lines_text(&picker).contains("范围未齐"));
    tab(&mut picker);
    assert_eq!(scope(&picker).include_session_ids, ["here"]);
    assert!(!scope(&picker).scope_incomplete);
    tab(&mut picker);
    assert_eq!(
        scope(&picker).include_session_ids,
        ["here", "sibling", "elsewhere"]
    );
    picker.handle_key(&ctrl('u'));
    assert_eq!(scope(&picker).include_session_ids, ["here"]);
    picker.handle_key(&ctrl('d'));
    assert_eq!(scope(&picker).include_session_ids, ["other-draft"]);
    tab(&mut picker);
    assert!(scope(&picker).include_session_ids.is_empty());
    picker.handle_key(&ctrl('d'));
    assert_eq!(scope(&picker).include_session_ids, ["old"]);
}

#[test]
fn unavailable_location_is_an_explained_empty_scope() {
    let mut picker = open(json!({
        "projectScopeAvailable": true, "worktreeScopeAvailable": false,
        "worktreeScopeReason": "current-not-git",
        "sessions":[{"sessionId":"here","inCurrentProject":true},{"sessionId":"unknown"}]
    }));
    assert_eq!(visible_ids(&picker), ["here"]);
    tab(&mut picker);
    assert!(visible_ids(&picker).is_empty());
    assert!(lines_text(&picker).contains("工作树筛选不可用：当前目录不是 Git 仓库"));
    tab(&mut picker);
    assert_eq!(visible_ids(&picker), ["here", "unknown"]);
}

#[test]
fn same_life_preserves_filters_and_reopening_defaults_them() {
    let mut picker = open(mixed_payload());
    tab(&mut picker);
    picker.handle_key(&ctrl('u'));
    let mut refreshed = mixed_payload();
    refreshed["revision"] = json!(4);
    picker.apply_payload(&refreshed);
    assert_eq!(picker.archive_view, ResumeArchiveView::Archived);
    assert_eq!(picker.condition, ResumeCondition::Unread);
    let reopened = open(refreshed);
    assert_eq!(reopened.archive_view, ResumeArchiveView::Unarchived);
    assert_eq!(reopened.location, ResumeLocation::All);
    assert_eq!(reopened.condition, ResumeCondition::All);
}

#[test]
fn filter_relocates_visible_selection_then_clamps_if_hidden() {
    let mut picker = open(mixed_payload());
    assert_eq!(picker.selected_session_id().as_deref(), Some("r1"));
    picker.handle_key(&ctrl('d'));
    assert_eq!(picker.selected_session_id().as_deref(), Some("d1"));
    assert_eq!(picker.cursor, 0);
    tab(&mut picker);
    assert!(visible_ids(&picker).is_empty());
    assert_eq!(picker.cursor, 0);
    picker.handle_key(&ctrl('d'));
    assert_eq!(picker.selected_session_id().as_deref(), Some("a1"));
}

#[test]
fn scope_and_conditions_are_frozen_until_escape_dismisses_archive_confirmation() {
    let mut picker = open(mixed_payload());
    picker.handle_key(&ctrl('x'));
    assert_eq!(picker.archive_confirm.as_deref(), Some("r1"));
    tab(&mut picker);
    picker.handle_key(&ctrl('u'));
    assert_eq!(visible_ids(&picker), ["r1"]);
    assert_eq!(picker.archive_confirm.as_deref(), Some("r1"));
    picker.handle_key(&key(KeyCode::Esc));
    tab(&mut picker);
    assert_eq!(visible_ids(&picker), ["a1"]);
}

#[test]
fn bare_r_queries_and_does_not_jump_to_recency() {
    let mut picker = open(
        json!({"sessions":[{"sessionId":"first-r"},{"sessionId":"recent-r","lastOpenedAt":9999}]}),
    );
    letters(&mut picker, "r");
    assert_eq!(picker.selected_session_id().as_deref(), Some("first-r"));
    assert_eq!(visible_ids(&picker), ["first-r", "recent-r"]);
}

#[test]
fn only_archive_view_unarchives_in_one_action() {
    let mut picker = open(mixed_payload());
    assert!(picker.handle_key(&ctrl('r')).is_none());
    tab(&mut picker);
    let result = picker.handle_key(&ctrl('r')).unwrap();
    assert_eq!(result.r#type, "resume-unarchive");
    assert_eq!(result.session_id.as_deref(), Some("a1"));
    assert_eq!(result.revision, Some(3));
    assert!(!picker.closed);
}

#[test]
fn archive_requires_second_control_x_and_bare_x_is_search() {
    let mut picker = open(mixed_payload());
    assert!(picker.handle_key(&ctrl('x')).is_none());
    assert_eq!(picker.archive_confirm.as_deref(), Some("r1"));
    assert!(picker.handle_key(&line('x')).is_none());
    let result = picker.handle_key(&ctrl('x')).unwrap();
    assert_eq!(result.r#type, "resume-archive");
    assert_eq!(result.session_id.as_deref(), Some("r1"));
    letters(&mut picker, "x");
    assert_eq!(picker.query.text(), "x");
}

#[test]
fn retired_letters_and_prefixes_are_literal_search_input() {
    let mut picker = open(mixed_payload());
    letters(&mut picker, "paudxvfrlh/i");
    assert_eq!(picker.query.text(), "paudxvfrlh/i");
    assert!(picker.archive_confirm.is_none());
}

#[test]
fn pinning_preserves_the_query_and_ignores_unbound_control_keys() {
    let mut picker = open(
        json!({"sessions":[{"sessionId":"alpha","draft":false},{"sessionId":"beta","draft":true}],"revision":9}),
    );
    letters(&mut picker, "al");
    picker.handle_key(&key(KeyCode::Down));
    assert!(picker.handle_key(&ctrl('g')).is_none());
    let action = picker.handle_key(&ctrl('t')).unwrap();
    let encoded = serde_json::to_value(action).unwrap();
    assert_eq!(encoded["type"], "resume-toggle-pin");
    assert_eq!(encoded["sessionId"], "alpha");
    assert_eq!(encoded["revision"], 9);
    assert_eq!(picker.query.text(), "al");
}

#[test]
fn pin_refusals_are_local_for_draft_archived_and_empty() {
    let mut picker = open(mixed_payload());
    picker.handle_key(&ctrl('d'));
    assert_eq!(visible_ids(&picker), ["d1"]);
    assert!(picker.handle_key(&ctrl('t')).is_none());
    assert!(
        picker
            .notice
            .as_deref()
            .is_some_and(|message| message.contains("草稿会话不能置顶"))
    );
    picker.handle_key(&ctrl('d'));
    tab(&mut picker);
    assert!(picker.handle_key(&ctrl('t')).is_none());
    assert!(
        picker
            .notice
            .as_deref()
            .is_some_and(|message| message.contains("已归档会话不能置顶"))
    );
    let mut empty = open(json!({}));
    assert!(empty.handle_key(&ctrl('t')).is_none());
    assert!(
        empty
            .notice
            .as_deref()
            .is_some_and(|message| message.contains("没有可置顶的会话"))
    );
}

#[test]
fn pin_routes_through_the_modal_input_layer() {
    let mut model = TimelineModel::new();
    model.apply(&control(kind::RESUME_PICKER, mixed_payload()));
    let actions = handle_resume_picker_key(&ctrl('t'), &mut model);
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].r#type, "resume-toggle-pin");
    assert_eq!(actions[0].session_id.as_deref(), Some("r1"));
    assert!(model.resume_picker_open());
}

#[test]
fn arrows_fold_and_unfold_only_with_empty_search() {
    let mut picker = open(
        json!({"sessions":[{"sessionId":"root","title":"Atlas","childCount":1},{"sessionId":"child","title":"Atlas child","depth":1,"treeParentId":"root"}]}),
    );
    picker.handle_key(&key(KeyCode::Left));
    assert_eq!(visible_ids(&picker), ["root"]);
    letters(&mut picker, "Atlas");
    assert_eq!(visible_ids(&picker), ["root", "child"]);
    picker.handle_key(&key(KeyCode::Left));
    picker.handle_key(&line('!'));
    assert_eq!(picker.query.text(), "Atla!s");
    picker.handle_key(&key(KeyCode::Esc));
    assert_eq!(visible_ids(&picker), ["root"]);
    picker.handle_key(&key(KeyCode::Right));
    assert_eq!(visible_ids(&picker), ["root", "child"]);
}

#[test]
fn tab_wraps_both_ways_and_backtab_is_one_scope_step() {
    let mut picker = open(across_worktrees());
    picker.handle_key(&key(KeyCode::BackTab));
    assert_eq!(visible_ids(&picker), ["old"]);
    picker.handle_key(&key(KeyCode::BackTab));
    assert_eq!(visible_ids(&picker), ["here", "sibling", "elsewhere"]);
    tab(&mut picker);
    tab(&mut picker);
    assert_eq!(visible_ids(&picker), ["here", "sibling"]);
}

#[test]
fn unread_can_be_replaced_by_draft_and_toggled_back_to_unfiltered() {
    let mut picker = open(across_worktrees());
    tab(&mut picker);
    tab(&mut picker);
    picker.handle_key(&ctrl('u'));
    assert_eq!(visible_ids(&picker), ["here"]);
    picker.handle_key(&ctrl('d'));
    assert_eq!(visible_ids(&picker), ["other-draft"]);
    picker.handle_key(&ctrl('d'));
    assert_eq!(visible_ids(&picker), ["here", "sibling", "elsewhere"]);
}

#[test]
fn out_of_scope_rows_are_hidden_even_without_membership_information() {
    let mut picker = open(across_worktrees());
    assert!(!lines_text(&picker).contains("shared elsewhere"));
    tab(&mut picker);
    assert!(!lines_text(&picker).contains("shared sibling"));
    tab(&mut picker);
    assert!(lines_text(&picker).contains("shared elsewhere"));
}

#[test]
fn search_is_editable_before_and_after_tab() {
    let mut picker = open(across_worktrees());
    letters(&mut picker, "shar");
    tab(&mut picker);
    letters(&mut picker, "ed");
    assert_eq!(picker.query.text(), "shared");
    assert_eq!(visible_ids(&picker), ["here"]);
}

#[test]
fn detail_escape_precedes_query_clear_and_modal_close() {
    let mut picker = open(mixed_payload());
    letters(&mut picker, "真");
    picker.handle_key(&ctrl('o'));
    assert!(lines_text(&picker).contains("会话详情"));
    assert!(picker.handle_key(&key(KeyCode::Esc)).is_none());
    assert_eq!(picker.query.text(), "真");
    assert_eq!(
        picker
            .handle_key(&key(KeyCode::Esc))
            .unwrap()
            .query
            .as_deref(),
        Some("")
    );
    assert_eq!(
        picker.handle_key(&key(KeyCode::Esc)).unwrap().r#type,
        "resume-close"
    );
}

#[test]
fn empty_search_starts_with_cursor_before_placeholder() {
    let mut picker = open(mixed_payload());
    let text = lines_text(&picker);
    let search = line_with(&text, "搜索");
    assert!(search.find('▌').unwrap() < search.find("输入关键词").unwrap());
    letters(&mut picker, "ab");
    assert!(line_with(&lines_text(&picker), "搜索").contains("ab▌"));
}

#[test]
fn details_report_worktree_and_branch_including_detached_and_non_git() {
    let mut picker = open(json!({
        "sessions": [
            {"sessionId": "ok", "title": "甲", "cwd": "/repo/wt",
             "worktreePath": "/repo/wt", "gitBranch": "feature/login",
             "gitStatus": "ok"},
            {"sessionId": "detached", "title": "乙", "cwd": "/repo/wt2",
             "worktreePath": "/repo/wt2", "gitStatus": "detached"},
            {"sessionId": "plain", "title": "丙", "cwd": "/tmp/x",
             "gitStatus": "not-git"},
            {"sessionId": "mystery", "title": "丁"}
        ]
    }));

    picker.handle_key(&ctrl('o'));
    let text = lines_text(&picker);
    let worktree = line_with(&text, "工作树").to_string();
    let branch = line_with(&text, "Git 分支").to_string();
    assert!(worktree.contains("/repo/wt"), "{worktree}");
    assert!(branch.contains("feature/login"), "{branch}");
    let copied = picker.handle_key(&ctrl('y')).unwrap();
    assert_eq!(copied.text.as_deref(), Some("ok"));
    assert_eq!(copied.scope.as_deref(), Some("Session ID"));

    // detached：分支如实写 detached，不编造分支名。
    picker.handle_key(&key(KeyCode::Esc));
    picker.handle_key(&key(KeyCode::Down));
    picker.handle_key(&ctrl('o'));
    let text = lines_text(&picker);
    assert!(text.contains("detached HEAD"), "{text}");
    assert!(text.contains("/repo/wt2"), "{text}");

    // 非 Git：工作树与分支都写「非 Git 仓库」。
    picker.handle_key(&key(KeyCode::Esc));
    picker.handle_key(&key(KeyCode::Down));
    picker.handle_key(&ctrl('o'));
    let text = lines_text(&picker);
    assert_eq!(
        text.matches("非 Git 仓库").count(),
        2,
        "工作树与分支各一行: {text}"
    );
    assert!(text.contains("/tmp/x"), "目录仍在: {text}");

    // 无任何 Git 字段：写「未知」，不写空白。
    picker.handle_key(&key(KeyCode::Esc));
    picker.handle_key(&key(KeyCode::Down));
    picker.handle_key(&ctrl('o'));
    let text = lines_text(&picker);
    assert!(text.contains("工作树  未知"), "工作树未知如实写: {text}");
    assert!(text.contains("Git 分支  未知"), "分支未知如实写: {text}");
}
