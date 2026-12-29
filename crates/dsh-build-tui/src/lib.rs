//! dsh-build-tui — in-process napi binding for the dsh-build TUI.
//!
//! napi module name: `dsh_build_tui` (artifact `dsh_build_tui.*.node`).
//!
//! Exports (napi, camelCased):
//! - `bridgeProtocolVersion(): number`
//! - `startTui(opts: { protocolVersion: number, initialEvents: PresentationEvent[], onAction: (action: TuiAction) => void }): void`
//! - `pushEvents(events: PresentationEvent[], frame: ControlFrame): void`
//! - `dispose(): void`
//!
//! Threading contract (Reference/07 §Node-API): the TUI runs on a dedicated
//! thread; it never touches `napi_env`/`napi_value`. Callbacks into JS go
//! through a napi ThreadsafeFunction (created on the JS thread, aborted on the
//! JS thread). `dispose()` is the disposer that closes the callback source:
//! it aborts the TSFN, requests TUI shutdown and joins the TUI thread (which
//! restores the terminal itself).

pub mod blocks;
pub mod bridge;
pub mod clipboard;
pub mod config_picker;
pub mod diff_picker;
pub mod dto;
pub mod file_reference;
pub mod fullscreen;
pub mod fuzzy;
mod helper_env;
pub mod i18n;
mod instant_save;
pub mod jump_picker;
pub mod list_input;
pub mod login_picker;
pub mod model_picker;
pub mod notify;
pub mod permission_picker;
mod preset_picker;
pub(crate) mod render;
pub mod resume_picker;
pub mod rewind_picker;
pub(crate) mod selection;
pub mod settings_picker;
pub mod shortcuts;
pub mod status;
pub mod status_hover;
pub(crate) mod status_symbols;
pub mod submission_queue;
pub mod terminal;
pub mod terminal_env;
pub mod theme;
pub mod tui;
pub mod usage_view;
pub(crate) mod whale;
pub mod work_surfaces;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use napi::Status;
use napi::bindgen_prelude::*;
use napi::threadsafe_function::{ThreadsafeFunction, ThreadsafeFunctionCallMode};
use napi_derive::napi;

pub use bridge::{
    ActionSink, DisplayWindow, EventClass, HistoryBatchOutcome, Ingress, PushOutcome,
    SealedHistoryBatch,
};
pub use dto::{JsonValue, PickerOptions, PickerSession, PresentationEvent, TuiAction};
pub use tui::{ActionForwarder, CommittedBlock, CommittedKind, SharedState, TimelineModel};

/// Rust TUI 版本徽章数据源（Cargo 包版本，编译期注入）。
/// 品牌屏与 `/resume` picker 头部版本行共用。
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Test seam for the shared status-animation phase. Integration tests render
/// frames on one thread; pinning the phase keeps dot assertions deterministic
/// without exposing the clock or any business state.
#[doc(hidden)]
pub fn set_status_frame_for_tests(frame: usize) {
    status_symbols::set_frame_for_tests(frame);
}

/// The running bridge singleton. The JS entry points (startTui / pushEvents /
/// dispose) run on the JS thread and serialize on this mutex; the TUI thread
/// only touches `shared` (ingress/sink/quit) and the forwarder.
struct Bridge {
    controls: bridge::ControlStream,
    shared: Arc<SharedState>,
    forwarder: Arc<TsfnForwarder>,
    join: Option<std::thread::JoinHandle<()>>,
}

/// Delivers drained actions to JS via a non-blocking TSFN. On `QueueFull` the
/// action is retained (requeued) and retried — explicit Rust → JS backpressure.
/// (napi 3.12: `Function::build_threadsafe_function`; the builder defaults to
/// `CalleeHandled=false`, so `call(value, NonBlocking)` returns `Status`.)
struct TsfnForwarder {
    tsfn: ThreadsafeFunction<TuiAction, (), TuiAction, Status, false, false, 0>,
    active: AtomicBool,
}

#[derive(Debug, PartialEq, Eq)]
enum Handoff {
    Enqueued,
    NotEnqueued,
    Disconnected,
}

fn handoff(status: Status) -> Handoff {
    match status {
        Status::Ok => Handoff::Enqueued,
        Status::QueueFull => Handoff::NotEnqueued,
        _ => Handoff::Disconnected,
    }
}

impl ActionForwarder for TsfnForwarder {
    fn disconnected(&self) -> bool {
        !self.active.load(Ordering::SeqCst)
    }

    fn forward(&self, action: TuiAction) -> bool {
        if self.disconnected() {
            return true;
        }
        match handoff(
            self.tsfn
                .call(action, ThreadsafeFunctionCallMode::NonBlocking),
        ) {
            Handoff::Enqueued => true,
            Handoff::NotEnqueued => false,
            Handoff::Disconnected => {
                self.active.store(false, Ordering::SeqCst);
                true
            }
        }
    }
}

#[napi]
pub fn bridge_protocol_version() -> u32 {
    bridge::PROTOCOL_VERSION
}

static BRIDGE: OnceLock<Mutex<Option<Bridge>>> = OnceLock::new();

fn bridge() -> &'static Mutex<Option<Bridge>> {
    BRIDGE.get_or_init(|| Mutex::new(None))
}

fn lock_bridge() -> napi::Result<std::sync::MutexGuard<'static, Option<Bridge>>> {
    bridge()
        .lock()
        .map_err(|_| Error::from_reason("dsh_build_tui bridge lock poisoned"))
}

/// Options for `startTui`.
#[napi(object)]
pub struct StartTuiOptions {
    pub protocol_version: Option<f64>,
    /// Session events already folded from the session log (see Reference/02 §3:
    /// fold `session.events` first, then subscribe the live firehose). In
    /// picker mode this is empty — the initial events arrive with the
    /// `chat_start` control event after the user picks.
    pub initial_events: Vec<PresentationEvent>,
    /// JS callback invoked (on the JS thread) for every drained `TuiAction`
    /// (`(action: TuiAction) => void` — the napi `Args` generic is the TSFN's
    /// `CallJsBackArgs`, so it must be the single action, not a Vec).
    pub on_action: Function<'static, TuiAction, ()>,
    /// Optional startup picker: when present the TUI renders the
    /// new/resume/select list first and emits `pick` actions; the chat phase
    /// starts on the `chat_start` control event.
    pub picker: Option<PickerOptions>,
}

/// Start the TUI on a dedicated thread. Errors if already started (call
/// `dispose()` first). Synchronous: returns once the thread is spawned.
#[napi]
pub fn start_tui(options: StartTuiOptions) -> Result<()> {
    start_with(options, tui::run_tui)
}

#[cfg(feature = "napi-tests")]
#[napi]
pub fn start_tui_headless(options: StartTuiOptions) -> Result<()> {
    start_with(options, |shared, forwarder, _| {
        tui::run_tui_with_mode(
            shared,
            forwarder,
            tui::TuiMode::Chat(tui::TimelineModel::new()),
        )
        .map(|_| ())
    })
}

fn start_with(
    mut options: StartTuiOptions,
    run: fn(&SharedState, &dyn tui::ActionForwarder, Option<PickerOptions>) -> std::io::Result<()>,
) -> Result<()> {
    if options.protocol_version != Some(f64::from(bridge::PROTOCOL_VERSION)) {
        return Err(Error::from_reason("bridge protocol mismatch"));
    }
    let controls =
        bridge::ControlStream::start(&options.initial_events).map_err(Error::from_reason)?;
    let mut guard = lock_bridge()?;
    if guard.is_some() {
        return Err(Error::from_reason(
            "dsh_build_tui already started; call dispose() before startTui again",
        ));
    }

    // napi 3.12: build a non-blocking TSFN from the callback via the builder.
    // CallJsBackArgs = TuiAction (the single action object the JS callback
    // receives — the Function's Args generic must match exactly).
    let tsfn: ThreadsafeFunction<TuiAction, (), TuiAction, Status, false, false, 0> = options
        .on_action
        .build_threadsafe_function::<TuiAction>()
        .build_callback(|ctx| Ok(ctx.value))?;

    let shared = Arc::new(SharedState::new());
    {
        let mut ingress = shared.ingress.lock().unwrap();
        for ev in options.initial_events {
            ingress.push(ev);
        }
    }

    let forwarder = Arc::new(TsfnForwarder {
        tsfn,
        active: AtomicBool::new(true),
    });
    let shared_clone = shared.clone();
    let forwarder_clone = forwarder.clone();

    let join = std::thread::Builder::new()
        .name("dsh-build-tui".into())
        .spawn(move || {
            let picker = options.picker.take();
            tui::run_tui_worker(&shared_clone, forwarder_clone.as_ref(), || {
                run(&shared_clone, forwarder_clone.as_ref(), picker)
            });
        })
        .map_err(|e| Error::from_reason(format!("failed to spawn TUI thread: {e}")))?;

    *guard = Some(Bridge {
        controls,
        shared,
        forwarder,
        join: Some(join),
    });
    Ok(())
}

fn is_queue_snapshot(events: &[PresentationEvent]) -> bool {
    use dto::kind;

    let [event] = events else { return false };
    if !event.is_control() {
        return false;
    }
    match event.kind.as_str() {
        kind::SUBMISSION_QUEUE => true,
        "side_update" => {
            // A side queue refresh can also update command availability.
            let control =
                |ev: &serde_json::Value, kind: &str| ev["control"] == true && ev["kind"] == kind;
            match event.payload["events"].as_array().map(Vec::as_slice) {
                Some([queue]) => control(queue, kind::SUBMISSION_QUEUE),
                Some([commands, queue]) => {
                    control(commands, kind::COMMANDS) && control(queue, kind::SUBMISSION_QUEUE)
                }
                _ => false,
            }
        }
        _ => false,
    }
}

/// Push a batch of presentation events into the Rust ingress (JS thread).
/// Durables are seq-gap checked, deltas coalesce (latest wins), control
/// messages get priority — see `bridge.rs`. Seq gaps / overflow are logged here
/// and set the resync-requested flag consumed by the TUI.
#[napi]
pub fn push_events(events: Vec<PresentationEvent>, frame: JsonValue) -> Result<()> {
    let frame =
        serde_json::from_value(frame).map_err(|_| Error::from_reason("invalid bridge frame"))?;
    let mut guard = lock_bridge()?;
    let Some(bridge) = guard.as_mut() else {
        return Err(Error::from_reason(
            "dsh_build_tui not started; call startTui first",
        ));
    };
    let stopped = bridge.shared.ui_stopped.load(Ordering::SeqCst)
        || bridge.join.as_ref().is_none_or(|join| join.is_finished());
    // The UI can exit before JS receives the forwarded quit. A standalone
    // queue refresh has no recipient then. Keep all other stopped-UI errors.
    let final_queue =
        bridge.shared.quit_requested.load(Ordering::SeqCst) && is_queue_snapshot(&events);
    if stopped && !final_queue {
        return Err(Error::from_reason(
            "dsh_build_tui UI thread stopped; presentation events are no longer accepted",
        ));
    }
    bridge
        .controls
        .accept(frame, &events)
        .map_err(Error::from_reason)?;
    if final_queue {
        return Ok(());
    }
    let mut ingress = bridge.shared.ingress.lock().unwrap();
    for ev in events {
        // Gap/overflow outcomes are retained in ingress stats and trigger the
        // control-plane resync flag. Never print from the JS thread while the
        // raw TUI owns the terminal streams.
        let _outcome = ingress.push(ev);
    }
    Ok(())
}

/// The window a dedicated history batch addresses: the presentation session
/// address plus its surface generation.
#[napi(object)]
pub struct HistoryBatchWindow {
    pub session_id: String,
    pub generation: i64,
}

/// Open a dedicated `(sessionId, generation)` history batch. Frames pushed
/// with `pushHistoryChunk` bypass the live 4,096 durable ring; the explicit
/// `sealHistoryBatch` is the only call that delivers them to the TUI thread
/// and advances the durable watermark. A `session_reset` or a new begin
/// cancels the open batch.
///
/// `deltaFrom` is the warm-switch-back prefix the host proved (the `appliedSeq`
/// from `historyPrefix`); the TUI restores it and folds only the suffix. A
/// full replay omits it. A delta is only accepted while this process can still
/// prove that exact prefix, so a lost entry is refused here (`stale`) and the
/// host re-sends the full replay — never a suffix folded as a whole log.
#[napi]
pub fn begin_history_batch(
    window: HistoryBatchWindow,
    end_seq: u32,
    delta_from: Option<u32>,
    prefix_digest: Option<String>,
    projection_version: Option<u32>,
    target_digest: Option<String>,
) -> Result<HistoryBatchOutcomeJs> {
    let guard = lock_bridge()?;
    let Some(bridge) = guard.as_ref() else {
        return Err(Error::from_reason(
            "dsh_build_tui not started; call startTui first",
        ));
    };
    let digest = prefix_digest.unwrap_or_default();
    let projection_version = projection_version.unwrap_or(0);
    // The digest stored for the NEW applied watermark covers the whole target
    // prefix (up to `end_seq`); a delta begin verifies against the claimed
    // prefix digest but must store the post-delta digest.
    let stored_digest = target_digest.unwrap_or_else(|| digest.clone());
    // invalid args are refused here WITHOUT touching the cache or an
    // open batch — a malformed window can neither claim a valid prefix nor
    // cancel a live batch.
    if window.session_id.is_empty() || window.generation < 0 {
        return Ok(HistoryBatchOutcomeJs::Cancelled);
    }
    // claim the cached prefix ATOMICALLY here. Once claimed, the TUI
    // thread can no longer evict/invalidate it between begin and seal.
    let reserved = if let Some(applied_seq) = delta_from {
        let mut cache = bridge.shared.history_cache.lock().unwrap();
        match cache.take(&window.session_id, end_seq) {
            Ok(entry) if entry.applied_seq == applied_seq => {
                // the host's digest of the replay prefix must match the
                // one this cache entry was stored with. A rewritten earlier
                // row / payload / projection version is a clean miss.
                if entry.digest != digest || entry.projection_version != projection_version {
                    cache.insert_with_proof(
                        &window.session_id,
                        entry.applied_seq,
                        entry.anchor.clone(),
                        entry.history,
                        entry.digest,
                        entry.projection_version,
                    );
                    return Ok(HistoryBatchOutcomeJs::Stale);
                }
                Some(entry)
            }
            Ok(entry) => {
                cache.insert_with_proof(
                    &window.session_id,
                    entry.applied_seq,
                    entry.anchor.clone(),
                    entry.history,
                    entry.digest,
                    entry.projection_version,
                );
                return Ok(HistoryBatchOutcomeJs::Stale);
            }
            Err(_) => return Ok(HistoryBatchOutcomeJs::Stale),
        }
    } else {
        None
    };
    let mut ingress = bridge.shared.ingress.lock().unwrap();
    let (outcome, returned) = ingress.begin_history_batch_with_proof(
        &window.session_id,
        window.generation,
        end_seq,
        delta_from,
        reserved,
        stored_digest,
        projection_version,
    );
    // a refused begin hands its claimed prefix back BY VALUE — never via
    // the ingress queue (which could hold another open batch's release).
    // Replaced batches release their own reservations into the cancelled
    // queue; drain it back into the cache too.
    let mut released = ingress.drain_cancelled_reserved();
    if outcome != HistoryBatchOutcome::Begun
        && let Some(returned) = returned
    {
        released.push((window.session_id.clone(), returned));
    }
    drop(ingress);
    for (session, entry) in released {
        bridge
            .shared
            .history_cache
            .lock()
            .unwrap()
            .insert_with_proof(
                &session,
                entry.applied_seq,
                entry.anchor.clone(),
                entry.history,
                entry.digest,
                entry.projection_version,
            );
    }
    Ok(outcome.into())
}

/// Append one history chunk for the open `(sessionId, generation)` batch.
/// Frames for any other window are dropped (counted) — a stale generation can
/// never leak into the new projection.
#[napi]
pub fn push_history_chunk(
    window: HistoryBatchWindow,
    events: Vec<PresentationEvent>,
) -> Result<HistoryBatchOutcomeJs> {
    let guard = lock_bridge()?;
    let Some(bridge) = guard.as_ref() else {
        return Err(Error::from_reason(
            "dsh_build_tui not started; call startTui first",
        ));
    };
    let mut ingress = bridge.shared.ingress.lock().unwrap();
    Ok(ingress
        .push_history_chunk(&window.session_id, window.generation, events)
        .into())
}

/// Seal the open history batch: its events are queued for the TUI thread in
/// arrival order and the durable watermark advances to the declared end. The
/// seal, watermark commit and publication happen under ONE ingress lock, so
/// they are enqueued atomically — but the reset that opened the window may
/// already have drained in an earlier round; the TUI binds the batch by its
/// window when it folds.
#[napi]
pub fn seal_history_batch(window: HistoryBatchWindow) -> Result<HistoryBatchOutcomeJs> {
    let guard = lock_bridge()?;
    let Some(bridge) = guard.as_ref() else {
        return Err(Error::from_reason(
            "dsh_build_tui not started; call startTui first",
        ));
    };
    let mut ingress = bridge.shared.ingress.lock().unwrap();
    let (outcome, sealed) = ingress.seal_history_batch(&window.session_id, window.generation);
    if let Some(batch) = sealed {
        ingress.enqueue_sealed(batch);
    }
    Ok(outcome.into())
}

/// Drop the open history batch (cancel path). Idempotent.
#[napi]
pub fn cancel_history_batch() -> Result<bool> {
    let guard = lock_bridge()?;
    let Some(bridge) = guard.as_ref() else {
        return Ok(false);
    };
    let mut ingress = bridge.shared.ingress.lock().unwrap();
    let cancelled = ingress.cancel_history_batch();
    // every released reservation is re-inserted (a queue can hold more
    // than one release); the drain never reaches into an in-flight batch.
    let released = ingress.drain_cancelled_reserved();
    drop(ingress);
    for (session, entry) in released {
        bridge
            .shared
            .history_cache
            .lock()
            .unwrap()
            .insert_with_proof(
                &session,
                entry.applied_seq,
                entry.anchor.clone(),
                entry.history,
                entry.digest,
                entry.projection_version,
            );
    }
    Ok(cancelled)
}

/// The read-only warm switch-back hit for one session window.
#[napi(object)]
pub struct HistoryPrefixHit {
    /// Highest durable seq this process already folded.
    pub applied_seq: u32,
    /// The seq of the boundary event the fold represents (equals
    /// `appliedSeq`; a separate field so the host can name the event).
    pub anchor_seq: u32,
    /// The boundary event's kind.
    pub anchor_kind: String,
    /// The boundary event's envelope time (epoch ms), when present.
    pub anchor_time: Option<f64>,
    /// Digest of the full delivered prefix (`seq <= appliedSeq`) computed by
    /// the host when the prefix was bound.
    pub digest: String,
    /// The host projection version that digest was computed with.
    pub projection_version: u32,
}

/// The warm switch-back checkpoint for one `(sessionId, generation)` window.
///
/// When this process already folded that session's history, the returned
/// `appliedSeq` is the highest durable seq it holds, together with the
/// `(anchorSeq, anchorKind, anchorTime)` of the boundary event. The host MUST
/// check that its replay still contains exactly that event at `anchorSeq`; only
/// then may it send ONLY frames with `seq > appliedSeq` through the
/// history-batch transport. The TUI thread restores the cached prefix and
/// replays just that suffix.
///
/// A truncated log, a generation change that rewrote the prefix, or a missing
/// entry returns `null`, and the host sends the full history exactly as before
/// (`invalidateHistoryPrefix` drops an anchor that no longer matches). This is
/// a READ-ONLY probe: it does not take the entry, so a race can only cause a
/// full replay.
#[napi]
pub fn history_prefix(
    window: HistoryBatchWindow,
    latest_seq: u32,
) -> Result<Option<HistoryPrefixHit>> {
    let guard = lock_bridge()?;
    let Some(bridge) = guard.as_ref() else {
        return Ok(None);
    };
    let cache = bridge.shared.history_cache.lock().unwrap();
    Ok(cache
        .probe(&window.session_id, latest_seq)
        .map(|hit| HistoryPrefixHit {
            applied_seq: hit.applied_seq,
            anchor_seq: hit.anchor.seq,
            anchor_kind: hit.anchor.kind,
            anchor_time: hit.anchor.time,
            digest: hit.digest,
            projection_version: hit.projection_version,
        }))
}

/// Drop one session's warm prefix (the host proved the boundary no longer
/// matches its replay). Idempotent.
#[napi]
pub fn invalidate_history_prefix(window: HistoryBatchWindow) -> Result<bool> {
    let guard = lock_bridge()?;
    let Some(bridge) = guard.as_ref() else {
        return Ok(false);
    };
    Ok(bridge
        .shared
        .history_cache
        .lock()
        .unwrap()
        .remove(&window.session_id))
}

/// The napi-visible half of [`HistoryBatchOutcome`] (napi enums must be plain
/// extern-visible values).
#[napi(string_enum)]
pub enum HistoryBatchOutcomeJs {
    #[napi(value = "begun")]
    Begun,
    #[napi(value = "chunk-accepted")]
    ChunkAccepted,
    #[napi(value = "stale")]
    Stale,
    #[napi(value = "foreign-frame")]
    ForeignFrame,
    #[napi(value = "no-batch")]
    NoBatch,
    #[napi(value = "sealed")]
    Sealed,
    #[napi(value = "superseded")]
    Superseded,
    #[napi(value = "needs-replay")]
    NeedsReplay,
    #[napi(value = "cancelled")]
    Cancelled,
}

impl From<HistoryBatchOutcome> for HistoryBatchOutcomeJs {
    fn from(outcome: HistoryBatchOutcome) -> Self {
        match outcome {
            HistoryBatchOutcome::Begun => Self::Begun,
            HistoryBatchOutcome::ChunkAccepted => Self::ChunkAccepted,
            HistoryBatchOutcome::Stale => Self::Stale,
            HistoryBatchOutcome::ForeignFrame => Self::ForeignFrame,
            HistoryBatchOutcome::NoBatch => Self::NoBatch,
            HistoryBatchOutcome::Sealed => Self::Sealed,
            HistoryBatchOutcome::Superseded => Self::Superseded,
            HistoryBatchOutcome::NeedsReplay => Self::NeedsReplay,
            HistoryBatchOutcome::Cancelled => Self::Cancelled,
        }
    }
}

/// Dispose the bridge: abort the JS callback source (TSFN), request TUI
/// shutdown and join the TUI thread (which restores the terminal). Idempotent.
#[napi]
pub fn dispose() -> Result<()> {
    let mut guard = lock_bridge()?;
    let Some(mut bridge) = guard.take() else {
        return Ok(());
    };
    // Stop the TUI thread first (it restores the terminal), then close the
    // callback source: after the join the forwarder is unreachable from other
    // threads, and dropping the TSFN on the JS thread releases the callback
    // source (napi-rs: dropping all references releases the ThreadsafeFunction).
    bridge.shared.quit_requested.store(true, Ordering::SeqCst);
    bridge.forwarder.active.store(false, Ordering::SeqCst);
    if let Some(join) = bridge.join.take() {
        let _ = join.join();
    }
    Ok(())
}

/// Diagnostic snapshot of the live bridge (diagnostic hook — NOT part of
/// the binding contract; the loader separately checks the protocol version).
/// Returns queue state, seq bookkeeping, drop/gap counters, and whether the
/// TUI thread is still running.
#[napi(object)]
pub struct DebugStats {
    /// Events pushed into the JS→Rust ingress across all tiers.
    pub events_seen: u32,
    pub durable_pending: u32,
    pub delta_pending: bool,
    pub control_pending: u32,
    /// Highest durable seq accepted (None before the first durable event).
    pub last_seq: Option<u32>,
    pub resync_requested: bool,
    pub dropped_durable: u32,
    pub seq_gaps: u32,
    pub sink_pending: u32,
    pub sink_durable_pending: u32,
    pub sink_delta_pending: bool,
    pub sink_coalesced_deltas: u32,
    /// Actual warm switch-back restores (LRU takes) on the TUI thread.
    pub history_hits: u32,
    /// Cached session histories currently resident.
    pub history_entries: u32,
    /// The TUI model's bound session (last applied round).
    pub tui_session_id: Option<String>,
    /// The TUI model's bound surface generation.
    pub tui_generation: Option<u32>,
    /// The TUI model's applied durable watermark.
    pub tui_applied_seq: Option<u32>,
    /// Presentation nodes currently folded into the TUI model.
    pub tui_nodes: u32,
    /// Stable observable content of those nodes (diagnostic comparison).
    pub tui_content: Option<String>,
    /// Microseconds for the last warm switch-back restore + delta fold.
    pub history_restore_us: Option<f64>,
    /// Microseconds for the last full history-batch fold.
    pub history_fold_us: Option<f64>,
    /// True while the TUI thread is running (false after it exited or was joined).
    pub tui_alive: bool,
}

/// Read the bridge diagnostics (diagnostic hook). Returns an empty snapshot
/// when the bridge was never started.
#[napi]
pub fn debug_stats() -> Result<DebugStats> {
    let guard = lock_bridge()?;
    let Some(bridge) = guard.as_ref() else {
        return Ok(DebugStats {
            events_seen: 0,
            durable_pending: 0,
            delta_pending: false,
            control_pending: 0,
            last_seq: None,
            resync_requested: false,
            dropped_durable: 0,
            seq_gaps: 0,
            sink_pending: 0,
            sink_durable_pending: 0,
            sink_delta_pending: false,
            sink_coalesced_deltas: 0,
            history_hits: 0,
            history_entries: 0,
            tui_session_id: None,
            tui_generation: None,
            tui_applied_seq: None,
            tui_nodes: 0,
            tui_content: None,
            history_restore_us: None,
            history_fold_us: None,
            tui_alive: false,
        });
    };
    // an explicit diagnostics read requests full node-text sampling. The
    // next publish round materializes the joined body; later rounds re-materialize
    // only when the model actually changed. The product loop (no diagnostics
    // caller) never pays this cost.
    bridge.shared.content_request.store(true, Ordering::SeqCst);
    let ingress = bridge.shared.ingress.lock().unwrap().stats();
    let sink = bridge.shared.sink.lock().unwrap().stats();
    let cache = bridge.shared.history_cache.lock().unwrap();
    let snapshot = bridge.shared.tui_snapshot.lock().unwrap().clone();
    let tui_alive = bridge
        .join
        .as_ref()
        .map(|j| !j.is_finished())
        .unwrap_or(false);
    Ok(DebugStats {
        events_seen: ingress.events_seen as u32,
        durable_pending: ingress.durable_pending as u32,
        delta_pending: ingress.delta_pending,
        control_pending: ingress.control_pending as u32,
        last_seq: ingress.last_seq,
        resync_requested: ingress.resync_requested,
        dropped_durable: ingress.dropped_durable as u32,
        seq_gaps: ingress.seq_gaps as u32,
        sink_pending: sink.pending as u32,
        sink_durable_pending: sink.durable_pending as u32,
        sink_delta_pending: sink.delta_pending,
        sink_coalesced_deltas: sink.coalesced_deltas as u32,
        history_hits: cache.hits.min(u32::MAX as u64) as u32,
        history_entries: cache.len() as u32,
        tui_session_id: snapshot.session_id,
        tui_generation: snapshot.generation,
        tui_applied_seq: snapshot.applied_seq,
        tui_nodes: snapshot.nodes,
        tui_content: snapshot.content,
        history_restore_us: snapshot.history_restore_us.map(|value| value as f64),
        history_fold_us: snapshot.history_fold_us.map(|value| value as f64),
        tui_alive,
    })
}

/// Exercise the same DTO conversion, turn fold and prefix restore used in the
/// product. This test export reports only classifications and log coordinates.
#[cfg(feature = "napi-tests")]
#[napi]
pub fn test_turn_ends(events: Vec<PresentationEvent>, history: bool) -> Result<JsonValue> {
    use fullscreen::{BranchUnavailable, PresentationModel};
    let mut model = PresentationModel::new();
    if history {
        model.begin_history_fold();
    }
    for event in events {
        let encoded =
            serde_json::to_value(&event).map_err(|_| Error::from_reason("event encode"))?;
        let decoded: PresentationEvent =
            serde_json::from_value(encoded).map_err(|_| Error::from_reason("event decode"))?;
        if event != decoded {
            return Err(Error::from_reason("event round trip"));
        }
        model.apply(&decoded);
    }
    if history {
        model.end_history_fold();
        let prefix = model.take_pure_history();
        model = PresentationModel::new();
        model.restore_pure_history(prefix);
    }
    Ok(JsonValue::Array(
        model
            .nodes()
            .iter()
            .filter_map(|node| {
                let end = model.turn_end(node.id)?;
                let unavailable = match end.timeline_branch() {
                    Ok(_) => None,
                    Err(BranchUnavailable::Interrupted) => Some("interrupted"),
                    Err(BranchUnavailable::NoAssistantText) => Some("no-assistant-text"),
                    Err(BranchUnavailable::IncompleteProjection) => Some("incomplete-projection"),
                };
                Some(serde_json::json!({
                    "turn": end.turn,
                    "boundary": end.boundary,
                    "reason": end.reason,
                    "hasFinalAssistantText": end.has_final_assistant_text,
                    "unavailable": unavailable,
                }))
            })
            .collect(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_proven_non_enqueue_is_retryable() {
        assert_eq!(handoff(Status::Ok), Handoff::Enqueued);
        assert_eq!(handoff(Status::QueueFull), Handoff::NotEnqueued);
        for status in [Status::Closing, Status::GenericFailure, Status::Cancelled] {
            assert_eq!(handoff(status), Handoff::Disconnected);
        }
    }
}
