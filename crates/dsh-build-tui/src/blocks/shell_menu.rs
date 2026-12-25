use crate::list_input::step_selection;

/// the kind of a shell completion candidate — it decides the accept
/// suffix (command → trailing space so arguments keep typing in the same
/// chain as; directory → trailing `/` so path completion continues).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellCandidateKind {
    /// Executable found on `PATH` (first token of the line).
    Command,
    /// Directory entry — its text already carries the trailing `/`.
    Dir,
    /// Regular file entry.
    File,
}

/// one local shell completion candidate. `text` is the full replacement
/// for the active token (`git`, `src/`, `main.rs`) — purely client-side input
/// assistance; execution semantics stay with the DSH bash tool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellCandidate {
    pub text: String,
    pub kind: ShellCandidateKind,
}

/// the `!` shell-mode completion menu (command names from a `PATH` scan,
/// paths from a working-directory scan). Same overlay contract as the
/// slash menu: arrows move the highlight without editing the input,
/// Tab accepts, Esc closes. Never open at the same time as the slash menu
/// (the draft prefix decides: `/` → slash menu, `!` → shell menu).
#[derive(Debug, Clone)]
pub struct ShellMenu {
    pub candidates: Vec<ShellCandidate>,
    pub selected: usize,
    /// The active token being completed (last whitespace-delimited chunk of
    /// the draft, including any directory prefix for path completions).
    pub filter: String,
}

/// Upper bound for one completion sweep: a `PATH` or directory scan is
/// client-side and bounded, never a full filesystem walk.
pub const SHELL_COMPLETION_CAP: usize = 200;

impl ShellMenu {
    /// Candidates matching the current filter, fuzzy-ranked (
    /// 与 slash 菜单同一 subsequence 匹配器——`!gi` 可中 `git`；同分按字典
    /// 序，保持既有字母序习惯）。
    pub fn filtered(&self) -> Vec<(&ShellCandidate, Option<Vec<usize>>)> {
        let filter = self.filter.trim();
        let mut matches: Vec<(&ShellCandidate, Option<Vec<usize>>, i64)> = self
            .candidates
            .iter()
            .filter_map(|c| {
                if filter.is_empty() {
                    Some((c, None, 0))
                } else {
                    crate::fuzzy::fuzzy_match(&c.text, filter)
                        .map(|hit| (c, Some(hit.indices), hit.score))
                }
            })
            .collect();
        matches.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.text.cmp(&b.0.text)));
        matches
            .into_iter()
            .map(|(c, indices, _)| (c, indices))
            .collect()
    }

    /// Move the selection (Up = -1, Down = +1), stopping at the first/last
    /// match. Navigation only moves the highlight — it never edits the input.
    /// A stale index is clamped before moving.
    pub fn move_selection(&mut self, delta: isize) {
        let count = self.filtered().len();
        self.selected = step_selection(self.selected, delta, count, |_| true);
    }

    /// The highlighted candidate's insertion text — the token replacement
    /// plus its accept suffix (command → trailing space, directory → the
    /// trailing `/` already in `text`, file → nothing).
    pub fn selected_insert(&self) -> Option<(String, ShellCandidateKind)> {
        let filtered = self.filtered();
        let (candidate, _) = filtered.get(self.selected)?;
        let text = match candidate.kind {
            ShellCandidateKind::Command => format!("{} ", candidate.text),
            ShellCandidateKind::Dir | ShellCandidateKind::File => candidate.text.clone(),
        };
        Some((text, candidate.kind))
    }

    pub fn rows(&self) -> usize {
        self.filtered().len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn menu(texts: &[&str]) -> ShellMenu {
        ShellMenu {
            candidates: texts
                .iter()
                .map(|text| ShellCandidate {
                    text: (*text).to_string(),
                    kind: ShellCandidateKind::Command,
                })
                .collect(),
            selected: 0,
            filter: String::new(),
        }
    }

    #[test]
    fn arrows_stop_at_both_ends_and_reverse_moves_immediately() {
        let mut menu = menu(&["git", "grep", "go"]);
        menu.move_selection(-1);
        assert_eq!(menu.selected, 0, "Up on the first candidate stays put");
        menu.move_selection(1);
        menu.move_selection(1);
        assert_eq!(menu.selected, 2);
        menu.move_selection(1);
        assert_eq!(menu.selected, 2, "Down on the last candidate stays put");
        menu.move_selection(-1);
        assert_eq!(menu.selected, 1);
    }

    #[test]
    fn an_empty_or_filtered_to_zero_menu_never_moves_or_panics() {
        let mut empty = menu(&[]);
        empty.move_selection(1);
        assert_eq!(empty.selected, 0);
        let mut menu = menu(&["git", "grep"]);
        menu.filter = "zzz".to_string();
        menu.move_selection(1);
        assert_eq!(menu.selected, 0);
        assert_eq!(menu.selected_insert(), None);
    }

    #[test]
    fn a_stale_selection_clamps_to_the_last_visible_candidate() {
        let mut menu = menu(&["git", "grep", "go"]);
        menu.selected = 9;
        menu.move_selection(1);
        assert_eq!(
            menu.selected, 2,
            "movement first clamps an out-of-range index"
        );
    }
}
