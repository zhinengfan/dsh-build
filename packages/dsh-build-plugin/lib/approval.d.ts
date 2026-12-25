/**
 * dsh-build — approval answerer (Reference/02 / dsh-api-surface).
 *
 * Registers a waterfall answerer for the EXACT agent's `approval/request`
 * events (agent-scoped listener; other agents' requests never reach it). The
 * durable `approval/asked` session event already drives the TUI's pending
 * approval node — this bridge only resolves the runtime waterfall promise
 * when the user answers (y/n keys → `approve`/`deny` actions) or the request
 * signal aborts (`'cancelled'`, e.g. user Ctrl+C). Never calls `next()` for
 * our own agent's requests (we own the answer); fail-closed semantics remain
 * DSH's (`'unavailable'` when nobody answers).
 */
import type { Agent } from '@deepseek-ai/dsh-agent';
/** One answerer per agent; keyed by callId (fallback: toolName). */
export declare class ApprovalAnswerer {
    private readonly pending;
    /** Key shared with the TUI approval node (callId ?? toolName). */
    static keyOf(callId: string | undefined, toolName: string): string;
    /**
     * Register the agent-scoped answerer. Returns the disposer (removed on
     * teardown / fiber unload via the agent-scoped ctx).
     */
    install(agent: Agent): () => void;
    /** The user answered: resolve the pending runtime request (if any). */
    decide(key: string, outcome: 'allowed-once' | 'rejected' | 'cancelled'): boolean;
    /** Unresolved request count (resume guard data source). */
    pendingCount(): number;
    /**
     * 未决审批 key 全量枚举 —— 「零永久搁置」的可核查面（
     * 审批半：切走后表项必须仍可枚举、可被 decide 命中）。只读；顺序 = 登记
     * 序（Map 插入序），不作合同。 */
    pendingKeys(): string[];
    /** Abort every pending request (teardown): resolves `'cancelled'`. */
    clear(): void;
}
