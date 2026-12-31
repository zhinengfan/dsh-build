use crossterm::event::{
    KeyCode::{self, *},
    KeyEvent, KeyModifiers,
};
use dsh_build_tui::{
    PresentationEvent, SharedState, TimelineModel, TuiAction, file_reference::FileReferenceMenu,
    fullscreen::FullscreenFocus, terminal::Terminal, tui::handle_key,
};
use ratatui::backend::TestBackend;
use serde_json::{Value, json};
use xai_ratatui_textarea::TextArea;

fn control(m: &mut TimelineModel, kind: &str, value: Value) {
    m.apply(&PresentationEvent::new(u32::MAX, kind, value).with_control(true));
}

fn catalog(query: &str) -> Value {
    let entries = ["src/a.rs", "src/job.rs", "binary"].map(|path| {
        json!({
            "path":path, "display":path, "source":"git", "status":"M",
            "added":10, "deleted":2, "previewable":path!="binary",
            "staged":false, "binary":path=="binary", "oversized":false
        })
    });
    json!({
        "open":true, "revision":1, "staged":false, "worktree":"repo (main)",
        "initialQuery":query, "entries":entries, "notice":""
    })
}

fn paint(m: &mut TimelineModel) -> String {
    paint_height(m, 30)
}

fn paint_height(m: &mut TimelineModel, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(110, height)).unwrap();
    terminal
        .draw(|frame| m.render_diff_picker(frame, frame.area()))
        .unwrap();
    terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|c| c.symbol())
        .collect()
}

fn send(m: &mut TimelineModel, ta: &mut TextArea, key: KeyCode) -> Vec<TuiAction> {
    let shared = SharedState::new();
    handle_key(&KeyEvent::new(key, KeyModifiers::NONE), &shared, ta, m);
    shared.sink.lock().unwrap().drain()
}

fn press(m: &mut TimelineModel, key: KeyCode) -> Vec<TuiAction> {
    send(m, &mut TextArea::new(), key)
}

fn file(actions: &[TuiAction], path: &str, mode: &str, staged: Option<bool>) {
    assert_eq!(actions.len(), 1);
    let a = &actions[0];
    assert_eq!(a.r#type, "orca-file");
    assert_eq!(a.text.as_deref(), Some(path));
    assert_eq!(a.scope.as_deref(), Some(mode));
    let values = a.values.as_ref().unwrap();
    assert_eq!(values["focus"], true);
    assert_eq!(values.get("staged"), staged.map(Value::Bool).as_ref());
}

#[test]
fn picker_search_navigation_and_staged_actions() {
    let mut m = TimelineModel::new();
    control(&mut m, "diff_picker", catalog("job"));
    let screen = paint(&mut m);
    for needle in ["src/job.rs", "repo (main)", "git +10 -2"] {
        assert!(screen.contains(needle), "{needle}");
    }
    assert!(!screen.contains("src/a.rs"));
    file(&press(&mut m, Enter), "src/job.rs", "diff", Some(false));
    file(&press(&mut m, Char('o')), "src/job.rs", "open", None);
    assert!(press(&mut m, Esc).is_empty());
    assert!(press(&mut m, Char('k')).is_empty());
    for key in [Char('/'), Char('j'), Char('o'), Char('s'), Backspace, Enter] {
        assert!(press(&mut m, key).is_empty());
    }
    assert!(!paint(&mut m).contains("src/a.rs"));
    file(&press(&mut m, Enter), "src/job.rs", "diff", Some(false));
    let refresh = press(&mut m, Char('s'));
    assert_eq!(refresh[0].r#type, "diff-picker");
    assert_eq!(refresh[0].scope.as_deref(), Some("refresh"));
    assert_eq!(refresh[0].revision, Some(2));
    assert_eq!(refresh[0].values.as_ref().unwrap()["staged"], true);
    control(&mut m, "diff_picker", catalog(""));
    assert!(press(&mut m, Enter).is_empty());
    let mut updated = catalog("");
    updated["staged"] = json!(true);
    updated["revision"] = json!(2);
    control(&mut m, "diff_picker", updated.clone());
    assert!(press(&mut m, Enter).is_empty());
    for entry in updated["entries"].as_array_mut().unwrap() {
        entry["staged"] = json!(true);
    }
    control(&mut m, "diff_picker", updated);
    assert!(press(&mut m, Char('j')).is_empty());
    assert!(m.selection_modal_open());
    file(&press(&mut m, Enter), "src/job.rs", "diff", Some(true));
    file(&press(&mut m, Char('o')), "src/job.rs", "open", None);
}

#[test]
fn picker_pages_searches_and_closes_pending_preview() {
    let mut m = TimelineModel::new();
    control(&mut m, "diff_picker", catalog(""));
    paint(&mut m);
    press(&mut m, PageDown);
    file(&press(&mut m, Enter), "binary", "diff", Some(false));
    press(&mut m, PageUp);
    press(&mut m, Char('/'));
    press(&mut m, Down);
    press(&mut m, Esc);
    file(&press(&mut m, Enter), "src/job.rs", "diff", Some(false));
    let pending = press(&mut m, Right);
    let close = press(&mut m, Esc);
    assert_eq!(close[0].scope.as_deref(), Some("cancel"));
    assert_eq!(close[0].request_id, pending[0].request_id);
    assert_eq!(close[1].scope.as_deref(), Some("close"));
    assert!(!m.selection_modal_open());
}

#[test]
fn preview_changes_owner_and_rejects_late_replies() {
    let mut m = TimelineModel::new();
    control(&mut m, "diff_picker", catalog(""));
    let first = press(&mut m, Right);
    assert_eq!(first[0].scope.as_deref(), Some("preview"));
    assert_eq!(first[0].text.as_deref(), Some("src/a.rs"));
    let next = press(&mut m, Down);
    assert_eq!(next[0].scope.as_deref(), Some("cancel"));
    assert_eq!(next[0].request_id, first[0].request_id);
    assert_eq!(next[1].text.as_deref(), Some("src/job.rs"));
    for (request, expected) in [(&first[0], false), (&next[1], true)] {
        control(
            &mut m,
            "diff_preview",
            json!({"requestId":request.request_id,"path":"src/job.rs","staged":false,"lines":["@@ test","+new","-old"]}),
        );
        let screen = paint(&mut m);
        assert_eq!(screen.contains("+new"), expected);
        assert_eq!(screen.contains("-old"), expected);
    }
    assert!(press(&mut m, Left).is_empty());
    assert!(!paint(&mut m).contains("+new"));
    let pending = press(&mut m, Right);
    assert_eq!(press(&mut m, Left)[0].request_id, pending[0].request_id);
    press(&mut m, End);
    assert!(press(&mut m, Right).is_empty());
    assert_eq!(press(&mut m, Home)[0].text.as_deref(), Some("src/a.rs"));
    m.reset_session_projection();
    assert!(!m.selection_modal_open());
}

#[test]
fn diff_path_completion_preserves_flags_and_mentions() {
    for (input, path, expected, scope) in [
        (
            "/diff u",
            "user's.txt",
            "/diff \"user's.txt\" ",
            Some("diff-path"),
        ),
        (
            "/diff -",
            "-weird.txt",
            "/diff ./-weird.txt ",
            Some("diff-path"),
        ),
        ("/diff s", "src/a.rs", "/diff src/a.rs ", Some("diff-path")),
        (
            "/diff --staged src",
            "src/my file.rs",
            "/diff --staged \"src/my file.rs\" ",
            Some("diff-path"),
        ),
        (
            "read @src",
            "src/my file.rs",
            "read @\"src/my file.rs\" ",
            None,
        ),
    ] {
        let mut menu = FileReferenceMenu::default();
        let mut ta = TextArea::new();
        ta.insert_str(input);
        let action = menu.update(&ta).unwrap();
        assert_eq!(action.scope.as_deref(), scope);
        menu.apply_payload(&json!({"revision":action.revision,"candidates":[{"kind":"file","path":path,"badge":"M +7"}]}));
        assert!(
            menu.render_lines_width(4, 48)[0]
                .to_string()
                .contains("M +7")
        );
        assert!(menu.accept(&mut ta).is_none());
        assert_eq!(ta.text(), expected);
        assert!(menu.update(&ta).is_none());
    }
    for input in [
        "/diff ",
        "/diff   ",
        "/diff --focus ",
        "/diff --staged ",
        "/diff \"   ",
        "/diff --staged",
        "/diff --fo",
        "/diff a --focus",
        "/diff x\ny",
    ] {
        let mut ta = TextArea::new();
        ta.insert_str(input);
        assert!(
            FileReferenceMenu::default().update(&ta).is_none(),
            "{input}"
        );
    }
}

#[test]
fn quoted_directory_keeps_query_active_and_preserves_trailing_flags() {
    let mut menu = FileReferenceMenu::default();
    let mut ta = TextArea::new();
    ta.insert_str("/diff old --focus");
    ta.set_cursor(8);
    let query = menu.update(&ta).unwrap();
    menu.apply_payload(
        &json!({"revision":query.revision,"candidates":[{"kind":"directory","path":"my docs"}]}),
    );
    let next = menu.accept(&mut ta).unwrap();
    assert_eq!(next.scope.as_deref(), Some("diff-path"));
    assert_eq!(next.text.as_deref(), Some("my docs/"));
    menu.apply_payload(
        &json!({"revision":next.revision,"candidates":[{"kind":"file","path":"my docs/a.rs"}]}),
    );
    assert!(menu.accept(&mut ta).is_none());
    assert_eq!(ta.text(), "/diff \"my docs/a.rs\" --focus");
    assert!(menu.update(&ta).is_none());
}

#[test]
fn diff_completion_owns_enter_and_tab() {
    for key in [Enter, Tab] {
        let mut m = TimelineModel::new();
        let mut ta = TextArea::new();
        control(
            &mut m,
            "commands",
            json!({"commands":[{"name":"diff","description":"View changes"}]}),
        );
        m.update_command_menu("/diff");
        assert!(m.menu_open());
        ta.insert_str("/diff s");
        m.update_command_menu(ta.text());
        assert!(!m.menu_open());
        let query = m.update_file_reference(&ta).unwrap();
        control(
            &mut m,
            "file_reference_results",
            json!({"revision":query.revision,"candidates":[{"kind":"file","path":"s.rs"}]}),
        );
        assert!(m.file_reference_open());
        let actions = send(&mut m, &mut ta, key);
        if key == Tab {
            assert!(actions.is_empty());
            assert_eq!(ta.text(), "/diff s.rs ");
        } else {
            assert_eq!(actions[0].r#type, "command-submit");
            assert_eq!(actions[0].line.as_deref(), Some("/diff s.rs"));
        }
    }
}

fn tail(orca: bool, delivery: bool) -> TimelineModel {
    tail_with_changes(orca, delivery, None, Some("raw/a.rs"))
}

fn tail_with_changes(
    orca: bool,
    delivery: bool,
    changes: Option<Value>,
    expected: Option<&str>,
) -> TimelineModel {
    let mut m = TimelineModel::new();
    let mut env = m.terminal_env();
    env.orca = orca;
    m.set_terminal_env(env);
    control(
        &mut m,
        "display_config",
        json!({"preset":"verbose","items":{"deliverables":true,"tools":true,"assistant":true,"turnBoundary":true}}),
    );
    m.apply(&PresentationEvent::new(
        1,
        "turn",
        json!({"turn":1,"boundary":"start"}),
    ));
    m.apply(&PresentationEvent::new(
        2,
        "assistant_message",
        json!({"content":"done"}),
    ));
    let mut end = json!({"turn":1,"boundary":"end","reason":{"kind":"completed"},"hasFinalAssistantText":true});
    if delivery {
        end["deliverables"] = json!([{"path":"raw/a.rs","description":"Label"}]);
    } else {
        end["changes"] = changes.unwrap_or_else(|| json!({
            "turn":1, "seq":2, "token":"live", "snapshot":true, "total":1, "added":1, "deleted":0,
            "files":[{"path":"raw/a.rs", "display":"Label", "added":1, "deleted":0,
                "binary":false, "oversized":false, "previewable":true, "presented":false}]
        }));
    }
    m.apply(&PresentationEvent::new(3, "turn", end));
    m.fullscreen_mut().set_focus(FullscreenFocus::Timeline);
    for _ in 0..5 {
        if selected(&m).title.contains("Label")
            || m.fullscreen().selected_actionable_file().is_some()
        {
            break;
        }
        m.fullscreen_mut().move_selection(-1);
    }
    if !delivery {
        assert!(m.fullscreen().selected_actionable_file().is_none());
        assert!(selected(&m).collapsed);
        assert!(press(&mut m, Enter).is_empty());
        assert!(!selected(&m).collapsed);
        press(&mut m, Down);
    }
    assert_eq!(
        m.fullscreen().selected_actionable_file(),
        expected,
        "{}",
        selected(&m).title
    );
    m
}

fn selected(m: &TimelineModel) -> &dsh_build_tui::fullscreen::FullscreenNode {
    m.fullscreen()
        .nodes()
        .iter()
        .find(|node| Some(node.id) == m.fullscreen().selected_id())
        .unwrap()
}

fn deliveries(minimal: bool) -> TimelineModel {
    let mut m = TimelineModel::new();
    let mut env = m.terminal_env();
    env.orca = true;
    m.set_terminal_env(env);
    control(
        &mut m,
        "display_config",
        json!({"preset":"verbose","items":{"deliverables":true}}),
    );
    if minimal {
        control(&mut m, "screen_mode", json!({"mode":"minimal"}));
    }
    m.apply(&PresentationEvent::new(
        1,
        "turn",
        json!({"turn":1,"boundary":"start"}),
    ));
    m.apply(&PresentationEvent::new(
        2,
        "turn",
        json!({"turn":1,"boundary":"end",
        "reason":{"kind":"completed"}, "deliverables":[
            {"path":"docs/a.rs","description":"First"}, {"path":"raw/b.rs","description":"Last"}
        ]}),
    ));
    m
}

#[test]
fn restored_delivery_titles_follow_the_first_status_locale() {
    use dsh_build_tui::i18n::{Locale, set_locale};

    for single in [false, true] {
        set_locale(Locale::En);
        let mut m = if single {
            tail(true, true)
        } else {
            deliveries(false)
        };
        for (revision, language, expected) in [
            (1, "en", "Delivered · "),
            (2, "zh", "交付文件 · "),
            (3, "en", "Delivered · "),
        ] {
            control(
                &mut m,
                "status_snapshot",
                json!({"revision":revision,"values":{"locale":language}}),
            );
            let label = match (single, language) {
                (true, _) => "a.rs · Label",
                (_, "zh") => "2 个文件",
                _ => "2 files",
            };
            let title = format!("{expected}{label}");
            let view = m.fullscreen_mut().viewport(100, 30);
            assert!(
                view.rows.iter().any(|r| r.to_string().contains(&title)),
                "{title}"
            );
        }
        let history = m.fullscreen_mut().take_pure_history();
        set_locale(Locale::Zh);
        let mut restored = TimelineModel::new();
        control(
            &mut restored,
            "display_config",
            json!({"items":{"deliverables":true}}),
        );
        restored.fullscreen_mut().restore_pure_history(history);
        let view = restored.fullscreen_mut().viewport(100, 30);
        assert!(
            view.rows
                .iter()
                .any(|row| row.to_string().contains("交付文件 · "))
        );
    }
}

#[test]
fn delivery_group_handles_disclosure_and_only_children_dispatch_file_actions() {
    use dsh_build_tui::shortcuts::ShortcutRegistry;

    let active_enter = |m: &TimelineModel| {
        ShortcutRegistry::new(m.shortcut_context())
            .groups()
            .into_iter()
            .flat_map(|(_, rows)| rows)
            .find(|(keys, _, active)| *active && keys.starts_with("Enter"))
            .unwrap()
    };
    let mut m = deliveries(false);
    m.fullscreen_mut().set_focus(FullscreenFocus::Timeline);
    m.fullscreen_mut().jump_end();
    assert_eq!(m.fullscreen().selected_actionable_file(), Some("raw/b.rs"));
    assert_eq!(active_enter(&m).0, "Enter / o");
    file(&press(&mut m, Enter), "raw/b.rs", "diff", None);
    press(&mut m, Up);
    file(&press(&mut m, Char('o')), "docs/a.rs", "open", None);
    press(&mut m, Up);
    let group = selected(&m).id;
    assert_eq!(active_enter(&m).1, "sc.focus_fold");
    assert!(m.fullscreen().selected_actionable_file().is_none());
    for key in [Enter, Right, Left, Char('e')] {
        assert!(press(&mut m, key).is_empty());
        assert_eq!(selected(&m).id, group);
        assert_eq!(selected(&m).collapsed, matches!(key, Enter | Left));
    }
    press(&mut m, Down);
    file(&press(&mut m, Enter), "docs/a.rs", "diff", None);
}

#[test]
fn minimal_delivery_tree_uses_the_same_print_once_block_live_and_after_replay() {
    let mut outputs = Vec::new();
    for minimal in [true, false] {
        let mut m = deliveries(minimal);
        if !minimal {
            control(&mut m, "screen_mode", json!({"mode":"minimal"}));
        }
        let output = m
            .take_commits(80)
            .into_iter()
            .flat_map(|block| block.lines)
            .map(|line| line.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            output.contains("├─ docs/a.rs · First\n└─ raw/b.rs · Last"),
            "{output}"
        );
        assert_eq!(output.matches("交付文件").count(), 1, "{output}");
        outputs.push(output);
        control(&mut m, "screen_mode", json!({"mode":"fullscreen"}));
        control(&mut m, "screen_mode", json!({"mode":"minimal"}));
        assert!(
            m.take_commits(80)
                .iter()
                .flat_map(|b| &b.lines)
                .all(|l| !l.to_string().contains("a.rs"))
        );
    }
    assert_eq!(outputs[0], outputs[1]);
}

#[test]
fn orca_keys_preserve_preview_and_fork() {
    for delivery in [false, true] {
        let mut m = tail(true, delivery);
        control(
            &mut m,
            "status_snapshot",
            json!({"revision":1, "values":{"forkAllowed":true}}),
        );
        file(&press(&mut m, Enter), "raw/a.rs", "diff", None);
        file(&press(&mut m, Char('o')), "raw/a.rs", "open", None);
        assert!(press(&mut m, Right).is_empty());
        assert!(!selected(&m).collapsed);
        file(&press(&mut m, Enter), "raw/a.rs", "diff", None);
        file(&press(&mut m, Char('o')), "raw/a.rs", "open", None);
        assert!(press(&mut m, Left).is_empty());
        assert!(selected(&m).collapsed);
        let mut ta = TextArea::new();
        assert!(send(&mut m, &mut ta, Char('j')).is_empty());
        assert_eq!(ta.text(), "j");
        assert_eq!(m.fullscreen_focus(), FullscreenFocus::Composer);
        m.fullscreen_mut().set_focus(FullscreenFocus::Timeline);
        let mut ta = TextArea::new();
        assert!(send(&mut m, &mut ta, Char('f')).is_empty());
        assert_eq!(ta.text(), "f");
        m.fullscreen_mut().set_focus(FullscreenFocus::Timeline);
        m.fullscreen_mut()
            .move_selection(if delivery { -1 } else { -2 });
        let fork = press(&mut m, Char('f'));
        assert_eq!(fork[0].r#type, "fork-apply");
        assert_eq!(fork[0].boundary, Some(3));
    }
}

#[test]
fn plain_terminal_keeps_local_file_behavior() {
    for delivery in [false, true] {
        for ch in ['j', 'o'] {
            let mut m = tail(false, delivery);
            let mut ta = TextArea::new();
            assert!(send(&mut m, &mut ta, Char(ch)).is_empty());
            assert_eq!(ta.text(), ch.to_string());
        }
        let mut m = tail(false, delivery);
        assert!(press(&mut m, Enter).is_empty());
        assert!(m.fullscreen().viewer().is_some() || !selected(&m).collapsed);
    }
}

#[test]
fn plugin_payloads_drive_doctor_picker_preview_and_turn_actions() {
    let output = std::process::Command::new("../../scripts/host/run")
        .args([
            "node",
            "../../packages/dsh-build-plugin/tests/ux-contract.mjs",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let mut events: Value = serde_json::from_slice(&output.stdout).unwrap();
    let mut m = TimelineModel::new();
    control(&mut m, "doctor", events["doctor"].take());
    press(&mut m, Down);
    let copy = press(&mut m, Char('c'));
    assert_eq!(copy[0].r#type, "copy");
    assert_eq!(copy[0].text.as_deref(), Some("orca agent hooks on"));
    press(&mut m, Esc);

    control(&mut m, "diff_picker", events["diff_picker"].take());
    file(&press(&mut m, Enter), "raw/a.rs", "diff", Some(false));
    let toast = json!({"text":"Opened", "outcome":"success", "toast":true});
    control(&mut m, "command_result", toast.clone());
    let preview = press(&mut m, Right);
    assert_eq!(events["diff_preview"]["requestId"], "contract");
    events["diff_preview"]["requestId"] = json!(preview[0].request_id);
    control(&mut m, "diff_preview", events["diff_preview"].take());
    assert!(paint(&mut m).contains("+new"));

    let captured = events["changes"]["files"][0]["path"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(std::path::Path::new(&captured).is_absolute() && captured.ends_with("/raw/a.rs"));
    let mut timeline =
        tail_with_changes(true, false, Some(events["changes"].take()), Some(&captured));
    control(&mut timeline, "command_result", toast);
    file(&press(&mut timeline, Char('o')), &captured, "open", None);
}

#[test]
fn bare_diff_accepts_keys_as_soon_as_the_sheet_opens() {
    let mut m = TimelineModel::new();
    control(
        &mut m,
        "commands",
        json!({"commands":[
            {"name":"diff","description":"Diff","takesOverInput":true,"submitBare":true}
        ]}),
    );
    m.arm_pending_input_ownership_if_takes_over("/diff");
    assert!(m.pending_input_ownership_for_tests().is_some());
    control(&mut m, "diff_picker", catalog(""));
    file(&press(&mut m, Enter), "src/a.rs", "diff", Some(false));
}

#[test]
fn all_mode_uses_selected_index_and_shows_compact_preview() {
    let mut m = TimelineModel::new();
    let mut data = catalog("");
    data["entries"][0]["staged"] = json!(true);
    control(&mut m, "diff_picker", data);
    file(&press(&mut m, Enter), "src/a.rs", "diff", Some(true));
    let actions = press(&mut m, Right);
    assert_eq!(actions[0].values.as_ref().unwrap()["staged"], true);
    control(
        &mut m,
        "diff_preview",
        json!({"requestId":actions[0].request_id,"path":"src/a.rs","staged":true,"lines":["@@ test","+added"]}),
    );
    assert!(paint_height(&mut m, 10).contains("+added"));
    file(&press(&mut m, Enter), "src/a.rs", "diff", Some(true));
}

#[test]
fn closed_refresh_cannot_reopen_picker() {
    let mut m = TimelineModel::new();
    control(&mut m, "diff_picker", catalog(""));
    press(&mut m, Char('s'));
    press(&mut m, Esc);
    let mut data = catalog("");
    data["revision"] = json!(2);
    data["staged"] = json!(true);
    data["entries"] = json!([]);
    control(&mut m, "diff_picker", data.clone());
    assert!(!m.selection_modal_open());
    data["revision"] = json!(3);
    control(&mut m, "diff_picker", data);
    assert!(m.selection_modal_open());
}

#[test]
fn legacy_change_display_is_not_a_file_target() {
    let changes = json!({
        "turn":1, "seq":2, "token":"live", "snapshot":true, "total":1, "added":1, "deleted":0,
        "files":[{"display":"Label", "added":1, "deleted":0, "binary":false,
            "oversized":false, "previewable":false, "presented":false}]
    });
    let mut m = tail_with_changes(true, false, Some(changes), None);
    assert!(selected(&m).title.contains("Label"));
    for key in [Enter, Char('j'), Char('o')] {
        assert!(press(&mut m, key).iter().all(|a| a.r#type != "orca-file"));
    }
}

#[test]
fn tab_then_enter_submits_bare_commands_without_a_second_menu() {
    for name in [
        "diff",
        "side",
        "btw",
        "thinking",
        "model",
        "effort",
        "resume",
        "sessions",
        "fork",
        "shell",
        "team",
        "copy",
        "login",
        "plan",
        "permission",
    ] {
        let mut m = TimelineModel::new();
        let mut ta = TextArea::new();
        let mut entries = vec![
            json!({"name":name,"description":"bare","input":{"hint":"optional"},"submitBare":true}),
        ];
        if matches!(name, "side" | "btw") {
            entries.push(json!({"name":format!("{name} new"),"description":"child"}));
        }
        control(&mut m, "commands", json!({"commands":entries}));
        ta.insert_str(&format!("/{}", &name[..2]));
        m.update_command_menu(ta.text());
        assert!(send(&mut m, &mut ta, Tab).is_empty());
        assert_eq!(ta.text(), format!("/{name} "));
        m.update_command_menu(ta.text());
        assert!(!m.menu_open());
        assert!(m.update_file_reference(&ta).is_none() && !m.file_reference_open());
        let actions = send(&mut m, &mut ta, Enter);
        if name == "shell" {
            assert_eq!(actions[0].r#type, "shell-execute");
            continue;
        }
        assert_eq!(actions[0].r#type, "command-submit", "{name}");
        assert_eq!(
            actions[0].line.as_deref().unwrap().trim_end(),
            format!("/{name}")
        );
        if matches!(name, "side" | "btw") {
            m.update_command_menu(&format!("/{name} n"));
            assert!(m.menu_open());
        }
    }
}

#[test]
fn leading_dash_directory_requeries_without_dot_prefix() {
    for path in ["-dir", "-my dir"] {
        let mut menu = FileReferenceMenu::default();
        let mut ta = TextArea::new();
        ta.insert_str("/diff --focus -");
        let q = menu.update(&ta).unwrap();
        menu.apply_payload(
            &json!({"revision":q.revision,"candidates":[{"kind":"directory","path":path}]}),
        );
        assert_eq!(menu.accept(&mut ta).unwrap().text, Some(format!("{path}/")));
    }
}

#[test]
fn file_shortcuts_follow_orca_selection_in_card_and_footer() {
    for delivery in [false, true] {
        for orca in [false, true] {
            let mut m = tail(orca, delivery);
            let id = m.fullscreen().selected_id();
            let viewport = m.fullscreen_mut().viewport(120, 30);
            let card = viewport
                .rows
                .iter()
                .zip(viewport.row_node_ids)
                .find(|(r, node)| *node == id && r.to_string().contains("Label"))
                .unwrap()
                .0
                .to_string();
            let footer = m.bottom_bar_lines(120, true)[0].to_string();
            for text in [card, footer] {
                assert_eq!(
                    text.contains("←→")
                        && text.contains("Enter")
                        && !text.contains("j ")
                        && text.contains("o "),
                    orca,
                    "{text}"
                );
            }
            assert!(
                m.fullscreen_mut()
                    .viewport(32, 30)
                    .rows
                    .iter()
                    .all(|r| r.width() <= 32)
            );
            m.fullscreen_mut().move_selection(-1);
            assert!(
                !m.bottom_bar_lines(120, true)[0]
                    .to_string()
                    .contains("Diff")
            );
        }
    }
}

#[test]
fn current_git_preview_distinguishes_limits_from_missing_comparisons() {
    use dsh_build_tui::i18n::{Locale, k, set_locale, tr};
    set_locale(Locale::En);
    for (reason, label) in [
        ("restricted", k::CHANGE_RESTRICTED),
        ("oversized", k::CHANGE_OVERSIZED),
        ("binary", k::CHANGE_BINARY),
        ("no-text", k::CHANGE_NO_TEXT),
        ("no-git", k::CHANGE_NO_GIT),
        ("incomplete", k::CHANGE_INCOMPLETE),
    ] {
        for lazy in [false, true] {
            let mut m = TimelineModel::new();
            let mut data = catalog("job");
            if !lazy {
                data["entries"][1]["previewable"] = json!(false);
                data["entries"][1]["unavailable"] = json!(reason);
            }
            control(&mut m, "diff_picker", data);
            assert!(paint(&mut m).contains(tr(k::DIFF_TITLE)));
            let actions = press(&mut m, Right);
            if lazy {
                control(
                    &mut m,
                    "diff_preview",
                    json!({
                        "requestId":actions[0].request_id, "path":"src/job.rs", "staged":false,
                        "lines":[], "unavailable":reason
                    }),
                );
            } else {
                assert!(actions.is_empty());
            }
            for height in [10, 30] {
                let frame = paint_height(&mut m, height);
                assert!(frame.contains(tr(label)), "{reason} · {height} · {frame}");
            }
        }
    }
}

#[test]
fn historical_change_unavailability_keeps_the_turn_and_never_supplies_a_git_preview() {
    use dsh_build_tui::i18n::{k, tr};
    for (reason, key) in [
        ("released", k::CHANGE_RELEASED),
        ("incomplete", k::CHANGE_INCOMPLETE),
    ] {
        let mut m = TimelineModel::new();
        m.apply(&PresentationEvent::new(
            1,
            "turn",
            json!({"turn":1,"boundary":"start"}),
        ));
        m.apply(&PresentationEvent::new(
            3,
            "turn",
            json!({
                "turn":1,"boundary":"end","reason":{"kind":"completed"},
                "changes":{"turn":1,"seq":2,"unavailable":reason}
            }),
        ));
        let notice = m
            .fullscreen()
            .nodes()
            .iter()
            .find(|n| n.title.contains(tr(k::CHANGE_HISTORY)))
            .unwrap();
        assert!(notice.title.contains(tr(key)));
        assert!(notice.body.contains("/diff"));
        assert!(m.fullscreen().selected_actionable_file().is_none());
    }
    for (reason, key) in [
        ("restricted", k::CHANGE_RESTRICTED),
        ("oversized", k::CHANGE_OVERSIZED),
        ("binary", k::CHANGE_BINARY),
    ] {
        let data = json!({"turn":1,"seq":2,"token":"live","snapshot":true,"total":1,"added":1,"deleted":0,
            "files":[{"path":"/original/a","display":"Label","added":1,"deleted":0,"presented":false,
                "previewable":false,"unavailable":reason,"binary":reason=="binary","oversized":reason=="oversized"}]
        });
        let mut m = tail_with_changes(true, false, Some(data), Some("/original/a"));
        assert!(press(&mut m, Right).is_empty());
        assert_eq!(selected(&m).body, tr(key));
    }
}
