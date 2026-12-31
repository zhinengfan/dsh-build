import { SessionId, SessionSeq } from '@deepseek-ai/dsh-session';
import { buildForkPickerPayload } from '../fork.js';
import { t } from '../i18n.js';
import { enterChat, pushCommandResult } from '../lifecycle.js';
import { latestSessionTitle, persistedHeaderOf } from '../session-picker.js';
import { RESYNC_CONTROL_SEQ } from '../types.js';
import { describeTransitionError } from './agent-transition.js';
import { disposeChatWindowForSwitch, unbindChatWindow } from './live-entry.js';
import { resumeGuardHint } from './resume-picker-runtime.js';
import { dropViewportCheckpoint, readViewportPreview } from './resume-viewport-runtime.js';
import { recordSessionOpened } from './session-badges.js';
import { attachForkWorkspace, canFork, createAgentFork, ForkRefused } from './session-fork.js';
import { releasingSession, showReleasedWindow } from './session-release.js';
import { createOrResumeAgent, resolveStartupScreenModePayload, sessionResetEvent } from './session-startup.js';
import { activeSessionOf, clearSessionWatermark, currentLiveEntryOf, liveTableOf, } from './state.js';
import { handleTuiFatal } from './teardown.js';
import { inputLockSeq, pushControlNew } from './window-control.js';
import { SessionCreationError } from './workspace.js';
class SessionReleasing extends Error {
}
/**
 * 按已送达的窗口核对来源。日志在选择后可以继续增长，选择时的序号
 * 必须落在当前日志里，并覆盖所选回合。身份不匹配时先提示再返回 null。
 */
function admitBranchIdentity(state, identity) {
    const source = activeSessionOf(state);
    const stampedSession = identity.sessionId;
    if (source === null ||
        typeof stampedSession !== 'string' ||
        stampedSession.length === 0 ||
        stampedSession !== String(source.id)) {
        pushCommandResult(state, t('fork.stale_identity'), 'error');
        return null;
    }
    const delivered = state.deliveredWindow;
    const stampedGeneration = identity.generation;
    if (stampedGeneration === undefined) {
        if (delivered !== null || state.transitionCoordinator.generation !== 0) {
            pushCommandResult(state, t('fork.stale_identity'), 'error');
            return null;
        }
    }
    else if ((delivered !== null && delivered.sessionId !== stampedSession) ||
        stampedGeneration !== (delivered?.generation ?? 0)) {
        pushCommandResult(state, t('fork.stale_identity'), 'error');
        return null;
    }
    // 折取一次：revision 比对与调用方（admitForkBoundary）的 turns 需求共用。
    const payload = buildForkPickerPayload(source);
    if (typeof identity.projectionRevision !== 'number' ||
        !Number.isSafeInteger(identity.projectionRevision) ||
        identity.projectionRevision < 0 ||
        identity.projectionRevision > payload.projectionRevision) {
        pushCommandResult(state, t('fork.stale_revision'), 'error');
        return null;
    }
    return payload;
}
/**
 * 在冻结输入前同步校验截点。命令默认取最近的 turn/end，显式选择必须
 * 仍是当前日志中的 turn/end。没有可用截点时不启动切换。
 */
export function admitForkBoundary(state, requestedBoundary, identity) {
    const source = activeSessionOf(state);
    if (currentLiveEntryOf(state) === null || source === null || state.sessions === null)
        return null;
    // identity 校验内的折取结果直接复用，同一日志不折两次。
    const payload = identity === undefined
        ? buildForkPickerPayload(source)
        : admitBranchIdentity(state, identity);
    if (payload === null)
        return null;
    const turns = payload.turns;
    const boundary = requestedBoundary ?? turns.at(-1)?.boundary;
    if (boundary === undefined) {
        pushCommandResult(state, t('fork.no_boundary'), 'error');
        return null;
    }
    if (!turns.some((turn) => turn.boundary === boundary)) {
        pushCommandResult(state, t('fork.stale_boundary'), 'error');
        return null;
    }
    if (identity !== undefined &&
        typeof identity.projectionRevision === 'number' &&
        identity.projectionRevision < boundary) {
        pushCommandResult(state, t('fork.stale_revision'), 'error');
        return null;
    }
    return { boundary, turns, projectionRevision: payload.projectionRevision };
}
/** 普通分支与回退共用切换流程。`/fork` 复用同一次命令处理中的准入结果。 */
export async function transitionToFork(ctx, config, state, logger, requestedBoundary, opts) {
    const sourceEntry = currentLiveEntryOf(state);
    const sourceHandle = sourceEntry?.handle ?? null;
    const source = sourceEntry?.session ?? null;
    const sessions = state.sessions;
    if (state.disposed)
        return;
    if (sourceEntry === null || sourceHandle === null || source === null || sessions === null)
        return;
    // 没有可用的 turn/end 时同步拒绝，保留当前输入和窗口。
    const admission = opts?.admission ?? admitForkBoundary(state, requestedBoundary, opts?.identity);
    if (admission === null)
        return;
    const { boundary } = admission;
    const parentId = source.id;
    const sourceSettings = sourceEntry.configStore;
    const window = state.deliveredWindow;
    const generation = window?.generation;
    const instance = sourceEntry.instance;
    const current = () => !state.disposed && !state.sideParent && !state.releasedWindow
        && state.deliveredWindow === window && window?.generation === generation
        && (!window || (window.sessionId === parentId && window.instance === instance))
        && currentLiveEntryOf(state) === sourceEntry && sourceEntry.instance === instance
        && sourceEntry.handle === sourceHandle && sourceEntry.session === source
        && sourceHandle.agent.session === source && !state.releases?.has(sourceHandle);
    const title = latestSessionTitle(source.snapshotEvents());
    const entry = opts?.entry ?? 'fork';
    const kind = opts?.identity?.scope === 'timeline' ? 'timeline' : entry;
    const prepare = async () => {
        let target;
        let handle;
        try {
            handle = await createAgentFork(ctx, config, source, SessionSeq(boundary), kind, current, child => {
                target = child;
                if (!sourceSettings)
                    return;
                void Promise.resolve()
                    .then(() => sourceSettings.writeSessionForkSource({ childId: child.id, sourceId: parentId }))
                    .then(recorded => {
                    if (!recorded)
                        logger.warn(`[dsh-build-tui] Fork source preference unavailable for ${child.id}`);
                })
                    .catch(error => logger.warn(`[dsh-build-tui] Fork source preference failed for ${child.id}: ${String(error)}`));
            });
            if (!target)
                throw new ForkRefused(t('fork.stale_identity'));
            await attachForkWorkspace(ctx, source, target, current);
            if (!canFork(ctx, parentId, boundary))
                throw new ForkRefused(t('fork.denied'));
            return handle;
        }
        catch (error) {
            if (handle)
                await handle.dispose().catch(cause => logger.error(describeTransitionError(cause)));
            if (target && !(error instanceof SessionCreationError))
                throw new SessionCreationError(ctx, target.id, error);
            throw error;
        }
    };
    return switchIntoSession(ctx, config, state, logger, undefined, prepare, opts?.identity?.values, {
        entry, current, draftPrefill: opts?.directive?.trim() || undefined,
        branchSource: { id: parentId, ...(title === undefined ? {} : { title }) },
    });
}
/**
 * The rolled-back transition outcome carries the ORIGINAL
 * host error in `outcome.error` (the reason was hidden in tmux — `switchIntoSession` dropped it behind a neutral
 * command_result while the coordinator had the full
 * `SessionFormatUnsupportedError`). Log it loudly; exported for the unit test
 * that pins the logger.error contract.
 */
export function logTransitionRollback(logger, outcome, label) {
    if (outcome.status !== 'rolled-back')
        return;
    logger.error(`[dsh-build-tui] ${label} rolled back: ${describeTransitionError(outcome.error)}`);
}
/**
 * failed-live-target observation unload diagnostics. The transition's
 * original error is rethrown (or remains `outcome.error` on the fatal path);
 * these lines name the individual cleanup faces that could not unwind, so a
 * genuine host limitation is visible instead of being reported as a clean
 * rollback. Mirrors the existing cold-target cleanup diagnostic.
 */
function logSwitchCleanupFailures(logger, label, failures) {
    for (const failure of failures) {
        logger.error(`[dsh-build-tui] ${label}: ${failure}`);
    }
}
/**
 * 新建、列表确认和直达 ID 共用这条切换路径。先检查能否保留原输入，
 * 再冻结输入、校验目标并刷盘。切走只解除观察绑定，后台实例继续工作。
 * 目标若已在表内就重绑，冷目标交给宿主打开。窗口控制事件和重放交付后
 * 才提交代次。失败时恢复原实例，或回到原来的只读列表。
 */
export async function switchIntoSession(ctx, config, state, logger, targetSessionId, createNew, local, intent) {
    const branch = intent?.entry === 'resume' ? undefined : intent;
    const sourceWindow = state.deliveredWindow;
    const sourceEntry = currentLiveEntryOf(state);
    const source = sourceEntry?.session ?? null;
    const released = state.releasedWindow;
    const sessions = state.sessions;
    if (state.disposed || state.inputStopped || state.restartBusy === true)
        return;
    if ((!sourceEntry && !released) || sessions === null)
        return;
    const sourceId = source?.id;
    const guard = resumeGuardHint(ctx, state, local);
    if (guard !== null) {
        pushCommandResult(state, guard, 'warning');
        return;
    }
    state.restartBusy = true;
    state.inputStopped = true;
    // lock Rust input from the earliest freeze — BEFORE the
    // async persistence admission awaits. Every rejection return below passes
    // through the `finally`, which releases the lock, so no guard arm can
    // leave Rust locked without a transition.
    acquireInputLock(state, branch ? 'fork' : 'switch');
    let prepared;
    let createdId;
    try {
        // Bind a cold preview to this switch's observation of the on-disk
        // revision, even if a later inventory scan updates the shared cache.
        let targetCheckpointKey;
        if (targetSessionId !== undefined) {
            if (targetSessionId === sourceId) {
                pushCommandResult(state, t('resume.already_current'), 'warning');
                return;
            }
            if (releasingSession(state, targetSessionId)) {
                pushCommandResult(state, t('resume.releasing', { id: targetSessionId }), 'error');
                return;
            }
            // Live collision fail-closed：live 但**不在活会话表内**的目标（外部
            // live，如他方注册会话）没有可重绑的句柄 → 仍拒（fail-closed，无
            // agents.resume 可走——live collision 会被宿主拒绝）。表内活目标放行，
            // 走重绑观察（合同 6a）。
            if (sessions.get(SessionId(targetSessionId)) !== undefined &&
                !liveTableOf(state).has(String(targetSessionId))) {
                pushCommandResult(state, `${t('resume.target_live')} (${targetSessionId})`, 'error');
                return;
            }
            // A target already held in the live table needs NO persistence read at
            // all: its handle is the authority, and the live-collision arm above has
            // already rejected the only live case that cannot be rebound. This used
            // to run a full `persistence.list()` (one corpus enumeration) on every
            // switch-back.
            const isLiveTarget = liveTableOf(state).get(String(targetSessionId))?.handle != null;
            if (!isLiveTarget) {
                // Cold target: prove it EXISTS without enumerating the whole corpus.
                // `list()` was the expensive pre-check (the same full directory scan the
                // picker already ran); `stat(id)` answers the same membership question
                // for one id. A backend without `stat` keeps the listing check.
                const persistence = ctx.get('sessionPersistence');
                if (persistence !== undefined && typeof persistence.stat === 'function') {
                    let missing = false;
                    try {
                        const row = await persistence.stat(SessionId(targetSessionId));
                        // Same unwrap rule as the candidate list: the backend resolves
                        // SNAPSHOTS (`{ header, revision, sizeBytes }`), so membership is
                        // tested against the unwrapped header id.
                        missing = row === undefined || String(row.header?.id ?? '') !== String(targetSessionId);
                        const path = row?.location?.path;
                        const revision = row?.revision;
                        if (!missing
                            && row?.location?.kind === 'jsonl'
                            && typeof path === 'string' && path.length > 0
                            && typeof revision === 'string' && revision.length > 0) {
                            targetCheckpointKey = JSON.stringify([String(targetSessionId), path, revision]);
                        }
                    }
                    catch {
                        // A stat failure is not proof of absence (a duplicate id, an I/O
                        // fault): defer to the strict resume + rollback path below.
                        missing = false;
                    }
                    if (missing) {
                        pushCommandResult(state, t('resume.target_missing', { id: targetSessionId }), 'error');
                        return;
                    }
                }
                else if (persistence !== undefined && typeof persistence.list === 'function') {
                    try {
                        // Same shape rule as the candidate list: the backend resolves
                        // SNAPSHOTS (`{ header, revision, sizeBytes }`), so membership must
                        // be tested against the unwrapped header. Reading `.id` off the
                        // snapshot made this check reject EVERY real session — the picker
                        // listed a session and the switch then refused it
                        // (「not in the persistence store」, user-reported).
                        const records = await persistence.list();
                        // `SessionHeader.id` is the branded `SessionId`; compare plain
                        // strings so the branded/plain mismatch can never mask a real row.
                        const listed = records
                            .map((record) => persistedHeaderOf(record)?.id)
                            .filter((id) => typeof id === 'string' && id.length > 0)
                            .map((id) => String(id));
                        if (!listed.includes(String(targetSessionId))) {
                            pushCommandResult(state, t('resume.target_missing', { id: targetSessionId }), 'error');
                            return;
                        }
                    }
                    catch {
                        // Persistence listing unavailable: proceed; strict resume + rollback
                        // remain the honest failure path.
                    }
                }
            }
        }
        // The source can change during a persistence read even with input frozen.
        // Recheck its identity and the leave decision before unbinding.
        if (state.disposed || currentLiveEntryOf(state) !== sourceEntry)
            return;
        const currentGuard = resumeGuardHint(ctx, state, local);
        if (currentGuard !== null) {
            pushCommandResult(state, currentGuard, 'warning');
            return;
        }
        logger.info(`[dsh-build-tui] in-process switch into session: ${targetSessionId ?? 'new session'} (from ${sourceId})`);
        state.inputStopped = true;
        // A preparation may be refused before any session_reset. Use the same
        // feedback surface for progress and its outcome so no stale hint remains.
        pushCommandResult(state, t(branch ? 'fork.switching' : 'resume.switching'), undefined, !!createNew);
        let openedTargetId;
        // 目标分臂在 rebindTarget 相位内折算 —— 表内活会话走重绑
        // （零 createOrResumeAgent/agents.resume），否则冷目标走既有 strict
        // resume/create。cleanupTarget 需要区分两臂（活条目构造上完好无损，清
        // 理必须是 no-op；冷目标的半建表面 + 新句柄才需要拆）。
        let liveTargetEntry;
        let coldTargetHandle;
        let sourceCleanupFailures = [];
        // Unit 5B: the optimistic Fullscreen viewport for the target, if a verified
        // checkpoint exists for its exact physical revision. Read BEFORE the
        // transition starts; it is painted in `registerSource` — after the source
        // flush succeeded, NOT in the freeze phase — so a flush failure
        // can never strand the screen on the target while the source model still
        // belongs to the old session. The visible first paint lands while the host
        // is still decoding the log. The read is one bounded file read and a miss
        // costs nothing.
        let preview;
        let previewWindow;
        if (sourceEntry && targetSessionId !== undefined
            && resolveStartupScreenModePayload(state) !== 'minimal'
            && liveTableOf(state).get(targetSessionId)?.handle == null) {
            // bind the read to the identity THIS switch observed.
            preview = await readViewportPreview(ctx, targetSessionId, targetCheckpointKey).catch(() => undefined);
        }
        if (state.disposed || currentLiveEntryOf(state) !== sourceEntry || state.releasedWindow !== released)
            return;
        let previewShown = false;
        const clearPreview = () => {
            if (!previewShown)
                return;
            previewShown = false;
            // Clear the preview that is actually mounted, addressed by its exact
            // window; never a newer one a later transition may have painted.
            if (previewWindow !== undefined)
                clearResumeViewport(state, logger, previewWindow);
            previewWindow = undefined;
        };
        const showPreview = () => {
            if (targetSessionId !== undefined
                && preview !== undefined
                && liveTableOf(state).get(targetSessionId)?.handle == null) {
                const window = {
                    sessionId: targetSessionId,
                    generation: state.transitionCoordinator.generation,
                };
                if (previewResumeViewport(state, logger, targetSessionId, preview, window.generation)) {
                    previewShown = true;
                    previewWindow = window;
                }
            }
        };
        const outcome = await state.transitionCoordinator.transitionObserve({
            freezeInput: () => {
                state.inputStopped = true;
                // the optimistic preview is NOT painted here. It waits until the
                // source flush succeeds (see `registerSource`), so a flush failure can
                // never leave the screen on the target while the input/source model
                // still belong to the source session.
            },
            // Prepare a branch or explicit workspace while the original window is
            // still intact. A refused cut or attach leaves even the focus unchanged.
            flushSource: async () => {
                if (source)
                    await sessions.flush(source);
                if (targetSessionId === undefined && createNew) {
                    prepared = await createNew();
                    createdId = prepared.agent.session.id;
                }
            },
            // 仅解绑源窗口。活会话仍持有句柄、队列和订阅。
            registerSource: () => {
                // source flush succeeded (this phase only runs after it), so the
                // optimistic target paint can no longer strand a source that was never
                // flushed. Rust stashes the source prefix before replacing the window.
                if (state.disposed || currentLiveEntryOf(state) !== sourceEntry || state.releasedWindow !== released
                    || (branch && !branch.current()))
                    throw new ForkRefused(t('fork.stale_identity'));
                if (!sourceEntry)
                    return;
                showPreview();
                // never drop this array. A source-side cleanup failure must be an
                // explicit source recovery/fatal decision BEFORE any target work;
                // otherwise the switch would continue into a duplicate-registration
                // fatal with the cleanup cause nowhere recorded. We complete the
                // registration phase (sourceRegistered=true) and let rebindTarget
                // abort before target create/bind so the coordinator can rebind the
                // existing living source through the normal rollback path.
                try {
                    sourceCleanupFailures = unbindChatWindow(state, sourceEntry);
                }
                catch (cleanupError) {
                    sourceCleanupFailures = [describeTransitionError(cleanupError)];
                }
                logSwitchCleanupFailures(logger, 'source cleanup failed during switch', sourceCleanupFailures);
            },
            rebindTarget: async (_generation, delivery) => {
                if (sourceCleanupFailures.length > 0) {
                    // Throwing here (before target create/bind) lets the coordinator
                    // take its post-register rollback: rebind the living source. If
                    // that rebind also fails, failClosed keeps this cleanup error as
                    // the primary `outcome.error` and reports the recovery separately.
                    throw new Error(`source observation cleanup failed: ${sourceCleanupFailures.join('; ')}`);
                }
                if (targetSessionId !== undefined && releasingSession(state, targetSessionId)) {
                    throw new SessionReleasing(t('resume.releasing', { id: targetSessionId }));
                }
                const existing = targetSessionId !== undefined ? liveTableOf(state).get(String(targetSessionId)) : undefined;
                if (existing !== undefined && existing.handle !== null) {
                    // 合同 6a：切回活会话 = 重绑现有句柄（不调 createOrResumeAgent/
                    // agents.resume —— live collision 会被宿主拒绝）。
                    liveTargetEntry = existing;
                }
                else {
                    try {
                        coldTargetHandle = prepared ?? await createOrResumeAgent(ctx, config, logger, targetSessionId);
                        prepared = undefined;
                        if (targetSessionId === undefined)
                            createdId = coldTargetHandle.agent.session.id;
                    }
                    catch (error) {
                        // The host refused the open (`agents.resume`/migration/write
                        // lease): the checkpoint's identity is now suspect, so drop both
                        // the paint and the file. The rollback rebind starts from the
                        // source, never from a speculative tombstone.
                        clearPreview();
                        if (targetSessionId !== undefined)
                            dropViewportCheckpoint(targetSessionId);
                        throw error;
                    }
                }
                const targetHandle = liveTargetEntry?.handle ?? coldTargetHandle;
                // Full rebind via the shared enterChat leg; `sessionSwitch` marks the
                // session_reset so Rust swaps the composer draft from its per-session
                // stash (auto-stash at resume-apply, restored on switch-back).
                try {
                    if (!await enterChat(ctx, config, state, logger, targetHandle, true, {
                        sessionSwitch: true, delivery,
                        resumeRequestId: intent?.entry === 'resume' ? intent.requestId : undefined,
                        draftPrefill: branch?.draftPrefill, branchSource: branch?.branchSource,
                    }) || delivery.stage !== 'published') {
                        throw new Error('resume target did not enter the TUI');
                    }
                }
                catch (error) {
                    // A bound, incomplete replay has already invalidated the old address.
                    // No observer can publish again until recovery installs a new one.
                    if (delivery.stage === 'bound' || delivery.stage === 'sealed')
                        state.deliveredWindow = null;
                    // `cleanupTarget` never runs for a phase-local throw, so the
                    // speculative paint is cleared here. The checkpoint itself stays:
                    // the log and its revision are untouched by a bind failure.
                    clearPreview();
                    // 冷目标的半建表面 + 新句柄就地清理：create 与 enterChat 同在本相位
                    // 内，enterChat 抛出时 coordinator 看不到已返回的 target，
                    // cleanupTarget 不会跑 —— 相位内失败必须自助拆（句柄不泄漏）。
                    // 活目标不是「构造上完好」：失败前 enterChat 已把本条目的观察面
                    // （visibility/queue/adapters/catalog/commands）装回
                    // 进程级单例；不卸会让 rollback 的 source enterChat 撞重名注册而
                    // fatal。这里只卸观察面，源句柄/存活面/按会话水位原样留驻。
                    if (liveTargetEntry !== undefined) {
                        // unbind attempts every observation face even if a host
                        // disposer throws. Its failures are diagnostics only — the
                        // original enterChat error below stays the transition's primary
                        // cause (and the source rollback below decides recoverability).
                        let cleanupFailures = [];
                        try {
                            cleanupFailures = unbindChatWindow(state, liveTargetEntry);
                        }
                        catch (cleanupError) {
                            cleanupFailures = [describeTransitionError(cleanupError)];
                        }
                        liveTargetEntry = undefined;
                        logSwitchCleanupFailures(logger, 'live target cleanup failed during switch', cleanupFailures);
                    }
                    else if (coldTargetHandle !== undefined) {
                        // surface cleanup is exception-isolated and its failures are
                        // diagnostics only; the cold handle disposal and watermark are
                        // still attempted, and the original enterChat error stays primary.
                        let surfaceFailures = [];
                        try {
                            surfaceFailures = disposeChatWindowForSwitch(state);
                        }
                        catch (cleanupError) {
                            surfaceFailures = [describeTransitionError(cleanupError)];
                        }
                        logSwitchCleanupFailures(logger, 'cold target surface cleanup failed during switch', surfaceFailures);
                        try {
                            await coldTargetHandle.dispose();
                            // Watermark is cleared only after the handle disposal actually
                            // succeeded; a failed handle keeps its accounting truthful.
                            const id = String(coldTargetHandle.agent.session.id);
                            if (!liveTableOf(state).has(id))
                                clearSessionWatermark(state, id);
                            coldTargetHandle = undefined;
                        }
                        catch (cleanupError) {
                            // 清理失败**不得抢走**原 `enterChat` 异常。
                            // 传播给 coordinator 的 transition error 恒为 （rollback 判据
                            // 与 `logTransitionRollback` 都读它）； 以自身身份（含 stack）
                            // 记在日志里 —— 不吞、不顶替，句柄按未清记账（与旧行为一致）。
                            logger.error(`[dsh-build-tui] cold target cleanup failed during switch: ${describeTransitionError(cleanupError)}`);
                        }
                    }
                    throw error;
                }
                openedTargetId = String(targetHandle.agent.session.id);
                return targetHandle;
            },
            commitTarget: () => undefined,
            cleanupTarget: async (targetHandle) => {
                // Unit 5B: the optimistic viewport is not a message authority; a failed
                // target must leave no speculative rows behind. The rollback rebind
                // below repaints the source from its own real replay.
                clearPreview();
                if (liveTargetEntry !== undefined) {
                    // 活条目：只卸本次失败 bind 装上的观察面；存活面（listener/stream/
                    // 审批/提问/快照/batcher/按会话水位）与条目身份原样留驻 —— 之后
                    // rollback 的 rebindSource 会重装 source 的观察面。unbind 自身幂等
                    // （disposer 先取后调），重复清理不会二次释放；单个 disposer 抛错
                    // 不阻断其余面，清理失败按诊断单独记录，不替换转场原错误。
                    let cleanupFailures = [];
                    try {
                        cleanupFailures = unbindChatWindow(state, liveTargetEntry);
                    }
                    catch (cleanupError) {
                        cleanupFailures = [describeTransitionError(cleanupError)];
                    }
                    liveTargetEntry = undefined;
                    logSwitchCleanupFailures(logger, 'live target cleanup failed during switch', cleanupFailures);
                    return;
                }
                // 冷目标：拆半建表面（零 clear——刚建的桥无挂起可解析）+ 弃新句柄
                // 清记账。 surface and handle cleanup
                // are attempted independently; failures are logged and the caller's
                // original transition error remains the outcome cause.
                let surfaceFailures = [];
                try {
                    surfaceFailures = disposeChatWindowForSwitch(state);
                }
                catch (cleanupError) {
                    surfaceFailures = [describeTransitionError(cleanupError)];
                }
                logSwitchCleanupFailures(logger, 'cold target surface cleanup failed during switch', surfaceFailures);
                try {
                    await targetHandle.dispose();
                    coldTargetHandle = undefined;
                    const id = String(targetHandle.agent.session.id);
                    if (!liveTableOf(state).has(id))
                        clearSessionWatermark(state, id);
                }
                catch (cleanupError) {
                    logger.error(`[dsh-build-tui] cold target handle cleanup failed during switch: ${describeTransitionError(cleanupError)}`);
                }
            },
            rebindSource: async (generation, delivery) => {
                if (!sourceEntry || state.releases?.has(sourceEntry.handle)) {
                    if (!sourceWindow || !state.native || state.disposed)
                        throw new Error('Missing source window');
                    state.activeSessionId = null;
                    if (delivery.stage === 'unbound' && released && state.releasedWindow === released)
                        return;
                    const { sessionId, instance } = sourceWindow;
                    state.native.pushEvents([sessionResetEvent(sessionId, generation, { instance, sessionSwitch: true })]);
                    state.deliveredWindow = { sessionId, instance, generation };
                    state.releasedWindow = { ...state.deliveredWindow, deleted: state.releasedWindow?.deleted ?? released?.deleted ?? false };
                    showReleasedWindow(ctx, state, logger);
                    return;
                }
                if (liveTableOf(state).get(sourceEntry.sessionId) !== sourceEntry)
                    throw new Error('live source entry missing for rollback rebind');
                if (!await enterChat(ctx, config, state, logger, sourceEntry.handle, true, {
                    sessionSwitch: true, restoreSettings: sourceEntry.configStore ?? undefined,
                }) || state.deliveredWindow?.instance !== sourceEntry.instance || state.deliveredWindow.generation !== generation) {
                    throw new Error('live source window could not be restored');
                }
                return sourceEntry.handle;
            },
            commitSource: () => undefined,
            restoreInput: () => {
                state.inputStopped = false;
                // close this switch's lock (see transitionToFork).
                releaseInputLock(state);
            },
            failClosed: async (error) => {
                logger.error(`[dsh-build-tui] fatal switch failure: ${describeTransitionError(error)}`);
                // Teardown waits for this transition to settle (whenIdle), so awaiting
                // it here would deadlock. Hand off and let the transition reach finally.
                if (state.disposed)
                    return;
                void handleTuiFatal(ctx, state, logger, {
                    type: 'fatal', text: t('resume.crashed'), values: { stage: 'session-switch', kind: 'rollback' },
                });
            },
            onPhase: (phase, generation) => logger.info(`[dsh-build-tui] switch g${generation}: ${phase}`),
        });
        logger.info(`[dsh-build-tui] in-process switch outcome: ${outcome.status}`);
        if (outcome.status === 'committed' && openedTargetId !== undefined) {
            const receipt = {
                status: 'committed', targetSessionId: openedTargetId,
                generation: outcome.generation, entry: branch?.entry ?? (targetSessionId === undefined ? 'new' : 'resume'),
            };
            recordSessionOpened(state, logger, receipt);
            try {
                pushCommandResult(state, branch ? t('fork.entered', { id: openedTargetId })
                    : targetSessionId !== undefined ? t('resume.switched', { id: targetSessionId }) : t('resume.switched_new'), 'success', true);
            }
            catch (error) {
                logger.warn(`[dsh-build-tui] committed switch notice failed: ${describeTransitionError(error)}`);
            }
            return receipt;
        }
        else if (outcome.status === 'rolled-back') {
            logTransitionRollback(logger, outcome, branch?.entry ?? 'in-process switch');
            const { error } = outcome;
            const message = error instanceof SessionCreationError || error instanceof SessionReleasing ? error.message
                : createdId ? new SessionCreationError(ctx, createdId, error).message
                    : error instanceof ForkRefused ? error.message
                        : targetSessionId ? `${t('resume.rolled_back')} (${targetSessionId})`
                            : t(branch ? 'fork.rolled_back' : 'resume.rolled_back');
            pushCommandResult(state, message, 'error', true);
        }
        else if (outcome.status === 'fatal') {
            // keep the original transition failure visible as the primary cause
            // on the fatal path; `failClosed` already reports the recovery failure
            // that made rollback impossible. Cleanup-face failures were logged
            // separately at their `unbindChatWindow` call site.
            logger.error(`[dsh-build-tui] in-process switch fatal: original=${describeTransitionError(outcome.error)} recovery=${describeTransitionError(outcome.recoveryError)}`);
        }
    }
    catch (error) {
        logger.error(`[dsh-build-tui] switch into session crashed: ${describeTransitionError(error)}`);
        pushCommandResult(state, t('resume.crashed'), 'error', true);
    }
    finally {
        // A preparation that never reached rebindTarget is still ours to close.
        if (prepared)
            await prepared.dispose().catch(error => logger.error(describeTransitionError(error)));
        state.restartBusy = false;
        // every guard-rejection return (already_current /
        // target_live / target_missing / guard hints) releases the lock acquired
        // before the admission awaits — no path leaves Rust locked without a
        // transition. Redundant on the settled paths (restoreInput already
        // released) — the release is idempotent.
        if (!state.disposed) {
            state.inputStopped = false;
            releaseInputLock(state);
        }
    }
}
/**
 * Paint the verified checkpoint tail for `targetSessionId`.
 *
 * The frames come from a disposable cache written by a previous full replay of
 * the SAME physical revision, and are replayed through the ordinary
 * presentation path as one control frame. Guardrails, enforced by the
 * consumers: the frame carries `RESYNC_CONTROL_SEQ` so the durable watermark
 * never moves; Minimal never previews and Rust drops the frame in that mode
 * regardless; the real `session_reset` for the same window replaces the
 * preview wholesale, and a rollback sends {@link clearResumeViewport}.
 *
 * @returns true when the frame was handed to the ingress.
 */
function previewResumeViewport(state, logger, targetSessionId, preview, generation) {
    if (state.native === null || !state.tuiReady)
        return false;
    try {
        state.native.pushEvents([{
                seq: RESYNC_CONTROL_SEQ,
                kind: 'session_preview',
                sessionId: targetSessionId,
                payload: {
                    sessionId: targetSessionId,
                    generation,
                    fromSeq: preview.fromSeq,
                    throughSeq: preview.throughSeq,
                    events: preview.frames,
                },
                control: true,
            }]);
        return true;
    }
    catch (error) {
        logger.warn(`[dsh-build-tui] viewport preview push failed: ${describeTransitionError(error)}`);
        return false;
    }
}
/**
 * Clear a preview a failed transition left on screen.
 *
 * The clear is ADDRESSED to the exact `(sessionId, generation)` that was
 * painted. Rust ignores a clear that does not name the mounted preview, so a
 * late rollback can never wipe a newer window's rows.
 */
function clearResumeViewport(state, logger, window) {
    if (state.native === null || !state.tuiReady)
        return;
    try {
        state.native.pushEvents([{
                seq: RESYNC_CONTROL_SEQ,
                kind: 'session_preview_clear',
                sessionId: window.sessionId,
                payload: { sessionId: window.sessionId, generation: window.generation },
                control: true,
            }]);
    }
    catch (error) {
        logger.warn(`[dsh-build-tui] viewport preview rollback failed: ${describeTransitionError(error)}`);
    }
}
/** A presentation token never owns the outcome of a host submission. */
export function deliveryToken(state) {
    const entry = currentLiveEntryOf(state);
    const view = { window: state.deliveredWindow, ownerWindow: state.sideParent?.deliveredWindow };
    if (entry === null) {
        return { ...view, generation: state.transitionCoordinator.generation, identity: null, entry };
    }
    return {
        ...view,
        ...state.transitionCoordinator.capture({ sessionId: entry.sessionId, agentRef: entry.handle.agent }),
        entry,
    };
}
export function deliveryAllowed(state, token) {
    const entry = currentLiveEntryOf(state);
    if (state.disposed || state.inputStopped || state.deliveredWindow !== token.window)
        return false;
    if (state.sideParent && (state.sideParent.inputStopped || state.sideParent.deliveredWindow !== token.ownerWindow))
        return false;
    return token.entry !== null && entry === token.entry
        && state.transitionCoordinator.accepts(token, { sessionId: entry.sessionId, agentRef: entry.handle.agent });
}
function acquireInputLock(state, reason) {
    // input_lock/
    // input_unlock 全局单例在多会话下的归属 = **锁只覆盖切换窗口、随切换走；
    // 后台会话不持锁**。锁的生命周期完全落在一次 transition 的
    // freeze→restore（acquire 在切换准入、release 在 restoreInput/finally），
    // 不属于任何会话绑定 —— 保活并存的后台会话既不获取也不继承锁；切换
    // 落定后锁必已释放（或随 teardown 进程终局）。本片不改锁机制，只登记
    // 该归属；/ 的多会话实现不得把锁改为按会话持有。
    const requestId = `input-lock-${++inputLockSeq.value}`;
    state.inputLockRequestId = requestId;
    pushControlNew(state, {
        seq: RESYNC_CONTROL_SEQ,
        kind: 'input_lock',
        payload: { requestId, reason },
        control: true,
    });
    return requestId;
}
function releaseInputLock(state) {
    const requestId = state.inputLockRequestId;
    if (requestId === null)
        return;
    state.inputLockRequestId = null;
    pushControlNew(state, {
        seq: RESYNC_CONTROL_SEQ,
        kind: 'input_unlock',
        sessionId: state.deliveredWindow?.sessionId,
        payload: { requestId },
        control: true,
    });
}
/** Pair a frozen submit with the pending draft held by its source composer.
 * A switch never authorizes sending it again to the winning session. */
export function retainInputDuringSwitch(state, input, receipt = event => pushControlNew(state, event)) {
    if (state.disposed)
        return;
    if (input.kind === 'text' && input.submissionId !== undefined) {
        receipt({
            seq: RESYNC_CONTROL_SEQ, kind: 'submission-receipt',
            payload: { submissionId: input.submissionId, acceptance: 'not-accepted', reason: 'session switch in progress' },
            control: true,
        });
        return; // Rust determines whether this ID still owns the empty composer.
    }
    if (input.kind === 'image' && input.submissionId !== undefined && input.submissionId.trim().length > 0) {
        // The Rust composer owns the pending image copy. Pair the residual action
        // with its ID so `image-submit-rejected` restores both text and chips.
        receipt({
            seq: RESYNC_CONTROL_SEQ,
            kind: 'image-submit-rejected',
            payload: {
                submissionId: input.submissionId,
                reason: 'rejected: session switch in progress',
            },
            control: true,
        });
    }
    else if (input.kind === 'text' && input.text.trim().length > 0) {
        // Local text such as a sanitized login verb has no pending operation.
        pushControlNew(state, {
            seq: RESYNC_CONTROL_SEQ,
            kind: 'draft_restore',
            payload: { text: input.text },
            control: true,
        });
    }
    // 只在确有内容被保留/可恢复时才发「原文已保留」
    // ——唯一不承诺的形态是 image-only 且无 id 且无文本（无任何东西被 restore）。
    // 2026-11 history：文案不再声称原文已经回到输入框；接收端按来源
    // 会话保存副本，切回原会话时恢复（见 Rust `draft_restore` 的会话寻址）。
    const restored = (input.kind === 'image' && input.submissionId !== undefined && input.submissionId.trim().length > 0) ||
        input.text.trim().length > 0;
    if (restored) {
        pushCommandResult(state, t('input.retained'), 'warning');
    }
}
//# sourceMappingURL=session-transition.js.map