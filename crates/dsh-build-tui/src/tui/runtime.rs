//! 从 `tui.rs` 移出的子模块（作为 `tui` 的子模块，可直接访问父模块私有项）。

use super::*;
use crate::bridge::DisplayWindow;
use crate::tui::history_cache::PrefixAnchor;
use crossterm::event::{MouseButton, MouseEventKind};
use std::io::Write;

struct PendingGap {
    from: u32,
    through: u32,
    deferred: Vec<PresentationEvent>,
}

/// An exit command still goes through the host registry. Keep the terminal
/// recoverable even when the JS thread cannot dispatch that command.
struct QuitWait {
    started: Instant,
    origin: Option<crate::dto::ActionOrigin>,
    command: Option<String>,
}

impl QuitWait {
    fn start(action: &TuiAction) -> Option<Self> {
        if action.side_window.is_some()
            || action
                .origin
                .as_ref()
                .is_some_and(|o| o.pane != crate::dto::Pane::Main)
        {
            return None;
        }
        let command = match action.r#type.as_str() {
            "quit" => None,
            "command-submit" => {
                let token = action
                    .line
                    .as_deref()?
                    .split([' ', '\t', '\r', '\n'])
                    .next()?;
                if !matches!(token, "/quit" | "/exit") {
                    return None;
                }
                action.submission_id.clone()
            }
            _ => return None,
        };
        Some(Self {
            started: Instant::now(),
            origin: action.origin.clone(),
            command,
        })
    }

    fn cancelled(&self, event: &PresentationEvent) -> bool {
        event.is_control()
            && match event.kind.as_str() {
                kind::COMMAND_RESULT => event.payload["quitCancelled"] == true,
                kind::SESSION_RESET => true,
                kind::SESSION_RELEASED => self.origin.as_ref().is_some_and(|origin| {
                    event.payload["sessionId"] == origin.session_id
                        && event.payload["instance"] == origin.instance
                        && event.payload.get("parent").is_none()
                        && event
                            .payload
                            .get("generation")
                            .is_none_or(|generation| generation.as_i64() == Some(origin.generation))
                }),
                kind::SUBMISSION_STATUS if event.payload["acceptance"] == "pending" => false,
                // Refused commands (e.g. unsupported attachments) never call the
                // exit handler. A successful exit stops ingress before settlement.
                kind::SUBMISSION_RECEIPT
                | kind::SUBMISSION_STATUS
                | kind::IMAGE_SUBMIT_REJECTED
                | kind::IMAGE_SUBMIT_ACCEPTED => self
                    .command
                    .as_deref()
                    .is_some_and(|id| event.payload["submissionId"] == id),
                _ => false,
            }
    }
}

#[test]
fn only_the_released_exit_window_disarms_the_host_timeout() {
    for mut action in [TuiAction::quit(), TuiAction::command_submit("/exit")] {
        action.origin = Some(crate::dto::ActionOrigin {
            session_id: "root".into(),
            instance: "writer".into(),
            generation: 3,
            pane: crate::dto::Pane::Main,
        });
        let wait = QuitWait::start(&action).unwrap();
        let release = |id: &str, instance: &str, generation: i64| {
            PresentationEvent::new(
                u32::MAX,
                kind::SESSION_RELEASED,
                serde_json::json!({"sessionId":id, "instance":instance, "generation":generation}),
            )
            .with_control(true)
        };
        assert!(!wait.cancelled(&release("other", "writer", 3)));
        assert!(!wait.cancelled(&release("root", "old", 3)));
        assert!(!wait.cancelled(&release("root", "writer", 2)));
        assert!(wait.cancelled(&release("root", "writer", 3)));
    }
}

#[test]
fn only_root_exit_actions_arm_the_host_timeout() {
    for line in ["/quit", "/exit ", "/exit\targument"] {
        let action = TuiAction::command_submit(line);
        let wait = QuitWait::start(&action).unwrap();
        let receipt = |id| {
            PresentationEvent::new(
                u32::MAX,
                kind::SUBMISSION_RECEIPT,
                serde_json::json!({"submissionId": id}),
            )
            .with_control(true)
        };
        assert!(!wait.cancelled(&receipt("other")));
        let mut pending = receipt(action.submission_id.as_deref().unwrap());
        pending.kind = kind::SUBMISSION_STATUS.into();
        pending.payload["acceptance"] = "pending".into();
        assert!(!wait.cancelled(&pending));
        assert!(wait.cancelled(&receipt(action.submission_id.as_deref().unwrap())));
    }
    let wait = QuitWait::start(&TuiAction::quit()).unwrap();
    assert!(
        wait.cancelled(
            &PresentationEvent::new(
                u32::MAX,
                kind::COMMAND_RESULT,
                serde_json::json!({"quitCancelled":true}),
            )
            .with_control(true)
        )
    );
    for line in [
        "/quit-later",
        "/exit/path",
        "/shell /quit",
        "!/quit",
        "/exit\u{a0}",
    ] {
        assert!(QuitWait::start(&TuiAction::command_submit(line)).is_none());
    }
    let mut side = TuiAction::command_submit("/exit");
    side.origin = Some(crate::dto::ActionOrigin {
        session_id: "parent".into(),
        instance: "one".into(),
        generation: 1,
        pane: crate::dto::Pane::Side,
    });
    assert!(QuitWait::start(&side).is_none());
}

/// The boundary anchor of the newest durable event in `events` that belongs to
/// `session`. Controls (`seq == u32::MAX`), transient stream frames and foreign
/// sessions never advance a durable watermark and never name its boundary.
/// `after` restricts the search to a warm delta suffix while preserving
/// `seq = 0` for the full-history case.
fn durable_anchor(
    events: &[PresentationEvent],
    session: &str,
    after: Option<u32>,
) -> Option<crate::tui::history_cache::PrefixAnchor> {
    events
        .iter()
        .filter(|ev| ev.seq != u32::MAX && !ev.is_control() && !ev.is_transient())
        .filter(|ev| after.is_none_or(|bound| ev.seq > bound))
        .filter(|ev| {
            ev.session_id
                .as_deref()
                .is_none_or(|session_id| session_id == session)
        })
        .max_by_key(|ev| ev.seq)
        .map(crate::tui::history_cache::PrefixAnchor::of)
}

/// Keep the "session currently folded into the model + its boundary anchor and
/// host prefix proof" tracking current. Only a boundary that equals the
/// model's actual watermark is trusted; anything else is a refusal to cache an
/// unproven prefix.
fn track_cached_history(
    model: &TimelineModel,
    tracking: &std::sync::Mutex<Option<crate::tui::HistoryTracking>>,
    round_anchor: Option<crate::tui::history_cache::PrefixAnchor>,
    digest: Option<(String, u32)>,
) {
    let (Some(session), Some(generation), Some(applied)) = (
        model.session_id(),
        model.generation(),
        model.history_watermark(),
    ) else {
        *tracking.lock().unwrap() = None;
        return;
    };
    let session = session.to_string();
    let mut tracked = tracking.lock().unwrap();
    let previous = tracked.as_ref().filter(|cached| {
        cached.session == session
            && cached.generation == generation
            && cached.applied_seq == applied
    });
    let anchor = round_anchor
        .filter(|anchor| anchor.seq == applied)
        .or_else(|| previous.map(|cached| cached.anchor.clone()));
    // The digest belongs to the full prefix at `applied`. It may come from the
    // batch just folded or, when nothing new landed, from the tracked proof.
    // A direct `pushEvents` replay carries no digest; it is stored empty and
    // the TS warm probe treats an empty digest as unprovable (full replay).
    let (digest, projection_version) = digest
        .or_else(|| previous.map(|cached| (cached.digest.clone(), cached.projection_version)))
        .unwrap_or_default();
    *tracked = anchor.map(|anchor| crate::tui::HistoryTracking {
        session,
        generation,
        applied_seq: applied,
        anchor,
        digest,
        projection_version,
    });
}

/// Publish the applied model identity/watermark for diagnostics and the
/// real-napi acceptance probes (never part of the product surface).
fn publish_tui_snapshot(
    shared: &SharedState,
    model: &TimelineModel,
    restore_us: Option<u64>,
    fold_us: Option<u64>,
) {
    let identity = TuiSnapshot {
        session_id: model.session_id().map(str::to_string),
        generation: model
            .generation()
            .and_then(|value| u32::try_from(value).ok()),
        applied_seq: model.history_watermark(),
        nodes: u32::try_from(model.fullscreen().nodes().len()).unwrap_or(u32::MAX),
        ..TuiSnapshot::default()
    };
    if let Ok(mut current) = shared.tui_snapshot.lock() {
        // A measurement survives until the next batch of the same kind.
        let restore = restore_us.or(current.history_restore_us);
        let fold = fold_us.or(current.history_fold_us);
        // Full node-text sampling is diagnostic-only: the product loop
        // maintains the cheap identity/count fields every round and never
        // materializes the joined body. An explicit diagnostics request
        // materializes it on demand — freshly when the model changed this
        // round (dirty is cleared at render, after publish) or the snapshot
        // holds no content yet; otherwise the previous body carries over by
        // move, never re-joined or cloned on a quiet tick.
        let sampling = shared.content_request.load(Ordering::SeqCst);
        let content = if !sampling {
            None
        } else if model.dirty || current.content.is_none() {
            Some(
                model
                    .fullscreen()
                    .nodes()
                    .iter()
                    .map(|node| {
                        format!(
                            "{}|{:?}|{}|{}|{}|{}",
                            node.seq,
                            node.kind,
                            node.title,
                            node.body,
                            node.shadowed,
                            node.execution_call_id().unwrap_or("")
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n"),
            )
        } else {
            current.content.take()
        };
        *current = TuiSnapshot {
            history_restore_us: restore,
            history_fold_us: fold,
            content,
            ..identity
        };
    }
}

fn terminal_error_action(error: &io::Error, output: &impl std::os::fd::AsFd) -> TuiAction {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};

    // A PTY can fail a draw before Node dispatches SIGHUP. Only a confirmed
    // hangup makes it unsafe to print the fatal diagnostic to that terminal.
    if error.raw_os_error() == Some(rustix::io::Errno::IO.raw_os_error()) {
        let mut fds = [PollFd::new(output, PollFlags::OUT)];
        if poll(&mut fds, Some(&Timespec::default())).is_ok()
            && fds[0].revents().contains(PollFlags::HUP)
        {
            let mut action = TuiAction::quit();
            action.reason = Some("hangup".into());
            return action;
        }
    }
    TuiAction::fatal(error)
}

#[test]
fn only_eio_on_a_hung_up_output_requests_host_shutdown() {
    let (output, peer) = std::os::unix::net::UnixStream::pair().unwrap();
    let eio = io::Error::from(rustix::io::Errno::IO);
    assert_eq!(terminal_error_action(&eio, &output).r#type, "fatal");
    drop(peer);
    let action = terminal_error_action(&eio, &output);
    assert_eq!(action.r#type, "quit");
    assert_eq!(action.reason.as_deref(), Some("hangup"));
    let failure = io::Error::other("draw failure");
    assert_eq!(terminal_error_action(&failure, &output).r#type, "fatal");
}

/// Worker lifecycle seam: run returns after its terminal guard is dropped.
/// Production supplies run_tui; tests inject an I/O failure at this boundary.
pub fn run_tui_worker(
    shared: &SharedState,
    forwarder: &dyn ActionForwarder,
    run: impl FnOnce() -> io::Result<()>,
) {
    let result = run();
    shared.ui_stopped.store(true, Ordering::SeqCst);
    if let Err(error) = result {
        // The production TSFN has an unbounded queue. Closing means dispose
        // already owns shutdown; no UI retry loop or new transport is needed.
        let _ = forwarder.forward(terminal_error_action(&error, &io::stdout()));
    }
}

/// Run the TUI on the calling thread until `quit_requested` (dispose / Ctrl+C
/// idle). The terminal is restored on every exit path.
pub fn run_tui(
    shared: &SharedState,
    forwarder: &dyn ActionForwarder,
    picker: Option<PickerOptions>,
) -> io::Result<()> {
    let mode = match picker {
        Some(options) => TuiMode::Picker(PickerModel::new(&options)),
        None => TuiMode::Chat(TimelineModel::new()),
    };
    run_loop(
        shared,
        forwarder,
        mode,
        CrosstermBackend::new(io::stdout()),
        false,
    )
    .map(|_| ())
}

/// The same loop with a caller-supplied initial phase, returning the final
/// phase. Test seam: integration tests drive
/// the REAL batch loop and inspect the projection between `quit_requested`-
/// bounded rounds — each call runs the loop body (ingress drain → resync
/// handshake → batch application → replay-tail gate → action forward →
/// render) until the quit check passes. No napi surface, no behavior change
/// for [`run_tui`].
pub fn run_tui_with_mode(
    shared: &SharedState,
    forwarder: &dyn ActionForwarder,
    mode: TuiMode,
) -> io::Result<TuiMode> {
    let backend = FixedSizeBackend::new(CrosstermBackend::new(io::sink()), 100, 30);
    run_loop(shared, forwarder, mode, backend, true)
}

fn run_loop<B: Backend<Error = io::Error> + std::io::Write>(
    shared: &SharedState,
    forwarder: &dyn ActionForwarder,
    mut mode: TuiMode,
    backend: B,
    headless: bool,
) -> io::Result<TuiMode> {
    // 首帧 locale = 环境推断（跟随系统语言，不落盘）；此后以 TS 推送的
    // `status_snapshot.values.locale`（language 设置的单一事实源）为准。
    // Headless 测试驱动钉住 zh —— 集成断言以 zh 面为准，不受宿主 shell 的
    // LANG/LC_ALL 漂移影响（locale 切换行为由 i18n 单测与渲染面单测覆盖）。
    if headless {
        crate::i18n::set_locale(crate::i18n::Locale::Zh);
    } else {
        crate::i18n::init_from_env();
    }
    let _guard = (!headless).then(|| TerminalGuard);
    if !headless {
        enable_raw_mode()?;
        // Minimal/主屏（primary screen）直接用键——kitty 旗标按 screen 持有。
        // 先防御性 pop 一次再 push（见 `kitty_primary_handshake`）。
        kitty_primary_handshake();
        execute!(
            io::stdout(),
            crossterm::event::EnableBracketedPaste,
            cursor::Hide
        )?;
    }
    crate::theme::init();

    let mut terminal = Terminal::with_options(
        BatchAppendBackend::new(backend),
        TerminalOptions {
            viewport: Viewport::Inline(4),
        },
    )?;

    if let TuiMode::Chat(model) = &mut mode {
        model.update_terminal_area(terminal.last_known_area());
        model.user_terminal.set_drawer_window(
            terminal.last_known_area(),
            model.screen_mode == ScreenMode::Fullscreen,
        );
    }

    let mut terminal_copy = super::terminal_copy::TerminalCopy::new(headless);
    let mut quit_wait: Option<QuitWait> = None;

    // Startup phase: picker first when candidate sessions were
    // supplied; the chat phase starts on the `chat_start` control event.
    // Control events (config / commands) pushed while the picker is still
    // showing (e.g. the command-registry view installs before the chat phase)
    // are buffered and applied to the chat model on `chat_start`.
    let mut picker_controls: Vec<PresentationEvent> = Vec::new();
    let mut mode_dirty = true;
    let mut textarea = TextArea::new();
    let mut team = super::team::TeamWorkspace::default();
    let mut focus_reporting = false;
    let mut reading = super::selection::ReadingRuntime::default();
    let mut textarea_state = TextAreaState::default();
    let mut last_frame = Instant::now() - FRAME_INTERVAL;
    let mut window = None;
    let mut gap: Option<PendingGap> = None;
    // A sealed dedicated history batch was folded this round: the replay
    // notification suppression + tail-orphan resolution below apply to it
    // exactly as they do to a control-tier replay batch. Assigned per round.
    let mut history_replay;
    // Unit 4: byte-capped LRU of pure folded history for warm switch-back.
    // Shared with the JS-thread checkpoint query (`historyPrefix`) so a warm
    // switch-back can send ONLY the delta suffix across the napi boundary.
    let history_cache = shared.history_cache.clone();
    // The session whose folded history is currently IN the chat model, with the
    // bind generation and the boundary anchor of its last durable event. Held on
    // `shared` (not loop-local): the TUI's test driver runs one
    // `quit_requested`-bounded round per call, and a stash/invalidations must
    // still hold across those rounds. A reset of this session (fork/rewind) must
    // invalidate any cached prefix, never reuse it.
    let tracking = shared.history_tracking.clone();

    // 无备用屏终端（TERM=dumb / 缺失）boot 直接降级
    // Minimal + 提示一次（Fullscreen 副屏在哑终端只会污染输出）。后续
    // /fullscreen 与 startupScreenMode 由 apply 侧同一守卫拦截。
    if !headless {
        let env = crate::terminal_env::TerminalEnv::current();
        if let TuiMode::Chat(model) = &mut mode {
            if !env.inline_capable && model.screen_mode == ScreenMode::Fullscreen {
                model.enter_minimal_mode();
                model.screen_mode = ScreenMode::Minimal;
                let mut text = tr(k::TERMINAL_MINIMAL_DOWNGRADED).to_string();
                if env.multiplexer != crate::terminal_env::Multiplexer::None {
                    text.push_str(&tw!(
                        k::TERMINAL_MULTIPLEXER,
                        "name" => env.multiplexer.label()
                    ));
                }
                model.command_hint = Some(CommandHint::new(text, HintOutcome::Warning));
            }
        }
        // 启动期键入捕获 —— 首帧 poll
        // 前已在 tty 缓冲里的输入（进程拉起/握手/首帧窗口期打字或粘贴）先排干，
        // 再按**到达顺序**经常规事件分发回放，保证不丢。genuine typing =
        // Key Press（Release 无文本）+ bracketed `Event::Paste`（Grok
        // `is_typeahead_event` 合同）；Mouse/Resize/Focus 等非输入事件不回放
        // —— 尺寸由首帧 draw 的 autoresize 采纳（见 terminal/terminal.rs），
        // 首帧前也没有稳定的鼠标几何。纯函数入口 `apply_captured_events` 由
        // 集成测试直测。
        let mut captured: Vec<Event> = Vec::new();
        // The tty backend needs a positive timeout to inspect buffered input.
        while !shared.quit_requested.load(Ordering::SeqCst)
            && event::poll(Duration::from_millis(1)).unwrap_or(false)
        {
            match event::read() {
                Ok(Event::Key(key)) if key.kind != KeyEventKind::Release => {
                    captured.push(Event::Key(key));
                }
                Ok(paste @ Event::Paste(_)) => captured.push(paste),
                Ok(_) => {}
                Err(_) => break,
            }
        }
        apply_captured_events(&captured, shared, &mut mode, &mut textarea);
    }

    loop {
        // `image-submit-rejected` 回执与 pre-step 读失败恢复都在 apply
        // 里把草稿副本排入 `draft_restore`；帧循环顶部（ingress drain 之前）
        // 消费来源会话匹配的副本，把 text + chips 元数据重建回 composer
        // （textarea 元素 + chip metadata 双重建，best-effort：element_id
        // 失效后重新插入、chips 元数据按副本恢复）。旧图片 rejected 语义：
        // composer 已出现新草稿时丢弃旧副本；读失败恢复语义：保留副本、显示
        // 等待 notice，composer 清空后再按原顺序恢复。失败不丢 pending：
        // apply 已把 reason 写入 paste_notice（可见）。
        if let TuiMode::Chat(model) = &mut mode {
            reconcile_editor(model, &mut textarea);
        }

        // 1. Drain JS → Rust ingress (control → durable → delta order)
        //    together with whatever sealed batches are already enqueued, under
        //    ONE lock acquisition (nothing is torn mid-drain). A reset
        //    and its seal are NOT guaranteed to land in the same drain — they
        //    may arrive in successive rounds; the sealed-batch window check
        //    below binds each batch to the window the model actually holds.
        let (events, sealed_batches, delivered_window, missing) = {
            let mut ingress = shared.ingress.lock().unwrap();
            ingress.drain_work()
        };

        // Ingress discards the old ordinary tier at a reset. Its gap belongs
        // to the last window in this drain, even if that window just opened.
        let mut replay_batch = false;
        // Per-round: a sealed history batch folded IN THIS drain only.
        history_replay = false;
        // Unit 4: the boundary event of the newest durable fact applied this
        // round (sealed batch, resync suffix or live ordinary). It becomes the
        // cache anchor only when it names the model's actual watermark.
        let mut round_anchor: Option<PrefixAnchor> = None;
        // Diagnostics: the last warm restore / full fold cost (microseconds).
        let mut restore_us: Option<u64> = None;
        let mut fold_us: Option<u64> = None;
        // the host prefix proof (digest, projection version) of the
        // batch folded this round, recorded when it names the model watermark.
        let mut round_digest: Option<(String, u32)> = None;
        let mut snapshots = Vec::new();
        let mut ordinary = Vec::new();
        let mut controls = Vec::new();
        for ev in events {
            if quit_wait.as_ref().is_some_and(|wait| wait.cancelled(&ev)) {
                quit_wait = None;
            }
            match ev.kind.as_str() {
                kind::TERMINAL_COPY if ev.control == Some(true) => {
                    if let Some(result) = terminal_copy.start(
                        &ev,
                        terminal.backend_mut(),
                        shared.quit_requested.load(Ordering::SeqCst),
                    ) {
                        shared.sink.lock().unwrap().push(result);
                    }
                }
                kind::SESSION_RESET => {
                    gap = None;
                    snapshots.clear();
                    replay_batch = true;
                    controls.push(ev);
                }
                kind::CHAT_START => {
                    replay_batch = true;
                    controls.push(ev);
                }
                kind::RESYNC => snapshots.push(ev),
                _ if ev.is_control() => controls.push(ev),
                _ => ordinary.push(ev),
            }
        }
        if window != delivered_window {
            gap = None;
            window = delivered_window.clone();
        }

        // 1.6 Stash the outgoing session's pure folded history into the LRU
        //     when a reset for a DIFFERENT session is about to replace it. The
        //     reset event itself is in `controls` and has not been applied yet,
        //     so the model still holds the outgoing fold. Only the log-derived
        //     part moves (Unit 4); draft/card/shell/overlay state never does.
        //
        //     The production generation is the transition coordinator's global
        //     counter and increments on EVERY switch (`A gen 1 -> B gen 2 -> A
        //     gen 3`), so the generation MUST NOT gate the stash. The cache is
        //     keyed by session id and carries the boundary anchor; the warm
        //     probe validates that anchor against the replayed log.
        //
        //     A reset of the SAME session with a NEW generation (fork/rewind)
        //     belongs to a different log: drop the old cached prefix instead
        //     of stashing the outgoing fold as if it were the new generation.
        let outgoing_fold = tracking.lock().unwrap().clone();
        if let TuiMode::Chat(model) = &mut mode
            && let Some(proof) = outgoing_fold
            && let Some(incoming) = controls
                .iter()
                .find(|control| control.kind == kind::SESSION_RESET)
                .or_else(|| {
                    // The LAST preview that will actually apply decides the
                    // stash: a stale or rejected preview earlier in the same
                    // drain must not suppress stashing the outgoing session
                    // before a valid later preview replaces it.
                    controls.iter().rev().find(|control| {
                        control.kind == kind::SESSION_PREVIEW
                            && model.session_preview_will_apply(control)
                    })
                })
        {
            // Invariant: a rejected preview never reaches the stash — `incoming`
            // is the reset or the LAST preview this model will apply (guard above).
            let incoming_session = incoming
                .payload
                .get("sessionId")
                .and_then(|value| value.as_str())
                .unwrap_or_default();
            let incoming_generation = incoming
                .payload
                .get("generation")
                .and_then(|value| value.as_u64())
                .unwrap_or(proof.generation);
            if incoming_session != proof.session.as_str() {
                // The tracking proof must still name the folded boundary, and
                // the model must be entirely durable-derived: a transient
                // streaming/thinking node makes the prefix non-stashable until
                // an authoritative durable rebuild replaces it.
                match model.history_watermark() {
                    Some(applied)
                        if proof.anchor.seq == applied
                            && proof.applied_seq == applied
                            && model.is_stashable() =>
                    {
                        let history = model.take_pure_history();
                        history_cache.lock().unwrap().insert_with_proof(
                            &proof.session,
                            applied,
                            proof.anchor,
                            history,
                            proof.digest,
                            proof.projection_version,
                        );
                    }
                    _ => {
                        history_cache.lock().unwrap().remove(&proof.session);
                    }
                }
                *tracking.lock().unwrap() = None;
            } else if incoming_generation != proof.generation {
                history_cache.lock().unwrap().remove(&proof.session);
                *tracking.lock().unwrap() = None;
            }
        }
        if let TuiMode::Chat(model) = &mut mode {
            for ev in controls {
                // A branch has no resume picker to capture the editor. Stash
                // only when the reset actually arrives, before it clears chips
                // and references. A refused fork leaves the editor untouched.
                if ev.kind == kind::SESSION_RESET
                    && ev.payload["sessionSwitch"] == true
                    && ev.payload["resumeRequestId"].as_str().is_none()
                    && !model.resume_wait.active()
                {
                    model.capture_session_draft(&textarea);
                }
                if ev.kind == kind::SESSION_RELEASED {
                    model.release_window(&ev, &mut textarea, &mut team);
                } else if let Some(receipt) = ev.selection_receipt() {
                    reading.receipt(
                        &mut super::selection::Workspace {
                            root: model,
                            editor: &mut textarea,
                            team: &mut team,
                            shared,
                        },
                        receipt,
                    );
                } else if !team.apply(&ev, model) {
                    model.apply(&ev);
                }
            }
        } else {
            for ev in controls {
                if let TuiMode::Picker(_) = &mode {
                    // Only the chat-start control switches the phase; the
                    // window's durable events land in this drain when they are
                    // already enqueued, or in a later one — the sealed-batch
                    // window check binds by window either way. Other control
                    // events (config/commands) are buffered for the chat.
                    if ev.kind == kind::CHAT_START {
                        let mut model = TimelineModel::new();
                        // the chat_start payload itself carries the
                        // session cwd — apply it before the buffered controls.
                        model.apply(&ev);
                        mode = TuiMode::Chat(model);
                        mode_dirty = true;
                        let buffered = std::mem::take(&mut picker_controls);
                        if let TuiMode::Chat(model) = &mut mode {
                            for control in &buffered {
                                if !team.apply(control, model) {
                                    model.apply(control);
                                }
                            }
                        }
                    } else {
                        picker_controls.push(ev);
                    }
                }
            }
        }
        if let TuiMode::Chat(model) = &mut mode {
            shared.sink.lock().unwrap().bind(
                model.session_id.as_deref(),
                model.instance.as_deref(),
                model.generation,
            );
            team.sync_job_reader(model, shared);
            flush_control_actions(model, &mut textarea, shared);
        }
        // 1.5 Fold any SEALED dedicated history batch. `drain_work()` above
        //     took the controls and the sealed batches under ONE ingress lock;
        //     a reset and its seal MAY still land in successive drains, and
        //     the window check below binds each batch to the window the model
        //     holds. The controls applied above bind the model
        //     identity/locale/config before the history lands. The batch
        //     bypasses the live durable ring (a long replay cannot overflow
        //     it) and defers projection maintenance to one rebuild at the
        //     seal; the durable watermark advances with the batch's declared
        //     end, not per frame, and input is not latched per frame.
        for batch in sealed_batches {
            if let TuiMode::Chat(model) = &mut mode {
                let window_matches = model
                    .session_id()
                    .is_some_and(|current| current == batch.session_id)
                    && u64::try_from(batch.generation).ok() == model.generation;
                if !window_matches {
                    // Safety net for a batch that names the ingress's active
                    // window but cannot bind: never drop its frames silently.
                    // Rebuild that window from seq 0 (the model identity will be
                    // reset by the host's replay).
                    if delivered_window.as_ref().is_some_and(|current| {
                        current.session_id == batch.session_id
                            && current.generation == batch.generation
                    }) {
                        let pending = gap.get_or_insert_with(|| PendingGap {
                            from: 0,
                            through: batch.end_seq,
                            deferred: Vec::new(),
                        });
                        pending.from = 0;
                        pending.through = pending.through.max(batch.end_seq);
                        if let Some(current) = &delivered_window {
                            shared
                                .sink
                                .lock()
                                .unwrap()
                                .push(TuiAction::resync(0, current));
                        }
                    }
                    continue;
                }
                // The batch's declared end is authoritative: a warm delta
                // batch carries only the suffix (or nothing when the log is
                // unchanged), so the max frame seq is NOT the log watermark.
                match batch.delta_from {
                    // Unit 4 warm switch-back: restore the prefix CLAIMED at
                    // begin and fold ONLY `seq > applied_seq`. The reservation
                    // travels with the batch, so cache eviction/invalidation
                    // between begin and seal can no longer lose it.
                    Some(applied_seq) => {
                        // Minimal's print-once ledger cannot be rebuilt
                        // from a restored node prefix — its already-printed
                        // rows live in the terminal, not the model. Entering
                        // Minimal through a delta would leave the rows missing.
                        // Require a full replay instead; the print ledger's
                        // per-session dedupe then keeps a second return
                        // byte-identical with zero duplicates.
                        let minimal = model.screen_mode == ScreenMode::Minimal;
                        match batch
                            .reserved
                            .filter(|cached| cached.applied_seq == applied_seq)
                            .filter(|_| !minimal)
                        {
                            Some(cached) => {
                                let cached_anchor = cached.anchor.clone();
                                let started = Instant::now();
                                model.restore_pure_history(cached.history);
                                model.apply_history_delta(&batch.events, applied_seq);
                                restore_us = Some(
                                    u64::try_from(started.elapsed().as_micros())
                                        .unwrap_or(u64::MAX),
                                );
                                round_anchor = Some(
                                    durable_anchor(
                                        &batch.events,
                                        &batch.session_id,
                                        Some(applied_seq),
                                    )
                                    .unwrap_or(cached_anchor),
                                );
                                round_digest =
                                    Some((batch.digest.clone(), batch.projection_version));
                                history_replay = true;
                            }
                            None => {
                                // A delta without its proven prefix can never
                                // render a bare suffix. Enter the explicit
                                // "awaiting full snapshot" state from seq 0 and
                                // ask the host to rebuild the whole log. The
                                // pending gap makes the `rust-request` reply
                                // accepted (it is not limited to a live gap).
                                history_cache.lock().unwrap().remove(&batch.session_id);
                                if let Some(current) = &window
                                    && model.session_id() == Some(current.session_id.as_str())
                                {
                                    let through =
                                        model.history_watermark().unwrap_or(0).max(batch.end_seq);
                                    let pending = gap.get_or_insert_with(|| PendingGap {
                                        from: 0,
                                        through,
                                        deferred: Vec::new(),
                                    });
                                    pending.from = 0;
                                    pending.through = pending.through.max(through);
                                    model.notice_resync();
                                    shared
                                        .sink
                                        .lock()
                                        .unwrap()
                                        .push(TuiAction::resync(0, current));
                                }
                            }
                        }
                    }
                    // Full replay after a miss/miss-probe: the old entry can
                    // never sit on top of the rebuilt history.
                    None => {
                        history_cache.lock().unwrap().remove(&batch.session_id);
                        let started = Instant::now();
                        model.begin_history_batch_fold();
                        for event in &batch.events {
                            model.apply(event);
                        }
                        model.end_history_batch_fold();
                        fold_us =
                            Some(u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX));
                        // The sealed batch IS a replay batch: it produces no
                        // notifications and its tail is the authoritative log
                        // prefix once every event is in the model. Tail-orphan
                        // settlement is deferred to the single caught-up gate
                        // below, never here.
                        model.take_pending_notifications();
                        round_anchor = durable_anchor(&batch.events, &batch.session_id, None);
                        round_digest = Some((batch.digest.clone(), batch.projection_version));
                        history_replay = true;
                    }
                }
            }
        }
        let mut snapshot_cutoff = None;
        if let TuiMode::Chat(model) = &mut mode {
            let mut request = None;
            if let Some((from, through)) = missing {
                let pending = gap.get_or_insert_with(|| PendingGap {
                    from,
                    through,
                    deferred: Vec::new(),
                });
                pending.from = pending.from.min(from);
                if through >= pending.through {
                    pending.through = through;
                    request = Some(model.replay_from_seq(from));
                }
                model.notice_resync();
            }
            if let Some(current) = &window
                && model.session_id() == Some(current.session_id.as_str())
                && model.generation == u64::try_from(current.generation).ok()
            {
                for ev in snapshots {
                    if DisplayWindow::from_payload(&ev.payload).as_ref() != Some(current) {
                        continue;
                    }
                    let requested = match ev.payload.get("origin").and_then(|v| v.as_str()) {
                        Some("rust-request") if gap.is_some() => true,
                        Some("host-gap") => false,
                        _ => continue,
                    };
                    let Some(cutoff) = ev
                        .payload
                        .get("lastSeq")
                        .and_then(|v| v.as_u64())
                        .and_then(|v| u32::try_from(v).ok())
                    else {
                        continue;
                    };
                    if gap.as_ref().is_some_and(|pending| cutoff < pending.through) {
                        continue;
                    }
                    let floor = model.replay_from_seq(0);
                    if !requested && cutoff < floor {
                        continue;
                    }
                    let Some(events) = ev.payload.get("events").and_then(|v| v.as_array()) else {
                        continue;
                    };
                    let suffix: Vec<_> = events
                        .iter()
                        .filter_map(|v| serde_json::from_value::<PresentationEvent>(v.clone()).ok())
                        .filter(|ev| {
                            ev.seq >= floor
                                && ev.seq <= cutoff
                                && ev
                                    .session_id
                                    .as_ref()
                                    .is_none_or(|id| id == &current.session_id)
                        })
                        .collect();
                    model.apply_resync_snapshot(&suffix);
                    if let Some(anchor) = durable_anchor(&suffix, &current.session_id, None) {
                        round_anchor = Some(anchor);
                    }
                    if let Some(mut pending) = gap.take() {
                        ordinary.append(&mut pending.deferred);
                    }
                    request = None;
                    snapshot_cutoff = Some(cutoff);
                }
                if let Some(from) = request {
                    shared
                        .sink
                        .lock()
                        .unwrap()
                        .push(TuiAction::resync(from, current));
                }
                if let Some(cutoff) = snapshot_cutoff {
                    shared
                        .ingress
                        .lock()
                        .unwrap()
                        .acknowledge_snapshot(current, cutoff);
                }
            }
            ordinary.sort_by_key(|ev| ev.seq);
            for ev in ordinary {
                if let Some(pending) = &mut gap
                    && ev.seq >= pending.from
                {
                    pending.deferred.push(ev);
                } else if snapshot_cutoff.is_none_or(|cutoff| ev.seq > cutoff) {
                    let durable = ev.seq != u32::MAX
                        && !ev.is_control()
                        && !ev.is_transient()
                        && ev
                            .session_id
                            .as_deref()
                            .is_none_or(|id| model.session_id() == Some(id));
                    model.apply(&ev);
                    if durable {
                        round_anchor = Some(PrefixAnchor::of(&ev));
                    }
                }
            }
        }
        if gap.is_none()
            && let TuiMode::Chat(model) = &mut mode
        {
            model.finish_brand_replay();
        }
        // the one-time branch-source row is appended only after
        // the child replay reaches `chat_start.replayThroughSeq`. Checking on
        // every drain covers a replay split across ingress batches and the
        // covering resync snapshot; the pending notice is session-bound and
        // clears itself if the session changes first.
        if let TuiMode::Chat(model) = &mut mode {
            model.flush_branch_notice();
            if model.resume_wait.overdue() && model.transient_notice_text().is_none() {
                model.set_transient_notice(tr(k::RESUME_WAIT_UNKNOWN));
            }
            if replay_batch || snapshot_cutoff.is_some() {
                model.check_pending_submissions(shared);
                team.check_pending_submissions(model, shared);
                if let Some(id) = model.session_id() {
                    model.side_chat.check_pending_submissions(id);
                }
            }
            flush_picker_actions(model, shared);
            if let (Some(parent), Some(generation)) = (model.session_id.clone(), model.generation) {
                model.side_chat.tick(&parent, generation, shared);
                let results = model.side_chat.take_hidden_results(&parent);
                model.show_side_results(results);
                if let Some(text) = model.side_chat.return_draft.take() {
                    model.pending_draft_prefill = Some(text);
                }
            }
        }
        // Unit 4: remember the exact boundary event of the model's current fold
        // so the next switch-away can stash a prefix whose identity the host
        // can prove against its replay. `round_anchor` names this round's newest
        // durable fact; it is trusted only when it equals the model watermark.
        if let TuiMode::Chat(model) = &mut mode {
            track_cached_history(model, &tracking, round_anchor, round_digest);
            publish_tui_snapshot(shared, model, restore_us, fold_us);
        }
        // 重放批次（chat_start/session_reset 携带的持久前
        // 缀、snapshot 覆盖后的补齐批次）不产生通知——resume/补洞静默，通知
        // 只属于 live 事件。apply 是纯折函数，重放产生的挂起通知在此丢弃。
        if (replay_batch || history_replay || snapshot_cutoff.is_some())
            && let TuiMode::Chat(model) = &mut mode
        {
            model.take_pending_notifications();
        }
        // the batch's durable suffix is
        // the authoritative log tail ONLY once the window is fully caught up:
        // no pending gap, no brand replay, and no live event still waiting in
        // the ingress. Settling anywhere earlier (e.g. at batch end while a
        // live `compaction/end` or a gap recovery is still pending) would drop
        // the original `compaction/start` and leave a marker stuck forever.
        if let TuiMode::Chat(model) = &mut mode
            && (replay_batch || history_replay || model.presentation.replay_tail_orphan_owed())
        {
            let caught_up = gap.is_none()
                && model.brand_replay_through.is_none()
                && shared.ingress.lock().unwrap().live_queue_empty();
            model
                .presentation
                .resolve_replay_tail_orphans_gated(caught_up);
        }

        // 1.7 Unit 5A: the `/resume` cursor's dwell timer. One emission per
        //     settled selection (and one `None` when the cursor moves or the
        //     overlay closes) drives the host's read-only log pre-warm. The
        //     timer lives here because every path that moves the cursor — keys,
        //     mouse, a re-push relocating it — only writes `cursor`.
        if let TuiMode::Chat(model) = &mut mode
            && let Some(hover) = model
                .resume_picker_mut()
                .and_then(|picker| picker.poll_hover(Instant::now()))
        {
            shared
                .sink
                .lock()
                .unwrap()
                .push(TuiAction::resume_hover(hover));
        }

        // Drain Rust → JS actions before checking for quit.
        if let Some(result) = terminal_copy.poll(
            terminal.backend_mut(),
            shared.quit_requested.load(Ordering::SeqCst),
        ) {
            shared.sink.lock().unwrap().push(result);
        }
        let actions = shared.sink.lock().unwrap().drain_prepared(|action| {
            if let TuiMode::Chat(model) = &mut mode {
                model.attach_model_drafts(action);
                if action.side_window.is_some() {
                    return;
                }
                model.note_submission_attempt(action);
                match action.r#type.as_str() {
                    "subagent-transcript-open" => team.note_opening(action, model),
                    "quit" | "command-submit" | "resume-apply" | "resume-archive"
                    | "resume-unarchive" | "fork-apply" | "rewind-apply" | "agent-preset-apply"
                    | "workspace" | "resume-delete" => {
                        let probe = shared.paste_probe_rx.lock().unwrap();
                        let probing = probe
                            .as_ref()
                            .and_then(|probe| probe.session_id.as_deref().or(model.session_id()));
                        model.attach_leave_drafts(&textarea, &team, action, probing);
                    }
                    _ => {}
                }
            }
        });
        if quit_wait.is_none() {
            quit_wait = actions.iter().find_map(QuitWait::start);
        }
        let mut remaining = actions.into_iter();
        while let Some(action) = remaining.next() {
            if !forwarder.forward(action.clone()) {
                // TSFN queue-full: retain the failed action AND every action
                // after it. Requeue in reverse because requeue inserts at the
                // front; this preserves the original durable/control order
                // and prevents a later action overtaking the failed one.
                let mut retry = remaining.collect::<Vec<_>>();
                retry.insert(0, action);
                for action in retry.into_iter().rev() {
                    shared.sink.lock().unwrap().requeue(action);
                }
                break;
            }
            if forwarder.disconnected() && !shared.quit_requested.load(Ordering::SeqCst) {
                return Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "action bridge closed",
                ));
            }
        }

        if shared.quit_requested.load(Ordering::SeqCst) && shared.sink.lock().unwrap().is_empty() {
            // Only leave once the quit/cancel actions have actually been
            // accepted by the TSFN; a QueueFull requeue keeps the loop alive
            // so the retained action is retried next iteration.
            break;
        }

        // A stalled JS thread cannot call dispose. Returning drops the terminal
        // guard before the worker attempts to notify the host of the failure.
        if quit_wait
            .as_ref()
            .is_some_and(|wait| wait.started.elapsed() >= Duration::from_secs(15))
        {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "quit timed out waiting for the host",
            ));
        }

        // 3.5: drain a completed clipboard probe (Ctrl+V) and apply it
        // to the composer between frames — the osascript probe thread lands
        // its outcome here instead of blocking the input loop.
        {
            let mut guard = shared.paste_probe_rx.lock().unwrap();
            if let Some(probe) = guard.as_ref() {
                match probe.receiver.try_recv() {
                    Ok(outcome) => {
                        if let Some(outcome) = team.apply_probe(probe, outcome)
                            && let TuiMode::Chat(model) = &mut mode
                        {
                            probe.apply(&mut textarea, model, outcome);
                        }
                        *guard = None;
                    }
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => *guard = None,
                    Err(std::sync::mpsc::TryRecvError::Empty) => {}
                }
            }
        }

        // 3.7：失焦通知排水——回合完成/审批到达时写 OSC 9
        // + BEL + OSC 2 标题（focus-gating 降级为总是写，终端自身决定是否打
        // 扰；见 notify.rs 模块头）。事件驱动：模型置位才写，无周期重绘；
        // headless 测试路径不写、`notifications` display 项可关（默认开）。
        if let TuiMode::Chat(model) = &mut mode {
            let enabled = model.notifications_enabled();
            for event in model.take_pending_notifications() {
                if enabled && !headless {
                    let policy = crate::notify::NotifyPolicy {
                        suppress_turn_completed_alert: model.orca_hooks_active(),
                    };
                    crate::notify::emit(&crate::notify::sequence_with_policy(&event, policy));
                }
            }
        }

        // 4. Render at frame rate (faster while streaming).
        let render_ready = match &mut mode {
            TuiMode::Chat(model) => {
                reading.tick(
                    &mut super::selection::Workspace {
                        root: model,
                        editor: &mut textarea,
                        team: &mut team,
                        shared,
                    },
                    Instant::now(),
                );
                model.expire_toast(Instant::now());
                model.dirty
            }
            TuiMode::Picker(_) => mode_dirty,
        };
        if render_ready || last_frame.elapsed() >= FRAME_INTERVAL {
            match &mut mode {
                TuiMode::Chat(model) => {
                    let fullscreen = model.screen_mode == ScreenMode::Fullscreen;
                    if !headless && fullscreen != focus_reporting {
                        if fullscreen {
                            execute!(terminal.backend_mut(), event::EnableFocusChange)?;
                        } else {
                            execute!(terminal.backend_mut(), event::DisableFocusChange)?;
                        }
                        focus_reporting = fullscreen;
                    }
                    reading.begin(&mut super::selection::Workspace {
                        root: model,
                        editor: &mut textarea,
                        team: &mut team,
                        shared,
                    });
                    if let Some((member, input, input_state)) = team.render_parts() {
                        std::mem::swap(
                            &mut model.fullscreen_alt_active,
                            &mut member.fullscreen_alt_active,
                        );
                        std::mem::swap(
                            &mut model.mouse_capture_active,
                            &mut member.mouse_capture_active,
                        );
                        std::mem::swap(&mut model.whale, &mut member.whale);
                        let result = crate::render::frame::render_frame_reading(
                            &mut terminal,
                            member,
                            input,
                            input_state,
                            headless,
                            Some(&mut reading),
                        );
                        std::mem::swap(&mut model.whale, &mut member.whale);
                        std::mem::swap(
                            &mut model.mouse_capture_active,
                            &mut member.mouse_capture_active,
                        );
                        std::mem::swap(
                            &mut model.fullscreen_alt_active,
                            &mut member.fullscreen_alt_active,
                        );
                        result?;
                    } else {
                        crate::render::frame::render_frame_reading(
                            &mut terminal,
                            model,
                            &mut textarea,
                            &mut textarea_state,
                            headless,
                            Some(&mut reading),
                        )?;
                        let actions = model.user_terminal.pending_drawer_actions(
                            terminal.last_known_area(),
                            model.screen_mode == ScreenMode::Fullscreen,
                        );
                        if !actions.is_empty() {
                            let mut sink = shared.sink.lock().unwrap();
                            for action in actions {
                                sink.push(action);
                            }
                        }
                    }
                    reading.publish(&mut super::selection::Workspace {
                        root: model,
                        editor: &mut textarea,
                        team: &mut team,
                        shared,
                    });
                    model.dirty = false;
                }
                TuiMode::Picker(picker_model) => {
                    render_picker(&mut terminal, picker_model, headless)?;
                    mode_dirty = false;
                }
            }
            last_frame = Instant::now();
        }

        // 5. Input. Headless mode has no tty to read — pace the loop instead.
        // Leave keystrokes in the terminal until the host has either refused
        // the exit or disposed the window. The assessed drafts stay unchanged.
        if headless || quit_wait.is_some() {
            std::thread::sleep(POLL_INTERVAL);
            continue;
        }
        if event::poll(reading.timeout(POLL_INTERVAL))? {
            let input = event::read()?;
            if let TuiMode::Chat(model) = &mut mode
                && reading.event(
                    &mut super::selection::Workspace {
                        root: model,
                        editor: &mut textarea,
                        team: &mut team,
                        shared,
                    },
                    &input,
                )
            {
                continue;
            }
            match input {
                // KKP release 事件（REPORT_EVENT_TYPES 开启后到达）：所有
                // 分支只语义化 Press/Repeat——吞掉 Release 防双触发（grok 在
                // Alacritty ≤0.14 文档里记录的正是这类双击）。
                Event::Key(key) => match &mut mode {
                    TuiMode::Chat(model) => {
                        model.sheet.runtime.last_card_click = None;
                        if let Some(q) = model.questions.last_mut() {
                            q.press = None;
                        }
                        if !team.key(&key, model, shared) {
                            handle_live_key(&key, shared, &mut textarea, model);
                        }
                    }
                    TuiMode::Picker(picker) if key.kind != KeyEventKind::Release => {
                        handle_picker_key(&key, shared, picker);
                        mode_dirty = true;
                    }
                    TuiMode::Picker(_) => {}
                },
                Event::Paste(text) => {
                    if let TuiMode::Chat(model) = &mut mode
                        && !team.paste(&text, model)
                        && !forward_terminal_paste(&text, shared, model)
                        && let Some((surface, text)) = model.sheet.runtime.paste(text)
                    {
                        paste::handle_routed_paste(surface, &text, &mut textarea, model);
                        finish_routed_paste(shared, &textarea, model);
                    }
                }
                Event::FocusLost => {
                    if let TuiMode::Chat(model) = &mut mode {
                        model.sheet.runtime.transition_key = None;
                        model.side_chat.focus_lost();
                        if let Some((member, _, _)) = team.render_parts() {
                            member.sheet.runtime.transition_key = None;
                        }
                    }
                }
                Event::Resize(cols, rows) => {
                    if let TuiMode::Chat(model) = &mut mode {
                        if let Some(q) = model.questions.last_mut() {
                            q.press = None;
                        }
                        if let Some((member, editor, state)) = team.render_parts() {
                            cancel_composer_gesture(member, editor, *state);
                            member.update_terminal_area(Rect::new(0, 0, cols, rows));
                        } else {
                            cancel_composer_gesture(model, &mut textarea, textarea_state);
                            model.update_terminal_area(Rect::new(0, 0, cols, rows));
                        }
                        model.dirty = true;
                    }
                    // The frame loop adopts the size via autoresize(); notify JS.
                    shared
                        .sink
                        .lock()
                        .unwrap()
                        .push(TuiAction::resize(cols as u32, rows as u32));
                    mode_dirty = true;
                }
                Event::Mouse(mouse) => {
                    if let TuiMode::Chat(model) = &mut mode {
                        if model.side_chat.is_open() {
                            if !model
                                .side_chat
                                .mouse(mouse, model.generation.unwrap_or(0), &shared)
                                && model.screen_mode == ScreenMode::Fullscreen
                            {
                                model.handle_fullscreen_mouse(mouse);
                            }
                            model.dirty = true;
                            continue;
                        }
                        if model.user_terminal.is_open() {
                            match model.user_terminal.mouse_event(&mouse) {
                                crate::tui::user_terminal::UserTerminalMouse::Detach(action) => {
                                    shared.sink.lock().unwrap().push(action);
                                    model.dirty = true;
                                }
                                crate::tui::user_terminal::UserTerminalMouse::Handled => {
                                    model.dirty = true;
                                }
                                crate::tui::user_terminal::UserTerminalMouse::Pass => {
                                    if model.screen_mode == ScreenMode::Fullscreen {
                                        model.handle_fullscreen_mouse(mouse);
                                        model.dirty = true;
                                    }
                                }
                            }
                            continue;
                        }
                        if model.resume_wait.active() || team.mouse(&mouse, model, shared) {
                            continue;
                        }
                        dispatch_chat_mouse(model, mouse, &mut textarea, &textarea_state, shared);
                    }
                }
                _ => {}
            }
        }
    }

    // 退出摘要 —— 终端恢复（guard drop）之后打印，
    // 原样可读（Grok 退出摘要形态：会话结束 + 标题 + 回合数 + resume
    // 提示）。headless 驱动不打印（测试输出面保持纯净）。
    let exit_summary = if headless {
        None
    } else {
        match &mode {
            TuiMode::Chat(model) => model.exit_summary_line(),
            TuiMode::Picker(_) => None,
        }
    };
    // Whale graphics are terminal-side state, not buffer state: delete the
    // placement and the 12 stored frames while the terminal layer is still up
    // (TerminalGuard's `cleanup_stdout` also runs on unwind).
    if !headless && let TuiMode::Chat(model) = &mut mode {
        let _ = model.whale.teardown(terminal.backend_mut());
        // The flush below compares the drawn frame with the reset back buffer,
        // so it erases the live region through the normal diff (text writes
        // clear any image markers). It never clears scrollback.
        let _ = terminal.flush();
    }
    drop(_guard);
    if let Some(text) = exit_summary {
        let _ = writeln!(io::stdout(), "{text}");
    }

    Ok(mode)
}

pub(super) fn dispatch_chat_mouse(
    model: &mut TimelineModel,
    mouse: MouseEvent,
    textarea: &mut TextArea,
    textarea_state: &TextAreaState,
    shared: &SharedState,
) {
    use super::{modal_sheet::ModalLayer::Resume, ui_runtime::UiSurface};
    if let UiSurface::Sheet(layer) = model.sheet.runtime.surface {
        if let Some(q) = model.questions.last_mut() {
            q.press = None;
        }
        if let Some(actions) = model.handle_sheet_mouse(&mouse) {
            if layer == Resume {
                emit_resume_actions(actions, model, textarea, shared);
            } else {
                for action in actions {
                    shared.sink.lock().unwrap().push(action);
                }
            }
        }
    } else if let Some(action) = dispatch_workspace_mouse(model, mouse, textarea, textarea_state) {
        shared.sink.lock().unwrap().push(action);
    }
    model.dirty = true;
}

pub fn dispatch_composer_mouse(
    model: &mut TimelineModel,
    mouse: MouseEvent,
    textarea: &mut TextArea,
    textarea_state: &TextAreaState,
) {
    dispatch_workspace_mouse(model, mouse, textarea, textarea_state);
}

fn question_mouse(model: &mut TimelineModel, mouse: MouseEvent) -> Option<TuiAction> {
    use crate::blocks::QuestionTarget::*;
    use MouseEventKind::*;
    let point = (mouse.column, mouse.row);
    let composer = model
        .composer_block_rect()
        .is_some_and(|area| area.contains(point.into()));
    let q = model.questions.last_mut()?;
    let layout = &q.layout;
    let inside = layout.area.contains(point.into());
    let target = if inside {
        layout
            .targets
            .iter()
            .find(|(rect, _)| rect.contains(point.into()))
            .map(|(_, target)| *target)
    } else if composer && !q.parked {
        Some(Park)
    } else {
        None
    };
    let press = q.press.take();
    if layout.item != q.current_index || layout.parked != q.parked {
        return None;
    }
    match mouse.kind {
        ScrollUp | ScrollDown => {
            if inside {
                q.scroll_to_cursor = false;
                q.scroll_offset = if mouse.kind == ScrollUp {
                    q.scroll_offset.saturating_sub(1)
                } else {
                    (q.scroll_offset + 1).min(q.scroll_max)
                };
            } else {
                model.presentation_mut().handle_mouse(mouse);
            }
            return None;
        }
        Moved => {
            if !q.parked
                && let Some(Option(i)) = target
            {
                q.option_cursor = i;
            }
            return None;
        }
        Down(MouseButton::Left) if target.is_some() => {
            q.press = Some((mouse.column, mouse.row, layout.clone()));
            return None;
        }
        Up(MouseButton::Left)
            if press.is_some_and(|(x, y, old)| (x, y) == point && old == *layout) => {}
        _ => return None,
    }
    let target = target?;
    let click = (mouse.column, mouse.row, Instant::now());
    if q.parked {
        match target {
            Option(i) => q.option_cursor = i,
            Custom => q.option_cursor = q.current_item()?.options.len(),
            _ => {}
        }
        model.sheet.runtime.last_card_click = Some(click);
        model.unpark_blocking_card();
        return None;
    }
    let index = q.current_index;
    let item = q.current_item()?;
    let multi = item.multi_select;
    let count = item.options.len();
    let preview = q.preview;
    match target {
        Submit => {
            let action = q.submit_preview()?;
            model.sheet.runtime.last_card_click = Some(click);
            return Some(action);
        }
        Edit => q.edit_preview(),
        Option(i) if q.editing() => {
            q.option_cursor = i;
            if multi {
                q.toggle_cursor();
            } else {
                q.select_option(i);
            }
        }
        Custom if q.editing() => {
            q.option_cursor = count;
            q.reveal_cursor();
        }
        Confirm if q.show_confirm() => q.confirm_selection(),
        Skip => q.skip(),
        Park => {
            model.sheet.runtime.last_card_click = Some(click);
            model.close_or_park_question();
            return None;
        }
        Previous | Next if q.editing() => q.nav_question(target == Next),
        _ => {}
    }
    model.sheet.runtime.last_card_click =
        (q.current_index != index || q.preview != preview).then_some(click);
    None
}

fn dispatch_workspace_mouse(
    model: &mut TimelineModel,
    mouse: MouseEvent,
    textarea: &mut TextArea,
    textarea_state: &TextAreaState,
) -> Option<TuiAction> {
    use super::ui_runtime::UiSurface;
    if model.input_actions_open() && model.sheet.runtime.surface == UiSurface::Workspace {
        return None;
    }
    let question = model.screen_mode == ScreenMode::Fullscreen
        && matches!(
            model.sheet.runtime.surface,
            UiSurface::Card | UiSurface::Workspace
        )
        && !model.modal_overlay_open()
        && !model.card_hidden()
        && model.menu.is_none()
        && model.shell_menu.is_none()
        && !model.file_reference_open()
        && model.question_focused()
        && model
            .questions
            .last()
            .is_some_and(|q| q.review.is_none() && !q.layout.area.is_empty());
    if matches!(
        mouse.kind,
        MouseEventKind::Down(MouseButton::Left) | MouseEventKind::Up(MouseButton::Left)
    ) && model
        .sheet
        .runtime
        .last_card_click
        .is_some_and(|(x, y, time)| {
            (mouse.column, mouse.row) == (x, y) && time.elapsed() < Duration::from_millis(300)
        })
    {
        return None;
    }
    if question
        && (!model.blocking_parked()
            || model.questions.last().is_some_and(|q| {
                q.layout.area.contains((mouse.column, mouse.row).into()) || q.press.is_some()
            })
            || matches!(
                mouse.kind,
                MouseEventKind::ScrollUp | MouseEventKind::ScrollDown
            ))
    {
        return question_mouse(model, mouse);
    }
    let Some(intent) = model.sheet.runtime.mouse(mouse) else {
        model.track_workspace_hover(&mouse);
        return None;
    };
    dispatch_workspace_intent(model, mouse, intent, textarea, textarea_state)
}

pub(super) fn dispatch_workspace_intent(
    model: &mut TimelineModel,
    mouse: MouseEvent,
    intent: super::ui_runtime::UiIntent,
    textarea: &mut TextArea,
    textarea_state: &TextAreaState,
) -> Option<TuiAction> {
    use super::ui_runtime::{PointerTarget, UiIntent};
    model.track_workspace_hover(&mouse);
    let feedback = watch_feedback(model, model.sheet.runtime.surface);
    let action = match intent {
        UiIntent::Queue(target) => model.handle_queue_pointer(mouse.kind, Some(target))?.action,
        UiIntent::OpenPreset => model.open_preset_action(),
        UiIntent::Approval(id, key)
            if model
                .approvals
                .get(model.approval_focus)
                .is_some_and(|card| card.binding.request_id == id) =>
        {
            model.dirty = true;
            model.sheet.runtime.last_card_click = Some((mouse.column, mouse.row, Instant::now()));
            handle_approval_key(&key, model)
        }
        UiIntent::RestoreParkedCard if model.approval_parked && !model.question_focused() => {
            model.sheet.runtime.last_card_click = Some((mouse.column, mouse.row, Instant::now()));
            model.unpark_blocking_card();
            model.dirty = true;
            return None;
        }
        UiIntent::StatusHover(_) => {
            if model.submission_queue.clear_hover() {
                model.dirty = true;
            }
            return None;
        }
        UiIntent::Pointer(target, mouse) => {
            let down = mouse.kind == MouseEventKind::Down(MouseButton::Left);
            if (down || mouse.kind == MouseEventKind::Moved) && model.submission_queue.clear_hover()
            {
                model.dirty = true;
            }
            if down && matches!(target, PointerTarget::Timeline | PointerTarget::Composer) {
                model.queue_blur();
                model.presentation_mut().todo_mut().unfocus();
            }
            let acted = match target {
                PointerTarget::Timeline => {
                    model.handle_fullscreen_mouse(mouse);
                    false
                }
                PointerTarget::Reader if model.reader_hidden_by_card() => return None,
                PointerTarget::Reader => {
                    if down
                        && let Some(whole) =
                            model.presentation().reader_copy_at(mouse.column, mouse.row)
                    {
                        return super::input::viewer_copy_action(model, whole);
                    }
                    model.presentation_mut().handle_reader_mouse(mouse)
                }
                PointerTarget::Transcript => {
                    model.handle_transcript_mouse(&mouse);
                    false
                }
                PointerTarget::Composer => {
                    let rect = model.composer_ta_rect()?;
                    let before = (textarea.cursor(), textarea.selection_range());
                    if down {
                        model.fullscreen_mut().set_focus(FullscreenFocus::Composer);
                        model.sheet.runtime.composer_needs_release = true;
                    } else if mouse.kind == MouseEventKind::Up(MouseButton::Left) {
                        model.sheet.runtime.composer_needs_release = false;
                    }
                    let handled = textarea.handle_mouse(mouse, rect, *textarea_state)
                        != xai_ratatui_textarea::MouseAction::Nothing;
                    if handled {
                        model.update_command_menu_at_cursor(textarea.text(), textarea.cursor());
                    }
                    let changed = before != (textarea.cursor(), textarea.selection_range());
                    if changed {
                        model.caret_revision = model.caret_revision.wrapping_add(1);
                    }
                    changed
                }
            };
            if let Some((shown, changed)) = feedback
                && mouse.kind != MouseEventKind::Moved
                && (acted || changed(model))
            {
                model.dismiss_toast_after(Some(shown));
            }
            return None;
        }
        _ => return None,
    };
    if let Some((shown, changed)) = feedback
        && mouse.kind != MouseEventKind::Moved
        && (action.is_some() || changed(model))
    {
        model.dismiss_toast_after(Some(shown));
    }
    action
}

pub(crate) fn cancel_composer_gesture(
    model: &mut TimelineModel,
    textarea: &mut TextArea,
    state: TextAreaState,
) {
    if std::mem::take(&mut model.sheet.runtime.composer_needs_release) {
        textarea.clear_selection();
        if let Some(rect) = model.composer_ta_rect() {
            textarea.handle_mouse(
                MouseEvent {
                    kind: MouseEventKind::Up(MouseButton::Left),
                    column: rect.x,
                    row: rect.y,
                    modifiers: KeyModifiers::NONE,
                },
                rect,
                state,
            );
        }
        model.sheet.runtime.cancel_pointer();
    }
}

/// Composer mutations must follow the same input-ownership boundary as key
/// dispatch. Blocking surfaces own all text input; in Fullscreen, Timeline and
/// Viewer never mutate or submit the hidden draft. a parked blocking card
/// hands the keyboard to the composer in BOTH screen modes (Esc-park must land
/// somewhere typeable — supersede; Tab returns it
/// to the card).
pub(crate) fn composer_owns_text_input(model: &TimelineModel) -> bool {
    if model.side_chat.is_open()
        || model.user_terminal.is_open()
        || model.presentation().viewer().is_some()
        || model.resume_wait.active()
        || model.keyboard_sheet().is_some()
    {
        return false;
    }
    if model.has_pending_approval() || !model.questions.is_empty() {
        return model.blocking_parked();
    }
    model.screen_mode() != ScreenMode::Fullscreen
        || (model.fullscreen_focus() == FullscreenFocus::Composer
            && model.fullscreen().viewer().is_none())
}

pub(crate) fn composer_error_shortcut_available(
    model: &TimelineModel,
    textarea: &TextArea,
) -> bool {
    composer_owns_text_input(model)
        && model.queue_editing().is_none()
        && (textarea.text().is_empty() || textarea.cursor() == textarea.text().len())
}

/// 焦点行为合同（主 agent 终审）规则①/④：Timeline 焦点
/// 回流窗口。Fullscreen + Timeline 焦点、且没有任何更高环拥有键盘（模态
/// picker/速查、未 park 阻塞卡、transcript、Todo/Tasks 焦点、queue、parked、
/// slash/shell/@ 菜单、Viewer）时，白名单 e/f/y/G 以外的可打印字符与
/// bracketed paste 回流 Composer。`handle_key` 的臂序让更高环先胜，本守卫
/// 供独立入口（handle_paste / Ctrl+V 探针）自证同一边界。
pub(crate) fn timeline_reflow_open(model: &TimelineModel) -> bool {
    !model.side_chat.is_open()
        && !model.user_terminal.is_open()
        && !model.resume_wait.active()
        && model.keyboard_sheet().is_none()
        && model.screen_mode() == ScreenMode::Fullscreen
        && model.fullscreen_focus() == FullscreenFocus::Timeline
        && model.fullscreen().viewer().is_none()
        && !model.shortcuts_open()
        && model.approvals.is_empty()
        && model.questions.is_empty()
        && !model.transcript_open()
        && !model.todo_focused()
        && !model.queue_has_keyboard()
        && !model.blocking_parked()
        && model.menu.is_none()
        && model.shell_menu.is_none()
        && !model.file_reference_open()
}

/// 光标形态策略 —— composer 聚焦 = 竖条（bar），
/// 未聚焦 = 隐藏（本就不设位置，ratatui 默认 hide）；哑终端/无 DECSCUSR
/// 支持面保持终端默认 caret。形态只在变化时写（进程内 LAST 缓存），
/// 无周期重绘；headless 驱动不写。
pub(crate) fn sync_cursor_shape(composer_focused: bool, headless: bool) {
    if headless {
        return;
    }
    let want =
        u8::from(composer_focused && crate::terminal_env::TerminalEnv::current().cursor_shape);
    if crate::terminal::kitty::CURSOR_SHAPE.swap(want, Ordering::SeqCst) == want {
        return;
    }
    let style = if want == 1 {
        cursor::SetCursorStyle::SteadyBar
    } else {
        cursor::SetCursorStyle::DefaultUserShape
    };
    let _ = execute!(io::stdout(), style);
}

/// 色深档位标签（`/doctor` 报告面）。
pub(crate) fn color_level_label() -> String {
    match crate::theme::color_support() {
        crate::theme::ColorSupport::TrueColor => "truecolor (24-bit)".into(),
        crate::theme::ColorSupport::Ansi256 => "256-color".into(),
        crate::theme::ColorSupport::Ansi16 => "16-color".into(),
        crate::theme::ColorSupport::Mono => "no color (NO_COLOR)".into(),
    }
}

/// 剪贴板后端标签（clipboard.rs 的 OS 面）。
pub(crate) fn clipboard_backend_label() -> String {
    if cfg!(target_os = "macos") {
        "osascript (macOS)".into()
    } else if cfg!(windows) {
        "PowerShell paste".into()
    } else {
        "unsupported (use terminal paste)".into()
    }
}

pub(super) fn reconcile_editor(model: &mut TimelineModel, textarea: &mut TextArea) {
    // 会话内切换的草稿换装（session_reset(sessionSwitch)
    // 落地）最先消费 —— 权威覆盖（含清空），先于一切恢复路径。
    model.consume_switch_draft_restore(textarea);
    model.consume_host_restore(textarea);
    // 队列行级编辑回装/消失退出（textarea 只在
    // run loop 可达；apply 落 pending，此处消费）。
    // re-: consume the queue load BEFORE any pending input-
    // ownership replay, so buffered keys from another surface cannot be
    // captured as this edit's pre-edit draft. Once the edit is active,
    // ownership is deferred to the end of the edit.
    model.consume_queue_edit_load(textarea);
    model.consume_queue_edit_exit(textarea);
    // One frame-level reconciliation of the waiting clock, so
    // a card that appears/settles between events can neither freeze
    // late nor keep ticking.
    model.sync_turn_wait_clock();
    // pending-ship 缓冲的到期/解锁归还是
    // 在换装**之后**消费 —— `/new` 窗口期键入的文本要落进切换后新
    // 会话的 composer，不得被换装清场吞掉。
    model.consume_pending_input_ownership(textarea);
}

pub(super) fn flush_control_actions(
    model: &mut TimelineModel,
    textarea: &mut TextArea,
    shared: &SharedState,
) {
    model.consume_switch_draft_restore(textarea);
    model.consume_pending_input_ownership(textarea);
    model.consume_pending_draft_prefill(textarea);
    if let Some(action) = model.take_workspace_action() {
        if action.scope.as_deref() == Some("create") {
            model.capture_session_draft_for_switch(textarea);
        }
        shared.sink.lock().unwrap().push(action);
    }
    for action in model.fullscreen_mut().change_actions.drain(..) {
        shared.sink.lock().unwrap().push(action);
    }
    for action in [
        model.take_copy_request_action(),
        model.take_pending_timeline_action(),
    ]
    .into_iter()
    .flatten()
    {
        shared.sink.lock().unwrap().push(action);
    }
}

pub(super) fn flush_picker_actions(model: &mut TimelineModel, shared: &SharedState) {
    if let Some(action) = model.take_delete_action() {
        shared.sink.lock().unwrap().push(action);
    }
    let replay_search = model
        .take_pending_picker_query()
        .and_then(|_| model.resume_picker().map(ResumePicker::search_request));
    for action in [
        model.pending_model_apply.take(),
        model.take_pending_resume_search(),
        model.take_pending_resume_load_all(),
        replay_search,
    ]
    .into_iter()
    .flatten()
    {
        shared.sink.lock().unwrap().push(action);
    }
}
