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
    error?: {
        name?: string;
        code?: string;
        reason?: string;
    };
}
/** One presentation bridge per agent (call records keyed by callId). */
export declare class ToolPresenter {
    private readonly tools;
    private readonly agent;
    private readonly calls;
    constructor(tools: ToolRegistryLike | undefined, agent: Agent | undefined);
    /** PTC dispatches name their own binding and carry their own arguments. */
    forProgram(): ToolPresenter;
    /** Remember the call identity and raw arguments for result-time pairing. */
    rememberCall(name: string, callId: string | undefined, argsRaw: string | undefined): void;
    /** Resolve a result's tool name from its callId before the call is consumed. */
    nameForCall(callId: string | undefined, fallback?: string): string;
    /**
     * the raw `arguments` JSON string the model produced for `callId`, when
     * this session's fold has seen the call. The result event carries no
     * arguments of its own, so preserving them on the result DTO keeps the
     * complete invocation available even when the call event lies outside the
     * current replay window. Undefined = not witnessed, never a fabricated `{}`.
     */
    argumentsForCall(callId: string | undefined): string | undefined;
    /** The pending-call view DTO for one `tool/call`. Never returns null. */
    presentCall(name: string, callId: string | undefined, argsRaw: string | undefined): JsonValue;
    /** The completed-call view DTO for one `tool/result`. Never returns null. */
    presentResult(name: string, callId: string | undefined, result: ToolResultLike): JsonValue;
    resultPresentation(name: string, callId: string | undefined, result: ToolResultLike, historyProgram?: boolean): {
        kind: "failure";
        view: JsonValue;
    } | {
        kind: "ordinary" | "success";
        view: JsonValue;
    };
}
