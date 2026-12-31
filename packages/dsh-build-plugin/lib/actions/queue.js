import { deliveryAllowed, deliveryToken } from '../runtime/session-transition.js';
import { ownsSubmission } from '../runtime/submission-receipt.js';
import { pushCommandResult } from '../lifecycle.js';
import { cancelQueueItem, clearUnclaimedQueue, editQueueItem, sendNowQueueItem, currentQueueItems, pushQueueSnapshot, syncQueueItemEdit, viewQueueItem, } from '../runtime/queue-actions.js';
import { pushControlNew } from '../runtime/window-control.js';
import { clearableRows, isUserQueueRow } from '../runtime/submission-queue.js';
import { abortInlineShellForSession } from '../runtime/inline-shell.js';
import { RESYNC_CONTROL_SEQ } from '../types.js';
import { t } from '../i18n.js';
import { currentLiveEntryOf } from '../runtime/state.js';
function queueActionTarget(state, action) {
    const window = state.deliveredWindow;
    const token = deliveryToken(state);
    const entry = token.entry;
    if (typeof action.sessionId !== 'string' || action.sessionId.length === 0)
        return { ok: false };
    if (typeof action.generation !== 'number' || !Number.isSafeInteger(action.generation)) {
        return { ok: false };
    }
    if (state.disposed || state.inputStopped)
        return { ok: false };
    if (state.transitionCoordinator?.inProgress === true || state.restartBusy === true) {
        return { ok: false };
    }
    if (window === null || window.sessionId !== action.sessionId
        || window.generation !== action.generation)
        return { ok: false };
    if (entry === null || entry.sessionId !== action.sessionId || window.instance !== entry.instance)
        return { ok: false };
    if ((state.transitionCoordinator?.generation ?? 0) !== action.generation)
        return { ok: false };
    if (!deliveryAllowed(state, token))
        return { ok: false };
    return { ok: true, agent: entry.handle.agent };
}
/** Honest receipt when a whole-queue action is refused as stale/frozen. */
function rejectStaleQueueAction(state, logger, action) {
    logger.warn(`[dsh-build-tui] ${action.type} dropped: stale or frozen window`
        + ` (stamp=${String(action.sessionId)}#${String(action.generation)})`);
    pushCommandResult(state, t('queue.stale_window'), 'warning');
}
function refreshQueue(state) {
    try {
        pushQueueSnapshot(state);
    }
    catch { /* The next Inbox notification re-reads the projection. */ }
}
export function handleQueueRowAction(state, action) {
    switch (action.type) {
        case 'queue-cancel': {
            const cancelled = cancelQueueItem(state, action.submissionId, action.snapshotId);
            pushCommandResult(state, cancelled ? t('queue.cancelled') : t('queue.gone'), cancelled ? 'success' : 'warning');
            break;
        }
        case 'queue-edit':
            if (!editQueueItem(state, action.submissionId, action.snapshotId))
                pushCommandResult(state, t('queue.not_editable'), 'warning');
            break;
        case 'queue-edit-sync': {
            const entry = currentLiveEntryOf(state);
            const result = syncQueueItemEdit(state, action.submissionId, action.text, action.snapshotId);
            if (!entry || currentLiveEntryOf(state) !== entry)
                break;
            if (result !== 'updated' && result !== 'unchanged')
                refreshQueue(state);
            pushControlNew(state, {
                seq: RESYNC_CONTROL_SEQ,
                kind: 'queue_edit_sync_result',
                payload: {
                    id: action.submissionId, status: result, instance: entry.instance,
                    seq: action.revision,
                },
                control: true,
            });
            if (result === 'updated' && action.scope)
                pushCommandResult(state, t('queue.updated'), 'success');
            break;
        }
        case 'queue-view':
            if (!viewQueueItem(state, action.submissionId, action.snapshotId))
                pushCommandResult(state, t('queue.not_viewable'), 'warning');
            break;
        default:
            return false;
    }
    return true;
}
async function requestQueueWake(state, logger, action) {
    const target = queueActionTarget(state, action);
    if (!target.ok) {
        refreshQueue(state);
        return rejectStaleQueueAction(state, logger, action);
    }
    const { agent } = target;
    const token = deliveryToken(state);
    if (!token.entry)
        return;
    const lane = token.entry.submitLane;
    const warn = (text) => {
        if (deliveryAllowed(state, token))
            pushCommandResult(state, text, 'warning');
    };
    const admission = lane.admission(agent);
    if (admission.wake) {
        refreshQueue(state);
        return;
    }
    const { stopEpoch, turn } = admission;
    const request = { phase: 'pending' };
    admission.wake = request;
    let called = false;
    try {
        if (admission.stop === 'stopping' || lane.snapshot().length) {
            refreshQueue(state);
            if (admission.stop === 'stopping')
                await agent.whenIdle();
            while (admission.wake === request && lane.snapshot().length)
                await lane.whenIdle();
        }
        // The already-admitted wake waits for this driver's own staging only.
        // A later view must neither inherit the request nor receive its notices.
        if (!ownsSubmission(state, token.entry, agent, token.window)) {
            if (!state.disposed && currentLiveEntryOf(state) === token.entry
                && state.deliveredWindow?.instance === token.entry.instance)
                rejectStaleQueueAction(state, logger, action);
            return;
        }
        if (admission.stopEpoch !== stopEpoch) {
            warn(t('queue.resume_stopped'));
        }
        else if (admission.wake !== request || agent.status !== 'idle') {
            if (admission.wake === request)
                warn(t('queue.resume_running'));
        }
        else if (!agent.inbox.nextStep.some(isUserQueueRow) && !agent.inbox.nextTurn.some(isUserQueueRow)) {
            warn(t('queue.resume_none'));
        }
        else {
            called = true;
            agent.wake();
            request.phase = 'requested';
            // rc.2 can publish turn/start inside wake(). In that case the old
            // latch has already been retired. Keep one acknowledgement in the
            // queue until that turn settles, without a second, sticky toast.
            if (admission.turn !== turn && admission.stopEpoch === stopEpoch && !admission.wake) {
                admission.wake = { phase: 'requested', started: true };
            }
        }
    }
    catch {
        if (called)
            request.phase = 'unknown';
        warn(t('queue.resume_failed'));
    }
    finally {
        // Maintenance is publicly idle. Retain the latch even after wake()
        // returns, until there is a new turn, stop, or an empty queue.
        if (!called && admission.wake === request)
            delete admission.wake;
        if (currentLiveEntryOf(state) === token.entry)
            refreshQueue(state);
    }
}
export function handleQueueBulkAction(state, logger, action) {
    switch (action.type) {
        case 'queue-resume-unclaimed':
            void requestQueueWake(state, logger, action);
            break;
        case 'queue-clear-unclaimed': {
            const target = queueActionTarget(state, action);
            if (!target.ok) {
                rejectStaleQueueAction(state, logger, action);
                refreshQueue(state);
                break;
            }
            const rows = clearableRows(currentQueueItems(state));
            const expected = action.values?.rows;
            if (!Array.isArray(expected) || !rows.length || expected.length !== rows.length
                || rows.some((row, i) => row.id !== expected[i]?.id || row.revision !== expected[i]?.revision)) {
                refreshQueue(state);
                pushCommandResult(state, t('queue.clear_changed'), 'warning');
                break;
            }
            const lines = [];
            const cleared = clearUnclaimedQueue(state, {
                agent: target.agent, rows,
                report(row, result) {
                    lines.push((lines.length + 1) + '. ' + t(result === 'changed' ? 'queue.clear_skipped' : `queue.clear_${result}`) + ' · ' + row.summary);
                },
            });
            if (currentLiveEntryOf(state)?.handle.agent !== target.agent)
                break;
            const count = cleared.staged + cleared.host;
            const text = t('queue.clear_done', { n: count });
            pushCommandResult(state, lines.length === 1 ? lines[0] : text, count === rows.length ? 'success' : 'warning');
            if (lines.length > 1)
                pushControlNew(state, {
                    seq: RESYNC_CONTROL_SEQ, kind: 'queue_clear_result', control: true,
                    payload: { instance: currentLiveEntryOf(state).instance, title: text, text: lines.join('\n') },
                });
            break;
        }
        case 'queue-steer':
        case 'queue-send-now': {
            const entry = currentLiveEntryOf(state);
            const sent = sendNowQueueItem(state, action.submissionId, action.snapshotId);
            if (currentLiveEntryOf(state) !== entry)
                break;
            if (sent.status === 'sent') {
                pushCommandResult(state, t(sent.mode === 'steer' ? 'queue.sent_steer' : 'queue.sent_followup'), 'success');
            }
            else if (sent.status === 'gone') {
                refreshQueue(state);
                pushCommandResult(state, t('queue.not_steerable'), 'warning');
            }
            else {
                logger.warn('[dsh-build-tui] queue steer: ' + sent.outcome);
                const key = sent.beforeSteer ? 'queue.steer_not_called' : sent.outcome === 'restored'
                    ? sent.idleRestored ? 'queue.send_failed_restored_idle' : 'queue.send_failed_restored'
                    : sent.outcome === 'discarded' ? 'queue.send_failed_discarded'
                        : sent.outcome === 'uncertain' ? 'queue.send_failed_uncertain' : 'queue.send_failed_lost';
                const danger = sent.outcome === 'uncertain' || sent.outcome === 'lost';
                pushCommandResult(state, t(key), danger ? 'error' : 'warning', danger);
            }
            break;
        }
        default:
            return false;
    }
    return true;
}
export function handleCancelAction(state, logger, action, agent) {
    if (action.type !== 'cancel')
        return false;
    if (!agent || (action.sessionId !== undefined && action.sessionId !== String(agent.id)))
        return true;
    const entry = currentLiveEntryOf(state);
    if (entry?.handle.agent !== agent)
        return true;
    entry.submitLane.markStopped(agent);
    try {
        abortInlineShellForSession(state, String(agent.id));
    }
    finally {
        try {
            agent.cancel({ kind: 'user' }, { keepInbox: true });
        }
        finally {
            refreshQueue(state);
        }
    }
    logger.info('[dsh-build-tui] cancel requested (inbox preserved)');
    return true;
}
//# sourceMappingURL=queue.js.map