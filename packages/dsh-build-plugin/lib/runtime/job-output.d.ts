import type { JobEvent, JobId, JobView } from '@deepseek-ai/dsh-jobs';
import type { SessionId } from '@deepseek-ai/dsh-session';
import { type PresentationEvent } from '../types.js';
import type { JobsSurface } from './work-surfaces.js';
type Settlement = Extract<JobEvent, {
    type: 'settled';
}>;
/** One explicit reader per window. Notification watermarks never decide where
 * the user starts reading, including after a timeout promotion or rebind. */
export declare class JobOutput {
    private readonly registry;
    private readonly caller;
    private readonly generation;
    private readonly current;
    private readonly throttle;
    private readonly push;
    private readonly warn?;
    private readonly notified;
    private readonly pending;
    private reader?;
    private lastWindow;
    constructor(registry: JobsSurface, caller: SessionId, generation: number, current: (id: JobId) => JobView | undefined, throttle: () => number, push: (event: PresentationEvent) => void, warn?: ((message: string) => void) | undefined);
    /** Initial list and off→on both skip bytes written before notices were enabled. */
    reconcile(rows: Iterable<JobView>): void;
    registered(job: JobView, promoted: boolean): void;
    output(job: JobView, total: number): void;
    settled(event: Settlement): void;
    follow(job: JobView, requestId: string): void;
    close(requestId?: string): void;
    remove(id: JobId): void;
    dispose(): void;
    private scheduleRead;
    private readDetail;
    private readNotice;
    private cancelNotice;
    private scheduleNotice;
    private flushNotice;
}
export {};
