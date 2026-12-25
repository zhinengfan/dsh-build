use super::*;

fn fragment(order: usize, line: usize, byte: usize, text: &str, before: Break) -> Fragment {
    Fragment {
        start: TextPoint {
            part: PartKey {
                order,
                block: order as u64,
                line,
            },
            byte,
        },
        text: text.into(),
        before,
        version: 1,
        source: Some(Origin {
            seq: order as u32,
            bytes: byte..byte + text.len(),
        }),
    }
}

#[test]
fn projected_cells_and_extracted_text_cover_the_same_clusters() {
    let mut layout = Layout::default();
    layout.push(0, 2, 8, fragment(0, 0, 0, "a中e\u{301}", Break::Block));
    layout.push(1, 2, 8, fragment(0, 0, 8, "🙂!", Break::Space(" ".into())));
    assert_eq!(layout.hit((3, 0).into()), layout.hit((4, 0).into()));
    let span = layout.hit((4, 0).into()).unwrap().start..layout.hit((2, 1).into()).unwrap().end;
    let mut doc = Reading::default();
    doc.observe(&layout).unwrap();
    let excerpt = doc.extract(&span).unwrap();
    assert_eq!(&*excerpt.text, "中e\u{301} 🙂");
    assert_eq!(excerpt.source.unwrap().bytes, 1..12);
    let area = Rect::new(4, 5, 8, 2);
    let mut buffer = Buffer::empty(area);
    layout.highlight(&mut buffer, area, &span);
    for y in 0..2 {
        for x in 0..8 {
            assert_eq!(
                buffer[(4 + x, 5 + y)].modifier.contains(Modifier::REVERSED),
                if y == 0 {
                    (3..6).contains(&x)
                } else {
                    (2..4).contains(&x)
                }
            );
        }
    }
}

#[test]
fn selection_keeps_the_underline_on_already_reversed_links() {
    let mut layout = Layout::default();
    layout.push(0, 0, 1, fragment(0, 0, 0, "x", Break::Block));
    let area = Rect::new(0, 0, 1, 1);
    let mut buffer = Buffer::empty(area);
    buffer[(0, 0)].modifier = Modifier::UNDERLINED | Modifier::REVERSED;
    layout.highlight(&mut buffer, area, &layout.hit((0, 0).into()).unwrap());
    assert_eq!(buffer[(0, 0)].modifier, Modifier::UNDERLINED);
}

#[test]
fn overlapping_frames_preserve_blank_lines_and_omit_hidden_bytes() {
    let mut first = Layout::default();
    first.push(0, 0, 8, fragment(0, 0, 0, "same", Break::Block));
    first.push(1, 0, 8, fragment(0, 1, 0, "", Break::Hard));
    first.push(2, 0, 8, fragment(0, 2, 0, "same", Break::Hard));
    let mut next = Layout::default();
    next.push(0, 0, 8, fragment(0, 2, 0, "same", Break::Hard));
    next.push(1, 0, 8, fragment(0, 2, 20, "tail", Break::Soft));
    next.push(2, 0, 8, fragment(1, 0, 0, "  end", Break::Block));
    let mut doc = Reading::default();
    doc.observe(&first).unwrap();
    doc.observe(&next).unwrap();
    let span = first.hit((0, 0).into()).unwrap().start..next.hit((4, 2).into()).unwrap().end;
    let excerpt = doc.extract(&span).unwrap();
    assert_eq!(&*excerpt.text, "same\n\nsame\ntail\n  end");
    assert!(excerpt.source.is_none());
    let mut replaced = Layout::default();
    replaced.push(0, 0, 8, fragment(0, 2, 0, "new", Break::Hard));
    assert_eq!(doc.observe(&replaced), Err(Invalidated));
}

use std::time::{Duration, Instant};

fn view() -> ViewKey {
    ViewKey {
        path: vec![PaneId {
            session: "main".into(),
            generation: 1,
        }],
        surface: Surface::Timeline,
        opening: 1,
    }
}

fn rows() -> Layout {
    let mut layout = Layout::default();
    layout.push(0, 2, 18, fragment(0, 0, 0, "hello 世界", Break::Block));
    layout.push(1, 2, 18, fragment(1, 0, 0, "e\u{301}cho", Break::Block));
    layout.push(2, 2, 18, fragment(2, 0, 0, "tail", Break::Block));
    layout
}

fn frame<'a>(view: &'a ViewKey, layout: &'a Layout) -> ReadFrame<'a> {
    ReadFrame {
        view,
        layout,
        area: Rect::new(4, 5, 18, 3),
        status_row: Some(Rect::new(4, 8, 18, 1)),
        can_retry_key: true,
        can_quote: true,
        valid: &|_| true,
    }
}

#[test]
fn click_waits_for_matching_up_and_a_drag_breaks_the_double_click_chain() {
    let mut c = SelectionController::default();
    let (v, l) = (view(), rows());
    let frame = frame(&v, &l);
    let now = Instant::now();
    let p = Position::new(6, 5);
    let mut send = |input| c.reduce(input, &frame, now);
    for action in [Click::Prompt(0), Click::Tool(1), Click::Text(2)] {
        let click = Some(action);
        assert!(send(Input::Down(p, click)).is_empty());
        assert_eq!(send(Input::Up(p, click)), vec![Effect::Click(p, action)]);
        send(Input::Down(p, click));
        assert_eq!(send(Input::Move((8, 5).into())), vec![Effect::Pin]);
        assert!(send(Input::Up(p, click)).is_empty());
        send(Input::Down(p, click));
        assert_eq!(send(Input::Up(p, click)), vec![Effect::Click(p, action)]);
        send(Input::Down(p, click));
        let effects = send(Input::Up(p, click));
        if matches!(action, Click::Text(_)) {
            assert!(matches!(&effects[..],[Effect::Copy(_,e)] if &*e.text=="hello"));
        } else {
            assert_eq!(effects, vec![Effect::Double(action)]);
        }
    }
    let ctrl = Click::Control {
        block: 4,
        action: Control::Patch(7),
    };
    for _ in 0..2 {
        send(Input::Down(p, Some(ctrl)));
        assert_eq!(send(Input::Up(p, Some(ctrl))), vec![Effect::Click(p, ctrl)]);
    }
    send(Input::Down(p, Some(ctrl)));
    assert!(send(Input::Up(p, None)).is_empty());
    send(Input::Down((4, 5).into(), Some(ctrl)));
    assert_eq!(send(Input::Up((5, 5).into(), None)), vec![Effect::Pin]);
    send(Input::Down((4, 5).into(), Some(ctrl)));
    assert!(
        matches!(&send(Input::Up((7,5).into(),None))[..],[Effect::Pin,Effect::Copy(_,e)] if &*e.text=="he")
    );
}

#[test]
fn edge_tick_rehits_stationary_pointer_and_consumes_cancelled_release() {
    let (v, l) = (view(), rows());
    let mut frame = frame(&v, &l);
    let mut c = SelectionController::default();
    let now = Instant::now();
    c.reduce(Input::Down((7, 6).into(), None), &frame, now);
    c.reduce(Input::Move((99, 99).into()), &frame, now);
    assert!(c.reduce(Input::Tick, &frame, now).is_empty());
    let due = now + Duration::from_millis(80);
    assert_eq!(c.deadline(), Some(due));
    assert_eq!(c.reduce(Input::Tick, &frame, due), vec![Effect::Pan(1)]);
    let mut next = Layout::default();
    next.push(0, 2, 18, fragment(1, 0, 0, "e\u{301}cho", Break::Block));
    next.push(1, 2, 18, fragment(2, 0, 0, "tail", Break::Block));
    next.push(2, 2, 18, fragment(3, 0, 0, "next", Break::Block));
    frame.layout = &next;
    c.reduce(Input::Redraw, &frame, due);
    assert_eq!(c.span().unwrap().end.part.block, 3);
    c.reduce(Input::Boundary, &frame, due);
    assert!(c.deadline().is_none());
    c.reduce(Input::Move((6, 6).into()), &frame, due);
    assert!(c.deadline().is_none());
    c.reduce(Input::Move((4, 4).into()), &frame, due);
    assert_eq!(c.span().unwrap().start.byte, 0);
    frame.area.width -= 1;
    c.reduce(Input::Redraw, &frame, due);
    assert!(c.captured());
    assert!(
        c.reduce(Input::Up((9, 5).into(), None), &frame, due)
            .is_empty()
    );
    assert!(!c.captured());
    assert!(c.span().is_none());
}

#[test]
fn retries_and_quote_use_frozen_text_and_only_matching_receipts_settle() {
    let (v, l) = (view(), rows());
    let mut frame = frame(&v, &l);
    let mut c = SelectionController::default();
    let now = Instant::now();
    c.reduce(Input::Down((8, 6).into(), None), &frame, now);
    let copied = c.reduce(Input::Up((7, 5).into(), None), &frame, now);
    let [Effect::Pin, Effect::Copy(first, e)] = copied.as_slice() else {
        panic!("{copied:?}")
    };
    assert_eq!(&*e.text, "ello 世界\ne\u{301}ch");
    c.reduce(
        Input::CopyResult(first.clone(), Status::Failed),
        &frame,
        now,
    );
    frame.can_retry_key = false;
    assert_eq!(
        c.reduce(Input::Action(Action::Retry), &frame, now),
        vec![Effect::Pass]
    );
    frame.can_retry_key = true;
    let retry = c.reduce(Input::Action(Action::Retry), &frame, now);
    let [Effect::Copy(second, text)] = retry.as_slice() else {
        panic!()
    };
    assert_ne!(first, second);
    assert!(Arc::ptr_eq(&e.text, &text.text));
    c.reduce(
        Input::CopyResult(first.clone(), Status::Failed),
        &frame,
        now,
    );
    assert_eq!(
        c.reduce(Input::Action(Action::Retry), &frame, now),
        vec![Effect::Consumed]
    );
    let quote = c.reduce(Input::Action(Action::Quote), &frame, now);
    let [Effect::Quote(q, text)] = quote.as_slice() else {
        panic!()
    };
    assert!(Arc::ptr_eq(&e.text, &text.text));
    c.reduce(Input::QuoteResult(second.clone(), true), &frame, now);
    assert!(c.span().is_some());
    c.reduce(Input::QuoteResult(q.clone(), true), &frame, now);
    assert!(c.span().is_none());
}

#[test]
fn replacement_invalidates_before_copy() {
    let (v, l) = (view(), rows());
    let mut frame = frame(&v, &l);
    let mut c = SelectionController::default();
    let now = Instant::now();
    c.reduce(Input::Down((7, 5).into(), None), &frame, now);
    frame.valid = &|f| f.start.part.block != 0;
    assert_eq!(
        c.reduce(Input::Up((6, 7).into(), None), &frame, now),
        vec![Effect::Pin, Effect::Invalidated]
    );
    assert!(c.span().is_none());
}

#[test]
fn bar_draw_and_button_capture_share_one_layout_even_when_narrow() {
    for width in [3, 8, 18, 48] {
        let v = view();
        let mut l = Layout::default();
        let line = "x".repeat(width.into());
        for row in 0..3 {
            l.push(
                row,
                0,
                width,
                fragment(row.into(), 0, 0, &line, Break::Block),
            );
        }
        let mut frame = frame(&v, &l);
        frame.area.width = width;
        frame.status_row = Some(Rect::new(4, 8, width, 1));
        let mut c = SelectionController::default();
        let now = Instant::now();
        c.reduce(Input::Down((6, 5).into(), None), &frame, now);
        let copy = c.reduce(Input::Up((6, 7).into(), None), &frame, now);
        let [_, Effect::Copy(request, _)] = copy.as_slice() else {
            panic!()
        };
        c.reduce(
            Input::CopyResult(request.clone(), Status::Failed),
            &frame,
            now,
        );
        let mut buffer = Buffer::empty(Rect::new(0, 0, 60, 12));
        let bar = c.paint(&frame, &mut buffer).unwrap();
        assert_eq!(bar.area.y, 8);
        assert_eq!(bar.label.width(), usize::from(bar.area.width));
        assert!(bar.area.right() <= frame.area.right());
        if width == 48 {
            assert_eq!(bar.label, "复制失败 · y 重试 │ 引用 Alt+R");
        }

        let button = |action| {
            (bar.area.x..bar.area.right())
                .map(|x| Position::new(x, 8))
                .find(|p| bar.hit(*p) == Some(action))
                .unwrap()
        };
        let retry = button(Action::Retry);
        let quote = button(Action::Quote);
        assert!(buffer[retry].modifier.contains(Modifier::REVERSED));
        assert!(
            c.reduce_frame(Input::Down(retry, None), &frame, now, Some(&bar))
                .is_empty()
        );
        assert!(c.captured());
        c.reduce_frame(Input::Move(quote), &frame, now, Some(&bar));
        assert!(
            c.reduce_frame(Input::Up(retry, None), &frame, now, Some(&bar))
                .is_empty()
        );
        assert!(!c.captured());
        c.reduce_frame(Input::Down(quote, None), &frame, now, Some(&bar));
        assert!(matches!(
            &c.reduce_frame(Input::Up(quote, None), &frame, now, Some(&bar))[..],
            [Effect::Quote(..)]
        ));
        c.reduce_frame(Input::Down(retry, None), &frame, now, Some(&bar));
        assert!(matches!(
            &c.reduce_frame(Input::Up(retry, None), &frame, now, Some(&bar))[..],
            [Effect::Copy(..)]
        ));
    }
}

#[test]
fn bar_flips_at_the_top_and_shell_has_only_mouse_retry() {
    let (mut v, l) = (view(), rows());
    v.surface = Surface::Shell;
    let mut frame = frame(&v, &l);
    frame.area.width = 40;
    let mut c = SelectionController::default();
    let now = Instant::now();
    for row in [5, 7] {
        c.reduce(Input::Down((6, row).into(), None), &frame, now);
        c.reduce(Input::Move((8, row).into()), &frame, now);
        assert!(c.bar(&frame).is_none());
        let copy = c.reduce(Input::Up((8, row).into(), None), &frame, now);
        let [Effect::Copy(req, _)] = copy.as_slice() else {
            panic!()
        };
        let bar = c.bar(&frame).unwrap();
        assert_eq!(bar.area.y, 6);
        assert_eq!(bar.label, "复制中");
        c.reduce(Input::CopyResult(req.clone(), Status::Failed), &frame, now);
        let bar = c.bar(&frame).unwrap();
        assert_eq!(bar.label, "复制失败 · 重试");
        for key in [Action::Quote, Action::Retry] {
            assert_eq!(
                c.reduce(Input::Action(key), &frame, now),
                vec![Effect::Pass]
            );
        }
        let p = Position::new(bar.area.right() - 1, 6);
        c.reduce_frame(Input::Down(p, None), &frame, now, Some(&bar));
        assert!(matches!(
            &c.reduce_frame(Input::Up(p, None), &frame, now, Some(&bar))[..],
            [Effect::Copy(..)]
        ));
        assert_eq!(c.reduce(Input::Escape, &frame, now), vec![Effect::Pass]);
        assert!(c.bar(&frame).is_none());
    }
}

#[test]
fn sent_is_not_confirmed_and_a_new_opening_ignores_late_results() {
    let (mut v, l) = (view(), rows());
    let mut c = SelectionController::default();
    let now = Instant::now();
    let request = {
        let mut f = frame(&v, &l);
        f.area.width = 42;
        let p = Position::new(6, 6);
        c.reduce(Input::Down(p, f.click(p)), &f, now);
        let copy = c.reduce(Input::Up((9, 6).into(), None), &f, now);
        let [Effect::Pin, Effect::Copy(request, _)] = copy.as_slice() else {
            panic!()
        };
        c.reduce(Input::CopyResult(request.clone(), Status::Sent), &f, now);
        assert_eq!(c.bar(&f).unwrap().label, "已发送至终端 │ 引用 Alt+R");
        f.can_quote = false;
        assert_eq!(c.bar(&f).unwrap().label, "已发送至终端");
        assert_eq!(
            c.reduce(Input::Action(Action::Quote), &f, now),
            vec![Effect::QuoteUnavailable]
        );
        assert!(c.reduce(Input::Escape, &f, now).is_empty());
        assert_eq!(c.reduce(Input::Escape, &f, now), vec![Effect::Pass]);
        request.clone()
    };
    v.opening += 1;
    let mut f = frame(&v, &l);
    f.area.width = 42;
    c.reduce(Input::Down((6, 6).into(), None), &f, now);
    c.reduce(Input::Up((9, 6).into(), None), &f, now);
    c.reduce(Input::CopyResult(request, Status::Clipboard), &f, now);
    assert_eq!(c.bar(&f).unwrap().label, "复制中 │ 引用 Alt+R");
    assert_eq!(c.reduce(Input::Clear, &f, now), vec![Effect::Pass]);
    assert!(c.span().is_none());
}

#[test]
fn growth_of_first_stream_cannot_hide_the_second() {
    let mut layout = Layout::default();
    layout.revision.last = Some((1, 1));
    layout.revision.streams = [Some((0, 3)), Some((1, 4))];
    let mut doc = Reading::default();
    doc.observe(&layout).unwrap();
    let part = fragment(0, 0, 0, "oldNEW", Break::Block);
    layout.stream_offsets.insert(part.start, 0);
    layout.revision.streams[0] = Some((0, 6));
    layout.fragments.push(part);
    layout
        .fragments
        .push(fragment(1, 0, 0, "tail", Break::Block));
    assert_eq!(doc.observe(&layout), Err(Invalidated));
}

#[test]
fn reverse_drag_moves_beside_highlight_then_above_when_tight() {
    let (v, l) = (view(), rows());
    let mut f = frame(&v, &l);
    for width in [18, 48] {
        f.area.width = width;
        let now = Instant::now();
        let mut c = SelectionController::default();
        c.reduce(Input::Down((9, 7).into(), None), &f, now);
        let effects = c.reduce(Input::Up((6, 6).into(), None), &f, now);
        assert!(matches!(
            effects.as_slice(),
            [Effect::Pin, Effect::Copy(..)]
        ));
        let bar = c.bar(&f).unwrap();
        let expected = if width == 48 { (10, 7) } else { (6, 5) };
        assert_eq!((bar.area.x, bar.area.y), expected);
    }
}

#[test]
fn held_bar_tracks_the_released_end_across_scroll() {
    let (v, l) = (view(), rows());
    let mut shifted = Layout::default();
    shifted.push(1, 2, 48, fragment(0, 0, 0, "hello 世界", Break::Block));
    shifted.push(2, 2, 48, fragment(1, 0, 0, "e\u{301}cho", Break::Block));
    for reverse in [false, true] {
        let mut f = frame(&v, &l);
        f.area = Rect::new(4, 5, 48, 4);
        let now = Instant::now();
        let mut c = SelectionController::default();
        let (a, b) = if reverse {
            ((9, 6), (6, 5))
        } else {
            ((6, 5), (9, 6))
        };
        c.reduce(Input::Down(a.into(), None), &f, now);
        let effects = c.reduce(Input::Up(b.into(), None), &f, now);
        assert!(matches!(
            effects.as_slice(),
            [Effect::Pin, Effect::Copy(..)]
        ));
        assert_eq!(c.bar(&f).unwrap().area.y, b.1 + 1);
        f.layout = &shifted;
        assert!(c.reduce(Input::Redraw, &f, now).is_empty());
        assert_eq!(c.bar(&f).unwrap().area.y, b.1 + 2);
    }
}

#[test]
fn release_on_blank_cells_clamps_to_the_right_and_flips_at_the_bottom() {
    let (v, l) = (view(), rows());
    let f = frame(&v, &l);
    let now = Instant::now();
    let mut c = SelectionController::default();
    c.reduce(Input::Down((6, 7).into(), None), &f, now);
    let effects = c.reduce(Input::Up((21, 7).into(), None), &f, now);
    let [Effect::Pin, Effect::Copy(_, excerpt)] = effects.as_slice() else {
        panic!("{effects:?}");
    };
    assert_eq!(&*excerpt.text, "tail");
    let bar = c.bar(&f).unwrap();
    assert_eq!(bar.area.right(), f.area.right());
    assert_eq!(bar.area.y, 6);
}
