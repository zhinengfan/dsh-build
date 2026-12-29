//! 提交 / 草稿恢复域：pending 提交副本、rejected 草稿队列与按会话的草稿
//! stash / 换装，连同它们的准入、回执解析与消费行为。
//!
//! 这是 `TimelineModel` 内一个**私有**的凝聚领域，不是新架构层：状态只由本
//! 模块（及私有子模块）修改；其它模块通过小的准入 / 回执 / 消费方法协作。
//! 子模块分工：
//! - [`payload`]：`draft_restore` 控制载荷的解析与整体校验；
//! - [`restore`]：composer 的 text / draft / switch 消费与换装捕获。
//!
//! 这里持有的是 composer 的瞬时副本与恢复队列，不是 Session Log 消息状态。

use super::*;
use std::collections::BTreeSet;
use std::hash::{BuildHasher, Hash, RandomState};
use std::sync::LazyLock;

mod payload;
mod restore;

pub(crate) fn matches_receipt(
    instance: Option<&str>,
    expected_attempt: u32,
    payload: &serde_json::Value,
) -> bool {
    let owner_matches = match instance {
        Some(owner) => payload["instance"].as_str() == Some(owner),
        None => payload.get("instance").is_none(),
    };
    let attempt_matches = match payload.get("attempt") {
        Some(attempt) => attempt.as_u64() == Some(u64::from(expected_attempt)),
        // Only the original, unaddressed in-process controls omit both fields.
        None => instance.is_none() && expected_attempt == crate::dto::INITIAL_ATTEMPT,
    };
    owner_matches && expected_attempt > 0 && attempt_matches
}

/// 图片提交握手中的 composer 草稿副本。`submissionId` 与
/// `TuiAction::submit_with_images` 的 `submission_id` 槽位一致，DSH 侧
/// admission 回执（`image-submit-accepted` / `image-submit-rejected`）用
/// 同值回显，TUI 据此识别「这次 pending 是不是我」。
#[derive(Debug, Clone)]
pub struct PendingImageSubmit {
    references: super::composer_references::SavedReferences,
    pub submission_id: String,
    instance: Option<String>,
    attempt: u32,
    stash_revision: Option<u64>,
    pub raw_text: String,
    pub chips: Vec<ImageChip>,
    /// Authoritative session that owned the composer at submit time. A late
    /// receipt restores into this session only; switching away keeps the copy
    /// alive for the switch back instead of settling it into the new session.
    pub session_id: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct PendingTextSubmit {
    references: super::composer_references::SavedReferences,
    pub(crate) submission_id: String,
    instance: Option<String>,
    attempt: u32,
    stash_revision: Option<u64>,
    pub(crate) text: String,
    /// Empty-composer ownership at submit time; later edits relinquish it.
    pub(crate) draft_revision: u64,
    /// Session (and editor epoch) that owned the composer at submit time.
    /// The receipt's restore copy is addressed to the same owner.
    pub(crate) session_id: Option<String>,
    pub(crate) session_epoch: u64,
    pub(crate) failure_hint: Option<String>,
}

/// 人工 Shell 提交的 pending/recent 副本。`submissionId` 与
/// `TuiAction::shell_execute` 的 `submission_id` 槽位一致。`raw_text` 是
/// 原始的 `!command` 草稿（含 `!` 前缀），`command` 是剥掉 `!` 后的命令
/// （即发送给 TS 的 action payload）。
#[derive(Debug, Clone)]
pub struct PendingShellSubmit {
    pub submission_id: String,
    instance: Option<String>,
    attempt: u32,
    stash_revision: Option<u64>,
    /// 原始 `!command` 草稿（含 `!` 前缀），用于 rejected 后恢复 composer。
    pub raw_text: String,
    /// 剥掉 `!` 后的命令文本（即 `TuiAction.shell_execute` 的 command 字段）。
    pub command: String,
    /// Complete draft image chips as they were submitted. Shell execution
    /// itself never sends images, but a rejected submit must restore the
    /// whole draft (text + chip metadata), not a literal placeholder string.
    pub chips: Vec<ImageChip>,
    /// Authoritative session that owned the composer at submit time.
    pub session_id: Option<String>,
    /// Explicit state: `false` after submit (queued), `true` after
    /// `shell-submit-accepted` receipt. The backup is retained until
    /// success/error/cancelled terminal OR a denied/dropped rejected restore.
    /// `denied`/`dropped` rejected restores always fire before any
    /// success/error/cancelled terminal for that submission, so a single bool
    /// distinguishes "still in queued window" (backup restorable on rejected)
    /// from "accepted" (backup still retained for late denied restore, but
    /// no longer queued — restore semantics are now terminal-driven).
    pub accepted: bool,
    /// background request (`!cmd &`). TS starts it as an official
    /// background job and deliberately does NOT set `activeShell`
    /// (`r2-shell-runtime.test.ts`: background shells are not
    /// foreground-cancellable), so this submission can never own the
    /// foreground gesture even after its `shell-submit-accepted` receipt.
    pub background: bool,
    user_terminal: bool,
}

enum ShellSubmitKind {
    Legacy { background: bool },
    UserTerminal,
}

/// 待重建的 composer 草稿（图片 rejected 与 pre-step 读失败共用）。
#[derive(Debug, Clone)]
pub struct DraftRestore {
    instance: Option<String>,
    references: super::composer_references::SavedReferences,
    pub text: String,
    pub chips: Vec<ImageChip>,
    /// 恢复副本的来源会话。`None` = 没有内嵌来源的旧路径（会话 stash 由
    /// 会话 id 寻址），按当前绑定应用；`Some(id)` = 图片 rejected 与失败批次
    /// 恢复等按来源会话寻址的副本，只在 `id` 仍是当前会话时应用，切走期间
    /// 保留、切回再恢复。
    pub session_id: Option<String>,
    /// 读失败恢复副本：composer 已有新草稿时**不丢弃**，等用户清空输入框
    /// 后按原顺序重建；图片 rejected 等旧路径保持「旧结果只丢弃、保留新
    /// 输入」的既有语义。
    pub recovery: bool,
    /// Recovery payload's explicit claim: how many image blocks the claimed
    /// message carried. `Some(0)` = a true text-only draft (a literal
    /// `[Image #N]` in its text is allowed); `Some(n)` requires exactly n
    /// chips. `None` is malformed for a recovery payload.
    pub recovery_image_count: Option<usize>,
    /// Diagnostic-only recovery result: source-addressed, never an empty text
    /// draft. Consumed as a visible error hint when the source session is
    /// current; it never touches the composer.
    pub diagnostics: Vec<String>,
    /// The submit path deliberately left exactly `chips` in the composer
    /// (shell submit keeps the image attachments for the next prompt). A
    /// composer that still holds only that same chip baseline is the same
    /// draft, not newer user input; anything else wins over the restore.
    pub preserved_composer_chips: bool,
    /// Shell-rejection semantics: a genuinely newer draft is never
    /// overwritten, but the rejected copy is not thrown away either — it waits
    /// until the composer is empty and then restores in arrival order. Image
    /// rejections keep the legacy "newer draft wins, old copy discarded"
    /// behavior instead.
    pub defer_until_empty: bool,
    /// A degraded text submit's chip-only copy: it carries placeholders for
    /// the unsent images, not the already-delivered prose. If a newer user
    /// draft wins at consume time, the discarded chips get one localized
    /// notice instead of disappearing silently.
    pub chip_only: bool,
}

impl Default for DraftRestore {
    fn default() -> Self {
        Self {
            text: String::new(),
            references: Vec::new(),
            chips: Vec::new(),
            session_id: None,
            instance: None,
            recovery: false,
            recovery_image_count: None,
            diagnostics: Vec::new(),
            preserved_composer_chips: false,
            defer_until_empty: false,
            chip_only: false,
        }
    }
}

/// 一个 `TimelineModel` 的提交/草稿恢复状态。九个字段共用同一套来源会话、
/// editor epoch / revision 与消费顺序；字段只在本模块内可写。
#[derive(Default)]
pub(crate) struct SubmissionRecovery {
    /// Text copies belong to pending composer submissions, not message state.
    pending_text_submits: Vec<PendingTextSubmit>,
    text_submit_restore: Vec<PendingTextSubmit>,
    /// 图片提交握手 pending 副本（accepted 前保留，rejected 恢复）。
    /// 按 `submissionId` 多槽 —— FIFO 允许一条 admission 在途时用户再发
    /// 一条含图消息，单槽会覆盖更早的 pending（丢失其 rejected 恢复）。
    pending_image_submits: Vec<PendingImageSubmit>,
    /// 人工 Shell 提交的 pending/recent 多槽。提交时保存 `!command`
    /// 原始草稿；queued 保留；accepted 转入 recent 池（保留到 terminal
    /// outcome）；rejected/denied 从 recent 池恢复。按 `submissionId`
    /// 多槽，FIFO。
    pending_shell_submits: Vec<PendingShellSubmit>,
    /// 被 rejected 后待重建的 composer 草稿（text + chips 元数据副本，
    /// run_tui 在帧循环顶部消费）。与 `pending_image_submits` 一样按回执
    /// 排队（FIFO）：多条 rejected 在同一 ingress drain 内到达时，单槽
    /// `Option` 会让后到者覆盖先到者、丢失一次草稿重建。text / shell /
    /// image 三种提交的 rejected 副本统一走这里，按来源会话寻址。
    draft_restore: Vec<DraftRestore>,
    switch_draft_restore: Option<SwitchDraft>,
    session_drafts: std::collections::HashMap<String, DraftStash>,
    stashed_drafts: std::collections::HashMap<Option<String>, (u64, DraftStash)>,
    captured_for_resume: Option<String>,
    draft_edit_revision: u64,
    /// Session epoch at which the current composer context began. Incremented
    /// only when the authoritative session identity genuinely changes, so a
    /// restore copy can tell "same editor context" (revision guard applies)
    /// from "returned to the source session" (composer-empty guard applies).
    session_epoch: u64,
}

#[derive(Clone, Copy)]
pub(crate) enum SwitchDraft {
    Hold,
    Restore,
}

// Only the owner list and a process-local change token cross the native boundary.
static DRAFT_HASH: LazyLock<RandomState> = LazyLock::new(RandomState::new);

#[derive(Default)]
pub(super) struct QuitDrafts {
    sessions: BTreeSet<String>,
    changes: Vec<u64>,
}

impl QuitDrafts {
    pub(super) fn add(&mut self, owner: &str, revision: impl Hash) {
        self.sessions.insert(owner.to_owned());
        self.changes.push(DRAFT_HASH.hash_one((owner, revision)));
    }

    pub(super) fn collect(
        &mut self,
        model: &TimelineModel,
        editor: &TextArea,
        owner: Option<&str>,
        command: Option<&str>,
    ) {
        let recovery = &model.recovery;
        if let Some(id) = owner
            && (!editor.text().is_empty() || !model.image_chips().is_empty())
        {
            let images = model
                .image_chips()
                .iter()
                .map(|chip| (&chip.media_type, &chip.name, &chip.data_b64))
                .collect::<Vec<_>>();
            self.add(
                id,
                (
                    model.is_side_pane,
                    recovery.edit_revision(),
                    editor.text(),
                    images,
                ),
            );
        }
        for (id, draft) in &recovery.session_drafts {
            self.add(id, ("session", &draft.text));
        }
        for (id, (revision, _)) in &recovery.stashed_drafts {
            if let Some(id) = id.as_deref().or(owner) {
                self.add(id, ("stash", revision));
            }
        }
        for draft in &recovery.draft_restore {
            if let Some(id) = draft.session_id.as_deref() {
                self.add(id, ("restore", &draft.text));
            }
        }
        // A side submission can precede its session binding. Its parent owns
        // the warning until the receipt settles that particular submission.
        let mut pending = |session: Option<&str>, submission: &str| {
            if Some(submission) != command {
                self.add(
                    session.or(owner).unwrap_or(submission),
                    ("pending", submission),
                );
            }
        };
        for draft in recovery
            .pending_text_submits
            .iter()
            .chain(&recovery.text_submit_restore)
        {
            pending(draft.session_id.as_deref(), &draft.submission_id);
        }
        for draft in &recovery.pending_image_submits {
            pending(draft.session_id.as_deref(), &draft.submission_id);
        }
        for draft in &recovery.pending_shell_submits {
            pending(draft.session_id.as_deref(), &draft.submission_id);
        }
    }
}

impl SubmissionRecovery {
    fn record_text(
        &mut self,
        submission_id: String,
        text: String,
        session_id: Option<String>,
        instance: Option<String>,
    ) {
        self.pending_text_submits.push(PendingTextSubmit {
            instance,
            attempt: crate::dto::INITIAL_ATTEMPT,
            stash_revision: self
                .stashed_drafts
                .get(&session_id)
                .map(|(revision, _)| *revision),
            references: Vec::new(),
            submission_id,
            text,
            draft_revision: self.draft_edit_revision,
            session_id,
            session_epoch: self.session_epoch,
            failure_hint: None,
        });
    }

    fn record_image(
        &mut self,
        submission_id: String,
        raw_text: String,
        chips: Vec<ImageChip>,
        session_id: Option<String>,
        instance: Option<String>,
    ) {
        self.pending_image_submits.push(PendingImageSubmit {
            instance,
            attempt: crate::dto::INITIAL_ATTEMPT,
            stash_revision: self
                .stashed_drafts
                .get(&session_id)
                .map(|(revision, _)| *revision),
            references: Vec::new(),
            submission_id,
            raw_text,
            chips,
            session_id,
        });
    }

    fn record_shell(
        &mut self,
        submission_id: String,
        raw_text: String,
        command: String,
        chips: Vec<ImageChip>,
        session_id: Option<String>,
        instance: Option<String>,
        kind: ShellSubmitKind,
    ) {
        self.pending_shell_submits.push(PendingShellSubmit {
            instance,
            attempt: crate::dto::INITIAL_ATTEMPT,
            stash_revision: self
                .stashed_drafts
                .get(&session_id)
                .map(|(revision, _)| *revision),
            submission_id,
            raw_text,
            command,
            chips,
            session_id,
            accepted: false,
            background: matches!(kind, ShellSubmitKind::Legacy { background: true }),
            user_terminal: matches!(kind, ShellSubmitKind::UserTerminal),
        });
    }

    fn take_text_slot(
        &mut self,
        submission_id: &str,
        payload: &serde_json::Value,
    ) -> Option<PendingTextSubmit> {
        let index = self.pending_text_submits.iter().position(|pending| {
            pending.submission_id == submission_id
                && matches_receipt(pending.instance.as_deref(), pending.attempt, payload)
        })?;
        Some(self.pending_text_submits.remove(index))
    }

    fn take_image_slot(
        &mut self,
        submission_id: &str,
        payload: &serde_json::Value,
    ) -> Option<PendingImageSubmit> {
        let index = self.pending_image_submits.iter().position(|pending| {
            pending.submission_id == submission_id
                && matches_receipt(pending.instance.as_deref(), pending.attempt, payload)
        })?;
        Some(self.pending_image_submits.remove(index))
    }

    fn take_shell_slot(
        &mut self,
        submission_id: &str,
        payload: &serde_json::Value,
    ) -> Option<PendingShellSubmit> {
        let index = self.pending_shell_submits.iter().position(|pending| {
            pending.submission_id == submission_id
                && matches_receipt(pending.instance.as_deref(), pending.attempt, payload)
        })?;
        Some(self.pending_shell_submits.remove(index))
    }

    fn clear_sent_stash(&mut self, session_id: &Option<String>, revision: Option<u64>) {
        if self.stashed_drafts.get(session_id).map(|(id, _)| *id) == revision && revision.is_some()
        {
            self.stashed_drafts.remove(session_id);
        }
    }

    pub(crate) fn take_session_draft(&mut self, session: Option<&str>) -> Option<DraftStash> {
        self.session_drafts.remove(session?)
    }

    pub(crate) fn schedule_switch(&mut self, draft: SwitchDraft) {
        self.switch_draft_restore = Some(draft);
    }

    pub(crate) fn settle_resume(&mut self, current: Option<&str>, committed: bool) {
        if let Some(source) = self.captured_for_resume.take()
            && !committed
            && Some(source.as_str()) == current
            && self.switch_draft_restore.is_none()
        {
            // The editor still holds the original following a rejection before reset.
            self.session_drafts.remove(&source);
        }
    }

    /// A genuine identity change drops only copies with no provable owner;
    /// addressed copies wait for the switch back to their source session.
    pub(crate) fn retain_owned_copies(&mut self) {
        self.stashed_drafts.remove(&None);
        self.pending_image_submits
            .retain(|pending| pending.session_id.is_some());
        self.pending_text_submits
            .retain(|pending| pending.session_id.is_some());
        self.text_submit_restore
            .retain(|pending| pending.session_id.is_some());
        self.pending_shell_submits
            .retain(|pending| pending.session_id.is_some());
        self.draft_restore
            .retain(|restore| restore.session_id.is_some());
    }

    /// A new editor context: revision equality no longer describes the same
    /// draft, so a copy submitted in the previous session uses the
    /// composer-empty guard after the user switches back.
    pub(crate) fn advance_epoch(&mut self) {
        self.session_epoch = self.session_epoch.wrapping_add(1);
    }

    pub(crate) fn edit_revision(&self) -> Option<u64> {
        self.switch_draft_restore
            .is_none()
            .then_some(self.draft_edit_revision)
    }

    pub(crate) fn note_edit(&mut self) {
        self.draft_edit_revision = self.draft_edit_revision.wrapping_add(1);
    }

    pub(crate) fn has_pending_text_restore(&self) -> bool {
        !self.pending_text_submits.is_empty() || !self.text_submit_restore.is_empty()
    }

    /// the host's own start signal (`shell-submit-accepted`)
    /// marks the submission accepted; a background job never owns the
    /// foreground gesture.
    pub(crate) fn shell_foreground_started(&self, submission_id: &str) -> bool {
        self.pending_shell_submits.iter().any(|pending| {
            pending.submission_id == submission_id && pending.accepted && !pending.background
        })
    }
}

impl TimelineModel {
    pub(super) fn attach_exit_drafts(
        &self,
        textarea: &TextArea,
        team: &team::TeamWorkspace,
        action: &mut TuiAction,
    ) {
        let mut drafts = QuitDrafts::default();
        drafts.collect(
            self,
            textarea,
            self.session_id(),
            action.submission_id.as_deref(),
        );
        self.side_chat.collect_quit_drafts(&mut drafts);
        team.collect_quit_drafts(&mut drafts);
        if drafts.sessions.is_empty() {
            return;
        }
        let values = action.values.get_or_insert_with(Default::default);
        if (!textarea.text().is_empty() || !self.image_chips().is_empty())
            && let Some(revision) = self.recovery.edit_revision()
        {
            values.insert("draftRevision".into(), serde_json::json!(revision));
        }
        drafts.changes.sort_unstable();
        let signature = format!("{:016x}", DRAFT_HASH.hash_one(&drafts.changes));
        values.insert("draftSessions".into(), serde_json::json!(drafts.sessions));
        values.insert("draftSignature".into(), signature.into());
    }

    fn pending_attempt_mut(&mut self, id: &str) -> Option<&mut u32> {
        let slots = &mut self.recovery;
        if let Some(p) = slots
            .pending_text_submits
            .iter_mut()
            .find(|p| p.submission_id == id && p.instance == self.instance)
        {
            return Some(&mut p.attempt);
        }
        if let Some(p) = slots
            .pending_image_submits
            .iter_mut()
            .find(|p| p.submission_id == id && p.instance == self.instance)
        {
            return Some(&mut p.attempt);
        }
        slots
            .pending_shell_submits
            .iter_mut()
            .find(|p| p.submission_id == id && p.instance == self.instance)
            .map(|p| &mut p.attempt)
    }

    /// Only an explicit outgoing attempt advances a draft. A transport requeue
    /// retains the same number and a receipt can never change it.
    pub(super) fn note_submission_attempt(&mut self, action: &TuiAction) {
        if let (Some(id), Some(attempt)) = (&action.submission_id, action.attempt)
            && attempt > crate::dto::INITIAL_ATTEMPT
            && matches!(
                action.r#type.as_str(),
                "submit" | "command-submit" | "shell-execute"
            )
            && action
                .origin
                .as_ref()
                .is_none_or(|origin| self.instance.as_ref() == Some(&origin.instance))
            && let Some(expected) = self.pending_attempt_mut(id)
        {
            *expected = (*expected).max(attempt);
        }
    }

    pub(super) fn matches_side_receipt(&mut self, id: &str, receipt: &serde_json::Value) -> bool {
        let Some(expected) = self.pending_attempt_mut(id).copied() else {
            return false;
        };
        matches_receipt(self.instance.as_deref(), expected, receipt)
    }

    /// Snapshot the current editor context for a normal text submission.
    pub(crate) fn note_text_submit(&mut self, submission_id: String, text: String) {
        // TeamWorkspace owns the complete member draft and receives its
        // member_receipt. No composer receipt will follow for the same ID.
        if self
            .team_panel
            .as_ref()
            .is_some_and(team::TeamPanel::is_member)
        {
            return;
        }
        self.recovery.record_text(
            submission_id,
            text,
            self.session_id.clone(),
            self.instance.clone(),
        );
    }

    /// A new drawer can accept Enter before its child has been created.
    /// Only its own opening's first bind may attach these pending copies.
    pub(super) fn bind_side_submissions(&mut self, child: &str, instance: &str) {
        let bind = |session: &mut Option<String>, owner: &mut Option<String>| {
            if owner.is_none() && session.as_deref().is_none_or(|id| id == child) {
                *session = Some(child.into());
                *owner = Some(instance.into());
            }
        };
        for pending in &mut self.recovery.pending_text_submits {
            bind(&mut pending.session_id, &mut pending.instance);
        }
        for pending in &mut self.recovery.pending_image_submits {
            bind(&mut pending.session_id, &mut pending.instance);
        }
    }

    /// Snapshot the current editor context for an image submission.
    pub(crate) fn note_image_submit(
        &mut self,
        submission_id: String,
        raw_text: String,
        chips: Vec<ImageChip>,
    ) {
        if self
            .team_panel
            .as_ref()
            .is_some_and(team::TeamPanel::is_member)
        {
            return;
        }
        self.recovery.record_image(
            submission_id,
            raw_text,
            chips,
            self.session_id.clone(),
            self.instance.clone(),
        );
    }

    pub(crate) fn attach_pending_references(
        &mut self,
        submission_id: &str,
        references: super::composer_references::SavedReferences,
    ) {
        if let Some(pending) = self.recovery.pending_image_submits.last_mut()
            && pending.submission_id == submission_id
        {
            pending.references = references;
        } else if let Some(pending) = self.recovery.pending_text_submits.last_mut()
            && pending.submission_id == submission_id
        {
            pending.references = references;
        }
    }

    /// Record a legacy shell submission for the historical lifecycle fold.
    pub fn note_shell_submit(
        &mut self,
        submission_id: String,
        raw_text: String,
        command: String,
        chips: Vec<ImageChip>,
        background: bool,
    ) {
        self.recovery.record_shell(
            submission_id,
            raw_text,
            command,
            chips,
            self.session_id.clone(),
            self.instance.clone(),
            ShellSubmitKind::Legacy { background },
        );
    }

    pub(crate) fn note_user_terminal_submit(
        &mut self,
        submission_id: String,
        raw_text: String,
        command: String,
        chips: Vec<ImageChip>,
    ) {
        self.recovery.record_shell(
            submission_id,
            raw_text,
            command,
            chips,
            self.session_id.clone(),
            self.instance.clone(),
            ShellSubmitKind::UserTerminal,
        );
    }

    /// command-shaped submissions keep their image chips recoverable.
    /// The encoded bytes ride the `command-submit` action (a host-resolved
    /// native skill sends them through the ordinary submit path); if the host
    /// resolves the line as a command or unknown, the matching
    /// `image-submit-accepted` / `image-submit-rejected` receipt clears or
    /// restores this pending copy.
    pub(crate) fn note_command_submission(
        &mut self,
        raw_text: &str,
        submission_id: String,
        textarea: &mut TextArea,
        with_files: bool,
    ) -> Option<Vec<SubmitImage>> {
        self.sync_image_chips(textarea);
        if self.image_chips.is_empty() && !with_files {
            // Text-only command submits also get a restore copy: a real skill
            // lookup failure is not an unknown command and must keep the draft.
            self.note_text_submit(submission_id, raw_text.to_string());
            return None;
        }
        let chips = self.image_chips.to_vec();
        let images = self.drain_submit_images(textarea);
        self.note_image_submit(submission_id, raw_text.to_string(), chips);
        Some(images)
    }

    /// Submit path: reconcile chips against the live elements, then take the
    /// surviving metadata as `TuiAction` payload items in BUFFER order (the
    /// textarea `[Image #N]` anchors are the model-visible order; the chips
    /// vector only tracks insertion order, which diverges once the cursor
    /// moves before an existing chip and pastes another image — admission
    /// preserves the payload order, so a mismatched drain would attach the
    /// bytes to the wrong anchors).
    pub fn drain_submit_images(&mut self, textarea: &TextArea) -> Vec<SubmitImage> {
        self.sync_image_chips(textarea);
        let text = textarea.text();
        let references = self.capture_references(textarea);
        let positions: HashMap<ElementId, usize> = textarea
            .elements()
            .iter()
            .map(|element| (element.id, element.range.start))
            .collect();
        self.image_chips.sort_by_key(|chip| {
            positions
                .get(&chip.element_id)
                .copied()
                .unwrap_or(usize::MAX)
        });
        self.image_chips
            .drain(..)
            .map(|chip| {
                let placeholder = format!("[Image #{}]", chip.display_number);
                let ordinal = positions
                    .get(&chip.element_id)
                    .and_then(|start| text.get(..*start))
                    .map(|prefix| {
                        if references.is_empty() {
                            prefix.matches(&placeholder).count()
                        } else {
                            super::composer_references::submitted_references(prefix, &references)
                                .0
                                .matches(&placeholder)
                                .count()
                        }
                    });
                SubmitImage {
                    order: chip.order,
                    media_type: chip.media_type,
                    data: chip.data_b64,
                    name: chip.name,
                    display_number: u32::try_from(chip.display_number).ok(),
                    token_ordinal: ordinal.and_then(|value| u32::try_from(value).ok()),
                }
            })
            .collect()
    }

    /// A restore copy may act on the composer only while its source session is
    /// current. `None` is the legacy unowned family and follows the current
    /// binding (unowned copies are dropped on a genuine identity change).
    fn restore_owner_is_current(&self, session_id: Option<&str>, instance: Option<&str>) -> bool {
        session_id.is_none_or(|id| self.session_id.as_deref() == Some(id))
            && instance.is_none_or(|owner| self.instance.as_deref() == Some(owner))
    }

    pub(crate) fn resolve_text_submission(&mut self, payload: &serde_json::Value) {
        let Some(id) = payload.get("submissionId").and_then(|v| v.as_str()) else {
            return;
        };
        let acceptance = payload.get("acceptance").and_then(|v| v.as_str());
        if !matches!(acceptance, Some("accepted" | "not-accepted" | "unknown")) {
            return;
        }
        let Some(mut pending) = self.recovery.take_text_slot(id, payload) else {
            return;
        };
        let reason = payload.get("reason").and_then(|v| v.as_str()).unwrap_or("");
        let owner_is_current = self
            .restore_owner_is_current(pending.session_id.as_deref(), pending.instance.as_deref());
        if acceptance == Some("accepted") {
            if payload.get("submitted").and_then(|value| value.as_bool()) == Some(true) {
                self.recovery
                    .clear_sent_stash(&pending.session_id, pending.stash_revision);
            }
            if owner_is_current && !reason.is_empty() {
                self.command_hint = Some(CommandHint::new(
                    format!("{} [{id}]: {reason}", tr(k::SUBMIT_ALREADY_ACCEPTED)),
                    HintOutcome::Warning,
                ));
            }
        } else if payload.get("restore").and_then(|v| v.as_bool()) != Some(false) {
            let message = if acceptance == Some("unknown") {
                tr(k::SUBMIT_ACCEPTANCE_UNKNOWN)
            } else {
                tr(k::SUBMIT_NOT_ACCEPTED)
            };
            let hint = if id.starts_with("cmd-")
                && acceptance == Some("not-accepted")
                && !reason.is_empty()
            {
                reason.to_owned()
            } else {
                format!("{message} [{id}]: {reason}")
            };
            pending.failure_hint = Some(hint.clone());
            if owner_is_current {
                self.command_hint = Some(CommandHint::new(hint, HintOutcome::Error));
            }
            // The restore copy keeps its own source address/epoch. If the
            // receipt arrives after a session switch it waits for the switch
            // back instead of landing in the new composer.
            if payload.get("deferUntilEmpty").and_then(|v| v.as_bool()) == Some(true) {
                self.recovery.draft_restore.push(DraftRestore {
                    session_id: pending.session_id,
                    instance: pending.instance,
                    text: pending.text,
                    references: pending.references,
                    defer_until_empty: true,
                    ..DraftRestore::default()
                });
            } else {
                self.recovery.text_submit_restore.push(pending);
            }
        }
        self.dirty = true;
    }

    /// `image-submit-accepted` 回执。只清匹配的 pending 副本；其余
    /// pending 保持（可能是另一条在途提交仍未回执——保留不丢）。
    pub(crate) fn resolve_pending_image_submit(&mut self, payload: &serde_json::Value) {
        let Some(sid) = payload.get("submissionId").and_then(|v| v.as_str()) else {
            return;
        };
        if let Some(pending) = self.recovery.take_image_slot(sid, payload)
            && payload.get("submitted").and_then(|value| value.as_bool()) == Some(true)
        {
            self.recovery
                .clear_sent_stash(&pending.session_id, pending.stash_revision);
        }
    }

    /// `image-submit-rejected` 回执。把匹配的 pending 副本放回
    /// `draft_restore`（run_tui 帧循环顶部重建 textarea）并显示 notice；
    /// 未匹配的 pending 保持。返回 reason 供日志/telemetry 使用（默认由
    /// 本方法写入 paste_notice）。
    ///
    /// 降级提交需要两种非默认形状：`restoreText:false` 只回填未发送的
    /// chips（已发送文字绝不回填，chips 仍带来源会话与「新输入优先」保护）；
    /// `notice:false` 表示 host 已推送本地化 `command_result`，Rust 不再用
    /// 内部 reason 重复提示。两者缺省均为 true，既有回执语义不变。
    pub(crate) fn restore_pending_image_submit(
        &mut self,
        payload: &serde_json::Value,
    ) -> Option<String> {
        let Some(sid) = payload.get("submissionId").and_then(|v| v.as_str()) else {
            return None;
        };
        let Some(pending) = self.recovery.take_image_slot(sid, payload) else {
            // 不匹配（更早的 pending 仍在途，或回执重复）：不碰任何 pending。
            return None;
        };
        let reason = payload
            .get("reason")
            .and_then(|v| v.as_str())
            .unwrap_or_else(|| tr(k::PASTE_IMAGE_SUBMIT_FAILED))
            .to_string();
        let owner_is_current = self
            .restore_owner_is_current(pending.session_id.as_deref(), pending.instance.as_deref());
        if payload.get("submitted").and_then(|value| value.as_bool()) == Some(true) {
            self.recovery
                .clear_sent_stash(&pending.session_id, pending.stash_revision);
        }
        // The text receipt already supports `restore:false`; mirror it here so
        // a caller that must discard a redacted pending copy (e.g. the frozen
        // `/login`/`/logout` path) can settle the id without putting the raw
        // parameter back into a draft or notice.
        if payload.get("restore").and_then(|v| v.as_bool()) == Some(false) {
            return None;
        }
        let restore_text = payload.get("restoreText").and_then(|v| v.as_bool()) != Some(false);
        let show_notice = payload.get("notice").and_then(|v| v.as_bool()) != Some(false);
        // 恢复：文字 + chips（默认）或仅未发送的 chips（`restoreText:false`）
        // 排队等 composer 重建（best-effort：chip 的 element_id 已失效，重建
        // textarea 时重新生成）。副本带上**提交时**的来源会话：若回执之后、
        // 帧顶消费之前发生了会话切换，它留在队列里等切回来源会话再重建，
        // 绝不落进新会话的 composer；用户在回执前已输入新草稿时由消费端
        // 保留新输入。
        let text = if restore_text {
            pending.raw_text
        } else {
            restore::chip_placeholders(&pending.chips)
        };
        if !text.is_empty() || !pending.chips.is_empty() {
            self.recovery.draft_restore.push(DraftRestore {
                session_id: pending.session_id,
                instance: pending.instance,
                text,
                chips: pending.chips,
                defer_until_empty: !pending.references.is_empty() || sid.starts_with("cmd-"),
                references: if restore_text {
                    pending.references
                } else {
                    Vec::new()
                },
                chip_only: !restore_text,
                ..DraftRestore::default()
            });
        }
        if show_notice && owner_is_current {
            self.set_paste_notice(reason.clone());
        }
        Some(reason)
    }

    /// `shell-submit-queued` 回执。The submit path already saved the
    /// backup with `accepted=false`; this acknowledgement changes no state and
    /// a duplicate queued receipt never regresses an accepted slot (it is
    /// older than the accepted receipt).
    pub(crate) fn acknowledge_shell_submit_queued(&mut self, payload: &serde_json::Value) {
        let Some(sid) = payload.get("submissionId").and_then(|v| v.as_str()) else {
            return;
        };
        if let Some(pending) = self
            .recovery
            .pending_shell_submits
            .iter()
            .find(|pending| pending.submission_id == sid)
            && pending.accepted
        {
            // Accepted already: the queued event is older, so do not regress.
            return;
        }
        // queued→queued: the state was already false; leave it alone.
    }

    /// The user-terminal receipt settles the draft after the host acknowledges
    /// the write. A legacy receipt marks the start of the recorded execution.
    pub(crate) fn accept_shell_submit(&mut self, payload: &serde_json::Value) {
        let Some(id) = payload.get("submissionId").and_then(|value| value.as_str()) else {
            return;
        };
        let submissions = &mut self.recovery.pending_shell_submits;
        let Some(index) = submissions.iter().position(|pending| {
            pending.submission_id == id
                && matches_receipt(pending.instance.as_deref(), pending.attempt, payload)
        }) else {
            return;
        };
        if self.user_terminal.is_open() {
            self.user_terminal.settle_request(id);
        }
        if submissions[index].user_terminal {
            let pending = submissions.remove(index);
            if !pending.command.is_empty() {
                self.recovery
                    .clear_sent_stash(&pending.session_id, pending.stash_revision);
            }
        } else {
            submissions[index].accepted = true;
        }
    }

    /// `shell-submit-rejected` 回执。把匹配的 pending shell 副本身份化
    /// 排入统一的 `draft_restore`（run_tui 帧循环顶部重建 textarea），携带
    /// 原始 `!command` 草稿与提交时的 chip 元数据，按来源会话寻址。
    ///
    /// Shell 提交路径按 刻意把图片 chip 留在 composer 里；回执副本因此
    /// 标记 `preserved_composer_chips`，让消费端分辨「同一提交留下的 chip
    /// 残片」与「用户新输入」——前者可以整份重装（含 `!cmd` 前缀），后者
    /// 保留新输入。
    pub(crate) fn restore_pending_shell_submit(&mut self, payload: &serde_json::Value) {
        let Some(sid) = payload.get("submissionId").and_then(|v| v.as_str()) else {
            return;
        };
        let Some(pending) = self.recovery.take_shell_slot(sid, payload) else {
            // 不匹配（更早的 pending 仍在途，或回执重复）：不碰任何 pending。
            return;
        };
        self.user_terminal.settle_request(sid);
        let reason = payload
            .get("reason")
            .and_then(|v| v.as_str())
            .unwrap_or_else(|| tr(k::SHELL_SUBMIT_REJECTED))
            .to_string();
        let owner_is_current = self
            .restore_owner_is_current(pending.session_id.as_deref(), pending.instance.as_deref());
        self.recovery.draft_restore.push(DraftRestore {
            session_id: pending.session_id,
            instance: pending.instance,
            text: pending.raw_text,
            preserved_composer_chips: !pending.chips.is_empty(),
            chips: pending.chips,
            defer_until_empty: true,
            ..DraftRestore::default()
        });
        if owner_is_current {
            self.set_paste_notice(reason);
        }
    }

    /// Clean up the recent pool on terminal states (success/error/
    /// cancelled). The `submissionId` from the durable event is used to
    /// identify which pending entry to remove. Denied/dropped states do NOT
    /// clean up here — they are followed by a `shell-submit-rejected` control
    /// which handles the restore. This prevents double-processing and
    /// out-of-order issues.
    pub(crate) fn cleanup_shell_terminal(
        &mut self,
        submission_id: &str,
        state: &str,
        payload: &serde_json::Value,
    ) {
        // Only clean up on terminal states that indicate final completion.
        // Denied/dropped are handled by the rejected control path.
        let is_terminal_cleanup = matches!(state, "success" | "error" | "cancelled");
        if !is_terminal_cleanup {
            return;
        }
        // Note: We do NOT queue a draft restore here — the shell has
        // completed (not been rejected), so there's nothing to restore.
        self.recovery.take_shell_slot(submission_id, payload);
    }

    /// Test/DTO hook: command-shaped image submissions awaiting a host
    /// accepted/rejected receipt (the exact draft+chips restore copies).
    pub fn pending_image_submit_count(&self) -> usize {
        self.recovery.pending_image_submits.len()
    }

    /// Test hook: number of queued composer-restore copies (text / image /
    /// shell rejections and recovery batches share the queue).
    #[doc(hidden)]
    pub fn draft_restore_count(&self) -> usize {
        self.recovery.draft_restore.len()
    }

    /// Test hook: queued restore texts in arrival order (no composer touch).
    #[doc(hidden)]
    pub fn draft_restore_texts(&self) -> Vec<String> {
        self.recovery
            .draft_restore
            .iter()
            .map(|restore| restore.text.clone())
            .collect()
    }

    /// Test hook: the pending/recent shell copies in arrival order. Production
    /// reads this domain only through `shell_foreground_started`; integration
    /// tests that correlate shell lifecycle events by an explicit
    /// `submissionId` need the recorded copies without a second protocol
    /// implementation.
    #[doc(hidden)]
    pub fn pending_shell_submits(&self) -> &[PendingShellSubmit] {
        &self.recovery.pending_shell_submits
    }
}

#[cfg(test)]
mod ownership_tests {
    use super::*;
    use serde_json::json;

    fn bind(model: &mut TimelineModel, instance: &str, generation: u64) {
        model.apply(
            &PresentationEvent::new(
                u32::MAX,
                "session_reset",
                json!({"sessionId":"same","instance":instance,"generation":generation}),
            )
            .with_control(true),
        );
        assert_eq!(model.instance.as_deref(), Some(instance));
    }

    #[test]
    fn reused_id_does_not_let_an_old_receipt_consume_or_restore_the_new_copy() {
        let mut model = TimelineModel::new();
        bind(&mut model, "old", 1);
        model.note_text_submit("id".into(), "first".into());
        bind(&mut model, "new", 2);
        model.note_text_submit("id".into(), "second".into());
        let reject = |instance: &str, attempt: u32| {
            json!({
                "submissionId":"id", "acceptance":"not-accepted", "instance":instance, "attempt":attempt
            })
        };
        model.resolve_text_submission(&reject("old", 1));
        model.resolve_text_submission(&reject("new", 2));
        model.resolve_text_submission(&json!({"submissionId":"id","acceptance":"accepted"}));
        assert_eq!(model.recovery.pending_text_submits.len(), 1);
        let mut editor = TextArea::new();
        assert!(!model.consume_text_submit_restore(&mut editor));
        assert!(editor.text().is_empty());
        model.resolve_text_submission(&reject("new", 1));
        model.resolve_text_submission(&reject("new", 1));
        assert!(model.recovery.pending_text_submits.is_empty());
        assert!(model.consume_text_submit_restore(&mut editor));
        assert_eq!(editor.text(), "second");
        assert!(!model.consume_text_submit_restore(&mut editor));
        bind(&mut model, "old", 3);
        let mut original = TextArea::new();
        assert!(model.consume_text_submit_restore(&mut original));
        assert_eq!(original.text(), "first");
    }

    #[test]
    fn only_the_expected_attempt_can_settle_text_image_and_shell_copies() {
        let mut model = TimelineModel::new();
        bind(&mut model, "owner", 1);
        model.note_text_submit("text".into(), "draft".into());
        model.note_image_submit("image".into(), "caption".into(), vec![]);
        model.note_shell_submit("shell".into(), "!cmd".into(), "cmd".into(), vec![], false);
        let mut text = TuiAction::submit("draft");
        text.submission_id = Some("text".into());
        for mut action in [
            text,
            TuiAction::submit_with_images("caption", vec![], Some("image".into())),
            TuiAction::shell_execute("shell", "cmd"),
        ] {
            for attempt in [2, 1] {
                action.attempt = Some(attempt);
                model.note_submission_attempt(&action);
            }
        }
        let receipt = |id, attempt: Option<u32>| {
            let mut payload = json!({"submissionId":id,"instance":"owner","acceptance":"accepted"});
            if let Some(attempt) = attempt {
                payload["attempt"] = json!(attempt);
            }
            payload
        };
        for attempt in [None, Some(0), Some(1), Some(3)] {
            model.resolve_text_submission(&receipt("text", attempt));
            model.resolve_pending_image_submit(&receipt("image", attempt));
            model.accept_shell_submit(&receipt("shell", attempt));
            model.restore_pending_shell_submit(&receipt("shell", attempt));
            assert_eq!(model.recovery.pending_text_submits.len(), 1);
            assert_eq!(model.pending_image_submit_count(), 1);
            assert!(!model.pending_shell_submits()[0].accepted);
        }
        model.resolve_text_submission(&receipt("text", Some(2)));
        model.resolve_pending_image_submit(&receipt("image", Some(2)));
        model.accept_shell_submit(&receipt("shell", Some(2)));
        assert!(model.recovery.pending_text_submits.is_empty());
        assert_eq!(model.pending_image_submit_count(), 0);
        assert!(model.pending_shell_submits()[0].accepted);
        model.cleanup_shell_terminal("shell", "success", &receipt("shell", Some(1)));
        assert_eq!(model.pending_shell_submits().len(), 1);
        model.cleanup_shell_terminal("shell", "success", &receipt("shell", Some(2)));
        assert!(model.pending_shell_submits().is_empty());
    }

    #[test]
    fn shell_and_image_slots_reject_missing_wrong_or_late_owners() {
        let mut model = TimelineModel::new();
        bind(&mut model, "new", 2);
        model.note_image_submit("image".into(), "caption".into(), vec![]);
        model.note_shell_submit("shell".into(), "!cmd".into(), "cmd".into(), vec![], false);
        for (instance, attempt) in [("old", 1), ("new", 2), ("", 1)] {
            model.resolve_pending_image_submit(
                &json!({"submissionId":"image","instance":instance,"attempt":attempt}),
            );
            model.accept_shell_submit(
                &json!({"submissionId":"shell","instance":instance,"attempt":attempt}),
            );
        }
        assert_eq!(model.pending_image_submit_count(), 1);
        assert!(!model.pending_shell_submits()[0].accepted);
        model.resolve_pending_image_submit(
            &json!({"submissionId":"image","instance":"new","attempt":1}),
        );
        model.accept_shell_submit(&json!({"submissionId":"shell","instance":"new","attempt":1}));
        assert_eq!(model.pending_image_submit_count(), 0);
        assert!(model.pending_shell_submits()[0].accepted);
    }
}
