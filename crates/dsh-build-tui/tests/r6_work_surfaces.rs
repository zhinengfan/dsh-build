use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use dsh_build_tui::SharedState;
use dsh_build_tui::dto::{PresentationEvent, TuiAction, kind};
use dsh_build_tui::tui::{TimelineModel, handle_key, viewer_modal_size};
use dsh_build_tui::work_surfaces::{
    JobSnapshot, SubagentSnapshot, TodoItem, TranscriptSnapshot, TranscriptUpdate,
    WorkSurfaceSnapshot,
};
use serde_json::json;
use unicode_width::UnicodeWidthStr;

fn event(seq: u32, event_kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, event_kind, payload)
}

fn snapshot(
    revision: u64,
    initial: bool,
    jobs: serde_json::Value,
    subagents: serde_json::Value,
) -> serde_json::Value {
    json!({
        "sessionId": "parent",
        "generation": 4,
        "revision": revision,
        "initial": initial,
        "jobs": jobs,
        "subagents": subagents,
    })
}

#[test]
fn todo_is_one_fold_and_turn_start_clears_the_standing_plan() {
    let mut model = TimelineModel::new();
    model.apply(&event(1, kind::TURN, json!({ "turn": 1 })));
    model.apply(&event(
        2,
        kind::TODO_WRITE,
        json!({ "todos": [{ "content": "ship it", "status": "in_progress" }] }),
    ));
    assert_eq!(model.presentation().todo().items()[0].content, "ship it");
    // （照抄 Grok）：todo_write 永不自动弹出面板。
    assert!(!model.presentation().todo().is_open());

    model.apply(&event(3, kind::TODO_WRITE, json!({ "todos": [] })));
    assert!(model.presentation().todo().items().is_empty());
    model.apply(&event(
        4,
        kind::TODO_WRITE,
        json!({
            "todos": [{ "content": "next", "status": "pending" }]
        }),
    ));
    model.apply(&event(5, kind::TURN, json!({ "turn": 2 })));
    assert!(model.presentation().todo().items().is_empty());
}

#[test]
fn todo_payload_is_lossless_serde_and_completed_items_can_be_hidden() {
    let items = vec![
        TodoItem {
            content: "中文计划".into(),
            status: "completed".into(),
        },
        TodoItem {
            content: "下一步".into(),
            status: "pending".into(),
        },
    ];
    let payload = json!({ "todos": items });
    let decoded: Vec<TodoItem> = serde_json::from_value(payload["todos"].clone()).unwrap();
    assert_eq!(decoded[0].content, "中文计划");
    let mut todo = dsh_build_tui::work_surfaces::TodoModel::default();
    todo.apply(decoded);
    // completed 默认可见（Grok show_done 默认 true）。
    assert_eq!(todo.visible_items().len(), 2);
    todo.toggle_completed();
    assert_eq!(todo.visible_items().len(), 1, "h hides done rows");
}

#[test]
fn job_snapshot_preserves_unknown_fields_via_flatten() {
    // A job carries a field the current DTO does not name. `#[serde(flatten)]`
    // must retain it in `extra` instead of silently dropping it on
    // deserialization (unknown / plugin data is never lost).
    let parsed: WorkSurfaceSnapshot = serde_json::from_value(snapshot(
        1,
        false,
        json!([{ "id": "j1", "kind": "future/tool", "label": "x", "status": "running", "origin": "background",
                 "startedAt": 10, "reported": false, "futureField": { "nested": true } }]),
        json!([]),
    ))
    .unwrap();
    let JobSnapshot { extra, .. } = &parsed.jobs[0];
    assert_eq!(
        extra.get("futureField"),
        Some(&json!({ "nested": true })),
        "unknown job fields survive the JS -> Rust serde path"
    );
}

#[test]
fn child_transcript_uses_independent_presentation_model_and_roundtrips_camel_case() {
    let child = SubagentSnapshot {
        provider: Some("fork".into()),
        result: None,
        can_send: true,
        can_stop: true,
        kind: "child".into(),
        id: "child-1".into(),
        activity: "running".into(),
        residency: None,
        turn: None,
        has_children: false,
        mode: "continuable".into(),
        label: Some("worker".into()),
        parent_id: Some("parent".into()),
        depth: 1,
        reason: None,
    };
    let transcript = TranscriptSnapshot {
        parent_session_id: "parent".into(),
        child_session_id: "child-1".into(),
        generation: 4,
        revision: 1,
        mode: "continuable".into(),
        label: Some("worker".into()),
        activity: "running".into(),
        theme: None,
        events: vec![event(
            1,
            kind::USER_MESSAGE,
            json!({ "content": "child log" }),
        )],
    };
    let encoded = serde_json::to_value(&transcript).unwrap();
    assert_eq!(encoded["parentSessionId"], "parent");
    assert_eq!(encoded["childSessionId"], "child-1");
    let decoded: TranscriptSnapshot = serde_json::from_value(encoded).unwrap();
    assert_eq!(decoded.events[0].payload["content"], "child log");

    // Live append DTO: the same camelCase JS -> Rust path, with the optional
    // catalog facts and the newly durable projected events.
    let update = TranscriptUpdate {
        parent_session_id: "parent".into(),
        child_session_id: "child-1".into(),
        generation: 4,
        revision: 2,
        mode: Some("continuable".into()),
        label: Some("worker".into()),
        activity: "inactive".into(),
        theme: None,
        events: vec![event(
            2,
            kind::ASSISTANT_MESSAGE,
            json!({ "content": "child live append" }),
        )],
    };
    let encoded_update = serde_json::to_value(&update).unwrap();
    assert_eq!(encoded_update["childSessionId"], "child-1");
    assert_eq!(encoded_update["activity"], "inactive");
    let decoded_update: TranscriptUpdate = serde_json::from_value(encoded_update).unwrap();
    assert_eq!(
        decoded_update.events[0].payload["content"],
        "child live append"
    );

    let mut model = TimelineModel::new();
    model.apply(
        &event(
            u32::MAX,
            kind::CHAT_START,
            json!({
                "sessionId": "parent", "generation": 4
            }),
        )
        .with_control(true),
    );
    model.apply(
        &event(
            u32::MAX,
            kind::WORK_SURFACE_SNAPSHOT,
            snapshot(
                1,
                true,
                json!([]),
                json!([serde_json::to_value(child).unwrap()]),
            ),
        )
        .with_control(true),
    );
    model.apply(
        &event(
            u32::MAX,
            kind::SUBAGENT_TRANSCRIPT,
            serde_json::to_value(transcript).unwrap(),
        )
        .with_control(true),
    );
    assert!(model.transcript_open());
    assert!(
        model
            .transcript_lines(80, 10)
            .iter()
            .any(|line| line.to_string().contains("child log"))
    );
}

#[test]
fn actions_use_stable_job_and_child_ids() {
    let job = serde_json::to_value(TuiAction::job_kill("job-1")).unwrap();
    assert_eq!(job["type"], "job-kill");
    assert_eq!(job["jobId"], "job-1");
    let child = serde_json::to_value(TuiAction::subagent_interrupt("child-1")).unwrap();
    assert_eq!(child["childSessionId"], "child-1");
    let transcript = serde_json::to_value(TuiAction::subagent_transcript_open("child-1")).unwrap();
    assert_eq!(transcript["childSessionId"], "child-1");
    let close = serde_json::to_value(TuiAction::subagent_transcript_close("child-1")).unwrap();
    assert_eq!(close["type"], "subagent-transcript-close");
    assert_eq!(close["childSessionId"], "child-1");
}

#[test]
fn background_shell_action_is_explicit_and_preserves_foreground_default() {
    let foreground = TuiAction::shell_execute("s1", "echo hi");
    assert_eq!(foreground.background, None);
    let background = TuiAction::shell_execute_background("s2", "echo hi");
    assert_eq!(background.background, Some(true));
}

#[test]
fn todo_replay_live_and_resync_folds_stay_equivalent() {
    // §3: replay (fresh model over the whole durable log), live (incremental
    // apply) and resync (fresh model over the resync snapshot = the same log)
    // run the SAME fold — identical items, plan state and visibility.
    let events = [
        event(1, kind::TURN, json!({ "turn": 1 })),
        event(
            2,
            kind::TODO_WRITE,
            json!({ "todos": [
            { "content": "探测", "status": "completed" },
            { "content": "实施", "status": "in_progress" },
        ] }),
        ),
        event(
            3,
            kind::TODO_WRITE,
            json!({ "todos": [
            { "content": "实施", "status": "in_progress" },
            { "content": "收口", "status": "pending" },
        ] }),
        ),
    ];
    let todo_view = |model: &TimelineModel| {
        (
            model.presentation().todo().items().to_vec(),
            model.presentation().todo().is_open(),
            model.presentation().todo().is_focused(),
        )
    };
    // Live: event-by-event with render observations in between.
    let mut live = TimelineModel::new();
    for e in &events {
        live.apply(e);
        let _ = live.presentation().nodes().len();
    }
    // Replay / resync: a fresh model over the complete event list — the
    // resync path feeds the identical list through the identical fold.
    let mut resync = TimelineModel::new();
    for e in &events {
        resync.apply(e);
    }
    assert_eq!(
        todo_view(&live),
        todo_view(&resync),
        "replay == live parity"
    );
    // Last write wins within one fold.
    assert_eq!(live.presentation().todo().items().len(), 2);
    assert_eq!(live.presentation().todo().items()[1].content, "收口");
}

#[test]
fn todo_apply_never_touches_visibility_and_manual_state_persists() {
    let mut model = TimelineModel::new();
    model.apply(&event(1, kind::TURN, json!({ "turn": 1 })));
    model.apply(&event(
        2,
        kind::TODO_WRITE,
        json!({ "todos": [
        { "content": "one", "status": "in_progress" }
    ] }),
    ));
    // 数据落地不开面（Grok update_todos 只替换数据）。
    assert!(!model.presentation().todo().is_open());
    model.presentation_mut().todo_mut().open_and_focus();
    assert!(model.presentation().todo().is_open());
    // 后续 whole-list 快照不改变可见性（Grok：update 不动 overlay 状态）。
    model.apply(&event(
        3,
        kind::TODO_WRITE,
        json!({ "todos": [
        { "content": "one", "status": "in_progress" },
        { "content": "two", "status": "pending" }
    ] }),
    ));
    assert!(
        model.presentation().todo().is_open(),
        "manual open persists across plan updates"
    );
    // 用户关闭后同样跨更新持续；turn/start 清空 fold 时才复位（durable
    // whole-list 生命周期， 合同不变）。
    model.presentation_mut().todo_mut().close();
    model.apply(&event(
        4,
        kind::TODO_WRITE,
        json!({ "todos": [
        { "content": "next plan", "status": "pending" }
    ] }),
    ));
    assert!(
        !model.presentation().todo().is_open(),
        "manual close persists too"
    );
    model.apply(&event(5, kind::TURN, json!({ "turn": 2 })));
    assert!(
        model.presentation().todo().items().is_empty(),
        "turn start still clears the standing plan fold"
    );
}

#[test]
fn todo_progress_is_bounded_and_keeps_counts_when_narrow() {
    let mut todo = dsh_build_tui::work_surfaces::TodoModel::default();
    todo.apply(
        (0..12)
            .map(|i| TodoItem {
                content: format!("任务 {i} · 中文宽度截断验证"),
                status: "pending".into(),
            })
            .collect(),
    );
    for width in [16, 40, 80] {
        let line = todo.progress_line(width).unwrap();
        let text = line.to_string();
        assert!(UnicodeWidthStr::width(text.as_str()) <= width);
        assert!(text.contains("12") && !text.contains("任务"), "{text}");
    }
    assert!(!todo.is_open() && !todo.is_focused());
    todo.open_and_focus();
    assert!(todo.progress_line(80).is_none());
    todo.close();
    assert!(todo.progress_line(80).is_some());
    todo.clear();
    assert!(todo.progress_line(80).is_none());
}

#[test]
fn non_turn_todo_snapshot_does_not_claim_main_keyboard() {
    let mut model = TimelineModel::new();
    model.apply(&event(u32::MAX, kind::SCREEN_MODE, json!({"mode":"minimal"})).with_control(true));
    model.apply(&event(
        1,
        kind::TODO_WRITE,
        json!({"todos":[{"content":"stored plan","status":"pending"}]}),
    ));
    assert!(!model.todo_panel_open() && !model.todo_focused());
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    handle_key(
        &KeyEvent::new(KeyCode::Char('z'), KeyModifiers::NONE),
        &dsh_build_tui::SharedState::new(),
        &mut textarea,
        &mut model,
    );
    assert_eq!(textarea.text(), "z");
    assert_eq!(
        model.presentation().todo().items()[0].content,
        "stored plan"
    );
}

#[test]
fn todo_row_budget_is_display_columns_and_keeps_the_ellipsis_visible() {
    // 静态反例：未聚焦前缀 2 列 + glyph/空格 2 列 + 五个汉字 10 列
    // = 14 列，预算 10；旧实现按字符数截到「5 个汉字 + 省略号」，把单行 dock 行
    // 撑到 14 列，末端省略号被 frame 裁掉（截断因此不可见）。
    let mut todo = dsh_build_tui::work_surfaces::TodoModel::default();
    todo.apply(vec![TodoItem {
        content: "五个汉字啊".into(),
        status: "pending".into(),
    }]);
    todo.open_and_focus();
    let line = todo.dock_lines(1, 10, true).remove(0);
    let text = line.to_string();
    let cols = UnicodeWidthStr::width(text.as_str());
    assert!(
        cols <= 10,
        "dock row fits its column budget ({cols} <= 10): {text:?}"
    );
    assert!(text.starts_with("▎ "), "focused marker stays: {text:?}");
    assert!(text.contains('□'), "status glyph stays: {text:?}");
    assert!(
        text.trim_end().ends_with('…'),
        "the ellipsis is inside the budget (truncation visible): {text:?}"
    );
    // 选中行是整行焦点带：补满面板宽度，非颜色 `▎` 仍在。
    assert_eq!(line.width(), 10, "focus band reaches the pane edge");
    assert_eq!(
        line.style.bg,
        Some(dsh_build_tui::theme::selection_row_bg()),
        "selected Todo row uses the shared focus fill"
    );

    // 完整放得下时不加省略号（不虚报截断）。
    let mut short = dsh_build_tui::work_surfaces::TodoModel::default();
    short.apply(vec![TodoItem {
        content: "短".into(),
        status: "pending".into(),
    }]);
    short.open_and_focus();
    let text = short.dock_lines(1, 10, true).remove(0).to_string();
    assert!(
        !text.contains('…'),
        "no ellipsis when the text fits: {text:?}"
    );
    assert!(UnicodeWidthStr::width(text.as_str()) <= 10, "{text:?}");
}

#[test]
fn todo_truncation_never_splits_a_grapheme_cluster() {
    // 原语（cluster 感知截断）在 预算里的直接后果：ZWJ 家庭脚注
    // （👩💻 = 1 簇 / 2 列）永不被剖成半簇，省略号仍在预算内。
    let mut todo = dsh_build_tui::work_surfaces::TodoModel::default();
    todo.apply(vec![TodoItem {
        content: "👩💻".repeat(6),
        status: "pending".into(),
    }]);
    todo.open_and_focus();
    let text = todo.dock_lines(1, 10, true).remove(0).to_string();
    assert!(UnicodeWidthStr::width(text.as_str()) <= 10, "{text:?}");
    let body = text
        .trim_end()
        .strip_prefix("▎ □ ")
        .expect("lead marker + glyph");
    let kept = body.strip_suffix('…').expect("truncation ellipsis");
    // 只保留整簇：👩💻（多个 scalar 组成一簇）不被剖成半簇。
    // （`UnicodeWidthStr::width` 对 ZWJ 序列按标量求和，属保守高估：行只会更窄，
    // 不会越过预算。）
    const CLUSTER: &str = "👩💻";
    assert!(
        !kept.is_empty() && kept.chars().count() % CLUSTER.chars().count() == 0,
        "only whole clusters are kept: {text:?}"
    );
    assert_eq!(
        kept,
        CLUSTER.repeat(kept.chars().count() / CLUSTER.chars().count()),
        "clusters stay intact: {text:?}"
    );
}

#[test]
fn all_completed_items_stay_visible_and_count_placeholders_follow_grok() {
    let mut todo = dsh_build_tui::work_surfaces::TodoModel::default();
    todo.apply(vec![
        TodoItem {
            content: "done".into(),
            status: "completed".into(),
        },
        TodoItem {
            content: "also done".into(),
            status: "completed".into(),
        },
    ]);
    // completed 默认可见 —— 全完成不收起、不产摘要行（rev 6：
    // Grok 无摘要行）。未打开时依然静默（可见性纯手动）。
    assert!(!todo.is_open());
    assert!(todo.progress_line(40).is_some());
    todo.open_and_focus();
    let lines = todo.dock_lines(8, 40, false);
    assert_eq!(lines.len(), 2, "completed items stay visible: {lines:?}");
    assert!(
        lines.iter().all(|l| l.to_string().contains("✓")),
        "completed glyph renders: {lines:?}"
    );
    // 过滤后无行可显时的计数占位文案（Grok 空态文案中文版）。
    todo.toggle_completed();
    assert_eq!(
        todo.dock_lines(8, 40, false)[0].to_string(),
        "全部完成。",
        "all-done placeholder"
    );
    let mut mixed = dsh_build_tui::work_surfaces::TodoModel::default();
    mixed.apply(vec![
        TodoItem {
            content: "a".into(),
            status: "completed".into(),
        },
        TodoItem {
            content: "b".into(),
            status: "completed".into(),
        },
        TodoItem {
            content: "c".into(),
            status: "cancelled".into(),
        },
    ]);
    mixed.open_and_focus();
    mixed.toggle_completed();
    let placeholder = mixed.dock_lines(8, 40, false)[0].to_string();
    assert!(
        placeholder.contains("2 项完成") && placeholder.contains("1 项取消"),
        "mixed counts placeholder: {placeholder}"
    );
    let mut empty = dsh_build_tui::work_surfaces::TodoModel::default();
    empty.open_and_focus();
    assert_eq!(
        empty.dock_lines(8, 40, false)[0].to_string(),
        "暂无待办。",
        "No todo items."
    );
}

#[test]
fn transcript_opens_in_timeline_focus_and_top_bar_stays_activity_honest() {
    let mut model = TimelineModel::new();
    model.apply(
        &event(
            u32::MAX,
            kind::CHAT_START,
            json!({
                "sessionId": "parent", "generation": 4
            }),
        )
        .with_control(true),
    );
    model.apply(&event(u32::MAX, kind::WORK_SURFACE_SNAPSHOT, snapshot(
        1, true, json!([]),
        json!([{ "kind": "child", "id": "child-1", "activity": "inactive", "mode": "one-shot", "label": "worker" }]),
    )).with_control(true));
    model.apply(
        &event(
            u32::MAX,
            kind::SUBAGENT_TRANSCRIPT,
            serde_json::to_value(TranscriptSnapshot {
                parent_session_id: "parent".into(),
                child_session_id: "child-1".into(),
                generation: 4,
                revision: 1,
                mode: "one-shot".into(),
                label: Some("worker".into()),
                activity: "inactive".into(),
                theme: None,
                events: vec![event(
                    1,
                    kind::USER_MESSAGE,
                    json!({ "content": "child log" }),
                )],
            })
            .unwrap(),
        )
        .with_control(true),
    );
    assert!(model.transcript_open());
    assert!(
        model.transcript_child_in_timeline_focus(),
        "§5: reading keys live on open (B-03)"
    );
    let lines: Vec<String> = model
        .transcript_lines(80, 12)
        .iter()
        .map(|l| l.to_string())
        .collect();
    // §5: activity alone must render text, never an outcome glyph.
    assert!(lines[0].contains("暂无活动"), "{:?}", lines[0]);
    assert!(
        !lines[0].starts_with('▶'),
        "no ▶ from activity alone (B-06)"
    );
    assert!(!lines[0].starts_with('·'), "no placeholder glyph either");
    assert!(
        !lines[1].contains("x 停止"),
        "one-shot/inactive child shows no x hint"
    );
    assert!(lines[1].contains("Esc 返回 Team 工作台"));
}

#[test]
fn todo_dock_scrolls_instead_of_hinting_and_marker_needs_focus() {
    // （照抄 Grok ListPane）：dock 行数不足时窗口跟随选中行滚动，
    // 不再退化成「… +N 项」提示档：未聚焦面板不渲染 `▎` 标记。
    let mut todo = dsh_build_tui::work_surfaces::TodoModel::default();
    todo.apply(
        (1..=12)
            .map(|i| TodoItem {
                content: format!("item {i}"),
                status: "pending".into(),
            })
            .collect(),
    );
    todo.open_and_focus();
    // 未聚焦：无 `▎` 标记（Grok show_selection_when_unfocused: false）。
    let unfocused = todo.dock_lines(5, 40, false);
    assert_eq!(unfocused.len(), 5, "window = dock height (no hint row)");
    assert!(
        unfocused.iter().all(|l| !l.to_string().contains("▎")),
        "unfocused dock renders no selection marker: {unfocused:?}"
    );
    assert!(
        unfocused[0].to_string().contains("item 1"),
        "window starts at the top: {unfocused:?}"
    );
    // 聚焦 + 选中行下移：窗口跟随（选中行始终可见）。
    todo.close(); // close
    todo.open_and_focus(); // reopen → focused
    assert!(todo.is_focused());
    for _ in 0..7 {
        todo.move_selected(1);
    }
    let scrolled = todo.dock_lines(5, 40, true);
    assert_eq!(scrolled.len(), 5);
    let joined: String = scrolled.iter().map(|l| l.to_string()).collect();
    assert!(
        joined.contains("item 8"),
        "selected row stays visible: {joined}"
    );
    assert!(
        scrolled
            .iter()
            .any(|l| l.to_string().contains("▎") && l.to_string().contains("item 8")),
        "focused dock renders the marker on the selected row: {scrolled:?}"
    );
}

#[test]
fn todo_dock_cap_tiers_scroll_rather_than_degrade_to_a_hint_row() {
    // 小高度（15% cap 的极矮档）不再是「纯提示行」——dock 渲染
    // 一个滚动窗口，几何 cap 由渲染槽高度给出，行内容始终是真实条目。
    let mut todo = dsh_build_tui::work_surfaces::TodoModel::default();
    todo.apply(
        (1..=6)
            .map(|i| TodoItem {
                content: format!("item {i}"),
                status: "pending".into(),
            })
            .collect(),
    );
    todo.open_and_focus();
    // 36 行终端 → 15% = 5 行 dock 槽：5 行真实条目，无提示行。
    let lines: Vec<String> = todo
        .dock_lines(5, 40, false)
        .iter()
        .map(|l| l.to_string())
        .collect();
    assert_eq!(lines.len(), 5, "cap rows are real items: {lines:?}");
    assert!(!lines.iter().any(|l| l.contains("+") && l.contains("项")));
    // 24 行终端 → cap 3：3 行真实条目（旧「hint-only 档」已消灭）。
    let short: Vec<String> = todo
        .dock_lines(3, 40, false)
        .iter()
        .map(|l| l.to_string())
        .collect();
    assert_eq!(short.len(), 3, "cap-3 tier shows a scrolling window");
    assert!(!short.iter().any(|l| l.contains("项")));
}

#[test]
fn minimal_summary_updates_in_place_without_emitting_actions() {
    let shared = dsh_build_tui::SharedState::new();
    let mut model = TimelineModel::new();
    model.apply(&event(u32::MAX, kind::SCREEN_MODE, json!({"mode":"minimal"})).with_control(true));
    for n in [1, 2] {
        let jobs = (1..=n)
            .map(|index| {
                json!({
                    "id":format!("j{index}"),"kind":"bash","label":format!("job {index}"),
                    "status":"running","origin":"tool","owner":"parent","scope":"current"
                })
            })
            .collect::<Vec<_>>();
        let mut payload = snapshot(n, false, json!(jobs), json!([]));
        payload["team"] = json!({"available":true,"enabled":true,"saving":false,"tasks":[]});
        model.apply(&event(u32::MAX, kind::WORK_SURFACE_SNAPSHOT, payload).with_control(true));
        let summary = model.work_running_line(80).unwrap().to_string();
        assert!(
            summary.contains(&format!("{n} 命令运行中")) && summary.contains("/team"),
            "{summary}"
        );
        assert!(shared.sink.lock().unwrap().is_empty());
    }
}

// Todo 生命周期 = 宿主 `todos` projection（live / replay / resync 同规则）

/// fork 子会话复制日志的最小形（FXA turns 1–3 复刻）：turn2 之后落了一笔
/// todo/write，其后是 turn3 的 start（复制的历史边界）。
fn fork_child_log() -> Vec<PresentationEvent> {
    vec![
        event(1, kind::TURN, json!({ "turn": 1 })),
        event(2, kind::USER_MESSAGE, json!({ "content": "第一问" })),
        event(
            3,
            kind::TURN,
            json!({ "turn": 1, "reason": { "kind": "completed" } }),
        ),
        event(4, kind::TURN, json!({ "turn": 2 })),
        event(
            5,
            kind::TURN,
            json!({ "turn": 2, "reason": { "kind": "completed" } }),
        ),
        event(
            6,
            kind::TODO_WRITE,
            json!({ "todos": [
                { "content": "切换草稿验证", "status": "completed" },
                { "content": "队列交互验证", "status": "in_progress" },
            ] }),
        ),
        event(7, kind::TURN, json!({ "turn": 3 })),
        event(
            8,
            kind::TURN,
            json!({ "turn": 3, "reason": { "kind": "completed" } }),
        ),
    ]
}

/// 用户可见的 Todo 投影（content + status），不读任何内部缓存。
fn todo_snapshot(model: &TimelineModel) -> Vec<(String, String)> {
    model
        .presentation()
        .todo()
        .items()
        .iter()
        .map(|item| (item.content.clone(), item.status.clone()))
        .collect()
}

#[test]
fn todo_write_lifecycle_keeps_the_plan_through_turn_end_and_resets_on_turn_start() {
    // 宿主 `todos` projection（@deepseek-ai/dsh-tool-todo 0.2.1-rc.5）：
    // todo/write 整表 last-write-wins；任何 turn/start -> null；turn/end 不清。
    // live 与 replay/resync 折同一条规则 —— 同一前缀必须投影出同一状态。
    let log = vec![
        event(1, kind::TURN, json!({ "turn": 1 })),
        event(
            2,
            kind::TODO_WRITE,
            json!({ "todos": [{ "content": "计划甲", "status": "in_progress" }] }),
        ),
        event(
            3,
            kind::TURN,
            json!({ "turn": 1, "reason": { "kind": "completed" } }),
        ),
        event(4, kind::TURN, json!({ "turn": 2 })),
        event(
            5,
            kind::TODO_WRITE,
            json!({ "todos": [{ "content": "计划乙", "status": "pending" }] }),
        ),
        event(6, kind::TODO_WRITE, json!({ "todos": [] })),
    ];
    let expected: Vec<Vec<(String, String)>> = vec![
        Vec::new(),
        vec![("计划甲".into(), "in_progress".into())],
        // turn/end 不清：旧回合的计划仍在，直到用户开出下一回合。
        vec![("计划甲".into(), "in_progress".into())],
        // turn/start 清空：新回合不等模型写计划，旧清单不复活。
        Vec::new(),
        vec![("计划乙".into(), "pending".into())],
        // 显式空写仍是空（不是 null，也不回退到上一份清单）。
        Vec::new(),
    ];
    let mut live = TimelineModel::new();
    for (index, ev) in log.iter().enumerate() {
        live.apply(ev);
        assert_eq!(todo_snapshot(&live), expected[index], "live prefix {index}");
        // 重放/补洞侧的唯一 fold 入口：同一前缀折出同一状态。
        let mut replay = TimelineModel::new();
        replay.apply_resync_snapshot(&log[..=index]);
        assert_eq!(
            todo_snapshot(&replay),
            expected[index],
            "replay prefix {index}"
        );
        // 可见性纯手动：数据更新与重放都不自动开面板。
        assert!(!live.todo_panel_open() && !replay.todo_panel_open());
    }
}

#[test]
fn fork_and_resync_replays_fold_the_same_todo_state_as_live() {
    // fork 子会话 / 直启前缀 / resume 都按同一 fold 重放复制日志：复制日志里
    // 最新边界是 turn3/start，因此投影为 null —— 与 live 折同一日志一致，
    // 不因「历史里有 todo 数据」而复活旧计划。
    let mut live = TimelineModel::new();
    for e in &fork_child_log() {
        live.apply(e);
    }
    let mut replay = TimelineModel::new();
    replay.apply_resync_snapshot(&fork_child_log());
    assert_eq!(todo_snapshot(&replay), todo_snapshot(&live));
    assert!(
        todo_snapshot(&live).is_empty(),
        "the copied turn3/start is the newest boundary: no plan survives it"
    );
    assert!(!replay.todo_panel_open(), "replay never opens the panel");
}

#[test]
fn resync_snapshot_suffix_clears_on_turn_start_and_keeps_later_writes() {
    // 真实补洞入口：runtime 把水位之后的快照后缀交给 `apply_resync_snapshot`
    // （runtime.rs:279），它把快照事件增量折进**已有状态**。前面的用例都是
    // 全新模型整段重放，这里先让模型带一份缺口前的活计划，再喂只从新回合边界
    // 开始的快照后缀 —— 宿主 `todos` projection 的 turn/start -> null 必须在
    // 这条增量路径上同样成立，旧计划既不清不掉也不许泄漏到之后的写入。
    let mut model = TimelineModel::new();
    model.apply(&event(1, kind::TURN, json!({ "turn": 1 })));
    model.apply(&event(
        2,
        kind::TODO_WRITE,
        json!({ "todos": [{ "content": "缺口前计划", "status": "in_progress" }] }),
    ));
    assert_eq!(
        todo_snapshot(&model),
        vec![("缺口前计划".into(), "in_progress".into())]
    );
    model.presentation_mut().todo_mut().open_and_focus();
    assert!(model.todo_panel_open());

    // 补洞后缀从 turn2/start 开始：清空与宿主一致（面板随手动的会话级复位
    // 关闭，不自动重新弹出）。
    model.apply_resync_snapshot(&[event(3, kind::TURN, json!({ "turn": 2 }))]);
    assert!(
        todo_snapshot(&model).is_empty(),
        "the resync turn/start clears the pre-gap plan like the host projection"
    );
    assert!(!model.todo_panel_open(), "resync never reopens the panel");

    // 同一缺口里不相关的后缀事件不清空：清空只来自 turn/start，而不是 resync
    // 入口本身。
    model.apply_resync_snapshot(&[event(
        4,
        kind::USER_MESSAGE,
        json!({ "content": "缺口后的提问" }),
    )]);
    assert!(todo_snapshot(&model).is_empty());

    // 后缀里回合内的后续写入（增量折入，不重建）：只有新计划，旧计划不串进来。
    model.apply_resync_snapshot(&[event(
        5,
        kind::TODO_WRITE,
        json!({ "todos": [{ "content": "补洞后计划", "status": "pending" }] }),
    )]);
    assert_eq!(
        todo_snapshot(&model),
        vec![("补洞后计划".into(), "pending".into())],
        "the later write wins and nothing from the pre-gap plan leaks"
    );

    // 与直折同一日志的结果一致：resync 只是同一 fold 的另一入口，不引入第二状态。
    let mut direct = TimelineModel::new();
    for e in [
        event(1, kind::TURN, json!({ "turn": 1 })),
        event(
            2,
            kind::TODO_WRITE,
            json!({ "todos": [{ "content": "缺口前计划", "status": "in_progress" }] }),
        ),
        event(3, kind::TURN, json!({ "turn": 2 })),
        event(4, kind::USER_MESSAGE, json!({ "content": "缺口后的提问" })),
        event(
            5,
            kind::TODO_WRITE,
            json!({ "todos": [{ "content": "补洞后计划", "status": "pending" }] }),
        ),
    ] {
        direct.apply(&e);
    }
    assert_eq!(todo_snapshot(&model), todo_snapshot(&direct));
}

#[test]
fn switching_sessions_drops_the_old_plan_without_leaking_it() {
    let mut model = TimelineModel::new();
    model.apply(&event(1, kind::TURN, json!({ "turn": 1 })));
    model.apply(&event(
        2,
        kind::TODO_WRITE,
        json!({ "todos": [{ "content": "旧会话计划", "status": "in_progress" }] }),
    ));
    assert_eq!(
        todo_snapshot(&model),
        vec![("旧会话计划".into(), "in_progress".into())]
    );

    // session_reset = fork/rewind/切换：上一会话的呈现态整体清场。
    model.apply(
        &event(
            u32::MAX,
            kind::SESSION_RESET,
            json!({ "sessionId": "child" }),
        )
        .with_control(true),
    );
    assert!(
        todo_snapshot(&model).is_empty(),
        "no cross-session todo survives the switch"
    );
    assert!(!model.todo_panel_open());

    // 新会话自己的 todo/write 是唯一事实。
    model.apply(&event(
        1,
        kind::TODO_WRITE,
        json!({ "todos": [{ "content": "新会话计划", "status": "pending" }] }),
    ));
    assert_eq!(
        todo_snapshot(&model),
        vec![("新会话计划".into(), "pending".into())]
    );
}

#[test]
fn fork_child_boot_batch_replays_the_same_todo_state_through_the_real_loop() {
    // 真实批次环驱动（r5_replay_tail_gate 同法）：fork/切换的单批
    // pushEvents 形状 [session_reset(child), ...复制日志, chat_start]。
    use std::sync::{Arc, Mutex};

    use dsh_build_tui::tui::{ActionForwarder, SharedState, TuiMode, run_tui_with_mode};

    #[derive(Default)]
    struct Collector {
        actions: Mutex<Vec<TuiAction>>,
    }
    impl ActionForwarder for Collector {
        fn forward(&self, action: TuiAction) -> bool {
            self.actions.lock().unwrap().push(action);
            true
        }
    }

    fn run_batch(tail: Vec<PresentationEvent>) -> TimelineModel {
        let shared = SharedState::new();
        let collector = Arc::new(Collector::default());
        {
            let mut ingress = shared.ingress.lock().unwrap();
            ingress.push(
                event(
                    u32::MAX,
                    kind::SESSION_RESET,
                    json!({ "sessionId": "child", "generation": 2 }),
                )
                .with_control(true),
            );
            for e in fork_child_log() {
                ingress.push(e);
            }
            for e in tail {
                ingress.push(e);
            }
            ingress.push(
                event(
                    u32::MAX,
                    kind::CHAT_START,
                    json!({ "sessionId": "child", "cwd": "/tmp/w" }),
                )
                .with_control(true),
            );
        }
        shared
            .quit_requested
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let mode = run_tui_with_mode(
            &shared,
            collector.as_ref(),
            TuiMode::Chat(TimelineModel::new()),
        )
        .expect("headless round runs");
        match mode {
            TuiMode::Chat(model) => model,
            TuiMode::Picker(_) => panic!("no picker in this fixture"),
        }
    }

    // 复制日志的最新边界是 turn3/start -> 投影为 null（与直折一致）。
    let replayed = run_batch(Vec::new());
    assert!(
        todo_snapshot(&replayed).is_empty(),
        "the fork replay ends on its newest turn/start, not on an older write"
    );
    assert!(!replayed.todo_panel_open());

    // 同一日志之后再来一笔计划写（新回合内）：最后一笔胜出。
    let with_plan = run_batch(vec![event(
        9,
        kind::TODO_WRITE,
        json!({ "todos": [{ "content": "新回合计划", "status": "pending" }] }),
    )]);
    assert_eq!(
        todo_snapshot(&with_plan),
        vec![("新回合计划".into(), "pending".into())]
    );
}

// 单 `g` 的「跳下一个进行中」已按 的交互统一 change 撤下：浏览态改
// 用 `gg` 跳当前可见列表首项、`G` 跳末项（可见集口径与 `h`/`f` 一致）。

fn todo_model(items: &[(&str, &str)]) -> dsh_build_tui::work_surfaces::TodoModel {
    let mut model = dsh_build_tui::work_surfaces::TodoModel::default();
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

#[test]
fn todo_gg_jumps_to_the_first_visible_row_and_g_alone_never_moves() {
    // `gg`：第一击只记待续、不改选择；第二击跳当前可见列表首项。单 `g` 不再
    // 有「跳下一个进行中」的语义。
    let mut todo = todo_model(&[
        ("c1", "completed"),
        ("ip1", "in_progress"),
        ("p2", "pending"),
        ("ip2", "in_progress"),
    ]);
    todo.move_selected(3);
    assert_eq!(todo.selected_text(), Some("ip2"));
    todo.handle_key(&KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
    assert_eq!(
        todo.selected_text(),
        Some("ip2"),
        "a single g is only the gg prefix, never a jump"
    );
    todo.handle_key(&KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
    assert_eq!(
        todo.selected_text(),
        Some("c1"),
        "gg jumps to the first row"
    );
    assert!(
        todo.is_open() && todo.is_focused(),
        "gg keeps panel and focus"
    );
    // 第三击起重新起算前缀（不会连击成「跳到首项」的重复动作）。
    todo.move_selected(2);
    todo.handle_key(&KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
    assert_eq!(
        todo.selected_text(),
        Some("p2"),
        "a new g starts a new prefix"
    );
}

#[test]
fn todo_gg_and_g_follow_the_h_filtered_visible_set() {
    // `gg`/`G` 的索引空间是 `h` 过滤后的可见集（与 `G` 的既有同款口径）。
    // 变异实证：把首项落点换回未过滤 `items[0]` → 本断言恰红（选中被移到被
    // 隐藏的 completed 行）。
    let mut todo = todo_model(&[("c", "completed"), ("ip", "in_progress"), ("p", "pending")]);
    todo.handle_key(&KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE));
    assert_eq!(todo.visible_items().len(), 2, "completed row is hidden");
    todo.move_selected(1);
    assert_eq!(todo.selected_text(), Some("p"));
    todo.handle_key(&KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
    todo.handle_key(&KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
    assert_eq!(
        todo.selected_text(),
        Some("ip"),
        "gg lands on the first h-visible row"
    );
    todo.handle_key(&KeyEvent::new(KeyCode::Char('G'), KeyModifiers::SHIFT));
    assert_eq!(
        todo.selected_text(),
        Some("p"),
        "G lands on the last h-visible row"
    );
}

#[test]
fn todo_gg_and_g_stay_inert_on_an_empty_plan() {
    // 空清单：前缀与末行跳都零动作、不 panic；面板/焦点不变。
    let mut todo = todo_model(&[]);
    todo.handle_key(&KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
    todo.handle_key(&KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
    todo.handle_key(&KeyEvent::new(KeyCode::Char('G'), KeyModifiers::NONE));
    assert_eq!(todo.selected(), 0);
    assert!(todo.is_open() && todo.is_focused());
}

#[test]
fn todo_gg_prefix_is_cleared_by_any_other_key_without_swallowing_it() {
    // 单 `g` 之后按别的键：该键照常生效（不被 g 吞掉），且待续前缀作废 ——
    // 下一次 `g` 只重新起算，不会突然跳到首项。
    let mut todo = todo_model(&[("a", "pending"), ("b", "pending"), ("c", "pending")]);
    todo.move_selected(2);
    todo.handle_key(&KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
    todo.handle_key(&KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    assert_eq!(todo.selected(), 2, "Down still works after a lone g");
    todo.handle_key(&KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
    assert_eq!(
        todo.selected(),
        2,
        "the interleaved Down cleared the gg prefix"
    );
    // `y` 同样不被吞：单 `g` 后的 y 仍产出既有的复制 action。
    let action = todo.handle_key(&KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
    assert_eq!(action.map(|action| action.r#type), Some("copy".to_string()));
    // `G` 也不吞：它照常跳末行，并清掉前缀。
    todo.handle_key(&KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
    todo.handle_key(&KeyEvent::new(KeyCode::Char('G'), KeyModifiers::NONE));
    assert_eq!(todo.selected_text(), Some("c"), "G keeps its own meaning");
    todo.handle_key(&KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
    assert_eq!(
        todo.selected_text(),
        Some("c"),
        "G cleared the pending prefix"
    );
}

#[test]
fn todo_gg_prefix_is_cleared_by_focus_and_panel_lifecycle() {
    // 失焦（Tab）、关闭（Esc/收起）、重开（Ctrl+T 再开）都清掉待续前缀：
    // 重开后第一击 `g` 只重新起算，不会沿用上一轮。
    let mut todo = todo_model(&[("a", "pending"), ("b", "pending"), ("c", "pending")]);
    todo.move_selected(2);
    todo.handle_key(&KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
    todo.handle_key(&KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
    assert!(
        !todo.is_focused(),
        "Tab returns the keyboard to the composer"
    );
    todo.handle_key(&KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
    assert_eq!(todo.selected(), 2, "a g while unfocused is ignored");
    // 重开面板后再按一次 g：仍是新前缀，不跳（Tab 只交回键盘、面板仍开着，
    // 故先 Ctrl+T 收起、再 Ctrl+T 重开）。
    todo.close();
    assert!(!todo.is_open(), "closing hides the sheet");
    todo.open_and_focus();
    assert!(todo.is_focused(), "Ctrl+T reopens and focuses the panel");
    todo.handle_key(&KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
    assert_eq!(todo.selected(), 2, "reopen clears the previous prefix");
    todo.handle_key(&KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
    assert_eq!(todo.selected(), 0, "gg still works after a fresh prefix");
    // 关闭路径同样清前缀。
    todo.move_selected(2);
    todo.handle_key(&KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
    todo.close();
    todo.open_and_focus();
    todo.handle_key(&KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
    assert_eq!(todo.selected(), 2, "close/reopen clears the pending prefix");
}

#[test]
fn todo_g_and_shift_g_are_typed_normally_inside_the_search_and_filter_bars() {
    // 输入条开着时键盘整个归它：g/G 必须正常进查询（不是面板导航），前缀也
    // 不能跨过开条动作存续。
    use dsh_build_tui::work_surfaces::ListInputMode;
    let mut todo = todo_model(&[("alpha", "pending"), ("beta", "pending")]);
    todo.move_selected(1);
    todo.handle_key(&KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
    todo.handle_key(&KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
    assert_eq!(todo.input_mode(), Some(ListInputMode::Search));
    todo.handle_key(&KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
    todo.handle_key(&KeyEvent::new(KeyCode::Char('G'), KeyModifiers::SHIFT));
    assert_eq!(
        todo.query(),
        "gG",
        "g/G type into the query, never navigate"
    );
    assert_eq!(todo.selected(), 1, "typing in the bar never moves the list");
    // 过滤条同样收 g/G 字符。
    todo.handle_key(&KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    todo.handle_key(&KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));
    assert_eq!(todo.input_mode(), Some(ListInputMode::Filter));
    todo.handle_key(&KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
    todo.handle_key(&KeyEvent::new(KeyCode::Char('G'), KeyModifiers::SHIFT));
    assert_eq!(todo.query(), "gG", "filter bar takes g/G characters too");
}

#[test]
fn todo_gg_prefix_does_not_survive_the_text_viewer_round_trip() {
    // 单 `g` → Enter 打开只读全文 → Esc 退回 → 再 `g` 只重新起算。
    // Enter 在 `TodoModel::handle_key` 的 take 之后才发出 `todo-view-open`，
    // 故前缀在查看器打开前就已作废，退回面板后不会直接跳首项。
    use dsh_build_tui::SharedState;
    use dsh_build_tui::tui::handle_key;
    use xai_ratatui_textarea::TextArea;

    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&event(
        1,
        kind::TODO_WRITE,
        json!({ "todos": [
            { "content": "a", "status": "pending" },
            { "content": "b", "status": "pending" },
            { "content": "c", "status": "pending" }
        ] }),
    ));
    let press = |code, modifiers| KeyEvent::new(code, modifiers);
    model.open_todo_panel();
    handle_key(
        &press(KeyCode::Down, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    handle_key(
        &press(KeyCode::Down, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(model.presentation().todo().selected(), 2);
    handle_key(
        &press(KeyCode::Char('g'), KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    handle_key(
        &press(KeyCode::Enter, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(
        model.presentation().viewer().is_some(),
        "Enter opens the read-only full text"
    );
    handle_key(
        &press(KeyCode::Esc, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(
        model.presentation().viewer().is_none(),
        "Esc returns to the panel"
    );
    handle_key(
        &press(KeyCode::Char('g'), KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(
        model.presentation().todo().selected(),
        2,
        "a lone g after the viewer starts a fresh prefix instead of jumping"
    );
}

#[test]
fn todo_apply_anchor_follows_the_selected_item_through_a_reorder() {
    // (content, k) 锚定 · 重排局面：选中项换位后按内容接管，其余项顺序不变。
    let mut todo = todo_model(&[
        ("a", "pending"),
        ("b", "pending"),
        ("c", "pending"),
        ("d", "pending"),
    ]);
    todo.move_selected(2);
    assert_eq!(todo.selected_text(), Some("c"));
    todo.apply(vec![
        TodoItem {
            content: "c".into(),
            status: "pending".into(),
        },
        TodoItem {
            content: "a".into(),
            status: "pending".into(),
        },
        TodoItem {
            content: "b".into(),
            status: "pending".into(),
        },
        TodoItem {
            content: "d".into(),
            status: "pending".into(),
        },
    ]);
    assert_eq!(todo.selected(), 0, "selection follows `c` to its new index");
    assert_eq!(todo.selected_text(), Some("c"));
    // 整表顺序如实呈现（apply 不重排数据，只重定位选择）。
    let contents: Vec<&str> = todo.items().iter().map(|i| i.content.as_str()).collect();
    assert_eq!(contents, vec!["c", "a", "b", "d"]);
}

#[test]
fn todo_apply_deleted_selected_item_takes_over_the_same_index() {
    // (content, k) 锚定 · 删项局面：内容已不存在 → 落回同索引 clamp，接管同
    // 位置新条目；越尾时收在末行。
    let mut todo = todo_model(&[("a", "pending"), ("b", "pending"), ("c", "pending")]);
    todo.move_selected(1);
    assert_eq!(todo.selected_text(), Some("b"));
    todo.apply(vec![
        TodoItem {
            content: "a".into(),
            status: "pending".into(),
        },
        TodoItem {
            content: "c".into(),
            status: "pending".into(),
        },
    ]);
    assert_eq!(todo.selected(), 1, "same-index takeover after deletion");
    assert_eq!(todo.selected_text(), Some("c"));
    // 选中末行后再删到只剩一行：clamp 收在末行，不越界。
    todo.apply(vec![TodoItem {
        content: "a".into(),
        status: "pending".into(),
    }]);
    assert_eq!(todo.selected(), 0, "clamp saturates at the new tail");
    assert_eq!(todo.selected_text(), Some("a"));
}

#[test]
fn todo_apply_rewritten_selected_content_falls_back_to_the_same_index() {
    // (content, k) 锚定 · 内容改写局面：旧内容找不到 → 同索引接管改写后的行；
    // 其余项顺序不变。
    let mut todo = todo_model(&[("a", "pending"), ("b", "pending"), ("c", "pending")]);
    todo.move_selected(1);
    todo.apply(vec![
        TodoItem {
            content: "a".into(),
            status: "pending".into(),
        },
        TodoItem {
            content: "b（已改写）".into(),
            status: "pending".into(),
        },
        TodoItem {
            content: "c".into(),
            status: "pending".into(),
        },
    ]);
    assert_eq!(todo.selected(), 1, "rewritten row stays selected in place");
    assert_eq!(todo.selected_text(), Some("b（已改写）"));
    let contents: Vec<&str> = todo.items().iter().map(|i| i.content.as_str()).collect();
    assert_eq!(contents, vec!["a", "b（已改写）", "c"]);
}

#[test]
fn todo_apply_duplicate_contents_anchor_by_ordinal_not_by_content_alone() {
    // (content, k) 锚定 · 同名多笔局面：k（序号）必须参与定位 —— 选中第二笔
    // "a" 时，重排后接管的是第二笔（按内容单查会错接到第一笔）。
    let mut todo = todo_model(&[
        ("x", "pending"),
        ("a", "pending"),
        ("y", "pending"),
        ("a", "pending"),
    ]);
    todo.move_selected(3);
    assert_eq!(todo.selected_text(), Some("a"));
    todo.apply(vec![
        TodoItem {
            content: "a".into(),
            status: "pending".into(),
        },
        TodoItem {
            content: "y".into(),
            status: "pending".into(),
        },
        TodoItem {
            content: "a".into(),
            status: "pending".into(),
        },
        TodoItem {
            content: "x".into(),
            status: "pending".into(),
        },
    ]);
    assert_eq!(
        todo.selected(),
        2,
        "second `a` stays selected (rank, not first hit)"
    );
    // 同名笔数不足（重复项被删）：接管最后一笔同名行。
    todo.apply(vec![
        TodoItem {
            content: "a".into(),
            status: "pending".into(),
        },
        TodoItem {
            content: "x".into(),
            status: "pending".into(),
        },
    ]);
    assert_eq!(
        todo.selected(),
        0,
        "rank overflow falls back to the last match"
    );
    assert_eq!(todo.selected_text(), Some("a"));
}

#[test]
fn todo_ac3_full_key_sequence_returns_input_to_the_composer_without_leaks() {
    // 键盘测试：完整键序列
    // Ctrl+T → ↑↓ → h → g g → G → Esc → Tab 之后输入框正常收字符、焦点无泄漏。
    use dsh_build_tui::SharedState;
    use dsh_build_tui::tui::handle_key;
    use xai_ratatui_textarea::TextArea;

    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&event(
        1,
        kind::TODO_WRITE,
        json!({ "todos": [
            { "content": "ip", "status": "in_progress" },
            { "content": "p1", "status": "pending" },
            { "content": "p2", "status": "pending" }
        ] }),
    ));
    let press = |code, modifiers| KeyEvent::new(code, modifiers);

    model.open_todo_panel();
    assert!(model.todo_focused(), "Ctrl+T opens and focuses the panel");
    handle_key(
        &press(KeyCode::Up, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    handle_key(
        &press(KeyCode::Down, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(
        model.presentation().todo().selected(),
        1,
        "↑↓ move the selection"
    );
    handle_key(
        &press(KeyCode::Char('h'), KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(model.todo_focused(), "h keeps focus (filter toggle only)");
    handle_key(
        &press(KeyCode::Char('g'), KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(
        model.presentation().todo().selected(),
        1,
        "a single g leaves the selection alone (gg prefix only)"
    );
    handle_key(
        &press(KeyCode::Char('g'), KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(
        model.presentation().todo().selected(),
        0,
        "gg jumps to the first visible row"
    );
    handle_key(
        &press(KeyCode::Char('G'), KeyModifiers::SHIFT),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(
        model.presentation().todo().selected(),
        2,
        "G jumps to the last visible row"
    );
    handle_key(
        &press(KeyCode::Esc, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(
        !model.todo_focused() && !model.todo_panel_open(),
        "Esc collapses the panel"
    );
    handle_key(
        &press(KeyCode::Tab, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert!(
        !model.todo_focused() && !model.todo_panel_open(),
        "no work surface holds the keyboard after the sequence"
    );
    // 输入框正常收字符（焦点无泄漏的最终判据）：Timeline 焦点下非白名单
    // 字符回流 Composer（§6.5 规则①），整字符完整入草稿。
    handle_key(
        &press(KeyCode::Char('x'), KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(
        textarea.text(),
        "x",
        "composer receives characters after AC3"
    );
    assert!(
        shared.sink.lock().unwrap().drain().is_empty(),
        "the whole sequence emits no leaked actions"
    );
}

// Todo's ↑/↓ wiring must obey the shared no-wrap rule too: the
// first/last row holds the boundary and the reverse direction moves at once.
#[test]
fn todo_arrows_stop_at_both_ends_through_the_dispatcher() {
    use dsh_build_tui::SharedState;
    use dsh_build_tui::tui::handle_key;
    use xai_ratatui_textarea::TextArea;

    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    model.apply(&event(
        1,
        kind::TODO_WRITE,
        json!({ "todos": [
            { "content": "p0", "status": "pending" },
            { "content": "p1", "status": "pending" },
            { "content": "p2", "status": "pending" }
        ] }),
    ));
    let press = |code, modifiers| KeyEvent::new(code, modifiers);
    model.open_todo_panel();
    assert!(model.todo_focused());

    // Up on the first item stays put.
    handle_key(
        &press(KeyCode::Up, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(model.presentation().todo().selected(), 0);
    // Down reaches the last item and stops there.
    handle_key(
        &press(KeyCode::Down, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    handle_key(
        &press(KeyCode::Down, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(model.presentation().todo().selected(), 2);
    handle_key(
        &press(KeyCode::Down, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(
        model.presentation().todo().selected(),
        2,
        "Down on the last item stays put"
    );
    // The reverse direction moves immediately.
    handle_key(
        &press(KeyCode::Up, KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    assert_eq!(model.presentation().todo().selected(), 1);
}

// 组装形态：`TodoModel::title_line`（计数/缩写/隐藏后缀，纯函数）+
// `work_surface_dock` 的头行槽位与 <16 列整块隐藏门槛（`todo_dock_hidden_at`）。

fn t4a_title(todo: &dsh_build_tui::work_surfaces::TodoModel, width: usize) -> String {
    todo.title_line(width)
        .spans
        .iter()
        .map(|s| s.content.as_ref())
        .collect()
}

/// 夹具首次入测试：部署 `allowParallelInProgress: true`（装机 dsh-base
/// cordis.patch.yml:430-433， 问题 3），数据里可能有**多行**
/// `in_progress` —— 每行各自 `[▶]`，标题「进行中 N」与之同源一致，且窄档
/// （≥16 列）不丢。
#[test]
fn multi_in_progress_rows_each_marked_and_title_count_agrees_at_every_tier() {
    let mut todo = dsh_build_tui::work_surfaces::TodoModel::default();
    todo.apply(vec![
        TodoItem {
            content: "写报告".into(),
            status: "in_progress".into(),
        },
        TodoItem {
            content: "审查".into(),
            status: "pending".into(),
        },
        TodoItem {
            content: "复审".into(),
            status: "pending".into(),
        },
        TodoItem {
            content: "回归".into(),
            status: "in_progress".into(),
        },
        TodoItem {
            content: "已交付".into(),
            status: "completed".into(),
        },
    ]);
    todo.open_and_focus();
    // 宽档：全量文法 + 计数与行标记同源（2 行 ▶，标题「进行中 2」）。pending
    // 与 completed 不对称（2/1），计数张冠李戴的变异在此必然露红。
    let title = t4a_title(&todo, 60);
    assert!(
        title.contains("进行中 2") && title.contains("待办 2") && title.contains("完成 1"),
        "full-tier title counts the full set: {title}"
    );
    let rows = todo.dock_lines(10, 60, false);
    let flagged = rows.iter().filter(|l| l.to_string().contains('▶')).count();
    assert_eq!(
        flagged, 2,
        "each in_progress row carries its own ▶: {rows:?}"
    );
    // 窄档（inner 14 ⟺ 终端 16 列，缩写档）：`▶2` 头部不丢（≥16 列不变式），
    // 行级字形照旧。
    let narrow_title = t4a_title(&todo, 14);
    assert!(
        narrow_title.starts_with("▶2"),
        "abbrev tier keeps the in-progress count first: {narrow_title}"
    );
    assert!(
        !narrow_title.contains("进行中"),
        "abbrev tier, not full: {narrow_title}"
    );
    let narrow_rows = todo.dock_lines(10, 14, false);
    assert_eq!(
        narrow_rows
            .iter()
            .filter(|l| l.to_string().contains('▶'))
            .count(),
        2,
        "row glyphs survive the narrow tier: {narrow_rows:?}"
    );
    // 更窄（inner 8 ⟺ 终端 10 列）：诚实截断仍保 `▶2` 头。
    let tiny_title = t4a_title(&todo, 8);
    assert!(
        tiny_title.starts_with("▶2") && UnicodeWidthStr::width(tiny_title.as_str()) <= 8,
        "hard-truncated tier still leads with the count inside budget: {tiny_title}"
    );
}

/// `h` 过滤后标题补 `（N 已隐藏）`，且标题三计数按**全集**、不随过滤
/// 变化。
#[test]
fn h_filter_shows_hidden_suffix_and_title_counts_stay_on_the_full_set() {
    let mut todo = dsh_build_tui::work_surfaces::TodoModel::default();
    todo.apply(vec![
        TodoItem {
            content: "跑批".into(),
            status: "in_progress".into(),
        },
        TodoItem {
            content: "整理".into(),
            status: "pending".into(),
        },
        TodoItem {
            content: "收尾".into(),
            status: "pending".into(),
        },
        TodoItem {
            content: "一".into(),
            status: "completed".into(),
        },
        TodoItem {
            content: "二".into(),
            status: "completed".into(),
        },
        TodoItem {
            content: "三".into(),
            status: "completed".into(),
        },
    ]);
    todo.open_and_focus();
    let before = t4a_title(&todo, 80);
    assert!(
        before.contains("进行中 1") && before.contains("待办 2") && before.contains("完成 3"),
        "full-set counts before filtering: {before}"
    );
    assert!(!before.contains("已隐藏"), "nothing hidden yet: {before}");
    todo.toggle_completed(); // `h`
    let after = t4a_title(&todo, 80);
    assert!(
        after.contains("进行中 1") && after.contains("待办 2") && after.contains("完成 3"),
        "counts stay on the full set after `h`: {after}"
    );
    assert!(
        after.contains("（+3 已隐藏）"),
        "hidden suffix states the filtered-out count: {after}"
    );
    // 行面确实只剩 3 行可见（过滤真实发生，计数不是没过滤的巧合）。
    let rows = todo.dock_lines(10, 80, false);
    assert_eq!(rows.len(), 3, "completed rows are filtered: {rows:?}");
}

/// 展开态标题去掉中点分隔，三组「标签 + 计数」清楚可读；
/// 窄档退到与行级字形同源的 `▶N □M ✓K`。中英两套文案都按显示列判宽，窄档
/// 不丢 `▶N` 头（≥16 列不变式）。
#[test]
fn todo_title_groups_counts_without_midpoint_separators_in_both_locales() {
    use dsh_build_tui::i18n::{self, Locale};

    let mut todo = todo_model(&[
        ("进行中项", "in_progress"),
        ("待办甲", "pending"),
        ("待办乙", "pending"),
        ("完成甲", "completed"),
        ("完成乙", "completed"),
        ("完成丙", "completed"),
    ]);
    assert_eq!(i18n::locale(), Locale::Zh, "test threads start at zh");

    // 宽档（zh）：三组「标签 + 空格 + 计数」，组间以空白分隔而非中点。
    let zh = t4a_title(&todo, 80);
    assert_eq!(
        zh, "进行中 1   待办 2   完成 3",
        "zh full tier groups the three counts without a midpoint"
    );
    assert!(
        !zh.contains('·') && !zh.contains('|'),
        "no midpoint/bar separators: {zh:?}"
    );

    // 同一份数据在 en 下只有文案变化，仍是三组、无中点。
    i18n::set_locale(Locale::En);
    let en = t4a_title(&todo, 80);
    assert_eq!(
        en, "1 in progress   2 pending   3 done",
        "en full tier mirrors the labeled groups"
    );
    assert!(
        !en.contains('·') && !en.contains('|'),
        "no midpoint/bar separators: {en:?}"
    );
    assert_eq!(
        t4a_title(&todo, 14),
        "▶1 □2 ✓3",
        "en narrow tier uses the same row glyphs (language-independent width)"
    );
    i18n::set_locale(Locale::Zh);

    // 窄档（与行级 ▶/□/✓ 同源）。
    assert_eq!(
        t4a_title(&todo, 14),
        "▶1 □2 ✓3",
        "zh narrow tier uses row glyphs"
    );
    assert!(
        t4a_title(&todo, 8).starts_with("▶1"),
        "hard truncation still leads with the in-progress count"
    );

    // `h` 后缀仍在标题尾部（分类计数语义不受本次排版改动影响）。
    todo.toggle_completed();
    let with_hidden = t4a_title(&todo, 80);
    assert_eq!(
        with_hidden, "进行中 1   待办 2   完成 3（+3 已隐藏）",
        "the hidden suffix still rides the full tier"
    );
}

/// 「width 属性测试」的入套件形状（探针 追认）：`title_line`
/// 逐列性质扫描 —— 0..=200 每档显示宽 ≤ 预算（max(w,1)：0 列放不下任何
/// 字形）；≥3 列起全量文法放不下时缩写头 `▶N` 恒在（诚实截断保头）。同一
/// 扫描带 `h` 后缀档（文法更长、预算更严苛），两档各 201 列共 402 组合；
/// 任一档 panic/越界/掉头即红。
#[test]
fn title_line_width_property_sweep_0_to_200_both_tiers() {
    let todo = todo_model(&[
        ("r1", "in_progress"),
        ("p1", "pending"),
        ("p2", "pending"),
        ("c1", "completed"),
        ("c2", "completed"),
    ]);
    for w in 0..=200usize {
        let t = t4a_title(&todo, w);
        let cols = UnicodeWidthStr::width(t.as_str());
        assert!(
            cols <= w.max(1) || t.is_empty(),
            "width {w}: title {t} measures {cols} columns"
        );
        if w >= 3
            && cols > 0
            && !(t.contains("完成 2") && t.contains("进行中 1") && t.contains("待办 2"))
        {
            assert!(
                t.starts_with("▶1"),
                "width {w}: once the full grammar no longer fits, the abbrev head `▶1` must lead: {t}"
            );
        }
    }
    // 同一扫描带 `h` 后缀（+2 已隐藏）。
    let mut hidden = todo;
    hidden.toggle_completed();
    for w in 0..=200usize {
        let t = t4a_title(&hidden, w);
        let cols = UnicodeWidthStr::width(t.as_str());
        assert!(
            cols <= w.max(1) || t.is_empty(),
            "width {w}: suffixed title {t} overflows ({cols} columns)"
        );
        if w >= 3
            && cols > 0
            && !(t.contains("完成 2") && t.contains("进行中 1") && t.contains("待办 2"))
        {
            assert!(t.starts_with("▶1"), "width {w}: head lost with suffix: {t}");
        }
    }
}

#[test]
fn cancelled_items_enter_none_of_the_title_counts() {
    // GAP-2 钉子：三计数按**宿主三态**逐字计数（in_progress/pending/
    // completed），`cancelled` 是防御态（宿主不产出），不进任何一桶 —— 与
    // 现行 `full_counts` 行为一致。本用例钉的是**标题三计数的归属**：把
    // `"cancelled"` 并进 `pending` 桶 → 本断言恰红（待办 2 ≠ 待办 1，即
    // 探针读数）。**不宣称**「摘掉 `✗` 渲染色形」也会在此变红：渲染色形不
    // 在这两条断言的依赖面上（fix13 收窄；`cancelled` 文法的 门已
    // 由 F- 结清，字形本身无独立门）。
    let mut todo = dsh_build_tui::work_surfaces::TodoModel::default();
    todo.apply(vec![
        TodoItem {
            content: "完一".into(),
            status: "completed".into(),
        },
        TodoItem {
            content: "完二".into(),
            status: "completed".into(),
        },
        TodoItem {
            content: "取消一".into(),
            status: "cancelled".into(),
        },
        TodoItem {
            content: "待一".into(),
            status: "pending".into(),
        },
        TodoItem {
            content: "进一".into(),
            status: "in_progress".into(),
        },
    ]);
    let title = t4a_title(&todo, 80);
    assert!(
        title.contains("进行中 1") && title.contains("待办 1") && title.contains("完成 2"),
        "three counts cover the host states only, cancelled in none: {title}"
    );
    assert!(
        !title.contains("取消"),
        "cancelled never surfaces as a count in the title grammar: {title}"
    );
    // 本用例只钉「标题计数」这一点；`cancelled` 的**渲染色形**（`✗`）不属
    // 本钉子，摘掉它不会动上面两条断言（fix13 收窄，与 F- 已结清一致）。
}

/// 宽度 200 → 10 连续扫描不 panic；<16 列整块隐藏（无碎片、无垃圾）；
/// dock 可渲染域（≥24，fullscreen 极小窗地板之下）内标题与计数在屏，档位
/// 与宽度对应（宽档全量文法、窄档缩写 `▶N` 头）。门槛阈值边界由
/// `todo_dock_hidden_at` 单独钉死（16 列，终宽口径）。
#[test]
fn todo_dock_width_sweep_200_to_10_hides_below_16_and_never_panics() {
    assert!(
        dsh_build_tui::work_surfaces::todo_dock_hidden_at(15)
            && dsh_build_tui::work_surfaces::todo_dock_hidden_at(0),
        "below 16 terminal columns the whole block hides"
    );
    assert!(
        !dsh_build_tui::work_surfaces::todo_dock_hidden_at(16),
        "at 16 columns the block renders (≥16 never sacrifices the count)"
    );
    for width in 10..=200u16 {
        let screen = render_todo_dock_screen(width, 24);
        if width < 24 {
            assert!(
                !screen.contains("标题档扫描") && !screen.contains("进行中"),
                "width {width}: no todo debris on screen: {screen}"
            );
            if width < 16 {
                assert!(
                    !screen.contains('▶'),
                    "width {width}: below the gate nothing todo-shaped renders"
                );
            }
        } else {
            assert!(
                screen.contains("标题档扫描"),
                "width {width}: item rows render in the dock: {screen}"
            );
            // 计数在屏（≥16 列不变式）；全量/缩写档的分界由文案宽度决定
            // （模型级档位断言见 multi_in_progress… 标题测试），此处两形皆可。
            assert!(
                screen.contains("进行中1") || screen.contains("▶1"),
                "width {width}: the in-progress count is on screen: {screen}"
            );
        }
    }
}

/// Recording backend（持久 buffer +
/// 无-op Write，满足 `render_frame` 的 `Backend + std::io::Write` 约束）。
struct T4aFrameBackend {
    buf: ratatui::buffer::Buffer,
}

impl T4aFrameBackend {
    fn new(width: u16, height: u16) -> Self {
        Self {
            buf: ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, width, height)),
        }
    }

    fn condensed(&self) -> String {
        let mut rows = Vec::new();
        for y in 0..self.buf.area.height {
            let mut row = String::new();
            for x in 0..self.buf.area.width {
                row.push_str(self.buf[(x, y)].symbol());
            }
            rows.push(
                row.chars()
                    .filter(|c| !c.is_whitespace())
                    .collect::<String>(),
            );
        }
        rows.join("\n")
    }
}

/// batch4_terminal_env FrameBackend 同款区域滚动（真实 rotate+清空，对应
/// scrolling-regions 语义）；本文件断言不触发滚动，实现只为满足特性腿的
/// 完整 trait。
#[cfg(feature = "scrolling-regions")]
fn t4a_scroll_region(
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

impl ratatui::backend::Backend for T4aFrameBackend {
    type Error = std::io::Error;

    #[cfg(feature = "scrolling-regions")]
    fn scroll_region_up(&mut self, region: std::ops::Range<u16>, n: u16) -> std::io::Result<()> {
        t4a_scroll_region(&mut self.buf, region, n, false);
        Ok(())
    }
    #[cfg(feature = "scrolling-regions")]
    fn scroll_region_down(&mut self, region: std::ops::Range<u16>, n: u16) -> std::io::Result<()> {
        t4a_scroll_region(&mut self.buf, region, n, true);
        Ok(())
    }
    fn draw<'a, I>(&mut self, content: I) -> std::io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a ratatui::buffer::Cell)>,
    {
        for (x, y, cell) in content {
            if x < self.buf.area.width && y < self.buf.area.height {
                self.buf[(x, y)] = cell.clone();
                let glyph_width = unicode_width::UnicodeWidthStr::width(cell.symbol()) as u16;
                for next in x + 1..x.saturating_add(glyph_width).min(self.buf.area.width) {
                    self.buf[(next, y)].reset();
                }
            }
        }
        Ok(())
    }
    fn hide_cursor(&mut self) -> std::io::Result<()> {
        Ok(())
    }
    fn show_cursor(&mut self) -> std::io::Result<()> {
        Ok(())
    }
    fn get_cursor_position(&mut self) -> std::io::Result<ratatui::layout::Position> {
        Ok(ratatui::layout::Position::ORIGIN)
    }
    fn set_cursor_position<P: Into<ratatui::layout::Position>>(
        &mut self,
        _p: P,
    ) -> std::io::Result<()> {
        Ok(())
    }
    fn clear(&mut self) -> std::io::Result<()> {
        Ok(())
    }
    fn clear_region(&mut self, _ct: ratatui::backend::ClearType) -> std::io::Result<()> {
        Ok(())
    }
    fn size(&self) -> std::io::Result<ratatui::layout::Size> {
        Ok(ratatui::layout::Size::new(
            self.buf.area.width,
            self.buf.area.height,
        ))
    }
    fn window_size(&mut self) -> std::io::Result<ratatui::backend::WindowSize> {
        Ok(ratatui::backend::WindowSize {
            columns_rows: ratatui::layout::Size::new(self.buf.area.width, self.buf.area.height),
            pixels: ratatui::layout::Size::new(0, 0),
        })
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl std::io::Write for T4aFrameBackend {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Todo 面板打开的 fullscreen 帧（真实 render_frame 管线）。
fn render_todo_dock_screen(width: u16, height: u16) -> String {
    render_todo_screen_with(
        width,
        height,
        json!({
            "todos": [
                { "content": "标题档扫描", "status": "in_progress" },
                { "content": "等一轮", "status": "pending" }
            ]
        }),
    )
}

/// 同上，夹具可换（style-blind 形状信道钉子用）。
fn render_todo_screen_with(width: u16, height: u16, todos: serde_json::Value) -> String {
    use dsh_build_tui::terminal::Terminal;
    use dsh_build_tui::tui::render_frame;

    let mut model = TimelineModel::new();
    model.apply(&event(1, kind::TODO_WRITE, todos));
    model.presentation_mut().todo_mut().open_and_focus();
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    let mut state = xai_ratatui_textarea::TextAreaState::default();
    let mut terminal = Terminal::new(T4aFrameBackend::new(width, height)).expect("terminal");
    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, true).expect("frame");
    terminal.backend().condensed()
}

/// 形状信道的入套件钉子（探针 追认）：`condensed` 只留字形不
/// 留颜色（T4aFrameBackend.draw 落盘时丢弃 style），三态字形 ▶/□/✓ 与选中
/// 标记 ▎ 同帧可辨 = 「风格盲渲染仍可辨」的结构证明。
#[test]
fn todo_three_states_and_cursor_stay_distinguishable_without_style() {
    let screen = render_todo_screen_with(
        90,
        30,
        json!({
            "todos": [
                { "content": "甲", "status": "in_progress" },
                { "content": "乙", "status": "completed" },
                { "content": "丙", "status": "pending" }
            ]
        }),
    );
    for glyph in ["▶", "✓", "□", "▎"] {
        assert!(
            screen.contains(glyph),
            "shape channel keeps {glyph} without any color: {screen}"
        );
    }
}

// 位提示）；两行是有限预览：全文 > 2 行时提示行末计数，全文读处
// 仍是 `Enter` → 只读视图（交付的 detached 查看器，本片只断言仍可用）。
// 折行判据与时间线同源（`wrap_line`，cluster 不切半），不自造折行规则。

fn overflow_rows(overflow: &dsh_build_tui::work_surfaces::TodoOverflow) -> Vec<String> {
    overflow.lines.iter().map(|line| line.to_string()).collect()
}

/// 长文本的读处 · 全文 > 2 行：提示行末计数，N 的算式与手算对照。
/// 内容「任务」×30 = 60 字 = 120 显示列，提示行预算 24 列 → 每行 12 字
/// （24 列）→ 折行 L = 5 行 → 预览前 2 行，**N = L − 2 = 3**；末行按
/// 计数 → Esc → Enter → 正文 的优先级保留尾巴（24 列下 Enter 整词让位），
/// 正文按 cluster 截到剩余预算。
#[test]
fn todo_overflow_previews_two_lines_and_counts_the_rest_ac11() {
    let content = "任务".repeat(30);
    let mut todo = todo_model(&[(content.as_str(), "pending")]);
    todo.dock_lines(10, 24, true); // dock 行渲染同帧回写 selected_truncated
    assert!(
        todo.selected_truncated(),
        "120 columns cannot fit a 20-column row"
    );
    let overflow = todo.selected_overflow(24).expect("truncated row overflows");
    assert_eq!(overflow.more_lines, 3, "N = L - 2 = 5 - 2");
    assert_eq!(overflow.lines.len(), 2, "the preview is capped at two rows");
    let rows = overflow_rows(&overflow);
    assert_eq!(
        rows[0],
        "任务".repeat(6),
        "first preview row = 12 chars = 24 display columns"
    );
    assert_eq!(
        rows[1], "任务… (+3 行) · Esc 收起",
        "last row keeps the counter + minimal Esc hint; Enter yields whole: {}",
        rows[1]
    );
    for row in &rows {
        assert!(
            UnicodeWidthStr::width(row.as_str()) <= 24,
            "preview row stays within the display budget: {row}"
        );
    }
    // 计数不得上条目行：条目行仍是单行截断 + 行尾 `…`（既有门控不变）。
    let dock: String = todo
        .dock_lines(10, 24, true)
        .iter()
        .map(|l| l.to_string())
        .collect();
    assert!(
        dock.contains('…') && !dock.contains("(+"),
        "item row truncates without the counter: {dock}"
    );
}

/// 长文本的读处 · 全文 ≤ 2 行：完整显示、无计数（合同表第一行「完整显示，
/// 无额外机制」）；提示只在真实空位里整词让位，正文绝不截。
#[test]
fn todo_overflow_fitting_in_two_lines_shows_all_without_counter() {
    let content = format!("{} 收尾", "任务".repeat(10));
    let mut todo = todo_model(&[(content.as_str(), "in_progress")]);
    todo.dock_lines(10, 24, true);
    assert!(todo.selected_truncated());
    let overflow = todo.selected_overflow(24).expect("truncated row overflows");
    assert_eq!(overflow.more_lines, 0, "L = 2 fits the preview: no counter");
    let rows = overflow_rows(&overflow);
    assert_eq!(
        rows.concat(),
        content,
        "both preview rows carry the complete text, nothing cut: {rows:?}"
    );
    for row in &rows {
        assert!(
            UnicodeWidthStr::width(row.as_str()) <= 24,
            "preview row within budget: {row}"
        );
    }
    assert!(
        !rows.concat().contains("(+"),
        "no counter when everything fits"
    );
}

/// 折行不切半字：段「界面👩‍💻界面」= 5 cluster = 10 显示列，👩‍💻（ZWJ
/// 序列）恒整字；预算 24 → 每行 12 cluster（24 列）；6 段 = 60 列 30 cluster
/// → L = 12+12+6 共 3 行 → N = 1；末行正文截到计数后的剩余预算（4 列 →
/// 「界面」整 cluster 停在 4 列，剩下 1 列放不下半个字）。
#[test]
fn todo_overflow_wraps_clusters_whole_emoji_included() {
    let content = "界面👩‍💻界面".repeat(6);
    let mut todo = todo_model(&[(content.as_str(), "pending")]);
    todo.dock_lines(10, 16, true);
    assert!(todo.selected_truncated());
    let overflow = todo.selected_overflow(24).expect("truncated row overflows");
    assert_eq!(overflow.more_lines, 1, "N = L - 2 = 3 - 2");
    let rows = overflow_rows(&overflow);
    assert_eq!(
        rows[0],
        format!("{}{}", "界面👩‍💻界面".repeat(2), "界面"),
        "row wraps on whole clusters only (12 clusters = 24 columns): {}",
        rows[0]
    );
    assert_eq!(
        rows[1], "👩‍💻界… (+1 行) · Esc 收起",
        "row 2 starts mid-segment (cluster 13); body cuts at a cluster boundary,\n     the counter's … marks it: {}",
        rows[1]
    );
    for row in &rows {
        assert!(
            UnicodeWidthStr::width(row.as_str()) <= 24,
            "preview row within budget, no half glyph: {row}"
        );
        assert!(
            !row.contains('\u{200d}') || row.contains("👩‍💻"),
            "ZWJ sequence never splits: {row}"
        );
    }
    assert_eq!(
        rows[0].matches("👩‍💻").count(),
        2,
        "every emoji survives the wrap whole: {}",
        rows[0]
    );
}

/// 既有截断门控继续生效：未截断行、未聚焦、面板收起、空清单都不产生溢出。
#[test]
fn todo_untruncated_or_unfocused_row_produces_no_overflow() {
    let mut todo = todo_model(&[("短任务", "pending")]);
    todo.dock_lines(10, 40, true);
    assert!(!todo.selected_truncated());
    assert!(
        todo.selected_overflow(40).is_none(),
        "untruncated row: the existing gate keeps the hint bar"
    );
    let content = "任务".repeat(40);
    let mut long = todo_model(&[(content.as_str(), "pending")]);
    long.dock_lines(10, 24, true);
    assert!(long.selected_truncated());
    assert!(long.selected_overflow(24).is_some());
    long.unfocus();
    assert!(
        long.selected_overflow(24).is_none(),
        "unfocused: no overflow (focus arm of the same gate)"
    );
    long.dock_lines(10, 24, true);
    long.close();
    assert!(
        long.selected_overflow(24).is_none(),
        "collapsed panel: no overflow"
    );
    let mut empty = todo_model(&[]);
    empty.dock_lines(10, 24, true);
    assert!(
        empty.selected_overflow(24).is_none(),
        "placeholder plan: no overflow"
    );
}

/// Stage 4: `/todo` is a ModalSheet, so the long-row overflow is expressed by
/// the sheet itself (bounded row window + the compact `… (+N 行)` preview
/// primitive + `Enter` full text). The Fullscreen bottom bar no longer competes
/// with Todo for its single row.
fn render_focused_todo_screen(width: u16, height: u16, content: &str) -> String {
    use dsh_build_tui::terminal::Terminal;
    use dsh_build_tui::tui::render_frame;

    let mut model = TimelineModel::new();
    model.apply(&event(
        1,
        kind::TODO_WRITE,
        json!({ "todos": [{ "content": content, "status": "in_progress" }] }),
    ));
    model.presentation_mut().todo_mut().open_and_focus();
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    let mut state = xai_ratatui_textarea::TextAreaState::default();
    let mut terminal = Terminal::new(T4aFrameBackend::new(width, height)).expect("terminal");
    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, true).expect("frame");
    terminal.backend().condensed()
}

#[test]
fn todo_sheet_keeps_the_compact_overflow_notice_and_releases_the_bottom_bar() {
    let screen = render_focused_todo_screen(80, 24, "任务".repeat(80).as_str());
    assert!(
        screen.contains("待办清单"),
        "the sheet renders its title: {screen}"
    );
    assert!(
        screen.contains("进行中1"),
        "the slice A progress header renders in the same frame: {screen}"
    );
    assert!(
        screen.contains("Esc收起"),
        "the one-row sheet footer names the collapse action: {screen}"
    );
    assert!(
        !screen.contains("↑↓选择·Esc收起"),
        "the retired dock bar hints are gone: {screen}"
    );
    // A compact passive summary carries the full count in one narrow row.
    let mut todo = dsh_build_tui::work_surfaces::TodoModel::default();
    todo.apply(
        (0..12)
            .map(|i| TodoItem {
                content: format!("任务{i}"),
                status: "pending".into(),
            })
            .collect(),
    );
    let summary = todo.progress_line(18).unwrap();
    assert!(summary.to_string().contains("□12"));
    assert!(summary.width() <= 18);
}

//
// （阶段 3 收尾）：旧的 Tasks 停靠面板已退役，后台 job 快照不再自动打开
// 任何工作面。快照只更新 jobs 活态数据，不得动用户手动打开的 Todo / 队列 /
// 正在阅读的子会话转写。
// Viewer 的标题/提示是固定 chrome，滚动只归正文；首屏必须包含正文
// 物理行，且 chrome 不得把整个内容区吃空（不看截图时序）。

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

#[test]
fn todo_panel_is_untouched_by_background_job_snapshots() {
    let mut model = TimelineModel::new();
    model.apply(&event(
        1,
        kind::TODO_WRITE,
        json!({ "todos": [
            { "content": "保持可见", "status": "in_progress" },
            { "content": "随后完成", "status": "pending" }
        ] }),
    ));
    model.open_todo_panel();
    assert!(
        model.todo_panel_open() && model.todo_focused(),
        "fixture precondition: the user opened and focused Todo"
    );

    // First live job of the turn feeds the live job projection only.
    model.apply(
        &event(
            u32::MAX,
            kind::WORK_SURFACE_SNAPSHOT,
            snapshot(
                1,
                false,
                json!([{
                    "id": "job-1", "kind": "bash", "label": "sleep 3",
                    "status": "running", "origin": "background", "startedAt": 1.0
                }]),
                json!([]),
            ),
        )
        .with_control(true),
    );
    assert!(
        model.todo_panel_open(),
        "a background-job snapshot must not hide the manually opened Todo"
    );
    assert!(
        model.todo_focused(),
        "a snapshot transfers no keyboard ownership: Todo keeps focus"
    );
    assert!(
        model.work_surface_keyboard(),
        "the focused Todo remains the keyboard owner"
    );

    // Settling the job only updates the live rows. Todo visibility and focus
    // are not collateral: the live panel stays observable.
    model.apply(
        &event(
            u32::MAX,
            kind::WORK_SURFACE_SNAPSHOT,
            snapshot(2, false, json!([]), json!([])),
        )
        .with_control(true),
    );
    assert!(
        model.todo_panel_open() && model.todo_focused(),
        "settle never permanently hides the Todo panel"
    );

    // A later live job (the Team workbench's Commands row) still transfers no
    // ownership to any retired pane and leaves the Todo in place.
    model.apply(
        &event(
            u32::MAX,
            kind::WORK_SURFACE_SNAPSHOT,
            snapshot(
                3,
                false,
                json!([{
                    "id": "job-2", "kind": "bash", "label": "sleep 4",
                    "status": "running", "origin": "background", "startedAt": 2.0
                }]),
                json!([]),
            ),
        )
        .with_control(true),
    );
    assert!(model.todo_panel_open() && model.todo_focused());
    assert!(model.work_surface_keyboard());
}

#[test]
fn transcript_survives_background_job_snapshots() {
    let mut model = TimelineModel::new();
    model.apply(
        &event(
            u32::MAX,
            kind::CHAT_START,
            json!({ "sessionId": "parent", "generation": 4 }),
        )
        .with_control(true),
    );
    model.apply(
        &event(
            u32::MAX,
            kind::WORK_SURFACE_SNAPSHOT,
            snapshot(
                1,
                true,
                json!([]),
                json!([{
                    "kind": "child", "id": "child-1", "activity": "inactive",
                    "mode": "one-shot", "label": "worker"
                }]),
            ),
        )
        .with_control(true),
    );
    model.apply(
        &event(
            u32::MAX,
            kind::SUBAGENT_TRANSCRIPT,
            serde_json::to_value(TranscriptSnapshot {
                parent_session_id: "parent".into(),
                child_session_id: "child-1".into(),
                generation: 4,
                revision: 1,
                mode: "one-shot".into(),
                label: Some("worker".into()),
                activity: "inactive".into(),
                theme: None,
                events: vec![event(
                    1,
                    kind::USER_MESSAGE,
                    json!({ "content": "child log" }),
                )],
            })
            .unwrap(),
        )
        .with_control(true),
    );
    assert!(model.transcript_open());

    // A live job only updates the rows. The transcript is a read-only modal
    // and must survive; an asynchronous snapshot may not close what the user
    // is reading.
    model.apply(
        &event(
            u32::MAX,
            kind::WORK_SURFACE_SNAPSHOT,
            snapshot(
                2,
                false,
                json!([{
                    "id": "job-1", "kind": "bash", "label": "sleep 3",
                    "status": "running", "origin": "background", "startedAt": 1.0
                }]),
                json!([{
                    "kind": "child", "id": "child-1", "activity": "inactive",
                    "mode": "one-shot", "label": "worker"
                }]),
            ),
        )
        .with_control(true),
    );
    assert!(
        model.transcript_open(),
        "snapshot must not close the transcript"
    );
    assert!(
        model.transcript_child_in_timeline_focus(),
        "the transcript keeps the reading keys"
    );
    assert!(model.work_surface_keyboard());

    // Settling the job updates the rows only.
    model.apply(
        &event(
            u32::MAX,
            kind::WORK_SURFACE_SNAPSHOT,
            snapshot(
                3,
                false,
                json!([]),
                json!([{
                    "kind": "child", "id": "child-1", "activity": "inactive",
                    "mode": "one-shot", "label": "worker"
                }]),
            ),
        )
        .with_control(true),
    );
    assert!(model.transcript_open());
    assert!(model.transcript_child_in_timeline_focus());
}

#[test]
fn focused_queue_survives_background_job_snapshots() {
    let mut model = TimelineModel::new();
    model.apply(
        &event(
            u32::MAX,
            kind::CHAT_START,
            json!({ "sessionId": "parent", "generation": 4 }),
        )
        .with_control(true),
    );
    model.apply(
        &event(
            u32::MAX,
            kind::SUBMISSION_QUEUE,
            json!({ "items": [{
                "id": "queued-1", "kind": "prompt", "state": "queued",
                "summary": "queued turn", "cancellable": true, "steerable": false
            }] }),
        )
        .with_control(true),
    );
    model.queue_mut().open();
    assert!(
        model.queue_has_keyboard(),
        "fixture precondition: the user focused the queue"
    );

    model.apply(
        &event(
            u32::MAX,
            kind::WORK_SURFACE_SNAPSHOT,
            snapshot(
                1,
                false,
                json!([{
                    "id": "job-1", "kind": "bash", "label": "sleep 3",
                    "status": "running", "origin": "background", "startedAt": 1.0
                }]),
                json!([]),
            ),
        )
        .with_control(true),
    );
    assert!(model.queue_open(), "snapshot must not close the queue pane");
    assert!(
        model.queue_has_keyboard(),
        "the focused queue keeps the keyboard"
    );
    assert!(!model.work_surface_keyboard());

    model.apply(
        &event(
            u32::MAX,
            kind::WORK_SURFACE_SNAPSHOT,
            snapshot(2, false, json!([]), json!([])),
        )
        .with_control(true),
    );
    assert!(model.queue_open() && model.queue_has_keyboard());
}

#[test]
fn transcript_queue_and_retired_tasks_stay_absent_at_standard_sizes() {
    use dsh_build_tui::terminal::Terminal;
    use dsh_build_tui::tui::render_frame;

    let mut model = TimelineModel::new();
    model.apply(
        &event(
            u32::MAX,
            kind::CHAT_START,
            json!({ "sessionId": "parent", "generation": 4 }),
        )
        .with_control(true),
    );
    model.apply(
        &event(
            u32::MAX,
            kind::WORK_SURFACE_SNAPSHOT,
            snapshot(
                1,
                true,
                json!([]),
                json!([{
                    "kind": "child", "id": "child-1", "activity": "inactive",
                    "mode": "one-shot", "label": "worker"
                }]),
            ),
        )
        .with_control(true),
    );
    model.apply(
        &event(
            u32::MAX,
            kind::SUBAGENT_TRANSCRIPT,
            serde_json::to_value(TranscriptSnapshot {
                parent_session_id: "parent".into(),
                child_session_id: "child-1".into(),
                generation: 4,
                revision: 1,
                mode: "one-shot".into(),
                label: Some("worker".into()),
                activity: "inactive".into(),
                theme: None,
                events: vec![event(
                    1,
                    kind::USER_MESSAGE,
                    json!({ "content": "child log" }),
                )],
            })
            .unwrap(),
        )
        .with_control(true),
    );
    model.apply(
        &event(
            u32::MAX,
            kind::SUBMISSION_QUEUE,
            json!({ "items": [{
                "id": "queued-1", "kind": "prompt", "state": "queued",
                "summary": "queued turn", "cancellable": true, "steerable": false
            }] }),
        )
        .with_control(true),
    );
    model.queue_mut().open();
    model.apply(
        &event(
            u32::MAX,
            kind::WORK_SURFACE_SNAPSHOT,
            snapshot(
                2,
                false,
                json!([{
                    "id": "job-1", "kind": "bash", "label": "sleep 3",
                    "status": "running", "origin": "background", "startedAt": 1.0
                }]),
                json!([{
                    "kind": "child", "id": "child-1", "activity": "inactive",
                    "mode": "one-shot", "label": "worker"
                }]),
            ),
        )
        .with_control(true),
    );
    assert!(model.transcript_open() && model.queue_open());

    for (width, height) in [(80u16, 24u16), (60, 20)] {
        let mut textarea = xai_ratatui_textarea::TextArea::new();
        let mut state = xai_ratatui_textarea::TextAreaState::default();
        let mut terminal = Terminal::new(T4aFrameBackend::new(width, height)).expect("terminal");
        render_frame(&mut terminal, &mut model, &mut textarea, &mut state, true).expect("frame");
        let screen = terminal.backend().condensed();
        assert!(screen.contains("成员记录"), "{width}x{height}: {screen}");
        assert!(
            !screen.contains("sleep3") && !screen.contains("Commands"),
            "no Tasks dock under the transcript at {width}x{height}: {screen}"
        );
    }
}

#[test]
fn todo_full_text_viewer_shows_body_on_open_across_standard_sizes() {
    use dsh_build_tui::terminal::Terminal;
    use dsh_build_tui::tui::{render_frame, viewer_modal_size};

    let body = (0..8)
        .map(|i| format!("BODY-ROW-{i:02} 待办全文正文"))
        .collect::<Vec<_>>()
        .join("\n");

    for (width, height) in [(60u16, 20u16), (80, 24), (120, 32)] {
        let shared = SharedState::new();
        let mut textarea = xai_ratatui_textarea::TextArea::new();
        let mut state = xai_ratatui_textarea::TextAreaState::default();
        let mut model = TimelineModel::new();
        model.apply(&event(
            1,
            kind::TODO_WRITE,
            json!({ "todos": [{ "content": body, "status": "in_progress" }] }),
        ));
        model.presentation_mut().todo_mut().open_and_focus();
        let selected_before = model.presentation().todo().selected();

        let mut terminal = Terminal::new(T4aFrameBackend::new(width, height)).expect("terminal");
        render_frame(&mut terminal, &mut model, &mut textarea, &mut state, true).expect("frame");

        // The real Todo Enter route opens the detached viewer.
        handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
        assert!(
            model.fullscreen().viewer().is_some(),
            "Todo Enter opens the full text viewer at {width}x{height}"
        );
        render_frame(&mut terminal, &mut model, &mut textarea, &mut state, true).expect("frame");
        // The modal's content geometry is the geometry the renderer just used;
        // `viewer_lines` is the exact row projection painted inside it. Reading
        // the whole terminal would also see the docked Todo row underneath.
        let (copy_w, copy_h) = viewer_modal_size(&model);
        let open_text: String = model
            .fullscreen_mut()
            .viewer_lines(copy_w, copy_h)
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            open_text.contains("Todo"),
            "viewer title stays visible at {width}x{height}: {open_text}"
        );
        assert!(
            open_text.contains("BODY-ROW-00"),
            "the first body row must be visible on open at {width}x{height}: {open_text}"
        );
        assert_eq!(
            model.fullscreen().viewer().unwrap().scroll(),
            0,
            "opening starts at the body's first row at {width}x{height}"
        );

        // Visible copy is WYSIWYG body-only; whole copy preserves every byte.
        let visible = model
            .copy_viewer_selected_block()
            .expect("the selected body block is copyable")
            .text
            .expect("copy action carries text");
        assert!(
            visible.contains("BODY-ROW-00"),
            "block copy includes the body row: {visible:?}"
        );
        assert!(
            !visible.contains("PageDown") && !visible.contains("Esc back"),
            "chrome rows never enter block copy: {visible:?}"
        );
        let whole = model
            .copy_viewer_whole_block()
            .expect("whole copy")
            .text
            .expect("whole copy text");
        assert_eq!(whole, body, "whole copy keeps the exact source bytes");

        // PageDown moves the body (not the pinned chrome), PageUp returns.
        // Stage 4: the Todo sheet no longer eats timeline rows, so a tall
        // window can fit the whole body; then there is nothing to scroll and
        // PageDown must not invent movement.
        handle_key(&key(KeyCode::PageDown), &shared, &mut textarea, &mut model);
        let after_page = model.fullscreen().viewer().unwrap().scroll();
        let body_fits = open_text.contains("BODY-ROW-07");
        if body_fits {
            assert_eq!(
                after_page, 0,
                "a fully visible body has nothing to scroll at {width}x{height}"
            );
        } else {
            assert!(
                after_page > 0,
                "PageDown scrolls the overflowing body at {width}x{height}"
            );
        }
        render_frame(&mut terminal, &mut model, &mut textarea, &mut state, true).expect("frame");
        let (page_w, page_h) = viewer_modal_size(&model);
        let scrolled: String = model
            .fullscreen_mut()
            .viewer_lines(page_w, page_h)
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        // Page step depends on the modal's visible height, which follows the
        // (now taller) composer: assert a later body window rather than one
        // fixed row number. When the whole body already fits there is no page
        // to step to, so the first row must stay visible instead.
        let later_row = (1..8).any(|i| scrolled.contains(&format!("BODY-ROW-{i:02}")));
        if body_fits {
            assert!(
                scrolled.contains("BODY-ROW-00") && scrolled.contains("BODY-ROW-07"),
                "the whole body stays visible at {width}x{height}: {scrolled}"
            );
        } else {
            assert!(
                !scrolled.contains("BODY-ROW-00") && later_row,
                "the next body window is visible at {width}x{height}: {scrolled}"
            );
        }
        handle_key(&key(KeyCode::PageUp), &shared, &mut textarea, &mut model);
        assert_eq!(
            model.fullscreen().viewer().unwrap().scroll(),
            0,
            "PageUp returns to the first body row"
        );

        // The retired raw toggle is a consumed no-op: it never changes the
        // source or creates a second rendered mode.
        handle_key(&key(KeyCode::Char('r')), &shared, &mut textarea, &mut model);
        assert_eq!(
            model.fullscreen().viewer_copy_text().as_deref(),
            Some(body.as_str())
        );

        // Resize/clamp: a wider, taller window keeps a body row and a valid
        // scroll; no chrome-only frame is possible.
        model
            .fullscreen_mut()
            .set_timeline_rect(Some(ratatui::layout::Rect::new(0, 0, 120, 21)));
        let (resize_w, resize_h) = viewer_modal_size(&model);
        let resized: Vec<String> = model
            .fullscreen_mut()
            .viewer_lines(resize_w, resize_h)
            .iter()
            .map(ToString::to_string)
            .collect();
        assert!(
            resized.iter().any(|row| row.contains("BODY-ROW-00")),
            "resize keeps the first body row visible: {resized:?}"
        );

        // Escape closes the viewer back to the same Todo selection/focus.
        handle_key(&key(KeyCode::Esc), &shared, &mut textarea, &mut model);
        assert!(model.fullscreen().viewer().is_none());
        assert!(model.todo_focused(), "Escape returns focus to Todo");
        assert_eq!(
            model.presentation().todo().selected(),
            selected_before,
            "Escape preserves the Todo selection"
        );
    }
}


/// Assistant node with a multi-row body, full time and full usage metadata —
/// the long-chrome case the probed outside the repo.
fn assistant_with_time_and_usage(seq: u32) -> PresentationEvent {
    let body = (0..12)
        .map(|i| format!("- BODY-ROW-{i:02} assistant body"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut event = event(
        seq,
        kind::ASSISTANT_MESSAGE,
        json!({
            "content": body,
            "usage": {
                "inputTokens": 1234,
                "outputTokens": 56_780,
                "cacheReadTokens": 900,
                "reasoningTokens": 42
            }
        }),
    );
    event.time = Some(1_700_000_000_000.0);
    event
}

/// One summarizing compaction lifecycle shadows the assistant node, while the
/// source body/time/usage stay intact (Session Log is the only truth).
fn shadowed_assistant_model() -> TimelineModel {
    let mut model = TimelineModel::new();
    model.apply(&assistant_with_time_and_usage(1));
    model.apply(&event(
        2,
        kind::COMPACTION_START,
        json!({ "compactionId": "c1", "turn": 1 }),
    ));
    model.apply(&event(
        3,
        kind::COMPACTION_SUMMARY,
        json!({
            "compactionId": "c1",
            "summary": [{ "type": "text", "text": "summary" }],
            "shadowedSeqs": [1],
            "shadowedTokenCount": 123,
        }),
    ));
    let mut replace = event(
        4,
        kind::USER_MESSAGE,
        json!({ "content": "compacted summary", "id": "u2" }),
    );
    replace.surface_op = Some(json!({ "op": "replace", "startSeq": 1, "endSeq": 1 }));
    replace.source_event_seqs = Some(vec![1]);
    model.apply(&replace);
    model.apply(&event(
        5,
        kind::COMPACTION_END,
        json!({ "compactionId": "c1", "turn": 1 }),
    ));
    model
}

/// Paint one real frame and return the style-blind glyph text, exactly what
/// the terminal would show (newline per terminal row).
fn painted_screen(model: &mut TimelineModel, width: u16, height: u16) -> String {
    use dsh_build_tui::terminal::Terminal;
    use dsh_build_tui::tui::render_frame;

    let mut textarea = xai_ratatui_textarea::TextArea::new();
    let mut state = xai_ratatui_textarea::TextAreaState::default();
    let mut terminal = Terminal::new(T4aFrameBackend::new(width, height)).expect("terminal");
    render_frame(&mut terminal, model, &mut textarea, &mut state, true).expect("frame");
    terminal.backend().condensed()
}

#[test]
fn team_members_reflect_activity_and_keep_diagnostics_visible() {
    let mut model = TimelineModel::new();
    let mut editor = xai_ratatui_textarea::TextArea::new();
    let shared = SharedState::new();
    for (revision, activity) in [(1, "running"), (2, "inactive"), (3, "running")] {
        let mut payload = snapshot(
            revision,
            false,
            json!([]),
            json!([
                { "kind": "child", "id": "child-1", "activity": activity, "mode": "continuable",
                  "label": "scout", "depth": 2, "canStop": activity == "running" },
                { "kind": "diagnostic", "id": "diag-1", "activity": "inactive", "mode": "",
                  "label": "old-row", "reason": "corrupt record" }
            ]),
        );
        payload["team"] =
            json!({ "available": true, "enabled": true, "saving": false, "tasks": [] });
        model.apply(&event(u32::MAX, kind::WORK_SURFACE_SNAPSHOT, payload).with_control(true));
        assert_eq!(
            model.work_running_line(120).is_some(),
            activity == "running"
        );
        if revision == 1 {
            assert!(!model.modal_overlay_open());
            model.apply(&event(u32::MAX, kind::TASKS_PANE_OPEN, json!({})).with_control(true));
        }
        let screen = painted_screen(&mut model, 100, 30);
        assert!(
            screen.contains("Team工作台") && screen.contains("old-rowcorruptrecord"),
            "{screen}"
        );
        let row = if activity == "running" {
            "scout运行中"
        } else {
            "scout暂无活动"
        };
        assert!(screen.contains(row), "{screen}");
        assert!(
            screen.contains("驻留未知(2)") && screen.contains("old-rowcorruptrecord"),
            "{screen}"
        );
        for banned in [
            "[未确认]",
            "可继续",
            "仅会话活动",
            "Session activity only",
            "未驻留",
            "resume",
        ] {
            assert!(!screen.contains(banned), "{banned}: {screen}");
        }
        let diag = screen
            .lines()
            .find(|line| line.contains("old-row"))
            .expect("diagnostic row");
        assert!(
            !diag.contains("运行中") && !diag.contains("暂无活动") && !diag.contains("空闲"),
            "diagnostic row reports its reason, not an inferred activity: {diag}"
        );

        handle_key(
            &KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL),
            &shared,
            &mut editor,
            &mut model,
        );
        let actions = shared.sink.lock().unwrap().drain();
        if activity == "running" {
            assert_eq!(actions.len(), 1);
            assert_eq!(actions[0].r#type, "subagent-interrupt");
            assert_eq!(actions[0].child_session_id.as_deref(), Some("child-1"));
        } else {
            assert!(actions.is_empty(), "an inactive member has no stop action");
        }
    }
}

fn viewer_rows_text(model: &mut TimelineModel, width: usize, height: usize) -> Vec<String> {
    model
        .fullscreen_mut()
        .viewer_lines(width, height)
        .iter()
        .map(ToString::to_string)
        .collect()
}

/// Scroll up with the normal Viewer key until every expected field is painted.
/// Returns the screens that were actually on the terminal.
fn scroll_until_painted(
    model: &mut TimelineModel,
    width: u16,
    height: u16,
    expected: &[&str],
) -> (String, bool) {
    let mut painted = painted_screen(model, width, height);
    let mut found = expected.iter().all(|needle| painted.contains(needle));
    for _ in 0..8 {
        if found {
            break;
        }
        assert!(
            model.fullscreen_mut().handle_key(&key(KeyCode::PageUp)),
            "PageUp must be consumed by the open viewer"
        );
        let screen = painted_screen(model, width, height);
        painted.push_str(&screen);
        found = expected.iter().all(|needle| painted.contains(needle));
    }
    (painted, found)
}

/// Selected-block copy must contain the body tokens and no metadata/UI chrome.
/// Exact whole payloads are pinned in `reader_blocks`; this shared helper keeps
/// the cross-surface geometry/selection assertions honest.
fn assert_copy_is_visible_body(model: &mut TimelineModel, _width: usize, _height: usize) {
    let rows = viewer_rows_text(model, _width, _height);
    let visible_body: Vec<String> = rows
        .iter()
        .filter(|row| row.contains("BODY-ROW-"))
        .map(|row| row.trim_start_matches("  ").to_string())
        .collect();
    let text = model
        .copy_viewer_selected_block()
        .map(|action| action.text.expect("copy always carries text"));
    for chrome in [
        "Assistant",
        "2023-11-14",
        "22:13:20",
        "↑ 1.2k",
        "缓存读 900",
        "已压缩 · 原文保留",
        "Esc",
        "▏",
    ] {
        assert!(
            text.as_deref().is_none_or(|text| !text.contains(chrome)),
            "chrome/metadata {chrome:?} never enters block copy: {text:?}"
        );
    }
    if !visible_body.is_empty() {
        let text = text.expect("visible body rows must be copyable");
        for row in &visible_body {
            let token = row
                .split_whitespace()
                .find(|part| part.starts_with("BODY-ROW-"))
                .unwrap_or(row.trim());
            assert!(
                text.contains(token),
                "selected block copy keeps visible body row {token:?}: {text:?}"
            );
        }
    }
}

#[test]
fn viewer_time_usage_metadata_is_reachable_by_normal_scrolling_at_standard_sizes() {
    for (width, height) in [(60u16, 20u16), (80, 24), (120, 32)] {
        let mut model = TimelineModel::new();
        model.apply(&assistant_with_time_and_usage(1));
        // Establish the real modal geometry through the renderer.
        let _ = painted_screen(&mut model, width, height);
        model.fullscreen_mut().jump_end();
        model.fullscreen_mut().open_viewer();
        let (copy_w, copy_h) = viewer_modal_size(&model);

        let open_rows = viewer_rows_text(&mut model, copy_w, copy_h);
        let open_text = open_rows.join("\n");
        assert!(
            open_text.contains("Assistant"),
            "viewer title stays visible at {width}x{height}: {open_text}"
        );
        assert!(
            open_rows.iter().any(|row| row.contains("BODY-ROW-00")),
            "readable real body on open at {width}x{height}: {open_text}"
        );
        assert_copy_is_visible_body(&mut model, copy_w, copy_h);

        // Full timestamp and usage metadata remain reachable through the
        // normal viewer scroll, and they are really painted — not merely held
        // in the model. The style-blind screen drops spaces, so match tokens.
        let painted = scroll_until_painted(
            &mut model,
            width,
            height,
            &["2023-11-14", "22:13:20", "↑1.2k·↓56.8k·缓存读900·推理42"],
        );
        assert!(
            painted.1,
            "time+usage metadata unreachable at {width}x{height}: {}",
            painted.0
        );
        // While the metadata rows are on screen, copy still owns body bytes
        // only (metadata and title/hint are chrome).
        assert_copy_is_visible_body(&mut model, copy_w, copy_h);
    }
}

#[test]
fn shadowed_viewer_badge_and_metadata_are_reachable_at_standard_sizes() {
    for (width, height) in [(60u16, 20u16), (80, 24), (120, 32)] {
        let mut model = shadowed_assistant_model();
        let _ = painted_screen(&mut model, width, height);
        model.fullscreen_mut().move_selection(-100);
        model.fullscreen_mut().open_viewer();
        assert!(
            model.fullscreen().viewer().is_some(),
            "the first projected entry opens the shadowed node at {width}x{height}"
        );
        let (copy_w, copy_h) = viewer_modal_size(&model);
        let open_rows = viewer_rows_text(&mut model, copy_w, copy_h);
        assert!(
            open_rows.iter().any(|row| row.contains("BODY-ROW-00")),
            "shadowed body stays readable on open at {width}x{height}: {open_rows:?}"
        );

        let painted = scroll_until_painted(
            &mut model,
            width,
            height,
            &[
                "已压缩·原文保留",
                "2023-11-14",
                "22:13:20",
                "↑1.2k·↓56.8k·缓存读900·推理42",
            ],
        );
        assert!(
            painted.1,
            "shadow badge/time/usage unreachable at {width}x{height}: {}",
            painted.0
        );
        assert_copy_is_visible_body(&mut model, copy_w, copy_h);
    }
}

#[test]
fn todo_paints_alone_with_one_focus_marker_at_standard_sizes() {
    for (width, height) in [(60u16, 20u16), (80, 24), (120, 32)] {
        let mut model = TimelineModel::new();
        model.apply(&event(
            1,
            kind::TODO_WRITE,
            json!({ "todos": [
                { "content": "保持可见", "status": "in_progress" },
                { "content": "随后完成", "status": "pending" }
            ] }),
        ));
        model.open_todo_panel();
        assert!(
            model.todo_panel_open() && model.todo_focused(),
            "fixture precondition: the user opened and focused Todo"
        );
        // A live background job updates rows only; the retired Tasks dock does
        // not appear next to the Todo dock.
        model.apply(
            &event(
                u32::MAX,
                kind::WORK_SURFACE_SNAPSHOT,
                snapshot(
                    1,
                    false,
                    json!([{
                        "id": "job-1", "kind": "bash", "label": "sleep 3",
                        "status": "running", "origin": "background", "startedAt": 1.0
                    }]),
                    json!([]),
                ),
            )
            .with_control(true),
        );

        let screen = painted_screen(&mut model, width, height);
        assert!(
            screen.contains("保持可见"),
            "Todo row is painted at {width}x{height}: {screen}"
        );
        assert!(
            screen.contains("待办"),
            "Todo title row is painted at {width}x{height}: {screen}"
        );
        assert!(
            !screen.contains("sleep3") && !screen.contains("Commands"),
            "no retired Tasks dock row is painted next to Todo at {width}x{height}: {screen}"
        );
        assert_eq!(
            screen.matches('▎').count(),
            1,
            "exactly one focus marker (Todo owns the keyboard) at {width}x{height}: {screen}"
        );
        assert!(
            model.todo_focused(),
            "painted coexistence keeps focus ownership at {width}x{height}"
        );
    }
}

#[test]
fn selected_completed_todo_row_is_a_full_width_readable_band() {
    let mut todo = dsh_build_tui::work_surfaces::TodoModel::default();
    todo.apply(vec![TodoItem {
        content: "完成项".into(),
        status: "completed".into(),
    }]);
    todo.open_and_focus();
    let line = todo.dock_lines(1, 40, true).remove(0);
    assert_eq!(line.width(), 40, "selected row fills the dock width");
    assert_eq!(
        line.style.bg,
        Some(dsh_build_tui::theme::selection_row_bg())
    );
    assert!(line.to_string().contains('✓'));
    for span in &line.spans {
        if let Some(fg) = span.style.fg {
            assert!(
                dsh_build_tui::theme::is_selection_foreground(fg),
                "completed-row foreground resolves readable: {span:?}"
            );
        }
    }
}

/// Minimal/Fullscreen child transcript frame through the real render pipeline.
fn render_transcript_frame(
    width: u16,
    height: u16,
    minimal: bool,
    rows: usize,
) -> (Vec<String>, Option<ratatui::layout::Rect>) {
    use dsh_build_tui::terminal::Terminal;
    use dsh_build_tui::tui::render_frame;

    let mut model = TimelineModel::new();
    model.apply(
        &event(
            u32::MAX,
            kind::CHAT_START,
            json!({ "sessionId": "parent", "generation": 4 }),
        )
        .with_control(true),
    );
    if minimal {
        model.apply(
            &event(u32::MAX, kind::SCREEN_MODE, json!({ "mode": "minimal" })).with_control(true),
        );
    }
    model.apply(
        &event(
            u32::MAX,
            kind::WORK_SURFACE_SNAPSHOT,
            snapshot(
                1,
                true,
                json!([]),
                json!([{
                    "kind": "child", "id": "child", "activity": "running",
                    "mode": "continuable", "hasChildren": false
                }]),
            ),
        )
        .with_control(true),
    );
    let events: Vec<serde_json::Value> = (0..rows)
        .map(|index| {
            json!({
                "seq": index,
                "kind": "user_message",
                "payload": { "content": format!("BODY_ROW_{index:02}"), "id": format!("m{index:02}") }
            })
        })
        .collect();
    model.apply(
        &event(
            u32::MAX,
            kind::SUBAGENT_TRANSCRIPT,
            json!({
                "parentSessionId": "parent", "childSessionId": "child", "generation": 4,
                "revision": 2, "mode": "continuable",
                "label": "M".repeat(70),
                "activity": "running", "events": events
            }),
        )
        .with_control(true),
    );
    assert!(model.transcript_open());
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    let mut state = xai_ratatui_textarea::TextAreaState::default();
    let mut terminal = Terminal::new(T4aFrameBackend::new(width, height)).expect("terminal");
    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, true).expect("frame");
    let rows = (0..height)
        .map(|y| {
            (0..width)
                .map(|x| terminal.backend().buf[(x, y)].symbol().to_string())
                .collect::<String>()
        })
        .collect();
    (rows, model.composer_block_rect())
}

fn render_transcript_screen(width: u16, height: u16, minimal: bool, rows: usize) -> String {
    let (rows, _) = render_transcript_frame(width, height, minimal, rows);
    rows.into_iter()
        .map(|row| {
            row.chars()
                .filter(|c| !c.is_whitespace())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn minimal_queue_overlay_stops_above_the_composer_top_border() {
    use dsh_build_tui::terminal::Terminal;
    use dsh_build_tui::tui::render_frame;

    let mut model = TimelineModel::new();
    model.apply(
        &event(u32::MAX, kind::SCREEN_MODE, json!({ "mode": "minimal" })).with_control(true),
    );
    model.apply(
        &event(
            u32::MAX,
            "submission_queue_open",
            json!({ "items": (1..=12).map(|index| json!({
                "id": format!("m{index}"), "kind": "prompt", "state": "queued",
                "summary": format!("queued-{index}"), "cancellable": true,
                "steerable": true
            })).collect::<Vec<_>>() }),
        )
        .with_control(true),
    );
    assert!(model.queue_open());
    let mut textarea = xai_ratatui_textarea::TextArea::new();
    let mut state = xai_ratatui_textarea::TextAreaState::default();
    let mut terminal = Terminal::new(T4aFrameBackend::new(80, 24)).expect("terminal");
    render_frame(&mut terminal, &mut model, &mut textarea, &mut state, true).expect("frame");
    let rows: Vec<String> = (0..24)
        .map(|y| {
            (0..80)
                .map(|x| terminal.backend().buf[(x, y)].symbol().to_string())
                .collect()
        })
        .collect();
    let block = model.composer_block_rect().expect("composer block rect");
    let queue_title = rows
        .iter()
        .position(|row| {
            row.split_whitespace()
                .collect::<String>()
                .contains("提交队列")
        })
        .expect("Minimal queue overlay title");
    let panel_bottom = rows
        .iter()
        .enumerate()
        .skip(queue_title)
        .find(|(_, row)| row.contains('╰'))
        .map(|(y, _)| y)
        .expect("queue overlay bottom border");
    assert!(
        panel_bottom < block.y as usize,
        "queue overlay bottom {panel_bottom} must stay above composer top {}: {rows:?}",
        block.y
    );
    assert!(
        rows[block.y as usize].contains("────"),
        "composer top border must survive the queue overlay: {:?}",
        rows[block.y as usize]
    );
}

#[test]
fn minimal_transcript_is_full_area_with_body_and_keeps_the_composer() {
    let screen = render_transcript_screen(130, 40, true, 4);
    assert!(
        screen.contains("成员记录"),
        "transcript title missing: {screen}"
    );
    assert!(
        screen.contains("BODY_ROW_03"),
        "Minimal transcript rendered no child body: {screen}"
    );
    assert!(
        screen.contains("输入消息"),
        "the full-area transcript must not cover the composer: {screen}"
    );
}

#[test]
fn minimal_transcript_stops_at_the_composer_top_border_not_the_textarea() {
    let (rows, block) = render_transcript_frame(130, 40, true, 4);
    let block = block.expect("composer block rect");
    assert_eq!(
        block.height, 3,
        "Minimal composer has one divider, edit row and status row"
    );
    let top = &rows[block.y as usize];
    assert!(
        top.contains("────"),
        "composer top border must survive the transcript overlay: {top:?}"
    );
    let edit = rows[block.y as usize + 1]
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>();
    assert!(
        edit.contains("输入消息"),
        "the edit row stays visible below the transcript: {:?}",
        rows[block.y as usize + 1]
    );
}

#[test]
fn short_minimal_terminal_keeps_body_and_composer() {
    let screen = render_transcript_screen(60, 24, true, 4);
    assert!(
        screen.contains("BODY_ROW_03"),
        "60x24 Minimal transcript must still show child body: {screen}"
    );
    assert!(
        screen.contains("输入消息"),
        "60x24 Minimal transcript must not cover the composer: {screen}"
    );
}

#[test]
fn narrow_long_label_keeps_the_newest_transcript_row_on_screen() {
    let screen = render_transcript_screen(60, 24, false, 30);
    assert!(
        screen.contains("BODY_ROW_29"),
        "the newest row was clipped by a wrapped header: {screen}"
    );
    assert!(
        screen.contains('…'),
        "a long child label must be ellipsized, not wrapped: {screen}"
    );
    assert!(
        screen.contains("运行中"),
        "the running activity must stay visible in the header: {screen}"
    );
}

#[test]
fn transcript_header_and_hint_are_width_limited_on_narrow_panels() {
    let mut model = TimelineModel::new();
    model.apply(
        &event(
            u32::MAX,
            kind::CHAT_START,
            json!({ "sessionId": "parent", "generation": 4 }),
        )
        .with_control(true),
    );
    model.apply(
        &event(
            u32::MAX,
            kind::WORK_SURFACE_SNAPSHOT,
            snapshot(
                1,
                true,
                json!([]),
                json!([{
                    "kind": "child", "id": "child", "activity": "running",
                    "mode": "continuable", "hasChildren": false
                }]),
            ),
        )
        .with_control(true),
    );
    let events: Vec<serde_json::Value> = (0..30)
        .map(|index| {
            json!({
                "seq": index,
                "kind": "user_message",
                "payload": { "content": format!("BODY_ROW_{index:02}"), "id": format!("m{index:02}") }
            })
        })
        .collect();
    model.apply(
        &event(
            u32::MAX,
            kind::SUBAGENT_TRANSCRIPT,
            json!({
                "parentSessionId": "parent", "childSessionId": "child", "generation": 4,
                "revision": 2, "mode": "continuable",
                "label": "M".repeat(70),
                "activity": "running", "events": events
            }),
        )
        .with_control(true),
    );
    let lines = model.transcript_lines(60, 16);
    assert!(
        lines[0].width() <= 60,
        "header must not wrap: {:?}",
        lines[0]
    );
    assert!(
        lines[0].to_string().contains('…'),
        "a long label must be ellipsized: {:?}",
        lines[0]
    );
    assert!(
        lines[0].to_string().contains("运行中") && lines[0].to_string().contains("只读"),
        "the activity/mode suffix survives label truncation: {:?}",
        lines[0]
    );
    assert!(lines[1].width() <= 60, "hint must not wrap: {:?}", lines[1]);
    assert!(
        lines
            .iter()
            .any(|line| line.to_string().contains("BODY_ROW_29")),
        "the newest body row stays inside the viewport"
    );
}
