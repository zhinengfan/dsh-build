//! Byte-capped LRU of pure folded session history.
//!
//! Switching back to a session this process already folded used to re-fold its
//! whole history. Within one format generation the Session Log only appends,
//! so the folded result is worth keeping — but a format migration REWRITES the
//! rows, so a cached prefix is only valid for the exact physical
//! revision its host digest proves.
//!
//! What is cached is ONLY what the fold derives from the durable log: the
//! presentation nodes (titles/bodies/typed execution facts), conversation
//! identity, turn anchors/outcomes and the job relation indexes. Nothing that
//! belongs to the live interaction is cached: draft text lives in the composer,
//! pending approvals/questions live on the timeline model, shell/pty state
//! lives on the live session handle, and selection/focus/scroll/viewer are
//! transient UI. Those always bind fresh from the live handle on restore.
//!
//! Safety is by session identity + sequence + a boundary anchor + the host's
//! prefix digest:
//! * the entry is keyed by session id only. The per-switch transition counter
//!   is NOT part of the identity: the production counter increments on every
//!   switch, so keying on it made every real warm switch-back a miss;
//! * the entry records `applied_seq`, the last durable seq it folded, and the
//!   `PrefixAnchor` of that exact boundary event;
//! * the read-only probe returns `(applied_seq, anchor)`, and the host checks
//!   the anchor against the event it is about to replay at that seq. A rewind
//!   or a truncation therefore misses cleanly even when the log's max seq did
//!   not shrink; a rewrite that keeps the boundary event's kind/time is caught
//!   by the host's prefix DIGEST, not by the anchor alone;
//! * the restore is only valid when `latest_seq >= applied_seq`; the caller
//!   then replays ONLY `seq > applied_seq`. A full (non-delta) batch after a
//!   miss drops the stale entry and rebuilds from the log.
//!
//! The cache is bounded twice: a maximum entry count AND an explicit byte
//! budget, evicting least-recently-used first. Byte accounting is the retained
//! size reported by [`PureHistory::byte_size`] (nodes, todo and prompt-history
//! families included), not wall-clock memory; it is purely disposable:
//! a missing entry only costs a re-fold.

use std::collections::HashMap;

use crate::dto::PresentationEvent;
use crate::fullscreen::{PureHistory, ReadingPosition};

/// Default bounded entry count.
pub const DEFAULT_CAPACITY: usize = 8;

/// Per-window bookmarks stay outside the durable prefix. They survive a
/// cold replay, but never restore selection, drafts or a speculative preview.
#[derive(Debug, Default)]
pub(crate) struct ReadingPositions(std::collections::VecDeque<(String, ReadingPosition)>);

impl ReadingPositions {
    pub(crate) fn remember(&mut self, session: &str, position: Option<ReadingPosition>) {
        self.take(session);
        if let Some(position) = position {
            self.0.push_front((session.to_owned(), position));
            self.0.truncate(DEFAULT_CAPACITY);
        }
    }

    pub(crate) fn take(&mut self, session: &str) -> Option<ReadingPosition> {
        let index = self.0.iter().position(|(id, _)| id == session)?;
        self.0.remove(index).map(|(_, position)| position)
    }
}

/// Default byte budget. The budget counts the retained folded bytes the entry
/// reports (nodes, todo and prompt-history families included); process
/// memory remains approximate, so an entry larger than the budget is refused
/// rather than allowed to evict everything else.
pub const DEFAULT_BYTE_CAP: usize = 64 * 1024 * 1024;

/// The identity of one folded prefix boundary: the last durable event the
/// fold represents. `seq` is the boundary sequence; `kind` and `time` let the
/// host prove that the replay it is about to send still contains that same
/// event at that seq. A rewind or truncation changes or removes the event; a
/// rewrite that keeps kind/time at the boundary is caught by the host's prefix
/// digest proof instead, not by this anchor alone.
#[derive(Debug, Clone, PartialEq)]
pub struct PrefixAnchor {
    pub seq: u32,
    pub kind: String,
    pub time: Option<f64>,
}

impl PrefixAnchor {
    /// The anchor of one durable presentation event.
    pub fn of(event: &PresentationEvent) -> Self {
        Self {
            seq: event.seq,
            kind: event.kind.clone(),
            time: event.time,
        }
    }
}

/// One cached folded history prefix.
#[derive(Debug)]
pub struct CachedHistory {
    /// The pure folded history (nodes + derived conversation identity).
    pub history: PureHistory,
    /// Highest durable seq folded into `history`.
    pub applied_seq: u32,
    /// The boundary event `applied_seq` was folded from.
    pub anchor: PrefixAnchor,
    /// Digest of the full delivered prefix (`seq <= applied_seq`) computed by
    /// the host at bind time, plus the host projection version. Any
    /// earlier-row rewrite / payload change / projection change makes the next
    /// replay's digest differ and forces a clean full replay.
    pub digest: String,
    pub projection_version: u32,
    /// Accounted bytes (bodies + titles + per-node overhead).
    pub bytes: usize,
    /// Monotonic touch counter for LRU eviction.
    touched: u64,
}

/// Why a cache lookup did not produce a restorable prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryMiss {
    /// No entry for this session id.
    Absent,
    /// The log truncated or was replaced: `latest_seq < applied_seq`.
    Truncated,
}

/// A read-only warm switch-back hit: the delta base plus the boundary the
/// host must find in its replay before it may send only `seq > applied_seq`.
#[derive(Debug, Clone, PartialEq)]
pub struct HistoryHit {
    pub applied_seq: u32,
    pub anchor: PrefixAnchor,
    pub digest: String,
    pub projection_version: u32,
}

/// A byte-capped LRU of pure folded history prefixes, keyed by session id.
#[derive(Debug)]
pub struct HistoryCache {
    entries: HashMap<String, CachedHistory>,
    capacity: usize,
    byte_cap: usize,
    bytes: usize,
    clock: u64,
    /// Diagnostics: actual restores (takes) / misses / evictions.
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
}

impl HistoryCache {
    pub fn new(capacity: usize, byte_cap: usize) -> Self {
        Self {
            entries: HashMap::new(),
            capacity: capacity.max(1),
            byte_cap: byte_cap.max(1),
            bytes: 0,
            clock: 0,
            hits: 0,
            misses: 0,
            evictions: 0,
        }
    }

    pub fn with_defaults() -> Self {
        Self::new(DEFAULT_CAPACITY, DEFAULT_BYTE_CAP)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }

    pub fn byte_cap(&self) -> usize {
        self.byte_cap
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// True when this session has a cached fold.
    pub fn contains(&self, session_id: &str) -> bool {
        self.entries.contains_key(session_id)
    }

    /// Read-only warm switch-back probe: the delta base and its boundary
    /// anchor, or `None` when the entry cannot serve this binding.
    ///
    /// Unlike [`Self::take`] this never removes the entry and never counts a
    /// hit: a host that then crashes, aborts or changes its mind must not have
    /// consumed the cached prefix. The host validates [`HistoryHit::anchor`]
    /// against its replay and calls `invalidate` when it does not match.
    pub fn probe(&self, session_id: &str, latest_seq: u32) -> Option<HistoryHit> {
        let entry = self.entries.get(session_id)?;
        if latest_seq < entry.applied_seq {
            return None;
        }
        Some(HistoryHit {
            applied_seq: entry.applied_seq,
            anchor: entry.anchor.clone(),
            digest: entry.digest.clone(),
            projection_version: entry.projection_version,
        })
    }

    /// Drop one session's entry (e.g. its generation changed).
    pub fn remove(&mut self, session_id: &str) -> bool {
        let Some(entry) = self.entries.remove(session_id) else {
            return false;
        };
        self.bytes = self.bytes.saturating_sub(entry.bytes);
        true
    }

    /// Drop everything (teardown).
    pub fn clear(&mut self) {
        self.entries.clear();
        self.bytes = 0;
    }

    /// Take the cached prefix for a warm switch-back.
    ///
    /// A hit REMOVES the entry: the caller owns the restored model now, and a
    /// second concurrent surface must never alias the same nodes.
    ///
    /// @param session_id - the binding's session id.
    /// @param latest_seq - the session's current durable seq.
    /// @returns the restorable prefix, or the reason it cannot be used.
    pub fn take(
        &mut self,
        session_id: &str,
        latest_seq: u32,
    ) -> Result<CachedHistory, HistoryMiss> {
        let Some(entry) = self.entries.get(session_id) else {
            self.misses += 1;
            return Err(HistoryMiss::Absent);
        };
        if latest_seq < entry.applied_seq {
            self.misses += 1;
            return Err(HistoryMiss::Truncated);
        }
        let entry = self.entries.remove(session_id).expect("entry present");
        self.bytes = self.bytes.saturating_sub(entry.bytes);
        self.hits += 1;
        Ok(entry)
    }

    /// Store a folded history prefix for a session, evicting LRU entries until
    /// both bounds hold.
    ///
    /// @param session_id - the binding's session id.
    /// @param applied_seq - the highest durable seq the fold represents.
    /// @param anchor - the boundary event `applied_seq` came from.
    /// @param history - the pure folded history taken off the live model.
    pub fn insert(
        &mut self,
        session_id: &str,
        applied_seq: u32,
        anchor: PrefixAnchor,
        history: PureHistory,
    ) {
        self.insert_with_proof(session_id, applied_seq, anchor, history, String::new(), 0);
    }

    /// Same as [`Self::insert`] plus the host prefix digest + projection
    /// version used by the warm-prefix proof.
    #[allow(clippy::too_many_arguments)]
    pub fn insert_with_proof(
        &mut self,
        session_id: &str,
        applied_seq: u32,
        anchor: PrefixAnchor,
        history: PureHistory,
        digest: String,
        projection_version: u32,
    ) {
        let bytes = history.byte_size();
        self.remove(session_id);
        // A single entry larger than the whole budget is simply not cached: the
        // fold is disposable and evicting everything else for it is worse.
        if bytes > self.byte_cap {
            self.evictions += 1;
            return;
        }
        self.clock += 1;
        self.entries.insert(
            session_id.to_string(),
            CachedHistory {
                history,
                applied_seq,
                anchor,
                digest,
                projection_version,
                bytes,
                touched: self.clock,
            },
        );
        self.bytes += bytes;
        self.enforce_bounds();
    }

    /// Evict least-recently-used entries until count and byte bounds hold.
    fn enforce_bounds(&mut self) {
        while self.entries.len() > self.capacity || self.bytes > self.byte_cap {
            let Some(victim) = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.touched)
                .map(|(id, _)| id.clone())
            else {
                break;
            };
            if let Some(entry) = self.entries.remove(&victim) {
                self.bytes = self.bytes.saturating_sub(entry.bytes);
                self.evictions += 1;
            }
        }
    }
}

impl Default for HistoryCache {
    fn default() -> Self {
        Self::with_defaults()
    }
}
