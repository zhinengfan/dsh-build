/**
 * Serialized FIFO of one-shot submit tasks. `enqueue` never rejects the
 * caller and never wedges the lane: a throwing task is reported and the next
 * task still runs.
 */
export class SubmitLane {
    tail = Promise.resolve();
    admissions = new WeakMap();
    /** Stop and wake intent belong to one live driver, never to a session ID. */
    admission(agent) {
        let state = this.admissions.get(agent);
        if (!state) {
            state = { stopEpoch: 0, turn: 0 };
            this.admissions.set(agent, state);
        }
        if (agent.status === 'idle' && state.stop === 'stopping')
            state.stop = 'stopped';
        // Maintenance is publicly idle. Only unlock an invoked wake on idle
        // if we observed its turn start, or a newer turn replaces it below.
        if (agent.status === 'idle' && state.wake?.started)
            delete state.wake;
        if (agent.status === 'running' && state.stop === 'stopped')
            delete state.stop;
        return state;
    }
    stamp(agent) {
        const { stopEpoch, turn } = this.admission(agent);
        return { stopEpoch, turn };
    }
    stopEpoch(agent) {
        return this.admission(agent).stopEpoch;
    }
    markStopped(agent) {
        const state = this.admission(agent);
        state.stopEpoch++;
        state.stop = agent.status === 'running' ? 'stopping' : 'stopped';
        delete state.wake;
    }
    /** A subsequent turn may start without an intermediate idle notification. */
    turnStarted(agent) {
        const state = this.admission(agent);
        state.turn++;
        delete state.stop;
        delete state.wake;
    }
    canSteer(agent) {
        return agent.status === 'running' && this.admission(agent).stop === undefined;
    }
    tracked = new Map();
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
    enqueue(live, task, onError, onDrop, tracking) {
        const trackedId = tracking?.id.trim() === '' ? undefined : tracking?.id;
        if (trackedId !== undefined) {
            if (this.tracked.has(trackedId))
                throw new Error(`duplicate SubmitLane id: ${trackedId}`);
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
        this.tail = run.then(() => undefined, (error) => {
            onError(error);
            return undefined;
        });
    }
    /**
     * Drain: resolve when the current tail of the lane settles.
     * Does NOT swallow task errors (onError handles those); this just awaits
     * the FIFO so a caller can be sure every enqueued task completed.
     */
    whenIdle() {
        return this.tail;
    }
    /** Disarm local cancellation immediately before giving a message to the host. */
    handingOff(id) {
        const item = this.tracked.get(id);
        if (item)
            delete item.cancelPreparation;
    }
    cancel(id) {
        const item = this.tracked.get(id);
        if (!item || item.cancelled || (item.state === 'running' && !item.cancelPreparation?.()))
            return false;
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
    editText(id, text) {
        const item = this.tracked.get(id);
        if (item === undefined || item.cancelled || item.state !== 'queued')
            return false;
        if (item.text === undefined)
            return false;
        item.text = text;
        if (item.onTextEdit !== undefined)
            item.onTextEdit(text);
        else
            item.onChange?.();
        return true;
    }
    /** Current draft text of a staged prompt (queued or already handing off). */
    textOf(id) {
        const item = this.tracked.get(id);
        if (item === undefined || item.cancelled)
            return undefined;
        return item.text;
    }
    /** Read-only live staging projection. DSH Inbox owns work after handoff. */
    snapshot() {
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
//# sourceMappingURL=submit-lane.js.map