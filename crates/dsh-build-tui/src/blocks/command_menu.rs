use super::{CommandDesc, SkillDesc};
use crate::list_input::step_selection;

/// What a completion row will insert. Skills are host-native references whose
/// completion only edits the token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuEntryKind {
    Command,
    Skill,
}

/// One row in the slash/dollar completion menu. Command-only metadata is
/// carried here so the menu can stay one list while the routing rules differ
/// a command row may submit or wait for required input; a skill row
/// only accepts the token.
#[derive(Debug, Clone)]
pub struct MenuEntry {
    pub name: String,
    pub description: String,
    pub kind: MenuEntryKind,
    pub input_hint: Option<String>,
    pub submit_bare: bool,
    pub requires_input: bool,
}

impl MenuEntry {
    fn command(cmd: &CommandDesc) -> Self {
        Self {
            name: cmd.name.clone(),
            description: cmd.description.clone(),
            kind: MenuEntryKind::Command,
            input_hint: cmd.input_hint.clone(),
            submit_bare: cmd.submit_bare,
            requires_input: cmd.requires_input,
        }
    }

    fn skill(skill: &SkillDesc) -> Self {
        Self {
            name: skill.name.clone(),
            description: skill.description.clone(),
            kind: MenuEntryKind::Skill,
            input_hint: None,
            submit_bare: false,
            requires_input: false,
        }
    }

    pub fn is_skill(&self) -> bool {
        self.kind == MenuEntryKind::Skill
    }
}

/// Which native catalog entries a trigger may offer:
/// - an entire-input-leading `/` offers registered commands + skills;
/// - body `/` and head/body `$` offer user-invocable skills only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuScope {
    CommandsAndSkills,
    SkillsOnly,
}

/// The slash/dollar completion menu: current candidate rows + selection.
#[derive(Debug, Clone)]
pub struct CommandMenu {
    pub entries: Vec<MenuEntry>,
    pub selected: usize,
    /// The current filter token (text after the leading sigil, before space).
    pub filter: String,
    /// command MRU execution order (most recent first) — a tertiary sort
    /// key for command rows; skills are never recorded as commands.
    pub mru: Vec<String>,
    /// The trigger scope used to build `entries`.
    pub scope: MenuScope,
    /// `/` or `$` — which sigil the active token starts with.
    pub sigil: char,
}

impl CommandMenu {
    /// Build the candidate rows for one scope. In the head commands+skills
    /// scope a registered command wins a name collision: the duplicate skill
    /// row is omitted (host command semantics take precedence).
    pub fn build_entries(
        commands: &[CommandDesc],
        skills: &[SkillDesc],
        scope: MenuScope,
    ) -> Vec<MenuEntry> {
        let mut entries = Vec::new();
        if scope == MenuScope::CommandsAndSkills {
            entries.extend(commands.iter().map(MenuEntry::command));
        }
        for skill in skills {
            if entries
                .iter()
                .any(|entry| entry.kind == MenuEntryKind::Command && entry.name == skill.name)
            {
                continue;
            }
            entries.push(MenuEntry::skill(skill));
        }
        entries
    }

    /// A command-only menu (tests / command-only compatibility helper).
    pub fn command_only(commands: Vec<CommandDesc>, mru: Vec<String>) -> Self {
        let entries = Self::build_entries(&commands, &[], MenuScope::CommandsAndSkills);
        Self {
            entries,
            selected: 0,
            filter: String::new(),
            mru,
            scope: MenuScope::CommandsAndSkills,
            sigil: '/',
        }
    }

    /// The rows matching the current filter, ordered by fuzzy relevance, then
    /// command MRU (commands only), then name ascending.
    pub fn filtered(&self) -> Vec<(&MenuEntry, Option<Vec<usize>>)> {
        if let Some((head, argument)) = self.filter.split_once(' ') {
            return self
                .entries
                .iter()
                .filter(|entry| {
                    entry
                        .name
                        .split_once(' ')
                        .is_some_and(|(name, value)| name == head && value.starts_with(argument))
                })
                .map(|entry| (entry, None))
                .collect();
        }
        let filter = self.filter.trim();
        let mut matches: Vec<(&MenuEntry, Option<Vec<usize>>, i64)> = self
            .entries
            .iter()
            .filter(|entry| !entry.name.contains(' '))
            .filter_map(|entry| {
                if filter.is_empty() {
                    Some((entry, None, 0))
                } else {
                    crate::fuzzy::fuzzy_match(&entry.name, filter)
                        .map(|hit| (entry, Some(hit.indices), hit.score))
                }
            })
            .collect();
        let mru_rank = |entry: &MenuEntry| {
            if entry.kind == MenuEntryKind::Command {
                self.mru
                    .iter()
                    .position(|name| name == &entry.name)
                    .map_or(usize::MAX, |position| position)
            } else {
                usize::MAX
            }
        };
        matches.sort_by(|a, b| {
            (b.0.name == filter)
                .cmp(&(a.0.name == filter))
                .then_with(|| b.2.cmp(&a.2))
                .then_with(|| mru_rank(a.0).cmp(&mru_rank(b.0)))
                .then_with(|| a.0.name.cmp(&b.0.name))
        });
        matches
            .into_iter()
            .map(|(entry, indices, _)| (entry, indices))
            .collect()
    }

    /// Move the selection by `delta` (Up = -1, Down = +1), stopping at the
    /// first/last match. Menu navigation only moves the highlight — it never
    /// edits the input. A stale index (catalog/filter changed without a
    /// reset) is clamped before moving.
    pub fn move_selection(&mut self, delta: isize) {
        let count = self.filtered().len();
        self.selected = step_selection(self.selected, delta, count, |_| true);
    }

    /// The selected row (fuzzy-ranked list), if any.
    fn selected_entry(&self) -> Option<&MenuEntry> {
        self.filtered().get(self.selected).map(|(entry, _)| *entry)
    }

    /// True when the highlighted row is a native skill reference.
    pub fn selected_is_skill(&self) -> bool {
        self.selected_entry().is_some_and(MenuEntry::is_skill)
    }

    /// The selected command's full line (name + optional input placeholder).
    /// Skills have no argument chain: their completion line is `/name`.
    pub fn selected_line(&self) -> Option<String> {
        let entry = self.selected_entry()?;
        Some(match (entry.kind, &entry.input_hint) {
            (MenuEntryKind::Command, Some(hint)) => format!("/{} {hint}", entry.name),
            _ => format!("/{}", entry.name),
        })
    }

    /// The selected row's name only (`/name`) — what inline acceptance inserts.
    pub fn selected_name(&self) -> Option<String> {
        Some(format!("/{}", self.selected_entry()?.name))
    }

    /// the Tab-insertion text — trailing space for commands that take
    /// input so the next keystroke keeps typing arguments inside the same
    /// completion context (grok `insert_text = "/cmd "` for `takes_args`).
    /// Skills always insert exactly `/name` (never a trailing space).
    pub fn insert_text(&self) -> Option<String> {
        let entry = self.selected_entry()?;
        Some(match (entry.kind, &entry.input_hint) {
            (MenuEntryKind::Command, Some(_)) => format!("/{} ", entry.name),
            _ => format!("/{}", entry.name),
        })
    }

    pub fn rows(&self) -> usize {
        self.filtered().len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(name: &str) -> CommandDesc {
        CommandDesc {
            name: name.to_string(),
            description: String::new(),
            input_hint: None,
            submit_bare: false,
            requires_input: false,
            takes_over_input: false,
            aliases: Vec::new(),
        }
    }

    fn menu() -> CommandMenu {
        CommandMenu::command_only(
            vec![command("exit"), command("explain"), command("model")],
            Vec::new(),
        )
    }

    #[test]
    fn arrows_stop_at_both_ends_and_reverse_moves_immediately() {
        let mut menu = menu();
        menu.move_selection(-1);
        assert_eq!(menu.selected, 0, "Up on the first match stays put");
        menu.move_selection(1);
        menu.move_selection(1);
        assert_eq!(menu.selected, 2);
        menu.move_selection(1);
        assert_eq!(menu.selected, 2, "Down on the last match stays put");
        menu.move_selection(-1);
        assert_eq!(menu.selected, 1);
    }

    #[test]
    fn an_empty_or_filtered_to_zero_menu_never_moves_or_panics() {
        let mut empty = CommandMenu::command_only(Vec::new(), Vec::new());
        empty.move_selection(1);
        assert_eq!(empty.selected, 0);
        assert!(empty.selected_entry().is_none());
        let mut menu = menu();
        menu.filter = "zzz".to_string();
        menu.move_selection(1);
        assert_eq!(menu.selected, 0);
        assert_eq!(menu.insert_text(), None);
    }

    #[test]
    fn a_stale_selection_is_not_silently_wrapped_to_another_row() {
        let mut menu = menu();
        menu.selected = 9;
        assert!(
            menu.selected_entry().is_none(),
            "a stale index must not silently resolve through modulo"
        );
        assert_eq!(menu.insert_text(), None);
    }

    #[test]
    fn a_stale_selection_clamps_to_the_last_visible_match() {
        let mut menu = menu();
        menu.selected = 9;
        menu.move_selection(1);
        assert_eq!(
            menu.selected, 2,
            "movement first clamps an out-of-range index"
        );
    }
}
