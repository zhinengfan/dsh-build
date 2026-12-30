import { t } from '../i18n.js';
import { RESYNC_CONTROL_SEQ } from '../types.js';
import { stopInlineShells } from './inline-shell.js';
import { disposeEntrySurfaces, dropLiveEntry } from './live-entry.js';
import { buildResumePickerControlEvent, liveResumeSnapshot, releaseResumeSnapshot } from './resume-picker-runtime.js';
import { dropViewportCheckpoint } from './resume-viewport-runtime.js';
import { clearSessionWatermark, currentLiveEntryOf, liveTableOf } from './state.js';
import { pushControlNew } from './window-control.js';
import { releaseWorkspace } from './workspace-panel.js';
export function showReleasedWindow(ctx, state, logger) {
    const released = state.releasedWindow;
    if (!released || state.disposed)
        return;
    const notice = t(released.deleted ? 'resume.deleted' : 'resume.released', { id: released.sessionId });
    pushControlNew(state, {
        seq: RESYNC_CONTROL_SEQ, kind: 'session_released', control: true,
        payload: { ...released, notice },
    });
    void buildResumePickerControlEvent(ctx, state, notice, logger).then(event => {
        if (state.releasedWindow === released && !state.disposed)
            pushControlNew(state, event);
    }).catch(error => {
        if (error?.name !== 'AbortError')
            logger.warn(`[dsh-build-tui] released session picker: ${String(error)}`);
    });
}
/** Capture the handle, never just its reusable session ID. A transition
 * which has already disposed this exact handle owns its cleanup. */
async function releaseOne(ctx, state, logger, owner) {
    const { handle } = owner;
    const { agent } = handle;
    const sessionId = String(agent.session.id);
    if (state.transitionCoordinator?.inProgress)
        await state.transitionCoordinator.whenIdle();
    const side = 'detach' in owner ? owner : undefined;
    const detached = side && await side.detach();
    if (side && !detached)
        return;
    const pane = side ? detached?.pane : state;
    const entry = pane && liveTableOf(pane).get(sessionId);
    if (!side && entry !== owner)
        return;
    const selected = !!entry && pane === state && currentLiveEntryOf(state) === entry;
    const failures = detached?.failures ?? [];
    const attempt = async (fn) => {
        try {
            await fn();
        }
        catch (error) {
            failures.push(error);
        }
    };
    if (entry && pane && entry.handle === handle) {
        failures.push(...disposeEntrySurfaces(entry, { clear: true }));
        try {
            dropLiveEntry(pane, entry);
        }
        catch (error) {
            failures.push(error);
        }
        clearSessionWatermark(pane, sessionId);
        if (side)
            pane.disposed = true;
    }
    if (selected && state.deliveredWindow?.instance === entry?.instance && state.deliveredWindow) {
        state.releasedWindow = { ...state.deliveredWindow, deleted: false };
        releaseWorkspace(state);
        try {
            releaseResumeSnapshot(state);
        }
        catch (error) {
            failures.push(error);
        }
        await attempt(() => showReleasedWindow(ctx, state, logger));
    }
    else if (!state.disposed && state.deliveredWindow) {
        await attempt(() => pushControlNew(state, {
            seq: RESYNC_CONTROL_SEQ, kind: 'session_released', control: true,
            payload: { sessionId, instance: entry?.instance ?? null, deleted: false,
                ...(side ? { parent: side.parent.id, opening: side.opening } : {}) },
        }));
    }
    // Complete every step even if an earlier cleanup failed. In particular,
    // losing the terminal or the flush proof must not leave a writer behind.
    if (pane) {
        await attempt(() => stopInlineShells(pane, sessionId));
        await attempt(() => pane.userTerminal?.close(agent));
    }
    await attempt(() => agent.cancel({ kind: 'disposed' }));
    await attempt(() => agent.whenIdle());
    if (entry?.handle === handle)
        await attempt(() => entry.submitLane.whenIdle());
    await attempt(async () => {
        if (!await state.sessions?.flush(agent.session))
            throw new Error(`Flush unproven for ${sessionId}`);
    });
    await attempt(() => handle.dispose());
    if (failures.length)
        throw new AggregateError(failures, `Session release failed for ${sessionId}`);
}
/** One subscription for the entire plugin, including hidden drawers. The
 * workspace owns the deadline and the deletion verdict. We return only
 * the result of releasing our intersection, even when that result is late. */
export function bindSessionRelease(ctx, state, logger) {
    const releases = state.releases ??= new Map();
    ctx.on('workspace/session-stop', async ({ sessionIds }) => {
        const named = new Set(sessionIds);
        const tasks = new Set();
        // Repeated broadcasts during the same release join its captured
        // handle. They must not pick up a replacement with the same ID.
        for (const [handle, task] of releases) {
            if (named.delete(handle.agent.session.id))
                tasks.add(task);
        }
        const owners = [...liveTableOf(state).values(), ...state.sideChats?.owned() ?? []];
        for (const owner of owners) {
            const { handle } = owner;
            if (!named.has(handle.agent.session.id) || releases.has(handle))
                continue;
            if (state.disposed) {
                if (state.teardownRun)
                    tasks.add(state.teardownRun.then(result => {
                        if (!result.ok)
                            throw new Error('Shutdown could not prove session durability');
                    }));
                continue;
            }
            const task = Promise.resolve().then(() => releaseOne(ctx, state, logger, owner))
                .finally(() => releases.delete(handle));
            releases.set(handle, task);
            tasks.add(task);
        }
        const failures = (await Promise.allSettled(tasks)).filter(result => result.status === 'rejected');
        if (failures.length)
            throw new AggregateError(failures.map(result => result.reason), 'Session release failed');
    });
    ctx.on('workspace/session-deleted', ({ sessionIds }) => {
        if (state.disposed)
            return;
        const gone = new Set(sessionIds);
        for (const id of gone)
            dropViewportCheckpoint(id);
        const released = state.releasedWindow;
        if (released && !released.deleted && gone.has(released.sessionId)) {
            state.releasedWindow = { ...released, deleted: true };
            showReleasedWindow(ctx, state, logger);
        }
        else {
            const snapshot = liveResumeSnapshot(state);
            if (!snapshot || !([...gone].some(id => snapshot.records.has(id))
                || snapshot.lastCandidates.some(row => gone.has(row.sessionId))))
                return;
            const window = state.deliveredWindow;
            void buildResumePickerControlEvent(ctx, state, undefined, logger).then(event => {
                if (window === state.deliveredWindow)
                    pushControlNew(state, event);
            }).catch(error => {
                if (error?.name !== 'AbortError')
                    logger.warn(`[dsh-build-tui] deleted session picker: ${String(error)}`);
            });
        }
    });
}
//# sourceMappingURL=session-release.js.map