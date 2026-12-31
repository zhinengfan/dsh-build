import type { Agent } from '@deepseek-ai/dsh-agent';
export type SubmitLaneState = 'queued' | 'running';
interface AdmissionState {
    stopEpoch: number;
    turn: number;
    stop?: 'stopping' | 'stopped';
    wake?: {
        phase: 'pending' | 'requested' | 'unknown';
        started?: boolean;
    };
}
export interface SubmitLaneTrackedItem {
    id: string;
    hasImages?: boolean;
    state: SubmitLaneState;
    cancellable?: boolean;
    /** Mutable text of a not-yet-delivered prompt submission. */
    text?: string;
}
export interface SubmitLaneTracking {
    /** Stable UI identity. Empty ids are intentionally treated as untracked. */
    id: string;
    hasImages?: boolean;
    /** A running attachment preparation is cancellable until the synchronous handoff. */
    cancelPreparation?: () => boolean;
    /** Synchronous projection hook after every state change. */
    onChange?: () => void;
    /** Called once after run/drop/error cleanup, after the item leaves snapshot. */
    onSettled?: () => void;
    /**
     * The staged prompt occupies a fixed slot. Saving a queue edit updates it
     * in place: the staged task reads it when its lane turn arrives, so the row
     * and the delivered message cannot diverge and the FIFO position is kept.
     */
    text?: string;
    /**
     * Keep the pending payload and its presentation in sync.
     */
    onTextEdit?: (text: string) => void;
}
/**
 * Serialized FIFO of one-shot submit tasks. `enqueue` never rejects the
 * caller and never wedges the lane: a throwing task is reported and the next
 * task still runs.
 */
export declare class SubmitLane {
    private tail;
    private readonly admissions;
    /** Stop and wake intent belong to one live driver, never to a session ID. */
    admission(agent: Agent): AdmissionState;
    stamp(agent: Agent): {
        stopEpoch: number;
        turn: number;
    };
    stopEpoch(agent: Agent): number;
    markStopped(agent: Agent): void;
    /** A subsequent turn may start without an intermediate idle notification. */
    turnStarted(agent: Agent): void;
    canSteer(agent: Agent): boolean;
    private readonly tracked;
    /**
     * Schedule `task` after every previously-enqueued task settled.
     *
     * - `live` is re-checked when the task's turn arrives: a task enqueued by a
     *   session that is now disposed / stopped / replaced is DROPPED instead of
     *   firing against a stale agent (teardown or a session switch in flight).
     * - `task` may be async; the lane waits for it (an image submit must not
     *   release the slot before admission and delivery finish).
     * - `onError` receives task failures (logged by the caller; never surfaces
     *   to the TUI or the terminal streams).
     * `onDrop` (optional): called exactly once when the task is dropped
     *   because `live()` returned false. The task itself is NOT called.
     */
    enqueue(live: () => boolean, task: () => void | Promise<void>, onError: (error: unknown) => void, onDrop?: () => void, tracking?: SubmitLaneTracking): void;
    /**
     * Drain: resolve when the current tail of the lane settles.
     * Does NOT swallow task errors (onError handles those); this just awaits
     * the FIFO so a caller can be sure every enqueued task completed.
     */
    whenIdle(): Promise<void>;
    /** Disarm local cancellation immediately before giving a message to the host. */
    handingOff(id: string): void;
    cancel(id: string): boolean;
    /**
     * Replace the text of one still-queued staged prompt IN PLACE. Returns false
     * once the lane turn has started (the handoff already reads its draft) or
     * the id is unknown/cancelled. This is the staged counterpart of the Inbox
     * replace seam; it never drops and re-adds the FIFO slot.
     */
    editText(id: string, text: string): boolean;
    /** Current draft text of a staged prompt (queued or already handing off). */
    textOf(id: string): string | undefined;
    /** Read-only live staging projection. DSH Inbox owns work after handoff. */
    snapshot(): SubmitLaneTrackedItem[];
}
export {};
