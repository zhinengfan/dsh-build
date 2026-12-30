//!
//! （grok docs 03:48-51）：Composer 焦点下 PageUp/PageDown 平移
//!   viewport —— 焦点与草稿零改动（follow=false 进入阅读态，G/End 恢复走
//!   既有 Tab→Timeline 路径）；
//! fork 子会话首提示词以
//!   `session_reset.draftPrefill` 落成真实、可编辑、未发送的草稿 —— 无需
//!   Tab/→ 接受，不自动发送，非空草稿不被覆盖；
//! - （Grok render/scrollbar.rs）：右缘滚动条几何（thumb 公式与点击
//!   逆映射互为逆）、点击/拖动跳转、滚轮步长 = 每 tick 3 行。

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
use dsh_build_tui::SharedState;
use dsh_build_tui::dto::PresentationEvent;
use dsh_build_tui::fullscreen::{FullscreenFocus, ScreenMode, ScrollbarState};
use dsh_build_tui::tui::{TimelineModel, handle_key};
use ratatui::layout::Rect;
use serde_json::json;
use xai_ratatui_textarea::TextArea;

fn ev(seq: u32, kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn control(kind: &str, payload: serde_json::Value) -> PresentationEvent {
    ev(u32::MAX, kind, payload).with_control(true)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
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

/// Seed a history long enough for several pages of travel at 80x20.
fn seed_history(model: &mut TimelineModel) {
    for turn in 0..40u32 {
        model.apply(&ev(
            turn * 2 + 1,
            "user_message",
            json!({ "content": format!("question {turn} with some body text") }),
        ));
        model.apply(&ev(
            turn * 2 + 2,
            "assistant_message",
            json!({ "content": format!("answer {turn}\nline two\nline three") }),
        ));
    }
}


#[test]
fn composer_focus_page_up_pans_viewport_without_moving_focus_or_draft() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    textarea.set_text("未发送的草稿");
    seed_history(&mut model);
    assert_eq!(model.screen_mode(), ScreenMode::Fullscreen);
    assert_eq!(
        model.fullscreen().focus(),
        FullscreenFocus::Composer,
        "default focus is Composer"
    );

    let at_bottom = model.fullscreen_mut().viewport(80, 20).scrollbar.top;
    handle_key(&key(KeyCode::PageUp), &shared, &mut textarea, &mut model);
    let after = model.fullscreen_mut().viewport(80, 20);

    assert!(
        after.scrollbar.top < at_bottom,
        "PageUp pans the viewport up ({} < {})",
        after.scrollbar.top,
        at_bottom
    );
    assert_eq!(
        model.fullscreen().focus(),
        FullscreenFocus::Composer,
        "focus must not move to Timeline"
    );
    assert_eq!(textarea.text(), "未发送的草稿", "the draft is untouched");
    assert!(
        !model.fullscreen().follow(),
        "manual reading mode (follow=false) after the pan"
    );
    assert!(drain_types(&shared).is_empty(), "no action leaves the TUI");
}

#[test]
fn composer_focus_page_up_then_page_down_round_trips_to_bottom() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    seed_history(&mut model);

    let at_bottom = model.fullscreen_mut().viewport(80, 20).scrollbar.top;
    handle_key(&key(KeyCode::PageUp), &shared, &mut textarea, &mut model);
    let paged_up = model.fullscreen_mut().viewport(80, 20).scrollbar.top;
    handle_key(&key(KeyCode::PageDown), &shared, &mut textarea, &mut model);
    let paged_back = model.fullscreen_mut().viewport(80, 20).scrollbar.top;

    assert!(paged_up < at_bottom, "PageUp travels up");
    assert!(
        paged_back > paged_up,
        "PageDown travels back down ({paged_back} > {paged_up})"
    );
}


fn start_child_with_prefill(model: &mut TimelineModel, prefill: Option<&str>) {
    let mut payload = json!({ "sessionId": "session-child", "generation": 1 });
    if let Some(text) = prefill {
        payload["draftPrefill"] = json!(text);
    }
    model.apply(&control("session_reset", payload));
}

#[test]
fn a_fork_prefill_lands_in_the_composer_not_a_ghost() {
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();

    start_child_with_prefill(&mut model, Some("继续自 回合 3"));
    assert!(
        model.consume_pending_draft_prefill(&mut textarea),
        "the prefill lands in the composer"
    );
    assert_eq!(
        textarea.text(),
        "继续自 回合 3",
        "a real, editable draft — no Tab/→ accept step"
    );
    assert_eq!(
        model.fullscreen_focus(),
        FullscreenFocus::Composer,
        "the prefilled draft owns the composer"
    );
    assert!(
        drain_types(&shared).is_empty(),
        "landing the draft never starts a turn"
    );

    // 真实 textarea 文本：→ 只移动光标，Tab 不采纳也不发送。
    handle_key(&key(KeyCode::Right), &shared, &mut textarea, &mut model);
    assert_eq!(textarea.text(), "继续自 回合 3");
    handle_key(&key(KeyCode::Tab), &shared, &mut textarea, &mut model);
    assert_eq!(
        textarea.text(),
        "继续自 回合 3",
        "Tab never accepts/sends this draft"
    );
    assert!(
        drain_types(&shared).is_empty(),
        "no implicit send from Tab or →"
    );

    // 用户可直接编辑；只有显式 Enter 才发送一次。
    model.fullscreen_mut().set_focus(FullscreenFocus::Composer);
    textarea.set_cursor(textarea.text().len());
    handle_key(&key(KeyCode::Char('X')), &shared, &mut textarea, &mut model);
    assert_eq!(textarea.text(), "继续自 回合 3X", "draft is editable");
    handle_key(&key(KeyCode::Backspace), &shared, &mut textarea, &mut model);
    assert_eq!(textarea.text(), "继续自 回合 3");
    handle_key(&key(KeyCode::Enter), &shared, &mut textarea, &mut model);
    assert_eq!(
        drain_types(&shared),
        vec!["submit"],
        "only the explicit Enter sends, exactly once"
    );
    assert_eq!(textarea.text(), "", "sent draft clears");
}

#[test]
fn a_fork_prefill_never_overwrites_a_surviving_draft() {
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    textarea.set_text("用户自己的草稿");

    start_child_with_prefill(&mut model, Some("继续自 回合 9"));
    assert!(
        !model.consume_pending_draft_prefill(&mut textarea),
        "a non-empty draft wins (草稿随 fork 存活)"
    );
    assert_eq!(textarea.text(), "用户自己的草稿");
}

#[test]
fn a_reset_without_a_prefill_lands_nothing() {
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();
    start_child_with_prefill(&mut model, None);
    assert!(!model.consume_pending_draft_prefill(&mut textarea));
    assert_eq!(textarea.text(), "");
}


#[test]
fn scrollbar_thumb_geometry_and_click_inverse_agree() {
    let track = 20usize;
    // 比例扫描：thumb 公式与点击逆映射在网格上互逆（无亚像素精度的整数
    // 容差 = 半滑块 + 1 行）。top 合法域 = 0..=total-viewport。
    for total in [50usize, 200, 1000] {
        let max_top = total.saturating_sub(20);
        for top in (0..=max_top).step_by(3) {
            let state = ScrollbarState {
                top,
                viewport: 20,
                total,
            };
            let thumb_top = state.thumb_top(track);
            let thumb_height = state.thumb_height(track);
            assert!(thumb_height >= 1);
            assert!(thumb_top + thumb_height <= track, "thumb fits the track");
            // 点击滑块中心行 → 偏移回到 top（整数除法容差内）。
            let center = (thumb_top + thumb_height / 2).min(track - 2).max(1);
            let offset = state.click_offset(center, track);
            // 1-cell 精度（Grok 用 SUBCELL 亚像素；dsh 无）的固有量化：一格
            // 滑块行程 ≈ max_top/travel 行，容差 = 该值 + 半滑块 + 1。
            let rows_per_cell = max_top / track.saturating_sub(thumb_height).max(1) + 1;
            let tolerance = rows_per_cell + thumb_height / 2 + 1;
            assert!(
                (offset as isize - top as isize).abs() <= tolerance as isize,
                "total={total} top={top} click@{center} -> {offset} (tol {tolerance})"
            );
        }
    }
}

#[test]
fn scrollbar_click_edges_jump_to_top_and_bottom() {
    let state = ScrollbarState {
        top: 40,
        viewport: 20,
        total: 200,
    };
    let track = 20usize;
    assert_eq!(state.click_offset(0, track), 0, "first row = top");
    assert_eq!(
        state.click_offset(track - 1, track),
        180,
        "last row = bottom (total - viewport)"
    );
    // 中段点击单调：越高越靠前。
    let a = state.click_offset(5, track);
    let b = state.click_offset(10, track);
    assert!(a < b, "monotone mapping ({a} < {b})");
}

#[test]
fn scrollbar_mouse_down_and_drag_jump_the_viewport() {
    let mut model = TimelineModel::new();
    seed_history(&mut model);
    let (w, h) = (80u16, 20u16);
    let initial = model.fullscreen_mut().viewport(w, h);
    assert!(initial.scrollbar.top > 10, "fixture must have travel");
    model
        .fullscreen_mut()
        .set_timeline_rect(Some(Rect::new(0, 0, w, h)));

    let track_col = w - 1;
    // 点击轨道中段（grab zone 含相邻容差列）→ 跳转到比例位置。
    assert!(model.fullscreen_mut().handle_mouse(MouseEvent {
        kind: MouseEventKind::Down(crossterm::event::MouseButton::Left),
        column: track_col - 1, // 相邻容差列（Grok scrollbar_grab_zone）
        row: 3,
        modifiers: KeyModifiers::empty(),
    }));
    let after_click = model.fullscreen_mut().viewport(w, h);
    assert_ne!(
        after_click.scrollbar.top, initial.scrollbar.top,
        "a track click jumps to the mapped offset"
    );
    assert!(!model.fullscreen().follow(), "jump leaves follow mode");

    // 拖动（Down 已武装）→ Drag 事件继续映射到新偏移。
    assert!(model.fullscreen_mut().handle_mouse(MouseEvent {
        kind: MouseEventKind::Drag(crossterm::event::MouseButton::Left),
        column: track_col,
        row: 12,
        modifiers: KeyModifiers::empty(),
    }));
    let after_drag = model.fullscreen_mut().viewport(w, h);
    assert_ne!(
        after_drag.scrollbar.top, after_click.scrollbar.top,
        "drag re-maps the offset"
    );

    // 松开解除武装：之后的 Drag 不再移动视口。
    model.fullscreen_mut().handle_mouse(MouseEvent {
        kind: MouseEventKind::Up(crossterm::event::MouseButton::Left),
        column: track_col,
        row: 12,
        modifiers: KeyModifiers::empty(),
    });
    let before_loose_drag = model.fullscreen_mut().viewport(w, h);
    assert!(
        !model.fullscreen_mut().handle_mouse(MouseEvent {
            kind: MouseEventKind::Drag(crossterm::event::MouseButton::Left),
            column: track_col,
            row: 16,
            modifiers: KeyModifiers::empty(),
        }),
        "an unarmed drag is not consumed by the scrollbar"
    );
    let after_loose_drag = model.fullscreen_mut().viewport(w, h);
    assert_eq!(
        before_loose_drag.scrollbar.top, after_loose_drag.scrollbar.top,
        "drag without an armed thumb must not move the viewport"
    );
}

#[test]
fn wheel_step_is_three_lines_per_tick() {
    let mut model = TimelineModel::new();
    seed_history(&mut model);
    let (w, h) = (80u16, 20u16);
    let initial = model.fullscreen_mut().viewport(w, h);
    assert!(
        initial.scrollbar.top >= 3,
        "fixture must have upward travel"
    );
    model
        .fullscreen_mut()
        .set_timeline_rect(Some(Rect::new(0, 0, w, h)));

    assert!(model.fullscreen_mut().handle_mouse(MouseEvent {
        kind: MouseEventKind::ScrollUp,
        column: 2,
        row: 2,
        modifiers: KeyModifiers::empty(),
    }));
    let after = model.fullscreen_mut().viewport(w, h);
    assert_eq!(
        after.scrollbar.top,
        initial.scrollbar.top - 3,
        "one wheel tick = exactly 3 lines (Grok DEFAULT_WHEEL_LINES_PER_TICK)"
    );
}


#[test]
fn fork_apply_constructor_defaults_to_unstamped_identity_and_revision() {
    // fork picker 浮层已删；`pply` 动作由 Timeline
    // contextual `f` 承接。裸 constructor 只初始化 action shape；surface
    // identity 与 projection revision 必须由构造点 stamp 再写入。
    let whole = dsh_build_tui::dto::TuiAction::fork_apply(None);
    assert_eq!(whole.r#type, "fork-apply");
    assert_eq!(whole.boundary, None);
    assert_eq!(whole.text, None);
    assert_eq!(whole.session_id, None);
    assert_eq!(whole.generation, None);
    assert_eq!(whole.projection_revision, None);
    assert_eq!(whole.scope, None);
    assert_eq!(whole.origin, None);

    let turn = dsh_build_tui::dto::TuiAction::fork_apply(Some(5));
    assert_eq!(turn.r#type, "fork-apply");
    assert_eq!(turn.boundary, Some(5));
}

fn bind(model: &mut TimelineModel, session: &str, generation: usize) {
    model.apply(&control(
        "session_reset",
        json!({"sessionId":session,"generation":generation}),
    ));
}

fn document(label: &str) -> PresentationEvent {
    let code = (0..80)
        .map(|n| format!("{label}-{n:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    ev(
        52,
        "assistant_message",
        json!({ "content": format!("```txt\n{code}\n```") }),
    )
}

fn read_middle(model: &mut TimelineModel) -> String {
    model.fullscreen_mut().viewport(78, 12);
    model.fullscreen_mut().scroll_lines(-34);
    let view = model.fullscreen_mut().viewport(78, 12);
    let first = view.rows[0].to_string().trim().to_owned();
    assert!(
        first.contains("record-"),
        "expected an interior row, got {first:?}"
    );
    assert!(!model.fullscreen().follow());
    first
}

#[test]
fn reading_tracks_the_record_and_relative_row_across_growth_prepend_resize_and_switchback() {
    for warm in [false, true] {
        let mut model = TimelineModel::new();
        bind(&mut model, "A", 1);
        model.apply(&document("record"));
        let first = read_middle(&mut model);
        let original_node = model.fullscreen().anchor().unwrap().node_id;
        model.apply(&ev(
            53,
            "step",
            json!({"boundary":"start","turn":1,"step":2}),
        ));
        if !warm {
            model.apply(
                &ev(53, "assistant_chunk", json!({"text":"appending"})).with_transient(true),
            );
        }
        let resized = model.fullscreen_mut().viewport(34, 10);
        assert_eq!(resized.rows[0].to_string().trim(), first);
        model.apply(&ev(54, "assistant_message", json!({"content":"tail"})));
        model.fullscreen_mut().viewport(34, 10);
        assert_eq!(model.is_stashable(), warm);
        let history = warm.then(|| model.take_pure_history());
        bind(&mut model, "B", 2);
        model.apply(&document("another-session"));
        model.fullscreen_mut().viewport(34, 10);
        assert!(model.fullscreen().follow());
        assert_eq!(model.fullscreen().anchor(), None);
        let speculative = ev(60, "assistant_message", json!({"content":"temporary tail"}))
            .with_session_address("A");
        model.apply(&control("session_preview", json!({
            "sessionId":"A","generation":3,"fromSeq":60,"throughSeq":60,"events":[speculative]
        })).with_session_address("A"));
        assert!(
            model
                .fullscreen_mut()
                .viewport(52, 10)
                .rows
                .iter()
                .any(|line| line.to_string().contains("temporary tail"))
        );
        bind(&mut model, "A", 3);
        let newer = ev(60, "assistant_message", json!({"content":"newest"}));
        if let Some(prefix) = history {
            model.restore_pure_history(prefix);
            model.apply_history_delta(
                &[
                    ev(59, "step", json!({"boundary":"start","turn":1,"step":3})),
                    newer,
                ],
                54,
            );
        } else {
            model.begin_history_batch_fold();
            for n in 1..52 {
                model.apply(&ev(
                    n,
                    "user_message",
                    json!({"content":format!("older {n}")}),
                ));
            }
            model.apply(&document("record"));
            model.apply(&ev(
                53,
                "step",
                json!({"boundary":"start","turn":1,"step":2}),
            ));
            model.apply(&ev(54, "assistant_message", json!({"content":"tail"})));
            model.apply(&ev(
                59,
                "step",
                json!({"boundary":"start","turn":1,"step":3}),
            ));
            model.apply(&newer);
            model.end_history_batch_fold();
        }
        let restored = model.fullscreen_mut().viewport(51, 11);
        assert_eq!(restored.rows[0].to_string().trim(), first, "warm={warm}");
        assert!(!model.fullscreen().follow());
        if !warm {
            assert_ne!(model.fullscreen().anchor().unwrap().node_id, original_node);
        }
        model.apply(&ev(
            61,
            "step",
            json!({"boundary":"start","turn":1,"step":4}),
        ));
        model.apply(
            &ev(61, "assistant_chunk", json!({"text":"still growing"})).with_transient(true),
        );
        let tall = model.fullscreen_mut().viewport(62, 14);
        if !warm {
            assert!(tall.rows[0].to_string().contains("older 51"));
        }
        assert_eq!(tall.rows[usize::from(!warm)].to_string().trim(), first);
        assert_eq!(
            model.fullscreen_mut().viewport(34, 10).rows[0]
                .to_string()
                .trim(),
            first
        );
        model.fullscreen_mut().set_focus(FullscreenFocus::Timeline);
        handle_key(
            &key(KeyCode::Char('G')),
            &SharedState::new(),
            &mut TextArea::new(),
            &mut model,
        );
        model.apply(
            &ev(
                62,
                "assistant_chunk",
                json!({"text":"still growing follow me"}),
            )
            .with_transient(true),
        );
        let bottom = model.fullscreen_mut().viewport(62, 14);
        assert!(model.fullscreen().follow());
        assert!(
            bottom
                .rows
                .iter()
                .any(|line| line.to_string().contains("follow me"))
        );
    }
}

#[test]
fn same_session_replay_keeps_a_matching_position_but_rewrites_and_follow_discard_it() {
    let mut model = TimelineModel::new();
    bind(&mut model, "A", 1);
    model.apply(&document("record"));
    let first = read_middle(&mut model);
    bind(&mut model, "A", 1);
    model.apply(&ev(
        1,
        "user_message",
        json!({"content":"newly loaded history"}),
    ));
    model.apply(&document("record"));
    let frame = model.fullscreen_mut().viewport(78, 12);
    assert!(
        frame
            .rows
            .iter()
            .take(2)
            .any(|row| row.to_string().contains(&first))
    );
    assert!(!model.fullscreen().follow());
    bind(&mut model, "A", 2);
    model.apply(&document("rewritten"));
    model.fullscreen_mut().viewport(78, 12);
    assert!(model.fullscreen().follow());
    bind(&mut model, "B", 3);
    bind(&mut model, "A", 4);
    model.apply(&document("record"));
    model.fullscreen_mut().viewport(78, 12);
    assert!(model.fullscreen().follow());
}
