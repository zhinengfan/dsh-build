//! 提交 / 草稿恢复域：pending 提交副本、rejected 草稿队列与按会话的草稿
//! stash / 换装，连同它们的准入、回执解析与消费行为。
//!
//! 这是 `TimelineModel` 内一个**私有**的凝聚领域，不是新架构层：状态只由本
//! 模块（及私有子模块）修改；其它模块通过小的准入 / 回执 / 消费方法协作。
//! 子模块分工：
//! - [`payload`]：`draft_restore` 控制载荷的解析与整体校验；
//! - [`restore`]：composer 的 text / draft / switch 消费与换装捕获。
//! - [`actions`]：原操作上的核对、重试、编辑、放弃与图片管理；
//! - [`preview`]：仅在用户主动预览时生成本地临时文件。
//!
//! 这里持有的是 composer 的瞬时副本与恢复队列，不是 Session Log 消息状态。

use super::*;
use std::collections::BTreeSet;
use std::hash::{BuildHasher, Hash, RandomState};
use std::sync::LazyLock;

mod actions;
mod detached;
mod payload;
mod preview;
pub(crate) use preview::PreviewFile;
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

/// The same original moves from the pending slot to the operation row.
/// A retry moves it back with a fresh attempt. The editor never auto-claims it.
pub(super) struct PendingDraft {
    submission_id: String,
    session_id: Option<String>,
    instance: Option<String>,
    attempt: u32,
    draft: DraftStash,
    draft_instance: u64,
    submitted_at: u64,
    command: bool,
    attachments: bool,
    phase: Delivery,
    reason: String,
    recipient: Option<String>,
    message_id: Option<String>,
    text_only: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Delivery {
    Preparing,
    Rejected {
        can_send_text: bool,
    },
    Unknown,
    /// The original handle has gone. This row can never be submitted.
    Detached {
        unknown: bool,
    },
    ImagesOnly,
    /// A parked or unconfirmed edit is recoverable but never a retryable prompt.
    QueueEdit {
        revision: Option<u32>,
        write: Option<u32>,
    },
    // A refused shell command may be edited, never replayed as a prompt.
    Shell,
}

impl Delivery {
    fn detached(self) -> bool {
        matches!(self, Self::Detached { .. })
    }

    fn unknown(self) -> bool {
        matches!(self, Self::Unknown | Self::Detached { unknown: true })
    }
}

impl PendingDraft {
    fn matches(&self, id: &str, payload: &serde_json::Value) -> bool {
        self.submission_id == id && matches_receipt(self.instance.as_deref(), self.attempt, payload)
    }

    fn rejection_hint(&self) -> String {
        if self.command && self.phase != Delivery::Unknown && !self.reason.is_empty() {
            return self.reason.clone();
        }
        let message = tr(if self.phase == Delivery::Unknown {
            k::SUBMIT_ACCEPTANCE_UNKNOWN
        } else {
            k::SUBMIT_NOT_ACCEPTED
        });
        format!("{message} [{}]: {}", self.submission_id, self.reason)
    }

    fn keep_images(&mut self) {
        let mut text = String::new();
        self.draft.chips.sort_by_key(|(range, _)| range.start);
        for (range, chip) in &mut self.draft.chips {
            if !text.is_empty() {
                text.push(' ');
            }
            let start = text.len();
            text.push_str(&format!("[Image #{}]", chip.display_number));
            *range = start..text.len();
        }
        self.draft.text = text;
        self.draft.cursor = self.draft.text.len();
        self.draft.selection = None;
        self.draft.paste_ranges.clear();
        self.draft.references.clear();
        self.phase = Delivery::ImagesOnly;
        self.reason.clear();
        self.command = false;
    }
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
    /// The entire editor, including literal placeholders and their actual
    /// chip ranges. Only the command string crosses the Shell boundary.
    pub draft: DraftStash,
    pub command: String,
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

pub(super) fn submission_query(id: &str, attempt: u32, cancel: bool) -> TuiAction {
    let mut action = TuiAction::cancel();
    action.r#type = if cancel {
        "submission-cancel"
    } else {
        "submission-check"
    }
    .into();
    action.submission_id = Some(id.to_owned());
    action.attempt = Some(attempt);
    action
}

/// Host-provided recovery awaiting a free composer.
#[derive(Debug, Clone, Default)]
pub struct DraftRestore {
    instance: Option<String>,
    pub text: String,
    pub chips: Vec<ImageChip>,
    pub session_id: Option<String>,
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
}

/// All composer copies are addressed to the entry that submitted them.
#[derive(Default)]
pub(crate) struct SubmissionRecovery {
    released: Option<String>,
    actions: Option<actions::InputActions>,
    pending_text_submits: Vec<PendingDraft>,
    pending_image_submits: Vec<PendingDraft>,
    /// Settled composer copies, including captions with their original images.
    text_submit_restore: Vec<PendingDraft>,
    /// 人工 Shell 提交的 pending/recent 多槽。提交时保存 `!command`
    /// 原始草稿；queued 保留；accepted 转入 recent 池（保留到 terminal
    /// outcome）；rejected/denied 从 recent 池恢复。按 `submissionId`
    /// 多槽，FIFO。
    pending_shell_submits: Vec<PendingShellSubmit>,
    /// Pre-step recovery controls from the host.
    draft_restore: Vec<DraftRestore>,
    switch_draft_restore: Option<SwitchDraft>,
    session_drafts: std::collections::HashMap<String, DraftStash>,
    stashed_drafts: std::collections::HashMap<Option<String>, (u64, DraftStash)>,
    captured_for_resume: Option<String>,
    draft_edit_revision: u64,
}

#[derive(Clone, Copy)]
pub(crate) enum SwitchDraft {
    Hold,
    Restore,
}

// Only the owner list and a process-local change token cross the native boundary.
static DRAFT_HASH: LazyLock<RandomState> = LazyLock::new(RandomState::new);

#[derive(Default)]
pub(super) struct LeaveDrafts {
    sessions: BTreeSet<String>,
    roots: BTreeSet<String>,
    forms: BTreeSet<String>,
    changes: Vec<u64>,
}

impl LeaveDrafts {
    pub(super) fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }

    pub(super) fn related(&mut self, root: Option<&str>, collect: impl FnOnce(&mut Self)) {
        let before = self.changes.len();
        collect(self);
        if self.changes.len() != before
            && let Some(id) = root
        {
            self.roots.insert(id.to_owned());
        }
    }

    pub(super) fn form(&mut self, owner: &str, revision: impl Hash) {
        self.forms.insert(owner.to_owned());
        self.add(owner, revision);
    }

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
        model.collect_review_drafts(self);
        if let Some(id) = owner {
            if let Some(text) = recovery
                .actions
                .as_ref()
                .and_then(actions::InputActions::edited_text)
            {
                self.form(id, ("input-edit", text));
            }
            for question in &model.questions {
                if question.sent || question.review.is_some() {
                    continue;
                }
                for answer in question.answers() {
                    if answer.custom.is_some() || !answer.selected.is_empty() {
                        self.form(
                            id,
                            (
                                &question.binding.request_id,
                                answer.id,
                                answer.custom,
                                answer.selected,
                            ),
                        );
                    }
                }
            }
            if let Some(edit) = model.queue_editing() {
                self.form(id, ("queue-edit", &edit.id, editor.text()));
            }
        }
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
            if let Some(id) = draft.session_id.as_deref().or(owner) {
                self.add(id, ("restore", &draft.text));
            }
        }
        // A side submission can precede its session binding. Its parent owns
        // the warning until the receipt settles that particular submission.
        let mut pending =
            |session: Option<&str>, submission: &str, attempt: u32, draft: &DraftStash| {
                if Some(submission) != command {
                    let id = session.or(owner).unwrap_or(submission);
                    if session.is_none() && !model.is_side_pane {
                        self.forms.insert(id.to_owned());
                    }
                    self.add(id, ("pending", submission, attempt, &draft.text));
                }
            };
        for draft in recovery
            .pending_text_submits
            .iter()
            .chain(&recovery.pending_image_submits)
            .chain(&recovery.text_submit_restore)
        {
            pending(
                draft.session_id.as_deref(),
                &draft.submission_id,
                draft.attempt,
                &draft.draft,
            );
        }
        for draft in &recovery.pending_shell_submits {
            pending(
                draft.session_id.as_deref(),
                &draft.submission_id,
                draft.attempt,
                &draft.draft,
            );
        }
    }
}

impl DraftStash {
    /// First delivery and explicit retry expand exactly the same editor elements.
    pub(super) fn action(
        &self,
        command: bool,
        session: Option<&str>,
        retry: Option<(&str, u32)>,
    ) -> Option<TuiAction> {
        let (outgoing, files) =
            super::composer_references::submitted_references(&self.text, &self.references);
        if outgoing.trim().is_empty() && files.is_empty() && self.chips.is_empty() {
            return None;
        }
        let images = self.submit_images();
        let mut action = if command {
            TuiAction::command_submit(outgoing.trim())
        } else {
            TuiAction::submit(outgoing)
        };
        if let Some((id, attempt)) = retry {
            action.submission_id = Some(id.into());
            action.attempt = Some(attempt);
            if !command {
                action.scope = Some("queue".into());
            }
        } else if !command {
            let kind = if images.is_empty() && files.is_empty() {
                "text"
            } else {
                "img"
            };
            action.submission_id = Some(crate::dto::next_submission_id(kind));
        }
        action.images = (!images.is_empty()).then_some(images);
        action.files = (!files.is_empty()).then_some(files);
        action.session_id = session.map(str::to_owned);
        Some(action)
    }

    pub(super) fn submit_images(&self) -> Vec<SubmitImage> {
        let mut chips = self.chips.iter().collect::<Vec<_>>();
        chips.sort_by_key(|(range, _)| range.start);
        chips
            .into_iter()
            .map(|(range, chip)| {
                let token = format!("[Image #{}]", chip.display_number);
                let prefix = &self.text[..range.start];
                let count = if self.references.is_empty() {
                    prefix.matches(&token).count()
                } else {
                    super::composer_references::submitted_references(prefix, &self.references)
                        .0
                        .matches(&token)
                        .count()
                };
                SubmitImage {
                    order: chip.order,
                    media_type: chip.media_type.clone(),
                    data: chip.data_b64.to_string(),
                    name: chip.name.clone(),
                    display_number: u32::try_from(chip.display_number).ok(),
                    token_ordinal: u32::try_from(count).ok(),
                }
            })
            .collect()
    }
}

impl SubmissionRecovery {
    fn prepare(&mut self, pending: PendingDraft) {
        if pending.attachments {
            self.pending_image_submits.push(pending);
        } else {
            self.pending_text_submits.push(pending);
        }
    }

    fn record_shell(
        &mut self,
        submission_id: String,
        draft: DraftStash,
        command: String,
        session_id: Option<String>,
        instance: Option<String>,
        kind: ShellSubmitKind,
    ) {
        self.pending_shell_submits.push(PendingShellSubmit {
            instance,
            attempt: crate::dto::INITIAL_ATTEMPT,
            submission_id,
            draft,
            command,
            session_id,
            accepted: false,
            background: matches!(kind, ShellSubmitKind::Legacy { background: true }),
            user_terminal: matches!(kind, ShellSubmitKind::UserTerminal),
        });
    }

    fn take_pending(
        &mut self,
        id: &str,
        payload: &serde_json::Value,
        attachments: bool,
    ) -> Option<PendingDraft> {
        let slots = if attachments {
            &mut self.pending_image_submits
        } else {
            &mut self.pending_text_submits
        };
        let index = slots
            .iter()
            .position(|pending| pending.matches(id, payload))?;
        Some(slots.remove(index))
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
        self.actions = None;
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
    /// Only chip numbers and submission ids cross the bridge. Messages, bytes and paths stay here.
    pub(super) fn attach_model_drafts(&self, action: &mut TuiAction) {
        if action.r#type != "model-apply"
            && !(action.r#type == "command-submit"
                && matches!(
                    action
                        .line
                        .as_deref()
                        .and_then(super::input::head_command_token),
                    Some("model" | "effort")
                ))
        {
            return;
        }
        let mut drafts = Vec::new();
        let mut add = |source: &str, chips: &[(std::ops::Range<usize>, ImageChip)]| {
            if chips.is_empty() {
                return;
            }
            let images = chips
                .iter()
                .map(|(_, chip)| format!("[Image #{}]", chip.display_number))
                .collect::<Vec<_>>()
                .join(" ");
            drafts.push(format!("{source} {images}"));
        };
        let recovery = &self.recovery;
        let child = action
            .side_window
            .as_ref()
            .and_then(|window| window.child.as_ref());
        if action.side_window.is_none() {
            if let Some((_, draft)) = recovery.stashed_drafts.get(&self.session_id) {
                add(tr(k::MODEL_IMAGE_STASH), &draft.chips);
            }
            if let Some(draft) = self
                .session_id
                .as_ref()
                .and_then(|id| recovery.session_drafts.get(id))
            {
                add(tr(k::MODEL_IMAGE_RESTORE), &draft.chips);
            }
            if let Some(draft) = &self.queue_edit_restore {
                add(tr(k::MODEL_IMAGE_RESTORE), &draft.chips);
            }
        }
        for pending in recovery
            .pending_image_submits
            .iter()
            .chain(&recovery.pending_text_submits)
            .chain(&recovery.text_submit_restore)
        {
            if pending.session_id != self.session_id || pending.instance != self.instance {
                continue;
            }
            let target = pending.recipient.as_ref().or(pending.session_id.as_ref());
            if child.map_or(
                action.side_window.is_none() && target == self.session_id.as_ref(),
                |id| target == Some(id),
            ) {
                add(&pending.submission_id, &pending.draft.chips);
            }
        }
        if action.side_window.is_none() {
            for draft in &recovery.draft_restore {
                if draft.session_id == self.session_id && draft.instance == self.instance {
                    drafts.extend(draft.chips.iter().map(|chip| {
                        format!(
                            "{} [Image #{}]",
                            tr(k::MODEL_IMAGE_RESTORE),
                            chip.display_number
                        )
                    }));
                }
            }
            if !self.image_chips.is_empty() {
                drafts.insert(
                    0,
                    self.image_chips
                        .iter()
                        .map(|chip| format!("[Image #{}]", chip.display_number))
                        .collect::<Vec<_>>()
                        .join(" "),
                );
            }
        }
        if !drafts.is_empty() {
            let values = action.values.get_or_insert_with(Default::default);
            let list = values
                .entry("imageDrafts".into())
                .or_insert_with(|| serde_json::json!([]));
            if let Some(items) = list.as_array_mut() {
                items.extend(drafts.into_iter().map(serde_json::Value::String));
            }
        }
    }

    pub(super) fn attach_leave_drafts(
        &self,
        textarea: &TextArea,
        team: &team::TeamWorkspace,
        action: &mut TuiAction,
        probing: Option<&str>,
    ) {
        let mut drafts = LeaveDrafts::default();
        drafts.collect(
            self,
            textarea,
            self.session_id(),
            action.submission_id.as_deref(),
        );
        self.side_chat.collect_leave_drafts(&mut drafts);
        team.collect_leave_drafts(&mut drafts);
        if let Some(owner) = probing {
            drafts.form(owner, "image-probe");
        }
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
        if !drafts.roots.is_empty() {
            values.insert("draftRoots".into(), serde_json::json!(drafts.roots));
        }
        if !drafts.forms.is_empty() {
            values.insert("formSessions".into(), serde_json::json!(drafts.forms));
        }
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

    pub(super) fn remember_queue_edit(
        &mut self,
        edit: &QueueEditState,
        draft: DraftStash,
        write: Option<u32>,
    ) {
        if draft.text == edit.original {
            return;
        }
        self.recovery.text_submit_restore.push(PendingDraft {
            submission_id: crate::dto::next_submission_id("edit"),
            session_id: self.session_id.clone(),
            instance: self.instance.clone(),
            attempt: crate::dto::INITIAL_ATTEMPT,
            draft_instance: self.draft_instance,
            submitted_at: self.recovery.draft_edit_revision,
            command: false,
            attachments: false,
            phase: Delivery::QueueEdit {
                revision: edit.revision,
                write,
            },
            reason: String::new(),
            recipient: None,
            message_id: Some(edit.id.clone()),
            text_only: false,
            draft,
        });
    }

    pub(super) fn take_parked_edit(&mut self, edit: &QueueEditState) -> Option<DraftStash> {
        let i = self.recovery.text_submit_restore.iter().rposition(|row| {
            row.session_id == self.session_id
                && row.instance == self.instance
                && row.message_id.as_deref() == Some(edit.id.as_str())
                && row.phase
                    == (Delivery::QueueEdit {
                        revision: edit.revision,
                        write: None,
                    })
        })?;
        Some(self.take_input_row(i).draft)
    }

    pub(super) fn settle_queue_edit(&mut self, id: &str, seq: u32, status: &str) {
        let Some(i) = self.recovery.text_submit_restore.iter().position(|row|
            row.session_id == self.session_id && row.instance == self.instance
                && row.message_id.as_deref() == Some(id)
                && matches!(row.phase, Delivery::QueueEdit { write: Some(write), .. } if write == seq)
        ) else { return };
        if matches!(status, "updated" | "unchanged") {
            self.take_input_row(i);
        } else {
            if let Delivery::QueueEdit { write, .. } =
                &mut self.recovery.text_submit_restore[i].phase
            {
                *write = None;
            }
            if self.queue_editing.is_none()
                && seq == self.queue_edit_seq
                && !matches!(status, "taken" | "gone")
            {
                self.command_hint = Some(CommandHint::new(
                    tr(k::INFO_QUEUE_EDIT_FINAL_FAILED),
                    HintOutcome::Warning,
                ));
            }
        }
    }

    /// Snapshot the current editor context for a normal text submission.
    pub(super) fn remember_submission(&mut self, action: &TuiAction, draft: DraftStash) {
        if self
            .team_panel
            .as_ref()
            .is_some_and(team::TeamPanel::is_member)
        {
            return;
        }
        // Provider arguments may be credentials. The command handler owns
        // the redacted feedback. Never keep the input in a browsable row.
        if action
            .line
            .as_deref()
            .and_then(super::input::head_command_token)
            .is_some_and(|name| {
                name.eq_ignore_ascii_case("login") || name.eq_ignore_ascii_case("logout")
            })
        {
            return;
        }
        let Some(submission_id) = action.submission_id.clone() else {
            return;
        };
        // The stash remains available. Its previous toast should not cover
        // the new operation's preparing state or immediate refusal.
        if self.transient_notice_text() == Some(tr(k::NOTICE_DRAFT_CLEARED)) {
            self.transient_notice = None;
        }
        let mut pending = self.pending_draft(submission_id, draft);
        pending.command = action.r#type == "command-submit";
        pending.attachments = action.images.is_some() || action.files.is_some();
        self.recovery.prepare(pending);
    }

    pub(super) fn keep_unknown_member(
        &mut self,
        recipient: String,
        id: String,
        attempt: u32,
        draft: DraftStash,
        payload: &serde_json::Value,
    ) {
        let mut pending = self.pending_draft(id, draft);
        pending.recipient = Some(recipient);
        pending.attempt = attempt;
        self.settle_draft(pending, payload, "unknown");
    }

    fn pending_draft(&self, submission_id: String, draft: DraftStash) -> PendingDraft {
        PendingDraft {
            submission_id,
            session_id: self.session_id.clone(),
            instance: self.instance.clone(),
            attempt: crate::dto::INITIAL_ATTEMPT,
            draft_instance: self.draft_instance,
            submitted_at: self.recovery.draft_edit_revision,
            command: false,
            attachments: !draft.chips.is_empty(),
            phase: Delivery::Preparing,
            reason: String::new(),
            recipient: None,
            message_id: None,
            text_only: false,
            draft,
        }
    }

    #[cfg(test)]
    pub(crate) fn note_text_submit(&mut self, id: String, text: String) {
        let mut action = TuiAction::submit(&text);
        action.submission_id = Some(id);
        self.remember_submission(
            &action,
            DraftStash {
                cursor: text.len(),
                text,
                ..Default::default()
            },
        );
    }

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
        for pending in &mut self.recovery.text_submit_restore {
            if !pending.phase.detached() {
                bind(&mut pending.session_id, &mut pending.instance);
            }
        }
    }

    pub(super) fn remember_shell_submission(
        &mut self,
        editor: &TextArea,
        submission_id: String,
        command: String,
        user_terminal: bool,
    ) {
        let kind = if user_terminal {
            ShellSubmitKind::UserTerminal
        } else {
            ShellSubmitKind::Legacy { background: false }
        };
        self.recovery.record_shell(
            submission_id,
            self.capture_editor_draft(editor),
            command,
            self.session_id.clone(),
            self.instance.clone(),
            kind,
        );
    }

    /// Seed a shell slot from a fixture that has no live editor.
    #[doc(hidden)]
    pub fn note_shell_submit(
        &mut self,
        submission_id: String,
        text: String,
        command: String,
        chips: Vec<(std::ops::Range<usize>, ImageChip)>,
        background: bool,
    ) {
        self.recovery.record_shell(
            submission_id,
            DraftStash {
                cursor: text.len(),
                text,
                chips,
                ..Default::default()
            },
            command,
            self.session_id.clone(),
            self.instance.clone(),
            ShellSubmitKind::Legacy { background },
        );
    }

    pub fn drain_submit_images(&mut self, textarea: &TextArea) -> Vec<SubmitImage> {
        self.sync_image_chips(textarea);
        let draft = self.capture_editor_draft(textarea);
        self.image_chips.clear();
        draft.submit_images()
    }

    fn restore_owner_is_current(&self, session_id: Option<&str>, instance: Option<&str>) -> bool {
        session_id.is_none_or(|id| self.session_id.as_deref() == Some(id))
            && instance.is_none_or(|owner| self.instance.as_deref() == Some(owner))
    }

    pub(crate) fn resolve_text_submission(&mut self, payload: &serde_json::Value) {
        let Some(id) = payload["submissionId"].as_str() else {
            return;
        };
        let Some(acceptance @ ("accepted" | "not-accepted" | "unknown")) =
            payload["acceptance"].as_str()
        else {
            return;
        };
        if let Some(pending) = self.recovery.take_pending(id, payload, false) {
            self.settle_draft(pending, payload, acceptance);
        }
    }

    pub(crate) fn resolve_pending_image_submit(&mut self, payload: &serde_json::Value) {
        let Some(id) = payload["submissionId"].as_str() else {
            return;
        };
        if let Some(pending) = self.recovery.take_pending(id, payload, true) {
            self.settle_draft(pending, payload, "accepted");
        }
    }

    pub(crate) fn restore_pending_image_submit(&mut self, payload: &serde_json::Value) {
        let Some(id) = payload["submissionId"].as_str() else {
            return;
        };
        if let Some(pending) = self.recovery.take_pending(id, payload, true) {
            let acceptance = if payload["acceptance"] == "unknown" {
                "unknown"
            } else {
                "not-accepted"
            };
            self.settle_draft(pending, payload, acceptance);
        }
    }

    /// The sender cannot detect an acknowledged but lost receipt. Ask only
    /// about copies still waiting on this exact handle after replay.
    pub(super) fn check_pending_submissions(&self, shared: &SharedState) {
        let Some(instance) = self.instance.as_deref() else {
            return;
        };
        let check = |session: Option<&str>, owner: Option<&str>, id: &str, attempt: u32| {
            if owner != Some(instance) || session != self.session_id() {
                return;
            }
            shared
                .sink
                .lock()
                .unwrap()
                .push(submission_query(id, attempt, false));
        };
        for p in self
            .recovery
            .pending_text_submits
            .iter()
            .chain(&self.recovery.pending_image_submits)
        {
            check(
                p.session_id.as_deref(),
                p.instance.as_deref(),
                &p.submission_id,
                p.attempt,
            );
        }
        for p in &self.recovery.pending_shell_submits {
            check(
                p.session_id.as_deref(),
                p.instance.as_deref(),
                &p.submission_id,
                p.attempt,
            );
        }
    }

    /// A status lookup never invokes an action. Only a positive result for the
    /// exact original receipt can resolve a previously unknown handoff.
    pub(super) fn check_submission_status(&mut self, payload: &serde_json::Value) {
        let Some(id) = payload["submissionId"].as_str() else {
            return;
        };
        let Some(acceptance @ ("accepted" | "not-accepted" | "unknown" | "pending")) =
            payload["acceptance"].as_str()
        else {
            return;
        };
        if acceptance == "pending" {
            if self
                .recovery
                .pending_text_submits
                .iter()
                .chain(&self.recovery.pending_image_submits)
                .any(|p| {
                    p.matches(id, payload)
                        && self.restore_owner_is_current(
                            p.session_id.as_deref(),
                            p.instance.as_deref(),
                        )
                })
            {
                self.set_paste_notice(tr(k::INPUT_PREPARING));
            }
            return;
        }
        let pending = if let Some(i) = self.recovery.text_submit_restore.iter().position(|p| {
            acceptance == "accepted"
                && p.phase == Delivery::Unknown
                && p.matches(id, payload)
                && p.message_id
                    .as_deref()
                    .is_none_or(|message| payload["messageId"].as_str() == Some(message))
                && p.recipient
                    .as_deref()
                    .is_none_or(|recipient| payload["recipient"].as_str() == Some(recipient))
        }) {
            Some(self.recovery.text_submit_restore.remove(i))
        } else {
            self.recovery
                .take_pending(id, payload, false)
                .or_else(|| self.recovery.take_pending(id, payload, true))
        };
        if let Some(pending) = pending {
            self.settle_draft(pending, payload, acceptance);
        } else if acceptance == "accepted" {
            if self.recovery.take_shell_slot(id, payload).is_some() {
                self.user_terminal.settle_request(id);
            }
        } else {
            self.restore_pending_shell_submit(payload);
        }
    }

    fn settle_draft(
        &mut self,
        mut pending: PendingDraft,
        payload: &serde_json::Value,
        acceptance: &str,
    ) {
        let current = self
            .restore_owner_is_current(pending.session_id.as_deref(), pending.instance.as_deref());
        self.close_input_target(&pending);
        let id = &pending.submission_id;
        let reason = payload["reason"].as_str().unwrap_or("");
        self.dirty = true;
        if acceptance == "accepted" {
            if current && (!reason.is_empty() || payload["evidence"].is_string()) {
                let message = match payload["evidence"].as_str() {
                    Some("withdrawn") => tr(k::INPUT_WITHDRAWN),
                    Some("queued") => tr(k::INPUT_QUEUED),
                    Some("user") => tr(k::INPUT_DELIVERED),
                    Some("claimed") => tr(k::INPUT_CLAIMED),
                    Some("ended") => tr(k::INPUT_RECORDED_TURN),
                    _ => tr(k::SUBMIT_ALREADY_ACCEPTED),
                };
                self.command_hint = Some(CommandHint::new(
                    format!("{message} [{id}] {reason}").trim_end().to_owned(),
                    if reason.is_empty() {
                        HintOutcome::Neutral
                    } else {
                        HintOutcome::Warning
                    },
                ));
            }
            if (payload["retainedImages"] != true && !pending.text_only)
                || pending.draft.chips.is_empty()
            {
                return;
            }
            pending.keep_images();
        } else {
            if acceptance != "unknown" && payload["restore"] == false {
                return;
            }
            if payload["restoreText"] == false && acceptance != "unknown" {
                if pending.draft.chips.is_empty() {
                    return;
                }
                pending.keep_images();
            } else {
                pending.phase = if acceptance == "unknown" {
                    Delivery::Unknown
                } else {
                    Delivery::Rejected {
                        can_send_text: payload["canSendText"] == true,
                    }
                };
                if !reason.is_empty() {
                    pending.reason = reason.into();
                }
                if current && pending.attachments && payload["notice"] != false {
                    self.set_paste_notice(if reason.is_empty() {
                        tr(k::PASTE_IMAGE_SUBMIT_FAILED)
                    } else {
                        reason
                    });
                } else if current && !pending.attachments {
                    self.command_hint = Some(CommandHint::new(
                        pending.rejection_hint(),
                        HintOutcome::Error,
                    ));
                }
            }
        }
        pending.recipient = payload["recipient"]
            .as_str()
            .map(str::to_owned)
            .or(pending.recipient);
        pending.message_id = payload["messageId"].as_str().map(str::to_owned);
        self.recovery.text_submit_restore.push(pending);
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
            submissions.remove(index);
        } else {
            submissions[index].accepted = true;
        }
    }

    /// A returned shell remains on the source entry. It can be moved back
    /// into an empty composer or edited without touching any newer input.
    pub(crate) fn restore_pending_shell_submit(&mut self, payload: &serde_json::Value) {
        let Some(sid) = payload.get("submissionId").and_then(|v| v.as_str()) else {
            return;
        };
        let Some(pending) = self.recovery.take_shell_slot(sid, payload) else {
            // 不匹配（更早的 pending 仍在途，或回执重复）：不碰任何 pending。
            return;
        };
        self.user_terminal.settle_request(sid);
        let unknown = payload["acceptance"] == "unknown";
        let reason = payload
            .get("reason")
            .and_then(|v| v.as_str())
            .unwrap_or_else(|| {
                tr(if unknown {
                    k::SUBMIT_ACCEPTANCE_UNKNOWN
                } else {
                    k::SHELL_SUBMIT_REJECTED
                })
            })
            .to_string();
        let owner_is_current = self
            .restore_owner_is_current(pending.session_id.as_deref(), pending.instance.as_deref());
        self.recovery.text_submit_restore.push(PendingDraft {
            submission_id: pending.submission_id,
            session_id: pending.session_id,
            instance: pending.instance,
            attempt: pending.attempt,
            draft: pending.draft,
            draft_instance: self.draft_instance,
            submitted_at: self.recovery.draft_edit_revision,
            command: false,
            attachments: false,
            phase: if unknown {
                Delivery::Unknown
            } else {
                Delivery::Shell
            },
            reason: reason.clone(),
            recipient: None,
            message_id: None,
            text_only: false,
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
            + self
                .recovery
                .text_submit_restore
                .iter()
                .filter(|p| p.attachments || p.phase == Delivery::Shell)
                .count()
    }

    /// Test hook: queued restore texts in arrival order (no composer touch).
    #[doc(hidden)]
    pub fn draft_restore_texts(&self) -> Vec<String> {
        self.recovery
            .draft_restore
            .iter()
            .map(|restore| restore.text.clone())
            .chain(
                self.recovery
                    .text_submit_restore
                    .iter()
                    .filter(|p| p.attachments || p.phase == Delivery::Shell)
                    .map(|p| p.draft.text.clone()),
            )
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
    fn reconnect_queries_only_lost_copies_on_the_exact_handle_without_resubmitting() {
        let mut model = TimelineModel::new();
        let shared = SharedState::new();
        bind(&mut model, "old", 1);
        model.note_text_submit("old-op".into(), "hidden".into());
        bind(&mut model, "new", 2);
        model.note_text_submit("new-op".into(), "lost link".into());
        model.note_shell_submit("shell".into(), "!date".into(), "date".into(), vec![], false);
        model.check_pending_submissions(&shared);
        let queries = shared.sink.lock().unwrap().drain();
        assert_eq!(queries.len(), 2);
        for (query, id) in queries.iter().zip(["new-op", "shell"]) {
            assert_eq!(query.r#type, "submission-check");
            assert_eq!(query.submission_id.as_deref(), Some(id));
            assert_eq!(query.attempt, Some(1));
            assert!(query.text.is_none() && query.line.is_none() && query.command.is_none());
            model.check_submission_status(&json!({
                "submissionId":id,"instance":"new","attempt":1,"acceptance":"unknown"
            }));
        }
        assert_eq!(model.recovery.text_submit_restore.len(), 2);
        assert!(
            model
                .recovery
                .text_submit_restore
                .iter()
                .all(|p| p.phase == Delivery::Unknown)
        );
        model.check_pending_submissions(&shared);
        assert!(shared.sink.lock().unwrap().drain().is_empty());
        assert_eq!(model.recovery.pending_text_submits.len(), 1);
        assert_eq!(
            model.recovery.pending_text_submits[0].submission_id,
            "old-op"
        );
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
        model.remember_submission(
            &TuiAction::submit_with_images("caption", vec![], Some("image".into())),
            DraftStash {
                text: "caption".into(),
                ..Default::default()
            },
        );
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
        model.remember_submission(
            &TuiAction::submit_with_images("caption", vec![], Some("image".into())),
            DraftStash {
                text: "caption".into(),
                ..Default::default()
            },
        );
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
