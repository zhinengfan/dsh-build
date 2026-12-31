//! composer 侧的草稿恢复：text submit restore、统一 `draft_restore` 队列、
//! 会话草稿 stash / 换装捕获与消费。这里只做 composer 重建；提交动作与
//! 回执排入队列由父模块负责。

use super::*;

impl DraftStash {
    /// Rebuild by saved byte ranges. Searching for labels would confuse a
    /// literal "[Image #1]" in the prose with the owned element.
    pub(crate) fn mount(&mut self, editor: &mut TextArea) {
        editor.set_text(&self.text);
        for (range, chip) in &mut self.chips {
            chip.element_id = editor.replace_range_with_element(
                range.clone(),
                &self.text[range.clone()],
                KIND_IMAGE,
                Some(image_chip_display(chip.display_number)),
            );
        }
        for range in &self.paste_ranges {
            let text = &self.text[range.clone()];
            editor.replace_range_with_element(
                range.clone(),
                text,
                KIND_PASTE,
                Some(paste::folded_paste_display(text)),
            );
        }
        for (range, chip) in &mut self.references {
            chip.mount(editor, range.clone());
        }
        editor.set_cursor(self.cursor.min(self.text.len()));
        if let Some(range) = &self.selection {
            if self.cursor == range.start {
                editor.set_selection(range.end, range.start);
            } else {
                editor.set_selection(range.start, range.end);
            }
        }
        editor.clear_history();
    }

    /// Save edits within a failed row without reading from the live composer.
    pub(super) fn update(&mut self, editor: &TextArea) {
        let by_id = |id| {
            editor
                .elements()
                .iter()
                .find(|element| element.id == id)
                .map(|e| e.range.clone())
        };
        self.chips.retain_mut(|(range, chip)| {
            if let Some(updated) = by_id(chip.element_id) {
                *range = updated;
                true
            } else {
                false
            }
        });
        self.references.retain_mut(|(range, chip)| {
            if let Some(updated) = by_id(chip.element_id()) {
                *range = updated;
                true
            } else {
                false
            }
        });
        self.paste_ranges = editor
            .elements()
            .iter()
            .filter(|element| element.kind == KIND_PASTE)
            .map(|element| element.range.clone())
            .collect();
        self.text = editor.text().to_owned();
        self.selection = editor.selection_range();
        self.cursor = editor.cursor();
    }
}

impl TimelineModel {
    /// Explicitly move a refused copy. The frame loop only consumes controls
    /// from the host and can never pick a failed operation on the user's behalf.
    fn take_for_edit(&mut self, editor: &mut TextArea, attachments: bool) -> bool {
        if self.input_lock_alive() || self.resume_wait.installing() || self.queue_editing.is_some()
        {
            return false;
        }
        let Some(i) = self.recovery.text_submit_restore.iter().position(|draft| {
            draft.attachments == attachments
                && !matches!(
                    draft.phase,
                    Delivery::Unknown
                        | Delivery::Detached { .. }
                        | Delivery::Shell
                        | Delivery::QueueEdit { .. }
                )
                && self.restore_owner_is_current(
                    draft.session_id.as_deref(),
                    draft.instance.as_deref(),
                )
        }) else {
            return false;
        };
        let pending = &self.recovery.text_submit_restore[i];
        if !attachments
            && editor.text().is_empty()
            && pending.draft_instance == self.draft_instance
            && pending.submitted_at != self.recovery.draft_edit_revision
            && pending.draft.references.is_empty()
        {
            return false;
        }
        if !editor.text().is_empty() || !self.image_chips.is_empty() {
            let draft = &self.recovery.text_submit_restore[i];
            if !draft.attachments {
                self.command_hint = Some(CommandHint::new(
                    format!("{} · Ctrl+L", tr(k::SUBMIT_NEW_DRAFT_KEPT)),
                    HintOutcome::Warning,
                ));
            } else if draft.phase == Delivery::ImagesOnly {
                self.set_paste_notice(tr(k::PASTE_IMAGE_CHIPS_KEPT));
            } else if draft.attachments && self.paste_notice_text().is_none() {
                self.set_paste_notice(tr(k::PASTE_IMAGE_DRAFT_KEPT));
            }
            return false;
        }
        self.move_input_row(i, editor);
        true
    }

    pub(super) fn move_input_row(&mut self, index: usize, editor: &mut TextArea) {
        let draft = self.take_input_row(index).draft;
        self.history_close();
        self.apply_draft_stash(editor, draft);
        self.close_composer_menus();
        self.dirty = true;
    }

    #[doc(hidden)]
    pub fn consume_text_submit_restore(&mut self, editor: &mut TextArea) -> bool {
        self.take_for_edit(editor, false)
    }

    #[doc(hidden)]
    pub fn consume_draft_restore(&mut self, editor: &mut TextArea) -> bool {
        self.take_for_edit(editor, true) || self.consume_host_restore(editor)
    }

    /// Shell keeps its pictures in the composer while executing the text.
    /// A new chip may have the same display number. Only the original bytes
    /// and element ownership constitute the unchanged remainder.
    fn shell_remainder(&self, textarea: &TextArea, draft: &DraftStash) -> bool {
        let images = &draft.chips;
        if images.is_empty() || textarea.elements().len() != images.len() {
            return false;
        }
        let mut offset = 0;
        for ((_, saved), element) in images.iter().zip(textarea.elements()) {
            let token = format!("[Image #{}] ", saved.display_number);
            if element.kind != KIND_IMAGE
                || element.range.start != offset
                || !textarea.text()[offset..].starts_with(&token)
            {
                return false;
            }
            // A switch can clear live chip metadata before restoring the editor.
            if !self.image_chips.is_empty()
                && !self.image_chips.iter().any(|live| {
                    live.element_id == element.id
                        && live.order == saved.order
                        && Arc::ptr_eq(&saved.data_b64, &live.data_b64)
                })
            {
                return false;
            }
            offset += token.len();
        }
        offset == textarea.text().len()
    }

    pub(crate) fn consume_host_restore(&mut self, textarea: &mut TextArea) -> bool {
        if self.input_actions_open() {
            return false;
        }
        // A transition freeze owns the composer: restoring into it now would
        // put the draft on a surface the switch is about to replace, losing
        // it before the source session can take it back.
        if self.input_lock_alive() || self.resume_wait.installing() {
            return false;
        }
        // keep async draft/recovery copies out of a live
        // queue edit. Restoring here would land text (possibly image chips)
        // that the next frame writes into the queue row, replacing unrelated
        // queued content. The copy stays queued until the edit ends.
        if self.queue_editing.is_some() {
            return false;
        }
        if let Some(i) = self.recovery.text_submit_restore.iter().position(|row| {
            row.phase == Delivery::Shell
                && self.restore_owner_is_current(row.session_id.as_deref(), row.instance.as_deref())
        }) {
            let row = &self.recovery.text_submit_restore[i];
            if (textarea.text().is_empty() && self.image_chips.is_empty())
                || self.shell_remainder(textarea, &row.draft)
            {
                self.move_input_row(i, textarea);
                return true;
            }
        }
        // Only entries owned by the current session (or the legacy
        // unaddressed family) are eligible. A recovery entry addressed to a
        // session the user switched away from stays queued and is applied if
        // they switch back; it never leaks into the new composer.
        let Some(position) = self.recovery.draft_restore.iter().position(|draft| {
            self.restore_owner_is_current(draft.session_id.as_deref(), draft.instance.as_deref())
        }) else {
            return false;
        };
        let restore = self.recovery.draft_restore[position].clone();
        // A diagnostic-only recovery is source-addressed feedback, not a
        // draft. It is consumed only while its source session is current and
        // never touches the composer.
        if restore.recovery && !restore.diagnostics.is_empty() {
            self.recovery.draft_restore.remove(position);
            self.command_hint = Some(CommandHint::new(
                restore.diagnostics.join("；"),
                HintOutcome::Error,
            ));
            self.dirty = true;
            return true;
        }
        // Recovery payloads are validated as a whole before they can touch
        // the composer. An invalid payload is dropped with a visible hint;
        // no chip is silently skipped and no text-only partial is published.
        let recovery_valid = if restore.recovery {
            if let Err(reason) = payload::validate_recovery_restore(&restore) {
                self.recovery.draft_restore.remove(position);
                self.command_hint = Some(CommandHint::new(
                    format!("{}: {reason}", tr(k::DRAFT_RECOVERY_INVALID)),
                    HintOutcome::Error,
                ));
                self.dirty = true;
                return true;
            }
            true
        } else {
            false
        };
        if !textarea.text().is_empty() || !self.image_chips().is_empty() {
            if !restore.recovery {
                // A host suggestion without a submitted original is ephemeral.
                self.recovery.draft_restore.remove(position);
            } else if restore.recovery && self.paste_notice_text().is_none() {
                self.set_paste_notice(tr(k::DRAFT_RECOVERY_WAITING));
            }
            return false;
        }
        self.recovery.draft_restore.remove(position);
        let DraftRestore { text, chips, .. } = restore;
        // set_text 之后 buffer 里是「含字面占位符」的纯文本；把每个 chip 的
        // 占位符 range 原位升级为 atomic element（`replace_range_with_element`
        // 保留 buffer 文本、只重建 element 元数据）——与 paste 路径的
        // `insert_element` 不同，后者会在光标处再插一份占位符造成重复。
        textarea.set_text(&text);
        // The restored draft's chips are exactly `chips`; any preserved
        // leftover metadata is replaced below rather than appended (which
        // would duplicate the same display number).
        self.image_chips.clear();
        let normalized = textarea.text().to_string();
        let mut max_display = 0usize;
        for chip in &chips {
            let placeholder = format!("[Image #{}]", chip.display_number);
            let (start, end) = if recovery_valid {
                let Some(ordinal) = chip.token_ordinal else {
                    textarea.set_text("");
                    self.image_chips.clear();
                    self.command_hint = Some(CommandHint::new(
                        tr(k::DRAFT_RECOVERY_INVALID),
                        HintOutcome::Error,
                    ));
                    self.dirty = true;
                    return true;
                };
                let Some(range) =
                    payload::nth_placeholder_range(&normalized, chip.display_number, ordinal)
                else {
                    textarea.set_text("");
                    self.image_chips.clear();
                    self.command_hint = Some(CommandHint::new(
                        tr(k::DRAFT_RECOVERY_INVALID),
                        HintOutcome::Error,
                    ));
                    self.dirty = true;
                    return true;
                };
                range
            } else {
                let Some(start) = normalized.find(&placeholder) else {
                    // A plain host restore can omit ordinal metadata.
                    // unchanged semantics. Recovery never reaches here with a
                    // missing placeholder (validated above).
                    continue;
                };
                (start, start + placeholder.len())
            };
            let element_id = textarea.replace_range_with_element(
                start..end,
                &placeholder,
                KIND_IMAGE,
                Some(image_chip_display(chip.display_number)),
            );
            self.image_chips.push(ImageChip {
                order: chip.order,
                element_id,
                display_number: chip.display_number,
                token_ordinal: chip.token_ordinal,
                media_type: chip.media_type.clone(),
                data_b64: chip.data_b64.clone(),
                preview: chip.preview.clone(),
                name: chip.name.clone(),
            });
            max_display = max_display.max(chip.display_number);
        }
        // 计数器随 submit 归零（per-draft 编号）：恢复后抬到已恢复编号，
        // 避免下一次 paste 的占位符与恢复的 chip 撞号。
        self.image_counter = max_display;
        self.reference_chips.clear();
        textarea.clear_history();
        if self.paste_notice_text() == Some(tr(k::DRAFT_RECOVERY_WAITING)) {
            self.paste_notice = None;
        }
        self.sync_composer_after_edit(textarea);
        self.dirty = true;
        true
    }

    pub(crate) fn bind_draft_stash(&mut self, child: &str) {
        if let Some(draft) = self.recovery.stashed_drafts.remove(&None) {
            self.recovery
                .stashed_drafts
                .insert(Some(child.into()), draft);
        }
    }

    pub fn has_draft_stash(&self) -> bool {
        self.recovery.stashed_drafts.contains_key(&self.session_id)
    }

    pub(crate) fn stash_draft(&mut self, textarea: &TextArea) {
        let draft = self.capture_editor_draft(textarea);
        let revision = self.recovery.draft_edit_revision;
        self.recovery
            .stashed_drafts
            .insert(self.session_id.clone(), (revision, draft));
    }

    pub(crate) fn restore_draft_stash(&mut self, textarea: &mut TextArea) -> bool {
        let Some((_, stash)) = self.recovery.stashed_drafts.remove(&self.session_id) else {
            return false;
        };
        if !textarea.text().is_empty() || !self.image_chips.is_empty() {
            self.stash_draft(textarea);
        }
        self.history_close();
        self.apply_draft_stash(textarea, stash);
        self.close_composer_menus();
        self.transient_notice = None;
        true
    }

    pub fn capture_session_draft(&mut self, textarea: &TextArea) {
        let Some(session) = self.session_id.clone() else {
            return;
        };
        if textarea.text().is_empty() && self.image_chips.is_empty() {
            return;
        }
        let draft = self.capture_editor_draft(textarea);
        self.recovery.session_drafts.insert(session, draft);
    }

    pub fn capture_session_draft_for_switch(&mut self, textarea: &TextArea) {
        if !textarea.text().is_empty() || !self.image_chips.is_empty() {
            self.capture_session_draft(textarea);
            self.recovery.captured_for_resume = self.session_id.clone();
        }
    }

    /// 帧循环顶部消费 switch 换装（`session_reset(sessionSwitch)`
    /// 落地）。与 `draft_restore` 的 diverged-guard 不同，换装是权威操作：
    /// 旧草稿已在 resume-apply 时归源会话所有，不得泄漏到目标会话 —— 无条
    /// 目时即为「清空」。图片、引用和粘贴块按原编辑器的字节范围重建。
    pub fn consume_switch_draft_restore(&mut self, textarea: &mut TextArea) -> bool {
        // A live queue edit belongs to the current session; a switch restore
        // must not overwrite it mid-edit. `session_reset` clears the edit first,
        // so this is defense-in-depth for a late/malformed switch payload.
        if self.queue_editing.is_some() {
            return false;
        }
        let Some(draft) = self.recovery.switch_draft_restore.take() else {
            return false;
        };
        let stash = match draft {
            SwitchDraft::Hold => None,
            SwitchDraft::Restore => {
                if self.recovery.captured_for_resume.as_ref() == self.session_id.as_ref() {
                    self.recovery.captured_for_resume = None;
                }
                self.recovery.take_session_draft(self.session_id.as_deref())
            }
        };
        self.image_chips.clear();
        if let Some(stash) = stash {
            self.apply_draft_stash(textarea, stash);
        } else {
            textarea.set_text("");
            self.image_counter = 0;
        }
        // A session switch installs a new logical editor context. set_text and
        // element reconstruction are undoable replacements in TextArea; their
        // checkpoints must not resurrect the previous session's draft.
        textarea.clear_history();
        self.sync_composer_after_edit(textarea);
        self.dirty = true;
        true
    }
}
