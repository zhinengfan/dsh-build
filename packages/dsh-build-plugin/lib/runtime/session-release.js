import { t } from '../i18n.js';
import { RESYNC_CONTROL_SEQ } from '../types.js';
import { stopInlineShells } from './inline-shell.js';
import { disposeEntrySurfaces, dropLiveEntry } from './live-entry.js';
import { buildResumePickerControlEvent, releaseResumeSnapshot } from './resume-picker-runtime.js';
import { noteSessionDeletion } from './session-delete.js';
import { dropViewportCheckpoint } from './resume-viewport-runtime.js';
import { clearSessionWatermark, currentLiveEntryOf, liveTableOf } from './state.js';
import { pushControlNew } from './window-control.js';
import { releaseWorkspace } from './workspace-panel.js';
export function releasingSession(state, sessionId) {
    for (const handle of state.releases?.keys() ?? []) {
        if (String(handle.agent.session.id) === String(sessionId))
            return true;
    }
    return false;
}
export function showReleasedWindow(ctx, state, logger, background) {
    const released = state.releasedWindow;
    if (!released || state.disposed)
        return;
    const notice = background ?? t(released.deleted ? 'resume.deleted' : 'resume.released', { id: released.sessionId });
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
async function releaseOne(ctx, state, logger, owner, stopped) {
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
    // A failed switch can leave its still-published source unbound during rollback.
    const selected = !!entry && pane === state && state.deliveredWindow?.instance === entry.instance
        && (currentLiveEntryOf(state) === entry || state.activeSessionId === null);
    const failures = detached?.failures ?? [];
    const background = !side && state.sideChats?.detachParent(agent, stopped)
        ? t(selected ? 'side.background' : 'side.background_parent', { id: sessionId }) : undefined;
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
    if (selected && state.deliveredWindow) {
        const alreadyReleased = state.releasedWindow?.instance === entry?.instance;
        if (!alreadyReleased)
            state.releasedWindow = { ...state.deliveredWindow, deleted: false };
        releaseWorkspace(state);
        try {
            releaseResumeSnapshot(state);
        }
        catch (error) {
            failures.push(error);
        }
        if (!alreadyReleased || background)
            await attempt(() => showReleasedWindow(ctx, state, logger, background));
    }
    else if (!state.disposed && state.deliveredWindow) {
        await attempt(() => pushControlNew(state, {
            seq: RESYNC_CONTROL_SEQ, kind: 'session_released', control: true,
            payload: { sessionId, instance: entry?.instance ?? null, deleted: false,
                ...(side ? { parent: side.parentId, opening: side.opening } : {}) },
        }));
        if (background)
            await attempt(() => pushControlNew(state, {
                seq: RESYNC_CONTROL_SEQ, kind: 'command_result', control: true,
                payload: { text: background, toast: true, outcome: 'warning' },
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
        const stopped = new Set(sessionIds);
        const named = new Set(stopped);
        const tasks = new Set();
        // Repeated broadcasts during the same release join its captured
        // handle. They must not pick up a replacement with the same ID.
        for (const [handle, task] of releases) {
            if (named.delete(handle.agent.session.id))
                tasks.add(task);
        }
        const release = (owner) => {
            const { handle } = owner;
            if (!named.has(handle.agent.session.id))
                return;
            const previous = releases.get(handle);
            if (previous) {
                tasks.add(previous);
                return;
            }
            if (state.disposed) {
                if (state.teardownRun)
                    tasks.add(state.teardownRun.then(result => {
                        if (!result.ok)
                            throw new Error('Shutdown could not prove session durability');
                    }));
                return;
            }
            const task = Promise.resolve().then(() => releaseOne(ctx, state, logger, owner, stopped))
                .finally(() => {
                if ('detach' in owner)
                    owner.released();
                releases.delete(handle);
            });
            releases.set(handle, task);
            tasks.add(task);
        };
        for (const owner of liveTableOf(state).values())
            release(owner);
        for (const owner of state.sideChats?.owned() ?? [])
            release(owner);
        const creating = [...state.sideChats?.creating(named) ?? []];
        if (creating.length) {
            tasks.add(Promise.all(creating).then(async () => {
                const late = [...state.sideChats?.owned() ?? []].filter(side => named.has(side.handle.agent.id));
                for (const side of late)
                    release(side);
                await Promise.all(late.map(side => releases.get(side.handle)));
            }));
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
        noteSessionDeletion(state, sessionIds);
    });
}
//# sourceMappingURL=session-release.js.map