/**
 * dsh-build — tool presentation bridge.
 *
 * Tool display data semantics come from DSH: `ctx.tools.get(name, agent)` →
 * `ToolDefinition.presentCall/presentResult` → a stable `ToolCallView` /
 * `ToolResultView` presentation DTO → the renderer (Rust). When the presenter
 * is missing, throws, or the view cannot be JSON-serialized, the bridge falls
 * back to a generic card. History results keep their host text with a
 * compact preview. Scope and index failures use a neutral display message.
 *
 * Grok Build is UX/visual reference only; no Grok Tool domain is constructed.
 *
 * The bridge is stateful across replay + live: it remembers each call's tool
 * name and raw `arguments` by `callId` so the result presenter receives the
 * same args and tool definition the model produced (call/result pairing is by
 * callId, never adjacency).
 */
import type { Agent } from '@deepseek-ai/dsh-agent';
import { parsePatch } from '@deepseek-ai/dsh-fs-patch';
import { historyAdmission, historyResultView, isModelHistoryTool } from './model-history.js';
import type { JsonValue } from './types.js';

/** The DSH tool-registry surface the bridge consumes (duck-typed seam). */
export interface ToolRegistryLike {
  get(name: string, scope?: unknown): ToolDefinitionLike | undefined;
  getRegistration?(name: string, scope?: unknown): ToolDefinitionLike | undefined;
}

/** The DSH ToolDefinition surface (presentCall/presentResult only). */
export interface ToolDefinitionLike {
  presentCall?(args: unknown): unknown;
  presentResult?(args: unknown, result: ToolResultLike): unknown;
}

/** The DSH ToolResult shape handed to `presentResult`. */
export interface ToolResultLike {
  content: unknown;
  isError: boolean;
  meta?: JsonValue;
  error?: { name?: string; code?: string; reason?: string };
}

/** Extract visible text from a ContentBlock[] (text blocks; images noted). */
function textFromContentBlocks(content: unknown): string | null {
  if (!Array.isArray(content)) return null;
  const parts: string[] = [];
  for (const block of content) {
    if (block === null || typeof block !== 'object') continue;
    const b = block as { type?: unknown; text?: unknown };
    if (b.type === 'text' && typeof b.text === 'string') parts.push(b.text);
    else if (b.type === 'image') parts.push('[image]');
    else if (typeof b.type === 'string') parts.push(`[${b.type}]`);
  }
  return parts.length > 0 ? parts.join('\n') : null;
}

/** JSON-safe round-trip; null when the value cannot be serialized. */
function toJsonSafe(value: unknown): JsonValue | null {
  try {
    const text = JSON.stringify(value);
    if (text === undefined) return null;
    return JSON.parse(text) as JsonValue;
  } catch {
    return null;
  }
}

/** Generic completed card (DSH fallback contract: keep title, raw input/content). */
function genericResultView(
  name: string,
  argsRaw: string | undefined,
  result: ToolResultLike,
): JsonValue {
  const view: JsonValue = { card: 'generic', title: name };
  if (argsRaw !== undefined) {
    try {
      view.rawInput = JSON.parse(argsRaw) as JsonValue;
    } catch {
      view.rawInput = argsRaw;
    }
  }
  const text = textFromContentBlocks(result.content);
  if (text !== null) view.content = [{ type: 'text', text }];
  return view;
}

function patchPlan(input: string): JsonValue[] {
  const operations = parsePatch(input);
  const lines = input.split('\n');
  return operations.map((op, i): JsonValue => {
    const { kind, path } = op;
    if (kind === 'delete') return { kind, path };
    const end = operations[i + 1]?.lineNumber ?? lines.length + 1;
    let added = 0;
    let removed = 0;
    for (let n = op.lineNumber; n < end - 1; n++) {
      if (lines[n]?.startsWith('+')) added++;
      if (lines[n]?.startsWith('-')) removed++;
    }
    return op.kind === 'update' && op.moveTo !== undefined
      ? { kind: 'move', path, destination: op.moveTo, added, removed }
      : { kind, path, added, removed };
  });
}

interface ToolCallRecord {
  name: string;
  argsRaw?: string;
}

/** One presentation bridge per agent (call records keyed by callId). */
export class ToolPresenter {
  private readonly calls = new Map<string, ToolCallRecord>();

  constructor(
    private readonly tools: ToolRegistryLike | undefined,
    private readonly agent: Agent | undefined,
  ) {}

  /** PTC dispatches name their own binding and carry their own arguments. */
  forProgram(): ToolPresenter {
    return new ToolPresenter({ get: (name, scope) => this.tools?.getRegistration?.(name, scope) }, this.agent);
  }

  /** Remember the call identity and raw arguments for result-time pairing. */
  rememberCall(name: string, callId: string | undefined, argsRaw: string | undefined): void {
    if (callId === undefined) return;
    // Keep the complete session pairing history: a later surface replacement
    // may reuse any earlier callId. The map belongs to one chat session and
    // is released with the presenter, so clearing arbitrary records would
    // corrupt replay semantics.
    this.calls.set(callId, { name, argsRaw });
  }

  /** Resolve a result's tool name from its callId before the call is consumed. */
  nameForCall(callId: string | undefined, fallback = 'tool'): string {
    return callId !== undefined ? (this.calls.get(callId)?.name ?? fallback) : fallback;
  }

  /**
   * the raw `arguments` JSON string the model produced for `callId`, when
   * this session's fold has seen the call. The result event carries no
   * arguments of its own, so preserving them on the result DTO keeps the
   * complete invocation available even when the call event lies outside the
   * current replay window. Undefined = not witnessed, never a fabricated `{}`.
   */
  argumentsForCall(callId: string | undefined): string | undefined {
    return callId !== undefined ? this.calls.get(callId)?.argsRaw : undefined;
  }

  /** The pending-call view DTO for one `tool/call`. Never returns null. */
  presentCall(name: string, callId: string | undefined, argsRaw: string | undefined): JsonValue {
    this.rememberCall(name, callId, argsRaw);
    let parsed: JsonValue = {};
    try {
      if (argsRaw !== undefined) parsed = JSON.parse(argsRaw);
    } catch {
      return { card: 'generic', title: name, kind: 'other', rawInput: argsRaw ?? '' };
    }
    let view: JsonValue | null = null;
    if (this.tools !== undefined && this.agent !== undefined) {
      try {
        const definition = this.tools.get(name, this.agent);
        view = toJsonSafe(definition?.presentCall?.(parsed));
      } catch {
        view = null;
      }
    }
    const card: JsonValue = view ?? {
      card: 'generic', title: name, kind: 'other',
      ...(argsRaw !== undefined && { rawInput: parsed }),
    };
    if (name === 'apply_patch' && card && typeof card === 'object' && !Array.isArray(card)
        && parsed && typeof parsed === 'object' && !Array.isArray(parsed) && typeof parsed.input === 'string') {
      try {
        card.patchPlan = patchPlan(parsed.input);
      } catch {
        return card;
      }
    }
    return card;
  }

  /** The completed-call view DTO for one `tool/result`. Never returns null. */
  presentResult(
    name: string,
    callId: string | undefined,
    result: ToolResultLike,
  ): JsonValue {
    return this.resultPresentation(name, callId, result).view;
  }

  resultPresentation(name: string, callId: string | undefined, result: ToolResultLike, historyProgram = false) {
    const call = callId !== undefined ? this.calls.get(callId) : undefined;
    const resolvedName = call?.name ?? name;
    const argsRaw = call?.argsRaw;
    const admission = historyAdmission(call?.name ?? (name === 'tool' ? undefined : name), result, historyProgram);
    if (admission.kind === 'failure') return admission;
    // Keep the pairing record for `surfaceOp: replace` replays. A replacement
    // result may reuse the original callId after the first result settled, so
    // deleting here would silently fall back to the generic `tool` presenter.
    // The pairing map remains owned by this session's presenter and is
    // released with the presenter during teardown.
    let view: JsonValue | null = null;
    if (this.tools !== undefined && this.agent !== undefined) {
      try {
        const parsed = argsRaw !== undefined ? (JSON.parse(argsRaw) as unknown) : {};
        const definition = this.tools.get(resolvedName, this.agent);
        const raw = definition?.presentResult?.(parsed, result);
        view = toJsonSafe(raw);
      } catch {
        view = null;
      }
    }
    if (view === null && isModelHistoryTool(resolvedName)) {
      view = historyResultView(resolvedName, result, this.agent?.session?.id) ?? null;
    }
    return { kind: admission.kind, view: view ?? genericResultView(resolvedName, argsRaw, result) };
  }
}
