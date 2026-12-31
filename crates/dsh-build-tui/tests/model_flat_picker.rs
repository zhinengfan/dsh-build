//! `/model` 扁平 picker 集成：`model_picker` 控制事件开合、
//! 扁平模糊列表渲染（provider 行元数据 + 当前模型标注）、effort 子阶段链入
//! （同一浮层槽位替换）与 三阶段入口不可达。
//!
//! 合同：`docs/Reference/settings.md` 3。

use crossterm::event::{KeyCode, KeyModifiers};
use dsh_build_tui::SharedState;
use dsh_build_tui::dto::{PresentationEvent, TuiAction, kind};
use dsh_build_tui::model_picker::{ModelPickerScope, ModelStage};
use dsh_build_tui::tui::{TimelineModel, handle_paste};
use serde_json::json;
use xai_ratatui_textarea::TextArea;

fn key(code: KeyCode) -> crossterm::event::KeyEvent {
    crossterm::event::KeyEvent::new(code, KeyModifiers::NONE)
}

fn has_current_name(picker: &dsh_build_tui::model_picker::ModelPicker, name: &str) -> bool {
    picker.render_lines().iter().any(|line| {
        line.spans
            .iter()
            .any(|span| span.content.trim_end() == name)
            && line.to_string().contains('●')
    })
}

/// TS 侧 `buildModelPickerFlatEvent` 的载荷形状（全目录条目 + provider 元数据）。
fn flat_event() -> PresentationEvent {
    PresentationEvent::new(
        u32::MAX,
        kind::MODEL_PICKER,
        json!({
            "stage": "flat",
            "snapshotId": 7,
            "revision": 11,
            "models": [
                { "provider": "deepseek-official", "id": "deepseek-chat", "name": "Chat" },
                { "provider": "deepseek-official", "id": "deepseek-reasoner", "name": "Reasoner" },
                { "provider": "demo", "id": "demo-agent-3.0-flash", "name": "Demo Flash" },
            ],
            "current": { "provider": "deepseek-official", "model": "deepseek-chat", "reasoningEffort": "low" },
        }),
    )
    .with_control(true)
}

fn reasoning_event() -> PresentationEvent {
    PresentationEvent::new(
        u32::MAX,
        kind::MODEL_PICKER,
        json!({
            "stage": "reasoning",
            "snapshotId": 7,
            "revision": 11,
            "provider": "deepseek-official",
            "model": "deepseek-reasoner",
            "efforts": [
                { "id": "low", "name": "Low" },
                { "id": "high", "name": "High" },
            ],
            "defaultEffort": "low",
            "current": { "provider": "deepseek-official", "model": "deepseek-reasoner" },
        }),
    )
    .with_control(true)
}

#[test]
fn flat_event_opens_panel_and_renders_catalog_with_provider_metadata() {
    let mut model = TimelineModel::new();
    model.apply(&flat_event());
    assert!(model.is_model_picker_open(), "扁平载荷打开浮层");
    let lines: Vec<String> = model
        .model_picker()
        .unwrap()
        .render_lines()
        .iter()
        .map(|l| l.to_string())
        .collect();
    assert!(
        lines
            .iter()
            .any(|l| l.contains("Chat") && l.contains("deepseek-official")),
        "行含 provider 元数据: {lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|l| l.contains("Demo Flash") && l.contains("demo")),
        "全目录跨 provider 条目: {lines:?}"
    );
    assert!(has_current_name(model.model_picker().unwrap(), "Chat"));
}

#[test]
fn legacy_three_stage_payloads_never_open_the_picker() {
    let mut model = TimelineModel::new();
    let providers = PresentationEvent::new(
        u32::MAX,
        kind::MODEL_PICKER,
        json!({
            "stage": "providers",
            "revision": 1,
            "providers": [{ "id": "p", "name": "P" }],
            "current": { "provider": "p", "model": "m" },
        }),
    )
    .with_control(true);
    model.apply(&providers);
    assert!(
        !model.is_model_picker_open(),
        "R1 providers 阶段入口不可达（C3 取代三阶段合同）"
    );
    let models = PresentationEvent::new(
        u32::MAX,
        kind::MODEL_PICKER,
        json!({
            "stage": "models",
            "revision": 1,
            "provider": "p",
            "models": [{ "id": "m", "name": "M" }],
            "current": { "provider": "p", "model": "m" },
        }),
    )
    .with_control(true);
    model.apply(&models);
    assert!(
        !model.is_model_picker_open(),
        "R1 models 阶段入口不可达（C3 取代三阶段合同）"
    );
}

#[test]
fn flat_filter_narrows_rows_in_place() {
    let mut model = TimelineModel::new();
    model.apply(&flat_event());
    let picker = model.model_picker_mut().unwrap();
    picker.handle_key(&key(KeyCode::Char('a')));
    picker.handle_key(&key(KeyCode::Char('g')));
    picker.handle_key(&key(KeyCode::Char('n')));
    // "agn" 子序列命中 Demo（id 段），Chat/Reasoner 不含该子序列。
    let lines: Vec<String> = model
        .model_picker()
        .unwrap()
        .render_lines()
        .iter()
        .map(|l| l.to_string())
        .collect();
    assert!(
        lines.iter().any(|l| l.contains("Demo Flash")),
        "过滤后仍见命中行: {lines:?}"
    );
    assert!(
        !lines.iter().any(|l| l.contains("deepseek-official")),
        "未命中行收起: {lines:?}"
    );
    assert!(
        lines.iter().any(|l| l.contains("搜索：agn")),
        "过滤串可感知: {lines:?}"
    );
}

#[test]
fn flat_filter_takes_shift_uppercase_and_rejects_command_modifiers() {
    // 真实终端大写以 SHIFT 修饰到达，输入即筛必须收下（与
    // settings_picker 筛选臂同款 has_command_modifier 姿势）。
    let mut model = TimelineModel::new();
    model.apply(&flat_event());
    let picker = model.model_picker_mut().unwrap();
    picker.handle_key(&crossterm::event::KeyEvent::new(
        KeyCode::Char('A'),
        KeyModifiers::SHIFT,
    ));
    picker.handle_key(&key(KeyCode::Char('g')));
    picker.handle_key(&key(KeyCode::Char('n')));
    let lines: Vec<String> = model
        .model_picker()
        .unwrap()
        .render_lines()
        .iter()
        .map(|l| l.to_string())
        .collect();
    assert!(
        lines.iter().any(|l| l.contains("搜索：Agn")),
        "SHIFT 大写进筛选串: {lines:?}"
    );
    assert!(
        lines.iter().any(|l| l.contains("Demo Flash")),
        "大小写不敏感匹配仍命中"
    );

    // Ctrl 组合不进筛选。
    let mut model = TimelineModel::new();
    model.apply(&flat_event());
    let picker = model.model_picker_mut().unwrap();
    picker.handle_key(&crossterm::event::KeyEvent::new(
        KeyCode::Char('a'),
        KeyModifiers::CONTROL,
    ));
    assert!(
        !model
            .model_picker()
            .unwrap()
            .render_lines()
            .iter()
            .any(|l| l.to_string().contains("筛选：a")),
        "命令修饰键不入筛"
    );
}

#[test]
fn flat_enter_waits_for_the_matching_effort_and_apply_responses() {
    let mut model = TimelineModel::new();
    model.apply(&flat_event());
    // 光标落在当前模型（deepseek-chat）；↓ 移到 Reasoner（reasoning 模型）。
    let picker = model.model_picker_mut().unwrap();
    picker.handle_key(&key(KeyCode::Down));
    let confirmed = picker
        .handle_key(&key(KeyCode::Enter))
        .expect("扁平 Enter emit model-pick-model");
    assert_eq!(confirmed.snapshot_id, Some(7));
    assert_eq!(confirmed.r#type, "model-pick-model");
    assert_eq!(
        confirmed.provider.as_deref(),
        Some("deepseek-official"),
        "行元数据里的 provider 随动作回传"
    );
    assert_eq!(confirmed.model.as_deref(), Some("deepseek-reasoner"));
    assert_eq!(
        confirmed.revision,
        Some(11),
        "扁平 Enter 携带面板 revision（host 代际不符即拒绝）"
    );
    assert!(model.is_model_picker_open());
    let mut reasoning = reasoning_event();
    reasoning.payload["requestId"] = json!(confirmed.request_id);
    model.apply(&reasoning);
    assert_eq!(model.model_picker().unwrap().stage, ModelStage::Reasoning);
    let lines: Vec<String> = model
        .model_picker()
        .unwrap()
        .render_lines()
        .iter()
        .map(|l| l.to_string())
        .collect();
    assert!(
        lines.iter().any(|l| l.contains("选择推理档位")),
        "子阶段头: {lines:?}"
    );
    assert!(
        lines.iter().any(|l| l.contains("Low")),
        "effort 候选在列: {lines:?}"
    );

    // effort Enter → model-apply 携带 exact 路由、effort 与 revision 回显。
    let picker = model.model_picker_mut().unwrap();
    // The omission action follows the explicit options.
    picker.handle_key(&key(KeyCode::Up));
    let confirmed = picker
        .handle_key(&key(KeyCode::Enter))
        .expect("effort Enter emit model-apply");
    assert!(model.is_model_picker_open());
    assert_eq!(confirmed.r#type, "model-apply");
    assert_eq!(confirmed.provider.as_deref(), Some("deepseek-official"));
    assert_eq!(confirmed.model.as_deref(), Some("deepseek-reasoner"));
    assert_eq!(confirmed.reasoning_effort.as_deref(), Some("high"));
    assert_eq!(confirmed.revision, Some(11), "revision 随 apply 回显");
    model.apply(&picker_event(
        json!({"stage":"applied","requestId":"another-request"}),
    ));
    assert!(model.is_model_picker_open());
    model.apply(&picker_event(
        json!({"stage":"applied","requestId":confirmed.request_id}),
    ));
    assert!(!model.is_model_picker_open());
}

#[test]
fn non_reasoning_chain_via_model_apply_carries_no_effort() {
    // 非 reasoning 直应用路径的 apply 形状（TS 发起；这里钉 Rust 消费的
    // apply 载荷语义：无 effort 字段 = None）。
    let action = TuiAction::model_apply("demo", "demo-agent-3.0-flash", None, 11);
    assert_eq!(action.r#type, "model-apply");
    assert_eq!(action.reasoning_effort, None);
    assert_eq!(action.provider.as_deref(), Some("demo"));
}

#[test]
fn reopening_the_model_picker_starts_with_a_clean_query_and_current_model() {
    let mut model = TimelineModel::new();
    model.apply(&flat_event());
    {
        let picker = model.model_picker_mut().unwrap();
        picker.handle_key(&key(KeyCode::Char('a')));
        picker.handle_key(&key(KeyCode::Char('g')));
        assert_eq!(picker.filter.text(), "ag");
        assert!(picker.handle_key(&key(KeyCode::Esc)).is_none());
    }
    model.close_model_picker();
    assert!(!model.is_model_picker_open());

    // 关闭重开：临时查询不残留，光标按当前模型重新定位。
    model.apply(&flat_event());
    let picker = model.model_picker().unwrap();
    assert!(
        picker.filter.text().is_empty(),
        "the temporary query is cleared on reopen"
    );
    assert_eq!(
        picker.cursor.cursor(),
        0,
        "cursor lands on the current model"
    );
    assert!(
        has_current_name(picker, "Chat"),
        "the current model stays marked"
    );
}

#[test]
fn paste_into_the_flat_picker_filters_and_never_reaches_the_composer() {
    let mut model = TimelineModel::new();
    model.apply(&flat_event());
    let mut textarea = TextArea::new();
    textarea.set_text("draft");
    let shared = SharedState::new();
    // 多行粘贴：换行被安全剔除，内容插进查询行并即时筛选。
    handle_paste("Ag\ns", &mut textarea, &mut model);
    assert_eq!(textarea.text(), "draft", "paste never reaches the composer");
    assert!(shared.sink.lock().unwrap().drain().is_empty());
    let picker = model.model_picker().unwrap();
    assert_eq!(picker.filter.text(), "Ags");
    assert!(
        !picker.filter.text().chars().any(char::is_control),
        "the query stays single-line"
    );
    assert_eq!(picker.visible_models().len(), 1, "Demo only");
}

fn picker_event(payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(u32::MAX, kind::MODEL_PICKER, payload).with_control(true)
}

fn refresh(revision: u32) -> PresentationEvent {
    let mut frame = flat_event();
    frame.payload["projection"] = json!(true);
    frame.payload["revision"] = json!(revision);
    frame
}

#[test]
fn catalog_refresh_keeps_query_cursor_detail_scroll_and_exact_identity() {
    let mut model = TimelineModel::new();
    model.apply(&flat_event());
    let picker = model.model_picker_mut().unwrap();
    picker.handle_paste("deep");
    picker.handle_key(&key(KeyCode::Left));
    picker.handle_key(&key(KeyCode::Tab));
    picker.handle_wheel(1);
    picker.handle_key(&crossterm::event::KeyEvent::new(
        KeyCode::Char('o'),
        KeyModifiers::CONTROL,
    ));
    picker.handle_wheel(2);
    let mut newer = refresh(14);
    let rows = newer.payload["models"].as_array_mut().unwrap();
    rows.swap(1, 0);
    rows[1]["name"] = json!("Updated chat");
    rows[1]["capability"] = json!("supported");
    rows[1]["efforts"] = json!([{"id":"low","name":"Low"}]);
    model.apply(&newer);
    model.apply(&refresh(12));
    let mut other = refresh(15);
    other.payload["snapshotId"] = json!(6);
    model.apply(&other);
    let picker = model.model_picker_mut().unwrap();
    assert_eq!(picker.revision, 14);
    assert_eq!(picker.scope, Some(ModelPickerScope::Profile));
    assert_eq!(picker.details_viewport.anchor(), 2);
    assert_eq!(picker.filter.split_at_cursor(), ("dee", "p"));
    assert!(picker.details.is_some());
    let details = picker
        .render_lines()
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    for field in ["Updated chat", "提供方", "图+文", "low", "提供方默认"] {
        assert!(details.contains(field), "{details}");
    }
    picker.handle_key(&key(KeyCode::Esc));
    assert_eq!(picker.viewport.anchor(), 1);
    assert!(!picker.viewport.following());
    let index = picker.visible_models()[picker.cursor.cursor()];
    assert_eq!(picker.models[index].id, "deepseek-chat");
    model.close_model_picker();
    model.apply(&refresh(16));
    assert!(!model.is_model_picker_open(), "closed panel stayed closed");
}

#[test]
fn removed_route_is_retained_even_if_renamed_and_cannot_be_applied() {
    let mut model = TimelineModel::new();
    model.apply(&flat_event());
    let picker = model.model_picker_mut().unwrap();
    picker.handle_paste("Demo Flash");
    let mut renamed = refresh(12);
    renamed.payload["models"][2]["name"] = json!("Renamed");
    model.apply(&renamed);
    let picker = model.model_picker_mut().unwrap();
    assert_eq!(picker.visible_models(), [2]);
    assert_eq!(picker.filter.text(), "Demo Flash");
    let old = picker.handle_key(&key(KeyCode::Enter)).unwrap();
    let mut removed = refresh(13);
    removed.payload["models"].as_array_mut().unwrap().pop();
    model.apply(&removed);
    model.apply(&picker_event(json!({
        "stage":"reasoning","snapshotId":7,"requestId":old.request_id,
        "revision":12,"provider":"demo","model":"demo-agent-3.0-flash","efforts":[],
    })));
    let picker = model.model_picker_mut().unwrap();
    assert_eq!(picker.stage, ModelStage::Flat);
    assert_eq!(picker.revision, 13);
    assert_eq!(picker.filter.text(), "Demo Flash");
    let row = &picker.models[picker.visible_models()[picker.cursor.cursor()]];
    assert_eq!(row.name, "Renamed");
    assert_eq!(row.id, "demo-agent-3.0-flash");
    assert!(picker.handle_key(&key(KeyCode::Enter)).is_none());
    picker.handle_key(&key(KeyCode::Esc));
    picker.handle_key(&key(KeyCode::Up));
    let fresh = picker.handle_key(&key(KeyCode::Enter)).unwrap();
    assert_eq!(fresh.revision, Some(13));
    assert_ne!(fresh.model, old.model);
}

#[test]
fn stale_effort_blocks_enter_until_explicit_reselection_and_back_uses_new_catalog() {
    let mut model = TimelineModel::new();
    model.apply(&flat_event());
    let picker = model.model_picker_mut().unwrap();
    picker.handle_paste("reasoner");
    let pick = picker.handle_key(&key(KeyCode::Enter)).unwrap();
    let mut efforts = reasoning_event();
    efforts.payload["requestId"] = json!(pick.request_id);
    model.apply(&efforts);
    let picker = model.model_picker_mut().unwrap();
    picker.handle_key(&key(KeyCode::Up));
    assert_eq!(picker.cursor.cursor(), 1);
    let mut frame = refresh(12);
    frame.payload["models"][1]["efforts"] = json!([{"id":"low","name":"Low"}]);
    frame.payload["models"][1]["name"] = json!("Updated reasoner");
    model.apply(&frame);
    let picker = model.model_picker_mut().unwrap();
    assert_eq!(picker.stage, ModelStage::Reasoning);
    assert_eq!(picker.efforts.len(), 1);
    assert!(
        picker
            .render_lines()
            .iter()
            .any(|row| row.to_string().contains("! high"))
    );
    assert!(picker.handle_key(&key(KeyCode::Enter)).is_none());
    picker.handle_key(&key(KeyCode::Up));
    let apply = picker.handle_key(&key(KeyCode::Enter)).unwrap();
    assert_eq!(apply.reasoning_effort, None);
    assert_eq!(apply.snapshot_id, Some(7));
    assert_eq!(apply.revision, Some(12));
    model.apply(&picker_event(
        json!({"stage":"failed","requestId":apply.request_id,"text":"retry"}),
    ));
    let picker = model.model_picker_mut().unwrap();
    picker.handle_key(&key(KeyCode::Esc));
    assert_eq!(picker.stage, ModelStage::Flat);
    assert_eq!(picker.revision, 12);
    assert_eq!(picker.filter.text(), "reasoner");
    assert_eq!(picker.models[1].name, "Updated reasoner");
}

#[test]
fn image_conflict_defaults_to_return_and_never_selects_a_downgraded_image_model() {
    for choose_other in [false, true] {
        let mut model = TimelineModel::new();
        let mut frame = flat_event();
        frame.payload["models"][0]["capability"] = json!("supported");
        frame.payload["models"][1]["capability"] = json!("unsupported");
        model.apply(&frame);
        let picker = model.model_picker_mut().unwrap();
        picker.handle_key(&key(KeyCode::Down));
        let request = picker.handle_key(&key(KeyCode::Enter)).unwrap();
        model.apply(&picker_event(json!({
            "stage":"image","requestId":request.request_id,
            "provider":"deepseek-official","model":"deepseek-reasoner",
            "capability":"unsupported","drafts":["[Image #1]"],"queued":["q1"]
        })));
        let picker = model.model_picker_mut().unwrap();
        if choose_other {
            picker.handle_key(&key(KeyCode::Right));
        }
        assert!(picker.handle_key(&key(KeyCode::Enter)).is_none());
        assert_eq!(picker.closed, !choose_other);
        if choose_other {
            assert_eq!(picker.visible_models(), [0]);
            let mut changed = refresh(13);
            changed.payload["models"][0]["capability"] = json!("unsupported");
            model.apply(&changed);
            let picker = model.model_picker_mut().unwrap();
            assert_eq!(picker.visible_models(), [0]);
            assert!(picker.handle_key(&key(KeyCode::Enter)).is_none());
        }
    }
}
