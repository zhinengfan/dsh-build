import type { JobRegisteredData, JobSettledData } from '@deepseek-ai/dsh-jobs';

export type TaskOrigin = 'tool' | 'ptc' | 'unknown';
export interface OriginEventLike {
  readonly type: string;
  readonly seq?: number;
  readonly data?: unknown;
}

/** Copied records keep their original owner, including when a job id recurs. */
export function jobKey(owner: string | undefined, id: string): string {
  return JSON.stringify([owner ?? null, id]);
}

type Fact = JobRegisteredData | JobSettledData;

/** The log identifies the producer. Only the registry establishes live visibility and control. */
export class TaskOriginTracker {
  private readonly facts = new Map<string, Fact>();
  private readonly ptcCalls = new Set<string>();
  private readonly ptcRoots = new Set<string>();
  private readonly replay = new Set<string>();

  seed(events: readonly OriginEventLike[], historyEnd = Infinity): void {
    this.facts.clear();
    this.replay.clear();
    this.ptcCalls.clear();
    this.ptcRoots.clear();
    for (const event of events) {
      if (!this.feed(event) || !event.type.startsWith('job/') || (event.seq ?? -1) >= historyEnd) continue;
      const { owner, jobId } = event.data as Fact;
      this.replay.add(jobKey(owner, jobId));
    }
  }

  feed(event: OriginEventLike): boolean {
    if (!event.data || typeof event.data !== 'object') return false;
    if (event.type === 'tool/ptc-dispatch-start' || event.type === 'tool/ptc-dispatch') {
      const { subCallId, rootCallId } = event.data as Record<string, unknown>;
      if (typeof subCallId !== 'string' || !subCallId || typeof rootCallId !== 'string' || !rootCallId) return false;
      const changed = !this.ptcCalls.has(subCallId) || !this.ptcRoots.has(rootCallId);
      this.ptcCalls.add(subCallId);
      this.ptcRoots.add(rootCallId);
      return changed;
    }
    if (event.type !== 'job/registered' && event.type !== 'job/settled') return false;
    const data = event.data as Fact;
    if (typeof data.owner !== 'string' || !data.owner || typeof data.jobId !== 'string' || !data.jobId
      || typeof data.kind !== 'string' || typeof data.label !== 'string' || !Number.isFinite(data.startedAt)) return false;
    const key = jobKey(data.owner, data.jobId);
    const previous = this.facts.get(key);
    // A settlement repeats the registration. Reverse replay must not erase either fact.
    const latest = previous && 'status' in previous ? previous : data;
    this.facts.set(key, { ...latest, toolCall: latest.toolCall ?? previous?.toolCall ?? data.toolCall });
    return true;
  }

  origin(owner: string | undefined, id: string): TaskOrigin {
    const call = this.facts.get(jobKey(owner, id))?.toolCall;
    if (!call?.callId && !call?.rootCallId) return 'unknown';
    if (call.callId && this.ptcCalls.has(call.callId)) return 'ptc';
    if (call.rootCallId && call.callId !== call.rootCallId && this.ptcRoots.has(call.rootCallId)) return 'ptc';
    return call.callId && (!call.rootCallId || call.callId === call.rootCallId) ? 'tool' : 'unknown';
  }

  /** Only historical cuts supply log-only rows. Live foreground calls also append
   * job records, before the registry announces their attached registration. */
  *history(): Iterable<Fact> {
    for (const key of this.replay) {
      const record = this.facts.get(key);
      if (record) yield record;
    }
  }

  inRegistry(owner: string | undefined, id: string): void {
    this.replay.delete(jobKey(owner, id));
  }

  forget(owner: string | undefined, id: string): void {
    const key = jobKey(owner, id);
    this.facts.delete(key);
    this.replay.delete(key);
  }
}
