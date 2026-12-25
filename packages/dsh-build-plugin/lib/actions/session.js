import { switchIntoSession, transitionToFork } from '../runtime/session-transition.js';
import { buildRewindPickerControlEvent } from '../pickers.js';
import { pushCommandResult } from '../lifecycle.js';
import { mutateSessionFromPicker, liveResumeSnapshot, noteResumePickerHover, resumePickerLifeRegistered, pushResumeSearchResults, releaseResumeSnapshot, requestResumePickerLoadAll, runResumeSearch, } from '../runtime/resume-picker-runtime.js';
import { pushControlNew } from '../runtime/window-control.js';
import { RESYNC_CONTROL_SEQ } from '../types.js';
import { activeSessionOf } from '../runtime/state.js';
import { t } from '../i18n.js';
export function handleForkAction(ctx, config, state, logger, action) {
    switch (action.type) {
        case 'fork-apply': {
            // /fork 默认取最近的 turn/end，结束原因不限。时间线 f 只为成功回合
            // 提供显式截点。切换前重新校验会话、窗口代次和截点。
            if (state.disposed)
                return true;
            if (state.inputStopped || activeSessionOf(state) === null || state.sessions === null) {
                if (state.inputStopped) {
                    pushCommandResult(state, t('fork.switch_in_progress'), 'error');
                }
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
            void switchIntoSession(ctx, config, state, logger, targetSessionId)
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
        case 'resume-search': {
            // `/resume` 的全文搜索。Rust 每次提交查询都会
            // 发本动作；宿主先回一帧 `building`（首次搜索要建索引，面板必须显示
            // loading），再用官方 `ctx.sessionQuery.searchSessions` 的结果回推。
            // 取消：abort 上一查询 + (query, revision) 双条件丢弃旧结果。
            const query = typeof action.query === 'string' ? action.query.trim() : '';
            // （optional 迁移，处理端半边）：revision 是必填同源 token ——
            // 缺失不再默认成当前值（那会让无 token 的请求永远命中），过期即丢。
            // 生成端的必填化随 dto.rs 切片同批落地。
            const revision = typeof action.revision === 'number' ? action.revision : Number.NaN;
            // 判据是**最后一个已落地帧**的动作/搜索令牌（Rust 当前持有的也是它），
            // 不是动作构建开始时预留的 `state.resumePickerRevision`：动作重推的全量
            // gather 在飞、或该构建异常失败时，面板仍停在上一个有效 revision，搜索
            // 必须继续可用（预留号只服务构建自己的 `myRevision`）。
            const live = liveResumeSnapshot(state);
            if (live === undefined && resumePickerLifeRegistered(state)) {
                // 寿命已 close/apply/reset：迟到的搜索不得在没有面板时再起一趟。
                logger.info('[dsh-build-tui] resume search dropped: the picker life has closed');
                return true;
            }
            const appliedRevision = live?.revision ?? state.resumePickerRevision;
            if (revision !== appliedRevision) {
                logger.info(`[dsh-build-tui] resume search dropped: stale or missing revision ${String(action.revision)}`);
                return true;
            }
            state.resumeSearch?.controller.abort();
            state.resumeSearch = null;
            if (query.length === 0) {
                // 清空查询 = 回到全量行表（零搜索调用）。
                pushResumeSearchResults(state, { query: '', revision, items: [] });
                return true;
            }
            const controller = new AbortController();
            state.resumeSearch = { query, revision, controller };
            // 立刻回一帧 building（首击建索引/检索中都有反馈，不装作卡死）。
            pushResumeSearchResults(state, { query, revision, items: [], building: true });
            void runResumeSearch(ctx, state, logger, query, revision, controller.signal);
            return true;
        }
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