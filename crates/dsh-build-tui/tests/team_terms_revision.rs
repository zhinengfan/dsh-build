//! Regression coverage for the Team terms / columns / compact layout revision.

use std::io::{self, Write};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use dsh_build_tui::SharedState;
use dsh_build_tui::dto::{PresentationEvent, TuiAction, kind};
use dsh_build_tui::i18n::{self, Locale};
use dsh_build_tui::terminal::Terminal;
use dsh_build_tui::tui::{TimelineModel, handle_key, render_frame};
use ratatui::TerminalOptions;
use ratatui::Viewport;
use ratatui::backend::{Backend, ClearType, WindowSize};
use ratatui::layout::{Position, Rect, Size};
use serde_json::json;
use unicode_width::UnicodeWidthChar;
use xai_ratatui_textarea::TextArea;

struct FrameBackend {
    buf: ratatui::buffer::Buffer,
}

impl FrameBackend {
    fn new(width: u16, height: u16) -> Self {
        Self {
            buf: ratatui::buffer::Buffer::empty(Rect::new(0, 0, width, height)),
        }
    }
    fn rows(&self) -> Vec<String> {
        (0..self.buf.area.height)
            .map(|y| {
                (0..self.buf.area.width)
                    .map(|x| self.buf[(x, y)].symbol().to_string())
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect()
    }
    fn cell_row(&self, y: u16) -> Vec<String> {
        (0..self.buf.area.width)
            .map(|x| self.buf[(x, y)].symbol().to_string())
            .collect()
    }
}

impl Backend for FrameBackend {
    type Error = io::Error;
    fn draw<'a, I>(&mut self, content: I) -> io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a ratatui::buffer::Cell)>,
    {
        let area = self.buf.area;
        for (x, y, cell) in content {
            if x < area.width && y < area.height {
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
        Ok(Position::new(0, 0))
    }
    fn set_cursor_position<P: Into<Position>>(&mut self, _: P) -> io::Result<()> {
        Ok(())
    }
    fn clear(&mut self) -> io::Result<()> {
        self.buf.reset();
        Ok(())
    }
    fn clear_region(&mut self, _: ClearType) -> io::Result<()> {
        self.buf.reset();
        Ok(())
    }
    fn append_lines(&mut self, _: u16) -> io::Result<()> {
        Ok(())
    }
    fn size(&self) -> io::Result<Size> {
        Ok(self.buf.area.as_size())
    }
    fn window_size(&mut self) -> io::Result<WindowSize> {
        Ok(WindowSize {
            columns_rows: self.buf.area.as_size(),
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

fn ev(seq: u32, kind_name: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(seq, kind_name, payload)
}

fn control(kind_name: &str, payload: serde_json::Value) -> PresentationEvent {
    PresentationEvent::new(u32::MAX, kind_name, payload).with_control(true)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn press_raw(
    model: &mut TimelineModel,
    textarea: &mut TextArea,
    event: KeyEvent,
) -> Vec<TuiAction> {
    let shared = SharedState::new();
    handle_key(&event, &shared, textarea, model);
    shared.sink.lock().unwrap().drain()
}

fn press(model: &mut TimelineModel, textarea: &mut TextArea, event: KeyEvent) -> Vec<String> {
    press_raw(model, textarea, event)
        .into_iter()
        .map(|action| action.r#type)
        .collect()
}

fn rendered(model: &mut TimelineModel, width: u16, height: u16) -> FrameBackend {
    let mut terminal = Terminal::with_options(
        FrameBackend::new(width, height),
        TerminalOptions {
            viewport: Viewport::Fullscreen,
        },
    )
    .expect("terminal");
    let mut textarea = TextArea::new();
    let mut state = xai_ratatui_textarea::TextAreaState::default();
    render_frame(&mut terminal, model, &mut textarea, &mut state, true).expect("frame");
    terminal.backend().clone_rows()
}

impl Clone for FrameBackend {
    fn clone(&self) -> Self {
        Self {
            buf: self.buf.clone(),
        }
    }
}

impl FrameBackend {
    fn clone_rows(&self) -> Self {
        self.clone()
    }
}

fn copy_text(rows: &[String]) -> String {
    rows.join("\n")
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect()
}

fn plain_screen(rows: &[String]) -> String {
    copy_text(rows)
        .replace(['│', '╭', '╮', '╰', '╯'], "")
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect()
}

fn open_team(model: &mut TimelineModel) {
    let mut textarea = TextArea::new();
    press(
        model,
        &mut textarea,
        KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL),
    );
}

fn snapshot(
    rev: u64,
    members: serde_json::Value,
    jobs: serde_json::Value,
    tasks: serde_json::Value,
    capacity: serde_json::Value,
) -> PresentationEvent {
    control(
        kind::WORK_SURFACE_SNAPSHOT,
        json!({
            "sessionId": "parent", "generation": 1, "revision": rev, "initial": false,
            "jobs": jobs, "subagents": members,
            "team": { "available": true, "enabled": true, "saving": false,
                      "mode": {"revision": rev, "profile": "demo", "access": "available", "stage": "idle"},
                      "tasks": tasks, "capacity": capacity }
        }),
    )
}

fn status_locale(rev: u64, code: &str) -> PresentationEvent {
    control(
        kind::STATUS_SNAPSHOT,
        json!({ "revision": rev, "asOfSeq": 0, "values": { "locale": code } }),
    )
}

fn marker_cell_end(row: &[String], needle: &str) -> usize {
    marker_cell_x(row, needle) + unicode_width::UnicodeWidthStr::width(needle)
}

fn marker_cell_x(row: &[String], needle: &str) -> usize {
    let mut visible: Vec<(char, usize)> = Vec::new();
    let mut x = 0;
    while x < row.len() {
        let symbol = row[x].as_str();
        let Some(ch) = symbol.chars().next() else {
            x += 1;
            continue;
        };
        visible.push((ch, x));
        x += UnicodeWidthChar::width(ch).unwrap_or(1).max(1);
    }
    let needle: Vec<char> = needle.chars().collect();
    for start in 0..visible.len() {
        if visible.len() - start < needle.len() {
            break;
        }
        if visible[start..start + needle.len()]
            .iter()
            .map(|(ch, _)| *ch)
            .eq(needle.iter().copied())
        {
            return visible[start].1;
        }
    }
    panic!("needle {needle:?} not found in {row:?}");
}

fn visible_row(cells: &[String]) -> String {
    let mut out = String::new();
    let mut x = 0;
    while x < cells.len() {
        let symbol = cells[x].as_str();
        let Some(ch) = symbol.chars().next() else {
            x += 1;
            continue;
        };
        out.push_str(symbol);
        x += UnicodeWidthChar::width(ch).unwrap_or(1).max(1);
    }
    out
}

/// Text rows inside the Team detail/help dialog (excludes borders, blank
/// lines and the Esc footer). Used to assert exact last-line content instead
/// of substring markers such as `END10` inside `END10_DESC`.
fn detail_body_lines(frame: &FrameBackend) -> Vec<String> {
    frame
        .rows()
        .iter()
        .filter_map(|line| {
            let parts: Vec<&str> = line.split('│').collect();
            if parts.len() < 2 {
                return None;
            }
            let text = parts[1].replace('▏', "").trim().to_string();
            if text.is_empty()
                || text.starts_with("Esc ")
                || text.starts_with("Ctrl+X ")
                || text.starts_with("? / Esc")
                || text.starts_with("Enter ")
            {
                None
            } else {
                Some(text.strip_prefix("ID ").unwrap_or(&text).trim().to_owned())
            }
        })
        .collect()
}

fn back_hint(is_task: bool) -> &'static str {
    if is_task {
        "Esc返回上一层"
    } else {
        "Esc返"
    }
}

#[test]
fn member_groups_activity_mapping_and_singular_footer() {
    i18n::set_locale(Locale::Zh);
    let members = json!([
        { "id": "resident-idle", "kind": "child", "label": "驻留空闲", "mode": "continuable",
          "residency": "resident", "activity": "inactive", "turn": "idle" },
        { "id": "resident-running", "kind": "child", "label": "驻留运行", "mode": "continuable",
          "residency": "resident", "activity": "running", "turn": "running" },
        { "id": "resident-output", "kind": "child", "label": "驻留输出", "mode": "continuable",
          "residency": "resident", "activity": "running", "turn": "output" },
        { "id": "restart", "kind": "child", "label": "重启无驻留", "mode": "one-shot",
          "residency": null, "activity": "inactive" },
        { "id": "active", "kind": "child", "label": "无驻留活动", "mode": "external",
          "residency": null, "activity": "running" },
        { "id": "idle", "kind": "child", "label": "明确空闲", "mode": "continuable",
          "activity": "idle" },
        { "id": "missing", "kind": "child", "label": "缺失活动", "mode": "continuable" },
        { "id": "new", "kind": "child", "label": "新活动值", "mode": "continuable",
          "activity": "starting", "residency": "mystery" },
        { "id": "exited", "kind": "child", "label": "已退出成员", "mode": "continuable",
          "residency": "exited", "activity": "running", "turn": "idle" }
    ]);
    let mut model = TimelineModel::new();
    model.apply(&snapshot(
        1,
        members,
        json!([]),
        json!([]),
        json!({"running": 2, "limit": 8}),
    ));
    open_team(&mut model);
    let screen = copy_text(&rendered(&mut model, 130, 40).rows());
    for expected in [
        "驻留中(3)",
        "驻留未知(3)",
        "只读委派(2)",
        "已退出(1)",
        "驻留空闲空闲",
        "驻留运行运行中",
        "驻留输出输出中",
        "重启无驻留暂无活动",
        "无驻留活动运行中",
        "明确空闲空闲",
        "缺失活动未知",
        "新活动值未知",
    ] {
        assert!(screen.contains(expected), "missing {expected}: {screen}");
    }
    assert!(!screen.contains("未驻留"), "{screen}");
    assert!(!screen.contains("未确认"), "{screen}");
    assert!(!screen.contains("busy"), "{screen}");
    assert!(
        !screen.contains("可继续"),
        "mode is not in member rows: {screen}"
    );
    assert!(!screen.contains("Sessionactivity"), "{screen}");
    assert!(
        !screen.contains("[驻留"),
        "inline residency badge removed: {screen}"
    );
    // Exited rows never report current activity.
    let raw_rows = rendered(&mut model, 130, 40).rows();
    let compact = |line: &str| {
        line.chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
    };
    let exited_row = raw_rows
        .iter()
        .find(|line| compact(line).contains("已退出成员"))
        .expect("exited row");
    let exited_row = compact(exited_row);
    assert!(
        !exited_row.contains("空闲") && !exited_row.contains("运行中"),
        "{exited_row}"
    );
    // Footer counts use the same member/running wording and English singulars;
    // exited rows never contribute to the live running count.
    assert!(
        screen.contains("2成员运行中") && screen.contains("1外部委派运行中"),
        "{screen}"
    );
    i18n::set_locale(Locale::En);
    let en = copy_text(&rendered(&mut model, 130, 40).rows());
    for expected in [
        "Resident(3)",
        "Residencyunknown(3)",
        "Read-onlydelegations(2)",
        "Exited(1)",
        "Streaming",
        "Running",
        "Noactivity",
        "Idle",
        "2membersrunning",
        "Externalrunning·1",
    ] {
        assert!(en.contains(expected), "missing {expected}: {en}");
    }
    assert!(!en.contains("1members"), "{en}");
    // 1 member/1 command singular.
    let mut one = TimelineModel::new();
    one.apply(&snapshot(
        1,
        json!([{ "id": "a", "kind": "child", "label": "A", "activity": "running", "mode": "continuable" }]),
        json!([{ "id": "j", "kind": "bash", "label": "sleep 60", "status": "running", "origin": "tool", "owner": "parent", "scope": "current" }]),
        json!([]),
        json!({"running": 1, "limit": 8}),
    ));
    let line = one.work_running_line(80).expect("running line");
    let text = line.to_string();
    assert!(
        text.contains("1 member running") && text.contains("1 command running"),
        "{text}"
    );
    i18n::set_locale(Locale::Zh);
    let zh = one.work_running_line(80).unwrap().to_string();
    assert!(
        zh.contains("1 成员运行中") && zh.contains("1 命令运行中"),
        "{zh}"
    );
}

#[test]
fn transcript_header_maps_activity_and_localizes_mode() {
    i18n::set_locale(Locale::Zh);
    let cases = [
        ("running", "continuable", "成员 · 只读", "运行中"),
        ("inactive", "one-shot", "一次性 · 只读", "暂无活动"),
        ("idle", "external", "外部 · 只读", "空闲"),
        ("", "mysterious", "未知", "未知"),
        ("new-state", "continuable", "成员 · 只读", "未知"),
    ];
    for (activity, mode, mode_label, activity_label) in cases {
        let mut model = TimelineModel::new();
        model.apply(&control(
            kind::CHAT_START,
            json!({"sessionId": "parent", "generation": 1}),
        ));
        model.apply(&snapshot(
            1,
            json!([{ "id": "child", "kind": "child", "label": "worker", "mode": mode, "activity": activity }]),
            json!([]),
            json!([]),
            json!(null),
        ));
        model.apply(
            &control(
                kind::SUBAGENT_TRANSCRIPT,
                json!({
                    "parentSessionId": "parent", "childSessionId": "child", "generation": 1,
                    "revision": 1, "mode": mode, "label": "worker", "activity": activity,
                    "events": [{ "seq": 1, "kind": "user_message", "payload": { "content": "log", "id": "m1" } }]
                }),
            ),
        );
        let lines: Vec<String> = model
            .transcript_lines(100, 10)
            .iter()
            .map(ToString::to_string)
            .collect();
        let header = &lines[0];
        assert!(
            header.contains(&format!("· {mode_label} · {activity_label}")),
            "activity={activity} mode={mode}: {header}"
        );
        assert!(
            !header.contains("驻留中") && !header.contains("未驻留"),
            "{header}"
        );
        assert!(
            !header.contains("continuable")
                && !header.contains("one-shot")
                && !header.contains("external"),
            "{header}"
        );
    }
    i18n::set_locale(Locale::En);
    let mut model = TimelineModel::new();
    model.apply(&control(
        kind::CHAT_START,
        json!({"sessionId": "parent", "generation": 1}),
    ));
    model.apply(&snapshot(
        1,
        json!([{ "id": "child", "kind": "child", "label": "worker", "mode": "continuable", "activity": "idle" }]),
        json!([]),
        json!([]),
        json!(null),
    ));
    model.apply(
        &control(
            kind::SUBAGENT_TRANSCRIPT,
            json!({
                "parentSessionId": "parent", "childSessionId": "child", "generation": 1,
                "revision": 1, "mode": "continuable", "label": "worker", "activity": "idle",
                "events": [{ "seq": 1, "kind": "user_message", "payload": { "content": "log", "id": "m1" } }]
            }),
        ),
    );
    let header = model.transcript_lines(100, 10)[0].to_string();
    assert!(
        header.contains("Read only") && header.contains("Idle"),
        "{header}"
    );
    i18n::set_locale(Locale::Zh);
}

#[test]
fn selection_follows_id_across_groups_fold_and_anomaly() {
    i18n::set_locale(Locale::Zh);
    let members = json!([
        { "id": "a", "kind": "child", "label": "Alpha", "mode": "continuable", "residency": "resident", "turn": "idle" },
        { "id": "b", "kind": "child", "label": "Beta", "mode": "continuable", "residency": "resident", "turn": "idle" },
        { "id": "c", "kind": "child", "label": "Gamma", "mode": "continuable", "residency": "exited" }
    ]);
    let mut model = TimelineModel::new();
    model.apply(&snapshot(
        1,
        members,
        json!([]),
        json!([]),
        json!({"running": 2, "limit": 8}),
    ));
    open_team(&mut model);
    let mut editor = TextArea::new();
    press(&mut model, &mut editor, key(KeyCode::Down)); // Beta
    // Beta becomes exited: selection follows stable ID across groups.
    let moved = json!([
        { "id": "a", "kind": "child", "label": "Alpha", "mode": "continuable", "residency": "resident", "turn": "idle" },
        { "id": "b", "kind": "child", "label": "Beta", "mode": "continuable", "residency": "exited" },
        { "id": "c", "kind": "child", "label": "Gamma", "mode": "continuable", "residency": "exited" }
    ]);
    model.apply(&snapshot(
        2,
        moved,
        json!([]),
        json!([]),
        json!({"running": 2, "limit": 8}),
    ));
    let frame = rendered(&mut model, 120, 30);
    let selected = frame
        .rows()
        .into_iter()
        .find(|line| line.contains("Beta"))
        .expect("Beta row");
    assert!(selected.contains('▎'), "{selected}");
    let actions = press_raw(&mut model, &mut editor, key(KeyCode::Enter));
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].r#type, "subagent-transcript-open");
    assert_eq!(actions[0].child_session_id.as_deref(), Some("b"));
    // Select Beta again (Exited group), fold history: visible fallback Alpha is
    // explicitly reselected and Enter must open Alpha's actual ID, never Beta.
    press(&mut model, &mut editor, key(KeyCode::Home));
    press(&mut model, &mut editor, key(KeyCode::Down));
    let _ = rendered(&mut model, 120, 30);
    press(&mut model, &mut editor, key(KeyCode::Char('h')));
    let fold = rendered(&mut model, 120, 30);
    let fold_text = copy_text(&fold.rows());
    assert!(
        !fold_text.contains("Gamma") && !fold_text.contains("Beta"),
        "{fold_text}"
    );
    let alpha_row = fold
        .rows()
        .into_iter()
        .find(|line| line.contains("Alpha"))
        .expect("fallback Alpha row");
    assert!(
        alpha_row.contains('▎'),
        "fold fallback highlights Alpha: {alpha_row}"
    );
    let actions = press_raw(&mut model, &mut editor, key(KeyCode::Enter));
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].r#type, "subagent-transcript-open");
    assert_eq!(
        actions[0].child_session_id.as_deref(),
        Some("a"),
        "fold fallback opens the actually highlighted member"
    );
    // Expanding keeps the selected visible Alpha, not the hidden Beta.
    press(&mut model, &mut editor, key(KeyCode::Char('h')));
    let expanded = rendered(&mut model, 120, 30);
    let alpha = expanded
        .rows()
        .into_iter()
        .find(|line| line.contains("Alpha"))
        .expect("Alpha row");
    assert!(alpha.contains('▎'), "{alpha}");
    // Anomaly: the selected member disappears; show the invalidation and do not
    // silently open another person.
    press(&mut model, &mut editor, key(KeyCode::Home));
    press(&mut model, &mut editor, key(KeyCode::Down)); // Beta
    let shrunk = json!([
        { "id": "a", "kind": "child", "label": "Alpha", "mode": "continuable", "residency": "resident", "turn": "idle" }
    ]);
    model.apply(&snapshot(
        3,
        shrunk.clone(),
        json!([]),
        json!([]),
        json!({"running": 1, "limit": 8}),
    ));
    let after = copy_text(&rendered(&mut model, 120, 30).rows());
    assert!(
        after.contains("所选条目已不在列表") && after.contains("重新选择"),
        "{after}"
    );
    let actions = press(&mut model, &mut editor, key(KeyCode::Enter));
    assert!(
        actions.is_empty(),
        "stale selection must not open a different member: {actions:?}"
    );
    let node = rendered(&mut model, 120, 30);
    assert!(
        !node.rows().iter().any(|line| line.contains('▎')),
        "{:?}",
        node.rows()
    );
    // A later snapshot must not silently rebind the stale cursor to a row that
    // happens to occupy the same index.
    model.apply(&snapshot(
        4,
        shrunk,
        json!([]),
        json!([]),
        json!({"running": 1, "limit": 8}),
    ));
    let later = copy_text(&rendered(&mut model, 120, 30).rows());
    assert!(later.contains("所选条目已不在列表"), "{later}");
    let actions = press(&mut model, &mut editor, key(KeyCode::Enter));
    assert!(
        actions.is_empty(),
        "stale persists across snapshots until user input: {actions:?}"
    );
    // Explicit keyboard reselect clears stale and opens the actual Alpha.
    press(&mut model, &mut editor, key(KeyCode::Down));
    let reselected = rendered(&mut model, 120, 30);
    let alpha = reselected
        .rows()
        .into_iter()
        .find(|line| line.contains("Alpha"))
        .expect("Alpha row");
    assert!(alpha.contains('▎'), "{alpha}");
    let actions = press_raw(&mut model, &mut editor, key(KeyCode::Enter));
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].r#type, "subagent-transcript-open");
    assert_eq!(actions[0].child_session_id.as_deref(), Some("a"));
}

#[test]
fn fold_history_fallback_and_reopen_keep_echo_and_open_echo_id() {
    i18n::set_locale(Locale::Zh);
    let before = json!([
        { "id": "atlas", "kind": "child", "label": "Atlas", "mode": "continuable", "residency": "resident", "turn": "idle" },
        { "id": "birch", "kind": "child", "label": "Birch", "mode": "continuable", "residency": "resident", "turn": "idle" },
        { "id": "cedar", "kind": "child", "label": "Cedar", "mode": "continuable", "turn": "idle" },
        { "id": "delta", "kind": "child", "label": "Delta", "mode": "continuable", "turn": "idle" },
        { "id": "echo", "kind": "child", "label": "Echo", "mode": "continuable", "turn": "idle" },
        { "id": "fox", "kind": "child", "label": "Fox", "mode": "continuable", "residency": "exited" },
        { "id": "gale", "kind": "child", "label": "Gale", "mode": "continuable", "residency": "exited" }
    ]);
    let after_birch_exits = json!([
        { "id": "atlas", "kind": "child", "label": "Atlas", "mode": "continuable", "residency": "resident", "turn": "idle" },
        { "id": "birch", "kind": "child", "label": "Birch", "mode": "continuable", "residency": "exited" },
        { "id": "cedar", "kind": "child", "label": "Cedar", "mode": "continuable", "turn": "idle" },
        { "id": "delta", "kind": "child", "label": "Delta", "mode": "continuable", "turn": "idle" },
        { "id": "echo", "kind": "child", "label": "Echo", "mode": "continuable", "turn": "idle" },
        { "id": "fox", "kind": "child", "label": "Fox", "mode": "continuable", "residency": "exited" },
        { "id": "gale", "kind": "child", "label": "Gale", "mode": "continuable", "residency": "exited" }
    ]);
    let mut model = TimelineModel::new();
    model.apply(&snapshot(
        1,
        before,
        json!([]),
        json!([]),
        json!({"running": 2, "limit": 8}),
    ));
    open_team(&mut model);
    let mut editor = TextArea::new();
    press(&mut model, &mut editor, key(KeyCode::Down)); // Birch
    model.apply(&snapshot(
        2,
        after_birch_exits,
        json!([]),
        json!([]),
        json!({"running": 2, "limit": 8}),
    ));
    let selected = rendered(&mut model, 110, 26);
    assert!(
        selected
            .rows()
            .into_iter()
            .find(|line| line.contains("Birch"))
            .is_some_and(|line| line.contains('▎')),
        "Birch stays selected after moving to Exited"
    );
    press(&mut model, &mut editor, key(KeyCode::Char('h')));
    let folded = rendered(&mut model, 110, 26);
    let folded_rows = folded.rows();
    assert!(
        folded_rows
            .iter()
            .find(|line| line.contains("Echo"))
            .is_some_and(|line| line.contains('▎')),
        "folding selected exited Birch falls back visibly to Echo: {folded_rows:?}"
    );
    press(&mut model, &mut editor, key(KeyCode::Char('h')));
    let reopened = rendered(&mut model, 110, 26);
    let reopened_rows = reopened.rows();
    assert!(
        reopened_rows
            .iter()
            .find(|line| line.contains("Echo"))
            .is_some_and(|line| line.contains('▎')),
        "reopening history keeps Echo highlighted: {reopened_rows:?}"
    );
    let actions = press_raw(&mut model, &mut editor, key(KeyCode::Enter));
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].r#type, "subagent-transcript-open");
    assert_eq!(actions[0].child_session_id.as_deref(), Some("echo"));
    assert_ne!(actions[0].child_session_id.as_deref(), Some("birch"));
}

#[test]
fn compact_44x7_keeps_border_priorities_and_three_tabs() {
    for locale in [Locale::Zh, Locale::En] {
        i18n::set_locale(locale);
        let members: Vec<_> = (1..=12).map(|i| {
            let turn = if i <= 2 { json!("idle") } else { serde_json::Value::Null };
            json!({
                "id": format!("m{i:02}"), "kind": "child", "label": format!("M{i:02}"),
                "mode": "continuable",
                "residency": if i <= 2 { "resident" } else if i == 3 { "unknown" } else { "exited" },
                "activity": if i == 3 { "running" } else { "inactive" },
                "turn": turn
            })
        }).collect();
        let mut model = TimelineModel::new();
        model.apply(&snapshot(
            1,
            json!(members),
            json!([
                { "id": "j1", "kind": "bash", "label": "sleep 60", "status": "running", "origin": "tool", "owner": "parent", "scope": "current" },
                { "id": "j2", "kind": "bash", "label": "sleep 90", "status": "completed", "origin": "tool", "owner": "parent", "scope": "record" },
                { "id": "j3", "kind": "bash", "label": "sleep 120", "status": "failed", "origin": "tool", "owner": "parent", "scope": "record" }
            ]),
            json!([
                { "id": "task-1", "subject": "短任务", "description": "d1", "status": "pending", "ready": true, "blockedBy": [], "writeScopeWarnings": [] },
                { "id": "task-10", "subject": "混合任务 e\u{301} with English", "description": "d2", "status": "completed", "ready": true, "blockedBy": [], "writeScopeWarnings": [] }
            ]),
            json!({"running": 2, "limit": 8}),
        ));
        open_team(&mut model);
        let mut editor = TextArea::new();
        let rows = rendered(&mut model, 44, 7).rows();
        let screen = copy_text(&rows);
        assert!(
            rows[0].starts_with('╭') && rows[0].ends_with('╮'),
            "{:?}",
            rows[0]
        );
        // Bottom border is not overwritten by content.
        let bottom = rows.iter().rev().find(|r| r.contains('╰')).unwrap();
        let inner: String = bottom.chars().filter(|c| !" ╰╯".contains(*c)).collect();
        assert!(
            inner.chars().all(|c| c == '─'),
            "bottom border overwritten: {bottom:?}"
        );
        let page = if locale == Locale::Zh {
            "成员"
        } else {
            "Members"
        };
        let cap = if locale == Locale::Zh {
            "可派6"
        } else {
            "free6"
        };
        let enter = if locale == Locale::Zh {
            "Enter查看记录"
        } else {
            "EnterViewrecord"
        };
        let esc = if locale == Locale::Zh {
            "Esc关闭"
        } else {
            "Escclose"
        };
        let running = if locale == Locale::Zh {
            "空闲"
        } else {
            "Idle"
        };
        assert!(screen.contains(page) && screen.contains(cap), "{screen}");
        assert!(
            screen.contains("Tab?") && screen.contains(enter) && screen.contains(esc),
            "{screen}"
        );
        assert!(
            screen.contains("M01") && screen.contains(running),
            "selected member/activity: {screen}"
        );
        // Scroll to the end: selected member remains visible and group context survives via sticky label.
        press(&mut model, &mut editor, key(KeyCode::End));
        let end = copy_text(&rendered(&mut model, 44, 7).rows());
        let exited = if locale == Locale::Zh {
            "已退出"
        } else {
            "Exited"
        };
        assert!(
            end.contains("▎") && end.contains("M12") && end.contains(exited),
            "{end}"
        );
        // Tab reaches Shared tasks at 44x7 and still shows page + columns + hints.
        press(&mut model, &mut editor, key(KeyCode::Tab));
        let task_frame = rendered(&mut model, 44, 7);
        let tasks_rows = task_frame.rows();
        let tasks = copy_text(&tasks_rows);
        let task_top = tasks_rows
            .iter()
            .find(|row| row.contains('╭'))
            .expect("task top border");
        assert!(
            task_top.starts_with('╭') && task_top.ends_with('╮'),
            "compact task panel spans the full width: {task_top:?} {tasks_rows:?}"
        );
        let task_bottom = tasks_rows
            .iter()
            .find(|row| row.contains('╰'))
            .expect("task bottom border");
        assert!(
            task_bottom.trim_start().starts_with('╰') && task_bottom.trim_end().ends_with('╯'),
            "task panel bottom border reaches both corners: {task_bottom:?}"
        );
        let inner_bottom: String = task_bottom
            .chars()
            .filter(|c| !" ╰╯".contains(*c))
            .collect();
        assert!(
            inner_bottom.chars().all(|c| c == '─'),
            "task bottom border clean: {task_bottom:?}"
        );
        assert!(
            tasks.contains(if locale == Locale::Zh {
                "共享任务"
            } else {
                "Sharedtasks"
            }),
            "{tasks}"
        );
        assert!(
            tasks.contains("task-1") && tasks.contains("task-10"),
            "{tasks}"
        );
        assert!(
            tasks.contains("Tab")
                && tasks.contains('?')
                && tasks.contains(if locale == Locale::Zh {
                    "Enter详情"
                } else {
                    "EnterDetails"
                })
                && tasks.contains(esc),
            "{tasks}"
        );
        let t1_y = tasks_rows
            .iter()
            .position(|r| r.contains("task-1"))
            .unwrap() as u16;
        let t10_y = tasks_rows
            .iter()
            .position(|r| r.contains("task-10"))
            .unwrap() as u16;
        let s1 = marker_cell_x(
            &task_frame.cell_row(t1_y),
            if locale == Locale::Zh {
                "待做"
            } else {
                "Pending"
            },
        );
        let s10 = marker_cell_x(
            &task_frame.cell_row(t10_y),
            if locale == Locale::Zh {
                "已完成"
            } else {
                "Completed"
            },
        );
        assert_eq!(s1, s10, "task status column left start is fixed");
        press(&mut model, &mut editor, key(KeyCode::Tab));
        let job_frame = rendered(&mut model, 44, 7);
        let jobs_rows = job_frame.rows();
        let jobs = copy_text(&jobs_rows);
        let job_top = jobs_rows
            .iter()
            .find(|row| row.contains('┌'))
            .expect("job top border");
        assert!(
            job_top.starts_with('┌') && job_top.ends_with('┐'),
            "compact job panel spans the full width: {job_top:?} {jobs_rows:?}"
        );
        let job_bottom = jobs_rows
            .iter()
            .find(|row| row.contains('└'))
            .expect("job bottom border");
        assert!(
            job_bottom.trim_start().starts_with('└') && job_bottom.trim_end().ends_with('┘'),
            "job panel bottom border reaches both corners: {job_bottom:?}"
        );
        let inner_bottom: String = job_bottom.chars().filter(|c| !" └┘".contains(*c)).collect();
        assert!(
            inner_bottom.chars().all(|c| c == '─'),
            "job bottom border clean: {job_bottom:?}"
        );
        assert!(
            jobs.contains(if locale == Locale::Zh {
                "后台命令"
            } else {
                "Commands"
            }),
            "{jobs}"
        );
        assert!(
            jobs.contains("Tab")
                && jobs.contains('?')
                && jobs.contains(if locale == Locale::Zh {
                    "Enter详情"
                } else {
                    "EnterDetails"
                })
                && jobs.contains(if locale == Locale::Zh {
                    "Esc关闭"
                } else {
                    "EscClose"
                }),
            "{jobs}"
        );
        let jx1 = marker_cell_end(
            &job_frame.cell_row(
                jobs_rows
                    .iter()
                    .position(|r| r.contains("sleep 60"))
                    .unwrap() as u16,
            ),
            if locale == Locale::Zh {
                "运行中"
            } else {
                "Running"
            },
        );
        let jx2 = marker_cell_end(
            &job_frame.cell_row(
                jobs_rows
                    .iter()
                    .position(|r| r.contains("sleep 90"))
                    .unwrap() as u16,
            ),
            if locale == Locale::Zh {
                "已完成"
            } else {
                "Completed"
            },
        );
        let jx3 = marker_cell_end(
            &job_frame.cell_row(
                jobs_rows
                    .iter()
                    .position(|r| r.contains("sleep 120"))
                    .unwrap() as u16,
            ),
            if locale == Locale::Zh {
                "失败"
            } else {
                "Failed"
            },
        );
        assert_eq!(jx1, jx2);
        assert_eq!(jx1, jx3, "compact job statuses are right aligned");
        // Detail for a task shows the original untruncated text.
        press(&mut model, &mut editor, key(KeyCode::Tab)); // wraps to Members
        press(&mut model, &mut editor, key(KeyCode::Tab)); // Tasks
        press(&mut model, &mut editor, key(KeyCode::Down)); // task-10
        press(&mut model, &mut editor, key(KeyCode::Enter));
        let detail = copy_text(&rendered(&mut model, 80, 24).rows());
        assert!(
            detail.contains("混合任务") && detail.contains("withEnglish"),
            "{detail}"
        );
    }
    i18n::set_locale(Locale::Zh);
}

#[test]
fn task_command_columns_align_status_and_keep_full_detail() {
    i18n::set_locale(Locale::Zh);
    let tasks = json!([
        { "id": "task-1", "subject": "混合 e\u{301} 任务", "description": "task detail full", "status": "pending", "ready": true, "blockedBy": [], "writeScopeWarnings": [] },
        { "id": "task-10", "subject": "这是一个非常长的共享任务标题需要被展示省略标记".repeat(3), "description": "task ten detail", "status": "in_progress", "ready": true, "blockedBy": [], "writeScopeWarnings": [] },
        { "id": "task-2", "subject": "短", "description": "task two", "status": "completed", "ready": true, "blockedBy": [], "writeScopeWarnings": [] }
    ]);
    let jobs = json!([
        { "id": "j1", "kind": "bash", "label": "sleep 60", "status": "running", "origin": "tool", "owner": "parent", "scope": "current", "detail": "job detail sixty" },
        { "id": "j2", "kind": "bash", "label": "sleep 90", "status": "completed", "origin": "tool", "owner": "parent", "scope": "record" },
        { "id": "j3", "kind": "bash", "label": "sleep 120", "status": "failed", "origin": "tool", "owner": "parent", "scope": "record" },
        { "id": "j4", "kind": "bash", "label": format!("echo {} 尾锚", "归纳".repeat(30)), "status": "completed", "origin": "tool", "owner": "parent", "scope": "record", "detail": "long command detail witness" }
    ]);
    let mut model = TimelineModel::new();
    model.apply(&snapshot(1, json!([]), jobs, tasks, json!(null)));
    open_team(&mut model);
    let mut editor = TextArea::new();
    press(&mut model, &mut editor, key(KeyCode::Tab));
    let frame = rendered(&mut model, 120, 40);
    let rows = frame.rows();
    let t1_y = rows.iter().position(|r| r.contains("task-1")).unwrap() as u16;
    let t10_y = rows.iter().position(|r| r.contains("task-10")).unwrap() as u16;
    let t2_y = rows.iter().position(|r| r.contains("task-2")).unwrap() as u16;
    let id_x = marker_cell_x(&frame.cell_row(t1_y), "task-1");
    let id_x10 = marker_cell_x(&frame.cell_row(t10_y), "task-10");
    assert_eq!(id_x, id_x10, "task ID column fixed left start");
    let s1 = marker_cell_x(&frame.cell_row(t1_y), "待做");
    let s10 = marker_cell_x(&frame.cell_row(t10_y), "进行中");
    let s2 = marker_cell_x(&frame.cell_row(t2_y), "已完成");
    assert_eq!(s1, s10, "status left start fixed (pending/in progress)");
    assert_eq!(s1, s2, "status left start fixed (completed)");
    let long = rows[t10_y as usize].clone();
    assert!(
        long.contains('…'),
        "long task subject is truncated with ellipsis: {long}"
    );
    assert!(
        rows[t1_y as usize].contains("task-1") && rows[t1_y as usize].contains("task-10") == false
    );
    // Task detail includes full subject and description.
    press(&mut model, &mut editor, key(KeyCode::Down));
    press(&mut model, &mut editor, key(KeyCode::Enter));
    let detail = copy_text(&rendered(&mut model, 120, 40).rows());
    let detail_body = detail.replace(['│', '╭', '╮', '╰', '╯'], "");
    assert!(
        detail_body.contains(&"这是一个非常长的共享任务标题需要被展示省略标记".repeat(3)),
        "{detail_body}"
    );
    assert!(detail.contains("tasktendetail"), "{detail}");
    press(&mut model, &mut editor, key(KeyCode::Esc));
    // Commands tab.
    press(&mut model, &mut editor, key(KeyCode::Tab));
    let frame = rendered(&mut model, 120, 40);
    let rows = frame.rows();
    let j1 = rows.iter().position(|r| r.contains("sleep 60")).unwrap() as u16;
    let j2 = rows.iter().position(|r| r.contains("sleep 90")).unwrap() as u16;
    let j3 = rows.iter().position(|r| r.contains("sleep 120")).unwrap() as u16;
    let c1 = marker_cell_x(&frame.cell_row(j1), "sleep 60");
    let c2 = marker_cell_x(&frame.cell_row(j2), "sleep 90");
    let c3 = marker_cell_x(&frame.cell_row(j3), "sleep 120");
    assert_eq!(c1, c2);
    assert_eq!(c1, c3, "command body left start fixed");
    let st1 = marker_cell_end(&frame.cell_row(j1), "运行中");
    let st2 = marker_cell_end(&frame.cell_row(j2), "已完成");
    let st3 = marker_cell_end(&frame.cell_row(j3), "失败");
    assert_eq!(st1, st2);
    assert_eq!(st1, st3, "command status right edge fixed");
    // Job detail includes the full original command label and host detail.
    press(&mut model, &mut editor, key(KeyCode::Enter));
    let detail = copy_text(&rendered(&mut model, 120, 40).rows());
    assert!(
        detail.contains("sleep60") && detail.contains("jobdetailsixty") && detail.contains("j1"),
        "{detail}"
    );
    i18n::set_locale(Locale::En);
    press(&mut model, &mut editor, key(KeyCode::Esc));
    let frame = rendered(&mut model, 120, 40);
    let rows = frame.rows();
    let e1 = rows.iter().position(|r| r.contains("Running")).unwrap() as u16;
    let e2 = rows.iter().position(|r| r.contains("Completed")).unwrap() as u16;
    let e3 = rows.iter().position(|r| r.contains("Failed")).unwrap() as u16;
    let x1 = marker_cell_end(&frame.cell_row(e1), "Running");
    let x2 = marker_cell_end(&frame.cell_row(e2), "Completed");
    let x3 = marker_cell_end(&frame.cell_row(e3), "Failed");
    assert_eq!(x1, x2);
    assert_eq!(x1, x3, "English status column aligns by display width");
    // Long command detail wraps and remains fully readable at a narrow width.
    press(&mut model, &mut editor, key(KeyCode::Home));
    for _ in 0..3 {
        press(&mut model, &mut editor, key(KeyCode::Down));
    }
    press(&mut model, &mut editor, key(KeyCode::Enter));
    let narrow = rendered(&mut model, 44, 16);
    let detail = plain_screen(&narrow.rows());
    let expected_label: String = format!("echo {} 尾锚", "归纳".repeat(30))
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    assert!(
        detail.contains(&expected_label),
        "long command detail must wrap intact at 44 columns: {detail}"
    );
    assert!(detail.contains("longcommanddetailwitness"), "{detail}");
    i18n::set_locale(Locale::Zh);
}

#[test]
fn reader_locale_refresh_preserves_selection_scroll_and_copy() {
    i18n::set_locale(Locale::Zh);
    let mut model = TimelineModel::new();
    model.apply(&control(
        kind::CHAT_START,
        json!({"sessionId": "parent", "generation": 1, "cwd": "/tmp"}),
    ));
    model.apply(&ev(
        1,
        kind::TOOL_CALL,
        json!({
            "name": "bash", "callId": "call-1",
            "view": { "card": "terminal", "title": "run", "cwd": "/repo", "description": "probe" }
        }),
    ));
    model.apply(&ev(2, kind::TOOL_RESULT, json!({
        "name": "bash", "callId": "call-1", "isError": false,
        "arguments": "{\"command\":\"echo hi\"}",
        "rawContent": [{ "type": "text", "text": "OUT" }],
        "view": { "card": "terminal", "title": "run", "output": "OUT", "cwd": "/repo", "exitCode": 0 }
    })));
    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().open_viewer();
    let _ = model.fullscreen_mut().viewer_lines(120, 80);
    // Select the raw-arguments block; remember selection, scroll and copies.
    for _ in 0..12 {
        let selected = model.presentation().selected_reader_block_text();
        if selected
            .as_deref()
            .is_some_and(|text| text.contains("echo hi"))
        {
            break;
        }
        assert!(model.presentation_mut().handle_key(&key(KeyCode::Down)));
    }
    let before_selected = model.presentation().selected_reader_block_text();
    let before_copy = model.copy_viewer_selected_block().and_then(|a| a.text);
    let before_full = model.copy_viewer_whole_block().and_then(|a| a.text);
    let before_scroll = model.fullscreen().viewer().unwrap().scroll();
    let before_id = model.fullscreen().viewer().unwrap().selected();
    let zh = model
        .fullscreen_mut()
        .viewer_lines(120, 80)
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        zh.contains("原始参数") && zh.contains("原始结果") && zh.contains("执行事实"),
        "{zh}"
    );
    model.apply(&status_locale(1, "en"));
    let en = model
        .fullscreen_mut()
        .viewer_lines(120, 80)
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        en.contains("Raw arguments") && en.contains("Raw result") && en.contains("Execution facts"),
        "{en}"
    );
    assert!(!en.contains("原始参数") && !en.contains("原始结果"), "{en}");
    assert_eq!(model.fullscreen().viewer().unwrap().selected(), before_id);
    assert_eq!(
        model.presentation().selected_reader_block_text(),
        before_selected
    );
    assert_eq!(
        model.copy_viewer_selected_block().and_then(|a| a.text),
        before_copy
    );
    assert_eq!(
        model.copy_viewer_whole_block().and_then(|a| a.text),
        before_full
    );
    assert_eq!(model.fullscreen().viewer().unwrap().scroll(), before_scroll);
    // Summary header price is reader-owned chrome and relocalizes too.
    i18n::set_locale(Locale::Zh);
    let mut summary = TimelineModel::new();
    summary.apply(&ev(1, kind::USER_MESSAGE, json!({"content": "first"})));
    summary.apply(&ev(
        2,
        kind::ASSISTANT_MESSAGE,
        json!({"content": "answer"}),
    ));
    summary.apply(&ev(
        3,
        kind::COMPACTION_START,
        json!({"compactionId": "c1"}),
    ));
    summary.apply(&ev(
        4,
        kind::COMPACTION_SUMMARY,
        json!({
            "compactionId": "c1",
            "summary": [{ "type": "text", "text": "summary body" }],
            "shadowedTokenCount": 12300,
            "provider": "deepseek", "model": "deepseek-chat"
        }),
    ));
    let mut replace = ev(5, kind::USER_MESSAGE, json!({"content": "summary body"}));
    replace.surface_op = Some(json!({"op": "replace", "startSeq": 1, "endSeq": 2}));
    replace.source_event_seqs = Some(vec![1, 2]);
    summary.apply(&replace);
    summary.apply(&ev(6, kind::COMPACTION_END, json!({"compactionId": "c1"})));
    summary.fullscreen_mut().move_selection(-100);
    summary.fullscreen_mut().move_selection(2);
    summary.fullscreen_mut().open_viewer();
    let zh_header = summary.fullscreen_mut().viewer_lines(100, 10)[0].to_string();
    assert!(zh_header.contains("约 -12.3k tok"), "{zh_header}");
    let zh_copy = summary.copy_viewer_whole_block().and_then(|a| a.text);
    let zh_selected = summary.presentation().selected_reader_block_text();
    summary.apply(&status_locale(2, "en"));
    let en_header = summary.fullscreen_mut().viewer_lines(100, 10)[0].to_string();
    assert!(
        en_header.contains("Compaction summary") && en_header.contains("~-12.3k tok"),
        "{en_header}"
    );
    assert_eq!(
        summary.copy_viewer_whole_block().and_then(|a| a.text),
        zh_copy
    );
    assert_eq!(
        summary.presentation().selected_reader_block_text(),
        zh_selected
    );
    i18n::set_locale(Locale::Zh);
}

#[test]
fn observer_reader_selection_survives_locale_switch() {
    i18n::set_locale(Locale::Zh);
    let mut model = TimelineModel::new();
    model.apply(&control(
        kind::CHAT_START,
        json!({"sessionId": "parent", "generation": 1, "cwd": "/tmp"}),
    ));
    model.apply(&ev(1, kind::TOOL_CALL, json!({ "name": "bash", "callId": "call-1", "view": { "card": "terminal", "title": "run", "output": "" } })));
    model.apply(&ev(
        2,
        kind::JOB_REGISTERED,
        json!({
            "jobId": "job-1", "owner": "parent", "kind": "bash", "label": "label-job-1",
            "startedAt": 100.0, "toolCall": { "callId": "call-1", "rootCallId": "call-1" }
        }),
    ));
    model.apply(&control(
        kind::JOB_OUTPUT,
        json!({
            "sessionId": "parent", "generation": 1, "jobId": "job-1", "jobOwner": "parent",
            "jobKind": "bash", "jobLabel": "label-job-1",
            "chunks": [{ "at": 0, "text": "OBS\r\n", "channel": "stdout" }],
            "fromTotal": 0, "toTotal": 64, "lossy": false, "channels": ["stdout"]
        }),
    ));
    model.apply(&ev(
        3,
        kind::TOOL_RESULT,
        json!({
            "name": "bash", "callId": "call-1",
            "view": { "card": "terminal", "title": "run", "output": "CANON\r\n", "exitCode": 0 }
        }),
    ));
    model.fullscreen_mut().jump_end();
    model.fullscreen_mut().open_viewer();
    let _ = model.fullscreen_mut().viewer_lines(120, 80);
    for _ in 0..24 {
        if model.presentation().selected_reader_block_text().as_deref() == Some("OBS\r\n") {
            break;
        }
        assert!(model.presentation_mut().handle_key(&key(KeyCode::Down)));
    }
    assert_eq!(
        model.presentation().selected_reader_block_text().as_deref(),
        Some("OBS\r\n")
    );
    let before_id = model.fullscreen().viewer().unwrap().selected();
    model.apply(&status_locale(1, "en"));
    let en = model
        .fullscreen_mut()
        .viewer_lines(120, 80)
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(en.contains("Background observer output"), "{en}");
    assert!(!en.contains("后台观察输出"), "{en}");
    assert_eq!(model.fullscreen().viewer().unwrap().selected(), before_id);
    assert_eq!(
        model.presentation().selected_reader_block_text().as_deref(),
        Some("OBS\r\n"),
        "observer source copy stays exact and selected"
    );
    i18n::set_locale(Locale::Zh);
}

#[test]
fn team_interrupt_requires_live_authority_and_job_stop_is_distinct() {
    i18n::set_locale(Locale::Zh);
    let members = json!([
        { "id": "run", "kind": "child", "label": "Runner", "mode": "continuable", "canSend": true, "canStop": true,
          "residency": "resident", "activity": "running", "turn": "output" },
        { "id": "idle", "kind": "child", "label": "Idle", "mode": "continuable",
          "residency": "resident", "activity": "inactive", "turn": "idle" },
        { "id": "display-only", "kind": "child", "label": "TurnOnly", "mode": "continuable",
          "residency": "resident", "activity": "inactive", "turn": "output" },
        { "id": "raw-only", "kind": "child", "label": "RawOnly", "mode": "continuable",
          "residency": "resident", "activity": "running", "turn": "idle" },
        { "id": "once", "kind": "child", "label": "Once", "mode": "one-shot",
          "residency": "resident", "activity": "running", "turn": "output" }
    ]);
    let jobs = json!([
        { "id": "job-1", "kind": "bash", "label": "sleep 60", "status": "running", "origin": "tool", "owner": "parent", "scope": "current" }
    ]);
    let mut model = TimelineModel::new();
    model.apply(&snapshot(
        1,
        members,
        jobs,
        json!([]),
        json!({"running": 2, "limit": 8}),
    ));
    let mut editor = TextArea::new();
    open_team(&mut model);
    let screen = copy_text(&rendered(&mut model, 120, 40).rows());
    assert!(screen.contains("3成员运行中"), "{screen}");
    for width in [44, 80] {
        let running = copy_text(&rendered(&mut model, width, 24).rows());
        assert!(running.contains("Ctrl+X打断"), "{running}");
    }
    // Help names member interrupt without calling it a job stop.
    press(&mut model, &mut editor, key(KeyCode::Char('?')));
    let help = copy_text(&rendered(&mut model, 120, 40).rows());
    assert!(
        help.contains("打断回合") && !help.contains("终止作业"),
        "{help}"
    );
    press(&mut model, &mut editor, key(KeyCode::Esc));
    // Only Runner has a verified live ancestor and an interruptible turn.
    assert_eq!(
        press(
            &mut model,
            &mut editor,
            KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL)
        ),
        ["subagent-interrupt"]
    );
    // Idle resident: raw activity inactive + turn idle -> no interrupt.
    press(&mut model, &mut editor, key(KeyCode::Down));
    for width in [44, 80] {
        let idle = copy_text(&rendered(&mut model, width, 24).rows());
        assert!(!idle.contains("Ctrl+X"), "{idle}");
    }
    assert!(
        press(
            &mut model,
            &mut editor,
            KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL)
        )
        .is_empty()
    );
    // Turn-only display (输出中) must not widen original Ctrl+X admission.
    press(&mut model, &mut editor, key(KeyCode::Down));
    let turn_only_row = rendered(&mut model, 120, 40)
        .rows()
        .into_iter()
        .find(|line| line.contains("TurnOnly"))
        .expect("turn-only row");
    assert!(
        turn_only_row.replace(' ', "").contains("输出中"),
        "{turn_only_row}"
    );
    assert!(
        press(
            &mut model,
            &mut editor,
            KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL)
        )
        .is_empty(),
        "display from turn=output must not grant Ctrl+X"
    );
    // A loaded session alone never grants interrupt access.
    press(&mut model, &mut editor, key(KeyCode::Down));
    let raw_only_row = rendered(&mut model, 120, 40)
        .rows()
        .into_iter()
        .find(|line| line.contains("RawOnly"))
        .expect("raw-only row");
    assert!(
        raw_only_row.replace(' ', "").contains("空闲"),
        "{raw_only_row}"
    );
    let raw_actions = press_raw(
        &mut model,
        &mut editor,
        KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL),
    );
    assert!(raw_actions.is_empty(), "{raw_actions:?}");
    // One-shot rows stay excluded.
    press(&mut model, &mut editor, key(KeyCode::Down));
    assert!(
        press(
            &mut model,
            &mut editor,
            KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL)
        )
        .is_empty()
    );
    // Jobs page uses job termination wording and action.
    press(&mut model, &mut editor, key(KeyCode::Tab));
    press(&mut model, &mut editor, key(KeyCode::Tab));
    let job_text = copy_text(&rendered(&mut model, 120, 40).rows());
    assert!(
        job_text.contains("按ID中断") && !job_text.contains("打断回合"),
        "{job_text}"
    );
    let job_actions = press_raw(
        &mut model,
        &mut editor,
        KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL),
    );
    assert_eq!(job_actions.len(), 1, "{job_actions:?}");
    assert_eq!(job_actions[0].r#type, "job-kill");
    assert_eq!(job_actions[0].job_id.as_deref(), Some("job-1"));
    i18n::set_locale(Locale::Zh);
}

#[test]
fn compact_capacity_unknown_full_and_over_and_empty_pages() {
    i18n::set_locale(Locale::Zh);
    for (cap, needle_zh, needle_en) in [
        (serde_json::Value::Null, "可派未知", "quotaunknown"),
        (json!({"running": 4, "limit": 4}), "已满", "Full"),
        (json!({"running": 5, "limit": 3}), "超额2", "Over2"),
    ] {
        let mut model = TimelineModel::new();
        model.apply(&snapshot(
            1,
            json!([{ "id": "m1", "kind": "child", "label": "M1", "mode": "continuable", "residency": "resident", "turn": "idle" }]),
            json!([]),
            json!([]),
            cap,
        ));
        open_team(&mut model);
        let zh = copy_text(&rendered(&mut model, 44, 7).rows());
        assert!(zh.contains(needle_zh) && zh.contains("成员"), "{zh}");
        i18n::set_locale(Locale::En);
        let en = copy_text(&rendered(&mut model, 44, 7).rows());
        assert!(en.contains(needle_en) && en.contains("Members"), "{en}");
        i18n::set_locale(Locale::Zh);
    }
    // Empty lists on all three tabs, wide and compact, both languages.
    for locale in [Locale::Zh, Locale::En] {
        i18n::set_locale(locale);
        let mut model = TimelineModel::new();
        model.apply(&snapshot(
            1,
            json!([]),
            json!([]),
            json!([]),
            json!({"running": 0, "limit": 4}),
        ));
        let mut editor = TextArea::new();
        open_team(&mut model);
        for width in [120u16, 44u16] {
            for (tab, expected) in [
                (
                    0,
                    if locale == Locale::Zh {
                        "暂无成员"
                    } else {
                        "Noteammembers"
                    },
                ),
                (
                    1,
                    if locale == Locale::Zh {
                        "暂无共享任务"
                    } else {
                        "Nosharedtasks"
                    },
                ),
                (
                    2,
                    if locale == Locale::Zh {
                        "暂无后台命令"
                    } else {
                        "Nobackgroundcommands"
                    },
                ),
            ] {
                let frame = rendered(&mut model, width, if width == 120 { 30 } else { 7 }).rows();
                let text = copy_text(&frame);
                assert!(
                    text.contains(expected),
                    "{locale:?} {width} {expected}: {text}"
                );
                if width == 44 {
                    let (left, right) = if tab == 2 {
                        ('┌', '┐')
                    } else {
                        ('╭', '╮')
                    };
                    let top = frame
                        .iter()
                        .find(|row| row.contains(left))
                        .expect("compact empty top border");
                    assert!(
                        top.starts_with(left) && top.ends_with(right),
                        "compact empty page stays framed: {frame:?}"
                    );
                }
                press(&mut model, &mut editor, key(KeyCode::Tab));
            }
        }
    }
    i18n::set_locale(Locale::Zh);
}

#[test]
fn rendered_markers_stay_stable_for_color_capability() {
    use dsh_build_tui::theme::{self, ColorSupport};
    let level = theme::color_support();
    if let Ok(expected) = std::env::var("TEAM_TERMS_EXPECT_COLOR") {
        match expected.as_str() {
            "mono" => assert_eq!(level, ColorSupport::Mono),
            "ansi16" => assert_eq!(level, ColorSupport::Ansi16),
            "truecolor" => assert_eq!(level, ColorSupport::TrueColor),
            other => panic!("unknown TEAM_TERMS_EXPECT_COLOR={other}"),
        }
    }
    i18n::set_locale(Locale::Zh);
    let mut model = TimelineModel::new();
    model.apply(&snapshot(
        1,
        json!([
            { "id": "a", "kind": "child", "label": "M1", "mode": "continuable", "residency": "resident", "turn": "idle" },
            { "id": "b", "kind": "child", "label": "M2", "mode": "continuable", "residency": "exited" }
        ]),
        json!([{ "id": "j1", "kind": "bash", "label": "sleep 60", "status": "running", "origin": "tool", "owner": "parent", "scope": "current" }]),
        json!([{ "id": "task-1", "subject": "任务", "description": "d", "status": "pending", "ready": true, "blockedBy": [], "writeScopeWarnings": [] }]),
        json!({"running": 0, "limit": 4}),
    ));
    let mut editor = TextArea::new();
    open_team(&mut model);
    for index in 0..3 {
        let frame = rendered(&mut model, 120, 30);
        let text = copy_text(&frame.rows());
        assert!(
            frame.rows().iter().any(|row| row.contains('▎')),
            "selected row has a visible marker at {level:?}: {text}"
        );
        if index == 0 {
            assert!(
                text.contains('▎') && text.contains("M1"),
                "selection marker is glyph-backed: {text}"
            );
        }
        press(&mut model, &mut editor, key(KeyCode::Tab));
    }
    i18n::set_locale(Locale::Zh);
}

fn job(id: &str, label: &str, status: &str, detail: &str) -> serde_json::Value {
    json!({
        "id": id, "kind": "bash", "label": label, "status": status,
        "origin": "tool", "owner": "parent", "scope": if matches!(status, "running" | "stopping") { "current" } else { "record" }, "detail": detail
    })
}

fn task(id: &str, subject: &str, status: &str, description: &str) -> serde_json::Value {
    json!({
        "id": id, "subject": subject, "description": description,
        "status": status, "ready": true, "blockedBy": [], "writeScopeWarnings": []
    })
}

fn open_tab(model: &mut TimelineModel, editor: &mut TextArea, tab: usize) {
    open_team(model);
    for _ in 0..tab {
        press(model, editor, key(KeyCode::Tab));
    }
}

#[test]
fn detail_invalidation_direct_and_through_empty_blocks_until_explicit_reselect() {
    i18n::set_locale(Locale::Zh);
    for is_task in [false, true] {
        let tab = if is_task { 1 } else { 2 };
        let make = |rev: u64, entries: serde_json::Value| {
            if is_task {
                snapshot(
                    rev,
                    json!([]),
                    json!([]),
                    entries,
                    json!({"running": 0, "limit": 8}),
                )
            } else {
                snapshot(
                    rev,
                    json!([]),
                    entries,
                    json!([]),
                    json!({"running": 2, "limit": 8}),
                )
            }
        };
        let item = |id: &str, tag: &str, status: &str| {
            if is_task {
                task(
                    id,
                    &format!("SUBJECT_{tag}"),
                    status,
                    &format!("DETAIL_{tag}"),
                )
            } else {
                job(id, &format!("CMD_{tag}"), status, &format!("DETAIL_{tag}"))
            }
        };
        let open_detail = |model: &mut TimelineModel, editor: &mut TextArea| {
            press(model, editor, key(KeyCode::Enter));
        };
        let detail_visible = |screen: &str, tag: &str| {
            screen.contains(&format!("DETAIL_{tag}")) && screen.contains(back_hint(is_task))
        };

        // Direct A -> B while A's detail is open.
        let mut model = TimelineModel::new();
        model.apply(&make(1, json!([item("A", "A", "running")])));
        let mut editor = TextArea::new();
        open_tab(&mut model, &mut editor, tab);
        open_detail(&mut model, &mut editor);
        let screen = copy_text(&rendered(&mut model, 110, 26).rows());
        assert!(detail_visible(&screen, "A"), "open A detail: {screen}");
        model.apply(&make(2, json!([item("B", "B", "running")])));
        let frame = rendered(&mut model, 110, 26);
        let screen = copy_text(&frame.rows());
        assert!(
            screen.contains("所选条目已不在列表") && screen.contains("重新选择"),
            "direct A->B shows invalidation hint: {screen}"
        );
        assert!(
            !detail_visible(&screen, "B"),
            "B detail must not open: {screen}"
        );
        assert!(!screen.contains("DETAIL_B"), "{screen}");
        assert!(
            !screen.contains('▎'),
            "stale row is not highlighted: {screen}"
        );
        assert!(press(&mut model, &mut editor, key(KeyCode::Enter)).is_empty());
        let stale_actions = press_raw(
            &mut model,
            &mut editor,
            KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL),
        );
        assert!(
            stale_actions.is_empty(),
            "Ctrl+X is disabled while stale: {stale_actions:?}"
        );
        // Explicit keyboard reselect makes B actionable without opening its detail.
        press(&mut model, &mut editor, key(KeyCode::Down));
        let selected = copy_text(&rendered(&mut model, 110, 26).rows());
        assert!(
            selected.contains("▎")
                && selected.contains(if is_task { "SUBJECT_B" } else { "CMD_B" }),
            "{selected}"
        );
        if !is_task {
            let actions = press_raw(
                &mut model,
                &mut editor,
                KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL),
            );
            assert_eq!(actions.len(), 1);
            assert_eq!(actions[0].r#type, "job-kill");
            assert_eq!(actions[0].job_id.as_deref(), Some("B"));
        } else {
            assert!(
                press_raw(
                    &mut model,
                    &mut editor,
                    KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL),
                )
                .is_empty()
            );
        }
        open_detail(&mut model, &mut editor);
        let screen = copy_text(&rendered(&mut model, 110, 26).rows());
        assert!(
            detail_visible(&screen, "B"),
            "explicit reselect opens B detail: {screen}"
        );
        assert!(!screen.contains("DETAIL_A"), "{screen}");
        let detail_actions = press_raw(
            &mut model,
            &mut editor,
            KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL),
        );
        if is_task {
            assert!(detail_actions.is_empty(), "{detail_actions:?}");
        } else {
            assert_eq!(detail_actions.len(), 1, "{detail_actions:?}");
            assert_eq!(detail_actions[0].r#type, "job-kill");
            assert_eq!(detail_actions[0].job_id.as_deref(), Some("B"));
        }

        // A -> empty -> B -> empty -> B: stale persists across every transition,
        // even when B is the only row.
        let mut model = TimelineModel::new();
        model.apply(&make(1, json!([item("A", "A", "running")])));
        let mut editor = TextArea::new();
        open_tab(&mut model, &mut editor, tab);
        open_detail(&mut model, &mut editor);
        assert!(detail_visible(
            &copy_text(&rendered(&mut model, 110, 26).rows()),
            "A"
        ));
        model.apply(&make(2, json!([])));
        let empty_screen = copy_text(&rendered(&mut model, 110, 26).rows());
        assert!(
            empty_screen.contains("所选条目已不在列表"),
            "{empty_screen}"
        );
        assert!(
            !empty_screen.contains("DETAIL_A") && !empty_screen.contains('▎'),
            "{empty_screen}"
        );
        assert!(press(&mut model, &mut editor, key(KeyCode::Enter)).is_empty());
        assert!(
            press_raw(
                &mut model,
                &mut editor,
                KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL),
            )
            .is_empty()
        );
        for (rev, has_b) in [(3, true), (4, false), (5, true)] {
            model.apply(&make(
                rev,
                if has_b {
                    json!([item("B", "B", "running")])
                } else {
                    json!([])
                },
            ));
            let frame = rendered(&mut model, 110, 26);
            let screen = copy_text(&frame.rows());
            assert!(
                screen.contains("所选条目已不在列表"),
                "rev {rev} stays stale: {screen}"
            );
            assert!(!detail_visible(&screen, "B"), "rev {rev}: {screen}");
            assert!(!screen.contains("DETAIL_B"), "rev {rev}: {screen}");
            assert!(!screen.contains('▎'), "rev {rev}: {screen}");
            assert!(press(&mut model, &mut editor, key(KeyCode::Enter)).is_empty());
            assert!(
                press_raw(
                    &mut model,
                    &mut editor,
                    KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL),
                )
                .is_empty(),
                "rev {rev} stale Ctrl+X must not emit"
            );
        }
        // Explicit reselect while B is the only row clears stale for real.
        press(&mut model, &mut editor, key(KeyCode::Down));
        let selected = copy_text(&rendered(&mut model, 110, 26).rows());
        assert!(selected.contains('▎'), "{selected}");
        assert!(
            selected.contains(if is_task { "SUBJECT_B" } else { "CMD_B" }),
            "{selected}"
        );
        assert!(!selected.contains("所选条目已不在列表"), "{selected}");
        open_detail(&mut model, &mut editor);
        let detail_screen = copy_text(&rendered(&mut model, 110, 26).rows());
        assert!(
            detail_visible(&detail_screen, "B") && !detail_screen.contains("DETAIL_A"),
            "explicit reselect after empty blocks opens B detail: {detail_screen}"
        );
        let detail_actions = press_raw(
            &mut model,
            &mut editor,
            KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL),
        );
        if is_task {
            assert!(detail_actions.is_empty(), "{detail_actions:?}");
        } else {
            assert_eq!(detail_actions.len(), 1, "{detail_actions:?}");
            assert_eq!(detail_actions[0].r#type, "job-kill");
            assert_eq!(detail_actions[0].job_id.as_deref(), Some("B"));
        }
    }
    i18n::set_locale(Locale::Zh);
}

#[test]
fn detail_stop_requires_running_matching_target_without_list_fallback() {
    i18n::set_locale(Locale::Zh);
    let job_snapshot = |rev: u64, status: &str| {
        snapshot(
            rev,
            json!([]),
            json!([
                job("job-a", "CMD_A", status, "DETAIL_A"),
                job("job-b", "CMD_B", "running", "DETAIL_B")
            ]),
            json!([]),
            json!({"running": 1, "limit": 8}),
        )
    };
    let mut model = TimelineModel::new();
    model.apply(&job_snapshot(1, "running"));
    let mut editor = TextArea::new();
    open_tab(&mut model, &mut editor, 2);
    press(&mut model, &mut editor, key(KeyCode::Enter));
    assert!(
        copy_text(&rendered(&mut model, 110, 26).rows()).contains("DETAIL_A"),
        "job detail open"
    );
    let actions = press_raw(
        &mut model,
        &mut editor,
        KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL),
    );
    assert_eq!(actions.len(), 1, "{actions:?}");
    assert_eq!(actions[0].r#type, "job-kill");
    assert_eq!(actions[0].job_id.as_deref(), Some("job-a"));

    // Same detail ID is now completed; the running B in the list must not be
    // used as a fallback stop target.
    model.apply(&job_snapshot(2, "completed"));
    let completed = copy_text(&rendered(&mut model, 110, 26).rows());
    assert!(
        completed.contains("DETAIL_A") && completed.contains("已完成"),
        "detail stays bound to completed A: {completed}"
    );
    let actions = press_raw(
        &mut model,
        &mut editor,
        KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL),
    );
    assert!(
        actions.is_empty(),
        "completed target emits no stop: {actions:?}"
    );
    assert!(
        copy_text(&rendered(&mut model, 110, 26).rows()).contains("DETAIL_A"),
        "detail stays open after ignored Ctrl+X"
    );

    // Task details have no stop action.
    let mut task_model = TimelineModel::new();
    task_model.apply(&snapshot(
        1,
        json!([]),
        json!([]),
        json!([task("task-a", "TASK_A", "in_progress", "TASK_DETAIL_A")]),
        json!({"running": 0, "limit": 8}),
    ));
    let mut task_editor = TextArea::new();
    open_tab(&mut task_model, &mut task_editor, 1);
    press(&mut task_model, &mut task_editor, key(KeyCode::Enter));
    assert!(
        copy_text(&rendered(&mut task_model, 110, 26).rows()).contains("TASK_DETAIL_A"),
        "task detail open"
    );
    let actions = press_raw(
        &mut task_model,
        &mut task_editor,
        KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL),
    );
    assert!(actions.is_empty(), "task detail emits no stop: {actions:?}");
    i18n::set_locale(Locale::Zh);
}

#[test]
fn normal_empty_first_data_and_same_id_reorder_keep_selection() {
    i18n::set_locale(Locale::Zh);
    for is_task in [false, true] {
        let tab = if is_task { 1 } else { 2 };
        let make = |rev: u64, entries: serde_json::Value| {
            if is_task {
                snapshot(
                    rev,
                    json!([]),
                    json!([]),
                    entries,
                    json!({"running": 0, "limit": 8}),
                )
            } else {
                snapshot(
                    rev,
                    json!([]),
                    entries,
                    json!([]),
                    json!({"running": 2, "limit": 8}),
                )
            }
        };
        let item = |id: &str, tag: &str, status: &str| {
            if is_task {
                task(
                    id,
                    &format!("SUBJECT_{tag}"),
                    status,
                    &format!("DETAIL_{tag}"),
                )
            } else {
                job(id, &format!("CMD_{tag}"), status, &format!("DETAIL_{tag}"))
            }
        };
        // Fresh empty list -> first data snapshot is normal selection, not stale.
        let mut model = TimelineModel::new();
        model.apply(&make(1, json!([])));
        let mut editor = TextArea::new();
        open_tab(&mut model, &mut editor, tab);
        let empty = copy_text(&rendered(&mut model, 110, 26).rows());
        assert!(
            empty.contains(if is_task {
                "暂无共享任务"
            } else {
                "暂无后台命令"
            }),
            "{empty}"
        );
        assert!(
            !empty.contains("所选条目已不在列表") && !empty.contains('▎'),
            "{empty}"
        );
        let b_status = if is_task { "completed" } else { "running" };
        model.apply(&make(
            2,
            json!([item("A", "A", "running"), item("B", "B", b_status)]),
        ));
        let first = copy_text(&rendered(&mut model, 110, 26).rows());
        assert!(first.contains('▎'), "{first}");
        assert!(
            first.contains(if is_task { "SUBJECT_A" } else { "CMD_A" }),
            "{first}"
        );
        assert!(!first.contains("所选条目已不在列表"), "{first}");
        press(&mut model, &mut editor, key(KeyCode::Enter));
        let detail = copy_text(&rendered(&mut model, 110, 26).rows());
        assert!(detail.contains("DETAIL_A"), "{detail}");
        press(&mut model, &mut editor, key(KeyCode::Esc));

        // Same ID reorder follows B and opens B's actual detail after reorder.
        press(&mut model, &mut editor, key(KeyCode::Down)); // B
        model.apply(&make(
            3,
            json!([item("B", "B", b_status), item("A", "A", "running")]),
        ));
        let reordered = copy_text(&rendered(&mut model, 110, 26).rows());
        let b_row = rendered(&mut model, 110, 26)
            .rows()
            .into_iter()
            .find(|line| line.contains(if is_task { "SUBJECT_B" } else { "CMD_B" }))
            .expect("B row");
        assert!(
            b_row.contains('▎'),
            "same-id reorder keeps B selected: {b_row}"
        );
        assert!(!reordered.contains("所选条目已不在列表"), "{reordered}");
        if !is_task {
            let actions = press_raw(
                &mut model,
                &mut editor,
                KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL),
            );
            assert_eq!(actions.len(), 1);
            assert_eq!(actions[0].r#type, "job-kill");
            assert_eq!(actions[0].job_id.as_deref(), Some("B"));
        }
        press(&mut model, &mut editor, key(KeyCode::Enter));
        let detail = copy_text(&rendered(&mut model, 110, 26).rows());
        assert!(
            detail.contains("DETAIL_B") && !detail.contains("DETAIL_A"),
            "{detail}"
        );
        // Detail remains bound to B when the same IDs reorder again.
        model.apply(&make(
            4,
            json!([item("A", "A", "running"), item("B", "B", b_status)]),
        ));
        let detail = copy_text(&rendered(&mut model, 110, 26).rows());
        assert!(
            detail.contains("DETAIL_B") && !detail.contains("DETAIL_A"),
            "open detail follows id after reorder: {detail}"
        );
        assert!(detail.contains(back_hint(is_task)), "{detail}");
        press(&mut model, &mut editor, key(KeyCode::Esc));
        let b_row = rendered(&mut model, 110, 26)
            .rows()
            .into_iter()
            .find(|line| line.contains(if is_task { "SUBJECT_B" } else { "CMD_B" }))
            .expect("B row");
        assert!(b_row.contains('▎'), "{b_row}");
    }
    i18n::set_locale(Locale::Zh);
}

#[test]
fn task_and_command_headers_align_and_preserve_compact_actions() {
    i18n::set_locale(Locale::Zh);
    let tasks = json!([
        task("task-1", "短任务", "pending", "task detail one"),
        task(
            "task-10",
            "混合 e\u{301} 任务 with English",
            "in_progress",
            "task detail ten"
        ),
        task("task-2", "另一个长任务", "completed", "task detail two")
    ]);
    let jobs = json!([
        job("j60", "sleep 60", "running", "job detail 60"),
        job("j90", "sleep 90", "completed", "job detail 90"),
        job("j120", "sleep 120", "failed", "job detail 120")
    ]);
    for locale in [Locale::Zh, Locale::En] {
        i18n::set_locale(locale);
        for (width, height) in [(110u16, 26u16), (44, 12), (44, 7)] {
            let mut model = TimelineModel::new();
            model.apply(&snapshot(
                1,
                json!([]),
                jobs.clone(),
                tasks.clone(),
                json!({"running": 1, "limit": 8}),
            ));
            let mut editor = TextArea::new();
            open_tab(&mut model, &mut editor, 1);
            let task_frame = rendered(&mut model, width, height);
            let task_rows = task_frame.rows();
            let task_text = copy_text(&task_rows);
            let id_h = if locale == Locale::Zh { "ID" } else { "ID" };
            let task_h = if locale == Locale::Zh {
                "任务"
            } else {
                "Task"
            };
            let status_h = if locale == Locale::Zh {
                "状态"
            } else {
                "Status"
            };
            let task_header_row = task_rows
                .iter()
                .find(|line| {
                    let cells = line
                        .chars()
                        .filter(|c| !c.is_whitespace())
                        .collect::<String>();
                    cells.contains(id_h) && cells.contains(task_h) && cells.contains(status_h)
                })
                .unwrap_or_else(|| {
                    panic!("{locale:?} {width}x{height} task header: {task_rows:?}")
                });
            assert!(
                task_text.contains("task-1") && task_text.contains("task-10"),
                "{task_text}"
            );
            let completed_word = if locale == Locale::Zh {
                "已完成"
            } else {
                "Completed"
            };
            assert!(
                task_text.contains(completed_word),
                "task completed synonym: {task_text}"
            );
            if width == 44 && height == 7 {
                assert!(
                    task_text.contains('▎'),
                    "compact selected row remains: {task_text}"
                );
                assert!(
                    task_text.contains("Tab")
                        && task_text.contains("Enter")
                        && task_text.contains("Esc"),
                    "compact task actions remain visible: {task_text}"
                );
            }
            // Header positions align with real row starts on wide and 44x12.
            if !(width == 44 && height == 7) {
                let header_y = task_rows
                    .iter()
                    .position(|line| std::ptr::eq(line, task_header_row))
                    .unwrap() as u16;
                let data_y = task_rows
                    .iter()
                    .position(|line| line.contains("task-1"))
                    .unwrap() as u16;
                assert!(header_y < data_y, "{task_rows:?}");
                let id_x = marker_cell_x(&task_frame.cell_row(data_y), "task-1");
                let id_hx = marker_cell_x(&task_frame.cell_row(header_y), id_h);
                assert_eq!(
                    id_hx, id_x,
                    "{locale:?} {width}: ID header starts over task ids"
                );
                let subject_x = marker_cell_x(&task_frame.cell_row(data_y), "短任务");
                let task_hx = marker_cell_x(&task_frame.cell_row(header_y), task_h);
                assert_eq!(
                    task_hx, subject_x,
                    "{locale:?} {width}: task header starts over subjects"
                );
                let status_x = marker_cell_x(
                    &task_frame.cell_row(data_y),
                    if locale == Locale::Zh {
                        "待做"
                    } else {
                        "Pending"
                    },
                );
                let status_hx = marker_cell_x(&task_frame.cell_row(header_y), status_h);
                assert_eq!(
                    status_hx, status_x,
                    "{locale:?} {width}: status header starts over statuses"
                );
            }
            // Commands tab.
            press(&mut model, &mut editor, key(KeyCode::Tab));
            let job_frame = rendered(&mut model, width, height);
            let job_rows = job_frame.rows();
            let job_text = copy_text(&job_rows);
            let command_header = if locale == Locale::Zh {
                "Team·后台命令(1)"
            } else {
                "Team·Commands(1)"
            };
            assert!(job_text.contains(command_header), "{job_text}");
            assert!(
                job_text.contains("sleep60") && job_text.contains("sleep90"),
                "{job_text}"
            );
            let completed_word = if locale == Locale::Zh {
                "已完成"
            } else {
                "Completed"
            };
            assert!(
                job_text.contains(completed_word),
                "job completed synonym: {job_text}"
            );
            if width == 44 && height == 7 {
                assert!(
                    job_text.contains('▎'),
                    "compact job selected row remains: {job_text}"
                );
                assert!(
                    job_text.contains("Tab")
                        && job_text.contains("Enter")
                        && job_text.contains("Esc"),
                    "compact job actions remain visible: {job_text}"
                );
            }
            if !(width == 44 && height == 7) {
                // V5 places identifiers alongside the command. The status
                // column remains aligned beneath the counted background tab.
                let tab_y = job_rows
                    .iter()
                    .position(|line| line.contains('[') && line.contains("(1)"))
                    .unwrap();
                let data_y = job_rows
                    .iter()
                    .position(|line| line.contains("sleep 60"))
                    .unwrap();
                let done_y = job_rows
                    .iter()
                    .position(|line| line.contains("sleep 90"))
                    .unwrap();
                assert!(tab_y < data_y && data_y < done_y, "{job_rows:?}");
                let first = job_frame.cell_row(data_y as u16);
                let second = job_frame.cell_row(done_y as u16);
                assert_eq!(
                    marker_cell_x(&first, "sleep 60"),
                    marker_cell_x(&second, "sleep 90")
                );
                assert_eq!(
                    marker_cell_end(
                        &first,
                        if locale == Locale::Zh {
                            "运行中"
                        } else {
                            "Running"
                        }
                    ),
                    marker_cell_end(&second, completed_word)
                );
            }
        }
    }
    i18n::set_locale(Locale::Zh);
}

#[test]
fn member_footer_spacing_and_wide_narrow_action_degradation() {
    use dsh_build_tui::i18n::Locale;
    // 110x26 Chinese Members: Main excluded must not glue to h 收起; all
    // complete actions remain visible in the footer.
    i18n::set_locale(Locale::Zh);
    let members = json!([
        { "id": "a", "kind": "child", "label": "Atlas", "mode": "continuable", "residency": "resident", "turn": "output" },
        { "id": "b", "kind": "child", "label": "Birch", "mode": "continuable", "residency": "resident", "turn": "idle" },
        { "id": "c", "kind": "child", "label": "Cedar", "mode": "continuable", "residency": "exited" },
        { "id": "d", "kind": "child", "label": "Delta", "mode": "continuable", "residency": "exited" }
    ]);
    let mut model = TimelineModel::new();
    model.apply(&snapshot(
        1,
        members,
        json!([job("j1", "sleep 60", "running", "job detail")]),
        json!([]),
        json!({"running": 2, "limit": 8}),
    ));
    open_team(&mut model);
    let frame = rendered(&mut model, 110, 26);
    let footer = (0..frame.buf.area.height)
        .map(|y| visible_row(&frame.cell_row(y)))
        .find(|line| line.contains("主会话不占名额"))
        .expect("member footer");
    assert!(
        footer.contains("主会话不占名额") && !footer.contains("主会话不占名额h"),
        "main-excluded label keeps spacing: {footer:?}"
    );
    assert!(
        footer.contains("主会话不占名额 ") && footer.contains("h 收起"),
        "prefix and first action separated: {footer:?}"
    );
    for complete in [
        "h 收起",
        "m 关闭 Team",
        "Enter 查看记录",
        "Ctrl+T 收起",
        "Esc 关闭",
    ] {
        assert!(
            footer.contains(complete),
            "missing complete action {complete}: {footer:?}"
        );
    }
    assert!(
        !footer.contains("Ctrl+…") && !footer.contains("…"),
        "{footer:?}"
    );

    // 44x12 English Commands: no partial Ctrl+...; complete actions degrade
    // atomically and the help token keeps omitted actions discoverable.
    i18n::set_locale(Locale::En);
    let mut model = TimelineModel::new();
    model.apply(&snapshot(
        1,
        json!([]),
        json!([
            job("j1", "sleep 60", "running", "job detail 60"),
            job("j2", "sleep 90", "completed", "job detail 90")
        ]),
        json!([]),
        json!({"running": 1, "limit": 8}),
    ));
    let mut editor = TextArea::new();
    open_tab(&mut model, &mut editor, 2);
    let frame = rendered(&mut model, 44, 12);
    let rows = frame.rows();
    let footer = rows
        .iter()
        .find(|line| line.contains("Enter View"))
        .unwrap_or_else(|| panic!("commands footer: {rows:?}"));
    assert!(
        footer.contains("Esc Back") && !footer.contains('…'),
        "{footer:?}"
    );
    assert!(
        !footer.contains("Ctrl+"),
        "narrow footer must not clip an action: {footer:?}"
    );
    // `?` opens help containing the omitted complete action.
    press(&mut model, &mut editor, key(KeyCode::Char('?')));
    let help = copy_text(&rendered(&mut model, 44, 12).rows());
    assert!(
        help.contains("Ctrl+THide")
            && help.contains("Ctrl+XStopbyID")
            && help.contains("EnterDetails"),
        "help exposes all complete actions: {help}"
    );
    press(&mut model, &mut editor, key(KeyCode::Esc));

    // V5 narrow pages keep the primary action and a complete return hint.
    i18n::set_locale(Locale::Zh);
    let frame = rendered(&mut model, 44, 12);
    let footer = (0..frame.buf.area.height)
        .map(|y| visible_row(&frame.cell_row(y)))
        .find(|line| line.contains("Enter 详"))
        .unwrap_or_else(|| panic!("zh commands footer: {:?}", frame.rows()));
    assert!(
        footer.contains("Esc 返") && !footer.contains("Ctrl+"),
        "narrow zh actions fit: {footer:?}"
    );
    assert!(!footer.contains('…'), "{footer:?}");
    i18n::set_locale(Locale::Zh);
}

#[test]
fn task_command_detail_scrolling_is_isolated_clamped_and_resets_on_reopen() {
    i18n::set_locale(Locale::Zh);
    for is_task in [false, true] {
        let tab = if is_task { 1 } else { 2 };
        let long_subject = if is_task {
            format!("START10 {} END10", "对齐".repeat(60))
        } else {
            "long".to_string()
        };
        let long_desc = (0..18)
            .map(|i| format!("detail line {i:02} 长内容"))
            .chain(["END10_DESC".to_string()])
            .collect::<Vec<_>>()
            .join("\n");
        let long_entry = if is_task {
            task("task-long", &long_subject, "in_progress", &long_desc)
        } else {
            job(
                "job-long",
                &format!("sleep 120 # 中英 é {} END120", "long命令".repeat(24)),
                "running",
                &long_desc,
            )
        };
        let short_entry = if is_task {
            task("task-short", "SHORT10", "pending", "SHORT_DETAIL")
        } else {
            job("job-short", "SHORT120", "completed", "SHORT_DETAIL")
        };
        let make = |rev: u64, entries: serde_json::Value| {
            if is_task {
                snapshot(
                    rev,
                    json!([]),
                    json!([]),
                    entries,
                    json!({"running": 0, "limit": 8}),
                )
            } else {
                snapshot(
                    rev,
                    json!([]),
                    entries,
                    json!([]),
                    json!({"running": 1, "limit": 8}),
                )
            }
        };
        let long_marker = "END10_DESC";
        let end_marker = if is_task { "END10" } else { "END120" };
        let top_marker = if is_task { "START10" } else { "sleep120" };
        let mut model = TimelineModel::new();
        model.apply(&make(1, json!([long_entry, short_entry])));
        let mut editor = TextArea::new();
        open_tab(&mut model, &mut editor, tab);
        press(&mut model, &mut editor, key(KeyCode::Enter));
        let top = copy_text(&rendered(&mut model, 44, 7).rows());
        assert!(top.contains(back_hint(is_task)), "{top}");
        assert!(
            top.contains(top_marker) || (is_task && top.contains("任务ID")),
            "{top}"
        );
        assert!(!top.contains(long_marker), "long marker below fold: {top}");

        // End reaches the bottom of the wrapped detail; Home returns to top.
        press(&mut model, &mut editor, key(KeyCode::End));
        let end_frame = rendered(&mut model, 44, 7);
        let end = copy_text(&end_frame.rows());
        let end_lines = detail_body_lines(&end_frame);
        let expected_last = if is_task { "END10_DESC" } else { "job-long" };
        assert_eq!(
            end_lines.last().map(String::as_str),
            Some(expected_last),
            "End stops at the exact last body line, not a substring: {end_lines:?}"
        );
        assert!(
            end_lines.iter().any(|line| line == long_marker),
            "End shows the real END10_DESC line: {end_lines:?} ({end})"
        );
        // Reaching the wrapped subject/command END marker needs scrolling and
        // must not match the longer END10_DESC description marker.
        press(&mut model, &mut editor, key(KeyCode::Home));
        let mut saw_end_marker = false;
        for _ in 0..60 {
            let frame = rendered(&mut model, 44, 7);
            let lines = detail_body_lines(&frame);
            if lines
                .iter()
                .any(|line| line.split_whitespace().last() == Some(end_marker))
            {
                saw_end_marker = true;
                break;
            }
            press(&mut model, &mut editor, key(KeyCode::Down));
        }
        assert!(saw_end_marker, "44x7 detail can reach exact {end_marker}");
        press(&mut model, &mut editor, key(KeyCode::Home));
        let home = copy_text(&rendered(&mut model, 44, 7).rows());
        assert!(
            home.contains(top_marker) || (is_task && home.contains("任务ID")),
            "{home}"
        );
        assert!(!home.contains(long_marker), "Home returns top: {home}");

        // PageDown uses wrapped body height, not the list selection; selection
        // and detail object stay unchanged while scrolling.
        press(&mut model, &mut editor, key(KeyCode::PageDown));
        let paged = copy_text(&rendered(&mut model, 44, 7).rows());
        assert!(paged.contains(back_hint(is_task)), "{paged}");
        press(&mut model, &mut editor, key(KeyCode::Down));
        let down = copy_text(&rendered(&mut model, 44, 7).rows());
        assert!(down.contains(back_hint(is_task)), "{down}");
        press(&mut model, &mut editor, key(KeyCode::PageUp));
        press(&mut model, &mut editor, key(KeyCode::Home));
        // Extra Up at top stays clamped and still shows detail, not list.
        press(&mut model, &mut editor, key(KeyCode::Up));
        let clamped_top = copy_text(&rendered(&mut model, 44, 7).rows());
        assert!(clamped_top.contains(back_hint(is_task)), "{clamped_top}");
        assert!(
            clamped_top.contains(top_marker) || (is_task && clamped_top.contains("任务ID")),
            "{clamped_top}"
        );

        // Esc returns to list with the original ID selected; Enter reopens at top.
        press(&mut model, &mut editor, key(KeyCode::Esc));
        let list = copy_text(&rendered(&mut model, 44, 7).rows());
        assert!(list.contains("▎"), "{list}");
        assert!(
            list.contains(if is_task { "task-long" } else { "sleep120" }),
            "{list}"
        );
        assert!(!list.contains(back_hint(is_task)), "{list}");
        press(&mut model, &mut editor, key(KeyCode::PageDown)); // list page changes selection? two rows clamps
        // Reselect long row for detail reopen.
        press(&mut model, &mut editor, key(KeyCode::Home));
        let long_row_y = rendered(&mut model, 44, 7)
            .rows()
            .iter()
            .position(|line| {
                let c: String = line.chars().filter(|c| !c.is_whitespace()).collect();
                c.contains(if is_task { "task-long" } else { "sleep120" })
            })
            .expect("visible long row");
        assert!(long_row_y > 0);
        press(&mut model, &mut editor, key(KeyCode::Enter));
        let reopened = copy_text(&rendered(&mut model, 44, 7).rows());
        assert!(
            reopened.contains(top_marker) || (is_task && reopened.contains("任务ID")),
            "reopen starts at top after Esc: {reopened}"
        );
        assert!(!reopened.contains(long_marker), "{reopened}");
        let kill = press_raw(
            &mut model,
            &mut editor,
            KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL),
        );
        if is_task {
            assert!(kill.is_empty(), "task detail has no kill target: {kill:?}");
        } else {
            assert_eq!(kill.len(), 1, "{kill:?}");
            assert_eq!(kill[0].r#type, "job-kill");
            assert_eq!(kill[0].job_id.as_deref(), Some("job-long"));
        }

        // Enter again exits detail; re-enter also starts at top after scroll.
        press(&mut model, &mut editor, key(KeyCode::End));
        press(&mut model, &mut editor, key(KeyCode::Enter));
        let list2 = copy_text(&rendered(&mut model, 44, 7).rows());
        assert!(!list2.contains(back_hint(is_task)), "{list2}");
        assert!(list2.contains("▎"), "{list2}");
        press(&mut model, &mut editor, key(KeyCode::Enter));
        let reopened2 = copy_text(&rendered(&mut model, 44, 7).rows());
        assert!(
            reopened2.contains(top_marker) || (is_task && reopened2.contains("任务ID")),
            "reopen after Enter starts at top: {reopened2}"
        );
        assert!(!reopened2.contains(long_marker), "{reopened2}");

        // Tab switch closes detail and resets scroll; closing/reopening the
        // panel also starts at the top.
        press(&mut model, &mut editor, key(KeyCode::End));
        press(&mut model, &mut editor, key(KeyCode::Tab));
        let other_tab = copy_text(&rendered(&mut model, 44, 7).rows());
        assert!(!other_tab.contains(back_hint(is_task)), "{other_tab}");
        press(&mut model, &mut editor, key(KeyCode::Tab));
        press(&mut model, &mut editor, key(KeyCode::Tab));
        press(&mut model, &mut editor, key(KeyCode::Home));
        press(&mut model, &mut editor, key(KeyCode::Enter));
        let after_tab = copy_text(&rendered(&mut model, 44, 7).rows());
        assert!(
            after_tab.contains(top_marker) || (is_task && after_tab.contains("任务ID")),
            "tab return detail starts top: {after_tab}"
        );
        assert!(!after_tab.contains(long_marker), "{after_tab}");
        press(&mut model, &mut editor, key(KeyCode::End));
        press(
            &mut model,
            &mut editor,
            KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL),
        );
        // Reopening the panel restores the detail at top (never at old End).
        press(
            &mut model,
            &mut editor,
            KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL),
        );
        let after_panel = copy_text(&rendered(&mut model, 44, 7).rows());
        if after_panel.contains(back_hint(is_task)) {
            assert!(
                !after_panel.contains(long_marker),
                "panel reopen starts top: {after_panel}"
            );
        }

        // Short detail: every scroll key stays clamped at zero and never shows
        // another object or closes detail.
        let mut short_model = TimelineModel::new();
        short_model.apply(&make(1, json!([short_entry])));
        let mut short_editor = TextArea::new();
        open_tab(&mut short_model, &mut short_editor, tab);
        press(&mut short_model, &mut short_editor, key(KeyCode::Enter));
        let before = copy_text(&rendered(&mut short_model, 44, 7).rows());
        assert!(before.contains("SHORT_DETAIL"), "{before}");
        for code in [
            KeyCode::Down,
            KeyCode::PageDown,
            KeyCode::End,
            KeyCode::Up,
            KeyCode::PageUp,
            KeyCode::Home,
        ] {
            press(&mut short_model, &mut short_editor, key(code));
            let after = copy_text(&rendered(&mut short_model, 44, 7).rows());
            assert!(
                after.contains("SHORT_DETAIL") && after.contains(back_hint(is_task)),
                "{code:?}: {after}"
            );
        }
    }
    i18n::set_locale(Locale::Zh);
}

#[test]
fn empty_navigation_does_not_clear_stale_until_unique_object_is_reselected() {
    i18n::set_locale(Locale::Zh);
    for is_task in [false, true] {
        let tab = if is_task { 1 } else { 2 };
        let make = |rev: u64, entries: serde_json::Value| {
            if is_task {
                snapshot(
                    rev,
                    json!([]),
                    json!([]),
                    entries,
                    json!({"running": 0, "limit": 8}),
                )
            } else {
                snapshot(
                    rev,
                    json!([]),
                    entries,
                    json!([]),
                    json!({"running": 2, "limit": 8}),
                )
            }
        };
        let item = |id: &str, tag: &str, status: &str| {
            if is_task {
                task(
                    id,
                    &format!("SUBJECT_{tag}"),
                    status,
                    &format!("DETAIL_{tag}"),
                )
            } else {
                job(id, &format!("CMD_{tag}"), status, &format!("DETAIL_{tag}"))
            }
        };
        let detail_visible = |screen: &str, tag: &str| {
            screen.contains(&format!("DETAIL_{tag}")) && screen.contains(back_hint(is_task))
        };
        let b_status = if is_task { "pending" } else { "running" };
        let a_status = if is_task { "in_progress" } else { "running" };
        for nav in [
            KeyCode::Down,
            KeyCode::Home,
            KeyCode::Up,
            KeyCode::End,
            KeyCode::PageDown,
            KeyCode::PageUp,
        ] {
            let mut model = TimelineModel::new();
            model.apply(&make(1, json!([item("A", "A", a_status)])));
            let mut editor = TextArea::new();
            open_tab(&mut model, &mut editor, tab);
            press(&mut model, &mut editor, key(KeyCode::Enter));
            assert!(
                detail_visible(&copy_text(&rendered(&mut model, 110, 26).rows()), "A"),
                "{is_task} {nav:?}: setup detail A"
            );
            model.apply(&make(2, json!([])));
            let blank = copy_text(&rendered(&mut model, 110, 26).rows());
            assert!(blank.contains("所选条目已不在列表"), "{blank}");
            // Empty-list navigation has no target to reselect.
            press(&mut model, &mut editor, key(nav));
            let after_empty_nav = copy_text(&rendered(&mut model, 110, 26).rows());
            assert!(
                after_empty_nav.contains("所选条目已不在列表") && !after_empty_nav.contains('▎'),
                "{is_task} {nav:?} must not clear stale on an empty table: {after_empty_nav}"
            );
            let blank_action = press_raw(
                &mut model,
                &mut editor,
                KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL),
            );
            assert!(
                blank_action.is_empty(),
                "{is_task} {nav:?}: empty-list Ctrl+X must not emit: {blank_action:?}"
            );
            // Repeated empty snapshots must not turn the stale cursor into B.
            model.apply(&make(3, json!([])));
            let still_empty = copy_text(&rendered(&mut model, 110, 26).rows());
            assert!(
                still_empty.contains("所选条目已不在列表"),
                "{is_task} {nav:?}: {still_empty}"
            );
            model.apply(&make(4, json!([item("B", "B", b_status)])));
            let arrived = copy_text(&rendered(&mut model, 110, 26).rows());
            assert!(
                arrived.contains("所选条目已不在列表")
                    && !arrived.contains('▎')
                    && !arrived.contains("DETAIL_B"),
                "{is_task} {nav:?}: B must wait for an explicit selection: {arrived}"
            );
            assert!(
                press(&mut model, &mut editor, key(KeyCode::Enter)).is_empty(),
                "{is_task} {nav:?}: Enter must not open B while stale"
            );
            assert!(
                !detail_visible(&copy_text(&rendered(&mut model, 110, 26).rows()), "B"),
                "{is_task} {nav:?}: B detail stayed closed"
            );
            let blocked = press_raw(
                &mut model,
                &mut editor,
                KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL),
            );
            assert!(
                blocked.is_empty(),
                "{is_task} {nav:?}: Ctrl+X must not emit while stale: {blocked:?}"
            );
            // With B actually present, movement is an explicit reselect.
            let reselect = if matches!(
                nav,
                KeyCode::Home | KeyCode::End | KeyCode::Up | KeyCode::PageUp
            ) {
                KeyCode::Down
            } else {
                KeyCode::Home
            };
            press(&mut model, &mut editor, key(reselect));
            let selected = copy_text(&rendered(&mut model, 110, 26).rows());
            assert!(
                !selected.contains("所选条目已不在列表")
                    && selected.contains('▎')
                    && selected.contains(if is_task { "SUBJECT_B" } else { "CMD_B" }),
                "{is_task} {nav:?} reselect {reselect:?}: {selected}"
            );
            if is_task {
                assert!(
                    press_raw(
                        &mut model,
                        &mut editor,
                        KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL),
                    )
                    .is_empty()
                );
            } else {
                let actions = press_raw(
                    &mut model,
                    &mut editor,
                    KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL),
                );
                assert_eq!(actions.len(), 1, "one explicit job-kill: {actions:?}");
                assert_eq!(actions[0].r#type, "job-kill");
                assert_eq!(actions[0].job_id.as_deref(), Some("B"));
            }
            press(&mut model, &mut editor, key(KeyCode::Enter));
            let detail_b = copy_text(&rendered(&mut model, 110, 26).rows());
            assert!(
                detail_visible(&detail_b, "B") && !detail_b.contains("DETAIL_A"),
                "{is_task} {nav:?}: {detail_b}"
            );
            press(&mut model, &mut editor, key(KeyCode::Esc));
            let back = copy_text(&rendered(&mut model, 110, 26).rows());
            assert!(
                back.contains('▎')
                    && back.contains(if is_task { "SUBJECT_B" } else { "CMD_B" })
                    && !detail_visible(&back, "B"),
                "{is_task} {nav:?} back to B: {back}"
            );
        }

        // Fresh empty list navigation before the first data snapshot is the
        // normal first-load path and still selects the first real object.
        let mut fresh = TimelineModel::new();
        fresh.apply(&make(1, json!([])));
        let mut editor = TextArea::new();
        open_tab(&mut fresh, &mut editor, tab);
        press(&mut fresh, &mut editor, key(KeyCode::Down));
        press(&mut fresh, &mut editor, key(KeyCode::Home));
        fresh.apply(&make(2, json!([item("B", "B", b_status)])));
        let loaded = copy_text(&rendered(&mut fresh, 110, 26).rows());
        assert!(
            !loaded.contains("所选条目已不在列表")
                && loaded.contains('▎')
                && loaded.contains(if is_task { "SUBJECT_B" } else { "CMD_B" }),
            "{is_task}: normal first load with empty nav: {loaded}"
        );
        press(&mut fresh, &mut editor, key(KeyCode::Enter));
        assert!(
            detail_visible(&copy_text(&rendered(&mut fresh, 110, 26).rows()), "B"),
            "{is_task}: first load opens B detail"
        );
    }
    i18n::set_locale(Locale::Zh);
}

#[test]
fn tab_switch_from_detail_exits_even_when_target_has_no_rows_and_resets_scroll() {
    i18n::set_locale(Locale::Zh);
    let desc = (0..28)
        .map(|i| format!("DETAIL_LINE_{i:02}"))
        .chain(["DETAIL_TAIL".to_string()])
        .collect::<Vec<_>>()
        .join("\n");
    let task_entry = task("A", "LONG_TASK", "in_progress", &desc);
    let job_entry = job("jA", "CMD_A", "running", &desc);
    let cases = [
        (
            true,
            key(KeyCode::Tab),
            "Jobs",
            "暂无后台命令",
            key(KeyCode::BackTab),
        ),
        (
            true,
            key(KeyCode::BackTab),
            "Members",
            "暂无成员",
            key(KeyCode::Tab),
        ),
        (
            true,
            KeyEvent::new(KeyCode::Tab, KeyModifiers::SHIFT),
            "Members",
            "暂无成员",
            key(KeyCode::Tab),
        ),
        (
            false,
            key(KeyCode::Tab),
            "Members",
            "暂无成员",
            key(KeyCode::BackTab),
        ),
        (
            false,
            key(KeyCode::BackTab),
            "Tasks",
            "暂无共享任务",
            key(KeyCode::Tab),
        ),
    ];
    for (is_task, switch_event, target_label, target_empty, return_event) in cases {
        let source_tab = if is_task { 1 } else { 2 };
        let target_index = match target_label {
            "Members" => 0,
            "Tasks" => 1,
            "Jobs" => 2,
            _ => unreachable!(),
        };
        let event = if is_task {
            snapshot(
                1,
                json!([]),
                json!([]),
                json!([task_entry.clone()]),
                json!({"running": 0, "limit": 8}),
            )
        } else {
            snapshot(
                1,
                json!([]),
                json!([job_entry.clone()]),
                json!([]),
                json!({"running": 1, "limit": 8}),
            )
        };
        // Direct list-entry control for the same empty target page.
        let mut control = TimelineModel::new();
        control.apply(&event);
        let mut control_editor = TextArea::new();
        open_tab(&mut control, &mut control_editor, target_index);
        let control_list = copy_text(&rendered(&mut control, 110, 26).rows());
        assert!(
            control_list.contains(target_empty),
            "{target_label}: {control_list}"
        );
        assert!(
            !control_list.contains(back_hint(source_tab == 1)),
            "{target_label}"
        );
        press(&mut control, &mut control_editor, key(KeyCode::Char('?')));
        let control_help = copy_text(&rendered(&mut control, 110, 26).rows());
        assert!(
            control_help.contains("Esc关闭面板")
                && !control_help.contains("滚动正文")
                && !control_help.contains(&format!("│{}", back_hint(source_tab == 1))),
            "{target_label} list help control: {control_help}"
        );
        press(&mut control, &mut control_editor, key(KeyCode::Esc));
        assert!(
            copy_text(&rendered(&mut control, 110, 26).rows()).contains(target_empty),
            "{target_label}: first Esc closes help"
        );
        press(&mut control, &mut control_editor, key(KeyCode::Esc));
        assert!(
            !rendered(&mut control, 110, 26)
                .rows()
                .iter()
                .any(|line| line.contains('╭')),
            "{target_label}: second Esc closes Team from list"
        );

        let mut model = TimelineModel::new();
        model.apply(&event);
        let mut editor = TextArea::new();
        open_tab(&mut model, &mut editor, source_tab);
        press(&mut model, &mut editor, key(KeyCode::Enter));
        let _ = rendered(&mut model, 110, 26);
        let detail = copy_text(&rendered(&mut model, 110, 26).rows());
        assert!(
            detail.contains(back_hint(source_tab == 1)),
            "{target_label}: detail open"
        );
        press(&mut model, &mut editor, key(KeyCode::End));
        let bottom = copy_text(&rendered(&mut model, 110, 26).rows());
        assert!(
            bottom.contains("DETAIL_TAIL") && bottom.contains(back_hint(source_tab == 1)),
            "{target_label}: detail scrolled to bottom: {bottom}"
        );
        press(&mut model, &mut editor, switch_event.clone());
        let switched = copy_text(&rendered(&mut model, 110, 26).rows());
        assert!(
            switched.contains(target_empty),
            "{target_label}: {switched}"
        );
        assert!(
            !switched.contains(back_hint(source_tab == 1)) && !switched.contains("DETAIL_TAIL"),
            "{target_label}: switch must be direct list state: {switched}"
        );
        assert_eq!(
            switched, control_list,
            "switch to empty {target_label} matches direct list entry"
        );

        // Return to the source tab and reopen: detail scroll was reset.
        press(&mut model, &mut editor, return_event);
        press(&mut model, &mut editor, key(KeyCode::Enter));
        let reopened = copy_text(&rendered(&mut model, 110, 26).rows());
        assert!(
            reopened.contains(back_hint(source_tab == 1))
                && reopened.contains("DETAIL_LINE_00")
                && !reopened.contains("DETAIL_TAIL"),
            "scroll reset after returning from {target_label}: {reopened}"
        );

        // Switching again from the reopened detail gives list help, whose
        // first Esc closes help and whose next Esc closes Team in one press.
        press(&mut model, &mut editor, switch_event);
        let list_again = copy_text(&rendered(&mut model, 110, 26).rows());
        assert_eq!(
            list_again, control_list,
            "{target_label}: second switch still lands on list"
        );
        press(&mut model, &mut editor, key(KeyCode::Char('?')));
        let help = copy_text(&rendered(&mut model, 110, 26).rows());
        assert_eq!(
            help, control_help,
            "{target_label}: list help on empty page"
        );
        press(&mut model, &mut editor, key(KeyCode::Esc));
        let after_help = copy_text(&rendered(&mut model, 110, 26).rows());
        assert!(
            after_help.contains(target_empty) && !after_help.contains(back_hint(source_tab == 1)),
            "{target_label}: help Esc returns to list: {after_help}"
        );
        press(&mut model, &mut editor, key(KeyCode::Esc));
        assert!(
            !rendered(&mut model, 110, 26)
                .rows()
                .iter()
                .any(|line| line.contains('╭')),
            "{target_label}: one Esc after help closes Team"
        );
    }
    i18n::set_locale(Locale::Zh);
}

#[test]
fn tab_switch_from_detail_to_disabled_empty_members_previews_before_enable() {
    i18n::set_locale(Locale::Zh);
    let make = |enabled: bool| {
        control(
            kind::WORK_SURFACE_SNAPSHOT,
            json!({
                "sessionId": "parent", "generation": 1, "revision": 1, "initial": false,
                "jobs": [job("jA", "CMD_A", "running", "DETAIL_A")],
                "subagents": [],
                "team": {
                    "available": true, "enabled": enabled, "saving": false,
                    "mode": {"revision": 1, "profile": "demo", "access": "available", "stage": "idle"},
                    "tasks": [], "capacity": {"running": 1, "limit": 8}
                }
            }),
        )
    };
    // Direct list control on the disabled empty Members page.
    let mut control = TimelineModel::new();
    control.apply(&make(false));
    let mut control_editor = TextArea::new();
    open_team(&mut control);
    let control_screen = copy_text(&rendered(&mut control, 110, 26).rows());
    assert!(
        control_screen.contains("Team未开启·Enter或m开启"),
        "{control_screen}"
    );
    assert!(
        !control_screen.contains(back_hint(false)),
        "{control_screen}"
    );
    assert!(press_raw(&mut control, &mut control_editor, key(KeyCode::Enter)).is_empty());
    let actions = press_raw(&mut control, &mut control_editor, key(KeyCode::Enter));
    assert_eq!(actions.len(), 1, "{actions:?}");
    assert_eq!(actions[0].r#type, "team-mode");
    assert_eq!(actions[0].scope.as_deref(), Some("enable"));

    // Command detail -> Tab wraps to the disabled empty Members page.
    let mut model = TimelineModel::new();
    model.apply(&make(false));
    let mut editor = TextArea::new();
    open_tab(&mut model, &mut editor, 2);
    press(&mut model, &mut editor, key(KeyCode::Enter));
    assert!(
        copy_text(&rendered(&mut model, 110, 26).rows()).contains(back_hint(false)),
        "job detail open"
    );
    press(&mut model, &mut editor, key(KeyCode::Tab));
    let empty = copy_text(&rendered(&mut model, 110, 26).rows());
    assert!(
        empty.contains("Team未开启·Enter或m开启")
            && !empty.contains(back_hint(false))
            && !empty.contains("DETAIL_A"),
        "disabled members target is a direct list state: {empty}"
    );
    assert!(press_raw(&mut model, &mut editor, key(KeyCode::Enter)).is_empty());
    let actions = press_raw(&mut model, &mut editor, key(KeyCode::Enter));
    assert_eq!(
        actions.len(),
        1,
        "confirmation emits one enable: {actions:?}"
    );
    assert_eq!(actions[0].r#type, "team-mode");
    assert_eq!(actions[0].scope.as_deref(), Some("enable"));
    i18n::set_locale(Locale::Zh);
}

#[test]
fn tab_switch_from_detail_to_group_only_members_exits_detail() {
    i18n::set_locale(Locale::Zh);
    let mut model = TimelineModel::new();
    model.apply(&snapshot(
        1,
        json!([
            {"id":"e1","kind":"child","label":"Exited","mode":"continuable","residency":"exited"}
        ]),
        json!([job("jA", "CMD_A", "running", "DETAIL_A")]),
        json!([]),
        json!({"running": 0, "limit": 8}),
    ));
    let mut editor = TextArea::new();
    open_team(&mut model);
    press(&mut model, &mut editor, key(KeyCode::Char('h')));
    let hidden = copy_text(&rendered(&mut model, 110, 26).rows());
    assert!(
        hidden.contains("已退出(1)") && !hidden.contains("Exited"),
        "history hidden leaves only the group row: {hidden}"
    );
    press(&mut model, &mut editor, key(KeyCode::Tab));
    press(&mut model, &mut editor, key(KeyCode::Tab));
    press(&mut model, &mut editor, key(KeyCode::Enter));
    assert!(
        copy_text(&rendered(&mut model, 110, 26).rows()).contains(back_hint(false)),
        "job detail open"
    );
    press(&mut model, &mut editor, key(KeyCode::Tab));
    let group_only = copy_text(&rendered(&mut model, 110, 26).rows());
    assert!(
        group_only.contains("已退出(1)") && !group_only.contains(back_hint(false)),
        "group-only target is a direct list state: {group_only}"
    );
    press(&mut model, &mut editor, key(KeyCode::Esc));
    assert!(
        !rendered(&mut model, 110, 26)
            .rows()
            .iter()
            .any(|line| line.contains('╭')),
        "one Esc closes Team from group-only target"
    );
    i18n::set_locale(Locale::Zh);
}

#[test]
fn detail_help_describes_scrolling_and_preserves_scroll_after_help_exit() {
    for locale in [Locale::Zh, Locale::En] {
        i18n::set_locale(locale);
        let zh = locale == Locale::Zh;
        let compact = |text: &str| {
            text.chars()
                .filter(|c| !c.is_whitespace())
                .collect::<String>()
        };
        let detail_scroll = if zh { "滚动正文" } else { "Scroll detail" };
        let detail_page = if zh {
            "正文翻页"
        } else {
            "Scroll detail page"
        };
        let detail_ends = if zh {
            "正文首尾"
        } else {
            "Detail top/bottom"
        };
        let list_select = if zh { "选择条目" } else { "Select item" };
        let back = if zh {
            "返回上一层"
        } else {
            "Back to panel"
        };
        for is_task in [false, true] {
            let tab = if is_task { 1 } else { 2 };
            let make = |rev: u64, entries: serde_json::Value| {
                if is_task {
                    snapshot(
                        rev,
                        json!([]),
                        json!([]),
                        entries,
                        json!({"running": 0, "limit": 8}),
                    )
                } else {
                    snapshot(
                        rev,
                        json!([]),
                        entries,
                        json!([]),
                        json!({"running": 1, "limit": 8}),
                    )
                }
            };
            let desc = (0..24)
                .map(|i| format!("long detail row {i:02} 内容"))
                .chain(["END10_DESC".to_string()])
                .collect::<Vec<_>>()
                .join("\n");
            let item = if is_task {
                task("task-H", "HELP_TASK_START", "in_progress", &desc)
            } else {
                job(
                    "j-H",
                    &format!("j-H HELP_CMD_START {} END120", "long命令".repeat(24)),
                    "running",
                    &desc,
                )
            };
            let expected_last = if is_task { "END10_DESC" } else { "j-H" };
            for (width, height) in [(44u16, 7u16), (110, 26)] {
                let mut model = TimelineModel::new();
                model.apply(&make(1, json!([item.clone()])));
                let mut editor = TextArea::new();
                open_tab(&mut model, &mut editor, tab);
                // List help keeps list-selection wording.
                if width == 44 {
                    press(&mut model, &mut editor, key(KeyCode::Char('?')));
                    let list_help = copy_text(&rendered(&mut model, width, height).rows());
                    assert!(
                        list_help.contains(&compact(list_select)),
                        "{locale:?} list help keeps selection copy: {list_help}"
                    );
                    press(&mut model, &mut editor, key(KeyCode::Esc));
                }
                press(&mut model, &mut editor, key(KeyCode::Enter));
                let _ = rendered(&mut model, width, height);
                press(&mut model, &mut editor, key(KeyCode::End));
                let bottom_frame = rendered(&mut model, width, height);
                let body = detail_body_lines(&bottom_frame);
                assert_eq!(
                    body.last().map(String::as_str),
                    Some(expected_last),
                    "{locale:?}/{is_task:?}/{width}x{height} last detail line: {body:?}"
                );
                let saved_bottom = body.last().cloned();
                press(&mut model, &mut editor, key(KeyCode::Char('?')));
                let help_frame = rendered(&mut model, width, height);
                let help_compact = copy_text(&help_frame.rows());
                assert!(
                    help_compact.contains(&compact(detail_scroll)),
                    "{locale:?}/{is_task:?} help names body scrolling: {help_compact}"
                );
                assert!(
                    !help_compact.contains(&compact(list_select)),
                    "{locale:?}/{is_task:?} detail help must not claim list selection: {help_compact}"
                );
                assert!(
                    !help_compact.contains(&compact(if zh {
                        "Enter 详情"
                    } else {
                        "Enter Details"
                    })),
                    "{locale:?}/{is_task:?} Enter is return, not open-detail: {help_compact}"
                );
                let wheel_key = if zh { "滚轮" } else { "Wheel" };
                if width == 110 {
                    for expected in [detail_scroll, detail_page, "Home/End", wheel_key, back] {
                        assert!(
                            help_compact.contains(&compact(expected)),
                            "{locale:?}/{is_task:?} help missing {expected:?}: {help_compact}"
                        );
                    }
                    for expected in ["Enter", "Esc"] {
                        assert!(
                            help_compact.contains(expected),
                            "{locale:?}/{is_task:?} help missing key {expected:?}: {help_compact}"
                        );
                    }
                    assert!(
                        help_compact.contains(&compact(detail_ends)),
                        "{locale:?}/{is_task:?} help missing ends copy: {help_compact}"
                    );
                } else {
                    // At 44x7 help is scrollable; PageDown/End reveal the rest
                    // of the key list without touching the underlying detail.
                    let mut help_scrolled = help_compact.clone();
                    press(&mut model, &mut editor, key(KeyCode::PageDown));
                    help_scrolled.push_str(&copy_text(&rendered(&mut model, width, height).rows()));
                    press(&mut model, &mut editor, key(KeyCode::End));
                    let help_end = copy_text(&rendered(&mut model, width, height).rows());
                    help_scrolled.push_str(&help_end);
                    let wheel_key = if zh { "滚轮" } else { "Wheel" };
                    for expected in [detail_scroll, detail_page, "Home/End", wheel_key, back] {
                        assert!(
                            help_scrolled.contains(&compact(expected)),
                            "{locale:?}/{is_task:?} 44x7 help missing {expected:?}: {help_scrolled}"
                        );
                    }
                    assert!(
                        help_end.contains("Esc") || help_end.contains(&compact("返回")),
                        "{locale:?}/{is_task:?} help end footer: {help_end}"
                    );
                }
                // Leaving help restores the same detail at its saved scroll.
                press(&mut model, &mut editor, key(KeyCode::Esc));
                let restored_frame = rendered(&mut model, width, height);
                let restored = detail_body_lines(&restored_frame);
                assert_eq!(
                    restored.last().cloned(),
                    saved_bottom,
                    "{locale:?}/{is_task:?}/{width}x{height} help exit preserves detail scroll: {restored:?}"
                );
                assert!(
                    copy_text(&restored_frame.rows()).contains(if zh {
                        back_hint(is_task)
                    } else if is_task {
                        "EscBacktopanel"
                    } else {
                        "EscBack"
                    }),
                    "{locale:?}/{is_task:?}/{width}x{height}: detail stayed open"
                );
                // `?` also exits help and likewise preserves the detail scroll.
                press(&mut model, &mut editor, key(KeyCode::Char('?')));
                press(&mut model, &mut editor, key(KeyCode::Char('?')));
                let restored2 = detail_body_lines(&rendered(&mut model, width, height));
                assert_eq!(
                    restored2.last().cloned(),
                    saved_bottom,
                    "{locale:?}/{is_task:?}/{width}x{height} ? exit preserves scroll"
                );
                // Callback target is the real selected object while detail is open.
                let actions = press_raw(
                    &mut model,
                    &mut editor,
                    KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL),
                );
                if is_task {
                    assert!(
                        actions.is_empty(),
                        "tasks have no stop callback: {actions:?}"
                    );
                } else {
                    assert_eq!(actions.len(), 1, "{actions:?}");
                    assert_eq!(actions[0].r#type, "job-kill");
                    assert_eq!(actions[0].job_id.as_deref(), Some("j-H"));
                }
                // Enter returns to the list with the original ID highlighted,
                // and reopening starts at the top.
                press(&mut model, &mut editor, key(KeyCode::Enter));
                let list_frame = rendered(&mut model, width, height);
                let list_text = copy_text(&list_frame.rows());
                let expected_id = if is_task { "task-H" } else { "j-H" };
                assert!(
                    list_text.contains(expected_id)
                        && list_text.contains('▎')
                        && !list_text.contains(if zh {
                            back_hint(is_task)
                        } else if is_task {
                            "EscBacktopanel"
                        } else {
                            "EscBack"
                        }),
                    "{locale:?}/{is_task:?}/{width}x{height} Enter returns to selected ID: {list_text}"
                );
                press(&mut model, &mut editor, key(KeyCode::Enter));
                let reopened = rendered(&mut model, width, height);
                let reopened_lines = detail_body_lines(&reopened);
                assert!(
                    reopened_lines
                        .first()
                        .is_some_and(|line| line.contains(if is_task {
                            "task-H"
                        } else {
                            "HELP_CMD_START"
                        })),
                    "{locale:?}/{is_task:?}/{width}x{height} reopen starts top: {reopened_lines:?}"
                );
                assert_ne!(
                    reopened_lines.last().map(String::as_str),
                    Some(expected_last),
                    "{locale:?}/{is_task:?}/{width}x{height} reopen is not bottom"
                );
                press(&mut model, &mut editor, key(KeyCode::Esc));
            }
        }
    }
    i18n::set_locale(Locale::Zh);
}

#[test]
fn single_character_id_header_is_readable_when_space_allows_and_degrades_when_narrow() {
    for locale in [Locale::Zh, Locale::En] {
        i18n::set_locale(locale);
        let zh = locale == Locale::Zh;
        let task_header = if zh { "任务" } else { "Task" };
        let empty_text = if zh {
            "暂无共享任务"
        } else {
            "No shared tasks"
        };
        for (width, height) in [(110u16, 26u16), (44, 12), (44, 7)] {
            let mut model = TimelineModel::new();
            model.apply(&snapshot(
                1,
                json!([]),
                json!([]),
                json!([task("B", "Task B", "pending", "detail B")]),
                json!({"running": 0, "limit": 8}),
            ));
            let mut editor = TextArea::new();
            open_tab(&mut model, &mut editor, 1);
            let frame = rendered(&mut model, width, height);
            let rows = frame.rows();
            let text = copy_text(&rows);
            assert!(
                text.contains('B') && rows.iter().any(|row| row.contains("Task B")),
                "{rows:?}"
            );
            let header_y = rows
                .iter()
                .position(|line| {
                    let cells: String = line.chars().filter(|c| !c.is_whitespace()).collect();
                    cells.contains("ID") && cells.contains(task_header)
                })
                .unwrap_or_else(|| {
                    panic!("{locale:?} {width}x{height}: readable ID header missing: {rows:?}")
                }) as u16;
            assert!(
                !frame.cell_row(header_y).iter().any(|cell| cell == "…"),
                "{locale:?} {width}x{height}: single-char ID header not ellipsis: {:?}",
                rows[header_y as usize]
            );
            let data_y = rows
                .iter()
                .position(|line| line.contains("Task B"))
                .unwrap() as u16;
            let id_x = marker_cell_x(&frame.cell_row(data_y), "B");
            let id_hx = marker_cell_x(&frame.cell_row(header_y), "ID");
            assert_eq!(
                id_hx, id_x,
                "{locale:?} {width}x{height}: ID header aligns with single-char ID"
            );
            let body_x = marker_cell_x(&frame.cell_row(data_y), "Task B");
            let body_hx = marker_cell_x(&frame.cell_row(header_y), task_header);
            assert_eq!(
                body_hx, body_x,
                "{locale:?} {width}x{height}: body header aligns after padded ID"
            );
        }
        // Empty table keeps the existing degradation (body heading only, no
        // fabricated leading column) and narrow widths still render rows.
        let mut empty = TimelineModel::new();
        empty.apply(&snapshot(
            1,
            json!([]),
            json!([]),
            json!([]),
            json!({"running": 0, "limit": 8}),
        ));
        let mut editor = TextArea::new();
        open_tab(&mut empty, &mut editor, 1);
        let compact_line = |line: &str| {
            line.chars()
                .filter(|c| !c.is_whitespace())
                .collect::<String>()
        };
        let empty_rows = rendered(&mut empty, 44, 7).rows();
        let empty_screen = copy_text(&empty_rows);
        assert!(
            empty_screen.contains(&compact_line(empty_text)),
            "{empty_screen}"
        );
        let header_line = empty_rows
            .iter()
            .find(|line| {
                let compact = compact_line(line);
                line.trim_start().starts_with('│')
                    && compact.contains(&compact_line(task_header))
                    && !compact.contains(&compact_line(empty_text))
            })
            .unwrap_or_else(|| panic!("{locale:?} empty task heading: {empty_rows:?}"));
        let header_compact = compact_line(header_line);
        assert!(
            !header_compact.contains("ID") && !header_line.contains('…'),
            "empty list keeps prior degradation: {header_line:?}"
        );
        let mut narrow = TimelineModel::new();
        narrow.apply(&snapshot(
            1,
            json!([]),
            json!([]),
            json!([task("B", "Task B", "pending", "detail B")]),
            json!({"running": 0, "limit": 8}),
        ));
        let mut editor = TextArea::new();
        open_tab(&mut narrow, &mut editor, 1);
        let narrow_rows = rendered(&mut narrow, 24, 12).rows();
        let narrow_text = copy_text(&narrow_rows);
        assert!(
            narrow_text.contains('B') && narrow_text.contains(task_header),
            "narrow width still shows row/header: {narrow_rows:?}"
        );
    }
    i18n::set_locale(Locale::Zh);
}

#[test]
fn shell_and_todo_and_copy_wording_are_consistent() {
    i18n::set_locale(Locale::Zh);
    // Shell node: product state/field labels localized; raw values/output/errors untouched.
    let mut model = TimelineModel::new();
    model.apply(&ev(
        1,
        "dsh-build/shell",
        json!({
            "version": 1, "executionId": "exec-1", "submissionId": "sub-1",
            "command": "echo RAW", "cwd": "/tmp", "state": "cancelled", "seq": 3,
            "aborted": true, "stdout": "RAW-OUT\n", "stderr": "RAW-ERR\n",
            "errorMessage": "device busy"
        }),
    ));
    let shell = model
        .presentation()
        .nodes()
        .iter()
        .find(|n| format!("{:?}", n.kind).contains("Shell"))
        .unwrap();
    let body = shell.body.clone();
    for expected in [
        "已取消",
        "工作目录: /tmp",
        "已中止",
        "错误: device busy",
        "RAW-OUT",
        "RAW-ERR",
    ] {
        assert!(body.contains(expected), "{expected}: {body}");
    }
    assert!(
        !body.contains("cancelled") && !body.contains("aborted") && !body.contains("error:"),
        "{body}"
    );
    // Shell template matching for the remaining states.
    for (state, expected) in [
        ("queued", "已排队"),
        ("running", "运行中"),
        ("success", "完成"),
        ("error", "失败"),
        ("denied", "已拒绝"),
        ("dropped", "已丢弃"),
    ] {
        let mut m = TimelineModel::new();
        m.apply(&ev(
            1,
            "dsh-build/shell",
            json!({
                "version": 1, "executionId": "e", "submissionId": "s", "command": "x",
                "cwd": "/tmp", "state": state, "seq": 1
            }),
        ));
        let b = m
            .presentation()
            .nodes()
            .iter()
            .find(|n| format!("{:?}", n.kind).contains("Shell"))
            .unwrap()
            .body
            .clone();
        assert!(b.contains(expected), "{state}: {b}");
    }
    // Todo: Esc hint names clear while a matcher exists and close/collapse otherwise.
    let mut todo = TimelineModel::new();
    todo.apply(&ev(
        1,
        kind::TODO_WRITE,
        json!({
            "todos": [
                { "content": "alpha long ".repeat(8), "status": "pending" },
                { "content": "beta", "status": "pending" }
            ]
        }),
    ));
    todo.apply(&control(kind::TODO_OPEN, json!({})));
    let before = copy_text(&rendered(&mut todo, 44, 12).rows());
    assert!(
        before.contains("Esc收起") || before.contains("Esc关闭"),
        "{before}"
    );
    assert!(!before.contains("Esc清除"), "{before}");
    let shared = SharedState::new();
    let mut ta = TextArea::new();
    handle_key(&key(KeyCode::Char('/')), &shared, &mut ta, &mut todo);
    for ch in "alpha".chars() {
        handle_key(
            &KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &shared,
            &mut ta,
            &mut todo,
        );
    }
    handle_key(&key(KeyCode::Enter), &shared, &mut ta, &mut todo);
    let with_matcher = copy_text(&rendered(&mut todo, 100, 24).rows());
    assert!(with_matcher.contains("Esc清除"), "{with_matcher}");
    assert!(
        !with_matcher.contains("Esc关闭"),
        "Esc clears the matcher first: {with_matcher}"
    );
    // Copy buttons / hints / receipt scopes share the reader block/document wording.
    let mut reader = TimelineModel::new();
    reader.apply(&ev(
        1,
        kind::ASSISTANT_MESSAGE,
        json!({"content": "alpha\n\nbeta"}),
    ));
    reader.fullscreen_mut().jump_end();
    reader.fullscreen_mut().open_viewer();
    let lines = reader.fullscreen_mut().viewer_lines(80, 20);
    let text = lines
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        text.contains("复制本段") && text.contains("复制全文"),
        "{text}"
    );
    assert!(
        !text.contains("复制区块") && !text.contains("复制文档"),
        "{text}"
    );
    let scope = reader.copy_viewer_whole_block().unwrap().scope;
    assert_eq!(scope.as_deref(), Some("阅读器文档（含详情/日志）"));
    // Permission fallback keeps Danger in English and localizes by identifier in Chinese.
    i18n::set_locale(Locale::En);
    assert_eq!(
        dsh_build_tui::permission_picker::preset_zh_label(
            "danger-full-access",
            "danger-full-access"
        ),
        "Danger full access"
    );
    assert_eq!(
        dsh_build_tui::permission_picker::preset_zh_label("danger-full-access", "Danger"),
        "Danger"
    );
    assert_eq!(
        dsh_build_tui::permission_picker::preset_zh_label(
            "danger-full-access",
            "danger-full-access"
        ),
        "Danger full access"
    );
    assert!(i18n::tr(i18n::k::PERM_DANGER_CONFIRM).contains("Danger full access"));
    assert!(i18n::tr(i18n::k::PERM_DANGER_LOCATED).contains("Danger full access"));
    i18n::set_locale(Locale::Zh);
    assert_eq!(
        dsh_build_tui::permission_picker::preset_zh_label("danger-full-access", "Danger"),
        "完全访问"
    );
}

fn team_mode_snapshot(
    revision: u32,
    stage: &str,
    access: &str,
    enabled: bool,
) -> PresentationEvent {
    control(
        kind::WORK_SURFACE_SNAPSHOT,
        json!({
            "sessionId":"parent", "generation":1, "revision":revision, "jobs":[], "subagents":[],
            "team":{"available":true, "enabled":enabled, "saving":matches!(stage, "changing"|"saving"), "tasks":[],
                "mode":{"revision":revision, "profile":"test-profile", "stage":stage, "access":access,
                    "defaultEnabled":stage == "saved", "target":true,
                    "reason":(access != "available").then_some("readonly-field")}}
        }),
    )
}

#[test]
fn root_mode_preview_receipts_and_default_retry_are_separate_on_both_widths() {
    i18n::set_locale(Locale::Zh);
    for width in [80, 44] {
        let mut model = TimelineModel::new();
        let mut editor = TextArea::new();
        model.apply(&team_mode_snapshot(1, "idle", "available", false));
        open_team(&mut model);
        let m = key(KeyCode::Char('m'));
        let r = key(KeyCode::Char('r'));
        let enter = key(KeyCode::Enter);
        assert!(press(&mut model, &mut editor, r).is_empty());
        assert!(press(&mut model, &mut editor, m).is_empty());
        let preview = plain_screen(&rendered(&mut model, width, 24).rows());
        for text in [
            "test-profile",
            "当前树关闭→开启",
            "新根默认关闭→开启",
            "恢复旧会话",
            "Enter确认",
        ] {
            assert!(preview.contains(text), "{text} at {width}: {preview}");
        }
        for kind in [
            crossterm::event::KeyEventKind::Repeat,
            crossterm::event::KeyEventKind::Release,
        ] {
            assert!(press(&mut model, &mut editor, KeyEvent { kind, ..enter }).is_empty());
        }
        let sent = press_raw(&mut model, &mut editor, enter);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].scope.as_deref(), Some("enable"));
        assert_eq!(sent[0].revision, Some(1));
        assert!(press(&mut model, &mut editor, m).is_empty());
        assert!(press(&mut model, &mut editor, enter).is_empty());
        model.apply(&team_mode_snapshot(2, "saving", "available", true));
        for k in [r, m, enter] {
            assert!(press(&mut model, &mut editor, k).is_empty());
        }
        model.apply(&team_mode_snapshot(3, "failed", "available", true));
        let partial = plain_screen(&rendered(&mut model, width, 24).rows());
        for text in [
            "当前会话已生效，新会话默认值未保存",
            "r仅重试新根默认值",
            "当前树保持不变",
        ] {
            assert!(partial.contains(text), "{text} at {width}: {partial}");
        }
        let retry = press_raw(&mut model, &mut editor, r);
        assert_eq!(retry.len(), 1);
        assert_eq!(retry[0].scope.as_deref(), Some("retry-default"));
        assert_eq!(retry[0].revision, Some(3));
        assert!(press(&mut model, &mut editor, r).is_empty());
        model.apply(&team_mode_snapshot(4, "conflict", "available", true));
        let review = plain_screen(&rendered(&mut model, width, 24).rows());
        for text in ["设置已变化", "已保留选择", "保持不变", "新根默认关闭→开启"]
        {
            assert!(review.contains(text), "{text} at {width}: {review}");
        }
        assert!(press(&mut model, &mut editor, r).is_empty());
        let confirmed = press_raw(&mut model, &mut editor, enter);
        assert_eq!(confirmed.len(), 1);
        assert_eq!(confirmed[0].scope.as_deref(), Some("confirm-default"));
        assert_eq!(confirmed[0].revision, Some(4));
        model.apply(&team_mode_snapshot(5, "saved", "available", true));
        let done = plain_screen(&rendered(&mut model, width, 24).rows());
        assert!(done.contains("新根默认值已保存"), "{done}");
        assert!(press(&mut model, &mut editor, r).is_empty());
        assert!(press(&mut model, &mut editor, m).is_empty());
        let off = plain_screen(&rendered(&mut model, width, 24).rows());
        assert!(
            off.contains("当前树开启→关闭") && off.contains("保留已有成员和任务"),
            "{off}"
        );
        assert!(press(&mut model, &mut editor, key(KeyCode::Esc)).is_empty());
    }
}

#[test]
fn read_only_unknown_and_unflushed_results_never_offer_retry_or_repeat_on_enter() {
    i18n::set_locale(Locale::Zh);
    for (stage, access, enabled, notice) in [
        ("current-only", "denied", true, "readonly-field"),
        ("current-only", "missing", true, "readonly-field"),
        ("unconfirmed", "available", true, "持久化未确认"),
        ("root-failed", "available", false, "当前树修改失败"),
        ("unknown", "available", true, "写入未确认"),
        ("overridden", "available", true, "其他设置覆盖"),
        ("stale", "available", false, "无法核实当前树"),
    ] {
        let mut model = TimelineModel::new();
        let mut editor = TextArea::new();
        model.apply(&team_mode_snapshot(1, "idle", access, false));
        open_team(&mut model);
        assert!(press(&mut model, &mut editor, key(KeyCode::Char('m'))).is_empty());
        let preview = plain_screen(&rendered(&mut model, 44, 24).rows());
        assert_eq!(
            preview.contains("仅修改当前树"),
            access != "available",
            "{preview}"
        );
        assert_eq!(
            press(&mut model, &mut editor, key(KeyCode::Enter)),
            ["team-mode"]
        );
        model.apply(&team_mode_snapshot(2, stage, access, enabled));
        let receipt = plain_screen(&rendered(&mut model, 44, 24).rows());
        assert!(
            receipt.contains(notice) && !receipt.contains("重试默认"),
            "{stage}: {receipt}"
        );
        for code in [
            KeyCode::Enter,
            KeyCode::Char('r'),
            KeyCode::Esc,
            KeyCode::Char('r'),
        ] {
            assert!(press(&mut model, &mut editor, key(code)).is_empty());
        }
    }
}

#[test]
fn member_rows_separate_source_outcome_and_authority_from_residency() {
    i18n::set_locale(Locale::Zh);
    for width in [44, 80] {
        let mut model = TimelineModel::new();
        let mut editor = TextArea::new();
        let mut board = snapshot(
            1,
            json!([
                {"id":"a","kind":"child","label":"Alpha","mode":"continuable","provider":"fork","canSend":true,
                    "residency":"resident","turn":"idle","activity":"running"},
                {"id":"b","kind":"child","label":"Beta","mode":"continuable","provider":"spawn","canSend":true,
                    "residency":"exited","result":{"stopReason":"completed","hasOutput":true,"text":"实际输出"}},
                {"id":"c","kind":"child","label":"Log","mode":"one-shot","residency":"exited",
                    "result":{"stopReason":"aborted","hasOutput":false}}
            ]),
            json!([]),
            json!([]),
            json!({"running":0, "limit":4}),
        );
        board.payload["counts"] = json!({"members":3,"oneShot":1,"external":0});
        model.apply(&board);
        open_team(&mut model);
        let list = plain_screen(&rendered(&mut model, width, 24).rows());
        for text in [
            "根1·成员3·任务0·含一次性1",
            "Alpha",
            "fork·可续聊",
            "spawn·可续聊",
            "一次性·只读",
            "父待发",
        ] {
            assert!(list.contains(text), "{text} at {width}: {list}");
        }
        assert!(
            press(
                &mut model,
                &mut editor,
                KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL)
            )
            .is_empty()
        );
        for text in ["结果·completed·实际输出", "结果·aborted·无输出"] {
            press(&mut model, &mut editor, key(KeyCode::Down));
            let row = plain_screen(&rendered(&mut model, width, 24).rows());
            assert!(row.contains(text), "{text} at {width}: {row}");
        }
        i18n::set_locale(Locale::En);
        let counts = plain_screen(&rendered(&mut model, width, 24).rows());
        assert!(counts.contains("Members3·Tasks0·One-shot1"), "{counts}");
        i18n::set_locale(Locale::Zh);
    }
}
