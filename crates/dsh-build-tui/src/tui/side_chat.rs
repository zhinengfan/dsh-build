//! Per-parent side conversation editors. Closing the drawer only releases focus.
use super::*;
use crate::render::split_drawer::SplitDrawerGeometry;
use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
// Legacy terminals encode Ctrl+] as 0x1d, which crossterm decodes as Ctrl+5.
pub(crate) fn toggle_key(key: &KeyEvent) -> bool {
    key.modifiers == KeyModifiers::CONTROL && matches!(key.code, KeyCode::Char(']' | '5'))
}

pub(crate) fn action(kind: &str, parent: &str, generation: u64) -> TuiAction {
    let mut action = TuiAction::submit("");
    action.r#type = kind.into();
    action.text = None;
    action.session_id = Some(parent.into());
    action.generation = i64::try_from(generation).ok();
    action
}

pub(crate) struct SideView {
    opening: Option<String>,
    model: TimelineModel,
    editor: TextArea,
    editor_state: TextAreaState,
    input: SharedState,
    team: team::TeamWorkspace,
}
impl SideView {
    fn collect_leave_drafts(&self, parent: &str, drafts: &mut submission_recovery::LeaveDrafts) {
        drafts.related(Some(parent), |drafts| {
            let owner = self.model.session_id().unwrap_or(parent);
            drafts.collect(&self.model, &self.editor, Some(owner), None);
            self.team.collect_leave_drafts(drafts);
            if self.input.paste_probe_rx.lock().unwrap().is_some() {
                drafts.form(owner, "paste");
            }
        });
    }

    fn new() -> Self {
        let mut model = TimelineModel::new();
        model.is_side_pane = true;
        Self {
            opening: None,
            model,
            editor: TextArea::new(),
            editor_state: Default::default(),
            input: SharedState::new(),
            team: Default::default(),
        }
    }
    fn forward(&mut self, parent: &str, generation: u64, shared: &SharedState) {
        self.team.sync_job_reader(&mut self.model, &self.input);
        for mut event in self.input.sink.lock().unwrap().drain() {
            self.model.attach_model_drafts(&mut event);
            self.model.note_submission_attempt(&event);
            self.team.note_opening(&mut event, &self.model);
            event.side_window = Some(crate::dto::SideWindow {
                parent: parent.into(),
                generation: generation as i64,
                child: self.model.session_id.clone(),
                opening: self.opening.clone(),
            });
            shared.sink.lock().unwrap().push(event);
        }
    }
    pub(crate) fn locale(&self) -> crate::i18n::LocaleOverride {
        let locale = self
            .model
            .status_snapshot
            .as_ref()
            .and_then(|s| s.values.get("locale")?.as_str())
            .and_then(crate::i18n::Locale::from_code)
            .unwrap_or_else(crate::i18n::locale);
        crate::i18n::LocaleOverride::new(Some(locale))
    }
    pub(crate) fn modal_open(&self) -> bool {
        self.model.modal_overlay_open()
    }

    pub(crate) fn hint(&self) -> &'static str {
        if self.model.agent_busy()
            && !self.model.cancelling
            && !self.model.menu_open()
            && super::runtime::composer_owns_text_input(&self.model)
        {
            tr(k::SIDE_BUSY_HINT)
        } else {
            tr(k::SIDE_HINT)
        }
    }

    pub(crate) fn render_parts(
        &mut self,
    ) -> (&mut TimelineModel, &mut TextArea, &mut TextAreaState) {
        self.team.render_parts().unwrap_or((
            &mut self.model,
            &mut self.editor,
            &mut self.editor_state,
        ))
    }

    fn warn(&mut self, message: Option<&str>) {
        self.model.command_hint = message.map(|text| CommandHint::new(text, HintOutcome::Warning));
    }

    fn receipt(&mut self, receipt: &serde_json::Value) {
        let Some(id) = receipt["submissionId"].as_str() else {
            return;
        };
        if (self.opening.is_some() && receipt.get("attempt").is_none())
            || !self.model.matches_side_receipt(id, receipt)
        {
            return;
        }
        if let Some(status @ ("unknown" | "pending")) = receipt["status"].as_str() {
            let mut payload = receipt.clone();
            payload["acceptance"] = status.into();
            self.model.check_submission_status(&payload);
            return;
        }
        if let Some(kind) = receipt["receiptKind"].as_str() {
            let reason = receipt["reason"].as_str();
            let acceptance = if receipt["accepted"] == true {
                "accepted"
            } else {
                "not-accepted"
            };
            let mut payload =
                serde_json::json!({"submissionId": id, "acceptance": acceptance, "reason": reason});
            if self.model.instance.is_some() {
                payload["instance"] = receipt["instance"].clone();
            }
            if let Some(attempt) = receipt.get("attempt") {
                payload["attempt"] = attempt.clone();
            }
            self.model
                .apply(&PresentationEvent::new(u32::MAX, kind, payload).with_control(true));
            self.model.resolve_pending_to_composer();
            if reason.is_some() {
                self.warn(reason);
            }
        }
    }
}

struct Decision {
    action: TuiAction,
    new: bool,
    line: String,
    from_side: bool,
    confirm: bool,
    buttons: Vec<ratatui::layout::Rect>,
}

impl crate::render::sheet::DocDialogSource for Decision {
    fn title(&self) -> String {
        tr(if self.new {
            k::SIDE_NEW_CONFIRM
        } else {
            k::SIDE_END_CONFIRM
        })
        .into()
    }
    fn lines(&self, width: usize) -> Vec<ratatui::text::Line<'static>> {
        crate::tui::wrap_line(
            &ratatui::text::Line::raw(tr(k::SIDE_END_BODY)),
            width.max(1),
        )
    }
    fn scroll(&self) -> usize {
        0
    }
    fn buttons(&self) -> Vec<crate::render::sheet::DocButton> {
        [tr(k::SIDE_BACK), tr(k::SIDE_CONFIRM)]
            .into_iter()
            .enumerate()
            .map(|(i, label)| crate::render::sheet::DocButton {
                label: label.into(),
                selected: (i == 1) == self.confirm,
            })
            .collect()
    }
    fn footer(&self) -> Option<String> {
        Some(tr(k::SHEET_KEYS_SELECT).into())
    }
}

#[derive(Default)]
pub(crate) struct SideDrawer {
    views: HashMap<String, SideView>,
    parent: Option<String>,
    geometry: Option<SplitDrawerGeometry>,
    decision: Option<Decision>,
    decision_action: Option<TuiAction>,
    ending: bool,
    pub(crate) return_draft: Option<String>,
}

impl SideDrawer {
    pub(super) fn take_local_copies(
        &mut self,
        parent: &str,
        opening: Option<&str>,
    ) -> Vec<submission_recovery::PendingDraft> {
        if opening.is_some()
            && self
                .views
                .get(parent)
                .and_then(|view| view.opening.as_deref())
                != opening
        {
            return Vec::new();
        }
        let Some(mut view) = self.views.remove(parent) else {
            return Vec::new();
        };
        if self.parent.as_deref() == Some(parent) {
            self.hide();
        }
        let owner = view.model.session_id().unwrap_or(parent).to_owned();
        let instance = view.model.instance.clone();
        let members = view.team.retire(|_| true);
        view.model
            .take_local_copies(&owner, instance.as_deref(), Some(&view.editor))
            .into_iter()
            .chain(members)
            .collect()
    }

    pub(super) fn collect_leave_drafts(&self, drafts: &mut submission_recovery::LeaveDrafts) {
        for (parent, view) in &self.views {
            view.collect_leave_drafts(parent, drafts);
        }
    }

    pub(crate) fn is_open(&self) -> bool {
        self.parent.is_some()
    }
    pub(crate) fn opening(&self) -> Option<String> {
        self.views.get(self.parent.as_ref()?)?.opening.clone()
    }
    pub(crate) fn can_resume(&self, parent: Option<&str>) -> bool {
        parent.is_some_and(|id| self.views.contains_key(id)) && !self.is_open()
    }

    /// Move unseen important receipts to their parent when the drawer is hidden.
    pub(crate) fn take_hidden_results(&mut self, parent: &str) -> Vec<ResultReceipt> {
        if self.is_open() {
            return Vec::new();
        }
        let Some(view) = self.views.get_mut(parent) else {
            return Vec::new();
        };
        let mut results = Vec::new();
        if view
            .model
            .result
            .as_ref()
            .is_some_and(|result| result.visible && result.requires_visibility() && !result.painted)
        {
            if let Some(result) = view.model.result.take() {
                results.push(result);
            }
        }
        if !results.is_empty()
            || view
                .model
                .pending_results
                .iter()
                .any(ResultReceipt::requires_visibility)
        {
            results.extend(view.model.pending_results.drain(..));
        }
        results
    }

    pub(crate) fn hide(&mut self) {
        self.ending = false;
        self.decision = None;
        self.decision_action = None;
        self.parent = None;
        self.geometry = None;
    }

    pub(crate) fn reading_parts(
        &mut self,
    ) -> Option<(&mut TimelineModel, &mut TextArea, &mut team::TeamWorkspace)> {
        if self.ending || self.decision.is_some() {
            return None;
        }
        let view = self.views.get_mut(self.parent.as_ref()?)?;
        Some((&mut view.model, &mut view.editor, &mut view.team))
    }

    pub(crate) fn render_view(&mut self, geometry: SplitDrawerGeometry) -> Option<&mut SideView> {
        self.geometry = Some(geometry);
        self.views.get_mut(self.parent.as_ref()?)
    }

    pub(crate) fn apply(
        &mut self,
        ev: &PresentationEvent,
        parent: Option<&str>,
        generation: Option<u64>,
        skills: &[SkillDesc],
    ) -> bool {
        if !matches!(
            ev.kind.as_str(),
            "side_decision_failed"
                | "side_hide"
                | "side_closed"
                | "side_decision"
                | "side_open"
                | "side_snapshot"
                | "side_update"
                | "side_receipt"
                | "side_notice"
        ) {
            return false;
        }
        let Some(id) = ev.payload["parent"].as_str() else {
            return true;
        };
        let addressed_receipt = ev.kind == "side_receipt"
            && ev.payload["opening"]
                .as_str()
                .is_some_and(|opening| !opening.is_empty());
        if ev.kind != "side_update"
            && !addressed_receipt
            && (Some(id) != parent || ev.payload["generation"].as_u64() != generation)
        {
            return true;
        }
        let opening = ev.payload["opening"].as_str();
        if ev.kind != "side_open"
            && self
                .views
                .get(id)
                .is_some_and(|view| view.opening.as_deref() != opening)
        {
            return true;
        }
        match ev.kind.as_str() {
            "side_decision_failed" => {
                self.ending = false;
                if let Some(view) = self.views.get_mut(id) {
                    view.warn(ev.payload["message"].as_str());
                }
                return true;
            }
            "side_hide" | "side_closed" => {
                if ev.kind == "side_closed" {
                    self.views.remove(id);
                }
                self.hide();
                return true;
            }
            "side_decision" => {
                let Some(request) = ev.payload["id"].as_str() else {
                    return true;
                };
                let view = self.views.entry(id.into()).or_insert_with(SideView::new);
                view.opening = opening.map(str::to_owned);
                let mut drafts = submission_recovery::LeaveDrafts::default();
                view.collect_leave_drafts(id, &mut drafts);
                let protect = ev.payload["busy"] == true
                    || view.model.agent_busy()
                    || !drafts.is_empty()
                    || !view.model.queue().items().is_empty();
                let mut action = action("side-decide", id, generation.unwrap_or(0));
                action.request_id = Some(request.into());
                self.ending = !protect;
                if protect {
                    self.decision = Some(Decision {
                        action,
                        new: ev.payload["mode"] == "new",
                        line: ev.payload["line"].as_str().unwrap_or_default().into(),
                        from_side: ev.payload["fromSide"] == true,
                        confirm: false,
                        buttons: Vec::new(),
                    });
                    self.parent = Some(id.into());
                } else {
                    action.scope = Some("apply".into());
                    self.decision_action = Some(action);
                }
                return true;
            }
            _ => {}
        }
        if ev.kind == "side_open" {
            if ev.payload["fresh"] == true
                || self
                    .views
                    .get(id)
                    .is_some_and(|view| view.opening.as_deref() != opening)
            {
                self.views.remove(id);
            }
            self.parent = Some(id.into());
            let view = self.views.entry(id.into()).or_insert_with(SideView::new);
            view.opening = opening.map(str::to_owned);
            if view.model.session_id.is_none() {
                view.model.apply(
                    &PresentationEvent::new(u32::MAX, "commands", ev.payload.clone())
                        .with_control(true),
                );
                view.model.skills = skills.to_vec();
            }
            return true;
        }
        let Some(view) = self.views.get_mut(id) else {
            return true;
        };
        let _locale = view.locale();
        match ev.kind.as_str() {
            "side_receipt" => view.receipt(&ev.payload),
            "side_notice" => view.warn(ev.payload["message"].as_str()),
            "side_snapshot" | "side_update" => {
                let child = ev.payload["child"].as_str();
                let snapshot = ev.kind == "side_snapshot";
                if !snapshot && view.model.session_id.as_deref() != child {
                    return true;
                }
                if snapshot {
                    view.receipt(&ev.payload["receipt"]);
                    if view.model.session_id.is_none()
                        && let Some(child) = child
                    {
                        view.model.bind_draft_stash(child);
                    }
                    view.model.session_id = child.map(String::from);
                }
                if let Ok(events) =
                    serde_json::from_value::<Vec<PresentationEvent>>(ev.payload["events"].clone())
                {
                    for event in events {
                        if event.kind == kind::SESSION_RESET
                            && view.model.instance.is_none()
                            && let (Some(child), Some(instance)) =
                                (child, event.payload["instance"].as_str())
                            && event.payload["sessionId"].as_str() == Some(child)
                        {
                            view.model.bind_side_submissions(child, instance);
                        }
                        if !view.team.apply(&event, &mut view.model) {
                            view.model.apply(&event);
                        }
                    }
                }
            }
            _ => {}
        }
        true
    }

    pub(super) fn check_pending_submissions(&self, parent: &str) {
        if let Some(view) = self.views.get(parent) {
            view.model.check_pending_submissions(&view.input);
            view.team
                .check_pending_submissions(&view.model, &view.input);
        }
    }

    pub(crate) fn tick(&mut self, parent: &str, generation: u64, shared: &SharedState) {
        if let Some(action) = self.decision_action.take() {
            shared.sink.lock().unwrap().push(action);
        }
        let Some(view) = self.views.get_mut(parent) else {
            return;
        };
        view.model.expire_toast(Instant::now());
        super::runtime::reconcile_editor(&mut view.model, &mut view.editor);
        super::runtime::flush_control_actions(&mut view.model, &mut view.editor, &view.input);
        super::runtime::flush_picker_actions(&mut view.model, &view.input);
        {
            let mut pending = view.input.paste_probe_rx.lock().unwrap();
            if let Some(probe) = pending.as_ref() {
                match probe.receiver.try_recv() {
                    Ok(outcome) => {
                        if let Some(outcome) = view.team.apply_probe(probe, outcome) {
                            probe.apply(&mut view.editor, &mut view.model, outcome);
                        }
                        *pending = None;
                    }
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => *pending = None,
                    Err(std::sync::mpsc::TryRecvError::Empty) => {}
                }
            }
        }
        view.forward(parent, generation, shared);
    }

    pub(crate) fn render_decision(
        &mut self,
        frame: &mut crate::terminal::Frame<'_>,
        area: ratatui::layout::Rect,
    ) -> bool {
        let Some(d) = self.decision.as_mut() else {
            return false;
        };
        let (_, buttons) = crate::render::sheet::DocDialog::render(frame, area, d);
        d.buttons = buttons;
        true
    }

    fn settle_decision(&mut self, confirmed: bool, shared: &SharedState) {
        let Some(mut d) = self.decision.take() else {
            return;
        };
        d.action.scope = Some(if confirmed { "confirmed" } else { "cancel" }.into());
        shared.sink.lock().unwrap().push(d.action);
        self.ending = confirmed;
        if !confirmed {
            let line = d.line;
            if d.from_side {
                if let Some(view) = self
                    .parent
                    .as_ref()
                    .and_then(|parent| self.views.get_mut(parent))
                {
                    view.model.pending_draft_prefill = Some(line);
                }
            } else {
                self.hide();
                self.return_draft = Some(line);
            }
        }
    }

    fn observe_inputs(&mut self, mut visit: impl FnMut(&mut TimelineModel)) {
        if let Some(view) = self.parent.as_ref().and_then(|id| self.views.get_mut(id)) {
            visit(&mut view.model);
            if let Some((member, _, _)) = view.team.render_parts() {
                visit(member);
            }
        }
    }

    pub(super) fn focus_lost(&mut self) {
        self.observe_inputs(|model| model.sheet.runtime.transition_key = None);
    }

    pub(crate) fn key(&mut self, key: &KeyEvent, generation: u64, shared: &SharedState) {
        if key.kind == KeyEventKind::Release {
            self.observe_inputs(|model| {
                model.sheet.runtime.key(*key);
            });
            return;
        }
        if self.ending {
            return;
        }
        if let Some(d) = self.decision.as_mut() {
            if key.kind != KeyEventKind::Press {
                return;
            }
            match key.code {
                KeyCode::Esc => self.settle_decision(false, shared),
                KeyCode::Enter => {
                    let confirmed = d.confirm;
                    self.settle_decision(confirmed, shared);
                }
                KeyCode::Up | KeyCode::Down | KeyCode::Left | KeyCode::Right | KeyCode::Tab => {
                    d.confirm = !d.confirm
                }
                _ => {}
            }
            return;
        }
        let Some(parent) = self.parent.clone() else {
            return;
        };
        let Some(view) = self.views.get_mut(&parent) else {
            return;
        };
        let _locale = view.locale();
        if view.team.key(key, &mut view.model, &view.input) {
            view.forward(&parent, generation, shared);
            return;
        }
        let Some((surface, routed)) = view.model.sheet.runtime.key(*key) else {
            return;
        };
        let key = &routed;
        let workspace = surface == ui_runtime::UiSurface::Workspace
            && super::runtime::composer_owns_text_input(&view.model)
            && !view.model.pending_ownership_alive()
            && !view.model.input_actions_open()
            && !view.model.queue_has_keyboard()
            && view.model.queue_editing().is_none();
        let menu = view.model.menu_open() || view.model.shell_menu_open();
        if workspace
            && !(menu && view.model.command_menu_focused)
            && (toggle_key(key)
                || (key.code == KeyCode::Left && key.modifiers == KeyModifiers::ALT))
        {
            self.hide();
            return;
        }
        if workspace && !menu && matches!(key.code, KeyCode::PageUp | KeyCode::PageDown) {
            view.model
                .presentation
                .scroll_page(if key.code == KeyCode::PageUp { -1 } else { 1 });
            return;
        }
        super::handle_routed_key(surface, key, &view.input, &mut view.editor, &mut view.model);
        view.forward(&parent, generation, shared);
    }

    pub(crate) fn paste(&mut self, text: &str, generation: u64, shared: &SharedState) -> bool {
        if self.ending || self.decision.is_some() {
            return true;
        }
        let Some(parent) = self.parent.clone() else {
            return false;
        };
        if let Some(view) = self.views.get_mut(&parent) {
            if !view.team.paste(text, &mut view.model)
                && let Some((surface, text)) = view.model.sheet.runtime.paste(text.to_owned())
            {
                super::paste::handle_routed_paste(
                    surface,
                    &text,
                    &mut view.editor,
                    &mut view.model,
                );
                super::input::finish_routed_paste(&view.input, &view.editor, &mut view.model);
            }
            view.forward(&parent, generation, shared);
        }
        true
    }

    pub(crate) fn mouse(
        &mut self,
        mouse: MouseEvent,
        generation: u64,
        shared: &SharedState,
    ) -> bool {
        if self.ending {
            return true;
        }
        if let Some(d) = self.decision.as_ref() {
            if mouse.kind == MouseEventKind::Down(MouseButton::Left)
                && let Some(index) = d
                    .buttons
                    .iter()
                    .position(|r| r.contains((mouse.column, mouse.row).into()))
            {
                self.settle_decision(index == 1, shared);
            }
            return true;
        }
        let Some(geom) = self.geometry else {
            return true;
        };
        let pos = (mouse.column, mouse.row).into();
        if let Some(parent) = self.parent.as_ref()
            && let Some(view) = self.views.get_mut(parent)
            && view.team.mouse(&mouse, &mut view.model, &view.input)
        {
            view.forward(parent, generation, shared);
            return true;
        }
        if let Some(parent) = self.parent.as_ref()
            && let Some(view) = self.views.get_mut(parent)
            && view.model.modal_overlay_open()
        {
            super::runtime::dispatch_chat_mouse(
                &mut view.model,
                mouse,
                &mut view.editor,
                &view.editor_state,
                &view.input,
            );
            view.forward(parent, generation, shared);
            return true;
        }
        if !geom.outer.contains(pos) {
            return false;
        }
        if geom.close_hit.is_some_and(|r| r.contains(pos))
            && mouse.kind == MouseEventKind::Down(MouseButton::Left)
        {
            self.hide();
        } else if let Some(parent) = self.parent.as_ref()
            && let Some(view) = self.views.get_mut(parent)
        {
            super::runtime::dispatch_chat_mouse(
                &mut view.model,
                mouse,
                &mut view.editor,
                &view.editor_state,
                &view.input,
            );
            view.forward(parent, generation, shared);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quit_values(root: &TimelineModel) -> serde_json::Value {
        let mut action = TuiAction::quit();
        root.attach_leave_drafts(
            &TextArea::new(),
            &team::TeamWorkspace::default(),
            &mut action,
            None,
        );
        serde_json::json!(action.values)
    }

    #[test]
    fn hidden_side_draft_edits_change_quit_confirmation_without_exposing_text() {
        let mut root = TimelineModel::new();
        let mut view = SideView::new();
        view.model.session_id = Some("child".into());
        view.editor.set_text("private draft");
        root.side_chat.views.insert("parent".into(), view);
        assert!(!root.side_chat.is_open());
        let before = quit_values(&root);
        assert_eq!(before["draftSessions"], serde_json::json!(["child"]));
        let open = PresentationEvent::new(
            u32::MAX,
            "side_open",
            serde_json::json!({"parent":"parent","generation":1}),
        );
        root.side_chat.apply(&open, Some("parent"), Some(1), &[]);
        root.side_chat.hide();
        assert_eq!(before, quit_values(&root));
        let view = root.side_chat.views.get_mut("parent").unwrap();
        view.editor.set_text("private draft edited");
        view.model.sync_composer_after_edit(&view.editor);
        let after = quit_values(&root);
        assert_ne!(after, before);
        assert_eq!(after["draftSessions"], before["draftSessions"]);
        assert!(!after.to_string().contains("private"));
    }

    #[test]
    fn decision_observes_releases_but_never_repeats_a_choice() {
        let shared = SharedState::new();
        for confirm in [true, false] {
            let mut drawer = SideDrawer::default();
            let show = PresentationEvent::new(u32::MAX, "side_decision", serde_json::json!({
                "id":"stop","mode":"close","parent":"p","generation":3,"opening":"opening","busy":true
            })).with_control(true);
            drawer.apply(&show, Some("p"), Some(3), &[]);
            let key = |code, kind| KeyEvent::new_with_kind(code, KeyModifiers::NONE, kind);
            let view = drawer.views.get_mut("p").unwrap();
            let board = PresentationEvent::new(u32::MAX, kind::WORK_SURFACE_SNAPSHOT, serde_json::json!({
                "sessionId":"side","generation":3,"revision":1,"initial":false,"jobs":[],
                "subagents":[{"kind":"child","id":"member","parentId":"side","depth":1,
                    "label":"member","mode":"continuable","activity":"idle","canSend":true,"canStop":false}],
                "team":{"enabled":true,"available":true,"saving":false,"tasks":[]}
            })).with_control(true);
            view.team.apply(&board, &mut view.model);
            let mut open = action("subagent-transcript-open", "side", 3);
            open.child_session_id = Some("member".into());
            view.team.note_opening(&mut open, &view.model);
            let transcript = PresentationEvent::new(u32::MAX, kind::SUBAGENT_TRANSCRIPT, serde_json::json!({
                "parentSessionId":"side","childSessionId":"member","generation":3,"revision":1,
                "mode":"continuable","label":"member","activity":"idle","interactive":true,"events":[]
            })).with_control(true);
            view.team.apply(&transcript, &mut view.model);
            for release in [true, false] {
                drawer.observe_inputs(|model| model.sheet.runtime.guard_transition(KeyCode::Enter));
                if release {
                    drawer.key(&key(KeyCode::Enter, KeyEventKind::Release), 3, &shared);
                } else {
                    drawer.focus_lost();
                }
                let mut observed = 0;
                drawer.observe_inputs(|model| {
                    observed += 1;
                    assert!(model.sheet.runtime.transition_key.is_none());
                });
                assert_eq!(observed, 2);
            }
            for code in [KeyCode::Tab, KeyCode::Enter, KeyCode::Esc] {
                drawer.key(&key(code, KeyEventKind::Repeat), 3, &shared);
            }
            assert!(!drawer.decision.as_ref().unwrap().confirm);
            assert!(shared.sink.lock().unwrap().drain().is_empty());
            drawer.key(&key(KeyCode::Tab, KeyEventKind::Press), 3, &shared);
            drawer.key(&key(KeyCode::Tab, KeyEventKind::Repeat), 3, &shared);
            let code = if confirm {
                KeyCode::Enter
            } else {
                KeyCode::Esc
            };
            drawer.key(&key(code, KeyEventKind::Press), 3, &shared);
            let actions = shared.sink.lock().unwrap().drain();
            assert_eq!(actions.len(), 1);
            assert_eq!(
                actions[0].scope.as_deref(),
                Some(if confirm { "confirmed" } else { "cancel" })
            );
        }
    }

    #[test]
    fn unbound_hidden_side_submission_belongs_to_its_opening_and_blocks_silent_close() {
        let mut root = TimelineModel::new();
        let mut view = SideView::new();
        view.opening = Some("drawer".into());
        view.model
            .note_text_submit("early".into(), "private".into());
        root.side_chat.views.insert("parent".into(), view);
        let protected = quit_values(&root);
        assert_eq!(protected["draftSessions"], serde_json::json!(["parent"]));
        assert_eq!(protected["draftRoots"], serde_json::json!(["parent"]));
        assert!(!protected.to_string().contains("private"));
        let close = PresentationEvent::new(u32::MAX, "side_decision", serde_json::json!({
            "id":"ask","mode":"close","parent":"parent","generation":1,"opening":"drawer","busy":false
        })).with_control(true);
        root.side_chat.apply(&close, Some("parent"), Some(1), &[]);
        assert!(root.side_chat.decision.is_some());
        assert!(root.side_chat.decision_action.is_none());
        assert!(
            root.side_chat
                .take_local_copies("parent", Some("older"))
                .is_empty()
        );
        let kept = root.side_chat.take_local_copies("parent", Some("drawer"));
        for draft in kept {
            root.keep_local_copy(draft);
        }
        let mut editor = TextArea::new();
        assert!(root.handle_input_actions(
            &KeyEvent::new(KeyCode::Char('l'), KeyModifiers::CONTROL),
            &SharedState::new(),
            &mut editor
        ));
        let lines = root.input_action_lines(100, 4);
        assert!(lines[0].to_string().contains("parent"));
        assert_eq!(lines[1].to_string(), "private");
        assert!(!root.side_chat.is_open());
    }

    #[test]
    fn reopening_the_same_drawer_keeps_the_composer_instance() {
        let mut root = TimelineModel::new();
        let mut open = PresentationEvent::new(
            u32::MAX,
            "side_open",
            serde_json::json!({"parent":"parent","generation":1,"opening":"same","fresh":false}),
        )
        .with_control(true);
        let mut show = |event: &PresentationEvent| {
            root.side_chat.apply(event, Some("parent"), Some(1), &[]);
            root.side_chat.views["parent"].model.draft_instance
        };
        let first = show(&open);
        assert_eq!(show(&open), first);
        open.payload["fresh"] = true.into();
        assert_ne!(show(&open), first);
    }

    #[test]
    fn only_the_current_opening_can_bind_and_settle_the_first_side_write() {
        let mut root = TimelineModel::new();
        let event = |kind, opening: &str, extra: serde_json::Value| {
            let mut payload =
                serde_json::json!({"parent":"parent","generation":1,"opening":opening});
            payload
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            PresentationEvent::new(u32::MAX, kind, payload).with_control(true)
        };
        let open = event("side_open", "current", serde_json::json!({}));
        root.side_chat.apply(&open, Some("parent"), Some(1), &[]);
        let view = root.side_chat.views.get_mut("parent").unwrap();
        view.model.note_text_submit("op".into(), "draft".into());
        let snapshot = |opening| {
            event(
                "side_snapshot",
                opening,
                serde_json::json!({
                    "child":"child","events":[{"seq":0,"kind":"session_reset","control":true,
                    "payload":{"sessionId":"child","instance":"bound","generation":1}}]
                }),
            )
        };
        root.side_chat
            .apply(&snapshot("old"), Some("parent"), Some(1), &[]);
        assert!(root.side_chat.views["parent"].model.instance.is_none());
        root.side_chat
            .apply(&snapshot("current"), Some("parent"), Some(1), &[]);
        assert_eq!(
            root.side_chat.views["parent"].model.instance.as_deref(),
            Some("bound")
        );
        let receipt = |opening, instance, attempt| {
            event(
                "side_receipt",
                opening,
                serde_json::json!({
                    "submissionId":"op","receiptKind":"submission-receipt","accepted":true,
                    "instance":instance,"attempt":attempt
                }),
            )
        };
        for delayed in [
            receipt("old", "bound", 1),
            receipt("current", "other", 1),
            receipt("current", "bound", 2),
        ] {
            root.side_chat.apply(&delayed, Some("parent"), Some(1), &[]);
            assert!(!quit_values(&root).is_null());
        }
        root.side_chat.hide();
        root.side_chat.apply(
            &receipt("current", "bound", 1),
            Some("elsewhere"),
            Some(2),
            &[],
        );
        assert!(!root.side_chat.is_open());
        assert!(quit_values(&root).is_null());
    }

    #[test]
    fn the_same_side_id_can_settle_a_later_attempt_only_once() {
        let mut root = TimelineModel::new();
        let mut side = SideView::new();
        side.opening = Some("opening".into());
        let out = SharedState::new();
        out.sink
            .lock()
            .unwrap()
            .bind(Some("parent"), Some("owner"), Some(1));
        root.side_chat.views.insert("parent".into(), side);
        for attempt in [1, 2] {
            let view = root.side_chat.views.get_mut("parent").unwrap();
            view.model.note_text_submit("op".into(), "draft".into());
            let mut action = TuiAction::submit("draft");
            action.submission_id = Some("op".into());
            action.attempt = Some(attempt);
            view.input.sink.lock().unwrap().push(action);
            view.forward("parent", 1, &out);
            assert_eq!(out.sink.lock().unwrap().drain()[0].attempt, Some(attempt));
            let mut receipt = serde_json::json!({
                "submissionId":"op", "receiptKind":"submission-receipt", "accepted":true
            });
            view.receipt(&receipt);
            receipt["attempt"] = serde_json::json!(attempt - 1);
            view.receipt(&receipt);
            assert!(!quit_values(&root).is_null());
            let view = root.side_chat.views.get_mut("parent").unwrap();
            receipt["attempt"] = serde_json::json!(attempt);
            view.receipt(&receipt);
            receipt["reason"] = serde_json::json!("duplicate");
            view.receipt(&receipt);
            assert!(view.model.command_hint.is_none());
            assert!(quit_values(&root).is_null());
        }
    }

    #[test]
    fn unbound_side_submissions_stay_with_the_parent_until_their_receipt() {
        let mut root = TimelineModel::new();
        let mut view = SideView::new();
        view.model
            .note_text_submit("p1".into(), "private draft".into());
        root.side_chat.views.insert("parent".into(), view);
        let text = quit_values(&root);
        assert_eq!(text["draftSessions"], serde_json::json!(["parent"]));
        assert_eq!(text, quit_values(&root));
        let view = root.side_chat.views.get_mut("parent").unwrap();
        view.receipt(&serde_json::json!({
            "submissionId":"p1", "receiptKind":"submission-receipt", "accepted":true
        }));
        assert!(quit_values(&root).is_null());
        let view = root.side_chat.views.get_mut("parent").unwrap();
        view.model.note_shell_submit(
            "p2".into(),
            "!private".into(),
            "private".into(),
            Vec::new(),
            false,
        );
        let shell = quit_values(&root);
        assert_eq!(shell["draftSessions"], text["draftSessions"]);
        assert_ne!(shell, text);
        assert_eq!(shell, quit_values(&root));
        assert!(!shell.to_string().contains("private"));
    }

    #[test]
    fn queue_refresh_updates_side_commands_with_the_receipt() {
        let mut drawer = SideDrawer::default();
        let mut view = SideView::new();
        view.model.session_id = Some("child".into());
        drawer.views.insert("parent".into(), view);
        let update = |items, commands| {
            PresentationEvent::new(
                u32::MAX,
                "side_update",
                serde_json::json!({
                    "parent": "parent", "child": "child", "events": [{
                        "kind": kind::COMMANDS, "seq": u32::MAX, "control": true,
                        "sessionId": "child", "payload": commands
                    }, {
                        "kind": kind::SUBMISSION_QUEUE, "seq": u32::MAX, "control": true,
                        "payload": {"items": items}
                    }]
                }),
            )
            .with_control(true)
        };
        let claimed = update(
            serde_json::json!([{"id":"a","phase":"host-claimed","kind":"prompt","summary":"A"}]),
            serde_json::json!({"commands": [{"name":"queue"}]}),
        );
        drawer.apply(&claimed, Some("parent"), Some(1), &[]);
        let model = &drawer.views["parent"].model;
        assert_eq!(model.queue().items().len(), 1);
        assert_eq!(model.commands[0].name, "queue");
        let expired = update(
            serde_json::json!([]),
            serde_json::json!({"commands": [], "unavailable":["queue"]}),
        );
        drawer.apply(&expired, Some("parent"), Some(1), &[]);
        let model = &drawer.views["parent"].model;
        assert!(model.queue().items().is_empty());
        assert!(model.commands.is_empty());
        assert_eq!(model.unavailable_commands, ["queue"]);
    }

    #[test]
    fn hidden_side_copy_stays_with_its_parent_and_moves_once() {
        let mut drawer = SideDrawer::default();
        let mut view = SideView::new();
        view.model.apply(
            &PresentationEvent::new(
                u32::MAX,
                kind::COPY_RESULT,
                serde_json::json!({"ok": true, "scope": "side"}),
            )
            .with_control(true),
        );
        drawer.views.insert("parent".into(), view);
        assert!(drawer.take_hidden_results("other").is_empty());
        let results = drawer.take_hidden_results("parent");
        assert_eq!(results.len(), 1);
        assert!(results[0].receipt.0.text.contains("side"));
        assert!(drawer.take_hidden_results("parent").is_empty());
    }

    #[test]
    fn shown_side_receipt_is_not_repeated_after_hiding() {
        let mut drawer = SideDrawer::default();
        let mut view = SideView::new();
        view.model.apply(
            &PresentationEvent::new(u32::MAX, kind::COPY_RESULT, serde_json::json!({"ok": true}))
                .with_control(true),
        );
        view.model.record_toast_clipping(false);
        drawer.views.insert("parent".into(), view);
        assert!(drawer.take_hidden_results("parent").is_empty());
    }

    #[test]
    fn unbound_lifecycle_receipt_settles_the_saved_command_once() {
        let mut view = SideView::new();
        view.model
            .note_text_submit("before-bind".into(), "/btw".into());
        assert!(view.model.recovery.has_pending_text_restore());
        let receipt = serde_json::json!({"submissionId": "before-bind", "accepted": true, "receiptKind": "submission-receipt"});
        view.receipt(&receipt);
        view.receipt(&receipt);
        assert!(!view.model.recovery.has_pending_text_restore());
        assert!(view.model.command_hint.is_none());
    }

    #[test]
    fn typed_main_command_cannot_accept_a_fuzzy_skill_in_the_side_editor() {
        let mut view = SideView::new();
        view.model.skills.push(SkillDesc {
            name: "new-project".into(),
            description: String::new(),
        });
        view.model.unavailable_commands.push("new".into());
        view.editor.set_text("/new");
        view.model.update_command_menu("/new");
        let submitted = command_menu_enter(&mut view.editor, &mut view.model).unwrap();
        assert_eq!(submitted.line.as_deref(), Some("/new"));
    }

    #[test]
    fn escape_targets_one_side_turn_and_idle_presses_do_not_rewind() {
        let mut view = SideView::new();
        let out = SharedState::new();
        let escape = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
        view.model.session_id = Some("child".into());
        for _ in 0..2 {
            handle_key(&escape, &view.input, &mut view.editor, &mut view.model);
        }
        assert!(view.model.rewind_esc_armed.is_none());
        view.editor.set_text("draft");
        view.model.apply(&PresentationEvent::new(
            1,
            "turn",
            serde_json::json!({"turn":1}),
        ));
        for _ in 0..3 {
            handle_key(&escape, &view.input, &mut view.editor, &mut view.model);
        }
        view.forward("parent", 4, &out);
        let actions = out.sink.lock().unwrap().drain();
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].r#type, "cancel");
        let owner = actions[0].side_window.as_ref().unwrap();
        assert_eq!(
            (&*owner.parent, owner.generation, owner.child.as_deref()),
            ("parent", 4, Some("child"))
        );
        assert_eq!(view.editor.text(), "draft");
    }
}
