import { diffPickerAction } from '../runtime/diff-catalog.js';
import { runOrcaFile } from '../runtime/orca-file.js';
import { pushCommandResult } from '../lifecycle.js';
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
                entry.workSurfaces?.follow(action.jobId, action.requestId);
            return true;
        }
        case 'subagent-interrupt': {
            currentLiveEntryOf(state)?.workSurfaces?.interrupt(action.childSessionId);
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
        case 'approval-cancel': {
            // the user answered the pending approval node (allowed-once /
            // rejected), or cancelled the request (approval-cancel → DSH
            // 'cancelled': the tool is denied with an approval-cancelled reason
            // while the turn itself keeps going — grok permission-prompt Ctrl+C).
            const outcome = action.type === 'approve'
                ? 'allowed-once'
                : action.type === 'deny'
                    ? 'rejected'
                    : 'cancelled';
            const token = deliveryToken(state);
            if (!deliveryAllowed(state, token)) {
                logger.warn(`[dsh-build-tui] approval ${action.type} dropped: generation no longer current`);
                break;
            }
            // （审批归属）：应答按**当前投影会话**的桥执行 —— 切走后
            // stale UI 提交的异会话 answer 打空（桥内查无此 key → false，零
            // settle、零副作用；后台会话的待审批只能在其重新成为当前窗口时被
            // 应答，归属合同）。活会话表无登记（旧夹具/降级组合）时按平面
            // 镜像折算，行为与既有完全等价。
            const entry = currentLiveEntryOf(state);
            const decided = entry?.approvalAnswerer?.decide(action.approvalKey, outcome) ?? false;
            logger.info(`[dsh-build-tui] approval ${action.type} (${action.approvalKey}) decided=${decided}`);
            break;
        }
        case 'plan-review-decision': {
            const window = state.deliveredWindow;
            const token = deliveryToken(state);
            if (window?.sessionId === action.sessionId && window.generation === action.generation
                && token.entry?.sessionId === action.sessionId && deliveryAllowed(state, token)) {
                token.entry.questionBridge?.decidePlan(action.requestId, action.value, action.text, action.approvalKey);
            }
            break;
        }
        case 'question-answer': {
            // the user answered the pending Ask-User-Question.
            // generation delivery guard (final delivery boundary): a transition
            // that committed between the question and this answer must not route
            // the answer into the new binding.
            const token = deliveryToken(state);
            if (!deliveryAllowed(state, token)) {
                logger.warn(`[dsh-build-tui] question-answer dropped: generation no longer current`);
                break;
            }
            // （提问归属）：同审批 —— 按当前投影会话的桥执行；异会话
            // answer fail-closed（requestId 进程唯一 + 桥内查无即拒，不 settle
            // 任何后台表项）。
            const entry = currentLiveEntryOf(state);
            const answered = entry?.questionBridge?.answer(action.requestId, action.answers) ?? false;
            logger.info(`[dsh-build-tui] question-answer ${action.requestId} answered=${answered}`);
            break;
        }
        default:
            return false;
    }
    return true;
}
export function handleResyncAction(state, action) {
    switch (action.type) {
        case 'resync': {
            const window = state.deliveredWindow;
            if (window === null || window.sessionId !== action.sessionId || window.generation !== action.generation ||
                state.native === null || !state.tuiReady)
                return true;
            const entry = liveTableOf(state).get(window.sessionId);
            if (entry === undefined || entry.instance !== window.instance)
                return true;
            state.native.pushEvents([buildResyncEvent(entry.session, entry.toolPresenter, {
                    window, fromSeq: action.fromSeq, origin: 'rust-request',
                })]);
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