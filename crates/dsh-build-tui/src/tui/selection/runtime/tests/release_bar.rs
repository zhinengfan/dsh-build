use super::*;

#[test]
fn quote_follows_mouse_up_in_both_directions() {
    for reverse in [false, true] {
        let mut h = Harness::new();
        h.draw();
        let start = h.find("IMAGE_OK");
        let end = Position::new(start.x + 7, start.y);
        let up = if reverse { start } else { end };
        let focus = h.root.presentation.selected_id();
        let copy = h.drag_between(start, end, reverse, "IMAGE_OK");
        assert_eq!(h.find("复制中"), Position::new(up.x, up.y + 1));
        h.draw();
        let quote = h.find("引用 Alt+R");
        assert_eq!(quote.y, up.y + 1);
        h.mouse(MouseEventKind::Down(MouseButton::Left), quote);
        h.mouse(MouseEventKind::Up(MouseButton::Left), quote);
        assert_eq!(h.action("message-quote").text, copy.text);
        assert_eq!(h.root.presentation.selected_id(), focus);
    }
}

#[test]
fn receipt_changes_mouse_targets_only_after_publish() {
    for redraw in [false, true] {
        let mut h = Harness::new();
        let copy = h.drag("IMAGE");
        let old = h.find("引用 Alt+R");
        h.mouse(MouseEventKind::Down(MouseButton::Left), old);
        let (runtime, mut ws) = h.parts();
        runtime.receipt(
            &mut ws,
            SelectionReceipt::Copy {
                request_id: copy.request_id.as_deref().unwrap(),
                view: copy.view.as_deref().unwrap(),
                status: CopyStatus::Failed("busy"),
            },
        );
        if redraw {
            h.draw();
        }
        h.mouse(MouseEventKind::Up(MouseButton::Left), old);
        if !redraw {
            assert_eq!(h.action("message-quote").text, copy.text);
            continue;
        }
        assert!(h.drain().is_empty());
        let retry = h.find("重试");
        let quote = h.find("引用 Alt+R");
        assert!(quote.x > old.x);
        let focus = h.root.presentation.selected_id();
        h.mouse(MouseEventKind::Down(MouseButton::Left), retry);
        h.mouse(MouseEventKind::Drag(MouseButton::Left), quote);
        h.mouse(MouseEventKind::Up(MouseButton::Left), retry);
        let label = h.find("复制失败");
        h.mouse(MouseEventKind::Down(MouseButton::Left), label);
        h.mouse(MouseEventKind::Up(MouseButton::Left), label);
        assert_eq!(h.root.presentation.selected_id(), focus);
        assert!(h.drain().is_empty());
        h.mouse(MouseEventKind::Down(MouseButton::Left), retry);
        h.mouse(MouseEventKind::Up(MouseButton::Left), retry);
        assert_eq!(h.action("selection-copy").text, copy.text);
    }
}

#[test]
fn double_click_places_bar_at_the_clicked_letter() {
    let mut h = Harness::new();
    h.draw();
    let p = h.find("AGE_OK");
    for _ in 0..2 {
        h.mouse(MouseEventKind::Down(MouseButton::Left), p);
        assert!(h.drain().is_empty());
        h.mouse(MouseEventKind::Up(MouseButton::Left), p);
        h.draw();
    }
    assert_eq!(h.action("selection-copy").text.as_deref(), Some("IMAGE_OK"));
    assert_eq!(h.find("复制中"), Position::new(p.x, p.y + 1));
}

#[test]
fn old_button_cannot_quote_a_new_selection_before_redraw() {
    let mut h = Harness::new();
    h.drag("IMAGE");
    let old = h.find("引用 Alt+R");
    let start = h.find("prefix");
    let end = Position::new(start.x + 5, start.y);
    h.mouse(MouseEventKind::Down(MouseButton::Left), start);
    assert!(h.drain().is_empty());
    h.mouse(MouseEventKind::Up(MouseButton::Left), end);
    assert_eq!(h.action("selection-copy").text.as_deref(), Some("prefix"));
    h.mouse(MouseEventKind::Down(MouseButton::Left), old);
    h.mouse(MouseEventKind::Up(MouseButton::Left), old);
    assert!(h.drain().is_empty());
    h.draw();
    assert_eq!(h.find("复制中"), Position::new(end.x, end.y + 1));
    let quote = h.find("引用 Alt+R");
    h.mouse(MouseEventKind::Down(MouseButton::Left), quote);
    h.mouse(MouseEventKind::Up(MouseButton::Left), quote);
    assert_eq!(h.action("message-quote").text.as_deref(), Some("prefix"));
}
