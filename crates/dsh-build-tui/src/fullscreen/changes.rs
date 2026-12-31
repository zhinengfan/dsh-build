use super::*;
use crate::diff_picker::unavailable_text;

#[derive(Debug, Clone)]
pub(super) enum ChangeRow {
    Summary(String),
    Deliveries(usize),
    More(u64),
    File {
        branch: Option<FileBranch>,
        source: FileSource,
        pending: Option<String>,
    },
}

#[derive(Debug, Clone)]
pub(super) struct FileBranch {
    parent: u64,
    nested: bool,
    last: bool,
}

impl FileBranch {
    fn prefixes(&self) -> (&'static str, &'static str) {
        match (self.nested, self.last) {
            (false, false) => ("├─ ", "│   "),
            (false, true) => ("└─ ", "    "),
            (true, false) => ("  ├─ ", "  │   "),
            (true, true) => ("  └─ ", "      "),
        }
    }
}

impl ChangeRow {
    pub(super) fn parent(&self) -> Option<u64> {
        match self {
            Self::More(parent) => Some(*parent),
            Self::File { branch, .. } => branch.as_ref().map(|b| b.parent),
            Self::Summary(_) | Self::Deliveries(_) => None,
        }
    }

    fn delivery_title(&self, cwd: Option<&str>) -> Option<String> {
        let name = match self {
            Self::Deliveries(count) => tw!(k::CHANGE_COUNT, "n" => count),
            Self::File {
                branch,
                source:
                    FileSource::Delivered {
                        path, description, ..
                    },
                ..
            } => {
                if branch.is_some() {
                    let relative = crate::render::tool::display_path_for(path, cwd);
                    return Some(delivery_label(&relative, description.as_deref()));
                }
                let basename = path
                    .rsplit(['/', '\\'])
                    .next()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(path);
                delivery_label(basename, description.as_deref())
            }
            _ => return None,
        };
        Some(tw!(k::FS_FILE_DELIVERED, "name" => name))
    }
}

#[derive(Debug, Clone)]
pub(super) struct Target {
    token: String,
    seq: u32,
    turn: u32,
    index: usize,
}

#[derive(Debug, Clone)]
pub(super) enum FileSource {
    Delivered {
        path: String,
        turn: Option<u64>,
        description: Option<String>,
    },
    Change {
        path: Option<String>,
        target: Option<Target>,
        unavailable: Option<String>,
    },
}

impl FileSource {
    pub(super) fn delivery_path(&self) -> Option<&str> {
        match self {
            Self::Delivered { path, .. } => Some(path),
            Self::Change { .. } => None,
        }
    }

    fn action(&self, request: String, scope: &str) -> Option<crate::dto::TuiAction> {
        let values = match self {
            Self::Delivered { path, turn, .. } => HashMap::from([
                ("path".into(), path.clone().into()),
                ("turn".into(), (*turn).into()),
            ]),
            Self::Change {
                target: Some(target),
                ..
            } => HashMap::from([
                ("token".into(), target.token.clone().into()),
                ("seq".into(), target.seq.into()),
                ("turn".into(), target.turn.into()),
                ("index".into(), target.index.into()),
            ]),
            Self::Change { target: None, .. } => return None,
        };
        let mut action = crate::dto::TuiAction::submit_with_scope("", scope);
        action.r#type = "change-preview".into();
        action.text = None;
        action.request_id = Some(request);
        action.values = Some(values);
        Some(action)
    }
}

#[derive(serde::Deserialize)]
struct Changes {
    snapshot: bool,
    token: String,
    turn: u32,
    seq: u32,
    total: usize,
    added: u64,
    deleted: u64,
    files: Vec<File>,
}

#[derive(serde::Deserialize)]
struct File {
    path: Option<String>,
    display: String,
    presented: bool,
    previewable: bool,
    unavailable: Option<String>,
    binary: bool,
    oversized: bool,
    added: u64,
    deleted: u64,
}

fn delivery_label(name: &str, description: Option<&str>) -> String {
    match description {
        Some(text) => format!("{name} · {text}"),
        None => name.to_owned(),
    }
}

impl FullscreenNode {
    pub(super) fn refresh_delivery_title(&mut self) -> bool {
        if let Some(role) = &self.change
            && role.parent().is_none()
            && let Some(title) = role.delivery_title(None)
            && *self.title != title
        {
            self.title = title.into();
            self.version += 1;
            return true;
        }
        false
    }
}

impl PresentationModel {
    fn push_change_row(
        &mut self,
        event: &PresentationEvent,
        scope: Option<u64>,
        role: ChangeRow,
        title: &str,
        body: &str,
    ) -> u64 {
        let delivery_title = role.delivery_title(self.session_cwd.as_deref());
        let id = self.push_node_record(
            event.seq,
            FullscreenNodeKind::Generic,
            delivery_title.as_deref().unwrap_or(title),
            body,
            !matches!(role, ChangeRow::Deliveries(_)),
            true,
            true,
            false,
            false,
            None,
            event.time,
            false,
            None,
            delivery_title.is_some().then(|| "deliverables".into()),
            scope,
        );
        self.nodes.last_mut().unwrap().change = Some(role);
        if scope.is_none() && !self.history_fold_active {
            self.append_entry_tail();
        }
        id
    }

    // Restored turns may arrive before the first locale snapshot.
    pub(crate) fn refresh_delivery_titles(&mut self) {
        for idx in 0..self.nodes.len() {
            let node = &mut self.nodes[idx];
            if node.refresh_delivery_title() {
                let id = node.id;
                self.invalidate(id);
            }
        }
    }

    pub(super) fn push_deliveries(&mut self, event: &PresentationEvent, turn: Option<u64>) {
        let files: Vec<_> = crate::dto::payload_deliverables(&event.payload).collect();
        let count = files.len();
        let header = (count > 1)
            .then(|| self.push_change_row(event, None, ChangeRow::Deliveries(count), "", ""));
        for (i, (path, description)) in files.into_iter().enumerate() {
            let description = description
                .map(crate::render::tool::single_line)
                .filter(|s| !s.is_empty());
            let role = ChangeRow::File {
                branch: header.map(|parent| FileBranch {
                    parent,
                    nested: false,
                    last: i + 1 == count,
                }),
                source: FileSource::Delivered {
                    path: path.to_owned(),
                    turn,
                    description,
                },
                pending: None,
            };
            let id = self.push_change_row(event, None, role, "", path);
            if self.follow {
                self.selected_id = Some(id);
            }
        }
    }

    // Minimal commits one immutable block per turn. Use original paths even
    // when a Fullscreen child has a live preview or its parent was collapsed.
    pub(crate) fn minimal_delivery(&self, seq: u32) -> Option<(String, Option<String>)> {
        let mut title = None;
        let mut children = Vec::new();
        for &idx in self.seq_nodes.get(&seq)? {
            let node = &self.nodes[idx];
            match &node.change {
                Some(ChangeRow::Deliveries(_)) => title = Some(node.title.to_string()),
                Some(ChangeRow::File {
                    source:
                        FileSource::Delivered {
                            path, description, ..
                        },
                    branch,
                    ..
                }) => {
                    let label = delivery_label(path, description.as_deref());
                    let Some(branch) = branch else {
                        return Some((tw!(k::FS_FILE_DELIVERED, "name" => label), None));
                    };
                    children.push(format!("{}{label}", branch.prefixes().0));
                }
                _ => {}
            }
        }
        Some((title?, Some(children.join("\n"))))
    }

    pub(crate) fn change_summary(&self, seq: u32) -> Option<&str> {
        self.nodes
            .iter()
            .rev()
            .take_while(|node| node.seq == seq)
            .find(|node| matches!(node.change, Some(ChangeRow::Summary(_))))
            .map(|node| node.title.as_ref())
    }

    pub(super) fn insert_late_changes(&mut self, event: &PresentationEvent) -> Option<String> {
        let seq = u32::try_from(event.payload.get("targetSeq")?.as_u64()?).ok()?;
        let turn = event.payload.get("turn")?.as_u64()?;
        if event.payload["changes"]["turn"] != turn || event.payload["changes"]["seq"] != event.seq
        {
            return None;
        }
        let anchor = *self.seq_nodes.get(&seq)?.first()?;
        let end = &self.nodes[anchor];
        if !end.turn_closed
            || seq >= event.seq
            || self
                .nodes
                .get(anchor + 1)
                .is_some_and(|n| matches!(n.change, Some(ChangeRow::Summary(_))))
        {
            return None;
        }
        let scope = end.turn_scope;
        let start = self.nodes.len();
        self.push_changes(event, Some(scope));
        let mut title = self.nodes.get(start)?.title.to_string();
        if scope != self.turn_scope_counter {
            title = format!("{} · {title}", tw!(k::FS_TURN_N, "n" => turn));
        }
        self.nodes[anchor + 1..].rotate_left(start - anchor - 1);
        self.rebuild_node_indexes();
        if !self.history_fold_active {
            self.rebuild_projection();
        }
        Some(title)
    }

    pub(super) fn push_changes(&mut self, event: &PresentationEvent, scope: Option<u64>) {
        let Some(raw) = event.payload.get("changes") else {
            return;
        };
        if raw["turn"] != event.payload["turn"]
            || raw["seq"]
                .as_u64()
                .is_none_or(|seq| seq > u64::from(event.seq))
        {
            return;
        }
        if let Some(reason) = raw["unavailable"].as_str() {
            let title = format!(
                "{} · {}",
                tr(k::CHANGE_HISTORY),
                unavailable_text(Some(reason))
            );
            self.push_change_row(
                event,
                scope,
                ChangeRow::Summary(title.clone()),
                &title,
                tr(k::CHANGE_CURRENT),
            );
            return;
        }
        let Ok(changes) = serde_json::from_value::<Changes>(raw.clone()) else {
            return;
        };
        let files = changes.files;
        if changes.total == 0 {
            return;
        }
        let n = changes.total;
        let listed = files.len();
        let label = tr(if changes.snapshot {
            k::CHANGE_WORKSPACE
        } else {
            k::CHANGE_TOOLS
        });
        let count = if n == 1 {
            tr(k::CHANGE_ONE).to_owned()
        } else {
            tw!(k::CHANGE_COUNT, "n" => n)
        };
        let mut compact = format!(
            "{} · {count}",
            tr(if changes.snapshot {
                k::CHANGE_SHORT_WORKSPACE
            } else {
                k::CHANGE_SHORT_TOOLS
            })
        );
        let counts = format!("  +{} -{}", changes.added, changes.deleted);
        let mut title = format!("{label} · {count}");
        if n <= 2 && listed > 0 {
            let names = files
                .iter()
                .map(|f| f.display.rsplit('/').next().unwrap_or_default())
                .collect::<Vec<_>>();
            title.push_str(&format!(" · {}", names.join(", ")));
        }
        title.push_str(&counts);
        compact.push_str(&counts);
        if listed < n {
            let omitted = tw!(k::CHANGE_PARTIAL, "n" => n-listed);
            title.push_str(&omitted);
            compact.push_str(&omitted);
        }
        if files.iter().any(|f| f.binary || f.oversized) {
            title.push_str(&format!(" · {}", tr(k::CHANGE_MISSING)));
            compact.push_str(tr(k::CHANGE_SHORT_MISSING));
        }
        let note = tr(if changes.snapshot {
            k::CHANGE_INTERVAL
        } else {
            k::CHANGE_CAPTURE
        });
        let header = self.push_change_row(event, scope, ChangeRow::Summary(compact), &title, note);
        let mut parent = header;
        for (i, file) in files.into_iter().enumerate() {
            if i == 6 {
                parent = self.push_change_row(
                    event,
                    scope,
                    ChangeRow::More(header),
                    &tw!(k::CHANGE_MORE, "n" => listed-i),
                    "",
                );
            }
            let detail = if file.binary {
                tr(k::CHANGE_BINARY).to_owned()
            } else if file.oversized {
                tr(k::CHANGE_OVERSIZED).to_owned()
            } else {
                format!("+{} -{}", file.added, file.deleted)
            };
            let mut label = format!("{}  {detail}", file.display);
            if file.presented {
                label.push_str(&format!(" · {}", tr(k::CHANGE_PRESENT)));
            }
            let unavailable = if file.binary {
                Some("binary".to_owned())
            } else if file.oversized {
                Some("oversized".to_owned())
            } else {
                file.unavailable
            };
            let target = (file.previewable && unavailable.is_none()).then(|| Target {
                token: changes.token.clone(),
                seq: changes.seq,
                turn: changes.turn,
                index: i,
            });
            self.push_change_row(
                event,
                scope,
                ChangeRow::File {
                    branch: Some(FileBranch {
                        parent,
                        nested: parent != header,
                        last: i + 1 == listed,
                    }),
                    source: FileSource::Change {
                        path: file.path,
                        target,
                        unavailable,
                    },
                    pending: None,
                },
                &label,
                "",
            );
        }
        if scope.is_none() && self.follow {
            self.selected_id = Some(header);
        }
    }

    pub fn selected_actionable_file(&self) -> Option<&str> {
        let node = self.source_node(self.selected_id?)?;
        match &node.change {
            Some(ChangeRow::File { source, .. }) => match source {
                FileSource::Delivered { path, .. } => Some(path),
                FileSource::Change { path, .. } => path.as_deref(),
            },
            _ => None,
        }
    }

    pub(crate) fn selected_change(&self) -> bool {
        self.selected_id
            .and_then(|id| self.source_node(id))
            .is_some_and(|n| n.change.is_some())
    }

    pub(super) fn fold_change(
        &mut self,
        selected: u64,
        collapsed: bool,
    ) -> Option<std::ops::Range<usize>> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let start = self.node_index[&selected];
        let seq = self.nodes[start].seq;
        // Changes and deliveries can share the turn/end seq. Stop at the next root.
        let subtree =
            (!matches!(self.nodes[start].change, Some(ChangeRow::File { .. }))).then(|| {
                let children = self.nodes[start + 1..]
                    .iter()
                    .take_while(|node| {
                        node.seq == seq
                            && node.change.as_ref().and_then(ChangeRow::parent).is_some()
                    })
                    .count();
                start..start + 1 + children
            });
        if subtree.is_some() && !collapsed {
            return subtree;
        }
        for node in &mut self.nodes[subtree.clone().unwrap_or(start..start + 1)] {
            let Some(ChangeRow::File {
                source, pending, ..
            }) = &mut node.change
            else {
                continue;
            };
            if collapsed {
                node.collapsed = true;
                node.body = source.delivery_path().unwrap_or_default().to_owned();
                node.version += 1;
                if let Some(request) = pending.take() {
                    self.change_actions.extend(source.action(request, "cancel"));
                }
            } else {
                let request = NEXT.fetch_add(1, Ordering::Relaxed).to_string();
                if let Some(action) = source.action(request.clone(), "open") {
                    self.change_actions.push(action);
                    *pending = Some(request);
                    node.body = source
                        .delivery_path()
                        .map_or_else(String::new, |path| format!("{path}\n"));
                    node.body.push_str(tr(k::CHANGE_LOADING));
                } else {
                    let reason = match source {
                        FileSource::Change { unavailable, .. } => unavailable.as_deref(),
                        FileSource::Delivered { .. } => None,
                    };
                    node.body = unavailable_text(reason).to_owned();
                }
            }
        }
        subtree
    }

    pub(crate) fn apply_change_preview(&mut self, payload: &serde_json::Value) -> bool {
        let Some(request) = payload["requestId"].as_str() else {
            return false;
        };
        for node in &mut self.nodes {
            let Some(ChangeRow::File {
                source, pending, ..
            }) = &mut node.change
            else {
                continue;
            };
            if pending.as_deref() != Some(request) {
                continue;
            }
            *pending = None;
            let lines = payload["lines"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|s| s.as_str())
                .take(9)
                .collect::<Vec<_>>();
            let preview = if lines.is_empty() {
                unavailable_text(payload["unavailable"].as_str()).to_owned()
            } else {
                lines.join("\n")
            };
            node.body = if let Some(path) = source.delivery_path() {
                format!("{path}\n{preview}")
            } else {
                preview
            };
            node.version += 1;
            let id = node.id;
            self.invalidate(id);
            return true;
        }
        false
    }

    pub(super) fn change_visible(&self, role: &ChangeRow) -> bool {
        role.parent().is_none_or(|parent| {
            self.source_node(parent).is_some_and(|p| {
                !p.collapsed && p.change.as_ref().is_some_and(|r| self.change_visible(r))
            })
        })
    }
}

pub(super) fn render(
    read: &mut super::read::ReadRows,
    source: &FullscreenNode,
    role: &ChangeRow,
    width: usize,
    gap: bool,
) -> Vec<Line<'static>> {
    let mut rows = Vec::new();
    if gap {
        rows.push(Line::default());
    }
    let rail = crate::theme::timeline_rail().unwrap_or("│");
    let surface = crate::theme::changes_surface();
    let arrow = if source.collapsed { "▸" } else { "▾" };
    let (branch, body) = match role {
        ChangeRow::More(_) => ("└─ ", "    "),
        ChangeRow::File {
            branch: Some(branch),
            ..
        } => branch.prefixes(),
        _ => ("", "  "),
    };
    let first = format!("{rail} {branch}{arrow} ");
    let detail = format!("{rail} {body}");
    let continuation = format!(
        "{detail}{}",
        " ".repeat(first.width().saturating_sub(detail.width()))
    );
    let budget = width.saturating_sub(first.width()).max(1);
    let title = match role {
        ChangeRow::Summary(short) if source.collapsed && source.title.width() > budget => {
            short.as_str()
        }
        _ => &source.title,
    };
    let labels = if source.collapsed && role.parent().is_none() {
        vec![crate::tui::truncate_line(
            Line::from(title.to_owned()),
            budget,
        )]
    } else {
        wrap_plain(title, budget, Style::default().add_modifier(Modifier::BOLD))
    };
    read.record(0, title, &labels, None);
    let mut add = |mut line: Line<'static>, prefix: &str, read: &mut super::read::ReadRows| {
        read.prefix(rows.len() - usize::from(gap), prefix.len());
        line.spans
            .insert(0, Span::styled(prefix.to_owned(), crate::theme::success()));
        line.spans
            .push(Span::raw(" ".repeat(width.saturating_sub(line.width()))));
        rows.push(line.style(surface));
    };
    let labels_len = labels.len();
    for (i, line) in labels.into_iter().enumerate() {
        add(line, if i == 0 { &first } else { &continuation }, read);
    }
    if !source.collapsed {
        let mut offset = labels_len;
        for line in source.body.lines() {
            let style = match line.chars().next() {
                Some('+') => crate::theme::success(),
                Some('-') => Style::default().fg(crate::theme::palette().accent_error),
                _ => crate::theme::muted(),
            };
            let wrapped = wrap_plain(line, width.saturating_sub(detail.width()).max(1), style);
            read.record(offset, line, &wrapped, None);
            offset += wrapped.len();
            for row in wrapped {
                add(row, &detail, read);
            }
        }
    }
    rows
}

pub(super) fn add_hint(line: &mut Line<'static>) {
    let Some(padding) = line.spans.last_mut() else {
        return;
    };
    let room = padding.content.len();
    if !padding.content.trim().is_empty() {
        return;
    }
    let hint = crate::diff_picker::file_hint(room.saturating_sub(2), &[]);
    if hint.is_empty() {
        return;
    }
    padding.content = " ".repeat(room.saturating_sub(hint.width())).into();
    line.spans.push(Span::styled(hint, crate::theme::muted()));
}
