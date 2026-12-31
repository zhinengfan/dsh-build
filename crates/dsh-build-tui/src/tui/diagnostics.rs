use super::*;
use crate::tui::modal_sheet::ModalLayer;
use crate::tui::ui_runtime::UiIntent;
use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub(crate) struct Server {
    name: String,
    revision: u32,
    label: String,
    reason: String,
    next: String,
    summary: String,
    detail: String,
    probe: bool,
    restart: bool,
    busy: bool,
    tone: String,
}

#[derive(Debug, Default)]
pub(crate) struct McpPage {
    rows: Vec<Server>,
    issue: String,
    selected: String,
    filter: String,
    confirm: Option<(String, u32)>,
    first: usize,
    long_record: bool,
}

impl McpPage {
    pub(crate) fn new(selected: &str) -> Self {
        Self {
            selected: selected.to_owned(),
            ..Self::default()
        }
    }
    pub(crate) fn update(&mut self, payload: &serde_json::Value) {
        self.rows = serde_json::from_value(payload["rows"].clone()).unwrap_or_default();
        self.issue = payload["issue"].as_str().unwrap_or_default().to_owned();
        self.settle();
        if !self.row().is_some_and(|r| {
            r.restart
                && !r.busy
                && self
                    .confirm
                    .as_ref()
                    .is_some_and(|(n, rev)| n == &r.name && *rev == r.revision)
        }) {
            self.confirm = None;
        }
    }
    fn matches(&self, r: &Server) -> bool {
        r.name
            .to_ascii_lowercase()
            .contains(&self.filter.to_ascii_lowercase())
    }
    fn row(&self) -> Option<&Server> {
        self.rows
            .iter()
            .find(|r| r.name == self.selected && self.matches(r))
    }
    fn settle(&mut self) {
        if self.row().is_none() {
            self.selected = self
                .rows
                .iter()
                .find(|r| self.matches(r))
                .map(|r| r.name.clone())
                .unwrap_or_default();
            self.confirm = None;
        }
    }
    fn move_by(&mut self, delta: isize) {
        let names: Vec<_> = self
            .rows
            .iter()
            .filter(|r| self.matches(r))
            .map(|r| &r.name)
            .collect();
        if let Some(i) = names.iter().position(|n| **n == self.selected) {
            self.selected = names[i.saturating_add_signed(delta).min(names.len() - 1)].clone();
            self.confirm = None;
        }
    }
    fn description(&self) -> String {
        let Some(r) = self.row() else {
            return if !self.issue.is_empty() {
                self.issue.clone()
            } else if self.rows.is_empty() {
                format!("{}\n{}", tr(k::MCP_EMPTY), tr(k::MCP_SCOPE))
            } else {
                tr(k::MCP_UNMATCHED).to_owned()
            };
        };
        if self.confirm.is_some() {
            return tw!(k::MCP_WARNING, "name" => &r.name);
        }
        [
            r.reason.as_str(),
            if r.busy {
                tr(k::MCP_BUSY)
            } else if r.summary.is_empty() {
                tr(k::MCP_UNTESTED)
            } else {
                &r.summary
            },
            &r.next,
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
    }
    fn full_text(&self) -> String {
        if let Some(r) = self.row() {
            [
                r.label.as_str(),
                &r.reason,
                &r.next,
                &r.detail,
                tr(k::MCP_SCOPE),
            ]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n")
        } else {
            format!("{}\n\n{}", self.description(), tr(k::MCP_SCOPE))
        }
    }
}

#[derive(Debug, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Section {
    Attention,
    Orca,
    Host,
}

#[derive(Debug, Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Tone {
    Ok,
    Warn,
    Error,
    Muted,
}

#[derive(Debug, Deserialize)]
pub(crate) struct DoctorItem {
    section: Section,
    #[serde(flatten)]
    entry: DoctorEntry,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DoctorEntry {
    tone: Tone,
    pub(crate) label: String,
    pub(crate) summary: String,
    badge: Option<String>,
    detail: String,
    copy_command: Option<String>,
    mcp_server: Option<String>,
}

impl DoctorEntry {
    pub(crate) fn new(label: &str, summary: String, tone: Tone) -> Self {
        Self {
            label: label.into(),
            detail: format!("{label} · {summary}"),
            summary,
            tone,
            badge: None,
            copy_command: None,
            mcp_server: None,
        }
    }
}

#[derive(Debug)]
enum DoctorRow {
    Section(String),
    Entry(DoctorEntry),
}

#[derive(Debug)]
pub(crate) struct DoctorPage {
    rows: Vec<DoctorRow>,
    cursor: crate::list_input::ListCursor,
    first: usize,
    attention: usize,
}

impl DoctorPage {
    pub(crate) fn new(model: &TimelineModel, items: Option<Vec<DoctorItem>>) -> Self {
        let items = items.unwrap_or_else(|| {
            let mut items = Vec::new();
            for (section, tone, checks) in [
                (Section::Attention, Tone::Warn, &model.doctor_attention),
                (Section::Host, Tone::Muted, &model.doctor_host),
            ] {
                for (label, value) in checks {
                    let mut entry = DoctorEntry::new(label, value.clone(), tone);
                    entry.mcp_server = if label == "MCP" {
                        Some(String::new())
                    } else {
                        label.strip_prefix("MCP · ").map(str::to_owned)
                    };
                    items.push(DoctorItem { section, entry });
                }
            }
            items
        });
        let mut rows = Vec::new();
        let mut previous = None;
        let mut attention = std::collections::HashSet::new();
        for DoctorItem { section, entry } in items {
            if previous != Some(section) {
                rows.push(DoctorRow::Section(
                    match section {
                        Section::Attention => tr(k::DOCTOR_ATTENTION),
                        Section::Orca => "Orca",
                        Section::Host => tr(k::DOCTOR_SECTION_CONFIG),
                    }
                    .into(),
                ));
                previous = Some(section);
            }
            if section == Section::Attention || matches!(entry.tone, Tone::Warn | Tone::Error) {
                attention.insert(entry.label.clone());
            }
            rows.push(DoctorRow::Entry(entry));
        }
        rows.push(DoctorRow::Section(tr(k::DOCTOR_SECTION_TERMINAL).into()));
        for entry in model.terminal_entries() {
            if matches!(entry.tone, Tone::Warn | Tone::Error) {
                attention.insert(entry.label.clone());
            }
            rows.push(DoctorRow::Entry(entry));
        }
        let mut page = Self {
            rows,
            cursor: Default::default(),
            first: 0,
            attention: attention.len(),
        };
        page.move_by(1);
        page
    }

    fn move_by(&mut self, delta: isize) {
        self.cursor.step_filtered(delta, self.rows.len(), |i| {
            matches!(self.rows[i], DoctorRow::Entry(_))
        });
    }

    fn selected(&self) -> Option<&DoctorEntry> {
        match self.rows.get(self.cursor.cursor()) {
            Some(DoctorRow::Entry(entry)) => Some(entry),
            _ => None,
        }
    }
}

fn action(scope: &str, name: Option<String>, revision: Option<u32>) -> TuiAction {
    TuiAction {
        r#type: "mcp".into(),
        scope: Some(scope.into()),
        text: name,
        revision,
        ..TuiAction::cancel()
    }
}

impl TimelineModel {
    pub(crate) fn diagnostic_key(&mut self, key: &KeyEvent) -> Vec<TuiAction> {
        if key.kind == KeyEventKind::Release {
            return vec![];
        }
        let step = match key.code {
            KeyCode::Up => Some(-1),
            KeyCode::Down => Some(1),
            KeyCode::PageUp => Some(-isize::from(self.sheet.layout.body.height as i16).max(1)),
            KeyCode::PageDown => Some(isize::from(self.sheet.layout.body.height as i16).max(1)),
            KeyCode::Home => Some(isize::MIN),
            KeyCode::End => Some(isize::MAX),
            _ => None,
        };
        if let Some(page) = &mut self.mcp {
            if let Some(delta) = step {
                page.move_by(delta);
            } else if key.code == KeyCode::Esc {
                if page.confirm.take().is_some() {
                    return vec![];
                }
                if page.filter.is_empty() {
                    self.mcp = None;
                    return vec![action("close", None, None)];
                }
                page.filter.clear();
                page.settle();
            } else if key.code == KeyCode::Enter && key.kind == KeyEventKind::Press {
                let confirming = page.confirm.take();
                if let Some(r) = page.row().filter(|r| !r.busy) {
                    let op = match confirming {
                        Some((n, rev)) if n == r.name && rev == r.revision && r.restart => {
                            "restart"
                        }
                        None if r.probe => "probe",
                        _ => return vec![],
                    };
                    return vec![action(op, Some(r.name.clone()), Some(r.revision))];
                }
            } else if key.code == KeyCode::Char('r') && key.modifiers == KeyModifiers::CONTROL {
                page.confirm = page
                    .row()
                    .filter(|r| r.restart && !r.busy)
                    .map(|r| (r.name.clone(), r.revision));
            } else if page.confirm.is_none() {
                match key.code {
                    KeyCode::Char('o')
                        if key.modifiers == KeyModifiers::CONTROL && page.long_record =>
                    {
                        let title = if page.selected.is_empty() {
                            tr(k::MCP_TITLE)
                        } else {
                            &page.selected
                        };
                        self.presentation.open_text_viewer(title, page.full_text());
                    }
                    KeyCode::Char(c)
                        if !key
                            .modifiers
                            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                    {
                        page.filter.push(c);
                        page.settle();
                    }
                    KeyCode::Backspace => {
                        page.filter.pop();
                        page.settle();
                    }
                    _ => {}
                }
            }
        } else if let Some(doc) = &mut self.doctor {
            if let Some(delta) = step {
                doc.move_by(delta);
            } else if key.code == KeyCode::Char('o') && key.modifiers == KeyModifiers::CONTROL {
                if let Some(entry) = doc.selected() {
                    let text = match &entry.copy_command {
                        Some(command) => format!("{}\n\n{command}", entry.detail),
                        None => entry.detail.clone(),
                    };
                    self.presentation.open_text_viewer(&entry.label, text);
                }
            } else if key.code == KeyCode::Char('c')
                && key.kind == KeyEventKind::Press
                && key.modifiers.is_empty()
            {
                if let Some(command) = doc
                    .selected()
                    .and_then(|entry| entry.copy_command.as_deref())
                {
                    return vec![TuiAction::copy_scoped(command, command)];
                }
            } else if key.code == KeyCode::Esc {
                self.doctor = None;
            } else if key.code == KeyCode::Enter && key.kind == KeyEventKind::Press {
                if let Some(name) = doc.selected().and_then(|entry| entry.mcp_server.as_ref()) {
                    return vec![action("open", Some(name.clone()), None)];
                }
            }
        }
        vec![]
    }
    pub(crate) fn diagnostic_mouse(&mut self, mouse: &MouseEvent) -> Vec<TuiAction> {
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        match self.sheet_pointer(mouse, ModalLayer::Diagnostics) {
            Some(UiIntent::DiagnosticKey(k, target))
                if target
                    == self
                        .mcp
                        .as_ref()
                        .and_then(McpPage::row)
                        .map(|r| (r.name.clone(), r.revision)) =>
            {
                self.diagnostic_key(&k)
            }
            Some(UiIntent::Dismiss) => self.diagnostic_key(&key(KeyCode::Esc)),
            Some(UiIntent::McpRow(name, rev)) => {
                let Some(p) = &mut self.mcp else {
                    return vec![];
                };
                if p.confirm.take().is_some() || p.selected != name {
                    p.selected = name;
                    p.settle();
                } else if p
                    .row()
                    .is_some_and(|r| r.revision == rev && r.probe && !r.busy)
                {
                    return vec![action("probe", Some(name), Some(rev))];
                }
                vec![]
            }
            Some(UiIntent::DoctorRow(i)) => {
                if let Some(doc) = &mut self.doctor {
                    if matches!(doc.rows.get(i), Some(DoctorRow::Entry(_))) {
                        if doc.cursor.cursor() == i {
                            return self.diagnostic_key(&key(KeyCode::Enter));
                        }
                        doc.cursor.place(i, doc.rows.len());
                    }
                }
                vec![]
            }
            _ => vec![],
        }
    }
}

mod view;
pub(crate) use view::render;

#[cfg(test)]
mod doctor_tests {
    use super::*;
    use ratatui::backend::TestBackend;
    use serde_json::json;

    fn report() -> TimelineModel {
        let mut model = TimelineModel::new();
        model.apply(&PresentationEvent::new(1, "doctor", json!({
            "host": [{"label":"Legacy","value":"old"}],
            "items": [
                {"section":"attention","tone":"warn","label":"Packages","summary":"缺失".repeat(50),
                "badge":"v1.2","detail":"Install the matching version","copyCommand":"orca agent hooks on"},
                {"section":"host","tone":"ok","label":"Server","summary":"connected","detail":"Server detail","mcpServer":"demo"}
            ]
        })));
        model
    }

    fn draw(model: &mut TimelineModel, width: u16) -> Vec<String> {
        let mut terminal = crate::terminal::Terminal::new(TestBackend::new(width, 28)).unwrap();
        terminal
            .draw(|frame| render(frame, model, frame.area()))
            .unwrap();
        let buffer = terminal.backend().buffer();
        (0..28)
            .map(|y| {
                let mut line = String::new();
                let mut x = 0;
                while x < width {
                    let symbol = buffer[(x, y)].symbol();
                    line.push_str(symbol);
                    x += symbol.width().max(1) as u16;
                }
                line
            })
            .collect()
    }

    fn press(model: &mut TimelineModel, code: KeyCode) -> Vec<TuiAction> {
        model.diagnostic_key(&KeyEvent::new(code, KeyModifiers::NONE))
    }

    #[test]
    fn mcp_escape_dismisses_confirmation_then_clears_search_then_closes() {
        let mut model = TimelineModel::new();
        model.mcp = Some(McpPage::new(""));
        press(&mut model, KeyCode::Char('a'));
        model.mcp.as_mut().unwrap().confirm = Some(("a".into(), 4));
        assert!(press(&mut model, KeyCode::Esc).is_empty());
        assert_eq!(model.mcp.as_ref().unwrap().filter, "a");
        assert!(press(&mut model, KeyCode::Esc).is_empty());
        assert!(model.mcp.as_ref().unwrap().filter.is_empty());
        assert_eq!(press(&mut model, KeyCode::Esc).len(), 1);
        assert!(model.mcp.is_none());
    }

    #[test]
    fn inactive_runtime_warns_even_without_attention_section() {
        let mut model = TimelineModel::new();
        model.apply(&PresentationEvent::new(1,"doctor",json!({"items":[
            {"section":"orca","tone":"ok","label":"Packages","summary":"Matched","detail":"Matched"},
            {"section":"orca","tone":"ok","label":"Config","summary":"OK","detail":"OK"},
            {"section":"orca","tone":"warn","label":"Runtime","summary":"Inactive","detail":"Inactive"}
        ]})));
        let screen = draw(&mut model, 96).join("");
        assert!(
            screen.contains("Inactive")
                && screen.contains("▲ 1")
                && !screen.contains(tr(k::DOCTOR_READY))
        );
    }

    #[test]
    fn doctor_single_line_and_fixed_details_follow_selection() {
        let mut model = report();
        for width in [96, 46] {
            let rows = draw(&mut model, width);
            let first = rows.iter().position(|s| s.contains("Packages")).unwrap();
            assert!(
                rows[first].contains("…") && rows[first].contains("v1.2"),
                "{rows:?}"
            );
            assert!(rows[first + 2].contains("Server"));
            assert_eq!(rows.iter().filter(|s| s.contains("缺失")).count(), 1);
            assert!(rows.iter().any(|s| s.contains("▲ 1")));
            assert!(!rows.join("").contains("Legacy"));
            assert!(rows.join("").contains("orca agent hooks on"));
            let detail = rows
                .iter()
                .position(|s| s.contains("Install the matching version"))
                .unwrap();
            press(&mut model, KeyCode::Down);
            assert!(rows[detail + 1].contains("orca agent hooks on"));
            let next = draw(&mut model, width);
            assert!(next[detail].contains("Server detail"));
            assert!(!next.join("").contains("orca agent hooks on"));
            assert!(next.join("").contains("Enter MCP"));
            press(&mut model, KeyCode::Up);
        }
    }

    #[test]
    fn doctor_copy_and_navigation_skip_headers() {
        let mut model = report();
        draw(&mut model, 90);
        let copy = press(&mut model, KeyCode::Char('c'));
        assert_eq!(copy[0].r#type, "copy");
        assert_eq!(copy[0].text.as_deref(), Some("orca agent hooks on"));
        assert_eq!(copy[0].scope, copy[0].text);
        press(&mut model, KeyCode::Down);
        assert!(press(&mut model, KeyCode::Char('c')).is_empty());
        assert_eq!(
            press(&mut model, KeyCode::Enter)[0].text.as_deref(),
            Some("demo")
        );
        for key in [
            KeyCode::PageDown,
            KeyCode::End,
            KeyCode::PageUp,
            KeyCode::Home,
        ] {
            press(&mut model, key);
            assert!(model.doctor.as_ref().unwrap().selected().is_some());
        }
        assert_eq!(press(&mut model, KeyCode::Char('c')).len(), 1);
        press(&mut model, KeyCode::Esc);
        assert!(model.doctor.is_none());
    }

    #[test]
    fn doctor_long_commands_are_copied_intact_at_narrow_widths() {
        let mut model = TimelineModel::new();
        let command = "dsh plugin --profile demo add @deepseek-ai/dsh-hooks-claude-code@1.2.3 @deepseek-ai/dsh-hook-protocol@1.2.3 --save-exact";
        model.apply(&PresentationEvent::new(
            1,
            "doctor",
            json!({"items":[
                {"section":"attention","tone":"warn","label":"Hooks","summary":"Missing",
                "detail":"Install hooks","copyCommand":command}
            ]}),
        ));
        assert!(draw(&mut model, 30).join("").contains("Ctrl+O"));
        assert_eq!(
            press(&mut model, KeyCode::Char('c'))[0].text.as_deref(),
            Some(command)
        );
        model.diagnostic_key(&KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL));
        assert!(model.presentation.viewer().is_some());
    }

    #[test]
    fn doctor_click_selects_before_opening_mcp() {
        use crossterm::event::{MouseButton, MouseEventKind};
        let mut model = report();
        draw(&mut model, 90);
        let body = model.sheet.layout.body;
        let click = |row| MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: body.x + 2,
            row: body.y + row,
            modifiers: KeyModifiers::NONE,
        };
        assert!(model.diagnostic_mouse(&click(2)).is_empty());
        assert_eq!(press(&mut model, KeyCode::Char('c')).len(), 1);
        assert!(model.diagnostic_mouse(&click(3)).is_empty());
        assert_eq!(
            model.diagnostic_mouse(&click(3))[0].text.as_deref(),
            Some("demo")
        );
    }

    #[test]
    fn doctor_legacy_mcp_overview_remains_accessible() {
        let mut model = TimelineModel::new();
        model.apply(&PresentationEvent::new(
            1,
            "doctor",
            json!({"host":[{"label":"MCP","value":"none"}]}),
        ));
        assert!(draw(&mut model, 90).join("").contains(tr(k::DOCTOR_READY)));
        assert_eq!(
            press(&mut model, KeyCode::Enter)[0].text.as_deref(),
            Some("")
        );
    }
}
