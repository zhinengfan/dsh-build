use super::pickers::transcript_model_label;
use super::*;

#[cfg(test)]
mod jobs_tests;
mod panel;
pub(crate) use panel::TeamPanel;
use panel::{Navigation, label, member_path};
pub(crate) use panel::{member_mode_label, transcript_activity_label};

/// The parent entry owns member operations even while another view is mounted.
#[derive(Clone, Hash, Eq, PartialEq)]
struct MemberKey {
    parent: Option<String>,
    instance: Option<String>,
    child: String,
}

impl MemberKey {
    fn new(root: &TimelineModel, child: String) -> Self {
        Self {
            parent: root.session_id.clone(),
            instance: root.instance.clone(),
            child,
        }
    }
}

struct MemberView {
    model: TimelineModel,
    textarea: TextArea,
    textarea_state: TextAreaState,
    pending: Option<String>,
    pending_attempt: u32,
    submitted_draft: Option<DraftStash>,
    revision: u64,
}

impl MemberView {
    fn note_pending(&mut self, id: String, attempt: u32, draft: Option<DraftStash>) {
        if self.pending.as_ref() == Some(&id) {
            self.pending_attempt = self.pending_attempt.max(attempt);
        } else {
            self.pending = Some(id);
            self.pending_attempt = attempt;
            self.submitted_draft = draft;
        }
    }
}

#[derive(Default)]
pub(crate) struct TeamWorkspace {
    members: HashMap<MemberKey, MemberView>,
    active: Option<MemberKey>,
    job_reader: Option<String>,
    opening: Option<(String, Option<super::composer_references::DraftKey>)>,
}

impl TeamWorkspace {
    pub(super) fn retire(
        &mut self,
        expired: impl Fn(Option<&str>) -> bool,
    ) -> Vec<submission_recovery::PendingDraft> {
        let mut copies = Vec::new();
        if self
            .active
            .as_ref()
            .is_some_and(|key| expired(key.instance.as_deref()))
        {
            self.active = None;
        }
        self.members.retain(|key, view| {
            if !expired(key.instance.as_deref()) {
                return true;
            }
            let instance = view.model.instance.clone();
            copies.extend(view.model.take_local_copies(
                &key.child,
                instance.as_deref(),
                Some(&view.textarea),
            ));
            if let Some(draft) = view.submitted_draft.take() {
                copies.push(view.model.local_draft(&key.child, draft));
            }
            false
        });
        copies
    }

    pub(super) fn check_pending_submissions(&self, root: &TimelineModel, shared: &SharedState) {
        for (key, view) in &self.members {
            if key.parent == root.session_id
                && key.instance == root.instance
                && let Some(id) = &view.pending
            {
                shared
                    .sink
                    .lock()
                    .unwrap()
                    .push(submission_recovery::submission_query(
                        id,
                        view.pending_attempt,
                        false,
                    ));
            }
        }
    }

    pub(super) fn collect_leave_drafts(&self, drafts: &mut submission_recovery::LeaveDrafts) {
        for (key, view) in &self.members {
            let id = &key.child;
            drafts.related(key.parent.as_deref(), |drafts| {
                drafts.collect(&view.model, &view.textarea, Some(id), None);
                if let Some(backup) = &view.submitted_draft {
                    drafts.add(
                        id,
                        ("member", &view.pending, view.pending_attempt, &backup.text),
                    );
                }
            });
        }
    }

    pub(crate) fn draft_for<'a>(
        &'a mut self,
        root: &'a mut TimelineModel,
        editor: &'a mut TextArea,
        key: &super::composer_references::DraftKey,
    ) -> Option<(&'a mut TimelineModel, &'a mut TextArea)> {
        if self.opening.is_some()
            || root.input_lock_alive()
            || root.resume_wait.active()
            || root.preview_window.is_some()
        {
            return None;
        }
        let transcript = root.transcript_open();
        if transcript && root.transcript.as_ref()?.opener.as_ref() != Some(key) {
            return None;
        }
        if root.draft_key().as_ref() == Some(key) {
            return self.active.is_none().then_some((root, editor));
        }
        let target = MemberKey::new(root, key.window.session_id.clone());
        if !transcript && self.active.as_ref() != Some(&target) {
            return None;
        }
        let member = self.members.get_mut(&target)?;
        if member.pending.is_some() || member.model.draft_key().as_ref() != Some(key) {
            return None;
        }
        Some((&mut member.model, &mut member.textarea))
    }

    pub(crate) fn current(&mut self) -> Option<(&mut TimelineModel, &mut TextArea)> {
        let view = self.members.get_mut(self.active.as_ref()?)?;
        Some((&mut view.model, &mut view.textarea))
    }

    /// Reconcile after input and snapshot changes. A click, tab switch, hidden
    /// panel or removed row must release exactly the reader that was visible.
    pub(super) fn sync_job_reader(&mut self, root: &mut TimelineModel, shared: &SharedState) {
        let Some(panel) = self
            .active
            .as_ref()
            .and_then(|id| self.members.get(id))
            .map_or(&*root, |view| &view.model)
            .team_panel
            .as_ref()
        else {
            return;
        };
        let next = panel.job_reader();
        if self.job_reader.as_deref() == next.map(|(_, _, request)| request) {
            return;
        }
        let (job, request) = match next {
            Some((id, key, request)) => (Some((id, key)), request.to_owned()),
            None => (None, self.job_reader.take().expect("reader was open")),
        };
        self.job_reader = job.map(|_| request.clone());
        shared
            .sink
            .lock()
            .unwrap()
            .push(panel.stamp(TuiAction::job_follow(job, request)));
    }

    pub(crate) fn render_parts(
        &mut self,
    ) -> Option<(&mut TimelineModel, &mut TextArea, &mut TextAreaState)> {
        let view = self.members.get_mut(self.active.as_ref()?)?;
        Some((
            &mut view.model,
            &mut view.textarea,
            &mut view.textarea_state,
        ))
    }

    pub(crate) fn note_opening(&mut self, action: &mut TuiAction, root: &TimelineModel) {
        if action.r#type != "subagent-transcript-open" {
            return;
        }
        if let Some(panel) = &root.team_panel {
            self.opening = action.child_session_id.clone().map(|child| {
                let opener = match &self.active {
                    Some(id) => self.members.get(id).and_then(|view| view.model.draft_key()),
                    None => root.draft_key(),
                };
                (child, opener)
            });
            action.session_id = Some(panel.board.work.session_id.clone());
            action.generation = i64::try_from(panel.board.work.generation).ok();
        }
    }

    fn navigate(&mut self, navigation: Navigation, root: &mut TimelineModel, shared: &SharedState) {
        match navigation {
            Navigation::Stay => {}
            Navigation::Root => {
                if let Some(id) = self
                    .opening
                    .take()
                    .map(|(id, _)| id)
                    .or_else(|| self.active.as_ref().map(|key| key.child.clone()))
                {
                    shared
                        .sink
                        .lock()
                        .unwrap()
                        .push(TuiAction::subagent_transcript_close(id));
                }
                self.active = None;
                if let Some(panel) = &mut root.team_panel {
                    panel.open = false;
                    panel.notice = None;
                    panel.reset_detail_scroll();
                }
                root.command_hint = None;
                root.dirty = true;
            }
            Navigation::Send(mut action) => {
                self.note_opening(&mut action, root);
                shared.sink.lock().unwrap().push(action);
            }
        }
    }

    fn sync_stop(model: &mut TimelineModel, allowed: bool) {
        let exists = model.commands.iter().any(|command| command.name == "stop");
        if allowed && !exists {
            model.commands.push(CommandDesc {
                name: "stop".into(),
                description: label("Stop this member's current turn", "停止当前成员本轮").into(),
                input_hint: None,
                submit_bare: true,
                requires_input: false,
                aliases: Vec::new(),
                takes_over_input: false,
            });
        } else if !allowed && exists {
            model.commands.retain(|command| command.name != "stop");
        }
    }

    fn update_model_label(model: &mut TimelineModel, events: &[PresentationEvent]) {
        if let Some(label) = transcript_model_label(events) {
            let snapshot = model.status_snapshot.get_or_insert_with(|| StatusSnapshot {
                as_of_seq: 0,
                revision: 0,
                values: Default::default(),
            });
            snapshot
                .values
                .insert("model".into(), serde_json::Value::String(label));
        }
    }

    pub(crate) fn apply(&mut self, ev: &PresentationEvent, root: &mut TimelineModel) -> bool {
        match ev.kind.as_str() {
            kind::SESSION_RESET => {
                // Only the host can prove an older parent has disappeared.
                // A background parent is still entitled to its member receipts.
                if let Some(live) = ev.payload["liveInstances"].as_array()
                    && live.contains(&ev.payload["instance"])
                {
                    for draft in
                        self.retire(|instance| !live.iter().any(|id| id.as_str() == instance))
                    {
                        root.keep_local_copy(draft);
                    }
                }
                self.job_reader = None;
                self.active = None;
                self.opening = None;
                root.team_panel = None;
                root.team_open_requested = false;
            }
            kind::JOB_DETAIL_OUTPUT => {
                if let Some((model, _)) = self.current() {
                    if let Some(panel) = &mut model.team_panel {
                        model.dirty |= panel.apply_job_output(&ev.payload);
                        root.dirty |= model.dirty;
                    }
                    return true;
                }
            }
            kind::WORK_SURFACE_SNAPSHOT => {
                root.apply(ev);
                if let Some(board) = root
                    .team_panel
                    .as_ref()
                    .map(|panel| Arc::clone(&panel.board))
                    && let Some(key) = &self.active
                {
                    if let Some(member) = board.interactive(&key.child) {
                        if let Some((model, _)) = self.current() {
                            Self::sync_stop(model, member.can_stop);
                            TeamPanel::sync(model, board);
                        }
                    } else {
                        // Keep the draft with its parent instance, but revoke the editor immediately.
                        self.active = None;
                        if let Some(panel) = &mut root.team_panel {
                            panel.open();
                        }
                    }
                }
                return true;
            }
            kind::SUBAGENT_TRANSCRIPT => {
                let Some(snapshot) = parse_transcript(&ev.payload) else {
                    return false;
                };
                let Some(panel) = &mut root.team_panel else {
                    return false;
                };
                if snapshot.parent_session_id != panel.board.work.session_id
                    || snapshot.generation != panel.board.work.generation
                    || self.opening.as_ref().map(|(id, _)| id) != Some(&snapshot.child_session_id)
                {
                    return true;
                }
                let (_, opener) = self.opening.take().unwrap();
                panel.open = false;
                let member = panel
                    .board
                    .interactive(&snapshot.child_session_id)
                    .filter(|_| {
                        snapshot.mode == "continuable"
                            && ev.payload.get("interactive").and_then(|v| v.as_bool()) == Some(true)
                    });
                let Some(member) = member else {
                    self.active = None;
                    let previous = root.transcript.as_ref().map(|t| t.opening);
                    root.apply(ev);
                    if let Some(transcript) = &mut root.transcript
                        && Some(transcript.opening) != previous
                    {
                        transcript.opener = opener;
                    }
                    return true;
                };
                let can_stop = member.can_stop;
                let id = snapshot.child_session_id;
                let board = panel.board.clone();
                let key = MemberKey::new(root, id.clone());
                let view = self
                    .members
                    .entry(key.clone())
                    .or_insert_with(|| MemberView {
                        model: TimelineModel::new(),
                        textarea: TextArea::new(),
                        textarea_state: TextAreaState::default(),
                        pending: None,
                        pending_attempt: crate::dto::INITIAL_ATTEMPT,
                        submitted_draft: None,
                        revision: 0,
                    });
                let child_model = &mut view.model;
                let anchor = child_model.presentation.anchor();
                let follow = child_model.presentation.follow();
                let top = child_model.presentation.scroll_top();
                let selected = child_model.presentation.selected_id();
                child_model.presentation = PresentationModel::new();
                child_model
                    .presentation
                    .set_display_preset(root.presentation.display_preset());
                child_model
                    .presentation
                    .set_display_items(root.presentation.display_items());
                child_model
                    .presentation
                    .set_tz_offset_minutes(root.presentation.tz_offset_minutes());
                child_model.draft_instance = super::composer_references::next_instance();
                child_model.session_id = Some(id.clone());
                child_model.generation = Some(snapshot.generation);
                child_model.screen_mode = ScreenMode::Fullscreen;
                child_model.commands = root
                    .commands
                    .iter()
                    .filter(|command| matches!(command.name.as_str(), "rename" | "team"))
                    .cloned()
                    .collect();
                Self::sync_stop(child_model, can_stop);
                child_model.apply_resync_snapshot(&snapshot.events);
                if let Some(theme) = snapshot
                    .theme
                    .as_deref()
                    .and_then(crate::theme::ThemeId::parse)
                {
                    child_model.theme = theme;
                }
                Self::update_model_label(child_model, &snapshot.events);
                child_model
                    .presentation
                    .restore_view(selected, anchor, follow, top);
                TeamPanel::sync(child_model, board.clone());
                if let Some(panel) = &mut child_model.team_panel {
                    panel.open = false;
                    panel.notice = None;
                    panel.member_path = member_path(&board, &id);
                }
                view.revision = snapshot.revision;
                self.active = Some(key);
                root.dirty = true;
                return true;
            }
            kind::SUBAGENT_TRANSCRIPT_UPDATE
                if ev
                    .payload
                    .get("interactive")
                    .and_then(|value| value.as_bool())
                    == Some(true) =>
            {
                if let Some(update) = parse_transcript_update(&ev.payload)
                    && root.session_id() == Some(&update.parent_session_id)
                    && root.generation == Some(update.generation)
                    && let Some(key) = &self.active
                    && key.child == update.child_session_id
                    && let Some(view) = self.members.get_mut(key)
                    && update.revision > view.revision
                {
                    Self::update_model_label(&mut view.model, &update.events);
                    for event in &update.events {
                        view.model.apply(event);
                    }
                    if let Some(theme) = update
                        .theme
                        .as_deref()
                        .and_then(crate::theme::ThemeId::parse)
                    {
                        view.model.theme = theme;
                    }
                    view.revision = update.revision;
                }
                return true;
            }
            "member_queue" => {
                if root.session_id() == payload_str(&ev.payload, "sessionId").as_deref()
                    && root.generation
                        == ev
                            .payload
                            .get("generation")
                            .and_then(|value| value.as_u64())
                    && self.active.as_ref().map(|key| key.child.as_str())
                        == payload_str(&ev.payload, "childSessionId").as_deref()
                    && let Some((model, _)) = self.current()
                {
                    let mut queue = ev.clone();
                    queue.kind = kind::SUBMISSION_QUEUE.into();
                    model.apply(&queue);
                }
                return true;
            }
            "member_receipt" | kind::SUBMISSION_STATUS => {
                let direct = ev.kind == "member_receipt";
                let (parent, child) = if direct {
                    (
                        ev.payload["sessionId"].as_str(),
                        ev.payload["childSessionId"].as_str(),
                    )
                } else {
                    (ev.session_id.as_deref(), ev.payload["recipient"].as_str())
                };
                let Some(id) = ev.payload["submissionId"].as_str() else {
                    return direct;
                };
                let Some((key, view)) = self.members.iter_mut().find(|(key, view)| {
                    key.parent == root.session_id
                        && key.instance == root.instance
                        && view.pending.as_deref() == Some(id)
                }) else {
                    return direct;
                };
                let status = ev.payload["acceptance"].as_str();
                let unknown = status == Some("unknown");
                if parent != root.session_id()
                    || (child != Some(&key.child) && (child.is_some() || direct || !unknown))
                    || !submission_recovery::matches_receipt(
                        root.instance.as_deref(),
                        view.pending_attempt,
                        &ev.payload,
                    )
                {
                    return true;
                }
                let accepted = if direct {
                    ev.payload["accepted"].as_bool()
                } else {
                    match status {
                        Some("accepted") => Some(true),
                        Some("not-accepted") => Some(false),
                        _ => None,
                    }
                };
                if !unknown && accepted.is_none() {
                    return true;
                }
                view.pending = None;
                if let Some(backup) = view.submitted_draft.take() {
                    if unknown {
                        root.keep_unknown_member(
                            key.child.clone(),
                            id.to_owned(),
                            view.pending_attempt,
                            backup,
                            &ev.payload,
                        );
                        view.model
                            .set_paste_notice(tr(k::SUBMIT_ACCEPTANCE_UNKNOWN));
                    } else if accepted == Some(false) {
                        view.model.apply_draft_stash(&mut view.textarea, backup);
                        view.model.set_paste_notice(
                            payload_str(&ev.payload, "reason")
                                .unwrap_or_else(|| label("Input rejected", "输入被拒绝").into()),
                        );
                    }
                }
                view.model.dirty = true;
                return true;
            }
            // Job snapshots already carry the request clock and actual outcome.
            // A sticky Team notice would outlive settlement on returning to the list.
            "work_surface_notice" if ev.payload.get("jobId").is_some() => return true,
            kind::WORK_SURFACE_ERROR if ev.payload.get("jobId").is_some() => {
                let model = self.current().map_or(&mut *root, |(model, _)| model);
                if let Some(panel) = &mut model.team_panel {
                    model.dirty |= panel.apply_job_error(&ev.payload);
                }
                root.dirty = true;
            }
            "work_surface_notice" => {
                if let Some(message) = payload_str(&ev.payload, "message") {
                    root.set_transient_notice(&message);
                    if let Some(panel) = &mut root.team_panel {
                        panel.notice = Some(message.clone());
                    }
                    if let Some((model, _)) = self.current() {
                        model.set_transient_notice(&message);
                    }
                }
                return true;
            }
            kind::WORK_SURFACE_ERROR => {
                if payload_str(&ev.payload, "operation").as_deref() == Some("transcript") {
                    self.opening = None;
                }
                if let Some((model, _)) = self.current()
                    && let Some(message) = payload_str(&ev.payload, "message")
                {
                    model.set_paste_notice(&message);
                    if let Some(panel) = &mut model.team_panel {
                        panel.notice = Some(message.into());
                    }
                }
            }
            _ => {}
        }
        false
    }

    pub(crate) fn key(
        &mut self,
        key: &KeyEvent,
        root: &mut TimelineModel,
        shared: &SharedState,
    ) -> bool {
        if self.active.is_none() {
            return false;
        }
        let member = self.active.as_ref().expect("active member id");
        let id = member.child.clone();
        let view = self.members.get_mut(member).expect("active member view");
        let model = &mut view.model;
        if super::forward_terminal_key(key, shared, model) {
            return true;
        }
        if super::input::is_quit_key(key) {
            super::handle_live_key(key, shared, &mut view.textarea, model);
            root.dirty = true;
            return true;
        }
        let Some((surface, raw)) = model.sheet.runtime.key(*key) else {
            return true;
        };
        let key = &raw;
        if surface == super::ui_runtime::UiSurface::Sheet(super::modal_sheet::ModalLayer::Team) {
            let feedback = watch_feedback(model, surface);
            if model.handle_sheet_help_key(super::modal_sheet::ModalLayer::Team, key) {
                if let Some((shown, changed)) = feedback
                    && changed(model)
                {
                    model.dismiss_toast_after(Some(shown));
                }
                root.dirty = true;
                return true;
            }
            let panel = model.team_panel.as_mut().unwrap();
            let navigation = panel.key(key);
            if !panel.is_open() {
                model.command_hint = None;
            }
            model.dirty = true;
            root.dirty = true;
            if let Some((shown, changed)) = feedback
                && (!matches!(navigation, Navigation::Stay) || changed(model))
            {
                model.dismiss_toast_after(Some(shown));
            }
            self.navigate(navigation, root, shared);
            return true;
        }
        if view.pending.is_some() && key.code != KeyCode::Esc {
            return true;
        }

        let backup =
            (key.code == KeyCode::Enter).then(|| model.capture_editor_draft(&view.textarea));
        let count = shared.sink.lock().unwrap().stats().durable_pending;
        super::handle_routed_key(surface, key, shared, &mut view.textarea, model);
        let actions = shared.sink.lock().unwrap().take_durable_since(count);
        let panel = model.team_panel.as_mut().expect("member Team panel");
        let leave = std::mem::take(&mut panel.leave_requested);
        let mut pending = None;
        for mut action in actions {
            let command = action.line.as_deref().unwrap_or_default().trim();
            match (action.r#type.as_str(), command) {
                ("submit", _) => action.r#type = "member-submit".into(),
                ("command-submit", "/stop") | ("cancel", _)
                    if panel
                        .board
                        .interactive(&id)
                        .is_some_and(|member| member.can_stop) =>
                {
                    let mut cancel = TuiAction::subagent_interrupt(&id);
                    cancel.r#type = "member-cancel".into();
                    shared.sink.lock().unwrap().push(panel.stamp(cancel));
                    continue;
                }
                ("command-submit", "/team") => {
                    panel.open = true;
                    continue;
                }
                ("command-submit", line) if line.starts_with("/rename ") => {
                    action.text = Some(line["/rename ".len()..].trim().to_owned());
                    action.r#type = "member-rename".into();
                }
                ("copy", _) | ("quit", _) => {
                    shared.sink.lock().unwrap().push(action);
                    continue;
                }
                _ => {
                    if let Some(backup) = backup.clone() {
                        model.apply_draft_stash(&mut view.textarea, backup);
                    }
                    model.set_paste_notice(label(
                        "This action is unavailable in a member conversation",
                        "成员会话不支持此操作",
                    ));
                    break;
                }
            }
            let Some(submission_id) = action.submission_id.as_ref() else {
                if let Some(backup) = backup {
                    model.apply_draft_stash(&mut view.textarea, backup);
                }
                break;
            };
            action.child_session_id = Some(id.clone());
            pending = Some((
                submission_id.clone(),
                action.attempt.unwrap_or(crate::dto::INITIAL_ATTEMPT),
                backup.clone(),
            ));
            shared.sink.lock().unwrap().push(panel.stamp(action));
        }
        model.dirty = true;
        if let Some((id, attempt, draft)) = pending {
            view.note_pending(id, attempt, draft);
        }
        if leave {
            self.navigate(Navigation::Root, root, shared);
        }
        root.dirty = true;
        true
    }

    pub(crate) fn paste(&mut self, text: &str, root: &mut TimelineModel) -> bool {
        let Some(view) = self.active.as_ref().and_then(|id| self.members.get_mut(id)) else {
            return false;
        };
        if view.pending.is_none()
            && let Some((surface, text)) = view.model.sheet.runtime.paste(text.to_owned())
        {
            super::paste::handle_routed_paste(surface, &text, &mut view.textarea, &mut view.model);
            root.dirty |= view.model.dirty;
        }
        true
    }

    pub(crate) fn apply_probe(
        &mut self,
        probe: &PendingPasteProbe,
        outcome: PasteProbeOutcome,
    ) -> Option<PasteProbeOutcome> {
        if let Some(view) = self
            .active
            .as_ref()
            .filter(|key| Some(&key.child) == probe.session_id.as_ref())
            .and_then(|key| self.members.get_mut(key))
            && view.model.generation == probe.generation
        {
            if view.pending.is_none() {
                probe.apply(&mut view.textarea, &mut view.model, outcome);
            }
            None
        } else {
            Some(outcome)
        }
    }

    pub(crate) fn mouse(
        &mut self,
        mouse: &MouseEvent,
        root: &mut TimelineModel,
        shared: &SharedState,
    ) -> bool {
        let member = self.active.is_some();
        let model = self.current().map_or(&mut *root, |(model, _)| model);
        if model.handle_shortcuts_mouse(mouse) {
            root.dirty = true;
            return true;
        }
        let team_is_top = model.sheet.runtime.surface
            == super::ui_runtime::UiSurface::Sheet(super::modal_sheet::ModalLayer::Team);
        use super::modal_sheet::ModalLayer::Team;
        use super::ui_runtime::UiIntent;
        if team_is_top {
            let feedback = watch_feedback(model, model.sheet.runtime.surface);
            let help = model.sheet.help == Some(Team);
            let navigation = match model.sheet_pointer(mouse, Team) {
                Some(UiIntent::Help) => {
                    model.toggle_sheet_help(Team);
                    Navigation::Stay
                }
                Some(UiIntent::Scroll(delta)) if help => {
                    model.sheet.scroll_help(delta);
                    Navigation::Stay
                }
                Some(intent) if !help => {
                    let panel = model.team_panel.as_mut().expect("open team panel");
                    let navigation = match intent {
                        UiIntent::Dismiss => {
                            panel.outside_close();
                            Navigation::Stay
                        }
                        UiIntent::ScopeTab(index) => {
                            panel.select_tab(index);
                            Navigation::Stay
                        }
                        UiIntent::TeamRow(id) => panel.click_row(&id),
                        UiIntent::Scroll(delta) => {
                            panel.scroll_rows(delta);
                            Navigation::Stay
                        }
                        _ => Navigation::Stay,
                    };
                    if !panel.is_open() {
                        model.command_hint = None;
                    }
                    navigation
                }
                _ => Navigation::Stay,
            };
            if let Some((shown, changed)) = feedback
                && (!matches!(navigation, Navigation::Stay) || changed(model))
            {
                model.dismiss_toast_after(Some(shown));
            }
            root.dirty = true;
            self.navigate(navigation, root, shared);
            return true;
        }
        if member && let Some((model, editor, state)) = self.render_parts() {
            if matches!(
                model.sheet.runtime.surface,
                super::ui_runtime::UiSurface::Sheet(_)
            ) {
                super::runtime::dispatch_chat_mouse(model, *mouse, editor, state, shared);
            } else if let Some(intent) = model.sheet.runtime.mouse(*mouse) {
                match intent {
                    UiIntent::TeamMember(id) => {
                        if let Some(navigation) = model
                            .team_panel
                            .as_ref()
                            .and_then(|panel| panel.select_member(&id))
                        {
                            root.quit_confirm_armed = None;
                            self.navigate(navigation, root, shared);
                        }
                    }
                    intent => {
                        if let Some(action) = super::runtime::dispatch_workspace_intent(
                            model, *mouse, intent, editor, state,
                        ) {
                            if action.r#type == "copy" {
                                shared.sink.lock().unwrap().push(action);
                            }
                        }
                        model.dirty = true;
                    }
                }
            }
            root.dirty = true;
        }
        member
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn control(kind: &str, payload: serde_json::Value) -> PresentationEvent {
        PresentationEvent::new(u32::MAX, kind, payload).with_control(true)
    }

    fn member_board(mode: &str, status: &str) -> PresentationEvent {
        control(
            kind::WORK_SURFACE_SNAPSHOT,
            json!({
                "sessionId": "root", "generation": 3, "revision": 1, "initial": false, "jobs": [],
                "subagents": [{
                    "kind":"child","id":"member","parentId":"root","depth":1,
                    "label":"Scoped member","mode":mode,"activity":status,
                    "canSend":mode == "continuable", "canStop":mode == "continuable" && status == "running"
                }],
                "team":{"enabled":true,"available":true,"saving":false,"tasks":[]}
            }),
        )
    }

    fn open_reader(
        workspace: &mut TeamWorkspace,
        root: &mut TimelineModel,
        editor: &mut TextArea,
        shared: &SharedState,
        mode: &str,
        interactive: bool,
    ) {
        root.apply(&control(kind::TASKS_PANE_OPEN, json!({})));
        super::super::handle_key(
            &KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            shared,
            editor,
            root,
        );
        let mut actions = shared.sink.lock().unwrap().drain();
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].r#type, "subagent-transcript-open");
        assert_eq!(actions[0].child_session_id.as_deref(), Some("member"));
        workspace.note_opening(&mut actions[0], root);
        let projected = if mode == "external" {
            json!({
                "seq":0,"kind":"user_message","payload":{"content":"receipt body"},
                "display":{"item":"user","label":"receipt summary","body":"receipt body",
                    "raw":{"source":{"kind":"subagent-settled","stopReason":"completed","senderSessionId":"member"}}}
            })
        } else {
            json!({"seq":0,"kind":"user_message","payload":{"content":"historical message"}})
        };
        let snapshot = control(
            kind::SUBAGENT_TRANSCRIPT,
            json!({
                "parentSessionId":"root","childSessionId":"member","generation":3,"revision":1,
                "mode":mode,"label":"Scoped member","activity":"idle","interactive":interactive,
                "events":[projected]
            }),
        );
        if !workspace.apply(&snapshot, root) {
            root.apply(&snapshot);
        }
    }

    #[test]
    fn external_receipt_and_historical_one_shot_enter_the_read_only_reader() {
        for mode in ["external", "one-shot"] {
            let mut workspace = TeamWorkspace::default();
            let mut root = TimelineModel::new();
            let mut editor = TextArea::new();
            let shared = SharedState::new();
            workspace.apply(&member_board(mode, "idle"), &mut root);
            root.apply(&control(
                kind::DISPLAY_CONFIG,
                json!({"items":{"user":true}}),
            ));
            editor.set_text("root draft");
            open_reader(&mut workspace, &mut root, &mut editor, &shared, mode, false);
            assert!(workspace.current().is_none());
            assert!(root.transcript_open());
            let rows = root
                .transcript_lines(80, 12)
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n");
            if mode == "external" {
                assert!(rows.contains("receipt summary"), "{rows}");
                assert!(rows.contains("receipt body"), "{rows}");
            } else {
                assert!(rows.contains("historical message"), "{rows}");
            }
            for key in [
                KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
                KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL),
                KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            ] {
                super::super::handle_key(&key, &shared, &mut editor, &mut root);
            }
            assert!(shared.sink.lock().unwrap().is_empty());
            super::super::handle_key(
                &KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
                &shared,
                &mut editor,
                &mut root,
            );
            assert!(!root.transcript_open());
            assert!(root.team_panel.as_ref().unwrap().is_open());
            let actions = shared.sink.lock().unwrap().drain();
            assert_eq!(actions.len(), 1);
            assert_eq!(actions[0].r#type, "subagent-transcript-close");
            assert_eq!(editor.text(), "root draft");
        }
    }

    #[test]
    fn active_editor_and_stop_follow_the_current_member_authority() {
        let mut workspace = TeamWorkspace::default();
        let mut root = TimelineModel::new();
        root.session_id = Some("root".into());
        root.generation = Some(3);
        let mut editor = TextArea::new();
        let shared = SharedState::new();
        workspace.apply(&member_board("continuable", "idle"), &mut root);
        open_reader(
            &mut workspace,
            &mut root,
            &mut editor,
            &shared,
            "continuable",
            true,
        );
        let stop_count = |workspace: &mut TeamWorkspace| {
            workspace
                .current()
                .unwrap()
                .0
                .commands
                .iter()
                .filter(|cmd| cmd.name == "stop")
                .count()
        };
        assert_eq!(stop_count(&mut workspace), 0);
        let mut running = member_board("continuable", "running");
        for revision in [2, 3] {
            running.payload["revision"] = json!(revision);
            workspace.apply(&running, &mut root);
            assert_eq!(stop_count(&mut workspace), 1);
        }
        let mut idle = member_board("continuable", "idle");
        idle.payload["revision"] = json!(4);
        workspace.apply(&idle, &mut root);
        assert_eq!(stop_count(&mut workspace), 0);
        let key = workspace.active.clone().unwrap();
        workspace
            .current()
            .unwrap()
            .1
            .set_text("retain member draft");
        idle.payload["revision"] = json!(5);
        idle.payload["subagents"][0]["canSend"] = json!(false);
        workspace.apply(&idle, &mut root);
        assert!(workspace.current().is_none());
        assert!(root.team_panel.as_ref().unwrap().is_open());
        assert_eq!(
            workspace.members[&key].textarea.text(),
            "retain member draft"
        );
        assert!(shared.sink.lock().unwrap().is_empty());
        open_reader(
            &mut workspace,
            &mut root,
            &mut editor,
            &shared,
            "continuable",
            true,
        );
        assert!(
            workspace.current().is_none(),
            "stale transcript cannot restore permission"
        );
        assert!(root.transcript_open());
    }

    #[test]
    fn fork_seed_closes_the_inherited_turn_without_a_failure_or_success_notice() {
        let reason = json!({"kind":"forked"});
        assert_eq!(
            crate::fullscreen::turn_outcome(&reason),
            crate::fullscreen::TurnOutcome::Neutral
        );
        assert!(crate::fullscreen::failure_block(&reason).is_none());
        assert!(crate::fullscreen::failure_block(&json!({"kind":"future-unknown"})).is_some());
    }

    #[test]
    fn member_theme_follows_its_versioned_control_without_recoloring_the_root() {
        use crate::theme::ThemeId;

        let mut workspace = TeamWorkspace::default();
        let mut root = TimelineModel::new();
        root.session_id = Some("root".into());
        root.generation = Some(3);
        root.theme = ThemeId::Gruvbox;
        workspace.apply(&member_board("continuable", "idle"), &mut root);
        let mut opener = TuiAction::subagent_transcript_open("member");
        workspace.note_opening(&mut opener, &root);

        let transcript = |kind, revision, theme| {
            control(
                kind,
                json!({
                    "parentSessionId":"root", "childSessionId":"member", "generation":3,
                    "revision":revision, "theme":theme, "mode":"continuable",
                    "interactive":true, "activity":"idle", "events":[]
                }),
            )
        };
        assert!(workspace.apply(&transcript(kind::SUBAGENT_TRANSCRIPT, 2, "nord"), &mut root,));
        assert_eq!(workspace.current().unwrap().0.theme, ThemeId::Nord);
        assert!(workspace.apply(
            &transcript(kind::SUBAGENT_TRANSCRIPT_UPDATE, 4, "terminal"),
            &mut root,
        ));
        assert!(workspace.apply(
            &transcript(kind::SUBAGENT_TRANSCRIPT_UPDATE, 3, "catppuccin"),
            &mut root,
        ));
        assert_eq!(workspace.current().unwrap().0.theme, ThemeId::Terminal);
        assert_eq!(root.theme, ThemeId::Gruvbox);
    }

    #[test]
    fn member_reopens_with_root_timezone() {
        let mut workspace = TeamWorkspace::default();
        let mut root = TimelineModel::new();
        root.session_id = Some("root".into());
        root.generation = Some(3);
        root.presentation.set_tz_offset_minutes(-480);
        workspace.apply(&member_board("continuable", "idle"), &mut root);
        let snapshot = control(
            kind::SUBAGENT_TRANSCRIPT,
            json!({
                "parentSessionId":"root", "childSessionId":"member", "generation":3,
                "revision":1, "mode":"continuable", "interactive":true,
                "activity":"idle", "events":[]
            }),
        );
        for _ in 0..2 {
            let mut opener = TuiAction::subagent_transcript_open("member");
            workspace.note_opening(&mut opener, &root);
            assert!(workspace.apply(&snapshot, &mut root));
            assert_eq!(
                workspace
                    .current()
                    .unwrap()
                    .0
                    .presentation
                    .tz_offset_minutes(),
                -480
            );
            workspace.active = None;
        }
    }

    #[test]
    fn member_result_belongs_to_the_parent_entry_even_after_rebinding() {
        let mut workspace = TeamWorkspace::default();
        let mut root = TimelineModel::new();
        let mut editor = TextArea::new();
        let shared = SharedState::new();
        let reset = |instance, generation| {
            control(
                kind::SESSION_RESET,
                json!({"sessionId":"root","instance":instance,"generation":generation}),
            )
        };
        root.apply(&reset("source", 3));
        shared
            .sink
            .lock()
            .unwrap()
            .bind(Some("root"), Some("source"), Some(3));
        workspace.apply(&member_board("continuable", "idle"), &mut root);
        open_reader(
            &mut workspace,
            &mut root,
            &mut editor,
            &shared,
            "continuable",
            true,
        );
        render_for_mouse(workspace.current().unwrap().0, 100, 30);
        workspace.current().unwrap().1.set_text("member draft");
        workspace.key(
            &KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &mut root,
            &shared,
        );
        let action = shared.sink.lock().unwrap().drain().pop().unwrap();
        assert_eq!(action.r#type, "member-submit");
        assert_eq!(action.origin.unwrap().pane, crate::dto::Pane::Member);
        let pending = MemberKey::new(&root, "member".into());
        let receipt = |instance, attempt| {
            control(
                "member_receipt",
                json!({
                    "sessionId":"root", "childSessionId":"member", "generation":3,
                    "submissionId":action.submission_id, "instance":instance, "attempt":attempt,
                    "accepted":true
                }),
            )
        };
        let other = reset("other", 4);
        workspace.apply(&other, &mut root);
        root.apply(&other);
        workspace.check_pending_submissions(&root, &shared);
        assert!(shared.sink.lock().unwrap().drain().is_empty());
        workspace.apply(&receipt("source", 1), &mut root);
        workspace.apply(&receipt("other", 1), &mut root);
        assert!(workspace.members[&pending].pending.is_some());
        let back = reset("source", 5);
        workspace.apply(&back, &mut root);
        root.apply(&back);
        shared
            .sink
            .lock()
            .unwrap()
            .bind(Some("root"), Some("source"), Some(5));
        workspace.check_pending_submissions(&root, &shared);
        let queries = shared.sink.lock().unwrap().drain();
        assert_eq!(queries.len(), 1);
        assert_eq!(queries[0].r#type, "submission-check");
        assert_eq!(queries[0].submission_id, action.submission_id);
        let status = |recipient, acceptance| {
            let mut event = control(
                kind::SUBMISSION_STATUS,
                json!({"recipient":recipient,"acceptance":acceptance,"instance":"source",
                    "submissionId":action.submission_id,"attempt":1}),
            );
            event.session_id = Some("root".into());
            event
        };
        workspace.apply(&status("other-child", "accepted"), &mut root);
        workspace.apply(&status("member", "pending"), &mut root);
        workspace.apply(&receipt("source", 2), &mut root);
        assert!(workspace.members[&pending].pending.is_some());
        workspace.apply(&status("member", "accepted"), &mut root);
        assert!(workspace.members[&pending].pending.is_none());
        let view = workspace.members.get_mut(&pending).unwrap();
        for attempt in [1, 2, 1] {
            view.note_pending(action.submission_id.clone().unwrap(), attempt, None);
        }
        assert_eq!(view.pending_attempt, 2);
        for attempt in [0, 1, 3] {
            workspace.apply(&receipt("source", attempt), &mut root);
            assert!(workspace.members[&pending].pending.is_some());
        }
        workspace.apply(&receipt("source", 2), &mut root);
        assert!(workspace.members[&pending].pending.is_none());
        let mut quit = TuiAction::quit();
        root.attach_leave_drafts(&editor, &workspace, &mut quit, None);
        assert!(
            quit.values.is_none(),
            "no duplicate pending copy in the member composer"
        );
        workspace
            .members
            .get_mut(&pending)
            .unwrap()
            .textarea
            .set_text("unsubmitted");
        let mut other = reset("replacement", 6);
        other.payload["liveInstances"] = json!(["source", "replacement"]);
        workspace.apply(&other, &mut root);
        assert!(workspace.members.contains_key(&pending));
        other.payload["liveInstances"] = json!(["replacement"]);
        workspace.apply(&other, &mut root);
        assert!(workspace.members.is_empty());
        root.attach_leave_drafts(&editor, &workspace, &mut quit, None);
        assert_eq!(json!(quit.values)["draftSessions"], json!(["member"]));
    }

    #[test]
    fn hidden_member_draft_edits_invalidate_quit_confirmation() {
        let mut workspace = TeamWorkspace::default();
        let mut root = TimelineModel::new();
        let mut editor = TextArea::new();
        let shared = SharedState::new();
        workspace.apply(&member_board("continuable", "idle"), &mut root);
        open_reader(
            &mut workspace,
            &mut root,
            &mut editor,
            &shared,
            "continuable",
            true,
        );
        let (_, member) = workspace.current().unwrap();
        member.set_text("private message");
        workspace.active = None;
        let quit = |team: &TeamWorkspace| {
            let mut action = TuiAction::quit();
            root.attach_leave_drafts(&editor, team, &mut action, None);
            json!(action.values)
        };
        let before = quit(&workspace);
        assert_eq!(before["draftSessions"], json!(["member"]));
        assert_eq!(before, quit(&workspace));
        let view = workspace
            .members
            .get_mut(&MemberKey::new(&root, "member".into()))
            .unwrap();
        view.textarea.set_text("private revision");
        view.model.sync_composer_after_edit(&view.textarea);
        let after = quit(&workspace);
        assert_ne!(after, before);
        assert_eq!(after["draftSessions"], before["draftSessions"]);
        assert!(!after.to_string().contains("private"));
    }

    #[test]
    fn editing_the_root_queue_is_independent_of_the_member_composer() {
        let mut workspace = TeamWorkspace::default();
        let mut root = TimelineModel::new();
        let mut editor = TextArea::new();
        let shared = SharedState::new();
        workspace.apply(&member_board("continuable", "idle"), &mut root);
        root.apply(&control(
            kind::SUBMISSION_QUEUE,
            json!({"items":[{
                "id":"p1","kind":"prompt","state":"queued","summary":"original row",
                "cancellable":true,"steerable":false
            }]}),
        ));
        root.queue_mut().open();
        editor.set_text("root saved draft");
        root.apply(&control(
            kind::QUEUE_EDIT_LOAD,
            json!({"id":"p1","text":"original row"}),
        ));
        assert!(root.consume_queue_edit_load(&mut editor));
        let root_key = KeyEvent::new(KeyCode::Char('!'), KeyModifiers::NONE);
        super::super::handle_key(&root_key, &shared, &mut editor, &mut root);
        let revised_row = editor.text().to_owned();
        super::super::runtime::reconcile_editor(&mut root, &mut editor);
        assert!(
            shared.sink.lock().unwrap().drain().is_empty(),
            "uncommitted edits stay local"
        );

        open_reader(
            &mut workspace,
            &mut root,
            &mut editor,
            &shared,
            "continuable",
            true,
        );
        let mut terminal = Terminal::new(
            crate::tui::tests::transcript_mouse_recovery_tests::WritableBackend {
                inner: ratatui::backend::TestBackend::new(100, 30),
            },
        )
        .unwrap();
        let (member, member_editor, state) = workspace.render_parts().unwrap();
        render_frame(&mut terminal, member, member_editor, state, true).unwrap();
        assert!(workspace.paste("member draft", &mut root));
        for key in ['c', 's'] {
            assert!(workspace.key(
                &KeyEvent::new(KeyCode::Char(key), KeyModifiers::CONTROL),
                &mut root,
                &shared,
            ));
        }
        assert_eq!(workspace.current().unwrap().1.text(), "member draft");
        assert!(shared.sink.lock().unwrap().is_empty());
        let esc = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
        assert!(workspace.key(&esc, &mut root, &shared));
        assert!(workspace.current().is_none());
        assert_eq!(editor.text(), revised_row);
        assert!(root.queue_editing().is_some());
        let actions = shared.sink.lock().unwrap().drain();
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].r#type, "subagent-transcript-close");

        super::super::handle_key(&esc, &shared, &mut editor, &mut root);
        let actions = shared.sink.lock().unwrap().drain();
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].r#type, "queue-edit-sync");
        assert_eq!(actions[0].scope.as_deref(), Some("final-changed"));
        assert_eq!(actions[0].text.as_deref(), Some(revised_row.as_str()));
        assert_eq!(editor.text(), "root saved draft");
        assert!(root.queue_editing().is_none());
        assert!(root.queue_has_keyboard());
        assert_eq!(root.queue().selected_id(), Some("p1"));
    }

    fn render_for_mouse(root: &mut TimelineModel, width: u16, height: u16) {
        let mut terminal = Terminal::new(
            crate::tui::tests::transcript_mouse_recovery_tests::WritableBackend {
                inner: ratatui::backend::TestBackend::new(width, height),
            },
        )
        .unwrap();
        let mut editor = TextArea::new();
        let mut state = TextAreaState::default();
        render_frame(&mut terminal, root, &mut editor, &mut state, true).unwrap();
    }

    fn click_at(workspace: &mut TeamWorkspace, root: &mut TimelineModel, x: u16, y: u16) {
        let shared = SharedState::new();
        let mouse = crossterm::event::MouseEvent {
            kind: crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left),
            column: x,
            row: y,
            modifiers: KeyModifiers::NONE,
        };
        assert!(workspace.mouse(&mouse, root, &shared));
    }

    fn render_for_mouse_rows(root: &mut TimelineModel, width: u16, height: u16) -> Vec<String> {
        let mut terminal = Terminal::new(
            crate::tui::tests::transcript_mouse_recovery_tests::WritableBackend {
                inner: ratatui::backend::TestBackend::new(width, height),
            },
        )
        .unwrap();
        let mut editor = TextArea::new();
        let mut state = TextAreaState::default();
        render_frame(&mut terminal, root, &mut editor, &mut state, true).unwrap();
        let buffer = terminal.backend().inner.buffer();
        (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| buffer[(x, y)].symbol().to_string())
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect()
    }

    fn wheel_at(
        workspace: &mut TeamWorkspace,
        root: &mut TimelineModel,
        kind: crossterm::event::MouseEventKind,
        x: u16,
        y: u16,
    ) {
        let shared = SharedState::new();
        let mouse = crossterm::event::MouseEvent {
            kind,
            column: x,
            row: y,
            modifiers: KeyModifiers::NONE,
        };
        assert!(workspace.mouse(&mouse, root, &shared));
    }

    fn reorder_board(rev: u64, moved: bool, is_task: bool) -> PresentationEvent {
        let order: Vec<usize> = if moved {
            (2..=6).chain(std::iter::once(1)).collect()
        } else {
            (1..=6).collect()
        };
        let jobs: Vec<_> = if is_task {
            Vec::new()
        } else {
            order
                .iter()
                .map(|i| {
                    json!({
                        "id": format!("j{i}"), "kind": "bash", "label": format!("CMD_j{i}"),
                        "status": "running", "origin": "tool", "owner": "root", "scope": "current",
                        "detail": format!("DETAIL_j{i}")
                    })
                })
                .collect()
        };
        let tasks: Vec<_> = if is_task {
            order
                .iter()
                .map(|i| {
                    json!({
                        "id": format!("t{i}"), "subject": format!("SUBJ_t{i}"),
                        "description": format!("DETAIL_t{i}"), "status": "in_progress",
                        "ready": true, "blockedBy": [], "writeScopeWarnings": []
                    })
                })
                .collect()
        } else {
            Vec::new()
        };
        control(
            kind::WORK_SURFACE_SNAPSHOT,
            json!({
                "sessionId": "root", "generation": 3, "revision": rev, "initial": false,
                "jobs": jobs, "subagents": [],
                "team": {
                    "enabled": true, "available": true, "saving": false, "tasks": tasks,
                    "capacity": {"running": 1, "limit": 8}
                }
            }),
        )
    }

    fn owned_task_reorder_board(rev: u64, moved: bool, owner: &str) -> PresentationEvent {
        let order: Vec<usize> = if moved {
            (2..=6).chain(std::iter::once(1)).collect()
        } else {
            (1..=6).collect()
        };
        let tasks: Vec<_> = order
            .iter()
            .map(|i| {
                json!({
                    "id": format!("t{i}"), "subject": format!("SUBJ_t{i}"),
                    "description": format!("DETAIL_t{i}"), "status": "in_progress",
                    "ready": true, "blockedBy": [], "ownerId": owner,
                    "writeScopeWarnings": []
                })
            })
            .collect();
        control(
            kind::WORK_SURFACE_SNAPSHOT,
            json!({
                "sessionId": "root", "generation": 3, "revision": rev, "initial": false,
                "jobs": [],
                "subagents": [
                    {"id": "m1", "kind": "child", "mode": "continuable", "label": "Owner1"},
                    {"id": "m2", "kind": "child", "mode": "continuable", "label": "Owner2"}
                ],
                "team": {
                    "enabled": true, "available": true, "saving": false, "tasks": tasks,
                    "capacity": {"running": 0, "limit": 8}
                }
            }),
        )
    }

    fn stale_board(rev: u64, id: Option<&str>, is_task: bool) -> PresentationEvent {
        let jobs: Vec<_> = if is_task || id.is_none() {
            Vec::new()
        } else {
            let id = id.unwrap();
            vec![json!({
                "id": id, "kind": "bash", "label": format!("CMD_{id}"),
                "status": "running", "origin": "tool", "owner": "root", "scope": "current", "detail": format!("DETAIL_{id}")
            })]
        };
        let tasks: Vec<_> = if !is_task || id.is_none() {
            Vec::new()
        } else {
            let id = id.unwrap();
            vec![json!({
                "id": id, "subject": format!("SUBJ_{id}"),
                "description": format!("DETAIL_{id}"), "status": "pending",
                "ready": true, "blockedBy": [], "writeScopeWarnings": []
            })]
        };
        control(
            kind::WORK_SURFACE_SNAPSHOT,
            json!({
                "sessionId": "root", "generation": 3, "revision": rev, "initial": false,
                "jobs": jobs, "subagents": [],
                "team": {
                    "enabled": true, "available": true, "saving": false, "tasks": tasks,
                    "capacity": {"running": 1, "limit": 8}
                }
            }),
        )
    }

    fn mouse_board() -> PresentationEvent {
        control(
            kind::WORK_SURFACE_SNAPSHOT,
            json!({
                "sessionId": "root", "generation": 3, "revision": 1, "initial": false,
                "jobs": [
                    {"id": "jA", "kind": "bash", "label": "CMD_A", "status": "running", "origin": "tool", "owner": "root", "scope": "current", "detail": "DETAIL_A"},
                    {"id": "jB", "kind": "bash", "label": "CMD_B", "status": "running", "origin": "tool", "owner": "root", "scope": "current", "detail": "DETAIL_B"}
                ],
                "subagents": [],
                "team": {"enabled": true, "available": true, "saving": false, "capacity": {"running": 2, "limit": 8}, "tasks": [
                    {"id": "task-1", "subject": "SUBJECT_A", "description": "DETAIL_A", "status": "pending", "ready": true, "blockedBy": [], "writeScopeWarnings": []},
                    {"id": "task-10", "subject": "SUBJECT_B", "description": "DETAIL_B", "status": "in_progress", "ready": true, "blockedBy": [], "writeScopeWarnings": []}
                ]}
            }),
        )
    }

    fn mouse_board_replaced() -> PresentationEvent {
        control(
            kind::WORK_SURFACE_SNAPSHOT,
            json!({
                "sessionId": "root", "generation": 3, "revision": 2, "initial": false,
                "jobs": [
                    {"id": "jC", "kind": "bash", "label": "CMD_C", "status": "running", "origin": "tool", "owner": "root", "scope": "current", "detail": "DETAIL_C"}
                ],
                "subagents": [],
                "team": {"enabled": true, "available": true, "saving": false, "capacity": {"running": 1, "limit": 8}, "tasks": [
                    {"id": "task-99", "subject": "SUBJECT_C", "description": "DETAIL_C", "status": "pending", "ready": true, "blockedBy": [], "writeScopeWarnings": []}
                ]}
            }),
        )
    }

    #[test]
    fn headers_and_mouse_hits_stay_aligned_and_stale_click_reselects() {
        use crate::i18n::{Locale, set_locale};
        set_locale(Locale::En);
        for tab in 1..=2usize {
            for replace in [false, true] {
                let mut workspace = TeamWorkspace::default();
                let mut root = TimelineModel::new();
                root.apply(&mouse_board());
                root.apply(&control(kind::TASKS_PANE_OPEN, json!({})));
                let mut editor = TextArea::new();
                let shared = SharedState::new();
                for _ in 0..tab {
                    super::super::handle_key(
                        &KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
                        &shared,
                        &mut editor,
                        &mut root,
                    );
                }
                render_for_mouse(&mut root, 110, 26);
                let body = root.sheet.layout.body;
                let rects = root.sheet.layout.row_rects.clone();
                assert!(
                    rects.len() >= 2,
                    "two rows painted for tab {tab}: {rects:?}"
                );
                // Header sits directly above the list body; clicking it must not
                // select or open a row.
                let header_y = body.y.saturating_sub(1);
                click_at(&mut workspace, &mut root, body.x + 3, header_y);
                let panel = root.team_panel.as_ref().unwrap();
                assert_eq!(panel.selection(), 0, "header click must not select");
                assert!(
                    panel.detail_text(80).is_none(),
                    "header click must not open detail"
                );
                // Clicking the second row once selects it; a second click opens
                // that row's real detail (no off-by-one from the header).
                let row = rects[1];
                click_at(&mut workspace, &mut root, row.x + 2, row.y);
                assert_eq!(root.team_panel.as_ref().unwrap().selection(), 1);
                assert!(root.team_panel.as_ref().unwrap().detail_text(80).is_none());
                click_at(&mut workspace, &mut root, row.x + 2, row.y);
                let detail = root
                    .team_panel
                    .as_ref()
                    .unwrap()
                    .detail_text(80)
                    .expect("second click opens selected row detail");
                if tab == 2 {
                    assert!(
                        detail.contains("CMD_B") && detail.contains("DETAIL_B"),
                        "{detail}"
                    );
                } else {
                    assert!(
                        detail.contains("task-10") && detail.contains("DETAIL_B"),
                        "{detail}"
                    );
                }
                if replace {
                    // Selected object disappears while its detail is open; mouse
                    // must not bind the replacement row without explicit click.
                    let ws = &mut workspace;
                    root.apply(&mouse_board_replaced());
                    let panel = root.team_panel.as_ref().unwrap();
                    assert!(panel.detail_text(80).is_none(), "stale detail closes");
                    assert!(panel.hint_text().is_some(), "stale hint visible");
                    render_for_mouse(&mut root, 110, 26);
                    let rects = root.sheet.layout.row_rects.clone();
                    assert_eq!(rects.len(), 1);
                    let row = rects[0];
                    click_at(ws, &mut root, row.x + 2, row.y);
                    let panel = root.team_panel.as_ref().unwrap();
                    assert_eq!(panel.selection(), 0);
                    assert!(
                        panel.detail_text(80).is_none(),
                        "first click only reselects"
                    );
                    assert!(
                        panel.hint_text().is_none(),
                        "explicit reselect clears stale"
                    );
                    click_at(ws, &mut root, row.x + 2, row.y);
                    let detail = root
                        .team_panel
                        .as_ref()
                        .unwrap()
                        .detail_text(80)
                        .expect("second click opens replacement detail");
                    if tab == 2 {
                        assert!(
                            detail.contains("CMD_C") && detail.contains("DETAIL_C"),
                            "{detail}"
                        );
                    } else {
                        assert!(
                            detail.contains("task-99") && detail.contains("DETAIL_C"),
                            "{detail}"
                        );
                    }
                }
            }
        }
        set_locale(Locale::Zh);
    }

    #[test]
    fn reordered_detail_selection_is_revealed_by_one_enter_or_escape_after_top_wheel() {
        use crate::i18n::{Locale, set_locale};
        use crossterm::event::MouseEventKind;
        set_locale(Locale::En);
        for (initial_width, initial_height, wheel, shrink) in [
            (44u16, 7u16, true, false),
            (110, 26, false, true),
            (110, 26, true, true),
        ] {
            for is_task in [false, true] {
                for close in [KeyCode::Enter, KeyCode::Esc] {
                    let mut workspace = TeamWorkspace::default();
                    let mut root = TimelineModel::new();
                    root.apply(&reorder_board(1, false, is_task));
                    root.apply(&control(kind::TASKS_PANE_OPEN, json!({})));
                    let mut editor = TextArea::new();
                    let shared = SharedState::new();
                    for _ in 0..(if is_task { 1 } else { 2 }) {
                        super::super::handle_key(
                            &KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
                            &shared,
                            &mut editor,
                            &mut root,
                        );
                    }
                    render_for_mouse(&mut root, initial_width, initial_height);
                    let body = root.sheet.layout.body;
                    if wheel {
                        wheel_at(
                            &mut workspace,
                            &mut root,
                            MouseEventKind::ScrollUp,
                            body.x + 2,
                            body.y + body.height / 2,
                        );
                        let panel = root.team_panel.as_ref().unwrap();
                        assert!(!panel.viewport.following(), "wheel leaves following off");
                        assert_eq!(panel.viewport.anchor(), 0, "wheel up clamps at top");
                    }
                    super::super::handle_key(
                        &KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
                        &shared,
                        &mut editor,
                        &mut root,
                    );
                    render_for_mouse(&mut root, initial_width, initial_height);
                    let first_detail = if is_task { "DETAIL_t1" } else { "DETAIL_j1" };
                    assert!(
                        root.team_panel
                            .as_ref()
                            .unwrap()
                            .detail_text(80)
                            .is_some_and(|text| text.contains(first_detail)),
                        "opened first detail"
                    );
                    root.apply(&reorder_board(2, true, is_task));
                    render_for_mouse(&mut root, initial_width, initial_height);
                    let panel = root.team_panel.as_ref().unwrap();
                    assert_eq!(panel.selection(), 5, "same ID moved to sixth row");
                    assert!(
                        panel
                            .detail_text(80)
                            .is_some_and(|text| text.contains(first_detail)),
                        "detail follows the same reordered ID"
                    );
                    if shrink {
                        // Resize while still on the detail; the old 110x26
                        // viewport range must not decide return visibility.
                        render_for_mouse(&mut root, 44, 7);
                        assert!(
                            root.team_panel
                                .as_ref()
                                .unwrap()
                                .detail_text(80)
                                .is_some_and(|text| text.contains(first_detail)),
                            "detail stays open across shrink"
                        );
                    }
                    super::super::handle_key(
                        &KeyEvent::new(close, KeyModifiers::NONE),
                        &shared,
                        &mut editor,
                        &mut root,
                    );
                    let rows = render_for_mouse_rows(&mut root, 44, 7);
                    let panel = root.team_panel.as_ref().unwrap();
                    assert!(
                        panel.detail_text(80).is_none(),
                        "one {close:?} closes detail ({initial_width}x{initial_height} -> shrink={shrink}, wheel={wheel})"
                    );
                    assert_eq!(panel.selection(), 5);
                    assert!(
                        panel.viewport.following(),
                        "detail close follows the current selection at the painted size"
                    );
                    let original = if is_task { "t1" } else { "j1" };
                    let highlighted = rows
                        .iter()
                        .find(|line| line.contains(original))
                        .unwrap_or_else(|| {
                            panic!(
                                "{close:?} shows original ID ({initial_width}x{initial_height} wheel={wheel} shrink={shrink}): {rows:?}"
                            )
                        });
                    assert!(
                        highlighted.contains('▎'),
                        "one {close:?} immediately highlights original ID: {rows:?}"
                    );
                    // From the visible list, one Enter opens the actual original ID.
                    super::super::handle_key(
                        &KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
                        &shared,
                        &mut editor,
                        &mut root,
                    );
                    render_for_mouse(&mut root, 44, 7);
                    let detail = root
                        .team_panel
                        .as_ref()
                        .unwrap()
                        .detail_text(80)
                        .expect("Enter opens reordered detail in one press");
                    assert!(detail.contains(first_detail), "{detail}");
                }
            }
        }
        set_locale(Locale::Zh);
    }

    #[test]
    fn select_tab_shared_entry_closes_detail_on_empty_targets() {
        use crate::i18n::{Locale, set_locale};
        set_locale(Locale::En);
        for is_task in [false, true] {
            let mut root = TimelineModel::new();
            root.apply(&stale_board(1, Some("A"), is_task));
            root.apply(&control(kind::TASKS_PANE_OPEN, json!({})));
            let mut editor = TextArea::new();
            let shared = SharedState::new();
            let source_tab = if is_task { 1 } else { 2 };
            for _ in 0..source_tab {
                super::super::handle_key(
                    &KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
                    &shared,
                    &mut editor,
                    &mut root,
                );
            }
            super::super::handle_key(
                &KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
                &shared,
                &mut editor,
                &mut root,
            );
            render_for_mouse(&mut root, 110, 26);
            let panel = root.team_panel.as_mut().unwrap();
            assert!(panel.detail_text(80).is_some());
            // TeamWorkspace::mouse ScopeTab calls this same shared entry.
            panel.select_tab(0);
            assert!(!panel.is_detail(), "mouse shared select_tab exits detail");
            assert!(
                panel.detail_text(80).is_none(),
                "empty target exposes no detail after shared select_tab"
            );
            render_for_mouse(&mut root, 110, 26);
            let rows = render_for_mouse_rows(&mut root, 110, 26);
            let text: String = rows
                .join("\n")
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect();
            assert!(text.contains("Noteammembers"), "{rows:?}");
            assert!(!text.contains("EscBacktopanel"), "{text}");
        }
        set_locale(Locale::Zh);
    }

    #[test]
    fn detail_ctrl_x_keeps_detail_target_when_hidden_list_window_is_stale() {
        use crate::i18n::{Locale, set_locale};
        use crossterm::event::MouseEventKind;
        set_locale(Locale::En);
        let mut workspace = TeamWorkspace::default();
        let mut root = TimelineModel::new();
        root.apply(&reorder_board(1, false, false));
        root.apply(&control(kind::TASKS_PANE_OPEN, json!({})));
        let mut editor = TextArea::new();
        let shared = SharedState::new();
        for _ in 0..2 {
            super::super::handle_key(
                &KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
                &shared,
                &mut editor,
                &mut root,
            );
        }
        render_for_mouse(&mut root, 44, 7);
        let body = root.sheet.layout.body;
        wheel_at(
            &mut workspace,
            &mut root,
            MouseEventKind::ScrollUp,
            body.x + 2,
            body.y + body.height / 2,
        );
        super::super::handle_key(
            &KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &shared,
            &mut editor,
            &mut root,
        );
        render_for_mouse(&mut root, 44, 7);
        root.apply(&reorder_board(2, true, false));
        render_for_mouse(&mut root, 44, 7);
        let panel = root.team_panel.as_ref().unwrap();
        assert_eq!(panel.selection(), 5);
        assert!(!panel.viewport.following());
        assert!(
            panel
                .detail_text(80)
                .is_some_and(|text| text.contains("DETAIL_j1"))
        );
        super::super::handle_key(
            &KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL),
            &shared,
            &mut editor,
            &mut root,
        );
        let actions = shared.sink.lock().unwrap().drain();
        assert_eq!(
            actions.len(),
            1,
            "first detail Ctrl+X must emit once: {actions:?}"
        );
        assert_eq!(actions[0].r#type, "job-kill");
        assert_eq!(actions[0].job_id.as_deref(), Some("j1"));
        let panel = root.team_panel.as_ref().unwrap();
        assert_eq!(panel.selection(), 5);
        assert!(
            !panel.viewport.following(),
            "detail action leaves hidden list viewport alone"
        );
        assert_eq!(panel.viewport.anchor(), 0);
        assert!(
            panel
                .detail_text(80)
                .is_some_and(|text| text.contains("DETAIL_j1"))
        );
        set_locale(Locale::Zh);
    }

    #[test]
    fn task_detail_ctrl_o_keeps_owner_and_ctrl_x_does_not_touch_list_viewport() {
        use crate::i18n::{Locale, set_locale};
        use crossterm::event::MouseEventKind;
        set_locale(Locale::En);
        let mut workspace = TeamWorkspace::default();
        let mut root = TimelineModel::new();
        root.apply(&owned_task_reorder_board(1, false, "m1"));
        root.apply(&control(kind::TASKS_PANE_OPEN, json!({})));
        let mut editor = TextArea::new();
        let shared = SharedState::new();
        super::super::handle_key(
            &KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
            &shared,
            &mut editor,
            &mut root,
        );
        render_for_mouse(&mut root, 44, 7);
        let body = root.sheet.layout.body;
        wheel_at(
            &mut workspace,
            &mut root,
            MouseEventKind::ScrollUp,
            body.x + 2,
            body.y + body.height / 2,
        );
        super::super::handle_key(
            &KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &shared,
            &mut editor,
            &mut root,
        );
        render_for_mouse(&mut root, 44, 7);
        root.apply(&owned_task_reorder_board(2, true, "m1"));
        render_for_mouse(&mut root, 44, 7);
        super::super::handle_key(
            &KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL),
            &shared,
            &mut editor,
            &mut root,
        );
        let actions = shared.sink.lock().unwrap().drain();
        assert!(
            actions.is_empty(),
            "task detail has no stop action: {actions:?}"
        );
        let panel = root.team_panel.as_ref().unwrap();
        assert!(!panel.viewport.following());
        assert!(
            panel
                .detail_text(80)
                .is_some_and(|text| text.contains("DETAIL_t1"))
        );
        super::super::handle_key(
            &KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL),
            &shared,
            &mut editor,
            &mut root,
        );
        let actions = shared.sink.lock().unwrap().drain();
        assert_eq!(actions.len(), 1, "{actions:?}");
        assert_eq!(actions[0].r#type, "subagent-transcript-open");
        assert_eq!(actions[0].child_session_id.as_deref(), Some("m1"));
        assert!(
            root.team_panel
                .as_ref()
                .unwrap()
                .detail_text(80)
                .is_some_and(|text| text.contains("DETAIL_t1"))
        );
        root.apply(&owned_task_reorder_board(3, true, "m2"));
        render_for_mouse(&mut root, 44, 7);
        super::super::handle_key(
            &KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL),
            &shared,
            &mut editor,
            &mut root,
        );
        let actions = shared.sink.lock().unwrap().drain();
        assert_eq!(actions.len(), 1, "{actions:?}");
        assert_eq!(actions[0].r#type, "subagent-transcript-open");
        assert_eq!(actions[0].child_session_id.as_deref(), Some("m2"));
        assert!(
            !root.team_panel.as_ref().unwrap().viewport.following(),
            "detail owner action leaves hidden list viewport alone"
        );
        set_locale(Locale::Zh);
    }

    #[test]
    fn list_ctrl_x_and_enter_offscreen_first_press_only_reveals() {
        use crate::i18n::{Locale, set_locale};
        use crossterm::event::MouseEventKind;
        set_locale(Locale::En);
        for detail_with_enter in [false, true] {
            let mut workspace = TeamWorkspace::default();
            let mut root = TimelineModel::new();
            root.apply(&reorder_board(1, false, false));
            root.apply(&control(kind::TASKS_PANE_OPEN, json!({})));
            let mut editor = TextArea::new();
            let shared = SharedState::new();
            for _ in 0..2 {
                super::super::handle_key(
                    &KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
                    &shared,
                    &mut editor,
                    &mut root,
                );
            }
            render_for_mouse(&mut root, 44, 7);
            let body = root.sheet.layout.body;
            wheel_at(
                &mut workspace,
                &mut root,
                MouseEventKind::ScrollDown,
                body.x + 2,
                body.y + body.height / 2,
            );
            render_for_mouse(&mut root, 44, 7);
            let panel = root.team_panel.as_ref().unwrap();
            assert!(!panel.viewport.following());
            assert!(panel.viewport.anchor() > 0, "selection row is offscreen");
            let rows = render_for_mouse_rows(&mut root, 44, 7);
            assert!(!rows.iter().any(|line| line.contains("CMD_j1")), "{rows:?}");
            let first_key = if detail_with_enter {
                KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)
            } else {
                KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL)
            };
            super::super::handle_key(&first_key, &shared, &mut editor, &mut root);
            let actions = shared.sink.lock().unwrap().drain();
            assert!(actions.is_empty(), "first press only reveals: {actions:?}");
            let panel = root.team_panel.as_ref().unwrap();
            assert!(panel.viewport.following());
            assert!(panel.detail_text(80).is_none());
            let rows = render_for_mouse_rows(&mut root, 44, 7);
            let selected = rows
                .iter()
                .find(|line| line.contains("CMD_j1"))
                .expect("revealed first row");
            assert!(selected.contains('▎'), "{rows:?}");
            for kind in [KeyEventKind::Repeat, KeyEventKind::Release] {
                let tail = KeyEvent { kind, ..first_key };
                super::super::handle_live_key(&tail, &shared, &mut editor, &mut root);
            }
            assert!(shared.sink.lock().unwrap().drain().is_empty());
            super::super::handle_key(&first_key, &shared, &mut editor, &mut root);
            if detail_with_enter {
                render_for_mouse(&mut root, 44, 7);
                assert!(
                    root.team_panel
                        .as_ref()
                        .unwrap()
                        .detail_text(80)
                        .is_some_and(|text| text.contains("DETAIL_j1"))
                );
            } else {
                let actions = shared.sink.lock().unwrap().drain();
                assert_eq!(actions.len(), 1, "{actions:?}");
                assert_eq!(actions[0].r#type, "job-kill");
                assert_eq!(actions[0].job_id.as_deref(), Some("j1"));
            }
        }
        set_locale(Locale::Zh);
    }

    #[test]
    fn empty_header_blank_clicks_and_wheel_keep_stale_until_row_click_reselects() {
        use crate::i18n::{Locale, set_locale};
        use crossterm::event::MouseEventKind;
        set_locale(Locale::En);
        for is_task in [false, true] {
            for close in [KeyCode::Enter, KeyCode::Esc] {
                let mut workspace = TeamWorkspace::default();
                let mut root = TimelineModel::new();
                root.apply(&stale_board(1, Some("A"), is_task));
                root.apply(&control(kind::TASKS_PANE_OPEN, json!({})));
                let mut editor = TextArea::new();
                let shared = SharedState::new();
                for _ in 0..(if is_task { 1 } else { 2 }) {
                    super::super::handle_key(
                        &KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
                        &shared,
                        &mut editor,
                        &mut root,
                    );
                }
                super::super::handle_key(
                    &KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
                    &shared,
                    &mut editor,
                    &mut root,
                );
                render_for_mouse(&mut root, 110, 26);
                assert!(root.team_panel.as_ref().unwrap().detail_text(80).is_some());
                root.apply(&stale_board(2, None, is_task));
                render_for_mouse(&mut root, 110, 26);
                let layout = root.sheet.layout.clone();
                let body = layout.body;
                // Header and empty-body clicks while A is gone must not clear
                // invalidation or close/reselect the panel.
                click_at(
                    &mut workspace,
                    &mut root,
                    body.x + 2,
                    body.y.saturating_sub(1),
                );
                render_for_mouse(&mut root, 110, 26);
                let layout = root.sheet.layout.clone();
                click_at(&mut workspace, &mut root, layout.body.x + 2, layout.body.y);
                let panel = root.team_panel.as_ref().unwrap();
                assert!(panel.is_open(), "blank click must not close Team");
                assert!(panel.hint_text().is_some(), "empty clicks keep stale hint");
                assert!(panel.detail_text(80).is_none());
                // Repeated empty snapshot + unique B still needs a real row click.
                root.apply(&stale_board(3, Some("B"), is_task));
                render_for_mouse(&mut root, 110, 26);
                let layout = root.sheet.layout.clone();
                click_at(
                    &mut workspace,
                    &mut root,
                    layout.body.x + 2,
                    layout.body.y.saturating_sub(1),
                );
                render_for_mouse(&mut root, 110, 26);
                let body = root.sheet.layout.body;
                wheel_at(
                    &mut workspace,
                    &mut root,
                    MouseEventKind::ScrollDown,
                    body.x + 2,
                    body.y,
                );
                wheel_at(
                    &mut workspace,
                    &mut root,
                    MouseEventKind::ScrollUp,
                    body.x + 2,
                    body.y,
                );
                render_for_mouse(&mut root, 110, 26);
                let panel = root.team_panel.as_ref().unwrap();
                assert!(panel.hint_text().is_some(), "header/wheel keep stale hint");
                assert!(panel.detail_text(80).is_none());
                super::super::handle_key(
                    &KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
                    &shared,
                    &mut editor,
                    &mut root,
                );
                let rows = render_for_mouse_rows(&mut root, 110, 26);
                assert!(
                    !rows.iter().any(|line| line.contains('▎')),
                    "stale B is not highlighted: {rows:?}"
                );
                let rects = root.sheet.layout.row_rects.clone();
                assert_eq!(rects.len(), 1, "one actual B row");
                click_at(&mut workspace, &mut root, rects[0].x + 2, rects[0].y);
                let panel = root.team_panel.as_ref().unwrap();
                assert!(
                    panel.hint_text().is_none() && panel.detail_text(80).is_none(),
                    "first real row click only explicitly reselects"
                );
                render_for_mouse(&mut root, 110, 26);
                click_at(&mut workspace, &mut root, rects[0].x + 2, rects[0].y);
                let detail = root
                    .team_panel
                    .as_ref()
                    .unwrap()
                    .detail_text(80)
                    .expect("second row click opens B detail");
                assert!(detail.contains("DETAIL_B"), "{detail}");
                let close_key = KeyEvent::new(close, KeyModifiers::NONE);
                super::super::handle_key(&close_key, &shared, &mut editor, &mut root);
                let rows = render_for_mouse_rows(&mut root, 110, 26);
                let selected = rows.iter().find(|line| line.contains("B")).expect("B row");
                assert!(
                    selected.contains('▎'),
                    "B selected after {close:?}: {rows:?}"
                );
                super::super::handle_key(
                    &KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL),
                    &shared,
                    &mut editor,
                    &mut root,
                );
                let actions = shared.sink.lock().unwrap().drain();
                if is_task {
                    assert!(!actions.iter().any(|a| a.r#type == "job-kill"));
                } else {
                    let kills: Vec<_> = actions.iter().filter(|a| a.r#type == "job-kill").collect();
                    assert_eq!(kills.len(), 1, "{actions:?}");
                    assert_eq!(kills[0].job_id.as_deref(), Some("B"));
                }
            }
        }
        set_locale(Locale::Zh);
    }

    #[test]
    fn detail_wheel_scrolls_only_detail_and_clamps_on_resize_and_content_update() {
        use crate::i18n::{Locale, set_locale};
        use crossterm::event::{MouseEvent, MouseEventKind};
        set_locale(Locale::En);
        for tab in 1..=2usize {
            let long_desc = (0..30)
                .map(|i| format!("line {i:02} long detail content"))
                .chain(["TAIL_MARK".to_string()])
                .collect::<Vec<_>>()
                .join("\n");
            let board = control(
                kind::WORK_SURFACE_SNAPSHOT,
                json!({
                    "sessionId": "root", "generation": 3, "revision": 1, "initial": false,
                    "jobs": [{"id": "j1", "kind": "bash", "label": "LONG_CMD", "status": "running", "origin": "tool", "owner": "root", "scope": "current", "detail": long_desc}],
                    "subagents": [],
                    "team": {"enabled": true, "available": true, "saving": false, "tasks": [
                        {"id": "task-1", "subject": "LONG_TASK", "description": long_desc, "status": "pending", "ready": true, "blockedBy": [], "writeScopeWarnings": []}
                    ]}
                }),
            );
            let mut workspace = TeamWorkspace::default();
            let mut root = TimelineModel::new();
            root.apply(&board);
            root.apply(&control(kind::TASKS_PANE_OPEN, json!({})));
            let mut editor = TextArea::new();
            let shared = SharedState::new();
            for _ in 0..tab {
                super::super::handle_key(
                    &KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
                    &shared,
                    &mut editor,
                    &mut root,
                );
            }
            // Open detail through the real keyboard route and render metrics.
            super::super::handle_key(
                &KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
                &shared,
                &mut editor,
                &mut root,
            );
            render_for_mouse(&mut root, 44, 7);
            assert!(root.sheet.layout.panel.width > 0);
            let before = root
                .team_panel
                .as_ref()
                .unwrap()
                .detail_text(80)
                .expect("detail open");
            let selection_before = root.team_panel.as_ref().unwrap().selection();
            assert_eq!(root.team_panel.as_ref().unwrap().detail_scroll(), 0);
            let body = root.sheet.layout.body;
            for _ in 0..3 {
                let wheel = MouseEvent {
                    kind: MouseEventKind::ScrollDown,
                    column: body.x + 3,
                    row: body.y + 1,
                    modifiers: KeyModifiers::NONE,
                };
                assert!(workspace.mouse(&wheel, &mut root, &shared));
            }
            let scrolled = root.team_panel.as_ref().unwrap();
            assert!(scrolled.detail_scroll() > 0, "wheel scrolls detail body");
            assert_eq!(
                scrolled.selection(),
                selection_before,
                "wheel never moves list selection"
            );
            assert_eq!(scrolled.detail_text(80).as_deref(), Some(before.as_str()));
            // Resize larger reduces the max and clamps the stored offset.
            let old_max = root.team_panel.as_ref().unwrap().detail_max_scroll();
            let old_scroll = root.team_panel.as_ref().unwrap().detail_scroll();
            assert!(old_max > 5);
            render_for_mouse(&mut root, 110, 40);
            let widened = root.team_panel.as_ref().unwrap();
            assert!(
                widened.detail_max_scroll() < old_max,
                "wider/taller detail has fewer hidden lines"
            );
            assert_eq!(
                widened.detail_scroll(),
                old_scroll.min(widened.detail_max_scroll()),
                "resize clamps stored scroll to new max"
            );
            // Resize back and scroll to bottom, then shrink content for same ID.
            render_for_mouse(&mut root, 44, 7);
            let shared2 = SharedState::new();
            super::super::handle_key(
                &KeyEvent::new(KeyCode::End, KeyModifiers::NONE),
                &shared2,
                &mut editor,
                &mut root,
            );
            render_for_mouse(&mut root, 44, 7);
            assert!(root.team_panel.as_ref().unwrap().detail_scroll() > 0);
            let short_board = control(
                kind::WORK_SURFACE_SNAPSHOT,
                json!({
                    "sessionId": "root", "generation": 3, "revision": 2, "initial": false,
                    "jobs": [{"id": "j1", "kind": "bash", "label": "LONG_CMD", "status": "running", "origin": "tool", "owner": "root", "scope": "current", "detail": "SHORT"}],
                    "subagents": [],
                    "team": {"enabled": true, "available": true, "saving": false, "tasks": [
                        {"id": "task-1", "subject": "LONG_TASK", "description": "SHORT", "status": "pending", "ready": true, "blockedBy": [], "writeScopeWarnings": []}
                    ]}
                }),
            );
            root.apply(&short_board);
            render_for_mouse(&mut root, 44, 7);
            let panel = root.team_panel.as_ref().unwrap();
            let short_detail = panel
                .detail_text(80)
                .expect("same object keeps detail open");
            assert!(short_detail.contains("SHORT"), "{short_detail}");
            assert!(panel.detail_scroll() <= panel.detail_max_scroll());
            assert!(
                panel.detail_scroll() == 0,
                "content shrink clamps stored scroll"
            );
            // Wheel Up below top stays clamped and keeps same object selected.
            let wheel_up = MouseEvent {
                kind: MouseEventKind::ScrollUp,
                column: body.x + 3,
                row: 2,
                modifiers: KeyModifiers::NONE,
            };
            let _ = workspace.mouse(&wheel_up, &mut root, &shared);
            assert_eq!(root.team_panel.as_ref().unwrap().detail_scroll(), 0);
            assert_eq!(
                root.team_panel.as_ref().unwrap().selection(),
                selection_before
            );
            // A -> empty -> B invalidation closes the scrolled detail and hints.
            let replaced = control(
                kind::WORK_SURFACE_SNAPSHOT,
                json!({
                    "sessionId": "root", "generation": 3, "revision": 3, "initial": false,
                    "jobs": [{"id": "jB", "kind": "bash", "label": "NEW_CMD", "status": "running", "origin": "tool", "owner": "root", "scope": "current", "detail": "NEW"}],
                    "subagents": [],
                    "team": {"enabled": true, "available": true, "saving": false, "tasks": [
                        {"id": "task-B", "subject": "NEW_TASK", "description": "NEW", "status": "pending", "ready": true, "blockedBy": [], "writeScopeWarnings": []}
                    ]}
                }),
            );
            root.apply(&replaced);
            let panel = root.team_panel.as_ref().unwrap();
            assert!(panel.detail_text(80).is_none());
            assert!(panel.hint_text().is_some());
            assert_eq!(panel.detail_scroll(), 0);
        }
        set_locale(Locale::Zh);
    }
}
