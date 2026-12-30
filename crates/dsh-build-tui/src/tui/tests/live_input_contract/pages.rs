use super::*;
use crate::fullscreen::ScreenMode;
use crate::i18n::{Locale, LocaleOverride};
use crate::tui::workspace::WorkspacePage;
use KeyCode::{Char, Down, Enter, Esc, Left, Right, Up};
use ratatui::style::{Color, Modifier};

struct Panel {
    model: TimelineModel,
    editor: TextArea,
    shared: SharedState,
    width: u16,
    height: u16,
}

impl Panel {
    fn new() -> Self {
        let mut editor = TextArea::new();
        editor.insert_str("draft");
        Self {
            model: TimelineModel::new(),
            editor,
            shared: SharedState::new(),
            width: 44,
            height: 24,
        }
    }

    fn draw(&mut self) -> String {
        rendered_text(&mut self.model, &mut self.editor, self.width, self.height).replace(' ', "")
    }

    fn buffer(&mut self) -> ratatui::buffer::Buffer {
        let mut term = Terminal::new(transcript_mouse_recovery_tests::WritableBackend {
            inner: ratatui::backend::TestBackend::new(self.width, self.height),
        })
        .unwrap();
        render_frame(
            &mut term,
            &mut self.model,
            &mut self.editor,
            &mut TextAreaState::default(),
            true,
        )
        .unwrap();
        term.backend().inner.buffer().clone()
    }

    fn event(&mut self, key: KeyEvent) {
        handle_live_key(&key, &self.shared, &mut self.editor, &mut self.model);
    }

    fn click(&mut self, rect: Rect) {
        click(&mut self.model, rect, &self.shared, &mut self.editor);
        self.draw();
    }

    fn keys(&mut self, keys: &[KeyCode]) -> String {
        let mut frame = String::new();
        for &code in keys {
            self.event(press(code));
            frame = self.draw();
        }
        frame
    }

    fn paste(&mut self, text: &str) {
        let (surface, text) = self.model.sheet.runtime.paste(text.into()).unwrap();
        paste::handle_routed_paste(surface, &text, &mut self.editor, &mut self.model);
    }

    fn assert_local(&self) {
        assert_eq!(self.editor.text(), "draft");
        assert!(self.shared.sink.lock().unwrap().is_empty());
    }

    fn open_workspace(&mut self) {
        assert!(
            self.model.open_workspace(WorkspaceSnapshot {
                name: "商店".into(),
                id: "ws-9988".into(),
                directories: ["api", "admin", "old"]
                    .into_iter()
                    .map(|name| WorkspaceDirectory {
                        path: format!("/work/商店 🧩/{name}"),
                        physical: None,
                        state: if name == "old" {
                            DirectoryState::Unavailable
                        } else {
                            DirectoryState::Available
                        }
                    })
                    .collect(),
                read_only: true,
                processes: vec!["Shell".into()],
                ..Default::default()
            })
        );
    }

    fn open_delete(&mut self) {
        assert!(
            self.model
                .open_session_delete("s-3388".into(), "修复分页 🧩".into())
        );
    }
}

#[test]
fn model_actions_restore_the_query_caret_and_can_be_reached_without_chords() {
    let mut p = Panel::new();
    model_menu(&mut p.model);
    p.draw();
    p.event(KeyEvent::new(Char('n'), KeyModifiers::CONTROL));
    assert_eq!(p.model.model_picker().unwrap().cursor.cursor(), 1);
    p.event(KeyEvent::new(Char('p'), KeyModifiers::CONTROL));
    assert_eq!(p.model.model_picker().unwrap().cursor.cursor(), 0);
    p.keys(&[Right, Enter, Down, Enter]);
    assert_eq!(
        p.model.model_picker().unwrap().scope,
        Some(crate::model_picker::ModelPickerScope::Profile)
    );
    p.paste("first");
    p.keys(&[Left, Char('?')]);
    assert_eq!(p.model.model_picker().unwrap().filter.text(), "firs?t");
    let caret = p.model.sheet.search_cursor.unwrap();
    for key in ['l', '.'] {
        p.event(KeyEvent::new(Char(key), KeyModifiers::CONTROL));
        p.draw();
        assert!(p.model.scoped_help_open());
        assert_eq!(p.model.sheet.search_cursor, None);
        p.paste("hidden");
        p.keys(&[Esc]);
        assert_eq!(p.model.sheet.search_cursor, Some(caret));
        assert_eq!(p.model.model_picker().unwrap().filter.text(), "firs?t");
    }
    p.keys(&[Esc, Char('?'), Enter]);
    assert!(p.model.model_picker().unwrap().details.is_some());
    p.assert_local();
}

#[test]
fn held_enter_cannot_apply_the_new_effort_page_or_submit_the_chat_draft() {
    let mut p = Panel::new();
    model_menu(&mut p.model);
    p.draw();
    p.keys(&[Enter]);
    let request = p.shared.sink.lock().unwrap().drain().pop().unwrap();
    assert_eq!(request.r#type, "model-pick-model");
    p.model.apply(
        &PresentationEvent::new(
            u32::MAX,
            kind::MODEL_PICKER,
            json!({
                "stage": "reasoning", "requestId": request.request_id,
                "provider": "vendor", "model":"first", "efforts":[{"id":"high"}]
            }),
        )
        .with_control(true),
    );
    p.draw();
    for kind in [
        KeyEventKind::Repeat,
        KeyEventKind::Press,
        KeyEventKind::Release,
    ] {
        p.event(KeyEvent::new_with_kind(Enter, KeyModifiers::NONE, kind));
        let frame = p.draw();
        assert_eq!(
            frame.contains(&tr(k::ENTER_IGNORED_SHORT).replace(' ', "")),
            kind == KeyEventKind::Press,
            "{frame}"
        );
    }
    p.assert_local();
    p.keys(&[Enter]);
    let actions = p.shared.sink.lock().unwrap().drain();
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].r#type, "model-apply");
    assert_eq!(actions[0].reasoning_effort, None);
    p.keys(&[Enter]);
    p.assert_local();
}

#[test]
fn empty_results_only_offer_available_commands_and_escape_keeps_the_filter() {
    let _locale = LocaleOverride::new(Some(Locale::Zh));
    let mut p = Panel::new();
    p.width = 80;
    model_menu(&mut p.model);
    p.draw();
    p.paste("no-such-model");
    assert!(p.draw().contains("Ctrl+.帮助"));
    p.width = 44;
    p.draw();
    p.event(KeyEvent::new(Char('l'), KeyModifiers::CONTROL));
    let actions = p.draw();
    assert!(actions.contains("Enter清空筛选"), "{actions}");
    assert!(!actions.contains("确认选中项"), "{actions}");
    p.keys(&[Esc]);
    assert_eq!(
        p.model.model_picker().unwrap().filter.text(),
        "no-such-model"
    );
    p.keys(&[Down, Enter, Down, Enter]);
    assert!(p.model.model_picker().unwrap().filter.is_empty());
    p.assert_local();
}

#[test]
fn page_actions_name_the_parent_shortcuts_and_anchor_unavailable_commands() {
    for locale in [Locale::Zh, Locale::En] {
        let _locale = LocaleOverride::new(Some(locale));
        let mut p = Panel::new();
        p.open_workspace();
        let initial = p.draw();
        assert!(initial.contains(&tr(k::WS_OVERVIEW_KEYS).replace(' ', "")));
        for (keys, reason) in [
            (&[Char('?')][..], k::WS_FIRST_LOCK),
            (&[Esc, Down, Down, Char('?')][..], k::WS_MISSING_LOCK),
        ] {
            let menu = p.keys(keys);
            assert!(menu.contains("Enter/Ctrl+O"), "{menu}");
            assert!(
                menu.contains(&format!("↳{}", tr(reason).replace(' ', ""))),
                "{menu}"
            );
            assert!(
                menu.contains(&format!("?/Ctrl+.{}", tr(k::PAGE_HELP))),
                "{menu}"
            );
            assert!(!menu.contains("Ctrl+L"), "{menu}");
        }
        let discard = p.keys(&[Esc, Up, Char('p'), Esc]);
        for key in [k::PAGE_ACCEPT, k::WS_CONTINUE_KEY] {
            assert!(discard.contains(&tr(key).replace(' ', "")), "{discard}");
        }
        p.assert_local();
    }
}

#[test]
fn workspace_arrows_keep_edits_and_show_both_columns_after_a_blocked_save() {
    let _locale = LocaleOverride::new(Some(Locale::Zh));
    let mut p = Panel::new();
    p.open_workspace();
    let initial = p.draw();
    assert!(initial.contains("会话只读") && initial.contains("无逐目录权限开关"));
    assert!(p.keys(&[Right, Enter]).contains("先设其他主目录"));
    p.keys(&[Up, Enter]);
    p.paste("/work/商店 🧩/new");
    p.keys(&[Left, Esc, Right, Enter, Up, Enter]);
    let path = &p.model.sheet.workspace.as_ref().unwrap().input;
    assert_eq!(path.text(), "/work/商店 🧩/new");
    assert!(path.cursor() < path.text().len());
    p.event(KeyEvent::new_with_kind(
        Enter,
        KeyModifiers::NONE,
        KeyEventKind::Release,
    ));
    p.keys(&[Enter, Right, Enter, Down, Down, Enter]);
    let panel = p.model.sheet.workspace.as_ref().unwrap();
    assert!(panel.draft[0].path.ends_with("/new"));
    assert_eq!(panel.draft[0].state, DirectoryState::Unchecked);
    p.keys(&[Down, Right, Enter, Down, Enter]);
    p.keys(&[Up, Right, Enter, Down, Down, Enter]);
    assert_eq!(
        p.model.sheet.workspace.as_ref().unwrap().page,
        WorkspacePage::Preview
    );
    p.keys(&[Esc, Char('v')]);
    let failed = p.keys(&[Enter]);
    assert!(
        failed.contains("未保存") && failed.contains("实值") && failed.contains("草案"),
        "{failed}"
    );
    assert_eq!(failed.matches("/work/商店🧩").count(), 1, "{failed}");
    assert!(
        failed.contains("1.api") && failed.contains("1.new"),
        "{failed}"
    );
    p.width = 80;
    let wide = p.draw();
    assert!(
        wide.lines()
            .any(|line| line.contains("1.api") && line.contains("│1.new")),
        "{wide}"
    );
    assert!(wide.contains("未保存"), "{wide}");
    p.keys(&[Esc, Esc, Enter]);
    let panel = p.model.sheet.workspace.as_ref().unwrap();
    assert!(panel.actual.directories[0].path.ends_with("/api"));
    assert!(panel.draft[0].path.ends_with("/new"));
    assert!(panel.draft[2].path.ends_with("/old"));
    p.keys(&[Esc, Right, Enter]);
    assert!(p.model.sheet.workspace.is_none());
    p.assert_local();
}

#[test]
fn workspace_has_no_process_rows_and_only_stages_single_absolute_paths() {
    let _locale = LocaleOverride::new(Some(Locale::Zh));
    let mut p = Panel::new();
    p.open_workspace();
    p.draw();
    p.keys(&[Char('d'), Down, Down, Char('p'), Down]);
    let panel = p.model.sheet.workspace.as_ref().unwrap();
    assert_eq!(panel.draft, panel.actual.directories);
    assert_eq!(panel.cursor, 2);
    assert!(p.model.sheet.action_row.is_some());
    p.keys(&[Left, Char('a')]);
    p.paste("/work/one\n/work/two");
    assert!(p.model.sheet.workspace.as_ref().unwrap().input.is_empty());
    p.paste("work/商店 🧩/api");
    assert!(p.keys(&[Enter]).contains("绝对路径"));
    assert!(
        p.keys(&[KeyCode::Home, Char('/'), Enter])
            .contains("已在列表")
    );
    p.keys(&[KeyCode::End, Char('/'), Char('x'), Enter]);
    assert!(p.keys(&[Char('v')]).contains("嵌套"));
    p.assert_local();
}

#[test]
fn startup_typeahead_cannot_submit_the_draft_after_workspace_discard() {
    let mut p = Panel::new();
    p.open_workspace();
    for code in [Down, Char('p'), Esc, Right, Enter, Enter] {
        handle_key(&press(code), &p.shared, &mut p.editor, &mut p.model);
    }
    assert!(p.model.sheet.workspace.is_none());
    p.assert_local();
}

#[test]
fn menu_double_click_executes_only_the_same_command_and_resets_on_resize() {
    let mut p = Panel::new();
    model_menu(&mut p.model);
    p.draw();
    p.keys(&[Right, Enter, Enter]);
    assert!(p.model.scoped_help_open());
    p.click(p.model.sheet.layout.row_rects[1]);
    assert_eq!(p.model.sheet.action_index, 1);
    p.click(p.model.sheet.layout.row_rects[0]);
    assert!(p.model.scoped_help_open());
    p.width = 80;
    p.draw();
    p.click(p.model.sheet.layout.row_rects[0]);
    assert!(p.model.scoped_help_open());
    p.click(p.model.sheet.layout.row_rects[0]);
    assert!(!p.model.scoped_help_open());
    assert!(p.model.model_picker().unwrap().details.is_some());
    p.assert_local();
}

#[test]
fn workspace_double_click_opens_a_command_or_accepts_the_selected_draft_choice() {
    let _locale = LocaleOverride::new(Some(Locale::Zh));
    let mut p = Panel::new();
    p.open_workspace();
    p.draw();
    p.keys(&[Char('?')]);
    let add = p.model.sheet.layout.row_rects[0];
    p.click(add);
    assert!(p.model.scoped_help_open());
    p.click(add);
    assert_eq!(
        p.model.sheet.workspace.as_ref().unwrap().page,
        WorkspacePage::Add
    );
    p.paste("/new");
    p.keys(&[Esc, Esc]);
    let body = p.model.sheet.layout.body;
    let keep = Rect::new(body.x + 2, body.bottom(), 1, 1);
    let discard = Rect::new(body.x + 21, body.bottom(), 1, 1);
    p.click(discard);
    assert!(p.model.sheet.workspace.as_ref().unwrap().discard);
    p.click(keep);
    assert!(!p.model.sheet.workspace.as_ref().unwrap().discard);
    p.click(keep);
    let w = p.model.sheet.workspace.as_ref().unwrap();
    assert_eq!(w.page, WorkspacePage::Directories);
    assert_eq!(w.input.text(), "/new");
    p.keys(&[Esc]);
    p.click(discard);
    assert!(p.model.sheet.workspace.is_some());
    p.click(discard);
    assert!(p.model.sheet.workspace.is_none());
    p.assert_local();
}

#[test]
fn tiny_workspace_exposes_a_safe_exit_without_discarding_on_escape() {
    for mode in [ScreenMode::Fullscreen, ScreenMode::Minimal] {
        for locale in [Locale::Zh, Locale::En] {
            let _locale = LocaleOverride::new(Some(locale));
            let mut p = Panel::new();
            p.model.screen_mode = mode;
            p.open_workspace();
            p.draw();
            p.keys(&[Down, Char('p')]);
            p.width = 18;
            p.height = 5;
            p.draw();
            let prompt = p.keys(&[Enter, Esc]);
            for label in [tr(k::WS_KEEP), tr(k::WS_DISCARD)] {
                assert!(prompt.contains(&label.replace(' ', "")), "{prompt}");
            }
            p.keys(&[Down, Esc, Esc, Enter]);
            let panel = p.model.sheet.workspace.as_ref().unwrap();
            assert!(panel.changed());
            assert_eq!(panel.page, WorkspacePage::Directories);
            p.keys(&[Esc, Down, Enter, Enter]);
            assert!(p.model.sheet.workspace.is_none());
            p.assert_local();
        }
    }
}

#[test]
fn tiny_workspace_can_discard_unstaged_input_even_when_only_one_choice_fits() {
    for (width, height) in [(9, 3), (8, 2), (1, 1)] {
        let mut p = Panel::new();
        p.open_workspace();
        p.draw();
        p.keys(&[Char('a')]);
        p.paste("/work/new");
        p.width = width;
        p.height = height;
        p.draw();
        let keep = p.keys(&[Esc, Esc]);
        let discard = p.keys(&[Right]);
        assert_ne!(keep, discard);
        if (width, height) == (8, 2) {
            for (frame, key) in [(&keep, k::WS_MICRO_KEEP), (&discard, k::WS_MICRO_DISCARD)] {
                let mut lines = frame.lines();
                assert!(
                    lines.next().unwrap().contains(tr(k::WS_TINY_ASK)),
                    "{frame}"
                );
                let choices = lines.next().unwrap();
                assert!(choices.contains(&format!("▎{}", tr(key))), "{frame}");
                assert!(
                    choices.contains(tr(k::WS_MICRO_KEEP))
                        && choices.contains(tr(k::WS_MICRO_DISCARD))
                );
            }
        }
        assert_eq!(
            p.model.sheet.workspace.as_ref().unwrap().input.text(),
            "/work/new"
        );
        p.keys(&[Enter]);
        assert!(p.model.sheet.workspace.is_none());
        p.assert_local();
    }
}

#[test]
fn narrow_delete_paints_and_accepts_both_choices_at_the_declared_minimum() {
    for locale in [Locale::En, Locale::Zh] {
        let _locale = LocaleOverride::new(Some(locale));
        for mode in [ScreenMode::Fullscreen, ScreenMode::Minimal] {
            for (width, height) in [(24, 7), (24, 24), (26, 16), (34, 7)] {
                let mut p = Panel::new();
                p.model.screen_mode = mode;
                p.width = width;
                p.height = height;
                p.open_delete();
                let cancel = tr(k::MCP_CANCEL).replace(' ', "");
                let confirm = tr(k::DELETE_CONFIRM).replace(' ', "");
                let first = p.draw();
                assert!(first.contains(&format!("▎[{cancel}]")), "{first}");
                assert!(first.contains("s-3388") && first.contains('!'), "{first}");
                assert!(
                    !first.lines().any(|line| line.trim_matches('│') == "。"),
                    "{first}"
                );
                if width == 24 {
                    let body = p.model.sheet.layout.body;
                    let target = Rect::new(body.x + 2, body.bottom() + 1, 1, 1);
                    p.click(target);
                    p.click(target);
                    assert_eq!(
                        p.model.sheet.delete.as_ref().unwrap().focus,
                        DeleteDecision::Confirm
                    );
                    assert_eq!(p.model.take_delete_decision(), None);
                }
                let help = p.keys(&[Char('?')]);
                assert!(
                    help.contains(&tr(k::DELETE_HELP_BACK).replace(' ', "")),
                    "{help}"
                );
                let armed = p.keys(&[Esc, Down]);
                for frame in [&first, &help, &armed] {
                    assert!(
                        frame.contains(&cancel) && frame.contains(&confirm),
                        "{frame}"
                    );
                }
                assert!(
                    armed.contains(&format!("▎[{confirm}]"))
                        || armed.contains(&format!("▎{confirm}")),
                    "{armed}"
                );
                p.keys(&[Enter, Enter]);
                assert_eq!(
                    p.model.take_delete_decision(),
                    Some(("s-3388".into(), DeleteDecision::Confirm))
                );
                p.assert_local();
            }
        }
    }
}

#[test]
fn ignored_enter_on_return_is_visible_and_clears_without_sending_the_draft() {
    for mode in [ScreenMode::Minimal, ScreenMode::Fullscreen] {
        let mut p = Panel::new();
        p.model.screen_mode = mode;
        p.open_delete();
        p.draw();
        let feedback = tr(k::ENTER_IGNORED_SHORT).replace(' ', "");
        assert!(!p.keys(&[Right, Enter]).contains(&feedback));
        assert!(p.keys(&[Enter]).contains(&feedback));
        assert_eq!(
            p.model.take_delete_decision(),
            Some(("s-3388".into(), DeleteDecision::Confirm))
        );
        assert!(!p.keys(&[Left]).contains(&feedback));
        p.assert_local();
    }
}

#[test]
fn delete_needs_a_new_press_after_paint_and_never_forwards_the_tail() {
    let mut p = Panel::new();
    p.open_delete();
    p.draw();
    p.event(press(Right));
    p.event(press(Enter));
    assert_eq!(p.model.take_delete_decision(), None);
    p.draw();
    for kind in [KeyEventKind::Repeat, KeyEventKind::Release] {
        p.event(KeyEvent::new_with_kind(Enter, KeyModifiers::NONE, kind));
    }
    p.event(KeyEvent::new(Enter, KeyModifiers::SHIFT));
    p.paste("yes\r");
    assert_eq!(p.model.take_delete_decision(), None);
    p.keys(&[Enter]);
    assert!(
        !p.model
            .open_session_delete("another".into(), "another".into())
    );
    assert_eq!(
        p.model.take_delete_decision(),
        Some(("s-3388".into(), DeleteDecision::Confirm))
    );
    p.event(press(Enter));
    p.event(KeyEvent::new_with_kind(
        Enter,
        KeyModifiers::NONE,
        KeyEventKind::Repeat,
    ));
    assert_eq!(p.model.take_delete_decision(), None);
    p.assert_local();
}

#[test]
fn delete_mouse_only_selects_and_back_or_resize_restores_cancel() {
    let _locale = LocaleOverride::new(Some(Locale::Zh));
    let mut p = Panel::new();
    p.open_delete();
    p.draw();
    let area = p.model.sheet.layout.body;
    let target = Rect::new(area.x + 17, area.bottom(), 1, 1);
    for _ in 0..2 {
        click(&mut p.model, target, &p.shared, &mut p.editor);
        p.draw();
        assert_eq!(
            p.model.sheet.delete.as_ref().unwrap().focus,
            DeleteDecision::Confirm
        );
        assert_eq!(p.model.take_delete_decision(), None);
    }
    p.keys(&[Char('?'), Esc]);
    assert_eq!(
        p.model.sheet.delete.as_ref().unwrap().focus,
        DeleteDecision::Cancel
    );
    p.keys(&[Right]);
    p.height = 6;
    p.draw();
    p.keys(&[Right, Enter]);
    assert_eq!(p.model.take_delete_decision(), None);
    p.height = 16;
    p.draw();
    p.keys(&[Enter]);
    assert_eq!(
        p.model.take_delete_decision(),
        Some(("s-3388".into(), DeleteDecision::Cancel))
    );
    p.assert_local();
}

#[test]
fn a_new_prompt_blocks_the_previous_composer_before_its_first_frame() {
    let mut p = Panel::new();
    p.draw();
    p.open_delete();
    p.paste("stale");
    p.event(press(Char('x')));
    p.event(press(Enter));
    p.assert_local();
    assert_eq!(p.model.take_delete_decision(), None);
}

#[test]
fn delayed_events_cannot_edit_the_picker_behind_a_confirmation() {
    let mut p = Panel::new();
    model_menu(&mut p.model);
    p.draw();
    let (surface, text) = p.model.sheet.runtime.paste("old input".to_owned()).unwrap();
    p.open_delete();
    p.event(press(Enter));
    paste::handle_routed_paste(surface, &text, &mut p.editor, &mut p.model);
    assert!(p.model.model_picker().unwrap().filter.is_empty());
    assert_eq!(p.model.take_delete_decision(), None);
    p.draw();
    p.keys(&[Enter, Enter]);
    assert_eq!(
        p.model.take_delete_decision(),
        Some(("s-3388".into(), DeleteDecision::Cancel))
    );
    assert!(p.model.model_picker().unwrap().pending_pick.is_none());
    p.assert_local();
}

#[test]
fn delete_keeps_both_choices_through_long_wrapped_identity_and_help() {
    for locale in [Locale::En, Locale::Zh] {
        let _locale = LocaleOverride::new(Some(locale));
        for height in [16, 24] {
            let mut p = Panel::new();
            p.height = height;
            assert!(p.model.open_session_delete(
                format!("s-{}-B42", "1".repeat(100)),
                "付款 🧩 ReviewDeploymentPaginationAndCheckoutStorage".repeat(5),
            ));
            let first = p.draw();
            let help = p.keys(&[Right, Char('?')]);
            for frame in [first, help] {
                for value in [
                    "s-",
                    "-B42",
                    "▎",
                    tr(k::MCP_CANCEL),
                    tr(k::DELETE_CONFIRM),
                    tr(k::DELETE_IRREVERSIBLE),
                ] {
                    assert!(frame.contains(&value.replace(' ', "")), "{frame}");
                }
            }
            p.keys(&[Esc, Enter]);
            assert_eq!(
                p.model.take_delete_decision(),
                Some((format!("s-{}-B42", "1".repeat(100)), DeleteDecision::Cancel))
            );
            p.assert_local();
        }
    }
}

#[test]
fn pages_identify_objects_and_focus_without_dim_or_styles() {
    let _locale = LocaleOverride::new(Some(Locale::Zh));
    for mode in [ScreenMode::Fullscreen, ScreenMode::Minimal] {
        for width in [44, 80] {
            for (sheet, labels) in [
                (
                    "model",
                    &[
                        "当前", "vision-3", "默认", "mini-2", "low", "high", "▎", "●",
                    ][..],
                ),
                (
                    "workspace",
                    &["主目录", "失效", "!", "常驻进程", "Shell", "▎", "未连接"][..],
                ),
                ("effort", &["↳low●", "▎操作"][..]),
                ("provider", &["↳提供方默认", "low●", "▎操作"][..]),
                (
                    "delete",
                    &[
                        "s-3388",
                        "子代理",
                        "侧聊",
                        "普通分支",
                        "项目文件",
                        "无法撤销",
                        "▎[取消]",
                        "确认永久删除",
                    ][..],
                ),
            ] {
                let mut p = Panel::new();
                p.model.screen_mode = mode;
                p.model.apply(&PresentationEvent::new(
                    1,
                    kind::USER_MESSAGE,
                    json!({"text":"Previous turn"}),
                ));
                match sheet {
                    "model" => p.model.apply(&PresentationEvent::new(u32::MAX, kind::MODEL_PICKER, json!({
                        "stage": "flat", "current":{"provider":"demo","model":"vision-3","reasoningEffort":"low"},
                        "saved":{"provider":"acme","model":"mini-2","reasoningEffort":"high"},
                        "models":[{"provider":"demo","id":"vision-3","name":"Vision"},{"provider":"acme","id":"mini-2","name":"Mini"}]
                    })).with_control(true)),
                    "workspace" => p.open_workspace(),
                    "effort" | "provider" => {
                        p.model.apply(&PresentationEvent::new(u32::MAX, kind::MODEL_PICKER, json!({
                            "stage":"reasoning", "provider":"demo", "model":"vision-3",
                            "current":{"provider":"demo","model":"vision-3","reasoningEffort":"low"},
                            "efforts":[{"id":"low"}]
                        })).with_control(true));
                        p.width = width;
                        p.draw();
                        if sheet == "provider" {
                            p.keys(&[Down]);
                        }
                        p.keys(&[Right]);
                    }
                    _ => p.open_delete(),
                }
                p.width = width;
                let mut buffer = p.buffer();
                let bar = buffer
                    .content
                    .iter()
                    .position(|cell| cell.symbol() == "▎")
                    .unwrap();
                for cell in &buffer.content[bar..bar + 2] {
                    assert!(!cell.modifier.contains(Modifier::REVERSED), "{sheet}");
                }
                if crate::theme::color_support() == crate::theme::ColorSupport::Mono
                    && matches!(sheet, "model" | "workspace" | "delete")
                {
                    assert!(
                        buffer.content[bar + 2]
                            .modifier
                            .contains(Modifier::REVERSED),
                        "{sheet}"
                    );
                }
                if sheet == "delete" {
                    let red = crate::theme::destructive_styles()
                        .0
                        .fg
                        .unwrap_or(Color::Reset);
                    for cell in buffer
                        .content
                        .iter()
                        .filter(|cell| matches!(cell.symbol(), "永" | "!"))
                    {
                        assert_eq!(cell.fg, red);
                    }
                }
                for strip in [false, true] {
                    for cell in &mut buffer.content {
                        if crate::theme::color_support() == crate::theme::ColorSupport::Mono {
                            assert_eq!((cell.fg, cell.bg), (Color::Reset, Color::Reset));
                        }
                        cell.modifier.remove(Modifier::DIM);
                        if strip {
                            cell.modifier = Modifier::empty();
                            cell.fg = Color::Reset;
                            cell.bg = Color::Reset;
                        }
                    }
                    let text = buffer_text(&buffer).replace(' ', "");
                    assert_eq!(text.matches('▎').count(), 1, "{text}");
                    if mode == ScreenMode::Minimal {
                        assert!(!text.lines().any(|line| line == "·"), "{text}");
                    }
                    if matches!(sheet, "effort" | "provider") {
                        assert_eq!(text.matches('↳').count(), 1, "{text}");
                    }
                    for label in labels {
                        assert!(text.contains(label), "{mode:?} {sheet} {width}: {text}");
                    }
                    if sheet == "model" {
                        assert!(
                            text.lines().any(|l| l.contains("当前demo/vision-3·low")),
                            "{text}"
                        );
                        assert!(
                            text.lines().any(|l| l.contains("默认acme/mini-2·high")),
                            "{text}"
                        );
                        assert_eq!(text.matches('●').count(), 1, "{text}");
                    }
                }
            }
        }
    }
}

#[test]
fn workspace_preview_keeps_both_sides_of_the_table_aligned_when_offline() {
    let _locale = LocaleOverride::new(Some(Locale::Zh));
    for mode in [ScreenMode::Fullscreen, ScreenMode::Minimal] {
        let mut p = Panel::new();
        p.model.screen_mode = mode;
        p.width = 80;
        p.open_workspace();
        let overview = p.draw();
        assert_eq!(overview.matches("/work/商店🧩").count(), 1);
        assert!(overview.contains("│常驻进程Shell") && overview.contains("│无逐目录权限开关"));
        p.keys(&[Down, Char('p'), Char('v'), Enter]);
        let buffer = p.buffer();
        let body = p.model.sheet.layout.body;
        let divider = body.x + (body.width - 3) / 2 + 1;
        for (y, symbol) in ["┬", "│", "┼", "│", "│", "│", "┴"].iter().enumerate() {
            assert_eq!(buffer[(divider, 2 + y as u16)].symbol(), *symbol);
        }
        let text = buffer_text(&buffer).replace(' ', "");
        assert!(text.contains("未保存") && text.contains("草案已保留"));
        let first = text.lines().nth(5).unwrap();
        assert!(first.contains("1.api主目录│1.admin主目录*"), "{first}");
        p.assert_local();
    }
}

#[test]
fn delete_fields_and_armed_button_share_the_danger_frame_without_reversing_the_gutter() {
    let _locale = LocaleOverride::new(Some(Locale::Zh));
    let (danger, armed) = crate::theme::destructive_styles();
    for (width, x) in [(80, 16), (44, 12)] {
        let mut p = Panel::new();
        p.width = width;
        p.open_delete();
        p.draw();
        p.event(press(Right));
        let b = p.buffer();
        for (y, expected) in [(1, "修"), (2, "s"), (4, "其"), (5, "普")] {
            assert_eq!(b[(x, y)].symbol(), expected);
        }
        let marker = (0..width)
            .find(|&col| b[(col, 10)].symbol() == "▎")
            .unwrap();
        let red = danger.fg.unwrap_or(Color::Reset);
        for (x, y) in [(0, 0), (width - 1, 23), (2, 0), (2, 7), (marker, 10)] {
            assert_eq!(b[(x, y)].fg, red);
        }
        assert!(!b[(marker, 10)].modifier.contains(Modifier::REVERSED));
        let button = &b[(marker + 2, 10)];
        assert_eq!(button.symbol(), "[");
        assert_eq!(button.fg, armed.fg.unwrap_or(Color::Reset));
        assert_eq!(button.bg, armed.bg.unwrap_or(Color::Reset));
        assert!(button.modifier.contains(armed.add_modifier));
        if crate::theme::color_support() != crate::theme::ColorSupport::Mono {
            assert_ne!(button.bg, b[(marker, 10)].bg);
            assert_ne!(red, crate::theme::page_warning().fg.unwrap_or(Color::Reset));
        }
        p.assert_local();
    }
}

mod workspace;

mod delete;
