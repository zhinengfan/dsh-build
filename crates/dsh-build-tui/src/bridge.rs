//! Binding backpressure (AGENTS.md, binding note "explicit backpressure"):
//!
//! - **durable** events must not be lost — verified by per-session `seq` gap
//!   detection; a gap (or durable-queue overflow) sets the `resync-requested`
//!   flag so the host can rebuild from the session snapshot;
//! - **delta** signals may be coalesced — a single latest-wins slot (one pending
//!   delta is enough: the terminal only cares about the newest partial frame);
//! - **control** messages are prioritized ahead of normal traffic and are never
//!   starved by durable/delta volume.
//!
//! session addressing: durable/delta events carry an optional
//! presentation address (`session_id`, same value as the `chat_start` /
//! `session_reset` payload `sessionId`). The ingress sorts by address BEFORE
//! any tier mutation — a foreign session's durable/delta event never enters
//! the current projection (no queue push, no delta-slot eviction): it is
//! dropped and counted (`dropped_foreign_session`), never cached (a second
//! projection would violate the Session Log single-source-of-truth red line).
//! Watermarks are booked PER SESSION (`last_seq` map); the delivery watermark
//! of session A can never suppress session B's events as duplicates.
//! Unaddressed events (legacy/degraded emission surfaces) book under the
//! CURRENT session's account — or the bootstrap account before any address is
//! known — so the compat window behaves exactly like the pre-addressing
//! single-chain semantics.
//!
//! Both directions use the same discipline:
//! - [`Ingress`] — JS → Rust (`pushEvents` into the TUI thread);
//! - [`ActionSink`] — Rust → JS (`onAction`), where `submit`/`cancel`/`quit` are
//!   durable (never dropped), `resize` is a coalescible delta, and a TSFN
//!   `QueueFull` retains the action in the `pending` tier for retry (never lost,
//!   ordering preserved).

use std::collections::{HashMap, VecDeque};

use crate::dto::{PresentationEvent, TuiAction, kind};
use crate::tui::history_cache::CachedHistory;

/// The payload key carrying the session presentation address on
/// `session_reset` / `chat_start` (and on addressed events' envelope field).
const SESSION_ADDRESS_KEY: &str = "sessionId";

/// Extract the session presentation address from a control payload
/// (`{ "sessionId": string, ... }`); absent/empty/malformed → None (the
/// barrier then keeps the previously known address — an absent address must
/// not blind the sorter).
fn session_address_of(payload: &crate::dto::JsonValue) -> Option<String> {
    payload
        .get(SESSION_ADDRESS_KEY)
        .and_then(|value| value.as_str())
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DisplayWindow {
    pub session_id: String,
    pub generation: i64,
}

pub(crate) const PROTOCOL_VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
pub(crate) struct BoundWindow {
    #[serde(flatten)]
    pub window: DisplayWindow,
    pub instance: String,
}

impl BoundWindow {
    pub(crate) fn from_payload(value: &crate::dto::JsonValue) -> Option<Self> {
        let window = DisplayWindow::from_payload(value)?;
        let instance = value.get("instance")?.as_str()?.to_owned();
        (!instance.is_empty() && window.generation <= 9_007_199_254_740_991)
            .then_some(Self { window, instance })
    }
}

/// One header per push. Dedicated history chunks still use DisplayWindow.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ControlFrame {
    protocol_version: u32,
    frame_no: u32,
    target: BoundWindow,
}

#[derive(Default)]
pub(crate) struct ControlStream {
    frame_no: u32,
    target: Option<BoundWindow>,
}

impl ControlStream {
    pub fn start(events: &[PresentationEvent]) -> Result<Self, &'static str> {
        Ok(Self {
            frame_no: 0,
            target: Self::validate(None, events)?,
        })
    }

    pub fn accept(
        &mut self,
        frame: ControlFrame,
        events: &[PresentationEvent],
    ) -> Result<(), &'static str> {
        if frame.protocol_version != PROTOCOL_VERSION {
            return Err("bridge protocol mismatch");
        }
        if self.frame_no.checked_add(1) != Some(frame.frame_no) {
            return Err("bridge frame out of order");
        }
        let target = Self::validate(self.target.as_ref(), events)?;
        if target.as_ref() != Some(&frame.target) {
            return Err("bridge target mismatch");
        }
        self.frame_no = frame.frame_no;
        self.target = target;
        Ok(())
    }

    fn validate(
        current: Option<&BoundWindow>,
        events: &[PresentationEvent],
    ) -> Result<Option<BoundWindow>, &'static str> {
        let mut target = current.cloned();
        for (index, ev) in events.iter().enumerate() {
            if matches!(ev.kind.as_str(), kind::CHAT_START | kind::SESSION_RESET) {
                let next = BoundWindow::from_payload(&ev.payload).ok_or("bridge target missing")?;
                if !ev.is_control() || ev.session_id.as_ref() != Some(&next.window.session_id) {
                    return Err("bridge bind mismatch");
                }
                // A replay retry can repeat the very same reset. A new target
                // must lead the batch and advance the display generation.
                if target.as_ref() != Some(&next)
                    && (index != 0
                        || target
                            .as_ref()
                            .is_some_and(|old| next.window.generation <= old.window.generation))
                {
                    return Err("bridge stale bind");
                }
                target = Some(next);
                continue;
            }
            let bound = target.as_ref().ok_or("bridge target missing")?;
            if ev.kind == kind::RESYNC {
                if !ev.is_control()
                    || BoundWindow::from_payload(&ev.payload).as_ref() != Some(bound)
                    || ev.session_id.as_ref() != Some(&bound.window.session_id)
                {
                    return Err("bridge resync target mismatch");
                }
            } else if matches!(
                ev.kind.as_str(),
                kind::SESSION_PREVIEW | kind::SESSION_PREVIEW_CLEAR
            ) {
                let preview =
                    DisplayWindow::from_payload(&ev.payload).ok_or("bridge preview missing")?;
                if !ev.is_control()
                    || ev.session_id.as_ref() != Some(&preview.session_id)
                    // An accepted reset already replaced this exact preview.
                    // A later replay failure may still roll it back.
                    || (preview.generation <= bound.window.generation
                        && !(ev.kind == kind::SESSION_PREVIEW_CLEAR && preview == bound.window))
                {
                    return Err("bridge preview mismatch");
                }
            } else if ev
                .session_id
                .as_ref()
                .is_some_and(|id| id != &bound.window.session_id)
            {
                return Err("bridge event target mismatch");
            }
        }
        Ok(target)
    }
}

impl DisplayWindow {
    pub(crate) fn from_payload(payload: &crate::dto::JsonValue) -> Option<Self> {
        Some(Self {
            session_id: session_address_of(payload)?,
            generation: payload
                .get("generation")?
                .as_i64()
                .filter(|generation| *generation >= 0)?,
        })
    }
}

/// One dedicated history batch in flight: an explicit begin + chunked
/// `(sessionId, generation)` frames that BYPASS the live 4096 durable ring.
///
/// The live ring is a bounded between-drains buffer for a running session; a
/// replay of an 8k/16k-event log is not live traffic and must not overflow it
/// (overflow requests a resync, which re-replays the whole log a second time).
/// The batch therefore owns its own ordered buffer, is cancelled by a
/// `session_reset` or a generation change, and seals with an explicit
/// complete call that only then advances `last_seq` and unlocks input.
#[derive(Debug, Default)]
struct HistoryBatch {
    session_id: String,
    generation: i64,
    /// Every event of the batch in arrival order. History is already
    /// seq-ordered by the host fold, and the batch never carries live deltas.
    events: VecDeque<PresentationEvent>,
    /// The durable seq at which the host declared the batch complete.
    end_seq: u32,
    /// `Some(applied_seq)` when the host proved a warm prefix and sends ONLY
    /// `seq > applied_seq`. The TUI restores that prefix instead of folding
    /// the batch as a full log; a miss must never fold a suffix as history.
    delta_from: Option<u32>,
    /// The cached prefix CLAIMED atomically by `begin` for a delta batch. Once
    /// claimed it cannot be evicted or invalidated before the seal, so the
    /// delta base can no longer disappear between begin and seal.
    reserved: Option<CachedHistory>,
    /// Digest of the full target prefix (`seq <= end_seq`) computed by the
    /// host, and the host projection version it was computed with.
    digest: String,
    projection_version: u32,
    /// Total frames received (diagnostics; proves chunk delivery).
    frames: u64,
    /// Foreign-session frames rejected from this batch (diagnostics).
    foreign_frames: u64,
    /// ordinary live frames (non-control, non-transient) that arrived
    /// for this window while the batch was OPEN. They are buffered here so
    /// they can never slip ahead of the unsealed batch, and never die with
    /// it: `seal` deduplicates them against the batch's ACTUAL covered seqs
    /// and enqueues the rest strictly AFTER the sealed history batch, and
    /// `cancel` returns every buffered frame to the normal live path.
    pending_live: VecDeque<PresentationEvent>,
}

/// Outcome of one history-batch call, so the caller can log exactly what
/// happened (never silent).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryBatchOutcome {
    /// A begin was accepted: a new batch opened for `(sessionId, generation)`.
    Begun,
    /// A chunk was appended to the open batch of the same window.
    ChunkAccepted,
    /// The chunk belongs to a superseded/cancelled batch and was dropped.
    Stale,
    /// A chunk carried a frame addressed to another session and was rejected.
    ForeignFrame,
    /// A chunk arrived with no open batch (a late frame after cancel).
    NoBatch,
    /// The seal completed the open batch; its events are now queued for the
    /// TUI thread and `last_seq` advanced to the declared end.
    Sealed,
    /// A begin/seal named a window that no longer owns the surface. The newer
    /// window's open batch is left untouched (a stale sender can never cancel
    /// a newer batch).
    Superseded,
    /// A delta batch was accepted but its claimed prefix is no longer
    /// restorable. Nothing was delivered; the host must replay the full log.
    NeedsReplay,
    /// A begin/seal named a window that did not match the announced address.
    Cancelled,
}

/// Deliver one sealed history batch to the TUI thread. The explicit begin
/// (`session_reset`/`chat_start` control) has already been pushed through the
/// normal control tier by the host; this moves the batch's durable events into
/// the same ingress queue WITHOUT the ring capacity check, ordered with the
/// controls that preceded it under the SAME lock.
#[derive(Debug)]
pub struct SealedHistoryBatch {
    pub session_id: String,
    pub generation: i64,
    pub end_seq: u32,
    /// `Some(applied_seq)` for a warm switch-back delta batch; `None` for a
    /// full replay.
    pub delta_from: Option<u32>,
    /// The prefix claimed at begin for a delta batch, delivered WITH the batch
    /// so the TUI never re-reads shared cache state.
    pub reserved: Option<CachedHistory>,
    /// Digest of the full target prefix and the host projection version.
    pub digest: String,
    pub projection_version: u32,
    pub events: Vec<PresentationEvent>,
}

/// Queue class of an incoming presentation event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventClass {
    /// Seq-bearing session facts — bounded, gap-checked, never silently dropped.
    Durable,
    /// High-frequency partial frames — latest wins.
    Delta,
    /// Approval decisions / cancel / user interrupt — priority, never starved.
    Control,
}

/// Classify a presentation event into its backpressure tier.
pub fn classify_event(event: &PresentationEvent) -> EventClass {
    if event.is_control() {
        return EventClass::Control;
    }
    match event.kind.as_str() {
        kind::ASSISTANT_CHUNK => EventClass::Delta,
        _ => EventClass::Durable,
    }
}

/// Outcome of a single `Ingress::push`, so the caller can log exactly what
/// happened (evidence discipline: no silent drops).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushOutcome {
    /// Queued normally.
    Accepted,
    /// Queued on the control (priority) tier.
    Control,
    /// Queued on the delta (latest-wins) tier, replacing a pending delta.
    CoalescedDelta,
    /// An event at or below the established seq watermark was already
    /// represented by the snapshot/replay boundary and is suppressed.
    DuplicateSuppressed { seq: u32 },
    /// Delta seq discontinuity detected: `expected` was not received. The
    /// latest delta is still queued, but the host must rebuild from the
    /// session snapshot because coalescing cannot recover the missing frame.
    DeltaSeqGap { expected: u32, received: u32 },
    /// Seq discontinuity detected (durable): `expected` was not received.
    /// Event still queued; resync-requested flag is set.
    SeqGap { expected: u32, received: u32 },
    /// the event carried a session address that is not the current
    /// surface session — dropped BEFORE any tier mutation (durable queue,
    /// delta slot, watermark accounts all untouched); counted in
    /// `dropped_foreign_session`. Never a resync condition: the foreign
    /// chain's continuity is not this projection's business.
    ForeignSessionDropped,
    /// an ordinary live frame for the window of an OPEN history batch
    /// was buffered on the batch (pending-live queue). It is delivered by
    /// the seal (after the batch, deduplicated against actual coverage) or
    /// returned to the normal path by a cancel — never lost, never early.
    BufferedForBatch { seq: u32 },
    /// Durable queue at capacity: event dropped, resync-requested flag is set.
    OverflowDropped { seq: u32 },
}

impl PushOutcome {
    pub fn is_resync(&self) -> bool {
        matches!(
            self,
            PushOutcome::SeqGap { .. }
                | PushOutcome::DeltaSeqGap { .. }
                | PushOutcome::OverflowDropped { .. }
        )
    }
}

/// JS → Rust ingress queue with explicit backpressure tiers.
///
/// Thread-safety: owned by the caller (`Mutex<Ingress>` in `SharedState`); the
/// napi `pushEvents` (JS thread) pushes, the TUI thread drains.
#[derive(Debug)]
pub struct Ingress {
    durable: VecDeque<PresentationEvent>,
    delta: Option<PresentationEvent>,
    control: VecDeque<PresentationEvent>,
    /// per-session delivery watermarks, keyed by the watermark ACCOUNT of
    /// the ingested event (see [`Ingress::account_of`]); the bootstrap key
    /// `None` covers unaddressed traffic before any session address is known.
    /// Replaces the previous single `Option<u32>`.
    last_seq: HashMap<Option<String>, u32>,
    /// the session the surface currently shows, learned from the
    /// `session_reset` / `chat_start` payload `sessionId`. `None` = no
    /// address announced yet (direct boot / legacy host): addressed events
    /// then pass through fail-open (compat window), unaddressed events book
    /// under the bootstrap account.
    current_session: Option<String>,
    current_generation: Option<i64>,
    resync_requested: bool,
    /// Earliest missing sequence that must be replayed.
    resync_from: Option<u32>,
    /// Highest missing sequence observed while the current resync request was
    /// pending. A snapshot must reach this frontier before it can release the
    /// TUI barrier.
    resync_through: Option<u32>,
    durable_capacity: usize,
    /// Total durable events dropped on overflow (diagnostics).
    dropped_durable: u64,
    /// total durable/delta events dropped for carrying a foreign session
    /// address (diagnostics; no silent drops — evidence discipline).
    dropped_foreign_session: u64,
    /// Total seq gaps detected (diagnostics).
    seq_gaps: u64,
    /// Total events pushed across ALL tiers (diagnostics; the burst/streaming
    /// evidence counter — proves every pushEvents call entered the ingress).
    events_seen: u64,
    /// The dedicated history batch in flight, if any. Owns its own ordered
    /// buffer so a long replay never overflows the live durable ring.
    history: Option<HistoryBatch>,
    /// Sealed history batches awaiting the TUI thread. Kept INSIDE the ingress
    /// mutex so a reset control and its following seal are always taken in one
    /// indivisible drain: the TUI can no longer take a batch without
    /// the reset that opened its window.
    sealed: VecDeque<SealedHistoryBatch>,
    /// Claimed prefixes released by a cancel/refusal, awaiting re-insertion
    /// by the napi caller. Never delivered. A queue keeps cancelled
    /// reservations separate from in-flight ones and never overwrites an
    /// untaken release.
    cancelled_reserved: VecDeque<(String, CachedHistory)>,
    /// Total history-batch frames accepted (diagnostics).
    history_frames: u64,
    /// History batches sealed and delivered to the TUI thread (diagnostics).
    history_batches: u64,
    /// Chunks dropped because their window was cancelled/superseded.
    history_stale_frames: u64,
}

impl Ingress {
    /// Default durable capacity. Deltas/control are independent tiers, so this
    /// bounds only durable session facts between drain cycles.
    pub const DEFAULT_DURABLE_CAPACITY: usize = 4096;

    pub fn new() -> Self {
        Self::with_durable_capacity(Self::DEFAULT_DURABLE_CAPACITY)
    }

    pub fn with_durable_capacity(capacity: usize) -> Self {
        Self {
            durable: VecDeque::with_capacity(capacity),
            delta: None,
            control: VecDeque::new(),
            last_seq: HashMap::new(),
            current_session: None,
            current_generation: None,
            resync_requested: false,
            resync_from: None,
            resync_through: None,
            durable_capacity: capacity,
            dropped_durable: 0,
            dropped_foreign_session: 0,
            seq_gaps: 0,
            events_seen: 0,
            history: None,
            sealed: VecDeque::new(),
            cancelled_reserved: VecDeque::new(),
            history_frames: 0,
            history_batches: 0,
            history_stale_frames: 0,
        }
    }

    /// the watermark ACCOUNT an incoming durable/delta event books
    /// against. Addressed events book under their own address (the foreign
    /// case is rejected before this lookup); unaddressed events book under
    /// the CURRENT session's account — both address spellings then share one
    /// seq chain, exactly the pre-addressing semantics — or under the
    /// bootstrap `None` key before any address is known.
    fn account_of(&self, event: &PresentationEvent) -> Option<String> {
        match (event.session_id.as_ref(), self.current_session.as_ref()) {
            (Some(addr), _) => Some(addr.clone()),
            (None, Some(current)) => Some(current.clone()),
            (None, None) => None,
        }
    }

    /// Push one event into its backpressure tier. Returns the exact outcome
    /// (never silent).
    pub fn push(&mut self, event: PresentationEvent) -> PushOutcome {
        self.events_seen += 1;
        match classify_event(&event) {
            EventClass::Control => {
                // A session reset is also a transport-generation barrier. It
                // is pushed before the new session's replay prefix in the SAME
                // pushEvents batch. Rebase the ingress watermark immediately
                // (at enqueue time), otherwise the following child events
                // start again at seq 0 and are incorrectly suppressed as
                // duplicates of the old session. Pending old-session durable
                // and delta projections cannot cross this barrier; queued
                // controls remain ordered before the reset and are then
                // cleared from the model by reset_session_projection().
                //
                // the rebase is per-session now. The payload `sessionId`
                // (same value as the event envelope address) announces the
                // incoming session; the barrier clears THAT session's account
                // (plus the bootstrap account, so unaddressed child prefixes
                // start clean too). Foreign accounts are inert — their events
                // are dropped at the door while foreign — and are cleared by
                // their own re-entry barrier. An absent payload address keeps
                // the previously known session and clears the bootstrap
                // account (previous single-account behavior).
                if event.kind == kind::SESSION_RESET {
                    let incoming = session_address_of(&event.payload);
                    if let Some(addr) = incoming.clone() {
                        self.current_session = Some(addr);
                    }
                    self.current_generation =
                        event.payload.get("generation").and_then(|v| v.as_i64());
                    self.last_seq.remove(&self.current_session);
                    self.last_seq.remove(&None);
                    self.durable.clear();
                    self.delta = None;
                    self.resync_requested = false;
                    self.resync_from = None;
                    self.resync_through = None;
                    // A reset is a transport-generation barrier: the history
                    // batch opened for the previous window can never deliver.
                    self.cancel_history_batch();
                }
                // `chat_start` confirms the announced session (the
                // direct-start path has no session_reset — this is its only
                // address signal). No barrier semantics: accounts untouched.
                // a generation change on the SAME address cancels any
                // open batch for the superseded window.
                if event.kind == kind::CHAT_START {
                    let announced = session_address_of(&event.payload);
                    let announced_generation =
                        event.payload.get("generation").and_then(|v| v.as_i64());
                    if let Some(batch) = self.history.as_ref()
                        && (announced
                            .as_ref()
                            .is_some_and(|addr| addr != &batch.session_id)
                            || announced_generation
                                .is_some_and(|generation| generation != batch.generation))
                    {
                        self.cancel_history_batch();
                    }
                    if let Some(addr) = announced {
                        if self.current_session.as_ref() != Some(&addr) {
                            self.current_generation = None;
                        }
                        self.current_session = Some(addr);
                    }
                    if let Some(generation) = announced_generation {
                        self.current_generation = Some(generation);
                    }
                }
                // Control events are low-volume but semantically distinct:
                // approval/question requests and resync snapshots cannot be
                // superseded by an arbitrary newer control. Keep this tier
                // lossless; priority is provided by draining it first.
                self.control.push_back(event);
                PushOutcome::Control
            }
            EventClass::Delta => {
                // address sorting BEFORE any tier mutation — a foreign
                // delta (including transient stream frames, the highest-rate
                // cross-talk vector) must not evict the current session's
                // delta slot.
                if let Some(addr) = event.session_id.as_ref() {
                    if self
                        .current_session
                        .as_ref()
                        .is_some_and(|current| current != addr)
                    {
                        self.dropped_foreign_session += 1;
                        return PushOutcome::ForeignSessionDropped;
                    }
                }
                let seq = event.seq;
                // DSH 0.1.5: the live assistant projection is a process-local
                // bus frame, not a session-log event. A transient delta carries
                // only a render-ordering hint, so it never advances the durable
                // watermark and can never create a durable gap — the chain is
                // owned exclusively by real log events (including the durable
                // `assistant/attempt` fold, which is NOT transient).
                if event.is_transient() {
                    self.delta = Some(event);
                    return PushOutcome::CoalescedDelta;
                }
                // a durable chunk for the OPEN batch's window is buffered
                // on the batch, never coalesced into the live delta slot ahead
                // of the unsealed history. The seal deduplicates it against the
                // batch's actual coverage; a cancel returns it to this path.
                if let Some(batch) = self.history.as_mut()
                    && event
                        .session_id
                        .as_ref()
                        .is_none_or(|addr| *addr == batch.session_id)
                {
                    batch.pending_live.push_back(event);
                    return PushOutcome::BufferedForBatch { seq };
                }
                let account = self.account_of(&event);
                let last = self.last_seq.get(&account).copied();
                if last.is_some_and(|last| seq <= last) {
                    return PushOutcome::DuplicateSuppressed { seq };
                }
                // Durable chunk deltas (the 0.1.5 `assistant/attempt` fold, and
                // any replayed log) share the SAME contiguous seq chain as other
                // durable events (DSH seq = log length over ALL event types). Coalesce
                // for display (latest wins) but still advance the chain —
                // otherwise the durable event after a chunk run (e.g.
                // `assistant_message`) would be misread as a durable gap and
                // trigger a false resync. A forward discontinuity is still a
                // resync condition: the latest-wins slot cannot reconstruct a
                // missing session-log event.
                let gap = last.and_then(|last| {
                    last.checked_add(1)
                        .filter(|expected| seq > *expected)
                        .map(|expected| (expected, seq))
                });
                if gap.is_some() {
                    self.seq_gaps += 1;
                    if let Some((expected, received)) = gap {
                        self.request_resync_range(Some(expected), received.checked_sub(1));
                    }
                }
                self.delta = Some(event);
                if last.is_none_or(|last| seq > last) {
                    self.last_seq.insert(account, seq);
                }
                match gap {
                    Some((expected, received)) => PushOutcome::DeltaSeqGap { expected, received },
                    None => PushOutcome::CoalescedDelta,
                }
            }
            EventClass::Durable => {
                // address sorting — same gate as the delta tier.
                if let Some(addr) = event.session_id.as_ref() {
                    if self
                        .current_session
                        .as_ref()
                        .is_some_and(|current| current != addr)
                    {
                        self.dropped_foreign_session += 1;
                        return PushOutcome::ForeignSessionDropped;
                    }
                }
                let seq = event.seq;
                // live frames pushed through `pushEvents` while a
                // history batch is open are NEVER swallowed into the batch,
                // never suppressed by its DECLARED end, and never lost when
                // the batch is cancelled. They are buffered on the open
                // batch: `seal` deduplicates them against the seqs the batch
                // ACTUALLY covers and enqueues the rest strictly AFTER the
                // sealed history batch; `cancel` returns every buffered frame
                // to the normal live path with its original chain semantics.
                if let Some(batch) = self.history.as_mut()
                    && event
                        .session_id
                        .as_ref()
                        .is_none_or(|addr| *addr == batch.session_id)
                {
                    batch.pending_live.push_back(event);
                    return PushOutcome::BufferedForBatch { seq };
                }
                let account = self.account_of(&event);
                let last = self.last_seq.get(&account).copied();
                if last.is_some_and(|last| seq <= last) {
                    return PushOutcome::DuplicateSuppressed { seq };
                }
                let gap = last.and_then(|last| {
                    last.checked_add(1)
                        .filter(|expected| seq != *expected)
                        .map(|expected| (expected, seq))
                });
                if gap.is_some() {
                    self.seq_gaps += 1;
                    if let Some((expected, received)) = gap {
                        self.request_resync_range(Some(expected), received.checked_sub(1));
                    }
                }
                if self.durable.len() >= self.durable_capacity {
                    // Capacity bound reached: dropping would corrupt the seq
                    // chain silently, so this is a *gap* equivalent — flag resync.
                    self.dropped_durable += 1;
                    let expected = last.and_then(|last| last.checked_add(1)).or(Some(seq));
                    self.request_resync_range(expected, Some(seq));
                    return PushOutcome::OverflowDropped { seq };
                }
                self.durable.push_back(event);
                let advanced = last.map_or(seq, |last| last.max(seq));
                self.last_seq.insert(account, advanced);
                match gap {
                    Some((expected, received)) => PushOutcome::SeqGap { expected, received },
                    None => PushOutcome::Accepted,
                }
            }
        }
    }

    /// Open a dedicated history batch for one `(sessionId, generation)`
    /// window. Any batch still open for another window is replaced (its frames
    /// are dropped, never delivered); the live ring is untouched.
    ///
    /// the active address is derived ONLY from accepted window
    /// transitions (`session_reset` / `chat_start`). A begin cannot overwrite
    /// an already-announced window: if it names a different one, it is refused
    /// (`Superseded`) and the open batch is left untouched.
    ///
    /// @param reserved - the cached prefix claimed atomically by the caller for
    ///   a delta batch (`delta_from.is_some()`); delivered with the seal.
    /// @param digest - the host's digest of the full target prefix.
    #[allow(clippy::too_many_arguments)]
    pub fn begin_history_batch(
        &mut self,
        session_id: &str,
        generation: i64,
        end_seq: u32,
        delta_from: Option<u32>,
    ) -> HistoryBatchOutcome {
        let (outcome, _) = self.begin_history_batch_with_proof(
            session_id,
            generation,
            end_seq,
            delta_from,
            None,
            String::new(),
            0,
        );
        outcome
    }

    /// Full entry point with the claimed prefix and host prefix proof.
    ///
    /// a refused begin (`Cancelled`/`Superseded`) hands the claimed
    /// prefix straight back as the second element — the caller re-inserts it
    /// into the cache BY VALUE. Nothing is routed through the ingress queue
    /// here, so a refusal can never grab another open batch's reservation.
    #[allow(clippy::too_many_arguments)]
    pub fn begin_history_batch_with_proof(
        &mut self,
        session_id: &str,
        generation: i64,
        end_seq: u32,
        delta_from: Option<u32>,
        reserved: Option<CachedHistory>,
        digest: String,
        projection_version: u32,
    ) -> (HistoryBatchOutcome, Option<CachedHistory>) {
        if session_id.is_empty() || generation < 0 {
            self.cancel_history_batch();
            return (HistoryBatchOutcome::Cancelled, reserved);
        }
        if let Some(current) = self.current_session.as_ref()
            && current != session_id
        {
            return (HistoryBatchOutcome::Superseded, reserved);
        }
        if let Some(current) = self.current_generation
            && current != generation
        {
            return (HistoryBatchOutcome::Superseded, reserved);
        }
        // Only a delta batch may carry a reservation; a full replay must not
        // hold or leak one.
        let reserved = if delta_from.is_some() { reserved } else { None };
        // a replaced batch is CANCELLED, not silently dropped — its
        // claimed reservation is released for re-insertion and its buffered
        // live frames return to the normal path (zero loss).
        if let Some(replaced) = self.history.take() {
            self.history_stale_frames += 1;
            if let Some(reserved) = replaced.reserved {
                self.cancelled_reserved
                    .push_back((replaced.session_id, reserved));
            }
            self.release_pending_live(replaced.pending_live);
        }
        self.history = Some(HistoryBatch {
            session_id: session_id.to_string(),
            generation,
            events: VecDeque::new(),
            end_seq,
            delta_from,
            reserved,
            digest,
            projection_version,
            frames: 0,
            foreign_frames: 0,
            pending_live: VecDeque::new(),
        });
        // Bootstrap adoption only: an announced window stays authoritative.
        if self.current_session.is_none() {
            self.current_session = Some(session_id.to_string());
        }
        if self.current_generation.is_none() {
            self.current_generation = Some(generation);
        }
        (HistoryBatchOutcome::Begun, None)
    }

    /// Append one history chunk. Frames for a different `(sessionId,
    /// generation)` than the open batch are stale AFTER a reset or a
    /// generation bump and are dropped (counted, never delivered).
    ///
    /// EVERY frame is validated against the open window. A frame
    /// carrying another session address rejects the whole chunk atomically so
    /// a foreign projection can never be folded into the target window.
    pub fn push_history_chunk(
        &mut self,
        session_id: &str,
        generation: i64,
        events: Vec<PresentationEvent>,
    ) -> HistoryBatchOutcome {
        let Some(batch) = self.history.as_mut() else {
            self.history_stale_frames += 1;
            return HistoryBatchOutcome::NoBatch;
        };
        if batch.session_id != session_id || batch.generation != generation {
            self.history_stale_frames += 1;
            return HistoryBatchOutcome::Stale;
        }
        if events.iter().any(|event| {
            (event.is_control() && event.kind != kind::USER_MESSAGE_UPDATE)
                || matches!(
                    event.kind.as_str(),
                    kind::SESSION_RESET
                        | kind::CHAT_START
                        | kind::SESSION_PREVIEW
                        | kind::SESSION_PREVIEW_CLEAR
                        | kind::RESYNC
                )
                || event
                    .session_id
                    .as_ref()
                    .is_some_and(|addr| addr != session_id)
        }) {
            batch.foreign_frames += 1;
            self.history_stale_frames += 1;
            return HistoryBatchOutcome::ForeignFrame;
        }
        batch.frames += events.len() as u64;
        self.history_frames += events.len() as u64;
        batch.events.extend(events);
        HistoryBatchOutcome::ChunkAccepted
    }

    /// Seal the open history batch. Returns the sealed batch; the caller MUST
    /// queue it with [`Self::enqueue_sealed`] while still holding the same
    /// ingress lock so the watermark commit and the delivery publication are
    /// atomic.
    ///
    /// Invariants kept here:
    /// * a seal for a different window is `Superseded` and leaves the newer
    ///   open batch untouched (a stale sender never cancels a newer batch);
    /// * a delta batch without its claimed prefix is `NeedsReplay` (nothing is
    ///   delivered, the host sends the full log);
    /// * the seal never runs the live-ring capacity check (that is the point);
    /// * it does not clear `last_seq` for the new session mid-batch — the
    ///   caller's `session_reset` already rebased the account.
    pub fn seal_history_batch(
        &mut self,
        session_id: &str,
        generation: i64,
    ) -> (HistoryBatchOutcome, Option<SealedHistoryBatch>) {
        let Some(batch) = self.history.as_ref() else {
            return (HistoryBatchOutcome::NoBatch, None);
        };
        if batch.session_id != session_id || batch.generation != generation {
            // do NOT cancel the open batch. A late seal from a
            // superseded sender must not destroy the newer window's batch.
            return (HistoryBatchOutcome::Superseded, None);
        }
        if batch.delta_from.is_some() && batch.reserved.is_none() {
            self.cancel_history_batch();
            return (HistoryBatchOutcome::NeedsReplay, None);
        }
        let Some(batch) = self.history.take() else {
            return (HistoryBatchOutcome::NoBatch, None);
        };
        self.history_batches += 1;
        // Watermark commits with the publication below under the same lock.
        let watermark = self
            .last_seq
            .get(&Some(batch.session_id.clone()))
            .copied()
            .unwrap_or(batch.end_seq)
            .max(batch.end_seq);
        self.last_seq
            .insert(Some(batch.session_id.clone()), watermark);
        // The batch's ACTUAL coverage — NOT its declared end. An incomplete
        // batch must never confirm data it never received: a live frame the
        // batch did not really get stays on the live path. A warm delta batch
        // additionally covers the restored prefix `0..=delta_from` — those
        // seqs were already folded by the host's cached prefix, so a frame at
        // or below it must never be queued again after the seal.
        let covered: std::collections::HashSet<u32> = batch
            .events
            .iter()
            .filter(|event| event.seq != u32::MAX)
            .map(|event| event.seq)
            .collect();
        let prefix_covered = batch.delta_from;
        let is_covered = |seq: u32| {
            seq != u32::MAX
                && (covered.contains(&seq) || prefix_covered.is_some_and(|applied| seq <= applied))
        };
        // A live durable frame already queued for this prefix is covered by
        // the batch's actual frames or the restored prefix; drop it so the
        // model never applies the same seq twice. A frame outside the actual
        // coverage survives.
        self.durable.retain(|event| !is_covered(event.seq));
        if self
            .delta
            .as_ref()
            .is_some_and(|event| !event.is_transient() && is_covered(event.seq))
        {
            self.delta = None;
        }
        // Buffered live frames are deduplicated against the batch's ACTUAL
        // covered seqs (including the restored prefix) and the frames already
        // on the live ring, and the rest are enqueued strictly AFTER the
        // sealed history batch: the TUI fold applies sealed batches before
        // ordinary events, so the timeline order stays 0,1,2,3 — never
        // 3,0,1,2. Survivors book the chain exactly like a normal durable
        // push (forward discontinuity is still a resync condition).
        let mut queued: std::collections::HashSet<u32> = covered
            .iter()
            .copied()
            .chain(
                self.durable
                    .iter()
                    .filter(|event| event.seq != u32::MAX)
                    .map(|event| event.seq),
            )
            .collect();
        for event in batch.pending_live {
            if event.seq != u32::MAX && (is_covered(event.seq) || queued.contains(&event.seq)) {
                continue;
            }
            if self.durable.len() >= self.durable_capacity {
                // Honest backpressure: the live ring is full, so this frame
                // becomes a resync condition exactly like an overflowed push.
                self.dropped_durable += 1;
                let expected = self
                    .last_seq
                    .get(&self.account_of(&event))
                    .copied()
                    .and_then(|last| last.checked_add(1))
                    .or(Some(event.seq));
                self.request_resync_range(expected, Some(event.seq));
                continue;
            }
            let seq = event.seq;
            let account = self.account_of(&event);
            self.durable.push_back(event);
            let last = self.last_seq.get(&account).copied();
            if seq != u32::MAX && last.is_some_and(|last| seq > last.saturating_add(1)) {
                self.seq_gaps += 1;
                let expected = last.map_or(seq, |last| last.saturating_add(1));
                self.request_resync_range(Some(expected), Some(seq));
            }
            let advanced = last.map_or(seq, |last| last.max(seq));
            self.last_seq.insert(account, advanced);
            queued.insert(seq);
        }
        let sealed = SealedHistoryBatch {
            session_id: batch.session_id,
            generation: batch.generation,
            end_seq: batch.end_seq,
            delta_from: batch.delta_from,
            reserved: batch.reserved,
            digest: batch.digest,
            projection_version: batch.projection_version,
            events: batch.events.into_iter().collect(),
        };
        (HistoryBatchOutcome::Sealed, Some(sealed))
    }

    /// Publish a sealed batch into the ordered delivery queue. Must be called
    /// under the same ingress lock as [`Self::seal_history_batch`] so the
    /// watermark commit and the delivery are one indivisible step.
    pub fn enqueue_sealed(&mut self, batch: SealedHistoryBatch) {
        self.sealed.push_back(batch);
    }

    /// Drop the open history batch (session reset, generation bump, disposal).
    /// A claimed warm prefix is released for re-insertion, never delivered,
    /// and every buffered live frame returns to the normal live path —
    /// zero loss on cancel.
    pub fn cancel_history_batch(&mut self) -> bool {
        let taken = self.history.take();
        let cancelled = taken.is_some();
        if cancelled {
            self.history_stale_frames += 1;
        }
        if let Some(batch) = taken {
            if let Some(reserved) = batch.reserved {
                self.cancelled_reserved
                    .push_back((batch.session_id, reserved));
            }
            self.release_pending_live(batch.pending_live);
        }
        cancelled
    }

    /// return buffered live frames to the NORMAL push path (the batch is
    /// already gone, so they book under their original watermark/gap/capacity
    /// semantics exactly as if they had arrived after the cancel).
    fn release_pending_live(&mut self, pending: VecDeque<PresentationEvent>) {
        for event in pending {
            self.push(event);
        }
    }

    /// Drain every claimed prefix released by a cancel/refusal so the host can
    /// put it back into the cache (or drop it). Cancelled releases are kept in
    /// a dedicated queue: this NEVER reaches into an open batch's reservation
    /// (a refusal must not grab another window's in-flight prefix).
    pub fn drain_cancelled_reserved(&mut self) -> Vec<(String, CachedHistory)> {
        self.cancelled_reserved.drain(..).collect()
    }

    /// Whether a dedicated history batch is currently open.
    pub fn history_batch_open(&self) -> bool {
        self.history.is_some()
    }

    /// Drain in delivery order: control first, then ordinary events interleaved
    /// by seq. The delta slot remains latest-wins, but a pending durable event
    /// after that delta stays queued for the next drain. This gives the TUI one
    /// frame to render the latest assistant projection before its settle event
    /// commits it to native scrollback.
    pub fn drain(&mut self) -> Vec<PresentationEvent> {
        let mut out = Vec::with_capacity(self.durable.len() + self.control.len() + 1);
        out.extend(self.control.drain(..));
        let mut ordinary: Vec<PresentationEvent> = self.durable.drain(..).collect();
        let delta_seq = self.delta.as_ref().map(|event| event.seq);
        if let Some(delta) = self.delta.take() {
            ordinary.push(delta);
        }
        ordinary.sort_by_key(|event| event.seq);
        if let Some(delta_seq) = delta_seq {
            let split_at = ordinary.partition_point(|event| event.seq <= delta_seq);
            if split_at < ordinary.len() {
                self.durable.extend(ordinary.drain(split_at..));
            }
        }
        out.extend(ordinary);
        out
    }

    /// Drain the ingress as ONE indivisible work batch under a single lock:
    /// ordered live events, the sealed history batches published since the last
    /// drain, the active window and any resync range. Because `session_reset`
    /// controls and sealed batches share this mutex, a reset and its following
    /// seal can never be split across two lock acquisitions.
    pub fn drain_work(
        &mut self,
    ) -> (
        Vec<PresentationEvent>,
        Vec<SealedHistoryBatch>,
        Option<DisplayWindow>,
        Option<(u32, u32)>,
    ) {
        let (_, from, through) = self.take_resync_request();
        let events = self.drain();
        let batches = self.sealed.drain(..).collect();
        let window = self.window();
        let missing = from
            .zip(through)
            .or_else(|| from.or(through).map(|seq| (seq, seq)));
        (events, batches, window, missing)
    }

    pub fn is_empty(&self) -> bool {
        self.durable.is_empty()
            && self.control.is_empty()
            && self.delta.is_none()
            && self.sealed.is_empty()
    }

    /// True when no live event, control, delta or sealed batch is waiting for
    /// the TUI thread. This is the "caught up" gate for deferred work.
    /// live frames buffered on an OPEN batch are not caught up either.
    pub fn live_queue_empty(&self) -> bool {
        self.durable.is_empty()
            && self.control.is_empty()
            && self.delta.is_none()
            && self
                .history
                .as_ref()
                .is_none_or(|batch| batch.pending_live.is_empty())
    }

    /// Read-and-clear the resync-requested flag (set on seq gap / overflow).
    pub fn take_resync(&mut self) -> bool {
        self.take_resync_request().0
    }

    /// Read-and-clear the resync flag together with the first sequence the
    /// host must replay from. The sequence is retained separately from the
    /// durable queue so overflow can request an actual snapshot rebuild.
    pub fn take_resync_request(&mut self) -> (bool, Option<u32>, Option<u32>) {
        let flag = self.resync_requested;
        let from = self.resync_from.take();
        let through = self.resync_through.take();
        self.resync_requested = false;
        (flag, from, through)
    }

    pub fn resync_requested(&self) -> bool {
        self.resync_requested
    }

    /// Reset seq tracking (e.g. after the host rebuilt from a session snapshot).
    ///
    /// the rebase applies to the transport's watermark accounts wholesale
    /// (a snapshot rebase is a transport-level event; foreign accounts are
    /// inert while foreign and are cleared by their own re-entry barrier, so
    /// rebasing them is unobservable) — the per-key projection of the exact
    /// previous `last_seq = last_seq` assignment.
    pub fn reset_seq(&mut self, last_seq: Option<u32>) {
        match last_seq {
            Some(value) => {
                let accounts: Vec<Option<String>> = self.last_seq.keys().cloned().collect();
                for account in accounts {
                    self.last_seq.insert(account, value);
                }
            }
            None => self.last_seq.clear(),
        }
        self.resync_requested = false;
        self.resync_from = None;
        self.resync_through = None;
        if let Some(cutoff) = last_seq {
            self.durable.retain(|event| event.seq > cutoff);
            if self.delta.as_ref().is_some_and(|event| event.seq <= cutoff) {
                self.delta = None;
            }
        }
    }

    pub(crate) fn window(&self) -> Option<DisplayWindow> {
        Some(DisplayWindow {
            session_id: self.current_session.clone()?,
            generation: self.current_generation?,
        })
    }

    /// The drain may already have been superseded by another reset. Preserve
    /// the current window's later arrivals and gaps when acknowledging a snapshot.
    pub(crate) fn acknowledge_snapshot(&mut self, window: &DisplayWindow, cutoff: u32) {
        if self.window().as_ref() != Some(window) {
            return;
        }
        self.last_seq
            .entry(self.current_session.clone())
            .and_modify(|last| *last = (*last).max(cutoff))
            .or_insert(cutoff);
        self.durable.retain(|event| event.seq > cutoff);
        if self
            .delta
            .as_ref()
            .is_some_and(|event| !event.is_transient() && event.seq <= cutoff)
        {
            self.delta = None;
        }
        if self.resync_through.is_some_and(|through| through <= cutoff) {
            self.take_resync_request();
        }
    }

    pub fn stats(&self) -> IngressStats {
        // `last_seq` reports the ACTIVE chain's watermark — the current
        // session's account, or the bootstrap account before any address is
        // known (the value previous diagnostics printed).
        IngressStats {
            durable_pending: self.durable.len(),
            delta_pending: self.delta.is_some(),
            control_pending: self.control.len(),
            last_seq: self.last_seq.get(&self.current_session.clone()).copied(),
            resync_requested: self.resync_requested,
            dropped_durable: self.dropped_durable,
            dropped_foreign_session: self.dropped_foreign_session,
            seq_gaps: self.seq_gaps,
            events_seen: self.events_seen,
        }
    }

    fn request_resync_range(&mut self, from: Option<u32>, through: Option<u32>) {
        self.resync_requested = true;
        if let Some(candidate) = from {
            self.resync_from = Some(
                self.resync_from
                    .map_or(candidate, |current| current.min(candidate)),
            );
        }
        if let Some(candidate) = through {
            self.resync_through = Some(
                self.resync_through
                    .map_or(candidate, |current| current.max(candidate)),
            );
        }
    }
}

impl Default for Ingress {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IngressStats {
    pub durable_pending: usize,
    pub delta_pending: bool,
    pub control_pending: usize,
    pub last_seq: Option<u32>,
    pub resync_requested: bool,
    pub dropped_durable: u64,
    /// durable/delta events dropped for carrying a foreign session
    /// address (never entered the current projection).
    pub dropped_foreign_session: u64,
    pub seq_gaps: u64,
    pub events_seen: u64,
}

/// Rust → JS action sink. `submit`/`cancel`/`quit` are durable (never dropped);
/// `resize` is a coalescible delta (latest wins). A `pending` tier preserves
/// actions that a non-blocking TSFN could not deliver (`QueueFull`) — retried
/// on the next drain, in order.
#[derive(Debug)]
pub struct ActionSink {
    source: Option<BoundWindow>,
    /// Actions retained because the JS callback reported queue-full; drained
    /// first so ordering is preserved across backpressure.
    pending: VecDeque<TuiAction>,
    durable: VecDeque<TuiAction>,
    delta: Option<TuiAction>,
    /// Diagnostics: how many resizes were coalesced away (replaced).
    coalesced_deltas: u64,
}

impl ActionSink {
    pub fn new() -> Self {
        Self {
            source: None,
            pending: VecDeque::new(),
            durable: VecDeque::new(),
            delta: None,
            coalesced_deltas: 0,
        }
    }

    /// Bind the model that has actually applied the controls, never a future
    /// reset still waiting in ingress. Already enqueued actions retain origin.
    pub(crate) fn bind(
        &mut self,
        id: Option<&str>,
        instance: Option<&str>,
        generation: Option<u64>,
    ) {
        let (Some(id), Some(instance), Some(generation)) =
            (id, instance, generation.and_then(|n| i64::try_from(n).ok()))
        else {
            self.source = None;
            return;
        };
        if self.source.as_ref().is_some_and(|old| {
            old.instance == instance
                && old.window.session_id == id
                && old.window.generation == generation
        }) {
            return;
        }
        self.source = Some(BoundWindow {
            window: DisplayWindow {
                session_id: id.into(),
                generation,
            },
            instance: instance.into(),
        });
    }

    /// Push an action. `resize` → delta tier (latest wins); everything else →
    /// durable tier (ordered, never dropped).
    pub fn push(&mut self, mut action: TuiAction) {
        if action.attempt == Some(0) {
            return;
        }
        if let Some(source) = self.source.as_ref() {
            use crate::dto::{ActionOrigin, Pane};
            let origin = action.origin.get_or_insert_with(|| ActionOrigin {
                session_id: source.window.session_id.clone(),
                instance: source.instance.clone(),
                generation: source.window.generation,
                pane: Pane::Main,
            });
            // TeamWorkspace converts a captured composer action before its
            // second push. The root entry stays the same.
            origin.pane = if action.r#type.starts_with("member-") {
                Pane::Member
            } else if action.side_window.is_some() {
                Pane::Side
            } else {
                Pane::Main
            };
            if action.submission_id.is_some()
                && matches!(
                    action.r#type.as_str(),
                    "submit"
                        | "command-submit"
                        | "member-submit"
                        | "member-rename"
                        | "shell-execute"
                )
            {
                action.attempt.get_or_insert(crate::dto::INITIAL_ATTEMPT);
            }
        }
        if action.is_resize() {
            if self.delta.is_some() {
                self.coalesced_deltas += 1;
            }
            self.delta = Some(action);
        } else {
            self.durable.push_back(action);
        }
    }

    /// Re-queue an action that the JS side could not accept right now
    /// (TSFN `QueueFull`). Inserted at the front of the pending tier so it is
    /// retried first and ordering is preserved.
    pub fn requeue(&mut self, action: TuiAction) {
        self.pending.push_front(action);
    }

    /// Drain in delivery order: retained/current durable controls first, then
    /// the latest resize delta. A failed resize must never delay a later
    /// submit/cancel/quit action.
    pub fn drain(&mut self) -> Vec<TuiAction> {
        self.drain_prepared(|_| {})
    }

    /// Capture any model-dependent fields exactly once. A QueueFull retry
    /// must not acquire a different target or drafts after a window change.
    pub(crate) fn drain_prepared(&mut self, prepare: impl FnMut(&mut TuiAction)) -> Vec<TuiAction> {
        self.durable.iter_mut().for_each(prepare);
        let mut out = Vec::with_capacity(self.pending.len() + self.durable.len() + 1);
        let mut pending_delta = None;
        for action in self.pending.drain(..) {
            if action.is_resize() {
                pending_delta = Some(action);
            } else {
                out.push(action);
            }
        }
        out.extend(self.durable.drain(..));
        if let Some(delta) = pending_delta {
            out.push(delta);
        }
        if let Some(delta) = self.delta.take() {
            out.push(delta);
        }
        out
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty() && self.durable.is_empty() && self.delta.is_none()
    }

    pub(crate) fn take_durable_since(&mut self, count: usize) -> Vec<TuiAction> {
        self.durable.drain(count..).collect()
    }

    pub fn stats(&self) -> ActionSinkStats {
        ActionSinkStats {
            pending: self.pending.len(),
            durable_pending: self.durable.len(),
            delta_pending: self.delta.is_some(),
            coalesced_deltas: self.coalesced_deltas,
        }
    }
}

impl Default for ActionSink {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActionSinkStats {
    pub pending: usize,
    pub durable_pending: usize,
    pub delta_pending: bool,
    pub coalesced_deltas: u64,
}

#[cfg(test)]
mod unit_tests {
    use super::*;
    use crate::dto::JsonValue;
    use serde_json::json;

    fn ev(seq: u32, k: &str, control: bool) -> PresentationEvent {
        PresentationEvent::new(seq, k, JsonValue::Null).with_control(control)
    }

    /// an event addressed to a session.
    fn addressed(seq: u32, k: &str, control: bool, session: &str) -> PresentationEvent {
        let mut event = ev(seq, k, control);
        event.session_id = Some(session.to_owned());
        event
    }

    /// a session_reset control carrying the incoming session address
    /// (the production builder's shape: payload `{ sessionId }`).
    fn reset_for(session: &str) -> PresentationEvent {
        let mut event = ev(u32::MAX, kind::SESSION_RESET, true);
        event.payload = json!({ "sessionId": session });
        event
    }

    /// a chat_start control carrying the session address.
    fn chat_start_for(session: &str) -> PresentationEvent {
        let mut event = ev(u32::MAX, kind::CHAT_START, true);
        event.payload = json!({ "sessionId": session });
        event
    }

    #[test]
    fn preview_clear_after_reset_is_idempotent_for_that_window_only() {
        let mut reset = addressed(u32::MAX, kind::SESSION_RESET, true, "target");
        reset.payload = json!({"sessionId":"target","instance":"i","generation":2});
        let stream = ControlStream::start(&[reset]).unwrap();
        for (kind, id, generation, accepted) in [
            (kind::SESSION_PREVIEW_CLEAR, "target", 2, true),
            (kind::SESSION_PREVIEW_CLEAR, "target", 1, false),
            (kind::SESSION_PREVIEW_CLEAR, "other", 2, false),
            (kind::SESSION_PREVIEW, "target", 2, false),
        ] {
            let mut control = addressed(u32::MAX, kind, true, id);
            control.payload = json!({"sessionId": id, "generation":generation});
            let next = ControlStream::validate(stream.target.as_ref(), &[control]);
            assert_eq!(next.is_ok(), accepted);
            if accepted {
                assert_eq!(next.unwrap(), stream.target);
            }
        }
    }

    /// 4（stale 地址丢弃，单会话形式）：携带非当前会话址的 durable/delta
    /// 不改当前投影 —— 不入 durable 队、不驱逐 delta 槽、不动水位账；丢弃
    /// 计数如实（evidence discipline：无静默丢弃）。
    #[test]
    fn foreign_session_durable_and_delta_never_enter_current_projection() {
        let mut q = Ingress::new();
        assert_eq!(q.push(reset_for("session-a")), PushOutcome::Control);

        // 当前会话 durable + 挂一个 delta（当前会话的流式投影）。
        assert_eq!(
            q.push(addressed(0, kind::USER_MESSAGE, false, "session-a")),
            PushOutcome::Accepted
        );
        assert_eq!(
            q.push(addressed(1, kind::ASSISTANT_CHUNK, false, "session-a")),
            PushOutcome::CoalescedDelta
        );

        // 外会话 durable：拒绝入队；外会话 transient delta：拒绝占槽。
        assert_eq!(
            q.push(addressed(0, kind::USER_MESSAGE, false, "session-b")),
            PushOutcome::ForeignSessionDropped
        );
        let mut foreign_transient = addressed(0, kind::ASSISTANT_CHUNK, false, "session-b");
        foreign_transient.transient = Some(true);
        assert_eq!(
            q.push(foreign_transient),
            PushOutcome::ForeignSessionDropped
        );

        let stats = q.stats();
        assert_eq!(stats.dropped_foreign_session, 2);
        assert_eq!(
            stats.durable_pending, 1,
            "队列里只有当前会话的 seq 0 —— 外会话 durable 未入队"
        );
        assert_eq!(stats.last_seq, Some(1), "外会话事件不推进当前会话水位");
        let drained = q.drain();
        // control 先行（reset），随后当前会话 durable seq 0 + delta seq 1 ——
        // 外会话的两个事件一个都不在。
        assert_eq!(drained.len(), 3, "当前 delta 槽未被外会话驱逐");
        assert_eq!(drained[0].kind, kind::SESSION_RESET);
        assert_eq!(drained[1].seq, 0);
        assert_eq!(drained[1].session_id.as_deref(), Some("session-a"));
        assert_eq!(drained[2].seq, 1);
        assert_eq!(drained[2].session_id.as_deref(), Some("session-a"));
        assert!(
            !drained
                .iter()
                .any(|event| event.session_id.as_deref() == Some("session-b"))
        );
    }

    /// 3：两会话水位独立推进 —— A 会话的水位不得把 B 会话的新事件误判
    /// duplicate-suppressed（bridge 语义在按会话账下不回归）。共享单字段下
    /// 此用例必红（B seq 0 被 A 的 seq 1 抑制）—— mutation 2 的红面。
    #[test]
    fn per_session_watermarks_isolate_cross_session_suppression() {
        let mut q = Ingress::new();
        assert_eq!(q.push(reset_for("session-a")), PushOutcome::Control);
        assert_eq!(
            q.push(addressed(0, kind::USER_MESSAGE, false, "session-a")),
            PushOutcome::Accepted
        );
        assert_eq!(
            q.push(addressed(1, kind::USER_MESSAGE, false, "session-a")),
            PushOutcome::Accepted
        );

        // 切到 B：屏障清 B 的账目（独立于 A 的 seq 1）。
        assert_eq!(q.push(reset_for("session-b")), PushOutcome::Control);
        assert_eq!(
            q.push(addressed(0, kind::USER_MESSAGE, false, "session-b")),
            PushOutcome::Accepted,
            "B 的 seq 0 不得被 A 的水位（1）抑制为 duplicate"
        );
        assert_eq!(
            q.push(addressed(1, kind::TURN, false, "session-b")),
            PushOutcome::Accepted
        );

        // 切回 A：屏障清 A 的账目，A 从 0 重放。
        assert_eq!(q.push(reset_for("session-a")), PushOutcome::Control);
        assert_eq!(
            q.push(addressed(0, kind::USER_MESSAGE, false, "session-a")),
            PushOutcome::Accepted,
            "切回重放不得被 A 的旧账误抑制"
        );
    }

    /// 2（缺省语义）：无址事件（旧发射面/降级路径）按当前活动会话记账，
    /// 与带址事件同链推进、不被误丢；无任何会话址已知时走 bootstrap 账
    /// （previous 单链语义逐字保留 —— 既有无址测试全绿即证）。
    #[test]
    fn unaddressed_events_book_the_current_session_account() {
        let mut q = Ingress::new();
        assert_eq!(q.push(reset_for("session-a")), PushOutcome::Control);

        // 无址与带址同账：互为 duplicate 判定的同一链。
        assert_eq!(
            q.push(ev(2, kind::USER_MESSAGE, false)),
            PushOutcome::Accepted
        );
        assert_eq!(
            q.push(ev(2, kind::USER_MESSAGE, false)),
            PushOutcome::DuplicateSuppressed { seq: 2 }
        );
        assert_eq!(
            q.push(addressed(3, kind::TURN, false, "session-a")),
            PushOutcome::Accepted
        );
        assert_eq!(
            q.push(ev(3, kind::TURN, false)),
            PushOutcome::DuplicateSuppressed { seq: 3 }
        );
        assert_eq!(q.stats().last_seq, Some(3), "active 账 = 当前会话账");
    }

    /// 6（屏障复位，按会话账适配）：session_reset 清**入会会话**的账目
    /// （+ bootstrap 无址账），子前缀从 seq 0 不被旧账抑制；外会话账目惰性
    /// （在门处被丢弃，其重入屏障自清）。
    #[test]
    fn session_reset_clears_the_incoming_session_account() {
        let mut q = Ingress::new();
        assert_eq!(q.push(reset_for("session-a")), PushOutcome::Control);
        for seq in 0..=5 {
            assert_eq!(
                q.push(addressed(seq, kind::USER_MESSAGE, false, "session-a")),
                PushOutcome::Accepted
            );
        }
        // 同会话再次入场（切回）：屏障后 seq 0 重新可收。
        assert_eq!(q.push(reset_for("session-a")), PushOutcome::Control);
        assert_eq!(
            q.push(addressed(0, kind::USER_MESSAGE, false, "session-a")),
            PushOutcome::Accepted
        );
        assert!(!q.resync_requested());
        assert_eq!(q.stats().last_seq, Some(0));
    }

    /// chat_start 是直启路径唯一的会话址信号：确认当前会话、零屏障语义。
    #[test]
    fn chat_start_announces_the_current_session_without_barrier() {
        let mut q = Ingress::new();
        // 先落一条 bootstrap 账（直启首屏事件可能在 chat_start 前入队）。
        assert_eq!(
            q.push(ev(0, kind::USER_MESSAGE, false)),
            PushOutcome::Accepted
        );
        assert_eq!(q.push(chat_start_for("session-a")), PushOutcome::Control);
        assert_eq!(
            q.push(addressed(1, kind::USER_MESSAGE, false, "session-a")),
            PushOutcome::Accepted
        );
        assert_eq!(
            q.push(addressed(1, kind::USER_MESSAGE, false, "session-b")),
            PushOutcome::ForeignSessionDropped
        );
        assert_eq!(q.stats().last_seq, Some(1));
    }

    /// 兼容窗口：任何会话址已知之前（旧宿主/直启早期），带址事件 fail-open
    /// 照收（记自身址账），不误丢弃。
    #[test]
    fn addressed_events_before_any_reset_fail_open() {
        let mut q = Ingress::new();
        assert_eq!(
            q.push(addressed(0, kind::USER_MESSAGE, false, "session-x")),
            PushOutcome::Accepted
        );
        assert_eq!(
            q.push(addressed(0, kind::USER_MESSAGE, false, "session-x")),
            PushOutcome::DuplicateSuppressed { seq: 0 },
            "同址重复仍按链抑制"
        );
    }

    /// 无址 session_reset（旧 TS / 无 payload 址）：保持既有屏障语义 ——
    /// 清 bootstrap 账、不盲化 sorter（不得把已知会话址清掉）。
    #[test]
    fn addressless_session_reset_keeps_known_current_session() {
        let mut q = Ingress::new();
        assert_eq!(q.push(reset_for("session-a")), PushOutcome::Control);
        assert_eq!(
            q.push(ev(u32::MAX, kind::SESSION_RESET, true)),
            PushOutcome::Control
        );
        assert_eq!(
            q.push(addressed(0, kind::USER_MESSAGE, false, "session-a")),
            PushOutcome::Accepted,
            "已知会话址不被无址 reset 盲化"
        );
        assert_eq!(
            q.push(addressed(0, kind::USER_MESSAGE, false, "session-b")),
            PushOutcome::ForeignSessionDropped,
            "分拣不因无址 reset 失效"
        );
    }

    /// 6（DTO 两态）：`sessionId` 可选字段在场/缺省两态解析（serde 面，
    /// resync 内层事件经 `serde_json::from_value` 重建的合同）。
    #[test]
    fn dto_session_id_parses_in_both_states() {
        let with_address: PresentationEvent = serde_json::from_value(
            json!({ "seq": 1, "kind": "user_message", "payload": null, "sessionId": "s1" }),
        )
        .expect("addressed event parses");
        assert_eq!(with_address.session_id.as_deref(), Some("s1"));

        let without_address: PresentationEvent =
            serde_json::from_value(json!({ "seq": 1, "kind": "user_message", "payload": null }))
                .expect("legacy event parses");
        assert_eq!(without_address.session_id, None, "缺省 = 兼容窗口");
    }

    #[test]
    fn durable_seq_gap_detected() {
        let mut q = Ingress::new();
        assert_eq!(
            q.push(ev(1, kind::USER_MESSAGE, false)),
            PushOutcome::Accepted
        );
        assert_eq!(
            q.push(ev(2, kind::USER_MESSAGE, false)),
            PushOutcome::Accepted
        );
        let outcome = q.push(ev(4, kind::USER_MESSAGE, false));
        assert_eq!(
            outcome,
            PushOutcome::SeqGap {
                expected: 3,
                received: 4
            }
        );
        assert!(outcome.is_resync());
        assert!(q.resync_requested());
        assert!(q.take_resync());
        assert!(!q.resync_requested());
    }

    #[test]
    fn resync_records_the_full_missing_range() {
        let mut q = Ingress::new();
        q.push(ev(1, kind::USER_MESSAGE, false));
        assert_eq!(
            q.push(ev(5, kind::USER_MESSAGE, false)),
            PushOutcome::SeqGap {
                expected: 2,
                received: 5,
            }
        );
        let (requested, from, through) = q.take_resync_request();
        assert!(requested);
        assert_eq!(from, Some(2));
        assert_eq!(through, Some(4));
    }

    #[test]
    fn durable_overflow_sets_resync() {
        let mut q = Ingress::with_durable_capacity(2);
        assert_eq!(
            q.push(ev(1, kind::USER_MESSAGE, false)),
            PushOutcome::Accepted
        );
        assert_eq!(
            q.push(ev(2, kind::USER_MESSAGE, false)),
            PushOutcome::Accepted
        );
        let outcome = q.push(ev(3, kind::USER_MESSAGE, false));
        assert_eq!(outcome, PushOutcome::OverflowDropped { seq: 3 });
        assert!(q.resync_requested());
        let drained = q.drain();
        assert_eq!(drained.len(), 2); // the overflowed one was dropped
    }

    #[test]
    fn reset_seq_clears_queued_prefix_and_suppresses_duplicates() {
        let mut q = Ingress::new();
        q.push(ev(1, kind::USER_MESSAGE, false));
        q.push(ev(2, kind::USER_MESSAGE, false));
        q.reset_seq(Some(2));
        assert!(q.drain().is_empty());
        assert_eq!(
            q.push(ev(2, kind::USER_MESSAGE, false)),
            PushOutcome::DuplicateSuppressed { seq: 2 }
        );
        assert_eq!(
            q.push(ev(3, kind::USER_MESSAGE, false)),
            PushOutcome::Accepted
        );
    }

    #[test]
    fn session_reset_rebases_transport_before_child_prefix_enqueue() {
        let mut q = Ingress::new();

        // The source session has already advanced the transport watermark and
        // still has one old-session event pending in ingress.
        assert_eq!(
            q.push(ev(90, kind::USER_MESSAGE, false)),
            PushOutcome::Accepted
        );
        assert_eq!(q.drain().len(), 1);
        assert_eq!(
            q.push(ev(91, kind::USER_MESSAGE, false)),
            PushOutcome::Accepted
        );

        // Production pushes [session_reset, ...childPrefix, chat_start] in one
        // batch. The reset must take effect NOW, before seq 0 is enqueued.
        assert_eq!(
            q.push(ev(u32::MAX, kind::SESSION_RESET, true)),
            PushOutcome::Control
        );
        assert_eq!(
            q.push(ev(0, kind::USER_MESSAGE, false)),
            PushOutcome::Accepted
        );
        assert_eq!(q.push(ev(1, kind::TURN, false)), PushOutcome::Accepted);
        assert_eq!(
            q.push(ev(u32::MAX, kind::CHAT_START, true)),
            PushOutcome::Control
        );

        assert!(!q.resync_requested());
        assert_eq!(q.stats().last_seq, Some(1));
        let drained = q.drain();
        assert_eq!(
            drained
                .iter()
                .map(|event| event.kind.as_str())
                .collect::<Vec<_>>(),
            vec![
                kind::SESSION_RESET,
                kind::CHAT_START,
                kind::USER_MESSAGE,
                kind::TURN
            ]
        );
        // The pending source seq 91 was discarded at the generation barrier.
        assert!(!drained.iter().any(|event| event.seq == 91));
    }

    #[test]
    fn snapshot_rebase_preserves_concurrent_gap_and_pending_suffix() {
        let mut q = Ingress::new();
        q.push(
            PresentationEvent::new(
                u32::MAX,
                kind::CHAT_START,
                serde_json::json!({"sessionId": "a", "generation": 1}),
            )
            .with_control(true),
        );
        let window = q.window().unwrap();
        q.push(ev(1, kind::USER_MESSAGE, false));
        assert_eq!(q.drain().len(), 2);
        assert_eq!(
            q.push(ev(3, kind::USER_MESSAGE, false)),
            PushOutcome::SeqGap {
                expected: 2,
                received: 3,
            }
        );

        // A snapshot applied through seq 1 must not erase the concurrently
        // queued seq 3 or its resync request.
        q.acknowledge_snapshot(&window, 1);
        assert!(q.resync_requested());
        assert_eq!(q.stats().last_seq, Some(3));
        assert_eq!(
            q.drain().iter().map(|event| event.seq).collect::<Vec<_>>(),
            vec![3]
        );
    }

    #[test]
    fn old_snapshot_ack_does_not_rebase_the_newer_generation_of_the_same_session() {
        let mut q = Ingress::new();
        let reset = |generation| {
            PresentationEvent::new(
                u32::MAX,
                kind::SESSION_RESET,
                serde_json::json!({"sessionId": "same", "generation": generation}),
            )
            .with_control(true)
        };
        q.push(reset(1));
        let old = q.window().unwrap();
        q.drain();
        q.push(reset(2));
        q.push(ev(0, kind::USER_MESSAGE, false));
        q.push(ev(2, kind::USER_MESSAGE, false));

        q.acknowledge_snapshot(&old, 200);
        assert_eq!(q.stats().last_seq, Some(2));
        assert_eq!(q.take_resync_request(), (true, Some(1), Some(1)));
        assert_eq!(
            q.push(ev(3, kind::USER_MESSAGE, false)),
            PushOutcome::Accepted
        );
    }

    #[test]
    fn delta_coalesces_latest_wins() {
        let mut q = Ingress::new();
        // A durable user message, then three chunks; the chunks are deltas.
        assert_eq!(
            q.push(ev(1, kind::USER_MESSAGE, false)),
            PushOutcome::Accepted
        );
        assert_eq!(
            q.push(ev(2, kind::ASSISTANT_CHUNK, false)),
            PushOutcome::CoalescedDelta
        );
        assert_eq!(
            q.push(ev(3, kind::ASSISTANT_CHUNK, false)),
            PushOutcome::CoalescedDelta
        );
        assert_eq!(
            q.push(ev(4, kind::ASSISTANT_CHUNK, false)),
            PushOutcome::CoalescedDelta
        );
        let drained = q.drain();
        // user_message durable + exactly ONE delta (the latest chunk)
        assert_eq!(drained.len(), 2);
        assert_eq!(drained[0].kind, kind::USER_MESSAGE);
        assert_eq!(drained[1].kind, kind::ASSISTANT_CHUNK);
        assert_eq!(drained[1].seq, 4);
    }

    #[test]
    fn delta_advances_seq_chain_no_false_gap() {
        let mut q = Ingress::new();
        assert_eq!(
            q.push(ev(1, kind::USER_MESSAGE, false)),
            PushOutcome::Accepted
        );
        // Chunk run: deltas coalesce (latest wins) but advance the seq chain.
        assert_eq!(
            q.push(ev(2, kind::ASSISTANT_CHUNK, false)),
            PushOutcome::CoalescedDelta
        );
        assert_eq!(
            q.push(ev(3, kind::ASSISTANT_CHUNK, false)),
            PushOutcome::CoalescedDelta
        );
        assert_eq!(
            q.push(ev(4, kind::ASSISTANT_CHUNK, false)),
            PushOutcome::CoalescedDelta
        );
        // assistant/message settle: seq 5 is contiguous — NO false durable gap.
        let outcome = q.push(ev(5, kind::ASSISTANT_MESSAGE, false));
        assert_eq!(outcome, PushOutcome::Accepted);
        assert!(!q.resync_requested());
        assert_eq!(q.stats().seq_gaps, 0);
        assert_eq!(q.stats().last_seq, Some(5));
        let drained = q.drain();
        let kinds: Vec<&str> = drained.iter().map(|e| e.kind.as_str()).collect();
        assert_eq!(kinds, vec![kind::USER_MESSAGE, kind::ASSISTANT_CHUNK]);
        assert_eq!(drained[1].seq, 4); // latest chunk is reinserted by seq
        assert_eq!(
            q.drain()
                .iter()
                .map(|event| event.kind.as_str())
                .collect::<Vec<_>>(),
            vec![kind::ASSISTANT_MESSAGE],
            "settle event waits for one rendered streaming frame"
        );
    }

    #[test]
    fn latest_delta_gets_a_frame_before_following_settle_event() {
        let mut q = Ingress::new();
        q.push(ev(1, kind::ASSISTANT_CHUNK, false));
        q.push(ev(2, kind::ASSISTANT_MESSAGE, false));

        assert_eq!(
            q.drain()
                .iter()
                .map(|event| event.kind.as_str())
                .collect::<Vec<_>>(),
            vec![kind::ASSISTANT_CHUNK]
        );
        assert_eq!(
            q.drain()
                .iter()
                .map(|event| event.kind.as_str())
                .collect::<Vec<_>>(),
            vec![kind::ASSISTANT_MESSAGE]
        );
    }

    #[test]
    fn delta_forward_gap_sets_resync_and_is_observable() {
        let mut q = Ingress::new();
        assert_eq!(
            q.push(ev(1, kind::USER_MESSAGE, false)),
            PushOutcome::Accepted
        );
        assert_eq!(
            q.push(ev(2, kind::ASSISTANT_CHUNK, false)),
            PushOutcome::CoalescedDelta
        );
        let outcome = q.push(ev(4, kind::ASSISTANT_CHUNK, false));
        assert_eq!(
            outcome,
            PushOutcome::DeltaSeqGap {
                expected: 3,
                received: 4,
            }
        );
        assert!(outcome.is_resync());
        assert!(q.resync_requested());
        assert_eq!(q.stats().seq_gaps, 1);
        let drained = q.drain();
        assert_eq!(
            drained.iter().map(|event| event.seq).collect::<Vec<_>>(),
            vec![1, 4]
        );
    }

    #[test]
    fn durable_gap_does_not_bypass_capacity() {
        let mut q = Ingress::with_durable_capacity(1);
        assert_eq!(
            q.push(ev(1, kind::USER_MESSAGE, false)),
            PushOutcome::Accepted
        );
        assert_eq!(
            q.push(ev(3, kind::USER_MESSAGE, false)),
            PushOutcome::OverflowDropped { seq: 3 }
        );
        let stats = q.stats();
        assert_eq!(stats.durable_pending, 1);
        assert_eq!(stats.dropped_durable, 1);
        assert_eq!(stats.seq_gaps, 1);
        assert!(stats.resync_requested);
    }

    #[test]
    fn control_priority_never_starved() {
        let mut q = Ingress::new();
        q.push(ev(1, kind::USER_MESSAGE, false));
        q.push(ev(2, kind::ASSISTANT_CHUNK, false)); // delta
        q.push(ev(3, kind::USER_MESSAGE, false));
        // Control message submitted while deltas+durables queued:
        q.push(ev(0, kind::APPROVAL_REQUEST, true)); // control (seq irrelevant)
        q.push(ev(4, kind::ASSISTANT_CHUNK, false)); // another delta
        let drained = q.drain();
        assert_eq!(drained[0].kind, kind::APPROVAL_REQUEST); // delivered first
        assert!(drained[0].is_control());
        // then durables in order, delta last
        let kinds: Vec<&str> = drained.iter().map(|e| e.kind.as_str()).collect();
        assert_eq!(
            kinds,
            vec![
                kind::APPROVAL_REQUEST,
                kind::USER_MESSAGE,
                kind::USER_MESSAGE,
                kind::ASSISTANT_CHUNK, // latest delta
            ]
        );
        assert_eq!(drained[3].seq, 4);
    }

    #[test]
    fn control_delivered_ahead_of_burst_durables() {
        let mut q = Ingress::new();
        for i in 1..=100 {
            q.push(ev(i, kind::TOOL_RESULT, false));
        }
        q.push(ev(0, kind::APPROVAL_REQUEST, true));
        let drained = q.drain();
        assert_eq!(drained.len(), 101);
        assert!(drained[0].is_control());
        for (idx, e) in drained.iter().enumerate().skip(1) {
            assert_eq!(e.seq, idx as u32);
        }
    }

    #[test]
    fn action_sink_submit_cancel_not_starved_by_resize() {
        let mut s = ActionSink::new();
        s.push(TuiAction::resize(120, 40));
        s.push(TuiAction::submit("hello"));
        s.push(TuiAction::resize(80, 24)); // supersedes the first resize
        s.push(TuiAction::cancel());
        s.push(TuiAction::resize(100, 30)); // supersedes again
        let drained = s.drain();
        // durable actions first, in order; exactly ONE resize (latest) last
        assert_eq!(drained.len(), 3);
        assert_eq!(drained[0].r#type, "submit");
        assert_eq!(drained[0].text.as_deref(), Some("hello"));
        assert_eq!(drained[1].r#type, "cancel");
        assert_eq!(drained[2].r#type, "resize");
        assert_eq!(drained[2].cols, Some(100));
        assert_eq!(drained[2].rows, Some(30));
    }

    #[test]
    fn bound_actions_keep_their_original_owner_and_attempt_on_queue_full() {
        let mut sink = ActionSink::new();
        sink.bind(Some("same"), Some("one"), Some(3));
        sink.push(TuiAction::command_submit("/help"));
        let action = sink
            .drain_prepared(|a| a.generation = Some(3))
            .pop()
            .unwrap();
        let before = json!(action);
        assert_eq!(
            before["origin"],
            json!({"sessionId":"same","instance":"one","generation":3,"pane":"main"})
        );
        assert_eq!(before["attempt"], 1);
        assert!(action.submission_id.is_some());
        sink.requeue(action);
        sink.bind(Some("same"), Some("two"), Some(4));
        let mut side = TuiAction::submit("first");
        side.submission_id = Some("side-op".into());
        side.side_window = Some(crate::dto::SideWindow {
            parent: "same".into(),
            generation: 4,
            child: None,
            opening: Some("opening".into()),
        });
        sink.push(side);
        let mut member = TuiAction::submit("second");
        member.r#type = "member-submit".into();
        member.submission_id = Some("member-op".into());
        sink.push(member);
        sink.push(TuiAction::cancel());
        let batch = sink.drain_prepared(|a| a.generation = Some(4));
        assert_eq!(json!(batch[0]), before);
        for (index, pane) in [(1, "side"), (2, "member")] {
            assert_eq!(
                json!(batch[index].origin),
                json!({"sessionId":"same","instance":"two","generation":4,"pane":pane})
            );
            assert_eq!(batch[index].attempt, Some(1));
        }
        assert_eq!(batch[3].attempt, None);
    }

    #[test]
    fn an_explicit_zero_attempt_never_crosses_the_bridge() {
        let mut sink = ActionSink::new();
        sink.bind(Some("s"), Some("owner"), Some(1));
        let mut action = TuiAction::submit("invalid");
        action.submission_id = Some("x".into());
        action.attempt = Some(0);
        sink.push(action);
        assert!(sink.drain().is_empty());
    }

    #[test]
    fn explicit_attempt_survives_push_and_transport_requeue() {
        let mut sink = ActionSink::new();
        sink.bind(Some("root"), Some("owner"), Some(1));
        let mut action = TuiAction::command_submit("/help");
        action.attempt = Some(2);
        sink.push(action);
        let sent = sink.drain().pop().unwrap();
        assert_eq!(sent.attempt, Some(2));
        sink.requeue(sent);
        assert_eq!(sink.drain().pop().unwrap().attempt, Some(2));
    }

    #[test]
    fn action_sink_queue_full_retry_preserves_order() {
        let mut s = ActionSink::new();
        s.push(TuiAction::submit("a"));
        s.push(TuiAction::submit("b"));
        let mut drained = s.drain();
        assert_eq!(drained.len(), 2);
        // Simulate TSFN QueueFull on the second action: requeue it.
        let failed = drained.pop().unwrap();
        assert_eq!(failed.text.as_deref(), Some("b"));
        s.requeue(failed);
        s.push(TuiAction::quit());
        let drained2 = s.drain();
        let types: Vec<&str> = drained2.iter().map(|a| a.r#type.as_str()).collect();
        // retained action first (ordering preserved), then the new one
        assert_eq!(types, vec!["submit", "quit"]);
        assert_eq!(drained2[0].text.as_deref(), Some("b"));
    }

    #[test]
    fn action_sink_retained_resize_does_not_overtake_new_control() {
        let mut sink = ActionSink::new();
        sink.push(TuiAction::resize(100, 30));
        let failed_resize = sink.drain().pop().expect("resize drained");
        sink.requeue(failed_resize);
        sink.push(TuiAction::submit("after resize"));
        let drained = sink.drain();
        assert_eq!(drained[0].r#type, "submit");
        assert_eq!(drained[1].r#type, "resize");
    }
}
