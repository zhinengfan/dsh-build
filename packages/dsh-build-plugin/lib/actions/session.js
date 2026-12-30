import { runWorkspaceAction } from '../runtime/workspace-panel.js';
import { runSessionDelete } from '../runtime/session-delete.js';
import { switchIntoSession, transitionToFork } from '../runtime/session-transition.js';
import { buildRewindPickerControlEvent } from '../pickers.js';
import { pushCommandResult } from '../lifecycle.js';
import { mutateSessionFromPicker, liveResumeSnapshot, noteResumePickerHover, releaseResumeSnapshot, requestResumePickerLoadAll, runResumeSearch, } from '../runtime/resume-picker-runtime.js';
import { acceptsNativeAction, pushControlNew } from '../runtime/window-control.js';
import { RESYNC_CONTROL_SEQ } from '../types.js';
import { activeSessionOf } from '../runtime/state.js';
import { t } from '../i18n.js';
export function handleForkAction(ctx, config, state, logger, action) {
    switch (action.type) {
        case 'fork-apply': {
            if (state.disposed)
                return true;
            if (state.inputStopped || activeSessionOf(state) === null || state.sessions === null) {
                if (state.inputStopped) {
                    pushCommandResult(state, t('fork.switch_in_progress'), 'error');
                }
                return true;
            }
            if (action.scope !== 'timeline' || !Number.isSafeInteger(action.boundary)
                || action.origin?.pane !== 'main' || !acceptsNativeAction(state, action)) {
                pushCommandResult(state, t('fork.stale_identity'), 'error');
                return true;
            }
            void transitionToFork(ctx, config, state, logger, action.boundary, { identity: action }).catch((error) => {
                logger.error(`[dsh-build-tui] branch transition crashed: ${error instanceof Error ? error.stack ?? error.message : String(error)}`);
                if (!state.disposed && state.inputStopped) {
                    pushCommandResult(state, t('fork.switch_in_progress'), 'error');
                }
            });
            break;
        }
        default:
            return false;
    }
    return true;
}
export function handleResumeOrRewindAction(ctx, config, state, logger, action) {
    switch (action.type) {
        case 'resume-delete':
            void runSessionDelete(ctx, state, logger, action).catch(error => logger.error(`[dsh-build-tui] delete response failed: ${String(error)}`));
            return true;
        case 'resume-workspace':
        case 'workspace':
            void runWorkspaceAction(ctx, config, state, logger, action).catch(error => logger.error(`[dsh-build-tui] workspace request failed: ${String(error)}`));
            break;
        case 'rewind-open': {
            // 用户打开 rewind picker（/rewind、/undo 命令或 Esc Esc）。
            // 守卫：未 disposed 且 session 存在时推送 rewind_picker 控制事件。
            if (state.disposed || activeSessionOf(state) === null)
                return true;
            pushControlNew(state, buildRewindPickerControlEvent(state));
            break;
        }
        case 'rewind-apply': {
            // 回退沿用普通分支切换流程，复制到所选 turn/end（含该事件）。
            // 已中止或失败的回合也可选，仍在进行的回合没有截点。
            if (state.disposed)
                return true;
            if (state.inputStopped || activeSessionOf(state) === null || state.sessions === null) {
                if (state.inputStopped) {
                    pushCommandResult(state, t('fork.switch_in_progress'), 'error');
                }
                return true;
            }
            if (!Number.isSafeInteger(action.boundary)
                || action.origin?.pane !== 'main' || !acceptsNativeAction(state, action)) {
                pushCommandResult(state, t('fork.stale_identity'), 'error');
                return true;
            }
            void transitionToFork(ctx, config, state, logger, action.boundary, { identity: action, entry: 'rewind' }).catch((error) => {
                logger.error(`[dsh-build-tui] rewind transition crashed: ${error instanceof Error ? error.stack ?? error.message : String(error)}`);
                if (!state.disposed && state.inputStopped) {
                    pushCommandResult(state, t('fork.switch_in_progress'), 'error');
                }
            });
            break;
        }
        case 'resume-apply': {
            // Always acknowledge the Rust modal admission latch, including rejected
            // targets and pre-transition failures. The reset alone does not unlock
            // input: its draft must be installed before the next key is consumed.
            if (state.restartBusy)
                return true;
            // apply 结束该次打开寿命 —— Enter 已关模态，提交与拒绝都
            // 走到这里释放（in-flight 搜索随之 abort，迟到回推自此被拒）。
            releaseResumeSnapshot(state);
            const targetSessionId = action.sessionId;
            // （四）: the picker has no "new session" row any
            // more, so a missing/empty id is a malformed (or stale-binary) payload.
            // It is REJECTED — never re-interpreted as "create a session", which is
            // how an old action could still conjure an artifact behind the UI's back.
            if (typeof targetSessionId !== 'string' || targetSessionId.length === 0) {
                logger.warn('[dsh-build-tui] resume-apply without a sessionId rejected (the new-session row is retired; /new owns session creation)');
                pushCommandResult(state, t('resume.missing_id'), 'error');
                pushControlNew(state, {
                    seq: RESYNC_CONTROL_SEQ, kind: 'resume_complete', payload: {}, control: true,
                });
                return true;
            }
            void switchIntoSession(ctx, config, state, logger, targetSessionId, undefined, action.values)
                .catch((error) => logger.error(`[dsh-build-tui] resume switch crashed: ${String(error)}`))
                .then((receipt) => pushControlNew(state, {
                seq: RESYNC_CONTROL_SEQ, kind: 'resume_complete',
                payload: receipt === undefined ? {} : {
                    sessionId: receipt.targetSessionId, generation: receipt.generation,
                },
                control: true,
            }));
            break;
        }
        case 'resume-search':
            void runResumeSearch(ctx, state, action);
            return true;
        case 'resume-archive':
        case 'resume-unarchive':
        case 'resume-pin':
        case 'resume-unpin':
        case 'resume-toggle-pin':
            void mutateSessionFromPicker(ctx, state, logger, action).catch(error => logger.error(`[dsh-build-tui] ${action.type} failed: ${error instanceof Error ? error.stack ?? error.message : String(error)}`));
            return true;
        case 'resume-hover': {
            noteResumePickerHover(state, action.sessionId);
            break;
        }
        case 'resume-load-all': {
            // 按需全量加载：Rust 只在面板首次落在「全部/已归档」且剩余行
            // 仍在加载时发一次；这里启动延后的全语料加载。重复/异寿命请求无效果。
            void requestResumePickerLoadAll(state, logger, action).catch((error) => logger.error(`[dsh-build-tui] resume-load-all crashed: ${String(error)}`));
            break;
        }
        case 'resume-close': {
            // 只终止该次打开的寿命 —— 释放呈现 snapshot、abort
            // 在飞搜索、拒绝迟到的回推与请求；零 session/偏好/宿主实体修改。Rust
            // 仅在真正关模态时发一次（搜索行的分层 Esc 只清 query/离焦、不发；
            // 切换会话由 resume-apply 结束、不双发；对**当前会话**按 Enter 只关闭
            // 面板，发 resume-close 而不重载 —— 面板交互统一后新增）。
            // 同 snapshot 的合法旧 revision 也关闭；不同 snapshot 的 close 忽略
            //（绝不销毁别人的寿命）。已销毁/未登记时幂等 no-op。
            const snapshot = liveResumeSnapshot(state);
            const closeSnapshotId = typeof action.snapshotId === 'number' ? action.snapshotId : undefined;
            if (snapshot !== undefined && closeSnapshotId !== undefined && closeSnapshotId !== snapshot.snapshotId) {
                logger.info('[dsh-build-tui] resume-close ignored: foreign snapshot id');
                return true;
            }
            releaseResumeSnapshot(state);
            return true;
        }
        default:
            return false;
    }
    return true;
}
//# sourceMappingURL=session.js.map