/**
 * dsh-build — SessionEvent → PresentationEvent fold.
 *
 * Fold-only mapping (the session log is the single source of
 * truth; the TUI keeps NO second authoritative message state). Every event in
 * the log is forwarded: known types map to a presentation kind, known-but-not
 * rendered meta types map to `session_meta`, and anything else keeps its
 * original event type — extension events are NEVER silently dropped (red
 * line 3; the DSH runtime forbids exhaustive assertNever on SessionEvent).
 *
 * The DSH envelope `surfaceOp` (present on the three surface kinds:
 * `user/message`, `assistant/message`, `tool/result`) is forwarded verbatim so
 * the Rust side can implement the `surfaceOp: replace` behavior
 * (marker + appended new version; never clear/reprint).
 */
import type { SessionEvent } from '@deepseek-ai/dsh-session';
import { diagnosticText, failureFacts, settlementFacts } from './runtime/model-diagnostics.js';
import { SIDE_CLOSED_RECORD, SHELL_EXIT_RECORD, type JsonValue, type PresentationEvent, type PresentationKind, type SurfaceOp } from './types.js';

export const TERMINAL_SUBMIT_COMMAND = '!shell';

/**
 * Known session event types → presentation kinds. Merge-extensible on the DSH
 * side. The `compaction/*` vocabulary is declared-merged into `SessionEventMap`
 * by the official `@deepseek-ai/dsh-compaction@0.1.5-rc.1` (start holds the
 * lock, summary carries the log-only shadow metadata, end releases the lock
 * with an optional error, prune records the shadow price right after the
 * surface replace); each maps to its own snake_case kind, following the
 * `llm_retry` precedent.
 */
const KIND_MAP: Readonly<Record<string, PresentationKind>> = {
  'user/message': 'user_message',
  'system/message': 'system_message',
  'developer/message': 'developer_message',
  'workspace/changes': 'workspace_changes',
  'deliverables/presented': 'session_meta',
  // Durable attempts must not enter the replaceable live-delta slot.
  'assistant/attempt': 'assistant_attempt',
  'assistant/message': 'assistant_message',
  'tool/call': 'tool_call',
  'tool/result': 'tool_result',
  // (timeline source/identity foundation): the host's durable job identity
  // records. `job/registered` carries the exact `jobId`, original `owner`,
  // producer `kind`/`label`, registration time and the creating
  // `toolCall: { callId, rootCallId }`; `job/settled` repeats those facts plus
  // the terminal status/cause/detail/producer acknowledgement. They are
  // log-only facts (never model output collection), so a dedicated kind keeps
  // them out of the generic fallback and lets the single Rust execution model
  // join a tool execution to its real jobs without text heuristics.
  'job/registered': 'job_registered',
  'job/settled': 'job_settled',
  'step/start': 'step',
  'step/end': 'step',
  'turn/start': 'turn',
  'turn/end': 'turn',
  'agent/inbox/spliced': 'session_meta',
  [SHELL_EXIT_RECORD]: 'session_meta',
  [SIDE_CLOSED_RECORD]: 'session_meta',
  'approval/asked': 'approval_request',
  // These IDs pair log records only. Live callbacks travel on the control channel.
  'approval/decided': 'approval_decided',
  // DSH-owned provider retry lifecycle: Rust only projects the
  // runtime state; it never implements retry/backoff policy.
  'llm/retry': 'llm_retry',
  'llm/retry-started': 'llm_retry_started',
  // Compaction lifecycle events: start holds the lock, summary is log-only
  // shadow metadata, end releases the lock with an optional error, prune
  // records the shadow price right after the surface replace. The vocabulary
  // is declared-merged into SessionEventMap by the installed host's
  // @deepseek-ai/dsh-compaction (0.1.5-rc.1); the plugin consumes the names
  // via the dsh-session known-event-types catalog and is NOT a direct
  // dependency of this package.
  'compaction/start': 'compaction_start',
  'compaction/summary': 'compaction_summary',
  'compaction/end': 'compaction_end',
  'compaction/prune': 'compaction_prune',
  // Known meta envelope events: the three the Rust fold must distinguish get
  // their own kind (request/header reason 'change' → dim meta row,
  // request/context → routing meta row, session/end-seed → compaction orphan
  // resolution); the rest share the session_meta bucket (generic no-op).
  'request/header': 'request_header',
  'request/context': 'request_context',
  'session/end-seed': 'session_end_seed',
  // todo/write is a whole-list durable projection. It remains a
  // fold-only event and is deliberately not rendered as a timeline row.
  'todo/write': 'todo_write',
  'approval/policy': 'session_meta',
  // DSH command trail (since rc.7): log-only durable events (never
  // conversation), same bucket as the other meta envelopes so a slash command
  // does not add two visible `unknownFallback` rows per execution.
  'command/run': 'session_meta',
  'command/done': 'session_meta',
  // Per-session policy projections appended at agent creation (verified: the
  // first three events of every fresh session) — meta, not conversation.
  'permission/preset': 'session_meta',
  'sandbox/mode': 'session_meta',
  // Host-facts: image-offload budget projection (declared-merged into
  // SessionEventMap by the host's compaction-image-offload, 0.2.0-rc.1).
  // Data `{ targets: [{ seq, imageIndexes }] }` — read-only fact the Rust
  // fold renders as a dim marker row; the offloaded blocks themselves are
  // marked on the projected user messages (`[Image N · 已卸载]`).
  'image/offload': 'image_offload',
};

/**
 * Defensive extraction of the envelope `sourceEventSeqs` (only surface kinds
 * carry it in the DSH union, so the base type does not expose it). Returns
 * undefined when absent or not a non-empty array of finite numbers.
 */
export function envelopeSourceEventSeqs(event: SessionEvent): number[] | undefined {
  const raw = (event as { sourceEventSeqs?: unknown }).sourceEventSeqs;
  if (raw === null || typeof raw !== 'object') return undefined;
  if (Array.isArray(raw) && raw.length > 0 && raw.every((n) => typeof n === 'number' && Number.isFinite(n))) {
    return raw;
  }
  return undefined;
}

/**
 * Defensive extraction of the envelope `surfaceOp` (only surface kinds carry
 * it in the DSH union, so the base type does not expose it). Returns undefined
 * when absent or not one of the two known shapes.
 *
 * 0.1.5-rc.1 renamed the replace keys `{ start, end }` → `{ startSeq, endSeq }`
 * (verified in the type at both tags); only the current names are read.
 */
export function envelopeSurfaceOp(event: SessionEvent): SurfaceOp | undefined {
  const raw = (event as { surfaceOp?: unknown }).surfaceOp;
  if (raw === 'append') return 'append';
  if (
    raw !== null &&
    typeof raw === 'object' &&
    (raw as { op?: unknown }).op === 'replace'
  ) {
    const { startSeq, endSeq } = raw as { startSeq?: unknown; endSeq?: unknown };
    if (typeof startSeq === 'number' && typeof endSeq === 'number') {
      return { op: 'replace', startSeq, endSeq };
    }
  }
  return undefined;
}

/** Read-only message projection: never stringify a message or a content block. */
function roleMessageText(data: JsonValue): string {
  if (data === null || typeof data !== 'object' || Array.isArray(data)) return '[message]';
  const message = data.message;
  if (message === null || typeof message !== 'object' || Array.isArray(message)) return '[message]';
  if (!Array.isArray(message.content)) return '[message]';
  return message.content.map((block) => {
    if (block === null || typeof block !== 'object' || Array.isArray(block)) return '[content]';
    if (block.type === 'text' && typeof block.text === 'string') return block.text;
    if (typeof block.type !== 'string') return '[content]';
    // Keep extensible block tags readable without exposing the nested payload.
    if (block.type.startsWith('tool-')) return '[tool]';
    return /^[a-z][a-z0-9-]*$/i.test(block.type) ? `[${block.type}]` : '[content]';
  }).join('');
}

/** Map every durable event; only dedicated role-message kinds derive text. */
export function toPresentationEvent(event: SessionEvent): PresentationEvent {
  // Preserve an extension event's original vocabulary in the presentation
  // kind so Rust's Generic node can title it `memory/recall`, not merely
  // `unknown`.
  const kind = event.type === 'command/run' && event.data.name === TERMINAL_SUBMIT_COMMAND
    ? 'shell_prompt'
    : KIND_MAP[event.type] ?? event.type;
  let payload = event.data as unknown as JsonValue;
  if ((event.type === 'assistant/attempt' || event.type === 'assistant/message') && event.data) {
    const { stream: _stream, ...fields } = event.data;
    payload = { ...fields, ...settlementFacts(event) } as unknown as JsonValue;
  } else if (event.type === 'turn/end' && event.data?.reason?.kind === 'error' && event.data.reason.error !== undefined) {
    payload = { turn: event.data.turn, reason: { kind: 'error', error: failureFacts(event.data.reason.error) } };
  } else if (kind === 'llm_retry' && payload && typeof payload === 'object' && !Array.isArray(payload)) {
    payload = { ...payload, failure: failureFacts(payload.failure) };
  } else if (kind === 'compaction_end' && payload && typeof payload === 'object' && !Array.isArray(payload)
    && typeof payload.error === 'string') {
    payload = { ...payload, error: diagnosticText(payload.error) };
  }
  if (kind === 'system_message' || kind === 'developer_message') {
    // Retain the complete source data beside the display text. This is a
    // presentation DTO, not a rewrite of the immutable Session Log.
    payload = { text: roleMessageText(payload), original: payload };
  }
  // `step/start` and `step/end` have the same DSH data shape. Preserve the
  // boundary in the presentation DTO so the shared model can rotate live
  // Assistant/Thinking identity between multiple steps in one turn.
  if (
    (event.type === 'step/start' || event.type === 'step/end') &&
    payload !== null &&
    typeof payload === 'object' &&
    !Array.isArray(payload)
  ) {
    // `boundary` goes first so a future upstream field of the same name keeps
    // its authority; the derived value only fills in what DSH does not send.
    payload = {
      boundary: event.type === 'step/start' ? 'start' : 'end',
      ...payload,
    };
  }
  const base: PresentationEvent = {
    seq: event.seq,
    kind,
    // DSH guarantees lossless-JSON data deep-frozen at append; the structural
    // cast is the contract boundary, not a runtime conversion.
    payload,
  };
  // Envelope `time` (Unix epoch ms, timeline): verbatim when the envelope
  // carries a finite number; absent otherwise (older logs may omit it).
  const time = event.time;
  if (typeof time === 'number' && Number.isFinite(time)) {
    base.time = time;
  }
  const surfaceOp = envelopeSurfaceOp(event);
  if (surfaceOp !== undefined) {
    base.surfaceOp = surfaceOp;
  }
  // Envelope `sourceEventSeqs` (surface events only): verbatim forwarding so
  // the Rust side can mark shadowed nodes from the authoritative seq set.
  const sourceEventSeqs = envelopeSourceEventSeqs(event);
  if (sourceEventSeqs !== undefined) {
    base.sourceEventSeqs = sourceEventSeqs;
  }
  return base;
}

/**
 * Replay-fold `session.snapshotEvents()` (immutable snapshot) into
 * initialEvents. Events are already seq-ordered by the log contiguity
 * contract; the sort is a defensive re-check only (the fold must never
 * reorder durable history).
 */
export function foldSessionEvents(events: readonly SessionEvent[]): PresentationEvent[] {
  const folded = events.map(toPresentationEvent);
  folded.sort((a, b) => a.seq - b.seq);
  return folded;
}
