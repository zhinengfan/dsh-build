//! Process-live snapshot and transcript payloads, plus the snapshot fence.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::dto::JsonValue;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum JobScope {
    Current,
    #[default]
    Record,
    Unowned,
    Copied,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobCoordinates {
    pub earliest: u64,
    pub total: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobSnapshot {
    pub id: String,
    pub kind: String,
    pub label: String,
    pub status: String,
    pub description: Option<String>,
    pub owner: Option<String>,
    pub row_key: Option<String>,
    #[serde(default)]
    pub scope: JobScope,
    /// Producer evidence from the session log, independent of attachment.
    pub origin: Option<String>,
    pub progress: Option<String>,
    pub started_at: Option<f64>,
    pub finished_at: Option<f64>,
    pub stop_requested_at: Option<f64>,
    pub exit_code: Option<i64>,
    pub detail: Option<String>,
    pub output: Option<JobCoordinates>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, JsonValue>,
}

impl JobSnapshot {
    pub(crate) fn active_for(&self, session: &str) -> bool {
        self.scope == JobScope::Current
            && self.owner.as_deref() == Some(session)
            && matches!(self.status.as_str(), "running" | "stopping")
    }

    pub(crate) fn title(&self) -> &str {
        self.description
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.label)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemberResult {
    pub stop_reason: String,
    pub has_output: Option<bool>,
    pub text: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubagentSnapshot {
    pub provider: Option<String>,
    pub result: Option<MemberResult>,
    #[serde(default)]
    pub can_send: bool,
    #[serde(default)]
    pub can_stop: bool,
    pub kind: String,
    pub id: String,
    /// Child 条目携带官方 `activity`（running|inactive）；diagnostic 条目在
    /// TS 侧不携带该字段（`src/runtime/work-surfaces.ts subagentToJson`），
    /// 缺省空串即可 —— 渲染按 `kind` 分流，绝不靠 activity 猜 outcome。
    #[serde(default)]
    pub activity: String,
    #[serde(default)]
    pub residency: Option<String>,
    #[serde(default)]
    pub turn: Option<String>,
    #[serde(default)]
    pub has_children: bool,
    #[serde(default)]
    pub mode: String,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub depth: u32,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkSurfaceSnapshot {
    pub session_id: String,
    pub generation: u64,
    pub revision: u64,
    #[serde(default)]
    pub initial: bool,
    #[serde(default)]
    pub jobs: Vec<JobSnapshot>,
    #[serde(default)]
    pub subagents: Vec<SubagentSnapshot>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptSnapshot {
    pub parent_session_id: String,
    pub child_session_id: String,
    pub generation: u64,
    pub revision: u64,
    pub mode: String,
    #[serde(default)]
    pub label: Option<String>,
    pub activity: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme: Option<String>,
    #[serde(default)]
    pub events: Vec<crate::dto::PresentationEvent>,
}

/// One live append to an already open child transcript. `events` are the
/// newly durable child Session events projected by the same product fold
/// (never a re-fold of the whole log); `activity`/`mode`/`label` carry the
/// current descendant catalog facts so the top bar stays honest after the
/// child settles. The Rust model applies only the suffix in place.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptUpdate {
    pub parent_session_id: String,
    pub child_session_id: String,
    pub generation: u64,
    pub revision: u64,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
    pub activity: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme: Option<String>,
    #[serde(default)]
    pub events: Vec<crate::dto::PresentationEvent>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkSurfaceError {
    pub operation: String,
    pub message: String,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub generation: Option<u64>,
    #[serde(default)]
    pub revision: Option<u64>,
}

/// one host `JobChunk` (dsh-jobs view.d.ts) as delivered in a
/// `job_output` batch. Field shapes mirror the official vocabulary.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobChunkDto {
    pub at: u64,
    pub text: String,
    #[serde(default)]
    pub channel: Option<String>,
    #[serde(default)]
    pub gap_before: bool,
}

/// A non-consuming read for one particular opening of a job detail.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct JobDetailOutput {
    pub session_id: String,
    pub generation: u64,
    pub job_id: String,
    pub row_key: String,
    pub request_id: String,
    pub from_total: u64,
    pub to_total: u64,
    #[serde(default)]
    pub earliest: u64,
    #[serde(default)]
    pub chunks: Vec<JobChunkDto>,
    #[serde(default)]
    pub lossy: bool,
    #[serde(default)]
    pub failed: bool,
}

/// terminal facts riding the settlement flush (`payload.settled`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobSettledDto {
    pub status: String,
    pub exit_code: Option<i64>,
    #[serde(default)]
    pub detail: Option<String>,
    pub cause: String,
    #[serde(default)]
    pub awaited: bool,
    #[serde(default)]
    pub started_at: Option<f64>,
    #[serde(default)]
    pub finished_at: Option<f64>,
}

/// one `job_output` control payload — a throttled batch of background-job
/// output the TS bridge read non-consumingly via `JobRegistry.readAt`. The
/// registry stays the sole authority (the offsets are read coordinates, not a
/// second job state); Rust only renders: collapsed summary row, expanded body
/// from the verbatim chunks (consecutive same-channel chunks stitched into
/// logical lines — the host appends raw producer bytes, so one line can
/// arrive split across chunks), terminal row from `settled`. The summary
/// "+N 行" counts the stitched logical lines actually rendered — derived
/// here, not sent over the wire (per-chunk counting inflated the
/// count for fragmented reads).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobOutputBatch {
    pub session_id: String,
    pub generation: u64,
    pub job_id: String,
    /// the job's ORIGINAL owning SessionId (`JobView.`), verbatim.
    /// Absent for unowned jobs and older fixtures; the execution model treats
    /// an owner different from the current session as inherited history (it
    /// never transfers parent job controls).
    #[serde(default)]
    pub job_owner: Option<String>,
    #[serde(default)]
    pub job_kind: String,
    #[serde(default)]
    pub job_label: String,
    #[serde(default)]
    pub chunks: Vec<JobChunkDto>,
    #[serde(default)]
    pub from_total: u64,
    #[serde(default)]
    pub to_total: u64,
    #[serde(default)]
    pub lossy: bool,
    #[serde(default)]
    pub channels: Vec<String>,
    #[serde(default)]
    pub coalesced: Option<u64>,
    /// True when the batch head was cut to keep the tail within the render
    /// cap (whole oldest chunks dropped; a single oversized chunk keeps its
    /// own tail and rides `gapBefore` on the sliced chunk).
    #[serde(default)]
    pub truncated_head: bool,
    #[serde(default)]
    pub spill_paths: Option<Vec<String>>,
    #[serde(default)]
    pub settled: Option<JobSettledDto>,
}

/// Grok `util::format_duration`（xai-grok-pager-render/src/util.rs:1-19）照
/// 抄：<10s 带一位小数，<60s 整秒，<1h 分+秒，其余时+分。
pub(crate) fn format_duration_ms(ms: i64) -> String {
    let total_secs = (ms.max(0) / 1000) as u64;
    if total_secs < 10 {
        return format!("{:.1}s", ms.max(0) as f64 / 1000.0);
    }
    if total_secs < 60 {
        return format!("{total_secs}s");
    }
    let mins = total_secs / 60;
    let secs = total_secs % 60;
    if mins < 60 {
        return format!("{mins}m{secs}s");
    }
    format!("{}h{}m", mins / 60, mins % 60)
}

pub fn parse_snapshot(payload: &JsonValue) -> Option<WorkSurfaceSnapshot> {
    serde_json::from_value(payload.clone()).ok()
}

pub fn parse_transcript(payload: &JsonValue) -> Option<TranscriptSnapshot> {
    serde_json::from_value(payload.clone()).ok()
}

pub fn parse_transcript_update(payload: &JsonValue) -> Option<TranscriptUpdate> {
    serde_json::from_value(payload.clone()).ok()
}

pub fn parse_error(payload: &JsonValue) -> Option<WorkSurfaceError> {
    serde_json::from_value(payload.clone()).ok()
}

/// parse a `job_output` control payload (real host JobChunk shapes ride
/// verbatim inside `chunks`).
pub fn parse_job_output(payload: &JsonValue) -> Option<JobOutputBatch> {
    let mut batch: JobOutputBatch = serde_json::from_value(payload.clone()).ok()?;
    batch.job_label = super::output::plain(&batch.job_label);
    if let Some(paths) = &mut batch.spill_paths {
        for path in paths {
            *path = super::output::plain(path);
        }
    }
    Some(batch)
}

/// one durable job identity fact, parsed from the host's
/// `JobRegisteredData` / `JobSettledData` payload (forwarded verbatim by the
/// TS fold). Registration carries the exact `toolCall.callId` (the invocation
/// identity) and `toolCall.rootCallId` (ownership lineage only — never a
/// substitute for the exact child identity), the producing `kind`/`label`,
/// `startedAt` and the ORIGINAL `owner` session. Settlement adds
/// `finishedAt`/`status`/`cause`/`producerReported`/`detail?`.
///
/// Presentation-only mirror: no DSH service/Context is modelled,
/// and `completed` is a producer outcome, not proof of exit code 0.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct JobFact {
    pub job_id: String,
    /// Durable seq of the `job/registered` append. This is the occurrence
    /// coordinate used to prove which call interval owns the job. Kept
    /// separate from `settled_seq`: a later settlement/update must never
    /// overwrite the registration proof.
    pub registered_seq: Option<u32>,
    /// Durable seq of the `job/settled` append. An update coordinate, never a
    /// substitute for `registered_seq` in a join proof.
    pub settled_seq: Option<u32>,
    pub owner: Option<String>,
    pub kind: String,
    pub label: String,
    pub started_at: Option<f64>,
    pub call_id: Option<String>,
    pub root_call_id: Option<String>,
    /// Terminal status (`completed`/`killed`/`failed`, or an unknown future
    /// value kept verbatim); absent until a `job/settled` fact arrives.
    pub status: Option<String>,
    /// Raw terminal facts retained for the detail surface. They are
    /// parsed faithfully but not yet rendered; they are not dead presentation
    /// state.
    pub cause: Option<String>,
    pub detail: Option<String>,
    pub producer_reported: Option<bool>,
    pub finished_at: Option<f64>,
}

impl JobFact {
    pub fn is_terminal(&self) -> bool {
        self.status.is_some()
    }

    /// Merge a registration/settlement payload into the durable fact without
    /// losing either coordinate or the other side's fields. Settlement repeats
    /// the registration fields; registration carries no terminal fields.
    pub fn merge_from(&mut self, other: JobFact) {
        if self.owner.is_none() {
            self.owner = other.owner;
        }
        if self.kind.is_empty() {
            self.kind = other.kind;
        }
        if self.label.is_empty() {
            self.label = other.label;
        }
        if self.started_at.is_none() {
            self.started_at = other.started_at;
        }
        if self.call_id.is_none() {
            self.call_id = other.call_id;
        }
        if self.root_call_id.is_none() {
            self.root_call_id = other.root_call_id;
        }
        if other.registered_seq.is_some() {
            self.registered_seq = other.registered_seq;
        }
        if other.settled_seq.is_some() {
            self.settled_seq = other.settled_seq;
        }
        if other.status.is_some() {
            self.status = other.status;
        }
        if other.cause.is_some() {
            self.cause = other.cause;
        }
        if other.detail.is_some() {
            self.detail = other.detail;
        }
        if other.producer_reported.is_some() {
            self.producer_reported = other.producer_reported;
        }
        if other.finished_at.is_some() {
            self.finished_at = other.finished_at;
        }
    }
}

fn json_string_field(payload: &JsonValue, key: &str) -> Option<String> {
    payload
        .get(key)
        .and_then(JsonValue::as_str)
        .filter(|value| !value.is_empty())
        .map(String::from)
}

fn json_f64_field(payload: &JsonValue, key: &str) -> Option<f64> {
    payload
        .get(key)
        .and_then(JsonValue::as_f64)
        .filter(|value| value.is_finite())
}

/// parse a durable `job/registered` (`settled = false`) or `job/settled`
/// (`settled = true`) payload. Malformed facts return `None` so the caller can
/// fall back to the generic retained event instead of dropping it; a
/// registration without `toolCall` is VALID (the execution exists, its call
/// relation is simply unknown).
pub fn parse_job_fact(payload: &JsonValue, settled: bool) -> Option<JobFact> {
    let job_id = json_string_field(payload, "jobId")?;
    let tool_call = payload.get("toolCall");
    let call_id = tool_call.and_then(|value| json_string_field(value, "callId"));
    let root_call_id = tool_call.and_then(|value| json_string_field(value, "rootCallId"));
    let mut fact = JobFact {
        job_id,
        owner: json_string_field(payload, "owner"),
        kind: json_string_field(payload, "kind").unwrap_or_default(),
        label: json_string_field(payload, "label")
            .map(|s| super::output::plain(&s))
            .unwrap_or_default(),
        started_at: json_f64_field(payload, "startedAt"),
        call_id,
        root_call_id,
        ..JobFact::default()
    };
    if settled {
        fact.status = json_string_field(payload, "status");
        fact.cause = json_string_field(payload, "cause");
        fact.detail = json_string_field(payload, "detail").map(|s| super::output::plain(&s));
        fact.producer_reported = payload.get("producerReported").and_then(JsonValue::as_bool);
        fact.finished_at = json_f64_field(payload, "finishedAt");
    }
    Some(fact)
}

pub fn is_turn_start(payload: &JsonValue) -> bool {
    // The current TS envelope keeps `turn/start` and `turn/end` under the
    // shared `turn` kind. Start carries `{ turn }`, while end carries a
    // `reason`; accept the explicit boundary when a newer presenter supplies
    // it and keep the current (0.1.5-rc.1) payload shape lossless.
    if payload.get("turn").is_some() && payload.get("reason").is_none() {
        return true;
    }
    ["boundary", "phase", "event", "type"]
        .iter()
        .filter_map(|key| payload.get(*key).and_then(JsonValue::as_str))
        .any(|value| matches!(value, "start" | "turn_start"))
}

/// Tracks the last accepted revision and the subagent IDs needed to admit a
/// child transcript. Timeline resets the fence when rebinding the session.
#[derive(Debug, Default)]
pub(crate) struct WorkSurfaceFence {
    revision: Option<u64>,
    subagent_ids: Vec<String>,
}

impl WorkSurfaceFence {
    pub(crate) fn accept(
        &mut self,
        snapshot: &WorkSurfaceSnapshot,
        session_id: &str,
        generation: u64,
    ) -> bool {
        if snapshot.session_id != session_id
            || snapshot.generation != generation
            || self
                .revision
                .is_some_and(|revision| revision >= snapshot.revision)
        {
            return false;
        }
        self.revision = Some(snapshot.revision);
        self.subagent_ids = snapshot
            .subagents
            .iter()
            .map(|agent| agent.id.clone())
            .collect();
        true
    }

    pub(crate) fn contains_subagent(&self, id: &str) -> bool {
        self.subagent_ids.iter().any(|agent_id| agent_id == id)
    }
}
