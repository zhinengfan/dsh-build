//! Status visual language acceptance: the same host truth drives one shared
//! dot for live activity and one static face for every settled result. These
//! tests pin the parts a screenshot cannot: transition, width, click/keyboard
//! fold, and the no-emoji product-chrome rule.

#[path = "support/reading.rs"]
mod reading;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
use dsh_build_tui::dto::PresentationEvent;
use dsh_build_tui::fullscreen::{FullscreenFocus, FullscreenNodeKind};
use dsh_build_tui::tui::TimelineModel;
use ratatui::layout::Rect;
use reading::Gesture;
use serde_json::json;

fn ev(seq: u32, kind: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind, payload)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn start_tool(model: &mut TimelineModel) {
    model.apply(&ev(
        1,
        "tool_call",
        json!({
            "name": "bash",
            "callId": "c1",
            "view": { "card": "terminal", "title": "long output" }
        }),
    ));
}

fn running_text(model: &mut TimelineModel) -> String {
    model
        .fullscreen_mut()
        .viewport(80, 24)
        .rows
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n")
}

fn tool_node(model: &TimelineModel) -> &dsh_build_tui::fullscreen::FullscreenNode {
    model
        .fullscreen()
        .nodes()
        .iter()
        .find(|node| node.kind == FullscreenNodeKind::Tool)
        .expect("tool node")
}

fn expand_group(model: &mut TimelineModel) {
    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().toggle_selected_fold();
}

#[test]
fn running_tool_uses_the_shared_dot_then_settles_to_a_static_result() {
    dsh_build_tui::set_status_frame_for_tests(0);
    let mut model = TimelineModel::new();
    start_tool(&mut model);
    let collapsed = running_text(&mut model);
    assert!(
        collapsed.contains("执行 × 1") && collapsed.contains('⋅') && !collapsed.contains("运行中"),
        "collapsed group header shows the shared dot and counts: {collapsed}"
    );
    dsh_build_tui::set_status_frame_for_tests(1);
    assert_eq!(running_text(&mut model), collapsed.replace('⋅', ":"));
    dsh_build_tui::set_status_frame_for_tests(0);
    expand_group(&mut model);
    let live = running_text(&mut model);
    assert!(live.contains('⋅'), "live dot: {live}");
    assert!(live.contains("运行中"), "live status text: {live}");
    assert!(
        !live.contains('▶'),
        "no play triangle beside a live dot: {live}"
    );

    // Ordinary success is quiet. The collapsed result retains its disclosure marker.
    model.apply(&ev(
        2,
        "tool_result",
        json!({
            "callId": "c1",
            "view": {
                "card": "terminal",
                "title": "long output",
                "output": "line-0"
            }
        }),
    ));
    let done = running_text(&mut model);
    assert!(!done.contains('⋅'), "no animation after settlement: {done}");
    assert!(done.contains("long output"), "card title: {done}");
    assert!(
        !done.contains("✓ 完成") && !done.contains("运行中"),
        "{done}"
    );
    dsh_build_tui::set_status_frame_for_tests(1);
    assert_eq!(running_text(&mut model), done, "a settled result is still");

    // Failure is a different static face, never an animated one.
    model.apply(&ev(
        3,
        "tool_call",
        json!({
            "name": "bash",
            "callId": "c2",
            "view": { "card": "terminal", "title": "failing" }
        }),
    ));
    model.apply(&ev(
        4,
        "tool_result",
        json!({
            "callId": "c2",
            "isError": true,
            "view": {
                "card": "terminal",
                "title": "failing",
                "output": "boom",
                "exitCode": 1
            }
        }),
    ));
    let failed = running_text(&mut model);
    assert!(
        failed.contains("失败") && failed.contains("exit 1") && failed.contains("failing"),
        "failed face must keep prompt, title and exit detail: {failed}"
    );
    assert!(!failed.contains('⋅'), "failure is not running: {failed}");
}

#[test]
fn the_dot_cell_still_owns_click_and_keyboard_fold() {
    dsh_build_tui::set_status_frame_for_tests(0);
    let mut model = TimelineModel::new();
    start_tool(&mut model);
    expand_group(&mut model);
    model.fullscreen_mut().set_focus(FullscreenFocus::Timeline);
    model
        .fullscreen_mut()
        .set_timeline_rect(Some(Rect::new(0, 0, 80, 24)));
    let viewport = model.fullscreen_mut().viewport(80, 24);
    let row = viewport
        .rows
        .iter()
        .position(|line| line.to_string().contains("long output"))
        .expect("running tool title row");
    assert!(viewport.rows[row].to_string().contains('⋅'), "dot row");
    let id = viewport.row_node_ids[row].expect("row owns the tool node");
    assert!(
        !tool_node(&model).collapsed,
        "group expansion reveals the card"
    );

    // A single click on the leading status cell still selects and toggles.
    assert!(Gesture::default().click(
        model.fullscreen_mut(),
        MouseEvent {
            kind: MouseEventKind::Down(crossterm::event::MouseButton::Left),
            column: 0,
            row: row as u16,
            modifiers: KeyModifiers::empty(),
        }
    ));
    assert!(
        tool_node(&model).collapsed,
        "click on the leading status cell collapsed the card"
    );
    assert_eq!(model.fullscreen().selected_id(), Some(id));

    // The existing keyboard path is intact: Right expands, Left collapses.
    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Right)));
    assert!(!tool_node(&model).collapsed, "Right expanded");
    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Left)));
    assert!(tool_node(&model).collapsed, "Left collapsed");
    assert!(model.fullscreen_mut().handle_key(&key(KeyCode::Right)));
    assert!(!tool_node(&model).collapsed, "Right expanded again");
}

#[test]
fn settled_dot_never_shifts_the_title_columns() {
    dsh_build_tui::set_status_frame_for_tests(0);
    let mut model = TimelineModel::new();
    start_tool(&mut model);
    expand_group(&mut model);
    let live = running_text(&mut model);
    model.apply(&ev(
        2,
        "tool_result",
        json!({
            "callId": "c1",
            "view": { "card": "terminal", "title": "long output", "output": "ok" }
        }),
    ));
    let settled = running_text(&mut model);
    let action_at = |text: &str| {
        text.lines()
            .find(|line| line.contains("long output"))
            .and_then(|line| line.find("执行"))
            .expect("action title")
    };
    assert_eq!(
        action_at(&live),
        action_at(&settled),
        "live dot and settled disclosure both occupy the same two columns"
    );
}

#[test]
fn ascii_fallback_keeps_the_same_one_column_footprint() {
    // The unit test pins both character sets; this test pins the public
    // animation seam: whatever frame is current, a running dot is exactly one
    // column wide and the title does not move between frames.
    let mut widths = std::collections::BTreeSet::new();
    for frame in 0..4 {
        dsh_build_tui::set_status_frame_for_tests(frame);
        let mut model = TimelineModel::new();
        start_tool(&mut model);
        expand_group(&mut model);
        let text = running_text(&mut model);
        let line = text
            .lines()
            .find(|line| line.contains("long output"))
            .expect("tool title");
        let action_at = line.find("执行").expect("action");
        let lead = line[..action_at].trim_start();
        widths.insert(unicode_width::UnicodeWidthStr::width(lead));
    }
    assert_eq!(
        widths.len(),
        1,
        "every phase keeps the same lead columns: {widths:?}"
    );
    assert_eq!(widths.into_iter().next(), Some(2));
}
