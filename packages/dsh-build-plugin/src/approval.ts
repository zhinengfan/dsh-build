import type { Agent } from '@deepseek-ai/dsh-agent';
import type { ApprovalOutcome } from '@deepseek-ai/dsh-user-approval';
import { bindRequest, matchesRequest, requestControl } from './runtime/window-control.js';
import type { EntryAddress, PresentationEvent, RequestBinding, TuiAction } from './types.js';

interface PendingApproval {
  binding: RequestBinding;
  event: PresentationEvent;
  finish(outcome: ApprovalOutcome): void;
}

/** The host never hands the approval/asked audit ID to this waterfall.
 * Even repeated calls without a callId have distinct callbacks and signals. */
export class ApprovalAnswerer {
  private readonly pending = new Map<string, PendingApproval>();

  constructor(
    private readonly owner: EntryAddress,
    private readonly push: (event: PresentationEvent) => void,
  ) {}

  install(agent: Agent): () => void {
    return agent.ctx.on('approval/request', (request, next) => {
      if (request.agent !== agent || agent.session.id !== this.owner.sessionId) return next();
      const { toolName, callId, reason, displayReason, signal } = request;
      if (signal?.aborted) return Promise.resolve<ApprovalOutcome>('cancelled');
      const binding = bindRequest(this.owner, 'approval', callId);
      const event = requestControl('approval_request', binding, {
        toolName, ...(reason === undefined ? {} : { reason }),
        ...(displayReason && { displayReason: {
          en: displayReason.en, ...(displayReason.zh === undefined ? {} : { zh: displayReason.zh }),
        } }),
      });
      return new Promise<ApprovalOutcome>((resolve) => {
        const withdraw = () => finish('cancelled');
        const finish = (outcome: ApprovalOutcome) => {
          if (!this.pending.delete(binding.requestId)) return;
          signal?.removeEventListener('abort', withdraw);
          resolve(outcome);
          this.push(requestControl('approval_decided', binding, { outcome }));
        };
        this.pending.set(binding.requestId, { binding, event, finish });
        signal?.addEventListener('abort', withdraw, { once: true });
        try {
          this.push(event);
        } catch {
          finish('unavailable');
        }
      });
    });
  }

  decide(action: Extract<TuiAction, { type: 'approve' | 'deny' }>): boolean {
    const pending = this.pending.get(action.requestId);
    if (!pending || !matchesRequest(pending.binding, action)) return false;
    pending.finish(action.type === 'approve' ? 'allowed-once' : 'rejected');
    return true;
  }

  repushPending(): void {
    for (const { event } of this.pending.values()) this.push(event);
  }

  pendingCount(): number {
    return this.pending.size;
  }

  pendingKeys(): string[] {
    return [...this.pending.keys()];
  }

  clear(): void {
    for (const pending of this.pending.values()) pending.finish('cancelled');
  }
}
