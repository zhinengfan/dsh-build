/**
 * dsh-build — serialized submit lane.
 *
 * The Rust TUI emits `submit` actions; image submits must first run official
 * DSH admission (`admitEncodedImages`), which is asynchronous. DSH queues
 * followups in CALL order, so a detached image admission lets a later text
 * submit call `agent.followup` first — the later prompt precedes the image
 * prompt, and multiple image submits can likewise reorder by admission
 * completion. This lane funnels EVERY user-message submit through one FIFO:
 * each task starts only after the previous one fully settled (for image
 * submits: admission completed AND the message content handed to
 * `agent.followup`), so followup call order is exactly action order.
 */

/** The agent face a queued task submits through (duck-typed for tests). */
export interface SubmitAgentLike {
  followup(message: unknown): void;
}

export type SubmitLaneState = 'queued' | 'running';

export interface SubmitLaneTrackedItem {
  id: string;
  state: SubmitLaneState;
  /** Mutable text of a not-yet-delivered prompt submission. */
  text?: string;
}

export interface SubmitLaneTracking {
  /** Stable UI identity. Empty ids are intentionally treated as untracked. */
  id: string;
  /** Synchronous projection hook after every state change. */
  onChange?: () => void;
  /** Called once after run/drop/error cleanup, after the item leaves snapshot. */
  onSettled?: () => void;
  /**
   * Mutable text of a staged prompt. Queue-row live editing updates this value
   * in place: the staged task reads it when its lane turn arrives, so the row
   * and the delivered message cannot diverge and the FIFO position is kept.
   */
  text?: string;
  /**
   * Receives every in-place text update. The owner uses it to update the task
   * closure AND refresh the queue snapshot, so a text edit produces exactly one
   * presentation refresh (no separate `onChange` churn per keystroke).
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
  private readonly tracked = new Map<
    string,
    {
      state: SubmitLaneState;
      cancelled: boolean;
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
   *   release the slot before `followup` was called).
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

  /** Cancel one not-yet-started tracked task. Running tasks are immutable here. */
  cancel(id: string): boolean {
    const item = this.tracked.get(id);
    if (item === undefined || item.state !== 'queued') return false;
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
        ...(item.text === undefined ? {} : { text: item.text }),
      }));
  }
}
