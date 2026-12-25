use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use dsh_build_tui::clipboard::{ClipboardSource, PasteProbeOutcome};
use dsh_build_tui::dto::{PresentationEvent, kind};
use dsh_build_tui::tui::{SharedState, TimelineModel, handle_key};
use serde_json::json;
use std::sync::{Arc, Mutex, mpsc};
use xai_ratatui_textarea::TextArea;

struct DelayedClipboard(Mutex<mpsc::Receiver<PasteProbeOutcome>>);
impl ClipboardSource for DelayedClipboard {
    fn probe(&self) -> PasteProbeOutcome {
        self.0.lock().unwrap().recv().unwrap()
    }
}

#[test]
fn clipboard_delivery_rechecks_identity_after_switch_or_generation_change() {
    for (target, generation, expected) in [
        ("target", 2, ""),
        ("source", 2, ""),
        ("source", 1, "PRIVATE"),
    ] {
        let (tx, rx) = mpsc::channel();
        let mut shared = SharedState::new();
        shared.set_clipboard_source(Arc::new(DelayedClipboard(Mutex::new(rx))));
        let mut model = TimelineModel::new();
        model.apply(
            &PresentationEvent::new(
                u32::MAX,
                kind::CHAT_START,
                json!({"sessionId":"source", "generation":1}),
            )
            .with_control(true),
        );
        let mut textarea = TextArea::new();
        handle_key(
            &KeyEvent::new(KeyCode::Char('v'), KeyModifiers::CONTROL),
            &shared,
            &mut textarea,
            &mut model,
        );
        let pending = shared.paste_probe_rx.lock().unwrap().take().unwrap();
        if target != "source" || generation != 1 {
            model.apply(
                &PresentationEvent::new(
                    u32::MAX,
                    kind::SESSION_RESET,
                    json!({"sessionId":target,"generation":generation,"sessionSwitch":true}),
                )
                .with_control(true),
            );
            model.consume_switch_draft_restore(&mut textarea);
            model.apply(
                &PresentationEvent::new(u32::MAX, kind::RESUME_COMPLETE, json!({}))
                    .with_control(true),
            );
        }
        // Release only after the destination has been installed and unlocked.
        tx.send(PasteProbeOutcome::Text("PRIVATE".into())).unwrap();
        let outcome = pending.receiver.recv().unwrap();
        pending.apply(&mut textarea, &mut model, outcome);
        assert_eq!(textarea.text(), expected);
    }
}
