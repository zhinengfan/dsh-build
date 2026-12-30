import { parsePatch } from '@deepseek-ai/dsh-fs-patch';
import { historyFailureView, historyResultView, isModelHistoryTool } from './model-history.js';
/** Extract visible text from a ContentBlock[] (text blocks; images noted). */
function textFromContentBlocks(content) {
    if (!Array.isArray(content))
        return null;
    const parts = [];
    for (const block of content) {
        if (block === null || typeof block !== 'object')
            continue;
        const b = block;
        if (b.type === 'text' && typeof b.text === 'string')
            parts.push(b.text);
        else if (b.type === 'image')
            parts.push('[image]');
        else if (typeof b.type === 'string')
            parts.push(`[${b.type}]`);
    }
    return parts.length > 0 ? parts.join('\n') : null;
}
/** JSON-safe round-trip; null when the value cannot be serialized. */
function toJsonSafe(value) {
    try {
        const text = JSON.stringify(value);
        if (text === undefined)
            return null;
        return JSON.parse(text);
    }
    catch {
        return null;
    }
}
/** Generic completed card (DSH fallback contract: keep title, raw input/content). */
function genericResultView(name, argsRaw, result) {
    const view = { card: 'generic', title: name };
    if (argsRaw !== undefined) {
        try {
            view.rawInput = JSON.parse(argsRaw);
        }
        catch {
            view.rawInput = argsRaw;
        }
    }
    const text = textFromContentBlocks(result.content);
    if (text !== null)
        view.content = [{ type: 'text', text }];
    return view;
}
function patchPlan(input) {
    const operations = parsePatch(input);
    const lines = input.split('\n');
    return operations.map((op, i) => {
        const { kind, path } = op;
        if (kind === 'delete')
            return { kind, path };
        const end = operations[i + 1]?.lineNumber ?? lines.length + 1;
        let added = 0;
        let removed = 0;
        for (let n = op.lineNumber; n < end - 1; n++) {
            if (lines[n]?.startsWith('+'))
                added++;
            if (lines[n]?.startsWith('-'))
                removed++;
        }
        return op.kind === 'update' && op.moveTo !== undefined
            ? { kind: 'move', path, destination: op.moveTo, added, removed }
            : { kind, path, added, removed };
    });
}
/** One presentation bridge per agent (call records keyed by callId). */
export class ToolPresenter {
    tools;
    agent;
    calls = new Map();
    constructor(tools, agent) {
        this.tools = tools;
        this.agent = agent;
    }
    /** PTC dispatches name their own binding and carry their own arguments. */
    forProgram() {
        return new ToolPresenter({ get: (name, scope) => this.tools?.getRegistration?.(name, scope) }, this.agent);
    }
    /** Remember the call identity and raw arguments for result-time pairing. */
    rememberCall(name, callId, argsRaw) {
        if (callId === undefined)
            return;
        // Keep the complete session pairing history: a later surface replacement
        // may reuse any earlier callId. The map belongs to one chat session and
        // is released with the presenter, so clearing arbitrary records would
        // corrupt replay semantics.
        this.calls.set(callId, { name, argsRaw });
    }
    /** Resolve a result's tool name from its callId before the call is consumed. */
    nameForCall(callId, fallback = 'tool') {
        return callId !== undefined ? (this.calls.get(callId)?.name ?? fallback) : fallback;
    }
    /**
     * the raw `arguments` JSON string the model produced for `callId`, when
     * this session's fold has seen the call. The result event carries no
     * arguments of its own, so preserving them on the result DTO keeps the
     * complete invocation available even when the call event lies outside the
     * current replay window. Undefined = not witnessed, never a fabricated `{}`.
     */
    argumentsForCall(callId) {
        return callId !== undefined ? this.calls.get(callId)?.argsRaw : undefined;
    }
    /** The pending-call view DTO for one `tool/call`. Never returns null. */
    presentCall(name, callId, argsRaw) {
        this.rememberCall(name, callId, argsRaw);
        let parsed = {};
        try {
            if (argsRaw !== undefined)
                parsed = JSON.parse(argsRaw);
        }
        catch {
            return { card: 'generic', title: name, kind: 'other', rawInput: argsRaw ?? '' };
        }
        let view = null;
        if (this.tools !== undefined && this.agent !== undefined) {
            try {
                const definition = this.tools.get(name, this.agent);
                view = toJsonSafe(definition?.presentCall?.(parsed));
            }
            catch {
                view = null;
            }
        }
        const card = view ?? {
            card: 'generic', title: name, kind: 'other',
            ...(argsRaw !== undefined && { rawInput: parsed }),
        };
        if (name === 'apply_patch' && card && typeof card === 'object' && !Array.isArray(card)
            && parsed && typeof parsed === 'object' && !Array.isArray(parsed) && typeof parsed.input === 'string') {
            try {
                card.patchPlan = patchPlan(parsed.input);
            }
            catch {
                return card;
            }
        }
        return card;
    }
    /** The completed-call view DTO for one `tool/result`. Never returns null. */
    presentResult(name, callId, result) {
        return this.resultPresentation(name, callId, result).view;
    }
    resultPresentation(name, callId, result, historyProgram = false) {
        const call = callId !== undefined ? this.calls.get(callId) : undefined;
        const resolvedName = call?.name ?? name;
        const argsRaw = call?.argsRaw;
        const failure = historyFailureView(call?.name ?? (name === 'tool' ? undefined : name), result, historyProgram);
        if (failure)
            return { view: failure, redacted: true };
        // Keep the pairing record for `surfaceOp: replace` replays. A replacement
        // result may reuse the original callId after the first result settled, so
        // deleting here would silently fall back to the generic `tool` presenter.
        // The pairing map remains owned by this session's presenter and is
        // released with the presenter during teardown.
        let view = null;
        if (this.tools !== undefined && this.agent !== undefined) {
            try {
                const parsed = argsRaw !== undefined ? JSON.parse(argsRaw) : {};
                const definition = this.tools.get(resolvedName, this.agent);
                const raw = definition?.presentResult?.(parsed, result);
                view = toJsonSafe(raw);
            }
            catch {
                view = null;
            }
        }
        if (view === null && isModelHistoryTool(resolvedName)) {
            view = historyResultView(resolvedName, result, this.agent?.session?.id) ?? null;
        }
        return { view: view ?? genericResultView(resolvedName, argsRaw, result), redacted: false };
    }
}
//# sourceMappingURL=tools.js.map