/**
 * dsh-build — presentation projection for streaming text and thinking.
 *
 * The binding contract fixes `assistant_chunk` to REPLACE semantics: the Rust
 * TUI keeps a single latest-wins delta slot, so every chunk it receives must be
 * the CURRENT FULL TEXT of the live assistant block (crate contract §2:
 * "Incremental chunks MUST NOT be sent — coalescing would drop them").
 *
 * DSH 0.1.5 publishes assistant output on two seams instead of logging
 * `assistant/chunk` events:
 *
 * - **live** — the process-local bus event `agent/assistant-stream` carries
 *   `{ type: 'start' | 'chunk' | 'end' }` frames whose `chunk` is a token-sized
 *   `StreamChunk`. `projectAssistantStreamFrame` feeds those into the canonical
 *   `BlockAssembler` (`@deepseek-ai/dsh-llm` — the same algorithm the agent loop
 *   uses) and emits the assembled full-text projection as a `transient`
 *   `assistant_chunk` (no durable log seq).
 * - **durable** — an attempt that settles without a model message (failed /
 *   retried / cancelled) is appended as `assistant/attempt { turn, step,
 *   stream }`, a compact lossless record list. `expandAssistantStream` (also
 *   official `dsh-llm`) reconstructs the exact timed chunk sequence, which the
 *   same assembler turns back into the full-text projection — so a resumed
 *   session shows the attempt's text exactly as the old chunk run did.
 *
 * Since DSH `ContentBlockMap` carries `reasoning` blocks alongside `text`
 * (verified in dsh-llm at the pinned rev), the projection also carries the
 * current full reasoning text as `thinking` — the Rust side renders it as a
 * foldable Thinking node (default collapsed).
 *
 * Red-line discipline: this is a pure in-memory presentation projection. The
 * session log remains the single authoritative message state (nothing here is
 * persisted, and the plugin never rewrites the log); the projection exists
 * only to satisfy the Rust DTO contract (presentation domain, binding note §3).
 *
 * Payload shapes produced (Rust `dto.rs` contract):
 *   user_message      → { content: string, id?: string, source?: MessageSource }
 *                       `source` is the durable producer origin verbatim
 *                       (`kind: 'user'` = human submission; any other kind is
 *                       injected context/notice and never a human bubble).
 *   assistant_chunk   → { text: string, thinking?: string }  (full projection, replace semantics)
 *   assistant_message → { content: string, thinking?: string } (settles the committed frontier)
 *   turn/end          → event.data verbatim + `hasFinalAssistantText?: boolean`
 *                       for a complete turn, and `turnUsage?: TurnTokenUsage`
 *                       (official `deriveTurnTokenUsage` over this turn's
 *                       durable events; absent when it cannot be proven)
 *   tool_call         → { name, callId?, arguments?: string, view }
 *                       `arguments` is the model-produced raw JSON string
 *                       verbatim; the presenter view is a rendering DTO only.
 *   tool_result       → { name, callId?, view, error?: true, isError?: boolean,
 *                         reason?: string, rawContent?: ContentBlock[],
 *                         rawMeta?: JsonValue, errorName?: string, errorCode?: string }
 *                       `rawContent`/`rawMeta`/`isError` preserve the durable
 *                       result facts beside the presenter view; every field is
 *                       present only when the host sent it (no fabricated
 *                       exit code / duration / success).
 *   job_registered /
 *   job_settled       → event.data verbatim (durable job identity; the Rust
 *                       execution model joins by exact callId/jobId, never by
 *                       command text or output text).
 *   everything else   → event.data verbatim (fold-only)
 */
import { BlockAssembler, assistantStreamFirstTokenTime, expandAssistantStream } from '@deepseek-ai/dsh-llm';
import { deriveTurnTokenUsage } from '@deepseek-ai/dsh-token-meter/client';
import { turnChanges } from './runtime/turn-changes.js';
import { presentedFiles } from './runtime/deliverables.js';
import type { SessionEvent } from '@deepseek-ai/dsh-session';
import { t } from './i18n.js';
import { toPresentationEvent } from './event-fold.js';
import { classifyDisplayHint } from './display-classification.js';
import { validateShellEvent } from './shell.js';
import { ToolPresenter } from './tools.js';
import { RESYNC_CONTROL_SEQ } from './types.js';
import type { JsonValue, PresentationEvent } from './types.js';

/** Join the visible text of an LLM message content block array (text blocks only). */
export function textFromContentBlocks(content: unknown): string | null {
  if (!Array.isArray(content)) return null;
  const parts: string[] = [];
  for (const block of content) {
    if (
      block !== null &&
      typeof block === 'object' &&
      (block as { type?: unknown }).type === 'text' &&
      typeof (block as { text?: unknown }).text === 'string'
    ) {
      parts.push((block as { text: string }).text);
    }
  }
  return parts.length > 0 ? parts.join('') : null;
}

/** Join the reasoning text of an LLM message content block array. */
function thinkingFromContentBlocks(content: unknown): string | null {
  if (!Array.isArray(content)) return null;
  const parts: string[] = [];
  for (const block of content) {
    if (
      block !== null &&
      typeof block === 'object' &&
      (block as { type?: unknown }).type === 'reasoning' &&
      typeof (block as { text?: unknown }).text === 'string'
    ) {
      parts.push((block as { text: string }).text);
    }
  }
  return parts.length > 0 ? parts.join('') : null;
}

/** Extract `{ text, thinking }` from an LLM `Message`-shaped payload. */
function messageProjection(payload: unknown): { text: string | null; thinking: string | null } {
  if (payload === null || typeof payload !== 'object') return { text: null, thinking: null };
  const content = (payload as { content?: unknown }).content;
  return {
    text: textFromContentBlocks(content),
    thinking: thinkingFromContentBlocks(content),
  };
}

/** The attachment `name` of a content block, when it carries one. */
function contentAttachmentName(block: unknown): string | null {
  const attachment = (block as { attachment?: unknown }).attachment;
  if (attachment === null || typeof attachment !== 'object') return null;
  const name = (attachment as { name?: unknown }).name;
  return typeof name === 'string' && name.length > 0 ? name : null;
}

/** True when the content block is an `image` block. */
function isImageBlock(block: unknown): boolean {
  return (
    block !== null && typeof block === 'object' && (block as { type?: unknown }).type === 'image'
  );
}

/**
 * The attachment name of the `index`-th image block (depth-first — for the
 * flat content arrays the host projects this is plain block order, the same
 * scale as the `image/offload` `imageIndexes`). Null when absent or out of
 * range.
 */
function imageNameAt(content: unknown, index: number): string | null {
  if (!Array.isArray(content) || !Number.isInteger(index) || index < 0) return null;
  let count = 0;
  for (const block of content) {
    if (!isImageBlock(block)) continue;
    if (count === index) return contentAttachmentName(block);
    count += 1;
  }
  return null;
}

/**
 * visible text projection of a USER message content-block array.
 * Text blocks join verbatim; each `image` block renders as a one-per-message
 * numbered `[Image N]` marker so an image-carrying prompt stays visible in
 * the timeline (the committed user turn must not silently lose
 * its images; the durable bytes live in the DSH attachments store). Blocks
 * keep their order, e.g. `[Image 1]` + caption or caption + `[Image 2]`.
 * Host-facts: an offloaded image renders the offloaded marker
 * `[Image N · 已卸载 · <attachment.name>]` — the numbering still counts it
 * (the host's depth-first offload indexes count offloaded blocks too), and
 * the name comes from the block's own attachment ref (the only durable
 * identity the placeholder has; paths exist solely in wire text). Offload
 * state is read from EITHER source that can know it: the derived-shape block
 * flag (`offloaded: true`, what `deriveMessages()` produces — also the shape
 * of the `foldTurnCopyText` oracle) or the projector's offload state folded
 * from `image/offload` events (`offloadedIndexes` — the raw-event path,
 * MAJOR-1: raw `user/message` events never carry the flag). Returns
 * null when the payload has no visible content blocks.
 */
function userMessageTextFromContentBlocks(
  content: unknown,
  offloadedIndexes?: ReadonlySet<number>,
): string | null {
  if (!Array.isArray(content)) return null;
  const parts: string[] = [];
  let imageCount = 0;
  for (const block of content) {
    if (block === null || typeof block !== 'object') continue;
    const type = (block as { type?: unknown }).type;
    if (type === 'text' && typeof (block as { text?: unknown }).text === 'string') {
      parts.push((block as { text: string }).text);
    } else if (type === 'file') {
      parts.push(`[📎 ${contentAttachmentName(block) ?? t('timeline.file')}]`);
    } else if (type === 'image') {
      imageCount += 1;
      const offloaded =
        (block as { offloaded?: unknown }).offloaded === true ||
        (offloadedIndexes?.has(imageCount - 1) ?? false);
      if (offloaded) {
        const name = contentAttachmentName(block);
        parts.push(
          `[Image ${imageCount}${t('timeline.image_offloaded')}${name !== null ? ` · ${name}` : ''}]`,
        );
      } else {
        parts.push(`[Image ${imageCount}]`);
      }
    }
  }
  return parts.length > 0 ? parts.join('') : null;
}

/**
 * One defensive `image/offload` target: the offloaded event's seq and its
 * depth-first image indexes (real 0.2.0 data `{ targets: [{ seq,
 * imageIndexes }] }`; `seq` points at an existing `user/message` (or
 * `tool/result`) event).
 */
interface OffloadTarget {
  seq: number;
  imageIndexes: number[];
}

/**
 * Defensive extraction of an `image/offload` event's targets. Malformed
 * members degrade (dropped), never throw; null when the event is not an
 * image/offload or carries no usable target.
 */
function offloadTargetsOf(event: SessionEvent): OffloadTarget[] | null {
  if ((event.type as string) !== 'image/offload') return null;
  const data = event.data as { targets?: unknown } | null;
  if (data === null || typeof data !== 'object') return null;
  const raw = (data as { targets?: unknown }).targets;
  if (!Array.isArray(raw)) return null;
  const targets: OffloadTarget[] = [];
  for (const candidate of raw) {
    if (candidate === null || typeof candidate !== 'object') continue;
    const seq = (candidate as { seq?: unknown }).seq;
    const imageIndexes = (candidate as { imageIndexes?: unknown }).imageIndexes;
    if (typeof seq !== 'number' || !Number.isFinite(seq)) continue;
    if (!Array.isArray(imageIndexes)) continue;
    targets.push({
      seq,
      imageIndexes: imageIndexes.filter(
        (index): index is number => typeof index === 'number' && Number.isFinite(index),
      ),
    });
  }
  return targets.length > 0 ? targets : null;
}

interface ToolResultProjection {
  callId?: string;
  content: unknown;
  /** Presenter compatibility boolean (`true` iff explicit error; `false` otherwise). */
  isError: boolean;
  /**
   * Durable tri-state error evidence forwarded to Rust: explicit host boolean
   * `message.isError`, or `true` when reliable event-level `error` is present;
   * omitted (`undefined`) when absent so missing evidence never becomes `false`.
   */
  rawIsError?: boolean;
  meta?: JsonValue;
  /**
   * Host-facts: the EVENT-level `error` object — extraction keeps exactly
   * the three named string members `{ name, code, reason }` and drops every
   * other member (fail-closed: a future non-string or differently-named
   * member never leaks into the presentation payload). Real 0.2.0 shapes
   * (A-evidence, host-facts-c1 dumps): deny paths carry `{ name, code,
   * reason }` — `reason` is the raw user-facing detail the host explicitly
   * keeps out of the model-facing content; the synthetic failure paths
   * (TOOL_OUTCOME_UNKNOWN / TOOL_NOT_STARTED) and ordinary results carry NO
   * `reason` (the field is absent, never an empty string). Absent when the
   * event has no error.
   */
  error?: { name?: string; code?: string; reason?: string };
}

/**
 * Extract the ToolResultProjection from the real DSH event shape
 * (0.1.7-rc.2). The `tool/result` event carries a role-`'tool'`
 * `ToolResultMessage` (dsh-llm `message.d.ts:153`): `toolCallId` and
 * `isError?` sit TOP-LEVEL on the message, `content` is already the flat
 * result block array, and `message.source.callId` (dsh-llm
 * `message.d.ts:22`) mirrors the answered call. The failure identity may
 * additionally ride the EVENT-level `error?: { name, code, reason? }`, but
 * the host documents it as OPTIONAL even when `message.isError === true`
 * (dsh-session `types.d.ts:374`) — so `isError` is read from the message
 * first and only falls back to the event-level error. The synthetic
 * crash-recovery closers the host appends on resume (dsh-session
 * `repair.ts`) set ONLY `message.isError`, so the message field is the sole
 * reliable source for them. The presenter payload rides the EVENT-level
 * `meta?`. The pre-0.1.7 nested `{type:'tool-result'}` content block was
 * removed from the host's `ContentBlockMap` at 0.1.7-rc.2 and is not read.
 */
function toolResultProjection(payload: unknown): ToolResultProjection {
  if (payload === null || typeof payload !== 'object') {
    return { content: undefined, isError: false };
  }
  const data = payload as {
    message?: {
      source?: { callId?: unknown };
      toolCallId?: unknown;
      isError?: unknown;
      content?: unknown;
    };
    error?: unknown;
    meta?: unknown;
  };
  const message = data.message;
  const sourceCallId = message?.source?.callId;
  const callId =
    typeof sourceCallId === 'string'
      ? sourceCallId
      : typeof message?.toolCallId === 'string'
        ? message.toolCallId
        : undefined;
  const hasReliableError =
    data.error !== undefined && data.error !== null && data.error !== false;
  const rawIsError =
    typeof message?.isError === 'boolean'
      ? message.isError
      : hasReliableError
        ? true
        : undefined;
  const isError = rawIsError === true;
  // Host-facts: defensive extraction of `{ name, code, reason }` — string
  // fields only, so a future numeric/structured member never leaks into the
  // presentation payload. `reason` stays ABSENT unless the host sent a
  // non-empty string (acceptance criterion 1: never fabricate an empty one).
  let error: ToolResultProjection['error'] | undefined;
  if (data.error !== null && typeof data.error === 'object' && !Array.isArray(data.error)) {
    const raw = data.error as { name?: unknown; code?: unknown; reason?: unknown };
    error = {};
    if (typeof raw.name === 'string' && raw.name.length > 0) error.name = raw.name;
    if (typeof raw.code === 'string' && raw.code.length > 0) error.code = raw.code;
    if (typeof raw.reason === 'string' && raw.reason.length > 0) error.reason = raw.reason;
    if (error.name === undefined && error.code === undefined && error.reason === undefined) {
      error = undefined;
    }
  }
  const projection: ToolResultProjection = {
    callId,
    content: message?.content,
    isError,
    ...(rawIsError !== undefined ? { rawIsError } : {}),
    meta: data.meta as JsonValue | undefined,
  };
  // Key-absence discipline: `error` (and its `reason`) must be ABSENT, not
  // `undefined`-valued — consumers deep-compare the projection and the
  // acceptance contract says the field is absent when the host sent none.
  if (error !== undefined) projection.error = error;
  return projection;
}

/** One chunk projection: current full text + current full thinking. */
interface ChunkProjection {
  text: string | null;
  thinking: string | null;
}

const EMPTY_PROJECTION: ChunkProjection = { text: null, thinking: null };

/** Per-`turn:step` assembler with bounded memory (a runaway stream must not
 * grow the map forever). */
function assemblerFor(key: string, assemblers: Map<string, BlockAssembler>): BlockAssembler {
  let assembler = assemblers.get(key);
  if (assembler === undefined) {
    assembler = new BlockAssembler();
    assemblers.set(key, assembler);
    if (assemblers.size > 32) {
      const oldest = assemblers.keys().next().value as string | undefined;
      if (oldest !== undefined) assemblers.delete(oldest);
    }
  }
  return assembler;
}

/** Current full text/thinking projection of one assembler (nulls when empty). */
function projectionOf(assembler: BlockAssembler): ChunkProjection {
  const text: string[] = [];
  const thinking: string[] = [];
  for (const block of assembler.blocks()) {
    if (block.type === 'text') text.push(block.text);
    else if (block.type === 'reasoning') thinking.push(block.text);
  }
  return {
    text: text.length > 0 ? text.join('') : null,
    thinking: thinking.length > 0 ? thinking.join('') : null,
  };
}

/**
 * DSH 0.1.5 durable `assistant/attempt { turn, step, stream }` → the current
 * full projection of that attempt. `expandAssistantStream` is the official
 * validating reader for the compact record list; every reconstructed chunk is
 * fed through the same `BlockAssembler` the live path uses, so a replayed
 * attempt renders exactly like the chunk run it replaced. Returns nulls when
 * the payload is not an attempt record or on any read/assembly error (the
 * generic presentation stays the fallback; nothing is ever dropped).
 */
function assembleAttemptStream(payload: unknown, assemblers: Map<string, BlockAssembler>): ChunkProjection {
  if (payload === null || typeof payload !== 'object') {
    return EMPTY_PROJECTION;
  }
  const { turn, step, stream } = payload as { turn?: unknown; step?: unknown; stream?: unknown };
  if (typeof turn !== 'number' || typeof step !== 'number' || !Array.isArray(stream)) {
    return EMPTY_PROJECTION;
  }
  try {
    // A durable attempt record carries that attempt's COMPLETE lossless stream:
    // the host appends `stream: live.stream` — the very same stream a successful
    // `assistant/message` embeds (dsh-agent-loop, 0.1.5). The live bus frames for
    // this `${turn}:${step}` already pushed those identical deltas into this map,
    // so fold into a FRESH assembler: the durable record REPLACES the live
    // projection instead of doubling its text, and two settled attempts on one
    // step (retry / stream error) never concatenate. Live and replay therefore
    // agree — the success path is released by `releaseAssemblers` instead.
    const key = `${turn}:${step}`;
    assemblers.delete(key);
    const assembler = assemblerFor(key, assemblers);
    for (const { chunk } of expandAssistantStream(stream as Parameters<typeof expandAssistantStream>[0])) {
      assembler.push(chunk);
    }
    return projectionOf(assembler);
  } catch {
    return EMPTY_PROJECTION;
  }
}

/**
 * manual-shell projection intercept. The plugin persists
 * ONLY one atomic official `user/message` carrier per settled execution
 * identified by its `meta['dsh-build/shell']` record —
 * NOT by a callId namespace, because there is no fabricated tool-call any
 * more. This derives the `dsh-build/shell` presentation DTO from the carrier
 * so the Rust TUI's Shell-block presenter receives the same data it saw
 * before. Returns `null` when the event is not a manual-shell carrier, or
 * when it is malformed — the caller then presents `base`, the generic
 * presentation, and never silently drops the event.
 *
 * The superseded carriers (the plugin-custom `dsh-build/shell` event, then the
 * official `tool/call` + `tool/result` pair with a `shell-<uuid>`
 * callId) are NOT read: — no backwards
 * compatibility, old data included. A session log written by those builds
 * simply renders its shell entries as ordinary tool/user events.
 */
function projectShellRecord(
  data: unknown,
  seq: number,
  base: PresentationEvent,
): PresentationEvent | null {
  if (data === null || typeof data !== 'object') return null;
  const record = data as { meta?: Record<string, unknown> };
  const metaRecord = record.meta?.['dsh-build/shell'];
  if (metaRecord === null || typeof metaRecord !== 'object' || Array.isArray(metaRecord)) {
    return null;
  }
  const validated = validateShellEvent({ ...(metaRecord as Record<string, unknown>), seq });
  if (validated === null) return null;
  return { ...base, kind: 'dsh-build/shell', payload: validated as unknown as JsonValue };
}

function projectShellEvent(event: SessionEvent, base: PresentationEvent): PresentationEvent | null {
  if (base.kind !== 'user_message') return null;
  return projectShellRecord(event.data, event.seq, base);
}

/**
 * The settled carrier enters the log first as an official
 * `agent/inbox/spliced` insert (one message per TUI-produced splice). Project
 * it to the same `dsh-build/shell` DTO as the later delivered `user/message`;
 * both carry the same `executionId`, so the Rust Shell presenter's existing
 * latest-wins update keeps a single node and advances its seq to the delivered
 * event (which makes compaction shadowing work without a second state).
 */
function projectInboxShellEvent(event: SessionEvent, base: PresentationEvent): PresentationEvent | null {
  if (event.type !== 'agent/inbox/spliced') return null;
  const data = event.data;
  if (data === null || typeof data !== 'object') return null;
  const inserted = (data as { inserted?: unknown }).inserted;
  if (!Array.isArray(inserted)) return null;
  for (const message of inserted) {
    const shell = projectShellRecord(message, event.seq, base);
    if (shell !== null) return shell;
  }
  return null;
}

/** RC2 keeps the last finalized message for each step. A retry clears that
 * step only. Later tool calls cannot change an earlier step's answer. */
function finalAssistantText(events: readonly SessionEvent[], turn: number): boolean {
  const seen = new Set<number>();
  for (let i = events.length - 1; i >= 0; i--) {
    const item = events[i];
    if (!item) continue;
    const kind: string = item.type; // llm/retry comes from an optional host extension.
    if (kind !== 'assistant/message' && kind !== 'llm/retry') continue;
    const data: unknown = item.data;
    if (!data || typeof data !== 'object' || !('turn' in data) || data.turn !== turn
      || !('step' in data) || typeof data.step !== 'number' || !Number.isSafeInteger(data.step)
      || seen.has(data.step) || (item.type === 'assistant/message' && item.surfaceOp !== 'append')) continue;
    seen.add(data.step);
    if (item.type === 'assistant/message' && Array.isArray(item.data.message?.content)
      && item.data.message.content.some(block => block?.type === 'text'
        && typeof block.text === 'string' && block.text.trim() !== '')) return true;
  }
  return false;
}

/**
 * Per-turn decode duration (ms) and output token count derived strictly from
 * this turn's durable Session Log events using the official `dsh-session-stats`
 * / `assistantStreamFirstTokenTime` definition:
 * - outer `turn/start` and `turn/end` must carry the same finite turn number;
 *   any step or assistant event referencing another turn invalidates the turn;
 * - each `step/start` opens `{ turn, step, firstTokenTime: null }`;
 * - `assistant/attempt` captures the first token timestamp if not yet set;
 * - the first `assistant/message` matching the open `(turn, step)` settles that
 *   step's decode window `max(0, event.time - firstTokenTime)` together with
 *   its finite non-negative `usage.outputTokens` and immediately closes the
 *   open step (`openStep = null`) so a duplicate message cannot double-count;
 * - `step/end` closes the matching open step.
 * Returns `undefined` unless both `decodeMs > 0` and `decodeTokens > 0` — never
 * falls back to total turn wall-clock elapsed time or another turn's numbers.
 */
function deriveTurnDecodeStats(
  events: readonly SessionEvent[],
): { decodeMs: number; decodeTokens: number } | undefined {
  if (events.length < 2) return undefined;
  const first = events[0];
  const last = events[events.length - 1];
  if (first?.type !== 'turn/start' || last?.type !== 'turn/end') return undefined;
  const startTurn = (first.data as { turn?: unknown } | null)?.turn;
  const endTurn = (last.data as { turn?: unknown } | null)?.turn;
  if (
    typeof startTurn !== 'number' ||
    !Number.isFinite(startTurn) ||
    typeof endTurn !== 'number' ||
    !Number.isFinite(endTurn) ||
    startTurn !== endTurn
  ) {
    return undefined;
  }
  const expectedTurn = startTurn;

  let openStep: { turn: number; step: number; firstTokenTime: number | null } | null = null;
  let decodeMs = 0;
  let decodeTokens = 0;

  for (const event of events) {
    const data = event.data as Record<string, unknown> | null;
    if (data === null || typeof data !== 'object') continue;

    if (event.type === 'step/start') {
      const turn = data.turn;
      const step = data.step;
      if (typeof turn === 'number' && Number.isFinite(turn) && turn !== expectedTurn) {
        return undefined;
      }
      if (typeof turn === 'number' && typeof step === 'number') {
        openStep = { turn, step, firstTokenTime: null };
      }
      continue;
    }

    if (event.type === 'step/end') {
      if (typeof data.turn === 'number' && Number.isFinite(data.turn) && data.turn !== expectedTurn) {
        return undefined;
      }
      if (openStep !== null && data.turn === openStep.turn && data.step === openStep.step) {
        openStep = null;
      }
      continue;
    }

    if (event.type === 'assistant/attempt') {
      if (typeof data.turn === 'number' && Number.isFinite(data.turn) && data.turn !== expectedTurn) {
        return undefined;
      }
      if (
        openStep !== null &&
        openStep.firstTokenTime === null &&
        data.turn === openStep.turn &&
        data.step === openStep.step &&
        Array.isArray(data.stream)
      ) {
        const ft = assistantStreamFirstTokenTime(
          data.stream as Parameters<typeof assistantStreamFirstTokenTime>[0],
        );
        if (typeof ft === 'number' && Number.isFinite(ft)) {
          openStep.firstTokenTime = ft;
        }
      }
      continue;
    }

    if (event.type === 'assistant/message') {
      if (typeof data.turn === 'number' && Number.isFinite(data.turn) && data.turn !== expectedTurn) {
        return undefined;
      }
      if (openStep === null || data.turn !== openStep.turn || data.step !== openStep.step) {
        continue;
      }
      let firstToken = openStep.firstTokenTime;
      openStep = null;
      if (firstToken === null && Array.isArray(data.stream)) {
        const ft = assistantStreamFirstTokenTime(
          data.stream as Parameters<typeof assistantStreamFirstTokenTime>[0],
        );
        if (typeof ft === 'number' && Number.isFinite(ft)) {
          firstToken = ft;
        }
      }
      const usageObj = data.usage as { outputTokens?: unknown } | null | undefined;
      const outputTokens = usageObj?.outputTokens;
      if (
        firstToken !== null &&
        typeof event.time === 'number' &&
        Number.isFinite(event.time) &&
        typeof outputTokens === 'number' &&
        Number.isFinite(outputTokens) &&
        outputTokens >= 0
      ) {
        decodeMs += Math.max(0, event.time - firstToken);
        decodeTokens += outputTokens;
      }
      continue;
    }
  }

  if (decodeMs > 0 && decodeTokens > 0) {
    return { decodeMs: Math.round(decodeMs), decodeTokens: Math.round(decodeTokens) };
  }
  return undefined;
}

/**
 * One presentation projector per plugin instance. Stateful (per-block
 * assemblers) — create once, use for both the initial replay fold and the live
 * firehose (events arrive in seq order, so the projection is order-correct).
 *
 * 构造时可携带会话呈现地址 —— 折叠/投影出口（`project`、
 * `projectAssistantStreamFrame`、image/offload 的延迟更新）给每个产出事件
 * 盖章（幂等；未传址 = 旧行为，事件无址走两侧缺省语义）。projector 的寿命
 * 是一次 enterChat 绑定（一个会话），构造即绑定其 `session.id`。
 */
export class PresentationProjector {
  private readonly assemblers = new Map<string, BlockAssembler>();

  constructor(private readonly sessionAddress?: string, private readonly session?: object) {}

  /** 出口盖章（幂等 —— 已带址不覆盖，单一事实）。 */
  private stamp(event: PresentationEvent): PresentationEvent {
    if (this.sessionAddress === undefined || event.sessionId !== undefined) return event;
    return { ...event, sessionId: this.sessionAddress };
  }

  /**
   * Host-facts (MAJOR-1 fix): image-offload state folded from
   * `image/offload` events — target event seq → offloaded depth-first image
   * indexes. Raw `user/message` events never carry `offloaded` (that flag
   * exists only in the host's `deriveMessages()` projection), so the
   * placeholder marks are derived HERE from the offload record + the
   * original event, purely as a read-only presentation update (the log is
   * never rewritten).
   */
  private readonly offloadedImages = new Map<number, Set<number>>();

  /**
   * Content-block arrays of already-projected image-bearing user messages,
   * by seq (references into the authoritative log — no copies). The offload
   * handler needs the original attachment names and the plain-text
   * projection source for its late updates; only image-bearing messages are
   * retained (they are the only possible targets).
   */
  private readonly imageUserContent = new Map<number, unknown[]>();

  /**
   * The offload marks each emitted user-message projection already carried,
   * by seq. The offload handler queues a late update only when a target was
   * emitted WITHOUT the marks it now carries — which is exactly the live
   * path (single-pass); in a pre-seeded replay fold the marks were inline,
   * so no duplicate update is queued.
   */
  private readonly emittedOffloadMarks = new Map<number, Set<number>>();

  /**
   * Deferred `user_message_update` control events queued by an offload that
   * landed after its target user message was already projected (live path).
   * The lifecycle drains them right after the triggering event's projection;
   * `fold()` never queues (marks are pre-seeded and applied inline).
   */
  private readonly deferredUpdates: PresentationEvent[] = [];

  /**
   * The turn:step of the open live attempt (DSH 0.1.5
   * `agent/assistant-stream`). `start` opens it, `chunk` re-projects its full
   * text, `end` closes it. Null until a `start` frame arrives.
   */
  private liveAttemptKey: string | null = null;

  /**
   * Pre-seed the offload state from a seq-ordered event list BEFORE folding
   * it, so user-message projections are born with their final marks (cold
   * replay: the bubble never flickers unmarked). `fold()` calls this; custom
   * fold loops (`foldTurnCopyText`) must too, or their user text loses the
   * offload marks.
   */
  seedImageOffloads(events: readonly SessionEvent[]): void {
    for (const event of events) {
      const targets = offloadTargetsOf(event);
      if (targets === null) continue;
      this.mergeOffloadTargets(targets);
    }
  }

  private mergeOffloadTargets(targets: readonly OffloadTarget[]): void {
    for (const { seq, imageIndexes } of targets) {
      let indexes = this.offloadedImages.get(seq);
      if (indexes === undefined) {
        indexes = new Set<number>();
        this.offloadedImages.set(seq, indexes);
      }
      for (const index of imageIndexes) indexes.add(index);
    }
  }

  /**
   * Take the deferred user-message updates queued by `image/offload`
   * projections (live path; empty after a `fold()`). Pushed to Rust verbatim
   * — control events, so they never touch the durable seq chain.
   */
  drainDeferredUserUpdates(): PresentationEvent[] {
    if (this.deferredUpdates.length === 0) return [];
    return this.deferredUpdates.splice(0);
  }

  /**
   * Host-facts (MAJOR-1 fix): project one `image/offload` event.
   * Forwards the event (Rust renders the dim marker row) with the derived
   * `resolved` attachment-name annotation; applies the read-only state
   * update to affected user messages — an already-emitted target gets a
   * deferred `user_message_update` control carrying the re-projected marked
   * text, so live settles on the same projection a pre-seeded replay fold
   * produces inline.
   */
  private projectImageOffload(event: SessionEvent): PresentationEvent {
    const base = toPresentationEvent(event);
    const targets = offloadTargetsOf(event);
    if (targets === null) return base;
    this.mergeOffloadTargets(targets);
    const resolved: JsonValue[] = [];
    for (const { seq, imageIndexes } of targets) {
      const content = this.imageUserContent.get(seq);
      // Names come from the original image blocks themselves (read-only);
      // indexes without a matching block resolve to nothing.
      const names = imageIndexes
        .map((index) => imageNameAt(content, index))
        .filter((name): name is string => name !== null);
      if (names.length > 0) resolved.push({ seq, names });
      const emitted = this.emittedOffloadMarks.get(seq);
      const alreadyShown =
        emitted !== undefined && imageIndexes.every((index) => emitted.has(index));
      if (alreadyShown || content === undefined) continue;
      const marks = this.offloadedImages.get(seq);
      const text = userMessageTextFromContentBlocks(content, marks);
      if (text === null) continue;
      this.emittedOffloadMarks.set(seq, new Set(marks));
      this.deferredUpdates.push(
        this.stamp({
          seq: RESYNC_CONTROL_SEQ,
          kind: 'user_message_update',
          payload: { content: text, seq },
          control: true,
        }),
      );
    }
    // DSH data is deep-frozen — the derived annotation rides a shallow copy,
    // never a mutation of the authoritative payload (same discipline as the
    // `step` boundary injection in event-fold.ts).
    if (resolved.length > 0) {
      return {
        ...base,
        payload: { ...(base.payload as object), resolved } as JsonValue,
      };
    }
    return base;
  }

  /**
   * Project one `agent/assistant-stream` frame (DSH 0.1.5 process-live
   * publication) into a `transient` `assistant_chunk` with the full-text
   * replace semantics the Rust delta slot expects. `start` opens (and resets)
   * the live block, `end` renders nothing (the durable settlement that precedes
   * it releases the block). `seq` is supplied by the caller — a transient
   * projection has no log seq of its own; the plugin passes the current durable
   * watermark as a render-ordering hint.
   */
  projectAssistantStreamFrame(frame: unknown, seq: number): PresentationEvent | null {
    const projected = this.projectAssistantStreamFrameUnstamped(frame, seq);
    return projected === null ? null : this.stamp(projected);
  }

  private projectAssistantStreamFrameUnstamped(frame: unknown, seq: number): PresentationEvent | null {
    if (frame === null || typeof frame !== 'object') return null;
    const typed = frame as { type?: unknown; turn?: unknown; step?: unknown; chunk?: unknown };
    if (typed.type === 'start') {
      if (typeof typed.turn === 'number' && typeof typed.step === 'number') {
        this.liveAttemptKey = `${typed.turn}:${typed.step}`;
        // A new attempt replaces the previous live projection.
        this.assemblers.delete(this.liveAttemptKey);
      }
      return null;
    }
    if (typed.type === 'end') {
      // The attempt is closed. Drop the live pointer so a later bare `chunk`
      // (no new `start`) can never append to a settled attempt: an abandoned
      // live projection must not outlive its attempt, or the screen would show
      // text the log cannot reproduce. The durable settlement (`assistant/message`
      // / `assistant/attempt`) always precedes this frame, so nothing is lost.
      this.liveAttemptKey = null;
      return null;
    }
    if (typed.type !== 'chunk' || this.liveAttemptKey === null) return null;
    if (typed.chunk === null || typeof typed.chunk !== 'object') return null;
    try {
      const assembler = assemblerFor(this.liveAttemptKey, this.assemblers);
      assembler.push(typed.chunk as Parameters<BlockAssembler['push']>[0]);
      const { text, thinking } = projectionOf(assembler);
      if (text === null && thinking === null) return null;
      const payload: JsonValue = {};
      if (text !== null) payload.text = text;
      if (thinking !== null) payload.thinking = thinking;
      return { seq, kind: 'assistant_chunk', payload, transient: true };
    } catch {
      return null;
    }
  }

  /**
   * Map one durable session event to its presentation event (projected).
   * When a `ToolPresenter` is supplied (chat phase), `tool/call` and
   * `tool/result` payloads are enriched with the DSH `presentCall` /
   * `presentResult` view DTO (generic fallback guaranteed).
   */
  /**
   * public 出口 —— 盖当前会话址后返回（见类注释）。投影
   * 本体在 {@link projectUnstamped}。
   */
  project(event: SessionEvent, tools?: ToolPresenter): PresentationEvent {
    return this.stamp(this.projectUnstamped(event, tools));
  }

  /**
   * The durable events of the turn currently being folded, from its
   * `turn/start` through `turn/end`. This is an ephemeral fold input, not a
   * second message store: it exists only so the official
   * `deriveTurnTokenUsage` can prove the turn's exact provider-reported total
   * from the same Session Log events the rest of this projector consumes. It is
   * cleared on every turn boundary and never persisted or exposed.
   */
  private turnEvents: SessionEvent[] = [];
  private readonly changeTargets = new Map<number, { targetSeq: number; files: ReturnType<typeof presentedFiles> }>();

  /**
   * Attach the official per-turn usage aggregate to a `turn/end` presentation
   * event (`payload.turnUsage`, the Rust DTO field). The base fold returns
   * `undefined` whenever the turn's attempt lifecycle is incomplete, a bucket
   * is unsafe, or the provider omitted a cache bucket that the exact total
   * needs; this method then adds nothing — the TUI omits the total instead of
   * inventing one. Replay and live both pass through here because `fold()`
   * and the live firehose call the same `project()`.
   */
  private attachTurnDetails(
    event: SessionEvent,
    projected: PresentationEvent,
  ): PresentationEvent {
    if (event.type === 'workspace/changes') {
      const { turn } = event.data;
      const target = this.changeTargets.get(turn);
      if (target && event.seq > target.targetSeq) {
        const changes = turnChanges(this.session, [event], turn, target.files);
        if (!changes) return projected;
        this.changeTargets.delete(turn);
        return { ...projected, payload: { turn, targetSeq: target.targetSeq, changes } };
      }
      const start = this.turnEvents[0];
      if (start?.type !== 'turn/start' || start.data.turn !== turn) return projected;
    }
    if (event.type === 'turn/start') {
      this.turnEvents = [event];
      return projected;
    }
    if (this.turnEvents.length === 0) {
      // The turn start lies outside this fold window (for example a snapshot
      // that begins mid-turn). The lifecycle cannot be proven, so no aggregate.
      return projected;
    }
    this.turnEvents.push(event);
    if (event.type !== 'turn/end') return projected;
    // The host guarantees the durable attempt shapes, but the projector must
    // stay defensive: a malformed extension event must not take down the live
    // firehose. No aggregate is the honest result in that case.
    let usage;
    try {
      usage = deriveTurnTokenUsage(this.turnEvents);
    } catch {
      usage = undefined;
    }
    let decode;
    try {
      decode = deriveTurnDecodeStats(this.turnEvents);
    } catch {
      decode = undefined;
    }
    const payload = projected.payload;
    const events = this.turnEvents;
    this.turnEvents = [];
    if (payload === null || typeof payload !== 'object' || Array.isArray(payload)) {
      return projected;
    }
    const files = typeof payload.turn === 'number' ? presentedFiles(events, payload.turn) : [];
    const changes = typeof payload.turn === 'number' ? turnChanges(this.session, events, payload.turn, files) : undefined;
    if (this.session && !changes && typeof payload.turn === 'number') {
      this.changeTargets.set(payload.turn, { targetSeq: event.seq, files });
    }
    const start = events[0];
    const hasFinalAssistantText = start?.type === 'turn/start' && typeof payload.turn === 'number'
      && start.data.turn === payload.turn && event.data.reason?.kind
      ? finalAssistantText(events, payload.turn) : undefined;
    if (hasFinalAssistantText === undefined && usage === undefined && decode === undefined && files.length === 0 && !changes) return projected;
    return {
      ...projected,
      payload: {
        ...payload,
        ...(hasFinalAssistantText === undefined ? {} : { hasFinalAssistantText }),
        ...(usage === undefined ? {} : { turnUsage: usage as unknown as JsonValue }),
        ...(decode === undefined
          ? {}
          : { turnDecodeMs: decode.decodeMs, turnDecodeTokens: decode.decodeTokens }),
        ...(files.length === 0 ? {} : { deliverables: files }),
        ...(changes ? { changes } : {}),
      },
    };
  }

  private projectUnstamped(event: SessionEvent, tools?: ToolPresenter): PresentationEvent {
    const projected = this.attachTurnDetails(event, this.projectPayload(event, tools));
    // The manual-shell carrier is a dedicated execution surface, not a
    // generic message; its own node semantics must never be reclassified.
    if (projected.kind === 'dsh-build/shell'
      || projected.kind === 'image_offload'
      || (event.type as string) === 'deliverables/presented') {
      return projected;
    }
    // classify ONCE per projected event from public structured facts.
    // Replay, live and resync all pass through here, so old/new paths agree.
    const display = classifyDisplayHint(event, projected);
    return display === undefined ? projected : { ...projected, display };
  }

  private projectPayload(event: SessionEvent, tools?: ToolPresenter): PresentationEvent {
    const base = toPresentationEvent(event);
    // manual shell: intercept the atomic official `user/message`
    // carrier identified by `meta['dsh-build/shell']` and present the structured
    // `dsh-build/shell` DTO instead of an ordinary user bubble. The superseded
    // `tool/call` + `tool/result` (`shell-` callId) carrier is no longer read
    // (no backwards compatibility, old data included).
    const shell = projectShellEvent(event, base) ?? projectInboxShellEvent(event, base);
    if (shell !== null) return shell;
    // Host-facts (MAJOR-1 fix): the offload record applies the
    // read-only placeholder update to its target user messages and may queue
    // a deferred live update — handled before the generic switch.
    if (base.kind === 'image_offload') return this.projectImageOffload(event);
    switch (base.kind) {
      case 'user_message': {
        // user messages carry image blocks when submitted with
        // composer image chips — project them as visible `[Image N]`
        // markers in block order (text-only messages keep the old path).
        const data = event.data as { id?: unknown; content?: unknown; source?: unknown };
        const content = data?.content;
        // Offload bookkeeping: retain image-bearing content (offload targets
        // are resolved against it later) and record what this projection
        // showed, so a later `image/offload` knows whether a deferred update
        // is needed (live path; a pre-seeded fold already shows the marks).
        if (Array.isArray(content) && content.some((block) => isImageBlock(block))) {
          this.imageUserContent.set(event.seq, content as unknown[]);
          const marks = this.offloadedImages.get(event.seq);
          if (marks !== undefined) this.emittedOffloadMarks.set(event.seq, new Set(marks));
        }
        const text = userMessageTextFromContentBlocks(
          content,
          this.offloadedImages.get(event.seq),
        );
        if (text !== null) {
          const payload: JsonValue = { content: text };
          // retain the complete original message data (id/role/content
          // blocks/source) beside the flattened display text so Debug can
          // inspect raw blocks without a second message store. Additive field:
          // old Rust ignores it; the Session Log remains authoritative.
          payload.raw = event.data as unknown as JsonValue;
          // correlates a persisted non-waking Shell notice by the actual
          // createUserMessage id. Keep that stable identity when flattening
          // content blocks; Rust suppresses only the exact matching bubble.
          if (typeof data.id === 'string' && data.id.length > 0) payload.id = data.id;
          // preserve the durable producer origin so presentation can tell
          // a human submission (`kind: 'user'`) from injected context, a
          // notice, an instruction snapshot or a plugin message. Never infer
          // the origin from the message text.
          if (data.source !== null && typeof data.source === 'object' && !Array.isArray(data.source)) {
            payload.source = data.source as JsonValue;
          }
          return { ...base, payload };
        }
        return base;
      }
      case 'assistant_chunk': {
        // Durable path only: `assistant/attempt` (0.1.5). The live path is
        // `projectAssistantStreamFrame` — it never routes through `project()`.
        const { text, thinking } = assembleAttemptStream(event.data, this.assemblers);
        if (text !== null || thinking !== null) {
          const payload: JsonValue = {};
          if (text !== null) payload.text = text;
          if (thinking !== null) payload.thinking = thinking;
          return { ...base, payload };
        }
        return base;
      }
      case 'assistant_message': {
        // Settle the committed frontier with the authoritative final text.
        // DSH nests the assembled message: `{ turn, step, message: { content },
        // usage? }` — read the nested content first, fall back to a bare
        // Message-shaped payload (defensive; the Rust contract accepts both).
        const payload = event.data as {
          message?: { content?: unknown };
          // DSH guarantees lossless-JSON `data`; these ride through verbatim.
          usage?: JsonValue;
          interrupted?: JsonValue;
        };
        const nested = messageProjection(payload?.message);
        const fallback = messageProjection(event.data);
        const text = nested.text ?? fallback.text;
        const thinking = nested.thinking ?? fallback.thinking;
        if (text !== null || thinking !== null) {
          this.releaseAssemblers(event.data);
          const out: JsonValue = {};
          if (text !== null) out.content = text;
          if (thinking !== null) out.thinking = thinking;
          // preserve the official per-step metadata fields the Rust
          // single fold renders (`usage?: TokenUsage`, `interrupted?: true`).
          // The projected payload replaces `data` wholesale, so without this
          // forward the Assistant metadata row is dead code.
          if (payload.usage !== undefined) out.usage = payload.usage;
          if (payload.interrupted !== undefined) out.interrupted = payload.interrupted;
          return { ...base, payload: out };
        }
        return base;
      }
      case 'tool_call': {
        if (!tools && (event.data as { name?: unknown })?.name === 'apply_patch') {
          tools = new ToolPresenter(undefined, undefined);
        }
        if (tools !== undefined) {
          const data = event.data as {
            name?: unknown;
            callId?: unknown;
            arguments?: unknown;
            turn?: unknown;
            step?: unknown;
          };
          const name = typeof data.name === 'string' ? data.name : 'tool';
          const callId = typeof data.callId === 'string' ? data.callId : undefined;
          const argsRaw = typeof data.arguments === 'string' ? data.arguments : undefined;
          const payload: Record<string, JsonValue> = {
            name,
            view: tools.presentCall(name, callId, argsRaw),
          };
          if (callId !== undefined) payload.callId = callId;
          // the presenter view is a rendering DTO; the complete raw
          // arguments string is the durable detail source and must survive the
          // projection verbatim (never reconstructed from a truncated title).
          if (argsRaw !== undefined) payload.arguments = argsRaw;
          if (typeof data.turn === 'number') payload.turn = data.turn;
          if (typeof data.step === 'number') payload.step = data.step;
          return {
            ...base,
            payload: payload as unknown as JsonValue,
          };
        }
        return base;
      }
      case 'tool_result': {
        if (tools !== undefined) {
          const data = event.data as {
            callId?: unknown;
            turn?: unknown;
            step?: unknown;
            message?: { source?: { callId?: unknown } };
          };
          const extracted = toolResultProjection(event.data);
          const { callId: resultCallId, rawIsError, ...result } = extracted;
          const callId =
            typeof data.callId === 'string'
              ? data.callId
              : typeof data.message?.source?.callId === 'string'
                ? data.message.source.callId
                : resultCallId;
          // `tool/result` has no name in the DSH event contract. Resolve it
          // from the earlier call before presentResult consumes that record.
          const name = tools.nameForCall(callId);
          const payload: Record<string, JsonValue> = {
            name,
            view: tools.presentResult(name, callId, result),
          };
          if (callId !== undefined) payload.callId = callId;
          if (result.isError) payload.error = true;
          // the durable result facts beside the presenter view — the
          // explicit tri-state error identity, the complete model-facing
          // content block array, and the tool-private presentation meta.
          // Absence stays absent (never fabricate `isError: false` when the
          // host omitted `message.isError` and sent no error).
          if (rawIsError !== undefined) {
            payload.isError = rawIsError;
          }
          if (result.content !== undefined) {
            payload.rawContent = result.content as JsonValue;
          }
          if (result.meta !== undefined) {
            payload.rawMeta = result.meta;
          }
          // Host-facts: the raw user-facing deny reason, forwarded for the
          // Rust failure card's one reason row. Present ONLY when the host
          // sent one (deny path); synthetic failures and successes never
          // carry it. Presentation-only: it never enters model-visible
          // content (the host already keeps it out of `message.content`).
          if (extracted.error?.reason !== undefined) payload.reason = extracted.error.reason;
          if (extracted.error?.name !== undefined) payload.errorName = extracted.error.name;
          if (extracted.error?.code !== undefined) payload.errorCode = extracted.error.code;
          // preserve the paired invocation's raw arguments on the result
          // too. A surface replacement may replay the result after the call
          // record, and a detail view must not have to guess them.
          const argumentsRaw = tools.argumentsForCall(callId);
          if (argumentsRaw !== undefined) payload.arguments = argumentsRaw;
          if (typeof data.turn === 'number') payload.turn = data.turn;
          if (typeof data.step === 'number') payload.step = data.step;
          return { ...base, payload: payload as unknown as JsonValue };
        }
        // No presenter (read-only child transcript): the durable event data
        // still carries the exact result identity inside the role-'tool'
        // message. Normalize those identity/failure fields to the same
        // top-level keys the Rust execution model joins on — never a tool
        // card, never a guessed name. Without this the child's tool results
        // lost their callId and every child tool card stayed "running".
        {
          const data = event.data as {
            callId?: unknown;
            turn?: unknown;
            step?: unknown;
            message?: { source?: { callId?: unknown }; toolCallId?: unknown };
          };
          const extracted = toolResultProjection(event.data);
          const callId =
            typeof data.callId === 'string'
              ? data.callId
              : typeof data.message?.source?.callId === 'string'
                ? data.message.source.callId
                : typeof data.message?.toolCallId === 'string'
                  ? data.message.toolCallId
                  : extracted.callId;
          const payload: Record<string, JsonValue> = {};
          if (callId !== undefined) payload.callId = callId;
          if (extracted.rawIsError !== undefined) {
            payload.isError = extracted.rawIsError;
          }
          if (extracted.isError) payload.error = true;
          if (extracted.content !== undefined) payload.rawContent = extracted.content as JsonValue;
          if (extracted.meta !== undefined) payload.rawMeta = extracted.meta;
          if (extracted.error?.reason !== undefined) payload.reason = extracted.error.reason;
          if (extracted.error?.name !== undefined) payload.errorName = extracted.error.name;
          if (extracted.error?.code !== undefined) payload.errorCode = extracted.error.code;
          if (typeof data.turn === 'number') payload.turn = data.turn;
          if (typeof data.step === 'number') payload.step = data.step;
          return { ...base, payload: payload as unknown as JsonValue };
        }
      }
      default:
        return base;
    }
  }

  /** Drop per-block assemblers that settled (their chunks are committed). */
  private releaseAssemblers(payload: unknown): void {
    if (payload === null || typeof payload !== 'object') return;
    const { turn, step } = payload as { turn?: unknown; step?: unknown };
    if (typeof turn === 'number' && typeof step === 'number') {
      this.assemblers.delete(`${turn}:${step}`);
    }
  }

  /**
   * Project a replay fold (seq-sorted, defensive re-sort — never reorder).
   * The offload state is seeded FIRST so user-message projections are born
   * with their final placeholder marks (cold replay = the same settled shape
   * the live path reaches via the deferred updates). A fold never queues
   * deferred updates (marks apply inline); the defensive drain discards any
   * rather than letting a stray escape into a later live push.
   */
  fold(events: readonly SessionEvent[], tools?: ToolPresenter): PresentationEvent[] {
    this.seedImageOffloads(events);
    const folded = events.map((event) => this.project(event, tools));
    folded.sort((a, b) => a.seq - b.seq);
    this.deferredUpdates.splice(0);
    return folded;
  }
}

/**
 * （修复）：`/copy <N>` 的回合正文折取 —— 只读投影。
 *
 * Rust 的 turn 折取（FullscreenModel::turn_text）按「组头之间全部非空 body」
 * 收取，而 fold-only 扩展事件（请求组装、queue splice、title-llm 等）经
 * `toPresentationEvent` 原样转发，Generic 节点 body = 原始 JSON —— 全部被扫进
 * 剪贴板（12KB 含完整 system prompt 的泄漏载荷）。回合范围因此改
 * 由 TS 按同一 Session Log 折取：边界与 Rust 锚表同源（`turn` 类事件、
 * `payload.turn`、`reason` 缺省 = start 侧锚；下一 `turn/start` 前闭），正文
 * 只取合同承诺的 user+assistant（`user_message.content` /
 * `assistant_message.content` / `assistant_chunk.text`）。user 侧只取
 * `source.kind === 'user'` 的人类消息 —— DSH 同样以 `user/message` 落日志的
 * 上下文注入载体（`agent-instructions` / `plugin` snapshot /
 * `skill-catalog`，正文即 system-reminder 帧）不算用户正文（口径）。
 * 手工 shell 载体与 thinking/tool/Generic 一概不取。一次性 projector 折放
 * attempt 记录，不触碰 live 流水线状态；Session Log 仍是唯一事实源
 * 返回 null = 无该回合或回合无正文（调用方给中性提示）。
 */
export function foldTurnCopyText(events: readonly SessionEvent[], turn: number): string | null {
  const projector = new PresentationProjector();
  // Host-facts: the copy fold must show the same settled user text the
  // timeline does — seed the offload state so image markers carry the
  // offloaded placeholder exactly like `fold()` does.
  projector.seedImageOffloads(events);
  const sorted = [...events].sort((a, b) => a.seq - b.seq);
  const parts: string[] = [];
  let inside = false;
  for (const event of sorted) {
    const projected = projector.project(event);
    if (projected.kind === 'turn') {
      const record =
        projected.payload !== null && typeof projected.payload === 'object'
          ? (projected.payload as { turn?: unknown; reason?: unknown })
          : {};
      // 与 Rust 锚表同判：`reason` 缺省 = start 侧（目标回合开区间，任何其它
      // 回合的 start 关闭区间）；end 侧（带 reason）不影响区间。
      if (record.reason === undefined) inside = record.turn === turn;
      continue;
    }
    if (!inside) continue;
    if (projected.kind === 'user_message') {
      // 只取人类消息；上下文注入载体（source.kind ≠ 'user'）不是用户正文。
      // source 整体缺省的旧日志按普通用户消息保守纳入。
      const source = (event.data as { source?: { kind?: unknown } } | null)?.source;
      const kind = (source as { kind?: unknown } | null)?.kind;
      if (kind !== undefined && kind !== 'user') continue;
      const content = (projected.payload as { content?: unknown } | null)?.content;
      if (typeof content === 'string' && content.length > 0) parts.push(content);
    } else if (projected.kind === 'assistant_message') {
      const content = (projected.payload as { content?: unknown } | null)?.content;
      if (typeof content === 'string' && content.length > 0) parts.push(content);
    } else if (projected.kind === 'assistant_chunk') {
      const text = (projected.payload as { text?: unknown } | null)?.text;
      if (typeof text === 'string' && text.length > 0) parts.push(text);
    }
  }
  return parts.length > 0 ? parts.join('\n\n') : null;
}
