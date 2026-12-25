//! Composer edits, completions, draft recovery, and input ownership.

use super::*;

impl TimelineModel {
    /// Refresh the completion menus from the current input text (called after
    /// every keystroke/paste). The compatibility wrapper treats the cursor as
    /// being at the end; composer paths use `update_command_menu_at_cursor` so
    /// an inline token is discovered at the actual cursor location.
    pub fn update_command_menu(&mut self, input: &str) {
        self.update_command_menu_at_cursor(input, input.len());
    }

    /// Refresh slash/shell completion at an explicit UTF-8 cursor byte offset.
    /// Close every composer-side command/shell/@ popup that could steal an
    /// Enter meant for finishing a queue edit. A queued row is data being
    /// edited, never a command surface: `/new`, `!cmd` and `@file` must not
    /// become executable/navigable from this state.
    pub(crate) fn close_composer_menus(&mut self) {
        self.menu = None;
        self.command_token_range = None;
        self.command_menu_inline = false;
        self.shell_menu = None;
        self.shell_mode = false;
        self.file_references.clear();
    }

    pub fn update_command_menu_at_cursor(&mut self, input: &str, cursor: usize) {
        // a live queue edit owns the composer and must
        // never open the slash/shell menu. Loaded `/`-leading rows used to open
        // a command menu whose Enter executed e.g. `/new`; close it and keep
        // warnings intact instead of clearing `command_hint` here.
        if self.queue_editing.is_some() {
            self.close_composer_menus();
            return;
        }
        self.command_hint = None;
        self.command_menu_focused = false;
        if input.starts_with('!') {
            // shell input mode — the leading `!` IS the mode anchor.
            self.menu = None;
            self.command_token_range = None;
            self.command_menu_inline = false;
            self.shell_mode = true;
            self.update_shell_menu(input);
        } else {
            self.shell_mode = false;
            self.shell_menu = None;
            let argument_menu = input
                .strip_prefix('/')
                .and_then(|line| line.split_once(' '))
                .is_some_and(|(head, tail)| {
                    (!tail.is_empty() || !self.commands.iter().any(|cmd| cmd.name == head))
                        && !tail.contains(char::is_whitespace)
                        && cursor == input.len()
                        && self.commands.iter().any(|cmd| {
                            cmd.name
                                .split_once(' ')
                                .is_some_and(|(name, _)| name == head)
                        })
                });
            let target = argument_menu
                .then_some((0, input.len(), '/'))
                .or_else(|| {
                    slash_token_span_at(input, cursor).map(|(start, end)| (start, end, '/'))
                })
                .or_else(|| {
                    dollar_token_span_at(input, cursor).map(|(start, end)| (start, end, '$'))
                });
            if let Some((start, end, sigil)) = target {
                let scope = if start == 0 && sigil == '/' {
                    MenuScope::CommandsAndSkills
                } else {
                    MenuScope::SkillsOnly
                };
                let entries = CommandMenu::build_entries(&self.commands, &self.skills, scope);
                if scope == MenuScope::SkillsOnly && entries.is_empty() {
                    // No native skills for this identity: no empty menu to
                    // swallow the next Enter.
                    self.menu = None;
                    self.command_token_range = None;
                    self.command_menu_inline = false;
                } else {
                    let filter_end = cursor.min(end).max(start + 1);
                    let filter = input[start + 1..filter_end].to_string();
                    self.command_token_range = Some((start, end));
                    // `$` is always a text-edit-only trigger; a body `/` is
                    // inline as before. A head `/` keeps command Enter.
                    self.command_menu_inline = start != 0 || sigil == '$';
                    match &mut self.menu {
                        Some(menu) => {
                            menu.entries = entries;
                            menu.scope = scope;
                            menu.sigil = sigil;
                            menu.filter = filter;
                            menu.selected = 0;
                            menu.mru = self.command_mru.clone();
                        }
                        None => {
                            self.menu = Some(CommandMenu {
                                entries,
                                selected: 0,
                                filter,
                                mru: self.command_mru.clone(),
                                scope,
                                sigil,
                            });
                        }
                    }
                }
            } else {
                self.menu = None;
                self.command_token_range = None;
                self.command_menu_inline = false;
            }
        }
        self.dirty = true;
    }

    /// rebuild an open menu after a catalog control event. A skills-only
    /// menu closes when its current identity has no candidates; the head
    /// commands+skills menu keeps its existing open/empty behavior.
    pub(super) fn refresh_open_menu_candidates(&mut self) {
        let Some(menu) = &self.menu else {
            return;
        };
        let scope = menu.scope;
        let entries = CommandMenu::build_entries(&self.commands, &self.skills, scope);
        if scope == MenuScope::SkillsOnly && entries.is_empty() {
            self.menu = None;
            self.command_token_range = None;
            self.command_menu_inline = false;
        } else if let Some(menu) = &mut self.menu {
            menu.entries = entries;
            menu.selected = 0;
        }
    }

    /// rebuild the shell completion menu from a `!`-prefixed draft. The
    /// active token is the last whitespace-delimited chunk; an empty token
    /// (or trailing space) closes the menu. First token without a `/` shape
    /// completes command names from the `PATH` snapshot; everything else
    /// completes paths against the session cwd.
    fn update_shell_menu(&mut self, input: &str) {
        // The leading `!` is the mode anchor, not part of the command — the
        // token scan runs on the body after it.
        let body = &input[1..];
        let Some((start, end)) = last_token_span(body) else {
            self.shell_menu = None;
            return;
        };
        let token = body[start..end].to_string();
        // docs rule: the FIRST token (leading whitespace insignificant —
        // `! gi` completes command names, not paths) with no `/` shape scans
        // PATH; any later token is an argument → cwd path completion.
        let first_token = body[..start].trim().is_empty();
        let candidates = if first_token && !token.contains('/') {
            let path = self.path_env.clone().unwrap_or_default();
            shell_commands_from_path(&token, &path)
        } else {
            match self.effective_cwd() {
                Some(cwd) => {
                    let home = std::env::var("HOME").ok();
                    shell_paths_for_token(&token, &cwd, home.as_deref())
                }
                None => Vec::new(),
            }
        };
        self.shell_menu = if candidates.is_empty() {
            None
        } else {
            Some(ShellMenu {
                candidates,
                selected: 0,
                filter: token,
            })
        };
    }

    /// the directory local path completion scans — the DTO-provided
    /// session cwd when known, otherwise the process cwd (same process under
    /// the in-process binding; presentation-only fallback).
    fn effective_cwd(&self) -> Option<String> {
        self.session_cwd.clone().or_else(|| {
            std::env::current_dir()
                .ok()
                .map(|p| p.display().to_string())
        })
    }


    /// Image chips currently alive in the composer draft (insertion order).
    pub fn image_chips(&self) -> &[ImageChip] {
        &self.image_chips
    }

    /// Update a chip's element_id after re-insertion (shell submit
    /// preserves chips but re-creates the elements).
    pub fn update_chip_element_id(&mut self, display_number: usize, element_id: ElementId) {
        if let Some(ch) = self
            .image_chips
            .iter_mut()
            .find(|c| c.display_number == display_number)
        {
            ch.element_id = element_id;
        }
    }

    /// the runtime image limits in effect (DTO-driven; defaults when
    /// the host did not supply `imageLimits`).
    pub fn image_limits(&self) -> ImageLimits {
        self.image_limits
    }

    /// The current paste notice, or `None` when absent/expired (lazy expiry:
    /// the notice just stops rendering after its TTL).
    pub fn paste_notice_text(&self) -> Option<&str> {
        let (text, at) = self.paste_notice.as_ref()?;
        (at.elapsed() < PASTE_NOTICE_TTL).then_some(text.as_str())
    }


    /// 最近一帧 composer 文本区（渲染期写入）。
    pub fn composer_ta_rect(&self) -> Option<Rect> {
        self.composer_ta_rect.get()
    }

    /// 最近一帧 composer 整块（含边框与框内呼吸留白），供 Minimal 浮层
    /// 止于上边框；与 `composer_ta_rect` 由同一次渲染发布。
    pub fn composer_block_rect(&self) -> Option<Rect> {
        self.composer_block_rect.get()
    }

    /// Surface a transient composer notice (paste rejection / probe failure /
    /// degraded clipboard) — visible, never silent.
    pub fn set_paste_notice(&mut self, text: impl Into<String>) {
        self.paste_notice = Some((text.into(), Instant::now()));
        self.dirty = true;
    }

    /// Drop image chips whose textarea element is gone (any buffer edit that
    /// removes a chip's range — backspace, set_text, inline). Chips are only
    /// ever submitted while their element is live, so a deleted chip can
    /// never travel with the message.
    pub fn sync_image_chips(&mut self, textarea: &TextArea) {
        self.prune_references(textarea);
        if self.image_chips.is_empty() {
            return;
        }
        let live: HashSet<ElementId> = textarea
            .elements()
            .iter()
            .filter(|e| e.kind == KIND_IMAGE)
            .map(|e| e.id)
            .collect();
        self.image_chips
            .retain(|chip| live.contains(&chip.element_id));
    }

    /// Composer emptied (submit / clear): drop all chip metadata and reset
    /// the `[Image #N]` counter (grok resets per prompt).
    pub fn clear_image_chips(&mut self) {
        self.image_chips.clear();
        self.image_counter = 0;
    }

    /// 把 `/fork <指令>` 落成输入框里真实、可编辑、未发送的草稿。
    ///
    /// 取代 的「灰色 ghost + Tab/→ 接受」：接受草稿不再是额外一次补全
    /// 操作，但它绝不自动发送，发送前决定权仍归用户。草稿非空时不覆盖，保留
    /// 「草稿随 fork 存活」的既有合同。
    pub fn consume_pending_draft_prefill(&mut self, textarea: &mut TextArea) -> bool {
        let Some(text) = self.pending_draft_prefill.take() else {
            return false;
        };
        if !textarea.text().trim().is_empty() {
            return false;
        }
        textarea.set_text(&text);
        textarea.set_cursor(text.len());
        self.sync_composer_after_edit(textarea);
        self.dirty = true;
        true
    }

    /// Relinquish prior text-submission ownership on any draft replacement,
    /// including history recall/clear paths that intentionally preserve menus.
    pub(crate) fn note_composer_edit(&mut self) {
        self.recovery.note_edit();
    }

    /// TextArea input also handles navigation/no-op keys. Compare only while
    /// a text receipt is pending, so cursor motion cannot take draft ownership.
    pub(crate) fn input_composer_key(&mut self, textarea: &mut TextArea, key: KeyEvent) {
        let before = self
            .recovery
            .has_pending_text_restore()
            .then(|| textarea.text().to_string());
        textarea.input(key);
        if before.as_deref() == Some(textarea.text()) {
            self.update_command_menu_at_cursor(textarea.text(), textarea.cursor());
        } else {
            self.sync_composer_after_edit(textarea);
        }
    }

    /// Refresh menus + chip sync after any composer edit that may have
    /// added/removed atomic chip elements. A draft whose FIRST buffer unit is
    /// a chip element has no typable prefix: the `/`-slash and `!`-shell menu
    /// derivation must not read the chip's buffer text (`[Image #1]`, or a
    /// pasted body starting with `/`) as user typing — menus close instead.
    pub fn sync_composer_after_edit(&mut self, textarea: &TextArea) {
        self.close_history_if_edited(textarea);
        self.note_composer_edit();
        self.sync_image_chips(textarea);
        let starts_with_element = textarea
            .elements()
            .first()
            .is_some_and(|e| e.range.start == 0);
        if starts_with_element {
            self.menu = None;
            self.command_token_range = None;
            self.command_menu_inline = false;
            self.shell_menu = None;
            self.shell_mode = false;
            self.dirty = true;
        } else {
            self.update_command_menu_at_cursor(textarea.text(), textarea.cursor());
        }
    }

    /// `!` shell input mode is active (draft starts with `!`).
    pub fn shell_mode(&self) -> bool {
        self.shell_mode
    }

    /// test hook — inject a `PATH` fixture (never mutate the process env).
    pub fn set_path_env(&mut self, path: Option<String>) {
        self.path_env = path;
    }

    /// whether the shell completion menu is open.
    pub fn shell_menu_open(&self) -> bool {
        self.shell_menu.is_some()
    }

    /// move the shell menu selection (wrap-around, highlight only).
    pub fn shell_menu_move(&mut self, delta: isize) {
        if let Some(menu) = &mut self.shell_menu {
            menu.move_selection(delta);
            self.command_menu_focused = true;
        }
    }

    /// Rows the open shell menu occupies (0 when closed).
    pub fn shell_menu_rows(&self) -> usize {
        self.shell_menu.as_ref().map(|m| m.rows()).unwrap_or(0)
    }

    /// the shell completion menu lines (same visual language as the
    /// slash menu; directory candidates carry their trailing `/`).
    /// selection-following window + whole-row selection fill.
    pub fn shell_menu_lines(&self, max_rows: usize) -> Vec<Line<'static>> {
        self.shell_menu_lines_width(usize::MAX, max_rows)
    }

    /// Width-aware form: candidate and hint form two blank-separated columns;
    /// the selected row is filled to the full menu width. `usize::MAX` keeps
    /// natural widths for tests/measurement.
    pub fn shell_menu_lines_width(&self, width: usize, max_rows: usize) -> Vec<Line<'static>> {
        let Some(menu) = &self.shell_menu else {
            return Vec::new();
        };
        let filtered = menu.filtered();
        if filtered.is_empty() {
            return vec![Line::from(Span::styled(
                tr(k::MENU_NO_MATCH),
                crate::theme::muted(),
            ))];
        }
        let hint_for = |kind: ShellCandidateKind| match kind {
            ShellCandidateKind::Command => tr(k::SHELL_HINT_COMMAND),
            ShellCandidateKind::Dir => tr(k::SHELL_HINT_DIR),
            ShellCandidateKind::File => tr(k::SHELL_HINT_FILE),
        };
        let bounded = width != usize::MAX;
        let candidate_max = filtered
            .iter()
            .map(|(candidate, _)| crate::selection::display_width(&candidate.text))
            .max()
            .unwrap_or(0);
        let hint_max = filtered
            .iter()
            .map(|(candidate, _)| crate::selection::display_width(hint_for(candidate.kind)))
            .max()
            .unwrap_or(0);
        let available = width.saturating_sub(crate::selection::MARKER_GUTTER);
        // Keep the candidate readable first; the kind hint is metadata and is
        // dropped on narrow menus rather than cutting the candidate in half.
        let hint_kept =
            !bounded || (hint_max > 0 && available >= 4 + crate::selection::COLUMN_GAP + hint_max);
        let candidate_w = if bounded {
            available
                .saturating_sub(if hint_kept {
                    hint_max + crate::selection::COLUMN_GAP
                } else {
                    0
                })
                .max(1)
        } else {
            candidate_max
        };
        let (start, end) = menu_window(filtered.len(), menu.selected, max_rows);
        let mut out = Vec::new();
        for (idx, (candidate, indices)) in filtered.iter().enumerate().skip(start).take(end - start)
        {
            let selected = idx == menu.selected;
            let base = Style::default().fg(if selected {
                crate::theme::palette().accent_info
            } else {
                crate::theme::palette().text_secondary
            });
            let hit = Style::default()
                .fg(crate::theme::palette().accent_info)
                .add_modifier(Modifier::BOLD);
            let mut spans = vec![Span::styled(
                crate::selection::marker(selected, crate::theme::glyph(|g| &g.selection_bar)),
                base,
            )];
            if bounded && crate::selection::display_width(&candidate.text) > candidate_w {
                spans.push(Span::styled(
                    crate::selection::pad_cell(&candidate.text, candidate_w),
                    base,
                ));
            } else {
                spans.extend(highlight_spans(
                    &candidate.text,
                    indices.as_deref(),
                    base,
                    hit,
                ));
                if bounded {
                    let used = crate::selection::display_width(&candidate.text);
                    if used < candidate_w {
                        spans.push(Span::styled(" ".repeat(candidate_w - used), base));
                    }
                }
            }
            if hint_kept {
                let gap = if candidate_w > 0 {
                    crate::selection::COLUMN_GAP
                } else {
                    0
                };
                spans.push(Span::styled(" ".repeat(gap), base));
                spans.push(Span::styled(
                    hint_for(candidate.kind),
                    crate::theme::muted(),
                ));
            }
            let line = Line::from(spans);
            out.push(if selected {
                crate::selection::selected(line, width)
            } else {
                line
            });
        }
        out
    }

    /// visible shell-mode indicator (rendered above the input in both
    /// screen modes while the draft starts with `!`).
    pub fn shell_indicator_line(&self) -> Option<Line<'static>> {
        self.shell_mode.then(|| {
            let text = tr(k::KEYS_SHELL_INDICATOR);
            Line::from(Span::styled(
                text,
                Style::default().fg(crate::theme::palette().accent_success),
            ))
        })
    }

    pub fn update_file_reference(&mut self, textarea: &TextArea) -> Option<TuiAction> {
        // A queue edit must not open the `@` popup or emit file queries.
        if self.queue_editing.is_some() {
            self.file_references.clear();
            return None;
        }
        let mut action = self.file_references.update(textarea)?;
        action.session_id = self.session_id.clone();
        Some(action)
    }

    pub fn file_reference_open(&self) -> bool {
        self.file_references.is_open()
    }

    /// Rows of whichever completion menu is live. A cursor-active `@` token
    /// has priority over the draft-prefix slash/shell menus. `max_rows` is
    /// the render cap the window must respect.
    pub fn completion_menu_rows(&self, max_rows: usize) -> usize {
        if self.file_references.is_open() {
            self.file_references.render_lines(max_rows).len()
        } else {
            self.command_menu_rows()
                .max(self.shell_menu_rows())
                .min(max_rows)
        }
    }

    /// Lines of whichever completion menu is live. `max_rows` bounds the
    /// rendered window (the window follows the selection) and every
    /// row is clipped to `width` with a `…` marker — never a hard cut
    /// mid-description (20261101T071556; same policy as tool
    /// titles).
    pub fn completion_menu_lines(&self, width: usize, max_rows: usize) -> Vec<Line<'static>> {
        let lines = if self.file_references.is_open() {
            self.file_references.render_lines_width(max_rows, width)
        } else if self.shell_menu.is_some() {
            self.shell_menu_lines_width(width, max_rows)
        } else {
            self.command_menu_lines_width(width, max_rows)
        };
        lines
            .into_iter()
            .map(|line| crate::tui::widgets::truncate_line(line, width))
            .collect()
    }

    /// Rows the open command menu occupies (0 when closed).
    pub fn command_menu_rows(&self) -> usize {
        self.menu.as_ref().map(|m| m.rows()).unwrap_or(0)
    }

    /// The completion-menu lines (filtered, selection marked, hint included).
    /// `max_rows` bounds the rendered window and the window
    /// FOLLOWS the selection — a >8 candidate list no longer silently clips
    /// rows past the selection nor moves the highlight off-screen; the
    /// selected row carries the whole-row focus fill (spec §3i).
    pub fn command_menu_lines(&self, max_rows: usize) -> Vec<Line<'static>> {
        self.command_menu_lines_width(usize::MAX, max_rows)
    }

    /// Width-aware form of [`Self::command_menu_lines`]. The command name and
    /// its description are two stable columns separated by blanks (no `·`);
    /// the name column is aligned across the whole filtered list, so scrolling
    /// the window never shifts it. The selected row is filled edge to edge and
    /// keeps the fuzzy-hit foreground emphasis.
    pub fn command_menu_lines_width(&self, width: usize, max_rows: usize) -> Vec<Line<'static>> {
        let Some(menu) = &self.menu else {
            return Vec::new();
        };
        let filtered = menu.filtered();
        if filtered.is_empty() {
            return vec![Line::from(Span::styled(
                tr(k::MENU_NO_COMMAND),
                crate::theme::muted(),
            ))];
        }
        let bounded = width != usize::MAX;
        let name_max = filtered
            .iter()
            .map(|(entry, _)| 1 + crate::selection::display_width(&entry.name))
            .max()
            .unwrap_or(0);
        let has_desc = filtered
            .iter()
            .any(|(entry, _)| !entry.description.is_empty());
        let available = width.saturating_sub(crate::selection::MARKER_GUTTER);
        let desc_min = 4usize;
        let name_w = if bounded {
            let reserve = if has_desc {
                crate::selection::COLUMN_GAP + desc_min
            } else {
                0
            };
            name_max.min(available.saturating_sub(reserve)).max(1)
        } else {
            name_max
        };
        let desc_w = if bounded {
            available
                .saturating_sub(name_w)
                .saturating_sub(crate::selection::COLUMN_GAP)
        } else {
            usize::MAX
        };
        let (start, end) = menu_window(filtered.len(), menu.selected, max_rows);
        let mut out = Vec::new();
        for (idx, (entry, indices)) in filtered.iter().enumerate().skip(start).take(end - start) {
            let selected = idx == menu.selected;
            let base = Style::default().fg(if selected {
                crate::theme::palette().accent_info
            } else {
                crate::theme::palette().text_secondary
            });
            let hit = Style::default()
                .fg(crate::theme::palette().accent_info)
                .add_modifier(Modifier::BOLD);
            let name_text = format!("/{}", entry.name);
            let mut spans = vec![Span::styled(
                crate::selection::marker(selected, crate::theme::glyph(|g| &g.selection_bar)),
                base,
            )];
            if crate::selection::display_width(&name_text) > name_w {
                spans.push(Span::styled(
                    crate::selection::pad_cell(&name_text, name_w),
                    base,
                ));
            } else {
                spans.push(Span::styled("/", base));
                spans.extend(highlight_spans(&entry.name, indices.as_deref(), base, hit));
                let used = crate::selection::display_width(&name_text);
                if used < name_w {
                    spans.push(Span::styled(" ".repeat(name_w - used), base));
                }
            }
            if has_desc && desc_w >= 2 && !entry.description.is_empty() {
                spans.push(Span::styled(" ".repeat(crate::selection::COLUMN_GAP), base));
                let description = if bounded {
                    crate::selection::truncate(&entry.description, desc_w)
                } else {
                    entry.description.clone()
                };
                spans.push(Span::styled(description, crate::theme::muted()));
            }
            let line = Line::from(spans);
            out.push(if selected {
                crate::selection::selected(line, width)
            } else {
                line
            });
        }
        out
    }

    /// Whether the completion menu is currently open.
    pub fn menu_open(&self) -> bool {
        self.menu.is_some()
    }

    /// Move the menu selection (Up = -1, Down = +1), wrapping around. Arrow
    /// navigation only moves the highlight — it never edits the input text.
    pub fn menu_move(&mut self, delta: isize) {
        if let Some(menu) = &mut self.menu {
            menu.move_selection(delta);
            self.command_menu_focused = true;
        }
    }

    /// The selected command's full line (test/autocomplete surface).
    pub fn menu_selected_line(&self) -> Option<String> {
        self.menu.as_ref().and_then(|m| m.selected_line())
    }


    /// Whether the input lock is held AND still alive (a local latch whose
    /// deadline has passed is treated as released — lazy self-heal; host
    /// locks carry no deadline).
    pub fn input_lock_alive(&self) -> bool {
        match &self.input_lock {
            Some(state) => state
                .deadline
                .map_or(true, |deadline| deadline > Instant::now()),
            None => false,
        }
    }

    /// Arm the lock. `request_id` from the `input_lock` control = host lock
    /// (no deadline); `None` = local latch with a self-heal deadline (closes
    /// the action→host→control round-trip window after a fork/rewind emit —
    /// scripted input included, per the 's determinism ruling).
    pub fn arm_input_lock(&mut self, request_id: Option<String>, deadline_ms: Option<u64>) {
        let deadline = deadline_ms.map(|ms| Instant::now() + Duration::from_millis(ms));
        // A host lock supersedes a local latch; re-arming the same host lock
        // is a no-op (idempotent control replays must not resurrect an
        // already-unlocked transition's lock). A held HOST lock can never be
        // downgraded by a local latch (fork/rewind emit sites arm with
        // request_id=None): that would erase the host identity, defeat the
        // release id-discipline, and self-heal a freeze the host still owns.
        if let Some(state) = &self.input_lock {
            if state.request_id.is_some() {
                return;
            }
            if state.request_id == request_id {
                return;
            }
        }
        self.caret_revision = self.caret_revision.wrapping_add(1);
        self.input_lock = Some(InputLockState {
            request_id,
            deadline,
        });
    }

    /// Release per the request-ID discipline: a host lock only yields to its
    /// own id (or a natural control); a local latch yields to any unlock.
    /// Returns true when a lock was actually released.
    pub fn release_input_lock(&mut self, request_id: Option<&str>) -> bool {
        let Some(state) = &self.input_lock else {
            return false;
        };
        let released = match (&state.request_id, request_id) {
            // Local latch: any host unlock releases it (the host is telling
            // us no transition will happen — admission rejection path).
            (None, _) => true,
            // Host lock: only the matching id. A payload MISSING the id
            // fails closed — natural controls all call `clear_input_lock()`
            // directly, so the only `None` reaching here is a malformed
            // unlock (dto contract: released ONLY by the id that opened it).
            (Some(_), Some(id)) => state.request_id.as_deref() == Some(id),
            (Some(_), None) => false,
        };
        if released {
            self.clear_input_lock();
        }
        released
    }

    /// Unconditional clear (natural controls + deadline expiry). Arms the
    /// pending-ownership composer flush so buffered `/new`-style keys land in
    /// the settled session's composer.
    pub fn clear_input_lock(&mut self) {
        let had_lock = self.input_lock.is_some();
        self.input_lock = None;
        if had_lock {
            if let Some(pending) = &mut self.pending_input_ownership {
                pending.flush_on_unlock = true;
                pending.state = PendingInputState::ReturnToComposer;
            }
        }
        self.dirty = true;
    }

    /// Visible feedback for a submit-class Enter while locked. The draft is
    /// intentionally KEPT (fix: a toast alone cannot repair a cleared
    /// draft — this guard runs before the clear). Re-armed on every blocked
    /// attempt: the transient-hint contract clears on typing, so the
    /// feedback must survive that by re-arming.
    pub(crate) fn set_input_lock_hint(&mut self) {
        self.command_hint = Some(CommandHint::new(tr(k::INPUT_LOCKED), HintOutcome::Warning));
        self.dirty = true;
    }

    /// arm pending input ownership after Enter on a
    /// `takesOverInput` command. The command NAME lookup rides the registry
    /// view the host already pushed (`commands` control) — Rust holds
    /// no command-name subset; commands without the DTO field (official or
    /// unknown) behave exactly as before.
    pub fn arm_pending_input_ownership_if_takes_over(&mut self, line: &str) {
        let Some(name) = line
            .strip_prefix('/')
            .map(|l| l.split(' ').next().unwrap_or("").trim_end())
            .filter(|name| !name.is_empty())
        else {
            return;
        };
        let takes_over = self
            .commands
            .iter()
            .any(|cmd| cmd.name == name && cmd.takes_over_input);
        if !takes_over {
            return;
        }
        self.arm_pending_input_ownership();
        if matches!(name, "resume" | "sessions") && self.pending_ownership_alive() {
            self.resume_loading = Some((
                CommandHint::new(tr(k::RESUME_LOADING), HintOutcome::Neutral),
                Instant::now(),
            ));
            self.dirty = true;
        }
    }

    /// arm pending input ownership (called once the command is
    /// known to take over input). Skipped when some modal already owns the
    /// keyboard (no ownership transfer is in flight then).
    fn arm_pending_input_ownership(&mut self) {
        if self.pending_input_ownership.is_some() || !composer_owns_text_input(self) {
            return;
        }
        self.pending_input_ownership = Some(PendingInputOwnership {
            session_id: self.session_id.clone(),
            generation: self.generation,
            keys: Vec::new(),
            // Backstop only (real-machine PTY: the host's async
            // /resume candidate gather over persistence+sqlite takes SECONDS,
            // so no fixed window can outlive every real owner arrival). The
            // actual terminators are event-driven: the owning picker control
            // (flush to search / composer), `input_lock` (hold until
            // unlock), or any `command_result` (the command settled — no
            // owning surface is coming; return the keys). Zero-loss is
            // deadline-independent: expiry just returns the buffer verbatim
            // to the composer.
            deadline: Instant::now() + PENDING_OWNERSHIP_BACKSTOP,
            flush_on_unlock: false,
            state: PendingInputState::AwaitingOwner,
        });
        self.dirty = true;
    }

    pub(crate) fn pending_ownership_alive(&self) -> bool {
        match &self.pending_input_ownership {
            Some(pending) => {
                pending.state == PendingInputState::AwaitingOwner
                    && pending.deadline > Instant::now()
            }
            None => false,
        }
    }

    /// Test hook: shrink the backstop deadline of an armed pending so the
    /// expiry path is testable without multi-second sleeps.
    #[doc(hidden)]
    pub fn pending_input_ownership_for_tests(&mut self) -> Option<&mut PendingInputOwnership> {
        self.pending_input_ownership.as_mut()
    }

    /// Buffer an entire key event, including editing/navigation controls. The
    /// The exact event sequence is replayed to the composer on
    /// cancellation/reject or applied to the resume search editor.
    pub fn buffer_pending_key(&mut self, key: &KeyEvent) {
        if let Some(pending) = &mut self.pending_input_ownership {
            pending.keys.push(*key);
            self.dirty = true;
        }
    }

    /// Buffer a bracketed paste (same window; the paste is text like any
    /// other key — it must not land in the composer mid-ownership-transfer).
    pub fn buffer_pending_str(&mut self, text: &str) {
        if let Some(pending) = &mut self.pending_input_ownership {
            for c in text.chars() {
                pending
                    .keys
                    .push(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
            }
            self.dirty = true;
        }
    }

    /// Resolve the pending buffer verbatim back to the composer (other
    /// modal-opening control arrived, or deadline expired with no owner).
    pub(crate) fn resolve_pending_to_composer(&mut self) {
        if self.resume_loading.take().is_some() {
            self.dirty = true;
        }
        if let Some(pending) = &mut self.pending_input_ownership {
            pending.flush_on_unlock = false;
            pending.state = PendingInputState::ReturnToComposer;
            pending.deadline = Instant::now(); // expired → frame-top flush
        }
    }

    /// Outbox drain: buffered query for the freshly opened resume picker
    /// (same pattern as `take_pending_resume_search` — `apply()` has no
    /// action outlet, so the frame loop emits the search).
    pub fn take_pending_picker_query(&mut self) -> Option<String> {
        self.pending_picker_query.take()
    }

    /// Frame-top consumption of a resolved pending buffer (runs AFTER
    /// `consume_switch_draft_restore`, so a session switch's authoritative
    /// draft swap wins and the buffer then lands in the settled session's
    /// composer — `/new` typed text survives the switch). Deadline expiry is
    /// evaluated here: with no control at all (host dead / command rejected)
    /// the keys return to the composer — zero swallow either way.
    pub fn consume_pending_input_ownership(&mut self, textarea: &mut TextArea) -> bool {
        // replaying another surface's typed keys into a
        // live queue edit would write them into the queued row. Defer until the
        // edit ends; the ownership window keeps its own deadline/backstop.
        if self.queue_editing.is_some() {
            return false;
        }
        if self.pending_picker_query.is_some() {
            return false; // owned by the resume-picker flush path instead
        }
        let Some(pending) = &mut self.pending_input_ownership else {
            return false;
        };
        // 修正：锁仍存活（flush_on_unlock 已由
        // input_lock 采纳）时 backstop 死限失效——否则慢转型（resume 收集
        // 以秒计）中 deadline 到点会把缓冲 flush 进仍被冻结的旧会话
        // composer，随后 session_reset 的权威草稿覆盖将其销毁。只有无锁
        // 的纯 pending 才受 5s backstop 约束。
        let due = pending.deadline <= Instant::now() && !pending.flush_on_unlock;
        let unlocked_flush = pending.flush_on_unlock && self.input_lock.is_none();
        if !(due || unlocked_flush) {
            return false;
        }
        let Some(pending) = self.pending_input_ownership.take() else {
            return false;
        };
        if pending.keys.is_empty() {
            return false;
        }
        // Replay the exact editing sequence. This intentionally does not call
        // `handle_key`: a post-command Enter is an input event to preserve,
        // not a second command dispatch while the original command is still
        // settling. TextArea owns its local editing semantics for all keys.
        for key in pending.keys {
            self.input_composer_key(textarea, key);
        }
        self.dirty = true;
        true
    }

    /// slash 补全 ghost：菜单选中行命令名去掉已输入前缀的灰色余段
    /// （Grok slash/mod.rs:145-179 inline_ghost_from_selected_command 同式）。
    /// `input` 为当前草稿全文：命令 token 尚未闭合（`/` 后无空格）才出
    /// ghost（Grok cursor_in_command + !command_recognized 同门）。余段渲染
    /// 在光标处，Tab 采纳即既有菜单补全 —— ghost 只是可见把手。
    pub fn slash_ghost(&self, input: &str) -> Option<String> {
        let menu = self.menu.as_ref()?;
        // `$` inserts `/name`; showing the `$name` remainder would be a lie.
        if menu.sigil != '/' || self.queue_editing.is_some() || input.contains(' ') {
            return None;
        }
        let filtered = menu.filtered();
        let (entry, _) = filtered.get(menu.selected)?;
        let name = entry.name.as_str();
        let query = menu.filter.to_lowercase();
        if query.is_empty() || !name.to_lowercase().starts_with(&query) {
            return None;
        }
        let rest = name.get(menu.filter.len()..)?;
        (!rest.is_empty()).then(|| rest.to_string())
    }

    pub(crate) fn capture_editor_draft(&self, textarea: &TextArea) -> DraftStash {
        DraftStash {
            text: textarea.text().to_string(),
            references: self.capture_references(textarea),
            chips: self
                .image_chips
                .iter()
                .filter_map(|chip| {
                    let element = textarea
                        .elements()
                        .iter()
                        .find(|element| element.id == chip.element_id)?;
                    Some((element.range.clone(), chip.clone()))
                })
                .collect(),
            paste_ranges: textarea
                .elements()
                .iter()
                .filter(|element| element.kind == KIND_PASTE)
                .map(|element| element.range.clone())
                .collect(),
            cursor: textarea.cursor(),
        }
    }

    /// DraftStash 落地到 composer：set_text 后按占位符原位重建 chip element
    /// （与 `consume_draft_restore` 同款），光标钳到文本长度内。
    pub(crate) fn apply_draft_stash(&mut self, textarea: &mut TextArea, stash: DraftStash) {
        textarea.set_text(&stash.text);
        // chip element 重建：set_text 后 buffer 是纯文本占位符，原位升级为
        // atomic element。回装前 `sync_image_chips` 已把失element的 chip 从
        // 活动列表剪除，这里 push 不会重复。
        self.image_chips.clear();
        let mut max_display = 0;
        for (range, mut chip) in stash.chips {
            let text = &stash.text[range.clone()];
            chip.element_id = textarea.replace_range_with_element(
                range,
                text,
                KIND_IMAGE,
                Some(image_chip_display(chip.display_number)),
            );
            max_display = max_display.max(chip.display_number);
            self.image_chips.push(chip);
        }
        self.image_counter = max_display;
        for range in stash.paste_ranges {
            let text = &stash.text[range.clone()];
            textarea.replace_range_with_element(
                range,
                text,
                KIND_PASTE,
                Some(paste::folded_paste_display(text)),
            );
        }
        self.restore_references(textarea, stash.references);
        textarea.set_cursor(stash.cursor.min(textarea.text().len()));
        self.sync_composer_after_edit(textarea);
    }

    /// grok Ctrl+M multiline input mode (off = Enter sends / Shift+Enter
    /// newline; on = Enter newline / Shift+Enter sends).
    pub fn multiline_mode(&self) -> bool {
        self.multiline
    }

    pub(super) fn fold_prompt_history(&mut self, ev: &PresentationEvent) {
        if !matches!(
            ev.kind.as_str(),
            kind::USER_MESSAGE | kind::SHELL_PROMPT | "dsh-build/shell"
        ) || ev
            .session_id
            .as_ref()
            .is_some_and(|id| self.session_id.as_ref() != Some(id))
            || self.applied_seq().is_some_and(|seq| ev.seq <= seq)
        {
            return;
        }
        match ev.kind.as_str() {
            kind::USER_MESSAGE if !ev.is_surface_replace() => {
                if let Some(text) = Self::history_message_text(ev) {
                    self.append_prompt_history(text.trim(), None);
                }
            }
            kind::SHELL_PROMPT
                if ev
                    .payload
                    .pointer("/source/kind")
                    .and_then(|kind| kind.as_str())
                    == Some("user") =>
            {
                if let Some(command) = ev.payload.get("args").and_then(|args| args.as_str())
                    && !command.trim().is_empty()
                {
                    self.append_prompt_history(&format!("!{command}"), None);
                }
            }
            "dsh-build/shell" => {
                if let Some(shell) = crate::blocks::ShellBlock::from_event_payload(&ev.payload)
                    && !shell.command.trim().is_empty()
                {
                    self.append_prompt_history(
                        &format!("!{}", shell.command),
                        Some(&shell.execution_id),
                    );
                }
            }
            _ => {}
        }
    }

    fn history_message_text(ev: &PresentationEvent) -> Option<String> {
        let message = ev.payload.get("raw").unwrap_or(&ev.payload);
        if message
            .get("source")
            .is_some_and(|source| source.get("kind").and_then(|kind| kind.as_str()) != Some("user"))
        {
            return None;
        }
        let content = message.get("content")?;
        if let Some(blocks) = content.as_array() {
            Some(
                blocks
                    .iter()
                    .filter(|block| {
                        block.get("type").and_then(|kind| kind.as_str()) == Some("text")
                    })
                    .filter_map(|block| block.get("text").and_then(|text| text.as_str()))
                    .collect(),
            )
        } else {
            content.as_str().map(str::to_owned)
        }
    }

    fn append_prompt_history(&mut self, text: &str, execution_id: Option<&str>) {
        if text.is_empty() {
            return;
        }
        let already_seen = match execution_id {
            Some(id) => !self.shell_history_ids.insert(id.to_owned()),
            None => self.prompt_history.last().is_some_and(|last| last == text),
        };
        if already_seen {
            return;
        }
        if self.prompt_history.len() == PROMPT_HISTORY_CAP {
            self.prompt_history.remove(0);
            if let Some(position) = &mut self.history_browse {
                *position = position.saturating_sub(1);
            }
        }
        self.prompt_history.push(text.to_owned());
    }

    /// Recent prompt texts, newest last (↑ history browse source).
    pub fn prompt_history(&self) -> &[String] {
        &self.prompt_history
    }

    /// whether the ↑ history browse is active.
    pub fn history_browsing(&self) -> bool {
        self.history_browse.is_some()
    }

    /// step the browse position by `delta` (1 = older, +1 = newer).
    /// Returns the recalled text to fill the composer; `None` (newer end
    /// pressed again) closes the browse and restores the pre-browse draft
    /// (empty, grok close_history_restoring_saved).
    pub fn history_step(&mut self, delta: isize) -> Option<String> {
        let len = self.prompt_history.len();
        let pos = self.history_browse?;
        if delta < 0 && pos > 0 {
            self.history_browse = Some(pos - 1);
        } else if delta > 0 && pos + 1 < len {
            self.history_browse = Some(pos + 1);
        } else if delta > 0 {
            self.history_browse = None;
            return None;
        }
        self.prompt_history.get(self.history_browse?).cloned()
    }

    /// start browsing at the newest history entry (no-op when empty).
    pub fn history_open_newest(&mut self) -> Option<String> {
        let len = self.prompt_history.len();
        if len == 0 {
            return None;
        }
        self.history_browse = Some(len - 1);
        self.prompt_history.last().cloned()
    }

    pub(crate) fn close_history_if_edited(&mut self, textarea: &TextArea) {
        if self
            .history_browse
            .and_then(|position| self.prompt_history.get(position))
            .is_some_and(|recalled| recalled != textarea.text())
        {
            self.history_close();
        }
    }

    /// End the current history browse.
    pub fn history_close(&mut self) {
        self.history_browse = None;
    }

    /// record a slash-command execution into the MRU (most recent first,
    /// consecutive duplicates refresh the position, cap 20).
    pub fn record_command_mru(&mut self, name: &str) {
        if name.is_empty() {
            return;
        }
        if let Some(pos) = self.command_mru.iter().position(|m| m == name) {
            self.command_mru.remove(pos);
        }
        self.command_mru.insert(0, name.to_string());
        if self.command_mru.len() > 20 {
            self.command_mru.pop();
        }
        if let Some(menu) = &mut self.menu {
            menu.mru = self.command_mru.clone();
        }
    }

    /// current slash-command MRU (most recent first), for tests.
    pub fn command_mru(&self) -> &[String] {
        &self.command_mru
    }
}
