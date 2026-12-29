//! composer 侧的草稿恢复：text submit restore、统一 `draft_restore` 队列、
//! 会话草稿 stash / 换装捕获与消费。这里只做 composer 重建；提交动作与
//! 回执排入队列由父模块负责。

use super::*;

/// Composer text for a chip-only restore: the original prose was already
/// delivered with a degraded text submit, so only the unsent images' anchors
/// may come back. The legacy restore path upgrades exactly these occurrences
/// into chip elements; the user's new draft, if any, still wins in
/// `consume_draft_restore`.
pub(super) fn chip_placeholders(chips: &[ImageChip]) -> String {
    chips
        .iter()
        .map(|chip| format!("[Image #{}]", chip.display_number))
        .collect::<Vec<_>>()
        .join(" ")
}

impl TimelineModel {
    /// Restore only the empty composer still owned by this exact submission.
    /// Later typing (including whitespace or a subsequent submit/clear) wins
    /// while the submission's editor context is still current. A copy that
    /// predates a session round-trip uses the empty-composer guard only (the
    /// global revision no longer describes that editor context). The original
    /// remains in prompt history for explicit editable recovery.
    pub fn consume_text_submit_restore(&mut self, textarea: &mut TextArea) -> bool {
        if self.recovery.text_submit_restore.is_empty()
            || self.input_lock_alive()
            || self.resume_target.is_some()
        {
            return false;
        }
        // a live queue edit owns the composer. Do not
        // restore an unrelated submit draft into it — the next frame would
        // write that draft into the real queue row. The copy stays queued and
        // lands after the edit ends.
        if self.queue_editing.is_some() {
            return false;
        }
        // Entries owned by another session stay queued for the switch back;
        // they must never settle into (or be discarded from) this composer.
        let Some(position) = self
            .recovery
            .text_submit_restore
            .iter()
            .position(|pending| {
                self.restore_owner_is_current(
                    pending.session_id.as_deref(),
                    pending.instance.as_deref(),
                )
            })
        else {
            return false;
        };
        if !self.recovery.text_submit_restore[position]
            .references
            .is_empty()
            && !textarea.text().is_empty()
        {
            return false;
        }
        let pending = self.recovery.text_submit_restore.remove(position);
        let same_editor_context = pending.session_id.as_deref() == self.session_id.as_deref()
            && pending.session_epoch == self.recovery.session_epoch;
        if (pending.references.is_empty()
            && same_editor_context
            && self.recovery.draft_edit_revision != pending.draft_revision)
            || !textarea.text().is_empty()
            || !self.image_chips.is_empty()
        {
            let failure = pending.failure_hint.unwrap_or_default();
            let kept = tr(k::SUBMIT_NEW_DRAFT_KEPT);
            self.command_hint = Some(CommandHint::new(
                format!("{kept} · {failure}"),
                HintOutcome::Warning,
            ));
            self.dirty = true;
            return false;
        }
        textarea.set_text(&pending.text);
        self.restore_references(textarea, pending.references);
        textarea.set_cursor(pending.text.len());
        self.sync_composer_after_edit(textarea);
        if let Some(hint) = pending.failure_hint {
            self.command_hint = Some(CommandHint::new(hint, HintOutcome::Error));
        }
        self.dirty = true;
        true
    }

    /// The exact composer buffer a shell submit leaves behind for its
    /// preserved image chips (`[Image #1] [Image #2] `), in insertion order.
    /// Empty means the submit left no chip in the composer.
    fn preserved_chip_baseline(chips: &[ImageChip]) -> String {
        let mut text = String::new();
        for chip in chips {
            text.push_str(&format!("[Image #{}] ", chip.display_number));
        }
        text
    }

    /// Whether the live composer is still the same chip-only leftover the
    /// shell submit deliberately preserved. This is not newer user input, so
    /// the rejected draft may replace it (including its metadata).
    ///
    /// The textarea lives outside the model: a `session_reset` can leave its
    /// chip elements in place while the live `image_chips` metadata is gone
    /// (or belongs to the session being left). The saved chips are the
    /// authority here, so match the element evidence — exact baseline text
    /// plus one KIND_IMAGE element per saved chip at the same placeholder —
    /// instead of requiring the live metadata to still be present.
    fn composer_holds_preserved_chips(&self, textarea: &TextArea, chips: &[ImageChip]) -> bool {
        if chips.is_empty() || textarea.text() != Self::preserved_chip_baseline(chips) {
            return false;
        }
        let image_elements: Vec<_> = textarea
            .elements()
            .iter()
            .filter(|element| element.kind == KIND_IMAGE)
            .collect();
        if image_elements.len() != chips.len() {
            return false;
        }
        let text = textarea.text();
        image_elements.iter().zip(chips).all(|(element, chip)| {
            let placeholder = format!("[Image #{}]", chip.display_number);
            text.get(element.range.clone()) == Some(placeholder.as_str())
        })
    }

    /// 帧循环消费 `draft_restore`，把 text + chips 重建回 composer。submit
    /// 会清空 textarea，所以「空文本 + 无 chips」是提交后基线。
    ///
    /// 三类副本：
    /// - 旧路径（图片 rejected / shell rejected / 会话 stash）：副本按来源
    ///   会话寻址；若用户在 rejected 回执到达前已开始新草稿，丢弃旧副本、
    ///   保留新输入（「旧结果只丢弃并保留输入」）；会话切换后副本留在队列，
    ///   切回来源会话才重建。Shell reject 的副本额外标记
    ///   `preserved_composer_chips`：提交路径刻意留下的同一组 chip 是原草稿
    ///   的残片，不是新输入，整份草稿（含 `!cmd` 前缀与 chip 元数据）重装；
    /// - pre-step 读失败恢复：只应用来源会话匹配的副本；composer 非空时保留
    ///   副本、显示一次等待 notice，清空后按原顺序重建，绝不覆盖新草稿。
    ///
    /// rejected reason 的 notice 已在 apply 时写入 paste_notice。
    /// 返回是否真的重建了。
    pub fn consume_draft_restore(&mut self, textarea: &mut TextArea) -> bool {
        // A transition freeze owns the composer: restoring into it now would
        // put the draft on a surface the switch is about to replace, losing
        // it before the source session can take it back.
        if self.input_lock_alive() || self.resume_target.is_some() {
            return false;
        }
        // keep async draft/recovery copies out of a live
        // queue edit. Restoring here would land text (possibly image chips)
        // that the next frame writes into the queue row, replacing unrelated
        // queued content. The copy stays queued until the edit ends.
        if self.queue_editing.is_some() {
            return false;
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
        let preserved_baseline = restore.preserved_composer_chips
            && self.composer_holds_preserved_chips(textarea, &restore.chips);
        let draft_diverged = if preserved_baseline {
            // The composer still holds exactly the chip leftover this submit
            // preserved: same draft, not newer input.
            false
        } else {
            // Every restore family (text, recovery, chip-only, shell and
            // legacy image reject) treats whitespace/newlines as real new
            // input. Only a genuinely empty buffer (and no chips) is free;
            // `trim()` here used to let shell/legacy restore overwrite a
            // whitespace-only draft.
            !textarea.text().is_empty() || !self.image_chips().is_empty()
        };
        if draft_diverged {
            if restore.recovery || restore.defer_until_empty {
                // A failed pre-step batch / rejected shell submit: never
                // discard the old input and never overwrite the newer draft.
                // Keep it queued until the composer is empty; the notice is
                // refreshed only after the previous one expired (no per-frame
                // spam for recovery; shell relies on its own paste notice).
                if restore.recovery && self.paste_notice_text().is_none() {
                    self.set_paste_notice(tr(k::DRAFT_RECOVERY_WAITING));
                }
                return false;
            }
            // Legacy image-rejection semantics: a newer draft wins and the
            // old copy is discarded (its reason notice was already shown).
            // A degraded chip-only copy suppresses the generic reject notice,
            // so name the loss here instead of letting the unsent images
            // disappear silently.
            if restore.chip_only {
                self.set_paste_notice(tr(k::PASTE_IMAGE_CHIPS_DISCARDED));
            } else if self.paste_notice_text().is_none() {
                // A late image rejection from another session never wrote its
                // reason notice here; the draft is about to be discarded
                // because newer input won, so say that instead of silently
                // losing it.
                self.set_paste_notice(tr(k::PASTE_IMAGE_DRAFT_DISCARDED));
            }
            self.recovery.draft_restore.remove(position);
            return false;
        }
        self.recovery.draft_restore.remove(position);
        let DraftRestore {
            text,
            chips,
            references,
            ..
        } = restore;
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
                    // Legacy best-effort path (image reject / session stash):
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
                name: chip.name.clone(),
            });
            max_display = max_display.max(chip.display_number);
        }
        // 计数器随 submit 归零（per-draft 编号）：恢复后抬到已恢复编号，
        // 避免下一次 paste 的占位符与恢复的 chip 撞号。
        self.image_counter = max_display;
        self.restore_references(textarea, references);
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
        if !textarea.text().trim().is_empty() {
            let draft = self.capture_editor_draft(textarea);
            let revision = self.recovery.draft_edit_revision;
            self.recovery
                .stashed_drafts
                .insert(self.session_id.clone(), (revision, draft));
        }
    }

    pub(crate) fn restore_draft_stash(&mut self, textarea: &mut TextArea) -> bool {
        if !textarea.text().trim().is_empty() || !self.image_chips().is_empty() {
            return false;
        }
        let Some((_, stash)) = self.recovery.stashed_drafts.remove(&self.session_id) else {
            return false;
        };
        self.apply_draft_stash(textarea, stash);
        true
    }

    /// An empty editor can coexist with a draft explicitly stashed by Esc twice.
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
    /// 目时即为「清空」。chips 重建走 `consume_draft_restore` 同款 best-effort
    /// 路径（占位符不在文本里时跳过该 chip）。返回是否真的换装了。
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
