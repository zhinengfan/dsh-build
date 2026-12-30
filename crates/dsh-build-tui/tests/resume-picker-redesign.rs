//! `/resume` 面板重设计：Rust 侧的载荷排序、滤镜栏、行内容与动作面。
//!
//! 钉住的合同（用户批准）：
//! - `allowNewSession` 退役 —— 行数 = 载荷行数，永不渲染/合成「新建会话」行；
//! - 载荷序 = 展示序，**打开期间冻结**（重推只更新行内容，不重排）；排序权属
//!   TS（手动置顶在前、其余按子树内最新消息活动时间）；
//! - 行默认简洁：消息活动时间 + 标题 + 树 + `▶◆!?` 状态字形 + 身份标记
//!   （草稿/已归档/置顶，dim）；完整 id/路径/时间在 `Ctrl+O` 详情里；
//! - 顶部只有标题「恢复会话」（版本行与重复 prompt 已删）；搜索独立一行；
//!   三组滤镜（位置/归档/条件）可组合；所有键位指导集中在底栏；
//! - 两次 `Ctrl+X` 确认归档 → `resume-archive`（浮层保持打开）；其它键取消；
//!   草稿/已归档/当前行本地拒绝并说明原因；
//! - Enter 永远携带非空 `sessionId`（空可见表零动作 + 空状态指向 `/new`）；
//! - 操作结果保留列表位置并用独立反馈层展示。
//!
//! 起 `/display` 的 `sessionStartup` 行迁到 `/settings`（本文件只留 `/resume`
//! 面；`/display` 负向契约见 `batch4_minimal_replay.rs`）。

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use serde_json::json;

use dsh_build_tui::dto::{PresentationEvent, TuiAction, kind};
use dsh_build_tui::tui::{TimelineModel, handle_resume_picker_key};

#[path = "support/active_tab.rs"]
mod active_tab;

fn control(kind_str: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(u32::MAX, kind_str, payload).with_control(true)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn ctrl(code: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(code), KeyModifiers::CONTROL)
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

/// 打开浮层：宿主推 `resume_picker`（载荷无 `allowNewSession`）。
fn open_model(payload: serde_json::Value) -> TimelineModel {
    let mut model = TimelineModel::new();
    model.apply(&control(kind::RESUME_PICKER, payload));
    assert!(model.resume_picker_open(), "payload opens the overlay");
    model
}

/// 一行载荷：id + 标题（默认行只显示标题）+ 可选 draft/archived。
fn row(id: &str, draft: bool, archived: bool) -> serde_json::Value {
    json!({
        "sessionId": id,
        "title": format!("会话 {id}"),
        "draft": draft,
        "archived": archived
    })
}


#[test]
fn payload_without_allow_new_session_has_no_synthetic_new_row() {
    let model = open_model(json!({
        "sessions": [row("s-1", false, false), row("s-2", false, false)],
        "allowNewSession": true,
        "prompt": "选择要恢复的会话"
    }));
    let picker = model.resume_picker().unwrap();
    assert_eq!(picker.row_count(), picker.sessions.len(), "行数 = 载荷行数");
    assert_eq!(picker.row_count(), 2);
    let text = lines_text(&picker.render_lines());
    assert!(!text.contains("新建会话"), "no new-session row: {text}");
    assert!(
        !text.contains("选择要恢复的会话"),
        "载荷 prompt 不再渲染（去掉重复标题）: {text}"
    );
    assert_eq!(picker.selected_session_id().as_deref(), Some("s-1"));
}


#[test]
fn draft_tag_and_accent_plus_payload_order_are_rendered() {
    let model = open_model(json!({
        "currentSessionId": "s-draft",
        "sessions": [row("s-draft", true, false), row("s-real", false, false)]
    }));
    let picker = model.resume_picker().unwrap();
    let lines = picker.render_lines();
    let text = lines_text(&lines);
    assert!(text.contains("草稿"), "draft tag rendered: {text}");
    let draft_at = text.find("会话 s-draft").unwrap();
    let real_at = text.find("会话 s-real").unwrap();
    assert!(draft_at < real_at, "载荷序原样（Rust 不重排）: {text}");
    let draft_line = lines
        .iter()
        .find(|l| l.to_string().contains("会话 s-draft"))
        .expect("draft row line");
    let draft_text = draft_line.to_string();
    assert!(
        draft_text.contains("会话 s-draft [草稿]"),
        "draft tag follows the title: {draft_text}"
    );
    let tag = draft_line
        .spans
        .iter()
        .find(|span| span.content.trim() == "[草稿]")
        .expect("draft tag span exists");
    let accent = dsh_build_tui::theme::palette().accent_model;
    let expected = if draft_line.style.bg == Some(dsh_build_tui::theme::selection_row_bg()) {
        dsh_build_tui::theme::selection_fg(Some(accent))
    } else {
        accent
    };
    assert_eq!(
        tag.style.fg,
        Some(expected),
        "draft identity carries the accent colour"
    );
}

#[test]
fn archived_rows_live_on_the_archived_view() {
    let mut model = open_model(json!({
        "sessions": [row("s-1", false, false), row("s-arch", false, true)]
    }));
    assert_eq!(model.resume_picker().unwrap().row_count(), 1);
    let text = lines_text(&model.resume_picker().unwrap().render_lines());
    assert!(!text.contains("会话 s-arch"), "archived row hidden: {text}");

    // `a` 到已归档视图：归档行显形（身份标记 + dim），普通行隐去。
    assert!(handle_resume_picker_key(&key(KeyCode::Tab), &mut model).is_empty());
    let picker = model.resume_picker().unwrap();
    assert_eq!(picker.row_count(), 1, "已归档视图只剩归档行");
    let lines = picker.render_lines();
    let text = lines_text(&lines);
    assert!(
        text.contains("[已归档]") && text.contains("会话 s-arch") && !text.contains("会话 s-1"),
        "{text}"
    );
    let archived_line = lines
        .iter()
        .find(|l| l.to_string().contains("会话 s-arch"))
        .expect("archived row line");
    let tag = archived_line
        .spans
        .iter()
        .find(|span| span.content.trim() == "[已归档]")
        .expect("archived tag span exists");
    assert_eq!(
        tag.style.fg,
        Some(dsh_build_tui::theme::selection_secondary_fg()),
        "archived identity uses the readable selected secondary"
    );
    if dsh_build_tui::theme::color_support() == dsh_build_tui::theme::ColorSupport::Mono {
        use ratatui::style::Modifier;
        // Both colors are Reset. Only the row content should be in inverse video.
        let effective =
            |span: &ratatui::text::Span<'_>| archived_line.style.patch(span.style).add_modifier;
        assert!(effective(tag).contains(Modifier::REVERSED));
        assert!(!effective(&archived_line.spans[0]).contains(Modifier::REVERSED));
    } else {
        assert_ne!(
            tag.style.fg,
            Some(dsh_build_tui::theme::selection_row_bg()),
            "archived identity never collapses into the focus band"
        );
    }

    // BackTab returns to All, which excludes archived rows.
    handle_resume_picker_key(&key(KeyCode::BackTab), &mut model);
    assert_eq!(model.resume_picker().unwrap().row_count(), 1);
    assert!(!lines_text(&model.resume_picker().unwrap().render_lines()).contains("会话 s-arch"));
}

#[test]
fn header_displays_four_capsules_with_current_selection() {
    let mut model = open_model(scope_payload());
    for selected in ["当前项目", "当前工作树", "全部", "已归档"] {
        let frame = render_panel_buffer(&mut model, 80, 24);
        let header = frame
            .content
            .chunks(80)
            .map(|row| {
                row.iter()
                    .map(|cell| cell.symbol())
                    .collect::<String>()
                    .split_whitespace()
                    .collect::<String>()
            })
            .find(|line| line.contains("当前工作树"))
            .unwrap();
        for label in ["当前项目", "当前工作树", "全部", "已归档"] {
            assert!(header.contains(label), "{header}");
            active_tab::assert_tab(&frame, label, label == selected);
        }
        handle_resume_picker_key(&key(KeyCode::Tab), &mut model);
    }
}

#[test]
fn filter_switch_selects_the_first_row_when_the_selection_is_filtered_out() {
    let mut model = open_model(json!({
        "sessions": [
            row("d-1", true, false),
            row("d-2", true, false),
            row("s-real", false, false)
        ]
    }));
    let picker = model.resume_picker_mut().unwrap();
    assert_eq!(picker.row_count(), 1);
    assert_eq!(picker.selected_session_id().as_deref(), Some("s-real"));

    // 用户主动只看草稿：s-real 不在结果里 → 选**结果第一条**并从头显示
    // （合同：用户换档时「就近夹取」不是规则，那会把选择留在
    // 半屏处的无关行）。
    handle_resume_picker_key(
        &KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL),
        &mut model,
    );
    let picker = model.resume_picker().unwrap();
    assert_eq!(picker.row_count(), 2, "草稿条件只留下草稿行");
    assert_eq!(picker.cursor, 0, "换档后选结果第一条");
    assert_eq!(picker.selected_session_id().as_deref(), Some("d-1"));
    let text = lines_text(&picker.render_lines());
    assert!(!text.contains("会话 s-real"), "{text}");
    handle_resume_picker_key(
        &KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL),
        &mut model,
    );
    let picker = model.resume_picker().unwrap();
    assert_eq!(picker.row_count(), 1);
    assert_eq!(picker.selected_session_id().as_deref(), Some("s-real"));
}

#[test]
fn a_filter_without_rows_clamps_cursor_to_zero_without_panicking() {
    let mut model = open_model(json!({ "sessions": [row("d-1", true, false)] }));
    assert_eq!(model.resume_picker().unwrap().row_count(), 0);
    handle_resume_picker_key(&ctrl('d'), &mut model);
    assert_eq!(model.resume_picker().unwrap().row_count(), 1);
    handle_resume_picker_key(&key(KeyCode::Tab), &mut model); // 已归档视图：空
    let picker = model.resume_picker().unwrap();
    assert_eq!(picker.row_count(), 0);
    assert_eq!(picker.cursor, 0);
    assert!(picker.selected_session_id().is_none());
    assert!(handle_resume_picker_key(&key(KeyCode::Enter), &mut model).is_empty());
    assert!(
        handle_resume_picker_key(
            &KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL),
            &mut model
        )
        .is_empty()
    );
    assert!(handle_resume_picker_key(&key(KeyCode::Down), &mut model).is_empty());
    assert!(model.resume_picker_open(), "浮层仍在");
}


#[test]
fn empty_visible_list_renders_the_new_session_hint_and_enter_does_nothing() {
    let mut model = open_model(json!({ "sessions": [row("s-arch", false, true)] }));
    let text = lines_text(&model.resume_picker().unwrap().render_lines());
    assert!(
        text.contains("没有可恢复的会话") && text.contains("/new"),
        "empty state points at /new: {text}"
    );
    assert!(handle_resume_picker_key(&key(KeyCode::Enter), &mut model).is_empty());
    assert!(model.resume_picker_open(), "零动作不关浮层");
}


#[test]
fn enter_emits_resume_apply_with_a_non_empty_session_id() {
    let mut model = open_model(json!({
        "sessions": [row("s-1", false, false), row("s-2", false, false)]
    }));
    handle_resume_picker_key(&key(KeyCode::Down), &mut model);
    let action = handle_resume_picker_key(&key(KeyCode::Enter), &mut model)
        .pop()
        .expect("Enter emits resume-apply");
    assert_eq!(action.r#type, "resume-apply");
    assert_eq!(action.session_id.as_deref(), Some("s-2"));
    let encoded = serde_json::to_value(&action).unwrap();
    assert_eq!(encoded["type"], "resume-apply");
    assert_eq!(encoded["sessionId"], "s-2");
    assert!(!model.resume_picker_open(), "确认后浮层关闭（切换走宿主）");
}


#[test]
fn second_ctrl_x_emits_resume_archive_and_keeps_the_modal_open() {
    let mut model = open_model(json!({
        "sessions": [row("s-1", false, false), row("s-2", false, false)]
    }));
    handle_resume_picker_key(&key(KeyCode::Down), &mut model);
    assert!(
        handle_resume_picker_key(
            &KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL),
            &mut model
        )
        .is_empty(),
        "`x` 只进入确认态，不发动作"
    );
    let text = lines_text(&model.resume_picker().unwrap().render_lines());
    assert!(
        text.contains("再按 Ctrl+X 归档") && text.contains("Esc"),
        "confirm hint: {text}"
    );
    let action = handle_resume_picker_key(&ctrl('x'), &mut model)
        .pop()
        .expect("Ctrl+X confirms");
    assert_eq!(action.r#type, "resume-archive");
    assert_eq!(action.session_id.as_deref(), Some("s-2"), "携带所选行 id");
    assert!(model.resume_picker_open(), "归档后浮层保持打开");
    let text = lines_text(&model.resume_picker().unwrap().render_lines());
    assert!(!text.contains("再按 Ctrl+X 归档"), "footer 回到常态键位");
}

#[test]
fn escape_dismisses_the_confirmation_before_the_search() {
    let mut model = open_model(json!({"sessions":[row("stable",false,false)]}));
    handle_resume_picker_key(&line('s'), &mut model);
    handle_resume_picker_key(&ctrl('x'), &mut model);
    for key in [line('n'), key(KeyCode::Tab), ctrl('d')] {
        assert!(handle_resume_picker_key(&key, &mut model).is_empty());
    }
    assert!(model.resume_picker().unwrap().archive_confirm.is_some());
    assert!(handle_resume_picker_key(&key(KeyCode::Esc), &mut model).is_empty());
    assert_eq!(model.resume_picker().unwrap().query.text(), "s");
    assert_eq!(
        handle_resume_picker_key(&key(KeyCode::Esc), &mut model)[0]
            .query
            .as_deref(),
        Some("")
    );
    assert_eq!(
        handle_resume_picker_key(&key(KeyCode::Esc), &mut model)[0].r#type,
        "resume-close"
    );
}

#[test]
fn x_on_draft_and_archived_rows_is_a_local_refusal() {
    let mut model = open_model(json!({ "sessions": [row("d-1", true, false)] }));
    assert_eq!(model.resume_picker().unwrap().row_count(), 0);
    handle_resume_picker_key(&ctrl('d'), &mut model);
    assert!(
        handle_resume_picker_key(
            &KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL),
            &mut model
        )
        .is_empty()
    );
    let text = compact_frame_text(&mut model, 96, 24);
    assert!(text.contains("不能归档"), "草稿行拒绝有说明: {text}");
    assert!(!text.contains("再按 Ctrl+X"), "草稿行不进入确认态: {text}");
    assert!(model.resume_picker().unwrap().archive_confirm.is_none());

    let mut model = open_model(json!({
        "sessions": [row("s-1", false, false), row("s-arch", false, true)]
    }));
    handle_resume_picker_key(&key(KeyCode::Tab), &mut model);
    let picker = model.resume_picker().unwrap();
    assert_eq!(picker.selected_session_id().as_deref(), Some("s-arch"));
    assert!(
        handle_resume_picker_key(
            &KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL),
            &mut model
        )
        .is_empty()
    );
    assert!(model.resume_picker().unwrap().archive_confirm.is_none());
    let text = compact_frame_text(&mut model, 96, 24);
    assert!(text.contains("已是已归档会话"), "{text}");
}

#[test]
fn background_refresh_keeps_the_archive_confirmation_and_action_feedback_clears_it() {
    let mut model = open_model(json!({ "sessions": [row("s-1", false, false)] }));
    handle_resume_picker_key(
        &KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL),
        &mut model,
    );
    assert!(
        lines_text(&model.resume_picker().unwrap().render_lines()).contains("再按 Ctrl+X"),
        "确认态已就位"
    );
    // 后台刷新（无 notice）：运行/未读/标题更新不得把用户按了一半的确认态
    // 吞掉 —— 否则「按 x 之后后台有活动」会让下一个 y 变成切换/无动作。
    model.apply(&control(
        kind::RESUME_PICKER,
        json!({ "sessions": [row("s-1", false, false)] }),
    ));
    assert!(
        model.resume_picker().unwrap().archive_confirm.is_some(),
        "后台刷新保留确认态"
    );
    // 用户动作重推（带 notice）才清确认态。
    model.apply(&control(
        kind::RESUME_PICKER,
        json!({ "sessions": [row("s-1", false, false)], "notice": "已归档 s-9" }),
    ));
    let picker = model.resume_picker().unwrap();
    assert!(picker.archive_confirm.is_none(), "动作反馈清确认态");
    assert!(handle_resume_picker_key(&ctrl('x'), &mut model).is_empty());
    assert!(model.resume_picker().unwrap().archive_confirm.is_some());
}


#[test]
fn action_feedback_does_not_move_resume_rows() {
    // 页头 = 滤镜栏（宽布局 1 行）+ 搜索行 + 常驻状态槽；维度定义提示与
    // 版本/prompt 行都已删。
    let bare = open_model(json!({ "sessions": [row("s-1", false, false)] }));
    let picker = bare.resume_picker().unwrap();
    assert_eq!(picker.cursor_line(), 2, "搜索行 + 常驻状态槽");

    let rich = open_model(json!({
        "sessions": [row("s-1", false, false)],
        "prompt": "选择要恢复的会话",
        "notice": "草稿不能归档"
    }));
    assert_eq!(
        rich.resume_picker().unwrap().cursor_line(),
        2,
        "反馈不占用列表行"
    );
}


/// 核对行身份标记（草稿/已归档/置顶）、滤镜组名、空状态行 zh
/// 「没有可恢复的会话」/ en `no resumable sessions`。
#[test]
fn identity_tags_filters_and_empty_state_are_the_frozen_probe_contract() {
    let mut model = open_model(json!({
        "currentSessionId": "d-1",
        "sessions": [
            row("d-1", true, false),
            row("s-1", false, false),
            row("s-arch", false, true)
        ]
    }));
    let text = lines_text(&model.resume_picker().unwrap().render_lines());
    assert!(text.contains("草稿") && text.contains("会话 d-1"), "{text}");
    handle_resume_picker_key(&key(KeyCode::Tab), &mut model);
    let picker = model.resume_picker().unwrap();
    let text = lines_text(&picker.render_lines());
    let archived_row = picker
        .render_lines()
        .into_iter()
        .find(|l| l.to_string().contains("会话 s-arch"))
        .expect("archived row");
    assert_eq!(
        archived_row.to_string().matches("已归档").count(),
        1,
        "每条归档行一个标记: {}",
        archived_row
    );
    assert!(text.contains("[已归档]") && text.contains("搜索"), "{text}");

    // en locale：同三条子串（本线程 locale，测试线程间互不串扰）。
    dsh_build_tui::i18n::set_locale(dsh_build_tui::i18n::Locale::En);
    let text = lines_text(&model.resume_picker().unwrap().render_lines());
    assert!(
        text.contains("archived") && text.contains("Search"),
        "{text}"
    );
    let empty = open_model(json!({ "sessions": [row("s-arch", false, true)] }));
    let text = lines_text(&empty.resume_picker().unwrap().render_lines());
    assert!(text.contains("no resumable sessions"), "{text}");
    dsh_build_tui::i18n::set_locale(dsh_build_tui::i18n::Locale::Zh);
    let text = lines_text(&empty.resume_picker().unwrap().render_lines());
    assert!(text.contains("没有可恢复的会话"), "{text}");
}


/// 记录型 backend（同 `tests/batch2_work_surfaces.rs` 的 FrameBackend）：
/// Fullscreen 每帧整屏重绘，持久缓冲即最终屏面 —— 探针 grep 的正是它。
mod frame {
    use std::io::{self, Write};

    use dsh_build_tui::terminal::Terminal;
    use ratatui::backend::{Backend, ClearType, WindowSize};
    use ratatui::buffer::{Buffer, Cell};
    use ratatui::layout::{Position, Rect, Size};
    use ratatui::{TerminalOptions, Viewport};

    #[derive(Default)]
    pub struct FrameBackend {
        pub(super) buf: Buffer,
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

        /// 每行按**屏幕单元格**展开（与 `text` 同一份缓冲）：CJK 宽字符的续
        /// 行格是空串，因此下标 = 屏幕列 —— 鼠标坐标断言就在这个面上做。
        pub fn cell_rows(&self) -> Vec<Vec<String>> {
            (0..self.buf.area.height)
                .map(|y| {
                    (0..self.buf.area.width)
                        .map(|x| self.buf[(x, y)].symbol().to_string())
                        .collect()
                })
                .collect()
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

/// 探针 grep 的是 tmux 抓到的**帧**：身份标记必须真的落到渲染缓冲上（不只是
/// `render_lines()` 的中间产物），且载荷序（草稿行在前）原样保留。
#[test]
fn draft_tag_reaches_the_rendered_frame_before_the_real_row() {
    use dsh_build_tui::tui::render_frame;
    use xai_ratatui_textarea::{TextArea, TextAreaState};

    let mut model = open_model(json!({
        "currentSessionId": "s-draft",
        "sessions": [
            {"sessionId": "s-draft", "title": "草稿会话", "draft": true},
            {"sessionId": "s-real", "title": "普通会话", "draft": false}
        ]
    }));
    let mut terminal = frame::terminal(110, 32);
    let mut textarea = TextArea::new();
    let mut textarea_state = TextAreaState::default();
    render_frame(
        &mut terminal,
        &mut model,
        &mut textarea,
        &mut textarea_state,
        true,
    )
    .expect("frame ok");
    // Buffer 后端里 CJK 宽字符的续行格留空格 —— 按仓库既有做法先去空白再断言。
    let rendered: String = terminal
        .backend()
        .text()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let draft_at = rendered.find("草稿会话").expect("draft row on the frame");
    let real_at = rendered.find("普通会话").expect("real row on the frame");
    assert!(
        draft_at < real_at,
        "draft row precedes the real row: {rendered}"
    );
    assert!(
        rendered[draft_at..].starts_with("草稿会话[草稿]"),
        "draft row carries its identity tag after the title: {rendered}"
    );
}


#[test]
fn resume_archive_action_serialises_with_a_required_session_id() {
    let encoded = serde_json::to_value(TuiAction::resume_archive("s-42")).unwrap();
    assert_eq!(encoded["type"], "resume-archive");
    assert_eq!(encoded["sessionId"], "s-42");
}


/// Render one fullscreen frame of the open picker and return its inner rect
/// (`resume_picker_hit` is the same geometry the mouse layer uses).
fn render_panel_inner(model: &mut TimelineModel, width: u16, height: u16) -> Rect {
    use dsh_build_tui::tui::render_frame;
    use xai_ratatui_textarea::{TextArea, TextAreaState};

    let mut terminal = frame::terminal(width, height);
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
    model
        .resume_picker_hit()
        .expect("open picker writes hit geometry")
        .inner
}

/// Full rendered frame text (compact layout included) for copy/legend checks.
fn compact_frame_text(model: &mut TimelineModel, width: u16, height: u16) -> String {
    render_panel_text(model, width, height)
        .lines()
        .map(|line| line.split_whitespace().collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

fn render_panel_text(model: &mut TimelineModel, width: u16, height: u16) -> String {
    let buffer = render_panel_buffer(model, width, height);
    buffer
        .content
        .chunks(width as usize)
        .map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

fn render_panel_buffer(
    model: &mut TimelineModel,
    width: u16,
    height: u16,
) -> ratatui::buffer::Buffer {
    use dsh_build_tui::tui::render_frame;
    use xai_ratatui_textarea::{TextArea, TextAreaState};

    let mut terminal = frame::terminal(width, height);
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
    terminal.backend().buf.clone()
}

fn rows_payload(count: usize) -> serde_json::Value {
    let sessions: Vec<serde_json::Value> = (0..count)
        .map(|index| {
            json!({
                "sessionId": format!("s-{index}"),
                "title": format!("会话 {index}"),
                "lastActivityTime": 1_700_000_000_000f64 - index as f64 * 1000f64
            })
        })
        .collect();
    json!({ "sessions": sessions, "revision": 1, "frameRevision": 1 })
}

fn settle_empty_search(model: &mut TimelineModel, base: Rect) {
    // The pending status takes one row out of the body, without moving the frame.
    let pending = render_panel_inner(model, 80, 24);
    assert_eq!(
        pending,
        Rect {
            height: base.height - 1,
            ..base
        }
    );
    let text = lines_text(&model.resume_picker().unwrap().render_lines());
    assert!(!text.contains("没有匹配"));
    let picker = model.resume_picker_mut().unwrap();
    let request = picker.search_request();
    let scope = request.search_scope.unwrap();
    assert!(picker.apply_search_results(&json!({
        "query": request.query,
        "revision": request.revision,
        "snapshotId": request.snapshot_id,
        "queryRevision": scope.query_revision,
        "scopeRevision": scope.scope_revision,
        "sourceFrameRevision": scope.source_frame_revision,
        "resultFrameRevision": 1,
        "complete": true,
        "hasMore": false,
        "items": []
    })));
}

#[test]
fn panel_geometry_stays_fixed_across_filters_and_adapts_to_new_catalogs() {
    let mut model = open_model(rows_payload(6));
    // The six rows start in a compact, centered card.
    let base = render_panel_inner(&mut model, 80, 24);
    assert!(base.width < 70 && base.height < 14, "{base:?}");
    assert!((base.x * 2 + base.width).abs_diff(80) <= 1);

    // 换滤镜（Tab + c）：宽高与位置不变。
    handle_resume_picker_key(&KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE), &mut model);
    handle_resume_picker_key(
        &KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE),
        &mut model,
    );
    settle_empty_search(&mut model, base);
    assert_eq!(
        render_panel_inner(&mut model, 80, 24),
        base,
        "筛选不改变面板几何"
    );

    // 空结果：搜索无命中时同样不变，并给出说明。
    for c in ['/', 'z', 'z', 'z'] {
        handle_resume_picker_key(
            &KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE),
            &mut model,
        );
    }
    settle_empty_search(&mut model, base);
    assert_eq!(
        render_panel_inner(&mut model, 80, 24),
        base,
        "空结果不改变面板几何"
    );
    let text = lines_text(&model.resume_picker().unwrap().render_lines());
    assert!(text.contains("当前条件无匹配"), "空结果有说明: {text}");

    // 清空搜索；后台重推成 40 行（同一动作 revision、更高 frameRevision）。
    for _ in 0..3 {
        handle_resume_picker_key(
            &KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE),
            &mut model,
        );
    }
    handle_resume_picker_key(&KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &mut model);
    model.resume_picker_mut().unwrap().apply_payload(&json!({
        "sessions": (0..40).map(|i| json!({
            "sessionId": format!("s-{i}"),
            "title": format!("会话 {i}")
        })).collect::<Vec<_>>(),
        "revision": 1,
        "frameRevision": 2
    }));
    let refreshed = render_panel_inner(&mut model, 80, 24);
    assert_eq!(refreshed.width, base.width);
    assert!(refreshed.height > base.height);
}

#[test]
fn panel_geometry_adapts_to_terminal_resize_and_stays_safe_when_narrow() {
    let mut model = open_model(rows_payload(20));
    let wide = render_panel_inner(&mut model, 100, 30);
    let narrow = render_panel_inner(&mut model, 40, 18);
    let small = render_panel_inner(&mut model, 24, 8);
    assert!(wide.width > narrow.width && narrow.width > small.width);
    assert!(wide.height > narrow.height && narrow.height > small.height);
    for (panel, width, height) in [(wide, 100, 30), (narrow, 40, 18), (small, 24, 8)] {
        assert!(panel.right() <= width && panel.bottom() <= height);
        assert!((panel.x * 2 + panel.width).abs_diff(width) <= 1);
        assert!((panel.y * 2 + panel.height).abs_diff(height) <= 1);
    }
}

#[test]
fn compact_mode_shows_neutral_empty_state_and_more() {
    // 60×20, short catalog, compact card.
    let mut model = open_model(json!({
        "sessions": [
            {"sessionId": "s1", "title": "会话一", "childCount": 1,
             "unreadDescendantCount": 2, "inCurrentProject": null,
             "inCurrentWorktree": null},
            {"sessionId": "s2", "title": "会话二", "depth": 1,
             "treeParentId": "s1", "parentSession": "s1", "unread": true,
             "inCurrentProject": null, "inCurrentWorktree": null}
        ],
        "projectScopeAvailable": true,
        "worktreeScopeAvailable": true,
        "revision": 1,
        "frameRevision": 1
    }));
    let base = render_panel_inner(&mut model, 60, 20);
    assert!(
        base.x > 0 && base.right() < 60 && base.bottom() < 20,
        "{base:?}"
    );
    assert_eq!(render_panel_inner(&mut model, 60, 20), base);
    // 走真实 compact 渲染路径（60x20 → inner 10 行，显示短图例）。CJK 宽
    // 字符在缓冲区的续格是空格，断言前先去掉空白。
    let raw = render_panel_text(&mut model, 60, 20);
    let text: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        !text.contains("无法判定") && !text.contains("未计入当前"),
        "页头/空态不写归属判定这类内部说明: {raw}"
    );
    assert!(
        text.contains("没有匹配当前筛选的会话"),
        "位置档空态仍是中性筛选说明: {raw}"
    );
    assert!(text.contains("?更多"), "窄窗保留帮助入口: {raw}");
}

#[test]
fn identity_tags_follow_titles_without_emoji() {
    let mut model = open_model(json!({
        "currentSessionId": "draft",
        "sessions": [
            {"sessionId": "pin", "title": "置顶会话", "draft": false, "pinned": true},
            {"sessionId": "draft", "title": "草稿会话", "draft": true},
            {"sessionId": "arch", "title": "归档会话", "draft": false, "archived": true}
        ]
    }));
    let text = lines_text(&model.resume_picker().unwrap().render_lines());
    let line = |needle: &str| {
        text.lines()
            .find(|line| line.contains(needle))
            .unwrap_or_else(|| panic!("no row {needle}: {text}"))
    };
    let pinned = line("置顶会话");
    assert!(pinned.contains("置顶会话 *"), "{pinned}");
    let draft = line("草稿会话");
    assert!(
        draft.contains("草稿会话 [草稿]"),
        "草稿 [草稿] 在标题后: {draft}"
    );
    handle_resume_picker_key(&key(KeyCode::Tab), &mut model);
    let archive_text = lines_text(&model.resume_picker().unwrap().render_lines());
    let archived = archive_text
        .lines()
        .find(|line| line.contains("归档会话"))
        .unwrap();
    assert!(
        archived.contains("归档会话 [已归档]"),
        "已归档 [已归档] 在标题后: {archived}"
    );
    assert!(!text.contains("📌"), "置顶不用 emoji: {text}");
    assert!(!archive_text.contains("置顶会话"));
}

//
// 合同：点可见的**具体选项**就切到它，并把焦点设到该维度；组名/留白/
// 不可点击处零消费；不可用档位没有命中区；命中区间与绘制来自同一份布局
// （宽窄布局、中文宽字符都按屏幕列对齐），点击绝不落到搜索行或候选行。

use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use dsh_build_tui::tui::handle_resume_picker_mouse;

fn mouse_click(column: u16, row: u16) -> MouseEvent {
    MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column,
        row,
        modifiers: KeyModifiers::NONE,
    }
}

/// 打开一帧，返回（内区矩形, 按**屏幕单元格**展开的行：CJK 续格是空串，
/// 因此下标就是列号）。
fn frame_cells(model: &mut TimelineModel, width: u16, height: u16) -> (Rect, Vec<Vec<String>>) {
    use dsh_build_tui::tui::render_frame;
    use xai_ratatui_textarea::{TextArea, TextAreaState};

    let mut terminal = frame::terminal(width, height);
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
    let inner = model
        .resume_picker_hit()
        .expect("open picker writes hit geometry")
        .inner;
    (inner, terminal.backend().cell_rows())
}

/// 一行的「可见文字」：缓冲区里 CJK 宽字符的第二格是空白续格，按空白折叠
/// 之后就是肉眼读到的字（`当前会话●◆`）。
fn plain_row_of(line: &[String]) -> String {
    line.concat()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("")
}

fn draw_and_find(
    model: &mut TimelineModel,
    width: u16,
    height: u16,
    needle: &str,
    y: u16,
) -> (u16, u16) {
    let (_, cells) = frame_cells(model, width, height);
    let line = &cells[y as usize];
    let columns: Vec<(usize, &str)> = line
        .iter()
        .enumerate()
        .filter_map(|(x, cell)| (!cell.trim().is_empty()).then_some((x, cell.as_str())))
        .collect();
    let chars: Vec<char> = needle.chars().collect();
    let position = columns
        .windows(chars.len())
        .find(|window| {
            window
                .iter()
                .zip(&chars)
                .all(|((_, actual), expected)| actual.starts_with(*expected))
        })
        .unwrap_or_else(|| panic!("{needle} missing from {}", plain_row_of(line)));
    (position[0].0 as u16, y)
}

fn capsule(model: &mut TimelineModel, width: u16, height: u16, label: &str) -> (u16, u16) {
    let y = render_panel_inner(model, width, height).y - 1;
    draw_and_find(model, width, height, label, y)
}

fn click_capsule(model: &mut TimelineModel, width: u16, height: u16, label: &str) {
    let (x, y) = capsule(model, width, height, label);
    let mut click = mouse_click(x, y);
    let actions = handle_resume_picker_mouse(&click, model);
    click.kind = MouseEventKind::Up(MouseButton::Left);
    assert!(handle_resume_picker_mouse(&click, model).is_empty());
    let picker = model.resume_picker().unwrap();
    if picker.query.is_empty() {
        assert!(actions.is_empty());
    } else {
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].r#type, "resume-search");
        assert_eq!(actions[0].query.as_deref(), Some(picker.query.text()));
        assert_eq!(
            actions[0].search_scope,
            picker.search_request().search_scope
        );
    }
}

fn ids(model: &TimelineModel) -> Vec<&str> {
    model
        .resume_picker()
        .unwrap()
        .visible_rows()
        .map(|row| row.session_id.as_str())
        .collect()
}

fn press(model: &mut TimelineModel, key: KeyEvent) -> Vec<TuiAction> {
    use dsh_build_tui::{SharedState, tui::handle_key};
    let shared = SharedState::new();
    handle_key(
        &key,
        &shared,
        &mut xai_ratatui_textarea::TextArea::new(),
        model,
    );
    let actions = shared.sink.lock().unwrap().drain();
    actions
}

fn scope_payload() -> serde_json::Value {
    json!({
        "sessions": [
            {"sessionId": "s-proj", "title": "会话 项目内", "inCurrentProject": true,
             "inCurrentWorktree": true, "lastActivityTime": 3000.0},
            {"sessionId": "s-sub", "title": "会话 别的树", "inCurrentProject": true,
             "inCurrentWorktree": false, "lastActivityTime": 2000.0},
            {"sessionId": "s-else", "title": "会话 别处", "inCurrentProject": false,
             "inCurrentWorktree": false, "lastActivityTime": 1000.0},
            {"sessionId": "s-arch", "title": "会话 归档", "archived": true,
             "inCurrentProject": true, "lastActivityTime": 500.0}
        ],
        "projectScopeAvailable": true,
        "worktreeScopeAvailable": true,
        "revision": 1,
        "frameRevision": 1
    })
}

#[test]
fn each_drawn_capsule_selects_its_own_scope_at_three_widths() {
    for (width, height) in [(60, 20), (80, 24), (120, 40)] {
        let mut model = open_model(scope_payload());
        for (label, expected) in [
            ("全部", vec!["s-proj", "s-sub", "s-else"]),
            ("已归档", vec!["s-arch"]),
            ("当前工作树", vec!["s-proj"]),
            ("当前项目", vec!["s-proj", "s-sub"]),
        ] {
            click_capsule(&mut model, width, height, label);
            assert_eq!(ids(&model), expected, "{width}x{height}: {label}");
        }
    }
}

#[test]
fn capsule_gap_and_unused_body_columns_do_not_change_scope() {
    let mut model = open_model(scope_payload());
    let (x, y) = capsule(&mut model, 80, 24, "当前工作树");
    assert!(handle_resume_picker_mouse(&mouse_click(x - 3, y), &mut model).is_empty());
    let inner = render_panel_inner(&mut model, 80, 24);
    assert!(
        handle_resume_picker_mouse(
            &mouse_click(inner.right() - 2, inner.bottom() - 2),
            &mut model
        )
        .is_empty()
    );
    assert_eq!(ids(&model), ["s-proj", "s-sub"]);
}

#[test]
fn unavailable_scope_remains_clickable_with_explanation() {
    let mut payload = scope_payload();
    payload["worktreeScopeAvailable"] = json!(false);
    payload["worktreeScopeReason"] = json!("current-not-git");
    payload["sessions"][0]["inCurrentWorktree"] = serde_json::Value::Null;
    let mut model = open_model(payload);
    click_capsule(&mut model, 80, 24, "当前工作树");
    assert!(ids(&model).is_empty());
    assert!(compact_frame_text(&mut model, 80, 24).contains("工作树筛选不可用"));
}

#[test]
fn mouse_and_keyboard_select_the_same_rows_and_header() {
    let mut mouse = open_model(scope_payload());
    let mut keyboard = open_model(scope_payload());
    click_capsule(&mut mouse, 80, 24, "当前工作树");
    assert!(press(&mut keyboard, key(KeyCode::Tab)).is_empty());
    assert_eq!(ids(&mouse), ids(&keyboard));
    let a = render_panel_text(&mut mouse, 80, 24);
    let b = render_panel_text(&mut keyboard, 80, 24);
    assert_eq!(a, b);
}


/// 高终端（内区够高）：列表与说明之间、说明与底边框之间各留一行空白，说明
/// 文字左内缩；会话行不被说明覆盖。
#[test]
fn tall_terminal_keeps_a_single_footer_with_more() {
    let mut model = open_model(rows_payload(35));
    let (inner, cells) = frame_cells(&mut model, 120, 40);
    let content = plain_row_of(&cells[usize::from(inner.bottom())]);
    assert!(content.contains("?更多"), "{content}");
    assert!(content.contains("Esc"), "{content}");
    assert!(
        content.contains("Tab"),
        "scope-switch hint stays on the footer: {content}"
    );
    assert!(
        cells[..usize::from(inner.bottom())]
            .iter()
            .all(|row| !plain_row_of(row).contains("?更多"))
    );
}

/// 矮终端：不给装饰性留白，但图例/键位/操作提示一条不少，列表也保住行数。
#[test]
fn short_terminal_opens_more_and_escape_returns_to_core_footer() {
    let mut model = open_model(rows_payload(24));
    let (inner, cells) = frame_cells(&mut model, 60, 20);
    assert!(plain_row_of(&cells[usize::from(inner.bottom())]).contains("?更多"));
    assert!(press(&mut model, line('?')).is_empty());
    let first = compact_frame_text(&mut model, 60, 20);
    assert!(
        first.contains("Esc返回"),
        "help owns the whole card: {first}"
    );
    assert!(
        !first.contains("会话0"),
        "list does not show through the help card"
    );
    assert!(press(&mut model, key(KeyCode::PageDown)).is_empty());
    let last = compact_frame_text(&mut model, 60, 20);
    let expanded = format!(
        "{first}
{last}"
    );
    for name in [
        "Ctrl+U", "Ctrl+D", "Ctrl+T", "Ctrl+X", "Ctrl+R", "Ctrl+O", "Ctrl+Y",
    ] {
        assert!(expanded.contains(name), "{name} missing: {expanded}");
    }
    assert!(press(&mut model, key(KeyCode::Esc)).is_empty());
    assert!(model.resume_picker_open());
    assert!(compact_frame_text(&mut model, 60, 20).contains("?更多"));
}

/// 数据量、筛选与重推都不改变面板矩形与底栏位置（浮窗不缩放、列表不被顶掉）。
#[test]
fn panel_and_footer_positions_hold_across_empty_and_refresh() {
    let mut model = open_model(rows_payload(32));
    let (before, cells) = frame_cells(&mut model, 80, 24);
    let footer = usize::from(before.bottom());
    let text = plain_row_of(&cells[footer]);
    assert!(text.contains("?更多"));
    press(&mut model, key(KeyCode::Tab));
    let (empty, cells) = frame_cells(&mut model, 80, 24);
    assert_eq!(empty, before);
    assert_eq!(plain_row_of(&cells[footer]), text);
    model.apply(&control(kind::RESUME_PICKER, rows_payload(42)));
    let (refreshed, cells) = frame_cells(&mut model, 80, 24);
    assert_eq!(refreshed, before);
    assert_eq!(plain_row_of(&cells[footer]), text);
}

#[test]
fn very_narrow_window_falls_back_to_active_scope_and_tab_still_changes_it() {
    let mut model = open_model(scope_payload());
    let text = compact_frame_text(&mut model, 32, 20);
    assert!(!text.contains("当前工作树"));
    assert!(text.contains("恢复会话[当前项目]"), "{text}");
    press(&mut model, key(KeyCode::Tab));
    let text = compact_frame_text(&mut model, 32, 20);
    assert!(text.contains("恢复会话[当前工作树]"), "{text}");
    assert!(!text.contains("[当前项目]"), "{text}");
    assert_eq!(ids(&model), ["s-proj"]);
}

/// 极窄高屏（内区放不下「页头 + 底栏」，走钉底 fallback）：装饰性留白必须让位，
/// 内区底行仍是有内容的键位/操作提示 —— 不是一根空行。极小屏**不承诺**整屏
/// 完整（提示可能只剩折行的尾巴），但绝不能因为留白整片消失。
#[test]
fn a_tight_fallback_pins_a_contentful_hint_not_a_decorative_blank() {
    for (width, height) in [(24u16, 30u16), (30, 28), (30, 24)] {
        let mut model = open_model(json!({
            "sessions": (0..8).map(|i| json!({
                "sessionId": format!("s-{i}"),
                "title": format!("会话 {i}"),
                "lastActivityTime": 1_700_000_000_000f64 - i as f64 * 1000.0,
            })).collect::<Vec<_>>(),
            "revision": 1, "frameRevision": 1
        }));
        let (inner, cells) = frame_cells(&mut model, width, height);
        let bottom = usize::from(inner.bottom());
        assert!(
            cells[bottom + 1..=bottom + 2]
                .iter()
                .any(|row| row.concat().contains('╰')),
            "{width}x{height}: 内区底行之下应是面板下边框"
        );
        let pinned = plain_row_of(&cells[bottom]);
        assert_ne!(
            pinned, "",
            "{width}x{height}: 钉在底行的是空行（装饰挤走了提示）"
        );
        let hints = [
            "详情", "关闭", "选择", "切换", "搜索", "归档", "置顶", "Tab", "Esc", "Ctrl+T", "↑↓",
        ];
        assert!(
            hints.iter().any(|hint| pinned.contains(hint)),
            "{width}x{height}: 底行应是有内容的操作提示，实得 {pinned:?}"
        );
        // 提示没有挤掉列表本身：至少一条会话行还在。
        assert!(
            cells
                .iter()
                .any(|line| plain_row_of(line).contains("会话0")),
            "{width}x{height}: 列表仍要有一行可读"
        );
    }
}

/// 搜索框聚焦时点具体滤镜：输入焦点交给滤镜栏（已有查询保留），随后的 `c`
/// 是切换维度选项，而不是把 `c` 打进查询里。
#[test]
fn click_scope_keeps_search_text_and_character_cursor() {
    let mut model = open_model(scope_payload());
    for character in "会话".chars() {
        press(&mut model, line(character));
    }
    press(&mut model, key(KeyCode::Left));
    click_capsule(&mut model, 80, 24, "已归档");
    press(&mut model, line('!'));
    assert_eq!(model.resume_picker().unwrap().query.text(), "会!话");
    // Move off the tab to inspect its selected background without the hover overlay.
    let mut leave = mouse_click(0, 0);
    leave.kind = MouseEventKind::Moved;
    assert!(handle_resume_picker_mouse(&leave, &mut model).is_empty());
    let frame = render_panel_buffer(&mut model, 80, 24);
    active_tab::assert_tab(&frame, "已归档", true);
    active_tab::assert_tab(&frame, "当前项目", false);
}

/// 兼容 `Tab`：点滤镜后键盘焦点行为仍与 `Tab`+`c` 一致（同一事实源）。
#[test]
fn tab_steps_from_clicked_capsule_at_each_width() {
    for (width, height) in [(60, 20), (80, 24), (120, 40)] {
        let mut model = open_model(scope_payload());
        click_capsule(&mut model, width, height, "全部");
        press(&mut model, key(KeyCode::Tab));
        assert_eq!(ids(&model), ["s-arch"]);
        press(&mut model, key(KeyCode::Tab));
        assert_eq!(ids(&model), ["s-proj", "s-sub"]);
    }
}


/// 用户批准：滚轮只滚视口、不改选中；选中被滚出屏幕后第一次
/// Enter 只把它显露出来，第二次 Enter 才执行切换。
#[test]
fn wheel_scrolls_only_the_viewport_and_enter_reveals_before_switching() {
    let mut model = open_model(json!({
        "sessions": (0..30).map(|i| json!({
            "sessionId": format!("s{i}"),
            "title": format!("会话 {i:02}"),
        })).collect::<Vec<_>>(),
        "revision": 1,
        "frameRevision": 1
    }));
    let visible = |model: &TimelineModel| -> Vec<usize> {
        model
            .resume_picker_hit()
            .map(|hit| {
                hit.rows
                    .iter()
                    .filter_map(|row| match row {
                        dsh_build_tui::resume_picker::ResumeHitRow::Row(pos) => Some(*pos),
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    frame_cells(&mut model, 80, 24);
    let start = visible(&model);
    assert!(start.contains(&0), "首帧从首行开始: {start:?}");

    for _ in 0..2 {
        handle_resume_picker_key(&key(KeyCode::Down), &mut model);
    }
    frame_cells(&mut model, 80, 24);
    assert!(
        visible(&model).contains(&2),
        "选中行在窗口内: {:?}",
        visible(&model)
    );

    // 滚轮：只移动窗口，选中行原样停在第 2 行。
    model.resume_picker_mut().unwrap().handle_wheel(5);
    assert_eq!(model.resume_picker().unwrap().cursor, 2, "滚轮不改选中");
    frame_cells(&mut model, 80, 24);
    let scrolled = visible(&model);
    assert_ne!(scrolled, start, "窗口移动了");
    assert!(!scrolled.contains(&2), "选中行被滚出屏幕: {scrolled:?}");

    // 第一次 Enter：只把窗口滚回选中行（零动作、面板不关）。
    assert!(
        handle_resume_picker_key(&key(KeyCode::Enter), &mut model).is_empty(),
        "屏外选中的第一次 Enter 只显露"
    );
    assert!(model.resume_picker_open(), "显露不关面板");
    frame_cells(&mut model, 80, 24);
    assert!(
        visible(&model).contains(&2),
        "选中行已回到屏幕: {:?}",
        visible(&model)
    );
    assert_eq!(model.resume_picker().unwrap().cursor, 2, "显露不改选中");

    // 第二次 Enter：执行切换。
    let action = handle_resume_picker_key(&key(KeyCode::Enter), &mut model)
        .pop()
        .expect("second Enter switches");
    assert_eq!(action.r#type, "resume-apply");
    assert_eq!(action.session_id.as_deref(), Some("s2"));
    assert!(!model.resume_picker_open());
}


/// 用户批准：单击候选行只选中（不切换），同一行 500 ms 内的第二
/// 次单击才算执行；执行走与 Enter 同一条准入（`resume_pending` 冻结在调用层）。
#[test]
fn a_row_click_selects_but_only_a_double_click_switches() {
    let mut model = open_model(json!({
        "sessions": [
            {"sessionId": "s1", "title": "会话一"},
            {"sessionId": "s2", "title": "会话二"}
        ],
        "snapshotId": 3,
        "revision": 2
    }));
    let (inner, _cells) = frame_cells(&mut model, 80, 24);
    let hit = model.resume_picker_hit().cloned().expect("hit geometry");
    let second_row = hit
        .rows
        .iter()
        .enumerate()
        .find_map(|(offset, row)| match row {
            dsh_build_tui::resume_picker::ResumeHitRow::Row(pos) if *pos == 1 => Some(offset),
            _ => None,
        })
        .expect("second candidate row is drawn");
    let point = mouse_click(inner.x + 2, inner.y + second_row as u16);

    // 第一次单击：只选中，零动作、面板仍在。
    let actions = handle_resume_picker_mouse(&point, &mut model);
    assert!(actions.is_empty(), "单击只选中: {actions:?}");
    assert!(model.resume_picker_open());
    let picker = model.resume_picker().unwrap();
    assert_eq!(picker.cursor, 1);
    assert_eq!(picker.selected_session_id().as_deref(), Some("s2"));

    // 同一点位很快再点一次：双击执行（等价 Enter）。
    let actions = handle_resume_picker_mouse(&point, &mut model);
    assert_eq!(actions.len(), 1, "双击只发一个动作");
    assert_eq!(actions[0].r#type, "resume-apply");
    assert_eq!(actions[0].session_id.as_deref(), Some("s2"));
    assert_eq!(actions[0].snapshot_id, Some(3));
    assert_eq!(actions[0].revision, Some(2));
    assert!(!model.resume_picker_open(), "执行后关闭面板");
}
