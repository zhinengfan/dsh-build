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
import type { ApprovalOutcome } from '@deepseek-ai/dsh-user-approval';

interface PendingAnswer {
  resolve: (outcome: ApprovalOutcome) => void;
}

/** One answerer per agent; keyed by callId (fallback: toolName). */
export class ApprovalAnswerer {
  private readonly pending = new Map<string, PendingAnswer>();

  /** Key shared with the TUI approval node (callId ?? toolName). */
  static keyOf(callId: string | undefined, toolName: string): string {
    return callId !== undefined && callId.length > 0 ? callId : toolName;
  }

  /**
   * Register the agent-scoped answerer. Returns the disposer (removed on
   * teardown / fiber unload via the agent-scoped ctx).
   */
  install(agent: Agent): () => void {
    return agent.ctx.on(
      'approval/request',
      (req, _next) =>
        new Promise<ApprovalOutcome>((resolve) => {
          const key = ApprovalAnswerer.keyOf(req.callId, req.toolName);
          this.pending.set(key, { resolve });
          req.signal?.addEventListener(
            'abort',
            () => {
              if (this.pending.delete(key)) resolve('cancelled');
            },
            { once: true },
          );
        }),
    );
  }

  /** The user answered: resolve the pending runtime request (if any). */
  decide(key: string, outcome: 'allowed-once' | 'rejected' | 'cancelled'): boolean {
    const pending = this.pending.get(key);
    if (pending === undefined) return false;
    this.pending.delete(key);
    pending.resolve(outcome);
    return true;
  }

  /** Unresolved request count (resume guard data source). */
  pendingCount(): number {
    return this.pending.size;
  }

  /**
   * 未决审批 key 全量枚举 —— 「零永久搁置」的可核查面（
   * 审批半：切走后表项必须仍可枚举、可被 decide 命中）。只读；顺序 = 登记
   * 序（Map 插入序），不作合同。 */
  pendingKeys(): string[] {
    return [...this.pending.keys()];
  }

  /** Abort every pending request (teardown): resolves `'cancelled'`. */
  clear(): void {
    for (const { resolve } of this.pending.values()) resolve('cancelled');
    this.pending.clear();
  }
}
