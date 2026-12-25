//! Cursor-aware completion for host-provided paths and Session references.

use ratatui::style::Style;
use ratatui::text::{Line, Span};
use serde_json::Value;
use xai_ratatui_textarea::TextArea;

use crate::dto::TuiAction;
use crate::i18n::{k, tr};
use crate::list_input::step_selection;

#[derive(Debug, Clone, PartialEq, Eq)]
enum FileReferenceCandidate {
    Path {
        path: String,
        directory: bool,
        badge: Option<String>,
    },
    Mention {
        label: String,
        mention: String,
        subagent: bool,
    },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Trigger {
    #[default]
    Mention,
    Path,
    CommandPath,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ActiveToken {
    range: std::ops::Range<usize>,
    query: String,
    trigger: Trigger,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileReferenceMenu {
    revision: u32,
    query: Option<String>,
    trigger: Trigger,
    token_range: Option<std::ops::Range<usize>>,
    candidates: Vec<FileReferenceCandidate>,
    selected: usize,
    unavailable: bool,
}

impl FileReferenceMenu {
    pub fn is_open(&self) -> bool {
        self.query.is_some() && (self.unavailable || !self.candidates.is_empty())
    }

    pub fn clear(&mut self) {
        self.query = None;
        self.token_range = None;
        self.candidates.clear();
        self.selected = 0;
        self.unavailable = false;
    }

    /// Close the visible menu but retain the current query identity. The
    /// frame-tail refresh then sees the same token and stays closed; any edit
    /// changes the query and starts a fresh revision.
    pub fn dismiss(&mut self) {
        self.candidates.clear();
        self.selected = 0;
        self.unavailable = false;
    }

    pub fn update(&mut self, textarea: &TextArea) -> Option<TuiAction> {
        let Some(token) = active_token(textarea.text(), textarea.cursor()) else {
            self.clear();
            return None;
        };
        self.token_range = Some(token.range);
        if self.query.as_deref() == Some(token.query.as_str()) && self.trigger == token.trigger {
            return None;
        }
        self.revision = self.revision.wrapping_add(1).max(1);
        self.query = Some(token.query.clone());
        self.candidates.clear();
        self.selected = 0;
        self.unavailable = false;
        self.trigger = token.trigger;
        let mut action = TuiAction::file_reference_query(token.query, self.revision);
        action.scope = match token.trigger {
            Trigger::Mention => None,
            Trigger::Path => Some("path".into()),
            Trigger::CommandPath => Some("diff-path".into()),
        };
        Some(action)
    }

    pub fn apply_payload(&mut self, payload: &Value) {
        let revision = payload.get("revision").and_then(Value::as_u64).unwrap_or(0) as u32;
        if revision != self.revision || self.query.is_none() {
            return;
        }
        self.unavailable = payload
            .get("unavailable")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        self.candidates = payload
            .get("candidates")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|candidate| match candidate.get("kind")?.as_str()? {
                kind @ ("file" | "directory") => {
                    let path = candidate.get("path")?.as_str()?.to_string();
                    if path.contains('"') || path.chars().any(char::is_control) {
                        return None;
                    }
                    Some(FileReferenceCandidate::Path {
                        path,
                        directory: kind == "directory",
                        badge: candidate
                            .get("badge")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
                            .map(str::to_owned),
                    })
                }
                kind @ ("session" | "subagent") if self.trigger != Trigger::CommandPath => {
                    let mention = candidate.get("mention")?.as_str()?.to_string();
                    let label = candidate
                        .get("label")?
                        .as_str()?
                        .chars()
                        .map(|ch| if ch.is_control() { ' ' } else { ch })
                        .collect();
                    Some(FileReferenceCandidate::Mention {
                        label,
                        mention,
                        subagent: kind == "subagent",
                    })
                }
                _ => None,
            })
            .collect();
        self.selected = self.selected.min(self.candidates.len().saturating_sub(1));
    }

    /// Move the candidate highlight, stopping at the first/last candidate.
    /// A stale index is clamped before moving.
    pub fn move_selection(&mut self, delta: isize) {
        self.selected = step_selection(self.selected, delta, self.candidates.len(), |_| true);
    }

    /// Replace only the active token. Directory selection keeps the chain
    /// active; file selection closes it and leaves the cursor after a space.
    pub fn accept(&mut self, textarea: &mut TextArea) -> Option<TuiAction> {
        let FileReferenceCandidate::Path {
            mut path,
            directory,
            ..
        } = self.candidates.get(self.selected)?.clone()
        else {
            return None;
        };
        let range = self.token_range.clone()?;
        if directory && !path.ends_with('/') {
            path.push('/');
        }
        let command = self.trigger == Trigger::CommandPath;
        let quoted = path.chars().any(char::is_whitespace) || (command && path.contains('\''));
        let prefix = if !command {
            "@"
        } else if path.starts_with('-') {
            "./"
        } else {
            ""
        };
        let mut insertion = if quoted && command {
            format!("\"{prefix}{path}\"")
        } else if quoted {
            format!("{prefix}\"{path}\"")
        } else {
            format!("{prefix}{path}")
        };
        let separator = if command && !directory {
            textarea.text()[range.end..]
                .chars()
                .next()
                .filter(|c| c.is_whitespace())
                .map_or(0, char::len_utf8)
        } else {
            0
        };
        if !directory && separator == 0 {
            insertion.push(' ');
        }
        textarea.replace_range(range.clone(), &insertion);
        textarea.set_cursor(
            range.start + insertion.len() + separator - usize::from(command && directory && quoted),
        );
        if directory {
            self.query = None;
            self.update(textarea)
        } else {
            self.clear();
            None
        }
    }

    pub(crate) fn command_file(&self) -> bool {
        self.trigger == Trigger::CommandPath && self.selected_file()
    }

    pub(crate) fn can_attach(&self) -> bool {
        self.trigger != Trigger::CommandPath && self.selected_file()
    }

    fn selected_file(&self) -> bool {
        matches!(
            self.candidates.get(self.selected),
            Some(FileReferenceCandidate::Path {
                directory: false,
                ..
            })
        )
    }

    /// A confirmed file attachment or canonical Session mention replaces
    /// exactly the active token with one removable composer element.
    pub(crate) fn take_chip(
        &mut self,
        attach: bool,
    ) -> Option<(std::ops::Range<usize>, String, String)> {
        let range = self.token_range.clone()?;
        let (label, value) = match self.candidates.get(self.selected)? {
            FileReferenceCandidate::Path {
                path,
                directory: false,
                ..
            } if attach => (path.rsplit('/').next()?.to_string(), path.clone()),
            FileReferenceCandidate::Mention { label, mention, .. } if !attach => {
                (format!("@{label}"), mention.clone())
            }
            _ => return None,
        };
        self.clear();
        Some((range, label, value))
    }

    /// the visible window keeps the SELECTED row inside the
    /// rendered list — a candidate list longer than the window can neither be
    /// silently clipped past the selection nor move the highlight off-screen
    /// (选中盲移). The selected row carries the shared whole-row focus fill;
    /// `@` candidates are a single field, so only the path is truncated and
    /// no synthetic columns are introduced.
    pub fn render_lines(&self, max_rows: usize) -> Vec<Line<'static>> {
        self.render_lines_width(max_rows, usize::MAX)
    }

    /// Width-aware form used by the renderer: the selected row fills the menu
    /// width and an over-long path is truncated with a real `…`.
    pub fn render_lines_width(&self, max_rows: usize, width: usize) -> Vec<Line<'static>> {
        if self.unavailable {
            return vec![Line::from(Span::styled(
                tr(k::FR_UNAVAILABLE),
                Style::default().fg(crate::theme::palette().warning),
            ))];
        }
        let window = max_rows.saturating_sub(1).max(1); // one row is the hint line
        let (start, end) = crate::tui::menu_window(self.candidates.len(), self.selected, window);
        self.candidates
            .iter()
            .enumerate()
            .skip(start)
            .take(end - start)
            .map(|(index, candidate)| {
                let selected = index == self.selected;
                let path_budget = if width == usize::MAX {
                    usize::MAX
                } else {
                    width.saturating_sub(crate::selection::MARKER_GUTTER).max(1)
                };
                let path = match candidate {
                    FileReferenceCandidate::Path {
                        path, directory, ..
                    } => {
                        if *directory {
                            format!("{path}/")
                        } else {
                            path.clone()
                        }
                    }
                    FileReferenceCandidate::Mention {
                        label, subagent, ..
                    } => format!(
                        "{} · {label}",
                        tr(if *subagent {
                            k::FR_SUBAGENT
                        } else {
                            k::FR_SESSION
                        })
                    ),
                };
                let badge = match candidate {
                    FileReferenceCandidate::Path {
                        badge: Some(text), ..
                    } => format!("  {text}"),
                    _ => String::new(),
                };
                let badge_width = crate::selection::display_width(&badge);
                let show_badge = badge_width > 0 && badge_width < path_budget;
                let path_budget = if show_badge && path_budget != usize::MAX {
                    path_budget - badge_width
                } else {
                    path_budget
                };
                let path = if path_budget == usize::MAX {
                    path
                } else {
                    crate::selection::truncate(&path, path_budget)
                };
                let base = Style::default();
                let mut line = Line::from(vec![
                    Span::styled(
                        crate::selection::marker(
                            selected,
                            crate::theme::glyph(|g| &g.selection_bar),
                        ),
                        Style::default().fg(crate::theme::palette().accent_info),
                    ),
                    Span::styled(path, base),
                ]);
                if show_badge {
                    line.spans.push(Span::styled(badge, crate::theme::muted()));
                }
                if selected {
                    crate::selection::selected(line, width)
                } else {
                    line
                }
            })
            .chain(std::iter::once(Line::from(Span::styled(
                tr(if self.command_file() {
                    k::DIFF_COMPLETE
                } else if self.can_attach() {
                    k::FR_FILE_FOOTER
                } else {
                    k::FR_FOOTER
                }),
                crate::theme::muted(),
            ))))
            .collect()
    }
}

fn active_token(text: &str, cursor: usize) -> Option<ActiveToken> {
    let cursor = cursor.min(text.len());
    if !text.is_char_boundary(cursor) {
        return None;
    }
    let prefix = &text[..cursor];
    for (start, ch) in prefix.char_indices().rev() {
        if ch != '@' || (start > 0 && !text[..start].chars().next_back()?.is_whitespace()) {
            continue;
        }
        let body = &text[start + 1..cursor];
        let quoted = body.starts_with('"');
        if quoted {
            let query = &body[1..];
            if query.contains('"') {
                continue;
            }
            let end = text[cursor..]
                .find('"')
                .map_or(cursor, |offset| cursor + offset + 1);
            return Some(ActiveToken {
                range: start..end,
                query: query.to_string(),
                trigger: Trigger::Path,
            });
        }
        if body.chars().any(char::is_whitespace) {
            continue;
        }
        let end = text[cursor..]
            .find(char::is_whitespace)
            .map_or(text.len(), |offset| cursor + offset);
        return Some(ActiveToken {
            range: start..end,
            query: body.to_string(),
            trigger: if body.contains('/') {
                Trigger::Path
            } else {
                Trigger::Mention
            },
        });
    }
    let args = text.strip_prefix("/diff ")?;
    if text.contains(['\n', '\r']) {
        return None;
    }
    let mut rest = args.trim_start();
    while rest.starts_with("--") {
        let end = rest.find(char::is_whitespace)?;
        if !matches!(&rest[..end], "--focus" | "--staged") {
            return None;
        }
        rest = rest[end..].trim_start();
    }
    let start = text.len() - rest.len();
    let (content, end) = if let Some(body) = rest.strip_prefix('"') {
        (
            start + 1,
            body.find('"').map_or(text.len(), |idx| start + idx + 2),
        )
    } else {
        (
            start,
            rest.find(char::is_whitespace)
                .map_or(text.len(), |idx| start + idx),
        )
    };
    if cursor < content || cursor > end {
        return None;
    }
    let query = text[content..cursor].trim_end_matches('"');
    let query = query.strip_prefix("./").unwrap_or(query);
    if query.trim().is_empty() {
        return None;
    }
    Some(ActiveToken {
        range: start..end,
        query: query.into(),
        trigger: Trigger::CommandPath,
    })
}

/// 已完成 @ 引用 token 的整体范围（`@path` / `@"pa th"`），
/// 起点为 `start`（必须是 `@`）。与 `active_token` 同一门法；带词边界校验
/// （`@` 前必须是串首/空白——`mail@example` 的 @ 不构成 token）。
fn completed_token_range(text: &str, start: usize) -> Option<std::ops::Range<usize>> {
    if !text.is_char_boundary(start) || !text[start..].starts_with('@') {
        return None;
    }
    if start > 0 && !text[..start].chars().next_back()?.is_whitespace() {
        return None;
    }
    let after = start + '@'.len_utf8();
    let quoted_body = text[after..].strip_prefix('"');
    if let Some(body) = quoted_body {
        let close = body.find('"')?;
        Some(start..after + 1 + close + 1)
    } else {
        let rest = &text[after..];
        let end = rest
            .find(char::is_whitespace)
            .map_or(text.len(), |offset| after + offset);
        (end > after).then_some(start..end)
    }
}

/// The completed @ token whose range ENDS exactly at `cursor` (backspace /
/// ← adjacency). A cursor merely inside or after the token keeps normal
/// editing — only exact right-edge adjacency is atomic (grok anchor 行为).
pub fn token_ending_at(text: &str, cursor: usize) -> Option<std::ops::Range<usize>> {
    let cursor = cursor.min(text.len());
    if !text.is_char_boundary(cursor) {
        return None;
    }
    let prefix = &text[..cursor];
    for (start, ch) in prefix.char_indices().rev() {
        if ch != '@' {
            continue;
        }
        // Only the token immediately left of the cursor is considered; a
        // further-left @ belongs to an earlier (covered) token.
        let range = completed_token_range(text, start)?;
        return (range.end == cursor).then_some(range);
    }
    None
}

/// The completed @ token whose range STARTS exactly at `cursor` (→ adjacency):
/// the cursor jumps over the whole token in one keystroke.
pub fn token_starting_at(text: &str, cursor: usize) -> Option<std::ops::Range<usize>> {
    if !text.is_char_boundary(cursor) {
        return None;
    }
    completed_token_range(text, cursor)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn token_grammar_is_cursor_aware_and_requires_a_boundary() {
        assert_eq!(
            active_token("read @src/ma now", 12).unwrap().query,
            "src/ma"
        );
        assert_eq!(
            active_token("@\"docs/my fi\" tail", 12).unwrap().query,
            "docs/my fi"
        );
        assert!(active_token("mail@example", 12).is_none());
        assert!(active_token("x@src", 5).is_none());
    }

    #[test]
    fn stale_results_are_ignored_and_file_accept_never_reads_content() {
        let mut textarea = TextArea::new();
        textarea.set_text("see @src/ma");
        textarea.set_cursor(textarea.text().len());
        let mut menu = FileReferenceMenu::default();
        let action = menu.update(&textarea).unwrap();
        assert_eq!(action.text.as_deref(), Some("src/ma"));
        menu.apply_payload(&json!({"revision": 0, "candidates": [{"path":"wrong","kind":"file"}]}));
        assert!(!menu.is_open());
        menu.apply_payload(&json!({"revision": action.revision, "candidates": [{"path":"src/main.rs","kind":"file"}]}));
        assert!(menu.is_open());
        assert!(menu.accept(&mut textarea).is_none());
        assert_eq!(textarea.text(), "see @src/main.rs ");
    }

    #[test]
    fn directory_accept_keeps_a_new_revision_chain() {
        let mut textarea = TextArea::new();
        textarea.set_text("@do");
        textarea.set_cursor(3);
        let mut menu = FileReferenceMenu::default();
        let first = menu.update(&textarea).unwrap();
        menu.apply_payload(&json!({"revision": first.revision, "candidates": [{"path":"docs","kind":"directory"}]}));
        let next = menu.accept(&mut textarea).unwrap();
        assert_eq!(textarea.text(), "@docs/");
        assert!(next.revision.unwrap() > first.revision.unwrap());
    }

    #[test]
    fn unsafe_candidate_paths_are_rejected_instead_of_creating_ambiguous_tokens() {
        let mut textarea = TextArea::new();
        textarea.set_text("@bad");
        textarea.set_cursor(4);
        let mut menu = FileReferenceMenu::default();
        let action = menu.update(&textarea).unwrap();
        menu.apply_payload(&json!({
            "revision": action.revision,
            "candidates": [
                {"path":"bad\"name.rs","kind":"file"},
                {"path":"bad\nname.rs","kind":"file"}
            ]
        }));
        assert!(!menu.is_open());
        assert_eq!(textarea.text(), "@bad");
    }


    #[test]
    fn arrows_stop_at_both_ends_and_empty_candidates_never_move() {
        let mut menu = FileReferenceMenu {
            query: Some("src".to_string()),
            candidates: ["src/a.rs", "src/b.rs", "src/c.rs"]
                .into_iter()
                .map(|path| FileReferenceCandidate::Path {
                    path: path.to_string(),
                    directory: false,
                    badge: None,
                })
                .collect(),
            ..FileReferenceMenu::default()
        };
        menu.move_selection(-1);
        assert_eq!(menu.selected, 0, "Up on the first candidate stays put");
        menu.move_selection(1);
        menu.move_selection(1);
        assert_eq!(menu.selected, 2);
        menu.move_selection(1);
        assert_eq!(menu.selected, 2, "Down on the last candidate stays put");
        menu.move_selection(-1);
        assert_eq!(menu.selected, 1);

        let mut empty = FileReferenceMenu::default();
        empty.move_selection(1);
        assert_eq!(empty.selected, 0);
    }

    #[test]
    fn a_stale_selection_clamps_to_the_last_visible_candidate() {
        let mut menu = FileReferenceMenu {
            query: Some("src".to_string()),
            candidates: ["src/a.rs", "src/b.rs"]
                .into_iter()
                .map(|path| FileReferenceCandidate::Path {
                    path: path.to_string(),
                    directory: false,
                    badge: None,
                })
                .collect(),
            selected: 9,
            ..FileReferenceMenu::default()
        };
        menu.move_selection(1);
        assert_eq!(menu.selected, 1);
    }

    #[test]
    fn atomic_delete_targets_only_exact_right_edge_adjacency() {
        assert_eq!(token_ending_at("see @src/main.rs ", 16), Some(4..16));
        // 光标在 token 中段/带尾随空格处 → 普通编辑（非原子）。
        assert_eq!(token_ending_at("see @src/main.rs ", 10), None);
        assert_eq!(token_ending_at("see @src/main.rs ", 17), None);
        // 词中 @（mail@example）不是引用 token。
        assert_eq!(token_ending_at("mail@example", 12), None);
        // 带引号 token 在闭引号处原子。
        assert_eq!(token_ending_at("@\"docs/my fi\"", 13), Some(0..13));
    }

    #[test]
    fn atomic_jump_needs_the_token_edge_under_the_cursor() {
        assert_eq!(token_starting_at("see @a.rs now", 4), Some(4..9));
        assert_eq!(token_starting_at("see @a.rs now", 5), None);
        assert_eq!(token_starting_at("mail@example", 5), None);
    }
}
