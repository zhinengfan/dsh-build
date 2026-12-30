import { diffPickerAction } from '../runtime/diff-catalog.js';
import { runOrcaFile } from '../runtime/orca-file.js';
import { pushCommandResult, reconcileWindow } from '../lifecycle.js';
import { deliveryAllowed, deliveryToken } from '../runtime/session-transition.js';
import { liveTableOf, currentLiveEntryOf } from '../runtime/state.js';
import { buildResyncEvent, requestQuit } from '../pickers.js';
import { handleTuiFatal, requestHangup } from '../runtime/teardown.js';
import { acceptsNativeAction, pushControlNew } from '../runtime/window-control.js';
import { claimSubmission } from '../runtime/submission-receipt.js';
import { runInlineShell } from '../runtime/inline-shell.js';
import { RESYNC_CONTROL_SEQ } from '../types.js';
import { t } from '../i18n.js';
export function handleWorkSurfaceAction(ctx, state, logger, action) {
    switch (action.type) {
        case 'diff-picker':
        case 'orca-file': {
            const agent = currentLiveEntryOf(state)?.handle.agent;
            if (!agent || state.disposed || state.inputStopped)
                return true;
            const token = deliveryToken(state);
            const cwd = (agent.ctx ?? ctx).get('workingDirectory')?.get(agent.session) ?? process.cwd();
            if (action.type === 'diff-picker') {
                void diffPickerAction(agent.session, cwd, action, event => {
                    if (deliveryAllowed(state, token))
                        pushControlNew(state, event);
                });
            }
            else {
                void runOrcaFile(action.scope, { ...action.values, path: action.text }, cwd)
                    .catch(() => ({ kind: 'error', text: t('orca.file.access', { path: action.text }) }))
                    .then(result => {
                    if (deliveryAllowed(state, token))
                        pushCommandResult(state, result.text, result.kind, true);
                });
            }
            return true;
        }
        case 'mcp':
            if (!state.disposed && !state.inputStopped)
                state.mcpDiagnostics?.action(action);
            return true;
        case 'fatal':
            void handleTuiFatal(ctx, state, logger, action);
            return true;
        case 'team-mode':
        case 'subagent-interrupt': {
            const entry = currentLiveEntryOf(state);
            if (state.inputStopped || state.sideParent || action.sideWindow || !entry || !acceptsNativeAction(state, action)
                || action.sessionId !== entry.sessionId || action.generation !== state.transitionCoordinator.generation)
                return true;
            if (action.type === 'team-mode')
                void entry.workSurfaces?.memberAction(action);
            else
                entry.workSurfaces?.interrupt(action.childSessionId);
            return true;
        }
        case 'member-submit':
        case 'member-cancel':
        case 'member-rename': {
            const work = currentLiveEntryOf(state)?.workSurfaces;
            if (state.disposed || state.inputStopped || work === null || work === undefined)
                return true;
            if (action.type === 'member-submit' || action.type === 'member-rename') {
                const receipt = claimSubmission(state, action);
                if (receipt)
                    void work.memberAction(action, receipt);
            }
            else {
                void work.memberAction(action);
            }
            return true;
        }
        case 'job-follow':
        case 'job-kill': {
            const entry = currentLiveEntryOf(state);
            if (state.inputStopped || !entry || !acceptsNativeAction(state, action)
                || action.sessionId !== entry.sessionId || action.generation !== state.transitionCoordinator.generation)
                return true;
            if (action.type === 'job-kill')
                entry.workSurfaces?.kill(action.jobId);
            else
                entry.workSurfaces?.follow(action.jobId, action.requestId, action.rowKey);
            return true;
        }
        case 'subagent-transcript-open': {
            const entry = currentLiveEntryOf(state);
            if (state.inputStopped || (action.sessionId !== undefined && action.sessionId !== entry?.sessionId)
                || (action.generation !== undefined && action.generation !== state.transitionCoordinator.generation))
                return true;
            void entry?.workSurfaces?.openTranscript(action.childSessionId);
            return true;
        }
        case 'subagent-transcript-close': {
            currentLiveEntryOf(state)?.workSurfaces?.closeTranscript(action.childSessionId);
            return true;
        }
        default:
            return false;
    }
}
export function handleWindowNoticeAction(logger, action) {
    switch (action.type) {
        case 'resize': {
            // Rust owns terminal geometry; nothing to do on the JS side.
            logger.debug(`[dsh-build-tui] resize ${action.cols}x${action.rows} (Rust-owned, no-op)`);
            break;
        }
        case 'pick': {
            // Retired seam (（四）): nothing in
            // production emits `pick` any more, and the arm no longer creates or
            // resumes a session — an old binary or a hand-made payload must not be
            // able to conjure a session behind the UI's back. The variant stays in
            // the action space (merge-extensible contract) so it can never hit the
            // unknown-action warn.
            logger.warn('[dsh-build-tui] pick action ignored (retired startup-picker seam; use /new / /resume)');
            break;
        }
        default:
            return false;
    }
    return true;
}
export function handleConfirmationAction(state, logger, action) {
    switch (action.type) {
        case 'approve':
        case 'deny':
        case 'plan-review-decision':
        case 'question-answer': {
            const token = deliveryToken(state);
            if (!acceptsNativeAction(state, action) || !deliveryAllowed(state, token))
                return true;
            if (action.type === 'plan-review-decision' && action.generation !== token.window?.generation)
                return true;
            const handled = action.type === 'approve' || action.type === 'deny'
                ? token.entry?.approvalAnswerer?.decide(action)
                : token.entry?.questionBridge?.respond(action);
            if (!handled)
                logger.debug('[dsh-build-tui] ignored stale or invalid interaction');
            return true;
        }
        default:
            return false;
    }
}
export function handleResyncAction(state, action) {
    switch (action.type) {
        case 'resync': {
            const window = state.deliveredWindow;
            if (window === null || window.sessionId !== action.sessionId || window.generation !== action.generation ||
                state.native === null || !state.tuiReady)
                return true;
            const entry = liveTableOf(state).get(window.sessionId);
            if (state.disposed || entry === undefined || entry.instance !== window.instance || entry.rebindActive)
                return true;
            const log = entry.session.snapshotEvents();
            state.native.pushEvents([buildResyncEvent(entry.session, entry.toolPresenter, {
                    window, fromSeq: action.fromSeq, origin: 'rust-request', log,
                })]);
            reconcileWindow(state, entry, log);
            break;
        }
        default:
            return false;
    }
    return true;
}
export function handleTerminalAction(ctx, state, logger, action, agent) {
    switch (action.type) {
        case 'side-decide':
            if (agent && action.sessionId === agent.id && action.generation === state.deliveredWindow?.generation) {
                state.sideChats?.decide(agent, action.requestId, action.scope);
            }
            return true;
        case 'side-open':
            if (agent && action.sessionId === agent.id && action.generation === state.deliveredWindow?.generation)
                state.sideChats?.open(agent);
            return true;
        case 'shell-execute': {
            if (state.disposed)
                return true;
            const receipt = claimSubmission(state, action);
            if (!receipt)
                return true;
            if (agent === null || action.sessionId !== agent.id) {
                receipt({
                    seq: RESYNC_CONTROL_SEQ, kind: 'shell-submit-rejected', control: true,
                    payload: { submissionId: action.submissionId, reason: t('terminal.session_changed') },
                });
                return true;
            }
            if (action.command.trim() !== '') {
                void runInlineShell(ctx, state, logger, agent, action, receipt);
            }
            else if (state.userTerminal) {
                state.userTerminal.open(agent, action, receipt);
            }
            else {
                receipt({
                    seq: RESYNC_CONTROL_SEQ, kind: 'shell-submit-rejected', control: true,
                    payload: { submissionId: action.submissionId, reason: t('terminal.session_changed') },
                });
            }
            break;
        }
        case 'user-terminal-input':
        case 'user-terminal-resize':
        case 'user-terminal-detach':
            state.userTerminal?.act(agent, action);
            break;
        case 'quit': {
            if (action.reason === 'hangup' && requestHangup(state, ctx.get('appExit')))
                return true;
            logger.info('[dsh-build-tui] quit requested by TUI');
            requestQuit(ctx, state, logger, action.values);
            break;
        }
        default:
            return false;
    }
    return true;
}
//# sourceMappingURL=surfaces.js.map