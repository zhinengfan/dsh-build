use dsh_build_tui::dto::{CopyStatus, PresentationEvent, SelectionReceipt, TuiAction};
use serde_json::{Value, json};

fn control(kind: &str, payload: Value) -> PresentationEvent {
    serde_json::from_value(json!({"seq":4294967295u32,"control":true,"kind":kind,
        "sessionId":"old","payload":payload}))
    .unwrap()
}

#[test]
fn selection_actions_use_host_keys_and_preserve_exact_text() {
    let copy = TuiAction::selection_copy("v4:s7:a1".into(), "root/4".into(), " 中é ".into());
    let mut wire = serde_json::to_value(copy).unwrap();
    wire.as_object_mut()
        .unwrap()
        .retain(|_, value| !value.is_null());
    assert_eq!(
        wire,
        json!({"type":"selection-copy","requestId":"v4:s7:a1",
        "view":"root/4","text":" 中é "})
    );
    let quote = json!({"type":"message-quote","requestId":"q8","view":"root/4/side/2",
        "sessionId":"side","generation":2,"childSessionId":"member","fromSeq":8,
        "text":"中","values":{"startByte":3,"endByte":6},
        "sideWindow":{"parent":"root","generation":4,"child":"side"}});
    let action: TuiAction = serde_json::from_value(quote.clone()).unwrap();
    assert_eq!(action.from_seq, Some(8));
    let mut wire = serde_json::to_value(action).unwrap();
    wire.as_object_mut()
        .unwrap()
        .retain(|_, value| !value.is_null());
    assert_eq!(wire, quote);
}

#[test]
fn late_copy_and_quote_keep_their_own_identity() {
    for (id, status) in [("a2", "clipboard"), ("a1", "failed"), ("a3", "sent")] {
        let ev = control(
            "copy_result",
            json!({"requestId":id,"view":"root/4","ok":status!="failed","status":status,"reason":"disabled"}),
        );
        let Some(SelectionReceipt::Copy {
            request_id,
            view,
            status: actual,
            ..
        }) = ev.selection_receipt()
        else {
            panic!()
        };
        assert_eq!((request_id, view), (id, "root/4"));
        assert_eq!(
            actual,
            match status {
                "sent" => CopyStatus::Sent,
                "clipboard" => CopyStatus::Clipboard,
                _ => CopyStatus::Failed("disabled"),
            }
        );
    }
    let manual = control(
        "copy_result",
        json!({"requestId":"8","ok":true,"status":"file","path":"x"}),
    );
    assert!(manual.selection_receipt().is_none());
    for ok in [false, true] {
        let mut payload = json!({"requestId":"q8","view":"root/4/side/2","sessionId":"side",
            "generation":2,"fromSeq":8,"childSessionId":"member","ok":ok});
        if ok {
            payload["text"] = json!("中");
            payload["origin"] = json!("exact");
        } else {
            payload["reason"] = json!("stale");
        }
        let ev = control("composer_quote_result", payload);
        assert!(
            matches!(ev.selection_receipt(),Some(SelectionReceipt::Quote{
            request_id:"q8",view:"root/4/side/2",session_id:"side", generation:2,
            from_seq:8,child_session_id:Some("member"),result}) if result==if ok {Ok("中")}else{Err("stale")})
        );
    }
}
