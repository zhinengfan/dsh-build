import type { Agent } from '@deepseek-ai/dsh-agent';

export type SubmitLaneState = 'queued' | 'running';

interface AdmissionState {
  stopEpoch: number;
  turn: number;
  stop?: 'stopping' | 'stopped';
  wake?: { phase: 'pending' | 'requested' | 'unknown'; started?: boolean };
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
export class SubmitLane {
  private tail: Promise<void> = Promise.resolve();
  private readonly admissions = new WeakMap<Agent, AdmissionState>();

  /** Stop and wake intent belong to one live driver, never to a session ID. */
  admission(agent: Agent): AdmissionState {
    let state = this.admissions.get(agent);
    if (!state) {
      state = { stopEpoch: 0, turn: 0 };
      this.admissions.set(agent, state);
    }
    if (agent.status === 'idle' && state.stop === 'stopping') state.stop = 'stopped';
    // Maintenance is publicly idle. Only unlock an invoked wake on idle
    // if we observed its turn start, or a newer turn replaces it below.
    if (agent.status === 'idle' && state.wake?.started) delete state.wake;
    if (agent.status === 'running' && state.stop === 'stopped') delete state.stop;
    return state;
  }

  stamp(agent: Agent) {
    const { stopEpoch, turn } = this.admission(agent);
    return { stopEpoch, turn };
  }

  stopEpoch(agent: Agent): number {
    return this.admission(agent).stopEpoch;
  }

  markStopped(agent: Agent): void {
    const state = this.admission(agent);
    state.stopEpoch++;
    state.stop = agent.status === 'running' ? 'stopping' : 'stopped';
    delete state.wake;
  }

  /** A subsequent turn may start without an intermediate idle notification. */
  turnStarted(agent: Agent): void {
    const state = this.admission(agent);
    state.turn++;
    delete state.stop;
    delete state.wake;
  }

  canSteer(agent: Agent): boolean {
    return agent.status === 'running' && this.admission(agent).stop === undefined;
  }

  private readonly tracked = new Map<
    string,
    {
      state: SubmitLaneState;
      cancelled: boolean;
      hasImages?: boolean;
      cancelPreparation?: () => boolean;
      onChange?: () => void;
      text?: string;
      onTextEdit?: (text: string) => void;
    }
  >();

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
  enqueue(
    live: () => boolean,
    task: () => void | Promise<void>,
    onError: (error: unknown) => void,
    onDrop?: () => void,
    tracking?: SubmitLaneTracking,
  ): void {
    const trackedId = tracking?.id.trim() === '' ? undefined : tracking?.id;
    if (trackedId !== undefined) {
      if (this.tracked.has(trackedId)) throw new Error(`duplicate SubmitLane id: ${trackedId}`);
      this.tracked.set(trackedId, {
        state: 'queued',
        cancelled: false,
        hasImages: tracking?.hasImages,
        cancelPreparation: tracking?.cancelPreparation,
        onChange: tracking?.onChange,
        text: tracking?.text,
        onTextEdit: tracking?.onTextEdit,
      });
      tracking?.onChange?.();
    }
    const run = this.tail.then(async () => {
      const tracked = trackedId === undefined ? undefined : this.tracked.get(trackedId);
      if (tracked?.cancelled === true) {
        onDrop?.();
        return;
      }
      if (!live()) {
        onDrop?.();
        return;
      }
      if (tracked !== undefined) {
        tracked.state = 'running';
        tracking?.onChange?.();
      }
      await task();
    }).finally(() => {
      if (trackedId !== undefined) {
        this.tracked.delete(trackedId);
        tracking?.onChange?.();
        tracking?.onSettled?.();
      }
    });
    this.tail = run.then(
      () => undefined,
      (error: unknown) => {
        onError(error);
        return undefined;
      },
    );
  }

  /**
   * Drain: resolve when the current tail of the lane settles.
   * Does NOT swallow task errors (onError handles those); this just awaits
   * the FIFO so a caller can be sure every enqueued task completed.
   */
  whenIdle(): Promise<void> {
    return this.tail;
  }

  /** Disarm local cancellation immediately before giving a message to the host. */
  handingOff(id: string): void {
    const item = this.tracked.get(id);
    if (item) delete item.cancelPreparation;
  }

  cancel(id: string): boolean {
    const item = this.tracked.get(id);
    if (!item || item.cancelled || (item.state === 'running' && !item.cancelPreparation?.())) return false;
    item.cancelled = true;
    item.onChange?.();
    return true;
  }

  /**
   * Replace the text of one still-queued staged prompt IN PLACE. Returns false
   * once the lane turn has started (the handoff already reads its draft) or
   * the id is unknown/cancelled. This is the staged counterpart of the Inbox
   * replace seam; it never drops and re-adds the FIFO slot.
   */
  editText(id: string, text: string): boolean {
    const item = this.tracked.get(id);
    if (item === undefined || item.cancelled || item.state !== 'queued') return false;
    if (item.text === undefined) return false;
    item.text = text;
    if (item.onTextEdit !== undefined) item.onTextEdit(text);
    else item.onChange?.();
    return true;
  }

  /** Current draft text of a staged prompt (queued or already handing off). */
  textOf(id: string): string | undefined {
    const item = this.tracked.get(id);
    if (item === undefined || item.cancelled) return undefined;
    return item.text;
  }

  /** Read-only live staging projection. DSH Inbox owns work after handoff. */
  snapshot(): SubmitLaneTrackedItem[] {
    return [...this.tracked.entries()]
      .filter(([, item]) => !item.cancelled)
      .map(([id, item]) => ({
        id,
        state: item.state,
        ...(item.hasImages ? { hasImages: true } : {}),
        ...(item.cancelPreparation && item.state === 'running' ? { cancellable: true } : {}),
        ...(item.text === undefined ? {} : { text: item.text }),
      }));
  }
}
