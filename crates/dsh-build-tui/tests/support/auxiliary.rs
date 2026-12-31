use super::*;
use crossterm::event::{KeyCode::*, KeyEventKind};
use dsh_build_tui::tui::render_frame;
use serde_json::Value;
use xai_ratatui_textarea::TextAreaState;

fn primary() -> Value {
    json!({"provider":"local","model":"main"})
}

fn other() -> Value {
    json!({"provider":"remote","model":"mini"})
}

fn change() -> Value {
    json!({"model":other(),"reasoningEffort":"high"})
}

fn target() -> Value {
    json!({"route":other(),"source":other(),"policy":"explicit","effort":"high"})
}

fn view(revision: u32) -> Value {
    let rows: Vec<_> = ["shared","session-title","translation","timeline-report","auto-review"].iter()
        .map(|id| {
            let source = match *id { "shared" => "automatic", "auto-review" => "primary", _ => "auxiliary" };
            let policy = if matches!(*id, "session-title"|"translation") { "lowest" } else { "inherit" };
            json!({
                "id":id, "registered":*id!="translation","enabled":*id=="session-title",
                "defaultModel":source,"defaultEffort":policy,
                "entry":{"ns":format!("auxiliary-model-{id}"), "revision":4,"access":"available","user":{},"value":{}},
                "actual":{"source":source,"policy":policy,"route":primary(),"effort":"low"},
                "sources":[{"model":null,"source":source,"route":primary()},
                    {"model":"primary","source":"primary","route":primary()},
                    {"model":"auxiliary","source":"auxiliary","route":primary()}],
            })
        }).collect();
    json!({
        "snapshotId":5,"revision":revision,"open":revision==1,"profile":"isolated",
        "models":[{"provider":"local","model":"main","efforts":["low"]},
            {"provider":"remote","model":"mini","efforts":["low","high"],"defaultEffort":"low"}],
        "primary":primary(),"automatic":"primary","unavailable":false,"failures":[], "rows":rows
    })
}

struct Harness {
    model: TimelineModel,
    input: TextArea,
    shared: SharedState,
}

impl Harness {
    fn new(payload: Value) -> Self {
        let mut model = TimelineModel::new();
        model.apply(&control("screen_mode", json!({"mode":"fullscreen"})));
        model.apply(&control(kind::AUXILIARY_PICKER, payload));
        Self {
            model,
            input: TextArea::new(),
            shared: SharedState::new(),
        }
    }

    fn push(&mut self, payload: Value) {
        self.model.apply(&control(kind::AUXILIARY_PICKER, payload));
    }

    fn frame(&mut self, width: u16) -> String {
        let mut terminal = frame::terminal(width, 24);
        render_frame(
            &mut terminal,
            &mut self.model,
            &mut self.input,
            &mut TextAreaState::default(),
            true,
        )
        .unwrap();
        terminal
            .backend()
            .text()
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect()
    }

    fn see(&mut self, expected: &[&str]) {
        for width in [80, 44] {
            let text = self.frame(width);
            for needle in expected {
                assert!(text.contains(needle), "{width} missing {needle}: {text}");
            }
        }
    }

    fn press(&mut self, code: KeyCode) -> Vec<TuiAction> {
        for kind in [KeyEventKind::Press, KeyEventKind::Release] {
            let mut event = key(code);
            event.kind = kind;
            handle_key(&event, &self.shared, &mut self.input, &mut self.model);
        }
        self.shared.sink.lock().unwrap().drain()
    }

    fn local(&mut self, keys: &[KeyCode]) {
        for key in keys {
            assert!(self.press(*key).is_empty(), "{key:?} must stay local");
        }
    }

    fn action(&mut self, key: KeyCode, kind: &str) -> TuiAction {
        let mut actions = self.press(key);
        assert_eq!(actions.len(), 1, "{}", self.frame(80));
        assert_eq!(actions[0].r#type, kind);
        assert_eq!(actions[0].snapshot_id, Some(5));
        actions.pop().unwrap()
    }

    fn edit(&mut self) -> TuiAction {
        self.local(&[
            Down,
            Enter,
            Char('m'),
            Char('i'),
            Char('n'),
            Char('i'),
            Enter,
            Down,
            Down,
        ]);
        let action = self.action(Enter, "auxiliary-preview");
        assert_eq!(action.row_id.as_deref(), Some("session-title"));
        assert_eq!(serde_json::to_value(&action.values).unwrap(), change());
        action
    }

    fn review(&mut self, request: &TuiAction, mut payload: Value) {
        let id = json!(request.request_id);
        payload["requestId"] = id.clone();
        payload["preview"] = json!({
            "id":"session-title","requestId":id,"draft":change(),"next":target(),
            "affected":[{"id":"session-title","after":target()}],"crossProvider":true
        });
        self.push(payload);
        self.see(&["跨提供方确认", "首条输入", "费用", "remote/mini", "▎[取消]"]);
    }
}

#[test]
fn model_search_matches_visible_labels_internal_modes_and_resolved_routes() {
    use dsh_build_tui::i18n::{Locale, set_locale};
    for (locale, query) in [
        (Locale::En, "sHaReD"),
        (Locale::Zh, "跟共用"),
        (Locale::Zh, "auxiliary"),
        (Locale::Zh, "local/main"),
    ] {
        set_locale(locale);
        let mut h = Harness::new(view(1));
        h.local(&[Down, Enter]);
        for c in query.chars() {
            h.local(&[Char(c)]);
        }
        if query == "local/main" {
            h.local(&[Down]);
        }
        h.local(&[Down, Enter]);
        let preview = h.action(Enter, "auxiliary-preview");
        assert_eq!(
            serde_json::to_value(&preview.values).unwrap()["model"],
            "auxiliary",
            "{query}"
        );
    }
}

#[test]
fn live_tasks_and_unregistered_preferences_are_separate_in_both_modes() {
    for mode in ["fullscreen", "minimal"] {
        let mut h = Harness::new(view(1));
        h.model.apply(&control("screen_mode", json!({"mode":mode})));
        h.see(&[
            "共用辅助",
            "session-title",
            "translation",
            "timeline-report",
            "auto-review",
            "主模型/inherit",
            "跟共用/lowest",
        ]);
        h.local(&[Down, Down]);
        h.see(&["未注册", "cot-translation", "预存偏好"]);
        h.local(&[Char('?')]);
        assert_eq!(h.model.sheet_help_for_test(), Some("auxiliary"));
        h.see(&["deepseek-account", "deepseek-official", "deepseek-flash"]);
        assert_eq!(h.frame(44).matches("deepseek-flash").count(), 2);
        h.local(&[Esc, Enter, Down, Enter]);
        let preview = h.action(Enter, "auxiliary-preview");
        assert_eq!(preview.row_id.as_deref(), Some("translation"));
        assert_eq!(
            serde_json::to_value(&preview.values).unwrap(),
            json!({"model":"primary","reasoningEffort":null})
        );
    }
}

#[test]
fn confirming_a_preview_requires_a_deliberate_second_choice_and_sends_no_replacement_values() {
    let mut h = Harness::new(view(1));
    let first = h.edit();
    h.review(&first, view(2));
    h.local(&[Enter]);
    h.see(&["选择推理档位", "high"]);
    let second = h.action(Enter, "auxiliary-preview");
    assert_ne!(first.request_id, second.request_id);
    h.review(&second, view(3));
    h.local(&[Right]);
    let apply = h.action(Enter, "auxiliary-apply");
    assert_eq!(apply.revision, Some(3));
    assert_eq!(apply.request_id, second.request_id);
    assert!(apply.values.is_none());
    h.local(&[Enter, Right, Enter, Char('r')]);
    let mut saved = view(4);
    saved["requestId"] = json!(second.request_id);
    saved["result"] = json!({"id":"session-title","status":"saved","fields":["model","reasoningEffort"],"saved":true,"effective":false});
    saved["rows"][1]["entry"]["user"] = change();
    h.push(saved);
    h.see(&["已保存", "当前生效值不同", "remote/mini", "local/main"]);
    h.local(&[Esc]);
    let unset = h.action(Char('u'), "auxiliary-preview");
    assert_eq!(
        serde_json::to_value(&unset.values).unwrap(),
        json!({"model":null,"reasoningEffort":null})
    );
}

#[test]
fn late_catalog_updates_and_disappearing_options_never_retarget_the_draft() {
    let mut h = Harness::new(view(1));
    h.local(&[
        Down,
        Enter,
        Char('m'),
        Char('i'),
        Char('n'),
        Char('i'),
        Left,
    ]);
    let mut refreshed = view(3);
    refreshed["models"][1]["model"] = json!("mini-v2");
    h.push(refreshed.clone());
    h.push(view(2));
    let mut foreign = view(4);
    foreign["snapshotId"] = json!(4);
    h.push(foreign);
    h.local(&[Enter]);
    h.see(&["min▌i", "模型已移除", "remote/mini", "mini-v2"]);
    h.local(&[Down, Enter, Down, Down]);
    refreshed["revision"] = json!(5);
    refreshed["models"][1]["efforts"] = json!(["low"]);
    h.push(refreshed);
    h.local(&[Enter]);
    h.see(&["重选档位", "remote/mini-v2"]);
    h.local(&[Down]);
    let draft = h.action(Enter, "auxiliary-preview");
    assert_eq!(draft.revision, Some(5));
    assert_eq!(draft.values.unwrap()["model"]["model"], "mini-v2");
}

#[test]
fn settings_changes_disarm_save_and_show_both_actual_and_local_values() {
    let mut h = Harness::new(view(1));
    let request = h.edit();
    h.review(&request, view(2));
    h.local(&[Right]);
    let mut refresh = view(3);
    refresh["rows"][1]["entry"]["revision"] = json!(5);
    refresh["rows"][1]["entry"]["user"] = json!({"model":"primary"});
    h.push(refresh.clone());
    h.see(&["实值已变", "主模型", "本地编辑", "remote/mini", "rev5"]);
    let next = h.action(Enter, "auxiliary-preview");
    assert_eq!(next.revision, Some(3));
    assert_ne!(next.request_id, request.request_id);
    refresh["revision"] = json!(4);
    h.review(&next, refresh);
    h.local(&[Enter]);
}

#[test]
fn conflict_refusal_unknown_and_absent_fields_keep_the_edit_without_a_resubmit() {
    for (status, expected) in [
        ("conflict", "实值已变"),
        ("denied", "拒写"),
        ("missing", "未提供"),
        ("unknown", "回执未确认"),
    ] {
        let mut h = Harness::new(view(1));
        let request = h.edit();
        h.review(&request, view(2));
        h.local(&[Right]);
        let apply = h.action(Enter, "auxiliary-apply");
        let mut receipt = view(3);
        receipt["requestId"] = json!(apply.request_id);
        receipt["result"] =
            json!({"id":"session-title","status":status,"fields":["model"],"reason":"host-detail"});
        if matches!(status, "denied" | "missing") {
            receipt["rows"][1]["entry"]["access"] = json!(status);
        }
        h.push(receipt);
        h.see(&[
            expected,
            "isolated",
            "model",
            "host-detail",
            "remote/mini",
            "本地编辑",
        ]);
        if matches!(status, "denied" | "missing") {
            h.local(&[Enter, Char('u')]);
        }
        h.action(Char('r'), "auxiliary-refresh");
        h.push(view(4));
        h.see(&["本地编辑", "remote/mini"]);
        let draft = h.action(Enter, "auxiliary-preview");
        assert_eq!(draft.revision, Some(4));
        assert_eq!(serde_json::to_value(&draft.values).unwrap(), change());
    }
}

#[test]
fn double_escape_leaves_an_unacknowledged_save_without_resubmitting() {
    let mut h = Harness::new(view(1));
    let request = h.edit();
    h.review(&request, view(2));
    h.local(&[Right]);
    h.action(Enter, "auxiliary-apply");
    h.local(&[Esc]);
    h.see(&["再按Esc", "结果未确认"]);
    h.action(Esc, "auxiliary-close");
    assert!(
        h.model
            .transient_notice_text()
            .unwrap()
            .contains("/aux-model")
    );
}

#[test]
fn a_pending_receipt_keeps_the_draft_and_never_accepts_another_write() {
    let mut h = Harness::new(view(1));
    let request = h.edit();
    h.review(&request, view(2));
    h.local(&[Right]);
    h.action(Enter, "auxiliary-apply");
    let mut receipt = view(3);
    receipt["requestId"] = json!(request.request_id);
    receipt["result"] = json!({"id":"session-title","status":"unknown","pending":true});
    h.push(receipt.clone());
    h.local(&[Right, Enter, Char('r')]);
    h.see(&["本地编辑", "回执未确认", "remote/mini"]);
    h.local(&[Esc]);
    h.see(&["再按Esc", "结果未确认"]);
    receipt["revision"] = json!(4);
    receipt["rows"][1]["entry"]["user"] = change();
    receipt["rows"][1]["entry"]["value"] = change();
    receipt["rows"][1]["actual"] = target();
    receipt["result"] =
        json!({"id":"session-title","status":"saved","saved":true,"effective":true});
    h.push(receipt);
    h.see(&["已保存", "remote/mini", "high"]);
    h.local(&[Esc]);
    h.action(Esc, "auxiliary-close");
}

#[test]
fn an_invalid_preview_is_never_reported_as_a_write_and_reread_releases_a_refusal() {
    let mut h = Harness::new(view(1));
    let request = h.edit();
    let mut failed = view(2);
    failed["requestId"] = json!(request.request_id);
    failed["result"] =
        json!({"id":"session-title","status":"unknown","reason":"incompatible","previewOnly":true});
    h.push(failed);
    h.see(&["无法预览", "未写入", "incompatible", "本地编辑"]);
    let mut denied = view(3);
    denied["rows"][1]["entry"]["access"] = json!("denied");
    denied["rows"][1]["entry"]["reason"] = json!("EPERM");
    h.push(denied);
    h.local(&[Enter, Char('u')]);
    h.see(&["拒写", "EPERM", "remote/mini"]);
    h.action(Char('r'), "auxiliary-refresh");
    h.push(view(4));
    let restored = h.frame(44);
    assert!(!restored.contains("拒写"));
    assert!(!restored.contains("实值已变"));
    assert!(restored.contains("remote/mini"));
    h.action(Enter, "auxiliary-preview");
}

#[test]
fn dismissing_a_draft_requires_explicit_discard_and_closed_panels_stay_closed() {
    let mut h = Harness::new(view(1));
    let request = h.edit();
    h.local(&[Esc, Esc, Esc, Esc, Esc]);
    h.see(&["放弃尚未保存的编辑", "remote/mini"]);
    h.local(&[Enter]);
    h.see(&["本地编辑", "remote/mini"]);
    h.local(&[Esc, Right]);
    h.action(Enter, "auxiliary-close");
    let mut late = view(9);
    late["requestId"] = json!(request.request_id);
    h.push(late);
    h.push(view(1));
    assert!(!h.model.selection_modal_open());
    assert!(h.input.is_empty());
}
