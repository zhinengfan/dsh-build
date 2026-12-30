import type { JobRegisteredData, JobSettledData } from '@deepseek-ai/dsh-jobs';
export type TaskOrigin = 'tool' | 'ptc' | 'unknown';
export interface OriginEventLike {
    readonly type: string;
    readonly seq?: number;
    readonly data?: unknown;
}
/** Copied records keep their original owner, including when a job id recurs. */
export declare function jobKey(owner: string | undefined, id: string): string;
type Fact = JobRegisteredData | JobSettledData;
/** The log identifies the producer. Only the registry establishes live visibility and control. */
export declare class TaskOriginTracker {
    private readonly facts;
    private readonly ptcCalls;
    private readonly ptcRoots;
    private readonly replay;
    seed(events: readonly OriginEventLike[], historyEnd?: number): void;
    feed(event: OriginEventLike): boolean;
    origin(owner: string | undefined, id: string): TaskOrigin;
    /** Only historical cuts supply log-only rows. Live foreground calls also append
     * job records, before the registry announces their attached registration. */
    history(): Iterable<Fact>;
    inRegistry(owner: string | undefined, id: string): void;
    forget(owner: string | undefined, id: string): void;
}
export {};
