import { deliveryAllowed, deliveryToken } from '../runtime/session-transition.js';
import { pushCommandResult } from '../lifecycle.js';
import { cancelQueueItem, clearUnclaimedQueue, editQueueItem, sendNowQueueItem, steerQueueItem, syncQueueItemEdit, viewQueueItem, } from '../runtime/queue-actions.js';
import { pushControlNew } from '../runtime/window-control.js';
import { isUserQueueRow } from '../runtime/submission-queue.js';
import { abortInlineShellForSession } from '../runtime/inline-shell.js';
import { RESYNC_CONTROL_SEQ } from '../types.js';
import { t } from '../i18n.js';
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
/** Append counts for already-claimed rows and rows that could not be removed. */
function withQueueSuffix(base, claimed, failed) {
    let text = base;
    if (claimed > 0) {
        text += ` · ${t('queue.claimed_skipped').replace('{n}', String(claimed))}`;
    }
    if (failed > 0) {
        text += ` · ${t('queue.unprocessed').replace('{n}', String(failed))}`;
    }
    return text;
}
export function handleQueueRowAction(state, action) {
    switch (action.type) {
        case 'queue-cancel': {
            const cancelled = cancelQueueItem(state, action.submissionId);
            pushCommandResult(state, cancelled ? t('queue.cancelled') : t('queue.gone'), cancelled ? 'success' : 'warning');
            break;
        }
        case 'queue-steer': {
            const steered = steerQueueItem(state, action.submissionId);
            pushCommandResult(state, steered ? t('queue.steered') : t('queue.not_steerable'), steered ? 'success' : 'warning');
            break;
        }
        case 'queue-edit': {
            // queue live edit: resolve the CURRENT row text (staged lane
            // draft or Inbox content) and let Rust load it into the composer. Every
            // subsequent keystroke is written back by `queue-edit-sync`; this action
            // itself never mutates the queue.
            const resolved = editQueueItem(state, action.submissionId);
            if (!resolved) {
                pushCommandResult(state, t('queue.not_editable'), 'warning');
            }
            break;
        }
        case 'queue-edit-sync': {
            // Write the composer's current text to the same queue row in place.
            // No toast per keystroke. The host is the only authority on the result:
            // every result carries the Rust write sequence so a late `gone` from an
            // older keystroke cannot overwrite a newer success; only a final write
            // that really changed the row says "updated".
            const result = syncQueueItemEdit(state, action.submissionId, action.text ?? '');
            const revision = typeof action.revision === 'number' ? action.revision : undefined;
            pushControlNew(state, {
                seq: RESYNC_CONTROL_SEQ,
                kind: 'queue_edit_sync_result',
                payload: {
                    id: action.submissionId,
                    status: result,
                    ...(revision === undefined ? {} : { seq: revision }),
                },
                control: true,
            });
            // A final write that changed the row is `final-changed`; it may be
            // host-deduped to `unchanged` because the last keystroke already landed.
            // Both cases are a real edit and get the success toast; an untouched
            // edit (`scope: 'final'`) stays silent even when the row already holds
            // the text.
            const changedFinal = action.scope === 'final' || action.scope === 'final-changed';
            if (changedFinal
                && (result === 'updated' || (result === 'unchanged' && action.scope === 'final-changed'))) {
                pushCommandResult(state, t('queue.updated'), 'success');
            }
            break;
        }
        case 'queue-view': {
            // large messages keep their full text out of the
            // snapshot; resolve it once and push the read-only viewer payload.
            const resolved = viewQueueItem(state, action.submissionId);
            if (!resolved) {
                pushCommandResult(state, t('queue.not_viewable'), 'warning');
            }
            break;
        }
        default:
            return false;
    }
    return true;
}
async function requestQueueWake(state, logger, action) {
    const target = queueActionTarget(state, action);
    if (!target.ok)
        return rejectStaleQueueAction(state, logger, action);
    const { agent } = target;
    if (state.pendingQueueWake === agent)
        return;
    const stopEpoch = state.submitLane.stopEpoch(agent);
    state.pendingQueueWake = agent;
    try {
        if (state.submitLane.snapshot().length)
            await state.submitLane.whenIdle();
        const current = queueActionTarget(state, action);
        if (!current.ok || current.agent !== agent) {
            return rejectStaleQueueAction(state, logger, action);
        }
        if (state.submitLane.stopEpoch(agent) !== stopEpoch) {
            pushCommandResult(state, t('queue.resume_stopped'), 'warning');
        }
        else if (agent.status !== 'idle') {
            pushCommandResult(state, t('queue.resume_running'), 'warning');
        }
        else if (!agent.inbox.nextStep.some(isUserQueueRow) && !agent.inbox.nextTurn.some(isUserQueueRow)) {
            pushCommandResult(state, t('queue.resume_none'), 'warning');
        }
        else {
            agent.wake();
            pushCommandResult(state, t('queue.resume_requested'), 'success');
        }
    }
    catch {
        pushCommandResult(state, t('queue.resume_failed'), 'error');
    }
    finally {
        if (state.pendingQueueWake === agent)
            delete state.pendingQueueWake;
    }
}
export function handleQueueBulkAction(state, logger, action) {
    switch (action.type) {
        case 'queue-resume-unclaimed':
            void requestQueueWake(state, logger, action);
            break;
        case 'queue-clear-unclaimed': {
            // clear only what has not started (staged lane drafts + unclaimed
            // USER `next-turn` rows). Claimed/started rows and host context
            // injections stay and are reported. Same window stamp guard as resume.
            const target = queueActionTarget(state, action);
            if (!target.ok) {
                rejectStaleQueueAction(state, logger, action);
                break;
            }
            const cleared = clearUnclaimedQueue(state, { agent: target.agent });
            const total = cleared.staged + cleared.host;
            const injectedSuffix = cleared.injected > 0
                ? ` · ${t('queue.injected_kept').replace('{n}', String(cleared.injected))}`
                : '';
            if (total === 0 && cleared.failed > 0) {
                // Every attempted removal was refused/threw: never claim "nothing to
                // clear" over a real failure.
                pushCommandResult(state, t('queue.clear_failed_all').replace('{n}', String(cleared.failed)) + injectedSuffix, 'error', true);
            }
            else if (total === 0 && cleared.claimed > 0) {
                pushCommandResult(state, t('queue.clear_none_claimed').replace('{n}', String(cleared.claimed)) + injectedSuffix, 'warning');
            }
            else if (total === 0) {
                pushCommandResult(state, t('queue.clear_none') + injectedSuffix, 'warning');
            }
            else {
                pushCommandResult(state, withQueueSuffix(t('queue.clear_done').replace('{n}', String(total)), cleared.claimed, cleared.failed) + injectedSuffix, cleared.failed > 0 ? 'warning' : 'success', cleared.failed > 0);
            }
            break;
        }
        case 'queue-send-now': {
            // [Send now] —— 官方 seam 组合立即派发（运行中
            // remove+steer / 空闲 remove+followup）。回执按 dispatch 后的实际
            // 落点与 Inbox 证据给出：next-step 报合并，next-turn 只说「已排入队列」
            // （next-turn 是尾插 FIFO，不承诺是下一回合）；失败区分仍在队列、已被
            // 取消、无法确认（不写回）与写回失败，空闲恢复额外说明不会自唤醒。
            const sent = sendNowQueueItem(state, action.submissionId);
            if (sent.status === 'failed') {
                logger.warn(`[dsh-build-tui] queue send-now failed (${sent.outcome}): ${sent.cause}`);
            }
            if (sent.status === 'sent') {
                pushCommandResult(state, t(sent.mode === 'steer' ? 'queue.sent_steer' : 'queue.sent_followup'), 'success');
            }
            else if (sent.status === 'gone') {
                pushCommandResult(state, t('queue.not_sent'), 'warning');
            }
            else {
                const key = sent.outcome === 'restored'
                    ? sent.idleRestored === true
                        ? 'queue.send_failed_restored_idle'
                        : 'queue.send_failed_restored'
                    : sent.outcome === 'discarded'
                        ? 'queue.send_failed_discarded'
                        : sent.outcome === 'uncertain'
                            ? 'queue.send_failed_uncertain'
                            : 'queue.send_failed_lost';
                pushCommandResult(state, t(key), sent.outcome === 'restored' || sent.outcome === 'discarded' ? 'warning' : 'error', sent.outcome === 'uncertain' || sent.outcome === 'lost');
            }
            break;
        }
        default:
            return false;
    }
    return true;
}
export function handleCancelAction(state, logger, action, agent) {
    switch (action.type) {
        case 'cancel': {
            if (agent === null)
                return true;
            if (action.sessionId !== undefined && action.sessionId !== String(agent.id))
                return true;
            state.submitLane.markStopped(agent);
            abortInlineShellForSession(state, String(agent.id));
            agent.cancel({ kind: 'user' }, { keepInbox: true });
            logger.info('[dsh-build-tui] cancel requested (inbox preserved)');
            break;
        }
        default:
            return false;
    }
    return true;
}
//# sourceMappingURL=queue.js.map