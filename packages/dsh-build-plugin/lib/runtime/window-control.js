import { randomUUID } from 'node:crypto';
import { RESYNC_CONTROL_SEQ, withSessionAddress } from '../types.js';
import { currentLiveEntryOf, currentSessionIdOf, liveTableOf } from './state.js';
/** Check the native callback against the published window, before routing
 * sessionId (which can instead be the target of a picker or member action). */
export function acceptsNativeAction(state, action) {
    if (state.disposed)
        return false;
    if (action.type === 'fatal' || action.type === 'terminal-copy-result' || action.type === 'resize'
        || (action.type === 'quit' && action.reason === 'hangup'))
        return true;
    const window = state.deliveredWindow;
    if (action.type === 'pick')
        return !window;
    // Gap repair belongs to the still-published model while a replacement loads.
    const entry = action.type === 'resync' && window ? liveTableOf(state).get(window.sessionId) : currentLiveEntryOf(state);
    const { origin, sideWindow } = action;
    if (state.releasedWindow && !entry && origin && window && origin.pane === 'main' && !sideWindow
        && origin.instance === window.instance && origin.sessionId === window.sessionId && origin.generation === window.generation) {
        return action.type === 'quit' || action.type === 'selection-copy' || action.type === 'copy'
            || action.type === 'resume-apply' || action.type === 'resume-hover' || action.type === 'resume-search'
            || action.type === 'resume-load-all' || action.type === 'resume-close'
            || (action.type === 'resume-delete' && (action.scope === 'refresh' || action.scope === 'cancel'))
            || (action.type === 'command-submit' && (/^\/(?:quit|exit)(?:[ \t\r\n]|$)/.test(action.line.trim())
                || (!action.images?.length && !action.files?.length && /^\/(?:resume|sessions|new|clear)$/.test(action.line.trim()))));
    }
    if (!origin || !entry || !window || !entry.instance || entry.instance !== window.instance
        || (state.releases?.has(entry.handle) && (action.type !== 'quit' || !!sideWindow || !!state.sideParent))
        || state.sideParent?.releases?.has(entry.handle)
        || origin.instance !== entry.instance || origin.sessionId !== entry.sessionId
        || origin.sessionId !== window.sessionId || origin.generation !== window.generation)
        return false;
    if (action.type === 'model-close' || action.type === 'model-pick-model' || action.type === 'model-apply') {
        if (!Number.isSafeInteger(action.snapshotId) || action.snapshotId < 1)
            return false;
        if (action.type !== 'model-close' && (!action.requestId || !Number.isSafeInteger(action.revision)))
            return false;
    }
    if (action.type === 'auxiliary-close' || action.type === 'auxiliary-refresh'
        || action.type === 'auxiliary-preview' || action.type === 'auxiliary-apply') {
        if (sideWindow || state.sideParent || !Number.isSafeInteger(action.snapshotId) || action.snapshotId < 1)
            return false;
        if ((action.type === 'auxiliary-apply' || action.type === 'auxiliary-preview')
            && (typeof action.requestId !== 'string' || !action.requestId.trim() || !Number.isSafeInteger(action.revision) || action.revision < 1))
            return false;
    }
    const member = action.type === 'member-submit' || action.type === 'member-rename' || action.type === 'member-cancel';
    if (origin.pane !== (member ? 'member' : sideWindow || state.sideParent ? 'side' : 'main'))
        return false;
    if (sideWindow && !state.sideChats?.accepts(entry.handle.agent, sideWindow))
        return false;
    if (member && (!action.childSessionId || (!sideWindow && (action.sessionId !== window.sessionId
        || action.generation !== window.generation))))
        return false;
    if (action.type === 'queue-edit' || action.type === 'queue-edit-sync' || action.type === 'queue-view'
        || action.type === 'queue-cancel' || action.type === 'queue-steer' || action.type === 'queue-send-now') {
        return !!action.submissionId && Number.isSafeInteger(action.snapshotId) && action.snapshotId > 0
            && (action.type !== 'queue-edit-sync' || (Number.isSafeInteger(action.revision) && action.revision > 0));
    }
    if (action.type === 'shell-execute' && !sideWindow && action.sessionId !== window.sessionId)
        return false;
    if (action.type === 'submit' || action.type === 'command-submit' || action.type === 'shell-execute'
        || action.type === 'submission-model' || action.type === 'submission-check' || action.type === 'submission-cancel'
        || action.type === 'member-submit' || action.type === 'member-rename') {
        return typeof action.submissionId === 'string' && action.submissionId.length > 0
            && typeof action.attempt === 'number' && Number.isSafeInteger(action.attempt) && action.attempt > 0;
    }
    return true;
}
export function bindRequest(owner, kind, callId) {
    return {
        sessionId: owner.sessionId, instance: owner.instance, kind,
        requestId: `${kind === 'approval' ? 'ap' : 'q'}-${randomUUID()}`, revision: 1,
        ...(callId === undefined ? {} : { callId }),
    };
}
export function requestControl(kind, { sessionId, instance, requestId, revision, callId }, fields) {
    return {
        seq: RESYNC_CONTROL_SEQ, sessionId, kind, control: true,
        payload: { ...fields, instance, requestId, revision, ...(callId === undefined ? {} : { callId }) },
    };
}
/** A response must name the exact owner, nonce and revision of the live
 * callback or authorized record. A display change alone cannot settle it. */
export function matchesRequest(request, action) {
    if (!action.origin || !request.instance || !request.sessionId || !request.requestId
        || request.instance !== action.origin.instance || request.sessionId !== action.origin.sessionId
        || !Number.isSafeInteger(request.revision) || request.revision < 0)
        return false;
    switch (action.type) {
        case 'approve':
        case 'deny':
        case 'question-answer':
        case 'plan-review-decision': {
            const kind = action.type === 'question-answer' ? 'question'
                : action.type === 'plan-review-decision' ? 'plan-review' : 'approval';
            if (action.type === 'plan-review-decision' && action.sessionId !== request.sessionId)
                return false;
            return request.kind === kind && request.requestId === action.requestId && request.revision === action.revision
                && request.callId === action.approvalKey;
        }
        default: return false;
    }
}
/** 单一 control 推送出口（tuiReady 门控，同 pushCommandResult 语义）。
 *
 * 出口盖章 —— 每条 control 事件离场前盖当前会话呈现地址
 * （幂等：已带址不覆盖）。command_result / status_snapshot / picker /
 * input_lock 等全部 control 出口都经此函数，一处盖章即全覆盖；无绑定会话
 * （boot picker 相、切换 dispose 窗口）不盖章，走两侧缺省语义（按当前
 * 活动会话处理）。 */
export function pushControlNew(state, event) {
    if (!state.disposed && state.native !== null && state.tuiReady) {
        const entry = currentLiveEntryOf(state);
        const window = state.deliveredWindow;
        if (!window && state.transitionCoordinator?.inProgress)
            return;
        if (window && ((entry && window.instance !== entry.instance)
            || (event.sessionId !== undefined && event.sessionId !== window.sessionId)))
            return;
        state.native.pushEvents([withSessionAddress(event, currentSessionIdOf(state) ?? state.releasedWindow?.sessionId)]);
    }
}
/** Monotonic lock request counter (unique per process; ids never reused). */
export const inputLockSeq = { value: 0 };
//# sourceMappingURL=window-control.js.map