use super::*;

#[test]
fn exact_frame_and_receipt() {
    for (route, expected) in [
        (Route::Direct, &b"\x1b]52;c;IOS4rSBlzIEg\x07"[..]),
        (
            Route::Tmux(100),
            &b"\x1bPtmux;\x1b\x1b]52;c;IOS4rSBlzIEg\x07\x1b\\"[..],
        ),
    ] {
        let mut output = b"frame A".to_vec();
        let result = send(&mut output, route, " 中 é ");
        let action = receipt("123".into(), result);
        output.extend_from_slice(b"frame B");
        assert_eq!(output, [b"frame A", expected, b"frame B"].concat());
        let wire = serde_json::to_value(action).unwrap();
        assert_eq!(wire["type"], "terminal-copy-result");
        assert_eq!(wire["requestId"], "123");
        assert_eq!(wire["status"], "sent");
        assert!(wire.get("reason").is_none());
    }
}

#[test]
fn size_budget_includes_wrapper_and_base64_padding() {
    let mut output = Vec::new();
    assert_eq!(
        send(&mut output, Route::Direct, &"中".repeat(24997)),
        Ok(())
    );
    assert_eq!(output.len(), 99996);
    output.clear();
    for (route, text) in [
        (Route::Direct, "x".repeat(74992)),
        (Route::Tmux(100000), "x".repeat(74991)),
        (Route::Tmux(21), "x".into()),
    ] {
        assert_eq!(send(&mut output, route, &text), Err("too-large"));
        assert!(output.is_empty());
    }
    assert_eq!(send(&mut output, Route::Tmux(22), "x"), Ok(()));
    assert_eq!(output.len(), 22);
}

#[test]
fn failed_writes_and_flushes_never_report_sent() {
    struct BadFlush;
    impl Write for BadFlush {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            Ok(data.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Err(io::ErrorKind::BrokenPipe.into())
        }
    }
    for result in [
        send(&mut &mut [0u8; 2][..], Route::Direct, "x"),
        send(&mut BadFlush, Route::Direct, "x"),
    ] {
        let action = receipt("write-id".into(), result);
        assert_eq!(action.status.as_deref(), Some("failed"));
        assert_eq!(action.reason.as_deref(), Some("write-error"));
    }
}

#[test]
fn tmux_requires_a_visible_attached_target_and_known_budget() {
    assert_eq!(tmux_route("on 1024 1 1 0 0"), Ok(Route::Tmux(1024)));
    assert_eq!(tmux_route("all 2048 1 1 0 1"), Ok(Route::Tmux(2048)));
    assert_eq!(tmux_route("off 2048 1 1 0 0"), Err("disabled"));
    assert_eq!(tmux_route("on 2048 0 1 0 0"), Err("disconnected"));
    assert_eq!(tmux_route("on 2048 1 0 0 0"), Err("disconnected"));
    assert_eq!(tmux_route("on 2048 1 1 1 0"), Err("disconnected"));
    assert!(tmux_route("on  1 1 0 1").is_err());
}

#[test]
fn disconnected_output_settles_the_original_request_without_writing() {
    let mut copy = TerminalCopy::new(true);
    let mut output = vec![];
    let event = PresentationEvent::new(
        u32::MAX,
        "terminal_copy",
        serde_json::json!({"requestId":"id-A","text":"secret"}),
    )
    .with_control(true);
    let action = copy.start(&event, &mut output, false).unwrap();
    assert_eq!(action.request_id.as_deref(), Some("id-A"));
    assert_eq!(action.status.as_deref(), Some("failed"));
    assert_eq!(action.reason.as_deref(), Some("disconnected"));
    assert!(output.is_empty());
}

#[test]
fn shutdown_during_tmux_probe_cannot_redirect_or_emit_a_late_write() {
    let (tx, route) = mpsc::channel();
    let mut copy = TerminalCopy::new(false);
    copy.pending = Some(Probe {
        id: "id-A".into(),
        text: "secret".into(),
        route,
    });
    let mut output = vec![];
    tx.send(Ok(Route::Tmux(1000))).unwrap();
    let action = copy.poll(&mut output, true).unwrap();
    assert_eq!(action.request_id.as_deref(), Some("id-A"));
    assert_eq!(action.reason.as_deref(), Some("disconnected"));
    assert!(copy.poll(&mut output, false).is_none());
    assert!(output.is_empty());
}
