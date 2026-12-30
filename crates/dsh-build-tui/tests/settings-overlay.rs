//! `/settings` 浮层（Rust 呈现面） + `/display` 负向契约
//! （design note: `docs/Reference/sessions.md`
//! 的（七）与 Design 的「呈现面（Rust）」段；
//! [test: crates/dsh-build-tui/tests/settings-overlay.rs]）。
//!
//! 钉住的合同（frozen wire contract）：
//! - 控制事件 `settings_picker { fields, revision?, notice? }`：
//!   `fields` 有序 = 展示序；未知 kind 和 `locked` 行可查看值，详情显示
//!   不可编辑状态或锁定原因；非对象载荷不开面板；缺 `fields` → 空表 + 空状态；
//! - 左右更改枚举，Space 和 Enter 切换布尔值。修改即时发起保存。
//!   `/` 和 `i` 聚焦过滤，Tab 和 Shift+Tab 循环切换范围；
//! - Esc 阶梯：浏览态关闭，过滤态清除筛选并回到列表；
//! 打开键 / Ctrl+, / Cmd+,（同一个键开关）：
//!   面板未开时同键发官方 `/settings` 打开；
//! - `config-save` 携带字段、范围和版本。保存失败后显示回读值。
//! - 载荷重推保留模式 / 过滤查询 / 光标（夹取）；
//! - 鼠标与键盘对等：行单击选中、枚举选项单击选中即应用、滚轮只滚视口；
//! - `/display` 负向契约：载荷携带 current.language / startupMode /
//!   sessionStartup 也不再渲染这些行，`display-apply` 不携带三个旧键。

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use serde_json::json;
use xai_ratatui_textarea::TextArea;

use dsh_build_tui::SharedState;
use dsh_build_tui::dto::{PresentationEvent, TuiAction, kind};
use dsh_build_tui::settings_picker::{SettingsHitRow, SettingsPicker};
use dsh_build_tui::tui::{
    TimelineModel, handle_key, handle_settings_picker_key, handle_settings_picker_mouse,
    render_settings_picker_overlay,
};

fn control(kind_str: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(u32::MAX, kind_str, payload).with_control(true)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn line(code: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(code), KeyModifiers::NONE)
}

fn lines_text(lines: &[ratatui::text::Line<'_>]) -> String {
    lines
        .iter()
        .map(|l| l.to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

/// 冻结载荷形态（四个首批字段；label / 选项 label 由 TS 本地化）。
fn payload() -> serde_json::Value {
    json!({
        "fields": [
            { "id": "thinkingCollapsed", "label": "思考默认折叠", "kind": "bool", "value": true },
            { "id": "language", "label": "语言", "kind": "enum", "value": "system",
              "options": [
                  { "id": "system", "label": "跟随系统" },
                  { "id": "zh", "label": "中文" },
                  { "id": "en", "label": "English" }
              ] },
            { "id": "startupMode", "label": "启动屏幕", "kind": "enum", "value": "fullscreen",
              "options": [
                  { "id": "fullscreen", "label": "每次 Fullscreen" },
                  { "id": "minimal", "label": "每次 Minimal" },
                  { "id": "remember", "label": "记住上次" }
              ] },
            { "id": "sessionStartup", "label": "会话启动", "kind": "enum", "value": "claim",
              "options": [
                  { "id": "claim", "label": "认领草稿" },
                  { "id": "new", "label": "每次启动新建" }
              ] }
        ],
        "scopes": ["session", "project", "user"],
        "scope": "user",
        "revision": 1
    })
}

/// 打开浮层：宿主推 `settings_picker`。
fn open_model(payload: serde_json::Value) -> TimelineModel {
    let mut model = TimelineModel::new();
    model.apply(&control(kind::SETTINGS_PICKER, payload));
    assert!(model.settings_picker_open(), "payload opens the overlay");
    model
}

#[path = "support/active_tab.rs"]
mod active_tab;
#[path = "support/auxiliary.rs"]
mod auxiliary;

fn assert_user_scope(frame: &ratatui::buffer::Buffer) {
    for label in ["当前会话", "当前项目", "用户默认"] {
        active_tab::assert_tab(frame, label, label == "用户默认");
    }
}

fn rendered_picker(model: &mut TimelineModel) -> ratatui::buffer::Buffer {
    use dsh_build_tui::terminal::Terminal;
    use ratatui::{backend::TestBackend, layout::Rect};

    let area = Rect::new(0, 0, 100, 28);
    let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
    terminal
        .draw(|frame| render_settings_picker_overlay(frame, model, area))
        .unwrap();
    terminal.backend().buffer().clone()
}

fn panel_text(model: &TimelineModel) -> String {
    lines_text(&model.settings_picker().expect("panel open").render_lines())
}

/// 光标走到某个字段 id（浏览态 `gg` 跳首后下移；上下到端停住，不会环回）。
fn focus_field(model: &mut TimelineModel, id: &str) {
    handle_settings_picker_key(&KeyEvent::new(KeyCode::Home, KeyModifiers::CONTROL), model);
    for _ in 0..32 {
        if model
            .settings_picker()
            .unwrap()
            .selected_field_id()
            .as_deref()
            == Some(id)
        {
            return;
        }
        handle_settings_picker_key(&key(KeyCode::Down), model);
    }
    panic!("cursor never reached {id}");
}


#[test]
fn malformed_payloads_never_open_a_panel_and_empty_fields_render_the_empty_state() {
    // 非对象载荷：不开面板、不 panic。
    let mut model = TimelineModel::new();
    model.apply(&control(kind::SETTINGS_PICKER, json!("nope")));
    assert!(
        !model.settings_picker_open(),
        "non-object payload opens nothing"
    );
    model.apply(&control(kind::SETTINGS_PICKER, json!([1, 2, 3])));
    assert!(!model.settings_picker_open());

    // 缺 fields → 空表：面板打开、空状态、零动作。
    let mut empty = open_model(json!({ "scopes": ["session", "project", "user"] }));
    assert_eq!(empty.settings_picker().unwrap().row_count(), 0);
    let text = panel_text(&empty);
    assert!(
        text.contains("（没有可显示的设置项）"),
        "empty payload renders the empty state: {text}"
    );
    let buffer = rendered_picker(&mut empty);
    assert_user_scope(&buffer);
    assert!(
        handle_settings_picker_key(&key(KeyCode::Char(' ')), &mut empty).is_empty(),
        "空表 Space 零动作"
    );
    assert!(empty.settings_picker_open(), "空表 Space 保留面板");
    assert!(
        handle_settings_picker_key(&key(KeyCode::Enter), &mut empty).is_empty(),
        "空表 Enter 无需写入"
    );
    assert!(empty.settings_picker_open());
    handle_settings_picker_key(&key(KeyCode::Esc), &mut empty);
    assert!(!empty.settings_picker_open());
}

#[test]
fn field_parse_skips_unaddressable_rows_and_degrades_unknown_kinds() {
    let model = open_model(json!({
        "fields": [
            "junk",
            { "label": "没有 id" },
            { "id": "", "label": "空 id" },
            { "id": "known", "label": "已知", "kind": "bool", "value": false },
            { "id": "future", "label": "未来字段", "kind": "future", "value": "x" }
        ],
        "revision": 7
    }));
    let picker = model.settings_picker().unwrap();
    assert_eq!(picker.row_count(), 2, "缺 id / 空 id 的行被跳过");
    assert_eq!(picker.selected_field_id().as_deref(), Some("known"));
    assert_eq!(picker.revision, Some(7));
    let text = panel_text(&model);
    assert!(
        text.lines()
            .any(|row| row.contains("未来字段") && row.trim_end().ends_with("x"))
    );
    assert!(!text.contains("（不可编辑）"), "{text}");
    // 未知类型可查看详情，没有可保存的字段。
    let mut model = model;
    focus_field(&mut model, "future");
    assert!(handle_settings_picker_key(&key(KeyCode::Char(' ')), &mut model).is_empty());
    let details = KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL);
    assert!(handle_settings_picker_key(&details, &mut model).is_empty());
    assert!(panel_text(&model).contains("（不可编辑）"));
    assert!(handle_settings_picker_key(&key(KeyCode::Esc), &mut model).is_empty());
    assert!(handle_settings_picker_key(&key(KeyCode::Enter), &mut model).is_empty());
    assert!(model.settings_picker_open());
    handle_settings_picker_key(&key(KeyCode::Esc), &mut model);
    assert!(!model.settings_picker_open());
}


#[test]
fn panel_renders_one_row_per_field_with_the_focused_marker_and_the_current_scope() {
    let mut model = open_model(payload());
    let picker = model.settings_picker().unwrap();
    assert_eq!(picker.row_count(), 4);
    let lines = picker.render_lines();
    let labels = ["思考默认折叠", "语言", "启动屏幕", "会话启动"];
    let positions: Vec<usize> = labels
        .iter()
        .map(|label| {
            lines
                .iter()
                .position(|line| line.to_string().contains(label))
                .unwrap_or_else(|| panic!("row for {label} missing: {}", lines_text(&lines)))
        })
        .collect();
    let mut sorted = positions.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(
        sorted, positions,
        "每个字段各占一行（载荷序）: {positions:?}"
    );
    // 聚焦行标记（首行）与 Bool 值标签。
    let first = lines[positions[0]].to_string();
    assert!(first.contains("▎"), "focused row carries ▎: {first}");
    assert!(first.contains("开"), "Bool value label: {first}");
    // 枚举行显示当前值（option label 原样渲染）。
    assert!(lines[positions[1]].to_string().contains("跟随系统"));
    // 过滤行常显（Browse 也要看得见过滤态）。
    let text = lines_text(&lines);
    assert!(
        text.contains("搜索设置"),
        "search line always visible: {text}"
    );
    let buffer = rendered_picker(&mut model);
    assert_user_scope(&buffer);
    let rendered: String = buffer.content.iter().map(|cell| cell.symbol()).collect();
    assert!(rendered.contains("Space/Enter"));
    assert!(!rendered.contains("保存到"));
}

#[test]
fn filter_matches_case_insensitively_against_label_and_id_and_commits_with_the_query() {
    let mut model = open_model(payload());
    // `/` 聚焦过滤，输入大写 id 子串（大小写不敏感）。
    assert!(handle_settings_picker_key(&line('/'), &mut model).is_empty());
    for ch in "LANG".chars() {
        assert!(
            handle_settings_picker_key(&line(ch), &mut model).is_empty(),
            "过滤输入被吞掉"
        );
    }
    let picker = model.settings_picker().unwrap();
    assert!(picker.filter_focused());
    assert_eq!(picker.filter.text(), "LANG");
    assert_eq!(picker.row_count(), 1, "大小写不敏感匹配 id");
    assert_eq!(picker.selected_field_id().as_deref(), Some("language"));
    // Backspace 退格（查询仍是 id 前缀 → 仍命中）。
    handle_settings_picker_key(&key(KeyCode::Backspace), &mut model);
    assert_eq!(model.settings_picker().unwrap().filter.text(), "LAN");
    assert_eq!(model.settings_picker().unwrap().row_count(), 1);
    // Enter 提交：回 Browse、查询保留、过滤继续生效。
    assert!(handle_settings_picker_key(&key(KeyCode::Enter), &mut model).is_empty());
    let picker = model.settings_picker().unwrap();
    assert!(!picker.filter_focused());
    assert_eq!(picker.filter.text(), "LAN");
    assert_eq!(picker.row_count(), 1);
    // 空查询时 `/` 后 Esc 的逐层语义另测；这里确认 label 子串同样命中。
    let mut by_label = open_model(payload());
    handle_settings_picker_key(&line('/'), &mut by_label);
    for ch in "启动".chars() {
        handle_settings_picker_key(&line(ch), &mut by_label);
    }
    assert_eq!(
        by_label.settings_picker().unwrap().row_count(),
        2,
        "label 子串命中「启动屏幕」与「会话启动」"
    );
    // 无命中 → 空状态文案。
    for ch in "zzz".chars() {
        handle_settings_picker_key(&line(ch), &mut by_label);
    }
    assert_eq!(by_label.settings_picker().unwrap().row_count(), 0);
    let text = panel_text(&by_label);
    assert!(
        text.contains("（没有匹配的设置项）"),
        "empty filter state: {text}"
    );
    assert!(by_label.settings_picker_open(), "空过滤不关面板");
}


#[test]
fn browse_navigation_moves_over_visible_rows_with_arrows_and_ctrl_home_end() {
    let mut model = open_model(payload());
    let ids = |model: &TimelineModel| model.settings_picker().unwrap().selected_field_id();
    assert_eq!(ids(&model).as_deref(), Some("thinkingCollapsed"));
    handle_settings_picker_key(&key(KeyCode::Down), &mut model);
    assert_eq!(ids(&model).as_deref(), Some("language"));
    handle_settings_picker_key(&key(KeyCode::Up), &mut model);
    assert_eq!(ids(&model).as_deref(), Some("thinkingCollapsed"));
    handle_settings_picker_key(&key(KeyCode::Up), &mut model);
    assert_eq!(
        ids(&model).as_deref(),
        Some("thinkingCollapsed"),
        "Up 到端停住（不环回）"
    );
    // 浏览态 `G` 跳末行、`gg` 跳首行。
    handle_settings_picker_key(
        &KeyEvent::new(KeyCode::End, KeyModifiers::CONTROL),
        &mut model,
    );
    assert_eq!(
        ids(&model).as_deref(),
        Some("sessionStartup"),
        "Ctrl+End 跳末行"
    );
    handle_settings_picker_key(&key(KeyCode::Down), &mut model);
    assert_eq!(
        ids(&model).as_deref(),
        Some("sessionStartup"),
        "Down 到端停住（不环回）"
    );
    handle_settings_picker_key(
        &KeyEvent::new(KeyCode::Home, KeyModifiers::CONTROL),
        &mut model,
    );
    assert_eq!(
        ids(&model).as_deref(),
        Some("thinkingCollapsed"),
        "Ctrl+Home 跳首行"
    );
}

#[test]
fn esc_backs_out_of_search_before_closing_the_clean_panel() {
    let mut model = open_model(payload());
    handle_settings_picker_key(&line('/'), &mut model);
    handle_settings_picker_key(&line('a'), &mut model);
    assert!(model.settings_picker().unwrap().filter_focused());
    assert!(handle_settings_picker_key(&key(KeyCode::Esc), &mut model).is_empty());
    assert!(!model.settings_picker().unwrap().filter_focused());
    assert!(model.settings_picker().unwrap().filter.is_empty());
    handle_settings_picker_key(&key(KeyCode::Esc), &mut model);
    assert!(!model.settings_picker_open());
}

#[test]
fn f2_and_ctrl_comma_toggle_the_panel_open_via_official_command() {
    // Ctrl+, 是打开键（同一个键开关的另一半）——
    // 面板未开时发官方 `/settings` 命令（无第二命令路径）。
    let shared = SharedState::new();
    let mut textarea = TextArea::new();
    let mut model = TimelineModel::new();

    handle_key(
        &KeyEvent::new(KeyCode::F(2), KeyModifiers::NONE),
        &shared,
        &mut textarea,
        &mut model,
    );
    let submitted = shared.sink.lock().unwrap().drain();
    assert_eq!(submitted.len(), 1, "F2 打开臂发一个 action");
    assert_eq!(submitted[0].r#type, "command-submit");
    assert_eq!(submitted[0].line.as_deref(), Some("/settings"));

    // Ctrl+, 同键（Grok is_close_key 的另一个 chord）。
    handle_key(
        &KeyEvent::new(KeyCode::Char(','), KeyModifiers::CONTROL),
        &shared,
        &mut textarea,
        &mut model,
    );
    let submitted = shared.sink.lock().unwrap().drain();
    assert_eq!(submitted.len(), 1);
    assert_eq!(submitted[0].line.as_deref(), Some("/settings"));

    // 阻塞卡不让位：approval pending（卡片在前、未 park）时 不开设置面
    // `card_keyboard` 为真，卡片臂在打开臂之前吞掉全部键（此前
    // 注释声称钉住但没有断言，这里补上真实断言）。
    {
        let shared = SharedState::new();
        let mut textarea = TextArea::new();
        let mut model = TimelineModel::new();
        // approval_request 是 durable 事件（fold 产出卡片 mutation）——按
        // 普通 ev 注入。
        model.apply(
            &PresentationEvent::new(
                1,
                kind::APPROVAL_REQUEST,
                json!({"requestId":"ap-test","revision":1, "toolName": "bash", "callId": "c-9" }),
            )
            .with_control(true),
        );
        assert!(
            model.card_keyboard(),
            "审批卡 pending（未 park），卡片持有键盘"
        );
        handle_key(
            &KeyEvent::new(KeyCode::F(2), KeyModifiers::NONE),
            &shared,
            &mut textarea,
            &mut model,
        );
        let submitted = shared.sink.lock().unwrap().drain();
        assert!(
            submitted.is_empty(),
            "审批卡 pending 时 F2 不开设置面（卡片臂优先），零 action"
        );
        assert!(!model.settings_picker_open(), "设置面未被打开");
    }

    // 面板打开时同一批键走 stage-1 截获臂关闭（toggle 闭环）—— 状态机级
    // 验证见 settings_picker::tests::close_keys_win_in_every_mode。
}


#[test]
fn repush_replaces_values_and_preserves_mode_query_and_clamped_cursor() {
    let mut model = open_model(payload());
    // 过滤 + 提交 + 光标落在第二行。
    handle_settings_picker_key(&line('/'), &mut model);
    for ch in "启动".chars() {
        handle_settings_picker_key(&line(ch), &mut model);
    }
    handle_settings_picker_key(&key(KeyCode::Enter), &mut model);
    handle_settings_picker_key(&key(KeyCode::Down), &mut model);
    assert_eq!(
        model
            .settings_picker()
            .unwrap()
            .selected_field_id()
            .as_deref(),
        Some("sessionStartup")
    );
    // 宿主重推：值变了（language system → zh）、revision +1、字段表缩短到 1 行。
    let mut repush = payload();
    repush["fields"] = json!([
        { "id": "sessionStartup", "label": "会话启动", "kind": "enum", "value": "new",
          "options": [
              { "id": "claim", "label": "认领草稿" },
              { "id": "new", "label": "每次启动新建" }
          ] }
    ]);
    repush["revision"] = json!(2);
    model.apply(&control(kind::SETTINGS_PICKER, repush));
    let picker = model.settings_picker().unwrap();
    assert!(model.settings_picker_open(), "重推不关面板");
    assert_eq!(picker.filter.text(), "启动", "过滤查询保留");
    assert!(!picker.filter_focused(), "模式（Browse 提交态）保留");
    assert_eq!(picker.revision, Some(2), "revision 换成新值");
    assert_eq!(picker.row_count(), 1);
    assert_eq!(picker.cursor.cursor(), 0, "光标夹回可见行数内");
    assert_eq!(
        picker.selected_field_id().as_deref(),
        Some("sessionStartup")
    );
    assert_eq!(
        picker.fields[0].value, "new",
        "值面 = 宿主重推的新 effective 值"
    );
    let text = panel_text(&model);
    assert!(text.contains("每次启动新建"), "新值渲染: {text}");

    let mut model = open_model(payload());
    focus_field(&mut model, "language");
    handle_settings_picker_key(&key(KeyCode::Right), &mut model);
    let mut reordered = payload();
    reordered["fields"] = json!([
        { "id": "language", "label": "语言", "kind": "enum", "value": "en",
          "options": [{ "id": "en", "label": "English" }, { "id": "zh", "label": "中文" }] },
        { "id": "thinkingCollapsed", "label": "思考默认折叠", "kind": "bool", "value": false }
    ]);
    model.apply(&control(kind::SETTINGS_PICKER, reordered.clone()));
    assert_eq!(
        model
            .settings_picker()
            .unwrap()
            .selected_field_id()
            .as_deref(),
        Some("language")
    );
    assert!(
        panel_text(&model)
            .lines()
            .any(|row| row.contains("语言") && row.contains("中文"))
    );
    reordered["fields"][0]["options"] = json!([{ "id": "en", "label": "English" }]);
    model.apply(&control(kind::SETTINGS_PICKER, reordered));
    assert!(handle_settings_picker_key(&key(KeyCode::Enter), &mut model).is_empty());
}

#[test]
fn page_selection_survives_repushes_and_reopening() {
    let mut model = open_model(payload());
    let mut repush = payload();
    repush["scope"] = json!("project");
    repush["revision"] = json!(2);
    model.apply(&control(kind::SETTINGS_PICKER, repush));
    assert_eq!(model.settings_picker().unwrap().scope(), "user");
    handle_settings_picker_key(&key(KeyCode::BackTab), &mut model);
    model.apply(&control(kind::SETTINGS_PICKER, payload()));
    assert_eq!(model.settings_picker().unwrap().scope(), "project");
    handle_settings_picker_key(&key(KeyCode::Esc), &mut model);
    model.apply(&control(kind::SETTINGS_PICKER, payload()));
    assert_eq!(model.settings_picker().unwrap().scope(), "project");
}


mod frame {
    use std::io::{self, Write};

    use dsh_build_tui::terminal::Terminal;
    use ratatui::backend::{Backend, ClearType, WindowSize};
    use ratatui::buffer::{Buffer, Cell};
    use ratatui::layout::{Position, Rect, Size};
    use ratatui::{TerminalOptions, Viewport};

    #[derive(Default)]
    pub struct FrameBackend {
        buf: Buffer,
    }

    impl FrameBackend {
        pub fn new(width: u16, height: u16) -> Self {
            Self {
                buf: Buffer::empty(Rect::new(0, 0, width, height)),
            }
        }

        /// 整屏符号流（CJK 宽字符的续行格是空符号，拼接后即原串）。
        pub fn text(&self) -> String {
            let mut out = String::new();
            for y in 0..self.buf.area.height {
                for x in 0..self.buf.area.width {
                    out.push_str(self.buf[(x, y)].symbol());
                }
                out.push('\n');
            }
            out
        }
    }

    #[cfg(feature = "scrolling-regions")]
    fn scroll_region(
        buf: &mut ratatui::buffer::Buffer,
        region: std::ops::Range<u16>,
        n: u16,
        down: bool,
    ) {
        let width = buf.area.width as usize;
        let start = (width * region.start.min(buf.area.height) as usize).min(buf.content.len());
        let end = (width * region.end.min(buf.area.height) as usize).min(buf.content.len());
        let cells = width * n as usize;
        if end <= start {
            return;
        }
        if cells >= end - start {
            for cell in &mut buf.content[start..end] {
                *cell = ratatui::buffer::Cell::default();
            }
        } else if down {
            buf.content[start..end].rotate_right(cells);
            for cell in &mut buf.content[start..start + cells] {
                *cell = ratatui::buffer::Cell::default();
            }
        } else {
            buf.content[start..end].rotate_left(cells);
            for cell in &mut buf.content[end - cells..end] {
                *cell = ratatui::buffer::Cell::default();
            }
        }
    }

    impl Backend for FrameBackend {
        type Error = std::io::Error;

        #[cfg(feature = "scrolling-regions")]
        fn scroll_region_up(
            &mut self,
            region: std::ops::Range<u16>,
            n: u16,
        ) -> std::io::Result<()> {
            scroll_region(&mut self.buf, region, n, false);
            Ok(())
        }

        #[cfg(feature = "scrolling-regions")]
        fn scroll_region_down(
            &mut self,
            region: std::ops::Range<u16>,
            n: u16,
        ) -> std::io::Result<()> {
            scroll_region(&mut self.buf, region, n, true);
            Ok(())
        }
        fn draw<'a, I>(&mut self, content: I) -> io::Result<()>
        where
            I: Iterator<Item = (u16, u16, &'a Cell)>,
        {
            for (x, y, cell) in content {
                if x < self.buf.area.width && y < self.buf.area.height {
                    self.buf[(x, y)] = cell.clone();
                }
            }
            Ok(())
        }
        fn hide_cursor(&mut self) -> io::Result<()> {
            Ok(())
        }
        fn show_cursor(&mut self) -> io::Result<()> {
            Ok(())
        }
        fn get_cursor_position(&mut self) -> io::Result<Position> {
            Ok(Position::ORIGIN)
        }
        fn set_cursor_position<P: Into<Position>>(&mut self, _position: P) -> io::Result<()> {
            Ok(())
        }
        fn clear(&mut self) -> io::Result<()> {
            Ok(())
        }
        fn clear_region(&mut self, _clear_type: ClearType) -> io::Result<()> {
            Ok(())
        }
        fn size(&self) -> io::Result<Size> {
            Ok(Size::new(self.buf.area.width, self.buf.area.height))
        }
        fn window_size(&mut self) -> io::Result<WindowSize> {
            Ok(WindowSize {
                columns_rows: Size::new(self.buf.area.width, self.buf.area.height),
                pixels: Size::new(0, 0),
            })
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Write for FrameBackend {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    pub fn terminal(width: u16, height: u16) -> Terminal<FrameBackend> {
        Terminal::with_options(
            FrameBackend::new(width, height),
            TerminalOptions {
                viewport: Viewport::Fullscreen,
            },
        )
        .expect("terminal")
    }
}

/// 渲染一帧（130×40，探针同尺寸），返回整屏符号流；命中几何同时写入 model。
fn render(model: &mut TimelineModel) -> String {
    use dsh_build_tui::tui::render_frame;
    use xai_ratatui_textarea::{TextArea, TextAreaState};

    let mut terminal = frame::terminal(130, 40);
    let mut textarea = TextArea::new();
    let mut textarea_state = TextAreaState::default();
    render_frame(
        &mut terminal,
        model,
        &mut textarea,
        &mut textarea_state,
        true,
    )
    .expect("frame ok");
    terminal.backend().text()
}

fn mouse_click(column: u16, row: u16) -> MouseEvent {
    MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column,
        row,
        modifiers: KeyModifiers::NONE,
    }
}

#[test]
fn whole_frame_render_shows_the_panel_title_and_every_field_label() {
    let mut model = open_model(payload());
    let rendered = render(&mut model);
    // CJK 宽字符续行格留空格 —— 去空白后断言内容（仓库既有做法）。
    let flat: String = rendered.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        flat.contains("╭设置"),
        "panel title on the rendered frame: {flat}"
    );
    for label in ["思考默认折叠", "语言", "启动屏幕", "会话启动"] {
        assert!(flat.contains(label), "field label on the frame: {label}");
    }
    assert!(
        flat.contains("用户默认") && flat.contains("当前项目") && flat.contains("当前会话"),
        "scope segment on the frame: {flat}"
    );
    let buffer = rendered_picker(&mut model);
    assert_user_scope(&buffer);
    // 每个 label 仍各占一行（帧行级断言，130×40 不折行）。
    // 行级断言同样先去空白：宽字符续行格在 buffer 里是空格（"思 考 默 认…"）。
    let rows: Vec<String> = rendered
        .lines()
        .map(|row| row.chars().filter(|c| !c.is_whitespace()).collect())
        .collect();
    let row_of = |label: &str| {
        rows.iter()
            .position(|row| row.contains(label))
            .unwrap_or_else(|| panic!("row for {label} missing"))
    };
    let mut positions = vec![
        row_of("思考默认折叠"),
        row_of("语言"),
        row_of("启动屏幕"),
        row_of("会话启动"),
    ];
    let unique = positions.len();
    positions.sort_unstable();
    positions.dedup();
    assert_eq!(positions.len(), unique, "四个字段各占独立行");
}

#[test]
fn minimal_mode_renders_the_same_panel_and_geometry() {
    // Fullscreen 和 Minimal 读取同一份 FormSheet 几何。Minimal 也应绘制
    // 面板，并发布实际绘制的点击区域。
    let mut model = open_model(payload());
    model.apply(&control(kind::SCREEN_MODE, json!({ "mode": "minimal" })));
    let rendered = render(&mut model);
    let flat: String = rendered.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        flat.contains("╭设置"),
        "panel renders in minimal too: {flat}"
    );
    assert!(
        flat.contains("思考默认折叠") && flat.contains("会话启动"),
        "{flat}"
    );
    let hit = model
        .settings_picker_hit()
        .cloned()
        .expect("hit geometry in minimal");
    assert!(
        hit.rows
            .iter()
            .any(|row| matches!(row, SettingsHitRow::Field(_))),
        "field rows stay clickable in minimal"
    );
}

#[test]
fn mouse_uses_the_rendered_arrows_to_save_immediately() {
    let mut model = open_model(payload());
    let _ = render(&mut model);
    let hit = model.settings_picker_hit().unwrap();
    let row = hit
        .rows
        .iter()
        .position(|row| *row == SettingsHitRow::Field(1))
        .unwrap();
    let right = hit.arrows[row][1];
    assert!(!right.is_empty());
    let save = handle_settings_picker_mouse(&mouse_click(right.x, right.y), &mut model)
        .pop()
        .unwrap();
    assert_eq!(
        model
            .settings_picker()
            .unwrap()
            .selected_field_id()
            .as_deref(),
        Some("language")
    );
    assert!(
        panel_text(&model)
            .lines()
            .any(|line| line.contains("语言") && line.contains("中文"))
    );
    assert_eq!(
        save.values.unwrap()["user"]["fields"]["language"]["desired"],
        "zh"
    );
}


#[test]
fn scoped_values_are_saved_with_an_independent_explicit_baseline() {
    let mut scoped = payload();
    scoped["fields"][1]["scopeValues"] = json!({
        "user": { "value": "en", "explicit": "en" },
        "project": { "value": "zh", "explicit": null, "inherited": true }
    });
    let mut model = open_model(scoped);
    focus_field(&mut model, "language");
    assert!(
        panel_text(&model)
            .lines()
            .any(|row| row.contains("语言") && row.contains("English"))
    );
    handle_settings_picker_key(&key(KeyCode::BackTab), &mut model);
    assert!(
        panel_text(&model)
            .lines()
            .any(|row| row.contains("语言") && row.contains("中文"))
    );
    let save = handle_settings_picker_key(&key(KeyCode::Right), &mut model)
        .pop()
        .unwrap();
    assert!(save.values.as_ref().unwrap().contains_key("project"));
    let fields = save.values.unwrap();
    assert_eq!(fields["project"]["fields"]["language"]["desired"], "en");
    assert_eq!(
        fields["project"]["fields"]["language"]["base"],
        serde_json::Value::Null
    );
}

#[test]
fn rejected_edit_displays_the_latest_projection_and_a_reason() {
    let mut model = open_model(payload());
    focus_field(&mut model, "language");
    let action = handle_settings_picker_key(&key(KeyCode::Right), &mut model)
        .pop()
        .unwrap();
    let mut receipt = payload();
    receipt["revision"] = json!(2);
    receipt["projection"] = json!(true);
    model.apply(&control(kind::CONFIG_SAVE_RESULT, json!({"requestId": action.request_id, "sessionId": action.session_id, "generation": action.generation, "saved": {}, "text": "修订冲突", "outcome": "error"})));
    receipt["fields"][1]["value"] = json!("en");
    model.apply(&control(kind::SETTINGS_PICKER, receipt));
    let picker = model.settings_picker().unwrap();
    assert_eq!(picker.revision, Some(2));
    assert_eq!(picker.fields[1].value, "en");
    assert!(
        panel_text(&model)
            .lines()
            .any(|line| line.contains("语言") && line.contains("English"))
    );
    let text = render(&mut model);
    assert!(text.replace(' ', "").contains("修订冲突"), "{text}");
    assert!(model.settings_picker_open());
    handle_settings_picker_key(&key(KeyCode::Esc), &mut model);
    assert!(!model.settings_picker_open());
}

#[test]
fn consecutive_keys_send_both_edits_before_receipts_and_preview_through_reopen() {
    let mut model = open_model(payload());
    focus_field(&mut model, "language");
    let first = handle_settings_picker_key(&key(KeyCode::Right), &mut model)
        .pop()
        .unwrap();
    let next = handle_settings_picker_key(&key(KeyCode::Right), &mut model)
        .pop()
        .unwrap();
    let values = &next.values.as_ref().unwrap()["user"];
    assert_eq!(values["pendingFrom"], 1);
    assert_eq!(
        values["fields"]["language"]["base"],
        first.values.unwrap()["user"]["fields"]["language"]["base"]
    );
    assert_eq!(values["fields"]["language"]["desired"], "en");
    handle_settings_picker_key(&key(KeyCode::Esc), &mut model);
    model.apply(&control(kind::SETTINGS_PICKER, payload()));
    for mut stale in [
        json!({"sessionId":"other-session", "generation":next.generation}),
        json!({"sessionId":next.session_id, "generation":42}),
    ] {
        stale["requestId"] = json!(next.request_id);
        model.apply(&control(kind::CONFIG_SAVE_RESULT, stale));
        assert!(panel_text(&model).contains("English"));
    }
    model.apply(&control(
        kind::CONFIG_SAVE_RESULT,
        json!({"requestId":first.request_id, "sessionId": first.session_id, "generation": first.generation}),
    ));
    assert!(panel_text(&model).contains("English"));
    let mut updated = payload();
    updated["projection"] = json!(true);
    updated["fields"][1]["value"] = json!("en");
    model.apply(&control(kind::SETTINGS_PICKER, updated));
    model.apply(&control(
        kind::CONFIG_SAVE_RESULT,
        json!({"requestId":next.request_id, "sessionId": next.session_id, "generation": next.generation}),
    ));
    assert_eq!(model.settings_picker().unwrap().fields[1].value, "en");
}

#[test]
fn settings_save_serializes_explicit_baselines_and_typed_targets() {
    let fields = json!({"fields": {
        "presentEnabled": {"base": true, "desired": false},
        "language": {"base": null, "desired": "zh"}
    }});
    let action = TuiAction::config_save("settings", [("user".into(), fields.clone())].into());
    let encoded = serde_json::to_value(action).unwrap();
    assert_eq!(encoded["type"], "config-save");
    assert_eq!(encoded["scope"], "settings");
    assert!(encoded["revision"].is_null());
    assert_eq!(encoded["values"], json!({"user":fields}));
}

#[test]
fn display_picker_payload_with_retired_rows_renders_none_of_them() {
    // 负向契约：payload 仍带 current.language / startupMode / sessionStartup
    // （旧二进制/旧宿主），Rust 也绝不渲染这些行 —— 它们归 /settings。
    let mut model = TimelineModel::new();
    model.apply(&control(
        kind::DISPLAY_PICKER,
        json!({
            "catalog": { "groups": [ { "id": "core", "label": "核心", "items": [
                { "id": "user", "label": "用户消息", "locked": true },
                { "id": "thinking", "label": "思考" }
            ] } ] },
            "current": { "preset": "default", "items": { "user": true },
                "language": "zh", "startupMode": "fullscreen", "sessionStartup": "claim" },
            "scopes": ["session", "project", "user"],
            "languages": ["system", "zh", "en"],
            "startupModes": ["fullscreen", "minimal", "remember"],
            "sessionStartups": ["claim", "new"]
        }),
    ));
    assert!(model.config_picker_open());
    let text = render(&mut model).replace(char::is_whitespace, "");
    for retired in [
        "语言",
        "启动模式",
        "会话启动",
        "跟随系统",
        "每次 Fullscreen",
        "认领草稿",
    ] {
        assert!(
            !text.contains(retired),
            "`/display` 不再渲染已迁移的行: {retired}\n{text}"
        );
    }
    assert!(
        text.contains("显示预设")
            && text.contains("◂")
            && text.contains("默认")
            && text.contains("▸")
            && text.contains("思考"),
        "the preset and editable items are visible: {text}"
    );
}

#[test]
fn display_apply_json_carries_no_retired_setting_keys() {
    let mut model = TimelineModel::new();
    model.apply(&control(
        kind::DISPLAY_PICKER,
        json!({
            "catalog":{"groups":[{"id":"core","items":[{"id":"thinking", "label":"Thinking"}]}]},
            "current":{"preset":"default","items":{"thinking":true}},
        }),
    ));
    let action = dsh_build_tui::tui::handle_config_picker_key(&key(KeyCode::Right), &mut model)
        .pop()
        .unwrap();
    let encoded = serde_json::to_value(action).unwrap();
    assert_eq!(encoded["type"], "config-save");
    for retired in ["language", "startupMode", "sessionStartup"] {
        assert!(
            encoded.get(retired).is_none(),
            "display-apply JSON 不含 `{retired}`: {encoded}"
        );
    }
    // 直接构造也不再提供该 helper 链（编译期契约：display_apply 只有三参）。
    let picker = SettingsPicker::from_payload(&payload()).expect("settings payload still parses");
    assert_eq!(picker.row_count(), 4);
}
