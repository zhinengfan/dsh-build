use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use dsh_build_tui::dto::{PresentationEvent, TuiAction};
use dsh_build_tui::tui::{TimelineModel, handle_question_key};
use serde_json::json;

pub fn preview_and_submit(model: &mut TimelineModel, last_key: KeyCode) -> Vec<TuiAction> {
    let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
    assert!(handle_question_key(&key(last_key), model).is_empty());
    let preview = model
        .blocking_lines()
        .into_iter()
        .map(|line| line.to_string())
        .collect::<String>();
    assert!(
        preview.contains("整组预览") || preview.contains("Review answers"),
        "{preview}"
    );
    let actions = handle_question_key(&key(KeyCode::Enter), model);
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].revision, Some(1));
    assert!(handle_question_key(&key(KeyCode::Enter), model).is_empty());
    assert!(model.has_pending_questions());
    model.apply(
        &PresentationEvent::new(
            u32::MAX,
            "question_settled",
            json!({
                "requestId": actions[0].request_id, "revision": 1, "outcome":"answered"
            }),
        )
        .with_control(true),
    );
    assert!(!model.has_pending_questions());
    actions
}
