//! 从 `tui.rs` 移出的子模块（作为 `tui` 的子模块，可直接访问父模块私有项）。

use super::*;

/// executable names on `PATH` matching `filter` (case-insensitive
/// prefix), deduplicated across directories, alphabetical, capped at
/// `SHELL_COMPLETION_CAP`. Purely local input assistance — no execution.
pub fn shell_commands_from_path(filter: &str, path_value: &str) -> Vec<ShellCandidate> {
    if filter.is_empty() {
        return Vec::new();
    }
    let filter = filter.to_lowercase();
    let mut seen: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    for dir in path_value.split(':') {
        if dir.is_empty() {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.to_lowercase().starts_with(&filter) || !seen.insert(name.clone()) {
                continue;
            }
            if is_executable_file(&entry) {
                out.push(ShellCandidate {
                    text: name,
                    kind: ShellCandidateKind::Command,
                });
            }
        }
        if out.len() >= SHELL_COMPLETION_CAP {
            break;
        }
    }
    out.sort_by(|a, b| a.text.cmp(&b.text));
    out.truncate(SHELL_COMPLETION_CAP);
    out
}

/// directory entries completing a path-shaped `token`, scanned against
/// `cwd` (absolute tokens scan as-is; `~` expands through `home` when
/// provided). Directory candidates carry a trailing `/` so completion
/// continues into them; hidden entries appear only when the typed part
/// starts with `.`. Alphabetical, capped at `SHELL_COMPLETION_CAP`.
pub fn shell_paths_for_token(token: &str, cwd: &str, home: Option<&str>) -> Vec<ShellCandidate> {
    if token.is_empty() {
        return Vec::new();
    }
    let (dir_part, file_part) = match token.rfind('/') {
        Some(idx) => (&token[..idx + 1], &token[idx + 1..]),
        None => ("", token),
    };
    let expanded;
    let base: &str = if dir_part == "~" || dir_part.starts_with("~/") {
        match home {
            Some(home_root) => {
                expanded = format!("{}{}", home_root.trim_end_matches('/'), &dir_part[1..]);
                expanded.as_str()
            }
            None => dir_part,
        }
    } else {
        dir_part
    };
    let dir = if base.is_empty() {
        std::path::PathBuf::from(cwd)
    } else {
        let path = std::path::Path::new(base);
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::path::Path::new(cwd).join(base)
        }
    };
    let filter = file_part.to_lowercase();
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.to_lowercase().starts_with(&filter) {
            continue;
        }
        if name.starts_with('.') && !file_part.starts_with('.') {
            continue;
        }
        // `DirEntry::file_type` does not follow symlinks — a symlink to a
        // directory must still classify as a directory (trailing `/` + chained
        // completion), so the metadata check follows the link.
        let is_dir = std::fs::metadata(entry.path())
            .map(|meta| meta.is_dir())
            .unwrap_or(false);
        let text = if is_dir {
            format!("{base}{name}/")
        } else {
            format!("{base}{name}")
        };
        out.push(ShellCandidate {
            text,
            kind: if is_dir {
                ShellCandidateKind::Dir
            } else {
                ShellCandidateKind::File
            },
        });
        if out.len() >= SHELL_COMPLETION_CAP {
            break;
        }
    }
    out.sort_by(|a, b| a.text.cmp(&b.text));
    out
}

/// Tab completes the active shell token without submitting the draft.
pub fn shell_menu_tab(textarea: &mut TextArea, model: &mut TimelineModel) {
    let Some((insert, _)) = model.shell_menu.as_ref().and_then(|m| m.selected_insert()) else {
        return;
    };
    let text = textarea.text().to_string();
    // The `!` anchor is never part of the completed token.
    let anchor = usize::from(text.starts_with('!'));
    let Some((start, end)) = last_token_span(&text[anchor..]) else {
        return;
    };
    let (start, end) = (anchor + start, anchor + end);
    let joined = format!("{}{}{}", &text[..start], insert, &text[end..]);
    // replace the token span in place via
    // `replace_range` (byte range) instead of `set_text` — `set_text`
    // clears every atomic element, which would silently destroy a pasted
    // `[Image #N]` chip already in the draft (stale image metadata, the
    // literal placeholder submitted without the image, zero notice — the
    // same defect class the mode-exit path fixes via `replace_range`).
    // A chip whose placeholder intersects the completed span (glued to the
    // token) is subsumed by the completion — its loss must stay visible.
    let chips_before = model.image_chips().len();
    textarea.replace_range(start..end, &insert);
    textarea.set_cursor(joined.len());
    model.sync_composer_after_edit(textarea);
    if model.image_chips().len() < chips_before {
        model.set_paste_notice(tr(k::PASTE_CHIP_REMOVED));
    }
}

/// Accept the highlighted command by replacing only the active slash token.
/// Leading commands retain the existing trailing-space argument chain; inline
/// commands never add a second separator because the surrounding prompt owns
/// the whitespace. Prefix/suffix text and atomic image chips remain intact.
pub(crate) fn complete_command_token(textarea: &mut TextArea, model: &mut TimelineModel) -> bool {
    let inline = model.command_menu_inline;
    let Some((insert, skill, sigil)) = model.menu.as_ref().and_then(|menu| {
        let skill = menu.selected_is_skill();
        let insert = if inline || skill {
            menu.selected_name()
        } else {
            menu.insert_text()
        };
        insert.map(|insert| (insert, skill, menu.sigil))
    }) else {
        return false;
    };
    let text = textarea.text().to_string();
    let Some((start, end)) = model.command_token_range else {
        return false;
    };
    if end > text.len() || !text.is_char_boundary(start) || !text.is_char_boundary(end) {
        return false;
    }
    let token = &text[start..end];
    let sigil_ok = if sigil == '$' {
        token.starts_with('$')
    } else {
        token.starts_with('/') && !token.starts_with("//")
    };
    if !sigil_ok {
        return false;
    }
    // replace only the slash-token span via
    // `replace_range` instead of `set_text` — `set_text` clears every atomic
    // element, so a pasted `[Image #N]` chip positioned after the token
    // would be silently destroyed. A chip glued INTO the token span is
    // subsumed by the completion — its loss must stay visible.
    let chips_before = model.image_chips().len();
    let replacement = insert;
    // Commands with an input hint already carry their chain separator. Consume
    // the existing separator when replacing a token such as `/model foo`; a
    // command without a hint leaves the user's separator untouched.
    let replacement = if !inline && !skill && text[end..].starts_with(char::is_whitespace) {
        replacement.trim_end()
    } else {
        &replacement
    };
    textarea.replace_range(start..end, replacement);
    textarea.set_cursor(start + replacement.len());
    model.sync_composer_after_edit(textarea);
    if model.image_chips().len() < chips_before {
        model.set_paste_notice(tr(k::PASTE_CHIP_REMOVED));
    }
    true
}

/// Tab accepts the selected completion without executing it.
pub fn command_menu_tab(textarea: &mut TextArea, model: &mut TimelineModel) {
    if complete_command_token(textarea, model) {
        model.menu = None;
        model.command_token_range = None;
        model.command_menu_inline = false;
        model.dirty = true;
    }
}

/// pending-approval key handling — grok permission-prompt contract.
/// Tab/Shift+Tab/↑/↓ walk the options (loop / clamped), 1/2 pick directly,
/// Enter/Space confirm the cursor option, Esc parks the keyboard at the
/// composer (never answers), `approval-cancel` (Ctrl+C from handle_key) is a
/// separate action. The Phase 1 y/n fast path is replaced.:
/// Ctrl+F toggles the paired complete-arguments expansion when the host
/// supplied them; it is card-local display state and never answers, parks or
/// moves the option cursor (Tab/Esc/Ctrl+C keep their ownership). When the
/// expanded body is taller than the card window, PageUp/PageDown page it,
/// Shift+↑/↓ move one physical row and Home/End jump to the head/tail; these
/// are the existing Viewer scroll semantics and likewise never answer.
pub fn handle_approval_key(key: &KeyEvent, model: &mut TimelineModel) -> Option<TuiAction> {
    if model.blocking_parked || !model.questions.is_empty() {
        return None;
    }
    let key_of = model.approvals.front()?.key.clone();
    // The answerer indexes by callId or tool name, not the request id.
    let unique = !model
        .approvals
        .iter()
        .skip(1)
        .any(|card| card.key == key_of);
    let approval = model.approvals.front_mut()?;
    if matches!(
        *key,
        KeyEvent {
            code: KeyCode::Char('f'),
            modifiers: KeyModifiers::CONTROL,
            ..
        }
    ) {
        if approval.argument_lines.is_some() && approval.preview.is_some() {
            approval.expanded = !approval.expanded;
            approval.scroll = 0;
            // The expanded body is cached per width; a fresh toggle must not
            // reuse a viewport measured for the other layout.
            approval.argument_wrap = None;
        }
        return None;
    }
    if approval.expanded || approval.tool_name == "apply_patch" {
        // Page uses the body window measured by the last frame; before the
        // first layout `view_rows` is 0, so the `.max(1)` keeps one-row steps
        // useful instead of silently swallowing the key.
        let page = approval.view_rows.max(1);
        let scroll = match *key {
            KeyEvent {
                code: KeyCode::PageUp,
                modifiers,
                ..
            } if modifiers.is_empty() => Some(approval.scroll.saturating_sub(page)),
            KeyEvent {
                code: KeyCode::PageDown,
                modifiers,
                ..
            } if modifiers.is_empty() => Some(
                approval
                    .scroll
                    .saturating_add(page)
                    .min(approval.scroll_max),
            ),
            KeyEvent {
                code: KeyCode::Up,
                modifiers,
                ..
            } if modifiers == KeyModifiers::SHIFT => Some(approval.scroll.saturating_sub(1)),
            KeyEvent {
                code: KeyCode::Down,
                modifiers,
                ..
            } if modifiers == KeyModifiers::SHIFT => {
                Some(approval.scroll.saturating_add(1).min(approval.scroll_max))
            }
            KeyEvent {
                code: KeyCode::Home,
                modifiers,
                ..
            } if modifiers.is_empty() => Some(0),
            KeyEvent {
                code: KeyCode::End,
                modifiers,
                ..
            } if modifiers.is_empty() => Some(approval.scroll_max),
            _ => None,
        };
        if let Some(scroll) = scroll {
            approval.scroll = scroll;
            return None;
        }
    }
    match *key {
        KeyEvent {
            code: KeyCode::Up | KeyCode::Left,
            modifiers,
            ..
        } if modifiers.is_empty() => {
            approval.cursor = approval.cursor.saturating_sub(1);
            None
        }
        KeyEvent {
            code: KeyCode::Down | KeyCode::Right,
            modifiers,
            ..
        } if modifiers.is_empty() => {
            approval.cursor = (approval.cursor + 1).min(1);
            None
        }
        KeyEvent {
            code: KeyCode::Tab,
            modifiers,
            ..
        } if modifiers.is_empty() => {
            approval.cursor = (approval.cursor + 1) % 2;
            None
        }
        KeyEvent {
            code: KeyCode::BackTab,
            ..
        } => {
            approval.cursor = (approval.cursor + 1) % 2;
            None
        }
        KeyEvent {
            code: KeyCode::Tab,
            modifiers,
            ..
        } if modifiers == KeyModifiers::SHIFT => {
            approval.cursor = (approval.cursor + 1) % 2;
            None
        }
        KeyEvent {
            code: KeyCode::Char('1'),
            modifiers,
            ..
        } if modifiers.is_empty() => unique.then(|| TuiAction::approval(true, key_of)),
        KeyEvent {
            code: KeyCode::Char('2'),
            modifiers,
            ..
        } if modifiers.is_empty() => unique.then(|| TuiAction::approval(false, key_of)),
        KeyEvent {
            code: KeyCode::Enter | KeyCode::Char(' '),
            modifiers,
            ..
        } if modifiers.is_empty() => {
            unique.then(|| TuiAction::approval(approval.cursor == 0, key_of))
        }
        KeyEvent {
            code: KeyCode::Esc,
            modifiers,
            ..
        } if modifiers.is_empty() => {
            model.park_blocking_card();
            None
        }
        _ => None,
    }
}

#[cfg(unix)]
pub(crate) fn is_executable_file(entry: &std::fs::DirEntry) -> bool {
    use std::os::unix::fs::PermissionsExt;
    // `DirEntry::file_type`/`metadata` do NOT follow symlinks — Homebrew/npm
    // binaries commonly sit behind PATH symlinks, so the check runs on the
    // FOLLOWED metadata (broken links simply fail → not a candidate).
    std::fs::metadata(entry.path())
        .map(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(not(unix))]
pub(crate) fn is_executable_file(entry: &std::fs::DirEntry) -> bool {
    std::fs::metadata(entry.path())
        .map(|meta| meta.is_file())
        .unwrap_or(false)
}
